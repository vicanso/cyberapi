//! Which language the interface speaks (F15.2).
//!
//! rust-i18n keeps one current locale for the whole process, and
//! gpui-component reads the same one, so setting it here translates the
//! components' own strings (dialog buttons, input menus) along with ours. The
//! components spell Simplified Chinese `zh-CN`, so this app does too.

use cyberapi_core::access::{CollectionRole, TeamRole};
use cyberapi_core::import::ImportError;
use cyberapi_service::backup::BackupFailure;
use cyberapi_store::{Refusal, StoreError};
use rust_i18n::t;

/// The languages this build has strings for. English is the fallback.
pub const LOCALES: [&str; 2] = ["en", "zh-CN"];

/// The locale to use: the reader's choice when this build has it, the
/// system's language otherwise, English last.
pub fn resolve(preferred: Option<&str>) -> &'static str {
    preferred
        .and_then(supported)
        .or_else(|| sys_locale::get_locale().as_deref().and_then(supported))
        .unwrap_or("en")
}

/// A BCP 47 tag (`zh-Hans-CN`, `en-US`, `zh_CN`) as one of [`LOCALES`].
fn supported(tag: &str) -> Option<&'static str> {
    let tag = tag.trim().to_ascii_lowercase().replace('_', "-");
    let [english, chinese] = LOCALES;
    let language = tag.split('-').next().unwrap_or_default();
    match language {
        "zh" => Some(chinese),
        "en" => Some(english),
        _ => None,
    }
}

pub fn apply(preferred: Option<&str>) {
    rust_i18n::set_locale(resolve(preferred));
}

/// What to tell the reader about a store error.
pub fn store_error(error: &StoreError) -> String {
    use cyberapi_store::Entity;
    match error {
        StoreError::NotFound { what, .. } => match what {
            Entity::Collection => t!("errors.collection_not_found").into(),
            Entity::Folder | Entity::Api | Entity::Item => t!("errors.item_not_found").into(),
            Entity::Variable => t!("errors.variable_not_found").into(),
            Entity::Environment => t!("errors.environment_not_found").into(),
            Entity::Team => t!("errors.team_not_found").into(),
            Entity::Account => t!("errors.account_not_found").into(),
            Entity::Invite => t!("errors.invite_not_found").into(),
            Entity::McpToken => t!("errors.mcp_token_not_found").into(),
            Entity::Response => t!("errors.response_not_found").into(),
            Entity::RunRecord => t!("errors.run_record_not_found").into(),
            Entity::Monitor => t!("errors.monitor_not_found").into(),
            Entity::RunPlan => t!("errors.run_plan_not_found").into(),
            Entity::NotificationChannel => t!("errors.channel_not_found").into(),
            Entity::Comment => t!("errors.comment_not_found").into(),
            Entity::Review => t!("errors.review_not_found").into(),
            Entity::Session => t!("errors.session_not_found").into(),
        },
        StoreError::Refused { reason } => match reason {
            Refusal::AdminOnly => t!("errors.refused_admin_only").into(),
            Refusal::TeamRole { needed } => t!("errors.refused_team_role", role = team_role(*needed)).into(),
            Refusal::PersonalSpace => t!("errors.refused_personal_space").into(),
            Refusal::LastOwner => t!("errors.refused_last_owner").into(),
            Refusal::TeamHasProjects => t!("errors.refused_team_has_projects").into(),
            Refusal::NameTaken => t!("errors.refused_name_taken").into(),
            Refusal::BadAccountName => t!("errors.refused_bad_account_name").into(),
            Refusal::PasswordTooShort => t!("errors.refused_password_too_short").into(),
            Refusal::WrongPassword => t!("errors.refused_wrong_password").into(),
            Refusal::DemoAccount => t!("errors.refused_demo_account").into(),
            Refusal::NotYourself => t!("errors.refused_not_yourself").into(),
            Refusal::InviteGone => t!("errors.refused_invite_gone").into(),
            Refusal::BadTokenName => t!("errors.refused_bad_token_name").into(),
            Refusal::TokenNameTaken => t!("errors.refused_token_name_taken").into(),
            Refusal::BadTokenDays => t!("errors.refused_bad_token_days").into(),
            Refusal::ClientTooOld => t!("errors.refused_client_too_old").into(),
            Refusal::EnvironmentNameTaken => t!("errors.refused_environment_name_taken").into(),
            Refusal::InvalidCron => t!("errors.refused_invalid_cron").into(),
            Refusal::MonitorIntervalTooShort { min_secs } => {
                t!("errors.refused_monitor_interval_too_short", seconds = min_secs).into()
            }
            Refusal::MonitorKeyUnconfigured => t!("errors.refused_monitor_key_unconfigured").into(),
            Refusal::MonitorBusy => t!("errors.refused_monitor_busy").into(),
            Refusal::BadChannelUrl => t!("errors.refused_bad_channel_url").into(),
            Refusal::CommentEmpty => t!("errors.refused_comment_empty").into(),
            Refusal::CommentTooLong => t!(
                "errors.refused_comment_too_long",
                max = cyberapi_core::comments::MAX_COMMENT_CHARS
            )
            .into(),
            Refusal::CannotRevokeCurrentSession => t!("errors.refused_cannot_revoke_current_session").into(),
            Refusal::ReviewRequired => t!("errors.refused_review_required").into(),
            Refusal::ReviewConflict => t!("errors.refused_review_conflict").into(),
            Refusal::ReviewClosed => t!("errors.refused_review_closed").into(),
        },
        StoreError::Forbidden { needed } => match needed {
            CollectionRole::Manager => t!("errors.forbidden_manager").into(),
            _ => t!("errors.forbidden").into(),
        },
        StoreError::NameRequired => t!("errors.name_required").into(),
        StoreError::Stale { .. } => t!("errors.stale").into(),
        StoreError::IdTaken { .. } => t!("errors.id_taken").into(),
        StoreError::Tree { source } => t!("errors.tree", reason = source.to_string()).into(),
        StoreError::Backend { message } => t!("errors.backend", message = message).into(),
    }
}

pub fn team_role(role: TeamRole) -> String {
    match role {
        TeamRole::Owner => t!("roles.owner"),
        TeamRole::Admin => t!("roles.admin"),
        TeamRole::Member => t!("roles.member"),
    }
    .into()
}

pub fn collection_role(role: CollectionRole) -> String {
    match role {
        CollectionRole::Viewer => t!("roles.viewer"),
        CollectionRole::Editor => t!("roles.editor"),
        CollectionRole::Manager => t!("roles.manager"),
    }
    .into()
}

/// What to tell the reader about a backup or restore that failed.
pub fn backup_error(failure: &BackupFailure) -> String {
    match failure {
        BackupFailure::Store { source } => store_error(source),
        BackupFailure::NotABackup { message } => t!("backup.not_a_backup", reason = message).into(),
        BackupFailure::Write { message } => message.clone(),
    }
}

/// `count` of something, as the locale says one (`{key}_one`) or more
/// (`{key}_other`, given `count`): "1 API", "3 APIs".
pub fn counted(key: &str, count: usize) -> String {
    counted_in(&rust_i18n::locale(), key, count)
}

/// Formats `at` relative to `now` using `[time]` locale strings.
pub fn relative_time(at: cyberapi_core::Timestamp, now: cyberapi_core::Timestamp) -> String {
    use cyberapi_core::format::{Ago, ago};
    match ago(at, now) {
        Ago::JustNow => t!("time.just_now").to_string(),
        Ago::Minutes(n) => t!("time.minutes_ago", n = n).to_string(),
        Ago::Hours(n) => t!("time.hours_ago", n = n).to_string(),
        Ago::Days(n) => t!("time.days_ago", n = n).to_string(),
        Ago::On(date) => date,
    }
}

fn counted_in(locale: &str, key: &str, count: usize) -> String {
    let key = format!("{key}_{}", if count == 1 { "one" } else { "other" });
    t!(key.as_str(), locale = locale, count = count).into()
}

/// The import toast (#90). `import.done` has no final stop; one is added
/// after the optional "updated" and "left as they were" clauses, so a
/// clause never follows a period.
pub fn imported_notice(apis: usize, folders: usize, again: Option<(usize, usize)>) -> String {
    imported_notice_in(&rust_i18n::locale(), apis, folders, again)
}

fn imported_notice_in(locale: &str, apis: usize, folders: usize, again: Option<(usize, usize)>) -> String {
    let mut text = t!(
        "import.done",
        locale = locale,
        apis = counted_in(locale, "workspace.api", apis),
        folders = counted_in(locale, "import.folder", folders)
    )
    .to_string();
    if let Some((updated, left)) = again {
        if updated > 0 {
            text += &t!(
                "import.done_updated",
                locale = locale,
                apis = counted_in(locale, "workspace.api", updated)
            );
        }
        if left > 0 {
            text += &t!(
                "import.done_left",
                locale = locale,
                apis = counted_in(locale, "workspace.api", left)
            );
        }
    }
    text += &t!("import.done_stop", locale = locale);
    text
}

/// What to tell the reader about a template error, with actionable hints.
pub fn template_error(error: &cyberapi_core::template::TemplateError) -> String {
    use cyberapi_core::template::TemplateError;
    match error {
        TemplateError::EnvUnset { name } => t!("editor.env_unset", name = name).into(),
        TemplateError::OpUnset { reference } => t!("editor.op_unset", reference = reference).into(),
        TemplateError::OpUnread { reference, message } => {
            t!("editor.op_unread", reference = reference, reason = message).into()
        }
        other => other.to_string(),
    }
}

/// What to tell the reader when preparing or sending a request fails.
pub fn send_failure(failure: &cyberapi_service::SendFailure) -> String {
    use cyberapi_core::send::PrepareError;
    use cyberapi_service::SendFailure;
    match failure {
        SendFailure::Prepare {
            source: PrepareError::Template { source },
        } => template_error(source),
        SendFailure::Prepare {
            source: PrepareError::Environment { name, within },
        } => match within {
            Some(within) => t!("editor.environment_missing_in", name = name, within = within).into(),
            None => t!("editor.environment_missing", name = name).into(),
        },
        SendFailure::Prepare {
            source: PrepareError::GraphQlVariables { message },
        } => t!("editor.graphql_variables_broken", reason = message).into(),
        SendFailure::Prepare {
            source: PrepareError::HostMapping { host, address },
        } => t!("editor.host_mapping_invalid", host = host, address = address).into(),
        other => other.to_string(),
    }
}

/// Why a text cannot be imported (F10.2), after "Cannot import:". The JSON
/// reader's own words stay as they are, where they say where it went wrong.
pub fn import_error(error: &ImportError) -> String {
    match error {
        ImportError::Unreadable { message } => t!("import.not_curl_or_json", why = message).into(),
        ImportError::NoUrl => t!("import.no_url").into(),
        ImportError::Empty => t!("import.empty").into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_map_to_the_locales_this_build_has() {
        assert_eq!(supported("zh-Hans-CN"), Some("zh-CN"));
        assert_eq!(supported("zh_TW"), Some("zh-CN"));
        assert_eq!(supported("en-GB"), Some("en"));
        // Ukrainian was dropped; a reader who chose it follows the system.
        assert_eq!(supported("uk-UA"), None);
        assert_eq!(supported("de-DE"), None);
        assert_eq!(resolve(Some("zh-CN")), "zh-CN");
    }

    /// Every dotted key of a locale file.
    fn keys(source: &str) -> std::collections::BTreeSet<String> {
        fn walk(table: &toml::Table, prefix: &str, keys: &mut std::collections::BTreeSet<String>) {
            for (key, value) in table {
                let path = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                match value {
                    toml::Value::Table(inner) => walk(inner, &path, keys),
                    _ => {
                        keys.insert(path);
                    }
                }
            }
        }
        let table: toml::Table = source.parse().expect("a locale file is TOML");
        let mut found = std::collections::BTreeSet::new();
        walk(&table, "", &mut found);
        found
    }

    #[test]
    fn every_locale_has_every_key() {
        // A missing key silently falls back to English; this makes it loud.
        let english = keys(include_str!("../locales/en.toml"));
        let chinese = keys(include_str!("../locales/zh-CN.toml"));
        let missing: Vec<_> = english.symmetric_difference(&chinese).collect();
        assert!(missing.is_empty(), "keys in en or zh-CN only: {missing:?}");
        assert_ne!(
            t!("dashboard.title", locale = "zh-CN"),
            t!("dashboard.title", locale = "en")
        );
    }

    #[test]
    fn a_counted_thing_says_one_and_more() {
        // `counted` takes `_one` for 1 and `_other` for the rest: a key
        // with one form only would show its own name.
        let english = keys(include_str!("../locales/en.toml"));
        let lone: Vec<_> = english
            .iter()
            .filter_map(|key| {
                let (base, other) = if let Some(base) = key.strip_suffix("_one") {
                    (base, "_other")
                } else {
                    (key.strip_suffix("_other")?, "_one")
                };
                (!english.contains(&format!("{base}{other}"))).then_some(key)
            })
            .collect();
        assert!(lone.is_empty(), "a form without its pair: {lone:?}");
        assert_eq!(t!("workspace.api_one", locale = "en"), "1 API");
        assert_eq!(t!("workspace.api_other", locale = "en", count = 3), "3 APIs");
    }

    /// #90: the import toast has one stop, after the optional clauses.
    #[test]
    fn an_import_notice_stops_once() {
        assert_eq!(
            super::imported_notice_in("en", 1, 0, Some((0, 2))),
            "Imported 1 API and 0 folders; left 2 APIs it had as they were."
        );
        assert_eq!(
            super::imported_notice_in("en", 2, 1, Some((1, 3))),
            "Imported 2 APIs and 1 folder; updated 1 API it had; left 3 APIs it had as they were."
        );
        assert_eq!(
            super::imported_notice_in("en", 1, 2, None),
            "Imported 1 API and 2 folders."
        );
        assert_eq!(
            super::imported_notice_in("zh-CN", 1, 0, Some((0, 2))),
            "已导入 1 个接口、0 个目录；已有的 2 个接口没有改动。"
        );
        assert_eq!(
            super::imported_notice_in("zh-CN", 1, 2, None),
            "已导入 1 个接口、2 个目录。"
        );
    }

    #[test]
    fn forbidden_manager_store_error_is_distinct() {
        let mgr = super::store_error(&StoreError::Forbidden {
            needed: CollectionRole::Manager,
        });
        let edt = super::store_error(&StoreError::Forbidden {
            needed: CollectionRole::Editor,
        });
        assert_ne!(mgr, edt);
        assert!(!mgr.trim().is_empty());
    }

    #[test]
    fn op_template_errors_map_to_actionable_localized_hints() {
        use cyberapi_core::template::TemplateError;
        let unset = TemplateError::OpUnset {
            reference: "op://Vault/Item/key".into(),
        };
        let unread = TemplateError::OpUnread {
            reference: "op://Vault/Item/key".into(),
            message: "not signed in".into(),
        };
        for locale in super::LOCALES {
            rust_i18n::set_locale(locale);
            let u = super::template_error(&unset);
            let r = super::template_error(&unread);
            assert!(u.contains("op://Vault/Item/key"), "{locale}: {u}");
            assert!(
                r.contains("op://Vault/Item/key") && r.contains("not signed in"),
                "{locale}: {r}"
            );
        }
        rust_i18n::set_locale("en");
    }
}
