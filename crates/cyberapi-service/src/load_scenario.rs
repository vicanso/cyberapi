//! Multi-step `RunPlan` scenario execution for load tests (`LoadTarget::Scenario`),
//! keeping per-iteration `RuntimeValues` strictly isolated and never mutating
//! `HistoryStore`, `PrefStore::runtime_values`, or `CookieStore`.

use crate::load::{ResolvedPrepCtx, StopWaiters, exchange_to_response, grpc_code, prepare_resolved_request};
use crate::send::{SendFailure, Sender};
use crate::send_scripts::{
    self, PostPhaseArgs, PrePhaseArgs, SendMeta, inherited_draft_headers, load_raw_variables, merge_variables,
    resolve_variables, runtime_from_pairs,
};
use cyberapi_core::assertions::{self, Assertion};
use cyberapi_core::cookie::Cookie;
use cyberapi_core::grpc::GrpcBody;
use cyberapi_core::inherit::Inherited;
use cyberapi_core::load::{Plan, Sample};
use cyberapi_core::model::{HttpMethod, HttpRequest, Variable};
use cyberapi_core::run_plan::{ConditionOutcome, StepCondition};
use cyberapi_core::script::{RuntimeValues, ScriptRequestDraft};
use cyberapi_core::secrets::{self, SecretValues};
use cyberapi_core::send::{self, PreparedRequest};
use cyberapi_core::template::{Answers, Env, Op};
use cyberapi_core::{CollectionId, ItemId};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use web_time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// One enabled `RunPlan` step executed sequentially within each virtual worker iteration.
#[derive(Clone, Debug, Default)]
pub struct LoadScenarioStep {
    pub api: ItemId,
    pub name: String,
    pub request: HttpRequest,
    pub inherited: Inherited,
    pub condition: StepCondition,
}

pub(crate) struct ScenarioBase {
    steps: Vec<LoadScenarioStep>,
    base_vars: Vec<Variable>,
    responses: HashMap<String, Value>,
    referenced_responses: HashSet<String>,
    answers: Answers,
    env: Env,
    op: Op,
    effective_secrets: SecretValues,
    utc_offset: i32,
    seed: u64,
    initial_runtime: RuntimeValues,
    jar_cookies: Vec<Cookie>,
}

struct ScenarioNeeds {
    responses: Vec<String>,
    env: Vec<String>,
    op: Vec<String>,
}

fn collect_unique(target: &mut Vec<String>, items: Vec<String>) {
    for item in items {
        if !target.contains(&item) {
            target.push(item);
        }
    }
}

fn gather_scenario_needs(
    sender: &Sender,
    steps: &[LoadScenarioStep],
    base_vars: &[Variable],
    answers: &Answers,
) -> Result<ScenarioNeeds, String> {
    let mut all_prompts = Vec::new();
    let (mut responses, mut env, mut op) = (Vec::new(), Vec::new(), Vec::new());

    for step in steps {
        let mut step_sender = sender.for_request(&step.request);
        step_sender.inherited = step.inherited.clone();
        let merged = merge_variables(
            base_vars,
            &step_sender.inherited,
            &step.request.variables,
            &sender.runtime,
            &[],
            &[],
        );
        let (effective_inherited, global_host_mappings) = step_sender.effective_host_mappings();
        let needs = send::needs_with_host_mappings(&step.request, &merged, &effective_inherited, global_host_mappings);
        for prompt in needs.prompts {
            if !all_prompts
                .iter()
                .any(|p: &cyberapi_core::template::Prompt| p.label == prompt.label)
            {
                all_prompts.push(prompt);
            }
        }
        collect_unique(&mut responses, needs.responses);
        collect_unique(&mut env, needs.env);
        collect_unique(&mut op, needs.op);
    }

    let missing = answers.unanswered(&all_prompts);
    if !missing.is_empty() {
        return Err(SendFailure::Unanswered {
            labels: missing.into_iter().map(str::to_string).collect(),
        }
        .to_string());
    }
    Ok(ScenarioNeeds { responses, env, op })
}

pub(crate) async fn prepare_scenario_base(
    sender: &Sender,
    collection: &CollectionId,
    steps: Vec<LoadScenarioStep>,
    answers: &Answers,
) -> Result<ScenarioBase, String> {
    if steps.is_empty() {
        return Err("run plan has no enabled steps".to_string());
    }
    let raw_vars = load_raw_variables(&sender.storage, collection)
        .await
        .map_err(|failure| failure.to_string())?;
    let base_vars = resolve_variables(&raw_vars, sender);
    let initial_runtime = runtime_from_pairs(&sender.runtime);
    let needs = gather_scenario_needs(sender, &steps, &base_vars, answers)?;
    let referenced_responses: HashSet<String> = needs.responses.iter().cloned().collect();
    let stored_responses = if needs.responses.is_empty() {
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
    Ok(ScenarioBase {
        steps,
        base_vars,
        responses: stored_responses
            .iter()
            .filter_map(|resp| Some((resp.api.to_string(), resp.body_json()?)))
            .collect(),
        referenced_responses,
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

struct PreparedStepTurn {
    effective_sender: Sender,
    effective_req: HttpRequest,
    draft: ScriptRequestDraft,
    prepared: PreparedRequest,
}

async fn prepare_scenario_step(
    base: &ScenarioBase,
    sender: &Sender,
    step: &LoadScenarioStep,
    runtime: &mut RuntimeValues,
    responses: &HashMap<String, Value>,
    step_seed: u64,
) -> Result<PreparedStepTurn, String> {
    if step.request.method == HttpMethod::WebSocket {
        return Err(SendFailure::WebSocket.to_string());
    }
    if step.request.method == HttpMethod::Grpc && GrpcBody::read(&step.request.body).client_streams() {
        return Err(SendFailure::GrpcStream.to_string());
    }
    let mut step_sender = sender.for_request(&step.request);
    step_sender.inherited = step.inherited.clone();
    step_sender.runtime = runtime.to_pairs();
    let meta = SendMeta {
        api_name: step.name.clone(),
        iteration: 0,
        iteration_count: 0,
    };
    let pre_layers = step_sender.inherited.pre_layers(&step.api, &step.name, &step.request);
    let (effective_req, mut effective_sender, draft, next_runtime, removed_headers) = if pre_layers.is_empty() {
        let draft = ScriptRequestDraft::from_request(
            &step.request,
            inherited_draft_headers(&base.base_vars, &step_sender.inherited),
        );
        (step.request.clone(), step_sender, draft, runtime.clone(), Vec::new())
    } else {
        let applied = send_scripts::run_pre_phase(PrePhaseArgs {
            sender: &step_sender,
            api: &step.api,
            meta: &meta,
            request: &step.request,
            layers: pre_layers,
            base_vars: &base.base_vars,
            runtime: runtime.clone(),
            row_vars: &[],
            preloaded_cookies: Some(&base.jar_cookies),
        })
        .await
        .map_err(|failure| secrets::mask(&failure.to_string(), &base.effective_secrets))?;
        let mut modified = step.request.clone();
        applied.draft.apply_to_request(&mut modified);
        let mut eff_sender = step_sender;
        eff_sender.inherited.headers = applied.draft.filter_headers(&eff_sender.inherited.headers);
        let removed = applied.draft.removed_inherited_headers.clone();
        (modified, eff_sender, applied.draft, applied.runtime, removed)
    };
    *runtime = next_runtime;
    effective_sender.runtime = runtime.to_pairs();
    let prepared = prepare_resolved_request(ResolvedPrepCtx {
        effective_sender: &effective_sender,
        api: &step.api,
        meta: &meta,
        effective_req: &effective_req,
        base_vars: &base.base_vars,
        runtime: runtime.clone(),
        removed_headers: &removed_headers,
        responses,
        answers: &base.answers,
        env: &base.env,
        op: &base.op,
        utc_offset: base.utc_offset,
        seed: step_seed,
        effective_secrets: &base.effective_secrets,
        jar_cookies: &base.jar_cookies,
    })
    .await?;
    Ok(PreparedStepTurn {
        effective_sender,
        effective_req,
        draft,
        prepared,
    })
}

struct StepRunCtx<'a> {
    base: &'a ScenarioBase,
    sender: &'a Sender,
    plan: &'a Plan,
    begun: Instant,
    assertion_seq: &'a AtomicU32,
}

fn error_sample(step_name: &str, at: Duration, took: Duration, error: String) -> Sample {
    Sample {
        at,
        took,
        status: None,
        grpc: None,
        error: Some(error),
        size: 0,
        step: Some(step_name.to_string()),
        assertion_checked: false,
        assertion_failed: false,
    }
}

struct ExchangeOutcome {
    exchange: cyberapi_http::Exchange,
    took: Duration,
    sent_url: String,
}

async fn run_scenario_post_scripts(
    ctx: &StepRunCtx<'_>,
    step: &LoadScenarioStep,
    turn: &mut PreparedStepTurn,
    post_layers: Vec<cyberapi_core::script::ScriptLayer>,
    response: &cyberapi_core::response::HttpResponse,
    runtime: &mut RuntimeValues,
) -> bool {
    turn.effective_req.uri = response.url.clone();
    turn.effective_sender.secrets = ctx.base.effective_secrets.clone();
    let meta = SendMeta {
        api_name: step.name.clone(),
        iteration: 0,
        iteration_count: 0,
    };
    let post_out = send_scripts::run_post_phase(PostPhaseArgs {
        sender: &turn.effective_sender,
        api: &step.api,
        meta: &meta,
        request: &turn.effective_req,
        layers: post_layers,
        draft: turn.draft.clone(),
        base_vars: &ctx.base.base_vars,
        runtime: runtime.clone(),
        row_vars: &[],
        response,
        sent_url: &response.url,
        preloaded_cookies: Some(&ctx.base.jar_cookies),
    })
    .await;
    *runtime = post_out.runtime;
    post_out.tests.iter().all(|t| t.passed)
}

async fn finish_scenario_exchange(
    ctx: &StepRunCtx<'_>,
    step: &LoadScenarioStep,
    mut turn: PreparedStepTurn,
    outcome: ExchangeOutcome,
    runtime: &mut RuntimeValues,
    responses: &mut HashMap<String, Value>,
) -> (Sample, bool) {
    let ExchangeOutcome {
        exchange,
        took,
        sent_url,
    } = outcome;
    let status = exchange.status;
    let grpc = (step.request.method == HttpMethod::Grpc).then(|| grpc_code(&exchange));
    let body_size = exchange.body_size;
    let has_active_assertions = step.request.assertions.iter().any(Assertion::is_active);
    let post_layers = turn
        .effective_sender
        .inherited
        .post_layers(&step.api, &step.name, &step.request);
    let needs_extractions = !step.request.extractions.is_empty();
    let needs_ref_response = ctx.base.referenced_responses.contains(step.api.as_str());
    let should_sample = has_active_assertions
        && ctx
            .plan
            .assertion_sample
            .should_check(ctx.assertion_seq.fetch_add(1, Ordering::Relaxed));

    if !needs_extractions && post_layers.is_empty() && !needs_ref_response && !should_sample {
        let sample = Sample {
            at: ctx.begun.elapsed(),
            took,
            status: Some(status),
            grpc,
            error: None,
            size: body_size,
            step: Some(step.name.clone()),
            assertion_checked: false,
            assertion_failed: false,
        };
        let held = !sample.failed();
        return (sample, held);
    }

    let response = exchange_to_response(&step.request, exchange, took, sent_url);
    if needs_extractions {
        let extracted = assertions::extract_all(&step.request.extractions, &response);
        runtime.apply_extracted(&extracted);
    }
    if needs_ref_response && let Some(json) = response.body_json() {
        responses.insert(step.api.to_string(), json);
    }
    let script_tests_passed = if post_layers.is_empty() {
        true
    } else {
        run_scenario_post_scripts(ctx, step, &mut turn, post_layers, &response, runtime).await
    };

    let (assertion_checked, assertion_failed) = if should_sample {
        let json = assertions::reads_json(&step.request.assertions)
            .then(|| response.body_json())
            .flatten();
        let outcomes = assertions::check_all_with_schemas(
            &step.request.assertions,
            &response,
            json.as_ref(),
            &step.request.examples,
            &step.inherited.schemas,
        );
        let (passed, total) = assertions::tally(&outcomes);
        (true, passed < total)
    } else {
        (false, false)
    };

    let sample = Sample {
        at: ctx.begun.elapsed(),
        took,
        status: Some(status),
        grpc,
        error: None,
        size: body_size,
        step: Some(step.name.clone()),
        assertion_checked,
        assertion_failed,
    };
    let held = !sample.failed() && script_tests_passed;
    (sample, held)
}

async fn execute_scenario_step(
    ctx: &StepRunCtx<'_>,
    step: &LoadScenarioStep,
    runtime: &mut RuntimeValues,
    responses: &mut HashMap<String, Value>,
    step_seed: u64,
) -> (Sample, bool) {
    let turn = match prepare_scenario_step(ctx.base, ctx.sender, step, runtime, responses, step_seed).await {
        Ok(prepared) => prepared,
        Err(error) => {
            let masked = secrets::mask(&error, &ctx.base.effective_secrets);
            return (
                error_sample(&step.name, ctx.begun.elapsed(), Duration::ZERO, masked),
                false,
            );
        }
    };
    let sent_url = turn.prepared.url.clone();
    let at = Instant::now();
    let answered = ctx.sender.engine.send_pooled(turn.prepared.clone()).await;
    let took = at.elapsed();
    match answered {
        Ok(exchange) => {
            let outcome = ExchangeOutcome {
                exchange,
                took,
                sent_url,
            };
            finish_scenario_exchange(ctx, step, turn, outcome, runtime, responses).await
        }
        Err(error) => {
            let masked = secrets::mask(&error.to_string(), &ctx.base.effective_secrets);
            (error_sample(&step.name, ctx.begun.elapsed(), took, masked), false)
        }
    }
}

pub(crate) async fn run_scenario_load(
    sender: Sender,
    collection: CollectionId,
    steps: Vec<LoadScenarioStep>,
    answers: Answers,
    plan: Plan,
    sleep: crate::run::SleepFn,
    report: Arc<dyn Fn(Sample) + Send + Sync>,
) -> Result<(), String> {
    let base = Arc::new(prepare_scenario_base(&sender, &collection, steps, &answers).await?);
    let plan = plan.bounded();
    let started = AtomicU32::new(0);
    let assertion_seq = AtomicU32::new(0);
    let stop_waiters = Arc::new(StopWaiters::default());
    let begun = Instant::now();
    let ctx = StepRunCtx {
        base: &base,
        sender: &sender,
        plan: &plan,
        begun,
        assertion_seq: &assertion_seq,
    };

    let worker = |worker_idx: u32| {
        let stop_waiters = stop_waiters.clone();
        let report = report.clone();
        let sleep = sleep.clone();
        let base = &base;
        let started = &started;
        let ctx = &ctx;
        async move {
            let delay = plan.worker_delay(worker_idx);
            if !stop_waiters.wait_or_stop(delay, &sleep, begun, &plan).await {
                return;
            }
            'worker: loop {
                if !plan.goes_on(started.load(Ordering::Relaxed), begun.elapsed()) {
                    stop_waiters.notify_all();
                    break;
                }
                let mut runtime = base.initial_runtime.clone();
                let mut responses = base.responses.clone();
                let mut previous_passed = true;
                let mut ran_any = false;
                for (step_idx, step) in base.steps.iter().enumerate() {
                    let runtime_pairs = runtime.to_pairs();
                    if let ConditionOutcome::Skip(_) = step.condition.evaluate(
                        previous_passed,
                        &[],
                        &runtime_pairs,
                        &step.inherited,
                        &step.request.variables,
                        &base.base_vars,
                    ) {
                        continue;
                    }
                    let turn = started.fetch_add(1, Ordering::Relaxed);
                    if !plan.goes_on(turn, begun.elapsed()) {
                        stop_waiters.notify_all();
                        break 'worker;
                    }
                    ran_any = true;
                    let step_seed = base
                        .seed
                        .wrapping_add(u64::from(turn).wrapping_mul(0x9E37_79B9_7F4A_7C15))
                        .wrapping_add(step_idx as u64);
                    let (sample, step_held) =
                        execute_scenario_step(ctx, step, &mut runtime, &mut responses, step_seed).await;
                    previous_passed = previous_passed && step_held;
                    report(sample);
                }
                if !ran_any {
                    break;
                }
            }
        }
    };

    futures::future::join_all((0..plan.senders_needed()).map(worker)).await;
    Ok(())
}
