# Implementation Plan: Fix `FormValidationController.clearFieldError` TypeError

- **Tracking Issue:** [seanr89/rusty-loader#30](https://github.com/seanr89/rusty-loader/issues/30)
- **Branch:** `fix/clear-field-error-validation` (branched from `main` at `f4753d9`)
- **Scope:** Client-side Sequence Studio & OpenAPI validation controller (`src/gui/assets/app.js`) and automated verification tests (`tests/gui_test.rs`)

---

## 1. Problem & Root Cause Analysis

When importing an OpenAPI specification into Sequence Studio (`append` or `replace`) or validating/editing a Sequence Studio scenario, sequence validation fails with a runtime `TypeError` displayed in `#studio-validation-banner`:

```text
Validation error: FormValidationController.clearFieldError is not a function. (In 'FormValidationController.clearFieldError(els.studioBaseUrl)', 'FormValidationController.clearFieldError' is undefined)
```

### Primary Root Cause

In `src/gui/assets/app.js` (lines `1759–1947`), `FormValidationController` only exports `{ init, setFieldError, syncAria }` (line `1946`) and does not define a `clearFieldError` method. However, three call sites invoke `FormValidationController.clearFieldError(els.studioBaseUrl)`:

1. `src/gui/assets/app.js:7768` — inside `runSequenceValidation(showBannerOnOk)` (`else if (showBannerOnOk)` branch when `data.valid` is true).
2. `src/gui/assets/app.js:7775` — inside `runSequenceValidation(showBannerOnOk)` (`else` branch when `data.valid` is true and `showBannerOnOk` is false — reached immediately after OpenAPI import on lines `9208` and `9216`, JSON scenario import on line `7602`, Refresh Review on line `8556`, and Dry Run pre-check on line `8560`).
3. `src/gui/assets/app.js:8277` — inside the `els.studioBaseUrl` `"input"` event listener.

Other call sites in `src/gui/assets/app.js` (e.g., lines `1973–1977`, `4642`, `4813`) clear field errors by passing an empty string to `FormValidationController.setFieldError(el, "")`.

### Secondary Findings Uncovered During Inspection

1. **Programmatic server errors on untouched fields outside `<form>` (`#studio-base-url`):**
   - `#studio-base-url` (`src/gui/assets/index.html:912`, `data-error="err-studio-base-url"`) lives inside `<section id="studio-topbar-panel">` (`index.html:848`) rather than `<form id="config-form">` (`index.html:217`).
   - In browsers supporting `:user-invalid`, `FormValidationController.setFieldError(els.studioBaseUrl, msg)` (`app.js:6168`) calls `el.setCustomValidity(msg)` without applying `.user-invalid-fallback`. If the user has not yet interacted with `#studio-base-url` (e.g., when validation is triggered programmatically via Validate / Dry Run / OpenAPI import), `:user-invalid` does not match, so neither the CSS error state (`.control-input:is(:user-invalid, .user-invalid-fallback)`) nor `aria-invalid="true"` / `aria-describedby` is updated.
   - `FormValidationController.init(...)` was only called for `els.configForm` (`app.js:4568`), leaving inputs inside `#studio-topbar-panel` without initial `aria-invalid="false"` or `blur`/`change`/`input` ARIA synchronization.
2. **Stale `studioBaseUrl` error on non-base-URL validation failures:**
   - In `runSequenceValidation` (`app.js:7758–7779`), when `!data.valid` fails due to a step, auth, or workload error (and `data.field_errors` does not include `"scenario.base_url"`), any prior error on `els.studioBaseUrl` is never cleared.

---

## 2. Proposed Solution & Design Decisions

### 1. Define and Export `clearFieldError(el)` on `FormValidationController`
- Add `clearFieldError(el)` inside `FormValidationController` (`src/gui/assets/app.js`) delegating to `setFieldError(el, "")`, and expose it in the returned API object:
  ```js
  function clearFieldError(el) {
    setFieldError(el, "");
  }

  return { init, setFieldError, clearFieldError, syncAria };
  ```
- **Why add `clearFieldError` instead of rewriting call sites:** Preserves a clean, symmetric, self-documenting, null-safe public API (`setFieldError` / `clearFieldError`) for callers and matches the three existing call sites without churn.

### 2. Support Programmatic Errors & Clearing Cleanly Outside `<form>`
Update `FormValidationController` so programmatic validation errors (such as server-returned `scenario.base_url` errors) display visually and announce via ARIA consistently across all browsers, even before user interaction:
- **`isElInvalid(el)` (`app.js:1801–1806`):**
  - When `supportsUserInvalid` is true, return `el.matches(":user-invalid") || el.classList.contains("user-invalid-fallback")`.
  - When `supportsUserInvalid` is false, keep returning `el.classList.contains("user-invalid-fallback")`.
- **`setFieldError(el, message)` (`app.js:1838–1863`):**
  - When `message` is truthy: keep `el.setCustomValidity(message)` and error-element DOM update (`errEl`), add `el.classList.add("user-invalid-fallback")` so the invalid border/message renders immediately even on untouched controls, and keep `dirtyState` + `updateFallbackState(el)` when `!supportsUserInvalid`.
  - When `message` is falsy: keep `el.setCustomValidity("")`, remove `el.classList.remove("user-invalid-fallback")`, call `updateFallbackState(el)` when `!supportsUserInvalid`, and call `syncAria(el, false)` to reset `aria-invalid="false"`, unlink `aria-describedby`, and clear `flagged` / `announced` / pending live-announcer timers.
- **`init(root)` `"input"` listener (`app.js:1887–1898`):**
  - Also call `el.classList.remove("user-invalid-fallback")` alongside `el.setCustomValidity("")` so typing into any field with a programmatic error immediately clears the visual fallback state as well as ARIA state.

### 3. Initialize `FormValidationController` on Sequence Studio Topbar
- Call `FormValidationController.init(els.studioTopbarPanel)` in `initStudioTopbarControls()` / `initInteractiveControls()` (`app.js:8283`) so `#studio-base-url` (and sibling topbar controls) starts with `aria-invalid="false"` and synchronizes ARIA attributes on `blur`, `input`, and `change`.

### 4. Clear Stale `studioBaseUrl` Errors When `scenario.base_url` Passes
- In `runSequenceValidation` (`app.js:7758–7779`), inside the `if (!data.valid)` branch, if `els.studioBaseUrl` exists and `!(data.field_errors && Object.prototype.hasOwnProperty.call(data.field_errors, "scenario.base_url"))`, call `FormValidationController.clearFieldError(els.studioBaseUrl)` before calling `expandStudioTopbarForErrors(data.field_errors)`.

---

## 3. File-by-File Implementation Plan

### 1. `src/gui/assets/app.js`
- **`FormValidationController` (`lines 1759–1947`):**
  - Update `isElInvalid(el)` to check `el.classList.contains("user-invalid-fallback")` in addition to `:user-invalid`.
  - Update `setFieldError(el, message)` to toggle `user-invalid-fallback` cleanly on error/clear while preserving `errEl` text formatting and `!supportsUserInvalid` fallback tracking.
  - Add `clearFieldError(el)` delegating to `setFieldError(el, "")`.
  - Update `init(root)`'s `"input"` handler to remove `user-invalid-fallback` when clearing custom validity.
  - Export `{ init, setFieldError, clearFieldError, syncAria }`.
- **`runSequenceValidation` (`lines 7735–7789`):**
  - Keep `FormValidationController.clearFieldError(els.studioBaseUrl)` in the valid branches (lines `7768`, `7775`).
  - Clear `els.studioBaseUrl` when `!data.valid` and `data.field_errors` has no `"scenario.base_url"` entry.
- **Studio initialization (`line 8283` / `initStudioTopbarControls`):**
  - Register `FormValidationController.init(els.studioTopbarPanel)`.

### 2. `tests/gui_test.rs`
- **`test_gui_static_assets_and_meta_header_redaction` (around lines `272–304`):**
  - Assert that `/assets/app.js` defines `function clearFieldError(` and exports `clearFieldError` on `FormValidationController`, and initializes `FormValidationController.init(els.studioTopbarPanel)`.
- **New regression test `test_gui_form_validation_controller_method_contract`:**
  - Inspect `src/gui/assets/app.js` to extract all `FormValidationController.<method>(` invocations and assert every invoked method name is present in `FormValidationController`'s exported `return { ... };` object literal. This prevents future undefined-method `TypeError` regressions across UI helpers.

---

## 4. Verification Plan

1. **JavaScript Syntax Check:**
   ```bash
   node --check src/gui/assets/app.js
   ```
   Must exit `0` with no syntax errors.

2. **Node.js Runtime Behavioral Check:**
   - Execute a quick Node.js verification script (with minimal DOM element/classList/attribute mocks) exercising `FormValidationController.setFieldError`, `FormValidationController.clearFieldError`, `FormValidationController.clearFieldError(null)`, and `syncAria` (`aria-invalid` and `aria-describedby` transitions).

3. **Rust Test Suite (`cargo test`):**
   ```bash
   cargo test
   ```
   - All existing unit and integration tests plus the new `FormValidationController` contract assertions in `tests/gui_test.rs` must pass with 0 failures.

4. **End-to-End UI Verification (`--ui-serve` / browser):**
   - Start `cargo run -- --ui-serve --gui-port 0` and open the URL in a headless/live browser:
     1. Open **Import OpenAPI…** in Sequence Studio, paste or load a sample OpenAPI spec, and click **Replace Sequence** (or **Append to Sequence**). Verify `runSequenceValidation` completes with zero `TypeError`s and no error banner.
     2. Enter an invalid Base URL (e.g., `not-a-url`) in `#studio-base-url` and click **Validate Sequence**. Verify `err-studio-base-url` displays and `aria-invalid="true"` is set.
     3. Edit `#studio-base-url` to `https://api.example.com`. Verify the error clears immediately (`aria-invalid="false"`, `.user-invalid-fallback` removed) without throwing.
     4. Re-click **Validate Sequence**. Verify the valid sequence notice banner renders cleanly.

---

## 5. Acceptance Criteria Checklist

- [ ] No `FormValidationController.clearFieldError is not a function` error occurs when importing an OpenAPI file or validating/editing a sequence in Sequence Studio.
- [ ] `studioBaseUrl` validation errors are properly displayed on invalid input/server error and cleared when validation succeeds or when the user edits the Base URL input.
- [ ] Covered by automated tests (`tests/gui_test.rs`) and runtime JS/UI verification.
