//! [`VariableStore`], [`PrefStore`], [`HistoryStore`], and [`CookieStore`]
//! implementations for [`Scoped`].

use crate::scoped::{APP_SCOPE, OAUTH_SCOPE, Scoped, in_environments, runtime_scope, secrets_scope, workspace_scope};
use crate::sql;
use crate::{db, new_id, now, rows};
use cyberapi_core::access::CollectionRole;
use cyberapi_core::cookie::{Cookie, CookieScope};
use cyberapi_core::environments::reordered;
use cyberapi_core::model::{Environment, Variable, VariableCategory};
use cyberapi_core::oauth::KeptTokens;
use cyberapi_core::prefs::{AppPrefs, WorkspacePrefs};
use cyberapi_core::response::HttpResponse;
use cyberapi_core::script::RuntimeValues;
use cyberapi_core::secrets::SecretValues;
use cyberapi_core::{CollectionId, EnvironmentId, ItemId, VariableId};
use cyberapi_store::rules::environment_name;
use cyberapi_store::{
    CookieStore, Entity, HistoryStore, NewVariable, PrefStore, StoreError, StoreFuture, VariableEdit, VariableStore,
    sort_cookies,
};
use sqlx::any::AnyRow;
use sqlx::{AnyConnection, Row as _};

impl VariableStore for Scoped {
    /// Sorted here, not by the database: its collation (PostgreSQL's is the
    /// locale's) would order names differently from every other backend.
    fn list(&self, collection: CollectionId, category: VariableCategory) -> StoreFuture<Vec<Variable>> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            let found = sqlx::query(this.dialect.sql(sql::VARIABLES_OF))
                .bind(collection.as_str().to_string())
                .bind(category.as_str())
                .fetch_all(&mut *conn)
                .await
                .map_err(db)?;
            let found = found.iter().map(rows::variable).collect::<Result<Vec<_>, _>>()?;
            let mut variables = in_environments(found, &this.variable_environments(&mut conn, &collection).await?);
            variables.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(variables)
        })
    }

    fn create(&self, input: NewVariable) -> StoreFuture<Variable> {
        self.run(|this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &input.collection, CollectionRole::Editor).await?;
            this.require_environment(&mut tx, &input.collection, input.environment.as_ref())
                .await?;
            let at = now();
            let variable = Variable {
                id: VariableId::new(new_id()),
                collection: input.collection,
                category: input.category,
                name: input.name,
                value: input.value,
                enabled: input.enabled,
                environment: input.environment,
                created_at: at,
                updated_at: at,
            };
            sqlx::query(this.dialect.sql(sql::VARIABLE_INSERT))
                .bind(variable.id.as_str().to_string())
                .bind(variable.collection.as_str().to_string())
                .bind(variable.category.as_str())
                .bind(variable.name.clone())
                .bind(variable.value.clone())
                .bind(i32::from(variable.enabled))
                .bind(at.to_rfc3339())
                .bind(at.to_rfc3339())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            this.write_variable_environment(
                &mut tx,
                &variable.collection,
                &variable.id,
                variable.environment.as_ref(),
            )
            .await?;
            this.touch(&mut tx, &variable.collection).await?;
            tx.commit().await.map_err(db)?;
            Ok(variable)
        })
    }

    fn update(&self, collection: CollectionId, id: VariableId, edit: VariableEdit) -> StoreFuture<Variable> {
        self.run(|this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &collection, CollectionRole::Editor).await?;
            this.require_environment(&mut tx, &collection, edit.environment.as_ref())
                .await?;
            let updated = sqlx::query(this.dialect.sql(sql::VARIABLE_UPDATE))
                .bind(edit.name)
                .bind(edit.value)
                .bind(i32::from(edit.enabled))
                .bind(now().to_rfc3339())
                .bind(id.as_str().to_string())
                .bind(collection.as_str().to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            if updated.rows_affected() == 0 {
                return Err(StoreError::not_found(Entity::Variable, &id));
            }
            let row = sqlx::query(this.dialect.sql(sql::VARIABLE_GET))
                .bind(id.as_str().to_string())
                .bind(collection.as_str().to_string())
                .fetch_one(&mut *tx)
                .await
                .map_err(db)?;
            let variable = rows::variable(&row)?.ok_or_else(|| StoreError::not_found(Entity::Variable, &id))?;
            this.write_variable_environment(&mut tx, &collection, &id, edit.environment.as_ref())
                .await?;
            this.touch(&mut tx, &collection).await?;
            tx.commit().await.map_err(db)?;
            Ok(Variable {
                environment: edit.environment,
                ..variable
            })
        })
    }

    fn delete(&self, collection: CollectionId, ids: Vec<VariableId>) -> StoreFuture<()> {
        self.run(|this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &collection, CollectionRole::Editor).await?;
            for id in &ids {
                sqlx::query(this.dialect.sql(sql::VARIABLE_DELETE))
                    .bind(id.as_str().to_string())
                    .bind(collection.as_str().to_string())
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
            }
            this.touch(&mut tx, &collection).await?;
            tx.commit().await.map_err(db)
        })
    }

    fn environments(&self, collection: CollectionId) -> StoreFuture<Vec<Environment>> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            this.environments_of(&mut conn, &collection).await
        })
    }

    fn create_environment(&self, collection: CollectionId, name: String) -> StoreFuture<Environment> {
        self.run(|this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &collection, CollectionRole::Editor).await?;
            this.lock(&mut tx, &collection).await?;
            let existing = this.environments_of(&mut tx, &collection).await?;
            let at = now();
            let environment = Environment {
                id: EnvironmentId::new(new_id()),
                collection: collection.clone(),
                name: environment_name(&existing, &name, None)?,
                created_at: at,
                updated_at: at,
            };
            sqlx::query(this.dialect.sql(sql::ENVIRONMENT_INSERT))
                .bind(environment.id.as_str().to_string())
                .bind(collection.as_str().to_string())
                .bind(environment.name.clone())
                .bind(i64::try_from(existing.len()).unwrap_or(i64::MAX))
                .bind(at.to_rfc3339())
                .bind(at.to_rfc3339())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            this.touch(&mut tx, &collection).await?;
            tx.commit().await.map_err(db)?;
            Ok(environment)
        })
    }

    fn rename_environment(
        &self,
        collection: CollectionId,
        id: EnvironmentId,
        name: String,
    ) -> StoreFuture<Environment> {
        self.run(|this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &collection, CollectionRole::Editor).await?;
            this.lock(&mut tx, &collection).await?;
            let existing = this.environments_of(&mut tx, &collection).await?;
            let name = environment_name(&existing, &name, Some(&id))?;
            let found = existing
                .into_iter()
                .find(|environment| environment.id == id)
                .ok_or_else(|| StoreError::not_found(Entity::Environment, &id))?;
            let at = now();
            sqlx::query(this.dialect.sql(sql::ENVIRONMENT_RENAME))
                .bind(name.clone())
                .bind(at.to_rfc3339())
                .bind(id.as_str().to_string())
                .bind(collection.as_str().to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            this.touch(&mut tx, &collection).await?;
            tx.commit().await.map_err(db)?;
            Ok(Environment {
                name,
                updated_at: at,
                ..found
            })
        })
    }

    fn delete_environment(&self, collection: CollectionId, id: EnvironmentId) -> StoreFuture<()> {
        self.run(|this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &collection, CollectionRole::Editor).await?;
            this.require_environment(&mut tx, &collection, Some(&id)).await?;
            // Its variables first, by id: their rows go with them.
            let inside: Vec<String> = sqlx::query(this.dialect.sql(sql::ENVIRONMENT_VARIABLES))
                .bind(id.as_str().to_string())
                .bind(collection.as_str().to_string())
                .fetch_all(&mut *tx)
                .await
                .map_err(db)?
                .iter()
                .map(|row| rows::text(row, 0))
                .collect::<Result<_, _>>()?;
            for variable in inside {
                sqlx::query(this.dialect.sql(sql::VARIABLE_DELETE))
                    .bind(variable)
                    .bind(collection.as_str().to_string())
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
            }
            sqlx::query(this.dialect.sql(sql::ENVIRONMENT_DELETE))
                .bind(id.as_str().to_string())
                .bind(collection.as_str().to_string())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            this.touch(&mut tx, &collection).await?;
            tx.commit().await.map_err(db)
        })
    }

    fn reorder_environments(
        &self,
        collection: CollectionId,
        order: Vec<EnvironmentId>,
    ) -> StoreFuture<Vec<Environment>> {
        self.run(|this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &collection, CollectionRole::Editor).await?;
            this.lock(&mut tx, &collection).await?;
            let placed = reordered(&this.environments_of(&mut tx, &collection).await?, &order);
            for (place, environment) in placed.iter().enumerate() {
                sqlx::query(this.dialect.sql(sql::ENVIRONMENT_PLACE))
                    .bind(i64::try_from(place).unwrap_or(i64::MAX))
                    .bind(environment.id.as_str().to_string())
                    .bind(collection.as_str().to_string())
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
            }
            this.touch(&mut tx, &collection).await?;
            tx.commit().await.map_err(db)?;
            Ok(placed)
        })
    }
}

impl PrefStore for Scoped {
    fn app(&self) -> StoreFuture<AppPrefs> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.read_doc(&mut conn, APP_SCOPE).await
        })
    }

    fn set_app(&self, prefs: AppPrefs) -> StoreFuture<()> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.write_doc(&mut conn, APP_SCOPE, &prefs).await
        })
    }

    fn workspace(&self, collection: CollectionId) -> StoreFuture<WorkspacePrefs> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            this.read_doc(&mut conn, &workspace_scope(&collection)).await
        })
    }

    fn set_workspace(&self, collection: CollectionId, prefs: WorkspacePrefs) -> StoreFuture<()> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            this.write_doc(&mut conn, &workspace_scope(&collection), &prefs).await
        })
    }

    fn clear_workspaces(&self) -> StoreFuture<()> {
        self.run(|this| async move {
            sqlx::query(this.dialect.sql(sql::PREFS_CLEAR_WORKSPACES))
                .bind(this.account())
                .execute(&this.pool)
                .await
                .map_err(db)?;
            Ok(())
        })
    }

    fn oauth_tokens(&self) -> StoreFuture<KeptTokens> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.read_doc(&mut conn, OAUTH_SCOPE).await
        })
    }

    fn set_oauth_tokens(&self, tokens: KeptTokens) -> StoreFuture<()> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.write_doc(&mut conn, OAUTH_SCOPE, &tokens).await
        })
    }

    /// A viewer has values of their own too.
    fn secret_values(&self, collection: CollectionId) -> StoreFuture<SecretValues> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            this.read_doc(&mut conn, &secrets_scope(&collection)).await
        })
    }

    fn set_secret_values(&self, collection: CollectionId, values: SecretValues) -> StoreFuture<()> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            this.write_doc(&mut conn, &secrets_scope(&collection), &values).await
        })
    }

    /// A viewer also keeps their own persisted session runtime variables.
    fn runtime_values(&self, collection: CollectionId) -> StoreFuture<RuntimeValues> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            this.read_doc(&mut conn, &runtime_scope(&collection)).await
        })
    }

    fn set_runtime_values(&self, collection: CollectionId, values: RuntimeValues) -> StoreFuture<()> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            this.write_doc(&mut conn, &runtime_scope(&collection), &values).await
        })
    }
}

impl Scoped {
    /// The project's API `api`, as a history's owner: any reader of the
    /// project keeps their own.
    async fn require_api(
        &self,
        conn: &mut AnyConnection,
        collection: &CollectionId,
        api: &ItemId,
    ) -> Result<(), StoreError> {
        self.require(conn, collection, CollectionRole::Viewer).await?;
        sqlx::query(self.dialect.sql(sql::API_GET))
            .bind(api.as_str().to_string())
            .bind(collection.as_str().to_string())
            .fetch_optional(&mut *conn)
            .await
            .map_err(db)?
            .map(|_| ())
            .ok_or_else(|| StoreError::not_found(Entity::Api, api))
    }

    async fn responses(
        &self,
        conn: &mut AnyConnection,
        statement: &'static str,
        collection: &CollectionId,
        api: &ItemId,
    ) -> Result<Vec<HttpResponse>, StoreError> {
        sqlx::query(self.dialect.sql(statement))
            .bind(self.account())
            .bind(collection.as_str().to_string())
            .bind(api.as_str().to_string())
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?
            .iter()
            .map(response)
            .collect()
    }
}

/// A kept response: the whole entry is its document.
fn response(row: &AnyRow) -> Result<HttpResponse, StoreError> {
    serde_json::from_str(&rows::text(row, 0)?).map_err(db)
}

/// Reads a response summary without decoding base64 body bytes: prefers the
/// precomputed `summary` column and falls back to [`HttpResponse::summary_from_json`]
/// on `doc` for pre-migration rows.
fn response_summary(row: &AnyRow) -> Result<HttpResponse, StoreError> {
    if let Some(summary) = row.try_get::<Option<String>, _>(0).map_err(db)? {
        return serde_json::from_str(&summary).map_err(db);
    }
    HttpResponse::summary_from_json(&rows::text(row, 1)?).map_err(db)
}

impl HistoryStore for Scoped {
    fn add(&self, response: HttpResponse, keep: usize) -> StoreFuture<HttpResponse> {
        self.run(move |this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require_api(&mut tx, &response.collection, &response.api).await?;
            let kept = HttpResponse {
                id: new_id(),
                created_at: now(),
                ..response
            };
            let (collection, api) = (kept.collection.as_str().to_string(), kept.api.as_str().to_string());
            sqlx::query(this.dialect.sql(sql::RESPONSE_INSERT))
                .bind(kept.id.clone())
                .bind(this.account())
                .bind(collection.clone())
                .bind(api.clone())
                .bind(serde_json::to_string(&kept).map_err(db)?)
                .bind(serde_json::to_string(&kept.summary_ref()).map_err(db)?)
                .bind(kept.created_at.to_rfc3339())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            // The oldest beyond the newest `keep` go.
            let oldest_kept = sqlx::query(this.dialect.sql(sql::RESPONSE_OLDEST_KEPT))
                .bind(this.account())
                .bind(collection.clone())
                .bind(api.clone())
                .bind(keep.max(1) as i64 - 1)
                .fetch_optional(&mut *tx)
                .await
                .map_err(db)?;
            if let Some(row) = oldest_kept {
                sqlx::query(this.dialect.sql(sql::RESPONSES_TRIM))
                    .bind(this.account())
                    .bind(collection)
                    .bind(api)
                    .bind(row.try_get::<i64, _>(0).map_err(db)?)
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
            }
            tx.commit().await.map_err(db)?;
            Ok(kept)
        })
    }

    fn list(&self, collection: CollectionId, api: ItemId) -> StoreFuture<Vec<HttpResponse>> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require_api(&mut conn, &collection, &api).await?;
            this.responses(&mut conn, sql::RESPONSES_OF, &collection, &api).await
        })
    }

    fn summaries(&self, collection: CollectionId, api: ItemId) -> StoreFuture<Vec<HttpResponse>> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require_api(&mut conn, &collection, &api).await?;
            sqlx::query(this.dialect.sql(sql::RESPONSE_SUMMARIES_OF))
                .bind(this.account())
                .bind(collection.as_str().to_string())
                .bind(api.as_str().to_string())
                .fetch_all(&mut *conn)
                .await
                .map_err(db)?
                .iter()
                .map(response_summary)
                .collect()
        })
    }

    /// PERF-9: read by its id, not found in the whole list.
    fn get(&self, collection: CollectionId, api: ItemId, id: String) -> StoreFuture<HttpResponse> {
        self.run(move |this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require_api(&mut conn, &collection, &api).await?;
            let row = sqlx::query(this.dialect.sql(sql::RESPONSE_GET))
                .bind(this.account())
                .bind(collection.as_str().to_string())
                .bind(api.as_str().to_string())
                .bind(id.clone())
                .fetch_optional(&mut *conn)
                .await
                .map_err(db)?;
            match row {
                Some(row) => response(&row),
                None => Err(StoreError::NotFound {
                    what: Entity::Response,
                    id,
                }),
            }
        })
    }

    fn recent(&self, collection: CollectionId, limit: usize) -> StoreFuture<Vec<HttpResponse>> {
        self.run(move |this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            sqlx::query(this.dialect.sql(sql::RESPONSES_RECENT))
                .bind(this.account())
                .bind(collection.as_str().to_string())
                .bind(limit as i64)
                .fetch_all(&mut *conn)
                .await
                .map_err(db)?
                .iter()
                .map(response_summary)
                .collect()
        })
    }

    fn latest(&self, collection: CollectionId, apis: Vec<ItemId>) -> StoreFuture<Vec<HttpResponse>> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            let mut found = Vec::new();
            for api in &apis {
                found.extend(
                    this.responses(&mut conn, sql::RESPONSE_NEWEST, &collection, api)
                        .await?,
                );
            }
            Ok(found)
        })
    }

    fn clear(&self, collection: CollectionId, api: ItemId) -> StoreFuture<()> {
        self.run(|this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            this.require_api(&mut conn, &collection, &api).await?;
            sqlx::query(this.dialect.sql(sql::RESPONSES_CLEAR))
                .bind(this.account())
                .bind(collection.as_str().to_string())
                .bind(api.as_str().to_string())
                .execute(&mut *conn)
                .await
                .map_err(db)?;
            Ok(())
        })
    }

    /// The account's own, of every project; nobody else's.
    fn clear_all(&self) -> StoreFuture<()> {
        self.run(|this| async move {
            sqlx::query(this.dialect.sql(sql::RESPONSES_CLEAR_ALL))
                .bind(this.account())
                .execute(&this.pool)
                .await
                .map_err(db)?;
            Ok(())
        })
    }
}

/// The key a cookie is kept under: its domain, path and name, hashed.
fn cookie_key(domain: &str, path: &str, name: &str) -> String {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(format!("{domain}\t{path}\t{name}").as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The account's own: no project, so no role to work out.
impl CookieStore for Scoped {
    fn list(&self, scope: CookieScope) -> StoreFuture<Vec<Cookie>> {
        self.run(move |this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            if let Some(collection) = scope.project() {
                this.require(&mut conn, collection, CollectionRole::Viewer).await?;
            }
            let found = sqlx::query(this.dialect.sql(sql::COOKIES_OF))
                .bind(this.account())
                .bind(scope.collection_str().to_string())
                .fetch_all(&mut *conn)
                .await
                .map_err(db)?;
            let mut cookies: Vec<Cookie> = found
                .iter()
                .map(|row| serde_json::from_str(&rows::text(row, 0)?).map_err(db))
                .collect::<Result<_, _>>()?;
            sort_cookies(&mut cookies);
            Ok(cookies)
        })
    }

    fn put(&self, scope: CookieScope, cookies: Vec<Cookie>) -> StoreFuture<()> {
        self.run(move |this| async move {
            let at = now();
            let mut tx = this.pool.begin().await.map_err(db)?;
            if let Some(collection) = scope.project() {
                this.require(&mut tx, collection, CollectionRole::Viewer).await?;
            }
            let col = scope.collection_str().to_string();
            for cookie in cookies {
                let key = cookie_key(&cookie.domain, &cookie.path, &cookie.name);
                if cookie.is_expired(at) {
                    sqlx::query(this.dialect.sql(sql::COOKIE_DELETE))
                        .bind(this.account())
                        .bind(col.clone())
                        .bind(key)
                        .execute(&mut *tx)
                        .await
                        .map_err(db)?;
                } else {
                    sqlx::query(this.dialect.pick(&sql::COOKIE_UPSERT))
                        .bind(this.account())
                        .bind(col.clone())
                        .bind(key)
                        .bind(serde_json::to_string(&cookie).map_err(db)?)
                        .execute(&mut *tx)
                        .await
                        .map_err(db)?;
                }
            }
            tx.commit().await.map_err(db)
        })
    }

    fn delete(&self, scope: CookieScope, domain: String, path: String, name: String) -> StoreFuture<()> {
        self.run(move |this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            if let Some(collection) = scope.project() {
                this.require(&mut conn, collection, CollectionRole::Viewer).await?;
            }
            sqlx::query(this.dialect.sql(sql::COOKIE_DELETE))
                .bind(this.account())
                .bind(scope.collection_str().to_string())
                .bind(cookie_key(&domain, &path, &name))
                .execute(&mut *conn)
                .await
                .map_err(db)?;
            Ok(())
        })
    }

    fn clear(&self, scope: CookieScope) -> StoreFuture<()> {
        self.run(move |this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            if let Some(collection) = scope.project() {
                this.require(&mut conn, collection, CollectionRole::Viewer).await?;
            }
            sqlx::query(this.dialect.sql(sql::COOKIES_CLEAR))
                .bind(this.account())
                .bind(scope.collection_str().to_string())
                .execute(&mut *conn)
                .await
                .map_err(db)?;
            Ok(())
        })
    }
}
