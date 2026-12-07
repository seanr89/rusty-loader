//! Response body JSONPath, JSON list wildcard, regex, header, cookie, and status extractors.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use regex::{Regex, RegexBuilder};
use reqwest::header::{HeaderMap, HeaderName, SET_COOKIE};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Maximum response body size buffered in memory when JSON extraction or assertions are enabled (1 MiB).
pub const MAX_EXTRACTION_BODY_BYTES: usize = 1024 * 1024;

/// Maximum compiled regex NFA/DFA size budget (1 MiB).
pub const MAX_REGEX_SIZE_BYTES: usize = 1 << 20;

/// Single navigation step within a [`JsonPathExpr`] or [`JsonListPathExpr`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathSegment {
    Key(String),
    Index(usize),
    Wildcard,
}

/// Target surface inspected by a [`CompiledRegexExtractor`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RegexExtractTarget {
    #[default]
    Body,
    Header {
        name: String,
    },
    JsonPath {
        path: String,
    },
}

/// Pre-compiled regex target surface.
#[derive(Debug, Clone)]
pub enum CompiledRegexTarget {
    Body,
    Header(HeaderName),
    JsonPath(JsonPathExpr),
}

/// Pre-compiled bounded regex extractor with validated capture group index.
#[derive(Debug, Clone)]
pub struct CompiledRegexExtractor {
    pub target: CompiledRegexTarget,
    pub pattern: String,
    pub regex: Regex,
    pub group: usize,
}

impl CompiledRegexExtractor {
    /// Compiles `pattern` with a bounded memory limit and validates `group` bounds and `target`.
    pub fn compile(
        target: &RegexExtractTarget,
        pattern: &str,
        group: usize,
    ) -> Result<Self, String> {
        let trimmed_pattern = pattern.trim();
        if trimmed_pattern.is_empty() {
            return Err("regex pattern cannot be empty".to_string());
        }

        let regex = RegexBuilder::new(pattern)
            .size_limit(MAX_REGEX_SIZE_BYTES)
            .build()
            .map_err(|err| format!("invalid regex pattern '{pattern}': {err}"))?;

        let max_group = regex.captures_len().saturating_sub(1);
        if group >= regex.captures_len() {
            return Err(format!(
                "regex capture group {group} out of bounds for '{pattern}' (pattern has {max_group} capture group(s))"
            ));
        }

        let compiled_target = match target {
            RegexExtractTarget::Body => CompiledRegexTarget::Body,
            RegexExtractTarget::Header { name } => {
                let h = name.trim();
                if h.is_empty() {
                    return Err("regex header target name cannot be empty".to_string());
                }
                let header_name = HeaderName::from_bytes(h.as_bytes())
                    .map_err(|err| format!("invalid regex target header name '{name}': {err}"))?;
                CompiledRegexTarget::Header(header_name)
            }
            RegexExtractTarget::JsonPath { path } => {
                CompiledRegexTarget::JsonPath(parse_json_path(path)?)
            }
        };

        Ok(Self {
            target: compiled_target,
            pattern: pattern.to_string(),
            regex,
            group,
        })
    }

    /// Returns `true` when this regex extractor inspects the response body.
    pub fn needs_body_buffer(&self) -> bool {
        matches!(
            self.target,
            CompiledRegexTarget::Body | CompiledRegexTarget::JsonPath(_)
        )
    }

    /// Returns `true` when this regex extractor requires parsing the response body as JSON.
    pub fn needs_json(&self) -> bool {
        matches!(self.target, CompiledRegexTarget::JsonPath(_))
    }

    /// Evaluates the compiled regex against the target response component.
    pub fn extract(
        &self,
        headers: &HeaderMap,
        body_bytes: Option<&[u8]>,
        parsed_json: Option<&Result<Value, String>>,
    ) -> Result<String, String> {
        let haystack: std::borrow::Cow<'_, str> = match &self.target {
            CompiledRegexTarget::Body => {
                let bytes = body_bytes
                    .ok_or_else(|| "response body unavailable for regex extraction".to_string())?;
                String::from_utf8_lossy(bytes)
            }
            CompiledRegexTarget::Header(header_name) => {
                let hv = headers.get(header_name).ok_or_else(|| {
                    format!("response header '{}' missing for regex extraction", header_name.as_str())
                })?;
                let s = hv.to_str().map_err(|_| {
                    format!("header '{}' is not valid UTF-8", header_name.as_str())
                })?;
                std::borrow::Cow::Borrowed(s)
            }
            CompiledRegexTarget::JsonPath(expr) => match parsed_json {
                Some(Ok(doc)) => {
                    let val = expr
                        .resolve(doc)
                        .ok_or_else(|| format!("JSON path '{}' not found", expr.raw))?;
                    std::borrow::Cow::Owned(json_value_to_string(val)?)
                }
                Some(Err(err)) => return Err(err.clone()),
                None => return Err("JSON response body unavailable".to_string()),
            },
        };

        let captures = self
            .regex
            .captures(haystack.as_ref())
            .ok_or_else(|| format!("regex '{}' did not match target", self.pattern))?;
        let matched = captures.get(self.group).ok_or_else(|| {
            format!(
                "regex '{}' matched but capture group {} was empty",
                self.pattern, self.group
            )
        })?;
        Ok(matched.as_str().to_string())
    }
}

/// Selection strategy used by [`ExtractorSource::JsonList`] and [`SharedListPool`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ListSelectionMode {
    #[default]
    First,
    Index {
        index: usize,
    },
    ByVuId,
    RoundRobin,
    Random,
}

impl ListSelectionMode {
    /// Returns a concise label for review tables and UI diagnostics.
    pub fn label(&self) -> String {
        match self {
            Self::First => "first".to_string(),
            Self::Index { index } => format!("index:{index}"),
            Self::ByVuId => "by_vu_id".to_string(),
            Self::RoundRobin => "round_robin".to_string(),
            Self::Random => "random".to_string(),
        }
    }
}

/// Shared pool of extracted IDs supporting deterministic or rotating selection across VUs/iterations.
#[derive(Debug, Clone)]
pub struct SharedListPool {
    pub items: Arc<Vec<String>>,
    pub mode: ListSelectionMode,
    cursor: Arc<AtomicUsize>,
}

impl SharedListPool {
    /// Creates a new [`SharedListPool`] with an independent atomic round-robin cursor.
    pub fn new(items: Vec<String>, mode: ListSelectionMode) -> Self {
        Self {
            items: Arc::new(items),
            mode,
            cursor: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Creates a [`SharedListPool`] backed by an existing shared atomic cursor.
    pub fn with_shared_cursor(
        items: Vec<String>,
        mode: ListSelectionMode,
        cursor: Arc<AtomicUsize>,
    ) -> Self {
        Self {
            items: Arc::new(items),
            mode,
            cursor,
        }
    }

    /// Selects one item from the pool for `(vu_id, iteration)`.
    pub fn select(&self, vu_id: usize, iteration: u64) -> Option<String> {
        let len = self.items.len();
        if len == 0 {
            return None;
        }
        match self.mode {
            ListSelectionMode::First => Some(self.items[0].clone()),
            ListSelectionMode::Index { index } => self.items.get(index).cloned(),
            ListSelectionMode::ByVuId => Some(self.items[vu_id % len].clone()),
            ListSelectionMode::RoundRobin => {
                let idx = self.cursor.fetch_add(1, Ordering::Relaxed) % len;
                Some(self.items[idx].clone())
            }
            ListSelectionMode::Random => {
                let seq = self.cursor.fetch_add(1, Ordering::Relaxed) as u64;
                let nanos = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_nanos() as u64)
                    .unwrap_or(0);
                let mixed = splitmix64(
                    nanos ^ ((vu_id as u64).wrapping_shl(32)) ^ iteration.wrapping_mul(0x9e37_79b9) ^ seq,
                );
                let idx = (mixed as usize) % len;
                Some(self.items[idx].clone())
            }
        }
    }
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// Compiled lightweight dot/bracket JSON path expression (e.g. `$.data.items[0].id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonPathExpr {
    pub raw: String,
    segments: Vec<PathSegment>,
}

/// Compiled JSON list path expression supporting `[*]` wildcard array fan-out (e.g. `$.data.items[*].id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonListPathExpr {
    pub raw: String,
    segments: Vec<PathSegment>,
}

impl JsonPathExpr {
    /// Parses a JSON path expression supporting `$.a.b`, `a.b`, `$.items[0].id`, and `$.meta["x-id"]`.
    pub fn parse(raw: &str) -> Result<Self, String> {
        parse_json_path(raw)
    }

    /// Resolves this path against a parsed [`serde_json::Value`].
    pub fn resolve<'a>(&self, root: &'a Value) -> Option<&'a Value> {
        let mut cur = root;
        for seg in &self.segments {
            match seg {
                PathSegment::Key(key) => {
                    cur = cur.as_object()?.get(key)?;
                }
                PathSegment::Index(idx) => {
                    cur = cur.as_array()?.get(*idx)?;
                }
                PathSegment::Wildcard => return None,
            }
        }
        Some(cur)
    }
}

impl JsonListPathExpr {
    /// Parses a JSON list path expression supporting `[*]` wildcard segments.
    pub fn parse(raw: &str) -> Result<Self, String> {
        parse_json_list_path(raw)
    }

    /// Resolves all matching JSON values across wildcard array traversals.
    pub fn resolve_all<'a>(&self, root: &'a Value) -> Vec<&'a Value> {
        let mut nodes = vec![root];
        let mut has_wildcard = false;

        for seg in &self.segments {
            let mut next = Vec::new();
            match seg {
                PathSegment::Key(key) => {
                    for node in nodes {
                        if let Some(child) = node.as_object().and_then(|obj| obj.get(key)) {
                            next.push(child);
                        }
                    }
                }
                PathSegment::Index(idx) => {
                    for node in nodes {
                        if let Some(child) = node.as_array().and_then(|arr| arr.get(*idx)) {
                            next.push(child);
                        }
                    }
                }
                PathSegment::Wildcard => {
                    has_wildcard = true;
                    for node in nodes {
                        if let Some(arr) = node.as_array() {
                            next.extend(arr.iter());
                        }
                    }
                }
            }
            if next.is_empty() {
                return Vec::new();
            }
            nodes = next;
        }

        if !has_wildcard && nodes.len() == 1 {
            if let Some(arr) = nodes[0].as_array() {
                return arr.iter().collect();
            }
        }

        nodes
    }

    /// Resolves all matched scalar values into strings.
    pub fn extract_strings(&self, root: &Value) -> Result<Vec<String>, String> {
        let matched = self.resolve_all(root);
        if matched.is_empty() {
            return Err(format!("JSON list path '{}' matched 0 items", self.raw));
        }

        let mut out = Vec::with_capacity(matched.len());
        for val in matched {
            out.push(json_value_to_string(val)?);
        }
        Ok(out)
    }
}

/// Parses a dot/bracket JSON path into a compiled [`JsonPathExpr`].
pub fn parse_json_path(raw: &str) -> Result<JsonPathExpr, String> {
    let segments = parse_path_segments(raw, false)?;
    Ok(JsonPathExpr {
        raw: raw.trim().to_string(),
        segments,
    })
}

/// Parses a dot/bracket JSON list path (supporting `[*]`) into a compiled [`JsonListPathExpr`].
pub fn parse_json_list_path(raw: &str) -> Result<JsonListPathExpr, String> {
    let segments = parse_path_segments(raw, true)?;
    Ok(JsonListPathExpr {
        raw: raw.trim().to_string(),
        segments,
    })
}

fn parse_path_segments(raw: &str, allow_wildcard: bool) -> Result<Vec<PathSegment>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("JSON path cannot be empty".to_string());
    }

    let mut rest = trimmed;
    if let Some(after_dollar) = rest.strip_prefix('$') {
        rest = after_dollar;
        if rest.is_empty() {
            return Ok(Vec::new());
        }
        if let Some(after_dot) = rest.strip_prefix('.') {
            rest = after_dot;
            if rest.is_empty() {
                return Err(format!("trailing '.' in JSON path '{trimmed}'"));
            }
        } else if !rest.starts_with('[') {
            return Err(format!(
                "invalid JSON path '{trimmed}': expected '.' or '[' after '$'"
            ));
        }
    }

    let mut segments = Vec::new();
    let bytes = rest.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        match bytes[i] {
            b'.' => {
                if i == 0 || i + 1 == bytes.len() {
                    return Err(format!("unexpected '.' in JSON path '{trimmed}'"));
                }
                i += 1;
            }
            b'[' => {
                i += 1;
                if i >= bytes.len() {
                    return Err(format!("unclosed '[' in JSON path '{trimmed}'"));
                }
                if bytes[i] == b'"' || bytes[i] == b'\'' {
                    let quote = bytes[i];
                    i += 1;
                    let start = i;
                    while i < bytes.len() && bytes[i] != quote {
                        i += 1;
                    }
                    if i >= bytes.len() {
                        return Err(format!("unterminated quoted key in JSON path '{trimmed}'"));
                    }
                    let key = &rest[start..i];
                    if key.is_empty() {
                        return Err(format!("empty quoted key in JSON path '{trimmed}'"));
                    }
                    i += 1;
                    if i >= bytes.len() || bytes[i] != b']' {
                        return Err(format!(
                            "expected ']' after quoted key in JSON path '{trimmed}'"
                        ));
                    }
                    i += 1;
                    segments.push(PathSegment::Key(key.to_string()));
                } else {
                    let start = i;
                    while i < bytes.len() && bytes[i] != b']' {
                        i += 1;
                    }
                    if i >= bytes.len() {
                        return Err(format!("unclosed '[' in JSON path '{trimmed}'"));
                    }
                    let idx_str = rest[start..i].trim();
                    if idx_str == "*" {
                        if !allow_wildcard {
                            return Err(format!(
                                "wildcard '[*]' in JSON path '{trimmed}' is only supported by json_list extractors"
                            ));
                        }
                        i += 1;
                        segments.push(PathSegment::Wildcard);
                    } else {
                        let idx = idx_str.parse::<usize>().map_err(|_| {
                            format!(
                                "invalid array index '{idx_str}' in JSON path '{trimmed}': expected non-negative integer or quoted key"
                            )
                        })?;
                        i += 1;
                        segments.push(PathSegment::Index(idx));
                    }
                }
                if i < bytes.len() && bytes[i] == b'.' {
                    i += 1;
                    if i >= bytes.len() {
                        return Err(format!("trailing '.' in JSON path '{trimmed}'"));
                    }
                }
            }
            _ => {
                let start = i;
                while i < bytes.len() && bytes[i] != b'.' && bytes[i] != b'[' {
                    i += 1;
                }
                let key = rest[start..i].trim();
                if key.is_empty() {
                    return Err(format!("empty field name in JSON path '{trimmed}'"));
                }
                segments.push(PathSegment::Key(key.to_string()));
                if i < bytes.len() && bytes[i] == b'.' {
                    i += 1;
                    if i >= bytes.len() {
                        return Err(format!("trailing '.' in JSON path '{trimmed}'"));
                    }
                }
            }
        }
    }

    Ok(segments)
}

/// Converts a scalar JSON [`Value`] into a template-substitutable string.
pub fn json_value_to_string(value: &Value) -> Result<String, String> {
    match value {
        Value::String(s) => Ok(s.clone()),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        Value::Null => Err("extracted JSON value is null".to_string()),
        Value::Array(_) => Err("extracted JSON value is an array, expected scalar".to_string()),
        Value::Object(_) => Err("extracted JSON value is an object, expected scalar".to_string()),
    }
}

/// Extracts the value of cookie `cookie_name` from HTTP `Set-Cookie` response headers.
pub fn extract_cookie_from_headers(headers: &HeaderMap, cookie_name: &str) -> Option<String> {
    let target = cookie_name.trim();
    if target.is_empty() {
        return None;
    }

    for header_val in headers.get_all(SET_COOKIE) {
        let Ok(raw) = header_val.to_str() else {
            continue;
        };
        let first_pair = raw.split(';').next().unwrap_or("").trim();
        if let Some((name, val)) = first_pair.split_once('=') {
            if name.trim() == target {
                return Some(val.trim().to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderValue;
    use serde_json::json;

    #[test]
    fn test_json_path_resolution() {
        let doc = json!({
            "data": {
                "access_token": "tok_123",
                "items": [
                    { "id": 101, "active": true },
                    { "id": 202, "active": false }
                ],
                "meta": {
                    "x-request-id": "req-abc"
                }
            }
        });

        let p1 = parse_json_path("$.data.access_token").expect("parse");
        assert_eq!(
            json_value_to_string(p1.resolve(&doc).expect("found")).expect("scalar"),
            "tok_123"
        );

        let p2 = parse_json_path("data.items[1].id").expect("parse");
        assert_eq!(
            json_value_to_string(p2.resolve(&doc).expect("found")).expect("scalar"),
            "202"
        );

        let p3 = parse_json_path("$.data.meta[\"x-request-id\"]").expect("parse");
        assert_eq!(
            json_value_to_string(p3.resolve(&doc).expect("found")).expect("scalar"),
            "req-abc"
        );

        let p4 = parse_json_path("$.data.items[0].active").expect("parse");
        assert_eq!(
            json_value_to_string(p4.resolve(&doc).expect("found")).expect("scalar"),
            "true"
        );

        assert!(parse_json_path("$.data").is_ok());
        assert!(json_value_to_string(parse_json_path("$.data").unwrap().resolve(&doc).unwrap()).is_err());
        assert!(parse_json_path("").is_err());
        assert!(parse_json_path("$.items[abc]").is_err());
        assert!(parse_json_path("$.data.").is_err());
    }

    #[test]
    fn test_extract_cookie_from_headers() {
        let mut headers = HeaderMap::new();
        headers.append(
            SET_COOKIE,
            HeaderValue::from_static("theme=dark; Path=/; SameSite=Lax"),
        );
        headers.append(
            SET_COOKIE,
            HeaderValue::from_static("session_id=abc987; Path=/; HttpOnly; Secure"),
        );

        assert_eq!(
            extract_cookie_from_headers(&headers, "session_id").as_deref(),
            Some("abc987")
        );
        assert_eq!(
            extract_cookie_from_headers(&headers, "theme").as_deref(),
            Some("dark")
        );
        assert_eq!(extract_cookie_from_headers(&headers, "missing"), None);
    }
}
