//! The server of CyberAPI's browser build (`docs/architecture.md` §2.1, §9.5):
//! it signs accounts in, answers the page's store calls on the account's
//! scoped store, and serves the page itself — one origin for all three, so
//! the login cookie can stay `SameSite=Strict`.
//!
//! | Route | |
//! |---|---|
//! | `GET /v1/setup` | whether the first administrator is still to be made |
//! | `POST /v1/setup` | makes it, with the setup token, and signs it in |
//! | `POST /v1/login`, `POST /v1/logout` | the session cookie — or, for a client of its own (the desktop), the session's token, sent back as a bearer token |
//! | `POST /v1/invite` | what an invitation's token opens, while it can be used |
//! | `POST /v1/invite/accept` | makes the account it invites, and signs it in |
//! | `GET /v1/session` | who is signed in, or 401 |
//! | `GET /v1/oidc` | whether single sign-on is on (`{"enabled": bool}`) |
//! | `POST /v1/oidc/start` | begins an OpenID Connect sign-in (`G5`) |
//! | `GET /v1/oidc/callback` | the provider's return: a session cookie, or a page the desktop closes |
//! | `GET /v1/oidc/poll` | the desktop's one read of the session token |
//! | `POST /v1/store` | one store call (`cyberapi_store_bridge::Call`) |
//! | `POST /v1/send` | sends a prepared request (`docs/architecture.md` §5), a few of an account's at a time ([`in_flight`]) |
//! | `POST /v1/send/stream` | the same, an event stream's answer told as it comes (NDJSON of `StreamReply`); the page leaving stops it |
//! | `POST /v1/mcp` | an AI assistant's tools, signed in with an account's MCP token ([`mcp`]) |
//! | `ANY /v1/mock/{project}`, `ANY /v1/mock/{project}/{*rest}` | a project's mock responses (`G2b`, [`mock`]), signed in by session or MCP token |
//! | `GET /v1/docs/{project}` | a project's read-only HTML documentation (`G3`, [`docs`]); public when the project says so, otherwise a session or MCP token, and a signed-out browser is sent to the sign-in page |
//! | `POST /v1/ai`, `POST /v1/ai/stream` | AI endpoint status and SSE streaming forwarding proxy (`H3`, [`ai`]) |
//! | `POST /v1/self-check` | ephemeral post-deployment self-check diagnostics (`G10`, [`self_check`], system admin only) |
//! | `POST /v1/git-mirror`, `POST /v1/git-mirror/import` | Git mirror status and subdirectory YAML import snapshot (`G9b`, [`git_mirror`]) |
//! | `POST /v1/presence` | ephemeral active-API teammate presence heartbeat ([`presence`]) |
//! | `POST /v1/cli/project` | read-only CLI project snapshot ([`cli_project`]), signed in by MCP token (`cat_…`) |
//! | anything else | the page's files ([`static_files`]) |
//!
//! Under `--base-path /prefix` all of it is below the prefix — `/prefix/`,
//! `/prefix/v1/login` — for a reverse proxy that keeps the prefix, and the
//! login cookie's path is the prefix's, so applications sharing the host
//! name do not get it. The routes are registered at their full paths:
//! axum's `nest` gives the inner router `/prefix` but not `/prefix/`, the
//! one address the page lives at.
//!
//! Failed sign-ins, setup tries and invitations that open nothing are counted ([`throttle`]) and turned
//! away with 429 once there are too many; serve the router with
//! `into_make_service_with_connect_info::<SocketAddr>` so they are counted
//! by address too.

mod ai;
mod auth;
mod cli_project;
mod docs;
mod git_mirror;
mod git_repo;
mod in_flight;
mod mcp;
mod mock;
mod monitor;
mod notify;
mod oidc;
mod presence;
pub mod script_worker;
mod self_check;
mod source_sync;
pub mod static_files;
mod throttle;

pub use ai::{AiOptions, DEFAULT_AI_RATE_LIMIT};
pub use git_mirror::GitMirrorOptions;
pub use monitor::MonitorOptions;

use auth::{hash_password, hash_token, new_token, session_cookie, signed_in, verify_password};
use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Json, Request, State};
use axum::http::{Extensions, HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{any, get, post};
use cyberapi_core::directory::{SessionKind, valid_account_name, valid_password};
use cyberapi_core::version::MODEL;
use cyberapi_http::{HttpEngine, PreparedRequest, Watch, stop_signal};
use cyberapi_service::ScriptEngine;
use cyberapi_store::{Refusal, StoreError};
use cyberapi_store_bridge::{
    AI_STATUS_PATH, AI_STREAM_PATH, BearerSession, CLI_PROJECT_PATH, Call, GIT_MIRROR_IMPORT_PATH,
    GIT_MIRROR_STATUS_PATH, LoginForm, MODEL_HEADER, PRESENCE_PATH, Reply, SELF_CHECK_PATH, SEND_PATH,
    SEND_STREAM_PATH, SOURCE_SYNC_STATUS_PATH, STORE_PATH, SendReply, StreamReply, dispatch, refused_as_too_old,
};
use cyberapi_store_sql::{Acceptance, Account, NewAccount, NewSession, SqlStore};
use futures::StreamExt as _;
use in_flight::InFlight;
pub use in_flight::MAX_SENDS;
use serde::{Deserialize, Serialize};
use static_files::Mounted;
pub use static_files::normalize_base_path;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use throttle::{Key, Throttle};
use tower_http::compression::CompressionLayer;
use tower_http::compression::predicate::{DefaultPredicate, NotForContentType, Predicate as _};
use tower_http::services::ServeDir;

/// How long a kept login lasts, in seconds: the page's "keep me signed in",
/// on by default, and every bearer session — a client keeps its token.
pub const KEPT_SESSION: i64 = 30 * 24 * 60 * 60;
/// A login not kept: its cookie ends with the browser, and the bridge lets
/// it go within the working day even while the browser stays open.
pub const UNKEPT_SESSION: i64 = 12 * 60 * 60;
/// A request body or a kept response, base64 in JSON.
const MAX_BODY_BYTES: usize = 64 * 1024 * 1024;
/// How often the logins that ran out are forgotten.
const HOUSEKEEPING: Duration = Duration::from_secs(60 * 60);
/// How often expired in-memory presence entries are pruned.
const PRESENCE_PRUNE: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct Bridge {
    inner: Arc<Inner>,
}

struct Inner {
    store: SqlStore,
    /// Sends for every account: a `NativeEngine` that only reaches the
    /// addresses its `TargetPolicy` allows.
    engine: Arc<dyn HttpEngine>,
    /// What `POST /v1/setup` must be shown, while no account exists.
    setup_token: String,
    /// Mark the cookie `Secure`: on, unless the bridge is reached over plain
    /// HTTP (development).
    secure_cookie: bool,
    /// Where it is mounted, as [`normalize_base_path`] leaves it: empty for
    /// the root, else `/prefix`.
    base_path: String,
    throttle: Throttle,
    /// The requests on their way through `/v1/send`, each account's and
    /// all of them.
    in_flight: Arc<InFlight>,
    /// Each account's MCP calls in the last minute.
    mcp_calls: mcp::Limiter,
    /// Cached mock route tables keyed by `(CollectionId, revision)` (PERF-1).
    mock_routes: mock::RouteCache,
    /// Rendered online documentation for one revision of a project (PERF-6).
    docs_html: Arc<docs::HtmlCache>,
    /// OpenID Connect, when the process was given an issuer and a client.
    oidc: Option<oidc::Service>,
    /// G9: one-way server project git mirror worker state, when configured.
    git_mirror: Option<(git_mirror::GitMirrorService, Arc<tokio::sync::Notify>)>,
    /// G7: external base URL for deep links in monitor / project-change notifications.
    public_url: Option<String>,
    /// G7: scheduled monitor runner & scheduler service.
    monitors: monitor::MonitorService,
    /// Server-side scheduled OpenAPI / import source auto-sync worker.
    source_sync: source_sync::SourceSyncService,
    /// A5b: isolated subprocess script sandbox (`--script-worker`).
    scripts: ScriptEngine,
    /// H3: server-side OpenAI-compatible AI forwarding proxy, when configured.
    ai: Option<ai::AiService>,
    /// G10: configured `--allow-target` CIDR ranges reported in deployment self-check.
    allow_targets: Vec<String>,
    /// Ephemeral active-API teammate presence table for this bridge process.
    presence: Arc<presence::PresenceRegistry>,
}

pub(crate) struct SessionOrigin {
    pub(crate) kind: SessionKind,
    pub(crate) user_agent: String,
    pub(crate) ip_addr: String,
}

impl SessionOrigin {
    pub(crate) fn from_request(kind: SessionKind, headers: &HeaderMap, extensions: &Extensions) -> Self {
        Self {
            kind,
            user_agent: user_agent(headers),
            ip_addr: client_ip(extensions),
        }
    }
}

pub(crate) fn client_ip(extensions: &Extensions) -> String {
    extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(from)| from.ip().to_string())
        .unwrap_or_default()
}

pub(crate) fn user_agent(headers: &HeaderMap) -> String {
    headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .map(|ua| ua.trim().chars().take(200).collect())
        .unwrap_or_default()
}

impl Bridge {
    /// The store's directory sets and checks passwords as sign-in does.
    /// `base_path` as [`normalize_base_path`] leaves it. At most
    /// `max_sends` requests of all accounts on their way at once
    /// ([`MAX_SENDS`] unless the administrator says otherwise).
    pub fn new(
        store: SqlStore,
        engine: Arc<dyn HttpEngine>,
        setup_token: String,
        secure_cookie: bool,
        base_path: String,
        max_sends: usize,
    ) -> Self {
        let store = store.with_passwords(Arc::new(auth::Argon2Passwords));
        let in_flight = Arc::new(InFlight::new(max_sends));
        let scripts = ScriptEngine::new(Arc::new(script_worker::SubprocessScriptRunner::new(max_sends)));
        let monitors =
            monitor::MonitorService::new(store.clone(), engine.clone(), in_flight.clone(), scripts.clone(), None);
        let source_sync = source_sync::SourceSyncService::new(store.clone(), engine.clone(), in_flight.clone());
        store.set_monitor_runner(Arc::new(monitors.clone()));
        Self {
            inner: Arc::new(Inner {
                store,
                engine,
                setup_token,
                secure_cookie,
                base_path,
                throttle: Throttle::default(),
                in_flight,
                mcp_calls: mcp::Limiter::default(),
                mock_routes: mock::RouteCache::default(),
                docs_html: Arc::new(docs::HtmlCache::default()),
                oidc: None,
                git_mirror: None,
                public_url: None,
                monitors,
                source_sync,
                scripts,
                ai: None,
                allow_targets: Vec::new(),
                presence: Arc::new(presence::PresenceRegistry::default()),
            }),
        }
    }

    /// G10: records configured `--allow-target` CIDR strings so deployment self-check
    /// can inform administrators whether private/intranet ranges are allowed.
    pub fn with_allow_targets(mut self, targets: Vec<String>) -> Result<Self, String> {
        let inner = Arc::get_mut(&mut self.inner).ok_or_else(|| "the bridge is already shared".to_string())?;
        inner.allow_targets = targets;
        Ok(self)
    }

    /// A5b: overrides the worker executable path used by tests.
    #[doc(hidden)]
    pub fn with_script_worker_exe(mut self, exe: PathBuf, max_sends: usize) -> Result<Self, String> {
        let inner = Arc::get_mut(&mut self.inner).ok_or_else(|| "the bridge is already shared".to_string())?;
        let scripts = ScriptEngine::new(Arc::new(script_worker::SubprocessScriptRunner::with_worker_exe(
            exe, max_sends,
        )));
        let service = monitor::MonitorService::new(
            inner.store.clone(),
            inner.engine.clone(),
            inner.in_flight.clone(),
            scripts.clone(),
            inner.public_url.clone(),
        );
        inner.store.set_monitor_runner(Arc::new(service.clone()));
        inner.monitors = service;
        inner.scripts = scripts;
        Ok(self)
    }

    /// G9: turns on one-way git mirroring of server projects onto a remote
    /// repository. Call this before the bridge is shared.
    pub fn with_git_mirror(mut self, options: GitMirrorOptions) -> Result<Self, String> {
        let Some(service) = git_mirror::GitMirrorService::configure(options)? else {
            return Ok(self);
        };
        tracing::info!(
            url = service.url(),
            branch = service.branch(),
            "one-way git mirror is on"
        );
        let inner = Arc::get_mut(&mut self.inner).ok_or_else(|| "the bridge is already shared".to_string())?;
        let notify = inner.store.enable_git_mirror(service.allow().to_vec());
        inner.git_mirror = Some((service, notify));
        Ok(self)
    }

    /// G9: pushes one pending batch directly (used by tests to verify
    /// deterministic catch-up and failure handling).
    #[doc(hidden)]
    pub async fn flush_git_mirror(&self) -> Result<bool, String> {
        let Some((service, _)) = &self.inner.git_mirror else {
            return Ok(false);
        };
        git_mirror::process_once(&self.inner.store, service.repo()).await
    }

    /// G7: configures monitor credential key, minimum interval, run retention,
    /// and public deep-link URL. Call this before the bridge is shared.
    pub fn with_monitors(mut self, options: MonitorOptions) -> Result<Self, String> {
        let public_override = options.public_url.clone();
        let (key, min_interval_secs, keep_runs) = monitor::configure(options)?;
        let has_key = key.is_some();
        let inner = Arc::get_mut(&mut self.inner).ok_or_else(|| "the bridge is already shared".to_string())?;
        let public_url = notify::public_base_url(public_override.as_deref(), None, &inner.base_path)
            .or_else(|| inner.public_url.clone());
        let store = inner
            .store
            .clone()
            .with_monitor_settings(key, min_interval_secs, keep_runs);
        let service = monitor::MonitorService::new(
            store.clone(),
            inner.engine.clone(),
            inner.in_flight.clone(),
            inner.scripts.clone(),
            public_url.clone(),
        );
        let source_sync =
            source_sync::SourceSyncService::new(store.clone(), inner.engine.clone(), inner.in_flight.clone());
        store.set_monitor_runner(Arc::new(service.clone()));
        inner.store = store;
        inner.public_url = public_url;
        inner.monitors = service;
        inner.source_sync = source_sync;
        tracing::info!(
            credentials = has_key,
            min_interval_secs,
            keep_runs,
            "scheduled monitors configured"
        );
        Ok(self)
    }

    /// G7: runs any scheduled monitors due at or before `at` (used by tests for
    /// deterministic cron execution).
    #[doc(hidden)]
    pub async fn tick_monitors(&self, at: cyberapi_core::Timestamp) -> Result<usize, String> {
        monitor::tick_due(&self.inner.monitors, at)
            .await
            .map_err(|err| err.to_string())
    }

    /// R16a: awaits all spawned project-sync webhook notifications (for tests).
    #[doc(hidden)]
    pub async fn flush_notifications(&self) {
        self.inner.monitors.flush_notifications().await;
    }

    /// Runs any server-side scheduled source syncs due at or before `at` (for tests).
    #[doc(hidden)]
    pub async fn tick_source_sync(&self, at: cyberapi_core::Timestamp) -> Result<usize, String> {
        source_sync::tick_due(&self.inner.source_sync, at)
            .await
            .map_err(|err| err.to_string())
    }

    /// H3: configures server-side OpenAI-compatible AI forwarding using `ai_engine`
    /// (which allows intranet/loopback endpoints even when user sends stay PublicOnly).
    pub fn with_ai(mut self, options: AiOptions, ai_engine: Arc<dyn HttpEngine>) -> Result<Self, String> {
        let Some(service) = ai::AiService::configure(options, ai_engine)? else {
            return Ok(self);
        };
        tracing::info!(model = %service.status().model.as_deref().unwrap_or_default(), "server AI proxy is on");
        let inner = Arc::get_mut(&mut self.inner).ok_or_else(|| "the bridge is already shared".to_string())?;
        inner.ai = Some(service);
        Ok(self)
    }

    /// Turns single sign-on on. The three of issuer, client id and client
    /// secret come together; a blank one counts as unset. Call this before
    /// the bridge is shared.
    pub fn with_single_sign_on(
        self,
        issuer: Option<String>,
        client_id: Option<String>,
        client_secret: Option<String>,
        redirect: Option<String>,
    ) -> Result<Self, String> {
        let redirect_copy = redirect.clone();
        let Some(settings) = oidc::configure(issuer, client_id, client_secret, redirect)? else {
            return Ok(self);
        };
        tracing::info!(issuer = settings.issuer(), "single sign-on is on");
        let mut bridge = self;
        let inner = Arc::get_mut(&mut bridge.inner).ok_or_else(|| "the bridge is already shared".to_string())?;
        inner.oidc = Some(oidc::Service::new(settings));
        if inner.public_url.is_none() {
            inner.public_url = notify::public_base_url(None, redirect_copy.as_deref(), &inner.base_path);
            let service = monitor::MonitorService::new(
                inner.store.clone(),
                inner.engine.clone(),
                inner.in_flight.clone(),
                inner.scripts.clone(),
                inner.public_url.clone(),
            );
            inner.store.set_monitor_runner(Arc::new(service.clone()));
            inner.monitors = service;
        }
        Ok(bridge)
    }

    /// Forgets the logins that ran out, now and every hour after, for as
    /// long as the runtime runs, and runs the G9 git mirror and G7 monitor
    /// scheduler workers.
    pub fn spawn_housekeeping(&self) -> tokio::task::JoinHandle<()> {
        if let Some((service, notify)) = &self.inner.git_mirror {
            let store = self.inner.store.clone();
            let service = service.clone();
            let notify = notify.clone();
            tokio::spawn(async move {
                git_mirror::run_worker(store, service, notify).await;
            });
        }
        {
            let service = self.inner.monitors.clone();
            let wakeup = self.inner.store.monitor_wakeup();
            tokio::spawn(async move {
                monitor::run_worker(service, wakeup).await;
            });
        }
        {
            let service = self.inner.source_sync.clone();
            let wakeup = self.inner.store.source_sync_wakeup();
            tokio::spawn(async move {
                source_sync::run_worker(service, wakeup).await;
            });
        }
        let bridge = self.clone();
        tokio::spawn(async move {
            let mut prune_every = tokio::time::interval(PRESENCE_PRUNE);
            let mut last_cleanup = Instant::now();
            loop {
                prune_every.tick().await;
                let stale_presence = bridge.inner.presence.prune();
                if stale_presence > 0 {
                    tracing::debug!(stale_presence, "pruned expired presence entries");
                }
                if last_cleanup.elapsed() < HOUSEKEEPING {
                    continue;
                }
                last_cleanup = Instant::now();
                match bridge.inner.store.delete_expired_sessions(auth::unix_now()).await {
                    Ok(0) => {}
                    Ok(forgotten) => tracing::info!(forgotten, "forgot the logins that ran out"),
                    Err(error) => tracing::warn!(%error, "the logins that ran out could not be forgotten"),
                }
                if let Some(oidc) = &bridge.inner.oidc {
                    let forgotten = oidc.forget_expired();
                    if forgotten > 0 {
                        tracing::info!(forgotten, "forgot single sign-on attempts that ran out");
                    }
                }
            }
        })
    }

    pub fn store(&self) -> &SqlStore {
        &self.inner.store
    }

    /// The routes, below the mount, with the page behind them: the one
    /// compiled in, or the files in `www`.
    pub fn router(&self, www: Option<PathBuf>) -> Router {
        let at = |path: &str| format!("{}{path}", self.inner.base_path);
        let www = www.map(Arc::new);
        Router::new()
            .route(&at("/v1/setup"), get(setup_needed).post(setup))
            .route(&at("/v1/login"), post(login))
            .route(&at("/v1/logout"), post(logout))
            .route(&at("/v1/invite"), post(invite_info))
            .route(&at("/v1/invite/accept"), post(accept_invite))
            .route(&at("/v1/session"), get(session))
            .route(&at("/v1/oidc"), get(oidc::enabled))
            .route(&at("/v1/oidc/start"), post(oidc::start))
            .route(&at("/v1/oidc/callback"), get(oidc::callback))
            .route(&at("/v1/oidc/poll"), get(oidc::poll))
            .route(&at(STORE_PATH), post(store_call))
            .route(&at(SEND_PATH), post(send_request))
            .route(&at(SEND_STREAM_PATH), post(send_watched))
            .route(&at(AI_STATUS_PATH), get(ai::status).post(ai::status))
            .route(&at(AI_STREAM_PATH), post(ai::stream))
            .route(&at(SELF_CHECK_PATH), get(self_check::handle).post(self_check::handle))
            .route(
                &at(GIT_MIRROR_STATUS_PATH),
                get(git_mirror::status).post(git_mirror::status),
            )
            .route(&at(GIT_MIRROR_IMPORT_PATH), post(git_mirror::import_dir))
            .route(&at(SOURCE_SYNC_STATUS_PATH), post(source_sync::status))
            .route(&at(PRESENCE_PATH), post(presence::handle))
            .route(&at(CLI_PROJECT_PATH), post(cli_project::handle))
            .route(
                &at("/v1/mcp"),
                post(mcp::post).get(mcp::not_allowed).delete(mcp::not_allowed),
            )
            .route(&at("/v1/mock/{project}"), any(mock::handle_root))
            .route(&at("/v1/mock/{project}/{*rest}"), any(mock::handle_path))
            .route(&at("/v1/docs/{project}"), get(docs::get))
            .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
            .fallback(move |State(bridge): State<Bridge>, request: Request| page(bridge, request, www.clone()))
            // Outside the body limit, so the limit counts the bytes after
            // gzip or zstd is undone. A request with no Content-Encoding
            // passes through.
            .layer(request_decompression())
            .layer(compression_layer())
            .with_state(self.clone())
    }

    /// The login cookie's path: the mount's, with its slash.
    fn cookie_path(&self) -> String {
        format!("{}/", self.inner.base_path)
    }

    /// Signs `account` in, answering it with the cookie that carries the
    /// new session — or, for a `bearer` client, the session's token. A
    /// session not `remember`ed has a cookie that ends with the browser, and
    /// a shorter life on the bridge; a bearer session is always kept.
    async fn sign_in(&self, account: Account, bearer: bool, remember: bool, origin: SessionOrigin) -> Response {
        let kept = remember || bearer;
        match self.issue_session(&account, kept, origin).await {
            Ok(token) if bearer => Json(BearerSession { token }).into_response(),
            Ok(token) => {
                let cookie = session_cookie(
                    &token,
                    kept.then_some(KEPT_SESSION),
                    self.inner.secure_cookie,
                    &self.cookie_path(),
                );
                ([(header::SET_COOKIE, cookie)], Json(account)).into_response()
            }
            Err(response) => *response,
        }
    }

    /// Makes a session and returns its token. The caller sets the cookie,
    /// or hands the token to a client that keeps it. Single sign-on always
    /// keeps the session. The error is boxed: an axum `Response` is larger
    /// than clippy allows in a `Result`.
    async fn issue_session(
        &self,
        account: &Account,
        kept: bool,
        origin: SessionOrigin,
    ) -> Result<String, Box<Response>> {
        let token = new_token().map_err(|error| Box::new(internal(error)))?;
        let lifetime = if kept { KEPT_SESSION } else { UNKEPT_SESSION };
        let expires_at = auth::unix_now() + lifetime;
        let token_hash = hash_token(&token);
        self.inner
            .store
            .create_session_with(NewSession {
                token_hash: &token_hash,
                account: &account.id,
                expires_at,
                kind: origin.kind,
                user_agent: &origin.user_agent,
                ip_addr: &origin.ip_addr,
            })
            .await
            .map_err(|error| Box::new(internal(error)))?;
        Ok(token)
    }
}

/// The page's files, below the mount and nowhere else. The mount without
/// its slash is sent to the address with it: the page resolves everything
/// relative to where it was loaded from.
async fn page(bridge: Bridge, request: Request, www: Option<Arc<PathBuf>>) -> Response {
    let base = bridge.inner.base_path.clone();
    let path = request.uri().path().to_string();
    match static_files::mounted(&base, &path) {
        Mounted::Outside => static_files::not_found(),
        Mounted::NeedsSlash => {
            let query = request.uri().query().map(|q| format!("?{q}")).unwrap_or_default();
            Redirect::temporary(&format!("{base}/{query}")).into_response()
        }
        Mounted::File(below) => match www {
            None => static_files::serve_with_query(request.headers(), below, request.uri().query()),
            Some(dir) => from_dir(&dir, request, below).await,
        },
    }
}

/// `--www`: the file below the mount, out of a directory.
async fn from_dir(dir: &Path, request: Request, below: &str) -> Response {
    let (mut parts, body) = request.into_parts();
    let query = parts.uri.query().map(|q| format!("?{q}")).unwrap_or_default();
    parts.uri = match format!("{below}{query}").parse() {
        Ok(uri) => uri,
        Err(_) => return static_files::not_found(),
    };
    let mut serve_dir = ServeDir::new(dir).precompressed_br().precompressed_gzip();
    match serve_dir.try_call(Request::from_parts(parts, body)).await {
        Ok(response) => {
            let mut response = response.map(Body::new).into_response();
            if response.status().is_success()
                && !response.headers().contains_key(header::CACHE_CONTROL)
                && let Some(key) = static_files::key_for(below)
                && let Ok(val) = HeaderValue::from_str(static_files::cache_control_for_key(&key))
            {
                response.headers_mut().insert(header::CACHE_CONTROL, val);
            }
            response
        }
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::NotADirectory
            ) =>
        {
            static_files::not_found()
        }
        Err(error) => internal(error),
    }
}

/// A setup token for when none is configured.
pub fn new_setup_token() -> Result<String, String> {
    new_token()
}

fn internal(error: impl std::fmt::Display) -> Response {
    tracing::error!(%error, "a request failed");
    (StatusCode::INTERNAL_SERVER_ERROR, "the bridge could not do that").into_response()
}

/// Where a request came from, when the server was told.
fn address(extensions: &Extensions) -> Option<Key> {
    extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(from)| Key::Address(from.ip()))
}

/// 429, saying when to try again, when `keys` have failed too often.
fn throttled(bridge: &Bridge, keys: &[Key]) -> Option<Response> {
    let wait = bridge.inner.throttle.wait(keys, Instant::now())?;
    let seconds = wait.as_secs().max(1);
    Some(
        (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, seconds.to_string())],
            "too many failed attempts; try again later",
        )
            .into_response(),
    )
}

#[derive(Serialize)]
struct SetupNeeded {
    needed: bool,
}

async fn setup_needed(State(bridge): State<Bridge>) -> Response {
    match bridge.inner.store.account_count().await {
        Ok(count) => Json(SetupNeeded { needed: count == 0 }).into_response(),
        Err(error) => internal(error),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetupForm {
    token: String,
    name: String,
    #[serde(default)]
    display_name: String,
    password: String,
    /// "Keep me signed in" ([`cyberapi_store_bridge::LoginForm::remember`]).
    #[serde(default = "kept")]
    remember: bool,
}

fn kept() -> bool {
    true
}

fn already_set_up() -> Response {
    (StatusCode::CONFLICT, "the bridge already has accounts").into_response()
}

/// The first administrator, made with the setup token — which counts only
/// while there is no account at all. Of two setups at once, one makes it.
async fn setup(
    State(bridge): State<Bridge>,
    headers: HeaderMap,
    extensions: Extensions,
    Json(form): Json<SetupForm>,
) -> Response {
    match bridge.inner.store.account_count().await {
        Ok(0) => {}
        Ok(_) => return already_set_up(),
        Err(error) => return internal(error),
    }
    let keys: Vec<Key> = [Some(Key::Setup), address(&extensions)].into_iter().flatten().collect();
    if let Some(refused) = throttled(&bridge, &keys) {
        return refused;
    }
    if !auth::same_secret(&form.token, &bridge.inner.setup_token) {
        bridge.inner.throttle.failed(&keys, Instant::now());
        return (StatusCode::FORBIDDEN, "wrong setup token").into_response();
    }
    if let Err(reason) = check_new_account(&form.name, &form.password) {
        return (StatusCode::BAD_REQUEST, reason).into_response();
    }
    let password = form.password;
    let hash = match tokio::task::spawn_blocking(move || hash_password(&password)).await {
        Ok(Ok(hash)) => hash,
        Ok(Err(error)) => return internal(error),
        Err(error) => return internal(error),
    };
    let display_name = if form.display_name.trim().is_empty() {
        form.name.clone()
    } else {
        form.display_name.trim().to_string()
    };
    let id = match bridge
        .inner
        .store
        .create_first_admin(NewAccount {
            name: form.name.clone(),
            display_name: display_name.clone(),
            password_hash: hash,
            admin: true,
        })
        .await
    {
        Ok(Some(id)) => id,
        Ok(None) => return already_set_up(),
        Err(error) => return internal(error),
    };
    let account = Account {
        id,
        name: form.name,
        display_name,
        admin: true,
    };
    let origin = SessionOrigin::from_request(SessionKind::Web, &headers, &extensions);
    bridge.sign_in(account, false, form.remember, origin).await
}

fn check_new_account(name: &str, password: &str) -> Result<(), &'static str> {
    if !valid_account_name(name) {
        return Err("a name is 1 to 64 characters, with no spaces");
    }
    if !valid_password(password) {
        return Err("a password has at least 8 characters");
    }
    Ok(())
}

async fn login(
    State(bridge): State<Bridge>,
    headers: HeaderMap,
    extensions: Extensions,
    Json(form): Json<LoginForm>,
) -> Response {
    let name = Key::name(&form.name);
    let keys: Vec<Key> = [Some(name.clone()), address(&extensions)]
        .into_iter()
        .flatten()
        .collect();
    if let Some(refused) = throttled(&bridge, &keys) {
        return refused;
    }
    let found = match bridge.inner.store.find_login(&form.name).await {
        Ok(found) => found,
        Err(error) => return internal(error),
    };
    // A missing name costs the same Argon2 check as a wrong password, so the
    // answer's timing does not say which it was.
    let (account, hash) = match found {
        Some((account, hash)) => (Some(account), hash),
        None => (None, auth::DECOY_HASH.clone()),
    };
    let password = form.password;
    let verified = tokio::task::spawn_blocking(move || verify_password(&hash, &password))
        .await
        .unwrap_or(false);
    match account {
        Some(account) if verified => {
            bridge.inner.throttle.succeeded(&name);
            let kind = if form.bearer {
                SessionKind::Desktop
            } else {
                SessionKind::Web
            };
            let origin = SessionOrigin::from_request(kind, &headers, &extensions);
            bridge.sign_in(account, form.bearer, form.remember, origin).await
        }
        _ => {
            bridge.inner.throttle.failed(&keys, Instant::now());
            (StatusCode::UNAUTHORIZED, "wrong name or password").into_response()
        }
    }
}

#[derive(Deserialize)]
struct InviteForm {
    token: String,
}

/// Who sent the invitation, and to which team, for the page to say before
/// the account is made (`docs/server-sync.md` §5).
async fn invite_info(State(bridge): State<Bridge>, extensions: Extensions, Json(form): Json<InviteForm>) -> Response {
    let keys: Vec<Key> = address(&extensions).into_iter().collect();
    if let Some(refused) = throttled(&bridge, &keys) {
        return refused;
    }
    match bridge.inner.store.invite_info(&form.token).await {
        Ok(info) => Json(info).into_response(),
        Err(error) => invite_refused(&bridge, &keys, error),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AcceptForm {
    token: String,
    name: String,
    #[serde(default)]
    display_name: String,
    password: String,
    /// "Keep me signed in".
    #[serde(default = "kept")]
    remember: bool,
}

/// The account an invitation asks for, made and signed in. Nothing is made
/// for an invitation used, revoked or run out, or a name already taken.
async fn accept_invite(
    State(bridge): State<Bridge>,
    headers: HeaderMap,
    extensions: Extensions,
    Json(form): Json<AcceptForm>,
) -> Response {
    let keys: Vec<Key> = address(&extensions).into_iter().collect();
    if let Some(refused) = throttled(&bridge, &keys) {
        return refused;
    }
    let acceptance = Acceptance {
        name: form.name,
        display_name: form.display_name,
        password: form.password,
    };
    match bridge.inner.store.accept_invite(&form.token, acceptance).await {
        Ok(account) => {
            let origin = SessionOrigin::from_request(SessionKind::Web, &headers, &extensions);
            bridge.sign_in(account, false, form.remember, origin).await
        }
        Err(error) => invite_refused(&bridge, &keys, error),
    }
}

/// A refusal as the page shows it. An invitation that opens nothing counts
/// as a failed try, as a wrong password does.
fn invite_refused(bridge: &Bridge, keys: &[Key], error: StoreError) -> Response {
    let StoreError::Refused { reason } = error else {
        return internal(error);
    };
    match reason {
        Refusal::InviteGone => {
            bridge.inner.throttle.failed(keys, Instant::now());
            (StatusCode::GONE, "this invitation was used, taken back or has run out").into_response()
        }
        Refusal::NameTaken => (StatusCode::CONFLICT, "that name is taken").into_response(),
        Refusal::BadAccountName => {
            (StatusCode::BAD_REQUEST, "a name is 1 to 64 characters, with no spaces").into_response()
        }
        Refusal::PasswordTooShort => (StatusCode::BAD_REQUEST, "a password has at least 8 characters").into_response(),
        other => internal(format!("{other:?}")),
    }
}

async fn logout(State(bridge): State<Bridge>, headers: HeaderMap) -> Response {
    if let Some(token) = auth::session_token(&headers)
        && let Err(error) = bridge.inner.store.delete_session(&hash_token(&token)).await
    {
        return internal(error);
    }
    (
        StatusCode::NO_CONTENT,
        [(
            header::SET_COOKIE,
            session_cookie("", Some(0), bridge.inner.secure_cookie, &bridge.cookie_path()),
        )],
    )
        .into_response()
}

async fn session(State(bridge): State<Bridge>, headers: HeaderMap) -> Response {
    match signed_in(&bridge.inner.store, &headers).await {
        Ok(account) => Json(account).into_response(),
        Err(status) => status.into_response(),
    }
}

/// One store call, on the signed-in account's view of the store.
async fn store_call(State(bridge): State<Bridge>, headers: HeaderMap, Json(call): Json<Call>) -> Response {
    let (account, token_hash) = match auth::signed_in_session(&bridge.inner.store, &headers).await {
        Ok(found) => found,
        Err(status) => return status.into_response(),
    };
    // A client keeping projects in an older shape reads them but does not
    // change them: it would drop what it cannot read (§2.1).
    let model = |headers: &HeaderMap| headers.get(MODEL_HEADER)?.to_str().ok()?.trim().parse::<u32>().ok();
    let reply = if refused_as_too_old(&call, model(&headers), MODEL) {
        Reply::Err(StoreError::Refused {
            reason: Refusal::ClientTooOld,
        })
    } else {
        let storage = bridge.inner.store.scoped(account.id.clone());
        let directory = bridge
            .inner
            .store
            .directory_with_session(account.id.clone(), token_hash);
        let versions = bridge.inner.store.versions(account.id.clone());
        let comments = bridge.inner.store.comments(account.id.clone());
        let reviews = bridge.inner.store.reviews(account.id.clone());
        let monitors = bridge.inner.store.monitors(account.id);
        dispatch(
            &storage,
            directory.as_ref(),
            versions.as_ref(),
            monitors.as_ref(),
            comments.as_ref(),
            reviews.as_ref(),
            call,
        )
        .await
    };
    let mut response = Json(reply).into_response();
    response.headers_mut().insert(MODEL_HEADER, HeaderValue::from(MODEL));
    response
}

/// Sends as [`send_request`] does, an event stream's answer told to the page
/// as it comes: one `StreamReply` a line, the stream's head and pieces,
/// then the exchange, its body left out when it came in pieces. The page
/// leaving drops the answer, and with it the request.
async fn send_watched(
    State(bridge): State<Bridge>,
    headers: HeaderMap,
    Json(request): Json<PreparedRequest>,
) -> Response {
    let account = match signed_in(&bridge.inner.store, &headers).await {
        Ok(account) => account,
        Err(status) => return status.into_response(),
    };
    let sending = match bridge.inner.in_flight.start(&account.id) {
        Ok(sending) => sending,
        Err(busy) => return ndjson(axum::body::Body::from(StreamReply::Done(SendReply::Err(busy)).line())),
    };
    let (lines, answer) = futures::channel::mpsc::unbounded::<Vec<u8>>();
    let told = lines.clone();
    // The page stops a stream by leaving, never by this.
    let (keep_going, stop) = stop_signal();
    let watch = Watch {
        progress: Arc::new(move |progress| {
            let _ = told.unbounded_send(StreamReply::Progress(progress).line());
        }),
        stop,
    };
    let engine = bridge.inner.engine.clone();
    let task = tokio::spawn(async move {
        let _sending = sending;
        let _keep_going = keep_going;
        let reply = match engine.send_watched(request, watch).await {
            Ok(mut exchange) => {
                if exchange.stream.is_some() {
                    exchange.body.clear();
                }
                SendReply::Ok(Box::new(exchange))
            }
            Err(error) => SendReply::Err(error),
        };
        let _ = lines.unbounded_send(StreamReply::Done(reply).line());
    });
    // Goes with the answer: a page that leaves ends the request.
    let request = AbortOnDrop(task.abort_handle());
    let body = answer.map(move |line| {
        let _ = &request;
        Ok::<_, std::convert::Infallible>(line)
    });
    ndjson(axum::body::Body::from_stream(body))
}

/// An NDJSON answer that goes as it comes: a proxy that buffers answers
/// (nginx) passes this one on so too.
pub(crate) fn ndjson(body: axum::body::Body) -> Response {
    (
        [
            (header::CONTENT_TYPE, "application/x-ndjson"),
            (header::CACHE_CONTROL, "no-store"),
            (header::HeaderName::from_static("x-accel-buffering"), "no"),
        ],
        body,
    )
        .into_response()
}

/// Ends a spawned task when its owner goes.
pub(crate) struct AbortOnDrop(pub(crate) tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Sends for a signed-in account, a few of its requests at a time. A
/// request the engine refuses or that fails is a normal answer, like a
/// store's refusal.
async fn send_request(
    State(bridge): State<Bridge>,
    headers: HeaderMap,
    Json(request): Json<PreparedRequest>,
) -> Response {
    let account = match signed_in(&bridge.inner.store, &headers).await {
        Ok(account) => account,
        Err(status) => return status.into_response(),
    };
    let _sending = match bridge.inner.in_flight.start(&account.id) {
        Ok(sending) => sending,
        Err(busy) => return Json(SendReply::Err(busy)).into_response(),
    };
    let reply = match bridge.inner.engine.send(request).await {
        Ok(exchange) => SendReply::Ok(Box::new(exchange)),
        Err(error) => SendReply::Err(error),
    };
    Json(reply).into_response()
}

/// Compresses bridge answers with `zstd` (preferred) or `gzip`, while leaving
/// watched NDJSON streams unbuffered.
fn compression_layer() -> CompressionLayer<impl tower_http::compression::predicate::Predicate> {
    CompressionLayer::new()
        .gzip(true)
        .zstd(true)
        .compress_when(DefaultPredicate::new().and(NotForContentType::const_new("application/x-ndjson")))
}

/// Undoes `gzip` or `zstd` on a request body before the handler reads it.
/// Clients send gzip (pure Rust, including the page). zstd is accepted too.
fn request_decompression() -> tower_http::decompression::RequestDecompressionLayer {
    tower_http::decompression::RequestDecompressionLayer::new()
        .gzip(true)
        .zstd(true)
        .no_deflate()
        .no_br()
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt as _;
    use std::io::Read as _;
    use tower::ServiceExt as _;

    fn decode_gzip(bytes: &[u8]) -> String {
        let mut decoder = flate2::read::GzDecoder::new(bytes);
        let mut out = String::new();
        decoder.read_to_string(&mut out).expect("valid gzip");
        out
    }

    fn decode_zstd(bytes: &[u8]) -> String {
        let mut decoder = ruzstd::decoding::StreamingDecoder::new(bytes).expect("zstd stream");
        let mut out = String::new();
        decoder.read_to_string(&mut out).expect("valid zstd");
        out
    }

    #[tokio::test]
    async fn compression_prefers_zstd_over_gzip_and_skips_ndjson_streams() {
        let payload = "cyberapi-bridge-response-".repeat(16);
        let expected_json = serde_json::json!({ "data": payload }).to_string();
        let router = Router::new()
            .route(
                "/v1/store",
                post({
                    let payload = payload.clone();
                    move || async move { Json(serde_json::json!({ "data": payload })) }
                }),
            )
            .route(
                "/v1/send/stream",
                post({
                    let line = format!("{expected_json}\n");
                    move || async move { ndjson(Body::from(line.clone())) }
                }),
            )
            .fallback(|request: Request| async move {
                static_files::serve_with_query(request.headers(), request.uri().path(), request.uri().query())
            })
            .layer(compression_layer());

        // When both gzip and zstd are accepted, zstd is preferred for API and static responses.
        let req = Request::builder()
            .method("POST")
            .uri("/v1/store")
            .header(header::ACCEPT_ENCODING, "gzip, deflate, br, zstd")
            .body(Body::empty())
            .expect("request");
        let resp = router.clone().oneshot(req).await.expect("response");
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get(header::CONTENT_ENCODING)
                .and_then(|v| v.to_str().ok()),
            Some("zstd")
        );
        let bytes = resp.into_body().collect().await.expect("body").to_bytes();
        assert_eq!(decode_zstd(&bytes), expected_json);

        // Static page fallback is also compressed with zstd when accepted.
        let page_req = Request::builder()
            .method("GET")
            .uri("/")
            .header(header::ACCEPT_ENCODING, "gzip, zstd")
            .body(Body::empty())
            .expect("request");
        let page_resp = router.clone().oneshot(page_req).await.expect("response");
        assert_eq!(page_resp.status(), StatusCode::OK);
        assert_eq!(
            page_resp
                .headers()
                .get(header::CONTENT_ENCODING)
                .and_then(|v| v.to_str().ok()),
            Some("zstd")
        );
        let page_bytes = page_resp.into_body().collect().await.expect("body").to_bytes();
        assert!(decode_zstd(&page_bytes).contains("<!DOCTYPE html>") || decode_zstd(&page_bytes).contains("<html"));

        // When only gzip is accepted, gzip is used.
        let gzip_req = Request::builder()
            .method("POST")
            .uri("/v1/store")
            .header(header::ACCEPT_ENCODING, "gzip, deflate")
            .body(Body::empty())
            .expect("request");
        let gzip_resp = router.clone().oneshot(gzip_req).await.expect("response");
        assert_eq!(gzip_resp.status(), StatusCode::OK);
        assert_eq!(
            gzip_resp
                .headers()
                .get(header::CONTENT_ENCODING)
                .and_then(|v| v.to_str().ok()),
            Some("gzip")
        );
        let gzip_bytes = gzip_resp.into_body().collect().await.expect("body").to_bytes();
        assert_eq!(decode_gzip(&gzip_bytes), expected_json);

        // Streaming NDJSON (`/v1/send/stream`) is not compressed so events flush as they arrive.
        let stream_req = Request::builder()
            .method("POST")
            .uri("/v1/send/stream")
            .header(header::ACCEPT_ENCODING, "gzip, zstd")
            .body(Body::empty())
            .expect("request");
        let stream_resp = router.oneshot(stream_req).await.expect("response");
        assert_eq!(stream_resp.status(), StatusCode::OK);
        assert_eq!(stream_resp.headers().get(header::CONTENT_ENCODING), None);
    }

    #[tokio::test]
    async fn a_gzip_request_body_reaches_the_handler_as_json() {
        use std::io::Write as _;

        let json = br#"{"call":"collectionsList"}"#;
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(json).expect("gzip");
        let gzip = encoder.finish().expect("gzip");
        let router = Router::new()
            .route("/v1/store", post(|body: axum::body::Bytes| async move { body }))
            .layer(request_decompression());
        let response = router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/store")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::CONTENT_ENCODING, "gzip")
                    .body(Body::from(gzip))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = response.into_body().collect().await.expect("body").to_bytes();
        assert_eq!(&bytes[..], json);
    }

    #[tokio::test]
    async fn static_route_applies_immutable_caching_to_fingerprinted_filenames() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir_all(dir.path().join("wasm")).expect("wasm dir");
        std::fs::create_dir_all(dir.path().join("assets/fedcba987654/assets/icons")).expect("icons dir");
        std::fs::write(dir.path().join("index.html"), b"<html></html>").expect("index");
        std::fs::write(dir.path().join("assets/fedcba987654/assets/icons/globe.svg"), b"<svg/>").expect("svg");
        std::fs::write(dir.path().join("wasm/cyberapi_web_bg.a1b2c3d4e5f6.wasm"), b"raw").expect("wasm");
        std::fs::write(
            dir.path().join("wasm/cyberapi_web_bg.a1b2c3d4e5f6.wasm.br"),
            b"br-bytes",
        )
        .expect("wasm.br");

        let www = Arc::new(dir.path().to_path_buf());
        let router = Router::new()
            .fallback(move |request: Request| {
                let www = www.clone();
                async move {
                    let path = request.uri().path().to_string();
                    from_dir(&www, request, &path).await
                }
            })
            .layer(compression_layer());

        let matched = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/wasm/cyberapi_web_bg.a1b2c3d4e5f6.wasm")
                    .header(header::ACCEPT_ENCODING, "gzip, deflate, br")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(matched.status(), StatusCode::OK);
        assert_eq!(
            matched.headers()[header::CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );
        assert_eq!(matched.headers()[header::CONTENT_ENCODING], "br");

        let icon = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/assets/fedcba987654/assets/icons/globe.svg")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(icon.status(), StatusCode::OK);
        assert_eq!(
            icon.headers()[header::CACHE_CONTROL],
            "public, max-age=31536000, immutable"
        );

        let wrong_hash = router
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/wasm/cyberapi_web_bg.deadbeef0000.wasm")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(wrong_hash.status(), StatusCode::NOT_FOUND);

        let index = router
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(index.status(), StatusCode::OK);
        assert_eq!(index.headers()[header::CACHE_CONTROL], "no-cache");
    }

    #[tokio::test]
    async fn www_dir_serves_precompressed_br_and_gzip_without_recompressing() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("app.wasm"), b"raw-wasm").expect("raw");
        std::fs::write(dir.path().join("app.wasm.gz"), b"precompressed-gz").expect("gz");
        std::fs::write(dir.path().join("app.wasm.br"), b"precompressed-br").expect("br");

        let www = Arc::new(dir.path().to_path_buf());
        let router = Router::new()
            .fallback(move |request: Request| {
                let www = www.clone();
                async move {
                    let path = request.uri().path().to_string();
                    from_dir(&www, request, &path).await
                }
            })
            .layer(compression_layer());

        for (accept, expected_encoding, expected_body) in [
            ("gzip, deflate, br, zstd", "br", b"precompressed-br".as_slice()),
            ("gzip, deflate, br", "br", b"precompressed-br".as_slice()),
            ("gzip, deflate", "gzip", b"precompressed-gz".as_slice()),
        ] {
            let response = router
                .clone()
                .oneshot(
                    Request::builder()
                        .method("GET")
                        .uri("/app.wasm")
                        .header(header::ACCEPT_ENCODING, accept)
                        .body(Body::empty())
                        .expect("request"),
                )
                .await
                .expect("response");
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                response
                    .headers()
                    .get(header::CONTENT_ENCODING)
                    .and_then(|v| v.to_str().ok()),
                Some(expected_encoding)
            );
            let bytes = response.into_body().collect().await.expect("body").to_bytes();
            assert_eq!(&bytes[..], expected_body);
        }
    }
}
