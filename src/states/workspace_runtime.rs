//! A5 / ADR 0003: persisted session runtime variables, script import
//! helpers, and producer sends for [`WorkspaceState`].

use super::workspace::ProducerSendResult;
use super::{WorkspaceEvent, WorkspaceState, run_serial, run_store};
use cyberapi_core::ItemId;
use cyberapi_core::assertions::enabled_extraction_names;
use cyberapi_core::model::{FolderSettings, ProjectSettings};
use cyberapi_core::script::RuntimeValues;
use cyberapi_core::template::Answers;
use cyberapi_service::{SendMeta, SendOptions};
use gpui_kit::{AppContext as _, Context};
use std::collections::HashMap;
use tracing::warn;

fn owned_extractions(sources: &HashMap<String, RuntimeSource>, api: &ItemId) -> Vec<String> {
    sources
        .iter()
        .filter(|(_, src)| matches!(src, RuntimeSource::Extracted(owner) if owner == api))
        .map(|(name, _)| name.clone())
        .collect()
}

/// In-memory attribution of a key inside `WorkspaceState.runtime`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RuntimeSource {
    Extracted(ItemId),
    Script,
}

/// View row describing one active session runtime variable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeVarRow {
    pub name: String,
    pub value: String,
    pub api: Option<ItemId>,
}

impl WorkspaceState {
    /// Finds an API in the loaded project defining an enabled extraction named
    /// `key` (reopen attribution fallback when `runtime_sources` is empty).
    pub(crate) fn extraction_producer_for(&self, key: &str) -> Option<ItemId> {
        self.data.apis.iter().find_map(|api| {
            enabled_extraction_names(&api.request.extractions)
                .into_iter()
                .any(|name| name == key)
                .then(|| api.id.clone())
        })
    }

    /// Loads persisted session runtime variables from `PrefStore::runtime_values`.
    pub(crate) fn refresh_runtime_values(&mut self, cx: &mut Context<Self>) {
        let generation = self.runtime_gen;
        let call = self.sender.storage.prefs().runtime_values(self.collection.id.clone());
        run_store(cx, call, move |this, result, cx| match result {
            Ok(values) => {
                if this.runtime_gen == generation {
                    this.runtime = values;
                } else {
                    for (k, v) in values.0 {
                        this.runtime.0.entry(k).or_insert(v);
                    }
                }
                cx.notify();
            }
            Err(error) => warn!(%error, "runtime values could not be read"),
        });
    }

    /// Queues a serial write of `self.runtime` into `PrefStore::set_runtime_values`.
    fn save_runtime_values(&mut self, cx: &mut Context<Self>) {
        self.runtime_gen += 1;
        let call = self
            .sender
            .storage
            .prefs()
            .set_runtime_values(self.collection.id.clone(), self.runtime.clone());
        run_serial(cx, &self.saves, call, |_, result, cx| {
            if let Err(error) = result {
                cx.emit(WorkspaceEvent::Failed(error));
            }
        });
    }

    /// Snapshot rows for the Variables dialog runtime section.
    pub fn runtime_rows(&self) -> Vec<RuntimeVarRow> {
        self.runtime
            .0
            .iter()
            .map(|(name, value)| {
                let api = match self.runtime_sources.get(name) {
                    Some(RuntimeSource::Extracted(id)) => Some(id.clone()),
                    Some(RuntimeSource::Script) => None,
                    None => self.extraction_producer_for(name),
                };
                RuntimeVarRow {
                    name: name.clone(),
                    value: value.clone(),
                    api,
                }
            })
            .collect()
    }

    /// Runtime variables as `(name, value)` pairs for `Sender::runtime`.
    pub fn runtime_values(&self) -> cyberapi_core::run::Values {
        self.runtime.to_pairs()
    }

    /// Applies updated runtime state from a completed send or producer run.
    pub(crate) fn apply_runtime_outcome(
        &mut self,
        api: &ItemId,
        extracted: Vec<(String, String)>,
        next: RuntimeValues,
        changed: bool,
        cx: &mut Context<Self>,
    ) {
        self.runtime_sources.retain(|k, _| next.0.contains_key(k));
        for (k, v) in &next.0 {
            if self.runtime.get(k) != Some(v.as_str()) {
                self.runtime_sources.insert(k.clone(), RuntimeSource::Script);
            }
        }
        for (name, _) in &extracted {
            self.runtime_sources
                .insert(name.clone(), RuntimeSource::Extracted(api.clone()));
        }
        if changed || self.runtime != next {
            self.runtime = next;
            self.save_runtime_values(cx);
        }
        cx.notify();
    }

    /// Applies updated runtime state returned at the end of a manual runner.
    pub(crate) fn apply_run_runtime(&mut self, next: RuntimeValues, cx: &mut Context<Self>) {
        if self.runtime == next {
            return;
        }
        self.runtime_sources.retain(|k, _| next.0.contains_key(k));
        for (k, v) in &next.0 {
            if self.runtime.get(k) != Some(v.as_str()) {
                self.runtime_sources.entry(k.clone()).or_insert(RuntimeSource::Script);
            }
        }
        self.runtime = next;
        self.save_runtime_values(cx);
        cx.notify();
    }

    /// M2: records extracted values produced by `api`, persisting to `PrefStore`.
    pub fn record_extractions(&mut self, api: &ItemId, values: Vec<(String, String)>, cx: &mut Context<Self>) {
        if values.is_empty() {
            return;
        }
        let changed = self.runtime.apply_extracted(&values);
        for (name, _) in values {
            self.runtime_sources.insert(name, RuntimeSource::Extracted(api.clone()));
        }
        if changed {
            self.save_runtime_values(cx);
        }
        cx.notify();
    }

    /// M2: replaces all session extracted entries owned by `api` with `values`.
    pub fn replace_api_extractions(&mut self, api: &ItemId, values: Vec<(String, String)>, cx: &mut Context<Self>) {
        let mut next = self.runtime.clone();
        let owned = owned_extractions(&self.runtime_sources, api);
        for key in &owned {
            if !values.iter().any(|(name, _)| name == key) {
                next.0.remove(key);
                self.runtime_sources.remove(key);
            }
        }
        next.apply_extracted(&values);
        for (name, _) in &values {
            self.runtime_sources
                .insert(name.clone(), RuntimeSource::Extracted(api.clone()));
        }
        if next != self.runtime {
            self.runtime = next;
            self.save_runtime_values(cx);
            cx.notify();
        }
    }

    /// M2: removes all session extracted entries owned by `api`.
    pub fn clear_api_extractions(&mut self, api: &ItemId, cx: &mut Context<Self>) {
        let mut changed = false;
        for key in owned_extractions(&self.runtime_sources, api) {
            self.runtime_sources.remove(&key);
            if self.runtime.0.remove(&key).is_some() {
                changed = true;
            }
        }
        if changed {
            self.save_runtime_values(cx);
            cx.notify();
        }
    }

    /// A5: deletes a single persisted runtime variable and notifies.
    pub fn delete_runtime_var(&mut self, name: &str, cx: &mut Context<Self>) {
        self.runtime_sources.remove(name);
        if self.runtime.0.remove(name).is_some() {
            self.save_runtime_values(cx);
            cx.notify();
        }
    }

    /// A5: clears all persisted session runtime variables in this project.
    pub fn clear_runtime_vars(&mut self, cx: &mut Context<Self>) {
        self.runtime_sources.clear();
        if !self.runtime.is_empty() {
            self.runtime.0.clear();
            self.save_runtime_values(cx);
            cx.notify();
        }
    }

    /// Removes session runtime entries produced exclusively by deleted APIs.
    pub(super) fn prune_deleted_extractions(&mut self, gone: impl Fn(&ItemId) -> bool, cx: &mut Context<Self>) {
        let mut changed = false;
        self.runtime_sources.retain(|name, src| {
            let remove = matches!(src, RuntimeSource::Extracted(api) if gone(api));
            if remove && self.runtime.0.remove(name).is_some() {
                changed = true;
            }
            !remove
        });
        if changed {
            self.save_runtime_values(cx);
            cx.notify();
        }
    }

    /// A5 / A13: applies non-empty imported root scripts (including shared
    /// modules) onto project settings or a target folder's settings while
    /// keeping all unrelated fields intact.
    pub(crate) fn apply_imported_scripts(
        &mut self,
        parent: Option<&ItemId>,
        pre_script: &str,
        post_script: &str,
        shared_script: &str,
        cx: &mut Context<Self>,
    ) {
        if pre_script.trim().is_empty() && post_script.trim().is_empty() && shared_script.trim().is_empty() {
            return;
        }
        match parent {
            Some(folder_id) => {
                let Some(folder) = self.folder(folder_id).cloned() else {
                    return;
                };
                let mut settings: FolderSettings = folder.settings;
                if !pre_script.trim().is_empty() {
                    settings.pre_request_script = pre_script.to_string();
                }
                if !post_script.trim().is_empty() {
                    settings.post_response_script = post_script.to_string();
                }
                if !shared_script.trim().is_empty() {
                    settings.shared_script = shared_script.to_string();
                }
                self.set_folder_settings(folder_id.clone(), settings, cx);
            }
            None => {
                let mut settings: ProjectSettings = self.data.settings.clone();
                if !pre_script.trim().is_empty() {
                    settings.pre_request_script = pre_script.to_string();
                }
                if !post_script.trim().is_empty() {
                    settings.post_response_script = post_script.to_string();
                }
                if !shared_script.trim().is_empty() {
                    settings.shared_script = shared_script.to_string();
                }
                self.set_project_settings(settings, cx);
            }
        }
    }

    /// R7: sends `producer_id` in `environment` to refresh session runtime
    /// variables without changing the current selection.
    pub fn send_producer(
        &mut self,
        producer_id: ItemId,
        answers: Answers,
        environment: Option<cyberapi_core::model::Environment>,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Task<ProducerSendResult> {
        if self.sending_producers.contains_key(&producer_id) {
            return gpui_kit::Task::ready(ProducerSendResult::Missing);
        }
        let Some(request) = self.producer_request(&producer_id, cx) else {
            return gpui_kit::Task::ready(ProducerSendResult::Missing);
        };
        let mut sender = self.run_sender(cx);
        sender.inherited = self.inherited(&producer_id);
        sender.environment = environment;
        let collection = self.collection.id.clone();
        let id = producer_id.clone();
        let api_name = self.api_display_name(&producer_id);
        let (done_tx, done_rx) = futures::channel::oneshot::channel();
        let task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(cyberapi_service::send_detailed(
                    sender,
                    collection,
                    id.clone(),
                    request,
                    SendOptions {
                        answers,
                        meta: SendMeta {
                            api_name,
                            iteration: 0,
                            iteration_count: 1,
                        },
                        ..Default::default()
                    },
                ))
                .await;
            let outcome = match this.update(cx, |this, cx| {
                this.sending_producers.remove(&id);
                match result {
                    Ok(outcome) => {
                        this.forget_answer(&id);
                        let names: Vec<String> = outcome.extracted.iter().map(|(n, _)| n.clone()).collect();
                        let status = outcome.response.status;
                        let error = outcome.response.error.clone();
                        this.apply_runtime_outcome(
                            &id,
                            outcome.extracted,
                            outcome.runtime,
                            outcome.runtime_changed,
                            cx,
                        );
                        if let Some(open) = this.kept.get(&id) {
                            open.update(cx, |api, cx| api.reload_history(cx));
                        }
                        cx.notify();
                        ProducerSendResult::Answered {
                            status,
                            error,
                            extracted: names,
                        }
                    }
                    Err(failure) => {
                        cx.notify();
                        ProducerSendResult::Failed(failure)
                    }
                }
            }) {
                Ok(outcome) => outcome,
                Err(_) => ProducerSendResult::Missing,
            };
            let _ = done_tx.send(outcome);
        });
        self.sending_producers.insert(producer_id, task);
        cx.notify();
        cx.foreground_executor()
            .spawn(async move { done_rx.await.unwrap_or(ProducerSendResult::Missing) })
    }
}
