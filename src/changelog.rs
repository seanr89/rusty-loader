//! Embedded application version and `CHANGELOG.md` release notes parser.

use serde::{Deserialize, Serialize};

/// Application package name from `Cargo.toml`.
pub const APP_NAME: &str = env!("CARGO_PKG_NAME");

/// Current semantic version from `Cargo.toml`.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Embedded `CHANGELOG.md` provisioned at compile time for offline access.
pub const EMBEDDED_CHANGELOG: &str = include_str!("../CHANGELOG.md");

/// A single structured bullet entry parsed from a [`ChangelogSection`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangelogItem {
    /// Optional module or component scope (e.g. `"gui"`, `"scenario"`, `"macos"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// Cleaned human-readable description with leading scope and trailing commit/ref suffixes trimmed.
    pub description: String,
    /// Deduplicated issue or pull request references found in the bullet (e.g. `["#21", "#22"]`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<String>,
    /// Optional trailing short commit SHA (e.g. `"37f8637"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Original raw markdown bullet text (without leading `- ` or `* `).
    pub raw: String,
}

/// A categorized release section (e.g. `Features`, `Bug Fixes`) inside a [`ReleaseEntry`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangelogSection {
    /// Section category heading (e.g. `"Features"`, `"Bug Fixes"`, `"Breaking Changes"`).
    pub category: String,
    /// Structured entries belonging to this category.
    #[serde(default)]
    pub items: Vec<ChangelogItem>,
}

/// A single parsed release entry from `CHANGELOG.md`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseEntry {
    /// Semantic version string (e.g. `"0.2.0"`, or `"Unreleased"` for [`parse_unreleased_str`]).
    pub version: String,
    /// Optional ISO release date (e.g. `"2026-11-21"`) or target release hint for Unreleased.
    pub date: Option<String>,
    /// Markdown body containing categorized release notes for this version.
    pub notes: String,
    /// Optional prose summary paragraph appearing before the first category heading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Structured category sections parsed from `notes`.
    #[serde(default)]
    pub sections: Vec<ChangelogSection>,
}

/// Complete structured changelog payload returned by `GET /api/changelog`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangelogPayload {
    /// Current binary version (`CARGO_PKG_VERSION`).
    pub current_version: String,
    /// Raw embedded `CHANGELOG.md` markdown text.
    pub raw_markdown: String,
    /// Parsed chronological list of versioned release entries (newest first).
    pub releases: Vec<ReleaseEntry>,
    /// Optional non-empty `## [Unreleased]` notes pending the next release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unreleased: Option<ReleaseEntry>,
}

/// Application metadata and latest release notes returned by `GET /api/about`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AboutPayload {
    /// Application name (`rusty-loader`).
    pub name: String,
    /// Current compiled version (`CARGO_PKG_VERSION`).
    pub version: String,
    /// Short description of the application.
    pub description: String,
    /// Most recent versioned release section parsed from `CHANGELOG.md`.
    pub latest_change: Option<ReleaseEntry>,
    /// Number of versioned releases documented in the embedded `CHANGELOG.md`.
    #[serde(default)]
    pub release_count: usize,
    /// Whether the embedded `CHANGELOG.md` includes non-empty `## [Unreleased]` notes.
    #[serde(default)]
    pub has_unreleased: bool,
    /// Target operating system of the compiled binary.
    #[serde(default)]
    pub os: String,
    /// Target CPU architecture of the compiled binary.
    #[serde(default)]
    pub arch: String,
}

/// Returns the full raw embedded `CHANGELOG.md` text.
pub fn full_changelog() -> &'static str {
    EMBEDDED_CHANGELOG
}

/// Parses the embedded `CHANGELOG.md` into a list of versioned [`ReleaseEntry`] items (newest first).
pub fn parsed_changelog() -> Vec<ReleaseEntry> {
    parse_changelog_str(EMBEDDED_CHANGELOG)
}

/// Returns the newest versioned release entry from the embedded `CHANGELOG.md`.
pub fn latest_release_notes() -> Option<ReleaseEntry> {
    parsed_changelog().into_iter().next()
}

/// Returns the non-empty `## [Unreleased]` section from the embedded `CHANGELOG.md`, if present.
pub fn unreleased_notes() -> Option<ReleaseEntry> {
    parse_unreleased_str(EMBEDDED_CHANGELOG)
}

/// Constructs the [`AboutPayload`] for the current binary.
pub fn about_payload() -> AboutPayload {
    let releases = parsed_changelog();
    let release_count = releases.len();
    let latest_change = releases
        .iter()
        .find(|entry| entry.version == APP_VERSION)
        .cloned()
        .or_else(|| releases.into_iter().next());

    AboutPayload {
        name: APP_NAME.to_string(),
        version: APP_VERSION.to_string(),
        description: env!("CARGO_PKG_DESCRIPTION").to_string(),
        latest_change,
        release_count,
        has_unreleased: unreleased_notes().is_some(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
    }
}

/// Constructs the [`ChangelogPayload`] for the current binary.
pub fn changelog_payload() -> ChangelogPayload {
    ChangelogPayload {
        current_version: APP_VERSION.to_string(),
        raw_markdown: EMBEDDED_CHANGELOG.to_string(),
        releases: parsed_changelog(),
        unreleased: unreleased_notes(),
    }
}

/// Parses a Keep-a-Changelog / release-please / git-cliff formatted markdown string
/// into structured versioned [`ReleaseEntry`] items (excluding `## [Unreleased]`).
///
/// Supported heading formats include:
/// - `## [0.2.0] - 2026-11-21`
/// - `## [0.2.0](https://...) (2026-11-21)`
/// - `## v0.2.0 - 2026-11-21`
/// - `## 0.2.0 (2026-11-21)`
pub fn parse_changelog_str(markdown: &str) -> Vec<ReleaseEntry> {
    let mut entries = Vec::new();
    let mut current_header: Option<(String, Option<String>)> = None;
    let mut current_lines: Vec<&str> = Vec::new();

    for line in markdown.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            if let Some((version, date)) = current_header.take() {
                entries.push(build_release_entry(version, date, &current_lines.join("\n")));
                current_lines.clear();
            }

            if let Some((version, date)) = parse_release_heading(rest.trim()) {
                if !version.eq_ignore_ascii_case("unreleased") {
                    current_header = Some((version, date));
                }
            }
        } else if current_header.is_some() {
            current_lines.push(line);
        }
    }

    if let Some((version, date)) = current_header.take() {
        entries.push(build_release_entry(version, date, &current_lines.join("\n")));
    }

    entries
}

/// Parses a non-empty `## [Unreleased]` section from `markdown`, ignoring HTML comments.
pub fn parse_unreleased_str(markdown: &str) -> Option<ReleaseEntry> {
    let mut in_unreleased = false;
    let mut lines: Vec<&str> = Vec::new();

    for line in markdown.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            if in_unreleased {
                break;
            }
            if let Some((version, _)) = parse_release_heading(rest.trim()) {
                if version.eq_ignore_ascii_case("unreleased") {
                    in_unreleased = true;
                }
            }
        } else if in_unreleased {
            lines.push(line);
        }
    }

    if !in_unreleased {
        return None;
    }

    let raw_body = lines.join("\n");
    let target_hint = extract_next_version_hint(&raw_body);
    let entry = build_release_entry(
        "Unreleased".to_string(),
        target_hint.map(|v| format!("Target v{v}")),
        &raw_body,
    );

    if entry.summary.is_none() && entry.sections.is_empty() && entry.notes.is_empty() {
        None
    } else {
        Some(entry)
    }
}

fn build_release_entry(version: String, date: Option<String>, raw_body: &str) -> ReleaseEntry {
    let cleaned = strip_html_comments(raw_body);
    let notes = cleaned.trim().to_string();
    let (summary, sections) = parse_release_body(&notes);

    ReleaseEntry {
        version,
        date,
        notes,
        summary,
        sections,
    }
}

fn strip_html_comments(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let after_start = &rest[start + 4..];
        if let Some(end) = after_start.find("-->") {
            rest = &after_start[end + 3..];
        } else {
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

fn extract_next_version_hint(raw_body: &str) -> Option<String> {
    let mut rest = raw_body;
    while let Some(start) = rest.find("<!--") {
        let after_start = &rest[start + 4..];
        let end = after_start.find("-->")?;
        let comment = after_start[..end].trim();
        let lower = comment.to_ascii_lowercase();
        if let Some(after_key) = lower.strip_prefix("next-version:") {
            let offset = comment.len() - after_key.len();
            let raw_ver = comment[offset..].trim().trim_start_matches(['v', 'V']);
            if is_basic_semver(raw_ver) {
                return Some(raw_ver.to_string());
            }
        }
        rest = &after_start[end + 3..];
    }
    None
}

fn is_basic_semver(s: &str) -> bool {
    let mut parts = s.split('.');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(a), Some(b), Some(c), None) => {
            !a.is_empty()
                && !b.is_empty()
                && !c.is_empty()
                && a.bytes().all(|ch| ch.is_ascii_digit())
                && b.bytes().all(|ch| ch.is_ascii_digit())
                && c.bytes().all(|ch| ch.is_ascii_digit())
        }
        _ => false,
    }
}

fn parse_release_body(notes: &str) -> (Option<String>, Vec<ChangelogSection>) {
    let mut summary_lines: Vec<String> = Vec::new();
    let mut sections: Vec<ChangelogSection> = Vec::new();
    let mut current_category: Option<String> = None;
    let mut current_items: Vec<ChangelogItem> = Vec::new();

    for line in notes.lines() {
        let trimmed = line.trim();
        if let Some(cat_raw) = trimmed.strip_prefix("### ") {
            if let Some(cat) = current_category.take() {
                if !current_items.is_empty() {
                    sections.push(ChangelogSection {
                        category: cat,
                        items: std::mem::take(&mut current_items),
                    });
                }
            }
            let cat_clean = cat_raw.trim();
            if !cat_clean.is_empty() {
                current_category = Some(cat_clean.to_string());
            }
        } else if let Some(bullet_raw) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            if current_category.is_none() {
                current_category = Some("Changes".to_string());
            }
            let bullet = bullet_raw.trim();
            if !bullet.is_empty() {
                current_items.push(parse_changelog_item(bullet));
            }
        } else if current_category.is_none() {
            if !trimmed.is_empty() {
                summary_lines.push(trimmed.to_string());
            } else if !summary_lines.is_empty() && summary_lines.last().is_some_and(|l| !l.is_empty())
            {
                summary_lines.push(String::new());
            }
        } else if !trimmed.is_empty()
            && (line.starts_with("  ") || line.starts_with('\t'))
            && !current_items.is_empty()
        {
            if let Some(last) = current_items.last_mut() {
                let combined = format!("{} {}", last.raw, trimmed);
                *last = parse_changelog_item(&combined);
            }
        }
    }

    if let Some(cat) = current_category.take() {
        if !current_items.is_empty() {
            sections.push(ChangelogSection {
                category: cat,
                items: current_items,
            });
        }
    }

    let summary_joined = summary_lines.join("\n").trim().to_string();
    let summary = if summary_joined.is_empty() {
        None
    } else {
        Some(summary_joined)
    };

    (summary, sections)
}

fn parse_changelog_item(raw_bullet: &str) -> ChangelogItem {
    let raw = raw_bullet.trim().to_string();
    let mut rest = raw.as_str();
    let mut scope: Option<String> = None;

    if let Some(after_open) = rest.strip_prefix("**") {
        if let Some(close_idx) = after_open.find("**") {
            let candidate = after_open[..close_idx].trim();
            let after_close = &after_open[close_idx + 2..];
            let trimmed_after = after_close.trim_start();
            let separator_len = if trimmed_after.starts_with(':') {
                Some(1)
            } else if trimmed_after.starts_with("—") {
                Some("—".len())
            } else if trimmed_after.starts_with("–") {
                Some("–".len())
            } else if trimmed_after.starts_with("- ") {
                Some(1)
            } else {
                None
            };

            if let Some(sep_len) = separator_len {
                if !candidate.is_empty() && !candidate.contains('\n') && candidate.len() <= 40 {
                    scope = Some(candidate.to_string());
                    rest = trimmed_after[sep_len..].trim_start();
                }
            }
        }
    }

    let (without_sha, commit) = strip_trailing_commit_sha(rest);
    let refs = extract_issue_refs(without_sha);
    let description = strip_trailing_ref_groups(without_sha).trim().to_string();

    ChangelogItem {
        scope,
        description: if description.is_empty() {
            raw.clone()
        } else {
            description
        },
        refs,
        commit,
        raw,
    }
}

fn strip_trailing_commit_sha(text: &str) -> (&str, Option<String>) {
    let trimmed = text.trim_end();
    if let Some(without_paren) = trimmed.strip_suffix(')') {
        if let Some(open_idx) = without_paren.rfind('(') {
            let inside = without_paren[open_idx + 1..].trim();
            let sha = inside.strip_prefix('`').and_then(|s| s.strip_suffix('`'));
            if let Some(sha_str) = sha {
                if (7..=40).contains(&sha_str.len())
                    && sha_str.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    return (without_paren[..open_idx].trim_end(), Some(sha_str.to_string()));
                }
            }
        }
    }
    (trimmed, None)
}

fn strip_trailing_ref_groups(mut text: &str) -> &str {
    loop {
        let trimmed = text.trim_end();
        let Some(without_paren) = trimmed.strip_suffix(')') else {
            return trimmed;
        };
        let Some(open_idx) = without_paren.rfind('(') else {
            return trimmed;
        };
        let inside = without_paren[open_idx + 1..].trim();
        if !inside.is_empty() && is_pure_ref_list(inside) {
            text = &without_paren[..open_idx];
            continue;
        }
        return trimmed;
    }
}

fn is_pure_ref_list(inside: &str) -> bool {
    let mut saw_ref = false;
    for part in inside.split(',') {
        let token = part.trim();
        if let Some(digits) = token.strip_prefix('#') {
            if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
                saw_ref = true;
                continue;
            }
        }
        return false;
    }
    saw_ref
}

fn extract_issue_refs(text: &str) -> Vec<String> {
    let mut refs = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;
    let mut in_code = false;

    while i < bytes.len() {
        if bytes[i] == b'`' {
            in_code = !in_code;
            i += 1;
            continue;
        }
        if !in_code && bytes[i] == b'#' {
            let prev_ok = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
            if prev_ok {
                let mut j = i + 1;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if j > i + 1 {
                    let tag = text[i..j].to_string();
                    if !refs.contains(&tag) {
                        refs.push(tag);
                    }
                    i = j;
                    continue;
                }
            }
        }
        i += 1;
    }

    refs
}

fn parse_release_heading(heading: &str) -> Option<(String, Option<String>)> {
    if heading.is_empty() {
        return None;
    }

    // Handle bracketed version headings: `[0.1.0] - 2026-11-21` or `[0.1.0](url) (2026-11-21)`
    let (raw_version, remainder) = if let Some(after_open) = heading.strip_prefix('[') {
        let close_idx = after_open.find(']')?;
        let ver = &after_open[..close_idx];
        let mut rem = after_open[close_idx + 1..].trim();
        // Skip optional markdown link target `(https://...)` immediately following `[version]`
        if rem.starts_with('(') {
            if let Some(end_paren) = rem.find(')') {
                let inside = &rem[1..end_paren];
                if inside.contains("://") || inside.starts_with('/') || inside.starts_with('#') {
                    rem = rem[end_paren + 1..].trim();
                }
            }
        }
        (ver, rem)
    } else {
        let mut parts = heading.splitn(2, char::is_whitespace);
        let ver = parts.next()?;
        let rem = parts.next().unwrap_or("").trim();
        (ver, rem)
    };

    let clean_version = raw_version
        .trim()
        .trim_start_matches(['v', 'V'])
        .trim()
        .to_string();

    if clean_version.is_empty() {
        return None;
    }

    let date = extract_date(remainder);
    Some((clean_version, date))
}

fn extract_date(remainder: &str) -> Option<String> {
    let trimmed = remainder
        .trim()
        .trim_start_matches(['-', '–', '—', ':'])
        .trim();
    if trimmed.is_empty() {
        return None;
    }

    let candidate = trimmed
        .trim_start_matches('(')
        .trim_end_matches(')')
        .trim();

    if candidate.is_empty() {
        None
    } else {
        Some(candidate.to_string())
    }
}
