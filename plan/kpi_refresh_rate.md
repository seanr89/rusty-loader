# Implementation Plan: Configurable KPI Refresh Rate (Live / 5s / 10s)

- **Tracking Issue:** [seanr89/rusty-loader#18](https://github.com/seanr89/rusty-loader/issues/18)
- **Branch:** `feat/kpi-refresh-rate` (branched from `main` at `88fc4b5`)
- **Scope:** Embedded live monitoring dashboard (`--gui`), interactive web workbench (`--ui-serve`), and macOS desktop UI (`--desktop`) — client-side presentation layer (`src/gui/assets/`), tests (`tests/gui_test.rs`), and docs (`README.md`)

---

## 1. Context & Current Baseline

1. **Backend Telemetry Cadence (`src/metrics/snapshot.rs`):**
   - `TelemetryHub` emits `TelemetrySnapshot` payloads every `DEFAULT_SNAPSHOT_INTERVAL` (`250ms`, 4 ticks/sec) over SSE (`GET /api/stream`).
   - Each snapshot contains `elapsed_secs`, `timestamp_ms`, `total_requests`, `window_rps`, `avg_rps`, and `window_latency_ms` (`p50`, `p90`, `p95`, `p99`, `max`).
2. **KPI Card Rendering (`src/gui/assets/index.html`, `src/gui/assets/app.js`):**
   - `appendSnapshot(snap)` (`app.js:969`) invokes `updateKpisFromSnapshot(snap)` (`app.js:743`) on every `250ms` SSE event.
   - `updateKpisFromSnapshot(snap)` immediately overwrites both cards targeted by issue #18:
     - **Live Throughput** (`#kpi-window-rps`, `#kpi-avg-rps`)
     - **Window Latency (p50 / p95 / p99)** (`#kpi-latency-summary`, `#kpi-latency-max`)
   - At 4 updates per second, these two numeric readouts flicker rapidly and are hard to read at a glance during an active benchmark run.
3. **Hard Guardrails (`tests/gui_test.rs`):**
   - All served assets (`/`, `/assets/styles.css`, `/assets/app.js`) must remain 100% offline with zero `http://` or `https://` URLs (`test_gui_static_assets_and_meta_header_redaction`).
   - Worker hot paths, `TelemetryHub` 250 ms snapshot resolution, live charts, and JSON/CSV/PDF exports must remain completely untouched, and `--no-default-features` headless builds must stay unaffected.

---

## 2. Design & UX Decisions

### 1. Refresh Cadence Options & Persistence
| Option | Value (`ms`) | Label | Behavior |
| :--- | :--- | :--- | :--- |
| **Live** | `0` | `Live` | Updates on every incoming telemetry snapshot (`250ms`), matching current behavior. |
| **5s (Default)** | `5000` | `5s` | Updates every 5 seconds after rendering the first sample of a run; eliminates 4 Hz flicker by default. |
| **10s** | `10000` | `10s` | Updates every 10 seconds after rendering the first sample of a run. |

- **Persistence:** Store the selected integer string (`"0"`, `"5000"`, or `"10000"`) in `localStorage` under `KPI_REFRESH_STORAGE_KEY = "kpi-refresh-interval-ms"` (wrapped in `try/catch` mirroring `STORAGE_KEY = "color-scheme"`). Unknown or missing values default to `5000`.
- **Cross-Tab Sync:** Listen for `window.addEventListener("storage", ...)` on `KPI_REFRESH_STORAGE_KEY` (and `event.key === null`) so multiple open tabs stay synchronized.

### 2. Placement & Accessible Semantic Markup
- **Toolbar Placement:** Add a compact `.kpi-toolbar` row directly above `<section class="kpi-grid">` inside `<main class="dashboard-main">` rather than crowding `.topbar-controls` (which already contains the view switcher, progress cluster, and action buttons down to `1024px` desktop width).
- **Native Segmented Radio Group:**
  - Use a native `<fieldset class="kpi-refresh-control">` with a visible label (`<legend>` or associated label) and three native `<input type="radio" name="kpi-refresh-rate">` + explicit `<label for="...">` pairs styled as segmented pills matching `.view-switcher` / `.view-switch-btn`.
  - Native radios provide built-in arrow-key navigation, single-Tab-stop focus behavior, screen-reader checked announcements, and full click target area without custom ARIA keydown boilerplate.
  - Ensure interactive targets meet `>= 24x24` CSS px (`min-block-size: 28px`, `min-inline-size: 40px`) and style `:focus-visible` with a high-contrast `outline` + `outline-offset` across both light and dark themes (`light-dark(...)` tokens).
- **Per-Card Cadence Pill:** Add a subtle cadence badge inside the `<header class="kpi-label">` of the two affected cards (`#kpi-throughput-cadence` and `#kpi-latency-cadence`, displaying `Live`, `5s`, or `10s`) so users can immediately distinguish which two cards obey the cadence setting.
- **Screen-Reader Announcements:** Announce user cadence changes politely via the existing centralized `#form-live-announcer` (`aria-live="polite"`), e.g., `"KPI refresh cadence set to 5 seconds."` Do **not** attach `aria-live` directly to the KPI numeric elements to avoid speech spam.

### 3. Metric Semantics & Throttling State Machine

```mermaid
flowchart TD
    Tick["Incoming TelemetrySnapshot (250ms)"] --> NonCadenced["Update non-cadenced KPIs immediately<br/>(Active VUs, Total Reqs, Success/Error, Transfer Rate, Timer, Progress)"]
    Tick --> Gate{"forceFlush OR<br/>interval == 0 (Live) OR<br/>!hasRenderedFirstSample OR<br/>elapsedDelta >= intervalMs?"}
    Gate -- "No" --> Hold["Keep Live Throughput & Window Latency values steady"]
    Gate -- "Yes" --> Compute["Compute throughput:<br/>Live -> snap.window_rps<br/>5s/10s -> deltaReqs / deltaSecs (fallback snap.window_rps)<br/>Latency -> snap.window_latency_ms (exact HDR percentiles)"]
    Compute --> Render["Update #kpi-window-rps, #kpi-avg-rps,<br/>#kpi-latency-summary, #kpi-latency-max<br/>Record lastCadencedKpiSnap & elapsedMs"]
```

- **Clock Source:** Compare `snap.elapsed_secs * 1000` (falling back to `snap.timestamp_ms`) against `state.lastCadencedKpiElapsedMs` rather than `Date.now()`. Snapshot `elapsed_secs` is monotonic within a run, immune to wall-clock adjustments, and deterministic under testing. Use a small tolerance (`>= state.kpiRefreshIntervalMs - 20`) or exact `>=` so `250ms` ticks landing at `5.0s` / `10.0s` trigger cleanly without skipping a tick due to floating-point rounding (e.g., `4999.98ms`).
- **Statistical Accuracy (No Percentile Averaging):**
  - Never average `p50` / `p95` / `p99` values across snapshots (averaging quantiles is mathematically invalid).
  - For **Live (`0ms`)**: Render `snap.window_rps`, `snap.avg_rps`, and `snap.window_latency_ms` directly on every tick (identical to current behavior).
  - For **5s / 10s**:
    - **Live Throughput (`#kpi-window-rps`):** Compute exact interval throughput `(snap.total_requests - prev.total_requests) / (snap.elapsed_secs - prev.elapsed_secs)` when a previous cadenced snapshot from the same run exists and `deltaSecs > 0`, falling back to `snap.window_rps` on the initial sample or manual cadence switch. Update `#kpi-avg-rps` with `Avg: ${snap.avg_rps.toFixed(1)} req/s`.
    - **Window Latency (`#kpi-latency-summary`, `#kpi-latency-max`):** Render the boundary snapshot's exact `snap.window_latency_ms` (`p50 / p95 / p99 ms` and `Window Max: ... ms`).

### 4. Flush & Lifecycle Matrix
| Lifecycle Event | Handler in `src/gui/assets/app.js` | Required Behavior |
| :--- | :--- | :--- |
| Initial snapshot of a new run | `appendSnapshot(snap)` | Render both cards immediately (`!state.hasRenderedCadencedKpiSample`) so cards never sit at `0.0` for 5–10s. |
| Subsequent live 250 ms snapshots | `appendSnapshot(snap)` | Gate updates to the two cards on `elapsedDelta >= kpiRefreshIntervalMs` (or always update when `Live` / `0`). |
| User changes cadence (`Live` / `5s` / `10s`) | `setKpiRefreshIntervalMs(ms)` | Save to `localStorage`, update cadence badges + announcer, and immediately flush the latest snapshot from `state.snapshots` (preserving `Final Avg:` text if `state.completed` is true). |
| Bulk history load / reconnect | `mergeSnapshots(incoming)` | Force-flush the latest snapshot immediately (`updateKpisFromSnapshot(latest, { forceCadenced: true })`). |
| Run completes or stops | `applyFinalStats(stats)` | Force-flush latest snapshot latency/window values (falling back to `stats.latencies` if no snapshots exist) and always write `Final Avg: ... req/s` immediately. |
| Run reset / new run starts | `resetTelemetryDisplay()` | Reset `hasRenderedCadencedKpiSample = false`, `lastCadencedKpiElapsedMs = null`, `lastCadencedKpiSnap = null`. |
| Inspect archived run / Return to Live | `inspectHistoricalRun()` / `returnToLiveView()` | Both call `resetTelemetryDisplay()` then `mergeSnapshots()` + `applyFinalStats()`, so archived and live views flush immediately. |

---

## 3. File-by-File Implementation Plan

### 1. `src/gui/assets/index.html`
- Directly above `<section class="kpi-grid" aria-label="Key Performance Indicators">` (around line 384), add a `.kpi-toolbar` containing:
  - A `<fieldset class="kpi-refresh-control" id="kpi-refresh-control">` with `<legend class="kpi-refresh-legend">KPI Refresh</legend>` (or visually compact inline legend/label) and three radio options inside `.kpi-refresh-group`:
    - `<input type="radio" name="kpi-refresh-rate" id="kpi-refresh-live" value="0">` + `<label for="kpi-refresh-live">Live</label>`
    - `<input type="radio" name="kpi-refresh-rate" id="kpi-refresh-5s" value="5000" checked>` + `<label for="kpi-refresh-5s">5s</label>`
    - `<input type="radio" name="kpi-refresh-rate" id="kpi-refresh-10s" value="10000">` + `<label for="kpi-refresh-10s">10s</label>`
- Inside the **Live Throughput** card (`<header class="kpi-label">`) and **Window Latency (p50 / p95 / p99)** card (`<header class="kpi-label">`), add subtle cadence pill spans:
  - `<span class="kpi-cadence-pill" id="kpi-throughput-cadence" title="Display refresh cadence">5s</span>`
  - `<span class="kpi-cadence-pill" id="kpi-latency-cadence" title="Display refresh cadence">5s</span>`

### 2. `src/gui/assets/styles.css`
- Style `.kpi-toolbar` (flex row, right-aligned on desktop, wrapping cleanly on narrow viewports, small vertical margin matching `.dashboard-main` gap).
- Style `.kpi-refresh-control` and `.kpi-refresh-group` using existing design tokens (`--surface-card`, `--surface-elevated`, `--border-subtle`, `--brand-accent`, `--text-primary`, `--text-muted`) so both light and dark modes match `.view-switcher` seamlessly:
  - Visually hide the native radio circle with `.sr-only` (keeping the `<input>` in the accessibility tree and keyboard Tab/Arrow order).
  - Style `input:checked + label` with active pill background/text/border contrast (`>= 4.5:1`).
  - Style `input:focus-visible + label` with a crisp `2px solid var(--brand-accent)` outline and `outline-offset: 2px`.
  - Guarantee `min-block-size: 28px` and `min-inline-size: 40px` per option label.
- Update `.kpi-label` to `display: flex; align-items: center; justify-content: space-between; gap: 0.4rem;` and add `.kpi-cadence-pill` (compact monospace/uppercase pill with `--surface-elevated` background, `--border-subtle` border, and `--text-muted` text).

### 3. `src/gui/assets/app.js`
- **Constants & State:**
  - Add `KPI_REFRESH_STORAGE_KEY = "kpi-refresh-interval-ms"`, `DEFAULT_KPI_REFRESH_MS = 5000`, and `VALID_KPI_REFRESH_MS = new Set([0, 5000, 10000])`.
  - Extend `state` with:
    - `kpiRefreshIntervalMs: DEFAULT_KPI_REFRESH_MS`
    - `hasRenderedCadencedKpiSample: false`
    - `lastCadencedKpiElapsedMs: null`
    - `lastCadencedKpiSnap: null`
  - Extend `els` with:
    - `kpiRefreshRadios: Array.from(document.querySelectorAll('input[name="kpi-refresh-rate"]'))`
    - `kpiThroughputCadence: document.getElementById("kpi-throughput-cadence")`
    - `kpiLatencyCadence: document.getElementById("kpi-latency-cadence")`
- **Storage & Control Initialization:**
  - Add helpers `readStoredKpiRefreshMs()`, `writeStoredKpiRefreshMs(ms)`, `formatKpiCadenceLabel(ms)` (`"Live"`, `"5s"`, `"10s"`), `syncKpiRefreshUi()`, and `setKpiRefreshIntervalMs(ms, { persist, announce })`.
  - Add `initKpiRefreshControls()` and invoke it inside `boot()` alongside `initThemeControls()` and `initButtons()`.
  - Sync across tabs in `window.addEventListener("storage", ...)`.
- **Scoped Throttling in `updateKpisFromSnapshot(snap, options = {})`:**
  - Extract a dedicated helper `updateCadencedKpis(snap, force = false)` called from `updateKpisFromSnapshot(snap, options)`.
  - Inside `updateCadencedKpis(snap, force)`:
    - Determine `snapElapsedMs = Number.isFinite(snap.elapsed_secs) ? snap.elapsed_secs * 1000 : Number(snap.timestamp_ms || 0)`.
    - Determine `shouldUpdate = force || state.kpiRefreshIntervalMs === 0 || !state.hasRenderedCadencedKpiSample || state.lastCadencedKpiElapsedMs === null || (snapElapsedMs - state.lastCadencedKpiElapsedMs) >= (state.kpiRefreshIntervalMs - 20)`.
    - If `!shouldUpdate`, return early without touching `#kpi-window-rps`, `#kpi-avg-rps`, `#kpi-latency-summary`, or `#kpi-latency-max`.
    - Compute displayed throughput:
      - If `state.kpiRefreshIntervalMs > 0` and `!force` and `state.lastCadencedKpiSnap` exists and `snap.elapsed_secs > state.lastCadencedKpiSnap.elapsed_secs` and `snap.total_requests >= state.lastCadencedKpiSnap.total_requests`:
        `displayRps = (snap.total_requests - state.lastCadencedKpiSnap.total_requests) / (snap.elapsed_secs - state.lastCadencedKpiSnap.elapsed_secs)`
      - Otherwise `displayRps = snap.window_rps`.
    - Update `#kpi-window-rps`, `#kpi-avg-rps` (preserving `Final Avg:` if `state.completed` and `state.finalStats` is set), `#kpi-latency-summary`, and `#kpi-latency-max`.
    - Update `state.hasRenderedCadencedKpiSample = true`, `state.lastCadencedKpiElapsedMs = snapElapsedMs`, and `state.lastCadencedKpiSnap = snap`.
- **Lifecycle Hooks:**
  - `resetTelemetryDisplay()`: reset `hasRenderedCadencedKpiSample = false`, `lastCadencedKpiElapsedMs = null`, `lastCadencedKpiSnap = null`.
  - `mergeSnapshots(incoming)`: call `updateKpisFromSnapshot(latest, { forceCadenced: true })`.
  - `appendSnapshot(snap)`: call `updateKpisFromSnapshot(snap, { forceCadenced: false })`.
  - `applyFinalStats(stats)`: flush the latest snapshot via `updateCadencedKpis(latest, true)` (or populate latency from `stats.latencies` if `state.snapshots` is empty), then set `#kpi-avg-rps` to `Final Avg: ${stats.requests_per_sec.toFixed(1)} req/s` so completion always reflects exact final state immediately.

### 4. `tests/gui_test.rs` & `README.md`
- Extend `test_gui_static_assets_and_meta_header_redaction` in `tests/gui_test.rs` to assert:
  - HTML includes `name="kpi-refresh-rate"`, `id="kpi-refresh-live"`, `id="kpi-refresh-5s"`, `id="kpi-refresh-10s"`, `id="kpi-throughput-cadence"`, and `id="kpi-latency-cadence"`.
  - JS includes `kpi-refresh-interval-ms` and `initKpiRefreshControls`.
  - Offline invariant (`!contains("http://")` and `!contains("https://")`) continues to pass across HTML, CSS, and JS.
- Update `README.md` under the GUI / Desktop Monitoring section to document the `Live / 5s / 10s` KPI refresh cadence control for Live Throughput and Window Latency.

---

## 4. Verification & Testing Strategy

1. **Automated Rust Tests:**
   - `cargo test --test gui_test` — confirms served assets, markup presence, offline invariant, SSE stream, and endpoints pass.
   - `cargo test --no-default-features` — confirms headless CLI build compiles and passes cleanly.
   - `cargo test` — confirms full regression suite passes.
2. **Live Interactive UI Verification (`--ui-serve` and `--desktop`):**
   - Start a 15–20 second run against a local endpoint.
   - Verify default cadence is `5s`: first tick displays non-zero values immediately, subsequent values hold steady for 5s intervals while Total Requests, Active VUs, elapsed timer, and live charts update every `250ms`.
   - Switch to `10s` mid-run: confirm immediate card flush, badge updates to `10s`, and subsequent updates occur every 10s.
   - Switch to `Live` mid-run: confirm immediate card flush and smooth 250ms updates.
   - Reload browser: confirm selected cadence persists via `localStorage`.
   - Stop/complete run and inspect an archived run from Session Run History, then click **Return to Live**: confirm immediate flush with `Final Avg:` and zero stale values.
   - Export JSON, CSV, and PDF: confirm full `250ms` time-series resolution is preserved in all exports.
   - Verify keyboard navigation (`Tab` + Arrow keys), `:focus-visible` outlines, and light/dark theme contrast.

---

## 5. Rollout Checklist

- [x] Phase 1: Add `.kpi-toolbar` segmented radio control and card cadence badges in `src/gui/assets/index.html` and `src/gui/assets/styles.css`.
- [x] Phase 2: Implement `localStorage` persistence, cross-tab sync, and scoped cadence throttling/flushing in `src/gui/assets/app.js`.
- [x] Phase 3: Add static asset assertions in `tests/gui_test.rs`, update `README.md`, and run automated + live UI verification in light and dark themes.
