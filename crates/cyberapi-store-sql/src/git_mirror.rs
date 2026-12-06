//! G9: server-side git mirror outbox, unpushed status lookup, and worker queue operations.

use crate::scoped::Scoped;
use crate::sql::{self, Dialect};
use crate::{SqlStore, db, now, rows};
use cyberapi_core::access::CollectionRole;
use cyberapi_core::dir_format::mirror_dir;
use cyberapi_core::sync::ProjectConfig;
use cyberapi_core::{AccountId, CollectionId, TeamId, Timestamp};
use cyberapi_store::StoreError;
use sqlx::{AnyConnection, Row as _};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::sync::Notify;

/// Cap on unpushed revisions retained per project in `git_mirror_queue`.
const MAX_QUEUED_MIRROR_REVISIONS: usize = 100;

/// Bridge-level git mirror configuration attached to `SqlStore`.
#[derive(Clone, Debug)]
pub(crate) struct GitMirrorState {
    allow: HashSet<String>,
    notify: Arc<Notify>,
}

impl GitMirrorState {
    pub(crate) fn new(allow: Vec<String>, notify: Arc<Notify>) -> Self {
        let allow = allow
            .into_iter()
            .map(|entry| entry.trim().to_string())
            .filter(|entry| !entry.is_empty())
            .collect();
        Self { allow, notify }
    }

    fn allows(&self, info: &MirrorOwnerInfo) -> bool {
        if self.allow.is_empty() {
            return true;
        }
        let owner_dir = info.owner_dir_name();
        self.allow.contains(&info.collection)
            || self.allow.contains(&info.team_id)
            || self.allow.contains(&owner_dir)
            || (!info.personal && self.allow.contains(&info.team_name))
    }
}

/// One pending revision queued for git mirroring.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitMirrorJob {
    pub seq: i64,
    pub collection: CollectionId,
    pub revision: u64,
    pub project_name: String,
    pub target_dir: String,
    pub previous_dir: Option<String>,
    pub actor_name: String,
    pub actor_display: String,
    pub deleted: bool,
    pub doc: String,
    pub created_at: Timestamp,
}

/// Outcome metadata recorded back into SQL once a queued revision is pushed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletedMirrorJob {
    pub seq: i64,
    pub collection: CollectionId,
    pub revision: u64,
    pub target_dir: String,
    pub deleted: bool,
}

/// Resolved repository directory hints for importing a server project from Git mirror (`G9b`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MirrorProjectPaths {
    pub current_dir: String,
    pub last_pushed_dir: Option<String>,
}

struct MirrorOwnerInfo {
    collection: String,
    name: String,
    description: String,
    revision: u64,
    team_id: String,
    team_name: String,
    personal: bool,
    owner_account_name: Option<String>,
}

impl MirrorOwnerInfo {
    fn from_row(row: &sqlx::any::AnyRow) -> Result<Self, StoreError> {
        let personal_of = row.try_get::<Option<String>, _>(6).map_err(db)?;
        let owner_account_name = row.try_get::<Option<String>, _>(7).map_err(db)?;
        Ok(Self {
            collection: rows::text(row, 0)?,
            name: rows::text(row, 1)?,
            description: rows::text(row, 2)?,
            revision: u64::try_from(row.try_get::<i64, _>(3).map_err(db)?).unwrap_or_default(),
            team_id: rows::text(row, 4)?,
            team_name: rows::text(row, 5)?,
            personal: personal_of.is_some(),
            owner_account_name,
        })
    }

    fn owner_label(&self) -> &str {
        if self.personal {
            self.owner_account_name.as_deref().unwrap_or(self.team_name.as_str())
        } else {
            self.team_name.as_str()
        }
    }

    fn owner_dir_name(&self) -> String {
        if self.personal {
            format!("personal-{}", self.owner_label())
        } else {
            self.team_name.clone()
        }
    }

    fn target_dir(&self) -> String {
        mirror_dir(self.owner_label(), self.personal, &self.name, &self.collection)
    }
}

impl SqlStore {
    /// Enables mirror queueing for project writes and returns the wakeup notifier
    /// signaled after transactions commit.
    pub fn enable_git_mirror(&mut self, allow: Vec<String>) -> Arc<Notify> {
        let notify = Arc::new(Notify::new());
        self.git_mirror = Some(Arc::new(GitMirrorState::new(allow, notify.clone())));
        notify
    }

    pub(crate) fn wake_git_mirror(&self) {
        if let Some(mirror) = &self.git_mirror {
            mirror.notify.notify_one();
        }
    }

    /// Reads up to `limit` queued mirror jobs in oldest-first order.
    pub async fn pending_git_mirror_batch(&self, limit: usize) -> Result<Vec<GitMirrorJob>, StoreError> {
        let found = sqlx::query(self.dialect.sql(sql::GIT_MIRROR_PENDING_BATCH))
            .bind(i64::try_from(limit).unwrap_or(i64::MAX))
            .fetch_all(&self.pool)
            .await
            .map_err(db)?;
        found
            .iter()
            .map(|row| {
                Ok(GitMirrorJob {
                    seq: row.try_get::<i64, _>(0).map_err(db)?,
                    collection: CollectionId::new(rows::text(row, 1)?),
                    revision: u64::try_from(row.try_get::<i64, _>(2).map_err(db)?).unwrap_or_default(),
                    project_name: rows::text(row, 3)?,
                    target_dir: rows::text(row, 4)?,
                    actor_name: rows::text(row, 5)?,
                    actor_display: rows::text(row, 6)?,
                    deleted: row.try_get::<i32, _>(7).map_err(db)? != 0,
                    doc: rows::text(row, 8)?,
                    created_at: Timestamp::parse_lenient(&rows::text(row, 9)?),
                    previous_dir: row.try_get::<Option<String>, _>(10).map_err(db)?,
                })
            })
            .collect()
    }

    /// Records completed mirror pushes, updating tracked paths and pruning queue rows.
    pub async fn complete_git_mirror_jobs(&self, done: &[CompletedMirrorJob]) -> Result<(), StoreError> {
        if done.is_empty() {
            return Ok(());
        }
        let mut tx = self.pool.begin().await.map_err(db)?;
        for job in done {
            sqlx::query(self.dialect.sql(sql::GIT_MIRROR_QUEUE_DELETE))
                .bind(job.seq)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            if job.deleted {
                sqlx::query(self.dialect.sql(sql::GIT_MIRROR_PROJECT_DELETE))
                    .bind(job.collection.as_str().to_string())
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
            } else {
                sqlx::query(self.dialect.pick(&sql::GIT_MIRROR_PROJECT_UPSERT))
                    .bind(job.collection.as_str().to_string())
                    .bind(job.target_dir.clone())
                    .bind(i64::try_from(job.revision).unwrap_or(i64::MAX))
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
            }
        }
        tx.commit().await.map_err(db)
    }

    /// Marks queued revisions as failed so `VersionStore` surfaces `mirror_unpushed`.
    pub async fn fail_git_mirror_jobs(&self, seqs: &[i64], error: &str) -> Result<(), StoreError> {
        if seqs.is_empty() {
            return Ok(());
        }
        let truncated: String = error.chars().take(1024).collect();
        let mut tx = self.pool.begin().await.map_err(db)?;
        for seq in seqs {
            sqlx::query(self.dialect.sql(sql::GIT_MIRROR_QUEUE_MARK_FAILED))
                .bind(truncated.clone())
                .bind(*seq)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        }
        tx.commit().await.map_err(db)
    }

    /// Resolves whether `collection` is eligible for git mirroring and returns
    /// candidate repository paths once `account` is verified to hold `needed` role.
    pub async fn resolve_git_mirror_project(
        &self,
        account: &AccountId,
        collection: &CollectionId,
        needed: CollectionRole,
    ) -> Result<Option<MirrorProjectPaths>, StoreError> {
        let Some(mirror) = self.git_mirror.as_ref() else {
            return Ok(None);
        };
        let mut conn = self.pool.acquire().await.map_err(db)?;
        let scoped = Scoped::new(self.clone(), account.clone());
        scoped.require(&mut conn, collection, needed).await?;
        let Some(info) = fetch_owner_info(&mut conn, self.dialect, collection).await? else {
            return Ok(None);
        };
        let last_pushed_dir = sqlx::query(self.dialect.sql(sql::GIT_MIRROR_PROJECT_LAST_DIR))
            .bind(collection.as_str().to_string())
            .fetch_optional(&mut *conn)
            .await
            .map_err(db)?
            .map(|row| rows::text(&row, 0))
            .transpose()?;
        let tracked = last_pushed_dir.is_some() || is_tracked(&mut conn, self.dialect, collection).await?;
        if !tracked && !mirror.allows(&info) {
            return Ok(None);
        }
        Ok(Some(MirrorProjectPaths {
            current_dir: info.target_dir(),
            last_pushed_dir,
        }))
    }
}

/// Returns revisions of `collection` whose git mirror push has failed and not yet caught up.
pub(crate) async fn unpushed_revisions(
    conn: &mut AnyConnection,
    dialect: Dialect,
    collection: &CollectionId,
) -> Result<Vec<u64>, StoreError> {
    let failed_row = sqlx::query(dialect.sql(sql::GIT_MIRROR_UNPUSHED_HAS_FAILED))
        .bind(collection.as_str().to_string())
        .fetch_one(&mut *conn)
        .await
        .map_err(db)?;
    let has_failed = failed_row.try_get::<i64, _>(0).map_err(db)? > 0;
    if !has_failed {
        return Ok(Vec::new());
    }
    let rows = sqlx::query(dialect.sql(sql::GIT_MIRROR_UNPUSHED_REVISIONS))
        .bind(collection.as_str().to_string())
        .fetch_all(&mut *conn)
        .await
        .map_err(db)?;
    Ok(rows
        .iter()
        .filter_map(|row| row.try_get::<i64, _>(0).ok())
        .filter_map(|rev| u64::try_from(rev).ok())
        .collect())
}

/// Enqueues the current project snapshot from DB after `touch` or metadata update.
pub(crate) async fn enqueue_from_db(
    scoped: &Scoped,
    conn: &mut AnyConnection,
    collection: &CollectionId,
) -> Result<(), StoreError> {
    let Some(mirror) = scoped.store.git_mirror.as_ref() else {
        return Ok(());
    };
    let Some(info) = fetch_owner_info(conn, scoped.dialect, collection).await? else {
        return Ok(());
    };
    if !mirror.allows(&info) {
        return Ok(());
    }
    let config = scoped
        .config_of(conn, collection, info.name.clone(), info.description.clone())
        .await?;
    insert_queue_entry(scoped, conn, &info, info.revision, false, &config).await
}

/// Enqueues a sync/replace snapshot using the already-in-memory `ProjectConfig`.
pub(crate) async fn enqueue_with_config(
    scoped: &Scoped,
    conn: &mut AnyConnection,
    collection: &CollectionId,
    revision: u64,
    config: &ProjectConfig,
) -> Result<(), StoreError> {
    let Some(mirror) = scoped.store.git_mirror.as_ref() else {
        return Ok(());
    };
    let Some(mut info) = fetch_owner_info(conn, scoped.dialect, collection).await? else {
        return Ok(());
    };
    info.name = config.name.clone();
    info.description = config.description.clone();
    if !mirror.allows(&info) {
        return Ok(());
    }
    insert_queue_entry(scoped, conn, &info, revision, false, config).await
}

/// Enqueues a subdirectory deletion commit before `COLLECTION_DELETE` removes the project row.
pub(crate) async fn enqueue_delete(
    scoped: &Scoped,
    conn: &mut AnyConnection,
    collection: &CollectionId,
) -> Result<(), StoreError> {
    let Some(mirror) = scoped.store.git_mirror.as_ref() else {
        return Ok(());
    };
    let Some(info) = fetch_owner_info(conn, scoped.dialect, collection).await? else {
        return Ok(());
    };
    let tracked = is_tracked(conn, scoped.dialect, collection).await?;
    if !tracked && !mirror.allows(&info) {
        return Ok(());
    }
    if info.revision == 0 && !tracked {
        return Ok(());
    }
    insert_delete_entry(scoped, conn, &info).await
}

/// Enqueues a directory move commit after transferring a project to another team.
pub(crate) async fn enqueue_after_transfer(
    scoped: &Scoped,
    conn: &mut AnyConnection,
    collection: &CollectionId,
) -> Result<(), StoreError> {
    let Some(mirror) = scoped.store.git_mirror.as_ref() else {
        return Ok(());
    };
    let Some(info) = fetch_owner_info(conn, scoped.dialect, collection).await? else {
        return Ok(());
    };
    let tracked = is_tracked(conn, scoped.dialect, collection).await?;
    if info.revision == 0 && !tracked {
        return Ok(());
    }
    if !mirror.allows(&info) {
        if tracked {
            return insert_delete_entry(scoped, conn, &info).await;
        }
        return Ok(());
    }
    let config = scoped
        .config_of(conn, collection, info.name.clone(), info.description.clone())
        .await?;
    insert_queue_entry(scoped, conn, &info, info.revision, false, &config).await
}

/// Enqueues directory move commits for projects owned by `team_id` after `rename_team`.
pub(crate) async fn enqueue_team_projects(
    scoped: &Scoped,
    conn: &mut AnyConnection,
    team_id: &TeamId,
) -> Result<(), StoreError> {
    let Some(mirror) = scoped.store.git_mirror.as_ref() else {
        return Ok(());
    };
    let rows = sqlx::query(scoped.dialect.sql(sql::TEAM_COLLECTIONS))
        .bind(team_id.as_str().to_string())
        .fetch_all(&mut *conn)
        .await
        .map_err(db)?;
    for row in &rows {
        let info = MirrorOwnerInfo::from_row(row)?;
        let collection = CollectionId::new(info.collection.clone());
        let tracked = is_tracked(conn, scoped.dialect, &collection).await?;
        if (info.revision == 0 && !tracked) || (!tracked && !mirror.allows(&info)) {
            continue;
        }
        let config = scoped
            .config_of(conn, &collection, info.name.clone(), info.description.clone())
            .await?;
        insert_queue_entry(scoped, conn, &info, info.revision, false, &config).await?;
    }
    Ok(())
}

async fn fetch_owner_info(
    conn: &mut AnyConnection,
    dialect: Dialect,
    collection: &CollectionId,
) -> Result<Option<MirrorOwnerInfo>, StoreError> {
    sqlx::query(dialect.sql(sql::COLLECTION_MIRROR_INFO))
        .bind(collection.as_str().to_string())
        .fetch_optional(&mut *conn)
        .await
        .map_err(db)?
        .map(|row| MirrorOwnerInfo::from_row(&row))
        .transpose()
}

async fn is_tracked(conn: &mut AnyConnection, dialect: Dialect, collection: &CollectionId) -> Result<bool, StoreError> {
    let id = collection.as_str().to_string();
    let row = sqlx::query(dialect.sql(sql::GIT_MIRROR_TRACKED))
        .bind(id.clone())
        .bind(id)
        .fetch_one(&mut *conn)
        .await
        .map_err(db)?;
    Ok(row.try_get::<i64, _>(0).map_err(db)? > 0)
}

async fn actor_identity(scoped: &Scoped, conn: &mut AnyConnection) -> Result<(String, String), StoreError> {
    let row = sqlx::query(scoped.dialect.sql(sql::ACCOUNT_INFO))
        .bind(scoped.account())
        .fetch_optional(&mut *conn)
        .await
        .map_err(db)?;
    let Some(row) = row else {
        return Ok((scoped.account(), scoped.account()));
    };
    let name = rows::text(&row, 1)?;
    let display = rows::text(&row, 2)?;
    let display = if display.trim().is_empty() {
        name.clone()
    } else {
        display
    };
    Ok((name, display))
}

async fn insert_delete_entry(
    scoped: &Scoped,
    conn: &mut AnyConnection,
    info: &MirrorOwnerInfo,
) -> Result<(), StoreError> {
    insert_raw_entry(scoped, conn, info, info.revision, true, String::new()).await
}

async fn insert_queue_entry(
    scoped: &Scoped,
    conn: &mut AnyConnection,
    info: &MirrorOwnerInfo,
    revision: u64,
    deleted: bool,
    config: &ProjectConfig,
) -> Result<(), StoreError> {
    let doc = serde_json::to_string(config).map_err(db)?;
    insert_raw_entry(scoped, conn, info, revision, deleted, doc).await
}

async fn insert_raw_entry(
    scoped: &Scoped,
    conn: &mut AnyConnection,
    info: &MirrorOwnerInfo,
    revision: u64,
    deleted: bool,
    doc: String,
) -> Result<(), StoreError> {
    let (actor_name, actor_display) = actor_identity(scoped, conn).await?;
    sqlx::query(scoped.dialect.sql(sql::GIT_MIRROR_QUEUE_INSERT))
        .bind(info.collection.clone())
        .bind(i64::try_from(revision).unwrap_or(i64::MAX))
        .bind(info.name.clone())
        .bind(info.target_dir())
        .bind(actor_name)
        .bind(actor_display)
        .bind(i32::from(deleted))
        .bind(doc)
        .bind(now().to_rfc3339())
        .execute(&mut *conn)
        .await
        .map_err(db)?;
    trim_queue(conn, scoped.dialect, &info.collection).await?;
    scoped.queued_mirror.store(true, Ordering::Release);
    Ok(())
}

async fn trim_queue(conn: &mut AnyConnection, dialect: Dialect, collection: &str) -> Result<(), StoreError> {
    let oldest_kept = sqlx::query(dialect.sql(sql::GIT_MIRROR_QUEUE_OLDEST_KEPT))
        .bind(collection.to_string())
        .bind((MAX_QUEUED_MIRROR_REVISIONS - 1) as i64)
        .fetch_optional(&mut *conn)
        .await
        .map_err(db)?;
    if let Some(row) = oldest_kept {
        sqlx::query(dialect.sql(sql::GIT_MIRROR_QUEUE_TRIM))
            .bind(collection.to_string())
            .bind(row.try_get::<i64, _>(0).map_err(db)?)
            .execute(&mut *conn)
            .await
            .map_err(db)?;
    }
    Ok(())
}
