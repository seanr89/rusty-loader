<p align="center">
  <img src="docs/assets/rusty-loader-banner.svg" alt="Rusty Loader — High-Concurrency Rust HTTP Load Generator & Real-Time HDR Telemetry" width="100%">
</p>

# Rusty Loader (`rusty-loader` / `api-load-tester`)

High-performance, concurrent command-line HTTP/REST API load testing tool written in Rust.

**Rusty Loader** (installed as the CLI binary `rusty-loader` and alias `api-load-tester`) is engineered to drive sustained workloads at a default baseline of **50 concurrent virtual users (VUs)** while recording sub-millisecond High Dynamic Range (HDR) latency percentiles (`p50`, `p90`, `p95`, `p99`, `p99.9`), throughput (requests/sec and transfer rate), HTTP status distributions, and categorized transport errors—all within a **`< 50 MB` Resident Set Size (RSS)** memory footprint.

---

## Key Features

- **High-Concurrency Virtual Users (50+ Default):** Spawns lightweight asynchronous Tokio worker tasks sharing a connection-pooled HTTP client, sustaining high-concurrency workloads (defaulting to 50 VUs) with minimal CPU and memory overhead (`~20–30 MB` RSS).
- **Zero-GC Latency Fidelity:** Eliminates runtime garbage-collection pauses and records request round-trip latencies (`Instant::now()` through full response body drain) into a 3-significant-figure `hdrhistogram::Histogram<u64>` spanning `1 µs` to `60,000 ms`.
- **Dynamic Access Token Acquisition & Single-Flight Refresh:** Acquire OAuth2 / JWT access tokens automatically (`--auth-url`, `--auth-form`, `--auth-body`, or JSON config) in `run_shared` or `per_vu` scope, inject tokens as `BearerHeader`, `CustomHeader`, `QueryParam`, or `{{access_token}}` variables, and coordinate proactive TTL refreshes plus generation-coalesced `401` single-flight retries without auth storms or skewing target latency histograms.
- **Scoped Pre-Run Setup & Cross-Request ID Propagation:** Run `RunSetup` steps once before workers spawn and `VuSetup` steps once per VU (preserving setup IDs across iterations), extract IDs via `JsonPath`, `Header`, `Cookie`, `StatusCode`, bounded `Regex` capture groups, or `JsonList` (`[*]`) array fan-out (`by_vu_id`, `round_robin`, `random`, `first`, `index`), and validate cross-phase lineage with `--review` and `--dry-run`.
- **Connection Reuse & Socket Optimization:** Configures `reqwest::Client` with `pool_max_idle_per_host(concurrency)`, `tcp_nodelay(true)`, `tcp_keepalive(60s)`, and disabled automatic redirects (`Policy::none()`) to prevent ephemeral port exhaustion and `TIME_WAIT` socket churn.
- **Linear Ramp-Up Orchestration:** Supports staggered worker spawning (`--ramp-up`) at $\Delta t = \frac{\text{ramp\_up}}{\text{concurrency}}$ intervals to smoothly warm up target services.
- **Live Terminal Telemetry & Summary Tables:** Displays a flicker-free `indicatif` progress bar with real-time 10 Hz sliding-window RPS and error counts, followed by color-coded `comfy-table` reports.
- **Real-Time Embedded Web Dashboard (`--gui`):** Optionally starts a zero-CDN embedded `axum` web server streaming windowed (`250ms`) HDR latency percentiles, live RPS, active VUs, HTTP status distributions, and transport errors over Server-Sent Events (SSE) with mid-run history hydration and browser-triggered graceful stop.
- **Graceful `Ctrl+C` (`SIGINT`) Shutdown:** Intercepts `SIGINT`, stops new request dispatches, allows in-flight requests up to a 3-second grace period to drain, and renders the partial benchmark report and JSON export without losing telemetry.
- **CI/CD Multi-Format Exports:** Export full run metadata and `BenchmarkStats` to JSON (`--output-json`), RFC 4180 time-series + summary CSV with CWE-1236 formula neutralization (`--output-csv`), or offline vector PDF summary & telemetry charts (`--output-pdf`), creating parent directories automatically.
- **Pre-Flight OS Limit Inspection:** Automatically checks `RLIMIT_NOFILE` (`ulimit -n`) on Unix/macOS/Linux before starting and warns if the open file descriptor soft limit is below `4096`.

---

## Architecture

```text
                       ┌────────────────────────┐
                       │       CLI Parser       │
                       │     (clap derive)      │
                       └───────────┬────────────┘
                                   │
                                   ▼
                       ┌────────────────────────┐
                       │     Test Controller    │
                       │ (Ramp-up, Task Spawner)│
                       └───────────┬────────────┘
                                   │
          ┌────────────────────────┼────────────────────────┐
          │                        │                        │
          ▼                        ▼                        ▼
┌──────────────────┐     ┌──────────────────┐     ┌──────────────────┐
│ Worker 1 (Async) │     │ Worker 2 (Async) │ ... │Worker 50 (Async) │
└─────────┬────────┘     └─────────┬────────┘     └─────────┬────────┘
          │                        │                        │
          └────────────────────────┼────────────────────────┘
                                   │ Unbounded MPSC Channel
                                   ▼
                       ┌────────────────────────┐
                       │   Metrics Collector    │
                       │ (HdrHistogram + Atomics│
                       └───────────┬────────────┘
                                   │
                                   ▼
                       ┌────────────────────────┐
                       │    Terminal Output     │
                       │ (Live Bar + Summary)   │
                       └────────────────────────┘
```

### Module Structure

| Module | Path | Responsibility |
| :--- | :--- | :--- |
| **Auth** | `src/auth.rs` | `TokenManager`, isolated `auth_client`, single-flight `TokenSlot` refresh & `401` coalescing, `execute_auth_test()`, and secret redaction |
| **Changelog** | `src/changelog.rs` | Compile-time embedded `CHANGELOG.md` (`include_str!`), release parser, and `/api/about` + `/api/changelog` models |
| **CLI** | `src/cli.rs` | `clap` derive parser, HTTP method enum, `--openapi*` & `--auth-*` flags, `--changelog` flag, human-friendly duration/timeout/header parsers |
| **Config** | `src/config.rs` | Validated `BenchmarkConfig` builder, URL/scheme checks, `@file` body payload resolution, and auth/setup validation & redaction |
| **Client** | `src/client.rs` | `HttpClientFactory` tuning `reqwest::Client` connection pools and TCP socket options |
| **OpenAPI** | `src/openapi/` | OpenAPI 3.0 / 3.1 JSON & YAML parser, cycle/depth-safe local `$ref` resolver, deterministic JSON body synthesizer, and Single/Sequence config mapper |
| **OS** | `src/os/` | Non-blocking `libc::getrlimit(RLIMIT_NOFILE)` inspection, soft-limit auto-raise, and `ulimit -n` warnings |
| **Presets** | `src/presets.rs` | Local saved preset & recent configuration store (`presets.json` with `0600` permissions) and redacted CLI formatter |
| **Scenario** | `src/scenario/` | Multi-step sequence & `RunSetup`/`VuSetup` compiler, `Regex`/`JsonList` extractors, cross-phase lineage review, and redacted 1-VU dry-run |
| **Engine** | `src/engine/` | `TestController`, staggered worker spawner, `Worker` execution loop, and `SIGINT` handler |
| **Metrics** | `src/metrics/` | `MetricEvent`, lockless `LiveCounters`, `LatencyHistogram`, `TelemetryHub`, and `MetricsCollector` |
| **GUI** | `src/gui/` | Feature-gated (`gui`) embedded `axum` monitoring dashboard, multi-run `RunManager`, session-auth REST/SSE API, and offline SPA assets |
| **Desktop** | `src/desktop/` | Feature-gated (`desktop`, macOS) native `tao`/`wry` `WKWebView` window, `muda` menus, and `rfd` file dialogs |
| **Reporter** | `src/reporter/` | `indicatif` live progress bar, `comfy-table` terminal tables, and `serde_json` file exporter |

---

## Installation & Build

### Download & Install (macOS Release DMG)

Pre-built **Apple Silicon (`aarch64` / M1–M4) macOS `.dmg`** installers are produced by the [macOS Release Build](.github/workflows/release.yml) GitHub Actions workflow:

- **From GitHub Releases (recommended):** Open the latest release on the repository's **Releases** page and download `Rusty-Loader_<version>_aarch64.dmg` (and optionally its `.sha256` checksum).
- **From GitHub Actions artifacts (manual / pre-release builds):** Run **macOS Release Build** via `workflow_dispatch` and download the `Rusty-Loader-macOS-arm64-DMG` workflow artifact.

> **Note:** CI builds and publishes Apple Silicon (`aarch64-apple-darwin`) `.dmg` installers.

#### Installing or Updating on Another Mac

1. Download `Rusty-Loader_<version>_aarch64.dmg` (and optionally verify it):
   ```bash
   shasum -a 256 -c Rusty-Loader_*.dmg.sha256
   ```
2. Open the `.dmg` and drag **rusty-loader.app** into **Applications** (choose **Replace** when updating an existing installation).
3. **Unsigned build note:** Until Apple code-signing and notarization secrets are configured in the repository, macOS Gatekeeper may block the first launch. Right-click **rusty-loader.app** → **Open**, or clear the quarantine attribute:
   ```bash
   xattr -cr /Applications/rusty-loader.app
   ```

> **Maintainer note (code signing & notarization):** `.github/workflows/release.yml` automatically uses the following optional GitHub Actions secrets when present and falls back to ad-hoc signed builds when omitted: `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`, `APPLE_SIGNING_IDENTITY`, `APPLE_ID`, `APPLE_PASSWORD`, and `APPLE_TEAM_ID`.

### Prerequisites
- **Rust:** `1.75+` (2021 edition) and Cargo

### Build Release Binaries
```bash
cargo build --release
```
This produces two identical optimized binaries in `target/release/`:
- `./target/release/rusty-loader`
- `./target/release/api-load-tester`

### Install Locally via Cargo
```bash
cargo install --path .
```

### macOS Application Bundle (Makefile)

You can package Rusty Loader as a signed macOS `.app` bundle (`rusty-loader.app`, displayed as **Rusty Loader**) with version metadata populated automatically from `Cargo.toml`, install it locally, and update an existing installation in-place via the root `Makefile`:

```bash
# Build the release binary (cargo build --release)
make build

# Generate packaging/macos/rusty-loader.icns from packaging/macos/icon/rusty-loader-icon.svg
make macos-icon

# Build and assemble target/release/bundle/rusty-loader.app
make macos-bundle

# Build signed .app and create target/release/bundle/dmg/Rusty-Loader_<version>_<arch>.dmg + .sha256
make macos-dmg

# Install signed rusty-loader.app into /Applications (requires write access or sudo)
make macos-install

# Rebuild, stop any running instance, atomically replace, re-sign, and refresh LaunchServices
# (auto-detects an existing rusty-loader.app in ~/Applications or /Applications unless APP_DIR is set)
make macos-update

# Update and relaunch automatically after replacing the bundle
make macos-update RELAUNCH=1

# Launch the installed or bundled rusty-loader.app
make macos-run

# Remove rusty-loader.app from APP_DIR
make macos-uninstall
```

The master macOS app icon artwork lives at `packaging/macos/icon/rusty-loader-icon.svg` (and its `1024×1024` raster at `packaging/macos/icon/rusty-loader-icon-1024.png`), compiled by `scripts/generate_macos_icon.sh` via `iconutil` into `packaging/macos/rusty-loader.icns`. `scripts/macos_bundle.sh` automatically embeds this icon into `Contents/Resources/rusty-loader.icns` and sets `CFBundleIconFile` in `Info.plist`.

#### Installing or Updating in User Applications (`~/Applications`)
By default `APP_DIR` is `/Applications`. Override `APP_DIR` to install or update without `sudo` in your user Applications folder:

```bash
make macos-install APP_DIR=~/Applications
make macos-update APP_DIR=~/Applications
```

> **Note:** `make macos-update` requires an existing `rusty-loader.app` in `APP_DIR` and will fail with an actionable prompt if you haven't run `make macos-install` yet.

#### Code Signing & Gatekeeper Notes
- By default, bundles are signed locally with an **ad-hoc** signature (`CODESIGN_IDENTITY="-"`).
- To sign with an Apple Developer certificate instead, override `CODESIGN_IDENTITY`:
  ```bash
  make macos-install CODESIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)"
  ```
- When launching a locally built, ad-hoc signed `.app` from Finder or Spotlight for the first time, macOS Gatekeeper may block or warn about an unidentified developer. You can allow it under **System Settings → Privacy & Security → Open Anyway** (or right-click / Control-click the app in Finder and choose **Open**).
- Launching `rusty-loader.app` from Finder, Spotlight, or Dock opens the **native macOS desktop UI** directly (`rusty-loader --desktop`) with interactive benchmark configuration, saved presets, live telemetry charting, run comparison, and native file open/save dialogs. Invoking the bundle entrypoint (`Contents/MacOS/rusty-loader-launcher`) from a shell with CLI flags forwards all arguments transparently to the binary.

---

## CLI Options Reference

```text
Usage: rusty-loader [OPTIONS] --url <URL>
```

| Short | Long | Default | Description |
| :--- | :--- | :--- | :--- |
| `-u` | `--url <URL>` | *(Required)* | Target HTTP/HTTPS endpoint URL (e.g., `https://api.example.com/v1/ping`) |
| `-c` | `--concurrency <N>` | `50` | Number of concurrent virtual users / async workers |
| `-d` | `--duration <DURATION>` | `30s` | Total benchmark duration (`500ms`, `30s`, `2m`, `1h`, or raw seconds `60`) |
| `-m` | `--method <METHOD>` | `GET` | HTTP request method (`GET`, `POST`, `PUT`, `DELETE`, `PATCH`, `HEAD`; case-insensitive) |
| `-H` | `--header <KEY: VALUE>` | `[]` | Custom HTTP header; repeatable (e.g., `-H "Authorization: Bearer token"`) |
| `-b` | `--body <BODY\|@FILE>` | `None` | Raw request body string or file path prefixed with `@` (e.g., `@payload.json`) |
| `-t` | `--timeout <TIMEOUT>` | `5000ms` | Per-request timeout (`100ms`, `5s`, or raw milliseconds `2000`) |
| | `--ramp-up <DURATION>` | `0s` | Ramp-up time to linearly spawn workers up to `--concurrency` (`10s`, `1m`, or raw seconds) |
| | `--scenario <PATH>` | `None` | Path to a multi-step sequence / setup scenario JSON file (does not require `--url`) |
| | `--openapi <PATH>` | `None` | Path to an OpenAPI 3.0 / 3.1 JSON or YAML specification file (does not require `--url`) |
| | `--openapi-server <URL>` | `None` | Override the server / base URL when ingesting an OpenAPI specification |
| | `--openapi-op <OP>` | `[]` | Select and order OpenAPI operations by `operationId` or `METHOD:/path`; repeatable |
| | `--openapi-tag <TAG>` | `[]` | Filter OpenAPI operations by tag; repeatable |
| | `--openapi-include-optional` | `false` | Enable optional query and header parameters from an OpenAPI specification |
| | `--openapi-mode <MODE>` | `auto` | Generated config mode from OpenAPI (`auto`, `single`, or `sequence`) |
| | `--export-scenario <PATH>` | `None` | Write the generated scenario JSON configuration to disk and exit without sending load |
| | `--review` | `false` | Validate config, auth, and cross-phase variable lineage without sending traffic |
| | `--dry-run` | `false` | Execute a 1-VU, 1-iteration trace (`Auth → RunSetup → VuSetup → Iteration`) with secrets redacted |
| | `--auth-url <URL>` | `None` | Token acquisition endpoint URL (enables dynamic auth when specified) |
| | `--auth-method <METHOD>` | `POST` | HTTP method for the token endpoint (`GET`, `POST`, `PUT`, etc.) |
| | `--auth-header <NAME:VALUE>` | `[]` | Custom header for the token request; repeatable |
| | `--auth-body <BODY\|@FILE>` | `None` | Raw JSON/text body or `@file` path for the token request |
| | `--auth-form <KEY=VALUE>` | `[]` | `application/x-www-form-urlencoded` field for the token request; repeatable |
| | `--auth-json-path <JSONPATH>` | `$.access_token` | JSONPath expression used to extract the access token |
| | `--auth-expires-in-path <JSONPATH>` | `None` | JSONPath expression for numeric token TTL in seconds (e.g., `$.expires_in`) |
| | `--auth-scope <SCOPE>` | `shared` | Token sharing scope: `shared` (one run-wide token) or `per-vu` (one token per VU) |
| | `--auth-header-name <NAME>` | `None` | Inject the token in a custom header instead of `Authorization: Bearer` |
| | `--auth-prefix <PREFIX>` | `""` | Optional prefix prepended to the custom auth header value |
| | `--output-json <PATH>` | `None` | Optional file path to export the full JSON benchmark report |
| | `--output-csv <PATH>` | `None` | Optional file path to export chronological `250ms` ticks + cumulative summary CSV |
| | `--output-pdf <PATH>` | `None` | Optional file path to export an offline PDF executive summary & telemetry charts report |
| | `--desktop` (`--ui`) | `false` | Launch the interactive macOS desktop UI window without requiring `--url` |
| | `--ui-serve` | `false` | Start the interactive configuration & telemetry web workbench on loopback |
| | `--gui` | `false` | Enable the embedded real-time web monitoring dashboard |
| | `--gui-port <PORT>` | `8080` | Port to bind the embedded GUI server (`0` assigns an ephemeral OS port) |
| | `--gui-bind <ADDR>` | `127.0.0.1` | IP address to bind the embedded GUI server (loopback-only by default) |
| | `--gui-open` | `false` | Automatically open the GUI dashboard URL in the default browser on startup |
| | `--gui-keep-alive` | `false` | Keep the GUI dashboard server running after completion until `Ctrl+C` |
| | `--changelog` | `false` | Print the embedded `CHANGELOG.md` release notes and exit |
| `-h` | `--help` | | Print help information |
| `-V` | `--version` | | Print version information |

---

## Usage Recipes

### 1. Basic 50-VU Ping Test
Run the default 50 concurrent virtual users against a health/ping endpoint for 30 seconds with a 2-second request timeout:

```bash
rusty-loader \
  --url "https://api.example.com/v1/ping" \
  --concurrency 50 \
  --duration 30s \
  --timeout 2000ms
```

### 2. POST Workload with Inline JSON & Custom Authorization Headers
Benchmark an authenticated query endpoint using `POST`, custom headers, and an inline JSON payload:

```bash
api-load-tester \
  --url "https://api.example.com/v1/query" \
  --method POST \
  --header "Authorization: Bearer token123" \
  --header "Content-Type: application/json" \
  --body '{"query":"active_records","limit":50}' \
  --concurrency 50 \
  --duration 60s
```

### 3. POST Workload Loading Payload from a File (`@path`)
Prefix the `--body` value with `@` to load the request body from disk once at startup:

```bash
rusty-loader \
  -u "https://api.example.com/v1/orders" \
  -m POST \
  -H "Content-Type: application/json" \
  -b @fixtures/order_payload.json \
  -c 500 \
  -d 45s
```

### 4. Staggered Ramp-Up Workload
Gradually scale from 0 to 50 concurrent virtual users over the first 10 seconds of a 2-minute test:

```bash
rusty-loader \
  --url "https://api.example.com/v1/search" \
  --concurrency 50 \
  --ramp-up 10s \
  --duration 2m
```

### 5. Automated CI/CD Benchmark with JSON, CSV, and PDF Exports
Export deterministic machine-readable metrics (`report.json`), chronological `250ms` CSV telemetry (`report.csv`), and offline vector charts/executive summary PDF (`report.pdf`):

```bash
rusty-loader \
  --url "http://127.0.0.1:8080/v1/health" \
  --concurrency 50 \
  --duration 15s \
  --output-json artifacts/report.json \
  --output-csv artifacts/report.csv \
  --output-pdf artifacts/report.pdf
```

### 6. Authenticated Single-Request Benchmark with Dynamic OAuth2 Token Acquisition
Fetch an access token once before workers spawn (`--auth-scope shared`, or `per-vu` for one token per VU), automatically inject `Authorization: Bearer <token>`, proactively refresh before `$.expires_in` expires, and coalesce `401` retries across concurrent VUs:

```bash
rusty-loader \
  --url "https://api.example.com/v1/orders" \
  --method POST \
  --header "Content-Type: application/json" \
  --body '{"sku":"sku-100","qty":1}' \
  --auth-url "https://auth.example.com/oauth/token" \
  --auth-form "grant_type=client_credentials" \
  --auth-form "client_id=load-runner" \
  --auth-form "client_secret=super-secret" \
  --auth-json-path "$.access_token" \
  --auth-expires-in-path "$.expires_in" \
  --auth-scope shared \
  --concurrency 50 \
  --duration 60s
```

Use `--review` or `--dry-run` with Single-Request `--auth-*` flags (or JSON `setup_steps`) to verify variable lineage and inspect a redacted 1-VU trace before launching full traffic:

```bash
rusty-loader \
  --url "https://api.example.com/v1/orders" \
  --auth-url "https://auth.example.com/oauth/token" \
  --auth-form "grant_type=client_credentials" \
  --dry-run
```

---

## macOS Desktop UI & Interactive Workbench (`--desktop` / `--ui-serve`)

Launch the interactive desktop application directly from `rusty-loader.app` or from the terminal without specifying `--url` upfront:

```bash
# Open the native macOS desktop window (WKWebView + native menus & file dialogs)
rusty-loader --desktop

# Pre-populate the desktop form from CLI flags
rusty-loader --desktop --url "https://api.example.com/v1/ping" --concurrency 50 --duration 30s

# Launch the interactive configuration workbench in your default browser (macOS or Linux)
rusty-loader --ui-serve --gui-open
```

- **Configuration Builder & Presets:** Configure target URL, HTTP method, concurrency, duration, ramp-up, timeout, repeatable headers (with masked sensitive values), inline/file payloads via a native macOS file picker, **Authentication (Access Token)** (`#cfg-auth-details`, including **Test Token Request** via `POST /api/auth/test`), and **Pre-Run Setup Steps** (`#cfg-setup-details` with variable chip insertion). Save and select reusable presets or recent runs stored with `0600` permissions at `~/Library/Application Support/rusty-loader/presets.json` (overridable via `RUSTY_LOADER_CONFIG_DIR`) with automatic secret redaction.
- **OpenAPI Specification Importer (`Import OpenAPI…`):** Open the Operation Picker modal from the Configuration sidebar or Sequence Studio toolbar to load OpenAPI 3.0 / 3.1 specs (native `.json`/`.yaml`/`.yml` macOS file picker in `--desktop`, file upload or JSON/YAML paste in `--ui-serve`), choose/customize target servers and variables, filter and order operations, preview synthesized payloads and auth variables, and load into Single Request mode or replace/append Sequence Studio steps.
- **Sequence Studio (Ordered Multi-Step API Sequences):** Switch from **Live Monitor** to the full-width **Sequence Studio** screen in the top bar (or click **Convert to Multi-Step Sequence…**) to configure shared **Authentication (Access Token)** (`#studio-auth-details`), split **Pre-Run Setup (`Run Setup` / `Per-VU Setup`)** and **Load Sequence (`Every Iteration`)** pipelines, toggle per-step `Use Auth Token` (`use_auth`), edit `Regex` capture-group and `JsonList` wildcard extractors with optional `fallback` values, wire variables via **`Use in Next Step →`** or dry-run **`+ Extract Field`**, review cross-phase lineage, dry-run (`Auth → RunSetup → VuSetup → Iteration` with secret redaction), import/export JSON, and benchmark stacked user journeys (`Login` → `Create` → `Checkout`). Click **Collapse** / **Expand Config** (`#studio-topbar-toggle-btn`, persisted in `localStorage`) to shrink the top presets & configuration panel into a compact summary bar with live workload/Base URL/Auth badges and quick `Validate` / `Dry-Run (1 VU)` / `Start Load Test` controls—reclaiming vertical workspace height while automatically re-expanding if validation flags a collapsed field.
- **History & Configurations Workspace:** Switch to **History & Configurations** in the top bar (`--desktop`, `--ui-serve`, and read-only `--gui`) to browse persisted run statuses (**Completed**, **Stopped**, **Failed**) saved with `0600` atomic writes alongside `presets.json` in `run_history.json`, filter/search runs, inspect or compare any two runs, export **JSON** / **CSV** / **PDF** reports for any historical run (including runs restored across restarts), promote recent configurations into saved presets, and delete individual items or bulk-clear run history / recent configurations with inline confirmation without affecting active runs.
- **Multi-Run Telemetry & Clear View:** Start and gracefully stop sequential runs (`Cmd+Enter` / `Cmd+.`) while streaming real-time KPIs, Canvas 2D charts (throughput/VUs, windowed HDR latency percentiles, status/error classes), per-step & journey completion tables, and cumulative HDR summaries. Use the **KPI Refresh** selector (**Live** / **5s** / **10s**, persisted in `localStorage`) to control how often **Live Throughput** and **Window Latency (p50 / p95 / p99)** update without altering `250ms` chart or export fidelity, and click **Clear View** on the Live Monitor toolbar to return the telemetry view to an idle state without deleting saved configurations or run history.
- **Offline About & Filterable Changelog:** Click **About** in the header (available across `--desktop`, `--ui-serve`, and `--gui`) to view the installed version, runtime platform metadata, highlighted release notes, and the full embedded changelog (`CHANGELOG.md`) with category, release, scope, `#issue`, and keyword filtering—or run `rusty-loader --changelog` in the CLI.
- **Release & Changelog Workflow:** Curate user-facing notes under `## [Unreleased]` in `CHANGELOG.md` and run `make changelog-preview` (or `python3 scripts/generate_changelog.py --preview`) to preview the next SemVer bump and deduplicated release notes, `make changelog-update` to promote entries locally, and `make changelog-test` to run generator unit tests. On merge to `main`, `.github/workflows/version.yml` automatically promotes `## [Unreleased]` + commits, bumps `Cargo.toml`, tags the release (`vX.Y.Z`), and invokes `.github/workflows/release.yml` to build the Apple Silicon `.dmg` + SHA-256 checksum and publish the GitHub Release.

---

## Ordered Multi-Step API Sequences (`--scenario`), Setup Phases & ID Propagation

Model deterministic user journeys where each Virtual User executes an ordered set of API calls, acquires/refreshes access tokens via a dedicated `auth` provider, runs pre-load `RunSetup` (once per run) and `VuSetup` (once per VU, persisted across iterations) steps, passes dynamic values extracted from responses (`JsonPath`, `Header`, `Cookie`, `StatusCode`, `Regex`, `JsonList`) into downstream `{{var}}` templates, and tracks both per-step and end-to-end journey latencies.

```bash
# Review step ordering, auth config, cross-phase variable lineage, and failure policies without sending traffic
rusty-loader --scenario checkout_flow.json --review

# Run a 1-VU trace (Auth -> RunSetup -> VuSetup -> Iteration) with tokens and sensitive headers redacted
rusty-loader --scenario checkout_flow.json --dry-run

# Execute the sequence with CLI concurrency/duration overrides and export reports
rusty-loader --scenario checkout_flow.json -c 100 -d 60s --output-json report.json --output-csv report.csv --output-pdf report.pdf

# Open an existing scenario JSON directly inside the macOS Desktop Sequence Studio
rusty-loader --desktop --scenario checkout_flow.json

# Ingest an OpenAPI 3.0/3.1 JSON or YAML spec, review, dry-run, or export a scenario JSON
rusty-loader --openapi openapi.yaml --openapi-op createOrder --openapi-op getOrder --review
rusty-loader --openapi openapi.yaml --openapi-server https://staging.example.com/v1 --export-scenario orders_flow.json
rusty-loader --openapi openapi.yaml --openapi-op getOrder --dry-run
rusty-loader --desktop --openapi openapi.yaml
```

### Scoped Lifecycle & Enhanced Extractors (`Regex` & `JsonList`)
1. **Execution Phases:** `initial_variables` → `RunShared` Auth (before `start_time`) → `RunSetup` steps (once before workers spawn; fail-fast on `AbortIteration`) → `PerVu` Auth & `VuSetup` steps (once per VU; extracted IDs persist across all iterations) → `Iteration` steps (`1..N`) or Single-Request target.
2. **Per-Step Auth Opt-Out:** Set `"use_auth": false` on public/unauthenticated steps (e.g., health checks or login steps) so injected bearer/custom auth headers are skipped cleanly.
3. **`Regex` Extractor:** Extract IDs embedded in `body`, `header`, or `json_path` strings using bounded capture groups (default `group: 1`, e.g., extracting `ord_98765` from `Location: /v1/orders/(ord_[a-zA-Z0-9]+)`), with an optional `fallback` when `required: false`.
4. **`JsonList` Extractor:** Traverse wildcard arrays (`[*]`, e.g., `$.data.items[*].id`) and distribute returned IDs across VUs and iterations using `first`, `index`, `by_vu_id`, `round_robin`, or `random` selection modes.
5. **Telemetry Isolation & Secret Redaction:** `RunShared` auth and `RunSetup` requests do not pollute target load latency/RPS histograms; `BenchmarkStats` tracks `auth_acquisitions`, `auth_refreshes`, `auth_failures`, and `setup_steps_executed`, while `presets.json`, `run_history.json`, `--dry-run`, `/api/meta`, and JSON/CSV/PDF exports redact auth credentials, sensitive form fields/bodies, and acquired tokens.

For full schema details, endpoint configuration rules, and architecture notes, see [plan/ordered_api_sequences.md](./plan/ordered_api_sequences.md) and [plan/auth_token_and_id_propagation.md](./plan/auth_token_and_id_propagation.md).
- **Security:** Interactive endpoints require a per-session random token (`X-RL-Session` header / `HttpOnly` cookie), bind to loopback by default, and redact sensitive headers and URL credentials in run history and exports.
- **Build Feature Flags:**
  - Default (`gui` + `desktop` on macOS): `cargo build --release`
  - Web-only GUI without native desktop host: `cargo build --release --no-default-features --features gui`
  - Headless CLI-only binary: `cargo build --release --no-default-features`

---

## Real-Time GUI Monitoring Dashboard (`--gui`)

Enable the embedded web dashboard with `--gui` to monitor live throughput, active virtual users, windowed HDR latency percentiles (`p50`, `p90`, `p95`, `p99`, `max`), HTTP status distributions, and categorized transport errors from any modern browser—without external runtime or CDN dependencies.

### Local Launch & Keep-Alive Inspection
```bash
rusty-loader \
  --url "https://api.example.com/v1/ping" \
  --concurrency 50 \
  --ramp-up 10s \
  --duration 60s \
  --gui \
  --gui-open \
  --gui-keep-alive
```
- `--gui-port 0` lets the OS pick an unused port and prints the active URL on startup.
- `--gui-keep-alive` keeps the dashboard available after the test finishes (until `Ctrl+C`) so you can inspect final charts and download the JSON report.
- Sensitive request headers (`Authorization`, `Cookie`, `X-Api-Key`, tokens/secrets) and URL credentials are automatically redacted (`[REDACTED]`) in GUI responses.
- Build without the embedded GUI/desktop features at any time using `cargo build --release --no-default-features`.

### Remote Load Generators via SSH Port-Forwarding
For headless Linux load generators, keep `--gui-bind 127.0.0.1` (default) and tunnel the dashboard over SSH:

```bash
# 1. Forward local port 8080 to the remote generator's loopback dashboard port
ssh -L 8080:127.0.0.1:8080 user@remote-load-generator

# 2. Run rusty-loader --gui on the remote host, then open http://127.0.0.1:8080 locally
rusty-loader --url "https://api.example.com/v1/ping" --concurrency 50 --duration 60s --gui
```

### Embedded GUI HTTP & SSE Endpoints

| Endpoint | Method | Description |
| :--- | :--- | :--- |
| `/` | `GET` | Self-contained HTML/CSS/Canvas 2D dashboard SPA (works offline) |
| `/api/meta` | `GET` | Sanitized run configuration (`url`, `method`, `concurrency`, `phase`, redacted `headers`, redacted `auth` summary, `setup_step_count`) |
| `/api/auth/test` | `POST` | Executes a bounded 1-shot token acquisition test in interactive mode and returns redacted token metadata (`X-RL-Session` required) |
| `/api/about` | `GET` | Application name, current version (`CARGO_PKG_VERSION`), and latest versioned release entry |
| `/api/changelog` | `GET` | Structured release list and raw embedded `CHANGELOG.md` markdown |
| `/api/history` | `GET` | Chronological ring buffer of historical `TelemetrySnapshot` ticks (`t = 0` hydration) |
| `/api/runs` | `GET` | Read-only summaries of persisted benchmark runs (`--gui` mode; full CRUD in `--desktop`/`--ui-serve`) |
| `/api/runs/{id}` | `GET` | Detailed archived `CompletedRunRecord` by `run_id` |
| `/api/presets` | `GET` | Redacted saved presets and recent run configurations |
| `/api/stream` | `GET` | Server-Sent Events (`snapshot` every `250ms` + final `complete` event with `BenchmarkStats`) |
| `/api/stop` | `POST` | Triggers graceful `CancellationToken` drain and partial summary generation |
| `/api/export/json` | `GET` | Downloads `rusty-loader-report.json` with redacted headers (supports `?run_id=`) |
| `/api/export/csv` | `GET` | Downloads `rusty-loader-report.csv` (`250ms` ticks + summary row, redacted; supports `?run_id=`) |
| `/api/export/pdf` | `GET` | Downloads `rusty-loader-report.pdf` (offline vector summary & charts, redacted; supports `?run_id=`) |

#### Sample JSON Report Schema
```json
{
  "timestamp": "2026-11-08T12:00:00.000000+00:00",
  "url": "http://127.0.0.1:8080/v1/health",
  "method": "GET",
  "concurrency": 50,
  "configured_duration_secs": 15.0,
  "headers": {},
  "total_duration_secs": 15.004,
  "total_requests": 245000,
  "successful_requests": 245000,
  "client_errors": 0,
  "server_errors": 0,
  "other_statuses": 0,
  "transport_errors": 0,
  "requests_per_sec": 16328.9,
  "total_bytes": 3675000,
  "bytes_per_sec": 244934.6,
  "latencies": {
    "min_ms": 0.31,
    "mean_ms": 42.1,
    "p50_ms": 41.2,
    "p90_ms": 48.5,
    "p95_ms": 51.0,
    "p99_ms": 58.4,
    "p99_9_ms": 69.1,
    "max_ms": 84.2,
    "std_dev_ms": 4.85
  },
  "status_distribution": {
    "200": 245000
  },
  "error_breakdown": {}
}
```

---

## OS Tuning for High Concurrency (`500+ VUs`)

When running high-concurrency workloads on macOS or Linux, ensure your shell's open file descriptor soft limit is at least `4096` (recommended `65536`):

```bash
# Check current soft limit
ulimit -n

# Raise file descriptor limit for the current session
ulimit -n 65536
```

If `ulimit -n` is below `4096`, Rusty Loader emits a non-fatal warning to `stderr` prior to starting the benchmark:
```text
Warning: OS file descriptor limit is 256 (recommended >= 4096). Run 'ulimit -n 65536' before testing.
```

---

## Verification & Testing

### Run Unit & Integration Tests
The test suite includes unit tests across all modules plus `wiremock`-powered end-to-end integration tests (`tests/integration_test.rs`) covering happy-path load testing, mixed HTTP status codes (`200`/`429`/`500`), client timeout classification, and end-to-end JSON report generation:

```bash
cargo test
```

### Run 50-VU Load & Memory Footprint Verification
Use the included verification script to build the release binary, launch a local async HTTP/1.1 keep-alive responder, drive 50 concurrent VUs with `--gui` and an active SSE consumer for 10 seconds, sample Resident Set Size (`RSS`) every 500ms, and assert that peak memory stays strictly below `50 MB` (`51,200 KB`):

```bash
bash scripts/verify_50_vu_load.sh
```

#### Reference 50-VU Verification Results (`10s` Sustained Load)

| Metric | Measured Result | Acceptance Target |
| :--- | :--- | :--- |
| **Concurrent Virtual Users (VUs)** | `50` | `50` |
| **Total Requests Completed (`10s`)** | `918,687` | — |
| **Successful Responses (`200 OK`)** | `918,687` (`100.00%`) | `100%` |
| **Transport / Socket Errors** | `0` (`0.00%`) | `0` |
| **Average Throughput** | `91,863.0 req/s` | — |
| **Latency `p50` / `p90` / `p99`** | `0.48 ms` / `0.59 ms` / `0.93 ms` | HDR 3 sig-figs |
| **Peak Resident Set Size (`RSS`)** | `16,624 KB` (`16.23 MB`) | $< 51,200\text{ KB}$ ($50.00\text{ MB}$) |

