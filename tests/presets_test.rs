use std::fs;
use std::path::PathBuf;

use rusty_loader::auth::{
    AuthBodyMode, AuthConfigInput, AuthFormField, AuthScope, AuthSource, StaticFileFormat,
    TokenExpiryPolicy, TokenInjection,
};
use rusty_loader::cli::HttpMethod;
use rusty_loader::config::{BenchmarkConfigInput, BodyMode, HeaderEntry};
use rusty_loader::presets::{
    format_cli_command, PresetStore, PresetUpsertRequest, MAX_RECENT_CONFIGS,
};
use rusty_loader::scenario::{
    ApiStepInput, ExtractorSource, ScenarioVariableInput, StepAssertionsInput, StepExtractorInput,
    StepFailurePolicy, StepLifecyclePhase,
};
use tempfile::TempDir;

fn sample_input(url: &str) -> BenchmarkConfigInput {
    BenchmarkConfigInput {
        url: url.to_string(),
        method: HttpMethod::Post,
        concurrency: 120,
        duration: "15s".to_string(),
        ramp_up: "2s".to_string(),
        timeout: "2500ms".to_string(),
        headers: vec![
            HeaderEntry {
                name: "Authorization".to_string(),
                value: "Bearer super-secret-token".to_string(),
                enabled: true,
            },
            HeaderEntry {
                name: "Content-Type".to_string(),
                value: "application/json".to_string(),
                enabled: true,
            },
        ],
        body_mode: BodyMode::Raw,
        body: Some(r#"{"ping":true}"#.to_string()),
        body_file: None,
        output_json: None,
        output_csv: None,
        output_pdf: None,
        ..Default::default()
    }
}

#[test]
fn test_preset_store_crud_persistence_and_permissions() {
    let dir = TempDir::new().expect("temp dir");
    let store = PresetStore::load_from_dir(dir.path().to_path_buf()).expect("load store");

    assert!(store.list().presets.is_empty());

    // Reject empty name
    let err = store
        .create(PresetUpsertRequest {
            name: "   ".to_string(),
            description: None,
            config: sample_input("https://api.example.com/v1/ping"),
        })
        .unwrap_err();
    assert!(err.to_string().contains("empty"));

    // Create
    let created = store
        .create(PresetUpsertRequest {
            name: "Prod Ping".to_string(),
            description: Some("Baseline check".to_string()),
            config: sample_input("https://api.example.com/v1/ping"),
        })
        .expect("create preset");
    assert_eq!(created.name, "Prod Ping");
    assert_eq!(created.description.as_deref(), Some("Baseline check"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(store.file_path())
            .expect("presets.json metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "presets.json must have 0600 permissions");
    }

    // Update
    let updated = store
        .update(
            &created.id,
            PresetUpsertRequest {
                name: "Prod Ping Updated".to_string(),
                description: None,
                config: sample_input("https://api.example.com/v2/ping"),
            },
        )
        .expect("update should succeed")
        .expect("preset should exist");
    assert_eq!(updated.name, "Prod Ping Updated");
    assert_eq!(updated.config.url, "https://api.example.com/v2/ping");

    // Reload from disk and verify persistence
    let reloaded = PresetStore::load_from_dir(dir.path().to_path_buf()).expect("reload store");
    let list = reloaded.list();
    assert_eq!(list.presets.len(), 1);
    assert_eq!(list.presets[0].id, created.id);
    assert_eq!(list.presets[0].name, "Prod Ping Updated");

    // Delete
    assert!(reloaded.delete(&created.id).expect("delete should succeed"));
    assert!(!reloaded
        .delete("nonexistent")
        .expect("missing delete returns false"));

    let reloaded_after_delete =
        PresetStore::load_from_dir(dir.path().to_path_buf()).expect("reload after delete");
    assert!(reloaded_after_delete.list().presets.is_empty());
}

#[test]
fn test_preset_store_recent_dedup_cap_and_corrupt_recovery() {
    let dir = TempDir::new().expect("temp dir");
    let corrupt_path = dir.path().join("presets.json");
    fs::write(&corrupt_path, "{not-valid-json").expect("write corrupt file");

    let store = PresetStore::load_from_dir(dir.path().to_path_buf())
        .expect("corrupt presets.json should recover gracefully");
    assert!(store.list().presets.is_empty());

    for i in 0..(MAX_RECENT_CONFIGS + 5) {
        let cfg = sample_input(&format!("https://api.example.com/v1/item/{i}"));
        store
            .record_recent(cfg, Some(format!("Preset {i}")))
            .expect("record recent");
    }

    // Re-record an older config and verify deduplication moves it to front without exceeding cap
    let repeat_cfg = sample_input("https://api.example.com/v1/item/10");
    store
        .record_recent(repeat_cfg.clone(), Some("Repeated".to_string()))
        .expect("record repeat");

    let list = store.list();
    assert_eq!(list.recent.len(), MAX_RECENT_CONFIGS);
    assert_eq!(list.recent[0].config, repeat_cfg);
    assert_eq!(list.recent[0].preset_name.as_deref(), Some("Repeated"));
}

#[test]
fn test_format_cli_command_redaction_and_file_body() {
    let mut cfg = sample_input("https://svc_user:pass123@api.example.com/v1/orders");
    cfg.body_mode = BodyMode::File;
    cfg.body = None;
    cfg.body_file = Some(PathBuf::from("fixtures/order payload.json"));
    cfg.output_json = Some(PathBuf::from("artifacts/report.json"));
    cfg.output_csv = Some(PathBuf::from("artifacts/report.csv"));
    cfg.output_pdf = Some(PathBuf::from("artifacts/report.pdf"));

    let redacted_cmd = format_cli_command(&cfg, true);
    assert!(!redacted_cmd.contains("super-secret-token"));
    assert!(!redacted_cmd.contains("pass123"));
    assert!(redacted_cmd.contains("Authorization: [REDACTED]"));
    assert!(redacted_cmd.contains("--method POST"));
    assert!(redacted_cmd.contains("--concurrency 120"));
    assert!(redacted_cmd.contains("--body '@fixtures/order payload.json'"));
    assert!(redacted_cmd.contains("--output-json artifacts/report.json"));
    assert!(redacted_cmd.contains("--output-csv artifacts/report.csv"));
    assert!(redacted_cmd.contains("--output-pdf artifacts/report.pdf"));

    let raw_cmd = format_cli_command(&cfg, false);
    assert!(raw_cmd.contains("super-secret-token"));
    assert!(raw_cmd.contains("pass123"));
}

#[test]
fn test_preset_store_delete_recent_clear_recent_and_redaction() {
    let dir = TempDir::new().expect("temp dir");
    let store = PresetStore::load_from_dir(dir.path().to_path_buf()).expect("load store");

    let secret_cfg = sample_input("https://svc_user:pass123@api.example.com/v1/orders");
    let preset = store
        .create(PresetUpsertRequest {
            name: "Secret Preset".to_string(),
            description: Some("Contains auth".to_string()),
            config: secret_cfg.clone(),
        })
        .expect("create preset");

    let recent_a = sample_input("https://svc_user:pass123@api.example.com/v1/recent-a");
    let recent_b = sample_input("https://api.example.com/v1/recent-b");
    store
        .record_recent(recent_a, Some(preset.name.clone()))
        .expect("record recent a");
    store
        .record_recent(recent_b.clone(), None)
        .expect("record recent b");

    // Redacted listing must mask sensitive headers and URL userinfo across presets and recents
    let redacted = store.list_redacted();
    assert_eq!(redacted.presets.len(), 1);
    assert_eq!(redacted.recent.len(), 2);
    assert!(!redacted.presets[0].config.url.contains("pass123"));
    assert_eq!(
        redacted.presets[0].config.headers[0].value,
        "[REDACTED]"
    );
    assert!(!redacted.recent[1].config.url.contains("pass123"));
    assert_eq!(
        redacted.recent[1].config.headers[0].value,
        "[REDACTED]"
    );

    // Raw list still preserves entries; delete_recent removes only the targeted recent config
    let list_before = store.list();
    let target_recent_id = list_before.recent[0].id.clone();
    assert!(!store
        .delete_recent("recent-nonexistent")
        .expect("missing recent delete returns false"));
    assert!(store
        .delete_recent(&target_recent_id)
        .expect("delete_recent should succeed"));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(store.file_path())
            .expect("presets.json metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "presets.json must maintain 0600 permissions");
    }

    let reloaded = PresetStore::load_from_dir(dir.path().to_path_buf()).expect("reload store");
    let after_del = reloaded.list();
    assert_eq!(after_del.presets.len(), 1);
    assert_eq!(after_del.recent.len(), 1);
    assert_ne!(after_del.recent[0].id, target_recent_id);

    // clear_recent removes all remaining recent entries while preserving SavedPresets
    assert_eq!(reloaded.clear_recent().expect("clear_recent"), 1);
    assert_eq!(
        reloaded
            .clear_recent()
            .expect("clear_recent on empty returns 0"),
        0
    );

    let reloaded_after_clear =
        PresetStore::load_from_dir(dir.path().to_path_buf()).expect("reload after clear");
    let after_clear = reloaded_after_clear.list();
    assert!(after_clear.recent.is_empty());
    assert_eq!(after_clear.presets.len(), 1);
    assert_eq!(after_clear.presets[0].id, preset.id);
}

#[test]
fn test_preset_store_and_cli_command_redact_auth_and_setup_secrets() {
    let dir = TempDir::new().expect("temp dir");
    let store = PresetStore::load_from_dir(dir.path().to_path_buf()).expect("load store");

    let mut cfg = sample_input("https://api.example.com/v1/orders");
    cfg.auth = Some(AuthConfigInput {
        enabled: true,
        source: AuthSource::HttpEndpoint,
        method: HttpMethod::Post,
        url: "https://svc:auth-url-pass@auth.example.com/oauth/token".to_string(),
        headers: vec![HeaderEntry {
            name: "X-Auth-Api-Key".to_string(),
            value: "secret-auth-header-key".to_string(),
            enabled: true,
        }],
        body_mode: AuthBodyMode::FormUrlEncoded,
        form_fields: vec![
            AuthFormField {
                key: "grant_type".to_string(),
                value: "client_credentials".to_string(),
                sensitive: false,
                enabled: true,
            },
            AuthFormField {
                key: "client_secret".to_string(),
                value: "super-secret-form-credential".to_string(),
                sensitive: true,
                enabled: true,
            },
        ],
        body: Some(r#"{"client_secret":"raw-json-auth-secret"}"#.to_string()),
        body_file: None,
        token_source: ExtractorSource::JsonPath {
            path: "$.access_token".to_string(),
        },
        variable_name: "access_token".to_string(),
        injection: TokenInjection::CustomHeader {
            header_name: "X-Custom-Auth".to_string(),
            prefix: "Bearer ".to_string(),
        },
        scope: AuthScope::PerVu,
        expiry: TokenExpiryPolicy::default(),
        timeout: None,
    });
    cfg.setup_steps = vec![ApiStepInput {
        id: "setup_1".to_string(),
        name: "Seed".to_string(),
        phase: StepLifecyclePhase::RunSetup,
        use_auth: true,
        enabled: true,
        method: HttpMethod::Post,
        url: "https://svc:setup-url-pass@api.example.com/v1/seed".to_string(),
        headers: vec![HeaderEntry {
            name: "Authorization".to_string(),
            value: "Bearer setup-header-secret".to_string(),
            enabled: true,
        }],
        body_mode: BodyMode::Raw,
        body: Some(r#"{"seed":true}"#.to_string()),
        body_file: None,
        timeout: None,
        think_time: None,
        extractors: vec![StepExtractorInput {
            name: "seed_id".to_string(),
            source: ExtractorSource::JsonPath {
                path: "$.id".to_string(),
            },
            required: true,
            sensitive: false,
            fallback: None,
        }],
        assertions: StepAssertionsInput::default(),
        on_failure: StepFailurePolicy::AbortIteration,
    }];
    cfg.scenario = Some(rusty_loader::scenario::ScenarioConfigInput {
        initial_variables: vec![ScenarioVariableInput {
            name: "api_secret".to_string(),
            value: "scenario-var-secret".to_string(),
            sensitive: true,
        }],
        ..Default::default()
    });

    store
        .create(PresetUpsertRequest {
            name: "OAuth Preset".to_string(),
            description: None,
            config: cfg.clone(),
        })
        .expect("create auth preset");

    let redacted_list = store.list_redacted();
    let redacted_json = serde_json::to_string(&redacted_list).unwrap();
    for secret in [
        "super-secret-token",
        "auth-url-pass",
        "secret-auth-header-key",
        "super-secret-form-credential",
        "raw-json-auth-secret",
        "setup-url-pass",
        "setup-header-secret",
        "scenario-var-secret",
    ] {
        assert!(
            !redacted_json.contains(secret),
            "list_redacted() leaked secret {secret}"
        );
    }

    let redacted_cli = format_cli_command(&cfg, true);
    assert!(redacted_cli.contains("--auth-url"));
    assert!(redacted_cli.contains("--auth-form 'client_secret=[REDACTED]'"));
    assert!(redacted_cli.contains("--auth-header 'X-Auth-Api-Key: [REDACTED]'"));
    assert!(redacted_cli.contains("--auth-scope per-vu"));
    assert!(redacted_cli.contains("--auth-header-name X-Custom-Auth"));
    assert!(!redacted_cli.contains("auth-url-pass"));
    assert!(!redacted_cli.contains("secret-auth-header-key"));
    assert!(!redacted_cli.contains("super-secret-form-credential"));

    let raw_cli = format_cli_command(&cfg, false);
    assert!(raw_cli.contains("super-secret-form-credential"));
}

#[test]
fn test_format_cli_command_auth_sources_and_template_redaction() {
    let mut static_cfg = sample_input("https://api.example.com/v1/orders");
    static_cfg.headers = vec![HeaderEntry {
        name: "Authorization".to_string(),
        value: "Bearer {{access_token}}".to_string(),
        enabled: true,
    }];
    static_cfg.auth = Some(AuthConfigInput {
        enabled: true,
        source: AuthSource::StaticToken {
            value: "my-super-secret-static".to_string(),
        },
        ..Default::default()
    });
    let red_static = format_cli_command(&static_cfg, true);
    assert!(red_static.contains("--auth-token '[REDACTED]'"));
    assert!(red_static.contains("'Authorization: Bearer {{access_token}}'"));
    assert!(!red_static.contains("my-super-secret-static"));

    let mut file_cfg = sample_input("https://api.example.com/v1/orders");
    file_cfg.auth = Some(AuthConfigInput {
        enabled: true,
        source: AuthSource::File {
            path: PathBuf::from("/tmp/tok.json"),
            format: StaticFileFormat::Json,
            token_source: ExtractorSource::JsonPath {
                path: "$.data.tok".to_string(),
            },
        },
        ..Default::default()
    });
    let file_cli = format_cli_command(&file_cfg, true);
    assert!(file_cli.contains("--auth-file /tmp/tok.json"));
    assert!(file_cli.contains("--auth-file-format json"));
    assert!(file_cli.contains("--auth-json-path '$.data.tok'"));

    let mut env_cfg = sample_input("https://api.example.com/v1/orders");
    env_cfg.auth = Some(AuthConfigInput {
        enabled: true,
        source: AuthSource::EnvVar {
            name: "MY_API_TOKEN".to_string(),
        },
        ..Default::default()
    });
    let env_cli = format_cli_command(&env_cfg, true);
    assert!(env_cli.contains("--auth-env MY_API_TOKEN"));
}
