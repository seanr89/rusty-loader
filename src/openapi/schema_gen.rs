//! Deterministic JSON/text payload and parameter example synthesis from OpenAPI 3.0 / 3.1 schemas.

use serde_json::{Map, Number, Value};

use crate::openapi::model::{
    OpenApiWarning, MAX_SCHEMA_SYNTHESIS_DEPTH, MAX_SYNTHESIZED_PROPERTIES,
};
use crate::openapi::resolver::RefResolver;

/// Extracts a media object's example or synthesizes a deterministic payload string from its schema.
pub fn extract_example_or_synthesize_body(
    resolver: &RefResolver<'_>,
    media_type: &str,
    media_obj: &Value,
    warnings: &mut Vec<OpenApiWarning>,
    location: &str,
) -> Option<String> {
    let resolved_media = resolver.resolve_top_level(media_obj, warnings, location);
    let media_map = resolved_media.as_object()?;

    let candidate_value = if let Some(example) = media_map.get("example") {
        Some(example.clone())
    } else if let Some(first_ex) = first_named_example(resolver, media_map, warnings, location) {
        Some(first_ex)
    } else if let Some(schema) = media_map.get("schema") {
        let mut ancestors = Vec::new();
        Some(synthesize_json_value(
            resolver,
            schema,
            &mut ancestors,
            0,
            None,
            warnings,
            location,
        ))
    } else {
        None
    }?;

    format_media_body(media_type, &candidate_value)
}

/// Extracts a deterministic string example/placeholder for a resolved OpenAPI parameter object.
pub fn extract_param_example_string(
    resolver: &RefResolver<'_>,
    param_obj: &Value,
    param_name: &str,
    warnings: &mut Vec<OpenApiWarning>,
    location: &str,
) -> String {
    if let Some(map) = param_obj.as_object() {
        if let Some(example) = map.get("example") {
            if !example.is_null() {
                return value_to_param_string(example);
            }
        }
        if let Some(first_ex) = first_named_example(resolver, map, warnings, location) {
            if !first_ex.is_null() {
                return value_to_param_string(&first_ex);
            }
        }
        if let Some(schema) = map.get("schema") {
            let mut ancestors = Vec::new();
            let val = synthesize_json_value(
                resolver,
                schema,
                &mut ancestors,
                0,
                Some(param_name),
                warnings,
                location,
            );
            if !val.is_null() {
                return value_to_param_string(&val);
            }
        }
    }

    format!("example_{}", sanitize_hint(param_name))
}

/// Synthesizes a deterministic [`serde_json::Value`] from an OpenAPI 3.0 or 3.1 schema object.
pub fn synthesize_json_value(
    resolver: &RefResolver<'_>,
    schema: &Value,
    ancestors: &mut Vec<String>,
    depth: usize,
    name_hint: Option<&str>,
    warnings: &mut Vec<OpenApiWarning>,
    location: &str,
) -> Value {
    let raw_ref = schema
        .as_object()
        .and_then(|m| m.get("$ref"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| s.starts_with('#'))
        .map(str::to_string);

    if let Some(ref ref_str) = raw_ref {
        if ancestors.contains(ref_str) {
            return Value::Object(Map::new());
        }
    }

    let resolved = resolver.resolve_value(schema, ancestors, warnings, location);
    let Some(obj) = resolved.as_object() else {
        return Value::Object(Map::new());
    };

    if let Some(ex) = obj.get("example") {
        if !ex.is_null() {
            return ex.clone();
        }
    }
    if let Some(examples) = obj.get("examples").and_then(Value::as_array) {
        if let Some(first) = examples.iter().find(|v| !v.is_null()).or(examples.first()) {
            return first.clone();
        }
    }
    if let Some(default_val) = obj.get("default") {
        if !default_val.is_null() {
            return default_val.clone();
        }
    }
    if let Some(const_val) = obj.get("const") {
        return const_val.clone();
    }
    if let Some(enum_vals) = obj.get("enum").and_then(Value::as_array) {
        if let Some(first) = enum_vals.iter().find(|v| !v.is_null()).or(enum_vals.first()) {
            return first.clone();
        }
    }

    if depth >= MAX_SCHEMA_SYNTHESIS_DEPTH {
        return match infer_schema_type(obj) {
            Some("array") => Value::Array(Vec::new()),
            Some("integer") => Value::Number(Number::from(1)),
            Some("number") => Number::from_f64(1.0).map(Value::Number).unwrap_or(Value::Null),
            Some("boolean") => Value::Bool(true),
            Some("string") => Value::String(synthesize_string_value(obj, name_hint)),
            _ => Value::Object(Map::new()),
        };
    }

    if let Some(ref ref_str) = raw_ref {
        ancestors.push(ref_str.clone());
    }

    let synthesized = synthesize_with_guard(
        resolver,
        obj,
        ancestors,
        depth,
        name_hint,
        warnings,
        location,
    );

    if raw_ref.is_some() {
        ancestors.pop();
    }

    synthesized
}

fn synthesize_with_guard(
    resolver: &RefResolver<'_>,
    obj: &Map<String, Value>,
    ancestors: &mut Vec<String>,
    depth: usize,
    name_hint: Option<&str>,
    warnings: &mut Vec<OpenApiWarning>,
    location: &str,
) -> Value {
    if let Some(all_of) = obj.get("allOf").and_then(Value::as_array) {
        let mut merged = Map::new();
        let mut first_non_obj: Option<Value> = None;
        for sub in all_of {
            let val = synthesize_json_value(
                resolver,
                sub,
                ancestors,
                depth + 1,
                name_hint,
                warnings,
                location,
            );
            match val {
                Value::Object(map) => {
                    for (k, v) in map {
                        if merged.len() < MAX_SYNTHESIZED_PROPERTIES {
                            merged.insert(k, v);
                        }
                    }
                }
                other if first_non_obj.is_none() && !other.is_null() => {
                    first_non_obj = Some(other);
                }
                _ => {}
            }
        }
        if !merged.is_empty() {
            // Overlay any local properties defined alongside allOf.
            if let Some(props) = obj.get("properties").and_then(Value::as_object) {
                for (prop_name, prop_schema) in props {
                    if merged.len() >= MAX_SYNTHESIZED_PROPERTIES {
                        break;
                    }
                    let val = synthesize_json_value(
                        resolver,
                        prop_schema,
                        ancestors,
                        depth + 1,
                        Some(prop_name),
                        warnings,
                        location,
                    );
                    merged.insert(prop_name.clone(), val);
                }
            }
            return Value::Object(merged);
        }
        if let Some(val) = first_non_obj {
            return val;
        }
    }

    for combinator in ["oneOf", "anyOf"] {
        if let Some(branches) = obj.get(combinator).and_then(Value::as_array) {
            if let Some(chosen) = pick_non_null_branch(resolver, branches, warnings, location) {
                return synthesize_json_value(
                    resolver,
                    chosen,
                    ancestors,
                    depth + 1,
                    name_hint,
                    warnings,
                    location,
                );
            }
        }
    }

    match infer_schema_type(obj) {
        Some("object") => {
            let mut out = Map::new();
            if let Some(props) = obj.get("properties").and_then(Value::as_object) {
                for (prop_name, prop_schema) in props.iter().take(MAX_SYNTHESIZED_PROPERTIES) {
                    let val = synthesize_json_value(
                        resolver,
                        prop_schema,
                        ancestors,
                        depth + 1,
                        Some(prop_name),
                        warnings,
                        location,
                    );
                    out.insert(prop_name.clone(), val);
                }
            } else if let Some(addl) = obj.get("additionalProperties") {
                if addl.is_object() {
                    let val = synthesize_json_value(
                        resolver,
                        addl,
                        ancestors,
                        depth + 1,
                        Some("key"),
                        warnings,
                        location,
                    );
                    out.insert("example_key".to_string(), val);
                }
            }
            Value::Object(out)
        }
        Some("array") => {
            if let Some(items) = obj.get("items") {
                let elem = synthesize_json_value(
                    resolver,
                    items,
                    ancestors,
                    depth + 1,
                    name_hint,
                    warnings,
                    location,
                );
                Value::Array(vec![elem])
            } else {
                Value::Array(Vec::new())
            }
        }
        Some("integer") => {
            let min_val = obj
                .get("minimum")
                .and_then(Value::as_i64)
                .or_else(|| obj.get("exclusiveMinimum").and_then(Value::as_i64).map(|v| v + 1))
                .unwrap_or(1)
                .max(1);
            Value::Number(Number::from(min_val))
        }
        Some("number") => {
            let min_val = obj
                .get("minimum")
                .and_then(Value::as_f64)
                .or_else(|| obj.get("exclusiveMinimum").and_then(Value::as_f64).map(|v| v + 1.0))
                .unwrap_or(1.0);
            let effective = if min_val > 1.0 { min_val } else { 1.0 };
            Number::from_f64(effective)
                .map(Value::Number)
                .unwrap_or_else(|| Value::Number(Number::from(1)))
        }
        Some("boolean") => Value::Bool(true),
        Some("string") => Value::String(synthesize_string_value(obj, name_hint)),
        Some("null") => Value::Null,
        _ => {
            if obj.contains_key("properties") || obj.contains_key("additionalProperties") {
                Value::Object(Map::new())
            } else {
                Value::String(synthesize_string_value(obj, name_hint))
            }
        }
    }
}

fn infer_schema_type(obj: &Map<String, Value>) -> Option<&str> {
    if let Some(t) = obj.get("type").and_then(Value::as_str) {
        return Some(t);
    }
    if let Some(arr) = obj.get("type").and_then(Value::as_array) {
        if let Some(non_null) = arr
            .iter()
            .filter_map(Value::as_str)
            .find(|t| *t != "null")
        {
            return Some(non_null);
        }
        if arr.iter().any(|v| v.as_str() == Some("null")) {
            return Some("null");
        }
    }
    if obj.contains_key("properties") || obj.contains_key("additionalProperties") {
        return Some("object");
    }
    if obj.contains_key("items") {
        return Some("array");
    }
    None
}

fn pick_non_null_branch<'a>(
    resolver: &RefResolver<'_>,
    branches: &'a [Value],
    warnings: &mut Vec<OpenApiWarning>,
    location: &str,
) -> Option<&'a Value> {
    for branch in branches {
        let resolved = resolver.resolve_top_level(branch, warnings, location);
        if let Some(obj) = resolved.as_object() {
            if infer_schema_type(obj) == Some("null") {
                continue;
            }
        }
        return Some(branch);
    }
    branches.first()
}

fn synthesize_string_value(obj: &Map<String, Value>, name_hint: Option<&str>) -> String {
    let format = obj
        .get("format")
        .and_then(Value::as_str)
        .map(str::to_ascii_lowercase);

    match format.as_deref() {
        Some("uuid") => "00000000-0000-0000-0000-000000000001".to_string(),
        Some("date-time") => "2026-01-01T00:00:00Z".to_string(),
        Some("date") => "2026-01-01".to_string(),
        Some("time") => "00:00:00Z".to_string(),
        Some("email") | Some("idn-email") => "loadtest@example.com".to_string(),
        Some("uri") | Some("url") | Some("iri") => "https://example.com".to_string(),
        Some("ipv4") => "127.0.0.1".to_string(),
        Some("ipv6") => "::1".to_string(),
        Some("hostname") | Some("idn-hostname") => "api.example.com".to_string(),
        Some("byte") => "dGVzdA==".to_string(),
        _ => match name_hint {
            Some(hint) if !hint.trim().is_empty() => format!("example_{}", sanitize_hint(hint)),
            _ => "string".to_string(),
        },
    }
}

fn first_named_example(
    resolver: &RefResolver<'_>,
    container: &Map<String, Value>,
    warnings: &mut Vec<OpenApiWarning>,
    location: &str,
) -> Option<Value> {
    let examples_map = container.get("examples")?.as_object()?;
    for (_, entry_val) in examples_map {
        let resolved = resolver.resolve_top_level(entry_val, warnings, location);
        if let Some(val) = resolved.get("value") {
            return Some(val.clone());
        }
    }
    None
}

fn format_media_body(media_type: &str, value: &Value) -> Option<String> {
    let lower = media_type.trim().to_ascii_lowercase();
    let essence = lower.split(';').next().unwrap_or(&lower).trim();

    if essence == "application/x-www-form-urlencoded" {
        if let Value::Object(map) = value {
            let mut ser = url::form_urlencoded::Serializer::new(String::new());
            for (k, v) in map {
                ser.append_pair(k, &value_to_param_string(v));
            }
            return Some(ser.finish());
        }
        return Some(value_to_param_string(value));
    }

    if essence.starts_with("text/") {
        return match value {
            Value::String(s) => Some(s.clone()),
            other => serde_json::to_string(other).ok(),
        };
    }

    if essence == "application/json" || essence.ends_with("+json") {
        if let Value::String(raw) = value {
            if serde_json::from_str::<Value>(raw).is_ok() {
                return Some(raw.clone());
            }
        }
        return serde_json::to_string_pretty(value).ok();
    }

    match value {
        Value::String(s) => Some(s.clone()),
        other => serde_json::to_string_pretty(other).ok(),
    }
}

fn value_to_param_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Null => String::new(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn sanitize_hint(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in raw.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_sep = false;
        } else if !prev_sep && !out.is_empty() {
            out.push('_');
            prev_sep = true;
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "value".to_string()
    } else {
        trimmed.to_string()
    }
}
