//! A7 / A7b: a load test of one API or a saved `RunPlan` scenario
//! (`cyberapi_core::load`): its variables, the jar's cookies and its token
//! are gathered once, then sent over and over by the plan's senders at once
//! (optionally staggered across `ramp_up_secs`), each send told as it ends.
//! Dynamic template functions (`uuid`, `random`, `randomString`, `now`,
//! `timestamp`) are evaluated afresh for each send when present. Nothing goes
//! into the history, nothing mutates `PrefStore::runtime_values`, and no cookie
//! the answers set is kept. Dropping the future stops it cleanly.

pub use crate::load_scenario::LoadScenarioStep;
use crate::load_scenario::run_scenario_load;
use crate::oauth;
use crate::run::SleepFn;
use crate::send::{SendFailure, Sender, add_cookies, boundary, now, prepare_load};
use crate::send_scripts::{self, PrePhaseArgs, SendMeta, load_variables, merge_variables, runtime_from_pairs};
use cyberapi_core::assertions::{self, Assertion};
use cyberapi_core::cookie::{Cookie, cookie_header};
use cyberapi_core::grpc::{GrpcBody, GrpcStatus};
use cyberapi_core::load::{AssertionSample, Limit, Plan, Sample};
use cyberapi_core::model::{ContentType, HttpMethod, HttpRequest, Variable};
use cyberapi_core::response::HttpResponse;
use cyberapi_core::script::{RuntimeValues, ScriptLayer};
use cyberapi_core::secrets::{self, SecretValues};
use cyberapi_core::send::{self, PreparedRequest};
use cyberapi_core::template::{Answers, Draws, Env, Inputs, Op};
use cyberapi_core::{CollectionId, ItemId, graphql_ws};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use web_time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A single-API load test target.
#[derive(Clone, Debug, Default)]
pub struct LoadSingle {
    pub request: HttpRequest,
}

/// What a load test runs: either one API repeatedly or a saved `RunPlan` scenario.
#[derive(Clone, Debug)]
pub enum LoadTarget {
    Single(Box<LoadSingle>),
    Scenario(Vec<LoadScenarioStep>),
}

impl LoadTarget {
    /// Builds a single-API load target.
    pub fn single(request: HttpRequest) -> Self {
        Self::Single(Box::new(LoadSingle { request }))
    }
}

/// Execution configuration for [`load_with`].
pub struct LoadExecution {
    pub collection: CollectionId,
    pub target: LoadTarget,
    pub answers: Answers,
    pub plan: Plan,
    pub sleep: SleepFn,
    pub report: Arc<dyn Fn(Sample) + Send + Sync>,
}

/// Runs `plan` on a single `request`, telling `report` of each send.
/// Dropping the future stops it. `Err` says why nothing was sent.
pub async fn load(
    sender: Sender,
    collection: CollectionId,
    request: HttpRequest,
    answers: Answers,
    plan: Plan,
    report: Arc<dyn Fn(Sample) + Send + Sync>,
) -> Result<(), String> {
    load_with(
        sender,
        LoadExecution {
            collection,
            target: LoadTarget::single(request),
            answers,
            plan,
            sleep: Arc::new(default_sleep),
            report,
        },
    )
    .await
}

/// Runs `exec` against either a single API or a multi-step `RunPlan` scenario,
/// honoring `plan.worker_delay`, `plan.assertion_sample`, and clean cancellation.
pub async fn load_with(sender: Sender, mut exec: LoadExecution) -> Result<(), String> {
    let target = std::mem::replace(&mut exec.target, LoadTarget::Scenario(Vec::new()));
    match target {
        LoadTarget::Single(single) => run_single_load(sender, exec, single.request).await,
        LoadTarget::Scenario(steps) => {
            run_scenario_load(
                sender,
                exec.collection,
                steps,
                exec.answers,
                exec.plan,
                exec.sleep,
                exec.report,
            )
            .await
        }
    }
}

#[cfg(not(target_family = "wasm"))]
fn default_sleep(duration: Duration) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    if duration.is_zero() {
        return Box::pin(async {});
    }
    let (tx, rx) = futures::channel::oneshot::channel::<()>();
    std::thread::spawn(move || {
        std::thread::sleep(duration);
        let _ = tx.send(());
    });
    Box::pin(async move {
        let _ = rx.await;
    })
}

#[cfg(target_family = "wasm")]
fn default_sleep(_duration: Duration) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    Box::pin(async {})
}

#[derive(Default)]
pub(crate) struct StopWaiters {
    stopped: AtomicBool,
    waiters: Mutex<Vec<futures::channel::oneshot::Sender<()>>>,
}

impl StopWaiters {
    pub(crate) fn notify_all(&self) {
        self.stopped.store(true, Ordering::Release);
        if let Ok(mut guard) = self.waiters.lock() {
            for tx in guard.drain(..) {
                let _ = tx.send(());
            }
        }
    }

    /// Sleeps for `delay` unless another worker finishes the plan or the timed
    /// window has already expired. Returns `false` when the worker should exit.
    pub(crate) async fn wait_or_stop(&self, delay: Duration, sleep: &SleepFn, begun: Instant, plan: &Plan) -> bool {
        if delay.is_zero() {
            return !self.stopped.load(Ordering::Acquire);
        }
        if let Limit::Seconds(seconds) = plan.limit {
            let limit = Duration::from_secs(u64::from(seconds));
            if begun.elapsed() >= limit || delay >= limit {
                return false;
            }
        }
        let rx = {
            let Ok(mut guard) = self.waiters.lock() else {
                return !self.stopped.load(Ordering::Acquire);
            };
            if self.stopped.load(Ordering::Acquire) {
                return false;
            }
            let (tx, rx) = futures::channel::oneshot::channel();
            guard.push(tx);
            rx
        };
        let sleep_fut = std::pin::pin!((sleep)(delay));
        let stop_fut = std::pin::pin!(rx);
        match futures::future::select(sleep_fut, stop_fut).await {
            futures::future::Either::Left(((), _)) => !self.stopped.load(Ordering::Acquire),
            futures::future::Either::Right((_, _)) => false,
        }
    }
}

pub(crate) fn exchange_to_response(
    request: &HttpRequest,
    exchange: cyberapi_http::Exchange,
    took: Duration,
    url: String,
) -> HttpResponse {
    let mut headers = exchange.headers;
    headers.extend(exchange.trailers);
    let body = if request.method == HttpMethod::Grpc {
        let call = GrpcBody::read(&request.body);
        if call.server_streams() {
            call.stream_reply(&exchange.body, exchange.stream.as_ref())
                .map(|(b, _)| b)
                .unwrap_or(exchange.body)
        } else {
            call.reply(&exchange.body)
                .ok()
                .flatten()
                .map(String::into_bytes)
                .unwrap_or(exchange.body)
        }
    } else {
        exchange.body
    };
    HttpResponse {
        request: request.clone(),
        url,
        status: Some(exchange.status),
        headers,
        body,
        body_size: exchange.body_size,
        latency: took,
        stream: exchange.stream,
        ..Default::default()
    }
}

pub(crate) fn check_exchange_assertions(
    request: &HttpRequest,
    exchange: cyberapi_http::Exchange,
    took: Duration,
    sample_mode: AssertionSample,
    seq: &AtomicU32,
    schemas: &std::collections::BTreeMap<String, cyberapi_core::schemas::SharedSchema>,
) -> (bool, bool) {
    if !request.assertions.iter().any(Assertion::is_active) {
        return (false, false);
    }
    let idx = seq.fetch_add(1, Ordering::Relaxed);
    if !sample_mode.should_check(idx) {
        return (false, false);
    }
    let response = exchange_to_response(request, exchange, took, String::new());
    let json = assertions::reads_json(&request.assertions)
        .then(|| response.body_json())
        .flatten();
    let outcomes = assertions::check_all_with_schemas(
        &request.assertions,
        &response,
        json.as_ref(),
        &request.examples,
        schemas,
    );
    let (passed, total) = assertions::tally(&outcomes);
    (true, passed < total)
}

pub(crate) struct SampleEval<'a> {
    pub request: &'a HttpRequest,
    pub plan: &'a Plan,
    pub assertion_seq: &'a AtomicU32,
    pub effective_secrets: &'a cyberapi_core::secrets::SecretValues,
    pub schemas: &'a std::collections::BTreeMap<String, cyberapi_core::schemas::SharedSchema>,
}

fn sample_from_exchange(
    answered: Result<cyberapi_http::Exchange, cyberapi_http::SendError>,
    took: Duration,
    begun: Instant,
    ctx: &SampleEval<'_>,
) -> Sample {
    match answered {
        Ok(exchange) => {
            let status = exchange.status;
            let grpc_status = (ctx.request.method == HttpMethod::Grpc).then(|| grpc_code(&exchange));
            let size = exchange.body_size;
            let (assertion_checked, assertion_failed) = check_exchange_assertions(
                ctx.request,
                exchange,
                took,
                ctx.plan.assertion_sample,
                ctx.assertion_seq,
                ctx.schemas,
            );
            Sample {
                at: begun.elapsed(),
                took,
                status: Some(status),
                grpc: grpc_status,
                error: None,
                size,
                step: None,
                assertion_checked,
                assertion_failed,
            }
        }
        Err(error) => Sample {
            at: begun.elapsed(),
            took,
            status: None,
            grpc: None,
            error: Some(secrets::mask(&error.to_string(), ctx.effective_secrets)),
            size: 0,
            step: None,
            assertion_checked: false,
            assertion_failed: false,
        },
    }
}

async fn run_single_load(sender: Sender, exec: LoadExecution, request: HttpRequest) -> Result<(), String> {
    let refused = match request.method {
        HttpMethod::WebSocket => Some(SendFailure::WebSocket),
        HttpMethod::Grpc if GrpcBody::read(&request.body).client_streams() => Some(SendFailure::GrpcStream),
        _ => None,
    };
    if let Some(refused) = refused {
        return Err(refused.to_string());
    }
    let sender = sender.for_request(&request);
    let pre_layers = sender.inherited.pre_layers(&ItemId::default(), "", &request);
    if !pre_layers.is_empty() || !sender.inherited.shared_scripts.is_empty() {
        return run_scripted_load(sender, exec, request, pre_layers).await;
    }
    let (mut prepared, template) = prepare_load(&sender, &exec.collection, &request, &exec.answers)
        .await
        .map_err(|failure| failure.to_string())?;
    if request.content_type == ContentType::GraphQl && graphql_ws::is_socket_url(&prepared.url) {
        return Err(SendFailure::GraphQlSocket.to_string());
    }
    let had_cookie = prepared.header("cookie").is_some();
    if !had_cookie {
        add_cookies(&sender, &mut prepared)
            .await
            .map_err(|failure| secrets::mask(&failure.to_string(), &template.effective_secrets))?;
    }
    let jar_cookie = (!had_cookie)
        .then(|| prepared.header("cookie").map(str::to_string))
        .flatten();
    let signed = oauth::sign(&sender, &mut prepared, false)
        .await
        .map_err(|error| secrets::mask(&error, &template.effective_secrets))?;
    let oauth_header = (signed != oauth::Signed::No)
        .then(|| prepared.header("authorization").map(str::to_string))
        .flatten();
    let plan = exec.plan.bounded();
    let started = AtomicU32::new(0);
    let assertion_seq = AtomicU32::new(0);
    let stop_waiters = Arc::new(StopWaiters::default());
    let begun = Instant::now();
    let one = |worker_idx: u32| {
        let stop_waiters = stop_waiters.clone();
        let sleep = exec.sleep.clone();
        let report = exec.report.clone();
        let prepared = prepared.clone();
        let template = &template;
        let sender = &sender;
        let request = &request;
        let jar_cookie = &jar_cookie;
        let oauth_header = &oauth_header;
        let started = &started;
        let assertion_seq = &assertion_seq;
        async move {
            let delay = plan.worker_delay(worker_idx);
            if !stop_waiters.wait_or_stop(delay, &sleep, begun, &plan).await {
                return;
            }
            loop {
                let turn = started.fetch_add(1, Ordering::Relaxed);
                if !plan.goes_on(turn, begun.elapsed()) {
                    stop_waiters.notify_all();
                    break;
                }
                let call_prepared =
                    if turn > 0 && (template.dynamic || prepared.aws_sigv4.is_some() || prepared.jwt_bearer) {
                        match template.prepare_again(sender, request, turn) {
                            Ok(mut next) => {
                                if let Some(cookie) = jar_cookie
                                    && next.header("cookie").is_none()
                                {
                                    next.headers.push(("Cookie".into(), cookie.clone()));
                                }
                                if let Some(auth) = oauth_header {
                                    next.headers
                                        .retain(|(name, _)| !name.eq_ignore_ascii_case("authorization"));
                                    next.headers.push(("Authorization".into(), auth.clone()));
                                }
                                next
                            }
                            Err(_) => prepared.clone(),
                        }
                    } else {
                        prepared.clone()
                    };
                let at = Instant::now();
                let answered = sender.engine.send_pooled(call_prepared).await;
                let took = at.elapsed();
                report(sample_from_exchange(
                    answered,
                    took,
                    begun,
                    &SampleEval {
                        request,
                        plan: &plan,
                        assertion_seq,
                        effective_secrets: &template.effective_secrets,
                        schemas: &sender.inherited.schemas,
                    },
                ));
            }
        }
    };
    futures::future::join_all((0..plan.senders_needed()).map(one)).await;
    Ok(())
}

struct ScriptLoadBase {
    request: HttpRequest,
    pre_layers: Vec<ScriptLayer>,
    base_vars: Vec<Variable>,
    responses: HashMap<String, serde_json::Value>,
    answers: Answers,
    env: Env,
    op: Op,
    effective_secrets: cyberapi_core::secrets::SecretValues,
    utc_offset: i32,
    seed: u64,
    initial_runtime: RuntimeValues,
    jar_cookies: Vec<cyberapi_core::cookie::Cookie>,
}

async fn prepare_script_load_base(
    sender: &Sender,
    collection: &CollectionId,
    request: &HttpRequest,
    answers: &Answers,
    pre_layers: Vec<ScriptLayer>,
) -> Result<ScriptLoadBase, String> {
    let base_vars = load_variables(sender, collection)
        .await
        .map_err(|failure| failure.to_string())?;
    let initial_runtime = runtime_from_pairs(&sender.runtime);
    let merged = merge_variables(
        &base_vars,
        &sender.inherited,
        &request.variables,
        &sender.runtime,
        &[],
        &[],
    );
    let (effective_inherited, global_host_mappings) = sender.effective_host_mappings();
    let needs = send::needs_with_host_mappings(request, &merged, &effective_inherited, global_host_mappings);
    let missing = answers.unanswered(&needs.prompts);
    if !missing.is_empty() {
        return Err(SendFailure::Unanswered {
            labels: missing.into_iter().map(str::to_string).collect(),
        }
        .to_string());
    }
    let responses = if needs.responses.is_empty() {
        Vec::new()
    } else {
        sender
            .storage
            .history()
            .latest(
                collection.clone(),
                needs.responses.iter().map(|id| ItemId::new(id.as_str())).collect(),
            )
            .await
            .map_err(|source| SendFailure::Store { source }.to_string())?
    };
    let since_epoch = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let seed = getrandom::u64().unwrap_or(since_epoch.as_nanos() as u64);
    let jar_cookies = sender
        .storage
        .cookies()
        .list(sender.cookie_scope.clone())
        .await
        .unwrap_or_default();
    let op = if needs.op.is_empty() {
        Op::default()
    } else {
        sender.op.read(&needs.op)
    };
    let effective_secrets = sender.secrets.mask_op(&op);
    Ok(ScriptLoadBase {
        request: request.clone(),
        pre_layers,
        base_vars,
        responses: responses
            .iter()
            .filter_map(|resp| Some((resp.api.to_string(), resp.body_json()?)))
            .collect(),
        answers: answers.clone(),
        env: if needs.env.is_empty() {
            Env::default()
        } else {
            sender.env.read(&needs.env)
        },
        op,
        effective_secrets,
        utc_offset: jiff::ZonedDateTime::now().offset().seconds(),
        seed,
        initial_runtime,
        jar_cookies,
    })
}

pub(crate) struct ResolvedPrepCtx<'a> {
    pub effective_sender: &'a Sender,
    pub api: &'a ItemId,
    pub meta: &'a SendMeta,
    pub effective_req: &'a HttpRequest,
    pub base_vars: &'a [Variable],
    pub runtime: RuntimeValues,
    pub removed_headers: &'a [String],
    pub responses: &'a HashMap<String, Value>,
    pub answers: &'a Answers,
    pub env: &'a Env,
    pub op: &'a Op,
    pub utc_offset: i32,
    pub seed: u64,
    pub effective_secrets: &'a SecretValues,
    pub jar_cookies: &'a [Cookie],
}

pub(crate) async fn prepare_resolved_request(ctx: ResolvedPrepCtx<'_>) -> Result<PreparedRequest, String> {
    let variables = merge_variables(
        ctx.base_vars,
        &ctx.effective_sender.inherited,
        &ctx.effective_req.variables,
        &ctx.effective_sender.runtime,
        &[],
        ctx.removed_headers,
    );
    let now_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let inputs = Inputs {
        now: now_epoch,
        custom: send::custom_and_env_values(&variables),
        responses: ctx.responses.clone(),
        answers: ctx.answers.clone(),
        env: ctx.env.clone(),
        op: ctx.op.clone(),
        utc_offset: ctx.utc_offset,
        draws: Draws::new(ctx.seed),
        shared: Default::default(),
    };
    let _ = send_scripts::resolve_shared_templates(send_scripts::ResolveSharedArgs {
        sender: ctx.effective_sender,
        api: ctx.api,
        meta: ctx.meta,
        request: ctx.effective_req,
        base_vars: ctx.base_vars,
        variables: &variables,
        runtime: ctx.runtime,
        row_vars: &[],
        inputs: &inputs,
        secrets: ctx.effective_secrets,
        preloaded_cookies: Some(ctx.jar_cookies),
    })
    .await
    .map_err(|failure| secrets::mask(&failure.to_string(), ctx.effective_secrets))?;

    let mut prepared = {
        let b = boundary();
        let (effective_inherited, global_host_mappings) = ctx.effective_sender.effective_host_mappings();
        let send_cx = send::Context {
            variables: &variables,
            template: &inputs,
            files: ctx.effective_sender.files.as_ref(),
            user_agent: &ctx.effective_sender.user_agent,
            timeouts: ctx.effective_sender.timeouts,
            accept_invalid_certs: ctx.effective_sender.sending.accept_invalid_certs,
            http_version: ctx.effective_sender.sending.http_version,
            proxy: &ctx.effective_sender.sending.proxy,
            boundary: &b,
            inherited: &effective_inherited,
            environment: ctx.effective_sender.environment.as_ref().map(|e| e.name.as_str()),
            host_mappings: global_host_mappings,
        };
        send::prepare(ctx.effective_req, &send_cx).map_err(|source| {
            SendFailure::Prepare {
                source: secrets::mask_prepare_error(source, ctx.effective_secrets),
            }
            .to_string()
        })?
    };
    if ctx.effective_req.content_type == ContentType::GraphQl && graphql_ws::is_socket_url(&prepared.url) {
        return Err(SendFailure::GraphQlSocket.to_string());
    }
    prepared.tls = cyberapi_core::certificates::tls_for(&ctx.effective_sender.sending.certificates, &prepared.url);
    if prepared.header("cookie").is_none()
        && let Ok(parsed) = url::Url::parse(&prepared.url)
        && let Some(cookie) = cookie_header(ctx.jar_cookies, &parsed, now())
    {
        prepared.headers.push(("Cookie".into(), cookie));
    }
    oauth::sign(ctx.effective_sender, &mut prepared, false)
        .await
        .map_err(|error| secrets::mask(&error, ctx.effective_secrets))?;
    Ok(prepared)
}

async fn prepare_virtual_turn(sender: &Sender, base: &ScriptLoadBase, turn: u32) -> Result<PreparedRequest, String> {
    let api_id = ItemId::default();
    let meta = SendMeta::default();
    let (effective_req, mut effective_sender, runtime, removed_headers) = if base.pre_layers.is_empty() {
        (
            base.request.clone(),
            sender.clone(),
            base.initial_runtime.clone(),
            Vec::new(),
        )
    } else {
        let applied = send_scripts::run_pre_phase(PrePhaseArgs {
            sender,
            api: &api_id,
            meta: &meta,
            request: &base.request,
            layers: base.pre_layers.clone(),
            base_vars: &base.base_vars,
            runtime: base.initial_runtime.clone(),
            row_vars: &[],
            preloaded_cookies: Some(&base.jar_cookies),
        })
        .await
        .map_err(|failure| secrets::mask(&failure.to_string(), &base.effective_secrets))?;
        let mut modified = base.request.clone();
        applied.draft.apply_to_request(&mut modified);
        let mut eff_sender = sender.clone();
        eff_sender.inherited.headers = applied.draft.filter_headers(&eff_sender.inherited.headers);
        (
            modified,
            eff_sender,
            applied.runtime,
            applied.draft.removed_inherited_headers,
        )
    };
    effective_sender.runtime = runtime.to_pairs();
    let seed = base
        .seed
        .wrapping_add(u64::from(turn).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    prepare_resolved_request(ResolvedPrepCtx {
        effective_sender: &effective_sender,
        api: &api_id,
        meta: &meta,
        effective_req: &effective_req,
        base_vars: &base.base_vars,
        runtime,
        removed_headers: &removed_headers,
        responses: &base.responses,
        answers: &base.answers,
        env: &base.env,
        op: &base.op,
        utc_offset: base.utc_offset,
        seed,
        effective_secrets: &base.effective_secrets,
        jar_cookies: &base.jar_cookies,
    })
    .await
}

async fn run_scripted_load(
    sender: Sender,
    exec: LoadExecution,
    request: HttpRequest,
    pre_layers: Vec<ScriptLayer>,
) -> Result<(), String> {
    let base =
        Arc::new(prepare_script_load_base(&sender, &exec.collection, &request, &exec.answers, pre_layers).await?);
    let plan = exec.plan.bounded();
    let started = AtomicU32::new(0);
    let assertion_seq = AtomicU32::new(0);
    let stop_waiters = Arc::new(StopWaiters::default());
    let begun = Instant::now();
    let one = |worker_idx: u32| {
        let stop_waiters = stop_waiters.clone();
        let sleep = exec.sleep.clone();
        let report = exec.report.clone();
        let base = base.clone();
        let sender = &sender;
        let started = &started;
        let assertion_seq = &assertion_seq;
        async move {
            let delay = plan.worker_delay(worker_idx);
            if !stop_waiters.wait_or_stop(delay, &sleep, begun, &plan).await {
                return;
            }
            loop {
                let turn = started.fetch_add(1, Ordering::Relaxed);
                if !plan.goes_on(turn, begun.elapsed()) {
                    stop_waiters.notify_all();
                    break;
                }
                let sample = match prepare_virtual_turn(sender, &base, turn).await {
                    Ok(prepared) => {
                        let at = Instant::now();
                        let answered = sender.engine.send_pooled(prepared).await;
                        let took = at.elapsed();
                        sample_from_exchange(
                            answered,
                            took,
                            begun,
                            &SampleEval {
                                request: &base.request,
                                plan: &plan,
                                assertion_seq,
                                effective_secrets: &base.effective_secrets,
                                schemas: &sender.inherited.schemas,
                            },
                        )
                    }
                    Err(error) => Sample {
                        at: begun.elapsed(),
                        took: Duration::ZERO,
                        status: None,
                        grpc: None,
                        error: Some(secrets::mask(&error, &base.effective_secrets)),
                        size: 0,
                        step: None,
                        assertion_checked: false,
                        assertion_failed: false,
                    },
                };
                report(sample);
            }
        }
    };
    futures::future::join_all((0..plan.senders_needed()).map(one)).await;
    Ok(())
}

/// A gRPC call's status (BUG-8): in the trailers, or the headers of an
/// answer that is trailers only. None at all is UNKNOWN, as clients take
/// it.
pub(crate) fn grpc_code(exchange: &cyberapi_http::Exchange) -> u32 {
    let ended: Vec<(String, String)> = exchange.headers.iter().chain(&exchange.trailers).cloned().collect();
    GrpcStatus::read(&ended).map_or(2, |status| status.code)
}

#[cfg(test)]
#[path = "load_tests.rs"]
mod tests;
