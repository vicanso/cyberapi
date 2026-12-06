//! End-to-end integration tests for R16a server-project sync notifications:
//! webhook delivery on `TreeReplace` and `TreeMerge`, channel filtering
//! (`on_project_change` & `enabled`), G8 diff counts, deep-link URLs, secret
//! exclusion, and zero alerts on non-sync writes or no-op replacements.

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{Request, StatusCode, header};
use axum::routing::post;
use cyberapi_bridge::{Bridge, MonitorOptions};
use cyberapi_core::model::{
    ApiCategory, ApiSetting, Folder, HttpMethod, HttpRequest, KvParam, Variable, VariableCategory,
};
use cyberapi_core::monitor::{ChannelInput, ChannelKind};
use cyberapi_core::response::HttpResponse;
use cyberapi_core::sync::{ProjectChanges, ProjectConfig, ProjectOp, ProjectVersion};
use cyberapi_core::tree::Placement;
use cyberapi_core::version::MODEL;
use cyberapi_core::{ItemId, Timestamp, VariableId};
use cyberapi_http::{NativeEngine, TargetPolicy};
use cyberapi_store::NewCollection;
use cyberapi_store_bridge::{Call, MODEL_HEADER, Reply, STORE_PATH};
use cyberapi_store_sql::SqlStore;
use http_body_util::BodyExt as _;
use ipnet::IpNet;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tower::ServiceExt as _;

const SETUP_TOKEN: &str = "r16a-setup";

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
        "displayName": "Ann Chen",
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

#[derive(Clone, Default)]
struct HookSink {
    webhook: Arc<Mutex<Vec<Value>>>,
    slack: Arc<Mutex<Vec<Value>>>,
    monitor_only: Arc<Mutex<Vec<Value>>>,
    disabled: Arc<Mutex<Vec<Value>>>,
}

async fn sink_webhook(State(sink): State<HookSink>, axum::Json(payload): axum::Json<Value>) -> StatusCode {
    sink.webhook.lock().expect("webhook").push(payload);
    StatusCode::OK
}

async fn sink_slack(State(sink): State<HookSink>, axum::Json(payload): axum::Json<Value>) -> StatusCode {
    sink.slack.lock().expect("slack").push(payload);
    StatusCode::OK
}

async fn sink_monitor_only(State(sink): State<HookSink>, axum::Json(payload): axum::Json<Value>) -> StatusCode {
    sink.monitor_only.lock().expect("monitor_only").push(payload);
    StatusCode::OK
}

async fn sink_disabled(State(sink): State<HookSink>, axum::Json(payload): axum::Json<Value>) -> StatusCode {
    sink.disabled.lock().expect("disabled").push(payload);
    StatusCode::OK
}

async fn sink_error() -> StatusCode {
    StatusCode::INTERNAL_SERVER_ERROR
}

#[tokio::test]
async fn postgres_project_sync_delivers_change_notifications() {
    let Some(store) = isolated_store("r16a_e2e_pg").await else {
        return;
    };

    let sink = HookSink::default();
    let mock_router = Router::new()
        .route("/hook", post(sink_webhook))
        .route("/slack", post(sink_slack))
        .route("/monitor-only", post(sink_monitor_only))
        .route("/disabled", post(sink_disabled))
        .route("/broken", post(sink_error))
        .with_state(sink.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind sink");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, mock_router).await;
    });
    let base = format!("http://{addr}");

    let allowed: Vec<IpNet> = vec!["127.0.0.1/32".parse().expect("cidr")];
    let engine = NativeEngine::new(tokio::runtime::Handle::current(), TargetPolicy::PublicOnly { allowed });
    let bridge = Bridge::new(store, Arc::new(engine), SETUP_TOKEN.into(), false, String::new(), 16)
        .with_monitors(MonitorOptions {
            public_url: Some("https://api.example.com/cyberapi/".into()),
            ..Default::default()
        })
        .expect("configure monitors");
    let app = bridge.router(None);
    let cookie = setup_admin(&app).await;

    let collection: cyberapi_core::model::Collection = store_rpc(
        &app,
        &cookie,
        Call::CollectionsCreate {
            input: NewCollection {
                name: "Payments".into(),
                description: String::new(),
                owner: None,
                id: None,
            },
        },
    )
    .await;

    for (name, kind, path, on_project_change, enabled) in [
        ("Webhook", ChannelKind::Webhook, "/hook", true, true),
        ("Slack", ChannelKind::Slack, "/slack", true, true),
        ("MonitorOnly", ChannelKind::Webhook, "/monitor-only", false, true),
        ("Disabled", ChannelKind::Webhook, "/disabled", true, false),
        ("Broken", ChannelKind::Webhook, "/broken", true, true),
    ] {
        let _: cyberapi_core::monitor::NotificationChannel = store_rpc(
            &app,
            &cookie,
            Call::ChannelsCreate {
                collection: collection.id.clone(),
                input: ChannelInput {
                    name: name.into(),
                    kind,
                    url: format!("{base}{path}"),
                    on_monitor: true,
                    on_project_change,
                    enabled,
                },
            },
        )
        .await;
    }

    let api_id = ItemId::new("01R16API000000000000000001");
    let sec_var_id = VariableId::new("01R16VAR000000000000000001");
    let folder_id = ItemId::new("01R16FLD000000000000000001");

    // 1. Initial upload sync (r0 -> r1) via TreeReplace.
    let mut cfg1 = ProjectConfig {
        name: "Payments".into(),
        apis: vec![ApiSetting {
            id: api_id.clone(),
            collection: collection.id.clone(),
            name: "Create Charge".into(),
            category: ApiCategory::Http,
            request: HttpRequest {
                method: HttpMethod::Post,
                uri: "https://api.payments.test/charges".into(),
                headers: vec![KvParam {
                    key: "Authorization".into(),
                    value: "Bearer {{STRIPE_KEY}}".into(),
                    enabled: true,
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        }],
        top_order: vec![api_id.clone()],
        variables: vec![Variable {
            id: sec_var_id.clone(),
            collection: collection.id.clone(),
            category: VariableCategory::Custom,
            name: "STRIPE_KEY".into(),
            value: "sk_live_never_in_webhook".into(),
            enabled: true,
            environment: None,
            created_at: Timestamp::default(),
            updated_at: Timestamp::default(),
        }],
        ..Default::default()
    };
    cfg1.settings.secret_variables = vec![sec_var_id];

    let r1: u64 = store_rpc(
        &app,
        &cookie,
        Call::TreeReplace {
            collection: collection.id.clone(),
            config: cfg1.clone(),
            base: Some(0),
        },
    )
    .await;
    assert_eq!(r1, 1);
    bridge.flush_notifications().await;

    assert_eq!(sink.webhook.lock().expect("wh").len(), 1);
    assert_eq!(sink.slack.lock().expect("sl").len(), 1);
    assert!(sink.monitor_only.lock().expect("mo").is_empty());
    assert!(sink.disabled.lock().expect("di").is_empty());

    let first_wh = sink.webhook.lock().expect("wh")[0].clone();
    assert_eq!(first_wh["event"], "project.synced");
    assert_eq!(first_wh["actor"], "Ann Chen");
    assert_eq!(first_wh["revision"], 1);
    assert_eq!(first_wh["versionId"], Value::Null);
    assert_eq!(
        first_wh["url"],
        format!(
            "https://api.example.com/cyberapi/#project={}&version=latest",
            collection.id
        )
    );
    assert!(
        !serde_json::to_string(&first_wh)
            .expect("json")
            .contains("sk_live_never_in_webhook")
    );

    // 2. Non-sync writes (prefs, history) & no-op replace must emit 0 notifications.
    let _: () = store_rpc(
        &app,
        &cookie,
        Call::PrefsSetApp {
            prefs: Default::default(),
        },
    )
    .await;
    let _: HttpResponse = store_rpc(
        &app,
        &cookie,
        Call::HistoryAdd {
            response: Box::new(HttpResponse {
                collection: collection.id.clone(),
                api: api_id.clone(),
                status: Some(200),
                ..Default::default()
            }),
            keep: 10,
        },
    )
    .await;
    let r2_noop: u64 = store_rpc(
        &app,
        &cookie,
        Call::TreeReplace {
            collection: collection.id.clone(),
            config: cfg1,
            base: Some(1),
        },
    )
    .await;
    assert_eq!(r2_noop, 2);
    bridge.flush_notifications().await;
    assert_eq!(sink.webhook.lock().expect("wh").len(), 1);

    // 3. Incremental sync via TreeMerge (r2 -> r3): add folder, edit API, move API into folder.
    let r3: u64 = store_rpc(
        &app,
        &cookie,
        Call::TreeMerge {
            collection: collection.id.clone(),
            changes: ProjectChanges {
                ops: vec![
                    ProjectOp::CreateFolder {
                        parent: None,
                        folder: Folder {
                            id: folder_id.clone(),
                            collection: collection.id.clone(),
                            name: "V2".into(),
                            ..Default::default()
                        },
                    },
                    ProjectOp::SaveRequest {
                        api: api_id.clone(),
                        request: HttpRequest {
                            method: HttpMethod::Post,
                            uri: "https://api.payments.test/v2/charges".into(),
                            ..Default::default()
                        },
                    },
                    ProjectOp::Move {
                        item: api_id.clone(),
                        to: Placement {
                            parent: Some(folder_id),
                            before: None,
                        },
                    },
                ],
            },
            base: Some(2),
        },
    )
    .await;
    assert_eq!(r3, 3);
    bridge.flush_notifications().await;

    let versions: Vec<ProjectVersion> = store_rpc(
        &app,
        &cookie,
        Call::VersionsList {
            collection: collection.id.clone(),
        },
    )
    .await;
    let expected_vid = versions[0].id.clone();

    let wh_list = sink.webhook.lock().expect("wh");
    assert_eq!(wh_list.len(), 2);
    let second_wh = &wh_list[1];
    assert_eq!(second_wh["revision"], 3);
    assert_eq!(second_wh["versionId"], expected_vid);
    assert_eq!(
        second_wh["url"],
        format!(
            "https://api.example.com/cyberapi/#project={}&version={}",
            collection.id, expected_vid
        )
    );
    assert_eq!(second_wh["summary"]["added"], 1);
    assert_eq!(second_wh["summary"]["modified"], 1);
    assert_eq!(second_wh["summary"]["moved"], 1);
    assert_eq!(second_wh["summary"]["total"], 3);

    let sl_list = sink.slack.lock().expect("sl");
    assert_eq!(sl_list.len(), 2);
    let sl_text = sl_list[1]["text"].as_str().expect("slack text");
    assert!(sl_text.contains("Ann Chen synced 3 changes in Payments (r3)"));
    assert!(sl_text.contains("+1 added, -0 removed, ~1 modified, ->1 moved"));
    assert!(sl_text.contains(&format!("version={expected_vid}")));
}
