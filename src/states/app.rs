//! What the whole application shares: the stores, where the reader is, and
//! their settings.

use super::{
    AiRoute, AiState, LocalMcpState, ServerState, ServerStatus, UnreadMentionsState, UpdateState, run_serial, run_store,
};
use crate::json_view_local::JsonView;
use crate::this_build::{BrowserHash, DeepLink};
use crate::{Extras, this_build};
use async_lock::Mutex;
use cyberapi_core::collection::SortOrder;
use cyberapi_core::directory::Me;
use cyberapi_core::import::ImportBundle;
use cyberapi_core::model::Collection;
use cyberapi_core::prefs::{
    AppPrefs, ColumnWidths, MotionPreference, RequestTab, SendPrefs, TextPrefs, ThemeMode, Timeouts, WindowPrefs,
};
#[cfg(not(target_family = "wasm"))]
use cyberapi_core::prefs::{MonitorPlacement, remember_monitor};
use cyberapi_core::{CollectionId, ItemId, Timestamp};
use cyberapi_http::HttpEngine;
use cyberapi_service::backup::{self, BackupFailure};
use cyberapi_service::{Sender, Tokens};
use cyberapi_store::{
    BackupStore, CommentStore, DirectoryStore, MonitorStore, ReviewStore, Storage, StoreError, StoreFuture,
    VersionStore,
};
use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, Global, Task};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tracing::warn;

/// F6: how long after the start the desktop first sees whether one of its
/// own backups is due, and how often after that.
const BACKUP_START: Duration = Duration::from_secs(10);
const BACKUP_LOOK: Duration = Duration::from_secs(60 * 60);

/// The stores, the engine and the application state, installed once by
/// `launch`.
#[derive(Clone)]
pub struct AppStore {
    storage: Storage,
    engine: Arc<dyn HttpEngine>,
    extras: Extras,
    state: Entity<AppState>,
    /// The bridge the desktop signs in to (`docs/server-sync.md` step 5);
    /// a page is signed in already, by its own.
    server: Option<Entity<ServerState>>,
    /// The desktop's update check; a page's bridge is updated by whoever
    /// runs it.
    updates: Option<Entity<UpdateState>>,
    /// H2: the desktop's local loopback MCP server (`127.0.0.1`).
    local_mcp: Option<Entity<LocalMcpState>>,
    ai: Entity<AiState>,
    /// #11: server-wide unread `@username` mentions for the signed-in reader.
    mentions: Entity<UnreadMentionsState>,
    /// C4: the OAuth tokens had while the app runs, every send's.
    tokens: Arc<Tokens>,
}

impl Global for AppStore {}

impl AppStore {
    pub fn init(storage: Storage, engine: Arc<dyn HttpEngine>, prefs: AppPrefs, extras: Extras, cx: &mut App) {
        let state = cx.new(|_| AppState {
            route: Route::Dashboard,
            prefs,
            // The signed-in account is read next, and replaces this on a page.
            json_view: crate::json_view_local::get(&crate::pins_local::scope(None)),
            me: None,
            opening: None,
            importing: None,
            selecting: None,
            opening_response: None,
            opening_tab: None,
            deep_link: None,
            booting_route: false,
            replace_next_url: false,
            nav_gen: 0,
            save_task: None,
            saves: Arc::default(),
            backing_up: None,
            pending_self_check: false,
        });
        let backs_up = extras.backups.is_some() && this_build::backs_up_by_itself();
        let server = extras.sign_out.is_none().then(|| {
            let engine = engine.clone();
            let copies = extras.copies.clone();
            cx.new(|cx| ServerState::new(engine, copies, cx))
        });
        let updates = this_build::updates().map(|(kinds, install)| {
            let engine = engine.clone();
            cx.new(|_| UpdateState::new(engine, install, kinds))
        });
        let initial_account = server.as_ref().and_then(|s| s.read(cx).account());
        let copies = extras.copies.clone();
        let local_mcp = this_build::serves_mcp().then(|| {
            let storage = storage.clone();
            let engine = engine.clone();
            cx.new(|cx| LocalMcpState::new(storage, engine, copies, initial_account, cx))
        });
        let ai_transport = extras.ai_transport.clone();
        let ai = cx.new(|cx| AiState::new(ai_transport, cx));
        let mentions = cx.new(UnreadMentionsState::new);
        cx.set_global(Self {
            storage,
            engine,
            extras,
            state: state.clone(),
            server,
            updates,
            local_mcp,
            ai,
            mentions: mentions.clone(),
            // C4: the reader's, kept in their store.
            tokens: Arc::new(Tokens::stored()),
        });
        mentions.update(cx, |mentions, cx| mentions.ensure_polling(cx));
        let initial_deep_link = this_build::take_deep_link();
        state.update(cx, |state, cx| {
            state.reload_me(cx);
            if let Some(link) = initial_deep_link {
                state.open_deep_link(link, cx);
            } else {
                state.reopen_last_page(cx);
            }
            if backs_up {
                state.watch_backups(cx);
            }
        });
    }

    #[cfg(not(target_family = "wasm"))]
    #[doc(hidden)]
    pub fn init_isolated(storage: Storage, engine: Arc<dyn HttpEngine>, cx: &mut App) {
        Self::set_isolated(storage, engine, cx);
    }

    #[cfg(test)]
    pub(crate) fn for_test(storage: Storage, engine: Arc<dyn HttpEngine>, cx: &mut App) {
        Self::set_isolated(storage, engine, cx);
    }

    #[cfg(any(test, not(target_family = "wasm")))]
    fn set_isolated(storage: Storage, engine: Arc<dyn HttpEngine>, cx: &mut App) {
        let state = cx.new(|_| AppState {
            route: Route::Dashboard,
            prefs: AppPrefs::default(),
            json_view: JsonView::default(),
            me: None,
            opening: None,
            importing: None,
            selecting: None,
            opening_response: None,
            opening_tab: None,
            deep_link: None,
            booting_route: false,
            replace_next_url: false,
            nav_gen: 0,
            save_task: None,
            saves: Arc::default(),
            backing_up: None,
            pending_self_check: false,
        });
        let ai = cx.new(|_| AiState::empty_for_test());
        let mentions = cx.new(UnreadMentionsState::new);
        cx.set_global(Self {
            storage,
            engine,
            extras: Extras::default(),
            state,
            server: None,
            updates: None,
            local_mcp: None,
            ai,
            mentions,
            tokens: Arc::new(Tokens::stored()),
        });
    }

    #[cfg(test)]
    pub(crate) fn for_test_with(storage: Storage, engine: Arc<dyn HttpEngine>, extras: Extras, cx: &mut App) {
        let state = cx.new(|_| AppState {
            route: Route::Dashboard,
            prefs: AppPrefs::default(),
            json_view: JsonView::default(),
            me: None,
            opening: None,
            importing: None,
            selecting: None,
            opening_response: None,
            opening_tab: None,
            deep_link: None,
            booting_route: false,
            replace_next_url: false,
            nav_gen: 0,
            save_task: None,
            saves: Arc::default(),
            backing_up: None,
            pending_self_check: false,
        });
        let server = extras.sign_out.is_none().then(|| {
            let engine = engine.clone();
            let copies = extras.copies.clone();
            cx.new(|cx| ServerState::new(engine, copies, cx))
        });
        let ai_transport = extras.ai_transport.clone();
        let ai = cx.new(|cx| AiState::new(ai_transport, cx));
        let mentions = cx.new(UnreadMentionsState::new);
        cx.set_global(Self {
            storage,
            engine,
            extras,
            state,
            server,
            updates: None,
            local_mcp: None,
            ai,
            mentions: mentions.clone(),
            tokens: Arc::new(Tokens::stored()),
        });
        mentions.update(cx, |mentions, cx| mentions.ensure_polling(cx));
    }

    pub fn global(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    /// Whether the user enabled native translucent window materials (`false`
    /// when no global `AppStore` is installed, e.g. headless unit tests).
    pub fn global_translucent(cx: &App) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|store| store.state().read(cx).prefs().translucent_materials)
    }

    pub fn storage(&self) -> &Storage {
        &self.storage
    }

    /// The desktop's backups (M13); a page has none.
    pub fn backups(&self) -> Option<&Arc<dyn BackupStore>> {
        self.extras.backups.as_ref()
    }

    /// The accounts and teams (§9.4): the page's, or — the desktop signed
    /// in to a bridge — that bridge's (`docs/server-sync.md` §1).
    pub fn directory(&self, cx: &App) -> Option<Arc<dyn DirectoryStore>> {
        if let Some(directory) = &self.extras.directory {
            return Some(directory.clone());
        }
        self.server.as_ref()?.read(cx).directory()
    }

    /// G4: the server's projects' versions: a page's, or the desktop's
    /// while signed in.
    pub fn versions(&self, cx: &App) -> Option<Arc<dyn VersionStore>> {
        if let Some(versions) = &self.extras.versions {
            return Some(versions.clone());
        }
        self.server.as_ref()?.read(cx).versions()
    }

    /// G7: server-only scheduled monitors and notification channels.
    pub fn monitors(&self, cx: &App) -> Option<Arc<dyn MonitorStore>> {
        if let Some(monitors) = &self.extras.monitors {
            return Some(monitors.clone());
        }
        self.server.as_ref()?.read(cx).monitors()
    }

    /// #11: server-only per-API comments and `@username` mentions.
    pub fn comments(&self, cx: &App) -> Option<Arc<dyn CommentStore>> {
        if let Some(comments) = &self.extras.comments {
            return Some(comments.clone());
        }
        self.server.as_ref()?.read(cx).comments()
    }

    /// Step 8: server-only lightweight change reviews.
    pub fn reviews(&self, cx: &App) -> Option<Arc<dyn ReviewStore>> {
        if let Some(reviews) = &self.extras.reviews {
            return Some(reviews.clone());
        }
        self.server.as_ref()?.read(cx).reviews()
    }

    /// #11: application-wide unread `@username` mentions state.
    pub fn mentions(&self) -> &Entity<UnreadMentionsState> {
        &self.mentions
    }

    /// Whether an account is signed in: always in a page, and on the
    /// desktop while its bridge knows the session.
    pub fn has_account(&self, cx: &App) -> bool {
        self.signs_in()
            || self
                .server
                .as_ref()
                .is_some_and(|server| matches!(server.read(cx).status(), ServerStatus::SignedIn(_)))
    }

    /// The desktop's bridge, while signed in to it.
    pub fn server_address(&self, cx: &App) -> Option<String> {
        let server = self.server.as_ref()?.read(cx);
        server.account()?;
        Some(server.address().to_string())
    }

    /// Whether this build signs in (the browser).
    pub fn signs_in(&self) -> bool {
        self.extras.sign_out.is_some()
    }

    /// Whose drafts the projects' unsynced changes are, where the projects
    /// are the server's and edited in a working copy (`docs/server-sync.md`
    /// §4): the signed-in reader's, in a page. `None` where changes are
    /// written at once.
    pub fn draft_scope(&self, cx: &App) -> Option<String> {
        self.signs_in().then(|| self.state.read(cx).pin_scope())
    }

    /// B3: the text at `url`, for an import, fetched as the app sends — a
    /// page's through its bridge. The views ask it here: they reach no
    /// engine themselves.
    pub fn fetch_text(&self, url: String, cx: &App) -> Task<Result<String, String>> {
        cx.background_spawn(cyberapi_service::fetch_text(self.sender(cx), url))
    }

    /// What sending needs, with the reader's settings as they are now.
    pub fn sender(&self, cx: &App) -> Sender {
        Sender {
            storage: self.storage.clone(),
            engine: self.engine.clone(),
            files: this_build::files(),
            env: this_build::env(),
            op: this_build::op(),
            user_agent: this_build::user_agent(),
            timeouts: self.state.read(cx).prefs().timeouts,
            sending: self.state.read(cx).prefs().sending.clone(),
            // Each API's own, filled where it is sent (#66, #61).
            inherited: Default::default(),
            environment: None,
            tokens: self.tokens.clone(),
            // D3: each project's, filled where it is sent.
            secrets: Default::default(),
            // M2: each workspace's, filled where it is sent.
            runtime: Vec::new(),
            // R19: each workspace's, filled where it is sent.
            cookie_scope: cyberapi_core::cookie::CookieScope::Shared,
            scripts: Default::default(),
        }
    }

    pub fn state(&self) -> &Entity<AppState> {
        &self.state
    }

    /// The desktop's bridge and who is signed in there.
    pub fn server(&self) -> Option<&Entity<ServerState>> {
        self.server.as_ref()
    }

    /// The desktop's update check.
    pub fn updates(&self) -> Option<&Entity<UpdateState>> {
        self.updates.as_ref()
    }

    /// H2: the desktop's local loopback MCP server.
    pub fn local_mcp(&self) -> Option<&Entity<LocalMcpState>> {
        self.local_mcp.as_ref()
    }

    /// H3: desktop-local AI settings and browser-bridge AI capability.
    pub fn ai(&self) -> &Entity<AiState> {
        &self.ai
    }

    /// G10 / G9b: transport targeting the active `cyberapi-bridge` server
    /// (browser page transport on web, or signed-in bearer session on desktop).
    pub fn bridge_transport(&self, cx: &App) -> Option<Arc<dyn cyberapi_store_bridge::Transport>> {
        if let Some(transport) = &self.extras.ai_transport {
            return Some(transport.clone());
        }
        self.server.as_ref()?.read(cx).bridge_transport()
    }

    /// H3: resolves which AI backend serves actions for `collection_id`.
    ///
    /// When desktop local AI is enabled & configured, it handles all projects.
    /// Otherwise on desktop, only server project copies owned by the signed-in
    /// account (`server.mine`) fall back to the server's `/v1/ai/stream`.
    pub fn ai_route_for(&self, collection_id: Option<&CollectionId>, cx: &App) -> Option<AiRoute> {
        if this_build::configures_local_ai() {
            let local = self.ai.read(cx).local();
            if local.is_configured() {
                return Some(AiRoute::Local {
                    endpoint: local.endpoint.clone(),
                    model: local.model.clone(),
                    api_key: local.api_key.clone(),
                });
            }
        }
        if let Some(transport) = &self.extras.ai_transport {
            let status = self.ai.read(cx).web_status();
            if status.enabled {
                return Some(AiRoute::Server {
                    model: status.model.clone().unwrap_or_default(),
                    address: None,
                    transport: transport.clone(),
                });
            }
            return None;
        }
        let cid = collection_id?;
        let server = self.server.as_ref()?.read(cx);
        let status = server.ai_status();
        if !status.enabled || server.mine(cid).is_none() {
            return None;
        }
        let transport = server.ai_transport()?;
        Some(AiRoute::Server {
            model: status.model.clone().unwrap_or_default(),
            address: Some(server.address().to_string()),
            transport,
        })
    }
}

/// The page the main window shows (F1.9).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    /// The project list.
    Dashboard,
    /// A project's workspace. The project as it was when it was opened, for
    /// its name in the title bar.
    Workspace(Collection),
}

/// What the application tells its window.
pub enum AppEvent {
    /// F13.1: the backup is saved, there.
    BackedUp(String),
    /// F13.2: everything is the backup's now.
    Restored,
    BackupFailed(BackupFailure),
    /// The backup file could not be written or read: where, and why.
    FileFailed(String),
    /// F15.3: the history or the state of the projects is forgotten.
    Cleared,
    Failed(StoreError),
}

impl EventEmitter<AppEvent> for AppState {}

pub struct AppState {
    route: Route,
    prefs: AppPrefs,
    /// How JSON opens. On this machine, not in the settings document.
    json_view: JsonView,
    /// Who is signed in, and their teams: the browser's, once read.
    me: Option<Me>,
    /// A project to open once it is known who is signed in: their drafts
    /// are what it opens over.
    opening: Option<Collection>,
    /// What to import into a project made from it, once that opens (#65).
    importing: Option<(CollectionId, Arc<ImportBundle>)>,
    /// F2: the API to select in a project as it opens.
    selecting: Option<(CollectionId, ItemId)>,
    /// Cross-project history: `(collection, api, response_id)` to open once loaded.
    opening_response: Option<(CollectionId, ItemId, String)>,
    /// #11: specific request tab to select once `(collection, api)` opens.
    opening_tab: Option<(CollectionId, ItemId, RequestTab)>,
    /// G7 / R16a: deep link target to open inside the project once its workspace opens.
    deep_link: Option<DeepLink>,
    /// True while an automatic startup or deep-link route lookup is still in flight.
    booting_route: bool,
    /// True when the next URL sync should replace history rather than push a new entry.
    replace_next_url: bool,
    /// Monotonic counter invalidating stale async route resolutions.
    nav_gen: u64,
    /// A save waiting for a drag or a resize to settle.
    save_task: Option<Task<()>>,
    /// The saves of the settings, one at a time in the order made: each
    /// writes the whole document, so a later one landing first would be
    /// overwritten by an older.
    saves: Arc<Mutex<()>>,
    /// F6: the desktop looking, now and then, whether to back up.
    backing_up: Option<Task<()>>,
    /// G10: open the post-deployment self-check dialog on the next render of the main window.
    pending_self_check: bool,
}

impl AppState {
    pub fn route(&self) -> &Route {
        &self.route
    }

    pub fn prefs(&self) -> &AppPrefs {
        &self.prefs
    }

    /// How JSON opens, until a panel's Text / Tree switch says otherwise
    /// for the document on screen.
    pub fn json_view(&self) -> JsonView {
        self.json_view
    }

    pub fn me(&self) -> Option<&Me> {
        self.me.as_ref()
    }

    pub fn has_pending_self_check(&self) -> bool {
        self.pending_self_check
    }

    pub fn take_pending_self_check(&mut self) -> bool {
        std::mem::take(&mut self.pending_self_check)
    }

    pub fn is_route_settling(&self) -> bool {
        self.booting_route || self.opening.is_some()
    }

    pub fn take_replace_next_url(&mut self) -> bool {
        std::mem::take(&mut self.replace_next_url)
    }

    pub fn request_self_check(&mut self, cx: &mut Context<Self>) {
        self.pending_self_check = true;
        cx.notify();
    }

    /// Reads who is signed in again: their teams change as they make,
    /// leave and are added to them. The desktop's is its server's, which
    /// tells this one ([`ServerState::reload_me`]).
    pub fn reload_me(&mut self, cx: &mut Context<Self>) {
        if let Some(server) = AppStore::global(cx).server().cloned() {
            return server.update(cx, |server, cx| server.reload_me(cx));
        }
        let Some(directory) = AppStore::global(cx).directory(cx) else {
            return;
        };
        run_store(cx, directory.me(), |this, result, cx| match result {
            Ok(me) => {
                let first_web_admin = me.account.admin
                    && !this.prefs.seen_self_check
                    && AppStore::global(cx).signs_in()
                    && AppStore::global(cx).bridge_transport(cx).is_some();
                this.me = Some(me);
                this.json_view = crate::json_view_local::get(&this.pin_scope());
                if first_web_admin {
                    this.prefs.seen_self_check = true;
                    this.save_prefs(cx);
                    this.pending_self_check = true;
                }
                this.open_waiting(cx);
                let mentions = AppStore::global(cx).mentions().clone();
                mentions.update(cx, |mentions, cx| mentions.refresh(cx));
                cx.notify();
            }
            Err(error) => warn!(%error, "who is signed in could not be read"),
        });
    }

    /// Ends the browser's login; the page signs in again.
    /// The page's login ends and it signs in again; the desktop's ends
    /// at its bridge.
    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        let store = AppStore::global(cx);
        if let Some(sign_out) = store.extras.sign_out.clone() {
            return cx.background_spawn(sign_out()).detach();
        }
        if let Some(server) = store.server().cloned() {
            server.update(cx, |server, cx| server.sign_out(cx));
        }
    }

    /// Who is signed in, as the desktop's bridge says. A copy of a server
    /// project open that is no longer theirs closes.
    pub fn set_me(&mut self, me: Option<Me>, cx: &mut Context<Self>) {
        let account = AppStore::global(cx)
            .server()
            .and_then(|server| server.read(cx).account())
            .or_else(|| me.as_ref().map(|me| me.account.id.clone()));
        if let Some(mcp) = AppStore::global(cx).local_mcp().cloned() {
            mcp.read(cx).set_account(account);
        }
        let signed_in = me.is_some();
        if self.me != me {
            self.me = me;
            cx.notify();
        }
        let mentions = AppStore::global(cx).mentions().clone();
        mentions.update(cx, |mentions, cx| {
            if signed_in {
                mentions.refresh(cx);
            } else {
                mentions.clear(cx);
            }
        });
        if let Route::Workspace(collection) = &self.route
            && AppStore::global(cx)
                .server()
                .is_some_and(|server| server.read(cx).hides(&collection.id))
        {
            self.go_home(cx);
        }
    }

    /// F2.7.
    pub fn open_collection(&mut self, collection: Collection, cx: &mut Context<Self>) {
        self.nav_gen = self.nav_gen.wrapping_add(1);
        let store = AppStore::global(cx);
        let server = store.server().map(|server| server.read(cx));
        if (self.me.is_none() && store.signs_in()) || server.is_some_and(|server| !server.ready()) {
            self.opening = Some(collection);
            return;
        }
        // Another account's copy of a server project (`docs/server-sync.md`
        // §1) is not this reader's to open.
        if server.is_some_and(|server| server.hides(&collection.id)) {
            return self.go_home(cx);
        }
        self.booting_route = false;
        self.remember_page(Some(collection.id.clone()), cx);
        self.route = Route::Workspace(collection);
        cx.notify();
    }

    /// #65: a project just made from an import, opened to take it in.
    pub fn open_importing(&mut self, collection: Collection, import: Arc<ImportBundle>, cx: &mut Context<Self>) {
        self.selecting = None;
        self.opening_response = None;
        self.importing = Some((collection.id.clone(), import));
        self.open_collection(collection, cx);
    }

    /// F2: a project opened at one of its APIs, as the command palette
    /// picks one.
    pub fn open_at(&mut self, collection: Collection, api: ItemId, cx: &mut Context<Self>) {
        self.opening_response = None;
        self.selecting = Some((collection.id.clone(), api));
        self.open_collection(collection, cx);
    }

    /// #11: opens `collection`, selects `api`, and focuses its `Comments` tab.
    pub fn open_comment_mention(&mut self, collection: Collection, api: ItemId, cx: &mut Context<Self>) {
        self.opening_response = None;
        self.deep_link = None;
        self.opening_tab = Some((collection.id.clone(), api.clone(), RequestTab::Comments));
        self.selecting = Some((collection.id.clone(), api));
        self.open_collection(collection, cx);
    }

    pub fn has_opening_tab(&self, collection: &CollectionId, api: &ItemId) -> bool {
        self.opening_tab
            .as_ref()
            .is_some_and(|(c, a, _)| c == collection && a == api)
    }

    pub fn take_opening_tab(&mut self, collection: &CollectionId, api: &ItemId) -> Option<RequestTab> {
        if self.has_opening_tab(collection, api) {
            self.opening_tab.take().map(|(_, _, tab)| tab)
        } else {
            None
        }
    }

    /// Opens `collection`, selects `api`, and restores response `response_id`.
    pub fn open_response_at(
        &mut self,
        collection: Collection,
        api: ItemId,
        response_id: String,
        cx: &mut Context<Self>,
    ) {
        self.selecting = None;
        self.deep_link = None;
        self.opening_response = Some((collection.id.clone(), api, response_id));
        self.open_collection(collection, cx);
    }

    /// The API to select in `id` as it opens, once.
    pub fn take_selecting(&mut self, id: &CollectionId) -> Option<ItemId> {
        match self.selecting.take() {
            Some((selecting, api)) if selecting == *id => Some(api),
            other => {
                self.selecting = other;
                None
            }
        }
    }

    /// The `(api, response_id)` to open in `id` once it loads, once.
    pub fn take_opening_response(&mut self, id: &CollectionId) -> Option<(ItemId, String)> {
        match self.opening_response.take() {
            Some((opening, api, response_id)) if opening == *id => Some((api, response_id)),
            other => {
                self.opening_response = other;
                None
            }
        }
    }

    /// Opens the project named by `link` and keeps the inner API or dialog target for workspace startup.
    pub fn open_deep_link(&mut self, link: DeepLink, cx: &mut Context<Self>) {
        self.nav_gen = self.nav_gen.wrapping_add(1);
        self.booting_route = true;
        self.replace_next_url = true;
        self.opening_response = None;
        let nav_gen = self.nav_gen;
        let collection_id = link.collection().clone();
        match link {
            DeepLink::Project { collection, api } => {
                self.deep_link = None;
                self.selecting = api.map(|api| (collection, api));
            }
            link @ (DeepLink::RunRecord { .. } | DeepLink::Version { .. }) => {
                self.selecting = None;
                self.deep_link = Some(link);
            }
        }
        let call = AppStore::global(cx).storage().collections().get(collection_id);
        run_store(cx, call, move |this, result, cx| {
            if this.nav_gen != nav_gen {
                return;
            }
            match result {
                Ok(collection) => this.open_collection(collection, cx),
                Err(error) => {
                    this.replace_next_url = true;
                    this.go_home(cx);
                    cx.emit(AppEvent::Failed(error));
                }
            }
        });
    }

    /// Returns whether a pending deep-link dialog target targets `id`.
    pub fn has_deep_link(&self, id: &CollectionId) -> bool {
        self.deep_link.as_ref().is_some_and(|link| link.collection() == id)
    }

    /// Consumes the pending deep-link dialog target when opening `id`.
    pub fn take_deep_link(&mut self, id: &CollectionId) -> Option<DeepLink> {
        let matches = self.has_deep_link(id);
        if matches { self.deep_link.take() } else { None }
    }

    /// Navigates to a browser URL hash (`popstate`, `hashchange`, or pasted deep link).
    pub fn open_browser_hash(&mut self, target: BrowserHash, cx: &mut Context<Self>) {
        match target {
            BrowserHash::Other => {}
            BrowserHash::Dashboard => {
                self.replace_next_url = true;
                if self.route != Route::Dashboard || self.is_route_settling() {
                    self.go_home(cx);
                } else {
                    cx.notify();
                }
            }
            BrowserHash::DeepLink(link) => {
                self.replace_next_url = true;
                if !self.is_route_settling()
                    && matches!(&self.route, Route::Workspace(current) if &current.id == link.collection())
                {
                    self.opening_response = None;
                    match link {
                        DeepLink::Project { collection, api } => {
                            self.deep_link = None;
                            self.selecting = api.map(|api| (collection, api));
                        }
                        link @ (DeepLink::RunRecord { .. } | DeepLink::Version { .. }) => {
                            self.selecting = None;
                            self.deep_link = Some(link);
                        }
                    }
                    cx.notify();
                } else {
                    self.open_deep_link(link, cx);
                }
            }
        }
    }

    /// What to import into `id` as it opens, once.
    pub fn take_import(&mut self, id: &CollectionId) -> Option<Arc<ImportBundle>> {
        match self.importing.take() {
            Some((importing, import)) if importing == *id => Some(import),
            other => {
                self.importing = other;
                None
            }
        }
    }

    /// The project asked for before who is signed in was known, now that
    /// it is.
    pub fn open_waiting(&mut self, cx: &mut Context<Self>) {
        if let Some(collection) = self.opening.take() {
            self.open_collection(collection, cx);
        }
    }

    /// F2.8.
    pub fn go_home(&mut self, cx: &mut Context<Self>) {
        self.nav_gen = self.nav_gen.wrapping_add(1);
        self.booting_route = false;
        self.opening = None;
        self.selecting = None;
        self.opening_response = None;
        self.deep_link = None;
        self.remember_page(None, cx);
        self.route = Route::Dashboard;
        cx.notify();
    }

    /// F1.9: the page is kept, to open again at the next start.
    fn remember_page(&mut self, collection: Option<CollectionId>, cx: &mut Context<Self>) {
        if self.prefs.last_collection != collection {
            self.prefs.last_collection = collection;
            self.save_prefs(cx);
        }
    }

    /// F1.1: back to the project open when the app last left it, if it is
    /// still there to open.
    fn reopen_last_page(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.prefs.last_collection.clone() else {
            return;
        };
        self.nav_gen = self.nav_gen.wrapping_add(1);
        let nav_gen = self.nav_gen;
        self.booting_route = true;
        self.replace_next_url = true;
        let call = AppStore::global(cx).storage().collections().get(id);
        run_store(cx, call, move |this, result, cx| {
            if this.nav_gen != nav_gen {
                return;
            }
            match result {
                // Not if the reader has gone somewhere meanwhile.
                Ok(collection) if this.route == Route::Dashboard => this.open_collection(collection, cx),
                Ok(_) => {
                    this.booting_route = false;
                }
                Err(_) => {
                    this.booting_route = false;
                    this.remember_page(None, cx);
                    cx.notify();
                }
            }
        });
    }

    /// F2.6: the choice is kept.
    pub fn set_collection_sort(&mut self, order: SortOrder, cx: &mut Context<Self>) {
        if self.prefs.collection_sort == order {
            return;
        }
        self.prefs.collection_sort = order;
        self.save_prefs(cx);
        cx.notify();
    }

    /// The reader's groups of the project list: `project` into `group`, or
    /// into none for a blank one.
    pub fn set_project_group(&mut self, project: CollectionId, group: &str, cx: &mut Context<Self>) {
        let group = group.trim();
        let changed = if group.is_empty() {
            self.prefs.project_groups.remove(&project).is_some()
        } else {
            self.prefs.project_groups.insert(project, group.to_string()).as_deref() != Some(group)
        };
        if changed {
            self.save_prefs(cx);
            cx.notify();
        }
    }

    /// The group `from` renamed `to`, or every project of it in none for a
    /// blank name; folded or not as it was.
    pub fn rename_group(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        let to = to.trim();
        if from == to {
            return;
        }
        let groups = std::mem::take(&mut self.prefs.project_groups);
        self.prefs.project_groups = groups
            .into_iter()
            .filter_map(|(project, group)| {
                if group.trim() != from {
                    Some((project, group))
                } else {
                    (!to.is_empty()).then(|| (project, to.to_string()))
                }
            })
            .collect();
        let folded = self.prefs.folded_groups.iter().any(|group| group == from);
        self.prefs.folded_groups.retain(|group| group != from && group != to);
        if folded && !to.is_empty() {
            self.prefs.folded_groups.push(to.to_string());
        }
        self.save_prefs(cx);
        cx.notify();
    }

    /// A group of the project list folded or unfolded; `None` is the
    /// projects in none.
    pub fn toggle_group(&mut self, group: Option<&str>, cx: &mut Context<Self>) {
        let key = group.unwrap_or_default();
        match self.prefs.folded_groups.iter().position(|folded| folded == key) {
            Some(at) => {
                self.prefs.folded_groups.remove(at);
            }
            None => self.prefs.folded_groups.push(key.to_string()),
        }
        self.save_prefs(cx);
        cx.notify();
    }

    pub fn is_group_folded(&self, group: Option<&str>) -> bool {
        let key = group.unwrap_or_default();
        self.prefs.folded_groups.iter().any(|folded| folded == key)
    }

    /// A deleted project leaves its group, its pins and its draft.
    pub fn forget_project(&mut self, project: &CollectionId, cx: &mut Context<Self>) {
        crate::pins_local::remove(&self.pin_scope(), project);
        crate::drafts_local::remove(&self.pin_scope(), project);
        if self.prefs.project_groups.remove(project).is_some() {
            self.save_prefs(cx);
            cx.notify();
        }
    }

    /// The default for every JSON document. A panel switch does not call
    /// this: that choice lasts only while that document is on screen.
    pub fn set_json_view(&mut self, view: JsonView, cx: &mut Context<Self>) {
        if self.json_view == view {
            return;
        }
        if !crate::json_view_local::set(&self.pin_scope(), view) {
            warn!("the json view could not be saved");
            return;
        }
        self.json_view = view;
        cx.notify();
    }

    /// F14.1.
    pub fn set_theme(&mut self, theme: ThemeMode, cx: &mut Context<Self>) {
        if self.prefs.theme != theme {
            self.prefs.theme = theme;
            self.save_prefs(cx);
            cx.notify();
        }
    }

    /// Updates motion preference (`System`, `Reduce`, or `Allow`) and persists it.
    pub fn set_motion(&mut self, motion: MotionPreference, cx: &mut Context<Self>) {
        if self.prefs.motion != motion {
            self.prefs.motion = motion;
            self.save_prefs(cx);
            cx.notify();
        }
    }

    /// Toggles macOS translucent window materials and persists it.
    pub fn set_translucent_materials(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.prefs.translucent_materials != enabled {
            self.prefs.translucent_materials = enabled;
            self.save_prefs(cx);
            cx.notify();
        }
    }

    /// F15.2: `None` follows the system. The window follows at once; there
    /// is no restart.
    pub fn set_language(&mut self, language: Option<String>, cx: &mut Context<Self>) {
        if self.prefs.language != language {
            self.prefs.language = language;
            self.save_prefs(cx);
            cx.notify();
        }
    }

    /// F14.3: seconds, `0` for the default.
    pub fn set_timeouts(&mut self, timeouts: Timeouts, cx: &mut Context<Self>) {
        if self.prefs.timeouts != timeouts {
            self.prefs.timeouts = timeouts;
            self.save_prefs(cx);
            cx.notify();
        }
    }

    /// F14.6, F14.7: text sizes and wrapping, applied at once.
    pub fn set_text(&mut self, text: TextPrefs, cx: &mut Context<Self>) {
        if self.prefs.text != text {
            self.prefs.text = text;
            self.save_prefs(cx);
            cx.notify();
        }
    }

    /// F14.8, F14.9: read by the next request that goes out.
    pub fn set_sending(&mut self, sending: SendPrefs, cx: &mut Context<Self>) {
        if self.prefs.sending != sending {
            self.prefs.sending = sending;
            self.save_prefs(cx);
            cx.notify();
        }
    }

    /// F14.2: the window's size, applied by the view and at the next launch.
    pub fn set_window(&mut self, window: WindowPrefs, cx: &mut Context<Self>) {
        if self.prefs.window != window {
            self.prefs.window = window;
            self.save_prefs(cx);
            cx.notify();
        }
    }

    /// F15.3: every setting back to its default.
    pub fn reset_prefs(&mut self, cx: &mut Context<Self>) {
        // Where the reader is, and how they grouped their projects, are not
        // settings.
        self.prefs = AppPrefs {
            last_collection: self.prefs.last_collection.clone(),
            project_groups: std::mem::take(&mut self.prefs.project_groups),
            folded_groups: std::mem::take(&mut self.prefs.folded_groups),
            seen_self_check: self.prefs.seen_self_check,
            ..AppPrefs::default()
        };
        self.json_view = JsonView::default();
        if !crate::json_view_local::set(&self.pin_scope(), JsonView::default()) {
            warn!("the json view could not be saved");
        }
        self.save_prefs(cx);
        cx.notify();
    }

    /// F15.3: every response the reader keeps, of every project.
    pub fn clear_history(&mut self, cx: &mut Context<Self>) {
        let call = AppStore::global(cx).storage().history().clear_all();
        self.clear(call, false, cx);
    }

    /// F15.3: the reader's state of every project — pins, open folders,
    /// the selection, tabs. Pins are on this machine, so they go with the
    /// stored state, once that clear has landed.
    pub fn clear_workspaces(&mut self, cx: &mut Context<Self>) {
        let call = AppStore::global(cx).storage().prefs().clear_workspaces();
        self.clear(call, true, cx);
    }

    /// Then the project list again, built anew: an open project would show
    /// what was cleared, and keep it.
    fn clear(&mut self, call: StoreFuture<()>, forget_pins: bool, cx: &mut Context<Self>) {
        run_store(cx, call, move |this, result, cx| match result {
            Ok(()) => {
                if forget_pins {
                    crate::pins_local::clear_scope(&this.pin_scope());
                }
                this.go_home(cx);
                cx.emit(AppEvent::Cleared);
            }
            Err(error) => cx.emit(AppEvent::Failed(error)),
        });
    }

    /// Whose pins, JSON view and drafts are kept on this machine.
    pub(crate) fn pin_scope(&self) -> String {
        crate::pins_local::scope(self.me().map(|me| me.account.id.as_str()))
    }

    /// The window moved or settled on a monitor. A zoom remembers the monitor
    /// and leaves the size from before it. Nothing is notified: a settings
    /// field is a snapshot and must not be rewritten while it is typed in.
    #[cfg(not(target_family = "wasm"))]
    pub fn note_monitor(&mut self, id: &str, placement: MonitorPlacement, zoomed: bool, cx: &mut Context<Self>) {
        let Some(next) = remember_monitor(&self.prefs.monitors, &self.prefs.last_monitor, id, placement, zoomed) else {
            return;
        };
        self.prefs.monitors = next.monitors;
        self.prefs.last_monitor = next.last_monitor;
        self.schedule_save(cx);
    }

    /// The document to write before the process exits, and the gate the
    /// other saves wait on. A save still waiting is dropped: this write is
    /// the last one.
    #[cfg(not(target_family = "wasm"))]
    pub fn prefs_to_flush(&mut self) -> (AppPrefs, Arc<Mutex<()>>) {
        self.save_task = None;
        (self.prefs.clone(), self.saves.clone())
    }

    /// F14.5: the workspace's columns, saved once a drag settles.
    pub fn set_columns(&mut self, columns: ColumnWidths, cx: &mut Context<Self>) {
        if self.prefs.columns == columns {
            return;
        }
        self.prefs.columns = columns;
        self.schedule_save(cx);
    }

    /// The desktop looked for a newer release `at` (Unix seconds).
    pub fn note_update_check(&mut self, at: i64, cx: &mut Context<Self>) {
        self.prefs.updates.last_check = at;
        self.schedule_save(cx);
    }

    /// Not to be told of `version` again, unless asked to look.
    pub fn skip_update(&mut self, version: String, cx: &mut Context<Self>) {
        if self.prefs.updates.skipped != version {
            self.prefs.updates.skipped = version;
            self.schedule_save(cx);
            cx.notify();
        }
    }

    /// Whether the desktop looks for a newer release at start.
    /// F6: whether the desktop backs up by itself.
    pub fn set_auto_backup(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.prefs.backups.auto != on {
            self.prefs.backups.auto = on;
            self.schedule_save(cx);
            cx.notify();
        }
    }

    /// F6: a while after the start, then every hour, a backup of its own
    /// when one is due.
    fn watch_backups(&mut self, cx: &mut Context<Self>) {
        self.backing_up = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(BACKUP_START).await;
            loop {
                match this.update(cx, |this, cx| this.back_up_by_itself(cx)) {
                    Ok(Some(backing_up)) => backing_up.await,
                    Ok(None) => {}
                    Err(_) => return,
                }
                cx.background_executor().timer(BACKUP_LOOK).await;
            }
        }));
    }

    /// F6: a backup into the desktop's own folder, when the reader has them
    /// on and the newest there is a day old; none of an empty database.
    /// Done quietly: a failure is logged.
    fn back_up_by_itself(&mut self, cx: &mut Context<Self>) -> Option<Task<()>> {
        if !self.prefs.backups.auto {
            return None;
        }
        let backups = AppStore::global(cx).backups().cloned()?;
        Some(cx.background_spawn(async move {
            let now = jiff::ZonedDateTime::now();
            if !this_build::backup_due(now.datetime()) {
                return;
            }
            let at = Timestamp::from_zoned(&now);
            match backup::back_up_some(backups, at).await {
                Ok(None) => {}
                Ok(Some(bytes)) => match this_build::keep_backup(&cyberapi_core::backup::file_name(&at), &bytes) {
                    Ok(path) => tracing::info!(path = %path.display(), "backed up by itself"),
                    Err(error) => warn!(error, "a backup of its own could not be kept"),
                },
                Err(error) => warn!(%error, "the data could not be backed up"),
            }
        }))
    }

    pub fn set_auto_update_check(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.prefs.updates.auto_check != on {
            self.prefs.updates.auto_check = on;
            self.schedule_save(cx);
            cx.notify();
        }
    }

    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let _ = this.update(cx, |this, cx| this.save_prefs(cx));
        }));
    }

    /// F13.1: everything in a backup file in the downloads folder, named
    /// for now.
    pub fn back_up(&mut self, cx: &mut Context<Self>) {
        let Some(backups) = AppStore::global(cx).backups().cloned() else {
            return;
        };
        let at = Timestamp::from_zoned(&jiff::ZonedDateTime::now());
        let name = cyberapi_core::backup::file_name(&at);
        let saving = cx.background_spawn(async move {
            let bytes = backup::back_up(backups, at).await.map_err(AppEvent::BackupFailed)?;
            this_build::save_to_downloads(&name, &bytes)
                .map(AppEvent::BackedUp)
                .map_err(AppEvent::FileFailed)
        });
        cx.spawn(async move |this, cx| {
            let event = saving.await.unwrap_or_else(|failed| failed);
            let _ = this.update(cx, |_, cx| cx.emit(event));
        })
        .detach();
    }

    /// F13.2: everything replaced by the backup in `path`, then the project
    /// list again. Offered on that list only, so no open project has edits
    /// still to save over the backup's.
    pub fn restore(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(backups) = AppStore::global(cx).backups().cloned() else {
            return;
        };
        let restoring = cx.background_spawn(async move {
            let bytes = this_build::read_bytes(&path).map_err(AppEvent::FileFailed)?;
            backup::restore(backups, bytes)
                .await
                .map(|()| AppEvent::Restored)
                .map_err(AppEvent::BackupFailed)
        });
        cx.spawn(async move |this, cx| {
            let event = restoring.await.unwrap_or_else(|failed| failed);
            let _ = this.update(cx, |this, cx| {
                if matches!(event, AppEvent::Restored) {
                    this.go_home(cx);
                }
                cx.emit(event);
            });
        })
        .detach();
    }

    /// Settings are saved in the background; a failure costs the reader the
    /// choice next launch, not now, so it is only logged.
    fn save_prefs(&self, cx: &mut Context<Self>) {
        let call = AppStore::global(cx).storage().prefs().set_app(self.prefs.clone());
        run_serial(cx, &self.saves, call, |_, result, _| {
            if let Err(error) = result {
                warn!(%error, "the settings could not be saved");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_core::prefs::{HttpVersion, WorkspacePrefs};
    use cyberapi_core::response::HttpResponse;
    use cyberapi_http::{PreparedRequest, SendFuture};
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::TestAppContext;
    use std::cell::RefCell;
    use std::rc::Rc;

    struct NoEngine;

    impl HttpEngine for NoEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(std::future::pending())
        }
    }

    fn create(store: &MemoryStore, name: &str) -> Collection {
        pollster::block_on(store.storage().collections().create(NewCollection {
            name: name.into(),
            ..Default::default()
        }))
        .expect("create")
    }

    fn names(store: &MemoryStore) -> Vec<String> {
        pollster::block_on(store.storage().collections().list())
            .expect("list")
            .into_iter()
            .map(|collection| collection.name)
            .collect()
    }

    /// The app on `store`, and what its state has told the window.
    fn launch(store: &MemoryStore, cx: &mut TestAppContext) -> (Entity<AppState>, Rc<RefCell<Vec<String>>>) {
        let events: Rc<RefCell<Vec<String>>> = Rc::default();
        let seen = events.clone();
        let state = cx.update(|cx| {
            let extras = Extras {
                backups: Some(Arc::new(store.clone())),
                ..Default::default()
            };
            AppStore::init(store.storage(), Arc::new(NoEngine), AppPrefs::default(), extras, cx);
            let state = AppStore::global(cx).state().clone();
            cx.subscribe(&state, move |_, event, _| {
                seen.borrow_mut().push(match event {
                    AppEvent::BackedUp(_) => "backed up".into(),
                    AppEvent::Restored => "restored".into(),
                    AppEvent::BackupFailed(failure) => format!("failed: {failure}"),
                    AppEvent::FileFailed(message) => format!("file: {message}"),
                    AppEvent::Cleared => "cleared".into(),
                    AppEvent::Failed(error) => format!("store: {error}"),
                });
            })
            .detach();
            state
        });
        (state, events)
    }

    /// #65: a project made from an import opens, and only it takes the
    /// import, once.
    #[gpui_kit::test]
    async fn a_project_made_from_an_import_takes_it_once(cx: &mut TestAppContext) {
        let store = MemoryStore::new();
        let shop = create(&store, "shop");
        let other = create(&store, "other");
        let (state, _) = launch(&store, cx);
        let bundle = Arc::new(cyberapi_core::import::curl_command("curl https://a.test/orders").expect("a command"));
        state.update(cx, |state, cx| state.open_importing(shop.clone(), bundle.clone(), cx));
        state.update(cx, |state, _| {
            assert_eq!(state.route(), &Route::Workspace(shop.clone()));
            assert_eq!(state.take_import(&other.id), None, "another project's");
            assert_eq!(state.take_import(&shop.id), Some(bundle));
            assert_eq!(state.take_import(&shop.id), None, "once");
        });
    }

    /// F2: a project opened at one of its APIs: only it selects it, once.
    #[gpui_kit::test]
    async fn a_project_opened_at_an_api_selects_it_once(cx: &mut TestAppContext) {
        let store = MemoryStore::new();
        let shop = create(&store, "shop");
        let other = create(&store, "other");
        let (state, _) = launch(&store, cx);
        let api = ItemId::new("login");
        state.update(cx, |state, cx| state.open_at(shop.clone(), api.clone(), cx));
        state.update(cx, |state, _| {
            assert_eq!(state.route(), &Route::Workspace(shop.clone()));
            assert_eq!(state.take_selecting(&other.id), None, "another project's");
            assert_eq!(state.take_selecting(&shop.id), Some(api));
            assert_eq!(state.take_selecting(&shop.id), None, "once");
        });
    }

    /// Global history: opening a specific response targets that project once.
    #[gpui_kit::test]
    async fn opening_response_at_targets_project_and_consumes_once(cx: &mut TestAppContext) {
        let store = MemoryStore::new();
        let shop = create(&store, "shop");
        let other = create(&store, "other");
        let (state, _) = launch(&store, cx);
        let api = ItemId::new("login");
        state.update(cx, |state, cx| {
            state.open_response_at(shop.clone(), api.clone(), "resp-42".into(), cx)
        });
        state.update(cx, |state, _| {
            assert_eq!(state.route(), &Route::Workspace(shop.clone()));
            assert_eq!(state.take_opening_response(&other.id), None);
            assert_eq!(state.take_opening_response(&shop.id), Some((api, "resp-42".into())));
            assert_eq!(state.take_opening_response(&shop.id), None);
        });
    }

    /// F1.1 / F1.9: the project open at the last exit opens again; one that
    /// is gone leaves the project list, and is forgotten.
    #[gpui_kit::test]
    async fn the_last_project_opens_again(cx: &mut TestAppContext) {
        let store = MemoryStore::new();
        let shop = create(&store, "shop");
        let start = |last: Option<CollectionId>, cx: &mut TestAppContext| {
            let state = cx.update(|cx| {
                let prefs = AppPrefs {
                    last_collection: last,
                    ..Default::default()
                };
                AppStore::init(store.storage(), Arc::new(NoEngine), prefs, Extras::default(), cx);
                AppStore::global(cx).state().clone()
            });
            cx.run_until_parked();
            state
        };
        let state = start(Some(shop.id.clone()), cx);
        assert_eq!(
            state.read_with(cx, |state, _| state.route().clone()),
            Route::Workspace(shop.clone())
        );
        state.update(cx, |state, cx| state.go_home(cx));
        cx.run_until_parked();
        let kept = pollster::block_on(store.storage().prefs().app()).expect("prefs");
        assert_eq!(kept.last_collection, None, "the list is where the reader left");

        let state = start(Some(CollectionId::new("gone")), cx);
        assert_eq!(state.read_with(cx, |state, _| state.route().clone()), Route::Dashboard);
        assert_eq!(
            state.read_with(cx, |state, _| state.prefs().last_collection.clone()),
            None
        );
    }

    /// The way JSON opens lives on this machine. Resetting settings puts it
    /// back, and never writes it into the settings document.
    #[gpui_kit::test]
    async fn the_json_view_stays_on_this_machine(cx: &mut TestAppContext) {
        let store = MemoryStore::new();
        let (state, _) = launch(&store, cx);
        state.update(cx, |state, cx| {
            state.set_json_view(crate::json_view_local::JsonView::Tree, cx)
        });
        cx.run_until_parked();
        let kept = pollster::block_on(store.storage().prefs().app()).expect("prefs");
        assert_eq!(kept, AppPrefs::default(), "the server's settings do not gain it");
        assert_eq!(crate::json_view_local::get(""), crate::json_view_local::JsonView::Tree);
        state.update(cx, |state, cx| state.reset_prefs(cx));
        cx.run_until_parked();
        assert_eq!(
            state.read_with(cx, |state, _| state.json_view()),
            crate::json_view_local::JsonView::Pretty
        );
        assert_eq!(
            crate::json_view_local::get(""),
            crate::json_view_local::JsonView::Pretty
        );
    }

    /// F14.6–F14.9: kept, handed to the next send, and reset.
    #[gpui_kit::test]
    async fn text_and_sending_settings_are_kept(cx: &mut TestAppContext) {
        let store = MemoryStore::new();
        let (state, _) = launch(&store, cx);
        let text = TextPrefs {
            ui_size: 16,
            editor_size: 15,
            wrap: false,
            show_tabs: true,
            ..Default::default()
        };
        let sending = SendPrefs {
            follow_redirects: true,
            accept_invalid_certs: true,
            http_version: HttpVersion::Http1,
            ..Default::default()
        };
        state.update(cx, |state, cx| {
            state.set_text(text.clone(), cx);
            state.set_sending(sending.clone(), cx);
        });
        cx.run_until_parked();
        let kept = pollster::block_on(store.storage().prefs().app()).expect("prefs");
        assert_eq!((kept.text, kept.sending), (text, sending.clone()));
        assert_eq!(cx.update(|cx| AppStore::global(cx).sender(cx).sending), sending);

        state.update(cx, |state, cx| state.reset_prefs(cx));
        cx.run_until_parked();
        let kept = pollster::block_on(store.storage().prefs().app()).expect("prefs");
        assert_eq!((kept.text, kept.sending), (TextPrefs::default(), SendPrefs::default()));
    }

    /// The reader's groups: set, renamed, folded, kept by a reset, and left
    /// by a deleted project.
    #[gpui_kit::test]
    async fn projects_go_in_the_readers_groups(cx: &mut TestAppContext) {
        let store = MemoryStore::new();
        let (shop, blog) = (create(&store, "shop"), create(&store, "blog"));
        let state = cx.update(|cx| {
            AppStore::init(
                store.storage(),
                Arc::new(NoEngine),
                AppPrefs::default(),
                Extras::default(),
                cx,
            );
            AppStore::global(cx).state().clone()
        });
        cx.run_until_parked();
        state.update(cx, |state, cx| {
            state.set_project_group(shop.id.clone(), " work ", cx);
            state.set_project_group(blog.id.clone(), "work", cx);
            state.toggle_group(Some("work"), cx);
            state.rename_group("work", "jobs", cx);
            state.set_project_group(blog.id.clone(), "", cx);
            state.reset_prefs(cx);
        });
        cx.run_until_parked();
        let kept = pollster::block_on(store.storage().prefs().app()).expect("prefs");
        assert_eq!(
            kept.project_groups.into_iter().collect::<Vec<_>>(),
            [(shop.id.clone(), "jobs".to_string())]
        );
        assert_eq!(kept.folded_groups, ["jobs"], "folded as it was, under its new name");

        // Ungrouped: every project of it in none, and no fold left behind.
        state.update(cx, |state, cx| {
            state.set_project_group(blog.id.clone(), "jobs", cx);
            state.rename_group("jobs", "", cx);
        });
        cx.run_until_parked();
        let kept = pollster::block_on(store.storage().prefs().app()).expect("prefs");
        assert!(kept.project_groups.is_empty(), "{:?}", kept.project_groups);
        assert!(kept.folded_groups.is_empty(), "{:?}", kept.folded_groups);
        state.update(cx, |state, cx| state.set_project_group(shop.id.clone(), "jobs", cx));

        assert!(crate::pins_local::set(
            "",
            &shop.id,
            &[cyberapi_core::ItemId::new("login")]
        ));
        state.update(cx, |state, cx| state.forget_project(&shop.id, cx));
        cx.run_until_parked();
        let kept = pollster::block_on(store.storage().prefs().app()).expect("prefs");
        assert!(kept.project_groups.is_empty());
        assert_eq!(
            crate::pins_local::get("", &shop.id),
            None,
            "a deleted project leaves no pins"
        );
    }

    /// F15.3: the history of every project goes, and the state of every
    /// project, each on its own; the window is back on the project list.
    #[gpui_kit::test]
    async fn the_readers_history_and_state_clear(cx: &mut TestAppContext) {
        let store = MemoryStore::new();
        let shop = create(&store, "shop");
        let storage = store.storage();
        let api = pollster::block_on(storage.tree().create_api(shop.id.clone(), None, "ping".into()))
            .expect("an API")
            .item
            .id;
        pollster::block_on(storage.history().add(
            HttpResponse {
                collection: shop.id.clone(),
                api: api.clone(),
                status: Some(200),
                ..Default::default()
            },
            cyberapi_core::response::HISTORY_LIMIT,
        ))
        .expect("a response");
        let pinned = WorkspacePrefs {
            pinned: vec![api.clone()],
            ..Default::default()
        };
        pollster::block_on(storage.prefs().set_workspace(shop.id.clone(), pinned.clone())).expect("pins");
        assert!(crate::pins_local::set("", &shop.id, std::slice::from_ref(&api)));

        let (state, events) = launch(&store, cx);
        state.update(cx, |state, cx| state.open_collection(shop.clone(), cx));
        state.update(cx, |state, cx| state.clear_history(cx));
        cx.run_until_parked();
        assert_eq!(*events.borrow(), ["cleared"]);
        assert_eq!(state.read_with(cx, |state, _| state.route().clone()), Route::Dashboard);
        let history = pollster::block_on(storage.history().list(shop.id.clone(), api.clone())).expect("list");
        assert!(history.is_empty());
        let kept = pollster::block_on(storage.prefs().workspace(shop.id.clone())).expect("prefs");
        assert_eq!(kept, pinned, "the pins are another thing to clear");
        assert_eq!(
            crate::pins_local::get("", &shop.id),
            Some(vec![api.clone()]),
            "clearing history leaves the pins on this machine"
        );

        state.update(cx, |state, cx| state.clear_workspaces(cx));
        cx.run_until_parked();
        let kept = pollster::block_on(storage.prefs().workspace(shop.id.clone())).expect("prefs");
        assert_eq!(kept, WorkspacePrefs::default());
        assert_eq!(crate::pins_local::get("", &shop.id), None);
    }

    #[gpui_kit::test]
    async fn a_restore_replaces_everything_and_goes_home(cx: &mut TestAppContext) {
        let backed_up = MemoryStore::new();
        create(&backed_up, "shop");
        let at = Timestamp::from_zoned(&jiff::ZonedDateTime::now());
        let bytes = pollster::block_on(backup::back_up(Arc::new(backed_up), at)).expect("backed up");
        let dir = tempfile::tempdir().expect("a directory");
        let file = dir.path().join("backup.zip");
        std::fs::write(&file, bytes).expect("write");

        let store = MemoryStore::new();
        let mine = create(&store, "mine");
        let (state, events) = launch(&store, cx);
        state.update(cx, |state, cx| state.open_collection(mine, cx));
        state.update(cx, |state, cx| state.restore(file.clone(), cx));
        cx.run_until_parked();
        assert_eq!(*events.borrow(), ["restored"]);
        assert_eq!(state.read_with(cx, |state, _| state.route().clone()), Route::Dashboard);
        assert_eq!(names(&store), ["shop"]);

        // Not a backup: nothing changes, and the reader is told why.
        std::fs::write(&file, b"not a zip").expect("write");
        state.update(cx, |state, cx| state.restore(file.clone(), cx));
        cx.run_until_parked();
        assert!(events.borrow()[1].starts_with("failed: "), "{:?}", events.borrow());
        assert_eq!(names(&store), ["shop"]);
    }

    #[gpui_kit::test]
    async fn first_admin_auto_requests_self_check_once_per_admin(cx: &mut TestAppContext) {
        struct WebMeTransport;
        impl cyberapi_store_bridge::Transport for WebMeTransport {
            fn post(
                &self,
                _path: &'static str,
                _body: Vec<u8>,
            ) -> std::pin::Pin<
                Box<dyn std::future::Future<Output = Result<cyberapi_store_bridge::Response, String>> + Send>,
            > {
                Box::pin(async { Err("unused".into()) })
            }
        }
        struct StaticDir(bool);
        impl cyberapi_store::DirectoryStore for StaticDir {
            fn me(&self) -> cyberapi_store::StoreFuture<cyberapi_core::directory::Me> {
                let admin = self.0;
                Box::pin(async move {
                    Ok(cyberapi_core::directory::Me {
                        account: cyberapi_core::directory::AccountInfo {
                            id: cyberapi_core::AccountId::new("a1"),
                            name: "admin".into(),
                            display_name: "Admin".into(),
                            admin,
                            disabled: false,
                            demo: false,
                            active_sessions: 0,
                        },
                        teams: Vec::new(),
                    })
                })
            }
            fn accounts(&self) -> cyberapi_store::StoreFuture<Vec<cyberapi_core::directory::AccountInfo>> {
                Box::pin(async { Ok(Vec::new()) })
            }
            fn create_team(&self, _: String) -> cyberapi_store::StoreFuture<cyberapi_core::directory::Team> {
                Box::pin(async {
                    Err(cyberapi_store::StoreError::Forbidden {
                        needed: cyberapi_core::access::CollectionRole::Viewer,
                    })
                })
            }
            fn rename_team(&self, _: cyberapi_core::TeamId, _: String) -> cyberapi_store::StoreFuture<()> {
                Box::pin(async { Ok(()) })
            }
            fn delete_team(&self, _: cyberapi_core::TeamId) -> cyberapi_store::StoreFuture<()> {
                Box::pin(async { Ok(()) })
            }
            fn members(
                &self,
                _: cyberapi_core::TeamId,
            ) -> cyberapi_store::StoreFuture<Vec<cyberapi_core::directory::Member>> {
                Box::pin(async { Ok(Vec::new()) })
            }
            fn set_member(
                &self,
                _: cyberapi_core::TeamId,
                _: cyberapi_core::AccountId,
                _: Option<cyberapi_core::access::TeamRole>,
            ) -> cyberapi_store::StoreFuture<()> {
                Box::pin(async { Ok(()) })
            }
            fn grants(&self, _: CollectionId) -> cyberapi_store::StoreFuture<Vec<cyberapi_core::directory::Grant>> {
                Box::pin(async { Ok(Vec::new()) })
            }
            fn set_grant(
                &self,
                _: CollectionId,
                _: cyberapi_core::access::Grantee,
                _: Option<cyberapi_core::access::CollectionRole>,
            ) -> cyberapi_store::StoreFuture<()> {
                Box::pin(async { Ok(()) })
            }
            fn transfer(&self, _: CollectionId, _: cyberapi_core::TeamId) -> cyberapi_store::StoreFuture<()> {
                Box::pin(async { Ok(()) })
            }
            fn invites(&self) -> cyberapi_store::StoreFuture<Vec<cyberapi_core::directory::Invite>> {
                Box::pin(async { Ok(Vec::new()) })
            }
            fn create_invite(
                &self,
                _: Option<cyberapi_core::directory::TeamPlace>,
            ) -> cyberapi_store::StoreFuture<cyberapi_core::directory::NewInvite> {
                Box::pin(async {
                    Err(cyberapi_store::StoreError::Forbidden {
                        needed: cyberapi_core::access::CollectionRole::Viewer,
                    })
                })
            }
            fn revoke_invite(&self, _: cyberapi_core::InviteId) -> cyberapi_store::StoreFuture<()> {
                Box::pin(async { Ok(()) })
            }
            fn update_account(
                &self,
                _: cyberapi_core::AccountId,
                _: cyberapi_store::AccountEdit,
            ) -> cyberapi_store::StoreFuture<cyberapi_core::directory::AccountInfo> {
                Box::pin(async {
                    Err(cyberapi_store::StoreError::Forbidden {
                        needed: cyberapi_core::access::CollectionRole::Viewer,
                    })
                })
            }
            fn reset_password(&self, _: cyberapi_core::AccountId, _: String) -> cyberapi_store::StoreFuture<()> {
                Box::pin(async { Ok(()) })
            }
            fn change_password(&self, _: String, _: String) -> cyberapi_store::StoreFuture<()> {
                Box::pin(async { Ok(()) })
            }
            fn mcp_tokens(&self) -> cyberapi_store::StoreFuture<Vec<cyberapi_core::directory::McpToken>> {
                Box::pin(async { Ok(Vec::new()) })
            }
            fn issue_mcp_token(
                &self,
                _: cyberapi_core::directory::NewMcpToken,
            ) -> cyberapi_store::StoreFuture<cyberapi_core::directory::IssuedMcpToken> {
                Box::pin(async {
                    Err(cyberapi_store::StoreError::Forbidden {
                        needed: cyberapi_core::access::CollectionRole::Viewer,
                    })
                })
            }
            fn revoke_mcp_token(&self, _: cyberapi_core::McpTokenId) -> cyberapi_store::StoreFuture<()> {
                Box::pin(async { Ok(()) })
            }
            fn sessions(&self) -> cyberapi_store::StoreFuture<Vec<cyberapi_core::directory::SessionInfo>> {
                Box::pin(async { Ok(Vec::new()) })
            }
            fn revoke_session(&self, _: String) -> cyberapi_store::StoreFuture<()> {
                Box::pin(async { Ok(()) })
            }
            fn revoke_other_sessions(&self) -> cyberapi_store::StoreFuture<u32> {
                Box::pin(async { Ok(0) })
            }
            fn revoke_account_sessions(&self, _: cyberapi_core::AccountId) -> cyberapi_store::StoreFuture<u32> {
                Box::pin(async { Ok(0) })
            }
        }

        // Non-admin web user never triggers pending self-check.
        let store_member = MemoryStore::new();
        let extras_member = Extras {
            directory: Some(Arc::new(StaticDir(false))),
            ai_transport: Some(Arc::new(WebMeTransport)),
            sign_out: Some(Arc::new(|| Box::pin(async {}))),
            ..Default::default()
        };
        let state_member = cx.update(|cx| {
            AppStore::init(
                store_member.storage(),
                Arc::new(NoEngine),
                AppPrefs::default(),
                extras_member,
                cx,
            );
            AppStore::global(cx).state().clone()
        });
        cx.run_until_parked();
        assert!(!state_member.read_with(cx, |s, _| s.has_pending_self_check()));

        // First-time web admin sets seen_self_check + triggers pending_self_check once.
        let store_admin = MemoryStore::new();
        let extras_admin = Extras {
            directory: Some(Arc::new(StaticDir(true))),
            ai_transport: Some(Arc::new(WebMeTransport)),
            sign_out: Some(Arc::new(|| Box::pin(async {}))),
            ..Default::default()
        };
        let state_admin = cx.update(|cx| {
            AppStore::init(
                store_admin.storage(),
                Arc::new(NoEngine),
                AppPrefs::default(),
                extras_admin,
                cx,
            );
            AppStore::global(cx).state().clone()
        });
        cx.run_until_parked();
        assert!(state_admin.read_with(cx, |s, _| s.has_pending_self_check() && s.prefs().seen_self_check));
        assert!(state_admin.update(cx, |s, _| s.take_pending_self_check()));
        assert!(!state_admin.read_with(cx, |s, _| s.has_pending_self_check()));

        // Reloading me again does NOT re-trigger auto open.
        state_admin.update(cx, |s, cx| s.reload_me(cx));
        cx.run_until_parked();
        assert!(!state_admin.read_with(cx, |s, _| s.has_pending_self_check()));
    }

    #[gpui_kit::test]
    async fn project_deep_links_and_browser_hash_navigation_update_route_and_selection(cx: &mut TestAppContext) {
        let store = MemoryStore::new();
        let shop = create(&store, "shop");
        let (state, events) = launch(&store, cx);
        let api1 = ItemId::new("01API1");
        let api2 = ItemId::new("01API2");

        // 1. Opening a project+API deep link settles on the workspace and hands over the target API once.
        state.update(cx, |state, cx| {
            state.open_deep_link(
                DeepLink::Project {
                    collection: shop.id.clone(),
                    api: Some(api1.clone()),
                },
                cx,
            );
        });
        cx.run_until_parked();
        state.update(cx, |state, _| {
            assert_eq!(state.route(), &Route::Workspace(shop.clone()));
            assert!(!state.is_route_settling());
            assert!(state.take_replace_next_url());
            assert_eq!(state.take_selecting(&shop.id), Some(api1.clone()));
            assert_eq!(state.take_selecting(&shop.id), None);
        });

        // 2. Navigating via browser hash within the same open project selects the new API in-place.
        let notifies: Rc<RefCell<usize>> = Rc::default();
        let notifies_ref = notifies.clone();
        cx.update(|cx| {
            cx.observe(&state, move |_, _| {
                *notifies_ref.borrow_mut() += 1;
            })
        })
        .detach();
        state.update(cx, |state, cx| {
            state.open_browser_hash(
                BrowserHash::DeepLink(DeepLink::Project {
                    collection: shop.id.clone(),
                    api: Some(api2.clone()),
                }),
                cx,
            );
        });
        cx.run_until_parked();
        assert!(*notifies.borrow() >= 1);
        state.update(cx, |state, _| {
            assert_eq!(state.route(), &Route::Workspace(shop.clone()));
            assert!(!state.is_route_settling());
            assert!(state.take_replace_next_url());
            assert_eq!(state.take_selecting(&shop.id), Some(api2));
        });

        // 3. Navigating to the empty hash returns to Dashboard.
        state.update(cx, |state, cx| {
            state.open_browser_hash(BrowserHash::Dashboard, cx);
        });
        cx.run_until_parked();
        state.update(cx, |state, _| {
            assert_eq!(state.route(), &Route::Dashboard);
            assert!(!state.is_route_settling());
            assert!(state.take_replace_next_url());
        });

        // 4. Opening a nonexistent project deep link settles on Dashboard and reports an error.
        state.update(cx, |state, cx| {
            state.open_deep_link(
                DeepLink::Project {
                    collection: CollectionId::new("missing"),
                    api: Some(api1),
                },
                cx,
            );
        });
        cx.run_until_parked();
        state.update(cx, |state, _| {
            assert_eq!(state.route(), &Route::Dashboard);
            assert!(!state.is_route_settling());
            assert!(state.take_replace_next_url());
        });
        assert!(events.borrow().iter().any(|event| event.starts_with("store:")));
    }
}
