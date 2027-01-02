//! Step 8: modal dialog for submitting, diffing, approving, rejecting, and withdrawing
//! lightweight change reviews on shared server projects.

use super::project_diff::ProjectDiffView;
use super::reviews_dialog_parts::{
    PendingDecision, ReviewActionsArgs, render_review_actions, render_review_summary_header, review_list_row,
};
use crate::states::{AppStore, ReviewDetail, ReviewsState, WorkspaceState};
use crate::views::design::{self, subtle_hairline};
use crate::views::fixed_rem::fixed_rem;
use cyberapi_core::AccountId;
use cyberapi_core::reviews::ChangeReviewSummary;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, StyledExt as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Subscription, Window, div, px, rems,
};
use rust_i18n::t;

/// Opens the change reviews dialog for `workspace`; passes `start_submit = true` to open straight into Submit mode.
pub fn open_reviews_dialog(workspace: Entity<WorkspaceState>, start_submit: bool, window: &mut Window, cx: &mut App) {
    let rem = cx.theme().font_size;
    let viewport = window.bounds().size;
    let dialog_width = px(940.).min((viewport.width - px(32.)).max(px(360.)));
    let body_height = px(560.).min((viewport.height - px(160.)).max(px(280.)));

    let reviews = cx.new(|cx| ReviewsState::new(workspace, start_submit, cx));
    let view = cx.new(|cx| ReviewsDialogView::new(reviews, body_height, start_submit, window, cx));

    window.open_dialog(cx, move |dialog, _, cx| {
        crate::views::design::standard_dialog(dialog, cx)
            .title(t!("reviews.title").to_string())
            .w(dialog_width)
            .child(crate::views::dialog_body(fixed_rem(rem, view.clone())))
            .footer(
                DialogFooter::new().child(div().flex_1()).child(
                    div()
                        .flex_none()
                        .child(DialogClose::new().trigger(|button| button.label(t!("common.close").to_string()))),
                ),
            )
            .on_ok(|_, _, _| false)
    });
}

fn current_account_id(cx: &App) -> Option<AccountId> {
    let store = cx.try_global::<AppStore>()?;
    store
        .state()
        .read(cx)
        .me()
        .map(|me| me.account.id.clone())
        .or_else(|| store.server().and_then(|server| server.read(cx).account()))
}

struct ReviewsDialogView {
    reviews: Entity<ReviewsState>,
    title_input: Entity<InputState>,
    desc_input: Entity<InputState>,
    note_input: Entity<InputState>,
    body_height: gpui_kit::Pixels,
    confirming: Option<(String, PendingDecision)>,
    detail_diff: Option<(String, Entity<ProjectDiffView>)>,
    submit_diff: Option<(u64, Entity<ProjectDiffView>)>,
    focus_submit_on_next_render: bool,
    _observe: Subscription,
}

impl ReviewsDialogView {
    fn new(
        reviews: Entity<ReviewsState>,
        body_height: gpui_kit::Pixels,
        start_submit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t!("reviews.form_title_placeholder").to_string()));
        let desc_input = cx
            .new(|cx| InputState::new(window, cx).placeholder(t!("reviews.form_description_placeholder").to_string()));
        let note_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(t!("reviews.note_placeholder").to_string()));

        if start_submit {
            title_input.focus_handle(cx).focus(window, cx);
        }
        let observe = cx.observe(&reviews, |this, reviews, cx| {
            let (detail_to_build, clear_submit, draft_to_build) = {
                let state = reviews.read(cx);
                let detail = state.detail().and_then(|res| res.as_ref().ok()).and_then(|detail| {
                    this.detail_diff
                        .as_ref()
                        .is_none_or(|(id, _)| id != &detail.review.summary.id)
                        .then(|| detail.clone())
                });
                let clear_submit = state.draft().is_none();
                let draft = if this.submit_diff.is_none() {
                    state.draft().and_then(|res| res.as_ref().ok()).map(|snapshot| {
                        (
                            snapshot.base_revision,
                            snapshot
                                .base_config
                                .clone()
                                .unwrap_or_else(|| snapshot.live_server_config.clone()),
                            snapshot.proposed.clone(),
                        )
                    })
                } else {
                    None
                };
                (detail, clear_submit, draft)
            };
            if let Some(detail) = detail_to_build {
                let id = detail.review.summary.id.clone();
                let diff = this.build_detail_diff(&detail, cx);
                this.detail_diff = Some((id, diff));
            }
            if clear_submit {
                this.submit_diff = None;
            } else if let Some((rev, baseline, proposed)) = draft_to_build {
                let diff = cx.new(|cx| {
                    ProjectDiffView::new(baseline, proposed, t!("reviews.no_diff").to_string(), px(320.), cx)
                });
                this.submit_diff = Some((rev, diff));
            }
            cx.notify();
        });

        Self {
            reviews,
            title_input,
            desc_input,
            note_input,
            body_height,
            confirming: None,
            detail_diff: None,
            submit_diff: None,
            focus_submit_on_next_render: start_submit,
            _observe: observe,
        }
    }

    fn build_detail_diff(&self, detail: &ReviewDetail, cx: &mut Context<Self>) -> Entity<ProjectDiffView> {
        let old = detail.old_config.clone();
        let new = detail.review.proposed.clone();
        let height = (self.body_height - px(220.)).max(px(180.));
        cx.new(|cx| ProjectDiffView::new(old, new, t!("reviews.no_diff").to_string(), height, cx))
    }

    fn render_list_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let (can_submit, submit_mode, selected_id, list_snapshot) = {
            let state = self.reviews.read(cx);
            let ws = state.workspace().read(cx);
            (
                ws.editable() && ws.unsynced(),
                state.submit_mode(),
                state.selected_id().map(ToOwned::to_owned),
                state.list().cloned(),
            )
        };
        let border = subtle_hairline(cx);
        let muted = cx.theme().muted_foreground;

        let list_body = match list_snapshot {
            None => div()
                .py_6()
                .text_xs()
                .text_color(muted)
                .child(t!("reviews.loading").to_string())
                .into_any_element(),
            Some(Err(why)) => div()
                .py_4()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(why)
                .into_any_element(),
            Some(Ok(items)) if items.is_empty() => div()
                .py_6()
                .text_xs()
                .text_color(muted)
                .child(t!("reviews.empty").to_string())
                .into_any_element(),
            Some(Ok(items)) => self.render_grouped_rows(&items, selected_id.as_deref(), cx),
        };

        v_flex()
            .w(rems(18.5))
            .max_w(gpui_kit::relative(0.38))
            .flex_none()
            .h_full()
            .min_h_0()
            .gap_2()
            .pr_3()
            .border_r_1()
            .border_color(border)
            .when(can_submit && !submit_mode, |col| {
                col.child(
                    Button::new("reviews-open-submit")
                        .primary()
                        .w_full()
                        .icon(Icons::GitPullRequestCreate)
                        .label(t!("reviews.submit_button").to_string())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.confirming = None;
                            this.submit_diff = None;
                            this.focus_submit_on_next_render = true;
                            this.title_input.update(cx, |input, cx| input.set_value("", window, cx));
                            this.desc_input.update(cx, |input, cx| input.set_value("", window, cx));
                            this.reviews.update(cx, |reviews, cx| reviews.open_submit(cx));
                        })),
                )
            })
            .child(
                div()
                    .id("reviews-list-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(list_body),
            )
            .into_any_element()
    }

    fn render_grouped_rows(
        &self,
        items: &[ChangeReviewSummary],
        selected_id: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open: Vec<&ChangeReviewSummary> = items.iter().filter(|item| item.status.is_open()).collect();
        let closed: Vec<&ChangeReviewSummary> = items.iter().filter(|item| !item.status.is_open()).collect();
        let muted = cx.theme().muted_foreground;

        let mut col = v_flex().gap_2();
        for (title_key, group) in [("reviews.section_open", open), ("reviews.section_closed", closed)] {
            if group.is_empty() {
                continue;
            }
            col = col.child(
                div()
                    .text_xs()
                    .font_medium()
                    .text_color(muted)
                    .child(t!(title_key).to_string()),
            );
            for summary in group {
                let id = summary.id.clone();
                let is_selected = selected_id == Some(summary.id.as_str());
                let reviews = self.reviews.clone();
                let view = cx.entity().downgrade();
                col = col.child(review_list_row(
                    summary,
                    is_selected,
                    move |_, cx| {
                        let id_for_view = id.clone();
                        let _ = view.update(cx, |this, _| {
                            this.confirming = None;
                        });
                        reviews.update(cx, |reviews, cx| reviews.select(id_for_view, cx));
                    },
                    cx,
                ));
            }
        }
        col.into_any_element()
    }

    fn render_submit_diff(&self, cx: &App) -> AnyElement {
        let state = self.reviews.read(cx);
        let muted = cx.theme().muted_foreground;
        match state.draft() {
            None => div()
                .py_4()
                .text_xs()
                .text_color(muted)
                .child(t!("reviews.preparing_diff").to_string())
                .into_any_element(),
            Some(Err(why)) => div()
                .py_4()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(why.clone())
                .into_any_element(),
            Some(Ok(snapshot)) => v_flex()
                .gap_2()
                .when(snapshot.local_only_count > 0, |col| {
                    col.child(
                        div()
                            .px_2p5()
                            .py_1p5()
                            .rounded(px(6.))
                            .bg(cx.theme().secondary)
                            .text_xs()
                            .text_color(muted)
                            .child(t!("reviews.local_only_excluded", count = snapshot.local_only_count).to_string()),
                    )
                })
                .children(self.submit_diff.as_ref().map(|(_, diff)| diff.clone()))
                .into_any_element(),
        }
    }

    fn render_submit_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.reviews.read(cx);
        let busy = state.busy();
        let ready = matches!(state.draft(), Some(Ok(_)));
        let has_list = state
            .list()
            .is_some_and(|res| res.as_ref().is_ok_and(|items| !items.is_empty()));

        let form = v_flex()
            .id("reviews-submit-pane")
            .gap_3()
            .child(
                div()
                    .text_base()
                    .font_semibold()
                    .child(t!("reviews.submit_title").to_string()),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_medium()
                            .child(t!("reviews.form_title").to_string()),
                    )
                    .child(design::form_input(Input::new(&self.title_input))),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_medium()
                            .child(t!("reviews.form_description").to_string()),
                    )
                    .child(design::form_input(Input::new(&self.desc_input))),
            )
            .child(
                h_flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .when(has_list, |row| {
                        row.child(
                            Button::new("review-submit-cancel")
                                .outline()
                                .disabled(busy)
                                .label(t!("common.cancel").to_string())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.reviews.update(cx, |reviews, cx| reviews.cancel_submit(cx));
                                })),
                        )
                    })
                    .child(
                        Button::new("review-submit-confirm")
                            .primary()
                            .disabled(!ready || busy)
                            .loading(busy)
                            .label(t!("reviews.submit_confirm").to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                let title = this.title_input.read(cx).value().to_string();
                                let desc = this.desc_input.read(cx).value().to_string();
                                this.reviews.update(cx, |reviews, cx| reviews.submit(title, desc, cx));
                            })),
                    ),
            )
            .child(self.render_submit_diff(cx));

        v_flex()
            .id("reviews-submit-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(form)
            .into_any_element()
    }

    fn render_empty_detail(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.reviews.read(cx);
        let ws = state.workspace().read(cx);
        let can_submit = ws.editable() && ws.unsynced();
        v_flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .justify_center()
            .gap_3()
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .px_4()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .text_center()
                    .child(t!("reviews.empty_detail").to_string()),
            )
            .when(can_submit, |col| {
                col.child(
                    Button::new("review-empty-submit")
                        .primary()
                        .icon(Icons::GitPullRequestCreate)
                        .label(t!("reviews.submit_button").to_string())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.submit_diff = None;
                            this.focus_submit_on_next_render = true;
                            this.title_input.update(cx, |input, cx| input.set_value("", window, cx));
                            this.desc_input.update(cx, |input, cx| input.set_value("", window, cx));
                            this.reviews.update(cx, |reviews, cx| reviews.open_submit(cx));
                        })),
                )
            })
            .into_any_element()
    }

    fn build_detail_actions(&self, summary: &ChangeReviewSummary, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !summary.status.is_open() {
            return None;
        }
        let state = self.reviews.read(cx);
        let can_manage = state.workspace().read(cx).collection().role.can_manage();
        let is_author = current_account_id(cx).is_some_and(|me| me == summary.author_id);
        let busy = state.busy();
        let confirm = self
            .confirming
            .as_ref()
            .filter(|(id, _)| id == &summary.id)
            .map(|(_, decision)| *decision);

        let review_id = summary.id.clone();
        let id_pick = review_id.clone();
        let view_pick = cx.entity().downgrade();
        let view_cancel = cx.entity().downgrade();
        let view_ok = cx.entity().downgrade();
        render_review_actions(
            ReviewActionsArgs {
                can_manage,
                is_author,
                busy,
                confirm,
                note_input: &self.note_input,
            },
            move |decision, _, cx| {
                let id = id_pick.clone();
                let _ = view_pick.update(cx, |this, cx| {
                    this.confirming = Some((id, decision));
                    cx.notify();
                });
            },
            move |_, cx| {
                let _ = view_cancel.update(cx, |this, cx| {
                    this.confirming = None;
                    cx.notify();
                });
            },
            move |decision, _, cx| {
                let id = review_id.clone();
                let _ = view_ok.update(cx, |this, cx| {
                    let note = this.note_input.read(cx).value().to_string();
                    this.confirming = None;
                    this.reviews.update(cx, |reviews, cx| match decision {
                        PendingDecision::Approve => reviews.approve(id, note, cx),
                        PendingDecision::Reject => reviews.reject(id, note, cx),
                        PendingDecision::Withdraw => reviews.withdraw(id, cx),
                    });
                });
            },
            cx,
        )
    }

    fn render_detail_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(detail_res) = self.reviews.read(cx).detail() else {
            return self.render_empty_detail(cx);
        };
        let detail = match detail_res {
            Ok(detail) => detail.clone(),
            Err(why) => {
                return div()
                    .flex_1()
                    .min_w_0()
                    .py_6()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(why.clone())
                    .into_any_element();
            }
        };
        let summary = &detail.review.summary;
        let actions = self.build_detail_actions(summary, cx);
        let diff_el = self
            .detail_diff
            .as_ref()
            .filter(|(id, _)| id == &summary.id)
            .map(|(_, diff)| diff.clone().into_any_element());

        v_flex()
            .id("reviews-detail-scroll")
            .flex_1()
            .min_w_0()
            .min_h_0()
            .gap_3()
            .overflow_y_scrollbar()
            .child(render_review_summary_header(summary, cx))
            .children(actions)
            .children(diff_el)
            .into_any_element()
    }
}

impl Render for ReviewsDialogView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.focus_submit_on_next_render {
            self.focus_submit_on_next_render = false;
            self.title_input.focus_handle(cx).focus(window, cx);
        }
        let error = self.reviews.read(cx).error().map(ToOwned::to_owned);
        let submit_mode = self.reviews.read(cx).submit_mode();
        let right = if submit_mode {
            self.render_submit_pane(cx)
        } else {
            self.render_detail_pane(cx)
        };

        v_flex()
            .h(self.body_height)
            .min_h_0()
            .gap_2p5()
            .when_some(error, |root, message| {
                root.child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(cx.theme().danger)
                        .text_xs()
                        .text_color(cx.theme().danger)
                        .child(div().flex_1().min_w_0().child(message))
                        .child(
                            design::compact_icon_button(Button::new("review-error-dismiss").ghost())
                                .label("×")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.reviews.update(cx, |reviews, cx| reviews.clear_error(cx));
                                })),
                        ),
                )
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .gap_3()
                    .child(self.render_list_pane(cx))
                    .child(right),
            )
    }
}

#[cfg(test)]
#[path = "reviews_dialog_tests.rs"]
mod tests;
