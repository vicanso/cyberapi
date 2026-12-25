//! A3: a run — the APIs of a folder or a project sent one after another,
//! once or once for each row of a data file, each pass's values (the row's,
//! and what each API took from its answer, A2) read by the requests after
//! them (`cyberapi_core::run`). Every send is kept in the history as any
//! send is; how each went is told as it ends, to be shown.

use crate::send::{SendFailure, Sender, send_detailed_inner};
use crate::send_scripts::{SendInnerOptions, SendMeta, SendOptions, load_raw_variables, runtime_from_pairs};
use cyberapi_core::assertions::{self, Outcomes};
use cyberapi_core::inherit::Inherited;
use cyberapi_core::model::HttpRequest;
use cyberapi_core::response::HttpResponse;
use cyberapi_core::run::{self as rules, RunOptions, Values};
use cyberapi_core::script::{RuntimeValues, ScriptTestResult};
use cyberapi_core::template::Answers;
use cyberapi_core::{CollectionId, ItemId};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

/// One API of a run, as the caller holds it now: its request, and what it
/// takes from its folders and its project (#66).
#[derive(Clone)]
pub struct RunStep {
    pub api: ItemId,
    pub name: String,
    pub request: HttpRequest,
    pub inherited: Inherited,
}

/// How one send of a run went.
#[derive(Clone, Debug)]
pub struct StepResult {
    /// Which pass: the data file's row, from 0.
    pub pass: usize,
    /// Which of the run's steps.
    pub step: usize,
    /// A9: how many attempts it took (1 when no retry was needed).
    pub attempts: u32,
    /// What came back, as a list shows it (`HttpResponse::summary`); why
    /// nothing went when it did not.
    pub response: Result<HttpResponse, String>,
    /// The API's enabled assertions, checked.
    pub outcomes: Outcomes,
    /// A5: `pm.test` and post-script outcomes recorded for this send.
    pub script_tests: Vec<ScriptTestResult>,
    /// What it took for the requests after it (A2), by name.
    pub extracted: Values,
    /// A5: updated session runtime variables produced by extractions & scripts
    /// (excluding pass CSV/JSON data row values).
    pub runtime: RuntimeValues,
}

impl StepResult {
    /// It was answered, and every assertion + script test held.
    pub fn held(&self) -> bool {
        match &self.response {
            Ok(response) => rules::held_with_scripts(response, &self.outcomes, &self.script_tests),
            Err(_) => false,
        }
    }
}

/// Sends `steps` once for each of `rows`, or once when there are none,
/// telling `report` how each went. `answers` are the reader's to the run's
/// `prompt`s, asked for beforehand. Dropping the future stops the run.
pub async fn run(
    sender: Sender,
    collection: CollectionId,
    steps: Vec<RunStep>,
    rows: Vec<Values>,
    answers: Answers,
    report: Arc<dyn Fn(StepResult) + Send + Sync>,
) {
    run_with_options(
        sender,
        collection,
        steps,
        rows,
        answers,
        RunOptions::default(),
        Arc::new(|_| Box::pin(async {})),
        report,
    )
    .await;
}

/// Async sleep callback used by [`run_with_options`] so both native and
/// browser executors can provide their timer.
pub type SleepFn = Arc<dyn Fn(Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// A9: sends `steps` with `options` (pause between sends, retry on failure,
/// stop on first failure).
#[allow(clippy::too_many_arguments)]
pub async fn run_with_options(
    sender: Sender,
    collection: CollectionId,
    steps: Vec<RunStep>,
    rows: Vec<Values>,
    answers: Answers,
    options: RunOptions,
    sleep: SleepFn,
    report: Arc<dyn Fn(StepResult) + Send + Sync>,
) {
    let options = options.bounded();
    let delay = options.delay();
    let max_attempts = 1 + options.retries;
    let passes = if rows.is_empty() { vec![Values::new()] } else { rows };
    let preloaded_vars = if steps.is_empty() {
        None
    } else {
        load_raw_variables(&sender.storage, &collection).await.ok()
    };
    let mut runtime = runtime_from_pairs(&sender.runtime);
    let total_passes = u32::try_from(passes.len()).unwrap_or(u32::MAX);
    let mut first_send = true;
    'run: for (pass, row) in passes.into_iter().enumerate() {
        // Data row overrides stay isolated to this pass (`run_row_vars`) and
        // never pollute persisted session `runtime`.
        for (index, step) in steps.iter().enumerate() {
            if !first_send && !delay.is_zero() {
                sleep(delay).await;
            }
            first_send = false;
            let mut attempt = 0;
            let result = loop {
                attempt += 1;
                if attempt > 1 && !delay.is_zero() {
                    sleep(delay).await;
                }
                let mut step_sender = Sender {
                    inherited: step.inherited.clone(),
                    runtime: runtime.to_pairs(),
                    ..sender.clone()
                };
                step_sender.inherited = step.inherited.clone();
                let sent = send_detailed_inner(
                    step_sender,
                    collection.clone(),
                    step.api.clone(),
                    step.request.clone(),
                    SendInnerOptions {
                        options: SendOptions {
                            answers: answers.clone(),
                            watch: None,
                            values: &row,
                            meta: SendMeta {
                                api_name: step.name.clone(),
                                iteration: u32::try_from(pass).unwrap_or(u32::MAX),
                                iteration_count: total_passes,
                            },
                            raw_variables: preloaded_vars.as_deref(),
                        },
                        pooled: true,
                        ..Default::default()
                    },
                )
                .await;
                let (response, outcomes, script_tests, extracted, next_runtime) = match sent {
                    Ok(outcome) => {
                        let json = assertions::reads_json(&step.request.assertions)
                            .then(|| outcome.response.body_json())
                            .flatten();
                        let outcomes = assertions::check_all(
                            &step.request.assertions,
                            &outcome.response,
                            json.as_ref(),
                            &step.request.examples,
                        );
                        let script_tests = outcome.response.script_tests.clone();
                        (
                            Ok(outcome.response.summary()),
                            outcomes,
                            script_tests,
                            outcome.extracted,
                            outcome.runtime,
                        )
                    }
                    Err(SendFailure::PreScript { failure }) => {
                        let label = format!("{} pre-request script", failure.error.scope.label());
                        let message = failure.error.to_string();
                        (
                            Err(message),
                            Vec::new(),
                            vec![ScriptTestResult {
                                name: label,
                                scope: failure.error.scope,
                                passed: false,
                                error: Some(failure.error.message),
                            }],
                            Vec::new(),
                            runtime.clone(),
                        )
                    }
                    Err(failure) => (
                        Err(failure.to_string()),
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                        runtime.clone(),
                    ),
                };
                let result = StepResult {
                    pass,
                    step: index,
                    attempts: attempt,
                    response,
                    outcomes,
                    script_tests,
                    extracted,
                    runtime: next_runtime,
                };
                if result.held() || attempt >= max_attempts {
                    break result;
                }
            };
            let step_held = result.held();
            runtime = result.runtime.clone();
            report(result);
            if !step_held && options.bail {
                break 'run;
            }
        }
    }
}

#[cfg(test)]
mod tests {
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
}
