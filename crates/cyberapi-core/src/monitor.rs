//! G7: scheduled monitors for server projects, monitor credentials, 5-field
//! UTC cron scheduling, and notification channels (shared with R16a).
//!
//! Pure domain types and rules with no IO or wall clock so desktop, browser,
//! and bridge share identical validation, cron computation, secret-variable
//! discovery, and alert payload formatting.

use crate::auth::Auth;
use crate::model::{ApiSetting, Variable, VariableCategory};
use crate::oauth::Grant;
use crate::response::format_duration;
use crate::run_record::{RunRecord, StepStatus, step_failure_lines};
use crate::tree::TreeData;
use crate::{CollectionId, EnvironmentId, ItemId, Timestamp, VariableId, environments, inherit, run, secrets, send};
use jiff::civil::{Date, DateTime, Weekday};
use jiff::tz::Offset;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::Duration;

/// Default minimum allowed interval between scheduled monitor runs (5 minutes).
pub const DEFAULT_MIN_INTERVAL_SECS: u64 = 300;

/// Default maximum number of run records retained per scheduled monitor.
pub const DEFAULT_MONITOR_RUN_LIMIT: usize = 50;

const CRON_MAX_DAYS_SCAN: u32 = 366 * 4 + 2;
const INTERVAL_SIMULATE_RUNS: usize = 48;

/// Health outcome of a scheduled monitor's latest execution.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MonitorHealth {
    Passing,
    Failing,
}

/// State transition that triggers monitor notifications (`G7`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AlertTransition {
    Failing,
    Recovered,
}

/// Decides whether a monitor's status change should trigger a notification.
pub fn should_notify(previous: Option<MonitorHealth>, current: MonitorHealth) -> Option<AlertTransition> {
    match (previous, current) {
        (None | Some(MonitorHealth::Passing), MonitorHealth::Failing) => Some(AlertTransition::Failing),
        (Some(MonitorHealth::Failing), MonitorHealth::Passing) => Some(AlertTransition::Recovered),
        _ => None,
    }
}

/// Delivery preset for a project notification channel (no email by design).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ChannelKind {
    #[default]
    Webhook,
    Feishu,
    DingTalk,
    WeCom,
    Slack,
}

impl ChannelKind {
    pub const ALL: [Self; 5] = [Self::Webhook, Self::Feishu, Self::DingTalk, Self::WeCom, Self::Slack];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Webhook => "webhook",
            Self::Feishu => "feishu",
            Self::DingTalk => "dingTalk",
            Self::WeCom => "weCom",
            Self::Slack => "slack",
        }
    }
}

/// Project-scoped webhook notification destination shared by G7 and R16a.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NotificationChannel {
    pub id: String,
    pub collection: CollectionId,
    pub name: String,
    pub kind: ChannelKind,
    pub url: String,
    pub on_monitor: bool,
    pub on_project_change: bool,
    pub enabled: bool,
    pub created_at: Timestamp,
}

/// Fields submitted when creating or editing a [`NotificationChannel`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ChannelInput {
    pub name: String,
    pub kind: ChannelKind,
    pub url: String,
    pub on_monitor: bool,
    pub on_project_change: bool,
    pub enabled: bool,
}

/// Validates a notification channel webhook URL (`http://` or `https://` with a host).
pub fn valid_channel_url(raw: &str) -> bool {
    url::Url::parse(raw.trim())
        .ok()
        .is_some_and(|parsed| matches!(parsed.scheme(), "http" | "https") && parsed.host_str().is_some())
}

/// Masks a webhook URL's path, query, and credentials for Viewers.
pub fn redact_channel_url(url: &str) -> String {
    let Ok(parsed) = url::Url::parse(url.trim()) else {
        return secrets::MASK.to_string();
    };
    let Some(host) = parsed.host_str() else {
        return secrets::MASK.to_string();
    };
    let host_port = match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    };
    format!("{}://{}/{}", parsed.scheme(), host_port, secrets::MASK)
}

/// Server-only scheduled monitor definition. Never contains plaintext secret values.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Monitor {
    pub id: String,
    pub collection: CollectionId,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<ItemId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment: Option<EnvironmentId>,
    pub cron: String,
    pub delay_ms: u32,
    pub retries: u32,
    pub bail: bool,
    pub channel_ids: Vec<String>,
    pub configured_secrets: Vec<VariableId>,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_run_at: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<Timestamp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_status: Option<MonitorHealth>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_run_id: Option<String>,
    pub created_at: Timestamp,
}

/// Fields submitted when creating or updating a [`Monitor`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MonitorInput {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<ItemId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment: Option<EnvironmentId>,
    pub cron: String,
    pub delay_ms: u32,
    pub retries: u32,
    pub bail: bool,
    pub channel_ids: Vec<String>,
    pub enabled: bool,
    #[serde(default)]
    pub set_credentials: BTreeMap<VariableId, String>,
    #[serde(default)]
    pub clear_credentials: Vec<VariableId>,
}

/// Full server response when opening the project's Monitors dialog.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct MonitorsSnapshot {
    pub credentials_enabled: bool,
    pub min_interval_secs: u64,
    pub keep_runs: u32,
    pub monitors: Vec<Monitor>,
    pub channels: Vec<NotificationChannel>,
}

/// Parsed 5-field UTC cron schedule with POSIX DOM/DOW matching.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CronSchedule {
    minutes: u64,
    hours: u32,
    dom: u32,
    months: u16,
    dow: u8,
    dom_wild: bool,
    dow_wild: bool,
}

impl CronSchedule {
    /// Parses a standard 5-field UTC cron expression or preset macro
    /// (`@hourly`, `@daily`, `@midnight`, `@weekly`, `@monthly`).
    pub fn parse(expr: &str) -> Result<Self, String> {
        let trimmed = expr.trim();
        let expanded = match trimmed.to_ascii_lowercase().as_str() {
            "@hourly" => "0 * * * *",
            "@daily" | "@midnight" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            _ => trimmed,
        };
        let fields: Vec<&str> = expanded.split_whitespace().collect();
        if fields.len() != 5 {
            return Err("cron expression must have 5 fields (minute hour day month weekday)".into());
        }
        let minutes = parse_field(fields[0], 0, 59, false)?.0;
        let hours = parse_field(fields[1], 0, 23, false)?.0 as u32;
        let (dom_mask, dom_wild) = parse_field(fields[2], 1, 31, false)?;
        let months = parse_field(fields[3], 1, 12, false)?.0 as u16;
        let (dow_raw, dow_wild) = parse_field(fields[4], 0, 7, true)?;
        let mut dow = (dow_raw & 0x7f) as u8;
        if (dow_raw & (1 << 7)) != 0 {
            dow |= 1 << 0;
        }
        Ok(Self {
            minutes,
            hours,
            dom: dom_mask as u32,
            months,
            dow,
            dom_wild,
            dow_wild,
        })
    }

    fn matches_day(&self, date: Date) -> bool {
        let dom_match = (self.dom & (1u32 << date.day())) != 0;
        let dow_bit = weekday_index(date.weekday());
        let dow_match = (self.dow & (1u8 << dow_bit)) != 0;
        if !self.dom_wild && !self.dow_wild {
            dom_match || dow_match
        } else {
            dom_match && dow_match
        }
    }

    /// Computes the next UTC instant strictly after `after`.
    pub fn next_after(&self, after: Timestamp) -> Option<Timestamp> {
        let start_secs = after.as_second().div_euclid(60).checked_add(1)?.checked_mul(60)?;
        let start_dt = Timestamp::from_unix(start_secs).in_offset(Offset::UTC);
        let mut date = start_dt.date();
        let mut min_hour = start_dt.hour();
        let mut min_minute = start_dt.minute();

        for _ in 0..CRON_MAX_DAYS_SCAN {
            if (self.months & (1u16 << date.month())) == 0 {
                date = first_of_next_month(date)?;
                min_hour = 0;
                min_minute = 0;
                continue;
            }
            if !self.matches_day(date) {
                date = date.tomorrow().ok()?;
                min_hour = 0;
                min_minute = 0;
                continue;
            }
            for hour in min_hour..=23 {
                if (self.hours & (1u32 << hour)) == 0 {
                    continue;
                }
                let start_m = if hour == min_hour { min_minute } else { 0 };
                for minute in start_m..=59 {
                    if (self.minutes & (1u64 << minute)) != 0 {
                        let dt = DateTime::new(date.year(), date.month(), date.day(), hour, minute, 0, 0).ok()?;
                        let instant = Offset::UTC.to_timestamp(dt).ok()?;
                        return Some(Timestamp::from_utc(instant));
                    }
                }
            }
            date = date.tomorrow().ok()?;
            min_hour = 0;
            min_minute = 0;
        }
        None
    }

    /// Finds the minimum interval in seconds between consecutive firings.
    pub fn min_gap_seconds(&self, anchor: Timestamp) -> Option<u64> {
        let mut best: Option<u64> = None;
        let mut prev_slot: Option<u64> = None;
        for hour in 0..24u64 {
            if (self.hours & (1u32 << hour)) == 0 {
                continue;
            }
            for minute in 0..60u64 {
                if (self.minutes & (1u64 << minute)) == 0 {
                    continue;
                }
                let slot = (hour * 60 + minute) * 60;
                if let Some(prev) = prev_slot {
                    let gap = slot - prev;
                    best = Some(best.map_or(gap, |cur| cur.min(gap)));
                }
                prev_slot = Some(slot);
            }
        }
        let mut cursor = anchor;
        let mut prev_ts: Option<i64> = None;
        for _ in 0..INTERVAL_SIMULATE_RUNS {
            let Some(next) = self.next_after(cursor) else {
                break;
            };
            let secs = next.as_second();
            if let Some(prev) = prev_ts {
                let gap = u64::try_from(secs - prev).unwrap_or(u64::MAX);
                best = Some(best.map_or(gap, |cur| cur.min(gap)));
            }
            prev_ts = Some(secs);
            cursor = next;
        }
        best
    }

    /// Returns `true` when this schedule fires more frequently than `min_secs`.
    pub fn violates_min_interval(&self, min_secs: u64, anchor: Timestamp) -> bool {
        min_secs > 0 && self.min_gap_seconds(anchor).is_some_and(|gap| gap < min_secs)
    }
}

fn parse_field(field: &str, min: u32, max: u32, is_dow: bool) -> Result<(u64, bool), String> {
    let trimmed = field.trim();
    if trimmed.is_empty() {
        return Err("empty cron field".into());
    }
    let wild = trimmed == "*";
    let mut mask = 0u64;
    for part in trimmed.split(',') {
        mask |= parse_part(part.trim(), min, max, is_dow)?;
    }
    if mask == 0 {
        return Err(format!("cron field `{field}` matches no values"));
    }
    Ok((mask, wild))
}

fn parse_part(part: &str, min: u32, max: u32, is_dow: bool) -> Result<u64, String> {
    if part.is_empty() {
        return Err("empty list item in cron field".into());
    }
    let (range_str, step) = match part.split_once('/') {
        Some((left, step_str)) => {
            let step: u32 = step_str
                .parse()
                .map_err(|_| format!("invalid cron step `{step_str}`"))?;
            if step == 0 {
                return Err("cron step must be at least 1".into());
            }
            (left, step)
        }
        None => (part, 1),
    };
    let (start, end) = if range_str == "*" {
        (min, max)
    } else if let Some((a, b)) = range_str.split_once('-') {
        let lo = parse_num(a, min, max, is_dow)?;
        let hi = parse_num(b, min, max, is_dow)?;
        if lo > hi {
            return Err(format!("cron range `{range_str}` is reversed"));
        }
        (lo, hi)
    } else {
        let val = parse_num(range_str, min, max, is_dow)?;
        if part.contains('/') { (val, max) } else { (val, val) }
    };
    let mut mask = 0u64;
    let mut v = start;
    while v <= end {
        mask |= 1u64 << v;
        v += step;
    }
    Ok(mask)
}

fn parse_num(raw: &str, min: u32, max: u32, is_dow: bool) -> Result<u32, String> {
    let num: u32 = raw.trim().parse().map_err(|_| format!("invalid cron number `{raw}`"))?;
    let limit_max = if is_dow { 7 } else { max };
    if num < min || num > limit_max {
        return Err(format!("cron value `{num}` out of range {min}..={limit_max}"));
    }
    Ok(num)
}

fn weekday_index(weekday: Weekday) -> u8 {
    match weekday {
        Weekday::Sunday => 0,
        Weekday::Monday => 1,
        Weekday::Tuesday => 2,
        Weekday::Wednesday => 3,
        Weekday::Thursday => 4,
        Weekday::Friday => 5,
        Weekday::Saturday => 6,
    }
}

fn first_of_next_month(date: Date) -> Option<Date> {
    let (year, month) = if date.month() == 12 {
        (date.year().checked_add(1)?, 1)
    } else {
        (date.year(), date.month() + 1)
    };
    Date::new(year, month, 1).ok()
}

/// Discovers every enabled secret variable referenced (directly or via global
/// headers) by APIs inside `folder` (or the whole project when `folder` is `None`)
/// under `environment`. Used to populate the Monitor Credentials form.
pub fn secret_variables_used(
    tree_data: &TreeData,
    variables: &[Variable],
    secret_ids: &[VariableId],
    folder: Option<&ItemId>,
    environment: Option<&EnvironmentId>,
) -> Vec<Variable> {
    let planned = run::plan(tree_data, folder);
    secret_variables_used_for_apis(tree_data, variables, secret_ids, &planned, environment)
}

/// Discovers every enabled secret variable referenced by an explicit list of API
/// IDs (such as a saved [`crate::run_plan::RunPlan`]) under `environment`.
pub fn secret_variables_used_for_apis(
    tree_data: &TreeData,
    variables: &[Variable],
    secret_ids: &[VariableId],
    api_ids: &[ItemId],
    environment: Option<&EnvironmentId>,
) -> Vec<Variable> {
    if secret_ids.is_empty() {
        return Vec::new();
    }
    let effective = environments::effective(variables, environment);
    let mut refs: Vec<(String, bool)> = Vec::new();
    for api_id in api_ids {
        let Some(api) = tree_data.apis.iter().find(|api| api.id == *api_id) else {
            continue;
        };
        let inherited = inherit::inherited(tree_data, &api.id);
        for (name, env_only) in send::referenced_variables(&api.request, &effective, &inherited) {
            if let Some(existing) = refs.iter_mut().find(|(seen, _)| seen == &name) {
                if !env_only {
                    existing.1 = false;
                }
            } else {
                refs.push((name, env_only));
            }
        }
    }
    let mut used: Vec<Variable> = effective
        .into_iter()
        .filter(|var| {
            var.enabled
                && secret_ids.contains(&var.id)
                && (var.category == VariableCategory::GlobalRequestHeader
                    || refs.iter().any(|(name, env_only)| {
                        var.name == *name && (!env_only || var.category == VariableCategory::Environment)
                    }))
        })
        .collect();
    used.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id)));
    used
}

/// Returns an explanatory skip reason when `api` authenticates with an OAuth
/// grant that requires interactive user sign-in (`AuthorizationCode`, `Implicit`,
/// or `DeviceCode`).
pub fn browser_oauth_skip_reason(tree_data: &TreeData, api: &ApiSetting) -> Option<&'static str> {
    let inherited = inherit::inherited(tree_data, &api.id);
    let Auth::OAuth2(oauth) = inherited.auth(&api.request.auth) else {
        return None;
    };
    match oauth.grant {
        Grant::AuthorizationCode => Some("OAuth 2.0 authorization code + PKCE requires a browser"),
        Grant::Implicit => Some("OAuth 2.0 implicit grant requires a browser"),
        Grant::DeviceCode => Some("OAuth 2.0 device authorization requires an interactive sign-in"),
        Grant::ClientCredentials | Grant::Password => None,
    }
}

/// Inputs for formatting a monitor state-change notification payload.
pub struct MonitorAlert<'a> {
    pub transition: AlertTransition,
    pub project_id: &'a CollectionId,
    pub project_name: &'a str,
    pub monitor_id: &'a str,
    pub monitor_name: &'a str,
    pub target_name: &'a str,
    pub environment_name: &'a str,
    pub record: &'a RunRecord,
    pub result_url: Option<&'a str>,
}

/// Formats `alert` for one notification channel preset. Failure actuals in
/// `alert.record` must already be secret-masked and truncated to 1 KB.
pub fn format_monitor_alert(alert: &MonitorAlert<'_>, kind: ChannelKind) -> Value {
    let status_label = match alert.transition {
        AlertTransition::Failing => "Failing",
        AlertTransition::Recovered => "Recovered",
    };
    let env_label = if alert.environment_name.trim().is_empty() {
        "No environment"
    } else {
        alert.environment_name.trim()
    };
    let duration = format_duration(Duration::from_millis(alert.record.duration_ms));
    let failed_steps: Vec<Value> = alert
        .record
        .steps
        .iter()
        .filter(|step| step.outcome == StepStatus::Failed)
        .map(|step| {
            let title = if step.folders.is_empty() {
                step.name.clone()
            } else {
                format!("{}/{}", step.folders, step.name)
            };
            json!({
                "api": step.api,
                "name": title,
                "method": step.method,
                "path": step.path,
                "status": step.status,
                "failures": step_failure_lines(step),
            })
        })
        .collect();

    if kind == ChannelKind::Webhook {
        return json!({
            "event": "monitor.state_changed",
            "transition": alert.transition,
            "project": { "id": alert.project_id, "name": alert.project_name },
            "monitor": { "id": alert.monitor_id, "name": alert.monitor_name, "target": alert.target_name },
            "environment": env_label,
            "startedAt": alert.record.started_at.to_rfc3339(),
            "durationMs": alert.record.duration_ms,
            "summary": {
                "total": alert.record.total,
                "passed": alert.record.passed,
                "failed": alert.record.failed,
                "skipped": alert.record.skipped,
            },
            "failures": failed_steps,
            "url": alert.result_url,
        });
    }

    let summary = format_text_alert(alert, status_label, env_label, &duration);
    match kind {
        ChannelKind::Slack => json!({ "text": summary }),
        ChannelKind::Feishu => json!({ "msg_type": "text", "content": { "text": summary } }),
        ChannelKind::DingTalk => json!({
            "msgtype": "markdown",
            "markdown": {
                "title": format!("[CyberAPI] {} — {}", alert.monitor_name, status_label),
                "text": summary,
            }
        }),
        ChannelKind::WeCom => json!({
            "msgtype": "markdown",
            "markdown": { "content": summary }
        }),
        ChannelKind::Webhook => Value::Null,
    }
}

fn format_text_alert(alert: &MonitorAlert<'_>, status_label: &str, env_label: &str, duration: &str) -> String {
    let mut lines = vec![
        format!("[CyberAPI] Monitor {}: {}", status_label, alert.monitor_name),
        format!("Project: {} ({})", alert.project_name, alert.target_name),
        format!("Environment: {env_label}"),
        format!(
            "Result: {}/{} passed ({} failed, {} skipped) in {}",
            alert.record.passed, alert.record.total, alert.record.failed, alert.record.skipped, duration
        ),
    ];
    for step in alert
        .record
        .steps
        .iter()
        .filter(|step| step.outcome == StepStatus::Failed)
    {
        let title = if step.folders.is_empty() {
            step.name.clone()
        } else {
            format!("{}/{}", step.folders, step.name)
        };
        lines.push(format!("- {title}"));
        for detail in step_failure_lines(step) {
            lines.push(format!("  {detail}"));
        }
    }
    if let Some(url) = alert.result_url {
        lines.push(format!("Details: {url}"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{HttpMethod, HttpRequest, KvParam};
    use crate::oauth::OAuth2;
    use crate::run_record::{CheckKind, CheckRecord, RunStepRecord};
    use crate::secrets::SecretValues;

    #[test]
    fn cron_next_after_handles_presets_dom_dow_and_leap_day() {
        let every_5 = CronSchedule::parse("*/5 * * * *").expect("valid");
        let base = Timestamp::parse_lenient("2026-12-06T07:03:45Z");
        assert_eq!(
            every_5.next_after(base).map(|t| t.to_rfc3339()),
            Some("2026-12-06T07:05:00Z".into())
        );

        let hourly = CronSchedule::parse("@hourly").expect("valid");
        assert_eq!(
            hourly
                .next_after(Timestamp::parse_lenient("2026-12-06T07:00:00Z"))
                .map(|t| t.to_rfc3339()),
            Some("2026-12-06T08:00:00Z".into())
        );

        let leap = CronSchedule::parse("0 9 29 2 *").expect("leap");
        assert_eq!(
            leap.next_after(Timestamp::parse_lenient("2026-01-01T00:00:00Z"))
                .map(|t| t.to_rfc3339()),
            Some("2028-02-29T09:00:00Z".into())
        );

        // POSIX OR when both DOM and DOW are constrained (Sunday = 0 or 7, Dec 6 2026 is Sunday)
        let dom_or_dow = CronSchedule::parse("30 10 15 * 0").expect("dom/dow");
        assert_eq!(
            dom_or_dow
                .next_after(Timestamp::parse_lenient("2026-12-06T00:00:00Z"))
                .map(|t| t.to_rfc3339()),
            Some("2026-12-06T10:30:00Z".into())
        );
        assert_eq!(
            dom_or_dow
                .next_after(Timestamp::parse_lenient("2026-12-14T00:00:00Z"))
                .map(|t| t.to_rfc3339()),
            Some("2026-12-15T10:30:00Z".into())
        );
    }

    #[test]
    fn cron_rejects_short_intervals_including_intraday_rare_dates() {
        let anchor = Timestamp::parse_lenient("2026-12-06T00:00:00Z");
        assert!(
            CronSchedule::parse("* * * * *")
                .expect("ok")
                .violates_min_interval(300, anchor)
        );
        assert!(
            CronSchedule::parse("*/4 * * * *")
                .expect("ok")
                .violates_min_interval(300, anchor)
        );
        assert!(
            CronSchedule::parse("0,2 9 29 2 *")
                .expect("ok")
                .violates_min_interval(300, anchor)
        );
        assert!(
            !CronSchedule::parse("*/5 * * * *")
                .expect("ok")
                .violates_min_interval(300, anchor)
        );
        assert!(
            !CronSchedule::parse("@daily")
                .expect("ok")
                .violates_min_interval(300, anchor)
        );
        assert!(CronSchedule::parse("*/0 * * * *").is_err());
        assert!(CronSchedule::parse("5-2 * * * *").is_err());
    }

    #[test]
    fn transition_notifications_only_fire_on_state_change() {
        assert_eq!(should_notify(None, MonitorHealth::Passing), None);
        assert_eq!(
            should_notify(None, MonitorHealth::Failing),
            Some(AlertTransition::Failing)
        );
        assert_eq!(
            should_notify(Some(MonitorHealth::Passing), MonitorHealth::Failing),
            Some(AlertTransition::Failing)
        );
        assert_eq!(
            should_notify(Some(MonitorHealth::Failing), MonitorHealth::Failing),
            None
        );
        assert_eq!(
            should_notify(Some(MonitorHealth::Failing), MonitorHealth::Passing),
            Some(AlertTransition::Recovered)
        );
        assert_eq!(
            should_notify(Some(MonitorHealth::Passing), MonitorHealth::Passing),
            None
        );
    }

    #[test]
    fn secret_discovery_scopes_by_folder_and_environment() {
        let folder_a = ItemId::new("f-a");
        let folder_b = ItemId::new("f-b");
        let api_a = ApiSetting {
            id: ItemId::new("a-1"),
            collection: "p1".into(),
            name: "Get".into(),
            request: HttpRequest {
                method: HttpMethod::Get,
                uri: "{{BASE}}/items".into(),
                query: vec![KvParam {
                    key: "k".into(),
                    value: "{{API_KEY}}".into(),
                    enabled: true,
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        };
        let api_b = ApiSetting {
            id: ItemId::new("a-2"),
            collection: "p1".into(),
            name: "Admin".into(),
            request: HttpRequest {
                method: HttpMethod::Post,
                uri: "https://example.com".into(),
                headers: vec![KvParam {
                    key: "X-Admin".into(),
                    value: "{{ADMIN_SECRET}}".into(),
                    enabled: true,
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        };
        let data = TreeData {
            folders: vec![
                crate::model::Folder {
                    id: folder_a.clone(),
                    name: "A".into(),
                    children: vec![api_a.id.clone()],
                    ..Default::default()
                },
                crate::model::Folder {
                    id: folder_b.clone(),
                    name: "B".into(),
                    children: vec![api_b.id.clone()],
                    ..Default::default()
                },
            ],
            apis: vec![api_a, api_b],
            top_order: vec![folder_a.clone(), folder_b],
            ..Default::default()
        };
        let env_prod = EnvironmentId::new("prod");
        let v_key_shared = VariableId::new("v-key-shared");
        let v_key_prod = VariableId::new("v-key-prod");
        let v_admin = VariableId::new("v-admin");
        let v_global = VariableId::new("v-global");
        let var = |id: VariableId, category: VariableCategory, name: &str, env: Option<EnvironmentId>| Variable {
            id,
            collection: "p1".into(),
            category,
            name: name.into(),
            value: String::new(),
            enabled: true,
            environment: env,
            created_at: Timestamp::default(),
            updated_at: Timestamp::default(),
        };
        let vars = vec![
            var(v_key_shared.clone(), VariableCategory::Custom, "API_KEY", None),
            var(
                v_key_prod.clone(),
                VariableCategory::Custom,
                "API_KEY",
                Some(env_prod.clone()),
            ),
            var(v_admin.clone(), VariableCategory::Custom, "ADMIN_SECRET", None),
            var(
                v_global.clone(),
                VariableCategory::GlobalRequestHeader,
                "Authorization",
                None,
            ),
        ];
        let secret_ids = vec![v_key_shared, v_key_prod.clone(), v_admin, v_global.clone()];
        let discovered = secret_variables_used(&data, &vars, &secret_ids, Some(&folder_a), Some(&env_prod));
        let ids: Vec<VariableId> = discovered.into_iter().map(|v| v.id).collect();
        assert_eq!(ids, vec![v_key_prod, v_global]);
    }

    #[test]
    fn browser_oauth_check_skips_auth_code_and_implicit_only() {
        let mut oauth = OAuth2 {
            grant: Grant::AuthorizationCode,
            ..Default::default()
        };
        let api = ApiSetting {
            id: ItemId::new("a1"),
            request: HttpRequest {
                auth: Auth::OAuth2(Box::new(oauth.clone())),
                ..Default::default()
            },
            ..Default::default()
        };
        let tree = TreeData {
            apis: vec![api.clone()],
            ..Default::default()
        };
        assert!(browser_oauth_skip_reason(&tree, &api).is_some());

        oauth.grant = Grant::Implicit;
        let implicit = ApiSetting {
            request: HttpRequest {
                auth: Auth::OAuth2(Box::new(oauth.clone())),
                ..Default::default()
            },
            ..api.clone()
        };
        assert!(browser_oauth_skip_reason(&tree, &implicit).is_some());

        oauth.grant = Grant::DeviceCode;
        let device = ApiSetting {
            request: HttpRequest {
                auth: Auth::OAuth2(Box::new(oauth.clone())),
                ..Default::default()
            },
            ..api.clone()
        };
        assert!(browser_oauth_skip_reason(&tree, &device).is_some());

        oauth.grant = Grant::ClientCredentials;
        let cc = ApiSetting {
            request: HttpRequest {
                auth: Auth::OAuth2(Box::new(oauth)),
                ..Default::default()
            },
            ..api
        };
        assert!(browser_oauth_skip_reason(&tree, &cc).is_none());
    }

    #[test]
    fn redact_url_and_format_alerts_hide_secrets() {
        assert_eq!(
            redact_channel_url("https://hooks.slack.com/services/T00/B00/SECRET_TOKEN?foo=bar"),
            "https://hooks.slack.com/••••"
        );
        let mut sec = SecretValues::default();
        sec.0.insert(VariableId::new("s1"), "super-secret-value".into());
        let record = RunRecord {
            id: "r1".into(),
            collection: CollectionId::new("c1"),
            duration_ms: 420,
            total: 1,
            passed: 0,
            failed: 1,
            steps: vec![RunStepRecord {
                name: "Health".into(),
                method: HttpMethod::Get,
                path: "/health".into(),
                status: Some(500),
                outcome: StepStatus::Failed,
                checks: vec![CheckRecord {
                    kind: CheckKind::Assertion,
                    label: "status equals 200".into(),
                    passed: false,
                    actual: Some(crate::run_record::sanitize_text("err super-secret-value", &sec)),
                    error: None,
                }],
                ..Default::default()
            }],
            ..Default::default()
        };
        let alert = MonitorAlert {
            transition: AlertTransition::Failing,
            project_id: &record.collection,
            project_name: "Orders",
            monitor_id: "m1",
            monitor_name: "Orders Check",
            target_name: "All",
            environment_name: "Prod",
            record: &record,
            result_url: Some("https://api.example.com/#project=c1&monitor=m1&run=r1"),
        };
        for kind in ChannelKind::ALL {
            let payload = format_monitor_alert(&alert, kind);
            let text = payload.to_string();
            assert!(!text.contains("super-secret-value"));
            assert!(text.contains("Orders Check"));
            assert!(text.contains("https://api.example.com/#project=c1&monitor=m1&run=r1"));
        }
    }

    #[test]
    fn monitor_plan_id_serde_and_secret_discovery_work() {
        let input = MonitorInput {
            name: "Checkout Plan".into(),
            plan_id: Some("01JPLAN0000000000000000001".into()),
            cron: "*/5 * * * *".into(),
            enabled: true,
            ..Default::default()
        };
        let encoded = serde_json::to_string(&input).expect("serialize");
        assert!(encoded.contains("\"planId\":\"01JPLAN0000000000000000001\""));
        let decoded: MonitorInput = serde_json::from_str(&encoded).expect("deserialize");
        assert_eq!(decoded, input);

        let api1 = ApiSetting {
            id: ItemId::new("a1"),
            name: "Auth".into(),
            request: HttpRequest {
                uri: "https://example.com?token={{secret_a}}".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let api2 = ApiSetting {
            id: ItemId::new("a2"),
            name: "Billing".into(),
            request: HttpRequest {
                uri: "https://example.com?key={{secret_b}}".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let tree = TreeData {
            apis: vec![api1, api2],
            ..Default::default()
        };
        let vars = vec![
            Variable {
                id: VariableId::new("va"),
                collection: CollectionId::default(),
                category: VariableCategory::Custom,
                name: "secret_a".into(),
                value: String::new(),
                enabled: true,
                environment: None,
                created_at: Timestamp::default(),
                updated_at: Timestamp::default(),
            },
            Variable {
                id: VariableId::new("vb"),
                collection: CollectionId::default(),
                category: VariableCategory::Custom,
                name: "secret_b".into(),
                value: String::new(),
                enabled: true,
                environment: None,
                created_at: Timestamp::default(),
                updated_at: Timestamp::default(),
            },
        ];
        let used = secret_variables_used_for_apis(
            &tree,
            &vars,
            &[VariableId::new("va"), VariableId::new("vb")],
            &[ItemId::new("a2")],
            None,
        );
        assert_eq!(used.len(), 1);
        assert_eq!(used[0].id, VariableId::new("vb"));
    }
}
