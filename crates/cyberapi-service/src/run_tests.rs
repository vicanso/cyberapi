use super::*;
use cyberapi_core::model::{ContentType, HttpMethod};
use cyberapi_core::prefs::{SendPrefs, Timeouts};
use cyberapi_core::response::{Exchange, HttpStats};
use cyberapi_core::send::PreparedRequest;
use cyberapi_core::template::{NoEnv, NoFiles, NoOp};
use cyberapi_http::{HttpEngine, SendFuture};
use cyberapi_store::{MemoryStore, NewCollection, Storage};
use std::sync::Mutex;

struct SequenceEngine {
    statuses: Mutex<Vec<u16>>,
}

impl HttpEngine for SequenceEngine {
    fn send(&self, _request: PreparedRequest) -> SendFuture {
        let status = self.statuses.lock().expect("statuses").remove(0);
        Box::pin(async move {
            Ok(Exchange {
                status,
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
fn run_retries_and_bails_when_configured() {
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
        // Step 0 fails first (500), succeeds on retry (200).
        // Step 1 fails twice (500, 500) -> exhausts 1 retry, then bail stops step 2.
        let engine = Arc::new(SequenceEngine {
            statuses: Mutex::new(vec![500, 200, 500, 500, 200]),
        });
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
        let step = |id: &str| RunStep {
            api: ItemId::new(id),
            name: id.to_string(),
            request: HttpRequest {
                method: HttpMethod::Get,
                uri: format!("https://api.example.com/{id}"),
                content_type: ContentType::Json,
                ..Default::default()
            },
            inherited: Default::default(),
            condition: StepCondition::Always,
        };
        let steps = vec![step("a"), step("b"), step("c")];
        let sleeps = Arc::new(Mutex::new(Vec::new()));
        let sleeps_recorded = sleeps.clone();
        let results = Arc::new(Mutex::new(Vec::new()));
        let results_recorded = results.clone();
        run_with_options(
            sender,
            collection.id,
            steps,
            Vec::new(),
            Answers::default(),
            RunOptions {
                delay_ms: 25,
                retries: 1,
                bail: true,
            },
            Arc::new(move |d| {
                sleeps_recorded.lock().expect("sleeps").push(d);
                Box::pin(async {})
            }),
            Arc::new(move |r| {
                results_recorded.lock().expect("results").push(r);
            }),
        )
        .await;

        let results = results.lock().expect("results");
        assert_eq!(results.len(), 2, "step c was skipped due to bail");
        assert!(results[0].held());
        assert_eq!(results[0].attempts, 2);
        assert!(!results[1].held());
        assert_eq!(results[1].attempts, 2);
        // Sleeps: retry of step 0, before step 1, retry of step 1 = 3 sleeps of 25ms
        assert_eq!(sleeps.lock().expect("sleeps").len(), 3);
    });
}

#[test]
fn run_refuses_headless_device_code_without_cached_token() {
    futures::executor::block_on(async {
        let store = Arc::new(MemoryStore::new());
        let storage = Storage::from_backend(store);
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "HeadlessDevice".into(),
                description: String::new(),
                owner: None,
                id: None,
            })
            .await
            .expect("create collection");
        // Any HTTP attempt by device polling in headless run() would panic via empty statuses.
        let engine = Arc::new(SequenceEngine {
            statuses: Mutex::new(Vec::new()),
        });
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
        let steps = vec![RunStep {
            api: ItemId::new("dev1"),
            name: "Device API".into(),
            request: HttpRequest {
                method: HttpMethod::Get,
                uri: "https://api.example.com/me".into(),
                auth: cyberapi_core::auth::Auth::from(cyberapi_core::oauth::OAuth2 {
                    grant: cyberapi_core::oauth::Grant::DeviceCode,
                    device_authorization_url: "https://id.test/device/code".into(),
                    token_url: "https://id.test/token".into(),
                    client_id: "cli".into(),
                    ..Default::default()
                }),
                ..Default::default()
            },
            inherited: Default::default(),
            condition: StepCondition::Always,
        }];
        let results = Arc::new(Mutex::new(Vec::new()));
        let captured = results.clone();
        run(
            sender,
            collection.id,
            steps,
            Vec::new(),
            Answers::default(),
            Arc::new(move |r| captured.lock().expect("results").push(r)),
        )
        .await;

        let results = results.lock().expect("results");
        assert_eq!(results.len(), 1);
        assert!(!results[0].held());
        let resp = results[0].response.as_ref().expect("failure captured as response");
        assert!(resp.status.is_none());
        let err = resp.error.as_deref().expect("error message");
        assert!(err.contains("authorize this API via device code first"), "got: {err}");
    });
}

#[test]
fn run_uses_pooled_connections_while_interactive_send_stays_unpooled() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct ModeCounter {
        unpooled: AtomicUsize,
        pooled: AtomicUsize,
    }

    impl HttpEngine for ModeCounter {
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
        let storage = Storage::from_backend(Arc::new(MemoryStore::new()));
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "RunPooled".into(),
                ..Default::default()
            })
            .await
            .expect("collection");
        let api = storage
            .tree()
            .create_api(collection.id.clone(), None, "a".into())
            .await
            .expect("api");
        let engine = Arc::new(ModeCounter::default());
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
        let req = HttpRequest {
            method: HttpMethod::Get,
            uri: "https://api.example.com/a".into(),
            ..Default::default()
        };
        crate::send(
            sender.clone(),
            collection.id.clone(),
            api.item.id.clone(),
            req.clone(),
            Answers::default(),
        )
        .await
        .expect("single send");
        assert_eq!(engine.unpooled.load(Ordering::Relaxed), 1);
        assert_eq!(engine.pooled.load(Ordering::Relaxed), 0);

        let steps = vec![RunStep {
            api: api.item.id,
            name: "a".into(),
            request: req,
            inherited: Default::default(),
            condition: StepCondition::Always,
        }];
        run_with_options(
            sender,
            collection.id,
            steps,
            Vec::new(),
            Answers::default(),
            RunOptions::default(),
            Arc::new(|_| Box::pin(async {})),
            Arc::new(|_| {}),
        )
        .await;
        assert_eq!(engine.unpooled.load(Ordering::Relaxed), 1);
        assert_eq!(engine.pooled.load(Ordering::Relaxed), 1);
    });
}

#[test]
fn run_plan_evaluates_all_conditions_chains_login_and_skips_without_bail_delay_or_history() {
    use cyberapi_core::assertions::{Assertion, Extraction, Op, Subject};
    use cyberapi_core::model::VariableCategory;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct RecordingEngine {
        calls: AtomicUsize,
        fail_next: Mutex<Vec<u16>>,
    }

    impl HttpEngine for RecordingEngine {
        fn send(&self, request: PreparedRequest) -> SendFuture {
            let idx = self.calls.fetch_add(1, Ordering::Relaxed);
            let override_status = self
                .fail_next
                .lock()
                .expect("fail_next")
                .get(idx)
                .copied()
                .unwrap_or(200);
            let body = if request.url.ends_with("/login") {
                br#"{"token":"tok-123"}"#.to_vec()
            } else {
                br#"{"ok":true}"#.to_vec()
            };
            Box::pin(async move {
                Ok(Exchange {
                    status: override_status,
                    headers: Vec::new(),
                    body_size: body.len() as u64,
                    body,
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
                name: "RunPlanService".into(),
                description: String::new(),
                owner: None,
                id: None,
            })
            .await
            .expect("create collection");
        storage
            .variables()
            .create(cyberapi_store::NewVariable {
                collection: collection.id.clone(),
                category: VariableCategory::Custom,
                name: "mode".into(),
                value: "prod".into(),
                enabled: true,
                environment: None,
            })
            .await
            .expect("create var");

        let engine = Arc::new(RecordingEngine {
            calls: AtomicUsize::new(0),
            fail_next: Mutex::new(Vec::new()),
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

        let login_id = storage
            .tree()
            .create_api(collection.id.clone(), None, "login".into())
            .await
            .expect("login api")
            .item
            .id;
        let profile_id = storage
            .tree()
            .create_api(collection.id.clone(), None, "profile".into())
            .await
            .expect("profile api")
            .item
            .id;
        let staging_id = storage
            .tree()
            .create_api(collection.id.clone(), None, "staging".into())
            .await
            .expect("staging api")
            .item
            .id;
        let prod_id = storage
            .tree()
            .create_api(collection.id.clone(), None, "prod".into())
            .await
            .expect("prod api")
            .item
            .id;
        let prev_id = storage
            .tree()
            .create_api(collection.id.clone(), None, "prev".into())
            .await
            .expect("prev api")
            .item
            .id;
        let missing_id = ItemId::new("01API_GONE0000000000000006");

        let mk_step = |id: &ItemId, path: &str, cond: StepCondition, extractions: Vec<Extraction>| {
            PlannedStep::Step(Box::new(RunStep {
                api: id.clone(),
                name: path.into(),
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: format!("https://api.example.com/{path}"),
                    extractions,
                    assertions: vec![Assertion {
                        enabled: true,
                        subject: Subject::Status,
                        op: Op::Equals,
                        expected: "200".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                inherited: Default::default(),
                condition: cond,
            }))
        };

        let steps = vec![
            mk_step(
                &login_id,
                "login",
                StepCondition::VarMissing { name: "token".into() },
                vec![Extraction {
                    name: "token".into(),
                    subject: Subject::Json,
                    target: "$.token".into(),
                    ..Default::default()
                }],
            ),
            mk_step(
                &profile_id,
                "profile",
                StepCondition::VarExists { name: "token".into() },
                vec![],
            ),
            mk_step(
                &staging_id,
                "staging",
                StepCondition::VarEquals {
                    name: "mode".into(),
                    value: "staging".into(),
                },
                vec![],
            ),
            mk_step(
                &prod_id,
                "prod",
                StepCondition::VarNotEquals {
                    name: "mode".into(),
                    value: "staging".into(),
                },
                vec![],
            ),
            PlannedStep::Skipped {
                api: missing_id.clone(),
                name: missing_id.as_str().into(),
                reason: "API removed".into(),
            },
            mk_step(&prev_id, "after", StepCondition::PreviousPassed, vec![]),
        ];

        let sleeps = Arc::new(Mutex::new(Vec::new()));
        let sleeps_cap = sleeps.clone();
        let results = Arc::new(Mutex::new(Vec::new()));
        let results_cap = results.clone();
        run_planned_with_options(
            sender.clone(),
            RunPlanExecution {
                collection: collection.id.clone(),
                steps: steps.clone(),
                rows: vec![Vec::new(), Vec::new()],
                answers: Answers::default(),
                options: RunOptions {
                    delay_ms: 15,
                    retries: 0,
                    bail: true,
                },
                sleep: Arc::new(move |d| {
                    sleeps_cap.lock().expect("sleeps").push(d);
                    Box::pin(async {})
                }),
                report: Arc::new(move |r| results_cap.lock().expect("res").push(r)),
            },
        )
        .await;

        let results = results.lock().expect("res").clone();
        assert_eq!(results.len(), 12);
        // Pass 0: login runs, profile runs, staging skipped, prod runs, missing skipped, after runs -> 4 HTTP calls
        assert!(results[0].held());
        assert!(results[1].held());
        assert!(results[2].is_skipped());
        assert!(!results[2].held());
        assert!(results[3].held());
        assert!(results[4].is_skipped());
        assert!(results[5].held());
        // Pass 1: login skipped (VarMissing("token")), profile runs, staging skipped, prod runs, missing skipped, after runs -> 3 HTTP calls
        assert!(results[6].is_skipped());
        assert!(results[7].held());
        assert!(results[8].is_skipped());
        assert!(results[9].held());
        assert!(results[10].is_skipped());
        assert!(results[11].held());

        // 7 HTTP calls total -> 6 inter-send delays (skipped steps never trigger sleep, and bail did not stop on skips).
        assert_eq!(engine.calls.load(Ordering::Relaxed), 7);
        assert_eq!(sleeps.lock().expect("sleeps").len(), 6);
        assert_eq!(
            storage
                .history()
                .summaries(collection.id.clone(), login_id)
                .await
                .expect("hist")
                .len(),
            1
        );
        assert_eq!(
            storage
                .history()
                .summaries(collection.id.clone(), staging_id)
                .await
                .expect("hist")
                .len(),
            0
        );
        assert_eq!(
            storage
                .history()
                .summaries(collection.id.clone(), profile_id)
                .await
                .expect("hist")
                .len(),
            2
        );

        // Now test PreviousPassed actually skips after an earlier failure (bail = false).
        let engine2 = Arc::new(RecordingEngine {
            calls: AtomicUsize::new(0),
            fail_next: Mutex::new(vec![500]),
        });
        let sender2 = Sender {
            engine: engine2.clone(),
            ..sender
        };
        let fail_results = Arc::new(Mutex::new(Vec::new()));
        let fail_cap = fail_results.clone();
        run_planned_with_options(
            sender2,
            RunPlanExecution {
                collection: collection.id,
                steps: vec![
                    mk_step(&prod_id, "prod", StepCondition::Always, vec![]),
                    mk_step(&prev_id, "after", StepCondition::PreviousPassed, vec![]),
                ],
                rows: Vec::new(),
                answers: Answers::default(),
                options: RunOptions {
                    delay_ms: 0,
                    retries: 0,
                    bail: false,
                },
                sleep: Arc::new(|_| Box::pin(async {})),
                report: Arc::new(move |r| fail_cap.lock().expect("res").push(r)),
            },
        )
        .await;
        let fail_results = fail_results.lock().expect("res");
        assert_eq!(fail_results.len(), 2);
        assert!(!fail_results[0].held());
        assert!(fail_results[1].is_skipped());
        assert_eq!(engine2.calls.load(Ordering::Relaxed), 1);
    });
}
