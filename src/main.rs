use std::sync::Arc;
#[cfg(feature = "gui")]
use std::time::Duration;

use anyhow::{Context, Result};
use clap::parser::ValueSource;
use clap::{ArgMatches, CommandFactory, FromArgMatches};
use rusty_loader::auth::redact_auth_config;
use rusty_loader::changelog::full_changelog;
use rusty_loader::cli::{parse_header, Cli, CliOpenApiAuthStrategy, CliOpenApiMode};
#[cfg(feature = "gui")]
use rusty_loader::config::redact_config_input;
use rusty_loader::config::{
    auth_input_from_cli, validate_input_with_review, BenchmarkConfig, BenchmarkConfigInput,
    BodyMode, GuiConfig, HeaderEntry,
};
use rusty_loader::engine::TestController;
#[cfg(feature = "gui")]
use rusty_loader::gui::{
    meta_from_config, open_browser_url, start_gui_server_with_stores, start_interactive_gui_server,
    CompletedRunRecord, GuiMode, RunManager,
};
#[cfg(feature = "gui")]
use rusty_loader::metrics::snapshot::{current_timestamp_ms, TelemetryPhase};
use rusty_loader::metrics::snapshot::{TelemetryHub, TelemetrySnapshot};
use rusty_loader::openapi::{
    generate_config_from_file, OpenApiAuthStrategy, OpenApiGenerateOptions, OpenApiTargetMode,
};
use rusty_loader::os::{check_and_warn_os_limits, OsLimits};
#[cfg(feature = "gui")]
use rusty_loader::os::raise_nofile_soft_limit;
#[cfg(feature = "gui")]
use rusty_loader::presets::PresetStore;
use rusty_loader::reporter::{
    report_results_with_snapshots, spawn_live_progress_bar, write_export_bytes,
};
use rusty_loader::scenario::{
    execute_dry_run, execute_preflight_test, load_scenario_file, render_dry_run_report,
    render_preflight_report, render_review_report, resolve_cli_event_target, ApiStepInput,
    PreflightTarget, PreflightTestOptions, RequestMode, ScenarioConfigInput, StepAssertionsInput,
    StepFailurePolicy, StepLifecyclePhase,
};

fn main() -> Result<()> {
    let matches = Cli::command().get_matches();
    let cli = Cli::from_arg_matches(&matches)?;

    if cli.changelog {
        print!("{}", full_changelog());
        return Ok(());
    }

    if cli.desktop {
        let initial = initial_input_from_cli(&cli, &matches)?;
        #[cfg(all(feature = "desktop", target_os = "macos"))]
        {
            return rusty_loader::desktop::run_desktop_app(initial);
        }
        #[cfg(not(all(feature = "desktop", target_os = "macos")))]
        {
            let _ = initial;
            anyhow::bail!(
                "--desktop is only supported on macOS with the 'desktop' feature enabled; use --ui-serve to open the interactive web UI in a browser"
            );
        }
    }

    if cli.ui_serve {
        #[cfg(not(feature = "gui"))]
        anyhow::bail!("--ui-serve requested, but this binary was compiled without the 'gui' feature");

        #[cfg(feature = "gui")]
        {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .context("failed to initialize Tokio runtime")?;
            return rt.block_on(run_ui_serve(cli, matches));
        }
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to initialize Tokio runtime")?;
    rt.block_on(run_cli_benchmark(cli, matches))
}

fn is_cli_flag_explicit(matches: &ArgMatches, id: &str) -> bool {
    matches!(matches.value_source(id), Some(ValueSource::CommandLine))
}

fn apply_cli_overrides_to_input(
    cli: &Cli,
    matches: &ArgMatches,
    input: &mut BenchmarkConfigInput,
) -> Result<()> {
    if is_cli_flag_explicit(matches, "concurrency") {
        input.concurrency = cli.concurrency;
    }
    if is_cli_flag_explicit(matches, "duration") {
        input.duration = format!("{}ms", cli.duration.as_millis());
    }
    if is_cli_flag_explicit(matches, "ramp_up") {
        input.ramp_up = format!("{}ms", cli.ramp_up.as_millis());
    }
    if is_cli_flag_explicit(matches, "timeout") {
        input.timeout = format!("{}ms", cli.timeout.as_millis());
    }
    if let Some(ref p) = cli.output_json {
        input.output_json = Some(p.clone());
    }
    if let Some(ref p) = cli.output_csv {
        input.output_csv = Some(p.clone());
    }
    if let Some(ref p) = cli.output_pdf {
        input.output_pdf = Some(p.clone());
    }
    if let Some(cli_auth) = auth_input_from_cli(cli)? {
        input.auth = Some(cli_auth);
    }
    if input.mode == RequestMode::Single {
        for raw in &cli.headers {
            if let Ok((name, value)) = parse_header(raw) {
                let name_str = name.as_str().to_string();
                let val_str = value.to_str().unwrap_or("").to_string();
                if let Some(existing) = input
                    .headers
                    .iter_mut()
                    .find(|h| h.name.eq_ignore_ascii_case(&name_str))
                {
                    existing.value = val_str;
                    existing.enabled = true;
                } else {
                    input.headers.push(HeaderEntry {
                        name: name_str,
                        value: val_str,
                        enabled: true,
                    });
                }
            }
        }
        if let Some(raw) = cli.body.as_deref() {
            if let Some(file_path) = raw.strip_prefix('@') {
                let p = file_path.trim();
                if !p.is_empty() {
                    input.body_mode = BodyMode::File;
                    input.body = None;
                    input.body_file = Some(p.into());
                }
            } else if !raw.is_empty() {
                input.body_mode = BodyMode::Raw;
                input.body = Some(raw.to_string());
                input.body_file = None;
            }
        }
    }
    Ok(())
}

fn load_scenario_with_cli_overrides(
    cli: &Cli,
    matches: &ArgMatches,
    scenario_path: &std::path::Path,
) -> Result<BenchmarkConfigInput> {
    let mut input = load_scenario_file(scenario_path)?;
    apply_cli_overrides_to_input(cli, matches, &mut input)?;
    Ok(input)
}

fn load_openapi_with_cli_overrides(
    cli: &Cli,
    matches: &ArgMatches,
    openapi_path: &std::path::Path,
) -> Result<BenchmarkConfigInput> {
    let target_mode = match (cli.openapi_mode, cli.export_scenario.is_some()) {
        (CliOpenApiMode::Auto, true) => OpenApiTargetMode::Sequence,
        (CliOpenApiMode::Auto, false) => OpenApiTargetMode::Auto,
        (CliOpenApiMode::Single, _) => OpenApiTargetMode::Single,
        (CliOpenApiMode::Sequence, _) => OpenApiTargetMode::Sequence,
    };

    let auth_strategy = match cli.openapi_auth_strategy {
        CliOpenApiAuthStrategy::Auto => OpenApiAuthStrategy::Auto,
        CliOpenApiAuthStrategy::Dynamic => OpenApiAuthStrategy::DynamicEndpoint {
            token_url: cli.openapi_auth_token_url.clone(),
        },
        CliOpenApiAuthStrategy::Static => OpenApiAuthStrategy::StaticToken,
        CliOpenApiAuthStrategy::None => OpenApiAuthStrategy::None,
    };

    let opts = OpenApiGenerateOptions {
        target_mode,
        selected_operations: cli.openapi_ops.clone(),
        filter_tags: cli.openapi_tags.clone(),
        server_url: cli.openapi_server.clone(),
        include_optional_params: cli.openapi_include_optional,
        generate_example_bodies: true,
        auth_strategy,
        auth_operation: None,
    };

    let mut result = generate_config_from_file(openapi_path, &opts)?;
    for warn in &result.warnings {
        eprintln!("OpenAPI warning [{}]: {}", warn.location, warn.message);
    }

    apply_cli_overrides_to_input(cli, matches, &mut result.config)?;
    Ok(result.config)
}

fn single_input_from_cli(cli: &Cli) -> Result<BenchmarkConfigInput> {
    let headers = cli
        .headers
        .iter()
        .filter_map(|raw| {
            parse_header(raw).ok().map(|(name, value)| HeaderEntry {
                name: name.as_str().to_string(),
                value: value.to_str().unwrap_or("").to_string(),
                enabled: true,
            })
        })
        .collect();

    let (body_mode, body, body_file) = match cli.body.as_deref() {
        Some(raw) if raw.starts_with('@') => {
            let p = raw.trim_start_matches('@').trim();
            if p.is_empty() {
                (BodyMode::None, None, None)
            } else {
                (BodyMode::File, None, Some(p.into()))
            }
        }
        Some(raw) if !raw.is_empty() => (BodyMode::Raw, Some(raw.to_string()), None),
        _ => (BodyMode::None, None, None),
    };

    let auth = auth_input_from_cli(cli)?;

    Ok(BenchmarkConfigInput {
        mode: RequestMode::Single,
        url: cli.url.clone(),
        method: cli.method,
        concurrency: cli.concurrency,
        duration: format!("{}ms", cli.duration.as_millis()),
        ramp_up: format!("{}ms", cli.ramp_up.as_millis()),
        timeout: format!("{}ms", cli.timeout.as_millis()),
        headers,
        body_mode,
        body,
        body_file,
        output_json: cli.output_json.clone(),
        output_csv: cli.output_csv.clone(),
        output_pdf: cli.output_pdf.clone(),
        auth,
        setup_steps: Vec::new(),
        scenario: None,
    })
}

fn initial_input_from_cli(
    cli: &Cli,
    matches: &ArgMatches,
) -> Result<Option<BenchmarkConfigInput>> {
    if let Some(ref scenario_path) = cli.scenario {
        return Ok(Some(load_scenario_with_cli_overrides(
            cli,
            matches,
            scenario_path,
        )?));
    }

    if let Some(ref openapi_path) = cli.openapi {
        return Ok(Some(load_openapi_with_cli_overrides(
            cli,
            matches,
            openapi_path,
        )?));
    }

    if cli.url.trim().is_empty() {
        return Ok(None);
    }

    Ok(Some(single_input_from_cli(cli)?))
}

fn export_generated_scenario(
    export_path: &std::path::Path,
    input: &BenchmarkConfigInput,
) -> Result<()> {
    let mut export_cfg = if input.mode == RequestMode::Sequence && input.scenario.is_some() {
        input.clone()
    } else {
        let step = ApiStepInput {
            id: "step_1".to_string(),
            name: format!("{} {}", input.method, input.url),
            enabled: true,
            phase: StepLifecyclePhase::Iteration,
            use_auth: input.auth.as_ref().is_some_and(|a| a.enabled),
            method: input.method,
            url: input.url.clone(),
            headers: input.headers.clone(),
            body_mode: input.body_mode,
            body: input.body.clone(),
            body_file: input.body_file.clone(),
            timeout: None,
            think_time: None,
            extractors: Vec::new(),
            assertions: StepAssertionsInput::default(),
            on_failure: StepFailurePolicy::AbortIteration,
        };
        BenchmarkConfigInput {
            mode: RequestMode::Sequence,
            concurrency: input.concurrency,
            duration: input.duration.clone(),
            ramp_up: input.ramp_up.clone(),
            timeout: input.timeout.clone(),
            output_json: input.output_json.clone(),
            output_csv: input.output_csv.clone(),
            output_pdf: input.output_pdf.clone(),
            auth: input.auth.clone(),
            setup_steps: input.setup_steps.clone(),
            scenario: Some(ScenarioConfigInput {
                schema_version: 1,
                name: None,
                base_url: None,
                default_headers: Vec::new(),
                initial_variables: Vec::new(),
                auth: None,
                setup_steps: Vec::new(),
                steps: vec![step],
            }),
            ..Default::default()
        }
    };

    if let Some(ref auth) = export_cfg.auth {
        export_cfg.auth = Some(redact_auth_config(auth));
    }
    if let Some(ref mut sc) = export_cfg.scenario {
        if let Some(ref auth) = sc.auth {
            sc.auth = Some(redact_auth_config(auth));
        }
    }

    let bytes = serde_json::to_vec_pretty(&export_cfg)
        .context("failed to serialize generated scenario JSON")?;
    write_export_bytes(export_path, &bytes)
        .with_context(|| format!("failed to write exported scenario '{}'", export_path.display()))?;
    eprintln!("Exported scenario configuration to {}", export_path.display());
    Ok(())
}

#[cfg(feature = "gui")]
async fn run_ui_serve(cli: Cli, matches: ArgMatches) -> Result<()> {
    let gui_config = GuiConfig::from_cli(&cli)?;
    let _ = raise_nofile_soft_limit(65_536);
    check_and_warn_os_limits();

    let initial = initial_input_from_cli(&cli, &matches)?;
    let manager = Arc::new(RunManager::load_default()?);
    let presets = Arc::new(PresetStore::load_default()?);

    let handle = start_interactive_gui_server(
        gui_config.socket_addr(),
        Arc::clone(&manager),
        presets,
        None,
        initial,
    )
    .await?;

    let tokenized_url = handle.tokenized_url();
    eprintln!("Interactive UI workbench listening at {tokenized_url}");
    eprintln!("Press Ctrl+C to shut down.");

    if cli.gui_open {
        open_browser_url(&tokenized_url);
    }

    let _ = tokio::signal::ctrl_c().await;
    manager.shutdown().await;
    handle.shutdown().await;
    Ok(())
}

async fn run_cli_benchmark(cli: Cli, matches: ArgMatches) -> Result<()> {
    let gui_config = GuiConfig::from_cli(&cli)?;

    let loaded_input = if let Some(ref scenario_path) = cli.scenario {
        Some(load_scenario_with_cli_overrides(&cli, &matches, scenario_path)?)
    } else if let Some(ref openapi_path) = cli.openapi {
        Some(load_openapi_with_cli_overrides(&cli, &matches, openapi_path)?)
    } else {
        None
    };

    if let Some(ref export_path) = cli.export_scenario {
        let export_input = match loaded_input {
            Some(ref inp) => inp.clone(),
            None => single_input_from_cli(&cli)?,
        };
        export_generated_scenario(export_path, &export_input)?;
        if !cli.review && !cli.dry_run && cli.test_event.is_none() && !cli.preflight_async {
            return Ok(());
        }
    }

    if let Some(ref event_selector) = cli.test_event {
        let input = match loaded_input {
            Some(inp) => inp,
            None => single_input_from_cli(&cli)?,
        };
        let target = resolve_cli_event_target(&input, event_selector)?;
        let output = execute_preflight_test(&input, &target, &PreflightTestOptions::default()).await?;
        print!("{}", render_preflight_report(&output.report));
        if !output.report.completed {
            anyhow::bail!("pre-flight test failed");
        }
        return Ok(());
    }

    if cli.preflight_async {
        let input = match loaded_input {
            Some(inp) => inp,
            None => single_input_from_cli(&cli)?,
        };
        let output = execute_preflight_test(
            &input,
            &PreflightTarget::AllEventsAsync,
            &PreflightTestOptions::default(),
        )
        .await?;
        print!("{}", render_preflight_report(&output.report));
        if !output.report.completed {
            anyhow::bail!("async pre-flight test failed");
        }
        return Ok(());
    }

    if cli.review {
        let input = match loaded_input {
            Some(inp) => inp,
            None => single_input_from_cli(&cli)?,
        };
        let (report, review_opt) = validate_input_with_review(&input, Some(OsLimits::detect()));
        if let Some(review) = review_opt {
            print!("{}", render_review_report(&review));
        } else {
            println!(
                "Single-Request Review: {} {} (concurrency: {}, duration: {}, timeout: {})",
                input.method, input.url, input.concurrency, input.duration, input.timeout
            );
            for warn in &report.warnings {
                println!("Warning: {warn}");
            }
            for (field, err) in &report.field_errors {
                println!("Error [{field}]: {err}");
            }
        }
        if !report.valid {
            anyhow::bail!("configuration validation failed");
        }
        return Ok(());
    }

    #[cfg_attr(not(feature = "gui"), allow(unused_variables))]
    let (config, cli_input_opt) = if let Some(input) = loaded_input {
        let cfg = BenchmarkConfig::from_input(input.clone())?;
        (cfg, Some(input))
    } else {
        let cfg = BenchmarkConfig::from_cli(cli.clone())?;
        let input = if gui_config.enabled {
            Some(single_input_from_cli(&cli)?)
        } else {
            None
        };
        (cfg, input)
    };

    if cli.dry_run {
        let trace = execute_dry_run(&config).await?;
        print!("{}", render_dry_run_report(&trace));
        if !trace.completed {
            anyhow::bail!("dry-run iteration failed or aborted");
        }
        return Ok(());
    }

    if cli.export_scenario.is_some() {
        return Ok(());
    }

    check_and_warn_os_limits();

    #[cfg(not(feature = "gui"))]
    if gui_config.enabled {
        anyhow::bail!("--gui requested, but this binary was compiled without the 'gui' feature");
    }

    let needs_hub = {
        #[cfg(feature = "gui")]
        let gui_enabled = gui_config.enabled;
        #[cfg(not(feature = "gui"))]
        let gui_enabled = false;
        gui_enabled || config.output_csv.is_some() || config.output_pdf.is_some()
    };

    let telemetry_hub =
        needs_hub.then(|| Arc::new(TelemetryHub::new(config.duration, config.ramp_up)));

    let mut controller = TestController::from_config(config.clone())?;
    if let Some(ref hub) = telemetry_hub {
        controller = controller.with_telemetry_hub(Arc::clone(hub));
    }

    #[cfg(feature = "gui")]
    let (gui_handle, cli_run_history) = if gui_config.enabled {
        let hub = Arc::clone(
            telemetry_hub
                .as_ref()
                .expect("telemetry hub initialized when --gui is enabled"),
        );

        let presets_store = match PresetStore::load_default() {
            Ok(store) => Some(Arc::new(store)),
            Err(err) => {
                eprintln!("Warning: failed to load presets store for --gui: {err}");
                None
            }
        };
        let run_history_mgr = Arc::new(RunManager::load_default().unwrap_or_else(|err| {
            eprintln!("Warning: failed to load run history for --gui: {err}");
            RunManager::new()
        }));

        let handle = start_gui_server_with_stores(
            Arc::clone(controller.config()),
            &gui_config,
            hub,
            controller.counters(),
            controller.cancel_token(),
            presets_store,
            Some(Arc::clone(&run_history_mgr)),
        )
        .await?;

        eprintln!("Live GUI dashboard listening at {}", handle.url());

        if gui_config.open_browser {
            let open_url = if handle.local_addr().ip().is_unspecified() {
                let port = handle.local_addr().port();
                if handle.local_addr().is_ipv6() {
                    format!("http://[::1]:{port}")
                } else {
                    format!("http://127.0.0.1:{port}")
                }
            } else {
                handle.url()
            };
            open_browser_url(&open_url);
        }

        (Some(handle), Some(run_history_mgr))
    } else {
        (None, None)
    };

    let progress_handle = spawn_live_progress_bar(
        config.duration,
        controller.counters(),
        controller.cancel_token(),
    );

    let stats = controller.run().await?;
    #[cfg(feature = "gui")]
    let was_stopped = controller.cancel_token().is_cancelled();

    // Ensure the progress bar task is cancelled and cleared before printing tables.
    controller.cancel_token().cancel();
    let _ = progress_handle.await;

    let snapshots: Vec<TelemetrySnapshot> = telemetry_hub
        .as_ref()
        .map(|hub| hub.history().into_iter().map(|s| (*s).clone()).collect())
        .unwrap_or_default();

    #[cfg(feature = "gui")]
    if let (Some(ref mgr), Some(ref raw_input)) = (cli_run_history, cli_input_opt) {
        let run_id = format!("cli-run-{}", current_timestamp_ms());
        let phase = if was_stopped {
            TelemetryPhase::Stopped
        } else {
            TelemetryPhase::Completed
        };
        let final_meta = meta_from_config(
            &config,
            phase,
            GuiMode::Cli,
            Some(run_id.clone()),
            None,
            None,
        );
        mgr.record_completed_run(CompletedRunRecord {
            run_id,
            timestamp: chrono::Utc::now().to_rfc3339(),
            preset_name: None,
            meta: final_meta,
            stats: Some(stats.clone()),
            snapshots: snapshots.clone(),
            error_message: None,
            config_redacted: redact_config_input(raw_input),
        });
    }

    report_results_with_snapshots(&config, &stats, &snapshots)?;

    #[cfg(feature = "gui")]
    if let Some(handle) = gui_handle {
        if gui_config.keep_alive {
            eprintln!(
                "GUI keep-alive enabled at {} (press Ctrl+C to exit)...",
                handle.url()
            );
            let _ = tokio::signal::ctrl_c().await;
            handle.shutdown().await;
        } else {
            // Allow active SSE listeners a short window to consume the final `complete` event.
            tokio::time::sleep(Duration::from_millis(150)).await;
            handle.shutdown().await;
        }
    }

    Ok(())
}
