//! A7: a load test of one API or a saved `RunPlan` (`cyberapi_service::load_with`):
//! what it has sent so far, and what that comes to (`cyberapi_core::load::summary`),
//! taken in a frame at a time. It is only shown: a new one, or closing it,
//! forgets it, and nothing is in the API's history.

use super::WorkspaceState;
use super::api::remember_typed;
use cyberapi_core::load::{LatencyBucket, Plan, Sample, Summary, TimelinePoint, latency_histogram, summary, timeline};
use cyberapi_core::load_report::{LoadReportMeta, html_report, json_report, to_csv};
use cyberapi_core::model::HttpRequest;
use cyberapi_core::run_plan::RunPlan;
use cyberapi_core::send;
use cyberapi_core::template::{Answers, Prompt};
use cyberapi_core::{CollectionId, ItemId};
use cyberapi_service::{LoadExecution, LoadScenarioStep, LoadTarget, SleepFn};
use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui_kit::{App, AppContext as _, Context, Entity, Task, WeakEntity};
use std::collections::HashMap;
use std::sync::Arc;
use web_time::{Duration, Instant};

/// How often what has come in is counted again: a summary sorts every
/// send's time.
const FRAME: Duration = Duration::from_millis(300);

/// Which target a load test executes: one API or a saved/local `RunPlan`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadTargetKind {
    Api(ItemId),
    Plan(String),
    LocalPlan(RunPlan),
}

pub struct LoadState {
    workspace: WeakEntity<WorkspaceState>,
    collection: CollectionId,
    initial_api: Option<ItemId>,
    target: LoadTargetKind,
    samples: Vec<Sample>,
    summary: Summary,
    histogram: Vec<LatencyBucket>,
    timeline: Vec<TimelinePoint>,
    tested_target: Option<(String, String)>,
    plan: Option<Plan>,
    running: Option<Task<()>>,
    started: Option<Instant>,
    took: Option<Duration>,
    /// When the last send so far ended, from the first's start: how long
    /// the sends took, the wait for the screen and the preparing left out
    /// (BUG-7).
    sent_for: Duration,
    /// Why nothing was sent.
    failure: Option<String>,
}

impl LoadState {
    pub fn new(workspace: Entity<WorkspaceState>, api: ItemId, cx: &mut Context<Self>) -> Self {
        Self::with_target(workspace, Some(api.clone()), LoadTargetKind::Api(api), cx)
    }

    pub fn with_target(
        workspace: Entity<WorkspaceState>,
        initial_api: Option<ItemId>,
        target: LoadTargetKind,
        cx: &mut Context<Self>,
    ) -> Self {
        let collection = workspace.read(cx).collection().id.clone();
        Self {
            workspace: workspace.downgrade(),
            collection,
            initial_api,
            target,
            samples: Vec::new(),
            summary: Summary::default(),
            histogram: Vec::new(),
            timeline: Vec::new(),
            tested_target: None,
            plan: None,
            running: None,
            started: None,
            took: None,
            sent_for: Duration::ZERO,
            failure: None,
        }
    }

    pub fn target(&self) -> &LoadTargetKind {
        &self.target
    }

    pub fn initial_api(&self) -> Option<&ItemId> {
        self.initial_api.as_ref()
    }

    pub fn set_target(&mut self, target: LoadTargetKind, cx: &mut Context<Self>) {
        if self.running() {
            return;
        }
        self.target = target;
        self.samples.clear();
        self.summary = Summary::default();
        self.histogram.clear();
        self.timeline.clear();
        self.tested_target = None;
        self.plan = None;
        self.started = None;
        self.took = None;
        self.sent_for = Duration::ZERO;
        self.failure = None;
        cx.notify();
    }

    pub fn available_plans(&self, cx: &App) -> Vec<RunPlan> {
        self.workspace
            .upgrade()
            .map(|ws| ws.read(cx).run_plans().to_vec())
            .unwrap_or_default()
    }

    pub fn api_name(&self, id: &ItemId, cx: &App) -> String {
        let Some(workspace) = self.workspace.upgrade() else {
            return String::new();
        };
        let workspace = workspace.read(cx);
        workspace
            .tree()
            .get(id)
            .map(|node| node.name().to_string())
            .or_else(|| {
                workspace
                    .tabs()
                    .into_iter()
                    .find(|tab| &tab.id == id)
                    .map(|tab| tab.name)
            })
            .unwrap_or_default()
    }

    pub fn target_name(&self, cx: &App) -> String {
        let Some(workspace) = self.workspace.upgrade() else {
            return String::new();
        };
        let ws = workspace.read(cx);
        match &self.target {
            LoadTargetKind::Api(id) => self.api_name(id, cx),
            LoadTargetKind::Plan(id) => ws.run_plan(id).map(|p| p.name.clone()).unwrap_or_default(),
            LoadTargetKind::LocalPlan(plan) => plan.name.clone(),
        }
    }

    fn request_for(&self, id: &ItemId, cx: &App) -> Option<HttpRequest> {
        let workspace = self.workspace.upgrade()?;
        let workspace = workspace.read(cx);
        if let Some(kept) = workspace.kept_api(id) {
            return Some(kept.read(cx).request().clone());
        }
        workspace
            .tree_data()
            .apis
            .iter()
            .find(|api| &api.id == id)
            .map(|api| api.request.clone())
    }

    fn resolve_plan<'a>(&'a self, ws: &'a WorkspaceState) -> Option<RunPlan> {
        match &self.target {
            LoadTargetKind::Api(_) => None,
            LoadTargetKind::Plan(id) => ws.run_plan(id).cloned(),
            LoadTargetKind::LocalPlan(plan) => Some(plan.clone()),
        }
    }

    /// True when the active target is a `RunPlan` with zero enabled existing APIs.
    pub fn active_plan_empty(&self, cx: &App) -> bool {
        let Some(workspace) = self.workspace.upgrade() else {
            return false;
        };
        let ws = workspace.read(cx);
        let Some(plan) = self.resolve_plan(ws) else {
            return false;
        };
        !plan
            .steps
            .iter()
            .any(|s| s.enabled && ws.tree_data().apis.iter().any(|api| api.id == s.api))
    }

    /// D1: the `prompt`s it asks for, answered before it starts.
    pub fn prompts(&self, cx: &App) -> Vec<Prompt> {
        let Some(workspace) = self.workspace.upgrade() else {
            return Vec::new();
        };
        let ws = workspace.read(cx);
        let headers = ws.global_headers();
        let mappings = crate::states::active_host_mappings(cx);
        let api_ids: Vec<ItemId> = match &self.target {
            LoadTargetKind::Api(id) => vec![id.clone()],
            LoadTargetKind::Plan(_) | LoadTargetKind::LocalPlan(_) => {
                let Some(plan) = self.resolve_plan(ws) else {
                    return Vec::new();
                };
                plan.steps.iter().filter(|s| s.enabled).map(|s| s.api.clone()).collect()
            }
        };
        let mut prompts = Vec::new();
        for id in api_ids {
            let Some(request) = self.request_for(&id, cx) else {
                continue;
            };
            let needs = send::needs_with_host_mappings(&request, &headers, &ws.inherited(&id), mappings);
            for prompt in needs.prompts {
                if !prompts.iter().any(|known: &Prompt| known.label == prompt.label) {
                    prompts.push(prompt);
                }
            }
        }
        prompts
    }

    /// D6: whether starting is asked about first.
    pub fn asks_first(&self, cx: &App) -> bool {
        let Some(workspace) = self.workspace.upgrade() else {
            return false;
        };
        let ws = workspace.read(cx);
        match &self.target {
            LoadTargetKind::Api(id) => self
                .request_for(id, cx)
                .is_some_and(|request| ws.asks_before(&request, cx)),
            LoadTargetKind::Plan(_) | LoadTargetKind::LocalPlan(_) => {
                let Some(plan) = self.resolve_plan(ws) else {
                    return false;
                };
                plan.steps
                    .iter()
                    .filter(|s| s.enabled)
                    .any(|s| self.request_for(&s.api, cx).is_some_and(|req| ws.asks_before(&req, cx)))
            }
        }
    }

    pub fn summary(&self) -> &Summary {
        &self.summary
    }

    pub fn histogram(&self) -> &[LatencyBucket] {
        &self.histogram
    }

    pub fn timeline(&self) -> &[TimelinePoint] {
        &self.timeline
    }

    fn report_meta<'a>(&'a self, name: &'a str, generated_at: Option<&'a str>) -> Option<LoadReportMeta<'a>> {
        if self.samples.is_empty() {
            return None;
        }
        let plan = self.plan?;
        let elapsed = self.took.unwrap_or(self.sent_for);
        let (method, uri) = match &self.tested_target {
            Some((method, uri)) => (method.as_str(), uri.as_str()),
            None => ("", ""),
        };
        Some(LoadReportMeta {
            name,
            method,
            uri,
            plan,
            elapsed,
            generated_at,
        })
    }

    /// Exports the latest load test result as formatted JSON.
    pub fn export_json(&self, name: &str) -> Option<String> {
        let generated = jiff::ZonedDateTime::now().strftime("%Y-%m-%d %H:%M:%S").to_string();
        let meta = self.report_meta(name, Some(&generated))?;
        Some(json_report(&meta, &self.summary, &self.samples))
    }

    /// Exports the latest load test result as a self-contained HTML report with SVG charts.
    pub fn export_html(&self, name: &str) -> Option<String> {
        let generated = jiff::ZonedDateTime::now().strftime("%Y-%m-%d %H:%M:%S").to_string();
        let meta = self.report_meta(name, Some(&generated))?;
        Some(html_report(&meta, &self.summary, &self.samples))
    }

    /// Exports raw samples as RFC 4180 CSV with formula-injection protection.
    pub fn export_csv(&self) -> Option<String> {
        if self.samples.is_empty() {
            return None;
        }
        Some(to_csv(&self.samples))
    }

    /// The plan of the test under way, or the last one.
    pub fn plan(&self) -> Option<Plan> {
        self.plan
    }

    pub fn running(&self) -> bool {
        self.running.is_some()
    }

    pub fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    /// How long the test has taken, or took.
    pub fn elapsed(&self) -> Option<Duration> {
        self.took.or_else(|| self.started.map(|started| started.elapsed()))
    }

    fn needed_unkept_apis(&self, ws: &WorkspaceState) -> Vec<ItemId> {
        let ids: Vec<ItemId> = match &self.target {
            LoadTargetKind::Api(id) => vec![id.clone()],
            LoadTargetKind::Plan(_) | LoadTargetKind::LocalPlan(_) => {
                let Some(plan) = self.resolve_plan(ws) else {
                    return Vec::new();
                };
                plan.steps
                    .iter()
                    .filter(|s| s.enabled)
                    .map(|s| s.api.clone())
                    .filter(|aid| ws.tree_data().apis.iter().any(|api| &api.id == aid))
                    .collect()
            }
        };
        ids.into_iter().filter(|id| ws.kept_api(id).is_none()).collect()
    }

    /// Starts a test of the active API or `RunPlan`, with what was typed for its
    /// `prompt`s.
    pub fn start(&mut self, plan: Plan, prompts: HashMap<String, String>, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let missing = {
            let ws = workspace.read(cx);
            let needed = self.needed_unkept_apis(ws);
            if needed.is_empty() || ws.bodies_present(&needed) {
                Vec::new()
            } else {
                needed
            }
        };
        if !missing.is_empty() {
            let load = cx.entity().downgrade();
            workspace.update(cx, |workspace, cx| {
                workspace.with_bodies(
                    missing,
                    Box::new(move |_, cx| {
                        // Defer so `WorkspaceState::update` releases its borrow before
                        // `LoadState` reads the loaded request bodies.
                        cx.defer(move |cx| {
                            let _ = load.update(cx, |load, cx| load.start_now(plan, prompts, cx));
                        });
                    }),
                    cx,
                );
            });
            return;
        }
        self.start_now(plan, prompts, cx);
    }

    fn build_target(
        &self,
        ws: &WorkspaceState,
        cx: &App,
    ) -> Option<(LoadTarget, cyberapi_service::Sender, (String, String))> {
        let mut sender = ws.run_sender(cx);
        match &self.target {
            LoadTargetKind::Api(id) => {
                let request = self.request_for(id, cx)?;
                sender.inherited = ws.inherited(id);
                let meta = (request.method.as_str().to_string(), request.uri.clone());
                Some((LoadTarget::single(request), sender, meta))
            }
            LoadTargetKind::Plan(_) | LoadTargetKind::LocalPlan(_) => {
                let plan = self.resolve_plan(ws)?;
                let steps: Vec<LoadScenarioStep> = plan
                    .steps
                    .iter()
                    .filter(|s| s.enabled)
                    .filter_map(|s| {
                        let request = self.request_for(&s.api, cx)?;
                        let name = self.api_name(&s.api, cx);
                        Some(LoadScenarioStep {
                            api: s.api.clone(),
                            name,
                            request,
                            inherited: ws.inherited(&s.api),
                            condition: s.condition.clone(),
                        })
                    })
                    .collect();
                let meta = ("PLAN".to_string(), format!("{} steps", steps.len()));
                Some((LoadTarget::Scenario(steps), sender, meta))
            }
        }
    }

    fn start_now(&mut self, plan: Plan, prompts: HashMap<String, String>, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let Some((target, sender, tested_meta)) = self.build_target(workspace.read(cx), cx) else {
            return;
        };
        remember_typed(&self.collection, &prompts, cx);
        let plan = plan.bounded();
        self.plan = Some(plan);
        self.tested_target = Some(tested_meta);
        self.samples.clear();
        self.summary = Summary::default();
        self.histogram.clear();
        self.timeline.clear();
        self.failure = None;
        self.took = None;
        self.sent_for = Duration::ZERO;
        let started = Instant::now();
        self.started = Some(started);
        let (told, mut telling) = mpsc::unbounded::<Sample>();
        let executor = cx.background_executor().clone();
        let sleep: SleepFn = Arc::new(move |duration| {
            let timer = executor.timer(duration);
            Box::pin(async move {
                timer.await;
            })
        });
        let call = cyberapi_service::load_with(
            sender,
            LoadExecution {
                collection: self.collection.clone(),
                target,
                answers: Answers { file: None, prompts },
                plan,
                sleep,
                report: Arc::new(move |sample| {
                    let _ = told.unbounded_send(sample);
                }),
            },
        );
        let work = cx.background_spawn(call);
        self.running = Some(cx.spawn(async move |this, cx| {
            let frames = async {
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
            };
            // The test's end is the channel's: every sample is in by then.
            let (failure, ()) = futures::join!(work, frames);
            let _ = this.update(cx, |this, cx| {
                this.running = None;
                // Over when the last send ended: the frames' waits after it
                // are not the test's.
                let elapsed = if this.samples.is_empty() {
                    started.elapsed()
                } else {
                    this.sent_for
                };
                this.took = Some(elapsed);
                this.failure = failure.err();
                this.recompute(this.sent_for);
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Stops the test: the sends under way are dropped, what came is kept.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if self.running.take().is_some() {
            if let Some(started) = self.started {
                self.took = Some(started.elapsed());
            }
            let elapsed = self.took.unwrap_or_default();
            self.recompute(elapsed);
            cx.notify();
        }
    }

    fn told(&mut self, told: Vec<Sample>, cx: &mut Context<Self>) {
        if let Some(last) = told.iter().map(|sample| sample.at).max() {
            self.sent_for = self.sent_for.max(last);
        }
        self.samples.extend(told);
        self.recompute(self.sent_for);
        cx.notify();
    }

    fn recompute(&mut self, elapsed: Duration) {
        self.summary = summary(&self.samples, elapsed);
        self.histogram = latency_histogram(&self.samples, 10);
        self.timeline = timeline(&self.samples, elapsed, 20);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Extras;
    use crate::states::AppStore;
    use cyberapi_core::assertions::{Assertion, Op, Subject};
    use cyberapi_core::load::{AssertionSample, Limit};
    use cyberapi_core::prefs::AppPrefs;
    use cyberapi_core::run_plan::RunPlanStep;
    use cyberapi_http::{Exchange, HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::TestAppContext;

    /// Every request answered `200 ok`, at once.
    struct Answers;

    impl HttpEngine for Answers {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(async {
                Ok(Exchange {
                    status: 200,
                    body: b"ok".to_vec(),
                    body_size: 2,
                    ..Default::default()
                })
            })
        }
    }

    /// BUG-7: the test took until its last send ended — not until the
    /// screen was next told, nor from before the request was prepared —
    /// and so many a second.
    #[gpui_kit::test]
    async fn a_test_takes_as_long_as_its_sends(cx: &mut TestAppContext) {
        let storage = MemoryStore::new().storage();
        cx.update(|cx| {
            gpui_kit::init(cx);
            AppStore::init(
                storage.clone(),
                Arc::new(Answers),
                AppPrefs::default(),
                Extras::default(),
                cx,
            );
        });
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "p".into(),
                ..Default::default()
            })
            .await
            .expect("create");
        let workspace = cx.new(|cx| {
            let sender = AppStore::global(cx).sender(cx);
            WorkspaceState::new(sender, collection, cx)
        });
        cx.run_until_parked();
        workspace.update(cx, |workspace, cx| workspace.create_api(None, "a".into(), cx));
        cx.run_until_parked();
        let id = workspace.read_with(cx, |workspace, _| workspace.tabs()[0].id.clone());
        let api = workspace.read_with(cx, |workspace, _| workspace.kept_api(&id).cloned().expect("kept"));
        api.update(cx, |api, cx| api.set_uri("http://a.test/".into(), cx));
        cx.run_until_parked();

        let load = cx.new(|cx| LoadState::new(workspace.clone(), id, cx));
        let plan = Plan {
            senders: 2,
            limit: Limit::Count(20),
            ..Default::default()
        };
        load.update(cx, |load, cx| load.start(plan, HashMap::new(), cx));
        for _ in 0..50 {
            cx.run_until_parked();
            if !load.read_with(cx, |load, _| load.running()) {
                break;
            }
            cx.executor().advance_clock(FRAME);
        }
        load.read_with(cx, |load, _| {
            assert!(!load.running());
            assert_eq!(load.summary().sent, 20);
            let last = load.samples.iter().map(|sample| sample.at).max().expect("sent");
            assert_eq!(load.elapsed(), Some(last));
            let per_second = 20.0 / last.as_secs_f64();
            assert!((load.summary().per_second - per_second).abs() < 1e-6 * per_second);
        });
    }

    #[gpui_kit::test]
    async fn load_state_supports_run_plan_scenarios_and_csv_export(cx: &mut TestAppContext) {
        let storage = MemoryStore::new().storage();
        cx.update(|cx| {
            gpui_kit::init(cx);
            AppStore::init(
                storage.clone(),
                Arc::new(Answers),
                AppPrefs::default(),
                Extras::default(),
                cx,
            );
        });
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "ScenarioProj".into(),
                ..Default::default()
            })
            .await
            .expect("create");
        let workspace = cx.new(|cx| {
            let sender = AppStore::global(cx).sender(cx);
            WorkspaceState::new(sender, collection, cx)
        });
        cx.run_until_parked();
        workspace.update(cx, |ws, cx| ws.create_api(None, "StepOne".into(), cx));
        cx.run_until_parked();
        let api_id = workspace.read_with(cx, |ws, _| ws.tabs()[0].id.clone());
        let api = workspace.read_with(cx, |ws, _| ws.kept_api(&api_id).cloned().expect("kept"));
        api.update(cx, |api, cx| {
            api.set_uri("http://a.test/one".into(), cx);
            api.add_assertions(
                vec![Assertion {
                    subject: Subject::Status,
                    op: Op::Equals,
                    expected: "200".into(),
                    ..Default::default()
                }],
                cx,
            );
        });
        cx.run_until_parked();

        let saved_plan = workspace.update(cx, |ws, cx| {
            ws.save_run_plan(
                RunPlan {
                    id: String::new(),
                    name: "Smoke Plan".into(),
                    description: String::new(),
                    steps: vec![RunPlanStep {
                        id: String::new(),
                        api: api_id.clone(),
                        enabled: true,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                cx,
            )
            .expect("saved plan")
        });
        cx.run_until_parked();

        let load = cx
            .new(|cx| LoadState::with_target(workspace.clone(), Some(api_id), LoadTargetKind::Plan(saved_plan.id), cx));
        let plan = Plan {
            senders: 2,
            limit: Limit::Count(6),
            ramp_up_secs: 0,
            assertion_sample: AssertionSample::All,
        };
        load.update(cx, |load, cx| load.start(plan, HashMap::new(), cx));
        for _ in 0..50 {
            cx.run_until_parked();
            if !load.read_with(cx, |load, _| load.running()) {
                break;
            }
            cx.executor().advance_clock(FRAME);
        }
        load.read_with(cx, |load, cx| {
            assert!(!load.running());
            assert_eq!(load.target_name(cx), "Smoke Plan");
            assert_eq!(load.summary().sent, 6);
            assert_eq!(load.summary().assertions_checked, 6);
            assert_eq!(load.summary().assertions_failed, 0);
            assert_eq!(load.summary().assertion_pass_rate(), Some(1.0));
            let csv = load.export_csv().expect("csv");
            assert!(csv.contains(",StepOne,200,,"));
            assert!(csv.contains(",passed,"));
        });
    }
}
