//! G7: project monitors and notification channels state for server projects.

use super::{AppStore, WorkspaceState, run_store};
use cyberapi_core::model::{Environment, Variable};
use cyberapi_core::monitor::{ChannelInput, Monitor, MonitorInput, MonitorsSnapshot, secret_variables_used};
use cyberapi_core::run_record::RunRecord;
use cyberapi_core::{CollectionId, EnvironmentId, ItemId};
use cyberapi_store::{MonitorStore, StoreError};
use gpui_kit::{App, Context, EventEmitter, WeakEntity};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MonitorsTab {
    #[default]
    Monitors,
    Channels,
}

#[derive(Clone, Debug)]
pub enum MonitorsEvent {
    Saved,
    Triggered(Box<RunRecord>),
    Failed(StoreError),
}

impl EventEmitter<MonitorsEvent> for MonitorsState {}

pub struct MonitorsState {
    workspace: WeakEntity<WorkspaceState>,
    collection: CollectionId,
    tab: MonitorsTab,
    snapshot: Option<Result<MonitorsSnapshot, StoreError>>,
    busy: bool,
    triggering: Option<String>,
}

impl MonitorsState {
    pub fn new(workspace: gpui_kit::Entity<WorkspaceState>, cx: &mut Context<Self>) -> Self {
        let collection = workspace.read(cx).collection().id.clone();
        let mut state = Self {
            workspace: workspace.downgrade(),
            collection,
            tab: MonitorsTab::Monitors,
            snapshot: None,
            busy: false,
            triggering: None,
        };
        state.reload(cx);
        let weak_self = cx.entity().downgrade();
        let workspace_for_bodies = workspace.clone();
        cx.defer(move |cx| {
            workspace_for_bodies.update(cx, |w, cx| {
                let ids = w.apis_in(None);
                let weak = weak_self.clone();
                w.with_bodies(
                    ids,
                    Box::new(move |_, cx| {
                        let _ = weak.update(cx, |_, cx| cx.notify());
                    }),
                    cx,
                );
            });
        });
        state
    }

    pub fn tab(&self) -> MonitorsTab {
        self.tab
    }

    pub fn set_tab(&mut self, tab: MonitorsTab, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            cx.notify();
        }
    }

    pub fn snapshot(&self) -> Option<&Result<MonitorsSnapshot, StoreError>> {
        self.snapshot.as_ref()
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    pub fn triggering(&self) -> Option<&str> {
        self.triggering.as_deref()
    }

    pub fn editable(&self, cx: &App) -> bool {
        self.workspace
            .upgrade()
            .is_some_and(|workspace| workspace.read(cx).editable())
    }

    /// Folders in depth-first tree order as `(id, "parent / child")` for target pickers.
    pub fn folders(&self, cx: &App) -> Vec<(ItemId, String)> {
        let Some(workspace) = self.workspace.upgrade() else {
            return Vec::new();
        };
        let workspace = workspace.read(cx);
        let tree = workspace.tree();
        let mut out = Vec::new();
        for id in tree.top_level_ids() {
            collect_folders(tree, &id, "", &mut out);
        }
        out
    }

    pub fn named_environments(&self, cx: &App) -> Vec<Environment> {
        self.workspace
            .upgrade()
            .map(|workspace| workspace.read(cx).named_environments().to_vec())
            .unwrap_or_default()
    }

    /// Saved [`cyberapi_core::run_plan::RunPlan`]s configured on the project.
    pub fn run_plans(&self, cx: &App) -> Vec<cyberapi_core::run_plan::RunPlan> {
        self.workspace
            .upgrade()
            .map(|workspace| workspace.read(cx).run_plans().to_vec())
            .unwrap_or_default()
    }

    /// Discovers enabled secret variables referenced under `(folder, plan_id, environment)`.
    pub fn secret_variables_for(
        &self,
        folder: Option<&ItemId>,
        plan_id: Option<&str>,
        environment: Option<&EnvironmentId>,
        cx: &App,
    ) -> Vec<Variable> {
        let Some(workspace) = self.workspace.upgrade() else {
            return Vec::new();
        };
        let workspace = workspace.read(cx);
        let tree_data = workspace.tree_data_with_open(cx);
        if let Some(pid) = plan_id {
            let api_ids: Vec<ItemId> = workspace
                .run_plan(pid)
                .map(|plan| {
                    plan.steps
                        .iter()
                        .filter(|step| step.enabled)
                        .map(|step| step.api.clone())
                        .collect()
                })
                .unwrap_or_default();
            return cyberapi_core::monitor::secret_variables_used_for_apis(
                &tree_data,
                &workspace.all_variables(),
                workspace.secret_variables(),
                &api_ids,
                environment,
            );
        }
        secret_variables_used(
            &tree_data,
            &workspace.all_variables(),
            workspace.secret_variables(),
            folder,
            environment,
        )
    }

    fn store(&self, cx: &App) -> Option<Arc<dyn MonitorStore>> {
        cx.try_global::<AppStore>().and_then(|app| app.monitors(cx))
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(store) = self.store(cx) else {
            return;
        };
        self.snapshot = None;
        let call = store.load(self.collection.clone());
        run_store(cx, call, |this, result, cx| {
            this.snapshot = Some(result);
            cx.notify();
        });
        cx.notify();
    }

    pub fn save_monitor(&mut self, editing_id: Option<String>, input: MonitorInput, cx: &mut Context<Self>) {
        if self.busy || !self.editable(cx) {
            return;
        }
        let Some(store) = self.store(cx) else {
            return;
        };
        self.busy = true;
        let call = match editing_id {
            Some(id) => store.update(self.collection.clone(), id, input),
            None => store.create(self.collection.clone(), input),
        };
        run_store(cx, call, |this, result, cx| {
            this.busy = false;
            match result {
                Ok(_) => {
                    cx.emit(MonitorsEvent::Saved);
                    this.reload(cx);
                }
                Err(error) => {
                    cx.emit(MonitorsEvent::Failed(error));
                    cx.notify();
                }
            }
        });
        cx.notify();
    }

    pub fn toggle_monitor_enabled(&mut self, monitor: &Monitor, cx: &mut Context<Self>) {
        let input = MonitorInput {
            name: monitor.name.clone(),
            folder: monitor.folder.clone(),
            plan_id: monitor.plan_id.clone(),
            environment: monitor.environment.clone(),
            cron: monitor.cron.clone(),
            delay_ms: monitor.delay_ms,
            retries: monitor.retries,
            bail: monitor.bail,
            channel_ids: monitor.channel_ids.clone(),
            enabled: !monitor.enabled,
            ..Default::default()
        };
        self.save_monitor(Some(monitor.id.clone()), input, cx);
    }

    pub fn delete_monitor(&mut self, id: String, cx: &mut Context<Self>) {
        if self.busy || !self.editable(cx) {
            return;
        }
        let Some(store) = self.store(cx) else {
            return;
        };
        self.busy = true;
        let call = store.delete(self.collection.clone(), id);
        run_store(cx, call, |this, result, cx| {
            this.busy = false;
            match result {
                Ok(()) => this.reload(cx),
                Err(error) => {
                    cx.emit(MonitorsEvent::Failed(error));
                    cx.notify();
                }
            }
        });
        cx.notify();
    }

    pub fn trigger_monitor(&mut self, id: String, cx: &mut Context<Self>) {
        if self.triggering.is_some() || !self.editable(cx) {
            return;
        }
        let Some(store) = self.store(cx) else {
            return;
        };
        self.triggering = Some(id.clone());
        let call = store.trigger(self.collection.clone(), id);
        run_store(cx, call, |this, result, cx| {
            this.triggering = None;
            match result {
                Ok(record) => {
                    cx.emit(MonitorsEvent::Triggered(Box::new(record)));
                    this.reload(cx);
                }
                Err(error) => {
                    cx.emit(MonitorsEvent::Failed(error));
                    cx.notify();
                }
            }
        });
        cx.notify();
    }

    pub fn save_channel(&mut self, editing_id: Option<String>, input: ChannelInput, cx: &mut Context<Self>) {
        if self.busy || !self.editable(cx) {
            return;
        }
        let Some(store) = self.store(cx) else {
            return;
        };
        self.busy = true;
        let call = match editing_id {
            Some(id) => store.update_channel(self.collection.clone(), id, input),
            None => store.create_channel(self.collection.clone(), input),
        };
        run_store(cx, call, |this, result, cx| {
            this.busy = false;
            match result {
                Ok(_) => {
                    cx.emit(MonitorsEvent::Saved);
                    this.reload(cx);
                }
                Err(error) => {
                    cx.emit(MonitorsEvent::Failed(error));
                    cx.notify();
                }
            }
        });
        cx.notify();
    }

    pub fn delete_channel(&mut self, id: String, cx: &mut Context<Self>) {
        if self.busy || !self.editable(cx) {
            return;
        }
        let Some(store) = self.store(cx) else {
            return;
        };
        self.busy = true;
        let call = store.delete_channel(self.collection.clone(), id);
        run_store(cx, call, |this, result, cx| {
            this.busy = false;
            match result {
                Ok(()) => this.reload(cx),
                Err(error) => {
                    cx.emit(MonitorsEvent::Failed(error));
                    cx.notify();
                }
            }
        });
        cx.notify();
    }
}

fn collect_folders(tree: &cyberapi_core::tree::Tree, id: &ItemId, prefix: &str, out: &mut Vec<(ItemId, String)>) {
    let Some(node) = tree.get(id) else {
        return;
    };
    if node.kind() != cyberapi_core::tree::ItemKind::Folder {
        return;
    }
    let path = if prefix.is_empty() {
        node.name().to_string()
    } else {
        format!("{prefix} / {}", node.name())
    };
    out.push((id.clone(), path.clone()));
    for child in node.children() {
        collect_folders(tree, child, &path, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Extras;
    use crate::states::ServerCopy;
    use cyberapi_core::access::CollectionRole;
    use cyberapi_core::model::{
        ApiCategory, ApiSetting, Collection, HttpMethod, HttpRequest, KvParam, VariableCategory,
    };
    use cyberapi_core::monitor::{ChannelKind, NotificationChannel};
    use cyberapi_core::sync::ProjectConfig;
    use cyberapi_core::{Timestamp, VariableId};
    use cyberapi_http::{HttpEngine, PreparedRequest, SendError, SendFuture};
    use cyberapi_store::{MemoryStore, NewCollection, StoreFuture};
    use gpui_kit::{AppContext as _, TestAppContext};
    use std::sync::Mutex;

    struct IdleEngine;
    impl HttpEngine for IdleEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(async {
                Err(SendError::Invalid {
                    message: "unused".into(),
                })
            })
        }
    }

    #[derive(Default)]
    struct MockMonitorStore {
        monitors: Mutex<Vec<Monitor>>,
        channels: Mutex<Vec<NotificationChannel>>,
        credentials_enabled: bool,
    }

    impl MonitorStore for MockMonitorStore {
        fn load(&self, _: CollectionId) -> StoreFuture<MonitorsSnapshot> {
            let monitors = self.monitors.lock().expect("monitors").clone();
            let channels = self.channels.lock().expect("channels").clone();
            let credentials_enabled = self.credentials_enabled;
            Box::pin(async move {
                Ok(MonitorsSnapshot {
                    credentials_enabled,
                    min_interval_secs: 300,
                    keep_runs: 50,
                    monitors,
                    channels,
                })
            })
        }

        fn create(&self, collection: CollectionId, input: MonitorInput) -> StoreFuture<Monitor> {
            let mut list = self.monitors.lock().expect("monitors");
            let mon = Monitor {
                id: format!("m{}", list.len() + 1),
                collection,
                name: input.name,
                folder: input.folder,
                plan_id: input.plan_id,
                environment: input.environment,
                cron: input.cron,
                channel_ids: input.channel_ids,
                configured_secrets: input.set_credentials.keys().cloned().collect(),
                enabled: input.enabled,
                ..Default::default()
            };
            list.push(mon.clone());
            Box::pin(async move { Ok(mon) })
        }

        fn update(&self, _: CollectionId, id: String, input: MonitorInput) -> StoreFuture<Monitor> {
            let mut list = self.monitors.lock().expect("monitors");
            let mon = list.iter_mut().find(|m| m.id == id).expect("exists");
            mon.name = input.name;
            mon.folder = input.folder;
            mon.plan_id = input.plan_id;
            mon.enabled = input.enabled;
            for k in input.clear_credentials {
                mon.configured_secrets.retain(|id| id != &k);
            }
            for k in input.set_credentials.keys() {
                if !mon.configured_secrets.contains(k) {
                    mon.configured_secrets.push(k.clone());
                }
            }
            let out = mon.clone();
            Box::pin(async move { Ok(out) })
        }

        fn delete(&self, _: CollectionId, id: String) -> StoreFuture<()> {
            self.monitors.lock().expect("monitors").retain(|m| m.id != id);
            Box::pin(async { Ok(()) })
        }

        fn trigger(&self, collection: CollectionId, id: String) -> StoreFuture<RunRecord> {
            let rec = RunRecord {
                id: "run-1".into(),
                collection,
                target_name: id,
                passed: 1,
                total: 1,
                ..Default::default()
            };
            Box::pin(async move { Ok(rec) })
        }

        fn create_channel(&self, collection: CollectionId, input: ChannelInput) -> StoreFuture<NotificationChannel> {
            let ch = NotificationChannel {
                id: "ch1".into(),
                collection,
                name: input.name,
                kind: input.kind,
                url: input.url,
                on_monitor: input.on_monitor,
                on_project_change: input.on_project_change,
                enabled: input.enabled,
                created_at: Timestamp::default(),
            };
            self.channels.lock().expect("channels").push(ch.clone());
            Box::pin(async move { Ok(ch) })
        }

        fn update_channel(&self, _: CollectionId, id: String, input: ChannelInput) -> StoreFuture<NotificationChannel> {
            let mut list = self.channels.lock().expect("channels");
            let ch = list.iter_mut().find(|c| c.id == id).expect("exists");
            ch.name = input.name;
            let out = ch.clone();
            Box::pin(async move { Ok(out) })
        }

        fn delete_channel(&self, _: CollectionId, id: String) -> StoreFuture<()> {
            self.channels.lock().expect("channels").retain(|c| c.id != id);
            Box::pin(async { Ok(()) })
        }
    }

    #[gpui_kit::test]
    async fn monitors_state_loads_creates_toggles_triggers_and_discovers_secrets(cx: &mut TestAppContext) {
        let store = Arc::new(MemoryStore::new());
        let storage = store.storage();
        let coll = storage
            .collections()
            .create(NewCollection {
                name: "Srv".into(),
                ..Default::default()
            })
            .await
            .expect("coll");
        let coll = Collection {
            role: CollectionRole::Editor,
            ..coll
        };
        let sec_id = VariableId::new("v-sec");
        let api = ApiSetting {
            id: ItemId::new("a1"),
            collection: coll.id.clone(),
            name: "Ping".into(),
            category: ApiCategory::Http,
            request: HttpRequest {
                method: HttpMethod::Get,
                uri: "https://example.com".into(),
                headers: vec![KvParam {
                    key: "X-Key".into(),
                    value: "{{API_KEY}}".into(),
                    enabled: true,
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        };
        let mut cfg = ProjectConfig {
            name: "Srv".into(),
            apis: vec![api],
            top_order: vec![ItemId::new("a1")],
            variables: vec![Variable {
                id: sec_id.clone(),
                collection: coll.id.clone(),
                category: VariableCategory::Custom,
                name: "API_KEY".into(),
                value: String::new(),
                enabled: true,
                environment: None,
                created_at: Timestamp::default(),
                updated_at: Timestamp::default(),
            }],
            ..Default::default()
        };
        cfg.settings.secret_variables = vec![sec_id.clone()];
        storage
            .tree()
            .replace(coll.id.clone(), cfg, None)
            .await
            .expect("replace");

        let mock_monitors = Arc::new(MockMonitorStore {
            credentials_enabled: true,
            ..Default::default()
        });
        cx.update(|cx| {
            let extras = Extras {
                monitors: Some(mock_monitors.clone()),
                ..Default::default()
            };
            AppStore::init(storage.clone(), Arc::new(IdleEngine), Default::default(), extras, cx);
        });
        let workspace = cx.update(|cx| {
            let sender = AppStore::global(cx).sender(cx);
            let copy = ServerCopy::page(&coll, "test".into());
            cx.new(|cx| WorkspaceState::server_copy(sender, coll.clone(), storage.clone(), copy, cx))
        });
        cx.run_until_parked();
        assert!(workspace.read_with(cx, |w, cx| w.keeps_monitors(cx)));

        let state = cx.update(|cx| cx.new(|cx| MonitorsState::new(workspace.clone(), cx)));
        cx.run_until_parked();

        // Secret discovery locates secret variable referenced by project.
        let discovered = state.read_with(cx, |s, cx| s.secret_variables_for(None, None, None, cx));
        assert_eq!(discovered.len(), 1);
        assert_eq!(discovered[0].id, sec_id);

        // Create channel + monitor, toggle enabled, trigger run.
        state.update(cx, |s, cx| {
            s.save_channel(
                None,
                ChannelInput {
                    name: "Slack".into(),
                    kind: ChannelKind::Slack,
                    url: "https://hooks.slack.com/1".into(),
                    on_monitor: true,
                    on_project_change: false,
                    enabled: true,
                },
                cx,
            );
        });
        cx.run_until_parked();
        state.update(cx, |s, cx| {
            s.save_monitor(
                None,
                MonitorInput {
                    name: "Check".into(),
                    cron: "*/5 * * * *".into(),
                    channel_ids: vec!["ch1".into()],
                    enabled: true,
                    ..Default::default()
                },
                cx,
            );
        });
        cx.run_until_parked();

        let mon = state.read_with(cx, |s, _| {
            s.snapshot().expect("snap").as_ref().expect("ok").monitors[0].clone()
        });
        assert_eq!(mon.name, "Check");
        assert!(mon.enabled);

        state.update(cx, |s, cx| s.toggle_monitor_enabled(&mon, cx));
        cx.run_until_parked();
        let toggled = state.read_with(cx, |s, _| {
            s.snapshot().expect("snap").as_ref().expect("ok").monitors[0].enabled
        });
        assert!(!toggled);

        let triggered_events = Arc::new(Mutex::new(Vec::new()));
        let sink = triggered_events.clone();
        cx.update(|cx| {
            cx.subscribe(&state, move |_, event, _| {
                if let MonitorsEvent::Triggered(rec) = event {
                    sink.lock().expect("sink").push(rec.id.clone());
                }
            })
            .detach();
        });
        state.update(cx, |s, cx| s.trigger_monitor("m1".into(), cx));
        cx.run_until_parked();
        assert_eq!(*triggered_events.lock().expect("sink"), vec!["run-1".to_string()]);

        // Secret discovery & toggle_monitor_enabled preserve plan_id.
        let plan_id = "01MONPLANSTATE000000000001".to_string();
        workspace.update(cx, |w, cx| {
            let mut settings = w.project_settings().clone();
            settings.run_plans.push(cyberapi_core::run_plan::RunPlan {
                id: plan_id.clone(),
                name: "Smoke".into(),
                steps: vec![cyberapi_core::run_plan::RunPlanStep {
                    id: "st1".into(),
                    api: ItemId::new("a1"),
                    enabled: true,
                    ..Default::default()
                }],
                ..Default::default()
            });
            w.set_project_settings(settings, cx);
        });
        cx.run_until_parked();
        let plan_secrets = state.read_with(cx, |s, cx| s.secret_variables_for(None, Some(&plan_id), None, cx));
        assert_eq!(plan_secrets.len(), 1);
        assert_eq!(plan_secrets[0].id, sec_id);

        state.update(cx, |s, cx| {
            s.save_monitor(
                None,
                MonitorInput {
                    name: "Plan Check".into(),
                    plan_id: Some(plan_id.clone()),
                    cron: "*/5 * * * *".into(),
                    enabled: true,
                    ..Default::default()
                },
                cx,
            );
        });
        cx.run_until_parked();
        let plan_mon = state.read_with(cx, |s, _| {
            s.snapshot()
                .expect("snap")
                .as_ref()
                .expect("ok")
                .monitors
                .iter()
                .find(|m| m.plan_id.as_deref() == Some(plan_id.as_str()))
                .cloned()
                .expect("plan monitor")
        });
        state.update(cx, |s, cx| s.toggle_monitor_enabled(&plan_mon, cx));
        cx.run_until_parked();
        let toggled_plan_mon = state.read_with(cx, |s, _| {
            s.snapshot()
                .expect("snap")
                .as_ref()
                .expect("ok")
                .monitors
                .iter()
                .find(|m| m.id == plan_mon.id)
                .cloned()
                .expect("reloaded plan monitor")
        });
        assert!(!toggled_plan_mon.enabled);
        assert_eq!(toggled_plan_mon.plan_id.as_deref(), Some(plan_id.as_str()));
    }
}
