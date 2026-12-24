//! A12: persisted run records for a project — loading the summary list,
//! fetching full step details on demand, and selecting an earlier run for
//! comparison.

use super::{WorkspaceState, run_store};
use cyberapi_core::CollectionId;
use cyberapi_core::run_record::RunRecord;
use cyberapi_store::StoreError;
use gpui_kit::{Context, Entity, WeakEntity};
use std::collections::{HashMap, HashSet};

pub struct RunRecordsState {
    workspace: WeakEntity<WorkspaceState>,
    collection: CollectionId,
    monitor_filter: Option<String>,
    pending_select: Option<String>,
    summaries: Option<Result<Vec<RunRecord>, StoreError>>,
    selected_id: Option<String>,
    records: HashMap<String, Result<RunRecord, StoreError>>,
    loading_ids: HashSet<String>,
    comparing_with: Option<String>,
}

impl RunRecordsState {
    pub fn new(
        workspace: Entity<WorkspaceState>,
        initial_id: Option<String>,
        monitor_filter: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let collection = workspace.read(cx).collection().id.clone();
        let mut state = Self {
            workspace: workspace.downgrade(),
            collection,
            monitor_filter,
            pending_select: initial_id,
            summaries: None,
            selected_id: None,
            records: HashMap::new(),
            loading_ids: HashSet::new(),
            comparing_with: None,
        };
        state.reload(cx);
        state
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let storage = workspace.read(cx).run_records_storage().clone();
        let call = storage
            .runs()
            .summaries(self.collection.clone(), self.monitor_filter.clone());
        self.summaries = None;
        run_store(cx, call, |this, result, cx| {
            match result {
                Ok(list) => {
                    let chosen = this
                        .pending_select
                        .take()
                        .filter(|id| list.iter().any(|record| &record.id == id))
                        .or_else(|| {
                            this.selected_id
                                .as_ref()
                                .filter(|id| list.iter().any(|record| &record.id == *id))
                                .cloned()
                        })
                        .or_else(|| list.first().map(|record| record.id.clone()));
                    this.selected_id = chosen.clone();
                    if let Some(comp) = &this.comparing_with
                        && (Some(comp) == this.selected_id.as_ref() || !list.iter().any(|r| &r.id == comp))
                    {
                        this.comparing_with = None;
                    }
                    this.summaries = Some(Ok(list));
                    if let Some(id) = chosen {
                        this.ensure_loaded(id, cx);
                    }
                }
                Err(error) => {
                    this.summaries = Some(Err(error));
                }
            }
            cx.notify();
        });
        cx.notify();
    }

    pub fn select(&mut self, id: String, cx: &mut Context<Self>) {
        if self.selected_id.as_ref() == Some(&id) {
            return;
        }
        self.selected_id = Some(id.clone());
        self.comparing_with = None;
        self.ensure_loaded(id, cx);
        cx.notify();
    }

    /// Finds the immediately older run in `summaries` to compare against,
    /// preferring a run from the same monitor or same manual target (`folder`).
    pub fn previous_candidate(&self) -> Option<&RunRecord> {
        let selected_id = self.selected_id.as_ref()?;
        let Ok(list) = self.summaries.as_ref()? else {
            return None;
        };
        let pos = list.iter().position(|record| &record.id == selected_id)?;
        let current = &list[pos];
        let rest = list.get(pos + 1..)?;
        let matching = match current.trigger.monitor_id() {
            Some(mid) => rest.iter().find(|other| other.trigger.monitor_id() == Some(mid)),
            None => rest
                .iter()
                .find(|other| other.trigger.monitor_id().is_none() && other.folder == current.folder),
        };
        matching.or_else(|| rest.first())
    }

    pub fn toggle_compare_previous(&mut self, cx: &mut Context<Self>) {
        if self.comparing_with.is_some() {
            self.comparing_with = None;
            return cx.notify();
        }
        let Some(prev_id) = self.previous_candidate().map(|record| record.id.clone()) else {
            return;
        };
        self.comparing_with = Some(prev_id.clone());
        if let Some(current_id) = self.selected_id.clone() {
            self.ensure_loaded(current_id, cx);
        }
        self.ensure_loaded(prev_id, cx);
        cx.notify();
    }

    pub fn clear_compare(&mut self, cx: &mut Context<Self>) {
        if self.comparing_with.take().is_some() {
            cx.notify();
        }
    }

    pub fn summaries(&self) -> Option<&Result<Vec<RunRecord>, StoreError>> {
        self.summaries.as_ref()
    }

    pub fn monitor_filter(&self) -> Option<&str> {
        self.monitor_filter.as_deref()
    }

    pub fn clear_monitor_filter(&mut self, cx: &mut Context<Self>) {
        if self.monitor_filter.take().is_some() {
            self.comparing_with = None;
            self.reload(cx);
        }
    }

    pub fn selected_id(&self) -> Option<&str> {
        self.selected_id.as_deref()
    }

    pub fn selected_summary(&self) -> Option<&RunRecord> {
        let id = self.selected_id.as_ref()?;
        let Ok(list) = self.summaries.as_ref()? else {
            return None;
        };
        list.iter().find(|record| &record.id == id)
    }

    pub fn selected_record(&self) -> Option<&Result<RunRecord, StoreError>> {
        let id = self.selected_id.as_ref()?;
        self.records.get(id)
    }

    pub fn is_comparing(&self) -> bool {
        self.comparing_with.is_some()
    }

    pub fn compared_pair(&self) -> Option<Result<(&RunRecord, &RunRecord), &StoreError>> {
        let prev_id = self.comparing_with.as_ref()?;
        let curr_id = self.selected_id.as_ref()?;
        let prev = self.records.get(prev_id)?;
        let curr = self.records.get(curr_id)?;
        match (prev, curr) {
            (Ok(prev), Ok(curr)) => Some(Ok((prev, curr))),
            (Err(err), _) | (_, Err(err)) => Some(Err(err)),
        }
    }

    fn ensure_loaded(&mut self, id: String, cx: &mut Context<Self>) {
        if self.records.contains_key(&id) || self.loading_ids.contains(&id) {
            return;
        }
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let storage = workspace.read(cx).run_records_storage().clone();
        self.loading_ids.insert(id.clone());
        let call = storage.runs().get(self.collection.clone(), id.clone());
        run_store(cx, call, move |this, result, cx| {
            this.loading_ids.remove(&id);
            this.records.insert(id, result);
            cx.notify();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::states::RunState;
    use cyberapi_core::model::HttpMethod;
    use cyberapi_core::prefs::{SendPrefs, Timeouts};
    use cyberapi_core::response::Exchange;
    use cyberapi_core::run::RunOptions;
    use cyberapi_core::run_record::StepStatus;
    use cyberapi_http::{HttpEngine, PreparedRequest, SendError, SendFuture};
    use cyberapi_service::Sender;
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::{AppContext as _, TestAppContext};
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct ToggleEngine(AtomicUsize);

    impl HttpEngine for ToggleEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            let n = self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                if n == 0 {
                    Err(SendError::Connect {
                        message: "connect refused".into(),
                    })
                } else {
                    Ok(Exchange {
                        status: 200,
                        body: b"ok".to_vec(),
                        ..Default::default()
                    })
                }
            })
        }
    }

    #[gpui_kit::test]
    async fn manual_runs_persist_and_compare_in_run_records_state(cx: &mut TestAppContext) {
        let storage = MemoryStore::new().storage();
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "Shop".into(),
                ..Default::default()
            })
            .await
            .expect("create");
        let api = storage
            .tree()
            .create_api(collection.id.clone(), None, "health".into())
            .await
            .expect("api");
        storage
            .tree()
            .save_request(
                collection.id.clone(),
                api.item.id.clone(),
                cyberapi_core::model::HttpRequest {
                    method: HttpMethod::Get,
                    uri: "https://api.test/health".into(),
                    ..Default::default()
                },
            )
            .await
            .expect("save request");

        let sender = Sender {
            storage: storage.clone(),
            engine: Arc::new(ToggleEngine(AtomicUsize::new(0))),
            files: Arc::new(cyberapi_core::template::NoFiles("none")),
            env: Arc::new(cyberapi_core::template::NoEnv("none")),
            op: Arc::new(cyberapi_core::template::NoOp("none")),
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
        let workspace = cx.new(|cx| WorkspaceState::new(sender, collection.clone(), cx));
        cx.run_until_parked();

        // Run #1 fails with connection error; Run #2 succeeds.
        let run = cx.new(|cx| RunState::new(workspace.clone(), None, cx));
        for _ in 0..2 {
            run.update(cx, |run, cx| {
                run.start("", HashMap::new(), RunOptions::default(), cx).expect("start");
            });
            cx.run_until_parked();
            cx.executor().advance_clock(std::time::Duration::from_millis(100));
            cx.run_until_parked();
        }
        let latest_id = run.read_with(cx, |run, _| run.saved_record_id().map(str::to_string));
        assert!(latest_id.is_some());

        let records = cx.new(|cx| RunRecordsState::new(workspace.clone(), latest_id, None, cx));
        cx.run_until_parked();

        records.update(cx, |state, cx| state.toggle_compare_previous(cx));
        cx.run_until_parked();

        records.read_with(cx, |state, _| {
            let summaries = state.summaries().and_then(|res| res.as_ref().ok()).expect("summaries");
            assert_eq!(summaries.len(), 2);
            let pair = state.compared_pair().and_then(|res| res.ok()).expect("compared pair");
            assert_eq!(pair.0.steps[0].outcome, StepStatus::Failed);
            assert_eq!(pair.1.steps[0].outcome, StepStatus::Passed);
        });
        drop(workspace);
    }
}
