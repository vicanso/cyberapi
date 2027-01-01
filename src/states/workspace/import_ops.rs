//! Bundle imports, incremental re-imports, imported settings, and environment creation.

use super::{WorkspaceEvent, WorkspaceState, source_of};
use crate::states::{Load, run_serial};
use cyberapi_core::auth::Auth;
use cyberapi_core::environments::EnvironmentColor;
use cyberapi_core::import::{ImportBundle, ImportEnvironment};
use cyberapi_core::model::{ContentType, HttpMethod, HttpRequest, ImportSource, VariableCategory};
use cyberapi_core::prefs::RequestTab;
use cyberapi_core::{EnvironmentId, ItemId};
use gpui_kit::{AppContext as _, Context};
use std::sync::Arc;

impl WorkspaceState {
    /// F10.4: the bundle under `parent` (the top level when `None`), and its
    /// environment variables — those with a name or a value. One API alone
    /// (a cURL command, F10.5) is opened.
    /// #65: `import` on the top level, as soon as the tree has loaded — a
    /// server project's copy loads only once it is open.
    pub fn import_when_loaded(&mut self, import: Arc<ImportBundle>, cx: &mut Context<Self>) {
        if self.load == Load::Loaded {
            self.import(None, Arc::unwrap_or_clone(import), cx);
        } else {
            self.waiting_import = Some(import);
        }
    }

    pub fn import(&mut self, parent: Option<ItemId>, bundle: ImportBundle, cx: &mut Context<Self>) {
        if let (Some(folder), Some(url)) = (&parent, bundle.folder_source.clone()) {
            self.set_folder_source(folder.clone(), Some(url), cx);
        }
        let source = source_of(bundle.source, &parent);
        self.import_settings(bundle.auth, bundle.environments, bundle.schemas, true, source, cx);
        self.apply_imported_scripts(
            parent.as_ref(),
            &bundle.pre_request_script,
            &bundle.post_response_script,
            &bundle.shared_script,
            cx,
        );
        let lost = Arc::new(bundle.lost);
        let call = self
            .sender
            .storage
            .tree()
            .import(self.collection.id.clone(), parent.clone(), bundle.items);
        let known: Vec<&str> = self.environment.iter().map(|variable| variable.name.as_str()).collect();
        let environment: Vec<(String, String)> = bundle
            .environment
            .into_iter()
            .filter(|(name, value)| !name.trim().is_empty() || !value.trim().is_empty())
            .filter(|(name, _)| !known.contains(&name.as_str()))
            .collect();
        run_serial(cx, &self.gate, call, move |this, result, cx| match result {
            Ok(imported) => {
                let (apis, folders) = (imported.apis.len(), imported.folders.len());
                let only = match (&imported.apis[..], folders) {
                    ([api], 0) => Some(api.id.clone()),
                    _ => None,
                };
                for api in &imported.apis {
                    this.mark_loaded(api);
                    if api.request.method == HttpMethod::Get
                        && api.request.content_type != ContentType::GraphQl
                        && !cyberapi_core::send::body_is_blank(&api.request)
                    {
                        this.prefs.set_tab(&api.id, &api.request, RequestTab::Body);
                    }
                }
                this.data.folders.extend(imported.folders);
                this.data.apis.extend(imported.apis);
                this.data.apply(&imported.change);
                this.build_tree();
                this.open_folder(parent.as_ref());
                if let Some(api) = only {
                    this.select(&api, cx);
                }
                this.save_prefs(cx);
                this.add_environment(environment, cx);
                cx.emit(WorkspaceEvent::Imported {
                    apis,
                    folders,
                    again: None,
                    lost,
                });
                cx.notify();
            }
            Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
        });
    }

    /// B3: `bundle` imported into `parent` again: an API the project has —
    /// the same method to the same path — is updated (`update`) or left, not
    /// added a second time; what is new goes into the folders of the same
    /// name (`import::merge`); an environment variable it has is not added
    /// twice.
    pub fn import_again(&mut self, parent: Option<ItemId>, bundle: ImportBundle, update: bool, cx: &mut Context<Self>) {
        self.import_again_scoped(parent, bundle, update, false, false, cx);
    }

    pub(super) fn import_again_scoped(
        &mut self,
        parent: Option<ItemId>,
        bundle: ImportBundle,
        update: bool,
        within_folder: bool,
        from_source_sync: bool,
        cx: &mut Context<Self>,
    ) {
        // Matching and updating read the requests. A stub would drop what
        // the reader kept on an API the document does not replace.
        let ids = self.apis_in(None);
        if !self.bodies_present(&ids) {
            self.with_bodies(
                ids,
                Box::new(move |this, cx| {
                    this.import_again_scoped(parent, bundle, update, within_folder, from_source_sync, cx);
                }),
                cx,
            );
            return;
        }
        // The open tabs as their editors hold them: an edit not saved yet is
        // what updating starts from.
        let open: Vec<(ItemId, HttpRequest)> = self
            .kept
            .values()
            .map(|api| {
                let api = api.read(cx);
                (api.api().clone(), api.request().clone())
            })
            .collect();
        let mut data = std::borrow::Cow::Borrowed(&self.data);
        for (id, request) in &open {
            if data.apis.iter().any(|api| &api.id == id && &api.request != request)
                && let Some(api) = data.to_mut().apis.iter_mut().find(|api| &api.id == id)
            {
                api.request = request.clone();
            }
        }
        let existing_vars: Vec<(String, String)> = self.environments().into_iter().map(|v| (v.name, v.value)).collect();
        let imported_vars = bundle.all_environment();
        let merge = match (within_folder, parent.as_ref()) {
            (true, Some(folder)) => cyberapi_core::import::merge::merge_folder(&data, folder, &bundle.items, update),
            _ if from_source_sync => cyberapi_core::import::merge::merge(&data, parent.as_ref(), &bundle.items, update),
            _ => cyberapi_core::import::merge::merge_with_vars(
                &data,
                parent.as_ref(),
                &bundle.items,
                update,
                false,
                &existing_vars,
                &imported_vars,
            ),
        };
        if let (Some(folder), Some(url)) = (&parent, bundle.folder_source.clone()) {
            self.set_folder_source(folder.clone(), Some(url), cx);
        }
        let lost = Arc::new(bundle.lost);
        let source = source_of(bundle.source, &parent);
        self.import_settings(bundle.auth, bundle.environments, bundle.schemas, update, source, cx);
        self.apply_imported_scripts(
            parent.as_ref(),
            &bundle.pre_request_script,
            &bundle.post_response_script,
            &bundle.shared_script,
            cx,
        );
        let (apis, folders) = merge.added();
        let changed = merge.changed();
        let again = Some((changed, merge.matched.saturating_sub(changed)));
        let known: Vec<&str> = self.environment.iter().map(|variable| variable.name.as_str()).collect();
        let environment: Vec<(String, String)> = bundle
            .environment
            .into_iter()
            .filter(|(name, value)| !name.trim().is_empty() || !value.trim().is_empty())
            .filter(|(name, _)| !known.contains(&name.as_str()))
            .collect();
        self.add_environment(environment, cx);
        let calls = merge.updates.len() + merge.additions.len() + merge.renames.len();
        if calls == 0 {
            cx.emit(WorkspaceEvent::Imported {
                apis,
                folders,
                again,
                lost,
            });
            return;
        }
        let tree = self.sender.storage.tree();
        let collection = self.collection.id.clone();
        // Said once, when the last call is answered: they are answered in
        // the order they are made.
        let mut left = calls;
        let mut said = move || {
            left -= 1;
            left == 0
        };
        for (id, request) in merge.updates {
            let done = said();
            let lost = lost.clone();
            let call = tree.save_request(collection.clone(), id.clone(), request);
            run_serial(cx, &self.gate, call, move |this, result, cx| {
                match result {
                    Ok(setting) => {
                        this.api_saved(setting, cx);
                        // Its editor starts again from what the import made.
                        if this.kept.contains_key(&id) {
                            this.start_again(&id, cx);
                            this.sync_api(cx);
                        }
                    }
                    Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
                }
                if done {
                    cx.emit(WorkspaceEvent::Imported {
                        apis,
                        folders,
                        again,
                        lost,
                    });
                }
                cx.notify();
            });
        }
        for (id, name) in merge.renames {
            let done = said();
            let lost = lost.clone();
            let call = tree.rename(collection.clone(), id.clone(), name.clone());
            run_serial(cx, &self.gate, call, move |this, result, cx| {
                match result {
                    Ok(()) => {
                        let name = name.trim().to_string();
                        if let Some(api) = this.data.apis.iter_mut().find(|api| api.id == id) {
                            api.name = name;
                        }
                        this.build_tree();
                    }
                    Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
                }
                if done {
                    cx.emit(WorkspaceEvent::Imported {
                        apis,
                        folders,
                        again,
                        lost,
                    });
                }
                cx.notify();
            });
        }
        for (place, items) in merge.additions {
            let done = said();
            let lost = lost.clone();
            let call = tree.import(collection.clone(), place.clone(), items);
            run_serial(cx, &self.gate, call, move |this, result, cx| {
                match result {
                    Ok(imported) => {
                        for api in &imported.apis {
                            this.mark_loaded(api);
                        }
                        this.data.folders.extend(imported.folders);
                        this.data.apis.extend(imported.apis);
                        this.data.apply(&imported.change);
                        this.build_tree();
                        this.open_folder(place.as_ref());
                        this.save_prefs(cx);
                    }
                    Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
                }
                if done {
                    cx.emit(WorkspaceEvent::Imported {
                        apis,
                        folders,
                        again,
                        lost,
                    });
                }
                cx.notify();
            });
        }
    }

    /// B4: what an import brings besides its items: how the project signs
    /// in, unless it does already; named environments, made where the
    /// project has none of the name (in any case), each given the variables
    /// it lacks. B7: the source it was fetched from, when the reader keeps
    /// it.
    pub(super) fn import_settings(
        &mut self,
        auth: Auth,
        environments: Vec<ImportEnvironment>,
        schemas: std::collections::BTreeMap<String, cyberapi_core::schemas::SharedSchema>,
        overwrite_schemas: bool,
        source: Option<ImportSource>,
        cx: &mut Context<Self>,
    ) {
        let mut settings = self.data.settings.clone();
        if auth.signs() && !settings.auth.signs() {
            settings.auth = auth;
        }
        for (name, schema) in schemas {
            if overwrite_schemas {
                settings.schemas.insert(name, schema);
            } else {
                settings.schemas.entry(name).or_insert(schema);
            }
        }
        if let Some(mut source) = source {
            // Q-3: the same address imported again from elsewhere — the
            // project menu's import is into the top level — keeps the
            // folder it went into, while there is one, and keeps any
            // scheduled server auto-sync interval.
            if let Some(kept) = &settings.source
                && kept.url == source.url
            {
                if let Some(folder) = &kept.folder
                    && self.data.folders.iter().any(|found| &found.id == folder)
                {
                    source.folder = Some(folder.clone());
                }
                if source.auto_sync_minutes.is_none() {
                    source.auto_sync_minutes = kept.auto_sync_minutes;
                }
            }
            settings.source = Some(source);
        }
        if settings != self.data.settings {
            self.set_project_settings(settings, cx);
        }
        let environments: Vec<ImportEnvironment> = environments
            .into_iter()
            .filter(|environment| !environment.name.trim().is_empty())
            .collect();
        if environments.is_empty() {
            return;
        }
        let (storage, collection) = (self.sender.storage.clone(), self.collection.id.clone());
        let named = self.named.clone();
        let known: Vec<(Option<EnvironmentId>, String)> = self
            .environment
            .iter()
            .map(|variable| (variable.environment.clone(), variable.name.clone()))
            .collect();
        cx.spawn(async move |this, cx| {
            let failed = |error, cx: &mut gpui_kit::AsyncApp| {
                let _ = this.update(cx, |_, cx| cx.emit(WorkspaceEvent::Failed(error)));
            };
            let mut imported_meta: Vec<(EnvironmentId, Option<EnvironmentColor>, bool)> = Vec::new();
            for imported in environments {
                let name = imported.name.trim().to_string();
                let id = match named
                    .iter()
                    .find(|environment| environment.name.eq_ignore_ascii_case(&name))
                {
                    Some(environment) => environment.id.clone(),
                    None => {
                        let call = storage.variables().create_environment(collection.clone(), name);
                        match cx.background_spawn(call).await {
                            Ok(made) => made.id,
                            Err(error) => {
                                failed(error, cx);
                                continue;
                            }
                        }
                    }
                };
                imported_meta.push((id.clone(), imported.color, imported.protected));
                for (name, value) in imported.variables {
                    let has = known
                        .iter()
                        .any(|(environment, known)| environment.as_ref() == Some(&id) && *known == name);
                    if has || name.trim().is_empty() {
                        continue;
                    }
                    let call = storage.variables().create(cyberapi_store::NewVariable {
                        collection: collection.clone(),
                        category: VariableCategory::Environment,
                        name,
                        value,
                        enabled: true,
                        environment: Some(id.clone()),
                    });
                    if let Err(error) = cx.background_spawn(call).await {
                        failed(error, cx);
                    }
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.apply_imported_environment_settings(&imported_meta, cx);
                this.refresh_environments(cx);
                this.refresh_variables(VariableCategory::Environment, cx);
            });
        })
        .detach();
    }

    pub(super) fn apply_imported_environment_settings(
        &mut self,
        imported: &[(EnvironmentId, Option<EnvironmentColor>, bool)],
        cx: &mut Context<Self>,
    ) {
        if !self.editable() || imported.is_empty() {
            return;
        }
        let mut settings = self.data.settings.clone();
        for (id, color, protected) in imported {
            if let Some(color) = color {
                settings.environment_colors.entry(id.clone()).or_insert(*color);
            }
            if *protected && !settings.protected_environments.contains(id) {
                settings.protected_environments.push(id.clone());
            }
        }
        if settings != self.data.settings {
            self.set_project_settings(settings, cx);
        }
    }

    pub(super) fn add_environment(&mut self, variables: Vec<(String, String)>, cx: &mut Context<Self>) {
        if variables.is_empty() {
            return;
        }
        let (storage, collection) = (self.sender.storage.clone(), self.collection.id.clone());
        cx.spawn(async move |this, cx| {
            let mut seen: Vec<String> = cx
                .background_spawn(
                    storage
                        .variables()
                        .list(collection.clone(), VariableCategory::Environment),
                )
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|variable| variable.name)
                .collect();
            for (name, value) in variables {
                if seen.contains(&name) {
                    continue;
                }
                seen.push(name.clone());
                let call = storage.variables().create(cyberapi_store::NewVariable {
                    collection: collection.clone(),
                    category: VariableCategory::Environment,
                    name,
                    value,
                    enabled: true,
                    environment: None,
                });
                if let Err(error) = cx.background_spawn(call).await {
                    let _ = this.update(cx, |_, cx| cx.emit(WorkspaceEvent::Failed(error)));
                }
            }
            let _ = this.update(cx, |this, cx| this.refresh_variables(VariableCategory::Environment, cx));
        })
        .detach();
    }
}
