//! One account's view of the store (§9.3): what it may see and change.
//!
//! Every call first works out the account's role on the project it names.
//! None at all is "not found" — whether the project exists is not the
//! account's to learn — and too little is "forbidden". A change to a
//! project's tree takes the project's row first ([`sql::COLLECTION_LOCK`]),
//! so two changes cannot plan from the same lists.

use crate::sql::{self, Dialect};
use crate::{SqlStore, db, new_id, now, rows};
use cyberapi_core::access::{CollectionRole, TeamRole, effective_role};
use cyberapi_core::model::{
    Collection, Environment, Folder, FolderSettings, ProjectSettings, Variable, VariableCategory,
};
use cyberapi_core::sync::{ApiHead, KEPT_VERSIONS, ProjectConfig, ProjectOutline, ProjectVersion};
use cyberapi_core::tree::TreeData;
use cyberapi_core::{AccountId, CollectionId, EnvironmentId, ItemId, TeamId, Timestamp, VariableId};
use cyberapi_store::rules::{known_environment, required_name};
use cyberapi_store::{CollectionEdit, CollectionStore, Entity, NewCollection, StoreError, StoreFuture, VersionStore};
use serde::Serialize;
use serde::de::DeserializeOwned;
use sqlx::{AnyConnection, AnyPool, Row as _};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;

/// Variables as read from their table, each with its environment (#61).
pub(crate) fn in_environments(
    variables: Vec<Option<Variable>>,
    environments: &HashMap<String, EnvironmentId>,
) -> Vec<Variable> {
    variables
        .into_iter()
        .flatten()
        .map(|variable| Variable {
            environment: environments.get(variable.id.as_str()).cloned(),
            ..variable
        })
        .collect()
}

/// A project's online documentation when an editor has published it.
/// `None` when the project is missing or still private: those two are not
/// told apart, so an address does not reveal a private project.
pub struct PublishedDocs {
    pub collection: Collection,
    pub tree: TreeData,
    pub environments: Vec<Environment>,
    pub variables: Vec<Variable>,
}

/// What [`published_docs`] found. A private project and a missing one are
/// the same answer, so an address does not reveal a private project.
pub enum PublishedFetch {
    NotPublished,
    /// Public, and the caller asked not to read the tree. `revision` is
    /// enough for a `304` or a rendered page kept from last time.
    Revision(u64),
    Ready(Box<PublishedDocs>),
}

/// The published page, read without an account. One settings lookup when
/// the project is private. `want_body` sees the project after that check
/// and decides whether the tree, variables and environments are read.
pub(crate) async fn published_docs(
    store: &SqlStore,
    id: &CollectionId,
    want_body: impl FnOnce(&Collection) -> bool + Send,
) -> Result<PublishedFetch, StoreError> {
    let reader = Scoped::new(store.clone(), AccountId::new("published-docs"));
    let mut conn = reader.pool.acquire().await.map_err(db)?;
    let settings: ProjectSettings = sqlx::query(reader.dialect.sql(sql::PROJECT_SETTINGS_OF))
        .bind(id.as_str().to_string())
        .fetch_optional(&mut *conn)
        .await
        .map_err(db)?
        .map(|row| rows::text(&row, 0))
        .transpose()?
        .map(|text| settings_of(&text))
        .unwrap_or_default();
    if !settings.public_docs {
        return Ok(PublishedFetch::NotPublished);
    }
    let Some(row) = sqlx::query(reader.dialect.sql(sql::COLLECTION_GET))
        .bind(id.as_str().to_string())
        .fetch_optional(&mut *conn)
        .await
        .map_err(db)?
    else {
        return Ok(PublishedFetch::NotPublished);
    };
    let mut collection = rows::collection(&row, 0)?;
    collection.role = CollectionRole::Viewer;
    if !want_body(&collection) {
        return Ok(PublishedFetch::Revision(collection.revision));
    }
    let tree = reader.tree_data(&mut conn, id).await?;
    let found = sqlx::query(reader.dialect.sql(sql::VARIABLES_OF))
        .bind(id.as_str().to_string())
        .bind(VariableCategory::Environment.as_str())
        .fetch_all(&mut *conn)
        .await
        .map_err(db)?;
    let found = found.iter().map(rows::variable).collect::<Result<Vec<_>, _>>()?;
    let mut variables = in_environments(found, &reader.variable_environments(&mut conn, id).await?);
    variables.sort_by(|one, other| one.name.cmp(&other.name));
    let environments = reader.environments_of(&mut conn, id).await?;
    Ok(PublishedFetch::Ready(Box::new(PublishedDocs {
        collection,
        tree,
        environments,
        variables,
    })))
}

/// A `settings` column (#66); one that cannot be read is none, as an
/// unreadable request is an empty one.
pub(crate) fn settings_of<T: DeserializeOwned + Default>(text: &str) -> T {
    serde_json::from_str(text).unwrap_or_default()
}

pub(crate) fn workspace_scope(collection: &CollectionId) -> String {
    format!("workspace/{collection}")
}

pub(crate) const APP_SCOPE: &str = "app";
/// C4: the account's OAuth tokens, a document beside its settings.
pub(crate) const OAUTH_SCOPE: &str = "oauth-tokens";

/// D3: the account's values of a project's secret variables.
pub(crate) fn secrets_scope(collection: &CollectionId) -> String {
    format!("secrets/{collection}")
}

/// A5 / ADR 0003: the account's persisted session runtime variables.
pub(crate) fn runtime_scope(collection: &CollectionId) -> String {
    format!("runtime/{collection}")
}

#[derive(Clone)]
pub(crate) struct Scoped {
    pub(crate) store: SqlStore,
    pub(crate) pool: AnyPool,
    pub(crate) dialect: Dialect,
    pub(crate) account: AccountId,
    pub(crate) current_token_hash: Option<String>,
    pub(crate) queued_mirror: Arc<std::sync::atomic::AtomicBool>,
}

/// The ways an account reaches a project, as `(kind, role)` rows of
/// [`sql::ROLE_OF`] / [`sql::COLLECTIONS_VISIBLE`], folded into one role.
fn fold_roles<'a>(reached: impl IntoIterator<Item = (&'a str, &'a str)>) -> Option<CollectionRole> {
    let mut team: Option<TeamRole> = None;
    let mut grants = Vec::new();
    for (kind, role) in reached {
        if kind == "team" {
            team = team.max(TeamRole::parse(role));
        } else if let Some(role) = CollectionRole::parse(role) {
            grants.push(role);
        }
    }
    effective_role(team, grants)
}

impl Scoped {
    pub(crate) fn new(store: SqlStore, account: AccountId) -> Self {
        Self {
            pool: store.pool.clone(),
            dialect: store.dialect,
            store,
            account,
            current_token_hash: None,
            queued_mirror: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    pub(crate) fn with_session(store: SqlStore, account: AccountId, current_token_hash: String) -> Self {
        Self {
            current_token_hash: (!current_token_hash.is_empty()).then_some(current_token_hash),
            ..Self::new(store, account)
        }
    }

    pub(crate) fn run<T, F>(&self, work: impl FnOnce(Self) -> F) -> StoreFuture<T>
    where
        F: Future<Output = Result<T, StoreError>> + Send + 'static,
        T: Send + 'static,
    {
        let mut this = self.clone();
        this.queued_mirror = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let queued = this.queued_mirror.clone();
        let store = this.store.clone();
        let future = work(this);
        Box::pin(async move {
            let result = future.await;
            if result.is_ok() && queued.load(std::sync::atomic::Ordering::Acquire) {
                store.wake_git_mirror();
            }
            result
        })
    }

    pub(crate) fn account(&self) -> String {
        self.account.as_str().to_string()
    }

    async fn role_of(
        &self,
        conn: &mut AnyConnection,
        collection: &CollectionId,
    ) -> Result<Option<CollectionRole>, StoreError> {
        let (id, account) = (collection.as_str().to_string(), self.account());
        let found = sqlx::query(self.dialect.sql(sql::ROLE_OF))
            .bind(id.clone())
            .bind(account.clone())
            .bind(id.clone())
            .bind(account.clone())
            .bind(id)
            .bind(account)
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?;
        let reached: Vec<(String, String)> = found
            .iter()
            .map(|row| Ok((rows::text(row, 0)?, rows::text(row, 1)?)))
            .collect::<Result<_, StoreError>>()?;
        Ok(fold_roles(
            reached.iter().map(|(kind, role)| (kind.as_str(), role.as_str())),
        ))
    }

    /// The account's role on the project, when it is at least `needed`.
    pub(crate) async fn require(
        &self,
        conn: &mut AnyConnection,
        collection: &CollectionId,
        needed: CollectionRole,
    ) -> Result<CollectionRole, StoreError> {
        match self.role_of(conn, collection).await? {
            None => Err(StoreError::not_found(Entity::Collection, collection)),
            Some(role) if role < needed => Err(StoreError::Forbidden { needed }),
            Some(role) => Ok(role),
        }
    }

    pub(crate) async fn lock(&self, conn: &mut AnyConnection, collection: &CollectionId) -> Result<(), StoreError> {
        sqlx::query(self.dialect.sql(sql::COLLECTION_LOCK))
            .bind(collection.as_str().to_string())
            .fetch_optional(&mut *conn)
            .await
            .map_err(db)?;
        Ok(())
    }

    pub(crate) async fn touch(&self, conn: &mut AnyConnection, collection: &CollectionId) -> Result<(), StoreError> {
        sqlx::query(self.dialect.sql(sql::COLLECTION_TOUCH))
            .bind(now().to_rfc3339())
            .bind(collection.as_str().to_string())
            .execute(&mut *conn)
            .await
            .map_err(db)?;
        crate::git_mirror::enqueue_from_db(self, conn, collection).await?;
        Ok(())
    }

    pub(crate) async fn get_collection(
        &self,
        conn: &mut AnyConnection,
        id: &CollectionId,
        role: CollectionRole,
    ) -> Result<Collection, StoreError> {
        let row = sqlx::query(self.dialect.sql(sql::COLLECTION_GET))
            .bind(id.as_str().to_string())
            .fetch_optional(&mut *conn)
            .await
            .map_err(db)?
            .ok_or_else(|| StoreError::not_found(Entity::Collection, id))?;
        let mut collection = rows::collection(&row, 0)?;
        collection.role = role;
        Ok(collection)
    }

    /// The project's whole configuration, as a sync reads it.
    pub(crate) async fn config_of(
        &self,
        conn: &mut AnyConnection,
        collection: &CollectionId,
        name: String,
        description: String,
    ) -> Result<ProjectConfig, StoreError> {
        let tree = self.tree_data(conn, collection).await?;
        let variables = sqlx::query(self.dialect.sql(sql::VARIABLES_ALL_OF))
            .bind(collection.as_str().to_string())
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?
            .iter()
            .map(rows::variable)
            .collect::<Result<Vec<_>, _>>()?;
        let variables = in_environments(variables, &self.variable_environments(conn, collection).await?);
        let environments = self.environments_of(conn, collection).await?;
        Ok(ProjectConfig {
            name,
            description,
            folders: tree.folders,
            apis: tree.apis,
            top_order: tree.top_order,
            variables,
            settings: tree.settings,
            environments,
        })
    }

    pub(crate) async fn outline_of(
        &self,
        conn: &mut AnyConnection,
        collection: &CollectionId,
        name: String,
        description: String,
    ) -> Result<ProjectOutline, StoreError> {
        let (folders, top_order, settings) = self.tree_frame(conn, collection).await?;
        let apis = self.api_heads(conn, collection).await?;
        let variables = sqlx::query(self.dialect.sql(sql::VARIABLES_ALL_OF))
            .bind(collection.as_str().to_string())
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?
            .iter()
            .map(rows::variable)
            .collect::<Result<Vec<_>, _>>()?;
        let variables = in_environments(variables, &self.variable_environments(conn, collection).await?);
        let environments = self.environments_of(conn, collection).await?;
        Ok(ProjectOutline {
            name,
            description,
            folders,
            apis,
            top_order,
            variables,
            settings,
            environments,
        })
    }

    /// G4: the project as it is, kept as a version before it is replaced
    /// whole, by this account; the oldest beyond `KEPT_VERSIONS` go. An
    /// empty one — a project made to be uploaded into — is not kept.
    /// G4: `current` as it is, kept as a version unless it is empty; what
    /// it is, for what replaces it to be told apart from it.
    pub(crate) async fn keep_version(
        &self,
        conn: &mut AnyConnection,
        current: &Collection,
        fallback_actor: Option<&str>,
    ) -> Result<(ProjectConfig, Option<String>, String), StoreError> {
        let collection = &current.id;
        let config = self
            .config_of(conn, collection, current.name.clone(), current.description.clone())
            .await?;
        let (by, actor) = match sqlx::query(self.dialect.sql(sql::ACCOUNT_INFO))
            .bind(self.account())
            .fetch_optional(&mut *conn)
            .await
            .map_err(db)?
        {
            Some(row) => {
                let name = rows::text(&row, 1)?;
                let display = rows::text(&row, 2)?;
                let actor = if display.trim().is_empty() {
                    name.clone()
                } else {
                    display
                };
                (name, actor)
            }
            None => {
                let fallback = fallback_actor.unwrap_or_default();
                (fallback.to_string(), fallback.to_string())
            }
        };
        if config.is_empty() {
            return Ok((config, None, actor));
        }
        let version_id = new_id();
        sqlx::query(self.dialect.sql(sql::VERSION_INSERT))
            .bind(version_id.clone())
            .bind(collection.as_str().to_string())
            .bind(current.revision as i64)
            .bind(now().to_rfc3339())
            .bind(by)
            .bind(config.folders.len() as i32)
            .bind(config.apis.len() as i32)
            .bind(serde_json::to_string(&config).map_err(db)?)
            .execute(&mut *conn)
            .await
            .map_err(db)?;
        let oldest_kept = sqlx::query(self.dialect.sql(sql::VERSION_OLDEST_KEPT))
            .bind(collection.as_str().to_string())
            .bind(KEPT_VERSIONS as i64 - 1)
            .fetch_optional(&mut *conn)
            .await
            .map_err(db)?;
        if let Some(row) = oldest_kept {
            sqlx::query(self.dialect.sql(sql::VERSIONS_TRIM))
                .bind(collection.as_str().to_string())
                .bind(row.try_get::<i64, _>(0).map_err(db)?)
                .execute(&mut *conn)
                .await
                .map_err(db)?;
        }
        Ok((config, Some(version_id), actor))
    }

    pub(crate) async fn tree_frame(
        &self,
        conn: &mut AnyConnection,
        collection: &CollectionId,
    ) -> Result<(Vec<Folder>, Vec<ItemId>, ProjectSettings), StoreError> {
        let id = collection.as_str().to_string();
        let mut folders: Vec<Folder> = sqlx::query(self.dialect.sql(sql::FOLDERS_OF))
            .bind(id.clone())
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?
            .iter()
            .map(rows::folder)
            .collect::<Result<_, _>>()?;
        // What the folders set (#66), kept beside them.
        let mut settings: HashMap<String, FolderSettings> = sqlx::query(self.dialect.sql(sql::FOLDER_SETTINGS_OF))
            .bind(id.clone())
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?
            .iter()
            .map(|row| Ok((rows::text(row, 0)?, settings_of(&rows::text(row, 1)?))))
            .collect::<Result<_, StoreError>>()?;
        for folder in &mut folders {
            if let Some(own) = settings.remove(folder.id.as_str()) {
                folder.settings = own;
            }
        }
        let project = self.project_settings_of(conn, collection).await?;
        let top_order = match sqlx::query(self.dialect.sql(sql::TOP_ORDER_OF))
            .bind(id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(db)?
        {
            Some(row) => serde_json::from_str(&rows::text(&row, 0)?).unwrap_or_default(),
            None => Vec::new(),
        };
        Ok((folders, top_order, project))
    }

    pub(crate) async fn tree_data(
        &self,
        conn: &mut AnyConnection,
        collection: &CollectionId,
    ) -> Result<TreeData, StoreError> {
        let (folders, top_order, settings) = self.tree_frame(conn, collection).await?;
        let apis = sqlx::query(self.dialect.sql(sql::APIS_OF))
            .bind(collection.as_str().to_string())
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?
            .iter()
            .map(rows::api)
            .collect::<Result<_, _>>()?;
        Ok(TreeData {
            folders,
            apis,
            top_order,
            settings,
        })
    }

    pub(crate) async fn tree_skeleton(
        &self,
        conn: &mut AnyConnection,
        collection: &CollectionId,
    ) -> Result<TreeData, StoreError> {
        let id = collection.as_str().to_string();
        let folders: Vec<Folder> = sqlx::query(self.dialect.sql(sql::FOLDERS_OF))
            .bind(id.clone())
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?
            .iter()
            .map(rows::folder)
            .collect::<Result<_, _>>()?;
        let api_ids: Vec<ItemId> = sqlx::query(self.dialect.sql(sql::API_IDS_OF))
            .bind(id.clone())
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?
            .iter()
            .map(|row| Ok(ItemId::new(rows::text(row, 0)?)))
            .collect::<Result<_, StoreError>>()?;
        let top_order = match sqlx::query(self.dialect.sql(sql::TOP_ORDER_OF))
            .bind(id)
            .fetch_optional(&mut *conn)
            .await
            .map_err(db)?
        {
            Some(row) => serde_json::from_str(&rows::text(&row, 0)?).unwrap_or_default(),
            None => Vec::new(),
        };
        Ok(TreeData::from_skeleton(folders, api_ids, top_order))
    }

    async fn api_heads(&self, conn: &mut AnyConnection, collection: &CollectionId) -> Result<Vec<ApiHead>, StoreError> {
        sqlx::query(self.dialect.pick(&sql::API_HEADS))
            .bind(collection.as_str().to_string())
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?
            .iter()
            .map(rows::api_head)
            .collect()
    }

    /// A project's named environments (#61), in its order.
    pub(crate) async fn environments_of(
        &self,
        conn: &mut AnyConnection,
        collection: &CollectionId,
    ) -> Result<Vec<Environment>, StoreError> {
        sqlx::query(self.dialect.sql(sql::ENVIRONMENTS_OF))
            .bind(collection.as_str().to_string())
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?
            .iter()
            .map(rows::environment)
            .collect()
    }

    /// `id`, if any, is one of `collection`'s environments.
    pub(crate) async fn require_environment(
        &self,
        conn: &mut AnyConnection,
        collection: &CollectionId,
        id: Option<&EnvironmentId>,
    ) -> Result<(), StoreError> {
        match id {
            Some(id) => known_environment(&self.environments_of(conn, collection).await?, id),
            None => Ok(()),
        }
    }

    /// Which environment each of a project's variables is in, by id.
    pub(crate) async fn variable_environments(
        &self,
        conn: &mut AnyConnection,
        collection: &CollectionId,
    ) -> Result<HashMap<String, EnvironmentId>, StoreError> {
        sqlx::query(self.dialect.sql(sql::VARIABLE_ENVIRONMENTS_OF))
            .bind(collection.as_str().to_string())
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?
            .iter()
            .map(|row| Ok((rows::text(row, 0)?, EnvironmentId::new(rows::text(row, 1)?))))
            .collect()
    }

    /// Which environment a variable is in (#61): a row while it is in one.
    pub(crate) async fn write_variable_environment(
        &self,
        conn: &mut AnyConnection,
        collection: &CollectionId,
        variable: &VariableId,
        environment: Option<&EnvironmentId>,
    ) -> Result<(), StoreError> {
        sqlx::query(self.dialect.sql(sql::VARIABLE_ENVIRONMENT_DELETE))
            .bind(variable.as_str().to_string())
            .execute(&mut *conn)
            .await
            .map_err(db)?;
        if let Some(environment) = environment {
            sqlx::query(self.dialect.sql(sql::VARIABLE_ENVIRONMENT_INSERT))
                .bind(variable.as_str().to_string())
                .bind(collection.as_str().to_string())
                .bind(environment.as_str().to_string())
                .execute(&mut *conn)
                .await
                .map_err(db)?;
        }
        Ok(())
    }

    /// Writes `environments` as `collection`'s, in their order.
    pub(crate) async fn insert_environments(
        &self,
        conn: &mut AnyConnection,
        collection: &CollectionId,
        environments: &[Environment],
    ) -> Result<(), StoreError> {
        for (place, environment) in environments.iter().enumerate() {
            sqlx::query(self.dialect.sql(sql::ENVIRONMENT_INSERT))
                .bind(environment.id.as_str().to_string())
                .bind(collection.as_str().to_string())
                .bind(environment.name.clone())
                .bind(i64::try_from(place).unwrap_or(i64::MAX))
                .bind(environment.created_at.to_rfc3339())
                .bind(environment.updated_at.to_rfc3339())
                .execute(&mut *conn)
                .await
                .map_err(db)?;
        }
        Ok(())
    }

    pub(crate) async fn read_doc<T: DeserializeOwned + Default>(
        &self,
        conn: &mut AnyConnection,
        scope: &str,
    ) -> Result<T, StoreError> {
        let row = sqlx::query(self.dialect.sql(sql::PREF_GET))
            .bind(self.account())
            .bind(scope.to_string())
            .fetch_optional(&mut *conn)
            .await
            .map_err(db)?;
        Ok(match row {
            Some(row) => serde_json::from_str(&rows::text(&row, 0)?).unwrap_or_default(),
            None => T::default(),
        })
    }

    pub(crate) async fn write_doc(
        &self,
        conn: &mut AnyConnection,
        scope: &str,
        doc: &impl Serialize,
    ) -> Result<(), StoreError> {
        sqlx::query(self.dialect.pick(&sql::PREF_UPSERT))
            .bind(self.account())
            .bind(scope.to_string())
            .bind(serde_json::to_string(doc).map_err(db)?)
            .execute(&mut *conn)
            .await
            .map_err(db)?;
        Ok(())
    }

    /// The projects the reader can see, each with the reader's role, in the
    /// order they were made.
    async fn visible(&self) -> Result<Vec<Collection>, StoreError> {
        let account = self.account();
        let found = sqlx::query(self.dialect.sql(sql::COLLECTIONS_VISIBLE))
            .bind(account.clone())
            .bind(account.clone())
            .bind(account)
            .fetch_all(&self.pool)
            .await
            .map_err(db)?;
        // One row per way the project is reached; fold them, keeping the
        // order projects were made in.
        let mut order: Vec<CollectionId> = Vec::new();
        let mut reached: HashMap<CollectionId, (Collection, Vec<(String, String)>)> = HashMap::new();
        for row in &found {
            let collection = rows::collection(row, 1)?;
            let way = (rows::text(row, 8)?, rows::text(row, 9)?);
            let entry = reached.entry(collection.id.clone()).or_insert_with(|| {
                order.push(collection.id.clone());
                (collection, Vec::new())
            });
            entry.1.push(way);
        }
        Ok(order
            .into_iter()
            .filter_map(|id| reached.remove(&id))
            .filter_map(|(mut collection, ways)| {
                collection.role = fold_roles(ways.iter().map(|(k, r)| (k.as_str(), r.as_str())))?;
                Some(collection)
            })
            .collect())
    }
}

impl CollectionStore for Scoped {
    fn list(&self) -> StoreFuture<Vec<Collection>> {
        self.run(|this| async move { this.visible().await })
    }

    fn api_counts(&self) -> StoreFuture<BTreeMap<CollectionId, usize>> {
        self.run(|this| async move {
            let visible: HashSet<CollectionId> = this.visible().await?.into_iter().map(|c| c.id).collect();
            let account = this.account();
            let found = sqlx::query(this.dialect.sql(sql::API_COUNTS))
                .bind(account.clone())
                .bind(account.clone())
                .bind(account)
                .fetch_all(&this.pool)
                .await
                .map_err(db)?;
            let mut counts = BTreeMap::new();
            for row in &found {
                let id = CollectionId::new(rows::text(row, 0)?);
                let count = usize::try_from(row.try_get::<i64, _>(1).map_err(db)?).unwrap_or_default();
                if visible.contains(&id) {
                    counts.insert(id, count);
                }
            }
            Ok(counts)
        })
    }

    fn get(&self, id: CollectionId) -> StoreFuture<Collection> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            let role = this.require(&mut conn, &id, CollectionRole::Viewer).await?;
            this.get_collection(&mut conn, &id, role).await
        })
    }

    /// In the given team, which the account must be in, or else in the
    /// account's own space.
    fn create(&self, input: NewCollection) -> StoreFuture<Collection> {
        self.run(|this| async move {
            let name = required_name(&input.name)?;
            let mut tx = this.pool.begin().await.map_err(db)?;
            let team = match input.owner {
                Some(team) => team,
                None => {
                    let row = sqlx::query(this.dialect.sql(sql::PERSONAL_TEAM))
                        .bind(this.account())
                        .fetch_optional(&mut *tx)
                        .await
                        .map_err(db)?
                        .ok_or_else(|| StoreError::not_found(Entity::Team, "personal space"))?;
                    TeamId::new(rows::text(&row, 0)?)
                }
            };
            let team_role = sqlx::query(this.dialect.sql(sql::TEAM_ROLE))
                .bind(team.as_str().to_string())
                .bind(this.account())
                .fetch_optional(&mut *tx)
                .await
                .map_err(db)?
                .map(|row| rows::text(&row, 0))
                .transpose()?
                .and_then(|role| TeamRole::parse(&role))
                .ok_or_else(|| StoreError::not_found(Entity::Team, &team))?;
            // G1: an id given is kept, unless a project has it — any
            // project, seen by this account or not.
            if let Some(id) = &input.id {
                let taken = sqlx::query(this.dialect.sql(sql::COLLECTION_EXISTS))
                    .bind(id.as_str().to_string())
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(db)?;
                if taken.is_some() {
                    return Err(StoreError::IdTaken { id: id.to_string() });
                }
            }
            let at = now();
            let collection = Collection {
                id: input.id.unwrap_or_else(|| CollectionId::new(new_id())),
                name,
                description: input.description,
                created_at: at,
                updated_at: at,
                revision: 0,
                owner: Some(team.clone()),
                role: team_role.on_team_projects(),
            };
            sqlx::query(this.dialect.sql(sql::COLLECTION_INSERT))
                .bind(collection.id.as_str().to_string())
                .bind(team.as_str().to_string())
                .bind(collection.name.clone())
                .bind(collection.description.clone())
                .bind(at.to_rfc3339())
                .bind(at.to_rfc3339())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            tx.commit().await.map_err(db)?;
            Ok(collection)
        })
    }

    fn update(&self, id: CollectionId, edit: CollectionEdit) -> StoreFuture<Collection> {
        self.run(|this| async move {
            let name = required_name(&edit.name)?;
            let mut tx = this.pool.begin().await.map_err(db)?;
            let role = this.require(&mut tx, &id, CollectionRole::Manager).await?;
            sqlx::query(this.dialect.sql(sql::COLLECTION_UPDATE))
                .bind(name)
                .bind(edit.description)
                .bind(now().to_rfc3339())
                .bind(id.as_str().to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            let collection = this.get_collection(&mut tx, &id, role).await?;
            crate::git_mirror::enqueue_from_db(&this, &mut tx, &id).await?;
            tx.commit().await.map_err(db)?;
            Ok(collection)
        })
    }

    /// The database takes the project's tree, variables and grants with it;
    /// every account's workspace state goes here.
    fn delete(&self, id: CollectionId) -> StoreFuture<()> {
        self.run(|this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &id, CollectionRole::Manager).await?;
            crate::git_mirror::enqueue_delete(&this, &mut tx, &id).await?;
            for scope in [workspace_scope(&id), secrets_scope(&id), runtime_scope(&id)] {
                sqlx::query(this.dialect.sql(sql::PREFS_DELETE_SCOPE))
                    .bind(scope)
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
            }
            sqlx::query(this.dialect.sql(sql::COOKIES_DELETE_COLLECTION))
                .bind(id.as_str().to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            sqlx::query(this.dialect.sql(sql::REVIEWS_DELETE_COLLECTION))
                .bind(id.as_str().to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            sqlx::query(this.dialect.sql(sql::COLLECTION_DELETE))
                .bind(id.as_str().to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            tx.commit().await.map_err(db)
        })
    }
}

/// G4: a project's versions; a viewer reads them.
impl VersionStore for Scoped {
    fn versions(&self, collection: CollectionId) -> StoreFuture<Vec<ProjectVersion>> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            let unpushed: HashSet<u64> = crate::git_mirror::unpushed_revisions(&mut conn, this.dialect, &collection)
                .await?
                .into_iter()
                .collect();
            sqlx::query(this.dialect.sql(sql::VERSIONS_OF))
                .bind(collection.as_str().to_string())
                .fetch_all(&mut *conn)
                .await
                .map_err(db)?
                .iter()
                .map(|row| {
                    let revision = row.try_get::<i64, _>(1).map_err(db)?.max(0) as u64;
                    Ok(ProjectVersion {
                        id: rows::text(row, 0)?,
                        revision,
                        saved_at: Timestamp::parse_lenient(&rows::text(row, 2)?),
                        by: rows::text(row, 3)?,
                        folders: row.try_get::<i32, _>(4).map_err(db)?.max(0) as u32,
                        apis: row.try_get::<i32, _>(5).map_err(db)?.max(0) as u32,
                        mirror_unpushed: unpushed.contains(&revision),
                    })
                })
                .collect()
        })
    }

    fn version(&self, collection: CollectionId, id: String) -> StoreFuture<ProjectConfig> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            let row = sqlx::query(this.dialect.sql(sql::VERSION_DOC))
                .bind(collection.as_str().to_string())
                .bind(id.clone())
                .fetch_optional(&mut *conn)
                .await
                .map_err(db)?
                .ok_or_else(|| StoreError::not_found(Entity::Collection, &id))?;
            serde_json::from_str(&rows::text(&row, 0)?).map_err(db)
        })
    }

    fn mirror_unpushed(&self, collection: CollectionId) -> StoreFuture<Vec<u64>> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            crate::git_mirror::unpushed_revisions(&mut conn, this.dialect, &collection).await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ways_in_fold_to_the_strongest() {
        assert_eq!(fold_roles([]), None);
        assert_eq!(fold_roles([("team", "member")]), Some(CollectionRole::Editor));
        assert_eq!(
            fold_roles([("team", "member"), ("grant", "manager")]),
            Some(CollectionRole::Manager)
        );
        assert_eq!(
            fold_roles([("grant", "viewer"), ("grant", "bogus")]),
            Some(CollectionRole::Viewer)
        );
    }
}
