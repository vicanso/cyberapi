//! A3: a run of a folder's APIs or the project's (`cyberapi_service::run`):
//! what it sends, in the tree's order, and how each send went as it comes.
//! The run is only shown: a new one, or closing it, forgets it; what it
//! sent is in each API's history.

use super::WorkspaceState;
use super::api::remember_typed;
use cyberapi_core::assertions::Assertion;
use cyberapi_core::model::HttpMethod;
use cyberapi_core::run::{self as rules, Case, DataError, Place, RunOptions};
use cyberapi_core::run_record::{MANUAL_RUN_LIMIT, RunRecord, RunTrigger, StepInput, step_from_result};
use cyberapi_core::secrets::SecretValues;
use cyberapi_core::send;
use cyberapi_core::template::{Answers, Prompt};
use cyberapi_core::{CollectionId, EnvironmentId, ItemId, Timestamp};
use cyberapi_service::{RunStep, StepResult};
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::{App, AppContext as _, Context, Entity, Task, WeakEntity};
use std::collections::HashMap;
use std::sync::Arc;
use web_time::{Duration, Instant};

/// What a frame takes in of a run's news at once.
const FRAME: Duration = Duration::from_millis(50);

/// An API a run sends, as its list shows it.
#[derive(Clone)]
pub struct Planned {
    pub api: ItemId,
    pub name: String,
    pub method: HttpMethod,
    pub uri: String,
}

struct StepSnapshot {
    api: ItemId,
    place: Place,
    method: HttpMethod,
    uri: String,
    assertions: Vec<Assertion>,
}

struct RunSnapshot {
    started_at: Timestamp,
    target_name: String,
    environment_id: Option<EnvironmentId>,
    environment_name: String,
    by: String,
    secrets: SecretValues,
    steps: Vec<StepSnapshot>,
}

pub struct RunState {
    workspace: WeakEntity<WorkspaceState>,
    collection: CollectionId,
    /// The folder it runs; `None` is the whole project.
    folder: Option<ItemId>,
    planned: Vec<Planned>,
    /// How many passes the run makes: the data file's rows, or one.
    passes: usize,
    results: Vec<StepResult>,
    running: Option<Task<()>>,
    started: Option<Instant>,
    took: Option<Duration>,
    snapshot: Option<RunSnapshot>,
    saved_record_id: Option<String>,
}

impl RunState {
    pub fn new(workspace: Entity<WorkspaceState>, folder: Option<ItemId>, cx: &mut Context<Self>) -> Self {
        let (collection, planned) = {
            let workspace = workspace.read(cx);
            let data = workspace.tree_data();
            let planned = rules::plan(data, folder.as_ref())
                .into_iter()
                .filter_map(|id| data.apis.iter().find(|api| api.id == id))
                .map(|api| Planned {
                    api: api.id.clone(),
                    name: api.name.clone(),
                    method: api.request.method,
                    uri: api.request.uri.clone(),
                })
                .collect();
            (workspace.collection().id.clone(), planned)
        };
        Self {
            workspace: workspace.downgrade(),
            collection,
            folder,
            planned,
            passes: 1,
            results: Vec::new(),
            running: None,
            started: None,
            took: None,
            snapshot: None,
            saved_record_id: None,
        }
    }

    /// The folder it runs; `None` is the whole project.
    pub fn folder(&self) -> Option<&ItemId> {
        self.folder.as_ref()
    }

    pub fn planned(&self) -> &[Planned] {
        &self.planned
    }

    pub fn passes(&self) -> usize {
        self.passes
    }

    pub fn results(&self) -> &[StepResult] {
        &self.results
    }

    pub fn running(&self) -> bool {
        self.running.is_some()
    }

    /// A12: id of the persisted [`RunRecord`] once saved after the run ended.
    pub fn saved_record_id(&self) -> Option<&str> {
        self.saved_record_id.as_deref()
    }

    /// How long the run has taken, or took.
    pub fn elapsed(&self) -> Option<Duration> {
        self.took.or_else(|| self.started.map(|started| started.elapsed()))
    }

    /// How many sends held, and how many did not.
    pub fn tally(&self) -> (usize, usize) {
        let held = self.results.iter().filter(|result| result.held()).count();
        (held, self.results.len() - held)
    }

    /// D1: the `prompt`s of the run's requests, each label once, for the
    /// reader to answer before it starts.
    pub fn prompts(&self, cx: &App) -> Vec<Prompt> {
        let Some(workspace) = self.workspace.upgrade() else {
            return Vec::new();
        };
        let workspace = workspace.read(cx);
        let headers = workspace.global_headers();
        let mut prompts: Vec<Prompt> = Vec::new();
        for planned in &self.planned {
            let Some(api) = workspace.tree_data().apis.iter().find(|api| api.id == planned.api) else {
                continue;
            };
            let needs = send::needs_with_host_mappings(
                &api.request,
                &headers,
                &workspace.inherited(&api.id),
                crate::states::active_host_mappings(cx),
            );
            for prompt in needs.prompts {
                if !prompts.iter().any(|known| known.label == prompt.label) {
                    prompts.push(prompt);
                }
            }
        }
        prompts
    }

    /// Starts the run over again: the APIs as they are now, once for each
    /// row of `data` (CSV or a JSON array; blank is once), with what was
    /// typed for its `prompt`s and `options`. A data file that does not read
    /// starts nothing and says why.
    pub fn start(
        &mut self,
        data: &str,
        prompts: HashMap<String, String>,
        options: RunOptions,
        cx: &mut Context<Self>,
    ) -> Result<(), DataError> {
        let rows = rules::rows(data)?;
        let Some(workspace) = self.workspace.upgrade() else {
            return Ok(());
        };
        let folder = self.folder.clone();
        let missing = {
            let workspace = workspace.read(cx);
            !workspace.bodies_present(&workspace.apis_in(folder.as_ref()))
        };
        if missing {
            let data = data.to_string();
            let run = cx.entity();
            workspace.update(cx, |workspace, cx| {
                let ids = workspace.apis_in(folder.as_ref());
                workspace.with_bodies(
                    ids,
                    Box::new(move |_, cx| {
                        // Release WorkspaceState before `start` reads it again.
                        cx.defer(move |cx| {
                            run.update(cx, |run, cx| {
                                let _ = run.start(&data, prompts, options, cx);
                            });
                        });
                    }),
                    cx,
                );
            });
            return Ok(());
        }
        let (sender, steps, step_snapshots, target_name) = {
            let workspace = workspace.read(cx);
            let data = workspace.tree_data();
            let tree = workspace.tree();
            let target_name = match &self.folder {
                Some(folder) => tree
                    .get(folder)
                    .map(|node| node.name().to_string())
                    .unwrap_or_else(|| workspace.collection().name.clone()),
                None => workspace.collection().name.clone(),
            };
            let apis: Vec<_> = rules::plan(data, self.folder.as_ref())
                .into_iter()
                .filter_map(|id| data.apis.iter().find(|api| api.id == id))
                .collect();
            self.planned = apis
                .iter()
                .map(|api| Planned {
                    api: api.id.clone(),
                    name: api.name.clone(),
                    method: api.request.method,
                    uri: api.request.uri.clone(),
                })
                .collect();
            let step_snapshots: Vec<StepSnapshot> = apis
                .iter()
                .map(|api| StepSnapshot {
                    api: api.id.clone(),
                    place: rules::place(tree, &api.id),
                    method: api.request.method,
                    uri: api.request.uri.clone(),
                    assertions: api.request.assertions.clone(),
                })
                .collect();
            let steps: Vec<RunStep> = apis
                .into_iter()
                .map(|api| RunStep {
                    api: api.id.clone(),
                    name: api.name.clone(),
                    request: api.request.clone(),
                    inherited: workspace.inherited(&api.id),
                })
                .collect();
            (workspace.run_sender(cx), steps, step_snapshots, target_name)
        };
        let by = cx
            .try_global::<super::AppStore>()
            .and_then(|store| store.state().read(cx).me())
            .map(|me| me.account.name.clone())
            .unwrap_or_default();
        self.snapshot = Some(RunSnapshot {
            started_at: Timestamp::from_unix(jiff::Timestamp::now().as_second()),
            target_name,
            environment_id: sender.environment.as_ref().map(|env| env.id.clone()),
            environment_name: sender
                .environment
                .as_ref()
                .map(|env| env.name.clone())
                .unwrap_or_default(),
            by,
            secrets: sender.secrets.clone(),
            steps: step_snapshots,
        });
        self.saved_record_id = None;
        remember_typed(&self.collection, &prompts, cx);
        self.passes = rows.len().max(1);
        self.results.clear();
        self.took = None;
        let started = Instant::now();
        self.started = Some(started);
        let (told, mut telling) = mpsc::unbounded::<StepResult>();
        let executor = cx.background_executor().clone();
        let sleep = Arc::new(move |duration: std::time::Duration| {
            let timer = executor.timer(duration);
            Box::pin(async move {
                timer.await;
            }) as std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
        });
        let call = cyberapi_service::run_with_options(
            sender,
            self.collection.clone(),
            steps,
            rows,
            Answers { file: None, prompts },
            options,
            sleep,
            Arc::new(move |result| {
                let _ = told.unbounded_send(result);
            }),
        );
        let work = cx.background_spawn(call);
        self.running = Some(cx.spawn(async move |this, cx| {
            // Dropped with this task, the run stops.
            let _work = work;
            while let Some(first) = telling.next().await {
                let mut told = vec![first];
                while let Ok(more) = telling.try_recv() {
                    told.push(more);
                }
                if this.update(cx, |this, cx| this.told(told, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(FRAME).await;
            }
            let _ = this.update(cx, |this, cx| {
                this.running = None;
                this.took = Some(started.elapsed());
                this.ended(cx);
                cx.notify();
            });
        }));
        cx.notify();
        Ok(())
    }

    /// A9: the run's suite name and cases, for JUnit XML and HTML reports.
    pub fn report_cases(&self, cx: &App) -> (String, Vec<Case>) {
        let Some(workspace) = self.workspace.upgrade() else {
            return (String::new(), Vec::new());
        };
        let workspace = workspace.read(cx);
        let tree = workspace.tree();
        let data = workspace.tree_data();
        let suite = match &self.folder {
            Some(folder) => tree
                .get(folder)
                .map(|node| node.name().to_string())
                .unwrap_or_else(|| workspace.collection().name.clone()),
            None => workspace.collection().name.clone(),
        };
        let numbered = self.passes > 1;
        let cases = self
            .results
            .iter()
            .map(|result| {
                let api_id = self.planned.get(result.step).map(|planned| &planned.api);
                let place = api_id.map(|id| rules::place(tree, id)).unwrap_or_default();
                let (assertions, script_tests) = (
                    api_id
                        .and_then(|id| data.apis.iter().find(|api| &api.id == id))
                        .map(|api| api.request.assertions.as_slice())
                        .unwrap_or_default(),
                    &result.script_tests,
                );
                rules::case_of_with_scripts(
                    result.pass,
                    &place,
                    numbered,
                    &result.response,
                    &result.outcomes,
                    assertions,
                    script_tests,
                )
            })
            .collect();
        (suite, cases)
    }

    fn told(&mut self, told: Vec<StepResult>, cx: &mut Context<Self>) {
        self.results.extend(told);
        cx.notify();
    }

    /// Stops the run where it is: what was sent stays.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if self.running.take().is_some() {
            self.took = self.started.map(|started| started.elapsed());
            self.ended(cx);
            cx.notify();
        }
    }

    /// What the run sent is in the histories: the API open shows it.
    /// A12: persist a [`RunRecord`] if anything ran.
    fn ended(&mut self, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let sent: Vec<ItemId> = self
            .results
            .iter()
            .filter_map(|result| self.planned.get(result.step).map(|planned| planned.api.clone()))
            .collect();
        let last_runtime = self.results.last().map(|res| res.runtime.clone());
        let storage = workspace.update(cx, |workspace, cx| {
            workspace.ran(&sent, cx);
            if let Some(runtime) = last_runtime {
                workspace.apply_run_runtime(runtime, cx);
            }
            workspace.run_records_storage().clone()
        });
        if self.results.is_empty() {
            return;
        }
        let Some(snapshot) = self.snapshot.take() else {
            return;
        };
        let steps = self
            .results
            .iter()
            .filter_map(|result| {
                let meta = snapshot.steps.get(result.step)?;
                Some(step_from_result(StepInput {
                    pass: result.pass,
                    api: meta.api.clone(),
                    place: &meta.place,
                    fallback_method: meta.method,
                    fallback_uri: &meta.uri,
                    attempts: result.attempts,
                    response: &result.response,
                    outcomes: &result.outcomes,
                    assertions: &meta.assertions,
                    script_tests: &result.script_tests,
                    secrets: &snapshot.secrets,
                }))
            })
            .collect();
        let mut record = RunRecord {
            id: String::new(),
            collection: self.collection.clone(),
            folder: self.folder.clone(),
            target_name: snapshot.target_name,
            trigger: RunTrigger::Manual { by: snapshot.by },
            environment_id: snapshot.environment_id,
            environment_name: snapshot.environment_name,
            started_at: snapshot.started_at,
            duration_ms: u64::try_from(self.took.unwrap_or_default().as_millis()).unwrap_or(u64::MAX),
            passes: u32::try_from(self.passes.max(1)).unwrap_or(u32::MAX),
            total: 0,
            passed: 0,
            failed: 0,
            skipped: 0,
            steps,
        };
        record.recount();
        super::run_store(
            cx,
            storage.runs().add(record, MANUAL_RUN_LIMIT),
            |this, result, cx| match result {
                Ok(kept) => {
                    this.saved_record_id = Some(kept.id);
                    cx.notify();
                }
                Err(error) => tracing::warn!(%error, "could not save the run record"),
            },
        );
    }
}
