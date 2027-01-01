//! A3: a run — the APIs of a folder or a project sent one after another,
//! once or once for each row of a data file, each pass's values (the row's,
//! and what each API took from its answer, A2) read by the requests after
//! them (`cyberapi_core::run`). Every send is kept in the history as any
//! send is; how each went is told as it ends, to be shown.

use crate::send::{SendFailure, Sender, send_detailed_inner};
use crate::send_scripts::{
    SendInnerOptions, SendMeta, SendOptions, load_raw_variables, resolve_variables, runtime_from_pairs,
};
use cyberapi_core::assertions::{self, Outcomes};
use cyberapi_core::inherit::Inherited;
use cyberapi_core::model::{HttpRequest, Variable};
use cyberapi_core::response::HttpResponse;
use cyberapi_core::run::{self as rules, RunOptions, Values};
use cyberapi_core::run_plan::{ConditionOutcome, StepCondition};
use cyberapi_core::script::{RuntimeValues, ScriptTestResult};
use cyberapi_core::template::Answers;
use cyberapi_core::{CollectionId, ItemId};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

/// One API of a run, as the caller holds it now: its request, what it
/// takes from its folders and its project (#66), and its run condition.
#[derive(Clone, Debug, Default)]
pub struct RunStep {
    pub api: ItemId,
    pub name: String,
    pub request: HttpRequest,
    pub inherited: Inherited,
    pub condition: StepCondition,
}

/// A step in an orchestrated run plan: either an executable API step or a
/// pre-skipped entry (e.g. a deleted API or browser OAuth API in headless mode).
#[derive(Clone, Debug)]
pub enum PlannedStep {
    Step(Box<RunStep>),
    Skipped { api: ItemId, name: String, reason: String },
}

/// Execution inputs and callbacks for [`run_planned_with_options`].
pub struct RunPlanExecution {
    pub collection: CollectionId,
    pub steps: Vec<PlannedStep>,
    pub rows: Vec<Values>,
    pub answers: Answers,
    pub options: RunOptions,
    pub sleep: SleepFn,
    pub report: Arc<dyn Fn(StepResult) + Send + Sync>,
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
    /// When `Some`, the step was cleanly skipped rather than sent.
    pub skipped: Option<String>,
}

impl StepResult {
    /// It was answered, and every assertion + script test held.
    /// Returns `false` when the step was skipped.
    pub fn held(&self) -> bool {
        if self.skipped.is_some() {
            return false;
        }
        match &self.response {
            Ok(response) => rules::held_with_scripts(response, &self.outcomes, &self.script_tests),
            Err(_) => false,
        }
    }

    /// True when the step was skipped rather than executed.
    pub fn is_skipped(&self) -> bool {
        self.skipped.is_some()
    }
}

fn skipped_result(pass: usize, step: usize, reason: String, runtime: &RuntimeValues) -> StepResult {
    StepResult {
        pass,
        step,
        attempts: 0,
        response: Err(reason.clone()),
        outcomes: Vec::new(),
        script_tests: Vec::new(),
        extracted: Vec::new(),
        runtime: runtime.clone(),
        skipped: Some(reason),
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
    let planned = steps.into_iter().map(|s| PlannedStep::Step(Box::new(s))).collect();
    run_planned_with_options(
        sender,
        RunPlanExecution {
            collection,
            steps: planned,
            rows,
            answers,
            options,
            sleep,
            report,
        },
    )
    .await;
}

struct StepExecCtx<'a> {
    sender: &'a Sender,
    collection: &'a CollectionId,
    answers: &'a Answers,
    preloaded_vars: Option<&'a [Variable]>,
    total_passes: u32,
    max_attempts: u32,
    delay: Duration,
    sleep: &'a SleepFn,
}

async fn execute_single_step(
    ctx: &StepExecCtx<'_>,
    step: &RunStep,
    pass: usize,
    index: usize,
    row: &Values,
    runtime: &RuntimeValues,
) -> StepResult {
    let mut attempt = 0;
    loop {
        attempt += 1;
        if attempt > 1 && !ctx.delay.is_zero() {
            (ctx.sleep)(ctx.delay).await;
        }
        let mut step_sender = Sender {
            inherited: step.inherited.clone(),
            runtime: runtime.to_pairs(),
            ..ctx.sender.clone()
        };
        step_sender.inherited = step.inherited.clone();
        let sent = send_detailed_inner(
            step_sender,
            ctx.collection.clone(),
            step.api.clone(),
            step.request.clone(),
            SendInnerOptions {
                options: SendOptions {
                    answers: ctx.answers.clone(),
                    watch: None,
                    values: row,
                    meta: SendMeta {
                        api_name: step.name.clone(),
                        iteration: u32::try_from(pass).unwrap_or(u32::MAX),
                        iteration_count: ctx.total_passes,
                    },
                    raw_variables: ctx.preloaded_vars,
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
                let outcomes = assertions::check_all_with_schemas(
                    &step.request.assertions,
                    &outcome.response,
                    json.as_ref(),
                    &step.request.examples,
                    &step.inherited.schemas,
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
            skipped: None,
        };
        if result.held() || attempt >= ctx.max_attempts {
            return result;
        }
    }
}

/// Sends planned steps (including conditional skipping and missing/pre-skipped steps).
pub async fn run_planned_with_options(sender: Sender, exec: RunPlanExecution) {
    let options = exec.options.bounded();
    let delay = options.delay();
    let max_attempts = 1 + options.retries;
    let passes = if exec.rows.is_empty() {
        vec![Values::new()]
    } else {
        exec.rows
    };
    let has_active_steps = exec.steps.iter().any(|s| matches!(s, PlannedStep::Step(_)));
    let preloaded_vars = if has_active_steps {
        load_raw_variables(&sender.storage, &exec.collection).await.ok()
    } else {
        None
    };
    let base_vars = preloaded_vars
        .as_deref()
        .map(|raw| resolve_variables(raw, &sender))
        .unwrap_or_default();
    let mut runtime = runtime_from_pairs(&sender.runtime);
    let total_passes = u32::try_from(passes.len()).unwrap_or(u32::MAX);
    let ctx = StepExecCtx {
        sender: &sender,
        collection: &exec.collection,
        answers: &exec.answers,
        preloaded_vars: preloaded_vars.as_deref(),
        total_passes,
        max_attempts,
        delay,
        sleep: &exec.sleep,
    };
    let mut first_send = true;
    'run: for (pass, row) in passes.into_iter().enumerate() {
        let mut previous_passed = true;
        // Data row overrides stay isolated to this pass (`run_row_vars`) and
        // never pollute persisted session `runtime`.
        for (index, planned) in exec.steps.iter().enumerate() {
            let step = match planned {
                PlannedStep::Skipped { reason, .. } => {
                    (exec.report)(skipped_result(pass, index, reason.clone(), &runtime));
                    continue;
                }
                PlannedStep::Step(step) => step,
            };
            let runtime_pairs = runtime.to_pairs();
            if let ConditionOutcome::Skip(reason) = step.condition.evaluate(
                previous_passed,
                &row,
                &runtime_pairs,
                &step.inherited,
                &step.request.variables,
                &base_vars,
            ) {
                (exec.report)(skipped_result(pass, index, reason, &runtime));
                continue;
            }
            if !first_send && !delay.is_zero() {
                (exec.sleep)(delay).await;
            }
            first_send = false;
            let result = execute_single_step(&ctx, step, pass, index, &row, &runtime).await;
            let step_held = result.held();
            previous_passed = previous_passed && step_held;
            runtime = result.runtime.clone();
            (exec.report)(result);
            if !step_held && options.bail {
                break 'run;
            }
        }
    }
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
