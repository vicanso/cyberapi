//! Integration tests verifying `A5` pre/post script execution across
//! `send_detailed`, `run_with_options`, `load`, and `mcp`.

use cyberapi_core::assertions::{Extraction, Subject};
use cyberapi_core::inherit::inherited;
use cyberapi_core::load::{Limit, Plan};
use cyberapi_core::model::{
    ContentType, FolderSettings, HttpMethod, HttpRequest, KvParam, ProjectSettings, VariableCategory,
};
use cyberapi_core::prefs::{SendPrefs, Timeouts};
use cyberapi_core::response::{Exchange, HttpStats};
use cyberapi_core::run::RunOptions;
use cyberapi_core::script::RuntimeValues;
use cyberapi_core::secrets::SecretValues;
use cyberapi_core::send::PreparedRequest;
use cyberapi_core::template::{Answers, NoEnv, NoFiles, NoOp, Op, OpReader};
use cyberapi_http::{HttpEngine, SendFuture};
use cyberapi_service::mcp::{execute_send_api, get_api, prepare_send_api};
use cyberapi_service::{RunStep, ScriptEngine, SendFailure, SendMeta, SendOptions, Sender, load, run_with_options};
use cyberapi_store::{MemoryStore, NewCollection, NewVariable, Storage};
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct MockEngine {
    sent: Mutex<Vec<PreparedRequest>>,
    routes: Mutex<HashMap<String, (u16, String)>>,
    calls: AtomicUsize,
}

impl MockEngine {
    fn route(&self, url: &str, status: u16, body: &str) {
        self.routes
            .lock()
            .expect("routes")
            .insert(url.to_string(), (status, body.to_string()));
    }
}

impl HttpEngine for MockEngine {
    fn send(&self, request: PreparedRequest) -> SendFuture {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let url = request.url.clone();
        self.sent.lock().expect("sent").push(request);
        let (status, body) = self
            .routes
            .lock()
            .expect("routes")
            .get(&url)
            .cloned()
            .unwrap_or((200, "{}".to_string()));
        Box::pin(async move {
            Ok(Exchange {
                status,
                headers: vec![("content-type".into(), "application/json".into())],
                body: body.into_bytes(),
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

fn make_sender(storage: &Storage, engine: Arc<dyn HttpEngine>) -> Sender {
    Sender {
        storage: storage.clone(),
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
        scripts: ScriptEngine::default(),
    }
}

#[test]
fn pre_script_mutates_request_and_templates_and_post_script_reads_extraction_with_masking() {
    pollster::block_on(async {
        let storage = MemoryStore::new().storage();
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "Demo".into(),
                ..Default::default()
            })
            .await
            .expect("collection");
        let secret_var = storage
            .variables()
            .create(NewVariable {
                collection: collection.id.clone(),
                category: VariableCategory::Environment,
                name: "API_SECRET".into(),
                value: String::new(),
                enabled: true,
                environment: None,
            })
            .await
            .expect("secret var");
        storage
            .variables()
            .create(NewVariable {
                collection: collection.id.clone(),
                category: VariableCategory::GlobalRequestHeader,
                name: "X-Remove-Me".into(),
                value: "drop".into(),
                enabled: true,
                environment: None,
            })
            .await
            .expect("global header");
        storage
            .tree()
            .set_project_settings(
                collection.id.clone(),
                ProjectSettings {
                    secret_variables: vec![secret_var.id.clone()],
                    pre_request_script: "pm.variables.set('fromProject', 'proj-1');".into(),
                    ..Default::default()
                },
            )
            .await
            .expect("project settings");
        storage
            .prefs()
            .set_secret_values(
                collection.id.clone(),
                SecretValues(BTreeMap::from([(secret_var.id.clone(), "TOPSECRET99".to_string())])),
            )
            .await
            .expect("secrets");

        let api = storage
            .tree()
            .create_api(collection.id.clone(), None, "orders".into())
            .await
            .expect("api");
        let engine = Arc::new(MockEngine::default());
        engine.route("https://api.test/orders?from=pre", 200, r#"{"orderToken":"tok-777"}"#);

        let data = storage.tree().load(collection.id.clone()).await.expect("tree");
        let request = HttpRequest {
            method: HttpMethod::Post,
            uri: "https://api.test/orders".into(),
            content_type: ContentType::Json,
            body: r#"{"proj":"{{value(fromProject)}}","sig":"{{value(sig)}}"}"#.into(),
            extractions: vec![Extraction {
                name: "extractedTok".into(),
                subject: Subject::Json,
                target: "$.orderToken".into(),
                ..Default::default()
            }],
            pre_request_script: r#"
                const sec = pm.variables.get('API_SECRET');
                const hmac = CryptoJS.HmacSHA256('payload', sec).toString(CryptoJS.enc.Hex);
                pm.variables.set('sig', hmac);
                pm.request.headers.remove('X-Remove-Me');
                pm.request.headers.upsert({ key: 'X-Sig', value: hmac });
                pm.request.url.query.add({ key: 'from', value: 'pre' });
                console.log('pre secret leak:', sec);
            "#
            .into(),
            post_response_script: r#"
                const tok = pm.variables.get('extractedTok');
                pm.variables.set('afterPost', tok + '-post');
                pm.test('extracted available to post', () => {
                    pm.expect(tok).to.equal('tok-777');
                });
                console.log('post tok:', tok, pm.variables.get('API_SECRET'));
            "#
            .into(),
            ..Default::default()
        };

        let mut sender = make_sender(&storage, engine.clone());
        sender.inherited = inherited(&data, &api.item.id);
        sender.secrets = SecretValues(BTreeMap::from([(secret_var.id, "TOPSECRET99".into())]));

        let outcome = cyberapi_service::send_detailed(
            sender,
            collection.id.clone(),
            api.item.id.clone(),
            request.clone(),
            SendOptions {
                meta: SendMeta {
                    api_name: "orders".into(),
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .await
        .expect("send succeeds");

        let sent = &engine.sent.lock().expect("sent")[0];
        assert_eq!(sent.url, "https://api.test/orders?from=pre");
        assert!(sent.header("x-remove-me").is_none());
        let expected_sig = sent.header("x-sig").expect("x-sig set");
        assert_eq!(expected_sig.len(), 64);
        assert!(
            String::from_utf8_lossy(&sent.body).contains("proj-1"),
            "project pre-script var rendered"
        );
        assert!(
            String::from_utf8_lossy(&sent.body).contains(expected_sig),
            "api pre-script var rendered into body"
        );
        // Stored HttpResponse.request must keep original unsent query/headers (no pre-script pollution).
        assert!(outcome.response.request.query.is_empty());
        assert_eq!(outcome.extracted, vec![("extractedTok".into(), "tok-777".into())]);
        assert!(outcome.runtime_changed);
        assert_eq!(outcome.runtime.get("extractedTok"), Some("tok-777"));
        assert_eq!(outcome.runtime.get("afterPost"), Some("tok-777-post"));
        assert!(
            outcome
                .response
                .script_tests
                .iter()
                .all(|t| t.passed && t.name == "extracted available to post"),
            "{:?}",
            outcome.response.script_tests
        );
        let logs = outcome
            .response
            .script_logs
            .iter()
            .map(|l| l.message.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!logs.contains("TOPSECRET99"), "secret leaked in script logs: {logs}");
        assert!(logs.contains(cyberapi_core::secrets::MASK), "{logs}");
    });
}

#[test]
fn pre_script_error_rolls_back_runtime_and_skips_http_and_history() {
    pollster::block_on(async {
        let storage = MemoryStore::new().storage();
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "Rollback".into(),
                ..Default::default()
            })
            .await
            .expect("collection");
        let api = storage
            .tree()
            .create_api(collection.id.clone(), None, "broken".into())
            .await
            .expect("api");
        let engine = Arc::new(MockEngine::default());
        let mut sender = make_sender(&storage, engine.clone());
        sender.runtime = vec![("kept".into(), "before".into())];
        let request = HttpRequest {
            uri: "https://api.test/fail".into(),
            pre_request_script: r#"
                console.log('before crash');
                pm.variables.set('kept', 'dirty');
                throw new Error('boom pre');
            "#
            .into(),
            ..Default::default()
        };

        let err = cyberapi_service::send_detailed(
            sender,
            collection.id.clone(),
            api.item.id.clone(),
            request,
            SendOptions::default(),
        )
        .await
        .expect_err("pre script fails");
        match err {
            SendFailure::PreScript { failure } => {
                assert!(failure.error.message.contains("boom pre"), "{}", failure.error);
                assert_eq!(failure.logs.len(), 1);
                assert!(failure.logs[0].message.contains("before crash"));
            }
            other => panic!("expected PreScript failure, got {other:?}"),
        }
        assert_eq!(engine.calls.load(Ordering::Relaxed), 0, "HTTP must not be sent");
        assert!(
            storage
                .history()
                .list(collection.id, api.item.id)
                .await
                .expect("history")
                .is_empty(),
            "failed pre-script must not write history"
        );
    });
}

#[test]
fn runner_threads_runtime_without_polluting_from_csv_rows_and_fails_on_script_test() {
    pollster::block_on(async {
        let storage = MemoryStore::new().storage();
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "Runner".into(),
                ..Default::default()
            })
            .await
            .expect("collection");
        let a = storage
            .tree()
            .create_api(collection.id.clone(), None, "step1".into())
            .await
            .expect("a");
        let b = storage
            .tree()
            .create_api(collection.id.clone(), None, "step2".into())
            .await
            .expect("b");
        let engine = Arc::new(MockEngine::default());
        let mut sender = make_sender(&storage, engine.clone());
        sender.runtime = vec![("init".into(), "yes".into())];

        let steps = vec![
            RunStep {
                api: a.item.id.clone(),
                name: "step1".into(),
                request: HttpRequest {
                    uri: "https://api.test/s1".into(),
                    query: vec![KvParam {
                        key: "row".into(),
                        value: "{{value(rowOnly)}}".into(),
                        enabled: true,
                        ..Default::default()
                    }],
                    post_response_script: r#"
                        pm.variables.set('fromStep1', pm.variables.get('rowOnly'));
                    "#
                    .into(),
                    ..Default::default()
                },
                inherited: Default::default(),
                condition: Default::default(),
            },
            RunStep {
                api: b.item.id.clone(),
                name: "step2".into(),
                request: HttpRequest {
                    uri: "https://api.test/s2".into(),
                    query: vec![KvParam {
                        key: "next".into(),
                        value: "{{value(fromStep1)}}".into(),
                        enabled: true,
                        ..Default::default()
                    }],
                    post_response_script: r#"
                        pm.test('fails cleanly', () => pm.response.to.have.status(201));
                    "#
                    .into(),
                    ..Default::default()
                },
                inherited: Default::default(),
                condition: Default::default(),
            },
        ];
        let results = Arc::new(Mutex::new(Vec::new()));
        let rec = results.clone();
        run_with_options(
            sender,
            collection.id,
            steps,
            vec![vec![("rowOnly".into(), "csv-val".into())]],
            Answers::default(),
            RunOptions::default(),
            Arc::new(|_| Box::pin(async {})),
            Arc::new(move |r| rec.lock().expect("results").push(r)),
        )
        .await;

        let results = results.lock().expect("results");
        assert_eq!(results.len(), 2);
        assert!(results[0].held());
        assert!(!results[1].held(), "failed pm.test makes step fail");
        assert_eq!(results[1].runtime.get("fromStep1"), Some("csv-val"));
        assert_eq!(
            results[1].runtime.get("rowOnly"),
            None,
            "CSV/JSON row vars must never leak into persisted RuntimeValues"
        );
        let sent = engine.sent.lock().expect("sent");
        assert_eq!(sent[1].url, "https://api.test/s2?next=csv-val");
    });
}

#[test]
fn load_runs_pre_script_read_only_per_virtual_request() {
    pollster::block_on(async {
        let storage = MemoryStore::new().storage();
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "Load".into(),
                ..Default::default()
            })
            .await
            .expect("collection");
        let engine = Arc::new(MockEngine::default());
        let mut sender = make_sender(&storage, engine.clone());
        sender.runtime = vec![("base".into(), "v1".into())];
        let request = HttpRequest {
            uri: "https://api.test/load".into(),
            query: vec![KvParam {
                key: "tag".into(),
                value: "{{value(tag)}}".into(),
                enabled: true,
                ..Default::default()
            }],
            pre_request_script: r#"
                pm.variables.set('tag', pm.variables.get('base') + '-' + pm.variables.replaceIn('{{$randomInt}}'));
            "#
            .into(),
            post_response_script: "throw new Error('post must not run during load');".into(),
            ..Default::default()
        };
        let samples = Arc::new(Mutex::new(Vec::new()));
        let collected = samples.clone();
        load(
            sender,
            collection.id.clone(),
            request,
            Answers::default(),
            Plan {
                senders: 2,
                limit: Limit::Count(4),
                ..Default::default()
            },
            Arc::new(move |sample| collected.lock().expect("samples").push(sample)),
        )
        .await
        .expect("load runs");
        {
            let samples = samples.lock().expect("samples");
            assert_eq!(samples.len(), 4);
            assert!(samples.iter().all(|s| s.error.is_none() && s.status == Some(200)));
            let sent = engine.sent.lock().expect("sent");
            assert!(
                sent.iter()
                    .all(|req| req.url.starts_with("https://api.test/load?tag=v1-"))
            );
        }
        assert_eq!(
            storage.prefs().runtime_values(collection.id).await.expect("prefs"),
            RuntimeValues::default(),
            "load tests must never persist runtime values"
        );
    });
}

#[test]
fn mcp_exposes_scripts_and_persists_runtime_values_on_send() {
    pollster::block_on(async {
        let storage = MemoryStore::new().storage();
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "McpShop".into(),
                ..Default::default()
            })
            .await
            .expect("collection");
        storage
            .tree()
            .set_project_settings(
                collection.id.clone(),
                ProjectSettings {
                    pre_request_script: "pm.variables.set('fromProj', 'yes');".into(),
                    ..Default::default()
                },
            )
            .await
            .expect("proj");
        let created = storage
            .tree()
            .create_api(collection.id.clone(), None, "ping".into())
            .await
            .expect("api");
        storage
            .tree()
            .save_request(
                collection.id.clone(),
                created.item.id.clone(),
                HttpRequest {
                    uri: "https://api.test/ping?p={{value(fromProj)}}".into(),
                    post_response_script: r#"
                        pm.variables.set('mcpTok', 'persisted');
                        pm.test('mcp ok', () => pm.response.to.have.status(200));
                        console.log('hi mcp');
                    "#
                    .into(),
                    ..Default::default()
                },
            )
            .await
            .expect("save");

        let args = json!({ "project": collection.id.as_str(), "api": created.item.id.as_str() });
        let info = get_api(&storage, &args).await.expect("get_api");
        assert!(info["postResponseScript"].as_str().unwrap_or("").contains("mcp ok"));
        assert_eq!(info["inheritedScripts"].as_array().map(Vec::len), Some(1));

        let engine: Arc<dyn HttpEngine> = Arc::new(MockEngine::default());
        let prepared = prepare_send_api(&storage, &args).await.expect("prepare");
        let reply = execute_send_api(&storage, engine, prepared).await.expect("send");
        assert_eq!(reply["scriptTests"][0]["passed"], json!(true));
        assert_eq!(reply["console"][0]["message"], json!("hi mcp"));
        let stored = storage.prefs().runtime_values(collection.id).await.expect("runtime");
        assert_eq!(stored.get("mcpTok"), Some("persisted"));
    });
}

#[test]
fn shared_scripts_work_across_send_code_run_and_load_with_builtin_priority() {
    pollster::block_on(async {
        let storage = MemoryStore::new().storage();
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "SharedShop".into(),
                ..Default::default()
            })
            .await
            .expect("collection");
        let secret_var = storage
            .variables()
            .create(NewVariable {
                collection: collection.id.clone(),
                category: VariableCategory::Custom,
                name: "SHARED_SECRET".into(),
                value: String::new(),
                enabled: true,
                environment: None,
            })
            .await
            .expect("secret var");
        storage
            .tree()
            .set_project_settings(
                collection.id.clone(),
                ProjectSettings {
                    secret_variables: vec![secret_var.id.clone()],
                    shared_script: r#"
                        export function wrap(s) { return "p:" + s; }
                        export function sign(v) { return "proj-" + v; }
                        export function uuid() { return "SHADOWED"; }
                        export function boom(x) { throw new Error("leaked " + x); }
                    "#
                    .into(),
                    ..Default::default()
                },
            )
            .await
            .expect("project settings");
        let folder = storage
            .tree()
            .create_folder(collection.id.clone(), None, "Auth".into())
            .await
            .expect("folder");
        storage
            .tree()
            .set_folder_settings(
                collection.id.clone(),
                folder.item.id.clone(),
                FolderSettings {
                    shared_script: r#"
                        export const sign = (v) => "fld-" + wrap(v);
                    "#
                    .into(),
                    ..Default::default()
                },
            )
            .await
            .expect("folder settings");
        let created = storage
            .tree()
            .create_api(collection.id.clone(), Some(folder.item.id.clone()), "Call".into())
            .await
            .expect("api");
        let req = HttpRequest {
            method: HttpMethod::Post,
            uri: "https://api.test/shared?id={{uuid()}}".into(),
            query: vec![KvParam {
                key: "uid".into(),
                value: "{{uuid()}}".into(),
                enabled: true,
                ..Default::default()
            }],
            headers: vec![KvParam {
                key: "X-Sig".into(),
                value: "{{b64.sign(hello)}}".into(),
                enabled: true,
                ..Default::default()
            }],
            content_type: ContentType::Json,
            body: r#"{"tok":"{{wrap.value(SHARED_SECRET)}}","fromPre":"{{value(preVal)}}"}"#.into(),
            pre_request_script: r#"
                pm.variables.set("preVal", sign("pre"));
            "#
            .into(),
            post_response_script: r#"
                pm.test("shared helper in post", () => {
                    pm.expect(sign("ok")).to.equal("fld-p:ok");
                });
            "#
            .into(),
            ..Default::default()
        };
        storage
            .tree()
            .save_request(collection.id.clone(), created.item.id.clone(), req.clone())
            .await
            .expect("save api");

        let engine = Arc::new(MockEngine::default());
        let mut sender = make_sender(&storage, engine.clone());
        let tree_data = storage.tree().load(collection.id.clone()).await.expect("tree");
        sender.inherited = inherited(&tree_data, &created.item.id);
        let mut secrets = SecretValues::default();
        secrets.0.insert(secret_var.id.clone(), "top-secret-xyz".into());
        sender.secrets = secrets;

        // 1. send_detailed
        let outcome = cyberapi_service::send_detailed(
            sender.clone(),
            collection.id.clone(),
            created.item.id.clone(),
            req.clone(),
            SendOptions {
                meta: SendMeta {
                    api_name: "Call".into(),
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .await
        .expect("send_detailed");
        assert!(outcome.response.script_tests.iter().all(|t| t.passed));
        let sent_req = engine.sent.lock().expect("sent")[0].clone();
        assert_eq!(sent_req.header("X-Sig"), Some("ZmxkLXA6aGVsbG8=")); // base64("fld-p:hello")
        assert!(
            !sent_req.url.contains("SHADOWED"),
            "built-in uuid() must take priority: {}",
            sent_req.url
        );
        let body_json: serde_json::Value = serde_json::from_slice(&sent_req.body).expect("json");
        assert_eq!(body_json["tok"], "p:top-secret-xyz");
        assert_eq!(body_json["fromPre"], "fld-p:pre");

        // 2. Copy as code evaluates shared template functions without touching runtime store
        storage
            .prefs()
            .set_runtime_values(collection.id.clone(), Default::default())
            .await
            .expect("clear");
        let curl = cyberapi_service::code(
            sender.clone(),
            collection.id.clone(),
            req.clone(),
            Answers::default(),
            cyberapi_core::code::CodeTarget::Curl,
        )
        .await
        .expect("code");
        assert!(curl.contains("ZmxkLXA6aGVsbG8="), "{curl}");
        assert_eq!(
            storage.prefs().runtime_values(collection.id.clone()).await.expect("rt"),
            RuntimeValues::default()
        );

        // 3. Runner resolves inherited shared scripts
        let run_steps = vec![RunStep {
            api: created.item.id.clone(),
            name: "Call".into(),
            request: req.clone(),
            inherited: sender.inherited.clone(),
            condition: Default::default(),
        }];
        let collected = Arc::new(Mutex::new(Vec::new()));
        let sink = collected.clone();
        run_with_options(
            sender.clone(),
            collection.id.clone(),
            run_steps,
            vec![Vec::new()],
            Answers::default(),
            RunOptions::default(),
            Arc::new(|_| Box::pin(std::future::ready(()))),
            Arc::new(move |r| sink.lock().expect("res").push(r)),
        )
        .await;
        assert!(
            collected.lock().expect("res")[0]
                .response
                .as_ref()
                .expect("ok")
                .error
                .is_none()
        );

        // 4. Load test without pre/post scripts still runs shared template resolution per turn
        let load_req = HttpRequest {
            uri: "https://api.test/load".into(),
            headers: vec![KvParam {
                key: "X-Sig".into(),
                value: "{{sign(iter)}}".into(),
                enabled: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        let load_samples = Arc::new(Mutex::new(Vec::new()));
        let load_sink = load_samples.clone();
        load(
            sender.clone(),
            collection.id.clone(),
            load_req,
            Answers::default(),
            Plan {
                senders: 1,
                limit: Limit::Count(2),
                ..Default::default()
            },
            Arc::new(move |s| load_sink.lock().expect("samples").push(s)),
        )
        .await
        .expect("load");
        assert!(
            load_samples
                .lock()
                .expect("samples")
                .iter()
                .all(|s| s.status == Some(200))
        );
        assert_eq!(
            engine.sent.lock().expect("sent").last().and_then(|r| r.header("X-Sig")),
            Some("fld-p:iter")
        );

        // 5. MCP get_api exposes sharedScript in inheritedScripts
        let mcp_info = get_api(
            &storage,
            &json!({ "project": collection.id.as_str(), "api": created.item.id.as_str() }),
        )
        .await
        .expect("get_api");
        let inherited_arr = mcp_info["inheritedScripts"].as_array().expect("inheritedScripts");
        assert_eq!(inherited_arr.len(), 2);
        assert!(
            inherited_arr[0]["sharedScript"]
                .as_str()
                .unwrap_or("")
                .contains("export function wrap")
        );
        assert!(
            inherited_arr[1]["sharedScript"]
                .as_str()
                .unwrap_or("")
                .contains("export const sign")
        );

        // 6. Error in shared template helper masks secrets cleanly
        let err_req = HttpRequest {
            uri: "https://api.test/err".into(),
            headers: vec![KvParam {
                key: "X-Boom".into(),
                value: "{{boom.value(SHARED_SECRET)}}".into(),
                enabled: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        let err =
            cyberapi_service::send_detailed(sender, collection.id, created.item.id, err_req, SendOptions::default())
                .await
                .expect_err("boom must fail");
        let msg = err.to_string();
        assert!(
            !msg.contains("top-secret-xyz"),
            "secret leaked in template error: {msg}"
        );
    });
}

#[test]
fn spilled_body_passes_omitted_marker_to_post_response_script() {
    struct SpilledEngine;
    impl HttpEngine for SpilledEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(async {
                Ok(Exchange {
                    status: 200,
                    headers: vec![("content-type".into(), "application/json".into())],
                    body: Vec::new(),
                    body_size: 20 * 1024 * 1024,
                    body_file: Some(std::path::PathBuf::from("/tmp/spilled-script.bin")),
                    body_file_size: Some(80 * 1024 * 1024),
                    ..Default::default()
                })
            })
        }
    }

    pollster::block_on(async {
        let storage = MemoryStore::new().storage();
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "Spill".into(),
                ..Default::default()
            })
            .await
            .expect("collection");
        let created = storage
            .tree()
            .create_api(collection.id.clone(), None, "BigDownload".into())
            .await
            .expect("api");
        let sender = make_sender(&storage, Arc::new(SpilledEngine));
        let req = HttpRequest {
            method: HttpMethod::Get,
            uri: "https://api.test/big".into(),
            post_response_script: r#"
                pm.test("post-response refuses oversized body read", function () {
                    let threw = false;
                    try { pm.response.text(); } catch (_) { threw = true; }
                    pm.expect(threw).to.eql(true);
                });
            "#
            .into(),
            ..Default::default()
        };
        let out = cyberapi_service::send_detailed(sender, collection.id, created.item.id, req, SendOptions::default())
            .await
            .expect("send_detailed");
        assert_eq!(out.response.body_file_size, Some(80 * 1024 * 1024));
        assert_eq!(out.response.script_tests.len(), 1);
        assert!(out.response.script_tests[0].passed, "{:?}", out.response.script_tests);
    });
}

#[test]
fn resolved_op_secrets_are_masked_in_sent_history_and_script_console_output() {
    struct MockOp;
    impl OpReader for MockOp {
        fn read(&self, refs: &[String]) -> Op {
            Op::Read(
                refs.iter()
                    .map(|r| {
                        (
                            r.clone(),
                            (r == "op://Prod/API/key").then(|| "OP_SECRET_42".to_string()),
                        )
                    })
                    .collect(),
            )
        }
    }

    pollster::block_on(async {
        let storage = MemoryStore::new().storage();
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "OpScript".into(),
                ..Default::default()
            })
            .await
            .expect("collection");
        storage
            .tree()
            .set_project_settings(
                collection.id.clone(),
                ProjectSettings {
                    shared_script: r#"
                        export function leakCheck(v) {
                            console.log("shared-saw:", v);
                            return "wrapped-" + v;
                        }
                    "#
                    .into(),
                    ..Default::default()
                },
            )
            .await
            .expect("settings");
        let api = storage
            .tree()
            .create_api(collection.id.clone(), None, "OpCall".into())
            .await
            .expect("api");
        let data = storage.tree().load(collection.id.clone()).await.expect("tree");

        let engine = Arc::new(MockEngine::default());
        engine.route(
            "https://api.test/op?secret=OP_SECRET_42",
            200,
            r#"{"echo":"OP_SECRET_42"}"#,
        );

        let mut sender = make_sender(&storage, engine.clone());
        sender.op = Arc::new(MockOp);
        sender.inherited = inherited(&data, &api.item.id);

        let req = HttpRequest {
            method: HttpMethod::Post,
            uri: r#"https://api.test/op?secret={{op("op://Prod/API/key")}}"#.into(),
            content_type: ContentType::Json,
            headers: vec![KvParam {
                key: "X-Wrapped".into(),
                value: r#"{{leakCheck.op("op://Prod/API/key")}}"#.into(),
                enabled: true,
                ..Default::default()
            }],
            body: r#"{"token":"{{op("op://Prod/API/key")}}"}"#.into(),
            post_response_script: r#"
                console.log("echoed:", pm.response.text());
                pm.test("no secret in failure", () => {
                    throw new Error("bad OP_SECRET_42");
                });
            "#
            .into(),
            ..Default::default()
        };

        let out = cyberapi_service::send_detailed(
            sender,
            collection.id.clone(),
            api.item.id.clone(),
            req,
            SendOptions::default(),
        )
        .await
        .expect("send_detailed");

        // On wire, the resolved secret went out.
        let wire = &engine.sent.lock().expect("sent")[0];
        assert!(wire.url.contains("OP_SECRET_42"));
        assert_eq!(wire.header("x-wrapped"), Some("wrapped-OP_SECRET_42"));

        // In SentRequest history, console logs, and test errors, the op secret is masked to ••••.
        let sent = out.response.sent.as_ref().expect("sent");
        assert!(!sent.url.contains("OP_SECRET_42"), "{}", sent.url);
        assert!(sent.url.contains("••••"), "{}", sent.url);
        assert_eq!(sent.body.as_deref(), Some(r#"{"token":"••••"}"#));
        let x_wrapped = sent.headers.iter().find(|h| h.name == "X-Wrapped").expect("X-Wrapped");
        assert_eq!(x_wrapped.value, "wrapped-••••");

        let log_messages: Vec<&str> = out.response.script_logs.iter().map(|l| l.message.as_str()).collect();
        assert!(
            log_messages.iter().all(|m| !m.contains("OP_SECRET_42")),
            "{log_messages:?}"
        );
        assert!(log_messages.iter().any(|m| m.contains("••••")), "{log_messages:?}");
        assert_eq!(out.response.script_tests.len(), 1);
        let err = out.response.script_tests[0].error.as_deref().unwrap_or("");
        assert!(!err.contains("OP_SECRET_42"), "{err}");
        assert!(err.contains("••••"), "{err}");
    });
}
