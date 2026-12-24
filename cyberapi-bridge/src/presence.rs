//! Ephemeral active-API teammate presence (`POST /v1/presence`).
//!
//! Like [`crate::in_flight::InFlight`], presence state is intentionally kept
//! strictly in memory for a single bridge process: zero SQL tables, zero
//! `Collection.revision` bumps, and zero persisted drafts/configs.

use crate::Bridge;
use crate::auth::{signed_in, unix_now};
use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use cyberapi_core::presence::{ApiViewer, PresenceHeartbeat, PresenceReply};
use cyberapi_core::{AccountId, CollectionId};
use cyberapi_store::StoreError;
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

/// How long a presence heartbeat remains live before expiring without refresh.
pub const PRESENCE_TTL: Duration = Duration::from_secs(75);

#[derive(Clone, Debug)]
struct Entry {
    viewer: ApiViewer,
    expires_at: u64,
}

/// In-memory per-project teammate presence table, scoped to one bridge process.
#[derive(Default)]
pub(crate) struct PresenceRegistry {
    projects: Mutex<HashMap<CollectionId, HashMap<AccountId, Entry>>>,
}

impl PresenceRegistry {
    pub(crate) fn record(&self, viewer: ApiViewer, collection: &CollectionId, leaving: bool) -> Vec<ApiViewer> {
        let now = unix_now().max(0) as u64;
        self.record_at(viewer, collection, leaving, now)
    }

    pub(crate) fn record_at(
        &self,
        viewer: ApiViewer,
        collection: &CollectionId,
        leaving: bool,
        now: u64,
    ) -> Vec<ApiViewer> {
        let caller = viewer.account.clone();
        let mut projects = self.projects.lock().unwrap_or_else(PoisonError::into_inner);
        let map = projects.entry(collection.clone()).or_default();
        map.retain(|_, entry| entry.expires_at > now);

        if leaving {
            map.remove(&caller);
        } else {
            map.insert(
                caller.clone(),
                Entry {
                    viewer,
                    expires_at: now.saturating_add(PRESENCE_TTL.as_secs()),
                },
            );
        }

        let mut peers: Vec<ApiViewer> = map
            .values()
            .filter(|entry| entry.viewer.account != caller)
            .map(|entry| entry.viewer.clone())
            .collect();
        if map.is_empty() {
            projects.remove(collection);
        }
        peers.sort_by(|a, b| {
            a.label()
                .to_lowercase()
                .cmp(&b.label().to_lowercase())
                .then_with(|| a.account.cmp(&b.account))
        });
        peers
    }

    /// Prunes expired entries across all collections; returns count removed.
    pub(crate) fn prune(&self) -> usize {
        let now = unix_now().max(0) as u64;
        self.prune_at(now)
    }

    pub(crate) fn prune_at(&self, now: u64) -> usize {
        let mut projects = self.projects.lock().unwrap_or_else(PoisonError::into_inner);
        let mut removed = 0;
        projects.retain(|_, peers| {
            let before = peers.len();
            peers.retain(|_, entry| entry.expires_at > now);
            removed += before - peers.len();
            !peers.is_empty()
        });
        removed
    }
}

/// `POST /v1/presence`: authenticates a web or desktop session (rejecting
/// `cat_` MCP tokens), verifies at least `Viewer` access on `req.collection`,
/// updates caller presence, and returns active peers excluding self.
pub(crate) async fn handle(
    State(bridge): State<Bridge>,
    headers: HeaderMap,
    Json(req): Json<PresenceHeartbeat>,
) -> Response {
    let account = match signed_in(&bridge.inner.store, &headers).await {
        Ok(account) => account,
        Err(status) => return status.into_response(),
    };
    let scoped = bridge.inner.store.scoped(account.id.clone());
    match scoped.collections().get(req.collection.clone()).await {
        Ok(_) => {}
        Err(StoreError::NotFound { .. }) => {
            return (StatusCode::NOT_FOUND, "project not found").into_response();
        }
        Err(StoreError::Forbidden { .. }) => {
            return (StatusCode::FORBIDDEN, "access denied").into_response();
        }
        Err(error) => return crate::internal(error),
    }

    let viewer = ApiViewer {
        account: account.id,
        name: account.name,
        display_name: account.display_name,
        api: req.api,
    };
    let peers = bridge.inner.presence.record(viewer, &req.collection, req.leaving);
    Json(PresenceReply { peers }).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_core::ItemId;

    fn viewer(id: &str, name: &str, display: &str, api: Option<ItemId>) -> ApiViewer {
        ApiViewer {
            account: AccountId::new(id),
            name: name.into(),
            display_name: display.into(),
            api,
        }
    }

    #[test]
    fn registry_excludes_self_expires_ttl_and_handles_leaving() {
        let reg = PresenceRegistry::default();
        let col = CollectionId::new("proj");
        let a1 = Some(ItemId::new("api-1"));
        let a2 = Some(ItemId::new("api-2"));

        assert!(
            reg.record_at(viewer("u1", "ann", "Ann", a1.clone()), &col, false, 100)
                .is_empty()
        );
        let peers_for_bob = reg.record_at(viewer("u2", "bob", "", a2), &col, false, 110);
        assert_eq!(peers_for_bob.len(), 1);
        assert_eq!(peers_for_bob[0].account, AccountId::new("u1"));
        assert_eq!(peers_for_bob[0].api, a1);

        // Refreshing Bob excludes Bob and sorts peers deterministically.
        let ann_from_bob = reg.record_at(viewer("u2", "bob", "", None), &col, false, 120);
        assert_eq!(ann_from_bob.len(), 1);

        // Ann expires after 100 + 75 = 175.
        assert_eq!(reg.prune_at(175), 1);
        assert!(
            reg.record_at(viewer("u2", "bob", "", None), &col, false, 175)
                .is_empty()
        );

        // Leaving removes caller immediately.
        assert!(
            reg.record_at(viewer("u1", "ann", "Ann", a1), &col, false, 260)
                .is_empty()
        );
        assert_eq!(reg.record_at(viewer("u2", "bob", "", None), &col, false, 265).len(), 1);
        assert_eq!(
            reg.record_at(viewer("u1", "ann", "Ann", None), &col, true, 266).len(),
            1
        );
        assert!(
            reg.record_at(viewer("u2", "bob", "", None), &col, false, 267)
                .is_empty()
        );
    }
}
