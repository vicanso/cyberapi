//! Server-side scheduled OpenAPI / import source auto-sync persistence.
//!
//! Stores per-(collection, scope) sync status and scheduling metadata in
//! `source_sync_state` and coordinates reading/committing snapshots under
//! optimistic revision checks without needing a client session.

use crate::scoped::{Scoped, settings_of};
use crate::{SqlStore, db, rows, sql};
use cyberapi_core::access::CollectionRole;
use cyberapi_core::model::{Collection, FolderSettings, ProjectSettings};
use cyberapi_core::prefs::clamp_source_sync_minutes;
use cyberapi_core::sync::ProjectConfig;
use cyberapi_core::{AccountId, CollectionId, ItemId};
use cyberapi_store::StoreError;
use sqlx::Row as _;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::sync::Notify;

/// Recorded actor name in `project_versions` and git mirror commits for
/// bridge-side automatic source syncs.
pub const SOURCE_SYNC_ACTOR: &str = "source-sync";

/// Scope value in `source_sync_state` for a project-level `ImportSource`.
pub const PROJECT_SCOPE: &str = "project";

/// A scheduled project or folder source whose sync interval is due.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduledSource {
    pub collection: CollectionId,
    pub scope: String,
    pub folder: Option<ItemId>,
    pub url: String,
    pub interval_minutes: u32,
    pub last_success_unix: Option<i64>,
}

/// Persisted status record for one scheduled source target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceSyncRecord {
    pub collection: CollectionId,
    pub scope: String,
    pub folder: Option<ItemId>,
    pub url: String,
    pub last_attempt_unix: Option<i64>,
    pub last_success_unix: Option<i64>,
    pub next_run_unix: i64,
    pub last_status: String,
    pub last_error: Option<String>,
    pub added_count: u32,
    pub updated_count: u32,
}

pub fn scope_for(folder: Option<&ItemId>) -> String {
    match folder {
        Some(id) => id.as_str().to_string(),
        None => PROJECT_SCOPE.to_string(),
    }
}

fn folder_from_scope(scope: &str) -> Option<ItemId> {
    (scope != PROJECT_SCOPE).then(|| ItemId::new(scope))
}

fn row_to_record(row: &sqlx::any::AnyRow) -> Result<SourceSyncRecord, StoreError> {
    let collection = CollectionId::new(rows::text(row, 0)?);
    let scope = rows::text(row, 1)?;
    let url = rows::text(row, 2)?;
    let last_attempt_unix = row.try_get::<Option<i64>, _>(3).map_err(db)?;
    let last_success_unix = row.try_get::<Option<i64>, _>(4).map_err(db)?;
    let next_run_unix = row.try_get::<i64, _>(5).map_err(db)?;
    let last_status = rows::text(row, 6)?;
    let last_error = row.try_get::<Option<String>, _>(7).map_err(db)?;
    let added_count = u32::try_from(row.try_get::<i32, _>(8).map_err(db)?).unwrap_or(0);
    let updated_count = u32::try_from(row.try_get::<i32, _>(9).map_err(db)?).unwrap_or(0);
    Ok(SourceSyncRecord {
        collection,
        folder: folder_from_scope(&scope),
        scope,
        url,
        last_attempt_unix,
        last_success_unix,
        next_run_unix,
        last_status,
        last_error,
        added_count,
        updated_count,
    })
}

struct Target {
    collection: CollectionId,
    scope: String,
    folder: Option<ItemId>,
    url: String,
    interval_minutes: u32,
}

impl SqlStore {
    /// Notifier woken whenever a project or folder saves a scheduled auto-sync source.
    pub fn source_sync_wakeup(&self) -> Arc<Notify> {
        self.source_sync_wakeup.clone()
    }

    pub(crate) fn wake_source_sync(&self) {
        self.source_sync_wakeup.notify_one();
    }

    /// Scans scheduled project/folder sources, prunes orphaned `source_sync_state`
    /// rows, and returns targets due at or before `now_unix`.
    pub async fn due_sources(&self, now_unix: i64) -> Result<Vec<ScheduledSource>, StoreError> {
        let mut conn = self.pool.acquire().await.map_err(db)?;
        let project_rows = sqlx::query(self.dialect.sql(sql::PROJECT_SETTINGS_ALL))
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?;
        let folder_rows = sqlx::query(self.dialect.sql(sql::FOLDER_SETTINGS_ALL))
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?;

        let mut targets = Vec::new();
        let mut active_keys = HashSet::new();

        for row in project_rows {
            let collection_id = rows::text(&row, 0)?;
            let settings: ProjectSettings = settings_of(&rows::text(&row, 1)?);
            if let Some(source) = settings.source
                && let Some(minutes) = source.auto_sync_minutes
            {
                let url = source.url.trim().to_string();
                if !url.is_empty() {
                    let scope = PROJECT_SCOPE.to_string();
                    active_keys.insert((collection_id.clone(), scope.clone()));
                    targets.push(Target {
                        collection: CollectionId::new(collection_id),
                        scope,
                        folder: None,
                        url,
                        interval_minutes: clamp_source_sync_minutes(minutes),
                    });
                }
            }
        }

        for row in folder_rows {
            let folder_id = rows::text(&row, 0)?;
            let collection_id = rows::text(&row, 1)?;
            let settings: FolderSettings = settings_of(&rows::text(&row, 2)?);
            if let (Some(raw_url), Some(minutes)) = (settings.source, settings.source_auto_sync_minutes) {
                let url = raw_url.trim().to_string();
                if !url.is_empty() {
                    active_keys.insert((collection_id.clone(), folder_id.clone()));
                    targets.push(Target {
                        collection: CollectionId::new(collection_id),
                        scope: folder_id.clone(),
                        folder: Some(ItemId::new(folder_id)),
                        url,
                        interval_minutes: clamp_source_sync_minutes(minutes),
                    });
                }
            }
        }

        let state_rows = sqlx::query(self.dialect.sql(sql::SOURCE_SYNC_STATE_ALL))
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?;
        let mut states = HashMap::new();
        for row in state_rows {
            let record = row_to_record(&row)?;
            let key = (record.collection.as_str().to_string(), record.scope.clone());
            if !active_keys.contains(&key) {
                sqlx::query(self.dialect.sql(sql::SOURCE_SYNC_STATE_DELETE))
                    .bind(key.0)
                    .bind(key.1)
                    .execute(&mut *conn)
                    .await
                    .map_err(db)?;
            } else {
                states.insert(key, record);
            }
        }

        let mut due = Vec::new();
        for target in targets {
            let key = (target.collection.as_str().to_string(), target.scope.clone());
            let (is_due, last_success_unix) = match states.get(&key) {
                None => (true, None),
                Some(state) if state.url != target.url => (true, None),
                Some(state) => {
                    let interval_secs = i64::from(target.interval_minutes) * 60;
                    let effective_next = match state.last_attempt_unix {
                        Some(last) => state.next_run_unix.min(last.saturating_add(interval_secs)),
                        None => state.next_run_unix,
                    };
                    (effective_next <= now_unix, state.last_success_unix)
                }
            };
            if is_due {
                due.push(ScheduledSource {
                    collection: target.collection,
                    scope: target.scope,
                    folder: target.folder,
                    url: target.url,
                    interval_minutes: target.interval_minutes,
                    last_success_unix,
                });
            }
        }

        due.sort_by(|a, b| {
            a.collection
                .as_str()
                .cmp(b.collection.as_str())
                .then(a.scope.cmp(&b.scope))
        });
        Ok(due)
    }

    /// Persists the outcome of one source sync attempt.
    pub async fn record_source_sync(&self, record: &SourceSyncRecord) -> Result<(), StoreError> {
        sqlx::query(self.dialect.pick(&sql::SOURCE_SYNC_STATE_UPSERT))
            .bind(record.collection.as_str().to_string())
            .bind(record.scope.clone())
            .bind(record.url.clone())
            .bind(record.last_attempt_unix)
            .bind(record.last_success_unix)
            .bind(record.next_run_unix)
            .bind(record.last_status.clone())
            .bind(record.last_error.clone())
            .bind(i32::try_from(record.added_count).unwrap_or(i32::MAX))
            .bind(i32::try_from(record.updated_count).unwrap_or(i32::MAX))
            .execute(&self.pool)
            .await
            .map_err(db)?;
        Ok(())
    }

    /// Lists persisted source sync statuses for `collection` after verifying `account`
    /// has at least viewer access.
    pub async fn source_sync_statuses(
        &self,
        account: AccountId,
        collection: &CollectionId,
    ) -> Result<Vec<SourceSyncRecord>, StoreError> {
        let scoped = Scoped::new(self.clone(), account);
        let mut conn = self.pool.acquire().await.map_err(db)?;
        scoped.require(&mut conn, collection, CollectionRole::Viewer).await?;
        let rows = sqlx::query(self.dialect.sql(sql::SOURCE_SYNC_STATE_OF))
            .bind(collection.as_str().to_string())
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?;
        rows.iter().map(row_to_record).collect()
    }

    /// Loads `collection` and its full [`ProjectConfig`] for server-side source sync.
    /// Returns `Ok(None)` when the collection no longer exists.
    pub async fn load_project_for_source_sync(
        &self,
        collection: &CollectionId,
    ) -> Result<Option<(Collection, ProjectConfig)>, StoreError> {
        let scoped = Scoped::new(self.clone(), AccountId::new(SOURCE_SYNC_ACTOR));
        let mut conn = self.pool.acquire().await.map_err(db)?;
        let row = sqlx::query(self.dialect.sql(sql::COLLECTION_GET))
            .bind(collection.as_str().to_string())
            .fetch_optional(&mut *conn)
            .await
            .map_err(db)?;
        let Some(row) = row else {
            return Ok(None);
        };
        let mut col = rows::collection(&row, 0)?;
        col.role = CollectionRole::Manager;
        let config = scoped
            .config_of(&mut conn, collection, col.name.clone(), col.description.clone())
            .await?;
        Ok(Some((col, config)))
    }

    /// Commits a server-side merged [`ProjectConfig`] against `base_revision`.
    /// Returns `Ok(None)` when another writer updated the project concurrently (`Stale`).
    pub async fn commit_source_sync(
        &self,
        collection: &CollectionId,
        base_revision: u64,
        config: ProjectConfig,
    ) -> Result<Option<u64>, StoreError> {
        let scoped = Scoped::new(self.clone(), AccountId::new(SOURCE_SYNC_ACTOR));
        match scoped
            .replace_as_system(collection.clone(), config, base_revision, SOURCE_SYNC_ACTOR)
            .await
        {
            Ok(revision) => Ok(Some(revision)),
            Err(StoreError::Stale { .. }) => Ok(None),
            Err(err) => Err(err),
        }
    }
}
