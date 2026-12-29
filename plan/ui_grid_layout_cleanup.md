# Implementation Plan: UI Simplification, Structured Formatting & Consistent Grid Alignment

- **Tracking Issue:** [seanr89/rusty-loader#41](https://github.com/seanr89/rusty-loader/issues/41)
- **Branch:** `feat/ui-grid-layout-cleanup` (branched from `main` at `09652c3`)
- **Scope:** Frontend layout system, design tokens, formatting, and responsive grids across `src/gui/assets/styles.css`, `src/gui/assets/index.html`, and minimal DOM helper updates in `src/gui/assets/app.js`, plus verification in `tests/gui_test.rs` and refreshed light/dark screenshots in `docs/screenshots/`.
- **Out of Scope:** Functional enhancements tracked separately in #37, #38, and #40 (all changes here remain strictly layout/formatting/CSS/HTML cleanup and stay compatible with those tickets).

---

## 1. Problem Audit & Root Causes

Auditing `src/gui/assets/styles.css` (3,002 lines), `src/gui/assets/index.html` (1,933 lines), and DOM builders in `src/gui/assets/app.js` surfaced the following concrete defects:

1. **Inconsistent Design Tokens, Control Heights, Undefined Token & Dead CSS (`styles.css`):**
   - Spacing (`0.22rem`–`1.25rem`), radii (`5px`–`14px`), and control heights vary ad-hoc across panels.
   - `.openapi-auth-candidates .btn.is-active` (`styles.css:2847`) references undefined `--badge-running-bg`.
   - Dead selector `.extractor-row` (`styles.css:2677–2679`, `2997`) is unused (superseded by `.extractor-card` + `.extractor-main-row`).
   - Duplicate `@media (max-width: 960px)` blocks (`styles.css:948`, `2958`, `2979`) and duplicate `<details> summary::before` rules (`styles.css:1855–1863`, `2294–2302`).
2. **Topbar Wrapping & Misalignment (`.topbar`, `.topbar-controls`):**
   - Nested `flex-wrap` groups (`styles.css:278–288`, `390–395`) wrap `#workspace-nav`, `.progress-cluster`, and `.button-group` unevenly across `1040px–1360px` desktop widths, with mismatched control heights.
3. **Live Monitor Card Symmetry, Baselines & Tables (`styles.css`, `index.html`, `app.js`):**
   - **Orphan KPI cards:** `.kpi-grid` (`repeat(auto-fit, minmax(205px, 1fr))`, `styles.css:548`) renders 4 + 2 rows at typical desktop widths.
   - **Misaligned KPI baselines:** Multi-line labels (`Window Latency (p50 / p95 / p99)`) shift `.kpi-value` and `.kpi-sub` vertically relative to single-line cards.
   - **Unbalanced summary strips:** `.summary-stats-strip` (`repeat(auto-fit, minmax(120px, 1fr))`, `styles.css:626`) splits the 12-item Final Summary (`app.js:1312–1337`) into 7 + 5 and the 8-item Journey Summary (`app.js:965–974`) into 7 + 1.
   - **Premature table card-stacking:** `@container (width < 520px)` (`styles.css:844`) collapses 3–4 column breakdown tables (`HTTP Status Code Breakdown`, `Transport Error Breakdown`) into tall vertical cards inside the 2-column `.tables-grid` whenever the sidebar is open (~490px per half-width panel on a 1440px shell).
   - **Unaligned numeric/action columns:** Counts, RPS, latencies, percentages, and row action buttons default to `text-align: start` with inconsistent wrapping.
4. **Configuration Sidebar Hacks & Sub-Grid Drift (`index.html`, `styles.css`):**
   - `Method` / `Target URL` alignment relies on `<span class="hint" aria-hidden="true">&nbsp;</span>` (`index.html:236`) inside flex `.target-inputs-row`.
   - `.preset-actions` (5 buttons: `New`, `Save`, `Save As`, `Delete`, `Import OpenAPI…`) wraps unevenly (4 + 1 orphan).
   - `.auth-toggle-row` misaligns checkbox `Enable Auth Provider` against labeled `Auth Source` `<select>`.
   - `.auth-three-col` (`styles.css:2315`) leaves a trailing empty column when `#cfg-auth-token-regex-target-key-wrap` is `[hidden]`.
5. **Sequence Studio Grid Mismatches & Repeatable Rows (`index.html`, `styles.css`, `app.js`):**
   - **Broken 4-column grid for 3 fields:** `.studio-auth-top-grid` (`styles.css:2326`) specifies `auto minmax(170px, 0.9fr) 110px minmax(0, 1.8fr)` while `index.html:940–965` only contains 3 children (`Token Scope`, `Method`, `Token Endpoint URL`), squeezing `Token Endpoint URL` into `110px` and leaving an empty 4th track.
   - `.studio-preset-row` and `.studio-control-row` mix `flex-wrap` and `auto-fit` without balanced column tracks.
   - `.studio-auth-body-grid` (`auto-fit`) is overloaded for 2-, 3-, and 4-field groups (`index.html:974`, `1042`, `1076`, `1102`), causing trailing gaps (especially when `#studio-auth-file-json-path-wrap` is `[hidden]`).
   - `.studio-step-header-grid` (`styles.css:2280`) aligns bare `.check-toggle-label` checkboxes to `end`, offsetting them below neighboring `.control-input` midlines.
   - `Step URL or Relative Path` (`index.html:1301–1308`) puts its `.field-header-row` outside `<div class="field">`.
   - `#step-panel-flow` `.workload-grid` (`index.html:1383–1419`) becomes 5 visible items when `exact` or `range` status mode is chosen, creating an unbalanced orphan slot.
   - Repeatable rows (`.header-row`, `.auth-form-field-row`, `.extractor-main-row`, `.setup-extractor-row`, `.json-check-row`, `.init-var-row`) use disparate padding/borders/gaps and suffer from phantom trailing column gaps when optional buttons/inputs (`Show`/`Hide`, `expected` input) are `[hidden]`.
6. **History & Configurations + Modals (`index.html`, `styles.css`, `app.js`):**
   - `.history-toolbar`, `.about-changelog-toolbar`, and `.openapi-filter-bar` use ad-hoc flex/min-width values (`145px`–`240px`) instead of a shared filter-bar grid.
   - `.history-actions` wraps unevenly across rows (`Inspect`, `Load Config`, `JSON`, `CSV`, `PDF`, `Delete`).
   - `.openapi-options-grid` (`index.html:1791`) stacks 2 checkboxes awkwardly beside 2 labeled inputs; `.openapi-auth-grid` leaves an empty 2nd track when `#openapi-auth-token-url-wrap` is `[hidden]`.

---

## 2. Architecture & Design Decisions

All layout solutions use native, Baseline-compatible modern CSS (CSS Grid, Subgrid with same-cascade fallback, Container Queries, `:has()`, `:where()`, logical properties, `scrollbar-gutter: stable`, `overscroll-behavior: contain`) with zero external dependencies and 100% offline assets.

### 2.1 Standardized Design Token Scale (`:root` in `styles.css`)
Add compact layout tokens directly under `:root` alongside existing light/dark color tokens:
- **Spacing:** `--space-1: 0.25rem`, `--space-2: 0.5rem`, `--space-3: 0.75rem`, `--space-4: 1rem`, `--space-5: 1.25rem`.
- **Radii:** `--radius-sm: 6px`, `--radius-md: 8px`, `--radius-lg: 12px`, `--radius-pill: 999px`.
- **Control heights:** `--control-height-sm: 2rem` (32px for `.btn-sm`, row buttons), `--control-height-md: 2.25rem` (36px for `.btn`, `.control-input`, selects, inline toggle controls).
- **Typography:** `--text-xs: 0.72rem`, `--text-sm: 0.78rem`, `--text-md: 0.84rem`, `--text-base: 0.92rem`, `--text-lg: 1.08rem`.
- **Fix undefined token:** Replace `var(--badge-running-bg, var(--surface-elevated))` in `.openapi-auth-candidates .btn.is-active` with `var(--badge-info-bg)`.
- **Uniform control metrics:** Set `min-block-size: var(--control-height-md)` on single-line `.control-input` (`input`, `select`) and `.btn`, and `min-block-size: var(--control-height-sm)` on `.btn-sm`, so adjacent inputs, selects, buttons, and checkboxes align on identical heights.

### 2.2 Reusable Layout Primitives (`styles.css`)
- **Explicit responsive form grids:** `.grid-2` (`repeat(2, minmax(0, 1fr))`), `.grid-3` (`repeat(3, minmax(0, 1fr))`), `.grid-4` (`repeat(4, minmax(0, 1fr))`), with clean responsive collapse at `<= 960px` (`grid-4` -> 2 cols, `grid-3`/`grid-2` -> 1 col) and `<= 560px` (`1fr`).
- **Conditional hidden-column handling:** Use `:has(> [hidden])` on known conditional 2/3-field rows (`.auth-three-col`, `#studio-auth-source-file-wrap`, `.openapi-auth-grid`, `.about-changelog-toolbar`) so hiding an optional field never leaves an empty trailing track.
- **Unified filter toolbar primitive (`.filter-toolbar`):** Shared surface, padding, `align-items: end`, and explicit grid track structure reused by `.history-toolbar`, `.about-changelog-toolbar`, and `.openapi-filter-bar`.
- **Unified repeatable row primitive (`.repeat-row` + `.repeat-row-actions` + `.repeat-row-header`):** Shared row surface/padding/gap and grouped trailing action cluster (`Show`/`Hide` + `×`) so hidden reveal buttons never leave phantom grid gaps.
- **Scroll stability:** Apply `scrollbar-gutter: stable` and `overscroll-behavior: contain` to scrollable regions (`.table-wrapper`, `.studio-pipeline`, `.about-dialog-body`, `.openapi-ops-list`, `.openapi-selected-list`, `.openapi-preview-box`).

### 2.3 Topbar 3-Zone Grid
- Refactor `.topbar` to CSS Grid with explicit zones:
  - Wide (`>= 1220px`): `grid-template-columns: minmax(220px, 1fr) auto; align-items: center; gap: var(--space-3) var(--space-4);` with `.topbar-controls` as `display: grid; grid-auto-flow: column; grid-auto-columns: max-content; align-items: center; gap: var(--space-3);` (works cleanly both when `#workspace-nav` is visible in desktop/interactive mode and when `[hidden]` in CLI monitor mode).
  - Medium (`760px–1219px`): `.topbar` switches to a balanced 2-row grid (`brand` on row 1 left, `progress + actions` on row 1 right or dedicated row 2, `#workspace-nav` cleanly aligned without partial button-group wrapping).
  - Narrow (`< 760px`): single-column stack with full-width `.view-switcher` and balanced `.button-group`.
- Keep `min-inline-size: 0` on `.topbar-brand` and `.brand-info` so `.target-url` ellipsizes smoothly without breaking tracks.

### 2.4 Live Monitor: Container-Aware KPI Subgrid, Summary Strips & Tables
- **Container context on `.dashboard-main`:** Set `container: dashboard / inline-size;` so KPI and summary grids automatically rebalance whether `#config-sidebar` (`385px`) is open or collapsed.
- **KPI Grid (`.kpi-grid`, 6 cards):**
  - Default (`< 480px`): `1` column (6×1).
  - `@container dashboard (inline-size >= 480px)`: `2` columns (3×2).
  - `@container dashboard (inline-size >= 740px)`: `3` columns (2×3) — zero orphans on standard desktop with sidebar open (~999px) and medium screens.
  - `@container dashboard (inline-size >= 1340px)`: `6` columns (1×6) — full-width monitor when sidebar is collapsed (verify latency card legibility during visual check; keep 3×2 if 6-col crowds `0.00 / 0.00 / 0.00 ms`).
  - **Subgrid baseline alignment on `.kpi-card`:**
    ```css
    .kpi-card {
      grid-row: span 3;
      display: grid;
      grid-template-rows: auto 1fr auto; /* same-cascade fallback */
      grid-template-rows: subgrid;
      row-gap: var(--space-1);
      align-items: start;
    }
    ```
    All 6 cards share identical header, value, and footer row tracks per row so multi-line labels (`Window Latency (p50 / p95 / p99)`) never misalign neighboring values or footers.
- **Summary Stats Strips (`.summary-stats-strip`):**
  - Default (`#final-summary-grid`, 12 items): container-queried `2` cols (`< 440px`) → `3` cols (`>= 440px`) → `4` cols (`>= 640px`) → `6` cols (`>= 960px`) — every breakpoint divides 12 evenly!
  - Journey summary (`#journey-summary-grid`, 8 items): `2` cols (`< 560px`) → `4` cols (`>= 560px`) — divides 8 evenly (2×4) with zero orphan cards.
- **Tables (`.tables-grid`, `.data-table`, `.table-wrapper`):**
  - Keep compact breakdown tables (`.table-status`, `.table-errors`, `.table-headers`) as crisp horizontal tables down to `@container (width < 340px)` (only stacking on ultra-narrow viewports) instead of collapsing at `< 520px`.
  - Keep wide multi-column tables (`.table-steps`, `.table-review`, `.table-history`, `.table-configs`) switching to stacked cards at `@container (width < 600px)`.
  - Add `.col-num` (`text-align: end; font-variant-numeric: tabular-nums; white-space: nowrap;`) and `.col-actions` (`text-align: end; white-space: nowrap;`) on both `<th>` and `<td>` across Status, Errors, Per-Step Breakdown, History Runs, and History Configs tables (resetting cleanly in stacked-card mode).

### 2.5 Configuration Sidebar Cleanup
- **Remove `<span class="hint" aria-hidden="true">&nbsp;</span>` (`index.html:236`):**
  - Convert `.target-inputs-row` to CSS Grid: `grid-template-columns: 6.25rem minmax(0, 1fr); gap: var(--space-2); align-items: start;`.
  - **Pitfall check (`+ .error-msg`):** Because `styles.css:1430` relies on `.control-input:is(:user-invalid, .user-invalid-fallback) + .error-msg`, keep `<div class="error-msg">` immediately after `<input>`, and place `<span class="hint">` **after** `.error-msg` (order: `<label>` → `<input>` → `.error-msg` → `.hint`). `FormValidationController` references `#err-...` via `data-error` and hints via `aria-describedby` IDs, so accessibility and validation remain 100% intact while `<label>` and `<input>` align identically across `Method`, `Target URL`, and all 4 `.workload-grid` fields.
- **Preset actions bar (`.preset-actions`):**
  - Use a 4-column CSS Grid (`repeat(4, minmax(0, 1fr))`) for `New`, `Save`, `Save As`, `Delete`, with `#sidebar-import-openapi-btn` spanning full width (`grid-column: 1 / -1`) on row 2 as a clean secondary action bar.
  - Inside `#sequence-sidebar-summary .preset-actions` (2 buttons), use a 2-column grid (`grid-template-columns: minmax(0, 1.35fr) minmax(0, 1fr)`).
- **Auth / Setup / Auto-Export `<details>`:**
  - Unify `<details>` header/body spacing and remove duplicate `summary::before` rules.
  - Align `.auth-toggle-row` by giving `.check-toggle-label` `min-block-size: var(--control-height-md)` and `align-items: end` on `.auth-two-col`, so `Enable Auth Provider` aligns cleanly with the `Auth Source` `<select>` box.
  - Add `.auth-three-col:has(> [hidden]) { grid-template-columns: minmax(0, 1fr) 5.5rem; }` so hiding `Target Header / Path` leaves zero empty column.

### 2.6 Sequence Studio Grids & Repeatable Rows
- **Fix `.studio-auth-top-grid` (`styles.css:2326`):** Change from 4 columns to 3 explicit columns matching its 3 fields: `grid-template-columns: minmax(170px, 0.9fr) 6.5rem minmax(0, 2fr);` (`Token Scope` | `Method` | `Token Endpoint URL`).
- **Structure `.studio-preset-row` & `.studio-control-row`:**
  - `.studio-preset-row`: CSS Grid `grid-template-columns: minmax(220px, 1.1fr) minmax(200px, 1fr) auto; align-items: end; gap: var(--space-3);` (collapsing at `<= 1080px` to 2 cols + full-width actions row, `1fr` at `<= 640px`).
  - `.studio-control-row`: CSS Grid `grid-template-columns: minmax(220px, 2fr) repeat(4, minmax(110px, 1fr)); align-items: start; gap: var(--space-2);` (collapsing at `<= 960px` to 2 cols with Base URL spanning `1 / -1`, and `1fr` at `<= 560px`).
- **Replace overloaded `.studio-auth-body-grid`:**
  - Body Mode + Token Extractor + Extractor Path (`index.html:974`): explicit 3-column grid (`.grid-3` or weighted `minmax(150px, 1fr) minmax(150px, 1fr) minmax(200px, 1.4fr)`).
  - Expiry/TTL/Margin/Timeout (`index.html:1042`): explicit `.grid-4` (collapses 4 → 2 → 1).
  - File Source (`index.html:1076`): explicit 3-column grid with `:has(> [hidden])` collapsing cleanly to 2 columns (`minmax(0, 1.6fr) minmax(150px, 0.8fr)`) when `Token JSONPath` is hidden.
  - Variable Name + Token Injection (`index.html:1102`): explicit `.grid-2`.
- **Fix `.studio-step-header-grid` (`styles.css:2280`, `index.html:1265–1299`):**
  - Wrap the two toggles (`Use Auth Token`, `Enabled`) in a `.studio-step-toggles` flex group with `min-block-size: var(--control-height-md); align-items: center; gap: var(--space-3);` aligned to `end` in the grid so checkboxes center directly on the midline of `Step Name`, `Method`, and `Lifecycle Phase` controls.
- **Fix `Step URL or Relative Path` (`index.html:1301–1308`):**
  - Move `<div class="field-header-row">` inside `<div class="field">` and place `.hint` beneath `#step-url-input`.
- **Structure `#step-panel-flow` (`index.html:1383–1419`):**
  - Split into two clean sub-grids: Row 1 (`.step-status-grid`: Expected HTTP Status + conditional Exact/Range input, collapsing to 1 column when neither conditional field is shown via `:has()`) and Row 2 (`.grid-3`: On Step Failure | Think Time | Step Timeout Override).
- **Standardize repeatable editor rows (`styles.css` + minimal DOM wrapper in `app.js`):**
  - Unify `.header-row`, `.auth-form-field-row`, `.extractor-main-row`, `.setup-extractor-row`, `.json-check-row`, and `.init-var-row` on shared `.repeat-row` tokens (surface, border, radius, gap, aligned `min-block-size: var(--control-height-sm)`).
  - Group trailing row buttons (`Show`/`Hide` + `×`) into a `.repeat-row-actions` flex container inside `renderHeaderRows`, `renderAuthHeadersList`, `renderAuthFormFieldsList`, `renderStudioDefaultHeaders`, `renderStudioInitialVars`, and `renderStepHeaders` (`app.js`), eliminating hidden-column grid gaps.
  - Add `.json-check-row:has(> [hidden])` track adjustment so `Exists` mode (where `expected` input is hidden) spans cleanly without a gap before `×`.
  - Add optional subtle column header rows (`.repeat-row-header`) for populated lists (headers, extractors, initial vars, JSON assertions) rendered via safe DOM methods (`document.createElement` + `textContent`) in `app.js`.

### 2.7 History & Configurations + Modals + Visual Simplification
- **Unified filter toolbars:**
  - `.history-toolbar`: `display: grid; grid-template-columns: minmax(0, 1fr) auto; align-items: end; gap: var(--space-3);` with `.history-filters` as `grid-template-columns: minmax(220px, 1.8fr) minmax(160px, 0.8fr); gap: var(--space-2);`.
  - `.about-changelog-toolbar`: `display: grid; grid-template-columns: minmax(200px, 1.8fr) minmax(150px, 1fr) minmax(140px, 1fr) auto; align-items: end; gap: var(--space-2);` with `:has(> #about-changelog-reset-btn[hidden])` collapsing to 3 columns.
  - `.openapi-filter-bar`: align on shared `--space-2` / `align-items: end`.
- **History & Configs row actions:**
  - Right-align `.col-actions` and style `.history-actions` as `display: inline-flex; flex-wrap: nowrap; align-items: center; justify-content: flex-end; gap: var(--space-1);` on desktop (wrapping cleanly inside stacked cards at narrow container widths) so `Inspect`, `Load Config`, `JSON/CSV/PDF`, and `Delete` align uniformly down every row.
- **OpenAPI & About dialogs:**
  - Split `.openapi-options-grid` into a balanced 2-column row (`Target Server` | `Base URL Override`) plus a full-width 2-column inline checkbox bar (`.openapi-checkbox-row`, `grid-column: 1 / -1`) below them so checkboxes never sit misaligned beside labeled fields.
  - Add `.openapi-auth-grid:has(> #openapi-auth-token-url-wrap[hidden]) { grid-template-columns: 1fr; }` to eliminate the empty right column when `Token Endpoint URL` is hidden.
  - Reduce nested border clutter by softening inner panels/cards with subtle surface contrast (`--surface-muted` vs `--surface-card`), consistent radii (`--radius-md` / `--radius-lg`), and clean badge/pill vertical alignment in both light and dark themes.

---

## 3. File-by-File Implementation Plan

### 1. `src/gui/assets/styles.css`
- Add spacing, radius, control-height, and typography tokens to `:root`.
- Fix `.openapi-auth-candidates .btn.is-active` (`--badge-running-bg` → `--badge-info-bg`).
- Remove dead `.extractor-row` selector; consolidate duplicate `@media (max-width: 960px)` and `<details> summary::before` blocks.
- Add reusable primitives: `.grid-2`, `.grid-3`, `.grid-4`, `.col-num`, `.col-actions`, `.repeat-row`, `.repeat-row-actions`, `.repeat-row-header`, `.filter-toolbar`.
- Refactor `.topbar` and `.topbar-controls` into structured responsive CSS Grid zones.
- Add `container: dashboard / inline-size;` on `.dashboard-main`; update `.kpi-grid` (6/3/2/1 cols), `.kpi-card` (Subgrid with fallback), and `.summary-stats-strip` / `#journey-summary-grid` (6/4/3/2 and 4/2 cols).
- Scope `@container` table stacking so `.table-status`, `.table-errors`, and `.table-headers` stay tabular down to `< 340px`, while wide tables stack at `< 600px`; add `.col-num` and `.col-actions` rules.
- Refactor `.target-inputs-row`, `.preset-actions`, `.auth-toggle-row`, `.auth-three-col:has(> [hidden])`.
- Fix `.studio-auth-top-grid` (3 columns), `.studio-preset-row`, `.studio-control-row`, `.studio-auth-body-grid` replacements, `.studio-step-header-grid` / `.studio-step-toggles`, `.step-status-grid`, and all repeatable row classes.
- Unify `.history-toolbar`, `.history-actions`, `.about-changelog-toolbar`, `.openapi-options-grid`, `.openapi-auth-grid`, and dialog scroll stability (`scrollbar-gutter: stable`, `overscroll-behavior: contain`).
- **Preserve all CSS selectors asserted by `tests/gui_test.rs`:** `color-scheme: light dark;`, `.kpi-refresh-control`, `.kpi-cadence-pill`, `.history-configs-view`, `.badge-stopped`, `.changelog-scope-pill`, `.release-category-pill`, `.auth-details`, `.auth-test-result`, `.setup-details`, `.phase-badge`, `.flow-pill-auth`, `.flow-pill-no-auth`, `.openapi-dialog`, `.studio-topbar-panel.is-collapsed`, `.studio-topbar-compact-bar`, `.studio-topbar-body`, `.extractor-card`, `.dry-run-extract-chip`.

### 2. `src/gui/assets/index.html`
- Remove `<span class="hint" aria-hidden="true">&nbsp;</span>` in `#single-mode-fields`; reorder `.hint` after `.error-msg` inside `#single-mode-fields` and `.workload-grid` while preserving every `id`, `aria-describedby`, and `data-error`.
- Add `.col-num` and `.col-actions` classes to relevant `<th>` and placeholder `<td>` cells in `.table-status`, `.table-errors`, `.table-steps`, `.table-history`, and `.table-configs`.
- Add explicit grid classes (`.grid-2`, `.grid-3`, `.grid-4`, `.step-status-grid`) to Sequence Studio auth groups (`#studio-auth-details`) and Step Flow (`#step-panel-flow`).
- Wrap `Use Auth Token` and `Enabled` checkboxes in `.studio-step-toggles` inside `.studio-step-header-grid`.
- Move `Step URL or Relative Path` `.field-header-row` inside its `.field` wrapper and move `.hint` below `#step-url-input`.
- Update `.openapi-checkbox-stack` → `.openapi-checkbox-row` inside `.openapi-options-grid`.
- Preserve 100% of existing DOM IDs, ARIA attributes, `focusgroup` attributes, and offline invariants (zero `http://`/`https://` literals).

### 3. `src/gui/assets/app.js`
- Add `.col-num` / `.col-actions` classes to generated `<td>` cells in `renderStatusTable`, `renderErrorTable`, `renderStepBreakdownTable`, `renderRunHistoryTable`, and `renderHistoryConfigsTable`.
- Wrap trailing row action buttons (`revealBtn` + `removeBtn`) in `.repeat-row-actions` inside `renderHeaderRows`, `renderAuthHeadersList`, `renderAuthFormFieldsList`, `renderStudioDefaultHeaders`, `renderStudioInitialVars`, and `renderStepHeaders` to eliminate hidden-track grid gaps.
- Add compact `.repeat-row-header` labels via safe DOM creation (`document.createElement` + `textContent`) when repeatable lists have items.
- Maintain zero `innerHTML`, zero `window.confirm()`, zero `window.alert()`, and zero `http://`/`https://` literals.

### 4. `tests/gui_test.rs`
- Verify all existing assertions pass unchanged.
- Add focused static-asset regression assertions in `test_gui_static_assets_and_meta_header_redaction` (or a dedicated test):
  - `index.html` contains no `&nbsp;` spacer hack inside `.field-method`.
  - `styles.css` defines the core spacing/radius/control-height tokens (`--space-2`, `--radius-md`, `--control-height-md`) and does **not** reference undefined `--badge-running-bg`.
  - `styles.css` `.studio-auth-top-grid` uses a 3-column template (not the broken 4-column `auto minmax(170px, 0.9fr) 110px minmax(0, 1.8fr)`).
  - `styles.css` defines `.col-num` with `text-align: end`.

### 5. `docs/screenshots/`
- After visual verification via `cargo run -- --ui-serve --gui-port 0`, recapture key light and dark screenshots (Live Monitor + Config Sidebar, Sequence Studio, History & Configurations, About/OpenAPI modals) at standard desktop viewport (`1440×900`) and verify narrow (`768px`) and wide (`1600px`) layouts.

---

## 4. Verification Plan

1. **JavaScript syntax & invariant checks:**
   ```bash
   node --check src/gui/assets/app.js
   grep -nE "https?://" src/gui/assets/index.html src/gui/assets/styles.css src/gui/assets/app.js
   grep -nE "innerHTML|window\.confirm\(|window\.alert\(" src/gui/assets/app.js
   grep -n "badge-running-bg" src/gui/assets/styles.css
   ```
   Syntax check must exit `0`; all three invariant `grep` checks must return 0 matches.
2. **Rust GUI & full test suite:**
   ```bash
   cargo test --test gui_test
   cargo test
   ```
   Must pass with 0 failures.
3. **Interactive multi-viewport visual verification (Light & Dark themes):**
   - Run `cargo run -- --ui-serve --gui-port 0` and inspect in browser across **narrow (`768×900`)**, **standard desktop (`1440×900`, sidebar open AND collapsed)**, and **wide (`1680×1000`)** viewports in both **Light** and **Dark** themes:
     - Topbar zones align cleanly without ragged wrapping.
     - Live Monitor KPI grid has zero orphan cards and identical label/value/footer baselines across rows; Final Summary (12 items) and Journey Summary (8 items) have zero trailing gaps.
     - `HTTP Status Code Breakdown` and `Transport Error Breakdown` stay compact horizontal tables on standard desktop with right-aligned tabular numbers.
     - Config Sidebar Method + URL, 2×2 workload grid, 4+1 preset actions, and Auth/Setup/Auto-Export `<details>` align cleanly without spacer hacks or hidden-column gaps.
     - Sequence Studio `.studio-auth-top-grid` spans 3 well-proportioned columns, step header checkboxes align with inputs, `Step URL` label/button sits inside `.field`, and all repeatable rows align cleanly.
     - History & Configurations toolbars, right-aligned row actions, About Changelog toolbar, and OpenAPI Import dialog grids align cleanly with strong light/dark contrast.
   - Capture updated light/dark screenshots in `docs/screenshots/`.

---

## 5. Acceptance Criteria Checklist

- [x] Shared spacing, radius, control-height, typography, and responsive grid tokens/classes replace ad-hoc layout rules in `src/gui/assets/styles.css`, and `--badge-running-bg` is fixed.
- [x] Topbar, Config Sidebar, Live Monitor, Sequence Studio, History & Configurations, and About/OpenAPI dialogs align cleanly to explicit grids across narrow, standard desktop, and wide viewports with no orphan cards or empty trailing grid columns.
- [x] Broken `.studio-auth-top-grid` 4-column vs 3-child mismatch is fixed.
- [x] Spacer hack (`<span class="hint">&nbsp;</span>`) and misaligned label/checkbox rows are removed and aligned via CSS Grid.
- [x] Data tables use tabular numerals, right-aligned numeric columns (`.col-num`), consistent action column alignment (`.col-actions`), and keep compact breakdown tables tabular on standard desktop widths.
- [x] Repeatable editor rows (headers, form fields, extractors, assertions, initial variables) share a consistent, aligned grid layout with no hidden-column gaps.
- [x] Light and dark themes maintain strong contrast, clean visual hierarchy, and reduced visual clutter.
- [x] `node --check src/gui/assets/app.js`, `cargo test --test gui_test`, and `cargo test` pass with zero `innerHTML`, zero `window.confirm()`, and zero `http://`/`https://` literals in `src/gui/assets/`.
- [x] Updated light/dark screenshots captured in `docs/screenshots/`.
