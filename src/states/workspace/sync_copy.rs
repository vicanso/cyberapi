//! Server working-copy synchronization, polling, conflict resolution, and local-only items.

use super::{WorkspaceEvent, WorkspaceState};
use crate::pacing;
use crate::states::copy::{self, Kept, PushPlan, Pushed, Resume, ServerCopy};
use crate::states::{AppStore, Load, ServerStatus, run_serial, run_store};
use cyberapi_core::ItemId;
use cyberapi_core::model::Collection;
use cyberapi_core::sync::{self, ConfigAt, Moment, OutlineAt, ProjectChanges, ProjectConfig, Step};
use cyberapi_store::{Storage, StoreError, StoreFuture};
use gpui_kit::{AppContext as _, Context, Task};
use std::collections::HashSet;
use std::time::Duration;
use tracing::warn;

/// What opening a copy read from the server. A page reads the outline. The
/// desktop still reads the whole configuration into its database, and the
/// workspace then keeps only the outline.
pub(super) enum RemoteProject {
    Config(ConfigAt),
    Outline(OutlineAt),
}

impl RemoteProject {
    pub(super) fn revision(&self) -> u64 {
        match self {
            Self::Config(at) => at.revision,
            Self::Outline(at) => at.revision,
        }
    }

    pub(super) fn outline(&self) -> Option<cyberapi_core::sync::ProjectOutline> {
        match self {
            Self::Outline(at) => Some(at.outline.clone()),
            Self::Config(_) => None,
        }
    }
}

/// What a sync sent, so the copy can be marked from it.
pub(super) enum Sent {
    Replace(Box<ProjectConfig>),
    Merge(ProjectChanges),
}

pub(super) struct PushDone {
    pub(super) pushed: Pushed,
    pub(super) landed: u64,
    /// `sync(true)`: the reader's changes over whatever the server has.
    pub(super) over: bool,
    pub(super) sent: Sent,
}

/// What opening a copy found: what this machine kept, and the server's
/// project — or why not.
pub(super) type Opened = (Option<Kept>, Result<(Collection, RemoteProject), StoreError>);

/// A server project's working copy, as the workspace keeps it.
pub(super) struct CopyState {
    pub(super) copy: ServerCopy,
    /// The server's stores, for what the copy does not answer.
    pub(super) server: Storage,
    /// The server moved on while the copy has unsynced changes.
    pub(super) behind: bool,
    /// The reader was told, this opening, that their changes wait here.
    pub(super) told: bool,
    pub(super) told_not_kept: bool,
    /// A pull, a push or giving changes up on its way.
    pub(super) busy: bool,
    /// Why the server could not be reached, the last it was asked: the
    /// network or the bridge failed. Any answer from it clears this.
    pub(super) unreachable: Option<String>,
    /// How many times in a row it could not be: the poll waits longer
    /// after each (`pacing::retry_after`).
    pub(super) failures: u32,
    /// A push waiting for the writes on their way: over the server's
    /// whatever it has, or only at the copy's base.
    pub(super) push: Option<bool>,
    /// PERF-13: writes a page's draft once the changes pause.
    pub(super) draft: Task<()>,
    pub(super) _news: Task<()>,
}

impl WorkspaceState {
    pub(super) fn poll(every: Duration, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let mut beats = 0u32;
            loop {
                let Ok(wait) = this.update(cx, |this, _| this.poll_wait(every)) else {
                    return;
                };
                cx.background_executor().timer(wait).await;
                beats = beats.wrapping_add(1);
                if pacing::page_hidden() && !beats.is_multiple_of(pacing::HIDDEN_EVERY) {
                    continue;
                }
                let Ok(call) = this.update(cx, |this, _| {
                    // A copy asks its server; the desktop's own projects
                    // are asked here only in tests.
                    let stores = this.copy.as_ref().map_or(&this.sender.storage, |copy| &copy.server);
                    stores.collections().get(this.collection.id.clone())
                }) else {
                    return;
                };
                let result = cx.background_spawn(call).await;
                if this.update(cx, |this, cx| this.revision_read(result, cx)).is_err() {
                    return;
                }
            }
        })
    }

    /// A moved revision means someone changed the project: its tree loads
    /// again, behind any change of this reader's still on its way. Their own
    /// changes move it too, which costs one load.
    pub(super) fn revision_read(&mut self, result: Result<Collection, StoreError>, cx: &mut Context<Self>) {
        self.heard_from_server(result.as_ref().err(), cx);
        let collection = match result {
            Ok(collection) => collection,
            // Asked again next beat.
            Err(error) => return warn!(%error, "the project's revision could not be read"),
        };
        if self.copy.is_some() {
            return self.copy_looked(collection, cx);
        }
        if collection.revision == self.collection.revision {
            return;
        }
        self.collection = collection;
        self.refresh_kept_variables(cx);
        let call = self.sender.storage.tree().outline(self.collection.id.clone());
        run_serial(cx, &self.gate, call, |this, result, cx| match result {
            Ok(at) => {
                let config = at.outline.config(&this.collection.id);
                this.install_config(config, &HashSet::new(), false, cx);
                cx.notify();
            }
            Err(error) => warn!(%error, "the project's tree could not be read again"),
        });
    }

    /// Opening a server project (server-sync §3.1): what this machine kept
    /// of it, and the server's — the project as the reader has it there, and
    /// its content.
    pub(super) fn open_copy(&mut self, cx: &mut Context<Self>) {
        let Some(copy) = &self.copy else { return };
        let page = copy.copy.is_page();
        let (server, id, kept) = (copy.server.clone(), self.collection.id.clone(), copy.copy.kept());
        // A kept copy opens without the server once it has been waited for
        // long enough — at once, the server known to be out of reach — as
        // when the server could not be reached.
        let patience = pacing::COPY_OPEN_WAIT.map(|wait| {
            let unreachable = cx
                .try_global::<AppStore>()
                .and_then(|store| store.server())
                .is_some_and(|server| matches!(server.read(cx).status(), ServerStatus::Unreachable(_)));
            let wait = if unreachable { Duration::ZERO } else { wait };
            (wait, cx.background_executor().timer(wait))
        });
        let call: StoreFuture<Opened> = Box::pin(async move {
            let kept = kept.await?;
            let on_server = Box::pin(async move {
                let found = server.collections().get(id.clone()).await?;
                // A page reads the outline. The desktop still reads the
                // whole configuration into its database: an old bridge has
                // no outline call.
                let project = if page {
                    RemoteProject::Outline(server.tree().outline(id).await?)
                } else {
                    RemoteProject::Config(server.tree().config(id).await?)
                };
                Ok((found, project))
            });
            let on_server = match patience {
                Some((wait, timer)) if kept.is_some() => match futures::future::select(on_server, timer).await {
                    futures::future::Either::Left((answer, _)) => answer,
                    futures::future::Either::Right(_) => Err(StoreError::backend(format!(
                        "the server did not answer within {} s",
                        wait.as_secs()
                    ))),
                },
                _ => on_server.await,
            };
            Ok((kept, on_server))
        });
        run_serial(cx, &self.gate, call, |this, result, cx| match result {
            Ok((kept, on_server)) => this.copy_opened(kept, on_server, cx),
            Err(error) => {
                this.load = Load::Failed(error);
                cx.notify();
            }
        });
    }

    pub(super) fn copy_opened(
        &mut self,
        kept: Option<Kept>,
        on_server: Result<(Collection, RemoteProject), StoreError>,
        cx: &mut Context<Self>,
    ) {
        self.heard_from_server(on_server.as_ref().err(), cx);
        if self._poll.is_none()
            && let Some(every) = self.poll_every
        {
            self._poll = Some(Self::poll(every, cx));
        }
        // The reader's place in it is the server's to say.
        if let Ok((found, _)) = &on_server {
            self.collection.role = found.role;
            self.collection.owner = found.owner.clone();
            self.probe_git_mirror(cx);
        }
        // A viewer changes nothing: no changes kept count for them.
        let editable = self.editable();
        let kept = kept.filter(|kept| editable || !kept.unsynced);
        let collection = self.collection.clone();
        let Some(copy) = self.copy.as_mut() else { return };
        let (kept, fresh) = match (on_server, kept) {
            (Ok((_, project)), Some(kept)) => {
                let step = sync::step(Moment::Look, kept.base, project.revision(), kept.unsynced);
                if step == Step::Pull {
                    return self.take_remote(project, false, cx);
                }
                if kept.unsynced {
                    copy.behind = step == Step::KeepUnsyncedBehind;
                    copy.told = true;
                    cx.emit(WorkspaceEvent::KeptUnsynced { behind: copy.behind });
                }
                let fresh = project.outline();
                (kept, fresh)
            }
            (Ok((_, project)), None) => return self.take_remote(project, false, cx),
            // Not reachable, or not the reader's any more: what this
            // machine kept is worked on, as long as there is that.
            (Err(error), Some(kept)) => {
                copy.told = kept.unsynced;
                cx.emit(WorkspaceEvent::NotPulled(error));
                (kept, None)
            }
            (Err(error), None) => {
                self.load = Load::Failed(error);
                return cx.notify();
            }
        };
        if let Some(draft) = &kept.draft {
            self.collection.name = draft.name.clone();
            self.collection.description = draft.description.clone();
        }
        match copy.copy.resume(collection, kept, fresh) {
            Ok(resume) => {
                if resume == Resume::Behind
                    && let Some(copy) = self.copy.as_mut()
                {
                    copy.behind = true;
                }
                let adopt = self.copy.as_ref().map(|copy| copy.copy.adopt());
                if let Some(adopt) = adopt {
                    run_serial(cx, &self.gate, adopt, |_, result, _| {
                        if let Err(error) = result {
                            warn!(%error, "the reader's own items could not be settled");
                        }
                    });
                }
                self.load_all(cx)
            }
            Err(error) => {
                self.load = Load::Failed(error);
                cx.notify();
            }
        }
    }

    /// The poll of a server project: what [`sync::step`] says about the
    /// copy and the server's revision. The copy's name stays its own.
    pub(super) fn copy_looked(&mut self, collection: Collection, cx: &mut Context<Self>) {
        let (name, description) = (
            std::mem::take(&mut self.collection.name),
            std::mem::take(&mut self.collection.description),
        );
        self.collection = Collection {
            name,
            description,
            ..collection
        };
        let Some(copy) = self.copy.as_mut() else { return };
        let step = copy.copy.look(self.collection.revision);
        self.send_presence(false, cx);
        self.refresh_comment_counts(cx);
        self.refresh_open_review_count(cx);
        let behind = match step {
            Step::Pull => return self.pull(cx),
            Step::KeepUnsyncedBehind => true,
            _ => false,
        };
        if let Some(copy) = self.copy.as_mut()
            && copy.behind != behind
        {
            copy.behind = behind;
            cx.notify();
        }
    }

    /// The server's content replaces a copy with nothing unsynced. A change
    /// the reader made meanwhile, or one still in the editor, keeps the copy
    /// as it is: it is theirs, and the next look tells them the server moved.
    pub(super) fn pull(&mut self, cx: &mut Context<Self>) {
        let id = self.collection.id.clone();
        let Some(copy) = self.copy.as_mut().filter(|copy| !copy.busy) else {
            return;
        };
        copy.busy = true;
        let page = copy.copy.is_page();
        let server = copy.server.clone();
        let call: StoreFuture<RemoteProject> = Box::pin(async move {
            if page {
                Ok(RemoteProject::Outline(server.tree().outline(id).await?))
            } else {
                Ok(RemoteProject::Config(server.tree().config(id).await?))
            }
        });
        run_serial(cx, &self.gate, call, |this, result, cx| {
            if let Some(copy) = this.copy.as_mut() {
                copy.busy = false;
            }
            match result {
                Ok(project) if !this.keeps_changes(cx) => this.take_remote(project, false, cx),
                Ok(_) => {}
                Err(error) => {
                    this.heard_from_server(Some(&error), cx);
                    warn!(%error, "the server's project could not be pulled");
                }
            }
        });
    }

    pub(super) fn keeps_changes(&self, cx: &gpui_kit::App) -> bool {
        self.copy.as_ref().is_some_and(|copy| copy.copy.unsynced())
            || self.kept.values().any(|api| api.read(cx).has_unsaved())
    }

    /// The server's project becomes the copy, level with it. A page takes
    /// the outline. The desktop takes the whole configuration into its
    /// database, and the workspace keeps the outline.
    pub(super) fn take_remote(&mut self, project: RemoteProject, forget: bool, cx: &mut Context<Self>) {
        match project {
            RemoteProject::Outline(at) => self.take_outline(at, forget, cx),
            RemoteProject::Config(at) => self.take_config(at, forget, cx),
        }
    }

    pub(super) fn take_outline(&mut self, at: OutlineAt, forget: bool, cx: &mut Context<Self>) {
        let Some(copy) = self.copy.as_mut() else { return };
        let collection = Collection {
            name: at.outline.name.clone(),
            description: at.outline.description.clone(),
            ..self.collection.clone()
        };
        let call = copy.copy.take_outline(collection, at.outline, at.revision);
        copy.behind = false;
        run_serial(cx, &self.gate, call, move |this, result, cx| match result {
            Ok(config) => {
                let bodies = this.copy.as_ref().map(|copy| copy.copy.body_ids()).unwrap_or_default();
                this.finish_took(config, bodies, forget, cx);
            }
            Err(error) => this.take_failed(error, cx),
        });
    }

    pub(super) fn take_config(&mut self, at: ConfigAt, forget: bool, cx: &mut Context<Self>) {
        let Some(copy) = self.copy.as_mut() else { return };
        let collection = Collection {
            name: at.config.name.clone(),
            description: at.config.description.clone(),
            ..self.collection.clone()
        };
        let call = copy.copy.take(collection, at.config, at.revision);
        copy.behind = false;
        run_serial(cx, &self.gate, call, move |this, result, cx| match result {
            // The database has every request. The workspace reads the outline.
            Ok(_) => this.took_outline(forget, cx),
            Err(error) => this.take_failed(error, cx),
        });
    }

    pub(super) fn take_failed(&mut self, error: StoreError, cx: &mut Context<Self>) {
        if self.load != Load::Loaded {
            self.load = Load::Failed(error.clone());
        }
        cx.emit(WorkspaceEvent::Failed(error));
        cx.notify();
    }

    /// The desktop's database has the server's content. The workspace keeps
    /// the outline, and reads a request when its tab opens.
    pub(super) fn took_outline(&mut self, forget: bool, cx: &mut Context<Self>) {
        if self.load != Load::Loaded {
            self.load_all(cx);
            if forget {
                cx.emit(WorkspaceEvent::TookServers);
            }
            cx.notify();
            return;
        }
        let id = self.collection.id.clone();
        let call = self.sender.storage.tree().outline(id);
        run_serial(cx, &self.gate, call, move |this, result, cx| match result {
            Ok(at) => {
                let config = at.outline.config(&this.collection.id);
                this.finish_took(config, HashSet::new(), forget, cx);
            }
            Err(error) => this.take_failed(error, cx),
        });
    }

    /// The copy is the server's outline now. An open tab whose request
    /// changed is read again — or every open tab, when the reader gave
    /// their changes up (`forget`).
    pub(super) fn finish_took(
        &mut self,
        config: ProjectConfig,
        bodies: HashSet<ItemId>,
        forget: bool,
        cx: &mut Context<Self>,
    ) {
        if self.load == Load::Loaded {
            self.install_config(config, &bodies, forget, cx);
            self.refresh_kept_variables(cx);
            self.refresh_comment_counts(cx);
            self.refresh_open_review_count(cx);
        } else {
            self.load_all(cx);
        }
        if forget {
            cx.emit(WorkspaceEvent::TookServers);
        }
        cx.notify();
    }

    /// A write into the copy finished.
    pub(super) fn copy_written(&mut self, cx: &mut Context<Self>) {
        let Some(copy) = self.copy.as_mut() else { return };
        if copy.copy.unsynced() && !copy.told {
            copy.told = true;
            cx.emit(WorkspaceEvent::FirstChange);
        }
        self.tell_not_kept(cx);
        // PERF-13: a page's draft is written once the changes pause.
        if let Some(copy) = self.copy.as_mut() {
            copy.draft = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(copy::KEEP_DRAFT_AFTER).await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(copy) = &this.copy {
                        copy.copy.keep_draft();
                    }
                    this.tell_not_kept(cx);
                });
            });
        }
        self.push_when_settled(cx);
        cx.notify();
    }

    /// Tells, once an opening, that a change could not be kept here.
    pub(super) fn tell_not_kept(&mut self, cx: &mut Context<Self>) {
        let Some(copy) = self.copy.as_mut() else { return };
        if !copy.copy.kept_here() && !copy.told_not_kept {
            copy.told_not_kept = true;
            cx.emit(WorkspaceEvent::NotKept);
        }
    }

    /// Whether the reader syncs this project: a server project they may
    /// change (server-sync §3.2). A viewer has nothing to sync.
    pub fn syncs(&self) -> bool {
        self.copy.is_some() && self.editable()
    }

    /// Changes the server has not had.
    pub fn unsynced(&self) -> bool {
        self.syncs() && self.copy.as_ref().is_some_and(|copy| copy.copy.unsynced())
    }

    /// Unsynced changes, and the server moved on too.
    pub fn server_moved(&self) -> bool {
        self.unsynced() && self.copy.as_ref().is_some_and(|copy| copy.behind)
    }

    /// The reader's own items and everything in them (server-sync §3.4):
    /// none outside a server project.
    pub fn local_members(&self) -> HashSet<ItemId> {
        self.copy
            .as_ref()
            .map(|copy| copy.copy.local_items().members(&self.data.folders))
            .unwrap_or_default()
    }

    /// Whether `item` may become the reader's own: made here, never synced.
    pub fn can_make_local(&self, item: &ItemId) -> bool {
        self.syncs()
            && self
                .copy
                .as_ref()
                .is_some_and(|copy| copy.copy.local_items().can_mark(&self.data.folders, item))
    }

    /// Whether `item` is the reader's own and not inside another of theirs:
    /// what may be made to sync again.
    pub fn is_local_root(&self, item: &ItemId) -> bool {
        self.syncs()
            && self
                .copy
                .as_ref()
                .is_some_and(|copy| copy.copy.local_items().is_outer(&self.data.folders, item))
    }

    /// Marks `item` the reader's own, never synced, or (`false`) makes it
    /// sync again.
    pub fn set_local(&mut self, item: &ItemId, local: bool, cx: &mut Context<Self>) {
        let Some(copy) = &self.copy else { return };
        let allowed = if local {
            self.can_make_local(item)
        } else {
            self.is_local_root(item)
        };
        if !allowed {
            return;
        }
        let call = copy.copy.set_local(item, local);
        run_serial(cx, &self.gate, call, |this, result, cx| match result {
            Ok(()) => {
                this.note_presence_change(cx);
                cx.notify();
            }
            Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
        });
        cx.notify();
    }

    /// A push, a pull or giving changes up is on its way.
    pub fn syncing(&self) -> bool {
        self.copy.as_ref().is_some_and(|copy| copy.busy)
    }

    /// Pushes the copy whole (server-sync §3.3): only where the server is
    /// still at the copy's base, or `over` whatever it has ("mine over the
    /// server's"). What the editor holds goes in first.
    pub fn sync(&mut self, over: bool, cx: &mut Context<Self>) {
        if !self.syncs() {
            return;
        }
        let Some(copy) = self.copy.as_mut().filter(|copy| !copy.busy) else {
            return;
        };
        copy.busy = true;
        copy.push = Some(over);
        for api in self.kept.values() {
            api.update(cx, |api, cx| api.save_now(cx));
        }
        self.push_when_settled(cx);
        cx.notify();
    }

    /// The waiting push goes once no write is on its way: then the copy
    /// holds all the reader did. Each write that finishes asks again.
    pub(super) fn push_when_settled(&mut self, cx: &mut Context<Self>) {
        if self.copy.as_ref().is_none_or(|copy| copy.copy.settled()) && !self.review_wait.is_empty() {
            let pending = std::mem::take(&mut self.review_wait);
            for done in pending {
                done(self, cx);
            }
        }
        let id = self.collection.id.clone();
        let Some(copy) = self.copy.as_mut().filter(|copy| copy.copy.settled()) else {
            return;
        };
        let Some(over) = copy.push.take() else { return };
        let (server, snapshot) = (copy.server.clone(), copy.copy.snapshot());
        let call: StoreFuture<PushDone> = Box::pin(async move {
            let plan = snapshot.await?;
            let (pushed, landed, sent) = match plan {
                PushPlan::Replace { config, base, landed } => {
                    let pushed = if over {
                        copy::push_over(server, id, (*config).clone()).await?
                    } else {
                        copy::push(server, id, (*config).clone(), base).await?
                    };
                    (pushed, landed, Sent::Replace(config))
                }
                // The server merges the changes. The page's own copy is an
                // outline: merging onto it would wipe the requests.
                PushPlan::Merge { changes, base, landed } => {
                    let base = if over { None } else { base };
                    let pushed = match server.tree().merge(id, changes.clone(), base).await {
                        Ok(revision) => Pushed::Written(revision),
                        Err(StoreError::Stale { .. }) => Pushed::Conflict,
                        Err(error) => return Err(error),
                    };
                    (pushed, landed, Sent::Merge(changes))
                }
            };
            Ok(PushDone {
                pushed,
                landed,
                over,
                sent,
            })
        });
        run_store(cx, call, |this, result, cx| this.pushed(result, cx));
    }

    pub(super) fn pushed(&mut self, result: Result<PushDone, StoreError>, cx: &mut Context<Self>) {
        self.heard_from_server(result.as_ref().err(), cx);
        let Some(copy) = self.copy.as_mut() else { return };
        copy.busy = false;
        match result {
            Ok(PushDone {
                pushed: Pushed::Written(revision),
                landed,
                over,
                sent,
            }) => {
                let page = copy.copy.is_page();
                let keep = match sent {
                    Sent::Replace(config) => copy.copy.pushed(revision, landed, *config),
                    Sent::Merge(changes) => copy.copy.merged(revision, landed, changes),
                };
                // A base-matched sync leaves the outline where it is: pulling
                // it would drop answers the page is still holding. Overwriting
                // reads the outline again, so both sides show.
                cx.spawn(async move |this, cx| {
                    if let Err(error) = keep.await {
                        warn!(%error, "the synced copy could not be marked");
                    }
                    if over && page {
                        let _ = this.update(cx, |this, cx| {
                            if !this.unsynced() {
                                this.pull(cx);
                            }
                        });
                    }
                })
                .detach();
                copy.behind = false;
                // What the page kept of APIs now on the server goes into
                // its history, and the open tabs read their history again.
                let keep = copy.copy.keep_waiting(&copy.server);
                run_store(cx, keep, |this, result, cx| match result {
                    Ok(true) => {
                        for api in this.kept.values() {
                            api.update(cx, |api, cx| api.reload_history(cx));
                        }
                    }
                    Ok(false) => {}
                    Err(error) => warn!(%error, "the page's answers could not go into the history"),
                });
                cx.emit(WorkspaceEvent::Synced);
            }
            Ok(PushDone {
                pushed: Pushed::Conflict,
                ..
            }) => {
                copy.busy = true;
                let server = copy.server.clone();
                let copy = copy.copy.clone();
                let collection = self.collection.clone();
                let versions = cx.try_global::<AppStore>().and_then(|s| s.versions(cx));
                let call = crate::states::sync_merge::resolve_for_workspace(copy, server, versions, collection);
                run_store(cx, call, |this, result, cx| {
                    this.handle_merge_resolution(result, cx);
                });
                return cx.notify();
            }
            // Not the reader's to change any more, or not reachable: the
            // changes stay, unsynced.
            Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
        }
        cx.notify();
    }

    /// Pushes a user-resolved 3-way merge (`resolved`) against `Some(theirs_rev)`.
    pub fn apply_merge(
        &mut self,
        resolved: ProjectConfig,
        prev_theirs: ProjectConfig,
        theirs_rev: u64,
        local_count: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(copy) = self.copy.as_mut().filter(|copy| !copy.busy) else {
            return;
        };
        copy.busy = true;
        let server = copy.server.clone();
        let copy = copy.copy.clone();
        let collection = self.collection.clone();
        let call = crate::states::sync_merge::push_resolved_for_workspace(
            copy,
            server,
            collection,
            resolved,
            prev_theirs,
            theirs_rev,
            local_count,
        );
        run_store(cx, call, |this, result, cx| {
            this.handle_merge_resolution(result, cx);
        });
        cx.notify();
    }

    pub(super) fn handle_merge_resolution(
        &mut self,
        result: Result<crate::states::sync_merge::MergeResolution, StoreError>,
        cx: &mut Context<Self>,
    ) {
        self.heard_from_server(result.as_ref().err(), cx);
        if let Some(copy) = self.copy.as_mut() {
            copy.busy = false;
        }
        match result {
            Ok(crate::states::sync_merge::MergeResolution::AutoMerged(done)) => {
                if let Some(copy) = self.copy.as_mut() {
                    copy.behind = false;
                }
                if let Some(binding) = done.binding
                    && let Some(server) = cx.try_global::<AppStore>().and_then(|s| s.server().cloned())
                {
                    server.update(cx, |server, cx| server.note_bound(vec![binding], cx));
                }
                if let Some(held) = done.held {
                    self.finish_merged_config(held, cx);
                }
                cx.emit(WorkspaceEvent::AutoMerged(done.summary));
            }
            Ok(crate::states::sync_merge::MergeResolution::Conflict(prepared)) => {
                cx.emit(WorkspaceEvent::MergeConflict(prepared));
            }
            Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
        }
        cx.notify();
    }

    pub(super) fn finish_merged_config(&mut self, held: ProjectConfig, cx: &mut Context<Self>) {
        if self.load != Load::Loaded {
            self.load_all(cx);
            return;
        }
        let valid_envs: HashSet<_> = held.environments.iter().map(|env| env.id.clone()).collect();
        if self
            .prefs
            .environment
            .as_ref()
            .is_some_and(|env_id| !valid_envs.contains(env_id))
        {
            self.prefs.environment = None;
        }
        let bodies: HashSet<ItemId> = held.apis.iter().map(|api| api.id.clone()).collect();
        self.install_config(held, &bodies, true, cx);
        self.prefs
            .pinned
            .retain(|id| self.data.apis.iter().any(|api| &api.id == id));
        self.prefs
            .open
            .retain(|id| Self::id_lives(&self.data.apis, &self.prefs.scratches, id));
        self.prefs
            .expanded
            .retain(|id| self.data.folders.iter().any(|folder| &folder.id == id));
        self.apart.retain(|id| self.kept.contains_key(id));
        if let Some(selected) = &self.prefs.selected
            && !Self::id_lives(&self.data.apis, &self.prefs.scratches, selected)
        {
            self.prefs.selected = self.prefs.open.first().cloned();
            self.sync_api(cx);
        }
        self.refresh_kept_variables(cx);
        self.refresh_comment_counts(cx);
        self.refresh_open_review_count(cx);
        for api in self.kept.values() {
            api.update(cx, |api, cx| api.reload_history(cx));
        }
        self.save_prefs(cx);
    }

    /// The server's content in place of the reader's unsynced changes
    /// (server-sync §3.3: "use the server's", "discard my changes"). When it
    /// cannot be read, the copy stays as it is.
    pub fn take_server(&mut self, cx: &mut Context<Self>) {
        let id = self.collection.id.clone();
        let Some(copy) = self.copy.as_mut().filter(|copy| !copy.busy) else {
            return;
        };
        copy.busy = true;
        let page = copy.copy.is_page();
        let server = copy.server.clone();
        let call: StoreFuture<RemoteProject> = Box::pin(async move {
            if page {
                Ok(RemoteProject::Outline(server.tree().outline(id).await?))
            } else {
                Ok(RemoteProject::Config(server.tree().config(id).await?))
            }
        });
        run_serial(cx, &self.gate, call, |this, result, cx| {
            if let Some(copy) = this.copy.as_mut() {
                copy.busy = false;
            }
            this.heard_from_server(result.as_ref().err(), cx);
            match result {
                Ok(project) => this.take_remote(project, true, cx),
                Err(error) => cx.emit(WorkspaceEvent::Failed(error)),
            }
            cx.notify();
        });
        cx.notify();
    }

    /// What a call to a server project's server says of reaching it: a
    /// failure of the backend — the network, the bridge — is the server out
    /// of reach; any answer, a refusal too, is it there.
    pub(super) fn heard_from_server(&mut self, error: Option<&StoreError>, cx: &mut Context<Self>) {
        let Some(copy) = self.copy.as_mut() else { return };
        let unreachable = match error {
            Some(StoreError::Backend { message }) => Some(message.clone()),
            _ => None,
        };
        // The desktop's server is told too: its projects' cards say it.
        if let Some(server) = cx.try_global::<AppStore>().and_then(|store| store.server().cloned()) {
            let reason = unreachable.clone();
            server.update(cx, |server, cx| server.heard(reason.as_deref(), cx));
        }
        copy.failures = match unreachable {
            Some(_) => copy.failures.saturating_add(1),
            None => 0,
        };
        if copy.unreachable != unreachable {
            copy.unreachable = unreachable;
            cx.notify();
        }
    }

    /// How long the poll waits before it asks: a beat, or — the server out
    /// of reach — longer after each failure, up to five minutes.
    pub(super) fn poll_wait(&self, every: Duration) -> Duration {
        match self.copy.as_ref().map_or(0, |copy| copy.failures) {
            0 => every,
            failures => pacing::retry_after(failures),
        }
    }

    /// Why a server project's server could not be reached, the last it
    /// was asked; `None` while it answers, and for a project of this
    /// machine's.
    pub fn unreachable(&self) -> Option<&str> {
        self.copy.as_ref()?.unreachable.as_deref()
    }
}
