use std::collections::HashMap;
use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{Method, Url};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::auth::{
    compile_auth_config, redact_auth_config, AcquiredToken, AuthBodyMode, AuthConfigInput,
    AuthFormField, AuthMetaSummary, AuthScope, AuthSource, CompiledAuthConfig, StaticFileFormat,
    TokenExpiryPolicy, TokenInjection,
};
use crate::cli::{
    parse_duration, parse_header, parse_timeout, Cli, CliAuthFileFormat, CliAuthScope, HttpMethod,
};
use crate::os::OsLimits;
use crate::scenario::config::{
    is_sensitive_var_name, redact_step_input, sanitize_url_string_preserving_templates,
    ApiStepInput, CompiledBody, CompiledHeader, CompiledStep,
};
use crate::scenario::template::{is_template_only_value, parse_template, BuiltInVars, TemplateString};
use crate::scenario::validate::{
    compile_scenario_with_context, compile_single_setup, validate_scenario_with_context,
    validate_single_with_auth_and_setup, CompiledSetup,
};
use crate::scenario::{
    redact_scenario_input, CompiledScenario, ExtractorSource, RequestMode, ScenarioConfigInput,
    ScenarioMetaSummary, ScenarioReviewReport,
};

/// Errors that can occur when validating and constructing [`BenchmarkConfig`].
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("invalid target URL '{url}': {reason}")]
    InvalidUrl { url: String, reason: String },

    #[error("unsupported URL scheme '{scheme}': only 'http' and 'https' are supported")]
    UnsupportedScheme { scheme: String },

    #[error("concurrency must be greater than 0 (got {0})")]
    InvalidConcurrency(usize),

    #[error("benchmark duration must be greater than 0ms")]
    InvalidDuration,

    #[error("invalid duration: {0}")]
    InvalidDurationFormat(String),

    #[error("request timeout must be greater than 0ms")]
    InvalidTimeout,

    #[error("invalid timeout: {0}")]
    InvalidTimeoutFormat(String),

    #[error("ramp-up duration ({ramp_up:?}) cannot exceed total benchmark duration ({duration:?})")]
    RampUpExceedsDuration {
        ramp_up: Duration,
        duration: Duration,
    },

    #[error("invalid ramp-up duration: {0}")]
    InvalidRampUpFormat(String),

    #[error("{0}")]
    InvalidHeader(String),

    #[error("failed to read request body file '{path}': {source}")]
    BodyFileReadError {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("body file path after '@' cannot be empty")]
    EmptyBodyFilePath,

    #[error("invalid GUI bind IP address '{addr}': {reason}")]
    InvalidGuiBindAddress { addr: String, reason: String },

    #[error("invalid API sequence scenario: {0}")]
    InvalidScenario(String),
}

fn default_true() -> bool {
    true
}

fn default_method() -> HttpMethod {
    HttpMethod::Get
}

fn default_concurrency() -> usize {
    50
}

fn default_duration_str() -> String {
    "30s".to_string()
}

fn default_ramp_up_str() -> String {
    "0s".to_string()
}

fn default_timeout_str() -> String {
    "5000ms".to_string()
}

/// Serializable HTTP header entry used by interactive UI configs and saved presets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeaderEntry {
    pub name: String,
    pub value: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// How the request payload body is specified in [`BenchmarkConfigInput`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyMode {
    #[default]
    None,
    Raw,
    File,
}

/// Serializable, pre-validation benchmark configuration shared by UI forms, presets, and CLI adapters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BenchmarkConfigInput {
    #[serde(default)]
    pub mode: RequestMode,
    #[serde(default)]
    pub url: String,
    #[serde(default = "default_method")]
    pub method: HttpMethod,
    #[serde(default = "default_concurrency")]
    pub concurrency: usize,
    #[serde(default = "default_duration_str")]
    pub duration: String,
    #[serde(default = "default_ramp_up_str")]
    pub ramp_up: String,
    #[serde(default = "default_timeout_str")]
    pub timeout: String,
    #[serde(default)]
    pub headers: Vec<HeaderEntry>,
    #[serde(default)]
    pub body_mode: BodyMode,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub body_file: Option<PathBuf>,
    #[serde(default)]
    pub output_json: Option<PathBuf>,
    #[serde(default)]
    pub output_csv: Option<PathBuf>,
    #[serde(default)]
    pub output_pdf: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<AuthConfigInput>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub setup_steps: Vec<ApiStepInput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scenario: Option<ScenarioConfigInput>,
}

impl Default for BenchmarkConfigInput {
    fn default() -> Self {
        Self {
            mode: RequestMode::Single,
            url: String::new(),
            method: default_method(),
            concurrency: default_concurrency(),
            duration: default_duration_str(),
            ramp_up: default_ramp_up_str(),
            timeout: default_timeout_str(),
            headers: Vec::new(),
            body_mode: BodyMode::None,
            body: None,
            body_file: None,
            output_json: None,
            output_csv: None,
            output_pdf: None,
            auth: None,
            setup_steps: Vec::new(),
            scenario: None,
        }
    }
}

/// Structured validation result returned to interactive UI clients before starting a run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidationReport {
    pub valid: bool,
    pub field_errors: HashMap<String, String>,
    pub warnings: Vec<String>,
}

/// Validates a [`BenchmarkConfigInput`] and returns per-field errors plus OS limit warnings.
pub fn validate_input(
    input: &BenchmarkConfigInput,
    os_limits: Option<OsLimits>,
) -> ValidationReport {
    validate_input_with_review(input, os_limits).0
}

/// Validates a [`BenchmarkConfigInput`] and returns both [`ValidationReport`] and optional [`ScenarioReviewReport`].
pub fn validate_input_with_review(
    input: &BenchmarkConfigInput,
    os_limits: Option<OsLimits>,
) -> (ValidationReport, Option<ScenarioReviewReport>) {
    let mut field_errors = HashMap::new();
    let mut warnings = Vec::new();

    if input.concurrency == 0 {
        field_errors.insert(
            "concurrency".to_string(),
            ConfigError::InvalidConcurrency(input.concurrency).to_string(),
        );
    }

    let parsed_duration = match parse_duration(&input.duration) {
        Ok(d) if d.is_zero() => {
            field_errors.insert("duration".to_string(), ConfigError::InvalidDuration.to_string());
            None
        }
        Ok(d) => Some(d),
        Err(reason) => {
            field_errors.insert("duration".to_string(), reason);
            None
        }
    };

    let parsed_timeout = match parse_timeout(&input.timeout) {
        Ok(t) if t.is_zero() => {
            field_errors.insert("timeout".to_string(), ConfigError::InvalidTimeout.to_string());
            Duration::from_millis(5000)
        }
        Ok(t) => t,
        Err(reason) => {
            field_errors.insert("timeout".to_string(), reason);
            Duration::from_millis(5000)
        }
    };

    match parse_duration(&input.ramp_up) {
        Ok(ramp_up) => {
            if let Some(duration) = parsed_duration {
                if ramp_up > duration {
                    field_errors.insert(
                        "ramp_up".to_string(),
                        ConfigError::RampUpExceedsDuration { ramp_up, duration }.to_string(),
                    );
                }
            }
        }
        Err(reason) => {
            field_errors.insert("ramp_up".to_string(), reason);
        }
    }

    if input.mode == RequestMode::Sequence {
        let Some(ref scenario) = input.scenario else {
            field_errors.insert(
                "scenario.steps".to_string(),
                "sequence mode requires a scenario with at least one API step".to_string(),
            );
            return (
                ValidationReport {
                    valid: false,
                    field_errors,
                    warnings,
                },
                None,
            );
        };

        let (sc_report, mut review) = validate_scenario_with_context(
            scenario,
            input.auth.as_ref(),
            &input.setup_steps,
            parsed_timeout,
            input.concurrency,
            os_limits,
        );
        for (k, v) in sc_report.field_errors {
            field_errors.insert(k, v);
        }
        warnings.extend(sc_report.warnings);
        review.valid = field_errors.is_empty() && review.valid;

        return (
            ValidationReport {
                valid: field_errors.is_empty(),
                field_errors,
                warnings,
            },
            Some(review),
        );
    }

    let has_auth_or_setup =
        input.auth.as_ref().is_some_and(|a| a.enabled) || !input.setup_steps.is_empty();
    if has_auth_or_setup {
        let (sc_report, mut review) = validate_single_with_auth_and_setup(
            &input.url,
            input.method,
            &input.headers,
            input.body_mode,
            input.body.as_deref(),
            input.body_file.as_deref(),
            input.auth.as_ref(),
            &input.setup_steps,
            parsed_timeout,
            input.concurrency,
            os_limits,
        );
        for (k, v) in sc_report.field_errors {
            field_errors.insert(k, v);
        }
        warnings.extend(sc_report.warnings);
        review.valid = field_errors.is_empty() && review.valid;

        return (
            ValidationReport {
                valid: field_errors.is_empty(),
                field_errors,
                warnings,
            },
            Some(review),
        );
    }

    if let Err(err) = validate_target_url(&input.url) {
        field_errors.insert("url".to_string(), err.to_string());
    }

    for (idx, entry) in input.headers.iter().enumerate() {
        if !entry.enabled {
            continue;
        }
        if let Err(err) = validate_header_entry(&entry.name, &entry.value) {
            field_errors.insert(format!("headers.{idx}"), err.to_string());
        }
    }

    if input.body_mode == BodyMode::File {
        match input.body_file.as_ref() {
            None => {
                field_errors.insert(
                    "body_file".to_string(),
                    "select a request payload file".to_string(),
                );
            }
            Some(path) => {
                let path_str = path.to_string_lossy();
                let trimmed = path_str.trim();
                if trimmed.is_empty() {
                    field_errors.insert(
                        "body_file".to_string(),
                        "request body file path cannot be empty".to_string(),
                    );
                } else {
                    match fs::metadata(trimmed) {
                        Ok(meta) if meta.is_dir() => {
                            field_errors.insert(
                                "body_file".to_string(),
                                format!("'{trimmed}' is a directory, expected a file"),
                            );
                        }
                        Ok(_) => {
                            if let Err(err) = fs::File::open(trimmed) {
                                field_errors.insert(
                                    "body_file".to_string(),
                                    format!("cannot open '{trimmed}': {err}"),
                                );
                            }
                        }
                        Err(err) => {
                            field_errors.insert(
                                "body_file".to_string(),
                                format!("cannot access '{trimmed}': {err}"),
                            );
                        }
                    }
                }
            }
        }
    }

    if let Some(limits) = os_limits {
        let estimated_fds = (input.concurrency as u64).saturating_mul(2).saturating_add(128);
        if !limits.is_sufficient() || estimated_fds > limits.soft_limit {
            warnings.push(format!(
                "OS open file limit is {} (concurrency {} needs ~{} descriptors, recommended >= {}). Run 'ulimit -n 65536' if running from a terminal.",
                limits.soft_limit,
                input.concurrency,
                estimated_fds,
                limits.recommended_min
            ));
        }
    }

    (
        ValidationReport {
            valid: field_errors.is_empty(),
            field_errors,
            warnings,
        },
        None,
    )
}

pub(crate) fn validate_target_url(raw_url: &str) -> Result<Url, ConfigError> {
    let trimmed = raw_url.trim();
    let parsed_url = Url::parse(trimmed).map_err(|e| ConfigError::InvalidUrl {
        url: raw_url.to_string(),
        reason: e.to_string(),
    })?;

    let scheme = parsed_url.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(ConfigError::UnsupportedScheme {
            scheme: scheme.to_string(),
        });
    }

    if parsed_url.host_str().is_none() {
        return Err(ConfigError::InvalidUrl {
            url: raw_url.to_string(),
            reason: "missing host".to_string(),
        });
    }

    Ok(parsed_url)
}

pub(crate) fn validate_header_entry(
    name: &str,
    value: &str,
) -> Result<(HeaderName, HeaderValue), ConfigError> {
    let name_trimmed = name.trim();
    if name_trimmed.is_empty() {
        return Err(ConfigError::InvalidHeader(
            "header name cannot be empty".to_string(),
        ));
    }

    let header_name = HeaderName::from_str(name_trimmed).map_err(|e| {
        ConfigError::InvalidHeader(format!("invalid header name '{name_trimmed}': {e}"))
    })?;

    let value_trimmed = value.trim();
    let header_value = HeaderValue::from_str(value_trimmed).map_err(|e| {
        ConfigError::InvalidHeader(format!("invalid header value for '{name_trimmed}': {e}"))
    })?;

    Ok((header_name, header_value))
}

/// Returns `true` if the HTTP header name likely carries credentials, tokens, or secrets.
pub fn is_sensitive_header(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "authorization"
            | "proxy-authorization"
            | "cookie"
            | "set-cookie"
            | "x-api-key"
            | "api-key"
            | "x-auth-token"
    ) || lower.contains("token")
        || lower.contains("secret")
        || lower.contains("password")
        || lower.contains("credential")
        || lower.contains("key")
}

/// Redacts embedded userinfo (`username:password@`) from a URL string when valid.
pub fn sanitize_url(url: &Url) -> String {
    let mut sanitized = url.clone();
    if !sanitized.username().is_empty() {
        let _ = sanitized.set_username("REDACTED");
    }
    if sanitized.password().is_some() {
        let _ = sanitized.set_password(Some("REDACTED"));
    }
    sanitized.to_string()
}

const REDACTED_VALUE: &str = "[REDACTED]";

/// Clones `headers` into a map while replacing sensitive header values with `"[REDACTED]"`.
pub fn redact_headers(headers: &HeaderMap) -> HashMap<String, String> {
    let mut sanitized = HashMap::new();
    for (name, value) in headers {
        let key = name.as_str().to_string();
        let val = if is_sensitive_header(name.as_str()) {
            REDACTED_VALUE.to_string()
        } else {
            value
                .to_str()
                .map(str::to_string)
                .unwrap_or_else(|_| "[BINARY]".to_string())
        };
        sanitized.insert(key, val);
    }
    sanitized
}

/// Redacts sensitive header values, embedded URL userinfo, auth credentials, setup steps, and scenario inputs in a [`BenchmarkConfigInput`].
pub fn redact_config_input(input: &BenchmarkConfigInput) -> BenchmarkConfigInput {
    let mut redacted = input.clone();
    redacted.url = sanitize_url_string_preserving_templates(&input.url);
    for header in &mut redacted.headers {
        if is_sensitive_header(&header.name)
            && !header.value.is_empty()
            && !is_template_only_value(&header.value)
        {
            header.value = REDACTED_VALUE.to_string();
        }
    }
    if let Some(ref auth) = input.auth {
        redacted.auth = Some(redact_auth_config(auth));
    }
    for step in &mut redacted.setup_steps {
        redact_step_input(step);
    }
    if let Some(ref sc) = input.scenario {
        redacted.scenario = Some(redact_scenario_input(sc));
    }
    redacted
}

fn read_body_file(raw_path: &str) -> Result<String, ConfigError> {
    let trimmed_path = raw_path.trim();
    if trimmed_path.is_empty() {
        return Err(ConfigError::EmptyBodyFilePath);
    }
    fs::read_to_string(trimmed_path).map_err(|source| ConfigError::BodyFileReadError {
        path: trimmed_path.to_string(),
        source,
    })
}

/// Validated configuration for the embedded real-time GUI monitoring server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuiConfig {
    pub enabled: bool,
    pub port: u16,
    pub bind_addr: IpAddr,
    pub open_browser: bool,
    pub keep_alive: bool,
}

impl Default for GuiConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: 8080,
            bind_addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
            open_browser: false,
            keep_alive: false,
        }
    }
}

impl GuiConfig {
    /// Validates and constructs [`GuiConfig`] from parsed [`Cli`] arguments.
    pub fn from_cli(cli: &Cli) -> Result<Self, ConfigError> {
        let bind_addr = cli.gui_bind.trim().parse::<IpAddr>().map_err(|e| {
            ConfigError::InvalidGuiBindAddress {
                addr: cli.gui_bind.clone(),
                reason: e.to_string(),
            }
        })?;

        Ok(Self {
            enabled: cli.gui,
            port: cli.gui_port,
            bind_addr,
            open_browser: cli.gui_open,
            keep_alive: cli.gui_keep_alive,
        })
    }

    /// Returns the resolved [`SocketAddr`] (`bind_addr:port`) for the GUI HTTP server.
    pub fn socket_addr(&self) -> SocketAddr {
        SocketAddr::new(self.bind_addr, self.port)
    }
}

/// Compiled Single-Request target supporting `{{variable}}` interpolation and static fast path.
#[derive(Debug, Clone)]
pub struct CompiledSingleTarget {
    pub method: Method,
    pub url_template: TemplateString,
    pub headers: Vec<CompiledHeader>,
    pub body: Option<CompiledBody>,
    pub is_static_fast_path: bool,
}

impl CompiledSingleTarget {
    /// Compiles a Single-Request target from URL, header entries, and optional body text.
    pub fn compile(
        method: Method,
        raw_url: &str,
        headers_input: &[HeaderEntry],
        body: Option<&str>,
    ) -> Result<Self, ConfigError> {
        let url_template =
            parse_template(raw_url.trim()).map_err(ConfigError::InvalidScenario)?;
        let _ = validate_target_url(&url_template.render_with_dummy())?;

        let mut compiled_headers = Vec::new();
        for entry in headers_input {
            if !entry.enabled {
                continue;
            }
            let name_trimmed = entry.name.trim();
            if name_trimmed.is_empty() {
                return Err(ConfigError::InvalidHeader(
                    "header name cannot be empty".to_string(),
                ));
            }
            let header_name = HeaderName::from_str(name_trimmed).map_err(|e| {
                ConfigError::InvalidHeader(format!("invalid header name '{name_trimmed}': {e}"))
            })?;
            let value_template =
                parse_template(entry.value.trim()).map_err(ConfigError::InvalidScenario)?;
            let _ = HeaderValue::from_str(value_template.render_with_dummy().trim()).map_err(
                |e| {
                    ConfigError::InvalidHeader(format!(
                        "invalid header value for '{name_trimmed}': {e}"
                    ))
                },
            )?;
            compiled_headers.push(CompiledHeader {
                name: header_name,
                value_template,
                sensitive: is_sensitive_header(name_trimmed),
            });
        }

        let compiled_body = match body {
            Some(raw) if !raw.is_empty() => {
                Some(CompiledBody::Text(parse_template(raw).map_err(ConfigError::InvalidScenario)?))
            }
            _ => None,
        };

        let is_static_fast_path = url_template.is_static()
            && compiled_headers.iter().all(|h| h.value_template.is_static())
            && compiled_body.as_ref().is_none_or(|b| match b {
                CompiledBody::Text(t) => t.is_static(),
                CompiledBody::Binary(_) => true,
            });

        Ok(Self {
            method,
            url_template,
            headers: compiled_headers,
            body: compiled_body,
            is_static_fast_path,
        })
    }

    /// Builds a [`reqwest::Request`] for a dynamic Single-Request execution.
    pub fn build_request(
        &self,
        vars: &HashMap<String, String>,
        built_ins: &BuiltInVars,
        auth_cfg: Option<&CompiledAuthConfig>,
        token: Option<&AcquiredToken>,
    ) -> Result<reqwest::Request, String> {
        let auth_overlay = match (auth_cfg, token) {
            (Some(cfg), Some(tok)) => Some((cfg.variable_name.as_str(), tok.raw_token.as_str())),
            _ => None,
        };

        let rendered_url = self
            .url_template
            .render_with_extra(vars, built_ins, auth_overlay);
        let parsed_url = Url::parse(&rendered_url)
            .map_err(|err| format!("failed to build URL '{rendered_url}': {err}"))?;

        let mut request = reqwest::Request::new(self.method.clone(), parsed_url);
        let mut resolved_headers = HeaderMap::with_capacity(self.headers.len() + 1);
        for hdr in &self.headers {
            let rendered_val = hdr
                .value_template
                .render_with_extra(vars, built_ins, auth_overlay);
            let val = HeaderValue::from_str(rendered_val.trim()).map_err(|err| {
                format!(
                    "invalid rendered value for header '{}': {err}",
                    hdr.name.as_str()
                )
            })?;
            resolved_headers.append(hdr.name.clone(), val);
        }
        if !resolved_headers.is_empty() {
            *request.headers_mut() = resolved_headers;
        }

        if let Some(ref body_tpl) = self.body {
            match body_tpl {
                CompiledBody::Text(tpl) => {
                    let rendered = tpl.render_with_extra(vars, built_ins, auth_overlay);
                    *request.body_mut() = Some(reqwest::Body::from(rendered));
                }
                CompiledBody::Binary(bytes) => {
                    *request.body_mut() = Some(reqwest::Body::from(bytes.clone()));
                }
            }
        }

        if let (Some(cfg), Some(tok)) = (auth_cfg, token) {
            cfg.injection.apply_to_request(&mut request, tok);
        }

        Ok(request)
    }
}

/// Strongly typed, validated runtime configuration for a benchmark run.
#[derive(Debug, Clone)]
pub struct BenchmarkConfig {
    pub url: Url,
    pub concurrency: usize,
    pub duration: Duration,
    pub method: Method,
    pub headers: HeaderMap,
    pub body: Option<String>,
    pub timeout: Duration,
    pub ramp_up: Duration,
    pub output_json: Option<PathBuf>,
    pub output_csv: Option<PathBuf>,
    pub output_pdf: Option<PathBuf>,
    pub scenario: Option<Arc<CompiledScenario>>,
    pub auth: Option<Arc<CompiledAuthConfig>>,
    pub single_target: Option<Arc<CompiledSingleTarget>>,
    pub setup: Option<Arc<CompiledSetup>>,
}

impl BenchmarkConfig {
    #[allow(clippy::too_many_arguments)]
    fn build_from_parts(
        raw_url: &str,
        concurrency: usize,
        duration: Duration,
        timeout: Duration,
        ramp_up: Duration,
        method: HttpMethod,
        headers: HeaderMap,
        body: Option<String>,
        output_json: Option<PathBuf>,
        output_csv: Option<PathBuf>,
        output_pdf: Option<PathBuf>,
        auth: Option<Arc<CompiledAuthConfig>>,
        single_target: Option<Arc<CompiledSingleTarget>>,
        setup: Option<Arc<CompiledSetup>>,
    ) -> Result<Self, ConfigError> {
        let parsed_url = if single_target.is_some() {
            let tpl = parse_template(raw_url.trim()).map_err(ConfigError::InvalidScenario)?;
            let dummy = validate_target_url(&tpl.render_with_dummy())?;
            Url::parse(raw_url.trim()).unwrap_or(dummy)
        } else {
            validate_target_url(raw_url)?
        };

        if concurrency == 0 {
            return Err(ConfigError::InvalidConcurrency(concurrency));
        }

        if duration.is_zero() {
            return Err(ConfigError::InvalidDuration);
        }

        if timeout.is_zero() {
            return Err(ConfigError::InvalidTimeout);
        }

        if ramp_up > duration {
            return Err(ConfigError::RampUpExceedsDuration { ramp_up, duration });
        }

        Ok(Self {
            url: parsed_url,
            concurrency,
            duration,
            method: Method::from(method),
            headers,
            body,
            timeout,
            ramp_up,
            output_json,
            output_csv,
            output_pdf,
            scenario: None,
            auth,
            single_target,
            setup,
        })
    }

    /// Validates and converts parsed [`Cli`] arguments into a [`BenchmarkConfig`].
    pub fn from_cli(cli: Cli) -> Result<Self, ConfigError> {
        let _ = GuiConfig::from_cli(&cli)?;

        let mut headers = HeaderMap::new();
        let mut header_entries = Vec::with_capacity(cli.headers.len());
        for raw_header in &cli.headers {
            let (name, value) =
                parse_header(raw_header).map_err(ConfigError::InvalidHeader)?;
            header_entries.push(HeaderEntry {
                name: name.as_str().to_string(),
                value: value.to_str().unwrap_or("").to_string(),
                enabled: true,
            });
            headers.append(name, value);
        }

        let body = match cli.body {
            Some(ref raw_body) => {
                if let Some(file_path) = raw_body.strip_prefix('@') {
                    Some(read_body_file(file_path)?)
                } else {
                    Some(raw_body.clone())
                }
            }
            None => None,
        };

        let auth_input = auth_input_from_cli(&cli)?;
        let compiled_auth = match auth_input {
            Some(ref auth_cfg) => Some(Arc::new(
                compile_auth_config(auth_cfg, None, Some(&cli.url), cli.timeout)
                    .map_err(ConfigError::InvalidScenario)?,
            )),
            None => None,
        };

        let has_templates = cli.url.contains("{{")
            || header_entries.iter().any(|h| h.value.contains("{{"))
            || body.as_deref().is_some_and(|b| b.contains("{{"));

        let single_target = if compiled_auth.is_some() || has_templates {
            Some(Arc::new(CompiledSingleTarget::compile(
                Method::from(cli.method),
                &cli.url,
                &header_entries,
                body.as_deref(),
            )?))
        } else {
            None
        };

        Self::build_from_parts(
            &cli.url,
            cli.concurrency,
            cli.duration,
            cli.timeout,
            cli.ramp_up,
            cli.method,
            headers,
            body,
            cli.output_json,
            cli.output_csv,
            cli.output_pdf,
            compiled_auth,
            single_target,
            None,
        )
    }

    /// Validates and converts an interactive [`BenchmarkConfigInput`] into a [`BenchmarkConfig`].
    pub fn from_input(input: BenchmarkConfigInput) -> Result<Self, ConfigError> {
        let duration =
            parse_duration(&input.duration).map_err(ConfigError::InvalidDurationFormat)?;
        let timeout = parse_timeout(&input.timeout).map_err(ConfigError::InvalidTimeoutFormat)?;
        let ramp_up =
            parse_duration(&input.ramp_up).map_err(ConfigError::InvalidRampUpFormat)?;

        if input.concurrency == 0 {
            return Err(ConfigError::InvalidConcurrency(input.concurrency));
        }
        if duration.is_zero() {
            return Err(ConfigError::InvalidDuration);
        }
        if timeout.is_zero() {
            return Err(ConfigError::InvalidTimeout);
        }
        if ramp_up > duration {
            return Err(ConfigError::RampUpExceedsDuration { ramp_up, duration });
        }

        if input.mode == RequestMode::Sequence {
            let scenario_input = input.scenario.ok_or_else(|| {
                ConfigError::InvalidScenario("missing sequence scenario configuration".to_string())
            })?;
            let effective_auth = input
                .auth
                .as_ref()
                .or(scenario_input.auth.as_ref())
                .filter(|a| a.enabled)
                .cloned();
            let compiled = compile_scenario_with_context(
                &scenario_input,
                input.auth.as_ref(),
                &input.setup_steps,
                timeout,
            )?;
            let compiled_auth = match effective_auth {
                Some(ref auth_cfg) => Some(Arc::new(
                    compile_auth_config(
                        auth_cfg,
                        compiled.base_url.as_deref(),
                        None,
                        timeout,
                    )
                    .map_err(ConfigError::InvalidScenario)?,
                )),
                None => None,
            };
            let first_step = compiled.steps.first().ok_or_else(|| {
                ConfigError::InvalidScenario("sequence must contain at least one enabled step".to_string())
            })?;
            let placeholder_url = Url::parse(&first_step.url_template.render_with_dummy())
                .or_else(|_| Url::parse("http://localhost/"))
                .map_err(|err| ConfigError::InvalidScenario(err.to_string()))?;

            return Ok(Self {
                url: placeholder_url,
                concurrency: input.concurrency,
                duration,
                method: first_step.method.clone(),
                headers: HeaderMap::new(),
                body: None,
                timeout,
                ramp_up,
                output_json: input.output_json,
                output_csv: input.output_csv,
                output_pdf: input.output_pdf,
                scenario: Some(Arc::new(compiled)),
                auth: compiled_auth,
                single_target: None,
                setup: None,
            });
        }

        let has_auth = input.auth.as_ref().is_some_and(|a| a.enabled);
        let has_setup = !input.setup_steps.is_empty();

        if has_auth || has_setup {
            let (report, _) = validate_single_with_auth_and_setup(
                &input.url,
                input.method,
                &input.headers,
                input.body_mode,
                input.body.as_deref(),
                input.body_file.as_deref(),
                input.auth.as_ref(),
                &input.setup_steps,
                timeout,
                input.concurrency,
                None,
            );
            if !report.valid {
                let first_err = report
                    .field_errors
                    .values()
                    .next()
                    .cloned()
                    .unwrap_or_else(|| "invalid benchmark configuration".to_string());
                return Err(ConfigError::InvalidScenario(first_err));
            }
        }

        let body = match input.body_mode {
            BodyMode::None => None,
            BodyMode::Raw => input.body.filter(|raw| !raw.is_empty()),
            BodyMode::File => {
                let path = input
                    .body_file
                    .as_ref()
                    .map(|p| p.to_string_lossy().into_owned())
                    .ok_or(ConfigError::EmptyBodyFilePath)?;
                Some(read_body_file(&path)?)
            }
        };

        let compiled_auth = match input.auth.as_ref().filter(|a| a.enabled) {
            Some(auth_cfg) => Some(Arc::new(
                compile_auth_config(auth_cfg, None, Some(&input.url), timeout)
                    .map_err(ConfigError::InvalidScenario)?,
            )),
            None => None,
        };

        let compiled_setup = if has_setup {
            let s = compile_single_setup(&input.setup_steps, &input.url)?;
            (!s.run_setup_steps.is_empty() || !s.vu_setup_steps.is_empty()).then(|| Arc::new(s))
        } else {
            None
        };

        let has_templates = input.url.contains("{{")
            || input.headers.iter().any(|h| h.enabled && h.value.contains("{{"))
            || body.as_deref().is_some_and(|b| b.contains("{{"));

        let mut headers = HeaderMap::new();
        for entry in &input.headers {
            if !entry.enabled {
                continue;
            }
            if has_templates || has_auth || has_setup {
                let tpl = parse_template(entry.value.trim()).map_err(ConfigError::InvalidScenario)?;
                let (name, value) = validate_header_entry(&entry.name, &tpl.render_with_dummy())?;
                if tpl.is_static() {
                    headers.append(name, value);
                } else if let Ok(raw_hv) = HeaderValue::from_str(entry.value.trim()) {
                    headers.append(name, raw_hv);
                }
            } else {
                let (name, value) = validate_header_entry(&entry.name, &entry.value)?;
                headers.append(name, value);
            }
        }

        let single_target = if has_auth || compiled_setup.is_some() || has_templates {
            Some(Arc::new(CompiledSingleTarget::compile(
                Method::from(input.method),
                &input.url,
                &input.headers,
                body.as_deref(),
            )?))
        } else {
            None
        };

        Self::build_from_parts(
            &input.url,
            input.concurrency,
            duration,
            timeout,
            ramp_up,
            input.method,
            headers,
            body,
            input.output_json,
            input.output_csv,
            input.output_pdf,
            compiled_auth,
            single_target,
            compiled_setup,
        )
    }

    /// Returns `true` when this benchmark runs an ordered multi-step API sequence.
    pub fn is_sequence(&self) -> bool {
        self.scenario.is_some()
    }

    /// Returns `true` when Single-Request mode requires dynamic per-request template/token rendering.
    pub fn uses_dynamic_single_target(&self) -> bool {
        self.auth.is_some()
            || self.setup.is_some()
            || self
                .single_target
                .as_ref()
                .is_some_and(|t| !t.is_static_fast_path)
    }

    /// Returns the compiled `RunSetup` steps for either Sequence or Single-Request mode.
    pub fn run_setup_steps(&self) -> &[CompiledStep] {
        if let Some(ref sc) = self.scenario {
            &sc.run_setup_steps
        } else if let Some(ref setup) = self.setup {
            &setup.run_setup_steps
        } else {
            &[]
        }
    }

    /// Returns the compiled `VuSetup` steps for either Sequence or Single-Request mode.
    pub fn vu_setup_steps(&self) -> &[CompiledStep] {
        if let Some(ref sc) = self.scenario {
            &sc.vu_setup_steps
        } else if let Some(ref setup) = self.setup {
            &setup.vu_setup_steps
        } else {
            &[]
        }
    }

    /// Returns the total count of enabled setup steps (`RunSetup` + `VuSetup`).
    pub fn setup_step_count(&self) -> usize {
        self.run_setup_steps().len() + self.vu_setup_steps().len()
    }

    /// Returns static initial variables when executing in sequence mode.
    pub fn initial_variables(&self) -> &[(String, String, bool)] {
        self.scenario
            .as_ref()
            .map(|s| s.initial_variables.as_slice())
            .unwrap_or(&[])
    }

    /// Returns the number of distinct HTTP origins targeted by this benchmark (>= 1).
    pub fn unique_host_count(&self) -> usize {
        let base = self
            .scenario
            .as_ref()
            .map(|s| s.unique_host_count.max(1))
            .unwrap_or(1);
        let setup_hosts = self
            .setup
            .as_ref()
            .map(|s| s.unique_host_count)
            .unwrap_or(0);
        base.max(setup_hosts).max(1)
    }

    /// Returns redacted scenario step metadata when executing in sequence mode.
    pub fn scenario_meta(&self) -> Option<ScenarioMetaSummary> {
        self.scenario.as_ref().map(|s| s.meta_summary())
    }

    /// Returns redacted authentication summary metadata when auth is enabled.
    pub fn auth_meta(&self) -> Option<AuthMetaSummary> {
        self.auth.as_ref().map(|a| a.meta_summary())
    }

    /// Returns the resolved request body as a byte slice, if configured.
    pub fn body_bytes(&self) -> Option<&[u8]> {
        self.body.as_deref().map(str::as_bytes)
    }
}

/// Parses optional `--auth-*` CLI flags into an [`AuthConfigInput`].
pub fn auth_input_from_cli(cli: &Cli) -> Result<Option<AuthConfigInput>, ConfigError> {
    let url_opt = cli
        .auth_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let token_opt = cli
        .auth_token
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let file_opt = cli
        .auth_file
        .as_ref()
        .filter(|p| !p.to_string_lossy().trim().is_empty());
    let env_opt = cli
        .auth_env
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let selected_count = usize::from(url_opt.is_some())
        + usize::from(token_opt.is_some())
        + usize::from(file_opt.is_some())
        + usize::from(env_opt.is_some());

    if selected_count == 0 {
        return Ok(None);
    }
    if selected_count > 1 {
        return Err(ConfigError::InvalidScenario(
            "specify only one auth source flag among --auth-url, --auth-token, --auth-file, and --auth-env".to_string(),
        ));
    }

    let injection = if let Some(ref hdr_name) = cli.auth_header_name {
        TokenInjection::CustomHeader {
            header_name: hdr_name.clone(),
            prefix: cli.auth_prefix.clone().unwrap_or_default(),
        }
    } else if let Some(ref prefix) = cli.auth_prefix {
        TokenInjection::CustomHeader {
            header_name: "Authorization".to_string(),
            prefix: prefix.clone(),
        }
    } else {
        TokenInjection::BearerHeader
    };

    let scope = match cli.auth_scope {
        CliAuthScope::Shared => AuthScope::RunShared,
        CliAuthScope::PerVu => AuthScope::PerVu,
    };

    if let Some(static_tok) = token_opt {
        return Ok(Some(AuthConfigInput {
            enabled: true,
            source: AuthSource::StaticToken {
                value: static_tok.to_string(),
            },
            variable_name: "access_token".to_string(),
            injection,
            scope,
            ..Default::default()
        }));
    }

    if let Some(file_path) = file_opt {
        let format = match cli.auth_file_format {
            CliAuthFileFormat::Raw => StaticFileFormat::Raw,
            CliAuthFileFormat::Json => StaticFileFormat::Json,
        };
        return Ok(Some(AuthConfigInput {
            enabled: true,
            source: AuthSource::File {
                path: file_path.clone(),
                format,
                token_source: ExtractorSource::JsonPath {
                    path: cli.auth_json_path.clone(),
                },
            },
            variable_name: "access_token".to_string(),
            injection,
            scope,
            ..Default::default()
        }));
    }

    if let Some(env_name) = env_opt {
        return Ok(Some(AuthConfigInput {
            enabled: true,
            source: AuthSource::EnvVar {
                name: env_name.to_string(),
            },
            variable_name: "access_token".to_string(),
            injection,
            scope,
            ..Default::default()
        }));
    }

    let trimmed_url = url_opt.unwrap_or_default();

    let mut headers = Vec::with_capacity(cli.auth_header.len());
    for raw_hdr in &cli.auth_header {
        let (name, value) = parse_header(raw_hdr).map_err(ConfigError::InvalidHeader)?;
        headers.push(HeaderEntry {
            name: name.as_str().to_string(),
            value: value.to_str().unwrap_or("").to_string(),
            enabled: true,
        });
    }

    let (body_mode, form_fields, body, body_file) = if !cli.auth_form.is_empty() {
        let mut fields = Vec::with_capacity(cli.auth_form.len());
        for raw_field in &cli.auth_form {
            let Some((key, val)) = raw_field.split_once('=') else {
                return Err(ConfigError::InvalidScenario(format!(
                    "malformed --auth-form '{raw_field}': expected KEY=VALUE"
                )));
            };
            let k_trimmed = key.trim();
            if k_trimmed.is_empty() {
                return Err(ConfigError::InvalidScenario(format!(
                    "malformed --auth-form '{raw_field}': key cannot be empty"
                )));
            }
            fields.push(AuthFormField {
                key: k_trimmed.to_string(),
                value: val.to_string(),
                sensitive: is_sensitive_var_name(k_trimmed),
                enabled: true,
            });
        }
        (AuthBodyMode::FormUrlEncoded, fields, None, None)
    } else if let Some(ref raw_body) = cli.auth_body {
        if let Some(file_path) = raw_body.strip_prefix('@') {
            let p = file_path.trim();
            if p.is_empty() {
                return Err(ConfigError::EmptyBodyFilePath);
            }
            (AuthBodyMode::File, Vec::new(), None, Some(PathBuf::from(p)))
        } else {
            (
                AuthBodyMode::RawJson,
                Vec::new(),
                Some(raw_body.clone()),
                None,
            )
        }
    } else {
        (AuthBodyMode::None, Vec::new(), None, None)
    };

    Ok(Some(AuthConfigInput {
        enabled: true,
        source: AuthSource::HttpEndpoint,
        method: cli.auth_method,
        url: trimmed_url.to_string(),
        headers,
        body_mode,
        form_fields,
        body,
        body_file,
        token_source: ExtractorSource::JsonPath {
            path: cli.auth_json_path.clone(),
        },
        variable_name: "access_token".to_string(),
        injection,
        scope,
        expiry: TokenExpiryPolicy {
            expires_in_path: cli.auth_expires_in_path.clone(),
            ..Default::default()
        },
        timeout: None,
    }))
}

impl TryFrom<Cli> for BenchmarkConfig {
    type Error = ConfigError;

    fn try_from(cli: Cli) -> Result<Self, Self::Error> {
        Self::from_cli(cli)
    }
}

impl Cli {
    /// Converts this [`Cli`] instance into a validated [`BenchmarkConfig`].
    pub fn into_config(self) -> Result<BenchmarkConfig, ConfigError> {
        BenchmarkConfig::from_cli(self)
    }

    /// Extracts and validates the [`GuiConfig`] from this [`Cli`] instance.
    pub fn gui_config(&self) -> Result<GuiConfig, ConfigError> {
        GuiConfig::from_cli(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn test_validate_input_catches_invalid_fields_and_fd_warnings() {
        let input = BenchmarkConfigInput {
            mode: RequestMode::Single,
            url: "ftp://bad.example.com".to_string(),
            method: HttpMethod::Post,
            concurrency: 500,
            duration: "10s".to_string(),
            ramp_up: "20s".to_string(),
            timeout: "0ms".to_string(),
            headers: vec![HeaderEntry {
                name: "".to_string(),
                value: "abc".to_string(),
                enabled: true,
            }],
            body_mode: BodyMode::File,
            body: None,
            body_file: None,
            output_json: None,
            output_csv: None,
            output_pdf: None,
            auth: None,
            setup_steps: Vec::new(),
            scenario: None,
        };

        let limits = OsLimits {
            soft_limit: 256,
            hard_limit: 65_536,
            recommended_min: 4096,
        };
        let report = validate_input(&input, Some(limits));
        assert!(!report.valid);
        assert!(report.field_errors.contains_key("url"));
        assert!(report.field_errors.contains_key("ramp_up"));
        assert!(report.field_errors.contains_key("timeout"));
        assert!(report.field_errors.contains_key("headers.0"));
        assert!(report.field_errors.contains_key("body_file"));
        assert_eq!(report.warnings.len(), 1);
    }

    #[test]
    fn test_benchmark_config_from_input_file_body() {
        let mut tmp = NamedTempFile::new().expect("temp file");
        write!(tmp, r#"{{"ok":true}}"#).expect("write payload");

        let input = BenchmarkConfigInput {
            mode: RequestMode::Single,
            url: "https://api.example.com/v1/items".to_string(),
            method: HttpMethod::Post,
            concurrency: 32,
            duration: "15s".to_string(),
            ramp_up: "3s".to_string(),
            timeout: "1500ms".to_string(),
            headers: vec![
                HeaderEntry {
                    name: "Content-Type".to_string(),
                    value: "application/json".to_string(),
                    enabled: true,
                },
                HeaderEntry {
                    name: "X-Disabled".to_string(),
                    value: "ignored".to_string(),
                    enabled: false,
                },
            ],
            body_mode: BodyMode::File,
            body: None,
            body_file: Some(tmp.path().to_path_buf()),
            output_json: None,
            output_csv: None,
            output_pdf: None,
            auth: None,
            setup_steps: Vec::new(),
            scenario: None,
        };

        let cfg = BenchmarkConfig::from_input(input).expect("valid input");
        assert_eq!(cfg.method, Method::POST);
        assert_eq!(cfg.concurrency, 32);
        assert_eq!(cfg.duration, Duration::from_secs(15));
        assert_eq!(cfg.ramp_up, Duration::from_secs(3));
        assert_eq!(cfg.timeout, Duration::from_millis(1500));
        assert_eq!(cfg.headers.len(), 1);
        assert_eq!(cfg.body.as_deref(), Some(r#"{"ok":true}"#));
        assert!(cfg.scenario.is_none());
    }
}
