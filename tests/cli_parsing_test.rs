use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use clap::Parser;
use reqwest::Method;
use rusty_loader::auth::{AuthBodyMode, AuthScope, TokenInjection};
use rusty_loader::cli::{
    parse_duration, parse_header, parse_timeout, Cli, CliAuthScope, CliOpenApiMode, HttpMethod,
};
use rusty_loader::config::{auth_input_from_cli, BenchmarkConfig, ConfigError, GuiConfig};
use rusty_loader::scenario::{parse_scenario_json, ExtractorSource, StepLifecyclePhase};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::process::Command;
use tempfile::NamedTempFile;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[test]
fn test_default_values() {
    let cli = Cli::try_parse_from(["rusty-loader", "--url", "https://api.example.com/v1/ping"])
        .expect("CLI should parse with only --url");

    assert_eq!(cli.url, "https://api.example.com/v1/ping");
    assert_eq!(cli.concurrency, 50);
    assert_eq!(cli.duration, Duration::from_secs(30));
    assert_eq!(cli.method, HttpMethod::Get);
    assert!(cli.headers.is_empty());
    assert!(cli.body.is_none());
    assert_eq!(cli.timeout, Duration::from_millis(5000));
    assert_eq!(cli.ramp_up, Duration::ZERO);
    assert!(cli.output_json.is_none());

    let config = BenchmarkConfig::from_cli(cli).expect("Default CLI should produce valid config");
    assert_eq!(config.url.as_str(), "https://api.example.com/v1/ping");
    assert_eq!(config.concurrency, 50);
    assert_eq!(config.duration, Duration::from_secs(30));
    assert_eq!(config.method, Method::GET);
    assert!(config.headers.is_empty());
    assert!(config.body.is_none());
    assert_eq!(config.timeout, Duration::from_millis(5000));
    assert_eq!(config.ramp_up, Duration::ZERO);
    assert!(config.output_json.is_none());
}

#[test]
fn test_duration_formats() {
    assert_eq!(parse_duration("30s").unwrap(), Duration::from_secs(30));
    assert_eq!(parse_duration("2m").unwrap(), Duration::from_secs(120));
    assert_eq!(parse_duration("500ms").unwrap(), Duration::from_millis(500));
    assert_eq!(parse_duration("1000ms").unwrap(), Duration::from_secs(1));
    assert_eq!(parse_duration("1h").unwrap(), Duration::from_secs(3600));
    assert_eq!(parse_duration("60").unwrap(), Duration::from_secs(60));
    assert_eq!(parse_duration("0s").unwrap(), Duration::ZERO);

    assert!(parse_duration("").is_err());
    assert!(parse_duration("abc").is_err());
    assert!(parse_duration("-10s").is_err());
    assert!(parse_duration("ms").is_err());
}

#[test]
fn test_timeout_formats() {
    // Raw integer for --timeout is interpreted as milliseconds
    assert_eq!(parse_timeout("2000").unwrap(), Duration::from_millis(2000));
    assert_eq!(
        parse_timeout("5000ms").unwrap(),
        Duration::from_millis(5000)
    );
    assert_eq!(parse_timeout("2s").unwrap(), Duration::from_secs(2));
    assert_eq!(parse_timeout("1m").unwrap(), Duration::from_secs(60));

    let cli = Cli::try_parse_from([
        "api-load-tester",
        "--url",
        "https://api.example.com/v1/ping",
        "--concurrency",
        "250",
        "--duration",
        "60s",
        "--timeout",
        "2000",
    ])
    .expect("CLI should parse raw integer timeout in ms");

    assert_eq!(cli.timeout, Duration::from_millis(2000));
    assert_eq!(cli.duration, Duration::from_secs(60));
}

#[test]
fn test_http_methods() {
    for (flag, expected_method) in [
        ("GET", Method::GET),
        ("POST", Method::POST),
        ("PUT", Method::PUT),
        ("DELETE", Method::DELETE),
        ("PATCH", Method::PATCH),
        ("HEAD", Method::HEAD),
        ("post", Method::POST),
    ] {
        let cli = Cli::try_parse_from([
            "rusty-loader",
            "-u",
            "https://api.example.com/v1/resource",
            "-m",
            flag,
        ])
        .unwrap_or_else(|e| panic!("failed to parse method {flag}: {e}"));

        let config = BenchmarkConfig::from_cli(cli).unwrap();
        assert_eq!(config.method, expected_method);
    }

    let invalid = Cli::try_parse_from([
        "rusty-loader",
        "-u",
        "https://api.example.com/v1/resource",
        "-m",
        "INVALID_METHOD",
    ]);
    assert!(invalid.is_err());
}

#[test]
fn test_repeatable_headers_parsing() {
    let cli = Cli::try_parse_from([
        "rusty-loader",
        "-u",
        "https://api.example.com/v1/query",
        "-H",
        "Authorization: Bearer token123",
        "-H",
        "Content-Type: application/json",
        "-H",
        "X-Custom-Header: value:with:colons",
    ])
    .expect("CLI should parse multiple -H flags");

    assert_eq!(cli.headers.len(), 3);

    let config = BenchmarkConfig::from_cli(cli).expect("Headers should validate cleanly");
    assert_eq!(
        config
            .headers
            .get("authorization")
            .unwrap()
            .to_str()
            .unwrap(),
        "Bearer token123"
    );
    assert_eq!(
        config
            .headers
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap(),
        "application/json"
    );
    assert_eq!(
        config
            .headers
            .get("x-custom-header")
            .unwrap()
            .to_str()
            .unwrap(),
        "value:with:colons"
    );
}

#[test]
fn test_malformed_headers_rejected() {
    assert!(parse_header("MissingColonHeader").is_err());
    assert!(parse_header(": value_without_key").is_err());

    let cli = Cli::try_parse_from([
        "rusty-loader",
        "-u",
        "https://api.example.com/v1/query",
        "-H",
        "MalformedHeaderWithoutColon",
    ])
    .unwrap();

    let err = BenchmarkConfig::from_cli(cli).unwrap_err();
    assert!(matches!(err, ConfigError::InvalidHeader(_)));
}

#[test]
fn test_body_inline_vs_file_resolution() {
    // 1. Inline raw string body
    let cli_inline = Cli::try_parse_from([
        "rusty-loader",
        "-u",
        "https://api.example.com/v1/query",
        "-m",
        "POST",
        "-b",
        r#"{"query":"active_records","limit":50}"#,
    ])
    .unwrap();

    let config_inline = BenchmarkConfig::from_cli(cli_inline).unwrap();
    assert_eq!(
        config_inline.body.as_deref(),
        Some(r#"{"query":"active_records","limit":50}"#)
    );
    assert_eq!(
        config_inline.body_bytes(),
        Some(br#"{"query":"active_records","limit":50}"#.as_slice())
    );

    // 2. File body prefixed with '@'
    let mut temp_file = NamedTempFile::new().expect("failed to create temp file");
    let file_payload = r#"{"from_file": true, "items": [1, 2, 3]}"#;
    write!(temp_file, "{file_payload}").expect("failed to write temp payload");

    let at_arg = format!("@{}", temp_file.path().display());
    let cli_file = Cli::try_parse_from([
        "rusty-loader",
        "-u",
        "https://api.example.com/v1/query",
        "-m",
        "POST",
        "-b",
        &at_arg,
    ])
    .unwrap();

    let config_file = BenchmarkConfig::from_cli(cli_file).unwrap();
    assert_eq!(config_file.body.as_deref(), Some(file_payload));

    // 3. Missing file error rejection
    let cli_missing = Cli::try_parse_from([
        "rusty-loader",
        "-u",
        "https://api.example.com/v1/query",
        "-b",
        "@/nonexistent/path/to/payload_12345.json",
    ])
    .unwrap();

    let err = BenchmarkConfig::from_cli(cli_missing).unwrap_err();
    assert!(matches!(err, ConfigError::BodyFileReadError { .. }));
}

#[test]
fn test_invalid_url_rejection() {
    // Unparseable URL
    let cli_bad_url = Cli::try_parse_from(["rusty-loader", "-u", "not a valid url"]).unwrap();
    let err = BenchmarkConfig::from_cli(cli_bad_url).unwrap_err();
    assert!(matches!(err, ConfigError::InvalidUrl { .. }));

    // Unsupported scheme
    let cli_ftp = Cli::try_parse_from(["rusty-loader", "-u", "ftp://files.example.com/test"]).unwrap();
    let err_ftp = BenchmarkConfig::from_cli(cli_ftp).unwrap_err();
    assert!(matches!(err_ftp, ConfigError::UnsupportedScheme { .. }));
}

#[test]
fn test_ramp_up_and_bounds_validation() {
    // Valid: ramp_up (10s) <= duration (120s), plus output-json
    let cli_valid = Cli::try_parse_from([
        "api-load-tester",
        "--url",
        "https://api.example.com/v1/query",
        "--method",
        "POST",
        "--concurrency",
        "250",
        "--ramp-up",
        "10",
        "--duration",
        "120s",
        "--output-json",
        "report.json",
    ])
    .unwrap();

    let config = BenchmarkConfig::from_cli(cli_valid).unwrap();
    assert_eq!(config.ramp_up, Duration::from_secs(10));
    assert_eq!(config.duration, Duration::from_secs(120));
    assert_eq!(config.output_json, Some(PathBuf::from("report.json")));

    // Invalid: ramp_up (60s) > duration (30s)
    let cli_exceed = Cli::try_parse_from([
        "rusty-loader",
        "--url",
        "https://api.example.com/v1/ping",
        "--duration",
        "30s",
        "--ramp-up",
        "60s",
    ])
    .unwrap();

    let err = BenchmarkConfig::from_cli(cli_exceed).unwrap_err();
    assert!(matches!(err, ConfigError::RampUpExceedsDuration { .. }));

    // Invalid: concurrency == 0
    let cli_zero_conc = Cli::try_parse_from([
        "rusty-loader",
        "--url",
        "https://api.example.com/v1/ping",
        "--concurrency",
        "0",
    ])
    .unwrap();
    assert!(matches!(
        BenchmarkConfig::from_cli(cli_zero_conc).unwrap_err(),
        ConfigError::InvalidConcurrency(0)
    ));

    // Invalid: duration == 0
    let cli_zero_dur = Cli::try_parse_from([
        "rusty-loader",
        "--url",
        "https://api.example.com/v1/ping",
        "--duration",
        "0s",
    ])
    .unwrap();
    assert!(matches!(
        BenchmarkConfig::from_cli(cli_zero_dur).unwrap_err(),
        ConfigError::InvalidDuration
    ));
}

#[test]
fn test_gui_cli_flags_defaults_and_validation() {
    // 1. Default GUI configuration when --gui flags are omitted
    let cli_default =
        Cli::try_parse_from(["rusty-loader", "--url", "https://api.example.com/v1/ping"])
            .expect("CLI should parse without GUI flags");
    let default_gui = cli_default
        .gui_config()
        .expect("default GUI config should validate");
    assert!(!default_gui.enabled);
    assert_eq!(default_gui.port, 8080);
    assert_eq!(default_gui.bind_addr, IpAddr::V4(Ipv4Addr::LOCALHOST));
    assert_eq!(
        default_gui.socket_addr(),
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080)
    );
    assert!(!default_gui.open_browser);
    assert!(!default_gui.keep_alive);

    // 2. Explicit GUI flags including ephemeral port 0 and IPv6 loopback
    let cli_custom = Cli::try_parse_from([
        "rusty-loader",
        "--url",
        "https://api.example.com/v1/ping",
        "--gui",
        "--gui-port",
        "0",
        "--gui-bind",
        "::1",
        "--gui-open",
        "--gui-keep-alive",
    ])
    .expect("CLI should parse custom GUI flags");

    let custom_gui = GuiConfig::from_cli(&cli_custom).expect("custom GUI config should validate");
    assert!(custom_gui.enabled);
    assert_eq!(custom_gui.port, 0);
    assert_eq!(custom_gui.bind_addr, IpAddr::V6(Ipv6Addr::LOCALHOST));
    assert!(custom_gui.open_browser);
    assert!(custom_gui.keep_alive);
    BenchmarkConfig::from_cli(cli_custom).expect("BenchmarkConfig should accept valid GUI flags");

    // 3. Invalid --gui-bind IP address should be rejected
    let cli_bad_bind = Cli::try_parse_from([
        "rusty-loader",
        "--url",
        "https://api.example.com/v1/ping",
        "--gui",
        "--gui-bind",
        "not-an-ip-address",
    ])
    .unwrap();
    let err = BenchmarkConfig::from_cli(cli_bad_bind).unwrap_err();
    assert!(matches!(err, ConfigError::InvalidGuiBindAddress { .. }));
}

#[test]
fn test_changelog_cli_flag_without_url() {
    let cli = Cli::try_parse_from(["rusty-loader", "--changelog"])
        .expect("--changelog should parse without requiring --url");
    assert!(cli.changelog);
    assert_eq!(cli.url, "");

    // Without --changelog, --desktop, or --ui-serve, omitting --url must still fail clap validation
    let missing_url = Cli::try_parse_from(["rusty-loader"]);
    assert!(
        missing_url.is_err(),
        "omitting --url and interactive mode flags must be rejected"
    );
}

#[test]
fn test_desktop_and_ui_serve_flags_without_url() {
    let desktop = Cli::try_parse_from(["rusty-loader", "--desktop"])
        .expect("--desktop should parse without --url");
    assert!(desktop.desktop);
    assert!(!desktop.ui_serve);

    let ui_alias = Cli::try_parse_from(["rusty-loader", "--ui"])
        .expect("--ui alias should parse without --url");
    assert!(ui_alias.desktop);

    let ui_serve = Cli::try_parse_from(["rusty-loader", "--ui-serve", "--gui-port", "0"])
        .expect("--ui-serve should parse without --url");
    assert!(ui_serve.ui_serve);
    assert_eq!(ui_serve.gui_port, 0);
}

#[test]
fn test_csv_and_pdf_output_flags_parsing() {
    let cli = Cli::try_parse_from([
        "rusty-loader",
        "--url",
        "https://api.example.com/v1/ping",
        "--output-json",
        "artifacts/report.json",
        "--output-csv",
        "artifacts/report.csv",
        "--output-pdf",
        "artifacts/report.pdf",
    ])
    .expect("CLI should accept --output-csv and --output-pdf");

    let config = BenchmarkConfig::from_cli(cli).expect("config should validate");
    assert_eq!(
        config.output_json,
        Some(PathBuf::from("artifacts/report.json"))
    );
    assert_eq!(
        config.output_csv,
        Some(PathBuf::from("artifacts/report.csv"))
    );
    assert_eq!(
        config.output_pdf,
        Some(PathBuf::from("artifacts/report.pdf"))
    );
}

#[test]
fn test_auth_cli_flags_parsing_and_config_conversion() {
    let cli = Cli::try_parse_from([
        "rusty-loader",
        "--url",
        "https://api.example.com/v1/orders",
        "--auth-url",
        "https://auth.example.com/oauth/token",
        "--auth-method",
        "post",
        "--auth-header",
        "Accept: application/json",
        "--auth-form",
        "grant_type=client_credentials",
        "--auth-form",
        "client_secret=cli-form-secret",
        "--auth-json-path",
        "$.data.token",
        "--auth-expires-in-path",
        "$.data.expires_in",
        "--auth-scope",
        "per-vu",
        "--auth-header-name",
        "X-Auth-Token",
        "--auth-prefix",
        "Token ",
    ])
    .expect("CLI should parse --auth-* flags");

    assert_eq!(
        cli.auth_url.as_deref(),
        Some("https://auth.example.com/oauth/token")
    );
    assert_eq!(cli.auth_method, HttpMethod::Post);
    assert_eq!(cli.auth_scope, CliAuthScope::PerVu);

    let auth = auth_input_from_cli(&cli)
        .expect("auth flags should parse")
        .expect("auth config populated from CLI");
    assert!(auth.enabled);
    assert_eq!(auth.url, "https://auth.example.com/oauth/token");
    assert_eq!(auth.body_mode, AuthBodyMode::FormUrlEncoded);
    assert_eq!(auth.form_fields.len(), 2);
    assert!(!auth.form_fields[0].sensitive);
    assert!(auth.form_fields[1].sensitive);
    assert_eq!(
        auth.token_source,
        ExtractorSource::JsonPath {
            path: "$.data.token".to_string()
        }
    );
    assert_eq!(
        auth.expiry.expires_in_path.as_deref(),
        Some("$.data.expires_in")
    );
    assert_eq!(auth.scope, AuthScope::PerVu);
    assert_eq!(
        auth.injection,
        TokenInjection::CustomHeader {
            header_name: "X-Auth-Token".to_string(),
            prefix: "Token ".to_string(),
        }
    );

    BenchmarkConfig::from_cli(cli).expect("CLI auth config should compile cleanly");
}

#[test]
fn test_auth_cli_body_file_and_bare_scenario_normalization() {
    let mut temp_file = NamedTempFile::new().expect("temp auth body file");
    write!(temp_file, r#"{{"api_key":"file-secret-key"}}"#).expect("write auth body");
    let body_arg = format!("@{}", temp_file.path().display());

    let cli = Cli::try_parse_from([
        "rusty-loader",
        "--url",
        "https://api.example.com/v1/items",
        "--auth-url",
        "/oauth/token",
        "--auth-body",
        &body_arg,
    ])
    .expect("CLI should parse --auth-body @file");

    let cfg = BenchmarkConfig::from_cli(cli).expect("auth @file config should validate");
    let compiled_auth = cfg.auth.expect("compiled auth should exist");
    assert_eq!(compiled_auth.scope, AuthScope::RunShared);

    // Bare scenario JSON with auth + setup_steps normalizes into BenchmarkConfigInput
    let bare_json = r#"{
        "name": "Bare Auth Scenario",
        "base_url": "https://api.example.com",
        "auth": {
            "enabled": true,
            "method": "POST",
            "url": "/oauth/token",
            "body_mode": "raw_json",
            "body": "{\"grant_type\":\"client_credentials\"}"
        },
        "setup_steps": [
            {
                "id": "seed",
                "name": "Seed Project",
                "method": "POST",
                "url": "/v1/projects"
            },
            {
                "id": "vu_seed",
                "name": "VU Session",
                "phase": "vu_setup",
                "method": "POST",
                "url": "/v1/sessions"
            }
        ],
        "steps": [
            {
                "id": "work",
                "name": "Work",
                "method": "GET",
                "url": "/v1/work"
            }
        ]
    }"#;

    let parsed = parse_scenario_json(bare_json).expect("bare scenario with auth+setup parses");
    assert!(parsed.auth.as_ref().is_some_and(|a| a.enabled));
    assert_eq!(parsed.setup_steps.len(), 2);
    assert_eq!(parsed.setup_steps[0].phase, StepLifecyclePhase::RunSetup);
    assert_eq!(parsed.setup_steps[1].phase, StepLifecyclePhase::VuSetup);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_single_request_cli_review_and_dry_run_with_auth() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "access_token": "single-cli-secret-token-xyz",
            "expires_in": 600
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/orders"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(&server)
        .await;

    let target_url = format!("{}/v1/orders", server.uri());
    let auth_url = format!("{}/oauth/token", server.uri());

    let review_out = Command::new(env!("CARGO_BIN_EXE_rusty-loader"))
        .args([
            "--url",
            &target_url,
            "--auth-url",
            &auth_url,
            "--auth-form",
            "grant_type=client_credentials",
            "--auth-form",
            "client_secret=super-cli-secret",
            "--review",
        ])
        .output()
        .expect("run single-request --review");
    assert!(
        review_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&review_out.stderr)
    );
    let review_stdout = String::from_utf8_lossy(&review_out.stdout);
    assert!(review_stdout.contains("VALID"));

    let dry_out = Command::new(env!("CARGO_BIN_EXE_rusty-loader"))
        .args([
            "--url",
            &target_url,
            "--auth-url",
            &auth_url,
            "--auth-form",
            "grant_type=client_credentials",
            "--auth-form",
            "client_secret=super-cli-secret",
            "--dry-run",
        ])
        .output()
        .expect("run single-request --dry-run");
    assert!(
        dry_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&dry_out.stderr)
    );
    let dry_stdout = String::from_utf8_lossy(&dry_out.stdout);
    assert!(dry_stdout.contains("1-VU Dry-Run Trace (COMPLETED)"));
    assert!(!dry_stdout.contains("single-cli-secret-token-xyz"));
    assert!(!dry_stdout.contains("super-cli-secret"));
}

#[test]
fn test_openapi_cli_flags_and_scenario_conflict() {
    let cli = Cli::try_parse_from([
        "rusty-loader",
        "--openapi",
        "petstore.yaml",
        "--openapi-server",
        "https://staging.example.com/v1",
        "--openapi-op",
        "listPets",
        "--openapi-op",
        "POST:/pets",
        "--openapi-tag",
        "Pets",
        "--openapi-include-optional",
        "--openapi-mode",
        "sequence",
        "--export-scenario",
        "out.json",
    ])
    .expect("OpenAPI flags should parse");

    assert_eq!(cli.openapi, Some(PathBuf::from("petstore.yaml")));
    assert_eq!(
        cli.openapi_server.as_deref(),
        Some("https://staging.example.com/v1")
    );
    assert_eq!(cli.openapi_ops, vec!["listPets", "POST:/pets"]);
    assert_eq!(cli.openapi_tags, vec!["Pets"]);
    assert!(cli.openapi_include_optional);
    assert_eq!(cli.openapi_mode, CliOpenApiMode::Sequence);
    assert_eq!(cli.export_scenario, Some(PathBuf::from("out.json")));

    let conflict = Cli::try_parse_from([
        "rusty-loader",
        "--openapi",
        "spec.yaml",
        "--scenario",
        "flow.json",
    ]);
    assert!(conflict.is_err());
}

#[tokio::test]
async fn test_cli_openapi_export_review_and_dry_run_end_to_end() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/orders"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({ "id": "ord_100" })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/orders/ord_1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "id": "ord_1" })))
        .mount(&server)
        .await;

    let spec_yaml = format!(
        r#"
openapi: 3.0.3
info:
  title: E2E Orders
  version: 1.0.0
servers:
  - url: {}/v1
paths:
  /orders:
    post:
      operationId: createOrder
      requestBody:
        content:
          application/json:
            schema:
              type: object
              properties:
                sku:
                  type: string
                  example: sku_abc
      responses:
        "201":
          description: Created
  /orders/{{orderId}}:
    get:
      operationId: getOrder
      parameters:
        - name: orderId
          in: path
          required: true
          schema:
            type: string
            example: ord_1
      responses:
        "200":
          description: OK
"#,
        server.uri()
    );

    let mut spec_file = NamedTempFile::with_suffix(".yaml").unwrap();
    write!(spec_file, "{spec_yaml}").unwrap();

    let exported_file = NamedTempFile::with_suffix(".json").unwrap();
    let export_path = exported_file.path().to_path_buf();

    let export_review_out = Command::new(env!("CARGO_BIN_EXE_rusty-loader"))
        .args([
            "--openapi",
            spec_file.path().to_str().unwrap(),
            "--openapi-op",
            "createOrder",
            "--openapi-op",
            "getOrder",
            "--export-scenario",
            export_path.to_str().unwrap(),
            "--review",
        ])
        .output()
        .expect("run --openapi --export-scenario --review");
    assert!(
        export_review_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&export_review_out.stderr)
    );
    let review_stdout = String::from_utf8_lossy(&export_review_out.stdout);
    assert!(review_stdout.contains("VALID"));
    assert!(review_stdout.contains("createOrder"));

    let exported_raw = std::fs::read_to_string(&export_path).expect("exported scenario file exists");
    let parsed_cfg = parse_scenario_json(&exported_raw).expect("exported scenario JSON is valid");
    assert_eq!(parsed_cfg.scenario.as_ref().unwrap().steps.len(), 2);

    // Round-trip the exported scenario file through --scenario --dry-run
    let dry_out = Command::new(env!("CARGO_BIN_EXE_rusty-loader"))
        .args([
            "--scenario",
            export_path.to_str().unwrap(),
            "--dry-run",
        ])
        .output()
        .expect("run --scenario --dry-run on exported OpenAPI scenario");
    assert!(
        dry_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&dry_out.stderr)
    );
    let dry_stdout = String::from_utf8_lossy(&dry_out.stdout);
    assert!(dry_stdout.contains("1-VU Dry-Run Trace (COMPLETED)"));
}

#[test]
fn test_preflight_cli_flags_parsing_and_conflict() {
    let single = Cli::try_parse_from([
        "rusty-loader",
        "--url",
        "https://api.example.com/v1/ping",
        "--test-event",
        "single_target",
    ])
    .expect("--test-event should parse");
    assert_eq!(single.test_event.as_deref(), Some("single_target"));
    assert!(!single.preflight_async);

    let async_cli = Cli::try_parse_from([
        "rusty-loader",
        "--url",
        "https://api.example.com/v1/ping",
        "--preflight-async",
    ])
    .expect("--preflight-async should parse");
    assert!(async_cli.preflight_async);
    assert!(async_cli.test_event.is_none());

    let conflict = Cli::try_parse_from([
        "rusty-loader",
        "--url",
        "https://api.example.com/v1/ping",
        "--test-event",
        "auth",
        "--preflight-async",
    ]);
    assert!(
        conflict.is_err(),
        "--test-event and --preflight-async must conflict"
    );
}
