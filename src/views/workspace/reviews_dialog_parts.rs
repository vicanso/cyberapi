//! Pure UI fragments for [`super::reviews_dialog`]: status badges, review rows,
//! summary header, and inline decision confirmation.

use crate::views::design::{self, subtle_hairline, tabular_nums};
use crate::views::ellipsis_text;
use crate::views::inline_confirm::inline_confirm;
use cyberapi_core::Timestamp;
use cyberapi_core::reviews::{ChangeReviewSummary, ReviewStatus};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, ColorName, Disableable as _, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ElementId, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div, px,
};
use rust_i18n::t;

/// Decision waiting for an inline confirmation banner inside the review pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PendingDecision {
    Approve,
    Reject,
    Withdraw,
}

/// Inputs for rendering manager/author actions inside the review detail pane.
pub(super) struct ReviewActionsArgs<'a> {
    pub can_manage: bool,
    pub is_author: bool,
    pub busy: bool,
    pub confirm: Option<PendingDecision>,
    pub note_input: &'a Entity<InputState>,
}

pub(super) fn format_time(ts: Timestamp) -> String {
    ts.in_zone(&jiff::tz::TimeZone::system())
        .strftime("%Y-%m-%d %H:%M")
        .to_string()
}

pub(super) fn status_tag(status: ReviewStatus) -> AnyElement {
    let (color, label) = match status {
        ReviewStatus::Open => (ColorName::Blue, t!("reviews.status_open")),
        ReviewStatus::Approved => (ColorName::Green, t!("reviews.status_approved")),
        ReviewStatus::Rejected => (ColorName::Red, t!("reviews.status_rejected")),
        ReviewStatus::Withdrawn => (ColorName::Gray, t!("reviews.status_withdrawn")),
    };
    Tag::color(color)
        .small()
        .rounded_full()
        .child(label.to_string())
        .into_any_element()
}

pub(super) fn review_list_row(
    summary: &ChangeReviewSummary,
    selected: bool,
    on_select: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let accent = cx.theme().accent;
    let hover = accent;
    let selected_press = design::active_selected_bg(cx);
    let wash = design::active_wash(cx);
    let border = subtle_hairline(cx);
    let muted = cx.theme().muted_foreground;
    let id = ElementId::Name(format!("review-row-{}", summary.id).into());
    let rev_text = match summary.merged_revision {
        Some(merged) => format!("r{} → r{merged}", summary.base_revision),
        None => format!("r{}", summary.base_revision),
    };

    div()
        .id(id)
        .w_full()
        .px_2p5()
        .py_2()
        .rounded(px(6.))
        .border_1()
        .border_color(if selected { cx.theme().primary } else { border })
        .when(selected, |row| row.bg(accent))
        .hover(move |row| if selected { row } else { row.bg(hover) })
        .active(move |row| row.bg(if selected { selected_press } else { wash }))
        .on_click(move |_, window, cx| on_select(window, cx))
        .test_support()
        .child(
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap_1p5()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .text_sm()
                                .font_medium()
                                .child(ellipsis_text(summary.title.clone())),
                        )
                        .child(div().flex_none().child(status_tag(summary.status))),
                )
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .text_xs()
                        .text_color(muted)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .child(ellipsis_text(summary.author_name.clone())),
                        )
                        .child(
                            div()
                                .flex_none()
                                .font_features(tabular_nums())
                                .child(format!("{rev_text} · {}", format_time(summary.created_at))),
                        ),
                ),
        )
        .into_any_element()
}

pub(super) fn render_review_summary_header(summary: &ChangeReviewSummary, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let border = subtle_hairline(cx);
    let rev_line = match summary.merged_revision {
        Some(merged) => t!("reviews.meta_merged", rev = merged).to_string(),
        None => t!("reviews.meta_base", rev = summary.base_revision).to_string(),
    };

    v_flex()
        .gap_2()
        .p_3()
        .rounded(px(8.))
        .border_1()
        .border_color(border)
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_base()
                        .font_semibold()
                        .child(summary.title.clone()),
                )
                .child(div().flex_none().child(status_tag(summary.status))),
        )
        .child(
            h_flex()
                .flex_wrap()
                .gap_x_3()
                .gap_y_1()
                .text_xs()
                .text_color(muted)
                .child(t!("reviews.meta_author", name = summary.author_name).to_string())
                .child(div().font_features(tabular_nums()).child(rev_line))
                .child(
                    div()
                        .font_features(tabular_nums())
                        .child(format_time(summary.created_at)),
                )
                .when_some(summary.reviewer_name.as_ref(), |row, reviewer| {
                    row.child(t!("reviews.meta_reviewer", name = reviewer).to_string())
                }),
        )
        .when(!summary.description.trim().is_empty(), |card| {
            card.child(div().text_sm().child(summary.description.clone()))
        })
        .when(!summary.review_note.trim().is_empty(), |card| {
            card.child(
                div()
                    .pt_1()
                    .border_t_1()
                    .border_color(border)
                    .text_xs()
                    .text_color(muted)
                    .child(format!("{}: {}", t!("reviews.note_label"), summary.review_note)),
            )
        })
        .into_any_element()
}

fn render_inline_decision_confirm(
    decision: PendingDecision,
    on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    on_ok: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let (title, description, ok_label) = match decision {
        PendingDecision::Approve => (
            t!("reviews.confirm_approve_title").to_string(),
            t!("reviews.confirm_approve_desc").to_string(),
            t!("reviews.approve_action").to_string(),
        ),
        PendingDecision::Reject => (
            t!("reviews.confirm_reject_title").to_string(),
            t!("reviews.confirm_reject_desc").to_string(),
            t!("reviews.reject_action").to_string(),
        ),
        PendingDecision::Withdraw => (
            t!("reviews.confirm_withdraw_title").to_string(),
            t!("reviews.confirm_withdraw_desc").to_string(),
            t!("reviews.withdraw_action").to_string(),
        ),
    };
    inline_confirm(title, description, None, ok_label, on_cancel, on_ok, cx).into_any_element()
}

pub(super) fn render_review_actions(
    args: ReviewActionsArgs<'_>,
    on_pick: impl Fn(PendingDecision, &mut Window, &mut App) + Clone + 'static,
    on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    on_ok: impl Fn(PendingDecision, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Option<AnyElement> {
    if !args.can_manage && !args.is_author {
        return None;
    }
    let mut panel = v_flex().gap_2();
    if args.can_manage {
        panel = panel.child(
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .child(t!("reviews.note_label").to_string()),
                )
                .child(design::form_input(Input::new(args.note_input))),
        );
    }
    if let Some(decision) = args.confirm {
        panel = panel.child(render_inline_decision_confirm(
            decision,
            on_cancel,
            move |window, cx| on_ok(decision, window, cx),
            cx,
        ));
    } else {
        let on_approve = on_pick.clone();
        let on_reject = on_pick.clone();
        panel = panel.child(
            h_flex()
                .flex_wrap()
                .gap_2()
                .when(args.can_manage, |row| {
                    row.child(
                        Button::new("review-approve")
                            .primary()
                            .disabled(args.busy)
                            .label(t!("reviews.approve_action").to_string())
                            .on_click(move |_, window, cx| on_approve(PendingDecision::Approve, window, cx)),
                    )
                    .child(
                        Button::new("review-reject")
                            .danger()
                            .disabled(args.busy)
                            .label(t!("reviews.reject_action").to_string())
                            .on_click(move |_, window, cx| on_reject(PendingDecision::Reject, window, cx)),
                    )
                })
                .when(args.is_author || args.can_manage, |row| {
                    row.child(
                        Button::new("review-withdraw")
                            .outline()
                            .disabled(args.busy)
                            .label(t!("reviews.withdraw_action").to_string())
                            .on_click(move |_, window, cx| on_pick(PendingDecision::Withdraw, window, cx)),
                    )
                }),
        );
    }
    Some(panel.into_any_element())
}
