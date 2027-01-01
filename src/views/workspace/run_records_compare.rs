//! A12: comparison subview for two run records — aligned by API/pass into
//! newly failed, newly passed, and notable latency changes.

use super::{method_color, method_label};
use cyberapi_core::model::HttpMethod;
use cyberapi_core::response::format_duration;
use cyberapi_core::run_record::{ComparedStep, DurationDelta, RunRecord, StepStatus, compare_runs, step_failure_lines};
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AnyElement, App, IntoElement as _, ParentElement as _, Styled as _, div, rems};
use rust_i18n::t;
use std::time::Duration;

fn step_display_name(folders: &str, name: &str, pass: u32, passes: u32) -> String {
    let base = if folders.is_empty() {
        name.to_string()
    } else {
        format!("{folders}/{name}")
    };
    if passes > 1 {
        format!("{base} [#{}]", pass + 1)
    } else {
        base
    }
}

fn format_when(ts: cyberapi_core::Timestamp) -> String {
    ts.in_zone(&jiff::tz::TimeZone::system())
        .strftime("%m-%d %H:%M")
        .to_string()
}

fn step_header(
    method: HttpMethod,
    title: String,
    path: String,
    badge: String,
    badge_color: gpui_kit::Hsla,
    cx: &App,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    h_flex()
        .gap_2()
        .items_center()
        .text_sm()
        .child(
            div()
                .w(rems(3.15))
                .flex_none()
                .text_xs()
                .font_semibold()
                .text_color(method_color(method, cx))
                .child(method_label(method)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .font_medium()
                .child(crate::views::ellipsis_text(title)),
        )
        .when(!path.is_empty(), |row| {
            row.child(
                div()
                    .max_w(rems(13.))
                    .min_w_0()
                    .overflow_hidden()
                    .text_xs()
                    .text_color(muted)
                    .child(crate::views::ellipsis_text(path)),
            )
        })
        .child(
            div()
                .flex_none()
                .px_1p5()
                .py_0p5()
                .rounded_sm()
                .bg(badge_color.opacity(0.14))
                .text_xs()
                .font_medium()
                .text_color(badge_color)
                .font_features(crate::views::design::tabular_nums())
                .child(badge),
        )
        .into_any_element()
}

fn render_failed_section(items: &[ComparedStep], passes: u32, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (danger, border) = (theme.danger, theme.border);
    let rows: Vec<AnyElement> = items
        .iter()
        .map(|item| {
            let title = step_display_name(&item.folders, &item.name, item.pass, passes);
            let badge = match item.previous_outcome {
                Some(StepStatus::Skipped) => t!("run_records.was_skipped").to_string(),
                Some(_) => t!("run_records.was_passed").to_string(),
                None => t!("run_records.new_step").to_string(),
            };
            let lines = step_failure_lines(&item.current);
            v_flex()
                .gap_1()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(border)
                .child(step_header(item.method, title, item.path.clone(), badge, danger, cx))
                .when(!lines.is_empty(), |box_el| {
                    box_el.child(
                        v_flex()
                            .gap_0p5()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(danger.opacity(0.08))
                            .border_l_2()
                            .border_color(danger)
                            .children(
                                lines
                                    .into_iter()
                                    .map(|line| div().text_xs().text_color(danger).child(line)),
                            ),
                    )
                })
                .into_any_element()
        })
        .collect();
    v_flex()
        .gap_1p5()
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(danger)
                .child(t!("run_records.compare_newly_failed", count = items.len()).to_string()),
        )
        .children(rows)
        .into_any_element()
}

fn render_passed_section(items: &[ComparedStep], passes: u32, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (success, border) = (theme.success, theme.border);
    let badge = t!("run_records.was_failed").to_string();
    let rows: Vec<AnyElement> = items
        .iter()
        .map(|item| {
            let title = step_display_name(&item.folders, &item.name, item.pass, passes);
            div()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(border)
                .child(step_header(
                    item.method,
                    title,
                    item.path.clone(),
                    badge.clone(),
                    success,
                    cx,
                ))
                .into_any_element()
        })
        .collect();
    v_flex()
        .gap_1p5()
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(success)
                .child(t!("run_records.compare_newly_passed", count = items.len()).to_string()),
        )
        .children(rows)
        .into_any_element()
}

fn render_latency_section(items: &[DurationDelta], passes: u32, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (danger, success, muted, border) = (theme.danger, theme.success, theme.muted_foreground, theme.border);
    let rows: Vec<AnyElement> = items
        .iter()
        .map(|delta| {
            let title = step_display_name(&delta.folders, &delta.name, delta.pass, passes);
            let slower = delta.current_ms > delta.previous_ms;
            let color = if slower { danger } else { success };
            let sign = if slower { "+" } else { "-" };
            let prev = format_duration(Duration::from_millis(delta.previous_ms));
            let curr = format_duration(Duration::from_millis(delta.current_ms));
            let badge = format!("{prev} → {curr} ({sign}{} ms)", delta.abs_diff_ms);
            div()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(border)
                .child(step_header(delta.method, title, delta.path.clone(), badge, color, cx))
                .into_any_element()
        })
        .collect();
    v_flex()
        .gap_1p5()
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(muted)
                .child(t!("run_records.compare_duration_changes", count = items.len()).to_string()),
        )
        .children(rows)
        .into_any_element()
}

fn render_skipped_section(items: &[ComparedStep], passes: u32, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (muted, border) = (theme.muted_foreground, theme.border);
    let rows: Vec<AnyElement> = items
        .iter()
        .map(|item| {
            let title = step_display_name(&item.folders, &item.name, item.pass, passes);
            let badge = match item.previous_outcome {
                Some(StepStatus::Failed) => t!("run_records.was_failed").to_string(),
                Some(StepStatus::Passed) => t!("run_records.was_passed").to_string(),
                Some(StepStatus::Skipped) => t!("run_records.was_skipped").to_string(),
                None => t!("run_records.new_step").to_string(),
            };
            div()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(border)
                .child(step_header(item.method, title, item.path.clone(), badge, muted, cx))
                .into_any_element()
        })
        .collect();
    v_flex()
        .gap_1p5()
        .child(
            div()
                .text_xs()
                .font_semibold()
                .text_color(muted)
                .child(t!("run_records.compare_newly_skipped", count = items.len()).to_string()),
        )
        .children(rows)
        .into_any_element()
}

pub(super) fn render_comparison(previous: &RunRecord, current: &RunRecord, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let passes = current.passes.max(previous.passes);
    let diff = compare_runs(previous, current);
    let banner = div().text_xs().text_color(muted).child(
        t!(
            "run_records.compare_subtitle",
            current = format!("{} ({})", current.target_name, format_when(current.started_at)),
            previous = format!("{} ({})", previous.target_name, format_when(previous.started_at))
        )
        .to_string(),
    );
    if diff.is_empty() {
        return v_flex()
            .gap_3()
            .child(banner)
            .child(
                div()
                    .py_6()
                    .text_sm()
                    .text_color(muted)
                    .child(t!("run_records.compare_same").to_string()),
            )
            .into_any_element();
    }
    v_flex()
        .gap_3()
        .child(banner)
        .when(!diff.newly_failed.is_empty(), |col| {
            col.child(render_failed_section(&diff.newly_failed, passes, cx))
        })
        .when(!diff.newly_passed.is_empty(), |col| {
            col.child(render_passed_section(&diff.newly_passed, passes, cx))
        })
        .when(!diff.newly_skipped.is_empty(), |col| {
            col.child(render_skipped_section(&diff.newly_skipped, passes, cx))
        })
        .when(!diff.duration_changes.is_empty(), |col| {
            col.child(render_latency_section(&diff.duration_changes, passes, cx))
        })
        .into_any_element()
}
