//! Item deletion/transfer with undo snapshots, live editor flush, and find-and-replace.

use super::{WorkspaceEvent, WorkspaceState};
use crate::states::{AppStore, run_serial};
use cyberapi_core::ItemId;
use cyberapi_core::access::CollectionRole;
use cyberapi_core::import::ImportItem;
use cyberapi_core::model::{ApiSetting, Collection, VariableCategory};
use cyberapi_core::sync::{self, OutlineAt, ProjectConfig};
use cyberapi_core::tree::TreeData;
use cyberapi_core::undo;
use cyberapi_store::{StoreError, StoreFuture};
use gpui_kit::Context;
use std::collections::HashSet;
use tracing::warn;

/// F6: a delete that can be undone, and what of the reader's own state of
/// the tree it took: the pins and the open folders among what went.
pub(super) struct Undo {
    /// Which delete it is: the view's notice undoes this one only.
    pub(super) count: u64,
    pub(super) deleted: undo::Deleted,
    pub(super) pinned: Vec<ItemId>,
    pub(super) expanded: Vec<ItemId>,
    /// What of it was the reader's own (server-sync §3.4), to be again.
    pub(super) local: Vec<ItemId>,
}

impl WorkspaceState {
    /// F3.6. The view asks first. What was removed leaves the reader's state
    /// too: selection, pins, open folders.
    pub fn delete(&mut self, id: ItemId, cx: &mut Context<Self>) {
        if !self.can_delete_item(&id) {
            if self.editable() {
                cx.emit(WorkspaceEvent::Failed(StoreError::Forbidden {
                    needed: CollectionRole::Manager,
                }));
            }
            return;
        }
        self.delete_told(id, true, cx);
    }

    /// Deletes `id`; `told`: the reader is told, and offered to undo it.
    pub(super) fn delete_told(&mut self, id: ItemId, told: bool, cx: &mut Context<Self>) {
        if !self.can_delete_item(&id) {
            return;
        }
        // The undo snapshot is this tree. A stub would put an empty request back.
        let ids = self.apis_in(Some(&id));
        if !self.bodies_present(&ids) {
            self.with_bodies(ids, Box::new(move |this, cx| this.delete_told(id, told, cx)), cx);
            return;
        }
        // F6: what goes, kept to be put back.
        let deleted = undo::deleted(&self.data, &id).filter(|_| told);
        // BUG-3: the delete drops the marks of the reader's own items in it.
        let local: Vec<ItemId> = match (&deleted, &self.copy) {
            (Some(deleted), Some(copy)) => copy
                .copy
                .local_items()
                .roots
                .into_iter()
                .filter(|root| deleted.holds(root))
                .collect(),
            _ => Vec::new(),
        };
        let call = self.sender.storage.tree().delete(self.collection.id.clone(), id);
        run_serial(cx, &self.gate, call, move |this, result, cx| match result {
            Ok(removal) => {
                let gone = |id: &ItemId| removal.folders.contains(id) || removal.apis.contains(id);
                if let Some(deleted) = deleted {
                    this.deletes += 1;
                    let count = this.deletes;
                    let (name, apis) = (deleted.name.clone(), deleted.apis.len());
                    this.undo = Some(Undo {
                        count,
                        pinned: this.prefs.pinned.iter().filter(|id| gone(id)).cloned().collect(),
                        expanded: this.prefs.expanded.iter().filter(|id| gone(id)).cloned().collect(),
                        deleted,
                        local,
                    });
                    cx.emit(WorkspaceEvent::Deleted { name, apis, count });
                }
                // F1: the open tab beside the opened API takes its place.
                let beside = this
                    .opened()
                    .filter(|opened| gone(opened))
                    .and_then(|opened| this.prefs.open.iter().position(|open| open == opened))
                    .and_then(|at| this.tab_beside(at, &gone));
                this.data.apply_removal(&removal);
                this.build_tree();
                if this.prefs.selected.as_ref().is_some_and(gone) || beside.is_some() {
                    this.prefs.selected = beside.or_else(|| this.prefs.open.iter().rev().find(|id| !gone(id)).cloned());
                }
                if this.pin_open.as_ref().is_some_and(gone) {
                    this.pin_open = None;
                }
                this.apart.retain(|id| !gone(id));
                this.prefs.pinned.retain(|id| !gone(id));
                this.prefs.expanded.retain(|id| !gone(id));
                this.prune_deleted_extractions(gone, cx);
                this.sync_api(cx);
                this.save_prefs(cx);
                cx.notify();
            }
            Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
        });
    }

    /// F5: `id` copied into project `target` — at its top level, or into
    /// its `folder` — with new ids, then, `moving`, deleted here. Written
    /// into the app's store: on the desktop a server project's copy is
    /// there, and is marked unsynced; a page writes to the server. The
    /// history does not go with it.
    pub fn transfer(
        &mut self,
        id: ItemId,
        target: Collection,
        folder: Option<ItemId>,
        moving: bool,
        cx: &mut Context<Self>,
    ) {
        if (moving && !self.can_delete_item(&id)) || target.id == self.collection.id {
            if moving && self.editable() && target.id != self.collection.id {
                cx.emit(WorkspaceEvent::Failed(StoreError::Forbidden {
                    needed: CollectionRole::Manager,
                }));
            }
            return;
        }
        let ids = self.apis_in(Some(&id));
        if !self.bodies_present(&ids) {
            self.with_bodies(
                ids,
                Box::new(move |this, cx| this.transfer(id, target, folder, moving, cx)),
                cx,
            );
            return;
        }
        let Some(item) = cyberapi_core::transfer::item(&self.data, &id) else {
            return;
        };
        let name = match &item {
            ImportItem::Api { name, .. } | ImportItem::Folder { name, .. } => name.clone(),
        };
        let read = cyberapi_core::transfer::read_variables(&item);
        let store = AppStore::global(cx);
        let storage = store.storage().clone();
        let server = store.server().cloned();
        // The account's copy, as the server state knows; its base as the
        // copy store has it now — a sync in a workspace moves it on without
        // telling the server state (BUG-23).
        let copies = server.as_ref().and_then(|server| {
            let server = server.read(cx);
            server.mine(&target.id)?;
            server.copies().cloned()
        });
        let to = target.id.clone();
        let call: StoreFuture<(Vec<String>, Option<sync::CopyBinding>)> = Box::pin(async move {
            storage.tree().import(to.clone(), folder, vec![item]).await?;
            let mut unsynced = None;
            if let Some(copies) = copies {
                let bound = copies
                    .copies()
                    .await?
                    .into_iter()
                    .find(|binding| binding.collection == to);
                if let Some(binding) = bound {
                    let binding = sync::CopyBinding {
                        unsynced: true,
                        ..binding
                    };
                    copies.bind(binding.clone()).await?;
                    unsynced = Some(binding);
                }
            }
            // What they read and the project lacks, when that can be told:
            // the copy is made either way.
            let mut names = Vec::new();
            for category in [VariableCategory::Environment, VariableCategory::Custom] {
                match storage.variables().list(to.clone(), category).await {
                    Ok(variables) => names.extend(variables.into_iter().map(|variable| variable.name)),
                    Err(error) => {
                        warn!(%error, "the variables of a project copied into were not read");
                        return Ok((Vec::new(), unsynced));
                    }
                }
            }
            Ok((cyberapi_core::transfer::missing(&read, &names), unsynced))
        });
        run_serial(cx, &self.gate, call, move |this, result, cx| match result {
            Ok((missing, unsynced)) => {
                if let (Some(server), Some(binding)) = (&server, unsynced) {
                    server.update(cx, |server, cx| server.note_bound(vec![binding], cx));
                }
                if moving {
                    this.delete_told(id.clone(), false, cx);
                }
                cx.emit(WorkspaceEvent::Transferred {
                    name,
                    project: target.name.clone(),
                    moved: moving,
                    missing,
                });
            }
            Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
        });
    }

    /// F6: delete `count` undone: what it took put back as it was, into the
    /// project as it is now, written whole (`undo::put_back`). Only while
    /// it is the last delete, and not after [`Self::forget_undo`].
    pub fn undo_delete(&mut self, count: u64, cx: &mut Context<Self>) {
        if self.undo.as_ref().is_none_or(|undo| undo.count != count) || !self.editable() {
            return;
        }
        let Some(undo) = self.undo.take() else { return };
        // A page puts the snapshot back into its working copy. Replacing
        // through the copy would mark it unsynced and record nothing, and
        // holding the project would drop the answers it still has.
        if let Some(page) = self.copy.as_ref().filter(|copy| copy.copy.is_page()) {
            let copy = page.copy.clone();
            let deleted = undo.deleted.clone();
            let restoring = deleted.clone();
            let local = undo.local.clone();
            let call: StoreFuture<ProjectConfig> = Box::pin(async move {
                let config = copy.restore_deleted(&restoring).await?;
                if !local.is_empty() {
                    copy.put_back_local(local).await?;
                }
                Ok(config)
            });
            run_serial(cx, &self.gate, call, move |this, result, cx| match result {
                Ok(config) => {
                    for id in undo.pinned.iter().chain(&undo.expanded) {
                        let list = if undo.pinned.contains(id) {
                            &mut this.prefs.pinned
                        } else {
                            &mut this.prefs.expanded
                        };
                        if !list.contains(id) {
                            list.push(id.clone());
                        }
                    }
                    let mut bodies = this.copy.as_ref().map(|copy| copy.copy.body_ids()).unwrap_or_default();
                    for api in &deleted.apis {
                        bodies.insert(api.id.clone());
                    }
                    this.install_config(config, &bodies, false, cx);
                    this.save_prefs(cx);
                    cx.notify();
                }
                Err(error) => {
                    if this.undo.is_none() {
                        let (name, apis, count) = (undo.deleted.name.clone(), undo.deleted.apis.len(), undo.count);
                        this.undo = Some(undo);
                        cx.emit(WorkspaceEvent::Deleted { name, apis, count });
                    }
                    cx.emit(WorkspaceEvent::Failed(error));
                }
            });
            return;
        }
        // What the open APIs hold goes in first: the project is written
        // whole as it is read.
        for api in self.kept.values() {
            api.update(cx, |api, cx| api.save_now(cx));
        }
        let storage = self.sender.storage.clone();
        let collection = self.collection.id.clone();
        let deleted = undo.deleted.clone();
        // BUG-3: the reader's own again, or the next sync takes them up.
        let local = self
            .copy
            .as_ref()
            .filter(|_| !undo.local.is_empty())
            .map(|copy| copy.copy.put_back_local(undo.local.clone()));
        let call: StoreFuture<OutlineAt> = Box::pin(async move {
            let tree = storage.tree();
            // An open API's save landing between the read and the write
            // makes the write stale: read again, once (BUG-10).
            let mut tries = 2;
            loop {
                let at = tree.config(collection.clone()).await?;
                let mut config = at.config;
                // All there again — the server's taken, say: nothing to
                // write, and nothing to sync (BUG-24).
                if !undo::put_back(&mut config, &deleted) {
                    break;
                }
                match tree.replace(collection.clone(), config, Some(at.revision)).await {
                    Ok(_) => break,
                    Err(StoreError::Stale { .. }) if tries > 1 => tries -= 1,
                    Err(error) => return Err(error),
                }
            }
            if let Some(local) = local {
                local.await?;
            }
            tree.outline(collection).await
        });
        run_serial(cx, &self.gate, call, move |this, result, cx| match result {
            Ok(at) => {
                for id in undo.pinned.iter().chain(&undo.expanded) {
                    let list = if undo.pinned.contains(id) {
                        &mut this.prefs.pinned
                    } else {
                        &mut this.prefs.expanded
                    };
                    if !list.contains(id) {
                        list.push(id.clone());
                    }
                }
                let config = at.outline.config(&this.collection.id);
                this.install_config(config, &HashSet::new(), false, cx);
                this.save_prefs(cx);
                cx.notify();
            }
            Err(error) => {
                // Not undone: still to be, while no delete came after it,
                // its notice back (BUG-10).
                if this.undo.is_none() {
                    let (name, apis, count) = (undo.deleted.name.clone(), undo.deleted.apis.len(), undo.count);
                    this.undo = Some(undo);
                    cx.emit(WorkspaceEvent::Deleted { name, apis, count });
                }
                cx.emit(WorkspaceEvent::Failed(error));
            }
        });
    }

    /// F6: delete `count` can no longer be undone.
    pub fn forget_undo(&mut self, count: u64) {
        if self.undo.as_ref().is_some_and(|undo| undo.count == count) {
            self.undo = None;
        }
        if self.replace_undo.as_ref().is_some_and(|(c, _)| *c == count) {
            self.replace_undo = None;
        }
        if self.dir_undo.as_ref().is_some_and(|(c, _)| *c == count) {
            self.dir_undo = None;
        }
    }

    /// F15 / BUG-7: asks any mounted `RequestEditor` (main window or apart
    /// window) to flush pending debounced edits into its `ApiState` at once.
    pub fn flush_editors(&mut self, cx: &mut Context<Self>) {
        cx.emit(WorkspaceEvent::FlushEditors);
    }

    /// F15: `TreeData` with any unsaved edits from open tabs folded in, so a
    /// project-wide find-and-replace previews what the editors hold now.
    pub fn tree_data_with_open(&self, cx: &gpui_kit::App) -> TreeData {
        let mut data = self.data.clone();
        for (id, api) in &self.kept {
            let request = api.read(cx).request();
            if let Some(stored) = data.apis.iter_mut().find(|stored| &stored.id == id)
                && &stored.request != request
            {
                stored.request = request.clone();
            }
        }
        data
    }

    /// F15: writes a previewed find-and-replace `plan`, one request at a time,
    /// and keeps its originals so it can be undone.
    pub fn apply_find_replace(&mut self, plan: cyberapi_core::find_replace::ReplacePlan, cx: &mut Context<Self>) {
        if !self.editable() || plan.hits.is_empty() {
            return;
        }
        let ids = self.apis_in(None);
        if !self.bodies_present(&ids) {
            self.with_bodies(ids, Box::new(move |this, cx| this.apply_find_replace(plan, cx)), cx);
            return;
        }
        self.flush_editors(cx);
        self.deletes += 1;
        let count = self.deletes;
        let apis = plan.hits.len();
        let occurrences = plan.total_occurrences;
        let originals = plan.originals();
        let mut updates = plan.updates();
        let touched: Vec<ItemId> = updates.iter().map(|(id, _)| id.clone()).collect();
        // Fold any other open tabs' unsaved edits into the same atomic replace
        // and cancel all pending per-API debounces so they never race with
        // `self.gate` (BUG-7).
        for (id, api) in &self.kept {
            if !touched.contains(id) {
                let request = api.read(cx).request().clone();
                if self
                    .data
                    .apis
                    .iter()
                    .any(|stored| &stored.id == id && stored.request != request)
                {
                    updates.push((id.clone(), request));
                }
            }
            api.update(cx, |api, _| api.forget_unsaved());
        }
        self.replace_undo = Some((count, originals));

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
        run_serial(cx, &self.gate, call, move |this, result, cx| match result {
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
                cx.emit(WorkspaceEvent::Replaced {
                    apis,
                    occurrences,
                    count,
                });
                cx.notify();
            }
            Err(error) => {
                this.replace_undo = None;
                cx.emit(WorkspaceEvent::Failed(error));
            }
        });
    }

    /// F15: undoes batch find-and-replace `count`, putting the original
    /// requests back, one API at a time.
    pub fn undo_replace(&mut self, count: u64, cx: &mut Context<Self>) {
        if self.replace_undo.as_ref().is_none_or(|(c, _)| *c != count) || !self.editable() {
            return;
        }
        let Some((count, originals)) = self.replace_undo.take() else {
            return;
        };
        self.flush_editors(cx);
        let touched: Vec<ItemId> = originals.iter().map(|(id, _)| id.clone()).collect();
        let mut updates = originals.clone();
        for (id, api) in &self.kept {
            if !touched.contains(id) {
                let request = api.read(cx).request().clone();
                if self
                    .data
                    .apis
                    .iter()
                    .any(|stored| &stored.id == id && stored.request != request)
                {
                    updates.push((id.clone(), request));
                }
            }
            api.update(cx, |api, _| api.forget_unsaved());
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
        run_serial(cx, &self.gate, call, move |this, result, cx| match result {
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
                cx.notify();
            }
            Err(error) => {
                if this.replace_undo.is_none() {
                    this.replace_undo = Some((count, originals));
                }
                cx.emit(WorkspaceEvent::Failed(error));
            }
        });
    }
}
