//! `cyberapi-bridge`: serve CyberAPI's browser build.
//!
//! ```text
//! CYBERAPI_BRIDGE_STORE=postgres://… cyberapi-bridge --listen 127.0.0.1:7380
//! ```

use clap::Parser;
use cyberapi_bridge::{AiOptions, Bridge, DEFAULT_AI_RATE_LIMIT, GitMirrorOptions, MonitorOptions};
use cyberapi_core::monitor::{DEFAULT_MIN_INTERVAL_SECS, DEFAULT_MONITOR_RUN_LIMIT};
use cyberapi_http::{NativeEngine, TargetPolicy};
use cyberapi_store_sql::SqlStore;
use ipnet::IpNet;
use std::net::SocketAddr;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::OnceLock;
use tracing_subscriber::EnvFilter;

#[global_allocator]
static ALLOCATOR: cyberapi_bridge::script_worker::CapAllocator = cyberapi_bridge::script_worker::CapAllocator::new();

/// What `--version` and the start say: the release's version or a nightly's
/// own, with the commit (#54).
fn version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(cyberapi_core::version::describe)
}

#[derive(Parser)]
#[command(version = version(), about = "The server of CyberAPI's browser build")]
struct Args {
    /// Where to listen. The image listens on every interface.
    #[arg(long, env = "CYBERAPI_BRIDGE_LISTEN", default_value = "127.0.0.1:7380")]
    listen: SocketAddr,
    /// The database: `postgres://…` or `mysql://…`. An environment variable
    /// rather than a flag, which anyone who can list processes would read.
    #[arg(long, env = "CYBERAPI_BRIDGE_STORE", hide_env_values = true)]
    store: String,
    /// Serve this directory as the page instead of the one compiled in
    /// (`cyberapi-web/www` after `make web-bundle`).
    #[arg(long)]
    www: Option<PathBuf>,
    /// Serve the page and the API under this path, e.g. `/cyberapi`, for a
    /// reverse proxy that forwards it with the prefix kept. The login
    /// cookie is kept to it too.
    #[arg(long, env = "CYBERAPI_BRIDGE_BASE_PATH", default_value = "")]
    base_path: String,
    /// The token the first administrator is made with. Random, and logged,
    /// when not given; it counts only while the bridge has no account.
    #[arg(long, env = "CYBERAPI_BRIDGE_SETUP_TOKEN", hide_env_values = true)]
    setup_token: Option<String>,
    /// Leave `Secure` off the login cookie, for a bridge reached over plain
    /// HTTP on this machine.
    #[arg(long)]
    insecure_cookie: bool,
    /// Address ranges requests may also be sent to. Requests go to public
    /// addresses only; name a private range here, e.g. `10.1.0.0/16`, or
    /// `127.0.0.1/32` for a service on this host.
    #[arg(long = "allow-target", env = "CYBERAPI_BRIDGE_ALLOW_TARGETS", value_delimiter = ',')]
    allow_targets: Vec<IpNet>,
    /// Kept so an existing `--public-only` still starts. Requests go to
    /// public addresses only either way; a private range is `--allow-target`.
    #[arg(long, env = "CYBERAPI_BRIDGE_PUBLIC_ONLY")]
    public_only: bool,
    /// How many requests of all accounts may be on their way at once; one
    /// more is answered "busy". Each account has 16 at most either way.
    #[arg(long, env = "CYBERAPI_BRIDGE_MAX_SENDS", default_value_t = NonZeroUsize::new(cyberapi_bridge::MAX_SENDS).expect("not zero"))]
    max_sends: NonZeroUsize,
    /// OpenID Connect issuer (*0.4.1*). With the client id and secret, the
    /// sign-in page and the desktop offer single sign-on. Blank is unset.
    #[arg(long, env = "CYBERAPI_BRIDGE_OIDC_ISSUER")]
    oidc_issuer: Option<String>,
    /// The client id the provider gave this bridge.
    #[arg(long, env = "CYBERAPI_BRIDGE_OIDC_CLIENT_ID")]
    oidc_client_id: Option<String>,
    /// The client secret. Prefer the variable: a flag is in the process list.
    #[arg(long, env = "CYBERAPI_BRIDGE_OIDC_CLIENT_SECRET", hide_env_values = true)]
    oidc_client_secret: Option<String>,
    /// The full callback URL, when the bridge is behind a proxy and should
    /// not guess it from the request. `{base}/v1/oidc/callback` otherwise.
    #[arg(long, env = "CYBERAPI_BRIDGE_OIDC_REDIRECT")]
    oidc_redirect: Option<String>,
    /// G9 (*0.7.1*): remote Git repository URL for one-way project mirroring.
    /// Blank is unset. Allowed to point at private/intranet hosts.
    #[arg(long, env = "CYBERAPI_BRIDGE_GIT_MIRROR_URL")]
    git_mirror_url: Option<String>,
    /// Branch to push mirrored projects to.
    #[arg(long, env = "CYBERAPI_BRIDGE_GIT_MIRROR_BRANCH", default_value = "main")]
    git_mirror_branch: String,
    /// HTTPS personal access token or password for the Git mirror remote.
    #[arg(long, env = "CYBERAPI_BRIDGE_GIT_MIRROR_TOKEN", hide_env_values = true)]
    git_mirror_token: Option<String>,
    /// Path to an SSH private key file for SSH Git mirror remotes.
    #[arg(long, env = "CYBERAPI_BRIDGE_GIT_MIRROR_SSH_KEY")]
    git_mirror_ssh_key: Option<PathBuf>,
    /// Path to an OpenSSH known_hosts file to verify SSH host keys against.
    #[arg(long, env = "CYBERAPI_BRIDGE_GIT_MIRROR_SSH_KNOWN_HOSTS")]
    git_mirror_ssh_known_hosts: Option<PathBuf>,
    /// Git committer name used when committing mirrored revisions.
    #[arg(long, env = "CYBERAPI_BRIDGE_GIT_MIRROR_COMMITTER_NAME", default_value = "CyberAPI")]
    git_mirror_committer_name: String,
    /// Git committer email used when committing mirrored revisions.
    #[arg(
        long,
        env = "CYBERAPI_BRIDGE_GIT_MIRROR_COMMITTER_EMAIL",
        default_value = "cyberapi@localhost"
    )]
    git_mirror_committer_email: String,
    /// Optional comma-separated list of project IDs, team IDs, team names, or
    /// `personal-<username>` spaces to mirror. Empty mirrors every project.
    #[arg(long, env = "CYBERAPI_BRIDGE_GIT_MIRROR_ALLOW", value_delimiter = ',')]
    git_mirror_allow: Vec<String>,
    /// Writable local directory holding bare cache repositories for git mirror.
    #[arg(long, env = "CYBERAPI_BRIDGE_GIT_MIRROR_CACHE_DIR")]
    git_mirror_cache_dir: Option<PathBuf>,
    /// G7 (*0.7.1*): path to a 32-byte master key file (raw, 64 hex chars, or base64)
    /// used to encrypt monitor credentials on the server.
    #[arg(long, env = "CYBERAPI_BRIDGE_MONITOR_KEY_FILE")]
    monitor_key_file: Option<PathBuf>,
    /// G7 (*0.7.1*): minimum allowed interval between scheduled monitor runs in seconds (default 300).
    #[arg(long, env = "CYBERAPI_BRIDGE_MONITOR_MIN_INTERVAL", default_value_t = DEFAULT_MIN_INTERVAL_SECS)]
    monitor_min_interval: u64,
    /// G7 (*0.7.1*): maximum run records kept per scheduled monitor (default 50).
    #[arg(long, env = "CYBERAPI_BRIDGE_MONITOR_KEEP_RUNS", default_value_t = NonZeroUsize::new(DEFAULT_MONITOR_RUN_LIMIT).expect("not zero"))]
    monitor_keep_runs: NonZeroUsize,
    /// G7 / R16a (*0.7.1*): external base URL included in notification webhook links.
    #[arg(long, env = "CYBERAPI_BRIDGE_PUBLIC_URL")]
    public_url: Option<String>,
    /// H3: OpenAI-compatible AI endpoint URL (`https://api.openai.com/v1` or local gateway; intranet allowed).
    #[arg(long, env = "CYBERAPI_BRIDGE_AI_ENDPOINT")]
    ai_endpoint: Option<String>,
    /// H3: model name sent to the configured OpenAI-compatible endpoint.
    #[arg(long, env = "CYBERAPI_BRIDGE_AI_MODEL")]
    ai_model: Option<String>,
    /// H3: optional API key for the AI endpoint (never sent to clients).
    #[arg(long, env = "CYBERAPI_BRIDGE_AI_API_KEY", hide_env_values = true)]
    ai_api_key: Option<String>,
    /// H3: maximum AI action requests each signed-in account may trigger per minute.
    #[arg(long, env = "CYBERAPI_BRIDGE_AI_RATE_LIMIT", default_value_t = NonZeroUsize::new(DEFAULT_AI_RATE_LIMIT).expect("not zero"))]
    ai_rate_limit: NonZeroUsize,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == cyberapi_bridge::script_worker::WORKER_ARG)
    {
        std::process::exit(cyberapi_bridge::script_worker::run_worker_main(&ALLOCATOR));
    }
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    runtime.block_on(serve())
}

async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).init();
    let args = Args::parse();
    tracing::info!(version = version(), "cyberapi-bridge starting");
    let base_path = cyberapi_bridge::normalize_base_path(&args.base_path)?;

    let store = SqlStore::connect(&args.store).await?;
    let setup_token = match args.setup_token {
        Some(token) => token,
        None => cyberapi_bridge::new_setup_token()?,
    };
    if store.account_count().await? == 0 {
        tracing::info!(%setup_token, "no account yet: make the first administrator with this setup token");
    }
    // Already the policy. An existing `--public-only` still parses and
    // changes nothing; setting it off does not open private networks.
    let _ = args.public_only;
    tracing::info!("requests go to public addresses only");
    if !args.allow_targets.is_empty() {
        tracing::info!(allowed = ?args.allow_targets, "requests may also go to these ranges");
    }
    let allow_target_labels: Vec<String> = args.allow_targets.iter().map(ToString::to_string).collect();
    let policy = TargetPolicy::PublicOnly {
        allowed: args.allow_targets,
    };
    let engine = NativeEngine::new(tokio::runtime::Handle::current(), policy);
    let ai_engine = Arc::new(NativeEngine::new(
        tokio::runtime::Handle::current(),
        TargetPolicy::Anywhere,
    ));
    let bridge = Bridge::new(
        store,
        Arc::new(engine),
        setup_token,
        !args.insecure_cookie,
        base_path.clone(),
        args.max_sends.get(),
    )
    .with_allow_targets(allow_target_labels)?
    .with_git_mirror(GitMirrorOptions {
        url: args.git_mirror_url,
        branch: args.git_mirror_branch,
        token: args.git_mirror_token,
        ssh_key: args.git_mirror_ssh_key,
        ssh_known_hosts: args.git_mirror_ssh_known_hosts,
        committer_name: args.git_mirror_committer_name,
        committer_email: args.git_mirror_committer_email,
        allow: args.git_mirror_allow,
        cache_dir: args.git_mirror_cache_dir,
    })?
    .with_single_sign_on(
        args.oidc_issuer,
        args.oidc_client_id,
        args.oidc_client_secret,
        args.oidc_redirect,
    )?
    .with_monitors(MonitorOptions {
        key_file: args.monitor_key_file,
        min_interval_secs: args.monitor_min_interval,
        keep_runs: args.monitor_keep_runs.get(),
        public_url: args.public_url,
    })?
    .with_ai(
        AiOptions {
            endpoint: args.ai_endpoint,
            model: args.ai_model,
            api_key: args.ai_api_key,
            rate_limit_per_minute: args.ai_rate_limit.get(),
        },
        ai_engine,
    )?;
    bridge.spawn_housekeeping();
    let listener = tokio::net::TcpListener::bind(args.listen).await?;
    let at = format!("{base_path}/");
    match &args.www {
        Some(www) => tracing::info!(listen = %args.listen, %at, www = %www.display(), "cyberapi-bridge serving"),
        None => tracing::info!(listen = %args.listen, %at, "cyberapi-bridge serving, with the page built in"),
    }
    // The peer's address, for counting failed sign-ins by where they come
    // from. Behind a proxy that is the proxy's.
    let app = bridge
        .router(args.www)
        .into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, app).with_graceful_shutdown(stopped()).await?;
    Ok(())
}

/// Ctrl-C, or the SIGTERM a service manager or `docker stop` sends. In a
/// container the bridge is PID 1, which a signal without a handler does not
/// stop. Requests under way finish first.
async fn stopped() {
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        () = terminated() => {}
    }
    tracing::info!("cyberapi-bridge stopping");
}

#[cfg(unix)]
async fn terminated() {
    use tokio::signal::unix::{SignalKind, signal};
    match signal(SignalKind::terminate()) {
        Ok(mut terminate) => {
            terminate.recv().await;
        }
        Err(error) => {
            tracing::warn!(%error, "SIGTERM cannot be handled");
            std::future::pending::<()>().await;
        }
    }
}

#[cfg(not(unix))]
async fn terminated() {
    std::future::pending::<()>().await;
}
