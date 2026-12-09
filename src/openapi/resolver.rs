//! Local RFC 6901 JSON Pointer `$ref` resolution with cycle and depth guards.

use serde_json::{Map, Value};

use crate::openapi::model::{OpenApiWarning, MAX_REF_DEPTH};

/// Resolves local `#/...` JSON Pointer references inside a parsed OpenAPI document.
#[derive(Debug, Clone, Copy)]
pub struct RefResolver<'a> {
    root: &'a Value,
}

impl<'a> RefResolver<'a> {
    /// Creates a new [`RefResolver`] bound to the root OpenAPI document [`Value`].
    pub fn new(root: &'a Value) -> Self {
        Self { root }
    }

    /// Returns the root OpenAPI document [`Value`].
    pub fn root(&self) -> &'a Value {
        self.root
    }

    /// Resolves `value` if it is a JSON object containing `$ref`, preserving OpenAPI 3.1 sibling keys.
    ///
    /// External references (non-`#`) are never fetched; they emit a non-fatal warning and return an
    /// empty object. Cycles and depth limits emit non-fatal warnings and terminate safely.
    pub fn resolve_value(
        &self,
        value: &Value,
        ancestors: &mut Vec<String>,
        warnings: &mut Vec<OpenApiWarning>,
        location: &str,
    ) -> Value {
        let Some(obj) = value.as_object() else {
            return value.clone();
        };

        let Some(ref_val) = obj.get("$ref").and_then(Value::as_str) else {
            return value.clone();
        };

        let ref_str = ref_val.trim();
        if !ref_str.starts_with('#') {
            push_unique_warning(
                warnings,
                "external_ref_skipped",
                location,
                format!(
                    "External $ref '{ref_str}' skipped (remote and cross-file references are disabled for security)"
                ),
            );
            return strip_ref_siblings(obj);
        }

        let canonical_ref = ref_str.to_string();
        if ancestors.len() >= MAX_REF_DEPTH {
            push_unique_warning(
                warnings,
                "max_ref_depth_exceeded",
                location,
                format!("Local $ref '{ref_str}' exceeded max traversal depth ({MAX_REF_DEPTH})"),
            );
            return strip_ref_siblings(obj);
        }

        if ancestors.contains(&canonical_ref) {
            push_unique_warning(
                warnings,
                "cyclic_ref_detected",
                location,
                format!("Cyclic local $ref '{ref_str}' detected; breaking recursion"),
            );
            return strip_ref_siblings(obj);
        }

        let Some(target) = lookup_local_pointer(self.root, ref_str) else {
            push_unique_warning(
                warnings,
                "unresolved_ref",
                location,
                format!("Local $ref '{ref_str}' could not be resolved in document"),
            );
            return strip_ref_siblings(obj);
        };

        ancestors.push(canonical_ref);
        let resolved_target = self.resolve_value(target, ancestors, warnings, location);
        ancestors.pop();

        // OpenAPI 3.1 allows sibling keywords alongside `$ref`; merge siblings over target.
        if obj.len() > 1 {
            if let Value::Object(mut target_map) = resolved_target {
                for (k, v) in obj {
                    if k != "$ref" {
                        target_map.insert(k.clone(), v.clone());
                    }
                }
                return Value::Object(target_map);
            }
        }

        resolved_target
    }

    /// Resolves `value` using a fresh ancestor stack.
    pub fn resolve_top_level(
        &self,
        value: &Value,
        warnings: &mut Vec<OpenApiWarning>,
        location: &str,
    ) -> Value {
        let mut ancestors = Vec::new();
        self.resolve_value(value, &mut ancestors, warnings, location)
    }
}

fn strip_ref_siblings(obj: &Map<String, Value>) -> Value {
    let mut out = Map::new();
    for (k, v) in obj {
        if k != "$ref" {
            out.insert(k.clone(), v.clone());
        }
    }
    Value::Object(out)
}

pub(crate) fn push_unique_warning(
    warnings: &mut Vec<OpenApiWarning>,
    code: &str,
    location: &str,
    message: String,
) {
    if !warnings
        .iter()
        .any(|w| w.code == code && w.location == location && w.message == message)
    {
        warnings.push(OpenApiWarning {
            code: code.to_string(),
            location: location.to_string(),
            message,
        });
    }
}

/// Resolves a local RFC 6901 JSON Pointer (`#` or `#/...`) against `root`.
pub fn lookup_local_pointer<'a>(root: &'a Value, pointer: &str) -> Option<&'a Value> {
    if pointer == "#" || pointer == "#/" {
        return Some(root);
    }
    let raw_path = pointer.strip_prefix("#/")?;
    let mut current = root;
    for raw_seg in raw_path.split('/') {
        let decoded = decode_pointer_segment(raw_seg);
        match current {
            Value::Object(map) => {
                current = map.get(&decoded)?;
            }
            Value::Array(arr) => {
                let idx = decoded.parse::<usize>().ok()?;
                current = arr.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(current)
}

fn decode_pointer_segment(segment: &str) -> String {
    let pct_decoded = percent_decode_segment(segment);
    pct_decoded.replace("~1", "/").replace("~0", "~")
}

fn percent_decode_segment(input: &str) -> String {
    if !input.contains('%') {
        return input.to_string();
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
