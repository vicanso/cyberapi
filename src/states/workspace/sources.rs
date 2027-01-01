//! Bound import sources, folder sources, auto-fetch/auto-sync polling, and update diffing.

use super::{WorkspaceEvent, WorkspaceState};
use crate::pacing;
use crate::states::{AppStore, Load, run_serial};
use cyberapi_core::ItemId;
use cyberapi_core::import::ImportBundle;
use cyberapi_core::model::{FolderSettings, HttpRequest, ImportSource, ProjectSettings};
use cyberapi_core::prefs::{DEFAULT_SOURCE_SYNC_MINUTES, clamp_source_sync_minutes};
use gpui_kit::{App, AppContext as _, Context, Task};
use std::collections::HashMap;

impl WorkspaceState {
    /// B7: where the project syncs from, when it has a source.
    pub fn source(&self) -> Option<&ImportSource> {
        self.data.settings.source.as_ref()
    }

    /// B7: the folder a sync goes into: the source's, while the project
    /// still has it; the top level otherwise.
    pub fn source_folder(&self) -> Option<ItemId> {
        let folder = self.source()?.folder.as_ref()?;
        self.data
            .folders
            .iter()
            .any(|known| &known.id == folder)
            .then(|| folder.clone())
    }

    /// B7: what was fetched from `url` again: the APIs the project has are
    /// updated, new ones added where the source's went, none removed; `url`
    /// stays the source.
    pub fn sync_from_source(&mut self, url: String, mut bundle: ImportBundle, cx: &mut Context<Self>) {
        self.cache_source(url.clone(), bundle.clone(), cx);
        bundle.source = Some(url);
        let folder = self.source_folder();
        self.import_again_scoped(folder, bundle, true, false, true, cx);
    }

    /// B7: the project keeps no source.
    pub fn forget_source(&mut self, cx: &mut Context<Self>) {
        if let Some(had) = self.data.settings.source.as_ref().map(|source| source.url.clone()) {
            let settings = ProjectSettings {
                source: None,
                ..self.data.settings.clone()
            };
            self.set_project_settings(settings, cx);
            self.prune_unused_source(&had, None, true, cx);
        }
    }

    /// Whether this workspace edits a server project working copy (`cyberapi-bridge`).
    pub fn is_server_project(&self) -> bool {
        self.copy.is_some()
    }

    /// Queries bridge-recorded server source sync statuses for this project.
    pub fn fetch_server_source_statuses(&self, cx: &App) -> Task<Vec<cyberapi_store_bridge::SourceSyncStatus>> {
        if !self.is_server_project() {
            return Task::ready(Vec::new());
        }
        let Some(transport) = cx.try_global::<AppStore>().and_then(|store| store.bridge_transport(cx)) else {
            return Task::ready(Vec::new());
        };
        let collection = self.collection.id.clone();
        cx.background_spawn(async move {
            cyberapi_store_bridge::fetch_source_sync_status(&*transport, collection)
                .await
                .unwrap_or_default()
        })
    }

    /// B7 / B9: keeps `url` as the project's source address without importing
    /// yet, preserving the target folder when one is still in the project.
    pub fn set_source_url(&mut self, url: String, cx: &mut Context<Self>) {
        let folder = self.source_folder();
        let auto_sync_minutes = self
            .data
            .settings
            .source
            .as_ref()
            .filter(|kept| kept.url.trim() == url.trim())
            .and_then(|kept| kept.auto_sync_minutes);
        let next = Some(ImportSource {
            url,
            folder,
            auto_sync_minutes,
        });
        if self.data.settings.source != next {
            let settings = ProjectSettings {
                source: next,
                ..self.data.settings.clone()
            };
            self.set_project_settings(settings, cx);
        }
    }

    /// B9: where `folder` syncs its own APIs from, when it has a source.
    pub fn folder_source(&self, folder: &ItemId) -> Option<&str> {
        self.folder(folder).and_then(|found| found.settings.source.as_deref())
    }

    /// B9: sets or clears `folder`'s own import source address.
    pub fn set_folder_source(&mut self, folder: ItemId, source: Option<String>, cx: &mut Context<Self>) {
        let Some(found) = self.folder(&folder) else { return };
        if found.settings.source == source {
            return;
        }
        let settings = FolderSettings {
            source,
            source_auto_sync_minutes: None,
            ..found.settings.clone()
        };
        self.set_folder_settings(folder, settings, cx);
    }

    /// B9: syncs `bundle` from `url` into `folder`, matching and updating APIs
    /// within `folder`'s subtree alone and keeping `url` as `folder`'s source.
    pub fn sync_folder_source(
        &mut self,
        folder: ItemId,
        url: String,
        mut bundle: ImportBundle,
        cx: &mut Context<Self>,
    ) {
        self.cache_source(url.clone(), bundle.clone(), cx);
        bundle.folder_source = Some(url);
        self.import_again_scoped(Some(folder), bundle, true, true, true, cx);
    }

    /// B9: `folder` keeps no source of its own.
    pub fn forget_folder_source(&mut self, folder: ItemId, cx: &mut Context<Self>) {
        let had = self.folder_source(&folder).map(str::to_string);
        self.set_folder_source(folder.clone(), None, cx);
        if let Some(had) = had {
            self.prune_unused_source(&had, Some(&folder), false, cx);
        }
    }

    pub(super) fn prune_unused_source(
        &mut self,
        url: &str,
        ignoring_folder: Option<&ItemId>,
        ignoring_project: bool,
        cx: &mut Context<Self>,
    ) {
        let still_on_project = !ignoring_project
            && self
                .data
                .settings
                .source
                .as_ref()
                .is_some_and(|source| source.url == url);
        let still_on_folder = self
            .data
            .folders
            .iter()
            .any(|folder| ignoring_folder != Some(&folder.id) && folder.settings.source.as_deref() == Some(url));
        if !still_on_project && !still_on_folder {
            self.cached_bundles.remove(url);
            self.cached_requests.remove(url);
            self.source_updates_cache.borrow_mut().clear();
            let had_fetch = self.auto_fetches_source(url);
            let had_sync = self.auto_syncs_source(url);
            if had_fetch || had_sync {
                self.prefs.auto_fetch_sources.retain(|kept| kept != url);
                self.prefs.auto_sync_sources.remove(url);
                self.source_poll_elapsed.remove(url);
                self.save_prefs(cx);
                self.ensure_source_poll(cx);
            }
        }
    }

    /// B10: caches a parsed `ImportBundle` in memory (read-only, without
    /// writing to the store) so APIs can match its field docs live and menus
    /// can show whether upstream has additions or updates.
    pub fn cache_source(&mut self, url: String, bundle: ImportBundle, cx: &mut Context<Self>) {
        let requests = cyberapi_core::import::merge::index_requests(&bundle.items);
        self.cached_requests.insert(url.clone(), requests);
        self.cached_bundles.insert(url, bundle);
        self.source_updates_cache.borrow_mut().clear();
        cx.notify();
    }

    /// B10: whether this reader opted in to periodically fetch `url` read-only.
    pub fn auto_fetches_source(&self, url: &str) -> bool {
        let url = url.trim();
        !url.is_empty() && self.prefs.auto_fetch_sources.iter().any(|kept| kept == url)
    }

    /// B10: opts `url` in or out of periodic read-only polling on this device.
    pub fn set_auto_fetch_source(&mut self, url: String, enabled: bool, cx: &mut Context<Self>) {
        let url = url.trim().to_string();
        if url.is_empty() || self.auto_fetches_source(&url) == enabled {
            return;
        }
        if enabled {
            self.prefs.auto_sync_sources.remove(&url);
            self.prefs.auto_fetch_sources.push(url.clone());
        } else {
            self.prefs.auto_fetch_sources.retain(|kept| kept != &url);
            self.source_poll_elapsed.remove(&url);
        }
        self.save_prefs(cx);
        self.ensure_source_poll(cx);
        if enabled && self.active_opted_in_sources().iter().any(|active| active == &url) {
            self.source_poll_elapsed.insert(url.clone(), 0);
            self.fetch_opted_in_urls(vec![url], cx);
        }
        cx.notify();
    }

    /// Effective periodic auto-sync state `(enabled, interval_minutes)` for
    /// `folder` (`None` = project source) and `url`. Server projects read from
    /// project/folder settings; pure-local projects read from `WorkspacePrefs`.
    pub fn source_auto_sync(&self, folder: Option<&ItemId>, url: &str) -> (bool, u32) {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            return (false, DEFAULT_SOURCE_SYNC_MINUTES);
        }
        if self.is_server_project() {
            let mins = match folder {
                Some(folder_id) => self
                    .folder(folder_id)
                    .filter(|f| f.settings.source.as_deref().map(str::trim) == Some(trimmed))
                    .and_then(|f| f.settings.source_auto_sync_minutes),
                None => self
                    .source()
                    .filter(|s| s.url.trim() == trimmed)
                    .and_then(|s| s.auto_sync_minutes),
            };
            return (
                mins.is_some(),
                mins.map(clamp_source_sync_minutes)
                    .unwrap_or(DEFAULT_SOURCE_SYNC_MINUTES),
            );
        }
        (self.auto_syncs_source(trimmed), self.source_sync_interval(trimmed))
    }

    /// Configures periodic auto-sync for a project or folder source: server
    /// projects persist `auto_sync_minutes` / `source_auto_sync_minutes` in
    /// project/folder settings for `cyberapi-bridge`, while pure-local projects
    /// continue using device `WorkspacePrefs`.
    pub fn set_source_auto_sync(
        &mut self,
        folder: Option<ItemId>,
        url: String,
        enabled: bool,
        interval_minutes: u32,
        after_manual_sync: bool,
        cx: &mut Context<Self>,
    ) {
        let trimmed = url.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        if !self.is_server_project() {
            if after_manual_sync {
                self.set_auto_sync_source_after_sync(trimmed, enabled, interval_minutes, cx);
            } else {
                self.set_auto_sync_source(trimmed, enabled, interval_minutes, cx);
            }
            return;
        }
        if enabled && self.auto_fetches_source(&trimmed) {
            self.set_auto_fetch_source(trimmed.clone(), false, cx);
        }
        let mins = enabled.then_some(clamp_source_sync_minutes(interval_minutes));
        match folder {
            Some(folder_id) => {
                let Some(found) = self.folder(&folder_id).cloned() else {
                    return;
                };
                if found.settings.source.as_deref().map(str::trim) == Some(trimmed.as_str())
                    && found.settings.source_auto_sync_minutes != mins
                {
                    let settings = FolderSettings {
                        source_auto_sync_minutes: mins,
                        ..found.settings
                    };
                    self.set_folder_settings(folder_id, settings, cx);
                }
            }
            None => {
                if let Some(mut src) = self.source().cloned()
                    && src.url.trim() == trimmed
                    && src.auto_sync_minutes != mins
                {
                    src.auto_sync_minutes = mins;
                    let settings = ProjectSettings {
                        source: Some(src),
                        ..self.data.settings.clone()
                    };
                    self.set_project_settings(settings, cx);
                }
            }
        }
    }

    /// B10: whether this reader opted in to periodically auto-sync `url` into
    /// the project or folder on this device.
    pub fn auto_syncs_source(&self, url: &str) -> bool {
        let url = url.trim();
        !url.is_empty() && self.prefs.auto_sync_sources.contains_key(url)
    }

    /// B10: the periodic sync interval in minutes (`5`, `15`, `30`, or `60`)
    /// configured for `url` on this device, or [`DEFAULT_SOURCE_SYNC_MINUTES`].
    pub fn source_sync_interval(&self, url: &str) -> u32 {
        self.prefs
            .auto_sync_sources
            .get(url.trim())
            .copied()
            .map(clamp_source_sync_minutes)
            .unwrap_or(DEFAULT_SOURCE_SYNC_MINUTES)
    }

    /// B10: opts `url` in or out of periodic auto-sync on this device with
    /// `interval_minutes` (`5`, `15`, `30`, or `60`), immediately fetching and
    /// merging when newly enabled.
    pub fn set_auto_sync_source(&mut self, url: String, enabled: bool, interval_minutes: u32, cx: &mut Context<Self>) {
        self.set_auto_sync_source_inner(url, enabled, interval_minutes, true, cx);
    }

    /// B10: records the periodic auto-sync preference after an explicit manual
    /// sync just merged the fetched bundle, without firing a duplicate fetch.
    pub fn set_auto_sync_source_after_sync(
        &mut self,
        url: String,
        enabled: bool,
        interval_minutes: u32,
        cx: &mut Context<Self>,
    ) {
        self.set_auto_sync_source_inner(url, enabled, interval_minutes, false, cx);
    }

    pub(super) fn set_auto_sync_source_inner(
        &mut self,
        url: String,
        enabled: bool,
        interval_minutes: u32,
        refresh_now: bool,
        cx: &mut Context<Self>,
    ) {
        let url = url.trim().to_string();
        if url.is_empty() {
            return;
        }
        let interval = clamp_source_sync_minutes(interval_minutes);
        let was_enabled = self.prefs.auto_sync_sources.contains_key(&url);
        let unchanged = if enabled {
            self.prefs.auto_sync_sources.get(&url) == Some(&interval)
        } else {
            !was_enabled
        };
        if unchanged {
            return;
        }
        if enabled {
            self.prefs.auto_fetch_sources.retain(|kept| kept != &url);
            self.prefs.auto_sync_sources.insert(url.clone(), interval);
        } else {
            self.prefs.auto_sync_sources.remove(&url);
            self.source_poll_elapsed.remove(&url);
        }
        self.save_prefs(cx);
        self.ensure_source_poll(cx);
        if enabled && self.active_opted_in_sources().iter().any(|active| active == &url) {
            let elapsed = self.source_poll_elapsed.get(&url).copied().unwrap_or(0);
            if (!was_enabled && refresh_now) || (was_enabled && elapsed >= interval) {
                self.source_poll_elapsed.insert(url.clone(), 0);
                self.fetch_opted_in_urls(vec![url], cx);
            }
        }
        cx.notify();
    }

    pub(super) fn active_opted_in_sources(&self) -> Vec<String> {
        let has_local_sync = !self.is_server_project() && !self.prefs.auto_sync_sources.is_empty();
        if self.load != Load::Loaded
            || !self.prefs_read
            || (self.prefs.auto_fetch_sources.is_empty() && !has_local_sync)
        {
            return Vec::new();
        }
        let mut urls = Vec::new();
        let mut consider = |url: &str| {
            let url = url.trim();
            let wants_local_sync = !self.is_server_project() && self.auto_syncs_source(url);
            if !url.is_empty()
                && (self.auto_fetches_source(url) || wants_local_sync)
                && !urls.iter().any(|seen| seen == url)
            {
                urls.push(url.to_string());
            }
        };
        if let Some(source) = &self.data.settings.source {
            consider(&source.url);
        }
        for folder in &self.data.folders {
            if let Some(url) = &folder.settings.source {
                consider(url);
            }
        }
        urls
    }

    pub(super) fn ensure_source_poll(&mut self, cx: &mut Context<Self>) {
        let has_local_sync = !self.is_server_project() && !self.prefs.auto_sync_sources.is_empty();
        if self.prefs.auto_fetch_sources.is_empty() && !has_local_sync {
            self._source_poll = None;
            self.source_poll_elapsed.clear();
            return;
        }
        if self._source_poll.is_none() {
            self._source_poll = Some(cx.spawn(async move |this, cx| {
                let mut beats = 0u32;
                loop {
                    cx.background_executor().timer(pacing::SOURCE_POLL).await;
                    beats = beats.wrapping_add(1);
                    if pacing::page_hidden() && !beats.is_multiple_of(pacing::HIDDEN_EVERY) {
                        continue;
                    }
                    if this.update(cx, |this, cx| this.tick_source_poll(cx)).is_err() {
                        return;
                    }
                }
            }));
        }
    }

    /// B10: advances elapsed minutes for each active opted-in source URL and
    /// fetches those that have reached their configured interval.
    pub fn tick_source_poll(&mut self, cx: &mut Context<Self>) {
        let active = self.active_opted_in_sources();
        if active.is_empty() {
            return;
        }
        let mut due = Vec::new();
        for url in active {
            let interval = if !self.is_server_project() && self.auto_syncs_source(&url) {
                self.source_sync_interval(&url)
            } else {
                DEFAULT_SOURCE_SYNC_MINUTES
            };
            let elapsed = self.source_poll_elapsed.entry(url.clone()).or_insert(0);
            *elapsed = elapsed.saturating_add(1);
            if *elapsed >= interval {
                *elapsed = 0;
                due.push(url);
            }
        }
        if !due.is_empty() {
            self.fetch_opted_in_urls(due, cx);
        }
    }

    /// B10: fetches any bound source URLs that this reader explicitly opted in
    /// to poll or auto-sync, caching the parsed bundle in memory and merging
    /// additions / updates into the project or folder when auto-sync is enabled.
    pub fn refresh_opted_in_sources(&mut self, cx: &mut Context<Self>) {
        let urls = self.active_opted_in_sources();
        if urls.is_empty() {
            return;
        }
        for url in &urls {
            self.source_poll_elapsed.insert(url.clone(), 0);
        }
        self.fetch_opted_in_urls(urls, cx);
    }

    pub(super) fn fetch_opted_in_urls(&mut self, urls: Vec<String>, cx: &mut Context<Self>) {
        let Some(store) = cx.try_global::<AppStore>() else {
            return;
        };
        let mut tasks = Vec::new();
        for url in urls {
            if self.fetching_sources.insert(url.clone()) {
                let task = store.fetch_text(url.clone(), cx);
                tasks.push((url, task));
            }
        }
        for (url, task) in tasks {
            cx.spawn(async move |this, cx| {
                let parsed = match task.await {
                    Ok(text) => {
                        cx.background_spawn(async move { cyberapi_core::import::parse(&text).ok() })
                            .await
                    }
                    Err(why) => {
                        tracing::warn!(%url, %why, "background source fetch failed");
                        None
                    }
                };
                let _ = this.update(cx, |this, cx| {
                    this.fetching_sources.remove(&url);
                    if !this.active_opted_in_sources().iter().any(|active| active == &url) {
                        return;
                    }
                    if let Some(bundle) = parsed {
                        this.cache_source(url.clone(), bundle, cx);
                        if !this.is_server_project() && this.editable() && this.auto_syncs_source(&url) {
                            run_serial(cx, &this.gate, Box::pin(async { Ok(()) }), move |this, _, cx| {
                                this.auto_sync_cached_source(&url, cx);
                            });
                        }
                    }
                });
            })
            .detach();
        }
    }

    pub(super) fn auto_sync_cached_source(&mut self, url: &str, cx: &mut Context<Self>) {
        if !self.editable() || !self.auto_syncs_source(url) {
            return;
        }
        let has_project_source = self.source().is_some_and(|source| source.url.trim() == url);
        let project_folder = self.source_folder();
        let folders: Vec<ItemId> = self
            .data
            .folders
            .iter()
            .filter(|folder| folder.settings.source.as_deref().map(str::trim) == Some(url))
            .map(|folder| folder.id.clone())
            .collect();
        let mut targets: std::collections::VecDeque<Option<ItemId>> = std::collections::VecDeque::new();
        if has_project_source {
            if project_folder.as_ref().is_none_or(|pf| !folders.contains(pf)) {
                targets.push_back(None);
            } else if let Some(bundle) = self.cached_bundles.get(url).cloned() {
                self.import_settings(bundle.auth, bundle.environments, bundle.schemas, true, None, cx);
                self.apply_imported_scripts(
                    None,
                    &bundle.pre_request_script,
                    &bundle.post_response_script,
                    &bundle.shared_script,
                    cx,
                );
            }
        }
        for folder in folders {
            targets.push_back(Some(folder));
        }
        self.auto_sync_targets(url.to_string(), targets, cx);
    }

    pub(super) fn auto_sync_targets(
        &mut self,
        url: String,
        mut targets: std::collections::VecDeque<Option<ItemId>>,
        cx: &mut Context<Self>,
    ) {
        if !self.editable() || !self.auto_syncs_source(&url) {
            return;
        }
        let Some(target) = targets.pop_front() else {
            return;
        };
        let Some(bundle) = self.cached_bundles.get(&url).cloned() else {
            return;
        };
        self.auto_sync_target(target, &bundle, cx);
        if !targets.is_empty() {
            run_serial(cx, &self.gate, Box::pin(async { Ok(()) }), move |this, _, cx| {
                this.auto_sync_targets(url, targets, cx);
            });
        }
    }

    pub(super) fn auto_sync_target(&mut self, folder: Option<ItemId>, bundle: &ImportBundle, cx: &mut Context<Self>) {
        let ids = self.apis_in(folder.as_ref());
        if !self.bodies_present(&ids) {
            let bundle = bundle.clone();
            self.with_bodies(
                ids,
                Box::new(move |this, cx| this.auto_sync_target(folder, &bundle, cx)),
                cx,
            );
            return;
        }
        let open: HashMap<ItemId, HttpRequest> = self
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
        let target_parent = match &folder {
            Some(id) => Some(id.clone()),
            None => self.source_folder(),
        };
        let merge = match &folder {
            Some(id) => cyberapi_core::import::merge::merge_folder(&data, id, &bundle.items, true),
            None => cyberapi_core::import::merge::merge(&data, target_parent.as_ref(), &bundle.items, true),
        };
        if merge.updates.is_empty() && merge.additions.is_empty() && merge.renames.is_empty() {
            return;
        }
        if folder.is_none() {
            self.import_settings(
                bundle.auth.clone(),
                bundle.environments.clone(),
                bundle.schemas.clone(),
                true,
                None,
                cx,
            );
        } else if !bundle.schemas.is_empty() {
            let mut settings = self.data.settings.clone();
            let mut changed = false;
            for (name, schema) in &bundle.schemas {
                if settings.schemas.get(name) != Some(schema) {
                    settings.schemas.insert(name.clone(), schema.clone());
                    changed = true;
                }
            }
            if changed {
                self.set_project_settings(settings, cx);
            }
        }
        self.apply_imported_scripts(
            folder.as_ref(),
            &bundle.pre_request_script,
            &bundle.post_response_script,
            &bundle.shared_script,
            cx,
        );
        let known: Vec<&str> = self.environment.iter().map(|variable| variable.name.as_str()).collect();
        let environment: Vec<(String, String)> = bundle
            .environment
            .iter()
            .filter(|(name, value)| !name.trim().is_empty() || !value.trim().is_empty())
            .filter(|(name, _)| !known.contains(&name.as_str()))
            .cloned()
            .collect();
        self.add_environment(environment, cx);

        let collection = self.collection.id.clone();
        for (id, request) in merge.updates {
            let base_req = open.get(&id).cloned();
            let call = self
                .sender
                .storage
                .tree()
                .save_request(collection.clone(), id.clone(), request);
            run_serial(cx, &self.gate, call, move |this, result, cx| match result {
                Ok(setting) => {
                    let updated_req = setting.request.clone();
                    this.api_saved(setting, cx);
                    if let Some(api) = this.kept.get(&id).cloned() {
                        let unchanged_since_merge = match &base_req {
                            Some(base) => api.read(cx).request() == base,
                            None => !api.read(cx).has_unsaved(),
                        };
                        if unchanged_since_merge {
                            api.update(cx, |api, cx| api.set_stored_request(updated_req, cx));
                        }
                    }
                }
                Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
            });
        }
        for (id, name) in merge.renames {
            self.rename(id, name, cx);
        }
        for (place, items) in merge.additions {
            let call = self
                .sender
                .storage
                .tree()
                .import(collection.clone(), place.clone(), items);
            run_serial(cx, &self.gate, call, move |this, result, cx| match result {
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
                    cx.notify();
                }
                Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
            });
        }
    }

    /// B10: finds the matching `HttpRequest` for `api_id` from any cached
    /// bound source (innermost folder source first, then project source).
    pub fn matched_source_request(&self, api_id: &ItemId, request: &HttpRequest) -> Option<&HttpRequest> {
        cyberapi_core::import::merge::matched_request(&self.data, api_id, request, &self.cached_requests)
    }

    /// B10: when the in-memory cached bundle for `folder` (`None` = project
    /// source) has additions or updates compared to the saved tree, returns
    /// `(added_items, updated_apis)`.
    pub fn source_updates(&self, folder: Option<&ItemId>) -> Option<(usize, usize)> {
        let key = folder.cloned();
        if let Some(&cached) = self.source_updates_cache.borrow().get(&key) {
            return cached;
        }
        let computed = (|| {
            let url = match folder {
                Some(id) => self.folder_source(id)?,
                None => self.source().map(|source| source.url.as_str())?,
            };
            let bundle = self.cached_bundles.get(url)?;
            let preview = match folder {
                Some(id) => cyberapi_core::import::merge::preview_folder_with_schemas(
                    &self.data,
                    id,
                    &bundle.items,
                    &bundle.schemas,
                ),
                None => cyberapi_core::import::merge::preview_with_schemas(
                    &self.data,
                    self.source_folder().as_ref(),
                    &bundle.items,
                    &bundle.schemas,
                ),
            };
            let added = preview.added.0 + preview.added.1;
            (added > 0 || preview.updated > 0).then_some((added, preview.updated))
        })();
        self.source_updates_cache.borrow_mut().insert(key, computed);
        computed
    }
}
