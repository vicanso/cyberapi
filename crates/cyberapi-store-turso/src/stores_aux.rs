//! [`VariableStore`], [`PrefStore`], [`HistoryStore`], [`ServerCopyStore`],
//! and [`CookieStore`] implementations for [`TursoStore`].

use crate::rows::{self, VARIABLE_COLUMNS};
use crate::stores_tree::replace_project;
use crate::{
    OAUTH_SCOPE, TursoStore, backend, decrypt_map_values, encrypt_map_values, environments_of, execute,
    in_environments, new_id, query_all, query_one, read_doc, require_collection, require_environment, runtime_scope,
    secrets_scope, touch, variable_environments, workspace_scope, write_doc, write_variable_environment,
};
use cyberapi_core::cookie::{Cookie, CookieScope};
use cyberapi_core::environments::reordered;
use cyberapi_core::model::{Environment, Variable, VariableCategory, legacy as columns};
use cyberapi_core::oauth::KeptTokens;
use cyberapi_core::prefs::{AppPrefs, WorkspacePrefs};
use cyberapi_core::response::HttpResponse;
use cyberapi_core::script::RuntimeValues;
use cyberapi_core::secrets::SecretValues;
use cyberapi_core::sync::{CopyBinding, ProjectConfig};
use cyberapi_core::{CollectionId, EnvironmentId, ItemId, VariableId};
use cyberapi_store::rules::environment_name;
use cyberapi_store::{
    CookieStore, Entity, HistoryStore, NewVariable, PrefStore, ServerCopyStore, StoreError, StoreFuture, VariableEdit,
    VariableStore, sort_cookies,
};
use turso::{Connection, Row};

impl VariableStore for TursoStore {
    fn list(&self, collection: CollectionId, category: VariableCategory) -> StoreFuture<Vec<Variable>> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            require_collection(&conn, &collection).await?;
            let found = query_all(
                &conn,
                &format!(
                    "SELECT {VARIABLE_COLUMNS} FROM variables
                     WHERE collection = ?1 AND category = ?2 ORDER BY name, rowid"
                ),
                (collection.as_str(), category.as_str()),
                rows::variable,
            )
            .await?;
            Ok(in_environments(
                found,
                &variable_environments(&conn, Some(&collection)).await?,
            ))
        })
    }

    fn create(&self, input: NewVariable) -> StoreFuture<Variable> {
        self.run(move |inner, now| async move {
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            require_collection(&tx, &input.collection).await?;
            require_environment(&tx, &input.collection, input.environment.as_ref()).await?;
            let variable = Variable {
                id: VariableId::new(new_id()),
                collection: input.collection,
                category: input.category,
                name: input.name,
                value: input.value,
                enabled: input.enabled,
                environment: input.environment,
                created_at: now,
                updated_at: now,
            };
            execute(
                &tx,
                "INSERT INTO variables (id, category, collection, name, value, enabled, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                (
                    variable.id.as_str(),
                    variable.category.as_str(),
                    variable.collection.as_str(),
                    variable.name.as_str(),
                    variable.value.as_str(),
                    columns::enabled_text(variable.enabled),
                    now.to_rfc3339(),
                    now.to_rfc3339(),
                ),
            )
            .await?;
            write_variable_environment(&tx, &variable.collection, &variable.id, variable.environment.as_ref()).await?;
            touch(&tx, &variable.collection, now).await?;
            tx.commit().await.map_err(backend)?;
            Ok(variable)
        })
    }

    fn update(&self, collection: CollectionId, id: VariableId, edit: VariableEdit) -> StoreFuture<Variable> {
        self.run(move |inner, now| async move {
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            require_collection(&tx, &collection).await?;
            require_environment(&tx, &collection, edit.environment.as_ref()).await?;
            let updated = execute(
                &tx,
                "UPDATE variables SET name = ?1, value = ?2, enabled = ?3, updated_at = ?4
                 WHERE id = ?5 AND collection = ?6",
                (
                    edit.name.as_str(),
                    edit.value.as_str(),
                    columns::enabled_text(edit.enabled),
                    now.to_rfc3339(),
                    id.as_str(),
                    collection.as_str(),
                ),
            )
            .await?;
            if updated == 0 {
                return Err(StoreError::not_found(Entity::Variable, &id));
            }
            let variable = query_one(
                &tx,
                &format!("SELECT {VARIABLE_COLUMNS} FROM variables WHERE id = ?1"),
                (id.as_str(),),
                rows::variable,
            )
            .await?
            .flatten()
            .ok_or_else(|| StoreError::not_found(Entity::Variable, &id))?;
            write_variable_environment(&tx, &collection, &id, edit.environment.as_ref()).await?;
            touch(&tx, &collection, now).await?;
            tx.commit().await.map_err(backend)?;
            Ok(Variable {
                environment: edit.environment,
                ..variable
            })
        })
    }

    fn delete(&self, collection: CollectionId, ids: Vec<VariableId>) -> StoreFuture<()> {
        self.run(move |inner, now| async move {
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            require_collection(&tx, &collection).await?;
            for id in &ids {
                for sql in [
                    "DELETE FROM variables WHERE id = ?1 AND collection = ?2",
                    "DELETE FROM variable_environments WHERE variable = ?1 AND collection = ?2",
                ] {
                    execute(&tx, sql, (id.as_str(), collection.as_str())).await?;
                }
            }
            touch(&tx, &collection, now).await?;
            tx.commit().await.map_err(backend)
        })
    }

    fn environments(&self, collection: CollectionId) -> StoreFuture<Vec<Environment>> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            require_collection(&conn, &collection).await?;
            environments_of(&conn, &collection).await
        })
    }

    fn create_environment(&self, collection: CollectionId, name: String) -> StoreFuture<Environment> {
        self.run(move |inner, now| async move {
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            require_collection(&tx, &collection).await?;
            let existing = environments_of(&tx, &collection).await?;
            let environment = Environment {
                id: EnvironmentId::new(new_id()),
                collection: collection.clone(),
                name: environment_name(&existing, &name, None)?,
                created_at: now,
                updated_at: now,
            };
            execute(
                &tx,
                "INSERT INTO environments (id, collection, name, position, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                (
                    environment.id.as_str(),
                    collection.as_str(),
                    environment.name.as_str(),
                    i64::try_from(existing.len()).unwrap_or(i64::MAX),
                    now.to_rfc3339(),
                    now.to_rfc3339(),
                ),
            )
            .await?;
            touch(&tx, &collection, now).await?;
            tx.commit().await.map_err(backend)?;
            Ok(environment)
        })
    }

    fn rename_environment(
        &self,
        collection: CollectionId,
        id: EnvironmentId,
        name: String,
    ) -> StoreFuture<Environment> {
        self.run(move |inner, now| async move {
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            require_collection(&tx, &collection).await?;
            let existing = environments_of(&tx, &collection).await?;
            let name = environment_name(&existing, &name, Some(&id))?;
            let found = existing
                .into_iter()
                .find(|environment| environment.id == id)
                .ok_or_else(|| StoreError::not_found(Entity::Environment, &id))?;
            execute(
                &tx,
                "UPDATE environments SET name = ?1, updated_at = ?2 WHERE id = ?3 AND collection = ?4",
                (name.as_str(), now.to_rfc3339(), id.as_str(), collection.as_str()),
            )
            .await?;
            touch(&tx, &collection, now).await?;
            tx.commit().await.map_err(backend)?;
            Ok(Environment {
                name,
                updated_at: now,
                ..found
            })
        })
    }

    fn delete_environment(&self, collection: CollectionId, id: EnvironmentId) -> StoreFuture<()> {
        self.run(move |inner, now| async move {
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            require_collection(&tx, &collection).await?;
            require_environment(&tx, &collection, Some(&id)).await?;
            for sql in [
                "DELETE FROM variables WHERE collection = ?1 AND id IN
                 (SELECT variable FROM variable_environments WHERE environment = ?2)",
                "DELETE FROM variable_environments WHERE collection = ?1 AND environment = ?2",
                "DELETE FROM environments WHERE collection = ?1 AND id = ?2",
            ] {
                execute(&tx, sql, (collection.as_str(), id.as_str())).await?;
            }
            touch(&tx, &collection, now).await?;
            tx.commit().await.map_err(backend)
        })
    }

    fn reorder_environments(
        &self,
        collection: CollectionId,
        order: Vec<EnvironmentId>,
    ) -> StoreFuture<Vec<Environment>> {
        self.run(move |inner, now| async move {
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            require_collection(&tx, &collection).await?;
            let placed = reordered(&environments_of(&tx, &collection).await?, &order);
            for (position, environment) in placed.iter().enumerate() {
                execute(
                    &tx,
                    "UPDATE environments SET position = ?1 WHERE id = ?2 AND collection = ?3",
                    (
                        i64::try_from(position).unwrap_or(i64::MAX),
                        environment.id.as_str(),
                        collection.as_str(),
                    ),
                )
                .await?;
            }
            touch(&tx, &collection, now).await?;
            tx.commit().await.map_err(backend)?;
            Ok(placed)
        })
    }
}

impl PrefStore for TursoStore {
    fn app(&self) -> StoreFuture<AppPrefs> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            let mut prefs: AppPrefs = read_doc(&conn, "app").await?;
            if let Some(cipher) = &inner.cipher {
                for client in &mut prefs.sending.certificates.clients {
                    if !client.password.is_empty() {
                        client.password = cipher.decrypt(&client.password).unwrap_or_default();
                    }
                }
            }
            Ok(prefs)
        })
    }

    fn set_app(&self, mut prefs: AppPrefs) -> StoreFuture<()> {
        self.run(move |inner, _| async move {
            if let Some(cipher) = &inner.cipher {
                for client in &mut prefs.sending.certificates.clients {
                    if !client.password.is_empty() {
                        client.password = cipher.encrypt(&client.password);
                    }
                }
            }
            let conn = inner.conn.lock().await;
            write_doc(&conn, "app", &prefs).await
        })
    }

    fn workspace(&self, collection: CollectionId) -> StoreFuture<WorkspacePrefs> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            require_collection(&conn, &collection).await?;
            read_doc(&conn, &workspace_scope(&collection)).await
        })
    }

    fn set_workspace(&self, collection: CollectionId, prefs: WorkspacePrefs) -> StoreFuture<()> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            require_collection(&conn, &collection).await?;
            write_doc(&conn, &workspace_scope(&collection), &prefs).await
        })
    }

    fn clear_workspaces(&self) -> StoreFuture<()> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            execute(&conn, "DELETE FROM prefs WHERE scope LIKE 'workspace/%'", ())
                .await
                .map(|_| ())
        })
    }

    fn oauth_tokens(&self) -> StoreFuture<KeptTokens> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            let mut tokens: KeptTokens = read_doc(&conn, OAUTH_SCOPE).await?;
            if let Some(cipher) = &inner.cipher {
                tokens.0.retain(|_, token| {
                    if !token.access_token.is_empty() {
                        match cipher.decrypt(&token.access_token) {
                            Some(plain) => token.access_token = plain,
                            None => return false,
                        }
                    }
                    if let Some(refresh) = token.refresh_token.as_ref()
                        && !refresh.is_empty()
                    {
                        token.refresh_token = cipher.decrypt(refresh);
                    }
                    true
                });
            }
            Ok(tokens)
        })
    }

    fn set_oauth_tokens(&self, mut tokens: KeptTokens) -> StoreFuture<()> {
        self.run(move |inner, _| async move {
            if let Some(cipher) = &inner.cipher {
                for token in tokens.0.values_mut() {
                    if !token.access_token.is_empty() {
                        token.access_token = cipher.encrypt(&token.access_token);
                    }
                    if let Some(refresh) = token.refresh_token.as_mut()
                        && !refresh.is_empty()
                    {
                        *refresh = cipher.encrypt(refresh);
                    }
                }
            }
            let conn = inner.conn.lock().await;
            write_doc(&conn, OAUTH_SCOPE, &tokens).await
        })
    }

    fn secret_values(&self, collection: CollectionId) -> StoreFuture<SecretValues> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            require_collection(&conn, &collection).await?;
            let mut values: SecretValues = read_doc(&conn, &secrets_scope(&collection)).await?;
            decrypt_map_values(&mut values.0, inner.cipher.as_deref());
            Ok(values)
        })
    }

    fn set_secret_values(&self, collection: CollectionId, mut values: SecretValues) -> StoreFuture<()> {
        self.run(move |inner, _| async move {
            encrypt_map_values(&mut values.0, inner.cipher.as_deref());
            let conn = inner.conn.lock().await;
            require_collection(&conn, &collection).await?;
            write_doc(&conn, &secrets_scope(&collection), &values).await
        })
    }

    fn runtime_values(&self, collection: CollectionId) -> StoreFuture<RuntimeValues> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            require_collection(&conn, &collection).await?;
            let mut values: RuntimeValues = read_doc(&conn, &runtime_scope(&collection)).await?;
            decrypt_map_values(&mut values.0, inner.cipher.as_deref());
            Ok(values)
        })
    }

    fn set_runtime_values(&self, collection: CollectionId, mut values: RuntimeValues) -> StoreFuture<()> {
        self.run(move |inner, _| async move {
            encrypt_map_values(&mut values.0, inner.cipher.as_deref());
            let conn = inner.conn.lock().await;
            require_collection(&conn, &collection).await?;
            write_doc(&conn, &runtime_scope(&collection), &values).await
        })
    }
}

/// The project's API `api`, as a history's owner.
async fn require_api(conn: &Connection, collection: &CollectionId, api: &ItemId) -> Result<(), StoreError> {
    require_collection(conn, collection).await?;
    query_one(
        conn,
        "SELECT id FROM api_settings WHERE id = ?1 AND collection = ?2",
        (api.as_str(), collection.as_str()),
        |row| rows::text(row, 0),
    )
    .await?
    .map(|_| ())
    .ok_or_else(|| StoreError::not_found(Entity::Api, api))
}

/// A kept response: the whole entry is its document.
fn response(row: &Row) -> Result<HttpResponse, StoreError> {
    serde_json::from_str(&rows::text(row, 0)).map_err(backend)
}

fn parse_summary_pair((summary, doc): (String, String)) -> Result<HttpResponse, StoreError> {
    if !summary.is_empty() {
        serde_json::from_str(&summary).map_err(backend)
    } else {
        HttpResponse::summary_from_json(&doc).map_err(backend)
    }
}

impl HistoryStore for TursoStore {
    fn add(&self, response: HttpResponse, keep: usize) -> StoreFuture<HttpResponse> {
        self.run(move |inner, now| async move {
            let kept = HttpResponse {
                id: new_id(),
                created_at: now,
                ..response
            };
            let doc_json = serde_json::to_string(&kept).map_err(backend)?;
            let summary_json = serde_json::to_string(&kept.summary_ref()).map_err(backend)?;
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            require_api(&tx, &kept.collection, &kept.api).await?;
            let (collection, api) = (kept.collection.as_str(), kept.api.as_str());
            execute(
                &tx,
                "INSERT INTO responses (id, collection, api, doc, summary, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                (
                    kept.id.as_str(),
                    collection,
                    api,
                    doc_json,
                    summary_json,
                    now.to_rfc3339(),
                ),
            )
            .await?;
            // The oldest beyond the newest `keep` go.
            let oldest_kept = query_one(
                &tx,
                &format!(
                    "SELECT rowid FROM responses WHERE collection = ?1 AND api = ?2
                     ORDER BY rowid DESC LIMIT 1 OFFSET {}",
                    keep.max(1) - 1
                ),
                (collection, api),
                |row| rows::text(row, 0),
            )
            .await?;
            if let Some(rowid) = oldest_kept.and_then(|rowid| rowid.parse::<i64>().ok()) {
                execute(
                    &tx,
                    "DELETE FROM responses WHERE collection = ?1 AND api = ?2 AND rowid < ?3",
                    (collection, api, rowid),
                )
                .await?;
            }
            tx.commit().await.map_err(backend)?;
            Ok(kept)
        })
    }

    /// PERF-9: the documents are read while the connection is held, and
    /// read into responses after: every other call waits for it.
    fn list(&self, collection: CollectionId, api: ItemId) -> StoreFuture<Vec<HttpResponse>> {
        self.run(move |inner, _| async move {
            let docs = {
                let conn = inner.conn.lock().await;
                require_api(&conn, &collection, &api).await?;
                query_all(
                    &conn,
                    "SELECT doc FROM responses WHERE collection = ?1 AND api = ?2 ORDER BY rowid DESC",
                    (collection.as_str(), api.as_str()),
                    |row| rows::text(row, 0),
                )
                .await?
            };
            docs.iter()
                .map(|doc| serde_json::from_str(doc).map_err(backend))
                .collect()
        })
    }

    fn summaries(&self, collection: CollectionId, api: ItemId) -> StoreFuture<Vec<HttpResponse>> {
        self.run(move |inner, _| async move {
            let pairs = {
                let conn = inner.conn.lock().await;
                require_api(&conn, &collection, &api).await?;
                query_all(
                    &conn,
                    "SELECT summary, CASE WHEN summary IS NULL THEN doc END FROM responses \
                     WHERE collection = ?1 AND api = ?2 ORDER BY rowid DESC",
                    (collection.as_str(), api.as_str()),
                    |row| (rows::text(row, 0), rows::text(row, 1)),
                )
                .await?
            };
            pairs.into_iter().map(parse_summary_pair).collect()
        })
    }

    /// PERF-9: read by its id, not found in the whole list.
    fn get(&self, collection: CollectionId, api: ItemId, id: String) -> StoreFuture<HttpResponse> {
        self.run(move |inner, _| async move {
            let doc = {
                let conn = inner.conn.lock().await;
                require_api(&conn, &collection, &api).await?;
                query_one(
                    &conn,
                    "SELECT doc FROM responses WHERE collection = ?1 AND api = ?2 AND id = ?3",
                    (collection.as_str(), api.as_str(), id.as_str()),
                    |row| rows::text(row, 0),
                )
                .await?
            };
            match doc {
                Some(doc) => serde_json::from_str(&doc).map_err(backend),
                None => Err(StoreError::NotFound {
                    what: Entity::Response,
                    id,
                }),
            }
        })
    }

    fn recent(&self, collection: CollectionId, limit: usize) -> StoreFuture<Vec<HttpResponse>> {
        self.run(move |inner, _| async move {
            let pairs = {
                let conn = inner.conn.lock().await;
                require_collection(&conn, &collection).await?;
                query_all(
                    &conn,
                    "SELECT summary, CASE WHEN summary IS NULL THEN doc END FROM responses \
                     WHERE collection = ?1 ORDER BY rowid DESC LIMIT ?2",
                    (collection.as_str(), limit as i64),
                    |row| (rows::text(row, 0), rows::text(row, 1)),
                )
                .await?
            };
            pairs.into_iter().map(parse_summary_pair).collect()
        })
    }

    fn latest(&self, collection: CollectionId, apis: Vec<ItemId>) -> StoreFuture<Vec<HttpResponse>> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            require_collection(&conn, &collection).await?;
            let mut found = Vec::new();
            for api in &apis {
                if let Some(newest) = query_one(
                    &conn,
                    "SELECT doc FROM responses WHERE collection = ?1 AND api = ?2 ORDER BY rowid DESC LIMIT 1",
                    (collection.as_str(), api.as_str()),
                    response,
                )
                .await?
                {
                    found.push(newest?);
                }
            }
            Ok(found)
        })
    }

    fn clear(&self, collection: CollectionId, api: ItemId) -> StoreFuture<()> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            require_api(&conn, &collection, &api).await?;
            execute(
                &conn,
                "DELETE FROM responses WHERE collection = ?1 AND api = ?2",
                (collection.as_str(), api.as_str()),
            )
            .await
            .map(|_| ())
        })
    }

    fn clear_all(&self) -> StoreFuture<()> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            execute(&conn, "DELETE FROM responses", ()).await.map(|_| ())
        })
    }
}

impl ServerCopyStore for TursoStore {
    fn copies(&self) -> StoreFuture<Vec<CopyBinding>> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            query_all(
                &conn,
                "SELECT collection, account, base, unsynced FROM server_copies ORDER BY rowid",
                (),
                rows::copy_binding,
            )
            .await
        })
    }

    fn bind(&self, binding: CopyBinding) -> StoreFuture<()> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            execute(
                &conn,
                "INSERT INTO server_copies (collection, account, base, unsynced) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (collection) DO UPDATE
                 SET account = excluded.account, base = excluded.base, unsynced = excluded.unsynced",
                (
                    binding.collection.as_str(),
                    binding.account.as_str(),
                    binding.base.and_then(|base| i64::try_from(base).ok()),
                    i64::from(binding.unsynced),
                ),
            )
            .await?;
            Ok(())
        })
    }

    fn unbind(&self, collection: CollectionId) -> StoreFuture<()> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            execute(
                &conn,
                "DELETE FROM server_copies WHERE collection = ?1",
                (collection.as_str(),),
            )
            .await?;
            Ok(())
        })
    }

    fn keep_copy(&self, collection: cyberapi_core::model::Collection, config: ProjectConfig) -> StoreFuture<()> {
        self.run(move |inner, now| async move {
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            execute(
                &tx,
                "INSERT INTO api_collections (id, name, description, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (id) DO NOTHING",
                (
                    collection.id.as_str(),
                    collection.name.as_str(),
                    collection.description.as_str(),
                    collection.created_at.to_rfc3339(),
                    collection.updated_at.to_rfc3339(),
                ),
            )
            .await?;
            replace_project(&tx, &collection.id, config, None, now).await?;
            tx.commit().await.map_err(backend)
        })
    }

    fn base_config(&self, collection: CollectionId) -> StoreFuture<Option<ProjectConfig>> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            let found = query_one(
                &conn,
                "SELECT CASE WHEN base_config IS NOT NULL AND json_valid(base_config) THEN base_config ELSE NULL END \
                 FROM server_copies WHERE collection = ?1",
                (collection.as_str(),),
                |row| match row.get_value(0) {
                    Ok(turso::Value::Text(text)) => serde_json::from_str::<ProjectConfig>(&text).ok(),
                    _ => None,
                },
            )
            .await?;
            Ok(found.flatten())
        })
    }

    fn set_base_config(&self, collection: CollectionId, config: Option<ProjectConfig>) -> StoreFuture<()> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            let json = config
                .as_ref()
                .map(serde_json::to_string)
                .transpose()
                .map_err(backend)?;
            execute(
                &conn,
                "UPDATE server_copies SET base_config = ?1 WHERE collection = ?2",
                (json, collection.as_str()),
            )
            .await?;
            Ok(())
        })
    }
}

fn cookie_key(domain: &str, path: &str, name: &str) -> String {
    format!("{domain}\t{path}\t{name}")
}

impl CookieStore for TursoStore {
    fn list(&self, scope: CookieScope) -> StoreFuture<Vec<Cookie>> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            if let Some(collection) = scope.project() {
                require_collection(&conn, collection).await?;
            }
            let docs = query_all(
                &conn,
                "SELECT doc FROM cookies WHERE collection = ?1",
                (scope.collection_str(),),
                |row| rows::text(row, 0),
            )
            .await?;
            let mut cookies: Vec<Cookie> = docs
                .iter()
                .map(|doc| serde_json::from_str(doc).map_err(backend))
                .collect::<Result<_, _>>()?;
            sort_cookies(&mut cookies);
            Ok(cookies)
        })
    }

    fn put(&self, scope: CookieScope, cookies: Vec<Cookie>) -> StoreFuture<()> {
        self.run(move |inner, now| async move {
            let mut conn = inner.conn.lock().await;
            let tx = conn.transaction().await.map_err(backend)?;
            if let Some(collection) = scope.project() {
                require_collection(&tx, collection).await?;
            }
            let col = scope.collection_str();
            for cookie in cookies {
                let key = cookie_key(&cookie.domain, &cookie.path, &cookie.name);
                if cookie.is_expired(now) {
                    execute(
                        &tx,
                        "DELETE FROM cookies WHERE collection = ?1 AND key = ?2",
                        (col, key),
                    )
                    .await?;
                } else {
                    execute(
                        &tx,
                        "INSERT INTO cookies (collection, key, doc) VALUES (?1, ?2, ?3)
                         ON CONFLICT (collection, key) DO UPDATE SET doc = excluded.doc",
                        (col, key, serde_json::to_string(&cookie).map_err(backend)?),
                    )
                    .await?;
                }
            }
            tx.commit().await.map_err(backend)
        })
    }

    fn delete(&self, scope: CookieScope, domain: String, path: String, name: String) -> StoreFuture<()> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            if let Some(collection) = scope.project() {
                require_collection(&conn, collection).await?;
            }
            execute(
                &conn,
                "DELETE FROM cookies WHERE collection = ?1 AND key = ?2",
                (scope.collection_str(), cookie_key(&domain, &path, &name)),
            )
            .await
            .map(|_| ())
        })
    }

    fn clear(&self, scope: CookieScope) -> StoreFuture<()> {
        self.run(move |inner, _| async move {
            let conn = inner.conn.lock().await;
            if let Some(collection) = scope.project() {
                require_collection(&conn, collection).await?;
            }
            execute(
                &conn,
                "DELETE FROM cookies WHERE collection = ?1",
                (scope.collection_str(),),
            )
            .await
            .map(|_| ())
        })
    }
}
