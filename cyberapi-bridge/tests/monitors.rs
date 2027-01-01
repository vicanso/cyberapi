//! End-to-end integration tests for G7 scheduled monitors on `Bridge`:
//! cron scheduling (`tick_monitors`), manual `MonitorsTrigger`, encrypted monitor
//! credentials, OAuth 2.0 Client Credentials + AuthorizationCode skip, secret
//! masking in failure alerts, and Passing <-> Failing webhook transitions.

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Request, StatusCode, header};
use axum::routing::{get, post};
use cyberapi_bridge::{Bridge, MonitorOptions};
use cyberapi_core::Timestamp;
use cyberapi_core::assertions::{Assertion, Op, Subject};
use cyberapi_core::auth::Auth;
use cyberapi_core::model::{ApiCategory, ApiSetting, HttpMethod, HttpRequest, KvParam, Variable, VariableCategory};
use cyberapi_core::monitor::{ChannelInput, ChannelKind, MonitorHealth, MonitorInput, MonitorsSnapshot};
use cyberapi_core::oauth::{ClientAuth, Grant, OAuth2};
use cyberapi_core::run_record::{RunRecord, StepStatus};
use cyberapi_core::sync::ProjectConfig;
use cyberapi_core::version::MODEL;
use cyberapi_core::{ItemId, VariableId};
use cyberapi_http::{NativeEngine, TargetPolicy};
use cyberapi_store::NewCollection;
use cyberapi_store_bridge::{Call, MODEL_HEADER, Reply, STORE_PATH};
use cyberapi_store_sql::SqlStore;
use http_body_util::BodyExt as _;
use ipnet::IpNet;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tower::ServiceExt as _;

const SETUP_TOKEN: &str = "monitor-setup";

async fn isolated_store(name_prefix: &str) -> Option<SqlStore> {
    let Ok(url) = std::env::var("CYBERAPI_TEST_POSTGRES") else {
        eprintln!("skipped: CYBERAPI_TEST_POSTGRES is not set");
        return None;
    };
    sqlx::any::install_default_drivers();
    let name = format!("{name_prefix}_{}", ulid::Ulid::generate().to_string().to_lowercase());
    let admin = sqlx::AnyPool::connect(&url).await.expect("connect");
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&admin)
        .await
        .expect("create test database");
    let (server, _) = url.rsplit_once('/').expect("db in url");
    Some(
        SqlStore::connect(&format!("{server}/{name}"))
            .await
            .expect("connect isolated db"),
    )
}

async fn setup_admin(app: &Router) -> String {
    let body = json!({
        "token": SETUP_TOKEN,
        "name": "ann",
        "displayName": "Ann",
        "password": "password-123"
    })
    .to_string();
    let req = Request::builder()
        .method("POST")
        .uri("/v1/setup")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))
        .expect("request");
    let resp = app.clone().oneshot(req).await.expect("setup");
    assert_eq!(resp.status(), StatusCode::OK);
    let cookie = resp
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .expect("session cookie");
    cookie.split(';').next().expect("cookie pair").to_string()
}

async fn store_rpc<T: serde::de::DeserializeOwned>(app: &Router, cookie: &str, call: Call) -> T {
    let body = serde_json::to_vec(&call).expect("serialize");
    let req = Request::builder()
        .method("POST")
        .uri(STORE_PATH)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::COOKIE, cookie)
        .header(MODEL_HEADER, MODEL.to_string())
        .body(Body::from(body))
        .expect("request");
    let resp = app.clone().oneshot(req).await.expect("store rpc");
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.expect("body").to_bytes();
    let reply: Reply = serde_json::from_slice(&bytes).expect("reply");
    match reply {
        Reply::Ok(val) => serde_json::from_value(val).expect("decode value"),
        Reply::Err(err) => panic!("unexpected store error: {err:?}"),
    }
}

#[derive(Clone)]
struct MockState {
    failing: Arc<AtomicBool>,
    api_hits: Arc<Mutex<Vec<Option<String>>>>,
    webhooks: Arc<Mutex<Vec<Value>>>,
}

async fn oauth_token_handler() -> axum::Json<Value> {
    axum::Json(json!({
        "access_token": "oauth-access-xyz",
        "token_type": "Bearer",
        "expires_in": 3600
    }))
}

async fn target_check_handler(State(state): State<MockState>, headers: HeaderMap) -> (StatusCode, axum::Json<Value>) {
    let auth = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let api_key = headers
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    state.api_hits.lock().expect("hits").push(auth.clone());
    if api_key.as_deref() != Some("super-secret-cred") || auth.as_deref() != Some("Bearer oauth-access-xyz") {
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(json!({ "ok": false, "echo": api_key })),
        );
    }
    if state.failing.load(Ordering::SeqCst) {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(json!({ "status": "down_super-secret-cred" })),
        )
    } else {
        (StatusCode::OK, axum::Json(json!({ "status": "ok" })))
    }
}

async fn webhook_handler(State(state): State<MockState>, axum::Json(payload): axum::Json<Value>) -> StatusCode {
    state.webhooks.lock().expect("webhooks").push(payload);
    StatusCode::OK
}

#[tokio::test]
async fn postgres_monitors_execute_and_notify_on_state_change() {
    let Some(store) = isolated_store("mon_e2e_pg").await else {
        return;
    };

    let mock_state = MockState {
        failing: Arc::new(AtomicBool::new(false)),
        api_hits: Arc::new(Mutex::new(Vec::new())),
        webhooks: Arc::new(Mutex::new(Vec::new())),
    };
    let mock_router = Router::new()
        .route("/oauth/token", post(oauth_token_handler))
        .route("/check", get(target_check_handler))
        .route("/hook", post(webhook_handler))
        .with_state(mock_state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock server");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, mock_router).await;
    });
    let base = format!("http://{addr}");

    let temp_dir = tempfile::tempdir().expect("tempdir");
    let key_path = temp_dir.path().join("monitor.key");
    std::fs::write(&key_path, "a5".repeat(32)).expect("write hex key");

    let loopback: IpNet = "127.0.0.1/32".parse().expect("cidr");
    let engine = Arc::new(NativeEngine::new(
        tokio::runtime::Handle::current(),
        TargetPolicy::PublicOnly {
            allowed: vec![loopback],
        },
    ));
    let bridge = Bridge::new(store, engine, SETUP_TOKEN.into(), false, String::new(), 16)
        .with_monitors(MonitorOptions {
            key_file: Some(key_path),
            min_interval_secs: 300,
            keep_runs: 10,
            public_url: Some("https://api.example.test/cyberapi".into()),
        })
        .expect("configure monitors");
    let app = bridge.router(None);
    let cookie = setup_admin(&app).await;

    let collection: cyberapi_core::model::Collection = store_rpc(
        &app,
        &cookie,
        Call::CollectionsCreate {
            input: NewCollection {
                name: "Orders".into(),
                ..Default::default()
            },
        },
    )
    .await;

    let secret_var_id = VariableId::new("01VARSECRET000000000000001");
    let api_cc_id = ItemId::new("01APICC0000000000000000001");
    let api_authcode_id = ItemId::new("01APIAUTH00000000000000002");

    let oauth_cc = OAuth2 {
        grant: Grant::ClientCredentials,
        token_url: format!("{base}/oauth/token"),
        client_id: "svc".into(),
        client_secret: "{{MON_KEY}}".into(),
        client_auth: ClientAuth::Body,
        ..Default::default()
    };

    let oauth_pkce = OAuth2 {
        grant: Grant::AuthorizationCode,
        authorization_url: format!("{base}/authorize"),
        token_url: format!("{base}/oauth/token"),
        client_id: "web".into(),
        ..Default::default()
    };

    let mut config = ProjectConfig {
        name: "Orders".into(),
        apis: vec![
            ApiSetting {
                id: api_cc_id.clone(),
                collection: collection.id.clone(),
                name: "Check Service".into(),
                category: ApiCategory::Http,
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: format!("{base}/check"),
                    headers: vec![KvParam {
                        key: "X-Api-Key".into(),
                        value: "{{MON_KEY}}".into(),
                        enabled: true,
                        ..Default::default()
                    }],
                    auth: Auth::OAuth2(Box::new(oauth_cc)),
                    assertions: vec![Assertion {
                        enabled: true,
                        subject: Subject::Json,
                        target: "$.status".into(),
                        op: Op::Equals,
                        expected: "ok".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                ..Default::default()
            },
            ApiSetting {
                id: api_authcode_id,
                collection: collection.id.clone(),
                name: "User Login".into(),
                category: ApiCategory::Http,
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: format!("{base}/me"),
                    auth: Auth::OAuth2(Box::new(oauth_pkce)),
                    ..Default::default()
                },
                ..Default::default()
            },
        ],
        top_order: vec![api_cc_id.clone(), ItemId::new("01APIAUTH00000000000000002")],
        variables: vec![Variable {
            id: secret_var_id.clone(),
            collection: collection.id.clone(),
            category: VariableCategory::Custom,
            name: "MON_KEY".into(),
            value: String::new(),
            enabled: true,
            environment: None,
            created_at: Timestamp::default(),
            updated_at: Timestamp::default(),
        }],
        ..Default::default()
    };
    config.settings.secret_variables = vec![secret_var_id.clone()];
    let _: u64 = store_rpc(
        &app,
        &cookie,
        Call::TreeReplace {
            collection: collection.id.clone(),
            config,
            base: None,
        },
    )
    .await;

    let channel: cyberapi_core::monitor::NotificationChannel = store_rpc(
        &app,
        &cookie,
        Call::ChannelsCreate {
            collection: collection.id.clone(),
            input: ChannelInput {
                name: "Alerts Webhook".into(),
                kind: ChannelKind::Webhook,
                url: format!("{base}/hook"),
                on_monitor: true,
                on_project_change: false,
                enabled: true,
            },
        },
    )
    .await;

    let mut creds = BTreeMap::new();
    creds.insert(secret_var_id, "super-secret-cred".into());
    let monitor: cyberapi_core::monitor::Monitor = store_rpc(
        &app,
        &cookie,
        Call::MonitorsCreate {
            collection: collection.id.clone(),
            input: MonitorInput {
                name: "Orders Watch".into(),
                cron: "*/5 * * * *".into(),
                channel_ids: vec![channel.id.clone()],
                enabled: true,
                set_credentials: creds,
                ..Default::default()
            },
        },
    )
    .await;

    // Run 1: initial Passing -> no notification sent, PKCE step marked Skipped.
    let run1: RunRecord = store_rpc(
        &app,
        &cookie,
        Call::MonitorsTrigger {
            collection: collection.id.clone(),
            id: monitor.id.clone(),
        },
    )
    .await;
    assert_eq!(run1.passed, 1);
    assert_eq!(run1.failed, 0);
    assert_eq!(run1.skipped, 1);
    assert_eq!(run1.steps[1].outcome, StepStatus::Skipped);
    assert!(
        run1.steps[1]
            .error
            .as_deref()
            .is_some_and(|msg| msg.contains("browser"))
    );
    assert!(mock_state.webhooks.lock().expect("webhooks").is_empty());

    // Run 2: service fails -> webhook notification fired with masked secret + deep link.
    mock_state.failing.store(true, Ordering::SeqCst);
    let due_at = Timestamp::parse_lenient("2099-01-01T00:00:00Z");
    let executed = bridge.tick_monitors(due_at).await.expect("tick failing");
    assert_eq!(executed, 1);
    {
        let sent = mock_state.webhooks.lock().expect("webhooks");
        assert_eq!(sent.len(), 1);
        let payload_str = sent[0].to_string();
        assert!(!payload_str.contains("super-secret-cred"));
        assert!(payload_str.contains("••••"));
        assert_eq!(sent[0]["transition"], "failing");
        assert!(
            sent[0]["url"]
                .as_str()
                .is_some_and(|u| u.starts_with("https://api.example.test/cyberapi/#project="))
        );
    }

    // Run 3: still failing -> NO duplicate notification.
    let _: RunRecord = store_rpc(
        &app,
        &cookie,
        Call::MonitorsTrigger {
            collection: collection.id.clone(),
            id: monitor.id.clone(),
        },
    )
    .await;
    assert_eq!(mock_state.webhooks.lock().expect("webhooks").len(), 1);

    // Run 4: recovers -> notification fires with "recovered".
    mock_state.failing.store(false, Ordering::SeqCst);
    let _: RunRecord = store_rpc(
        &app,
        &cookie,
        Call::MonitorsTrigger {
            collection: collection.id.clone(),
            id: monitor.id.clone(),
        },
    )
    .await;
    {
        let sent = mock_state.webhooks.lock().expect("webhooks");
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1]["transition"], "recovered");
    }

    let snap: MonitorsSnapshot = store_rpc(
        &app,
        &cookie,
        Call::MonitorsLoad {
            collection: collection.id.clone(),
        },
    )
    .await;
    assert_eq!(snap.monitors[0].last_status, Some(MonitorHealth::Passing));
    let runs: Vec<RunRecord> = store_rpc(
        &app,
        &cookie,
        Call::RunsSummaries {
            collection: collection.id,
            monitor: Some(monitor.id),
        },
    )
    .await;
    assert_eq!(runs.len(), 4);
}

#[tokio::test]
async fn postgres_monitor_executes_saved_run_plan_and_conditions() {
    use cyberapi_core::assertions::Extraction;
    use cyberapi_core::model::ProjectSettings;
    use cyberapi_core::run_plan::{RunPlan, RunPlanStep, StepCondition};

    let Some(store) = isolated_store("mon_plan_pg").await else {
        return;
    };

    let hit_order = Arc::new(Mutex::new(Vec::<String>::new()));
    let hit_order_srv = hit_order.clone();
    let mock_router = Router::new()
        .route(
            "/step1",
            post({
                let hits = hit_order_srv.clone();
                move || {
                    let hits = hits.clone();
                    async move {
                        hits.lock().expect("hits").push("step1".into());
                        (StatusCode::OK, axum::Json(json!({ "token": "abc" })))
                    }
                }
            }),
        )
        .route(
            "/step2",
            get({
                let hits = hit_order_srv.clone();
                move || {
                    let hits = hits.clone();
                    async move {
                        hits.lock().expect("hits").push("step2".into());
                        (StatusCode::OK, axum::Json(json!({ "ok": true })))
                    }
                }
            }),
        )
        .route(
            "/skipped",
            get({
                let hits = hit_order_srv;
                move || {
                    let hits = hits.clone();
                    async move {
                        hits.lock().expect("hits").push("skipped".into());
                        (StatusCode::OK, axum::Json(json!({ "ok": true })))
                    }
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock server");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, mock_router).await;
    });
    let base = format!("http://{addr}");

    let temp_dir = tempfile::tempdir().expect("tempdir");
    let key_path = temp_dir.path().join("monitor.key");
    std::fs::write(&key_path, "b7".repeat(32)).expect("write hex key");

    let loopback: IpNet = "127.0.0.1/32".parse().expect("cidr");
    let engine = Arc::new(NativeEngine::new(
        tokio::runtime::Handle::current(),
        TargetPolicy::PublicOnly {
            allowed: vec![loopback],
        },
    ));
    let bridge = Bridge::new(store, engine, SETUP_TOKEN.into(), false, String::new(), 16)
        .with_monitors(MonitorOptions {
            key_file: Some(key_path),
            min_interval_secs: 300,
            keep_runs: 10,
            public_url: None,
        })
        .expect("configure monitors");
    let app = bridge.router(None);
    let cookie = setup_admin(&app).await;

    let collection: cyberapi_core::model::Collection = store_rpc(
        &app,
        &cookie,
        Call::CollectionsCreate {
            input: NewCollection {
                name: "PlanMon".into(),
                ..Default::default()
            },
        },
    )
    .await;

    let s1 = ItemId::new("01MONP_S100000000000000001");
    let s2 = ItemId::new("01MONP_S200000000000000002");
    let s3 = ItemId::new("01MONP_S300000000000000003");
    let plan_id = "01MONP_PLAN000000000000001".to_string();

    let config = ProjectConfig {
        name: "PlanMon".into(),
        apis: vec![
            ApiSetting {
                id: s1.clone(),
                collection: collection.id.clone(),
                name: "Get Token".into(),
                request: HttpRequest {
                    method: HttpMethod::Post,
                    uri: format!("{base}/step1"),
                    extractions: vec![Extraction {
                        name: "tok".into(),
                        subject: Subject::Json,
                        target: "$.token".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                ..Default::default()
            },
            ApiSetting {
                id: s2.clone(),
                collection: collection.id.clone(),
                name: "Use Token".into(),
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: format!("{base}/step2"),
                    assertions: vec![Assertion {
                        enabled: true,
                        subject: Subject::Status,
                        op: Op::Equals,
                        expected: "200".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                ..Default::default()
            },
            ApiSetting {
                id: s3.clone(),
                collection: collection.id.clone(),
                name: "Should Skip".into(),
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: format!("{base}/skipped"),
                    ..Default::default()
                },
                ..Default::default()
            },
        ],
        // Deliberately opposite of plan order.
        top_order: vec![s3.clone(), s2.clone(), s1.clone()],
        settings: ProjectSettings {
            run_plans: vec![RunPlan {
                id: plan_id.clone(),
                name: "Ordered Smoke".into(),
                bail: true,
                steps: vec![
                    RunPlanStep {
                        id: "st1".into(),
                        api: s1,
                        enabled: true,
                        condition: StepCondition::Always,
                    },
                    RunPlanStep {
                        id: "st2".into(),
                        api: s3,
                        enabled: true,
                        condition: StepCondition::VarMissing { name: "tok".into() },
                    },
                    RunPlanStep {
                        id: "st3".into(),
                        api: s2,
                        enabled: true,
                        condition: StepCondition::VarExists { name: "tok".into() },
                    },
                ],
                ..Default::default()
            }],
            ..Default::default()
        },
        ..Default::default()
    };
    let _: u64 = store_rpc(
        &app,
        &cookie,
        Call::TreeReplace {
            collection: collection.id.clone(),
            config,
            base: None,
        },
    )
    .await;

    let monitor: cyberapi_core::monitor::Monitor = store_rpc(
        &app,
        &cookie,
        Call::MonitorsCreate {
            collection: collection.id.clone(),
            input: MonitorInput {
                name: "Plan Cron".into(),
                plan_id: Some(plan_id.clone()),
                cron: "*/5 * * * *".into(),
                enabled: true,
                bail: true,
                ..Default::default()
            },
        },
    )
    .await;
    assert_eq!(monitor.plan_id.as_deref(), Some(plan_id.as_str()));

    let run: RunRecord = store_rpc(
        &app,
        &cookie,
        Call::MonitorsTrigger {
            collection: collection.id.clone(),
            id: monitor.id.clone(),
        },
    )
    .await;
    assert_eq!(run.target_name, "Ordered Smoke");
    assert_eq!(run.total, 3);
    assert_eq!(run.passed, 2);
    assert_eq!(run.failed, 0);
    assert_eq!(run.skipped, 1);
    assert_eq!(run.steps[0].outcome, StepStatus::Passed);
    assert_eq!(run.steps[1].outcome, StepStatus::Skipped);
    assert_eq!(run.steps[2].outcome, StepStatus::Passed);
    assert_eq!(*hit_order.lock().expect("hits"), ["step1", "step2"]);
}
