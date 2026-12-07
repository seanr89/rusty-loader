//! Multi-run benchmark lifecycle manager for interactive desktop and web UI sessions.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub use crate::config::redact_config_input;
use crate::config::{validate_input, BenchmarkConfig, BenchmarkConfigInput, ValidationReport};
use crate::engine::{TestController, SHUTDOWN_GRACE_PERIOD};
use crate::gui::api::{
    build_partial_stats_from_parts, meta_from_config, GuiMode, MetaResponse,
};
use crate::metrics::snapshot::{
    current_timestamp_ms, TelemetryHub, TelemetryPhase, TelemetrySnapshot,
};
use crate::metrics::stats::{BenchmarkStats, LiveCounters};
use crate::presets::{backup_corrupt_file, default_config_dir, write_json_atomic};
use crate::reporter::{
    export_csv_report, export_json_report, export_pdf_report, ExportReport, JsonReport,
};
use crate::scenario::RequestMode;

/// Maximum number of completed/failed runs retained in memory and on disk for a UI session.
pub const MAX_RUN_HISTORY: usize = 50;

/// Filename used to persist completed/stopped/failed run history alongside `presets.json`.
pub const RUN_HISTORY_FILENAME: &str = "run_history.json";

const RUN_HISTORY_SCHEMA_VERSION: u32 = 1;
const LIFECYCLE_BROADCAST_CAPACITY: usize = 32;

const fn default_history_schema_version() -> u32 {
    RUN_HISTORY_SCHEMA_VERSION
}

/// Serialized JSON schema persisted to `run_history.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RunHistoryPayload {
    #[serde(default = "default_history_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub runs: Vec<CompletedRunRecord>,
}

/// Full archived record for a completed or failed interactive benchmark run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompletedRunRecord {
    pub run_id: String,
    pub timestamp: String,
    pub preset_name: Option<String>,
    pub meta: MetaResponse,
    pub stats: Option<BenchmarkStats>,
    pub snapshots: Vec<TelemetrySnapshot>,
    pub error_message: Option<String>,
    pub config_redacted: BenchmarkConfigInput,
}

/// Lightweight summary row returned by `GET /api/runs` for session history and comparison.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompletedRunSummary {
    pub run_id: String,
    pub timestamp: String,
    pub preset_name: Option<String>,
    pub url: String,
    pub method: String,
    pub concurrency: usize,
    pub phase: TelemetryPhase,
    pub total_requests: u64,
    pub requests_per_sec: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub error_rate_pct: f64,
    pub total_duration_secs: f64,
    pub error_message: Option<String>,
    #[serde(default)]
    pub request_mode: RequestMode,
    #[serde(default)]
    pub has_stats: bool,
    #[serde(default)]
    pub configured_duration_secs: f64,
}

/// Events broadcast to connected SSE clients across interactive run transitions.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunLifecycleEvent {
    RunStarted {
        run_id: String,
        meta: MetaResponse,
    },
    RunCompleted {
        run_id: String,
        stats: BenchmarkStats,
        meta: MetaResponse,
    },
    RunFailed {
        run_id: String,
        error: String,
        meta: MetaResponse,
    },
}

/// Errors returned by [`RunManager`] control operations.
#[derive(Debug, Error)]
pub enum RunManagerError {
    #[error("a benchmark run is already in progress")]
    RunAlreadyActive,
    #[error("no active benchmark run to stop")]
    NoActiveRun,
    #[error("invalid benchmark configuration")]
    InvalidConfig(ValidationReport),
    #[error("{0}")]
    Internal(String),
}

struct ActiveRunState {
    run_id: String,
    preset_name: Option<String>,
    config: Arc<BenchmarkConfig>,
    hub: Arc<TelemetryHub>,
    counters: Arc<LiveCounters>,
    cancel_token: CancellationToken,
    stopped_by_user: Arc<AtomicBool>,
    started_at: Instant,
    task_handle: Option<JoinHandle<()>>,
}

struct ManagerInner {
    active: Option<ActiveRunState>,
    history: VecDeque<CompletedRunRecord>,
}

struct RunHistoryPersistence {
    dir: PathBuf,
    file_path: PathBuf,
    write_lock: Mutex<()>,
    seq: AtomicU64,
}

/// Thread-safe coordinator managing sequential interactive benchmark runs and optional disk persistence.
pub struct RunManager {
    inner: Arc<RwLock<ManagerInner>>,
    lifecycle_tx: broadcast::Sender<RunLifecycleEvent>,
    seq: AtomicU64,
    persistence: Option<Arc<RunHistoryPersistence>>,
    max_history: usize,
}

impl Default for RunManager {
    fn default() -> Self {
        Self::new()
    }
}

impl RunManager {
    /// Creates an idle in-memory [`RunManager`] with an empty session run history.
    pub fn new() -> Self {
        Self::with_parts(VecDeque::with_capacity(MAX_RUN_HISTORY), None, MAX_RUN_HISTORY)
    }

    /// Resolves the platform config directory and loads persisted run history from `run_history.json`.
    pub fn load_default() -> anyhow::Result<Self> {
        Self::load_from_dir(default_config_dir())
    }

    /// Loads `run_history.json` from `dir`, starting empty if no file exists yet.
    pub fn load_from_dir(dir: PathBuf) -> anyhow::Result<Self> {
        Self::load_from_dir_with_cap(dir, MAX_RUN_HISTORY)
    }

    /// Loads `run_history.json` from `dir` with a custom retention cap `max_history`.
    pub fn load_from_dir_with_cap(dir: PathBuf, max_history: usize) -> anyhow::Result<Self> {
        let cap = max_history.max(1);
        let file_path = dir.join(RUN_HISTORY_FILENAME);
        let mut loaded = if file_path.exists() {
            match fs::read_to_string(&file_path) {
                Ok(raw) => match serde_json::from_str::<RunHistoryPayload>(&raw) {
                    Ok(parsed) => parsed.runs,
                    Err(err) => {
                        eprintln!(
                            "Warning: failed to parse '{}': {err}; starting with empty run history.",
                            file_path.display()
                        );
                        backup_corrupt_file(&dir, &file_path, RUN_HISTORY_FILENAME);
                        Vec::new()
                    }
                },
                Err(err) => {
                    eprintln!(
                        "Warning: failed to read '{}': {err}; starting with empty run history.",
                        file_path.display()
                    );
                    Vec::new()
                }
            }
        } else {
            Vec::new()
        };

        for record in &mut loaded {
            record.config_redacted = redact_config_input(&record.config_redacted);
        }
        loaded.truncate(cap);

        let mut history = VecDeque::with_capacity(cap);
        for record in loaded {
            history.push_back(record);
        }

        let persistence = Arc::new(RunHistoryPersistence {
            dir,
            file_path,
            write_lock: Mutex::new(()),
            seq: AtomicU64::new(1),
        });

        Ok(Self::with_parts(history, Some(persistence), cap))
    }

    fn with_parts(
        history: VecDeque<CompletedRunRecord>,
        persistence: Option<Arc<RunHistoryPersistence>>,
        max_history: usize,
    ) -> Self {
        let (lifecycle_tx, _) = broadcast::channel(LIFECYCLE_BROADCAST_CAPACITY);
        Self {
            inner: Arc::new(RwLock::new(ManagerInner {
                active: None,
                history,
            })),
            lifecycle_tx,
            seq: AtomicU64::new(1),
            persistence,
            max_history: max_history.max(1),
        }
    }

    /// Returns the resolved `run_history.json` path on disk when persistence is enabled.
    pub fn history_file_path(&self) -> Option<&Path> {
        self.persistence.as_ref().map(|p| p.file_path.as_path())
    }

    /// Validates `input`, builds a [`TestController`], and launches a new benchmark run in the background.
    pub fn start_run(
        &self,
        input: BenchmarkConfigInput,
        preset_name: Option<String>,
    ) -> Result<(String, MetaResponse), RunManagerError> {
        self.start_run_with_tick_interval(input, preset_name, None)
    }

    /// Launches a new benchmark run with an optional custom snapshot interval (primarily for tests).
    pub fn start_run_with_tick_interval(
        &self,
        input: BenchmarkConfigInput,
        preset_name: Option<String>,
        tick_interval: Option<Duration>,
    ) -> Result<(String, MetaResponse), RunManagerError> {
        let report = validate_input(&input, None);
        if !report.valid {
            return Err(RunManagerError::InvalidConfig(report));
        }

        let sanitized_input = redact_config_input(&input);
        let config = BenchmarkConfig::from_input(input).map_err(|err| {
            let mut field_errors = HashMap::new();
            field_errors.insert("config".to_string(), err.to_string());
            RunManagerError::InvalidConfig(ValidationReport {
                valid: false,
                field_errors,
                warnings: Vec::new(),
            })
        })?;

        let hub = match tick_interval {
            Some(interval) => Arc::new(TelemetryHub::with_options(
                config.duration,
                config.ramp_up,
                interval,
                crate::metrics::snapshot::DEFAULT_HISTORY_CAPACITY,
                crate::metrics::snapshot::DEFAULT_BROADCAST_CAPACITY,
            )),
            None => Arc::new(TelemetryHub::new(config.duration, config.ramp_up)),
        };

        let controller = TestController::from_config(config)
            .map_err(|err| RunManagerError::Internal(err.to_string()))?
            .with_signal_handler(false)
            .with_telemetry_hub(Arc::clone(&hub));

        let config_arc = Arc::clone(controller.config());
        let counters = controller.counters();
        let cancel_token = controller.cancel_token();
        let stopped_by_user = Arc::new(AtomicBool::new(false));
        let started_at = Instant::now();

        let seq_num = self.seq.fetch_add(1, Ordering::Relaxed);
        let run_id = format!("run-{}-{seq_num}", current_timestamp_ms());
        let meta = meta_from_config(
            &config_arc,
            hub.current_phase(Duration::ZERO),
            GuiMode::Interactive,
            Some(run_id.clone()),
            preset_name.clone(),
            None,
        );

        let mut guard = self
            .inner
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if guard.active.is_some() {
            return Err(RunManagerError::RunAlreadyActive);
        }

        let run_id_task = run_id.clone();
        let inner_ref = Arc::clone(&self.inner);
        let lifecycle_tx = self.lifecycle_tx.clone();
        let hub_task = Arc::clone(&hub);
        let config_task = Arc::clone(&config_arc);
        let preset_task = preset_name.clone();
        let sanitized_task = sanitized_input.clone();
        let stopped_task = Arc::clone(&stopped_by_user);
        let persistence_task = self.persistence.clone();
        let max_history = self.max_history;

        let task_handle = tokio::spawn(async move {
            let result = controller.run().await;
            let snapshots: Vec<TelemetrySnapshot> =
                hub_task.history().into_iter().map(|s| (*s).clone()).collect();

            if let Ok(ref stats) = result {
                if let Some(ref output_path) = config_task.output_json {
                    if let Err(err) = export_json_report(output_path, &config_task, stats) {
                        eprintln!(
                            "Warning: failed to write JSON report to '{}': {err}",
                            output_path.display()
                        );
                    }
                }
                if config_task.output_csv.is_some() || config_task.output_pdf.is_some() {
                    let export = ExportReport::from_config_redacted(
                        &config_task,
                        stats,
                        snapshots.clone(),
                        preset_task.clone(),
                    );
                    if let Some(ref csv_path) = config_task.output_csv {
                        if let Err(err) = export_csv_report(csv_path, &export) {
                            eprintln!(
                                "Warning: failed to write CSV report to '{}': {err}",
                                csv_path.display()
                            );
                        }
                    }
                    if let Some(ref pdf_path) = config_task.output_pdf {
                        if let Err(err) = export_pdf_report(pdf_path, &export) {
                            eprintln!(
                                "Warning: failed to write PDF report to '{}': {err}",
                                pdf_path.display()
                            );
                        }
                    }
                }
            }

            let was_stopped = stopped_task.load(Ordering::Acquire);
            let (record, lifecycle_event) = match result {
                Ok(stats) => {
                    let phase = if was_stopped {
                        TelemetryPhase::Stopped
                    } else {
                        TelemetryPhase::Completed
                    };
                    let final_meta = meta_from_config(
                        &config_task,
                        phase,
                        GuiMode::Interactive,
                        Some(run_id_task.clone()),
                        preset_task.clone(),
                        None,
                    );
                    let record = CompletedRunRecord {
                        run_id: run_id_task.clone(),
                        timestamp: Utc::now().to_rfc3339(),
                        preset_name: preset_task,
                        meta: final_meta.clone(),
                        stats: Some(stats.clone()),
                        snapshots,
                        error_message: None,
                        config_redacted: sanitized_task,
                    };
                    let event = RunLifecycleEvent::RunCompleted {
                        run_id: run_id_task,
                        stats,
                        meta: final_meta,
                    };
                    (record, event)
                }
                Err(err) => {
                    let msg = err.to_string();
                    let failed_meta = meta_from_config(
                        &config_task,
                        TelemetryPhase::Failed,
                        GuiMode::Interactive,
                        Some(run_id_task.clone()),
                        preset_task.clone(),
                        Some(msg.clone()),
                    );
                    let record = CompletedRunRecord {
                        run_id: run_id_task.clone(),
                        timestamp: Utc::now().to_rfc3339(),
                        preset_name: preset_task,
                        meta: failed_meta.clone(),
                        stats: None,
                        snapshots,
                        error_message: Some(msg.clone()),
                        config_redacted: sanitized_task,
                    };
                    let event = RunLifecycleEvent::RunFailed {
                        run_id: run_id_task,
                        error: msg,
                        meta: failed_meta,
                    };
                    (record, event)
                }
            };

            let _ = tokio::task::spawn_blocking(move || {
                persist_and_commit_record(
                    &inner_ref,
                    persistence_task.as_deref(),
                    max_history,
                    record,
                    true,
                );
            })
            .await;

            let _ = lifecycle_tx.send(lifecycle_event);
        });

        guard.active = Some(ActiveRunState {
            run_id: run_id.clone(),
            preset_name,
            config: config_arc,
            hub,
            counters,
            cancel_token,
            stopped_by_user,
            started_at,
            task_handle: Some(task_handle),
        });

        // Send RunStarted while holding the write lock so subscribers always observe RunStarted
        // before the spawned task can acquire the write lock and emit RunCompleted/RunFailed.
        let _ = self.lifecycle_tx.send(RunLifecycleEvent::RunStarted {
            run_id: run_id.clone(),
            meta: meta.clone(),
        });

        Ok((run_id, meta))
    }

    /// Gracefully stops the currently active benchmark run, returning its `run_id`.
    pub fn stop_run(&self) -> Result<String, RunManagerError> {
        let guard = self
            .inner
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(ref active) = guard.active else {
            return Err(RunManagerError::NoActiveRun);
        };
        active.stopped_by_user.store(true, Ordering::Release);
        active.hub.mark_draining();
        active.cancel_token.cancel();
        Ok(active.run_id.clone())
    }

    /// Returns the current [`MetaResponse`] reflecting active, latest completed, or idle state.
    pub fn current_meta(&self) -> MetaResponse {
        let guard = self
            .inner
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(ref active) = guard.active {
            let phase = active.hub.current_phase(active.started_at.elapsed());
            return meta_from_config(
                &active.config,
                phase,
                GuiMode::Interactive,
                Some(active.run_id.clone()),
                active.preset_name.clone(),
                None,
            );
        }
        if let Some(latest) = guard.history.front() {
            return latest.meta.clone();
        }
        idle_meta()
    }

    /// Returns handles to the currently active run's telemetry hub and counters, if a run is active.
    pub fn active_telemetry(&self) -> Option<(String, Arc<TelemetryHub>, Arc<LiveCounters>)> {
        let guard = self
            .inner
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.active.as_ref().map(|active| {
            (
                active.run_id.clone(),
                Arc::clone(&active.hub),
                Arc::clone(&active.counters),
            )
        })
    }

    /// Returns chronological [`TelemetrySnapshot`] history for `run_id`, active run, or latest run.
    pub fn current_history(&self, run_id: Option<&str>) -> Vec<TelemetrySnapshot> {
        let guard = self
            .inner
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if let Some(target_id) = run_id {
            if let Some(ref active) = guard.active {
                if active.run_id == target_id {
                    return active.hub.history().into_iter().map(|s| (*s).clone()).collect();
                }
            }
            if let Some(record) = guard.history.iter().find(|r| r.run_id == target_id) {
                return record.snapshots.clone();
            }
            return Vec::new();
        }

        if let Some(ref active) = guard.active {
            return active.hub.history().into_iter().map(|s| (*s).clone()).collect();
        }

        guard
            .history
            .front()
            .map(|r| r.snapshots.clone())
            .unwrap_or_default()
    }

    /// Builds a redacted [`ExportReport`] for `run_id`, active run, or latest completed run.
    pub fn export_report_data(&self, run_id: Option<&str>) -> Option<ExportReport> {
        let guard = self
            .inner
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if let Some(target_id) = run_id {
            if let Some(ref active) = guard.active {
                if active.run_id == target_id {
                    return Some(export_for_active(active));
                }
            }
            return guard
                .history
                .iter()
                .find(|r| r.run_id == target_id)
                .and_then(ExportReport::from_completed_record);
        }

        if let Some(ref active) = guard.active {
            return Some(export_for_active(active));
        }

        guard
            .history
            .front()
            .and_then(ExportReport::from_completed_record)
    }

    /// Builds a redacted [`JsonReport`] for the requested `run_id`, active run, or latest completed run.
    pub fn export_report(&self, run_id: Option<&str>) -> Option<JsonReport> {
        self.export_report_data(run_id)
            .map(|report| report.to_json_report())
    }

    /// Returns summaries of all recorded runs in reverse chronological order (newest first).
    pub fn list_runs(&self) -> Vec<CompletedRunSummary> {
        let guard = self
            .inner
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.history.iter().map(summarize_record).collect()
    }

    /// Returns the full archived [`CompletedRunRecord`] for `run_id`, if present.
    pub fn get_run(&self, run_id: &str) -> Option<CompletedRunRecord> {
        let guard = self
            .inner
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .history
            .iter()
            .find(|r| r.run_id == run_id)
            .cloned()
    }

    /// Appends an already-completed/failed [`CompletedRunRecord`] (for example from `--gui` CLI runs)
    /// to both memory and `run_history.json`, redacting its configuration defensively.
    pub fn record_completed_run(&self, record: CompletedRunRecord) {
        persist_and_commit_record(
            &self.inner,
            self.persistence.as_deref(),
            self.max_history,
            record,
            false,
        );
    }

    /// Deletes a single archived run by `run_id` without affecting any active run.
    pub fn delete_run(&self, run_id: &str) -> bool {
        let _write_guard = self
            .persistence
            .as_ref()
            .map(|p| p.write_lock.lock().unwrap_or_else(|e| e.into_inner()));

        let snapshot_to_write = {
            let mut guard = self
                .inner
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let before = guard.history.len();
            guard.history.retain(|r| r.run_id != run_id);
            if guard.history.len() == before {
                return false;
            }
            guard.history.iter().cloned().collect::<Vec<_>>()
        };

        if let Some(ref p) = self.persistence {
            let payload = RunHistoryPayload {
                schema_version: RUN_HISTORY_SCHEMA_VERSION,
                runs: snapshot_to_write,
            };
            if let Err(err) = write_json_atomic(
                &p.dir,
                &p.file_path,
                RUN_HISTORY_FILENAME,
                &p.seq,
                &payload,
            ) {
                eprintln!(
                    "Warning: failed to persist run history deletion to '{}': {err}",
                    p.file_path.display()
                );
            }
        }

        true
    }

    /// Clears all archived run history without affecting any active run, returning the removed count.
    pub fn clear_history(&self) -> usize {
        let _write_guard = self
            .persistence
            .as_ref()
            .map(|p| p.write_lock.lock().unwrap_or_else(|e| e.into_inner()));

        let removed = {
            let mut guard = self
                .inner
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let count = guard.history.len();
            if count == 0 {
                return 0;
            }
            guard.history.clear();
            count
        };

        if let Some(ref p) = self.persistence {
            let payload = RunHistoryPayload {
                schema_version: RUN_HISTORY_SCHEMA_VERSION,
                runs: Vec::new(),
            };
            if let Err(err) = write_json_atomic(
                &p.dir,
                &p.file_path,
                RUN_HISTORY_FILENAME,
                &p.seq,
                &payload,
            ) {
                eprintln!(
                    "Warning: failed to persist cleared run history to '{}': {err}",
                    p.file_path.display()
                );
            }
        }

        removed
    }

    /// Subscribes to run start/completion/failure lifecycle events.
    pub fn subscribe_lifecycle(&self) -> broadcast::Receiver<RunLifecycleEvent> {
        self.lifecycle_tx.subscribe()
    }

    /// Cancels any in-flight run and waits up to [`SHUTDOWN_GRACE_PERIOD`] + 1s for drain completion.
    pub async fn shutdown(&self) {
        let handle_opt = {
            let mut guard = self
                .inner
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(ref mut active) = guard.active {
                active.stopped_by_user.store(true, Ordering::Release);
                active.hub.mark_draining();
                active.cancel_token.cancel();
                active.task_handle.take()
            } else {
                None
            }
        };

        if let Some(mut handle) = handle_opt {
            let wait_dur = SHUTDOWN_GRACE_PERIOD + Duration::from_secs(1);
            if tokio::time::timeout(wait_dur, &mut handle).await.is_err() {
                handle.abort();
                let _ = handle.await;
            }
        }
    }
}

fn idle_meta() -> MetaResponse {
    MetaResponse {
        url: String::new(),
        method: "GET".to_string(),
        concurrency: 50,
        duration_secs: 30.0,
        ramp_up_secs: 0.0,
        timeout_ms: 5000,
        headers: HashMap::new(),
        has_body: false,
        body_size_bytes: 0,
        phase: TelemetryPhase::Idle,
        mode: GuiMode::Interactive,
        request_mode: RequestMode::Single,
        scenario: None,
        auth: None,
        setup_step_count: 0,
        run_id: None,
        preset_name: None,
        error_message: None,
    }
}

fn push_history_capped(
    history: &mut VecDeque<CompletedRunRecord>,
    record: CompletedRunRecord,
    max_history: usize,
) {
    let cap = max_history.max(1);
    while history.len() >= cap {
        history.pop_back();
    }
    history.push_front(record);
}

fn persist_and_commit_record(
    inner: &RwLock<ManagerInner>,
    persistence: Option<&RunHistoryPersistence>,
    max_history: usize,
    mut record: CompletedRunRecord,
    clear_active: bool,
) {
    record.config_redacted = redact_config_input(&record.config_redacted);
    let _write_guard = persistence
        .as_ref()
        .map(|p| p.write_lock.lock().unwrap_or_else(|e| e.into_inner()));

    if let Some(p) = persistence {
        let mut snapshot = {
            let guard = inner
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.history.clone()
        };
        push_history_capped(&mut snapshot, record.clone(), max_history);
        let payload = RunHistoryPayload {
            schema_version: RUN_HISTORY_SCHEMA_VERSION,
            runs: snapshot.into_iter().collect(),
        };
        if let Err(err) = write_json_atomic(
            &p.dir,
            &p.file_path,
            RUN_HISTORY_FILENAME,
            &p.seq,
            &payload,
        ) {
            eprintln!(
                "Warning: failed to persist run history to '{}': {err}",
                p.file_path.display()
            );
        }
    }

    let mut guard = inner
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if clear_active {
        let _ = guard.active.take();
    }
    push_history_capped(&mut guard.history, record, max_history);
}

fn export_for_active(active: &ActiveRunState) -> ExportReport {
    let stats = match active.hub.final_stats() {
        Some(final_stats) => (*final_stats).clone(),
        None => build_partial_stats_from_parts(&active.hub, &active.counters, active.started_at),
    };
    let snapshots = active
        .hub
        .history()
        .into_iter()
        .map(|s| (*s).clone())
        .collect();
    ExportReport::from_config_redacted(
        &active.config,
        &stats,
        snapshots,
        active.preset_name.clone(),
    )
}

fn summarize_record(record: &CompletedRunRecord) -> CompletedRunSummary {
    match record.stats {
        Some(ref stats) => {
            let total_errors =
                stats.client_errors + stats.server_errors + stats.transport_errors;
            let error_rate_pct = if stats.total_requests > 0 {
                (total_errors as f64 / stats.total_requests as f64) * 100.0
            } else {
                0.0
            };
            CompletedRunSummary {
                run_id: record.run_id.clone(),
                timestamp: record.timestamp.clone(),
                preset_name: record.preset_name.clone(),
                url: record.meta.url.clone(),
                method: record.meta.method.clone(),
                concurrency: record.meta.concurrency,
                phase: record.meta.phase,
                total_requests: stats.total_requests,
                requests_per_sec: stats.requests_per_sec,
                p50_ms: stats.latencies.p50_ms,
                p95_ms: stats.latencies.p95_ms,
                p99_ms: stats.latencies.p99_ms,
                error_rate_pct,
                total_duration_secs: stats.total_duration_secs,
                error_message: record.error_message.clone(),
                request_mode: record.meta.request_mode,
                has_stats: true,
                configured_duration_secs: record.meta.duration_secs,
            }
        }
        None => CompletedRunSummary {
            run_id: record.run_id.clone(),
            timestamp: record.timestamp.clone(),
            preset_name: record.preset_name.clone(),
            url: record.meta.url.clone(),
            method: record.meta.method.clone(),
            concurrency: record.meta.concurrency,
            phase: record.meta.phase,
            total_requests: 0,
            requests_per_sec: 0.0,
            p50_ms: 0.0,
            p95_ms: 0.0,
            p99_ms: 0.0,
            error_rate_pct: 0.0,
            total_duration_secs: 0.0,
            error_message: record.error_message.clone(),
            request_mode: record.meta.request_mode,
            has_stats: false,
            configured_duration_secs: record.meta.duration_secs,
        },
    }
}
