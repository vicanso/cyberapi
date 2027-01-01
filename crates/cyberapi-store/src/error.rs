use cyberapi_core::access::{CollectionRole, TeamRole};
use cyberapi_core::sync::ApplyError;
use cyberapi_core::tree::TreeError;
use serde::{Deserialize, Serialize};
use snafu::Snafu;

/// What a store refuses or fails with. Serializable, because the browser
/// receives it from the bridge exactly as the bridge's store answered it; the
/// variants a reader can cause are distinct so the UI can say what happened.
#[derive(Clone, Debug, PartialEq, Eq, Snafu, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[snafu(visibility(pub))]
pub enum StoreError {
    /// Not there — or, in the browser build, not visible to this reader,
    /// which is answered the same way so it does not tell them it exists.
    #[snafu(display("{what:?} {id} was not found"))]
    NotFound { what: Entity, id: String },
    /// Visible, but the reader's role is not enough for the change.
    #[snafu(display("this needs the {needed:?} role"))]
    Forbidden { needed: CollectionRole },
    #[snafu(display("a name is required"))]
    NameRequired,
    /// A change to accounts or teams the rules do not allow (§9).
    #[snafu(display("refused: {reason:?}"))]
    Refused { reason: Refusal },
    /// A whole configuration was to replace the project's as of revision
    /// `base`, and the project has moved on to `revision` since: nothing was
    /// written (`docs/server-sync.md` §3.3).
    #[snafu(display("the project is at revision {revision}, not {base}"))]
    Stale { base: u64, revision: u64 },
    /// A folder, API or variable a configuration brings has an id another
    /// project's item has, or one the configuration gives twice.
    #[snafu(display("the id {id} is taken"))]
    IdTaken { id: String },
    /// A tree change the rules refuse: a folder into itself, an API used as a
    /// folder. A missing item or folder is [`StoreError::NotFound`] instead.
    #[snafu(display("{source}"))]
    Tree { source: TreeError },
    /// The backend itself failed: the database, the disk, the network.
    #[snafu(display("storage failed: {message}"))]
    Backend { message: String },
}

impl StoreError {
    pub fn not_found(what: Entity, id: impl ToString) -> Self {
        Self::NotFound {
            what,
            id: id.to_string(),
        }
    }

    pub fn backend(error: impl std::fmt::Display) -> Self {
        Self::Backend {
            message: error.to_string(),
        }
    }
}

/// A merge that cannot be applied is the same refusal a single change would
/// get: a blank name, a missing item, a folder moved into itself.
impl From<ApplyError> for StoreError {
    fn from(error: ApplyError) -> Self {
        match error {
            ApplyError::NameRequired => Self::NameRequired,
            ApplyError::MissingItem { id } => Self::not_found(Entity::Item, id),
            ApplyError::MissingApi { id } => Self::not_found(Entity::Api, id),
            ApplyError::MissingFolder { id } => Self::not_found(Entity::Folder, id),
            ApplyError::Tree(source) => Self::from(source),
        }
    }
}

/// A plan's "not in this tree" is the store's "not found", so a missing id
/// reads the same whichever method met it.
impl From<TreeError> for StoreError {
    fn from(error: TreeError) -> Self {
        match error {
            TreeError::UnknownItem { id } => Self::not_found(Entity::Item, id),
            TreeError::UnknownFolder { id } => Self::not_found(Entity::Folder, id),
            source => Self::Tree { source },
        }
    }
}

/// What a [`StoreError::NotFound`] was looking for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Entity {
    Collection,
    Folder,
    Api,
    /// A folder or an API.
    Item,
    Variable,
    /// A project's named environment (#61).
    Environment,
    /// A team the reader is not in (the browser build's).
    Team,
    Account,
    Invite,
    McpToken,
    /// One of an API's responses (PERF-9).
    Response,
    /// A12: a recorded manual or monitor run.
    RunRecord,
    /// G7: a scheduled monitor.
    Monitor,
    /// Step 4: a saved run plan.
    RunPlan,
    /// G7 / R16a: a project notification channel.
    NotificationChannel,
    /// #11: a per-API comment on a server project.
    Comment,
    /// Step 8: a pending or decided change review on a server project.
    Review,
    /// A login session on the bridge.
    Session,
}

/// Why a change to accounts or teams was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "why", rename_all = "camelCase")]
pub enum Refusal {
    /// Only a system administrator manages accounts.
    AdminOnly,
    /// The reader's place in the team is not enough.
    TeamRole {
        needed: TeamRole,
    },
    /// A personal space has its owner and no one else, and keeps its name.
    PersonalSpace,
    /// A team keeps at least one owner.
    LastOwner,
    /// A team that owns projects cannot go; move them first.
    TeamHasProjects,
    /// Another account signs in with that name.
    NameTaken,
    /// A sign-in name is 1 to 64 characters, none of them blank.
    BadAccountName,
    PasswordTooShort,
    WrongPassword,
    /// A demo account cannot change its own password.
    DemoAccount,
    /// An administrator cannot disable or demote themselves.
    NotYourself,
    /// The invitation was used, revoked or ran out — or never was
    /// (`docs/server-sync.md` §5).
    InviteGone,
    /// An MCP token's name is 1 to 64 characters, not all blank.
    BadTokenName,
    /// The account has a token of that name already.
    TokenNameTaken,
    /// A token lasts one of `MCP_TOKEN_DAYS`, or until revoked.
    BadTokenDays,
    /// The client keeps projects in an older shape than the server
    /// (`cyberapi_core::version::MODEL`): what it wrote would drop what it
    /// cannot read. It may still read.
    ClientTooOld,
    /// The project has an environment of that name already (#61).
    EnvironmentNameTaken,
    /// G7: the monitor's cron expression is invalid.
    InvalidCron,
    /// G7: the monitor's interval is shorter than the bridge's minimum.
    MonitorIntervalTooShort {
        min_secs: u64,
    },
    /// G7: storing monitor credentials requires `--monitor-key-file` on the bridge.
    MonitorKeyUnconfigured,
    /// G7: this monitor is already running right now.
    MonitorBusy,
    /// G7 / R16a: webhook URL must be a valid `http://` or `https://` address.
    BadChannelUrl,
    /// #11: comment body must contain non-whitespace characters.
    CommentEmpty,
    /// #11: comment body exceeds the maximum allowed length.
    CommentTooLong,
    /// Cannot revoke the login session used by the caller's own request.
    CannotRevokeCurrentSession,
    /// Step 8: editors must submit changes through a manager-approved review instead of direct sync.
    ReviewRequired,
    /// Step 8: the target project moved on and the change review conflicts with current server state.
    ReviewConflict,
    /// Step 8: this change review is already closed and cannot be acted on again.
    ReviewClosed,
}
