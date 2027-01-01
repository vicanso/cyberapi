//! HTTP exchange execution, OAuth/Digest retry, redirect hopping, cookie
//! jar updates, response construction, history persistence, and pre/post script
//! phase helpers for [`crate::send`].

use crate::oauth::{self, Signed};
use crate::send::{SendFailure, Sender, Unanswered};
use crate::send_scripts::{self, PostPhaseArgs, PrePhaseArgs, SendMeta, inherited_draft_headers};
use cyberapi_core::Timestamp;
use cyberapi_core::assertions;
use cyberapi_core::certificates;
use cyberapi_core::cookie::{cookie_header, parse_set_cookie};
use cyberapi_core::digest::{self, Unanswered as DigestUnanswered};
use cyberapi_core::grpc::GrpcBody;
use cyberapi_core::model::{HttpRequest, Variable};
use cyberapi_core::redirect::{self, MAX_REDIRECTS};
use cyberapi_core::response::{Exchange, HttpResponse};
use cyberapi_core::script::{RuntimeValues, ScriptLogEntry, ScriptRequestDraft, ScriptTestResult};
use cyberapi_core::secrets::{self, SecretValues};
use cyberapi_core::send::{self, PreparedRequest};
use cyberapi_core::template::{Answers, Draws, Env, Inputs, Op};
use cyberapi_core::{CollectionId, ItemId};
use cyberapi_http::{SendError, Watch};
use cyberapi_store::StoreError;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tracing::{debug, warn};
use web_time::{Instant, SystemTime, UNIX_EPOCH};

pub(crate) struct PrePhaseOutcome {
    pub sender: Sender,
    pub request: HttpRequest,
    pub draft: ScriptRequestDraft,
    pub working_runtime: RuntimeValues,
    pub logs: Vec<ScriptLogEntry>,
    pub tests: Vec<ScriptTestResult>,
}

pub(crate) async fn prepare_pre_phase(
    mut sender: Sender,
    api: &ItemId,
    meta: &SendMeta,
    request: &HttpRequest,
    base_vars: &[Variable],
    row_vars: &[(String, String)],
    initial_runtime: &RuntimeValues,
) -> Result<PrePhaseOutcome, SendFailure> {
    let mut working_runtime = initial_runtime.clone();
    let pre_layers = sender.inherited.pre_layers(api, &meta.api_name, request);
    if pre_layers.is_empty() {
        let draft = ScriptRequestDraft::from_request(request, inherited_draft_headers(base_vars, &sender.inherited));
        return Ok(PrePhaseOutcome {
            sender,
            request: request.clone(),
            draft,
            working_runtime,
            logs: Vec::new(),
            tests: Vec::new(),
        });
    }
    let applied = send_scripts::run_pre_phase(PrePhaseArgs {
        sender: &sender,
        api,
        meta,
        request,
        layers: pre_layers,
        base_vars,
        runtime: working_runtime,
        row_vars,
        preloaded_cookies: None,
    })
    .await?;
    working_runtime = applied.runtime;
    sender.runtime = working_runtime.to_pairs();
    sender.inherited.headers = applied.draft.filter_headers(&sender.inherited.headers);
    let mut modified = request.clone();
    applied.draft.apply_to_request(&mut modified);
    Ok(PrePhaseOutcome {
        sender,
        request: modified,
        draft: applied.draft,
        working_runtime,
        logs: applied.logs,
        tests: applied.tests,
    })
}

pub(crate) struct PostPhaseRunArgs<'a> {
    pub sender: Sender,
    pub api: &'a ItemId,
    pub meta: &'a SendMeta,
    pub stored_request: &'a HttpRequest,
    pub effective_request: &'a mut HttpRequest,
    pub draft: ScriptRequestDraft,
    pub base_vars: &'a [Variable],
    pub working_runtime: RuntimeValues,
    pub row_vars: &'a [(String, String)],
    pub effective_secrets: SecretValues,
}

pub(crate) async fn finish_response(
    args: PostPhaseRunArgs<'_>,
    mut response: HttpResponse,
) -> (HttpResponse, cyberapi_core::run::Values, RuntimeValues) {
    let PostPhaseRunArgs {
        mut sender,
        api,
        meta,
        stored_request,
        effective_request,
        draft,
        base_vars,
        mut working_runtime,
        row_vars,
        effective_secrets,
    } = args;
    let mut extracted = Vec::new();
    if response.error.is_none() && response.status.is_some() {
        extracted = assertions::extract_all(&stored_request.extractions, &response);
        working_runtime.apply_extracted(&extracted);
        let post_layers = sender.inherited.post_layers(api, &meta.api_name, stored_request);
        if !post_layers.is_empty() {
            effective_request.uri = response.url.clone();
            // Include resolved transient `op()` values when masking post-response script outputs.
            sender.secrets = effective_secrets;
            let post_out = send_scripts::run_post_phase(PostPhaseArgs {
                sender: &sender,
                api,
                meta,
                request: effective_request,
                layers: post_layers,
                draft,
                base_vars,
                runtime: working_runtime.clone(),
                row_vars,
                response: &response,
                sent_url: &response.url,
                preloaded_cookies: None,
            })
            .await;
            working_runtime = post_out.runtime;
            response.script_logs.extend(post_out.logs);
            response.script_tests.extend(post_out.tests);
        }
    }
    let response = kept(&sender, response).await;
    (response, extracted, working_runtime)
}

pub(crate) struct ExchangeRun {
    pub sent: PreparedRequest,
    pub own_cookie: Option<String>,
    pub answered: Result<Exchange, SendError>,
    pub earlier: Duration,
    pub digest_notice: Option<String>,
    pub started: Instant,
}

pub(crate) async fn execute_http_exchange(
    sender: &Sender,
    prepared: &mut PreparedRequest,
    watch: Option<&Watch>,
    can_redirect: bool,
    pooled: bool,
    host_inputs: Option<(&Inputs, &SecretValues)>,
) -> Result<ExchangeRun, SendFailure> {
    let from_jar = prepared.header("cookie").is_none();
    let own_cookie = prepared.header("cookie").map(str::to_string);
    if from_jar {
        add_cookies(sender, prepared).await?;
    }
    let (mut oauth_signed, mut no_token) = match oauth::sign(sender, prepared, false).await {
        Ok(signed) => (signed, None),
        Err(why) => (Signed::No, Some(why)),
    };
    let started = Instant::now();
    let mut earlier = Duration::ZERO;
    let mut hops = 0;
    let mut answered_digest = false;
    let mut digest_notice = None;
    let (sent, answered) = loop {
        if let Some(why) = no_token.take() {
            break (prepared.clone(), Err(SendError::Http { message: why }));
        }
        let sent_to = prepared.url.clone();
        let answered = match watch {
            Some(watch) => sender.engine.send_watched(prepared.clone(), watch.clone()).await,
            None if pooled => sender.engine.send_pooled(prepared.clone()).await,
            None => sender.engine.send(prepared.clone()).await,
        };
        let Ok(exchange) = &answered else {
            break (prepared.clone(), answered);
        };
        keep_cookies(sender, exchange, &sent_to).await;
        if exchange.status == 401 && oauth_signed == Signed::Kept {
            match oauth::sign(sender, prepared, true).await {
                Ok(signed) => {
                    oauth_signed = signed;
                    earlier += exchange.stats.total;
                    continue;
                }
                Err(why) => break (prepared.clone(), Err(SendError::Http { message: why })),
            }
        }
        match answer_digest(prepared, exchange) {
            Some(Ok(signed)) => {
                answered_digest = true;
                earlier += exchange.stats.total;
                *prepared = signed;
                continue;
            }
            Some(Err(why)) => {
                digest_notice = Some(why);
                break (prepared.clone(), answered);
            }
            None => {}
        }
        let next = (sender.sending.follow_redirects && can_redirect)
            .then(|| redirect::next(prepared, exchange.status, &exchange.headers))
            .flatten();
        let Some(mut next) = next else {
            break (prepared.clone(), answered);
        };
        if hops == MAX_REDIRECTS {
            break (prepared.clone(), Err(SendError::Redirects { count: hops }));
        }
        hops += 1;
        earlier += exchange.stats.total;
        if answered_digest {
            next.headers
                .retain(|(name, _)| !name.eq_ignore_ascii_case("authorization"));
            answered_digest = false;
        }
        next.tls = certificates::tls_for(&sender.sending.certificates, &next.url);
        if sender.engine.supports_host_mappings()
            && let Ok(parsed) = url::Url::parse(&next.url)
            && let Some((inputs, secrets)) = host_inputs
        {
            next.host_override =
                resolve_redirect_host_override(sender, &parsed, inputs).map_err(|source| SendFailure::Prepare {
                    source: secrets::mask_prepare_error(source, secrets),
                })?;
        }
        if from_jar {
            next.headers.retain(|(name, _)| !name.eq_ignore_ascii_case("cookie"));
        }
        if next.header("cookie").is_none() {
            add_cookies(sender, &mut next).await?;
        }
        *prepared = next;
    };
    Ok(ExchangeRun {
        sent,
        own_cookie,
        answered,
        earlier,
        digest_notice,
        started,
    })
}

fn resolve_redirect_host_override(
    sender: &Sender,
    url: &url::Url,
    inputs: &Inputs,
) -> Result<Option<std::net::IpAddr>, send::PrepareError> {
    if sender.inherited.host_mappings.is_empty() && sender.sending.host_mappings.is_empty() {
        return Ok(None);
    }
    let Some(url::Host::Domain(host)) = url.host() else {
        return Ok(None);
    };
    let Some(port) = url.port_or_known_default() else {
        return Ok(None);
    };
    cyberapi_core::host_map::resolve_host_mapping(
        &sender.inherited.host_mappings,
        &sender.sending.host_mappings,
        host,
        port,
        |text| cyberapi_core::template::render(text, inputs, sender.files.as_ref()),
    )
}

pub(crate) struct BuildResponseArgs<'a> {
    pub sender: &'a Sender,
    pub collection: &'a CollectionId,
    pub api: &'a ItemId,
    pub stored_request: HttpRequest,
    pub effective_request: &'a HttpRequest,
    pub globals: &'a [String],
    pub grpc: Option<&'a GrpcBody>,
    pub secrets: &'a SecretValues,
}

pub(crate) fn build_http_response(args: BuildResponseArgs<'_>, run: ExchangeRun) -> HttpResponse {
    let BuildResponseArgs {
        sender,
        collection,
        api,
        stored_request,
        effective_request,
        globals,
        grpc,
        secrets,
    } = args;
    let floor = |latency: Duration| latency.max(Duration::from_millis(1));
    let version = run
        .answered
        .as_ref()
        .map(|exchange| exchange.stats.version.as_str())
        .unwrap_or_default();
    let jar = run.sent.header("cookie").is_some() && run.sent.header("cookie") != run.own_cookie.as_deref();
    let sent_request = secrets::mask_sent(
        send::sent_request(&run.sent, effective_request, &sender.inherited, globals, jar, version),
        secrets,
    );
    let sent_to = secrets::mask(&run.sent.url, secrets);
    match run.answered {
        Ok(exchange) => {
            let mut headers = exchange.headers;
            headers.extend(exchange.trailers);
            let spilled = exchange.body_file.is_some();
            let (body, notice, stream) = match grpc {
                Some(_) if spilled => (Vec::new(), run.digest_notice, exchange.stream),
                Some(call) if call.server_streams() => {
                    match call.stream_reply(&exchange.body, exchange.stream.as_ref()) {
                        Ok((body, stream)) => (body, None, stream),
                        Err(why) => (exchange.body, Some(secrets::mask(&why, secrets)), exchange.stream),
                    }
                }
                Some(call) => match call.reply(&exchange.body) {
                    Ok(json) => (json.map(String::into_bytes).unwrap_or_default(), None, exchange.stream),
                    Err(why) => (exchange.body, Some(secrets::mask(&why, secrets)), exchange.stream),
                },
                None => (exchange.body, run.digest_notice, exchange.stream),
            };
            HttpResponse {
                api: api.clone(),
                collection: collection.clone(),
                request: stored_request,
                url: sent_to,
                status: Some(exchange.status),
                headers,
                body,
                notice,
                error: None,
                body_size: exchange.body_size,
                latency: floor(run.earlier + exchange.stats.total),
                stats: exchange.stats,
                truncated: exchange.truncated,
                stream,
                sent: Some(sent_request),
                body_file: exchange.body_file,
                body_file_size: exchange.body_file_size,
                ..Default::default()
            }
        }
        Err(error) => HttpResponse {
            api: api.clone(),
            collection: collection.clone(),
            request: stored_request,
            url: sent_to,
            error: Some(secrets::mask(&error.to_string(), secrets)),
            latency: floor(run.started.elapsed()),
            sent: Some(sent_request),
            ..Default::default()
        },
    }
}

/// `response` in the API's history, with the id and time it was kept
/// under. A body too big for the history still shows now, in full (#17).
pub(crate) async fn kept(sender: &Sender, response: HttpResponse) -> HttpResponse {
    match sender
        .storage
        .history()
        .add(response.for_history(), sender.sending.history_size())
        .await
    {
        Ok(kept) => HttpResponse {
            id: kept.id,
            created_at: kept.created_at,
            ..response
        },
        // The answer still shows, with an id and a time of its own so the
        // next is not taken for it; it is only not kept (scratch requests
        // and APIs only in a page's draft are unknown to the store).
        Err(error) => {
            if matches!(error, StoreError::NotFound { .. }) {
                debug!(%error, "the response was not kept");
            } else {
                warn!(%error, "the response could not be kept");
            }
            HttpResponse {
                id: unkept_id(),
                created_at: now(),
                ..response
            }
        }
    }
}

/// C2: `prepared` again, with the answer to the Digest challenge of
/// `exchange` — a 401 to a request that signs in with Digest and has not
/// answered one yet. `None` when there is none to answer; `Err` says why a
/// challenge is not answered.
pub(crate) fn answer_digest(
    prepared: &PreparedRequest,
    exchange: &Exchange,
) -> Option<Result<PreparedRequest, String>> {
    let login = prepared.digest.as_ref()?;
    if exchange.status != 401 || prepared.header("authorization").is_some() {
        return None;
    }
    let challenge = match digest::challenge(&exchange.headers) {
        Ok(challenge) => challenge,
        Err(DigestUnanswered::NotAsked) => return None,
        Err(DigestUnanswered::Unsupported(what)) => {
            return Some(Err(format!(
                "The server asks for Digest with {what}, which CyberAPI does not answer."
            )));
        }
    };
    let url = url::Url::parse(&prepared.url).ok()?;
    let uri = match url.query() {
        Some(query) => format!("{}?{query}", url.path()),
        None => url.path().to_string(),
    };
    let cnonce = format!(
        "{:016x}{:016x}",
        getrandom::u64().unwrap_or_default(),
        getrandom::u64().unwrap_or_else(|_| now_nanos())
    );
    let mut signed = prepared.clone();
    signed.headers.push((
        "Authorization".into(),
        digest::authorization(&challenge, prepared.method.as_str(), &uri, login, &cnonce),
    ));
    Some(Ok(signed))
}

fn now_nanos() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_nanos() as u64)
        .unwrap_or_default()
}

/// F9.2: the answer's cookies are kept, an expired one removing its own.
pub(crate) async fn keep_cookies(sender: &Sender, exchange: &Exchange, sent_to: &str) {
    let Ok(url) = url::Url::parse(sent_to) else {
        return;
    };
    let cookies: Vec<_> = exchange
        .headers
        .iter()
        .filter(|(name, _)| name == "set-cookie")
        .filter_map(|(_, value)| parse_set_cookie(value, &url, now()))
        .collect();
    if !cookies.is_empty()
        && let Err(error) = sender.storage.cookies().put(sender.cookie_scope.clone(), cookies).await
    {
        warn!(%error, "the response's cookies could not be kept");
    }
}

/// F9.3: the jar's cookies for where `prepared` goes.
pub(crate) async fn add_cookies(sender: &Sender, prepared: &mut PreparedRequest) -> Result<(), SendFailure> {
    let Ok(url) = url::Url::parse(&prepared.url) else {
        return Ok(());
    };
    let jar = sender
        .storage
        .cookies()
        .list(sender.cookie_scope.clone())
        .await
        .map_err(|source| SendFailure::Store { source })?;
    if let Some(cookie) = cookie_header(&jar, &url, now()) {
        prepared.headers.push(("Cookie".into(), cookie));
    }
    Ok(())
}

/// An id for an answer the history did not keep, different for each.
fn unkept_id() -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    HttpResponse::unkept_id(COUNT.fetch_add(1, Ordering::Relaxed))
}

pub(crate) fn now() -> Timestamp {
    Timestamp::from_unix(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|since| since.as_secs() as i64)
            .unwrap_or_default(),
    )
}

pub(crate) fn draw_seed() -> u64 {
    let since_epoch = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    getrandom::u64().unwrap_or(since_epoch.as_nanos() as u64)
}

pub(crate) struct PrereqCtx<'a> {
    pub base_sender: &'a Sender,
    pub visited: Option<&'a std::collections::HashSet<ItemId>>,
    pub depth: u8,
    pub pooled: bool,
}

pub(crate) async fn gather_inputs(
    sender: &Sender,
    collection: &CollectionId,
    request: &HttpRequest,
    variables: &[Variable],
    answers: &Answers,
    unanswered: Unanswered,
    prereq: Option<PrereqCtx<'_>>,
) -> Result<(Inputs, SecretValues, u64, Option<RuntimeValues>), SendFailure> {
    let (effective_inherited, global_host_mappings) = sender.effective_host_mappings();
    let needs = send::needs_with_host_mappings(request, variables, &effective_inherited, global_host_mappings);
    let missing = answers.unanswered(&needs.prompts);
    if unanswered == Unanswered::Stops && !missing.is_empty() {
        return Err(SendFailure::Unanswered {
            labels: missing.into_iter().map(str::to_string).collect(),
        });
    }
    let mut responses = if needs.responses.is_empty() {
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
            .map_err(|source| SendFailure::Store { source })?
    };
    let mut updated_runtime = None;
    if unanswered == Unanswered::Stops && !needs.responses.is_empty() {
        let empty_visited;
        let visited = match prereq.as_ref().and_then(|ctx| ctx.visited) {
            Some(v) => v,
            None => {
                empty_visited = std::collections::HashSet::new();
                &empty_visited
            }
        };
        let prereq_out = crate::prereq::execute_missing(crate::prereq::PrereqArgs {
            base_sender: prereq.as_ref().map(|ctx| ctx.base_sender).unwrap_or(sender),
            runtime_sender: sender,
            collection,
            needs_responses: &needs.responses,
            existing_responses: &responses,
            answers,
            visited,
            depth: prereq.as_ref().map(|ctx| ctx.depth).unwrap_or(0),
            pooled: prereq.as_ref().is_some_and(|ctx| ctx.pooled),
        })
        .await?;
        if prereq_out.ran_any {
            responses = sender
                .storage
                .history()
                .latest(
                    collection.clone(),
                    needs.responses.iter().map(|id| ItemId::new(id.as_str())).collect(),
                )
                .await
                .map_err(|source| SendFailure::Store { source })?;
        }
        updated_runtime = prereq_out.runtime;
    }
    let since_epoch = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let seed = getrandom::u64().unwrap_or(since_epoch.as_nanos() as u64);
    let op = if needs.op.is_empty() {
        Op::default()
    } else if unanswered == Unanswered::Stands {
        // R10: Copy as code never runs 1Password CLI or embeds resolved secrets.
        Op::Read(
            needs
                .op
                .iter()
                .map(|reference| (reference.clone(), Some(format!("<{reference}>"))))
                .collect(),
        )
    } else {
        sender.op.read(&needs.op)
    };
    let effective_secrets = sender.secrets.mask_op(&op);
    let inputs = Inputs {
        now: since_epoch.as_secs() as i64,
        custom: send::custom_and_env_values(variables),
        responses: responses
            .iter()
            .filter_map(|response| Some((response.api.to_string(), response.body_json()?)))
            .collect(),
        answers: answers.clone(),
        env: if needs.env.is_empty() {
            Env::default()
        } else {
            sender.env.read(&needs.env)
        },
        op,
        utc_offset: jiff::ZonedDateTime::now().offset().seconds(),
        draws: Draws::new(seed),
        shared: Default::default(),
    };
    Ok((inputs, effective_secrets, seed, updated_runtime))
}
