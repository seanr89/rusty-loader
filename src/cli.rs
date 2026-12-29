use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;

use clap::{Parser, ValueEnum};
use reqwest::header::{HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};

/// High-performance, concurrent API load testing CLI written in Rust.
#[derive(Debug, Clone, Parser)]
#[command(
    name = "rusty-loader",
    version,
    about = "High-performance, concurrent API load testing CLI written in Rust",
    long_about = None
)]
pub struct Cli {
    /// Target endpoint URL (e.g. https://api.example.com/v1/ping)
    #[arg(
        short = 'u',
        long = "url",
        required_unless_present_any = ["changelog", "desktop", "ui_serve", "scenario", "openapi"],
        default_value = ""
    )]
    pub url: String,

    /// Path to an ordered multi-step API sequence scenario JSON file
    #[arg(long = "scenario")]
    pub scenario: Option<PathBuf>,

    /// Path to an OpenAPI 3.0 / 3.1 specification file (JSON or YAML)
    #[arg(long = "openapi", conflicts_with = "scenario")]
    pub openapi: Option<PathBuf>,

    /// Override the server / base URL when ingesting an OpenAPI specification
    #[arg(long = "openapi-server")]
    pub openapi_server: Option<String>,

    /// Select and order OpenAPI operations by operationId or METHOD:/path (repeatable)
    #[arg(long = "openapi-op")]
    pub openapi_ops: Vec<String>,

    /// Filter OpenAPI operations by tag (repeatable)
    #[arg(long = "openapi-tag")]
    pub openapi_tags: Vec<String>,

    /// Enable optional query and header parameters from an OpenAPI specification
    #[arg(long = "openapi-include-optional", default_value_t = false)]
    pub openapi_include_optional: bool,

    /// Configuration mode generated from an OpenAPI specification (auto, single, or sequence)
    #[arg(long = "openapi-mode", default_value = "auto", ignore_case = true)]
    pub openapi_mode: CliOpenApiMode,

    /// Authentication strategy applied when importing an OpenAPI specification (auto, dynamic, static, or none)
    #[arg(long = "openapi-auth-strategy", default_value = "auto", ignore_case = true)]
    pub openapi_auth_strategy: CliOpenApiAuthStrategy,

    /// Optional override token endpoint URL when importing OpenAPI with dynamic auth strategy
    #[arg(long = "openapi-auth-token-url")]
    pub openapi_auth_token_url: Option<String>,

    /// Write the generated scenario JSON configuration to disk and exit without sending load traffic
    #[arg(long = "export-scenario")]
    pub export_scenario: Option<PathBuf>,

    /// Validate and print the pre-run API sequence review without sending load traffic
    #[arg(long = "review", default_value_t = false)]
    pub review: bool,

    /// Execute a single-VU, 1-iteration trace with redacted diagnostics and exit
    #[arg(long = "dry-run", default_value_t = false)]
    pub dry_run: bool,

    /// Execute an individual pre-flight test probe for one configured event (e.g. auth, single_target, or a step ID) and exit
    #[arg(long = "test-event", conflicts_with = "preflight_async")]
    pub test_event: Option<String>,

    /// Execute concurrent async pre-flight test probes across all configured events (including Auth) and exit
    #[arg(long = "preflight-async", default_value_t = false)]
    pub preflight_async: bool,

    /// Print the embedded CHANGELOG.md release notes and exit
    #[arg(long = "changelog", default_value_t = false)]
    pub changelog: bool,

    /// Launch the interactive macOS desktop UI window
    #[arg(long = "desktop", visible_alias = "ui", default_value_t = false)]
    pub desktop: bool,

    /// Start the interactive configuration & telemetry web workbench on loopback
    #[arg(long = "ui-serve", default_value_t = false)]
    pub ui_serve: bool,

    /// Number of concurrent virtual users / workers
    #[arg(short = 'c', long = "concurrency", default_value_t = 50)]
    pub concurrency: usize,

    /// Total benchmark duration (e.g. 30s, 2m, 1000ms, or raw seconds like 60)
    #[arg(
        short = 'd',
        long = "duration",
        default_value = "30s",
        value_parser = parse_duration
    )]
    pub duration: Duration,

    /// HTTP request method
    #[arg(
        short = 'm',
        long = "method",
        default_value = "GET",
        ignore_case = true
    )]
    pub method: HttpMethod,

    /// Key-value request headers, repeatable (e.g. -H "Authorization: Bearer xyz")
    #[arg(short = 'H', long = "header")]
    pub headers: Vec<String>,

    /// Optional request body as raw string or file path prefixed with '@' (e.g. @payload.json)
    #[arg(short = 'b', long = "body")]
    pub body: Option<String>,

    /// Request timeout (e.g. 5000ms, 5s, or raw milliseconds like 2000)
    #[arg(
        short = 't',
        long = "timeout",
        default_value = "5000ms",
        value_parser = parse_timeout
    )]
    pub timeout: Duration,

    /// Ramp-up duration to incrementally reach target concurrency (e.g. 10s, 1m, or raw seconds)
    #[arg(
        long = "ramp-up",
        default_value = "0s",
        value_parser = parse_duration
    )]
    pub ramp_up: Duration,

    /// Optional file path to write the final JSON benchmark report
    #[arg(long = "output-json")]
    pub output_json: Option<PathBuf>,

    /// Optional file path to write time-series and summary CSV benchmark telemetry
    #[arg(long = "output-csv")]
    pub output_csv: Option<PathBuf>,

    /// Optional file path to write an offline PDF summary and chart report
    #[arg(long = "output-pdf")]
    pub output_pdf: Option<PathBuf>,

    /// Enable the embedded real-time web monitoring dashboard during the run
    #[arg(long = "gui", default_value_t = false)]
    pub gui: bool,

    /// Port to bind the embedded GUI server (0 assigns an ephemeral port)
    #[arg(long = "gui-port", default_value_t = 8080)]
    pub gui_port: u16,

    /// IP address to bind the embedded GUI server (loopback 127.0.0.1 by default)
    #[arg(long = "gui-bind", default_value = "127.0.0.1")]
    pub gui_bind: String,

    /// Automatically open the GUI dashboard URL in the default browser on startup
    #[arg(long = "gui-open", default_value_t = false)]
    pub gui_open: bool,

    /// Keep the GUI dashboard server running after completion until Ctrl+C
    #[arg(long = "gui-keep-alive", default_value_t = false)]
    pub gui_keep_alive: bool,

    /// Token acquisition endpoint URL (absolute or relative to target origin / scenario base URL)
    #[arg(long = "auth-url")]
    pub auth_url: Option<String>,

    /// Static access token value or {{var}} template (alternative to --auth-url)
    #[arg(long = "auth-token")]
    pub auth_token: Option<String>,

    /// Path to a local file containing the access token (raw text or JSON, alternative to --auth-url)
    #[arg(long = "auth-file")]
    pub auth_file: Option<PathBuf>,

    /// Format of --auth-file contents (raw or json)
    #[arg(long = "auth-file-format", default_value = "raw", ignore_case = true)]
    pub auth_file_format: CliAuthFileFormat,

    /// Name of an environment variable holding the access token (alternative to --auth-url)
    #[arg(long = "auth-env")]
    pub auth_env: Option<String>,

    /// HTTP method for token acquisition requests
    #[arg(long = "auth-method", default_value = "POST", ignore_case = true)]
    pub auth_method: HttpMethod,

    /// Header for token acquisition requests, repeatable (e.g. --auth-header "Accept: application/json")
    #[arg(long = "auth-header")]
    pub auth_header: Vec<String>,

    /// Body for token acquisition requests as raw JSON or '@path/to/file'
    #[arg(long = "auth-body")]
    pub auth_body: Option<String>,

    /// Form URL-encoded field for token acquisition requests, repeatable (KEY=VALUE)
    #[arg(long = "auth-form")]
    pub auth_form: Vec<String>,

    /// JSONPath expression to extract the access token from the auth response
    #[arg(long = "auth-json-path", default_value = "$.access_token")]
    pub auth_json_path: String,

    /// Optional JSONPath expression to extract token TTL in seconds (e.g. $.expires_in)
    #[arg(long = "auth-expires-in-path")]
    pub auth_expires_in_path: Option<String>,

    /// Token ownership scope across virtual users (shared or per-vu)
    #[arg(long = "auth-scope", default_value = "shared", ignore_case = true)]
    pub auth_scope: CliAuthScope,

    /// Custom HTTP header name for injecting the acquired token (default: Authorization Bearer)
    #[arg(long = "auth-header-name")]
    pub auth_header_name: Option<String>,

    /// Optional token prefix when using --auth-header-name (e.g. "Bearer " or "Token ")
    #[arg(long = "auth-prefix")]
    pub auth_prefix: Option<String>,
}

/// Token acquisition scope selected via `--auth-scope`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[clap(rename_all = "kebab-case")]
pub enum CliAuthScope {
    #[default]
    Shared,
    PerVu,
}

/// File format selected via `--auth-file-format`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[clap(rename_all = "kebab-case")]
pub enum CliAuthFileFormat {
    #[default]
    Raw,
    Json,
}

/// Auth strategy selected via `--openapi-auth-strategy`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[clap(rename_all = "kebab-case")]
pub enum CliOpenApiAuthStrategy {
    #[default]
    Auto,
    Dynamic,
    Static,
    None,
}

/// Target mode selected via `--openapi-mode`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum, Serialize, Deserialize)]
#[clap(rename_all = "kebab-case")]
pub enum CliOpenApiMode {
    #[default]
    Auto,
    Single,
    Sequence,
}

/// Supported HTTP methods for load testing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize)]
#[clap(rename_all = "UPPER")]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Delete,
    Patch,
    Head,
}

impl<'de> Deserialize<'de> for HttpMethod {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        raw.parse::<Self>().map_err(serde::de::Error::custom)
    }
}

impl From<HttpMethod> for reqwest::Method {
    fn from(method: HttpMethod) -> Self {
        match method {
            HttpMethod::Get => reqwest::Method::GET,
            HttpMethod::Post => reqwest::Method::POST,
            HttpMethod::Put => reqwest::Method::PUT,
            HttpMethod::Delete => reqwest::Method::DELETE,
            HttpMethod::Patch => reqwest::Method::PATCH,
            HttpMethod::Head => reqwest::Method::HEAD,
        }
    }
}

impl std::fmt::Display for HttpMethod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            HttpMethod::Get => "GET",
            HttpMethod::Post => "POST",
            HttpMethod::Put => "PUT",
            HttpMethod::Delete => "DELETE",
            HttpMethod::Patch => "PATCH",
            HttpMethod::Head => "HEAD",
        };
        write!(f, "{s}")
    }
}

impl FromStr for HttpMethod {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_uppercase().as_str() {
            "GET" => Ok(HttpMethod::Get),
            "POST" => Ok(HttpMethod::Post),
            "PUT" => Ok(HttpMethod::Put),
            "DELETE" => Ok(HttpMethod::Delete),
            "PATCH" => Ok(HttpMethod::Patch),
            "HEAD" => Ok(HttpMethod::Head),
            other => Err(format!(
                "unsupported HTTP method '{other}': expected GET, POST, PUT, DELETE, PATCH, or HEAD"
            )),
        }
    }
}

/// Parses a duration string (`"30s"`, `"2m"`, `"500ms"`, `"1h"`) or raw integer seconds (`"60"`).
pub fn parse_duration(input: &str) -> Result<Duration, String> {
    parse_duration_with_default_unit(input, DefaultUnit::Seconds)
}

/// Parses a timeout duration string (`"5000ms"`, `"5s"`, `"1m"`) or raw integer milliseconds (`"2000"`).
pub fn parse_timeout(input: &str) -> Result<Duration, String> {
    parse_duration_with_default_unit(input, DefaultUnit::Milliseconds)
}

#[derive(Debug, Clone, Copy)]
enum DefaultUnit {
    Seconds,
    Milliseconds,
}

fn parse_duration_with_default_unit(
    input: &str,
    default_unit: DefaultUnit,
) -> Result<Duration, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("duration cannot be empty".to_string());
    }

    if let Some(num_str) = trimmed.strip_suffix("ms") {
        let val = parse_u64(num_str, trimmed)?;
        Ok(Duration::from_millis(val))
    } else if let Some(num_str) = trimmed.strip_suffix('s') {
        let val = parse_u64(num_str, trimmed)?;
        Ok(Duration::from_secs(val))
    } else if let Some(num_str) = trimmed.strip_suffix('m') {
        let val = parse_u64(num_str, trimmed)?;
        val.checked_mul(60)
            .map(Duration::from_secs)
            .ok_or_else(|| format!("duration overflow in '{trimmed}'"))
    } else if let Some(num_str) = trimmed.strip_suffix('h') {
        let val = parse_u64(num_str, trimmed)?;
        val.checked_mul(3600)
            .map(Duration::from_secs)
            .ok_or_else(|| format!("duration overflow in '{trimmed}'"))
    } else {
        let val = parse_u64(trimmed, trimmed)?;
        match default_unit {
            DefaultUnit::Seconds => Ok(Duration::from_secs(val)),
            DefaultUnit::Milliseconds => Ok(Duration::from_millis(val)),
        }
    }
}

fn parse_u64(num_str: &str, original: &str) -> Result<u64, String> {
    let num_trimmed = num_str.trim();
    if num_trimmed.is_empty() {
        return Err(format!("missing numeric value in duration '{original}'"));
    }
    num_trimmed.parse::<u64>().map_err(|_| {
        format!(
            "invalid duration '{original}': expected a non-negative integer followed by optional unit (ms, s, m, h)"
        )
    })
}

/// Parses a single `"Key: Value"` header string into `(HeaderName, HeaderValue)`.
pub fn parse_header(raw: &str) -> Result<(HeaderName, HeaderValue), String> {
    let (key, value) = raw.split_once(':').ok_or_else(|| {
        format!("malformed header '{raw}': expected 'Key: Value' format with a ':' separator")
    })?;

    let key_trimmed = key.trim();
    if key_trimmed.is_empty() {
        return Err(format!("malformed header '{raw}': header name cannot be empty"));
    }

    let header_name = HeaderName::from_str(key_trimmed)
        .map_err(|e| format!("invalid header name '{key_trimmed}': {e}"))?;

    let value_trimmed = value.trim();
    let header_value = HeaderValue::from_str(value_trimmed)
        .map_err(|e| format!("invalid header value for '{key_trimmed}': {e}"))?;

    Ok((header_name, header_value))
}
