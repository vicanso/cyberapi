//! The project list (M2).
//!
//! Projects may be a server's (`docs/server-sync.md`), and a reader's
//! unsynced changes to one wait: in a page, in a draft in this browser
//! (§3–4); on the desktop, in its copy in the database, bound to the
//! signed-in account (§6). A card shows the changes' name and says they are
//! unsynced, and syncs them or gives them up without opening the project.
//! A change of name, description, or whether the online page is public,
//! is one of those changes.
//!
//! The desktop lists its own projects, and — signed in — the account's
//! server projects, each copied here when it is first listed and refreshed
//! while it has nothing unsynced. Another account's copies, or any while
//! signed out, are not listed; offline, the account's copies show as kept.

use super::copy::{self, Pushed};
use super::{AppStore, Load, ServerState, ServerStatus, run_store};
use crate::drafts_local::{self, Draft};
use crate::{i18n, local_items, pins_local};
use cyberapi_core::import::{self, ImportBundle, Lost};
use cyberapi_core::model::{Collection, Folder, ImportSource, ProjectSettings, VariableCategory};
use cyberapi_core::prefs::{WorkspacePrefs, clamp_source_sync_minutes};
use cyberapi_core::sync::{self, CopyBinding, Moment, ProjectChanges, ProjectConfig, ProjectOp, Step};
use cyberapi_core::{AccountId, CollectionId, TeamId};
use cyberapi_store::{
    CollectionEdit, MemoryStore, NewCollection, NewVariable, ServerCopyStore, Storage, StoreError, StoreFuture, rules,
};
use gpui_kit::{AppContext as _, Context, Entity, EventEmitter, Subscription, Task};
use rust_i18n::t;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;
use tracing::warn;

#[path = "dashboard_dir.rs"]
mod dir;

/// A project just made, and what to import into it.
type Made = (Collection, Option<Arc<ImportBundle>>);

/// UI-6: each project's stored OpenAPI / source metadata and its workspace
/// `auto_sync_sources` map.
type ProjectSources = BTreeMap<CollectionId, (Option<ImportSource>, BTreeMap<String, u32>)>;

/// B7 / B10: the OpenAPI / source address and periodic auto-sync choice
/// configured in the project dialog on the home page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectSourceEdit {
    pub url: Option<String>,
    pub auto_sync: bool,
    pub interval_minutes: u32,
    /// `Some` sets whether the online page can be opened without signing
    /// in. `None` leaves the flag as it is, including on a project that
    /// has no online page.
    pub public_docs: Option<bool>,
}

/// What the view should tell the reader about.
#[derive(Clone, Debug)]
pub enum DashboardEvent {
    /// A change the reader asked for did not happen.
    Failed(StoreError),
    /// Fetching or parsing the project's OpenAPI / source URL failed.
    SourceFailed(String),
    /// A project is gone, and with it the reader's state of it.
    Deleted(CollectionId),
    /// A project the reader made, to be opened — and what to import into
    /// it once it is (#65).
    Created(Collection, Option<Arc<ImportBundle>>),
    /// A change now waits here for the reader to sync it.
    Unsynced,
    /// This browser could not keep a change: a refresh loses it.
    NotKept,
    /// The server has the project's changes now.
    Synced(Collection),
    /// Disjoint changes auto-merged onto the server without conflict.
    AutoMerged(Collection),
    /// Conflicting edits on a server project require per-item choices.
    MergeConflict(Box<super::sync_merge::PreparedMerge>),
    /// One of this machine's projects is the server's now, and this its
    /// copy (G1).
    Uploaded(Collection),
    /// M1: fetching and merging a bound source from the home page finished
    /// with items that could not be imported as-is.
    ImportReport(Arc<Vec<Lost>>),
}

/// The desktop's server, signed in, as the list needs it.
#[derive(Clone)]
struct Desktop {
    server: Storage,
    copies: Arc<dyn ServerCopyStore>,
    account: AccountId,
}

impl Desktop {
    /// Whose own items the copies hold (`crate::local_items`).
    fn scope(&self) -> String {
        pins_local::scope(Some(self.account.as_str()))
    }
}

pub struct DashboardState {
    storage: Storage,
    /// As the store lists them.
    listed: Vec<Collection>,
    /// As they show: a draft's name over the server's; the desktop's copies
    /// as the server has them, and only the signed-in account's.
    collections: Vec<Collection>,
    /// How many APIs each project holds, for its card; read beside the
    /// list, and `None` until it was.
    api_counts: Option<BTreeMap<CollectionId, usize>>,
    /// UI-6: each project's stored OpenAPI / source URL and its workspace
    /// `auto_sync_sources` map, read beside the list so cards can show
    /// which projects are bound to a source.
    sources: ProjectSources,
    load: Load,
    /// Whose drafts (`crate::pins_local::scope`); a page's.
    scope: Option<String>,
    drafts: BTreeMap<CollectionId, Rc<Draft>>,
    /// The desktop's server.
    server_state: Option<Entity<ServerState>>,
    /// Signed in there.
    desktop: Option<Desktop>,
    /// The server answered who is signed in: its projects can be listed.
    reached: bool,
    /// Every account's copies' bindings, as the server state has them.
    bound: Vec<CopyBinding>,
    /// The account's projects as its server lists them; `None` until read,
    /// or when it could not be.
    on_server: Option<Vec<Collection>>,
    /// Changes on their way to the server.
    syncing: BTreeSet<CollectionId>,
    /// Copies being made or refreshed: a beat while they are does not ask
    /// for the same ones again.
    pulling: bool,
    _server: Option<Subscription>,
    _local_mcp: Option<Subscription>,
    /// The server asked again for the list while it shows: a project made,
    /// shared or changed by others comes in without leaving the page.
    _poll: Option<Task<()>>,
}

impl EventEmitter<DashboardEvent> for DashboardState {}

impl DashboardState {
    /// `scope`: whose drafts a page's projects have. `server`: the
    /// desktop's server, whose projects it lists beside its own.
    pub fn new(
        storage: Storage,
        scope: Option<String>,
        server: Option<Entity<ServerState>>,
        cx: &mut Context<Self>,
    ) -> Self {
        // Signed in or out, copies made, synced or edited.
        let watch = server
            .as_ref()
            .map(|server| cx.observe(server, |this, _, cx| this.server_changed(cx)));
        let local_mcp = cx
            .try_global::<super::AppStore>()
            .and_then(|store| store.local_mcp().cloned())
            .map(|mcp| {
                cx.subscribe(&mcp, |this, _, event, cx| match event {
                    super::LocalMcpEvent::ProjectChanged(_) => this.reload(cx),
                })
            });
        let mut state = Self {
            storage,
            listed: Vec::new(),
            collections: Vec::new(),
            api_counts: None,
            sources: BTreeMap::new(),
            load: Load::Loading,
            scope,
            drafts: BTreeMap::new(),
            server_state: server,
            desktop: None,
            reached: false,
            bound: Vec::new(),
            on_server: None,
            syncing: BTreeSet::new(),
            pulling: false,
            _server: watch,
            _local_mcp: local_mcp,
            _poll: None,
        };
        state.read_server(cx);
        state.reload(cx);
        state._poll = crate::pacing::SERVER_POLL.map(|every| Self::poll(every, cx));
        state
    }

    /// Asks again on each beat, while the list is a server's: the page's,
    /// or the desktop's signed in and within reach. A page in a background
    /// tab asks on one beat in `HIDDEN_EVERY`.
    fn poll(every: std::time::Duration, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let mut beats = 0u32;
            loop {
                cx.background_executor().timer(every).await;
                beats = beats.wrapping_add(1);
                if crate::pacing::page_hidden() && !beats.is_multiple_of(crate::pacing::HIDDEN_EVERY) {
                    continue;
                }
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    return;
                }
            }
        })
    }

    /// Whether the list has a server to hear from: the page's, or the
    /// desktop's signed in and within reach.
    pub fn hears_server(&self) -> bool {
        self.scope.is_some() || (self.desktop.is_some() && self.reached)
    }

    /// The list asked for again, quietly — the cards stay while it is — when
    /// it has a server to hear from: what others made, shared or changed
    /// shows, a new server project copied here (`docs/server-sync.md` §6).
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if !self.hears_server() || self.load == Load::Loading || self.pulling {
            return;
        }
        self.reload_listed(true, cx);
    }

    /// The reader is known now, or another: their drafts show.
    pub fn set_scope(&mut self, scope: Option<String>, cx: &mut Context<Self>) {
        if self.scope != scope {
            self.scope = scope;
            self.read_drafts();
            cx.notify();
        }
    }

    /// Why the server of `id`, a copy of a server project, cannot be
    /// reached; `None` for one it reaches, and for a project of this
    /// machine's.
    pub fn unreachable(&self, id: &CollectionId, cx: &gpui_kit::App) -> Option<String> {
        let server = self.server_state.as_ref()?.read(cx);
        server.mine(id)?;
        match server.status() {
            ServerStatus::Unreachable(reason) => Some(reason.clone()),
            _ => None,
        }
    }

    /// What a sync said of reaching the desktop's server, for its status.
    fn heard_from_server(&self, error: Option<&StoreError>, cx: &mut Context<Self>) {
        let Some(server) = self.server_state.clone() else {
            return;
        };
        let unreachable = match error {
            Some(StoreError::Backend { message }) => Some(message.clone()),
            _ => None,
        };
        server.update(cx, |server, cx| server.heard(unreachable.as_deref(), cx));
    }

    /// The desktop's server changed: signed in or out, or its copies'
    /// bindings. Another account lists again.
    pub fn server_changed(&mut self, cx: &mut Context<Self>) {
        let before = self.desktop.as_ref().map(|desktop| desktop.account.clone());
        let unreached = !self.reached;
        self.read_server(cx);
        let after = self.desktop.as_ref().map(|desktop| desktop.account.clone());
        // Another account lists again, and so does one whose server came
        // back within reach.
        if before != after || (unreached && self.reached) {
            self.on_server = None;
            self.reload(cx);
        } else {
            self.show();
            cx.notify();
        }
    }

    fn read_server(&mut self, cx: &mut Context<Self>) {
        let Some(server) = &self.server_state else { return };
        let server = server.read(cx);
        self.bound = server.bound().to_vec();
        self.reached = matches!(server.status(), ServerStatus::SignedIn(_));
        self.desktop = (|| {
            Some(Desktop {
                server: server.storage()?,
                copies: server.copies()?.clone(),
                account: server.account()?,
            })
        })();
    }

    fn read_drafts(&mut self) {
        self.drafts = self.scope.as_deref().map(drafts_local::all).unwrap_or_default();
        self.show();
    }

    /// The signed-in account's copy `id`, on the desktop.
    fn mine(&self, id: &CollectionId) -> Option<&CopyBinding> {
        let account = &self.desktop.as_ref()?.account;
        self.bound
            .iter()
            .find(|binding| &binding.collection == id && &binding.account == account)
    }

    /// The list as it shows.
    fn show(&mut self) {
        self.collections = self
            .listed
            .iter()
            .filter_map(|collection| {
                if let Some(draft) = self.draft(collection) {
                    let (name, description) = draft_title(draft, collection);
                    return Some(Collection {
                        name,
                        description,
                        ..collection.clone()
                    });
                }
                let bound = self.bound.iter().any(|binding| binding.collection == collection.id);
                match self.mine(&collection.id) {
                    // This machine's own.
                    None if !bound => Some(collection.clone()),
                    // Another account's, or any while signed out.
                    None => None,
                    Some(binding) => match &self.on_server {
                        // Offline: as kept.
                        None => Some(collection.clone()),
                        // Gone from the server, or from the account's
                        // reach: not listed.
                        Some(projects) => {
                            let theirs = projects.iter().find(|project| project.id == collection.id)?;
                            let mine = if binding.unsynced { collection } else { theirs };
                            Some(Collection {
                                name: mine.name.clone(),
                                description: mine.description.clone(),
                                ..theirs.clone()
                            })
                        }
                    },
                }
            })
            .collect();
    }

    fn draft(&self, collection: &Collection) -> Option<&Draft> {
        if !collection.role.can_edit() {
            return None;
        }
        self.drafts.get(&collection.id).map(|draft| &**draft)
    }

    /// Whether `id` has changes the server has not had, and then whether
    /// the server moved on since too (server-sync §3.1). A viewer has none.
    pub fn unsynced(&self, id: &CollectionId) -> Option<bool> {
        let collection = self.collections.iter().find(|collection| &collection.id == id)?;
        if !collection.role.can_edit() {
            return None;
        }
        let (base, revision) = match self.drafts.get(id) {
            Some(draft) => (draft.base, collection.revision),
            None => {
                let binding = self.mine(id).filter(|binding| binding.unsynced)?;
                let on_server = self
                    .on_server
                    .as_ref()
                    .and_then(|projects| projects.iter().find(|project| &project.id == id));
                match on_server {
                    Some(project) => (binding.base, project.revision),
                    // Offline: unsynced, and nothing known of the server.
                    None => return Some(false),
                }
            }
        };
        Some(sync::step(Moment::Look, base, revision, true) == Step::KeepUnsyncedBehind)
    }

    /// Whether `id`'s changes are on their way to the server.
    pub fn syncing(&self, id: &CollectionId) -> bool {
        self.syncing.contains(id)
    }

    /// In store order; the view filters and sorts (F2.5 / F2.6).
    pub fn collections(&self) -> &[Collection] {
        &self.collections
    }

    pub fn load(&self) -> &Load {
        &self.load
    }

    /// How many APIs `id` holds, when that was read.
    pub fn api_count(&self, id: &CollectionId) -> Option<usize> {
        if let Some(collection) = self.listed.iter().find(|collection| &collection.id == id)
            && let Some(draft) = self.draft(collection)
            && let Some(config) = &draft.config
        {
            // An older draft holds the project whole, so its count is the
            // card's. A changes-only draft does not, and the server's count
            // stands: applying the changes does not drop APIs it never names.
            return Some(config.apis.len());
        }
        let counts = self.api_counts.as_ref()?;
        Some(counts.get(id).copied().unwrap_or_default())
    }

    /// UI-6: `id`'s bound OpenAPI / source URL and its periodic auto-sync
    /// interval in minutes (`Some(minutes)` when enabled), for the project card.
    pub fn source_info(&self, id: &CollectionId) -> Option<(String, Option<u32>)> {
        let draft_source_opt = self
            .listed
            .iter()
            .find(|collection| &collection.id == id)
            .and_then(|collection| self.draft(collection))
            .and_then(draft_source);
        let source = match draft_source_opt {
            Some(source) => source?,
            None => self.sources.get(id).and_then(|(s, _)| s.clone())?,
        };
        let trimmed = source.url.trim();
        if trimmed.is_empty() {
            return None;
        }
        let interval = if self.serves_docs(Some(id)) {
            source.auto_sync_minutes.map(clamp_source_sync_minutes)
        } else {
            self.sources
                .get(id)
                .and_then(|(_, auto_sync)| auto_sync.get(trimmed).copied())
                .map(clamp_source_sync_minutes)
        };
        Some((trimmed.to_string(), interval))
    }

    /// Queries bridge-recorded server source auto-sync statuses for `id`.
    pub fn fetch_server_source_status(
        &self,
        id: &CollectionId,
        cx: &gpui_kit::App,
    ) -> Task<Vec<cyberapi_store_bridge::SourceSyncStatus>> {
        if !self.serves_docs(Some(id)) {
            return Task::ready(Vec::new());
        }
        let Some(transport) = cx
            .try_global::<super::AppStore>()
            .and_then(|store| store.bridge_transport(cx))
        else {
            return Task::ready(Vec::new());
        };
        let collection = id.clone();
        cx.background_spawn(async move {
            cyberapi_store_bridge::fetch_source_sync_status(&*transport, collection)
                .await
                .unwrap_or_default()
        })
    }

    fn reload_sources(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<CollectionId> = self.listed.iter().map(|c| c.id.clone()).collect();
        let storage = self.storage.clone();
        let call: StoreFuture<ProjectSources> = Box::pin(async move {
            let mut map = BTreeMap::new();
            for id in ids {
                let source = storage
                    .tree()
                    .outline(id.clone())
                    .await
                    .ok()
                    .and_then(|at| at.outline.settings.source);
                let auto_sync = storage
                    .prefs()
                    .workspace(id.clone())
                    .await
                    .unwrap_or_default()
                    .auto_sync_sources;
                map.insert(id, (source, auto_sync));
            }
            Ok(map)
        });
        run_store(cx, call, |this, result, cx| {
            if let Ok(sources) = result {
                this.sources = sources;
                cx.notify();
            }
        });
    }

    /// F2.1; on the desktop signed in, the server's projects after this
    /// machine's.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.load = Load::Loading;
        cx.notify();
        if let Some(server) = &self.server_state {
            server.update(cx, |server, cx| server.reload_copies(cx));
        }
        self.reload_listed(true, cx);
    }

    fn reload_listed(&mut self, then_server: bool, cx: &mut Context<Self>) {
        run_store(cx, self.storage.collections().list(), move |this, result, cx| {
            match result {
                Ok(collections) => {
                    this.listed = collections;
                    this.read_drafts();
                    this.reload_sources(cx);
                    this.load = Load::Loaded;
                    if then_server {
                        this.reload_server(cx);
                    }
                }
                Err(error) => this.load = Load::Failed(error),
            }
            cx.notify();
        });
        run_store(cx, self.storage.collections().api_counts(), |this, result, cx| {
            match result {
                Ok(counts) => this.api_counts = Some(counts),
                // The cards go without their counts.
                Err(error) => warn!(%error, "the projects' API counts could not be read"),
            }
            cx.notify();
        });
    }

    /// The account's server projects (server-sync §3.1, §6): each copied
    /// here when it is not yet, and refreshed when the server moved on and
    /// the copy has nothing unsynced.
    fn reload_server(&mut self, cx: &mut Context<Self>) {
        let Some(desktop) = self.desktop.clone() else {
            self.on_server = None;
            return;
        };
        run_store(cx, desktop.server.collections().list(), move |this, result, cx| {
            match result {
                Ok(projects) => {
                    if let Some(mcp) = cx.try_global::<super::AppStore>().and_then(|s| s.local_mcp().cloned()) {
                        let roles = projects.iter().map(|p| (p.id.clone(), p.role)).collect();
                        mcp.read(cx).set_roles(roles);
                    }
                    let stale: Vec<Collection> =
                        projects.iter().filter(|project| this.stale(project)).cloned().collect();
                    this.on_server = Some(projects);
                    if !stale.is_empty() && !this.pulling {
                        this.pull(desktop, stale, None, cx);
                    }
                }
                // The last list stands — the cards keep their teams — and
                // the server state hears it is out of reach, to try again.
                Err(error) => {
                    warn!(%error, "the server's projects could not be listed");
                    this.heard_from_server(Some(&error), cx);
                }
            }
            this.show();
            cx.notify();
        });
    }

    /// Whose own items this list's server projects hold: the page's reader,
    /// or the desktop's account.
    fn local_scope(&self) -> Option<String> {
        self.scope.clone().or_else(|| self.desktop.as_ref().map(Desktop::scope))
    }

    fn stale(&self, project: &Collection) -> bool {
        let here = self.listed.iter().any(|collection| collection.id == project.id);
        match self.mine(&project.id) {
            None => true,
            Some(_) if !here => true,
            Some(binding) => !binding.unsynced && binding.base != Some(project.revision),
        }
    }

    /// Copies `projects` here as the server has them; `then` hears of the
    /// first, made, with what to import into it.
    fn pull(&mut self, desktop: Desktop, projects: Vec<Collection>, then: Option<Made>, cx: &mut Context<Self>) {
        let local = self.storage.clone();
        self.pulling = true;
        run_store(cx, pull_copies(desktop, local, projects), move |this, result, cx| {
            this.pulling = false;
            match result {
                Ok(bound) => {
                    this.note_bound(bound, cx);
                    if let Some((collection, import)) = then {
                        cx.emit(DashboardEvent::Created(collection, import));
                    }
                }
                Err(error) => cx.emit(DashboardEvent::Failed(error)),
            }
            this.reload_listed(false, cx);
        });
    }

    /// Bindings the database has now: here and in the server state, so a
    /// copy opens as one at once.
    fn note_bound(&mut self, bound: Vec<CopyBinding>, cx: &mut Context<Self>) {
        for binding in &bound {
            self.bound.retain(|found| found.collection != binding.collection);
            self.bound.push(binding.clone());
        }
        if let Some(server) = &self.server_state {
            server.update(cx, |server, cx| server.note_bound(bound, cx));
        }
        self.show();
        cx.notify();
    }

    /// B7 / B10: reads `id`'s stored source, whether its online page is
    /// public, and `WorkspacePrefs` for the home-page project editor. A web
    /// draft that already decided the settings wins over the outline.
    pub fn load_project_source(&self, id: &CollectionId) -> StoreFuture<(Option<ImportSource>, WorkspacePrefs, bool)> {
        let storage = self.storage.clone();
        let id = id.clone();
        let drafted = self
            .listed
            .iter()
            .find(|collection| collection.id == id)
            .and_then(|collection| self.draft(collection))
            .filter(|draft| draft_source(draft).is_some())
            .map(draft_settings);
        Box::pin(async move {
            let prefs = storage.prefs().workspace(id.clone()).await.unwrap_or_default();
            let settings = match drafted {
                Some(settings) => settings,
                None => storage.tree().outline(id).await?.outline.settings,
            };
            Ok((settings.source, prefs, settings.public_docs))
        })
    }

    /// F2.2: on the desktop signed in, a team's project is made on the
    /// server and copied here (server-sync §2); without a team, it is this
    /// machine's. `import` goes into it once it opens (#65).
    pub fn create(&mut self, input: NewCollection, import: Option<ImportBundle>, cx: &mut Context<Self>) {
        self.create_with_source(input, import, None, cx);
    }

    /// F2.2 / B7 / B10: creates a new project and optionally binds an OpenAPI
    /// / source URL and periodic auto-sync schedule, fetching and importing
    /// the bundle from the source URL when no pre-parsed `import` bundle was
    /// given.
    pub fn create_with_source(
        &mut self,
        input: NewCollection,
        mut import: Option<ImportBundle>,
        source: Option<ProjectSourceEdit>,
        cx: &mut Context<Self>,
    ) {
        let source_edit = source.and_then(|mut source| {
            source.url = source
                .url
                .map(|url| url.trim().to_string())
                .filter(|url| !url.is_empty());
            // A public page needs no source address. An empty edit does nothing.
            (source.url.is_some() || source.public_docs == Some(true)).then_some(source)
        });
        if let (Some(bundle), Some(src)) = (&mut import, &source_edit) {
            bundle.source = src.url.clone();
        }
        let import = import.map(Arc::new);
        if let Some(desktop) = self.desktop.clone()
            && input.owner.is_some()
        {
            let srv_for_create = desktop.server.clone();
            let src_for_create = source_edit.clone();
            let call: StoreFuture<Collection> = Box::pin(async move {
                let made = srv_for_create.collections().create(input).await?;
                if let Some(src) = &src_for_create {
                    let auto_sync_minutes = src.auto_sync.then_some(clamp_source_sync_minutes(src.interval_minutes));
                    let next_source = src.url.clone().map(|url| ImportSource {
                        url,
                        folder: None,
                        auto_sync_minutes,
                    });
                    if let Some(settings) = settings_from_source_edit(&ProjectSettings::default(), src, next_source) {
                        let _ = srv_for_create
                            .tree()
                            .set_project_settings(made.id.clone(), settings)
                            .await;
                    }
                }
                srv_for_create.collections().get(made.id).await
            });
            return run_store(cx, call, move |this, result, cx| match result {
                Ok(made) => {
                    if import.is_none()
                        && let Some(src) = source_edit
                        && let Some(url) = src.url
                        && let Some(store) = cx.try_global::<super::AppStore>().cloned()
                    {
                        let task = store.fetch_text(url, cx);
                        cx.spawn(async move |this, cx| {
                            let parsed = match task.await {
                                Ok(text) => {
                                    cx.background_spawn(async move {
                                        import::parse(&text).map_err(|failure| {
                                            t!("import.unreadable", why = i18n::import_error(&failure)).to_string()
                                        })
                                    })
                                    .await
                                }
                                Err(why) => Err(t!("import.fetch_failed", why = why).to_string()),
                            };
                            let mut refreshed = made.clone();
                            let mut lost = Vec::new();
                            match parsed {
                                Ok(mut bundle) => {
                                    let bundle_lost = std::mem::take(&mut bundle.lost);
                                    let srv = desktop.server.clone();
                                    let id = made.id.clone();
                                    let (merged_ok, updated) = cx
                                        .background_spawn(async move {
                                            let merged_ok = merge_bundle_into_storage(&srv, &id, bundle).await.is_ok();
                                            let updated = srv.collections().get(id).await.ok();
                                            (merged_ok, updated)
                                        })
                                        .await;
                                    if merged_ok {
                                        lost = bundle_lost;
                                    }
                                    if let Some(updated) = updated {
                                        refreshed = updated;
                                    }
                                }
                                Err(why) => {
                                    let _ = this.update(cx, |_, cx| cx.emit(DashboardEvent::SourceFailed(why)));
                                }
                            }
                            let _ = this.update(cx, |this, cx| {
                                this.pull(desktop, vec![refreshed.clone()], Some((refreshed, None)), cx);
                                if !lost.is_empty() {
                                    cx.emit(DashboardEvent::ImportReport(Arc::new(lost)));
                                }
                            });
                        })
                        .detach();
                    } else {
                        this.pull(desktop, vec![made.clone()], Some((made, import)), cx);
                    }
                }
                Err(error) => cx.emit(DashboardEvent::Failed(error)),
            });
        }
        let storage = self.storage.clone();
        let src_for_create = source_edit.clone();
        let is_server = self.scope.is_some();
        let call: StoreFuture<Collection> = Box::pin(async move {
            let collection = storage.collections().create(input).await?;
            if let Some(src) = &src_for_create {
                let auto_sync_minutes =
                    (is_server && src.auto_sync).then_some(clamp_source_sync_minutes(src.interval_minutes));
                let next_source = src.url.clone().map(|url| ImportSource {
                    url,
                    folder: None,
                    auto_sync_minutes,
                });
                if let Some(settings) = settings_from_source_edit(&ProjectSettings::default(), src, next_source) {
                    storage
                        .tree()
                        .set_project_settings(collection.id.clone(), settings)
                        .await?;
                }
                if !is_server && let Some(url) = &src.url {
                    let mut prefs = storage
                        .prefs()
                        .workspace(collection.id.clone())
                        .await
                        .unwrap_or_default();
                    apply_source_prefs(&mut prefs, None, Some(url), src.auto_sync, src.interval_minutes, &[]);
                    storage.prefs().set_workspace(collection.id.clone(), prefs).await?;
                }
            }
            Ok(collection)
        });
        run_store(cx, call, move |this, result, cx| match result {
            Ok(collection) => {
                this.listed.push(collection.clone());
                this.show();
                this.reload_sources(cx);
                if import.is_none()
                    && let Some(src) = source_edit
                    && let Some(url) = src.url
                    && let Some(store) = cx.try_global::<super::AppStore>().cloned()
                {
                    let storage = this.storage.clone();
                    let task = store.fetch_text(url, cx);
                    cx.spawn(async move |this, cx| {
                        let parsed = match task.await {
                            Ok(text) => {
                                cx.background_spawn(async move {
                                    import::parse(&text).map_err(|failure| {
                                        t!("import.unreadable", why = i18n::import_error(&failure)).to_string()
                                    })
                                })
                                .await
                            }
                            Err(why) => Err(t!("import.fetch_failed", why = why).to_string()),
                        };
                        let (count, lost) = match parsed {
                            Ok(mut bundle) => {
                                let bundle_lost = std::mem::take(&mut bundle.lost);
                                let id = collection.id.clone();
                                match cx
                                    .background_spawn(
                                        async move { merge_bundle_into_storage(&storage, &id, bundle).await },
                                    )
                                    .await
                                {
                                    Ok(count) => (Some(count), bundle_lost),
                                    Err(_) => (None, Vec::new()),
                                }
                            }
                            Err(why) => {
                                let _ = this.update(cx, |_, cx| cx.emit(DashboardEvent::SourceFailed(why)));
                                (None, Vec::new())
                            }
                        };
                        let _ = this.update(cx, |this, cx| {
                            if let Some(count) = count {
                                this.api_counts
                                    .get_or_insert_with(BTreeMap::new)
                                    .insert(collection.id.clone(), count);
                            }
                            cx.emit(DashboardEvent::Created(collection, None));
                            if !lost.is_empty() {
                                cx.emit(DashboardEvent::ImportReport(Arc::new(lost)));
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                } else {
                    cx.emit(DashboardEvent::Created(collection, import));
                    cx.notify();
                }
            }
            Err(error) => cx.emit(DashboardEvent::Failed(error)),
        });
    }

    /// F2.3. A server project's name and description are part of what
    /// syncs (server-sync §2): the change goes into its draft (made from the
    /// server's content when there is none yet), or the desktop's copy.
    pub fn update(&mut self, id: CollectionId, edit: CollectionEdit, cx: &mut Context<Self>) {
        self.update_with_source(id, edit, None, cx);
    }

    /// F2.3 / B7 / B10: updates a project's name and description, and when
    /// `source` is `Some`, updates its `ProjectSettings.source` and
    /// `WorkspacePrefs`, fetching and merging the source URL in the background
    /// when a new/changed URL is set, when periodic auto-sync is newly enabled,
    /// or when the project currently has 0 APIs.
    pub fn update_with_source(
        &mut self,
        id: CollectionId,
        edit: CollectionEdit,
        source: Option<ProjectSourceEdit>,
        cx: &mut Context<Self>,
    ) {
        if self.scope.is_some() {
            return self.update_draft(id, edit, source, cx);
        }
        let copy = self.desktop.clone().zip(self.mine(&id).cloned());
        let Some(source_edit) = source else {
            let call = self.storage.collections().update(id, edit);
            return run_store(cx, call, move |this, result, cx| match result {
                Ok(updated) => {
                    if let Some(found) = this.listed.iter_mut().find(|found| found.id == updated.id) {
                        *found = updated;
                    }
                    if let Some((desktop, binding)) = copy {
                        this.mark_unsynced(desktop, binding, cx);
                    }
                    this.show();
                    cx.notify();
                }
                Err(error) => cx.emit(DashboardEvent::Failed(error)),
            });
        };
        let storage = self.storage.clone();
        let target_id = id.clone();
        let edit_clone = source_edit.clone();
        let is_server = copy.is_some();
        let call: StoreFuture<(Collection, Option<String>, bool)> = Box::pin(async move {
            let updated = storage.collections().update(target_id.clone(), edit).await?;
            let data = storage.tree().load(target_id.clone()).await?;
            let had_url = data.settings.source.as_ref().map(|s| s.url.clone());
            let next_url = edit_clone
                .url
                .as_ref()
                .map(|u| u.trim().to_string())
                .filter(|u| !u.is_empty());
            let was_auto_sync = if is_server {
                data.settings
                    .source
                    .as_ref()
                    .is_some_and(|s| next_url.as_deref() == Some(s.url.as_str()) && s.auto_sync_minutes.is_some())
            } else {
                let mut prefs = storage.prefs().workspace(target_id.clone()).await.unwrap_or_default();
                let had_sync = next_url
                    .as_deref()
                    .is_some_and(|url| prefs.auto_sync_sources.contains_key(url));
                apply_source_prefs(
                    &mut prefs,
                    had_url.as_deref(),
                    next_url.as_deref(),
                    edit_clone.auto_sync,
                    edit_clone.interval_minutes,
                    &data.folders,
                );
                storage.prefs().set_workspace(target_id.clone(), prefs).await?;
                had_sync
            };
            let auto_sync_minutes =
                (is_server && edit_clone.auto_sync).then_some(clamp_source_sync_minutes(edit_clone.interval_minutes));
            let next_source = next_url.clone().map(|url| {
                let folder = (had_url.as_deref() == Some(url.as_str()))
                    .then(|| data.settings.source.as_ref().and_then(|s| s.folder.clone()))
                    .flatten()
                    .filter(|f| data.folders.iter().any(|k| &k.id == f));
                ImportSource {
                    url,
                    folder,
                    auto_sync_minutes,
                }
            });
            if let Some(settings) = settings_from_source_edit(&data.settings, &edit_clone, next_source) {
                storage.tree().set_project_settings(target_id, settings).await?;
            }
            let url_changed = next_url != had_url;
            let should_fetch = next_url.as_deref().is_some_and(|url| {
                url_changed
                    || (!was_auto_sync && edit_clone.auto_sync)
                    || (data.apis.is_empty() && (!import::local_address(url) || edit_clone.auto_sync))
            });
            Ok((updated, next_url, should_fetch))
        });
        run_store(cx, call, move |this, result, cx| match result {
            Ok((updated, next_url, should_fetch)) => {
                if let Some(found) = this.listed.iter_mut().find(|found| found.id == updated.id) {
                    *found = updated;
                }
                if let Some((desktop, binding)) = copy.clone() {
                    this.mark_unsynced(desktop, binding, cx);
                }
                this.show();
                this.reload_sources(cx);
                cx.notify();
                if should_fetch && let Some(url) = next_url {
                    this.fetch_and_merge_source(id, url, copy, cx);
                }
            }
            Err(error) => cx.emit(DashboardEvent::Failed(error)),
        });
    }

    fn fetch_and_merge_source(
        &mut self,
        id: CollectionId,
        url: String,
        copy: Option<(Desktop, CopyBinding)>,
        cx: &mut Context<Self>,
    ) {
        let Some(store) = cx.try_global::<super::AppStore>().cloned() else {
            return;
        };
        let storage = self.storage.clone();
        let task = store.fetch_text(url, cx);
        cx.spawn(async move |this, cx| {
            let parsed = match task.await {
                Ok(text) => {
                    cx.background_spawn(async move {
                        import::parse(&text)
                            .map_err(|failure| t!("import.unreadable", why = i18n::import_error(&failure)).to_string())
                    })
                    .await
                }
                Err(why) => Err(t!("import.fetch_failed", why = why).to_string()),
            };
            match parsed {
                Ok(mut bundle) => {
                    let lost = std::mem::take(&mut bundle.lost);
                    let target = id.clone();
                    let merged = cx
                        .background_spawn(async move { merge_bundle_into_storage(&storage, &target, bundle).await })
                        .await;
                    let _ = this.update(cx, |this, cx| match merged {
                        Ok(count) => {
                            this.api_counts.get_or_insert_with(BTreeMap::new).insert(id, count);
                            if let Some((desktop, binding)) = copy {
                                this.mark_unsynced(desktop, binding, cx);
                            }
                            if !lost.is_empty() {
                                cx.emit(DashboardEvent::ImportReport(Arc::new(lost)));
                            }
                            cx.notify();
                        }
                        Err(error) => cx.emit(DashboardEvent::Failed(error)),
                    });
                }
                Err(why) => {
                    let _ = this.update(cx, |_, cx| cx.emit(DashboardEvent::SourceFailed(why)));
                }
            }
        })
        .detach();
    }

    fn mark_unsynced(&mut self, desktop: Desktop, binding: CopyBinding, cx: &mut Context<Self>) {
        let binding = CopyBinding {
            unsynced: true,
            ..binding
        };
        let call = desktop.copies.bind(binding.clone());
        run_store(cx, call, move |this, result, cx| match result {
            Ok(()) => {
                this.note_bound(vec![binding], cx);
                cx.emit(DashboardEvent::Unsynced);
            }
            Err(error) => cx.emit(DashboardEvent::Failed(error)),
        });
    }

    /// F2.4. The view asks first. The desktop's copy of a server project
    /// goes from the server first, then from here with its binding.
    pub fn delete(&mut self, id: CollectionId, cx: &mut Context<Self>) {
        let deleted = id.clone();
        let local = self.storage.clone();
        let call: StoreFuture<()> = match self.desktop.clone().filter(|_| self.mine(&id).is_some()) {
            Some(desktop) => Box::pin(async move {
                desktop.server.collections().delete(id.clone()).await?;
                local.collections().delete(id).await
            }),
            None => local.collections().delete(id),
        };
        run_store(cx, call, move |this, result, cx| match result {
            Ok(()) => {
                this.listed.retain(|found| found.id != deleted);
                this.drafts.remove(&deleted);
                if let Some(scope) = this.local_scope() {
                    local_items::remove(&scope, &deleted);
                }
                this.bound.retain(|found| found.collection != deleted);
                if let Some(server) = &this.server_state {
                    server.update(cx, |server, cx| server.forget_bound(&deleted, cx));
                }
                this.show();
                cx.emit(DashboardEvent::Deleted(deleted));
                cx.notify();
            }
            Err(error) => cx.emit(DashboardEvent::Failed(error)),
        });
    }

    fn update_draft(
        &mut self,
        id: CollectionId,
        edit: CollectionEdit,
        source: Option<ProjectSourceEdit>,
        cx: &mut Context<Self>,
    ) {
        let name = match rules::required_name(&edit.name) {
            Ok(name) => name,
            Err(error) => return cx.emit(DashboardEvent::Failed(error)),
        };
        let description = edit.description;
        if let Some(mut draft) = self.drafts.get(&id).map(|draft| Draft::clone(draft)) {
            // An older draft is the project whole: the name is one of its
            // fields. A new one records the name as a change, over the
            // outline it already cached.
            if let Some(config) = draft.config.as_mut() {
                config.name = name;
                config.description = description;
            } else {
                set_draft_describe(&mut draft, name, description);
            }
            return self.finish_draft_update(id, draft, source, cx);
        }
        // The card's rename does not read every request. The outline is
        // cached so a refresh offline can show the change; without it the
        // change is still kept.
        let listed_base = self
            .listed
            .iter()
            .find(|found| found.id == id)
            .map(|found| found.revision);
        let call = self.storage.tree().outline(id.clone());
        run_store(cx, call, move |this, result, cx| {
            let (base, outline) = match result {
                Ok(at) => (Some(at.revision), Some(at.outline)),
                Err(error) => {
                    warn!(%error, "the outline could not be read; the rename is kept without it");
                    (listed_base, None)
                }
            };
            let draft = Draft::edits(
                base,
                ProjectChanges {
                    ops: vec![ProjectOp::Describe { name, description }],
                },
                outline,
            );
            this.finish_draft_update(id, draft, source, cx);
        });
    }

    fn finish_draft_update(
        &mut self,
        id: CollectionId,
        mut draft: Draft,
        source: Option<ProjectSourceEdit>,
        cx: &mut Context<Self>,
    ) {
        let Some(source_edit) = source else {
            return self.keep_draft(id, draft, cx);
        };
        let had_url = draft_settings(&draft).source.as_ref().map(|source| source.url.clone());
        let next_url = source_edit
            .url
            .as_ref()
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty());
        let folders = draft_folders(&draft);
        let auto_sync_minutes = source_edit
            .auto_sync
            .then_some(clamp_source_sync_minutes(source_edit.interval_minutes));
        let next_source = next_url.clone().map(|url| {
            let folder = (had_url.as_deref() == Some(url.as_str()))
                .then(|| {
                    draft_settings(&draft)
                        .source
                        .as_ref()
                        .and_then(|source| source.folder.clone())
                })
                .flatten()
                .filter(|folder| folders.iter().any(|known| &known.id == folder));
            ImportSource {
                url,
                folder,
                auto_sync_minutes,
            }
        });
        set_draft_source(&mut draft, next_source, source_edit.public_docs);
        let empty_apis = draft_has_no_apis(&draft);
        self.keep_draft(id.clone(), draft.clone(), cx);
        self.reload_sources(cx);

        // When server auto-sync is enabled, skip fetching and stuffing a whole-project
        // snapshot into browser `localStorage`; syncing the draft hands off to the bridge.
        if !source_edit.auto_sync
            && let Some(url) = next_url
        {
            let url_changed = Some(&url) != had_url.as_ref();
            let should_fetch = url_changed || (empty_apis && !import::local_address(&url));
            if should_fetch {
                self.fetch_and_merge_draft_source(id, url, cx);
            }
        }
    }

    fn fetch_and_merge_draft_source(&mut self, id: CollectionId, url: String, cx: &mut Context<Self>) {
        let Some(store) = cx.try_global::<super::AppStore>().cloned() else {
            return;
        };
        let Some(collection) = self.listed.iter().find(|c| c.id == id).cloned() else {
            return;
        };
        let storage = self.storage.clone();
        let task = store.fetch_text(url, cx);
        cx.spawn(async move |this, cx| {
            let parsed = match task.await {
                Ok(text) => {
                    cx.background_spawn(async move {
                        import::parse(&text)
                            .map_err(|failure| t!("import.unreadable", why = i18n::import_error(&failure)).to_string())
                    })
                    .await
                }
                Err(why) => Err(t!("import.fetch_failed", why = why).to_string()),
            };
            match parsed {
                Ok(bundle) => {
                    let current_draft = this
                        .read_with(cx, |this, _| this.drafts.get(&id).map(|d| Draft::clone(d)))
                        .ok()
                        .flatten();
                    let Some(draft) = current_draft else {
                        return;
                    };
                    let col = collection.clone();
                    let stored = draft.config.clone();
                    let changes = draft.changes.clone();
                    let base = draft.base;
                    let merged = cx
                        .background_spawn(async move {
                            // A changes-only draft has no bodies. The bundle
                            // merges onto the server's requests, with the
                            // changes already applied, and the result is kept
                            // whole: a later sync replaces, it does not merge
                            // onto stubs.
                            let config = match stored {
                                Some(config) => config,
                                None => {
                                    let mut config = storage.tree().config(col.id.clone()).await?.config;
                                    sync::apply_changes(&mut config, &changes).map_err(StoreError::from)?;
                                    config
                                }
                            };
                            let memory = MemoryStore::new();
                            memory.hold(col.clone(), config)?;
                            merge_bundle_into_storage(&memory.storage(), &col.id, bundle).await?;
                            memory.project(&col.id)
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| match merged {
                        Ok(updated_config) => {
                            this.keep_draft(id, Draft::whole(base, updated_config), cx);
                        }
                        Err(error) => cx.emit(DashboardEvent::Failed(error)),
                    });
                }
                Err(why) => {
                    let _ = this.update(cx, |_, cx| cx.emit(DashboardEvent::SourceFailed(why)));
                }
            }
        })
        .detach();
    }

    /// Kept in this browser; when it cannot be, it still shows until the
    /// page goes (server-sync §4).
    fn keep_draft(&mut self, id: CollectionId, draft: Draft, cx: &mut Context<Self>) {
        let Some(scope) = self.scope.as_deref() else { return };
        let kept = drafts_local::set(scope, &id, &draft);
        self.drafts.insert(id, Rc::new(draft));
        self.show();
        cx.emit(if kept {
            DashboardEvent::Unsynced
        } else {
            DashboardEvent::NotKept
        });
        cx.notify();
    }

    /// Pushes `id`'s changes (server-sync §3.3): only where the server is
    /// still at their base, or `over` whatever it has.
    pub fn sync(&mut self, id: &CollectionId, over: bool, cx: &mut Context<Self>) {
        let Some(collection) = self.collections.iter().find(|collection| &collection.id == id).cloned() else {
            return;
        };
        if self.syncing.contains(id) {
            return;
        }
        if let Some(listed) = self.listed.iter().find(|listed| &listed.id == id).cloned()
            && let Some(draft) = self.draft(&listed).cloned()
        {
            return self.sync_draft(collection, draft, over, cx);
        }
        let (Some(desktop), Some(binding)) = (self.desktop.clone(), self.mine(id).cloned()) else {
            return;
        };
        self.syncing.insert(id.clone());
        let local = self.storage.clone();
        let call: StoreFuture<(Pushed, Option<CopyBinding>)> = Box::pin(async move {
            let config = local.tree().config(binding.collection.clone()).await?.config;
            let (server, id) = (desktop.server.clone(), binding.collection.clone());
            // The reader's own items stay here (server-sync §3.4).
            let scope = desktop.scope();
            let mut own = local_items::get(&scope, &id);
            let config = own.syncable(&config);
            let pushed = if over {
                copy::push_over(server, id.clone(), config.clone()).await?
            } else {
                copy::push(server, id.clone(), config.clone(), binding.base).await?
            };
            let Pushed::Written(revision) = pushed else {
                return Ok((pushed, None));
            };
            own.level_with(&config);
            local_items::set(&scope, &id, &own);
            let level = CopyBinding {
                base: Some(revision),
                unsynced: false,
                ..binding
            };
            desktop.copies.bind(level.clone()).await?;
            desktop.copies.set_base_config(id, Some(config)).await?;
            Ok((pushed, Some(level)))
        });
        let id = id.clone();
        run_store(cx, call, move |this, result, cx| {
            this.heard_from_server(result.as_ref().err(), cx);
            match result {
                Ok((Pushed::Written(_), level)) => {
                    this.syncing.remove(&id);
                    this.note_bound(level.into_iter().collect(), cx);
                    cx.emit(DashboardEvent::Synced(collection));
                    this.reload(cx);
                }
                Ok((Pushed::Conflict, _)) => {
                    let Some(desktop) = this.desktop.clone() else {
                        this.syncing.remove(&id);
                        return;
                    };
                    let base_rev = this.mine(&id).and_then(|b| b.base);
                    let versions = cx.try_global::<AppStore>().and_then(|s| s.versions(cx));
                    let ctx = super::sync_merge::DesktopMergeContext {
                        local: this.storage.clone(),
                        server: desktop.server.clone(),
                        copies: desktop.copies.clone(),
                        versions,
                        account: desktop.account.clone(),
                        scope: desktop.scope(),
                    };
                    let merge = super::sync_merge::resolve_for_desktop_dashboard(ctx, collection.clone(), base_rev);
                    run_store(cx, merge, move |this, res, cx| {
                        this.finish_dashboard_merge(id, collection, res, cx);
                    });
                }
                Err(error) => {
                    this.syncing.remove(&id);
                    cx.emit(DashboardEvent::Failed(error));
                }
            }
            cx.notify();
        });
        cx.notify();
    }

    fn sync_draft(&mut self, collection: Collection, draft: Draft, over: bool, cx: &mut Context<Self>) {
        let (server, id) = (self.storage.clone(), collection.id.clone());
        self.syncing.insert(id.clone());
        // The reader's own items stay in this browser (server-sync §3.4).
        let scope = self.scope.clone().unwrap_or_default();
        let mut own = local_items::get(&scope, &id);
        // An older draft still replaces the project. A changes-only one
        // merges, so an API the reader never opened stays on the server.
        let Some(config) = draft.config.clone() else {
            let members = own.members(&draft_folders(&draft));
            let changes = copy::filter_changes(&draft.changes, &members);
            let sent = changes.clone();
            let base = if over { None } else { draft.base };
            let merging = id.clone();
            let call: StoreFuture<Pushed> = Box::pin(async move {
                match server.tree().merge(merging, changes, base).await {
                    Ok(revision) => Ok(Pushed::Written(revision)),
                    Err(StoreError::Stale { .. }) => Ok(Pushed::Conflict),
                    Err(error) => Err(error),
                }
            });
            let draft_for_merge = draft.clone();
            run_store(cx, call, move |this, result, cx| {
                match result {
                    Ok(Pushed::Written(revision)) => {
                        this.syncing.remove(&id);
                        // Unless it changed in another tab meanwhile.
                        if let Some(scope) = this.scope.as_deref()
                            && drafts_local::get(scope, &id).as_ref() == Some(&draft)
                        {
                            let mut left = draft;
                            copy::drain_sent(&mut left.changes, &sent);
                            let members = local_items::get(scope, &id).members(&draft_folders(&left));
                            if copy::filter_changes(&left.changes, &members).is_empty() {
                                drafts_local::remove(scope, &id);
                            } else {
                                left.base = Some(revision);
                                drafts_local::set(scope, &id, &left);
                            }
                        }
                        cx.emit(DashboardEvent::Synced(collection));
                        this.reload(cx);
                    }
                    Ok(Pushed::Conflict) => {
                        let versions = cx.try_global::<AppStore>().and_then(|s| s.versions(cx));
                        let ctx = super::sync_merge::DraftMergeContext {
                            server: this.storage.clone(),
                            versions,
                            scope: this.scope.clone().unwrap_or_default(),
                        };
                        let merge =
                            super::sync_merge::resolve_for_draft_dashboard(ctx, collection.clone(), draft_for_merge);
                        run_store(cx, merge, move |this, res, cx| {
                            this.finish_dashboard_merge(id, collection, res, cx);
                        });
                    }
                    Err(error) => {
                        this.syncing.remove(&id);
                        cx.emit(DashboardEvent::Failed(error));
                    }
                }
                cx.notify();
            });
            cx.notify();
            return;
        };
        let config = own.syncable(&config);
        let call = if over {
            copy::push_over(server, id.clone(), config.clone())
        } else {
            copy::push(server, id.clone(), config.clone(), draft.base)
        };
        let draft_for_merge = draft.clone();
        run_store(cx, call, move |this, result, cx| {
            match result {
                Ok(Pushed::Written(_)) => {
                    this.syncing.remove(&id);
                    // Unless it changed in another tab meanwhile.
                    if let Some(scope) = this.scope.as_deref()
                        && drafts_local::get(scope, &id).as_ref() == Some(&draft)
                    {
                        drafts_local::remove(scope, &id);
                    }
                    own.level_with(&config);
                    local_items::set(&scope, &id, &own);
                    cx.emit(DashboardEvent::Synced(collection));
                    this.reload(cx);
                }
                Ok(Pushed::Conflict) => {
                    let versions = cx.try_global::<AppStore>().and_then(|s| s.versions(cx));
                    let ctx = super::sync_merge::DraftMergeContext {
                        server: this.storage.clone(),
                        versions,
                        scope: this.scope.clone().unwrap_or_default(),
                    };
                    let merge =
                        super::sync_merge::resolve_for_draft_dashboard(ctx, collection.clone(), draft_for_merge);
                    run_store(cx, merge, move |this, res, cx| {
                        this.finish_dashboard_merge(id, collection, res, cx);
                    });
                }
                Err(error) => {
                    this.syncing.remove(&id);
                    cx.emit(DashboardEvent::Failed(error));
                }
            }
            cx.notify();
        });
        cx.notify();
    }

    /// Pushes a user-resolved 3-way merge (`resolved`) from the dashboard conflict dialog.
    pub fn apply_merge(
        &mut self,
        id: CollectionId,
        resolved: ProjectConfig,
        prev_theirs: ProjectConfig,
        theirs_rev: u64,
        local_count: usize,
        cx: &mut Context<Self>,
    ) {
        if self.syncing.contains(&id) {
            return;
        }
        let Some(collection) = self
            .collections
            .iter()
            .chain(&self.listed)
            .find(|collection| collection.id == id)
            .cloned()
        else {
            return;
        };
        let versions = cx.try_global::<AppStore>().and_then(|s| s.versions(cx));
        if let Some(desktop) = self.desktop.clone()
            && self.mine(&id).is_some()
        {
            self.syncing.insert(id.clone());
            let ctx = super::sync_merge::DesktopMergeContext {
                local: self.storage.clone(),
                server: desktop.server.clone(),
                copies: desktop.copies.clone(),
                versions,
                account: desktop.account.clone(),
                scope: desktop.scope(),
            };
            let call = super::sync_merge::push_resolved_desktop_dashboard(
                ctx,
                collection.clone(),
                resolved,
                prev_theirs,
                theirs_rev,
                local_count,
            );
            run_store(cx, call, move |this, res, cx| {
                this.finish_dashboard_merge(id, collection, res, cx);
            });
            cx.notify();
            return;
        }
        if let Some(scope) = self.scope.clone() {
            self.syncing.insert(id.clone());
            let ctx = super::sync_merge::DraftMergeContext {
                server: self.storage.clone(),
                versions,
                scope,
            };
            let call = super::sync_merge::push_resolved_draft_dashboard(
                ctx,
                collection.clone(),
                resolved,
                prev_theirs,
                theirs_rev,
                local_count,
            );
            run_store(cx, call, move |this, res, cx| {
                this.finish_dashboard_merge(id, collection, res, cx);
            });
            cx.notify();
        }
    }

    fn finish_dashboard_merge(
        &mut self,
        id: CollectionId,
        collection: Collection,
        result: Result<super::sync_merge::MergeResolution, StoreError>,
        cx: &mut Context<Self>,
    ) {
        self.syncing.remove(&id);
        self.heard_from_server(result.as_ref().err(), cx);
        match result {
            Ok(super::sync_merge::MergeResolution::AutoMerged(done)) => {
                if let Some(binding) = done.binding {
                    self.note_bound(vec![binding], cx);
                }
                cx.emit(DashboardEvent::AutoMerged(collection));
                self.reload(cx);
            }
            Ok(super::sync_merge::MergeResolution::Conflict(prepared)) => {
                cx.emit(DashboardEvent::MergeConflict(prepared));
            }
            Err(error) => cx.emit(DashboardEvent::Failed(error)),
        }
        cx.notify();
    }

    /// Whether `id` is the signed-in account's copy of a server project,
    /// on the desktop: its card says so, offline too.
    pub fn from_server(&self, id: &CollectionId) -> bool {
        self.mine(id).is_some()
    }

    /// Whether the project has an online documentation page. A page's
    /// projects all do. On the desktop, only a server project's copy does.
    /// `None` is a project that does not exist yet: a page will host it,
    /// this machine will not.
    pub fn serves_docs(&self, id: Option<&CollectionId>) -> bool {
        if self.scope.is_some() {
            return true;
        }
        id.is_some_and(|id| self.from_server(id))
    }

    /// G1: whether `id` is one of this machine's own projects, which the
    /// signed-in desktop, within reach of its server, may upload.
    pub fn uploads(&self, id: &CollectionId) -> bool {
        self.desktop.is_some()
            && self.reached
            && !self.bound.iter().any(|binding| &binding.collection == id)
            && self.listed.iter().any(|collection| &collection.id == id)
    }

    /// G1: this machine's project `id` made the server's, under `owner`
    /// (the account's own space for `None`), with its id and all it holds;
    /// here it is the account's copy of it from then on.
    pub fn upload(&mut self, id: &CollectionId, owner: Option<TeamId>, cx: &mut Context<Self>) {
        let Some(desktop) = self.desktop.clone().filter(|_| self.uploads(id)) else {
            return;
        };
        if !self.syncing.insert(id.clone()) {
            return;
        }
        let call = upload_copy(desktop, self.storage.clone(), id.clone(), owner);
        let id = id.clone();
        run_store(cx, call, move |this, result, cx| {
            this.syncing.remove(&id);
            match result {
                Ok((collection, binding)) => {
                    this.note_bound(vec![binding], cx);
                    cx.emit(DashboardEvent::Uploaded(collection));
                    this.reload_listed(true, cx);
                }
                Err(error) => cx.emit(DashboardEvent::Failed(error)),
            }
            cx.notify();
        });
        cx.notify();
    }

    /// Gives `id`'s unsynced changes up: a page's draft goes, and it opens
    /// as the server has it; the desktop's copy is pulled again — when the
    /// server can be reached, else it stays.
    pub fn discard(&mut self, id: &CollectionId, cx: &mut Context<Self>) {
        if let Some(scope) = self.scope.as_deref() {
            drafts_local::remove(scope, id);
            self.drafts.remove(id);
            self.show();
            return cx.notify();
        }
        let (Some(desktop), Some(collection)) = (
            self.desktop.clone(),
            self.collections.iter().find(|collection| &collection.id == id).cloned(),
        ) else {
            return;
        };
        self.pull(desktop, vec![collection], None, cx);
    }
}

/// G1: `id`, one of this machine's projects in `local`, made on the server
/// under `owner` with the same id — so its history, pins and the reader's
/// state stay with it — then given all it holds at once, and bound here as
/// the account's copy at the server's revision. A server that makes it
/// under another id is too old to keep ids: what it made goes again, as
/// does the project when its content is refused.
fn upload_copy(
    desktop: Desktop,
    local: Storage,
    id: CollectionId,
    owner: Option<TeamId>,
) -> StoreFuture<(Collection, CopyBinding)> {
    Box::pin(async move {
        let config = local.tree().config(id.clone()).await?.config;
        let made = desktop
            .server
            .collections()
            .create(NewCollection {
                id: Some(id.clone()),
                name: config.name.clone(),
                description: config.description.clone(),
                owner,
            })
            .await?;
        if made.id != id {
            let _ = desktop.server.collections().delete(made.id).await;
            return Err(StoreError::Backend {
                message: "the server made the project under another id: update it to upload projects".into(),
            });
        }
        let revision = match desktop
            .server
            .tree()
            .replace(id.clone(), config.clone(), Some(made.revision))
            .await
        {
            Ok(revision) => revision,
            Err(error) => {
                let _ = desktop.server.collections().delete(id.clone()).await;
                return Err(error);
            }
        };
        // As a pulled copy is: level with what the server has now.
        let scope = desktop.scope();
        let mut own = local_items::get(&scope, &id);
        own.level_with(&own.syncable(&config));
        local_items::set(&scope, &id, &own);
        let binding = CopyBinding {
            collection: id.clone(),
            account: desktop.account.clone(),
            base: Some(revision),
            unsynced: false,
        };
        desktop.copies.bind(binding.clone()).await?;
        desktop
            .copies
            .set_base_config(id.clone(), Some(own.syncable(&config)))
            .await?;
        Ok((Collection { revision, ..made }, binding))
    })
}

/// The server's `projects` as copies here in `local`, level with it, the
/// reader's own items put back (server-sync §3.4): what they bind.
fn pull_copies(desktop: Desktop, local: Storage, projects: Vec<Collection>) -> StoreFuture<Vec<CopyBinding>> {
    Box::pin(async move {
        let mut bound = Vec::new();
        let scope = desktop.scope();
        for project in projects {
            let at = desktop.server.tree().config(project.id.clone()).await?;
            let mut own = local_items::get(&scope, &project.id);
            desktop
                .copies
                .keep_copy(project.clone(), own.restore(at.config))
                .await?;
            let held = local.tree().config(project.id.clone()).await?.config;
            own.keep(&held);
            let syncable = own.syncable(&held);
            own.level_with(&syncable);
            local_items::set(&scope, &project.id, &own);
            let binding = CopyBinding {
                collection: project.id.clone(),
                account: desktop.account.clone(),
                base: Some(at.revision),
                unsynced: false,
            };
            desktop.copies.bind(binding.clone()).await?;
            desktop.copies.set_base_config(project.id, Some(syncable)).await?;
            bound.push(binding);
        }
        Ok(bound)
    })
}

/// The name a card shows for `draft`: the whole draft's, else the last
/// rename, else the name the server listed.
fn draft_title(draft: &Draft, listed: &Collection) -> (String, String) {
    if let Some(config) = &draft.config {
        return (config.name.clone(), config.description.clone());
    }
    for op in draft.changes.ops.iter().rev() {
        if let ProjectOp::Describe { name, description } = op {
            return (name.clone(), description.clone());
        }
    }
    (listed.name.clone(), listed.description.clone())
}

/// The source a draft already decided, when it has: the whole project's,
/// or the last settings change. `None` when the draft did not touch it, so
/// the caller reads the outline.
fn draft_source(draft: &Draft) -> Option<Option<ImportSource>> {
    if let Some(config) = &draft.config {
        return Some(config.settings.source.clone());
    }
    for op in draft.changes.ops.iter().rev() {
        if let ProjectOp::ProjectSettings { settings } = op {
            return Some(settings.source.clone());
        }
    }
    None
}

/// Settings as the draft has them: the whole project's, else the last
/// settings change, else the cached outline's.
fn draft_settings(draft: &Draft) -> ProjectSettings {
    if let Some(config) = &draft.config {
        return config.settings.clone();
    }
    for op in draft.changes.ops.iter().rev() {
        if let ProjectOp::ProjectSettings { settings } = op {
            return settings.clone();
        }
    }
    draft
        .outline
        .as_ref()
        .map(|outline| outline.settings.clone())
        .unwrap_or_default()
}

/// Folders the draft knows: the whole project's, or the outline plus
/// folders a change created.
fn draft_folders(draft: &Draft) -> Vec<Folder> {
    let Some(config) = &draft.config else {
        let mut folders = draft
            .outline
            .as_ref()
            .map(|outline| outline.folders.clone())
            .unwrap_or_default();
        for op in &draft.changes.ops {
            match op {
                ProjectOp::CreateFolder { folder, .. } => {
                    if !folders.iter().any(|found| found.id == folder.id) {
                        folders.push(folder.clone());
                    }
                }
                ProjectOp::Import { folders: more, .. } => {
                    for folder in more {
                        if !folders.iter().any(|found| found.id == folder.id) {
                            folders.push(folder.clone());
                        }
                    }
                }
                ProjectOp::Delete { item } => folders.retain(|folder| &folder.id != item),
                _ => {}
            }
        }
        return folders;
    };
    config.folders.clone()
}

/// Whether the draft's project has no API yet: what decides a source URL
/// is fetched on its own.
fn draft_has_no_apis(draft: &Draft) -> bool {
    if let Some(config) = &draft.config {
        return config.apis.is_empty();
    }
    let mut ids: Vec<_> = draft
        .outline
        .as_ref()
        .map(|outline| outline.apis.iter().map(|api| api.id.clone()).collect())
        .unwrap_or_default();
    for op in &draft.changes.ops {
        match op {
            ProjectOp::CreateApi { api, .. } => ids.push(api.id.clone()),
            ProjectOp::Import { apis, .. } => ids.extend(apis.iter().map(|api| api.id.clone())),
            ProjectOp::Delete { item } => ids.retain(|id| id != item),
            _ => {}
        }
    }
    ids.is_empty()
}

/// The name and description, as one change. An older whole draft is not
/// this: its name is a field of the configuration.
fn set_draft_describe(draft: &mut Draft, name: String, description: String) {
    draft.changes.ops.retain(|op| !matches!(op, ProjectOp::Describe { .. }));
    draft.changes.ops.push(ProjectOp::Describe { name, description });
}

/// `source` on the draft, and whether its online page is public when
/// `public_docs` is `Some`. A whole draft keeps both on the configuration.
/// A changes-only one records the settings, other fields as they were.
fn set_draft_source(draft: &mut Draft, source: Option<ImportSource>, public_docs: Option<bool>) {
    if let Some(config) = draft.config.as_mut() {
        config.settings.source = source;
        if let Some(public_docs) = public_docs {
            config.settings.public_docs = public_docs;
        }
        return;
    }
    let mut settings = draft_settings(draft);
    settings.source = source;
    if let Some(public_docs) = public_docs {
        settings.public_docs = public_docs;
    }
    draft
        .changes
        .ops
        .retain(|op| !matches!(op, ProjectOp::ProjectSettings { .. }));
    draft.changes.ops.push(ProjectOp::ProjectSettings { settings });
}

/// Settings to store when the source address or the public page actually
/// changes. Other fields of `current` stay.
fn settings_from_source_edit(
    current: &ProjectSettings,
    edit: &ProjectSourceEdit,
    next_source: Option<ImportSource>,
) -> Option<ProjectSettings> {
    let public_docs = edit.public_docs.unwrap_or(current.public_docs);
    if current.source == next_source && current.public_docs == public_docs {
        return None;
    }
    Some(ProjectSettings {
        source: next_source,
        public_docs,
        ..current.clone()
    })
}

/// B10: updates `prefs` for a project's source URL change, pruning `had_url`
/// when it is no longer used by any folder in `folders`.
fn apply_source_prefs(
    prefs: &mut WorkspacePrefs,
    had_url: Option<&str>,
    next_url: Option<&str>,
    auto_sync: bool,
    interval_minutes: u32,
    folders: &[Folder],
) {
    if let Some(old_url) = had_url
        && next_url != Some(old_url)
    {
        let still_on_folder = folders
            .iter()
            .any(|folder| folder.settings.source.as_deref() == Some(old_url));
        if !still_on_folder {
            prefs.auto_fetch_sources.retain(|kept| kept != old_url);
            prefs.auto_sync_sources.remove(old_url);
        }
    }
    if let Some(url) = next_url {
        let interval = clamp_source_sync_minutes(interval_minutes);
        if auto_sync {
            prefs.auto_fetch_sources.retain(|kept| kept != url);
            prefs.auto_sync_sources.insert(url.to_string(), interval);
        } else {
            prefs.auto_sync_sources.remove(url);
        }
    }
}

/// B7 / B10: merges `bundle` into `collection` in `storage` (updating
/// existing APIs with the same method + path and adding new ones, plus
/// importing auth and environments), returning the resulting API count.
async fn merge_bundle_into_storage(
    storage: &Storage,
    collection: &CollectionId,
    bundle: ImportBundle,
) -> Result<usize, StoreError> {
    let mut data = storage.tree().load(collection.clone()).await?;
    let target_parent = data
        .settings
        .source
        .as_ref()
        .and_then(|s| s.folder.as_ref())
        .filter(|folder| data.folders.iter().any(|known| &known.id == *folder))
        .cloned();
    let merge = cyberapi_core::import::merge::merge(&data, target_parent.as_ref(), &bundle.items, true);
    let mut settings_dirty = false;
    for (name, schema) in bundle.schemas {
        if data.settings.schemas.get(&name) != Some(&schema) {
            data.settings.schemas.insert(name, schema);
            settings_dirty = true;
        }
    }
    if bundle.auth.signs() && !data.settings.auth.signs() {
        data.settings.auth = bundle.auth;
        settings_dirty = true;
    }
    match &target_parent {
        None => {
            if !bundle.pre_request_script.trim().is_empty() {
                data.settings.pre_request_script = bundle.pre_request_script;
                settings_dirty = true;
            }
            if !bundle.post_response_script.trim().is_empty() {
                data.settings.post_response_script = bundle.post_response_script;
                settings_dirty = true;
            }
            if settings_dirty {
                storage
                    .tree()
                    .set_project_settings(collection.clone(), data.settings.clone())
                    .await?;
            }
        }
        Some(folder_id) => {
            if settings_dirty {
                storage
                    .tree()
                    .set_project_settings(collection.clone(), data.settings.clone())
                    .await?;
            }
            if (!bundle.pre_request_script.trim().is_empty() || !bundle.post_response_script.trim().is_empty())
                && let Some(folder) = data.folders.iter().find(|f| &f.id == folder_id).cloned()
            {
                let mut settings = folder.settings;
                if !bundle.pre_request_script.trim().is_empty() {
                    settings.pre_request_script = bundle.pre_request_script;
                }
                if !bundle.post_response_script.trim().is_empty() {
                    settings.post_response_script = bundle.post_response_script;
                }
                storage
                    .tree()
                    .set_folder_settings(collection.clone(), folder_id.clone(), settings)
                    .await?;
            }
        }
    }
    for (id, request) in merge.updates {
        let saved = storage.tree().save_request(collection.clone(), id, request).await?;
        if let Some(found) = data.apis.iter_mut().find(|api| api.id == saved.id) {
            *found = saved;
        }
    }
    for (id, name) in merge.renames {
        storage
            .tree()
            .rename(collection.clone(), id.clone(), name.clone())
            .await?;
        if let Some(found) = data.apis.iter_mut().find(|api| api.id == id) {
            found.name = name.trim().to_string();
        }
    }
    for (place, items) in merge.additions {
        let imported = storage.tree().import(collection.clone(), place, items).await?;
        data.folders.extend(imported.folders);
        data.apis.extend(imported.apis);
        data.apply(&imported.change);
    }
    let existing_vars = storage
        .variables()
        .list(collection.clone(), VariableCategory::Environment)
        .await?;
    for (name, value) in bundle.environment {
        if (!name.trim().is_empty() || !value.trim().is_empty())
            && !existing_vars.iter().any(|v| v.environment.is_none() && v.name == name)
        {
            let _ = storage
                .variables()
                .create(NewVariable {
                    collection: collection.clone(),
                    category: VariableCategory::Environment,
                    environment: None,
                    name,
                    value,
                    enabled: true,
                })
                .await;
        }
    }
    let existing_envs = storage.variables().environments(collection.clone()).await?;
    let mut imported_env_meta = Vec::new();
    for imported_env in bundle.environments {
        let name = imported_env.name.trim().to_string();
        if name.is_empty() {
            continue;
        }
        let env_id = if let Some(existing) = existing_envs.iter().find(|e| e.name.eq_ignore_ascii_case(&name)) {
            Some(existing.id.clone())
        } else if let Ok(created) = storage.variables().create_environment(collection.clone(), name).await {
            for (var_name, value) in imported_env.variables {
                if !var_name.trim().is_empty() || !value.trim().is_empty() {
                    let _ = storage
                        .variables()
                        .create(NewVariable {
                            collection: collection.clone(),
                            category: VariableCategory::Environment,
                            environment: Some(created.id.clone()),
                            name: var_name,
                            value,
                            enabled: true,
                        })
                        .await;
                }
            }
            Some(created.id)
        } else {
            None
        };
        if let Some(id) = env_id {
            imported_env_meta.push((id, imported_env.color, imported_env.protected));
        }
    }
    let mut settings_changed = false;
    for (id, color, protected) in imported_env_meta {
        if let Some(color) = color
            && !data.settings.environment_colors.contains_key(&id)
        {
            data.settings.environment_colors.insert(id.clone(), color);
            settings_changed = true;
        }
        if protected && !data.settings.protected_environments.contains(&id) {
            data.settings.protected_environments.push(id);
            settings_changed = true;
        }
    }
    if settings_changed {
        storage
            .tree()
            .set_project_settings(collection.clone(), data.settings.clone())
            .await?;
    }
    Ok(data.apis.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_core::access::CollectionRole;
    use cyberapi_core::sync::ProjectConfig;
    use cyberapi_store::MemoryStore;
    use gpui_kit::{Entity, TestAppContext};
    use std::cell::RefCell;
    use std::rc::Rc;

    const READER: &str = "bob";

    async fn project(storage: &Storage, name: &str) -> Collection {
        storage
            .collections()
            .create(NewCollection {
                name: name.into(),
                ..Default::default()
            })
            .await
            .expect("create")
    }

    fn names(state: &Entity<DashboardState>, cx: &mut TestAppContext) -> Vec<String> {
        state.read_with(cx, |state, _| {
            state.collections().iter().map(|found| found.name.clone()).collect()
        })
    }

    fn edit(name: &str) -> CollectionEdit {
        CollectionEdit {
            name: name.into(),
            description: "d".into(),
        }
    }

    /// #65: a project made from an import is told with what to import.
    #[gpui_kit::test]
    async fn a_project_made_from_an_import_carries_it(cx: &mut TestAppContext) {
        let local = MemoryStore::new().storage();
        let state = cx.new(|cx| DashboardState::new(local, None, None, cx));
        cx.run_until_parked();
        let made: Rc<RefCell<Vec<Made>>> = Rc::default();
        let seen = made.clone();
        cx.update(|cx| {
            cx.subscribe(&state, move |_, event, _| {
                if let DashboardEvent::Created(collection, import) = event {
                    seen.borrow_mut().push((collection.clone(), import.clone()));
                }
            })
            .detach();
        });
        let bundle = cyberapi_core::import::curl_command("curl https://a.test/orders").expect("a command");
        let input = |name: &str| NewCollection {
            name: name.into(),
            ..Default::default()
        };
        state.update(cx, |state, cx| state.create(input("shop"), Some(bundle.clone()), cx));
        state.update(cx, |state, cx| state.create(input("blank"), None, cx));
        cx.run_until_parked();
        let made = made.borrow();
        assert_eq!(made.len(), 2);
        assert_eq!(made[0].0.name, "shop");
        assert_eq!(made[0].1.as_deref(), Some(&bundle));
        assert_eq!(made[1].0.name, "blank");
        assert!(made[1].1.is_none());
        let mut listed = names(&state, cx);
        listed.sort();
        assert_eq!(listed, ["blank", "shop"]);
    }

    /// A page's list asks its server again on each beat: a project made
    /// meanwhile shows without leaving the page.
    #[gpui_kit::test]
    async fn a_pages_list_hears_of_new_projects(cx: &mut TestAppContext) {
        let server = MemoryStore::new().storage();
        project(&server, "shop").await;
        let state = cx.new(|cx| DashboardState::new(server.clone(), Some(READER.into()), None, cx));
        cx.run_until_parked();
        assert_eq!(names(&state, cx), ["shop"]);
        project(&server, "orders").await;
        let beat = crate::pacing::SERVER_POLL.expect("a page polls");
        cx.executor().advance_clock(beat);
        cx.run_until_parked();
        let mut listed = names(&state, cx);
        listed.sort();
        assert_eq!(listed, ["orders", "shop"]);
    }

    /// Server-sync §2–4: a server project's name is part of what syncs.
    #[gpui_kit::test]
    async fn a_server_projects_name_waits_for_its_sync(cx: &mut TestAppContext) {
        let server = MemoryStore::new().storage();
        let shop = project(&server, "shop").await;
        let state = cx.new(|cx| DashboardState::new(server.clone(), Some(READER.into()), None, cx));
        cx.run_until_parked();

        state.update(cx, |state, cx| state.update(shop.id.clone(), edit(" store "), cx));
        cx.run_until_parked();
        assert_eq!(names(&state, cx), ["store"]);
        assert_eq!(state.read_with(cx, |state, _| state.unsynced(&shop.id)), Some(false));
        let on_server = server.collections().get(shop.id.clone()).await.expect("get");
        assert_eq!(on_server.name, "shop", "not on the server yet");
        // A blank one is refused, as the store refuses it.
        state.update(cx, |state, cx| state.update(shop.id.clone(), edit(" "), cx));
        cx.run_until_parked();
        assert_eq!(names(&state, cx), ["store"]);

        // Someone else moves the server on: the card says so.
        server
            .tree()
            .create_api(shop.id.clone(), None, "theirs".into())
            .await
            .expect("create");
        state.update(cx, |state, cx| state.reload(cx));
        cx.run_until_parked();
        assert_eq!(state.read_with(cx, |state, _| state.unsynced(&shop.id)), Some(true));
        assert_eq!(
            state.read_with(cx, |state, _| state.api_count(&shop.id)),
            Some(1),
            "the server's; the draft is only the rename"
        );

        // Disjoint rename ("store") + server API ("theirs") auto-merge cleanly!
        state.update(cx, |state, cx| state.sync(&shop.id, false, cx));
        cx.run_until_parked();
        let on_server = server.collections().get(shop.id.clone()).await.expect("get");
        assert_eq!(
            (on_server.name.as_str(), on_server.description.as_str()),
            ("store", "d")
        );
        assert_eq!(
            server.tree().load(shop.id.clone()).await.expect("load").apis.len(),
            1,
            "theirs API preserved across auto-merge"
        );
        assert_eq!(state.read_with(cx, |state, _| state.unsynced(&shop.id)), None);
        assert_eq!(drafts_local::get(READER, &shop.id), None);
    }

    #[gpui_kit::test]
    async fn a_conflicting_rename_on_dashboard_emits_merge_conflict_and_resolves(cx: &mut TestAppContext) {
        use cyberapi_core::merge::ConflictChoice;

        let server = MemoryStore::new().storage();
        let shop = project(&server, "shop").await;
        let state = cx.new(|cx| DashboardState::new(server.clone(), Some(READER.into()), None, cx));
        cx.run_until_parked();

        let conflicts: Rc<RefCell<Vec<crate::states::PreparedMerge>>> = Rc::default();
        let seen = conflicts.clone();
        cx.update(|cx| {
            cx.subscribe(&state, move |_, event: &DashboardEvent, _| {
                if let DashboardEvent::MergeConflict(prepared) = event {
                    seen.borrow_mut().push((**prepared).clone());
                }
            })
            .detach();
        });

        state.update(cx, |state, cx| state.update(shop.id.clone(), edit(" store "), cx));
        cx.run_until_parked();

        // Someone else ALSO renames the project on the server and adds an API.
        server
            .collections()
            .update(shop.id.clone(), edit("market"))
            .await
            .expect("rename");
        server
            .tree()
            .create_api(shop.id.clone(), None, "theirs".into())
            .await
            .expect("create");
        state.update(cx, |state, cx| state.reload(cx));
        cx.run_until_parked();

        state.update(cx, |state, cx| state.sync(&shop.id, false, cx));
        cx.run_until_parked();
        let prepared = conflicts.borrow_mut().pop().expect("merge conflict emitted");
        assert_eq!(prepared.outcome.conflicts.len(), 1);
        assert_eq!(
            server.collections().get(shop.id.clone()).await.expect("get").name,
            "market"
        );

        let resolved = prepared.outcome.apply(&[Some(ConflictChoice::Mine)]).expect("resolved");
        state.update(cx, |state, cx| {
            state.apply_merge(
                shop.id.clone(),
                resolved,
                prepared.theirs,
                prepared.theirs_rev,
                prepared.local_count,
                cx,
            );
        });
        cx.run_until_parked();

        let on_server = server.collections().get(shop.id.clone()).await.expect("get");
        assert_eq!(on_server.name, "store");
        assert_eq!(server.tree().load(shop.id.clone()).await.expect("load").apis.len(), 1);
        assert_eq!(drafts_local::get(READER, &shop.id), None);
    }

    /// Server-sync §3.4: a draft synced from its card leaves the reader's
    /// own items in this browser.
    #[gpui_kit::test]
    async fn a_cards_sync_leaves_the_readers_own_out(cx: &mut TestAppContext) {
        use cyberapi_core::local_only::LocalItems;
        use cyberapi_core::model::{ApiSetting, Folder};

        let server = MemoryStore::new().storage();
        let shop = project(&server, "shop").await;
        let at = server.tree().config(shop.id.clone()).await.expect("config");
        let mut draft = at.config.clone();
        draft.folders.push(Folder {
            id: "mine".into(),
            collection: shop.id.clone(),
            name: "mine".into(),
            ..Default::default()
        });
        draft.apis.push(ApiSetting {
            id: "shared".into(),
            collection: shop.id.clone(),
            name: "shared".into(),
            ..Default::default()
        });
        draft.top_order = vec!["mine".into(), "shared".into()];
        drafts_local::set(READER, &shop.id, &Draft::whole(Some(at.revision), draft.clone()));
        let mut own = LocalItems::default();
        own.level_with(&at.config);
        own.mark(&"mine".into());
        own.keep(&draft);
        local_items::set(READER, &shop.id, &own);

        let state = cx.new(|cx| DashboardState::new(server.clone(), Some(READER.into()), None, cx));
        cx.run_until_parked();
        state.update(cx, |state, cx| state.sync(&shop.id, false, cx));
        cx.run_until_parked();
        let synced = server.tree().config(shop.id.clone()).await.expect("config").config;
        assert!(synced.folders.is_empty(), "the reader's folder stays here");
        assert_eq!(synced.top_order, vec![cyberapi_core::ItemId::from("shared")]);
        assert_eq!(
            local_items::get(READER, &shop.id).kept.folders.len(),
            1,
            "kept for the next pull"
        );
    }

    #[gpui_kit::test]
    async fn a_draft_given_up_shows_the_servers(cx: &mut TestAppContext) {
        let server = MemoryStore::new().storage();
        let shop = project(&server, "shop").await;
        let state = cx.new(|cx| DashboardState::new(server.clone(), Some(READER.into()), None, cx));
        cx.run_until_parked();
        state.update(cx, |state, cx| state.update(shop.id.clone(), edit("store"), cx));
        cx.run_until_parked();

        state.update(cx, |state, cx| state.discard(&shop.id, cx));
        assert_eq!(names(&state, cx), ["shop"]);
        assert_eq!(drafts_local::get(READER, &shop.id), None);
    }

    #[gpui_kit::test]
    async fn a_viewers_card_has_no_draft(cx: &mut TestAppContext) {
        let server = MemoryStore::new().storage();
        let shop = project(&server, "shop").await;
        drafts_local::set(
            READER,
            &shop.id,
            &Draft::whole(
                Some(shop.revision),
                ProjectConfig {
                    name: "mine".into(),
                    ..Default::default()
                },
            ),
        );
        let state = cx.new(|cx| DashboardState::new(server.clone(), Some(READER.into()), None, cx));
        cx.run_until_parked();
        assert_eq!(names(&state, cx), ["mine"]);

        state.update(cx, |state, _| {
            state.listed[0].role = CollectionRole::Viewer;
            state.show();
        });
        assert_eq!(names(&state, cx), ["shop"]);
        assert_eq!(state.read_with(cx, |state, _| state.unsynced(&shop.id)), None);
    }

    /// The desktop writes a project's name at once.
    #[gpui_kit::test]
    async fn without_drafts_a_name_is_written_at_once(cx: &mut TestAppContext) {
        let storage = MemoryStore::new().storage();
        let shop = project(&storage, "shop").await;
        let state = cx.new(|cx| DashboardState::new(storage.clone(), None, None, cx));
        cx.run_until_parked();
        state.update(cx, |state, cx| state.update(shop.id.clone(), edit("store"), cx));
        cx.run_until_parked();
        assert_eq!(
            storage.collections().get(shop.id.clone()).await.expect("get").name,
            "store"
        );
        assert_eq!(state.read_with(cx, |state, _| state.unsynced(&shop.id)), None);
    }

    struct SpecEngine(String);
    impl cyberapi_http::HttpEngine for SpecEngine {
        fn send(&self, _: cyberapi_http::PreparedRequest) -> cyberapi_http::SendFuture {
            let body = self.0.as_bytes().to_vec();
            Box::pin(async move {
                Ok(cyberapi_core::response::Exchange {
                    status: 200,
                    body,
                    ..Default::default()
                })
            })
        }
    }

    const SAMPLE_OPENAPI: &str = r#"{
        "openapi": "3.0.0",
        "info": { "title": "Orders API", "version": "1.0.0" },
        "paths": {
            "/v1/orders": {
                "get": {
                    "summary": "List orders",
                    "responses": { "200": { "description": "OK" } }
                },
                "post": {
                    "summary": "Create order",
                    "responses": { "201": { "description": "Created" } }
                }
            }
        }
    }"#;

    #[gpui_kit::test]
    async fn create_with_source_saves_url_prefs_and_imports_bundle(cx: &mut TestAppContext) {
        let storage = MemoryStore::new().storage();
        let engine: Arc<dyn cyberapi_http::HttpEngine> = Arc::new(SpecEngine(SAMPLE_OPENAPI.into()));
        cx.update(|cx| super::super::AppStore::for_test(storage.clone(), engine, cx));

        let state = cx.new(|cx| DashboardState::new(storage.clone(), None, None, cx));
        cx.run_until_parked();

        state.update(cx, |state, cx| {
            state.create_with_source(
                NewCollection {
                    name: "Orders".into(),
                    description: "Order service".into(),
                    owner: None,
                    id: None,
                },
                None,
                Some(ProjectSourceEdit {
                    url: Some("https://api.example.com/openapi.json".into()),
                    auto_sync: true,
                    interval_minutes: 30,
                    public_docs: None,
                }),
                cx,
            );
        });
        cx.run_until_parked();

        let collections = state.read_with(cx, |state, _| state.collections().to_vec());
        assert_eq!(collections.len(), 1);
        let id = collections[0].id.clone();

        let (source, prefs, _) = state
            .read_with(cx, |state, _| state.load_project_source(&id))
            .await
            .expect("load_project_source");
        assert_eq!(
            source,
            Some(ImportSource {
                url: "https://api.example.com/openapi.json".into(),
                folder: None,
                auto_sync_minutes: None,
            })
        );
        assert_eq!(
            prefs.auto_sync_sources.get("https://api.example.com/openapi.json"),
            Some(&30)
        );

        let tree = storage.tree().load(id.clone()).await.expect("tree");
        assert_eq!(tree.apis.len(), 2);
        assert_eq!(state.read_with(cx, |state, _| state.api_count(&id)), Some(2));
    }

    #[gpui_kit::test]
    async fn update_with_source_fetches_merges_and_prunes_old_prefs(cx: &mut TestAppContext) {
        let storage = MemoryStore::new().storage();
        let engine: Arc<dyn cyberapi_http::HttpEngine> = Arc::new(SpecEngine(SAMPLE_OPENAPI.into()));
        cx.update(|cx| super::super::AppStore::for_test(storage.clone(), engine, cx));

        let shop = project(&storage, "shop").await;
        let state = cx.new(|cx| DashboardState::new(storage.clone(), None, None, cx));
        cx.run_until_parked();

        // Bind an OpenAPI source URL and enable 15m auto-sync on an existing project.
        state.update(cx, |state, cx| {
            state.update_with_source(
                shop.id.clone(),
                edit("shop-v1"),
                Some(ProjectSourceEdit {
                    url: Some("https://api.example.com/v1/openapi.json".into()),
                    auto_sync: true,
                    interval_minutes: 15,
                    public_docs: None,
                }),
                cx,
            );
        });
        cx.run_until_parked();

        let (source, prefs, _) = state
            .read_with(cx, |state, _| state.load_project_source(&shop.id))
            .await
            .expect("load_project_source");
        assert_eq!(
            source.as_ref().map(|s| s.url.as_str()),
            Some("https://api.example.com/v1/openapi.json")
        );
        assert_eq!(
            prefs.auto_sync_sources.get("https://api.example.com/v1/openapi.json"),
            Some(&15)
        );
        assert_eq!(state.read_with(cx, |state, _| state.api_count(&shop.id)), Some(2));

        // Clear the source URL: old auto-sync entry is pruned.
        state.update(cx, |state, cx| {
            state.update_with_source(
                shop.id.clone(),
                edit("shop-v2"),
                Some(ProjectSourceEdit {
                    url: None,
                    auto_sync: false,
                    interval_minutes: 15,
                    public_docs: None,
                }),
                cx,
            );
        });
        cx.run_until_parked();

        let (source_after, prefs_after, _) = state
            .read_with(cx, |state, _| state.load_project_source(&shop.id))
            .await
            .expect("load_project_source");
        assert_eq!(source_after, None);
        assert!(prefs_after.auto_sync_sources.is_empty());
    }

    #[gpui_kit::test]
    async fn web_draft_update_with_source_keeps_server_schedule_without_prefs_or_whole_draft(cx: &mut TestAppContext) {
        let server = MemoryStore::new().storage();
        let engine: Arc<dyn cyberapi_http::HttpEngine> = Arc::new(SpecEngine(SAMPLE_OPENAPI.into()));
        cx.update(|cx| super::super::AppStore::for_test(server.clone(), engine, cx));

        let shop = project(&server, "shop").await;
        let state = cx.new(|cx| DashboardState::new(server.clone(), Some(READER.into()), None, cx));
        cx.run_until_parked();

        // When server auto-sync is enabled, web stores `auto_sync_minutes` in
        // `ImportSource` inside the lightweight changes draft and avoids touching
        // `WorkspacePrefs.auto_sync_sources` or stuffing `Draft::whole` with fetched APIs.
        state.update(cx, |state, cx| {
            state.update_with_source(
                shop.id.clone(),
                edit("shop-draft"),
                Some(ProjectSourceEdit {
                    url: Some("https://api.example.com/openapi.json".into()),
                    auto_sync: true,
                    interval_minutes: 60,
                    public_docs: None,
                }),
                cx,
            );
        });
        cx.run_until_parked();

        assert_eq!(state.read_with(cx, |state, _| state.unsynced(&shop.id)), Some(false));
        assert_eq!(state.read_with(cx, |state, _| state.api_count(&shop.id)), Some(0));
        assert_eq!(
            state.read_with(cx, |state, _| state.source_info(&shop.id)),
            Some(("https://api.example.com/openapi.json".into(), Some(60)))
        );
        let (source, prefs, _) = state
            .read_with(cx, |state, _| state.load_project_source(&shop.id))
            .await
            .expect("load_project_source");
        assert_eq!(
            source,
            Some(ImportSource {
                url: "https://api.example.com/openapi.json".into(),
                folder: None,
                auto_sync_minutes: Some(60),
            })
        );
        assert!(prefs.auto_sync_sources.is_empty());

        // When auto-sync is off, updating to a public source still fetches and merges into the draft.
        state.update(cx, |state, cx| {
            state.update_with_source(
                shop.id.clone(),
                edit("shop-draft-manual"),
                Some(ProjectSourceEdit {
                    url: Some("https://api.example.com/v2/openapi.json".into()),
                    auto_sync: false,
                    interval_minutes: 15,
                    public_docs: None,
                }),
                cx,
            );
        });
        cx.run_until_parked();
        assert_eq!(state.read_with(cx, |state, _| state.api_count(&shop.id)), Some(2));
        let (source2, _, _) = state
            .read_with(cx, |state, _| state.load_project_source(&shop.id))
            .await
            .expect("load_project_source");
        assert_eq!(
            source2,
            Some(ImportSource {
                url: "https://api.example.com/v2/openapi.json".into(),
                folder: None,
                auto_sync_minutes: None,
            })
        );
    }

    #[gpui_kit::test]
    async fn public_docs_follows_the_home_editor(cx: &mut TestAppContext) {
        let storage = MemoryStore::new().storage();
        let shop = project(&storage, "shop").await;
        storage
            .tree()
            .set_project_settings(
                shop.id.clone(),
                ProjectSettings {
                    auth: cyberapi_core::auth::Auth::Bearer { token: "kept".into() },
                    ..Default::default()
                },
            )
            .await
            .expect("auth");
        let state = cx.new(|cx| DashboardState::new(storage.clone(), None, None, cx));
        cx.run_until_parked();

        let publish = |public_docs: Option<bool>, url: Option<&str>| ProjectSourceEdit {
            url: url.map(str::to_string),
            auto_sync: false,
            interval_minutes: 15,
            public_docs,
        };
        state.update(cx, |state, cx| {
            state.update_with_source(shop.id.clone(), edit("shop"), Some(publish(Some(true), None)), cx);
        });
        cx.run_until_parked();
        let settings = storage
            .tree()
            .outline(shop.id.clone())
            .await
            .expect("outline")
            .outline
            .settings;
        assert!(settings.public_docs);
        assert!(matches!(settings.auth, cyberapi_core::auth::Auth::Bearer { .. }));

        // A later edit that does not mention the flag leaves it, and a rename does too.
        state.update(cx, |state, cx| {
            state.update_with_source(
                shop.id.clone(),
                edit("shop"),
                Some(publish(None, Some("https://api.example.com/openapi.json"))),
                cx,
            );
        });
        cx.run_until_parked();
        state.update(cx, |state, cx| state.update(shop.id.clone(), edit("renamed"), cx));
        cx.run_until_parked();
        let settings = storage
            .tree()
            .outline(shop.id.clone())
            .await
            .expect("outline")
            .outline
            .settings;
        assert!(settings.public_docs);
        assert_eq!(
            settings.source.as_ref().map(|source| source.url.as_str()),
            Some("https://api.example.com/openapi.json")
        );
        assert!(matches!(settings.auth, cyberapi_core::auth::Auth::Bearer { .. }));

        state.update(cx, |state, cx| {
            state.update_with_source(
                shop.id.clone(),
                edit("renamed"),
                Some(publish(Some(false), Some("https://api.example.com/openapi.json"))),
                cx,
            );
        });
        cx.run_until_parked();
        let settings = storage
            .tree()
            .outline(shop.id.clone())
            .await
            .expect("outline")
            .outline
            .settings;
        assert!(!settings.public_docs);
        assert_eq!(
            settings.source.as_ref().map(|source| source.url.as_str()),
            Some("https://api.example.com/openapi.json")
        );
        assert!(matches!(settings.auth, cyberapi_core::auth::Auth::Bearer { .. }));
    }

    #[gpui_kit::test]
    async fn a_new_project_can_publish_its_page_without_a_source(cx: &mut TestAppContext) {
        let storage = MemoryStore::new().storage();
        let state = cx.new(|cx| DashboardState::new(storage.clone(), None, None, cx));
        cx.run_until_parked();
        state.update(cx, |state, cx| {
            state.create_with_source(
                NewCollection {
                    name: "Published".into(),
                    ..Default::default()
                },
                None,
                Some(ProjectSourceEdit {
                    url: None,
                    auto_sync: false,
                    interval_minutes: 15,
                    public_docs: Some(true),
                }),
                cx,
            );
        });
        cx.run_until_parked();
        let collections = state.read_with(cx, |state, _| state.collections().to_vec());
        assert_eq!(collections.len(), 1);
        let settings = storage
            .tree()
            .outline(collections[0].id.clone())
            .await
            .expect("outline")
            .outline
            .settings;
        assert!(settings.public_docs);
        assert!(settings.source.is_none());
    }

    #[gpui_kit::test]
    async fn web_draft_keeps_public_docs_off_the_server_until_sync(cx: &mut TestAppContext) {
        let server = MemoryStore::new().storage();
        let shop = project(&server, "shop").await;
        let state = cx.new(|cx| DashboardState::new(server.clone(), Some(READER.into()), None, cx));
        cx.run_until_parked();
        state.update(cx, |state, cx| {
            state.update_with_source(
                shop.id.clone(),
                edit("shop-draft"),
                Some(ProjectSourceEdit {
                    url: None,
                    auto_sync: false,
                    interval_minutes: 15,
                    public_docs: Some(true),
                }),
                cx,
            );
        });
        cx.run_until_parked();
        let (_, _, public_docs) = state
            .read_with(cx, |state, _| state.load_project_source(&shop.id))
            .await
            .expect("load");
        assert!(public_docs);
        assert_eq!(state.read_with(cx, |state, _| state.unsynced(&shop.id)), Some(false));
        let on_server = server
            .tree()
            .outline(shop.id.clone())
            .await
            .expect("outline")
            .outline
            .settings
            .public_docs;
        assert!(!on_server);
    }

    /// M1: creating a project from a bound source URL on the home page emits
    /// `DashboardEvent::ImportReport` when the fetched document loses items.
    #[gpui_kit::test]
    async fn create_with_source_emits_import_report_when_items_are_lost(cx: &mut TestAppContext) {
        let spec = r#"{
            "openapi": "3.0.3",
            "components": {"securitySchemes": {"oidc": {"type": "openIdConnect"}}},
            "security": [{"oidc": []}],
            "paths": {
                "/upload": {
                    "post": {
                        "summary": "Upload",
                        "requestBody": {"content": {"application/cbor": {"schema": {"type": "object"}}}}
                    }
                }
            }
        }"#;
        let storage = MemoryStore::new().storage();
        let engine: Arc<dyn cyberapi_http::HttpEngine> = Arc::new(SpecEngine(spec.into()));
        cx.update(|cx| super::super::AppStore::for_test(storage.clone(), engine, cx));

        let state = cx.new(|cx| DashboardState::new(storage, None, None, cx));
        cx.run_until_parked();

        let reports: Rc<RefCell<Vec<Vec<Lost>>>> = Rc::default();
        let seen = reports.clone();
        cx.update(|cx| {
            cx.subscribe(&state, move |_, event, _| {
                if let DashboardEvent::ImportReport(lost) = event {
                    seen.borrow_mut().push((**lost).clone());
                }
            })
            .detach();
        });

        state.update(cx, |state, cx| {
            state.create_with_source(
                NewCollection {
                    name: "Upload".into(),
                    ..Default::default()
                },
                None,
                Some(ProjectSourceEdit {
                    url: Some("https://api.example.com/openapi.json".into()),
                    auto_sync: false,
                    interval_minutes: 15,
                    public_docs: None,
                }),
                cx,
            );
        });
        cx.run_until_parked();

        let reports = reports.borrow();
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0].len(), 2);
    }
}
