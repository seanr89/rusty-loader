# Implementation Plan: Enriched Changelog Release Workflow & About Page Changelog

- **Tracking Issue:** [seanr89/rusty-loader#21](https://github.com/seanr89/rusty-loader/issues/21)
- **Branch:** `feat/changelog-and-about-page` (branched from `main` at `402f9b6`)
- **Scope:** Changelog generator & release automation (`scripts/generate_changelog.py`, `scripts/test_generate_changelog.py`, `.github/workflows/release.yml`, `.github/pull_request_template.md`, `Makefile`, `CHANGELOG.md`), structured Rust changelog parser (`src/changelog.rs`), About dialog UI (`src/gui/assets/index.html`, `src/gui/assets/styles.css`, `src/gui/assets/app.js`), tests (`tests/changelog_test.rs`, `tests/gui_test.rs`), and documentation (`README.md`)

---

## 1. Context & Current Baseline

1. **Automated Release Pipeline Is Blocked (`tests/changelog_test.rs`, `.github/workflows/release.yml`, `CHANGELOG.md`):**
   - `tests/changelog_test.rs:22` hardcodes `assert_eq!(latest.date.as_deref(), Some("2026-11-21"));`. Every `Release & Versioning` workflow run on `main` since `v0.2.0` fails during `cargo test --all-targets` before committing bumped versions or updated release notes.
   - Because releases have been blocked since `v0.2.0` (`2026-11-21`), `Cargo.toml` and `CHANGELOG.md` omit 7 shipped features on `main`:
     - `#6` — macOS `.app` bundle & local update targets (`Makefile`, `scripts/macos_bundle.sh`)
     - `#9` — Interactive macOS desktop UI (`--desktop` / `--ui-serve`)
     - `#10` — Offline PDF & CSV report exports across CLI, GUI, and macOS desktop
     - `#13` — macOS `.icns` app icon, offline SVG brand mark, and README banner
     - `#15` — Ordered multi-step API sequences (`--scenario`), Sequence Studio UI, and 50-VU default
     - `#18` — Configurable KPI refresh rate (`Live` / `5s` / `10s`)
     - `#22` — **History & Configurations** workspace screen with persistent `run_history.json`, per-run exports, and delete controls
   - `.github/workflows/release.yml` currently relies on a 160-line inline Python block that cannot be run or tested locally and emits bare single-line commit subjects (`- **scope**: subject (\`sha\`)`) without `## [Unreleased]` promotion, release summaries, or PR enrichment.
2. **About Dialog Changelog Rendering Bug & Limited UX (`src/changelog.rs`, `src/gui/assets/index.html`, `src/gui/assets/app.js`):**
   - `ReleaseEntry.notes` (`src/changelog.rs:22`) is serialized as a Markdown `String`, whereas `renderReleaseNotesInto()` (`src/gui/assets/app.js:3697`) checks `const notes = Array.isArray(entry.notes) ? entry.notes : [];` — always falling back to `[]` and rendering empty release cards in the About dialog (`#about-latest-card` and `#about-changelog-container`).
   - Inline markdown (`**scope**:`, `` `code` ``, `#issue`) is not parsed into styled badges/pills, and the full changelog is hidden behind `#toggle-changelog-btn` instead of being immediately visible, searchable, and filterable inside `#about-dialog`.
3. **Hard Guardrails (`tests/gui_test.rs`, `Cargo.toml`):**
   - **100% Offline Runtime:** `CHANGELOG.md` remains compiled into the binary via `include_str!("../CHANGELOG.md")` so `--changelog`, `/api/about`, and `/api/changelog` work completely offline. Served HTML/CSS/JS assets must contain zero `http://` or `https://` URLs (`tests/gui_test.rs`).
   - **Zero Unsafe `innerHTML`:** All parsed changelog summaries, scopes, inline code spans, and issue/PR tags must be rendered with safe DOM APIs (`document.createElement` + `textContent`).
   - **Backwards Compatibility & Zero New Crate Dependencies:** Preserve `rusty-loader --changelog`, `/api/about`, `/api/changelog`, `parse_changelog_str()`, and `--no-default-features` CLI builds. `Cargo.toml` does not depend on `regex`, so `src/changelog.rs` will use zero-dependency string parsing.

---

## 2. Architecture & Design Decisions

### A. Shared Changelog Generator Script (`scripts/generate_changelog.py`) & CI Pipeline

```mermaid
flowchart LR
    Local["Local Dev / PR<br/>(make changelog-preview / ## [Unreleased])"] --> Script["scripts/generate_changelog.py<br/>(Stdlib Python 3)"]
    Git["Git History + Tags<br/>(v*.*.*..HEAD)"] --> Script
    GH["Optional GitHub PR Metadata<br/>(--enrich-gh via gh CLI)"] -.-> Script
    Script -->|"--apply on main merge"| Bump["CHANGELOG.md + Cargo.toml<br/>+ /tmp/release_notes.md"]
    Bump --> Test["cargo check & cargo test --all-targets"]
    Test --> Embed["include_str!('../CHANGELOG.md')<br/>in src/changelog.rs"]
    Embed --> UI["About Dialog & CLI --changelog<br/>(100% Offline Structured UI)"]
```

- **Stdlib-Only CLI Script (`scripts/generate_changelog.py`):**
  - Replace the inline Python in `.github/workflows/release.yml` with an executable, stdlib-only Python 3 script supporting:
    - `--preview` *(default)*: computes the next SemVer version and prints the generated release markdown without mutating any files.
    - `--apply`: promotes `## [Unreleased]` + commits since the latest `v*.*.*` tag into a new `## [X.Y.Z] - YYYY-MM-DD` section at the top of `CHANGELOG.md`, resets `## [Unreleased]` with clean guidance comments, bumps `Cargo.toml` (unless `--no-bump-cargo`), and optionally writes `--release-notes-out` and `--github-output`.
    - `--version <X.Y.Z>`, `--since <ref>`, `--date <YYYY-MM-DD>` (deterministic tests), and `--enrich-gh` (best-effort `gh pr list` / `gh pr view` enrichment for PR titles/labels when `gh` is available online; silently skipped offline or without auth).
- **Keep a Changelog Standardization & Deduplication:**
  - Standardized category order: `Highlights` (or release summary paragraph), `Breaking Changes`, `Features`, `Bug Fixes`, `Performance`, `Documentation`, and `Maintenance`.
  - Filter out `chore(release):` commits and redundant bare `Merge pull request #N ...` noise commits (extracting `#N` PR references where informative).
  - **Promotion Deduplication:** When promoting `## [Unreleased]` alongside git commits since the last tag, preserve curated `## [Unreleased]` summary prose and bullets first, then deduplicate incoming git commits by referenced `#<num>` IDs and normalized description text so curated notes are never duplicated by raw commit lines.
  - **SemVer Calculation:** Considers both raw commits and non-empty promoted `## [Unreleased]` categories (`Breaking Changes` -> major or minor on `0.x`, `Features` -> minor, else patch). If neither commits nor `## [Unreleased]` entries exist, exits cleanly with `should_release=false`.
- **Developer Workflow (`Makefile` & `.github/pull_request_template.md`):**
  - Add `changelog-preview`, `changelog-update`, and `changelog-test` targets to `Makefile`.
  - Add `.github/pull_request_template.md` documenting how PRs enrich `CHANGELOG.md` (either by adding user-facing bullets under `## [Unreleased]` or using clear Conventional Commit scopes + `#issue`/`#PR` references).
- **CI Workflow Update (`.github/workflows/release.yml`):**
  - Invoke `python3 scripts/generate_changelog.py --apply --enrich-gh --release-notes-out /tmp/release_notes.md --github-output "$GITHUB_OUTPUT"` (passing `GH_TOKEN: ${{ secrets.GITHUB_TOKEN }}`), followed by `cargo check`, `cargo test --all-targets`, tagging `v<next_version>`, and `gh release create`.

### B. Backfill Strategy Without Tag/Version Skew (`CHANGELOG.md`)

- **Why keep `Cargo.toml` at `0.2.0` until merge:** Tag `v0.2.0` (`ea87f89`) is the latest git tag on `main`, and `.github/workflows/release.yml` runs on merge to `main` to bump `Cargo.toml` from `0.2.0` -> `0.3.0`, tag `v0.3.0`, and publish the GitHub Release.
- **How `CHANGELOG.md` is updated in this PR:**
  - Add a structured `## [Unreleased]` section at the top of `CHANGELOG.md` containing a concise release summary and curated, categorized entries covering all 7 shipped features since `v0.2.0` (`#6`, `#9`, `#10`, `#13`, `#15`, `#18`, `#22`) plus `#21`.
  - Enrich the existing `## [0.2.0] - 2026-11-21` and `## [0.1.0] - 2026-11-21` sections with crisp summary lines and normalized scopes/refs.
  - **Result:** Immediately upon building locally, `--changelog`, `/api/changelog`, and the About dialog display all curated post-`0.2.0` changes under **Unreleased** above `v0.2.0` and `v0.1.0`; and the moment this PR merges to `main`, `release.yml` promotes `## [Unreleased]` cleanly into `## [0.3.0] - <date>` with zero duplicate bullets and zero CI test failures.

### C. Structured Changelog Data Model & Parser (`src/changelog.rs`)

- **New Structured Types (zero-dependency Rust parsing):**
  - `ChangelogItem`:
    - `pub scope: Option<String>` (e.g., `"gui"`, `"scenario"`, `"export"`, `"macos"`)
    - `pub description: String` (clean item text with leading `**scope**:` and trailing `` (`sha`) `` / trailing `(#123)` stripped when extracted into dedicated pills)
    - `pub refs: Vec<String>` (extracted `#15`, `#18`, etc. in appearance order, deduplicated)
    - `pub commit: Option<String>` (extracted short SHA e.g. `"37f8637"` when present in trailing `` (`...`) ``)
    - `pub raw: String` (original bullet markdown text without leading `- `)
  - `ChangelogSection`:
    - `pub category: String` (e.g., `"Highlights"`, `"Breaking Changes"`, `"Features"`, `"Bug Fixes"`, `"Performance"`, `"Documentation"`, `"Maintenance"`)
    - `pub items: Vec<ChangelogItem>`
- **Backwards-Compatible Payload Extensions (`#[serde(default)]`):**
  - `ReleaseEntry`: keep `version`, `date`, `notes` unchanged; add `summary: Option<String>` and `sections: Vec<ChangelogSection>`.
  - `ChangelogPayload`: keep `current_version`, `raw_markdown`, `releases` unchanged; add `#[serde(default, skip_serializing_if = "Option::is_none")] pub unreleased: Option<ReleaseEntry>`.
  - `AboutPayload`: keep `name`, `version`, `description`, `latest_change` unchanged; add `release_count: usize`, `has_unreleased: bool`, `os: String`, and `arch: String` so the About header can display platform/architecture and release metadata offline across `--gui`, `--ui-serve`, and `--desktop`.
- **Parser Rules (`parse_changelog_str` & `parse_unreleased_str`):**
  - Ignore HTML comments (`<!-- ... -->`) in section bodies (important for empty `## [Unreleased]` templates).
  - Keep `parse_changelog_str()` returning versioned releases only (skipping `Unreleased`) for 100% backwards compatibility with existing callers/tests.
  - Add `pub fn parse_unreleased_str(markdown: &str) -> Option<ReleaseEntry>` and `pub fn unreleased_notes() -> Option<ReleaseEntry>` returning `Some(...)` only when `summary` or `sections` (or non-comment text) is non-empty.
  - Group prose lines prior to the first `### Category` heading into `summary: Option<String>`, and handle bullets prefixed with `- ` or `* ` under each `### Category` heading (falling back to `"Changes"` if bullets appear before any `###` heading).

### D. Enriched About Page & Built-In Changelog Experience (`src/gui/assets/`)

- **Fix `renderReleaseNotesInto()` (`src/gui/assets/app.js`):**
  - Render `entry.summary` (if present), followed by `entry.sections` (with semantic category badges `.release-category-pill` and structured `ChangelogItem` lists), falling back safely to splitting `typeof entry.notes === "string" ? entry.notes.split(/\r?\n/) : []` if structured `sections` are absent.
  - Render each bullet safely using DOM nodes (`createElement` + `textContent`):
    - Optional scope pill (`span.changelog-scope-pill`)
    - Formatted description via `appendFormattedInlineText(parent, text)` supporting inline `` `code` `` (`code.changelog-inline-code`), `**bold**` (`strong`), and inline `#\d+` refs (`span.changelog-ref-pill`) without `innerHTML`.
    - Extracted issue/PR badges (`span.changelog-ref-pill`) and commit SHA pill (`code.changelog-sha-pill`).
- **First-Class Changelog View Inside `#about-dialog` (`index.html`, `styles.css`, `app.js`):**
  - Widen `#about-dialog` cleanly (`min(860px, calc(100vw - 2rem))`, `max-block-size: min(88vh, 820px)`) and make the **Release Changelog** immediately visible and scrollable when opening **About** (auto-fetching `/api/changelog` on open rather than hiding behind a collapsed toggle button, while keeping an accessible collapsible or direct summary + full history layout).
  - Display runtime metadata pills (`#about-runtime-meta`: version, OS/arch, release count, offline embedded badge).
  - Highlight the **Latest Versioned Release** (`#about-latest-card`) and render an **Unreleased (Pending Next Release)** card (`#about-unreleased-card`) when `changelog.unreleased` is present.
  - Add a lightweight filter toolbar (`#about-changelog-search`, `#about-changelog-category`, `#about-changelog-version`, `#about-changelog-count`, `#about-changelog-reset-btn`) to filter across versions, categories, scopes, issue numbers, and keywords client-side with live count updates and polite `#form-live-announcer` announcements.
  - Ensure full keyboard accessibility (`Esc` to close, focus restoration, `:focus-visible` outlines), light/dark theme contrast via existing `light-dark(...)` CSS tokens, and zero external URLs.

---

## 3. File-by-File Implementation Plan

### Phase 1 — Release Pipeline, Generator Script & Backfilled `CHANGELOG.md`

| File | Planned Changes |
| :--- | :--- |
| `scripts/generate_changelog.py` *(new)* | Implement stdlib-only Python 3 changelog generator & SemVer calculator supporting `--preview`, `--apply`, `--version`, `--since`, `--date`, `--enrich-gh`, `--no-bump-cargo`, `--release-notes-out`, `--github-output`; promotes and deduplicates `## [Unreleased]` + git commits across standardized Keep a Changelog categories. |
| `scripts/test_generate_changelog.py` *(new)* | Unit tests (`unittest`) covering SemVer bumps (`feat`, `fix`, `!` / `BREAKING CHANGE`), `## [Unreleased]` promotion & deduplication, merge-commit noise filtering, `--preview` non-mutation, and `--apply` updates to `Cargo.toml` + `CHANGELOG.md`. |
| [release.yml](file:///Users/seanrafferty/Documents/development/repos/rusty-loader/.github/workflows/release.yml) | Replace inline Python block with `python3 scripts/generate_changelog.py --apply --enrich-gh ...`, keeping `cargo check`, `cargo test --all-targets`, commit/tag push, and `gh release create`. |
| `.github/pull_request_template.md` *(new)* | Add repository PR template with changelog enrichment guidance (`## [Unreleased]` / Conventional Commit scopes / `#issue` refs). |
| [Makefile](file:///Users/seanrafferty/Documents/development/repos/rusty-loader/Makefile) | Add `changelog-preview`, `changelog-update`, and `changelog-test` targets and document them in `make help`. |
| [CHANGELOG.md](file:///Users/seanrafferty/Documents/development/repos/rusty-loader/CHANGELOG.md) | Add curated `## [Unreleased]` section backfilling `#6`, `#9`, `#10`, `#13`, `#15`, `#18`, `#22` (plus `#21`) and enrich existing `0.2.0` / `0.1.0` entries with release summaries and clean scopes. |
| [changelog_test.rs](file:///Users/seanrafferty/Documents/development/repos/rusty-loader/tests/changelog_test.rs) | Replace hardcoded `assert_eq!(latest.date.as_deref(), Some("2026-11-21"));` at line 22 with `YYYY-MM-DD` date format validation (`is_valid_iso_date`) so CI releases never break on future dates. |

### Phase 2 — Structured Changelog Parser (`src/changelog.rs`)

| File | Planned Changes |
| :--- | :--- |
| [changelog.rs](file:///Users/seanrafferty/Documents/development/repos/rusty-loader/src/changelog.rs) | Add `ChangelogItem` and `ChangelogSection`; extend `ReleaseEntry` (`summary`, `sections`), `ChangelogPayload` (`unreleased`), and `AboutPayload` (`release_count`, `has_unreleased`, `os`, `arch`) with `#[serde(default)]`; implement pure-Rust parsing for `summary`, `### Category` sections, `**scope**:` prefixes, `#\d+` issue/PR refs, trailing `` (`sha`) ``, HTML comment stripping, and `parse_unreleased_str()` / `unreleased_notes()`. |

### Phase 3 — Enriched About Page Changelog UI (`src/gui/assets/`)

| File | Planned Changes |
| :--- | :--- |
| [index.html](file:///Users/seanrafferty/Documents/development/repos/rusty-loader/src/gui/assets/index.html) | Upgrade `#about-dialog` with `#about-runtime-meta`, `#about-unreleased-section` / `#about-unreleased-card`, always-visible `#about-changelog-container` inside the About layout, and filter toolbar (`#about-changelog-search`, `#about-changelog-category`, `#about-changelog-version`, `#about-changelog-count`, `#about-changelog-reset-btn`). |
| [styles.css](file:///Users/seanrafferty/Documents/development/repos/rusty-loader/src/gui/assets/styles.css) | Style widened `.about-dialog`, `.about-runtime-meta`, `.about-changelog-toolbar`, `.release-summary`, `.release-category-header`, semantic `.release-category-pill` variants, `.changelog-scope-pill`, `.changelog-ref-pill`, `.changelog-sha-pill`, `.changelog-inline-code`, and responsive stacking in light & dark themes. |
| [app.js](file:///Users/seanrafferty/Documents/development/repos/rusty-loader/src/gui/assets/app.js) | Fix `renderReleaseNotesInto()` (`sections`/`items` + `typeof entry.notes === "string"` fallback); add safe DOM inline formatter `appendFormattedInlineText()`; auto-load `/api/changelog` on About dialog open; implement client-side version/category/keyword filtering (`getFilteredReleases`, `syncAboutFilterOptions`, `renderFullChangelog`); update `updateAboutDisplay()` with runtime metadata pills; ensure zero `innerHTML` and zero `http://`/`https://` literals. |

### Phase 4 — Tests & Documentation

| File | Planned Changes |
| :--- | :--- |
| [changelog_test.rs](file:///Users/seanrafferty/Documents/development/repos/rusty-loader/tests/changelog_test.rs) | Add comprehensive tests for `parse_changelog_str` structured sections/items/scopes/refs/SHAs/summaries, `parse_unreleased_str` (populated vs HTML-comment-only empty), `about_payload()` metadata, `changelog_payload()` unreleased field, and backwards compatibility of `notes` & `--changelog`. |
| [gui_test.rs](file:///Users/seanrafferty/Documents/development/repos/rusty-loader/tests/gui_test.rs) | Extend `test_gui_static_assets_and_meta_header_redaction` to assert new About/Changelog HTML IDs, CSS classes, JS safe rendering hooks, `!js.contains("innerHTML")`, offline `!contains("http://")`/`!contains("https://")` invariant, and structured `/api/about` + `/api/changelog` response fields (`sections`, `unreleased`, `release_count`). |
| [README.md](file:///Users/seanrafferty/Documents/development/repos/rusty-loader/README.md) | Document `scripts/generate_changelog.py`, `make changelog-preview` / `make changelog-update`, `## [Unreleased]` release workflow, and the upgraded offline About & Changelog viewer. |

---

## 4. Verification & Testing Strategy

1. **Changelog Generator Unit Tests & Preview:**
   - `python3 -m unittest discover -s scripts -p "test_*.py" -v`
   - `make changelog-preview`
2. **Rust Unit & Integration Tests:**
   - `cargo test --test changelog_test`
   - `cargo test --test gui_test`
   - `cargo test --no-default-features --features gui`
   - `cargo test --no-default-features --lib --bins --test changelog_test`
   - `cargo test` *(full default suite)*
3. **Frontend Asset & Syntax Checks:**
   - `node --check src/gui/assets/app.js`
   - Verify zero `http://`, `https://`, or `innerHTML` occurrences across `src/gui/assets/`.
4. **Interactive Manual Verification (`--desktop`, `--ui-serve`, `--gui`):**
   - Open **About** in both light and dark themes and verify `Unreleased`, `v0.2.0`, and `v0.1.0` render populated, structured release notes with scope pills, category badges, inline code styling, issue pills, and working search/category/version filtering.

---

## 5. Rollout Checklist

- [x] **Phase 1:** Extract `scripts/generate_changelog.py` with tests, update `.github/workflows/release.yml`, add `Makefile` targets + `.github/pull_request_template.md`, remove hardcoded date check in `tests/changelog_test.rs`, and curate `## [Unreleased]` targeting `v1.0.0` in `CHANGELOG.md`.
- [x] **Phase 2:** Extend `src/changelog.rs` with zero-dependency structured parsing (`ChangelogSection`, `ChangelogItem`, `summary`, `unreleased`, metadata).
- [x] **Phase 3:** Fix `renderReleaseNotesInto()` and upgrade `#about-dialog` into a first-class, filterable offline changelog experience using safe DOM APIs.
- [x] **Phase 4:** Add parser/GUI tests, update `README.md`, and pass Python + Rust + JS verification across all feature flags.
