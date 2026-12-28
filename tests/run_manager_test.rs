#![cfg(feature = "gui")]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::StatusCode;
use rusty_loader::auth::{
    AuthBodyMode, AuthConfigInput, AuthFormField, AuthScope, TokenExpiryPolicy, TokenInjection,
};
use rusty_loader::cli::HttpMethod;
use rusty_loader::config::{BenchmarkConfigInput, BodyMode, HeaderEntry, ValidationReport};
use rusty_loader::gui::{
    meta_from_config, start_interactive_gui_server, CompletedRunRecord, CompletedRunSummary,
    GuiMode, InteractiveServerHandle, MetaResponse, RunManager,
};
use rusty_loader::metrics::{BenchmarkStats, TelemetryPhase};
use rusty_loader::presets::{PresetStore, PresetsPayload, SavedPreset};
use rusty_loader::reporter::JsonReport;
use rusty_loader::scenario::{
    ApiStepInput, ExtractorSource, RequestMode, StepAssertionsInput, StepFailurePolicy,
    StepLifecyclePhase,
};
use tempfile::TempDir;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn local_client(follow_redirects: bool) -> reqwest::Client {
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(5));
    if !follow_redirects {
        builder = builder.redirect(reqwest::redirect::Policy::none());
    }
    builder.build().expect("local reqwest client")
}

async fn start_test_interactive_server() -> (
    InteractiveServerHandle,
    Arc<RunManager>,
    Arc<PresetStore>,
    TempDir,
) {
    let dir = TempDir::new().expect("temp dir");
    let presets = Arc::new(
        PresetStore::load_from_dir(dir.path().to_path_buf()).expect("load temp presets store"),
    );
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

    (handle, manager, presets, dir)
}

async fn read_sse_until_two_completes(
    mut response: reqwest::Response,
    timeout_dur: Duration,
) -> Vec<(String, String)> {
    let mut buffer = String::new();
    let mut events = Vec::new();
    let mut complete_count = 0usize;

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
                    if event_name == "complete" {
                        complete_count += 1;
                    }
                    events.push((event_name, payload));
                    if complete_count >= 2 {
                        return events;
                    }
                }
            }
        }
        events
    };

    tokio::time::timeout(timeout_dur, read_fut)
        .await
        .expect("timed out waiting for multi-run SSE events")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn test_interactive_session_auth_and_bootstrap() {
    let (handle, manager, _presets, _dir) = start_test_interactive_server().await;
    let base_url = handle.url();
    let unauth_client = local_client(true);

    // Public read metadata returns idle interactive state
    let meta: MetaResponse = unauth_client
        .get(format!("{base_url}/api/meta"))
        .send()
        .await
        .expect("GET /api/meta")
        .json()
        .await
        .expect("valid meta JSON");
    assert_eq!(meta.phase, TelemetryPhase::Idle);

    // Mutating and sensitive endpoints reject missing token with 401
    for (m, p) in [
        ("POST", "/api/runs/validate"),
        ("POST", "/api/runs"),
        ("POST", "/api/stop"),
        ("GET", "/api/presets"),
        ("POST", "/api/presets"),
        ("GET", "/api/runs"),
        ("GET", "/api/export/json"),
        ("POST", "/api/dialog/open-body-file"),
    ] {
        let req = match m {
            "POST" => unauth_client
                .post(format!("{base_url}{p}"))
                .json(&serde_json::json!({})),
            _ => unauth_client.get(format!("{base_url}{p}")),
        };
        let resp = req.send().await.expect("unauth request");
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "expected 401 for unauthenticated {m} {p}"
        );
    }

    // Header authentication works; desktop-only native dialog returns 501 when dialog bridge is None
    let dialog_resp = unauth_client
        .post(format!("{base_url}/api/dialog/open-body-file"))
        .header("X-RL-Session", handle.session_token())
        .send()
        .await
        .expect("dialog call with header token");
    assert_eq!(dialog_resp.status(), StatusCode::NOT_IMPLEMENTED);

    // Cookie bootstrap via tokenized URL sets HttpOnly SameSite=Strict cookie and redirects to /
    let no_redir_client = local_client(false);
    let boot_resp = no_redir_client
        .get(handle.tokenized_url())
        .send()
        .await
        .expect("bootstrap GET /?token=...");
    assert_eq!(boot_resp.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        boot_resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok()),
        Some("/")
    );
    let set_cookie = boot_resp
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .expect("Set-Cookie header should be present");
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("SameSite=Strict"));
    let cookie_pair = set_cookie
        .split(';')
        .next()
        .expect("cookie key=value")
        .trim()
        .to_string();

    let presets_resp = unauth_client
        .get(format!("{base_url}/api/presets"))
        .header(reqwest::header::COOKIE, cookie_pair)
        .send()
        .await
        .expect("GET /api/presets with session cookie");
    assert_eq!(presets_resp.status(), StatusCode::OK);

    manager.shutdown().await;
    handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn test_interactive_validation_and_multi_run_lifecycle_with_sse() {
    let mock_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ok"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("ok")
                .set_delay(Duration::from_millis(5)),
        )
        .mount(&mock_server)
        .await;

    let (handle, manager, _presets, _dir) = start_test_interactive_server().await;
    let base_url = handle.url();
    let token = handle.session_token().to_string();
    let client = local_client(true);

    // 1. Validate raw JSON payload (verifies uppercase method serialization/deserialization) and invalid config
    let valid_raw = serde_json::json!({
        "url": format!("{}/ok", mock_server.uri()),
        "method": "POST",
        "concurrency": 10,
        "duration": "5s",
        "ramp_up": "0s",
        "timeout": "1000ms",
        "headers": [],
        "body_mode": "raw",
        "body": "{\"hello\":\"world\"}"
    });
    let valid_raw_resp = client
        .post(format!("{base_url}/api/runs/validate"))
        .header("X-RL-Session", &token)
        .json(&valid_raw)
        .send()
        .await
        .expect("validate raw JSON config");
    assert_eq!(valid_raw_resp.status(), StatusCode::OK);
    let valid_raw_json: serde_json::Value = valid_raw_resp.json().await.unwrap();
    assert_eq!(valid_raw_json["valid"], true);

    // Invalid config -> valid = false with field errors
    let bad_cfg = BenchmarkConfigInput {
        url: "ftp://invalid.example.com".to_string(),
        concurrency: 0,
        duration: "10s".to_string(),
        ramp_up: "20s".to_string(),
        timeout: "0ms".to_string(),
        ..Default::default()
    };
    let bad_val_resp = client
        .post(format!("{base_url}/api/runs/validate"))
        .header("X-RL-Session", &token)
        .json(&bad_cfg)
        .send()
        .await
        .expect("validate bad config");
    assert_eq!(bad_val_resp.status(), StatusCode::OK);
    let bad_val_json: serde_json::Value = bad_val_resp.json().await.unwrap();
    assert_eq!(bad_val_json["valid"], false);
    assert!(bad_val_json["field_errors"]["url"].is_string());
    assert!(bad_val_json["field_errors"]["concurrency"].is_string());
    assert!(bad_val_json["field_errors"]["ramp_up"].is_string());

    // Invalid POST /api/runs returns 400
    let start_bad = client
        .post(format!("{base_url}/api/runs"))
        .header("X-RL-Session", &token)
        .json(&serde_json::json!({ "config": bad_cfg }))
        .send()
        .await
        .expect("start bad config");
    assert_eq!(start_bad.status(), StatusCode::BAD_REQUEST);
    let validation: ValidationReport =
        serde_json::from_value(start_bad.json::<serde_json::Value>().await.unwrap()["validation"].clone())
            .unwrap();
    assert!(!validation.valid);

    // 2. Connect persistent multi-run SSE stream
    let sse_resp = client
        .get(format!("{base_url}/api/stream"))
        .send()
        .await
        .expect("connect SSE");
    assert_eq!(sse_resp.status(), StatusCode::OK);
    let sse_task = tokio::spawn(read_sse_until_two_completes(
        sse_resp,
        Duration::from_secs(10),
    ));

    // 3. Start Run 1 (500ms) with sensitive Authorization header and auto-export CSV/PDF paths
    let auto_dir = TempDir::new().expect("auto-export temp dir");
    let auto_csv = auto_dir.path().join("auto/run1.csv");
    let auto_pdf = auto_dir.path().join("auto/run1.pdf");
    let run1_cfg = BenchmarkConfigInput {
        url: format!("{}/ok", mock_server.uri()),
        method: HttpMethod::Get,
        concurrency: 6,
        duration: "500ms".to_string(),
        ramp_up: "0s".to_string(),
        timeout: "2s".to_string(),
        headers: vec![HeaderEntry {
            name: "Authorization".to_string(),
            value: "Bearer top-secret-run1".to_string(),
            enabled: true,
        }],
        body_mode: BodyMode::None,
        body: None,
        body_file: None,
        output_json: None,
        output_csv: Some(auto_csv.clone()),
        output_pdf: Some(auto_pdf.clone()),
        ..Default::default()
    };

    let start1 = client
        .post(format!("{base_url}/api/runs"))
        .header("X-RL-Session", &token)
        .json(&serde_json::json!({ "config": run1_cfg, "preset_name": "Smoke Run 1" }))
        .send()
        .await
        .expect("start run 1");
    assert_eq!(start1.status(), StatusCode::ACCEPTED);
    let run1_id = start1.json::<serde_json::Value>().await.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_string();

    // Starting an overlapping run while Run 1 is active must return 409 Conflict
    let overlap = client
        .post(format!("{base_url}/api/runs"))
        .header("X-RL-Session", &token)
        .json(&serde_json::json!({ "config": run1_cfg }))
        .send()
        .await
        .expect("overlapping start");
    assert_eq!(overlap.status(), StatusCode::CONFLICT);

    // Wait for Run 1 to finish and appear in /api/runs
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let runs: Vec<CompletedRunSummary> = client
            .get(format!("{base_url}/api/runs"))
            .header("X-RL-Session", &token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if runs.len() == 1 {
            assert_eq!(runs[0].run_id, run1_id);
            assert_eq!(runs[0].preset_name.as_deref(), Some("Smoke Run 1"));
            assert!(runs[0].total_requests > 0);
            break;
        }
        assert!(Instant::now() < deadline, "timed out waiting for Run 1");
        tokio::time::sleep(Duration::from_millis(40)).await;
    }

    // Verify interactive run auto-exported redacted CSV & PDF files on completion
    let auto_csv_raw = std::fs::read_to_string(&auto_csv).expect("auto-exported csv should exist");
    assert!(!auto_csv_raw.contains("top-secret-run1"));
    assert!(auto_csv_raw.contains("record_type,timestamp_ms,elapsed_secs"));
    let auto_pdf_bytes = std::fs::read(&auto_pdf).expect("auto-exported pdf should exist");
    assert!(auto_pdf_bytes.starts_with(b"%PDF-1.7"));
    assert!(!String::from_utf8_lossy(&auto_pdf_bytes).contains("top-secret-run1"));

    // Verify Run 1 export redacts Authorization header across JSON, CSV, and PDF
    let unauth_csv = client
        .get(format!("{base_url}/api/export/csv?run_id={run1_id}"))
        .send()
        .await
        .expect("unauthenticated csv request");
    assert_eq!(unauth_csv.status(), StatusCode::UNAUTHORIZED);

    let unauth_pdf = client
        .get(format!("{base_url}/api/export/pdf?run_id={run1_id}"))
        .send()
        .await
        .expect("unauthenticated pdf request");
    assert_eq!(unauth_pdf.status(), StatusCode::UNAUTHORIZED);

    let unauth_save_dialog = client
        .post(format!("{base_url}/api/dialog/save-report"))
        .json(&serde_json::json!({ "format": "pdf", "run_id": run1_id }))
        .send()
        .await
        .expect("unauthenticated save-report request");
    assert_eq!(unauth_save_dialog.status(), StatusCode::UNAUTHORIZED);

    let export_report: JsonReport = client
        .get(format!("{base_url}/api/export/json?run_id={run1_id}"))
        .header("X-RL-Session", &token)
        .send()
        .await
        .expect("export run 1")
        .json()
        .await
        .expect("valid JsonReport");
    assert_eq!(
        export_report.headers.get("authorization").map(String::as_str),
        Some("[REDACTED]")
    );

    let csv_resp = client
        .get(format!("{base_url}/api/export/csv?run_id={run1_id}"))
        .header("X-RL-Session", &token)
        .send()
        .await
        .expect("export run 1 csv");
    assert_eq!(csv_resp.status(), StatusCode::OK);
    let csv_text = csv_resp.text().await.expect("csv body");
    assert!(!csv_text.contains("top-secret-run1"));
    assert!(csv_text.contains("record_type,timestamp_ms,elapsed_secs"));
    assert!(csv_text.contains("\nsummary,") || csv_text.contains("\r\nsummary,"));

    let pdf_resp = client
        .get(format!("{base_url}/api/export/pdf?run_id={run1_id}"))
        .header("X-RL-Session", &token)
        .send()
        .await
        .expect("export run 1 pdf");
    assert_eq!(pdf_resp.status(), StatusCode::OK);
    let pdf_bytes = pdf_resp.bytes().await.expect("pdf bytes");
    assert!(pdf_bytes.starts_with(b"%PDF-1.7"));
    assert!(!String::from_utf8_lossy(&pdf_bytes).contains("top-secret-run1"));

    // Without a native desktop event loop, /api/dialog/save-report returns 501 Not Implemented (authenticated)
    let dialog_resp = client
        .post(format!("{base_url}/api/dialog/save-report"))
        .header("X-RL-Session", &token)
        .json(&serde_json::json!({ "format": "csv", "run_id": run1_id }))
        .send()
        .await
        .expect("POST /api/dialog/save-report");
    assert_eq!(dialog_resp.status(), StatusCode::NOT_IMPLEMENTED);

    // 4. Start Run 2 sequentially in the same app session
    let mut run2_cfg = run1_cfg.clone();
    run2_cfg.duration = "400ms".to_string();
    let start2 = client
        .post(format!("{base_url}/api/runs"))
        .header("X-RL-Session", &token)
        .json(&serde_json::json!({ "config": run2_cfg, "preset_name": "Smoke Run 2" }))
        .send()
        .await
        .expect("start run 2");
    assert_eq!(start2.status(), StatusCode::ACCEPTED);

    let sse_events = sse_task.await.expect("SSE task should complete cleanly");
    let started_count = sse_events
        .iter()
        .filter(|(name, _)| name == "run_started")
        .count();
    let complete_events: Vec<&String> = sse_events
        .iter()
        .filter(|(name, _)| name == "complete")
        .map(|(_, data)| data)
        .collect();
    assert!(
        sse_events.iter().any(|(name, _)| name == "state"),
        "expected initial state SSE event"
    );
    assert_eq!(started_count, 2, "expected 2 run_started SSE events");
    assert_eq!(complete_events.len(), 2, "expected 2 complete SSE events");

    for payload in complete_events {
        let val: serde_json::Value = serde_json::from_str(payload).unwrap();
        let stats: BenchmarkStats = serde_json::from_value(val["stats"].clone()).unwrap();
        assert!(stats.total_requests > 0);
    }

    let runs: Vec<CompletedRunSummary> = client
        .get(format!("{base_url}/api/runs"))
        .header("X-RL-Session", &token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(runs.len(), 2);

    manager.shutdown().await;
    handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn test_interactive_stop_run_and_presets_http_crud() {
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

    let (handle, manager, _presets, _dir) = start_test_interactive_server().await;
    let base_url = handle.url();
    let token = handle.session_token().to_string();
    let client = local_client(true);

    // 1. Preset CRUD over HTTP
    let cfg = BenchmarkConfigInput {
        url: format!("{}/work", mock_server.uri()),
        concurrency: 6,
        duration: "10s".to_string(),
        ..Default::default()
    };

    let created: SavedPreset = client
        .post(format!("{base_url}/api/presets"))
        .header("X-RL-Session", &token)
        .json(&serde_json::json!({
            "name": "HTTP Preset",
            "description": "Created over REST",
            "config": cfg
        }))
        .send()
        .await
        .expect("POST /api/presets")
        .json()
        .await
        .unwrap();
    assert_eq!(created.name, "HTTP Preset");

    let list_before: PresetsPayload = client
        .get(format!("{base_url}/api/presets"))
        .header("X-RL-Session", &token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list_before.presets.len(), 1);

    // 2. Start long run and stop mid-run via POST /api/stop
    let started = Instant::now();
    let start_resp = client
        .post(format!("{base_url}/api/runs"))
        .header("X-RL-Session", &token)
        .json(&serde_json::json!({ "config": created.config, "preset_name": created.name }))
        .send()
        .await
        .expect("start long run");
    assert_eq!(start_resp.status(), StatusCode::ACCEPTED);
    let run_id = start_resp.json::<serde_json::Value>().await.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_string();

    tokio::time::sleep(Duration::from_millis(120)).await;

    let stop_resp = client
        .post(format!("{base_url}/api/stop"))
        .header("X-RL-Session", &token)
        .send()
        .await
        .expect("POST /api/stop");
    assert_eq!(stop_resp.status(), StatusCode::OK);

    // Wait for cancelled run to archive
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let detail_resp = client
            .get(format!("{base_url}/api/runs/{run_id}"))
            .header("X-RL-Session", &token)
            .send()
            .await
            .unwrap();
        if detail_resp.status() == StatusCode::OK {
            let record: CompletedRunRecord = detail_resp.json().await.unwrap();
            assert!(record.stats.expect("partial stats").total_requests > 0);
            assert!(started.elapsed() < Duration::from_secs(3));
            break;
        }
        assert!(Instant::now() < deadline, "timed out waiting for stopped run");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    // Delete preset over HTTP
    let del_resp = client
        .delete(format!("{base_url}/api/presets/{}", created.id))
        .header("X-RL-Session", &token)
        .send()
        .await
        .unwrap();
    assert_eq!(del_resp.status(), StatusCode::OK);

    manager.shutdown().await;
    handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn test_run_history_persistence_restart_exports_eviction_and_corrupt_recovery() {
    let mock_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/ok"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string("ok")
                .set_delay(Duration::from_millis(5)),
        )
        .mount(&mock_server)
        .await;

    let store_dir = TempDir::new().expect("persistent store dir");
    let client = local_client(true);

    // Phase 1: Execute completed & stopped runs, plus record a failed run without stats
    let presets = Arc::new(
        PresetStore::load_from_dir(store_dir.path().to_path_buf()).expect("load presets"),
    );
    let manager = Arc::new(
        RunManager::load_from_dir_with_cap(store_dir.path().to_path_buf(), 3)
            .expect("load run history"),
    );
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    let handle = start_interactive_gui_server(
        addr,
        Arc::clone(&manager),
        Arc::clone(&presets),
        None,
        None,
    )
    .await
    .expect("start server 1");
    let base_url = handle.url();
    let token = handle.session_token().to_string();

    let mut parsed_url = reqwest::Url::parse(&format!("{}/ok", mock_server.uri())).unwrap();
    let _ = parsed_url.set_username("svc_user");
    let _ = parsed_url.set_password(Some("secret-url-pass"));

    let completed_cfg = BenchmarkConfigInput {
        url: parsed_url.to_string(),
        method: HttpMethod::Get,
        concurrency: 4,
        duration: "350ms".to_string(),
        headers: vec![HeaderEntry {
            name: "Authorization".to_string(),
            value: "Bearer top-secret-persisted".to_string(),
            enabled: true,
        }],
        ..Default::default()
    };

    let start_completed = client
        .post(format!("{base_url}/api/runs"))
        .header("X-RL-Session", &token)
        .json(&serde_json::json!({ "config": completed_cfg, "preset_name": "Persisted Complete" }))
        .send()
        .await
        .expect("start completed run");
    assert_eq!(start_completed.status(), StatusCode::ACCEPTED);
    let completed_id = start_completed.json::<serde_json::Value>().await.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_string();

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let runs: Vec<CompletedRunSummary> = client
            .get(format!("{base_url}/api/runs"))
            .header("X-RL-Session", &token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if runs.iter().any(|r| r.run_id == completed_id) {
            assert_eq!(runs[0].phase, TelemetryPhase::Completed);
            assert!(runs[0].has_stats);
            break;
        }
        assert!(Instant::now() < deadline, "timed out waiting for completed run");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    // Start a longer run and stop it mid-run -> must archive as Stopped
    let stop_cfg = BenchmarkConfigInput {
        url: format!("{}/ok", mock_server.uri()),
        concurrency: 4,
        duration: "10s".to_string(),
        ..Default::default()
    };
    let start_stopped = client
        .post(format!("{base_url}/api/runs"))
        .header("X-RL-Session", &token)
        .json(&serde_json::json!({ "config": stop_cfg, "preset_name": "Persisted Stopped" }))
        .send()
        .await
        .expect("start stopped run");
    assert_eq!(start_stopped.status(), StatusCode::ACCEPTED);
    let stopped_id = start_stopped.json::<serde_json::Value>().await.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_string();

    tokio::time::sleep(Duration::from_millis(120)).await;
    let stop_resp = client
        .post(format!("{base_url}/api/stop"))
        .header("X-RL-Session", &token)
        .send()
        .await
        .expect("POST /api/stop");
    assert_eq!(stop_resp.status(), StatusCode::OK);

    let stop_deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let runs: Vec<CompletedRunSummary> = client
            .get(format!("{base_url}/api/runs"))
            .header("X-RL-Session", &token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if let Some(found) = runs.iter().find(|r| r.run_id == stopped_id) {
            assert_eq!(found.phase, TelemetryPhase::Stopped);
            assert!(found.has_stats);
            break;
        }
        assert!(Instant::now() < stop_deadline, "timed out waiting for stopped run");
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    // Record a failed run with no stats
    let failed_id = "run-failed-sample".to_string();
    let failed_cfg = BenchmarkConfigInput {
        url: "https://svc_user:secret-fail@api.example.com/fail".to_string(),
        concurrency: 2,
        duration: "5s".to_string(),
        headers: vec![HeaderEntry {
            name: "Authorization".to_string(),
            value: "Bearer fail-secret".to_string(),
            enabled: true,
        }],
        ..Default::default()
    };
    let failed_runtime = rusty_loader::config::BenchmarkConfig::from_input(failed_cfg.clone()).unwrap();
    let failed_meta = meta_from_config(
        &failed_runtime,
        TelemetryPhase::Failed,
        GuiMode::Interactive,
        Some(failed_id.clone()),
        None,
        Some("upstream connection refused".to_string()),
    );
    manager.record_completed_run(CompletedRunRecord {
        run_id: failed_id.clone(),
        timestamp: chrono::Utc::now().to_rfc3339(),
        preset_name: None,
        meta: failed_meta,
        stats: None,
        snapshots: Vec::new(),
        error_message: Some("upstream connection refused".to_string()),
        config_redacted: failed_cfg,
    });

    // Verify run_history.json exists, has 0600 permissions, and contains zero raw secrets
    let history_path = manager
        .history_file_path()
        .expect("persistence path should be set")
        .to_path_buf();
    let raw_history = std::fs::read_to_string(&history_path).expect("read run_history.json");
    assert!(!raw_history.contains("top-secret-persisted"));
    assert!(!raw_history.contains("secret-url-pass"));
    assert!(!raw_history.contains("secret-fail"));
    assert!(!raw_history.contains("fail-secret"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&history_path)
            .expect("run_history.json metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "run_history.json must have 0600 permissions");
    }

    manager.shutdown().await;
    handle.shutdown().await;

    // Phase 2: Simulate app restart by loading fresh RunManager & PresetStore from disk
    let presets2 = Arc::new(
        PresetStore::load_from_dir(store_dir.path().to_path_buf()).expect("reload presets"),
    );
    let manager2 = Arc::new(
        RunManager::load_from_dir_with_cap(store_dir.path().to_path_buf(), 3)
            .expect("reload run history"),
    );
    let handle2 = start_interactive_gui_server(
        addr,
        Arc::clone(&manager2),
        Arc::clone(&presets2),
        None,
        None,
    )
    .await
    .expect("start server 2");
    let base_url2 = handle2.url();
    let token2 = handle2.session_token().to_string();

    let restored_runs: Vec<CompletedRunSummary> = client
        .get(format!("{base_url2}/api/runs"))
        .header("X-RL-Session", &token2)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(restored_runs.len(), 3);
    assert_eq!(restored_runs[0].run_id, failed_id);
    assert_eq!(restored_runs[0].phase, TelemetryPhase::Failed);
    assert!(!restored_runs[0].has_stats);
    assert_eq!(restored_runs[1].run_id, stopped_id);
    assert_eq!(restored_runs[1].phase, TelemetryPhase::Stopped);
    assert!(restored_runs[1].has_stats);
    assert_eq!(restored_runs[2].run_id, completed_id);
    assert_eq!(restored_runs[2].phase, TelemetryPhase::Completed);
    assert!(restored_runs[2].has_stats);

    // Post-restart JSON, CSV, and PDF exports succeed for completed and stopped runs
    for target_id in [&completed_id, &stopped_id] {
        let json_resp = client
            .get(format!("{base_url2}/api/export/json?run_id={target_id}"))
            .header("X-RL-Session", &token2)
            .send()
            .await
            .unwrap();
        assert_eq!(json_resp.status(), StatusCode::OK);
        let parsed: JsonReport = json_resp.json().await.unwrap();
        assert!(parsed.stats.total_requests > 0);

        let csv_resp = client
            .get(format!("{base_url2}/api/export/csv?run_id={target_id}"))
            .header("X-RL-Session", &token2)
            .send()
            .await
            .unwrap();
        assert_eq!(csv_resp.status(), StatusCode::OK);
        let csv_text = csv_resp.text().await.unwrap();
        assert!(!csv_text.contains("top-secret-persisted"));
        assert!(csv_text.contains("record_type,timestamp_ms,elapsed_secs"));

        let pdf_resp = client
            .get(format!("{base_url2}/api/export/pdf?run_id={target_id}"))
            .header("X-RL-Session", &token2)
            .send()
            .await
            .unwrap();
        assert_eq!(pdf_resp.status(), StatusCode::OK);
        let pdf_bytes = pdf_resp.bytes().await.unwrap();
        assert!(pdf_bytes.starts_with(b"%PDF-1.7"));
    }

    // Failed run without stats returns 404 on export
    let failed_export = client
        .get(format!("{base_url2}/api/export/json?run_id={failed_id}"))
        .header("X-RL-Session", &token2)
        .send()
        .await
        .unwrap();
    assert_eq!(failed_export.status(), StatusCode::NOT_FOUND);

    // Recording a 4th run with cap=3 evicts the oldest run (completed_id)
    let mut run4_record = manager2.get_run(&failed_id).unwrap();
    run4_record.run_id = "run-4-evict".to_string();
    manager2.record_completed_run(run4_record);
    let after_evict = manager2.list_runs();
    assert_eq!(after_evict.len(), 3);
    assert!(!after_evict.iter().any(|r| r.run_id == completed_id));

    manager2.shutdown().await;
    handle2.shutdown().await;

    // Corrupt run_history.json recovery creates .corrupt backup and starts empty
    let corrupt_dir = TempDir::new().expect("corrupt dir");
    std::fs::write(corrupt_dir.path().join("run_history.json"), "{broken-json").unwrap();
    let recovered = RunManager::load_from_dir(corrupt_dir.path().to_path_buf())
        .expect("corrupt run_history.json should recover");
    assert!(recovered.list_runs().is_empty());
    let has_backup = std::fs::read_dir(corrupt_dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("run_history.json.corrupt.")
        });
    assert!(has_backup, "expected corrupt run_history.json backup file");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn test_delete_apis_auth_precedence_and_active_run_isolation() {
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

    let store_dir = TempDir::new().expect("store dir");
    let presets = Arc::new(
        PresetStore::load_from_dir(store_dir.path().to_path_buf()).expect("load presets"),
    );
    let manager = Arc::new(
        RunManager::load_from_dir(store_dir.path().to_path_buf()).expect("load manager"),
    );
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    let handle = start_interactive_gui_server(
        addr,
        Arc::clone(&manager),
        Arc::clone(&presets),
        None,
        None,
    )
    .await
    .expect("start server");
    let base_url = handle.url();
    let token = handle.session_token().to_string();
    let client = local_client(true);

    // 1. Unauthenticated DELETE routes must reject with 401
    for path in [
        "/api/runs",
        "/api/runs/some-id",
        "/api/presets/recent",
        "/api/presets/recent/some-id",
    ] {
        let resp = client.delete(format!("{base_url}{path}")).send().await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "expected 401 for unauthenticated DELETE {path}"
        );
    }

    // 2. Create 1 SavedPreset + 2 distinct RecentRunConfigs + 2 archived runs
    let cfg1 = BenchmarkConfigInput {
        url: format!("{}/work?n=1", mock_server.uri()),
        concurrency: 4,
        duration: "250ms".to_string(),
        ..Default::default()
    };
    let cfg2 = BenchmarkConfigInput {
        url: format!("{}/work?n=2", mock_server.uri()),
        concurrency: 5,
        duration: "250ms".to_string(),
        ..Default::default()
    };

    let saved: SavedPreset = client
        .post(format!("{base_url}/api/presets"))
        .header("X-RL-Session", &token)
        .json(&serde_json::json!({
            "name": "Keep Me",
            "config": cfg1
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    for (cfg, label) in [(&cfg1, "Run A"), (&cfg2, "Run B")] {
        let resp = client
            .post(format!("{base_url}/api/runs"))
            .header("X-RL-Session", &token)
            .json(&serde_json::json!({ "config": cfg, "preset_name": label }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
        let run_id = resp.json::<serde_json::Value>().await.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_string();
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            if manager.get_run(&run_id).is_some() {
                break;
            }
            assert!(Instant::now() < deadline, "run {run_id} did not finish");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    // 3. Test recent delete & clear routes and verify SavedPreset route precedence
    let payload_before: PresetsPayload = client
        .get(format!("{base_url}/api/presets"))
        .header("X-RL-Session", &token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(payload_before.presets.len(), 1);
    assert_eq!(payload_before.recent.len(), 2);

    let missing_recent = client
        .delete(format!("{base_url}/api/presets/recent/does-not-exist"))
        .header("X-RL-Session", &token)
        .send()
        .await
        .unwrap();
    assert_eq!(missing_recent.status(), StatusCode::NOT_FOUND);

    let first_recent_id = &payload_before.recent[0].id;
    let del_recent = client
        .delete(format!("{base_url}/api/presets/recent/{first_recent_id}"))
        .header("X-RL-Session", &token)
        .send()
        .await
        .unwrap();
    assert_eq!(del_recent.status(), StatusCode::OK);

    let clear_recent = client
        .delete(format!("{base_url}/api/presets/recent"))
        .header("X-RL-Session", &token)
        .send()
        .await
        .unwrap();
    assert_eq!(clear_recent.status(), StatusCode::OK);
    let clear_recent_json: serde_json::Value = clear_recent.json().await.unwrap();
    assert_eq!(clear_recent_json["deleted"], 1);

    // Saved preset must remain intact and deletable via /api/presets/{id}
    let payload_after_clear = presets.list();
    assert!(payload_after_clear.recent.is_empty());
    assert_eq!(payload_after_clear.presets.len(), 1);
    assert_eq!(payload_after_clear.presets[0].id, saved.id);

    let del_saved = client
        .delete(format!("{base_url}/api/presets/{}", saved.id))
        .header("X-RL-Session", &token)
        .send()
        .await
        .unwrap();
    assert_eq!(del_saved.status(), StatusCode::OK);
    assert!(presets.list().presets.is_empty());

    // 4. Active run isolation: start a long run and delete/clear archived runs while it is active
    let long_cfg = BenchmarkConfigInput {
        url: format!("{}/work", mock_server.uri()),
        concurrency: 4,
        duration: "10s".to_string(),
        ..Default::default()
    };
    let start_active = client
        .post(format!("{base_url}/api/runs"))
        .header("X-RL-Session", &token)
        .json(&serde_json::json!({ "config": long_cfg }))
        .send()
        .await
        .unwrap();
    assert_eq!(start_active.status(), StatusCode::ACCEPTED);
    let active_id = start_active.json::<serde_json::Value>().await.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_string();

    tokio::time::sleep(Duration::from_millis(80)).await;

    // Deleting active_id from archived history returns 404 and does NOT cancel active run
    let del_active = client
        .delete(format!("{base_url}/api/runs/{active_id}"))
        .header("X-RL-Session", &token)
        .send()
        .await
        .unwrap();
    assert_eq!(del_active.status(), StatusCode::NOT_FOUND);

    let runs_before_del = manager.list_runs();
    assert_eq!(runs_before_del.len(), 2);
    let archived_id = runs_before_del[0].run_id.clone();

    let del_one = client
        .delete(format!("{base_url}/api/runs/{archived_id}"))
        .header("X-RL-Session", &token)
        .send()
        .await
        .unwrap();
    assert_eq!(del_one.status(), StatusCode::OK);
    assert_eq!(manager.list_runs().len(), 1);

    let clear_runs = client
        .delete(format!("{base_url}/api/runs"))
        .header("X-RL-Session", &token)
        .send()
        .await
        .unwrap();
    assert_eq!(clear_runs.status(), StatusCode::OK);
    assert_eq!(clear_runs.json::<serde_json::Value>().await.unwrap()["deleted"], 1);
    assert!(manager.list_runs().is_empty());

    // Active run must still be running!
    let meta_during: MetaResponse = client
        .get(format!("{base_url}/api/meta"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(meta_during.run_id.as_deref(), Some(active_id.as_str()));
    assert!(matches!(
        meta_during.phase,
        TelemetryPhase::RampingUp | TelemetryPhase::Running
    ));

    // Stop active run and confirm it completes cleanly as Stopped and persists to disk
    let stop_resp = client
        .post(format!("{base_url}/api/stop"))
        .header("X-RL-Session", &token)
        .send()
        .await
        .unwrap();
    assert_eq!(stop_resp.status(), StatusCode::OK);

    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(rec) = manager.get_run(&active_id) {
            assert_eq!(rec.meta.phase, TelemetryPhase::Stopped);
            assert!(rec.stats.is_some());
            break;
        }
        assert!(Instant::now() < deadline, "active run did not finish after stop");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    manager.shutdown().await;
    handle.shutdown().await;

    // Reload from disk: only the newly stopped active run should remain persisted
    let reloaded = RunManager::load_from_dir(store_dir.path().to_path_buf()).unwrap();
    let reloaded_runs = reloaded.list_runs();
    assert_eq!(reloaded_runs.len(), 1);
    assert_eq!(reloaded_runs[0].run_id, active_id);
    assert_eq!(reloaded_runs[0].phase, TelemetryPhase::Stopped);
    let _ = RequestMode::Single;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn test_run_history_and_exports_redact_auth_and_setup_secrets() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "acquired-run-secret-jwt-999",
            "expires_in": 300
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/seed"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "id": "seed_1"
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/work"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(&server)
        .await;

    let store_dir = TempDir::new().expect("store dir");
    let presets = Arc::new(
        PresetStore::load_from_dir(store_dir.path().to_path_buf()).expect("load presets"),
    );
    let manager = Arc::new(
        RunManager::load_from_dir(store_dir.path().to_path_buf()).expect("load run manager"),
    );
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    let handle = start_interactive_gui_server(
        addr,
        Arc::clone(&manager),
        Arc::clone(&presets),
        None,
        None,
    )
    .await
    .expect("start interactive server");
    let base_url = handle.url();
    let token = handle.session_token().to_string();
    let client = local_client(true);

    let cfg = BenchmarkConfigInput {
        url: format!("{}/v1/work", server.uri()),
        method: HttpMethod::Get,
        concurrency: 2,
        duration: "250ms".to_string(),
        auth: Some(AuthConfigInput {
            enabled: true,
            source: rusty_loader::auth::AuthSource::HttpEndpoint,
            method: HttpMethod::Post,
            url: format!("{}/oauth/token", server.uri()),
            headers: vec![HeaderEntry {
                name: "X-Auth-Key".to_string(),
                value: "auth-header-secret-777".to_string(),
                enabled: true,
            }],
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
                    value: "auth-form-secret-888".to_string(),
                    sensitive: true,
                    enabled: true,
                },
            ],
            body: Some(r#"{"client_secret":"auth-raw-secret-666"}"#.to_string()),
            body_file: None,
            token_source: ExtractorSource::JsonPath {
                path: "$.access_token".to_string(),
            },
            variable_name: "access_token".to_string(),
            injection: TokenInjection::BearerHeader,
            scope: AuthScope::RunShared,
            expiry: TokenExpiryPolicy::default(),
            timeout: None,
        }),
        setup_steps: vec![ApiStepInput {
            id: "seed".to_string(),
            name: "Seed".to_string(),
            phase: StepLifecyclePhase::RunSetup,
            use_auth: true,
            enabled: true,
            method: HttpMethod::Post,
            url: format!("{}/v1/seed", server.uri()),
            headers: vec![HeaderEntry {
                name: "X-Setup-Secret".to_string(),
                value: "setup-secret-555".to_string(),
                enabled: true,
            }],
            body_mode: BodyMode::None,
            body: None,
            body_file: None,
            timeout: None,
            think_time: None,
            extractors: Vec::new(),
            assertions: StepAssertionsInput::default(),
            on_failure: StepFailurePolicy::AbortIteration,
        }],
        ..Default::default()
    };

    let start_resp = client
        .post(format!("{base_url}/api/runs"))
        .header("X-RL-Session", &token)
        .json(&serde_json::json!({ "config": cfg, "preset_name": "Auth Run" }))
        .send()
        .await
        .unwrap();
    assert_eq!(start_resp.status(), StatusCode::ACCEPTED);
    let run_id = start_resp.json::<serde_json::Value>().await.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_string();

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if manager.get_run(&run_id).is_some() {
            break;
        }
        assert!(Instant::now() < deadline, "timed out waiting for auth run");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // Verify run_history.json, /api/runs/{id}, and JSON/CSV/PDF exports mask all secrets
    let history_path = manager.history_file_path().unwrap().to_path_buf();
    let history_raw = std::fs::read_to_string(&history_path).unwrap();
    let detail_raw = client
        .get(format!("{base_url}/api/runs/{run_id}"))
        .header("X-RL-Session", &token)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let json_export = client
        .get(format!("{base_url}/api/export/json?run_id={run_id}"))
        .header("X-RL-Session", &token)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let csv_export = client
        .get(format!("{base_url}/api/export/csv?run_id={run_id}"))
        .header("X-RL-Session", &token)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let pdf_bytes = client
        .get(format!("{base_url}/api/export/pdf?run_id={run_id}"))
        .header("X-RL-Session", &token)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    let pdf_lossy = String::from_utf8_lossy(&pdf_bytes);

    for secret in [
        "acquired-run-secret-jwt-999",
        "auth-header-secret-777",
        "auth-form-secret-888",
        "auth-raw-secret-666",
        "setup-secret-555",
    ] {
        assert!(!history_raw.contains(secret), "run_history.json leaked {secret}");
        assert!(!detail_raw.contains(secret), "/api/runs/{{id}} leaked {secret}");
        assert!(!json_export.contains(secret), "JSON export leaked {secret}");
        assert!(!csv_export.contains(secret), "CSV export leaked {secret}");
        assert!(!pdf_lossy.contains(secret), "PDF export leaked {secret}");
    }

    let detail: CompletedRunRecord = serde_json::from_str(&detail_raw).unwrap();
    assert_eq!(detail.meta.setup_step_count, 1);
    assert!(detail.meta.auth.as_ref().is_some_and(|a| a.enabled));

    manager.shutdown().await;
    handle.shutdown().await;
}
