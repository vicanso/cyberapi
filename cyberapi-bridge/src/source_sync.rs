//! Server-side scheduled OpenAPI / import source auto-sync worker and status endpoint.
//!
//! Periodically (and on wakeup when source settings are saved) checks for
//! projects and folders with `auto_sync_minutes` / `source_auto_sync_minutes`,
//! fetches specs through `CountedEngine` (`TargetPolicy::PublicOnly` +
//! `--allow-target` + `--max-sends`), merges changes, and commits directly
//! with optimistic revision retries under a single-leader DB advisory lock.

use crate::Bridge;
use crate::auth::signed_in;
use crate::in_flight::InFlight;
use crate::notify::CountedEngine;
use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use cyberapi_core::Timestamp;
use cyberapi_core::cookie::CookieScope;
use cyberapi_core::import::ImportBundle;
use cyberapi_core::prefs::{SendPrefs, Timeouts};
use cyberapi_core::sync::ProjectConfig;
use cyberapi_core::template::{NoEnv, NoFiles, NoOp};
use cyberapi_http::HttpEngine;
use cyberapi_service::Sender;
use cyberapi_service::source_sync::merge_source_bundle;
use cyberapi_store::{MemoryStore, StoreError};
use cyberapi_store_bridge::{SourceSyncStatus, SourceSyncStatusRequest};
use cyberapi_store_sql::{LeaderKey, ScheduledSource, SourceSyncRecord, SqlStore};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

const SCHEDULER_POLL: Duration = Duration::from_secs(30);
const LEADER_RETRY: Duration = Duration::from_secs(5);
const STALE_RETRIES: usize = 2;
const STALE_RETRY_DELAY_SECS: i64 = 30;
const MAX_ERROR_CHARS: usize = 512;

#[derive(Clone)]
pub(crate) struct SourceSyncService {
    store: SqlStore,
    engine: Arc<dyn HttpEngine>,
    in_flight: Arc<InFlight>,
}

impl SourceSyncService {
    pub(crate) fn new(store: SqlStore, engine: Arc<dyn HttpEngine>, in_flight: Arc<InFlight>) -> Self {
        Self {
            store,
            engine,
            in_flight,
        }
    }
}

/// Runs the continuous multi-replica leader-elected source auto-sync worker.
pub(crate) async fn run_worker(service: SourceSyncService, wakeup: Arc<Notify>) {
    loop {
        match service.store.try_acquire_leader(LeaderKey::SOURCE_SYNC).await {
            Ok(Some(mut guard)) => {
                tracing::debug!("acquired source sync scheduler advisory lock");
                loop {
                    if !guard.ping().await {
                        tracing::warn!("source sync scheduler advisory lock dropped; releasing leadership");
                        break;
                    }
                    if let Err(err) = tick_due(&service, now_utc()).await {
                        tracing::warn!(%err, "source sync scheduler tick failed");
                    }
                    tokio::select! {
                        () = wakeup.notified() => {}
                        () = tokio::time::sleep(SCHEDULER_POLL) => {}
                    }
                }
                let _ = guard.release().await;
            }
            Ok(None) => {
                tokio::select! {
                    () = wakeup.notified() => {}
                    () = tokio::time::sleep(SCHEDULER_POLL) => {}
                }
            }
            Err(error) => {
                tracing::warn!(%error, "source sync scheduler leader check failed");
                tokio::time::sleep(LEADER_RETRY).await;
            }
        }
    }
}

/// Processes all scheduled sources due at or before `at` and returns how many
/// targets were checked or synced cleanly without fetch/parse/commit errors.
pub(crate) async fn tick_due(service: &SourceSyncService, at: Timestamp) -> Result<usize, StoreError> {
    let now_unix = at.as_second();
    let due = service.store.due_sources(now_unix).await?;
    if due.is_empty() {
        return Ok(0);
    }

    let mut fetched: HashMap<String, Result<ImportBundle, String>> = HashMap::new();
    let mut processed = 0usize;

    for target in due {
        let bundle_result = if let Some(cached) = fetched.get(&target.url) {
            cached.clone()
        } else {
            let res = fetch_and_parse(service, &target.url).await;
            fetched.insert(target.url.clone(), res.clone());
            res
        };

        let interval_secs = i64::from(target.interval_minutes) * 60;
        let next_run_unix = now_unix.saturating_add(interval_secs);

        match bundle_result {
            Err(err) => {
                tracing::warn!(
                    collection = %target.collection,
                    scope = %target.scope,
                    url = %target.url,
                    error = %err,
                    "scheduled source sync fetch failed"
                );
                let record = SourceSyncRecord {
                    collection: target.collection,
                    scope: target.scope,
                    folder: target.folder,
                    url: target.url,
                    last_attempt_unix: Some(now_unix),
                    last_success_unix: target.last_success_unix,
                    next_run_unix,
                    last_status: "error".into(),
                    last_error: Some(truncate_error(&err)),
                    added_count: 0,
                    updated_count: 0,
                };
                service.store.record_source_sync(&record).await?;
            }
            Ok(bundle) => {
                if sync_target(service, &target, bundle, now_unix, next_run_unix).await? {
                    processed += 1;
                }
            }
        }
    }

    Ok(processed)
}

async fn sync_target(
    service: &SourceSyncService,
    target: &ScheduledSource,
    bundle: ImportBundle,
    now_unix: i64,
    next_run_unix: i64,
) -> Result<bool, StoreError> {
    for _ in 0..=STALE_RETRIES {
        let Some((collection, config)) = service.store.load_project_for_source_sync(&target.collection).await? else {
            return Ok(false);
        };
        if !matches_scheduled_target(&config, target) {
            return Ok(false);
        }

        let merged = merge_source_bundle(&collection, config, target.folder.as_ref(), bundle.clone()).await?;
        let Some(updated_config) = merged.config else {
            let record = SourceSyncRecord {
                collection: target.collection.clone(),
                scope: target.scope.clone(),
                folder: target.folder.clone(),
                url: target.url.clone(),
                last_attempt_unix: Some(now_unix),
                last_success_unix: Some(now_unix),
                next_run_unix,
                last_status: "unchanged".into(),
                last_error: None,
                added_count: 0,
                updated_count: 0,
            };
            service.store.record_source_sync(&record).await?;
            return Ok(true);
        };

        let added_count = u32::try_from(merged.added).unwrap_or(u32::MAX);
        let updated_count = u32::try_from(merged.updated).unwrap_or(u32::MAX);
        if let Some(revision) = service
            .store
            .commit_source_sync(&collection.id, collection.revision, updated_config)
            .await?
        {
            tracing::info!(
                collection = %collection.id,
                scope = %target.scope,
                url = %target.url,
                revision,
                added = added_count,
                updated = updated_count,
                "scheduled source sync committed project update"
            );
            let record = SourceSyncRecord {
                collection: target.collection.clone(),
                scope: target.scope.clone(),
                folder: target.folder.clone(),
                url: target.url.clone(),
                last_attempt_unix: Some(now_unix),
                last_success_unix: Some(now_unix),
                next_run_unix,
                last_status: "ok".into(),
                last_error: None,
                added_count,
                updated_count,
            };
            service.store.record_source_sync(&record).await?;
            return Ok(true);
        }
    }

    tracing::warn!(
        collection = %target.collection,
        scope = %target.scope,
        url = %target.url,
        "scheduled source sync hit concurrent edits; scheduling short retry"
    );
    let record = SourceSyncRecord {
        collection: target.collection.clone(),
        scope: target.scope.clone(),
        folder: target.folder.clone(),
        url: target.url.clone(),
        last_attempt_unix: Some(now_unix),
        last_success_unix: target.last_success_unix,
        next_run_unix: now_unix.saturating_add(STALE_RETRY_DELAY_SECS),
        last_status: "error".into(),
        last_error: Some("project changed concurrently during sync; retrying shortly".into()),
        added_count: 0,
        updated_count: 0,
    };
    service.store.record_source_sync(&record).await?;
    Ok(false)
}

async fn fetch_and_parse(service: &SourceSyncService, url: &str) -> Result<ImportBundle, String> {
    let mem = MemoryStore::new();
    let counted = Arc::new(CountedEngine {
        engine: service.engine.clone(),
        in_flight: service.in_flight.clone(),
    });
    let sender = Sender {
        storage: mem.storage(),
        engine: counted,
        files: Arc::new(NoFiles("scheduled source sync cannot read local files")),
        env: Arc::new(NoEnv("scheduled source sync cannot read server environment variables")),
        op: Arc::new(NoOp("scheduled source sync cannot read 1Password secrets")),
        user_agent: format!("CyberAPI/{}", cyberapi_core::version::VERSION),
        timeouts: Timeouts::default(),
        sending: SendPrefs::default(),
        inherited: Default::default(),
        environment: None,
        tokens: Default::default(),
        secrets: Default::default(),
        runtime: Vec::new(),
        cookie_scope: CookieScope::Shared,
        scripts: Default::default(),
    };
    let text = cyberapi_service::fetch_text(sender, url.to_string()).await?;
    tokio::task::spawn_blocking(move || cyberapi_core::import::parse(&text).map_err(|err| err.to_string()))
        .await
        .map_err(|err| err.to_string())?
}

fn matches_scheduled_target(config: &ProjectConfig, target: &ScheduledSource) -> bool {
    match &target.folder {
        None => config
            .settings
            .source
            .as_ref()
            .is_some_and(|s| s.url.trim() == target.url && s.auto_sync_minutes.is_some()),
        Some(folder_id) => config.folders.iter().any(|folder| {
            &folder.id == folder_id
                && folder.settings.source.as_deref().map(str::trim) == Some(target.url.as_str())
                && folder.settings.source_auto_sync_minutes.is_some()
        }),
    }
}

fn truncate_error(err: &str) -> String {
    err.chars().take(MAX_ERROR_CHARS).collect()
}

fn now_utc() -> Timestamp {
    Timestamp::from_utc(jiff::Timestamp::now())
}

/// Returns persisted server-side scheduled source sync statuses for `req.collection`.
pub(crate) async fn status(
    State(bridge): State<Bridge>,
    headers: HeaderMap,
    Json(req): Json<SourceSyncStatusRequest>,
) -> Response {
    let account = match signed_in(&bridge.inner.store, &headers).await {
        Ok(account) => account,
        Err(status) => return status.into_response(),
    };
    match bridge
        .inner
        .store
        .source_sync_statuses(account.id, &req.collection)
        .await
    {
        Ok(records) => {
            let items: Vec<SourceSyncStatus> = records
                .into_iter()
                .map(|r| SourceSyncStatus {
                    folder: r.folder,
                    url: r.url,
                    last_attempt_unix: r.last_attempt_unix,
                    last_success_unix: r.last_success_unix,
                    next_run_unix: r.next_run_unix,
                    last_status: r.last_status,
                    last_error: r.last_error,
                    added_count: r.added_count,
                    updated_count: r.updated_count,
                })
                .collect();
            Json(items).into_response()
        }
        Err(StoreError::NotFound { .. }) => (StatusCode::NOT_FOUND, "project not found").into_response(),
        Err(StoreError::Forbidden { .. }) => (StatusCode::FORBIDDEN, "forbidden").into_response(),
        Err(error) => crate::internal(error),
    }
}
