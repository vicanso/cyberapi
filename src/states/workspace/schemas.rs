//! Project-level shared JSON Schema components (`ProjectSettings::schemas`):
//! inspection of references across live tabs, upsert/delete, and `$ref`-safe
//! project-wide renaming.

use super::{WorkspaceEvent, WorkspaceState};
use crate::states::run_serial;
use cyberapi_core::ItemId;
use cyberapi_core::assertions::Subject;
use cyberapi_core::model::{ApiSetting, HttpRequest};
use cyberapi_core::schemas::{
    SchemaUsage, SchemaUsageKind, SharedSchema, find_schema_usages, is_valid_schema_name, rename_schema_in_project,
    rewrite_request_schema_refs, schema_references_component,
};
use cyberapi_store::StoreFuture;
use gpui_kit::{App, Context};
use std::collections::BTreeMap;

impl WorkspaceState {
    /// Returns the project's shared JSON Schema definitions keyed by component name.
    pub fn shared_schemas(&self) -> &BTreeMap<String, SharedSchema> {
        &self.data.settings.schemas
    }

    /// Loads any lazy-fetched API bodies in the background so shared schema reference
    /// discovery sees every API's request schema and response schema assertions.
    pub fn ensure_all_bodies_for_schemas(&mut self, cx: &mut Context<Self>) {
        let ids = self.apis_in(None);
        if !ids.is_empty() && !self.bodies_present(&ids) {
            self.with_bodies(ids, Box::new(|_, _| {}), cx);
        }
    }

    /// Lists every API `request_schema`, `Subject::Schema` assertion, and sibling
    /// shared schema referencing `name` (reflecting live unsaved edits in open tabs).
    pub fn schema_usages(&self, name: &str, cx: &App) -> Vec<SchemaUsage> {
        if name.trim().is_empty() {
            return Vec::new();
        }
        let tree = self.tree_data_with_open(cx);
        let mut usages = find_schema_usages(&tree, name);
        for (id, api) in &self.kept {
            if self.data.apis.iter().any(|stored| &stored.id == id) {
                continue;
            }
            let req = api.read(cx).request();
            let label = if req.uri.trim().is_empty() {
                id.to_string()
            } else {
                req.uri.clone()
            };
            if req
                .request_schema
                .as_deref()
                .is_some_and(|raw| schema_references_component(raw, name))
            {
                usages.push(SchemaUsage {
                    kind: SchemaUsageKind::ApiRequestSchema,
                    label: label.clone(),
                    api_id: Some(id.clone()),
                });
            }
            for (index, assertion) in req.assertions.iter().enumerate() {
                if assertion.subject == Subject::Schema && schema_references_component(&assertion.expected, name) {
                    usages.push(SchemaUsage {
                        kind: SchemaUsageKind::ApiAssertion { assertion_index: index },
                        label: label.clone(),
                        api_id: Some(id.clone()),
                    });
                }
            }
        }
        usages
    }

    /// Creates or updates a shared JSON Schema component in `ProjectSettings`.
    pub fn upsert_shared_schema(
        &mut self,
        name: String,
        entry: SharedSchema,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !self.editable() {
            return Err("read-only".to_string());
        }
        let trimmed = name.trim().to_string();
        if !is_valid_schema_name(&trimmed) {
            return Err(format!("invalid schema name: {trimmed}"));
        }
        let mut settings = self.data.settings.clone();
        settings.schemas.insert(trimmed, entry);
        self.set_project_settings(settings, cx);
        Ok(())
    }

    /// Deletes a shared JSON Schema component from `ProjectSettings`.
    pub fn delete_shared_schema(&mut self, name: &str, cx: &mut Context<Self>) {
        if !self.editable() {
            return;
        }
        let mut settings = self.data.settings.clone();
        if settings.schemas.remove(name).is_some() {
            self.set_project_settings(settings, cx);
        }
    }

    /// Renames `old` -> `new` and refactors every `$ref` pointing to it across
    /// `ProjectSettings.schemas`, all APIs in the project, and open scratch tabs.
    pub fn rename_shared_schema(&mut self, old: String, new: String, cx: &mut Context<Self>) -> Result<(), String> {
        if !self.editable() {
            return Err("read-only".to_string());
        }
        let new = new.trim().to_string();
        if !is_valid_schema_name(&new) {
            return Err(format!("invalid schema name: {new}"));
        }
        if old == new {
            return Ok(());
        }
        if !self.data.settings.schemas.contains_key(&old) {
            return Err(format!("schema not found: {old}"));
        }
        if self.data.settings.schemas.contains_key(&new) {
            return Err(format!("schema already exists: {new}"));
        }

        let ids = self.apis_in(None);
        if !self.bodies_present(&ids) {
            self.with_bodies(
                ids,
                Box::new(move |this, cx| {
                    let _ = this.rename_shared_schema(old, new, cx);
                }),
                cx,
            );
            return Ok(());
        }

        self.flush_editors(cx);
        let mut settings = self.data.settings.clone();
        let mut tree = self.tree_data_with_open(cx);
        let mut rewritten = rename_schema_in_project(&mut settings, &mut tree, &old, &new)?;

        let mut updates: Vec<(ItemId, HttpRequest)> = Vec::new();
        for api_after in &tree.apis {
            if self
                .data
                .apis
                .iter()
                .any(|stored| stored.id == api_after.id && stored.request != api_after.request)
            {
                updates.push((api_after.id.clone(), api_after.request.clone()));
            }
        }
        for (id, api_entity) in &self.kept {
            if !self.data.apis.iter().any(|stored| &stored.id == id) {
                let mut scratch_req = api_entity.read(cx).request().clone();
                let scratch_hits = rewrite_request_schema_refs(&mut scratch_req, &old, &new);
                if scratch_hits > 0 {
                    rewritten += scratch_hits;
                    api_entity.update(cx, |api, cx| api.replace_request(scratch_req, cx));
                }
            }
        }
        for (id, _) in &updates {
            if let Some(api_entity) = self.kept.get(id) {
                api_entity.update(cx, |api, _| api.forget_unsaved());
            }
        }

        self.set_project_settings(settings, cx);
        if updates.is_empty() {
            cx.emit(WorkspaceEvent::SchemaRenamed { old, new, rewritten });
            cx.notify();
            return Ok(());
        }

        let storage = self.sender.storage.clone();
        let collection = self.collection.id.clone();
        let call: StoreFuture<Vec<ApiSetting>> = Box::pin(async move {
            let tree = storage.tree();
            let mut saved = Vec::new();
            for (id, request) in updates {
                saved.push(tree.save_request(collection.clone(), id, request).await?);
            }
            Ok(saved)
        });
        run_serial(cx, &self.gate, call, move |this, result, cx| {
            match result {
                Ok(saved) => {
                    for setting in saved {
                        let id = setting.id.clone();
                        let req = setting.request.clone();
                        if let Some(api) = this.kept.get(&id).cloned() {
                            api.update(cx, |api, cx| api.set_stored_request(req, cx));
                        }
                        this.api_saved(setting, cx);
                    }
                    this.sync_api(cx);
                    cx.emit(WorkspaceEvent::SchemaRenamed { old, new, rewritten });
                }
                Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
            }
            cx.notify();
        });
        Ok(())
    }
}
