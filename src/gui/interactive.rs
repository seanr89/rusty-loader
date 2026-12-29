//! Interactive desktop/web workbench HTTP handlers, session authentication, and multi-run SSE.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use futures_util::stream::{self, Stream};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::oneshot;

use crate::auth::{execute_auth_test, AcquiredToken, AuthConfigInput};
use crate::changelog::{about_payload, changelog_payload, APP_VERSION};
use crate::cli::parse_timeout;
use crate::config::{
    validate_input_with_review, BenchmarkConfig, BenchmarkConfigInput, ValidationReport,
};
use crate::gui::api::{
    render_export_download, serve_app_js, serve_index, serve_styles, GuiMode, MetaResponse,
};
use crate::gui::manager::{redact_config_input, RunLifecycleEvent, RunManager, RunManagerError};
use crate::metrics::snapshot::TelemetrySnapshot;
use crate::openapi::{
    generate_config_from_file, generate_config_from_str, inspect_openapi_file,
    inspect_openapi_str, OpenApiCatalog, OpenApiGenerateOptions, OpenApiWarning,
};
use crate::os::OsLimits;
use crate::presets::{format_cli_command, PresetStore, PresetUpsertRequest};
use crate::reporter::{write_export_bytes, ExportFormat};
use crate::scenario::{
    execute_dry_run, execute_preflight_test, load_scenario_file, PreflightTarget,
    PreflightTestOptions, ScenarioReviewReport,
};

const SESSION_HEADER: &str = "x-rl-session";
const SESSION_COOKIE_NAME: &str = "rl_session";

/// Request routed from Axum handlers to the macOS main thread for native `NSOpenPanel`/`NSSavePanel` UI.
pub enum NativeDialogRequest {
    OpenBodyFile {
        resp: oneshot::Sender<Option<PathBuf>>,
    },
    SaveReportFile {
        format: ExportFormat,
        default_name: String,
        resp: oneshot::Sender<Option<PathBuf>>,
    },
    OpenScenarioFile {
        resp: oneshot::Sender<Option<PathBuf>>,
    },
    SaveScenarioFile {
        default_name: String,
        resp: oneshot::Sender<Option<PathBuf>>,
    },
    OpenOpenApiFile {
        resp: oneshot::Sender<Option<PathBuf>>,
    },
}

/// Callback dispatching [`NativeDialogRequest`] onto the native UI event loop.
pub type DialogDispatcher = Arc<dyn Fn(NativeDialogRequest) -> bool + Send + Sync>;

/// Ephemeral in-memory preview token cache entry (never persisted or exposed to clients).
#[derive(Clone)]
pub struct PreviewTokenEntry {
    pub fingerprint: String,
    pub token: AcquiredToken,
    pub cached_at: std::time::Instant,
}

/// Shared ephemeral preview token cache stored in [`InteractiveState`].
pub type PreviewTokenCache = Arc<tokio::sync::Mutex<Option<PreviewTokenEntry>>>;

/// Default maximum lifetime for an in-memory ephemeral preview token when no explicit TTL exists.
const PREVIEW_TOKEN_FALLBACK_TTL: Duration = Duration::from_secs(300);

/// Shared Axum state for the interactive desktop and `--ui-serve` workbench.
#[derive(Clone)]
pub struct InteractiveState {
    pub manager: Arc<RunManager>,
    pub presets: Arc<PresetStore>,
    pub session_token: Arc<String>,
    pub dialog_dispatcher: Option<DialogDispatcher>,
    pub initial_config: Option<BenchmarkConfigInput>,
    pub preview_token_cache: PreviewTokenCache,
}

/// Generates a 256-bit cryptographically random hex session token.
pub fn generate_session_token() -> anyhow::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|err| anyhow::anyhow!("failed to generate random session token: {err}"))?;
    let mut hex = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

#[derive(Debug, Deserialize)]
struct BootstrapQuery {
    token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RunIdQuery {
    run_id: Option<String>,
}

#[derive(Debug, Serialize)]
struct SystemInfoResponse {
    os: &'static str,
    arch: &'static str,
    version: &'static str,
    limits: OsLimits,
    native_dialogs: bool,
    initial_config: Option<BenchmarkConfigInput>,
    mode: GuiMode,
}

#[derive(Debug, Serialize)]
struct ValidateRunResponse {
    valid: bool,
    field_errors: std::collections::HashMap<String, String>,
    warnings: Vec<String>,
    cli_command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    review: Option<ScenarioReviewReport>,
}

#[derive(Debug, Deserialize)]
struct SaveScenarioDialogRequest {
    config: BenchmarkConfigInput,
    #[serde(default = "default_true_flag")]
    redact_secrets: bool,
}

const fn default_true_flag() -> bool {
    true
}

#[derive(Debug, Serialize)]
struct OpenScenarioFileResponse {
    cancelled: bool,
    path: Option<String>,
    config: Option<BenchmarkConfigInput>,
}

#[derive(Debug, Serialize)]
struct SaveScenarioFileResponse {
    cancelled: bool,
    path: Option<String>,
}

#[derive(Debug, Deserialize)]
struct StartRunRequest {
    config: BenchmarkConfigInput,
    #[serde(default)]
    preset_name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SaveReportDialogRequest {
    #[serde(default = "default_export_format")]
    format: ExportFormat,
    #[serde(default)]
    run_id: Option<String>,
}

const fn default_export_format() -> ExportFormat {
    ExportFormat::Json
}

#[derive(Debug, Deserialize)]
struct SaveJsonDialogRequest {
    #[serde(default)]
    run_id: Option<String>,
}

#[derive(Debug, Serialize)]
struct OpenBodyFileResponse {
    cancelled: bool,
    path: Option<String>,
    size_bytes: u64,
}

#[derive(Debug, Serialize)]
struct SaveReportDialogResponse {
    cancelled: bool,
    path: Option<String>,
    format: ExportFormat,
}

#[derive(Debug, Serialize)]
struct OpenOpenApiFileResponse {
    cancelled: bool,
    path: Option<String>,
    source_name: Option<String>,
    catalog: Option<OpenApiCatalog>,
}

#[derive(Debug, Deserialize)]
struct InspectOpenApiRequest {
    #[serde(default)]
    path: Option<PathBuf>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    filename: Option<String>,
}

#[derive(Debug, Serialize)]
struct InspectOpenApiResponse {
    catalog: OpenApiCatalog,
    source_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_path: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GenerateOpenApiRequest {
    #[serde(default)]
    path: Option<PathBuf>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    options: OpenApiGenerateOptions,
}

#[derive(Debug, Serialize)]
struct GenerateOpenApiResponse {
    config: BenchmarkConfigInput,
    warnings: Vec<OpenApiWarning>,
}

#[derive(Debug, Deserialize)]
struct PreflightTestRequest {
    config: BenchmarkConfigInput,
    target: PreflightTarget,
    #[serde(default = "default_true_flag")]
    include_auth: bool,
    #[serde(default)]
    reuse_preview_token: bool,
    #[serde(default)]
    seed_vars: std::collections::HashMap<String, String>,
}

/// Builds the Axum [`Router`] for the interactive desktop / web configuration & telemetry UI.
pub fn build_interactive_router(state: InteractiveState) -> Router {
    let protected = Router::new()
        .route("/api/runs/validate", post(post_validate_run))
        .route("/api/auth/test", post(post_test_auth))
        .route("/api/preflight/test", post(post_preflight_test))
        .route("/api/scenarios/dry-run", post(post_dry_run_scenario))
        .route("/api/runs", get(get_runs).post(post_start_run).delete(delete_all_runs))
        .route("/api/runs/{id}", get(get_run_detail).delete(delete_run))
        .route("/api/stop", post(post_stop_run))
        .route("/api/export/json", get(export_interactive_json))
        .route("/api/export/csv", get(export_interactive_csv))
        .route("/api/export/pdf", get(export_interactive_pdf))
        .route("/api/presets", get(get_presets).post(post_create_preset))
        .route("/api/presets/recent", delete(delete_all_recent_presets))
        .route("/api/presets/recent/{id}", delete(delete_recent_preset))
        .route(
            "/api/presets/{id}",
            put(put_update_preset).delete(delete_preset),
        )
        .route("/api/dialog/open-body-file", post(post_open_body_file))
        .route(
            "/api/dialog/open-scenario-file",
            post(post_open_scenario_file),
        )
        .route(
            "/api/dialog/save-scenario-file",
            post(post_save_scenario_file),
        )
        .route("/api/dialog/open-openapi", post(post_open_openapi_file))
        .route("/api/openapi/inspect", post(post_inspect_openapi))
        .route("/api/openapi/generate", post(post_generate_openapi))
        .route("/api/dialog/save-report", post(post_save_report_dialog))
        .route("/api/dialog/save-json", post(post_save_json_dialog))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            session_auth_middleware,
        ));

    Router::new()
        .route("/", get(serve_interactive_index))
        .route("/assets/styles.css", get(serve_styles))
        .route("/assets/app.js", get(serve_app_js))
        .route("/api/about", get(get_about))
        .route("/api/changelog", get(get_changelog))
        .route("/api/system", get(get_system))
        .route("/api/meta", get(get_meta))
        .route("/api/history", get(get_history))
        .route("/api/stream", get(stream_interactive_telemetry))
        .merge(protected)
        .with_state(state)
}

async fn session_auth_middleware(
    State(state): State<InteractiveState>,
    req: Request<Body>,
    next: Next,
) -> Response {
    if let Err(resp) = require_session(req.headers(), &state.session_token) {
        return resp;
    }
    next.run(req).await
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn extract_session_token(headers: &HeaderMap) -> Option<String> {
    if let Some(val) = headers.get(SESSION_HEADER) {
        if let Ok(s) = val.to_str() {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }

    for cookie_hdr in headers.get_all(header::COOKIE) {
        if let Ok(raw) = cookie_hdr.to_str() {
            for part in raw.split(';') {
                let trimmed = part.trim();
                if let Some(val) = trimmed.strip_prefix(&format!("{SESSION_COOKIE_NAME}=")) {
                    let token = val.trim();
                    if !token.is_empty() {
                        return Some(token.to_string());
                    }
                }
            }
        }
    }

    None
}

fn require_session(headers: &HeaderMap, expected: &str) -> Result<(), Response> {
    match extract_session_token(headers) {
        Some(provided) if constant_time_eq(provided.as_bytes(), expected.as_bytes()) => Ok(()),
        _ => Err((
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({
                "error": "missing or invalid session token"
            })),
        )
            .into_response()),
    }
}

async fn serve_interactive_index(
    State(state): State<InteractiveState>,
    Query(query): Query<BootstrapQuery>,
) -> Response {
    if let Some(ref provided) = query.token {
        if constant_time_eq(provided.trim().as_bytes(), state.session_token.as_bytes()) {
            let cookie = format!(
                "{SESSION_COOKIE_NAME}={}; HttpOnly; SameSite=Strict; Path=/",
                state.session_token
            );
            let mut resp = (StatusCode::SEE_OTHER, "").into_response();
            if let Ok(cookie_val) = HeaderValue::from_str(&cookie) {
                resp.headers_mut().insert(header::SET_COOKIE, cookie_val);
            }
            resp.headers_mut()
                .insert(header::LOCATION, HeaderValue::from_static("/"));
            resp.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return resp;
        }
    }

    serve_index().await.into_response()
}

async fn get_about() -> impl IntoResponse {
    Json(about_payload())
}

async fn get_changelog() -> impl IntoResponse {
    Json(changelog_payload())
}

async fn get_system(State(state): State<InteractiveState>) -> Json<SystemInfoResponse> {
    Json(SystemInfoResponse {
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        version: APP_VERSION,
        limits: OsLimits::detect(),
        native_dialogs: state.dialog_dispatcher.is_some(),
        initial_config: state.initial_config.clone(),
        mode: GuiMode::Interactive,
    })
}

async fn get_meta(State(state): State<InteractiveState>) -> Json<MetaResponse> {
    Json(state.manager.current_meta())
}

async fn get_history(
    State(state): State<InteractiveState>,
    Query(query): Query<RunIdQuery>,
) -> Json<Vec<TelemetrySnapshot>> {
    Json(state.manager.current_history(query.run_id.as_deref()))
}

async fn post_validate_run(
    Json(input): Json<BenchmarkConfigInput>,
) -> Response {
    let (
        ValidationReport {
            valid,
            field_errors,
            warnings,
        },
        review,
    ) = validate_input_with_review(&input, Some(OsLimits::detect()));
    let cli_command = format_cli_command(&input, true);

    Json(ValidateRunResponse {
        valid,
        field_errors,
        warnings,
        cli_command,
        review,
    })
    .into_response()
}

async fn post_test_auth(Json(payload): Json<serde_json::Value>) -> Response {
    let default_timeout = Duration::from_millis(5000);
    let mut initial_vars = std::collections::HashMap::new();

    let (auth_cfg, base_url, target_url, timeout) = if payload.get("auth").is_some()
        || payload.get("scenario").is_some()
    {
        let input: BenchmarkConfigInput = match serde_json::from_value(payload.clone()) {
            Ok(cfg) => cfg,
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "error": format!("invalid auth test payload: {err}") })),
                )
                    .into_response();
            }
        };
        let base_from_top = payload
            .get("base_url")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let base_url = base_from_top.or_else(|| {
            input
                .scenario
                .as_ref()
                .and_then(|s| s.base_url.clone())
        });
        let target_url = (!input.url.trim().is_empty()).then_some(input.url.clone());
        let timeout = parse_timeout(&input.timeout).unwrap_or(default_timeout);
        if let Some(ref sc) = input.scenario {
            for var in &sc.initial_variables {
                initial_vars.insert(var.name.trim().to_string(), var.value.clone());
            }
        }
        let auth = input
            .auth
            .or_else(|| input.scenario.and_then(|s| s.auth));
        let Some(auth) = auth else {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": "missing auth configuration" })),
            )
                .into_response();
        };
        (auth, base_url, target_url, timeout)
    } else {
        let auth: AuthConfigInput = match serde_json::from_value(payload.clone()) {
            Ok(a) => a,
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "error": format!("invalid auth configuration: {err}") })),
                )
                    .into_response();
            }
        };
        let base_url = payload
            .get("base_url")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let target_url = payload
            .get("target_url")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let timeout = payload
            .get("timeout")
            .and_then(|v| v.as_str())
            .and_then(|raw| parse_timeout(raw).ok())
            .unwrap_or(default_timeout);
        (auth, base_url, target_url, timeout)
    };

    let result = execute_auth_test(
        &auth_cfg,
        base_url.as_deref(),
        target_url.as_deref(),
        timeout,
        &initial_vars,
    )
    .await;

    Json(result).into_response()
}

fn auth_config_fingerprint(input: &BenchmarkConfigInput) -> Option<String> {
    let auth = input
        .auth
        .as_ref()
        .or_else(|| input.scenario.as_ref().and_then(|s| s.auth.as_ref()))
        .filter(|a| a.enabled)?;
    let base = input
        .scenario
        .as_ref()
        .and_then(|s| s.base_url.as_deref())
        .unwrap_or(&input.url);
    serde_json::to_string(&(auth, base)).ok()
}

fn is_preview_token_valid(entry: &PreviewTokenEntry) -> bool {
    if let Some(exp) = entry.token.expires_at {
        return std::time::Instant::now() < exp;
    }
    entry.cached_at.elapsed() < PREVIEW_TOKEN_FALLBACK_TTL
}

async fn post_preflight_test(
    State(state): State<InteractiveState>,
    Json(req): Json<PreflightTestRequest>,
) -> Response {
    let fingerprint = auth_config_fingerprint(&req.config);
    let cached_token = if req.reuse_preview_token && req.include_auth {
        if let Some(ref fp) = fingerprint {
            let guard = state.preview_token_cache.lock().await;
            guard
                .as_ref()
                .filter(|entry| entry.fingerprint == *fp && is_preview_token_valid(entry))
                .map(|entry| entry.token.clone())
        } else {
            None
        }
    } else {
        None
    };

    let options = PreflightTestOptions {
        include_auth: req.include_auth,
        seed_vars: req.seed_vars,
        cached_token,
        ..PreflightTestOptions::default()
    };

    match execute_preflight_test(&req.config, &req.target, &options).await {
        Ok(output) => {
            if let (Some(fp), Some(token)) = (fingerprint, output.acquired_token) {
                let mut guard = state.preview_token_cache.lock().await;
                *guard = Some(PreviewTokenEntry {
                    fingerprint: fp,
                    token,
                    cached_at: std::time::Instant::now(),
                });
            }
            Json(output.report).into_response()
        }
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

async fn post_dry_run_scenario(Json(input): Json<BenchmarkConfigInput>) -> Response {
    let (validation, _) = validate_input_with_review(&input, Some(OsLimits::detect()));
    if !validation.valid {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "invalid benchmark configuration",
                "validation": validation,
            })),
        )
            .into_response();
    }

    let config = match BenchmarkConfig::from_input(input) {
        Ok(cfg) => cfg,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": err.to_string() })),
            )
                .into_response();
        }
    };

    match execute_dry_run(&config).await {
        Ok(trace) => Json(trace).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

async fn post_start_run(
    State(state): State<InteractiveState>,
    Json(req): Json<StartRunRequest>,
) -> Response {
    let config_for_recent = req.config.clone();
    let preset_for_recent = req.preset_name.clone();

    match state.manager.start_run(req.config, req.preset_name) {
        Ok((run_id, meta)) => {
            if let Err(err) = state
                .presets
                .record_recent(config_for_recent, preset_for_recent)
            {
                eprintln!("Warning: failed to record recent configuration: {err}");
            }
            (
                StatusCode::ACCEPTED,
                Json(serde_json::json!({
                    "run_id": run_id,
                    "meta": meta,
                })),
            )
                .into_response()
        }
        Err(RunManagerError::RunAlreadyActive) => (
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "error": "a benchmark run is already in progress"
            })),
        )
            .into_response(),
        Err(RunManagerError::InvalidConfig(validation)) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "invalid benchmark configuration",
                "validation": validation,
            })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "error": err.to_string()
            })),
        )
            .into_response(),
    }
}

async fn post_stop_run(State(state): State<InteractiveState>) -> Response {
    match state.manager.stop_run() {
        Ok(run_id) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "status": "stopping",
                "cancelled": true,
                "run_id": run_id,
            })),
        )
            .into_response(),
        Err(RunManagerError::NoActiveRun) => (
            StatusCode::CONFLICT,
            Json(serde_json::json!({
                "error": "no active benchmark run to stop"
            })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "error": err.to_string()
            })),
        )
            .into_response(),
    }
}

async fn get_runs(State(state): State<InteractiveState>) -> Response {
    Json(state.manager.list_runs()).into_response()
}

async fn get_run_detail(
    State(state): State<InteractiveState>,
    Path(id): Path<String>,
) -> Response {
    match state.manager.get_run(&id) {
        Some(record) => Json(record).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": format!("run '{id}' not found") })),
        )
            .into_response(),
    }
}

async fn delete_run(State(state): State<InteractiveState>, Path(id): Path<String>) -> Response {
    if state.manager.delete_run(&id) {
        Json(serde_json::json!({ "deleted": true, "run_id": id })).into_response()
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": format!("run '{id}' not found") })),
        )
            .into_response()
    }
}

async fn delete_all_runs(State(state): State<InteractiveState>) -> Response {
    let deleted = state.manager.clear_history();
    Json(serde_json::json!({ "deleted": deleted })).into_response()
}

async fn export_interactive_format(
    state: &InteractiveState,
    run_id: Option<&str>,
    format: ExportFormat,
) -> Response {
    let Some(report) = state.manager.export_report_data(run_id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "no benchmark report available to export" })),
        )
            .into_response();
    };

    render_export_download(&report, format)
}

async fn export_interactive_json(
    State(state): State<InteractiveState>,
    Query(query): Query<RunIdQuery>,
) -> Response {
    export_interactive_format(&state, query.run_id.as_deref(), ExportFormat::Json).await
}

async fn export_interactive_csv(
    State(state): State<InteractiveState>,
    Query(query): Query<RunIdQuery>,
) -> Response {
    export_interactive_format(&state, query.run_id.as_deref(), ExportFormat::Csv).await
}

async fn export_interactive_pdf(
    State(state): State<InteractiveState>,
    Query(query): Query<RunIdQuery>,
) -> Response {
    export_interactive_format(&state, query.run_id.as_deref(), ExportFormat::Pdf).await
}

async fn get_presets(State(state): State<InteractiveState>) -> Response {
    Json(state.presets.list()).into_response()
}

async fn post_create_preset(
    State(state): State<InteractiveState>,
    Json(req): Json<PresetUpsertRequest>,
) -> Response {
    match state.presets.create(req) {
        Ok(preset) => (StatusCode::CREATED, Json(preset)).into_response(),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

async fn put_update_preset(
    State(state): State<InteractiveState>,
    Path(id): Path<String>,
    Json(req): Json<PresetUpsertRequest>,
) -> Response {
    match state.presets.update(&id, req) {
        Ok(Some(updated)) => Json(updated).into_response(),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": format!("preset '{id}' not found") })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

async fn delete_preset(
    State(state): State<InteractiveState>,
    Path(id): Path<String>,
) -> Response {
    match state.presets.delete(&id) {
        Ok(true) => Json(serde_json::json!({ "deleted": true })).into_response(),
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": format!("preset '{id}' not found") })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

async fn delete_recent_preset(
    State(state): State<InteractiveState>,
    Path(id): Path<String>,
) -> Response {
    match state.presets.delete_recent(&id) {
        Ok(true) => Json(serde_json::json!({ "deleted": true, "id": id })).into_response(),
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": format!("recent configuration '{id}' not found") })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

async fn delete_all_recent_presets(State(state): State<InteractiveState>) -> Response {
    match state.presets.clear_recent() {
        Ok(deleted) => Json(serde_json::json!({ "deleted": deleted })).into_response(),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

async fn post_open_body_file(State(state): State<InteractiveState>) -> Response {
    let Some(ref dispatcher) = state.dialog_dispatcher else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(serde_json::json!({
                "error": "native file dialogs are only available in the macOS desktop host"
            })),
        )
            .into_response();
    };

    let (tx, rx) = oneshot::channel();
    if !dispatcher(NativeDialogRequest::OpenBodyFile { resp: tx }) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({ "error": "desktop window event loop is unavailable" })),
        )
            .into_response();
    }

    match rx.await {
        Ok(Some(path)) => {
            let size_bytes = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            Json(OpenBodyFileResponse {
                cancelled: false,
                path: Some(path.to_string_lossy().into_owned()),
                size_bytes,
            })
            .into_response()
        }
        Ok(None) => Json(OpenBodyFileResponse {
            cancelled: true,
            path: None,
            size_bytes: 0,
        })
        .into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": "native file dialog failed to respond" })),
        )
            .into_response(),
    }
}

async fn save_report_with_dialog(
    state: InteractiveState,
    format: ExportFormat,
    run_id: Option<String>,
) -> Response {
    let Some(ref dispatcher) = state.dialog_dispatcher else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(serde_json::json!({
                "error": "native file dialogs are only available in the macOS desktop host"
            })),
        )
            .into_response();
    };

    let Some(report) = state.manager.export_report_data(run_id.as_deref()) else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "no benchmark report available to export" })),
        )
            .into_response();
    };

    let payload = match report.encode(format) {
        Ok(bytes) => bytes,
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": format!("failed to serialize report: {err}") })),
            )
                .into_response();
        }
    };

    let (tx, rx) = oneshot::channel();
    if !dispatcher(NativeDialogRequest::SaveReportFile {
        format,
        default_name: format.default_filename().to_string(),
        resp: tx,
    }) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({ "error": "desktop window event loop is unavailable" })),
        )
            .into_response();
    }

    match rx.await {
        Ok(Some(path)) => {
            if let Err(err) = write_export_bytes(&path, &payload) {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({
                        "error": format!("failed to write '{}': {err}", path.display())
                    })),
                )
                    .into_response();
            }
            Json(SaveReportDialogResponse {
                cancelled: false,
                path: Some(path.to_string_lossy().into_owned()),
                format,
            })
            .into_response()
        }
        Ok(None) => Json(SaveReportDialogResponse {
            cancelled: true,
            path: None,
            format,
        })
        .into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": "native save dialog failed to respond" })),
        )
            .into_response(),
    }
}

async fn post_save_report_dialog(
    State(state): State<InteractiveState>,
    payload: Option<Json<SaveReportDialogRequest>>,
) -> Response {
    let (format, run_id) = match payload {
        Some(Json(req)) => (req.format, req.run_id),
        None => (ExportFormat::Json, None),
    };
    save_report_with_dialog(state, format, run_id).await
}

async fn post_save_json_dialog(
    State(state): State<InteractiveState>,
    payload: Option<Json<SaveJsonDialogRequest>>,
) -> Response {
    let run_id = payload.and_then(|Json(req)| req.run_id);
    save_report_with_dialog(state, ExportFormat::Json, run_id).await
}

async fn post_open_scenario_file(State(state): State<InteractiveState>) -> Response {
    let Some(ref dispatcher) = state.dialog_dispatcher else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(serde_json::json!({
                "error": "native file dialogs are only available in the macOS desktop host"
            })),
        )
            .into_response();
    };

    let (tx, rx) = oneshot::channel();
    if !dispatcher(NativeDialogRequest::OpenScenarioFile { resp: tx }) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({ "error": "desktop window event loop is unavailable" })),
        )
            .into_response();
    }

    match rx.await {
        Ok(Some(path)) => match load_scenario_file(&path) {
            Ok(config) => Json(OpenScenarioFileResponse {
                cancelled: false,
                path: Some(path.to_string_lossy().into_owned()),
                config: Some(config),
            })
            .into_response(),
            Err(err) => (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": err.to_string() })),
            )
                .into_response(),
        },
        Ok(None) => Json(OpenScenarioFileResponse {
            cancelled: true,
            path: None,
            config: None,
        })
        .into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": "native file dialog failed to respond" })),
        )
            .into_response(),
    }
}

async fn post_save_scenario_file(
    State(state): State<InteractiveState>,
    Json(req): Json<SaveScenarioDialogRequest>,
) -> Response {
    let Some(ref dispatcher) = state.dialog_dispatcher else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(serde_json::json!({
                "error": "native file dialogs are only available in the macOS desktop host"
            })),
        )
            .into_response();
    };

    let output_cfg = if req.redact_secrets {
        redact_config_input(&req.config)
    } else {
        req.config
    };

    let payload = match serde_json::to_vec_pretty(&output_cfg) {
        Ok(bytes) => bytes,
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": format!("failed to serialize scenario: {err}") })),
            )
                .into_response();
        }
    };

    let (tx, rx) = oneshot::channel();
    if !dispatcher(NativeDialogRequest::SaveScenarioFile {
        default_name: "scenario.json".to_string(),
        resp: tx,
    }) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({ "error": "desktop window event loop is unavailable" })),
        )
            .into_response();
    }

    match rx.await {
        Ok(Some(path)) => {
            if let Err(err) = write_export_bytes(&path, &payload) {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({
                        "error": format!("failed to write '{}': {err}", path.display())
                    })),
                )
                    .into_response();
            }
            Json(SaveScenarioFileResponse {
                cancelled: false,
                path: Some(path.to_string_lossy().into_owned()),
            })
            .into_response()
        }
        Ok(None) => Json(SaveScenarioFileResponse {
            cancelled: true,
            path: None,
        })
        .into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": "native save dialog failed to respond" })),
        )
            .into_response(),
    }
}

fn format_hint_from_filename(filename: Option<&str>) -> Option<String> {
    let name = filename?;
    let (_, ext) = name.rsplit_once('.')?;
    Some(ext.to_ascii_lowercase())
}

async fn post_open_openapi_file(State(state): State<InteractiveState>) -> Response {
    let Some(ref dispatcher) = state.dialog_dispatcher else {
        return (
            StatusCode::NOT_IMPLEMENTED,
            Json(serde_json::json!({
                "error": "native file dialogs are only available in the macOS desktop host"
            })),
        )
            .into_response();
    };

    let (tx, rx) = oneshot::channel();
    if !dispatcher(NativeDialogRequest::OpenOpenApiFile { resp: tx }) {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({ "error": "desktop window event loop is unavailable" })),
        )
            .into_response();
    }

    match rx.await {
        Ok(Some(path)) => match inspect_openapi_file(&path) {
            Ok(catalog) => {
                let source_name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_string);
                Json(OpenOpenApiFileResponse {
                    cancelled: false,
                    path: Some(path.to_string_lossy().into_owned()),
                    source_name,
                    catalog: Some(catalog),
                })
                .into_response()
            }
            Err(err) => (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": err.to_string() })),
            )
                .into_response(),
        },
        Ok(None) => Json(OpenOpenApiFileResponse {
            cancelled: true,
            path: None,
            source_name: None,
            catalog: None,
        })
        .into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": "native file dialog failed to respond" })),
        )
            .into_response(),
    }
}

async fn post_inspect_openapi(Json(req): Json<InspectOpenApiRequest>) -> Response {
    let hint = format_hint_from_filename(req.filename.as_deref());
    if let Some(ref content) = req.content {
        if !content.trim().is_empty() {
            return match inspect_openapi_str(content, hint.as_deref()) {
                Ok(catalog) => Json(InspectOpenApiResponse {
                    catalog,
                    source_name: req
                        .filename
                        .unwrap_or_else(|| "pasted-spec.yaml".to_string()),
                    source_path: None,
                })
                .into_response(),
                Err(err) => (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "error": err.to_string() })),
                )
                    .into_response(),
            };
        }
    }

    if let Some(ref path) = req.path {
        return match inspect_openapi_file(path) {
            Ok(catalog) => {
                let source_name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("openapi-spec")
                    .to_string();
                Json(InspectOpenApiResponse {
                    catalog,
                    source_name,
                    source_path: Some(path.to_string_lossy().into_owned()),
                })
                .into_response()
            }
            Err(err) => (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": err.to_string() })),
            )
                .into_response(),
        };
    }

    (
        StatusCode::BAD_REQUEST,
        Json(serde_json::json!({
            "error": "provide either 'content' or 'path' to inspect an OpenAPI specification"
        })),
    )
        .into_response()
}

async fn post_generate_openapi(Json(req): Json<GenerateOpenApiRequest>) -> Response {
    let hint = format_hint_from_filename(req.filename.as_deref());
    let result = if let Some(ref content) = req.content {
        if !content.trim().is_empty() {
            generate_config_from_str(content, hint.as_deref(), &req.options)
        } else if let Some(ref path) = req.path {
            generate_config_from_file(path, &req.options)
        } else {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": "provide either 'content' or 'path' to generate OpenAPI config"
                })),
            )
                .into_response();
        }
    } else if let Some(ref path) = req.path {
        generate_config_from_file(path, &req.options)
    } else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "error": "provide either 'content' or 'path' to generate OpenAPI config"
            })),
        )
            .into_response();
    };

    match result {
        Ok(res) => Json(GenerateOpenApiResponse {
            config: res.config,
            warnings: res.warnings,
        })
        .into_response(),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": err.to_string() })),
        )
            .into_response(),
    }
}

struct InteractiveSseState {
    manager: Arc<RunManager>,
    lifecycle_rx: tokio::sync::broadcast::Receiver<RunLifecycleEvent>,
    snap_rx: Option<tokio::sync::broadcast::Receiver<Arc<TelemetrySnapshot>>>,
    pending: VecDeque<Event>,
    done: bool,
}

fn snapshot_to_event(snapshot: &TelemetrySnapshot) -> Option<Event> {
    Event::default()
        .event("snapshot")
        .json_data(snapshot)
        .ok()
}

fn flush_pending_snapshots(
    snap_rx: &mut Option<tokio::sync::broadcast::Receiver<Arc<TelemetrySnapshot>>>,
    pending: &mut VecDeque<Event>,
) {
    if let Some(ref mut rx) = snap_rx {
        while let Ok(snap) = rx.try_recv() {
            if let Some(ev) = snapshot_to_event(&snap) {
                pending.push_back(ev);
            }
        }
    }
    *snap_rx = None;
}

async fn recv_snapshot_opt(
    snap_rx: &mut Option<tokio::sync::broadcast::Receiver<Arc<TelemetrySnapshot>>>,
) -> Result<Arc<TelemetrySnapshot>, RecvError> {
    match snap_rx {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

async fn stream_interactive_telemetry(
    State(state): State<InteractiveState>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let lifecycle_rx = state.manager.subscribe_lifecycle();
    let initial_meta = state.manager.current_meta();
    let initial_history = state.manager.current_history(None);
    let snap_rx = state
        .manager
        .active_telemetry()
        .map(|(_, hub, _)| hub.subscribe());

    let mut pending = VecDeque::new();
    if let Ok(ev) = Event::default().event("state").json_data(serde_json::json!({
        "meta": initial_meta,
        "history": initial_history,
    })) {
        pending.push_back(ev);
    }

    let initial = InteractiveSseState {
        manager: Arc::clone(&state.manager),
        lifecycle_rx,
        snap_rx,
        pending,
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

            tokio::select! {
                biased;
                res = recv_snapshot_opt(&mut s.snap_rx) => {
                    match res {
                        Ok(snap) => {
                            if let Some(ev) = snapshot_to_event(&snap) {
                                return Some((Ok(ev), s));
                            }
                        }
                        Err(RecvError::Lagged(_)) => continue,
                        Err(RecvError::Closed) => {
                            s.snap_rx = None;
                        }
                    }
                }
                ev_res = s.lifecycle_rx.recv() => {
                    match ev_res {
                        Ok(RunLifecycleEvent::RunStarted { run_id, meta }) => {
                            if let Some((active_id, hub, _)) = s.manager.active_telemetry() {
                                if active_id == run_id {
                                    s.snap_rx = Some(hub.subscribe());
                                }
                            }
                            if let Ok(ev) = Event::default().event("run_started").json_data(serde_json::json!({
                                "run_id": run_id,
                                "meta": meta,
                            })) {
                                s.pending.push_back(ev);
                            }
                        }
                        Ok(RunLifecycleEvent::RunCompleted { run_id, stats, meta }) => {
                            flush_pending_snapshots(&mut s.snap_rx, &mut s.pending);
                            if let Ok(ev) = Event::default().event("complete").json_data(serde_json::json!({
                                "run_id": run_id,
                                "stats": stats,
                                "meta": meta,
                            })) {
                                s.pending.push_back(ev);
                            }
                        }
                        Ok(RunLifecycleEvent::RunFailed { run_id, error, meta }) => {
                            flush_pending_snapshots(&mut s.snap_rx, &mut s.pending);
                            if let Ok(ev) = Event::default().event("run_failed").json_data(serde_json::json!({
                                "run_id": run_id,
                                "error": error,
                                "meta": meta,
                            })) {
                                s.pending.push_back(ev);
                            }
                        }
                        Err(RecvError::Lagged(_)) => {
                            let meta = s.manager.current_meta();
                            let history = s.manager.current_history(None);
                            if let Some((_, hub, _)) = s.manager.active_telemetry() {
                                s.snap_rx = Some(hub.subscribe());
                            }
                            if let Ok(ev) = Event::default().event("state").json_data(serde_json::json!({
                                "meta": meta,
                                "history": history,
                            })) {
                                s.pending.push_back(ev);
                            }
                        }
                        Err(RecvError::Closed) => {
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
