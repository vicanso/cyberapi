//! A3: a run of a folder's APIs or the project's (`cyberapi_service::run`):
//! what it sends, in the tree's order, and how each send went as it comes.
//! The run is only shown: a new one, or closing it, forgets it; what it
//! sent is in each API's history.

use super::WorkspaceState;
use super::api::remember_typed;
use cyberapi_core::assertions::Assertion;
use cyberapi_core::model::HttpMethod;
use cyberapi_core::run::{self as rules, Case, DataError, Place, RunOptions};
use cyberapi_core::run_plan::{RunPlan, StepCondition};
use cyberapi_core::run_record::{MANUAL_RUN_LIMIT, RunRecord, RunTrigger, StepInput, step_from_result};
use cyberapi_core::secrets::SecretValues;
use cyberapi_core::send;
use cyberapi_core::template::{Answers, Prompt};
use cyberapi_core::{CollectionId, EnvironmentId, ItemId, Timestamp};
use cyberapi_service::{PlannedStep, RunPlanExecution, RunStep, StepResult};
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::{App, AppContext as _, Context, Entity, Task, WeakEntity};
use std::collections::HashMap;
use std::sync::Arc;
use web_time::{Duration, Instant};

/// What a frame takes in of a run's news at once.
const FRAME: Duration = Duration::from_millis(50);

/// Which target a runner execution covers: whole project, a folder, a saved
/// plan, or a temporary local plan (viewers or ad-hoc editing).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunTarget {
    WholeProject,
    Folder(ItemId),
    Plan(String),
    LocalPlan(RunPlan),
}

/// An API a run sends, as its list shows it.
#[derive(Clone)]
pub struct Planned {
    pub api: ItemId,
    pub name: String,
    pub method: HttpMethod,
    pub uri: String,
    pub condition: StepCondition,
    pub missing: bool,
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
    target: RunTarget,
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

fn plan_steps_to_planned(workspace: &WorkspaceState, plan: &RunPlan) -> Vec<Planned> {
    let data = workspace.tree_data();
    plan.steps
        .iter()
        .filter(|step| step.enabled)
        .map(|step| match data.apis.iter().find(|api| api.id == step.api) {
            Some(api) => Planned {
                api: api.id.clone(),
                name: api.name.clone(),
                method: api.request.method,
                uri: api.request.uri.clone(),
                condition: step.condition.clone(),
                missing: false,
            },
            None => Planned {
                api: step.api.clone(),
                name: step.api.as_str().to_string(),
                method: HttpMethod::Get,
                uri: String::new(),
                condition: step.condition.clone(),
                missing: true,
            },
        })
        .collect()
}

fn compute_planned(workspace: &WorkspaceState, target: &RunTarget) -> Vec<Planned> {
    let data = workspace.tree_data();
    let folder_steps = |folder: Option<&ItemId>| -> Vec<Planned> {
        rules::plan(data, folder)
            .into_iter()
            .filter_map(|id| data.apis.iter().find(|api| api.id == id))
            .map(|api| Planned {
                api: api.id.clone(),
                name: api.name.clone(),
                method: api.request.method,
                uri: api.request.uri.clone(),
                condition: StepCondition::Always,
                missing: false,
            })
            .collect()
    };
    match target {
        RunTarget::WholeProject => folder_steps(None),
        RunTarget::Folder(fid) => folder_steps(Some(fid)),
        RunTarget::Plan(id) => workspace
            .run_plan(id)
            .map(|plan| plan_steps_to_planned(workspace, plan))
            .unwrap_or_default(),
        RunTarget::LocalPlan(plan) => plan_steps_to_planned(workspace, plan),
    }
}

fn target_display_name(workspace: &WorkspaceState, target: &RunTarget) -> String {
    let tree = workspace.tree();
    match target {
        RunTarget::WholeProject => workspace.collection().name.clone(),
        RunTarget::Folder(folder) => tree
            .get(folder)
            .map(|node| node.name().to_string())
            .unwrap_or_else(|| workspace.collection().name.clone()),
        RunTarget::Plan(id) => workspace
            .run_plan(id)
            .map(|plan| plan.name.clone())
            .unwrap_or_else(|| workspace.collection().name.clone()),
        RunTarget::LocalPlan(plan) => plan.name.clone(),
    }
}

fn target_api_ids(workspace: &WorkspaceState, target: &RunTarget) -> Vec<ItemId> {
    match target {
        RunTarget::WholeProject => workspace.apis_in(None),
        RunTarget::Folder(fid) => workspace.apis_in(Some(fid)),
        RunTarget::Plan(id) => workspace
            .run_plan(id)
            .map(|plan| {
                plan.steps
                    .iter()
                    .filter(|s| s.enabled)
                    .map(|s| s.api.clone())
                    .filter(|aid| workspace.tree_data().apis.iter().any(|a| &a.id == aid))
                    .collect()
            })
            .unwrap_or_default(),
        RunTarget::LocalPlan(plan) => plan
            .steps
            .iter()
            .filter(|s| s.enabled)
            .map(|s| s.api.clone())
            .filter(|aid| workspace.tree_data().apis.iter().any(|a| &a.id == aid))
            .collect(),
    }
}

impl RunState {
    pub fn new(workspace: Entity<WorkspaceState>, folder: Option<ItemId>, cx: &mut Context<Self>) -> Self {
        let target = folder.map(RunTarget::Folder).unwrap_or(RunTarget::WholeProject);
        Self::with_target(workspace, target, cx)
    }

    pub fn with_target(workspace: Entity<WorkspaceState>, target: RunTarget, cx: &mut Context<Self>) -> Self {
        let (collection, planned) = {
            let workspace = workspace.read(cx);
            (workspace.collection().id.clone(), compute_planned(workspace, &target))
        };
        Self {
            workspace: workspace.downgrade(),
            collection,
            target,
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

    /// Current runner target.
    pub fn target(&self) -> &RunTarget {
        &self.target
    }

    /// The folder it runs when targeting a single folder; `None` otherwise.
    pub fn folder(&self) -> Option<&ItemId> {
        match &self.target {
            RunTarget::Folder(id) => Some(id),
            _ => None,
        }
    }

    /// Currently active [`RunPlan`] definition when targeting a saved or local plan.
    pub fn active_plan(&self, cx: &App) -> Option<RunPlan> {
        let workspace = self.workspace.upgrade()?;
        let workspace = workspace.read(cx);
        match &self.target {
            RunTarget::Plan(id) => workspace.run_plan(id).cloned(),
            RunTarget::LocalPlan(plan) => Some(plan.clone()),
            _ => None,
        }
    }

    /// Switches target while idle and clears prior unstarted results.
    pub fn set_target(&mut self, target: RunTarget, cx: &mut Context<Self>) {
        if self.running() {
            return;
        }
        self.target = target;
        self.results.clear();
        self.started = None;
        self.took = None;
        self.saved_record_id = None;
        self.refresh_target(cx);
    }

    /// Recomputes planned steps from the latest workspace tree/plans.
    pub fn refresh_target(&mut self, cx: &mut Context<Self>) {
        if let Some(workspace) = self.workspace.upgrade() {
            self.planned = compute_planned(workspace.read(cx), &self.target);
        }
        cx.notify();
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

    /// How many sends held, and how many non-skipped sends failed.
    pub fn tally(&self) -> (usize, usize) {
        let held = self.results.iter().filter(|result| result.held()).count();
        let skipped = self.skipped_count();
        (held, self.results.len() - held - skipped)
    }

    /// How many steps were cleanly skipped (condition not met or missing API).
    pub fn skipped_count(&self) -> usize {
        self.results.iter().filter(|result| result.is_skipped()).count()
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
            if planned.missing {
                continue;
            }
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

    fn build_run_inputs(
        &mut self,
        workspace: &Entity<WorkspaceState>,
        cx: &App,
    ) -> (cyberapi_service::Sender, Vec<PlannedStep>, Vec<StepSnapshot>, String) {
        let workspace = workspace.read(cx);
        let data = workspace.tree_data();
        let tree = workspace.tree();
        let target_name = target_display_name(workspace, &self.target);
        self.planned = compute_planned(workspace, &self.target);
        let mut step_snapshots = Vec::with_capacity(self.planned.len());
        let mut steps = Vec::with_capacity(self.planned.len());
        for planned in &self.planned {
            if !planned.missing
                && let Some(api) = data.apis.iter().find(|api| api.id == planned.api)
            {
                step_snapshots.push(StepSnapshot {
                    api: api.id.clone(),
                    place: rules::place(tree, &api.id),
                    method: api.request.method,
                    uri: api.request.uri.clone(),
                    assertions: api.request.assertions.clone(),
                });
                steps.push(PlannedStep::Step(Box::new(RunStep {
                    api: api.id.clone(),
                    name: api.name.clone(),
                    request: api.request.clone(),
                    inherited: workspace.inherited(&api.id),
                    condition: planned.condition.clone(),
                })));
            } else {
                step_snapshots.push(StepSnapshot {
                    api: planned.api.clone(),
                    place: Place {
                        folders: String::new(),
                        name: planned.name.clone(),
                    },
                    method: HttpMethod::Get,
                    uri: String::new(),
                    assertions: Vec::new(),
                });
                steps.push(PlannedStep::Skipped {
                    api: planned.api.clone(),
                    name: planned.name.clone(),
                    reason: format!("API {} no longer exists in the project", planned.api.as_str()),
                });
            }
        }
        (workspace.run_sender(cx), steps, step_snapshots, target_name)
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
        let needed_apis = target_api_ids(workspace.read(cx), &self.target);
        let missing = {
            let workspace = workspace.read(cx);
            !workspace.bodies_present(&needed_apis)
        };
        if missing {
            let data = data.to_string();
            let run = cx.entity();
            workspace.update(cx, |workspace, cx| {
                workspace.with_bodies(
                    needed_apis,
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
        let (sender, steps, step_snapshots, target_name) = self.build_run_inputs(&workspace, cx);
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
        let call = cyberapi_service::run_planned_with_options(
            sender,
            RunPlanExecution {
                collection: self.collection.clone(),
                steps,
                rows,
                answers: Answers { file: None, prompts },
                options,
                sleep,
                report: Arc::new(move |result| {
                    let _ = told.unbounded_send(result);
                }),
            },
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
        let suite = target_display_name(workspace, &self.target);
        let numbered = self.passes > 1;
        let cases = self
            .results
            .iter()
            .map(|result| {
                let planned = self.planned.get(result.step);
                let place = planned
                    .map(|p| {
                        if p.missing {
                            Place {
                                folders: String::new(),
                                name: p.name.clone(),
                            }
                        } else {
                            rules::place(tree, &p.api)
                        }
                    })
                    .unwrap_or_default();
                if let Some(reason) = &result.skipped {
                    return rules::case_of_skipped(result.pass, &place, numbered, reason);
                }
                let assertions = planned
                    .filter(|p| !p.missing)
                    .and_then(|p| data.apis.iter().find(|api| api.id == p.api))
                    .map(|api| api.request.assertions.as_slice())
                    .unwrap_or_default();
                rules::case_of_with_scripts(
                    result.pass,
                    &place,
                    numbered,
                    &result.response,
                    &result.outcomes,
                    assertions,
                    &result.script_tests,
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
            .filter(|result| result.skipped.is_none())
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
                    skipped: result.skipped.as_deref(),
                    secrets: &snapshot.secrets,
                }))
            })
            .collect();
        let mut record = RunRecord {
            id: String::new(),
            collection: self.collection.clone(),
            folder: self.folder().cloned(),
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
