//! G7: bridge-side scheduled monitor execution, leader-elected cron loop,
//! OAuth handling, secret-masked run recording, and state-change alerts.

use crate::in_flight::InFlight;
use crate::notify::{CountedEngine, send_project_sync_notifications, send_webhook};
use cyberapi_core::cookie::CookieScope;
use cyberapi_core::model::HttpMethod;
use cyberapi_core::monitor::{
    CronSchedule, DEFAULT_MIN_INTERVAL_SECS, DEFAULT_MONITOR_RUN_LIMIT, MonitorAlert, MonitorHealth,
    browser_oauth_skip_reason, format_monitor_alert, should_notify,
};
use cyberapi_core::prefs::{SendPrefs, Timeouts};
use cyberapi_core::run::{self, Place, RunOptions};
use cyberapi_core::run_plan::StepCondition;
use cyberapi_core::run_record::{RunRecord, RunStepRecord, RunTrigger, StepInput, StepStatus, step_from_result};
use cyberapi_core::secrets::SecretValues;
use cyberapi_core::template::{Answers, NoEnv, NoFiles, NoOp};
use cyberapi_core::tree::Tree;
use cyberapi_core::{CollectionId, Timestamp, inherit, version};
use cyberapi_http::HttpEngine;
use cyberapi_service::{
    PlannedStep, RunPlanExecution, RunStep, ScriptEngine, Sender, SleepFn, StepResult, Tokens, run_planned_with_options,
};
use cyberapi_store::{Entity, MemoryStore, NewCollection, Refusal, StoreError, StoreFuture};
use cyberapi_store_sql::{ClaimedMonitor, LeaderKey, MonitorRunner, ProjectSyncEvent, SqlStore, parse_monitor_key};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

const SCHEDULER_POLL: Duration = Duration::from_secs(15);
const LEADER_RETRY: Duration = Duration::from_secs(5);
const CLAIM_LEASE_SECS: i64 = 15 * 60;
const DUE_BATCH_SIZE: usize = 16;

/// CLI / environment configuration for G7 scheduled monitors.
#[derive(Clone, Debug)]
pub struct MonitorOptions {
    pub key_file: Option<PathBuf>,
    pub min_interval_secs: u64,
    pub keep_runs: usize,
    pub public_url: Option<String>,
}

impl Default for MonitorOptions {
    fn default() -> Self {
        Self {
            key_file: None,
            min_interval_secs: DEFAULT_MIN_INTERVAL_SECS,
            keep_runs: DEFAULT_MONITOR_RUN_LIMIT,
            public_url: None,
        }
    }
}

/// Validates and loads monitor options (reading the 32-byte key file if set).
pub(crate) fn configure(options: MonitorOptions) -> Result<(Option<[u8; 32]>, u64, usize), String> {
    let key = match options.key_file {
        Some(path) => {
            let bytes = std::fs::read(&path)
                .map_err(|err| format!("cannot read monitor key file {}: {err}", path.display()))?;
            Some(parse_monitor_key(&bytes)?)
        }
        None => None,
    };
    let min_interval_secs = options.min_interval_secs.max(60);
    let keep_runs = options.keep_runs.max(1);
    Ok((key, min_interval_secs, keep_runs))
}

#[derive(Clone)]
pub(crate) struct MonitorService {
    store: SqlStore,
    engine: Arc<dyn HttpEngine>,
    in_flight: Arc<InFlight>,
    scripts: ScriptEngine,
    public_url: Option<String>,
    pending_notifications: Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>>,
    scheduler_running: Arc<AtomicBool>,
    last_scheduler_error: Arc<Mutex<Option<String>>>,
}

impl MonitorService {
    pub(crate) fn new(
        store: SqlStore,
        engine: Arc<dyn HttpEngine>,
        in_flight: Arc<InFlight>,
        scripts: ScriptEngine,
        public_url: Option<String>,
    ) -> Self {
        Self {
            store,
            engine,
            in_flight,
            scripts,
            public_url,
            pending_notifications: Arc::new(Mutex::new(Vec::new())),
            scheduler_running: Arc::new(AtomicBool::new(false)),
            last_scheduler_error: Arc::new(Mutex::new(None)),
        }
    }

    pub(crate) fn set_scheduler_error(&self, err: Option<String>) {
        if let Ok(mut guard) = self.last_scheduler_error.lock() {
            *guard = err;
        }
    }

    /// G10: checks whether the background scheduler task is alive and can query due monitors.
    pub(crate) async fn check_health(&self) -> Result<&'static str, String> {
        if !self.scheduler_running.load(Ordering::Acquire) {
            return Err("monitor scheduler background worker is not running".into());
        }
        self.store.due_monitors(0, 1).await.map_err(|err| err.to_string())?;
        if let Ok(guard) = self.last_scheduler_error.lock()
            && let Some(err) = guard.as_ref()
        {
            return Err(err.clone());
        }
        Ok(if self.store.has_monitor_key() { "key" } else { "no_key" })
    }

    pub(crate) async fn flush_notifications(&self) {
        loop {
            let pending = {
                let mut guard = self
                    .pending_notifications
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                std::mem::take(&mut *guard)
            };
            if pending.is_empty() {
                break;
            }
            for handle in pending {
                let _ = handle.await;
            }
        }
    }
}

impl MonitorRunner for MonitorService {
    fn run_now(&self, _collection: CollectionId, id: String) -> StoreFuture<RunRecord> {
        let this = self.clone();
        Box::pin(async move { execute_monitor(&this, &id, now_utc()).await })
    }

    fn on_project_synced(&self, event: ProjectSyncEvent) {
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let store = self.store.clone();
        let counted = CountedEngine {
            engine: self.engine.clone(),
            in_flight: self.in_flight.clone(),
        };
        let public_url = self.public_url.clone();
        let handle = rt.spawn(async move {
            send_project_sync_notifications(&store, &counted, public_url.as_deref(), event).await;
        });
        let mut guard = self
            .pending_notifications
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.retain(|h| !h.is_finished());
        guard.push(handle);
    }
}

struct RunningGuard(Arc<AtomicBool>);

impl Drop for RunningGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Runs the continuous multi-replica leader-elected scheduler loop.
pub(crate) async fn run_worker(service: MonitorService, wakeup: Arc<Notify>) {
    service.scheduler_running.store(true, Ordering::Release);
    let _running = RunningGuard(service.scheduler_running.clone());
    loop {
        match service.store.try_acquire_leader(LeaderKey::SCHEDULER).await {
            Ok(Some(mut guard)) => {
                tracing::debug!("acquired monitor scheduler advisory lock");
                loop {
                    if !guard.ping().await {
                        tracing::warn!("monitor scheduler advisory lock dropped; releasing leadership");
                        break;
                    }
                    match tick_due(&service, now_utc()).await {
                        Ok(_) => service.set_scheduler_error(None),
                        Err(err) => {
                            tracing::warn!(%err, "monitor scheduler tick failed");
                            service.set_scheduler_error(Some(err.to_string()));
                        }
                    }
                    tokio::select! {
                        () = wakeup.notified() => {}
                        () = tokio::time::sleep(SCHEDULER_POLL) => {}
                    }
                }
                let _ = guard.release().await;
            }
            Ok(None) => {
                service.set_scheduler_error(None);
                tokio::select! {
                    () = wakeup.notified() => {}
                    () = tokio::time::sleep(SCHEDULER_POLL) => {}
                }
            }
            Err(error) => {
                tracing::warn!(%error, "monitor scheduler leader check failed");
                service.set_scheduler_error(Some(error.to_string()));
                tokio::time::sleep(LEADER_RETRY).await;
            }
        }
    }
}

/// Processes all monitors due at or before `at` and returns how many executed.
pub(crate) async fn tick_due(service: &MonitorService, at: Timestamp) -> Result<usize, StoreError> {
    let due = service.store.due_monitors(at.as_second(), DUE_BATCH_SIZE).await?;
    let mut ran = 0;
    for row in due {
        match execute_monitor(service, &row.id, at).await {
            Ok(_) => ran += 1,
            Err(StoreError::Refused {
                reason: Refusal::MonitorBusy,
            }) => {}
            Err(error) => {
                tracing::warn!(monitor = %row.id, %error, "scheduled monitor execution failed");
            }
        }
    }
    Ok(ran)
}

pub(crate) async fn execute_monitor(
    service: &MonitorService,
    monitor_id: &str,
    started_at: Timestamp,
) -> Result<RunRecord, StoreError> {
    let Some(claimed) = service
        .store
        .claim_monitor_run(monitor_id, started_at.as_second(), CLAIM_LEASE_SECS)
        .await?
    else {
        return Err(StoreError::Refused {
            reason: Refusal::MonitorBusy,
        });
    };

    let res = run_claimed(service, &claimed, started_at).await;
    if res.is_err() {
        let _ = service.store.release_monitor_claim(monitor_id).await;
    }
    res
}

async fn run_claimed(
    service: &MonitorService,
    claimed: &ClaimedMonitor,
    started_at: Timestamp,
) -> Result<RunRecord, StoreError> {
    let wall_start = Instant::now();
    let monitor = &claimed.monitor;
    let collection = monitor.collection.clone();

    let mem = MemoryStore::new();
    let storage = mem.storage();
    storage
        .collections()
        .create(NewCollection {
            id: Some(collection.clone()),
            name: claimed.project_name.clone(),
            description: claimed.config.description.clone(),
            owner: None,
        })
        .await?;
    storage
        .tree()
        .replace(collection.clone(), claimed.config.clone(), None)
        .await?;

    let tree_data = claimed.config.tree();
    let tree = Tree::build(&tree_data);
    let secrets: SecretValues = claimed.secrets.of(&claimed.config.settings.secret_variables);
    let (target_name, planned_steps) = build_monitor_steps(monitor, &claimed.project_name, &tree_data, &tree)?;
    let environment = monitor
        .environment
        .as_ref()
        .and_then(|eid| claimed.config.environments.iter().find(|e| &e.id == eid).cloned());
    let environment_name = environment.as_ref().map(|e| e.name.clone()).unwrap_or_default();

    let counted_engine = Arc::new(CountedEngine {
        engine: service.engine.clone(),
        in_flight: service.in_flight.clone(),
    });
    let sender = Sender {
        storage,
        engine: counted_engine.clone(),
        files: Arc::new(NoFiles("scheduled monitors cannot read local files")),
        env: Arc::new(NoEnv("scheduled monitors cannot read server environment variables")),
        op: Arc::new(NoOp("scheduled monitors cannot read 1Password secrets")),
        user_agent: format!("CyberAPI/{} (monitor)", version::VERSION),
        timeouts: Timeouts::default(),
        sending: SendPrefs::default(),
        inherited: Default::default(),
        environment,
        tokens: Arc::new(Tokens::default()),
        secrets: secrets.clone(),
        runtime: Vec::new(),
        cookie_scope: CookieScope::Shared,
        scripts: service.scripts.clone(),
    };

    let options = RunOptions {
        delay_ms: monitor.delay_ms,
        retries: monitor.retries,
        bail: monitor.bail,
    }
    .bounded();
    let steps = execute_steps(&sender, &collection, planned_steps, &secrets, options).await;
    let health = if steps.iter().any(|s| s.outcome == StepStatus::Failed) {
        MonitorHealth::Failing
    } else {
        MonitorHealth::Passing
    };
    let finished_at = now_after(started_at, wall_start.elapsed());
    let duration_ms = u64::try_from(wall_start.elapsed().as_millis()).unwrap_or(u64::MAX);

    let mut record = RunRecord {
        id: String::new(),
        collection: collection.clone(),
        folder: monitor.folder.clone(),
        target_name: target_name.clone(),
        trigger: RunTrigger::Monitor {
            id: monitor.id.clone(),
            name: monitor.name.clone(),
        },
        environment_id: monitor.environment.clone(),
        environment_name: environment_name.clone(),
        started_at,
        duration_ms,
        passes: 1,
        total: 0,
        passed: 0,
        failed: 0,
        skipped: 0,
        steps,
    };
    record.recount();
    let saved = service
        .store
        .add_monitor_run(record, service.store.monitor_keep_runs())
        .await?;

    let next_run_at = if monitor.enabled {
        CronSchedule::parse(&monitor.cron)
            .ok()
            .and_then(|sched| sched.next_after(finished_at))
    } else {
        None
    };
    service
        .store
        .finish_monitor_run(&monitor.id, finished_at, health, &saved.id, next_run_at)
        .await?;

    if let Some(transition) = should_notify(claimed.previous_status, health) {
        dispatch_alerts(service, &counted_engine, claimed, &saved, transition, &environment_name).await;
    }

    Ok(saved)
}

struct PlannedMonitorStep {
    planned: PlannedStep,
    place: Place,
    fallback_method: HttpMethod,
    fallback_uri: String,
    assertions: Vec<cyberapi_core::assertions::Assertion>,
}

fn push_api_monitor_step(
    out: &mut Vec<PlannedMonitorStep>,
    tree_data: &cyberapi_core::tree::TreeData,
    tree: &Tree,
    api: &cyberapi_core::model::ApiSetting,
    condition: StepCondition,
) {
    let place = run::place(tree, &api.id);
    if let Some(reason) = browser_oauth_skip_reason(tree_data, api) {
        out.push(PlannedMonitorStep {
            planned: PlannedStep::Skipped {
                api: api.id.clone(),
                name: place.name.clone(),
                reason: reason.to_string(),
            },
            place,
            fallback_method: api.request.method,
            fallback_uri: api.request.uri.clone(),
            assertions: Vec::new(),
        });
    } else {
        out.push(PlannedMonitorStep {
            planned: PlannedStep::Step(Box::new(RunStep {
                api: api.id.clone(),
                name: api.name.clone(),
                request: api.request.clone(),
                inherited: inherit::inherited(tree_data, &api.id),
                condition,
            })),
            place,
            fallback_method: api.request.method,
            fallback_uri: api.request.uri.clone(),
            assertions: api.request.assertions.clone(),
        });
    }
}

fn build_monitor_steps(
    monitor: &cyberapi_core::monitor::Monitor,
    project_name: &str,
    tree_data: &cyberapi_core::tree::TreeData,
    tree: &Tree,
) -> Result<(String, Vec<PlannedMonitorStep>), StoreError> {
    if let Some(plan_id) = &monitor.plan_id {
        let plan = tree_data
            .settings
            .run_plans
            .iter()
            .find(|p| &p.id == plan_id)
            .ok_or_else(|| StoreError::not_found(Entity::RunPlan, plan_id))?;
        let mut out = Vec::new();
        for step in plan.steps.iter().filter(|s| s.enabled) {
            if let Some(api) = tree_data.apis.iter().find(|a| a.id == step.api) {
                push_api_monitor_step(&mut out, tree_data, tree, api, step.condition.clone());
            } else {
                let id_str = step.api.as_str().to_string();
                out.push(PlannedMonitorStep {
                    planned: PlannedStep::Skipped {
                        api: step.api.clone(),
                        name: id_str.clone(),
                        reason: format!("API {id_str} no longer exists in the project"),
                    },
                    place: Place {
                        folders: String::new(),
                        name: id_str,
                    },
                    fallback_method: HttpMethod::Get,
                    fallback_uri: String::new(),
                    assertions: Vec::new(),
                });
            }
        }
        return Ok((plan.name.clone(), out));
    }

    let planned = run::plan(tree_data, monitor.folder.as_ref());
    let target_name = monitor
        .folder
        .as_ref()
        .and_then(|fid| tree.get(fid).map(|node| node.name().to_string()))
        .unwrap_or_else(|| project_name.to_string());
    let mut out = Vec::with_capacity(planned.len());
    for api_id in planned {
        if let Some(api) = tree_data.apis.iter().find(|a| a.id == api_id) {
            push_api_monitor_step(&mut out, tree_data, tree, api, StepCondition::Always);
        }
    }
    Ok((target_name, out))
}

async fn execute_steps(
    sender: &Sender,
    collection: &CollectionId,
    planned_items: Vec<PlannedMonitorStep>,
    secrets: &SecretValues,
    options: RunOptions,
) -> Vec<RunStepRecord> {
    if planned_items.is_empty() {
        return Vec::new();
    }
    let sleep: SleepFn = Arc::new(|dur| Box::pin(tokio::time::sleep(dur)));
    let collected: Arc<Mutex<Vec<StepResult>>> = Arc::default();
    let sink = collected.clone();
    let steps = planned_items.iter().map(|item| item.planned.clone()).collect();
    run_planned_with_options(
        sender.clone(),
        RunPlanExecution {
            collection: collection.clone(),
            steps,
            rows: Vec::new(),
            answers: Answers::default(),
            options,
            sleep,
            report: Arc::new(move |res| {
                if let Ok(mut guard) = sink.lock() {
                    guard.push(res);
                }
            }),
        },
    )
    .await;

    let results = collected.lock().map(|g| g.clone()).unwrap_or_default();
    let mut out = Vec::with_capacity(results.len());
    for result in results {
        let Some(item) = planned_items.get(result.step) else {
            continue;
        };
        let api_id = match &item.planned {
            PlannedStep::Step(s) => s.api.clone(),
            PlannedStep::Skipped { api, .. } => api.clone(),
        };
        out.push(step_from_result(StepInput {
            pass: result.pass,
            api: api_id,
            place: &item.place,
            fallback_method: item.fallback_method,
            fallback_uri: &item.fallback_uri,
            attempts: result.attempts,
            response: &result.response,
            outcomes: &result.outcomes,
            assertions: &item.assertions,
            script_tests: &result.script_tests,
            skipped: result.skipped.as_deref(),
            secrets,
        }));
    }
    out
}

async fn dispatch_alerts(
    service: &MonitorService,
    counted_engine: &Arc<CountedEngine>,
    claimed: &ClaimedMonitor,
    saved: &RunRecord,
    transition: cyberapi_core::monitor::AlertTransition,
    environment_name: &str,
) {
    let monitor = &claimed.monitor;
    let channels = match service.store.project_channels(&monitor.collection).await {
        Ok(channels) => channels,
        Err(error) => {
            tracing::warn!(monitor = %monitor.id, %error, "failed loading notification channels");
            return;
        }
    };
    let result_url = service.public_url.as_deref().map(|base| {
        format!(
            "{base}/#project={}&monitor={}&run={}",
            monitor.collection, monitor.id, saved.id
        )
    });
    let alert = MonitorAlert {
        transition,
        project_id: &monitor.collection,
        project_name: &claimed.project_name,
        monitor_id: &monitor.id,
        monitor_name: &monitor.name,
        target_name: &saved.target_name,
        environment_name,
        record: saved,
        result_url: result_url.as_deref(),
    };
    for channel in channels {
        if !channel.enabled || !channel.on_monitor || !monitor.channel_ids.contains(&channel.id) {
            continue;
        }
        let payload = format_monitor_alert(&alert, channel.kind);
        if let Err(error) = send_webhook(counted_engine.as_ref(), &channel.url, &payload).await {
            tracing::warn!(
                monitor = %monitor.id,
                channel = %channel.id,
                %error,
                "monitor notification webhook failed"
            );
        }
    }
}

fn now_utc() -> Timestamp {
    Timestamp::from_utc(jiff::Timestamp::now())
}

fn now_after(base: Timestamp, elapsed: Duration) -> Timestamp {
    let secs = base
        .as_second()
        .saturating_add(i64::try_from(elapsed.as_secs()).unwrap_or(0));
    Timestamp::from_unix(secs)
}
