# Implementation Plan: History & Configurations Workspace Screen

- **Tracking Issue:** [seanr89/rusty-loader#22](https://github.com/seanr89/rusty-loader/issues/22) *(supersedes #20)*
- **Branch:** `feat/history-and-configurations` (branched from `main` at `3999df0`)
- **Scope:** Backend persistence, status tracking, and delete APIs (`src/config.rs`, `src/presets.rs`, `src/metrics/snapshot.rs`, `src/reporter/csv.rs`, `src/gui/manager.rs`, `src/gui/interactive.rs`, `src/gui/api.rs`, `src/gui/server.rs`, `src/main.rs`, `src/desktop/mod.rs`), GUI frontend (`src/gui/assets/index.html`, `src/gui/assets/styles.css`, `src/gui/assets/app.js`), tests (`tests/presets_test.rs`, `tests/run_manager_test.rs`, `tests/gui_test.rs`), and documentation (`README.md`)

---

## 1. Context & Current Baseline

1. **Workspace Navigation (`src/gui/assets/index.html`, `src/gui/assets/app.js`):**
   - `#workspace-nav` currently switches between **Live Monitor** (`#nav-live-monitor`, `data-view="monitor"`) and **Sequence Studio** (`#nav-sequence-studio`, `data-view="studio"`) via `setWorkspaceView(view)`.
   - `#workspace-nav` is hidden in `--gui` (`GuiMode::Cli`) mode and only shown in `--desktop` / `--ui-serve` (`GuiMode::Interactive`).
   - Session run history (`#run-history-panel`) is currently rendered inline at the bottom of `<main class="dashboard-main">` inside the Live Monitor view and only retains runs from the current process lifetime.
2. **Configurations Store (`src/presets.rs`, `src/gui/interactive.rs`):**
   - `PresetStore` persists `SavedPreset` and up to `MAX_RECENT_CONFIGS` (`20`) `RecentRunConfig` entries in `presets.json` (`0600` atomic write-rename in `default_config_dir()` / `RUSTY_LOADER_CONFIG_DIR`), exposed via `GET /api/presets`.
   - `RecentRunConfig` entries are only surfaced inside `<select id="preset-select">` and `<select id="studio-preset-select">` under `Recent Runs`. `PresetStore::delete(&self, id: &str)` only deletes `SavedPreset` records; there are no `delete_recent` / `clear_recent` methods or corresponding `DELETE /api/presets/recent/{id}` and `DELETE /api/presets/recent` routes.
3. **Run History & Statuses (`src/gui/manager.rs`, `src/gui/interactive.rs`):**
   - `RunManager` retains up to `MAX_RUN_HISTORY` (`50`) `CompletedRunRecord` entries (containing `meta: MetaResponse`, `stats: Option<BenchmarkStats>`, `snapshots: Vec<TelemetrySnapshot>`, `error_message: Option<String>`, and `config_redacted: BenchmarkConfigInput`) in memory only (`ManagerInner.history`), exposed via `GET /api/runs` and `GET /api/runs/{id}`.
   - Restarting `--desktop` or `--ui-serve` loses all completed run history and statuses.
   - User-stopped runs currently archive as `TelemetryPhase::Completed` because `src/engine/mod.rs` also invokes `hub.mark_draining()` during normal completion, so `RunManager` does not distinguish user-cancelled (`Stopped`) runs from naturally completed ones.
   - There are no `DELETE /api/runs/{id}` or `DELETE /api/runs` endpoints.
4. **Per-Run Exports (`src/gui/interactive.rs`, `src/reporter/export.rs`):**
   - `ExportReport::from_completed_record(&CompletedRunRecord)` already supports building redacted JSON, CSV, and PDF payloads from any archived `CompletedRunRecord` with `stats.is_some()`, served via `GET /api/export/{json,csv,pdf}?run_id={id}` and `POST /api/dialog/save-report`. Restoring persisted `CompletedRunRecord` entries into `RunManager` on startup enables post-restart per-run exports immediately.
5. **Live Monitor Reset (`src/gui/assets/app.js`):**
   - `resetTelemetryDisplay()` already resets KPI cards, Canvas 2D charts, progress/timer, Final Cumulative Summary, Sequence Journey Summary, and breakdown tables, but there is no **Clear View** button on the Live Monitor toolbar to invoke it manually.
6. **Hard Guardrails (`tests/gui_test.rs`, `src/gui/interactive.rs`):**
   - **Session Auth & Secret Redaction:** All interactive mutating/sensitive routes must sit behind `session_auth_middleware` (`X-RL-Session` header / `rl_session` cookie), enforce `0600` atomic writes on Unix, and redact sensitive headers, embedded URL credentials, and scenario inputs before writing to disk.
   - **Active Run Isolation:** Deleting or clearing run history, deleting presets/recent configs, or clicking **Clear View** must never cancel, corrupt, or block an active run in `ManagerInner.active`.
   - **Offline & Headless Compatibility:** Zero external `http://` or `https://` links in served HTML/CSS/JS assets (`tests/gui_test.rs`), and full `--no-default-features` CLI build compatibility.

---

## 2. Architecture & Design Decisions

### A. Run Statuses (`TelemetryPhase::Stopped`)

- **New Phase Variant (`src/metrics/snapshot.rs`):**
  - Add `TelemetryPhase::Stopped` (serialized as `"stopped"` via `#[serde(rename_all = "snake_case")]`) to distinguish runs gracefully stopped by the user (`POST /api/stop` or shutdown) from runs that finished their full configured duration (`Completed`) or errored (`Failed`).
  - Update `phase_label()` in `src/reporter/csv.rs` to map `TelemetryPhase::Stopped => "stopped"`.
- **Tracking User-Initiated Stops (`src/gui/manager.rs`):**
  - Add `stopped_by_user: Arc<AtomicBool>` to `ActiveRunState` (initialized to `false`).
  - Set `stopped_by_user.store(true, Ordering::Release)` only inside `RunManager::stop_run()` and `RunManager::shutdown()` (never on normal duration expiry, since `TestController::run()` in `src/engine/mod.rs` also calls `hub.mark_draining()` during normal teardown).
  - In the spawned run completion task, on `Ok(stats)`, record `TelemetryPhase::Stopped` if `stopped_by_user.load(Ordering::Acquire)` is true, otherwise `TelemetryPhase::Completed`.
- **Extended `CompletedRunSummary` (`src/gui/manager.rs`):**
  - Add backwards-compatible fields with `#[serde(default)]`:
    - `request_mode: RequestMode` (`Single` vs `Sequence`)
    - `has_stats: bool` (`record.stats.is_some()`, so the UI knows whether JSON/CSV/PDF exports are available even for stopped/failed runs)
    - `configured_duration_secs: f64` (`record.meta.duration_secs`)

### B. Atomic Persistent Run History (`run_history.json`)

- **Shared Persistence & Redaction Helpers (`src/presets.rs`, `src/config.rs`):**
  - Make `pub fn default_config_dir() -> PathBuf` public in `src/presets.rs` so `PresetStore` and `RunManager` share the exact same platform config directory (`RUSTY_LOADER_CONFIG_DIR` override -> platform config dir).
  - Extract `pub(crate) fn write_json_atomic<T: Serialize>(dir: &Path, target_path: &Path, filename: &str, seq: &AtomicU64, payload: &T) -> Result<()>` and `pub(crate) fn backup_corrupt_file(dir: &Path, file_path: &Path, filename: &str)` in `src/presets.rs` enforcing `0o700` dir creation, `0o600` temp file creation (`create_new(true)`), `sync_all()`, and atomic `fs::rename`.
  - Move `pub fn redact_config_input(input: &BenchmarkConfigInput) -> BenchmarkConfigInput` from `src/gui/manager.rs` into `src/config.rs` (and re-export it from `src/gui/manager.rs`) so both `PresetStore` and `RunManager` can redact configs even when compiled with `--no-default-features`.
  - Add `PresetStore::list_redacted(&self) -> PresetsPayload` which clones the payload and applies `redact_config_input` to every `SavedPreset.config` and `RecentRunConfig.config` (used in unauthenticated `--gui` mode).
- **Run History Schema & Constructors (`src/gui/manager.rs`):**
  - Store history alongside `presets.json` in `RUN_HISTORY_FILENAME = "run_history.json"` with schema:
    ```rust
    #[derive(Debug, Clone, Default, Serialize, Deserialize)]
    pub struct RunHistoryPayload {
        #[serde(default = "default_history_schema_version")]
        pub schema_version: u32, // 1
        #[serde(default)]
        pub runs: Vec<CompletedRunRecord>,
    }
    ```
  - Keep `RunManager::new()` **in-memory only** (`persistence: None`) so existing unit and HTTP tests never touch the user's real config directory.
  - Add:
    - `RunManager::load_default() -> Result<Self>`
    - `RunManager::load_from_dir(dir: PathBuf) -> Result<Self>`
    - `RunManager::load_from_dir_with_cap(dir: PathBuf, max_history: usize) -> Result<Self>`
    - `RunManager::history_file_path(&self) -> Option<&Path>`
  - On load, sanitize loaded records (re-apply `redact_config_input` defensively, truncate to `max_history`), and recover from corrupt JSON by warning to `stderr` and backing up to `run_history.json.corrupt.<timestamp_ms>`.
- **Locking, Consistency & Active-Run Isolation:**

```mermaid
flowchart TD
    Comp["Run completes / fails / stops in background task"] --> Blocking["spawn_blocking: acquire write_lock"]
    Blocking --> ReadSnap["Acquire inner.read(), clone history + prepend redacted record (cap max_history), drop inner.read()"]
    ReadSnap --> WriteDisk["write_json_atomic -> run_history.json (0600 + sync_all)"]
    WriteDisk --> UpdateMem["Acquire inner.write(): active.take(), push_history_capped(), drop inner.write()"]
    UpdateMem --> Broadcast["Drop write_lock, send RunLifecycleEvent (RunCompleted / RunFailed)"]

    Del["delete_run(id) / clear_history()"] --> DelLock["Acquire write_lock"]
    DelLock --> DelMem["Acquire inner.write(): mutate ONLY guard.history (never guard.active), drop inner.write()"]
    DelMem --> DelDisk["If changed, write_json_atomic -> run_history.json (0600)"]
```

  - **Strict Lock Ordering:** Always `write_lock` (`std::sync::Mutex<()>`) before `inner` (`RwLock<ManagerInner>`), never `inner` before `write_lock`.
  - **Zero Disk I/O Under `RwLock`:** `stop_run()`, `current_meta()`, `active_telemetry()`, and live SSE streaming never wait on filesystem calls.
  - **Durability Before Visibility:** By persisting `run_history.json` before `active.take()` / `push_history` / broadcasting `RunCompleted` or `RunFailed`, any client calling `GET /api/runs` or restarting immediately after receiving the SSE completion event is guaranteed to see the persisted record on disk.
  - **Active Run Isolation:** `delete_run(&self, run_id: &str) -> bool` and `clear_history(&self) -> usize` only mutate `guard.history`; if a benchmark is currently running in `guard.active`, it cannot be matched, deleted, or cancelled by history operations.

### C. Backend Endpoints & Mode Support (`--desktop`, `--ui-serve`, `--gui`)

- **Interactive Router (`src/gui/interactive.rs`, all behind `session_auth_middleware`):**
  - `DELETE /api/runs` -> calls `state.manager.clear_history()`, returns `200 OK` `{ "deleted": count }`.
  - `DELETE /api/runs/{id}` -> calls `state.manager.delete_run(&id)`, returns `200 OK` `{ "deleted": true, "run_id": id }` or `404 Not Found` `{ "error": "run '<id>' not found" }`.
  - `DELETE /api/presets/recent` -> calls `state.presets.clear_recent()`, returns `200 OK` `{ "deleted": count }` (leaves `SavedPreset` entries untouched).
  - `DELETE /api/presets/recent/{id}` -> calls `state.presets.delete_recent(&id)`, returns `200 OK` `{ "deleted": true, "id": id }` or `404 Not Found` `{ "error": "recent configuration '<id>' not found" }` (leaves `SavedPreset` entries untouched).
  - *Axum 0.8 Routing Note:* Registering static `/api/presets/recent` and `/api/presets/recent/{id}` alongside `/api/presets/{id}` resolves unambiguously because Axum's `matchit` router prioritizes static literal segments (`recent`) over parameter captures (`{id}`); verify explicitly in `tests/run_manager_test.rs`.
- **CLI `--gui` Mode (`src/gui/api.rs`, `src/gui/server.rs`, `src/main.rs`):**
  - Keep `start_gui_server(...)` signature unchanged for backwards compatibility with existing callers and `tests/gui_test.rs`.
  - Add `start_gui_server_with_stores(..., presets: Option<Arc<PresetStore>>, run_history: Option<Arc<RunManager>>)` and optional `presets` / `run_history` fields on `AppState`.
  - Expose read-only routes on `build_router()` when stores are attached (returning empty lists when `None`):
    - `GET /api/runs` -> `Vec<CompletedRunSummary>`
    - `GET /api/runs/{id}` -> `CompletedRunRecord` (`404` if not found)
    - `GET /api/presets` -> `PresetStore::list_redacted()` (redacted so unauthenticated `--gui` readers never receive raw saved preset credentials)
    - Support optional `?run_id=` query parameter on `GET /api/export/{json,csv,pdf}` in `src/gui/api.rs` so archived runs can be exported in `--gui` keep-alive mode too.
  - In `run_cli_benchmark()` (`src/main.rs`), when `--gui` is enabled, load `PresetStore::load_default()` and `RunManager::load_default()` (best-effort fallback to in-memory on load warning), attach them via `start_gui_server_with_stores`, and call `RunManager::record_completed_run(...)` when `controller.run()` finishes so `--gui --gui-keep-alive` immediately shows and persists the CLI run.
  - Wire `RunManager::load_default()?` in `run_ui_serve()` (`src/main.rs`) and `run_desktop_app()` (`src/desktop/mod.rs`).

### D. Frontend Workspace Architecture (`src/gui/assets/`)

- **Top-Level Navigation (`#workspace-nav`):**
  - Add `<button type="button" id="nav-history-configs" class="view-switch-btn" data-view="history">` with `<span id="nav-history-count" class="nav-count-pill" hidden>0</span>`.
  - Show `#workspace-nav` in both `interactive` mode (all 3 tabs: **Live Monitor**, **Sequence Studio**, **History & Configurations**) and `cli` (`--gui`) mode (**Live Monitor** + **History & Configurations**, with `#nav-sequence-studio` remaining `hidden`).
  - Update `setWorkspaceView(view)` in `app.js` to accept `"monitor" | "studio" | "history"`, manage `aria-current="page"`, toggle `#workspace-layout`, `#sequence-studio-view`, `#history-configs-view`, and `#toggle-sidebar-btn` cleanly, and fetch/render fresh history & presets when entering `"history"`.
- **Dedicated History & Configurations View (`#history-configs-view`):**
  - Single source of truth for run history and comparison: move `#run-compare-panel` and the completed runs table into `#history-configs-view` and remove the redundant bottom `#run-history-panel` from Live Monitor so Live Monitor stays clean and focused.
  - Provide two accessible sub-tabs (`role="tablist"` with roving `tabindex` and arrow-key navigation):
    1. **Completed Runs & Statuses (`#tab-history-runs` / `#history-panel-runs`):**
       - Toolbar: search input (`#history-run-search`, filters by target URL, sequence name, preset name, or error message), status filter select/pills (`All`, `Completed`, `Stopped`, `Failed`), and **Clear All History** (`#history-clear-runs-btn`, hidden in read-only `cli` mode) backed by an accessible inline confirmation bar (`#history-clear-runs-confirm`, matching `#preset-delete-confirm` — zero `window.confirm()`).
       - 2-run comparison strip (`#run-compare-panel`) showing deltas across Avg RPS, `p50`, `p95`, `p99`, and Error Rate.
       - Responsive table (`#history-runs-table-body`):
         - Columns: **Cmp** checkbox, **Status** badge (`Completed`, `Stopped`, `Failed` with error detail tooltip/summary — text + icon/style, never color alone), **Timestamp**, **Target / Preset / Mode** (`Single` / `Sequence` badge), **VUs / Duration**, **Requests / Avg RPS**, **p50 / p95 / p99**, **Error %**, **Actions**.
         - Row Actions: **Inspect** (loads run into Live Monitor and switches to `"monitor"`), **Load Config** (interactive only; populates Monitor form or Sequence Studio and switches to the matching view), **Export** (**JSON**, **CSV**, **PDF** buttons calling `triggerReportExport(fmt, run.run_id)`, disabled with clear tooltip when `!run.has_stats`), and **Delete** (interactive only; opens per-row inline `Confirm` / `Cancel` controls).
       - Edge-case cleanup on delete/clear:
         - If `state.viewingRunId` was deleted (or history cleared), exit historical inspection cleanly (return to live state if an active/live run exists, or reset to clean idle).
         - Prune deleted `run_id`s from `state.compareIds` and update `#run-compare-panel`.
    2. **Previous Configurations (`#tab-history-configs` / `#history-panel-configs`):**
       - Toolbar: search input (`#history-config-search`), kind filter (`All`, `Saved Presets`, `Recent Runs`), and **Clear All Recent** (`#history-clear-recent-btn`, hidden in `cli` mode) with inline confirmation (`#history-clear-recent-confirm`) that clears only `RecentRunConfig` rows while leaving `SavedPreset` rows intact.
       - Inline **Save Recent as Preset** drawer (`#history-save-preset-panel`) allowing users to promote any `RecentRunConfig` directly into a named `SavedPreset` (`POST /api/presets`).
       - Responsive table (`#history-configs-table-body`):
         - Columns: **Type** badge (`Preset` vs `Recent`), **Name / Notes**, **Mode** (`Single` / `Sequence`), **Target / Summary** (HTTP method & sanitized URL with embedded userinfo stripped client-side as defense-in-depth, or sequence step count), **VUs / Duration**, **Updated / Run At**, **Actions**.
         - Row Actions: **Load Config** (interactive only; populates form/Studio and switches view), **Save as Preset** (for `Recent` rows), and **Delete** (interactive only; per-row inline `Confirm` / `Cancel` calling `DELETE /api/presets/{id}` or `DELETE /api/presets/recent/{id}`).
       - Dropdown Sync: Every preset/recent creation, update, deletion, or bulk clear immediately refreshes `fetchPresets()` and re-renders `#preset-select`, `#studio-preset-select`, and `#history-configs-table-body`.
- **Live Monitor Clear View (`#clear-view-btn`):**
  - Place `#clear-view-btn` (**Clear View**) in `.kpi-toolbar` on Live Monitor alongside the KPI Refresh segmented control.
  - Disable `#clear-view-btn` whenever `isActivePhase(state.meta?.phase)` (or while a `--gui` CLI run is still streaming before completion).
  - Clicking **Clear View** invokes `clearMonitorView()`:
    - Resets `state.viewingRunId = null`, hides `#return-live-btn` and `#connection-banner`, clears `state.liveSnapshots` / `state.liveFinalStats` / `state.liveMeta`, calls `resetTelemetryDisplay()`, sets phase badge to `Idle` (or resets target metadata to `"Configure a target to run"` in interactive mode), and announces `"Live monitor view cleared. Stored run history and configurations were preserved."` via `#form-live-announcer`.
    - Never calls any `DELETE` endpoint or cancels an active run.
- **Accessibility & Responsive Layout:**
  - All inline confirmations manage focus cleanly (moving focus to Confirm/Cancel or restoring focus to a safe control after deletion) and announce outcomes via `#form-live-announcer`.
  - Support light and dark themes via existing CSS custom properties (`--surface-card`, `--surface-elevated`, `--surface-muted`, `--border-subtle`, `--brand-accent`, `--danger-bg`) and responsive breakpoints down to `1024×680` desktop and narrow browser viewports.

---

## 3. File-by-File Implementation Plan

### Phase 1 — Persistent Run History, Stopped Status & Delete APIs

| File | Planned Changes |
| :--- | :--- |
| [`src/metrics/snapshot.rs`](../src/metrics/snapshot.rs) | Add `TelemetryPhase::Stopped` (`"stopped"`). |
| [`src/reporter/csv.rs`](../src/reporter/csv.rs) | Handle `TelemetryPhase::Stopped => "stopped"` in `phase_label()`. |
| [`src/config.rs`](../src/config.rs) | Add `pub fn redact_config_input(input: &BenchmarkConfigInput) -> BenchmarkConfigInput` (moved from `src/gui/manager.rs`) so it is unconditionally compiled under `--no-default-features`. |
| [`src/presets.rs`](../src/presets.rs) | Make `default_config_dir()` `pub`; extract `pub(crate)` `write_json_atomic` and `backup_corrupt_file`; add `PresetStore::list_redacted(&self) -> PresetsPayload`, `PresetStore::delete_recent(&self, id: &str) -> Result<bool>`, and `PresetStore::clear_recent(&self) -> Result<usize>`. |
| [`src/gui/manager.rs`](../src/gui/manager.rs) | Re-export `redact_config_input`; add `RUN_HISTORY_FILENAME`, `RunHistoryPayload`, `RunHistoryPersistence`; add `stopped_by_user: Arc<AtomicBool>` to `ActiveRunState`; record `TelemetryPhase::Stopped` on user stop; extend `CompletedRunSummary` with `request_mode`, `has_stats`, `configured_duration_secs`; implement `load_default()`, `load_from_dir()`, `load_from_dir_with_cap()`, `history_file_path()`, `record_completed_run()`, `delete_run()`, `clear_history()` with `write_lock -> inner` lock order and `spawn_blocking` atomic `0600` writes. |
| [`src/gui/interactive.rs`](../src/gui/interactive.rs) | Wire authenticated `DELETE /api/runs/{id}`, `DELETE /api/runs`, `DELETE /api/presets/recent/{id}`, and `DELETE /api/presets/recent` inside `build_interactive_router()`. |
| [`src/gui/api.rs`](../src/gui/api.rs) | Add optional `presets: Option<Arc<PresetStore>>` and `run_history: Option<Arc<RunManager>>` to `AppState`; expose read-only `GET /api/runs`, `GET /api/runs/{id}`, redacted `GET /api/presets`, and `?run_id=` support on `/api/export/{json,csv,pdf}` in `build_router()`. |
| [`src/gui/server.rs`](../src/gui/server.rs) | Preserve `start_gui_server()` signature and add `start_gui_server_with_stores(...)`. |
| [`src/main.rs`](../src/main.rs) | Use `RunManager::load_default()?` in `run_ui_serve()`; attach best-effort `PresetStore` + `RunManager` in `run_cli_benchmark()` (`--gui`) and call `record_completed_run()` on completion. |
| [`src/desktop/mod.rs`](../src/desktop/mod.rs) | Use `RunManager::load_default()?` in `run_desktop_app()`. |

### Phase 2 — History & Configurations Workspace Screen & Clear View

| File | Planned Changes |
| :--- | :--- |
| [`src/gui/assets/index.html`](../src/gui/assets/index.html) | Add `#nav-history-configs` + `#nav-history-count` to `#workspace-nav`; add `#clear-view-btn` to `.kpi-toolbar`; remove inline `#run-history-panel` from `<main class="dashboard-main">`; add `<section id="history-configs-view" hidden>` with **Completed Runs & Statuses** (`#tab-history-runs`, `#history-panel-runs`, `#history-run-search`, `#history-status-filter`, `#history-clear-runs-btn`, `#history-clear-runs-confirm`, `#run-compare-panel`, `#history-runs-table-body`) and **Previous Configurations** (`#tab-history-configs`, `#history-panel-configs`, `#history-config-search`, `#history-config-kind-filter`, `#history-clear-recent-btn`, `#history-clear-recent-confirm`, `#history-save-preset-panel`, `#history-configs-table-body`). |
| [`src/gui/assets/styles.css`](../src/gui/assets/styles.css) | Add styles for `.history-configs-view`, `.history-toolbar`, `.history-filters`, `.badge-stopped`, `.inline-confirm-row`, `.history-row-confirm`, `.config-kind-badge`, responsive `.table-history` / `.table-configs` card/stacking rules, and `.kpi-toolbar` spacing with `#clear-view-btn` in light & dark themes. |
| [`src/gui/assets/app.js`](../src/gui/assets/app.js) | Extend `state` and `els` for `"history"` view, sub-tabs, filters, inline confirmations, and save-recent form; update `setWorkspaceView()` and `boot()` (showing `#workspace-nav` for both `interactive` and `cli` `--gui` modes while gating mutating controls to `interactive`); implement `renderHistoryRunsTable()`, `renderHistoryConfigsTable()`, `deleteCompletedRun()`, `clearAllRunHistory()`, `deleteConfigurationEntry()`, `clearAllRecentConfigs()`, `promoteRecentToPreset()`, and `clearMonitorView()`; sync `#clear-view-btn` disabled state in `syncRunButtonsForPhase()`; sanitize displayed config URLs and handle `viewingRunId` / `compareIds` cleanup on deletion. |

### Phase 3 — Automated Tests & Documentation

| File | Planned Changes |
| :--- | :--- |
| [`tests/presets_test.rs`](../tests/presets_test.rs) | Test `delete_recent()` (returns `false` when missing, leaves `SavedPreset`s untouched, persists `0600`), `clear_recent()` (removes all recents, keeps presets intact), and `list_redacted()` (redacts sensitive headers and URL userinfo). |
| [`tests/run_manager_test.rs`](../tests/run_manager_test.rs) | Test `RunManager::load_from_dir` persistence across reload for `Completed`, `Stopped`, and `Failed` runs; oldest-first eviction at cap; corrupt `run_history.json` backup recovery; secret redaction on disk; per-run JSON/CSV/PDF exports after restart; `DELETE /api/runs/{id}`, `DELETE /api/runs`, `DELETE /api/presets/recent/{id}`, `DELETE /api/presets/recent` (auth `401`, `404` on unknown ID, `200` on success, `SavedPreset` preservation); and active-run isolation (deleting/clearing history while a run is active leaves the active run running and completes normally). |
| [`tests/gui_test.rs`](../tests/gui_test.rs) | Assert new HTML IDs (`nav-history-configs`, `history-configs-view`, `clear-view-btn`, `history-clear-runs-btn`, `history-clear-recent-btn`), CSS classes, JS endpoints (`/api/presets/recent`, `clearMonitorView`), zero `http://`/`https://` offline invariant, and CLI `--gui` read-only `/api/runs`, `/api/presets` (redacted), and `?run_id=` export routes. |
| [`README.md`](../README.md) | Document the **History & Configurations** workspace screen, persistent `run_history.json` alongside `presets.json`, per-run exports after restart, individual/bulk delete controls, and **Clear View** on Live Monitor. |

---

## 4. Verification & Testing Strategy

1. **Targeted & Feature-Matrix Automated Tests:**
   - `cargo test --test presets_test`
   - `cargo test --test run_manager_test`
   - `cargo test --test gui_test`
   - `cargo test --no-default-features` *(verifies headless CLI build & tests)*
   - `cargo test --no-default-features --features gui` *(verifies web-only GUI build without desktop)*
   - `cargo test` *(full regression suite)*
2. **Interactive Manual Verification (`--desktop`, `--ui-serve`, `--gui --gui-keep-alive`):**
   - Run benchmarks to completion, stop one mid-run (`Stop Run`), and trigger a failed run against an unreachable port; verify `Completed`, `Stopped`, and `Failed` badges and metrics in **History & Configurations**.
   - Restart the app/server and verify all prior runs, statuses, and configs reload from `run_history.json` and `presets.json`, and export **JSON**, **CSV**, and **PDF** for restored runs.
   - Verify individual delete and inline-confirmed bulk clear for runs and recent configs (confirming `SavedPreset`s remain intact, `#preset-select` / `#studio-preset-select` stay synchronized, and deleting while a run is active never interrupts it).
   - Verify **Clear View** on Live Monitor resets KPIs, charts, summary, and tables to idle without deleting history or configs.
   - Verify keyboard navigation (`Tab`, arrow keys on sub-tabs, inline confirmation focus) and light/dark themes at `1360×880` and `1024×680`.

---

## 5. Rollout Checklist

- [x] **Phase 1:** Implement `TelemetryPhase::Stopped`, atomic `run_history.json` persistence in `RunManager`, `PresetStore::{delete_recent, clear_recent, list_redacted}`, interactive `DELETE` routes, and read-only `--gui` history/presets support.
- [x] **Phase 2:** Build the **History & Configurations** workspace screen (`Completed Runs & Statuses` + `Previous Configurations`), inline delete/clear confirmations, per-run exports, dropdown sync, and Live Monitor **Clear View** button.
- [x] **Phase 3:** Add unit and HTTP integration tests across `tests/presets_test.rs`, `tests/run_manager_test.rs`, and `tests/gui_test.rs`, update `README.md`, and run full verification across feature flags and themes.
