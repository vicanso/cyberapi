//! Tree keyword filtering, selection, pinning, scratches, and CRUD tree operations.

use super::{WorkspaceEvent, WorkspaceState, scratch_id};
use crate::states::run_serial;
use cyberapi_core::ItemId;
use cyberapi_core::access::CollectionRole;
use cyberapi_core::import::ImportItem;
use cyberapi_core::model::{ApiStatus, Folder, FolderSettings, HttpRequest, ProjectSettings, normalize_tags};
use cyberapi_core::prefs::Scratch;
use cyberapi_core::search::ApiFilter;
use cyberapi_core::tab_order;
use cyberapi_core::tree::Placement;
use cyberapi_store::StoreError;
use gpui_kit::Context;

impl WorkspaceState {
    /// F3.2.
    pub fn set_keyword(&mut self, keyword: String, cx: &mut Context<Self>) {
        if self.keyword != keyword {
            self.keyword = keyword;
            cx.notify();
        }
    }

    pub fn filter(&self) -> &ApiFilter {
        &self.filter
    }

    pub fn set_filter(&mut self, filter: ApiFilter, cx: &mut Context<Self>) {
        if self.filter != filter {
            self.filter = filter;
            cx.notify();
        }
    }

    pub fn set_status_filter(&mut self, status: Option<ApiStatus>, cx: &mut Context<Self>) {
        if self.filter.status != status {
            self.filter.status = status;
            cx.notify();
        }
    }

    pub fn set_tag_filter(&mut self, tag: Option<String>, cx: &mut Context<Self>) {
        let next = tag.and_then(|raw| normalize_tags([raw]).into_iter().next());
        if self.filter.tag != next {
            self.filter.tag = next;
            cx.notify();
        }
    }

    pub fn clear_filter(&mut self, cx: &mut Context<Self>) {
        if !self.filter.is_empty() {
            self.filter = ApiFilter::default();
            cx.notify();
        }
    }

    pub fn has_status_or_tags(&self) -> bool {
        !self.filter.is_empty()
            || self
                .data
                .apis
                .iter()
                .any(|api| !api.request.status.is_none() || !api.request.tags.is_empty())
    }

    pub fn project_tags(&self) -> Vec<String> {
        let mut tags = normalize_tags(
            self.data
                .apis
                .iter()
                .flat_map(|api| api.request.tags.iter().cloned())
                .chain(
                    self.prefs
                        .scratches
                        .iter()
                        .flat_map(|scratch| scratch.request.tags.iter().cloned()),
                ),
        );
        tags.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b)));
        tags
    }

    pub fn api_meta_changed(&mut self, id: &ItemId, status: ApiStatus, tags: Vec<String>, cx: &mut Context<Self>) {
        let mut updated = false;
        if let Some(api) = self.data.apis.iter_mut().find(|api| &api.id == id)
            && (api.request.status != status || api.request.tags != tags)
        {
            api.request.status = status;
            api.request.tags = tags;
            updated = true;
        }
        if updated {
            self.build_tree();
            cx.notify();
        }
    }

    /// F3.3.
    pub fn toggle_folder(&mut self, id: &ItemId, cx: &mut Context<Self>) {
        if let Some(at) = self.prefs.expanded.iter().position(|open| open == id) {
            self.prefs.expanded.remove(at);
        } else {
            self.prefs.expanded.push(id.clone());
        }
        self.save_prefs(cx);
        cx.notify();
    }

    /// F3.3: "collapse all" closes every folder of the project.
    pub fn collapse_all(&mut self, cx: &mut Context<Self>) {
        if !self.prefs.expanded.is_empty() {
            self.prefs.expanded.clear();
            self.save_prefs(cx);
            cx.notify();
        }
    }

    /// F3.8: an API is selected, and opened in the editor over any pin; a
    /// folder is opened or closed instead. The folders it sits in open, so
    /// its row shows. Reorders tabs with Stable Top-5 Frecency.
    pub fn select(&mut self, id: &ItemId, cx: &mut Context<Self>) {
        self.select_with(id, true, cx);
    }

    /// F1: selects an open tab in place, updating usage history without
    /// reshuffling tabs underneath the cursor.
    pub fn select_tab(&mut self, id: &ItemId, cx: &mut Context<Self>) {
        self.select_with(id, false, cx);
    }

    pub(super) fn select_with(&mut self, id: &ItemId, allow_reorder: bool, cx: &mut Context<Self>) {
        // Close the pin before the `||`. When the tree row changes, the
        // left side is already true and a `take` on the right never runs:
        // the row looks selected while the editor keeps the pin, until the
        // same row is chosen again.
        let closed_pin = self.pin_open.take();
        let mut changed = self.prefs.selected.as_ref() != Some(id) || closed_pin.is_some();
        self.prefs.selected = Some(id.clone());
        let mut parent = self.tree.get(id).and_then(|node| node.parent()).cloned();
        while let Some(folder) = parent {
            parent = self.tree.get(&folder).and_then(|node| node.parent()).cloned();
            if !self.prefs.expanded.contains(&folder) {
                self.prefs.expanded.push(folder);
                changed = true;
            }
        }
        if changed {
            self.sync_api_with(true, allow_reorder, cx);
            self.save_prefs(cx);
            cx.notify();
        }
    }

    /// F12.2: a pin's API in the editor, and the tree's row follows it (#92).
    /// The strong highlight, and rename or delete from the tree, are that
    /// API. Its folders open so the row is on screen.
    pub fn open_pin(&mut self, id: &ItemId, cx: &mut Context<Self>) {
        self.select(id, cx);
    }

    /// F12.1 / F12.3. Only this project's APIs, once each. Closing the pin
    /// that is open takes the editor back to the tree's selection.
    pub fn set_pinned(&mut self, id: &ItemId, pinned: bool, cx: &mut Context<Self>) {
        let present = self.prefs.pinned.contains(id);
        if pinned && !present && self.data.apis.iter().any(|api| &api.id == id) {
            self.prefs.pinned.push(id.clone());
            self.prefs.open.retain(|open| open != id);
        } else if !pinned && present {
            self.prefs.pinned.retain(|pin| pin != id);
            if self.pin_open.as_ref() == Some(id) {
                self.pin_open = None;
                if self.prefs.selected.is_none() {
                    self.prefs.selected = Some(id.clone());
                }
            }
            if self.apart.contains(id) && !self.prefs.open.contains(id) {
                self.prefs.open.push(id.clone());
            }
            self.sync_api(cx);
        } else {
            return;
        }
        self.save_prefs(cx);
        cx.notify();
    }

    /// F1: moves an open tab before or after `target`, keeping its Top-5 slot when promoted.
    pub fn move_tab(&mut self, dragged: &ItemId, target: &ItemId, after: bool, cx: &mut Context<Self>) {
        if !tab_order::move_item(&mut self.prefs.open, dragged, target, after) {
            return;
        }
        let now = Self::now_secs();
        if self
            .prefs
            .open
            .iter()
            .take(tab_order::TOP_STABLE)
            .any(|id| id == dragged)
        {
            tab_order::promote_to_top(&mut self.prefs.tab_usage, &self.prefs.open, dragged, now);
        }
        self.save_prefs(cx);
        cx.notify();
    }

    /// F12: moves a pinned tab before or after `target` within this project's pin bar.
    pub fn move_pin(&mut self, dragged: &ItemId, target: &ItemId, after: bool, cx: &mut Context<Self>) {
        if !tab_order::move_item(&mut self.prefs.pinned, dragged, target, after) {
            return;
        }
        self.save_prefs(cx);
        cx.notify();
    }

    /// F1: a scratch request, not in the tree, opened as a tab. It uses this
    /// project's variables and environment. A viewer may make one: it is
    /// theirs, not the project's. `name` is what the tab shows.
    pub fn new_scratch(&mut self, name: String, cx: &mut Context<Self>) {
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        let scratch = Scratch {
            id: scratch_id(),
            name,
            request: HttpRequest::default(),
        };
        let id = scratch.id.clone();
        self.prefs.scratches.push(scratch);
        self.select(&id, cx);
    }

    /// F1: the editor's request, kept on the scratch. Nothing happens once
    /// the tab was closed: closing drops it, and a late save must not put
    /// it back.
    pub fn keep_scratch(&mut self, id: &ItemId, request: HttpRequest, cx: &mut Context<Self>) {
        let Some(scratch) = self.prefs.scratches.iter_mut().find(|scratch| &scratch.id == id) else {
            return;
        };
        if scratch.request == request {
            return;
        }
        scratch.request = request;
        self.save_prefs(cx);
        cx.notify();
    }

    /// F1: the scratch becomes an API in `parent` (the top level when none).
    /// The editor's request is written before the new API is opened. Only an
    /// editor of the project can; a viewer keeps the scratch.
    pub fn save_scratch_into(&mut self, id: ItemId, parent: Option<ItemId>, cx: &mut Context<Self>) {
        if !self.editable() {
            return;
        }
        let Some(scratch) = self.prefs.scratches.iter().find(|scratch| scratch.id == id).cloned() else {
            return;
        };
        let request = self
            .kept
            .get(&id)
            .map(|api| api.read(cx).request().clone())
            .unwrap_or(scratch.request);
        let call = self
            .sender
            .storage
            .tree()
            .create_api(self.collection.id.clone(), parent.clone(), scratch.name);
        run_serial(cx, &self.gate, call, move |this, result, cx| match result {
            Ok(inserted) => {
                let new_id = inserted.item.id.clone();
                let change = inserted.change;
                let call = this
                    .sender
                    .storage
                    .tree()
                    .save_request(this.collection.id.clone(), new_id.clone(), request);
                run_serial(cx, &this.gate, call, move |this, result, cx| match result {
                    Ok(setting) => {
                        this.mark_loaded(&setting);
                        this.data.apis.push(setting);
                        this.data.apply(&change);
                        this.build_tree();
                        this.open_folder(parent.as_ref());
                        for open in &mut this.prefs.open {
                            if *open == id {
                                *open = new_id.clone();
                            }
                        }
                        for shown in &mut this.shown {
                            if *shown == id {
                                *shown = new_id.clone();
                            }
                        }
                        if this.prefs.selected.as_ref() == Some(&id) {
                            this.prefs.selected = Some(new_id.clone());
                        }
                        if let Some(usage) = this.prefs.tab_usage.remove(&id) {
                            this.prefs.tab_usage.insert(new_id.clone(), usage);
                        }
                        this.prefs.scratches.retain(|scratch| scratch.id != id);
                        if let Some(old) = this.kept.remove(&id) {
                            old.update(cx, |api, _| api.forget_unsaved());
                        }
                        if this.api.as_ref().is_some_and(|api| api.read(cx).api() == &id) {
                            this.api = None;
                        }
                        this.created = Some(new_id);
                        this.pin_open = None;
                        this.sync_api(cx);
                        this.save_prefs(cx);
                        cx.notify();
                    }
                    Err(error) => {
                        // The empty API was written. Take it back; the scratch stays.
                        let created = new_id.clone();
                        let call = this.sender.storage.tree().delete(this.collection.id.clone(), created);
                        run_serial(cx, &this.gate, call, move |_, _, cx| {
                            cx.emit(WorkspaceEvent::Failed(error));
                        });
                    }
                });
            }
            Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
        });
    }

    /// F3.4: a new API is selected, and the folder it went into opens.
    pub fn create_api(&mut self, parent: Option<ItemId>, name: String, cx: &mut Context<Self>) {
        let call = self
            .sender
            .storage
            .tree()
            .create_api(self.collection.id.clone(), parent.clone(), name);
        run_serial(cx, &self.gate, call, move |this, result, cx| match result {
            Ok(inserted) => {
                this.mark_loaded(&inserted.item);
                this.data.apis.push(inserted.item.clone());
                this.data.apply(&inserted.change);
                this.build_tree();
                this.open_folder(parent.as_ref());
                this.created = Some(inserted.item.id.clone());
                this.prefs.selected = Some(inserted.item.id);
                this.pin_open = None;
                this.sync_api_with(true, true, cx);
                this.save_prefs(cx);
                cx.notify();
            }
            Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
        });
    }

    /// Whether `id` is the API just made, asked once by its editor.
    pub fn take_created(&mut self, id: &ItemId) -> bool {
        if self.created.as_ref() == Some(id) {
            self.created = None;
            return true;
        }
        false
    }

    /// F3.4.
    pub fn create_folder(&mut self, parent: Option<ItemId>, name: String, cx: &mut Context<Self>) {
        let call = self
            .sender
            .storage
            .tree()
            .create_folder(self.collection.id.clone(), parent.clone(), name);
        run_serial(cx, &self.gate, call, move |this, result, cx| match result {
            Ok(inserted) => {
                let folder: Folder = inserted.item;
                this.data.folders.push(folder);
                this.data.apply(&inserted.change);
                this.build_tree();
                this.open_folder(parent.as_ref());
                this.save_prefs(cx);
                cx.notify();
            }
            Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
        });
    }

    pub(super) fn open_folder(&mut self, folder: Option<&ItemId>) {
        if let Some(folder) = folder
            && !self.prefs.expanded.contains(folder)
        {
            self.prefs.expanded.push(folder.clone());
        }
    }

    /// F3.5.
    pub fn rename(&mut self, id: ItemId, name: String, cx: &mut Context<Self>) {
        let call = self
            .sender
            .storage
            .tree()
            .rename(self.collection.id.clone(), id.clone(), name.clone());
        run_serial(cx, &self.gate, call, move |this, result, cx| match result {
            Ok(()) => {
                // The store keeps the name trimmed.
                let name = name.trim().to_string();
                if let Some(folder) = this.data.folders.iter_mut().find(|folder| folder.id == id) {
                    folder.name = name;
                } else if let Some(api) = this.data.apis.iter_mut().find(|api| api.id == id) {
                    api.name = name;
                }
                this.build_tree();
                cx.notify();
            }
            Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
        });
    }

    /// #66: what a folder sets for the APIs in it.
    pub fn set_folder_settings(&mut self, id: ItemId, settings: FolderSettings, cx: &mut Context<Self>) {
        let before = self
            .data
            .folders
            .iter_mut()
            .find(|found| found.id == id)
            .map(|found| std::mem::replace(&mut found.settings, settings.clone()));
        if settings.source.is_none()
            && let Some(had) = before.as_ref().and_then(|prev| prev.source.as_deref())
        {
            self.prune_unused_source(had, Some(&id), false, cx);
        }
        self.source_updates_cache.borrow_mut().clear();
        cx.notify();
        let call =
            self.sender
                .storage
                .tree()
                .set_folder_settings(self.collection.id.clone(), id.clone(), settings.clone());
        run_serial(cx, &self.gate, call, move |this, result, cx| match result {
            Ok(folder) => {
                if let Some(found) = this.data.folders.iter_mut().find(|found| found.id == folder.id) {
                    *found = folder;
                }
                this.source_updates_cache.borrow_mut().clear();
                cx.notify();
            }
            Err(error) => {
                if let Some(before) = before
                    && let Some(found) = this.data.folders.iter_mut().find(|found| found.id == id)
                    && found.settings == settings
                {
                    found.settings = before;
                    this.source_updates_cache.borrow_mut().clear();
                    cx.notify();
                }
                cx.emit(WorkspaceEvent::Failed(error));
            }
        });
    }

    /// #66: what the project sets for its APIs.
    pub fn set_project_settings(&mut self, settings: ProjectSettings, cx: &mut Context<Self>) {
        if self.copy.is_some()
            && !self.collection.role.can_manage()
            && (settings.restrict_delete_to_managers != self.data.settings.restrict_delete_to_managers
                || settings.require_review_for_editors != self.data.settings.require_review_for_editors)
        {
            cx.emit(WorkspaceEvent::Failed(StoreError::Forbidden {
                needed: CollectionRole::Manager,
            }));
            return;
        }
        let call = self
            .sender
            .storage
            .tree()
            .set_project_settings(self.collection.id.clone(), settings.clone());
        // Held at once: a change made before this one is written starts
        // from it, not from what it replaces (BUG-19).
        let before = std::mem::replace(&mut self.data.settings, settings.clone());
        self.source_updates_cache.borrow_mut().clear();
        cx.notify();
        run_serial(cx, &self.gate, call, move |this, result, cx| {
            if let Err(error) = result {
                // Not written: as it was, unless another change came since.
                if this.data.settings == settings {
                    this.data.settings = before;
                    this.source_updates_cache.borrow_mut().clear();
                    cx.notify();
                }
                cx.emit(WorkspaceEvent::Failed(error));
            }
        });
    }

    /// F3.7. The server's items stay out of the reader's own folders
    /// (server-sync §3.4), where a sync would leave them out.
    pub fn move_item(&mut self, id: ItemId, to: Placement, cx: &mut Context<Self>) {
        if let Some(copy) = &self.copy {
            if !copy
                .copy
                .local_items()
                .may_move(&self.data.folders, &id, to.parent.as_ref())
            {
                return cx.emit(WorkspaceEvent::NotIntoLocal);
            }
            copy.copy.moving(&self.data.folders, &id, to.parent.as_ref());
        }
        let call = self
            .sender
            .storage
            .tree()
            .move_item(self.collection.id.clone(), id, to.clone());
        run_serial(cx, &self.gate, call, move |this, result, cx| match result {
            Ok(change) => {
                this.data.apply(&change);
                this.build_tree();
                this.open_folder(to.parent.as_ref());
                this.save_prefs(cx);
                cx.notify();
            }
            Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
        });
    }

    /// A copy of the API named `name`, right after it in its folder, and
    /// selected. Its request is the one in the editor, when the API is the
    /// one open — edits not saved yet go too; its history starts empty.
    pub fn duplicate(&mut self, id: &ItemId, name: String, cx: &mut Context<Self>) {
        if !self.loaded.contains_key(id) {
            let (id, name) = (id.clone(), name.clone());
            self.with_bodies(
                vec![id.clone()],
                Box::new(move |this, cx| this.duplicate(&id, name, cx)),
                cx,
            );
            return;
        }
        let Some(stored) = self.data.apis.iter().find(|api| &api.id == id) else {
            return;
        };
        let request = match self.kept.get(id) {
            Some(open) => open.read(cx).request().clone(),
            None => stored.request.clone(),
        };
        let items = vec![ImportItem::Api {
            name,
            request: Box::new(request),
        }];
        let parent = self.tree.get(id).and_then(|node| node.parent()).cloned();
        let before = self.tree.next_sibling(id).cloned();
        let call = self
            .sender
            .storage
            .tree()
            .import(self.collection.id.clone(), parent.clone(), items);
        run_serial(cx, &self.gate, call, move |this, result, cx| match result {
            Ok(imported) => {
                let copy = imported.apis.first().map(|api| api.id.clone());
                for api in &imported.apis {
                    this.mark_loaded(api);
                }
                this.data.apis.extend(imported.apis);
                this.data.apply(&imported.change);
                this.build_tree();
                let Some(copy) = copy else { return };
                // Imported last in the folder: moved up beside the original.
                if before.is_some() {
                    this.move_item(copy.clone(), Placement { parent, before }, cx);
                }
                this.select(&copy, cx);
                cx.notify();
            }
            Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
        });
    }
}
