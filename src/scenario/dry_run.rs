//! Single-VU dry-run executor producing phase-ordered, redacted step-by-step execution traces.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use comfy_table::modifiers::UTF8_ROUND_CORNERS;
use comfy_table::presets::UTF8_FULL;
use comfy_table::{Cell, ContentArrangement, Table};
use futures_util::future::join_all;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::redirect::Policy;
use reqwest::{Body, Client, Method, Request, Url};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;

use crate::auth::{compile_auth_config, AcquiredToken, AuthScope, CompiledAuthConfig};
use crate::cli::parse_timeout;
use crate::config::{
    is_sensitive_header, redact_headers, sanitize_url, validate_target_url, BenchmarkConfig,
    BenchmarkConfigInput, BodyMode, HeaderEntry,
};
use crate::metrics::snapshot::current_timestamp_ms;
use crate::scenario::config::{
    is_sensitive_var_name, sanitize_url_string_preserving_templates, scrub_sensitive_text,
    ApiStepInput, CompiledStep, RequestMode, StepFailurePolicy, StepLifecyclePhase,
};
use crate::scenario::extract::{SharedListPool, MAX_EXTRACTION_BODY_BYTES};
use crate::scenario::template::{parse_template, BuiltInVars};
use crate::scenario::validate::compile_single_step_standalone;

/// Maximum UTF-8 preview bytes returned per step in a dry-run trace.
pub const DRY_RUN_PREVIEW_LIMIT: usize = 4096;

/// Overall wall-clock timeout applied to an interactive or CLI dry-run trace.
pub const DRY_RUN_OVERALL_TIMEOUT: Duration = Duration::from_secs(30);

/// Maximum concurrent in-flight probes during an async pre-flight test.
pub const PREFLIGHT_MAX_CONCURRENCY: usize = 16;

/// Overall wall-clock timeout applied to an interactive or CLI pre-flight test.
pub const PREFLIGHT_OVERALL_TIMEOUT: Duration = Duration::from_secs(30);

/// Execution phase for a single trace row inside [`DryRunTraceReport`] or [`PreflightReport`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DryRunPhase {
    Auth,
    RunSetup,
    VuSetup,
    #[default]
    Iteration,
    SingleTarget,
}

impl DryRunPhase {
    /// Returns an uppercase badge label for terminal and UI rendering.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Auth => "AUTH",
            Self::RunSetup => "RUN SETUP",
            Self::VuSetup => "VU SETUP",
            Self::Iteration => "ITERATION",
            Self::SingleTarget => "TARGET",
        }
    }
}

/// Extracted variable trace entry (sensitive values are masked).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DryRunExtractedVar {
    pub name: String,
    pub source: String,
    pub value: String,
    pub sensitive: bool,
    pub found: bool,
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Assertion outcome captured during dry-run execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DryRunAssertionResult {
    pub description: String,
    pub passed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Step-by-step redacted diagnostic trace returned by `--dry-run` and `POST /api/scenarios/dry-run`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DryRunStepTrace {
    #[serde(default)]
    pub phase: DryRunPhase,
    pub step_index: usize,
    pub order_number: usize,
    pub step_id: String,
    pub step_name: String,
    pub method: String,
    pub resolved_url: String,
    pub request_headers: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub response_headers: HashMap<String, String>,
    pub status_code: Option<u16>,
    pub latency_ms: f64,
    pub bytes_received: usize,
    pub passed: bool,
    pub aborted_iteration: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub assertions: Vec<DryRunAssertionResult>,
    pub extracted: Vec<DryRunExtractedVar>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_body_preview: Option<String>,
    pub response_body_truncated: bool,
}

/// Complete trace report for a single 1-VU iteration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DryRunTraceReport {
    pub completed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aborted_at_step: Option<usize>,
    pub total_duration_ms: f64,
    pub steps: Vec<DryRunStepTrace>,
}

/// Executes one 1-VU dry-run trace across `Auth -> RunSetup -> VuSetup -> Iteration`.
pub async fn execute_dry_run(config: &BenchmarkConfig) -> Result<DryRunTraceReport> {
    let client = Client::builder()
        .pool_max_idle_per_host(1)
        .tcp_nodelay(true)
        .timeout(config.timeout)
        .redirect(Policy::none())
        .no_proxy()
        .user_agent(crate::client::DEFAULT_USER_AGENT)
        .build()
        .context("failed to initialize dry-run HTTP client")?;

    tokio::time::timeout(DRY_RUN_OVERALL_TIMEOUT, execute_phased_dry_run(&client, config))
        .await
        .map_err(|_| anyhow::anyhow!("dry-run exceeded 30s execution cap"))?
}

async fn execute_phased_dry_run(
    client: &Client,
    config: &BenchmarkConfig,
) -> Result<DryRunTraceReport> {
    let run_start = Instant::now();
    let mut vars: HashMap<String, String> = HashMap::new();
    let mut list_pools: HashMap<String, SharedListPool> = HashMap::new();
    let mut sensitive_values: Vec<String> = Vec::new();

    for (name, value, sensitive) in config.initial_variables() {
        vars.insert(name.clone(), value.clone());
        if *sensitive && !value.is_empty() {
            sensitive_values.push(value.clone());
        }
    }

    let built_ins_setup = BuiltInVars {
        vu_id: 0,
        iteration: 0,
        timestamp_ms: current_timestamp_ms(),
    };
    let built_ins_iter = BuiltInVars {
        vu_id: 0,
        iteration: 1,
        timestamp_ms: current_timestamp_ms(),
    };

    let mut traces: Vec<DryRunStepTrace> = Vec::new();
    let mut aborted_at_step: Option<usize> = None;

    // Phase 1: Auth token acquisition (if enabled)
    let mut acquired_token: Option<AcquiredToken> = None;
    if let Some(ref auth_cfg) = config.auth {
        let outcome = auth_cfg
            .execute_dry_run_auth(client, &vars, &built_ins_iter, &mut sensitive_values)
            .await;
        let order_number = traces.len() + 1;
        let passed = outcome.error.is_none();
        let extracted = if passed {
            let len = outcome.token.raw_token.len();
            vec![DryRunExtractedVar {
                name: auth_cfg.variable_name.clone(),
                source: auth_cfg.token_source_label.clone(),
                value: format!("[REDACTED (len={len})]"),
                sensitive: true,
                found: true,
                required: true,
                error: None,
            }]
        } else {
            vec![DryRunExtractedVar {
                name: auth_cfg.variable_name.clone(),
                source: auth_cfg.token_source_label.clone(),
                value: String::new(),
                sensitive: true,
                found: false,
                required: true,
                error: outcome.error.clone(),
            }]
        };
        let assertions = vec![DryRunAssertionResult {
            description: "Auth Token Acquired".to_string(),
            passed,
            detail: outcome.error.clone(),
        }];

        traces.push(DryRunStepTrace {
            phase: DryRunPhase::Auth,
            step_index: 0,
            order_number,
            step_id: "auth".to_string(),
            step_name: "Acquire Access Token".to_string(),
            method: auth_cfg.method_label(),
            resolved_url: outcome.resolved_url,
            request_headers: outcome.request_headers,
            response_headers: outcome.response_headers,
            status_code: outcome.status_code,
            latency_ms: outcome.latency_ms,
            bytes_received: outcome.bytes_received,
            passed,
            aborted_iteration: !passed,
            error: outcome.error,
            assertions,
            extracted,
            response_body_preview: outcome.response_body_preview,
            response_body_truncated: outcome.response_body_truncated,
        });

        if !passed {
            aborted_at_step = Some(0);
            return Ok(DryRunTraceReport {
                completed: false,
                aborted_at_step,
                total_duration_ms: run_start.elapsed().as_secs_f64() * 1000.0,
                steps: traces,
            });
        }
        acquired_token = Some(outcome.token);
    }

    // Phase 2: RunSetup steps
    for step in config.run_setup_steps() {
        let trace = execute_single_step_trace(
            client,
            DryRunPhase::RunSetup,
            traces.len() + 1,
            step,
            &mut vars,
            Some(&mut list_pools),
            &built_ins_setup,
            config.auth.as_deref(),
            acquired_token.as_ref(),
            &mut sensitive_values,
        )
        .await;
        let should_abort = !trace.passed && step.on_failure == StepFailurePolicy::AbortIteration;
        traces.push(trace);
        if should_abort {
            aborted_at_step = Some(traces.len().saturating_sub(1));
            return Ok(DryRunTraceReport {
                completed: false,
                aborted_at_step,
                total_duration_ms: run_start.elapsed().as_secs_f64() * 1000.0,
                steps: traces,
            });
        }
    }

    // Phase 3: VuSetup steps
    refresh_pool_vars(&list_pools, &mut vars, 0, 0);
    for step in config.vu_setup_steps() {
        let trace = execute_single_step_trace(
            client,
            DryRunPhase::VuSetup,
            traces.len() + 1,
            step,
            &mut vars,
            Some(&mut list_pools),
            &built_ins_setup,
            config.auth.as_deref(),
            acquired_token.as_ref(),
            &mut sensitive_values,
        )
        .await;
        let should_abort = !trace.passed && step.on_failure == StepFailurePolicy::AbortIteration;
        traces.push(trace);
        if should_abort {
            aborted_at_step = Some(traces.len().saturating_sub(1));
            return Ok(DryRunTraceReport {
                completed: false,
                aborted_at_step,
                total_duration_ms: run_start.elapsed().as_secs_f64() * 1000.0,
                steps: traces,
            });
        }
    }

    // Phase 4: Iteration (Sequence or Single-Request)
    refresh_pool_vars(&list_pools, &mut vars, 0, 1);
    if let Some(ref scenario) = config.scenario {
        for step in &scenario.steps {
            let trace = execute_single_step_trace(
                client,
                DryRunPhase::Iteration,
                traces.len() + 1,
                step,
                &mut vars,
                None,
                &built_ins_iter,
                config.auth.as_deref(),
                acquired_token.as_ref(),
                &mut sensitive_values,
            )
            .await;
            let should_abort = !trace.passed && step.on_failure == StepFailurePolicy::AbortIteration;
            traces.push(trace);

            if should_abort {
                aborted_at_step = Some(step.step_index);
                break;
            }

            if !step.think_time.is_zero() {
                // Bound dry-run sleep per step so long load think times don't stall UI previews.
                tokio::time::sleep(step.think_time.min(Duration::from_secs(2))).await;
            }
        }
    } else {
        let trace = execute_single_target_dry_run(
            client,
            config,
            traces.len() + 1,
            &vars,
            &built_ins_iter,
            acquired_token.as_ref(),
            &sensitive_values,
        )
        .await;
        if !trace.passed {
            aborted_at_step = Some(trace.step_index);
        }
        traces.push(trace);
    }

    Ok(DryRunTraceReport {
        completed: aborted_at_step.is_none(),
        aborted_at_step,
        total_duration_ms: run_start.elapsed().as_secs_f64() * 1000.0,
        steps: traces,
    })
}

fn refresh_pool_vars(
    pools: &HashMap<String, SharedListPool>,
    vars: &mut HashMap<String, String>,
    vu_id: usize,
    iteration: u64,
) {
    for (name, pool) in pools {
        if let Some(selected) = pool.select(vu_id, iteration) {
            vars.insert(name.clone(), selected);
        }
    }
}

async fn execute_single_target_dry_run(
    client: &Client,
    config: &BenchmarkConfig,
    order_number: usize,
    vars: &HashMap<String, String>,
    built_ins: &BuiltInVars,
    token: Option<&AcquiredToken>,
    sensitive_values: &[String],
) -> DryRunStepTrace {
    let request_res = match config.single_target {
        Some(ref target) => target.build_request(vars, built_ins, config.auth.as_deref(), token),
        None => {
            let mut request = Request::new(config.method.clone(), config.url.clone());
            if !config.headers.is_empty() {
                *request.headers_mut() = config.headers.clone();
            }
            if let Some(ref body) = config.body {
                *request.body_mut() = Some(Body::from(body.clone()));
            }
            if let (Some(ref auth_cfg), Some(tok)) = (&config.auth, token) {
                auth_cfg.injection.apply_to_request(&mut request, tok);
            }
            Ok(request)
        }
    };

    let request = match request_res {
        Ok(req) => req,
        Err(err) => {
            return DryRunStepTrace {
                phase: DryRunPhase::Iteration,
                step_index: 0,
                order_number,
                step_id: "step_1".to_string(),
                step_name: "Request".to_string(),
                method: config.method.as_str().to_string(),
                resolved_url: scrub_sensitive_text(&sanitize_url(&config.url), sensitive_values),
                request_headers: HashMap::new(),
                response_headers: HashMap::new(),
                status_code: None,
                latency_ms: 0.0,
                bytes_received: 0,
                passed: false,
                aborted_iteration: true,
                error: Some(scrub_sensitive_text(&err, sensitive_values)),
                assertions: Vec::new(),
                extracted: Vec::new(),
                response_body_preview: None,
                response_body_truncated: false,
            };
        }
    };

    let req_headers = redact_headers(request.headers());
    let resolved_url = scrub_sensitive_text(&sanitize_url(request.url()), sensitive_values);
    let start = Instant::now();

    match client.execute(request).await {
        Ok(mut resp) => {
            let status = resp.status();
            let resp_headers = redact_and_scrub_headers(resp.headers(), sensitive_values);
            let (body_bytes, body_err) = read_bounded_body(&mut resp, MAX_EXTRACTION_BODY_BYTES).await;
            let latency_ms = start.elapsed().as_secs_f64() * 1000.0;
            let (preview, truncated) = build_preview(&body_bytes, sensitive_values);
            let passed = body_err.is_none() && status.is_success();
            let error = body_err.or_else(|| {
                (!status.is_success()).then(|| format!("received HTTP {}", status.as_u16()))
            });
            DryRunStepTrace {
                phase: DryRunPhase::Iteration,
                step_index: 0,
                order_number,
                step_id: "step_1".to_string(),
                step_name: "Request".to_string(),
                method: config.method.as_str().to_string(),
                resolved_url,
                request_headers: req_headers,
                response_headers: resp_headers,
                status_code: Some(status.as_u16()),
                latency_ms,
                bytes_received: body_bytes.len(),
                passed,
                aborted_iteration: !passed,
                error,
                assertions: vec![DryRunAssertionResult {
                    description: "Status 2xx".to_string(),
                    passed: status.is_success(),
                    detail: (!status.is_success())
                        .then(|| format!("received HTTP {}", status.as_u16())),
                }],
                extracted: Vec::new(),
                response_body_preview: preview,
                response_body_truncated: truncated,
            }
        }
        Err(err) => DryRunStepTrace {
            phase: DryRunPhase::Iteration,
            step_index: 0,
            order_number,
            step_id: "step_1".to_string(),
            step_name: "Request".to_string(),
            method: config.method.as_str().to_string(),
            resolved_url,
            request_headers: req_headers,
            response_headers: HashMap::new(),
            status_code: None,
            latency_ms: start.elapsed().as_secs_f64() * 1000.0,
            bytes_received: 0,
            passed: false,
            aborted_iteration: true,
            error: Some(scrub_sensitive_text(&err.to_string(), sensitive_values)),
            assertions: Vec::new(),
            extracted: Vec::new(),
            response_body_preview: None,
            response_body_truncated: false,
        },
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_single_step_trace(
    client: &Client,
    phase: DryRunPhase,
    order_number: usize,
    step: &CompiledStep,
    vars: &mut HashMap<String, String>,
    list_pools: Option<&mut HashMap<String, SharedListPool>>,
    built_ins: &BuiltInVars,
    auth_cfg: Option<&CompiledAuthConfig>,
    token: Option<&AcquiredToken>,
    sensitive_values: &mut Vec<String>,
) -> DryRunStepTrace {
    let (request, resolved_url, raw_headers) =
        match step.build_request_with_auth(vars, built_ins, auth_cfg, token) {
            Ok(parts) => parts,
            Err(err) => {
                return DryRunStepTrace {
                    phase,
                    step_index: step.step_index,
                    order_number,
                    step_id: step.id.clone(),
                    step_name: step.name.clone(),
                    method: step.method.as_str().to_string(),
                    resolved_url: step.target_preview.clone(),
                    request_headers: HashMap::new(),
                    response_headers: HashMap::new(),
                    status_code: None,
                    latency_ms: 0.0,
                    bytes_received: 0,
                    passed: false,
                    aborted_iteration: step.on_failure == StepFailurePolicy::AbortIteration,
                    error: Some(scrub_sensitive_text(&err, sensitive_values)),
                    assertions: Vec::new(),
                    extracted: Vec::new(),
                    response_body_preview: None,
                    response_body_truncated: false,
                };
            }
        };

    let req_headers = redact_headers(&raw_headers);
    let resolved_url = scrub_sensitive_text(&resolved_url, sensitive_values);
    let step_start = Instant::now();

    match client.execute(request).await {
        Ok(mut resp) => {
            let status = resp.status();
            let resp_headers = resp.headers().clone();
            let (body_bytes, body_err) = read_bounded_body(&mut resp, MAX_EXTRACTION_BODY_BYTES).await;
            let latency_ms = step_start.elapsed().as_secs_f64() * 1000.0;

            if let Some(err) = body_err {
                let (preview, truncated) = build_preview(&body_bytes, sensitive_values);
                let redacted_resp_headers =
                    redact_and_scrub_headers(&resp_headers, sensitive_values);
                return DryRunStepTrace {
                    phase,
                    step_index: step.step_index,
                    order_number,
                    step_id: step.id.clone(),
                    step_name: step.name.clone(),
                    method: step.method.as_str().to_string(),
                    resolved_url,
                    request_headers: req_headers,
                    response_headers: redacted_resp_headers,
                    status_code: Some(status.as_u16()),
                    latency_ms,
                    bytes_received: body_bytes.len(),
                    passed: false,
                    aborted_iteration: step.on_failure == StepFailurePolicy::AbortIteration,
                    error: Some(err),
                    assertions: Vec::new(),
                    extracted: Vec::new(),
                    response_body_preview: preview,
                    response_body_truncated: truncated,
                };
            }

            let eval = step.evaluate_response_with_context(
                status,
                &resp_headers,
                Some(&body_bytes),
                vars,
                list_pools,
                built_ins.vu_id,
                built_ins.iteration,
                true,
            );

            for ex in &eval.extracted {
                if ex.sensitive || is_sensitive_var_name(&ex.name) {
                    if let Some(ref raw_val) = ex.raw_value {
                        if !raw_val.is_empty() {
                            sensitive_values.push(raw_val.clone());
                        }
                    }
                }
            }

            let extracted: Vec<DryRunExtractedVar> = eval
                .extracted
                .into_iter()
                .map(|ex| {
                    let is_sens = ex.sensitive || is_sensitive_var_name(&ex.name);
                    let display_val = match ex.raw_value {
                        Some(ref val) if is_sens => format!("[REDACTED (len={})]", val.len()),
                        Some(val) => val,
                        None => String::new(),
                    };
                    DryRunExtractedVar {
                        name: ex.name,
                        source: ex.source,
                        value: display_val,
                        sensitive: is_sens,
                        found: ex.error.is_none(),
                        required: ex.required,
                        error: ex.error,
                    }
                })
                .collect();

            let assertions: Vec<DryRunAssertionResult> = eval
                .assertions
                .into_iter()
                .map(|a| DryRunAssertionResult {
                    description: a.description,
                    passed: a.passed,
                    detail: a.detail,
                })
                .collect();

            let (preview, truncated) = build_preview(&body_bytes, sensitive_values);
            let redacted_resp_headers = redact_and_scrub_headers(&resp_headers, sensitive_values);
            DryRunStepTrace {
                phase,
                step_index: step.step_index,
                order_number,
                step_id: step.id.clone(),
                step_name: step.name.clone(),
                method: step.method.as_str().to_string(),
                resolved_url,
                request_headers: req_headers,
                response_headers: redacted_resp_headers,
                status_code: Some(status.as_u16()),
                latency_ms,
                bytes_received: body_bytes.len(),
                passed: eval.passed,
                aborted_iteration: !eval.passed && step.on_failure == StepFailurePolicy::AbortIteration,
                error: eval.error_message,
                assertions,
                extracted,
                response_body_preview: preview,
                response_body_truncated: truncated,
            }
        }
        Err(err) => DryRunStepTrace {
            phase,
            step_index: step.step_index,
            order_number,
            step_id: step.id.clone(),
            step_name: step.name.clone(),
            method: step.method.as_str().to_string(),
            resolved_url,
            request_headers: req_headers,
            response_headers: HashMap::new(),
            status_code: None,
            latency_ms: step_start.elapsed().as_secs_f64() * 1000.0,
            bytes_received: 0,
            passed: false,
            aborted_iteration: step.on_failure == StepFailurePolicy::AbortIteration,
            error: Some(scrub_sensitive_text(&err.to_string(), sensitive_values)),
            assertions: Vec::new(),
            extracted: Vec::new(),
            response_body_preview: None,
            response_body_truncated: false,
        },
    }
}

async fn read_bounded_body(
    resp: &mut reqwest::Response,
    max_bytes: usize,
) -> (Vec<u8>, Option<String>) {
    let mut buf = Vec::new();
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                if buf.len().saturating_add(chunk.len()) > max_bytes {
                    let remaining = max_bytes.saturating_sub(buf.len());
                    buf.extend_from_slice(&chunk[..remaining]);
                    return (
                        buf,
                        Some(format!(
                            "BodyExceedsExtractionLimit(max={}B)",
                            max_bytes
                        )),
                    );
                }
                buf.extend_from_slice(&chunk);
            }
            Ok(None) => return (buf, None),
            Err(err) => return (buf, Some(err.to_string())),
        }
    }
}

fn redact_and_scrub_headers(
    headers: &HeaderMap,
    sensitive_values: &[String],
) -> HashMap<String, String> {
    redact_headers(headers)
        .into_iter()
        .map(|(k, v)| (k, scrub_sensitive_text(&v, sensitive_values)))
        .collect()
}

fn build_preview(bytes: &[u8], sensitive_values: &[String]) -> (Option<String>, bool) {
    if bytes.is_empty() {
        return (None, false);
    }
    let truncated = bytes.len() > DRY_RUN_PREVIEW_LIMIT;
    let slice = if truncated {
        &bytes[..DRY_RUN_PREVIEW_LIMIT]
    } else {
        bytes
    };
    let lossy = String::from_utf8_lossy(slice);
    let scrubbed = scrub_sensitive_text(&lossy, sensitive_values);
    (Some(scrubbed), truncated)
}

/// Formats a [`DryRunTraceReport`] as a terminal-friendly `comfy-table` summary.
pub fn render_dry_run_report(report: &DryRunTraceReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "=== 1-VU Dry-Run Trace ({}) | Total: {:.2} ms ===\n",
        if report.completed { "COMPLETED" } else { "FAILED / ABORTED" },
        report.total_duration_ms
    ));

    let mut table = Table::new();
    table
        .load_preset(UTF8_FULL)
        .apply_modifier(UTF8_ROUND_CORNERS)
        .set_content_arrangement(ContentArrangement::Dynamic)
        .set_header(vec![
            Cell::new("#"),
            Cell::new("Phase"),
            Cell::new("Step"),
            Cell::new("Method"),
            Cell::new("Target"),
            Cell::new("Status"),
            Cell::new("Latency"),
            Cell::new("Bytes"),
            Cell::new("Result"),
        ]);

    for step in &report.steps {
        let status = step
            .status_code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "ERR".to_string());
        let result = if step.passed {
            "PASS".to_string()
        } else {
            format!(
                "FAIL ({})",
                step.error.as_deref().unwrap_or("unknown error")
            )
        };
        table.add_row(vec![
            Cell::new(step.order_number.to_string()),
            Cell::new(step.phase.label()),
            Cell::new(&step.step_name),
            Cell::new(&step.method),
            Cell::new(&step.resolved_url),
            Cell::new(status),
            Cell::new(format!("{:.2} ms", step.latency_ms)),
            Cell::new(step.bytes_received.to_string()),
            Cell::new(result),
        ]);
    }

    out.push_str(&table.to_string());
    out.push('\n');

    for step in &report.steps {
        if !step.extracted.is_empty() {
            out.push_str(&format!(
                "\nStep #{} [{}] Extracted Variables:\n",
                step.order_number,
                step.phase.label()
            ));
            for var in &step.extracted {
                if var.found {
                    out.push_str(&format!(
                        "  - {} ({}) = {}\n",
                        var.name, var.source, var.value
                    ));
                } else {
                    out.push_str(&format!(
                        "  - {} ({}) = MISSING ({})\n",
                        var.name,
                        var.source,
                        var.error.as_deref().unwrap_or("missing")
                    ));
                }
            }
        }
    }

    out
}

/// Phase selector for single-event pre-flight tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreflightEventPhase {
    Auth,
    RunSetup,
    VuSetup,
    Iteration,
    SingleTarget,
}

impl PreflightEventPhase {
    pub fn to_dry_run_phase(self) -> DryRunPhase {
        match self {
            Self::Auth => DryRunPhase::Auth,
            Self::RunSetup => DryRunPhase::RunSetup,
            Self::VuSetup => DryRunPhase::VuSetup,
            Self::Iteration => DryRunPhase::Iteration,
            Self::SingleTarget => DryRunPhase::SingleTarget,
        }
    }
}

/// Target scope for a pre-flight test request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum PreflightTarget {
    /// Execute a single configured event (`auth`, `run_setup`, `vu_setup`, `iteration`, or `single_target`).
    SingleEvent {
        phase: PreflightEventPhase,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step_id: Option<String>,
    },
    /// Execute independent async test probes across all configured events concurrently.
    AllEventsAsync,
}

/// Execution outcome status for a single pre-flight event trace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PreflightEventStatus {
    Passed,
    Failed,
    Skipped,
    Blocked,
}

impl PreflightEventStatus {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Passed => "PASS",
            Self::Failed => "FAIL",
            Self::Skipped => "SKIPPED",
            Self::Blocked => "BLOCKED",
        }
    }
}

/// Per-event pre-flight diagnostic trace extending [`DryRunStepTrace`] with explicit status.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreflightEventTrace {
    pub status: PreflightEventStatus,
    #[serde(flatten)]
    pub trace: DryRunStepTrace,
}

/// Options controlling pre-flight test execution.
#[derive(Debug, Clone)]
pub struct PreflightTestOptions {
    /// Whether to run/include the configured Auth flow when auth is enabled (default: `true`).
    pub include_auth: bool,
    /// Optional ad-hoc variable overrides for isolated single-event testing.
    pub seed_vars: HashMap<String, String>,
    /// Optional ephemeral cached preview token to reuse in `RunShared` mode.
    pub cached_token: Option<AcquiredToken>,
    /// Maximum concurrent async probes (clamped to `1..=PREFLIGHT_MAX_CONCURRENCY`).
    pub max_concurrency: usize,
}

impl Default for PreflightTestOptions {
    fn default() -> Self {
        Self {
            include_auth: true,
            seed_vars: HashMap::new(),
            cached_token: None,
            max_concurrency: PREFLIGHT_MAX_CONCURRENCY,
        }
    }
}

/// Structured, redacted report returned by `POST /api/preflight/test` and CLI pre-flight flags.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreflightReport {
    pub mode: String,
    pub completed: bool,
    pub passed_count: usize,
    pub failed_count: usize,
    pub skipped_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_scope: Option<AuthScope>,
    pub reused_preview_token: bool,
    pub total_duration_ms: f64,
    pub events: Vec<PreflightEventTrace>,
}

/// Execution output returning the public redacted [`PreflightReport`] alongside any freshly
/// acquired token for optional in-memory server-side preview caching (never serialized).
pub struct PreflightExecutionOutput {
    pub report: PreflightReport,
    pub acquired_token: Option<AcquiredToken>,
}

fn effective_auth_input(input: &BenchmarkConfigInput) -> Option<&crate::auth::AuthConfigInput> {
    input
        .auth
        .as_ref()
        .or_else(|| input.scenario.as_ref().and_then(|s| s.auth.as_ref()))
        .filter(|a| a.enabled)
}

fn effective_base_url(input: &BenchmarkConfigInput) -> Option<String> {
    if input.mode == RequestMode::Sequence {
        input
            .scenario
            .as_ref()
            .and_then(|s| s.base_url.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    } else {
        single_target_origin_str(&input.url)
    }
}

fn single_target_origin_str(target_url: &str) -> Option<String> {
    let dummy = parse_template(target_url)
        .map(|t| t.render_with_dummy())
        .unwrap_or_else(|_| target_url.to_string());
    let parsed = Url::parse(dummy.trim()).ok()?;
    let host = parsed.host_str()?;
    let port = parsed.port().map(|p| format!(":{p}")).unwrap_or_default();
    Some(format!("{}://{host}{port}", parsed.scheme()))
}

fn collect_initial_and_seed_vars(
    input: &BenchmarkConfigInput,
    seed_vars: &HashMap<String, String>,
) -> (HashMap<String, String>, Vec<String>) {
    let mut vars = HashMap::new();
    let mut sensitive_values = Vec::new();

    if let Some(ref sc) = input.scenario {
        for var in &sc.initial_variables {
            let name = var.name.trim().to_string();
            if name.is_empty() {
                continue;
            }
            let is_sens = var.sensitive || is_sensitive_var_name(&name);
            if is_sens && !var.value.is_empty() {
                sensitive_values.push(var.value.clone());
            }
            vars.insert(name, var.value.clone());
        }
    }

    for (k, v) in seed_vars {
        let name = k.trim().to_string();
        if name.is_empty() {
            continue;
        }
        if is_sensitive_var_name(&name) && !v.is_empty() {
            sensitive_values.push(v.clone());
        }
        vars.insert(name, v.clone());
    }

    (vars, sensitive_values)
}

fn collect_all_steps_by_phase(
    input: &BenchmarkConfigInput,
) -> (Vec<ApiStepInput>, Vec<ApiStepInput>, Vec<ApiStepInput>) {
    let mut run_setup = Vec::new();
    let mut vu_setup = Vec::new();
    let mut iteration = Vec::new();

    for step in &input.setup_steps {
        if step.phase == StepLifecyclePhase::VuSetup {
            vu_setup.push(step.clone());
        } else {
            run_setup.push(step.clone());
        }
    }

    if let Some(ref sc) = input.scenario {
        for step in &sc.setup_steps {
            if step.phase == StepLifecyclePhase::VuSetup {
                vu_setup.push(step.clone());
            } else {
                run_setup.push(step.clone());
            }
        }
        for step in &sc.steps {
            match step.phase {
                StepLifecyclePhase::RunSetup => run_setup.push(step.clone()),
                StepLifecyclePhase::VuSetup => vu_setup.push(step.clone()),
                StepLifecyclePhase::Iteration => iteration.push(step.clone()),
            }
        }
    }

    (run_setup, vu_setup, iteration)
}

fn build_auth_trace_from_outcome(
    auth_cfg: &CompiledAuthConfig,
    order_number: usize,
    outcome: crate::auth::DryRunAuthOutcome,
) -> (PreflightEventTrace, Option<AcquiredToken>) {
    let passed = outcome.error.is_none();
    let extracted = if passed {
        let len = outcome.token.raw_token.len();
        vec![DryRunExtractedVar {
            name: auth_cfg.variable_name.clone(),
            source: auth_cfg.token_source_label.clone(),
            value: format!("[REDACTED (len={len})]"),
            sensitive: true,
            found: true,
            required: true,
            error: None,
        }]
    } else {
        vec![DryRunExtractedVar {
            name: auth_cfg.variable_name.clone(),
            source: auth_cfg.token_source_label.clone(),
            value: String::new(),
            sensitive: true,
            found: false,
            required: true,
            error: outcome.error.clone(),
        }]
    };
    let assertions = vec![DryRunAssertionResult {
        description: "Auth Token Acquired".to_string(),
        passed,
        detail: outcome.error.clone(),
    }];

    let token_opt = passed.then_some(outcome.token);
    let event = PreflightEventTrace {
        status: if passed {
            PreflightEventStatus::Passed
        } else {
            PreflightEventStatus::Failed
        },
        trace: DryRunStepTrace {
            phase: DryRunPhase::Auth,
            step_index: 0,
            order_number,
            step_id: "auth".to_string(),
            step_name: "Acquire Access Token".to_string(),
            method: auth_cfg.method_label(),
            resolved_url: outcome.resolved_url,
            request_headers: outcome.request_headers,
            response_headers: outcome.response_headers,
            status_code: outcome.status_code,
            latency_ms: outcome.latency_ms,
            bytes_received: outcome.bytes_received,
            passed,
            aborted_iteration: !passed,
            error: outcome.error,
            assertions,
            extracted,
            response_body_preview: outcome.response_body_preview,
            response_body_truncated: outcome.response_body_truncated,
        },
    };
    (event, token_opt)
}

fn build_cached_auth_trace(
    auth_cfg: &CompiledAuthConfig,
    order_number: usize,
    token: &AcquiredToken,
) -> PreflightEventTrace {
    let len = token.raw_token.len();
    PreflightEventTrace {
        status: PreflightEventStatus::Passed,
        trace: DryRunStepTrace {
            phase: DryRunPhase::Auth,
            step_index: 0,
            order_number,
            step_id: "auth".to_string(),
            step_name: "Reuse Preview Access Token".to_string(),
            method: auth_cfg.method_label(),
            resolved_url: auth_cfg.target_preview.clone(),
            request_headers: HashMap::new(),
            response_headers: HashMap::new(),
            status_code: None,
            latency_ms: 0.0,
            bytes_received: 0,
            passed: true,
            aborted_iteration: false,
            error: None,
            assertions: vec![DryRunAssertionResult {
                description: "Reused Cached Preview Token".to_string(),
                passed: true,
                detail: None,
            }],
            extracted: vec![DryRunExtractedVar {
                name: auth_cfg.variable_name.clone(),
                source: format!("cached:{}", auth_cfg.token_source_label),
                value: format!("[REDACTED (len={len})]"),
                sensitive: true,
                found: true,
                required: true,
                error: None,
            }],
            response_body_preview: None,
            response_body_truncated: false,
        },
    }
}

fn build_blocked_event_trace(
    phase: DryRunPhase,
    step_index: usize,
    order_number: usize,
    step_id: String,
    step_name: String,
    method: String,
    target_preview: String,
    reason: String,
) -> PreflightEventTrace {
    PreflightEventTrace {
        status: PreflightEventStatus::Blocked,
        trace: DryRunStepTrace {
            phase,
            step_index,
            order_number,
            step_id,
            step_name,
            method,
            resolved_url: target_preview,
            request_headers: HashMap::new(),
            response_headers: HashMap::new(),
            status_code: None,
            latency_ms: 0.0,
            bytes_received: 0,
            passed: false,
            aborted_iteration: true,
            error: Some(reason),
            assertions: Vec::new(),
            extracted: Vec::new(),
            response_body_preview: None,
            response_body_truncated: false,
        },
    }
}

fn build_compile_error_event_trace(
    phase: DryRunPhase,
    step_index: usize,
    order_number: usize,
    step_id: String,
    step_name: String,
    method: String,
    target_preview: String,
    error: String,
) -> PreflightEventTrace {
    PreflightEventTrace {
        status: PreflightEventStatus::Failed,
        trace: DryRunStepTrace {
            phase,
            step_index,
            order_number,
            step_id,
            step_name,
            method,
            resolved_url: target_preview,
            request_headers: HashMap::new(),
            response_headers: HashMap::new(),
            status_code: None,
            latency_ms: 0.0,
            bytes_received: 0,
            passed: false,
            aborted_iteration: true,
            error: Some(error),
            assertions: Vec::new(),
            extracted: Vec::new(),
            response_body_preview: None,
            response_body_truncated: false,
        },
    }
}

async fn execute_single_target_from_input(
    client: &Client,
    input: &BenchmarkConfigInput,
    order_number: usize,
    vars: &HashMap<String, String>,
    built_ins: &BuiltInVars,
    auth_cfg: Option<&CompiledAuthConfig>,
    token: Option<&AcquiredToken>,
    sensitive_values: &[String],
) -> PreflightEventTrace {
    let mut local_sensitive = sensitive_values.to_vec();
    if let Some(tok) = token {
        if !tok.raw_token.is_empty() {
            local_sensitive.push(tok.raw_token.clone());
        }
    }

    let raw_url = input.url.trim();
    if raw_url.is_empty() {
        return build_compile_error_event_trace(
            DryRunPhase::SingleTarget,
            0,
            order_number,
            "single_target".to_string(),
            "Target Request".to_string(),
            input.method.to_string(),
            String::new(),
            "target URL cannot be empty".to_string(),
        );
    }

    let url_tpl = match parse_template(raw_url) {
        Ok(t) => t,
        Err(err) => {
            return build_compile_error_event_trace(
                DryRunPhase::SingleTarget,
                0,
                order_number,
                "single_target".to_string(),
                "Target Request".to_string(),
                input.method.to_string(),
                sanitize_url_string_preserving_templates(raw_url),
                format!("URL template error: {err}"),
            );
        }
    };

    let mut effective_vars = vars.clone();
    if let (Some(auth), Some(tok)) = (auth_cfg, token) {
        effective_vars.insert(auth.variable_name.clone(), tok.raw_token.clone());
    }

    let rendered_url = url_tpl.render(&effective_vars, built_ins);
    let parsed_url = match validate_target_url(&rendered_url) {
        Ok(u) => u,
        Err(err) => {
            return build_compile_error_event_trace(
                DryRunPhase::SingleTarget,
                0,
                order_number,
                "single_target".to_string(),
                "Target Request".to_string(),
                input.method.to_string(),
                scrub_sensitive_text(&sanitize_url_string_preserving_templates(raw_url), &local_sensitive),
                scrub_sensitive_text(&err.to_string(), &local_sensitive),
            );
        }
    };

    let mut request = Request::new(Method::from(input.method), parsed_url);
    let mut resolved_headers = HeaderMap::new();
    for entry in &input.headers {
        if !entry.enabled {
            continue;
        }
        let name_trimmed = entry.name.trim();
        let Ok(header_name) = HeaderName::from_bytes(name_trimmed.as_bytes()) else {
            return build_compile_error_event_trace(
                DryRunPhase::SingleTarget,
                0,
                order_number,
                "single_target".to_string(),
                "Target Request".to_string(),
                input.method.to_string(),
                scrub_sensitive_text(&sanitize_url(request.url()), &local_sensitive),
                format!("invalid header name '{name_trimmed}'"),
            );
        };
        let tpl = match parse_template(entry.value.trim()) {
            Ok(t) => t,
            Err(err) => {
                return build_compile_error_event_trace(
                    DryRunPhase::SingleTarget,
                    0,
                    order_number,
                    "single_target".to_string(),
                    "Target Request".to_string(),
                    input.method.to_string(),
                    scrub_sensitive_text(&sanitize_url(request.url()), &local_sensitive),
                    format!("header '{name_trimmed}' template error: {err}"),
                );
            }
        };
        let rendered_val = tpl.render(&effective_vars, built_ins);
        if is_sensitive_header(name_trimmed) && !rendered_val.is_empty() {
            local_sensitive.push(rendered_val.clone());
        }
        let Ok(val) = HeaderValue::from_str(rendered_val.trim()) else {
            return build_compile_error_event_trace(
                DryRunPhase::SingleTarget,
                0,
                order_number,
                "single_target".to_string(),
                "Target Request".to_string(),
                input.method.to_string(),
                scrub_sensitive_text(&sanitize_url(request.url()), &local_sensitive),
                format!("invalid value for header '{name_trimmed}'"),
            );
        };
        resolved_headers.append(header_name, val);
    }
    if !resolved_headers.is_empty() {
        *request.headers_mut() = resolved_headers;
    }

    match input.body_mode {
        BodyMode::None => {}
        BodyMode::Raw => {
            if let Some(ref body) = input.body {
                if !body.is_empty() {
                    let rendered = parse_template(body)
                        .map(|t| t.render(&effective_vars, built_ins))
                        .unwrap_or_else(|_| body.clone());
                    *request.body_mut() = Some(Body::from(rendered));
                }
            }
        }
        BodyMode::File => {
            if let Some(ref path) = input.body_file {
                match std::fs::read(path) {
                    Ok(bytes) => {
                        if let Ok(text) = std::str::from_utf8(&bytes) {
                            let rendered = parse_template(text)
                                .map(|t| t.render(&effective_vars, built_ins))
                                .unwrap_or_else(|_| text.to_string());
                            *request.body_mut() = Some(Body::from(rendered));
                        } else if !bytes.is_empty() {
                            *request.body_mut() = Some(Body::from(bytes));
                        }
                    }
                    Err(err) => {
                        return build_compile_error_event_trace(
                            DryRunPhase::SingleTarget,
                            0,
                            order_number,
                            "single_target".to_string(),
                            "Target Request".to_string(),
                            input.method.to_string(),
                            scrub_sensitive_text(&sanitize_url(request.url()), &local_sensitive),
                            format!("failed to read body file '{}': {err}", path.display()),
                        );
                    }
                }
            }
        }
    }

    if let (Some(auth), Some(tok)) = (auth_cfg, token) {
        auth.injection.apply_to_request(&mut request, tok);
    }

    let req_headers = redact_headers(request.headers());
    let resolved_url = scrub_sensitive_text(&sanitize_url(request.url()), &local_sensitive);
    let start = Instant::now();

    match client.execute(request).await {
        Ok(mut resp) => {
            let status = resp.status();
            let resp_headers = redact_and_scrub_headers(resp.headers(), &local_sensitive);
            let (body_bytes, body_err) =
                read_bounded_body(&mut resp, MAX_EXTRACTION_BODY_BYTES).await;
            let latency_ms = start.elapsed().as_secs_f64() * 1000.0;
            let (preview, truncated) = build_preview(&body_bytes, &local_sensitive);
            let passed = body_err.is_none() && status.is_success();
            let error = body_err.or_else(|| {
                (!status.is_success()).then(|| format!("received HTTP {}", status.as_u16()))
            });
            PreflightEventTrace {
                status: if passed {
                    PreflightEventStatus::Passed
                } else {
                    PreflightEventStatus::Failed
                },
                trace: DryRunStepTrace {
                    phase: DryRunPhase::SingleTarget,
                    step_index: 0,
                    order_number,
                    step_id: "single_target".to_string(),
                    step_name: "Target Request".to_string(),
                    method: input.method.to_string(),
                    resolved_url,
                    request_headers: req_headers,
                    response_headers: resp_headers,
                    status_code: Some(status.as_u16()),
                    latency_ms,
                    bytes_received: body_bytes.len(),
                    passed,
                    aborted_iteration: !passed,
                    error,
                    assertions: vec![DryRunAssertionResult {
                        description: "Status 2xx".to_string(),
                        passed: status.is_success(),
                        detail: (!status.is_success())
                            .then(|| format!("received HTTP {}", status.as_u16())),
                    }],
                    extracted: Vec::new(),
                    response_body_preview: preview,
                    response_body_truncated: truncated,
                },
            }
        }
        Err(err) => PreflightEventTrace {
            status: PreflightEventStatus::Failed,
            trace: DryRunStepTrace {
                phase: DryRunPhase::SingleTarget,
                step_index: 0,
                order_number,
                step_id: "single_target".to_string(),
                step_name: "Target Request".to_string(),
                method: input.method.to_string(),
                resolved_url,
                request_headers: req_headers,
                response_headers: HashMap::new(),
                status_code: None,
                latency_ms: start.elapsed().as_secs_f64() * 1000.0,
                bytes_received: 0,
                passed: false,
                aborted_iteration: true,
                error: Some(scrub_sensitive_text(&err.to_string(), &local_sensitive)),
                assertions: Vec::new(),
                extracted: Vec::new(),
                response_body_preview: None,
                response_body_truncated: false,
            },
        },
    }
}

/// Executes either an individual single-event pre-flight test or concurrent async probes
/// across all configured events (including Auth flow), with strict credential redaction.
pub async fn execute_preflight_test(
    input: &BenchmarkConfigInput,
    target: &PreflightTarget,
    options: &PreflightTestOptions,
) -> Result<PreflightExecutionOutput> {
    let default_timeout = parse_timeout(&input.timeout).unwrap_or(Duration::from_millis(5000));
    let client = Client::builder()
        .pool_max_idle_per_host(options.max_concurrency.clamp(1, PREFLIGHT_MAX_CONCURRENCY))
        .tcp_nodelay(true)
        .timeout(default_timeout)
        .redirect(Policy::none())
        .no_proxy()
        .user_agent(crate::client::DEFAULT_USER_AGENT)
        .build()
        .context("failed to initialize pre-flight HTTP client")?;

    tokio::time::timeout(
        PREFLIGHT_OVERALL_TIMEOUT,
        execute_preflight_inner(&client, input, target, options, default_timeout),
    )
    .await
    .map_err(|_| anyhow::anyhow!("pre-flight test exceeded 30s execution cap"))?
}

async fn execute_preflight_inner(
    client: &Client,
    input: &BenchmarkConfigInput,
    target: &PreflightTarget,
    options: &PreflightTestOptions,
    default_timeout: Duration,
) -> Result<PreflightExecutionOutput> {
    let run_start = Instant::now();
    let (mut vars, mut sensitive_values) = collect_initial_and_seed_vars(input, &options.seed_vars);
    let base_url = effective_base_url(input);
    let single_target_url = (!input.url.trim().is_empty()).then_some(input.url.as_str());
    let default_headers: Vec<HeaderEntry> = input
        .scenario
        .as_ref()
        .map(|s| s.default_headers.clone())
        .unwrap_or_default();

    let auth_input = effective_auth_input(input);
    let auth_scope = auth_input.map(|a| a.scope);

    let compiled_auth: Option<Result<Arc<CompiledAuthConfig>, String>> = auth_input.map(|auth_cfg| {
        compile_auth_config(auth_cfg, base_url.as_deref(), single_target_url, default_timeout)
            .map(Arc::new)
    });

    if let Some(Ok(ref auth_cfg)) = compiled_auth {
        for secret in &auth_cfg.sensitive_secrets {
            if !secret.is_empty() {
                sensitive_values.push(secret.clone());
            }
        }
    }

    let built_ins = BuiltInVars {
        vu_id: 0,
        iteration: 1,
        timestamp_ms: current_timestamp_ms(),
    };

    let mut events: Vec<PreflightEventTrace> = Vec::new();
    let mut freshly_acquired_token: Option<AcquiredToken> = None;
    let mut reused_preview_token = false;

    match target {
        PreflightTarget::SingleEvent { phase, step_id } => {
            if *phase == PreflightEventPhase::Auth {
                let Some(auth_res) = compiled_auth else {
                    anyhow::bail!("authentication is not enabled in this configuration");
                };
                match auth_res {
                    Ok(auth_cfg) => {
                        let outcome = auth_cfg
                            .execute_dry_run_auth(client, &vars, &built_ins, &mut sensitive_values)
                            .await;
                        let (ev, tok) = build_auth_trace_from_outcome(&auth_cfg, 1, outcome);
                        freshly_acquired_token = tok;
                        events.push(ev);
                    }
                    Err(err) => {
                        events.push(build_compile_error_event_trace(
                            DryRunPhase::Auth,
                            0,
                            1,
                            "auth".to_string(),
                            "Acquire Access Token".to_string(),
                            auth_input
                                .map(|a| a.method.to_string())
                                .unwrap_or_else(|| "POST".to_string()),
                            auth_input
                                .map(|a| sanitize_url_string_preserving_templates(&a.url))
                                .unwrap_or_default(),
                            err,
                        ));
                    }
                }
            } else {
                // Determine whether this single event needs auth.
                let (run_setup_steps, vu_setup_steps, iter_steps) = collect_all_steps_by_phase(input);

                let target_step_info: Option<(ApiStepInput, StepLifecyclePhase, usize)> = match phase {
                    PreflightEventPhase::SingleTarget => None,
                    PreflightEventPhase::RunSetup => {
                        find_step_by_id_or_index(&run_setup_steps, step_id.as_deref())
                            .map(|(idx, s)| (s.clone(), StepLifecyclePhase::RunSetup, idx))
                    }
                    PreflightEventPhase::VuSetup => {
                        find_step_by_id_or_index(&vu_setup_steps, step_id.as_deref())
                            .map(|(idx, s)| (s.clone(), StepLifecyclePhase::VuSetup, idx))
                    }
                    PreflightEventPhase::Iteration => {
                        find_step_by_id_or_index(&iter_steps, step_id.as_deref())
                            .map(|(idx, s)| (s.clone(), StepLifecyclePhase::Iteration, idx))
                    }
                    PreflightEventPhase::Auth => unreachable!(),
                };

                if *phase != PreflightEventPhase::SingleTarget && target_step_info.is_none() {
                    anyhow::bail!(
                        "event '{}' not found in phase '{:?}'",
                        step_id.as_deref().unwrap_or("<missing>"),
                        phase
                    );
                }

                let target_uses_auth = match &target_step_info {
                    Some((step, _, _)) => step.use_auth,
                    None => true, // SingleTarget uses auth when enabled
                };

                let mut active_auth_cfg: Option<Arc<CompiledAuthConfig>> = None;
                let mut active_token: Option<AcquiredToken> = None;
                let mut auth_failed = false;

                if options.include_auth && target_uses_auth {
                    if let Some(auth_res) = compiled_auth {
                        match auth_res {
                            Ok(auth_cfg) => {
                                active_auth_cfg = Some(Arc::clone(&auth_cfg));
                                if let Some(ref cached) = options.cached_token {
                                    reused_preview_token = true;
                                    sensitive_values.push(cached.raw_token.clone());
                                    events.push(build_cached_auth_trace(&auth_cfg, 1, cached));
                                    active_token = Some(cached.clone());
                                } else {
                                    let outcome = auth_cfg
                                        .execute_dry_run_auth(
                                            client,
                                            &vars,
                                            &built_ins,
                                            &mut sensitive_values,
                                        )
                                        .await;
                                    let (ev, tok) =
                                        build_auth_trace_from_outcome(&auth_cfg, 1, outcome);
                                    if let Some(t) = tok {
                                        freshly_acquired_token = Some(t.clone());
                                        active_token = Some(t);
                                    } else {
                                        auth_failed = true;
                                    }
                                    events.push(ev);
                                }
                            }
                            Err(err) => {
                                auth_failed = true;
                                events.push(build_compile_error_event_trace(
                                    DryRunPhase::Auth,
                                    0,
                                    1,
                                    "auth".to_string(),
                                    "Acquire Access Token".to_string(),
                                    auth_input
                                        .map(|a| a.method.to_string())
                                        .unwrap_or_else(|| "POST".to_string()),
                                    auth_input
                                        .map(|a| sanitize_url_string_preserving_templates(&a.url))
                                        .unwrap_or_default(),
                                    err,
                                ));
                            }
                        }
                    }
                }

                let next_order = events.len() + 1;
                if auth_failed {
                    match &target_step_info {
                        Some((step, _, idx)) => {
                            events.push(build_blocked_event_trace(
                                phase.to_dry_run_phase(),
                                *idx,
                                next_order,
                                step.id.clone(),
                                step.name.clone(),
                                step.method.to_string(),
                                sanitize_url_string_preserving_templates(&step.url),
                                "blocked: auth token acquisition failed".to_string(),
                            ));
                        }
                        None => {
                            events.push(build_blocked_event_trace(
                                DryRunPhase::SingleTarget,
                                0,
                                next_order,
                                "single_target".to_string(),
                                "Target Request".to_string(),
                                input.method.to_string(),
                                sanitize_url_string_preserving_templates(&input.url),
                                "blocked: auth token acquisition failed".to_string(),
                            ));
                        }
                    }
                } else {
                    match target_step_info {
                        None => {
                            let ev = execute_single_target_from_input(
                                client,
                                input,
                                next_order,
                                &vars,
                                &built_ins,
                                active_auth_cfg.as_deref(),
                                active_token.as_ref(),
                                &sensitive_values,
                            )
                            .await;
                            events.push(ev);
                        }
                        Some((step, lifecycle_phase, idx)) => {
                            match compile_single_step_standalone(
                                &step,
                                lifecycle_phase,
                                idx,
                                next_order,
                                base_url.as_deref(),
                                &default_headers,
                            ) {
                                Ok(compiled_step) => {
                                    let trace = execute_single_step_trace(
                                        client,
                                        phase.to_dry_run_phase(),
                                        next_order,
                                        &compiled_step,
                                        &mut vars,
                                        None,
                                        &built_ins,
                                        active_auth_cfg.as_deref(),
                                        active_token.as_ref(),
                                        &mut sensitive_values,
                                    )
                                    .await;
                                    let status = if trace.passed {
                                        PreflightEventStatus::Passed
                                    } else {
                                        PreflightEventStatus::Failed
                                    };
                                    events.push(PreflightEventTrace { status, trace });
                                }
                                Err(err) => {
                                    events.push(build_compile_error_event_trace(
                                        phase.to_dry_run_phase(),
                                        idx,
                                        next_order,
                                        step.id,
                                        step.name,
                                        step.method.to_string(),
                                        sanitize_url_string_preserving_templates(&step.url),
                                        err.to_string(),
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
        PreflightTarget::AllEventsAsync => {
            let (run_setup_steps, vu_setup_steps, iter_steps) = collect_all_steps_by_phase(input);

            enum AsyncProbeItem {
                Step {
                    phase: DryRunPhase,
                    lifecycle: StepLifecyclePhase,
                    step_index: usize,
                    step: ApiStepInput,
                },
                SingleTarget,
            }

            let mut probe_items: Vec<AsyncProbeItem> = Vec::new();
            for (idx, step) in run_setup_steps.into_iter().enumerate() {
                if step.enabled {
                    probe_items.push(AsyncProbeItem::Step {
                        phase: DryRunPhase::RunSetup,
                        lifecycle: StepLifecyclePhase::RunSetup,
                        step_index: idx,
                        step,
                    });
                }
            }
            for (idx, step) in vu_setup_steps.into_iter().enumerate() {
                if step.enabled {
                    probe_items.push(AsyncProbeItem::Step {
                        phase: DryRunPhase::VuSetup,
                        lifecycle: StepLifecyclePhase::VuSetup,
                        step_index: idx,
                        step,
                    });
                }
            }
            if input.mode == RequestMode::Sequence {
                for (idx, step) in iter_steps.into_iter().enumerate() {
                    if step.enabled {
                        probe_items.push(AsyncProbeItem::Step {
                            phase: DryRunPhase::Iteration,
                            lifecycle: StepLifecyclePhase::Iteration,
                            step_index: idx,
                            step,
                        });
                    }
                }
            } else if !input.url.trim().is_empty() {
                probe_items.push(AsyncProbeItem::SingleTarget);
            }

            let mut shared_auth_cfg: Option<Arc<CompiledAuthConfig>> = None;
            let mut shared_token: Option<Arc<AcquiredToken>> = None;
            let mut shared_auth_failed = false;
            let mut per_vu_auth_cfg: Option<Arc<CompiledAuthConfig>> = None;

            if options.include_auth {
                if let Some(auth_res) = compiled_auth {
                    match auth_res {
                        Ok(auth_cfg) => {
                            if auth_cfg.scope == AuthScope::PerVu {
                                // Validate Auth once explicitly for VU #0, and let each probe acquire its own per-VU token.
                                per_vu_auth_cfg = Some(Arc::clone(&auth_cfg));
                                let outcome = auth_cfg
                                    .execute_dry_run_auth(
                                        client,
                                        &vars,
                                        &built_ins,
                                        &mut sensitive_values,
                                    )
                                    .await;
                                let (ev, tok) =
                                    build_auth_trace_from_outcome(&auth_cfg, 1, outcome);
                                if let Some(t) = tok {
                                    freshly_acquired_token = Some(t);
                                }
                                events.push(ev);
                            } else {
                                shared_auth_cfg = Some(Arc::clone(&auth_cfg));
                                if let Some(ref cached) = options.cached_token {
                                    reused_preview_token = true;
                                    sensitive_values.push(cached.raw_token.clone());
                                    events.push(build_cached_auth_trace(&auth_cfg, 1, cached));
                                    shared_token = Some(Arc::new(cached.clone()));
                                } else {
                                    let outcome = auth_cfg
                                        .execute_dry_run_auth(
                                            client,
                                            &vars,
                                            &built_ins,
                                            &mut sensitive_values,
                                        )
                                        .await;
                                    let (ev, tok) =
                                        build_auth_trace_from_outcome(&auth_cfg, 1, outcome);
                                    if let Some(t) = tok {
                                        freshly_acquired_token = Some(t.clone());
                                        shared_token = Some(Arc::new(t));
                                    } else {
                                        shared_auth_failed = true;
                                    }
                                    events.push(ev);
                                }
                            }
                        }
                        Err(err) => {
                            shared_auth_failed = true;
                            events.push(build_compile_error_event_trace(
                                DryRunPhase::Auth,
                                0,
                                1,
                                "auth".to_string(),
                                "Acquire Access Token".to_string(),
                                auth_input
                                    .map(|a| a.method.to_string())
                                    .unwrap_or_else(|| "POST".to_string()),
                                auth_input
                                    .map(|a| sanitize_url_string_preserving_templates(&a.url))
                                    .unwrap_or_default(),
                                err,
                            ));
                        }
                    }
                }
            }

            if probe_items.is_empty() && events.is_empty() {
                anyhow::bail!("no enabled events configured to test");
            }

            let order_offset = events.len();
            let semaphore = Arc::new(Semaphore::new(
                options.max_concurrency.clamp(1, PREFLIGHT_MAX_CONCURRENCY),
            ));
            let base_vars = Arc::new(vars);
            let base_sensitive = Arc::new(sensitive_values);
            let base_url_arc = Arc::new(base_url);
            let default_headers_arc = Arc::new(default_headers);

            let futs = probe_items.into_iter().enumerate().map(|(probe_idx, item)| {
                let sem = Arc::clone(&semaphore);
                let client = client.clone();
                let vars_arc = Arc::clone(&base_vars);
                let sens_arc = Arc::clone(&base_sensitive);
                let base_url_ref = Arc::clone(&base_url_arc);
                let default_headers_ref = Arc::clone(&default_headers_arc);
                let shared_auth = shared_auth_cfg.clone();
                let shared_tok = shared_token.clone();
                let per_vu_auth = per_vu_auth_cfg.clone();
                let input_clone = input.clone();
                let order_number = order_offset + probe_idx + 1;

                async move {
                    let _permit = sem.acquire_owned().await.ok();
                    let probe_built_ins = BuiltInVars {
                        vu_id: probe_idx + 1,
                        iteration: 1,
                        timestamp_ms: current_timestamp_ms(),
                    };

                    let mut local_vars = (*vars_arc).clone();
                    let mut local_sensitive = (*sens_arc).clone();

                    let item_uses_auth = match &item {
                        AsyncProbeItem::Step { step, .. } => step.use_auth,
                        AsyncProbeItem::SingleTarget => true,
                    };

                    // Resolve auth token for this probe
                    let (probe_auth_cfg, probe_token): (
                        Option<Arc<CompiledAuthConfig>>,
                        Option<AcquiredToken>,
                    ) = if !item_uses_auth {
                        (None, None)
                    } else if shared_auth_failed {
                        return match item {
                            AsyncProbeItem::Step {
                                phase,
                                step_index,
                                step,
                                ..
                            } => build_blocked_event_trace(
                                phase,
                                step_index,
                                order_number,
                                step.id,
                                step.name,
                                step.method.to_string(),
                                sanitize_url_string_preserving_templates(&step.url),
                                "blocked: auth token acquisition failed".to_string(),
                            ),
                            AsyncProbeItem::SingleTarget => build_blocked_event_trace(
                                DryRunPhase::SingleTarget,
                                0,
                                order_number,
                                "single_target".to_string(),
                                "Target Request".to_string(),
                                input_clone.method.to_string(),
                                sanitize_url_string_preserving_templates(&input_clone.url),
                                "blocked: auth token acquisition failed".to_string(),
                            ),
                        };
                    } else if let Some(ref pvu) = per_vu_auth {
                        let auth_outcome = pvu
                            .execute_dry_run_auth(
                                &client,
                                &local_vars,
                                &probe_built_ins,
                                &mut local_sensitive,
                            )
                            .await;
                        if let Some(err) = auth_outcome.error {
                            return match item {
                                AsyncProbeItem::Step {
                                    phase,
                                    step_index,
                                    step,
                                    ..
                                } => build_blocked_event_trace(
                                    phase,
                                    step_index,
                                    order_number,
                                    step.id,
                                    step.name,
                                    step.method.to_string(),
                                    sanitize_url_string_preserving_templates(&step.url),
                                    format!("blocked: per-VU auth failed ({err})"),
                                ),
                                AsyncProbeItem::SingleTarget => build_blocked_event_trace(
                                    DryRunPhase::SingleTarget,
                                    0,
                                    order_number,
                                    "single_target".to_string(),
                                    "Target Request".to_string(),
                                    input_clone.method.to_string(),
                                    sanitize_url_string_preserving_templates(&input_clone.url),
                                    format!("blocked: per-VU auth failed ({err})"),
                                ),
                            };
                        }
                        (Some(Arc::clone(pvu)), Some(auth_outcome.token))
                    } else {
                        (shared_auth, shared_tok.map(|t| (*t).clone()))
                    };

                    match item {
                        AsyncProbeItem::SingleTarget => {
                            execute_single_target_from_input(
                                &client,
                                &input_clone,
                                order_number,
                                &local_vars,
                                &probe_built_ins,
                                probe_auth_cfg.as_deref(),
                                probe_token.as_ref(),
                                &local_sensitive,
                            )
                            .await
                        }
                        AsyncProbeItem::Step {
                            phase,
                            lifecycle,
                            step_index,
                            step,
                        } => match compile_single_step_standalone(
                            &step,
                            lifecycle,
                            step_index,
                            order_number,
                            base_url_ref.as_deref(),
                            &default_headers_ref,
                        ) {
                            Ok(compiled_step) => {
                                let trace = execute_single_step_trace(
                                    &client,
                                    phase,
                                    order_number,
                                    &compiled_step,
                                    &mut local_vars,
                                    None,
                                    &probe_built_ins,
                                    probe_auth_cfg.as_deref(),
                                    probe_token.as_ref(),
                                    &mut local_sensitive,
                                )
                                .await;
                                let status = if trace.passed {
                                    PreflightEventStatus::Passed
                                } else {
                                    PreflightEventStatus::Failed
                                };
                                PreflightEventTrace { status, trace }
                            }
                            Err(err) => build_compile_error_event_trace(
                                phase,
                                step_index,
                                order_number,
                                step.id,
                                step.name,
                                step.method.to_string(),
                                sanitize_url_string_preserving_templates(&step.url),
                                err.to_string(),
                            ),
                        },
                    }
                }
            });

            let probe_results = join_all(futs).await;
            events.extend(probe_results);
        }
    }

    let mut passed_count = 0usize;
    let mut failed_count = 0usize;
    let mut skipped_count = 0usize;
    for ev in &events {
        match ev.status {
            PreflightEventStatus::Passed => passed_count += 1,
            PreflightEventStatus::Failed => failed_count += 1,
            PreflightEventStatus::Skipped | PreflightEventStatus::Blocked => skipped_count += 1,
        }
    }

    let mode = match target {
        PreflightTarget::SingleEvent { .. } => "single_event".to_string(),
        PreflightTarget::AllEventsAsync => "all_events_async".to_string(),
    };

    Ok(PreflightExecutionOutput {
        report: PreflightReport {
            mode,
            completed: failed_count == 0 && skipped_count == 0,
            passed_count,
            failed_count,
            skipped_count,
            auth_scope,
            reused_preview_token,
            total_duration_ms: run_start.elapsed().as_secs_f64() * 1000.0,
            events,
        },
        acquired_token: freshly_acquired_token,
    })
}

fn find_step_by_id_or_index<'a>(
    steps: &'a [ApiStepInput],
    selector: Option<&str>,
) -> Option<(usize, &'a ApiStepInput)> {
    let sel = selector?.trim();
    if sel.is_empty() {
        return None;
    }
    if let Some((idx, step)) = steps.iter().enumerate().find(|(_, s)| s.id.trim() == sel) {
        return Some((idx, step));
    }
    if let Ok(idx) = sel.parse::<usize>() {
        if let Some(step) = steps.get(idx) {
            return Some((idx, step));
        }
    }
    None
}

/// Resolves a CLI `--test-event <selector>` string (such as `"auth"`, `"single_target"`,
/// `"<step_id>"`, or `"<phase>:<step_id>"`) into a [`PreflightTarget`].
pub fn resolve_cli_event_target(
    input: &BenchmarkConfigInput,
    selector: &str,
) -> Result<PreflightTarget> {
    let trimmed = selector.trim();
    if trimmed.is_empty() {
        anyhow::bail!("--test-event selector cannot be empty");
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower == "auth" {
        return Ok(PreflightTarget::SingleEvent {
            phase: PreflightEventPhase::Auth,
            step_id: None,
        });
    }
    if lower == "single_target" || lower == "target" || lower == "request" {
        return Ok(PreflightTarget::SingleEvent {
            phase: PreflightEventPhase::SingleTarget,
            step_id: None,
        });
    }

    if let Some((prefix, id)) = trimmed.split_once(':') {
        let phase = match prefix.trim().to_ascii_lowercase().as_str() {
            "auth" => PreflightEventPhase::Auth,
            "run_setup" => PreflightEventPhase::RunSetup,
            "vu_setup" => PreflightEventPhase::VuSetup,
            "iteration" => PreflightEventPhase::Iteration,
            "single_target" | "target" => PreflightEventPhase::SingleTarget,
            other => anyhow::bail!("unknown pre-flight event phase '{other}'"),
        };
        return Ok(PreflightTarget::SingleEvent {
            phase,
            step_id: (!id.trim().is_empty()).then(|| id.trim().to_string()),
        });
    }

    let (run_setup, vu_setup, iter_steps) = collect_all_steps_by_phase(input);
    if run_setup.iter().any(|s| s.id.trim() == trimmed) {
        return Ok(PreflightTarget::SingleEvent {
            phase: PreflightEventPhase::RunSetup,
            step_id: Some(trimmed.to_string()),
        });
    }
    if vu_setup.iter().any(|s| s.id.trim() == trimmed) {
        return Ok(PreflightTarget::SingleEvent {
            phase: PreflightEventPhase::VuSetup,
            step_id: Some(trimmed.to_string()),
        });
    }
    if iter_steps.iter().any(|s| s.id.trim() == trimmed) {
        return Ok(PreflightTarget::SingleEvent {
            phase: PreflightEventPhase::Iteration,
            step_id: Some(trimmed.to_string()),
        });
    }

    anyhow::bail!(
        "event '{trimmed}' not found; use 'auth', 'single_target', or a configured step ID"
    )
}

/// Formats a [`PreflightReport`] as a terminal-friendly, redacted `comfy-table` summary.
pub fn render_preflight_report(report: &PreflightReport) -> String {
    let mut out = String::new();
    let mode_label = if report.mode == "all_events_async" {
        "Async Pre-Flight Probes"
    } else {
        "Single-Event Pre-Flight"
    };
    out.push_str(&format!(
        "=== {} ({}) | Passed: {} | Failed: {} | Blocked/Skipped: {} | Total: {:.2} ms ===\n",
        mode_label,
        if report.completed { "PASS" } else { "FAIL" },
        report.passed_count,
        report.failed_count,
        report.skipped_count,
        report.total_duration_ms
    ));

    let mut table = Table::new();
    table
        .load_preset(UTF8_FULL)
        .apply_modifier(UTF8_ROUND_CORNERS)
        .set_content_arrangement(ContentArrangement::Dynamic)
        .set_header(vec![
            Cell::new("#"),
            Cell::new("Phase"),
            Cell::new("Event"),
            Cell::new("Method"),
            Cell::new("Target"),
            Cell::new("Status"),
            Cell::new("Latency"),
            Cell::new("Bytes"),
            Cell::new("Result"),
        ]);

    for ev in &report.events {
        let step = &ev.trace;
        let status = step
            .status_code
            .map(|c| c.to_string())
            .unwrap_or_else(|| "--".to_string());
        let result = match ev.status {
            PreflightEventStatus::Passed => "PASS".to_string(),
            PreflightEventStatus::Failed | PreflightEventStatus::Blocked | PreflightEventStatus::Skipped => {
                format!(
                    "{} ({})",
                    ev.status.label(),
                    step.error.as_deref().unwrap_or("error")
                )
            }
        };
        table.add_row(vec![
            Cell::new(step.order_number.to_string()),
            Cell::new(step.phase.label()),
            Cell::new(&step.step_name),
            Cell::new(&step.method),
            Cell::new(&step.resolved_url),
            Cell::new(status),
            Cell::new(format!("{:.2} ms", step.latency_ms)),
            Cell::new(step.bytes_received.to_string()),
            Cell::new(result),
        ]);
    }

    out.push_str(&table.to_string());
    out.push('\n');

    for ev in &report.events {
        let step = &ev.trace;
        if !step.extracted.is_empty() {
            out.push_str(&format!(
                "\nEvent #{} [{}] Extracted Variables:\n",
                step.order_number,
                step.phase.label()
            ));
            for var in &step.extracted {
                if var.found {
                    out.push_str(&format!(
                        "  - {} ({}) = {}\n",
                        var.name, var.source, var.value
                    ));
                } else {
                    out.push_str(&format!(
                        "  - {} ({}) = MISSING ({})\n",
                        var.name,
                        var.source,
                        var.error.as_deref().unwrap_or("missing")
                    ));
                }
            }
        }
    }

    out
}
