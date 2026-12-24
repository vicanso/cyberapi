//! Pure domain DTOs and privacy filter for lightweight teammate presence on
//! shared server projects (`POST /v1/presence`).
//!
//! Kept ephemeral on the bridge process with zero project revision bumps and
//! zero persisted database tables.

use crate::{AccountId, CollectionId, ItemId};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// One teammate currently viewing a shared project (and optionally one API).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ApiViewer {
    pub account: AccountId,
    pub name: String,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api: Option<ItemId>,
}

impl ApiViewer {
    /// Human-readable display label (`displayName` when non-blank, else `name`).
    pub fn label(&self) -> &str {
        if self.display_name.trim().is_empty() {
            &self.name
        } else {
            &self.display_name
        }
    }

    /// Single uppercase glyph for compact avatar pills.
    pub fn initial(&self) -> String {
        let Some(first) = self.label().trim().chars().next() else {
            return "?".to_string();
        };
        first.to_uppercase().collect()
    }
}

/// Client heartbeat sent to `POST /v1/presence`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PresenceHeartbeat {
    pub collection: CollectionId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api: Option<ItemId>,
    #[serde(default)]
    pub leaving: bool,
}

/// Active teammates returned from `POST /v1/presence` (excluding caller).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PresenceReply {
    pub peers: Vec<ApiViewer>,
}

/// Privacy guard: strips scratch and reader-local (`local_only`) item IDs so
/// unsynced private item IDs never leave the machine in presence heartbeats.
pub fn sanitize_presence_api(
    api: Option<&ItemId>,
    is_scratch: bool,
    local_members: &HashSet<ItemId>,
) -> Option<ItemId> {
    let id = api?;
    if is_scratch || local_members.contains(id) {
        None
    } else {
        Some(id.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_and_initial_follow_account_display_rules() {
        let named = ApiViewer {
            account: AccountId::new("a1"),
            name: "alice".into(),
            display_name: " Alice ".into(),
            api: None,
        };
        assert_eq!(named.label(), " Alice ");
        assert_eq!(named.initial(), "A");

        let plain = ApiViewer {
            account: AccountId::new("a2"),
            name: "bob".into(),
            display_name: "   ".into(),
            api: None,
        };
        assert_eq!(plain.label(), "bob");
        assert_eq!(plain.initial(), "B");

        let cjk = ApiViewer {
            account: AccountId::new("a3"),
            name: "zhang".into(),
            display_name: "张三".into(),
            api: None,
        };
        assert_eq!(cjk.initial(), "张");
        assert_eq!(ApiViewer::default().initial(), "?");
    }

    #[test]
    fn sanitize_strips_scratch_and_local_only_ids() {
        let synced = ItemId::new("api-synced");
        let local = ItemId::new("api-local");
        let local_members: HashSet<ItemId> = [local.clone()].into_iter().collect();

        assert_eq!(
            sanitize_presence_api(Some(&synced), false, &local_members),
            Some(synced.clone())
        );
        assert_eq!(sanitize_presence_api(Some(&synced), true, &local_members), None);
        assert_eq!(sanitize_presence_api(Some(&local), false, &local_members), None);
        assert_eq!(sanitize_presence_api(None, false, &local_members), None);
    }

    #[test]
    fn presence_payloads_round_trip_json() {
        let req = PresenceHeartbeat {
            collection: CollectionId::new("proj1"),
            api: Some(ItemId::new("api1")),
            leaving: false,
        };
        let encoded = serde_json::to_string(&req).expect("encode req");
        assert_eq!(
            serde_json::from_str::<PresenceHeartbeat>(&encoded).expect("decode req"),
            req
        );

        let reply = PresenceReply {
            peers: vec![ApiViewer {
                account: AccountId::new("u1"),
                name: "ann".into(),
                display_name: "Ann".into(),
                api: Some(ItemId::new("api1")),
            }],
        };
        let encoded = serde_json::to_string(&reply).expect("encode reply");
        assert_eq!(
            serde_json::from_str::<PresenceReply>(&encoded).expect("decode reply"),
            reply
        );
    }
}
