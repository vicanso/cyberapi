//! End-to-end subprocess tests for `cyberapi-cli run --server ... --token ... --project ...`.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use cyberapi_core::assertions::{Assertion, Extraction, Op, Subject};
use cyberapi_core::model::{
    ApiSetting, Collection, Environment, HttpMethod, HttpRequest, KvParam, ProjectSettings, Variable, VariableCategory,
};
use cyberapi_core::run_plan::{RunPlan, RunPlanStep};
use cyberapi_core::sync::ProjectConfig;
use cyberapi_core::{CollectionId, EnvironmentId, ItemId, VariableId};
use cyberapi_store_bridge::{CLI_PROJECT_PATH, CliProjectRequest, CliProjectSnapshot};
use serde_json::json;
use std::process::Command;
use std::sync::{Arc, Mutex};

const TEST_TOKEN: &str = "cat_e2e_bridge_token_999";
const SECRET_ONE: &str = "super-secret-value-123";
const SECRET_TWO: &str = "env-secret-value-456";

#[derive(Clone, Default)]
struct MockState {
    captured_headers: Arc<Mutex<Vec<(String, String)>>>,
    echo_secret_in_body: bool,
    snapshot: Arc<Mutex<Option<CliProjectSnapshot>>>,
}

async fn cli_project_handler(
    State(state): State<MockState>,
    headers: HeaderMap,
    Json(req): Json<CliProjectRequest>,
) -> impl IntoResponse {
    let auth = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if auth != format!("Bearer {TEST_TOKEN}") {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "an MCP token header is required" })),
        )
            .into_response();
    }
    let snapshot = state
        .snapshot
        .lock()
        .expect("snapshot lock")
        .clone()
        .expect("snapshot configured");
    let needle = req.project.trim();
    if needle == "Ambiguous" {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "error": format!(
                    "multiple projects match \"Ambiguous\": {} (Ambiguous), 01OTHER0000000000000000002 (Ambiguous); pass the project id instead",
                    snapshot.collection.id
                )
            })),
        )
            .into_response();
    }
    if needle != snapshot.collection.id.as_str() && !needle.eq_ignore_ascii_case(&snapshot.collection.name) {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": format!("project {needle:?} not found") })),
        )
            .into_response();
    }
    (StatusCode::OK, Json(snapshot)).into_response()
}

async fn mock_login() -> impl IntoResponse {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json")],
        r#"{"session":"tok-99"}"#,
    )
}

async fn mock_echo(State(state): State<MockState>, headers: HeaderMap) -> impl IntoResponse {
    let mut captured = state.captured_headers.lock().expect("headers lock");
    for (k, v) in &headers {
        if let Ok(val) = v.to_str() {
            captured.push((k.as_str().to_string(), val.to_string()));
        }
    }
    if state.echo_secret_in_body {
        (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            format!(r#"{{"leaked":"{SECRET_ONE}"}}"#),
        )
    } else {
        (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            r#"{"ok":true}"#.to_string(),
        )
    }
}

fn build_fixture_snapshot(api_base: &str, fail_assertion_with_secret: bool) -> CliProjectSnapshot {
    let cid = CollectionId::new("01JCLIRM_COL_0000000000001");
    let env_id = EnvironmentId::new("01JCLIRM_ENV_0000000000001");
    let login_id = ItemId::new("01JCLIRM_API_LOGIN_0000001");
    let echo_id = ItemId::new("01JCLIRM_API_ECHO__0000002");
    let host_var_id = VariableId::new("01JCLIRM_VAR_HOST000000001");
    let sec_one_id = VariableId::new("01JCLIRM_VAR_SEC1000000002");
    let sec_two_id = VariableId::new("01JCLIRM_VAR_SEC2000000003");

    let echo_assertions = if fail_assertion_with_secret {
        vec![Assertion {
            enabled: true,
            subject: Subject::Json,
            target: "$.leaked".into(),
            op: Op::Equals,
            expected: "not-a-secret".into(),
            ..Default::default()
        }]
    } else {
        vec![Assertion {
            enabled: true,
            subject: Subject::Status,
            op: Op::Equals,
            expected: "200".into(),
            ..Default::default()
        }]
    };

    let config = ProjectConfig {
        name: "Remote Demo".into(),
        description: "E2E test project".into(),
        environments: vec![Environment {
            id: env_id.clone(),
            collection: cid.clone(),
            name: "staging".into(),
            ..Default::default()
        }],
        variables: vec![
            Variable {
                id: host_var_id,
                collection: cid.clone(),
                category: VariableCategory::Environment,
                name: "HOST".into(),
                value: api_base.into(),
                enabled: true,
                environment: Some(env_id),
                created_at: Default::default(),
                updated_at: Default::default(),
            },
            Variable {
                id: sec_one_id.clone(),
                collection: cid.clone(),
                category: VariableCategory::Environment,
                name: "api-secret".into(),
                value: String::new(),
                enabled: true,
                environment: None,
                created_at: Default::default(),
                updated_at: Default::default(),
            },
            Variable {
                id: sec_two_id.clone(),
                collection: cid.clone(),
                category: VariableCategory::Environment,
                name: "EXTRA_SECRET".into(),
                value: String::new(),
                enabled: true,
                environment: None,
                created_at: Default::default(),
                updated_at: Default::default(),
            },
        ],
        apis: vec![
            ApiSetting {
                id: login_id.clone(),
                collection: cid.clone(),
                name: "Login".into(),
                request: HttpRequest {
                    method: HttpMethod::Post,
                    uri: "{{HOST}}/login".into(),
                    extractions: vec![Extraction {
                        name: "session".into(),
                        subject: Subject::Json,
                        target: "$.session".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                ..Default::default()
            },
            ApiSetting {
                id: echo_id.clone(),
                collection: cid.clone(),
                name: "Echo".into(),
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: "{{HOST}}/echo?s={{api-secret}}".into(),
                    headers: vec![
                        KvParam {
                            key: "X-Api-Secret".into(),
                            value: "{{api-secret}}".into(),
                            enabled: true,
                            ..Default::default()
                        },
                        KvParam {
                            key: "X-Extra".into(),
                            value: "{{EXTRA_SECRET}}".into(),
                            enabled: true,
                            ..Default::default()
                        },
                        KvParam {
                            key: "X-Session".into(),
                            value: format!("{{{{g({login_id}, session)}}}}"),
                            enabled: true,
                            ..Default::default()
                        },
                    ],
                    assertions: echo_assertions,
                    ..Default::default()
                },
                ..Default::default()
            },
        ],
        // Put Echo before Login in top_order so only --plan runs Login first (or triggers prereq).
        top_order: vec![echo_id.clone(), login_id.clone()],
        settings: ProjectSettings {
            secret_variables: vec![sec_one_id, sec_two_id],
            run_plans: vec![RunPlan {
                id: "01JCLIRM_PLAN0000000000001".into(),
                name: "Smoke Flow".into(),
                steps: vec![
                    RunPlanStep {
                        id: "s1".into(),
                        api: login_id,
                        enabled: true,
                        ..Default::default()
                    },
                    RunPlanStep {
                        id: "s2".into(),
                        api: echo_id,
                        enabled: true,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }],
            ..Default::default()
        },
        ..Default::default()
    };

    CliProjectSnapshot {
        collection: Collection {
            id: cid,
            name: "Remote Demo".into(),
            revision: 3,
            ..Default::default()
        },
        revision: 3,
        config,
    }
}

async fn spawn_servers(echo_secret_in_body: bool) -> (std::net::SocketAddr, MockState) {
    let state = MockState {
        echo_secret_in_body,
        ..Default::default()
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let snapshot = build_fixture_snapshot(&format!("http://{addr}"), echo_secret_in_body);
    *state.snapshot.lock().expect("lock") = Some(snapshot);

    let router = Router::new()
        .route(&format!("/cyberapi{CLI_PROJECT_PATH}"), post(cli_project_handler))
        .route("/login", post(mock_login))
        .route("/echo", get(mock_echo))
        .with_state(state.clone());
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (addr, state)
}

#[test]
fn cli_runs_remote_server_project_with_secrets_masked_across_stdout_junit_and_html() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("rt");
    let (addr, state) = runtime.block_on(spawn_servers(false));
    let tmp = tempfile::tempdir().expect("tempdir");
    let junit_path = tmp.path().join("results.xml");
    let html_path = tmp.path().join("report.html");
    let cli_bin = env!("CARGO_BIN_EXE_cyberapi-cli");

    let output = Command::new(cli_bin)
        .args([
            "run",
            "--server",
            &format!("http://{addr}/cyberapi/"),
            "--token",
            TEST_TOKEN,
            "--project",
            "remote demo",
            "--plan",
            "Smoke Flow",
            "--env",
            "staging",
            "--secret",
            &format!("api-secret={SECRET_ONE}"),
            "--junit",
        ])
        .arg(&junit_path)
        .arg("--html")
        .arg(&html_path)
        .env("CYBERAPI_SECRET_EXTRA_SECRET", SECRET_TWO)
        .env_remove("CYBERAPI_SERVER")
        .env_remove("CYBERAPI_TOKEN")
        .output()
        .expect("run cyberapi-cli");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stdout={stdout}\nstderr={stderr}");

    // Mock API actually received the injected secret headers and prerequisite session token.
    let captured = state.captured_headers.lock().expect("headers").clone();
    assert!(
        captured.iter().any(|(k, v)| k == "x-api-secret" && v == SECRET_ONE),
        "expected x-api-secret={SECRET_ONE}, got {captured:?}"
    );
    assert!(
        captured.iter().any(|(k, v)| k == "x-extra" && v == SECRET_TWO),
        "expected x-extra={SECRET_TWO}, got {captured:?}"
    );
    assert!(
        captured.iter().any(|(k, v)| k == "x-session" && v == "tok-99"),
        "expected prerequisite session header, got {captured:?}"
    );

    // Neither secrets nor token appear in stdout, stderr, JUnit XML, or HTML report.
    let junit = std::fs::read_to_string(&junit_path).expect("read junit");
    let html = std::fs::read_to_string(&html_path).expect("read html");
    assert!(junit.contains("testsuite name=\"Remote Demo\""), "{junit}");
    assert!(html.contains("Remote Demo"), "{html}");
    for text in [&*stdout, &*stderr, &junit, &html] {
        assert!(!text.contains(SECRET_ONE), "secret 1 leaked: {text}");
        assert!(!text.contains(SECRET_TWO), "secret 2 leaked: {text}");
        assert!(!text.contains(TEST_TOKEN), "token leaked: {text}");
    }
    assert!(
        stdout.contains("••••"),
        "expected masked secret in URL output: {stdout}"
    );

    // Verify env-based CYBERAPI_SERVER + CYBERAPI_TOKEN + --resolve against server host.
    let env_run = Command::new(cli_bin)
        .args([
            "run",
            "--project",
            "01JCLIRM_COL_0000000000001",
            "--plan",
            "01JCLIRM_PLAN0000000000001",
            "--env",
            "staging",
            "--resolve",
            &format!("bridge.invalid:{}:127.0.0.1", addr.port()),
            "--secret",
            &format!("api-secret={SECRET_ONE}"),
        ])
        .env(
            "CYBERAPI_SERVER",
            format!("http://bridge.invalid:{}/cyberapi", addr.port()),
        )
        .env("CYBERAPI_TOKEN", TEST_TOKEN)
        .env("CYBERAPI_SECRET_EXTRA_SECRET", SECRET_TWO)
        .output()
        .expect("run env cyberapi-cli");
    assert!(
        env_run.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&env_run.stdout),
        String::from_utf8_lossy(&env_run.stderr)
    );
}

#[test]
fn cli_masks_secrets_even_when_assertion_failure_actual_echoes_secret() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("rt");
    let (addr, _state) = runtime.block_on(spawn_servers(true));
    let tmp = tempfile::tempdir().expect("tempdir");
    let junit_path = tmp.path().join("fail.xml");
    let html_path = tmp.path().join("fail.html");
    let cli_bin = env!("CARGO_BIN_EXE_cyberapi-cli");

    let output = Command::new(cli_bin)
        .args([
            "run",
            "--server",
            &format!("http://{addr}/cyberapi"),
            "--token",
            TEST_TOKEN,
            "--project",
            "Remote Demo",
            "--plan",
            "Smoke Flow",
            "--env",
            "staging",
            "--secret",
            &format!("api-secret={SECRET_ONE}"),
            "--junit",
        ])
        .arg(&junit_path)
        .arg("--html")
        .arg(&html_path)
        .env("CYBERAPI_SECRET_EXTRA_SECRET", SECRET_TWO)
        .env_remove("CYBERAPI_SERVER")
        .env_remove("CYBERAPI_TOKEN")
        .output()
        .expect("run cyberapi-cli");

    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let junit = std::fs::read_to_string(&junit_path).expect("junit");
    let html = std::fs::read_to_string(&html_path).expect("html");
    for text in [&*stdout, &*stderr, &junit, &html] {
        assert!(!text.contains(SECRET_ONE), "secret leaked in failed run: {text}");
        assert!(!text.contains(TEST_TOKEN), "token leaked in failed run: {text}");
    }
    assert!(stdout.contains("was ••••"), "expected masked failure detail: {stdout}");
    assert!(junit.contains("was ••••"), "expected masked failure in junit: {junit}");
    assert!(html.contains("was ••••"), "expected masked failure in html: {html}");
}

#[test]
fn cli_exits_with_code_2_on_invalid_args_and_bridge_errors_without_leaking_token() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("rt");
    let (addr, _state) = runtime.block_on(spawn_servers(false));
    let cli_bin = env!("CARGO_BIN_EXE_cyberapi-cli");
    let base_url = format!("http://{addr}/cyberapi");

    // 1. Combining file + --server -> exit code 2.
    let combined = Command::new(cli_bin)
        .args(["run", "project.json", "--server", &base_url])
        .env_remove("CYBERAPI_SERVER")
        .env_remove("CYBERAPI_TOKEN")
        .output()
        .expect("combined");
    assert_eq!(combined.status.code(), Some(2));

    // 2. Missing --token -> exit code 2.
    let missing_tok = Command::new(cli_bin)
        .args(["run", "--server", &base_url, "--project", "Remote Demo"])
        .env_remove("CYBERAPI_SERVER")
        .env_remove("CYBERAPI_TOKEN")
        .output()
        .expect("missing token");
    assert_eq!(missing_tok.status.code(), Some(2));

    // 3. Invalid token -> HTTP 401 -> exit code 2 and token not printed.
    let bad_tok = "cat_wrong_secret_token_do_not_print";
    let unauth = Command::new(cli_bin)
        .args([
            "run",
            "--server",
            &base_url,
            "--token",
            bad_tok,
            "--project",
            "Remote Demo",
        ])
        .env_remove("CYBERAPI_SERVER")
        .env_remove("CYBERAPI_TOKEN")
        .output()
        .expect("unauth");
    assert_eq!(unauth.status.code(), Some(2));
    let unauth_err = String::from_utf8_lossy(&unauth.stderr);
    assert!(unauth_err.contains("401"), "{unauth_err}");
    assert!(!unauth_err.contains(bad_tok), "token leaked in stderr: {unauth_err}");

    // 4. Ambiguous name -> HTTP 400 disambiguation -> exit code 2.
    let ambig = Command::new(cli_bin)
        .args([
            "run",
            "--server",
            &base_url,
            "--token",
            TEST_TOKEN,
            "--project",
            "Ambiguous",
        ])
        .env_remove("CYBERAPI_SERVER")
        .env_remove("CYBERAPI_TOKEN")
        .output()
        .expect("ambiguous");
    assert_eq!(ambig.status.code(), Some(2));
    let ambig_err = String::from_utf8_lossy(&ambig.stderr);
    assert!(
        ambig_err.contains("01JCLIRM_COL_0000000000001 (Ambiguous)"),
        "{ambig_err}"
    );
    assert!(!ambig_err.contains(TEST_TOKEN), "token leaked in stderr: {ambig_err}");

    // 5. Missing project -> HTTP 404 -> exit code 2.
    let missing = Command::new(cli_bin)
        .args([
            "run",
            "--server",
            &base_url,
            "--token",
            TEST_TOKEN,
            "--project",
            "DoesNotExist",
        ])
        .env_remove("CYBERAPI_SERVER")
        .env_remove("CYBERAPI_TOKEN")
        .output()
        .expect("missing");
    assert_eq!(missing.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("404"));
}
