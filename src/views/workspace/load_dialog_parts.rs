//! Layout helpers for `LoadView`: KPI figures, assertion pass-rate row,
//! outcome breakdown bars, and export format selection.

use cyberapi_core::load::{AssertionSample, HIGH_SENDERS_WARN, Outcome, Summary};
use cyberapi_core::response::{format_duration, format_size};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{AnyElement, App, IntoElement as _, ParentElement as _, Styled as _, div, px, relative, rems};
use rust_i18n::t;

/// How many of the ways the sends ended are listed.
const OUTCOMES_SHOWN: usize = 6;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ExportFormat {
    Csv,
    Json,
    Html,
}

impl ExportFormat {
    pub(super) fn file_name(self, stem: &str) -> String {
        match self {
            Self::Csv => format!("{stem}-load-report.csv"),
            Self::Json => format!("{stem}-load-report.json"),
            Self::Html => format!("{stem}-load-report.html"),
        }
    }
}

pub(super) fn sample_label(sample: AssertionSample) -> String {
    match sample {
        AssertionSample::None => t!("load.sample_none").to_string(),
        AssertionSample::OnePercent => t!("load.sample_1").to_string(),
        AssertionSample::TenPercent => t!("load.sample_10").to_string(),
        AssertionSample::All => t!("load.sample_100").to_string(),
    }
}

pub(super) fn render_high_concurrency_warning(cx: &App) -> AnyElement {
    let warning = cx.theme().warning;
    h_flex()
        .gap_1p5()
        .items_start()
        .text_xs()
        .text_color(warning)
        .child(
            div()
                .pt(px(2.))
                .flex_none()
                .child(Icon::new(IconName::TriangleAlert).xsmall()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(t!("load.high_concurrency_warn", warn = HIGH_SENDERS_WARN).to_string()),
        )
        .into_any_element()
}

pub(super) fn render_figures(summary: &Summary, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (muted, border, danger, success) = (theme.muted_foreground, theme.border, theme.danger, theme.success);
    let rate = summary.error_rate();
    let cells: Vec<(String, String, bool)> = vec![
        (
            t!("load.per_second").to_string(),
            format!("{:.1}", summary.per_second),
            false,
        ),
        (
            t!("load.error_rate").to_string(),
            format!("{:.1}%", rate * 100.),
            rate > 0.,
        ),
        (t!("load.mean").to_string(), format_duration(summary.mean), false),
        (t!("load.min").to_string(), format_duration(summary.min), false),
        ("P50".into(), format_duration(summary.p50), false),
        ("P90".into(), format_duration(summary.p90), false),
        ("P95".into(), format_duration(summary.p95), false),
        ("P99".into(), format_duration(summary.p99), false),
        (t!("load.max").to_string(), format_duration(summary.max), false),
        (t!("load.received").to_string(), format_size(summary.bytes), false),
    ];
    let mut rows: Vec<AnyElement> = cells
        .chunks(5)
        .map(|row| render_kpi_row(row, muted, danger, None))
        .collect();

    if let Some(pass_rate) = summary.assertion_pass_rate() {
        let passed = summary.assertions_checked.saturating_sub(summary.assertions_failed);
        let has_fail = summary.assertions_failed > 0;
        let assertion_cells = [
            (
                t!("load.assertion_pass_rate").to_string(),
                format!("{:.1}%", pass_rate * 100.0),
                has_fail,
            ),
            (
                t!("load.assertions_checked").to_string(),
                format!("{passed} / {}", summary.assertions_checked),
                has_fail,
            ),
        ];
        rows.push(
            div()
                .border_t_1()
                .border_color(border)
                .child(render_kpi_row(
                    &assertion_cells,
                    muted,
                    danger,
                    Some(if has_fail { danger } else { success }),
                ))
                .into_any_element(),
        );
    }

    v_flex()
        .border_1()
        .border_color(border)
        .rounded_md()
        .children(rows)
        .into_any_element()
}

fn render_kpi_row(
    row: &[(String, String, bool)],
    muted: gpui_kit::Hsla,
    danger: gpui_kit::Hsla,
    highlight: Option<gpui_kit::Hsla>,
) -> AnyElement {
    h_flex()
        .flex_wrap()
        .children(row.iter().map(|(label, value, bad)| {
            let value_color = if *bad { Some(danger) } else { highlight };
            v_flex()
                .flex_1()
                .min_w(rems(5.5))
                .px_2()
                .py_1p5()
                .child(div().text_xs().text_color(muted).child(label.clone()))
                .child(
                    div()
                        .text_sm()
                        .font_semibold()
                        .font_features(crate::views::design::tabular_nums())
                        .when_some(value_color, |this, color| this.text_color(color))
                        .child(value.clone()),
                )
        }))
        .into_any_element()
}

pub(super) fn render_outcomes(summary: &Summary, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (muted, border, danger, success) = (theme.muted_foreground, theme.border, theme.danger, theme.success);
    v_flex()
        .gap_1()
        .children(summary.outcomes.iter().take(OUTCOMES_SHOWN).map(|(outcome, count)| {
            let (label, bad) = match outcome {
                Outcome::Status(status) => (status.to_string(), *status >= 400),
                // BUG-8: by the code's name, as the response panel says it.
                Outcome::Grpc(code) => (
                    cyberapi_core::grpc::GrpcStatus {
                        code: *code,
                        message: String::new(),
                    }
                    .name()
                    .to_string(),
                    *code != 0,
                ),
                Outcome::Error(why) => (why.clone(), true),
            };
            let pct = if summary.sent > 0 {
                (*count as f32 / summary.sent as f32) * 100.0
            } else {
                0.0
            };
            let share = (pct / 100.0).clamp(0.0, 1.0);
            let fill = if bad { danger } else { success };
            h_flex()
                .gap_2()
                .text_xs()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .when(bad, |this| this.text_color(danger))
                        .child(crate::views::ellipsis_text(label)),
                )
                .child(
                    div()
                        .w(rems(5.2))
                        .h(px(4.))
                        .flex_none()
                        .rounded_full()
                        .bg(border)
                        .child(div().h_full().rounded_full().bg(fill).w(relative(share))),
                )
                .child(
                    div()
                        .min_w(rems(6.8))
                        .flex_none()
                        .text_right()
                        .text_color(muted)
                        .font_features(crate::views::design::tabular_nums())
                        .child(format!("× {count} ({pct:.1}%)")),
                )
        }))
        .into_any_element()
}
