//! H3 integration tests for `/v1/ai` status and `/v1/ai/stream` forwarding proxy.

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Request, StatusCode, header};
use axum::routing::post;
use cyberapi_bridge::{AiOptions, Bridge};
use cyberapi_core::ai_actions::{AiChatRequest, ChatMessage, ServerAiStatus};
use cyberapi_core::ai_stream::AiStreamAggregator;
use cyberapi_core::directory::NewMcpToken;
use cyberapi_core::sse;
use cyberapi_http::{NativeEngine, Progress, TargetPolicy, Watch, stop_signal};
use cyberapi_store::NewCollection;
use cyberapi_store_bridge::{
    AI_STATUS_PATH, AI_STREAM_PATH, Call, EngineTransport, LoginForm, MODEL_HEADER, STORE_PATH, ai_status, sign_in,
    stream_ai,
};
use cyberapi_store_sql::SqlStore;
use http_body_util::BodyExt as _;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tower::ServiceExt as _;

const SETUP_TOKEN: &str = "ai-setup-token";

#[derive(Clone, Default)]
struct MockAiState {
    seen_auth: Arc<Mutex<Vec<Option<String>>>>,
    seen_models: Arc<Mutex<Vec<String>>>,
}

async fn mock_chat_completions(
    State(state): State<MockAiState>,
    headers: HeaderMap,
    axum::Json(payload): axum::Json<Value>,
) -> axum::response::Response {
    let auth = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    state.seen_auth.lock().expect("auth").push(auth);
    if let Some(model) = payload.get("model").and_then(Value::as_str) {
        state.seen_models.lock().expect("model").push(model.to_string());
    }
    let chunk1 = "data: {\"id\":\"1\",\"model\":\"gpt-test\",\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\n";
    let chunk2 = "data: {\"id\":\"1\",\"model\":\"gpt-test\",\"choices\":[{\"delta\":{\"content\":\"AI!\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    let stream = futures::stream::iter([
        Ok::<_, std::convert::Infallible>(chunk1.as_bytes().to_vec()),
        Ok::<_, std::convert::Infallible>(chunk2.as_bytes().to_vec()),
    ]);
    axum::response::Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .body(Body::from_stream(stream))
        .expect("sse response")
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
        .expect("req");
    let resp = app.clone().oneshot(req).await.expect("setup");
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

#[tokio::test]
async fn unconfigured_ai_defaults_off_and_rejects_unauth_or_mcp_tokens() {
    let Some(store) = isolated_postgres("h3_off_pg").await else {
        return;
    };
    let engine = Arc::new(NativeEngine::new(
        tokio::runtime::Handle::current(),
        TargetPolicy::PublicOnly { allowed: vec![] },
    ));
    let bridge = Bridge::new(store, engine, SETUP_TOKEN.into(), false, String::new(), 8);
    let app = bridge.router(None);
    let cookie = setup_admin(&app).await;

    // Unauthenticated gets 401.
    let unauth = Request::builder()
        .method("POST")
        .uri(AI_STATUS_PATH)
        .body(Body::empty())
        .expect("req");
    assert_eq!(
        app.clone().oneshot(unauth).await.expect("res").status(),
        StatusCode::UNAUTHORIZED
    );

    // MCP token gets 401 (only browser cookie or desktop session bearer is accepted).
    let mcp_req = Request::builder()
        .method("POST")
        .uri(STORE_PATH)
        .header(header::COOKIE, &cookie)
        .header(MODEL_HEADER, cyberapi_core::version::MODEL.to_string())
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(&Call::DirectoryIssueMcpToken {
                input: NewMcpToken {
                    name: "cli".into(),
                    days: None,
                    can_send: false,
                    can_write: false,
                },
            })
            .expect("json"),
        ))
        .expect("issue mcp");
    let mcp_resp = app.clone().oneshot(mcp_req).await.expect("mcp");
    let mcp_bytes = mcp_resp.into_body().collect().await.expect("bytes").to_bytes();
    let reply: Value = serde_json::from_slice(&mcp_bytes).expect("reply");
    let mcp_secret = reply["ok"]["secret"].as_str().expect("secret");
    let mcp_ai = Request::builder()
        .method("POST")
        .uri(AI_STATUS_PATH)
        .header(header::AUTHORIZATION, format!("Bearer {mcp_secret}"))
        .body(Body::empty())
        .expect("req");
    assert_eq!(
        app.clone().oneshot(mcp_ai).await.expect("res").status(),
        StatusCode::UNAUTHORIZED
    );

    // Signed-in status reports disabled; stream returns 404.
    let status_req = Request::builder()
        .method("GET")
        .uri(AI_STATUS_PATH)
        .header(header::COOKIE, &cookie)
        .body(Body::empty())
        .expect("req");
    let status_resp = app.clone().oneshot(status_req).await.expect("status");
    assert_eq!(status_resp.status(), StatusCode::OK);
    let body_bytes = status_resp.into_body().collect().await.expect("bytes").to_bytes();
    let parsed: ServerAiStatus = serde_json::from_slice(&body_bytes).expect("json");
    assert_eq!(parsed, ServerAiStatus::default());

    let stream_req = Request::builder()
        .method("POST")
        .uri(AI_STREAM_PATH)
        .header(header::COOKIE, &cookie)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            serde_json::to_vec(&AiChatRequest {
                messages: vec![ChatMessage {
                    role: "user".into(),
                    content: "hi".into(),
                }],
            })
            .expect("json"),
        ))
        .expect("req");
    assert_eq!(
        app.clone().oneshot(stream_req).await.expect("res").status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn configured_ai_streams_to_private_endpoint_and_rate_limits_without_leaking_key() {
    let Some(store) = isolated_postgres("h3_on_pg").await else {
        return;
    };
    let mock_state = MockAiState::default();
    let mock_router = Router::new()
        .route("/v1/chat/completions", post(mock_chat_completions))
        .with_state(mock_state.clone());
    let mock_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let mock_addr = mock_listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(mock_listener, mock_router).await;
    });

    // Main API engine strictly stays PublicOnly; AI proxy uses its own intranet-capable engine.
    let public_only = Arc::new(NativeEngine::new(
        tokio::runtime::Handle::current(),
        TargetPolicy::PublicOnly { allowed: vec![] },
    ));
    let ai_engine = Arc::new(NativeEngine::new(
        tokio::runtime::Handle::current(),
        TargetPolicy::Anywhere,
    ));
    let bridge = Bridge::new(store, public_only, SETUP_TOKEN.into(), false, String::new(), 8)
        .with_ai(
            AiOptions {
                endpoint: Some(format!("http://{mock_addr}/v1")),
                model: Some("gpt-test".into()),
                api_key: Some("server-only-ai-secret".into()),
                rate_limit_per_minute: 2,
            },
            ai_engine,
        )
        .expect("ai configured");
    let app = bridge.router(None);
    let _cookie = setup_admin(&app).await;

    // Also create a dummy project via cookie just to check store still works normally.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let bridge_addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let base_url = format!("http://{bridge_addr}");

    // Desktop-style EngineTransport client signs in with bearer token, queries /v1/ai, and streams twice.
    let desktop_engine = Arc::new(NativeEngine::new(
        tokio::runtime::Handle::current(),
        TargetPolicy::Anywhere,
    ));
    let token = sign_in(
        desktop_engine.clone(),
        base_url.clone(),
        LoginForm {
            name: "ann".into(),
            password: "password-123".into(),
            bearer: true,
            remember: true,
        },
    )
    .await
    .expect("login");
    let transport = Arc::new(EngineTransport::new(desktop_engine, base_url, Some(token)));

    let status = ai_status(transport.as_ref()).await.expect("ai status");
    assert!(status.enabled);
    assert_eq!(status.model.as_deref(), Some("gpt-test"));
    let status_json = serde_json::to_string(&status).expect("json");
    assert!(!status_json.contains("server-only-ai-secret"));

    let req = AiChatRequest {
        messages: vec![ChatMessage {
            role: "user".into(),
            content: "Say hello".into(),
        }],
    };
    let mut parser = sse::Parser::new();
    let mut agg = AiStreamAggregator::new();
    let (tx, mut rx) = futures::channel::mpsc::unbounded();
    let (_stop_tx, stop) = stop_signal();
    let watch = Watch {
        progress: Arc::new(move |p| {
            let _ = tx.unbounded_send(p);
        }),
        stop,
    };
    let exchange = stream_ai(transport.clone(), &req, watch).await.expect("stream 1");
    assert_eq!(exchange.status, 200);
    while let Ok(progress) = rx.try_recv() {
        if let Progress::Body(bytes) = progress {
            for ev in parser.feed(&bytes, Some(1)) {
                agg.push(&ev);
            }
        }
    }
    assert_eq!(agg.summary().content, "Hello AI!");

    // Call 2 succeeds.
    let (_tx2, _stop2_tx) = ((), ());
    let (_stop_tx2, stop2) = stop_signal();
    let watch2 = Watch {
        progress: Arc::new(|_| {}),
        stop: stop2,
    };
    stream_ai(transport.clone(), &req, watch2).await.expect("stream 2");

    // Call 3 exceeds rate_limit_per_minute = 2 -> 429 error surfaced cleanly.
    let (_stop_tx3, stop3) = stop_signal();
    let watch3 = Watch {
        progress: Arc::new(|_| {}),
        stop: stop3,
    };
    let err = stream_ai(transport, &req, watch3).await.expect_err("rate limited");
    assert!(err.to_string().contains("429"), "expected 429 error, got {err}");

    assert_eq!(
        mock_state.seen_auth.lock().expect("auth").as_slice(),
        &[
            Some("Bearer server-only-ai-secret".to_string()),
            Some("Bearer server-only-ai-secret".to_string()),
        ]
    );
    assert_eq!(
        mock_state.seen_models.lock().expect("model").as_slice(),
        &["gpt-test", "gpt-test"]
    );
    let _ = NewCollection::default();
}
