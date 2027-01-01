//! Sending an API's request (M5): gather what its template functions need,
//! prepare it, send it, and keep the answer in the API's history (F5.8).
//!
//! A request that cannot be prepared — a file that does not read, a URL that
//! is not one — is refused before anything goes out, and nothing is kept
//! (F5.7). A request that went out and failed is kept like any other answer,
//! with the reason as its error.
//!
//! When the reader follows redirects (F14.8), each hop is a request of its
//! own (`cyberapi_core::redirect`): its cookies are kept, the next one gets
//! the jar's for where it goes, and the last answer is the one kept, with
//! the address it came from and the time of every hop.
//!
//! A gRPC call (`cyberapi_core::grpc`) follows no redirect; its reply is
//! kept read as JSON, and its trailers after the headers. [`reflect`] asks a
//! server for the definitions its calls are encoded with.

use crate::oauth::{self, Tokens};
use crate::send_flow::{
    BuildResponseArgs, PostPhaseRunArgs, PrereqCtx, answer_digest, build_http_response, execute_http_exchange,
    finish_response, gather_inputs, prepare_pre_phase,
};
pub(crate) use crate::send_flow::{add_cookies, draw_seed, keep_cookies, kept, now};
use crate::send_scripts::{
    self, PreScriptFailure, ResolveSharedArgs, ScriptEngine, SendInnerOptions, SendMeta, SendOptions, SendOutcome,
    load_variables, merge_variables, resolve_variables, runtime_from_pairs,
};
use cyberapi_core::certificates;
use cyberapi_core::code::CodeTarget;
use cyberapi_core::cookie::CookieScope;
use cyberapi_core::graphql::GraphQlBody;
use cyberapi_core::graphql_schema::{INTROSPECTION_QUERY, Schema};
use cyberapi_core::grpc::{Definitions, GrpcBody, GrpcStatus, reflection};
use cyberapi_core::inherit::Inherited;
use cyberapi_core::model::{ContentType, Environment, HttpMethod, HttpRequest, Variable};
use cyberapi_core::prefs::{SendPrefs, Timeouts};
use cyberapi_core::redirect::{self, MAX_REDIRECTS};
use cyberapi_core::response::HttpResponse;
use cyberapi_core::secrets::{self, SecretValues};
use cyberapi_core::send::{self, PrepareError, PreparedRequest};
use cyberapi_core::template::{Answers, Draws, EnvReader, FileReader, Inputs, OpReader};
use cyberapi_core::{CollectionId, ItemId};
use cyberapi_http::{HttpEngine, Watch};
use cyberapi_store::{Storage, StoreError};
use snafu::Snafu;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use web_time::{SystemTime, UNIX_EPOCH};

/// Why nothing was sent.
#[derive(Debug, Snafu, PartialEq, Eq)]
pub enum SendFailure {
    #[snafu(display("{source}"))]
    Prepare { source: PrepareError },
    /// The project's variables or the responses its functions read could
    /// not be loaded.
    #[snafu(display("{source}"))]
    Store { source: StoreError },
    /// D1: a `prompt` nothing was typed for — an AI assistant's send, which
    /// no one is asked — and the request does not go with a stand-in.
    #[snafu(display("it asks for {} as it is sent, and nothing was typed for it", labels.join(", ")))]
    Unanswered { labels: Vec<String> },
    /// E1: a WebSocket API is connected to (`crate::socket`), not sent: a
    /// run, the command line and an AI assistant pass it by.
    #[snafu(display("a WebSocket API is connected to in the desktop app, not sent"))]
    WebSocket,
    /// E3: a GraphQL subscription whose address is `ws` or `wss` is
    /// connected to (`crate::graphql_ws`), not sent.
    #[snafu(display("a GraphQL subscription over WebSocket is connected to in the desktop app, not sent"))]
    GraphQlSocket,
    /// E2: a gRPC call that streams from the client is connected to
    /// (`crate::grpc_stream`), not sent. A run, the command line and an
    /// assistant pass it by.
    #[snafu(display("a gRPC call that streams from the client is connected to in the desktop app, not sent"))]
    GrpcStream,
    /// A5: a pre-request script threw an error, timed out, or hit sandbox limits.
    #[snafu(display("{failure}"))]
    PreScript { failure: Box<PreScriptFailure> },
}

/// What a `prompt` nothing was typed for does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unanswered {
    /// Nothing goes out.
    Stops,
    /// Its start, or else its label, stands: in the request's code.
    Stands,
}

/// What sending needs besides the request: where to send it from, and the
/// reader's settings.
#[derive(Clone)]
pub struct Sender {
    pub storage: Storage,
    pub engine: Arc<dyn HttpEngine>,
    /// For `readFile` and multipart files; the browser build has none.
    pub files: Arc<dyn FileReader + Send + Sync>,
    /// For `env` (D2): the desktop's variables; a page and the bridge have
    /// none.
    pub env: Arc<dyn EnvReader + Send + Sync>,
    /// For `op` (R10): desktop and CLI read 1Password CLI; web, bridge, and
    /// MCP pass `NoOp`.
    pub op: Arc<dyn OpReader + Send + Sync>,
    pub user_agent: String,
    pub timeouts: Timeouts,
    pub sending: SendPrefs,
    /// What the API sent takes from its folders and its project (#66). The
    /// caller fills it from the tree it holds (`inherit::inherited`):
    /// reading the tree here for every send would cost the page a trip to
    /// the bridge.
    pub inherited: Inherited,
    /// The named environment it is sent in (#61), the reader's: its
    /// variables stand in for the shared ones of the same name. The caller
    /// fills it, as `inherited`.
    pub environment: Option<Environment>,
    /// C4: the OAuth tokens had so far, shared by every send of the app
    /// (or of the run, the call) that holds them.
    pub tokens: Arc<Tokens>,
    /// D3: the reader's values of the project's secret variables, filled
    /// in as it is sent and masked in what the history keeps. The caller
    /// fills it, as `inherited`.
    pub secrets: SecretValues,
    /// M2: session-level runtime variables extracted from responses in this
    /// project (below a run's pass values, above path/folder/env/shared).
    /// Never persisted or synced.
    pub runtime: cyberapi_core::run::Values,
    /// R19: which cookie jar (`Shared` or `Project(id)`) this send reads and writes.
    pub cookie_scope: CookieScope,
    /// A5: isolated JS runner for pre-request and post-response scripts.
    pub scripts: ScriptEngine,
}

impl Sender {
    pub(crate) fn effective_host_mappings(
        &self,
    ) -> (std::borrow::Cow<'_, Inherited>, &[cyberapi_core::host_map::HostMapping]) {
        if self.engine.supports_host_mappings() {
            (std::borrow::Cow::Borrowed(&self.inherited), &self.sending.host_mappings)
        } else if self.inherited.host_mappings.is_empty() {
            (std::borrow::Cow::Borrowed(&self.inherited), &[])
        } else {
            let mut inherited = self.inherited.clone();
            inherited.host_mappings.clear();
            (std::borrow::Cow::Owned(inherited), &[])
        }
    }

    /// The sender of `request`: its own sending settings in place of the
    /// settings' where it has them (#71). Every way a request goes out
    /// starts here.
    pub fn for_request(&self, request: &HttpRequest) -> Self {
        Self {
            timeouts: request.settings.timeouts_over(self.timeouts),
            sending: request.settings.sending_over(&self.sending),
            ..self.clone()
        }
    }
}

/// A boundary no body will contain by chance: the time and a counter.
pub(crate) fn boundary() -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_nanos())
        .unwrap_or_default();
    format!(
        "----CyberAPIBoundary{nanos:x}{:x}",
        COUNT.fetch_add(1, Ordering::Relaxed)
    )
}

/// Sends `request` — the API's, as the editor holds it — and keeps the
/// answer. `answers` are the reader's to the `openFile` and the `prompt`s
/// the request needs (`cyberapi_core::send::needs` says so), asked for
/// beforehand: a prompt not answered stops it.
pub async fn send(
    sender: Sender,
    collection: CollectionId,
    api: ItemId,
    request: HttpRequest,
    answers: Answers,
) -> Result<HttpResponse, SendFailure> {
    send_watched(sender, collection, api, request, answers, None).await
}

/// As [`send`]; an answer that is an event stream is told to `watch` as it
/// comes (`HttpEngine::send_watched`), and kept with how it came once it
/// ends or is stopped.
pub async fn send_watched(
    sender: Sender,
    collection: CollectionId,
    api: ItemId,
    request: HttpRequest,
    answers: Answers,
    watch: Option<Watch>,
) -> Result<HttpResponse, SendFailure> {
    send_with(sender, collection, api, request, answers, watch, &[]).await
}

/// As [`send_watched`]; a run's `values` (`A3`) stand in for variables of the same names.
pub(crate) async fn send_with(
    sender: Sender,
    collection: CollectionId,
    api: ItemId,
    request: HttpRequest,
    answers: Answers,
    watch: Option<Watch>,
    values: &[(String, String)],
) -> Result<HttpResponse, SendFailure> {
    send_detailed(
        sender,
        collection,
        api,
        request,
        SendOptions {
            answers,
            watch,
            values,
            ..Default::default()
        },
    )
    .await
    .map(|outcome| outcome.response)
}

/// Executes a full send lifecycle (pre-request scripts -> prepare -> HTTP/hops ->
/// extractions -> post-response scripts -> history) and returns the response
/// alongside extraction and runtime state deltas (`A5`).
pub async fn send_detailed(
    sender: Sender,
    collection: CollectionId,
    api: ItemId,
    request: HttpRequest,
    options: SendOptions<'_>,
) -> Result<SendOutcome, SendFailure> {
    send_detailed_inner(
        sender,
        collection,
        api,
        request,
        SendInnerOptions {
            options,
            pooled: false,
            ..Default::default()
        },
    )
    .await
}

pub(crate) async fn send_detailed_inner(
    sender: Sender,
    collection: CollectionId,
    api: ItemId,
    request: HttpRequest,
    inner: SendInnerOptions<'_>,
) -> Result<SendOutcome, SendFailure> {
    let options = inner.options;
    let pooled = inner.pooled;
    let mut prereq_visited = inner.prereq_visited;
    prereq_visited.insert(api.clone());
    let prereq_depth = inner.prereq_depth;
    if request.method == HttpMethod::WebSocket {
        return Err(SendFailure::WebSocket);
    }
    // E2: a client or bidirectional stream is opened by the desktop, one
    // message at a time. A run, the command line and an assistant are told so.
    if request.method == HttpMethod::Grpc && GrpcBody::read(&request.body).client_streams() {
        return Err(SendFailure::GrpcStream);
    }
    let effective_sender = sender.for_request(&request);
    let base_vars = match options.raw_variables {
        Some(raw) => resolve_variables(raw, &effective_sender),
        None => load_variables(&effective_sender, &collection).await?,
    };
    let initial_runtime = runtime_from_pairs(&effective_sender.runtime);
    let pre = prepare_pre_phase(
        effective_sender,
        &api,
        &options.meta,
        &request,
        &base_vars,
        options.values,
        &initial_runtime,
    )
    .await?;
    let mut effective_sender = pre.sender;
    let mut effective_request = pre.request;
    let mut working_runtime = pre.working_runtime;
    let prepared_outcome = prepare_detailed_outcome(DetailedPrepareArgs {
        sender: &sender,
        effective_sender: &effective_sender,
        collection: &collection,
        api: &api,
        effective_request: &effective_request,
        options: &options,
        base_vars: &base_vars,
        removed_headers: &pre.draft.removed_inherited_headers,
        pre_logs: &pre.logs,
        prereq_visited: &prereq_visited,
        prereq_depth,
        pooled,
    })
    .await?;
    if let Some(rt) = prepared_outcome.updated_runtime {
        working_runtime = rt;
        effective_sender.runtime = working_runtime.to_pairs();
    }
    let (mut prepared, globals, template_logs, effective_secrets, host_inputs) = (
        prepared_outcome.prepared,
        prepared_outcome.globals,
        prepared_outcome.template_logs,
        prepared_outcome.effective_secrets,
        prepared_outcome.host_inputs,
    );
    // E3: a subscription whose address is a WebSocket is opened by the
    // desktop, not sent from here. A run, the command line and an assistant
    // are told so.
    if effective_request.content_type == ContentType::GraphQl && cyberapi_core::graphql_ws::is_socket_url(&prepared.url)
    {
        return Err(SendFailure::GraphQlSocket);
    }
    let response = execute_and_build_response(ExecuteBuildArgs {
        effective_sender: &effective_sender,
        collection: &collection,
        api: &api,
        stored_request: &request,
        effective_request: &effective_request,
        prepared: &mut prepared,
        globals: &globals,
        effective_secrets: &effective_secrets,
        host_inputs: &host_inputs,
        watch: options.watch.as_ref(),
        pooled,
        pre_logs: pre.logs,
        template_logs,
        pre_tests: pre.tests,
    })
    .await?;
    let (response, extracted, working_runtime) = finish_response(
        PostPhaseRunArgs {
            sender: effective_sender,
            api: &api,
            meta: &options.meta,
            stored_request: &request,
            effective_request: &mut effective_request,
            draft: pre.draft,
            base_vars: &base_vars,
            working_runtime,
            row_vars: options.values,
            effective_secrets,
        },
        response,
    )
    .await;
    let runtime_changed = working_runtime != initial_runtime;
    Ok(SendOutcome {
        response,
        extracted,
        runtime: working_runtime,
        runtime_changed,
    })
}

struct DetailedPrepareArgs<'a> {
    sender: &'a Sender,
    effective_sender: &'a Sender,
    collection: &'a CollectionId,
    api: &'a ItemId,
    effective_request: &'a HttpRequest,
    options: &'a SendOptions<'a>,
    base_vars: &'a [Variable],
    removed_headers: &'a [String],
    pre_logs: &'a [cyberapi_core::script::ScriptLogEntry],
    prereq_visited: &'a std::collections::HashSet<ItemId>,
    prereq_depth: u8,
    pooled: bool,
}

async fn prepare_detailed_outcome(args: DetailedPrepareArgs<'_>) -> Result<PreparedOutcome, SendFailure> {
    match prepare_with_overrides(
        args.effective_sender,
        args.collection,
        args.effective_request,
        &args.options.answers,
        Unanswered::Stops,
        PrepareOverrides {
            grpc_call: None,
            base_vars: Some(args.base_vars),
            values: args.options.values,
            removed_headers: args.removed_headers,
            api: Some(args.api),
            meta: Some(&args.options.meta),
            base_sender: Some(args.sender),
            prereq_visited: Some(args.prereq_visited),
            prereq_depth: args.prereq_depth,
            pooled: args.pooled,
        },
    )
    .await
    {
        Ok(outcome) => Ok(outcome),
        Err(SendFailure::PreScript { mut failure }) if !args.pre_logs.is_empty() => {
            let mut combined = args.pre_logs.to_vec();
            combined.extend(failure.logs);
            failure.logs = combined;
            Err(SendFailure::PreScript { failure })
        }
        Err(err) => Err(err),
    }
}

struct ExecuteBuildArgs<'a> {
    effective_sender: &'a Sender,
    collection: &'a CollectionId,
    api: &'a ItemId,
    stored_request: &'a HttpRequest,
    effective_request: &'a HttpRequest,
    prepared: &'a mut PreparedRequest,
    globals: &'a [String],
    effective_secrets: &'a SecretValues,
    host_inputs: &'a Inputs,
    watch: Option<&'a Watch>,
    pooled: bool,
    pre_logs: Vec<cyberapi_core::script::ScriptLogEntry>,
    template_logs: Vec<cyberapi_core::script::ScriptLogEntry>,
    pre_tests: Vec<cyberapi_core::script::ScriptTestResult>,
}

async fn execute_and_build_response(args: ExecuteBuildArgs<'_>) -> Result<HttpResponse, SendFailure> {
    let ExecuteBuildArgs {
        effective_sender,
        collection,
        api,
        stored_request,
        effective_request,
        prepared,
        globals,
        effective_secrets,
        host_inputs,
        watch,
        pooled,
        pre_logs,
        template_logs,
        pre_tests,
    } = args;
    let grpc = (effective_request.method == HttpMethod::Grpc).then(|| GrpcBody::read(&effective_request.body));
    let exchange_run = execute_http_exchange(
        effective_sender,
        prepared,
        watch,
        grpc.is_none(),
        pooled,
        Some((host_inputs, effective_secrets)),
    )
    .await?;
    let mut response = build_http_response(
        BuildResponseArgs {
            sender: effective_sender,
            collection,
            api,
            stored_request: stored_request.clone(),
            effective_request,
            globals,
            grpc: grpc.as_ref(),
            secrets: effective_secrets,
        },
        exchange_run,
    );
    response.script_logs = pre_logs;
    response.script_logs.extend(template_logs);
    response.script_tests = pre_tests;
    Ok(response)
}

/// A GraphQL endpoint's schema, asked of it with the introspection query:
/// the request as it is — its URL, headers, auth, the jar's cookies — with
/// that query in place of its body, as a POST. Nothing goes into the
/// history; a redirect is not followed. `answers` are what the reader typed
/// for its `prompt`s when it was last sent. `Err` says why there is none.
pub async fn introspect(
    sender: Sender,
    collection: CollectionId,
    request: HttpRequest,
    answers: Answers,
) -> Result<Schema, String> {
    let sender = sender.for_request(&request);
    let asking = HttpRequest {
        method: HttpMethod::Post,
        content_type: ContentType::GraphQl,
        body: GraphQlBody {
            query: INTROSPECTION_QUERY.into(),
            ..Default::default()
        }
        .to_body(),
        ..request
    };
    let outcome = prepare_outcome(&sender, &collection, &asking, &answers, Unanswered::Stops, None, &[])
        .await
        .map_err(|failure| failure.to_string())?;
    let mut prepared = outcome.prepared;
    let effective_secrets = outcome.effective_secrets;
    if prepared.header("cookie").is_none() {
        add_cookies(&sender, &mut prepared)
            .await
            .map_err(|failure| secrets::mask(&failure.to_string(), &effective_secrets))?;
    }
    oauth::sign(&sender, &mut prepared, false)
        .await
        .map_err(|error| secrets::mask(&error, &effective_secrets))?;
    let mut exchange = sender
        .engine
        .send(prepared.clone())
        .await
        .map_err(|error| secrets::mask(&error.to_string(), &effective_secrets))?;
    if let Some(Ok(signed)) = answer_digest(&prepared, &exchange) {
        exchange = sender
            .engine
            .send(signed)
            .await
            .map_err(|error| secrets::mask(&error.to_string(), &effective_secrets))?;
    }
    match Schema::from_introspection(&exchange.body) {
        Ok(schema) => Ok(schema),
        Err(why) if !(200..300).contains(&exchange.status) => Err(secrets::mask(
            &format!("{} ({why})", exchange.status),
            &effective_secrets,
        )),
        Err(why) => Err(secrets::mask(&why, &effective_secrets)),
    }
}

/// B3: what `url` answers to a GET, as text, for an import: with the
/// settings' timeouts, certificate check and proxy, redirects followed
/// whatever the settings say, no cookies, nothing kept. `Err` says why there
/// is none: no address, a failure, an answer that is no 2xx, or one too big
/// to read whole.
pub async fn fetch_text(sender: Sender, url: String) -> Result<String, String> {
    let url = url.trim().to_string();
    if !matches!(url::Url::parse(&url), Ok(parsed) if matches!(parsed.scheme(), "http" | "https")) {
        return Err(format!("{url} is no http or https address"));
    }
    let mut prepared = PreparedRequest {
        method: HttpMethod::Get,
        url,
        headers: vec![
            ("User-Agent".into(), sender.user_agent.clone()),
            ("Accept".into(), "*/*".into()),
        ],
        timeouts: sender.timeouts.effective(),
        accept_invalid_certs: sender.sending.accept_invalid_certs,
        http_version: sender.sending.http_version,
        proxy: sender.sending.proxy.clone(),
        ..Default::default()
    };
    for _ in 0..=MAX_REDIRECTS {
        prepared.tls = certificates::tls_for(&sender.sending.certificates, &prepared.url);
        let exchange = sender
            .engine
            .send(prepared.clone())
            .await
            .map_err(|error| error.to_string())?;
        if let Some(next) = redirect::next(&prepared, exchange.status, &exchange.headers) {
            prepared = next;
            continue;
        }
        if !(200..300).contains(&exchange.status) {
            return Err(format!("{} answered {}", prepared.url, exchange.status));
        }
        if exchange.truncated {
            return Err(format!("{} is larger than can be read", prepared.url));
        }
        return Ok(String::from_utf8_lossy(&exchange.body).into_owned());
    }
    Err(format!("stopped after {MAX_REDIRECTS} redirects"))
}

/// F7.8 / #69: `request` as code — a cURL command, or the code of
/// another client — prepared as sending would prepare it. An `openFile` in
/// it is not asked: its parameter stands. A `prompt` takes what was typed
/// for it last (`answers`), or else its start or its label stands.
pub async fn code(
    sender: Sender,
    collection: CollectionId,
    request: HttpRequest,
    answers: Answers,
    target: CodeTarget,
) -> Result<String, SendFailure> {
    let sender = sender.for_request(&request);
    let (mut prepared, _) = prepare(&sender, &collection, &request, &answers, Unanswered::Stands, None, &[]).await?;
    if prepared.header("cookie").is_none() {
        add_cookies(&sender, &mut prepared).await?;
    }
    // C4: no token is asked for to write code.
    oauth::sign_kept(&sender, &mut prepared).await;
    Ok(cyberapi_core::code::code(
        target,
        &prepared,
        &request,
        sender.sending.follow_redirects,
    ))
}

/// Why reflection at one path gave no definitions.
enum Unreflected {
    /// The server has no reflection service there: the older path may.
    Absent(String),
    Failed(String),
}

/// A gRPC server's definitions, asked of its reflection service with the
/// request's address and metadata: version 1, or `v1alpha` where the
/// server has only that. Nothing goes into the history. `answers` are what
/// the reader typed for its `prompt`s when it was last sent. `Err` says why
/// there are none.
pub async fn reflect(
    sender: Sender,
    collection: CollectionId,
    request: HttpRequest,
    answers: Answers,
) -> Result<Definitions, String> {
    let sender = sender.for_request(&request);
    let mut absent = String::new();
    for path in reflection::PATHS {
        match reflect_at(&sender, &collection, &request, &answers, path).await {
            Ok(definitions) => return Ok(definitions),
            Err(Unreflected::Absent(why)) => absent = why,
            Err(Unreflected::Failed(why)) => return Err(why),
        }
    }
    Err(format!("the server offers no reflection: {absent}"))
}

async fn reflect_at(
    sender: &Sender,
    collection: &CollectionId,
    request: &HttpRequest,
    answers: &Answers,
    path: &str,
) -> Result<Definitions, Unreflected> {
    let services = ask_reflection(sender, collection, request, answers, path, reflection::list_services())
        .await?
        .into_iter()
        .flat_map(|reply| match reply {
            reflection::Reply::Services(names) => names,
            _ => Vec::new(),
        })
        .collect();
    let services = reflection::wanted(services);
    let mut collected = reflection::Collected::default();
    let mut body = reflection::files_containing(&services);
    // A server that answers with a file alone is asked for what it
    // imports, a few rounds at most.
    for _ in 0..4 {
        if body.is_empty() {
            break;
        }
        for reply in ask_reflection(sender, collection, request, answers, path, body).await? {
            match reply {
                reflection::Reply::Files(files) => {
                    for file in files {
                        collected.add(&file).map_err(Unreflected::Failed)?;
                    }
                }
                reflection::Reply::Error(why) => return Err(Unreflected::Failed(why)),
                reflection::Reply::Services(_) => {}
            }
        }
        body = reflection::files_named(&collected.missing());
    }
    collected.definitions().map_err(Unreflected::Failed)
}

/// One reflection call: the answers in its reply.
async fn ask_reflection(
    sender: &Sender,
    collection: &CollectionId,
    request: &HttpRequest,
    answers: &Answers,
    path: &str,
    body: Vec<u8>,
) -> Result<Vec<reflection::Reply>, Unreflected> {
    let outcome = prepare_outcome(
        sender,
        collection,
        request,
        answers,
        Unanswered::Stops,
        Some((path, body)),
        &[],
    )
    .await
    .map_err(|failure| Unreflected::Failed(failure.to_string()))?;
    let mut prepared = outcome.prepared;
    let effective_secrets = outcome.effective_secrets;
    let failed = |why: String| Unreflected::Failed(secrets::mask(&why, &effective_secrets));
    if prepared.header("cookie").is_none() {
        add_cookies(sender, &mut prepared)
            .await
            .map_err(|failure| failed(failure.to_string()))?;
    }
    oauth::sign(sender, &mut prepared, false).await.map_err(&failed)?;
    let exchange = sender
        .engine
        .send(prepared)
        .await
        .map_err(|error| failed(error.to_string()))?;
    let mut headers = exchange.headers;
    headers.extend(exchange.trailers);
    match GrpcStatus::read(&headers) {
        // UNIMPLEMENTED: no such service.
        Some(status) if status.code == 12 => Err(Unreflected::Absent(secrets::mask(
            &format!("{} {}", status.name(), status.message),
            &effective_secrets,
        ))),
        Some(status) if !status.is_ok() => Err(failed(format!("{} {}", status.name(), status.message))),
        None if exchange.status != 200 => Err(failed(format!("HTTP {}", exchange.status))),
        _ => reflection::read(&exchange.body).map_err(&failed),
    }
}

#[derive(Default)]
struct PrepareOverrides<'a> {
    grpc_call: Option<(&'a str, Vec<u8>)>,
    base_vars: Option<&'a [Variable]>,
    values: &'a [(String, String)],
    removed_headers: &'a [String],
    api: Option<&'a ItemId>,
    meta: Option<&'a SendMeta>,
    base_sender: Option<&'a Sender>,
    prereq_visited: Option<&'a std::collections::HashSet<ItemId>>,
    prereq_depth: u8,
    pooled: bool,
}

pub(crate) struct PreparedOutcome {
    pub prepared: PreparedRequest,
    pub globals: Vec<String>,
    pub template_logs: Vec<cyberapi_core::script::ScriptLogEntry>,
    pub effective_secrets: SecretValues,
    pub updated_runtime: Option<cyberapi_core::script::RuntimeValues>,
    pub host_inputs: Inputs,
}

/// Everything before the engine but the cookies: the variables, the
/// responses the template functions read, then
/// `cyberapi_core::send::prepare` — or, given a path and its body, the gRPC
/// call of that path at the request's address (`send::grpc_call`).
pub(crate) async fn prepare(
    sender: &Sender,
    collection: &CollectionId,
    request: &HttpRequest,
    answers: &Answers,
    unanswered: Unanswered,
    grpc_call: Option<(&str, Vec<u8>)>,
    values: &[(String, String)],
) -> Result<(PreparedRequest, Vec<String>), SendFailure> {
    let outcome = prepare_outcome(sender, collection, request, answers, unanswered, grpc_call, values).await?;
    Ok((outcome.prepared, outcome.globals))
}

pub(crate) async fn prepare_outcome(
    sender: &Sender,
    collection: &CollectionId,
    request: &HttpRequest,
    answers: &Answers,
    unanswered: Unanswered,
    grpc_call: Option<(&str, Vec<u8>)>,
    values: &[(String, String)],
) -> Result<PreparedOutcome, SendFailure> {
    prepare_with_overrides(
        sender,
        collection,
        request,
        answers,
        unanswered,
        PrepareOverrides {
            grpc_call,
            base_vars: None,
            values,
            removed_headers: &[],
            api: None,
            meta: None,
            ..Default::default()
        },
    )
    .await
}

async fn prepare_with_overrides(
    sender: &Sender,
    collection: &CollectionId,
    request: &HttpRequest,
    answers: &Answers,
    unanswered: Unanswered,
    overrides: PrepareOverrides<'_>,
) -> Result<PreparedOutcome, SendFailure> {
    let loaded;
    let base_vars = match overrides.base_vars {
        Some(vars) => vars,
        None => {
            loaded = load_variables(sender, collection).await?;
            &loaded
        }
    };
    let variables = merge_variables(
        base_vars,
        &sender.inherited,
        &request.variables,
        &sender.runtime,
        overrides.values,
        overrides.removed_headers,
    );
    let prereq_ctx = (unanswered == Unanswered::Stops).then(|| PrereqCtx {
        base_sender: overrides.base_sender.unwrap_or(sender),
        visited: overrides.prereq_visited,
        depth: overrides.prereq_depth,
        pooled: overrides.pooled,
    });
    let (mut inputs, effective_secrets, _, updated_runtime) =
        gather_inputs(sender, collection, request, &variables, answers, unanswered, prereq_ctx).await?;
    let (variables, active_runtime) = match &updated_runtime {
        Some(rt) => {
            let merged = merge_variables(
                base_vars,
                &sender.inherited,
                &request.variables,
                &rt.to_pairs(),
                overrides.values,
                overrides.removed_headers,
            );
            inputs.custom = send::custom_and_env_values(&merged);
            (merged, rt.clone())
        }
        None => (variables, runtime_from_pairs(&sender.runtime)),
    };
    let default_api = ItemId::default();
    let default_meta = SendMeta::default();
    let template_logs = send_scripts::resolve_shared_templates(ResolveSharedArgs {
        sender,
        api: overrides.api.unwrap_or(&default_api),
        meta: overrides.meta.unwrap_or(&default_meta),
        request,
        base_vars,
        variables: &variables,
        runtime: active_runtime,
        row_vars: overrides.values,
        inputs: &inputs,
        secrets: &effective_secrets,
        preloaded_cookies: None,
    })
    .await?;
    let boundary = boundary();
    let (effective_inherited, global_host_mappings) = sender.effective_host_mappings();
    let cx = send::Context {
        variables: &variables,
        template: &inputs,
        files: sender.files.as_ref(),
        user_agent: &sender.user_agent,
        timeouts: sender.timeouts,
        accept_invalid_certs: sender.sending.accept_invalid_certs,
        http_version: sender.sending.http_version,
        proxy: &sender.sending.proxy,
        boundary: &boundary,
        inherited: &effective_inherited,
        environment: sender.environment.as_ref().map(|found| found.name.as_str()),
        host_mappings: global_host_mappings,
    };
    let mut prepared = match overrides.grpc_call {
        Some((path, body)) => send::grpc_call(request, &cx, path, body),
        None => send::prepare(request, &cx),
    }
    .map_err(|source| SendFailure::Prepare {
        source: secrets::mask_prepare_error(source, &effective_secrets),
    })?;
    prepared.tls = certificates::tls_for(&sender.sending.certificates, &prepared.url);
    Ok(PreparedOutcome {
        prepared,
        globals: send::global_header_names(&variables),
        template_logs,
        effective_secrets,
        updated_runtime,
        host_inputs: inputs,
    })
}

/// A7b: what a load test gathers once before its sends, so dynamic template
/// functions (`uuid`, `random`, `randomString`, `now`, `timestamp`) can be
/// evaluated afresh for each send without querying storage again.
pub(crate) struct LoadTemplate {
    pub variables: Vec<Variable>,
    pub inputs: Inputs,
    pub dynamic: bool,
    pub seed: u64,
    pub effective_secrets: SecretValues,
}

impl LoadTemplate {
    pub fn prepare_again(
        &self,
        sender: &Sender,
        request: &HttpRequest,
        turn: u32,
    ) -> Result<PreparedRequest, SendFailure> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let seed = self
            .seed
            .wrapping_add(u64::from(turn).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let inputs = Inputs {
            now,
            draws: Draws::new(seed),
            ..self.inputs.clone()
        };
        let boundary = boundary();
        let (effective_inherited, global_host_mappings) = sender.effective_host_mappings();
        let cx = send::Context {
            variables: &self.variables,
            template: &inputs,
            files: sender.files.as_ref(),
            user_agent: &sender.user_agent,
            timeouts: sender.timeouts,
            accept_invalid_certs: sender.sending.accept_invalid_certs,
            http_version: sender.sending.http_version,
            proxy: &sender.sending.proxy,
            boundary: &boundary,
            inherited: &effective_inherited,
            environment: sender.environment.as_ref().map(|found| found.name.as_str()),
            host_mappings: global_host_mappings,
        };
        let mut prepared = send::prepare(request, &cx).map_err(|source| SendFailure::Prepare {
            source: secrets::mask_prepare_error(source, &self.effective_secrets),
        })?;
        prepared.tls = certificates::tls_for(&sender.sending.certificates, &prepared.url);
        Ok(prepared)
    }
}

pub(crate) async fn prepare_load(
    sender: &Sender,
    collection: &CollectionId,
    request: &HttpRequest,
    answers: &Answers,
) -> Result<(PreparedRequest, LoadTemplate), SendFailure> {
    let base_vars = load_variables(sender, collection).await?;
    let mut variables = merge_variables(
        &base_vars,
        &sender.inherited,
        &request.variables,
        &sender.runtime,
        &[],
        &[],
    );
    let (mut inputs, effective_secrets, seed, updated_runtime) = gather_inputs(
        sender,
        collection,
        request,
        &variables,
        answers,
        Unanswered::Stops,
        None,
    )
    .await?;
    if let Some(rt) = updated_runtime {
        variables = merge_variables(
            &base_vars,
            &sender.inherited,
            &request.variables,
            &rt.to_pairs(),
            &[],
            &[],
        );
        inputs.custom = send::custom_and_env_values(&variables);
    }
    let (effective_inherited, global_host_mappings) = sender.effective_host_mappings();
    let dynamic =
        send::has_dynamic_templates_with_host_mappings(request, &variables, &effective_inherited, global_host_mappings);
    let template = LoadTemplate {
        variables,
        inputs,
        dynamic,
        seed,
        effective_secrets,
    };
    let prepared = template.prepare_again(sender, request, 0)?;
    Ok((prepared, template))
}

#[cfg(test)]
#[path = "send_tests.rs"]
mod tests;
