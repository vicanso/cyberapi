//! The bridge end to end, without a network: requests go straight into its
//! router. Each test makes a database of its own in the PostgreSQL that
//! `CYBERAPI_TEST_POSTGRES` names (whose user may create databases, as the
//! one `make db-up` starts may), and skips without it.

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use cyberapi_bridge::Bridge;
use cyberapi_core::auth::Auth;
use cyberapi_core::model::HttpMethod;
use cyberapi_core::prefs::Timeouts;
use cyberapi_core::version::MODEL;
use cyberapi_http::{HttpEngine, NativeEngine, PreparedRequest, SendError, TargetPolicy};
use cyberapi_store::{NewCollection, Refusal, StoreError, conformance};
use cyberapi_store_bridge::{BridgeHttpEngine, BridgeStore, Call, MODEL_HEADER, Response, STORE_PATH, Transport};
use cyberapi_store_sql::SqlStore;
use http_body_util::BodyExt;
use serde_json::{Value, Value as Json, json};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tower::ServiceExt;

const SETUP_TOKEN: &str = "setup-secret";

/// A bridge on a new, empty database, or `None` when there is no server. It
/// sends as a deployed one does: to public addresses only.
async fn fresh_bridge() -> Option<Bridge> {
    fresh_bridge_sending_to(vec![]).await
}

async fn fresh_bridge_sending_to(allowed: Vec<ipnet::IpNet>) -> Option<Bridge> {
    fresh_bridge_at(allowed, String::new()).await
}

async fn fresh_bridge_at(allowed: Vec<ipnet::IpNet>, base_path: String) -> Option<Bridge> {
    let Ok(url) = std::env::var("CYBERAPI_TEST_POSTGRES") else {
        eprintln!("skipped: CYBERAPI_TEST_POSTGRES is not set");
        return None;
    };
    sqlx::any::install_default_drivers();
    let name = format!("cyberapi_bridge_{}", ulid::Ulid::generate().to_string().to_lowercase());
    let admin = sqlx::AnyPool::connect(&url).await.expect("connect");
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&admin)
        .await
        .expect("create a database");
    let (server, _) = url.rsplit_once('/').expect("a database in the URL");
    let store = SqlStore::connect(&format!("{server}/{name}")).await.expect("connect");
    let engine = NativeEngine::new(tokio::runtime::Handle::current(), TargetPolicy::PublicOnly { allowed });
    Some(Bridge::new(
        store,
        Arc::new(engine),
        SETUP_TOKEN.into(),
        false,
        base_path,
        cyberapi_bridge::MAX_SENDS,
    ))
}

/// The status and the `Location` of a GET.
async fn get_location(router: &Router, path: &str) -> (StatusCode, Option<String>) {
    let request = Request::builder().uri(path).body(Body::empty()).expect("a request");
    let response = router.clone().oneshot(request).await.expect("an answer");
    let location = response
        .headers()
        .get(header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    (response.status(), location)
}

/// Whether the session a `Set-Cookie` carries is still good `after` seconds
/// from now, as the bridge checks it: by the token's SHA-256.
async fn session_lasts(bridge: &Bridge, set_cookie: &str, after: i64) -> bool {
    use sha2::Digest as _;
    let pair = cookie_pair(set_cookie);
    let token = pair.split_once('=').map(|(_, token)| token).unwrap_or_default();
    let hash = hex::encode(sha2::Sha256::digest(token.as_bytes()));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a clock")
        .as_secs() as i64;
    bridge
        .store()
        .session_account(&hash, now + after)
        .await
        .expect("a session check")
        .is_some()
}

/// One request; the status, the `Set-Cookie` value, and the body.
async fn send(
    router: &Router,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, String) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    let request = match body {
        Some(body) => request
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string())),
        None => request.body(Body::empty()),
    }
    .expect("a request");
    let response = router.clone().oneshot(request).await.expect("an answer");
    let status = response.status();
    let set_cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let bytes = response.into_body().collect().await.expect("a body").to_bytes();
    (status, set_cookie, String::from_utf8_lossy(&bytes).into_owned())
}

/// `name=value` out of a `Set-Cookie`.
fn cookie_pair(set_cookie: &str) -> String {
    set_cookie.split(';').next().unwrap_or_default().to_string()
}

#[tokio::test]
async fn first_administrator_sessions_and_sign_in() {
    let Some(bridge) = fresh_bridge().await else { return };
    let router = bridge.router(None);

    let (status, _, body) = send(&router, "GET", "/v1/setup", None, None).await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, r#"{"needed":true}"#));
    let (status, ..) = send(
        &router,
        "POST",
        STORE_PATH,
        None,
        Some(json!({"call": "collectionsList"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "nobody signed in");

    let form = |token: &str, password: &str| json!({"token": token, "name": "admin", "displayName": "The Admin", "password": password});
    let (status, ..) = send(&router, "POST", "/v1/setup", None, Some(form("guess", "long enough"))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, ..) = send(&router, "POST", "/v1/setup", None, Some(form(SETUP_TOKEN, "short"))).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, set_cookie, body) = send(
        &router,
        "POST",
        "/v1/setup",
        None,
        Some(form(SETUP_TOKEN, "long enough")),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let set_cookie = set_cookie.expect("a cookie");
    assert!(
        set_cookie.contains("HttpOnly") && set_cookie.contains("SameSite=Strict"),
        "{set_cookie}"
    );
    let cookie = cookie_pair(&set_cookie);
    let account: Value = serde_json::from_str(&body).expect("json");
    assert_eq!(
        (account["name"].as_str(), account["admin"].as_bool()),
        (Some("admin"), Some(true))
    );

    // The token counts only while there is no account.
    let (_, _, body) = send(&router, "GET", "/v1/setup", None, None).await;
    assert_eq!(body, r#"{"needed":false}"#);
    let (status, ..) = send(
        &router,
        "POST",
        "/v1/setup",
        None,
        Some(form(SETUP_TOKEN, "another one")),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    let (status, _, body) = send(&router, "GET", "/v1/session", Some(&cookie), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("The Admin"), "{body}");

    // Signing out ends that session, not the account.
    let (status, set_cookie, _) = send(&router, "POST", "/v1/logout", Some(&cookie), None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(set_cookie.is_some_and(|c| c.contains("Max-Age=0")));
    let (status, ..) = send(&router, "GET", "/v1/session", Some(&cookie), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let login = |name: &str, password: &str| json!({"name": name, "password": password});
    let (status, ..) = send(
        &router,
        "POST",
        "/v1/login",
        None,
        Some(login("admin", "wrong password")),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, ..) = send(&router, "POST", "/v1/login", None, Some(login("nobody", "long enough"))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, set_cookie, _) = send(&router, "POST", "/v1/login", None, Some(login("admin", "long enough"))).await;
    assert_eq!(status, StatusCode::OK);
    let cookie = cookie_pair(&set_cookie.expect("a cookie"));
    let (status, ..) = send(&router, "GET", "/v1/session", Some(&cookie), None).await;
    assert_eq!(status, StatusCode::OK);
}

/// Two setups at once make one administrator; a name that keeps failing to
/// sign in is turned away for a while, even with the right password; the
/// logins that ran out are forgotten.
#[tokio::test]
async fn one_setup_slow_guesses_and_old_logins() {
    let Some(bridge) = fresh_bridge().await else { return };
    let router = bridge.router(None);
    let form = |name: &str| json!({"token": SETUP_TOKEN, "name": name, "password": "long enough"});
    let (first, second) = tokio::join!(
        send(&router, "POST", "/v1/setup", None, Some(form("one"))),
        send(&router, "POST", "/v1/setup", None, Some(form("two"))),
    );
    let mut statuses = [first.0, second.0];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT]);
    assert_eq!(bridge.store().account_count().await.expect("count"), 1);

    let winner = if first.0 == StatusCode::OK { "one" } else { "two" };
    let login = |name: &str, password: &str| json!({"name": name, "password": password});
    for _ in 0..5 {
        let (status, ..) = send(
            &router,
            "POST",
            "/v1/login",
            None,
            Some(login(winner, "wrong password")),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (status, _, body) = send(
        &router,
        "POST",
        "/v1/login",
        None,
        Some(login(&winner.to_uppercase(), "long enough")),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{body}");

    let (account, _) = bridge
        .store()
        .find_login(winner)
        .await
        .expect("find")
        .expect("the administrator");
    bridge
        .store()
        .create_session("ran-out", &account.id, 1)
        .await
        .expect("a session");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("after 1970")
        .as_secs();
    let now = i64::try_from(now).expect("a time");
    assert_eq!(
        bridge.store().delete_expired_sessions(now).await.expect("forget"),
        1,
        "the setup's own login lasts"
    );
}

/// The page's transport, into the router instead of over a network. It
/// says its model as the page's does; `None` is a client from before it
/// said one.
struct RouterTransport {
    router: Router,
    cookie: String,
    model: Option<u32>,
}

impl Transport for RouterTransport {
    fn post(
        &self,
        path: &'static str,
        body: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = Result<Response, String>> + Send>> {
        let (router, cookie, model) = (self.router.clone(), self.cookie.clone(), self.model);
        Box::pin(async move {
            let mut request = Request::post(path)
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, cookie);
            if let Some(model) = model {
                request = request.header(MODEL_HEADER, model.to_string());
            }
            let request = request.body(Body::from(body)).map_err(|e| e.to_string())?;
            let response = match router.oneshot(request).await {
                Ok(response) => response,
                Err(never) => match never {},
            };
            let status = response.status().as_u16();
            let body = response
                .into_body()
                .collect()
                .await
                .map_err(|e| e.to_string())?
                .to_bytes()
                .to_vec();
            Ok(Response { status, body })
        })
    }
}

/// The shared rules, through the whole way a page's call goes: serialized,
/// routed, signed in, dispatched on the account's scoped store, answered.
#[tokio::test]
async fn bridge_store_conforms() {
    let Some(bridge) = fresh_bridge().await else { return };
    let router = bridge.router(None);
    let form = json!({"token": SETUP_TOKEN, "name": "admin", "password": "long enough"});
    let (status, set_cookie, body) = send(&router, "POST", "/v1/setup", None, Some(form)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let cookie = cookie_pair(&set_cookie.expect("a cookie"));

    let store = BridgeStore::new(Arc::new(RouterTransport {
        router,
        cookie,
        model: Some(MODEL),
    }));
    conformance::run(&store.storage(), bridge.store()).await;
}

/// A client that keeps projects in an older shape than the bridge's — or
/// does not say, as none did before batch 4 — reads them and keeps its own
/// things, but changes no project (`docs/batch4-design.md` §2.1). The bridge
/// says its own shape in every answer.
#[tokio::test]
async fn an_older_client_reads_but_changes_no_project() {
    let Some(bridge) = fresh_bridge().await else { return };
    let (router, cookie) = signed_in_router(&bridge).await;
    let client = |model: Option<u32>| {
        BridgeStore::new(Arc::new(RouterTransport {
            router: router.clone(),
            cookie: cookie.clone(),
            model,
        }))
        .storage()
    };
    let (current, older, unsaid) = (client(Some(MODEL)), client(Some(MODEL - 1)), client(None));
    let collection = current
        .collections()
        .create(NewCollection {
            name: "shapes".into(),
            description: String::new(),
            owner: None,
            id: None,
        })
        .await
        .expect("create a project");
    let api = current
        .tree()
        .create_api(collection.id.clone(), None, "kept".into())
        .await
        .expect("the current client changes the project");

    for client in [&older, &unsaid] {
        let tree = client.tree().load(collection.id.clone()).await.expect("it reads");
        assert_eq!(tree.apis.len(), 1);
        let refused = client
            .tree()
            .save_request(collection.id.clone(), api.item.id.clone(), Default::default())
            .await;
        assert!(
            matches!(
                refused,
                Err(StoreError::Refused {
                    reason: Refusal::ClientTooOld
                })
            ),
            "{refused:?}"
        );
        client.prefs().app().await.expect("its own things are its own");
    }

    let request = Request::post(STORE_PATH)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::COOKIE, cookie.clone())
        .body(Body::from(serde_json::to_vec(&Call::CollectionsList).expect("a call")))
        .expect("a request");
    let response = router.clone().oneshot(request).await.expect("an answer");
    assert_eq!(
        response
            .headers()
            .get(MODEL_HEADER)
            .and_then(|value| value.to_str().ok()),
        Some(MODEL.to_string().as_str())
    );
}

/// A server on this machine that answers every request with `pong`.
async fn pong_server() -> std::net::SocketAddr {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("address");
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buffer = [0u8; 4096];
                let _ = stream.read(&mut buffer).await;
                let _ = stream
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: 4\r\n\r\npong")
                    .await;
            });
        }
    });
    address
}

async fn signed_in_router(bridge: &Bridge) -> (Router, String) {
    let router = bridge.router(None);
    let form = json!({"token": SETUP_TOKEN, "name": "admin", "password": "long enough"});
    let (status, set_cookie, body) = send(&router, "POST", "/v1/setup", None, Some(form)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    (router, cookie_pair(&set_cookie.expect("a cookie")))
}

/// The page's engine through the bridge's: sent from the server, for a
/// signed-in account, only where the target policy allows.
#[tokio::test]
async fn requests_are_sent_by_the_bridge() {
    let target = pong_server().await;
    let request = PreparedRequest {
        method: HttpMethod::Get,
        url: format!("http://{target}/ping"),
        timeouts: Timeouts::default().effective(),
        ..Default::default()
    };

    // A deployed bridge does not reach its own host.
    let Some(bridge) = fresh_bridge().await else { return };
    let (router, cookie) = signed_in_router(&bridge).await;
    let engine = BridgeHttpEngine::new(Arc::new(RouterTransport {
        router: router.clone(),
        cookie: cookie.clone(),
        model: Some(MODEL),
    }));
    assert_eq!(
        engine.send(request.clone()).await,
        Err(SendError::Forbidden {
            target: "127.0.0.1".into()
        })
    );
    // Nobody signed in: nothing is sent.
    let anonymous = BridgeHttpEngine::new(Arc::new(RouterTransport {
        router,
        cookie: String::new(),
        model: Some(MODEL),
    }));
    assert_eq!(
        anonymous.send(request.clone()).await,
        Err(SendError::Bridge {
            message: "not signed in".into()
        })
    );

    // Allowed back by its administrator.
    let Some(bridge) = fresh_bridge_sending_to(vec!["127.0.0.0/8".parse().expect("a range")]).await else {
        return;
    };
    let (router, cookie) = signed_in_router(&bridge).await;
    let engine = BridgeHttpEngine::new(Arc::new(RouterTransport {
        router,
        cookie,
        model: Some(MODEL),
    }));
    let exchange = engine.send(request).await.expect("an exchange");
    assert_eq!(exchange.status, 200);
    assert_eq!(exchange.body, b"pong");
    assert_eq!(exchange.stats.remote_addr, target.to_string());
}

/// The directory through the page's store: an administrator's invitation
/// link makes an account (`docs/server-sync.md` §5), which signs in at once
/// and with its password later, and sees its own space.
#[tokio::test]
async fn the_directory_over_the_bridge() {
    let Some(bridge) = fresh_bridge().await else { return };
    let (router, cookie) = signed_in_router(&bridge).await;
    let admin = BridgeStore::new(Arc::new(RouterTransport {
        router: router.clone(),
        cookie,
        model: Some(MODEL),
    }))
    .directory();
    let me = admin.me().await.expect("me");
    assert!(me.account.admin && me.teams.len() == 1 && me.teams[0].personal);
    let made = admin.create_invite(None).await.expect("an invitation");
    assert_eq!(
        admin.invites().await.expect("invites"),
        std::slice::from_ref(&made.invite)
    );

    // What the link says, before anyone signs in.
    let token = json!({"token": made.token});
    let (status, _, body) = send(&router, "POST", "/v1/invite", None, Some(token.clone())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let info: Value = serde_json::from_str(&body).expect("json");
    assert_eq!(info["inviter"], "admin");

    let form =
        |name: &str| json!({"token": made.token, "name": name, "displayName": "Erin", "password": "erins password"});
    let (status, _, _) = send(&router, "POST", "/v1/invite/accept", None, Some(form("admin"))).await;
    assert_eq!(status, StatusCode::CONFLICT, "the name is taken");
    let (status, set_cookie, body) = send(&router, "POST", "/v1/invite/accept", None, Some(form("erin"))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let erin = BridgeStore::new(Arc::new(RouterTransport {
        router: router.clone(),
        cookie: cookie_pair(&set_cookie.expect("signed in")),
        model: Some(MODEL),
    }))
    .directory();
    let me = erin.me().await.expect("me");
    assert_eq!((me.account.label(), me.teams.len()), ("Erin", 1));
    assert_eq!(
        erin.create_invite(None).await,
        Err(StoreError::Refused {
            reason: Refusal::AdminOnly
        })
    );
    // Used once.
    let (status, _, _) = send(&router, "POST", "/v1/invite/accept", None, Some(form("erin2"))).await;
    assert_eq!(status, StatusCode::GONE);
    let (status, _, _) = send(&router, "POST", "/v1/invite", None, Some(token)).await;
    assert_eq!(status, StatusCode::GONE);

    let login = json!({"name": "erin", "password": "erins password"});
    let (status, _, body) = send(&router, "POST", "/v1/login", None, Some(login)).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // Taken back, a link opens nothing.
    let revoked = admin.create_invite(None).await.expect("an invitation");
    admin.revoke_invite(revoked.invite.id).await.expect("revoke");
    let form = json!({"token": revoked.token, "name": "fred", "password": "freds password"});
    let (status, _, _) = send(&router, "POST", "/v1/invite/accept", None, Some(form)).await;
    assert_eq!(status, StatusCode::GONE);
    assert!(admin.invites().await.expect("invites").is_empty());
}

/// The desktop's way in (`docs/server-sync.md` step 5): a bearer sign-in
/// over a real socket, through the desktop's own engine. The token comes in
/// the body and no cookie is set; sent back, it is the session, until the
/// desktop signs out.
#[tokio::test]
async fn a_client_of_its_own_signs_in_with_a_bearer_token() {
    use cyberapi_store_bridge::{EngineTransport, LoginForm, SignInError, session_me, sign_in, sign_out};
    let Some(bridge) = fresh_bridge().await else { return };
    let (router, _) = signed_in_router(&bridge).await;

    // No cookie for a bearer client.
    let form = json!({"name": "admin", "password": "long enough", "bearer": true});
    let (status, set_cookie, body) = send(&router, "POST", "/v1/login", None, Some(form)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(set_cookie, None);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = format!("http://{}", listener.local_addr().expect("address"));
    tokio::spawn(async move {
        let service = router.into_make_service_with_connect_info::<std::net::SocketAddr>();
        let _ = axum::serve(listener, service).await;
    });
    let engine: Arc<dyn HttpEngine> = Arc::new(NativeEngine::new(
        tokio::runtime::Handle::current(),
        TargetPolicy::Anywhere,
    ));
    let login = |password: &str| LoginForm {
        name: "admin".into(),
        password: password.into(),
        bearer: false,
        remember: true,
    };
    assert_eq!(
        sign_in(engine.clone(), address.clone(), login("wrong one")).await,
        Err(SignInError::WrongLogin)
    );
    let token = sign_in(engine.clone(), address.clone(), login("long enough"))
        .await
        .expect("a token");

    let transport = EngineTransport::new(engine.clone(), address.clone(), Some(token.clone()));
    let me = session_me(&transport).await.expect("an answer").expect("signed in");
    assert!(me.account.admin);
    let storage = BridgeStore::new(Arc::new(transport.clone())).storage();
    assert!(storage.collections().list().await.expect("projects").is_empty());

    sign_out(&transport).await.expect("signed out");
    assert_eq!(
        session_me(&transport).await,
        Ok(None),
        "the token is no session any more"
    );
    let nobody = EngineTransport::new(engine, address, None);
    assert_eq!(session_me(&nobody).await, Ok(None));
}

/// Under a base path the page and the API are below it and nowhere else,
/// and the login cookie is kept to it.
#[tokio::test]
async fn a_bridge_under_a_base_path_answers_only_there() {
    let Some(bridge) = fresh_bridge_at(vec![], "/cyberapi".into()).await else {
        return;
    };
    let router = bridge.router(None);

    assert_eq!(
        get_location(&router, "/cyberapi").await,
        (StatusCode::TEMPORARY_REDIRECT, Some("/cyberapi/".into())),
        "the page resolves against its own address, so it needs the slash"
    );
    assert_eq!(
        get_location(&router, "/cyberapi?x=1").await.1,
        Some("/cyberapi/?x=1".into())
    );
    let (status, _, body) = send(&router, "GET", "/cyberapi/", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("<html"), "the page");
    for outside in ["/", "/index.html", "/v1/setup", "/cyberapix/"] {
        let (status, ..) = send(&router, "GET", outside, None, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{outside}");
    }

    let (status, _, body) = send(&router, "GET", "/cyberapi/v1/setup", None, None).await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, r#"{"needed":true}"#));
    let form = json!({"token": SETUP_TOKEN, "name": "admin", "password": "long enough", "remember": false});
    let (status, set_cookie, body) = send(&router, "POST", "/cyberapi/v1/setup", None, Some(form)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let set_cookie = set_cookie.expect("a cookie");
    assert!(set_cookie.contains("Path=/cyberapi/"), "{set_cookie}");

    let (status, set_cookie, _) = send(
        &router,
        "POST",
        "/cyberapi/v1/login",
        None,
        Some(json!({"name": "admin", "password": "long enough"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let set_cookie = set_cookie.expect("a cookie");
    assert!(set_cookie.contains("Path=/cyberapi/"), "{set_cookie}");
    let cookie = cookie_pair(&set_cookie);
    let (status, ..) = send(&router, "GET", "/cyberapi/v1/session", Some(&cookie), None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, set_cookie, _) = send(&router, "POST", "/cyberapi/v1/logout", Some(&cookie), None).await;
    let set_cookie = set_cookie.expect("a cookie");
    assert!(
        set_cookie.contains("Path=/cyberapi/") && set_cookie.contains("Max-Age=0"),
        "the cookie cleared where it was set: {set_cookie}"
    );
}

/// "Keep me signed in" is on unless the page says otherwise: a kept login
/// lasts its 30 days; one not kept ends with the browser, and on the bridge
/// within the day.
#[tokio::test]
async fn a_login_is_kept_unless_asked_not_to_be() {
    let Some(bridge) = fresh_bridge().await else { return };
    let router = bridge.router(None);
    let form = json!({"token": SETUP_TOKEN, "name": "admin", "password": "long enough"});
    let (status, set_cookie, _) = send(&router, "POST", "/v1/setup", None, Some(form)).await;
    assert_eq!(status, StatusCode::OK);
    let kept = set_cookie.expect("a cookie");
    assert!(
        kept.contains(&format!("Max-Age={}", cyberapi_bridge::KEPT_SESSION)),
        "{kept}"
    );
    assert!(session_lasts(&bridge, &kept, cyberapi_bridge::KEPT_SESSION - 60).await);

    let login = |remember: bool| json!({"name": "admin", "password": "long enough", "remember": remember});
    let (status, set_cookie, _) = send(&router, "POST", "/v1/login", None, Some(login(false))).await;
    assert_eq!(status, StatusCode::OK);
    let unkept = set_cookie.expect("a cookie");
    assert!(!unkept.contains("Max-Age"), "gone when the browser closes: {unkept}");
    assert!(session_lasts(&bridge, &unkept, cyberapi_bridge::UNKEPT_SESSION - 60).await);
    assert!(
        !session_lasts(&bridge, &unkept, cyberapi_bridge::UNKEPT_SESSION + 60).await,
        "and not past the day on the bridge"
    );
    let (status, ..) = send(&router, "GET", "/v1/session", Some(&cookie_pair(&unkept)), None).await;
    assert_eq!(status, StatusCode::OK);

    let (_, set_cookie, _) = send(&router, "POST", "/v1/login", None, Some(login(true))).await;
    assert!(set_cookie.expect("a cookie").contains("Max-Age="));
}

/// One JSON-RPC request to `/v1/mcp`, with the token given; the status and
/// the body as JSON (null when there is none).
async fn mcp(router: &Router, authorization: Option<&str>, cookie: Option<&str>, body: Value) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method("POST")
        .uri("/v1/mcp")
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(authorization) = authorization {
        request = request.header(header::AUTHORIZATION, authorization);
    }
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    let request = request.body(Body::from(body.to_string())).expect("a request");
    let response = router.clone().oneshot(request).await.expect("an answer");
    let status = response.status();
    let bytes = response.into_body().collect().await.expect("a body").to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

/// A tool's call, its text parsed back into JSON when it is JSON, and
/// whether the tool said it failed.
async fn tool(router: &Router, token: &str, name: &str, arguments: Value) -> (Value, bool) {
    let call =
        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}});
    let (status, body) = mcp(router, Some(&format!("Bearer {token}")), None, call).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let result = &body["result"];
    let text = result["content"][0]["text"].as_str().unwrap_or_default();
    let value = serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.into()));
    (value, result["isError"] == json!(true))
}

/// An AI assistant at `/v1/mcp` (zedis-bridge's design): only an MCP token
/// signs in there, the tools read what its account sees with the secrets
/// masked, and only a token that may send sends — where its account edits.
#[tokio::test]
async fn an_assistant_reads_with_a_token_and_sends_only_when_allowed() {
    use cyberapi_core::access::{CollectionRole, Grantee};
    use cyberapi_core::directory::NewMcpToken;
    use cyberapi_core::model::{HttpRequest, KvParam, ProjectSettings, VariableCategory};
    use cyberapi_store::{NewCollection, NewVariable};
    use cyberapi_store_sql::NewAccount;

    let target = pong_server().await;
    let Some(bridge) = fresh_bridge_sending_to(vec!["127.0.0.0/8".parse().expect("a range")]).await else {
        return;
    };
    let (router, cookie) = signed_in_router(&bridge).await;
    let store = bridge.store();
    let account = |name: &str| NewAccount {
        name: name.into(),
        display_name: name.into(),
        password_hash: "unused".into(),
        admin: false,
    };
    let ann = store.create_account(account("ann")).await.expect("ann");
    let bob = store.create_account(account("bob")).await.expect("bob");
    let storage = store.scoped(ann.clone());
    let project = storage
        .collections()
        .create(NewCollection {
            name: "shop".into(),
            description: "orders".into(),
            owner: None,
            id: None,
        })
        .await
        .expect("a project");
    let api = storage
        .tree()
        .create_api(project.id.clone(), None, "ping".into())
        .await
        .expect("an API")
        .item;
    let param = |key: &str, value: &str| KvParam {
        key: key.into(),
        value: value.into(),
        enabled: true,
        ..Default::default()
    };
    storage
        .tree()
        .save_request(
            project.id.clone(),
            api.id.clone(),
            HttpRequest {
                uri: "{{HOST}}/ping".into(),
                headers: vec![param("Authorization", "Bearer s3cret"), param("X-Token", "{{TOKEN}}")],
                body: r#"{"user":"ann","password":"hunter2"}"#.into(),
                auth: Auth::Basic {
                    username: "ann".into(),
                    password: "hunter2".into(),
                },
                // A1.
                assertions: vec![cyberapi_core::assertions::Assertion {
                    expected: "200".into(),
                    ..Default::default()
                }],
                examples: vec![cyberapi_core::model::Example {
                    name: "ok".into(),
                    status: 200,
                    headers: vec![("content-type".into(), "application/json".into())],
                    body: r#"{"pong":true}"#.into(),
                }],
                ..Default::default()
            },
        )
        .await
        .expect("its request");
    for (name, value) in [("HOST", format!("http://{target}")), ("TOKEN", "t0ken".into())] {
        storage
            .variables()
            .create(NewVariable {
                collection: project.id.clone(),
                category: VariableCategory::Environment,
                name: name.into(),
                value,
                enabled: true,
                environment: None,
            })
            .await
            .expect("a variable");
    }
    // #61: a named environment, and a variable in it.
    let staging = storage
        .variables()
        .create_environment(project.id.clone(), "staging".into())
        .await
        .expect("an environment");
    storage
        .variables()
        .create(NewVariable {
            collection: project.id.clone(),
            category: VariableCategory::Custom,
            name: "user".into(),
            value: "stage-user".into(),
            enabled: true,
            environment: Some(staging.id.clone()),
        })
        .await
        .expect("a variable in it");
    let issue_with = |who, name: &str, can_send, can_write| {
        let directory = store.directory(who);
        let input = NewMcpToken {
            name: name.into(),
            can_send,
            can_write,
            days: None,
        };
        async move { directory.issue_mcp_token(input).await.expect("a token") }
    };
    let issue = |who, name: &str, can_send| issue_with(who, name, can_send, false);
    let reader = issue(ann.clone(), "reader", false).await;
    let sender = issue(ann.clone(), "sender", true).await;
    // H1.
    let writer = issue_with(ann.clone(), "writer", false, true).await;
    assert!(writer.token.can_write && !sender.token.can_write);

    // Only a token signs in here: not the page's cookie, nor nothing.
    let ping = json!({"jsonrpc": "2.0", "id": 1, "method": "ping"});
    assert_eq!(mcp(&router, None, None, ping.clone()).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(
        mcp(&router, None, Some(&cookie), ping.clone()).await.0,
        StatusCode::UNAUTHORIZED
    );
    let wrong = format!("Bearer {}0", reader.secret);
    assert_eq!(
        mcp(&router, Some(&wrong), None, ping.clone()).await.0,
        StatusCode::UNAUTHORIZED
    );
    // And a token is no session anywhere else.
    let (status, _, _) = send_bearer(&router, STORE_PATH, &reader.secret).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // The handshake, a notification, the tools.
    let bearer = format!("Bearer {}", reader.secret);
    let initialize =
        json!({"jsonrpc": "2.0", "id": "a", "method": "initialize", "params": {"protocolVersion": "2025-03-26"}});
    let (_, body) = mcp(&router, Some(&bearer), None, initialize).await;
    assert_eq!(body["result"]["protocolVersion"], json!("2025-03-26"));
    assert_eq!(body["result"]["serverInfo"]["name"], json!("cyberapi-bridge"));
    let notified = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    assert_eq!(
        mcp(&router, Some(&bearer), None, notified).await.0,
        StatusCode::ACCEPTED
    );
    let names = |body: &Value| -> Vec<String> {
        body["result"]["tools"]
            .as_array()
            .map(|tools| {
                tools
                    .iter()
                    .filter_map(|tool| tool["name"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    let list = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"});
    let (_, body) = mcp(&router, Some(&bearer), None, list.clone()).await;
    assert_eq!(
        names(&body),
        ["list_projects", "list_apis", "get_api", "get_variables", "get_history"]
    );
    let (_, body) = mcp(&router, Some(&format!("Bearer {}", sender.secret)), None, list.clone()).await;
    assert!(names(&body).contains(&"send_api".to_string()));
    assert!(!names(&body).contains(&"create_api".to_string()));
    let (_, body) = mcp(&router, Some(&format!("Bearer {}", writer.secret)), None, list).await;
    assert!(names(&body).contains(&"create_api".to_string()) && names(&body).contains(&"update_api".to_string()));
    let listed = store.directory(ann.clone()).mcp_tokens().await.expect("listed");
    assert!(
        listed.iter().any(|token| token.name == "writer" && token.can_write),
        "kept as allowed"
    );

    // What it reads, with the secrets masked and the templates kept.
    let (projects, _) = tool(&router, &reader.secret, "list_projects", json!({})).await;
    assert_eq!(projects[0]["name"], json!("shop"));
    assert_eq!(projects[0]["apis"], json!(1));
    let (apis, _) = tool(&router, &reader.secret, "list_apis", json!({"project": "shop"})).await;
    assert_eq!(apis[0]["path"], json!("ping"));
    let (got, _) = tool(
        &router,
        &reader.secret,
        "get_api",
        json!({"project": "shop", "api": "ping"}),
    )
    .await;
    assert_eq!(got["headers"][0]["value"], json!("***"));
    assert_eq!(got["headers"][1]["value"], json!("{{TOKEN}}"));
    assert_eq!(
        got["assertions"],
        json!([{"enabled": true, "subject": "status", "target": "", "op": "equals", "expected": "200"}])
    );
    assert_eq!(
        got["auth"],
        json!({"type": "basic", "username": "ann", "password": "***"})
    );
    assert!(
        got["body"]
            .as_str()
            .is_some_and(|body| body.contains("***") && !body.contains("hunter2"))
    );
    let (variables, _) = tool(&router, &reader.secret, "get_variables", json!({"project": "shop"})).await;
    assert_eq!(variables["environments"][0]["value"], json!(format!("http://{target}")));
    assert_eq!(variables["environments"][1]["value"], json!("***"));
    assert_eq!(variables["namedEnvironments"], json!(["staging"]));
    assert_eq!(variables["custom"][0]["environment"], json!("staging"));
    assert_eq!(variables["environments"][0]["environment"], Json::Null);
    assert_eq!(variables["selected"], Json::Null);
    let (missing, failed) = tool(
        &router,
        &reader.secret,
        "get_api",
        json!({"project": "shop", "api": "nope"}),
    )
    .await;
    assert!(failed && missing.as_str().is_some_and(|why| why.contains("list_apis")));

    // Sending: not with a reading token; with a sending one, from the bridge,
    // into the history.
    let (refused, failed) = tool(
        &router,
        &reader.secret,
        "send_api",
        json!({"project": "shop", "api": "ping"}),
    )
    .await;
    assert!(failed && refused.as_str().is_some_and(|why| why.contains("may not send")));
    let (answer, failed) = tool(
        &router,
        &sender.secret,
        "send_api",
        json!({"project": "shop", "api": "ping"}),
    )
    .await;
    assert!(!failed, "{answer}");
    assert_eq!(
        (answer["status"].clone(), answer["body"].clone()),
        (json!(200), json!("pong"))
    );
    // H1: each enabled assertion's result, on this answer only.
    assert_eq!(
        answer["assertions"],
        json!([{"index": 0, "subject": "status", "op": "equals", "expected": "200", "passed": true}])
    );
    let (history, _) = tool(
        &router,
        &reader.secret,
        "get_history",
        json!({"project": "shop", "api": "ping"}),
    )
    .await;
    assert_eq!(history.as_array().map(Vec::len), Some(1));
    assert!(history[0].get("assertions").is_none(), "results are not kept");
    // In a named environment, or one the project does not have.
    let (staged, failed) = tool(
        &router,
        &sender.secret,
        "send_api",
        json!({"project": "shop", "api": "ping", "environment": "Staging"}),
    )
    .await;
    assert!(!failed, "{staged}");
    let (nowhere, failed) = tool(
        &router,
        &sender.secret,
        "send_api",
        json!({"project": "shop", "api": "ping", "environment": "prod"}),
    )
    .await;
    assert!(
        failed && nowhere.as_str().is_some_and(|why| why.contains("staging")),
        "{nowhere}"
    );
    // D6: in production, what may change something is refused; a GET goes.
    let drop = storage
        .tree()
        .create_api(project.id.clone(), None, "drop".into())
        .await
        .expect("an API")
        .item;
    storage
        .tree()
        .save_request(
            project.id.clone(),
            drop.id.clone(),
            HttpRequest {
                method: HttpMethod::Delete,
                uri: "{{HOST}}/ping".into(),
                ..Default::default()
            },
        )
        .await
        .expect("its request");
    storage
        .tree()
        .set_project_settings(
            project.id.clone(),
            ProjectSettings {
                protected_environments: vec![staging.id.clone()],
                ..Default::default()
            },
        )
        .await
        .expect("staging is production");
    let (refused, failed) = tool(
        &router,
        &sender.secret,
        "send_api",
        json!({"project": "shop", "api": "drop", "environment": "staging"}),
    )
    .await;
    assert!(
        failed && refused.as_str().is_some_and(|why| why.contains("production")),
        "{refused}"
    );
    let (read, failed) = tool(
        &router,
        &sender.secret,
        "send_api",
        json!({"project": "shop", "api": "ping", "environment": "staging"}),
    )
    .await;
    assert!(!failed, "a GET goes: {read}");

    // H1: making and changing, with a token allowed to; never with another.
    let (refused, failed) = tool(
        &router,
        &sender.secret,
        "create_api",
        json!({"project": "shop", "name": "orders"}),
    )
    .await;
    assert!(failed && refused.as_str().is_some_and(|why| why.contains("may not change")));
    let folder = storage
        .tree()
        .create_folder(project.id.clone(), None, "users".into())
        .await
        .expect("a folder")
        .item;
    let (made, failed) = tool(
        &router,
        &writer.secret,
        "create_api",
        json!({"project": "shop", "name": "list", "folder": "users", "method": "GET",
               "url": "{{HOST}}/users?page=1", "headers": {"Accept": "application/json"},
               "description": "Lists the users."}),
    )
    .await;
    assert!(!failed, "{made}");
    assert_eq!(made["path"], json!("users/list"));
    assert_eq!(made["url"], json!("{{HOST}}/users"));
    assert_eq!(made["query"][0]["name"], json!("page"));
    assert_eq!(made["description"], json!("Lists the users."));
    let data = storage.tree().load(project.id.clone()).await.expect("the tree");
    let kept = data.apis.iter().find(|api| api.name == "list").expect("made");
    assert!(
        data.folders
            .iter()
            .any(|f| f.id == folder.id && f.children.contains(&kept.id))
    );
    let (changed, failed) = tool(
        &router,
        &writer.secret,
        "update_api",
        json!({"project": "shop", "api": "users/list", "name": "list users", "method": "POST",
               "contentType": "json", "body": {"page": 2}}),
    )
    .await;
    assert!(!failed, "{changed}");
    assert_eq!(changed["name"], json!("list users"));
    assert_eq!(changed["method"], json!("POST"));
    assert_eq!(changed["url"], json!("{{HOST}}/users"), "not given, kept");
    assert_eq!(changed["description"], json!("Lists the users."));
    let (bad, failed) = tool(
        &router,
        &writer.secret,
        "update_api",
        json!({"project": "shop", "api": "users/list users", "method": "FETCH"}),
    )
    .await;
    assert!(
        failed && bad.as_str().is_some_and(|why| why.contains("no method")),
        "{bad}"
    );

    // Where its account only views, a sending token does not send.
    store
        .set_grant(
            &project.id,
            &Grantee::Account(bob.clone()),
            Some(CollectionRole::Viewer),
        )
        .await
        .expect("bob views it");
    let bobs = issue(bob.clone(), "bobs", true).await;
    let (refused, failed) = tool(
        &router,
        &bobs.secret,
        "send_api",
        json!({"project": "shop", "api": "ping"}),
    )
    .await;
    assert!(failed && refused.as_str().is_some_and(|why| why.contains("editor")));
    let (seen, _) = tool(
        &router,
        &bobs.secret,
        "get_api",
        json!({"project": "shop", "api": "ping"}),
    )
    .await;
    assert_eq!(seen["method"], json!("GET"), "it reads what it views");
    // H1: nor does a writing token write there.
    let bobs_writer = issue_with(bob.clone(), "bobs-writer", false, true).await;
    let (refused, failed) = tool(
        &router,
        &bobs_writer.secret,
        "update_api",
        json!({"project": "shop", "api": "ping", "url": "http://elsewhere.test"}),
    )
    .await;
    assert!(failed, "a viewer's token changes nothing: {refused}");

    // G2b: shared mock endpoint answers CORS preflights and signed-in / token requests.
    let preflight = Request::builder()
        .method("OPTIONS")
        .uri(format!("/v1/mock/{}/ping", project.id))
        .header("access-control-request-method", "GET")
        .header("access-control-request-headers", "authorization,x-mock-example")
        .body(Body::empty())
        .expect("preflight");
    let preflight_resp = router.clone().oneshot(preflight).await.expect("preflight response");
    assert_eq!(preflight_resp.status(), StatusCode::NO_CONTENT);
    let (mock_status, _, mock_body) = send(
        &router,
        "GET",
        &format!("/v1/mock/{}/ping?token={}", project.id, reader.secret),
        None,
        None,
    )
    .await;
    assert_eq!(mock_status, StatusCode::OK);
    assert_eq!(mock_body, r#"{"pong":true}"#);

    // G3: read-only HTML project documentation renders with secrets masked.
    let (docs_status, _, docs_body) = send(
        &router,
        "GET",
        &format!("/v1/docs/{}?token={}", project.id, reader.secret),
        None,
        None,
    )
    .await;
    assert_eq!(docs_status, StatusCode::OK);
    assert!(docs_body.contains("<!DOCTYPE html>") && docs_body.contains("shop"));
    assert!(!docs_body.contains("hunter2") && !docs_body.contains("s3cret"));

    // Revoked, it signs in no more.
    store
        .directory(ann)
        .revoke_mcp_token(reader.token.id.clone())
        .await
        .expect("revoke");
    assert_eq!(
        mcp(&router, Some(&bearer), None, ping).await.0,
        StatusCode::UNAUTHORIZED
    );
}

/// A browser that opens the docs page while signed out is sent to sign in.
/// The return address is the docs path only. A signed-in navigation is the
/// document (here, 404: the project is not there), and a page `fetch` stays 401.
#[tokio::test]
async fn an_unsigned_browser_opening_docs_is_sent_to_sign_in() {
    let Some(bridge) = fresh_bridge_at(vec![], "/tools".into()).await else {
        return;
    };
    let router = bridge.router(None);
    let path = "/tools/v1/docs/proj";

    let (status, _, body) = send(&router, "GET", path, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.contains("Sign in"), "{body}");

    let (status, location) = navigate(&router, path).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(location.as_deref(), Some("/tools/?next=%2Ftools%2Fv1%2Fdocs%2Fproj"));

    let (status, location) = navigate(&router, &format!("{path}?token=cat_secret")).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert_eq!(
        location.as_deref(),
        Some("/tools/?next=%2Ftools%2Fv1%2Fdocs%2Fproj"),
        "a token in the address does not ride along to the sign-in page"
    );

    let fetch = Request::builder()
        .uri(path)
        .header(header::ACCEPT, "text/html")
        .header("sec-fetch-mode", "cors")
        .body(Body::empty())
        .expect("a request");
    let response = router.clone().oneshot(fetch).await.expect("an answer");
    assert_eq!(
        response.status(),
        StatusCode::UNAUTHORIZED,
        "the page's own fetch is not sent to sign in"
    );

    let form = json!({
        "token": SETUP_TOKEN,
        "name": "admin",
        "displayName": "The Admin",
        "password": "long enough"
    });
    let (status, set_cookie, body) = send(&router, "POST", "/tools/v1/setup", None, Some(form)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let cookie = cookie_pair(&set_cookie.expect("a cookie"));
    let authed = Request::builder()
        .uri(path)
        .header(header::COOKIE, cookie)
        .header("sec-fetch-mode", "navigate")
        .header("sec-fetch-dest", "document")
        .body(Body::empty())
        .expect("a request");
    let response = router.oneshot(authed).await.expect("an answer");
    assert_eq!(
        response.status(),
        StatusCode::NOT_FOUND,
        "signed in: the missing project, not another sign-in"
    );
}

/// A published project is readable with no session. A private one is not,
/// and a bad token on a published project does not hide the page. Secrets
/// in the document stay masked.
#[tokio::test]
async fn a_published_project_can_be_read_without_signing_in() {
    use cyberapi_core::model::{HttpRequest, KvParam, ProjectSettings};
    use cyberapi_store::NewCollection;
    use cyberapi_store_sql::NewAccount;

    let Some(bridge) = fresh_bridge().await else {
        return;
    };
    let store = bridge.store().clone();
    let ann = store
        .create_account(NewAccount {
            name: "ann".into(),
            display_name: "Ann".into(),
            password_hash: "unused".into(),
            admin: false,
        })
        .await
        .expect("ann");
    let storage = store.scoped(ann);
    let project = storage
        .collections()
        .create(NewCollection {
            name: "Harbor".into(),
            description: "Docs".into(),
            owner: None,
            id: None,
        })
        .await
        .expect("a project");
    let api = storage
        .tree()
        .create_api(project.id.clone(), None, "ping".into())
        .await
        .expect("an API")
        .item;
    storage
        .tree()
        .save_request(
            project.id.clone(),
            api.id,
            HttpRequest {
                uri: "/ping".into(),
                body: r#"{"password":"hunter2"}"#.into(),
                auth: Auth::Basic {
                    username: "ann".into(),
                    password: "hunter2".into(),
                },
                headers: vec![KvParam {
                    key: "Authorization".into(),
                    value: "Bearer s3cret".into(),
                    enabled: true,
                    ..Default::default()
                }],
                ..Default::default()
            },
        )
        .await
        .expect("the request");
    let path = format!("/v1/docs/{}", project.id);
    let router = bridge.router(None);

    let (status, _, body) = send(&router, "GET", &path, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "private until published: {body}");
    let (status, location) = navigate(&router, &path).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    let expected = format!("/?next=%2Fv1%2Fdocs%2F{}", project.id);
    assert_eq!(location.as_deref(), Some(expected.as_str()));

    storage
        .tree()
        .set_project_settings(
            project.id.clone(),
            ProjectSettings {
                public_docs: true,
                ..Default::default()
            },
        )
        .await
        .expect("publish");
    let (status, _, body) = send(&router, "GET", &path, None, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("Harbor") && body.contains("<!DOCTYPE html>"), "{body}");
    assert!(!body.contains("hunter2") && !body.contains("s3cret"), "{body}");
    let (status, _, body) = send(&router, "GET", &format!("{path}?token=cat_nope"), None, None).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a bad token does not hide a published page: {body}"
    );
    let shown = router
        .clone()
        .oneshot(Request::builder().uri(&path).body(Body::empty()).expect("a request"))
        .await
        .expect("an answer");
    assert_eq!(shown.status(), StatusCode::OK);
    assert_eq!(
        shown
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|value| value.to_str().ok()),
        Some("private, no-cache")
    );
    let etag = shown
        .headers()
        .get(header::ETAG)
        .and_then(|value| value.to_str().ok())
        .expect("an etag")
        .to_string();
    let fresh = router
        .clone()
        .oneshot(
            Request::builder()
                .uri(&path)
                .header(header::IF_NONE_MATCH, &etag)
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("an answer");
    assert_eq!(fresh.status(), StatusCode::NOT_MODIFIED);

    // Direct Markdown endpoint (`?format=md` and `Accept: text/markdown`) for LLMs.
    let md_query_res = router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("{path}?format=md"))
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("an answer");
    assert_eq!(md_query_res.status(), StatusCode::OK);
    assert_eq!(
        md_query_res
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("text/markdown; charset=utf-8")
    );
    let md_etag = md_query_res
        .headers()
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .expect("md etag")
        .to_string();
    assert_ne!(md_etag, etag);
    let md_bytes = md_query_res.into_body().collect().await.expect("md body").to_bytes();
    let md_body = String::from_utf8_lossy(&md_bytes);
    assert!(md_body.starts_with("# Harbor\n"), "{md_body}");
    assert!(md_body.contains("`/ping`"), "{md_body}");
    assert!(!md_body.contains("<!DOCTYPE html>"), "{md_body}");
    assert!(!md_body.contains("hunter2") && !md_body.contains("s3cret"), "{md_body}");

    let md_accept_res = router
        .clone()
        .oneshot(
            Request::builder()
                .uri(&path)
                .header(header::ACCEPT, "text/markdown")
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("an answer");
    assert_eq!(md_accept_res.status(), StatusCode::OK);
    assert_eq!(
        md_accept_res
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("text/markdown; charset=utf-8")
    );

    let md_fresh = router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("{path}?format=md"))
                .header(header::IF_NONE_MATCH, &md_etag)
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("an answer");
    assert_eq!(md_fresh.status(), StatusCode::NOT_MODIFIED);

    storage
        .tree()
        .set_project_settings(project.id.clone(), ProjectSettings::default())
        .await
        .expect("unpublish");
    let stale = router
        .clone()
        .oneshot(
            Request::builder()
                .uri(&path)
                .header(header::IF_NONE_MATCH, &etag)
                .body(Body::empty())
                .expect("a request"),
        )
        .await
        .expect("an answer");
    assert_eq!(
        stale.status(),
        StatusCode::UNAUTHORIZED,
        "a remembered validator does not keep a page that is private again"
    );
    let (status, location) = navigate(&router, &path).await;
    assert_eq!(status, StatusCode::SEE_OTHER);
    assert!(location.as_deref().is_some_and(|to| to.starts_with("/?next=")));
    assert!(
        !location.unwrap_or_default().contains("cat_"),
        "the token is not copied"
    );
}

/// A document navigation to `path`: status and `Location`.
async fn navigate(router: &Router, path: &str) -> (StatusCode, Option<String>) {
    let request = Request::builder()
        .uri(path)
        .header(header::ACCEPT, "text/html,application/xhtml+xml")
        .header("sec-fetch-mode", "navigate")
        .header("sec-fetch-dest", "document")
        .body(Body::empty())
        .expect("a request");
    let response = router.clone().oneshot(request).await.expect("an answer");
    let cache = response
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    assert_eq!(cache.as_deref(), Some("no-store"), "the sign-in redirect is not cached");
    let location = response
        .headers()
        .get(header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    (response.status(), location)
}

/// A POST of an empty store call with a bearer token.
async fn send_bearer(router: &Router, path: &str, token: &str) -> (StatusCode, Option<String>, String) {
    let request = Request::builder()
        .method("POST")
        .uri(path)
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"call": "collectionsList"}).to_string()))
        .expect("a request");
    let response = router.clone().oneshot(request).await.expect("an answer");
    let status = response.status();
    let bytes = response.into_body().collect().await.expect("a body").to_bytes();
    (status, None, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test]
async fn scheduled_source_sync_end_to_end() {
    use cyberapi_core::model::{ImportSource, ProjectSettings};
    use cyberapi_core::{AccountId, Timestamp};
    use cyberapi_store_bridge::{SOURCE_SYNC_STATUS_PATH, SourceSyncStatus};
    use cyberapi_store_sql::SOURCE_SYNC_ACTOR;

    let Some(bridge) = fresh_bridge_sending_to(vec!["127.0.0.1/32".parse().expect("cidr")]).await else {
        return;
    };
    let router = bridge.router(None);

    let spec_v1 = json!({
        "openapi": "3.0.3",
        "info": {"title": "Mock API", "version": "1.0.0"},
        "paths": {
            "/users": {
                "get": {
                    "summary": "List users",
                    "parameters": [
                        {"name": "page", "in": "query", "schema": {"type": "string", "default": "1"}}
                    ],
                    "responses": {"200": {"description": "ok"}}
                }
            }
        }
    })
    .to_string();
    let spec_v2 = json!({
        "openapi": "3.0.3",
        "info": {"title": "Mock API", "version": "1.1.0"},
        "paths": {
            "/users": {
                "get": {
                    "summary": "List users",
                    "parameters": [
                        {"name": "page", "in": "query", "schema": {"type": "string", "default": "1"}}
                    ],
                    "responses": {"200": {"description": "ok"}}
                }
            },
            "/orders": {
                "post": {
                    "summary": "Create order",
                    "responses": {"200": {"description": "ok"}}
                }
            }
        }
    })
    .to_string();

    let mock_state = Arc::new(std::sync::Mutex::new((StatusCode::OK, spec_v1)));
    let mock_router = axum::Router::new().route(
        "/openapi.json",
        axum::routing::get({
            let mock_state = mock_state.clone();
            move || {
                let mock_state = mock_state.clone();
                async move {
                    let (status, body) = mock_state.lock().expect("mock lock").clone();
                    (status, [(header::CONTENT_TYPE, "application/json")], body)
                }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let mock_url = format!("http://{}/openapi.json", listener.local_addr().expect("addr"));
    tokio::spawn(async move {
        let _ = axum::serve(listener, mock_router.into_make_service()).await;
    });

    // 1. Setup admin account and create project with 15-minute server auto-sync.
    let (status, set_cookie, body) = send(
        &router,
        "POST",
        "/v1/setup",
        None,
        Some(json!({
            "token": SETUP_TOKEN,
            "name": "admin",
            "displayName": "Admin",
            "password": "long enough",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let cookie = cookie_pair(&set_cookie.expect("cookie"));
    let account: Value = serde_json::from_str(&body).expect("account json");
    let admin_id = AccountId::new(account["id"].as_str().expect("account id"));

    let scoped = bridge.store().scoped(admin_id.clone());
    let project = scoped
        .collections()
        .create(NewCollection {
            name: "Scheduled Bridge API".into(),
            ..Default::default()
        })
        .await
        .expect("create project");
    scoped
        .tree()
        .set_project_settings(
            project.id.clone(),
            ProjectSettings {
                source: Some(ImportSource {
                    url: mock_url,
                    folder: None,
                    auto_sync_minutes: Some(15),
                }),
                public_docs: true,
                ..Default::default()
            },
        )
        .await
        .expect("set settings");
    let initial_rev = scoped
        .collections()
        .get(project.id.clone())
        .await
        .expect("get initial")
        .revision;

    // 2. First tick at t0 imports endpoints and records `"ok"`.
    let base = 1_700_000_000_i64;
    let processed = bridge
        .tick_source_sync(Timestamp::from_unix(base))
        .await
        .expect("tick t0");
    assert_eq!(processed, 1);

    let after_t0 = scoped
        .collections()
        .get(project.id.clone())
        .await
        .expect("get after t0");
    assert!(after_t0.revision > initial_rev, "revision must bump on first import");
    let outline_t0 = scoped.tree().outline(project.id.clone()).await.expect("outline t0");
    assert_eq!(outline_t0.outline.apis.len(), 1);

    // Unauthenticated status call must return 401.
    let (unauth_status, _, _) = send(
        &router,
        "POST",
        SOURCE_SYNC_STATUS_PATH,
        None,
        Some(json!({"collection": project.id})),
    )
    .await;
    assert_eq!(unauth_status, StatusCode::UNAUTHORIZED);

    let (ok_status, _, status_body) = send(
        &router,
        "POST",
        SOURCE_SYNC_STATUS_PATH,
        Some(&cookie),
        Some(json!({"collection": project.id})),
    )
    .await;
    assert_eq!(ok_status, StatusCode::OK, "{status_body}");
    let statuses: Vec<SourceSyncStatus> = serde_json::from_str(&status_body).expect("statuses json");
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0].last_status, "ok");
    assert!(statuses[0].added_count >= 1);
    assert_eq!(statuses[0].last_error, None);

    // 3. Tick +5m before interval elapses does nothing.
    let skipped = bridge
        .tick_source_sync(Timestamp::from_unix(base + 5 * 60))
        .await
        .expect("tick +5m");
    assert_eq!(skipped, 0);

    // 4. Tick +16m with unchanged OpenAPI records `"unchanged"` without bumping revision.
    let unchanged = bridge
        .tick_source_sync(Timestamp::from_unix(base + 16 * 60))
        .await
        .expect("tick +16m");
    assert_eq!(unchanged, 1);
    let rev_unchanged = scoped
        .collections()
        .get(project.id.clone())
        .await
        .expect("get after unchanged")
        .revision;
    assert_eq!(rev_unchanged, after_t0.revision);

    let (_, _, unchanged_body) = send(
        &router,
        "POST",
        SOURCE_SYNC_STATUS_PATH,
        Some(&cookie),
        Some(json!({"collection": project.id})),
    )
    .await;
    let unchanged_statuses: Vec<SourceSyncStatus> =
        serde_json::from_str(&unchanged_body).expect("unchanged status json");
    assert_eq!(unchanged_statuses[0].last_status, "unchanged");

    // 5. Modify user query param value, update mock OpenAPI with `/orders`, and tick +32m.
    let users_api_id = outline_t0.outline.apis[0].id.clone();
    let users_api = scoped
        .tree()
        .api(project.id.clone(), users_api_id.clone())
        .await
        .expect("get users api");
    let mut edited_req = users_api.request;
    assert!(!edited_req.query.is_empty(), "expected query param from OpenAPI");
    edited_req.query[0].value = "42".into();
    scoped
        .tree()
        .save_request(project.id.clone(), users_api_id.clone(), edited_req)
        .await
        .expect("save user query param");
    let rev_before_v2 = scoped
        .collections()
        .get(project.id.clone())
        .await
        .expect("get before v2")
        .revision;
    {
        let mut guard = mock_state.lock().expect("mock lock");
        *guard = (StatusCode::OK, spec_v2);
    }

    let synced_v2 = bridge
        .tick_source_sync(Timestamp::from_unix(base + 32 * 60))
        .await
        .expect("tick +32m");
    assert_eq!(synced_v2, 1);

    let rev_after_v2 = scoped
        .collections()
        .get(project.id.clone())
        .await
        .expect("get after v2")
        .revision;
    assert!(rev_after_v2 > rev_before_v2);

    let outline_v2 = scoped.tree().outline(project.id.clone()).await.expect("outline v2");
    assert_eq!(outline_v2.outline.apis.len(), 2);
    let kept_users = scoped
        .tree()
        .api(project.id.clone(), users_api_id)
        .await
        .expect("users api kept");
    assert_eq!(kept_users.request.query[0].value, "42");
    assert!(
        outline_v2.outline.apis.iter().any(|a| a.uri.contains("/orders")),
        "expected /orders added: {:?}",
        outline_v2.outline.apis
    );

    let versions = bridge
        .store()
        .versions(admin_id)
        .versions(project.id.clone())
        .await
        .expect("versions");
    assert!(
        versions.iter().any(|v| v.by == SOURCE_SYNC_ACTOR),
        "expected version attributed to {SOURCE_SYNC_ACTOR}: {versions:?}"
    );

    let (docs_status, _, docs_body) = send(&router, "GET", &format!("/v1/docs/{}", project.id), None, None).await;
    assert_eq!(docs_status, StatusCode::OK);
    assert!(
        docs_body.contains("/orders") && docs_body.contains("Create order"),
        "expected updated docs to include /orders"
    );

    // 6. Upstream HTTP 500 records `"error"` without advancing revision.
    {
        let mut guard = mock_state.lock().expect("mock lock");
        *guard = (StatusCode::INTERNAL_SERVER_ERROR, "upstream failed".into());
    }
    let failed_tick = bridge
        .tick_source_sync(Timestamp::from_unix(base + 48 * 60))
        .await
        .expect("tick +48m");
    assert_eq!(failed_tick, 0);

    let rev_after_err = scoped
        .collections()
        .get(project.id.clone())
        .await
        .expect("get after err")
        .revision;
    assert_eq!(rev_after_err, rev_after_v2);

    let (err_status, _, err_body) = send(
        &router,
        "POST",
        SOURCE_SYNC_STATUS_PATH,
        Some(&cookie),
        Some(json!({"collection": project.id})),
    )
    .await;
    assert_eq!(err_status, StatusCode::OK);
    let err_statuses: Vec<SourceSyncStatus> = serde_json::from_str(&err_body).expect("err status json");
    assert_eq!(err_statuses[0].last_status, "error");
    assert!(
        err_statuses[0].last_error.as_deref().is_some_and(|e| !e.is_empty()),
        "expected recorded error message: {:?}",
        err_statuses[0]
    );
}

#[tokio::test]
async fn restrict_delete_to_managers_enforces_roles_over_bridge() {
    use cyberapi_core::access::{CollectionRole, Grantee};
    use cyberapi_store::conformance;

    let Some(bridge) = fresh_bridge().await else { return };
    let (router, admin_cookie) = signed_in_router(&bridge).await;
    let admin = BridgeStore::new(Arc::new(RouterTransport {
        router: router.clone(),
        cookie: admin_cookie,
        model: Some(MODEL),
    }));
    let invited = admin.directory().create_invite(None).await.expect("invite");
    let form =
        json!({"token": invited.token, "name": "editor", "displayName": "Editor", "password": "editors password"});
    let (status, set_cookie, body) = send(&router, "POST", "/v1/invite/accept", None, Some(form)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let editor = BridgeStore::new(Arc::new(RouterTransport {
        router,
        cookie: cookie_pair(&set_cookie.expect("editor cookie")),
        model: Some(MODEL),
    }));

    let manager_storage = admin.storage();
    let editor_storage = editor.storage();
    let project = manager_storage
        .collections()
        .create(NewCollection {
            name: "bridge-guarded".into(),
            ..Default::default()
        })
        .await
        .expect("project");
    let editor_account = editor.directory().me().await.expect("me").account.id;
    admin
        .directory()
        .set_grant(
            project.id.clone(),
            Grantee::Account(editor_account),
            Some(CollectionRole::Editor),
        )
        .await
        .expect("grant editor");

    conformance::restrict_delete_to_managers(&manager_storage, &editor_storage, &project.id).await;
}

#[tokio::test]
async fn comments_and_mentions_over_bridge() {
    use cyberapi_core::access::{CollectionRole, Grantee};
    use cyberapi_store::conformance::{self, CommentActors, CommentScenario};

    let Some(bridge) = fresh_bridge().await else { return };
    let (router, admin_cookie) = signed_in_router(&bridge).await;
    let admin = BridgeStore::new(Arc::new(RouterTransport {
        router: router.clone(),
        cookie: admin_cookie,
        model: Some(MODEL),
    }));

    let accept_as = |name: &str| {
        let router = router.clone();
        let admin = admin.clone();
        let name = name.to_string();
        async move {
            let invited = admin.directory().create_invite(None).await.expect("invite");
            let form = json!({
                "token": invited.token,
                "name": name,
                "displayName": name,
                "password": "member password"
            });
            let (status, set_cookie, body) = send(&router, "POST", "/v1/invite/accept", None, Some(form)).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let store = BridgeStore::new(Arc::new(RouterTransport {
                router,
                cookie: cookie_pair(&set_cookie.expect("cookie")),
                model: Some(MODEL),
            }));
            let account_id = store.directory().me().await.expect("me").account.id;
            (store, account_id)
        }
    };

    let (editor_bridge, editor_id) = accept_as("comment-editor").await;
    let (viewer_bridge, viewer_id) = accept_as("comment-viewer").await;
    let (outsider_bridge, _) = accept_as("comment-outsider").await;

    let manager_storage = admin.storage();
    let editor_storage = editor_bridge.storage();
    let viewer_storage = viewer_bridge.storage();
    let project = manager_storage
        .collections()
        .create(NewCollection {
            name: "bridge-comments".into(),
            ..Default::default()
        })
        .await
        .expect("project");
    admin
        .directory()
        .set_grant(
            project.id.clone(),
            Grantee::Account(editor_id),
            Some(CollectionRole::Editor),
        )
        .await
        .expect("grant editor");
    admin
        .directory()
        .set_grant(
            project.id.clone(),
            Grantee::Account(viewer_id),
            Some(CollectionRole::Viewer),
        )
        .await
        .expect("grant viewer");

    let mgr_comments = admin.comments();
    let edt_comments = editor_bridge.comments();
    let vwr_comments = viewer_bridge.comments();
    let out_comments = outsider_bridge.comments();
    conformance::comments_access(
        CommentActors {
            manager: &manager_storage,
            manager_comments: mgr_comments.as_ref(),
            editor: &editor_storage,
            editor_comments: edt_comments.as_ref(),
            viewer: &viewer_storage,
            viewer_comments: vwr_comments.as_ref(),
            outsider_comments: out_comments.as_ref(),
        },
        CommentScenario {
            collection: &project.id,
            editor_name: "comment-editor",
            viewer_name: "comment-viewer",
            outsider_name: "comment-outsider",
        },
    )
    .await;
}

async fn send_with_meta(
    router: &Router,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    ua: Option<&str>,
    ip: Option<std::net::IpAddr>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, String) {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    if let Some(ua) = ua {
        request = request.header(header::USER_AGENT, ua);
    }
    let mut request = match body {
        Some(body) => request
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string())),
        None => request.body(Body::empty()),
    }
    .expect("a request");
    if let Some(ip) = ip {
        request
            .extensions_mut()
            .insert(axum::extract::ConnectInfo(std::net::SocketAddr::new(ip, 44321)));
    }
    let response = router.clone().oneshot(request).await.expect("an answer");
    let status = response.status();
    let set_cookie = response
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let bytes = response.into_body().collect().await.expect("a body").to_bytes();
    (status, set_cookie, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test]
async fn sessions_capture_metadata_and_revoke_over_bridge() {
    use cyberapi_core::directory::SessionKind;
    use std::net::{IpAddr, Ipv4Addr};

    let Some(bridge) = fresh_bridge().await else { return };
    let router = bridge.router(None);
    let setup_ua = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36";
    let web_ip = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 11));
    let (status, set_cookie, body) = send_with_meta(
        &router,
        "POST",
        "/v1/setup",
        None,
        Some(setup_ua),
        Some(web_ip),
        Some(json!({"token": SETUP_TOKEN, "name": "admin", "password": "long enough"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let web_cookie = cookie_pair(&set_cookie.expect("web cookie"));

    // Sign in with bearer: true (Desktop session) with explicit UA + ConnectInfo IP.
    let desktop_ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 44));
    let (status, _, desktop_body) = send_with_meta(
        &router,
        "POST",
        "/v1/login",
        None,
        Some("CyberAPI/0.10.0 (macos; aarch64)"),
        Some(desktop_ip),
        Some(json!({"name": "admin", "password": "long enough", "bearer": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{desktop_body}");
    let desktop_token = serde_json::from_str::<Value>(&desktop_body).expect("json")["token"]
        .as_str()
        .expect("token")
        .to_string();

    let admin_web = BridgeStore::new(Arc::new(RouterTransport {
        router: router.clone(),
        cookie: web_cookie.clone(),
        model: Some(MODEL),
    }))
    .directory();

    let sessions = admin_web.sessions().await.expect("sessions");
    assert_eq!(sessions.len(), 2);
    let serialized = serde_json::to_string(&sessions).expect("serialize");
    assert!(!serialized.contains("tokenHash") && !serialized.contains(&desktop_token));

    let current = sessions.iter().find(|s| s.current).expect("current web");
    let desktop = sessions.iter().find(|s| !s.current).expect("desktop");
    assert_eq!(current.kind, SessionKind::Web);
    assert_eq!(current.user_agent, setup_ua);
    assert_eq!(current.ip_addr, "198.51.100.11");
    assert_eq!(desktop.kind, SessionKind::Desktop);
    assert_eq!(desktop.user_agent, "CyberAPI/0.10.0 (macos; aarch64)");
    assert_eq!(desktop.ip_addr, "203.0.113.44");

    // Current session cannot be revoked via revoke_session.
    assert_eq!(
        admin_web.revoke_session(current.id.clone()).await,
        Err(StoreError::Refused {
            reason: Refusal::CannotRevokeCurrentSession,
        })
    );

    // Revoking the desktop session immediately rejects its bearer token with 401.
    admin_web
        .revoke_session(desktop.id.clone())
        .await
        .expect("revoke desktop");
    let check_bearer = |token: &str| {
        let router = router.clone();
        let auth = format!("Bearer {token}");
        async move {
            let req = Request::builder()
                .uri("/v1/session")
                .header(header::AUTHORIZATION, auth)
                .body(Body::empty())
                .expect("req");
            router.oneshot(req).await.expect("resp").status()
        }
    };
    assert_eq!(check_bearer(&desktop_token).await, StatusCode::UNAUTHORIZED);
    let (status, ..) = send(&router, "GET", "/v1/session", Some(&web_cookie), None).await;
    assert_eq!(status, StatusCode::OK, "web session remains valid");

    // Issue two more bearer sessions (without ConnectInfo, testing "" fallback) and revoke others.
    let mut extra_tokens = Vec::new();
    for _ in 0..2 {
        let (status, _, body) = send(
            &router,
            "POST",
            "/v1/login",
            None,
            Some(json!({"name": "admin", "password": "long enough", "bearer": true})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        extra_tokens.push(
            serde_json::from_str::<Value>(&body).expect("json")["token"]
                .as_str()
                .expect("token")
                .to_string(),
        );
    }
    assert_eq!(admin_web.revoke_other_sessions().await.expect("revoke others"), 2);
    for token in &extra_tokens {
        assert_eq!(check_bearer(token).await, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(admin_web.sessions().await.expect("only current left").len(), 1);
}

#[tokio::test]
async fn admin_force_sign_out_revokes_account_sessions_and_refuses_non_admin() {
    let Some(bridge) = fresh_bridge().await else { return };
    let (router, admin_cookie) = signed_in_router(&bridge).await;
    let admin = BridgeStore::new(Arc::new(RouterTransport {
        router: router.clone(),
        cookie: admin_cookie,
        model: Some(MODEL),
    }))
    .directory();

    let invited = admin.create_invite(None).await.expect("invite");
    let (status, set_cookie, body) = send_with_meta(
        &router,
        "POST",
        "/v1/invite/accept",
        None,
        Some("Mozilla/5.0 Firefox/133.0"),
        None,
        Some(json!({
            "token": invited.token,
            "name": "erin",
            "displayName": "Erin",
            "password": "erins password"
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let erin_cookie = cookie_pair(&set_cookie.expect("erin cookie"));

    let (status, _, body) = send(
        &router,
        "POST",
        "/v1/login",
        None,
        Some(json!({"name": "erin", "password": "erins password", "bearer": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let erin_bearer = serde_json::from_str::<Value>(&body).expect("json")["token"]
        .as_str()
        .expect("token")
        .to_string();

    let erin_dir = BridgeStore::new(Arc::new(RouterTransport {
        router: router.clone(),
        cookie: erin_cookie.clone(),
        model: Some(MODEL),
    }))
    .directory();
    let admin_id = admin.me().await.expect("admin me").account.id;
    let erin_id = erin_dir.me().await.expect("erin me").account.id;

    // Non-admin cannot force sign out another account.
    assert_eq!(
        erin_dir.revoke_account_sessions(admin_id).await,
        Err(StoreError::Refused {
            reason: Refusal::AdminOnly,
        })
    );

    let accounts = admin.accounts().await.expect("accounts");
    assert_eq!(
        accounts.iter().find(|a| a.id == erin_id).expect("erin").active_sessions,
        2
    );

    assert_eq!(
        admin
            .revoke_account_sessions(erin_id.clone())
            .await
            .expect("force sign out"),
        2
    );
    let accounts = admin.accounts().await.expect("accounts after");
    assert_eq!(
        accounts.iter().find(|a| a.id == erin_id).expect("erin").active_sessions,
        0
    );

    let (status, ..) = send(&router, "GET", "/v1/session", Some(&erin_cookie), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let bearer_req = Request::builder()
        .uri("/v1/session")
        .header(header::AUTHORIZATION, format!("Bearer {erin_bearer}"))
        .body(Body::empty())
        .expect("req");
    let bearer_resp = router.oneshot(bearer_req).await.expect("resp");
    assert_eq!(bearer_resp.status(), StatusCode::UNAUTHORIZED);
}

async fn post_cli_project(
    router: &Router,
    path: &str,
    auth: Option<&str>,
    x_token: Option<&str>,
    cookie: Option<&str>,
    body: Value,
) -> (StatusCode, String) {
    let mut request = Request::builder()
        .method("POST")
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(auth) = auth {
        request = request.header(header::AUTHORIZATION, auth);
    }
    if let Some(x_token) = x_token {
        request = request.header("x-cyberapi-token", x_token);
    }
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    let request = request.body(Body::from(body.to_string())).expect("request");
    let response = router.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let bytes = response.into_body().collect().await.expect("body").to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test]
async fn cli_project_snapshot_enforces_mcp_auth_visibility_disambiguation_and_scrubs_secrets() {
    use cyberapi_core::access::{CollectionRole, Grantee};
    use cyberapi_core::directory::NewMcpToken;
    use cyberapi_core::model::{HttpRequest, ProjectSettings, VariableCategory};
    use cyberapi_core::oauth::{KeptToken, KeptTokens};
    use cyberapi_core::run_plan::{RunPlan, RunPlanStep, StepCondition};
    use cyberapi_core::secrets::SecretValues;
    use cyberapi_store::{NewCollection, NewVariable};
    use cyberapi_store_bridge::{CLI_PROJECT_PATH, CliProjectSnapshot};
    use cyberapi_store_sql::NewAccount;
    use std::collections::BTreeMap;

    let Some(bridge) = fresh_bridge_at(vec![], "/cyberapi".into()).await else {
        return;
    };
    let router = bridge.router(None);
    let store = bridge.store();

    // Setup admin first (before creating accounts) so we can obtain both a web cookie and desktop bearer token.
    let (status, set_cookie, _) = send(
        &router,
        "POST",
        "/cyberapi/v1/setup",
        None,
        Some(json!({"token": SETUP_TOKEN, "name": "admin", "password": "long enough"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let admin_cookie = cookie_pair(&set_cookie.expect("cookie"));
    let (status, _, desktop_body) = send(
        &router,
        "POST",
        "/cyberapi/v1/login",
        None,
        Some(json!({"name": "admin", "password": "long enough", "bearer": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let desktop_bearer = serde_json::from_str::<Value>(&desktop_body).expect("json")["token"]
        .as_str()
        .expect("token")
        .to_string();

    let account = |name: &str| NewAccount {
        name: name.into(),
        display_name: name.into(),
        password_hash: "unused".into(),
        admin: false,
    };
    let ann = store.create_account(account("ann")).await.expect("ann");
    let bob = store.create_account(account("bob")).await.expect("bob");
    let carol = store.create_account(account("carol")).await.expect("carol");

    let ann_store = store.scoped(ann.clone());
    let orders_one = ann_store
        .collections()
        .create(NewCollection {
            name: "Orders".into(),
            description: "Primary orders".into(),
            ..Default::default()
        })
        .await
        .expect("orders 1");
    let orders_two = ann_store
        .collections()
        .create(NewCollection {
            name: "orders".into(),
            description: "Duplicate name".into(),
            ..Default::default()
        })
        .await
        .expect("orders 2");

    let login_api = ann_store
        .tree()
        .create_api(orders_one.id.clone(), None, "login".into())
        .await
        .expect("api")
        .item;
    ann_store
        .tree()
        .save_request(
            orders_one.id.clone(),
            login_api.id.clone(),
            HttpRequest {
                method: HttpMethod::Post,
                uri: "{{HOST}}/login".into(),
                ..Default::default()
            },
        )
        .await
        .expect("save req");

    let host_var = ann_store
        .variables()
        .create(NewVariable {
            collection: orders_one.id.clone(),
            category: VariableCategory::Environment,
            name: "HOST".into(),
            value: "https://orders.example".into(),
            enabled: true,
            environment: None,
        })
        .await
        .expect("host var");
    let secret_var = ann_store
        .variables()
        .create(NewVariable {
            collection: orders_one.id.clone(),
            category: VariableCategory::Environment,
            name: "API_SECRET".into(),
            value: "should-be-scrubbed".into(),
            enabled: true,
            environment: None,
        })
        .await
        .expect("secret var");

    let plan = RunPlan {
        id: "01JBRIDGEPLAN0000000000001".into(),
        name: "Smoke Flow".into(),
        delay_ms: 50,
        retries: 1,
        bail: true,
        steps: vec![RunPlanStep {
            id: "step-1".into(),
            api: login_api.id.clone(),
            enabled: true,
            condition: StepCondition::PreviousPassed,
        }],
        ..Default::default()
    };
    ann_store
        .tree()
        .set_project_settings(
            orders_one.id.clone(),
            ProjectSettings {
                secret_variables: vec![secret_var.id.clone()],
                run_plans: vec![plan.clone()],
                ..Default::default()
            },
        )
        .await
        .expect("settings");

    // Store personal secret & OAuth token in Ann's PrefStore; snapshot must never expose them.
    ann_store
        .prefs()
        .set_secret_values(
            orders_one.id.clone(),
            SecretValues(BTreeMap::from([(secret_var.id.clone(), "ann-personal-secret".into())])),
        )
        .await
        .expect("set secret");
    ann_store
        .prefs()
        .set_oauth_tokens(KeptTokens(BTreeMap::from([(
            "auth-key".into(),
            KeptToken {
                access_token: "ann-oauth-access".into(),
                ..Default::default()
            },
        )])))
        .await
        .expect("set oauth");

    // Grant Bob Viewer access ONLY on `orders_one`.
    store
        .set_grant(
            &orders_one.id,
            &Grantee::Account(bob.clone()),
            Some(CollectionRole::Viewer),
        )
        .await
        .expect("grant bob");

    let issue = |who, name: &str| {
        let dir = store.directory(who);
        let input = NewMcpToken {
            name: name.into(),
            can_send: false,
            can_write: false,
            days: None,
        };
        async move { dir.issue_mcp_token(input).await.expect("mcp token") }
    };
    let ann_tok = issue(ann.clone(), "ann-ci").await;
    let bob_tok = issue(bob.clone(), "bob-ci").await;
    let carol_tok = issue(carol.clone(), "carol-ci").await;

    let path = format!("/cyberapi{CLI_PROJECT_PATH}");
    let body = json!({ "project": orders_one.id.as_str() });

    // Outside base path -> 404.
    assert_eq!(
        post_cli_project(
            &router,
            CLI_PROJECT_PATH,
            Some(&format!("Bearer {}", ann_tok.secret)),
            None,
            None,
            body.clone()
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );

    // Unauthenticated, session cookie, desktop bearer token, query ?token=, non-cat_ X-CyberAPI-Token -> 401.
    for (auth, x_tok, cookie, q) in [
        (None, None, None, ""),
        (None, None, Some(admin_cookie.as_str()), ""),
        (Some(format!("Bearer {desktop_bearer}")), None, None, ""),
        (None, None, None, &format!("?token={}", ann_tok.secret)),
        (None, Some(desktop_bearer.as_str()), None, ""),
    ] {
        let target_path = if q.is_empty() {
            path.clone()
        } else {
            format!("{path}{q}")
        };
        let (st, _) = post_cli_project(&router, &target_path, auth.as_deref(), x_tok, cookie, body.clone()).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED, "must reject non-MCP header auth");
    }

    // Bob (Viewer on orders_one only) succeeds via Authorization: Bearer cat_... AND case-insensitive name.
    let (st, snap_json) = post_cli_project(
        &router,
        &path,
        Some(&format!("Bearer {}", bob_tok.secret)),
        None,
        None,
        json!({ "project": "ORDERS" }),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{snap_json}");
    assert!(!snap_json.contains("ann-personal-secret"));
    assert!(!snap_json.contains("ann-oauth-access"));
    assert!(!snap_json.contains("should-be-scrubbed"));
    let snap: CliProjectSnapshot = serde_json::from_str(&snap_json).expect("parse snapshot");
    assert_eq!(snap.collection.id, orders_one.id);
    assert_eq!(snap.config.settings.run_plans, vec![plan]);
    let snap_host = snap
        .config
        .variables
        .iter()
        .find(|v| v.id == host_var.id)
        .expect("host var");
    assert_eq!(snap_host.value, "https://orders.example");
    let snap_secret = snap
        .config
        .variables
        .iter()
        .find(|v| v.id == secret_var.id)
        .expect("secret var");
    assert_eq!(snap_secret.value, "");

    // Bob also succeeds via X-CyberAPI-Token: cat_...
    let (st, _) = post_cli_project(
        &router,
        &path,
        None,
        Some(&bob_tok.secret),
        None,
        json!({ "project": orders_one.id.as_str() }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Carol (no access) gets 404.
    let (st, _) = post_cli_project(
        &router,
        &path,
        Some(&format!("Bearer {}", carol_tok.secret)),
        None,
        None,
        json!({ "project": orders_one.id.as_str() }),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Ann sees both "Orders" and "orders" -> 400 disambiguation listing both "<id> (<name>)".
    let (st, err_body) = post_cli_project(
        &router,
        &path,
        Some(&format!("Bearer {}", ann_tok.secret)),
        None,
        None,
        json!({ "project": "orders" }),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{err_body}");
    assert!(
        err_body.contains(&format!("{} (Orders)", orders_one.id))
            && err_body.contains(&format!("{} (orders)", orders_two.id)),
        "{err_body}"
    );

    // Ann can disambiguate by exact CollectionId.
    let (st, exact_body) = post_cli_project(
        &router,
        &path,
        Some(&format!("Bearer {}", ann_tok.secret)),
        None,
        None,
        json!({ "project": orders_two.id.as_str() }),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{exact_body}");
    let exact: CliProjectSnapshot = serde_json::from_str(&exact_body).expect("exact");
    assert_eq!(exact.collection.id, orders_two.id);

    // Blank project -> 400; missing project -> 404.
    assert_eq!(
        post_cli_project(
            &router,
            &path,
            Some(&format!("Bearer {}", ann_tok.secret)),
            None,
            None,
            json!({ "project": "   " }),
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        post_cli_project(
            &router,
            &path,
            Some(&format!("Bearer {}", ann_tok.secret)),
            None,
            None,
            json!({ "project": "missing-project" }),
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );

    // Rate limit enforcement via shared `mcp_calls` limiter (Carol made 1 call above, so 119 more succeed).
    for _ in 0..119 {
        let (st, _) = post_cli_project(
            &router,
            &path,
            Some(&format!("Bearer {}", carol_tok.secret)),
            None,
            None,
            json!({ "project": "missing" }),
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);
    }
    let (st, _) = post_cli_project(
        &router,
        &path,
        Some(&format!("Bearer {}", carol_tok.secret)),
        None,
        None,
        json!({ "project": "missing" }),
    )
    .await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);

    // Revoking MCP token immediately rejects with 401.
    store
        .directory(ann)
        .revoke_mcp_token(ann_tok.token.id)
        .await
        .expect("revoke");
    let (st, _) = post_cli_project(
        &router,
        &path,
        Some(&format!("Bearer {}", ann_tok.secret)),
        None,
        None,
        json!({ "project": orders_one.id.as_str() }),
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn change_reviews_enforce_roles_merge_versions_secrets_and_deny_mcp_tokens() {
    use cyberapi_core::access::{CollectionRole, Grantee};
    use cyberapi_core::directory::NewMcpToken;
    use cyberapi_core::local_only::LocalItems;
    use cyberapi_core::model::{HttpMethod, HttpRequest, ProjectSettings, VariableCategory};
    use cyberapi_core::reviews::{NewChangeReview, ReviewStatus};
    use cyberapi_store::conformance::{self, ReviewActors};
    use cyberapi_store::{NewCollection, NewVariable, Refusal, StoreError};

    let Some(bridge) = fresh_bridge().await else { return };
    let (router, admin_cookie) = signed_in_router(&bridge).await;
    let admin = BridgeStore::new(Arc::new(RouterTransport {
        router: router.clone(),
        cookie: admin_cookie,
        model: Some(MODEL),
    }));

    let accept_as = |name: &str| {
        let router = router.clone();
        let admin = admin.clone();
        let name = name.to_string();
        async move {
            let invited = admin.directory().create_invite(None).await.expect("invite");
            let form = json!({
                "token": invited.token,
                "name": name,
                "displayName": name,
                "password": "member password"
            });
            let (status, set_cookie, body) = send(&router, "POST", "/v1/invite/accept", None, Some(form)).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let store = BridgeStore::new(Arc::new(RouterTransport {
                router,
                cookie: cookie_pair(&set_cookie.expect("cookie")),
                model: Some(MODEL),
            }));
            let account_id = store.directory().me().await.expect("me").account.id;
            (store, account_id)
        }
    };

    let (editor1, editor1_id) = accept_as("rev-editor1").await;
    let (editor2, editor2_id) = accept_as("rev-editor2").await;
    let (viewer, viewer_id) = accept_as("rev-viewer").await;
    let (outsider, _) = accept_as("rev-outsider").await;

    let manager_storage = admin.storage();
    let project = manager_storage
        .collections()
        .create(NewCollection {
            name: "bridge-reviews".into(),
            ..Default::default()
        })
        .await
        .expect("project");

    for (uid, role) in [
        (editor1_id, CollectionRole::Editor),
        (editor2_id, CollectionRole::Editor),
        (viewer_id, CollectionRole::Viewer),
    ] {
        admin
            .directory()
            .set_grant(project.id.clone(), Grantee::Account(uid), Some(role))
            .await
            .expect("grant");
    }

    let editor1_storage = editor1.storage();
    let editor2_storage = editor2.storage();
    conformance::reviews_access_and_workflow(ReviewActors {
        manager_storage: &manager_storage,
        manager_reviews: admin.reviews().as_ref(),
        editor_storage: &editor1_storage,
        editor_reviews: editor1.reviews().as_ref(),
        second_editor_storage: &editor2_storage,
        second_editor_reviews: editor2.reviews().as_ref(),
        viewer_reviews: viewer.reviews().as_ref(),
        outsider_reviews: outsider.reviews().as_ref(),
        collection: project.id.clone(),
    })
    .await;

    // `cat_` MCP token must be rejected from `/v1/store` (reviews included).
    let mcp = admin
        .directory()
        .issue_mcp_token(NewMcpToken {
            name: "cli-review-deny".into(),
            can_send: false,
            can_write: false,
            days: None,
        })
        .await
        .expect("mcp token");
    let call_bytes = serde_json::to_vec(&cyberapi_store_bridge::Call::ReviewsList {
        collection: project.id.clone(),
    })
    .expect("serialize call");
    let mcp_req = Request::builder()
        .method("POST")
        .uri("/v1/store")
        .header(header::AUTHORIZATION, format!("Bearer {}", mcp.secret))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(call_bytes))
        .expect("req");
    let mcp_resp = router.clone().oneshot(mcp_req).await.expect("mcp resp");
    assert_eq!(mcp_resp.status(), StatusCode::UNAUTHORIZED);

    // Verify secret scrubbing, local-only exclusion, concurrent auto-merge, conflict, reject, and version snapshot.
    let api_b = manager_storage
        .tree()
        .create_api(project.id.clone(), None, "Orders".into())
        .await
        .expect("api_b")
        .item;
    let secret = manager_storage
        .variables()
        .create(NewVariable {
            collection: project.id.clone(),
            category: VariableCategory::Environment,
            name: "API_SECRET".into(),
            value: "never-leak".into(),
            enabled: true,
            environment: None,
        })
        .await
        .expect("secret");
    manager_storage
        .tree()
        .set_project_settings(
            project.id.clone(),
            ProjectSettings {
                secret_variables: vec![secret.id.clone()],
                require_review_for_editors: true,
                ..Default::default()
            },
        )
        .await
        .expect("settings");

    let base_at = editor1_storage.tree().config(project.id.clone()).await.expect("base");
    let mut local_cfg = base_at.config.clone();
    let local_only_folder_id = cyberapi_core::ItemId::new("01LOCALONLYFOLDER00000001");
    local_cfg.folders.push(cyberapi_core::model::Folder {
        id: local_only_folder_id.clone(),
        collection: project.id.clone(),
        name: "ScratchFolder".into(),
        children: vec![],
        settings: Default::default(),
        created_at: cyberapi_core::Timestamp::from_unix(10),
        updated_at: cyberapi_core::Timestamp::from_unix(10),
    });
    local_cfg.top_order.push(local_only_folder_id.clone());
    if let Some(a) = local_cfg.apis.iter_mut().find(|a| a.id == api_b.id) {
        a.request.method = HttpMethod::Patch;
    }
    if let Some(v) = local_cfg.variables.iter_mut().find(|v| v.id == secret.id) {
        v.value = "editor-plaintext-secret".into();
    }
    let local_items = LocalItems {
        roots: vec![local_only_folder_id.clone()],
        ..Default::default()
    };
    let proposed_syncable = local_items.syncable(&local_cfg);
    assert!(
        proposed_syncable.folders.iter().all(|f| f.id != local_only_folder_id),
        "local-only folder must be stripped before submit"
    );

    let rev_submit = editor1
        .reviews()
        .submit_review(NewChangeReview {
            collection: project.id.clone(),
            title: "Orders PATCH".into(),
            description: "Switch Orders to PATCH".into(),
            base_revision: base_at.revision,
            proposed: proposed_syncable,
            base_config: None,
        })
        .await
        .expect("submit");
    let loaded_rev = editor1
        .reviews()
        .get_review(project.id.clone(), rev_submit.id.clone())
        .await
        .expect("get");
    assert_eq!(
        loaded_rev
            .proposed
            .variables
            .iter()
            .find(|v| v.id == secret.id)
            .expect("secret")
            .value,
        ""
    );

    // Concurrent conflicting change targeting api_b directly by Manager.
    let api_first = base_at.config.apis[0].id.clone();
    let rev_reject = editor1
        .reviews()
        .submit_review(NewChangeReview {
            collection: project.id.clone(),
            title: "Conflicting api_b URI".into(),
            description: String::new(),
            base_revision: base_at.revision,
            proposed: {
                let mut cfg = base_at.config.clone();
                if let Some(a) = cfg.apis.iter_mut().find(|a| a.id == api_b.id) {
                    a.request.uri = "/conflict-editor".into();
                }
                cfg
            },
            base_config: None,
        })
        .await
        .expect("submit conflict review");

    // Manager modifies `api_first` (non-conflicting with `rev_submit`) and `api_b.uri` (conflicting with `rev_reject`).
    manager_storage
        .tree()
        .save_request(
            project.id.clone(),
            api_first.clone(),
            HttpRequest {
                uri: "/manager-first".into(),
                ..Default::default()
            },
        )
        .await
        .expect("concurrent api_first");
    manager_storage
        .tree()
        .save_request(
            project.id.clone(),
            api_b.id.clone(),
            HttpRequest {
                uri: "/manager-orders".into(),
                ..Default::default()
            },
        )
        .await
        .expect("concurrent api_b uri");

    // Note: `rev_submit` touched `api_b.method` while Manager touched `api_b.uri` -> fields on same API conflict unless disjoint APIs.
    // Verify conflict detection on concurrent change to the same item (`rev_reject`), and submit a disjoint API change to verify clean 3-way merge.
    assert_eq!(
        admin
            .reviews()
            .approve_review(project.id.clone(), rev_reject.id.clone(), "try".into())
            .await
            .expect_err("expected conflict"),
        StoreError::Refused {
            reason: Refusal::ReviewConflict
        }
    );
    let rejected = admin
        .reviews()
        .reject_review(
            project.id.clone(),
            rev_reject.id.clone(),
            "Resolve conflict first".into(),
        )
        .await
        .expect("reject");
    assert_eq!(rejected.status, ReviewStatus::Rejected);

    // Submit against base_at (before manager's concurrent edit) updating ONLY `api_b` while Manager concurrently adds a folder -> disjoint auto-merge!
    let base_before_folder = manager_storage.tree().config(project.id.clone()).await.expect("cfg");
    let mut cfg_edit_b = base_before_folder.config.clone();
    if let Some(a) = cfg_edit_b.apis.iter_mut().find(|a| a.id == api_b.id) {
        a.request.uri = "/orders/v2".into();
    }
    let clean_review = editor1
        .reviews()
        .submit_review(NewChangeReview {
            collection: project.id.clone(),
            title: "Orders v2".into(),
            description: String::new(),
            base_revision: base_before_folder.revision,
            proposed: cfg_edit_b,
            base_config: None,
        })
        .await
        .expect("submit clean");
    let created_folder = manager_storage
        .tree()
        .create_folder(project.id.clone(), None, "ConcurrentFolder".into())
        .await
        .expect("concurrent folder")
        .item;

    let versions_before = admin
        .versions()
        .versions(project.id.clone())
        .await
        .expect("versions before")
        .len();
    let approved_rev = admin
        .reviews()
        .approve_review(project.id.clone(), clean_review.id.clone(), "Merged!".into())
        .await
        .expect("approve clean merge");
    let versions_after = admin
        .versions()
        .versions(project.id.clone())
        .await
        .expect("versions after");
    assert!(
        versions_after.len() > versions_before,
        "expected project_versions snapshot"
    );

    let live = manager_storage.tree().config(project.id.clone()).await.expect("live");
    assert_eq!(live.revision, approved_rev);
    assert!(live.config.folders.iter().any(|f| f.id == created_folder.id));
    assert_eq!(
        live.config
            .apis
            .iter()
            .find(|a| a.id == api_b.id)
            .expect("api_b")
            .request
            .uri,
        "/orders/v2"
    );
}
