//! The desktop's copies of server projects end to end (`docs/server-sync.md`
//! §6): a bridge in memory — the wire protocol over a `MemoryStore`, signed
//! in as one account — the desktop's own store beside it, and the server,
//! dashboard and workspace states between them.

use super::copy::ServerCopy;
use super::{DashboardState, ServerState, ServerStatus, WorkspaceEvent, WorkspaceState};
use crate::server_local::{self, ServerFile};
use cyberapi_core::access::{CollectionRole, Grantee, TeamRole};
use cyberapi_core::directory::{
    AccountInfo, Grant, Invite, IssuedMcpToken, McpToken, Me, Member, NewInvite, NewMcpToken, SessionInfo, Team,
    TeamPlace,
};
use cyberapi_core::model::Collection;
use cyberapi_core::prefs::{SendPrefs, Timeouts};
use cyberapi_core::response::Exchange;
use cyberapi_core::template::NoFiles;
use cyberapi_core::{AccountId, CollectionId, InviteId, ItemId, McpTokenId, TeamId};
use cyberapi_http::{HttpEngine, PreparedRequest, SendError, SendFuture};
use cyberapi_service::Sender;
use cyberapi_store::{
    AccountEdit, DirectoryStore, MemoryStore, NewCollection, ServerCopyStore, Storage, StoreError, StoreFuture,
};
use cyberapi_store_bridge::{Call, Reply, dispatch};
use gpui_kit::{AppContext as _, Entity, TestAppContext};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const ADDRESS: &str = "http://bridge.test";
const ACCOUNT: &str = "alice-id";

/// The server, behind the protocol: every call is the signed-in account's.
struct Bridge {
    server: MemoryStore,
    online: AtomicBool,
    /// Reached, but never answering: a bridge behind a network that drops
    /// what is sent to it.
    silent: AtomicBool,
    calls: AtomicUsize,
}

impl Bridge {
    fn me() -> Me {
        Me {
            account: AccountInfo {
                id: AccountId::new(ACCOUNT),
                name: "alice".into(),
                display_name: "Alice".into(),
                admin: false,
                disabled: false,
                demo: false,
                active_sessions: 0,
            },
            teams: vec![Team {
                id: TeamId::new("team"),
                name: "team".into(),
                personal: false,
                role: TeamRole::Owner,
            }],
        }
    }
}

impl HttpEngine for Bridge {
    fn send(&self, request: PreparedRequest) -> SendFuture {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.silent.load(Ordering::SeqCst) {
            return Box::pin(std::future::pending());
        }
        if !self.online.load(Ordering::SeqCst) {
            return Box::pin(async {
                Err(SendError::Connect {
                    message: "offline".into(),
                })
            });
        }
        let storage = self.server.storage();
        Box::pin(async move {
            let reply = if request.url.ends_with("/v1/store") {
                match serde_json::from_slice::<Call>(&request.body) {
                    Ok(Call::DirectoryMe) => Reply::Ok(serde_json::to_value(Bridge::me()).unwrap_or_default()),
                    Ok(call) => {
                        dispatch(
                            &storage,
                            &NoDirectory,
                            &NoDirectory,
                            &NoDirectory,
                            &NoDirectory,
                            &NoDirectory,
                            call,
                        )
                        .await
                    }
                    Err(error) => Reply::Err(StoreError::backend(error)),
                }
            } else {
                Reply::Err(StoreError::backend("not this bridge's"))
            };
            Ok(Exchange {
                status: 200,
                body: serde_json::to_vec(&reply).unwrap_or_default(),
                ..Default::default()
            })
        })
    }
}

/// Nothing of the directory but who is signed in, which [`Bridge`] answers.
struct NoDirectory;

fn none<T: Send + 'static>() -> StoreFuture<T> {
    Box::pin(async { Err(StoreError::backend("no directory here")) })
}

impl cyberapi_store::VersionStore for NoDirectory {
    fn versions(&self, _: CollectionId) -> StoreFuture<Vec<cyberapi_core::sync::ProjectVersion>> {
        none()
    }
    fn version(&self, _: CollectionId, _: String) -> StoreFuture<cyberapi_core::sync::ProjectConfig> {
        none()
    }
}

impl cyberapi_store::MonitorStore for NoDirectory {
    fn load(&self, _: CollectionId) -> StoreFuture<cyberapi_core::monitor::MonitorsSnapshot> {
        none()
    }
    fn create(
        &self,
        _: CollectionId,
        _: cyberapi_core::monitor::MonitorInput,
    ) -> StoreFuture<cyberapi_core::monitor::Monitor> {
        none()
    }
    fn update(
        &self,
        _: CollectionId,
        _: String,
        _: cyberapi_core::monitor::MonitorInput,
    ) -> StoreFuture<cyberapi_core::monitor::Monitor> {
        none()
    }
    fn delete(&self, _: CollectionId, _: String) -> StoreFuture<()> {
        none()
    }
    fn trigger(&self, _: CollectionId, _: String) -> StoreFuture<cyberapi_core::run_record::RunRecord> {
        none()
    }
    fn create_channel(
        &self,
        _: CollectionId,
        _: cyberapi_core::monitor::ChannelInput,
    ) -> StoreFuture<cyberapi_core::monitor::NotificationChannel> {
        none()
    }
    fn update_channel(
        &self,
        _: CollectionId,
        _: String,
        _: cyberapi_core::monitor::ChannelInput,
    ) -> StoreFuture<cyberapi_core::monitor::NotificationChannel> {
        none()
    }
    fn delete_channel(&self, _: CollectionId, _: String) -> StoreFuture<()> {
        none()
    }
}

impl DirectoryStore for NoDirectory {
    fn me(&self) -> StoreFuture<Me> {
        none()
    }
    fn accounts(&self) -> StoreFuture<Vec<AccountInfo>> {
        none()
    }
    fn create_team(&self, _: String) -> StoreFuture<Team> {
        none()
    }
    fn rename_team(&self, _: TeamId, _: String) -> StoreFuture<()> {
        none()
    }
    fn delete_team(&self, _: TeamId) -> StoreFuture<()> {
        none()
    }
    fn members(&self, _: TeamId) -> StoreFuture<Vec<Member>> {
        none()
    }
    fn set_member(&self, _: TeamId, _: AccountId, _: Option<TeamRole>) -> StoreFuture<()> {
        none()
    }
    fn grants(&self, _: CollectionId) -> StoreFuture<Vec<Grant>> {
        none()
    }
    fn set_grant(&self, _: CollectionId, _: Grantee, _: Option<CollectionRole>) -> StoreFuture<()> {
        none()
    }
    fn transfer(&self, _: CollectionId, _: TeamId) -> StoreFuture<()> {
        none()
    }
    fn invites(&self) -> StoreFuture<Vec<Invite>> {
        none()
    }
    fn create_invite(&self, _: Option<TeamPlace>) -> StoreFuture<NewInvite> {
        none()
    }
    fn revoke_invite(&self, _: InviteId) -> StoreFuture<()> {
        none()
    }
    fn update_account(&self, _: AccountId, _: AccountEdit) -> StoreFuture<AccountInfo> {
        none()
    }
    fn reset_password(&self, _: AccountId, _: String) -> StoreFuture<()> {
        none()
    }
    fn change_password(&self, _: String, _: String) -> StoreFuture<()> {
        none()
    }
    fn mcp_tokens(&self) -> StoreFuture<Vec<McpToken>> {
        none()
    }
    fn issue_mcp_token(&self, _: NewMcpToken) -> StoreFuture<IssuedMcpToken> {
        none()
    }
    fn revoke_mcp_token(&self, _: McpTokenId) -> StoreFuture<()> {
        none()
    }
    fn sessions(&self) -> StoreFuture<Vec<SessionInfo>> {
        none()
    }
    fn revoke_session(&self, _: String) -> StoreFuture<()> {
        none()
    }
    fn revoke_other_sessions(&self) -> StoreFuture<u32> {
        none()
    }
    fn revoke_account_sessions(&self, _: AccountId) -> StoreFuture<u32> {
        none()
    }
}

impl cyberapi_store::CommentStore for NoDirectory {
    fn list_comments(&self, _: CollectionId, _: ItemId) -> StoreFuture<Vec<cyberapi_core::comments::ApiComment>> {
        none()
    }
    fn comment_counts(&self, _: CollectionId) -> StoreFuture<std::collections::BTreeMap<ItemId, u32>> {
        none()
    }
    fn add_comment(&self, _: cyberapi_core::comments::NewComment) -> StoreFuture<cyberapi_core::comments::ApiComment> {
        none()
    }
    fn delete_comment(&self, _: CollectionId, _: String) -> StoreFuture<()> {
        none()
    }
    fn mentionable_accounts(&self, _: CollectionId) -> StoreFuture<Vec<cyberapi_core::comments::MentionAccount>> {
        none()
    }
    fn unread_mentions(&self) -> StoreFuture<Vec<cyberapi_core::comments::CommentMention>> {
        none()
    }
    fn mark_mentions_read(&self, _: Vec<String>) -> StoreFuture<()> {
        none()
    }
}

impl cyberapi_store::ReviewStore for NoDirectory {
    fn list_reviews(&self, _: CollectionId) -> StoreFuture<Vec<cyberapi_core::reviews::ChangeReviewSummary>> {
        none()
    }
    fn get_review(&self, _: CollectionId, _: String) -> StoreFuture<cyberapi_core::reviews::ChangeReview> {
        none()
    }
    fn submit_review(
        &self,
        _: cyberapi_core::reviews::NewChangeReview,
    ) -> StoreFuture<cyberapi_core::reviews::ChangeReviewSummary> {
        none()
    }
    fn approve_review(&self, _: CollectionId, _: String, _: String) -> StoreFuture<u64> {
        none()
    }
    fn reject_review(
        &self,
        _: CollectionId,
        _: String,
        _: String,
    ) -> StoreFuture<cyberapi_core::reviews::ChangeReviewSummary> {
        none()
    }
    fn withdraw_review(&self, _: CollectionId, _: String) -> StoreFuture<cyberapi_core::reviews::ChangeReviewSummary> {
        none()
    }
}

struct Machine {
    bridge: Arc<Bridge>,
    local: MemoryStore,
    server: Entity<ServerState>,
}

impl Machine {
    /// Signed in to the bridge as alice, its session kept from before.
    fn signed_in(cx: &mut TestAppContext) -> Self {
        server_local::write(&ServerFile {
            address: ADDRESS.into(),
            token: Some("tok".into()),
            account: Some(ACCOUNT.into()),
            ..Default::default()
        });
        let bridge = Arc::new(Bridge {
            server: MemoryStore::new(),
            online: AtomicBool::new(true),
            silent: AtomicBool::new(false),
            calls: AtomicUsize::new(0),
        });
        let local = MemoryStore::new();
        let engine: Arc<dyn HttpEngine> = bridge.clone();
        let copies: Arc<dyn ServerCopyStore> = Arc::new(local.clone());
        let server = cx.new(|cx| ServerState::new(engine, Some(copies), cx));
        cx.run_until_parked();
        Self { bridge, local, server }
    }

    fn dashboard(&self, cx: &mut TestAppContext) -> Entity<DashboardState> {
        let (local, server) = (self.local.storage(), self.server.clone());
        let dashboard = cx.new(|cx| DashboardState::new(local, None, Some(server), cx));
        cx.run_until_parked();
        dashboard
    }

    fn sender(&self) -> Sender {
        Sender {
            storage: self.local.storage(),
            engine: Arc::new(Answers),
            files: Arc::new(NoFiles("no files in tests")),
            env: Arc::new(cyberapi_core::template::NoEnv("no environment in tests")),
            op: Arc::new(cyberapi_core::template::NoOp("no 1Password in tests")),
            user_agent: "CyberAPI/test".into(),
            timeouts: Timeouts::default(),
            sending: SendPrefs::default(),
            inherited: Default::default(),
            environment: None,
            tokens: Default::default(),
            secrets: Default::default(),
            runtime: Vec::new(),
            cookie_scope: Default::default(),
            scripts: Default::default(),
        }
    }

    fn open(
        &self,
        collection: Collection,
        cx: &mut TestAppContext,
    ) -> (Entity<WorkspaceState>, Rc<RefCell<Vec<String>>>) {
        let (sender, local) = (self.sender(), self.local.storage());
        let server = self
            .server
            .read_with(cx, |server, _| server.storage().expect("signed in"));
        let copies: Arc<dyn ServerCopyStore> = Arc::new(self.local.clone());
        let copy = ServerCopy::desktop(&collection, local, copies, AccountId::new(ACCOUNT));
        let state = cx.new(|cx| WorkspaceState::server_copy(sender, collection, server, copy, cx));
        let told: Rc<RefCell<Vec<String>>> = Rc::default();
        let heard = told.clone();
        cx.update(|cx| {
            cx.subscribe(&state, move |_, event: &WorkspaceEvent, _| {
                heard.borrow_mut().push(format!("{event:?}"));
            })
            .detach();
        });
        cx.run_until_parked();
        (state, told)
    }

    async fn on_server(&self, name: &str) -> Collection {
        self.bridge
            .server
            .storage()
            .collections()
            .create(NewCollection {
                name: name.into(),
                ..Default::default()
            })
            .await
            .expect("a server project")
    }

    fn binding(&self, id: &CollectionId) -> Option<cyberapi_core::sync::CopyBinding> {
        let bound = pollster::block_on(self.local.copies()).expect("bindings");
        bound.into_iter().find(|binding| &binding.collection == id)
    }
}

/// Every request answered `200 ok`.
struct Answers;

impl HttpEngine for Answers {
    fn send(&self, _: PreparedRequest) -> SendFuture {
        Box::pin(async {
            Ok(Exchange {
                status: 200,
                body: b"ok".to_vec(),
                ..Default::default()
            })
        })
    }
}

fn api_names(storage: &Storage, id: &CollectionId) -> Vec<String> {
    let data = pollster::block_on(storage.tree().load(id.clone())).expect("load");
    let mut names: Vec<String> = data.apis.into_iter().map(|api| api.name).collect();
    names.sort();
    names
}

fn shown(dashboard: &Entity<DashboardState>, cx: &mut TestAppContext) -> Vec<String> {
    dashboard.read_with(cx, |state, _| {
        state
            .collections()
            .iter()
            .map(|collection| collection.name.clone())
            .collect()
    })
}

/// The list the server could not give: the last one stands, and the
/// server is out of reach until it answers again — the copies' cards say
/// so.
#[gpui_kit::test]
async fn a_list_the_server_cannot_give_keeps_the_last(cx: &mut TestAppContext) {
    let machine = Machine::signed_in(cx);
    let shop = machine.on_server("shop").await;
    let dashboard = machine.dashboard(cx);
    let revision = |cx: &mut TestAppContext| {
        dashboard.read_with(cx, |state, _| {
            state
                .collections()
                .iter()
                .find(|found| found.id == shop.id)
                .map(|found| found.revision)
        })
    };
    let before = revision(cx);
    assert!(dashboard.read_with(cx, |state, _| state.from_server(&shop.id)));

    machine.bridge.online.store(false, Ordering::SeqCst);
    dashboard.update(cx, |state, cx| state.refresh(cx));
    cx.run_until_parked();
    let status = machine.server.read_with(cx, |server, _| server.status().clone());
    assert!(matches!(status, ServerStatus::Unreachable(_)), "{status:?}");
    assert_eq!(revision(cx), before, "as the server last listed it");
    assert!(dashboard.read_with(cx, |state, _| state.from_server(&shop.id)));
}

/// G1: one of this machine's projects uploaded keeps its id on the server,
/// with all it holds; here it is the account's copy from then on, its
/// history still with it, and it is offered for upload no more.
#[gpui_kit::test]
async fn a_machines_project_is_uploaded_in_place(cx: &mut TestAppContext) {
    let machine = Machine::signed_in(cx);
    let local = machine.local.storage();
    let mine = local
        .collections()
        .create(NewCollection {
            name: "scratch".into(),
            ..Default::default()
        })
        .await
        .expect("a project of this machine's");
    let folder = local
        .tree()
        .create_folder(mine.id.clone(), None, "users".into())
        .await
        .expect("a folder");
    let api = local
        .tree()
        .create_api(mine.id.clone(), Some(folder.item.id.clone()), "list".into())
        .await
        .expect("an API");
    local
        .history()
        .add(
            cyberapi_core::response::HttpResponse {
                api: api.item.id.clone(),
                collection: mine.id.clone(),
                status: Some(200),
                ..Default::default()
            },
            cyberapi_core::response::HISTORY_LIMIT,
        )
        .await
        .expect("a response");
    let dashboard = machine.dashboard(cx);
    assert!(dashboard.read_with(cx, |state, _| state.uploads(&mine.id)));
    let told: Rc<RefCell<Vec<String>>> = Rc::default();
    let heard = told.clone();
    cx.update(|cx| {
        cx.subscribe(&dashboard, move |_, event: &super::DashboardEvent, _| {
            heard.borrow_mut().push(format!("{event:?}"));
        })
        .detach();
    });

    dashboard.update(cx, |state, cx| state.upload(&mine.id, None, cx));
    cx.run_until_parked();
    assert!(
        told.borrow().iter().any(|event| event.starts_with("Uploaded")),
        "{told:?}"
    );
    let server = machine.bridge.server.storage();
    let theirs = server
        .tree()
        .load(mine.id.clone())
        .await
        .expect("on the server, by its id");
    assert_eq!(
        theirs.apis.iter().map(|api| api.id.clone()).collect::<Vec<_>>(),
        std::slice::from_ref(&api.item.id)
    );
    assert_eq!(theirs.folders[0].children, std::slice::from_ref(&api.item.id));
    let binding = machine.binding(&mine.id).expect("bound here");
    assert!(!binding.unsynced);
    assert_eq!(
        binding.base,
        Some(server.collections().get(mine.id.clone()).await.expect("get").revision)
    );
    assert!(
        !dashboard.read_with(cx, |state, _| state.uploads(&mine.id)),
        "a copy now"
    );
    let listed: Vec<String> = dashboard.read_with(cx, |state, _| {
        state.collections().iter().map(|found| found.name.clone()).collect()
    });
    assert_eq!(listed, ["scratch"], "listed once, as the server's");
    let kept = local
        .history()
        .list(mine.id.clone(), api.item.id.clone())
        .await
        .expect("history");
    assert_eq!(kept.len(), 1, "its history stays with its id");
}

/// A project made on the server while the list shows comes in on the next
/// beat, copied here, without leaving the page; at once when the reader
/// asks. Out of reach, the list does not ask.
#[gpui_kit::test]
async fn the_list_hears_of_new_server_projects(cx: &mut TestAppContext) {
    let machine = Machine::signed_in(cx);
    machine.on_server("shop").await;
    let dashboard = machine.dashboard(cx);
    let names = |cx: &mut TestAppContext| {
        let mut names: Vec<String> = dashboard.read_with(cx, |state, _| {
            state.collections().iter().map(|found| found.name.clone()).collect()
        });
        names.sort();
        names
    };
    assert_eq!(names(cx), ["shop"]);
    assert!(dashboard.read_with(cx, |state, _| state.hears_server()));

    let orders = machine.on_server("orders").await;
    cx.run_until_parked();
    assert_eq!(names(cx), ["shop"], "not before the beat");
    let beat = crate::pacing::SERVER_POLL.expect("the desktop polls");
    cx.executor().advance_clock(beat);
    cx.run_until_parked();
    assert_eq!(names(cx), ["orders", "shop"]);
    assert!(machine.binding(&orders.id).is_some(), "copied here");

    machine.on_server("users").await;
    dashboard.update(cx, |state, cx| state.refresh(cx));
    cx.run_until_parked();
    assert_eq!(names(cx), ["orders", "shop", "users"]);

    // Out of reach: no beat asks; the server state tries on its own.
    machine.bridge.online.store(false, Ordering::SeqCst);
    machine
        .server
        .update(cx, |server, cx| server.heard(Some("refused"), cx));
    cx.run_until_parked();
    let calls = machine.bridge.calls.load(Ordering::SeqCst);
    dashboard.update(cx, |state, cx| state.refresh(cx));
    cx.run_until_parked();
    assert!(!dashboard.read_with(cx, |state, _| state.hears_server()));
    assert_eq!(machine.bridge.calls.load(Ordering::SeqCst), calls, "not asked");
}

#[gpui_kit::test]
async fn the_accounts_server_projects_are_copied_and_synced(cx: &mut TestAppContext) {
    let machine = Machine::signed_in(cx);
    let theirs = machine.on_server("orders").await;
    let mine = machine
        .local
        .storage()
        .collections()
        .create(NewCollection {
            name: "scratch".into(),
            ..Default::default()
        })
        .await
        .expect("a project of this machine's");

    // Listed beside this machine's own, and copied here level with it.
    let dashboard = machine.dashboard(cx);
    assert_eq!(shown(&dashboard, cx), ["scratch", "orders"]);
    let binding = machine.binding(&theirs.id).expect("a copy");
    assert_eq!((binding.base, binding.unsynced), (Some(theirs.revision), false));
    assert_eq!(machine.binding(&mine.id), None, "this machine's own is no copy");

    // Edits go to the copy here, not to the server.
    let (workspace, told) = machine.open(theirs.clone(), cx);
    workspace.update(cx, |state, cx| state.create_api(None, "login".into(), cx));
    cx.run_until_parked();
    assert_eq!(api_names(&machine.local.storage(), &theirs.id), ["login"]);
    assert!(api_names(&machine.bridge.server.storage(), &theirs.id).is_empty());
    assert!(machine.binding(&theirs.id).expect("a copy").unsynced);
    assert!(told.borrow().iter().any(|event| event == "FirstChange"));

    // Sent from here, its history is this machine's.
    let api = workspace.read_with(cx, |state, _| state.api().cloned().expect("an editor"));
    api.update(cx, |api, cx| {
        api.set_uri("http://api.test/login".into(), cx);
        api.send_or_cancel(cyberapi_core::template::Answers::default(), cx);
    });
    cx.run_until_parked();
    let login = api.read_with(cx, |api, _| api.api().clone());
    let history = pollster::block_on(machine.local.storage().history().list(theirs.id.clone(), login));
    assert_eq!(history.expect("kept here").len(), 1);

    // Synced: the server has it, and the copy is level again.
    workspace.update(cx, |state, cx| state.sync(false, cx));
    cx.run_until_parked();
    assert_eq!(api_names(&machine.bridge.server.storage(), &theirs.id), ["login"]);
    let binding = machine.binding(&theirs.id).expect("a copy");
    assert!(!binding.unsynced);
    let revision = pollster::block_on(machine.bridge.server.storage().collections().get(theirs.id.clone()));
    assert_eq!(binding.base, Some(revision.expect("on the server").revision));
}

/// A bridge that does not answer holds a kept copy shut only a moment: it
/// opens as it does offline, and the poll catches up once the bridge
/// answers.
#[gpui_kit::test]
async fn a_silent_bridge_holds_a_kept_copy_shut_only_a_moment(cx: &mut TestAppContext) {
    let machine = Machine::signed_in(cx);
    let theirs = machine.on_server("orders").await;
    machine.dashboard(cx);

    machine.bridge.silent.store(true, Ordering::SeqCst);
    let (workspace, told) = machine.open(theirs.clone(), cx);
    let not_pulled = |told: &Rc<RefCell<Vec<String>>>| told.borrow().iter().any(|event| event.starts_with("NotPulled"));
    assert!(!not_pulled(&told), "waiting for the bridge");
    let wait = crate::pacing::COPY_OPEN_WAIT.expect("the desktop waits a while");
    cx.executor().advance_clock(wait);
    cx.run_until_parked();
    assert!(not_pulled(&told), "opened without it");
    workspace.update(cx, |state, cx| state.create_api(None, "meanwhile".into(), cx));
    cx.run_until_parked();
    assert_eq!(api_names(&machine.local.storage(), &theirs.id), ["meanwhile"]);
}

#[gpui_kit::test]
async fn offline_the_copy_is_still_worked_on(cx: &mut TestAppContext) {
    let machine = Machine::signed_in(cx);
    let theirs = machine.on_server("orders").await;
    machine.dashboard(cx);

    machine.bridge.online.store(false, Ordering::SeqCst);
    let (workspace, told) = machine.open(theirs.clone(), cx);
    assert!(told.borrow().iter().any(|event| event.starts_with("NotPulled")));
    workspace.update(cx, |state, cx| state.create_api(None, "offline".into(), cx));
    cx.run_until_parked();
    assert_eq!(api_names(&machine.local.storage(), &theirs.id), ["offline"]);
    assert!(workspace.read_with(cx, |state, _| state.unsynced()));

    // Listed as kept while the server cannot be asked.
    let dashboard = machine.dashboard(cx);
    assert_eq!(shown(&dashboard, cx), ["orders"]);
    assert_eq!(
        dashboard.read_with(cx, |state, _| state.unsynced(&theirs.id)),
        Some(false)
    );
}

/// A bridge out of reach is said so where the sync button is — in the
/// project, on its card — and asked again until it answers.
#[gpui_kit::test]
async fn an_unreachable_bridge_is_said_so_and_asked_again(cx: &mut TestAppContext) {
    let machine = Machine::signed_in(cx);
    let theirs = machine.on_server("orders").await;
    machine.dashboard(cx);

    machine.bridge.online.store(false, Ordering::SeqCst);
    let (workspace, _) = machine.open(theirs.clone(), cx);
    assert!(workspace.read_with(cx, |state, _| state.unreachable().is_some()));
    // As at a start without the network.
    machine.server.update(cx, |state, cx| state.check(cx));
    cx.run_until_parked();
    let dashboard = machine.dashboard(cx);
    let on_card = |cx: &mut TestAppContext| dashboard.read_with(cx, |state, cx| state.unreachable(&theirs.id, cx));
    assert!(on_card(cx).is_some());

    // The network back: the next beat finds the server, and says nothing.
    machine.bridge.online.store(true, Ordering::SeqCst);
    let beat = crate::pacing::SERVER_POLL.expect("the desktop polls a copy's server");
    cx.executor().advance_clock(beat);
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |state, _| state.unreachable().is_none()));
    assert!(
        machine
            .server
            .read_with(cx, |state, _| matches!(state.status(), ServerStatus::SignedIn(_)))
    );
    assert!(on_card(cx).is_none());
}

/// A bridge that stays out of reach is asked again ten seconds after,
/// then twice as long after each failure; once it answers, the waits start
/// over.
#[gpui_kit::test]
async fn a_bridge_out_of_reach_is_asked_less_and_less_often(cx: &mut TestAppContext) {
    use std::time::Duration;
    let machine = Machine::signed_in(cx);
    machine.bridge.online.store(false, Ordering::SeqCst);
    machine.server.update(cx, |state, cx| state.check(cx));
    cx.run_until_parked();
    let calls = || machine.bridge.calls.load(Ordering::SeqCst);
    let mut asked = vec![];
    let mut before = calls();
    // Ten seconds at a time, up to 70: asked at 10, 30 and 70.
    for _ in 0..7 {
        cx.executor().advance_clock(Duration::from_secs(10));
        cx.run_until_parked();
        asked.push(calls() - before);
        before = calls();
    }
    assert_eq!(asked, [1, 0, 1, 0, 0, 0, 1]);

    // Back: the next ask finds it, and a later failure waits ten seconds again.
    machine.bridge.online.store(true, Ordering::SeqCst);
    cx.executor().advance_clock(Duration::from_secs(80));
    cx.run_until_parked();
    assert!(
        machine
            .server
            .read_with(cx, |state, _| matches!(state.status(), ServerStatus::SignedIn(_)))
    );
    machine.bridge.online.store(false, Ordering::SeqCst);
    machine.server.update(cx, |state, cx| state.check(cx));
    cx.run_until_parked();
    let before = calls();
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    assert_eq!(calls() - before, 1);
}

/// An open server project's poll waits as long between failures, and
/// goes back to its beat once the server answers.
#[gpui_kit::test]
async fn an_open_projects_poll_backs_off_while_its_server_is_out_of_reach(cx: &mut TestAppContext) {
    use std::time::Duration;
    let machine = Machine::signed_in(cx);
    let theirs = machine.on_server("orders").await;
    machine.dashboard(cx);
    machine.bridge.online.store(false, Ordering::SeqCst);
    let (_workspace, _) = machine.open(theirs.clone(), cx);
    let calls = || machine.bridge.calls.load(Ordering::SeqCst);
    let mut asked = vec![];
    let mut before = calls();
    for _ in 0..7 {
        cx.executor().advance_clock(Duration::from_secs(10));
        cx.run_until_parked();
        asked.push(calls() - before);
        before = calls();
    }
    assert_eq!(
        asked,
        [1, 0, 1, 0, 0, 0, 1],
        "10 s, then 20, then 40 after the failed opening"
    );

    machine.bridge.online.store(true, Ordering::SeqCst);
    cx.executor().advance_clock(Duration::from_secs(80));
    cx.run_until_parked();
    let beat = crate::pacing::SERVER_POLL.expect("the desktop polls a copy's server");
    let before = calls();
    cx.executor().advance_clock(beat);
    cx.run_until_parked();
    assert_eq!(calls() - before, 1, "back to its beat");
}

#[gpui_kit::test]
async fn this_machines_projects_ask_the_server_nothing(cx: &mut TestAppContext) {
    let machine = Machine::signed_in(cx);
    let mine = machine
        .local
        .storage()
        .collections()
        .create(NewCollection {
            name: "scratch".into(),
            ..Default::default()
        })
        .await
        .expect("a project of this machine's");
    machine.dashboard(cx);
    let before = machine.bridge.calls.load(Ordering::SeqCst);
    let workspace = cx.new(|cx| WorkspaceState::new(machine.sender(), mine.clone(), cx));
    cx.run_until_parked();
    workspace.update(cx, |state, cx| state.create_api(None, "local".into(), cx));
    cx.executor().advance_clock(std::time::Duration::from_secs(60));
    cx.run_until_parked();
    assert_eq!(machine.bridge.calls.load(Ordering::SeqCst), before, "not one request");
    assert_eq!(api_names(&machine.local.storage(), &mine.id), ["local"]);
}

#[gpui_kit::test]
async fn signed_out_the_copies_are_not_listed(cx: &mut TestAppContext) {
    let machine = Machine::signed_in(cx);
    let theirs = machine.on_server("orders").await;
    let dashboard = machine.dashboard(cx);
    assert_eq!(shown(&dashboard, cx), ["orders"]);

    machine.server.update(cx, |server, cx| server.sign_out(cx));
    cx.run_until_parked();
    dashboard.update(cx, |state, cx| state.server_changed(cx));
    cx.run_until_parked();
    assert!(shown(&dashboard, cx).is_empty());
    assert!(machine.binding(&theirs.id).is_some(), "the copy stays here");
}

#[gpui_kit::test]
async fn a_level_copy_follows_the_server_and_an_unsynced_one_stays(cx: &mut TestAppContext) {
    let machine = Machine::signed_in(cx);
    let (level, edited) = (machine.on_server("level").await, machine.on_server("edited").await);
    let dashboard = machine.dashboard(cx);

    // Changes of this reader's to one of them, here.
    let (workspace, _) = machine.open(edited.clone(), cx);
    workspace.update(cx, |state, cx| state.create_api(None, "mine".into(), cx));
    cx.run_until_parked();
    drop(workspace);

    // Someone else changes both on the server.
    for project in [&level, &edited] {
        machine
            .bridge
            .server
            .storage()
            .tree()
            .create_api(project.id.clone(), None, "theirs".into())
            .await
            .expect("their change");
    }
    dashboard.update(cx, |state, cx| state.reload(cx));
    cx.run_until_parked();
    assert_eq!(api_names(&machine.local.storage(), &level.id), ["theirs"], "pulled");
    assert_eq!(api_names(&machine.local.storage(), &edited.id), ["mine"], "kept");
    assert_eq!(
        dashboard.read_with(cx, |state, _| state.unsynced(&edited.id)),
        Some(true)
    );
    assert_eq!(dashboard.read_with(cx, |state, _| state.unsynced(&level.id)), None);
}

/// The project open when the app last left reopens once it is known who is
/// signed in and which projects are copies — a copy as one, and another
/// account's copy not at all.
#[gpui_kit::test]
async fn the_last_copy_reopens_once_the_server_is_known(cx: &mut TestAppContext) {
    use crate::Extras;
    use crate::states::{AppStore, Route};
    use cyberapi_core::prefs::AppPrefs;

    let machine = Machine::signed_in(cx);
    let theirs = machine.on_server("orders").await;
    machine.dashboard(cx);
    let (local, bridge) = (machine.local.clone(), machine.bridge.clone());
    let state = cx.update(|cx| {
        gpui_kit::init(cx);
        let extras = Extras {
            copies: Some(Arc::new(local.clone())),
            ..Default::default()
        };
        let prefs = AppPrefs {
            last_collection: Some(theirs.id.clone()),
            ..Default::default()
        };
        AppStore::init(local.storage(), bridge, prefs, extras, cx);
        AppStore::global(cx).state().clone()
    });
    cx.run_until_parked();
    match state.read_with(cx, |state, _| state.route().clone()) {
        Route::Workspace(collection) => assert_eq!(collection.id, theirs.id),
        other => panic!("expected the copy open, got {other:?}"),
    }
    assert_eq!(
        state.read_with(cx, |state, _| state.me().map(|me| me.account.name.clone())),
        Some("alice".to_string()),
        "who is signed in, as the bridge says"
    );

    // Signed out, the copy is no longer the reader's to have open.
    let server = cx.update(|cx| AppStore::global(cx).server().cloned().expect("the desktop's server"));
    server.update(cx, |server, cx| server.sign_out(cx));
    cx.run_until_parked();
    assert_eq!(state.read_with(cx, |state, _| state.route().clone()), Route::Dashboard);
    assert_eq!(state.read_with(cx, |state, _| state.me().cloned()), None);
}

/// G4's versions, as a test gives one: the project as it was, an API
/// renamed `old`.
struct OneVersion(cyberapi_core::sync::ProjectConfig);

impl cyberapi_store::VersionStore for OneVersion {
    fn versions(&self, _: CollectionId) -> StoreFuture<Vec<cyberapi_core::sync::ProjectVersion>> {
        let version = cyberapi_core::sync::ProjectVersion {
            id: "v1".into(),
            apis: 1,
            ..Default::default()
        };
        Box::pin(async move { Ok(vec![version]) })
    }
    fn version(&self, _: CollectionId, _: String) -> StoreFuture<cyberapi_core::sync::ProjectConfig> {
        let config = self.0.clone();
        Box::pin(async move { Ok(config) })
    }
}

/// G4: a version put back goes to the server, and the copy takes it; not
/// over unsynced changes.
#[gpui_kit::test]
async fn a_version_put_back_reaches_the_server_and_the_copy(cx: &mut TestAppContext) {
    use crate::Extras;
    use crate::states::AppStore;
    let machine = Machine::signed_in(cx);
    let theirs = machine.on_server("orders").await;
    machine.dashboard(cx);
    let (workspace, _) = machine.open(theirs.clone(), cx);
    workspace.update(cx, |state, cx| state.create_api(None, "login".into(), cx));
    cx.run_until_parked();
    workspace.update(cx, |state, cx| state.sync(false, cx));
    cx.run_until_parked();
    let server = machine.bridge.server.storage();
    assert_eq!(api_names(&server, &theirs.id), ["login"]);
    let mut old = pollster::block_on(server.tree().config(theirs.id.clone()))
        .expect("the server's")
        .config;
    old.apis[0].name = "old".into();
    let (local, bridge) = (machine.local.clone(), machine.bridge.clone());
    cx.update(|cx| {
        gpui_kit::init(cx);
        let extras = Extras {
            copies: Some(Arc::new(local.clone())),
            versions: Some(Arc::new(OneVersion(old))),
            ..Default::default()
        };
        AppStore::init(local.storage(), bridge, Default::default(), extras, cx);
    });
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |state, cx| state.keeps_versions(cx)));
    workspace.update(cx, |state, cx| state.load_versions(cx));
    cx.run_until_parked();
    assert_eq!(
        workspace.read_with(cx, |state, _| state
            .versions()
            .and_then(|read| read.as_ref().ok())
            .map(Vec::len)),
        Some(1)
    );
    // G8: the version compared with the project as the server has it now.
    let compared = workspace
        .read_with(cx, |state, cx| state.compared_versions("v1".into(), None, cx))
        .expect("versions to compare");
    let (was, now) = pollster::block_on(compared).expect("both read");
    let changes = cyberapi_core::versions::changes(&was, &now);
    let renamed: Vec<(&str, &cyberapi_core::versions::Change)> = changes
        .items
        .iter()
        .map(|item| (item.name.as_str(), &item.change))
        .collect();
    assert_eq!(
        renamed,
        [(
            "login",
            &cyberapi_core::versions::Change::Changed {
                renamed_from: Some("old".into()),
                moved: false,
                edited: false,
            }
        )]
    );
    // Not over a change the server has not had.
    workspace.update(cx, |state, cx| state.create_api(None, "draft".into(), cx));
    cx.run_until_parked();
    workspace.update(cx, |state, cx| state.restore_version("v1".into(), cx));
    cx.run_until_parked();
    assert_eq!(api_names(&server, &theirs.id), ["login"], "nothing put back");
    workspace.update(cx, |state, cx| state.take_server(cx));
    cx.run_until_parked();
    workspace.update(cx, |state, cx| state.restore_version("v1".into(), cx));
    cx.run_until_parked();
    assert_eq!(api_names(&server, &theirs.id), ["old"], "put back on the server");
    assert_eq!(
        api_names(&machine.local.storage(), &theirs.id),
        ["old"],
        "and in the copy"
    );
}

/// Server-sync §3.4 on the desktop: the reader's own items stay in the copy
/// when the project list syncs it, and when it pulls it again.
#[gpui_kit::test]
async fn the_readers_own_items_stay_in_the_copy(cx: &mut TestAppContext) {
    let machine = Machine::signed_in(cx);
    let theirs = machine.on_server("orders").await;
    let dashboard = machine.dashboard(cx);
    let (workspace, _) = machine.open(theirs.clone(), cx);
    workspace.update(cx, |state, cx| state.create_api(None, "scratch".into(), cx));
    cx.run_until_parked();
    let scratch = workspace.read_with(cx, |state, _| state.selected().cloned().expect("made and opened"));
    workspace.update(cx, |state, cx| state.set_local(&scratch, true, cx));
    cx.run_until_parked();
    assert!(!workspace.read_with(cx, |state, _| state.unsynced()));
    workspace.update(cx, |state, cx| state.create_api(None, "shared".into(), cx));
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |state, _| state.unsynced()));
    drop(workspace);

    // Synced from the project list: the server has the shared one alone.
    dashboard.update(cx, |state, cx| state.sync(&theirs.id, false, cx));
    cx.run_until_parked();
    assert_eq!(api_names(&machine.bridge.server.storage(), &theirs.id), ["shared"]);
    assert!(!machine.binding(&theirs.id).expect("a copy").unsynced);

    // Someone else changes it; the list pulls it again, the reader's kept.
    machine
        .bridge
        .server
        .storage()
        .tree()
        .create_api(theirs.id.clone(), None, "theirs".into())
        .await
        .expect("their change");
    dashboard.update(cx, |state, cx| state.reload(cx));
    cx.run_until_parked();
    assert_eq!(
        api_names(&machine.local.storage(), &theirs.id),
        ["scratch", "shared", "theirs"]
    );

    // Opened again, it is still theirs alone, and nothing is unsynced.
    let (again, _) = machine.open(theirs.clone(), cx);
    again.read_with(cx, |state, _| {
        assert!(state.local_members().contains(&scratch));
        assert!(!state.unsynced());
    });
}

/// F5: an API of a project of this machine's copied into the account's
/// server project goes into its copy, which is then unsynced, and the
/// variables it reads that are not there are told; moved, it is gone here.
#[gpui_kit::test]
async fn an_api_goes_into_another_project(cx: &mut TestAppContext) {
    use crate::Extras;
    use crate::states::AppStore;
    use cyberapi_core::model::HttpRequest;
    let machine = Machine::signed_in(cx);
    let theirs = machine.on_server("orders").await;
    machine.dashboard(cx);
    let (local, bridge) = (machine.local.clone(), machine.bridge.clone());
    cx.update(|cx| {
        gpui_kit::init(cx);
        let extras = Extras {
            copies: Some(Arc::new(local.clone())),
            ..Default::default()
        };
        AppStore::init(local.storage(), bridge, Default::default(), extras, cx);
    });
    cx.run_until_parked();
    let storage = machine.local.storage();
    let mine = storage
        .collections()
        .create(NewCollection {
            name: "mine".into(),
            ..Default::default()
        })
        .await
        .expect("a project of this machine's");
    let ping = storage
        .tree()
        .create_api(mine.id.clone(), None, "ping".into())
        .await
        .expect("an API")
        .item;
    let request = HttpRequest {
        uri: "{{HOST}}/ping".into(),
        ..Default::default()
    };
    storage
        .tree()
        .save_request(mine.id.clone(), ping.id.clone(), request)
        .await
        .expect("its request");
    let workspace = cx.new(|cx| WorkspaceState::new(machine.sender(), mine.clone(), cx));
    let told: Rc<RefCell<Vec<WorkspaceEvent>>> = Rc::default();
    let heard = told.clone();
    cx.update(|cx| {
        cx.subscribe(&workspace, move |_, event: &WorkspaceEvent, _| {
            heard.borrow_mut().push(event.clone());
        })
        .detach();
    });
    cx.run_until_parked();
    let bound = machine.binding(&theirs.id).expect("bound");
    assert!(!bound.unsynced);
    // BUG-23: a sync in its workspace moves the copy's base on, and the
    // server state is not told.
    let synced = cyberapi_core::sync::CopyBinding {
        base: Some(bound.base.unwrap_or_default() + 5),
        ..bound
    };
    pollster::block_on(machine.local.bind(synced.clone())).expect("synced");

    workspace.update(cx, |state, cx| {
        state.transfer(ping.id.clone(), theirs.clone(), None, false, cx)
    });
    cx.run_until_parked();
    assert_eq!(api_names(&storage, &theirs.id), ["ping"], "in the copy");
    assert_eq!(api_names(&storage, &mine.id), ["ping"], "and still here");
    assert_eq!(
        machine.binding(&theirs.id),
        Some(cyberapi_core::sync::CopyBinding {
            unsynced: true,
            ..synced
        }),
        "unsynced, over the base it was synced to"
    );
    assert!(
        told.borrow().iter().any(|event| matches!(
            event,
            WorkspaceEvent::Transferred { moved: false, missing, .. } if missing == &["HOST".to_string()]
        )),
        "{:?}",
        told.borrow()
    );

    workspace.update(cx, |state, cx| {
        state.transfer(ping.id.clone(), theirs.clone(), None, true, cx)
    });
    cx.run_until_parked();
    assert_eq!(api_names(&storage, &theirs.id), ["ping", "ping"]);
    assert!(api_names(&storage, &mine.id).is_empty(), "moved");
}

#[gpui_kit::test]
async fn desktop_copy_three_way_merge_persists_base_and_retries_stale_conflict(cx: &mut TestAppContext) {
    use cyberapi_core::merge::ConflictChoice;
    use cyberapi_core::model::HttpMethod;

    let machine = Machine::signed_in(cx);
    let shop = machine.on_server("shop").await;
    let server_storage = machine.bridge.server.storage();
    let local_storage = machine.local.storage();
    let server_tree = server_storage.tree();
    let local_tree = local_storage.tree();
    let a1 = server_tree
        .create_api(shop.id.clone(), None, "a1".into())
        .await
        .expect("a1")
        .item;
    let a2 = server_tree
        .create_api(shop.id.clone(), None, "a2".into())
        .await
        .expect("a2")
        .item;
    let shop = machine
        .bridge
        .server
        .storage()
        .collections()
        .get(shop.id.clone())
        .await
        .expect("shop");

    // Dashboard pulls the copy and persists base_config at rev 1.
    let _dashboard = machine.dashboard(cx);
    let base_before = machine.local.base_config(shop.id.clone()).await.expect("base_config");
    assert!(base_before.is_some(), "pulled desktop copy keeps base_config");

    let (workspace, _) = machine.open(shop.clone(), cx);
    let conflicts: Rc<RefCell<Vec<crate::states::PreparedMerge>>> = Rc::default();
    let seen = conflicts.clone();
    cx.update(|cx| {
        cx.subscribe(&workspace, move |_, event: &WorkspaceEvent, _| {
            if let WorkspaceEvent::MergeConflict(prepared) = event {
                seen.borrow_mut().push((**prepared).clone());
            }
        })
        .detach();
    });

    // Disjoint edit: local updates a1 -> POST, server updates a2 -> DELETE.
    let mut a1_req = local_tree
        .api(shop.id.clone(), a1.id.clone())
        .await
        .expect("a1")
        .request;
    a1_req.method = HttpMethod::Post;
    workspace.update(cx, |state, cx| {
        let mut req = a1_req.clone();
        req.uri = "https://mine.test/v1".into();
        let storage = state.storage().clone();
        let col_id = shop.id.clone();
        let api_id = a1.id.clone();
        cx.spawn(async move |_, _| {
            let _ = storage.tree().save_request(col_id, api_id, req).await;
        })
        .detach();
    });
    cx.run_until_parked();

    let mut a2_req = server_tree
        .api(shop.id.clone(), a2.id.clone())
        .await
        .expect("a2")
        .request;
    a2_req.method = HttpMethod::Delete;
    server_tree
        .save_request(shop.id.clone(), a2.id.clone(), a2_req)
        .await
        .expect("server a2");

    workspace.update(cx, |state, cx| state.sync(false, cx));
    cx.run_until_parked();
    assert!(conflicts.borrow().is_empty(), "disjoint edits auto-merged");
    assert_eq!(
        server_tree
            .api(shop.id.clone(), a1.id.clone())
            .await
            .expect("a1")
            .request
            .method,
        HttpMethod::Post
    );
    assert_eq!(
        server_tree
            .api(shop.id.clone(), a2.id.clone())
            .await
            .expect("a2")
            .request
            .method,
        HttpMethod::Delete
    );
    let base_mid = machine
        .local
        .base_config(shop.id.clone())
        .await
        .expect("base")
        .expect("present");
    assert_eq!(
        base_mid.apis.iter().find(|a| a.id == a2.id).expect("a2").request.method,
        HttpMethod::Delete,
        "base_config updated after auto-merge"
    );

    // Conflicting edit on a1 + concurrent Stale advance on a2 before applying resolution.
    workspace.update(cx, |state, cx| {
        let mut req = a1_req.clone();
        req.method = HttpMethod::Put;
        let storage = state.storage().clone();
        let col_id = shop.id.clone();
        let api_id = a1.id.clone();
        cx.spawn(async move |_, _| {
            let _ = storage.tree().save_request(col_id, api_id, req).await;
        })
        .detach();
    });
    cx.run_until_parked();

    let mut s_a1 = server_tree
        .api(shop.id.clone(), a1.id.clone())
        .await
        .expect("a1")
        .request;
    s_a1.method = HttpMethod::Patch;
    server_tree
        .save_request(shop.id.clone(), a1.id.clone(), s_a1)
        .await
        .expect("server patch");

    workspace.update(cx, |state, cx| state.sync(false, cx));
    cx.run_until_parked();
    let prepared = conflicts.borrow_mut().pop().expect("a1 conflict emitted");
    assert_eq!(prepared.outcome.conflicts.len(), 1);

    // Simulate a 3rd client moving a2 -> HEAD while the dialog was open (`theirs_rev` becomes stale).
    let mut s_a2 = server_tree
        .api(shop.id.clone(), a2.id.clone())
        .await
        .expect("a2")
        .request;
    s_a2.method = HttpMethod::Head;
    server_tree
        .save_request(shop.id.clone(), a2.id.clone(), s_a2)
        .await
        .expect("server head");

    let resolved = prepared
        .outcome
        .apply(&[Some(ConflictChoice::Theirs)])
        .expect("resolved");
    workspace.update(cx, |state, cx| {
        state.apply_merge(resolved, prepared.theirs, prepared.theirs_rev, prepared.local_count, cx);
    });
    cx.run_until_parked();
    assert!(
        conflicts.borrow().is_empty(),
        "unrelated concurrent a2 change re-merged cleanly"
    );
    assert_eq!(
        server_tree
            .api(shop.id.clone(), a1.id.clone())
            .await
            .expect("a1")
            .request
            .method,
        HttpMethod::Patch
    );
    assert_eq!(
        server_tree
            .api(shop.id.clone(), a2.id.clone())
            .await
            .expect("a2")
            .request
            .method,
        HttpMethod::Head,
        "concurrent HEAD edit never overwritten by stale blind push"
    );
    assert!(!machine.binding(&shop.id).expect("bound").unsynced);
}
