//! A12: dialog listing recent manual and monitor run records for the project,
//! showing each step's status, assertion failures (masked and truncated),
//! JUnit/HTML export, and two-run comparison.

use super::run_records_compare::render_comparison;
use super::{method_color, method_label};
use crate::states::{RunRecordsState, WorkspaceState};
use crate::views::{close_side_drawer, design, open_side_drawer};
use crate::{i18n, this_build};
use cyberapi_core::response::format_duration;
use cyberapi_core::run as rules;
use cyberapi_core::run_record::{RunRecord, RunStepRecord, RunTrigger, StepStatus, report_cases, step_failure_lines};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, relative,
    rems,
};
use rust_i18n::t;
use std::time::Duration;

/// Opens the project's run records dialog, optionally jumping to `initial_id`
/// or filtering to a single `monitor`.
pub fn open_run_records_dialog(
    workspace: Entity<WorkspaceState>,
    initial_id: Option<String>,
    monitor: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let state = cx.new(|cx| RunRecordsState::new(workspace.clone(), initial_id, monitor, cx));
    let view = cx.new(|cx| RunRecordsView::new(workspace, state, cx));
    open_side_drawer(window, cx, move |drawer, _, cx| {
        drawer
            .title(t!("run_records.title").to_string())
            .width(rems(55.7).to_pixels(cx.theme().font_size))
            .scrollable(false)
            .child(view.clone())
            .footer(
                Button::new("run-records-close")
                    .label(t!("common.close").to_string())
                    .on_click(|_, window, cx| close_side_drawer(window, cx)),
            )
    });
}

struct RunRecordsView {
    workspace: Entity<WorkspaceState>,
    state: Entity<RunRecordsState>,
    _observe: Subscription,
}

impl RunRecordsView {
    fn new(workspace: Entity<WorkspaceState>, state: Entity<RunRecordsState>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            workspace,
            state,
            _observe: observe,
        }
    }

    fn export_selected(&self, html: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(record)) = self.state.read(cx).selected_record() else {
            return;
        };
        let (suite, cases) = report_cases(record);
        if cases.is_empty() {
            return;
        }
        let stem = if suite.trim().is_empty() {
            "run-report".to_string()
        } else {
            suite.trim().to_string()
        };
        let (name, text) = if html {
            (format!("{stem}-report.html"), rules::html_report(&suite, &cases))
        } else {
            (format!("{stem}-junit.xml"), rules::junit(&suite, &cases))
        };
        let saving = cx.background_spawn(async move { this_build::save_to_downloads(&name, text.as_bytes()) });
        window
            .spawn(cx, async move |cx| {
                let saved = saving.await;
                let _ = cx.update(|window, cx| {
                    let note = match saved {
                        Ok(path) => Notification::success(t!("export.saved", path = path).to_string()),
                        Err(message) => Notification::error(message),
                    };
                    window.push_notification(note, cx);
                });
            })
            .detach();
    }
}

fn format_when(ts: cyberapi_core::Timestamp, today: jiff::civil::Date) -> String {
    let at = ts.in_zone(&jiff::tz::TimeZone::system());
    if at.date() == today {
        at.strftime("%H:%M:%S").to_string()
    } else {
        at.strftime("%m-%d %H:%M").to_string()
    }
}

fn trigger_label(trigger: &RunTrigger) -> String {
    match trigger {
        RunTrigger::Manual { by } if by.is_empty() => t!("run_records.trigger_manual").to_string(),
        RunTrigger::Manual { by } => t!("run_records.trigger_manual_by", by = by).to_string(),
        RunTrigger::Monitor { name, .. } => t!("run_records.trigger_monitor", name = name).to_string(),
    }
}

fn render_summary_row(
    index: usize,
    record: &RunRecord,
    selected: bool,
    today: jiff::civil::Date,
    cx: &App,
    on_select: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let theme = cx.theme();
    let (accent, muted, success, danger, border) = (
        theme.accent,
        theme.muted_foreground,
        theme.success,
        theme.danger,
        theme.border,
    );
    let press_bg = if selected {
        design::active_selected_bg(cx)
    } else {
        design::active_wash(cx)
    };
    let (badge_text, badge_color) = if record.failed > 0 {
        (
            t!("run_records.failed_count", count = record.failed).to_string(),
            danger,
        )
    } else if record.skipped > 0 {
        (
            t!(
                "run_records.passed_with_skipped",
                passed = record.passed,
                total = record.total,
                skipped = record.skipped
            )
            .to_string(),
            success,
        )
    } else {
        (format!("{}/{}", record.passed, record.total), success)
    };
    let mut meta = trigger_label(&record.trigger);
    if !record.environment_name.is_empty() {
        meta.push_str(&format!(" · {}", record.environment_name));
    }
    let when = format_when(record.started_at, today);
    let took = format_duration(Duration::from_millis(record.duration_ms));
    let target = if record.target_name.is_empty() {
        t!("run_records.untitled").to_string()
    } else {
        record.target_name.clone()
    };
    v_flex()
        .id(("run-record-row", index))
        .gap_1()
        .px_2p5()
        .py_2()
        .rounded_md()
        .border_1()
        .border_color(if selected { accent } else { border.opacity(0.6) })
        .when(selected, |row| row.bg(accent))
        .hover(move |style| style.bg(accent))
        .active(move |style| style.bg(press_bg))
        .on_click(on_select)
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_sm()
                        .font_medium()
                        .child(crate::views::ellipsis_text(target)),
                )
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
                        .font_features(design::tabular_nums())
                        .child(badge_text),
                ),
        )
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .text_xs()
                .text_color(muted)
                .child(crate::views::ellipsis_text(meta)),
        )
        .child(
            h_flex()
                .gap_2()
                .text_xs()
                .text_color(muted)
                .font_features(design::tabular_nums())
                .justify_between()
                .child(when)
                .child(took),
        )
        .into_any_element()
}

fn render_step_row(
    index: usize,
    step: &RunStepRecord,
    passes: u32,
    workspace: &Entity<WorkspaceState>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (muted, success, danger, accent, border) = (
        theme.muted_foreground,
        theme.success,
        theme.danger,
        theme.accent,
        theme.border,
    );
    let (pill, pill_color) = match step.outcome {
        StepStatus::Passed => (t!("run_records.status_pass").to_string(), success),
        StepStatus::Failed => (t!("run_records.status_fail").to_string(), danger),
        StepStatus::Skipped => (t!("run_records.status_skip").to_string(), muted),
    };
    let status_label = match (&step.status_text, step.status, step.outcome) {
        (Some(grpc), _, _) => grpc.clone(),
        (None, Some(code), _) => code.to_string(),
        (None, None, StepStatus::Skipped) => t!("run_records.skipped").to_string(),
        (None, None, _) => t!("run.not_sent").to_string(),
    };
    let title = if step.folders.is_empty() {
        step.name.clone()
    } else {
        format!("{}/{}", step.folders, step.name)
    };
    let mut sub_parts = Vec::new();
    if !step.path.is_empty() {
        sub_parts.push(step.path.clone());
    }
    if !step.checks.is_empty() {
        let passed = step.checks.iter().filter(|c| c.passed).count();
        sub_parts.push(t!("assertions.passed", passed = passed, total = step.checks.len()).to_string());
    }
    if step.attempts > 1 {
        sub_parts.push(t!("run.attempts", count = step.attempts).to_string());
    }
    let failures = if step.outcome != StepStatus::Passed {
        step_failure_lines(step)
    } else {
        Vec::new()
    };
    let can_open = workspace.read(cx).tree().get(&step.api).is_some();
    let ws = workspace.clone();
    let api_id = step.api.clone();

    v_flex()
        .id(("run-record-step", index))
        .gap_1()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(border)
        .when(can_open, |row| {
            let wash = design::active_wash(cx);
            row.hover(move |style| style.bg(accent))
                .active(move |style| style.bg(wash))
                .on_click(move |_, window, cx| {
                    ws.update(cx, |workspace, cx| workspace.select(&api_id, cx));
                    close_side_drawer(window, cx);
                })
        })
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .text_sm()
                .child(
                    div()
                        .flex_none()
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .bg(pill_color.opacity(0.14))
                        .text_xs()
                        .font_semibold()
                        .text_color(pill_color)
                        .child(pill),
                )
                .when(passes > 1, |row| {
                    row.child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(muted)
                            .font_features(design::tabular_nums())
                            .child(format!("#{}", step.pass + 1)),
                    )
                })
                .child(
                    div()
                        .w(rems(3.15))
                        .flex_none()
                        .text_xs()
                        .font_semibold()
                        .text_color(method_color(step.method, cx))
                        .child(method_label(step.method)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .font_medium()
                        .child(crate::views::ellipsis_text(title)),
                )
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(pill_color)
                        .font_features(design::tabular_nums())
                        .child(status_label),
                )
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(muted)
                        .font_features(design::tabular_nums())
                        .child(format_duration(Duration::from_millis(step.duration_ms))),
                ),
        )
        .when(!sub_parts.is_empty(), |row| {
            row.child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_xs()
                    .text_color(muted)
                    .child(crate::views::ellipsis_text(sub_parts.join(" · "))),
            )
        })
        .when(!failures.is_empty(), |row| {
            let skipped = step.outcome == StepStatus::Skipped;
            let (bg, line_border, text_color) = if skipped {
                (muted.opacity(0.08), border, muted)
            } else {
                (danger.opacity(0.08), danger, danger)
            };
            row.child(
                v_flex()
                    .gap_0p5()
                    .px_2()
                    .py_1()
                    .mt_0p5()
                    .rounded_sm()
                    .bg(bg)
                    .border_l_2()
                    .border_color(line_border)
                    .children(
                        failures
                            .into_iter()
                            .map(|line| div().text_xs().text_color(text_color).child(line)),
                    ),
            )
        })
        .into_any_element()
}

fn detail_title_text(state: &RunRecordsState, today: jiff::civil::Date) -> String {
    let Some(summary) = state.selected_summary() else {
        return String::new();
    };
    let target = if summary.target_name.is_empty() {
        t!("run_records.untitled").to_string()
    } else {
        summary.target_name.clone()
    };
    if summary.skipped > 0 {
        return t!(
            "run_records.detail_with_skipped",
            target = target,
            passed = summary.passed,
            total = summary.total,
            skipped = summary.skipped,
            when = format_when(summary.started_at, today)
        )
        .to_string();
    }
    format!(
        "{target} · {}/{} · {}",
        summary.passed,
        summary.total,
        format_when(summary.started_at, today)
    )
}

impl RunRecordsView {
    fn render_detail(&self, today: jiff::civil::Date, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let state = self.state.read(cx);
        let comparing = state.is_comparing();
        let has_prev = state.previous_candidate().is_some();
        let has_record = matches!(state.selected_record(), Some(Ok(r)) if !r.steps.is_empty());
        let title_text = detail_title_text(state, today);

        let compare_btn = if comparing {
            Button::new("run-records-back")
                .outline()
                .small()
                .icon(IconName::ChevronLeft)
                .label(t!("run_records.back_to_steps").to_string())
                .on_click(cx.listener(|this, _, _, cx| this.state.update(cx, |s, cx| s.clear_compare(cx))))
        } else {
            Button::new("run-records-compare")
                .outline()
                .small()
                .disabled(!has_prev)
                .label(t!("run_records.compare_previous").to_string())
                .on_click(cx.listener(|this, _, _, cx| this.state.update(cx, |s, cx| s.toggle_compare_previous(cx))))
        };

        let header = h_flex()
            .flex_wrap()
            .gap_2()
            .pb_2()
            .items_center()
            .border_b_1()
            .border_color(design::subtle_hairline(cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_sm()
                    .font_medium()
                    .child(crate::views::ellipsis_text(title_text)),
            )
            .child(compare_btn)
            .when(!comparing && has_record, |bar| {
                bar.child(
                    Button::new("run-records-junit")
                        .outline()
                        .small()
                        .label(t!("run.export_junit").to_string())
                        .on_click(cx.listener(|this, _, window, cx| this.export_selected(false, window, cx))),
                )
                .child(
                    Button::new("run-records-html")
                        .outline()
                        .small()
                        .label(t!("run.export_html").to_string())
                        .on_click(cx.listener(|this, _, window, cx| this.export_selected(true, window, cx))),
                )
            });

        let note = |text: String| div().py_6().text_sm().text_color(muted).child(text).into_any_element();
        let body = if comparing {
            match state.compared_pair() {
                None => note(t!("compare.working").to_string()),
                Some(Err(error)) => note(i18n::store_error(error)),
                Some(Ok((previous, current))) => render_comparison(previous, current, cx),
            }
        } else {
            match state.selected_record() {
                None => note(t!("run_records.loading").to_string()),
                Some(Err(error)) => note(i18n::store_error(error)),
                Some(Ok(record)) if record.steps.is_empty() => note(t!("run_records.no_steps").to_string()),
                Some(Ok(record)) => v_flex()
                    .gap_1p5()
                    .children(
                        record
                            .steps
                            .iter()
                            .enumerate()
                            .map(|(idx, step)| render_step_row(idx, step, record.passes, &self.workspace, cx)),
                    )
                    .into_any_element(),
            }
        };

        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap_2()
            .child(header)
            .child(
                div()
                    .id("run-records-detail")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .pr_1()
                    .child(body),
            )
            .into_any_element()
    }
}

impl Render for RunRecordsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let note = |text: String| div().py_6().text_sm().text_color(muted).child(text).into_any_element();

        let state = self.state.read(cx);
        let list = match state.summaries() {
            None => return note(t!("run_records.loading").to_string()),
            Some(Err(error)) => return note(i18n::store_error(error)),
            Some(Ok(list)) if list.is_empty() => return note(t!("run_records.none").to_string()),
            Some(Ok(list)) => list,
        };

        let filter_active = state.monitor_filter().is_some();
        let today = jiff::ZonedDateTime::now().date();
        let selected_id = state.selected_id().map(str::to_string);
        let rows: Vec<AnyElement> = list
            .iter()
            .enumerate()
            .map(|(index, summary)| {
                let is_selected = selected_id.as_deref() == Some(summary.id.as_str());
                let row_id = summary.id.clone();
                let entity = self.state.clone();
                render_summary_row(index, summary, is_selected, today, cx, move |_, _, cx| {
                    entity.update(cx, |state, cx| state.select(row_id.clone(), cx));
                })
            })
            .collect();

        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(muted)
                            .child(t!("run_records.hint").to_string()),
                    )
                    .when(filter_active, |bar| {
                        let entity = self.state.clone();
                        bar.child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded_sm()
                                .bg(theme.accent)
                                .text_xs()
                                .child(t!("run_records.filtered_monitor").to_string()),
                        )
                        .child(
                            Button::new("run-records-show-all")
                                .outline()
                                .small()
                                .label(t!("run_records.show_all").to_string())
                                .on_click(move |_, _, cx| {
                                    entity.update(cx, |s, cx| s.clear_monitor_filter(cx));
                                }),
                        )
                    }),
            )
            .child(
                h_flex()
                    .gap_3()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .w(rems(18.5))
                            .min_w(rems(14.5))
                            .max_w(relative(0.38))
                            .flex_none()
                            .h_full()
                            .border_r_1()
                            .border_color(design::subtle_hairline(cx))
                            .child(
                                div()
                                    .id("run-records-list")
                                    .size_full()
                                    .overflow_y_scrollbar()
                                    .pr_2()
                                    .child(v_flex().gap_1p5().children(rows)),
                            ),
                    )
                    .child(self.render_detail(today, cx)),
            )
            .into_any_element()
    }
}
