//! Integration tests verifying `A5` pre/post script execution across
//! `send_detailed`, `run_with_options`, `load`, and `mcp`.

use cyberapi_core::assertions::{Extraction, Subject};
use cyberapi_core::inherit::inherited;
use cyberapi_core::load::{Limit, Plan};
use cyberapi_core::model::{ContentType, HttpMethod, HttpRequest, KvParam, ProjectSettings, VariableCategory};
use cyberapi_core::prefs::{SendPrefs, Timeouts};
use cyberapi_core::response::{Exchange, HttpStats};
use cyberapi_core::run::RunOptions;
use cyberapi_core::script::RuntimeValues;
use cyberapi_core::secrets::SecretValues;
use cyberapi_core::send::PreparedRequest;
use cyberapi_core::template::{Answers, NoEnv, NoFiles};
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
