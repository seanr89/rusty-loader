use std::process::Command;

use rusty_loader::changelog::{
    about_payload, changelog_payload, full_changelog, latest_release_notes, parse_changelog_str,
    parse_unreleased_str, parsed_changelog, unreleased_notes, APP_NAME, APP_VERSION,
};

fn is_valid_iso_date(date: &str) -> bool {
    let bytes = date.as_bytes();
    bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[0..4].iter().all(|b| b.is_ascii_digit())
        && bytes[5..7].iter().all(|b| b.is_ascii_digit())
        && bytes[8..10].iter().all(|b| b.is_ascii_digit())
}

#[test]
fn test_embedded_changelog_and_latest_release_notes() {
    let raw = full_changelog();
    assert!(raw.contains("# Changelog"));
    assert!(raw.contains(&format!("## [{APP_VERSION}]")));

    let releases = parsed_changelog();
    assert!(
        !releases.is_empty(),
        "embedded CHANGELOG.md must contain at least one release entry"
    );

    let latest = latest_release_notes().expect("latest_release_notes should return Some");
    assert_eq!(latest.version, APP_VERSION);
    let date = latest
        .date
        .as_deref()
        .expect("latest release entry must include an ISO YYYY-MM-DD release date");
    assert!(
        is_valid_iso_date(date),
        "latest release date '{date}' must match YYYY-MM-DD"
    );
    assert!(
        !latest.sections.is_empty(),
        "latest release entry must parse into structured sections"
    );
    assert!(latest.notes.contains("### Features"));

    let about = about_payload();
    assert_eq!(APP_NAME, "Rusty Loader");
    assert_eq!(about.name, APP_NAME);
    assert_eq!(about.version, APP_VERSION);
    assert_eq!(about.release_count, releases.len());
    assert!(!about.os.is_empty());
    assert!(!about.arch.is_empty());
    let expected_latest = releases
        .iter()
        .find(|entry| entry.version == APP_VERSION)
        .cloned()
        .unwrap_or_else(|| latest.clone());
    assert_eq!(about.latest_change, Some(expected_latest));

    let payload = changelog_payload();
    assert_eq!(payload.current_version, APP_VERSION);
    assert_eq!(payload.raw_markdown, raw);
    assert_eq!(payload.releases, releases);
    assert_eq!(payload.unreleased, unreleased_notes());
}

#[test]
fn test_parse_changelog_str_multiple_formats_and_unreleased() {
    let sample = r#"# Changelog

All notable changes to this project will be documented in this file.

## [Unreleased]

<!-- next-version: 1.0.0 -->
<!-- comment-only check -->
Major milestone release summary.

### Features
- **gui**: Work in progress feature with `inline_code` (#21, #22) (`abc1234`)

## [0.3.0](https://github.com/seanr89/rusty-loader/compare/v0.2.1...v0.3.0) (2026-12-01)

Summary line for 0.3.0.

### Features
- **engine**: Added distributed worker coordination (#15) (`deadbee`)
* Added live HDR percentile streaming (#18)

### Bug Fixes
- Fixed connection drain timeout edge case

## [v0.2.1] - 2026-11-25

### Bug Fixes
- Resolved header redaction case sensitivity

## 0.2.0 - 2026-11-22

### Features
- Initial GUI dashboard release
"#;

    let entries = parse_changelog_str(sample);
    assert_eq!(entries.len(), 3);

    assert_eq!(entries[0].version, "0.3.0");
    assert_eq!(entries[0].date.as_deref(), Some("2026-12-01"));
    assert_eq!(entries[0].summary.as_deref(), Some("Summary line for 0.3.0."));
    assert_eq!(entries[0].sections.len(), 2);
    assert_eq!(entries[0].sections[0].category, "Features");
    assert_eq!(entries[0].sections[0].items.len(), 2);
    assert_eq!(entries[0].sections[0].items[0].scope.as_deref(), Some("engine"));
    assert_eq!(
        entries[0].sections[0].items[0].description,
        "Added distributed worker coordination"
    );
    assert_eq!(entries[0].sections[0].items[0].refs, vec!["#15"]);
    assert_eq!(
        entries[0].sections[0].items[0].commit.as_deref(),
        Some("deadbee")
    );
    assert!(entries[0].notes.contains("distributed worker coordination"));
    assert!(entries[0].notes.contains("### Bug Fixes"));

    assert_eq!(entries[1].version, "0.2.1");
    assert_eq!(entries[1].date.as_deref(), Some("2026-11-25"));
    assert!(entries[1]
        .notes
        .contains("Resolved header redaction case sensitivity"));

    assert_eq!(entries[2].version, "0.2.0");
    assert_eq!(entries[2].date.as_deref(), Some("2026-11-22"));
    assert!(entries[2].notes.contains("Initial GUI dashboard release"));

    let unreleased = parse_unreleased_str(sample).expect("populated Unreleased should parse");
    assert_eq!(unreleased.version, "Unreleased");
    assert_eq!(unreleased.date.as_deref(), Some("Target v1.0.0"));
    assert_eq!(
        unreleased.summary.as_deref(),
        Some("Major milestone release summary.")
    );
    assert_eq!(unreleased.sections.len(), 1);
    assert_eq!(unreleased.sections[0].items[0].scope.as_deref(), Some("gui"));
    assert_eq!(
        unreleased.sections[0].items[0].description,
        "Work in progress feature with `inline_code`"
    );
    assert_eq!(unreleased.sections[0].items[0].refs, vec!["#21", "#22"]);
    assert_eq!(
        unreleased.sections[0].items[0].commit.as_deref(),
        Some("abc1234")
    );

    let comment_only_unreleased = r#"# Changelog

## [Unreleased]

<!-- Add user-facing release notes here. -->

## [0.2.0] - 2026-11-21

### Features
- Initial release
"#;
    assert!(
        parse_unreleased_str(comment_only_unreleased).is_none(),
        "comment-only Unreleased section must return None"
    );
}

#[test]
fn test_cli_binary_changelog_flag_outputs_embedded_changelog() {
    let bin = env!("CARGO_BIN_EXE_rusty-loader");
    let output = Command::new(bin)
        .arg("--changelog")
        .output()
        .expect("should execute rusty-loader --changelog");

    assert!(
        output.status.success(),
        "rusty-loader --changelog should exit 0 (stderr: {})",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("# Changelog"));
    assert!(stdout.contains(&format!("## [{APP_VERSION}]")));
    assert_eq!(stdout, full_changelog());
}
