//! OpenAPI 3.0 / 3.1 JSON & YAML parser and catalog normalizer.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::{Map, Value};

use crate::cli::HttpMethod;
use crate::openapi::model::{
    OpenApiAuthCandidate, OpenApiCatalog, OpenApiError, OpenApiOperationSummary,
    OpenApiParamLocation, OpenApiParamPreview, OpenApiSecurityKind, OpenApiSecuritySchemeSummary,
    OpenApiServerInfo, OpenApiServerVariable, OpenApiWarning, MAX_OPENAPI_SPEC_BYTES,
};
use crate::openapi::resolver::{push_unique_warning, RefResolver};
use crate::openapi::schema_gen::{
    extract_example_or_synthesize_body, extract_param_example_string,
};
use crate::scenario::StatusExpectation;

const SUPPORTED_METHODS: [(&str, HttpMethod); 6] = [
    ("get", HttpMethod::Get),
    ("post", HttpMethod::Post),
    ("put", HttpMethod::Put),
    ("patch", HttpMethod::Patch),
    ("delete", HttpMethod::Delete),
    ("head", HttpMethod::Head),
];

/// Internal parsed operation retaining parameter schemas/metadata and resolved body payload.
#[derive(Debug, Clone)]
pub struct ParsedOperation {
    pub summary: OpenApiOperationSummary,
    pub parameters: Vec<ParsedParameter>,
    pub body_media_type: Option<String>,
    pub body_content: Option<String>,
}

/// Internal parsed parameter ready for Single or Sequence mapping.
#[derive(Debug, Clone)]
pub struct ParsedParameter {
    pub name: String,
    pub location: OpenApiParamLocation,
    pub required: bool,
    pub example_value: String,
}

/// Complete normalized representation produced by parsing an OpenAPI 3.0 / 3.1 document.
#[derive(Debug, Clone)]
pub struct ParsedOpenApiSpec {
    pub catalog: OpenApiCatalog,
    pub security_schemes: HashMap<String, OpenApiSecuritySchemeSummary>,
    pub operations: Vec<ParsedOperation>,
}

/// Parses and normalizes an OpenAPI 3.0 / 3.1 JSON or YAML specification string.
pub fn parse_openapi_str(
    raw: &str,
    format_hint: Option<&str>,
) -> Result<ParsedOpenApiSpec, OpenApiError> {
    let root = parse_raw_document(raw, format_hint)?;
    let root_obj = root
        .as_object()
        .ok_or_else(|| OpenApiError::InvalidSpec("OpenAPI root document must be an object".into()))?;

    let spec_version = validate_openapi_version(root_obj)?;

    let mut warnings = Vec::new();
    let resolver = RefResolver::new(&root);

    let (title, version, description) = extract_info(root_obj);
    let servers = parse_servers(root_obj.get("servers"), &mut warnings, "servers");
    let security_scheme_list = parse_security_schemes(root_obj, &resolver, &mut warnings);
    let security_schemes: HashMap<String, OpenApiSecuritySchemeSummary> = security_scheme_list
        .iter()
        .map(|s| (s.key.clone(), s.clone()))
        .collect();

    let root_security = root_obj.get("security").and_then(Value::as_array);
    let mut tag_set: BTreeSet<String> = collect_top_level_tags(root_obj);

    let mut operations = Vec::new();
    if let Some(paths_val) = root_obj.get("paths") {
        let Some(paths_obj) = paths_val.as_object() else {
            return Err(OpenApiError::InvalidSpec(
                "'paths' must be an object mapping path templates to Path Item objects".into(),
            ));
        };
        if paths_obj.is_empty() {
            push_unique_warning(
                &mut warnings,
                "spec_no_paths",
                "paths",
                "OpenAPI specification contains an empty 'paths' object".to_string(),
            );
        } else {
            for (path_key, raw_path_item) in paths_obj {
                if path_key.starts_with("x-") {
                    continue;
                }
                parse_path_item(
                    path_key,
                    raw_path_item,
                    &resolver,
                    root_security,
                    &security_schemes,
                    &mut operations,
                    &mut tag_set,
                    &mut warnings,
                );
            }
        }
    } else {
        push_unique_warning(
            &mut warnings,
            "spec_no_paths",
            "paths",
            "OpenAPI specification has no 'paths' section".to_string(),
        );
    }

    let op_summaries: Vec<OpenApiOperationSummary> =
        operations.iter().map(|op| op.summary.clone()).collect();
    let auth_candidates = detect_auth_candidates(&operations);

    let catalog = OpenApiCatalog {
        spec_version,
        title,
        version,
        description,
        servers,
        tags: tag_set.into_iter().collect(),
        security_schemes: security_scheme_list,
        auth_candidates,
        operations: op_summaries,
        warnings,
    };

    Ok(ParsedOpenApiSpec {
        catalog,
        security_schemes,
        operations,
    })
}

/// Parses raw JSON or YAML text into [`serde_json::Value`] with bounded payload size.
pub fn parse_raw_document(raw: &str, format_hint: Option<&str>) -> Result<Value, OpenApiError> {
    if raw.len() > MAX_OPENAPI_SPEC_BYTES {
        return Err(OpenApiError::SpecTooLarge {
            size_bytes: raw.len() as u64,
            max_bytes: MAX_OPENAPI_SPEC_BYTES,
        });
    }

    let trimmed = raw.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err(OpenApiError::ParseError(
            "OpenAPI specification is empty".to_string(),
        ));
    }

    let hint_lower = format_hint.map(|s| s.trim().to_ascii_lowercase());
    if matches!(hint_lower.as_deref(), Some("json")) {
        return serde_json::from_str::<Value>(trimmed)
            .map_err(|err| OpenApiError::ParseError(format!("invalid JSON: {err}")));
    }

    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
            return Ok(val);
        }
    }

    serde_norway::from_str::<Value>(trimmed)
        .map_err(|err| OpenApiError::ParseError(format!("invalid YAML/JSON: {err}")))
}

fn validate_openapi_version(root_obj: &Map<String, Value>) -> Result<String, OpenApiError> {
    if let Some(swagger_ver) = root_obj.get("swagger").and_then(Value::as_str) {
        return Err(OpenApiError::UnsupportedVersion(format!(
            "Swagger {swagger_ver} specifications are not supported directly; convert to OpenAPI 3.0 or 3.1 (e.g., via editor.swagger.io or swagger2openapi)"
        )));
    }

    let Some(openapi_val) = root_obj.get("openapi") else {
        return Err(OpenApiError::UnsupportedVersion(
            "missing 'openapi' version field; expected OpenAPI 3.0.x or 3.1.x".to_string(),
        ));
    };

    let Some(version_str) = openapi_val.as_str().map(str::trim) else {
        return Err(OpenApiError::UnsupportedVersion(
            "'openapi' version field must be a string (e.g. \"3.0.3\" or \"3.1.0\")".to_string(),
        ));
    };

    if version_str.starts_with("3.0.")
        || version_str.starts_with("3.1.")
        || version_str == "3.0"
        || version_str == "3.1"
    {
        Ok(version_str.to_string())
    } else {
        Err(OpenApiError::UnsupportedVersion(format!(
            "OpenAPI version '{version_str}' is unsupported; supported versions are 3.0.x and 3.1.x"
        )))
    }
}

fn extract_info(root_obj: &Map<String, Value>) -> (String, String, Option<String>) {
    let info = root_obj.get("info").and_then(Value::as_object);
    let title = info
        .and_then(|i| i.get("title"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("OpenAPI Specification")
        .to_string();
    let version = info
        .and_then(|i| i.get("version"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let description = info
        .and_then(|i| i.get("description"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    (title, version, description)
}

fn collect_top_level_tags(root_obj: &Map<String, Value>) -> BTreeSet<String> {
    let mut tags = BTreeSet::new();
    if let Some(arr) = root_obj.get("tags").and_then(Value::as_array) {
        for item in arr {
            if let Some(name) = item
                .as_object()
                .and_then(|m| m.get("name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                tags.insert(name.to_string());
            }
        }
    }
    tags
}

fn parse_servers(
    servers_val: Option<&Value>,
    warnings: &mut Vec<OpenApiWarning>,
    location: &str,
) -> Vec<OpenApiServerInfo> {
    let Some(arr) = servers_val.and_then(Value::as_array) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for (idx, entry) in arr.iter().enumerate() {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let Some(raw_url) = obj
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let description = obj
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let mut variables = Vec::new();
        let mut resolved = raw_url.to_string();
        if let Some(vars_map) = obj.get("variables").and_then(Value::as_object) {
            for (var_name, var_val) in vars_map {
                let Some(var_obj) = var_val.as_object() else {
                    continue;
                };
                let enum_values: Vec<String> = var_obj
                    .get("enum")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                let default_value = var_obj
                    .get("default")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| enum_values.first().cloned())
                    .unwrap_or_else(|| {
                        push_unique_warning(
                            warnings,
                            "server_var_missing_default",
                            &format!("{location}[{idx}].variables.{var_name}"),
                            format!("Server variable '{{{var_name}}}' has no default; using 'default'"),
                        );
                        "default".to_string()
                    });
                let var_desc = var_obj
                    .get("description")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);

                resolved = resolved.replace(&format!("{{{var_name}}}"), &default_value);
                variables.push(OpenApiServerVariable {
                    name: var_name.clone(),
                    default_value,
                    enum_values,
                    description: var_desc,
                });
            }
        }

        out.push(OpenApiServerInfo {
            raw_url: raw_url.to_string(),
            resolved_url: resolved,
            description,
            variables,
        });
    }
    out
}

fn parse_security_schemes(
    root_obj: &Map<String, Value>,
    resolver: &RefResolver<'_>,
    warnings: &mut Vec<OpenApiWarning>,
) -> Vec<OpenApiSecuritySchemeSummary> {
    let Some(schemes_obj) = root_obj
        .get("components")
        .and_then(Value::as_object)
        .and_then(|c| c.get("securitySchemes"))
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for (key, raw_scheme) in schemes_obj {
        let loc = format!("components.securitySchemes.{key}");
        let resolved = resolver.resolve_top_level(raw_scheme, warnings, &loc);
        let Some(obj) = resolved.as_object() else {
            continue;
        };

        let scheme_type = obj
            .get("type")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        let description = obj
            .get("description")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let summary = match scheme_type {
            "http" => {
                let http_scheme = obj
                    .get("scheme")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .unwrap_or_default();
                let kind = match http_scheme.as_str() {
                    "bearer" => OpenApiSecurityKind::Bearer,
                    "basic" => OpenApiSecurityKind::Basic,
                    other => {
                        push_unique_warning(
                            warnings,
                            "unsupported_security_scheme",
                            &loc,
                            format!(
                                "HTTP security scheme '{other}' on '{key}' is not automatically mapped"
                            ),
                        );
                        OpenApiSecurityKind::Unsupported
                    }
                };
                OpenApiSecuritySchemeSummary {
                    key: key.clone(),
                    kind,
                    location: Some(OpenApiParamLocation::Header),
                    parameter_name: Some("Authorization".to_string()),
                    oauth_token_url: None,
                    description,
                }
            }
            "apiKey" => {
                let loc_str = obj
                    .get("in")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_ascii_lowercase())
                    .unwrap_or_default();
                let location = match loc_str.as_str() {
                    "header" => Some(OpenApiParamLocation::Header),
                    "query" => Some(OpenApiParamLocation::Query),
                    "cookie" => Some(OpenApiParamLocation::Cookie),
                    _ => None,
                };
                let parameter_name = obj
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let kind = if location.is_some() && parameter_name.is_some() {
                    OpenApiSecurityKind::ApiKey
                } else {
                    push_unique_warning(
                        warnings,
                        "unsupported_security_scheme",
                        &loc,
                        format!("apiKey security scheme '{key}' is missing valid 'in' or 'name'"),
                    );
                    OpenApiSecurityKind::Unsupported
                };
                OpenApiSecuritySchemeSummary {
                    key: key.clone(),
                    kind,
                    location,
                    parameter_name,
                    oauth_token_url: None,
                    description,
                }
            }
            "oauth2" => {
                let oauth_token_url = extract_oauth_token_url(obj);
                OpenApiSecuritySchemeSummary {
                    key: key.clone(),
                    kind: OpenApiSecurityKind::OAuth2,
                    location: Some(OpenApiParamLocation::Header),
                    parameter_name: Some("Authorization".to_string()),
                    oauth_token_url,
                    description,
                }
            }
            "openIdConnect" => OpenApiSecuritySchemeSummary {
                key: key.clone(),
                kind: OpenApiSecurityKind::OpenIdConnect,
                location: Some(OpenApiParamLocation::Header),
                parameter_name: Some("Authorization".to_string()),
                oauth_token_url: None,
                description,
            },
            other => {
                push_unique_warning(
                    warnings,
                    "unsupported_security_scheme",
                    &loc,
                    format!("Security scheme '{key}' of type '{other}' is unsupported"),
                );
                OpenApiSecuritySchemeSummary {
                    key: key.clone(),
                    kind: OpenApiSecurityKind::Unsupported,
                    location: None,
                    parameter_name: None,
                    oauth_token_url: None,
                    description,
                }
            }
        };

        out.push(summary);
    }
    out
}

fn extract_oauth_token_url(scheme_obj: &Map<String, Value>) -> Option<String> {
    let flows = scheme_obj.get("flows")?.as_object()?;
    for flow_name in [
        "clientCredentials",
        "password",
        "authorizationCode",
        "implicit",
    ] {
        if let Some(url) = flows
            .get(flow_name)
            .and_then(Value::as_object)
            .and_then(|f| f.get("tokenUrl"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(url.to_string());
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn parse_path_item(
    path_key: &str,
    raw_path_item: &Value,
    resolver: &RefResolver<'_>,
    root_security: Option<&Vec<Value>>,
    security_schemes: &HashMap<String, OpenApiSecuritySchemeSummary>,
    operations: &mut Vec<ParsedOperation>,
    tag_set: &mut BTreeSet<String>,
    warnings: &mut Vec<OpenApiWarning>,
) {
    let resolved_item = resolver.resolve_top_level(raw_path_item, warnings, path_key);
    let Some(item_obj) = resolved_item.as_object() else {
        push_unique_warning(
            warnings,
            "invalid_path_item",
            path_key,
            format!("Path item for '{path_key}' is not an object; skipping"),
        );
        return;
    };

    let path_servers = parse_servers(item_obj.get("servers"), warnings, &format!("{path_key}.servers"));
    let path_server_override = path_servers.first().map(|s| s.resolved_url.clone());

    let path_params = parse_parameters_list(
        item_obj.get("parameters"),
        resolver,
        warnings,
        path_key,
    );

    // Check unsupported non-standard HTTP method keys on this Path Item.
    for key in item_obj.keys() {
        let lower = key.to_ascii_lowercase();
        if SUPPORTED_METHODS.iter().any(|(m, _)| *m == lower) {
            continue;
        }
        if matches!(
            key.as_str(),
            "$ref" | "summary" | "description" | "servers" | "parameters"
        ) || key.starts_with("x-")
        {
            continue;
        }
        push_unique_warning(
            warnings,
            "unsupported_method",
            &format!("{} {path_key}", key.to_ascii_uppercase()),
            format!(
                "HTTP method '{}' on '{path_key}' is not supported by Rusty Loader (supported: GET, POST, PUT, PATCH, DELETE, HEAD)",
                key.to_ascii_uppercase()
            ),
        );
    }

    for (method_key, http_method) in SUPPORTED_METHODS {
        let Some(op_val) = find_case_insensitive_key(item_obj, method_key) else {
            continue;
        };
        let op_location = format!("{http_method} {path_key}");
        let resolved_op = resolver.resolve_top_level(op_val, warnings, &op_location);
        let Some(op_obj) = resolved_op.as_object() else {
            continue;
        };

        let parsed = parse_operation(
            path_key,
            http_method,
            op_obj,
            &path_params,
            path_server_override.as_deref(),
            resolver,
            root_security,
            security_schemes,
            tag_set,
            warnings,
        );
        operations.push(parsed);
    }
}

fn find_case_insensitive_key<'a>(
    obj: &'a Map<String, Value>,
    target_lower: &str,
) -> Option<&'a Value> {
    if let Some(v) = obj.get(target_lower) {
        return Some(v);
    }
    obj.iter()
        .find(|(k, _)| k.to_ascii_lowercase() == target_lower)
        .map(|(_, v)| v)
}

#[allow(clippy::too_many_arguments)]
fn parse_operation(
    path: &str,
    method: HttpMethod,
    op_obj: &Map<String, Value>,
    path_params: &[ParsedParameter],
    path_server_override: Option<&str>,
    resolver: &RefResolver<'_>,
    root_security: Option<&Vec<Value>>,
    security_schemes: &HashMap<String, OpenApiSecuritySchemeSummary>,
    tag_set: &mut BTreeSet<String>,
    warnings: &mut Vec<OpenApiWarning>,
) -> ParsedOperation {
    let op_key = format!("{method} {path}");
    let mut op_warnings = Vec::new();

    let operation_id = op_obj
        .get("operationId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let summary = op_obj
        .get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let name = summary
        .clone()
        .or_else(|| operation_id.clone())
        .unwrap_or_else(|| op_key.clone());

    let suggested_step_id = operation_id
        .as_deref()
        .map(slugify_identifier)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| slugify_identifier(&format!("{method}_{path}")));

    let tags: Vec<String> = op_obj
        .get("tags")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|t| {
                    tag_set.insert(t.to_string());
                    t.to_string()
                })
                .collect()
        })
        .unwrap_or_default();

    let deprecated = op_obj
        .get("deprecated")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let op_servers = parse_servers(op_obj.get("servers"), warnings, &format!("{op_key}.servers"));
    let server_override = op_servers
        .first()
        .map(|s| s.resolved_url.clone())
        .or_else(|| path_server_override.map(str::to_string));

    let op_params = parse_parameters_list(op_obj.get("parameters"), resolver, warnings, &op_key);
    let parameters = merge_parameters(path_params, &op_params);

    let (body_media_type, body_content, has_request_body) = parse_request_body(
        op_obj.get("requestBody"),
        resolver,
        warnings,
        &mut op_warnings,
        &op_key,
    );

    let (auth_schemes, auth_disabled) = resolve_operation_security(
        op_obj.get("security"),
        root_security,
        security_schemes,
        warnings,
        &mut op_warnings,
        &op_key,
    );

    let expected_status = parse_expected_status(op_obj.get("responses"));

    let param_previews = parameters
        .iter()
        .map(|p| OpenApiParamPreview {
            name: p.name.clone(),
            location: p.location,
            required: p.required,
            example_value: p.example_value.clone(),
        })
        .collect();

    let summary_dto = OpenApiOperationSummary {
        key: op_key,
        operation_id,
        suggested_step_id,
        name,
        summary,
        method,
        path: path.to_string(),
        tags,
        deprecated,
        server_override,
        parameters: param_previews,
        request_body_media_type: body_media_type.clone(),
        request_body_preview: body_content.clone(),
        has_request_body,
        auth_schemes,
        auth_disabled,
        expected_status,
        warnings: op_warnings,
    };

    ParsedOperation {
        summary: summary_dto,
        parameters,
        body_media_type,
        body_content,
    }
}

fn parse_parameters_list(
    params_val: Option<&Value>,
    resolver: &RefResolver<'_>,
    warnings: &mut Vec<OpenApiWarning>,
    location: &str,
) -> Vec<ParsedParameter> {
    let Some(arr) = params_val.and_then(Value::as_array) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for (idx, raw_param) in arr.iter().enumerate() {
        let param_loc = format!("{location}.parameters[{idx}]");
        let resolved = resolver.resolve_top_level(raw_param, warnings, &param_loc);
        let Some(obj) = resolved.as_object() else {
            continue;
        };
        let Some(name) = obj
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let in_str = obj
            .get("in")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();
        let param_location = match in_str.as_str() {
            "path" => OpenApiParamLocation::Path,
            "query" => OpenApiParamLocation::Query,
            "header" => OpenApiParamLocation::Header,
            "cookie" => OpenApiParamLocation::Cookie,
            other => {
                push_unique_warning(
                    warnings,
                    "unsupported_param_location",
                    &param_loc,
                    format!("Parameter '{name}' has unsupported 'in: {other}'; skipping"),
                );
                continue;
            }
        };

        let required = obj
            .get("required")
            .and_then(Value::as_bool)
            .unwrap_or(param_location == OpenApiParamLocation::Path);

        let example_value =
            extract_param_example_string(resolver, &resolved, name, warnings, &param_loc);

        out.push(ParsedParameter {
            name: name.to_string(),
            location: param_location,
            required,
            example_value,
        });
    }
    out
}

fn merge_parameters(
    path_params: &[ParsedParameter],
    op_params: &[ParsedParameter],
) -> Vec<ParsedParameter> {
    let mut merged: Vec<ParsedParameter> = Vec::with_capacity(path_params.len() + op_params.len());
    for p in path_params {
        if !op_params.iter().any(|op_p| same_param_identity(p, op_p)) {
            merged.push(p.clone());
        }
    }
    for op_p in op_params {
        if let Some(existing) = merged.iter_mut().find(|m| same_param_identity(m, op_p)) {
            *existing = op_p.clone();
        } else {
            merged.push(op_p.clone());
        }
    }
    merged
}

fn same_param_identity(a: &ParsedParameter, b: &ParsedParameter) -> bool {
    if a.location != b.location {
        return false;
    }
    if a.location == OpenApiParamLocation::Header {
        a.name.eq_ignore_ascii_case(&b.name)
    } else {
        a.name == b.name
    }
}

fn parse_request_body(
    raw_body: Option<&Value>,
    resolver: &RefResolver<'_>,
    warnings: &mut Vec<OpenApiWarning>,
    op_warnings: &mut Vec<String>,
    op_key: &str,
) -> (Option<String>, Option<String>, bool) {
    let Some(body_val) = raw_body else {
        return (None, None, false);
    };
    let loc = format!("{op_key}.requestBody");
    let resolved_body = resolver.resolve_top_level(body_val, warnings, &loc);
    let Some(body_obj) = resolved_body.as_object() else {
        return (None, None, false);
    };
    let Some(content_obj) = body_obj.get("content").and_then(Value::as_object) else {
        return (None, None, false);
    };
    if content_obj.is_empty() {
        return (None, None, false);
    }

    if let Some((media_type, media_val)) = select_best_media_type(content_obj) {
        let body_text = extract_example_or_synthesize_body(
            resolver,
            &media_type,
            media_val,
            warnings,
            &format!("{loc}.{media_type}"),
        );
        (Some(media_type), body_text, true)
    } else {
        let available: Vec<&str> = content_obj.keys().map(String::as_str).collect();
        let msg = format!(
            "Unsupported requestBody media type(s) ({}); leaving body empty",
            available.join(", ")
        );
        push_unique_warning(warnings, "unsupported_media_type", op_key, msg.clone());
        op_warnings.push(msg);
        (None, None, true)
    }
}

fn select_best_media_type(content_obj: &Map<String, Value>) -> Option<(String, &Value)> {
    let media_essence = |raw: &str| -> String {
        raw.split(';')
            .next()
            .unwrap_or(raw)
            .trim()
            .to_ascii_lowercase()
    };

    for (mt, val) in content_obj {
        if media_essence(mt) == "application/json" {
            return Some(("application/json".to_string(), val));
        }
    }
    for (mt, val) in content_obj {
        let ess = media_essence(mt);
        if ess.ends_with("+json") {
            return Some((ess, val));
        }
    }
    for (mt, val) in content_obj {
        let ess = media_essence(mt);
        if ess == "application/x-www-form-urlencoded" {
            return Some((ess, val));
        }
    }
    for (mt, val) in content_obj {
        let ess = media_essence(mt);
        if ess == "text/plain" || ess.starts_with("text/") {
            return Some((ess, val));
        }
    }
    None
}

fn resolve_operation_security(
    op_security_val: Option<&Value>,
    root_security: Option<&Vec<Value>>,
    security_schemes: &HashMap<String, OpenApiSecuritySchemeSummary>,
    warnings: &mut Vec<OpenApiWarning>,
    op_warnings: &mut Vec<String>,
    op_key: &str,
) -> (Vec<String>, bool) {
    let requirements: Option<&Vec<Value>> = match op_security_val {
        Some(val) => match val.as_array() {
            Some(arr) if arr.is_empty() => return (Vec::new(), true),
            Some(arr) => Some(arr),
            None => root_security,
        },
        None => root_security,
    };

    let Some(reqs) = requirements else {
        return (Vec::new(), false);
    };
    if reqs.is_empty() {
        return (Vec::new(), false);
    }

    // Prefer the first non-empty requirement whose schemes are all supported.
    let mut first_valid_non_empty: Option<Vec<String>> = None;
    let mut has_optional_empty_object = false;

    for req_val in reqs {
        let Some(req_obj) = req_val.as_object() else {
            continue;
        };
        if req_obj.is_empty() {
            has_optional_empty_object = true;
            continue;
        }

        let mut valid_keys = Vec::new();
        let mut all_supported = true;
        for scheme_key in req_obj.keys() {
            match security_schemes.get(scheme_key) {
                Some(scheme) if scheme.kind != OpenApiSecurityKind::Unsupported => {
                    valid_keys.push(scheme_key.clone());
                }
                Some(_) => {
                    all_supported = false;
                }
                None => {
                    let msg = format!(
                        "Operation references undefined security scheme '{scheme_key}'"
                    );
                    push_unique_warning(warnings, "unknown_security_scheme", op_key, msg.clone());
                    op_warnings.push(msg);
                    all_supported = false;
                }
            }
        }

        if all_supported && !valid_keys.is_empty() {
            first_valid_non_empty = Some(valid_keys);
            break;
        }
    }

    if let Some(keys) = first_valid_non_empty {
        return (keys, false);
    }

    // Fall back to any supported scheme from the first requirement if partial support exists.
    if let Some(first_req) = reqs.iter().filter_map(Value::as_object).find(|m| !m.is_empty()) {
        let partial: Vec<String> = first_req
            .keys()
            .filter(|k| {
                security_schemes
                    .get(*k)
                    .is_some_and(|s| s.kind != OpenApiSecurityKind::Unsupported)
            })
            .cloned()
            .collect();
        if !partial.is_empty() {
            return (partial, false);
        }
    }

    (Vec::new(), has_optional_empty_object)
}

fn parse_expected_status(responses_val: Option<&Value>) -> StatusExpectation {
    let Some(resp_obj) = responses_val.and_then(Value::as_object) else {
        return StatusExpectation::Any2xx;
    };

    let mut has_2xx_wildcard = false;
    let mut codes = HashSet::new();

    for key in resp_obj.keys() {
        let trimmed = key.trim();
        if trimmed.eq_ignore_ascii_case("2xx") {
            has_2xx_wildcard = true;
            continue;
        }
        if let Ok(code) = trimmed.parse::<u16>() {
            if (200..300).contains(&code) {
                codes.insert(code);
            }
        }
    }

    if has_2xx_wildcard || codes.is_empty() {
        StatusExpectation::Any2xx
    } else {
        let mut sorted: Vec<u16> = codes.into_iter().collect();
        sorted.sort_unstable();
        StatusExpectation::Exact { codes: sorted }
    }
}

fn detect_auth_candidates(operations: &[ParsedOperation]) -> Vec<OpenApiAuthCandidate> {
    operations
        .iter()
        .filter(|op| is_auth_candidate(&op.summary))
        .map(|op| OpenApiAuthCandidate {
            operation_key: op.summary.key.clone(),
            operation_id: op.summary.operation_id.clone(),
            method: op.summary.method,
            path: op.summary.path.clone(),
            name: op.summary.name.clone(),
        })
        .collect()
}

fn is_auth_candidate(op: &OpenApiOperationSummary) -> bool {
    if op.method != HttpMethod::Post {
        return false;
    }

    let segments: Vec<String> = op
        .path
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty() && !(s.starts_with('{') && s.ends_with('}')))
        .map(|s| s.to_ascii_lowercase())
        .collect();

    let path_match = segments.iter().any(|seg| {
        matches!(
            seg.as_str(),
            "login" | "signin" | "sign-in" | "token" | "authenticate"
        )
    }) || segments.last().is_some_and(|seg| seg == "auth");

    let op_id_match = op.operation_id.as_deref().is_some_and(|id| {
        let lower = id.to_ascii_lowercase();
        lower.contains("login")
            || lower.contains("signin")
            || lower.contains("gettoken")
            || lower.contains("createtoken")
            || lower.contains("issuetoken")
            || lower.contains("authenticate")
    });

    path_match || op_id_match
}

pub(crate) fn slugify_identifier(raw: &str) -> String {
    let mut slug = String::new();
    let mut prev_sep = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            if ch.is_ascii_uppercase() && !slug.is_empty() && !prev_sep {
                let prev_is_lower = slug.chars().last().is_some_and(|c| c.is_ascii_lowercase());
                if prev_is_lower {
                    slug.push('_');
                }
            }
            slug.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if !prev_sep && !slug.is_empty() {
            slug.push('_');
            prev_sep = true;
        }
    }
    slug.trim_matches('_').to_string()
}
