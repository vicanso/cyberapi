//! A7 / A7b: a load test of one API (`cyberapi_core::load`): its variables,
//! the jar's cookies and its token are gathered once, then sent over and over
//! by the plan's senders at once, each send told as it ends. Dynamic template
//! functions (`uuid`, `random`, `randomString`, `now`, `timestamp`) are
//! evaluated afresh for each send when present. What is measured is the one
//! request: a redirect is not followed and a Digest challenge not answered.
//! Nothing goes into the history, and no cookie the answers set is kept.
//! Dropping the future stops it.

use crate::oauth;
use crate::send::{SendFailure, Sender, add_cookies, boundary, now, prepare_load};
use crate::send_scripts::{self, PrePhaseArgs, SendMeta, load_variables, merge_variables, runtime_from_pairs};
use cyberapi_core::cookie::cookie_header;
use cyberapi_core::grpc::{GrpcBody, GrpcStatus};
use cyberapi_core::load::{Plan, Sample};
use cyberapi_core::model::{ContentType, HttpMethod, HttpRequest, Variable};
use cyberapi_core::script::{RuntimeValues, ScriptLayer};
use cyberapi_core::secrets;
use cyberapi_core::send::{self, PreparedRequest};
use cyberapi_core::template::{Answers, Draws, Env, Inputs, Op};
use cyberapi_core::{CollectionId, ItemId, graphql_ws};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use web_time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Runs `plan` on `request`, the API's as the editor holds it, telling
/// `report` of each send. `answers` are the reader's to its `prompt`s.
/// `Err` says why nothing was sent.
pub async fn load(
    sender: Sender,
    collection: CollectionId,
    request: HttpRequest,
    answers: Answers,
    plan: Plan,
    report: Arc<dyn Fn(Sample) + Send + Sync>,
) -> Result<(), String> {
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
        return run_scripted_load(sender, collection, request, answers, pre_layers, plan, report).await;
    }
    let (mut prepared, template) = prepare_load(&sender, &collection, &request, &answers)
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
    let grpc = request.method == HttpMethod::Grpc;
    let plan = plan.bounded();
    let started = AtomicU32::new(0);
    let begun = Instant::now();
    let one = || async {
        loop {
            let turn = started.fetch_add(1, Ordering::Relaxed);
            if !plan.goes_on(turn, begun.elapsed()) {
                break;
            }
            let call_prepared = if turn > 0 && (template.dynamic || prepared.aws_sigv4.is_some() || prepared.jwt_bearer)
            {
                match template.prepare_again(&sender, &request, turn) {
                    Ok(mut next) => {
                        if let Some(cookie) = &jar_cookie
                            && next.header("cookie").is_none()
                        {
                            next.headers.push(("Cookie".into(), cookie.clone()));
                        }
                        if let Some(auth) = &oauth_header {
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
            report(match answered {
                Ok(exchange) => Sample {
                    at: begun.elapsed(),
                    took,
                    status: Some(exchange.status),
                    grpc: grpc.then(|| grpc_code(&exchange)),
                    error: None,
                    size: exchange.body_size,
                },
                Err(error) => Sample {
                    at: begun.elapsed(),
                    took,
                    status: None,
                    grpc: None,
                    error: Some(secrets::mask(&error.to_string(), &template.effective_secrets)),
                    size: 0,
                },
            });
        }
    };
    futures::future::join_all((0..plan.senders_needed()).map(|_| one())).await;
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
    let variables = merge_variables(
        &base.base_vars,
        &effective_sender.inherited,
        &effective_req.variables,
        &effective_sender.runtime,
        &[],
        &removed_headers,
    );
    let now_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let seed = base
        .seed
        .wrapping_add(u64::from(turn).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let inputs = Inputs {
        now: now_epoch,
        custom: send::custom_and_env_values(&variables),
        responses: base.responses.clone(),
        answers: base.answers.clone(),
        env: base.env.clone(),
        op: base.op.clone(),
        utc_offset: base.utc_offset,
        draws: Draws::new(seed),
        shared: Default::default(),
    };
    let _ = send_scripts::resolve_shared_templates(send_scripts::ResolveSharedArgs {
        sender: &effective_sender,
        api: &api_id,
        meta: &meta,
        request: &effective_req,
        base_vars: &base.base_vars,
        variables: &variables,
        runtime,
        row_vars: &[],
        inputs: &inputs,
        secrets: &base.effective_secrets,
    })
    .await
    .map_err(|failure| secrets::mask(&failure.to_string(), &base.effective_secrets))?;
    let mut prepared = {
        let b = boundary();
        let (effective_inherited, global_host_mappings) = effective_sender.effective_host_mappings();
        let cx = send::Context {
            variables: &variables,
            template: &inputs,
            files: effective_sender.files.as_ref(),
            user_agent: &effective_sender.user_agent,
            timeouts: effective_sender.timeouts,
            accept_invalid_certs: effective_sender.sending.accept_invalid_certs,
            http_version: effective_sender.sending.http_version,
            proxy: &effective_sender.sending.proxy,
            boundary: &b,
            inherited: &effective_inherited,
            environment: effective_sender.environment.as_ref().map(|e| e.name.as_str()),
            host_mappings: global_host_mappings,
        };
        send::prepare(&effective_req, &cx).map_err(|source| {
            SendFailure::Prepare {
                source: secrets::mask_prepare_error(source, &base.effective_secrets),
            }
            .to_string()
        })?
    };
    if effective_req.content_type == ContentType::GraphQl && graphql_ws::is_socket_url(&prepared.url) {
        return Err(SendFailure::GraphQlSocket.to_string());
    }
    prepared.tls = cyberapi_core::certificates::tls_for(&effective_sender.sending.certificates, &prepared.url);
    if prepared.header("cookie").is_none()
        && let Ok(parsed) = url::Url::parse(&prepared.url)
        && let Some(cookie) = cookie_header(&base.jar_cookies, &parsed, now())
    {
        prepared.headers.push(("Cookie".into(), cookie));
    }
    oauth::sign(&effective_sender, &mut prepared, false)
        .await
        .map_err(|error| secrets::mask(&error, &base.effective_secrets))?;
    Ok(prepared)
}

async fn run_scripted_load(
    sender: Sender,
    collection: CollectionId,
    request: HttpRequest,
    answers: Answers,
    pre_layers: Vec<ScriptLayer>,
    plan: Plan,
    report: Arc<dyn Fn(Sample) + Send + Sync>,
) -> Result<(), String> {
    let base = Arc::new(prepare_script_load_base(&sender, &collection, &request, &answers, pre_layers).await?);
    let plan = plan.bounded();
    let started = AtomicU32::new(0);
    let begun = Instant::now();
    let one = || async {
        loop {
            let turn = started.fetch_add(1, Ordering::Relaxed);
            if !plan.goes_on(turn, begun.elapsed()) {
                break;
            }
            let sample = match prepare_virtual_turn(&sender, &base, turn).await {
                Ok(prepared) => {
                    let at = Instant::now();
                    let answered = sender.engine.send_pooled(prepared).await;
                    let took = at.elapsed();
                    match answered {
                        Ok(exchange) => Sample {
                            at: begun.elapsed(),
                            took,
                            status: Some(exchange.status),
                            grpc: (request.method == HttpMethod::Grpc).then(|| grpc_code(&exchange)),
                            error: None,
                            size: exchange.body_size,
                        },
                        Err(error) => Sample {
                            at: begun.elapsed(),
                            took,
                            status: None,
                            grpc: None,
                            error: Some(secrets::mask(&error.to_string(), &base.effective_secrets)),
                            size: 0,
                        },
                    }
                }
                Err(error) => Sample {
                    at: begun.elapsed(),
                    took: Duration::ZERO,
                    status: None,
                    grpc: None,
                    error: Some(secrets::mask(&error, &base.effective_secrets)),
                    size: 0,
                },
            };
            report(sample);
        }
    };
    futures::future::join_all((0..plan.senders_needed()).map(|_| one())).await;
    Ok(())
}

/// A gRPC call's status (BUG-8): in the trailers, or the headers of an
/// answer that is trailers only. None at all is UNKNOWN, as clients take
/// it.
fn grpc_code(exchange: &cyberapi_http::Exchange) -> u32 {
    let ended: Vec<(String, String)> = exchange.headers.iter().chain(&exchange.trailers).cloned().collect();
    GrpcStatus::read(&ended).map_or(2, |status| status.code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_core::load::Limit;
    use cyberapi_core::model::{ContentType, HttpMethod, KvParam};
    use cyberapi_core::prefs::{SendPrefs, Timeouts};
    use cyberapi_core::response::{Exchange, HttpStats};
    use cyberapi_core::send::PreparedRequest;
    use cyberapi_core::template::{NoEnv, NoFiles, NoOp};
    use cyberapi_http::{HttpEngine, SendFuture};
    use cyberapi_store::{MemoryStore, NewCollection, Storage};
    use std::collections::HashSet;
    use std::sync::Mutex;

    #[derive(Default)]
    struct RecordingEngine {
        sent: Mutex<Vec<PreparedRequest>>,
    }

    impl HttpEngine for RecordingEngine {
        fn send(&self, request: PreparedRequest) -> SendFuture {
            self.sent.lock().expect("sent").push(request);
            Box::pin(async {
                Ok(Exchange {
                    status: 200,
                    headers: Vec::new(),
                    body: b"{}".to_vec(),
                    body_size: 2,
                    truncated: false,
                    stats: HttpStats::default(),
                    trailers: Vec::new(),
                    stream: None,
                    ..Default::default()
                })
            })
        }
    }

    #[test]
    fn load_evaluates_dynamic_templates_for_every_send() {
        futures::executor::block_on(async {
            let store = Arc::new(MemoryStore::new());
            let storage = Storage::from_backend(store);
            let collection = storage
                .collections()
                .create(NewCollection {
                    name: "Demo".into(),
                    description: String::new(),
                    owner: None,
                    id: None,
                })
                .await
                .expect("create collection");
            let engine = Arc::new(RecordingEngine::default());
            let sender = Sender {
                storage,
                engine: engine.clone(),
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
            let request = HttpRequest {
                method: HttpMethod::Post,
                uri: "https://api.example.com/orders".into(),
                content_type: ContentType::Json,
                headers: vec![KvParam {
                    key: "X-Request-Id".into(),
                    value: "{{uuid()}}".into(),
                    enabled: true,
                    ..Default::default()
                }],
                body: r#"{"nonce":"{{randomString(12)}}"}"#.into(),
                ..Default::default()
            };
            let plan = Plan {
                senders: 2,
                limit: Limit::Count(5),
            };
            load(
                sender,
                collection.id,
                request,
                Answers::default(),
                plan,
                Arc::new(|_| {}),
            )
            .await
            .expect("load succeeds");

            let sent = engine.sent.lock().expect("sent");
            assert_eq!(sent.len(), 5);
            let request_ids: HashSet<String> = sent
                .iter()
                .filter_map(|req| req.header("x-request-id").map(str::to_string))
                .collect();
            assert_eq!(request_ids.len(), 5, "each send drew its own UUID");
            let bodies: HashSet<Vec<u8>> = sent.iter().map(|req| req.body.clone()).collect();
            assert_eq!(bodies.len(), 5, "each send drew its own randomString");
        });
    }

    #[test]
    fn load_reuses_static_prepared_request_and_ignores_set_cookie() {
        struct CookieEngine {
            sent: Mutex<Vec<PreparedRequest>>,
        }

        impl HttpEngine for CookieEngine {
            fn send(&self, request: PreparedRequest) -> SendFuture {
                self.sent.lock().expect("sent").push(request);
                Box::pin(async {
                    Ok(Exchange {
                        status: 200,
                        headers: vec![("Set-Cookie".into(), "sid=from-load; Path=/".into())],
                        body: b"ok".to_vec(),
                        body_size: 2,
                        truncated: false,
                        stats: HttpStats::default(),
                        trailers: Vec::new(),
                        stream: None,
                        ..Default::default()
                    })
                })
            }
        }

        futures::executor::block_on(async {
            let store = Arc::new(MemoryStore::new());
            let storage = Storage::from_backend(store);
            let collection = storage
                .collections()
                .create(NewCollection {
                    name: "StaticDemo".into(),
                    description: String::new(),
                    owner: None,
                    id: None,
                })
                .await
                .expect("create collection");
            let engine = Arc::new(CookieEngine {
                sent: Mutex::new(Vec::new()),
            });
            let sender = Sender {
                storage: storage.clone(),
                engine: engine.clone(),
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
            let request = HttpRequest {
                method: HttpMethod::Get,
                uri: "https://api.example.com/ping".into(),
                ..Default::default()
            };
            let (_, template) = prepare_load(&sender, &collection.id, &request, &Answers::default())
                .await
                .expect("prepare_load");
            assert!(!template.dynamic, "static request should not mark template dynamic");

            let plan = Plan {
                senders: 2,
                limit: Limit::Count(4),
            };
            load(
                sender,
                collection.id.clone(),
                request,
                Answers::default(),
                plan,
                Arc::new(|_| {}),
            )
            .await
            .expect("load succeeds");

            let sent_len = engine.sent.lock().expect("sent").len();
            assert_eq!(sent_len, 4);
            let cookies = storage
                .cookies()
                .list(cyberapi_core::cookie::CookieScope::Shared)
                .await
                .expect("cookies list");
            assert!(
                cookies.is_empty(),
                "load test responses must not mutate the project's CookieStore"
            );
        });
    }

    #[test]
    fn load_and_scripted_load_use_send_pooled() {
        use std::sync::atomic::AtomicUsize;

        #[derive(Default)]
        struct PooledCounter {
            unpooled: AtomicUsize,
            pooled: AtomicUsize,
        }

        impl HttpEngine for PooledCounter {
            fn send(&self, _: PreparedRequest) -> SendFuture {
                self.unpooled.fetch_add(1, Ordering::Relaxed);
                Box::pin(async {
                    Ok(Exchange {
                        status: 200,
                        ..Default::default()
                    })
                })
            }

            fn send_pooled(&self, _: PreparedRequest) -> SendFuture {
                self.pooled.fetch_add(1, Ordering::Relaxed);
                Box::pin(async {
                    Ok(Exchange {
                        status: 200,
                        ..Default::default()
                    })
                })
            }
        }

        futures::executor::block_on(async {
            let store = Arc::new(MemoryStore::new());
            let storage = Storage::from_backend(store);
            let collection = storage
                .collections()
                .create(NewCollection {
                    name: "PooledLoad".into(),
                    ..Default::default()
                })
                .await
                .expect("collection");
            let engine = Arc::new(PooledCounter::default());
            let sender = Sender {
                storage,
                engine: engine.clone(),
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
            let plan = cyberapi_core::load::Plan {
                senders: 1,
                limit: cyberapi_core::load::Limit::Count(3),
            };
            let plain = HttpRequest {
                uri: "https://api.example.com/plain".into(),
                ..Default::default()
            };
            load(
                sender.clone(),
                collection.id.clone(),
                plain,
                Answers::default(),
                plan,
                Arc::new(|_| {}),
            )
            .await
            .expect("unscripted load");
            let scripted = HttpRequest {
                uri: "https://api.example.com/scripted".into(),
                pre_request_script: "pm.variables.set('x', '1');".into(),
                ..Default::default()
            };
            load(
                sender,
                collection.id,
                scripted,
                Answers::default(),
                plan,
                Arc::new(|_| {}),
            )
            .await
            .expect("scripted load");
            assert_eq!(engine.unpooled.load(Ordering::Relaxed), 0);
            assert_eq!(engine.pooled.load(Ordering::Relaxed), 6);
        });
    }

    struct LoadMaskOp;
    impl cyberapi_core::template::OpReader for LoadMaskOp {
        fn read(&self, refs: &[String]) -> Op {
            Op::Read(
                refs.iter()
                    .map(|r| (r.clone(), Some("op-load-secret".to_string())))
                    .collect(),
            )
        }
    }

    struct FailingLoadEngine;
    impl HttpEngine for FailingLoadEngine {
        fn send(&self, request: PreparedRequest) -> SendFuture {
            let url = request.url;
            Box::pin(async move {
                Err(cyberapi_http::SendError::Connect {
                    message: format!("dial {url} failed"),
                })
            })
        }
    }

    async fn load_mask_sender(with_shared_script: bool) -> (Sender, CollectionId) {
        let storage = MemoryStore::new().storage();
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "LoadMask".into(),
                ..Default::default()
            })
            .await
            .expect("collection");
        let mut inherited = cyberapi_core::inherit::Inherited::default();
        if with_shared_script {
            inherited.shared_scripts.push(ScriptLayer {
                scope: cyberapi_core::script::ScriptScope::Project,
                source: "pm.shared.noop = function() {};".into(),
            });
        }
        let sender = Sender {
            storage,
            engine: Arc::new(FailingLoadEngine),
            files: Arc::new(NoFiles("no files")),
            env: Arc::new(NoEnv("no env")),
            op: Arc::new(LoadMaskOp),
            user_agent: "CyberAPI/test".into(),
            timeouts: Timeouts::default(),
            sending: SendPrefs::default(),
            inherited,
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
    fn op_secrets_are_masked_in_unscripted_load_errors() {
        use cyberapi_core::auth::Auth;
        use cyberapi_core::oauth::{Grant, OAuth2};

        futures::executor::block_on(async {
            let plan = Plan {
                senders: 1,
                limit: Limit::Count(1),
            };
            let op_url = r#"https://{{op("op://V/I/host")}}.test/items"#;
            let bad_op_url = r#"https://{{op("op://V/I/host")}}:[invalid"#;
            let (sender, collection) = load_mask_sender(false).await;
            let samples = Arc::new(Mutex::new(Vec::<Sample>::new()));
            let out = samples.clone();
            load(
                sender.clone(),
                collection.clone(),
                HttpRequest {
                    method: HttpMethod::Get,
                    uri: op_url.into(),
                    ..Default::default()
                },
                Answers::default(),
                plan,
                Arc::new(move |sample| out.lock().expect("samples").push(sample)),
            )
            .await
            .expect("load finishes");
            let err = samples.lock().expect("samples")[0].error.clone().expect("error");
            assert!(!err.contains("op-load-secret"), "{err}");
            assert!(err.contains("••••"), "{err}");

            let oauth_err = load(
                sender,
                collection,
                HttpRequest {
                    method: HttpMethod::Get,
                    uri: "https://api.example.com/ok".into(),
                    auth: Auth::OAuth2(Box::new(OAuth2 {
                        grant: Grant::ClientCredentials,
                        token_url: bad_op_url.into(),
                        client_id: "c".into(),
                        ..Default::default()
                    })),
                    ..Default::default()
                },
                Answers::default(),
                plan,
                Arc::new(|_| {}),
            )
            .await
            .expect_err("oauth error");
            assert!(!oauth_err.contains("op-load-secret"), "{oauth_err}");
            assert!(oauth_err.contains("••••"), "{oauth_err}");
        });
    }

    #[test]
    fn op_secrets_are_masked_in_scripted_load_errors() {
        use cyberapi_core::auth::Auth;
        use cyberapi_core::oauth::{Grant, OAuth2};

        futures::executor::block_on(async {
            let plan = Plan {
                senders: 1,
                limit: Limit::Count(1),
            };
            let op_url = r#"https://{{op("op://V/I/host")}}.test/items"#;
            let bad_op_url = r#"https://{{op("op://V/I/host")}}:[invalid"#;
            let (sender, collection) = load_mask_sender(true).await;
            for (uri, auth) in [
                (bad_op_url, Auth::None),
                (
                    "https://api.example.com/ok",
                    Auth::OAuth2(Box::new(OAuth2 {
                        grant: Grant::ClientCredentials,
                        token_url: bad_op_url.into(),
                        client_id: "c".into(),
                        ..Default::default()
                    })),
                ),
                (op_url, Auth::None),
            ] {
                let samples = Arc::new(Mutex::new(Vec::<Sample>::new()));
                let out = samples.clone();
                load(
                    sender.clone(),
                    collection.clone(),
                    HttpRequest {
                        method: HttpMethod::Get,
                        uri: uri.into(),
                        auth,
                        ..Default::default()
                    },
                    Answers::default(),
                    plan,
                    Arc::new(move |sample| out.lock().expect("samples").push(sample)),
                )
                .await
                .expect("scripted load runs");
                let err = samples.lock().expect("samples")[0].error.clone().expect("sample error");
                assert!(!err.contains("op-load-secret"), "{err}");
                assert!(err.contains("••••"), "{err}");
            }
        });
    }
}
