//! Every statement the store sends, and how each database takes it.
//!
//! sqlx's `Any` passes a statement through as written, and the two
//! databases number their placeholders differently: PostgreSQL `$1, $2`,
//! MySQL `?`. Each statement here is written once, in PostgreSQL's form,
//! numbering its placeholders from 1 in the order they appear — a test holds
//! every one to that — so MySQL's form is the same text with each `$n` made
//! `?`, bound in the same order. Only what the two spell differently — an
//! upsert — is written twice, as a [`Pair`].

use sqlx::AssertSqlSafe;
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    Postgres,
    MySql,
}

/// A statement the two databases spell differently.
pub struct Pair {
    pub pg: &'static str,
    pub my: &'static str,
}

impl Dialect {
    /// The dialect of a connection, by the name sqlx gives its backend.
    pub fn of(backend: &str) -> Option<Self> {
        match backend {
            "PostgreSQL" => Some(Self::Postgres),
            "MySQL" => Some(Self::MySql),
            _ => None,
        }
    }

    /// `statement` as this database takes it. Every statement is one of the
    /// constants below, never built from input, which is what makes the
    /// assertion true.
    pub fn sql(self, statement: &'static str) -> AssertSqlSafe<Cow<'static, str>> {
        AssertSqlSafe(match self {
            Self::Postgres => Cow::Borrowed(statement),
            Self::MySql => Cow::Owned(question_marks(statement)),
        })
    }

    pub fn pick(self, pair: &Pair) -> AssertSqlSafe<Cow<'static, str>> {
        AssertSqlSafe(Cow::Borrowed(match self {
            Self::Postgres => pair.pg,
            Self::MySql => pair.my,
        }))
    }
}

fn question_marks(statement: &str) -> String {
    let mut out = String::with_capacity(statement.len());
    let mut chars = statement.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '$' && chars.peek().is_some_and(char::is_ascii_digit) {
            while chars.peek().is_some_and(char::is_ascii_digit) {
                chars.next();
            }
            out.push('?');
        } else {
            out.push(ch);
        }
    }
    out
}

// ---- projects and who sees them --------------------------------------------

/// Every project an account sees, once per way it is reached: as a member
/// of the owning team (`team`, with the team role) or by a grant to the
/// account or one of its teams (`grant`, with the project role). The account
/// is bound three times.
pub const COLLECTIONS_VISIBLE: &str = "\
    SELECT c.seq, c.id, c.name, c.description, c.created_at, c.updated_at, c.owner_team, c.revision, 'team', tm.role \
    FROM collections c JOIN team_members tm ON tm.team = c.owner_team WHERE tm.account = $1 \
    UNION ALL \
    SELECT c.seq, c.id, c.name, c.description, c.created_at, c.updated_at, c.owner_team, c.revision, 'grant', g.role \
    FROM collections c JOIN collection_grants g ON g.collection = c.id \
    WHERE g.grantee_kind = 'account' AND g.grantee = $2 \
    UNION ALL \
    SELECT c.seq, c.id, c.name, c.description, c.created_at, c.updated_at, c.owner_team, c.revision, 'grant', g.role \
    FROM collections c JOIN collection_grants g ON g.collection = c.id \
    JOIN team_members tm ON tm.team = g.grantee \
    WHERE g.grantee_kind = 'team' AND tm.account = $3 \
    ORDER BY 1";

/// The ways one account reaches one project, as [`COLLECTIONS_VISIBLE`]
/// answers them. Bound: collection, account, three times.
pub const ROLE_OF: &str = "\
    SELECT 'team', tm.role FROM collections c JOIN team_members tm ON tm.team = c.owner_team \
    WHERE c.id = $1 AND tm.account = $2 \
    UNION ALL \
    SELECT 'grant', g.role FROM collection_grants g \
    WHERE g.collection = $3 AND g.grantee_kind = 'account' AND g.grantee = $4 \
    UNION ALL \
    SELECT 'grant', g.role FROM collection_grants g JOIN team_members tm ON tm.team = g.grantee \
    WHERE g.collection = $5 AND g.grantee_kind = 'team' AND tm.account = $6";

pub const COLLECTION_GET: &str =
    "SELECT id, name, description, created_at, updated_at, owner_team, revision FROM collections WHERE id = $1";
/// Holds the project's row for the transaction: every change to a project's
/// tree takes it first, so two cannot plan from the same lists (§7).
pub const COLLECTION_LOCK: &str = "SELECT id FROM collections WHERE id = $1 FOR UPDATE";
/// Whether a project has the id (G1), whoever may see it.
pub const COLLECTION_EXISTS: &str = "SELECT id FROM collections WHERE id = $1";
pub const COLLECTION_INSERT: &str = "INSERT INTO collections \
    (id, owner_team, name, description, created_at, updated_at) VALUES ($1, $2, $3, $4, $5, $6)";
pub const COLLECTION_UPDATE: &str = "UPDATE collections \
    SET name = $1, description = $2, updated_at = $3, revision = revision + 1 WHERE id = $4";
/// A change to the project's content (#21, §7).
pub const COLLECTION_TOUCH: &str = "UPDATE collections SET updated_at = $1, revision = revision + 1 WHERE id = $2";
pub const COLLECTION_DELETE: &str = "DELETE FROM collections WHERE id = $1";

// ---- accounts and teams ------------------------------------------------------

pub const ACCOUNT_INSERT: &str = "INSERT INTO accounts \
    (id, name, display_name, password_hash, admin, created_at) VALUES ($1, $2, $3, $4, $5, $6)";
pub const ACCOUNT_COUNT: &str = "SELECT COUNT(*) FROM accounts";
pub const ACCOUNT_LOGIN: &str = "SELECT id, name, display_name, admin, password_hash \
    FROM accounts WHERE name = $1 AND disabled = 0";
/// The account a provider subject is linked to, disabled ones included:
/// a disabled link must not fall through and bind someone else (G5).
pub const ACCOUNT_OIDC: &str = "SELECT id, name, display_name, admin, disabled \
    FROM accounts WHERE oidc_issuer = $1 AND oidc_subject = $2";
/// Enabled accounts whose name matches, ignoring case (the database's own
/// collation is not asked: `utf8mb4_bin` would not fold it). `oidc_issuer`
/// says whether one is already linked.
pub const ACCOUNT_BY_NAME_CI: &str = "SELECT id, name, display_name, admin, oidc_issuer \
    FROM accounts WHERE LOWER(name) = LOWER($1) AND disabled = 0";
/// Links an account that is still enabled and still unlinked. Zero rows, or
/// the unique index, means someone else took the subject or the account.
pub const ACCOUNT_BIND_OIDC: &str = "UPDATE accounts SET oidc_issuer = $1, oidc_subject = $2 \
    WHERE id = $3 AND disabled = 0 AND oidc_issuer IS NULL AND oidc_subject IS NULL";
pub const SESSION_INSERT: &str = "INSERT INTO sessions \
    (token_hash, account, expires_at, created_at, id, kind, user_agent, ip_addr, last_active_at) \
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)";
pub const SESSION_ACCOUNT: &str = "SELECT a.id, a.name, a.display_name, a.admin, s.last_active_at \
    FROM sessions s JOIN accounts a ON a.id = s.account \
    WHERE s.token_hash = $1 AND s.expires_at > $2 AND a.disabled = 0";
pub const SESSION_TOUCH_ACTIVE: &str = "UPDATE sessions SET last_active_at = $1 WHERE token_hash = $2";
pub const SESSION_DELETE: &str = "DELETE FROM sessions WHERE token_hash = $1";
pub const SESSIONS_EXPIRED_DELETE: &str = "DELETE FROM sessions WHERE expires_at <= $1";
pub const SESSIONS_ACTIVE_COUNTS: &str =
    "SELECT account, COUNT(*) FROM sessions WHERE expires_at > $1 GROUP BY account";
pub const SESSIONS_OF: &str = "SELECT id, token_hash, kind, user_agent, ip_addr, created_at, last_active_at, expires_at \
    FROM sessions WHERE account = $1 AND expires_at > $2";
pub const SESSION_TOKEN_OF: &str = "SELECT token_hash FROM sessions WHERE account = $1 AND id = $2";
pub const SESSION_DELETE_BY_ID: &str = "DELETE FROM sessions WHERE account = $1 AND id = $2";
pub const SESSIONS_EXPIRED_OF_DELETE: &str = "DELETE FROM sessions WHERE account = $1 AND expires_at <= $2";
pub const SESSIONS_OTHER_DELETE: &str = "DELETE FROM sessions WHERE account = $1 AND token_hash <> $2";
/// Claims the making of the first administrator. Of two setups at once,
/// one inserts the row; the other waits for it and inserts nothing.
pub const SETUP_CLAIM: Pair = Pair {
    pg: "INSERT INTO store_meta (name, value) VALUES ('setup', $1) ON CONFLICT (name) DO NOTHING",
    my: "INSERT IGNORE INTO store_meta (name, value) VALUES ('setup', ?)",
};
pub const TEAM_INSERT: &str = "INSERT INTO teams (id, name, personal_of, created_at) VALUES ($1, $2, $3, $4)";
pub const PERSONAL_TEAM: &str = "SELECT id FROM teams WHERE personal_of = $1";
pub const TEAM_ROLE: &str = "SELECT role FROM team_members WHERE team = $1 AND account = $2";
pub const MEMBER_UPSERT: Pair = Pair {
    pg: "INSERT INTO team_members (team, account, role) VALUES ($1, $2, $3) \
         ON CONFLICT (team, account) DO UPDATE SET role = EXCLUDED.role",
    my: "INSERT INTO team_members (team, account, role) VALUES (?, ?, ?) AS new \
         ON DUPLICATE KEY UPDATE role = new.role",
};
pub const MEMBER_DELETE: &str = "DELETE FROM team_members WHERE team = $1 AND account = $2";
pub const GRANT_UPSERT: Pair = Pair {
    pg: "INSERT INTO collection_grants (collection, grantee_kind, grantee, role) VALUES ($1, $2, $3, $4) \
         ON CONFLICT (collection, grantee_kind, grantee) DO UPDATE SET role = EXCLUDED.role",
    my: "INSERT INTO collection_grants (collection, grantee_kind, grantee, role) VALUES (?, ?, ?, ?) AS new \
         ON DUPLICATE KEY UPDATE role = new.role",
};
pub const GRANT_DELETE: &str =
    "DELETE FROM collection_grants WHERE collection = $1 AND grantee_kind = $2 AND grantee = $3";

// ---- the directory (§9.4) -----------------------------------------------------

pub const ACCOUNT_INFO: &str = "SELECT id, name, display_name, admin, disabled, demo FROM accounts WHERE id = $1";
pub const ACCOUNTS_ALL: &str = "SELECT id, name, display_name, admin, disabled, demo FROM accounts";
pub const ACCOUNT_NAME_COUNT: &str = "SELECT COUNT(*) FROM accounts WHERE name = $1";
pub const ACCOUNT_UPDATE: &str =
    "UPDATE accounts SET display_name = $1, admin = $2, disabled = $3, demo = $4 WHERE id = $5";
pub const ACCOUNT_PASSWORD: &str = "SELECT password_hash, demo FROM accounts WHERE id = $1";
pub const ACCOUNT_SET_PASSWORD: &str = "UPDATE accounts SET password_hash = $1 WHERE id = $2";
pub const SESSIONS_OF_DELETE: &str = "DELETE FROM sessions WHERE account = $1";
pub const INVITE_INSERT: &str = "INSERT INTO invites \
    (id, token_hash, inviter, team, role, created_at, expires_at) VALUES ($1, $2, $3, $4, $5, $6, $7)";
/// The invitations an account sent that can still be used (at unix `$2`),
/// with their team's name.
pub const INVITES_OPEN_OF: &str = "SELECT i.id, i.team, t.name, i.role, i.created_at, i.expires_at \
    FROM invites i LEFT JOIN teams t ON t.id = i.team \
    WHERE i.inviter = $1 AND i.used_by IS NULL AND i.revoked = 0 AND i.expires_at > $2";
pub const INVITE_REVOKE: &str = "UPDATE invites SET revoked = 1 \
    WHERE id = $1 AND inviter = $2 AND used_by IS NULL AND revoked = 0";
/// An invitation that can still be used: who sent it, and to which team.
pub const INVITE_OPEN: &str = "SELECT a.name, a.display_name, t.name \
    FROM invites i JOIN accounts a ON a.id = i.inviter LEFT JOIN teams t ON t.id = i.team \
    WHERE i.token_hash = $1 AND i.used_by IS NULL AND i.revoked = 0 AND i.expires_at > $2";
/// Uses an invitation for account `$1`: of two acceptances at once, one
/// claims it.
pub const INVITE_CLAIM: &str = "UPDATE invites SET used_by = $1 \
    WHERE token_hash = $2 AND used_by IS NULL AND revoked = 0 AND expires_at > $3";
pub const INVITE_PLACE: &str = "SELECT inviter, team, role FROM invites WHERE token_hash = $1";
pub const MCP_TOKEN_INSERT: &str = "INSERT INTO mcp_tokens \
    (id, token_hash, account, name, can_send, created_at, expires_at) VALUES ($1, $2, $3, $4, $5, $6, $7)";
/// An account's tokens that still sign in at unix `$2`.
pub const MCP_TOKENS_OF: &str = "SELECT t.id, t.name, t.can_send, t.created_at, t.expires_at, \
    CASE WHEN w.token IS NULL THEN 0 ELSE 1 END \
    FROM mcp_tokens t LEFT JOIN mcp_token_writes w ON w.token = t.id \
    WHERE t.account = $1 AND (t.expires_at IS NULL OR t.expires_at > $2)";
/// H1: a token that may make and change APIs.
pub const MCP_TOKEN_WRITE_INSERT: &str = "INSERT INTO mcp_token_writes (token) VALUES ($1)";
pub const MCP_TOKEN_NAME_COUNT: &str = "SELECT COUNT(*) FROM mcp_tokens WHERE account = $1 AND name = $2";
pub const MCP_TOKEN_DELETE: &str = "DELETE FROM mcp_tokens WHERE id = $1 AND account = $2";
/// The enabled account a token signs in as at unix `$2`, and the token.
pub const MCP_TOKEN_ACCOUNT: &str = "SELECT a.id, a.name, a.display_name, a.admin, \
    t.id, t.name, t.can_send, t.created_at, t.expires_at, CASE WHEN w.token IS NULL THEN 0 ELSE 1 END \
    FROM mcp_tokens t JOIN accounts a ON a.id = t.account \
    LEFT JOIN mcp_token_writes w ON w.token = t.id \
    WHERE t.token_hash = $1 AND (t.expires_at IS NULL OR t.expires_at > $2) AND a.disabled = 0";
/// The teams an account is in, with its place in each.
pub const TEAMS_OF: &str = "SELECT t.id, t.name, t.personal_of, tm.role \
    FROM teams t JOIN team_members tm ON tm.team = t.id WHERE tm.account = $1";
/// A team and the account's place in it, if it is in it.
pub const TEAM_OF: &str = "SELECT t.id, t.name, t.personal_of, tm.role \
    FROM teams t JOIN team_members tm ON tm.team = t.id WHERE t.id = $1 AND tm.account = $2";
pub const TEAM_EXISTS: &str = "SELECT COUNT(*) FROM teams WHERE id = $1";
/// Holds a team's members still while one change to them is checked and
/// made: two owners cannot each step down, leaving none.
pub const TEAM_LOCK: &str = "SELECT id FROM teams WHERE id = $1 FOR UPDATE";
pub const TEAM_RENAME: &str = "UPDATE teams SET name = $1 WHERE id = $2";
pub const TEAM_DELETE: &str = "DELETE FROM teams WHERE id = $1";
pub const TEAM_GRANTS_DELETE: &str = "DELETE FROM collection_grants WHERE grantee_kind = 'team' AND grantee = $1";
pub const TEAM_PROJECT_COUNT: &str = "SELECT COUNT(*) FROM collections WHERE owner_team = $1";
pub const TEAM_OWNER_COUNT: &str = "SELECT COUNT(*) FROM team_members WHERE team = $1 AND role = 'owner'";
pub const TEAM_MEMBERS: &str = "SELECT a.id, a.name, a.display_name, a.admin, a.disabled, a.demo, tm.role \
    FROM team_members tm JOIN accounts a ON a.id = tm.account WHERE tm.team = $1";
/// A project's grants, with what each grantee is called.
pub const GRANTS_OF: &str = "SELECT g.grantee_kind, g.grantee, g.role, a.name, a.display_name, t.name \
    FROM collection_grants g \
    LEFT JOIN accounts a ON g.grantee_kind = 'account' AND a.id = g.grantee \
    LEFT JOIN teams t ON g.grantee_kind = 'team' AND t.id = g.grantee \
    WHERE g.collection = $1";
pub const COLLECTION_TRANSFER: &str = "UPDATE collections SET owner_team = $1 WHERE id = $2";

// ---- the tree ----------------------------------------------------------------

pub const FOLDERS_OF: &str = "SELECT id, collection, children, name, created_at, updated_at \
    FROM folders WHERE collection = $1 ORDER BY seq";
pub const APIS_OF: &str = "SELECT id, collection, name, category, request, created_at, updated_at \
    FROM apis WHERE collection = $1 ORDER BY seq";
pub const API_IDS_OF: &str = "SELECT id FROM apis WHERE collection = $1 ORDER BY seq";
pub const API_GET: &str = "SELECT id, collection, name, category, request, created_at, updated_at \
    FROM apis WHERE id = $1 AND collection = $2";
/// Method, URI, extractions, status and tags out of `request`, not the body.
/// A row that is not JSON yields defaults so one damaged request does not
/// hide the project. The first `"method"` / `"uri"` is the field: the body
/// is written after them.
pub const API_HEADS: Pair = Pair {
    pg: "SELECT id, name, \
         COALESCE(substring(request from '\"method\"[[:space:]]*:[[:space:]]*\"([^\"]*)\"'), ''), \
         COALESCE(substring(request from '\"uri\"[[:space:]]*:[[:space:]]*\"([^\"]*)\"'), ''), \
         updated_at, \
         CASE WHEN request LIKE '%\"extractions\"%' THEN request ELSE '' END, \
         CASE WHEN request LIKE '%\"status\"%' THEN request ELSE '' END, \
         CASE WHEN request LIKE '%\"tags\"%' THEN request ELSE '' END \
         FROM apis WHERE collection = $1 ORDER BY seq",
    my: "SELECT id, name, \
         CASE WHEN JSON_VALID(request) THEN COALESCE(JSON_UNQUOTE(JSON_EXTRACT(request, '$.method')), '') ELSE '' END, \
         CASE WHEN JSON_VALID(request) THEN COALESCE(JSON_UNQUOTE(JSON_EXTRACT(request, '$.uri')), '') ELSE '' END, \
         updated_at, \
         CASE WHEN JSON_VALID(request) THEN COALESCE(CAST(JSON_EXTRACT(request, '$.extractions') AS CHAR), '') ELSE '' END, \
         CASE WHEN JSON_VALID(request) THEN COALESCE(JSON_UNQUOTE(JSON_EXTRACT(request, '$.status')), '') ELSE '' END, \
         CASE WHEN JSON_VALID(request) THEN COALESCE(CAST(JSON_EXTRACT(request, '$.tags') AS CHAR), '') ELSE '' END \
         FROM apis WHERE collection = ? ORDER BY seq",
};
pub const TOP_ORDER_OF: &str = "SELECT items FROM top_orders WHERE collection = $1";
pub const TOP_ORDER_UPSERT: Pair = Pair {
    pg: "INSERT INTO top_orders (collection, items) VALUES ($1, $2) \
         ON CONFLICT (collection) DO UPDATE SET items = EXCLUDED.items",
    my: "INSERT INTO top_orders (collection, items) VALUES (?, ?) AS new \
         ON DUPLICATE KEY UPDATE items = new.items",
};
pub const FOLDER_INSERT: &str = "INSERT INTO folders \
    (id, collection, name, children, created_at, updated_at) VALUES ($1, $2, $3, $4, $5, $6)";
pub const API_INSERT: &str = "INSERT INTO apis \
    (id, collection, name, category, request, created_at, updated_at) VALUES ($1, $2, $3, $4, $5, $6, $7)";
pub const FOLDER_SET_CHILDREN: &str = "UPDATE folders SET children = $1 WHERE id = $2 AND collection = $3";
pub const FOLDER_RENAME: &str = "UPDATE folders SET name = $1, updated_at = $2 WHERE id = $3 AND collection = $4";
pub const API_RENAME: &str = "UPDATE apis SET name = $1, updated_at = $2 WHERE id = $3 AND collection = $4";
pub const API_SAVE: &str = "UPDATE apis SET request = $1, updated_at = $2 WHERE id = $3 AND collection = $4";
pub const FOLDER_DELETE: &str = "DELETE FROM folders WHERE id = $1 AND collection = $2";
pub const API_DELETE: &str = "DELETE FROM apis WHERE id = $1 AND collection = $2";
/// How many APIs each project an account reaches has — the ways of
/// [`COLLECTIONS_VISIBLE`], not every project there is (PERF-4). The
/// account is bound three times.
pub const API_COUNTS: &str = "\
    SELECT a.collection, COUNT(*) FROM apis a WHERE a.collection IN ( \
    SELECT c.id FROM collections c JOIN team_members tm ON tm.team = c.owner_team WHERE tm.account = $1 \
    UNION \
    SELECT g.collection FROM collection_grants g WHERE g.grantee_kind = 'account' AND g.grantee = $2 \
    UNION \
    SELECT g.collection FROM collection_grants g JOIN team_members tm ON tm.team = g.grantee \
    WHERE g.grantee_kind = 'team' AND tm.account = $3) \
    GROUP BY a.collection";

// What folders and projects set (#66): a row only while they set something;
// a folder's goes with it (ON DELETE CASCADE).
pub const FOLDER_GET: &str = "SELECT id, collection, children, name, created_at, updated_at \
    FROM folders WHERE id = $1 AND collection = $2";
pub const FOLDER_TOUCH: &str = "UPDATE folders SET updated_at = $1 WHERE id = $2 AND collection = $3";
pub const FOLDER_SETTINGS_OF: &str = "SELECT folder, settings FROM folder_settings WHERE collection = $1";
pub const FOLDER_SETTINGS_UPSERT: Pair = Pair {
    pg: "INSERT INTO folder_settings (folder, collection, settings) VALUES ($1, $2, $3) \
         ON CONFLICT (folder) DO UPDATE SET collection = EXCLUDED.collection, settings = EXCLUDED.settings",
    my: "INSERT INTO folder_settings (folder, collection, settings) VALUES (?, ?, ?) AS new \
         ON DUPLICATE KEY UPDATE collection = new.collection, settings = new.settings",
};
pub const FOLDER_SETTINGS_DELETE: &str = "DELETE FROM folder_settings WHERE folder = $1";
pub const PROJECT_SETTINGS_OF: &str = "SELECT settings FROM project_settings WHERE collection = $1";
pub const PROJECT_SETTINGS_UPSERT: Pair = Pair {
    pg: "INSERT INTO project_settings (collection, settings) VALUES ($1, $2) \
         ON CONFLICT (collection) DO UPDATE SET settings = EXCLUDED.settings",
    my: "INSERT INTO project_settings (collection, settings) VALUES (?, ?) AS new \
         ON DUPLICATE KEY UPDATE settings = new.settings",
};
pub const PROJECT_SETTINGS_DELETE: &str = "DELETE FROM project_settings WHERE collection = $1";

// A whole configuration put in place of a project's (server-sync §3.3).
// Folders and variables are written again; an API that stays is rewritten
// in its row, which its responses hang from.
pub const FOLDER_OWNER: &str = "SELECT collection FROM folders WHERE id = $1";
pub const API_OWNER: &str = "SELECT collection FROM apis WHERE id = $1";
pub const VARIABLE_OWNER: &str = "SELECT collection FROM variables WHERE id = $1";
pub const API_REWRITE: &str = "UPDATE apis \
    SET name = $1, category = $2, request = $3, created_at = $4, updated_at = $5 WHERE id = $6 AND collection = $7";
pub const FOLDERS_DELETE_OF: &str = "DELETE FROM folders WHERE collection = $1";
pub const VARIABLES_DELETE_OF: &str = "DELETE FROM variables WHERE collection = $1";

// ---- variables -----------------------------------------------------------------

pub const VARIABLES_OF: &str = "SELECT id, collection, category, name, value, enabled, created_at, updated_at \
    FROM variables WHERE collection = $1 AND category = $2 ORDER BY seq";
pub const VARIABLES_ALL_OF: &str = "SELECT id, collection, category, name, value, enabled, created_at, updated_at \
    FROM variables WHERE collection = $1 ORDER BY seq";
pub const VARIABLE_GET: &str = "SELECT id, collection, category, name, value, enabled, created_at, updated_at \
    FROM variables WHERE id = $1 AND collection = $2";
pub const VARIABLE_INSERT: &str = "INSERT INTO variables \
    (id, collection, category, name, value, enabled, created_at, updated_at) \
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8)";
pub const VARIABLE_UPDATE: &str = "UPDATE variables \
    SET name = $1, value = $2, enabled = $3, updated_at = $4 WHERE id = $5 AND collection = $6";
pub const VARIABLE_DELETE: &str = "DELETE FROM variables WHERE id = $1 AND collection = $2";

// Named environments (#61), in each project's order, and which one a
// variable is in; a variable's row goes with it (ON DELETE CASCADE).
pub const ENVIRONMENTS_OF: &str = "SELECT id, collection, name, created_at, updated_at \
    FROM environments WHERE collection = $1 ORDER BY place, id";
pub const ENVIRONMENT_INSERT: &str = "INSERT INTO environments \
    (id, collection, name, place, created_at, updated_at) VALUES ($1, $2, $3, $4, $5, $6)";
pub const ENVIRONMENT_RENAME: &str =
    "UPDATE environments SET name = $1, updated_at = $2 WHERE id = $3 AND collection = $4";
pub const ENVIRONMENT_PLACE: &str = "UPDATE environments SET place = $1 WHERE id = $2 AND collection = $3";
pub const ENVIRONMENT_DELETE: &str = "DELETE FROM environments WHERE id = $1 AND collection = $2";
pub const ENVIRONMENT_OWNER: &str = "SELECT collection FROM environments WHERE id = $1";
pub const ENVIRONMENTS_DELETE_OF: &str = "DELETE FROM environments WHERE collection = $1";
pub const ENVIRONMENT_VARIABLES: &str =
    "SELECT variable FROM variable_environments WHERE environment = $1 AND collection = $2";
pub const VARIABLE_ENVIRONMENTS_OF: &str =
    "SELECT variable, environment FROM variable_environments WHERE collection = $1";
pub const VARIABLE_ENVIRONMENT_DELETE: &str = "DELETE FROM variable_environments WHERE variable = $1";
pub const VARIABLE_ENVIRONMENT_INSERT: &str =
    "INSERT INTO variable_environments (variable, collection, environment) VALUES ($1, $2, $3)";

// ---- what each account keeps ---------------------------------------------------

pub const PREF_GET: &str = "SELECT doc FROM prefs WHERE account = $1 AND scope = $2";
pub const PREF_UPSERT: Pair = Pair {
    pg: "INSERT INTO prefs (account, scope, doc) VALUES ($1, $2, $3) \
         ON CONFLICT (account, scope) DO UPDATE SET doc = EXCLUDED.doc",
    my: "INSERT INTO prefs (account, scope, doc) VALUES (?, ?, ?) AS new \
         ON DUPLICATE KEY UPDATE doc = new.doc",
};
/// Every account's state of one project, when the project goes.
pub const PREFS_DELETE_SCOPE: &str = "DELETE FROM prefs WHERE scope = $1";
/// How many accounts keep a document of `scope`, for the conformance probe.
#[cfg(any(test, feature = "conformance"))]
pub const PREFS_COUNT_SCOPE: &str = "SELECT COUNT(*) FROM prefs WHERE scope = $1";
/// The account's state of every project; its `app` settings stay.
pub const PREFS_CLEAR_WORKSPACES: &str = "DELETE FROM prefs WHERE account = $1 AND scope LIKE 'workspace/%'";

// The responses each API keeps, per account, newest by `seq`. They go with
// their API, project and account by the foreign keys.
pub const RESPONSE_INSERT: &str = "INSERT INTO responses \
    (id, account, collection, api, doc, summary, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7)";
pub const RESPONSES_OF: &str =
    "SELECT doc FROM responses WHERE account = $1 AND collection = $2 AND api = $3 ORDER BY seq DESC";
/// PERF-9: precomputed response summaries without bodies (falls back to `doc`
/// when `summary` is `NULL` on pre-migration rows).
pub const RESPONSE_SUMMARIES_OF: &str = "SELECT summary, CASE WHEN summary IS NULL THEN doc END \
    FROM responses WHERE account = $1 AND collection = $2 AND api = $3 ORDER BY seq DESC";
/// PERF-9: one of them, by its id.
pub const RESPONSE_GET: &str =
    "SELECT doc FROM responses WHERE account = $1 AND collection = $2 AND api = $3 AND id = $4";
pub const RESPONSE_NEWEST: &str =
    "SELECT doc FROM responses WHERE account = $1 AND collection = $2 AND api = $3 ORDER BY seq DESC LIMIT 1";
/// The oldest response kept: `$4` is how many newer ones there are, one
/// fewer than the reader keeps (D4).
pub const RESPONSE_OLDEST_KEPT: &str =
    "SELECT seq FROM responses WHERE account = $1 AND collection = $2 AND api = $3 ORDER BY seq DESC LIMIT 1 OFFSET $4";
/// D4: the newest `$3` of the project's, of any API.
pub const RESPONSES_RECENT: &str = "SELECT summary, CASE WHEN summary IS NULL THEN doc END \
    FROM responses WHERE account = $1 AND collection = $2 ORDER BY seq DESC LIMIT $3";
/// G4: a project as it was before it was replaced whole.
pub const VERSION_INSERT: &str = "INSERT INTO project_versions \
    (id, collection, revision, saved_at, saved_by, folders, apis, doc) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)";
/// G4: the oldest version kept: `$2` is how many newer ones there are.
pub const VERSION_OLDEST_KEPT: &str =
    "SELECT seq FROM project_versions WHERE collection = $1 ORDER BY seq DESC LIMIT 1 OFFSET $2";
pub const VERSIONS_TRIM: &str = "DELETE FROM project_versions WHERE collection = $1 AND seq < $2";
/// G4: a project's versions, newest first, without their configurations.
pub const VERSIONS_OF: &str = "SELECT id, revision, saved_at, saved_by, folders, apis \
    FROM project_versions WHERE collection = $1 ORDER BY seq DESC";
pub const VERSION_DOC: &str = "SELECT doc FROM project_versions WHERE collection = $1 AND id = $2";
pub const VERSION_BY_REVISION: &str =
    "SELECT doc FROM project_versions WHERE collection = $1 AND revision = $2 ORDER BY seq DESC LIMIT 1";
pub const RESPONSES_TRIM: &str =
    "DELETE FROM responses WHERE account = $1 AND collection = $2 AND api = $3 AND seq < $4";
pub const RESPONSES_CLEAR: &str = "DELETE FROM responses WHERE account = $1 AND collection = $2 AND api = $3";
pub const RESPONSES_CLEAR_ALL: &str = "DELETE FROM responses WHERE account = $1";

// Each account's cookie jar (R19: shared or scoped to a single collection).
pub const COOKIES_OF: &str = "SELECT doc FROM cookies WHERE account = $1 AND collection = $2";
pub const COOKIE_UPSERT: Pair = Pair {
    pg: "INSERT INTO cookies (account, collection, ckey, doc) VALUES ($1, $2, $3, $4) \
         ON CONFLICT (account, collection, ckey) DO UPDATE SET doc = EXCLUDED.doc",
    my: "INSERT INTO cookies (account, collection, ckey, doc) VALUES (?, ?, ?, ?) AS new \
         ON DUPLICATE KEY UPDATE doc = new.doc",
};
pub const COOKIE_DELETE: &str = "DELETE FROM cookies WHERE account = $1 AND collection = $2 AND ckey = $3";
pub const COOKIES_CLEAR: &str = "DELETE FROM cookies WHERE account = $1 AND collection = $2";
pub const COOKIES_DELETE_COLLECTION: &str = "DELETE FROM cookies WHERE collection = $1";

// ---- G9: git mirror & leader advisory lock -------------------------------------

pub const LEADER_TRY_LOCK: Pair = Pair {
    pg: "SELECT CASE WHEN pg_try_advisory_lock($1) THEN CAST(1 AS BIGINT) ELSE CAST(0 AS BIGINT) END",
    my: "SELECT CAST(COALESCE(GET_LOCK(?, 0), 0) AS SIGNED)",
};
pub const LEADER_UNLOCK: Pair = Pair {
    pg: "SELECT CASE WHEN pg_advisory_unlock($1) THEN CAST(1 AS BIGINT) ELSE CAST(0 AS BIGINT) END",
    my: "SELECT CAST(COALESCE(RELEASE_LOCK(?), 0) AS SIGNED)",
};

pub const COLLECTION_MIRROR_INFO: &str = "\
    SELECT c.id, c.name, c.description, c.revision, t.id, t.name, t.personal_of, a.name \
    FROM collections c \
    JOIN teams t ON t.id = c.owner_team \
    LEFT JOIN accounts a ON a.id = t.personal_of \
    WHERE c.id = $1";
pub const TEAM_COLLECTIONS: &str = "\
    SELECT c.id, c.name, c.description, c.revision, t.id, t.name, t.personal_of, a.name \
    FROM collections c \
    JOIN teams t ON t.id = c.owner_team \
    LEFT JOIN accounts a ON a.id = t.personal_of \
    WHERE c.owner_team = $1 ORDER BY c.seq";
pub const GIT_MIRROR_TRACKED: &str = "\
    SELECT (SELECT COUNT(*) FROM git_mirror_projects WHERE collection = $1) \
    + (SELECT COUNT(*) FROM git_mirror_queue WHERE collection = $2)";
pub const GIT_MIRROR_QUEUE_INSERT: &str = "INSERT INTO git_mirror_queue \
    (collection, revision, project_name, target_dir, actor_name, actor_display, deleted, doc, failed, last_error, created_at) \
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 0, '', $9)";
pub const GIT_MIRROR_QUEUE_OLDEST_KEPT: &str =
    "SELECT seq FROM git_mirror_queue WHERE collection = $1 ORDER BY seq DESC LIMIT 1 OFFSET $2";
pub const GIT_MIRROR_QUEUE_TRIM: &str = "DELETE FROM git_mirror_queue WHERE collection = $1 AND seq < $2";
pub const GIT_MIRROR_UNPUSHED_HAS_FAILED: &str =
    "SELECT COUNT(*) FROM git_mirror_queue WHERE collection = $1 AND failed = 1";
pub const GIT_MIRROR_UNPUSHED_REVISIONS: &str =
    "SELECT revision FROM git_mirror_queue WHERE collection = $1 GROUP BY revision ORDER BY revision DESC";
pub const GIT_MIRROR_PENDING_BATCH: &str = "\
    SELECT q.seq, q.collection, q.revision, q.project_name, q.target_dir, q.actor_name, q.actor_display, \
    q.deleted, q.doc, q.created_at, p.last_dir \
    FROM git_mirror_queue q \
    LEFT JOIN git_mirror_projects p ON p.collection = q.collection \
    ORDER BY q.seq ASC LIMIT $1";
pub const GIT_MIRROR_QUEUE_DELETE: &str = "DELETE FROM git_mirror_queue WHERE seq = $1";
pub const GIT_MIRROR_QUEUE_MARK_FAILED: &str = "UPDATE git_mirror_queue SET failed = 1, last_error = $1 WHERE seq = $2";
pub const GIT_MIRROR_PROJECT_UPSERT: Pair = Pair {
    pg: "INSERT INTO git_mirror_projects (collection, last_dir, pushed_revision) VALUES ($1, $2, $3) \
         ON CONFLICT (collection) DO UPDATE SET last_dir = EXCLUDED.last_dir, pushed_revision = EXCLUDED.pushed_revision",
    my: "INSERT INTO git_mirror_projects (collection, last_dir, pushed_revision) VALUES (?, ?, ?) AS new \
         ON DUPLICATE KEY UPDATE last_dir = new.last_dir, pushed_revision = new.pushed_revision",
};
pub const GIT_MIRROR_PROJECT_DELETE: &str = "DELETE FROM git_mirror_projects WHERE collection = $1";
pub const GIT_MIRROR_PROJECT_LAST_DIR: &str = "SELECT last_dir FROM git_mirror_projects WHERE collection = $1";

// ---- A12 / G7: run records -------------------------------------------------------

pub const RUN_RECORD_INSERT: &str = "INSERT INTO run_records \
    (id, collection, account, monitor_id, started_at, summary, doc) VALUES ($1, $2, $3, $4, $5, $6, $7)";
pub const RUN_RECORD_MANUAL_OLDEST_KEPT: &str = "SELECT seq FROM run_records \
    WHERE collection = $1 AND account = $2 AND monitor_id IS NULL ORDER BY seq DESC LIMIT 1 OFFSET $3";
pub const RUN_RECORDS_MANUAL_TRIM: &str =
    "DELETE FROM run_records WHERE collection = $1 AND account = $2 AND monitor_id IS NULL AND seq < $3";
pub const RUN_RECORD_MONITOR_OLDEST_KEPT: &str = "SELECT seq FROM run_records \
    WHERE collection = $1 AND monitor_id = $2 ORDER BY seq DESC LIMIT 1 OFFSET $3";
pub const RUN_RECORDS_MONITOR_TRIM: &str =
    "DELETE FROM run_records WHERE collection = $1 AND monitor_id = $2 AND seq < $3";
pub const RUN_RECORDS_SUMMARIES_OF: &str = "SELECT summary FROM run_records \
    WHERE collection = $1 AND (monitor_id IS NOT NULL OR account = $2) ORDER BY seq DESC";
pub const RUN_RECORDS_MONITOR_SUMMARIES_OF: &str =
    "SELECT summary FROM run_records WHERE collection = $1 AND monitor_id = $2 ORDER BY seq DESC";
pub const RUN_RECORD_GET: &str = "SELECT doc FROM run_records \
    WHERE collection = $1 AND id = $2 AND (monitor_id IS NOT NULL OR account = $3)";

// ---- G7 / R16a: monitors & notification channels --------------------------------

pub const CHANNELS_OF: &str = "SELECT id, collection, name, kind, url, on_monitor, on_project_change, enabled, created_at \
    FROM notification_channels WHERE collection = $1 ORDER BY seq";
pub const CHANNEL_GET: &str = "SELECT id, collection, name, kind, url, on_monitor, on_project_change, enabled, created_at \
    FROM notification_channels WHERE collection = $1 AND id = $2";
pub const CHANNEL_INSERT: &str = "INSERT INTO notification_channels \
    (id, collection, name, kind, url, on_monitor, on_project_change, enabled, created_at) \
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)";
pub const CHANNEL_UPDATE: &str = "UPDATE notification_channels \
    SET name = $1, kind = $2, url = $3, on_monitor = $4, on_project_change = $5, enabled = $6 \
    WHERE collection = $7 AND id = $8";
pub const CHANNEL_DELETE: &str = "DELETE FROM notification_channels WHERE collection = $1 AND id = $2";

pub const MONITORS_OF: &str = "SELECT id, collection, name, folder, environment, cron, delay_ms, retries, bail, \
    channel_ids, credentials, enabled, last_run_at, next_run_at, last_status, last_run_id, created_at, plan_id \
    FROM monitors WHERE collection = $1 ORDER BY seq";
pub const MONITOR_GET: &str = "SELECT id, collection, name, folder, environment, cron, delay_ms, retries, bail, \
    channel_ids, credentials, enabled, last_run_at, next_run_at, last_status, last_run_id, created_at, plan_id \
    FROM monitors WHERE collection = $1 AND id = $2";
pub const MONITOR_INSERT: &str = "INSERT INTO monitors \
    (id, collection, name, folder, environment, cron, delay_ms, retries, bail, channel_ids, credentials, enabled, \
    last_run_at, next_run_at, next_run_unix, running_until_unix, last_status, last_run_id, created_at, plan_id) \
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, NULL, $13, $14, NULL, NULL, NULL, $15, $16)";
pub const MONITOR_UPDATE: &str = "UPDATE monitors \
    SET name = $1, folder = $2, environment = $3, cron = $4, delay_ms = $5, retries = $6, bail = $7, \
    channel_ids = $8, credentials = $9, enabled = $10, next_run_at = $11, next_run_unix = $12, plan_id = $13 \
    WHERE collection = $14 AND id = $15";
pub const MONITOR_UPDATE_CHANNEL_IDS: &str = "UPDATE monitors SET channel_ids = $1 WHERE collection = $2 AND id = $3";
pub const MONITOR_DELETE: &str = "DELETE FROM monitors WHERE collection = $1 AND id = $2";
pub const RUN_RECORDS_DELETE_MONITOR: &str = "DELETE FROM run_records WHERE collection = $1 AND monitor_id = $2";
pub const MONITORS_DUE: &str = "SELECT id, collection FROM monitors \
    WHERE enabled = 1 AND next_run_unix IS NOT NULL AND next_run_unix <= $1 \
    AND (running_until_unix IS NULL OR running_until_unix <= $2) \
    ORDER BY next_run_unix ASC, seq ASC LIMIT $3";
pub const MONITOR_CLAIM_LOCK: &str = "UPDATE monitors SET running_until_unix = $1 WHERE id = $2 AND (running_until_unix IS NULL OR running_until_unix <= $3)";
pub const MONITOR_BY_ID: &str = "SELECT id, collection, name, folder, environment, cron, delay_ms, retries, bail, \
    channel_ids, credentials, enabled, last_run_at, next_run_at, last_status, last_run_id, created_at, plan_id \
    FROM monitors WHERE id = $1";
pub const MONITOR_COLLECTION_META: &str = "SELECT name, description FROM collections WHERE id = $1";
pub const MONITOR_FINISH_RUN: &str = "UPDATE monitors \
    SET last_run_at = $1, last_status = $2, last_run_id = $3, next_run_at = $4, next_run_unix = $5, running_until_unix = NULL \
    WHERE id = $6";
pub const MONITOR_RELEASE_CLAIM: &str = "UPDATE monitors SET running_until_unix = NULL WHERE id = $1";

// ---- server-side scheduled source sync ------------------------------------------

pub const PROJECT_SETTINGS_ALL: &str = "SELECT collection, settings FROM project_settings";
pub const FOLDER_SETTINGS_ALL: &str = "SELECT folder, collection, settings FROM folder_settings";
pub const SOURCE_SYNC_STATE_ALL: &str = "SELECT collection, scope, url, last_attempt_unix, last_success_unix, \
    next_run_unix, last_status, last_error, added_count, updated_count FROM source_sync_state";
pub const SOURCE_SYNC_STATE_OF: &str = "SELECT collection, scope, url, last_attempt_unix, last_success_unix, \
    next_run_unix, last_status, last_error, added_count, updated_count FROM source_sync_state \
    WHERE collection = $1 ORDER BY scope";
pub const SOURCE_SYNC_STATE_UPSERT: Pair = Pair {
    pg: "INSERT INTO source_sync_state (collection, scope, url, last_attempt_unix, last_success_unix, \
         next_run_unix, last_status, last_error, added_count, updated_count) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
         ON CONFLICT (collection, scope) DO UPDATE SET url = EXCLUDED.url, \
         last_attempt_unix = EXCLUDED.last_attempt_unix, last_success_unix = EXCLUDED.last_success_unix, \
         next_run_unix = EXCLUDED.next_run_unix, last_status = EXCLUDED.last_status, \
         last_error = EXCLUDED.last_error, added_count = EXCLUDED.added_count, updated_count = EXCLUDED.updated_count",
    my: "INSERT INTO source_sync_state (collection, scope, url, last_attempt_unix, last_success_unix, \
         next_run_unix, last_status, last_error, added_count, updated_count) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) AS new \
         ON DUPLICATE KEY UPDATE url = new.url, last_attempt_unix = new.last_attempt_unix, \
         last_success_unix = new.last_success_unix, next_run_unix = new.next_run_unix, \
         last_status = new.last_status, last_error = new.last_error, \
         added_count = new.added_count, updated_count = new.updated_count",
};
pub const SOURCE_SYNC_STATE_DELETE: &str = "DELETE FROM source_sync_state WHERE collection = $1 AND scope = $2";

// ---- #11: per-API comments and @mentions -----------------------------------

pub const API_EXISTS: &str = "SELECT id FROM apis WHERE collection = $1 AND id = $2";
pub const API_COMMENTS_OF_API: &str = "\
    SELECT c.id, c.collection, c.api, c.author, a.name, a.display_name, c.body, c.mentions_json, c.created_at \
    FROM api_comments c \
    JOIN accounts a ON a.id = c.author \
    WHERE c.collection = $1 AND c.api = $2 \
    ORDER BY c.seq ASC";
pub const API_COMMENT_COUNTS: &str = "SELECT api, COUNT(*) FROM api_comments WHERE collection = $1 GROUP BY api";
pub const API_COMMENT_INSERT: &str = "INSERT INTO api_comments \
    (id, collection, api, author, body, mentions_json, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7)";
pub const API_COMMENT_AUTHOR: &str = "SELECT author FROM api_comments WHERE id = $1 AND collection = $2";
pub const API_COMMENT_DELETE: &str = "DELETE FROM api_comments WHERE id = $1 AND collection = $2";
pub const API_COMMENTS_DELETE_OF_API: &str = "DELETE FROM api_comments WHERE collection = $1 AND api = $2";
pub const COLLECTION_MENTIONABLE_ACCOUNTS: &str = "\
    SELECT a.id, a.name, a.display_name \
    FROM accounts a \
    WHERE a.disabled = 0 \
      AND ( \
        EXISTS (SELECT 1 FROM collections c JOIN team_members tm ON tm.team = c.owner_team WHERE c.id = $1 AND tm.account = a.id) \
        OR EXISTS (SELECT 1 FROM collection_grants g WHERE g.collection = $2 AND g.grantee_kind = 'account' AND g.grantee = a.id) \
        OR EXISTS (SELECT 1 FROM collection_grants g JOIN team_members tm ON tm.team = g.grantee WHERE g.collection = $3 AND g.grantee_kind = 'team' AND tm.account = a.id) \
      )";
pub const COMMENT_MENTION_INSERT: Pair = Pair {
    pg: "INSERT INTO comment_mentions (id, comment_id, account, read_at) VALUES ($1, $2, $3, NULL) \
         ON CONFLICT (comment_id, account) DO NOTHING",
    my: "INSERT IGNORE INTO comment_mentions (id, comment_id, account, read_at) VALUES (?, ?, ?, NULL)",
};
pub const COMMENT_MENTIONS_UNREAD: &str = "\
    SELECT m.id, m.comment_id, cm.collection, col.name, cm.api, COALESCE(a.name, ''), \
           cm.author, auth.name, auth.display_name, cm.body, cm.created_at, m.read_at \
    FROM comment_mentions m \
    JOIN api_comments cm ON cm.id = m.comment_id \
    JOIN collections col ON col.id = cm.collection \
    JOIN accounts auth ON auth.id = cm.author \
    LEFT JOIN apis a ON a.collection = cm.collection AND a.id = cm.api \
    WHERE m.account = $1 \
      AND m.read_at IS NULL \
      AND ( \
        EXISTS (SELECT 1 FROM team_members tm WHERE tm.team = col.owner_team AND tm.account = $2) \
        OR EXISTS (SELECT 1 FROM collection_grants g WHERE g.collection = col.id AND g.grantee_kind = 'account' AND g.grantee = $3) \
        OR EXISTS (SELECT 1 FROM collection_grants g JOIN team_members tm ON tm.team = g.grantee WHERE g.collection = col.id AND g.grantee_kind = 'team' AND tm.account = $4) \
      ) \
    ORDER BY cm.seq DESC";
pub const COMMENT_MENTION_MARK_READ: &str =
    "UPDATE comment_mentions SET read_at = $1 WHERE account = $2 AND id = $3 AND read_at IS NULL";

// ---- Step 8: lightweight change reviews -------------------------------------------

pub const REVIEWS_OF: &str = "SELECT id, collection, title, description, author_id, author_name, base_revision, \
    status, reviewer_name, review_note, merged_revision, created_at, updated_at \
    FROM change_reviews WHERE collection = $1 ORDER BY created_at DESC, seq DESC";
pub const REVIEW_GET: &str = "SELECT id, collection, title, description, author_id, author_name, base_revision, \
    status, reviewer_name, review_note, merged_revision, created_at, updated_at, proposed_doc, base_doc \
    FROM change_reviews WHERE collection = $1 AND id = $2";
pub const REVIEW_INSERT: &str = "INSERT INTO change_reviews \
    (id, collection, title, description, author_id, author_name, base_revision, status, \
    reviewer_name, review_note, merged_revision, proposed_doc, base_doc, created_at, updated_at) \
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, NULL, '', NULL, $9, $10, $11, $12)";
pub const REVIEW_UPDATE_DECISION: &str = "UPDATE change_reviews \
    SET status = $1, reviewer_name = $2, review_note = $3, merged_revision = $4, updated_at = $5 \
    WHERE collection = $6 AND id = $7";
pub const REVIEW_WITHDRAW: &str =
    "UPDATE change_reviews SET status = $1, updated_at = $2 WHERE collection = $3 AND id = $4";
pub const REVIEWS_DELETE_COLLECTION: &str = "DELETE FROM change_reviews WHERE collection = $1";

// ---- the conformance probe -------------------------------------------------------

#[cfg(any(test, feature = "conformance"))]
pub const PROBE_COUNTS: [&str; 18] = [
    "SELECT COUNT(*) FROM collections WHERE id = $1",
    "SELECT COUNT(*) FROM folders WHERE collection = $1",
    "SELECT COUNT(*) FROM apis WHERE collection = $1",
    "SELECT COUNT(*) FROM variables WHERE collection = $1",
    "SELECT COUNT(*) FROM top_orders WHERE collection = $1",
    "SELECT COUNT(*) FROM collection_grants WHERE collection = $1",
    "SELECT COUNT(*) FROM responses WHERE collection = $1",
    "SELECT COUNT(*) FROM run_records WHERE collection = $1",
    "SELECT COUNT(*) FROM monitors WHERE collection = $1",
    "SELECT COUNT(*) FROM notification_channels WHERE collection = $1",
    "SELECT COUNT(*) FROM cookies WHERE collection = $1",
    "SELECT COUNT(*) FROM folder_settings WHERE collection = $1",
    "SELECT COUNT(*) FROM project_settings WHERE collection = $1",
    "SELECT COUNT(*) FROM environments WHERE collection = $1",
    "SELECT COUNT(*) FROM variable_environments WHERE collection = $1",
    "SELECT COUNT(*) FROM api_comments WHERE collection = $1",
    "SELECT COUNT(*) FROM change_reviews WHERE collection = $1",
    // Last: bound to the workspace scope, not the id.
    "SELECT COUNT(*) FROM prefs WHERE scope = $1",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Every single-spelling statement, for the placeholder check.
    const ALL: &[&str] = &[
        COLLECTION_EXISTS,
        INVITE_INSERT,
        INVITES_OPEN_OF,
        INVITE_REVOKE,
        INVITE_OPEN,
        INVITE_CLAIM,
        INVITE_PLACE,
        MCP_TOKEN_INSERT,
        MCP_TOKENS_OF,
        MCP_TOKEN_WRITE_INSERT,
        MCP_TOKEN_NAME_COUNT,
        MCP_TOKEN_DELETE,
        MCP_TOKEN_ACCOUNT,
        COLLECTIONS_VISIBLE,
        ROLE_OF,
        COLLECTION_GET,
        COLLECTION_LOCK,
        COLLECTION_INSERT,
        COLLECTION_UPDATE,
        COLLECTION_TOUCH,
        COLLECTION_DELETE,
        ACCOUNT_INSERT,
        ACCOUNT_COUNT,
        ACCOUNT_LOGIN,
        ACCOUNT_OIDC,
        ACCOUNT_BY_NAME_CI,
        ACCOUNT_BIND_OIDC,
        SESSION_INSERT,
        SESSION_ACCOUNT,
        SESSION_TOUCH_ACTIVE,
        SESSION_DELETE,
        SESSIONS_EXPIRED_DELETE,
        SESSIONS_ACTIVE_COUNTS,
        SESSIONS_OF,
        SESSION_TOKEN_OF,
        SESSION_DELETE_BY_ID,
        SESSIONS_EXPIRED_OF_DELETE,
        SESSIONS_OTHER_DELETE,
        TEAM_INSERT,
        PERSONAL_TEAM,
        TEAM_ROLE,
        MEMBER_DELETE,
        GRANT_DELETE,
        ACCOUNT_INFO,
        ACCOUNTS_ALL,
        ACCOUNT_NAME_COUNT,
        ACCOUNT_UPDATE,
        ACCOUNT_PASSWORD,
        ACCOUNT_SET_PASSWORD,
        SESSIONS_OF_DELETE,
        TEAMS_OF,
        TEAM_OF,
        TEAM_EXISTS,
        TEAM_LOCK,
        TEAM_RENAME,
        TEAM_DELETE,
        TEAM_GRANTS_DELETE,
        TEAM_PROJECT_COUNT,
        TEAM_OWNER_COUNT,
        TEAM_MEMBERS,
        GRANTS_OF,
        COLLECTION_TRANSFER,
        FOLDERS_OF,
        APIS_OF,
        API_IDS_OF,
        FOLDER_OWNER,
        API_OWNER,
        VARIABLE_OWNER,
        API_REWRITE,
        FOLDERS_DELETE_OF,
        VARIABLES_DELETE_OF,
        VARIABLES_ALL_OF,
        API_GET,
        API_COUNTS,
        FOLDER_GET,
        FOLDER_TOUCH,
        FOLDER_SETTINGS_OF,
        FOLDER_SETTINGS_DELETE,
        PROJECT_SETTINGS_OF,
        PROJECT_SETTINGS_DELETE,
        TOP_ORDER_OF,
        FOLDER_INSERT,
        API_INSERT,
        FOLDER_SET_CHILDREN,
        FOLDER_RENAME,
        API_RENAME,
        API_SAVE,
        FOLDER_DELETE,
        API_DELETE,
        VARIABLES_OF,
        VARIABLE_GET,
        VARIABLE_INSERT,
        VARIABLE_UPDATE,
        VARIABLE_DELETE,
        ENVIRONMENTS_OF,
        ENVIRONMENT_INSERT,
        ENVIRONMENT_RENAME,
        ENVIRONMENT_PLACE,
        ENVIRONMENT_DELETE,
        ENVIRONMENT_OWNER,
        ENVIRONMENTS_DELETE_OF,
        ENVIRONMENT_VARIABLES,
        VARIABLE_ENVIRONMENTS_OF,
        VARIABLE_ENVIRONMENT_DELETE,
        VARIABLE_ENVIRONMENT_INSERT,
        PREF_GET,
        PREFS_DELETE_SCOPE,
        PREFS_COUNT_SCOPE,
        PREFS_CLEAR_WORKSPACES,
        RESPONSE_INSERT,
        RESPONSES_OF,
        RESPONSE_SUMMARIES_OF,
        RESPONSE_GET,
        RESPONSE_NEWEST,
        RESPONSE_OLDEST_KEPT,
        RESPONSES_RECENT,
        VERSION_INSERT,
        VERSION_OLDEST_KEPT,
        VERSIONS_TRIM,
        VERSIONS_OF,
        VERSION_DOC,
        RESPONSES_TRIM,
        RESPONSES_CLEAR,
        RESPONSES_CLEAR_ALL,
        COOKIES_OF,
        COOKIE_DELETE,
        COOKIES_CLEAR,
        COOKIES_DELETE_COLLECTION,
        COLLECTION_MIRROR_INFO,
        TEAM_COLLECTIONS,
        GIT_MIRROR_TRACKED,
        GIT_MIRROR_QUEUE_INSERT,
        GIT_MIRROR_QUEUE_OLDEST_KEPT,
        GIT_MIRROR_QUEUE_TRIM,
        GIT_MIRROR_UNPUSHED_HAS_FAILED,
        GIT_MIRROR_UNPUSHED_REVISIONS,
        GIT_MIRROR_PENDING_BATCH,
        GIT_MIRROR_QUEUE_DELETE,
        GIT_MIRROR_QUEUE_MARK_FAILED,
        GIT_MIRROR_PROJECT_DELETE,
        GIT_MIRROR_PROJECT_LAST_DIR,
        RUN_RECORD_INSERT,
        RUN_RECORD_MANUAL_OLDEST_KEPT,
        RUN_RECORDS_MANUAL_TRIM,
        RUN_RECORD_MONITOR_OLDEST_KEPT,
        RUN_RECORDS_MONITOR_TRIM,
        RUN_RECORDS_SUMMARIES_OF,
        RUN_RECORDS_MONITOR_SUMMARIES_OF,
        RUN_RECORD_GET,
        CHANNELS_OF,
        CHANNEL_GET,
        CHANNEL_INSERT,
        CHANNEL_UPDATE,
        CHANNEL_DELETE,
        MONITORS_OF,
        MONITOR_GET,
        MONITOR_INSERT,
        MONITOR_UPDATE,
        MONITOR_UPDATE_CHANNEL_IDS,
        MONITOR_DELETE,
        RUN_RECORDS_DELETE_MONITOR,
        MONITORS_DUE,
        MONITOR_CLAIM_LOCK,
        MONITOR_BY_ID,
        MONITOR_COLLECTION_META,
        MONITOR_FINISH_RUN,
        MONITOR_RELEASE_CLAIM,
        PROJECT_SETTINGS_ALL,
        FOLDER_SETTINGS_ALL,
        SOURCE_SYNC_STATE_ALL,
        SOURCE_SYNC_STATE_OF,
        SOURCE_SYNC_STATE_DELETE,
        API_EXISTS,
        API_COMMENTS_OF_API,
        API_COMMENT_COUNTS,
        API_COMMENT_INSERT,
        API_COMMENT_AUTHOR,
        API_COMMENT_DELETE,
        API_COMMENTS_DELETE_OF_API,
        COLLECTION_MENTIONABLE_ACCOUNTS,
        COMMENT_MENTIONS_UNREAD,
        COMMENT_MENTION_MARK_READ,
        VERSION_BY_REVISION,
        REVIEWS_OF,
        REVIEW_GET,
        REVIEW_INSERT,
        REVIEW_UPDATE_DECISION,
        REVIEW_WITHDRAW,
        REVIEWS_DELETE_COLLECTION,
    ];

    fn placeholders(statement: &str) -> Vec<usize> {
        let mut found = Vec::new();
        let mut chars = statement.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '$' {
                let mut number = String::new();
                while let Some(digit) = chars.peek().filter(|c| c.is_ascii_digit()) {
                    number.push(*digit);
                    chars.next();
                }
                found.push(number.parse().unwrap_or(0));
            }
        }
        found
    }

    #[test]
    fn placeholders_count_up_from_one_in_order() {
        // MySQL binds `?` by position, so `$n` must be the n-th placeholder.
        for statement in ALL.iter().chain(PROBE_COUNTS.iter()) {
            let found = placeholders(statement);
            let expected: Vec<usize> = (1..=found.len()).collect();
            assert_eq!(found, expected, "{statement}");
        }
        for pair in [
            MEMBER_UPSERT,
            GRANT_UPSERT,
            TOP_ORDER_UPSERT,
            PREF_UPSERT,
            SETUP_CLAIM,
            FOLDER_SETTINGS_UPSERT,
            PROJECT_SETTINGS_UPSERT,
            API_HEADS,
            COOKIE_UPSERT,
            LEADER_TRY_LOCK,
            LEADER_UNLOCK,
            GIT_MIRROR_PROJECT_UPSERT,
            SOURCE_SYNC_STATE_UPSERT,
            COMMENT_MENTION_INSERT,
        ] {
            assert_eq!(placeholders(pair.pg).len(), pair.my.matches('?').count(), "{}", pair.pg);
        }
    }

    #[test]
    fn mysql_gets_question_marks() {
        assert_eq!(
            question_marks("a = $1 AND b = $12, c = '$'"),
            "a = ? AND b = ?, c = '$'"
        );
    }
}
