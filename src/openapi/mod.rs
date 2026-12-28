//! OpenAPI 3.0 / 3.1 JSON & YAML inspection and configuration generation.

pub mod mapper;
pub mod model;
pub mod parser;
pub mod resolver;
pub mod schema_gen;

use std::fs;
use std::path::Path;

pub use mapper::sanitize_var_name;
pub use model::{
    OpenApiAuthCandidate, OpenApiAuthStrategy, OpenApiCatalog, OpenApiError,
    OpenApiGenerateOptions, OpenApiGenerationResult, OpenApiOperationSummary, OpenApiParamLocation,
    OpenApiParamPreview, OpenApiSecurityKind, OpenApiSecuritySchemeSummary, OpenApiServerInfo,
    OpenApiServerVariable, OpenApiTargetMode, OpenApiWarning, MAX_OPENAPI_SPEC_BYTES,
    MAX_REF_DEPTH, MAX_SCHEMA_SYNTHESIS_DEPTH, MAX_SYNTHESIZED_PROPERTIES,
};

use mapper::generate_config_from_parsed;
use parser::parse_openapi_str;

/// Inspects an OpenAPI 3.0 / 3.1 specification string (JSON or YAML) and returns its catalog.
pub fn inspect_openapi_str(
    raw: &str,
    format_hint: Option<&str>,
) -> Result<OpenApiCatalog, OpenApiError> {
    Ok(parse_openapi_str(raw, format_hint)?.catalog)
}

/// Reads and inspects an OpenAPI 3.0 / 3.1 specification file on disk.
pub fn inspect_openapi_file(path: &Path) -> Result<OpenApiCatalog, OpenApiError> {
    let (raw, format_hint) = read_bounded_spec_file(path)?;
    inspect_openapi_str(&raw, format_hint.as_deref())
}

/// Parses an OpenAPI string and materializes a [`BenchmarkConfigInput`] from `options`.
pub fn generate_config_from_str(
    raw: &str,
    format_hint: Option<&str>,
    options: &OpenApiGenerateOptions,
) -> Result<OpenApiGenerationResult, OpenApiError> {
    let parsed = parse_openapi_str(raw, format_hint)?;
    generate_config_from_parsed(parsed, options)
}

/// Reads an OpenAPI file on disk and materializes a [`BenchmarkConfigInput`] from `options`.
pub fn generate_config_from_file(
    path: &Path,
    options: &OpenApiGenerateOptions,
) -> Result<OpenApiGenerationResult, OpenApiError> {
    let (raw, format_hint) = read_bounded_spec_file(path)?;
    generate_config_from_str(&raw, format_hint.as_deref(), options)
}

fn read_bounded_spec_file(path: &Path) -> Result<(String, Option<String>), OpenApiError> {
    let meta = fs::metadata(path).map_err(|source| OpenApiError::FileReadError {
        path: path.display().to_string(),
        source,
    })?;
    if meta.len() > MAX_OPENAPI_SPEC_BYTES as u64 {
        return Err(OpenApiError::SpecTooLarge {
            size_bytes: meta.len(),
            max_bytes: MAX_OPENAPI_SPEC_BYTES,
        });
    }

    let raw = fs::read_to_string(path).map_err(|source| OpenApiError::FileReadError {
        path: path.display().to_string(),
        source,
    })?;

    let format_hint = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|s| s.to_ascii_lowercase());

    Ok((raw, format_hint))
}
