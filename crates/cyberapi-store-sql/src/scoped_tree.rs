//! [`TreeStore`] implementation and full-project replace helpers for [`Scoped`].

use crate::scoped::Scoped;
use crate::sql;
use crate::{db, new_id, now, rows};
use cyberapi_core::access::CollectionRole;
use cyberapi_core::import::{ImportItem, assign_ids};
use cyberapi_core::model::{ApiCategory, ApiSetting, Collection, Folder, FolderSettings, HttpRequest, ProjectSettings};
use cyberapi_core::sync::{ConfigAt, OutlineAt, ProjectChanges, ProjectConfig};
use cyberapi_core::tree::{Placement, Removal, TreeChange, TreeData};
use cyberapi_core::versions::ChangeSummary;
use cyberapi_core::{CollectionId, ItemId, Timestamp};
use cyberapi_store::rules::{project_config, required_name};
use cyberapi_store::{Entity, Imported, Inserted, Refusal, StoreError, StoreFuture, TreeStore, merge_changes};
use sqlx::AnyConnection;
use std::collections::{HashMap, HashSet};

impl TreeStore for Scoped {
    fn load(&self, collection: CollectionId) -> StoreFuture<TreeData> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            this.tree_data(&mut conn, &collection).await
        })
    }

    fn create_folder(
        &self,
        collection: CollectionId,
        parent: Option<ItemId>,
        name: String,
    ) -> StoreFuture<Inserted<Folder>> {
        self.run(|this| async move {
            let name = required_name(&name)?;
            let dialect = this.dialect;
            let owner = collection.clone();
            this.insert_item(collection, parent, async move |conn: &mut AnyConnection, id: ItemId| {
                let at = now();
                sqlx::query(dialect.sql(sql::FOLDER_INSERT))
                    .bind(id.as_str().to_string())
                    .bind(owner.as_str().to_string())
                    .bind(name.clone())
                    .bind("[]")
                    .bind(at.to_rfc3339())
                    .bind(at.to_rfc3339())
                    .execute(&mut *conn)
                    .await
                    .map_err(db)?;
                Ok(Folder {
                    id,
                    collection: owner,
                    name,
                    children: Vec::new(),
                    settings: Default::default(),
                    created_at: at,
                    updated_at: at,
                })
            })
            .await
        })
    }

    fn create_api(
        &self,
        collection: CollectionId,
        parent: Option<ItemId>,
        name: String,
    ) -> StoreFuture<Inserted<ApiSetting>> {
        self.run(|this| async move {
            let name = required_name(&name)?;
            let dialect = this.dialect;
            let owner = collection.clone();
            this.insert_item(collection, parent, async move |conn: &mut AnyConnection, id: ItemId| {
                let at = now();
                let request = HttpRequest::default();
                sqlx::query(dialect.sql(sql::API_INSERT))
                    .bind(id.as_str().to_string())
                    .bind(owner.as_str().to_string())
                    .bind(name.clone())
                    .bind("http")
                    .bind(request.to_json())
                    .bind(at.to_rfc3339())
                    .bind(at.to_rfc3339())
                    .execute(&mut *conn)
                    .await
                    .map_err(db)?;
                Ok(ApiSetting {
                    id,
                    collection: owner,
                    name,
                    category: ApiCategory::Http,
                    request,
                    created_at: at,
                    updated_at: at,
                })
            })
            .await
        })
    }

    fn rename(&self, collection: CollectionId, item: ItemId, name: String) -> StoreFuture<()> {
        self.run(|this| async move {
            let name = required_name(&name)?;
            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &collection, CollectionRole::Editor).await?;
            let at = now().to_rfc3339();
            let mut renamed = 0;
            for statement in [sql::FOLDER_RENAME, sql::API_RENAME] {
                renamed += sqlx::query(this.dialect.sql(statement))
                    .bind(name.clone())
                    .bind(at.clone())
                    .bind(item.as_str().to_string())
                    .bind(collection.as_str().to_string())
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?
                    .rows_affected();
            }
            if renamed == 0 {
                return Err(StoreError::not_found(Entity::Item, &item));
            }
            this.touch(&mut tx, &collection).await?;
            tx.commit().await.map_err(db)
        })
    }

    fn save_request(&self, collection: CollectionId, api: ItemId, request: HttpRequest) -> StoreFuture<ApiSetting> {
        self.run(|this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &collection, CollectionRole::Editor).await?;
            let saved = sqlx::query(this.dialect.sql(sql::API_SAVE))
                .bind(request.to_json())
                .bind(now().to_rfc3339())
                .bind(api.as_str().to_string())
                .bind(collection.as_str().to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            if saved.rows_affected() == 0 {
                return Err(StoreError::not_found(Entity::Api, &api));
            }
            let row = sqlx::query(this.dialect.sql(sql::API_GET))
                .bind(api.as_str().to_string())
                .bind(collection.as_str().to_string())
                .fetch_one(&mut *tx)
                .await
                .map_err(db)?;
            let found = rows::api(&row)?;
            this.touch(&mut tx, &collection).await?;
            tx.commit().await.map_err(db)?;
            Ok(found)
        })
    }

    fn set_folder_settings(
        &self,
        collection: CollectionId,
        folder: ItemId,
        settings: FolderSettings,
    ) -> StoreFuture<Folder> {
        self.run(|this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &collection, CollectionRole::Editor).await?;
            let touched = sqlx::query(this.dialect.sql(sql::FOLDER_TOUCH))
                .bind(now().to_rfc3339())
                .bind(folder.as_str().to_string())
                .bind(collection.as_str().to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            if touched.rows_affected() == 0 {
                return Err(StoreError::not_found(Entity::Item, &folder));
            }
            this.write_folder_settings(&mut tx, &collection, &folder, &settings)
                .await?;
            let row = sqlx::query(this.dialect.sql(sql::FOLDER_GET))
                .bind(folder.as_str().to_string())
                .bind(collection.as_str().to_string())
                .fetch_one(&mut *tx)
                .await
                .map_err(db)?;
            let found = rows::folder(&row)?;
            this.touch(&mut tx, &collection).await?;
            tx.commit().await.map_err(db)?;
            if settings.source.as_deref().is_some_and(|u| !u.trim().is_empty())
                && settings.source_auto_sync_minutes.is_some()
            {
                this.store.wake_source_sync();
            }
            Ok(Folder { settings, ..found })
        })
    }

    fn set_project_settings(&self, collection: CollectionId, settings: ProjectSettings) -> StoreFuture<()> {
        self.run(|this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            let role = this.require(&mut tx, &collection, CollectionRole::Editor).await?;
            this.lock(&mut tx, &collection).await?;
            if role < CollectionRole::Manager {
                let stored = this.project_settings_of(&mut tx, &collection).await?;
                if settings.restrict_delete_to_managers != stored.restrict_delete_to_managers
                    || settings.require_review_for_editors != stored.require_review_for_editors
                {
                    return Err(StoreError::Forbidden {
                        needed: CollectionRole::Manager,
                    });
                }
            }
            this.write_project_settings(&mut tx, &collection, &settings).await?;
            this.touch(&mut tx, &collection).await?;
            tx.commit().await.map_err(db)?;
            if settings
                .source
                .as_ref()
                .is_some_and(|s| !s.url.trim().is_empty() && s.auto_sync_minutes.is_some())
            {
                this.store.wake_source_sync();
            }
            Ok(())
        })
    }

    fn move_item(&self, collection: CollectionId, item: ItemId, to: Placement) -> StoreFuture<TreeChange> {
        self.run(|this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &collection, CollectionRole::Editor).await?;
            this.lock(&mut tx, &collection).await?;
            let change = this.tree_skeleton(&mut tx, &collection).await?.plan_move(&item, &to)?;
            this.write_change(&mut tx, &collection, &change).await?;
            this.touch(&mut tx, &collection).await?;
            tx.commit().await.map_err(db)?;
            Ok(change)
        })
    }

    fn import(
        &self,
        collection: CollectionId,
        parent: Option<ItemId>,
        items: Vec<ImportItem>,
    ) -> StoreFuture<Imported> {
        self.run(|this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &collection, CollectionRole::Editor).await?;
            this.lock(&mut tx, &collection).await?;
            let assigned = assign_ids(&items, &mut || ItemId::new(new_id()));
            let change = this
                .tree_skeleton(&mut tx, &collection)
                .await?
                .plan_import(&assigned.top, parent.as_ref())?;
            let at = now();
            let mut imported = Imported {
                change,
                ..Default::default()
            };
            for (id, name, children, settings) in assigned.folders {
                sqlx::query(this.dialect.sql(sql::FOLDER_INSERT))
                    .bind(id.as_str().to_string())
                    .bind(collection.as_str().to_string())
                    .bind(name.clone())
                    .bind(serde_json::to_string(&children).map_err(db)?)
                    .bind(at.to_rfc3339())
                    .bind(at.to_rfc3339())
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
                this.write_folder_settings(&mut tx, &collection, &id, &settings).await?;
                imported.folders.push(Folder {
                    id,
                    collection: collection.clone(),
                    name,
                    children,
                    settings,
                    created_at: at,
                    updated_at: at,
                });
            }
            for (id, name, request) in assigned.apis {
                sqlx::query(this.dialect.sql(sql::API_INSERT))
                    .bind(id.as_str().to_string())
                    .bind(collection.as_str().to_string())
                    .bind(name.clone())
                    .bind("http")
                    .bind(request.to_json())
                    .bind(at.to_rfc3339())
                    .bind(at.to_rfc3339())
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
                imported.apis.push(ApiSetting {
                    id,
                    collection: collection.clone(),
                    name,
                    category: ApiCategory::Http,
                    request,
                    created_at: at,
                    updated_at: at,
                });
            }
            this.write_change(&mut tx, &collection, &imported.change).await?;
            this.touch(&mut tx, &collection).await?;
            tx.commit().await.map_err(db)?;
            Ok(imported)
        })
    }

    fn delete(&self, collection: CollectionId, item: ItemId) -> StoreFuture<Removal> {
        self.run(|this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            let role = this.require(&mut tx, &collection, CollectionRole::Editor).await?;
            this.lock(&mut tx, &collection).await?;
            if role < CollectionRole::Manager
                && this
                    .project_settings_of(&mut tx, &collection)
                    .await?
                    .restrict_delete_to_managers
            {
                return Err(StoreError::Forbidden {
                    needed: CollectionRole::Manager,
                });
            }
            let removal = this.tree_skeleton(&mut tx, &collection).await?.plan_remove(&item)?;
            for gone in &removal.apis {
                sqlx::query(this.dialect.sql(sql::API_COMMENTS_DELETE_OF_API))
                    .bind(collection.as_str().to_string())
                    .bind(gone.as_str().to_string())
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
            }
            for (statement, ids) in [(sql::FOLDER_DELETE, &removal.folders), (sql::API_DELETE, &removal.apis)] {
                for id in ids {
                    sqlx::query(this.dialect.sql(statement))
                        .bind(id.as_str().to_string())
                        .bind(collection.as_str().to_string())
                        .execute(&mut *tx)
                        .await
                        .map_err(db)?;
                }
            }
            this.write_change(&mut tx, &collection, &removal.change).await?;
            this.touch(&mut tx, &collection).await?;
            tx.commit().await.map_err(db)?;
            Ok(removal)
        })
    }

    fn config(&self, collection: CollectionId) -> StoreFuture<ConfigAt> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            let role = this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            let found = this.get_collection(&mut conn, &collection, role).await?;
            let config = this
                .config_of(&mut conn, &collection, found.name, found.description)
                .await?;
            Ok(ConfigAt {
                revision: found.revision,
                config,
            })
        })
    }

    fn outline(&self, collection: CollectionId) -> StoreFuture<OutlineAt> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            let role = this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            let found = this.get_collection(&mut conn, &collection, role).await?;
            let outline = this
                .outline_of(&mut conn, &collection, found.name, found.description)
                .await?;
            Ok(OutlineAt {
                revision: found.revision,
                outline,
            })
        })
    }

    fn api(&self, collection: CollectionId, api: ItemId) -> StoreFuture<ApiSetting> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            sqlx::query(this.dialect.sql(sql::API_GET))
                .bind(api.as_str().to_string())
                .bind(collection.as_str().to_string())
                .fetch_optional(&mut *conn)
                .await
                .map_err(db)?
                .map(|row| rows::api(&row))
                .transpose()?
                .ok_or_else(|| StoreError::not_found(Entity::Api, &api))
        })
    }

    fn merge(&self, collection: CollectionId, changes: ProjectChanges, base: Option<u64>) -> StoreFuture<u64> {
        self.run(|this| async move {
            {
                let mut conn = this.pool.acquire().await.map_err(db)?;
                let role = this.require(&mut conn, &collection, CollectionRole::Editor).await?;
                if role < CollectionRole::Manager
                    && this
                        .project_settings_of(&mut conn, &collection)
                        .await?
                        .require_review_for_editors
                {
                    return Err(StoreError::Refused {
                        reason: Refusal::ReviewRequired,
                    });
                }
            }
            merge_changes(&this, collection, changes, base, now()).await
        })
    }

    fn replace(&self, collection: CollectionId, config: ProjectConfig, base: Option<u64>) -> StoreFuture<u64> {
        self.replace_inner(collection, config, base, Some(CollectionRole::Editor), None)
    }
}

impl Scoped {
    /// What a folder sets (#66): a row while it sets something, none after.
    pub(crate) async fn write_folder_settings(
        &self,
        conn: &mut AnyConnection,
        collection: &CollectionId,
        folder: &ItemId,
        settings: &FolderSettings,
    ) -> Result<(), StoreError> {
        if settings.is_empty() {
            sqlx::query(self.dialect.sql(sql::FOLDER_SETTINGS_DELETE))
                .bind(folder.as_str().to_string())
                .execute(&mut *conn)
                .await
                .map_err(db)?;
        } else {
            sqlx::query(self.dialect.pick(&sql::FOLDER_SETTINGS_UPSERT))
                .bind(folder.as_str().to_string())
                .bind(collection.as_str().to_string())
                .bind(serde_json::to_string(settings).map_err(db)?)
                .execute(&mut *conn)
                .await
                .map_err(db)?;
        }
        Ok(())
    }

    pub(crate) async fn project_settings_of(
        &self,
        conn: &mut AnyConnection,
        collection: &CollectionId,
    ) -> Result<ProjectSettings, StoreError> {
        Ok(sqlx::query(self.dialect.sql(sql::PROJECT_SETTINGS_OF))
            .bind(collection.as_str().to_string())
            .fetch_optional(&mut *conn)
            .await
            .map_err(db)?
            .map(|row| rows::text(&row, 0))
            .transpose()?
            .map(|text| crate::scoped::settings_of(&text))
            .unwrap_or_default())
    }

    /// What a project sets (#66), as [`Self::write_folder_settings`].
    pub(crate) async fn write_project_settings(
        &self,
        conn: &mut AnyConnection,
        collection: &CollectionId,
        settings: &ProjectSettings,
    ) -> Result<(), StoreError> {
        if settings.is_empty() {
            sqlx::query(self.dialect.sql(sql::PROJECT_SETTINGS_DELETE))
                .bind(collection.as_str().to_string())
                .execute(&mut *conn)
                .await
                .map_err(db)?;
        } else {
            sqlx::query(self.dialect.pick(&sql::PROJECT_SETTINGS_UPSERT))
                .bind(collection.as_str().to_string())
                .bind(serde_json::to_string(settings).map_err(db)?)
                .execute(&mut *conn)
                .await
                .map_err(db)?;
        }
        Ok(())
    }

    pub(crate) async fn write_change(
        &self,
        conn: &mut AnyConnection,
        collection: &CollectionId,
        change: &TreeChange,
    ) -> Result<(), StoreError> {
        for (id, children) in &change.folders {
            sqlx::query(self.dialect.sql(sql::FOLDER_SET_CHILDREN))
                .bind(serde_json::to_string(children).map_err(db)?)
                .bind(id.as_str().to_string())
                .bind(collection.as_str().to_string())
                .execute(&mut *conn)
                .await
                .map_err(db)?;
        }
        if let Some(top_order) = &change.top_order {
            sqlx::query(self.dialect.pick(&sql::TOP_ORDER_UPSERT))
                .bind(collection.as_str().to_string())
                .bind(serde_json::to_string(top_order).map_err(db)?)
                .execute(&mut *conn)
                .await
                .map_err(db)?;
        }
        Ok(())
    }

    /// Creates a folder or an API: the shared steps around the insert.
    async fn insert_item<T>(
        &self,
        collection: CollectionId,
        parent: Option<ItemId>,
        insert: impl AsyncFnOnce(&mut AnyConnection, ItemId) -> Result<T, StoreError>,
    ) -> Result<Inserted<T>, StoreError> {
        let mut tx = self.pool.begin().await.map_err(db)?;
        self.require(&mut tx, &collection, CollectionRole::Editor).await?;
        self.lock(&mut tx, &collection).await?;
        let id = ItemId::new(new_id());
        let change = self
            .tree_skeleton(&mut tx, &collection)
            .await?
            .plan_insert(&id, parent.as_ref())?;
        let item = insert(&mut tx, id).await?;
        self.write_change(&mut tx, &collection, &change).await?;
        self.touch(&mut tx, &collection).await?;
        tx.commit().await.map_err(db)?;
        Ok(Inserted { item, change })
    }

    pub(crate) fn replace_as_system(
        &self,
        collection: CollectionId,
        config: ProjectConfig,
        base: u64,
        actor: &'static str,
    ) -> StoreFuture<u64> {
        self.replace_inner(collection, config, Some(base), None, Some(actor))
    }

    fn replace_inner(
        &self,
        collection: CollectionId,
        config: ProjectConfig,
        base: Option<u64>,
        required_role: Option<CollectionRole>,
        system_actor: Option<&'static str>,
    ) -> StoreFuture<u64> {
        self.run(|this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            let role = match required_role {
                Some(needed) => this.require(&mut tx, &collection, needed).await?,
                None => CollectionRole::Manager,
            };
            this.lock(&mut tx, &collection).await?;
            let current = this.get_collection(&mut tx, &collection, role).await?;
            if role < CollectionRole::Manager
                && this
                    .project_settings_of(&mut tx, &collection)
                    .await?
                    .require_review_for_editors
            {
                return Err(StoreError::Refused {
                    reason: Refusal::ReviewRequired,
                });
            }
            let mut config = project_config(&collection, config)?;
            if role < CollectionRole::Manager {
                // An editor's sync carries the tree and the variables; the
                // name and description stay the managers'.
                config.name = current.name.clone();
                config.description = current.description.clone();
            }
            if let Some(base) = base
                && base != current.revision
            {
                return Err(StoreError::Stale {
                    base,
                    revision: current.revision,
                });
            }
            let committed = this
                .commit_config_in_tx(&mut tx, &collection, &current, &config, role, system_actor)
                .await?;
            let next_revision = committed.next_revision;
            tx.commit().await.map_err(db)?;
            this.finish_config_commit(collection, config, committed, system_actor.is_none());
            Ok(next_revision)
        })
    }

    pub(crate) async fn commit_config_in_tx(
        &self,
        tx: &mut AnyConnection,
        collection: &CollectionId,
        current: &Collection,
        config: &ProjectConfig,
        role: CollectionRole,
        system_actor: Option<&'static str>,
    ) -> Result<CommittedReplace, StoreError> {
        // G4: what it was, kept before it is replaced.
        let (before, version_id, actor) = self.keep_version(tx, current, system_actor).await?;
        check_replace_permissions(role, config, &before)?;
        let id = collection.as_str().to_string();
        self.check_replace_ids(tx, &id, config, &before).await?;
        self.rewrite_replace_items(tx, collection, &id, config, &before).await?;
        let synced_at = now();
        sqlx::query(self.dialect.sql(sql::COLLECTION_UPDATE))
            .bind(config.name.clone())
            .bind(config.description.clone())
            .bind(synced_at.to_rfc3339())
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        let next_revision = current.revision + 1;
        let summary = cyberapi_core::versions::changes(&before, config).summary();
        crate::git_mirror::enqueue_with_config(self, tx, collection, next_revision, config).await?;
        Ok(CommittedReplace {
            next_revision,
            version_id,
            actor,
            synced_at,
            summary,
        })
    }

    pub(crate) fn finish_config_commit(
        &self,
        collection: CollectionId,
        config: ProjectConfig,
        committed: CommittedReplace,
        allow_source_wake: bool,
    ) {
        if allow_source_wake && has_scheduled_source(&config) {
            self.store.wake_source_sync();
        }
        if !committed.summary.is_empty() {
            self.store.notify_project_synced(crate::ProjectSyncEvent {
                collection,
                project_name: config.name,
                actor: committed.actor,
                revision: committed.next_revision,
                version_id: committed.version_id,
                synced_at: committed.synced_at,
                summary: committed.summary,
            });
        }
    }

    async fn check_replace_ids(
        &self,
        tx: &mut AnyConnection,
        id: &str,
        config: &ProjectConfig,
        before: &ProjectConfig,
    ) -> Result<(), StoreError> {
        // PERF-7: only an id the project did not have may be another
        // project's; asked one at a time, a sync of a big project asked
        // for every item twice.
        let had_items: HashSet<&str> = before
            .folders
            .iter()
            .map(|folder| folder.id.as_str())
            .chain(before.apis.iter().map(|api| api.id.as_str()))
            .collect();
        let had_variables: HashSet<&str> = before.variables.iter().map(|variable| variable.id.as_str()).collect();
        let had_environments: HashSet<&str> = before
            .environments
            .iter()
            .map(|environment| environment.id.as_str())
            .collect();
        let items = config.folders.iter().map(|folder| folder.id.as_str());
        let items = items.chain(config.apis.iter().map(|api| api.id.as_str()));
        let owned = items
            .filter(|item| !had_items.contains(item))
            .map(|item| (item, [sql::FOLDER_OWNER, sql::API_OWNER].as_slice()))
            .chain(
                config
                    .variables
                    .iter()
                    .map(|variable| variable.id.as_str())
                    .filter(|variable| !had_variables.contains(variable))
                    .map(|variable| (variable, [sql::VARIABLE_OWNER].as_slice())),
            )
            .chain(
                config
                    .environments
                    .iter()
                    .map(|environment| environment.id.as_str())
                    .filter(|environment| !had_environments.contains(environment))
                    .map(|environment| (environment, [sql::ENVIRONMENT_OWNER].as_slice())),
            );
        for (item, statements) in owned {
            for statement in statements {
                let owner = sqlx::query(self.dialect.sql(statement))
                    .bind(item.to_string())
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(db)?
                    .map(|row| rows::text(&row, 0))
                    .transpose()?;
                if owner.is_some_and(|owner| owner != id) {
                    return Err(StoreError::IdTaken { id: item.to_string() });
                }
            }
        }
        Ok(())
    }

    async fn rewrite_replace_items(
        &self,
        tx: &mut AnyConnection,
        collection: &CollectionId,
        id: &str,
        config: &ProjectConfig,
        before: &ProjectConfig,
    ) -> Result<(), StoreError> {
        let had: HashMap<&str, &ApiSetting> = before.apis.iter().map(|api| (api.id.as_str(), api)).collect();
        let staying: HashSet<&str> = config.apis.iter().map(|api| api.id.as_str()).collect();
        // An API that goes takes its responses and comments with it;
        // surviving APIs keep theirs across `replace`.
        for gone in had.keys().filter(|api| !staying.contains(*api)) {
            sqlx::query(self.dialect.sql(sql::API_COMMENTS_DELETE_OF_API))
                .bind(id.to_string())
                .bind(gone.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            sqlx::query(self.dialect.sql(sql::API_DELETE))
                .bind(gone.to_string())
                .bind(id.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        }
        // A variable's environment row goes with it (ON DELETE CASCADE).
        for statement in [
            sql::FOLDERS_DELETE_OF,
            sql::VARIABLES_DELETE_OF,
            sql::ENVIRONMENTS_DELETE_OF,
        ] {
            sqlx::query(self.dialect.sql(statement))
                .bind(id.to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        }
        for folder in &config.folders {
            sqlx::query(self.dialect.sql(sql::FOLDER_INSERT))
                .bind(folder.id.as_str().to_string())
                .bind(id.to_string())
                .bind(folder.name.clone())
                .bind(serde_json::to_string(&folder.children).map_err(db)?)
                .bind(folder.created_at.to_rfc3339())
                .bind(folder.updated_at.to_rfc3339())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            // The rows of before went with their folders: one is
            // written only where the folder sets something.
            if !folder.settings.is_empty() {
                self.write_folder_settings(tx, collection, &folder.id, &folder.settings)
                    .await?;
            }
        }
        self.write_project_settings(tx, collection, &config.settings).await?;
        for api in &config.apis {
            if let Some(was) = had.get(api.id.as_str()) {
                // PERF-7: one as it was is not written again.
                if was.name == api.name
                    && was.request == api.request
                    && was.created_at == api.created_at
                    && was.updated_at == api.updated_at
                {
                    continue;
                }
                sqlx::query(self.dialect.sql(sql::API_REWRITE))
                    .bind(api.name.clone())
                    .bind("http")
                    .bind(api.request.to_json())
                    .bind(api.created_at.to_rfc3339())
                    .bind(api.updated_at.to_rfc3339())
                    .bind(api.id.as_str().to_string())
                    .bind(id.to_string())
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
            } else {
                sqlx::query(self.dialect.sql(sql::API_INSERT))
                    .bind(api.id.as_str().to_string())
                    .bind(id.to_string())
                    .bind(api.name.clone())
                    .bind("http")
                    .bind(api.request.to_json())
                    .bind(api.created_at.to_rfc3339())
                    .bind(api.updated_at.to_rfc3339())
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
            }
        }
        self.insert_environments(tx, collection, &config.environments).await?;
        self.rewrite_replace_variables(tx, id, &config.variables).await?;
        let top = TreeChange {
            top_order: Some(config.top_order.clone()),
            ..Default::default()
        };
        self.write_change(tx, collection, &top).await
    }

    async fn rewrite_replace_variables(
        &self,
        tx: &mut AnyConnection,
        id: &str,
        variables: &[cyberapi_core::model::Variable],
    ) -> Result<(), StoreError> {
        for variable in variables {
            sqlx::query(self.dialect.sql(sql::VARIABLE_INSERT))
                .bind(variable.id.as_str().to_string())
                .bind(id.to_string())
                .bind(variable.category.as_str())
                .bind(variable.name.clone())
                .bind(variable.value.clone())
                .bind(i32::from(variable.enabled))
                .bind(variable.created_at.to_rfc3339())
                .bind(variable.updated_at.to_rfc3339())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            // Its row of before went with it.
            if let Some(environment) = &variable.environment {
                sqlx::query(self.dialect.sql(sql::VARIABLE_ENVIRONMENT_INSERT))
                    .bind(variable.id.as_str().to_string())
                    .bind(id.to_string())
                    .bind(environment.as_str().to_string())
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
            }
        }
        Ok(())
    }
}

fn check_replace_permissions(
    role: CollectionRole,
    config: &ProjectConfig,
    before: &ProjectConfig,
) -> Result<(), StoreError> {
    if role >= CollectionRole::Manager {
        return Ok(());
    }
    if config.settings.restrict_delete_to_managers != before.settings.restrict_delete_to_managers
        || config.settings.require_review_for_editors != before.settings.require_review_for_editors
    {
        return Err(StoreError::Forbidden {
            needed: CollectionRole::Manager,
        });
    }
    if before.settings.restrict_delete_to_managers {
        let next_folders: HashSet<&str> = config.folders.iter().map(|f| f.id.as_str()).collect();
        let next_apis: HashSet<&str> = config.apis.iter().map(|a| a.id.as_str()).collect();
        if before.folders.iter().any(|f| !next_folders.contains(f.id.as_str()))
            || before.apis.iter().any(|a| !next_apis.contains(a.id.as_str()))
        {
            return Err(StoreError::Forbidden {
                needed: CollectionRole::Manager,
            });
        }
    }
    Ok(())
}

pub(crate) struct CommittedReplace {
    pub(crate) next_revision: u64,
    pub(crate) version_id: Option<String>,
    pub(crate) actor: String,
    pub(crate) synced_at: Timestamp,
    pub(crate) summary: ChangeSummary,
}

fn has_scheduled_source(config: &ProjectConfig) -> bool {
    config
        .settings
        .source
        .as_ref()
        .is_some_and(|s| !s.url.trim().is_empty() && s.auto_sync_minutes.is_some())
        || config.folders.iter().any(|f| {
            f.settings.source.as_deref().is_some_and(|u| !u.trim().is_empty())
                && f.settings.source_auto_sync_minutes.is_some()
        })
}
