#![cfg(feature = "gui")]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, StatusCode, Url};
use rusty_loader::auth::{
    AuthBodyMode, AuthConfigInput, AuthFormField, AuthScope, AuthTestResponse, TokenExpiryPolicy,
    TokenInjection,
};
use rusty_loader::changelog::{AboutPayload, ChangelogPayload, APP_NAME, APP_VERSION};
use rusty_loader::cli::HttpMethod;
use rusty_loader::config::{BenchmarkConfig, BenchmarkConfigInput, GuiConfig, HeaderEntry};
use rusty_loader::engine::TestController;
use rusty_loader::gui::{
    meta_from_config, start_gui_server, start_gui_server_with_stores,
    start_interactive_gui_server, CompletedRunRecord, CompletedRunSummary, GuiMode, MetaResponse,
    RunManager,
};
use rusty_loader::metrics::{
    BenchmarkStats, LatencyDistribution, LiveCounters, TelemetryHub, TelemetryPhase,
    TelemetrySnapshot,
};
use rusty_loader::presets::{PresetStore, PresetUpsertRequest, PresetsPayload};
use rusty_loader::reporter::JsonReport;
use rusty_loader::scenario::ExtractorSource;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn local_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5))
        .build()
        .expect("local reqwest client should build")
}

fn ephemeral_gui_config() -> GuiConfig {
    GuiConfig {
        enabled: true,
        port: 0,
        bind_addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
        open_browser: false,
        keep_alive: false,
    }
}

fn assert_stats_match(actual: &BenchmarkStats, expected: &BenchmarkStats) {
    assert_eq!(actual.total_requests, expected.total_requests);
    assert_eq!(actual.successful_requests, expected.successful_requests);
    assert_eq!(actual.client_errors, expected.client_errors);
    assert_eq!(actual.server_errors, expected.server_errors);
    assert_eq!(actual.other_statuses, expected.other_statuses);
    assert_eq!(actual.transport_errors, expected.transport_errors);
    assert_eq!(actual.total_bytes, expected.total_bytes);
    assert_eq!(actual.status_distribution, expected.status_distribution);
    assert_eq!(actual.error_breakdown, expected.error_breakdown);
    assert!((actual.total_duration_secs - expected.total_duration_secs).abs() < 1e-9);
    assert!((actual.requests_per_sec - expected.requests_per_sec).abs() < 1e-6);
    assert!((actual.bytes_per_sec - expected.bytes_per_sec).abs() < 1e-6);
    assert!((actual.latencies.min_ms - expected.latencies.min_ms).abs() < 1e-9);
    assert!((actual.latencies.mean_ms - expected.latencies.mean_ms).abs() < 1e-9);
    assert!((actual.latencies.p50_ms - expected.latencies.p50_ms).abs() < 1e-9);
    assert!((actual.latencies.p90_ms - expected.latencies.p90_ms).abs() < 1e-9);
    assert!((actual.latencies.p95_ms - expected.latencies.p95_ms).abs() < 1e-9);
    assert!((actual.latencies.p99_ms - expected.latencies.p99_ms).abs() < 1e-9);
    assert!((actual.latencies.p99_9_ms - expected.latencies.p99_9_ms).abs() < 1e-9);
    assert!((actual.latencies.max_ms - expected.latencies.max_ms).abs() < 1e-9);
    assert!((actual.latencies.std_dev_ms - expected.latencies.std_dev_ms).abs() < 1e-9);
}

async fn read_sse_events(
    mut response: reqwest::Response,
    timeout_dur: Duration,
) -> Vec<(String, String)> {
    let mut buffer = String::new();
    let mut events = Vec::new();

    let read_fut = async {
        while let Ok(Some(chunk)) = response.chunk().await {
            buffer.push_str(&String::from_utf8_lossy(&chunk));

            while let Some(sep_idx) = buffer.find("\n\n") {
                let raw_frame = buffer[..sep_idx].to_string();
                buffer.drain(..sep_idx + 2);

                let mut event_name = String::from("message");
                let mut data_lines = Vec::new();
                for line in raw_frame.lines() {
                    let line = line.trim_end_matches('\r');
                    if line.starts_with(':') || line.is_empty() {
                        continue;
                    }
                    if let Some(val) = line.strip_prefix("event:") {
                        event_name = val.trim().to_string();
                    } else if let Some(val) = line.strip_prefix("data:") {
                        data_lines.push(val.trim_start().to_string());
                    }
                }

                if !data_lines.is_empty() {
                    let payload = data_lines.join("\n");
                    let is_complete = event_name == "complete";
                    events.push((event_name, payload));
                    if is_complete {
                        return events;
                    }
                }
            }
        }
        events
    };

    tokio::time::timeout(timeout_dur, read_fut)
        .await
        .expect("timed out reading SSE events")
}

#[tokio::test]
async fn test_gui_static_assets_and_meta_header_redaction() {
    let mut headers = HeaderMap::new();
    headers.insert(
        HeaderName::from_static("authorization"),
        HeaderValue::from_static("Bearer top-secret-jwt"),
    );
    headers.insert(
        HeaderName::from_static("cookie"),
        HeaderValue::from_static("session_id=secret123"),
    );
    headers.insert(
        HeaderName::from_static("x-api-key"),
        HeaderValue::from_static("ak_live_987654"),
    );
    headers.insert(
        HeaderName::from_static("content-type"),
        HeaderValue::from_static("application/json"),
    );
    headers.insert(
        HeaderName::from_static("x-trace-id"),
        HeaderValue::from_static("trace-42"),
    );

    let config = Arc::new(BenchmarkConfig {
        url: Url::parse("https://svc_user:secretpass@api.example.com/v1/query").unwrap(),
        concurrency: 25,
        duration: Duration::from_secs(30),
        method: Method::POST,
        headers,
        body: Some(r#"{"ping":true}"#.to_string()),
        timeout: Duration::from_millis(2500),
        ramp_up: Duration::from_secs(5),
        output_json: None,
        output_csv: None,
        output_pdf: None,
        scenario: None,
        auth: None,
        single_target: None,
        setup: None,
    });

    let hub = Arc::new(TelemetryHub::new(config.duration, config.ramp_up));
    let counters = Arc::new(LiveCounters::new());
    let cancel_token = CancellationToken::new();

    let server_handle = start_gui_server(
        Arc::clone(&config),
        &ephemeral_gui_config(),
        hub,
        counters,
        cancel_token,
    )
    .await
    .expect("GUI server should bind ephemeral port");

    let base_url = server_handle.url();
    let client = local_http_client();

    // 1. HTML index, CSS, and JS must all serve offline without external CDN links
    let html_resp = client.get(&base_url).send().await.expect("GET /");
    assert_eq!(html_resp.status(), StatusCode::OK);
    let html = html_resp.text().await.unwrap();
    assert!(html.contains("Rusty Loader"));
    assert!(!html.contains("RustyLoader"));
    assert!(!html.contains("<h1>rusty-loader</h1>"));
    assert!(!html.contains("About rusty-loader"));
    assert!(html.contains(r#"<meta name="color-scheme" content="light dark">"#));
    assert!(!html.contains(r#"href="data:,""#));
    assert!(html.contains(r#"href="data:image/svg+xml;base64,"#));
    assert!(html.contains(r#"id="rl-brand-mark""#));
    assert!(html.contains(r##"href="#rl-brand-mark""##));
    assert!(html.contains(r#"name="kpi-refresh-rate""#));
    assert!(html.contains(r#"id="kpi-refresh-live""#));
    assert!(html.contains(r#"id="kpi-refresh-5s""#));
    assert!(html.contains(r#"id="kpi-refresh-10s""#));
    assert!(html.contains(r#"id="kpi-throughput-cadence""#));
    assert!(html.contains(r#"id="kpi-latency-cadence""#));
    assert!(html.contains(r#"id="nav-history-configs""#));
    assert!(html.contains(r#"id="history-configs-view""#));
    assert!(html.contains(r#"id="clear-view-btn""#));
    assert!(html.contains(r#"id="history-clear-runs-btn""#));
    assert!(html.contains(r#"id="history-clear-recent-btn""#));
    assert!(html.contains(r#"id="history-configs-body""#));
    assert!(html.contains(r#"id="about-runtime-meta""#));
    assert!(html.contains(r#"id="about-changelog-search""#));
    assert!(html.contains(r#"id="about-changelog-category""#));
    assert!(html.contains(r#"id="about-changelog-version""#));
    assert!(html.contains(r#"id="about-changelog-container""#));
    assert!(html.contains(r#"id="cfg-auth-details""#));
    assert!(html.contains(r#"id="cfg-auth-enabled""#));
    assert!(html.contains(r#"id="cfg-auth-scope""#));
    assert!(html.contains(r#"id="cfg-auth-url""#));
    assert!(html.contains(r#"id="cfg-auth-body-mode""#));
    assert!(html.contains(r#"id="cfg-auth-test-btn""#));
    assert!(html.contains(r#"id="cfg-auth-test-result""#));
    assert!(html.contains(r#"id="cfg-test-request-btn""#));
    assert!(html.contains(r#"id="cfg-single-test-result""#));
    assert!(html.contains(r#"id="studio-preflight-async-btn""#));
    assert!(html.contains(r#"id="step-test-include-auth""#));
    assert!(html.contains(r#"id="step-test-event-btn""#));
    assert!(html.contains(r#"id="step-test-result""#));
    assert!(html.contains(r#"id="studio-run-preflight-async-btn""#));
    assert!(html.contains(r#"id="preflight-async-results""#));
    assert!(html.contains(r#"id="cfg-setup-details""#));
    assert!(html.contains(r#"id="cfg-add-setup-step-btn""#));
    assert!(html.contains(r#"id="cfg-var-chips""#));
    assert!(html.contains(r#"id="cfg-setup-steps-list""#));
    assert!(html.contains(r#"id="cfg-auth-source-type""#));
    assert!(html.contains(r#"id="cfg-auth-conflict-banner""#));
    assert!(html.contains(r#"id="studio-auth-details""#));
    assert!(html.contains(r#"id="studio-auth-source-type""#));
    assert!(html.contains(r#"id="studio-auth-conflict-banner""#));
    assert!(html.contains(r#"id="step-promote-auth-btn""#));
    assert!(html.contains(r#"id="openapi-auth-strategy""#));
    assert!(html.contains(r#"id="studio-auth-test-btn""#));
    assert!(html.contains(r#"id="studio-auth-test-result""#));
    assert!(html.contains(r#"id="studio-setup-pipeline-list""#));
    assert!(html.contains(r#"id="studio-add-setup-step-btn""#));
    assert!(html.contains(r#"id="studio-pipeline-list""#));
    assert!(html.contains(r#"id="step-phase-select""#));
    assert!(html.contains(r#"id="step-use-auth-checkbox""#));
    assert!(html.contains(r#"id="openapi-dialog""#));
    assert!(html.contains(r#"id="sidebar-import-openapi-btn""#));
    assert!(html.contains(r#"id="studio-new-btn""#));
    assert!(html.contains(r#"id="studio-save-btn""#));
    assert!(html.contains(r#"id="studio-save-as-btn""#));
    assert!(html.contains(r#"id="studio-import-openapi-btn""#));
    assert!(!html.contains(r#"id="studio-import-btn""#));
    assert!(!html.contains(r#"id="studio-export-btn""#));
    assert!(!html.contains(r#"id="studio-import-file-input""#));
    assert!(html.contains(r#"id="studio-topbar-panel""#));
    assert!(html.contains(r#"id="studio-topbar-compact-bar""#));
    assert!(html.contains(r#"id="studio-topbar-body""#));
    assert!(html.contains(r#"id="studio-topbar-toggle-btn""#));
    assert!(html.contains(r#"id="studio-topbar-summary-title""#));
    assert!(html.contains(r#"id="studio-topbar-summary-workload""#));
    assert!(html.contains(r#"id="studio-topbar-summary-auth""#));
    assert!(!html.contains(r#"<span class="hint" aria-hidden="true">&nbsp;</span>"#));
    assert!(!html.contains("https://"));
    assert!(!html.contains("http://"));

    let css_resp = client
        .get(format!("{base_url}/assets/styles.css"))
        .send()
        .await
        .expect("GET /assets/styles.css");
    assert_eq!(css_resp.status(), StatusCode::OK);
    let css = css_resp.text().await.unwrap();
    assert!(css.contains("color-scheme: light dark;"));
    assert!(css.contains("--space-2:"));
    assert!(css.contains("--radius-md:"));
    assert!(css.contains("--control-height-md:"));
    assert!(css.contains(".col-num"));
    assert!(css.contains("text-align: end;"));
    assert!(!css.contains("--badge-running-bg"));
    assert!(!css.contains("auto minmax(170px, 0.9fr) 110px minmax(0, 1.8fr)"));
    assert!(css.contains(".kpi-refresh-control"));
    assert!(css.contains(".kpi-cadence-pill"));
    assert!(css.contains(".history-configs-view"));
    assert!(css.contains(".badge-stopped"));
    assert!(css.contains(".changelog-scope-pill"));
    assert!(css.contains(".release-category-pill"));
    assert!(css.contains(".auth-details"));
    assert!(css.contains(".auth-test-result"));
    assert!(css.contains(".setup-details"));
    assert!(css.contains(".phase-badge"));
    assert!(css.contains(".flow-pill-auth"));
    assert!(css.contains(".flow-pill-no-auth"));
    assert!(css.contains(".openapi-dialog"));
    assert!(css.contains(".studio-topbar-panel.is-collapsed"));
    assert!(css.contains(".studio-topbar-compact-bar"));
    assert!(css.contains(".studio-topbar-body"));
    assert!(css.contains(".extractor-card"));
    assert!(css.contains(".dry-run-extract-chip"));
    assert!(css.contains(".preflight-inline-result"));
    assert!(css.contains(".badge-blocked"));
    assert!(!css.contains("https://"));
    assert!(!css.contains("http://"));

    let js_resp = client
        .get(format!("{base_url}/assets/app.js"))
        .send()
        .await
        .expect("GET /assets/app.js");
    assert_eq!(js_resp.status(), StatusCode::OK);
    let js = js_resp.text().await.unwrap();
    assert!(js.contains("/api/stream"));
    assert!(js.contains("/api/stop"));
    assert!(js.contains("/api/presets/recent"));
    assert!(js.contains("/api/auth/test"));
    assert!(js.contains("/api/preflight/test"));
    assert!(js.contains("runSingleTargetTest"));
    assert!(js.contains("runSingleStepTest"));
    assert!(js.contains("runPreflightAsync"));
    assert!(js.contains("promoteStepToAuthProvider"));
    assert!(js.contains("removeRedundantAuthorizationHeaders"));
    assert!(js.contains("kpi-refresh-interval-ms"));
    assert!(js.contains("initKpiRefreshControls"));
    assert!(js.contains("clearMonitorView"));
    assert!(js.contains("deleteRunById"));
    assert!(js.contains("clearAllRunHistory"));
    assert!(js.contains("appendFormattedInlineText"));
    assert!(js.contains("renderFullChangelog"));
    assert!(js.contains("syncAuthPanels"));
    assert!(js.contains("runAuthTest"));
    assert!(js.contains("renderSingleSetupSteps"));
    assert!(js.contains("useExtractorInNextStep"));
    assert!(js.contains("applyDryRunFieldExtraction"));
    assert!(js.contains("studio-topbar-collapsed"));
    assert!(js.contains("setStudioTopbarCollapsed"));
    assert!(js.contains("syncStudioTopbarSummary"));
    assert!(js.contains("expandStudioTopbarForErrors"));
    assert!(js.contains("function clearFieldError("));
    assert!(js.contains("return { init, setFieldError, clearFieldError, syncAria };"));
    assert!(js.contains("FormValidationController.init(els.studioTopbarPanel)"));
    assert!(!js.contains("studio-import-btn"));
    assert!(!js.contains("studio-export-btn"));
    assert!(!js.contains("studio-import-file-input"));
    assert!(!js.contains("importScenarioJsonText"));
    assert!(!js.contains("window.confirm("));
    assert!(!js.contains("window.alert("));
    assert!(!js.contains("innerHTML"));
    assert!(!js.contains("https://"));
    assert!(!js.contains("http://"));

    // 2. /api/meta must redact sensitive headers and URL userinfo
    let meta_resp = client
        .get(format!("{base_url}/api/meta"))
        .send()
        .await
        .expect("GET /api/meta");
    assert_eq!(meta_resp.status(), StatusCode::OK);
    let meta: MetaResponse = meta_resp.json().await.expect("valid MetaResponse JSON");

    assert!(!meta.url.contains("secretpass"));
    assert!(!meta.url.contains("svc_user"));
    assert!(meta.url.contains("api.example.com/v1/query"));
    assert_eq!(meta.method, "POST");
    assert_eq!(meta.concurrency, 25);
    assert!(meta.has_body);
    assert_eq!(meta.body_size_bytes, r#"{"ping":true}"#.len());
    assert_eq!(
        meta.headers.get("authorization").map(String::as_str),
        Some("[REDACTED]")
    );
    assert_eq!(
        meta.headers.get("cookie").map(String::as_str),
        Some("[REDACTED]")
    );
    assert_eq!(
        meta.headers.get("x-api-key").map(String::as_str),
        Some("[REDACTED]")
    );
    assert_eq!(
        meta.headers.get("content-type").map(String::as_str),
        Some("application/json")
    );
    assert_eq!(
        meta.headers.get("x-trace-id").map(String::as_str),
        Some("trace-42")
    );

    // 3. /api/about and /api/changelog must return embedded version & changelog offline
    let about_resp = client
        .get(format!("{base_url}/api/about"))
        .send()
        .await
        .expect("GET /api/about");
    assert_eq!(about_resp.status(), StatusCode::OK);
    let about: AboutPayload = about_resp.json().await.expect("valid AboutPayload JSON");
    assert_eq!(about.name, APP_NAME);
    assert_eq!(about.version, APP_VERSION);
    assert!(about.release_count > 0);
    assert!(!about.os.is_empty());
    assert!(!about.arch.is_empty());
    let latest = about
        .latest_change
        .expect("latest_change should be populated from embedded CHANGELOG.md");
    assert_eq!(latest.version, APP_VERSION);
    assert!(!latest.notes.is_empty());
    assert!(!latest.sections.is_empty());

    let changelog_resp = client
        .get(format!("{base_url}/api/changelog"))
        .send()
        .await
        .expect("GET /api/changelog");
    assert_eq!(changelog_resp.status(), StatusCode::OK);
    let changelog: ChangelogPayload = changelog_resp
        .json()
        .await
        .expect("valid ChangelogPayload JSON");
    assert_eq!(changelog.current_version, APP_VERSION);
    assert!(changelog.raw_markdown.contains("# Changelog"));
    assert!(!changelog.releases.is_empty());
    assert_eq!(changelog.releases[0].version, latest.version);
    assert!(!changelog.releases[0].sections.is_empty());

    // Verify About dialog markup exists in index.html
    assert!(html.contains(r#"id="about-dialog""#));
    assert!(html.contains(r#"id="about-btn""#));

    server_handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn test_gui_sse_streaming_history_hydration_and_json_export() {
    let mock_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ping"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("pong")
                .set_delay(Duration::from_millis(5)),
        )
        .mount(&mock_server)
        .await;

    let mut headers = HeaderMap::new();
    headers.insert(
        HeaderName::from_static("authorization"),
        HeaderValue::from_static("Bearer export-secret"),
    );

    let config = BenchmarkConfig {
        url: Url::parse(&format!("{}/ping", mock_server.uri())).unwrap(),
        concurrency: 6,
        duration: Duration::from_millis(450),
        method: Method::GET,
        headers,
        body: None,
        timeout: Duration::from_secs(2),
        ramp_up: Duration::ZERO,
        output_json: None,
        output_csv: None,
        output_pdf: None,
        scenario: None,
        auth: None,
        single_target: None,
        setup: None,
    };

    let hub = Arc::new(TelemetryHub::with_options(
        config.duration,
        config.ramp_up,
        Duration::from_millis(40),
        500,
        64,
    ));

    let controller = TestController::from_config(config)
        .expect("controller should build")
        .with_telemetry_hub(Arc::clone(&hub));

    let server_handle = start_gui_server(
        Arc::clone(controller.config()),
        &ephemeral_gui_config(),
        Arc::clone(&hub),
        controller.counters(),
        controller.cancel_token(),
    )
    .await
    .expect("GUI server should start");

    let base_url = server_handle.url();
    let client = local_http_client();

    let sse_response = client
        .get(format!("{base_url}/api/stream"))
        .send()
        .await
        .expect("connect to /api/stream");
    assert_eq!(sse_response.status(), StatusCode::OK);

    let sse_task = tokio::spawn(read_sse_events(sse_response, Duration::from_secs(5)));
    let final_stats = controller.run().await.expect("benchmark run should succeed");
    let events = sse_task.await.expect("SSE task should join cleanly");

    let snapshot_events: Vec<TelemetrySnapshot> = events
        .iter()
        .filter(|(name, _)| name == "snapshot")
        .map(|(_, data)| serde_json::from_str(data).expect("valid TelemetrySnapshot SSE JSON"))
        .collect();
    assert!(
        !snapshot_events.is_empty(),
        "expected at least one SSE snapshot event during benchmark run"
    );

    let complete_payload = events
        .iter()
        .find(|(name, _)| name == "complete")
        .map(|(_, data)| data)
        .expect("expected final SSE complete event");
    let streamed_stats: BenchmarkStats =
        serde_json::from_str(complete_payload).expect("valid BenchmarkStats in complete event");
    assert_stats_match(&streamed_stats, &final_stats);
    assert!(final_stats.total_requests > 0);

    // Verify /api/history hydrates snapshots chronologically from t=0
    let history: Vec<TelemetrySnapshot> = client
        .get(format!("{base_url}/api/history"))
        .send()
        .await
        .expect("GET /api/history")
        .json()
        .await
        .expect("valid history array");
    assert!(!history.is_empty());
    for pair in history.windows(2) {
        assert!(pair[0].elapsed_secs <= pair[1].elapsed_secs);
    }

    // Verify /api/export/json returns a valid JsonReport with redacted headers
    let export_resp = client
        .get(format!("{base_url}/api/export/json"))
        .send()
        .await
        .expect("GET /api/export/json");
    assert_eq!(export_resp.status(), StatusCode::OK);
    let export_report: JsonReport = export_resp
        .json()
        .await
        .expect("exported JSON should deserialize into JsonReport");
    assert_stats_match(&export_report.stats, &final_stats);
    assert_eq!(
        export_report.headers.get("authorization").map(String::as_str),
        Some("[REDACTED]")
    );

    // Verify /api/export/csv returns RFC 4180 CSV with redacted headers
    let csv_resp = client
        .get(format!("{base_url}/api/export/csv"))
        .send()
        .await
        .expect("GET /api/export/csv");
    assert_eq!(csv_resp.status(), StatusCode::OK);
    assert!(csv_resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .starts_with("text/csv"));
    let csv_body = csv_resp.text().await.expect("CSV body text");
    assert!(!csv_body.contains("export-secret"));
    assert!(csv_body.contains("record_type,timestamp_ms,elapsed_secs"));
    assert!(csv_body.contains("\nsummary,") || csv_body.contains("\r\nsummary,"));

    // Verify /api/export/pdf returns valid PDF bytes with redacted headers
    let pdf_resp = client
        .get(format!("{base_url}/api/export/pdf"))
        .send()
        .await
        .expect("GET /api/export/pdf");
    assert_eq!(pdf_resp.status(), StatusCode::OK);
    assert_eq!(
        pdf_resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("application/pdf")
    );
    let pdf_bytes = pdf_resp.bytes().await.expect("PDF bytes");
    assert!(pdf_bytes.starts_with(b"%PDF-1.7"));
    let pdf_lossy = String::from_utf8_lossy(&pdf_bytes);
    assert!(pdf_lossy.trim_end().ends_with("%%EOF"));
    assert!(!pdf_lossy.contains("export-secret"));

    server_handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn test_gui_stop_endpoint_cancels_benchmark_gracefully() {
    let mock_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/work"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("ok")
                .set_delay(Duration::from_millis(5)),
        )
        .mount(&mock_server)
        .await;

    let config = BenchmarkConfig {
        url: Url::parse(&format!("{}/work", mock_server.uri())).unwrap(),
        concurrency: 8,
        duration: Duration::from_secs(10),
        method: Method::GET,
        headers: HeaderMap::new(),
        body: None,
        timeout: Duration::from_secs(2),
        ramp_up: Duration::ZERO,
        output_json: None,
        output_csv: None,
        output_pdf: None,
        scenario: None,
        auth: None,
        single_target: None,
        setup: None,
    };

    let hub = Arc::new(TelemetryHub::with_options(
        config.duration,
        config.ramp_up,
        Duration::from_millis(40),
        500,
        64,
    ));

    let controller = Arc::new(
        TestController::from_config(config)
            .expect("controller should build")
            .with_telemetry_hub(Arc::clone(&hub)),
    );

    let server_handle = start_gui_server(
        Arc::clone(controller.config()),
        &ephemeral_gui_config(),
        Arc::clone(&hub),
        controller.counters(),
        controller.cancel_token(),
    )
    .await
    .expect("GUI server should start");

    let base_url = server_handle.url();
    let client = local_http_client();

    let sse_resp = client
        .get(format!("{base_url}/api/stream"))
        .send()
        .await
        .expect("connect to /api/stream");
    let sse_task = tokio::spawn(read_sse_events(sse_resp, Duration::from_secs(5)));

    let run_controller = Arc::clone(&controller);
    let started = Instant::now();
    let run_task = tokio::spawn(async move { run_controller.run().await });

    // Wait until workers have recorded at least a few requests
    let deadline = Instant::now() + Duration::from_secs(2);
    while controller.counters().total_requests() == 0 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(
        controller.counters().total_requests() > 0,
        "expected benchmark to process requests before stopping"
    );

    let stop_resp = client
        .post(format!("{base_url}/api/stop"))
        .send()
        .await
        .expect("POST /api/stop");
    assert_eq!(stop_resp.status(), StatusCode::OK);
    let stop_body: serde_json::Value = stop_resp.json().await.unwrap();
    assert_eq!(stop_body["cancelled"], true);

    let stats = run_task
        .await
        .expect("controller task panicked")
        .expect("cancelled benchmark should return partial stats");
    let elapsed = started.elapsed();

    assert!(
        elapsed < Duration::from_secs(3),
        "stopping via /api/stop should terminate promptly (took {elapsed:?})"
    );
    assert!(stats.total_requests > 0);

    let events = sse_task.await.expect("SSE task should complete");
    let complete_payload = events
        .iter()
        .find(|(name, _)| name == "complete")
        .map(|(_, data)| data)
        .expect("SSE stream should emit complete event on stop");
    let streamed_stats: BenchmarkStats = serde_json::from_str(complete_payload).unwrap();
    assert_stats_match(&streamed_stats, &stats);

    server_handle.shutdown().await;
}

#[tokio::test]
async fn test_gui_cli_mode_with_stores_serves_redacted_presets_and_runs() {
    let dir = TempDir::new().expect("temp dir");
    let presets = Arc::new(PresetStore::load_from_dir(dir.path().to_path_buf()).unwrap());
    let run_history = Arc::new(RunManager::load_from_dir(dir.path().to_path_buf()).unwrap());

    let secret_input = BenchmarkConfigInput {
        url: "https://svc:cli-secret@api.example.com/v1/health".to_string(),
        method: HttpMethod::Post,
        concurrency: 20,
        duration: "10s".to_string(),
        headers: vec![HeaderEntry {
            name: "Authorization".to_string(),
            value: "Bearer super-secret-preset-token".to_string(),
            enabled: true,
        }],
        ..Default::default()
    };
    presets
        .create(PresetUpsertRequest {
            name: "CLI Preset".to_string(),
            description: None,
            config: secret_input.clone(),
        })
        .unwrap();

    let runtime_cfg = BenchmarkConfig {
        url: Url::parse("https://svc:cli-secret@api.example.com/v1/health").unwrap(),
        concurrency: 20,
        duration: Duration::from_secs(10),
        method: Method::POST,
        headers: HeaderMap::new(),
        body: None,
        timeout: Duration::from_secs(2),
        ramp_up: Duration::ZERO,
        output_json: None,
        output_csv: None,
        output_pdf: None,
        scenario: None,
        auth: None,
        single_target: None,
        setup: None,
    };
    let archived_id = "cli-archived-1".to_string();
    run_history.record_completed_run(CompletedRunRecord {
        run_id: archived_id.clone(),
        timestamp: "2026-12-04T12:00:00Z".to_string(),
        preset_name: Some("CLI Preset".to_string()),
        meta: meta_from_config(
            &runtime_cfg,
            TelemetryPhase::Completed,
            GuiMode::Cli,
            Some(archived_id.clone()),
            Some("CLI Preset".to_string()),
            None,
        ),
        stats: Some(BenchmarkStats {
            total_duration_secs: 10.0,
            total_requests: 1000,
            successful_requests: 1000,
            client_errors: 0,
            server_errors: 0,
            other_statuses: 0,
            transport_errors: 0,
            requests_per_sec: 100.0,
            total_bytes: 50_000,
            bytes_per_sec: 5_000.0,
            latencies: LatencyDistribution::default(),
            status_distribution: Default::default(),
            error_breakdown: Default::default(),
            scenario_stats: None,
            auth_acquisitions: 0,
            auth_refreshes: 0,
            auth_failures: 0,
            setup_steps_executed: 0,
        }),
        snapshots: Vec::new(),
        error_message: None,
        config_redacted: secret_input,
    });

    let hub = Arc::new(TelemetryHub::new(runtime_cfg.duration, runtime_cfg.ramp_up));
    let server_handle = start_gui_server_with_stores(
        Arc::new(runtime_cfg),
        &ephemeral_gui_config(),
        hub,
        Arc::new(LiveCounters::new()),
        CancellationToken::new(),
        Some(presets),
        Some(run_history),
    )
    .await
    .expect("CLI GUI server with stores should start");

    let base_url = server_handle.url();
    let client = local_http_client();

    let presets_payload: PresetsPayload = client
        .get(format!("{base_url}/api/presets"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(presets_payload.presets.len(), 1);
    assert!(!presets_payload.presets[0].config.url.contains("cli-secret"));
    assert_eq!(
        presets_payload.presets[0].config.headers[0].value,
        "[REDACTED]"
    );

    let runs: Vec<CompletedRunSummary> = client
        .get(format!("{base_url}/api/runs"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].run_id, archived_id);

    let export_resp = client
        .get(format!("{base_url}/api/export/json?run_id={archived_id}"))
        .send()
        .await
        .unwrap();
    assert_eq!(export_resp.status(), StatusCode::OK);
    let report: JsonReport = export_resp.json().await.unwrap();
    assert_eq!(report.stats.total_requests, 1000);

    let missing_export = client
        .get(format!("{base_url}/api/export/json?run_id=unknown-id"))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_export.status(), StatusCode::NOT_FOUND);

    server_handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_interactive_auth_test_endpoint_session_guard_and_redaction() {
    let auth_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "interactive-auth-test-secret-jwt-999",
            "expires_in": 900
        })))
        .mount(&auth_server)
        .await;

    Mock::given(method("POST"))
        .and(path("/oauth/fail"))
        .respond_with(ResponseTemplate::new(401).set_body_string("bad client credentials"))
        .mount(&auth_server)
        .await;

    let dir = TempDir::new().expect("temp dir");
    let presets = Arc::new(PresetStore::load_from_dir(dir.path().to_path_buf()).unwrap());
    let manager = Arc::new(RunManager::new());
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    let handle = start_interactive_gui_server(
        addr,
        Arc::clone(&manager),
        Arc::clone(&presets),
        None,
        None,
    )
    .await
    .expect("interactive server should start");

    let base_url = handle.url();
    let token = handle.session_token().to_string();
    let client = local_http_client();

    let payload = BenchmarkConfigInput {
        url: format!("{}/v1/orders", auth_server.uri()),
        auth: Some(AuthConfigInput {
            enabled: true,
            source: rusty_loader::auth::AuthSource::HttpEndpoint,
            method: HttpMethod::Post,
            url: "/oauth/token".to_string(),
            headers: Vec::new(),
            body_mode: AuthBodyMode::FormUrlEncoded,
            form_fields: vec![
                AuthFormField {
                    key: "grant_type".to_string(),
                    value: "client_credentials".to_string(),
                    sensitive: false,
                    enabled: true,
                },
                AuthFormField {
                    key: "client_secret".to_string(),
                    value: "test-btn-secret".to_string(),
                    sensitive: true,
                    enabled: true,
                },
            ],
            body: None,
            body_file: None,
            token_source: ExtractorSource::JsonPath {
                path: "$.access_token".to_string(),
            },
            variable_name: "access_token".to_string(),
            injection: TokenInjection::BearerHeader,
            scope: AuthScope::RunShared,
            expiry: TokenExpiryPolicy {
                expires_in_path: Some("$.expires_in".to_string()),
                ..Default::default()
            },
            timeout: None,
        }),
        ..Default::default()
    };

    // 1. Unauthenticated call must fail with 401
    let unauth = client
        .post(format!("{base_url}/api/auth/test"))
        .json(&payload)
        .send()
        .await
        .expect("unauth /api/auth/test");
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // 2. Authenticated call returns redacted AuthTestResponse
    let ok_resp = client
        .post(format!("{base_url}/api/auth/test"))
        .header("X-RL-Session", &token)
        .json(&payload)
        .send()
        .await
        .expect("auth /api/auth/test");
    assert_eq!(ok_resp.status(), StatusCode::OK);
    let ok_raw = ok_resp.text().await.unwrap();
    assert!(!ok_raw.contains("interactive-auth-test-secret-jwt-999"));
    assert!(!ok_raw.contains("test-btn-secret"));

    let parsed: AuthTestResponse = serde_json::from_str(&ok_raw).expect("valid AuthTestResponse");
    assert!(parsed.passed);
    assert_eq!(parsed.status_code, Some(200));
    assert_eq!(
        parsed.token_length,
        Some("interactive-auth-test-secret-jwt-999".len())
    );
    assert!(parsed
        .token_preview_redacted
        .as_deref()
        .unwrap_or("")
        .contains("[REDACTED"));
    assert_eq!(parsed.expires_in_secs, Some(900));
    assert!(parsed.error.is_none());

    // 3. Failing auth endpoint reports passed = false cleanly
    let mut fail_payload = payload.clone();
    fail_payload.auth.as_mut().unwrap().url = "/oauth/fail".to_string();
    let fail_resp: AuthTestResponse = client
        .post(format!("{base_url}/api/auth/test"))
        .header("X-RL-Session", &token)
        .json(&fail_payload)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!fail_resp.passed);
    assert_eq!(fail_resp.status_code, Some(401));
    assert!(fail_resp.error.is_some());

    // 3b. StaticToken, File, and EnvVar sources work via /api/auth/test
    let static_raw = client
        .post(format!("{base_url}/api/auth/test"))
        .header("X-RL-Session", &token)
        .json(&serde_json::json!({
            "enabled": true,
            "source": { "type": "static_token", "value": "gui-static-secret-abc" },
            "variable_name": "access_token",
            "injection": { "type": "bearer_header" }
        }))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(!static_raw.contains("gui-static-secret-abc"));
    let static_json: serde_json::Value = serde_json::from_str(&static_raw).unwrap();
    assert_eq!(static_json["passed"], true);
    assert!(static_json["status_code"].is_null());

    let tok_file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(tok_file.path(), "gui-file-token-xyz\n").unwrap();
    let file_resp: AuthTestResponse = client
        .post(format!("{base_url}/api/auth/test"))
        .header("X-RL-Session", &token)
        .json(&serde_json::json!({
            "enabled": true,
            "source": { "type": "file", "path": tok_file.path(), "format": "raw" },
            "variable_name": "access_token",
            "injection": { "type": "bearer_header" }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(file_resp.passed);
    assert_eq!(file_resp.status_code, None);

    const GUI_ENV_VAR: &str = "RL_TEST_ENV_TOKEN_GUI_3";
    std::env::set_var(GUI_ENV_VAR, "gui-env-token-456");
    let env_resp: AuthTestResponse = client
        .post(format!("{base_url}/api/auth/test"))
        .header("X-RL-Session", &token)
        .json(&serde_json::json!({
            "enabled": true,
            "source": { "type": "env_var", "name": GUI_ENV_VAR },
            "variable_name": "access_token",
            "injection": { "type": "bearer_header" }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    std::env::remove_var(GUI_ENV_VAR);
    assert!(env_resp.passed);
    assert_eq!(env_resp.status_code, None);

    // 3c. /api/runs/validate surfaces redundant Authorization header warning
    let conflict_json: serde_json::Value = client
        .post(format!("{base_url}/api/runs/validate"))
        .header("X-RL-Session", &token)
        .json(&serde_json::json!({
            "mode": "single",
            "url": "https://api.example.com/v1/orders",
            "headers": [{ "name": "Authorization", "value": "Bearer manual", "enabled": true }],
            "auth": {
                "enabled": true,
                "source": { "type": "static_token", "value": "tok" },
                "injection": { "type": "bearer_header" }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(conflict_json["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .any(|w| w.as_str().unwrap_or("").contains("Redundant Authorization header")));

    // 4. MetaResponse for compiled auth + setup_steps exposes redacted AuthMetaSummary
    let compiled = BenchmarkConfig::from_input(payload).expect("compile config");
    let meta = meta_from_config(&compiled, TelemetryPhase::Idle, GuiMode::Interactive, None, None, None);
    assert_eq!(meta.setup_step_count, 0);
    let auth_meta = meta.auth.expect("auth summary on MetaResponse");
    assert!(auth_meta.enabled);
    assert_eq!(auth_meta.variable_name, "access_token");
    assert!(!auth_meta.target_preview.contains("test-btn-secret"));

    manager.shutdown().await;
    handle.shutdown().await;
}

#[tokio::test]
async fn test_interactive_openapi_inspect_and_generate_endpoints() {
    let dir = TempDir::new().unwrap();
    let manager = Arc::new(RunManager::load_from_dir(dir.path().to_path_buf()).unwrap());
    let presets = Arc::new(PresetStore::load_from_dir(dir.path().to_path_buf()).unwrap());

    let handle = start_interactive_gui_server(
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        Arc::clone(&manager),
        Arc::clone(&presets),
        None,
        None,
    )
    .await
    .expect("interactive server binds");

    let base_url = handle.url();
    let token = handle.session_token().to_string();
    let client = local_http_client();

    let spec_yaml = r#"
openapi: 3.0.3
info:
  title: Interactive API
  version: 1.2.0
servers:
  - url: https://api.interactive.example/v1
paths:
  /auth/login:
    post:
      operationId: loginUser
      security: []
      responses:
        "200":
          description: ok
  /pets:
    get:
      operationId: listPets
      tags: [Pets]
      responses:
        "200":
          description: ok
    post:
      operationId: createPet
      tags: [Pets]
      requestBody:
        content:
          application/json:
            schema:
              type: object
              properties:
                name:
                  type: string
                  example: Mochi
      responses:
        "201":
          description: created
"#;

    // 1. Unauthenticated /api/openapi/inspect must return 401
    let unauth = client
        .post(format!("{base_url}/api/openapi/inspect"))
        .json(&serde_json::json!({ "content": spec_yaml }))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // 2. Authenticated /api/openapi/inspect parses YAML spec and returns catalog
    let inspect_resp = client
        .post(format!("{base_url}/api/openapi/inspect"))
        .header("X-RL-Session", &token)
        .json(&serde_json::json!({
            "content": spec_yaml,
            "filename": "pets.yaml"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(inspect_resp.status(), StatusCode::OK);
    let inspect_json: serde_json::Value = inspect_resp.json().await.unwrap();
    assert_eq!(inspect_json["catalog"]["title"], "Interactive API");
    assert_eq!(inspect_json["catalog"]["operations"].as_array().unwrap().len(), 3);
    assert_eq!(inspect_json["catalog"]["auth_candidates"].as_array().unwrap().len(), 1);
    assert_eq!(inspect_json["catalog"]["auth_candidates"][0]["path"], "/auth/login");

    // 3. Authenticated /api/openapi/generate produces Sequence BenchmarkConfigInput
    let gen_resp = client
        .post(format!("{base_url}/api/openapi/generate"))
        .header("X-RL-Session", &token)
        .json(&serde_json::json!({
            "content": spec_yaml,
            "filename": "pets.yaml",
            "options": {
                "target_mode": "sequence",
                "selected_operations": ["createPet", "listPets"],
                "server_url": "https://override.example/v2",
                "include_optional_params": false,
                "generate_example_bodies": true,
                "auth_strategy": { "type": "dynamic_endpoint", "token_url": null },
                "auth_operation": "loginUser"
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(gen_resp.status(), StatusCode::OK);
    let gen_json: serde_json::Value = gen_resp.json().await.unwrap();
    assert_eq!(gen_json["config"]["mode"], "sequence");
    assert_eq!(gen_json["config"]["auth"]["enabled"], true);
    assert_eq!(gen_json["config"]["auth"]["source"]["type"], "http_endpoint");
    assert_eq!(gen_json["config"]["auth"]["url"], "/auth/login");
    assert_eq!(
        gen_json["config"]["scenario"]["base_url"],
        "https://override.example/v2"
    );
    let steps = gen_json["config"]["scenario"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0]["id"], "create_pet");
    assert_eq!(steps[1]["id"], "list_pets");

    // 4. Invalid spec returns 400 BAD_REQUEST
    let bad_resp = client
        .post(format!("{base_url}/api/openapi/inspect"))
        .header("X-RL-Session", &token)
        .json(&serde_json::json!({
            "content": "{\"swagger\":\"2.0\"}",
            "filename": "legacy.json"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

    manager.shutdown().await;
    handle.shutdown().await;
}

#[test]
fn test_gui_form_validation_controller_method_contract() {
    let js = include_str!("../src/gui/assets/app.js");

    let controller_start = js
        .find("const FormValidationController = (() => {")
        .expect("FormValidationController definition must exist in app.js");
    let controller_slice = &js[controller_start..];
    let return_marker = "return {";
    let return_offset = controller_slice
        .find(return_marker)
        .expect("FormValidationController must have a return statement");
    let after_return = &controller_slice[return_offset + return_marker.len()..];
    let return_end = after_return
        .find("};")
        .expect("FormValidationController return object must terminate with };");
    let exported_raw = &after_return[..return_end];
    let exported_methods: std::collections::HashSet<&str> = exported_raw
        .split(',')
        .map(|s| s.trim().split(':').next().unwrap_or("").trim())
        .filter(|s| !s.is_empty())
        .collect();

    assert!(
        exported_methods.contains("clearFieldError"),
        "FormValidationController must export clearFieldError; exported: {exported_methods:?}"
    );

    let call_prefix = "FormValidationController.";
    let mut called_methods = std::collections::HashSet::new();
    let mut search_from = 0;
    while let Some(pos) = js[search_from..].find(call_prefix) {
        let method_start = search_from + pos + call_prefix.len();
        let rest = &js[method_start..];
        let method_end = rest
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(rest.len());
        let method_name = &rest[..method_end];
        if !method_name.is_empty() && rest[method_end..].trim_start().starts_with('(') {
            called_methods.insert(method_name);
        }
        search_from = method_start + method_end;
    }

    assert!(
        called_methods.contains("clearFieldError"),
        "expected at least one FormValidationController.clearFieldError(...) call site"
    );
    for method in &called_methods {
        assert!(
            exported_methods.contains(method),
            "FormValidationController.{method}() is called in app.js but not exported in {exported_methods:?}"
        );
    }
}

#[tokio::test]
async fn test_interactive_preflight_endpoint_auth_preview_reuse_and_no_history_pollution() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let mock_api = MockServer::start().await;
    let auth_hits = Arc::new(AtomicUsize::new(0));
    let auth_hits_clone = Arc::clone(&auth_hits);
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .respond_with(move |_req: &wiremock::Request| {
            auth_hits_clone.fetch_add(1, Ordering::SeqCst);
            ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "access_token": "ephemeral-preview-secret-777",
                "expires_in": 300
            }))
        })
        .mount(&mock_api)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/ping"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-probe", "ok")
                .set_body_json(serde_json::json!({ "ok": true })),
        )
        .mount(&mock_api)
        .await;

    let tmp = TempDir::new().unwrap();
    let manager = Arc::new(RunManager::load_from_dir(tmp.path().to_path_buf()).unwrap());
    let presets = Arc::new(PresetStore::load_from_dir(tmp.path().to_path_buf()).unwrap());
    let bind: SocketAddr = (IpAddr::V4(Ipv4Addr::LOCALHOST), 0).into();

    let handle = start_interactive_gui_server(bind, Arc::clone(&manager), presets, None, None)
        .await
        .expect("interactive server starts");
    let base_url = handle.url();
    let token = handle.session_token().to_string();
    let client = local_http_client();

    let cfg = BenchmarkConfigInput {
        url: format!("{}/v1/ping", mock_api.uri()),
        method: HttpMethod::Get,
        auth: Some(AuthConfigInput {
            enabled: true,
            method: HttpMethod::Post,
            url: "/oauth/token".to_string(),
            variable_name: "access_token".to_string(),
            injection: TokenInjection::BearerHeader,
            scope: AuthScope::RunShared,
            expiry: TokenExpiryPolicy::default(),
            ..Default::default()
        }),
        ..Default::default()
    };

    // 1. Must enforce session authentication
    let unauth_resp = client
        .post(format!("{base_url}/api/preflight/test"))
        .json(&serde_json::json!({
            "config": cfg,
            "target": { "mode": "single_event", "phase": "single_target" }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

    // 2. First authenticated call acquires token
    let first_resp = client
        .post(format!("{base_url}/api/preflight/test"))
        .header("X-RL-Session", &token)
        .json(&serde_json::json!({
            "config": cfg,
            "target": { "mode": "single_event", "phase": "single_target" },
            "include_auth": true,
            "reuse_preview_token": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(first_resp.status(), StatusCode::OK);
    let first_text = first_resp.text().await.unwrap();
    assert!(
        !first_text.contains("ephemeral-preview-secret-777"),
        "preflight response must redact acquired token"
    );
    let first_json: serde_json::Value = serde_json::from_str(&first_text).unwrap();
    assert_eq!(first_json["completed"], true);
    assert_eq!(first_json["reused_preview_token"], false);
    assert_eq!(auth_hits.load(Ordering::SeqCst), 1);

    // 3. Second call with reuse_preview_token=true reuses ephemeral server-side token
    let second_resp = client
        .post(format!("{base_url}/api/preflight/test"))
        .header("X-RL-Session", &token)
        .json(&serde_json::json!({
            "config": cfg,
            "target": { "mode": "single_event", "phase": "single_target" },
            "include_auth": true,
            "reuse_preview_token": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(second_resp.status(), StatusCode::OK);
    let second_json: serde_json::Value = second_resp.json().await.unwrap();
    assert_eq!(second_json["completed"], true);
    assert_eq!(second_json["reused_preview_token"], true);
    assert_eq!(auth_hits.load(Ordering::SeqCst), 1);

    // 4. Pre-flight calls must NOT pollute run history
    let runs_resp = client
        .get(format!("{base_url}/api/runs"))
        .header("X-RL-Session", &token)
        .send()
        .await
        .unwrap();
    assert_eq!(runs_resp.status(), StatusCode::OK);
    let runs: Vec<CompletedRunSummary> = runs_resp.json().await.unwrap();
    assert!(runs.is_empty(), "preflight tests must not record run history");

    manager.shutdown().await;
    handle.shutdown().await;
}
