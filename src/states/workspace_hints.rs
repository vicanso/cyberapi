//! M6 / UI-9: template hints, hover variable resolution, URI preview, and
//! cached latest API answers for [`WorkspaceState`].

use super::{HintTarget, RuntimeSource, WorkspaceState};
use cyberapi_core::assertions::enabled_extraction_names;
use cyberapi_core::environments;
use cyberapi_core::inherit;
use cyberapi_core::model::{HttpRequest, Variable};
use cyberapi_core::template_hints;
use cyberapi_core::{EnvironmentId, ItemId};
use gpui_kit::{AppContext as _, Context, Task};
use std::sync::Arc;
use tracing::warn;

impl WorkspaceState {
    /// #81: `request.uri` with its leading `{{VARIABLE}}`, `:param`/`{param}` path
    /// parameters, and URL `{{...}}` templates resolved in `environment` (after
    /// folder, API, and session extracted variable overrides, with secrets
    /// masked), so the production confirmation dialog and hover tooltips show
    /// where the request will go.
    pub fn resolved_uri_for(&self, api: &ItemId, request: &HttpRequest, environment: Option<&EnvironmentId>) -> String {
        let mut variables: Vec<Variable> = environments::effective(&self.custom, environment)
            .into_iter()
            .filter(|variable| variable.enabled)
            .map(|variable| self.shown_secret(variable))
            .collect();
        variables.extend(self.environments_for(environment));
        let runtime = self.runtime_values();
        let inherited = self.inherited(api);
        let values = inherited.values_over(&variables, &request.variables, &runtime);
        if !values.is_empty() {
            variables = cyberapi_core::run::with_values(&variables, &values);
        }
        cyberapi_core::send::preview_uri(request, &variables, &inherited)
    }

    /// M6 / M2: what a template's `{{` offers: the enabled custom and
    /// environment variables, folder/API overrides, session-extracted runtime
    /// variables, and shared script functions for `target`, plus the APIs (with
    /// the edited API last).
    pub fn hint_sources_for(&self, target: HintTarget<'_>, machine: bool) -> template_hints::Sources {
        let mut base_masked: Vec<Variable> = self
            .in_environment(&self.custom)
            .into_iter()
            .filter(|variable| variable.enabled)
            .map(|variable| self.shown_secret(variable))
            .collect();
        base_masked.extend(self.environments());
        let mut custom = cyberapi_core::send::custom_and_env_values(&base_masked);
        let runtime = self.runtime_values();
        let effective_api: Option<&ItemId> = match target {
            HintTarget::Opened => self.opened(),
            HintTarget::Api(id) => Some(id),
            HintTarget::Project | HintTarget::Folder(_) => None,
        };
        let extra = match target {
            HintTarget::Opened | HintTarget::Api(_) => {
                if let Some(api) = effective_api {
                    let own = self
                        .data
                        .apis
                        .iter()
                        .find(|found| &found.id == api)
                        .map(|found| found.request.variables.clone())
                        .unwrap_or_default();
                    self.inherited(api).values_over(&base_masked, &own, &runtime)
                } else {
                    runtime
                }
            }
            HintTarget::Folder(folder_id) => {
                let mut inh = inherit::inherited(&self.data, folder_id);
                if let Some(folder) = self.folder(folder_id) {
                    inh.variables.extend(folder.settings.variables.iter().cloned());
                }
                inh.values_over(&base_masked, &[], &runtime)
            }
            HintTarget::Project => runtime,
        };
        for (name, value) in extra {
            custom.retain(|(given, _)| *given != name);
            custom.push((name, value));
        }
        for api in &self.data.apis {
            for name in enabled_extraction_names(&api.request.extractions) {
                if !custom.iter().any(|(given, _)| given == &name) {
                    custom.push((name, String::new()));
                }
            }
        }
        let shared_functions = match target {
            HintTarget::Api(api) => self.inherited(api).shared_exports(),
            HintTarget::Opened => self
                .opened()
                .map(|api| self.inherited(api).shared_exports())
                .unwrap_or_else(|| {
                    cyberapi_core::shared_script::parse_exports(
                        &self.data.settings.shared_script,
                        &cyberapi_core::script::ScriptScope::Project,
                    )
                }),
            HintTarget::Folder(folder_id) => cyberapi_core::shared_script::effective_exports(
                &inherit::shared_layers_for_folder(&self.data, folder_id),
            ),
            HintTarget::Project => cyberapi_core::shared_script::parse_exports(
                &self.data.settings.shared_script,
                &cyberapi_core::script::ScriptScope::Project,
            ),
        };
        template_hints::Sources {
            custom,
            apis: template_hints::apis(&self.tree, effective_api),
            machine,
            response: None,
            shared_functions,
        }
    }

    pub fn hint_sources(&self, machine: bool) -> template_hints::Sources {
        self.hint_sources_for(HintTarget::Opened, machine)
    }

    /// UI-9 / M2: resolves a `{{value(NAME)}}`, bare `{{NAME}}`, or leading
    /// `{{ENV}}` variable with its effective value and source layer for `api` in
    /// `environment`, keeping secret values masked.
    pub fn resolve_var(
        &self,
        name: &str,
        kind: template_hints::VarRefKind,
        api: Option<&ItemId>,
        api_variables: Option<&[cyberapi_core::model::KvParam]>,
        environment: Option<&EnvironmentId>,
    ) -> template_hints::ResolvedVar {
        let masked_vars: Vec<Variable> = self
            .custom
            .iter()
            .chain(&self.environment)
            .cloned()
            .map(|variable| self.shown_secret(variable))
            .collect();
        let active_env = environment.and_then(|id| {
            self.named
                .iter()
                .find(|env| &env.id == id)
                .map(|env| (&env.id, env.name.as_str()))
        });
        let target_api = api.or_else(|| self.opened());
        let above = target_api
            .map(|id| inherit::folders_above(&self.data, id))
            .unwrap_or_default();
        let folders: Vec<(&str, &[cyberapi_core::model::KvParam])> = above
            .iter()
            .map(|folder| (folder.name.as_str(), folder.settings.variables.as_slice()))
            .collect();
        let stored_own: Vec<cyberapi_core::model::KvParam> = if api_variables.is_none() {
            target_api
                .and_then(|id| self.data.apis.iter().find(|found| &found.id == id))
                .map(|found| found.request.variables.clone())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let own = api_variables.unwrap_or(&stored_own);
        let extracted_named: Vec<(String, String, String)> = self
            .runtime
            .0
            .iter()
            .map(|(name, value)| {
                let api_name = match self.runtime_sources.get(name) {
                    Some(RuntimeSource::Extracted(id)) => self.api_display_name(id),
                    Some(RuntimeSource::Script) => String::new(),
                    None => self
                        .extraction_producer_for(name)
                        .map(|id| self.api_display_name(&id))
                        .unwrap_or_default(),
                };
                (name.clone(), value.clone(), api_name)
            })
            .collect();
        let extracted_preview: Vec<template_hints::ExtractedPreview<'_>> = extracted_named
            .iter()
            .map(|(name, value, api_name)| template_hints::ExtractedPreview {
                name: name.as_str(),
                value: value.as_str(),
                api_name: api_name.as_str(),
            })
            .collect();
        template_hints::resolve_with_source(
            name,
            kind,
            &template_hints::ResolveContext {
                variables: &masked_vars,
                secret_ids: self.secret_variables(),
                active_env,
                folders: &folders,
                api_own: own,
                extracted: &extracted_preview,
            },
        )
    }

    /// M6: the JSON of `api`'s last answer, which a `get` path's fields
    /// come from: as read before, or read now. One that cannot be read is
    /// not kept, so the next asks again.
    pub fn answer(&mut self, api: ItemId, cx: &mut Context<Self>) -> Task<Option<Arc<serde_json::Value>>> {
        if let Some(known) = self.answers.get(&api) {
            return Task::ready(known.clone());
        }
        let call = self
            .sender
            .storage
            .history()
            .latest(self.collection.id.clone(), vec![api.clone()]);
        cx.spawn(async move |this, cx| {
            let found = match cx.background_spawn(call).await {
                Ok(responses) => responses
                    .into_iter()
                    .find(|response| response.api == api)
                    .and_then(|response| response.body_json())
                    .map(Arc::new),
                Err(error) => {
                    warn!(%error, "an API's last answer could not be read");
                    return None;
                }
            };
            let _ = this.update(cx, |this, _| this.answers.insert(api, found.clone()));
            found
        })
    }

    /// `api`'s last answer as read before, if it was: `Some(None)` for one
    /// with no JSON answer.
    pub fn known_answer(&self, api: &ItemId) -> Option<Option<Arc<serde_json::Value>>> {
        self.answers.get(api).cloned()
    }

    /// `api` answered: the answer its fields were read from is not the last.
    pub fn forget_answer(&mut self, api: &ItemId) {
        self.answers.remove(api);
    }
}
