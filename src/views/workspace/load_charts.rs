//! A7 / R6: latency histogram and RPS / P95 timeline charts rendered inside
//! `LoadView` via `gpui_kit::component::chart::{AreaChart, BarChart}`.

use crate::views::design;
use cyberapi_core::load::{LatencyBucket, TimelinePoint};
use gpui_kit::component::Selectable as _;
use gpui_kit::component::button::{Button, ButtonGroup};
use gpui_kit::component::chart::{AreaChart, BarChart};
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Corners, IntoElement, ParentElement as _, SharedString, Styled as _, Window, div, px, rems,
};
use rust_i18n::t;

/// Which series the right-hand trend chart displays.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TimelineMetric {
    Rps,
    Latency,
}

fn chart_card(cx: &App) -> gpui_kit::Div {
    let theme = cx.theme();
    v_flex()
        .flex_1()
        .min_w(rems(17.))
        .border_1()
        .border_color(theme.border)
        .rounded_md()
        .p_2p5()
        .gap_1p5()
}

fn empty_chart(cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    div()
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .text_color(muted)
        .child(t!("load.chart_few_samples").to_string())
        .into_any_element()
}

/// Renders the latency bucket distribution bar chart.
pub(super) fn render_latency_histogram(buckets: &[LatencyBucket], cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (info, muted) = (theme.info, theme.muted_foreground);
    let peak = buckets.iter().map(|b| b.count).max().unwrap_or(0);
    let body: AnyElement = if buckets.is_empty() {
        empty_chart(cx)
    } else {
        BarChart::new(buckets.to_vec())
            .id("load-latency-histogram")
            .band(|b: &LatencyBucket| SharedString::from(b.label.clone()))
            .value(|b: &LatencyBucket| b.count as f64)
            .fill(move |_, _, _, _| info.opacity(0.85))
            .corner_radii(Corners {
                top_left: px(3.),
                top_right: px(3.),
                bottom_left: px(0.),
                bottom_right: px(0.),
            })
            .value_axis(true)
            .value_tick_count(4)
            .value_tick_format(|v| format!("{v:.0}"))
            .band_tick_count(3)
            .appear(false)
            .name(t!("load.chart_requests").to_string())
            .tooltip_value(|b, _| SharedString::from(format!("{} ({})", b.count, b.label)))
            .into_any_element()
    };

    chart_card(cx)
        .child(
            h_flex()
                .min_h(design::COMPACT_CONTROL_HEIGHT)
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .child(t!("load.chart_latency").to_string()),
                )
                .when_else_stub(peak, muted),
        )
        .child(div().h(px(156.)).w_full().pr_2().child(body))
        .into_any_element()
}

trait PeakNote: Sized {
    fn when_else_stub(self, peak: usize, muted: gpui_kit::Hsla) -> Self;
}

impl PeakNote for gpui_kit::Div {
    fn when_else_stub(self, peak: usize, muted: gpui_kit::Hsla) -> Self {
        if peak > 0 {
            self.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .font_features(design::tabular_nums())
                    .child(format!("max {peak}")),
            )
        } else {
            self
        }
    }
}

/// Renders either Throughput (RPS) or Latency (P95 & Mean ms) over time.
pub(super) fn render_timeline_chart<F>(
    points: &[TimelinePoint],
    metric: TimelineMetric,
    on_toggle: F,
    cx: &App,
) -> AnyElement
where
    F: Fn(TimelineMetric, &mut Window, &mut App) + 'static,
{
    let theme = cx.theme();
    let (warning, info) = (theme.warning, theme.info);

    let toggle = [t!("load.chart_rps"), t!("load.chart_p95_mean")]
        .into_iter()
        .enumerate()
        .fold(
            design::compact_button_group(ButtonGroup::new("load-chart-metric")),
            |group, (idx, label)| {
                let selected =
                    (idx == 0 && metric == TimelineMetric::Rps) || (idx == 1 && metric == TimelineMetric::Latency);
                group.child(
                    design::compact_button(Button::new(("load-chart-metric-btn", idx)))
                        .label(label.to_string())
                        .selected(selected),
                )
            },
        )
        .on_click(move |picks: &Vec<usize>, window, cx| {
            let next = if picks.first() == Some(&1) {
                TimelineMetric::Latency
            } else {
                TimelineMetric::Rps
            };
            on_toggle(next, window, cx);
        });

    let body: AnyElement = if points.len() < 2 {
        empty_chart(cx)
    } else {
        match metric {
            TimelineMetric::Rps => AreaChart::new(points.to_vec())
                .id("load-timeline-rps")
                .x(|p: &TimelinePoint| SharedString::from(p.label.clone()))
                .y(|p: &TimelinePoint| p.rps)
                .stroke(info)
                .fill(info.opacity(0.16))
                .linear()
                .name(t!("load.chart_rps").to_string())
                .y_axis(true)
                .y_tick_count(4)
                .x_tick_count(4)
                .y_tick_format(|v| {
                    if v == 0.0 || v >= 10.0 {
                        format!("{v:.0}")
                    } else {
                        format!("{v:.1}")
                    }
                })
                .tooltip_value(|_, _, v| SharedString::from(format!("{v:.1} req/s")))
                .appear(false)
                .into_any_element(),
            TimelineMetric::Latency => AreaChart::new(points.to_vec())
                .id("load-timeline-latency")
                .x(|p: &TimelinePoint| SharedString::from(p.label.clone()))
                .y(|p: &TimelinePoint| p.p95_ms)
                .stroke(warning)
                .fill(warning.opacity(0.14))
                .linear()
                .name("P95")
                .y(|p: &TimelinePoint| p.mean_ms)
                .stroke(info)
                .fill(info.opacity(0.10))
                .linear()
                .name(t!("load.chart_mean").to_string())
                .y_axis(true)
                .y_tick_count(4)
                .x_tick_count(4)
                .y_tick_format(|v| {
                    if v == 0.0 {
                        "0".into()
                    } else if v < 10.0 {
                        format!("{v:.1}ms")
                    } else {
                        format!("{v:.0}ms")
                    }
                })
                .tooltip_value(|_, _, v| SharedString::from(format!("{v:.1} ms")))
                .appear(false)
                .into_any_element(),
        }
    };

    chart_card(cx)
        .child(
            h_flex()
                .min_h(design::COMPACT_CONTROL_HEIGHT)
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .child(t!("load.chart_timeline").to_string()),
                )
                .child(toggle),
        )
        .child(div().h(px(156.)).w_full().pr_2().child(body))
        .into_any_element()
}
