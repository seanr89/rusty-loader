//! Dynamic access token acquisition, single-flight refresh, and credential redaction.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use anyhow::Context;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, CONTENT_TYPE};
use reqwest::redirect::Policy;
use reqwest::{Body, Client, Method, Request, Url};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::cli::{parse_duration, parse_timeout, HttpMethod};
use crate::config::{is_sensitive_header, sanitize_url, validate_target_url, HeaderEntry};
use crate::metrics::snapshot::current_timestamp_ms;
use crate::scenario::config::{
    compile_extractor_source, is_sensitive_var_name, sanitize_url_string_preserving_templates,
    scrub_sensitive_text, CompiledExtractorSource, CompiledHeader, ExtractorSource,
};
use crate::scenario::extract::{parse_json_path, JsonPathExpr, MAX_EXTRACTION_BODY_BYTES};
use crate::scenario::template::{
    is_builtin_var, is_template_only_value, is_valid_var_name, parse_template, BuiltInVars,
    TemplateString,
};

const REDACTED_VALUE: &str = "[REDACTED]";

/// Minimum cooldown enforced between reactive `401 Unauthorized` token refreshes.
pub const AUTH_401_REFRESH_COOLDOWN: Duration = Duration::from_secs(1);

fn default_true() -> bool {
    true
}

fn default_post_method() -> HttpMethod {
    HttpMethod::Post
}

fn default_token_extractor_source() -> ExtractorSource {
    ExtractorSource::JsonPath {
        path: "$.access_token".to_string(),
    }
}

fn default_token_var_name() -> String {
    "access_token".to_string()
}

fn default_refresh_margin() -> String {
    "30s".to_string()
}

/// Request body encoding for token acquisition calls.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthBodyMode {
    #[default]
    None,
    RawJson,
    FormUrlEncoded,
    File,
}

/// Key-value field included when `body_mode == AuthBodyMode::FormUrlEncoded`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthFormField {
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub sensitive: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

/// Token ownership scope across virtual users.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthScope {
    #[default]
    RunShared,
    PerVu,
}

/// How an acquired access token is attached to target requests.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TokenInjection {
    #[default]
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

impl TokenInjection {
    /// Returns a concise human-readable description of the injection mechanism.
    pub fn summary(&self, variable_name: &str) -> String {
        match self {
            Self::BearerHeader => "Authorization: Bearer <token>".to_string(),
            Self::CustomHeader {
                header_name,
                prefix,
            } => {
                if prefix.is_empty() {
                    format!("{}: <token>", header_name.trim())
                } else {
                    format!("{}: {prefix}<token>", header_name.trim())
                }
            }
            Self::QueryParam { param_name } => {
                format!("Query ?{}=<token>", param_name.trim())
            }
            Self::VariableOnly => format!("Variable {{{{{}}}}}", variable_name.trim()),
        }
    }
}

/// Token expiration, proactive refresh, and reactive `401` retry policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenExpiryPolicy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_ttl: Option<String>,
    #[serde(default = "default_refresh_margin")]
    pub refresh_margin: String,
    #[serde(default = "default_true")]
    pub refresh_on_401: bool,
}

impl Default for TokenExpiryPolicy {
    fn default() -> Self {
        Self {
            expires_in_path: None,
            fixed_ttl: None,
            refresh_margin: default_refresh_margin(),
            refresh_on_401: true,
        }
    }
}

/// File content format for [`AuthSource::File`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StaticFileFormat {
    #[default]
    Raw,
    Json,
}

/// Pluggable source describing how an access token is obtained.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AuthSource {
    /// Dynamically acquire a token from an HTTP endpoint using the request fields on [`AuthConfigInput`].
    #[default]
    HttpEndpoint,
    /// Use a direct static token value or `{{var}}` template reference.
    StaticToken {
        value: String,
    },
    /// Read the token from a local raw text or JSON file at run start.
    File {
        path: PathBuf,
        #[serde(default)]
        format: StaticFileFormat,
        #[serde(default = "default_token_extractor_source")]
        token_source: ExtractorSource,
    },
    /// Read the token from a named environment variable at run start.
    EnvVar {
        name: String,
    },
}

impl AuthSource {
    /// Returns the concise source kind identifier string.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::HttpEndpoint => "http_endpoint",
            Self::StaticToken { .. } => "static_token",
            Self::File { .. } => "file",
            Self::EnvVar { .. } => "env_var",
        }
    }
}

/// Serializable authentication provider configuration shared by Single-Request and Sequence runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthConfigInput {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub source: AuthSource,
    #[serde(default = "default_post_method")]
    pub method: HttpMethod,
    #[serde(default)]
    pub url: String,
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
    pub token_source: ExtractorSource,
    #[serde(default = "default_token_var_name")]
    pub variable_name: String,
    #[serde(default)]
    pub injection: TokenInjection,
    #[serde(default)]
    pub scope: AuthScope,
    #[serde(default)]
    pub expiry: TokenExpiryPolicy,
    #[serde(default)]
    pub timeout: Option<String>,
}

impl Default for AuthConfigInput {
    fn default() -> Self {
        Self {
            enabled: false,
            source: AuthSource::HttpEndpoint,
            method: default_post_method(),
            url: String::new(),
            headers: Vec::new(),
            body_mode: AuthBodyMode::None,
            form_fields: Vec::new(),
            body: None,
            body_file: None,
            token_source: default_token_extractor_source(),
            variable_name: default_token_var_name(),
            injection: TokenInjection::default(),
            scope: AuthScope::default(),
            expiry: TokenExpiryPolicy::default(),
            timeout: None,
        }
    }
}

/// Redacted response returned by `POST /api/auth/test`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuthTestResponse {
    pub passed: bool,
    #[serde(default)]
    pub status_code: Option<u16>,
    pub latency_ms: f64,
    #[serde(default)]
    pub token_length: Option<usize>,
    #[serde(default)]
    pub token_preview_redacted: Option<String>,
    #[serde(default)]
    pub expires_in_secs: Option<u64>,
    pub injection_summary: String,
    #[serde(default)]
    pub error: Option<String>,
}

/// Redacted authentication summary attached to `MetaResponse`, `JsonReport`, and `ExportReport`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthMetaSummary {
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_kind: Option<String>,
    pub method: String,
    pub target_preview: String,
    pub scope: AuthScope,
    pub injection_summary: String,
    pub variable_name: String,
}

/// Pre-compiled token injection rule.
#[derive(Debug, Clone)]
pub enum CompiledTokenInjection {
    BearerHeader,
    CustomHeader {
        header_name: HeaderName,
        prefix: String,
    },
    QueryParam {
        param_name: String,
    },
    VariableOnly,
}

impl CompiledTokenInjection {
    /// Pre-builds a static header pair for header-based injection modes.
    pub fn build_header(&self, raw_token: &str) -> Result<Option<(HeaderName, HeaderValue)>, String> {
        match self {
            Self::BearerHeader => {
                let value = HeaderValue::from_str(&format!("Bearer {raw_token}"))
                    .map_err(|err| format!("acquired token is not valid in Authorization header: {err}"))?;
                Ok(Some((AUTHORIZATION, value)))
            }
            Self::CustomHeader {
                header_name,
                prefix,
            } => {
                let formatted = if prefix.is_empty() {
                    raw_token.to_string()
                } else {
                    format!("{prefix}{raw_token}")
                };
                let value = HeaderValue::from_str(&formatted).map_err(|err| {
                    format!(
                        "acquired token is not valid in header '{}': {err}",
                        header_name.as_str()
                    )
                })?;
                Ok(Some((header_name.clone(), value)))
            }
            Self::QueryParam { .. } | Self::VariableOnly => Ok(None),
        }
    }

    /// Injects `token` into `request` (for header and query-parameter modes).
    pub fn apply_to_request(&self, request: &mut Request, token: &AcquiredToken) {
        if let Some((ref name, ref value)) = token.prebuilt_header {
            request.headers_mut().insert(name.clone(), value.clone());
            return;
        }
        if let Self::QueryParam { ref param_name } = self {
            set_url_query_param(request.url_mut(), param_name, &token.raw_token);
        }
    }

    /// Returns a concise human-readable summary of this injection strategy.
    pub fn summary(&self, variable_name: &str) -> String {
        match self {
            Self::BearerHeader => "Authorization: Bearer <token>".to_string(),
            Self::CustomHeader {
                header_name,
                prefix,
            } => {
                if prefix.is_empty() {
                    format!("{}: <token>", header_name.as_str())
                } else {
                    format!("{}: {prefix}<token>", header_name.as_str())
                }
            }
            Self::QueryParam { param_name } => format!("Query ?{param_name}=<token>"),
            Self::VariableOnly => format!("Variable {{{{{variable_name}}}}}"),
        }
    }
}

fn set_url_query_param(url: &mut Url, param_name: &str, value: &str) {
    let existing: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| k.as_ref() != param_name)
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();

    let mut pairs = url.query_pairs_mut();
    pairs.clear();
    for (k, v) in existing {
        pairs.append_pair(&k, &v);
    }
    pairs.append_pair(param_name, value);
}

/// Pre-compiled body configuration for auth token acquisition requests.
#[derive(Debug, Clone)]
pub enum CompiledAuthBody {
    None,
    RawJson(TemplateString),
    FormUrlEncoded(Vec<(String, TemplateString)>),
    FileText(TemplateString),
    FileBinary(Vec<u8>),
}

/// Pre-compiled token acquisition source.
#[derive(Debug, Clone)]
pub enum CompiledAuthSource {
    HttpEndpoint {
        method: Method,
        url_template: TemplateString,
        headers: Vec<CompiledHeader>,
        body: CompiledAuthBody,
        token_source: CompiledExtractorSource,
    },
    StaticToken {
        value_template: TemplateString,
    },
    File {
        path: PathBuf,
        format: StaticFileFormat,
        token_source: Option<CompiledExtractorSource>,
    },
    EnvVar {
        name: String,
    },
}

/// Validated, pre-compiled auth provider configuration ready for runtime execution.
#[derive(Debug, Clone)]
pub struct CompiledAuthConfig {
    pub source: CompiledAuthSource,
    pub target_preview: String,
    pub token_source_label: String,
    pub variable_name: String,
    pub injection: CompiledTokenInjection,
    pub scope: AuthScope,
    pub expires_in_path: Option<JsonPathExpr>,
    pub fixed_ttl: Option<Duration>,
    pub refresh_margin: Duration,
    pub refresh_on_401: bool,
    pub timeout: Duration,
    pub sensitive_secrets: Vec<String>,
}

/// Snapshot of an acquired access token with pre-built header and refresh deadlines.
#[derive(Debug, Clone)]
pub struct AcquiredToken {
    pub raw_token: String,
    pub prebuilt_header: Option<(HeaderName, HeaderValue)>,
    pub generation: u64,
    pub acquired_at: Instant,
    pub refresh_at: Option<Instant>,
    pub expires_at: Option<Instant>,
    pub expires_in_secs: Option<u64>,
}

/// Atomic telemetry counters tracking token acquisitions, refreshes, failures, and setup steps.
#[derive(Debug, Default)]
pub struct AuthRuntimeCounters {
    pub acquisitions: AtomicU64,
    pub refreshes: AtomicU64,
    pub failures: AtomicU64,
    pub setup_steps_executed: AtomicU64,
}

impl AuthRuntimeCounters {
    /// Creates a zero-initialized set of [`AuthRuntimeCounters`].
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_acquisition(&self) {
        self.acquisitions.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_refresh(&self) {
        self.refreshes.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_failure(&self) {
        self.failures.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_setup_step(&self) {
        self.setup_steps_executed.fetch_add(1, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> (u64, u64, u64, u64) {
        (
            self.acquisitions.load(Ordering::Relaxed),
            self.refreshes.load(Ordering::Relaxed),
            self.failures.load(Ordering::Relaxed),
            self.setup_steps_executed.load(Ordering::Relaxed),
        )
    }
}

/// Single-flight generation-tracked token cache slot.
#[derive(Debug, Default)]
pub struct TokenSlot {
    current: RwLock<Option<Arc<AcquiredToken>>>,
    refresh_mutex: Mutex<Option<Instant>>,
}

impl TokenSlot {
    /// Creates an empty [`TokenSlot`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the currently cached token without blocking on async locks.
    pub fn peek_current(&self) -> Option<Arc<AcquiredToken>> {
        self.current
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Returns a valid token using a fast sync `RwLock` read path, coalescing expired refreshes.
    pub async fn get_valid_token(
        &self,
        config: &CompiledAuthConfig,
        auth_client: &Client,
        vars: &HashMap<String, String>,
        built_ins: &BuiltInVars,
        counters: &AuthRuntimeCounters,
    ) -> Result<Arc<AcquiredToken>, String> {
        let now = Instant::now();
        {
            let guard = self
                .current
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(ref token) = *guard {
                if token.refresh_at.map_or(true, |refresh_at| now < refresh_at) {
                    return Ok(Arc::clone(token));
                }
            }
        }

        let _refresh_guard = self.refresh_mutex.lock().await;
        let now = Instant::now();
        let prev_gen = {
            let guard = self
                .current
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(ref token) = *guard {
                if token.refresh_at.map_or(true, |refresh_at| now < refresh_at) {
                    return Ok(Arc::clone(token));
                }
                token.generation
            } else {
                0
            }
        };

        let fetched = match config.acquire_token(auth_client, vars, built_ins, prev_gen + 1).await {
            Ok(outcome) => {
                if prev_gen == 0 {
                    counters.record_acquisition();
                } else {
                    counters.record_refresh();
                }
                Arc::new(outcome.token)
            }
            Err(err) => {
                counters.record_failure();
                return Err(err.message);
            }
        };

        let mut write_guard = self
            .current
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *write_guard = Some(Arc::clone(&fetched));
        Ok(fetched)
    }

    /// Coalesces `401 Unauthorized` token refreshes with a 1-second cooldown across workers.
    ///
    /// Returns:
    /// - `Ok(Some(token))` if a newer token (coalesced or freshly acquired) is ready for a retry.
    /// - `Ok(None)` if the 1-second cooldown suppressed a duplicate refresh or `refresh_on_401` is off.
    /// - `Err(msg)` if the refresh call itself failed.
    pub async fn refresh_after_unauthorized(
        &self,
        seen_generation: u64,
        config: &CompiledAuthConfig,
        auth_client: &Client,
        vars: &HashMap<String, String>,
        built_ins: &BuiltInVars,
        counters: &AuthRuntimeCounters,
    ) -> Result<Option<Arc<AcquiredToken>>, String> {
        if !config.refresh_on_401 {
            return Ok(None);
        }

        let mut last_401_at = self.refresh_mutex.lock().await;
        let current_gen = {
            let guard = self
                .current
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(ref token) = *guard {
                if token.generation > seen_generation {
                    return Ok(Some(Arc::clone(token)));
                }
                token.generation
            } else {
                0
            }
        };

        if let Some(prev_at) = *last_401_at {
            if prev_at.elapsed() < AUTH_401_REFRESH_COOLDOWN {
                return Ok(None);
            }
        }

        *last_401_at = Some(Instant::now());
        let fetched = match config
            .acquire_token(auth_client, vars, built_ins, current_gen + 1)
            .await
        {
            Ok(outcome) => {
                if current_gen == 0 {
                    counters.record_acquisition();
                } else {
                    counters.record_refresh();
                }
                Arc::new(outcome.token)
            }
            Err(err) => {
                counters.record_failure();
                return Err(err.message);
            }
        };

        let mut write_guard = self
            .current
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *write_guard = Some(Arc::clone(&fetched));
        Ok(Some(fetched))
    }
}

/// Coordinates isolated token acquisition and single-flight caching for a benchmark run.
#[derive(Debug)]
pub struct TokenManager {
    config: Arc<CompiledAuthConfig>,
    auth_client: Client,
    shared_slot: Option<Arc<TokenSlot>>,
    vu_slots: RwLock<HashMap<usize, Arc<TokenSlot>>>,
    counters: Arc<AuthRuntimeCounters>,
}

impl TokenManager {
    /// Builds a [`TokenManager`] with an isolated `auth_client` (without target `default_headers`).
    pub fn new(config: Arc<CompiledAuthConfig>) -> anyhow::Result<Self> {
        Self::with_counters(config, Arc::new(AuthRuntimeCounters::new()))
    }

    /// Builds a [`TokenManager`] sharing the provided [`AuthRuntimeCounters`].
    pub fn with_counters(
        config: Arc<CompiledAuthConfig>,
        counters: Arc<AuthRuntimeCounters>,
    ) -> anyhow::Result<Self> {
        let auth_client = Client::builder()
            .tcp_nodelay(true)
            .timeout(config.timeout)
            .redirect(Policy::none())
            .no_proxy()
            .user_agent(crate::client::DEFAULT_USER_AGENT)
            .build()
            .context("failed to initialize isolated auth HTTP client")?;

        let shared_slot = (config.scope == AuthScope::RunShared).then(|| Arc::new(TokenSlot::new()));

        Ok(Self {
            config,
            auth_client,
            shared_slot,
            vu_slots: RwLock::new(HashMap::new()),
            counters,
        })
    }

    /// Returns the compiled auth configuration.
    pub fn config(&self) -> &Arc<CompiledAuthConfig> {
        &self.config
    }

    /// Returns the shared auth/setup runtime counters.
    pub fn counters(&self) -> &Arc<AuthRuntimeCounters> {
        &self.counters
    }

    /// Returns the [`TokenSlot`] for `vu_id` (`shared_slot` in `RunShared` mode).
    fn slot_for_vu(&self, vu_id: usize) -> Arc<TokenSlot> {
        if let Some(ref shared) = self.shared_slot {
            return Arc::clone(shared);
        }

        {
            let guard = self
                .vu_slots
                .read()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(slot) = guard.get(&vu_id) {
                return Arc::clone(slot);
            }
        }

        let mut guard = self
            .vu_slots
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(
            guard
                .entry(vu_id)
                .or_insert_with(|| Arc::new(TokenSlot::new())),
        )
    }

    /// Returns the currently cached token for `vu_id`, if already acquired.
    pub fn current_token(&self, vu_id: usize) -> Option<Arc<AcquiredToken>> {
        if let Some(ref shared) = self.shared_slot {
            return shared.peek_current();
        }
        let guard = self
            .vu_slots
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.get(&vu_id).and_then(|slot| slot.peek_current())
    }

    /// Acquires or returns a valid cached token for `vu_id`.
    pub async fn get_token(
        &self,
        vu_id: usize,
        vars: &HashMap<String, String>,
        built_ins: &BuiltInVars,
    ) -> Result<Arc<AcquiredToken>, String> {
        let slot = self.slot_for_vu(vu_id);
        slot.get_valid_token(&self.config, &self.auth_client, vars, built_ins, &self.counters)
            .await
    }

    /// Attempts a single-flight `401 Unauthorized` token refresh for `vu_id`.
    pub async fn refresh_after_unauthorized(
        &self,
        vu_id: usize,
        seen_generation: u64,
        vars: &HashMap<String, String>,
        built_ins: &BuiltInVars,
    ) -> Result<Option<Arc<AcquiredToken>>, String> {
        let slot = self.slot_for_vu(vu_id);
        slot.refresh_after_unauthorized(
            seen_generation,
            &self.config,
            &self.auth_client,
            vars,
            built_ins,
            &self.counters,
        )
        .await
    }
}

struct TokenAcquisitionOutcome {
    token: AcquiredToken,
    status_code: Option<u16>,
}

struct AcquireTokenError {
    status_code: Option<u16>,
    message: String,
}

impl From<String> for AcquireTokenError {
    fn from(message: String) -> Self {
        Self {
            status_code: None,
            message,
        }
    }
}

/// Outcome returned when running auth acquisition inside a redacted dry-run trace.
pub struct DryRunAuthOutcome {
    pub token: AcquiredToken,
    pub status_code: Option<u16>,
    pub latency_ms: f64,
    pub bytes_received: usize,
    pub resolved_url: String,
    pub request_headers: HashMap<String, String>,
    pub response_headers: HashMap<String, String>,
    pub response_body_preview: Option<String>,
    pub response_body_truncated: bool,
    pub error: Option<String>,
}

impl CompiledAuthConfig {
    /// Returns the concise source kind identifier string.
    pub fn source_kind(&self) -> &'static str {
        match &self.source {
            CompiledAuthSource::HttpEndpoint { .. } => "http_endpoint",
            CompiledAuthSource::StaticToken { .. } => "static_token",
            CompiledAuthSource::File { .. } => "file",
            CompiledAuthSource::EnvVar { .. } => "env_var",
        }
    }

    /// Returns a human-readable method/source label for summaries, dry-run traces, and UI badges.
    pub fn method_label(&self) -> String {
        match &self.source {
            CompiledAuthSource::HttpEndpoint { method, .. } => method.as_str().to_string(),
            CompiledAuthSource::StaticToken { .. } => "STATIC".to_string(),
            CompiledAuthSource::File { .. } => "FILE".to_string(),
            CompiledAuthSource::EnvVar { .. } => "ENV".to_string(),
        }
    }

    /// Returns the compiled HTTP URL template when using [`CompiledAuthSource::HttpEndpoint`].
    pub fn http_url_template(&self) -> Option<&TemplateString> {
        match &self.source {
            CompiledAuthSource::HttpEndpoint { url_template, .. } => Some(url_template),
            _ => None,
        }
    }

    /// Returns a redacted [`AuthMetaSummary`] safe for `/api/meta`, JSON reports, and exports.
    pub fn meta_summary(&self) -> AuthMetaSummary {
        AuthMetaSummary {
            enabled: true,
            source_kind: Some(self.source_kind().to_string()),
            method: self.method_label(),
            target_preview: self.target_preview.clone(),
            scope: self.scope,
            injection_summary: self.injection.summary(&self.variable_name),
            variable_name: self.variable_name.clone(),
        }
    }

    /// Builds an HTTP [`reqwest::Request`] for acquiring a token from an HTTP endpoint source.
    pub fn build_request(
        &self,
        vars: &HashMap<String, String>,
        built_ins: &BuiltInVars,
    ) -> Result<(Request, String, HeaderMap), String> {
        let CompiledAuthSource::HttpEndpoint {
            ref method,
            ref url_template,
            ref headers,
            ref body,
            ..
        } = self.source
        else {
            return Err("auth source does not perform an HTTP request".to_string());
        };

        let rendered_url = url_template.render(vars, built_ins);
        let parsed_url = Url::parse(&rendered_url)
            .map_err(|err| format!("failed to build auth URL '{rendered_url}': {err}"))?;
        let sanitized = sanitize_url(&parsed_url);

        let mut request = Request::new(method.clone(), parsed_url);
        let mut resolved_headers = HeaderMap::with_capacity(headers.len() + 1);
        let mut has_content_type = false;

        for hdr in headers {
            if hdr.name == CONTENT_TYPE {
                has_content_type = true;
            }
            let rendered_val = hdr.value_template.render(vars, built_ins);
            let val = HeaderValue::from_str(rendered_val.trim()).map_err(|err| {
                format!(
                    "invalid rendered value for auth header '{}': {err}",
                    hdr.name.as_str()
                )
            })?;
            resolved_headers.append(hdr.name.clone(), val);
        }

        match body {
            CompiledAuthBody::None => {}
            CompiledAuthBody::RawJson(tpl) => {
                if !has_content_type {
                    resolved_headers.insert(
                        CONTENT_TYPE,
                        HeaderValue::from_static("application/json"),
                    );
                }
                let rendered = tpl.render(vars, built_ins);
                if !rendered.is_empty() {
                    *request.body_mut() = Some(Body::from(rendered));
                }
            }
            CompiledAuthBody::FormUrlEncoded(fields) => {
                if !has_content_type {
                    resolved_headers.insert(
                        CONTENT_TYPE,
                        HeaderValue::from_static("application/x-www-form-urlencoded"),
                    );
                }
                let mut ser = url::form_urlencoded::Serializer::new(String::new());
                for (key, val_tpl) in fields {
                    let rendered_val = val_tpl.render(vars, built_ins);
                    ser.append_pair(key, &rendered_val);
                }
                let encoded = ser.finish();
                *request.body_mut() = Some(Body::from(encoded));
            }
            CompiledAuthBody::FileText(tpl) => {
                let rendered = tpl.render(vars, built_ins);
                if !rendered.is_empty() {
                    *request.body_mut() = Some(Body::from(rendered));
                }
            }
            CompiledAuthBody::FileBinary(bytes) => {
                if !bytes.is_empty() {
                    *request.body_mut() = Some(Body::from(bytes.clone()));
                }
            }
        }

        if !resolved_headers.is_empty() {
            *request.headers_mut() = resolved_headers.clone();
        }
        *request.timeout_mut() = Some(self.timeout);

        Ok((request, sanitized, resolved_headers))
    }

    async fn acquire_token(
        &self,
        auth_client: &Client,
        vars: &HashMap<String, String>,
        built_ins: &BuiltInVars,
        generation: u64,
    ) -> Result<TokenAcquisitionOutcome, AcquireTokenError> {
        let token_extractor = match &self.source {
            CompiledAuthSource::HttpEndpoint { token_source, .. } => token_source,
            CompiledAuthSource::StaticToken { value_template } => {
                let raw_token = value_template.render(vars, built_ins).trim().to_string();
                if raw_token.is_empty() {
                    return Err(AcquireTokenError::from(
                        "static auth token resolved to an empty value".to_string(),
                    ));
                }
                let prebuilt_header = self.injection.build_header(&raw_token)?;
                return Ok(TokenAcquisitionOutcome {
                    token: AcquiredToken {
                        raw_token,
                        prebuilt_header,
                        generation,
                        acquired_at: Instant::now(),
                        refresh_at: None,
                        expires_at: None,
                        expires_in_secs: None,
                    },
                    status_code: None,
                });
            }
            CompiledAuthSource::File {
                path,
                format,
                token_source,
            } => {
                let bytes = tokio::fs::read(path).await.map_err(|err| {
                    AcquireTokenError::from(format!(
                        "failed to read auth token file '{}': {err}",
                        path.display()
                    ))
                })?;
                if bytes.len() > MAX_EXTRACTION_BODY_BYTES {
                    return Err(AcquireTokenError::from(format!(
                        "auth token file '{}' exceeds {MAX_EXTRACTION_BODY_BYTES}B limit",
                        path.display()
                    )));
                }
                let raw_token = match format {
                    StaticFileFormat::Raw => {
                        let text = std::str::from_utf8(&bytes).map_err(|err| {
                            AcquireTokenError::from(format!(
                                "auth token file '{}' is not valid UTF-8: {err}",
                                path.display()
                            ))
                        })?;
                        text.trim().to_string()
                    }
                    StaticFileFormat::Json => {
                        let extractor = token_source.as_ref().ok_or_else(|| {
                            AcquireTokenError::from(
                                "missing JSON token extractor for auth token file".to_string(),
                            )
                        })?;
                        let parsed_json: Result<serde_json::Value, String> =
                            serde_json::from_slice(&bytes).map_err(|err| {
                                format!(
                                    "invalid JSON in auth token file '{}': {err}",
                                    path.display()
                                )
                            });
                        extractor
                            .extract_first(
                                200,
                                &HeaderMap::new(),
                                Some(&bytes),
                                Some(&parsed_json),
                            )
                            .map_err(AcquireTokenError::from)?
                            .trim()
                            .to_string()
                    }
                };
                if raw_token.is_empty() {
                    return Err(AcquireTokenError::from(format!(
                        "token read from auth file '{}' was empty",
                        path.display()
                    )));
                }
                let prebuilt_header = self.injection.build_header(&raw_token)?;
                return Ok(TokenAcquisitionOutcome {
                    token: AcquiredToken {
                        raw_token,
                        prebuilt_header,
                        generation,
                        acquired_at: Instant::now(),
                        refresh_at: None,
                        expires_at: None,
                        expires_in_secs: None,
                    },
                    status_code: None,
                });
            }
            CompiledAuthSource::EnvVar { name } => {
                let raw_token = std::env::var(name)
                    .map_err(|_| {
                        AcquireTokenError::from(format!(
                            "environment variable '{name}' is not set or is empty"
                        ))
                    })?
                    .trim()
                    .to_string();
                if raw_token.is_empty() {
                    return Err(AcquireTokenError::from(format!(
                        "environment variable '{name}' is not set or is empty"
                    )));
                }
                let prebuilt_header = self.injection.build_header(&raw_token)?;
                return Ok(TokenAcquisitionOutcome {
                    token: AcquiredToken {
                        raw_token,
                        prebuilt_header,
                        generation,
                        acquired_at: Instant::now(),
                        refresh_at: None,
                        expires_at: None,
                        expires_in_secs: None,
                    },
                    status_code: None,
                });
            }
        };

        let (request, _resolved_url, _request_headers) = self.build_request(vars, built_ins)?;
        let mut response = auth_client
            .execute(request)
            .await
            .map_err(|err| AcquireTokenError::from(format!("auth token request failed: {err}")))?;

        let status = response.status();
        let resp_headers = response.headers().clone();
        let body_bytes = read_bounded_auth_body(&mut response, MAX_EXTRACTION_BODY_BYTES)
            .await
            .map_err(|message| AcquireTokenError {
                status_code: Some(status.as_u16()),
                message,
            })?;

        if !status.is_success() {
            return Err(AcquireTokenError {
                status_code: Some(status.as_u16()),
                message: format!(
                    "auth endpoint returned HTTP {} ({})",
                    status.as_u16(),
                    status.canonical_reason().unwrap_or("Error")
                ),
            });
        }

        let needs_json = token_extractor.needs_json() || self.expires_in_path.is_some();
        let parsed_json: Option<Result<serde_json::Value, String>> = if needs_json {
            Some(
                serde_json::from_slice::<serde_json::Value>(&body_bytes)
                    .map_err(|err| format!("invalid JSON in auth response: {err}")),
            )
        } else {
            None
        };

        let raw_token = token_extractor
            .extract_first(
                status.as_u16(),
                &resp_headers,
                Some(&body_bytes),
                parsed_json.as_ref(),
            )
            .map_err(|message| AcquireTokenError {
                status_code: Some(status.as_u16()),
                message,
            })?
            .trim()
            .to_string();

        if raw_token.is_empty() {
            return Err(AcquireTokenError {
                status_code: Some(status.as_u16()),
                message: "extracted access token was empty".to_string(),
            });
        }

        let prebuilt_header = self.injection.build_header(&raw_token)?;
        let acquired_at = Instant::now();

        let extracted_expires_in_secs = self.extract_expires_in_secs(parsed_json.as_ref());
        let ttl_dur = extracted_expires_in_secs
            .filter(|&secs| secs > 0)
            .map(Duration::from_secs)
            .or(self.fixed_ttl);
        let expires_in_secs = extracted_expires_in_secs.or_else(|| self.fixed_ttl.map(|d| d.as_secs()));

        let (refresh_at, expires_at) = match ttl_dur {
            Some(ttl) if !ttl.is_zero() => {
                let effective_margin = if ttl <= self.refresh_margin.saturating_mul(2) {
                    ttl / 2
                } else {
                    self.refresh_margin
                };
                let refresh_after = ttl.saturating_sub(effective_margin);
                (Some(acquired_at + refresh_after), Some(acquired_at + ttl))
            }
            _ => (None, None),
        };

        Ok(TokenAcquisitionOutcome {
            token: AcquiredToken {
                raw_token,
                prebuilt_header,
                generation,
                acquired_at,
                refresh_at,
                expires_at,
                expires_in_secs,
            },
            status_code: Some(status.as_u16()),
        })
    }

    fn extract_expires_in_secs(
        &self,
        parsed_json: Option<&Result<serde_json::Value, String>>,
    ) -> Option<u64> {
        let path = self.expires_in_path.as_ref()?;
        let Ok(doc) = parsed_json? else {
            return None;
        };
        let val = path.resolve(doc)?;
        match val {
            serde_json::Value::Number(n) => n
                .as_u64()
                .or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f.floor() as u64)),
            serde_json::Value::String(s) => s.trim().parse::<u64>().ok(),
            _ => None,
        }
    }

    /// Executes a single dry-run token acquisition and returns redacted trace details.
    pub async fn execute_dry_run_auth(
        &self,
        client: &Client,
        vars: &HashMap<String, String>,
        built_ins: &BuiltInVars,
        sensitive_values: &mut Vec<String>,
    ) -> DryRunAuthOutcome {
        for secret in &self.sensitive_secrets {
            if !secret.is_empty() {
                sensitive_values.push(secret.clone());
            }
        }

        let start = Instant::now();
        let token_extractor = match &self.source {
            CompiledAuthSource::HttpEndpoint { token_source, .. } => token_source,
            _ => {
                return match self.acquire_token(client, vars, built_ins, 1).await {
                    Ok(acq) => {
                        sensitive_values.push(acq.token.raw_token.clone());
                        DryRunAuthOutcome {
                            token: acq.token,
                            status_code: None,
                            latency_ms: start.elapsed().as_secs_f64() * 1000.0,
                            bytes_received: 0,
                            resolved_url: self.target_preview.clone(),
                            request_headers: HashMap::new(),
                            response_headers: HashMap::new(),
                            response_body_preview: None,
                            response_body_truncated: false,
                            error: None,
                        }
                    }
                    Err(err) => DryRunAuthOutcome {
                        token: empty_acquired_token(),
                        status_code: None,
                        latency_ms: start.elapsed().as_secs_f64() * 1000.0,
                        bytes_received: 0,
                        resolved_url: self.target_preview.clone(),
                        request_headers: HashMap::new(),
                        response_headers: HashMap::new(),
                        response_body_preview: None,
                        response_body_truncated: false,
                        error: Some(scrub_sensitive_text(&err.message, sensitive_values)),
                    },
                };
            }
        };

        match self.build_request(vars, built_ins) {
            Err(err) => DryRunAuthOutcome {
                token: AcquiredToken {
                    raw_token: String::new(),
                    prebuilt_header: None,
                    generation: 0,
                    acquired_at: Instant::now(),
                    refresh_at: None,
                    expires_at: None,
                    expires_in_secs: None,
                },
                status_code: None,
                latency_ms: 0.0,
                bytes_received: 0,
                resolved_url: self.target_preview.clone(),
                request_headers: HashMap::new(),
                response_headers: HashMap::new(),
                response_body_preview: None,
                response_body_truncated: false,
                error: Some(scrub_sensitive_text(&err, sensitive_values)),
            },
            Ok((request, resolved_url, raw_req_headers)) => {
                let req_headers = crate::config::redact_headers(&raw_req_headers);
                let scrubbed_url = scrub_sensitive_text(&resolved_url, sensitive_values);

                match client.execute(request).await {
                    Ok(mut resp) => {
                        let status = resp.status();
                        let resp_headers = resp.headers().clone();
                        match read_bounded_auth_body(&mut resp, MAX_EXTRACTION_BODY_BYTES).await {
                            Ok(body_bytes) => {
                                let latency_ms = start.elapsed().as_secs_f64() * 1000.0;
                                if !status.is_success() {
                                    let (preview, truncated) =
                                        build_scrubbed_preview(&body_bytes, sensitive_values);
                                    let redacted_resp_headers =
                                        redact_and_scrub_headers(&resp_headers, sensitive_values);
                                    return DryRunAuthOutcome {
                                        token: empty_acquired_token(),
                                        status_code: Some(status.as_u16()),
                                        latency_ms,
                                        bytes_received: body_bytes.len(),
                                        resolved_url: scrubbed_url,
                                        request_headers: req_headers,
                                        response_headers: redacted_resp_headers,
                                        response_body_preview: preview,
                                        response_body_truncated: truncated,
                                        error: Some(format!(
                                            "auth endpoint returned HTTP {}",
                                            status.as_u16()
                                        )),
                                    };
                                }

                                let needs_json = token_extractor.needs_json()
                                    || self.expires_in_path.is_some();
                                let parsed_json = if needs_json {
                                    Some(
                                        serde_json::from_slice::<serde_json::Value>(&body_bytes)
                                            .map_err(|err| {
                                                format!("invalid JSON in auth response: {err}")
                                            }),
                                    )
                                } else {
                                    None
                                };

                                match token_extractor.extract_first(
                                    status.as_u16(),
                                    &resp_headers,
                                    Some(&body_bytes),
                                    parsed_json.as_ref(),
                                ) {
                                    Ok(raw) => {
                                        let raw_token = raw.trim().to_string();
                                        if raw_token.is_empty() {
                                            let (preview, truncated) =
                                                build_scrubbed_preview(&body_bytes, sensitive_values);
                                            let redacted_resp_headers =
                                                redact_and_scrub_headers(&resp_headers, sensitive_values);
                                            return DryRunAuthOutcome {
                                                token: empty_acquired_token(),
                                                status_code: Some(status.as_u16()),
                                                latency_ms,
                                                bytes_received: body_bytes.len(),
                                                resolved_url: scrubbed_url,
                                                request_headers: req_headers,
                                                response_headers: redacted_resp_headers,
                                                response_body_preview: preview,
                                                response_body_truncated: truncated,
                                                error: Some(
                                                    "extracted access token was empty".to_string(),
                                                ),
                                            };
                                        }

                                        sensitive_values.push(raw_token.clone());
                                        let prebuilt_header =
                                            self.injection.build_header(&raw_token).ok().flatten();
                                        let expires_in_secs =
                                            self.extract_expires_in_secs(parsed_json.as_ref());
                                        let (preview, truncated) =
                                            build_scrubbed_preview(&body_bytes, sensitive_values);
                                        let redacted_resp_headers =
                                            redact_and_scrub_headers(&resp_headers, sensitive_values);

                                        DryRunAuthOutcome {
                                            token: AcquiredToken {
                                                raw_token,
                                                prebuilt_header,
                                                generation: 1,
                                                acquired_at: Instant::now(),
                                                refresh_at: None,
                                                expires_at: None,
                                                expires_in_secs,
                                            },
                                            status_code: Some(status.as_u16()),
                                            latency_ms,
                                            bytes_received: body_bytes.len(),
                                            resolved_url: scrubbed_url,
                                            request_headers: req_headers,
                                            response_headers: redacted_resp_headers,
                                            response_body_preview: preview,
                                            response_body_truncated: truncated,
                                            error: None,
                                        }
                                    }
                                    Err(err) => {
                                        let (preview, truncated) =
                                            build_scrubbed_preview(&body_bytes, sensitive_values);
                                        let redacted_resp_headers =
                                            redact_and_scrub_headers(&resp_headers, sensitive_values);
                                        DryRunAuthOutcome {
                                            token: empty_acquired_token(),
                                            status_code: Some(status.as_u16()),
                                            latency_ms,
                                            bytes_received: body_bytes.len(),
                                            resolved_url: scrubbed_url,
                                            request_headers: req_headers,
                                            response_headers: redacted_resp_headers,
                                            response_body_preview: preview,
                                            response_body_truncated: truncated,
                                            error: Some(err),
                                        }
                                    }
                                }
                            }
                            Err(err) => DryRunAuthOutcome {
                                token: empty_acquired_token(),
                                status_code: Some(status.as_u16()),
                                latency_ms: start.elapsed().as_secs_f64() * 1000.0,
                                bytes_received: 0,
                                resolved_url: scrubbed_url,
                                request_headers: req_headers,
                                response_headers: redact_and_scrub_headers(&resp_headers, sensitive_values),
                                response_body_preview: None,
                                response_body_truncated: false,
                                error: Some(err),
                            },
                        }
                    }
                    Err(err) => DryRunAuthOutcome {
                        token: empty_acquired_token(),
                        status_code: None,
                        latency_ms: start.elapsed().as_secs_f64() * 1000.0,
                        bytes_received: 0,
                        resolved_url: scrubbed_url,
                        request_headers: req_headers,
                        response_headers: HashMap::new(),
                        response_body_preview: None,
                        response_body_truncated: false,
                        error: Some(scrub_sensitive_text(&err.to_string(), sensitive_values)),
                    },
                }
            }
        }
    }
}

fn redact_and_scrub_headers(
    headers: &HeaderMap,
    sensitive_values: &[String],
) -> HashMap<String, String> {
    crate::config::redact_headers(headers)
        .into_iter()
        .map(|(k, v)| (k, scrub_sensitive_text(&v, sensitive_values)))
        .collect()
}

fn empty_acquired_token() -> AcquiredToken {
    AcquiredToken {
        raw_token: String::new(),
        prebuilt_header: None,
        generation: 0,
        acquired_at: Instant::now(),
        refresh_at: None,
        expires_at: None,
        expires_in_secs: None,
    }
}

fn build_scrubbed_preview(bytes: &[u8], sensitive_values: &[String]) -> (Option<String>, bool) {
    if bytes.is_empty() {
        return (None, false);
    }
    const PREVIEW_LIMIT: usize = 4096;
    let truncated = bytes.len() > PREVIEW_LIMIT;
    let slice = if truncated {
        &bytes[..PREVIEW_LIMIT]
    } else {
        bytes
    };
    let lossy = String::from_utf8_lossy(slice);
    (Some(scrub_sensitive_text(&lossy, sensitive_values)), truncated)
}

async fn read_bounded_auth_body(
    resp: &mut reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                if buf.len().saturating_add(chunk.len()) > max_bytes {
                    return Err(format!(
                        "auth response body exceeds {max_bytes}B extraction limit"
                    ));
                }
                buf.extend_from_slice(&chunk);
            }
            Ok(None) => return Ok(buf),
            Err(err) => return Err(format!("failed to read auth response body: {err}")),
        }
    }
}

/// Resolves an absolute or relative auth endpoint URL against `base_url` or `single_target_url`.
pub fn resolve_auth_url(
    raw_auth_url: &str,
    base_url: Option<&str>,
    single_target_url: Option<&str>,
) -> Result<String, String> {
    let trimmed = raw_auth_url.trim();
    if trimmed.is_empty() {
        return Err("authentication URL cannot be empty".to_string());
    }

    if let Some(scheme_end) = trimmed.find("://") {
        let before_scheme = &trimmed[..scheme_end];
        if !before_scheme.contains('/')
            && !before_scheme.contains('?')
            && !before_scheme.contains('#')
        {
            if before_scheme.contains("{{") {
                return Err("authentication URL scheme cannot contain template variables".to_string());
            }
            return Ok(trimmed.to_string());
        }
    }

    if let Some(base) = base_url.map(str::trim).filter(|b| !b.is_empty()) {
        let base_trimmed = base.trim_end_matches('/');
        let combined = if trimmed.starts_with('/')
            || trimmed.starts_with('?')
            || trimmed.starts_with('#')
        {
            format!("{base_trimmed}{trimmed}")
        } else {
            format!("{base_trimmed}/{trimmed}")
        };
        return Ok(combined);
    }

    if let Some(target) = single_target_url.map(str::trim).filter(|t| !t.is_empty()) {
        let dummy = parse_template(target)
            .map(|t| t.render_with_dummy())
            .unwrap_or_else(|_| target.to_string());
        if let Ok(parsed) = Url::parse(&dummy) {
            if let Some(host) = parsed.host_str() {
                let port = parsed
                    .port()
                    .map(|p| format!(":{p}"))
                    .unwrap_or_default();
                let origin = format!("{}://{host}{port}", parsed.scheme());
                let combined = if trimmed.starts_with('/')
                    || trimmed.starts_with('?')
                    || trimmed.starts_with('#')
                {
                    format!("{origin}{trimmed}")
                } else {
                    format!("{origin}/{trimmed}")
                };
                return Ok(combined);
            }
        }
    }

    Err(
        "relative auth URL requires an absolute http(s):// URL, a scenario base_url, or a valid target URL"
            .to_string(),
    )
}

/// Validates an [`AuthConfigInput`], recording per-field errors (`auth.*`) and warnings.
pub fn validate_auth_config(
    auth: &AuthConfigInput,
    base_url: Option<&str>,
    single_target_url: Option<&str>,
    field_errors: &mut HashMap<String, String>,
    warnings: &mut Vec<String>,
) {
    if !auth.enabled {
        return;
    }

    let var_name = auth.variable_name.trim();
    if var_name.is_empty() {
        field_errors.insert(
            "auth.variable_name".to_string(),
            "auth token variable name cannot be empty".to_string(),
        );
    } else if is_builtin_var(var_name) {
        field_errors.insert(
            "auth.variable_name".to_string(),
            format!("auth variable '{var_name}' cannot overwrite reserved built-in variable"),
        );
    } else if !is_valid_var_name(var_name) {
        field_errors.insert(
            "auth.variable_name".to_string(),
            format!("invalid auth variable name '{var_name}': expected [A-Za-z_][A-Za-z0-9_]*"),
        );
    }

    match &auth.injection {
        TokenInjection::BearerHeader | TokenInjection::VariableOnly => {}
        TokenInjection::CustomHeader {
            header_name,
            prefix,
        } => {
            let trimmed = header_name.trim();
            if trimmed.is_empty() || HeaderName::from_str(trimmed).is_err() {
                field_errors.insert(
                    "auth.injection.header_name".to_string(),
                    format!("invalid custom auth header name '{header_name}'"),
                );
            }
            if HeaderValue::from_str(&format!("{prefix}token")).is_err() {
                field_errors.insert(
                    "auth.injection.prefix".to_string(),
                    "invalid characters in auth header prefix".to_string(),
                );
            }
        }
        TokenInjection::QueryParam { param_name } => {
            if param_name.trim().is_empty() {
                field_errors.insert(
                    "auth.injection.param_name".to_string(),
                    "auth query parameter name cannot be empty".to_string(),
                );
            }
        }
    }

    match &auth.source {
        AuthSource::HttpEndpoint => {
            validate_http_auth_source(auth, base_url, single_target_url, field_errors, warnings);
        }
        AuthSource::StaticToken { value } => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                field_errors.insert(
                    "auth.source.value".to_string(),
                    "static auth token cannot be empty".to_string(),
                );
            } else if let Err(err) = parse_template(trimmed) {
                field_errors.insert(
                    "auth.source.value".to_string(),
                    format!("static auth token template error: {err}"),
                );
            }
        }
        AuthSource::File {
            path,
            format,
            token_source,
        } => {
            let path_str = path.to_string_lossy();
            let trimmed = path_str.trim();
            if trimmed.is_empty() {
                field_errors.insert(
                    "auth.source.path".to_string(),
                    "auth token file path cannot be empty".to_string(),
                );
            } else {
                match fs::metadata(trimmed) {
                    Ok(meta) if meta.is_dir() => {
                        field_errors.insert(
                            "auth.source.path".to_string(),
                            format!("'{trimmed}' is a directory, expected a token file"),
                        );
                    }
                    Ok(_) => {
                        if let Err(err) = fs::File::open(trimmed) {
                            field_errors.insert(
                                "auth.source.path".to_string(),
                                format!("cannot open auth token file '{trimmed}': {err}"),
                            );
                        }
                    }
                    Err(err) => {
                        field_errors.insert(
                            "auth.source.path".to_string(),
                            format!("cannot access auth token file '{trimmed}': {err}"),
                        );
                    }
                }
            }
            if *format == StaticFileFormat::Json {
                if let Err(err) = compile_extractor_source(token_source) {
                    field_errors.insert("auth.source.token_source".to_string(), err);
                }
            }
        }
        AuthSource::EnvVar { name } => {
            let trimmed = name.trim();
            if trimmed.is_empty() || !is_valid_var_name(trimmed) {
                field_errors.insert(
                    "auth.source.name".to_string(),
                    format!(
                        "invalid environment variable name '{name}': expected [A-Za-z_][A-Za-z0-9_]*"
                    ),
                );
            } else if std::env::var(trimmed).map_or(true, |v| v.trim().is_empty()) {
                warnings.push(format!(
                    "Environment variable '{trimmed}' is not currently set or is empty; set it before running."
                ));
            }
        }
    }
}

fn validate_http_auth_source(
    auth: &AuthConfigInput,
    base_url: Option<&str>,
    single_target_url: Option<&str>,
    field_errors: &mut HashMap<String, String>,
    warnings: &mut Vec<String>,
) {
    match resolve_auth_url(&auth.url, base_url, single_target_url) {
        Ok(combined) => match parse_template(&combined) {
            Ok(tpl) => {
                let dummy = tpl.render_with_dummy();
                if let Err(err) = validate_target_url(&dummy) {
                    field_errors.insert("auth.url".to_string(), err.to_string());
                }
            }
            Err(err) => {
                field_errors.insert(
                    "auth.url".to_string(),
                    format!("auth URL template error: {err}"),
                );
            }
        },
        Err(err) => {
            field_errors.insert("auth.url".to_string(), err);
        }
    }

    for (idx, hdr) in auth.headers.iter().enumerate() {
        if !hdr.enabled {
            continue;
        }
        match parse_template(&hdr.value) {
            Ok(tpl) => {
                let dummy_val = tpl.render_with_dummy();
                if let Err(err) = crate::config::validate_header_entry(&hdr.name, &dummy_val) {
                    field_errors.insert(format!("auth.headers.{idx}"), err.to_string());
                }
            }
            Err(err) => {
                field_errors.insert(
                    format!("auth.headers.{idx}"),
                    format!("auth header '{}' template error: {err}", hdr.name.trim()),
                );
            }
        }
    }

    match auth.body_mode {
        AuthBodyMode::None => {}
        AuthBodyMode::RawJson => {
            if let Some(ref body) = auth.body {
                if body.trim().is_empty() {
                    warnings.push("Auth body_mode is raw_json but auth body is empty.".to_string());
                } else if let Err(err) = parse_template(body) {
                    field_errors.insert("auth.body".to_string(), format!("auth body template error: {err}"));
                }
            } else {
                warnings.push("Auth body_mode is raw_json but auth body is empty.".to_string());
            }
        }
        AuthBodyMode::FormUrlEncoded => {
            let mut enabled_count = 0usize;
            for (idx, field) in auth.form_fields.iter().enumerate() {
                if !field.enabled {
                    continue;
                }
                enabled_count += 1;
                if field.key.trim().is_empty() {
                    field_errors.insert(
                        format!("auth.form_fields.{idx}.key"),
                        "auth form field key cannot be empty".to_string(),
                    );
                }
                if let Err(err) = parse_template(&field.value) {
                    field_errors.insert(
                        format!("auth.form_fields.{idx}.value"),
                        format!("auth form field '{}' template error: {err}", field.key.trim()),
                    );
                }
            }
            if enabled_count == 0 {
                warnings.push(
                    "Auth body_mode is form_urlencoded but no enabled form fields are configured."
                        .to_string(),
                );
            }
        }
        AuthBodyMode::File => match auth.body_file.as_ref() {
            None => {
                field_errors.insert(
                    "auth.body_file".to_string(),
                    "select an auth request body file".to_string(),
                );
            }
            Some(path) => {
                let path_str = path.to_string_lossy();
                let trimmed = path_str.trim();
                if trimmed.is_empty() {
                    field_errors.insert(
                        "auth.body_file".to_string(),
                        "auth body file path cannot be empty".to_string(),
                    );
                } else {
                    match fs::read(trimmed) {
                        Ok(bytes) => {
                            if let Ok(text) = std::str::from_utf8(&bytes) {
                                if let Err(err) = parse_template(text) {
                                    field_errors.insert(
                                        "auth.body_file".to_string(),
                                        format!("auth body file '{trimmed}' template error: {err}"),
                                    );
                                }
                            }
                        }
                        Err(err) => {
                            field_errors.insert(
                                "auth.body_file".to_string(),
                                format!("cannot read auth body file '{trimmed}': {err}"),
                            );
                        }
                    }
                }
            }
        },
    }

    if let Err(err) = compile_extractor_source(&auth.token_source) {
        field_errors.insert("auth.token_source".to_string(), err);
    }

    if let Some(ref exp_path) = auth.expiry.expires_in_path {
        if !exp_path.trim().is_empty() {
            if let Err(err) = parse_json_path(exp_path) {
                field_errors.insert("auth.expiry.expires_in_path".to_string(), err);
            }
        }
    }

    if let Some(ref ttl_raw) = auth.expiry.fixed_ttl {
        if !ttl_raw.trim().is_empty() {
            match parse_duration(ttl_raw) {
                Ok(d) if d.is_zero() => {
                    field_errors.insert(
                        "auth.expiry.fixed_ttl".to_string(),
                        "auth fixed TTL must be greater than 0s".to_string(),
                    );
                }
                Ok(_) => {}
                Err(err) => {
                    field_errors.insert("auth.expiry.fixed_ttl".to_string(), err);
                }
            }
        }
    }

    if let Err(err) = parse_duration(&auth.expiry.refresh_margin) {
        field_errors.insert("auth.expiry.refresh_margin".to_string(), err);
    }

    if let Some(ref timeout_raw) = auth.timeout {
        if !timeout_raw.trim().is_empty() {
            match parse_timeout(timeout_raw) {
                Ok(d) if d.is_zero() => {
                    field_errors.insert(
                        "auth.timeout".to_string(),
                        "auth timeout must be greater than 0ms".to_string(),
                    );
                }
                Ok(_) => {}
                Err(err) => {
                    field_errors.insert("auth.timeout".to_string(), err);
                }
            }
        }
    }
}

/// Compiles an enabled [`AuthConfigInput`] into a [`CompiledAuthConfig`].
pub fn compile_auth_config(
    auth: &AuthConfigInput,
    base_url: Option<&str>,
    single_target_url: Option<&str>,
    default_timeout: Duration,
) -> Result<CompiledAuthConfig, String> {
    let mut field_errors = HashMap::new();
    let mut warnings = Vec::new();
    validate_auth_config(
        auth,
        base_url,
        single_target_url,
        &mut field_errors,
        &mut warnings,
    );
    if !field_errors.is_empty() {
        let first = field_errors.into_values().next().unwrap_or_default();
        return Err(first);
    }

    let injection = match &auth.injection {
        TokenInjection::BearerHeader => CompiledTokenInjection::BearerHeader,
        TokenInjection::CustomHeader {
            header_name,
            prefix,
        } => CompiledTokenInjection::CustomHeader {
            header_name: HeaderName::from_str(header_name.trim())
                .map_err(|err| format!("invalid custom auth header '{header_name}': {err}"))?,
            prefix: prefix.clone(),
        },
        TokenInjection::QueryParam { param_name } => CompiledTokenInjection::QueryParam {
            param_name: param_name.trim().to_string(),
        },
        TokenInjection::VariableOnly => CompiledTokenInjection::VariableOnly,
    };

    match &auth.source {
        AuthSource::HttpEndpoint => {
            let combined_url = resolve_auth_url(&auth.url, base_url, single_target_url)?;
            let url_template = parse_template(&combined_url)?;
            let target_preview = sanitize_url_string_preserving_templates(&combined_url);

            let mut sensitive_secrets = Vec::new();
            if let Ok(parsed) = Url::parse(&combined_url) {
                if let Some(pw) = parsed.password() {
                    if !pw.is_empty() {
                        sensitive_secrets.push(pw.to_string());
                    }
                }
            }

            let mut headers = Vec::with_capacity(auth.headers.len());
            for entry in &auth.headers {
                if !entry.enabled {
                    continue;
                }
                let name_trimmed = entry.name.trim();
                let header_name = HeaderName::from_bytes(name_trimmed.as_bytes())
                    .map_err(|err| format!("invalid auth header name '{name_trimmed}': {err}"))?;
                let value_template = parse_template(entry.value.trim())?;
                let sensitive = is_sensitive_header(name_trimmed);
                if sensitive && !entry.value.trim().is_empty() {
                    sensitive_secrets.push(entry.value.trim().to_string());
                }
                headers.push(CompiledHeader {
                    name: header_name,
                    value_template,
                    sensitive,
                });
            }

            let body = match auth.body_mode {
                AuthBodyMode::None => CompiledAuthBody::None,
                AuthBodyMode::RawJson => match auth.body.as_ref() {
                    Some(raw) if !raw.is_empty() => {
                        collect_json_secrets(raw, &mut sensitive_secrets);
                        CompiledAuthBody::RawJson(parse_template(raw)?)
                    }
                    _ => CompiledAuthBody::None,
                },
                AuthBodyMode::FormUrlEncoded => {
                    let mut fields = Vec::new();
                    for field in &auth.form_fields {
                        if !field.enabled {
                            continue;
                        }
                        let key = field.key.trim().to_string();
                        let is_secret = field.sensitive || is_sensitive_var_name(&key);
                        if is_secret && !field.value.is_empty() {
                            sensitive_secrets.push(field.value.clone());
                        }
                        let val_tpl = parse_template(&field.value)?;
                        fields.push((key, val_tpl));
                    }
                    CompiledAuthBody::FormUrlEncoded(fields)
                }
                AuthBodyMode::File => {
                    let path = auth
                        .body_file
                        .as_ref()
                        .ok_or_else(|| "auth body file path missing".to_string())?;
                    let path_str = path.to_string_lossy();
                    let trimmed = path_str.trim();
                    let bytes = fs::read(trimmed)
                        .map_err(|err| format!("failed to read auth body file '{trimmed}': {err}"))?;
                    if bytes.is_empty() {
                        CompiledAuthBody::None
                    } else if let Ok(text) = std::str::from_utf8(&bytes) {
                        collect_json_secrets(text, &mut sensitive_secrets);
                        CompiledAuthBody::FileText(parse_template(text)?)
                    } else {
                        CompiledAuthBody::FileBinary(bytes)
                    }
                }
            };

            let token_source = compile_extractor_source(&auth.token_source)?;
            let expires_in_path = auth
                .expiry
                .expires_in_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(parse_json_path)
                .transpose()?;

            let fixed_ttl = auth
                .expiry
                .fixed_ttl
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(parse_duration)
                .transpose()?;

            let refresh_margin = parse_duration(&auth.expiry.refresh_margin)?;
            let timeout = match auth.timeout.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(raw) => parse_timeout(raw)?,
                None => default_timeout,
            };

            Ok(CompiledAuthConfig {
                source: CompiledAuthSource::HttpEndpoint {
                    method: Method::from(auth.method),
                    url_template,
                    headers,
                    body,
                    token_source,
                },
                target_preview,
                token_source_label: auth.token_source.display_label(),
                variable_name: auth.variable_name.trim().to_string(),
                injection,
                scope: auth.scope,
                expires_in_path,
                fixed_ttl,
                refresh_margin,
                refresh_on_401: auth.expiry.refresh_on_401,
                timeout,
                sensitive_secrets,
            })
        }
        AuthSource::StaticToken { value } => {
            let trimmed = value.trim();
            let value_template = parse_template(trimmed)?;
            let mut sensitive_secrets = Vec::new();
            let target_preview = if value_template.is_static() {
                if !trimmed.is_empty() {
                    sensitive_secrets.push(trimmed.to_string());
                }
                "static token".to_string()
            } else {
                "static template".to_string()
            };
            Ok(CompiledAuthConfig {
                source: CompiledAuthSource::StaticToken { value_template },
                target_preview,
                token_source_label: "static".to_string(),
                variable_name: auth.variable_name.trim().to_string(),
                injection,
                scope: auth.scope,
                expires_in_path: None,
                fixed_ttl: None,
                refresh_margin: Duration::ZERO,
                refresh_on_401: false,
                timeout: default_timeout,
                sensitive_secrets,
            })
        }
        AuthSource::File {
            path,
            format,
            token_source,
        } => {
            let trimmed_path = PathBuf::from(path.to_string_lossy().trim());
            let (compiled_ext, label) = match format {
                StaticFileFormat::Raw => (None, "file:raw".to_string()),
                StaticFileFormat::Json => (
                    Some(compile_extractor_source(token_source)?),
                    format!("file:{}", token_source.display_label()),
                ),
            };
            Ok(CompiledAuthConfig {
                target_preview: trimmed_path.display().to_string(),
                source: CompiledAuthSource::File {
                    path: trimmed_path,
                    format: *format,
                    token_source: compiled_ext,
                },
                token_source_label: label,
                variable_name: auth.variable_name.trim().to_string(),
                injection,
                scope: auth.scope,
                expires_in_path: None,
                fixed_ttl: None,
                refresh_margin: Duration::ZERO,
                refresh_on_401: false,
                timeout: default_timeout,
                sensitive_secrets: Vec::new(),
            })
        }
        AuthSource::EnvVar { name } => {
            let trimmed = name.trim().to_string();
            Ok(CompiledAuthConfig {
                target_preview: format!("${trimmed}"),
                token_source_label: format!("env:{trimmed}"),
                source: CompiledAuthSource::EnvVar { name: trimmed },
                variable_name: auth.variable_name.trim().to_string(),
                injection,
                scope: auth.scope,
                expires_in_path: None,
                fixed_ttl: None,
                refresh_margin: Duration::ZERO,
                refresh_on_401: false,
                timeout: default_timeout,
                sensitive_secrets: Vec::new(),
            })
        }
    }
}

fn collect_json_secrets(raw: &str, secrets: &mut Vec<String>) {
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) {
        collect_json_value_secrets(&val, secrets);
    }
}

fn collect_json_value_secrets(val: &serde_json::Value, secrets: &mut Vec<String>) {
    match val {
        serde_json::Value::Object(map) => {
            for (k, v) in map {
                if is_sensitive_var_name(k) {
                    if let Some(s) = v.as_str() {
                        if !s.is_empty() {
                            secrets.push(s.to_string());
                        }
                    }
                } else {
                    collect_json_value_secrets(v, secrets);
                }
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr {
                collect_json_value_secrets(item, secrets);
            }
        }
        _ => {}
    }
}

/// Executes a bounded 1-shot token acquisition test for `POST /api/auth/test`.
pub async fn execute_auth_test(
    auth: &AuthConfigInput,
    base_url: Option<&str>,
    single_target_url: Option<&str>,
    default_timeout: Duration,
    initial_vars: &HashMap<String, String>,
) -> AuthTestResponse {
    let injection_summary = auth.injection.summary(&auth.variable_name);
    if !auth.enabled {
        return AuthTestResponse {
            passed: false,
            status_code: None,
            latency_ms: 0.0,
            token_length: None,
            token_preview_redacted: None,
            expires_in_secs: None,
            injection_summary,
            error: Some("authentication is disabled".to_string()),
        };
    }

    let compiled = match compile_auth_config(auth, base_url, single_target_url, default_timeout) {
        Ok(c) => c,
        Err(err) => {
            return AuthTestResponse {
                passed: false,
                status_code: None,
                latency_ms: 0.0,
                token_length: None,
                token_preview_redacted: None,
                expires_in_secs: None,
                injection_summary,
                error: Some(err),
            };
        }
    };

    let client = match Client::builder()
        .pool_max_idle_per_host(1)
        .tcp_nodelay(true)
        .timeout(compiled.timeout)
        .redirect(Policy::none())
        .no_proxy()
        .user_agent(crate::client::DEFAULT_USER_AGENT)
        .build()
    {
        Ok(c) => c,
        Err(err) => {
            return AuthTestResponse {
                passed: false,
                status_code: None,
                latency_ms: 0.0,
                token_length: None,
                token_preview_redacted: None,
                expires_in_secs: None,
                injection_summary: compiled.injection.summary(&compiled.variable_name),
                error: Some(format!("failed to build auth test client: {err}")),
            };
        }
    };

    let built_ins = BuiltInVars {
        vu_id: 0,
        iteration: 1,
        timestamp_ms: current_timestamp_ms(),
    };
    let start = Instant::now();
    let outcome = tokio::time::timeout(
        Duration::from_secs(30),
        compiled.acquire_token(&client, initial_vars, &built_ins, 1),
    )
    .await;

    let latency_ms = start.elapsed().as_secs_f64() * 1000.0;
    match outcome {
        Ok(Ok(acq)) => {
            let len = acq.token.raw_token.len();
            AuthTestResponse {
                passed: true,
                status_code: acq.status_code,
                latency_ms,
                token_length: Some(len),
                token_preview_redacted: Some(format!("[REDACTED (len={len})]")),
                expires_in_secs: acq.token.expires_in_secs,
                injection_summary: compiled.injection.summary(&compiled.variable_name),
                error: None,
            }
        }
        Ok(Err(err)) => AuthTestResponse {
            passed: false,
            status_code: err.status_code,
            latency_ms,
            token_length: None,
            token_preview_redacted: None,
            expires_in_secs: None,
            injection_summary: compiled.injection.summary(&compiled.variable_name),
            error: Some(scrub_sensitive_text(&err.message, &compiled.sensitive_secrets)),
        },
        Err(_) => AuthTestResponse {
            passed: false,
            status_code: None,
            latency_ms,
            token_length: None,
            token_preview_redacted: None,
            expires_in_secs: None,
            injection_summary: compiled.injection.summary(&compiled.variable_name),
            error: Some("auth test request exceeded 30s timeout".to_string()),
        },
    }
}

/// Returns a cloned [`AuthConfigInput`] with URL userinfo, static tokens, headers, form fields, and body secrets masked.
///
/// Template-only values (such as `"Bearer {{access_token}}"` or `"{{client_secret}}"`) are preserved.
pub fn redact_auth_config(auth: &AuthConfigInput) -> AuthConfigInput {
    let mut out = auth.clone();
    out.url = sanitize_url_string_preserving_templates(&out.url);

    if let AuthSource::StaticToken { ref mut value } = out.source {
        if !value.is_empty() && !is_template_only_value(value) {
            *value = REDACTED_VALUE.to_string();
        }
    }

    for header in &mut out.headers {
        if is_sensitive_header(&header.name)
            && !header.value.is_empty()
            && !is_template_only_value(&header.value)
        {
            header.value = REDACTED_VALUE.to_string();
        }
    }

    for field in &mut out.form_fields {
        if (field.sensitive || is_sensitive_var_name(&field.key))
            && !field.value.is_empty()
            && !is_template_only_value(&field.value)
        {
            field.value = REDACTED_VALUE.to_string();
        }
    }

    if let Some(ref body) = out.body {
        if !body.is_empty() {
            out.body = Some(redact_auth_body(body, out.body_mode));
        }
    }

    out
}

fn redact_auth_body(raw: &str, mode: AuthBodyMode) -> String {
    if let Ok(mut json_val) = serde_json::from_str::<serde_json::Value>(raw) {
        redact_json_value_in_place(&mut json_val);
        if let Ok(serialized) = serde_json::to_string(&json_val) {
            return serialized;
        }
    }

    if mode == AuthBodyMode::FormUrlEncoded || raw.contains('=') {
        let mut pairs = Vec::new();
        let mut any_eq = false;
        for segment in raw.split('&') {
            if let Some((k, v)) = segment.split_once('=') {
                any_eq = true;
                if is_sensitive_var_name(k) && !v.is_empty() && !is_template_only_value(v) {
                    pairs.push(format!("{k}={REDACTED_VALUE}"));
                } else {
                    pairs.push(segment.to_string());
                }
            } else {
                pairs.push(segment.to_string());
            }
        }
        if any_eq {
            return pairs.join("&");
        }
    }

    if is_template_only_value(raw) {
        raw.to_string()
    } else {
        REDACTED_VALUE.to_string()
    }
}

fn redact_json_value_in_place(val: &mut serde_json::Value) {
    match val {
        serde_json::Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                if is_sensitive_var_name(k) {
                    let should_mask = match v {
                        serde_json::Value::String(s) => !s.is_empty() && !is_template_only_value(s),
                        serde_json::Value::Null => false,
                        _ => true,
                    };
                    if should_mask {
                        *v = serde_json::Value::String(REDACTED_VALUE.to_string());
                    }
                } else {
                    redact_json_value_in_place(v);
                }
            }
        }
        serde_json::Value::Array(arr) => {
            for item in arr.iter_mut() {
                redact_json_value_in_place(item);
            }
        }
        _ => {}
    }
}
