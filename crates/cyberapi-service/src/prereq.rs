//! Automatic execution of missing prerequisite APIs referenced by `{{get(...)}}` / `{{g(...)}}`.

use crate::send::{SendFailure, Sender, send_detailed_inner};
use crate::send_scripts::{
    SendInnerOptions, SendMeta, SendOptions, merge_variables, resolve_variables, runtime_from_pairs,
};
use cyberapi_core::graphql_ws::is_socket_url;
use cyberapi_core::grpc::GrpcBody;
use cyberapi_core::inherit::inherited;
use cyberapi_core::model::{ContentType, HttpMethod, HttpRequest};
use cyberapi_core::response::HttpResponse;
use cyberapi_core::script::RuntimeValues;
use cyberapi_core::send::{needs, preview_uri};
use cyberapi_core::sync::OutlineAt;
use cyberapi_core::template::Answers;
use cyberapi_core::{CollectionId, ItemId};
use cyberapi_store::StoreError;
use std::collections::HashSet;
use tracing::debug;

/// Maximum recursive prerequisite execution depth.
pub(crate) const MAX_PREREQ_DEPTH: u8 = 4;

/// Inputs required to resolve and auto-execute missing prerequisite APIs.
pub(crate) struct PrereqArgs<'a> {
    pub base_sender: &'a Sender,
    pub runtime_sender: &'a Sender,
    pub collection: &'a CollectionId,
    pub needs_responses: &'a [String],
    pub existing_responses: &'a [HttpResponse],
    pub answers: &'a Answers,
    pub visited: &'a HashSet<ItemId>,
    pub depth: u8,
    pub pooled: bool,
}

/// Summary of auto-executed missing prerequisites and any session runtime deltas.
#[derive(Default)]
pub(crate) struct PrereqOutcome {
    pub ran_any: bool,
    pub runtime: Option<RuntimeValues>,
}

/// Runs any referenced API in `args.needs_responses` that has no stored response yet,
/// propagating session runtime mutations while guarding cycles and depth.
pub(crate) async fn execute_missing(args: PrereqArgs<'_>) -> Result<PrereqOutcome, SendFailure> {
    if args.depth >= MAX_PREREQ_DEPTH {
        return Ok(PrereqOutcome::default());
    }
    let missing = collect_missing(args.needs_responses, args.existing_responses, args.visited);
    if missing.is_empty() {
        return Ok(PrereqOutcome::default());
    }
    let Some(outline) = opt_store(args.base_sender.storage.tree().outline(args.collection.clone()).await)? else {
        return Ok(PrereqOutcome::default());
    };
    let tree_data = outline.outline.config(args.collection).tree();
    let mut current_runtime = runtime_from_pairs(&args.runtime_sender.runtime);
    let mut runtime_changed = false;
    let mut ran_any = false;

    for prereq_id in missing {
        let Some(head) = outline.outline.apis.iter().find(|api| api.id == prereq_id) else {
            continue;
        };
        if head.method == HttpMethod::WebSocket {
            continue;
        }
        let Some(setting) = opt_store(
            args.base_sender
                .storage
                .tree()
                .api(args.collection.clone(), prereq_id.clone())
                .await,
        )?
        else {
            continue;
        };
        if is_directly_unsendable(&setting.request) {
            continue;
        }
        let mut prereq_sender = args.base_sender.clone();
        prereq_sender.inherited = inherited(&tree_data, &prereq_id);
        prereq_sender.runtime = current_runtime.to_pairs();
        if should_skip_before_send(&prereq_sender, &outline, &setting.request, args.answers) {
            continue;
        }
        let mut next_visited = args.visited.clone();
        next_visited.insert(prereq_id.clone());
        match Box::pin(send_detailed_inner(
            prereq_sender,
            args.collection.clone(),
            prereq_id.clone(),
            setting.request,
            SendInnerOptions {
                options: SendOptions {
                    answers: args.answers.clone(),
                    watch: None,
                    values: &[],
                    meta: SendMeta {
                        api_name: setting.name,
                        iteration: 0,
                        iteration_count: 1,
                    },
                    raw_variables: None,
                },
                pooled: args.pooled,
                prereq_visited: next_visited,
                prereq_depth: args.depth + 1,
            },
        ))
        .await
        {
            Ok(outcome) => {
                ran_any = true;
                if outcome.runtime != current_runtime {
                    current_runtime = outcome.runtime;
                    runtime_changed = true;
                }
            }
            Err(SendFailure::Store { source }) => return Err(SendFailure::Store { source }),
            Err(err) => debug!("skipping prerequisite API {prereq_id}: {err}"),
        }
    }

    Ok(PrereqOutcome {
        ran_any,
        runtime: runtime_changed.then_some(current_runtime),
    })
}

fn collect_missing(
    needs_responses: &[String],
    existing_responses: &[HttpResponse],
    visited: &HashSet<ItemId>,
) -> Vec<ItemId> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in needs_responses {
        let id = ItemId::new(raw.as_str());
        if seen.insert(id.clone()) && !visited.contains(&id) && !existing_responses.iter().any(|resp| resp.api == id) {
            out.push(id);
        }
    }
    out
}

fn opt_store<T>(res: Result<T, StoreError>) -> Result<Option<T>, SendFailure> {
    match res {
        Ok(value) => Ok(Some(value)),
        Err(StoreError::NotFound { .. }) => Ok(None),
        Err(source) => Err(SendFailure::Store { source }),
    }
}

fn is_directly_unsendable(request: &HttpRequest) -> bool {
    request.method == HttpMethod::WebSocket
        || (request.method == HttpMethod::Grpc && GrpcBody::read(&request.body).client_streams())
        || (request.content_type == ContentType::GraphQl && is_socket_url(&request.uri))
}

fn should_skip_before_send(
    prereq_sender: &Sender,
    outline: &OutlineAt,
    request: &HttpRequest,
    answers: &Answers,
) -> bool {
    let base_vars = resolve_variables(&outline.outline.variables, prereq_sender);
    let merged = merge_variables(
        &base_vars,
        &prereq_sender.inherited,
        &request.variables,
        &prereq_sender.runtime,
        &[],
        &[],
    );
    if request.content_type == ContentType::GraphQl
        && is_socket_url(&preview_uri(request, &merged, &prereq_sender.inherited))
    {
        return true;
    }
    let prereq_needs = needs(request, &merged, &prereq_sender.inherited);
    !answers.unanswered(&prereq_needs.prompts).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        SendOutcome,
        send::{code, send_detailed},
        send_scripts::ScriptEngine,
    };
    use cyberapi_core::{
        assertions::{Extraction, Subject},
        code::CodeTarget,
        cookie::CookieScope,
        model::{FolderSettings, KvParam, VariableCategory},
        prefs::{SendPrefs, Timeouts},
        response::Exchange,
        secrets::{self, SecretValues},
        send::PreparedRequest,
        template::{NoEnv, NoFiles, NoOp},
    };
    use cyberapi_http::{HttpEngine, SendError, SendFuture};
    use cyberapi_store::{MemoryStore, NewCollection, NewVariable};
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
    };

    type Handler = Box<dyn Fn(&PreparedRequest) -> Result<Exchange, SendError> + Send + Sync>;

    #[derive(Default)]
    struct RouteEngine {
        routes: Mutex<HashMap<String, Handler>>,
        sent: Mutex<Vec<PreparedRequest>>,
    }

    impl RouteEngine {
        fn route(&self, url: &str, f: impl Fn(&PreparedRequest) -> Exchange + Send + Sync + 'static) {
            self.routes
                .lock()
                .expect("routes")
                .insert(url.into(), Box::new(move |r| Ok(f(r))));
        }

        fn route_json(&self, url: &str, body: &'static str) {
            self.route(url, move |_| json_ok(body));
        }

        fn sent_urls(&self) -> Vec<String> {
            self.sent.lock().expect("sent").iter().map(|r| r.url.clone()).collect()
        }
    }

    impl HttpEngine for RouteEngine {
        fn send(&self, request: PreparedRequest) -> SendFuture {
            let reply = self
                .routes
                .lock()
                .expect("routes")
                .get(&request.url)
                .map(|h| h(&request))
                .unwrap_or_else(|| {
                    Err(SendError::Http {
                        message: request.url.clone(),
                    })
                });
            self.sent.lock().expect("sent").push(request);
            Box::pin(async move { reply })
        }
    }

    fn block<F: std::future::Future>(f: F) -> F::Output {
        pollster::block_on(f)
    }

    struct Harness {
        engine: Arc<RouteEngine>,
        collection: CollectionId,
        sender: Sender,
    }

    impl Harness {
        fn new() -> Self {
            let storage = MemoryStore::new().storage();
            let engine = Arc::new(RouteEngine::default());
            let collection = block(storage.collections().create(NewCollection {
                name: "prereq-test".into(),
                ..Default::default()
            }))
            .expect("collection")
            .id;
            let sender = Sender {
                storage,
                engine: engine.clone(),
                files: Arc::new(NoFiles("none")),
                env: Arc::new(NoEnv("none")),
                op: Arc::new(NoOp("none")),
                user_agent: "CyberAPI/test".into(),
                timeouts: Timeouts::default(),
                sending: SendPrefs::default(),
                inherited: Default::default(),
                environment: None,
                tokens: Default::default(),
                secrets: SecretValues::default(),
                runtime: Vec::new(),
                cookie_scope: CookieScope::Shared,
                scripts: ScriptEngine::default(),
            };
            Self {
                engine,
                collection,
                sender,
            }
        }

        fn save_req(&self, id: &ItemId, req: HttpRequest) -> HttpRequest {
            let tree = self.sender.storage.tree();
            block(tree.save_request(self.collection.clone(), id.clone(), req))
                .expect("save")
                .request
        }

        fn add_api(&self, parent: Option<ItemId>, name: &str, req: HttpRequest) -> (ItemId, HttpRequest) {
            let tree = self.sender.storage.tree();
            let id = block(tree.create_api(self.collection.clone(), parent, name.into()))
                .expect("api")
                .item
                .id;
            (id.clone(), self.save_req(&id, req))
        }

        fn get_api(&self, name: &str, uri: &str, headers: Vec<KvParam>) -> (ItemId, HttpRequest) {
            self.add_api(
                None,
                name,
                HttpRequest {
                    uri: uri.into(),
                    headers,
                    ..Default::default()
                },
            )
        }

        fn send_ok(&self, id: ItemId, req: HttpRequest) -> SendOutcome {
            block(send_detailed(
                self.sender.clone(),
                self.collection.clone(),
                id,
                req,
                SendOptions::default(),
            ))
            .expect("send_detailed")
        }
    }

    fn json_ok(body: &str) -> Exchange {
        Exchange {
            status: 200,
            headers: vec![("content-type".into(), "application/json".into())],
            body: body.as_bytes().to_vec(),
            body_size: body.len() as u64,
            ..Default::default()
        }
    }

    fn kv(key: &str, value: &str) -> KvParam {
        KvParam {
            key: key.into(),
            value: value.into(),
            enabled: true,
            ..Default::default()
        }
    }

    #[test]
    fn auto_executes_missing_login_propagates_runtime_and_preserves_secret_masking() {
        let mut h = Harness::new();
        let vars = h.sender.storage.variables();
        let var = block(vars.create(NewVariable {
            collection: h.collection.clone(),
            category: VariableCategory::Custom,
            name: "SECRET_KEY".into(),
            value: String::new(),
            enabled: true,
            environment: None,
        }))
        .expect("secret");
        h.sender.secrets.0.insert(var.id, "top-secret-99".into());

        let tree = h.sender.storage.tree();
        let folder = block(tree.create_folder(h.collection.clone(), None, "auth".into()))
            .expect("folder")
            .item
            .id;
        let fset = FolderSettings {
            headers: vec![kv("X-Folder", "from-auth-folder")],
            ..Default::default()
        };
        block(tree.set_folder_settings(h.collection.clone(), folder.clone(), fset)).expect("folder settings");

        let (login_id, _) = h.add_api(
            Some(folder),
            "login",
            HttpRequest {
                uri: "https://api.test/login".into(),
                headers: vec![kv("X-Api-Key", "{{SECRET_KEY}}")],
                extractions: vec![Extraction {
                    name: "session_rt".into(),
                    subject: Subject::Json,
                    target: "$.rt".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        let (me_id, me_req) = h.get_api(
            "me",
            "https://api.test/me",
            vec![
                kv("Authorization", &format!("Bearer {{{{get({login_id}, token)}}}}")),
                kv("X-Runtime", "{{session_rt}}"),
                kv("X-Secret-Copy", "{{SECRET_KEY}}"),
            ],
        );
        h.engine.route("https://api.test/login", |req| {
            assert!(
                req.header("X-Folder") == Some("from-auth-folder") && req.header("X-Api-Key") == Some("top-secret-99")
            );
            json_ok(r#"{"token":"tok-1","rt":"rt-val","echo":"top-secret-99"}"#)
        });
        h.engine.route("https://api.test/me", |req| {
            assert!(req.header("Authorization") == Some("Bearer tok-1") && req.header("X-Runtime") == Some("rt-val"));
            assert_eq!(req.header("X-Secret-Copy"), Some("top-secret-99"));
            json_ok(r#"{"user":"alice"}"#)
        });

        let out = h.send_ok(me_id.clone(), me_req.clone());
        assert!(out.runtime_changed && out.runtime.get("session_rt") == Some("rt-val"));
        assert_eq!(sent_hdr(&out.response, "X-Secret-Copy"), Some(secrets::MASK));
        let hist = block(h.sender.storage.history().latest(h.collection.clone(), vec![login_id])).expect("latest");
        assert_eq!((hist.len(), sent_hdr(&hist[0], "X-Api-Key")), (1, Some(secrets::MASK)));
        assert_eq!(h.engine.sent_urls().len(), 2);

        h.sender.runtime = out.runtime.to_pairs();
        h.send_ok(me_id, me_req);
        assert_eq!(h.engine.sent_urls().len(), 3);
    }

    fn sent_hdr<'a>(resp: &'a HttpResponse, name: &str) -> Option<&'a str> {
        resp.sent
            .as_ref()?
            .headers
            .iter()
            .find(|h| h.name == name)
            .map(|h| h.value.as_str())
    }

    #[test]
    fn auto_executes_two_hop_chain_and_enforces_max_depth() {
        let h = Harness::new();
        let (c_id, _) = h.get_api("c", "https://api.test/c", vec![]);
        let (b_id, _) = h.get_api(
            "b",
            "https://api.test/b",
            vec![kv("X-C", &format!("{{{{g({c_id}, seed)}}}}"))],
        );
        let (a_id, a_req) = h.get_api(
            "a",
            "https://api.test/a",
            vec![kv("X-B", &format!("{{{{get({b_id}, mid)}}}}"))],
        );
        h.engine.route_json("https://api.test/c", r#"{"seed":"s0"}"#);
        h.engine.route("https://api.test/b", |req| {
            json_ok(&format!(r#"{{"mid":"mid-{}"}}"#, req.header("X-C").unwrap_or_default()))
        });
        h.engine.route("https://api.test/a", |req| {
            assert_eq!(req.header("X-B"), Some("mid-s0"));
            json_ok(r#"{"ok":true}"#)
        });
        assert_eq!(h.send_ok(a_id, a_req).response.status, Some(200));
        assert_eq!(
            h.engine.sent_urls(),
            ["https://api.test/c", "https://api.test/b", "https://api.test/a"]
        );

        let (mut prev, mut last_req) = (None::<ItemId>, HttpRequest::default());
        for idx in 0..=5 {
            let hdrs = prev
                .as_ref()
                .map(|p| vec![kv("X-P", &format!("{{{{get({p}, v)}}}}"))])
                .unwrap_or_default();
            let (id, req) = h.get_api(&format!("d{idx}"), &format!("https://api.test/d{idx}"), hdrs);
            h.engine.route_json(&format!("https://api.test/d{idx}"), r#"{"v":"1"}"#);
            (prev, last_req) = (Some(id), req);
        }
        h.engine.sent.lock().expect("sent").clear();
        h.send_ok(prev.expect("last"), last_req);
        let hits = h.engine.sent_urls();
        assert!(!hits.iter().any(|u| u.ends_with("/d0")) && hits.iter().any(|u| u.ends_with("/d1")));
        assert_eq!(hits.len(), 5);
    }

    #[test]
    fn cycle_terminates_cleanly_and_code_never_sends() {
        let h = Harness::new();
        let (a_id, _) = h.add_api(None, "a", HttpRequest::default());
        let (b_id, _) = h.add_api(None, "b", HttpRequest::default());
        let mk = |uri: &str, k: &str, id: &ItemId| HttpRequest {
            uri: uri.into(),
            headers: vec![kv(k, &format!("{{{{get({id}, val)}}}}"))],
            ..Default::default()
        };
        let a_req = h.save_req(&a_id, mk("https://api.test/cycle-a", "X-From-B", &b_id));
        h.save_req(&b_id, mk("https://api.test/cycle-b", "X-From-A", &a_id));

        let curl = block(code(
            h.sender.clone(),
            h.collection.clone(),
            a_req.clone(),
            Answers::default(),
            CodeTarget::Curl,
        ))
        .expect("code");
        assert!(curl.contains("https://api.test/cycle-a") && h.engine.sent_urls().is_empty());

        h.engine.route_json("https://api.test/cycle-b", r#"{"val":"from-b"}"#);
        h.engine.route("https://api.test/cycle-a", |req| {
            assert_eq!(req.header("X-From-B"), Some("from-b"));
            json_ok(r#"{"val":"from-a"}"#)
        });
        assert_eq!(h.send_ok(a_id, a_req).response.status, Some(200));
        assert_eq!(
            h.engine.sent_urls(),
            ["https://api.test/cycle-b", "https://api.test/cycle-a"]
        );
    }

    #[test]
    fn skips_non_auto_runnable_prerequisites_gracefully() {
        use cyberapi_core::grpc::{self, Definitions};
        use prost::Message as _;
        let h = Harness::new();
        let file = prost_types::FileDescriptorProto {
            name: Some("s.proto".into()),
            package: Some("s".into()),
            syntax: Some("proto3".into()),
            message_type: vec![prost_types::DescriptorProto {
                name: Some("Ask".into()),
                ..Default::default()
            }],
            service: vec![prost_types::ServiceDescriptorProto {
                name: Some("S".into()),
                method: vec![prost_types::MethodDescriptorProto {
                    name: Some("Upload".into()),
                    input_type: Some(".s.Ask".into()),
                    output_type: Some(".s.Ask".into()),
                    client_streaming: Some(true),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        let defs =
            Definitions::decode(&prost_types::FileDescriptorSet { file: vec![file] }.encode_to_vec()).expect("defs");
        let grpc_body = GrpcBody {
            service: "s.S".into(),
            method: "Upload".into(),
            message: "{}".into(),
            descriptors: defs.kept_for("s.S").expect("kept"),
            source: grpc::FROM_REFLECTION.into(),
        }
        .to_body();
        let mut hdrs = vec![kv("X-Missing", "{{get(does-not-exist, tok)}}")];
        let reqs = [
            HttpRequest {
                method: HttpMethod::WebSocket,
                uri: "wss://api.test/ws".into(),
                ..Default::default()
            },
            HttpRequest {
                method: HttpMethod::Grpc,
                uri: "grpc://s.test:50051".into(),
                body: grpc_body,
                ..Default::default()
            },
            HttpRequest {
                method: HttpMethod::Post,
                content_type: ContentType::GraphQl,
                uri: "wss://api.test/graphql".into(),
                ..Default::default()
            },
            HttpRequest {
                uri: "https://api.test/otp".into(),
                headers: vec![kv("X-Otp", "{{prompt('OTP')}}")],
                ..Default::default()
            },
        ];
        for (i, req) in reqs.into_iter().enumerate() {
            let (id, _) = h.add_api(None, &format!("skip-{i}"), req);
            hdrs.push(kv(&format!("X-{i}"), &format!("{{{{get({id}, tok)}}}}")));
        }
        let (parent_id, parent_req) = h.get_api("parent", "https://api.test/parent", hdrs);
        h.engine.route_json("https://api.test/parent", r#"{"ok":true}"#);
        assert_eq!(h.send_ok(parent_id, parent_req).response.status, Some(200));
        assert_eq!(h.engine.sent_urls(), ["https://api.test/parent"]);
    }
}
