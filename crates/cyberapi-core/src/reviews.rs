//! Lightweight change reviews for shared server projects (MODEL 37).

use serde::{Deserialize, Serialize};

use crate::sync::ProjectConfig;
use crate::{AccountId, CollectionId, Timestamp};

/// Maximum characters allowed in a change review title.
pub const MAX_REVIEW_TITLE_CHARS: usize = 200;

/// Maximum characters allowed in a review description or decision note.
pub const MAX_REVIEW_NOTE_CHARS: usize = 4_000;

/// Lifecycle state of a [`ChangeReview`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReviewStatus {
    /// Submitted and waiting for a manager decision (or author withdrawal).
    #[default]
    Open,
    /// Approved by a manager and applied to the server project.
    Approved,
    /// Rejected by a manager without changing the server project.
    Rejected,
    /// Withdrawn before approval by the author or a manager.
    Withdrawn,
}

impl ReviewStatus {
    /// Returns `true` while the review is still waiting on a decision.
    pub fn is_open(self) -> bool {
        matches!(self, Self::Open)
    }

    /// Canonical lowercase storage key matching serde's camelCase representation.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
            Self::Withdrawn => "withdrawn",
        }
    }

    /// Parses the canonical storage key back into a [`ReviewStatus`].
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "open" => Some(Self::Open),
            "approved" => Some(Self::Approved),
            "rejected" => Some(Self::Rejected),
            "withdrawn" => Some(Self::Withdrawn),
            _ => None,
        }
    }
}

/// Compact review metadata returned by list queries and decision mutations.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ChangeReviewSummary {
    pub id: String,
    pub collection: CollectionId,
    pub title: String,
    pub description: String,
    pub author_id: AccountId,
    pub author_name: String,
    pub base_revision: u64,
    pub status: ReviewStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer_name: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub review_note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_revision: Option<u64>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// Full change review payload including the proposed snapshot and optional base snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ChangeReview {
    pub summary: ChangeReviewSummary,
    pub proposed: ProjectConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_config: Option<ProjectConfig>,
}

/// Input payload sent by an Editor or Manager when opening a change review.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NewChangeReview {
    pub collection: CollectionId,
    pub title: String,
    pub description: String,
    pub base_revision: u64,
    pub proposed: ProjectConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_config: Option<ProjectConfig>,
}

/// Clears plain-text values of secret variables so secret values never enter review payloads.
pub fn scrub_secrets(config: &mut ProjectConfig) {
    if config.settings.secret_variables.is_empty() {
        return;
    }
    for variable in &mut config.variables {
        if config.settings.secret_variables.contains(&variable.id) {
            variable.value.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ProjectSettings, Variable, VariableCategory};

    #[test]
    fn status_round_trips_camel_case_and_db_keys() {
        for status in [
            ReviewStatus::Open,
            ReviewStatus::Approved,
            ReviewStatus::Rejected,
            ReviewStatus::Withdrawn,
        ] {
            let json = serde_json::to_string(&status).expect("serialize status");
            assert_eq!(json, format!("\"{}\"", status.as_str()));
            assert_eq!(ReviewStatus::parse(status.as_str()), Some(status));
            let decoded: ReviewStatus = serde_json::from_str(&json).expect("deserialize status");
            assert_eq!(decoded, status);
        }
        assert!(ReviewStatus::Open.is_open());
        assert!(!ReviewStatus::Approved.is_open());
        assert_eq!(ReviewStatus::parse("unknown"), None);
    }

    #[test]
    fn scrub_secrets_clears_secret_variable_values_only() {
        let mut config = ProjectConfig {
            settings: ProjectSettings {
                secret_variables: ["v_secret".to_owned().into()].into_iter().collect(),
                ..Default::default()
            },
            variables: vec![
                Variable {
                    id: "v_secret".to_owned().into(),
                    collection: "c1".to_owned().into(),
                    category: VariableCategory::Environment,
                    name: "API_KEY".to_owned(),
                    value: "super-secret".to_owned(),
                    enabled: true,
                    environment: None,
                    created_at: Timestamp::from_unix(100),
                    updated_at: Timestamp::from_unix(100),
                },
                Variable {
                    id: "v_plain".to_owned().into(),
                    collection: "c1".to_owned().into(),
                    category: VariableCategory::Environment,
                    name: "BASE_URL".to_owned(),
                    value: "https://example.com".to_owned(),
                    enabled: true,
                    environment: None,
                    created_at: Timestamp::from_unix(100),
                    updated_at: Timestamp::from_unix(100),
                },
            ],
            ..Default::default()
        };

        scrub_secrets(&mut config);

        assert_eq!(config.variables[0].value, "");
        assert_eq!(config.variables[1].value, "https://example.com");
    }

    #[test]
    fn review_payload_serializes_with_camel_case_and_default_omission() {
        let review = ChangeReview {
            summary: ChangeReviewSummary {
                id: "r1".to_owned(),
                collection: "c1".to_owned().into(),
                title: "Add user endpoint".to_owned(),
                description: "Adds GET /users".to_owned(),
                author_id: "u1".to_owned().into(),
                author_name: "Alice".to_owned(),
                base_revision: 4,
                status: ReviewStatus::Open,
                reviewer_name: None,
                review_note: String::new(),
                merged_revision: None,
                created_at: Timestamp::from_unix(100),
                updated_at: Timestamp::from_unix(100),
            },
            proposed: ProjectConfig::default(),
            base_config: None,
        };
        let value = serde_json::to_value(&review).expect("serialize review");
        let summary = &value["summary"];
        assert_eq!(summary["baseRevision"], 4);
        assert_eq!(summary["authorName"], "Alice");
        assert_eq!(summary["status"], "open");
        assert!(summary.get("reviewerName").is_none());
        assert!(summary.get("reviewNote").is_none());
        assert!(summary.get("mergedRevision").is_none());
        assert!(value.get("baseConfig").is_none());

        let round_trip: ChangeReview = serde_json::from_value(value).expect("deserialize review");
        assert_eq!(round_trip, review);
    }
}
