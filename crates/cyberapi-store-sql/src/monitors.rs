//! G7: SQL persistence for scheduled monitors, AES-GCM encrypted monitor
//! credentials, and project notification channels (shared with R16a).

use crate::monitor_crypto::{decrypt_secret, encrypt_secret};
use crate::scoped::Scoped;
use crate::{SqlStore, db, new_id, now, rows, sql};
use cyberapi_core::Timestamp;
use cyberapi_core::access::CollectionRole;
use cyberapi_core::monitor::{
    ChannelInput, ChannelKind, CronSchedule, DEFAULT_MIN_INTERVAL_SECS, DEFAULT_MONITOR_RUN_LIMIT, Monitor,
    MonitorHealth, MonitorInput, MonitorsSnapshot, NotificationChannel, redact_channel_url,
};
use cyberapi_core::run_record::RunRecord;
use cyberapi_core::secrets::SecretValues;
use cyberapi_core::sync::ProjectConfig;
use cyberapi_core::versions::ChangeSummary;
use cyberapi_core::{AccountId, CollectionId, EnvironmentId, ItemId, VariableId};
use cyberapi_store::rules::required_name;
use cyberapi_store::{Entity, MonitorStore, Refusal, StoreError, StoreFuture};
use sqlx::{AnyConnection, Row as _};
use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, RwLock};
use tokio::sync::Notify;

/// Event emitted after a non-empty server project sync commits (R16a).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectSyncEvent {
    pub collection: CollectionId,
    pub project_name: String,
    pub actor: String,
    pub revision: u64,
    pub version_id: Option<String>,
    pub synced_at: Timestamp,
    pub summary: ChangeSummary,
}

/// Bridge callback invoked by `MonitorStore::trigger` (`Run now`) and R16a sync events.
pub trait MonitorRunner: Send + Sync {
    fn run_now(&self, collection: CollectionId, id: String) -> StoreFuture<RunRecord>;

    fn on_project_synced(&self, _event: ProjectSyncEvent) {}
}

#[derive(Clone)]
pub(crate) struct MonitorConfigState {
    pub(crate) key: Option<[u8; 32]>,
    pub(crate) min_interval_secs: u64,
    pub(crate) keep_runs: usize,
    pub(crate) runner: Arc<RwLock<Option<Arc<dyn MonitorRunner>>>>,
    pub(crate) wakeup: Arc<Notify>,
}

impl Default for MonitorConfigState {
    fn default() -> Self {
        Self {
            key: None,
            min_interval_secs: DEFAULT_MIN_INTERVAL_SECS,
            keep_runs: DEFAULT_MONITOR_RUN_LIMIT,
            runner: Arc::new(RwLock::new(None)),
            wakeup: Arc::new(Notify::new()),
        }
    }
}

/// Summary row of a due monitor returned by [`SqlStore::due_monitors`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MonitorRow {
    pub id: String,
    pub collection: CollectionId,
}

/// Claimed monitor ready for isolated execution on the bridge.
pub struct ClaimedMonitor {
    pub monitor: Monitor,
    pub project_name: String,
    pub config: ProjectConfig,
    pub secrets: SecretValues,
    pub previous_status: Option<MonitorHealth>,
}

struct StoredMonitor {
    monitor: Monitor,
    credentials: BTreeMap<VariableId, String>,
}

fn channel_kind_from_str(raw: &str) -> ChannelKind {
    match raw {
        "feishu" => ChannelKind::Feishu,
        "dingTalk" | "dingtalk" => ChannelKind::DingTalk,
        "weCom" | "wecom" => ChannelKind::WeCom,
        "slack" => ChannelKind::Slack,
        _ => ChannelKind::Webhook,
    }
}

fn health_from_str(raw: &str) -> Option<MonitorHealth> {
    match raw {
        "passing" => Some(MonitorHealth::Passing),
        "failing" => Some(MonitorHealth::Failing),
        _ => None,
    }
}

fn health_as_str(health: MonitorHealth) -> &'static str {
    match health {
        MonitorHealth::Passing => "passing",
        MonitorHealth::Failing => "failing",
    }
}

fn channel_from_row(row: &sqlx::any::AnyRow) -> Result<NotificationChannel, StoreError> {
    Ok(NotificationChannel {
        id: rows::text(row, 0)?,
        collection: CollectionId::new(rows::text(row, 1)?),
        name: rows::text(row, 2)?,
        kind: channel_kind_from_str(&rows::text(row, 3)?),
        url: rows::text(row, 4)?,
        on_monitor: row.try_get::<i32, _>(5).map_err(db)? != 0,
        on_project_change: row.try_get::<i32, _>(6).map_err(db)? != 0,
        enabled: row.try_get::<i32, _>(7).map_err(db)? != 0,
        created_at: Timestamp::parse_lenient(&rows::text(row, 8)?),
    })
}

fn monitor_from_row(row: &sqlx::any::AnyRow) -> Result<StoredMonitor, StoreError> {
    let channel_ids_raw = rows::text(row, 9)?;
    let credentials_raw = rows::text(row, 10)?;
    let credentials: BTreeMap<VariableId, String> = serde_json::from_str(&credentials_raw).unwrap_or_default();
    let mut configured_secrets: Vec<VariableId> = credentials.keys().cloned().collect();
    configured_secrets.sort();
    let delay_ms = u32::try_from(row.try_get::<i32, _>(6).map_err(db)?.max(0)).unwrap_or(u32::MAX);
    let retries = u32::try_from(row.try_get::<i32, _>(7).map_err(db)?.max(0)).unwrap_or(u32::MAX);
    let last_run_at = row
        .try_get::<Option<String>, _>(12)
        .map_err(db)?
        .filter(|s| !s.is_empty())
        .map(|s| Timestamp::parse_lenient(&s));
    let next_run_at = row
        .try_get::<Option<String>, _>(13)
        .map_err(db)?
        .filter(|s| !s.is_empty())
        .map(|s| Timestamp::parse_lenient(&s));
    let last_status = row
        .try_get::<Option<String>, _>(14)
        .map_err(db)?
        .and_then(|s| health_from_str(&s));
    let last_run_id = row
        .try_get::<Option<String>, _>(15)
        .map_err(db)?
        .filter(|s| !s.is_empty());
    let plan_id = row
        .try_get::<Option<String>, _>(17)
        .map_err(db)?
        .filter(|s| !s.is_empty());

    let monitor = Monitor {
        id: rows::text(row, 0)?,
        collection: CollectionId::new(rows::text(row, 1)?),
        name: rows::text(row, 2)?,
        folder: row
            .try_get::<Option<String>, _>(3)
            .map_err(db)?
            .filter(|s| !s.is_empty())
            .map(ItemId::new),
        plan_id,
        environment: row
            .try_get::<Option<String>, _>(4)
            .map_err(db)?
            .filter(|s| !s.is_empty())
            .map(EnvironmentId::new),
        cron: rows::text(row, 5)?,
        delay_ms,
        retries,
        bail: row.try_get::<i32, _>(8).map_err(db)? != 0,
        channel_ids: serde_json::from_str(&channel_ids_raw).unwrap_or_default(),
        configured_secrets,
        enabled: row.try_get::<i32, _>(11).map_err(db)? != 0,
        last_run_at,
        next_run_at,
        last_status,
        last_run_id,
        created_at: Timestamp::parse_lenient(&rows::text(row, 16)?),
    };
    Ok(StoredMonitor { monitor, credentials })
}

fn validate_channel_input(input: &ChannelInput) -> Result<(String, String), StoreError> {
    let name = required_name(&input.name)?;
    let url = input.url.trim().to_string();
    if !cyberapi_core::monitor::valid_channel_url(&url) {
        return Err(StoreError::Refused {
            reason: Refusal::BadChannelUrl,
        });
    }
    Ok((name, url))
}

fn validate_cron_and_next(
    cron_raw: &str,
    min_interval_secs: u64,
    enabled: bool,
    at: Timestamp,
) -> Result<(String, Option<Timestamp>), StoreError> {
    let cron = cron_raw.trim().to_string();
    let schedule = CronSchedule::parse(&cron).map_err(|_| StoreError::Refused {
        reason: Refusal::InvalidCron,
    })?;
    if schedule.violates_min_interval(min_interval_secs, at) {
        return Err(StoreError::Refused {
            reason: Refusal::MonitorIntervalTooShort {
                min_secs: min_interval_secs,
            },
        });
    }
    let next = enabled.then(|| schedule.next_after(at)).flatten();
    Ok((cron, next))
}

fn apply_credential_updates(
    mut current: BTreeMap<VariableId, String>,
    input: &MonitorInput,
    key: Option<&[u8; 32]>,
) -> Result<BTreeMap<VariableId, String>, StoreError> {
    for id in &input.clear_credentials {
        current.remove(id);
    }
    if !input.set_credentials.is_empty() {
        let has_non_empty = input.set_credentials.values().any(|v| !v.is_empty());
        if has_non_empty && key.is_none() {
            return Err(StoreError::Refused {
                reason: Refusal::MonitorKeyUnconfigured,
            });
        }
        for (id, plain) in &input.set_credentials {
            if plain.is_empty() {
                current.remove(id);
            } else if let Some(master) = key {
                current.insert(id.clone(), encrypt_secret(master, plain)?);
            }
        }
    }
    Ok(current)
}

async fn validate_targets(
    conn: &mut AnyConnection,
    dialect: crate::Dialect,
    collection: &CollectionId,
    input: &MonitorInput,
) -> Result<(Option<ItemId>, Option<String>, Vec<String>), StoreError> {
    let plan_id = input.plan_id.clone();
    let folder = if plan_id.is_some() { None } else { input.folder.clone() };
    if let Some(plan_id) = &plan_id {
        let settings: cyberapi_core::model::ProjectSettings = sqlx::query(dialect.sql(sql::PROJECT_SETTINGS_OF))
            .bind(collection.as_str().to_string())
            .fetch_optional(&mut *conn)
            .await
            .map_err(db)?
            .map(|row| rows::text(&row, 0))
            .transpose()?
            .map(|text| crate::scoped::settings_of(&text))
            .unwrap_or_default();
        if !settings.run_plans.iter().any(|plan| plan.id == *plan_id) {
            return Err(StoreError::not_found(Entity::RunPlan, plan_id));
        }
    } else if let Some(folder) = &folder {
        let found = sqlx::query(dialect.sql(sql::FOLDER_GET))
            .bind(folder.as_str().to_string())
            .bind(collection.as_str().to_string())
            .fetch_optional(&mut *conn)
            .await
            .map_err(db)?;
        if found.is_none() {
            return Err(StoreError::not_found(Entity::Folder, folder));
        }
    }
    if let Some(env) = &input.environment {
        let envs = sqlx::query(dialect.sql(sql::ENVIRONMENTS_OF))
            .bind(collection.as_str().to_string())
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?;
        let exists = envs
            .iter()
            .any(|row| rows::text(row, 0).map(|id| id == env.as_str()).unwrap_or(false));
        if !exists {
            return Err(StoreError::not_found(Entity::Environment, env));
        }
    }
    let valid_channels: HashSet<String> = sqlx::query(dialect.sql(sql::CHANNELS_OF))
        .bind(collection.as_str().to_string())
        .fetch_all(&mut *conn)
        .await
        .map_err(db)?
        .iter()
        .filter_map(|row| rows::text(row, 0).ok())
        .collect();
    let mut seen = HashSet::new();
    let channel_ids: Vec<String> = input
        .channel_ids
        .iter()
        .filter(|id| valid_channels.contains(id.as_str()) && seen.insert((*id).clone()))
        .cloned()
        .collect();
    Ok((folder, plan_id, channel_ids))
}

impl MonitorStore for Scoped {
    fn load(&self, collection: CollectionId) -> StoreFuture<MonitorsSnapshot> {
        self.run(move |this| async move {
            let mut conn = this.pool.acquire().await.map_err(db)?;
            let role = this.require(&mut conn, &collection, CollectionRole::Viewer).await?;
            let channels_rows = sqlx::query(this.dialect.sql(sql::CHANNELS_OF))
                .bind(collection.as_str().to_string())
                .fetch_all(&mut *conn)
                .await
                .map_err(db)?;
            let mut channels = Vec::with_capacity(channels_rows.len());
            for row in &channels_rows {
                let mut channel = channel_from_row(row)?;
                if role < CollectionRole::Editor {
                    channel.url = redact_channel_url(&channel.url);
                }
                channels.push(channel);
            }
            let monitor_rows = sqlx::query(this.dialect.sql(sql::MONITORS_OF))
                .bind(collection.as_str().to_string())
                .fetch_all(&mut *conn)
                .await
                .map_err(db)?;
            let monitors = monitor_rows
                .iter()
                .map(|row| Ok(monitor_from_row(row)?.monitor))
                .collect::<Result<Vec<_>, StoreError>>()?;
            Ok(MonitorsSnapshot {
                credentials_enabled: this.store.monitors.key.is_some(),
                min_interval_secs: this.store.monitors.min_interval_secs,
                keep_runs: u32::try_from(this.store.monitors.keep_runs).unwrap_or(u32::MAX),
                monitors,
                channels,
            })
        })
    }

    fn create(&self, collection: CollectionId, input: MonitorInput) -> StoreFuture<Monitor> {
        self.run(move |this| async move {
            let name = required_name(&input.name)?;
            let at = now();
            let (cron, next_run_at) =
                validate_cron_and_next(&input.cron, this.store.monitors.min_interval_secs, input.enabled, at)?;
            let credentials = apply_credential_updates(BTreeMap::new(), &input, this.store.monitors.key.as_ref())?;

            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &collection, CollectionRole::Editor).await?;
            let (folder, plan_id, channel_ids) = validate_targets(&mut tx, this.dialect, &collection, &input).await?;
            let id = new_id();
            let mut configured_secrets: Vec<VariableId> = credentials.keys().cloned().collect();
            configured_secrets.sort();
            let channels_json = serde_json::to_string(&channel_ids).map_err(db)?;
            let creds_json = serde_json::to_string(&credentials).map_err(db)?;
            let next_str = next_run_at.as_ref().map(Timestamp::to_rfc3339);
            let next_unix = next_run_at.as_ref().map(Timestamp::as_second);

            sqlx::query(this.dialect.sql(sql::MONITOR_INSERT))
                .bind(id.clone())
                .bind(collection.as_str().to_string())
                .bind(name.clone())
                .bind(folder.as_ref().map(|f| f.as_str().to_string()))
                .bind(input.environment.as_ref().map(|e| e.as_str().to_string()))
                .bind(cron.clone())
                .bind(i32::try_from(input.delay_ms).unwrap_or(i32::MAX))
                .bind(i32::try_from(input.retries).unwrap_or(i32::MAX))
                .bind(i32::from(input.bail))
                .bind(channels_json)
                .bind(creds_json)
                .bind(i32::from(input.enabled))
                .bind(next_str)
                .bind(next_unix)
                .bind(at.to_rfc3339())
                .bind(plan_id.clone())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            tx.commit().await.map_err(db)?;
            this.store.monitors.wakeup.notify_one();

            Ok(Monitor {
                id,
                collection,
                name,
                folder,
                plan_id,
                environment: input.environment,
                cron,
                delay_ms: input.delay_ms,
                retries: input.retries,
                bail: input.bail,
                channel_ids,
                configured_secrets,
                enabled: input.enabled,
                last_run_at: None,
                next_run_at,
                last_status: None,
                last_run_id: None,
                created_at: at,
            })
        })
    }

    fn update(&self, collection: CollectionId, id: String, input: MonitorInput) -> StoreFuture<Monitor> {
        self.run(move |this| async move {
            let name = required_name(&input.name)?;
            let at = now();
            let (cron, next_run_at) =
                validate_cron_and_next(&input.cron, this.store.monitors.min_interval_secs, input.enabled, at)?;

            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &collection, CollectionRole::Editor).await?;
            let existing_row = sqlx::query(this.dialect.sql(sql::MONITOR_GET))
                .bind(collection.as_str().to_string())
                .bind(id.clone())
                .fetch_optional(&mut *tx)
                .await
                .map_err(db)?
                .ok_or_else(|| StoreError::not_found(Entity::Monitor, &id))?;
            let existing = monitor_from_row(&existing_row)?;
            let credentials = apply_credential_updates(existing.credentials, &input, this.store.monitors.key.as_ref())?;
            let (folder, plan_id, channel_ids) = validate_targets(&mut tx, this.dialect, &collection, &input).await?;
            let mut configured_secrets: Vec<VariableId> = credentials.keys().cloned().collect();
            configured_secrets.sort();
            let channels_json = serde_json::to_string(&channel_ids).map_err(db)?;
            let creds_json = serde_json::to_string(&credentials).map_err(db)?;
            let next_str = next_run_at.as_ref().map(Timestamp::to_rfc3339);
            let next_unix = next_run_at.as_ref().map(Timestamp::as_second);

            sqlx::query(this.dialect.sql(sql::MONITOR_UPDATE))
                .bind(name.clone())
                .bind(folder.as_ref().map(|f| f.as_str().to_string()))
                .bind(input.environment.as_ref().map(|e| e.as_str().to_string()))
                .bind(cron.clone())
                .bind(i32::try_from(input.delay_ms).unwrap_or(i32::MAX))
                .bind(i32::try_from(input.retries).unwrap_or(i32::MAX))
                .bind(i32::from(input.bail))
                .bind(channels_json)
                .bind(creds_json)
                .bind(i32::from(input.enabled))
                .bind(next_str)
                .bind(next_unix)
                .bind(plan_id.clone())
                .bind(collection.as_str().to_string())
                .bind(id.clone())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            tx.commit().await.map_err(db)?;
            this.store.monitors.wakeup.notify_one();

            Ok(Monitor {
                id,
                collection,
                name,
                folder,
                plan_id,
                environment: input.environment,
                cron,
                delay_ms: input.delay_ms,
                retries: input.retries,
                bail: input.bail,
                channel_ids,
                configured_secrets,
                enabled: input.enabled,
                last_run_at: existing.monitor.last_run_at,
                next_run_at,
                last_status: existing.monitor.last_status,
                last_run_id: existing.monitor.last_run_id,
                created_at: existing.monitor.created_at,
            })
        })
    }

    fn delete(&self, collection: CollectionId, id: String) -> StoreFuture<()> {
        self.run(move |this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &collection, CollectionRole::Editor).await?;
            let deleted = sqlx::query(this.dialect.sql(sql::MONITOR_DELETE))
                .bind(collection.as_str().to_string())
                .bind(id.clone())
                .execute(&mut *tx)
                .await
                .map_err(db)?
                .rows_affected();
            if deleted == 0 {
                return Err(StoreError::not_found(Entity::Monitor, &id));
            }
            sqlx::query(this.dialect.sql(sql::RUN_RECORDS_DELETE_MONITOR))
                .bind(collection.as_str().to_string())
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            tx.commit().await.map_err(db)?;
            Ok(())
        })
    }

    fn trigger(&self, collection: CollectionId, id: String) -> StoreFuture<RunRecord> {
        self.run(move |this| async move {
            {
                let mut conn = this.pool.acquire().await.map_err(db)?;
                this.require(&mut conn, &collection, CollectionRole::Editor).await?;
                let exists = sqlx::query(this.dialect.sql(sql::MONITOR_GET))
                    .bind(collection.as_str().to_string())
                    .bind(id.clone())
                    .fetch_optional(&mut *conn)
                    .await
                    .map_err(db)?;
                if exists.is_none() {
                    return Err(StoreError::not_found(Entity::Monitor, &id));
                }
            }
            let runner = this
                .store
                .monitors
                .runner
                .read()
                .ok()
                .and_then(|guard| guard.clone())
                .ok_or_else(|| StoreError::backend("monitor runner is not attached"))?;
            runner.run_now(collection, id).await
        })
    }

    fn create_channel(&self, collection: CollectionId, input: ChannelInput) -> StoreFuture<NotificationChannel> {
        self.run(move |this| async move {
            let (name, url) = validate_channel_input(&input)?;
            let at = now();
            let id = new_id();
            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &collection, CollectionRole::Editor).await?;
            sqlx::query(this.dialect.sql(sql::CHANNEL_INSERT))
                .bind(id.clone())
                .bind(collection.as_str().to_string())
                .bind(name.clone())
                .bind(input.kind.as_str())
                .bind(url.clone())
                .bind(i32::from(input.on_monitor))
                .bind(i32::from(input.on_project_change))
                .bind(i32::from(input.enabled))
                .bind(at.to_rfc3339())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            tx.commit().await.map_err(db)?;
            Ok(NotificationChannel {
                id,
                collection,
                name,
                kind: input.kind,
                url,
                on_monitor: input.on_monitor,
                on_project_change: input.on_project_change,
                enabled: input.enabled,
                created_at: at,
            })
        })
    }

    fn update_channel(
        &self,
        collection: CollectionId,
        id: String,
        input: ChannelInput,
    ) -> StoreFuture<NotificationChannel> {
        self.run(move |this| async move {
            let (name, url) = validate_channel_input(&input)?;
            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &collection, CollectionRole::Editor).await?;
            let existing = sqlx::query(this.dialect.sql(sql::CHANNEL_GET))
                .bind(collection.as_str().to_string())
                .bind(id.clone())
                .fetch_optional(&mut *tx)
                .await
                .map_err(db)?
                .ok_or_else(|| StoreError::not_found(Entity::NotificationChannel, &id))?;
            let created_at = channel_from_row(&existing)?.created_at;
            sqlx::query(this.dialect.sql(sql::CHANNEL_UPDATE))
                .bind(name.clone())
                .bind(input.kind.as_str())
                .bind(url.clone())
                .bind(i32::from(input.on_monitor))
                .bind(i32::from(input.on_project_change))
                .bind(i32::from(input.enabled))
                .bind(collection.as_str().to_string())
                .bind(id.clone())
                .execute(&mut *tx)
                .await
                .map_err(db)?;
            tx.commit().await.map_err(db)?;
            Ok(NotificationChannel {
                id,
                collection,
                name,
                kind: input.kind,
                url,
                on_monitor: input.on_monitor,
                on_project_change: input.on_project_change,
                enabled: input.enabled,
                created_at,
            })
        })
    }

    fn delete_channel(&self, collection: CollectionId, id: String) -> StoreFuture<()> {
        self.run(move |this| async move {
            let mut tx = this.pool.begin().await.map_err(db)?;
            this.require(&mut tx, &collection, CollectionRole::Editor).await?;
            let deleted = sqlx::query(this.dialect.sql(sql::CHANNEL_DELETE))
                .bind(collection.as_str().to_string())
                .bind(id.clone())
                .execute(&mut *tx)
                .await
                .map_err(db)?
                .rows_affected();
            if deleted == 0 {
                return Err(StoreError::not_found(Entity::NotificationChannel, &id));
            }
            let monitor_rows = sqlx::query(this.dialect.sql(sql::MONITORS_OF))
                .bind(collection.as_str().to_string())
                .fetch_all(&mut *tx)
                .await
                .map_err(db)?;
            for row in &monitor_rows {
                let mut stored = monitor_from_row(row)?;
                let before = stored.monitor.channel_ids.len();
                stored.monitor.channel_ids.retain(|cid| cid != &id);
                if stored.monitor.channel_ids.len() != before {
                    sqlx::query(this.dialect.sql(sql::MONITOR_UPDATE_CHANNEL_IDS))
                        .bind(serde_json::to_string(&stored.monitor.channel_ids).map_err(db)?)
                        .bind(collection.as_str().to_string())
                        .bind(stored.monitor.id)
                        .execute(&mut *tx)
                        .await
                        .map_err(db)?;
                }
            }
            tx.commit().await.map_err(db)?;
            Ok(())
        })
    }
}

impl SqlStore {
    /// Configures monitor encryption key, minimum interval, and run retention.
    pub fn with_monitor_settings(mut self, key: Option<[u8; 32]>, min_interval_secs: u64, keep_runs: usize) -> Self {
        self.monitors = MonitorConfigState {
            key,
            min_interval_secs,
            keep_runs: keep_runs.max(1),
            runner: self.monitors.runner,
            wakeup: self.monitors.wakeup,
        };
        self
    }

    /// Registers the bridge's immediate monitor runner (`Run now`) and sync notifier.
    pub fn set_monitor_runner(&self, runner: Arc<dyn MonitorRunner>) {
        if let Ok(mut slot) = self.monitors.runner.write() {
            *slot = Some(runner);
        }
    }

    pub(crate) fn notify_project_synced(&self, event: ProjectSyncEvent) {
        let runner = self.monitors.runner.read().ok().and_then(|slot| slot.clone());
        if let Some(runner) = runner {
            runner.on_project_synced(event);
        }
    }

    /// Wakes the leader scheduler immediately when monitors change.
    pub fn monitor_wakeup(&self) -> Arc<Notify> {
        self.monitors.wakeup.clone()
    }

    pub fn monitor_keep_runs(&self) -> usize {
        self.monitors.keep_runs
    }

    /// Whether a master key for encrypting scheduled monitor credentials is configured (`G10`).
    pub fn has_monitor_key(&self) -> bool {
        self.monitors.key.is_some()
    }

    /// One account's view of scheduled monitors and notification channels.
    pub fn monitors(&self, account: AccountId) -> Arc<dyn MonitorStore> {
        Arc::new(Scoped::new(self.clone(), account))
    }

    /// Lists up to `limit` enabled monitors whose `next_run_unix <= now_unix`
    /// and are not currently leased.
    pub async fn due_monitors(&self, now_unix: i64, limit: usize) -> Result<Vec<MonitorRow>, StoreError> {
        let found = sqlx::query(self.dialect.sql(sql::MONITORS_DUE))
            .bind(now_unix)
            .bind(now_unix)
            .bind(i64::try_from(limit.max(1)).unwrap_or(i64::MAX))
            .fetch_all(&self.pool)
            .await
            .map_err(db)?;
        found
            .iter()
            .map(|row| {
                Ok(MonitorRow {
                    id: rows::text(row, 0)?,
                    collection: CollectionId::new(rows::text(row, 1)?),
                })
            })
            .collect()
    }

    /// Atomically leases monitor `id` for `lease_secs` and loads its project
    /// configuration and decrypted secret credentials for execution.
    pub async fn claim_monitor_run(
        &self,
        id: &str,
        now_unix: i64,
        lease_secs: i64,
    ) -> Result<Option<ClaimedMonitor>, StoreError> {
        let mut conn = self.pool.acquire().await.map_err(db)?;
        let until = now_unix.saturating_add(lease_secs.max(1));
        let claimed = sqlx::query(self.dialect.sql(sql::MONITOR_CLAIM_LOCK))
            .bind(until)
            .bind(id.to_string())
            .bind(now_unix)
            .execute(&mut *conn)
            .await
            .map_err(db)?
            .rows_affected();
        if claimed == 0 {
            return Ok(None);
        }

        let Some(row) = sqlx::query(self.dialect.sql(sql::MONITOR_BY_ID))
            .bind(id.to_string())
            .fetch_optional(&mut *conn)
            .await
            .map_err(db)?
        else {
            let _ = self.release_monitor_claim(id).await;
            return Ok(None);
        };
        let stored = monitor_from_row(&row)?;
        let Some(meta) = sqlx::query(self.dialect.sql(sql::MONITOR_COLLECTION_META))
            .bind(stored.monitor.collection.as_str().to_string())
            .fetch_optional(&mut *conn)
            .await
            .map_err(db)?
        else {
            let _ = self.release_monitor_claim(id).await;
            return Ok(None);
        };
        let project_name = rows::text(&meta, 0)?;
        let project_description = rows::text(&meta, 1)?;
        let config = match Scoped::new(self.clone(), AccountId::default())
            .config_of(
                &mut conn,
                &stored.monitor.collection,
                project_name.clone(),
                project_description,
            )
            .await
        {
            Ok(config) => config,
            Err(err) => {
                let _ = self.release_monitor_claim(id).await;
                return Err(err);
            }
        };

        let mut secrets = SecretValues::default();
        if let Some(key) = self.monitors.key.as_ref() {
            for (var_id, enc) in &stored.credentials {
                if let Some(plain) = decrypt_secret(key, enc) {
                    secrets.0.insert(var_id.clone(), plain);
                }
            }
        }
        let previous_status = stored.monitor.last_status;
        Ok(Some(ClaimedMonitor {
            monitor: stored.monitor,
            project_name,
            config,
            secrets,
            previous_status,
        }))
    }

    /// Updates a monitor's status, last run metadata, and next schedule,
    /// releasing its execution lease.
    pub async fn finish_monitor_run(
        &self,
        id: &str,
        finished_at: Timestamp,
        status: MonitorHealth,
        run_id: &str,
        next_run_at: Option<Timestamp>,
    ) -> Result<(), StoreError> {
        sqlx::query(self.dialect.sql(sql::MONITOR_FINISH_RUN))
            .bind(finished_at.to_rfc3339())
            .bind(health_as_str(status))
            .bind(run_id.to_string())
            .bind(next_run_at.as_ref().map(Timestamp::to_rfc3339))
            .bind(next_run_at.as_ref().map(Timestamp::as_second))
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(db)?;
        Ok(())
    }

    /// Releases an execution lease when an early failure aborted before recording a run.
    pub async fn release_monitor_claim(&self, id: &str) -> Result<(), StoreError> {
        sqlx::query(self.dialect.sql(sql::MONITOR_RELEASE_CLAIM))
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(db)?;
        Ok(())
    }

    /// Reads all notification channels configured on `collection` (with real URLs
    /// for server-side webhook dispatch; shared by G7 and R16a).
    pub async fn project_channels(&self, collection: &CollectionId) -> Result<Vec<NotificationChannel>, StoreError> {
        let rows = sqlx::query(self.dialect.sql(sql::CHANNELS_OF))
            .bind(collection.as_str().to_string())
            .fetch_all(&self.pool)
            .await
            .map_err(db)?;
        rows.iter().map(channel_from_row).collect()
    }
}
