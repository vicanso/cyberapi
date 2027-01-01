//! Environments, global headers, secrets, production guardrails, cookie scope, and extraction producer runs.

use super::{Unasked, WorkspaceEvent, WorkspaceState};
use crate::states::{AppStore, run_serial, run_store};
use cyberapi_core::assertions::{MissingExtraction, enabled_extraction_names};
use cyberapi_core::cookie::CookieScope;
use cyberapi_core::environments::{self, EnvironmentColor};
use cyberapi_core::inherit::{self, Inherited};
use cyberapi_core::model::{Environment, Folder, HttpRequest, ProjectSettings, Variable, VariableCategory};
use cyberapi_core::secrets::{self, SecretValues};
use cyberapi_core::template_hints;
use cyberapi_core::{EnvironmentId, ItemId, VariableId};
use cyberapi_service::Sender;
use gpui_kit::{App, Context};
use tracing::warn;

impl WorkspaceState {
    /// F4.4: the enabled environment variables, by name, as the reader's
    /// environment reads them (#61).
    pub fn environments(&self) -> Vec<Variable> {
        self.environments_for(self.current_environment().map(|found| &found.id))
    }

    /// F7b: the enabled environment variables, by name, as `environment`
    /// reads them.
    pub fn environments_for(&self, environment: Option<&EnvironmentId>) -> Vec<Variable> {
        environments::effective(&self.environment, environment)
            .into_iter()
            .filter(|variable| variable.enabled)
            .map(|variable| self.shown_secret(variable))
            .collect()
    }

    /// D3: a secret variable as shown: masked where the reader has a value.
    pub(super) fn shown_secret(&self, variable: Variable) -> Variable {
        match self.is_secret(&variable.id) {
            true => Variable {
                value: match self.secrets.get(&variable.id) {
                    Some(value) if !value.is_empty() => secrets::MASK.to_string(),
                    _ => String::new(),
                },
                ..variable
            },
            false => variable,
        }
    }

    /// The global request headers, enabled or not, as the reader's
    /// environment reads them (#61).
    pub fn global_headers(&self) -> Vec<Variable> {
        self.global_headers_for(self.current_environment().map(|found| &found.id))
    }

    /// F7b: the global request headers as `environment` reads them.
    pub fn global_headers_for(&self, environment: Option<&EnvironmentId>) -> Vec<Variable> {
        environments::effective(&self.global_headers, environment)
    }

    /// `variables` as a send in the reader's environment reads them.
    pub(super) fn in_environment(&self, variables: &[Variable]) -> Vec<Variable> {
        environments::effective(variables, self.current_environment().map(|found| &found.id))
    }

    /// #61: the project's named environments, in order.
    pub fn named_environments(&self) -> &[Environment] {
        &self.named
    }

    /// G7: returns every raw variable across environment, custom, and global
    /// headers (without filling any reader's secret values).
    pub fn all_variables(&self) -> Vec<Variable> {
        let mut all = Vec::with_capacity(self.environment.len() + self.custom.len() + self.global_headers.len());
        all.extend(self.environment.iter().cloned());
        all.extend(self.custom.iter().cloned());
        all.extend(self.global_headers.iter().cloned());
        all
    }

    /// #61: the named environment the reader sends in, while it is one of
    /// the project's.
    pub fn current_environment(&self) -> Option<&Environment> {
        let id = self.prefs.environment.as_ref()?;
        self.named.iter().find(|environment| &environment.id == id)
    }

    /// D6: whether the reader's environment is marked as production.
    pub fn in_production(&self) -> bool {
        self.data
            .settings
            .protects(self.current_environment().map(|environment| &environment.id))
    }

    /// D6: whether `environment` is marked as production.
    pub fn protects(&self, environment: &EnvironmentId) -> bool {
        self.data.settings.protects(Some(environment))
    }

    /// R4: effective palette color for `environment` (falls back to `Red` when
    /// it is marked as production without an explicit color).
    pub fn environment_color(&self, environment: Option<&EnvironmentId>) -> Option<EnvironmentColor> {
        self.data.settings.environment_color(environment)
    }

    /// R4: explicit palette color chosen for `environment`, if any.
    pub fn explicit_environment_color(&self, environment: &EnvironmentId) -> Option<EnvironmentColor> {
        self.data.settings.environment_colors.get(environment).copied()
    }

    /// R4: sets or clears `environment`'s palette color in the project settings.
    pub fn set_environment_color(
        &mut self,
        environment: EnvironmentId,
        color: Option<EnvironmentColor>,
        cx: &mut Context<Self>,
    ) {
        if self.explicit_environment_color(&environment) == color {
            return;
        }
        let mut settings = self.data.settings.clone();
        match color {
            Some(color) => {
                settings.environment_colors.insert(environment, color);
            }
            None => {
                settings.environment_colors.remove(&environment);
            }
        }
        self.set_project_settings(settings, cx);
    }

    /// BUG-4 / D6 / R4: cleans secret values, `protected_environments`, and
    /// `environment_colors` when an environment is deleted.
    pub fn clean_deleted_environment(
        &mut self,
        environment: &EnvironmentId,
        removed_secrets: &[VariableId],
        cx: &mut Context<Self>,
    ) {
        self.remove_secret_variables(removed_secrets, cx);
        if !self.editable() {
            return;
        }
        let mut settings = self.data.settings.clone();
        let before = settings.clone();
        settings.protected_environments.retain(|kept| kept != environment);
        settings.environment_colors.remove(environment);
        if settings != before {
            self.set_project_settings(settings, cx);
        }
    }

    /// D6: `environment` marked as production, or not; an editor's, as the
    /// rest of the project's settings are.
    pub fn set_production(&mut self, environment: EnvironmentId, on: bool, cx: &mut Context<Self>) {
        if self.protects(&environment) == on {
            return;
        }
        let mut settings = self.data.settings.clone();
        settings.protected_environments.retain(|kept| kept != &environment);
        if on {
            settings.protected_environments.push(environment);
        }
        self.set_project_settings(settings, cx);
    }

    /// D6: whether sending `request` now is asked about first: the reader's
    /// environment is production, the request may change something there,
    /// and the reader has not said to stop asking in this project.
    pub fn asks_before(&self, request: &HttpRequest, cx: &gpui_kit::App) -> bool {
        self.asks_before_in(
            request,
            self.current_environment().map(|environment| &environment.id),
            cx,
        )
    }

    /// D6 / F7b: whether sending `request` in `environment` is asked about
    /// first.
    pub fn asks_before_in(
        &self,
        request: &HttpRequest,
        environment: Option<&EnvironmentId>,
        cx: &gpui_kit::App,
    ) -> bool {
        self.data.settings.protects(environment)
            && cyberapi_core::environments::asks_first(request)
            && !cx
                .try_global::<Unasked>()
                .is_some_and(|unasked| unasked.0.contains(&self.collection.id))
    }

    /// D6: no more asking before sends in production in this project, until
    /// the app quits.
    pub fn stop_asking(&self, cx: &mut gpui_kit::App) {
        cx.default_global::<Unasked>().0.insert(self.collection.id.clone());
    }

    /// #61: the reader's environment, their own (kept with their state of
    /// the project, not the project's).
    pub fn set_environment(&mut self, environment: Option<EnvironmentId>, cx: &mut Context<Self>) {
        if self.prefs.environment != environment {
            self.prefs.environment = environment;
            self.save_prefs(cx);
            cx.notify();
        }
    }

    /// R19: whether this project keeps its own isolated cookie jar instead of
    /// using the shared jar across projects.
    pub fn isolated_cookies(&self) -> bool {
        self.prefs.isolated_cookies
    }

    /// R19: the cookie jar scope active for requests in this workspace.
    pub fn cookie_scope(&self) -> CookieScope {
        if self.prefs.isolated_cookies {
            CookieScope::Project(self.collection.id.clone())
        } else {
            CookieScope::Shared
        }
    }

    /// R19: toggles per-project cookie jar isolation in the reader's workspace
    /// preferences (without clearing cookies in either jar).
    pub fn set_isolated_cookies(&mut self, isolated: bool, cx: &mut Context<Self>) {
        if self.prefs.isolated_cookies != isolated {
            self.prefs.isolated_cookies = isolated;
            self.sync_cookie_scope(cx);
            self.save_prefs(cx);
            cx.notify();
        }
    }

    pub(super) fn sync_cookie_scope(&mut self, cx: &mut Context<Self>) {
        let scope = self.cookie_scope();
        self.sender.cookie_scope = scope.clone();
        for api in self.kept.values() {
            api.update(cx, |api, _| api.set_cookie_scope(scope.clone()));
        }
    }

    /// #61: reads the project's environments again: they changed.
    pub fn refresh_environments(&mut self, cx: &mut Context<Self>) {
        let call = self.sender.storage.variables().environments(self.collection.id.clone());
        run_store(cx, call, |this, result, cx| match result {
            Ok(named) => {
                this.named = named;
                cx.notify();
            }
            Err(error) => warn!(%error, "environments could not be read"),
        });
    }

    /// #66: what an API or a folder takes from the folders above it and the
    /// project.
    pub fn inherited(&self, item: &ItemId) -> Inherited {
        inherit::inherited(&self.data, item)
    }

    /// #66: a folder, with what it sets.
    pub fn folder(&self, id: &ItemId) -> Option<&Folder> {
        self.data.folders.iter().find(|folder| &folder.id == id)
    }

    /// Folders in depth-first tree order as `(id, "parent / child")` for target pickers.
    pub fn folder_paths(&self) -> Vec<(ItemId, String)> {
        fn visit(tree: &cyberapi_core::tree::Tree, id: &ItemId, prefix: &str, out: &mut Vec<(ItemId, String)>) {
            let Some(node) = tree.get(id) else {
                return;
            };
            if node.kind() != cyberapi_core::tree::ItemKind::Folder {
                return;
            }
            let label = if prefix.is_empty() {
                node.name().to_string()
            } else {
                format!("{prefix} / {}", node.name())
            };
            out.push((id.clone(), label.clone()));
            for child in node.children() {
                visit(tree, child, &label, out);
            }
        }
        let mut out = Vec::new();
        for id in self.tree.top_level_ids() {
            visit(&self.tree, &id, "", &mut out);
        }
        out
    }

    /// #66: what the project sets for its APIs.
    pub fn project_settings(&self) -> &ProjectSettings {
        &self.data.settings
    }

    /// Step 4: saved run plans declared on this project.
    pub fn run_plans(&self) -> &[cyberapi_core::run_plan::RunPlan] {
        &self.data.settings.run_plans
    }

    /// Step 4: looks up a saved run plan by ULID ID.
    pub fn run_plan(&self, id: &str) -> Option<&cyberapi_core::run_plan::RunPlan> {
        self.data.settings.run_plans.iter().find(|plan| plan.id == id)
    }

    /// Step 4: creates or updates a saved [`RunPlan`] in `ProjectSettings`,
    /// preserving every other project settings field. Editors only.
    pub fn save_run_plan(
        &mut self,
        mut plan: cyberapi_core::run_plan::RunPlan,
        cx: &mut Context<Self>,
    ) -> Option<cyberapi_core::run_plan::RunPlan> {
        if !self.editable() {
            return None;
        }
        if plan.id.trim().is_empty() {
            plan.id = cyberapi_store::new_ulid();
        }
        for step in &mut plan.steps {
            if step.id.trim().is_empty() {
                step.id = cyberapi_store::new_ulid();
            }
        }
        let mut settings = self.data.settings.clone();
        if let Some(existing) = settings.run_plans.iter_mut().find(|kept| kept.id == plan.id) {
            *existing = plan.clone();
        } else {
            settings.run_plans.push(plan.clone());
        }
        self.set_project_settings(settings, cx);
        Some(plan)
    }

    /// Step 4: deletes a saved [`RunPlan`] from `ProjectSettings`. Editors only.
    pub fn delete_run_plan(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.editable() {
            return;
        }
        let mut settings = self.data.settings.clone();
        let before = settings.run_plans.len();
        settings.run_plans.retain(|plan| plan.id != id);
        if settings.run_plans.len() != before {
            self.set_project_settings(settings, cx);
        }
    }

    /// A3: what a run sends with: the stores and engine of this project,
    /// the settings now, and the reader's environment. Each API's own
    /// inherited part is the run's to fill.
    pub fn run_sender(&self, cx: &App) -> Sender {
        let mut sender = self.sender.clone();
        if let Some(store) = cx.try_global::<AppStore>() {
            let prefs = store.state().read(cx).prefs();
            sender.timeouts = prefs.timeouts;
            sender.sending = prefs.sending.clone();
        }
        sender.environment = self.current_environment().cloned();
        sender.secrets = self.secrets();
        sender.runtime = self.runtime_values();
        sender.cookie_scope = self.cookie_scope();
        sender
    }

    /// A12: where this project keeps its run records — the server for server
    /// projects (including desktop working copies), and the local store for
    /// local projects.
    pub fn run_records_storage(&self) -> &cyberapi_store::Storage {
        self.copy.as_ref().map_or(&self.sender.storage, |copy| &copy.server)
    }

    /// A3: a run sent `apis`: their last answers are new, and those open
    /// read their history again.
    pub fn ran(&mut self, apis: &[ItemId], cx: &mut Context<Self>) {
        for api in apis {
            self.answers.remove(api);
            if let Some(state) = self.kept.get(api) {
                state.update(cx, |state, cx| state.reload_history(cx));
            }
        }
    }

    /// M2 / R7: human-readable API name (including scratch tabs).
    pub fn api_display_name(&self, id: &ItemId) -> String {
        self.data
            .apis
            .iter()
            .find(|api| &api.id == id)
            .map(|api| api.name.clone())
            .or_else(|| {
                self.prefs
                    .scratches
                    .iter()
                    .find(|scratch| &scratch.id == id)
                    .map(|scratch| scratch.name.clone())
            })
            .unwrap_or_else(|| id.as_str().to_string())
    }

    /// R7: whether `api` is currently being sent either via the banner or its tab.
    pub fn is_sending_producer(&self, api: &ItemId, cx: &App) -> bool {
        self.sending_producers.contains_key(api) || self.tab_sending(api, cx)
    }

    /// Whether `name` appears in the project's environment variables (shared or
    /// per-environment), used to open the matching Variables dialog category.
    pub fn has_environment_variable_named(&self, name: &str) -> bool {
        self.environment.iter().any(|variable| variable.name == name)
    }

    fn extraction_producers(&self, api_id: &ItemId, cx: &App) -> Vec<(ItemId, String, Vec<String>)> {
        let ordered = template_hints::apis(&self.tree, Some(api_id));
        let mut producers: Vec<(ItemId, String, Vec<String>)> = Vec::new();
        for hint in ordered {
            let producer_id = ItemId::from(hint.id.as_str());
            if &producer_id == api_id {
                continue;
            }
            let extractions = if let Some(open) = self.kept.get(&producer_id) {
                open.read(cx).request().extractions.as_slice()
            } else if let Some(stored) = self.data.apis.iter().find(|api| api.id == producer_id) {
                stored.request.extractions.as_slice()
            } else {
                continue;
            };
            let names = enabled_extraction_names(extractions);
            if !names.is_empty() {
                producers.push((producer_id, hint.name, names));
            }
        }
        producers
    }

    fn effective_variables(&self, environment: Option<&EnvironmentId>) -> Vec<Variable> {
        let mut raw_vars: Vec<Variable> =
            Vec::with_capacity(self.environment.len() + self.custom.len() + self.global_headers.len());
        raw_vars.extend(self.environment.iter().cloned());
        raw_vars.extend(self.custom.iter().cloned());
        raw_vars.extend(self.global_headers.iter().cloned());
        let secrets = self.secrets();
        let filled = secrets::fill(raw_vars, &secrets);
        environments::effective(&filled, environment)
    }

    /// R7: returns missing extractions that `request` (belonging to `api_id`)
    /// references without any current runtime/variable value, grouped by
    /// nearest producer API.
    pub fn missing_extractions(
        &self,
        api_id: &ItemId,
        request: &HttpRequest,
        environment: Option<&EnvironmentId>,
        cx: &App,
    ) -> Vec<MissingExtraction> {
        let producers = self.extraction_producers(api_id, cx);
        if producers.is_empty() {
            return Vec::new();
        }
        let effective = self.effective_variables(environment);
        let runtime = self.runtime_values();
        cyberapi_core::send::missing_extractions(request, &effective, &self.inherited(api_id), &runtime, &producers)
    }

    /// Returns unique undefined `{{variable}}` names on `request` (belonging to
    /// `api_id`) that have no active definition and no extraction producer API.
    pub fn unresolved_variables(
        &self,
        api_id: &ItemId,
        request: &HttpRequest,
        environment: Option<&EnvironmentId>,
        cx: &App,
    ) -> Vec<String> {
        let producers = self.extraction_producers(api_id, cx);
        let effective = self.effective_variables(environment);
        let runtime = self.runtime_values();
        cyberapi_core::send::unresolved_variables(request, &effective, &self.inherited(api_id), &runtime, &producers)
    }

    /// R7: returns the latest request definition of `producer_id` (preferring an
    /// open editor tab if any).
    pub fn producer_request(&self, producer_id: &ItemId, cx: &App) -> Option<HttpRequest> {
        self.kept
            .get(producer_id)
            .map(|open| open.read(cx).request().clone())
            .or_else(|| {
                self.data
                    .apis
                    .iter()
                    .find(|api| &api.id == producer_id)
                    .map(|api| api.request.clone())
            })
    }

    /// D3: reads the reader's secret values again — unless some typed are
    /// still to be saved, which are newer.
    pub(super) fn refresh_secrets(&mut self, cx: &mut Context<Self>) {
        let call = self.sender.storage.prefs().secret_values(self.collection.id.clone());
        run_store(cx, call, |this, result, cx| match result {
            Ok(values) if this.secrets_save.is_none() => {
                this.secrets = values;
                cx.notify();
            }
            Ok(_) => {}
            Err(error) => warn!(%error, "the secret values could not be read"),
        });
    }

    /// D3: the project's secret variables: their values are each reader's
    /// own, and the project keeps none.
    pub fn secret_variables(&self) -> &[VariableId] {
        &self.data.settings.secret_variables
    }

    pub fn is_secret(&self, id: &VariableId) -> bool {
        self.secret_variables().contains(id)
    }

    /// D3: the reader's own value of a secret variable.
    pub fn secret_value(&self, id: &VariableId) -> Option<&str> {
        self.secrets.get(id)
    }

    /// D3: the reader's values of the secret variables, for a send.
    pub fn secrets(&self) -> SecretValues {
        self.secrets.of(self.secret_variables())
    }

    /// D3: the reader's own value of a secret variable, saved once the
    /// typing settles.
    pub fn set_secret_value(&mut self, id: VariableId, value: String, cx: &mut Context<Self>) {
        if self.secrets.get(&id) == Some(value.as_str()) {
            return;
        }
        self.secrets.0.insert(id, value);
        self.secrets_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(crate::states::api::SAVE_DELAY).await;
            let _ = this.update(cx, |this, cx| this.save_secrets(cx));
        }));
        cx.notify();
    }

    /// D3: the reader's secret values saved now: each write is the whole
    /// set, one at a time.
    pub fn save_secrets(&mut self, cx: &mut Context<Self>) {
        self.secrets_save = None;
        let call = self
            .sender
            .storage
            .prefs()
            .set_secret_values(self.collection.id.clone(), self.secrets.clone());
        run_serial(cx, &self.saves, call, |_, result, cx| {
            if let Err(error) = result {
                cx.emit(WorkspaceEvent::Failed(error));
            }
        });
    }

    /// D3: the secret values typed and still waiting, saved now.
    pub fn flush_secrets(&mut self, cx: &mut Context<Self>) {
        if self.secrets_save.is_some() {
            self.save_secrets(cx);
        }
    }

    /// D3: `variable` made secret — its value becomes the reader's own, and
    /// the project keeps none — or not, the reader's value its own again.
    /// The value its row keeps now; an editor's alone.
    pub fn set_secret(&mut self, variable: &Variable, secret: bool, cx: &mut Context<Self>) -> Option<String> {
        if !self.editable() || self.is_secret(&variable.id) == secret {
            return None;
        }
        let id = variable.id.clone();
        let mut settings = self.data.settings.clone();
        let kept = if secret {
            self.secrets.0.insert(id.clone(), variable.value.clone());
            settings.secret_variables.push(id);
            String::new()
        } else {
            settings.secret_variables.retain(|secret| secret != &id);
            self.secrets.0.remove(&id).unwrap_or_default()
        };
        self.save_secrets(cx);
        self.set_project_settings(settings, cx);
        Some(kept)
    }

    /// BUG-4: removes deleted variable IDs from `secret_variables` and
    /// `secrets` so deleted or deduplicated variables leave no orphan IDs.
    pub fn remove_secret_variables(&mut self, ids: &[VariableId], cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        let mut secrets_changed = false;
        for id in ids {
            if self.secrets.0.remove(id).is_some() {
                secrets_changed = true;
            }
        }
        if secrets_changed {
            self.save_secrets(cx);
        }
        if self.editable()
            && self
                .data
                .settings
                .secret_variables
                .iter()
                .any(|kept| ids.contains(kept))
        {
            let mut settings = self.data.settings.clone();
            settings.secret_variables.retain(|kept| !ids.contains(kept));
            self.set_project_settings(settings, cx);
        }
    }

    /// Reads a category's variables again, when it is one kept here: they
    /// changed.
    pub fn refresh_variables(&mut self, category: VariableCategory, cx: &mut Context<Self>) {
        let call = self
            .sender
            .storage
            .variables()
            .list(self.collection.id.clone(), category);
        run_store(cx, call, move |this, result, cx| match result {
            Ok(variables) => {
                match category {
                    VariableCategory::Environment => this.environment = variables,
                    VariableCategory::GlobalRequestHeader => this.global_headers = variables,
                    VariableCategory::Custom => this.custom = variables,
                }
                cx.notify();
            }
            Err(error) => warn!(%error, ?category, "variables could not be read"),
        });
    }
}
