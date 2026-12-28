//! Data models, constants, and error types for OpenAPI 3.0 / 3.1 inspection and config generation.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::cli::HttpMethod;
use crate::config::BenchmarkConfigInput;
use crate::scenario::StatusExpectation;

/// Maximum OpenAPI specification payload size accepted (10 MiB).
pub const MAX_OPENAPI_SPEC_BYTES: usize = 10 * 1024 * 1024;

/// Maximum local `$ref` pointer traversal depth before breaking recursion.
pub const MAX_REF_DEPTH: usize = 32;

/// Maximum recursive schema nesting depth during deterministic JSON synthesis.
pub const MAX_SCHEMA_SYNTHESIS_DEPTH: usize = 8;

/// Maximum object properties synthesized at a single schema level.
pub const MAX_SYNTHESIZED_PROPERTIES: usize = 64;

const fn default_true() -> bool {
    true
}

/// Structured errors returned while reading, parsing, or mapping an OpenAPI specification.
#[derive(Debug, Error)]
pub enum OpenApiError {
    #[error("failed to read OpenAPI specification file '{path}': {source}")]
    FileReadError {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("OpenAPI specification exceeds maximum allowed size ({size_bytes} bytes > {max_bytes} bytes)")]
    SpecTooLarge { size_bytes: u64, max_bytes: usize },

    #[error("failed to parse OpenAPI specification: {0}")]
    ParseError(String),

    #[error("unsupported specification version: {0}")]
    UnsupportedVersion(String),

    #[error("invalid OpenAPI specification: {0}")]
    InvalidSpec(String),

    #[error("{0}")]
    SelectionError(String),
}

/// Non-fatal diagnostic warning emitted while inspecting or mapping an OpenAPI document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenApiWarning {
    pub code: String,
    pub location: String,
    pub message: String,
}

/// Server URL template variable extracted from `servers[].variables`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenApiServerVariable {
    pub name: String,
    pub default_value: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub enum_values: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Server entry normalized from root, path-item, or operation `servers`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenApiServerInfo {
    pub raw_url: String,
    pub resolved_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<OpenApiServerVariable>,
}

/// Normalized security scheme category from `components.securitySchemes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenApiSecurityKind {
    Bearer,
    Basic,
    ApiKey,
    OAuth2,
    OpenIdConnect,
    Unsupported,
}

/// OpenAPI parameter or API-key injection location.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenApiParamLocation {
    Path,
    Query,
    Header,
    Cookie,
}

/// Summarized security scheme metadata surfaced to the UI picker and mapper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenApiSecuritySchemeSummary {
    pub key: String,
    pub kind: OpenApiSecurityKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<OpenApiParamLocation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameter_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_token_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Preview of a resolved operation parameter (`path`, `query`, `header`, `cookie`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenApiParamPreview {
    pub name: String,
    pub location: OpenApiParamLocation,
    pub required: bool,
    pub example_value: String,
}

/// Normalized catalog entry describing a single supported HTTP operation in an OpenAPI spec.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenApiOperationSummary {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    pub suggested_step_id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub method: HttpMethod,
    pub path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default)]
    pub deprecated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_override: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<OpenApiParamPreview>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_body_media_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_body_preview: Option<String>,
    pub has_request_body: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auth_schemes: Vec<String>,
    #[serde(default)]
    pub auth_disabled: bool,
    pub expected_status: StatusExpectation,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Candidate login/token endpoint discovered in an OpenAPI spec for dynamic auth promotion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenApiAuthCandidate {
    pub operation_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    pub method: HttpMethod,
    pub path: String,
    pub name: String,
}

/// Complete inspection catalog returned for an OpenAPI 3.0 / 3.1 specification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenApiCatalog {
    pub spec_version: String,
    pub title: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<OpenApiServerInfo>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub security_schemes: Vec<OpenApiSecuritySchemeSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auth_candidates: Vec<OpenApiAuthCandidate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operations: Vec<OpenApiOperationSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<OpenApiWarning>,
}

/// How authentication declared in an OpenAPI spec should be mapped into [`BenchmarkConfigInput`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OpenApiAuthStrategy {
    /// Use `oauth_token_url` when present, promote `auth_operation` if supplied, else use `StaticToken` auth provider.
    #[default]
    Auto,
    /// Configure an `HttpEndpoint` auth provider using `token_url`, `oauth_token_url`, or a candidate login endpoint.
    DynamicEndpoint {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token_url: Option<String>,
    },
    /// Configure a `StaticToken` auth provider without injecting duplicate `Authorization` headers.
    StaticToken,
    /// Import operations without configuring an auth provider or injecting auth placeholders.
    None,
}

/// Target configuration mode when generating [`BenchmarkConfigInput`] from OpenAPI operations.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenApiTargetMode {
    #[default]
    Auto,
    Single,
    Sequence,
}

/// User selections controlling how OpenAPI operations materialize into [`BenchmarkConfigInput`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenApiGenerateOptions {
    #[serde(default)]
    pub target_mode: OpenApiTargetMode,
    #[serde(default)]
    pub selected_operations: Vec<String>,
    #[serde(default)]
    pub filter_tags: Vec<String>,
    #[serde(default)]
    pub server_url: Option<String>,
    #[serde(default)]
    pub include_optional_params: bool,
    #[serde(default = "default_true")]
    pub generate_example_bodies: bool,
    #[serde(default)]
    pub auth_strategy: OpenApiAuthStrategy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_operation: Option<String>,
}

impl Default for OpenApiGenerateOptions {
    fn default() -> Self {
        Self {
            target_mode: OpenApiTargetMode::Auto,
            selected_operations: Vec::new(),
            filter_tags: Vec::new(),
            server_url: None,
            include_optional_params: false,
            generate_example_bodies: true,
            auth_strategy: OpenApiAuthStrategy::Auto,
            auth_operation: None,
        }
    }
}

/// Result returned after mapping selected OpenAPI operations into a runnable [`BenchmarkConfigInput`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenApiGenerationResult {
    pub config: BenchmarkConfigInput,
    pub catalog: OpenApiCatalog,
    pub warnings: Vec<OpenApiWarning>,
}
