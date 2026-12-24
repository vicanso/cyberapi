//! End-to-end integration tests for `POST /v1/presence`.

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use cyberapi_bridge::Bridge;
use cyberapi_core::access::{CollectionRole, Grantee};
use cyberapi_core::directory::{IssuedMcpToken, NewMcpToken};
use cyberapi_core::presence::{PresenceHeartbeat, PresenceReply};
use cyberapi_core::version::MODEL;
use cyberapi_core::{AccountId, CollectionId, ItemId};
use cyberapi_http::{NativeEngine, TargetPolicy};
use cyberapi_store::NewCollection;
use cyberapi_store_bridge::{Call, MODEL_HEADER, PRESENCE_PATH, Reply, STORE_PATH};
use cyberapi_store_sql::{NewAccount, SqlStore};
use http_body_util::BodyExt as _;
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt as _;

const SETUP_TOKEN: &str = "presence-setup-token";

struct SeededPresence {
    app: Router,
    store: SqlStore,
    ann_bearer: String,
    ann_id: AccountId,
    bob_id: AccountId,
    bob_cookie: String,
    eve_cookie: String,
    mcp_secret: String,
    project_id: CollectionId,
    api_id: ItemId,
}

async fn isolated_postgres(name_prefix: &str) -> Option<SqlStore> {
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
        .expect("create db");
    let (server, _) = url.rsplit_once('/').expect("db");
    Some(SqlStore::connect(&format!("{server}/{name}")).await.expect("connect"))
}

async fn setup_admin_bearer(app: &Router) -> (String, String) {
    let setup = json!({
        "token": SETUP_TOKEN,
        "name": "ann",
        "displayName": "Ann Admin",
        "password": "password-123"
    })
    .to_string();
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/setup")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(setup))
                .expect("req"),
        )
        .await
        .expect("setup");
    assert_eq!(resp.status(), StatusCode::OK);
    let cookie = resp
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .expect("cookie")
        .split(';')
        .next()
        .expect("pair")
        .to_string();

    let login = json!({
        "name": "ann",
        "password": "password-123",
        "bearer": true,
        "remember": true
    })
    .to_string();
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(login))
                .expect("req"),
        )
        .await
        .expect("login");
    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.into_body().collect().await.expect("body").to_bytes();
    let json: Value = serde_json::from_slice(&body).expect("json");
    (json["token"].as_str().expect("bearer token").to_string(), cookie)
}

async fn login_cookie(app: &Router, name: &str, password: &str) -> String {
    let login = json!({
        "name": name,
        "password": password,
        "bearer": false,
        "remember": true
    })
    .to_string();
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(login))
                .expect("req"),
        )
        .await
        .expect("login");
    assert_eq!(resp.status(), StatusCode::OK);
    resp.headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .expect("cookie")
        .split(';')
        .next()
        .expect("pair")
        .to_string()
}

async fn store_rpc<T: serde::de::DeserializeOwned>(app: &Router, cookie: &str, call: Call) -> T {
    let body = serde_json::to_vec(&call).expect("serialize");
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(STORE_PATH)
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, cookie)
                .header(MODEL_HEADER, MODEL.to_string())
                .body(Body::from(body))
                .expect("req"),
        )
        .await
        .expect("rpc");
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = resp.into_body().collect().await.expect("bytes").to_bytes();
    match serde_json::from_slice::<Reply>(&bytes).expect("reply") {
        Reply::Ok(val) => serde_json::from_value(val).expect("decode"),
        Reply::Err(err) => panic!("unexpected store error: {err:?}"),
    }
}

async fn post_presence(
    app: &Router,
    auth: Option<&str>,
    is_bearer: bool,
    heartbeat: &PresenceHeartbeat,
) -> (StatusCode, Vec<u8>) {
    let mut builder = Request::builder()
        .method("POST")
        .uri(PRESENCE_PATH)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(auth) = auth {
        let value = if is_bearer {
            format!("Bearer {auth}")
        } else {
            auth.to_string()
        };
        let key = if is_bearer {
            header::AUTHORIZATION
        } else {
            header::COOKIE
        };
        builder = builder.header(key, value);
    }
    let req = builder
        .body(Body::from(serde_json::to_vec(heartbeat).expect("json")))
        .expect("req");
    let resp = app.clone().oneshot(req).await.expect("response");
    let status = resp.status();
    let bytes = resp.into_body().collect().await.expect("body").to_bytes().to_vec();
    (status, bytes)
}

async fn seed_presence_env(store: SqlStore) -> SeededPresence {
    let engine = Arc::new(NativeEngine::new(
        tokio::runtime::Handle::current(),
        TargetPolicy::PublicOnly { allowed: vec![] },
    ));
    let bridge = Bridge::new(
        store.clone(),
        engine,
        SETUP_TOKEN.into(),
        false,
        String::new(),
        cyberapi_bridge::MAX_SENDS,
    );
    let app = bridge.router(None);

    let (ann_bearer, ann_cookie) = setup_admin_bearer(&app).await;
    let (ann_account, pw_hash) = store.find_login("ann").await.expect("find").expect("ann");
    let ann_id = ann_account.id;
    let bob_id = store
        .create_account(NewAccount {
            name: "bob".into(),
            display_name: "Bob Viewer".into(),
            password_hash: pw_hash.clone(),
            admin: false,
        })
        .await
        .expect("create bob");
    store
        .create_account(NewAccount {
            name: "eve".into(),
            display_name: "Eve Outsider".into(),
            password_hash: pw_hash,
            admin: false,
        })
        .await
        .expect("create eve");

    let bob_cookie = login_cookie(&app, "bob", "password-123").await;
    let eve_cookie = login_cookie(&app, "eve", "password-123").await;
    let ann_scoped = store.scoped(ann_id.clone());
    let project = ann_scoped
        .collections()
        .create(NewCollection {
            name: "Shared".into(),
            ..Default::default()
        })
        .await
        .expect("create collection");
    let api = ann_scoped
        .tree()
        .create_api(project.id.clone(), None, "Users".into())
        .await
        .expect("create api")
        .item;
    store
        .set_grant(
            &project.id,
            &Grantee::Account(bob_id.clone()),
            Some(CollectionRole::Viewer),
        )
        .await
        .expect("grant viewer");
    let issued: IssuedMcpToken = store_rpc(
        &app,
        &ann_cookie,
        Call::DirectoryIssueMcpToken {
            input: NewMcpToken {
                name: "cli".into(),
                can_send: false,
                can_write: false,
                days: None,
            },
        },
    )
    .await;

    SeededPresence {
        app,
        store,
        ann_bearer,
        ann_id,
        bob_id,
        bob_cookie,
        eve_cookie,
        mcp_secret: issued.secret,
        project_id: project.id,
        api_id: api.id,
    }
}

#[tokio::test]
async fn presence_enforces_auth_viewer_acl_self_exclusion_and_leaving() {
    let Some(store) = isolated_postgres("cyberapi_presence").await else {
        return;
    };
    let s = seed_presence_env(store).await;
    let rev_before = s
        .store
        .scoped(s.ann_id.clone())
        .collections()
        .get(s.project_id.clone())
        .await
        .expect("get")
        .revision;

    let hb_api = PresenceHeartbeat {
        collection: s.project_id.clone(),
        api: Some(s.api_id.clone()),
        leaving: false,
    };

    // 1. Signed-out & MCP tokens (`cat_...`) are rejected with 401.
    let (status, _) = post_presence(&s.app, None, false, &hb_api).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = post_presence(&s.app, Some(&s.mcp_secret), true, &hb_api).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 2. Outsider Eve gets 404/403.
    let (status, _) = post_presence(&s.app, Some(&s.eve_cookie), false, &hb_api).await;
    assert!(matches!(status, StatusCode::NOT_FOUND | StatusCode::FORBIDDEN));

    // 3. Desktop bearer (Ann) heartbeats -> sees no peers yet (self excluded).
    let (status, body) = post_presence(&s.app, Some(&s.ann_bearer), true, &hb_api).await;
    assert_eq!(status, StatusCode::OK);
    let reply: PresenceReply = serde_json::from_slice(&body).expect("reply");
    assert!(reply.peers.is_empty());

    // 4. Web cookie (Bob Viewer+) heartbeats -> sees Ann on `api_id`, excludes self.
    let (status, body) = post_presence(
        &s.app,
        Some(&s.bob_cookie),
        false,
        &PresenceHeartbeat {
            collection: s.project_id.clone(),
            api: None,
            leaving: false,
        },
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let reply: PresenceReply = serde_json::from_slice(&body).expect("reply");
    assert_eq!(reply.peers.len(), 1);
    assert_eq!(reply.peers[0].account, s.ann_id);
    assert_eq!(reply.peers[0].label(), "Ann Admin");
    assert_eq!(reply.peers[0].api, Some(s.api_id));

    // 5. Ann refreshes -> sees Bob, then Bob sends `leaving: true` -> clears immediately.
    let (status, body) = post_presence(&s.app, Some(&s.ann_bearer), true, &hb_api).await;
    assert_eq!(status, StatusCode::OK);
    let reply: PresenceReply = serde_json::from_slice(&body).expect("reply");
    assert_eq!(reply.peers.len(), 1);
    assert_eq!(reply.peers[0].account, s.bob_id);

    let (status, _) = post_presence(
        &s.app,
        Some(&s.bob_cookie),
        false,
        &PresenceHeartbeat {
            collection: s.project_id.clone(),
            api: None,
            leaving: true,
        },
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = post_presence(&s.app, Some(&s.ann_bearer), true, &hb_api).await;
    assert_eq!(status, StatusCode::OK);
    let reply: PresenceReply = serde_json::from_slice(&body).expect("reply");
    assert!(reply.peers.is_empty());

    // 6. Presence never bumps project revision.
    let rev_after = s
        .store
        .scoped(s.ann_id)
        .collections()
        .get(s.project_id)
        .await
        .expect("get")
        .revision;
    assert_eq!(rev_after, rev_before);
}
