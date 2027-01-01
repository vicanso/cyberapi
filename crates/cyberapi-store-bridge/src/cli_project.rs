//! Read-only CLI snapshot wire types (`POST /v1/cli/project`).

use cyberapi_core::model::Collection;
use cyberapi_core::sync::ProjectConfig;
use serde::{Deserialize, Serialize};

/// Route path for read-only CLI snapshots (`POST /v1/cli/project`).
pub const CLI_PROJECT_PATH: &str = "/v1/cli/project";

/// Request payload for [`CLI_PROJECT_PATH`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CliProjectRequest {
    pub project: String,
}

/// Read-only project snapshot returned by [`CLI_PROJECT_PATH`] with secret
/// variable values scrubbed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CliProjectSnapshot {
    pub collection: Collection,
    pub revision: u64,
    pub config: ProjectConfig,
}

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_core::CollectionId;

    #[test]
    fn cli_project_types_round_trip_camel_case() {
        let req = CliProjectRequest {
            project: "Shop API".into(),
        };
        let req_json = serde_json::to_string(&req).expect("serialize request");
        assert_eq!(req_json, r#"{"project":"Shop API"}"#);
        assert_eq!(
            serde_json::from_str::<CliProjectRequest>(&req_json).expect("parse"),
            req
        );

        let snap = CliProjectSnapshot {
            collection: Collection {
                id: CollectionId::new("01JCLICOL00000000000000001"),
                name: "Shop API".into(),
                revision: 7,
                ..Default::default()
            },
            revision: 7,
            config: ProjectConfig {
                name: "Shop API".into(),
                ..Default::default()
            },
        };
        let snap_json = serde_json::to_string(&snap).expect("serialize snapshot");
        assert_eq!(
            serde_json::from_str::<CliProjectSnapshot>(&snap_json).expect("parse"),
            snap
        );
    }
}
