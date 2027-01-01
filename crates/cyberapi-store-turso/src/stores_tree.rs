//! [`CollectionStore`], [`TreeStore`], and [`replace_project`] for
//! [`TursoStore`].

use crate::rows::{self, API_COLUMNS, COLLECTION_COLUMNS, FOLDER_COLUMNS, VARIABLE_COLUMNS};
use crate::{
    TursoStore, api_heads, backend, environments_of, execute, get_collection, in_environments, insert_environments,
    new_id, query_all, query_one, require_collection, runtime_scope, secrets_scope, touch, tree_data, tree_frame,
    tree_skeleton, variable_environments, workspace_scope, write_change, write_folder_settings, write_project_settings,
    write_variable_environment,
};
use cyberapi_core::Timestamp;
use cyberapi_core::import::{ImportItem, assign_ids};
use cyberapi_core::model::{
    ApiCategory, ApiSetting, Folder, FolderSettings, HttpRequest, ProjectSettings, legacy as columns,
};
use cyberapi_core::sync::{ConfigAt, OutlineAt, ProjectChanges, ProjectConfig, ProjectOutline};
use cyberapi_core::tree::{Placement, Removal, TreeChange, TreeData};
use cyberapi_core::{CollectionId, ItemId};
use cyberapi_store::rules::{project_config, required_name};
use cyberapi_store::{
    CollectionEdit, CollectionStore, Entity, Imported, Inserted, NewCollection, StoreError, StoreFuture, TreeStore,
    merge_changes,
};
use std::collections::BTreeMap;
use turso::Connection;

async fn check_replace_ids(
    conn: &Connection,
    collection: &CollectionId,
    config: &ProjectConfig,
) -> Result<(), StoreError> {
    let items = config.folders.iter().map(|folder| folder.id.as_str());
    let items = items.chain(config.apis.iter().map(|api| api.id.as_str()));
    for (id, tables) in items.map(|id| (id, ["api_folders", "api_settings"].as_slice())).chain(
        config
            .variables
            .iter()
            .map(|variable| (variable.id.as_str(), ["variables"].as_slice())),
    ) {
        for table in tables {
            let owner = query_one(
                conn,
                &format!("SELECT collection FROM {table} WHERE id = ?1"),
                (id,),
                |row| rows::text(row, 0),
            )
            .await?;
            if owner.is_some_and(|owner| owner != collection.as_str()) {
                return Err(StoreError::IdTaken { id: id.to_string() });
            }
        }
    }
    for environment in &config.environments {
        let owner = query_one(
            conn,
            "SELECT collection FROM environments WHERE id = ?1",
            (environment.id.as_str(),),
            |row| rows::text(row, 0),
        )
        .await?;
        if owner.is_some_and(|owner| owner != collection.as_str()) {
            return Err(StoreError::IdTaken {
                id: environment.id.to_string(),
            });
        }
    }
    Ok(())
}

async fn rewrite_replace_rows(
    conn: &Connection,
    collection: &CollectionId,
    config: &ProjectConfig,
    now: Timestamp,
) -> Result<(), StoreError> {
    let staying: Vec<&str> = config.apis.iter().map(|api| api.id.as_str()).collect();
    let kept_apis = query_all(
        conn,
        "SELECT id FROM api_settings WHERE collection = ?1",
        (collection.as_str(),),
        |row| rows::text(row, 0),
    )
    .await?;
    for gone in kept_apis.iter().filter(|id| !staying.contains(&id.as_str())) {
        execute(
            conn,
            "DELETE FROM responses WHERE api = ?1 AND collection = ?2",
            (gone.as_str(), collection.as_str()),
        )
        .await?;
    }
    for sql in [
        "DELETE FROM api_folders WHERE collection = ?1",
        "DELETE FROM folder_settings WHERE collection = ?1",
        "DELETE FROM api_settings WHERE collection = ?1",
        "DELETE FROM variables WHERE collection = ?1",
        "DELETE FROM variable_environments WHERE collection = ?1",
        "DELETE FROM environments WHERE collection = ?1",
    ] {
        execute(conn, sql, (collection.as_str(),)).await?;
    }
    insert_environments(conn, collection, &config.environments).await?;
    for folder in &config.folders {
        execute(
            conn,
            "INSERT INTO api_folders (id, collection, children, name, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            (
                folder.id.as_str(),
                collection.as_str(),
                columns::join_id_list(&folder.children),
                folder.name.as_str(),
                folder.created_at.to_rfc3339(),
                folder.updated_at.to_rfc3339(),
            ),
        )
        .await?;
        write_folder_settings(conn, collection, &folder.id, &folder.settings).await?;
    }
    write_project_settings(conn, collection, &config.settings).await?;
    for api in &config.apis {
        execute(
            conn,
            "INSERT INTO api_settings (id, collection, name, category, setting, created_at, updated_at)
             VALUES (?1, ?2, ?3, 'http', ?4, ?5, ?6)",
            (
                api.id.as_str(),
                collection.as_str(),
                api.name.as_str(),
                api.request.to_json(),
                api.created_at.to_rfc3339(),
                api.updated_at.to_rfc3339(),
            ),
        )
        .await?;
    }
    for variable in &config.variables {
        execute(
            conn,
            "INSERT INTO variables (id, category, collection, name, value, enabled, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            (
                variable.id.as_str(),
                variable.category.as_str(),
                collection.as_str(),
                variable.name.as_str(),
                variable.value.as_str(),
                columns::enabled_text(variable.enabled),
                variable.created_at.to_rfc3339(),
                variable.updated_at.to_rfc3339(),
            ),
        )
        .await?;
        write_variable_environment(conn, collection, &variable.id, variable.environment.as_ref()).await?;
    }
    write_change(
        conn,
        collection,
        &TreeChange {
            top_order: Some(config.top_order.clone()),
            ..Default::default()
        },
    )
    .await?;
    execute(
        conn,
        "UPDATE api_collections
         SET name = ?1, description = ?2, updated_at = ?3, revision = revision + 1 WHERE id = ?4",
        (
            config.name.as_str(),
            config.description.as_str(),
            now.to_rfc3339(),
            collection.as_str(),
        ),
    )
    .await?;
    Ok(())
}

/// A configuration in place of the project's (`TreeStore::replace`), on
/// `conn` inside the caller's transaction; the new revision.
pub(crate) async fn replace_project(
    conn: &Connection,
    collection: &CollectionId,
    config: ProjectConfig,
    base: Option<u64>,
    now: Timestamp,
) -> Result<u64, StoreError> {
    let revision = get_collection(conn, collection).await?.revision;
    let config = project_config(collection, config)?;
    if let Some(base) = base
        && base != revision
    {
        return Err(StoreError::Stale { base, revision });
    }
    check_replace_ids(conn, collection, &config).await?;
    rewrite_replace_rows(conn, collection, &config, now).await?;
    Ok(revision + 1)
}

impl CollectionStore for TursoStore {
    fn list(&self) -> StoreFuture<Vec<cyberapi_core::model::Collection>> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            query_all(
                &conn,
                &format!("SELECT {COLLECTION_COLUMNS} FROM api_collections ORDER BY rowid"),
                (),
                rows::collection,
            )
            .await
        })
    }

    fn get(&self, id: CollectionId) -> StoreFuture<cyberapi_core::model::Collection> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            get_collection(&conn, &id).await
        })
    }

    fn api_counts(&self) -> StoreFuture<BTreeMap<CollectionId, usize>> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            let counts = query_all(
                &conn,
                "SELECT collection, COUNT(*) FROM api_settings GROUP BY collection",
                (),
                rows::api_count,
            )
            .await?;
            Ok(counts.into_iter().collect())
        })
    }

    fn create(&self, input: NewCollection) -> StoreFuture<cyberapi_core::model::Collection> {
        self.run(move |inner, now| async move {
            let name = required_name(&input.name)?;
            let conn = inner.conn.lock().await;
            // G1: an id given is kept, unless a project has it.
            if let Some(id) = &input.id {
                let taken = query_one(
                    &conn,
                    "SELECT id FROM api_collections WHERE id = ?1",
                    (id.as_str(),),
                    |row| rows::text(row, 0),
                )
                .await?;
                if taken.is_some() {
                    return Err(StoreError::IdTaken { id: id.to_string() });
                }
            }
            let collection = cyberapi_core::model::Collection {
                id: input.id.unwrap_or_else(|| CollectionId::new(new_id())),
                name,
                description: input.description,
                created_at: now,
                updated_at: now,
                revision: 0,
                owner: None,
                role: Default::default(),
            };
            execute(
                &conn,
                "INSERT INTO api_collections (id, name, description, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                (
                    collection.id.as_str(),
                    collection.name.as_str(),
                    collection.description.as_str(),
                    now.to_rfc3339(),
                    now.to_rfc3339(),
                ),
            )
            .await?;
            Ok(collection)
        })
    }

    fn update(&self, id: CollectionId, edit: CollectionEdit) -> StoreFuture<cyberapi_core::model::Collection> {
        self.run(move |inner, now| async move {
            let name = required_name(&edit.name)?;
            let conn = inner.conn.lock().await;
            let mut collection = get_collection(&conn, &id).await?;
            execute(
                &conn,
                "UPDATE api_collections
                 SET name = ?1, description = ?2, updated_at = ?3, revision = revision + 1 WHERE id = ?4",
                (name.as_str(), edit.description.as_str(), now.to_rfc3339(), id.as_str()),
            )
            .await?;
            collection.name = name;
            collection.description = edit.description;
            collection.updated_at = now;
            collection.revision += 1;
            Ok(collection)
        })
    }

    fn delete(&self, id: CollectionId) -> StoreFuture<()> {
        self.run(move |inner, _| async move {
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            require_collection(&tx, &id).await?;
            for sql in [
                "DELETE FROM api_folders WHERE collection = ?1",
                "DELETE FROM folder_settings WHERE collection = ?1",
                "DELETE FROM project_settings WHERE collection = ?1",
                "DELETE FROM variable_environments WHERE collection = ?1",
                "DELETE FROM environments WHERE collection = ?1",
                "DELETE FROM api_settings WHERE collection = ?1",
                "DELETE FROM variables WHERE collection = ?1",
                "DELETE FROM top_orders WHERE collection = ?1",
                "DELETE FROM responses WHERE collection = ?1",
                "DELETE FROM run_records WHERE collection = ?1",
                "DELETE FROM cookies WHERE collection = ?1",
                "DELETE FROM server_copies WHERE collection = ?1",
                "DELETE FROM api_collections WHERE id = ?1",
            ] {
                execute(&tx, sql, (id.as_str(),)).await?;
            }
            for scope in [workspace_scope(&id), secrets_scope(&id), runtime_scope(&id)] {
                execute(&tx, "DELETE FROM prefs WHERE scope = ?1", (scope,)).await?;
            }
            tx.commit().await.map_err(backend)
        })
    }
}

impl TreeStore for TursoStore {
    fn load(&self, collection: CollectionId) -> StoreFuture<TreeData> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            require_collection(&conn, &collection).await?;
            tree_data(&conn, &collection).await
        })
    }

    fn create_folder(
        &self,
        collection: CollectionId,
        parent: Option<ItemId>,
        name: String,
    ) -> StoreFuture<Inserted<Folder>> {
        self.run(move |inner, now| async move {
            let name = required_name(&name)?;
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            require_collection(&tx, &collection).await?;
            let id = ItemId::new(new_id());
            let change = tree_skeleton(&tx, &collection)
                .await?
                .plan_insert(&id, parent.as_ref())?;
            let folder = Folder {
                id,
                collection: collection.clone(),
                name,
                children: Vec::new(),
                settings: Default::default(),
                created_at: now,
                updated_at: now,
            };
            execute(
                &tx,
                "INSERT INTO api_folders (id, collection, children, name, created_at, updated_at)
                 VALUES (?1, ?2, '', ?3, ?4, ?5)",
                (
                    folder.id.as_str(),
                    collection.as_str(),
                    folder.name.as_str(),
                    now.to_rfc3339(),
                    now.to_rfc3339(),
                ),
            )
            .await?;
            write_change(&tx, &collection, &change).await?;
            touch(&tx, &collection, now).await?;
            tx.commit().await.map_err(backend)?;
            Ok(Inserted { item: folder, change })
        })
    }

    fn create_api(
        &self,
        collection: CollectionId,
        parent: Option<ItemId>,
        name: String,
    ) -> StoreFuture<Inserted<ApiSetting>> {
        self.run(move |inner, now| async move {
            let name = required_name(&name)?;
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            require_collection(&tx, &collection).await?;
            let id = ItemId::new(new_id());
            let change = tree_skeleton(&tx, &collection)
                .await?
                .plan_insert(&id, parent.as_ref())?;
            let api = ApiSetting {
                id,
                collection: collection.clone(),
                name,
                category: ApiCategory::Http,
                request: HttpRequest::default(),
                created_at: now,
                updated_at: now,
            };
            execute(
                &tx,
                "INSERT INTO api_settings (id, collection, name, category, setting, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 'http', ?4, ?5, ?6)",
                (
                    api.id.as_str(),
                    collection.as_str(),
                    api.name.as_str(),
                    api.request.to_json(),
                    now.to_rfc3339(),
                    now.to_rfc3339(),
                ),
            )
            .await?;
            write_change(&tx, &collection, &change).await?;
            touch(&tx, &collection, now).await?;
            tx.commit().await.map_err(backend)?;
            Ok(Inserted { item: api, change })
        })
    }

    fn rename(&self, collection: CollectionId, item: ItemId, name: String) -> StoreFuture<()> {
        self.run(move |inner, now| async move {
            let name = required_name(&name)?;
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            require_collection(&tx, &collection).await?;
            let params = (name.as_str(), now.to_rfc3339(), item.as_str(), collection.as_str());
            let renamed = execute(
                &tx,
                "UPDATE api_folders SET name = ?1, updated_at = ?2 WHERE id = ?3 AND collection = ?4",
                params.clone(),
            )
            .await?
                + execute(
                    &tx,
                    "UPDATE api_settings SET name = ?1, updated_at = ?2 WHERE id = ?3 AND collection = ?4",
                    params,
                )
                .await?;
            if renamed == 0 {
                return Err(StoreError::not_found(Entity::Item, &item));
            }
            touch(&tx, &collection, now).await?;
            tx.commit().await.map_err(backend)
        })
    }

    fn save_request(&self, collection: CollectionId, api: ItemId, request: HttpRequest) -> StoreFuture<ApiSetting> {
        self.run(move |inner, now| async move {
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            require_collection(&tx, &collection).await?;
            let saved = execute(
                &tx,
                "UPDATE api_settings SET setting = ?1, updated_at = ?2 WHERE id = ?3 AND collection = ?4",
                (request.to_json(), now.to_rfc3339(), api.as_str(), collection.as_str()),
            )
            .await?;
            if saved == 0 {
                return Err(StoreError::not_found(Entity::Api, &api));
            }
            let found = query_one(
                &tx,
                &format!("SELECT {API_COLUMNS} FROM api_settings WHERE id = ?1"),
                (api.as_str(),),
                rows::api,
            )
            .await?
            .ok_or_else(|| StoreError::not_found(Entity::Api, &api))?;
            touch(&tx, &collection, now).await?;
            tx.commit().await.map_err(backend)?;
            Ok(found)
        })
    }

    fn set_folder_settings(
        &self,
        collection: CollectionId,
        folder: ItemId,
        settings: FolderSettings,
    ) -> StoreFuture<Folder> {
        self.run(move |inner, now| async move {
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            require_collection(&tx, &collection).await?;
            let found = execute(
                &tx,
                "UPDATE api_folders SET updated_at = ?1 WHERE id = ?2 AND collection = ?3",
                (now.to_rfc3339(), folder.as_str(), collection.as_str()),
            )
            .await?;
            if found == 0 {
                return Err(StoreError::not_found(Entity::Item, &folder));
            }
            write_folder_settings(&tx, &collection, &folder, &settings).await?;
            let saved = query_one(
                &tx,
                &format!("SELECT {FOLDER_COLUMNS} FROM api_folders WHERE id = ?1"),
                (folder.as_str(),),
                rows::folder,
            )
            .await?
            .ok_or_else(|| StoreError::not_found(Entity::Item, &folder))?;
            touch(&tx, &collection, now).await?;
            tx.commit().await.map_err(backend)?;
            Ok(Folder { settings, ..saved })
        })
    }

    fn set_project_settings(&self, collection: CollectionId, settings: ProjectSettings) -> StoreFuture<()> {
        self.run(move |inner, now| async move {
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            require_collection(&tx, &collection).await?;
            write_project_settings(&tx, &collection, &settings).await?;
            touch(&tx, &collection, now).await?;
            tx.commit().await.map_err(backend)
        })
    }

    fn move_item(&self, collection: CollectionId, item: ItemId, to: Placement) -> StoreFuture<TreeChange> {
        self.run(move |inner, now| async move {
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            require_collection(&tx, &collection).await?;
            let change = tree_skeleton(&tx, &collection).await?.plan_move(&item, &to)?;
            write_change(&tx, &collection, &change).await?;
            touch(&tx, &collection, now).await?;
            tx.commit().await.map_err(backend)?;
            Ok(change)
        })
    }

    fn import(
        &self,
        collection: CollectionId,
        parent: Option<ItemId>,
        items: Vec<ImportItem>,
    ) -> StoreFuture<Imported> {
        self.run(move |inner, now| async move {
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            require_collection(&tx, &collection).await?;
            let assigned = assign_ids(&items, &mut || ItemId::new(new_id()));
            let change = tree_skeleton(&tx, &collection)
                .await?
                .plan_import(&assigned.top, parent.as_ref())?;
            let mut imported = Imported {
                change,
                ..Default::default()
            };
            for (id, name, children, settings) in assigned.folders {
                let folder = Folder {
                    id,
                    collection: collection.clone(),
                    name,
                    children,
                    settings,
                    created_at: now,
                    updated_at: now,
                };
                write_folder_settings(&tx, &collection, &folder.id, &folder.settings).await?;
                execute(
                    &tx,
                    "INSERT INTO api_folders (id, collection, children, name, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    (
                        folder.id.as_str(),
                        collection.as_str(),
                        columns::join_id_list(&folder.children),
                        folder.name.as_str(),
                        now.to_rfc3339(),
                        now.to_rfc3339(),
                    ),
                )
                .await?;
                imported.folders.push(folder);
            }
            for (id, name, request) in assigned.apis {
                let api = ApiSetting {
                    id,
                    collection: collection.clone(),
                    name,
                    category: ApiCategory::Http,
                    request,
                    created_at: now,
                    updated_at: now,
                };
                execute(
                    &tx,
                    "INSERT INTO api_settings (id, collection, name, category, setting, created_at, updated_at)
                     VALUES (?1, ?2, ?3, 'http', ?4, ?5, ?6)",
                    (
                        api.id.as_str(),
                        collection.as_str(),
                        api.name.as_str(),
                        api.request.to_json(),
                        now.to_rfc3339(),
                        now.to_rfc3339(),
                    ),
                )
                .await?;
                imported.apis.push(api);
            }
            write_change(&tx, &collection, &imported.change).await?;
            touch(&tx, &collection, now).await?;
            tx.commit().await.map_err(backend)?;
            Ok(imported)
        })
    }

    fn delete(&self, collection: CollectionId, item: ItemId) -> StoreFuture<Removal> {
        self.run(move |inner, now| async move {
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            require_collection(&tx, &collection).await?;
            let removal = tree_skeleton(&tx, &collection).await?.plan_remove(&item)?;
            for id in &removal.folders {
                for sql in [
                    "DELETE FROM api_folders WHERE id = ?1 AND collection = ?2",
                    "DELETE FROM folder_settings WHERE folder = ?1 AND collection = ?2",
                ] {
                    execute(&tx, sql, (id.as_str(), collection.as_str())).await?;
                }
            }
            for id in &removal.apis {
                for sql in [
                    "DELETE FROM api_settings WHERE id = ?1 AND collection = ?2",
                    "DELETE FROM responses WHERE api = ?1 AND collection = ?2",
                ] {
                    execute(&tx, sql, (id.as_str(), collection.as_str())).await?;
                }
            }
            write_change(&tx, &collection, &removal.change).await?;
            touch(&tx, &collection, now).await?;
            tx.commit().await.map_err(backend)?;
            Ok(removal)
        })
    }

    fn config(&self, collection: CollectionId) -> StoreFuture<ConfigAt> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            let found = get_collection(&conn, &collection).await?;
            let tree = tree_data(&conn, &collection).await?;
            let variables = query_all(
                &conn,
                &format!("SELECT {VARIABLE_COLUMNS} FROM variables WHERE collection = ?1 ORDER BY rowid"),
                (collection.as_str(),),
                rows::variable,
            )
            .await?;
            let variables = in_environments(variables, &variable_environments(&conn, Some(&collection)).await?);
            let environments = environments_of(&conn, &collection).await?;
            Ok(ConfigAt {
                revision: found.revision,
                config: ProjectConfig {
                    name: found.name,
                    description: found.description,
                    folders: tree.folders,
                    apis: tree.apis,
                    top_order: tree.top_order,
                    variables,
                    settings: tree.settings,
                    environments,
                },
            })
        })
    }

    /// The project's rows go and the configuration's are written in their
    /// place, in its order; the responses of the APIs that stay are left
    /// as they are (nothing here ties them to the API's row).
    fn replace(&self, collection: CollectionId, config: ProjectConfig, base: Option<u64>) -> StoreFuture<u64> {
        self.run(move |inner, now| async move {
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            let revision = replace_project(&tx, &collection, config, base, now).await?;
            tx.commit().await.map_err(backend)?;
            Ok(revision)
        })
    }

    fn outline(&self, collection: CollectionId) -> StoreFuture<OutlineAt> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            let found = get_collection(&conn, &collection).await?;
            let frame = tree_frame(&conn, &collection).await?;
            let apis = api_heads(&conn, &collection).await?;
            let variables = query_all(
                &conn,
                &format!("SELECT {VARIABLE_COLUMNS} FROM variables WHERE collection = ?1 ORDER BY rowid"),
                (collection.as_str(),),
                rows::variable,
            )
            .await?;
            let variables = in_environments(variables, &variable_environments(&conn, Some(&collection)).await?);
            let environments = environments_of(&conn, &collection).await?;
            Ok(OutlineAt {
                revision: found.revision,
                outline: ProjectOutline {
                    name: found.name,
                    description: found.description,
                    folders: frame.folders,
                    apis,
                    top_order: frame.top_order,
                    variables,
                    settings: frame.settings,
                    environments,
                },
            })
        })
    }

    fn api(&self, collection: CollectionId, api: ItemId) -> StoreFuture<ApiSetting> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            require_collection(&conn, &collection).await?;
            query_one(
                &conn,
                &format!("SELECT {API_COLUMNS} FROM api_settings WHERE id = ?1 AND collection = ?2"),
                (api.as_str(), collection.as_str()),
                rows::api,
            )
            .await?
            .ok_or_else(|| StoreError::not_found(Entity::Api, &api))
        })
    }

    fn merge(&self, collection: CollectionId, changes: ProjectChanges, base: Option<u64>) -> StoreFuture<u64> {
        let store = self.clone();
        Box::pin(async move {
            let now = store
                .worker
                .inner
                .as_ref()
                .ok_or_else(|| backend("the store worker has stopped"))?
                .now();
            merge_changes(&store, collection, changes, base, now).await
        })
    }
}
