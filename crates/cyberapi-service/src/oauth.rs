//! C4: the OAuth 2.0 tokens a request is signed with (`cyberapi_core::oauth`).
//! They are the reader's, kept as cookies are: the app's in the reader's
//! store (`PrefStore::oauth_tokens`, read once, written whole after each
//! change), never in the project, its sync or a backup; a run's on the
//! command line and an AI assistant's call only in memory. A token is asked
//! for the first time a request needs it, asked again once it is out of
//! date — with its refresh token first, where it came with one — and once
//! the API answers 401 to a kept one.

use crate::send::{self, Sender, Unanswered};
use cyberapi_core::CollectionId;
use cyberapi_core::certificates;
use cyberapi_core::model::HttpRequest;
use cyberapi_core::oauth::{self, DeviceCodeResponse, DevicePoll, Grant, KeptToken, KeptTokens, OAuthLogin, Token};
use cyberapi_core::secrets;
use cyberapi_core::send::PreparedRequest;
use cyberapi_core::template::Answers;
use std::future::Future;
use std::sync::Mutex;
use tracing::warn;
use web_time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A token this close to its end, in seconds, is asked for again: it might
/// end on its way.
const MARGIN: i64 = 30;

/// The tokens had, by [`OAuthLogin::key`]: one per token endpoint, client,
/// user, scope and secret, so a changed one asks anew.
#[derive(Default)]
pub struct Tokens {
    /// Kept in the reader's store too, and read from there once.
    stored: bool,
    /// `None` until read.
    kept: Mutex<Option<KeptTokens>>,
    /// The writes of the whole set, one at a time in the order made: a
    /// later one landing first would be undone.
    writes: futures::lock::Mutex<()>,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs() as i64)
        .unwrap_or_default()
}

impl Tokens {
    /// Kept in the store of the sender they sign for: the app's.
    pub fn stored() -> Self {
        Self {
            stored: true,
            ..Self::default()
        }
    }

    /// Read from the store, the first time.
    async fn load(&self, sender: &Sender) {
        if self.kept.lock().map(|kept| kept.is_some()).unwrap_or(true) {
            return;
        }
        let read = match self.stored {
            true => sender.storage.prefs().oauth_tokens().await.unwrap_or_else(|error| {
                warn!(%error, "the OAuth tokens could not be read");
                KeptTokens::default()
            }),
            false => KeptTokens::default(),
        };
        if let Ok(mut kept) = self.kept.lock()
            && kept.is_none()
        {
            *kept = Some(read);
        }
    }

    fn with<T>(&self, read: impl FnOnce(&mut KeptTokens) -> T) -> Option<T> {
        let mut kept = self.kept.lock().ok()?;
        Some(read(kept.get_or_insert_with(KeptTokens::default)))
    }

    /// The access token kept for `key`, while it has not ended.
    fn current(&self, key: &str) -> Option<String> {
        self.with(|kept| {
            let token = kept.0.get(key)?;
            token
                .expires_at
                .is_none_or(|ends| now() + MARGIN < ends)
                .then(|| token.access_token.clone())
        })
        .flatten()
    }

    fn refresh_token(&self, key: &str) -> Option<String> {
        self.with(|kept| kept.0.get(key)?.refresh_token.clone()).flatten()
    }

    /// `token`, asked at `asked` (seconds since the epoch), in place of the
    /// one `key` had; a refresh that gave no new refresh token leaves the
    /// old one.
    async fn keep(&self, sender: &Sender, key: &str, token: Token, asked: i64) {
        self.with(|kept| {
            let refresh_token = token
                .refresh_token
                .or_else(|| kept.0.get(key).and_then(|old| old.refresh_token.clone()));
            kept.0.insert(
                key.to_string(),
                KeptToken {
                    access_token: token.access_token,
                    refresh_token,
                    expires_at: token.expires_in.map(|seconds| asked + seconds as i64),
                },
            );
        });
        self.write(sender).await;
    }

    async fn forget(&self, sender: &Sender, key: &str) {
        if self.with(|kept| kept.0.remove(key)).flatten().is_some() {
            self.write(sender).await;
        }
    }

    /// The whole set into the store, but those ended with no refresh token
    /// to renew them.
    async fn write(&self, sender: &Sender) {
        if !self.stored {
            return;
        }
        let _turn = self.writes.lock().await;
        let Some(tokens) = self.with(|kept| {
            let at = now();
            kept.0
                .retain(|_, token| token.refresh_token.is_some() || token.expires_at.is_none_or(|ends| ends > at));
            kept.clone()
        }) else {
            return;
        };
        if let Err(error) = sender.storage.prefs().set_oauth_tokens(tokens).await {
            warn!(%error, "the OAuth tokens could not be kept");
        }
    }
}

/// How an OAuth request came by its token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Signed {
    /// It signs in otherwise.
    No,
    /// The one kept: the API may have stopped taking it.
    Kept,
    Asked,
}

/// C4: `prepared` with `Authorization: Bearer` and its token — the one
/// kept, unless it has ended or `anew` says the API refused it; else one
/// asked for and kept. `Err` says why there is none.
pub(crate) async fn sign(sender: &Sender, prepared: &mut PreparedRequest, anew: bool) -> Result<Signed, String> {
    let Some(login) = prepared.oauth.clone() else {
        return Ok(Signed::No);
    };
    sender.tokens.load(sender).await;
    let kept = if anew {
        None
    } else {
        sender.tokens.current(&login.key())
    };
    let (token, signed) = match kept {
        Some(token) => (token, Signed::Kept),
        None => (ask(sender, &login, prepared).await?, Signed::Asked),
    };
    authorize(prepared, &token);
    Ok(signed)
}

/// F7.8: `prepared` signed with the token kept, if there is one; else
/// with words saying where one is had, for the code to be completed.
pub(crate) async fn sign_kept(sender: &Sender, prepared: &mut PreparedRequest) {
    if let Some(login) = &prepared.oauth {
        sender.tokens.load(sender).await;
        let source = match login.grant {
            Grant::Implicit => &login.authorization_url,
            Grant::DeviceCode if login.token_url.trim().is_empty() => &login.device_authorization_url,
            _ => &login.token_url,
        };
        let token = sender
            .tokens
            .current(&login.key())
            .unwrap_or_else(|| format!("<an access token from {source}>"));
        authorize(prepared, &token);
    }
}

fn authorize(prepared: &mut PreparedRequest, token: &str) {
    prepared
        .headers
        .retain(|(name, _)| !name.eq_ignore_ascii_case("authorization"));
    prepared.headers.push(("Authorization".into(), oauth::bearer(token)));
}

fn validate_http_url(raw: &str, label: &str) -> Result<(), String> {
    if matches!(url::Url::parse(raw), Ok(url) if matches!(url.scheme(), "http" | "https")) {
        Ok(())
    } else if raw.is_empty() {
        Err(format!("OAuth 2.0: there is no {label}"))
    } else {
        Err(format!("OAuth 2.0: the {label} {raw} is no http or https address"))
    }
}

fn fresh_jti() -> Result<String, String> {
    Ok(oauth::code_verifier(&random_bytes()?))
}

/// A token for `login`, asked of its endpoint as `api` would be sent and
/// kept: with the refresh token kept, if there is one and it still works;
/// else with the grant.
async fn ask(sender: &Sender, login: &OAuthLogin, api: &PreparedRequest) -> Result<String, String> {
    if login.grant == Grant::Implicit {
        return Err("OAuth 2.0: authorize this API in the desktop app first".into());
    }
    let at = login.token_url.as_str();
    validate_http_url(at, "token URL")?;
    let key = login.key();
    // Interactive grants (AuthorizationCode, DeviceCode) only refresh headlessly
    // when a refresh token was previously saved; otherwise they ask the user
    // to sign in first rather than blocking/polling.
    if matches!(login.grant, Grant::AuthorizationCode | Grant::DeviceCode) {
        if let Some(refresh) = sender.tokens.refresh_token(&key) {
            let asked = now();
            if let Ok(token) = ask_with(sender, login, api, Some(&refresh)).await {
                let access = token.access_token.clone();
                sender.tokens.keep(sender, &key, token, asked).await;
                return Ok(access);
            }
            sender.tokens.forget(sender, &key).await;
        }
        return Err(match login.grant {
            Grant::DeviceCode => "OAuth 2.0: authorize this API via device code first".into(),
            _ => "OAuth 2.0: authorize this API in the desktop app first".into(),
        });
    }
    if let Some(refresh) = sender.tokens.refresh_token(&key) {
        let asked = now();
        if let Ok(token) = ask_with(sender, login, api, Some(&refresh)).await {
            let access = token.access_token.clone();
            sender.tokens.keep(sender, &key, token, asked).await;
            return Ok(access);
        }
    }
    sender.tokens.forget(sender, &key).await;
    let asked = now();
    let token = ask_with(sender, login, api, None)
        .await
        .map_err(|why| format!("OAuth 2.0: no token from {at}: {why}"))?;
    let access = token.access_token.clone();
    sender.tokens.keep(sender, &key, token, asked).await;
    Ok(access)
}

async fn ask_with(
    sender: &Sender,
    login: &OAuthLogin,
    api: &PreparedRequest,
    refresh: Option<&str>,
) -> Result<Token, String> {
    let mut asking = login.token_request_with(api, refresh, now(), &fresh_jti()?)?;
    asking.tls = certificates::tls_for(&sender.sending.certificates, &asking.url);
    let exchange = sender.engine.send(asking).await.map_err(|error| error.to_string())?;
    oauth::read_token(exchange.status, &exchange.body)
}

/// The authorization-code grant, rendered, with a fresh PKCE verifier and
/// state. The desktop listens, opens the browser at [`CodeGrant::authorize_url`],
/// then [`exchange_code`].
pub struct CodeGrant {
    pub login: OAuthLogin,
    /// What the token request is sent as: the API's timeouts, certificate
    /// check, HTTP version, proxy and User-Agent.
    prepared: PreparedRequest,
    verifier: String,
    pub state: String,
    effective_secrets: secrets::SecretValues,
}

impl CodeGrant {
    /// The port the reader set. `0` binds any free port.
    pub fn port(&self) -> u16 {
        self.login.redirect_port
    }

    pub fn is_implicit(&self) -> bool {
        self.login.grant == Grant::Implicit
    }

    /// The browser's URL once `bound` is the port that is listening.
    pub fn authorize_url(&self, bound: u16) -> Result<String, String> {
        oauth::authorize_url(
            &self.login,
            &oauth::redirect_uri(bound),
            &self.state,
            &oauth::code_challenge(&self.verifier),
        )
        .map_err(|error| secrets::mask(&error, &self.effective_secrets))
    }
}

fn random_bytes() -> Result<[u8; 32], String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| format!("OAuth 2.0: no randomness: {error}"))?;
    Ok(bytes)
}

/// Render `request`'s authorization-code sign-in — its templates, as a send
/// would — and the PKCE values the browser dance needs. `Err` says why it
/// cannot start: it is not that grant, a URL is missing, or a template did
/// not render.
pub async fn prepare_code(
    sender: &Sender,
    collection: &CollectionId,
    request: &HttpRequest,
    answers: &Answers,
) -> Result<CodeGrant, String> {
    let sender = sender.for_request(request);
    let outcome = send::prepare_outcome(&sender, collection, request, answers, Unanswered::Stops, None, &[])
        .await
        .map_err(|error| error.to_string())?;
    let prepared = outcome.prepared;
    let effective_secrets = outcome.effective_secrets;
    let Some(login) = prepared.oauth.clone() else {
        return Err("OAuth 2.0: this is not an authorization-code or implicit sign-in".into());
    };
    if !login.grant.uses_browser() {
        return Err("OAuth 2.0: this grant does not open a browser".into());
    }
    if login.authorization_url.trim().is_empty() {
        return Err("OAuth 2.0: there is no authorization URL".into());
    }
    if login.client_id.is_empty() {
        return Err("OAuth 2.0: there is no client id".into());
    }
    if login.grant == Grant::AuthorizationCode && login.token_url.trim().is_empty() {
        return Err("OAuth 2.0: there is no token URL".into());
    }
    // Reject a URL the browser cannot open before anything listens.
    oauth::authorize_url(&login, &oauth::redirect_uri(1), "state", "challenge")
        .map_err(|error| secrets::mask(&error, &effective_secrets))?;
    Ok(CodeGrant {
        login,
        prepared,
        verifier: oauth::code_verifier(&random_bytes()?),
        state: oauth::code_verifier(&random_bytes()?),
        effective_secrets,
    })
}

/// Keeps a token returned directly from the browser (Implicit grant) under the
/// grant's key, as a send would.
pub async fn keep_token(sender: &Sender, grant: &CodeGrant, token: Token) {
    sender.tokens.keep(sender, &grant.login.key(), token, now()).await;
}

/// Exchange `code` from the callback on `bound` and keep the token under
/// the grant's key, as a send would.
pub async fn exchange_code(sender: &Sender, grant: &CodeGrant, bound: u16, code: &str) -> Result<(), String> {
    let redirect = oauth::redirect_uri(bound);
    let jti = fresh_jti()?;
    let mut asking = grant
        .login
        .code_request_with(&grant.prepared, code, &redirect, &grant.verifier, now(), &jti)
        .map_err(|error| secrets::mask(&error, &grant.effective_secrets))?;
    asking.tls = certificates::tls_for(&sender.sending.certificates, &asking.url);
    let exchange = sender
        .engine
        .send(asking)
        .await
        .map_err(|error| secrets::mask(&error.to_string(), &grant.effective_secrets))?;
    let token = oauth::read_token(exchange.status, &exchange.body).map_err(|why| {
        secrets::mask(
            &format!("OAuth 2.0: no token from {}: {why}", grant.login.token_url),
            &grant.effective_secrets,
        )
    })?;
    sender.tokens.keep(sender, &grant.login.key(), token, now()).await;
    Ok(())
}

/// RFC 8628 Device Authorization Grant session after calling `device_authorization_url`.
#[derive(Clone)]
pub struct DeviceGrant {
    pub login: OAuthLogin,
    prepared: PreparedRequest,
    pub response: DeviceCodeResponse,
    effective_secrets: secrets::SecretValues,
}

/// Result of a single RFC 8628 §3.5 token poll request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DevicePollStep {
    Authorized,
    Pending { interval_secs: u64, slowed_down: bool },
}

/// Posts to `device_authorization_url` (RFC 8628 §3.1) and returns the
/// `user_code`, verification URIs, and polling interval for UI display.
pub async fn prepare_device(
    sender: &Sender,
    collection: &CollectionId,
    request: &HttpRequest,
    answers: &Answers,
) -> Result<DeviceGrant, String> {
    let sender = sender.for_request(request);
    let outcome = send::prepare_outcome(&sender, collection, request, answers, Unanswered::Stops, None, &[])
        .await
        .map_err(|error| error.to_string())?;
    let prepared = outcome.prepared;
    let effective_secrets = outcome.effective_secrets;
    let Some(login) = prepared.oauth.clone() else {
        return Err("OAuth 2.0: this is not an OAuth 2.0 request".into());
    };
    if login.grant != Grant::DeviceCode {
        return Err("OAuth 2.0: this is not a device authorization grant".into());
    }
    validate_http_url(&login.device_authorization_url, "device authorization URL")
        .map_err(|error| secrets::mask(&error, &effective_secrets))?;
    validate_http_url(&login.token_url, "token URL").map_err(|error| secrets::mask(&error, &effective_secrets))?;
    if login.client_id.trim().is_empty() {
        return Err("OAuth 2.0: there is no client id".into());
    }
    let jti = fresh_jti()?;
    let mut asking = login
        .device_authorization_request_with(&prepared, now(), &jti)
        .map_err(|error| secrets::mask(&error, &effective_secrets))?;
    asking.tls = certificates::tls_for(&sender.sending.certificates, &asking.url);
    let exchange = sender
        .engine
        .send(asking)
        .await
        .map_err(|error| secrets::mask(&error.to_string(), &effective_secrets))?;
    let response = oauth::read_device_authorization(exchange.status, &exchange.body).map_err(|why| {
        secrets::mask(
            &format!(
                "OAuth 2.0: no device code from {}: {why}",
                login.device_authorization_url
            ),
            &effective_secrets,
        )
    })?;
    Ok(DeviceGrant {
        login,
        prepared,
        response,
        effective_secrets,
    })
}

/// Sends one RFC 8628 §3.5 token poll request, storing the token if authorized.
pub async fn poll_device_once(
    sender: &Sender,
    grant: &DeviceGrant,
    interval_secs: u64,
) -> Result<DevicePollStep, String> {
    let jti = fresh_jti()?;
    let mut asking = grant
        .login
        .device_token_request_with(&grant.prepared, &grant.response.device_code, now(), &jti)
        .map_err(|error| secrets::mask(&error, &grant.effective_secrets))?;
    asking.tls = certificates::tls_for(&sender.sending.certificates, &asking.url);
    let exchange = sender
        .engine
        .send(asking)
        .await
        .map_err(|error| secrets::mask(&error.to_string(), &grant.effective_secrets))?;
    match oauth::read_device_poll(exchange.status, &exchange.body) {
        DevicePoll::Token(token) => {
            sender.tokens.keep(sender, &grant.login.key(), token, now()).await;
            Ok(DevicePollStep::Authorized)
        }
        DevicePoll::Pending => Ok(DevicePollStep::Pending {
            interval_secs,
            slowed_down: false,
        }),
        DevicePoll::SlowDown => Ok(DevicePollStep::Pending {
            interval_secs: interval_secs.saturating_add(5),
            slowed_down: true,
        }),
        DevicePoll::Expired => Err("OAuth 2.0: the device code has expired".into()),
        DevicePoll::Denied => Err("OAuth 2.0: access was denied".into()),
        DevicePoll::Failed(why) => Err(secrets::mask(
            &format!("OAuth 2.0: no token from {}: {why}", grant.login.token_url),
            &grant.effective_secrets,
        )),
    }
}

/// Polls `token_url` per RFC 8628 §3.5 until authorized, denied, or expired,
/// waiting via `wait` between attempts (adding 5s on `slow_down`).
pub async fn poll_device<F, Fut>(sender: &Sender, grant: &DeviceGrant, wait: F) -> Result<(), String>
where
    F: Fn(Duration) -> Fut,
    Fut: Future<Output = ()>,
{
    let mut interval_secs = grant.response.interval.max(1);
    let max_wait = Duration::from_secs(grant.response.expires_in.max(1));
    let started = Instant::now();
    loop {
        let elapsed = started.elapsed();
        if elapsed >= max_wait {
            return Err("OAuth 2.0: the device code has expired".into());
        }
        wait(Duration::from_secs(interval_secs).min(max_wait - elapsed)).await;
        match poll_device_once(sender, grant, interval_secs).await? {
            DevicePollStep::Authorized => return Ok(()),
            DevicePollStep::Pending {
                interval_secs: next, ..
            } => interval_secs = next,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_core::auth::Auth;
    use cyberapi_core::jwt_bearer::JwtAlgorithm;
    use cyberapi_core::model::HttpMethod;
    use cyberapi_core::oauth::{ClientAuth, OAuth2};
    use cyberapi_core::prefs::{SendPrefs, Timeouts};
    use cyberapi_core::response::Exchange;
    use cyberapi_core::template::{NoEnv, NoFiles, NoOp};
    use cyberapi_http::{HttpEngine, SendFuture};
    use cyberapi_store::{MemoryStore, NewCollection};
    use std::collections::{HashMap, VecDeque};
    use std::sync::{Arc, Mutex};

    const ED25519_PRIVATE_PEM: &str = "-----BEGIN PRIVATE KEY-----\n\
MC4CAQAwBQYDK2VwBCIEILHRdNnFQ5u89TSgCH8PNXpTBXV6TV9jEm5Pr67BZY+S\n\
-----END PRIVATE KEY-----";

    struct ScriptedEngine {
        replies: Mutex<VecDeque<Exchange>>,
        seen: Mutex<Vec<PreparedRequest>>,
    }

    impl ScriptedEngine {
        fn with_replies(replies: Vec<(u16, Vec<u8>)>) -> Arc<Self> {
            Arc::new(Self {
                replies: Mutex::new(
                    replies
                        .into_iter()
                        .map(|(status, body)| Exchange {
                            body_size: body.len() as u64,
                            status,
                            body,
                            ..Default::default()
                        })
                        .collect(),
                ),
                seen: Mutex::new(Vec::new()),
            })
        }
    }

    impl HttpEngine for ScriptedEngine {
        fn send(&self, request: PreparedRequest) -> SendFuture {
            self.seen.lock().expect("seen").push(request);
            let reply = self
                .replies
                .lock()
                .expect("replies")
                .pop_front()
                .expect("scripted reply");
            Box::pin(async move { Ok(reply) })
        }
    }

    async fn test_sender(engine: Arc<dyn HttpEngine>) -> (Sender, CollectionId) {
        let storage = MemoryStore::new().storage();
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "OAuth".into(),
                ..Default::default()
            })
            .await
            .expect("collection");
        let sender = Sender {
            storage,
            engine,
            files: Arc::new(NoFiles("no files")),
            env: Arc::new(NoEnv("no env")),
            op: Arc::new(NoOp("no op")),
            user_agent: "CyberAPI/test".into(),
            timeouts: Timeouts::default(),
            sending: SendPrefs::default(),
            inherited: Default::default(),
            environment: None,
            tokens: Default::default(),
            secrets: Default::default(),
            runtime: Vec::new(),
            cookie_scope: Default::default(),
            scripts: Default::default(),
        };
        (sender, collection.id)
    }

    #[test]
    fn device_code_flow_handles_pending_slow_down_private_key_jwt_and_refresh() {
        let engine = ScriptedEngine::with_replies(vec![
            (
                200,
                br#"{"device_code":"dev-1","user_code":"WXYZ-1234","verification_uri":"https://id.test/dev","expires_in":120,"interval":2}"#.to_vec(),
            ),
            (400, br#"{"error":"authorization_pending"}"#.to_vec()),
            (400, br#"{"error":"slow_down"}"#.to_vec()),
            (
                200,
                br#"{"access_token":"tok-dev-1","expires_in":3600,"refresh_token":"ref-1"}"#.to_vec(),
            ),
            // Subsequent sign() uses cached access_token cleanly.
            // Refresh call test with sign(&mut req, true):
            (
                200,
                br#"{"access_token":"tok-dev-2","expires_in":3600,"refresh_token":"ref-2"}"#.to_vec(),
            ),
        ]);
        pollster::block_on(async {
            let (sender, collection) = test_sender(engine.clone()).await;
            let req = HttpRequest {
                method: HttpMethod::Get,
                uri: "https://api.test/me".into(),
                auth: Auth::from(OAuth2 {
                    grant: Grant::DeviceCode,
                    device_authorization_url: "https://id.test/device/code".into(),
                    token_url: "https://id.test/token".into(),
                    client_id: "device-app".into(),
                    client_auth: ClientAuth::PrivateKeyJwt,
                    client_assertion_alg: JwtAlgorithm::EdDSA,
                    client_private_key: ED25519_PRIVATE_PEM.into(),
                    client_key_id: "ed-k1".into(),
                    scope: "openid".into(),
                    ..Default::default()
                }),
                ..Default::default()
            };

            let grant = prepare_device(&sender, &collection, &req, &Answers::default())
                .await
                .expect("prepare_device");
            assert_eq!(grant.response.user_code, "WXYZ-1234");

            let waited = Arc::new(Mutex::new(Vec::<Duration>::new()));
            let waited_log = waited.clone();
            poll_device(&sender, &grant, move |d| {
                waited_log.lock().expect("waited").push(d);
                futures::future::ready(())
            })
            .await
            .expect("poll_device authorized");

            let waits = waited.lock().expect("waits").clone();
            assert_eq!(
                waits,
                vec![Duration::from_secs(2), Duration::from_secs(2), Duration::from_secs(7)],
                "slow_down must increase subsequent interval by +5s"
            );

            let (mut prepared, _) = send::prepare(
                &sender,
                &collection,
                &req,
                &Answers::default(),
                Unanswered::Stops,
                None,
                &[],
            )
            .await
            .expect("prepare");
            assert_eq!(sign(&sender, &mut prepared, false).await, Ok(Signed::Kept));
            assert_eq!(prepared.header("authorization"), Some("Bearer tok-dev-1"));

            assert_eq!(sign(&sender, &mut prepared, true).await, Ok(Signed::Asked));
            assert_eq!(prepared.header("authorization"), Some("Bearer tok-dev-2"));

            // Every outbound token/device request carried a unique fresh client_assertion JWT.
            let seen = engine.seen.lock().expect("seen");
            assert_eq!(seen.len(), 5);
            let mut assertions = Vec::new();
            for call in seen.iter() {
                let pairs: HashMap<String, String> = url::form_urlencoded::parse(&call.body).into_owned().collect();
                assert_eq!(
                    pairs.get("client_assertion_type").map(String::as_str),
                    Some(oauth::JWT_CLIENT_ASSERTION_TYPE)
                );
                assertions.push(pairs.get("client_assertion").expect("assertion").clone());
            }
            let unique: std::collections::HashSet<&String> = assertions.iter().collect();
            assert_eq!(unique.len(), 5, "each request must sign a fresh jti");
        });
    }

    #[test]
    fn device_code_without_saved_token_refuses_headless_sign_and_handles_denied() {
        let engine = ScriptedEngine::with_replies(vec![
            (
                200,
                br#"{"device_code":"d2","user_code":"AAAA-BBBB","verification_uri":"https://id.test/dev","expires_in":60,"interval":1}"#.to_vec(),
            ),
            (400, br#"{"error":"access_denied"}"#.to_vec()),
        ]);
        pollster::block_on(async {
            let (sender, collection) = test_sender(engine).await;
            let req = HttpRequest {
                method: HttpMethod::Get,
                uri: "https://api.test/me".into(),
                auth: Auth::from(OAuth2 {
                    grant: Grant::DeviceCode,
                    device_authorization_url: "https://id.test/device/code".into(),
                    token_url: "https://id.test/token".into(),
                    client_id: "cli".into(),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let (mut prepared, _) = send::prepare(
                &sender,
                &collection,
                &req,
                &Answers::default(),
                Unanswered::Stops,
                None,
                &[],
            )
            .await
            .expect("prepare");
            let err = sign(&sender, &mut prepared, false)
                .await
                .expect_err("headless device_code must refuse without polling");
            assert!(err.contains("device code"), "{err}");

            let grant = prepare_device(&sender, &collection, &req, &Answers::default())
                .await
                .expect("prepare_device");
            let denied = poll_device(&sender, &grant, |_| futures::future::ready(()))
                .await
                .expect_err("access_denied");
            assert!(denied.contains("denied"), "{denied}");
        });
    }
}
