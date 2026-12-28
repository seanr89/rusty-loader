use std::io::Write;

use rusty_loader::auth::{AuthSource, TokenInjection};
use rusty_loader::cli::HttpMethod;
use rusty_loader::config::{redact_config_input, validate_input_with_review, BenchmarkConfig, BodyMode};
use rusty_loader::openapi::{
    generate_config_from_file, generate_config_from_str, inspect_openapi_file,
    inspect_openapi_str, sanitize_var_name, OpenApiAuthStrategy, OpenApiError,
    OpenApiGenerateOptions, OpenApiSecurityKind, OpenApiTargetMode, MAX_OPENAPI_SPEC_BYTES,
};
use rusty_loader::scenario::{execute_dry_run, DryRunPhase, RequestMode, StatusExpectation};
use tempfile::NamedTempFile;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const ORDERS_OPENAPI_30_YAML: &str = r###"
openapi: 3.0.3
info:
  title: Orders Service API
  version: 2.1.0
servers:
  - url: https://{env}.orders.example.com:{port}/v1
    description: Regional API
    variables:
      env:
        default: staging
        enum: [staging, prod]
      port:
        default: "8443"
security:
  - BearerAuth: []
paths:
  /health:
    get:
      operationId: getHealth
      summary: Health check
      tags: [Ops]
      security: []
      responses:
        "200":
          description: OK
  /users/{user-id}/orders:
    parameters:
      - $ref: "#/components/parameters/UserIdPath"
    post:
      operationId: createOrder
      summary: Create order
      tags: [Orders]
      parameters:
        - name: dryRun
          in: query
          required: false
          schema:
            type: boolean
            default: false
        - name: X-Tenant
          in: header
          required: true
          schema:
            type: string
            example: acme
        - name: debug_session
          in: cookie
          required: false
          schema:
            type: string
            default: sess_1
      requestBody:
        $ref: "#/components/requestBodies/CreateOrderBody"
      responses:
        "201":
          description: Created
        "202":
          description: Accepted
  /orders/{orderId}:
    get:
      operationId: getOrder
      summary: Fetch order
      tags: [Orders]
      parameters:
        - name: orderId
          in: path
          required: true
          schema:
            type: string
            format: uuid
        - name: expand
          in: query
          required: true
          schema:
            type: string
            enum: [items, summary]
      responses:
        "200":
          description: Order detail
    options:
      responses:
        "204":
          description: Preflight
components:
  securitySchemes:
    BearerAuth:
      type: http
      scheme: bearer
    ApiKeyHeader:
      type: apiKey
      in: header
      name: X-API-Key
  parameters:
    UserIdPath:
      name: user-id
      in: path
      required: true
      schema:
        type: string
        example: usr_42
  requestBodies:
    CreateOrderBody:
      required: true
      content:
        application/json:
          schema:
            $ref: "#/components/schemas/OrderCreate"
  schemas:
    OrderBase:
      type: object
      properties:
        currency:
          type: string
          default: USD
    OrderCreate:
      allOf:
        - $ref: "#/components/schemas/OrderBase"
        - type: object
          properties:
            amount:
              type: integer
              minimum: 25
            customerEmail:
              type: string
              format: email
            choice:
              oneOf:
                - type: "null"
                - type: object
                  properties:
                    code:
                      type: string
                      const: EXPRESS
"###;

#[test]
fn test_inspect_openapi_30_yaml_servers_vars_warnings() {
    let catalog = inspect_openapi_str(ORDERS_OPENAPI_30_YAML, Some("yaml"))
        .expect("should parse OpenAPI 3.0 YAML");

    assert_eq!(catalog.spec_version, "3.0.3");
    assert_eq!(catalog.title, "Orders Service API");
    assert_eq!(catalog.version, "2.1.0");
    assert_eq!(catalog.servers.len(), 1);
    assert_eq!(
        catalog.servers[0].resolved_url,
        "https://staging.orders.example.com:8443/v1"
    );
    assert_eq!(catalog.servers[0].variables.len(), 2);

    assert_eq!(catalog.operations.len(), 3);
    assert_eq!(catalog.tags, vec!["Ops", "Orders"]);
    assert!(catalog
        .warnings
        .iter()
        .any(|w| w.code == "unsupported_method" && w.location.contains("OPTIONS")));

    let create_op = catalog
        .operations
        .iter()
        .find(|o| o.operation_id.as_deref() == Some("createOrder"))
        .expect("createOrder present");
    assert_eq!(create_op.method, HttpMethod::Post);
    assert_eq!(
        create_op.expected_status,
        StatusExpectation::Exact {
            codes: vec![201, 202]
        }
    );
    assert_eq!(create_op.request_body_media_type.as_deref(), Some("application/json"));

    let preview_json: serde_json::Value = serde_json::from_str(
        create_op
            .request_body_preview
            .as_deref()
            .expect("synthesized body preview"),
    )
    .expect("preview is valid JSON");
    assert_eq!(preview_json["currency"], "USD");
    assert_eq!(preview_json["amount"], 25);
    assert_eq!(preview_json["customerEmail"], "loadtest@example.com");
    assert_eq!(preview_json["choice"]["code"], "EXPRESS");
}

#[test]
fn test_openapi_31_json_nullable_const_examples_and_sibling_ref() {
    let spec_31 = serde_json::json!({
        "openapi": "3.1.0",
        "info": { "title": "Modern 3.1 API", "version": "1.0" },
        "servers": [{ "url": "https://api31.example.com" }],
        "components": {
            "securitySchemes": {
                "OAuth": {
                    "type": "oauth2",
                    "flows": {
                        "clientCredentials": {
                            "tokenUrl": "https://auth.example.com/oauth/token",
                            "scopes": { "read": "Read" }
                        }
                    }
                }
            },
            "schemas": {
                "BaseItem": {
                    "type": "object",
                    "properties": {
                        "kind": { "const": "widget" },
                        "label": { "type": ["string", "null"], "examples": ["primary-widget"] }
                    }
                }
            }
        },
        "security": [{ "OAuth": ["read"] }],
        "paths": {
            "/items": {
                "post": {
                    "operationId": "createItem",
                    "requestBody": {
                        "content": {
                            "application/json": {
                                "schema": {
                                    "$ref": "#/components/schemas/BaseItem",
                                    "description": "3.1 sibling keyword"
                                }
                            }
                        }
                    },
                    "responses": {
                        "2XX": { "description": "Any success" }
                    }
                }
            }
        }
    });

    let raw = serde_json::to_string(&spec_31).unwrap();
    let res = generate_config_from_str(
        &raw,
        Some("json"),
        &OpenApiGenerateOptions {
            target_mode: OpenApiTargetMode::Sequence,
            ..Default::default()
        },
    )
    .expect("OpenAPI 3.1 JSON should generate cleanly");

    assert_eq!(res.catalog.spec_version, "3.1.0");
    assert_eq!(res.catalog.security_schemes[0].kind, OpenApiSecurityKind::OAuth2);
    assert_eq!(
        res.catalog.security_schemes[0].oauth_token_url.as_deref(),
        Some("https://auth.example.com/oauth/token")
    );

    let sc = res.config.scenario.expect("sequence generated");
    assert_eq!(sc.steps.len(), 1);
    assert_eq!(sc.steps[0].assertions.status, StatusExpectation::Any2xx);
    // Auto strategy uses oauth_token_url when present
    let auth = res.config.auth.expect("oauth auth configured");
    assert!(auth.enabled);
    assert_eq!(auth.source, AuthSource::HttpEndpoint);
    assert_eq!(auth.url, "https://auth.example.com/oauth/token");
    assert!(sc.default_headers.is_empty());
    let body: serde_json::Value =
        serde_json::from_str(sc.steps[0].body.as_deref().unwrap()).unwrap();
    assert_eq!(body["kind"], "widget");
    assert_eq!(body["label"], "primary-widget");
}

#[test]
fn test_cycles_external_refs_swagger_20_and_oversized_guardrails() {
    // 1. Cyclic $ref + external $ref + unsupported multipart body
    let tricky_yaml = r###"
openapi: 3.0.1
info:
  title: Edge Cases
  version: 0.1.0
paths:
  /nodes:
    post:
      operationId: createNode
      requestBody:
        content:
          application/json:
            schema:
              $ref: "#/components/schemas/Node"
      responses:
        "200":
          description: ok
  /upload:
    post:
      operationId: uploadFile
      requestBody:
        content:
          multipart/form-data:
            schema:
              type: object
      responses:
        "204":
          description: uploaded
  /ext:
    post:
      operationId: extRef
      requestBody:
        content:
          application/json:
            schema:
              $ref: "https://evil.internal.example/schema.json#/Root"
      responses:
        "200":
          description: ok
components:
  schemas:
    Node:
      type: object
      properties:
        name:
          type: string
        children:
          type: array
          items:
            $ref: "#/components/schemas/Node"
"###;

    let catalog = inspect_openapi_str(tricky_yaml, Some("yaml"))
        .expect("cycles and external refs must not panic or fail");
    assert!(catalog
        .warnings
        .iter()
        .any(|w| w.code == "external_ref_skipped"));
    assert!(catalog
        .warnings
        .iter()
        .any(|w| w.code == "unsupported_media_type"));

    let node_op = catalog
        .operations
        .iter()
        .find(|o| o.operation_id.as_deref() == Some("createNode"))
        .unwrap();
    let parsed_body: serde_json::Value =
        serde_json::from_str(node_op.request_body_preview.as_deref().unwrap()).unwrap();
    assert!(parsed_body.is_object());

    // 2. Swagger 2.0 returns explicit actionable error
    let swagger2 = r#"{"swagger":"2.0","info":{"title":"Legacy","version":"1.0"},"paths":{}}"#;
    let err = inspect_openapi_str(swagger2, Some("json")).unwrap_err();
    assert!(matches!(err, OpenApiError::UnsupportedVersion(_)));
    assert!(err.to_string().contains("Swagger 2.0"));

    // 3. Oversized payload rejected before parsing
    let huge = "a".repeat(MAX_OPENAPI_SPEC_BYTES + 1);
    let size_err = inspect_openapi_str(&huge, Some("yaml")).unwrap_err();
    assert!(matches!(size_err, OpenApiError::SpecTooLarge { .. }));
}

#[test]
fn test_single_vs_sequence_mapping_sanitization_security_and_redaction() {
    assert_eq!(sanitize_var_name("user-id"), "user_id");
    assert_eq!(sanitize_var_name("1stItem"), "v_1st_item");
    assert_eq!(sanitize_var_name("__vu_id"), "param_vu_id");

    // 1. Single Request mode substitutes concrete values directly
    let single_res = generate_config_from_str(
        ORDERS_OPENAPI_30_YAML,
        Some("yaml"),
        &OpenApiGenerateOptions {
            target_mode: OpenApiTargetMode::Auto,
            selected_operations: vec!["createOrder".to_string()],
            include_optional_params: true,
            ..Default::default()
        },
    )
    .expect("single op auto mode");
    assert_eq!(single_res.config.mode, RequestMode::Single);
    assert_eq!(single_res.config.method, HttpMethod::Post);
    assert_eq!(
        single_res.config.url,
        "https://staging.orders.example.com:8443/v1/users/usr_42/orders?dryRun=false"
    );
    assert_eq!(single_res.config.body_mode, BodyMode::Raw);
    // Auto strategy routes Bearer auth to AuthConfigInput(StaticToken) without duplicating Authorization header
    let single_auth = single_res.config.auth.expect("single auth configured");
    assert!(single_auth.enabled);
    assert!(matches!(single_auth.source, AuthSource::StaticToken { .. }));
    assert!(!single_res
        .config
        .headers
        .iter()
        .any(|h| h.name.eq_ignore_ascii_case("authorization")));
    assert!(single_res
        .config
        .headers
        .iter()
        .any(|h| h.name == "Cookie" && h.value.contains("debug_session=sess_1")));

    // 2. Sequence mode with mixed auth (public /health + authenticated createOrder & getOrder)
    let seq_res = generate_config_from_str(
        ORDERS_OPENAPI_30_YAML,
        Some("yaml"),
        &OpenApiGenerateOptions {
            target_mode: OpenApiTargetMode::Sequence,
            selected_operations: vec![
                "GET /health".to_string(),
                "createOrder".to_string(),
                "GET:/orders/{orderId}".to_string(),
            ],
            include_optional_params: false,
            ..Default::default()
        },
    )
    .expect("sequence generation");

    let sc = seq_res.config.scenario.as_ref().expect("scenario");
    assert_eq!(sc.steps.len(), 3);
    // Auto strategy uses AuthConfigInput(StaticToken) + TokenInjection::BearerHeader with zero conflicting Authorization headers
    let seq_auth = seq_res.config.auth.as_ref().expect("sequence auth configured");
    assert!(seq_auth.enabled);
    assert!(matches!(seq_auth.source, AuthSource::StaticToken { .. }));
    assert_eq!(seq_auth.injection, TokenInjection::BearerHeader);
    assert!(sc.default_headers.is_empty());
    assert!(!sc.steps[0].use_auth);
    assert!(sc.steps[1].use_auth);
    assert!(sc.steps
        .iter()
        .all(|st| !st.headers.iter().any(|h| h.name.eq_ignore_ascii_case("authorization"))));
    // Path parameter {user-id} sanitized to {{user_id}} and query braces preserved unencoded
    assert_eq!(sc.steps[1].url, "/users/{{user_id}}/orders");
    assert_eq!(sc.steps[2].url, "/orders/{{order_id}}?expand={{expand}}");

    // Literal static token is redacted cleanly
    let redacted = redact_config_input(&seq_res.config);
    let AuthSource::StaticToken { value } = redacted.auth.unwrap().source else {
        panic!("expected StaticToken");
    };
    assert_eq!(value, "[REDACTED]");

    let (report, _) = validate_input_with_review(&seq_res.config, None);
    assert!(report.valid, "errors: {:?}", report.field_errors);
    assert!(!report
        .warnings
        .iter()
        .any(|w| w.contains("Redundant Authorization header")));
}

#[tokio::test]
async fn test_generated_openapi_sequence_executes_dry_run_against_mock_server() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/health"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/users/usr_42/orders"))
        .and(header("x-tenant", "acme"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({ "id": "ord_1" })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/orders/00000000-0000-0000-0000-000000000001"))
        .and(query_param("expand", "items"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({ "status": "open" })))
        .mount(&server)
        .await;

    let mut tmp = NamedTempFile::with_suffix(".yaml").unwrap();
    write!(tmp, "{ORDERS_OPENAPI_30_YAML}").unwrap();

    let catalog = inspect_openapi_file(tmp.path()).unwrap();
    assert_eq!(catalog.operations.len(), 3);

    let generated = generate_config_from_file(
        tmp.path(),
        &OpenApiGenerateOptions {
            target_mode: OpenApiTargetMode::Sequence,
            server_url: Some(format!("{}/v1", server.uri())),
            selected_operations: vec![
                "getHealth".to_string(),
                "createOrder".to_string(),
                "getOrder".to_string(),
            ],
            ..Default::default()
        },
    )
    .expect("generate from file");

    let cfg = BenchmarkConfig::from_input(generated.config).expect("compile generated scenario");
    let trace = execute_dry_run(&cfg).await.expect("dry run executes");
    assert!(trace.completed, "trace failed: {:?}", trace.steps);
    // Auth (StaticToken) + 3 iteration steps
    assert_eq!(trace.steps.len(), 4);
    assert_eq!(trace.steps[0].phase, DryRunPhase::Auth);
    assert!(trace.steps.iter().all(|s| s.passed));
}

#[test]
fn test_openapi_auth_strategies_and_login_candidate_detection() {
    let spec_yaml = r###"
openapi: 3.0.3
info:
  title: Auth Demo
  version: 1.0.0
servers:
  - url: https://demo.example.com
security:
  - BearerAuth: []
paths:
  /v1/auth/login:
    post:
      operationId: loginUser
      summary: Sign in
      security: []
      requestBody:
        content:
          application/json:
            schema:
              type: object
              properties:
                username:
                  type: string
                  example: alice
                password:
                  type: string
                  example: secret
      responses:
        "200":
          description: ok
  /v1/items:
    get:
      operationId: listItems
      responses:
        "200":
          description: ok
components:
  securitySchemes:
    BearerAuth:
      type: http
      scheme: bearer
"###;

    let catalog = inspect_openapi_str(spec_yaml, Some("yaml")).expect("inspect spec");
    assert_eq!(catalog.auth_candidates.len(), 1);
    assert_eq!(catalog.auth_candidates[0].path, "/v1/auth/login");

    // 1. Auto emits auth_candidate_detected warning and uses StaticToken
    let auto_res = generate_config_from_str(
        spec_yaml,
        Some("yaml"),
        &OpenApiGenerateOptions {
            target_mode: OpenApiTargetMode::Sequence,
            selected_operations: vec!["listItems".to_string()],
            auth_strategy: OpenApiAuthStrategy::Auto,
            ..Default::default()
        },
    )
    .expect("auto gen");
    assert!(matches!(
        auto_res.config.auth.as_ref().unwrap().source,
        AuthSource::StaticToken { .. }
    ));
    assert!(auto_res
        .warnings
        .iter()
        .any(|w| w.code == "auth_candidate_detected"));

    // 2. DynamicEndpoint with explicit token_url
    let dyn_res = generate_config_from_str(
        spec_yaml,
        Some("yaml"),
        &OpenApiGenerateOptions {
            target_mode: OpenApiTargetMode::Sequence,
            selected_operations: vec!["listItems".to_string()],
            auth_strategy: OpenApiAuthStrategy::DynamicEndpoint {
                token_url: Some("https://auth.custom.example/token".to_string()),
            },
            ..Default::default()
        },
    )
    .expect("dynamic gen");
    let dyn_auth = dyn_res.config.auth.unwrap();
    assert_eq!(dyn_auth.source, AuthSource::HttpEndpoint);
    assert_eq!(dyn_auth.url, "https://auth.custom.example/token");

    // 3. Promoting login operation via auth_operation copies path and body
    let promoted = generate_config_from_str(
        spec_yaml,
        Some("yaml"),
        &OpenApiGenerateOptions {
            target_mode: OpenApiTargetMode::Sequence,
            selected_operations: vec!["listItems".to_string()],
            auth_strategy: OpenApiAuthStrategy::DynamicEndpoint { token_url: None },
            auth_operation: Some("loginUser".to_string()),
            ..Default::default()
        },
    )
    .expect("promoted gen");
    let p_auth = promoted.config.auth.unwrap();
    assert_eq!(p_auth.source, AuthSource::HttpEndpoint);
    assert_eq!(p_auth.url, "/v1/auth/login");
    assert!(p_auth.body.as_deref().unwrap().contains("alice"));

    // 4. StaticToken explicit
    let static_res = generate_config_from_str(
        spec_yaml,
        Some("yaml"),
        &OpenApiGenerateOptions {
            target_mode: OpenApiTargetMode::Sequence,
            selected_operations: vec!["listItems".to_string()],
            auth_strategy: OpenApiAuthStrategy::StaticToken,
            ..Default::default()
        },
    )
    .expect("static gen");
    assert!(matches!(
        static_res.config.auth.unwrap().source,
        AuthSource::StaticToken { .. }
    ));

    // 5. None emits no auth and no Authorization placeholders
    let none_res = generate_config_from_str(
        spec_yaml,
        Some("yaml"),
        &OpenApiGenerateOptions {
            target_mode: OpenApiTargetMode::Sequence,
            selected_operations: vec!["listItems".to_string()],
            auth_strategy: OpenApiAuthStrategy::None,
            ..Default::default()
        },
    )
    .expect("none gen");
    assert!(none_res.config.auth.is_none());
    let none_sc = none_res.config.scenario.unwrap();
    assert!(none_sc.default_headers.is_empty());
    assert!(none_sc.initial_variables.is_empty());
    assert!(none_sc.steps[0].headers.is_empty());
}
