//! Which build this is (#54): the release's version, or a nightly's own,
//! and the commit it was built from, as the build was told them. CI sets
//! `CYBERAPI_VERSION` for a nightly and `CYBERAPI_COMMIT` for every build
//! (`.github/workflows/package.yml`, the Dockerfile); a local build has
//! neither, and is the version in Cargo.toml.

/// `0.2.1`, or a nightly's `0.2.2-nightly.20261024.137a858`: a
/// pre-release of the version after the last, so that the release it leads
/// to is newer and the one before it is not (`update::is_newer`).
pub const VERSION: &str = match option_env!("CYBERAPI_VERSION") {
    Some(version) if !version.is_empty() => version,
    _ => env!("CARGO_PKG_VERSION"),
};

/// The version of the shape a project's content is kept in (requests,
/// folders, variables, what a project syncs). It goes up by one with each
/// change to that shape (`docs/batch4-design.md` §2.1), whatever the app's
/// version, so a nightly is told apart from the release before it. A
/// client that has an older one reads a server's projects but may not
/// change them: it would drop what it cannot read. Clients that do not say
/// which they have (0.2.1 and before) have the first.
///
/// 2: an API's own sending settings (#71, `HttpRequest.settings`).
/// 3: an API signs in as one of several kinds (#66, `HttpRequest.auth`,
///    kept as `authentication`; the old Basic list is read, not written).
/// 4: what folders and projects set for their APIs (#66, `Folder.settings`,
///    `ProjectConfig.settings`).
/// 5: named environments and the variables in them (#61,
///    `ProjectConfig.environments`, `Variable.environment`).
/// 6: what an API's answers are checked against (A1,
///    `HttpRequest.assertions`).
/// 7: an API, folder or project signs in with Digest (C2, `Auth::Digest`).
/// 8: what a run takes from an API's answers (A2,
///    `HttpRequest.extractions`).
/// 9: what APIs and folders are for, and an API's examples (F3,
///    `HttpRequest.description` / `examples`, `FolderSettings.description`).
/// 10: an API, folder or project signs in with OAuth 2.0 (C4,
///    `Auth::OAuth2`).
/// 11: an API is a WebSocket connection (E1, `HttpMethod::WebSocket`).
/// 12: OAuth 2.0 asks for an audience and a resource (C4, `OAuth2::audience`
///    / `resource`).
/// 13: a project's secret variables (D3, `ProjectSettings::secret_variables`).
/// 14: OAuth 2.0's authorization code (C4, `OAuth2::authorization_url` /
///    `redirect_port`, `Grant::AuthorizationCode`).
/// 15: the address a project syncs from (B7, `ProjectSettings::source`).
/// 16: environments marked as production (D6,
///    `ProjectSettings::protected_environments`).
/// 17: folders' and APIs' own variables (D5, `FolderSettings::variables`,
///    `HttpRequest::variables`).
/// 18: schema assertions (A6, `assertions::Subject::Schema`, `Op::Conforms`,
///    `Assertion::imported`).
/// 19: parameter descriptions (F10, `KvParam::description`).
/// 20: a folder's import source (B9, `FolderSettings::source`).
/// 21: a request body's JSON Schema (F11, `HttpRequest::request_schema`).
/// 22: a snapshot assertion (A11, `assertions::Subject::Snapshot`): the
/// answer matches one of the API's examples, ignoring listed JSONPaths.
/// 23: the type, required flag, format and enum of a query, header or path
/// parameter (`KvParam::schema_type`, `required`, `format`, `schema_enum`).
/// 24: a project can publish its online documentation
/// (`ProjectSettings::public_docs`).
/// 25: AWS SigV4 authentication (C4, `Auth::AwsSigV4`).
/// 26: JWT Bearer authentication and OAuth 2.0 Implicit grant (R6, `Auth::JwtBearer`, `Grant::Implicit`).
/// 27: per-environment palette colors (R4, `ProjectSettings::environment_colors`).
/// 28: pre-request and post-response scripts (A5, `HttpRequest`, `FolderSettings`, `ProjectSettings`).
/// 29: project and folder shared scripts (A13, `ProjectSettings`, `FolderSettings`).
/// 30: server-side scheduled source auto-sync intervals (`ImportSource::auto_sync_minutes`, `FolderSettings::source_auto_sync_minutes`).
/// 31: opt-in setting restricting synced item deletion to managers (#103, `ProjectSettings::restrict_delete_to_managers`).
/// 32: OAuth 2.0 Device Authorization Grant and `private_key_jwt` client authentication (R6, `Grant::DeviceCode`, `ClientAuth::PrivateKeyJwt`).
/// 33: custom host mappings (`ProjectSettings::host_mappings`).
/// 34: API lifecycle status and custom tags (`HttpRequest.status`, `HttpRequest.tags`).
/// 35: saved run plans with custom step ordering and skip conditions (`ProjectSettings::run_plans`).
/// 36: project-level shared JSON Schema components (`ProjectSettings::schemas`).
/// 37: lightweight change reviews for server projects (`ProjectSettings::require_review_for_editors`).
pub const MODEL: u32 = 37;

/// The commit's short hash, when the build was told it.
pub const COMMIT: Option<&str> = match option_env!("CYBERAPI_COMMIT") {
    Some(commit) if !commit.is_empty() => Some(commit),
    _ => None,
};

/// The UTC timestamp when this binary was compiled (`YYYY-MM-DD HH:MM:SS UTC`).
pub const BUILD_TIME: Option<&str> = match option_env!("CYBERAPI_BUILD_TIME") {
    Some(time) if !time.is_empty() => Some(time),
    _ => None,
};

/// The version with its commit, `0.2.1 (abc1234)`, for `--version`, the
/// logs and the about page; a nightly's version names it already.
pub fn describe() -> String {
    described(VERSION, COMMIT)
}

fn described(version: &str, commit: Option<&str>) -> String {
    match commit {
        Some(commit) if !version.contains(commit) => format!("{version} ({commit})"),
        _ => version.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_commit_is_said_once() {
        assert_eq!(described("0.2.1", Some("abc1234")), "0.2.1 (abc1234)");
        assert_eq!(described("0.2.1", None), "0.2.1");
        assert_eq!(
            described("0.2.2-nightly.20261024.137a858", Some("137a858")),
            "0.2.2-nightly.20261024.137a858"
        );
    }

    #[test]
    fn build_metadata_constants_are_populated() {
        assert!(!VERSION.is_empty());
        assert_eq!(MODEL, 37);
        assert!(BUILD_TIME.is_some_and(|time| time.ends_with("UTC")));
    }

    #[cfg(feature = "full")]
    #[test]
    fn a_nightly_is_newer_than_the_release_before_it_and_older_than_the_next() {
        let nightly = "0.2.2-nightly.20261024.137a858";
        assert!(crate::update::is_newer(nightly, "0.2.1"));
        assert!(!crate::update::is_newer("0.2.1", nightly));
        assert!(crate::update::is_newer("0.2.2", nightly));
    }
}
