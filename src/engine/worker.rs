//! Single worker task loop executing HTTP requests and sampling high-resolution timings.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::header::HeaderMap;
use reqwest::{Body, Client, Request, StatusCode};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use crate::auth::{AuthRuntimeCounters, AuthScope, TokenManager};
use crate::config::{BenchmarkConfig, CompiledSingleTarget};
use crate::metrics::event::{JourneyOutcome, MetricEvent, StepFailureKind};
use crate::metrics::snapshot::current_timestamp_ms;
use crate::metrics::stats::LiveCounters;
use crate::scenario::{
    BuiltInVars, CompiledScenario, CompiledStep, SharedListPool, StepFailurePolicy,
    MAX_EXTRACTION_BODY_BYTES,
};

/// Immutable pre-run context produced by `RunSetup` steps before workers spawn.
#[derive(Debug, Clone, Default)]
pub struct RunSetupContext {
    pub vars: HashMap<String, String>,
    pub list_pools: HashMap<String, SharedListPool>,
}

/// Asynchronous load-generation worker that continuously sends HTTP requests
/// using a shared [`reqwest::Client`] until cancelled.
#[derive(Debug, Clone)]
pub struct Worker {
    pub id: usize,
    pub client: Client,
    pub config: Arc<BenchmarkConfig>,
    pub sender: UnboundedSender<MetricEvent>,
    pub cancel_token: CancellationToken,
    pub counters: Option<Arc<LiveCounters>>,
    pub token_manager: Option<Arc<TokenManager>>,
    pub run_setup: Option<Arc<RunSetupContext>>,
    pub auth_counters: Option<Arc<AuthRuntimeCounters>>,
}

impl Worker {
    /// Creates a new [`Worker`] instance.
    pub fn new(
        id: usize,
        client: Client,
        config: Arc<BenchmarkConfig>,
        sender: UnboundedSender<MetricEvent>,
        cancel_token: CancellationToken,
    ) -> Self {
        Self {
            id,
            client,
            config,
            sender,
            cancel_token,
            counters: None,
            token_manager: None,
            run_setup: None,
            auth_counters: None,
        }
    }

    /// Attaches shared [`LiveCounters`] for tracking active worker concurrency.
    pub fn with_counters(mut self, counters: Arc<LiveCounters>) -> Self {
        self.counters = Some(counters);
        self
    }

    /// Attaches a shared [`TokenManager`] for dynamic token acquisition and `401` refresh.
    pub fn with_token_manager(mut self, token_manager: Arc<TokenManager>) -> Self {
        self.auth_counters = Some(Arc::clone(token_manager.counters()));
        self.token_manager = Some(token_manager);
        self
    }

    /// Attaches pre-run [`RunSetupContext`] variables and list pools.
    pub fn with_run_setup(mut self, run_setup: Arc<RunSetupContext>) -> Self {
        self.run_setup = Some(run_setup);
        self
    }

    /// Attaches shared [`AuthRuntimeCounters`] for tracking setup step executions.
    pub fn with_auth_counters(mut self, auth_counters: Arc<AuthRuntimeCounters>) -> Self {
        self.auth_counters = Some(auth_counters);
        self
    }

    /// Returns the worker's numeric identifier.
    pub fn id(&self) -> usize {
        self.id
    }

    /// Constructs a fresh [`reqwest::Request`] from the shared [`BenchmarkConfig`].
    pub fn build_request(&self) -> Request {
        let mut request = Request::new(self.config.method.clone(), self.config.url.clone());

        if !self.config.headers.is_empty() {
            *request.headers_mut() = self.config.headers.clone();
        }

        if let Some(body) = &self.config.body {
            *request.body_mut() = Some(Body::from(body.clone()));
        }

        request
    }

    /// Executes a single HTTP request attempt, draining the full response body
    /// before computing end-to-end latency.
    pub async fn execute_once(&self) -> MetricEvent {
        let request = self.build_request();
        let start = Instant::now();

        match self.client.execute(request).await {
            Ok(mut response) => {
                let status = response.status();
                let mut total_len = 0usize;
                loop {
                    match response.chunk().await {
                        Ok(Some(chunk)) => {
                            total_len += chunk.len();
                            drop(chunk);
                        }
                        Ok(None) => {
                            let latency = start.elapsed();
                            drop(response);
                            return MetricEvent::response(latency, status, total_len);
                        }
                        Err(err) => {
                            let latency = start.elapsed();
                            drop(response);
                            return MetricEvent::error(latency, classify_reqwest_error(&err));
                        }
                    }
                }
            }
            Err(err) => {
                let latency = start.elapsed();
                MetricEvent::error(latency, classify_reqwest_error(&err))
            }
        }
    }

    /// Runs the continuous load generation loop until `cancel_token` is cancelled
    /// or the metrics receiver channel closes.
    pub async fn run(self) {
        let _active_guard = self.counters.as_ref().map(|c| c.track_worker());

        // Zero-allocation fast path when no scenario, auth, setup steps, or templates are active.
        if self.config.scenario.is_none() && !self.config.uses_dynamic_single_target() {
            loop {
                if self.cancel_token.is_cancelled() {
                    break;
                }

                tokio::select! {
                    biased;
                    _ = self.cancel_token.cancelled() => {
                        break;
                    }
                    event = self.execute_once() => {
                        if self.sender.send(event).is_err() {
                            break;
                        }
                    }
                }

                tokio::task::yield_now().await;
                tokio::task::yield_now().await;
            }
            return;
        }

        // Prepare per-VU base variables (initial_variables + RunSetup vars/pools).
        let mut vu_base_vars: HashMap<String, String> = HashMap::new();
        for (name, val, _) in self.config.initial_variables() {
            vu_base_vars.insert(name.clone(), val.clone());
        }
        if let Some(ref run_setup) = self.run_setup {
            for (k, v) in &run_setup.vars {
                vu_base_vars.insert(k.clone(), v.clone());
            }
            refresh_pools(&run_setup.list_pools, &mut vu_base_vars, self.id, 0);
        }

        let built_ins_setup = BuiltInVars {
            vu_id: self.id,
            iteration: 0,
            timestamp_ms: current_timestamp_ms(),
        };

        // Pre-acquire PerVu token if configured.
        if let Some(ref mgr) = self.token_manager {
            if mgr.config().scope == AuthScope::PerVu {
                if self.cancel_token.is_cancelled() {
                    return;
                }
                let _ = tokio::select! {
                    biased;
                    _ = self.cancel_token.cancelled() => {
                        return;
                    }
                    res = mgr.get_token(self.id, &vu_base_vars, &built_ins_setup) => res,
                };
            }
        }

        // Execute VuSetup steps once per VU (persisting extracted IDs into vu_base_vars).
        let mut vu_list_pools: HashMap<String, SharedListPool> = HashMap::new();
        let vu_setup_steps = self.config.vu_setup_steps();
        if !vu_setup_steps.is_empty() {
            if !self
                .execute_vu_setup_steps(
                    vu_setup_steps,
                    &mut vu_base_vars,
                    &mut vu_list_pools,
                    &built_ins_setup,
                )
                .await
            {
                return;
            }
        }

        if let Some(scenario) = self.config.scenario.clone() {
            self.run_scenario(scenario, vu_base_vars, vu_list_pools)
                .await;
            return;
        }

        if let Some(single_target) = self.config.single_target.clone() {
            self.run_dynamic_single(single_target, vu_base_vars, vu_list_pools)
                .await;
        }
    }

    async fn execute_vu_setup_steps(
        &self,
        steps: &[CompiledStep],
        vu_base_vars: &mut HashMap<String, String>,
        vu_list_pools: &mut HashMap<String, SharedListPool>,
        built_ins: &BuiltInVars,
    ) -> bool {
        for step in steps {
            if self.cancel_token.is_cancelled() {
                return false;
            }
            if let Some(ref run_setup) = self.run_setup {
                refresh_pools(&run_setup.list_pools, vu_base_vars, self.id, 0);
            }
            refresh_pools(vu_list_pools, vu_base_vars, self.id, 0);

            let token_opt = if step.use_auth {
                if let Some(ref mgr) = self.token_manager {
                    tokio::select! {
                        biased;
                        _ = self.cancel_token.cancelled() => return false,
                        res = mgr.get_token(self.id, vu_base_vars, built_ins) => match res {
                            Ok(tok) => Some(tok),
                            Err(_) if step.on_failure == StepFailurePolicy::AbortIteration => {
                                return false;
                            }
                            Err(_) => None,
                        }
                    }
                } else {
                    None
                }
            } else {
                None
            };

            let auth_cfg = self.token_manager.as_ref().map(|m| m.config().as_ref());
            let Ok((request, _, _)) =
                step.build_request_with_auth(vu_base_vars, built_ins, auth_cfg, token_opt.as_deref())
            else {
                if step.on_failure == StepFailurePolicy::AbortIteration {
                    return false;
                }
                continue;
            };

            if let Some(ref ac) = self.auth_counters {
                ac.record_setup_step();
            }

            let resp_res = tokio::select! {
                biased;
                _ = self.cancel_token.cancelled() => return false,
                res = self.client.execute(request) => res,
            };

            let mut response = match resp_res {
                Ok(r) => r,
                Err(_) => {
                    if step.on_failure == StepFailurePolicy::AbortIteration {
                        return false;
                    }
                    continue;
                }
            };

            if response.status() == StatusCode::UNAUTHORIZED && step.use_auth {
                if let (Some(ref mgr), Some(ref seen_tok)) = (&self.token_manager, &token_opt) {
                    if mgr.config().refresh_on_401 {
                        if let Ok(Some(new_tok)) = mgr
                            .refresh_after_unauthorized(
                                self.id,
                                seen_tok.generation,
                                vu_base_vars,
                                built_ins,
                            )
                            .await
                        {
                            if let Ok((retry_req, _, _)) = step.build_request_with_auth(
                                vu_base_vars,
                                built_ins,
                                auth_cfg,
                                Some(new_tok.as_ref()),
                            ) {
                                drop(response);
                                if let Some(ref ac) = self.auth_counters {
                                    ac.record_setup_step();
                                }
                                match self.client.execute(retry_req).await {
                                    Ok(r2) => response = r2,
                                    Err(_) => {
                                        if step.on_failure == StepFailurePolicy::AbortIteration {
                                            return false;
                                        }
                                        continue;
                                    }
                                }
                            }
                        }
                    }
                }
            }

            let status = response.status();
            let resp_headers = response.headers().clone();
            let body_bytes = if step.needs_body_buffer() {
                match read_bounded_worker_body(&mut response, MAX_EXTRACTION_BODY_BYTES).await {
                    Ok(Some(bytes)) => Some(bytes),
                    _ => {
                        if step.on_failure == StepFailurePolicy::AbortIteration {
                            return false;
                        }
                        continue;
                    }
                }
            } else {
                let _ = drain_response_body(&mut response).await;
                None
            };

            let eval = step.evaluate_response_with_context(
                status,
                &resp_headers,
                body_bytes.as_deref(),
                vu_base_vars,
                Some(vu_list_pools),
                self.id,
                0,
                false,
            );
            if !eval.passed && step.on_failure == StepFailurePolicy::AbortIteration {
                return false;
            }
        }
        true
    }

    async fn run_dynamic_single(
        self,
        single_target: Arc<CompiledSingleTarget>,
        vu_base_vars: HashMap<String, String>,
        vu_list_pools: HashMap<String, SharedListPool>,
    ) {
        let mut iter_vars = HashMap::with_capacity(vu_base_vars.len() + 4);
        let mut iteration = 0u64;

        loop {
            if self.cancel_token.is_cancelled() {
                break;
            }

            iteration += 1;
            iter_vars.clone_from(&vu_base_vars);
            if let Some(ref run_setup) = self.run_setup {
                refresh_pools(&run_setup.list_pools, &mut iter_vars, self.id, iteration);
            }
            refresh_pools(&vu_list_pools, &mut iter_vars, self.id, iteration);

            let built_ins = BuiltInVars {
                vu_id: self.id,
                iteration,
                timestamp_ms: current_timestamp_ms(),
            };

            let event = tokio::select! {
                biased;
                _ = self.cancel_token.cancelled() => {
                    break;
                }
                ev = self.execute_dynamic_single_once(&single_target, &iter_vars, &built_ins) => ev,
            };

            if self.sender.send(event).is_err() {
                break;
            }

            tokio::task::yield_now().await;
            tokio::task::yield_now().await;
        }
    }

    async fn execute_dynamic_single_once(
        &self,
        target: &CompiledSingleTarget,
        vars: &HashMap<String, String>,
        built_ins: &BuiltInVars,
    ) -> MetricEvent {
        let start = Instant::now();
        let auth_cfg = self.token_manager.as_ref().map(|m| m.config().as_ref());

        let token_opt = if let Some(ref mgr) = self.token_manager {
            match mgr.get_token(self.id, vars, built_ins).await {
                Ok(tok) => Some(tok),
                Err(err) => {
                    return MetricEvent::error(start.elapsed(), err);
                }
            }
        } else {
            None
        };

        let request = match target.build_request(vars, built_ins, auth_cfg, token_opt.as_deref()) {
            Ok(req) => req,
            Err(err) => {
                return MetricEvent::error(start.elapsed(), err);
            }
        };

        match self.client.execute(request).await {
            Ok(mut response) => {
                let status = response.status();
                if status == StatusCode::UNAUTHORIZED {
                    if let (Some(ref mgr), Some(ref seen_tok)) = (&self.token_manager, &token_opt) {
                        if mgr.config().refresh_on_401 {
                            let first_len = drain_response_body(&mut response).await;
                            drop(response);
                            if let Ok(Some(new_tok)) = mgr
                                .refresh_after_unauthorized(
                                    self.id,
                                    seen_tok.generation,
                                    vars,
                                    built_ins,
                                )
                                .await
                            {
                                if let Ok(retry_req) = target.build_request(
                                    vars,
                                    built_ins,
                                    auth_cfg,
                                    Some(new_tok.as_ref()),
                                ) {
                                    return match self.client.execute(retry_req).await {
                                        Ok(mut retry_resp) => {
                                            let retry_status = retry_resp.status();
                                            match drain_response_body_checked(&mut retry_resp).await {
                                                Ok(len) => MetricEvent::response(
                                                    start.elapsed(),
                                                    retry_status,
                                                    len,
                                                ),
                                                Err(err) => MetricEvent::error(
                                                    start.elapsed(),
                                                    classify_reqwest_error(&err),
                                                ),
                                            }
                                        }
                                        Err(err) => MetricEvent::error(
                                            start.elapsed(),
                                            classify_reqwest_error(&err),
                                        ),
                                    };
                                }
                            }
                            return MetricEvent::response(start.elapsed(), status, first_len);
                        }
                    }
                }

                match drain_response_body_checked(&mut response).await {
                    Ok(total_len) => MetricEvent::response(start.elapsed(), status, total_len),
                    Err(err) => MetricEvent::error(start.elapsed(), classify_reqwest_error(&err)),
                }
            }
            Err(err) => MetricEvent::error(start.elapsed(), classify_reqwest_error(&err)),
        }
    }

    async fn run_scenario(
        self,
        scenario: Arc<CompiledScenario>,
        vu_base_vars: HashMap<String, String>,
        vu_list_pools: HashMap<String, SharedListPool>,
    ) {
        let mut vars = HashMap::with_capacity(vu_base_vars.len() + 8);
        let mut iteration = 0u64;

        loop {
            if self.cancel_token.is_cancelled() {
                break;
            }

            iteration += 1;
            vars.clone_from(&vu_base_vars);
            if let Some(ref run_setup) = self.run_setup {
                refresh_pools(&run_setup.list_pools, &mut vars, self.id, iteration);
            }
            refresh_pools(&vu_list_pools, &mut vars, self.id, iteration);

            let built_ins = BuiltInVars {
                vu_id: self.id,
                iteration,
                timestamp_ms: current_timestamp_ms(),
            };
            let iter_start = Instant::now();
            let step_count = scenario.steps.len();

            for (idx, step) in scenario.steps.iter().enumerate() {
                if self.cancel_token.is_cancelled() {
                    return;
                }

                let mut event = tokio::select! {
                    biased;
                    _ = self.cancel_token.cancelled() => {
                        return;
                    }
                    ev = self.execute_scenario_step_with_auth(step, &mut vars, &built_ins) => ev
                };

                let step_failed = event.error.is_some() || event.failure_kind.is_some();
                let is_last = idx + 1 == step_count;
                let should_abort = step_failed && step.on_failure == StepFailurePolicy::AbortIteration;

                if should_abort {
                    event = event.with_journey_outcome(JourneyOutcome::Aborted {
                        failed_step_index: step.step_index as u16,
                        duration: iter_start.elapsed(),
                    });
                } else if is_last {
                    event = event.with_journey_outcome(JourneyOutcome::Completed {
                        duration: iter_start.elapsed(),
                    });
                }

                if self.sender.send(event).is_err() {
                    return;
                }

                if should_abort {
                    break;
                }

                if !step.think_time.is_zero() {
                    tokio::select! {
                        biased;
                        _ = self.cancel_token.cancelled() => {
                            return;
                        }
                        _ = tokio::time::sleep(step.think_time) => {}
                    }
                }
            }

            tokio::task::yield_now().await;
        }
    }

    async fn execute_scenario_step_with_auth(
        &self,
        step: &CompiledStep,
        vars: &mut HashMap<String, String>,
        built_ins: &BuiltInVars,
    ) -> MetricEvent {
        let step_idx = step.step_index as u16;
        let auth_cfg = self.token_manager.as_ref().map(|m| m.config().as_ref());

        let token_opt = if step.use_auth {
            if let Some(ref mgr) = self.token_manager {
                match mgr.get_token(self.id, vars, built_ins).await {
                    Ok(tok) => Some(tok),
                    Err(err) => {
                        return MetricEvent::error(Duration::ZERO, err).with_step_index(step_idx);
                    }
                }
            } else {
                None
            }
        } else {
            None
        };

        let request = match step.build_request_with_auth(vars, built_ins, auth_cfg, token_opt.as_deref()) {
            Ok((req, _, _)) => req,
            Err(err) => {
                return MetricEvent::error(Duration::ZERO, err).with_step_index(step_idx);
            }
        };

        let start = Instant::now();
        let (first_status, first_headers, first_body, first_len) =
            match self.send_and_read_step(step, request, start).await {
                Ok(ok) => ok,
                Err(ev) => return ev,
            };

        if first_status == StatusCode::UNAUTHORIZED && step.use_auth {
            if let (Some(ref mgr), Some(ref seen_tok)) = (&self.token_manager, &token_opt) {
                if mgr.config().refresh_on_401 {
                    if let Ok(Some(new_tok)) = mgr
                        .refresh_after_unauthorized(
                            self.id,
                            seen_tok.generation,
                            vars,
                            built_ins,
                        )
                        .await
                    {
                        if let Ok((retry_req, _, _)) = step.build_request_with_auth(
                            vars,
                            built_ins,
                            auth_cfg,
                            Some(new_tok.as_ref()),
                        ) {
                            let (retry_status, retry_headers, retry_body, retry_len) =
                                match self.send_and_read_step(step, retry_req, start).await {
                                    Ok(ok) => ok,
                                    Err(ev) => return ev,
                                };
                            return finalize_step_event(
                                step,
                                retry_status,
                                &retry_headers,
                                retry_body.as_deref(),
                                retry_len,
                                start.elapsed(),
                                vars,
                                self.id,
                                built_ins.iteration,
                            );
                        }
                    }
                }
            }
        }

        finalize_step_event(
            step,
            first_status,
            &first_headers,
            first_body.as_deref(),
            first_len,
            start.elapsed(),
            vars,
            self.id,
            built_ins.iteration,
        )
    }

    async fn send_and_read_step(
        &self,
        step: &CompiledStep,
        request: Request,
        start: Instant,
    ) -> Result<(StatusCode, HeaderMap, Option<Vec<u8>>, usize), MetricEvent> {
        let step_idx = step.step_index as u16;
        let mut response = self.client.execute(request).await.map_err(|err| {
            MetricEvent::error(start.elapsed(), classify_reqwest_error(&err))
                .with_step_index(step_idx)
        })?;

        let status = response.status();
        let resp_headers = if step.extractors.is_empty() {
            HeaderMap::new()
        } else {
            response.headers().clone()
        };

        if step.needs_body_buffer() {
            let mut buf = Vec::new();
            let mut total_len = 0usize;
            let mut exceeded = false;
            loop {
                match response.chunk().await {
                    Ok(Some(chunk)) => {
                        total_len += chunk.len();
                        if !exceeded {
                            if buf.len().saturating_add(chunk.len()) > MAX_EXTRACTION_BODY_BYTES {
                                exceeded = true;
                                buf.clear();
                                buf.shrink_to_fit();
                            } else {
                                buf.extend_from_slice(&chunk);
                            }
                        }
                        drop(chunk);
                    }
                    Ok(None) => break,
                    Err(err) => {
                        let latency = start.elapsed();
                        drop(response);
                        return Err(
                            MetricEvent::error(latency, classify_reqwest_error(&err))
                                .with_step_index(step_idx),
                        );
                    }
                }
            }
            let latency = start.elapsed();
            drop(response);

            if exceeded {
                return Err(MetricEvent::response(latency, status, total_len)
                    .with_step_index(step_idx)
                    .with_failure_kind(
                        StepFailureKind::ExtractionFailed,
                        "BodyExceedsExtractionLimit",
                    ));
            }
            Ok((status, resp_headers, Some(buf), total_len))
        } else {
            let total_len = drain_response_body_checked(&mut response).await.map_err(|err| {
                MetricEvent::error(start.elapsed(), classify_reqwest_error(&err))
                    .with_step_index(step_idx)
            })?;
            Ok((status, resp_headers, None, total_len))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn finalize_step_event(
    step: &CompiledStep,
    status: StatusCode,
    resp_headers: &HeaderMap,
    body_bytes: Option<&[u8]>,
    total_len: usize,
    latency: Duration,
    vars: &mut HashMap<String, String>,
    vu_id: usize,
    iteration: u64,
) -> MetricEvent {
    let step_idx = step.step_index as u16;
    let eval = step.evaluate_response_with_context(
        status,
        resp_headers,
        body_bytes,
        vars,
        None,
        vu_id,
        iteration,
        false,
    );
    let mut ev = MetricEvent::response(latency, status, total_len).with_step_index(step_idx);
    if let (Some(kind), Some(reason)) = (eval.failure_kind, eval.error_message) {
        ev = ev.with_failure_kind(kind, reason);
    }
    ev
}

fn refresh_pools(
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

async fn drain_response_body(response: &mut reqwest::Response) -> usize {
    drain_response_body_checked(response).await.unwrap_or(0)
}

async fn drain_response_body_checked(
    response: &mut reqwest::Response,
) -> Result<usize, reqwest::Error> {
    let mut total_len = 0usize;
    while let Some(chunk) = response.chunk().await? {
        total_len += chunk.len();
    }
    Ok(total_len)
}

pub(crate) async fn read_bounded_worker_body(
    response: &mut reqwest::Response,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, reqwest::Error> {
    let mut buf = Vec::new();
    let mut exceeded = false;
    while let Some(chunk) = response.chunk().await? {
        if !exceeded {
            if buf.len().saturating_add(chunk.len()) > max_bytes {
                exceeded = true;
                buf.clear();
                buf.shrink_to_fit();
            } else {
                buf.extend_from_slice(&chunk);
            }
        }
    }
    if exceeded {
        Ok(None)
    } else {
        Ok(Some(buf))
    }
}

/// Classifies a [`reqwest::Error`] into a concise, deterministic category label.
pub fn classify_reqwest_error(err: &reqwest::Error) -> &'static str {
    if err.is_timeout() {
        "Timeout"
    } else if err.is_connect() {
        "ConnectError"
    } else if err.is_body() || err.is_decode() {
        "BodyReadError"
    } else if err.is_redirect() {
        "RedirectError"
    } else if err.is_request() {
        "RequestError"
    } else if err.is_builder() {
        "BuilderError"
    } else {
        "NetworkError"
    }
}
