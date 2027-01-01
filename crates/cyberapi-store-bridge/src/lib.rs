//! The store over the bridge (`docs/architecture.md` §2.2, §4.1): one wire
//! protocol, both ends of it.
//!
//! Every Store trait method is one [`Call`]. The browser's [`BridgeStore`]
//! turns a method into a call and posts it to [`STORE_PATH`]; the bridge
//! turns the call back into the method with [`dispatch`], on the store scoped
//! to the signed-in account, and answers with a [`Reply`]. A store refusal
//! (not found, forbidden, …) is an answer like any other, sent as it was
//! made; HTTP's own statuses are left for the transport — 401 when nobody is
//! signed in.
//!
//! The protocol grows with the traits and with nothing else: a new method is
//! a new variant here, matched in [`dispatch`] and made in [`BridgeStore`].
//! The directory of accounts and teams (`DirectoryStore`) rides the same
//! way, its calls prefixed `directory`.
//!
//! Sending a request is the other half (`docs/architecture.md` §5, D5): the
//! page prepares it with the shared pipeline and [`BridgeHttpEngine`] posts
//! it to [`SEND_PATH`], where the bridge's engine sends it and answers with a
//! [`SendReply`]. A watched send (`HttpEngine::send_watched`) goes to
//! [`SEND_STREAM_PATH`] instead, whose answer comes as it goes: one
//! [`StreamReply`] a line — an event stream's head and pieces, then the
//! exchange. The page stops a stream by leaving: what came by then is the
//! exchange.

use cyberapi_core::access::{CollectionRole, Grantee, TeamRole};
use cyberapi_core::comments::NewComment;
use cyberapi_core::cookie::{Cookie, CookieScope};
use cyberapi_core::directory::{NewMcpToken, TeamPlace};
use cyberapi_core::import::ImportItem;
use cyberapi_core::model::{FolderSettings, HttpRequest, ProjectSettings, VariableCategory};
use cyberapi_core::monitor::{ChannelInput, MonitorInput};
use cyberapi_core::oauth::KeptTokens;
use cyberapi_core::prefs::{AppPrefs, WorkspacePrefs};
use cyberapi_core::response::{HISTORY_LIMIT, HISTORY_SIZES, HttpResponse, RECENT_LIMIT};
use cyberapi_core::reviews::NewChangeReview;
use cyberapi_core::run_record::{MANUAL_RUN_LIMIT, RunRecord};
use cyberapi_core::script::RuntimeValues;
use cyberapi_core::secrets::SecretValues;
use cyberapi_core::sync::{ProjectChanges, ProjectConfig};
use cyberapi_core::tree::Placement;
use cyberapi_core::{AccountId, CollectionId, EnvironmentId, InviteId, ItemId, McpTokenId, TeamId, VariableId};
use cyberapi_http::{Exchange, Progress, SendError};
use cyberapi_store::{
    AccountEdit, CollectionEdit, CommentStore, DirectoryStore, MonitorStore, NewCollection, NewVariable, ReviewStore,
    Storage, StoreError, VariableEdit, VersionStore,
};
use serde::{Deserialize, Serialize};

mod body;
mod cli_project;
mod client;
mod engine;
mod store_client;

pub use body::encoded_body;
pub use cli_project::{CLI_PROJECT_PATH, CliProjectRequest, CliProjectSnapshot};
pub use client::{
    BearerSession, EngineTransport, LOGIN_PATH, LOGOUT_PATH, LoginForm, OidcPoll, SignInError, bridge_address,
    oidc_enabled, oidc_poll, oidc_start, session_me, sign_in, sign_out,
};
pub use engine::{
    BridgeHttpEngine, ai_status, fetch_git_mirror_project, fetch_source_sync_status, git_mirror_status, run_self_check,
    send_presence, stream_ai,
};
pub use store_client::{BridgeStore, Response, Streamed, Transport};

/// Where calls are posted.
pub const STORE_PATH: &str = "/v1/store";

/// The header a client names its `cyberapi_core::version::MODEL` in, and the
/// bridge its own in its answers.
pub const MODEL_HEADER: &str = "x-cyberapi-model";

/// The header a client sends with each post: its model.
pub fn model_header() -> (&'static str, String) {
    (MODEL_HEADER, cyberapi_core::version::MODEL.to_string())
}

/// Whether the bridge, keeping projects as `bridge` (its model), refuses
/// `call` from a client that keeps them as `client` — `None` from one
/// that did not say, which keeps them as the first did: a change to a
/// project's content from an older client would drop what it cannot read.
/// Reading is never refused, nor what is the reader's own (prefs, history,
/// cookies).
pub fn refused_as_too_old(call: &Call, client: Option<u32>, bridge: u32) -> bool {
    call.changes_project() && client.unwrap_or(1) < bridge
}
/// Where requests to send are posted.
pub const SEND_PATH: &str = "/v1/send";

/// Where a watched send goes; its answer is NDJSON, one [`StreamReply`] a
/// line.
pub const SEND_STREAM_PATH: &str = "/v1/send/stream";

/// H3: queries whether the bridge has an AI proxy enabled (and its public model name).
pub const AI_STATUS_PATH: &str = "/v1/ai";

/// H3: streams OpenAI-compatible AI completion chunks proxied through the bridge as NDJSON [`StreamReply`].
pub const AI_STREAM_PATH: &str = "/v1/ai/stream";

/// G10: runs ephemeral deployment self-checks on the bridge (system administrator only).
pub const SELF_CHECK_PATH: &str = "/v1/self-check";

/// G9b: queries whether Git mirroring is enabled for the deployment or for one project.
pub const GIT_MIRROR_STATUS_PATH: &str = "/v1/git-mirror";

/// G9b: fetches the latest mirrored YAML directory snapshot for one project from the Git remote.
pub const GIT_MIRROR_IMPORT_PATH: &str = "/v1/git-mirror/import";

/// Queries persisted server-side scheduled source auto-sync statuses for a project.
pub const SOURCE_SYNC_STATUS_PATH: &str = "/v1/source-sync/status";

/// Ephemeral teammate presence heartbeat for a shared server project.
pub const PRESENCE_PATH: &str = "/v1/presence";

/// Request payload for [`SOURCE_SYNC_STATUS_PATH`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceSyncStatusRequest {
    pub collection: CollectionId,
}

/// Persisted execution status for one server-side scheduled OpenAPI / import source.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SourceSyncStatus {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<ItemId>,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_attempt_unix: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_success_unix: Option<i64>,
    pub next_run_unix: i64,
    pub last_status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    pub added_count: u32,
    pub updated_count: u32,
}

/// One line of a watched send's answer: what the engine told as the event
/// stream came, then how the send ended — the exchange's body left out
/// when it came in pieces.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StreamReply {
    Progress(Progress),
    Done(SendReply),
}

impl StreamReply {
    /// The reply as its line.
    pub fn line(&self) -> Vec<u8> {
        // Strings, numbers and bytes as base64 cannot fail to serialize.
        let mut line = serde_json::to_vec(self).unwrap_or_default();
        line.push(b'\n');
        line
    }
}

/// What sending answers: the exchange, or why there was none. Boxed, the
/// exchange is as big as the reason; the JSON is the same.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SendReply {
    Ok(Box<Exchange>),
    Err(SendError),
}

fn history_limit() -> usize {
    HISTORY_LIMIT
}

fn manual_run_limit() -> usize {
    MANUAL_RUN_LIMIT
}

/// One Store trait method and its arguments.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "call", content = "args", rename_all = "camelCase")]
pub enum Call {
    CollectionsList,
    CollectionsGet {
        id: CollectionId,
    },
    CollectionsCreate {
        input: NewCollection,
    },
    CollectionsUpdate {
        id: CollectionId,
        edit: CollectionEdit,
    },
    CollectionsDelete {
        id: CollectionId,
    },
    CollectionsApiCounts,
    TreeLoad {
        collection: CollectionId,
    },
    TreeCreateFolder {
        collection: CollectionId,
        parent: Option<ItemId>,
        name: String,
    },
    TreeCreateApi {
        collection: CollectionId,
        parent: Option<ItemId>,
        name: String,
    },
    TreeRename {
        collection: CollectionId,
        item: ItemId,
        name: String,
    },
    TreeSaveRequest {
        collection: CollectionId,
        api: ItemId,
        request: HttpRequest,
    },
    TreeSetFolderSettings {
        collection: CollectionId,
        folder: ItemId,
        settings: FolderSettings,
    },
    TreeSetProjectSettings {
        collection: CollectionId,
        settings: ProjectSettings,
    },
    TreeMove {
        collection: CollectionId,
        item: ItemId,
        to: Placement,
    },
    TreeImport {
        collection: CollectionId,
        parent: Option<ItemId>,
        items: Vec<ImportItem>,
    },
    TreeDelete {
        collection: CollectionId,
        item: ItemId,
    },
    TreeConfig {
        collection: CollectionId,
    },
    TreeReplace {
        collection: CollectionId,
        config: ProjectConfig,
        base: Option<u64>,
    },
    TreeOutline {
        collection: CollectionId,
    },
    TreeApi {
        collection: CollectionId,
        api: ItemId,
    },
    TreeMerge {
        collection: CollectionId,
        changes: ProjectChanges,
        base: Option<u64>,
    },
    VariablesList {
        collection: CollectionId,
        category: VariableCategory,
    },
    VariablesCreate {
        input: NewVariable,
    },
    VariablesUpdate {
        collection: CollectionId,
        id: VariableId,
        edit: VariableEdit,
    },
    VariablesDelete {
        collection: CollectionId,
        ids: Vec<VariableId>,
    },
    EnvironmentsList {
        collection: CollectionId,
    },
    EnvironmentsCreate {
        collection: CollectionId,
        name: String,
    },
    EnvironmentsRename {
        collection: CollectionId,
        id: EnvironmentId,
        name: String,
    },
    EnvironmentsDelete {
        collection: CollectionId,
        id: EnvironmentId,
    },
    EnvironmentsReorder {
        collection: CollectionId,
        order: Vec<EnvironmentId>,
    },
    PrefsApp,
    PrefsSetApp {
        prefs: AppPrefs,
    },
    PrefsWorkspace {
        collection: CollectionId,
    },
    PrefsSetWorkspace {
        collection: CollectionId,
        prefs: WorkspacePrefs,
    },
    PrefsClearWorkspaces,
    /// C4: the account's OAuth tokens.
    PrefsOAuthTokens,
    PrefsSetOAuthTokens {
        tokens: KeptTokens,
    },
    /// D3: the account's values of a project's secret variables.
    PrefsSecretValues {
        collection: CollectionId,
    },
    PrefsSetSecretValues {
        collection: CollectionId,
        values: SecretValues,
    },
    /// A5 / ADR 0003: the account's persisted session runtime variables.
    PrefsRuntimeValues {
        collection: CollectionId,
    },
    PrefsSetRuntimeValues {
        collection: CollectionId,
        values: RuntimeValues,
    },
    HistoryAdd {
        // Boxed: a response is far bigger than any other call.
        response: Box<HttpResponse>,
        /// D4: how many the API keeps. A page from before sends none: the
        /// default.
        #[serde(default = "history_limit")]
        keep: usize,
    },
    HistoryList {
        collection: CollectionId,
        api: ItemId,
    },
    /// PERF-9: the list without bodies, and one response whole.
    HistorySummaries {
        collection: CollectionId,
        api: ItemId,
    },
    HistoryGet {
        collection: CollectionId,
        api: ItemId,
        id: String,
    },
    HistoryLatest {
        collection: CollectionId,
        apis: Vec<ItemId>,
    },
    HistoryRecent {
        collection: CollectionId,
        limit: usize,
    },
    HistoryClear {
        collection: CollectionId,
        api: ItemId,
    },
    HistoryClearAll,
    /// A12: manual run records (and reading monitor run records).
    RunsAdd {
        record: Box<RunRecord>,
        #[serde(default = "manual_run_limit")]
        keep: usize,
    },
    RunsSummaries {
        collection: CollectionId,
        #[serde(default)]
        monitor: Option<String>,
    },
    RunsGet {
        collection: CollectionId,
        id: String,
    },
    /// G4.
    VersionsList {
        collection: CollectionId,
    },
    VersionsGet {
        collection: CollectionId,
        id: String,
    },
    /// G9.
    VersionsMirrorUnpushed {
        collection: CollectionId,
    },
    CookiesList,
    CookiesListProject {
        collection: CollectionId,
    },
    CookiesPut {
        #[serde(default, skip_serializing_if = "CookieScope::is_shared")]
        scope: CookieScope,
        cookies: Vec<Cookie>,
    },
    CookiesDelete {
        #[serde(default, skip_serializing_if = "CookieScope::is_shared")]
        scope: CookieScope,
        domain: String,
        path: String,
        name: String,
    },
    CookiesClear,
    CookiesClearProject {
        collection: CollectionId,
    },
    DirectoryMe,
    DirectoryAccounts,
    DirectoryCreateTeam {
        name: String,
    },
    DirectoryRenameTeam {
        team: TeamId,
        name: String,
    },
    DirectoryDeleteTeam {
        team: TeamId,
    },
    DirectoryMembers {
        team: TeamId,
    },
    DirectorySetMember {
        team: TeamId,
        account: AccountId,
        role: Option<TeamRole>,
    },
    DirectoryGrants {
        collection: CollectionId,
    },
    DirectorySetGrant {
        collection: CollectionId,
        grantee: Grantee,
        role: Option<CollectionRole>,
    },
    DirectoryTransfer {
        collection: CollectionId,
        team: TeamId,
    },
    DirectoryInvites,
    DirectoryCreateInvite {
        place: Option<TeamPlace>,
    },
    DirectoryRevokeInvite {
        id: InviteId,
    },
    DirectoryUpdateAccount {
        account: AccountId,
        edit: AccountEdit,
    },
    DirectoryResetPassword {
        account: AccountId,
        password: String,
    },
    DirectoryChangePassword {
        current: String,
        password: String,
    },
    DirectoryMcpTokens,
    DirectoryIssueMcpToken {
        input: NewMcpToken,
    },
    DirectoryRevokeMcpToken {
        id: McpTokenId,
    },
    DirectorySessions,
    DirectoryRevokeSession {
        id: String,
    },
    DirectoryRevokeOtherSessions,
    DirectoryRevokeAccountSessions {
        account: AccountId,
    },
    /// G7: server-only scheduled monitors & notification channels.
    MonitorsLoad {
        collection: CollectionId,
    },
    MonitorsCreate {
        collection: CollectionId,
        input: MonitorInput,
    },
    MonitorsUpdate {
        collection: CollectionId,
        id: String,
        input: MonitorInput,
    },
    MonitorsDelete {
        collection: CollectionId,
        id: String,
    },
    MonitorsTrigger {
        collection: CollectionId,
        id: String,
    },
    ChannelsCreate {
        collection: CollectionId,
        input: ChannelInput,
    },
    ChannelsUpdate {
        collection: CollectionId,
        id: String,
        input: ChannelInput,
    },
    ChannelsDelete {
        collection: CollectionId,
        id: String,
    },
    /// #11: server-only per-API comments and `@username` mentions.
    CommentsList {
        collection: CollectionId,
        api: ItemId,
    },
    CommentsCounts {
        collection: CollectionId,
    },
    CommentsAdd {
        input: NewComment,
    },
    CommentsDelete {
        collection: CollectionId,
        comment_id: String,
    },
    CommentsMentionable {
        collection: CollectionId,
    },
    CommentsUnreadMentions,
    CommentsMarkMentionsRead {
        ids: Vec<String>,
    },
    /// Step 8: server-only lightweight change reviews.
    ReviewsList {
        collection: CollectionId,
    },
    ReviewsGet {
        collection: CollectionId,
        id: String,
    },
    ReviewsSubmit {
        input: Box<NewChangeReview>,
    },
    ReviewsApprove {
        collection: CollectionId,
        id: String,
        note: String,
    },
    ReviewsReject {
        collection: CollectionId,
        id: String,
        note: String,
    },
    ReviewsWithdraw {
        collection: CollectionId,
        id: String,
    },
}

impl Call {
    /// Whether it changes a project's content — its tree, requests or
    /// variables, what a client of an older model would write without what
    /// it cannot read. A project's name and its being there are not that
    /// (`docs/batch4-design.md` §2.1).
    pub fn changes_project(&self) -> bool {
        match self {
            Self::TreeCreateFolder { .. }
            | Self::TreeCreateApi { .. }
            | Self::TreeRename { .. }
            | Self::TreeSaveRequest { .. }
            | Self::TreeSetFolderSettings { .. }
            | Self::TreeSetProjectSettings { .. }
            | Self::TreeMove { .. }
            | Self::TreeImport { .. }
            | Self::TreeDelete { .. }
            | Self::TreeReplace { .. }
            | Self::TreeMerge { .. }
            | Self::VariablesCreate { .. }
            | Self::VariablesUpdate { .. }
            | Self::VariablesDelete { .. }
            | Self::EnvironmentsCreate { .. }
            | Self::EnvironmentsRename { .. }
            | Self::EnvironmentsDelete { .. }
            | Self::EnvironmentsReorder { .. }
            | Self::ReviewsApprove { .. } => true,
            Self::EnvironmentsList { .. } => false,
            Self::CollectionsList
            | Self::CollectionsGet { .. }
            | Self::CollectionsCreate { .. }
            | Self::CollectionsUpdate { .. }
            | Self::CollectionsDelete { .. }
            | Self::CollectionsApiCounts
            | Self::TreeLoad { .. }
            | Self::TreeConfig { .. }
            | Self::TreeOutline { .. }
            | Self::TreeApi { .. }
            | Self::VariablesList { .. }
            | Self::PrefsApp
            | Self::PrefsSetApp { .. }
            | Self::PrefsWorkspace { .. }
            | Self::PrefsSetWorkspace { .. }
            | Self::PrefsClearWorkspaces
            | Self::PrefsOAuthTokens
            | Self::PrefsSetOAuthTokens { .. }
            | Self::PrefsSecretValues { .. }
            | Self::PrefsSetSecretValues { .. }
            | Self::PrefsRuntimeValues { .. }
            | Self::PrefsSetRuntimeValues { .. }
            | Self::HistoryAdd { .. }
            | Self::HistoryList { .. }
            | Self::HistorySummaries { .. }
            | Self::HistoryGet { .. }
            | Self::HistoryLatest { .. }
            | Self::HistoryRecent { .. }
            | Self::HistoryClear { .. }
            | Self::HistoryClearAll
            | Self::RunsAdd { .. }
            | Self::RunsSummaries { .. }
            | Self::RunsGet { .. }
            | Self::VersionsList { .. }
            | Self::VersionsGet { .. }
            | Self::VersionsMirrorUnpushed { .. }
            | Self::CookiesList
            | Self::CookiesListProject { .. }
            | Self::CookiesPut { .. }
            | Self::CookiesDelete { .. }
            | Self::CookiesClear
            | Self::CookiesClearProject { .. }
            | Self::DirectoryMe
            | Self::DirectoryAccounts
            | Self::DirectoryCreateTeam { .. }
            | Self::DirectoryRenameTeam { .. }
            | Self::DirectoryDeleteTeam { .. }
            | Self::DirectoryMembers { .. }
            | Self::DirectorySetMember { .. }
            | Self::DirectoryGrants { .. }
            | Self::DirectorySetGrant { .. }
            | Self::DirectoryTransfer { .. }
            | Self::DirectoryInvites
            | Self::DirectoryCreateInvite { .. }
            | Self::DirectoryRevokeInvite { .. }
            | Self::DirectoryUpdateAccount { .. }
            | Self::DirectoryResetPassword { .. }
            | Self::DirectoryChangePassword { .. }
            | Self::DirectoryMcpTokens
            | Self::DirectoryIssueMcpToken { .. }
            | Self::DirectoryRevokeMcpToken { .. }
            | Self::DirectorySessions
            | Self::DirectoryRevokeSession { .. }
            | Self::DirectoryRevokeOtherSessions
            | Self::DirectoryRevokeAccountSessions { .. }
            | Self::MonitorsLoad { .. }
            | Self::MonitorsCreate { .. }
            | Self::MonitorsUpdate { .. }
            | Self::MonitorsDelete { .. }
            | Self::MonitorsTrigger { .. }
            | Self::ChannelsCreate { .. }
            | Self::ChannelsUpdate { .. }
            | Self::ChannelsDelete { .. }
            | Self::CommentsList { .. }
            | Self::CommentsCounts { .. }
            | Self::CommentsAdd { .. }
            | Self::CommentsDelete { .. }
            | Self::CommentsMentionable { .. }
            | Self::CommentsUnreadMentions
            | Self::CommentsMarkMentionsRead { .. }
            | Self::ReviewsList { .. }
            | Self::ReviewsGet { .. }
            | Self::ReviewsSubmit { .. }
            | Self::ReviewsReject { .. }
            | Self::ReviewsWithdraw { .. } => false,
        }
    }
}

/// What a call answers: the method's value, or the store's refusal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Reply {
    Ok(serde_json::Value),
    Err(StoreError),
}

/// Runs `call` on `storage`, or on `directory` for the directory's calls,
/// `versions` for a project's versions (G4), `monitors` for scheduled
/// monitors (G7), and `comments` for per-API comments (#11) — the bridge's side.
pub async fn dispatch(
    storage: &Storage,
    directory: &dyn DirectoryStore,
    versions: &dyn VersionStore,
    monitors: &dyn MonitorStore,
    comments: &dyn CommentStore,
    reviews: &dyn ReviewStore,
    call: Call,
) -> Reply {
    fn reply<T: Serialize>(result: Result<T, StoreError>) -> Reply {
        match result.and_then(|value| serde_json::to_value(value).map_err(StoreError::backend)) {
            Ok(value) => Reply::Ok(value),
            Err(error) => Reply::Err(error),
        }
    }
    let (collections, tree, variables, prefs, history, cookies, runs) = (
        storage.collections(),
        storage.tree(),
        storage.variables(),
        storage.prefs(),
        storage.history(),
        storage.cookies(),
        storage.runs(),
    );
    match call {
        Call::CollectionsList => reply(collections.list().await),
        Call::CollectionsGet { id } => reply(collections.get(id).await),
        Call::CollectionsCreate { input } => reply(collections.create(input).await),
        Call::CollectionsUpdate { id, edit } => reply(collections.update(id, edit).await),
        Call::CollectionsDelete { id } => reply(collections.delete(id).await),
        Call::CollectionsApiCounts => reply(collections.api_counts().await),
        Call::TreeLoad { collection } => reply(tree.load(collection).await),
        Call::TreeCreateFolder {
            collection,
            parent,
            name,
        } => reply(tree.create_folder(collection, parent, name).await),
        Call::TreeCreateApi {
            collection,
            parent,
            name,
        } => reply(tree.create_api(collection, parent, name).await),
        Call::TreeRename { collection, item, name } => reply(tree.rename(collection, item, name).await),
        Call::TreeSaveRequest {
            collection,
            api,
            request,
        } => reply(tree.save_request(collection, api, request).await),
        Call::TreeSetFolderSettings {
            collection,
            folder,
            settings,
        } => reply(tree.set_folder_settings(collection, folder, settings).await),
        Call::TreeSetProjectSettings { collection, settings } => {
            reply(tree.set_project_settings(collection, settings).await)
        }
        Call::TreeMove { collection, item, to } => reply(tree.move_item(collection, item, to).await),
        Call::TreeImport {
            collection,
            parent,
            items,
        } => reply(tree.import(collection, parent, items).await),
        Call::TreeDelete { collection, item } => reply(tree.delete(collection, item).await),
        Call::TreeConfig { collection } => reply(tree.config(collection).await),
        Call::TreeReplace {
            collection,
            config,
            base,
        } => reply(tree.replace(collection, config, base).await),
        Call::TreeOutline { collection } => reply(tree.outline(collection).await),
        Call::TreeApi { collection, api } => reply(tree.api(collection, api).await),
        Call::TreeMerge {
            collection,
            changes,
            base,
        } => reply(tree.merge(collection, changes, base).await),
        Call::VariablesList { collection, category } => reply(variables.list(collection, category).await),
        Call::VariablesCreate { input } => reply(variables.create(input).await),
        Call::VariablesUpdate { collection, id, edit } => reply(variables.update(collection, id, edit).await),
        Call::VariablesDelete { collection, ids } => reply(variables.delete(collection, ids).await),
        Call::EnvironmentsList { collection } => reply(variables.environments(collection).await),
        Call::EnvironmentsCreate { collection, name } => reply(variables.create_environment(collection, name).await),
        Call::EnvironmentsRename { collection, id, name } => {
            reply(variables.rename_environment(collection, id, name).await)
        }
        Call::EnvironmentsDelete { collection, id } => reply(variables.delete_environment(collection, id).await),
        Call::EnvironmentsReorder { collection, order } => {
            reply(variables.reorder_environments(collection, order).await)
        }
        Call::PrefsApp => reply(prefs.app().await),
        Call::PrefsSetApp { prefs: value } => reply(prefs.set_app(value).await),
        Call::PrefsWorkspace { collection } => reply(prefs.workspace(collection).await),
        Call::PrefsSetWorkspace {
            collection,
            prefs: value,
        } => reply(prefs.set_workspace(collection, value).await),
        Call::PrefsClearWorkspaces => reply(prefs.clear_workspaces().await),
        Call::PrefsOAuthTokens => reply(prefs.oauth_tokens().await),
        Call::PrefsSetOAuthTokens { tokens } => reply(prefs.set_oauth_tokens(tokens).await),
        Call::PrefsSecretValues { collection } => reply(prefs.secret_values(collection).await),
        Call::PrefsSetSecretValues { collection, values } => reply(prefs.set_secret_values(collection, values).await),
        Call::PrefsRuntimeValues { collection } => reply(prefs.runtime_values(collection).await),
        Call::PrefsSetRuntimeValues { collection, values } => {
            let mut bounded = RuntimeValues::default();
            for (key, value) in values.0 {
                let _ = bounded.try_set(&key, value);
            }
            reply(prefs.set_runtime_values(collection, bounded).await)
        }
        // D4: an account keeps no more than the settings offer.
        Call::HistoryAdd { response, keep } => {
            let keep = keep.clamp(*HISTORY_SIZES.start(), *HISTORY_SIZES.end());
            reply(history.add(*response, keep).await)
        }
        Call::HistoryList { collection, api } => reply(history.list(collection, api).await),
        Call::HistorySummaries { collection, api } => reply(history.summaries(collection, api).await),
        Call::HistoryGet { collection, api, id } => reply(history.get(collection, api, id).await),
        Call::HistoryLatest { collection, apis } => reply(history.latest(collection, apis).await),
        Call::HistoryRecent { collection, limit } => reply(history.recent(collection, limit.min(RECENT_LIMIT)).await),
        Call::HistoryClear { collection, api } => reply(history.clear(collection, api).await),
        Call::HistoryClearAll => reply(history.clear_all().await),
        Call::RunsAdd { record, keep } => reply(runs.add(*record, keep.clamp(1, MANUAL_RUN_LIMIT)).await),
        Call::RunsSummaries { collection, monitor } => reply(runs.summaries(collection, monitor).await),
        Call::RunsGet { collection, id } => reply(runs.get(collection, id).await),
        Call::CookiesList => reply(cookies.list(CookieScope::Shared).await),
        Call::CookiesListProject { collection } => reply(cookies.list(CookieScope::Project(collection)).await),
        Call::CookiesPut { scope, cookies: put } => reply(cookies.put(scope, put).await),
        Call::CookiesDelete {
            scope,
            domain,
            path,
            name,
        } => reply(cookies.delete(scope, domain, path, name).await),
        Call::CookiesClear => reply(cookies.clear(CookieScope::Shared).await),
        Call::CookiesClearProject { collection } => reply(cookies.clear(CookieScope::Project(collection)).await),
        Call::VersionsList { collection } => reply(versions.versions(collection).await),
        Call::VersionsGet { collection, id } => reply(versions.version(collection, id).await),
        Call::VersionsMirrorUnpushed { collection } => reply(versions.mirror_unpushed(collection).await),
        Call::DirectoryMe => reply(directory.me().await),
        Call::DirectoryAccounts => reply(directory.accounts().await),
        Call::DirectoryCreateTeam { name } => reply(directory.create_team(name).await),
        Call::DirectoryRenameTeam { team, name } => reply(directory.rename_team(team, name).await),
        Call::DirectoryDeleteTeam { team } => reply(directory.delete_team(team).await),
        Call::DirectoryMembers { team } => reply(directory.members(team).await),
        Call::DirectorySetMember { team, account, role } => reply(directory.set_member(team, account, role).await),
        Call::DirectoryGrants { collection } => reply(directory.grants(collection).await),
        Call::DirectorySetGrant {
            collection,
            grantee,
            role,
        } => reply(directory.set_grant(collection, grantee, role).await),
        Call::DirectoryTransfer { collection, team } => reply(directory.transfer(collection, team).await),
        Call::DirectoryInvites => reply(directory.invites().await),
        Call::DirectoryCreateInvite { place } => reply(directory.create_invite(place).await),
        Call::DirectoryRevokeInvite { id } => reply(directory.revoke_invite(id).await),
        Call::DirectoryUpdateAccount { account, edit } => reply(directory.update_account(account, edit).await),
        Call::DirectoryResetPassword { account, password } => reply(directory.reset_password(account, password).await),
        Call::DirectoryChangePassword { current, password } => {
            reply(directory.change_password(current, password).await)
        }
        Call::DirectoryMcpTokens => reply(directory.mcp_tokens().await),
        Call::DirectoryIssueMcpToken { input } => reply(directory.issue_mcp_token(input).await),
        Call::DirectoryRevokeMcpToken { id } => reply(directory.revoke_mcp_token(id).await),
        Call::DirectorySessions => reply(directory.sessions().await),
        Call::DirectoryRevokeSession { id } => reply(directory.revoke_session(id).await),
        Call::DirectoryRevokeOtherSessions => reply(directory.revoke_other_sessions().await),
        Call::DirectoryRevokeAccountSessions { account } => reply(directory.revoke_account_sessions(account).await),
        Call::MonitorsLoad { collection } => reply(monitors.load(collection).await),
        Call::MonitorsCreate { collection, input } => reply(monitors.create(collection, input).await),
        Call::MonitorsUpdate { collection, id, input } => reply(monitors.update(collection, id, input).await),
        Call::MonitorsDelete { collection, id } => reply(monitors.delete(collection, id).await),
        Call::MonitorsTrigger { collection, id } => reply(monitors.trigger(collection, id).await),
        Call::ChannelsCreate { collection, input } => reply(monitors.create_channel(collection, input).await),
        Call::ChannelsUpdate { collection, id, input } => reply(monitors.update_channel(collection, id, input).await),
        Call::ChannelsDelete { collection, id } => reply(monitors.delete_channel(collection, id).await),
        Call::CommentsList { collection, api } => reply(comments.list_comments(collection, api).await),
        Call::CommentsCounts { collection } => reply(comments.comment_counts(collection).await),
        Call::CommentsAdd { input } => reply(comments.add_comment(input).await),
        Call::CommentsDelete { collection, comment_id } => reply(comments.delete_comment(collection, comment_id).await),
        Call::CommentsMentionable { collection } => reply(comments.mentionable_accounts(collection).await),
        Call::CommentsUnreadMentions => reply(comments.unread_mentions().await),
        Call::CommentsMarkMentionsRead { ids } => reply(comments.mark_mentions_read(ids).await),
        Call::ReviewsList { collection } => reply(reviews.list_reviews(collection).await),
        Call::ReviewsGet { collection, id } => reply(reviews.get_review(collection, id).await),
        Call::ReviewsSubmit { input } => reply(reviews.submit_review(*input).await),
        Call::ReviewsApprove { collection, id, note } => reply(reviews.approve_review(collection, id, note).await),
        Call::ReviewsReject { collection, id, note } => reply(reviews.reject_review(collection, id, note).await),
        Call::ReviewsWithdraw { collection, id } => reply(reviews.withdraw_review(collection, id).await),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_core::run_record::RunRecord;
    use std::collections::BTreeMap;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;

    #[test]
    fn an_older_client_reads_projects_but_does_not_change_them() {
        let rename = Call::TreeRename {
            collection: CollectionId::from("c"),
            item: ItemId::from("i"),
            name: "n".into(),
        };
        let load = Call::TreeLoad {
            collection: CollectionId::from("c"),
        };
        let prefs = Call::PrefsApp;
        // A bridge two shapes on: a client that does not say is the first.
        assert!(refused_as_too_old(&rename, None, 2));
        assert!(refused_as_too_old(&rename, Some(1), 2));
        assert!(!refused_as_too_old(&rename, Some(2), 2));
        assert!(!refused_as_too_old(&rename, Some(3), 2), "a newer client may write");
        assert!(!refused_as_too_old(&load, None, 2), "reading is never refused");
        assert!(
            !refused_as_too_old(&prefs, None, 2),
            "the reader's own is not a project's"
        );
        // The first shape refuses no one.
        assert!(!refused_as_too_old(&rename, None, 1));
    }

    #[test]
    fn calls_read_as_named_methods() {
        let call = Call::TreeRename {
            collection: CollectionId::from("c"),
            item: ItemId::from("i"),
            name: "n".into(),
        };
        let json = serde_json::to_string(&call).expect("serialize");
        assert_eq!(
            json,
            r#"{"call":"treeRename","args":{"collection":"c","item":"i","name":"n"}}"#
        );
        assert_eq!(serde_json::from_str::<Call>(&json).expect("parse"), call);
        assert_eq!(
            serde_json::to_string(&Call::CollectionsList).expect("serialize"),
            r#"{"call":"collectionsList"}"#
        );
    }

    /// D4: a page from before says nothing of how many to keep: the default.
    #[test]
    fn a_response_kept_without_a_count_keeps_the_default() {
        let call: Call = serde_json::from_str(r#"{"call":"historyAdd","args":{"response":{"id":""}}}"#).expect("parse");
        assert!(matches!(call, Call::HistoryAdd { keep, .. } if keep == HISTORY_LIMIT));
    }

    #[test]
    fn refusals_cross_as_they_were_made() {
        let reply = Reply::Err(StoreError::NameRequired);
        let json = serde_json::to_string(&reply).expect("serialize");
        assert_eq!(serde_json::from_str::<Reply>(&json).expect("parse"), reply);
    }

    #[test]
    fn cookie_calls_preserve_shared_compat_and_round_trip_project_scope() {
        let shared_put: Call = serde_json::from_str(r#"{"call":"cookiesPut","args":{"cookies":[]}}"#).expect("legacy");
        assert!(matches!(
            shared_put,
            Call::CookiesPut {
                scope: CookieScope::Shared,
                ..
            }
        ));
        assert!(!shared_put.changes_project());

        let scoped_list = Call::CookiesListProject {
            collection: "01JPROJ".into(),
        };
        assert!(!scoped_list.changes_project());
        let json = serde_json::to_string(&scoped_list).expect("json");
        assert_eq!(serde_json::from_str::<Call>(&json).expect("round-trip"), scoped_list);

        let mirror_unpushed = Call::VersionsMirrorUnpushed {
            collection: "01JPROJ".into(),
        };
        assert!(!mirror_unpushed.changes_project());
        let json = serde_json::to_string(&mirror_unpushed).expect("json");
        assert_eq!(
            serde_json::from_str::<Call>(&json).expect("round-trip"),
            mirror_unpushed
        );

        let run_add = Call::RunsAdd {
            record: Box::new(RunRecord {
                collection: "01JPROJ".into(),
                target_name: "All".into(),
                ..Default::default()
            }),
            keep: MANUAL_RUN_LIMIT,
        };
        assert!(!run_add.changes_project());
        let json = serde_json::to_string(&run_add).expect("json");
        assert_eq!(serde_json::from_str::<Call>(&json).expect("round-trip"), run_add);

        let run_get = Call::RunsGet {
            collection: "01JPROJ".into(),
            id: "01JRUN".into(),
        };
        assert!(!run_get.changes_project());
        let json = serde_json::to_string(&run_get).expect("json");
        assert_eq!(serde_json::from_str::<Call>(&json).expect("round-trip"), run_get);

        let monitor_create = Call::MonitorsCreate {
            collection: "01JPROJ".into(),
            input: MonitorInput {
                name: "Health".into(),
                cron: "*/5 * * * *".into(),
                enabled: true,
                ..Default::default()
            },
        };
        assert!(!monitor_create.changes_project());
        let json = serde_json::to_string(&monitor_create).expect("json");
        assert_eq!(serde_json::from_str::<Call>(&json).expect("round-trip"), monitor_create);

        let channel_create = Call::ChannelsCreate {
            collection: "01JPROJ".into(),
            input: ChannelInput {
                name: "Ops".into(),
                url: "https://hooks.example/1".into(),
                on_monitor: true,
                enabled: true,
                ..Default::default()
            },
        };
        assert!(!channel_create.changes_project());
        let json = serde_json::to_string(&channel_create).expect("json");
        assert_eq!(serde_json::from_str::<Call>(&json).expect("round-trip"), channel_create);

        let rt_get = Call::PrefsRuntimeValues {
            collection: "01JPROJ".into(),
        };
        assert!(!rt_get.changes_project());

        let review_approve = Call::ReviewsApprove {
            collection: "01JPROJ".into(),
            id: "01JREV".into(),
            note: "Ship".into(),
        };
        assert!(review_approve.changes_project());
        let review_submit = Call::ReviewsSubmit {
            input: Box::new(NewChangeReview {
                collection: "01JPROJ".into(),
                title: "Add route".into(),
                ..Default::default()
            }),
        };
        assert!(!review_submit.changes_project());
        let json = serde_json::to_string(&review_submit).expect("json");
        assert_eq!(serde_json::from_str::<Call>(&json).expect("round-trip"), review_submit);
        let json = serde_json::to_string(&rt_get).expect("json");
        assert_eq!(serde_json::from_str::<Call>(&json).expect("round-trip"), rt_get);

        let rt_set = Call::PrefsSetRuntimeValues {
            collection: "01JPROJ".into(),
            values: RuntimeValues(BTreeMap::from([("tok".into(), "abc".into())])),
        };
        assert!(!rt_set.changes_project());
        let json = serde_json::to_string(&rt_set).expect("json");
        assert_eq!(serde_json::from_str::<Call>(&json).expect("round-trip"), rt_set);
    }

    #[test]
    fn dispatch_clamps_oversized_runtime_values() {
        use cyberapi_core::script::{MAX_RUNTIME_VAR_KEY_BYTES, MAX_RUNTIME_VAR_VALUE_BYTES};
        use cyberapi_store::{MemoryStore, NewCollection};

        struct NoopTransport;
        impl Transport for NoopTransport {
            fn post(
                &self,
                _: &'static str,
                _: Vec<u8>,
            ) -> Pin<Box<dyn Future<Output = Result<Response, String>> + Send>> {
                Box::pin(async { Err("unused".into()) })
            }
        }

        let store = MemoryStore::new().storage();
        let noop = BridgeStore::new(Arc::new(NoopTransport));
        let created = futures::executor::block_on(store.collections().create(NewCollection {
            name: "Demo".into(),
            ..Default::default()
        }))
        .expect("create");
        let values = RuntimeValues(BTreeMap::from([
            ("good".into(), "ok".into()),
            ("bad_val".into(), "x".repeat(MAX_RUNTIME_VAR_VALUE_BYTES + 1)),
            ("k".repeat(MAX_RUNTIME_VAR_KEY_BYTES + 1), "ok".into()),
        ]));
        let reply = futures::executor::block_on(dispatch(
            &store,
            &noop,
            &noop,
            &noop,
            &noop,
            &noop,
            Call::PrefsSetRuntimeValues {
                collection: created.id.clone(),
                values,
            },
        ));
        assert!(matches!(reply, Reply::Ok(_)));
        let stored = futures::executor::block_on(store.prefs().runtime_values(created.id)).expect("read");
        assert_eq!(stored, RuntimeValues(BTreeMap::from([("good".into(), "ok".into())])));
    }
}
