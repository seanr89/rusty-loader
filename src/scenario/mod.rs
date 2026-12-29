//! Ordered multi-step API sequence configuration, static review, dry-run, and runtime execution support.

pub mod config;
pub mod dry_run;
pub mod extract;
pub mod template;
pub mod validate;

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};

use crate::config::BenchmarkConfigInput;

pub use config::{
    is_sensitive_var_name, redact_scenario_input, redact_step_input,
    sanitize_url_string_preserving_templates, scrub_sensitive_text, ApiStepInput, AssertionOutcome,
    CompiledBody, CompiledExtractor, CompiledExtractorSource, CompiledHeader, CompiledJsonCheck,
    CompiledScenario, CompiledStep, ExtractedVarOutcome, ExtractorSource, JsonCheckInput,
    JsonCheckOp, RequestMode, ScenarioConfigInput, ScenarioMetaSummary, ScenarioStepMeta,
    ScenarioVariableInput, StatusExpectation, StepAssertionsInput, StepEvaluationResult,
    StepExtractorInput, StepFailurePolicy, StepLifecyclePhase,
};
pub use dry_run::{
    execute_dry_run, execute_preflight_test, render_dry_run_report, render_preflight_report,
    resolve_cli_event_target, DryRunAssertionResult, DryRunExtractedVar, DryRunPhase,
    DryRunStepTrace, DryRunTraceReport, PreflightEventPhase, PreflightEventStatus,
    PreflightEventTrace, PreflightExecutionOutput, PreflightReport, PreflightTarget,
    PreflightTestOptions, DRY_RUN_OVERALL_TIMEOUT, DRY_RUN_PREVIEW_LIMIT,
    PREFLIGHT_MAX_CONCURRENCY, PREFLIGHT_OVERALL_TIMEOUT,
};
pub use extract::{
    extract_cookie_from_headers, json_value_to_string, parse_json_list_path, parse_json_path,
    CompiledRegexExtractor, JsonListPathExpr, JsonPathExpr, ListSelectionMode, RegexExtractTarget,
    SharedListPool, MAX_EXTRACTION_BODY_BYTES,
};
pub use template::{
    is_builtin_var, is_template_only_value, is_valid_var_name, parse_template, BuiltInVars,
    TemplatePart, TemplateString, BUILTIN_VARS,
};
pub use validate::{
    compile_scenario, compile_scenario_with_context, compile_single_setup, render_review_report,
    validate_scenario, validate_scenario_with_context, validate_single_with_auth_and_setup,
    CompiledSetup, ScenarioReviewReport, StepReviewItem,
};

fn normalize_setup_steps(steps: &mut [ApiStepInput]) {
    for step in steps {
        if step.phase == StepLifecyclePhase::Iteration {
            step.phase = StepLifecyclePhase::RunSetup;
        }
    }
}

/// Loads an ordered multi-step scenario JSON file into a [`BenchmarkConfigInput`].
///
/// Accepts either a full [`BenchmarkConfigInput`] envelope (with `scenario`) or a bare
/// [`ScenarioConfigInput`] document (`{ base_url, steps, ... }`), normalizing `mode` to
/// [`RequestMode::Sequence`].
pub fn load_scenario_file(path: &Path) -> Result<BenchmarkConfigInput> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read scenario file '{}'", path.display()))?;
    parse_scenario_json(&raw)
        .with_context(|| format!("failed to parse scenario JSON from '{}'", path.display()))
}

/// Parses raw JSON text as either a [`BenchmarkConfigInput`] envelope or a bare [`ScenarioConfigInput`].
pub fn parse_scenario_json(raw: &str) -> Result<BenchmarkConfigInput> {
    let value: serde_json::Value =
        serde_json::from_str(raw).context("invalid JSON syntax in scenario document")?;

    if value.get("scenario").is_some() {
        let mut cfg: BenchmarkConfigInput = serde_json::from_value(value)
            .context("invalid scenario benchmark envelope")?;
        cfg.mode = RequestMode::Sequence;
        if let Some(ref mut sc) = cfg.scenario {
            if cfg.auth.is_none() {
                cfg.auth = sc.auth.take();
            }
            if !sc.setup_steps.is_empty() {
                let mut hoisted = std::mem::take(&mut sc.setup_steps);
                normalize_setup_steps(&mut hoisted);
                cfg.setup_steps.extend(hoisted);
            }
        }
        normalize_setup_steps(&mut cfg.setup_steps);
        return Ok(cfg);
    }

    if value.get("steps").is_some() {
        let mut scenario: ScenarioConfigInput =
            serde_json::from_value(value).context("invalid scenario configuration object")?;
        let auth = scenario.auth.take();
        let mut setup_steps = std::mem::take(&mut scenario.setup_steps);
        normalize_setup_steps(&mut setup_steps);
        return Ok(BenchmarkConfigInput {
            mode: RequestMode::Sequence,
            auth,
            setup_steps,
            scenario: Some(scenario),
            ..Default::default()
        });
    }

    let mut cfg: BenchmarkConfigInput =
        serde_json::from_value(value).context("expected 'scenario' or 'steps' field in scenario JSON")?;
    if cfg.scenario.is_some() {
        cfg.mode = RequestMode::Sequence;
    }
    normalize_setup_steps(&mut cfg.setup_steps);
    Ok(cfg)
}
