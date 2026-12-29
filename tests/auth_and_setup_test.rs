use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use wiremock::matchers::{body_string_contains, header, method, path, query_param};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use rusty_loader::auth::{
    redact_auth_config, AuthBodyMode, AuthConfigInput, AuthFormField, AuthScope, AuthSource,
    StaticFileFormat, TokenExpiryPolicy, TokenInjection,
};
use rusty_loader::cli::HttpMethod;
use rusty_loader::config::{
    redact_config_input, validate_input_with_review, BenchmarkConfig, BenchmarkConfigInput,
    BodyMode, HeaderEntry,
};
use rusty_loader::engine::TestController;
use rusty_loader::metrics::TelemetryHub;
use rusty_loader::reporter::{serialize_csv_report, serialize_json_report, ExportReport};
use rusty_loader::scenario::{
    execute_dry_run, ApiStepInput, DryRunPhase, ExtractorSource, ListSelectionMode,
    RegexExtractTarget, RequestMode, ScenarioConfigInput, StatusExpectation, StepAssertionsInput,
    StepExtractorInput, StepFailurePolicy, StepLifecyclePhase,
};

struct CountingTokenResponder {
    counter: Arc<AtomicUsize>,
    prefix: String,
    expires_in: Option<u64>,
}

impl Respond for CountingTokenResponder {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        let idx = self.counter.fetch_add(1, Ordering::SeqCst) + 1;
        let mut body = json!({
            "access_token": format!("{}-{idx}", self.prefix),
            "token_type": "Bearer"
        });
        if let Some(exp) = self.expires_in {
            body["expires_in"] = json!(exp);
        }
        ResponseTemplate::new(200).set_body_json(body)
    }
}

struct StaleThenFreshAuthResponder {
    auth_calls: Arc<AtomicUsize>,
}

impl Respond for StaleThenFreshAuthResponder {
    fn respond(&self, _request: &Request) -> ResponseTemplate {
        let call = self.auth_calls.fetch_add(1, Ordering::SeqCst) + 1;
        let token = if call == 1 {
            "tok-stale-initial"
        } else {
            "tok-fresh-refreshed"
        };
        ResponseTemplate::new(200).set_body_json(json!({
            "access_token": token,
            "expires_in": 300
        }))
    }
}

struct VuAuthTokenRecorder {
    seen_tokens: Arc<Mutex<HashSet<String>>>,
}

impl Respond for VuAuthTokenRecorder {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        if let Some(val) = request.headers.get("authorization") {
            if let Ok(s) = val.to_str() {
                self.seen_tokens.lock().unwrap().insert(s.to_string());
            }
        }
        ResponseTemplate::new(200).set_body_string("ok")
    }
}

fn base_oauth_config(auth_url: &str, scope: AuthScope) -> AuthConfigInput {
    AuthConfigInput {
        enabled: true,
        source: AuthSource::HttpEndpoint,
        method: HttpMethod::Post,
        url: auth_url.to_string(),
        headers: Vec::new(),
        body_mode: AuthBodyMode::FormUrlEncoded,
        form_fields: vec![
            AuthFormField {
                key: "grant_type".to_string(),
                value: "client_credentials".to_string(),
                sensitive: false,
                enabled: true,
            },
            AuthFormField {
                key: "client_id".to_string(),
                value: "runner-client".to_string(),
                sensitive: false,
                enabled: true,
            },
            AuthFormField {
                key: "client_secret".to_string(),
                value: "super-secret-oauth-client-key".to_string(),
                sensitive: true,
                enabled: true,
            },
        ],
        body: None,
        body_file: None,
        token_source: ExtractorSource::JsonPath {
            path: "$.access_token".to_string(),
        },
        variable_name: "access_token".to_string(),
        injection: TokenInjection::BearerHeader,
        scope,
        expiry: TokenExpiryPolicy::default(),
        timeout: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_run_shared_token_acquisition_isolation_and_header_non_leakage() {
    let auth_server = MockServer::start().await;
    let api_server = MockServer::start().await;
    let auth_calls = Arc::new(AtomicUsize::new(0));

    // Auth server must NOT receive target-only headers like X-Target-Only
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .and(body_string_contains("grant_type=client_credentials"))
        .and(body_string_contains("client_secret=super-secret-oauth-client-key"))
        .respond_with(CountingTokenResponder {
            counter: Arc::clone(&auth_calls),
            prefix: "shared-tok".to_string(),
            expires_in: Some(300),
        })
        .mount(&auth_server)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/orders"))
        .and(header("authorization", "Bearer shared-tok-1"))
        .and(header("x-target-only", "target-secret-header"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(&api_server)
        .await;

    let input = BenchmarkConfigInput {
        mode: RequestMode::Single,
        url: format!("{}/v1/orders", api_server.uri()),
        method: HttpMethod::Get,
        concurrency: 4,
        duration: "250ms".to_string(),
        timeout: "2s".to_string(),
        headers: vec![HeaderEntry {
            name: "X-Target-Only".to_string(),
            value: "target-secret-header".to_string(),
            enabled: true,
        }],
        auth: Some(base_oauth_config(
            &format!("{}/oauth/token", auth_server.uri()),
            AuthScope::RunShared,
        )),
        ..Default::default()
    };

    let config = BenchmarkConfig::from_input(input).expect("compile run_shared auth config");
    let stats = TestController::from_config(config)
        .expect("controller builds")
        .with_signal_handler(false)
        .run()
        .await
        .expect("benchmark run succeeds");

    // RunShared acquires exactly once before workers spawn, and does not count as load requests
    assert_eq!(auth_calls.load(Ordering::SeqCst), 1);
    assert_eq!(stats.auth_acquisitions, 1);
    assert_eq!(stats.auth_failures, 0);
    assert!(stats.total_requests >= 4);
    assert_eq!(stats.successful_requests, stats.total_requests);

    let auth_reqs = auth_server.received_requests().await.unwrap();
    assert_eq!(auth_reqs.len(), 1);
    assert!(
        auth_reqs[0].headers.get("x-target-only").is_none(),
        "target headers must never leak to dedicated auth_client"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_per_vu_token_acquisition_gives_distinct_token_per_worker() {
    let auth_server = MockServer::start().await;
    let api_server = MockServer::start().await;
    let auth_calls = Arc::new(AtomicUsize::new(0));
    let seen_tokens = Arc::new(Mutex::new(HashSet::new()));

    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .respond_with(CountingTokenResponder {
            counter: Arc::clone(&auth_calls),
            prefix: "vu-tok".to_string(),
            expires_in: Some(300),
        })
        .mount(&auth_server)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/items"))
        .respond_with(VuAuthTokenRecorder {
            seen_tokens: Arc::clone(&seen_tokens),
        })
        .mount(&api_server)
        .await;

    let input = BenchmarkConfigInput {
        mode: RequestMode::Single,
        url: format!("{}/v1/items", api_server.uri()),
        method: HttpMethod::Get,
        concurrency: 3,
        duration: "250ms".to_string(),
        timeout: "2s".to_string(),
        auth: Some(base_oauth_config(
            &format!("{}/oauth/token", auth_server.uri()),
            AuthScope::PerVu,
        )),
        ..Default::default()
    };

    let config = BenchmarkConfig::from_input(input).expect("compile per_vu auth config");
    let stats = TestController::from_config(config)
        .expect("controller builds")
        .with_signal_handler(false)
        .run()
        .await
        .expect("per_vu run succeeds");

    assert_eq!(auth_calls.load(Ordering::SeqCst), 3);
    assert_eq!(stats.auth_acquisitions, 3);
    assert_eq!(stats.successful_requests, stats.total_requests);

    let tokens = seen_tokens.lock().unwrap();
    assert_eq!(
        tokens.len(),
        3,
        "expected 3 distinct per-VU Bearer tokens, got {tokens:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_single_flight_ttl_proactive_refresh() {
    let auth_server = MockServer::start().await;
    let api_server = MockServer::start().await;
    let auth_calls = Arc::new(AtomicUsize::new(0));

    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .respond_with(CountingTokenResponder {
            counter: Arc::clone(&auth_calls),
            prefix: "ttl-tok".to_string(),
            expires_in: None,
        })
        .mount(&auth_server)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/ping"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(&api_server)
        .await;

    let mut auth = base_oauth_config(
        &format!("{}/oauth/token", auth_server.uri()),
        AuthScope::RunShared,
    );
    auth.expiry = TokenExpiryPolicy {
        expires_in_path: None,
        fixed_ttl: Some("180ms".to_string()),
        refresh_margin: "60ms".to_string(),
        refresh_on_401: true,
    };

    let input = BenchmarkConfigInput {
        mode: RequestMode::Single,
        url: format!("{}/v1/ping", api_server.uri()),
        method: HttpMethod::Get,
        concurrency: 4,
        duration: "420ms".to_string(),
        timeout: "2s".to_string(),
        auth: Some(auth),
        ..Default::default()
    };

    let config = BenchmarkConfig::from_input(input).expect("compile ttl refresh config");
    let stats = TestController::from_config(config)
        .unwrap()
        .with_signal_handler(false)
        .run()
        .await
        .unwrap();

    let total_auth_calls = auth_calls.load(Ordering::SeqCst);
    assert!(
        stats.auth_refreshes >= 1,
        "expected at least 1 proactive TTL refresh, got {}",
        stats.auth_refreshes
    );
    assert!(
        total_auth_calls <= 5,
        "single-flight TTL refresh should avoid auth storms, got {total_auth_calls} calls"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_single_flight_401_refresh_and_retry_without_auth_storm() {
    let auth_server = MockServer::start().await;
    let api_server = MockServer::start().await;
    let auth_calls = Arc::new(AtomicUsize::new(0));

    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .respond_with(StaleThenFreshAuthResponder {
            auth_calls: Arc::clone(&auth_calls),
        })
        .mount(&auth_server)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/protected"))
        .and(header("authorization", "Bearer tok-stale-initial"))
        .respond_with(ResponseTemplate::new(401).set_body_string("expired"))
        .mount(&api_server)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/protected"))
        .and(header("authorization", "Bearer tok-fresh-refreshed"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(&api_server)
        .await;

    let input = BenchmarkConfigInput {
        mode: RequestMode::Single,
        url: format!("{}/v1/protected", api_server.uri()),
        method: HttpMethod::Get,
        concurrency: 6,
        duration: "300ms".to_string(),
        timeout: "2s".to_string(),
        auth: Some(base_oauth_config(
            &format!("{}/oauth/token", auth_server.uri()),
            AuthScope::RunShared,
        )),
        ..Default::default()
    };

    let config = BenchmarkConfig::from_input(input).expect("compile 401 retry config");
    let stats = TestController::from_config(config)
        .unwrap()
        .with_signal_handler(false)
        .run()
        .await
        .unwrap();

    // 1 initial acquisition + 1 coalesced 401 refresh across all 6 concurrent VUs
    assert_eq!(auth_calls.load(Ordering::SeqCst), 2);
    assert_eq!(stats.auth_acquisitions, 1);
    assert_eq!(stats.auth_refreshes, 1);
    assert_eq!(stats.client_errors, 0);
    assert_eq!(stats.successful_requests, stats.total_requests);
    assert!(stats.total_requests >= 6);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_token_injection_modes_custom_header_and_query_param() {
    let auth_server = MockServer::start().await;
    let api_server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "tok-custom-123"
        })))
        .mount(&auth_server)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/custom"))
        .and(header("x-api-token", "Token tok-custom-123"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(&api_server)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/query-auth"))
        .and(query_param("api_key", "tok-custom-123"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(&api_server)
        .await;

    // 1. CustomHeader injection
    let mut custom_auth = base_oauth_config(
        &format!("{}/oauth/token", auth_server.uri()),
        AuthScope::RunShared,
    );
    custom_auth.injection = TokenInjection::CustomHeader {
        header_name: "X-Api-Token".to_string(),
        prefix: "Token ".to_string(),
    };
    let custom_cfg = BenchmarkConfig::from_input(BenchmarkConfigInput {
        mode: RequestMode::Single,
        url: format!("{}/v1/custom", api_server.uri()),
        concurrency: 2,
        duration: "150ms".to_string(),
        auth: Some(custom_auth),
        ..Default::default()
    })
    .unwrap();
    let stats_custom = TestController::from_config(custom_cfg)
        .unwrap()
        .with_signal_handler(false)
        .run()
        .await
        .unwrap();
    assert_eq!(stats_custom.successful_requests, stats_custom.total_requests);

    // 2. QueryParam injection
    let mut query_auth = base_oauth_config(
        &format!("{}/oauth/token", auth_server.uri()),
        AuthScope::RunShared,
    );
    query_auth.injection = TokenInjection::QueryParam {
        param_name: "api_key".to_string(),
    };
    let query_cfg = BenchmarkConfig::from_input(BenchmarkConfigInput {
        mode: RequestMode::Single,
        url: format!("{}/v1/query-auth", api_server.uri()),
        concurrency: 2,
        duration: "150ms".to_string(),
        auth: Some(query_auth),
        ..Default::default()
    })
    .unwrap();
    let stats_query = TestController::from_config(query_cfg)
        .unwrap()
        .with_signal_handler(false)
        .run()
        .await
        .unwrap();
    assert_eq!(stats_query.successful_requests, stats_query.total_requests);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_run_setup_and_vu_setup_single_request_id_propagation() {
    let server = MockServer::start().await;
    let project_calls = Arc::new(AtomicUsize::new(0));
    let session_calls = Arc::new(AtomicUsize::new(0));

    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "setup-tok-1"
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/projects"))
        .and(header("authorization", "Bearer setup-tok-1"))
        .respond_with({
            let project_calls = Arc::clone(&project_calls);
            move |_req: &Request| {
                let n = project_calls.fetch_add(1, Ordering::SeqCst) + 1;
                ResponseTemplate::new(201).set_body_json(json!({ "id": format!("proj_{n}") }))
            }
        })
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/projects/proj_1/sessions"))
        .and(header("authorization", "Bearer setup-tok-1"))
        .respond_with({
            let session_calls = Arc::clone(&session_calls);
            move |_req: &Request| {
                let n = session_calls.fetch_add(1, Ordering::SeqCst) + 1;
                ResponseTemplate::new(201).set_body_json(json!({ "session_id": format!("sess_{n}") }))
            }
        })
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/projects/proj_1/work"))
        .and(header("authorization", "Bearer setup-tok-1"))
        .respond_with(ResponseTemplate::new(200).set_body_string("done"))
        .mount(&server)
        .await;

    let input = BenchmarkConfigInput {
        mode: RequestMode::Single,
        url: format!("{}/v1/projects/{{{{project_id}}}}/work", server.uri()),
        method: HttpMethod::Get,
        headers: vec![HeaderEntry {
            name: "X-Session-Id".to_string(),
            value: "{{session_id}}".to_string(),
            enabled: true,
        }],
        concurrency: 3,
        duration: "250ms".to_string(),
        auth: Some(base_oauth_config(
            &format!("{}/oauth/token", server.uri()),
            AuthScope::RunShared,
        )),
        setup_steps: vec![
            ApiStepInput {
                id: "setup_project".to_string(),
                name: "Create Project".to_string(),
                phase: StepLifecyclePhase::RunSetup,
                use_auth: true,
                enabled: true,
                method: HttpMethod::Post,
                url: format!("{}/v1/projects", server.uri()),
                headers: Vec::new(),
                body_mode: BodyMode::None,
                body: None,
                body_file: None,
                timeout: None,
                think_time: None,
                extractors: vec![StepExtractorInput {
                    name: "project_id".to_string(),
                    source: ExtractorSource::JsonPath {
                        path: "$.id".to_string(),
                    },
                    required: true,
                    sensitive: false,
                    fallback: None,
                }],
                assertions: StepAssertionsInput {
                    status: StatusExpectation::Any2xx,
                    json_checks: Vec::new(),
                },
                on_failure: StepFailurePolicy::AbortIteration,
            },
            ApiStepInput {
                id: "setup_session".to_string(),
                name: "Create VU Session".to_string(),
                phase: StepLifecyclePhase::VuSetup,
                use_auth: true,
                enabled: true,
                method: HttpMethod::Post,
                url: format!("{}/v1/projects/{{{{project_id}}}}/sessions", server.uri()),
                headers: Vec::new(),
                body_mode: BodyMode::None,
                body: None,
                body_file: None,
                timeout: None,
                think_time: None,
                extractors: vec![StepExtractorInput {
                    name: "session_id".to_string(),
                    source: ExtractorSource::JsonPath {
                        path: "$.session_id".to_string(),
                    },
                    required: true,
                    sensitive: false,
                    fallback: None,
                }],
                assertions: StepAssertionsInput {
                    status: StatusExpectation::Any2xx,
                    json_checks: Vec::new(),
                },
                on_failure: StepFailurePolicy::AbortIteration,
            },
        ],
        ..Default::default()
    };

    let config = BenchmarkConfig::from_input(input).expect("compile setup + single config");
    let stats = TestController::from_config(config)
        .unwrap()
        .with_signal_handler(false)
        .run()
        .await
        .unwrap();

    // RunSetup runs once, VuSetup runs once per VU (3 VUs)
    assert_eq!(project_calls.load(Ordering::SeqCst), 1);
    assert_eq!(session_calls.load(Ordering::SeqCst), 3);
    assert_eq!(stats.setup_steps_executed, 4);
    assert_eq!(stats.successful_requests, stats.total_requests);
    assert!(stats.total_requests >= 6);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_regex_extractor_json_list_fanout_and_use_auth_opt_out() {
    let server2 = MockServer::start().await;
    let seen_skus2 = Arc::new(Mutex::new(Vec::new()));

    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "seq-secret-bearer-token"
        })))
        .mount(&server2)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/catalog"))
        .and(header("authorization", "Bearer seq-secret-bearer-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "items": [
                    { "id": "sku-alpha" },
                    { "id": "sku-beta" },
                    { "id": "sku-gamma" }
                ]
            }
        })))
        .mount(&server2)
        .await;

    Mock::given(method("GET"))
        .and(path("/public/ping"))
        .respond_with(|req: &Request| {
            if req.headers.contains_key("authorization") {
                return ResponseTemplate::new(403).set_body_string("unexpected auth header");
            }
            ResponseTemplate::new(200).set_body_string("public-ok")
        })
        .mount(&server2)
        .await;

    Mock::given(method("POST"))
        .and(path("/v1/orders"))
        .and(header("authorization", "Bearer seq-secret-bearer-token"))
        .respond_with({
            let seen_skus2 = Arc::clone(&seen_skus2);
            move |req: &Request| {
                if let Some(sku) = req.headers.get("x-sku").and_then(|v| v.to_str().ok()) {
                    seen_skus2.lock().unwrap().push(sku.to_string());
                }
                ResponseTemplate::new(201)
                    .insert_header("Location", "/api/v1/orders/ord_98765")
                    .set_body_json(json!({
                        "status": "created",
                        "resource_uri": "urn:order:tenant_42"
                    }))
            }
        })
        .mount(&server2)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/orders/ord_98765"))
        .and(header("authorization", "Bearer seq-secret-bearer-token"))
        .and(header("x-opt-trace", "fallback-trace"))
        .and(header("x-tenant", "tenant_42"))
        .respond_with(ResponseTemplate::new(200).set_body_string("order-ok"))
        .mount(&server2)
        .await;

    let input = BenchmarkConfigInput {
        mode: RequestMode::Sequence,
        concurrency: 2,
        duration: "250ms".to_string(),
        timeout: "2s".to_string(),
        scenario: Some(ScenarioConfigInput {
            schema_version: 1,
            name: Some("Auth + Setup + Regex + JsonList".to_string()),
            base_url: Some(server2.uri()),
            auth: Some(base_oauth_config(
                &format!("{}/oauth/token", server2.uri()),
                AuthScope::RunShared,
            )),
            setup_steps: vec![ApiStepInput {
                id: "load_catalog".to_string(),
                name: "Load Catalog".to_string(),
                phase: StepLifecyclePhase::RunSetup,
                use_auth: true,
                enabled: true,
                method: HttpMethod::Get,
                url: "/v1/catalog".to_string(),
                headers: Vec::new(),
                body_mode: BodyMode::None,
                body: None,
                body_file: None,
                timeout: None,
                think_time: None,
                extractors: vec![StepExtractorInput {
                    name: "sku_id".to_string(),
                    source: ExtractorSource::JsonList {
                        path: "$.data.items[*].id".to_string(),
                        select: ListSelectionMode::RoundRobin,
                    },
                    required: true,
                    sensitive: false,
                    fallback: None,
                }],
                assertions: StepAssertionsInput::default(),
                on_failure: StepFailurePolicy::AbortIteration,
            }],
            steps: vec![
                ApiStepInput {
                    id: "public_health".to_string(),
                    name: "Public Health".to_string(),
                    phase: StepLifecyclePhase::Iteration,
                    use_auth: false,
                    enabled: true,
                    method: HttpMethod::Get,
                    url: "/public/ping".to_string(),
                    headers: Vec::new(),
                    body_mode: BodyMode::None,
                    body: None,
                    body_file: None,
                    timeout: None,
                    think_time: None,
                    extractors: Vec::new(),
                    assertions: StepAssertionsInput {
                        status: StatusExpectation::Exact { codes: vec![200] },
                        json_checks: Vec::new(),
                    },
                    on_failure: StepFailurePolicy::AbortIteration,
                },
                ApiStepInput {
                    id: "create_order".to_string(),
                    name: "Create Order".to_string(),
                    phase: StepLifecyclePhase::Iteration,
                    use_auth: true,
                    enabled: true,
                    method: HttpMethod::Post,
                    url: "/v1/orders".to_string(),
                    headers: vec![HeaderEntry {
                        name: "X-Sku".to_string(),
                        value: "{{sku_id}}".to_string(),
                        enabled: true,
                    }],
                    body_mode: BodyMode::None,
                    body: None,
                    body_file: None,
                    timeout: None,
                    think_time: None,
                    extractors: vec![
                        StepExtractorInput {
                            name: "order_id".to_string(),
                            source: ExtractorSource::Regex {
                                target: RegexExtractTarget::Header {
                                    name: "location".to_string(),
                                },
                                pattern: r"/orders/(ord_[a-zA-Z0-9]+)".to_string(),
                                group: 1,
                            },
                            required: true,
                            sensitive: false,
                            fallback: None,
                        },
                        StepExtractorInput {
                            name: "opt_trace".to_string(),
                            source: ExtractorSource::Regex {
                                target: RegexExtractTarget::Body,
                                pattern: r"trace=([a-z0-9-]+)".to_string(),
                                group: 1,
                            },
                            required: false,
                            sensitive: false,
                            fallback: Some("fallback-trace".to_string()),
                        },
                        StepExtractorInput {
                            name: "tenant_id".to_string(),
                            source: ExtractorSource::Regex {
                                target: RegexExtractTarget::JsonPath {
                                    path: "$.resource_uri".to_string(),
                                },
                                pattern: r"urn:order:(tenant_[0-9]+)".to_string(),
                                group: 1,
                            },
                            required: true,
                            sensitive: false,
                            fallback: None,
                        },
                    ],
                    assertions: StepAssertionsInput {
                        status: StatusExpectation::Exact { codes: vec![201] },
                        json_checks: Vec::new(),
                    },
                    on_failure: StepFailurePolicy::AbortIteration,
                },
                ApiStepInput {
                    id: "fetch_order".to_string(),
                    name: "Fetch Order".to_string(),
                    phase: StepLifecyclePhase::Iteration,
                    use_auth: true,
                    enabled: true,
                    method: HttpMethod::Get,
                    url: "/v1/orders/{{order_id}}".to_string(),
                    headers: vec![
                        HeaderEntry {
                            name: "X-Opt-Trace".to_string(),
                            value: "{{opt_trace}}".to_string(),
                            enabled: true,
                        },
                        HeaderEntry {
                            name: "X-Tenant".to_string(),
                            value: "{{tenant_id}}".to_string(),
                            enabled: true,
                        },
                    ],
                    body_mode: BodyMode::None,
                    body: None,
                    body_file: None,
                    timeout: None,
                    think_time: None,
                    extractors: Vec::new(),
                    assertions: StepAssertionsInput {
                        status: StatusExpectation::Exact { codes: vec![200] },
                        json_checks: Vec::new(),
                    },
                    on_failure: StepFailurePolicy::AbortIteration,
                },
            ],
            ..Default::default()
        }),
        ..Default::default()
    };

    // Verify dry-run executes Auth -> RunSetup -> Iteration and redacts token everywhere
    let config = BenchmarkConfig::from_input(input.clone()).expect("compile sequence config");
    let dry_run = execute_dry_run(&config).await.expect("dry run executes");
    assert!(dry_run.completed);
    assert!(dry_run.steps.iter().any(|s| s.phase == DryRunPhase::Auth));
    assert!(dry_run
        .steps
        .iter()
        .any(|s| s.phase == DryRunPhase::RunSetup));
    assert!(dry_run
        .steps
        .iter()
        .any(|s| s.phase == DryRunPhase::Iteration));
    let dry_json = serde_json::to_string(&dry_run).unwrap();
    assert!(!dry_json.contains("seq-secret-bearer-token"));
    assert!(!dry_json.contains("super-secret-oauth-client-key"));

    // Run live sequence benchmark
    let hub = Arc::new(TelemetryHub::with_options(
        config.duration,
        config.ramp_up,
        Duration::from_millis(50),
        100,
        32,
    ));
    let stats = TestController::from_config(config.clone())
        .unwrap()
        .with_signal_handler(false)
        .with_telemetry_hub(Arc::clone(&hub))
        .run()
        .await
        .unwrap();

    assert_eq!(stats.auth_acquisitions, 1);
    assert_eq!(stats.setup_steps_executed, 1);
    assert_eq!(stats.successful_requests, stats.total_requests);

    let sc = stats.scenario_stats.as_ref().unwrap();
    assert!(sc.journeys.completed_iterations >= 3);

    // RoundRobin should distribute across all 3 SKUs
    let sku_set: HashSet<String> = seen_skus2.lock().unwrap().iter().cloned().collect();
    assert!(
        sku_set.len() >= 2,
        "expected RoundRobin JsonList fan-out across SKUs, got {sku_set:?}"
    );

    // JSON and CSV exports redact auth secrets
    let json_report = serialize_json_report(&config, &stats).unwrap();
    assert!(!json_report.contains("super-secret-oauth-client-key"));
    assert!(!json_report.contains("seq-secret-bearer-token"));
    let snapshots: Vec<_> = hub.history().into_iter().map(|s| (*s).clone()).collect();
    let export = ExportReport::from_config_redacted(&config, &stats, snapshots, None);
    let csv_report = serialize_csv_report(&export).unwrap();
    assert!(!csv_report.contains("super-secret-oauth-client-key"));
    assert!(!csv_report.contains("seq-secret-bearer-token"));
}

#[test]
fn test_cross_phase_lineage_validation_and_secret_redaction() {
    let mut auth = base_oauth_config("https://user:urlpass@auth.example.com/oauth/token", AuthScope::RunShared);
    auth.headers.push(HeaderEntry {
        name: "X-Client-Key".to_string(),
        value: "secret-header-val".to_string(),
        enabled: true,
    });
    auth.body_mode = AuthBodyMode::RawJson;
    auth.body = Some(r#"{"client_secret":"raw-body-secret","client_id":"public"}"#.to_string());

    let redacted_auth = redact_auth_config(&auth);
    assert!(!redacted_auth.url.contains("urlpass"));
    assert_eq!(redacted_auth.headers[0].value, "[REDACTED]");
    let redacted_form_secret = redacted_auth
        .form_fields
        .iter()
        .find(|f| f.key == "client_secret")
        .unwrap();
    assert_eq!(redacted_form_secret.value, "[REDACTED]");
    assert!(
        !redacted_auth
            .body
            .as_deref()
            .unwrap_or("")
            .contains("raw-body-secret")
    );

    let full_input = BenchmarkConfigInput {
        mode: RequestMode::Single,
        url: "https://api.example.com/v1/items/{{missing_var}}".to_string(),
        auth: Some(auth),
        setup_steps: vec![ApiStepInput {
            id: "s_run".to_string(),
            name: "Bad RunSetup".to_string(),
            phase: StepLifecyclePhase::RunSetup,
            use_auth: true,
            enabled: true,
            method: HttpMethod::Get,
            url: "https://api.example.com/v1/{{vu_only_var}}".to_string(),
            headers: Vec::new(),
            body_mode: BodyMode::None,
            body: None,
            body_file: None,
            timeout: None,
            think_time: None,
            extractors: Vec::new(),
            assertions: StepAssertionsInput::default(),
            on_failure: StepFailurePolicy::AbortIteration,
        }],
        ..Default::default()
    };

    let redacted_cfg = redact_config_input(&full_input);
    let redacted_json = serde_json::to_string(&redacted_cfg).unwrap();
    assert!(!redacted_json.contains("urlpass"));
    assert!(!redacted_json.contains("secret-header-val"));
    assert!(!redacted_json.contains("raw-body-secret"));
    assert!(!redacted_json.contains("super-secret-oauth-client-key"));

    let (report, review) = validate_input_with_review(&full_input, None);
    assert!(!report.valid);
    assert!(
        !review.unwrap().valid,
        "out-of-order / missing cross-phase variable references must fail review"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_json_list_by_vu_id_and_variable_only_injection() {
    let server = MockServer::start().await;
    let seen_tenants = Arc::new(Mutex::new(HashSet::new()));

    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "var-only-secret-tok"
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/tenants"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tenants": ["t-zero", "t-one", "t-two"]
        })))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/work"))
        .and(header("x-embedded-token", "var-only-secret-tok"))
        .respond_with({
            let seen_tenants = Arc::clone(&seen_tenants);
            move |req: &Request| {
                // VariableOnly must NOT auto-attach Authorization: Bearer
                if req.headers.contains_key("authorization") {
                    return ResponseTemplate::new(400).set_body_string("unexpected authorization header");
                }
                if let Some(t) = req.headers.get("x-tenant-id").and_then(|v| v.to_str().ok()) {
                    seen_tenants.lock().unwrap().insert(t.to_string());
                }
                ResponseTemplate::new(200).set_body_string("ok")
            }
        })
        .mount(&server)
        .await;

    let mut auth = base_oauth_config(
        &format!("{}/oauth/token", server.uri()),
        AuthScope::RunShared,
    );
    auth.injection = TokenInjection::VariableOnly;
    auth.variable_name = "custom_tok".to_string();

    let input = BenchmarkConfigInput {
        mode: RequestMode::Single,
        url: format!("{}/v1/work", server.uri()),
        headers: vec![
            HeaderEntry {
                name: "X-Embedded-Token".to_string(),
                value: "{{custom_tok}}".to_string(),
                enabled: true,
            },
            HeaderEntry {
                name: "X-Tenant-Id".to_string(),
                value: "{{tenant_id}}".to_string(),
                enabled: true,
            },
        ],
        concurrency: 3,
        duration: "250ms".to_string(),
        auth: Some(auth),
        setup_steps: vec![ApiStepInput {
            id: "fetch_tenants".to_string(),
            name: "Fetch Tenants".to_string(),
            phase: StepLifecyclePhase::RunSetup,
            use_auth: false,
            enabled: true,
            method: HttpMethod::Get,
            url: format!("{}/v1/tenants", server.uri()),
            headers: Vec::new(),
            body_mode: BodyMode::None,
            body: None,
            body_file: None,
            timeout: None,
            think_time: None,
            extractors: vec![StepExtractorInput {
                name: "tenant_id".to_string(),
                source: ExtractorSource::JsonList {
                    path: "$.tenants[*]".to_string(),
                    select: ListSelectionMode::ByVuId,
                },
                required: true,
                sensitive: false,
                fallback: None,
            }],
            assertions: StepAssertionsInput::default(),
            on_failure: StepFailurePolicy::AbortIteration,
        }],
        ..Default::default()
    };

    let config = BenchmarkConfig::from_input(input).expect("compile ByVuId + VariableOnly config");
    let stats = TestController::from_config(config)
        .unwrap()
        .with_signal_handler(false)
        .run()
        .await
        .unwrap();

    assert_eq!(stats.successful_requests, stats.total_requests);
    let tenants = seen_tenants.lock().unwrap();
    assert_eq!(
        tenants.len(),
        3,
        "ByVuId across 3 VUs and 3 items should assign all 3 tenants, got {tenants:?}"
    );
}

#[test]
fn test_auth_config_v1_json_without_source_defaults_to_http_endpoint() {
    let legacy_json = json!({
        "enabled": true,
        "method": "POST",
        "url": "https://auth.example.com/oauth/token",
        "headers": [],
        "body_mode": "none",
        "form_fields": [],
        "token_source": { "type": "json_path", "path": "$.access_token" },
        "variable_name": "access_token",
        "injection": { "type": "bearer_header" },
        "scope": "run_shared",
        "expiry": { "refresh_margin": "30s", "refresh_on_401": true }
    });
    let parsed: AuthConfigInput =
        serde_json::from_value(legacy_json).expect("legacy v1 AuthConfigInput deserializes");
    assert_eq!(parsed.source, AuthSource::HttpEndpoint);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_static_token_literal_and_template_live_dry_run_and_redaction() {
    let api_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/static"))
        .and(header("authorization", "Bearer static-secret-token-xyz"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(&api_server)
        .await;

    let static_auth = AuthConfigInput {
        enabled: true,
        source: AuthSource::StaticToken {
            value: "static-secret-token-xyz".to_string(),
        },
        variable_name: "access_token".to_string(),
        injection: TokenInjection::BearerHeader,
        ..Default::default()
    };

    // Execute auth test
    let test_res = rusty_loader::auth::execute_auth_test(
        &static_auth,
        None,
        Some(&format!("{}/v1/static", api_server.uri())),
        Duration::from_secs(2),
        &std::collections::HashMap::new(),
    )
    .await;
    assert!(test_res.passed, "error: {:?}", test_res.error);
    assert_eq!(test_res.status_code, None);
    assert_eq!(test_res.token_length, Some("static-secret-token-xyz".len()));
    assert!(!serde_json::to_string(&test_res)
        .unwrap()
        .contains("static-secret-token-xyz"));

    // Live run + meta_summary must not leak static token
    let input = BenchmarkConfigInput {
        mode: RequestMode::Single,
        url: format!("{}/v1/static", api_server.uri()),
        concurrency: 2,
        duration: "150ms".to_string(),
        auth: Some(static_auth.clone()),
        ..Default::default()
    };
    let config = BenchmarkConfig::from_input(input.clone()).expect("compile static token config");
    let meta = config.auth_meta().expect("auth meta");
    assert_eq!(meta.method, "STATIC");
    assert_eq!(meta.source_kind.as_deref(), Some("static_token"));
    assert!(!meta.target_preview.contains("static-secret-token-xyz"));

    let dry_run = execute_dry_run(&config).await.expect("dry run");
    assert!(dry_run.completed);
    assert_eq!(dry_run.steps[0].phase, DryRunPhase::Auth);
    assert_eq!(dry_run.steps[0].method, "STATIC");
    assert!(!serde_json::to_string(&dry_run)
        .unwrap()
        .contains("static-secret-token-xyz"));

    let stats = TestController::from_config(config)
        .unwrap()
        .with_signal_handler(false)
        .run()
        .await
        .unwrap();
    assert_eq!(stats.successful_requests, stats.total_requests);

    // Template StaticToken in Sequence mode resolves from initial_variables and survives redaction
    let tpl_input = BenchmarkConfigInput {
        mode: RequestMode::Sequence,
        concurrency: 2,
        duration: "150ms".to_string(),
        auth: Some(AuthConfigInput {
            enabled: true,
            source: AuthSource::StaticToken {
                value: "{{api_tok}}".to_string(),
            },
            variable_name: "access_token".to_string(),
            injection: TokenInjection::BearerHeader,
            ..Default::default()
        }),
        scenario: Some(ScenarioConfigInput {
            base_url: Some(api_server.uri()),
            initial_variables: vec![rusty_loader::scenario::ScenarioVariableInput {
                name: "api_tok".to_string(),
                value: "static-secret-token-xyz".to_string(),
                sensitive: true,
            }],
            steps: vec![ApiStepInput {
                id: "s1".to_string(),
                name: "Call".to_string(),
                enabled: true,
                phase: StepLifecyclePhase::Iteration,
                use_auth: true,
                method: HttpMethod::Get,
                url: "/v1/static".to_string(),
                headers: Vec::new(),
                body_mode: BodyMode::None,
                body: None,
                body_file: None,
                timeout: None,
                think_time: None,
                extractors: Vec::new(),
                assertions: StepAssertionsInput::default(),
                on_failure: StepFailurePolicy::AbortIteration,
            }],
            ..Default::default()
        }),
        ..Default::default()
    };
    let tpl_cfg = BenchmarkConfig::from_input(tpl_input.clone()).expect("compile template static");
    let tpl_dry = execute_dry_run(&tpl_cfg).await.expect("tpl dry run");
    assert!(tpl_dry.completed);

    let redacted_tpl = redact_config_input(&tpl_input);
    let AuthSource::StaticToken { value } = redacted_tpl.auth.unwrap().source else {
        panic!("expected StaticToken");
    };
    assert_eq!(value, "{{api_tok}}");
    let redacted_literal = redact_auth_config(&static_auth);
    let AuthSource::StaticToken { value: lit_val } = redacted_literal.source else {
        panic!("expected StaticToken");
    };
    assert_eq!(lit_val, "[REDACTED]");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_auth_source_file_raw_and_json_and_missing_validation() {
    let api_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/file-raw"))
        .and(header("authorization", "Bearer raw-file-token-42"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(&api_server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/file-json"))
        .and(header("authorization", "Bearer json-file-token-99"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(&api_server)
        .await;

    let raw_file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(raw_file.path(), "  raw-file-token-42\n").unwrap();
    let json_file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(
        json_file.path(),
        r#"{"auth":{"token":"json-file-token-99"}}"#,
    )
    .unwrap();

    // Raw file
    let raw_cfg = BenchmarkConfig::from_input(BenchmarkConfigInput {
        mode: RequestMode::Single,
        url: format!("{}/v1/file-raw", api_server.uri()),
        concurrency: 2,
        duration: "150ms".to_string(),
        auth: Some(AuthConfigInput {
            enabled: true,
            source: AuthSource::File {
                path: raw_file.path().to_path_buf(),
                format: StaticFileFormat::Raw,
                token_source: ExtractorSource::JsonPath {
                    path: "$.access_token".to_string(),
                },
            },
            ..Default::default()
        }),
        ..Default::default()
    })
    .expect("compile raw file auth");
    assert_eq!(raw_cfg.auth_meta().unwrap().method, "FILE");
    let raw_stats = TestController::from_config(raw_cfg)
        .unwrap()
        .with_signal_handler(false)
        .run()
        .await
        .unwrap();
    assert_eq!(raw_stats.successful_requests, raw_stats.total_requests);

    // JSON file
    let json_cfg = BenchmarkConfig::from_input(BenchmarkConfigInput {
        mode: RequestMode::Single,
        url: format!("{}/v1/file-json", api_server.uri()),
        concurrency: 2,
        duration: "150ms".to_string(),
        auth: Some(AuthConfigInput {
            enabled: true,
            source: AuthSource::File {
                path: json_file.path().to_path_buf(),
                format: StaticFileFormat::Json,
                token_source: ExtractorSource::JsonPath {
                    path: "$.auth.token".to_string(),
                },
            },
            ..Default::default()
        }),
        ..Default::default()
    })
    .expect("compile json file auth");
    let json_dry = execute_dry_run(&json_cfg).await.unwrap();
    assert!(json_dry.completed);
    assert!(!serde_json::to_string(&json_dry)
        .unwrap()
        .contains("json-file-token-99"));

    // Missing file fails validation
    let missing_input = BenchmarkConfigInput {
        mode: RequestMode::Single,
        url: format!("{}/v1/file-raw", api_server.uri()),
        auth: Some(AuthConfigInput {
            enabled: true,
            source: AuthSource::File {
                path: "/nonexistent/rusty-loader-missing-token.txt".into(),
                format: StaticFileFormat::Raw,
                token_source: ExtractorSource::JsonPath {
                    path: "$.access_token".to_string(),
                },
            },
            ..Default::default()
        }),
        ..Default::default()
    };
    let (report, _) = validate_input_with_review(&missing_input, None);
    assert!(!report.valid);
    assert!(report.field_errors.contains_key("auth.source.path"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_auth_source_env_var_live_dry_run_and_missing_warning() {
    let api_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/env"))
        .and(header("authorization", "Bearer env-secret-token-77"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(&api_server)
        .await;

    const SET_VAR: &str = "RL_TEST_ENV_TOKEN_LIVE_1";
    const MISSING_VAR: &str = "RL_TEST_ENV_TOKEN_MISSING_2";
    std::env::set_var(SET_VAR, "env-secret-token-77");
    std::env::remove_var(MISSING_VAR);

    let set_input = BenchmarkConfigInput {
        mode: RequestMode::Single,
        url: format!("{}/v1/env", api_server.uri()),
        concurrency: 2,
        duration: "150ms".to_string(),
        auth: Some(AuthConfigInput {
            enabled: true,
            source: AuthSource::EnvVar {
                name: SET_VAR.to_string(),
            },
            ..Default::default()
        }),
        ..Default::default()
    };
    let cfg = BenchmarkConfig::from_input(set_input).expect("compile env auth");
    assert_eq!(cfg.auth_meta().unwrap().method, "ENV");
    let dry = execute_dry_run(&cfg).await.unwrap();
    assert!(dry.completed);
    assert!(!serde_json::to_string(&dry)
        .unwrap()
        .contains("env-secret-token-77"));

    let stats = TestController::from_config(cfg)
        .unwrap()
        .with_signal_handler(false)
        .run()
        .await
        .unwrap();
    assert_eq!(stats.successful_requests, stats.total_requests);

    // Missing env var produces validation warning and fails execute_auth_test cleanly
    let missing_auth = AuthConfigInput {
        enabled: true,
        source: AuthSource::EnvVar {
            name: MISSING_VAR.to_string(),
        },
        ..Default::default()
    };
    let (report, _) = validate_input_with_review(
        &BenchmarkConfigInput {
            mode: RequestMode::Single,
            url: format!("{}/v1/env", api_server.uri()),
            auth: Some(missing_auth.clone()),
            ..Default::default()
        },
        None,
    );
    assert!(report.valid);
    assert!(report
        .warnings
        .iter()
        .any(|w| w.contains(MISSING_VAR)));

    let test_res = rusty_loader::auth::execute_auth_test(
        &missing_auth,
        None,
        None,
        Duration::from_secs(2),
        &std::collections::HashMap::new(),
    )
    .await;
    assert!(!test_res.passed);
    assert!(test_res.error.unwrap_or_default().contains(MISSING_VAR));

    std::env::remove_var(SET_VAR);
}

#[test]
fn test_bearer_header_conflict_warnings_and_template_preserving_redaction() {
    let bearer_auth = AuthConfigInput {
        enabled: true,
        source: AuthSource::StaticToken {
            value: "tok-123".to_string(),
        },
        injection: TokenInjection::BearerHeader,
        ..Default::default()
    };

    // 1. Sequence mode: default_headers Authorization + use_auth=true step Authorization warn;
    //    use_auth=false step does NOT warn.
    let seq_conflict = BenchmarkConfigInput {
        mode: RequestMode::Sequence,
        auth: Some(bearer_auth.clone()),
        scenario: Some(ScenarioConfigInput {
            base_url: Some("https://api.example.com".to_string()),
            default_headers: vec![HeaderEntry {
                name: "Authorization".to_string(),
                value: "Bearer {{bearer_token}}".to_string(),
                enabled: true,
            }],
            steps: vec![
                ApiStepInput {
                    id: "s1".to_string(),
                    name: "Protected".to_string(),
                    enabled: true,
                    phase: StepLifecyclePhase::Iteration,
                    use_auth: true,
                    method: HttpMethod::Get,
                    url: "/protected".to_string(),
                    headers: vec![HeaderEntry {
                        name: "Authorization".to_string(),
                        value: "Bearer literal".to_string(),
                        enabled: true,
                    }],
                    body_mode: BodyMode::None,
                    body: None,
                    body_file: None,
                    timeout: None,
                    think_time: None,
                    extractors: Vec::new(),
                    assertions: StepAssertionsInput::default(),
                    on_failure: StepFailurePolicy::AbortIteration,
                },
                ApiStepInput {
                    id: "s2".to_string(),
                    name: "Public".to_string(),
                    enabled: true,
                    phase: StepLifecyclePhase::Iteration,
                    use_auth: false,
                    method: HttpMethod::Get,
                    url: "/public".to_string(),
                    headers: vec![HeaderEntry {
                        name: "Authorization".to_string(),
                        value: "Basic xyz".to_string(),
                        enabled: true,
                    }],
                    body_mode: BodyMode::None,
                    body: None,
                    body_file: None,
                    timeout: None,
                    think_time: None,
                    extractors: Vec::new(),
                    assertions: StepAssertionsInput::default(),
                    on_failure: StepFailurePolicy::AbortIteration,
                },
            ],
            ..Default::default()
        }),
        ..Default::default()
    };
    let (report, _) = validate_input_with_review(&seq_conflict, None);
    let conflict_warnings: Vec<_> = report
        .warnings
        .iter()
        .filter(|w| w.contains("Redundant Authorization header"))
        .collect();
    assert_eq!(conflict_warnings.len(), 2, "warnings: {:?}", report.warnings);

    // 2. VariableOnly does NOT emit BearerHeader conflict warning
    let mut var_only_input = seq_conflict.clone();
    var_only_input.auth.as_mut().unwrap().injection = TokenInjection::VariableOnly;
    let (vo_report, _) = validate_input_with_review(&var_only_input, None);
    assert!(!vo_report
        .warnings
        .iter()
        .any(|w| w.contains("Redundant Authorization header")));

    // 3. Single mode warns on Authorization header with BearerHeader auth
    let single_conflict = BenchmarkConfigInput {
        mode: RequestMode::Single,
        url: "https://api.example.com/v1".to_string(),
        headers: vec![HeaderEntry {
            name: "Authorization".to_string(),
            value: "Bearer manual".to_string(),
            enabled: true,
        }],
        auth: Some(bearer_auth),
        ..Default::default()
    };
    let (s_report, _) = validate_input_with_review(&single_conflict, None);
    assert!(s_report
        .warnings
        .iter()
        .any(|w| w.contains("Redundant Authorization header")));

    // 4. Template-preserving redaction across headers, form fields, JSON bodies, and vars
    assert!(rusty_loader::scenario::is_template_only_value("{{access_token}}"));
    assert!(rusty_loader::scenario::is_template_only_value("Bearer {{access_token}}"));
    assert!(rusty_loader::scenario::is_template_only_value("Basic {{basic_auth}}"));
    assert!(rusty_loader::scenario::is_template_only_value("session={{sid}}; csrf={{cid}}"));
    assert!(!rusty_loader::scenario::is_template_only_value("Bearer sk-live-123"));
    assert!(!rusty_loader::scenario::is_template_only_value("Bearer secret-{{tok}}"));
    assert!(!rusty_loader::scenario::is_template_only_value("Bearer {{tok}}-secret"));
    assert!(!rusty_loader::scenario::is_template_only_value("REPLACE_WITH_BEARER_TOKEN"));

    let mut auth = base_oauth_config("https://auth.example.com/token", AuthScope::RunShared);
    auth.headers = vec![
        HeaderEntry {
            name: "Authorization".to_string(),
            value: "Bearer {{access_token}}".to_string(),
            enabled: true,
        },
        HeaderEntry {
            name: "X-API-Key".to_string(),
            value: "Bearer secret-{{tok}}".to_string(),
            enabled: true,
        },
    ];
    auth.form_fields.push(AuthFormField {
        key: "client_secret".to_string(),
        value: "{{client_secret}}".to_string(),
        sensitive: true,
        enabled: true,
    });
    auth.body_mode = AuthBodyMode::RawJson;
    auth.body = Some(
        r#"{"client_secret":"{{client_secret}}","api_key":"real-secret-key"}"#.to_string(),
    );
    let red_auth = redact_auth_config(&auth);
    assert_eq!(red_auth.headers[0].value, "Bearer {{access_token}}");
    assert_eq!(red_auth.headers[1].value, "[REDACTED]");
    assert_eq!(red_auth.form_fields[2].value, "[REDACTED]"); // literal secret
    assert_eq!(red_auth.form_fields[3].value, "{{client_secret}}"); // template preserved
    let red_body: serde_json::Value =
        serde_json::from_str(red_auth.body.as_deref().unwrap()).unwrap();
    assert_eq!(red_body["client_secret"], "{{client_secret}}");
    assert_eq!(red_body["api_key"], "[REDACTED]");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_preflight_single_event_and_seed_vars_with_incomplete_downstream_step() {
    use rusty_loader::scenario::{
        execute_preflight_test, render_preflight_report, PreflightEventPhase, PreflightEventStatus,
        PreflightTarget, PreflightTestOptions,
    };

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("set-cookie", "sid=super-secret-cookie")
                .set_body_json(json!({
                    "access_token": "tok-preflight-secret-999",
                    "expires_in": 300
                })),
        )
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/items/42"))
        .and(header("authorization", "Bearer tok-preflight-secret-999"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("x-request-id", "req-abc")
                .insert_header("set-cookie", "session=resp-secret-cookie")
                .set_body_json(json!({
                    "id": 42,
                    "echo_secret": "seed-secret-value-xyz",
                    "echo_token": "tok-preflight-secret-999"
                })),
        )
        .mount(&server)
        .await;

    let input = BenchmarkConfigInput {
        mode: RequestMode::Sequence,
        auth: Some(AuthConfigInput {
            enabled: true,
            source: AuthSource::HttpEndpoint,
            method: HttpMethod::Post,
            url: "/oauth/token".to_string(),
            variable_name: "access_token".to_string(),
            injection: TokenInjection::BearerHeader,
            scope: AuthScope::RunShared,
            ..Default::default()
        }),
        scenario: Some(ScenarioConfigInput {
            base_url: Some(server.uri()),
            steps: vec![
                ApiStepInput {
                    id: "fetch_item".to_string(),
                    name: "Fetch Item".to_string(),
                    enabled: true,
                    phase: StepLifecyclePhase::Iteration,
                    use_auth: true,
                    method: HttpMethod::Get,
                    url: "/v1/items/{{seed_id}}".to_string(),
                    headers: Vec::new(),
                    body_mode: BodyMode::None,
                    body: None,
                    body_file: None,
                    timeout: None,
                    think_time: None,
                    extractors: Vec::new(),
                    assertions: StepAssertionsInput::default(),
                    on_failure: StepFailurePolicy::AbortIteration,
                },
                // Intentionally incomplete downstream step (empty URL)
                ApiStepInput {
                    id: "incomplete_downstream".to_string(),
                    name: "Incomplete Downstream".to_string(),
                    enabled: true,
                    phase: StepLifecyclePhase::Iteration,
                    use_auth: true,
                    method: HttpMethod::Post,
                    url: String::new(),
                    headers: Vec::new(),
                    body_mode: BodyMode::None,
                    body: None,
                    body_file: None,
                    timeout: None,
                    think_time: None,
                    extractors: Vec::new(),
                    assertions: StepAssertionsInput::default(),
                    on_failure: StepFailurePolicy::AbortIteration,
                },
            ],
            ..Default::default()
        }),
        ..Default::default()
    };

    let mut seed_vars = std::collections::HashMap::new();
    seed_vars.insert("seed_id".to_string(), "42".to_string());
    seed_vars.insert("api_secret".to_string(), "seed-secret-value-xyz".to_string());

    let out = execute_preflight_test(
        &input,
        &PreflightTarget::SingleEvent {
            phase: PreflightEventPhase::Iteration,
            step_id: Some("fetch_item".to_string()),
        },
        &PreflightTestOptions {
            include_auth: true,
            seed_vars,
            ..Default::default()
        },
    )
    .await
    .expect("single-event preflight should succeed despite incomplete downstream step");

    assert!(out.report.completed);
    assert_eq!(out.report.passed_count, 2); // Auth + fetch_item
    assert_eq!(out.report.failed_count, 0);
    assert_eq!(out.report.events.len(), 2);
    assert_eq!(out.report.events[0].status, PreflightEventStatus::Passed);
    assert_eq!(out.report.events[1].status, PreflightEventStatus::Passed);
    assert_eq!(out.report.events[1].trace.status_code, Some(200));
    assert_eq!(
        out.report.events[1]
            .trace
            .response_headers
            .get("x-request-id")
            .map(String::as_str),
        Some("req-abc")
    );
    assert_eq!(
        out.report.events[1]
            .trace
            .response_headers
            .get("set-cookie")
            .map(String::as_str),
        Some("[REDACTED]")
    );

    // Strict redaction across serialized JSON and CLI table output
    let serialized = serde_json::to_string(&out.report).unwrap();
    let rendered = render_preflight_report(&out.report);
    for secret in [
        "tok-preflight-secret-999",
        "seed-secret-value-xyz",
        "super-secret-cookie",
        "resp-secret-cookie",
    ] {
        assert!(!serialized.contains(secret), "JSON leaked secret: {secret}");
        assert!(!rendered.contains(secret), "CLI table leaked secret: {secret}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_preflight_all_events_async_run_shared_per_vu_and_auth_failure_blocking() {
    use rusty_loader::scenario::{
        execute_preflight_test, PreflightEventStatus, PreflightTarget, PreflightTestOptions,
    };

    let server = MockServer::start().await;
    let auth_hits = Arc::new(AtomicUsize::new(0));
    let auth_hits_clone = Arc::clone(&auth_hits);
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .respond_with(move |_req: &wiremock::Request| {
            let n = auth_hits_clone.fetch_add(1, Ordering::SeqCst) + 1;
            ResponseTemplate::new(200).set_body_json(json!({
                "access_token": format!("tok-vu-{n}")
            }))
        })
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/v1/setup"))
        .respond_with(ResponseTemplate::new(200).set_body_string("setup-ok"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/protected"))
        .respond_with(ResponseTemplate::new(200).set_body_string("protected-ok"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/public"))
        .respond_with(ResponseTemplate::new(200).set_body_string("public-ok"))
        .mount(&server)
        .await;

    let make_input = |scope: AuthScope, auth_url: &str| BenchmarkConfigInput {
        mode: RequestMode::Sequence,
        auth: Some(AuthConfigInput {
            enabled: true,
            source: AuthSource::HttpEndpoint,
            method: HttpMethod::Post,
            url: auth_url.to_string(),
            variable_name: "access_token".to_string(),
            injection: TokenInjection::BearerHeader,
            scope,
            ..Default::default()
        }),
        setup_steps: vec![ApiStepInput {
            id: "setup_1".to_string(),
            name: "Seed Setup".to_string(),
            enabled: true,
            phase: StepLifecyclePhase::RunSetup,
            use_auth: true,
            method: HttpMethod::Get,
            url: "/v1/setup".to_string(),
            headers: Vec::new(),
            body_mode: BodyMode::None,
            body: None,
            body_file: None,
            timeout: None,
            think_time: None,
            extractors: Vec::new(),
            assertions: StepAssertionsInput::default(),
            on_failure: StepFailurePolicy::AbortIteration,
        }],
        scenario: Some(ScenarioConfigInput {
            base_url: Some(server.uri()),
            steps: vec![
                ApiStepInput {
                    id: "iter_auth".to_string(),
                    name: "Protected Step".to_string(),
                    enabled: true,
                    phase: StepLifecyclePhase::Iteration,
                    use_auth: true,
                    method: HttpMethod::Get,
                    url: "/v1/protected".to_string(),
                    headers: Vec::new(),
                    body_mode: BodyMode::None,
                    body: None,
                    body_file: None,
                    timeout: None,
                    think_time: None,
                    extractors: Vec::new(),
                    assertions: StepAssertionsInput::default(),
                    on_failure: StepFailurePolicy::AbortIteration,
                },
                ApiStepInput {
                    id: "iter_public".to_string(),
                    name: "Public Step".to_string(),
                    enabled: true,
                    phase: StepLifecyclePhase::Iteration,
                    use_auth: false,
                    method: HttpMethod::Get,
                    url: "/v1/public".to_string(),
                    headers: Vec::new(),
                    body_mode: BodyMode::None,
                    body: None,
                    body_file: None,
                    timeout: None,
                    think_time: None,
                    extractors: Vec::new(),
                    assertions: StepAssertionsInput::default(),
                    on_failure: StepFailurePolicy::AbortIteration,
                },
            ],
            ..Default::default()
        }),
        ..Default::default()
    };

    // 1. RunShared: auth acquired once, shared across all probes
    let shared_out = execute_preflight_test(
        &make_input(AuthScope::RunShared, "/oauth/token"),
        &PreflightTarget::AllEventsAsync,
        &PreflightTestOptions::default(),
    )
    .await
    .expect("RunShared async preflight");
    assert!(shared_out.report.completed);
    assert_eq!(shared_out.report.passed_count, 4); // auth + setup_1 + iter_auth + iter_public
    assert_eq!(shared_out.report.failed_count, 0);
    assert_eq!(shared_out.report.skipped_count, 0);
    assert_eq!(auth_hits.load(Ordering::SeqCst), 1);

    // 2. PerVu: auth acquired once for VU #0 + once per use_auth=true probe (2 probes) = 3 total
    auth_hits.store(0, Ordering::SeqCst);
    let per_vu_out = execute_preflight_test(
        &make_input(AuthScope::PerVu, "/oauth/token"),
        &PreflightTarget::AllEventsAsync,
        &PreflightTestOptions::default(),
    )
    .await
    .expect("PerVu async preflight");
    assert!(per_vu_out.report.completed);
    assert_eq!(per_vu_out.report.passed_count, 4);
    assert_eq!(auth_hits.load(Ordering::SeqCst), 3);

    // 3. Auth failure blocks use_auth=true events, while use_auth=false still passes
    Mock::given(method("POST"))
        .and(path("/oauth/fail"))
        .respond_with(ResponseTemplate::new(401).set_body_string("invalid_client"))
        .mount(&server)
        .await;

    let fail_out = execute_preflight_test(
        &make_input(AuthScope::RunShared, "/oauth/fail"),
        &PreflightTarget::AllEventsAsync,
        &PreflightTestOptions::default(),
    )
    .await
    .expect("failing auth async preflight");
    assert!(!fail_out.report.completed);
    assert_eq!(fail_out.report.failed_count, 1); // auth failed
    assert_eq!(fail_out.report.skipped_count, 2); // setup_1 + iter_auth blocked
    assert_eq!(fail_out.report.passed_count, 1); // iter_public still ran & passed
    assert_eq!(fail_out.report.events[0].status, PreflightEventStatus::Failed);
    assert_eq!(fail_out.report.events[1].status, PreflightEventStatus::Blocked);
    assert_eq!(fail_out.report.events[2].status, PreflightEventStatus::Blocked);
    assert_eq!(fail_out.report.events[3].status, PreflightEventStatus::Passed);
}
