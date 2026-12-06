//! G10 (post-deployment bridge self-check) & G9b (import from Git mirror) domain types.

use crate::CollectionId;
use serde::{Deserialize, Serialize};
use url::Url;

/// The six checks executed on `cyberapi-bridge` for [`G10`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckSection {
    Database,
    AllowTarget,
    Oidc,
    GitMirror,
    Ai,
    MonitorScheduler,
}

impl CheckSection {
    /// Fixed display order in the deployment self-check dialog.
    pub const ALL: [Self; 6] = [
        Self::Database,
        Self::AllowTarget,
        Self::Oidc,
        Self::GitMirror,
        Self::Ai,
        Self::MonitorScheduler,
    ];

    /// Link into `docs/DEPLOY.md` / `docs/DEPLOY_zh.md` for configuring or troubleshooting this check.
    pub fn deploy_doc_url(self, repo: &str, zh: bool) -> String {
        let base = repo.trim_end_matches('/');
        let (file, anchor) = match (zh, self) {
            (false, Self::Database) => ("DEPLOY.md", "what-you-need"),
            (false, Self::AllowTarget) => ("DEPLOY.md", "where-requests-may-go"),
            (false, Self::Oidc) => ("DEPLOY.md", "accounts-teams-and-invitations"),
            (false, Self::GitMirror) => ("DEPLOY.md", "git-mirror"),
            (false, Self::Ai | Self::MonitorScheduler) => ("DEPLOY.md", "options"),
            (true, Self::Database) => ("DEPLOY_zh.md", "需要什么"),
            (true, Self::AllowTarget) => ("DEPLOY_zh.md", "请求能发往哪里"),
            (true, Self::Oidc) => ("DEPLOY_zh.md", "账号团队和邀请"),
            (true, Self::GitMirror) => ("DEPLOY_zh.md", "git-镜像"),
            (true, Self::Ai | Self::MonitorScheduler) => ("DEPLOY_zh.md", "选项"),
        };
        format!("{base}/blob/main/docs/{file}#{anchor}")
    }
}

/// Outcome of one live bridge self-check item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SelfCheckStatus {
    Ok,
    Unconfigured,
    Error,
}

/// One row of the non-persisted deployment self-check report returned by `POST /v1/self-check`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelfCheckItem {
    pub section: CheckSection,
    pub status: SelfCheckStatus,
    /// Factual configuration summary when available (never includes secrets).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Detailed failure reason when `status` is [`SelfCheckStatus::Error`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Ephemeral self-check report evaluated by `cyberapi-bridge` for a system administrator.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelfCheckReport {
    #[serde(default)]
    pub items: Vec<SelfCheckItem>,
}

/// Request body for `POST /v1/git-mirror`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitMirrorStatusRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<CollectionId>,
}

/// Response body for `GET`/`POST /v1/git-mirror`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitMirrorStatus {
    pub enabled: bool,
}

/// Request body for `POST /v1/git-mirror/import`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitMirrorImportRequest {
    pub collection: CollectionId,
}

/// B12 YAML directory snapshot fetched by `cyberapi-bridge` from a project's Git mirror subdirectory.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitMirrorSnapshot {
    pub branch: String,
    pub commit: String,
    pub directory: String,
    pub files: Vec<(String, String)>,
}

/// Removes inline credentials (username tokens on HTTP(S) or passwords on any URL) for safe display.
pub fn redact_url_credentials(raw: &str) -> String {
    let trimmed = raw.trim();
    let Ok(mut parsed) = Url::parse(trimmed) else {
        return trimmed.to_string();
    };
    if parsed.password().is_some() {
        let _ = parsed.set_password(Some("***"));
    } else if matches!(parsed.scheme(), "http" | "https") && !parsed.username().is_empty() {
        let _ = parsed.set_username("***");
    }
    parsed.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_check_report_and_mirror_snapshot_round_trip() {
        let report = SelfCheckReport {
            items: vec![
                SelfCheckItem {
                    section: CheckSection::Database,
                    status: SelfCheckStatus::Ok,
                    note: Some("PostgreSQL".into()),
                    error: None,
                },
                SelfCheckItem {
                    section: CheckSection::GitMirror,
                    status: SelfCheckStatus::Error,
                    note: Some("https://***@git.example.com/team/repo.git (main)".into()),
                    error: Some("authentication rejected".into()),
                },
            ],
        };
        let encoded = serde_json::to_string(&report).expect("encode report");
        assert_eq!(
            serde_json::from_str::<SelfCheckReport>(&encoded).expect("decode report"),
            report
        );

        let snap = GitMirrorSnapshot {
            branch: "main".into(),
            commit: "1234567".into(),
            directory: "team/orders-01JAPROJ".into(),
            files: vec![("cyberapi.yaml".into(), "version: 29\n".into())],
        };
        let encoded = serde_json::to_string(&snap).expect("encode snap");
        assert_eq!(
            serde_json::from_str::<GitMirrorSnapshot>(&encoded).expect("decode snap"),
            snap
        );
    }

    #[test]
    fn deploy_doc_anchors_exist_in_bilingual_deploy_guides() {
        let en = include_str!("../../../docs/DEPLOY.md");
        let zh = include_str!("../../../docs/DEPLOY_zh.md");
        let repo = "https://github.com/vicanso/cyberapi";

        for section in CheckSection::ALL {
            let en_url = section.deploy_doc_url(repo, false);
            let en_anchor = en_url.split('#').nth(1).expect("en anchor");
            assert!(
                en.contains(&format!("(#{en_anchor})")),
                "missing English deploy anchor #{en_anchor} in docs/DEPLOY.md"
            );

            let zh_url = section.deploy_doc_url(repo, true);
            let zh_anchor = zh_url.split('#').nth(1).expect("zh anchor");
            assert!(
                zh.contains(&format!("(#{zh_anchor})")),
                "missing Chinese deploy anchor #{zh_anchor} in docs/DEPLOY_zh.md"
            );
        }
    }

    #[test]
    fn redact_url_credentials_masks_tokens_and_passwords() {
        assert_eq!(
            redact_url_credentials("https://x-access-token:secret-tok@git.example.com/org/repo.git"),
            "https://x-access-token:***@git.example.com/org/repo.git"
        );
        assert_eq!(
            redact_url_credentials("https://glpat-secret@gitlab.example.com/org/repo.git"),
            "https://***@gitlab.example.com/org/repo.git"
        );
        assert_eq!(
            redact_url_credentials("ssh://git@git.example.com:2222/org/repo.git"),
            "ssh://git@git.example.com:2222/org/repo.git"
        );
        assert_eq!(
            redact_url_credentials("http://127.0.0.1:11434/v1"),
            "http://127.0.0.1:11434/v1"
        );
    }
}
