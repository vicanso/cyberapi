//! Open tabs, per-API response filters, tab limits, apart windows, and tab navigation.

use super::{MAX_TABS, OpenTab, WorkspaceEvent, WorkspaceState};
use crate::states::{ApiState, Load};
use cyberapi_core::ItemId;
use cyberapi_core::model::ApiSetting;
use cyberapi_core::prefs::{RequestTab, Scratch};
use cyberapi_core::tab_order;
use gpui_kit::{AppContext as _, Context, Entity};
use std::collections::HashSet;

impl WorkspaceState {
    /// F4.12: the tab the selected API's editor shows.
    /// The tab `api`'s editor shows — `api`'s own, not the opened one's:
    /// an editor in a window of its own shows another (F7, BUG-4).
    pub fn tab(&self, api: &Entity<ApiState>, cx: &gpui_kit::App) -> RequestTab {
        let api = api.read(cx);
        self.prefs.tab(api.api(), api.request())
    }

    pub fn set_tab(&mut self, api: &Entity<ApiState>, tab: RequestTab, cx: &mut Context<Self>) {
        let (id, request) = {
            let api = api.read(cx);
            (api.api().clone(), api.request().clone())
        };
        if self.prefs.tab(&id, &request) != tab {
            self.prefs.set_tab(&id, &request, tab);
            if tab == RequestTab::Comments {
                self.bump_comments_epoch();
            }
            self.save_prefs(cx);
            cx.notify();
        } else if tab == RequestTab::Comments {
            self.bump_comments_epoch();
            cx.notify();
        }
    }

    /// #63: the JSONPath `api`'s responses are narrowed by.
    pub fn response_filter(&self, api: &ItemId) -> &str {
        self.prefs.filter(api)
    }

    /// Keeps `filter` for `api`, saved once the typing settles.
    pub fn set_response_filter(&mut self, api: &ItemId, filter: &str, cx: &mut Context<Self>) {
        if !self.prefs.set_filter(api, filter) {
            return;
        }
        self._filter_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(crate::states::api::SAVE_DELAY).await;
            let _ = this.update(cx, |this, cx| this.save_prefs(cx));
        }));
    }

    /// F4.12: a new method opens on its default tab — the kept one goes.
    pub fn method_changed(&mut self, api: &ItemId, cx: &mut Context<Self>) {
        if self.prefs.tabs.remove(api).is_some() {
            self.save_prefs(cx);
            cx.notify();
        }
    }

    pub(super) fn now_secs() -> i64 {
        jiff::Timestamp::now().as_second()
    }

    pub(super) fn reorder_tabs(&mut self, now: i64) {
        self.prefs.open = tab_order::reorder(&self.prefs.open, &self.prefs.tab_usage, now, tab_order::TOP_STABLE);
    }

    /// F1: updates tab usage on send and reorders with Stable Top-5 Frecency.
    pub fn record_tab_send(&mut self, id: &ItemId, cx: &mut Context<Self>) {
        if !self.tab_lives(id) {
            return;
        }
        let now = Self::now_secs();
        tab_order::record(&mut self.prefs.tab_usage, id, tab_order::SEND_WEIGHT, now);
        if !self.prefs.pinned.contains(id) && self.prefs.open.contains(id) {
            self.reorder_tabs(now);
        }
        self.save_prefs(cx);
        cx.notify();
    }

    pub(super) fn id_lives(apis: &[ApiSetting], scratches: &[Scratch], id: &ItemId) -> bool {
        apis.iter().any(|api| &api.id == id) || scratches.iter().any(|scratch| &scratch.id == id)
    }

    /// The opened API's editor, and its tab (F1): one kept from before, or a
    /// new tab ordered by Stable Top-5 Frecency. Pinned APIs live in the title
    /// bar and are not repeated in the open-tabs bar. Tabs of APIs that are
    /// gone close; a scratch request stays, it is not in the tree. Past
    /// `MAX_TABS`, the lowest-Frecency unprotected tab closes.
    pub(super) fn sync_api(&mut self, cx: &mut Context<Self>) {
        self.sync_api_with(false, false, cx);
    }

    pub(super) fn sync_api_with(&mut self, record_open: bool, allow_reorder: bool, cx: &mut Context<Self>) {
        let mut prefs_dirty = false;
        if self.load == Load::Loaded {
            let before = self.prefs.open.len();
            let before_usage = self.prefs.tab_usage.len();
            // Collected first: `retain` borrows each list while `id_lives`
            // reads the tree and the scratches.
            let open: Vec<ItemId> = self
                .prefs
                .open
                .iter()
                .filter(|id| {
                    Self::id_lives(&self.data.apis, &self.prefs.scratches, id) && !self.prefs.pinned.contains(id)
                })
                .cloned()
                .collect();
            let kept: HashSet<ItemId> = self
                .kept
                .keys()
                .filter(|id| Self::id_lives(&self.data.apis, &self.prefs.scratches, id))
                .cloned()
                .collect();
            let shown: Vec<ItemId> = self
                .shown
                .iter()
                .filter(|id| Self::id_lives(&self.data.apis, &self.prefs.scratches, id))
                .cloned()
                .collect();
            self.prefs.open = open;
            self.kept.retain(|id, _| kept.contains(id));
            self.shown = shown;
            let apis = &self.data.apis;
            let scratches = &self.prefs.scratches;
            tab_order::prune_usage(
                &mut self.prefs.tab_usage,
                |id| Self::id_lives(apis, scratches, id),
                Self::now_secs(),
                tab_order::MAX_USAGE_RECORDS,
            );
            if self.prefs.open.len() != before || self.prefs.tab_usage.len() != before_usage {
                prefs_dirty = true;
            }
        }
        let selected = self.opened_setting();
        let current = self.api.as_ref().map(|api| api.read(cx).api().clone());
        let Some(api) = selected else {
            if let Some(left) = &self.api {
                let left_apart = current.as_ref().is_some_and(|id| self.is_apart(id));
                left.update(cx, |left, cx| {
                    left.save_now(cx);
                    if !left_apart {
                        left.park();
                    }
                });
            }
            if prefs_dirty {
                self.save_prefs(cx);
            }
            self.api = None;
            self.note_presence_change(cx);
            return;
        };
        if record_open && self.load == Load::Loaded {
            tab_order::record(
                &mut self.prefs.tab_usage,
                &api.id,
                tab_order::OPEN_WEIGHT,
                Self::now_secs(),
            );
            prefs_dirty = true;
        }
        if !self.prefs.open.contains(&api.id) && !self.prefs.pinned.contains(&api.id) {
            self.prefs.open.push(api.id.clone());
            prefs_dirty = true;
        }
        self.shown.retain(|shown| shown != &api.id);
        self.shown.push(api.id.clone());
        self.limit_tabs(&api.id, cx);
        if allow_reorder && self.load == Load::Loaded {
            let before = self.prefs.open.clone();
            self.reorder_tabs(Self::now_secs());
            if self.prefs.open != before {
                prefs_dirty = true;
            }
        }
        if prefs_dirty {
            self.save_prefs(cx);
        }
        // A request that has not been read yet is a stub. The editor opens
        // once the document arrives, not in this same turn.
        if !self.is_scratch(&api.id) && !self.loaded.contains_key(&api.id) {
            if current.as_ref() == Some(&api.id) && self.api.is_some() {
                return;
            }
            self.fetch_body(api.id.clone(), cx);
            self.note_presence_change(cx);
            return;
        }
        if current.as_ref() != Some(&api.id) {
            // Leaving a tab saves pending edits and parks cached bodies when
            // not open in an apart window.
            if let Some(left) = &self.api {
                let left_apart = current.as_ref().is_some_and(|id| self.is_apart(id));
                left.update(cx, |left, cx| {
                    left.save_now(cx);
                    if !left_apart {
                        left.park();
                    }
                });
            }
            let state = self.ensure_kept(&api, cx);
            state.update(cx, |state, cx| state.unpark(cx));
            self.api = Some(state);
        }
        if let Some(tab) = Self::take_opening_tab_for(&self.collection.id, &api.id, cx) {
            self.prefs.set_tab(&api.id, &api.request, tab);
            if tab == RequestTab::Comments {
                self.bump_comments_epoch();
            }
            self.save_prefs(cx);
            cx.notify();
        }
        self.note_presence_change(cx);
    }

    fn take_opening_tab_for(
        collection: &cyberapi_core::CollectionId,
        api: &ItemId,
        cx: &mut Context<Self>,
    ) -> Option<RequestTab> {
        let app = cx.try_global::<super::AppStore>()?.state().clone();
        if !app.read(cx).has_opening_tab(collection, api) {
            return None;
        }
        app.update(cx, |app, _| app.take_opening_tab(collection, api))
    }

    pub(super) fn ensure_kept(&mut self, api: &ApiSetting, cx: &mut Context<Self>) -> Entity<ApiState> {
        if let Some(kept) = self.kept.get(&api.id) {
            return kept.clone();
        }
        let (sender, workspace) = (self.sender.clone(), cx.entity().downgrade());
        let editable = self.editable();
        let scratch = self.is_scratch(&api.id);
        let saves = self.saves.clone();
        let state = cx.new(|cx| ApiState::new(sender, workspace, api, editable, scratch, saves, cx));
        self.kept.insert(api.id.clone(), state.clone());
        state
    }

    /// An open tab's id still names an API, or a scratch request.
    pub(super) fn tab_lives(&self, id: &ItemId) -> bool {
        Self::id_lives(&self.data.apis, &self.prefs.scratches, id)
    }

    pub(super) fn is_scratch(&self, id: &ItemId) -> bool {
        self.prefs.scratches.iter().any(|scratch| &scratch.id == id)
    }

    /// The API `id` as a record: a tree API, or a scratch request worn as
    /// one so the editor can open it.
    pub(super) fn api_setting(&self, id: &ItemId) -> Option<ApiSetting> {
        if let Some(api) = self.data.apis.iter().find(|api| &api.id == id) {
            return Some(api.clone());
        }
        let scratch = self.prefs.scratches.iter().find(|scratch| &scratch.id == id)?;
        Some(ApiSetting {
            id: scratch.id.clone(),
            collection: self.collection.id.clone(),
            name: scratch.name.clone(),
            request: scratch.request.clone(),
            ..Default::default()
        })
    }

    /// The API in the editor as a record: a tree API, or a scratch request
    /// worn as one so the editor can open it.
    pub(super) fn opened_setting(&self) -> Option<ApiSetting> {
        let id = self.opened()?;
        self.api_setting(id)
    }

    /// F1: past `MAX_TABS`, the lowest-Frecency unprotected tab closes — never
    /// `opened`, one whose request is on its way, or one in an apart window.
    pub(super) fn limit_tabs(&mut self, opened: &ItemId, cx: &mut Context<Self>) {
        let now = Self::now_secs();
        while self.prefs.open.len() > MAX_TABS {
            let sending = |id: &ItemId| {
                self.kept
                    .get(id)
                    .is_some_and(|api| api.read(cx).sending_since().is_some())
            };
            let shown = &self.shown;
            let open = &self.prefs.open;
            let recency_rank = |id: &ItemId| {
                shown.iter().position(|shown| shown == id).map_or_else(
                    || open.iter().position(|open| open == id).unwrap_or(0),
                    |pos| pos + MAX_TABS,
                )
            };
            let protected = |id: &ItemId| id == opened || sending(id) || self.apart.contains(id);
            let Some(oldest) =
                tab_order::pick_eviction(&self.prefs.open, &self.prefs.tab_usage, now, protected, recency_rank)
                    .cloned()
            else {
                return;
            };
            self.forget_tab(&oldest, cx);
            self.save_prefs(cx);
        }
    }

    /// F1: the tab and its editor gone. A project's API saves what it still
    /// held and retains its usage history; a scratch request is dropped with
    /// the tab.
    pub(super) fn forget_tab(&mut self, id: &ItemId, cx: &mut Context<Self>) {
        let scratch = self.is_scratch(id);
        self.apart.remove(id);
        self.prefs.open.retain(|open| open != id);
        self.shown.retain(|shown| shown != id);
        self.prefs.scratches.retain(|scratch| &scratch.id != id);
        if scratch {
            self.prefs.tab_usage.remove(id);
        }
        if let Some(api) = self.kept.remove(id) {
            // A scratch's release would write it back. Closing drops it.
            if scratch {
                api.update(cx, |api, _| api.forget_unsaved());
            }
        }
    }

    /// An open tab's editor made again from the API as kept: its edits not
    /// saved yet are given up.
    pub(super) fn start_again(&mut self, id: &ItemId, cx: &mut Context<Self>) {
        self.apart.remove(id);
        if let Some(api) = self.kept.remove(id) {
            api.update(cx, |api, _| api.forget_unsaved());
        }
        if self.api.as_ref().is_some_and(|api| api.read(cx).api() == id) {
            self.api = None;
        }
    }

    /// F1: the open tabs, in order, that still exist and are not pinned. A
    /// scratch request is one of them and is not in the tree.
    pub fn tabs(&self) -> Vec<OpenTab> {
        self.prefs
            .open
            .iter()
            .filter(|id| !self.prefs.pinned.contains(id))
            .filter_map(|id| {
                if let Some(api) = self.data.apis.iter().find(|api| &api.id == id) {
                    let mut folders = Vec::new();
                    let mut parent = self.tree.get(id).and_then(|node| node.parent()).cloned();
                    while let Some(folder) = parent {
                        let node = self.tree.get(&folder);
                        if let Some(node) = node {
                            folders.push(node.name());
                        }
                        parent = node.and_then(|node| node.parent()).cloned();
                    }
                    folders.reverse();
                    let (_, path) = cyberapi_core::model::split_env_prefix(&api.request.uri);
                    return Some(OpenTab {
                        id: id.clone(),
                        method: api.request.method,
                        status: api.request.status,
                        name: api.name.clone(),
                        folders: folders.join(" / "),
                        path: path.trim().to_string(),
                        scratch: false,
                    });
                }
                self.prefs
                    .scratches
                    .iter()
                    .find(|scratch| &scratch.id == id)
                    .map(|scratch| {
                        let (_, path) = cyberapi_core::model::split_env_prefix(&scratch.request.uri);
                        OpenTab {
                            id: id.clone(),
                            method: scratch.request.method,
                            status: scratch.request.status,
                            name: scratch.name.clone(),
                            folders: String::new(),
                            path: path.trim().to_string(),
                            scratch: true,
                        }
                    })
            })
            .collect()
    }

    /// F1: the scratch request `id`, when it is one.
    pub fn scratch(&self, id: &ItemId) -> Option<&Scratch> {
        self.prefs.scratches.iter().find(|scratch| &scratch.id == id)
    }

    /// F1: whether `id`'s tab has a request on its way.
    pub fn tab_sending(&self, id: &ItemId, cx: &gpui_kit::App) -> bool {
        self.kept
            .get(id)
            .is_some_and(|api| api.read(cx).sending_since().is_some())
    }

    /// F1: `id`'s tab closed. Closing the one opened opens the one after
    /// it, else the one before; with none left, nothing is.
    /// F7: the open tab or pin `id` in a window of its own, its editor that
    /// window's alone — two editors of one request would each write back
    /// what they hold. The view opens the window (`Parted`).
    pub fn part(&mut self, id: &ItemId, cx: &mut Context<Self>) {
        if !self.prefs.open.contains(id) && !self.prefs.pinned.contains(id) {
            return;
        }
        if !self.kept.contains_key(id) {
            if !self.is_scratch(id) && !self.loaded.contains_key(id) {
                let id = id.clone();
                self.with_bodies(vec![id.clone()], Box::new(move |this, cx| this.part(&id, cx)), cx);
                return;
            }
            let Some(api) = self.api_setting(id) else {
                return;
            };
            self.ensure_kept(&api, cx);
        }
        self.apart.insert(id.clone());
        if let Some(kept) = self.kept.get(id).cloned() {
            kept.update(cx, |state, cx| state.unpark(cx));
        }
        cx.emit(WorkspaceEvent::Parted(id.clone()));
        cx.notify();
    }

    /// F7: `id`'s window closed: its tab is edited here again.
    pub fn join(&mut self, id: &ItemId, cx: &mut Context<Self>) {
        if self.apart.remove(id) {
            if self.opened() != Some(id)
                && let Some(kept) = self.kept.get(id).cloned()
            {
                kept.update(cx, |state, _| state.park());
            }
            cx.notify();
        }
    }

    /// F7: whether the open tab or pin `id` is in a window of its own.
    pub fn is_apart(&self, id: &ItemId) -> bool {
        self.apart.contains(id) && (self.prefs.open.contains(id) || self.prefs.pinned.contains(id))
    }

    /// F7: the editor state of the open tab `id`, once it has been shown.
    pub fn kept_api(&self, id: &ItemId) -> Option<&Entity<ApiState>> {
        self.kept.get(id)
    }

    pub fn close_tab(&mut self, id: &ItemId, cx: &mut Context<Self>) {
        let Some(at) = self.prefs.open.iter().position(|open| open == id) else {
            if self.pin_open.as_ref() == Some(id) {
                self.pin_open = None;
                if self.prefs.selected.is_none() {
                    self.prefs.selected = self.prefs.open.last().cloned();
                }
                self.sync_api(cx);
                self.save_prefs(cx);
                cx.notify();
            } else if self.prefs.selected.as_ref() == Some(id) && self.prefs.pinned.contains(id) {
                self.prefs.selected = self.prefs.open.last().cloned();
                self.sync_api(cx);
                self.save_prefs(cx);
                cx.notify();
            }
            return;
        };
        let opened = self.opened() == Some(id);
        let next = self.tab_beside(at, &|other| other == id);
        self.forget_tab(id, cx);
        if opened {
            self.pin_open = None;
            self.api = None;
            self.prefs.selected = next;
        } else if self.prefs.selected.as_ref() == Some(id) {
            self.prefs.selected = next;
        }
        self.sync_api(cx);
        self.save_prefs(cx);
        cx.notify();
    }

    /// F1: the tab after the one at `at`, else the one before it, of those
    /// not `going`.
    pub(super) fn tab_beside(&self, at: usize, going: &dyn Fn(&ItemId) -> bool) -> Option<ItemId> {
        let open = &self.prefs.open;
        open.iter()
            .skip(at + 1)
            .chain(open.iter().take(at).rev())
            .find(|id| !going(id))
            .cloned()
    }

    /// F1: every tab closed but `id`'s, which is opened.
    pub fn close_other_tabs(&mut self, id: &ItemId, cx: &mut Context<Self>) {
        let others: Vec<ItemId> = self.prefs.open.iter().filter(|open| *open != id).cloned().collect();
        for other in &others {
            self.forget_tab(other, cx);
        }
        if self.opened() != Some(id) {
            self.select(id, cx);
        }
        self.save_prefs(cx);
        cx.notify();
    }

    /// F1: closes every tab to the right of `id`, activating `id` if the active
    /// tab was closed. Usage history is preserved.
    pub fn close_right_tabs(&mut self, id: &ItemId, cx: &mut Context<Self>) {
        let Some(at) = self.prefs.open.iter().position(|open| open == id) else {
            return;
        };
        if at + 1 >= self.prefs.open.len() {
            return;
        }
        let trailing: Vec<ItemId> = self.prefs.open[at + 1..].to_vec();
        let opened_closed = self.opened().is_some_and(|opened| trailing.contains(opened));
        for other in &trailing {
            self.forget_tab(other, cx);
        }
        if opened_closed || self.prefs.selected.as_ref().is_some_and(|sel| trailing.contains(sel)) {
            if opened_closed {
                self.pin_open = None;
                self.api = None;
            }
            self.prefs.selected = Some(id.clone());
            self.sync_api(cx);
        }
        self.save_prefs(cx);
        cx.notify();
    }

    /// F1: every tab closed; nothing is open.
    pub fn close_all_tabs(&mut self, cx: &mut Context<Self>) {
        for id in self.prefs.open.clone() {
            self.forget_tab(&id, cx);
        }
        self.pin_open = None;
        self.prefs.selected = None;
        self.sync_api(cx);
        self.save_prefs(cx);
        cx.notify();
    }

    /// F1: the tab `by` places after the opened one (before it, below
    /// zero), round the ends, switching in place without reordering tabs.
    pub fn step_tab(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = self.prefs.open.len() as isize;
        if count == 0 {
            return;
        }
        let next = match self
            .opened()
            .and_then(|opened| self.prefs.open.iter().position(|open| open == opened))
        {
            Some(_) if count < 2 => return,
            Some(at) => (at as isize + by).rem_euclid(count) as usize,
            None => {
                if by >= 0 {
                    0
                } else {
                    (count - 1) as usize
                }
            }
        };
        let id = self.prefs.open[next].clone();
        self.select_tab(&id, cx);
    }

    /// An API's request was saved: the tree's copy follows (its method label).
    pub fn api_saved(&mut self, setting: ApiSetting, cx: &mut Context<Self>) {
        if !self.data.apis.iter().any(|api| api.id == setting.id) {
            return;
        }
        self.mark_loaded(&setting);
        if let Some(api) = self.data.apis.iter_mut().find(|api| api.id == setting.id) {
            *api = setting;
        }
        self.build_tree();
        cx.notify();
    }
}
