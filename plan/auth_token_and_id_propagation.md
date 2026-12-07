# Implementation Plan: Dynamic Access Token Acquisition & Cross-Request ID Propagation

- **Tracking Issue:** [seanr89/rusty-loader#25](https://github.com/seanr89/rusty-loader/issues/25)
- **Branch:** `feat/auth-token-and-id-propagation` (branched from `main` at `441e098` / `v1.0.0`)
- **Scope:** Dynamic access token provider & single-flight refresh runtime (`src/auth.rs`, `src/config.rs`, `src/cli.rs`, `src/client.rs`, `src/engine/mod.rs`, `src/engine/worker.rs`), scoped pre-run setup phases & enhanced ID extractors (`src/scenario/mod.rs`, `src/scenario/config.rs`, `src/scenario/extract.rs`, `src/scenario/validate.rs`, `src/scenario/dry_run.rs`), telemetry & secret redaction (`src/metrics/stats.rs`, `src/presets.rs`, `src/gui/api.rs`, `src/reporter/json.rs`, `src/reporter/export.rs`), interactive UI & test endpoint (`src/gui/interactive.rs`, `src/gui/assets/index.html`, `src/gui/assets/styles.css`, `src/gui/assets/app.js`), tests (`tests/auth_and_setup_test.rs`, `tests/gui_test.rs`, `tests/presets_test.rs`, `tests/cli_parsing_test.rs`, `tests/run_manager_test.rs`), and documentation (`README.md`).

---

## 1. Context & Current Baseline

Issue #15 introduced the ordered multi-step API sequence engine in `src/scenario/`, providing:
- `ScenarioConfigInput` and `ApiStepInput` (`src/scenario/config.rs`)
- `StepExtractorInput` supporting `JsonPath`, `Header`, `Cookie`, and `StatusCode` (`src/scenario/extract.rs`)
- `TemplateString` `{{variable}}` interpolation (`src/scenario/template.rs`)
- Static dependency/lineage review (`src/scenario/validate.rs`)
- Redacted 1-VU dry-run traces via `execute_dry_run()` (`src/scenario/dry_run.rs`)

However, inspecting the current codebase reveals six key gaps for authenticated load tests and multi-request ID propagation processes:

1. **No Token Acquisition or Dynamic Interpolation in Single-Request Mode (`src/config.rs`, `src/engine/worker.rs:63-112`):**
   - `RequestMode::Single` constructs a static `reqwest::Request` from fixed URL, headers, and body. Load-testing an authenticated endpoint requires manually obtaining and pasting a static `Authorization: Bearer ...` token, and setup variables (`{{id}}`) cannot be interpolated into Single-Request runs.
2. **Per-Iteration Variable Reset Hammers Auth Endpoints (`src/engine/worker.rs:155`):**
   - `Worker::run_scenario()` calls `vars.clear()` at the start of every iteration and reloads only static `initial_variables`. Placing `POST /oauth/token` or `POST /auth/login` as Step #1 forces every VU to re-authenticate on **every iteration**, skewing target latency/RPS metrics and triggering IdP rate limits.
3. **No Token Expiry or Mid-Run Refresh:**
   - Long-running benchmarks against short-lived JWT/OAuth2 access tokens start failing with `401 Unauthorized` once the token expires, with no proactive TTL refresh or coalesced `401` retry.
4. **`default_headers` Validation Friction (`src/scenario/validate.rs:367-375`):**
   - Putting `Authorization: Bearer {{access_token}}` in `scenario.default_headers` fails static validation on Step #1 (the login/token request) because Step #1 inherits `default_headers` before `access_token` is produced.
5. **No Setup / Seed Phase or Cross-Iteration ID Propagation:**
   - There is no `run_setup` phase (run once before workers spawn) or `vu_setup` phase (run once per VU, preserved across iterations) to create or fetch parent resource IDs (e.g., `POST /v1/projects` -> `project_id`) and pass them down through subsequent Single-Request or Sequence iterations without recreating them every loop.
6. **Limited ID Extraction Patterns (`src/scenario/config.rs:132`, `src/scenario/extract.rs`):**
   - `ExtractorSource` handles whole-field `JsonPath`, full `Header`, `Cookie`, and `StatusCode`, but cannot extract an ID embedded inside a header or body (e.g., `Location: /api/v1/orders/ord_98765`) via regex capture groups, nor distribute a list of returned IDs (`$.items[*].id`) across VUs/iterations.

---

## 2. Architecture & Design Decisions

### A. Crate Dependencies (`Cargo.toml`)

- Promote `regex = "1.13"` and `url = "2.5"` to direct `[dependencies]` in `Cargo.toml`. Both are already present in `Cargo.lock` as transitive dependencies of `reqwest` and `wiremock`, adding zero new supply-chain crates and compiling cleanly under `--no-default-features`.
- Compile all user-supplied regex patterns at validation/compile time with `regex::RegexBuilder::new(&pattern).size_limit(1 << 20).build()` so pattern matching is guaranteed linear-time with bounded memory.

### B. First-Class Access Token Provider & Single-Flight `TokenManager` (`src/auth.rs`)

Define an explicit authentication provider contract that works uniformly across both `RequestMode::Single` and `RequestMode::Sequence`:

```rust
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthBodyMode {
    #[default]
    None,
    RawJson,
    FormUrlEncoded,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthFormField {
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub sensitive: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthScope {
    #[default]
    RunShared,
    PerVu,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TokenInjection {
    BearerHeader,
    CustomHeader {
        header_name: String,
        #[serde(default)]
        prefix: String,
    },
    QueryParam {
        param_name: String,
    },
    VariableOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenExpiryPolicy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in_path: Option<String>, // e.g. "$.expires_in" (seconds)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_ttl: Option<String>,       // e.g. "5m"
    #[serde(default = "default_refresh_margin")]
    pub refresh_margin: String,          // default "30s" (clamped to ttl / 2 when ttl <= 2 * margin)
    #[serde(default = "default_true")]
    pub refresh_on_401: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthConfigInput {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_post_method")]
    pub method: HttpMethod,
    pub url: String, // absolute or relative to scenario.base_url / target origin
    #[serde(default)]
    pub headers: Vec<HeaderEntry>,
    #[serde(default)]
    pub body_mode: AuthBodyMode,
    #[serde(default)]
    pub form_fields: Vec<AuthFormField>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub body_file: Option<PathBuf>,
    #[serde(default = "default_token_extractor_source")]
    pub token_source: ExtractorSource, // default JsonPath { path: "$.access_token" }
    #[serde(default = "default_token_var_name")]
    pub variable_name: String,         // default "access_token"
    #[serde(default)]
    pub injection: TokenInjection,     // default BearerHeader
    #[serde(default)]
    pub scope: AuthScope,              // default RunShared
    #[serde(default)]
    pub expiry: TokenExpiryPolicy,
    #[serde(default)]
    pub timeout: Option<String>,
}
```

#### Dedicated Auth HTTP Client & Low-Contention Single-Flight `TokenSlot`

- **Isolated `auth_client: reqwest::Client`:** `build_client()` in `src/client.rs:148` attaches `config.headers` globally in Single-Request mode. To ensure target request headers never leak to an external IdP/OAuth host—and auth calls never contend with target `PoolCapConnectorLayer` connection caps—`TokenManager` uses a dedicated `auth_client` built without target `default_headers`.
- **Generation-Tracked `TokenSlot`:**
  - `current: std::sync::RwLock<Option<Arc<AcquiredToken>>>` stores:
    - `raw_token: String`
    - `prebuilt_header: Option<(HeaderName, HeaderValue)>` (pre-built once on token acquisition to eliminate per-request header parsing)
    - `generation: u64`
    - `acquired_at: Instant`
    - `refresh_at: Option<Instant>`
    - `expires_at: Option<Instant>`
  - `refresh_mutex: tokio::sync::Mutex<Option<Instant>>` coordinates single-flight refreshes with `AUTH_401_REFRESH_COOLDOWN = Duration::from_secs(1)`.
  - **Hot Path (`get_valid_token`):** Acquires non-async `current.read()`. If `refresh_at` is `None` or in the future, clones `Arc<AcquiredToken>` immediately with zero async locking or per-request allocations. When `Instant::now() >= refresh_at`, acquires `refresh_mutex.lock().await`, double-checks `current.read()` (so queued VUs reuse the newly refreshed token), and executes one refresh request.
  - **`401` Recovery Path (`refresh_after_unauthorized(seen_generation)`):** Acquires `refresh_mutex.lock().await`; if `current_gen > seen_generation`, returns the already-refreshed `Arc<AcquiredToken>` without calling the IdP. Otherwise, checks `AUTH_401_REFRESH_COOLDOWN` (`1s`), fetches a new token at `generation + 1`, and permits at most **1** retry per target request.

```mermaid
flowchart TD
    Req["Worker Target Request"] --> Read["current.read() (Sync RwLock)"]
    Read -->|"Valid & before refresh_at"| CloneArc["Clone Arc<AcquiredToken> (Zero async lock)"]
    Read -->|"Expired / past refresh_at"| LockTTL["Acquire refresh_mutex.lock().await"]
    LockTTL --> DoubleCheck{"Still expired?"}
    DoubleCheck -->|"No (already refreshed)"| CloneArc
    DoubleCheck -->|"Yes"| Fetch["Dedicated auth_client -> POST /oauth/token"]
    Fetch --> Store["Increment generation, pre-build HeaderValue, update current"]
    Store --> CloneArc

    CloneArc --> Send["Execute target request with token"]
    Send -->|"HTTP 401 & refresh_on_401 && retry==0"| Lock401["refresh_after_unauthorized(seen_gen)"]
    Lock401 --> GenCheck{"current.generation > seen_gen?"}
    GenCheck -->|"Yes (coalesced)"| RetryOnce["Retry target request once"]
    GenCheck -->|"No & cooldown elapsed"| Fetch401["Single-flight refresh -> gen + 1"]
    Fetch401 --> RetryOnce
```

### C. Scoped Setup Lifecycle & Cross-Request ID Propagation (`src/scenario/`, `src/engine/`)

Extend `ApiStepInput`, `ScenarioConfigInput`, and `BenchmarkConfigInput` to support scoped setup steps and per-step auth control cleanly:

- Add `StepLifecyclePhase` (`#[default] Iteration`, `RunSetup`, `VuSetup`) and `#[serde(default = "default_true")] pub use_auth: bool` to `ApiStepInput`.
- Add `#[serde(default, skip_serializing_if = "Option::is_none")] pub auth: Option<AuthConfigInput>` and `#[serde(default, skip_serializing_if = "Vec::is_empty")] pub setup_steps: Vec<ApiStepInput>` to **both** `BenchmarkConfigInput` and `ScenarioConfigInput`.
- Update `parse_scenario_json()` (`src/scenario/mod.rs`) to normalize bare scenario `auth` / `setup_steps` fields into `BenchmarkConfigInput` transparently so both bare scenario JSON files and full config envelopes work identically. Entries in `setup_steps` default their lifecycle phase to `RunSetup` unless explicitly set to `VuSetup`.

#### Scoped Execution Lifecycle

```mermaid
flowchart LR
    Init["1. initial_variables"] --> RunAuth["2. RunShared Auth<br/>(TestController pre-run)"]
    RunAuth --> RunSetup["3. RunSetup Steps<br/>(Once before workers spawn;<br/>fail-fast on AbortIteration)"]
    RunSetup --> Spawn["4. Spawn Workers (0..concurrency)"]
    Spawn --> VuAuth["5. PerVu Auth (if scope == PerVu)<br/>+ VuSetup Steps (once per VU)"]
    VuAuth --> Loop["6. Iteration Loop<br/>(clone vu_base_vars -> keep setup IDs)"]
    Loop -->|"Single Mode"| SingleExec["CompiledSingleTarget<br/>(fast static path OR template + auth + 401 retry)"]
    Loop -->|"Sequence Mode"| SeqExec["Iteration Steps 1..N<br/>(step.use_auth + pass extracted IDs downstream)"]
```

1. **`initial_variables`**: Static seed key/value pairs available to all phases.
2. **`RunShared` Auth Acquisition**: Runs in `TestController::run_with_spawn_timestamps()` **before** `start_time = Instant::now()` and **before** spawning workers; fails fast on error.
3. **`RunSetup` Steps**: Execute sequentially once in `TestController` before `start_time` / worker ramp-up, producing an immutable `Arc<RunSetupContext>` (`vars: HashMap<String, String>` + `list_pools: HashMap<String, SharedListPool>`). Fails fast if any step with `on_failure == AbortIteration` fails.
4. **`PerVu` Auth & `VuSetup` Steps**: Execute once at the top of `Worker::run()` for each worker (`vu_id`), producing `vu_base_vars: HashMap<String, String>` (which inherits `initial_variables` + `RunSetup` vars + `VuSetup` extracted IDs) and **persists across all iterations** (`iter_vars.clone_from(&vu_base_vars)` rather than wiping back to static `initial_variables`).
5. **Iteration Execution**:
   - **Single-Request Mode**: Introduce `CompiledSingleTarget` (`url_template`, `headers`, `body`, `is_static_fast_path`). Preserve the exact existing zero-allocation static `Worker::execute_once()` fast path when `is_static_fast_path && auth.is_none() && setup_steps.is_empty()`. Otherwise render `{{var}}` templates from `vu_base_vars` + `list_pools` + active `access_token` + `BuiltInVars` (`__vu_id`, `__iteration`, `__timestamp_ms`), inject the auth token (`BearerHeader`, `CustomHeader`, or `QueryParam`), and support a single `401` refresh-and-retry when enabled.
   - **Sequence Mode**: Execute `Iteration` steps `1..N`, passing extracted IDs (`order_id`, `cart_id`, etc.) forward via `iter_vars` across downstream steps and honoring per-step `step.use_auth` (allowing public/unauthenticated steps to opt out cleanly without `default_headers` circular dependency failures).

### D. Enhanced Extractors (`Regex` & `JsonList`) (`src/scenario/extract.rs`, `src/scenario/config.rs`)

- Add `#[serde(default, skip_serializing_if = "Option::is_none")] pub fallback: Option<String>` on `StepExtractorInput` (used when extraction misses and `required == false`).
- Extend `ExtractorSource`:
  - `Regex { target: RegexExtractTarget, pattern: String, #[serde(default = "default_capture_group")] group: usize }`:
    - `RegexExtractTarget`: `Body | Header { name: String } | JsonPath { path: String }`
    - `group` defaults to `1` (`0` captures the full match); enables extracting IDs from headers such as `Location: /v1/orders/(ord_[a-zA-Z0-9]+)` or semi-structured responses.
  - `JsonList { path: String, #[serde(default)] select: ListSelectionMode }`:
    - Supports `[*]` wildcard array traversal (`PathSegment::Wildcard` in `JsonListPathExpr`, e.g. `$.data.items[*].id`).
    - `ListSelectionMode`: `First | Index { index: usize } | ByVuId | RoundRobin | Random`.
    - Allows a `RunSetup` or `Iteration` call returning an array of IDs to fan out across VUs and iterations cleanly (`SharedListPool` with `AtomicUsize` cursor for `RoundRobin`).

### E. Static Lineage Validation, `--review`, `--dry-run` & CLI Flags

- **Cross-Phase Lineage (`src/config.rs`, `src/scenario/validate.rs`):**
  - Extend `validate_input_with_review()` and `validate_scenario()` to validate `auth`, `setup_steps`, regex syntax + capture-group bounds, `JsonList` paths, and ordered variable availability across:
    `initial_variables -> auth (variable_name) -> RunSetup -> VuSetup -> Iteration / Single target`.
  - Report out-of-order references, unused extracted IDs, and disabled producer steps across phases in `ScenarioReviewReport` (also enabled for Single-Request mode when `auth` or `setup_steps` are configured).
- **CLI Flags (`src/cli.rs`):**
  - Add ergonomic CLI flags for Single-Request and Sequence runs without requiring a JSON config envelope:
    - `--auth-url <URL>`
    - `--auth-method <METHOD>` (default `POST`)
    - `--auth-header <NAME:VALUE>` (repeatable)
    - `--auth-body <BODY_OR_@FILE>`
    - `--auth-form <KEY=VALUE>` (repeatable)
    - `--auth-json-path <JSONPATH>` (default `$.access_token`)
    - `--auth-expires-in-path <JSONPATH>`
    - `--auth-scope <shared|per-vu>` (default `shared`)
    - `--auth-header-name <NAME>` / `--auth-prefix <PREFIX>`
  - Enable `--review` and `--dry-run` in `src/main.rs` for Single-Request configs whenever `auth` or `setup_steps` are present.
- **Dry-Run Trace (`src/scenario/dry_run.rs`):**
  - Tag `DryRunStepTrace` with `#[serde(default)] pub phase: DryRunPhase` (`Auth | RunSetup | VuSetup | Iteration`).
  - Execute `Auth -> RunSetup -> VuSetup -> 1-VU Iteration` in order and push both auth credentials and acquired tokens into `sensitive_values` immediately so `scrub_sensitive_text()` and `redact_headers()` mask secrets across every trace preview and header.

### F. Telemetry Isolation & Strict Secret Redaction

- **Metric Isolation (`src/engine/mod.rs`, `src/metrics/stats.rs`):**
  - Pre-run `RunShared` auth and `RunSetup` calls execute prior to spawning workers and do not emit `MetricEvent` rows into load latency/RPS histograms.
  - Add backwards-compatible `#[serde(default)]` telemetry counters on `BenchmarkStats`:
    - `auth_acquisitions: u64`
    - `auth_refreshes: u64`
    - `auth_failures: u64`
    - `setup_steps_executed: u64`
  - Add redacted `auth: Option<AuthMetaSummary>` and `setup_step_count: usize` to `MetaResponse`, `JsonReport`, and `ExportReport`.
- **Redaction (`src/config.rs`, `src/scenario/config.rs`, `src/presets.rs`):**
  - Extend `redact_config_input()`, `redact_scenario_input()`, and `format_cli_command()` to mask:
    - `auth.url` embedded userinfo
    - Sensitive `auth.headers`
    - `auth.form_fields` (when `sensitive` or `is_sensitive_var_name(&key)`)
    - `auth.body` (redacting JSON keys matching `secret`/`password`/`token`/`key`/`credential` or masking sensitive bodies)
    - Setup step URLs/headers/variables
  - Ensures zero raw secrets hit `presets.json`, `run_history.json`, `/api/meta`, `/api/runs`, or JSON/CSV/PDF exports.

### G. Interactive API & Frontend Workbench UX (`src/gui/interactive.rs`, `src/gui/assets/`)

- **New Interactive Endpoint (`src/gui/interactive.rs`, behind `session_auth_middleware`):**
  - `POST /api/auth/test`: Accepts `BenchmarkConfigInput` (or `AuthConfigInput` + optional `base_url`), executes a bounded 1-shot token acquisition request, and returns redacted `AuthTestResponse`:
    - `passed: bool`, `status_code: Option<u16>`, `latency_ms: f64`, `token_length: Option<usize>`, `token_preview_redacted: Option<String>` (`"[REDACTED (len=N)]"`), `expires_in_secs: Option<u64>`, `injection_summary: String`, `error: Option<String>`.
- **Live Monitor Sidebar (`#cfg-auth-details`, `#cfg-setup-details`):**
  - Collapsible **Authentication (Access Token)** section (`#cfg-auth-details`) with: enable toggle, scope (`Shared` / `Per-VU`), method + URL (`placeholder="auth.example.com/oauth/token"`), body mode (`Form URL-Encoded`, `Raw / JSON`, `From File`, `None`), repeatable masked form fields, token extractor (`JSON Path`, `Header`, `Cookie`, `Regex`), injection mode (`Bearer`, `Custom Header`, `Query Param`, `Variable Only`), TTL / `expires_in` + `Refresh on 401`, and **`Test Token Request`** (`#cfg-auth-test-btn`) + result banner (`#cfg-auth-test-result`).
  - Collapsible **Pre-Run Setup Steps** section (`#cfg-setup-details`) allowing Single-Request configs to define `RunSetup` / `VuSetup` steps and insert extracted variable chips (`{{project_id}}`, `{{access_token}}`, `{{__vu_id}}`) into `#cfg-url`, headers, or body.
- **Sequence Studio (`#sequence-studio-view`):**
  - Shared **Authentication (Access Token)** drawer (`#studio-auth-details` + `#studio-auth-test-btn`) synchronized with `state.auth`.
  - Split Left Rail pipeline into **Pre-Run Setup (`Run Setup` / `Per-VU Setup`)** (`#studio-setup-pipeline-list`, `#studio-add-setup-step-btn`) and **Load Sequence (`Every Iteration`)** (`#studio-pipeline-list`, `#studio-add-step-btn`), displaying phase badges, `Auth` / `No Auth` badges, and cross-phase variable lineage pills (`out: order_id` -> `in: order_id`).
  - Step Inspector enhancements:
    - **Step Phase** selector (`#step-phase-select`: `Iteration`, `Run Setup`, `Per-VU Setup`)
    - **`Use Auth Token`** checkbox (`#step-use-auth-checkbox`)
    - **Regex Capture** (`target`, `pattern`, `group`) and **JSON List / Array** (`path`, `select`) extractor editors + optional `fallback` input
    - **`Use in Next Step →`** variable wiring shortcut on extractor rows
    - Dry-run phase badges (`AUTH`, `RUN SETUP`, `VU SETUP`, `ITERATION`) and one-click **`+ Extract Field`** helper on parsed JSON dry-run previews.
- **Hard Asset Invariants (`tests/gui_test.rs`):**
  - Zero `http://` or `https://` literals anywhere in `index.html`, `styles.css`, or `app.js` (use scheme-less/relative placeholders such as `auth.example.com/oauth/token` and `/oauth/token`).
  - Zero `innerHTML` and zero `window.confirm()`, with full keyboard navigation and `light-dark(...)` theme compatibility.

---

## 3. File-by-File Implementation Plan

### Phase 1 — Auth Token Provider, Single-Flight Refresh & Worker Integration

| File | Planned Changes |
| :--- | :--- |
| [Cargo.toml](../Cargo.toml) | Promote `regex = "1.13"` and `url = "2.5"` to direct `[dependencies]` (already in `Cargo.lock`). |
| [src/lib.rs](../src/lib.rs) | Export `pub mod auth;`. |
| `src/auth.rs` *(new)* | Implement `AuthConfigInput`, `AuthBodyMode`, `AuthFormField`, `AuthScope`, `TokenInjection`, `TokenExpiryPolicy`, `CompiledAuthConfig`, `AcquiredToken`, `TokenSlot`, `TokenManager` (dedicated `auth_client`, single-flight `refresh_mutex`, generation-based `401` coalescing + `1s` cooldown), `AuthTestResponse`, `execute_auth_test()`, and `redact_auth_config()`. |
| [src/cli.rs](../src/cli.rs) | Add CLI auth flags (`--auth-url`, `--auth-method`, `--auth-header`, `--auth-body`, `--auth-form`, `--auth-json-path`, `--auth-expires-in-path`, `--auth-scope`, `--auth-header-name`, `--auth-prefix`). |
| [src/config.rs](../src/config.rs) | Add `auth: Option<AuthConfigInput>` and `setup_steps: Vec<ApiStepInput>` to `BenchmarkConfigInput`; attach compiled `auth` / `single_target` / `setup` structures to `BenchmarkConfig`; wire `validate_input_with_review()` and `redact_config_input()`. |
| [src/client.rs](../src/client.rs) | Ensure `build_client()` skips global `default_headers` when dynamic single-request templating or token injection is active so target headers are resolved cleanly per request. |
| [src/engine/mod.rs](../src/engine/mod.rs) | Initialize `TokenManager`, acquire `RunShared` token before `start_time` / worker ramp-up, pass `TokenManager` + `RunSetupContext` into `spawn_workers_with_context()`, and aggregate auth/setup counters into `BenchmarkStats`. |
| [src/engine/worker.rs](../src/engine/worker.rs) | Acquire `PerVu` token + execute `VuSetup` once per worker; inject tokens into Single-Request and Sequence requests (`BearerHeader`, `CustomHeader`, `QueryParam`, `access_token` var); implement single-retry `401` refresh handling while preserving static zero-allocation fast path when auth/setup/templates are unused. |
| [src/presets.rs](../src/presets.rs) | Update `format_cli_command()` to emit redacted `--auth-*` flags for Single-Request presets and handle `auth`/`setup_steps` fields safely. |

### Phase 2 — Scoped Setup Phases (`RunSetup` / `VuSetup`) & Enhanced ID Extractors (`Regex` / `JsonList`)

| File | Planned Changes |
| :--- | :--- |
| [src/scenario/mod.rs](../src/scenario/mod.rs) | Re-export `StepLifecyclePhase`, `RegexExtractTarget`, `ListSelectionMode`, `DryRunPhase`, and update `parse_scenario_json()` to normalize `auth` and `setup_steps` from bare scenario JSON files. |
| [src/scenario/config.rs](../src/scenario/config.rs) | Add `StepLifecyclePhase` (`Iteration`, `RunSetup`, `VuSetup`), `use_auth: bool` on `ApiStepInput`, `fallback: Option<String>` on `StepExtractorInput`, `ExtractorSource::{Regex, JsonList}`, `auth` / `setup_steps` on `ScenarioConfigInput`, `CompiledScenario` phase separation (`run_setup_steps`, `vu_setup_steps`, `steps`), and updated `redact_scenario_input()`. |
| [src/scenario/extract.rs](../src/scenario/extract.rs) | Implement `CompiledRegexExtractor`, `JsonListPathExpr` (`[*]` wildcard support), `ListSelectionMode` (`First`, `Index`, `ByVuId`, `RoundRobin`, `Random`), `SharedListPool`, and `fallback` resolution. |
| [src/scenario/validate.rs](../src/scenario/validate.rs) | Validate regex compilation/capture groups, `JsonList` paths, `auth` config/injection, and ordered variable lineage across `initial_variables -> auth -> RunSetup -> VuSetup -> Iteration / Single target`; update `render_review_report()`. |
| [src/scenario/dry_run.rs](../src/scenario/dry_run.rs) | Add `DryRunPhase` (`Auth`, `RunSetup`, `VuSetup`, `Iteration`); execute `Auth -> RunSetup -> VuSetup -> Iteration` in `--dry-run` (including Single-Request mode with auth/setup); scrub all acquired tokens and auth secrets from traces and previews. |
| [src/main.rs](../src/main.rs) | Support `--review` and `--dry-run` for Single-Request configs when `auth` or `setup_steps` are configured. |
| [src/metrics/stats.rs](../src/metrics/stats.rs) | Add `#[serde(default)]` `auth_acquisitions`, `auth_refreshes`, `auth_failures`, and `setup_steps_executed` fields to `BenchmarkStats`. |
| [src/gui/api.rs](../src/gui/api.rs) | Add redacted `AuthMetaSummary` and `setup_step_count` to `MetaResponse` via `meta_from_config()`. |
| [src/reporter/json.rs](../src/reporter/json.rs) | Include redacted auth/setup summary metadata in `JsonReport`. |
| [src/reporter/export.rs](../src/reporter/export.rs) | Include redacted auth/setup metadata in `ExportReport`. |

### Phase 3 — Interactive API (`POST /api/auth/test`) & Desktop/Web UI (`Live Monitor` + `Sequence Studio`)

| File | Planned Changes |
| :--- | :--- |
| [src/gui/interactive.rs](../src/gui/interactive.rs) | Add `POST /api/auth/test` behind `session_auth_middleware`; ensure `redact_config_input` covers all new auth/setup fields on `/api/presets`, `/api/runs`, and scenario save/export dialogs. |
| [src/gui/assets/index.html](../src/gui/assets/index.html) | Add `#cfg-auth-details` and `#cfg-setup-details` in Live Monitor sidebar; add `#studio-auth-details`, split `#studio-setup-pipeline-list` / `#studio-pipeline-list`, `#step-phase-select`, `#step-use-auth-checkbox`, and `Regex` / `JsonList` extractor controls in Sequence Studio (zero `http://` / `https://` URLs). |
| [src/gui/assets/styles.css](../src/gui/assets/styles.css) | Style auth panels, form-urlencoded row grids, phase badges (`AUTH`, `RUN SETUP`, `VU SETUP`, `ITERATION`), `Auth` / `No Auth` step pills, and dry-run quick-extract chips in light & dark themes. |
| [src/gui/assets/app.js](../src/gui/assets/app.js) | Bind `state.auth` and `state.setupSteps` across Single-Request & Sequence Studio; call `POST /api/auth/test`; render setup vs. iteration pipelines, phase-aware variable chips, `Regex`/`JsonList` extractor editors, `Use in Next Step →` wiring, and dry-run `+ Extract Field` shortcuts using safe DOM APIs (`createElement`/`textContent`, zero `innerHTML`). |

### Phase 4 — Automated Tests & Documentation

| File | Planned Changes |
| :--- | :--- |
| `tests/auth_and_setup_test.rs` *(new)* | Add `wiremock` integration tests covering: `RunShared` vs `PerVu` token acquisition, single-flight TTL proactive refresh, single-flight `401` refresh-and-retry without auth storms, Single-Request authenticated load runs, `RunSetup` & `VuSetup` ID propagation across Single and Sequence requests, `Regex` extraction from `Location` headers/bodies, `JsonList` wildcard fan-out (`ByVuId`, `RoundRobin`), `use_auth: false` opt-out, telemetry isolation, and strict secret redaction. |
| [tests/cli_parsing_test.rs](../tests/cli_parsing_test.rs) | Test `--auth-*` CLI flags, Single-Request `--review`/`--dry-run` with auth/setup, and bare scenario JSON parsing with `auth` + `setup_steps`. |
| [tests/presets_test.rs](../tests/presets_test.rs) | Test `auth.form_fields`, `auth.headers`, `auth.body`, and `setup_steps` secret redaction in `presets.json` and `list_redacted()`. |
| [tests/gui_test.rs](../tests/gui_test.rs) | Assert new auth/setup HTML IDs, CSS classes, JS safe DOM hooks, `/api/auth/test` endpoint checks (401 without session token, redacted 200 with token), and zero `http://`/`https://` & zero `innerHTML` invariants. |
| [tests/run_manager_test.rs](../tests/run_manager_test.rs) | Verify `run_history.json` persists redacted auth/setup configs and `/api/runs` + exports mask all auth secrets. |
| [README.md](../README.md) | Document dynamic access token acquisition/refresh, CLI `--auth-*` flags, `RunSetup`/`VuSetup` processes, `Regex` and `JsonList` ID extraction, and Sequence Studio auth/setup workflows. |

---

## 4. Verification & Testing Strategy

1. **Targeted & Feature-Matrix Automated Tests:**
   - `cargo test --test auth_and_setup_test`
   - `cargo test --test cli_parsing_test`
   - `cargo test --test presets_test`
   - `cargo test --test gui_test`
   - `cargo test --test run_manager_test`
   - `cargo test --no-default-features` *(verifies headless CLI build & tests)*
   - `cargo test --no-default-features --features gui` *(verifies web-only GUI build without desktop)*
   - `cargo test` *(full regression suite)*
2. **Frontend Asset & Offline Checks:**
   - `node --check src/gui/assets/app.js`
   - Verify zero `http://`, `https://`, or `innerHTML` occurrences across `src/gui/assets/`.
3. **Interactive Manual Verification (`--desktop`, `--ui-serve`):**
   - Configure OAuth2 `client_credentials` (`application/x-www-form-urlencoded`) in Live Monitor and click **Test Token Request**; verify masked token confirmation (`[REDACTED (len=...)]`) and authenticated Single-Request load run.
   - Configure a `RunSetup` step (`POST /v1/projects` -> `project_id`), a `VuSetup` step (`POST /v1/sessions` -> `session_id`), and chained `Iteration` steps (`POST /v1/orders` -> `Regex` `Location` header -> `order_id` -> `GET /v1/orders/{{order_id}}`), run **Dry-Run (1 VU)**, verify phase-ordered redacted trace, and confirm `presets.json` / `run_history.json` / exports contain zero raw secrets.

---

## 5. Rollout Checklist

- [x] **Phase 1:** Implement `src/auth.rs`, direct `regex`/`url` deps, CLI `--auth-*` flags, `TokenManager` single-flight runtime, and Single/Sequence worker token injection + `401` retry.
- [x] **Phase 2:** Implement `RunSetup` / `VuSetup` phases, `Regex` & `JsonList` extractors, cross-phase validation, `--review`/`--dry-run` phase traces, telemetry counters, and secret redaction.
- [x] **Phase 3:** Add `POST /api/auth/test` and build Live Monitor & Sequence Studio UI controls for authentication, setup pipelines, and ID propagation.
- [x] **Phase 4:** Add comprehensive `wiremock`/unit/GUI tests, update `README.md`, and pass all feature-matrix test suites and offline checks.
