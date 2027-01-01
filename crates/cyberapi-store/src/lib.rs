//! The storage seam (L1 in `docs/architecture.md` §4): the traits every
//! backend implements, so the layers above never know which one they hold.
//!
//! | Backend | Where |
//! |---|---|
//! | `TursoStore` (`cyberapi-store-turso`) | the desktop |
//! | `SqlStore` (`cyberapi-store-sql`) | the bridge, over PostgreSQL / MySQL |
//! | `BridgeStore` (`cyberapi-web`) | the browser, through the bridge |
//! | [`MemoryStore`] | tests; a page's working copy of a server project |
//!
//! The rules every backend keeps are written once, as the `conformance`
//! suite (feature `conformance`), and each backend's tests run it.
//!
//! Every method takes owned arguments and returns a `'static` future, so a
//! call can be handed to gpui's background executor as it is, and every
//! argument and answer can cross HTTP. Every change to a project's content
//! names the project, and a backend refuses an item, variable or folder of
//! another project as if it did not exist.

//! The traits and tests keep the rule unchanged.

#![forbid(unsafe_code)]

#[cfg(feature = "conformance")]
pub mod conformance;
mod error;
mod memory;
mod merge;
pub mod rules;

pub use merge::merge_changes;

pub use error::{Entity, Refusal, StoreError};
pub use memory::MemoryStore;

/// Generates a new ULID string for client-side ID regeneration (`B12`).
pub fn new_ulid() -> String {
    ulid::Ulid::generate().to_string()
}

use cyberapi_core::access::{CollectionRole, Grantee, TeamRole};
use cyberapi_core::backup::Backup;
use cyberapi_core::comments::{ApiComment, CommentMention, MentionAccount, NewComment};
use cyberapi_core::cookie::{Cookie, CookieScope};
use cyberapi_core::directory::{
    AccountInfo, Grant, Invite, IssuedMcpToken, McpToken, Me, Member, NewInvite, NewMcpToken, SessionInfo, Team,
    TeamPlace,
};
use cyberapi_core::import::ImportItem;
use cyberapi_core::model::{
    ApiSetting, Collection, Environment, Folder, FolderSettings, HttpRequest, ProjectSettings, Variable,
    VariableCategory,
};
use cyberapi_core::monitor::{ChannelInput, Monitor, MonitorInput, MonitorsSnapshot, NotificationChannel};
use cyberapi_core::oauth::KeptTokens;
use cyberapi_core::prefs::{AppPrefs, WorkspacePrefs};
use cyberapi_core::response::HttpResponse;
use cyberapi_core::reviews::{ChangeReview, ChangeReviewSummary, NewChangeReview};
use cyberapi_core::run_record::RunRecord;
use cyberapi_core::script::RuntimeValues;
use cyberapi_core::secrets::SecretValues;
use cyberapi_core::sync::{ConfigAt, CopyBinding, OutlineAt, ProjectChanges, ProjectConfig, ProjectVersion};
use cyberapi_core::tree::{Placement, Removal, TreeChange, TreeData};
use cyberapi_core::{AccountId, CollectionId, EnvironmentId, InviteId, ItemId, McpTokenId, TeamId, VariableId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// What every store method returns. Boxed, because the stores are used as
/// `Arc<dyn …>` — chosen at run time — and an `async fn` in a trait cannot be.
pub type StoreFuture<T> = Pin<Box<dyn Future<Output = Result<T, StoreError>> + Send + 'static>>;

/// The fields a new project is made from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewCollection {
    /// The id it is made with, rather than a new one: a desktop's own
    /// project uploaded to a server keeps its id there (G1), and so its
    /// history and the reader's state. One a project has already is
    /// [`StoreError::IdTaken`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<CollectionId>,
    pub name: String,
    pub description: String,
    /// The team it belongs to in the browser build; `None` is the reader's
    /// own space there, and the only choice on the desktop.
    pub owner: Option<TeamId>,
}

/// The fields of a project its readers may change.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionEdit {
    pub name: String,
    pub description: String,
}

/// What an import wrote (M10): every folder and API with its new id, in the
/// order written, and the lists that changed to place them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Imported {
    pub folders: Vec<Folder>,
    pub apis: Vec<ApiSetting>,
    pub change: TreeChange,
}

/// A new tree item, and where the store put it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Inserted<T> {
    pub item: T,
    /// The lists that changed to place it ([`TreeData::plan_insert`]), for the
    /// caller to apply to its copy.
    pub change: TreeChange,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewVariable {
    pub collection: CollectionId,
    pub category: VariableCategory,
    pub name: String,
    pub value: String,
    pub enabled: bool,
    /// The named environment it is in (#61); `None` is every one's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<EnvironmentId>,
}

/// The fields of a variable that change; its project and category do not.
/// Its environment may (#61): a variable moves between layers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VariableEdit {
    pub name: String,
    pub value: String,
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<EnvironmentId>,
}

/// Projects (M2).
pub trait CollectionStore: Send + Sync {
    /// The projects the reader can see, in store order; each carries the
    /// reader's role.
    fn list(&self) -> StoreFuture<Vec<Collection>>;
    fn get(&self, id: CollectionId) -> StoreFuture<Collection>;
    /// A blank name is refused (F2.2).
    fn create(&self, input: NewCollection) -> StoreFuture<Collection>;
    fn update(&self, id: CollectionId, edit: CollectionEdit) -> StoreFuture<Collection>;
    /// Removes the project and everything in it: folders, APIs, variables
    /// and the readers' workspace state (#5 — the old app kept the variables).
    fn delete(&self, id: CollectionId) -> StoreFuture<()>;
    /// How many APIs each project the reader can see holds, in its folders
    /// too, for the project list; a project with none is not there.
    fn api_counts(&self) -> StoreFuture<BTreeMap<CollectionId, usize>>;
}

/// A project's folders and APIs (M3, F4.1). Each change follows the plan
/// `cyberapi_core::tree` makes for it and moves the project's `updated_at`.
pub trait TreeStore: Send + Sync {
    fn load(&self, collection: CollectionId) -> StoreFuture<TreeData>;
    /// A folder at the end of `parent`, or first on the top level (F3.4).
    fn create_folder(
        &self,
        collection: CollectionId,
        parent: Option<ItemId>,
        name: String,
    ) -> StoreFuture<Inserted<Folder>>;
    /// An HTTP API with an empty request, placed like a folder (F3.4).
    fn create_api(
        &self,
        collection: CollectionId,
        parent: Option<ItemId>,
        name: String,
    ) -> StoreFuture<Inserted<ApiSetting>>;
    /// Renames a folder or an API (F3.5). A blank name is refused.
    fn rename(&self, collection: CollectionId, item: ItemId, name: String) -> StoreFuture<()>;
    /// Replaces an API's request (F4.11).
    fn save_request(&self, collection: CollectionId, api: ItemId, request: HttpRequest) -> StoreFuture<ApiSetting>;
    /// Replaces what a folder sets for the APIs in it (#66); answers the
    /// folder as it is now.
    fn set_folder_settings(
        &self,
        collection: CollectionId,
        folder: ItemId,
        settings: FolderSettings,
    ) -> StoreFuture<Folder>;
    /// Replaces what the project sets for its APIs (#66).
    fn set_project_settings(&self, collection: CollectionId, settings: ProjectSettings) -> StoreFuture<()>;
    /// Moves an item (F3.7); answers what changed.
    fn move_item(&self, collection: CollectionId, item: ItemId, to: Placement) -> StoreFuture<TreeChange>;
    /// Adds imported folders and APIs (F10.4) at the end of `parent`, or of
    /// the top level (#9); every one gets a new id (#7).
    fn import(&self, collection: CollectionId, parent: Option<ItemId>, items: Vec<ImportItem>)
    -> StoreFuture<Imported>;
    /// Deletes an item, and for a folder all it contains (F3.6), with the
    /// response history of every API that goes.
    fn delete(&self, collection: CollectionId, item: ItemId) -> StoreFuture<Removal>;
    /// The project's configuration, whole, and the revision it is at: what a
    /// copy of a server project pulls (`docs/server-sync.md` §3.1).
    fn config(&self, collection: CollectionId) -> StoreFuture<ConfigAt>;
    /// Puts `config` in place of the project's at once (server-sync §3.3).
    /// Its folders, APIs and variables keep the ids they bring — an id
    /// another project has is [`StoreError::IdTaken`] — and what the project
    /// has and `config` does not goes, with the history of the APIs that go;
    /// what stays keeps its history. Only when the project is still at
    /// revision `base`: otherwise nothing is written and the answer is
    /// [`StoreError::Stale`]. `None` replaces whatever it is at ("mine
    /// over the server's"). The revision moves on once; the answer is the
    /// new one. Editors and up; the name and description are the managers'
    /// to change, and stay as they are for anyone else.
    fn replace(&self, collection: CollectionId, config: ProjectConfig, base: Option<u64>) -> StoreFuture<u64>;
    /// The project's outline, and the revision it is at: folders, API heads
    /// (id, name, method, URI), variables, environments and settings. Request
    /// documents are not in it. One API's document is [`Self::api`].
    fn outline(&self, collection: CollectionId) -> StoreFuture<OutlineAt>;
    /// One API, whole. Not one of the project's: [`Entity::Api`] not found.
    fn api(&self, collection: CollectionId, api: ItemId) -> StoreFuture<ApiSetting>;
    /// Applies `changes` onto the project as it is now, whole, and then
    /// replaces it at that revision — so a history version is kept first, and
    /// an API the changes never name stays, body and all. Only when the
    /// project is still at revision `base`: otherwise nothing is written and
    /// the answer is [`StoreError::Stale`]. `None` applies onto whatever it
    /// is at now, and tries again when that moves while the merge is in
    /// flight. No changes answers the revision it is at and writes nothing.
    /// Editors and up, as [`Self::replace`] is.
    fn merge(&self, collection: CollectionId, changes: ProjectChanges, base: Option<u64>) -> StoreFuture<u64>;
}

/// G4: the versions a project had before each time it was replaced whole —
/// the newest `cyberapi_core::sync::KEPT_VERSIONS`, newest first. Only a
/// server keeps them (bridge's `SqlStore`); a version is put back with
/// [`TreeStore::replace`], which keeps the one it replaces too. A viewer
/// reads them.
pub trait VersionStore: Send + Sync {
    fn versions(&self, collection: CollectionId) -> StoreFuture<Vec<ProjectVersion>>;
    /// The project as it was in version `id`.
    fn version(&self, collection: CollectionId, id: String) -> StoreFuture<ProjectConfig>;
    /// G9: revisions of `collection` whose git mirror push has failed and
    /// not yet caught up, newest first. Empty when everything is pushed or
    /// git mirroring is off.
    fn mirror_unpushed(&self, collection: CollectionId) -> StoreFuture<Vec<u64>> {
        let _ = collection;
        Box::pin(async { Ok(Vec::new()) })
    }
}

/// The responses each API keeps (F7.9 – F7.11): the newest, newest first,
/// as many as the reader's setting says (D4,
/// `cyberapi_core::prefs::SendPrefs::history_size`). A reader's own, like
/// their prefs — in the browser build every account keeps its own — and
/// not a change to the project: it moves neither `updated_at` nor the
/// revision.
pub trait HistoryStore: Send + Sync {
    /// Keeps a response of `response.api` in `response.collection`, giving it
    /// an id and the time; the API's oldest beyond the newest `keep` go.
    fn add(&self, response: HttpResponse, keep: usize) -> StoreFuture<HttpResponse>;
    fn list(&self, collection: CollectionId, api: ItemId) -> StoreFuture<Vec<HttpResponse>>;
    /// PERF-9: [`Self::list`] as a list shows it (`HttpResponse::summary`:
    /// no bodies), newest first — what an opened API reads; the one shown
    /// is read whole with [`Self::get`]. A backend that answers from afar
    /// sends no bodies.
    fn summaries(&self, collection: CollectionId, api: ItemId) -> StoreFuture<Vec<HttpResponse>> {
        let list = self.list(collection, api);
        Box::pin(async move { Ok(list.await?.into_iter().map(HttpResponse::summary).collect()) })
    }
    /// PERF-9: one of the API's responses, whole. Not one of its:
    /// [`Entity::Response`] not found.
    fn get(&self, collection: CollectionId, api: ItemId, id: String) -> StoreFuture<HttpResponse> {
        let list = self.list(collection, api);
        Box::pin(async move {
            list.await?
                .into_iter()
                .find(|response| response.id == id)
                .ok_or(StoreError::NotFound {
                    what: Entity::Response,
                    id,
                })
        })
    }
    /// D4: the newest `limit` responses of any of the project's APIs, newest
    /// first, as a list shows them (`HttpResponse::summary`: no bodies).
    fn recent(&self, collection: CollectionId, limit: usize) -> StoreFuture<Vec<HttpResponse>>;
    /// The newest response of each of `apis` that has one, in no particular
    /// order; an id that is not one of the project's APIs is skipped. For the
    /// `get` template function (M6).
    fn latest(&self, collection: CollectionId, apis: Vec<ItemId>) -> StoreFuture<Vec<HttpResponse>>;
    fn clear(&self, collection: CollectionId, api: ItemId) -> StoreFuture<()>;
    /// Every response the reader keeps, of every project (F15.3).
    fn clear_all(&self) -> StoreFuture<()>;
}

/// Environment variables, custom variables and global request headers (M8).
pub trait VariableStore: Send + Sync {
    /// Sorted by name; equal names keep store order.
    fn list(&self, collection: CollectionId, category: VariableCategory) -> StoreFuture<Vec<Variable>>;
    fn create(&self, input: NewVariable) -> StoreFuture<Variable>;
    fn update(&self, collection: CollectionId, id: VariableId, edit: VariableEdit) -> StoreFuture<Variable>;
    /// Ids that are not the project's are ignored.
    fn delete(&self, collection: CollectionId, ids: Vec<VariableId>) -> StoreFuture<()>;
    /// The project's named environments (#61), in order. A variable's
    /// `environment` must be one of them.
    fn environments(&self, collection: CollectionId) -> StoreFuture<Vec<Environment>>;
    /// A new environment, last. A blank name is refused, and one the project
    /// has already ([`Refusal::EnvironmentNameTaken`]).
    fn create_environment(&self, collection: CollectionId, name: String) -> StoreFuture<Environment>;
    /// Renames an environment, by the same rules.
    fn rename_environment(&self, collection: CollectionId, id: EnvironmentId, name: String)
    -> StoreFuture<Environment>;
    /// Deletes an environment and the variables in it.
    fn delete_environment(&self, collection: CollectionId, id: EnvironmentId) -> StoreFuture<()>;
    /// Puts the environments in `order` (`environments::reordered`), and
    /// answers them so.
    fn reorder_environments(
        &self,
        collection: CollectionId,
        order: Vec<EnvironmentId>,
    ) -> StoreFuture<Vec<Environment>>;
}

/// What the reader keeps for themselves (4.6 / 4.7). A document never
/// written reads as its defaults.
pub trait PrefStore: Send + Sync {
    fn app(&self) -> StoreFuture<AppPrefs>;
    fn set_app(&self, prefs: AppPrefs) -> StoreFuture<()>;
    fn workspace(&self, collection: CollectionId) -> StoreFuture<WorkspacePrefs>;
    fn set_workspace(&self, collection: CollectionId, prefs: WorkspacePrefs) -> StoreFuture<()>;
    /// Forgets the reader's state of every project — pins, open folders,
    /// the selection, tabs (F15.3). The app's settings stay.
    fn clear_workspaces(&self) -> StoreFuture<()>;
    /// C4: the reader's OAuth tokens, kept as cookies are: never synced or
    /// backed up. None at first.
    fn oauth_tokens(&self) -> StoreFuture<KeptTokens>;
    /// Replaces them whole.
    fn set_oauth_tokens(&self, tokens: KeptTokens) -> StoreFuture<()>;
    /// D3: the reader's values of the project's secret variables, never in
    /// the project, its sync or a backup; they go with the project. None at
    /// first.
    fn secret_values(&self, collection: CollectionId) -> StoreFuture<SecretValues>;
    /// Replaces them whole.
    fn set_secret_values(&self, collection: CollectionId, values: SecretValues) -> StoreFuture<()>;
    /// A5 / ADR 0003: the reader's persisted session runtime variables for
    /// `collection` (written by extractions and scripts). Never synced or backed up.
    fn runtime_values(&self, collection: CollectionId) -> StoreFuture<RuntimeValues>;
    /// Replaces them whole.
    fn set_runtime_values(&self, collection: CollectionId, values: RuntimeValues) -> StoreFuture<()>;
}

/// The reader's cookies (M9 / R19): shared by default across projects, or
/// isolated per project via `CookieScope::Project`; in the browser build each
/// account has its own. A cookie is known by its domain, path and name.
pub trait CookieStore: Send + Sync {
    /// By name, then domain, then path (F9.4); expired ones included until
    /// something removes them.
    fn list(&self, scope: CookieScope) -> StoreFuture<Vec<Cookie>>;
    /// Keeps each cookie in place of the one with its key; an expired one
    /// removes that one instead (F9.2).
    fn put(&self, scope: CookieScope, cookies: Vec<Cookie>) -> StoreFuture<()>;
    /// F9.7. A cookie that is not kept is no error.
    fn delete(&self, scope: CookieScope, domain: String, path: String, name: String) -> StoreFuture<()>;
    fn clear(&self, scope: CookieScope) -> StoreFuture<()>;
}

/// Persisted manual runner and scheduled monitor execution records (A12 / G7).
pub trait RunRecordStore: Send + Sync {
    /// Appends `record`, keeping at most `keep` newest entries in its bucket
    /// (manual runs or a single monitor).
    fn add(&self, record: RunRecord, keep: usize) -> StoreFuture<RunRecord>;
    /// Lists summary records (with `steps` omitted) for `collection`, newest
    /// first. When `monitor` is `Some`, filters to that monitor's runs.
    fn summaries(&self, collection: CollectionId, monitor: Option<String>) -> StoreFuture<Vec<RunRecord>>;
    /// Returns one full [`RunRecord`] including all step details.
    fn get(&self, collection: CollectionId, id: String) -> StoreFuture<RunRecord>;
}

/// Every project at once (M13): the desktop's backup and restore. Not part
/// of [`Storage`] — the browser build has none — so the desktop holds it
/// beside.
pub trait BackupStore: Send + Sync {
    /// Every project, folder, API and variable, and the top-level orders,
    /// in store order.
    fn snapshot(&self) -> StoreFuture<Backup>;
    /// Replaces them all with `backup` at once: a restore that fails leaves
    /// everything as it was (#8). The responses kept for APIs go too.
    fn restore(&self, backup: Backup) -> StoreFuture<()>;
}

/// The desktop's copies of server projects (`docs/server-sync.md` §6):
/// which of its projects are whose server's, and keeping them as the server
/// has them. A copy is a project like any other in the other stores — sent
/// from, with its history and cookies here. Not part of [`Storage`]: only
/// the desktop keeps copies, beside its own projects.
pub trait ServerCopyStore: Send + Sync {
    /// Every copy's binding, of every account.
    fn copies(&self) -> StoreFuture<Vec<CopyBinding>>;
    /// In place of the project's binding, if it had one.
    fn bind(&self, binding: CopyBinding) -> StoreFuture<()>;
    /// The project is no copy any more; one that was not is no error.
    fn unbind(&self, collection: CollectionId) -> StoreFuture<()>;
    /// The server's `collection`, with `config` as all it has: made here,
    /// with the server's id, when it is not. As [`TreeStore::replace`]
    /// without a base: ids are kept, another project's are refused, and
    /// what stays keeps its history. The copy's revision is its own.
    fn keep_copy(&self, collection: Collection, config: ProjectConfig) -> StoreFuture<()>;
    /// Reads the syncable base configuration snapshot kept for `collection`,
    /// if one was stored when it was last level with the server.
    fn base_config(&self, collection: CollectionId) -> StoreFuture<Option<ProjectConfig>> {
        let _ = collection;
        Box::pin(async { Ok(None) })
    }
    /// Saves or clears the syncable base configuration snapshot for `collection`.
    fn set_base_config(&self, collection: CollectionId, config: Option<ProjectConfig>) -> StoreFuture<()> {
        let _ = (collection, config);
        Box::pin(async { Ok(()) })
    }
}

/// The order cookies are listed in (F9.4).
pub fn sort_cookies(cookies: &mut [Cookie]) {
    cookies.sort_by(|a, b| (&a.name, &a.domain, &a.path).cmp(&(&b.name, &b.domain, &b.path)));
}

/// What an administrator may change about an account.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountEdit {
    pub display_name: String,
    pub admin: bool,
    pub disabled: bool,
    #[serde(default)]
    pub demo: bool,
}

/// Accounts, teams and who has which project (`docs/architecture.md` §9.4):
/// the browser build's only — the bridge's `SqlStore` answers it, for the
/// signed-in reader, and the page's `BridgeStore` asks. Not in [`Storage`]:
/// the desktop has no accounts.
///
/// A team the reader is not in is "not found", as a project is; a change
/// the reader's place does not allow is [`StoreError::Refused`].
pub trait DirectoryStore: Send + Sync {
    fn me(&self) -> StoreFuture<Me>;
    /// Every account, by name: whom a team or a project can be given to.
    fn accounts(&self) -> StoreFuture<Vec<AccountInfo>>;
    /// A team, with the reader as its owner.
    fn create_team(&self, name: String) -> StoreFuture<Team>;
    /// Its owners and admins; not a personal space.
    fn rename_team(&self, team: TeamId, name: String) -> StoreFuture<()>;
    /// Its owners, once it owns no project.
    fn delete_team(&self, team: TeamId) -> StoreFuture<()>;
    /// The reader must be in it.
    fn members(&self, team: TeamId) -> StoreFuture<Vec<Member>>;
    /// Adds, changes or (`None`) removes a member: the team's owners and
    /// admins, though only an owner makes or touches an owner, and anyone
    /// may leave. The last owner stays.
    fn set_member(&self, team: TeamId, account: AccountId, role: Option<TeamRole>) -> StoreFuture<()>;
    /// The project's grants, for its managers.
    fn grants(&self, collection: CollectionId) -> StoreFuture<Vec<Grant>>;
    /// Gives the project to an account or a team, or (`None`) takes it back;
    /// its managers.
    fn set_grant(&self, collection: CollectionId, grantee: Grantee, role: Option<CollectionRole>) -> StoreFuture<()>;
    /// Moves the project to another team the reader is in; its managers.
    fn transfer(&self, collection: CollectionId, team: TeamId) -> StoreFuture<()>;
    /// The invitations the reader sent that can still be used
    /// (`docs/server-sync.md` §5), oldest first.
    fn invites(&self) -> StoreFuture<Vec<Invite>>;
    /// An invitation for one new account, used once within
    /// `cyberapi_core::directory::INVITE_DAYS`: to a team the reader may
    /// invite into (`invite_needs`), or — `None`, administrators only — to
    /// an account with only its own space. No one joins a personal space.
    fn create_invite(&self, place: Option<TeamPlace>) -> StoreFuture<NewInvite>;
    /// Its sender takes it back before it is used.
    fn revoke_invite(&self, id: InviteId) -> StoreFuture<()>;
    /// Administrators. Disabling signs the account out.
    fn update_account(&self, account: AccountId, edit: AccountEdit) -> StoreFuture<AccountInfo>;
    /// Administrators; signs the account out.
    fn reset_password(&self, account: AccountId, password: String) -> StoreFuture<()>;
    /// The reader's own, given the one it has now.
    fn change_password(&self, current: String, password: String) -> StoreFuture<()>;
    /// The reader's MCP tokens (an AI assistant's way in at the bridge's
    /// `/v1/mcp`) that still sign in, oldest first.
    fn mcp_tokens(&self) -> StoreFuture<Vec<McpToken>>;
    /// A new one for the reader; its secret is answered this once, and the
    /// store keeps only its hash.
    fn issue_mcp_token(&self, input: NewMcpToken) -> StoreFuture<IssuedMcpToken>;
    /// Revokes an MCP token.
    fn revoke_mcp_token(&self, id: McpTokenId) -> StoreFuture<()>;
    /// Active login sessions of the signed-in account, current session first.
    fn sessions(&self) -> StoreFuture<Vec<SessionInfo>>;
    /// Revokes one login session by its id; refuses [`Refusal::CannotRevokeCurrentSession`]
    /// if it is the caller's own current session.
    fn revoke_session(&self, id: String) -> StoreFuture<()>;
    /// Revokes all other active login sessions of the signed-in account,
    /// returning how many were revoked.
    fn revoke_other_sessions(&self) -> StoreFuture<u32>;
    /// Administrators: revokes every active login session of `account`,
    /// returning how many were revoked.
    fn revoke_account_sessions(&self, account: AccountId) -> StoreFuture<u32>;
}

/// Server-only scheduled monitors, encrypted credentials, and notification channels (G7).
pub trait MonitorStore: Send + Sync {
    fn load(&self, collection: CollectionId) -> StoreFuture<MonitorsSnapshot>;
    fn create(&self, collection: CollectionId, input: MonitorInput) -> StoreFuture<Monitor>;
    fn update(&self, collection: CollectionId, id: String, input: MonitorInput) -> StoreFuture<Monitor>;
    fn delete(&self, collection: CollectionId, id: String) -> StoreFuture<()>;
    fn trigger(&self, collection: CollectionId, id: String) -> StoreFuture<RunRecord>;
    fn create_channel(&self, collection: CollectionId, input: ChannelInput) -> StoreFuture<NotificationChannel>;
    fn update_channel(
        &self,
        collection: CollectionId,
        id: String,
        input: ChannelInput,
    ) -> StoreFuture<NotificationChannel>;
    fn delete_channel(&self, collection: CollectionId, id: String) -> StoreFuture<()>;
}

/// Server-only per-API comments and `@username` mentions (#11).
pub trait CommentStore: Send + Sync {
    fn list_comments(&self, collection: CollectionId, api: ItemId) -> StoreFuture<Vec<ApiComment>>;
    fn comment_counts(&self, collection: CollectionId) -> StoreFuture<BTreeMap<ItemId, u32>>;
    fn add_comment(&self, input: NewComment) -> StoreFuture<ApiComment>;
    fn delete_comment(&self, collection: CollectionId, comment_id: String) -> StoreFuture<()>;
    fn mentionable_accounts(&self, collection: CollectionId) -> StoreFuture<Vec<MentionAccount>>;
    fn unread_mentions(&self) -> StoreFuture<Vec<CommentMention>>;
    fn mark_mentions_read(&self, ids: Vec<String>) -> StoreFuture<()>;
}

/// Server-only lightweight change reviews for shared projects (Step 8).
pub trait ReviewStore: Send + Sync {
    fn list_reviews(&self, collection: CollectionId) -> StoreFuture<Vec<ChangeReviewSummary>>;
    fn get_review(&self, collection: CollectionId, id: String) -> StoreFuture<ChangeReview>;
    fn submit_review(&self, input: NewChangeReview) -> StoreFuture<ChangeReviewSummary>;
    fn approve_review(&self, collection: CollectionId, id: String, note: String) -> StoreFuture<u64>;
    fn reject_review(&self, collection: CollectionId, id: String, note: String) -> StoreFuture<ChangeReviewSummary>;
    fn withdraw_review(&self, collection: CollectionId, id: String) -> StoreFuture<ChangeReviewSummary>;
}

/// One backend's stores, as the layers above hold them.
#[derive(Clone)]
pub struct Storage {
    collections: Arc<dyn CollectionStore>,
    tree: Arc<dyn TreeStore>,
    variables: Arc<dyn VariableStore>,
    prefs: Arc<dyn PrefStore>,
    history: Arc<dyn HistoryStore>,
    cookies: Arc<dyn CookieStore>,
    runs: Arc<dyn RunRecordStore>,
}

impl Storage {
    pub fn new(
        collections: Arc<dyn CollectionStore>,
        tree: Arc<dyn TreeStore>,
        variables: Arc<dyn VariableStore>,
        prefs: Arc<dyn PrefStore>,
        history: Arc<dyn HistoryStore>,
        cookies: Arc<dyn CookieStore>,
        runs: Arc<dyn RunRecordStore>,
    ) -> Self {
        Self {
            collections,
            tree,
            variables,
            prefs,
            history,
            cookies,
            runs,
        }
    }

    /// Every store from one backend that implements them all.
    pub fn from_backend<B>(backend: Arc<B>) -> Self
    where
        B: CollectionStore
            + TreeStore
            + VariableStore
            + PrefStore
            + HistoryStore
            + CookieStore
            + RunRecordStore
            + 'static,
    {
        Self::new(
            backend.clone(),
            backend.clone(),
            backend.clone(),
            backend.clone(),
            backend.clone(),
            backend.clone(),
            backend,
        )
    }

    /// These stores with a project's tree, variables and history answered
    /// elsewhere: a page's working copy of a server project
    /// (`docs/server-sync.md` §4).
    pub fn with_project(
        &self,
        tree: Arc<dyn TreeStore>,
        variables: Arc<dyn VariableStore>,
        history: Arc<dyn HistoryStore>,
    ) -> Self {
        Self {
            tree,
            variables,
            history,
            ..self.clone()
        }
    }

    /// These stores with a project's tree and variables answered
    /// elsewhere: the desktop's copy of a server project, whose changes are
    /// marked unsynced as they land (`docs/server-sync.md` §6).
    pub fn with_content(&self, tree: Arc<dyn TreeStore>, variables: Arc<dyn VariableStore>) -> Self {
        Self {
            tree,
            variables,
            ..self.clone()
        }
    }

    pub fn collections(&self) -> &dyn CollectionStore {
        self.collections.as_ref()
    }

    pub fn tree(&self) -> &dyn TreeStore {
        self.tree.as_ref()
    }

    pub fn variables(&self) -> &dyn VariableStore {
        self.variables.as_ref()
    }

    pub fn prefs(&self) -> &dyn PrefStore {
        self.prefs.as_ref()
    }

    pub fn history(&self) -> &dyn HistoryStore {
        self.history.as_ref()
    }

    pub fn cookies(&self) -> &dyn CookieStore {
        self.cookies.as_ref()
    }

    pub fn runs(&self) -> &dyn RunRecordStore {
        self.runs.as_ref()
    }
}
