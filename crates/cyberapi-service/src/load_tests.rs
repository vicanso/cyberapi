use super::*;
use cyberapi_core::assertions::{Assertion, Extraction, Op as AssertOp, Subject};
use cyberapi_core::cookie::Cookie;
use cyberapi_core::load::{AssertionSample, Limit, summary};
use cyberapi_core::model::{ContentType, HttpMethod, KvParam, VariableCategory};
use cyberapi_core::prefs::{SendPrefs, Timeouts};
use cyberapi_core::response::{Exchange, HttpStats};
use cyberapi_core::run_plan::StepCondition;
use cyberapi_core::send::PreparedRequest;
use cyberapi_core::template::{NoEnv, NoFiles, NoOp};
use cyberapi_http::{HttpEngine, SendFuture};
use cyberapi_store::{MemoryStore, NewCollection, NewVariable, Storage};
use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;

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

fn test_sender(storage: Storage, engine: Arc<dyn HttpEngine>) -> Sender {
    Sender {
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
        let sender = test_sender(storage, engine.clone());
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
            ..Default::default()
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
        let sender = test_sender(storage.clone(), engine.clone());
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
            ..Default::default()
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
        let sender = test_sender(storage, engine.clone());
        let plan = cyberapi_core::load::Plan {
            senders: 1,
            limit: cyberapi_core::load::Limit::Count(3),
            ..Default::default()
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
            ..Default::default()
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
            ..Default::default()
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

#[test]
fn ramp_up_staggers_workers_and_cancels_cleanly() {
    struct YieldOnceEngine;
    impl HttpEngine for YieldOnceEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(async {
                let mut yielded = false;
                futures::future::poll_fn(|cx| {
                    if yielded {
                        std::task::Poll::Ready(())
                    } else {
                        yielded = true;
                        cx.waker().wake_by_ref();
                        std::task::Poll::Pending
                    }
                })
                .await;
                Ok(Exchange {
                    status: 200,
                    ..Default::default()
                })
            })
        }
    }

    futures::executor::block_on(async {
        let storage = MemoryStore::new().storage();
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "RampUp".into(),
                ..Default::default()
            })
            .await
            .expect("collection");
        let engine = Arc::new(YieldOnceEngine);
        let sender = test_sender(storage, engine);
        let delays = Arc::new(Mutex::new(Vec::new()));
        let delays_cap = delays.clone();
        let sleep: SleepFn = Arc::new(move |d| {
            delays_cap.lock().expect("delays").push(d);
            Box::pin(futures::future::pending())
        });
        let samples = Arc::new(Mutex::new(Vec::new()));
        let sink = samples.clone();
        let begun = Instant::now();
        load_with(
            sender.clone(),
            LoadExecution {
                collection: collection.id.clone(),
                target: LoadTarget::single(HttpRequest {
                    uri: "https://api.example.com/ramp".into(),
                    ..Default::default()
                }),
                answers: Answers::default(),
                plan: Plan {
                    senders: 4,
                    limit: Limit::Count(4),
                    ramp_up_secs: 20,
                    assertion_sample: AssertionSample::None,
                },
                sleep,
                report: Arc::new(move |s| sink.lock().expect("samples").push(s)),
            },
        )
        .await
        .expect("ramp load");

        // Workers 1..3 entered 5s, 10s, 15s pending sleeps and exited immediately once Worker 0 completed Count(4).
        assert!(begun.elapsed() < Duration::from_secs(2));
        let mut seen = delays.lock().expect("delays").clone();
        seen.sort();
        assert_eq!(
            seen,
            vec![Duration::from_secs(5), Duration::from_secs(10), Duration::from_secs(15)]
        );
        assert_eq!(samples.lock().expect("samples").len(), 4);

        // Dropping the future during a pending ramp-up sleep cancels immediately.
        let started_sleep = Arc::new(AtomicBool::new(false));
        let dropped_sleep = Arc::new(AtomicBool::new(false));
        struct DropGuard(Arc<AtomicBool>);
        impl Drop for DropGuard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let s_flag = started_sleep.clone();
        let d_flag = dropped_sleep.clone();
        let hanging_sleep: SleepFn = Arc::new(move |_| {
            s_flag.store(true, Ordering::Relaxed);
            let _guard = DropGuard(d_flag.clone());
            Box::pin(async move {
                let _keep = _guard;
                futures::future::pending::<()>().await;
            })
        });
        let mut fut = Box::pin(load_with(
            sender,
            LoadExecution {
                collection: collection.id,
                target: LoadTarget::single(HttpRequest {
                    uri: "https://api.example.com/cancel".into(),
                    ..Default::default()
                }),
                answers: Answers::default(),
                plan: Plan {
                    senders: 2,
                    limit: Limit::Seconds(5),
                    ramp_up_secs: 4,
                    assertion_sample: AssertionSample::None,
                },
                sleep: hanging_sleep,
                report: Arc::new(|_| {}),
            },
        ));
        let _ = futures::poll!(&mut fut);
        assert!(started_sleep.load(Ordering::Relaxed));
        drop(fut);
        assert!(dropped_sleep.load(Ordering::Relaxed));
    });
}

#[test]
fn sampled_assertions_check_100_and_10_percent_without_unneeded_json_parse() {
    struct AlternatingEngine {
        count: AtomicU32,
        body: Vec<u8>,
    }

    impl HttpEngine for AlternatingEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            let n = self.count.fetch_add(1, Ordering::Relaxed);
            let status = if n.is_multiple_of(2) { 200 } else { 201 };
            let body = self.body.clone();
            Box::pin(async move {
                Ok(Exchange {
                    status,
                    body_size: body.len() as u64,
                    body,
                    ..Default::default()
                })
            })
        }
    }

    futures::executor::block_on(async {
        let storage = MemoryStore::new().storage();
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "AssertSample".into(),
                ..Default::default()
            })
            .await
            .expect("collection");

        // 100% sampling on status assertion even with non-JSON body.
        let engine = Arc::new(AlternatingEngine {
            count: AtomicU32::new(0),
            body: b"not-json".to_vec(),
        });
        let sender = test_sender(storage.clone(), engine);
        let samples_all = Arc::new(Mutex::new(Vec::new()));
        let sink = samples_all.clone();
        let request = HttpRequest {
            uri: "https://api.example.com/check".into(),
            assertions: vec![Assertion {
                subject: Subject::Status,
                op: AssertOp::Equals,
                expected: "200".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        load_with(
            sender.clone(),
            LoadExecution {
                collection: collection.id.clone(),
                target: LoadTarget::single(request.clone()),
                answers: Answers::default(),
                plan: Plan {
                    senders: 2,
                    limit: Limit::Count(10),
                    ramp_up_secs: 0,
                    assertion_sample: AssertionSample::All,
                },
                sleep: Arc::new(|_| Box::pin(async {})),
                report: Arc::new(move |s| sink.lock().expect("samples").push(s)),
            },
        )
        .await
        .expect("100% sampled load");

        {
            let all = samples_all.lock().expect("samples");
            assert_eq!(all.len(), 10);
            let sum = summary(&all, Duration::from_secs(1));
            assert_eq!(sum.assertions_checked, 10);
            assert_eq!(sum.assertions_failed, 5);
            assert_eq!(sum.failed, 5, "assertion failure marks HTTP 201 sample as failed");
            assert_eq!(sum.assertion_pass_rate(), Some(0.5));
        }

        // 10% sampling on JSON assertion over 20 requests -> exactly 2 checked & failed.
        let json_engine = Arc::new(AlternatingEngine {
            count: AtomicU32::new(0),
            body: br#"{"ok":false}"#.to_vec(),
        });
        let json_sender = test_sender(storage, json_engine);
        let json_request = HttpRequest {
            uri: "https://api.example.com/json".into(),
            assertions: vec![Assertion {
                subject: Subject::Json,
                target: "$.ok".into(),
                op: AssertOp::Equals,
                expected: "true".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let samples_ten = Arc::new(Mutex::new(Vec::new()));
        let sink_ten = samples_ten.clone();
        load_with(
            json_sender,
            LoadExecution {
                collection: collection.id,
                target: LoadTarget::single(json_request),
                answers: Answers::default(),
                plan: Plan {
                    senders: 2,
                    limit: Limit::Count(20),
                    ramp_up_secs: 0,
                    assertion_sample: AssertionSample::TenPercent,
                },
                sleep: Arc::new(|_| Box::pin(async {})),
                report: Arc::new(move |s| sink_ten.lock().expect("samples").push(s)),
            },
        )
        .await
        .expect("10% sampled load");

        let ten = samples_ten.lock().expect("samples");
        assert_eq!(ten.len(), 20);
        let sum_ten = summary(&ten, Duration::from_secs(1));
        assert_eq!(sum_ten.assertions_checked, 2);
        assert_eq!(sum_ten.assertions_failed, 2);
        assert_eq!(sum_ten.failed, 2);
    });
}

#[test]
fn scenario_load_isolates_per_iteration_runtime_and_never_mutates_stores() {
    struct ScenarioMockEngine {
        profile_pairs: Mutex<Vec<(String, String)>>,
    }

    impl HttpEngine for ScenarioMockEngine {
        fn send(&self, request: PreparedRequest) -> SendFuture {
            let iter_id = request.header("x-iter-id").unwrap_or_default().to_string();
            if request.url.ends_with("/login") {
                let body = format!(r#"{{"token":"tok-{iter_id}"}}"#).into_bytes();
                return Box::pin(async move {
                    Ok(Exchange {
                        status: 200,
                        headers: vec![("Set-Cookie".into(), "sid=from-scenario; Path=/".into())],
                        body_size: body.len() as u64,
                        body,
                        ..Default::default()
                    })
                });
            }
            if let Some((_, tok)) = request.url.split_once("?token=") {
                let tok = tok.to_string();
                let expected = format!("tok-{iter_id}");
                let status = if !iter_id.is_empty() && tok == expected {
                    200
                } else {
                    500
                };
                self.profile_pairs.lock().expect("pairs").push((iter_id, tok.clone()));
                let body = format!(r#"{{"echo":"{tok}"}}"#).into_bytes();
                return Box::pin(async move {
                    Ok(Exchange {
                        status,
                        body_size: body.len() as u64,
                        body,
                        ..Default::default()
                    })
                });
            }
            Box::pin(async {
                Ok(Exchange {
                    status: 500,
                    ..Default::default()
                })
            })
        }
    }

    futures::executor::block_on(async {
        let storage = MemoryStore::new().storage();
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "ScenarioLoad".into(),
                ..Default::default()
            })
            .await
            .expect("collection");
        storage
            .variables()
            .create(NewVariable {
                collection: collection.id.clone(),
                category: VariableCategory::Environment,
                name: "HOST".into(),
                value: "https://api.example.com".into(),
                enabled: true,
                environment: None,
            })
            .await
            .expect("vars");

        let mut initial_rt = RuntimeValues::default();
        let _ = initial_rt.try_set("EXISTING", "keep-me".into());
        storage
            .prefs()
            .set_runtime_values(collection.id.clone(), initial_rt.clone())
            .await
            .expect("set runtime");
        let initial_cookie = Cookie {
            name: "session".into(),
            value: "initial".into(),
            domain: "api.example.com".into(),
            path: "/".into(),
            ..Default::default()
        };
        storage
            .cookies()
            .put(Default::default(), vec![initial_cookie.clone()])
            .await
            .expect("put cookie");

        let api1 = storage
            .tree()
            .create_api(collection.id.clone(), None, "Login".into())
            .await
            .expect("api1")
            .item
            .id;
        let api2 = storage
            .tree()
            .create_api(collection.id.clone(), None, "Profile".into())
            .await
            .expect("api2")
            .item
            .id;
        let api3 = storage
            .tree()
            .create_api(collection.id.clone(), None, "SkippedStep".into())
            .await
            .expect("api3")
            .item
            .id;

        let engine = Arc::new(ScenarioMockEngine {
            profile_pairs: Mutex::new(Vec::new()),
        });
        let mut sender = test_sender(storage.clone(), engine.clone());
        sender.runtime = initial_rt.to_pairs();

        let steps = vec![
            LoadScenarioStep {
                api: api1.clone(),
                name: "Login".into(),
                request: HttpRequest {
                    method: HttpMethod::Post,
                    uri: "{{HOST}}/login".into(),
                    headers: vec![KvParam {
                        key: "X-Iter-Id".into(),
                        value: "{{value(iter_id)}}".into(),
                        enabled: true,
                        ..Default::default()
                    }],
                    pre_request_script: "pm.variables.set('iter_id', pm.variables.replaceIn('{{$randomUUID}}'));".into(),
                    post_response_script: "pm.variables.set('post_saw', pm.variables.get('token'));".into(),
                    extractions: vec![Extraction {
                        enabled: true,
                        name: "token".into(),
                        subject: Subject::Json,
                        target: "$.token".into(),
                    }],
                    assertions: vec![Assertion {
                        subject: Subject::Status,
                        op: AssertOp::Equals,
                        expected: "200".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                inherited: Default::default(),
                condition: StepCondition::Always,
            },
            LoadScenarioStep {
                api: api2.clone(),
                name: "Profile".into(),
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: "{{HOST}}/profile?token={{value(token)}}".into(),
                    headers: vec![KvParam {
                        key: "X-Iter-Id".into(),
                        value: "{{value(iter_id)}}".into(),
                        enabled: true,
                        ..Default::default()
                    }],
                    pre_request_script: "if (pm.variables.get('EXISTING') !== 'keep-me' || pm.variables.get('post_saw') !== pm.variables.get('token')) { throw new Error('isolation mismatch'); }".into(),
                    assertions: vec![
                        Assertion {
                            subject: Subject::Json,
                            target: "$.echo".into(),
                            op: AssertOp::Matches,
                            expected: "^tok-.+$".into(),
                            ..Default::default()
                        },
                        Assertion {
                            subject: Subject::Status,
                            op: AssertOp::Equals,
                            expected: "200".into(),
                            ..Default::default()
                        },
                    ],
                    ..Default::default()
                },
                inherited: Default::default(),
                condition: StepCondition::PreviousPassed,
            },
            LoadScenarioStep {
                api: api3.clone(),
                name: "SkippedStep".into(),
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: "{{HOST}}/never".into(),
                    ..Default::default()
                },
                inherited: Default::default(),
                condition: StepCondition::VarExists {
                    name: "NEVER_EXISTS".into(),
                },
            },
        ];

        let samples = Arc::new(Mutex::new(Vec::new()));
        let sink = samples.clone();
        load_with(
            sender,
            LoadExecution {
                collection: collection.id.clone(),
                target: LoadTarget::Scenario(steps),
                answers: Answers::default(),
                plan: Plan {
                    senders: 4,
                    limit: Limit::Count(16),
                    ramp_up_secs: 0,
                    assertion_sample: AssertionSample::All,
                },
                sleep: Arc::new(|_| Box::pin(async {})),
                report: Arc::new(move |s| sink.lock().expect("samples").push(s)),
            },
        )
        .await
        .expect("scenario load");

        {
            let recorded = samples.lock().expect("samples");
            assert_eq!(recorded.len(), 16);
            assert!(recorded.iter().all(|s| !s.failed() && s.assertion_checked));
            let login_count = recorded.iter().filter(|s| s.step.as_deref() == Some("Login")).count();
            let profile_count = recorded.iter().filter(|s| s.step.as_deref() == Some("Profile")).count();
            assert!(login_count >= 4 && profile_count >= 4 && login_count + profile_count == 16);
            assert!(recorded.iter().all(|s| s.step.as_deref() != Some("SkippedStep")));

            let pairs = engine.profile_pairs.lock().expect("pairs");
            assert_eq!(pairs.len(), profile_count);
            let unique_iters: HashSet<&str> = pairs.iter().map(|(id, _)| id.as_str()).collect();
            assert_eq!(unique_iters.len(), profile_count, "each iteration had its own UUID");
            assert!(pairs.iter().all(|(id, tok)| tok == &format!("tok-{id}")));
        }

        // Verify zero mutations to HistoryStore, PrefStore::runtime_values, and CookieStore.
        for id in [api1, api2, api3] {
            assert!(
                storage
                    .history()
                    .list(collection.id.clone(), id)
                    .await
                    .expect("history")
                    .is_empty()
            );
        }
        assert_eq!(
            storage.prefs().runtime_values(collection.id).await.expect("runtime"),
            initial_rt
        );
        let cookies = storage.cookies().list(Default::default()).await.expect("cookies");
        assert_eq!(cookies.len(), 1);
        assert_eq!(cookies[0].name, "session");
        assert_eq!(cookies[0].value, "initial");
    });
}

#[test]
fn scenario_previous_passed_skips_dependents_on_failure() {
    struct FailFirstEngine;
    impl HttpEngine for FailFirstEngine {
        fn send(&self, request: PreparedRequest) -> SendFuture {
            let status = if request.url.ends_with("/first") { 500 } else { 200 };
            Box::pin(async move {
                Ok(Exchange {
                    status,
                    ..Default::default()
                })
            })
        }
    }

    futures::executor::block_on(async {
        let storage = MemoryStore::new().storage();
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "ScenarioSkip".into(),
                ..Default::default()
            })
            .await
            .expect("collection");
        let sender = test_sender(storage, Arc::new(FailFirstEngine));
        let steps = vec![
            LoadScenarioStep {
                api: ItemId::new("s1"),
                name: "First".into(),
                request: HttpRequest {
                    uri: "https://api.example.com/first".into(),
                    ..Default::default()
                },
                inherited: Default::default(),
                condition: StepCondition::Always,
            },
            LoadScenarioStep {
                api: ItemId::new("s2"),
                name: "Dependent".into(),
                request: HttpRequest {
                    uri: "https://api.example.com/second".into(),
                    ..Default::default()
                },
                inherited: Default::default(),
                condition: StepCondition::PreviousPassed,
            },
        ];
        let samples = Arc::new(Mutex::new(Vec::new()));
        let sink = samples.clone();
        load_with(
            sender,
            LoadExecution {
                collection: collection.id,
                target: LoadTarget::Scenario(steps),
                answers: Answers::default(),
                plan: Plan {
                    senders: 2,
                    limit: Limit::Count(4),
                    ramp_up_secs: 0,
                    assertion_sample: AssertionSample::None,
                },
                sleep: Arc::new(|_| Box::pin(async {})),
                report: Arc::new(move |s| sink.lock().expect("samples").push(s)),
            },
        )
        .await
        .expect("scenario finishes");

        let samples = samples.lock().expect("samples");
        assert_eq!(samples.len(), 4);
        assert!(samples.iter().all(|s| s.step.as_deref() == Some("First") && s.failed()));
    });
}
