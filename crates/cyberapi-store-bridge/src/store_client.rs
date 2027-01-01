//! Client-side Store trait implementations over a [`Transport`].

use crate::{Call, Reply, STORE_PATH};
use cyberapi_core::access::{CollectionRole, Grantee, TeamRole};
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
use cyberapi_core::sync::{ConfigAt, OutlineAt, ProjectChanges, ProjectConfig, ProjectVersion};
use cyberapi_core::tree::{Placement, Removal, TreeChange, TreeData};
use cyberapi_core::{AccountId, CollectionId, EnvironmentId, InviteId, ItemId, McpTokenId, TeamId, VariableId};
use cyberapi_store::{
    AccountEdit, CollectionEdit, CollectionStore, CommentStore, CookieStore, DirectoryStore, HistoryStore, Imported,
    Inserted, MonitorStore, NewCollection, NewVariable, PrefStore, ReviewStore, RunRecordStore, Storage, StoreError,
    StoreFuture, TreeStore, VariableEdit, VariableStore, VersionStore,
};
use futures::Stream;
use serde::de::DeserializeOwned;
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// How the browser reaches the bridge: the page's HTTP client, handed in.
pub trait Transport: Send + Sync {
    /// POSTs `body` (JSON) to `path` on the bridge; answers the status and
    /// the body, or why nothing came back.
    fn post(&self, path: &'static str, body: Vec<u8>)
    -> Pin<Box<dyn Future<Output = Result<Response, String>> + Send>>;

    /// As [`Self::post`], the body answered as it comes. One that cannot
    /// read it so answers it whole, as one piece.
    fn post_stream(
        &self,
        path: &'static str,
        body: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = Result<Streamed, String>> + Send>> {
        let posted = self.post(path, body);
        Box::pin(async move {
            let response = posted.await?;
            let body = response.body;
            Ok(Streamed {
                status: response.status,
                pieces: Box::pin(futures::stream::once(async move { Ok(body) })),
            })
        })
    }
}

/// What came back from the bridge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

/// What came back from the bridge, its body as it comes.
pub struct Streamed {
    pub status: u16,
    pub pieces: Pin<Box<dyn Stream<Item = Result<Vec<u8>, String>> + Send>>,
}

/// Every Store trait, through the bridge — the browser's side.
#[derive(Clone)]
pub struct BridgeStore {
    transport: Arc<dyn Transport>,
}

impl BridgeStore {
    pub fn new(transport: Arc<dyn Transport>) -> Self {
        Self { transport }
    }

    pub fn storage(&self) -> Storage {
        Storage::from_backend(Arc::new(self.clone()))
    }

    /// The accounts and teams, through the same transport.
    pub fn directory(&self) -> Arc<dyn DirectoryStore> {
        Arc::new(self.clone())
    }

    /// G4: the projects' versions, on the bridge.
    pub fn versions(&self) -> Arc<dyn VersionStore> {
        Arc::new(self.clone())
    }

    /// G7: scheduled monitors and notification channels, on the bridge.
    pub fn monitors(&self) -> Arc<dyn MonitorStore> {
        Arc::new(self.clone())
    }

    /// #11: per-API comments and `@username` mentions, on the bridge.
    pub fn comments(&self) -> Arc<dyn CommentStore> {
        Arc::new(self.clone())
    }

    /// Step 8: lightweight change reviews, on the bridge.
    pub fn reviews(&self) -> Arc<dyn ReviewStore> {
        Arc::new(self.clone())
    }

    fn call<T: DeserializeOwned + Send + 'static>(&self, call: Call) -> StoreFuture<T> {
        let transport = self.transport.clone();
        Box::pin(async move {
            let body = serde_json::to_vec(&call).map_err(StoreError::backend)?;
            let response = transport.post(STORE_PATH, body).await.map_err(StoreError::backend)?;
            match response.status {
                200 => {}
                401 => return Err(StoreError::backend("not signed in")),
                status => {
                    return Err(StoreError::backend(format!(
                        "the bridge answered {status}: {}",
                        String::from_utf8_lossy(&response.body)
                    )));
                }
            }
            match serde_json::from_slice(&response.body).map_err(StoreError::backend)? {
                Reply::Ok(value) => serde_json::from_value(value).map_err(StoreError::backend),
                Reply::Err(error) => Err(error),
            }
        })
    }
}

impl DirectoryStore for BridgeStore {
    fn me(&self) -> StoreFuture<Me> {
        self.call(Call::DirectoryMe)
    }

    fn accounts(&self) -> StoreFuture<Vec<AccountInfo>> {
        self.call(Call::DirectoryAccounts)
    }

    fn create_team(&self, name: String) -> StoreFuture<Team> {
        self.call(Call::DirectoryCreateTeam { name })
    }

    fn rename_team(&self, team: TeamId, name: String) -> StoreFuture<()> {
        self.call(Call::DirectoryRenameTeam { team, name })
    }

    fn delete_team(&self, team: TeamId) -> StoreFuture<()> {
        self.call(Call::DirectoryDeleteTeam { team })
    }

    fn members(&self, team: TeamId) -> StoreFuture<Vec<Member>> {
        self.call(Call::DirectoryMembers { team })
    }

    fn set_member(&self, team: TeamId, account: AccountId, role: Option<TeamRole>) -> StoreFuture<()> {
        self.call(Call::DirectorySetMember { team, account, role })
    }

    fn grants(&self, collection: CollectionId) -> StoreFuture<Vec<Grant>> {
        self.call(Call::DirectoryGrants { collection })
    }

    fn set_grant(&self, collection: CollectionId, grantee: Grantee, role: Option<CollectionRole>) -> StoreFuture<()> {
        self.call(Call::DirectorySetGrant {
            collection,
            grantee,
            role,
        })
    }

    fn transfer(&self, collection: CollectionId, team: TeamId) -> StoreFuture<()> {
        self.call(Call::DirectoryTransfer { collection, team })
    }

    fn invites(&self) -> StoreFuture<Vec<Invite>> {
        self.call(Call::DirectoryInvites)
    }

    fn create_invite(&self, place: Option<TeamPlace>) -> StoreFuture<NewInvite> {
        self.call(Call::DirectoryCreateInvite { place })
    }

    fn revoke_invite(&self, id: InviteId) -> StoreFuture<()> {
        self.call(Call::DirectoryRevokeInvite { id })
    }

    fn update_account(&self, account: AccountId, edit: AccountEdit) -> StoreFuture<AccountInfo> {
        self.call(Call::DirectoryUpdateAccount { account, edit })
    }

    fn reset_password(&self, account: AccountId, password: String) -> StoreFuture<()> {
        self.call(Call::DirectoryResetPassword { account, password })
    }

    fn change_password(&self, current: String, password: String) -> StoreFuture<()> {
        self.call(Call::DirectoryChangePassword { current, password })
    }

    fn mcp_tokens(&self) -> StoreFuture<Vec<McpToken>> {
        self.call(Call::DirectoryMcpTokens)
    }

    fn issue_mcp_token(&self, input: NewMcpToken) -> StoreFuture<IssuedMcpToken> {
        self.call(Call::DirectoryIssueMcpToken { input })
    }

    fn revoke_mcp_token(&self, id: McpTokenId) -> StoreFuture<()> {
        self.call(Call::DirectoryRevokeMcpToken { id })
    }

    fn sessions(&self) -> StoreFuture<Vec<SessionInfo>> {
        self.call(Call::DirectorySessions)
    }

    fn revoke_session(&self, id: String) -> StoreFuture<()> {
        self.call(Call::DirectoryRevokeSession { id })
    }

    fn revoke_other_sessions(&self) -> StoreFuture<u32> {
        self.call(Call::DirectoryRevokeOtherSessions)
    }

    fn revoke_account_sessions(&self, account: AccountId) -> StoreFuture<u32> {
        self.call(Call::DirectoryRevokeAccountSessions { account })
    }
}

impl CollectionStore for BridgeStore {
    fn list(&self) -> StoreFuture<Vec<Collection>> {
        self.call(Call::CollectionsList)
    }
    fn get(&self, id: CollectionId) -> StoreFuture<Collection> {
        self.call(Call::CollectionsGet { id })
    }
    fn create(&self, input: NewCollection) -> StoreFuture<Collection> {
        self.call(Call::CollectionsCreate { input })
    }
    fn update(&self, id: CollectionId, edit: CollectionEdit) -> StoreFuture<Collection> {
        self.call(Call::CollectionsUpdate { id, edit })
    }
    fn delete(&self, id: CollectionId) -> StoreFuture<()> {
        self.call(Call::CollectionsDelete { id })
    }
    fn api_counts(&self) -> StoreFuture<BTreeMap<CollectionId, usize>> {
        self.call(Call::CollectionsApiCounts)
    }
}

impl TreeStore for BridgeStore {
    fn load(&self, collection: CollectionId) -> StoreFuture<TreeData> {
        self.call(Call::TreeLoad { collection })
    }
    fn create_folder(
        &self,
        collection: CollectionId,
        parent: Option<ItemId>,
        name: String,
    ) -> StoreFuture<Inserted<Folder>> {
        self.call(Call::TreeCreateFolder {
            collection,
            parent,
            name,
        })
    }
    fn create_api(
        &self,
        collection: CollectionId,
        parent: Option<ItemId>,
        name: String,
    ) -> StoreFuture<Inserted<ApiSetting>> {
        self.call(Call::TreeCreateApi {
            collection,
            parent,
            name,
        })
    }
    fn rename(&self, collection: CollectionId, item: ItemId, name: String) -> StoreFuture<()> {
        self.call(Call::TreeRename { collection, item, name })
    }
    fn save_request(&self, collection: CollectionId, api: ItemId, request: HttpRequest) -> StoreFuture<ApiSetting> {
        self.call(Call::TreeSaveRequest {
            collection,
            api,
            request,
        })
    }
    fn set_folder_settings(
        &self,
        collection: CollectionId,
        folder: ItemId,
        settings: FolderSettings,
    ) -> StoreFuture<Folder> {
        self.call(Call::TreeSetFolderSettings {
            collection,
            folder,
            settings,
        })
    }
    fn set_project_settings(&self, collection: CollectionId, settings: ProjectSettings) -> StoreFuture<()> {
        self.call(Call::TreeSetProjectSettings { collection, settings })
    }
    fn move_item(&self, collection: CollectionId, item: ItemId, to: Placement) -> StoreFuture<TreeChange> {
        self.call(Call::TreeMove { collection, item, to })
    }
    fn import(
        &self,
        collection: CollectionId,
        parent: Option<ItemId>,
        items: Vec<ImportItem>,
    ) -> StoreFuture<Imported> {
        self.call(Call::TreeImport {
            collection,
            parent,
            items,
        })
    }
    fn delete(&self, collection: CollectionId, item: ItemId) -> StoreFuture<Removal> {
        self.call(Call::TreeDelete { collection, item })
    }
    fn config(&self, collection: CollectionId) -> StoreFuture<ConfigAt> {
        self.call(Call::TreeConfig { collection })
    }
    fn replace(&self, collection: CollectionId, config: ProjectConfig, base: Option<u64>) -> StoreFuture<u64> {
        self.call(Call::TreeReplace {
            collection,
            config,
            base,
        })
    }
    fn outline(&self, collection: CollectionId) -> StoreFuture<OutlineAt> {
        self.call(Call::TreeOutline { collection })
    }
    fn api(&self, collection: CollectionId, api: ItemId) -> StoreFuture<ApiSetting> {
        self.call(Call::TreeApi { collection, api })
    }
    fn merge(&self, collection: CollectionId, changes: ProjectChanges, base: Option<u64>) -> StoreFuture<u64> {
        self.call(Call::TreeMerge {
            collection,
            changes,
            base,
        })
    }
}

impl VariableStore for BridgeStore {
    fn list(&self, collection: CollectionId, category: VariableCategory) -> StoreFuture<Vec<Variable>> {
        self.call(Call::VariablesList { collection, category })
    }
    fn create(&self, input: NewVariable) -> StoreFuture<Variable> {
        self.call(Call::VariablesCreate { input })
    }
    fn update(&self, collection: CollectionId, id: VariableId, edit: VariableEdit) -> StoreFuture<Variable> {
        self.call(Call::VariablesUpdate { collection, id, edit })
    }
    fn delete(&self, collection: CollectionId, ids: Vec<VariableId>) -> StoreFuture<()> {
        self.call(Call::VariablesDelete { collection, ids })
    }
    fn environments(&self, collection: CollectionId) -> StoreFuture<Vec<Environment>> {
        self.call(Call::EnvironmentsList { collection })
    }
    fn create_environment(&self, collection: CollectionId, name: String) -> StoreFuture<Environment> {
        self.call(Call::EnvironmentsCreate { collection, name })
    }
    fn rename_environment(
        &self,
        collection: CollectionId,
        id: EnvironmentId,
        name: String,
    ) -> StoreFuture<Environment> {
        self.call(Call::EnvironmentsRename { collection, id, name })
    }
    fn delete_environment(&self, collection: CollectionId, id: EnvironmentId) -> StoreFuture<()> {
        self.call(Call::EnvironmentsDelete { collection, id })
    }
    fn reorder_environments(
        &self,
        collection: CollectionId,
        order: Vec<EnvironmentId>,
    ) -> StoreFuture<Vec<Environment>> {
        self.call(Call::EnvironmentsReorder { collection, order })
    }
}

impl PrefStore for BridgeStore {
    fn app(&self) -> StoreFuture<AppPrefs> {
        self.call(Call::PrefsApp)
    }
    fn set_app(&self, prefs: AppPrefs) -> StoreFuture<()> {
        self.call(Call::PrefsSetApp { prefs })
    }
    fn workspace(&self, collection: CollectionId) -> StoreFuture<WorkspacePrefs> {
        self.call(Call::PrefsWorkspace { collection })
    }
    fn set_workspace(&self, collection: CollectionId, prefs: WorkspacePrefs) -> StoreFuture<()> {
        self.call(Call::PrefsSetWorkspace { collection, prefs })
    }

    fn clear_workspaces(&self) -> StoreFuture<()> {
        self.call(Call::PrefsClearWorkspaces)
    }

    fn oauth_tokens(&self) -> StoreFuture<KeptTokens> {
        self.call(Call::PrefsOAuthTokens)
    }

    fn set_oauth_tokens(&self, tokens: KeptTokens) -> StoreFuture<()> {
        self.call(Call::PrefsSetOAuthTokens { tokens })
    }

    fn secret_values(&self, collection: CollectionId) -> StoreFuture<SecretValues> {
        self.call(Call::PrefsSecretValues { collection })
    }

    fn set_secret_values(&self, collection: CollectionId, values: SecretValues) -> StoreFuture<()> {
        self.call(Call::PrefsSetSecretValues { collection, values })
    }

    fn runtime_values(&self, collection: CollectionId) -> StoreFuture<RuntimeValues> {
        self.call(Call::PrefsRuntimeValues { collection })
    }

    fn set_runtime_values(&self, collection: CollectionId, values: RuntimeValues) -> StoreFuture<()> {
        self.call(Call::PrefsSetRuntimeValues { collection, values })
    }
}

impl HistoryStore for BridgeStore {
    fn add(&self, response: HttpResponse, keep: usize) -> StoreFuture<HttpResponse> {
        self.call(Call::HistoryAdd {
            response: Box::new(response),
            keep,
        })
    }
    fn recent(&self, collection: CollectionId, limit: usize) -> StoreFuture<Vec<HttpResponse>> {
        self.call(Call::HistoryRecent { collection, limit })
    }
    fn list(&self, collection: CollectionId, api: ItemId) -> StoreFuture<Vec<HttpResponse>> {
        self.call(Call::HistoryList { collection, api })
    }
    fn summaries(&self, collection: CollectionId, api: ItemId) -> StoreFuture<Vec<HttpResponse>> {
        self.call(Call::HistorySummaries { collection, api })
    }
    fn get(&self, collection: CollectionId, api: ItemId, id: String) -> StoreFuture<HttpResponse> {
        self.call(Call::HistoryGet { collection, api, id })
    }
    fn latest(&self, collection: CollectionId, apis: Vec<ItemId>) -> StoreFuture<Vec<HttpResponse>> {
        self.call(Call::HistoryLatest { collection, apis })
    }
    fn clear(&self, collection: CollectionId, api: ItemId) -> StoreFuture<()> {
        self.call(Call::HistoryClear { collection, api })
    }

    fn clear_all(&self) -> StoreFuture<()> {
        self.call(Call::HistoryClearAll)
    }
}

impl RunRecordStore for BridgeStore {
    fn add(&self, record: RunRecord, keep: usize) -> StoreFuture<RunRecord> {
        self.call(Call::RunsAdd {
            record: Box::new(record),
            keep,
        })
    }

    fn summaries(&self, collection: CollectionId, monitor: Option<String>) -> StoreFuture<Vec<RunRecord>> {
        self.call(Call::RunsSummaries { collection, monitor })
    }

    fn get(&self, collection: CollectionId, id: String) -> StoreFuture<RunRecord> {
        self.call(Call::RunsGet { collection, id })
    }
}

impl VersionStore for BridgeStore {
    fn versions(&self, collection: CollectionId) -> StoreFuture<Vec<ProjectVersion>> {
        self.call(Call::VersionsList { collection })
    }
    fn version(&self, collection: CollectionId, id: String) -> StoreFuture<ProjectConfig> {
        self.call(Call::VersionsGet { collection, id })
    }
    fn mirror_unpushed(&self, collection: CollectionId) -> StoreFuture<Vec<u64>> {
        self.call(Call::VersionsMirrorUnpushed { collection })
    }
}

impl MonitorStore for BridgeStore {
    fn load(&self, collection: CollectionId) -> StoreFuture<MonitorsSnapshot> {
        self.call(Call::MonitorsLoad { collection })
    }
    fn create(&self, collection: CollectionId, input: MonitorInput) -> StoreFuture<Monitor> {
        self.call(Call::MonitorsCreate { collection, input })
    }
    fn update(&self, collection: CollectionId, id: String, input: MonitorInput) -> StoreFuture<Monitor> {
        self.call(Call::MonitorsUpdate { collection, id, input })
    }
    fn delete(&self, collection: CollectionId, id: String) -> StoreFuture<()> {
        self.call(Call::MonitorsDelete { collection, id })
    }
    fn trigger(&self, collection: CollectionId, id: String) -> StoreFuture<RunRecord> {
        self.call(Call::MonitorsTrigger { collection, id })
    }
    fn create_channel(&self, collection: CollectionId, input: ChannelInput) -> StoreFuture<NotificationChannel> {
        self.call(Call::ChannelsCreate { collection, input })
    }
    fn update_channel(
        &self,
        collection: CollectionId,
        id: String,
        input: ChannelInput,
    ) -> StoreFuture<NotificationChannel> {
        self.call(Call::ChannelsUpdate { collection, id, input })
    }
    fn delete_channel(&self, collection: CollectionId, id: String) -> StoreFuture<()> {
        self.call(Call::ChannelsDelete { collection, id })
    }
}

impl CommentStore for BridgeStore {
    fn list_comments(&self, collection: CollectionId, api: ItemId) -> StoreFuture<Vec<ApiComment>> {
        self.call(Call::CommentsList { collection, api })
    }

    fn comment_counts(&self, collection: CollectionId) -> StoreFuture<BTreeMap<ItemId, u32>> {
        self.call(Call::CommentsCounts { collection })
    }

    fn add_comment(&self, input: NewComment) -> StoreFuture<ApiComment> {
        self.call(Call::CommentsAdd { input })
    }

    fn delete_comment(&self, collection: CollectionId, comment_id: String) -> StoreFuture<()> {
        self.call(Call::CommentsDelete { collection, comment_id })
    }

    fn mentionable_accounts(&self, collection: CollectionId) -> StoreFuture<Vec<MentionAccount>> {
        self.call(Call::CommentsMentionable { collection })
    }

    fn unread_mentions(&self) -> StoreFuture<Vec<CommentMention>> {
        self.call(Call::CommentsUnreadMentions)
    }

    fn mark_mentions_read(&self, ids: Vec<String>) -> StoreFuture<()> {
        self.call(Call::CommentsMarkMentionsRead { ids })
    }
}

impl ReviewStore for BridgeStore {
    fn list_reviews(&self, collection: CollectionId) -> StoreFuture<Vec<ChangeReviewSummary>> {
        self.call(Call::ReviewsList { collection })
    }

    fn get_review(&self, collection: CollectionId, id: String) -> StoreFuture<ChangeReview> {
        self.call(Call::ReviewsGet { collection, id })
    }

    fn submit_review(&self, input: NewChangeReview) -> StoreFuture<ChangeReviewSummary> {
        self.call(Call::ReviewsSubmit { input: Box::new(input) })
    }

    fn approve_review(&self, collection: CollectionId, id: String, note: String) -> StoreFuture<u64> {
        self.call(Call::ReviewsApprove { collection, id, note })
    }

    fn reject_review(&self, collection: CollectionId, id: String, note: String) -> StoreFuture<ChangeReviewSummary> {
        self.call(Call::ReviewsReject { collection, id, note })
    }

    fn withdraw_review(&self, collection: CollectionId, id: String) -> StoreFuture<ChangeReviewSummary> {
        self.call(Call::ReviewsWithdraw { collection, id })
    }
}

impl CookieStore for BridgeStore {
    fn list(&self, scope: CookieScope) -> StoreFuture<Vec<Cookie>> {
        let call = match scope {
            CookieScope::Shared => Call::CookiesList,
            CookieScope::Project(collection) => Call::CookiesListProject { collection },
        };
        self.call(call)
    }
    fn put(&self, scope: CookieScope, cookies: Vec<Cookie>) -> StoreFuture<()> {
        self.call(Call::CookiesPut { scope, cookies })
    }
    fn delete(&self, scope: CookieScope, domain: String, path: String, name: String) -> StoreFuture<()> {
        self.call(Call::CookiesDelete {
            scope,
            domain,
            path,
            name,
        })
    }
    fn clear(&self, scope: CookieScope) -> StoreFuture<()> {
        let call = match scope {
            CookieScope::Shared => Call::CookiesClear,
            CookieScope::Project(collection) => Call::CookiesClearProject { collection },
        };
        self.call(call)
    }
}
