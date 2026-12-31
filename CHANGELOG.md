# Changelog

All notable changes to `rusty-loader` are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

<!-- Add user-facing release notes for upcoming changes here. Optionally add an HTML comment line with next-version: X.Y.Z. -->

## [1.10.0] - 2026-12-31

Release highlights: 1 feature update.

### Features
- **release**: Add macOS DMG packaging, installation steps, and automated release tagging (`7002381`)

## [1.9.0] - 2026-12-29

`). -->

### Features
- **branding**: Standardize display name to Rusty Loader (#44) (`4bf82c3`)

## [1.8.0] - 2026-12-29

`). -->

### Features
- **gui**: Simplify and clean up UI with structured formatting and consistent grid alignment (#41) (`db817d8`)

### Maintenance
- Merge remote-tracking branch 'origin/main' into feat/ui-grid-layout-cleanup (`809b666`)

## [1.7.0] - 2026-12-29

`). -->

### Features
- **preflight**: Support individual and async pre-flight test calls for all events (#40) (`127b6db`)

## [1.6.0] - 2026-12-28

`). -->

### Features
- **auth**: Support configurable auth sources, OpenAPI auth strategy, and template-preserving redaction (#36) (`3900b52`)

## [1.5.0] - 2026-12-17

`). -->

### Features
- **gui**: Remove Import JSON and Export JSON buttons from Sequence Studio (#31) (`c5d87ce`)

### Bug Fixes
- **gui**: Export FormValidationController.clearFieldError for sequence and OpenAPI validation (#30) (`3f33bcd`)

## [1.4.0] - 2026-12-14

`). -->

### Features
- **branding**: Update user-facing display name to RustyLoader (#32) (`44ffa18`)

## [1.3.0] - 2026-12-11

`). -->

### Features
- **gui**: Allow collapsing the Sequence Studio presets and configuration panel (#27) (`314bea4`)

## [1.2.0] - 2026-12-11

`). -->

### Features
- **openapi**: Support ingesting OpenAPI 3.0/3.1 specs for single and sequence configs (#17) (`81f7c09`)

## [1.1.0] - 2026-12-07

`). -->

### Features
- **auth**: Support dynamic access token acquisition/refresh and cross-request ID propagation (#25) (`02bbe3e`)

## [1.0.0] - 2026-12-05

Major `v1.0.0` milestone bringing the native macOS desktop workbench, ordered multi-step API sequences, persistent run history & configurations, offline PDF/CSV exports, and an upgraded structured About & Changelog experience.

### Features
- **gui**: Dedicated **History & Configurations** workspace screen (`--desktop`, `--ui-serve`, read-only `--gui`) with persistent `run_history.json` (`0600` atomic writes), `Completed` / `Stopped` / `Failed` status tracking, post-restart JSON/CSV/PDF exports, single/bulk inline-confirmed deletes, and Live Monitor **Clear View** (#22)
- **changelog**: Standalone enriched changelog generator (`scripts/generate_changelog.py`), structured Rust parser (`src/changelog.rs`), and filterable offline changelog experience inside the About modal (#21)
- **gui**: Configurable **KPI Refresh** cadence (`Live` / `5s` / `10s`, persisted in `localStorage`) for Live Throughput and Window Latency without reducing `250ms` chart or export fidelity (#18)
- **scenario**: Ordered multi-step API sequences (`--scenario`, `--review`, `--dry-run`) with JSONPath/header/cookie variable extraction, `{{var}}` templating, **Sequence Studio** UI, per-step/journey telemetry, and a 50-VU default (#15)
- **macos**: Native `.icns` application icon, offline SVG brand mark, and repository README banner (#13)
- **export**: Offline vector chart PDF reports and RFC 4180 CSV time-series exports across CLI (`--output-csv`, `--output-pdf`), web GUI, and native macOS Save dialogs (#10)
- **desktop**: Interactive macOS desktop workbench (`--desktop` / `WKWebView`) and loopback browser workbench (`--ui-serve`) with session authentication, saved presets, recent run configs, and two-run delta comparisons (#9)
- **macos**: `Makefile` bundling, ad-hoc/codesign packaging, installation, and atomic local update targets via `scripts/macos_bundle.sh` (#6)

### Bug Fixes
- **gui**: Fix About dialog release notes rendering (`entry.notes` string handling) and display structured category, scope, and issue badges directly inside `#about-dialog` (#21)
- **ci**: Replace hardcoded release date assertion in `tests/changelog_test.rs` with ISO `YYYY-MM-DD` validation to unblock automated `Release & Versioning` runs on `main` (#21)

## [0.2.0] - 2026-11-21

Automated semantic release pipeline, compile-time embedded changelog, and real-time embedded web monitoring dashboard.

### Features
- **changelog**: Automate SemVer releases on `main` merges, embed `CHANGELOG.md` via `--changelog`, and add the in-app About modal + `/api/about` & `/api/changelog` endpoints (#5) (`ca320e0`)
- **gui**: Implement real-time embedded web monitoring dashboard (`--gui`) with SSE telemetry streaming, Canvas 2D charts, adaptive light/dark theme, and graceful `/api/stop` (#3) (`61db939`)
- **cli**: Implement `rusty-loader` high-performance async HTTP load testing CLI (`bf8bb07`)

### Maintenance
- **repo**: Initial repository setup and project scaffolding (`8818c22`)

## [0.1.0] - 2026-11-21

Foundational high-concurrency HTTP benchmarking engine, HDR latency histograms, and terminal summary reporting.

### Features
- **engine**: High-performance concurrent HTTP load testing engine built on Tokio and Reqwest (`rustls-tls`) with staggered ramp-up and graceful `SIGINT` drain
- **metrics**: Per-worker HDR latency histograms (`p50`, `p90`, `p95`, `p99`, `p99.9`, `max`, `mean`, `std_dev`) and lock-free atomic live counters
- **reporter**: Live terminal progress telemetry and formatted summary tables with redacted JSON report export (`--output-json`)
- **gui**: Embedded web monitoring endpoints (`/api/meta`, `/api/history`, `/api/stream`, `/api/export/json`) and offline SPA dashboard
