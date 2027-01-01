//! Tree loading, lazy API body fetching, row caching, and workspace selection queries.

use super::{BodyReady, RowsOf, WorkspaceEvent, WorkspaceState, pin_scope};
use crate::states::{Load, run_serial, run_store};
use cyberapi_core::ItemId;
use cyberapi_core::model::ApiSetting;
use cyberapi_core::sync::ProjectConfig;
use cyberapi_core::tab_order;
use cyberapi_core::tree::{Row, Tree, TreeData};
use cyberapi_store::StoreError;
use gpui_kit::Context;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use tracing::warn;

impl WorkspaceState {
    pub fn load(&self) -> &Load {
        &self.load
    }

    pub fn tree(&self) -> &Tree {
        &self.tree
    }

    /// The project's folders and APIs as kept.
    pub fn tree_data(&self) -> &TreeData {
        &self.data
    }

    pub fn keyword(&self) -> &str {
        &self.keyword
    }

    /// The tree's selected row.
    pub fn selected(&self) -> Option<&ItemId> {
        self.prefs.selected.as_ref()
    }

    /// The API in the editor: a pin opened over the tree's selection, else
    /// that selection.
    pub fn opened(&self) -> Option<&ItemId> {
        self.pin_open
            .as_ref()
            .filter(|pin| self.data.apis.iter().any(|api| &api.id == *pin))
            .or(self.prefs.selected.as_ref())
    }

    /// The opened API's record, when it still exists.
    pub fn opened_api(&self) -> Option<&ApiSetting> {
        let opened = self.opened()?;
        self.data.apis.iter().find(|api| &api.id == opened)
    }

    /// Pinned APIs that still exist, in pin order (F12.2).
    pub fn pinned(&self) -> Vec<&ApiSetting> {
        self.prefs
            .pinned
            .iter()
            .filter_map(|id| self.data.apis.iter().find(|api| &api.id == id))
            .collect()
    }

    pub fn is_pinned(&self, id: &ItemId) -> bool {
        self.prefs.pinned.contains(id)
    }

    /// The rows to draw under the current keyword and open folders.
    /// The folder the selected API is in: where an API added beside it
    /// goes. `None` on the top level, or with nothing selected.
    pub fn selected_folder(&self) -> Option<ItemId> {
        let selected = self.prefs.selected.as_ref()?;
        self.tree.get(selected).and_then(|node| node.parent()).cloned()
    }

    pub fn rows(&self) -> Rc<[Row]> {
        if let Some((of, rows)) = &*self.rows.borrow()
            && of.tree == self.tree_built
            && of.keyword == self.keyword
            && of.filter == self.filter
            && of.expanded == self.prefs.expanded
        {
            return rows.clone();
        }
        let expanded: HashSet<ItemId> = self.prefs.expanded.iter().cloned().collect();
        let rows: Rc<[Row]> = self.tree.rows_filtered(&expanded, &self.keyword, &self.filter).into();
        let of = RowsOf {
            tree: self.tree_built,
            keyword: self.keyword.clone(),
            filter: self.filter.clone(),
            expanded: self.prefs.expanded.clone(),
        };
        *self.rows.borrow_mut() = Some((of, rows.clone()));
        rows
    }

    /// The tree made again from the data.
    pub(super) fn build_tree(&mut self) {
        self.tree = Tree::build(&self.data);
        self.tree_built += 1;
        self.source_updates_cache.borrow_mut().clear();
    }

    /// Q-2: reloads the tree and refreshes open tabs when an external writer
    /// (such as the desktop's local MCP server) modified this local project.
    pub fn reload_after_external_write(&mut self, cx: &mut Context<Self>) {
        if self.copy.is_some() {
            return;
        }
        let id = self.collection.id.clone();
        run_serial(
            cx,
            &self.gate,
            self.sender.storage.tree().outline(id),
            |this, result, cx| {
                if let Ok(at) = result {
                    let config = at.outline.config(&this.collection.id);
                    this.install_config(config, &HashSet::new(), false, cx);
                    cx.notify();
                }
            },
        );
    }

    /// Loads (or loads again) the tree and the reader's state of it. A
    /// server project's copy that holds nothing yet is opened first.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if self.copy.is_some() && self.load != Load::Loaded {
            return self.open_copy(cx);
        }
        self.load_all(cx);
    }

    pub(super) fn load_all(&mut self, cx: &mut Context<Self>) {
        self.refresh_kept_variables(cx);
        let id = self.collection.id.clone();
        // A page's working copy is already the outline, with the requests
        // it has actually read. Anything else is read as an outline.
        if self.copy.as_ref().is_some_and(|copy| copy.copy.is_page()) {
            match self.copy.as_ref().map(|copy| copy.copy.held_config()) {
                Some(Ok(config)) => {
                    let bodies = self.copy.as_ref().map(|copy| copy.copy.body_ids()).unwrap_or_default();
                    self.load = Load::Loaded;
                    self.install_config(config, &bodies, false, cx);
                    self.refresh_comment_counts(cx);
                    self.refresh_open_review_count(cx);
                    if let Some(import) = self.waiting_import.take() {
                        self.import(None, Arc::unwrap_or_clone(import), cx);
                    }
                    self.select_waiting(cx);
                }
                Some(Err(error)) => self.load = Load::Failed(error),
                None => self.load = Load::Failed(StoreError::backend("the page's copy is gone")),
            }
            cx.notify();
        } else {
            run_store(
                cx,
                self.sender.storage.tree().outline(id.clone()),
                |this, result, cx| {
                    match result {
                        Ok(at) => {
                            let config = at.outline.config(&this.collection.id);
                            this.load = Load::Loaded;
                            this.install_config(config, &HashSet::new(), false, cx);
                            this.refresh_comment_counts(cx);
                            this.refresh_open_review_count(cx);
                            if let Some(import) = this.waiting_import.take() {
                                this.import(None, Arc::unwrap_or_clone(import), cx);
                            }
                            this.select_waiting(cx);
                        }
                        Err(error) => this.load = Load::Failed(error),
                    }
                    cx.notify();
                },
            );
        }
        run_store(cx, self.sender.storage.prefs().workspace(id), |this, result, cx| {
            match result {
                Ok(mut prefs) => {
                    // Pins live on this machine. A list already here wins,
                    // including an empty one. No list yet, and the document
                    // still has the old pins: adopt them, then store the
                    // document without that field.
                    let on_server = !prefs.pinned.is_empty();
                    if let Some(pinned) = crate::pins_local::get(&pin_scope(cx), &this.collection.id) {
                        prefs.pinned = pinned;
                    }
                    this.prefs = prefs;
                    this.sync_cookie_scope(cx);
                    this.sync_api(cx);
                    if on_server {
                        this.save_prefs(cx);
                    }
                }
                // The tree still works without them; the reader starts from
                // a closed tree.
                Err(error) => warn!(%error, "the workspace state could not be read"),
            }
            this.prefs_read = true;
            this.select_waiting(cx);
            cx.notify();
        });
    }

    /// Whether initial tree + prefs loading and any pending API selection have
    /// settled so the browser URL may reflect the active selection.
    pub fn url_ready(&self) -> bool {
        self.load == Load::Loaded && self.prefs_read && self.waiting_select.is_none()
    }

    /// Pending API requested via deep link or command palette before load finished.
    pub fn waiting_select(&self) -> Option<&ItemId> {
        self.waiting_select.as_ref()
    }

    /// F2: `api` selected as soon as the project has loaded.
    pub fn select_when_loaded(&mut self, api: ItemId, cx: &mut Context<Self>) {
        self.waiting_response = None;
        self.waiting_select = Some(api);
        self.select_waiting(cx);
    }

    /// Global history: opens `api` and selects `response` once the project has loaded.
    pub fn open_response_when_loaded(&mut self, api: ItemId, response: String, cx: &mut Context<Self>) {
        self.waiting_select = None;
        self.waiting_response = Some((api, response));
        self.select_waiting(cx);
    }

    pub(super) fn select_waiting(&mut self, cx: &mut Context<Self>) {
        if self.load != Load::Loaded || !self.prefs_read {
            return;
        }
        if !self.tabs_ordered {
            self.tabs_ordered = true;
            let now = Self::now_secs();
            let before_open = self.prefs.open.clone();
            let before_usage = self.prefs.tab_usage.len();
            let apis = &self.data.apis;
            let scratches = &self.prefs.scratches;
            let pinned = &self.prefs.pinned;
            self.prefs
                .open
                .retain(|id| Self::id_lives(apis, scratches, id) && !pinned.contains(id));
            tab_order::prune_usage(
                &mut self.prefs.tab_usage,
                |id| Self::id_lives(apis, scratches, id),
                now,
                tab_order::MAX_USAGE_RECORDS,
            );
            self.reorder_tabs(now);
            if self.prefs.open != before_open || self.prefs.tab_usage.len() != before_usage {
                self.save_prefs(cx);
            }
        }
        if !self.sources_booted {
            self.sources_booted = true;
            self.ensure_source_poll(cx);
            self.refresh_opted_in_sources(cx);
        }
        if let Some((api, response)) = self.waiting_response.take() {
            if self.data.apis.iter().any(|found| found.id == api) {
                self.open_response(&api, &response, cx);
            } else {
                cx.emit(WorkspaceEvent::Failed(StoreError::not_found(
                    cyberapi_store::Entity::Api,
                    api.to_string(),
                )));
                cx.notify();
            }
        } else if let Some(api) = self.waiting_select.take() {
            if self.data.apis.iter().any(|found| found.id == api) {
                self.select(&api, cx);
            } else {
                cx.emit(WorkspaceEvent::Failed(StoreError::not_found(
                    cyberapi_store::Entity::Api,
                    api.to_string(),
                )));
                cx.notify();
            }
        }
    }

    pub(super) fn set_data(&mut self, data: TreeData, cx: &mut Context<Self>) {
        self.data = data;
        self.build_tree();
        self.sync_api(cx);
    }

    /// The outline `config` becomes the tree. `bodies` are requests the
    /// copy already holds, and stay. A request read before stays too, when
    /// its `updated_at` is the outline's. An open tab whose head changed
    /// is read again. `forget` drops every read request and starts the
    /// open editors again.
    pub(super) fn install_config(
        &mut self,
        config: ProjectConfig,
        bodies: &HashSet<ItemId>,
        forget: bool,
        cx: &mut Context<Self>,
    ) {
        self.collection.name = config.name.clone();
        self.collection.description = config.description.clone();
        if forget {
            let open: Vec<ItemId> = self.kept.keys().cloned().collect();
            for id in &open {
                self.start_again(id, cx);
            }
            self.loaded.clear();
        }
        let previous = std::mem::take(&mut self.data);
        let mut previous_apis: HashMap<ItemId, ApiSetting> =
            previous.apis.into_iter().map(|api| (api.id.clone(), api)).collect();
        let mut next = config.tree();
        let mut loaded = if forget { HashMap::new() } else { self.loaded.clone() };
        let mut refetch = Vec::new();
        for api in &mut next.apis {
            if bodies.contains(&api.id) {
                loaded.insert(api.id.clone(), api.updated_at);
                continue;
            }
            if let Some(stamp) = loaded.get(&api.id).copied()
                && stamp == api.updated_at
                && let Some(mut old) = previous_apis.remove(&api.id)
            {
                let name = std::mem::take(&mut api.name);
                let method = api.request.method;
                let uri = std::mem::take(&mut api.request.uri);
                let status = api.request.status;
                let tags = std::mem::take(&mut api.request.tags);
                old.name = name;
                old.request.method = method;
                old.request.uri = uri;
                old.request.status = status;
                old.request.tags = tags;
                *api = old;
                continue;
            }
            loaded.remove(&api.id);
            if (self.kept.contains_key(&api.id)
                || self.prefs.open.contains(&api.id)
                || self.prefs.pinned.contains(&api.id))
                && !self.is_scratch(&api.id)
            {
                refetch.push(api.id.clone());
            }
        }
        loaded.retain(|id, _| next.apis.iter().any(|api| &api.id == id));
        self.loaded = loaded;
        for id in &refetch {
            self.start_again(id, cx);
        }
        self.set_data(next, cx);
        for id in refetch {
            self.fetch_body(id, cx);
        }
    }

    pub(super) fn mark_loaded(&mut self, api: &ApiSetting) {
        self.loaded.insert(api.id.clone(), api.updated_at);
    }

    /// Whether every API in `ids` that is still in the tree has had its
    /// request read.
    pub(crate) fn bodies_present(&self, ids: &[ItemId]) -> bool {
        ids.iter().all(|id| {
            self.loaded.contains_key(id) || self.is_scratch(id) || !self.data.apis.iter().any(|api| &api.id == id)
        })
    }

    /// The APIs in `root` (`None`: the whole project), or `root` itself
    /// when it is an API.
    pub(crate) fn apis_in(&self, root: Option<&ItemId>) -> Vec<ItemId> {
        let Some(root) = root else {
            return self.data.apis.iter().map(|api| api.id.clone()).collect();
        };
        if self.data.apis.iter().any(|api| &api.id == root) {
            return vec![root.clone()];
        }
        let mut ids = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(id) = stack.pop() {
            let Some(folder) = self.data.folders.iter().find(|folder| folder.id == id) else {
                continue;
            };
            for child in &folder.children {
                if self.data.apis.iter().any(|api| &api.id == child) {
                    ids.push(child.clone());
                } else {
                    stack.push(child.clone());
                }
            }
        }
        ids
    }

    /// Reads `ids` that are still stubs, then runs `then`. When they are
    /// already read, `then` runs now.
    pub(crate) fn with_bodies(&mut self, ids: Vec<ItemId>, then: BodyReady, cx: &mut Context<Self>) {
        let missing: HashSet<ItemId> = ids
            .into_iter()
            .filter(|id| self.data.apis.iter().any(|api| &api.id == id) && !self.loaded.contains_key(id))
            .collect();
        if missing.is_empty() {
            then(self, cx);
            return;
        }
        for id in &missing {
            self.fetch_body(id.clone(), cx);
        }
        self.body_wait.push((missing, then));
    }

    /// The request `id`, from the server when a page does not have it yet,
    /// otherwise from this project's store. It is not a change to sync.
    pub(super) fn fetch_body(&mut self, id: ItemId, cx: &mut Context<Self>) {
        if self.loaded.contains_key(&id) || !self.fetching.insert(id.clone()) {
            return;
        }
        let collection = self.collection.id.clone();
        let call = if let Some(copy) = &self.copy {
            if copy.copy.is_page() {
                copy.copy.load_body(&copy.server, id.clone())
            } else {
                self.sender.storage.tree().api(collection, id.clone())
            }
        } else {
            self.sender.storage.tree().api(collection, id.clone())
        };
        run_store(cx, call, move |this, result, cx| {
            this.fetching.remove(&id);
            match result {
                Ok(setting) => {
                    if let Some(api) = this.data.apis.iter_mut().find(|api| api.id == setting.id) {
                        *api = setting.clone();
                    }
                    this.mark_loaded(&setting);
                    this.build_tree();
                    this.sync_api(cx);
                }
                Err(error) => warn!(%error, "an API's request could not be read"),
            }
            this.bodies_arrived(cx);
            cx.notify();
        });
    }

    pub(super) fn bodies_arrived(&mut self, cx: &mut Context<Self>) {
        let waiting = std::mem::take(&mut self.body_wait);
        let mut later = Vec::new();
        let mut ready = Vec::new();
        for (ids, then) in waiting {
            let done = ids
                .iter()
                .all(|id| self.loaded.contains_key(id) || !self.fetching.contains(id));
            if done {
                ready.push(then);
            } else {
                later.push((ids, then));
            }
        }
        self.body_wait = later;
        for then in ready {
            then(self, cx);
        }
    }
}
