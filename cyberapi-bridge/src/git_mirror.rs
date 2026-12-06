//! G9: asynchronous git mirror coordinator, configuration validation, and leader loop.

use crate::Bridge;
use crate::auth::signed_in;
use crate::git_repo::{FetchMirrorError, GitAuth, GitRepoConfig, fetch_project_dir, push_batch};
use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use cyberapi_core::access::CollectionRole;
use cyberapi_core::self_check::{GitMirrorImportRequest, GitMirrorStatus, GitMirrorStatusRequest};
use cyberapi_store::StoreError;
use cyberapi_store_sql::{CompletedMirrorJob, LeaderKey, SqlStore};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

const BATCH_SIZE: usize = 32;
const LEADER_POLL: Duration = Duration::from_secs(5);
const BASE_RETRY: Duration = Duration::from_secs(5);
const MAX_RETRY: Duration = Duration::from_secs(300);

/// CLI/environment options configuring the bridge's one-way git mirror.
#[derive(Clone, Debug, Default)]
pub struct GitMirrorOptions {
    pub url: Option<String>,
    pub branch: String,
    pub token: Option<String>,
    pub ssh_key: Option<PathBuf>,
    pub ssh_known_hosts: Option<PathBuf>,
    pub committer_name: String,
    pub committer_email: String,
    pub allow: Vec<String>,
    pub cache_dir: Option<PathBuf>,
}

/// Validated runtime state for the background mirror worker.
#[derive(Clone, Debug)]
pub(crate) struct GitMirrorService {
    repo: GitRepoConfig,
    allow: Vec<String>,
}

impl GitMirrorService {
    /// Validates `options`; returns `Ok(None)` when `url` is unset or blank.
    pub(crate) fn configure(options: GitMirrorOptions) -> Result<Option<Self>, String> {
        let Some(url) = options.url.map(|u| u.trim().to_string()).filter(|u| !u.is_empty()) else {
            return Ok(None);
        };
        let branch = options.branch.trim().to_string();
        if branch.is_empty()
            || branch.chars().any(char::is_whitespace)
            || branch.contains("..")
            || branch.starts_with(['+', '/'])
            || branch.ends_with('/')
        {
            return Err(format!("invalid git mirror branch `{branch}`"));
        }
        let token = options.token.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        let auth = match (token, options.ssh_key) {
            (Some(_), Some(_)) => {
                return Err("set either git mirror token or ssh key, not both".to_string());
            }
            (Some(token), None) => GitAuth::Token(token),
            (None, Some(path)) => {
                std::fs::metadata(&path)
                    .map_err(|e| format!("cannot read git mirror SSH key {}: {e}", path.display()))?;
                GitAuth::SshKey(path)
            }
            (None, None) => GitAuth::None,
        };
        let ssh_known_hosts = options
            .ssh_known_hosts
            .map(|path| {
                std::fs::read_to_string(&path)
                    .map_err(|e| format!("cannot read git mirror known_hosts {}: {e}", path.display()))
            })
            .transpose()?;
        let cache_dir = options
            .cache_dir
            .unwrap_or_else(|| std::env::temp_dir().join("cyberapi-git-mirror"));
        let committer_name = non_empty_or(options.committer_name, "CyberAPI");
        let committer_email = non_empty_or(options.committer_email, "cyberapi@localhost");

        Ok(Some(Self {
            repo: GitRepoConfig {
                url,
                branch,
                auth,
                ssh_known_hosts,
                committer_name,
                committer_email,
                cache_dir,
                io_lock: Arc::new(std::sync::Mutex::new(())),
            },
            allow: options.allow,
        }))
    }

    pub(crate) fn url(&self) -> &str {
        &self.repo.url
    }

    pub(crate) fn branch(&self) -> &str {
        &self.repo.branch
    }

    pub(crate) fn allow(&self) -> &[String] {
        &self.allow
    }

    pub(crate) fn repo(&self) -> &GitRepoConfig {
        &self.repo
    }
}

fn non_empty_or(value: String, fallback: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Runs the continuous leader election and push loop until runtime shutdown.
pub(crate) async fn run_worker(store: SqlStore, service: GitMirrorService, notify: Arc<Notify>) {
    loop {
        match store.try_acquire_leader(LeaderKey::GIT_MIRROR).await {
            Ok(Some(mut guard)) => {
                tracing::debug!("acquired git mirror advisory lock");
                run_as_leader(&store, &service, &notify, &mut guard).await;
                let _ = guard.release().await;
            }
            Ok(None) => {
                tokio::select! {
                    () = notify.notified() => {}
                    () = tokio::time::sleep(LEADER_POLL) => {}
                }
            }
            Err(error) => {
                tracing::warn!(%error, "git mirror leader lock check failed");
                tokio::time::sleep(LEADER_POLL).await;
            }
        }
    }
}

async fn run_as_leader(
    store: &SqlStore,
    service: &GitMirrorService,
    notify: &Notify,
    guard: &mut cyberapi_store_sql::LeaderGuard,
) {
    let mut retry_delay = BASE_RETRY;
    loop {
        if !guard.ping().await {
            tracing::warn!("git mirror advisory lock connection dropped; releasing leadership");
            return;
        }
        match process_once(store, &service.repo).await {
            Ok(true) => {
                retry_delay = BASE_RETRY;
                continue;
            }
            Ok(false) => {
                retry_delay = BASE_RETRY;
                tokio::select! {
                    () = notify.notified() => {}
                    () = tokio::time::sleep(LEADER_POLL) => {}
                }
            }
            Err(error) => {
                tracing::warn!(%error, retry_in_secs = retry_delay.as_secs(), "git mirror worker error");
                tokio::select! {
                    () = notify.notified() => {}
                    () = tokio::time::sleep(retry_delay) => {}
                }
                retry_delay = (retry_delay * 2).min(MAX_RETRY);
            }
        }
    }
}

/// Fetches and pushes one batch of pending revisions; returns `Ok(true)` when a full batch pushed.
pub(crate) async fn process_once(store: &SqlStore, repo: &GitRepoConfig) -> Result<bool, String> {
    let batch = store
        .pending_git_mirror_batch(BATCH_SIZE)
        .await
        .map_err(|e| e.to_string())?;
    if batch.is_empty() {
        return Ok(false);
    }
    let repo_cfg = repo.clone();
    let jobs = batch.clone();
    let push_res = tokio::task::spawn_blocking(move || push_batch(&repo_cfg, &jobs))
        .await
        .map_err(|e| e.to_string())?;
    match push_res {
        Ok(()) => {
            let done: Vec<CompletedMirrorJob> = batch
                .iter()
                .map(|job| CompletedMirrorJob {
                    seq: job.seq,
                    collection: job.collection.clone(),
                    revision: job.revision,
                    target_dir: job.target_dir.clone(),
                    deleted: job.deleted,
                })
                .collect();
            store.complete_git_mirror_jobs(&done).await.map_err(|e| e.to_string())?;
            tracing::info!(
                pushed = done.len(),
                branch = %repo.branch,
                "pushed project revisions to git mirror"
            );
            Ok(batch.len() == BATCH_SIZE)
        }
        Err(error) => {
            let seqs: Vec<i64> = batch.iter().map(|job| job.seq).collect();
            tracing::warn!(
                %error,
                count = seqs.len(),
                branch = %repo.branch,
                "git mirror push failed; revisions marked unpushed"
            );
            store
                .fail_git_mirror_jobs(&seqs, &error)
                .await
                .map_err(|e| e.to_string())?;
            Err(error)
        }
    }
}

/// G9b: tells a signed-in client whether Git mirroring is active on the bridge (or for a project).
pub(crate) async fn status(State(bridge): State<Bridge>, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    let account = match signed_in(&bridge.inner.store, &headers).await {
        Ok(account) => account,
        Err(status) => return status.into_response(),
    };
    let Some(_) = &bridge.inner.git_mirror else {
        return Json(GitMirrorStatus { enabled: false }).into_response();
    };
    let collection = if body.is_empty() {
        None
    } else {
        match serde_json::from_slice::<GitMirrorStatusRequest>(&body) {
            Ok(req) => req.collection,
            Err(error) => return (StatusCode::BAD_REQUEST, error.to_string()).into_response(),
        }
    };
    let Some(collection) = collection else {
        return Json(GitMirrorStatus { enabled: true }).into_response();
    };
    match bridge
        .inner
        .store
        .resolve_git_mirror_project(&account.id, &collection, CollectionRole::Viewer)
        .await
    {
        Ok(paths) => Json(GitMirrorStatus {
            enabled: paths.is_some(),
        })
        .into_response(),
        Err(StoreError::NotFound { .. } | StoreError::Forbidden { .. }) => {
            Json(GitMirrorStatus { enabled: false }).into_response()
        }
        Err(error) => crate::internal(error),
    }
}

/// G9b: fetches the latest committed B12 YAML directory snapshot for `req.collection` from the mirror remote.
pub(crate) async fn import_dir(
    State(bridge): State<Bridge>,
    headers: HeaderMap,
    Json(req): Json<GitMirrorImportRequest>,
) -> Response {
    let account = match signed_in(&bridge.inner.store, &headers).await {
        Ok(account) => account,
        Err(status) => return status.into_response(),
    };
    let Some((service, _)) = &bridge.inner.git_mirror else {
        return (StatusCode::NOT_FOUND, "git mirror is not enabled on this server").into_response();
    };
    let paths = match bridge
        .inner
        .store
        .resolve_git_mirror_project(&account.id, &req.collection, CollectionRole::Editor)
        .await
    {
        Ok(Some(paths)) => paths,
        Ok(None) | Err(StoreError::NotFound { .. }) => {
            return (StatusCode::NOT_FOUND, "this project is not mirrored to git").into_response();
        }
        Err(StoreError::Forbidden { .. }) => {
            return (StatusCode::FORBIDDEN, "only editors may import into this project").into_response();
        }
        Err(error) => return crate::internal(error),
    };

    let mut candidates = Vec::new();
    if let Some(last) = paths.last_pushed_dir {
        candidates.push(last);
    }
    candidates.push(paths.current_dir);

    let repo_cfg = service.repo().clone();
    let collection = req.collection;
    match tokio::task::spawn_blocking(move || fetch_project_dir(&repo_cfg, &collection, &candidates)).await {
        Ok(Ok(snapshot)) => Json(snapshot).into_response(),
        Ok(Err(FetchMirrorError::NotMirroredYet)) => (
            StatusCode::NOT_FOUND,
            "this project has not been pushed to the mirror branch yet",
        )
            .into_response(),
        Ok(Err(FetchMirrorError::Backend(reason))) => (StatusCode::BAD_GATEWAY, reason).into_response(),
        Err(error) => crate::internal(error),
    }
}
