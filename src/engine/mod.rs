//! Async worker pool, ramp-up orchestration, and signal handling.

pub mod signals;
pub mod spawner;
pub mod worker;

pub use worker::{RunSetupContext, Worker};

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use reqwest::{Client, StatusCode};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::auth::{AuthRuntimeCounters, AuthScope, TokenManager};
use crate::client::HttpClientFactory;
use crate::config::BenchmarkConfig;
use crate::engine::worker::read_bounded_worker_body;
use crate::metrics::event::MetricEvent;
use crate::metrics::snapshot::current_timestamp_ms;
use crate::metrics::stats::{BenchmarkStats, LiveCounters};
use crate::metrics::{spawn_collector_with_options, TelemetryHub};
use crate::scenario::{BuiltInVars, SharedListPool, StepFailurePolicy, MAX_EXTRACTION_BODY_BYTES};

/// Maximum grace period to wait for in-flight workers to finish after cancellation.
pub const SHUTDOWN_GRACE_PERIOD: Duration = Duration::from_secs(3);

/// Coordinates the complete benchmark lifecycle: channel setup, metrics collection,
/// worker pool spawning (with optional ramp-up), duration/signal monitoring, and graceful teardown.
pub struct TestController {
    config: Arc<BenchmarkConfig>,
    client: Client,
    cancel_token: CancellationToken,
    counters: Arc<LiveCounters>,
    telemetry_hub: Option<Arc<TelemetryHub>>,
    install_signal_handler: bool,
}

impl TestController {
    /// Creates a new [`TestController`] from a shared [`BenchmarkConfig`] and [`reqwest::Client`].
    pub fn new(config: Arc<BenchmarkConfig>, client: Client) -> Self {
        Self {
            config,
            client,
            cancel_token: CancellationToken::new(),
            counters: Arc::new(LiveCounters::new()),
            telemetry_hub: None,
            install_signal_handler: true,
        }
    }

    /// Builds a [`reqwest::Client`] via [`HttpClientFactory`] and constructs a [`TestController`].
    pub fn from_config(config: BenchmarkConfig) -> Result<Self> {
        let client = HttpClientFactory::build(&config)?;
        Ok(Self::new(Arc::new(config), client))
    }

    /// Overrides the [`CancellationToken`] used to coordinate benchmark shutdown.
    pub fn with_cancel_token(mut self, cancel_token: CancellationToken) -> Self {
        self.cancel_token = cancel_token;
        self
    }

    /// Overrides the shared [`LiveCounters`] instance used for real-time telemetry.
    pub fn with_counters(mut self, counters: Arc<LiveCounters>) -> Self {
        self.counters = counters;
        self
    }

    /// Attaches a [`TelemetryHub`] to publish real-time windowed telemetry snapshots.
    pub fn with_telemetry_hub(mut self, hub: Arc<TelemetryHub>) -> Self {
        self.telemetry_hub = Some(hub);
        self
    }

    /// Configures whether [`TestController::run`] attaches a process-wide `Ctrl+C` (`SIGINT`)
    /// listener. Disable this for background UI-driven runs so the host manages shutdown cleanly.
    pub fn with_signal_handler(mut self, enabled: bool) -> Self {
        self.install_signal_handler = enabled;
        self
    }

    /// Returns a clone of the attached [`TelemetryHub`], if configured.
    pub fn telemetry_hub(&self) -> Option<Arc<TelemetryHub>> {
        self.telemetry_hub.clone()
    }

    /// Returns a clone of the shared [`LiveCounters`] updated in real-time during the run.
    pub fn counters(&self) -> Arc<LiveCounters> {
        Arc::clone(&self.counters)
    }

    /// Returns a clone of the controller's [`CancellationToken`].
    pub fn cancel_token(&self) -> CancellationToken {
        self.cancel_token.clone()
    }

    /// Returns a reference to the shared [`BenchmarkConfig`].
    pub fn config(&self) -> &Arc<BenchmarkConfig> {
        &self.config
    }

    /// Returns a reference to the underlying [`reqwest::Client`].
    pub fn client(&self) -> &Client {
        &self.client
    }

    /// Executes the full load test lifecycle and returns the aggregated [`BenchmarkStats`].
    pub async fn run(&self) -> Result<BenchmarkStats> {
        let (stats, _) = self.run_with_spawn_timestamps().await?;
        Ok(stats)
    }

    /// Executes the full load test lifecycle and returns both the aggregated [`BenchmarkStats`]
    /// and the exact [`Instant`] at which each worker task was spawned.
    pub async fn run_with_spawn_timestamps(&self) -> Result<(BenchmarkStats, Vec<Instant>)> {
        let cancel_token = self.cancel_token.clone();

        // 0. Initialize auth TokenManager and execute RunShared auth + RunSetup before start_time.
        let auth_counters = Arc::new(AuthRuntimeCounters::new());
        let token_manager = match self.config.auth {
            Some(ref auth_cfg) => Some(Arc::new(TokenManager::with_counters(
                Arc::clone(auth_cfg),
                Arc::clone(&auth_counters),
            )?)),
            None => None,
        };

        let mut run_vars: HashMap<String, String> = HashMap::new();
        for (name, val, _) in self.config.initial_variables() {
            run_vars.insert(name.clone(), val.clone());
        }
        let pre_run_builtins = BuiltInVars {
            vu_id: 0,
            iteration: 0,
            timestamp_ms: current_timestamp_ms(),
        };

        if let Some(ref mgr) = token_manager {
            if mgr.config().scope == AuthScope::RunShared {
                mgr.get_token(0, &run_vars, &pre_run_builtins)
                    .await
                    .map_err(|err| anyhow::anyhow!("pre-run auth acquisition failed: {err}"))?;
            }
        }

        let mut run_list_pools: HashMap<String, SharedListPool> = HashMap::new();
        for step in self.config.run_setup_steps() {
            if cancel_token.is_cancelled() {
                anyhow::bail!("benchmark cancelled during RunSetup");
            }
            for (name, pool) in &run_list_pools {
                if let Some(selected) = pool.select(0, 0) {
                    run_vars.insert(name.clone(), selected);
                }
            }

            let token_opt = if step.use_auth {
                if let Some(ref mgr) = token_manager {
                    match mgr.get_token(0, &run_vars, &pre_run_builtins).await {
                        Ok(tok) => Some(tok),
                        Err(err) if step.on_failure == StepFailurePolicy::AbortIteration => {
                            anyhow::bail!("RunSetup step '{}' auth failed: {err}", step.name);
                        }
                        Err(_) => None,
                    }
                } else {
                    None
                }
            } else {
                None
            };

            let auth_cfg = token_manager.as_ref().map(|m| m.config().as_ref());
            let (request, _, _) = step
                .build_request_with_auth(&run_vars, &pre_run_builtins, auth_cfg, token_opt.as_deref())
                .map_err(|err| anyhow::anyhow!("RunSetup step '{}' request build failed: {err}", step.name))?;

            auth_counters.record_setup_step();
            let mut response = match self.client.execute(request).await {
                Ok(resp) => resp,
                Err(err) => {
                    if step.on_failure == StepFailurePolicy::AbortIteration {
                        anyhow::bail!("RunSetup step '{}' failed: {err}", step.name);
                    }
                    continue;
                }
            };

            if response.status() == StatusCode::UNAUTHORIZED && step.use_auth {
                if let (Some(ref mgr), Some(ref seen_tok)) = (&token_manager, &token_opt) {
                    if mgr.config().refresh_on_401 {
                        if let Ok(Some(new_tok)) = mgr
                            .refresh_after_unauthorized(
                                0,
                                seen_tok.generation,
                                &run_vars,
                                &pre_run_builtins,
                            )
                            .await
                        {
                            drop(response);
                            let (retry_req, _, _) = step
                                .build_request_with_auth(
                                    &run_vars,
                                    &pre_run_builtins,
                                    auth_cfg,
                                    Some(new_tok.as_ref()),
                                )
                                .map_err(|err| {
                                    anyhow::anyhow!(
                                        "RunSetup step '{}' retry build failed: {err}",
                                        step.name
                                    )
                                })?;
                            auth_counters.record_setup_step();
                            response = match self.client.execute(retry_req).await {
                                Ok(r2) => r2,
                                Err(err) => {
                                    if step.on_failure == StepFailurePolicy::AbortIteration {
                                        anyhow::bail!(
                                            "RunSetup step '{}' retry failed: {err}",
                                            step.name
                                        );
                                    }
                                    continue;
                                }
                            };
                        }
                    }
                }
            }

            let status = response.status();
            let resp_headers = response.headers().clone();
            let body_bytes = if step.needs_body_buffer() {
                match read_bounded_worker_body(&mut response, MAX_EXTRACTION_BODY_BYTES).await {
                    Ok(Some(bytes)) => Some(bytes),
                    Ok(None) => {
                        if step.on_failure == StepFailurePolicy::AbortIteration {
                            anyhow::bail!(
                                "RunSetup step '{}' response exceeded extraction body limit",
                                step.name
                            );
                        }
                        continue;
                    }
                    Err(err) => {
                        if step.on_failure == StepFailurePolicy::AbortIteration {
                            anyhow::bail!(
                                "RunSetup step '{}' body read failed: {err}",
                                step.name
                            );
                        }
                        continue;
                    }
                }
            } else {
                while let Ok(Some(_)) = response.chunk().await {}
                None
            };

            let eval = step.evaluate_response_with_context(
                status,
                &resp_headers,
                body_bytes.as_deref(),
                &mut run_vars,
                Some(&mut run_list_pools),
                0,
                0,
                false,
            );
            if !eval.passed && step.on_failure == StepFailurePolicy::AbortIteration {
                anyhow::bail!(
                    "RunSetup step '{}' failed: {}",
                    step.name,
                    eval.error_message.unwrap_or_else(|| "step failed".to_string())
                );
            }
        }

        let run_setup_ctx = Arc::new(RunSetupContext {
            vars: run_vars,
            list_pools: run_list_pools,
        });

        let (tx, rx) = mpsc::unbounded_channel::<MetricEvent>();
        let start_time = Instant::now();

        // 1. Spawn the metrics collector task.
        let scenario_steps = self.config.scenario.as_ref().map(|s| s.step_metas());
        let collector_handle = spawn_collector_with_options(
            rx,
            Arc::clone(&self.counters),
            start_time,
            self.telemetry_hub.clone(),
            scenario_steps,
        );

        // 2. Spawn the worker pool (immediately if ramp_up == 0, or concurrently across ramp_up).
        let (mut immediate_handles, mut immediate_timestamps, spawner_handle) =
            if self.config.ramp_up.is_zero() {
                let (handles, timestamps) = spawner::spawn_workers_with_context(
                    Arc::clone(&self.config),
                    self.client.clone(),
                    tx,
                    cancel_token.clone(),
                    Some(Arc::clone(&self.counters)),
                    token_manager.clone(),
                    Some(Arc::clone(&run_setup_ctx)),
                    Some(Arc::clone(&auth_counters)),
                )
                .await;
                (handles, timestamps, None)
            } else {
                let spawner_config = Arc::clone(&self.config);
                let spawner_client = self.client.clone();
                let spawner_token = cancel_token.clone();
                let spawner_counters = Arc::clone(&self.counters);
                let spawner_mgr = token_manager.clone();
                let spawner_setup = Some(Arc::clone(&run_setup_ctx));
                let spawner_auth_counters = Some(Arc::clone(&auth_counters));
                let handle = tokio::spawn(async move {
                    spawner::spawn_workers_with_context(
                        spawner_config,
                        spawner_client,
                        tx,
                        spawner_token,
                        Some(spawner_counters),
                        spawner_mgr,
                        spawner_setup,
                        spawner_auth_counters,
                    )
                    .await
                });
                (Vec::new(), Vec::new(), Some(handle))
            };

        // 3. Race benchmark duration against optional Ctrl+C listener and external cancellation.
        let install_signal_handler = self.install_signal_handler;
        tokio::select! {
            _ = tokio::time::sleep(self.config.duration) => {}
            _ = async {
                if install_signal_handler {
                    signals::wait_for_shutdown_signal(cancel_token.clone()).await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
            _ = cancel_token.cancelled() => {}
        }

        // 4. Signal all workers (and any in-progress ramp-up spawner) to stop.
        if let Some(ref hub) = self.telemetry_hub {
            hub.mark_draining();
        }
        cancel_token.cancel();

        let (mut worker_handles, spawn_timestamps) = match spawner_handle {
            Some(handle) => handle
                .await
                .context("worker spawner task panicked during shutdown")?,
            None => {
                let handles = std::mem::take(&mut immediate_handles);
                let timestamps = std::mem::take(&mut immediate_timestamps);
                (handles, timestamps)
            }
        };

        // 5. Await all worker tasks with a 3-second grace timeout.
        let join_workers = async {
            for handle in &mut worker_handles {
                let _ = handle.await;
            }
        };

        if tokio::time::timeout(SHUTDOWN_GRACE_PERIOD, join_workers)
            .await
            .is_err()
        {
            for handle in &worker_handles {
                handle.abort();
            }
            for handle in worker_handles {
                let _ = handle.await;
            }
        }

        // 6. All worker senders and the spawner sender have now been dropped; await collector EOF.
        let mut stats = collector_handle
            .await
            .context("metrics collector task panicked")?;
        let (acq, ref_, fail, setup_exec) = auth_counters.snapshot();
        stats.auth_acquisitions = acq;
        stats.auth_refreshes = ref_;
        stats.auth_failures = fail;
        stats.setup_steps_executed = setup_exec;

        Ok((stats, spawn_timestamps))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderMap;
    use reqwest::{Method, Url};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn test_config(url: &str, concurrency: usize, duration: Duration, ramp_up: Duration) -> BenchmarkConfig {
        BenchmarkConfig {
            url: Url::parse(url).expect("valid url"),
            concurrency,
            duration,
            method: Method::GET,
            headers: HeaderMap::new(),
            body: None,
            timeout: Duration::from_secs(2),
            ramp_up,
            output_json: None,
            output_csv: None,
            output_pdf: None,
            scenario: None,
            auth: None,
            single_target: None,
            setup: None,
        }
    }

    #[tokio::test]
    async fn test_controller_runs_and_collects_stats() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/ping"))
            .respond_with(ResponseTemplate::new(200).set_body_string("pong"))
            .mount(&server)
            .await;

        let url = format!("{}/ping", server.uri());
        let config = test_config(&url, 4, Duration::from_millis(200), Duration::ZERO);
        let controller = TestController::from_config(config).expect("valid controller");
        let counters = controller.counters();

        let stats = controller.run().await.expect("benchmark run should succeed");

        assert!(stats.total_requests > 0, "expected requests to be recorded");
        assert_eq!(stats.total_requests, stats.successful_requests);
        assert_eq!(counters.total_requests(), stats.total_requests);
    }

    #[tokio::test]
    async fn test_controller_early_cancellation_during_ramp_up() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/ramp"))
            .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
            .mount(&server)
            .await;

        let url = format!("{}/ramp", server.uri());
        let config = test_config(
            &url,
            10,
            Duration::from_secs(5),
            Duration::from_secs(2),
        );
        let cancel_token = CancellationToken::new();
        let controller = TestController::from_config(config)
            .expect("valid controller")
            .with_cancel_token(cancel_token.clone());

        let cancel_trigger = cancel_token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            cancel_trigger.cancel();
        });

        let start = Instant::now();
        let (stats, timestamps) = controller
            .run_with_spawn_timestamps()
            .await
            .expect("cancelled run should still return partial stats");
        let elapsed = start.elapsed();

        assert!(
            elapsed < Duration::from_secs(1),
            "controller should stop promptly on cancellation, took {elapsed:?}"
        );
        assert!(
            !timestamps.is_empty() && timestamps.len() < 10,
            "expected partial worker spawn count when cancelled mid-ramp-up, got {}",
            timestamps.len()
        );
        assert!(stats.total_requests > 0);
    }
}
