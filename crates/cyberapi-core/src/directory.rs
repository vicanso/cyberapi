//! The browser build's accounts and teams (`docs/architecture.md` §9.1), as
//! a reader sees them, and the rules for new ones. The desktop has none.

use crate::access::{CollectionRole, Grantee, TeamRole};
use crate::{AccountId, InviteId, McpTokenId, TeamId, Timestamp};
use serde::{Deserialize, Serialize};

pub const MIN_PASSWORD_CHARS: usize = 8;
pub const MAX_ACCOUNT_NAME_CHARS: usize = 64;
/// How long an invitation can be used (`docs/server-sync.md` §5).
pub const INVITE_DAYS: i64 = 7;
/// The longest an MCP token's name is.
pub const MAX_TOKEN_NAME_CHARS: usize = 64;
/// How every MCP token starts, so one pasted somewhere is recognised.
pub const MCP_TOKEN_PREFIX: &str = "cat_";
/// The lifetimes a new MCP token may be given, in days, the default first;
/// or none, for one that lasts until it is revoked.
pub const MCP_TOKEN_DAYS: [u32; 3] = [90, 30, 365];

/// An account, as every signed-in reader may see it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountInfo {
    pub id: AccountId,
    /// What it signs in with.
    pub name: String,
    pub display_name: String,
    /// A system administrator: manages accounts, not everyone's projects.
    pub admin: bool,
    /// Cannot sign in.
    pub disabled: bool,
    /// A demo account: signs in, but cannot change its own password (an
    /// administrator can still reset it).
    #[serde(default)]
    pub demo: bool,
    /// Number of non-expired login sessions currently held by this account.
    #[serde(default)]
    pub active_sessions: u32,
}

/// Which client type created a login session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionKind {
    #[default]
    Web,
    Desktop,
}

impl SessionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Desktop => "desktop",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "desktop" => Self::Desktop,
            _ => Self::Web,
        }
    }
}

/// An active login session, without its secret token hash.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub kind: SessionKind,
    #[serde(default)]
    pub user_agent: String,
    #[serde(default)]
    pub ip_addr: String,
    pub created_at: Timestamp,
    pub last_active_at: Timestamp,
    pub expires_at: i64,
    #[serde(default)]
    pub current: bool,
}

/// Summarizes a raw `User-Agent` header into a compact, human-readable device/browser label.
pub fn summarize_user_agent(ua: &str, kind: SessionKind) -> String {
    let trimmed = ua.trim();
    if trimmed.is_empty() {
        return match kind {
            SessionKind::Desktop => "CyberAPI Desktop".to_string(),
            SessionKind::Web => "Web browser".to_string(),
        };
    }

    let os = detect_os(trimmed);
    if trimmed.starts_with("CyberAPI/") {
        return match os {
            Some(os) => format!("CyberAPI Desktop ({os})"),
            None => "CyberAPI Desktop".to_string(),
        };
    }

    if let Some(browser) = detect_browser(trimmed) {
        return match os {
            Some(os) => format!("{browser} on {os}"),
            None => browser.to_string(),
        };
    }

    if kind == SessionKind::Desktop
        && let Some(os) = os
    {
        return format!("CyberAPI Desktop ({os})");
    }

    if trimmed.contains("Mozilla/")
        && let Some(os) = os
    {
        return format!("Browser on {os}");
    }

    truncate_summary(trimmed, 48)
}

fn detect_browser(ua: &str) -> Option<&'static str> {
    if ua.contains("Edg/") || ua.contains("EdgA/") || ua.contains("EdgiOS/") {
        Some("Edge")
    } else if ua.contains("OPR/") || ua.contains("Opera/") {
        Some("Opera")
    } else if ua.contains("Firefox/") || ua.contains("FxiOS/") {
        Some("Firefox")
    } else if ua.contains("Chrome/") || ua.contains("CriOS/") {
        Some("Chrome")
    } else if ua.contains("Safari/") {
        Some("Safari")
    } else {
        None
    }
}

fn detect_os(ua: &str) -> Option<&'static str> {
    if ua.contains("iPhone") || ua.contains("iPad") || ua.contains("iPod") {
        Some("iOS")
    } else if ua.contains("Android") {
        Some("Android")
    } else if ua.contains("Macintosh") || ua.contains("Mac OS X") || ua.contains("macos") {
        Some("macOS")
    } else if ua.contains("Windows") || ua.contains("windows") {
        Some("Windows")
    } else if ua.contains("Linux") || ua.contains("linux") {
        Some("Linux")
    } else {
        None
    }
}

fn truncate_summary(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

impl AccountInfo {
    /// What to call it: the display name, or the sign-in name without one.
    pub fn label(&self) -> &str {
        if self.display_name.trim().is_empty() {
            &self.name
        } else {
            &self.display_name
        }
    }
}

/// A team the reader is in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Team {
    pub id: TeamId,
    pub name: String,
    /// The reader's own space, which no one else can join.
    pub personal: bool,
    /// The reader's place in it.
    pub role: TeamRole,
}

/// Someone in a team.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub account: AccountInfo,
    pub role: TeamRole,
}

/// A project given to someone outside its team (§9.1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Grant {
    pub grantee: Grantee,
    /// The account's label or the team's name.
    pub name: String,
    pub role: CollectionRole,
}

/// The signed-in reader and their teams, their own space first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Me {
    pub account: AccountInfo,
    pub teams: Vec<Team>,
}

/// A team, and the place in it an invitation gives.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamPlace {
    pub team: TeamId,
    pub role: TeamRole,
}

/// An invitation to make an account (`docs/server-sync.md` §5), as the one
/// who sent it lists it while it can still be used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Invite {
    pub id: InviteId,
    /// The team the new account joins, and as what; `None`: an
    /// administrator's, for an account with only its own space.
    pub place: Option<TeamPlace>,
    /// The team's name, with `place`.
    pub team_name: Option<String>,
    pub created_at: Timestamp,
    pub expires_at: Timestamp,
}

/// An invitation just made, and what opens it: shown this once, never kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewInvite {
    pub invite: Invite,
    pub token: String,
}

/// An MCP token of the reader's: how an AI assistant signs in as them at the
/// bridge's `/v1/mcp`, and nowhere else. It reads what the account reads;
/// `can_send` lets it send the account's saved requests too, `can_write`
/// make and change APIs where the account edits (H1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct McpToken {
    pub id: McpTokenId,
    /// The machine or the client it is for, unique among the account's.
    pub name: String,
    pub can_send: bool,
    /// H1: a token from before says nothing: it may not.
    #[serde(default)]
    pub can_write: bool,
    pub created_at: Timestamp,
    /// `None`: until it is revoked.
    pub expires_at: Option<Timestamp>,
}

/// A token to issue: its name, whether it may send, and how many days it
/// lasts (one of [`MCP_TOKEN_DAYS`], or `None` for no end).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewMcpToken {
    pub name: String,
    pub can_send: bool,
    /// H1: a page from before asks for none.
    #[serde(default)]
    pub can_write: bool,
    pub days: Option<u32>,
}

/// A token just issued, and the secret itself: shown this once, never kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssuedMcpToken {
    pub token: McpToken,
    pub secret: String,
}

/// A token's name: 1 to 64 characters, not all blank.
pub fn valid_token_name(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty() && name.chars().count() <= MAX_TOKEN_NAME_CHARS
}

/// What an invitation's link says before an account is made with it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InviteInfo {
    /// Who sent it.
    pub inviter: String,
    /// The team it joins, if one.
    pub team: Option<String>,
}

/// The place in a team its member needs to invite someone in as `role`
/// (server-sync §5): an admin invites members and admins; only an owner
/// invites another owner.
pub fn invite_needs(role: TeamRole) -> TeamRole {
    match role {
        TeamRole::Owner => TeamRole::Owner,
        TeamRole::Admin | TeamRole::Member => TeamRole::Admin,
    }
}

/// A sign-in name: 1 to 64 characters, none of them blank.
pub fn valid_account_name(name: &str) -> bool {
    !name.is_empty() && name.chars().count() <= MAX_ACCOUNT_NAME_CHARS && !name.chars().any(char::is_whitespace)
}

pub fn valid_password(password: &str) -> bool {
    password.chars().count() >= MIN_PASSWORD_CHARS
}

/// Teams in the order a reader lists them: their own space, then by name.
pub fn sort_teams(teams: &mut [Team]) {
    teams.sort_by(|a, b| {
        b.personal
            .cmp(&a.personal)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_passwords() {
        assert!(valid_account_name("alice") && valid_account_name("张三"));
        assert!(!valid_account_name("") && !valid_account_name("a b") && !valid_account_name(&"x".repeat(65)));
        assert!(valid_password("12345678") && !valid_password("1234567"));
        let mut info = AccountInfo {
            name: "alice".into(),
            ..Default::default()
        };
        assert_eq!(info.label(), "alice");
        info.display_name = "Alice".into();
        assert_eq!(info.label(), "Alice");
    }

    #[test]
    fn only_an_owner_invites_an_owner() {
        assert_eq!(invite_needs(TeamRole::Member), TeamRole::Admin);
        assert_eq!(invite_needs(TeamRole::Admin), TeamRole::Admin);
        assert_eq!(invite_needs(TeamRole::Owner), TeamRole::Owner);
    }

    #[test]
    fn the_own_space_comes_first() {
        let team = |name: &str, personal: bool| Team {
            id: TeamId::new(name),
            name: name.into(),
            personal,
            role: TeamRole::Owner,
        };
        let mut teams = vec![team("qa", false), team("Backend", false), team("me", true)];
        sort_teams(&mut teams);
        let names: Vec<&str> = teams.iter().map(|team| team.name.as_str()).collect();
        assert_eq!(names, ["me", "Backend", "qa"]);
    }

    #[test]
    fn user_agents_summarize_cleanly() {
        assert_eq!(summarize_user_agent("", SessionKind::Web), "Web browser");
        assert_eq!(summarize_user_agent("   ", SessionKind::Desktop), "CyberAPI Desktop");
        assert_eq!(
            summarize_user_agent("CyberAPI/0.10.0 (macos; 15.3.1; aarch64)", SessionKind::Desktop),
            "CyberAPI Desktop (macOS)"
        );
        assert_eq!(
            summarize_user_agent("CyberAPI/0.10.0 (windows; x86_64)", SessionKind::Desktop),
            "CyberAPI Desktop (Windows)"
        );
        assert_eq!(
            summarize_user_agent("CyberAPI/0.10.0", SessionKind::Desktop),
            "CyberAPI Desktop"
        );
        assert_eq!(
            summarize_user_agent(
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.3 Safari/605.1.15",
                SessionKind::Web,
            ),
            "Safari on macOS"
        );
        assert_eq!(
            summarize_user_agent(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
                SessionKind::Web,
            ),
            "Chrome on Windows"
        );
        assert_eq!(
            summarize_user_agent(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0",
                SessionKind::Web,
            ),
            "Edge on Windows"
        );
        assert_eq!(
            summarize_user_agent(
                "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0",
                SessionKind::Web,
            ),
            "Firefox on Linux"
        );
        assert_eq!(
            summarize_user_agent(
                "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1",
                SessionKind::Web,
            ),
            "Safari on iOS"
        );
        assert_eq!(summarize_user_agent("curl/8.7.1", SessionKind::Web), "curl/8.7.1");
        let long = "CustomClient/".to_string() + &"x".repeat(60);
        let summarized = summarize_user_agent(&long, SessionKind::Web);
        assert_eq!(summarized.chars().count(), 48);
        assert!(summarized.ends_with('…'));
    }
}
