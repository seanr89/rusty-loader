//! Maps normalized OpenAPI operations into Single-Request or Sequence [`BenchmarkConfigInput`].

use std::collections::{HashMap, HashSet};

use crate::auth::{AuthBodyMode, AuthConfigInput, AuthFormField, AuthSource, TokenInjection};
use crate::cli::HttpMethod;
use crate::config::{BenchmarkConfigInput, BodyMode, HeaderEntry};
use crate::openapi::model::{
    OpenApiAuthCandidate, OpenApiAuthStrategy, OpenApiError, OpenApiGenerateOptions,
    OpenApiGenerationResult, OpenApiParamLocation, OpenApiSecurityKind,
    OpenApiSecuritySchemeSummary, OpenApiTargetMode, OpenApiWarning,
};
use crate::openapi::parser::{slugify_identifier, ParsedOpenApiSpec, ParsedOperation, ParsedParameter};
use crate::openapi::resolver::push_unique_warning;
use crate::scenario::template::is_builtin_var;
use crate::scenario::{
    is_sensitive_var_name, ApiStepInput, RequestMode, ScenarioConfigInput, ScenarioVariableInput,
    StepAssertionsInput, StepFailurePolicy, StepLifecyclePhase,
};

/// Maps selected operations from [`ParsedOpenApiSpec`] into a [`BenchmarkConfigInput`].
pub fn generate_config_from_parsed(
    spec: ParsedOpenApiSpec,
    options: &OpenApiGenerateOptions,
) -> Result<OpenApiGenerationResult, OpenApiError> {
    let mut warnings = spec.catalog.warnings.clone();
    let selected = select_operations(&spec.operations, options)?;

    let effective_mode = match options.target_mode {
        OpenApiTargetMode::Single => {
            if selected.len() != 1 {
                return Err(OpenApiError::SelectionError(format!(
                    "Single-Request mode supports exactly 1 operation (got {}); select 1 operation or use Sequence mode",
                    selected.len()
                )));
            }
            RequestMode::Single
        }
        OpenApiTargetMode::Sequence => RequestMode::Sequence,
        OpenApiTargetMode::Auto => {
            if selected.len() == 1 {
                RequestMode::Single
            } else {
                RequestMode::Sequence
            }
        }
    };

    let default_server = spec
        .catalog
        .servers
        .first()
        .map(|s| s.resolved_url.as_str());
    let base_url = resolve_base_url(options.server_url.as_deref(), default_server, &mut warnings);

    let resolved_auth = resolve_auth_config(
        &selected,
        &spec.operations,
        &spec.security_schemes,
        &spec.catalog.auth_candidates,
        options,
        &mut warnings,
    );

    let config = match effective_mode {
        RequestMode::Single => build_single_config(
            selected[0],
            &base_url,
            &spec.security_schemes,
            resolved_auth,
            options,
            &mut warnings,
        ),
        RequestMode::Sequence => build_sequence_config(
            &spec.catalog.title,
            &spec.catalog.version,
            &selected,
            &base_url,
            &spec.security_schemes,
            resolved_auth,
            options,
            &mut warnings,
        ),
    };

    Ok(OpenApiGenerationResult {
        config,
        catalog: spec.catalog,
        warnings,
    })
}

fn select_operations<'a>(
    operations: &'a [ParsedOperation],
    options: &OpenApiGenerateOptions,
) -> Result<Vec<&'a ParsedOperation>, OpenApiError> {
    let tag_filtered: Vec<&ParsedOperation> = if options.filter_tags.is_empty() {
        operations.iter().collect()
    } else {
        operations
            .iter()
            .filter(|op| {
                options.filter_tags.iter().any(|wanted| {
                    op.summary
                        .tags
                        .iter()
                        .any(|t| t.eq_ignore_ascii_case(wanted.trim()))
                })
            })
            .collect()
    };

    let selected: Vec<&ParsedOperation> = if options.selected_operations.is_empty() {
        tag_filtered
    } else {
        let mut ordered = Vec::with_capacity(options.selected_operations.len());
        for selector in &options.selected_operations {
            let trimmed = selector.trim();
            if trimmed.is_empty() {
                continue;
            }
            let matched = tag_filtered
                .iter()
                .copied()
                .find(|op| operation_matches_selector(op, trimmed))
                .ok_or_else(|| {
                    OpenApiError::SelectionError(format!(
                        "operation selector '{trimmed}' did not match any discovered OpenAPI operation"
                    ))
                })?;
            ordered.push(matched);
        }
        ordered
    };

    if selected.is_empty() {
        return Err(OpenApiError::SelectionError(
            "no supported OpenAPI operations matched the selection criteria".to_string(),
        ));
    }

    Ok(selected)
}

fn operation_matches_selector(op: &ParsedOperation, selector: &str) -> bool {
    if op.summary.key.eq_ignore_ascii_case(selector) {
        return true;
    }
    if let Some(ref op_id) = op.summary.operation_id {
        if op_id == selector || op_id.eq_ignore_ascii_case(selector) {
            return true;
        }
    }
    if let Some((method_part, path_part)) = selector.split_once(':') {
        if let Ok(parsed_method) = method_part.trim().parse::<HttpMethod>() {
            return parsed_method == op.summary.method && path_part.trim() == op.summary.path;
        }
    }
    if let Some((method_part, path_part)) = selector.split_once(char::is_whitespace) {
        if let Ok(parsed_method) = method_part.trim().parse::<HttpMethod>() {
            return parsed_method == op.summary.method && path_part.trim() == op.summary.path;
        }
    }
    false
}

fn resolve_base_url(
    override_url: Option<&str>,
    catalog_default: Option<&str>,
    warnings: &mut Vec<OpenApiWarning>,
) -> String {
    let raw = override_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| catalog_default.map(str::trim).filter(|s| !s.is_empty()));

    let Some(raw_url) = raw else {
        push_unique_warning(
            warnings,
            "missing_server_url",
            "servers",
            "No OpenAPI server URL was defined; defaulting to http://localhost:8080".to_string(),
        );
        return "http://localhost:8080".to_string();
    };

    normalize_server_url(raw_url, warnings, "servers")
}

fn normalize_server_url(
    raw_url: &str,
    warnings: &mut Vec<OpenApiWarning>,
    location: &str,
) -> String {
    let trimmed = raw_url.trim().trim_end_matches('/');
    if trimmed.starts_with('/') {
        push_unique_warning(
            warnings,
            "relative_server_url",
            location,
            format!(
                "Relative server URL '{raw_url}' was resolved against http://localhost:8080"
            ),
        );
        return format!("http://localhost:8080{trimmed}");
    }
    if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    }
}

struct ResolvedOpenApiAuth {
    auth: Option<AuthConfigInput>,
    handled_scheme_keys: HashSet<String>,
    suppress_all_auth_placeholders: bool,
}

fn map_scheme_to_injection(
    scheme: &OpenApiSecuritySchemeSummary,
) -> Option<(TokenInjection, String, String)> {
    match scheme.kind {
        OpenApiSecurityKind::Bearer
        | OpenApiSecurityKind::OAuth2
        | OpenApiSecurityKind::OpenIdConnect => Some((
            TokenInjection::BearerHeader,
            "REPLACE_WITH_BEARER_TOKEN".to_string(),
            "access_token".to_string(),
        )),
        OpenApiSecurityKind::Basic => Some((
            TokenInjection::CustomHeader {
                header_name: "Authorization".to_string(),
                prefix: "Basic ".to_string(),
            },
            "dXNlcjpwYXNz".to_string(),
            "basic_auth".to_string(),
        )),
        OpenApiSecurityKind::ApiKey => {
            let param_name = scheme
                .parameter_name
                .as_deref()
                .unwrap_or("X-API-Key")
                .to_string();
            match scheme.location {
                Some(OpenApiParamLocation::Header) => Some((
                    TokenInjection::CustomHeader {
                        header_name: param_name,
                        prefix: String::new(),
                    },
                    "REPLACE_WITH_API_KEY".to_string(),
                    "api_key".to_string(),
                )),
                Some(OpenApiParamLocation::Query) => Some((
                    TokenInjection::QueryParam { param_name },
                    "REPLACE_WITH_API_KEY".to_string(),
                    "api_key".to_string(),
                )),
                _ => None,
            }
        }
        OpenApiSecurityKind::Unsupported => None,
    }
}

fn build_auth_from_operation(
    op: &ParsedOperation,
    injection: TokenInjection,
    variable_name: String,
    options: &OpenApiGenerateOptions,
) -> AuthConfigInput {
    let mut headers = Vec::new();
    if options.generate_example_bodies {
        if let Some(ref mt) = op.body_media_type {
            headers.push(HeaderEntry {
                name: "Content-Type".to_string(),
                value: mt.clone(),
                enabled: true,
            });
        }
    }
    for p in op
        .parameters
        .iter()
        .filter(|p| p.location == OpenApiParamLocation::Header)
    {
        if p.name.eq_ignore_ascii_case("content-type")
            && headers
                .iter()
                .any(|h| h.name.eq_ignore_ascii_case("content-type"))
        {
            continue;
        }
        if p.required || options.include_optional_params {
            headers.push(HeaderEntry {
                name: p.name.clone(),
                value: p.example_value.clone(),
                enabled: true,
            });
        }
    }

    let (body_mode, body) = match op.body_content {
        Some(ref content) if !content.is_empty() && options.generate_example_bodies => {
            (AuthBodyMode::RawJson, Some(content.clone()))
        }
        _ => (AuthBodyMode::None, None),
    };

    AuthConfigInput {
        enabled: true,
        source: AuthSource::HttpEndpoint,
        method: op.summary.method,
        url: op.summary.path.clone(),
        headers,
        body_mode,
        body,
        variable_name,
        injection,
        ..Default::default()
    }
}

fn build_dynamic_auth(
    primary_scheme: Option<&OpenApiSecuritySchemeSummary>,
    all_operations: &[ParsedOperation],
    auth_candidates: &[OpenApiAuthCandidate],
    explicit_token_url: Option<&str>,
    options: &OpenApiGenerateOptions,
    warnings: &mut Vec<OpenApiWarning>,
) -> AuthConfigInput {
    let (injection, _placeholder, variable_name) = primary_scheme
        .and_then(map_scheme_to_injection)
        .unwrap_or((
            TokenInjection::BearerHeader,
            "REPLACE_WITH_BEARER_TOKEN".to_string(),
            "access_token".to_string(),
        ));

    if let Some(auth_op_selector) = options
        .auth_operation
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(op) = all_operations
            .iter()
            .find(|op| operation_matches_selector(op, auth_op_selector))
        {
            return build_auth_from_operation(op, injection, variable_name, options);
        }
        push_unique_warning(
            warnings,
            "auth_operation_not_found",
            "auth",
            format!("Requested auth_operation '{auth_op_selector}' did not match any OpenAPI operation"),
        );
    }

    let resolved_url = explicit_token_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| primary_scheme.and_then(|s| s.oauth_token_url.clone()))
        .or_else(|| auth_candidates.first().map(|c| c.path.clone()))
        .unwrap_or_default();

    if resolved_url.is_empty() {
        push_unique_warning(
            warnings,
            "missing_auth_token_url",
            "auth",
            "Dynamic auth strategy selected, but no token URL was found in securitySchemes or candidate login endpoints; set auth.url before running".to_string(),
        );
    }

    let is_oauth = primary_scheme.is_some_and(|s| s.kind == OpenApiSecurityKind::OAuth2);
    let (body_mode, form_fields) = if is_oauth {
        (
            AuthBodyMode::FormUrlEncoded,
            vec![
                AuthFormField {
                    key: "grant_type".to_string(),
                    value: "client_credentials".to_string(),
                    sensitive: false,
                    enabled: true,
                },
                AuthFormField {
                    key: "client_id".to_string(),
                    value: "REPLACE_WITH_CLIENT_ID".to_string(),
                    sensitive: false,
                    enabled: true,
                },
                AuthFormField {
                    key: "client_secret".to_string(),
                    value: "REPLACE_WITH_CLIENT_SECRET".to_string(),
                    sensitive: true,
                    enabled: true,
                },
            ],
        )
    } else {
        (AuthBodyMode::None, Vec::new())
    };

    AuthConfigInput {
        enabled: true,
        source: AuthSource::HttpEndpoint,
        method: HttpMethod::Post,
        url: resolved_url,
        body_mode,
        form_fields,
        variable_name,
        injection,
        ..Default::default()
    }
}

fn resolve_auth_config(
    selected: &[&ParsedOperation],
    all_operations: &[ParsedOperation],
    security_schemes: &HashMap<String, OpenApiSecuritySchemeSummary>,
    auth_candidates: &[OpenApiAuthCandidate],
    options: &OpenApiGenerateOptions,
    warnings: &mut Vec<OpenApiWarning>,
) -> ResolvedOpenApiAuth {
    let active_scheme_keys: Vec<String> = {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for op in selected {
            if op.summary.auth_disabled {
                continue;
            }
            for k in &op.summary.auth_schemes {
                if seen.insert(k.clone()) {
                    out.push(k.clone());
                }
            }
        }
        out
    };

    // Pick primary mappable scheme, preferring one with oauth_token_url.
    let primary_scheme = active_scheme_keys
        .iter()
        .filter_map(|k| security_schemes.get(k))
        .find(|s| s.oauth_token_url.is_some() && map_scheme_to_injection(s).is_some())
        .or_else(|| {
            active_scheme_keys
                .iter()
                .filter_map(|k| security_schemes.get(k))
                .find(|s| map_scheme_to_injection(s).is_some())
        });

    let mut handled_scheme_keys = HashSet::new();
    if let Some(scheme) = primary_scheme {
        handled_scheme_keys.insert(scheme.key.clone());
    }

    match &options.auth_strategy {
        OpenApiAuthStrategy::None => ResolvedOpenApiAuth {
            auth: None,
            handled_scheme_keys: HashSet::new(),
            suppress_all_auth_placeholders: true,
        },
        OpenApiAuthStrategy::DynamicEndpoint { token_url } => ResolvedOpenApiAuth {
            auth: Some(build_dynamic_auth(
                primary_scheme,
                all_operations,
                auth_candidates,
                token_url.as_deref(),
                options,
                warnings,
            )),
            handled_scheme_keys,
            suppress_all_auth_placeholders: false,
        },
        OpenApiAuthStrategy::StaticToken => {
            let (injection, placeholder, variable_name) = primary_scheme
                .and_then(map_scheme_to_injection)
                .unwrap_or((
                    TokenInjection::BearerHeader,
                    "REPLACE_WITH_BEARER_TOKEN".to_string(),
                    "access_token".to_string(),
                ));
            ResolvedOpenApiAuth {
                auth: Some(AuthConfigInput {
                    enabled: true,
                    source: AuthSource::StaticToken { value: placeholder },
                    variable_name,
                    injection,
                    ..Default::default()
                }),
                handled_scheme_keys,
                suppress_all_auth_placeholders: false,
            }
        }
        OpenApiAuthStrategy::Auto => {
            if options
                .auth_operation
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            {
                return ResolvedOpenApiAuth {
                    auth: Some(build_dynamic_auth(
                        primary_scheme,
                        all_operations,
                        auth_candidates,
                        None,
                        options,
                        warnings,
                    )),
                    handled_scheme_keys,
                    suppress_all_auth_placeholders: false,
                };
            }

            let Some(scheme) = primary_scheme else {
                return ResolvedOpenApiAuth {
                    auth: None,
                    handled_scheme_keys: HashSet::new(),
                    suppress_all_auth_placeholders: false,
                };
            };

            if scheme.oauth_token_url.is_some() {
                ResolvedOpenApiAuth {
                    auth: Some(build_dynamic_auth(
                        Some(scheme),
                        all_operations,
                        auth_candidates,
                        None,
                        options,
                        warnings,
                    )),
                    handled_scheme_keys,
                    suppress_all_auth_placeholders: false,
                }
            } else {
                if !auth_candidates.is_empty() {
                    let cand = &auth_candidates[0];
                    push_unique_warning(
                        warnings,
                        "auth_candidate_detected",
                        &cand.operation_key,
                        format!(
                            "Detected candidate login/token endpoint '{}'; promote it to the Auth Provider for dynamic token acquisition",
                            cand.operation_key
                        ),
                    );
                }
                let (injection, placeholder, variable_name) = map_scheme_to_injection(scheme)
                    .unwrap();
                ResolvedOpenApiAuth {
                    auth: Some(AuthConfigInput {
                        enabled: true,
                        source: AuthSource::StaticToken { value: placeholder },
                        variable_name,
                        injection,
                        ..Default::default()
                    }),
                    handled_scheme_keys,
                    suppress_all_auth_placeholders: false,
                }
            }
        }
    }
}

fn build_single_config(
    op: &ParsedOperation,
    base_url: &str,
    security_schemes: &HashMap<String, OpenApiSecuritySchemeSummary>,
    resolved_auth: ResolvedOpenApiAuth,
    options: &OpenApiGenerateOptions,
    warnings: &mut Vec<OpenApiWarning>,
) -> BenchmarkConfigInput {
    let effective_base = op
        .summary
        .server_override
        .as_deref()
        .filter(|_| options.server_url.as_deref().is_none_or(|s| s.trim().is_empty()))
        .map(|s| normalize_server_url(s, warnings, &op.summary.key))
        .unwrap_or_else(|| base_url.to_string());

    let path_params = collect_params_by_location(&op.parameters, OpenApiParamLocation::Path);
    let concrete_path = substitute_path_concrete(&op.summary.path, &path_params);

    let mut query_pairs: Vec<(String, String)> = Vec::new();
    for p in op
        .parameters
        .iter()
        .filter(|p| p.location == OpenApiParamLocation::Query)
    {
        if p.required || options.include_optional_params {
            query_pairs.push((
                percent_encode_component(&p.name),
                percent_encode_component(&p.example_value),
            ));
        }
    }

    let mut headers = Vec::new();
    let mut cookie_parts = Vec::new();

    if options.generate_example_bodies {
        if let Some(ref media_type) = op.body_media_type {
            headers.push(HeaderEntry {
                name: "Content-Type".to_string(),
                value: media_type.clone(),
                enabled: true,
            });
        }
    }

    for p in op
        .parameters
        .iter()
        .filter(|p| p.location == OpenApiParamLocation::Header)
    {
        if p.name.eq_ignore_ascii_case("content-type")
            && headers
                .iter()
                .any(|h| h.name.eq_ignore_ascii_case("content-type"))
        {
            continue;
        }
        headers.push(HeaderEntry {
            name: p.name.clone(),
            value: p.example_value.clone(),
            enabled: p.required || options.include_optional_params,
        });
    }

    for p in op
        .parameters
        .iter()
        .filter(|p| p.location == OpenApiParamLocation::Cookie)
    {
        if p.required || options.include_optional_params {
            cookie_parts.push(format!("{}={}", p.name, p.example_value));
        }
    }

    if !op.summary.auth_disabled && !resolved_auth.suppress_all_auth_placeholders {
        for scheme_key in &op.summary.auth_schemes {
            if resolved_auth.handled_scheme_keys.contains(scheme_key) {
                continue;
            }
            let Some(scheme) = security_schemes.get(scheme_key) else {
                continue;
            };
            match scheme.kind {
                OpenApiSecurityKind::Bearer
                | OpenApiSecurityKind::OAuth2
                | OpenApiSecurityKind::OpenIdConnect => {
                    push_header_if_absent(
                        &mut headers,
                        "Authorization",
                        "Bearer REPLACE_WITH_BEARER_TOKEN",
                    );
                }
                OpenApiSecurityKind::Basic => {
                    push_header_if_absent(
                        &mut headers,
                        "Authorization",
                        "Basic dXNlcjpwYXNz",
                    );
                }
                OpenApiSecurityKind::ApiKey => {
                    let param_name = scheme
                        .parameter_name
                        .as_deref()
                        .unwrap_or("X-API-Key");
                    match scheme.location {
                        Some(OpenApiParamLocation::Header) => {
                            push_header_if_absent(
                                &mut headers,
                                param_name,
                                "REPLACE_WITH_API_KEY",
                            );
                        }
                        Some(OpenApiParamLocation::Query) => {
                            query_pairs.push((
                                percent_encode_component(param_name),
                                percent_encode_component("REPLACE_WITH_API_KEY"),
                            ));
                        }
                        Some(OpenApiParamLocation::Cookie) => {
                            cookie_parts.push(format!("{param_name}=REPLACE_WITH_API_KEY"));
                        }
                        _ => {}
                    }
                }
                OpenApiSecurityKind::Unsupported => {}
            }
        }
    }

    if !cookie_parts.is_empty() {
        headers.push(HeaderEntry {
            name: "Cookie".to_string(),
            value: cookie_parts.join("; "),
            enabled: true,
        });
    }

    let full_url = join_base_and_path(&effective_base, &concrete_path, &query_pairs);

    let (body_mode, body) = if options.generate_example_bodies {
        match op.body_content {
            Some(ref content) if !content.is_empty() => (BodyMode::Raw, Some(content.clone())),
            _ => (BodyMode::None, None),
        }
    } else {
        (BodyMode::None, None)
    };

    BenchmarkConfigInput {
        mode: RequestMode::Single,
        url: full_url,
        method: op.summary.method,
        headers,
        body_mode,
        body,
        auth: resolved_auth.auth,
        ..Default::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn build_sequence_config(
    title: &str,
    version: &str,
    selected: &[&ParsedOperation],
    base_url: &str,
    security_schemes: &HashMap<String, OpenApiSecuritySchemeSummary>,
    resolved_auth: ResolvedOpenApiAuth,
    options: &OpenApiGenerateOptions,
    warnings: &mut Vec<OpenApiWarning>,
) -> BenchmarkConfigInput {
    let scenario_name = if version.trim().is_empty() {
        title.trim().to_string()
    } else {
        format!("{} {}", title.trim(), version.trim())
    };

    let mut var_registry = VarRegistry::new();
    let mut initial_variables: Vec<ScenarioVariableInput> = Vec::new();
    let mut seeded_var_names: HashSet<String> = HashSet::new();

    let shared_header_schemes = if resolved_auth.suppress_all_auth_placeholders {
        None
    } else {
        common_header_auth_schemes(selected, security_schemes, &resolved_auth.handled_scheme_keys)
    };
    let mut default_headers = Vec::new();
    if let Some(ref shared_keys) = shared_header_schemes {
        for scheme_key in shared_keys {
            if let Some(scheme) = security_schemes.get(scheme_key) {
                if let Some((hdr_entry, var_input)) =
                    materialize_header_auth(scheme, &mut var_registry)
                {
                    push_header_if_absent(&mut default_headers, &hdr_entry.name, &hdr_entry.value);
                    seed_initial_var(&mut initial_variables, &mut seeded_var_names, var_input);
                }
            }
        }
    }

    let mut used_step_ids: HashSet<String> = HashSet::new();
    let mut steps = Vec::with_capacity(selected.len());

    for op in selected {
        let step_id = allocate_unique_id(&op.summary.suggested_step_id, &mut used_step_ids);

        let path_params = collect_params_by_location(&op.parameters, OpenApiParamLocation::Path);
        let templated_path = substitute_path_templated(
            &op.summary.path,
            &path_params,
            &mut var_registry,
            &mut initial_variables,
            &mut seeded_var_names,
        );

        let mut query_pairs: Vec<(String, String)> = Vec::new();
        for p in op
            .parameters
            .iter()
            .filter(|p| p.location == OpenApiParamLocation::Query)
        {
            if p.required || options.include_optional_params {
                let var_name = var_registry.var_for_param(&p.name);
                seed_initial_var(
                    &mut initial_variables,
                    &mut seeded_var_names,
                    ScenarioVariableInput {
                        name: var_name.clone(),
                        value: p.example_value.clone(),
                        sensitive: is_sensitive_var_name(&var_name),
                    },
                );
                query_pairs.push((
                    percent_encode_component(&p.name),
                    format!("{{{{{var_name}}}}}"),
                ));
            }
        }

        let mut step_headers = Vec::new();
        let mut cookie_parts = Vec::new();

        if options.generate_example_bodies {
            if let Some(ref media_type) = op.body_media_type {
                step_headers.push(HeaderEntry {
                    name: "Content-Type".to_string(),
                    value: media_type.clone(),
                    enabled: true,
                });
            }
        }

        for p in op
            .parameters
            .iter()
            .filter(|p| p.location == OpenApiParamLocation::Header)
        {
            if p.name.eq_ignore_ascii_case("content-type")
                && step_headers
                    .iter()
                    .any(|h| h.name.eq_ignore_ascii_case("content-type"))
            {
                continue;
            }
            step_headers.push(HeaderEntry {
                name: p.name.clone(),
                value: p.example_value.clone(),
                enabled: p.required || options.include_optional_params,
            });
        }

        for p in op
            .parameters
            .iter()
            .filter(|p| p.location == OpenApiParamLocation::Cookie)
        {
            if p.required || options.include_optional_params {
                let var_name = var_registry.var_for_param(&p.name);
                seed_initial_var(
                    &mut initial_variables,
                    &mut seeded_var_names,
                    ScenarioVariableInput {
                        name: var_name.clone(),
                        value: p.example_value.clone(),
                        sensitive: is_sensitive_var_name(&var_name),
                    },
                );
                cookie_parts.push(format!("{name}={{{{{var_name}}}}}", name = p.name));
            }
        }

        if !op.summary.auth_disabled && !resolved_auth.suppress_all_auth_placeholders {
            for scheme_key in &op.summary.auth_schemes {
                if resolved_auth.handled_scheme_keys.contains(scheme_key) {
                    continue;
                }
                let Some(scheme) = security_schemes.get(scheme_key) else {
                    continue;
                };
                match scheme.location {
                    Some(OpenApiParamLocation::Header) => {
                        if shared_header_schemes.is_none() {
                            if let Some((hdr_entry, var_input)) =
                                materialize_header_auth(scheme, &mut var_registry)
                            {
                                push_header_if_absent(
                                    &mut step_headers,
                                    &hdr_entry.name,
                                    &hdr_entry.value,
                                );
                                seed_initial_var(
                                    &mut initial_variables,
                                    &mut seeded_var_names,
                                    var_input,
                                );
                            }
                        }
                    }
                    Some(OpenApiParamLocation::Query) => {
                        if let Some(ref param_name) = scheme.parameter_name {
                            let var_name = var_registry.var_for_security(scheme);
                            seed_initial_var(
                                &mut initial_variables,
                                &mut seeded_var_names,
                                ScenarioVariableInput {
                                    name: var_name.clone(),
                                    value: "REPLACE_WITH_API_KEY".to_string(),
                                    sensitive: true,
                                },
                            );
                            query_pairs.push((
                                percent_encode_component(param_name),
                                format!("{{{{{var_name}}}}}"),
                            ));
                        }
                    }
                    Some(OpenApiParamLocation::Cookie) => {
                        if let Some(ref param_name) = scheme.parameter_name {
                            let var_name = var_registry.var_for_security(scheme);
                            seed_initial_var(
                                &mut initial_variables,
                                &mut seeded_var_names,
                                ScenarioVariableInput {
                                    name: var_name.clone(),
                                    value: "REPLACE_WITH_API_KEY".to_string(),
                                    sensitive: true,
                                },
                            );
                            cookie_parts.push(format!("{param_name}={{{{{var_name}}}}}"));
                        }
                    }
                    _ => {}
                }
            }
        }

        if !cookie_parts.is_empty() {
            step_headers.push(HeaderEntry {
                name: "Cookie".to_string(),
                value: cookie_parts.join("; "),
                enabled: true,
            });
        }

        let step_url = if let Some(ref op_srv) = op.summary.server_override {
            if options.server_url.as_deref().is_none_or(|s| s.trim().is_empty()) {
                let normalized_op_srv = normalize_server_url(op_srv, warnings, &op.summary.key);
                if normalized_op_srv != base_url {
                    join_base_and_path(&normalized_op_srv, &templated_path, &query_pairs)
                } else {
                    append_query_to_path(&templated_path, &query_pairs)
                }
            } else {
                append_query_to_path(&templated_path, &query_pairs)
            }
        } else {
            append_query_to_path(&templated_path, &query_pairs)
        };

        let (body_mode, body) = if options.generate_example_bodies {
            match op.body_content {
                Some(ref content) if !content.is_empty() => (BodyMode::Raw, Some(content.clone())),
                _ => (BodyMode::None, None),
            }
        } else {
            (BodyMode::None, None)
        };

        steps.push(ApiStepInput {
            id: step_id,
            name: op.summary.name.clone(),
            enabled: true,
            phase: StepLifecyclePhase::Iteration,
            use_auth: !op.summary.auth_disabled,
            method: op.summary.method,
            url: step_url,
            headers: step_headers,
            body_mode,
            body,
            body_file: None,
            timeout: None,
            think_time: None,
            extractors: Vec::new(),
            assertions: StepAssertionsInput {
                status: op.summary.expected_status.clone(),
                json_checks: Vec::new(),
            },
            on_failure: StepFailurePolicy::AbortIteration,
        });
    }

    BenchmarkConfigInput {
        mode: RequestMode::Sequence,
        auth: resolved_auth.auth,
        scenario: Some(ScenarioConfigInput {
            schema_version: 1,
            name: (!scenario_name.is_empty()).then_some(scenario_name),
            base_url: Some(base_url.to_string()),
            default_headers,
            initial_variables,
            auth: None,
            setup_steps: Vec::new(),
            steps,
        }),
        ..Default::default()
    }
}

fn common_header_auth_schemes(
    selected: &[&ParsedOperation],
    security_schemes: &HashMap<String, OpenApiSecuritySchemeSummary>,
    handled_scheme_keys: &HashSet<String>,
) -> Option<Vec<String>> {
    let first = selected.first()?;
    if first.summary.auth_disabled {
        return None;
    }

    let first_header_schemes: Vec<String> = first
        .summary
        .auth_schemes
        .iter()
        .filter(|k| {
            !handled_scheme_keys.contains(*k)
                && security_schemes
                    .get(*k)
                    .is_some_and(|s| s.location == Some(OpenApiParamLocation::Header))
        })
        .cloned()
        .collect();

    if first_header_schemes.is_empty() {
        return None;
    }

    let all_match = selected.iter().skip(1).all(|op| {
        if op.summary.auth_disabled {
            return false;
        }
        let op_header_schemes: Vec<String> = op
            .summary
            .auth_schemes
            .iter()
            .filter(|k| {
                !handled_scheme_keys.contains(*k)
                    && security_schemes
                        .get(*k)
                        .is_some_and(|s| s.location == Some(OpenApiParamLocation::Header))
            })
            .cloned()
            .collect();
        op_header_schemes == first_header_schemes
    });

    all_match.then_some(first_header_schemes)
}

fn materialize_header_auth(
    scheme: &OpenApiSecuritySchemeSummary,
    var_registry: &mut VarRegistry,
) -> Option<(HeaderEntry, ScenarioVariableInput)> {
    match scheme.kind {
        OpenApiSecurityKind::Bearer
        | OpenApiSecurityKind::OAuth2
        | OpenApiSecurityKind::OpenIdConnect => {
            let var_name = var_registry.var_for_security(scheme);
            Some((
                HeaderEntry {
                    name: "Authorization".to_string(),
                    value: format!("Bearer {{{{{var_name}}}}}"),
                    enabled: true,
                },
                ScenarioVariableInput {
                    name: var_name,
                    value: "REPLACE_WITH_BEARER_TOKEN".to_string(),
                    sensitive: true,
                },
            ))
        }
        OpenApiSecurityKind::Basic => {
            let var_name = var_registry.var_for_security(scheme);
            Some((
                HeaderEntry {
                    name: "Authorization".to_string(),
                    value: format!("Basic {{{{{var_name}}}}}"),
                    enabled: true,
                },
                ScenarioVariableInput {
                    name: var_name,
                    value: "dXNlcjpwYXNz".to_string(),
                    sensitive: true,
                },
            ))
        }
        OpenApiSecurityKind::ApiKey if scheme.location == Some(OpenApiParamLocation::Header) => {
            let param_name = scheme.parameter_name.as_deref().unwrap_or("X-API-Key");
            let var_name = var_registry.var_for_security(scheme);
            Some((
                HeaderEntry {
                    name: param_name.to_string(),
                    value: format!("{{{{{var_name}}}}}"),
                    enabled: true,
                },
                ScenarioVariableInput {
                    name: var_name,
                    value: "REPLACE_WITH_API_KEY".to_string(),
                    sensitive: true,
                },
            ))
        }
        _ => None,
    }
}

struct VarRegistry {
    origin_to_var: HashMap<String, String>,
    used_names: HashSet<String>,
}

impl VarRegistry {
    fn new() -> Self {
        Self {
            origin_to_var: HashMap::new(),
            used_names: HashSet::new(),
        }
    }

    fn var_for_param(&mut self, raw_name: &str) -> String {
        let origin_key = format!("param:{raw_name}");
        if let Some(existing) = self.origin_to_var.get(&origin_key) {
            return existing.clone();
        }
        let base = sanitize_var_name(raw_name);
        let allocated = allocate_unique_id(&base, &mut self.used_names);
        self.origin_to_var.insert(origin_key, allocated.clone());
        allocated
    }

    fn var_for_security(&mut self, scheme: &OpenApiSecuritySchemeSummary) -> String {
        let origin_key = format!("sec:{}", scheme.key);
        if let Some(existing) = self.origin_to_var.get(&origin_key) {
            return existing.clone();
        }
        let preferred_base = match scheme.kind {
            OpenApiSecurityKind::Bearer
            | OpenApiSecurityKind::OAuth2
            | OpenApiSecurityKind::OpenIdConnect => "bearer_token".to_string(),
            OpenApiSecurityKind::Basic => "basic_auth".to_string(),
            OpenApiSecurityKind::ApiKey => {
                let raw = scheme.parameter_name.as_deref().unwrap_or("api_key");
                sanitize_var_name(raw)
            }
            OpenApiSecurityKind::Unsupported => sanitize_var_name(&scheme.key),
        };
        let allocated = allocate_unique_id(&preferred_base, &mut self.used_names);
        self.origin_to_var.insert(origin_key, allocated.clone());
        allocated
    }
}

/// Sanitizes an arbitrary OpenAPI identifier into a valid `[A-Za-z_][A-Za-z0-9_]*` template name.
pub fn sanitize_var_name(raw: &str) -> String {
    let raw_trimmed = raw.trim();
    let had_dunder = raw_trimmed.starts_with("__");
    let mut candidate = slugify_identifier(raw_trimmed);
    if candidate.is_empty() {
        candidate = "param".to_string();
    }
    if candidate.as_bytes()[0].is_ascii_digit() {
        candidate = format!("v_{candidate}");
    }
    if had_dunder || is_builtin_var(&candidate) || candidate.starts_with("__") {
        let trimmed = candidate.trim_start_matches('_');
        candidate = if trimmed.is_empty() {
            "param_var".to_string()
        } else {
            format!("param_{trimmed}")
        };
    }
    candidate
}

fn allocate_unique_id(base: &str, used: &mut HashSet<String>) -> String {
    let clean = if base.trim().is_empty() { "step" } else { base.trim() };
    if used.insert(clean.to_string()) {
        return clean.to_string();
    }
    let mut suffix = 2usize;
    loop {
        let candidate = format!("{clean}_{suffix}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

fn seed_initial_var(
    vars: &mut Vec<ScenarioVariableInput>,
    seen: &mut HashSet<String>,
    entry: ScenarioVariableInput,
) {
    if seen.insert(entry.name.clone()) {
        vars.push(entry);
    }
}

fn push_header_if_absent(headers: &mut Vec<HeaderEntry>, name: &str, value: &str) {
    if !headers.iter().any(|h| h.name.eq_ignore_ascii_case(name)) {
        headers.push(HeaderEntry {
            name: name.to_string(),
            value: value.to_string(),
            enabled: true,
        });
    }
}

fn collect_params_by_location(
    params: &[ParsedParameter],
    loc: OpenApiParamLocation,
) -> HashMap<String, &ParsedParameter> {
    params
        .iter()
        .filter(|p| p.location == loc)
        .map(|p| (p.name.clone(), p))
        .collect()
}

fn substitute_path_concrete(
    raw_path: &str,
    path_params: &HashMap<String, &ParsedParameter>,
) -> String {
    replace_openapi_path_braces(raw_path, |param_name| {
        let val = path_params
            .get(param_name)
            .map(|p| p.example_value.as_str())
            .unwrap_or("1");
        percent_encode_component(val)
    })
}

fn substitute_path_templated(
    raw_path: &str,
    path_params: &HashMap<String, &ParsedParameter>,
    var_registry: &mut VarRegistry,
    initial_variables: &mut Vec<ScenarioVariableInput>,
    seeded_var_names: &mut HashSet<String>,
) -> String {
    replace_openapi_path_braces(raw_path, |param_name| {
        let var_name = var_registry.var_for_param(param_name);
        let default_val = path_params
            .get(param_name)
            .map(|p| p.example_value.clone())
            .unwrap_or_else(|| "1".to_string());
        seed_initial_var(
            initial_variables,
            seeded_var_names,
            ScenarioVariableInput {
                name: var_name.clone(),
                value: default_val,
                sensitive: is_sensitive_var_name(&var_name),
            },
        );
        format!("{{{{{var_name}}}}}")
    })
}

fn replace_openapi_path_braces<F>(raw_path: &str, mut replacer: F) -> String
where
    F: FnMut(&str) -> String,
{
    let mut out = String::with_capacity(raw_path.len() + 16);
    let mut rest = raw_path;
    while let Some(open_idx) = rest.find('{') {
        out.push_str(&rest[..open_idx]);
        let after_open = &rest[open_idx + 1..];
        if let Some(close_idx) = after_open.find('}') {
            let param_name = after_open[..close_idx].trim();
            if param_name.is_empty() {
                out.push_str("{}");
            } else {
                out.push_str(&replacer(param_name));
            }
            rest = &after_open[close_idx + 1..];
        } else {
            out.push('{');
            out.push_str(after_open);
            return out;
        }
    }
    out.push_str(rest);
    if out.starts_with('/') {
        out
    } else {
        format!("/{out}")
    }
}

fn append_query_to_path(path: &str, query_pairs: &[(String, String)]) -> String {
    if query_pairs.is_empty() {
        return path.to_string();
    }
    let sep = if path.contains('?') { '&' } else { '?' };
    let joined: Vec<String> = query_pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    format!("{path}{sep}{}", joined.join("&"))
}

fn join_base_and_path(
    base_url: &str,
    path: &str,
    query_pairs: &[(String, String)],
) -> String {
    let base_trimmed = base_url.trim().trim_end_matches('/');
    let path_with_slash = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    let combined = format!("{base_trimmed}{path_with_slash}");
    append_query_to_path(&combined, query_pairs)
}

fn percent_encode_component(raw: &str) -> String {
    url::form_urlencoded::byte_serialize(raw.as_bytes()).collect()
}
