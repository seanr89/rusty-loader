//! Axum HTTP handlers, SSE telemetry streaming, and metadata redaction for the GUI server.

use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream::{self, Stream};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::error::RecvError;
use tokio_util::sync::CancellationToken;

pub use crate::auth::AuthMetaSummary;
use crate::changelog::{about_payload, changelog_payload, AboutPayload, ChangelogPayload};
pub use crate::config::{is_sensitive_header, redact_headers, sanitize_url};
use crate::config::BenchmarkConfig;
use crate::gui::manager::RunManager;
use crate::metrics::snapshot::{TelemetryHub, TelemetryPhase, TelemetrySnapshot};
use crate::metrics::stats::{BenchmarkStats, LatencyDistribution, LiveCounters};
use crate::presets::{PresetStore, PresetsPayload};
use crate::reporter::ExportFormat;
use crate::scenario::{RequestMode, ScenarioMetaSummary};

const INDEX_HTML: &str = include_str!("assets/index.html");
const STYLES_CSS: &str = include_str!("assets/styles.css");
const APP_JS: &str = include_str!("assets/app.js");

/// Shared Axum application state for all GUI endpoints.
#[derive(Clone)]
pub struct AppState {
    pub config: Arc<BenchmarkConfig>,
    pub hub: Arc<TelemetryHub>,
    pub counters: Arc<LiveCounters>,
    pub cancel_token: CancellationToken,
    pub started_at: Instant,
    pub presets: Option<Arc<PresetStore>>,
    pub run_history: Option<Arc<RunManager>>,
}

#[derive(Debug, Deserialize)]
struct CliRunIdQuery {
    run_id: Option<String>,
}

/// Operating mode of the embedded GUI server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuiMode {
    #[default]
    Cli,
    Interactive,
}

/// Sanitized benchmark metadata returned by `GET /api/meta`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetaResponse {
    pub url: String,
    pub method: String,
    pub concurrency: usize,
    pub duration_secs: f64,
    pub ramp_up_secs: f64,
    pub timeout_ms: u64,
    pub headers: HashMap<String, String>,
    pub has_body: bool,
    pub body_size_bytes: usize,
    pub phase: TelemetryPhase,
    #[serde(default)]
    pub mode: GuiMode,
    #[serde(default)]
    pub request_mode: RequestMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scenario: Option<ScenarioMetaSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<AuthMetaSummary>,
    #[serde(default)]
    pub setup_step_count: usize,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub preset_name: Option<String>,
    #[serde(default)]
    pub error_message: Option<String>,
}

/// Builds the Axum [`Router`] for the embedded dashboard UI and telemetry/control endpoints.
pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/", get(serve_index))
        .route("/assets/styles.css", get(serve_styles))
        .route("/assets/app.js", get(serve_app_js))
        .route("/api/meta", get(get_meta))
        .route("/api/about", get(get_about))
        .route("/api/changelog", get(get_changelog))
        .route("/api/history", get(get_history))
        .route("/api/runs", get(get_runs))
        .route("/api/runs/{id}", get(get_run_detail))
        .route("/api/presets", get(get_presets))
        .route("/api/stream", get(stream_telemetry))
        .route("/api/stop", post(post_stop))
        .route("/api/export/json", get(export_json))
        .route("/api/export/csv", get(export_csv))
        .route("/api/export/pdf", get(export_pdf))
        .with_state(state)
}

pub(crate) async fn serve_index() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        INDEX_HTML,
    )
}

pub(crate) async fn serve_styles() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/css; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
        ],
        STYLES_CSS,
    )
}

pub(crate) async fn serve_app_js() -> impl IntoResponse {
    (
        [
            (
                header::CONTENT_TYPE,
                "application/javascript; charset=utf-8",
            ),
            (header::CACHE_CONTROL, "no-store"),
        ],
        APP_JS,
    )
}

/// Constructs a redacted [`MetaResponse`] from a [`BenchmarkConfig`] and runtime metadata.
pub fn meta_from_config(
    config: &BenchmarkConfig,
    phase: TelemetryPhase,
    mode: GuiMode,
    run_id: Option<String>,
    preset_name: Option<String>,
    error_message: Option<String>,
) -> MetaResponse {
    let scenario = config.scenario_meta();
    let (request_mode, url, method, has_body, body_size_bytes) = match scenario.as_ref() {
        Some(sc) => (
            RequestMode::Sequence,
            sc.name
                .clone()
                .unwrap_or_else(|| format!("Sequence ({} steps)", sc.step_count)),
            "MULTI".to_string(),
            false,
            0,
        ),
        None => (
            RequestMode::Single,
            sanitize_url(&config.url),
            config.method.as_str().to_string(),
            config.body.is_some(),
            config.body_bytes().map(<[u8]>::len).unwrap_or(0),
        ),
    };

    MetaResponse {
        url,
        method,
        concurrency: config.concurrency,
        duration_secs: config.duration.as_secs_f64(),
        ramp_up_secs: config.ramp_up.as_secs_f64(),
        timeout_ms: config.timeout.as_millis() as u64,
        headers: redact_headers(&config.headers),
        has_body,
        body_size_bytes,
        phase,
        mode,
        request_mode,
        scenario,
        auth: config.auth_meta(),
        setup_step_count: config.setup_step_count(),
        run_id,
        preset_name,
        error_message,
    }
}

async fn get_meta(State(state): State<AppState>) -> Json<MetaResponse> {
    let phase = state.hub.current_phase(state.started_at.elapsed());

    Json(meta_from_config(
        &state.config,
        phase,
        GuiMode::Cli,
        None,
        None,
        None,
    ))
}

async fn get_about() -> Json<AboutPayload> {
    Json(about_payload())
}

async fn get_changelog() -> Json<ChangelogPayload> {
    Json(changelog_payload())
}

async fn get_history(State(state): State<AppState>) -> Json<Vec<TelemetrySnapshot>> {
    let snapshots = state
        .hub
        .history()
        .into_iter()
        .map(|s| (*s).clone())
        .collect();
    Json(snapshots)
}

async fn get_runs(State(state): State<AppState>) -> Response {
    let runs = state
        .run_history
        .as_ref()
        .map(|mgr| mgr.list_runs())
        .unwrap_or_default();
    Json(runs).into_response()
}

async fn get_run_detail(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    let record = state
        .run_history
        .as_ref()
        .and_then(|mgr| mgr.get_run(&id));
    match record {
        Some(rec) => Json(rec).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": format!("run '{id}' not found") })),
        )
            .into_response(),
    }
}

async fn get_presets(State(state): State<AppState>) -> Json<PresetsPayload> {
    let payload = state
        .presets
        .as_ref()
        .map(|store| store.list_redacted())
        .unwrap_or_default();
    Json(payload)
}

async fn post_stop(State(state): State<AppState>) -> Json<serde_json::Value> {
    state.hub.mark_draining();
    state.cancel_token.cancel();
    Json(serde_json::json!({
        "status": "stopping",
        "cancelled": true,
    }))
}

pub(crate) fn render_export_download(
    report: &crate::reporter::ExportReport,
    format: crate::reporter::ExportFormat,
) -> Response {
    match report.encode(format) {
        Ok(payload) => {
            let mut response = (StatusCode::OK, payload).into_response();
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static(format.content_type()),
            );
            response.headers_mut().insert(
                header::CONTENT_DISPOSITION,
                HeaderValue::from_static(format.content_disposition()),
            );
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("no-store"),
            );
            response
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to serialize benchmark report: {err}"),
        )
            .into_response(),
    }
}

fn export_report_from_state(state: &AppState) -> crate::reporter::ExportReport {
    let stats = match state.hub.final_stats() {
        Some(final_stats) => (*final_stats).clone(),
        None => build_partial_stats(state),
    };
    let snapshots = state
        .hub
        .history()
        .into_iter()
        .map(|s| (*s).clone())
        .collect();
    crate::reporter::ExportReport::from_config_redacted(&state.config, &stats, snapshots, None)
}

fn export_for_cli_query(
    state: &AppState,
    run_id: Option<&str>,
    format: ExportFormat,
) -> Response {
    if let Some(target_id) = run_id {
        let Some(report) = state
            .run_history
            .as_ref()
            .and_then(|mgr| mgr.export_report_data(Some(target_id)))
        else {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({ "error": "no benchmark report available to export" })),
            )
                .into_response();
        };
        return render_export_download(&report, format);
    }

    let report = export_report_from_state(state);
    render_export_download(&report, format)
}

async fn export_json(
    State(state): State<AppState>,
    Query(query): Query<CliRunIdQuery>,
) -> Response {
    export_for_cli_query(&state, query.run_id.as_deref(), ExportFormat::Json)
}

async fn export_csv(
    State(state): State<AppState>,
    Query(query): Query<CliRunIdQuery>,
) -> Response {
    export_for_cli_query(&state, query.run_id.as_deref(), ExportFormat::Csv)
}

async fn export_pdf(
    State(state): State<AppState>,
    Query(query): Query<CliRunIdQuery>,
) -> Response {
    export_for_cli_query(&state, query.run_id.as_deref(), ExportFormat::Pdf)
}

fn build_partial_stats(state: &AppState) -> BenchmarkStats {
    build_partial_stats_from_parts(&state.hub, &state.counters, state.started_at)
}

/// Builds best-effort partial [`BenchmarkStats`] from a [`TelemetryHub`] and [`LiveCounters`].
pub fn build_partial_stats_from_parts(
    hub: &TelemetryHub,
    counters: &LiveCounters,
    started_at: Instant,
) -> BenchmarkStats {
    if let Some(latest) = hub.latest_snapshot() {
        let lat = &latest.window_latency_ms;
        return BenchmarkStats {
            total_duration_secs: latest.elapsed_secs,
            total_requests: latest.total_requests,
            successful_requests: latest.successful_requests,
            client_errors: latest.client_errors,
            server_errors: latest.server_errors,
            other_statuses: latest.other_statuses,
            transport_errors: latest.transport_errors,
            requests_per_sec: latest.avg_rps,
            total_bytes: latest.total_bytes,
            bytes_per_sec: if latest.elapsed_secs > 0.0 {
                latest.total_bytes as f64 / latest.elapsed_secs
            } else {
                0.0
            },
            latencies: LatencyDistribution {
                min_ms: lat.min,
                mean_ms: lat.mean,
                p50_ms: lat.p50,
                p90_ms: lat.p90,
                p95_ms: lat.p95,
                p99_ms: lat.p99,
                p99_9_ms: lat.p99,
                max_ms: lat.max,
                std_dev_ms: 0.0,
            },
            status_distribution: latest.status_distribution.clone(),
            error_breakdown: latest.error_breakdown.clone(),
            scenario_stats: None,
            auth_acquisitions: 0,
            auth_refreshes: 0,
            auth_failures: 0,
            setup_steps_executed: 0,
        };
    }

    let elapsed = started_at.elapsed().as_secs_f64();
    let total_requests = counters.total_requests();
    let total_bytes = counters.total_bytes();

    BenchmarkStats {
        total_duration_secs: elapsed,
        total_requests,
        successful_requests: counters.successful_requests(),
        client_errors: counters.client_errors(),
        server_errors: counters.server_errors(),
        other_statuses: counters.other_statuses(),
        transport_errors: counters.transport_errors(),
        requests_per_sec: if elapsed > 0.0 {
            total_requests as f64 / elapsed
        } else {
            0.0
        },
        total_bytes,
        bytes_per_sec: if elapsed > 0.0 {
            total_bytes as f64 / elapsed
        } else {
            0.0
        },
        latencies: LatencyDistribution::default(),
        status_distribution: HashMap::new(),
        error_breakdown: HashMap::new(),
        scenario_stats: None,
        auth_acquisitions: 0,
        auth_refreshes: 0,
        auth_failures: 0,
        setup_steps_executed: 0,
    }
}

struct SseStreamState {
    broadcast_rx: tokio::sync::broadcast::Receiver<Arc<TelemetrySnapshot>>,
    completion_rx: tokio::sync::watch::Receiver<Option<Arc<BenchmarkStats>>>,
    pending: VecDeque<Event>,
    done: bool,
}

fn snapshot_to_event(snapshot: &TelemetrySnapshot) -> Option<Event> {
    Event::default()
        .event("snapshot")
        .json_data(snapshot)
        .ok()
}

fn complete_to_event(stats: &BenchmarkStats) -> Option<Event> {
    Event::default().event("complete").json_data(stats).ok()
}

async fn stream_telemetry(
    State(state): State<AppState>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let initial = SseStreamState {
        broadcast_rx: state.hub.subscribe(),
        completion_rx: state.hub.subscribe_completion(),
        pending: VecDeque::new(),
        done: false,
    };

    let event_stream = stream::unfold(initial, |mut s| async move {
        loop {
            if let Some(ev) = s.pending.pop_front() {
                return Some((Ok(ev), s));
            }
            if s.done {
                return None;
            }

            if let Some(stats) = s.completion_rx.borrow().clone() {
                while let Ok(snap) = s.broadcast_rx.try_recv() {
                    if let Some(ev) = snapshot_to_event(&snap) {
                        s.pending.push_back(ev);
                    }
                }
                if let Some(ev) = complete_to_event(&stats) {
                    s.pending.push_back(ev);
                }
                s.done = true;
                continue;
            }

            tokio::select! {
                biased;
                res = s.broadcast_rx.recv() => {
                    match res {
                        Ok(snap) => {
                            if let Some(ev) = snapshot_to_event(&snap) {
                                return Some((Ok(ev), s));
                            }
                        }
                        Err(RecvError::Lagged(_)) => {
                            continue;
                        }
                        Err(RecvError::Closed) => {
                            if let Some(stats) = s.completion_rx.borrow().clone() {
                                if let Some(ev) = complete_to_event(&stats) {
                                    s.pending.push_back(ev);
                                }
                            }
                            s.done = true;
                        }
                    }
                }
                changed = s.completion_rx.changed() => {
                    match changed {
                        Ok(()) => {
                            if let Some(stats) = s.completion_rx.borrow().clone() {
                                while let Ok(snap) = s.broadcast_rx.try_recv() {
                                    if let Some(ev) = snapshot_to_event(&snap) {
                                        s.pending.push_back(ev);
                                    }
                                }
                                if let Some(ev) = complete_to_event(&stats) {
                                    s.pending.push_back(ev);
                                }
                                s.done = true;
                            }
                        }
                        Err(_) => {
                            s.done = true;
                        }
                    }
                }
            }
        }
    });

    Sse::new(event_stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keep-alive"),
    )
}
