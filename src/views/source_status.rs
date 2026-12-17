//! Shared status summary renderer for server-side scheduled source auto-sync.

use cyberapi_core::Timestamp;
use cyberapi_core::format::{Ago, ago};
use cyberapi_store_bridge::SourceSyncStatus;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div,
};
use rust_i18n::t;

fn format_ago(unix: i64, now: Timestamp) -> String {
    let at = Timestamp::from_unix(unix);
    match ago(at, now) {
        Ago::JustNow => t!("time.just_now").to_string(),
        Ago::Minutes(n) => t!("time.minutes_ago", n = n).to_string(),
        Ago::Hours(n) => t!("time.hours_ago", n = n).to_string(),
        Ago::Days(n) => t!("time.days_ago", n = n).to_string(),
        Ago::On(date) => date,
    }
}

/// Renders the latest bridge-recorded server source sync outcome, when present.
pub(crate) fn render_server_sync_status(
    id: SharedString,
    status: &SourceSyncStatus,
    now: Timestamp,
    cx: &App,
) -> Option<AnyElement> {
    let attempt = status.last_attempt_unix?;
    let ago_text = format_ago(attempt, now);
    if status.last_status == "error" {
        let full_error = status.last_error.clone().unwrap_or_default();
        let short_error: String = if full_error.chars().count() > 120 {
            format!("{}…", full_error.chars().take(119).collect::<String>())
        } else {
            full_error.clone()
        };
        let label = t!("source.server_status_error", ago = ago_text, why = short_error).to_string();
        return Some(
            div()
                .id(id)
                .text_xs()
                .text_color(cx.theme().danger)
                .when(!full_error.is_empty(), |el| {
                    el.tooltip(move |window, cx| Tooltip::new(full_error.clone()).build(window, cx))
                })
                .child(label)
                .into_any_element(),
        );
    }

    let label = if status.last_status == "ok" {
        t!(
            "source.server_status_ok",
            ago = ago_text,
            added = status.added_count,
            updated = status.updated_count
        )
        .to_string()
    } else {
        t!("source.server_status_unchanged", ago = ago_text).to_string()
    };
    Some(
        div()
            .id(id)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(label)
            .into_any_element(),
    )
}
