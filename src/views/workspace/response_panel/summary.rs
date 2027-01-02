//! Response summary header: status/timing/assertion pills, AI actions,
//! code copy menu, and history trigger.

use super::history::{HistoryRow, build_history_menu};
use super::shows_events;
use crate::json_view_local::JsonView;
use crate::states::{ApiState, AppStore};
use cyberapi_core::code::CodeTarget;
use cyberapi_core::grpc::GrpcStatus;
use cyberapi_core::model::HttpMethod;
use cyberapi_core::response::{HttpResponse, StatusLevel, format_duration, format_size, status_level, status_text};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _, Size, StyledExt as _,
    WindowExt as _, h_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, ClipboardItem, Context, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, WeakEntity, Window, div, px, rems,
};
use rust_i18n::t;

/// Responsive breakpoints (in column `rem` units) for the response summary bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SummaryLayout {
    pub(super) compact_assertions: bool,
    pub(super) tight_bar: bool,
    pub(super) ultra_tight: bool,
    pub(super) compact_restore: bool,
}

impl SummaryLayout {
    #[cfg(test)]
    pub(super) fn for_rems(col_rems: f32) -> Self {
        Self::for_panel(col_rems * 18.0, 18.0)
    }

    /// Computes responsive collapse thresholds using both `rem`-relative and
    /// physical pixel widths (since right-side icon buttons keep a `26px` floor
    /// even at `12px` UI font size).
    pub(super) fn for_panel(col_px: f32, rem_px: f32) -> Self {
        let col_rems = col_px / rem_px.max(12.0);
        Self {
            compact_assertions: col_rems < 26.0 || col_px < 440.0,
            tight_bar: col_rems < 21.5 || col_px < 360.0,
            ultra_tight: col_rems < 16.0 || col_px < 260.0,
            compact_restore: col_rems < 28.0 || col_px < 460.0,
        }
    }

    pub(super) fn action_size(self) -> Size {
        if self.tight_bar { Size::XSmall } else { Size::Small }
    }
}

impl super::ResponsePanel {
    pub(super) fn render_summary(
        &self,
        response: Option<&HttpResponse>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let layout = SummaryLayout::for_panel(
            self.column_slot.width_px(window, cx),
            f32::from(window.rem_size()).max(12.0),
        );
        let status = self.render_summary_status(response, layout, cx);
        let actions = self.render_summary_actions(response, layout, cx);

        h_flex()
            .gap_1()
            .when(layout.tight_bar, |bar| bar.px_2())
            .when(!layout.tight_bar, |bar| bar.px_3())
            .min_h(px(44.))
            .items_center()
            .overflow_hidden()
            .border_b_1()
            .border_color(crate::views::design::subtle_hairline(cx))
            .child(
                div()
                    .id("response-summary-status")
                    .flex_1()
                    .flex_basis(px(0.))
                    .min_w_0()
                    .overflow_hidden()
                    .test_support()
                    .child(status),
            )
            .child(actions)
            .into_any_element()
    }

    fn render_summary_status(
        &self,
        response: Option<&HttpResponse>,
        layout: SummaryLayout,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let api = self.api.read(cx);
        match (api.sending_since(), response) {
            (Some(started), _) => self.render_sending_status(started, layout, cx),
            (None, Some(response)) => self.render_response_status(response, layout, cx),
            (None, None) => div().into_any_element(),
        }
    }

    fn render_sending_status(&self, started: web_time::Instant, layout: SummaryLayout, cx: &App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        // An event stream coming: its status, how much of it, whether it is being stopped.
        let live = self
            .api
            .read(cx)
            .live()
            .map(|live| (live.status, live.events.len(), live.body.len(), live.stopping));
        let text = match live {
            Some((.., true)) => t!("response.stream_stopping").to_string(),
            Some((_, events, size, false)) => format!(
                "{} · {} · {}",
                crate::i18n::counted("response.events_count", events),
                format_size(size as u64),
                super::super::waited(started, true)
            ),
            None => format!("{} {}", t!("response.sending"), super::super::waited(started, false)),
        };
        h_flex()
            .gap_2()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .font_features(crate::views::design::tabular_nums())
            .when_some(live.filter(|(status, ..)| *status > 0), |this, (status, ..)| {
                let full = format!("{status} {}", status_text(status));
                let (label, tip) = if layout.tight_bar {
                    (status.to_string(), Some(full))
                } else {
                    (full, None)
                };
                this.child(status_pill(
                    "response-live-status",
                    label,
                    tip,
                    status_color(status, cx),
                ))
            })
            .child(div().flex_none().child(Spinner::new().small()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_sm()
                    .text_color(muted)
                    .child(crate::views::ellipsis_text(text)),
            )
            .into_any_element()
    }

    fn render_response_status(&self, response: &HttpResponse, layout: SummaryLayout, cx: &App) -> AnyElement {
        let show_inline_size = !layout.tight_bar;
        let show_inline_latency = !layout.ultra_tight;
        let muted = cx.theme().muted_foreground;
        let (status_label, status_tip_base, status_fg) = status_badge_content(response, layout.tight_bar, cx);
        // F7.2: the size, and how much smaller it came. A request
        // that failed has no answer to measure.
        let size = response.status.map(|_| match response.compression() {
            Some((wire, percent)) => format!(
                "{} ({})",
                body_size(response),
                t!("response.compressed", size = format_size(wire), percent = percent)
            ),
            None => body_size(response),
        });
        // A1 + A5: combined declarative assertions + `pm.test` checks.
        let (passed, total) = self.api.read(cx).combined_test_tally(cx);
        let assertion_label = (total > 0).then(|| t!("assertions.passed", passed = passed, total = total).to_string());
        let checked = (!layout.ultra_tight && total > 0)
            .then(|| self.render_assertion_badge(passed, total, layout.compact_assertions, cx));
        let latency_text = format_duration(response.latency);
        let status_tip = if layout.ultra_tight {
            let mut parts = vec![
                status_tip_base.unwrap_or_else(|| status_label.clone()),
                latency_text.clone(),
            ];
            if let Some(size) = &size {
                parts.push(size.clone());
            }
            if let Some(assertions) = &assertion_label {
                parts.push(assertions.clone());
            }
            Some(parts.join(" · "))
        } else {
            status_tip_base
        };
        let status = status_pill("response-status", status_label, status_tip, status_fg);
        let latency_tip = (!show_inline_size)
            .then(|| size.as_ref().map(|size| format!("{latency_text} · {size}")))
            .flatten();

        h_flex()
            .when(layout.tight_bar, |row| row.gap_1p5())
            .when(!layout.tight_bar, |row| row.gap_2())
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .text_sm()
            .font_features(crate::views::design::tabular_nums())
            .child(status)
            .when(show_inline_latency, |row| {
                row.child(
                    div()
                        .id("response-latency")
                        .min_w_0()
                        .overflow_hidden()
                        .when(!layout.tight_bar, |el| el.flex_none())
                        .text_color(muted)
                        .when_some(latency_tip, |el, tip| {
                            el.tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                            })
                        })
                        .test_support()
                        .child(crate::views::ellipsis_text(latency_text)),
                )
            })
            .children(show_inline_size.then_some(size).flatten().map(|size| {
                let tip = size.clone();
                div()
                    .id("response-size")
                    .min_w_0()
                    .overflow_hidden()
                    .text_color(muted)
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                    })
                    .test_support()
                    .child(crate::views::ellipsis_text(size))
            }))
            .children(checked)
            .into_any_element()
    }

    fn render_assertion_badge(&self, passed: usize, total: usize, compact: bool, cx: &App) -> AnyElement {
        let color = if passed == total {
            cx.theme().green
        } else {
            cx.theme().danger
        };
        let label = t!("assertions.passed", passed = passed, total = total).to_string();
        let tip = label.clone();
        let (workspace, api) = (self.workspace.downgrade(), self.api.clone());
        div()
            .id("response-assertions")
            .min_w_0()
            .max_w_full()
            .overflow_hidden()
            .rounded_full()
            .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
            .active({
                let wash = crate::views::design::active_wash(cx);
                move |style| style.bg(wash)
            })
            .on_click(move |_, _, cx| {
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.set_tab(&api, cyberapi_core::prefs::RequestTab::Assertions, cx)
                });
            })
            .test_support()
            .child(assertion_pill(passed, total, label, compact, color))
            .into_any_element()
    }

    fn render_summary_actions(
        &self,
        response: Option<&HttpResponse>,
        layout: SummaryLayout,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let api = self.api.read(cx);
        let sending = api.sending_since().is_some();
        let editable = api.editable();
        let can_restore = !sending && api.can_restore_shown_request();
        let filterable = !sending
            && response.is_some_and(|response| !shows_events(response))
            && self.shown_json(cx)
            && self.response_view(cx) != JsonView::Raw;
        let searchable = self.searchable_editor(cx).is_some();

        // #63: finding text in the shown editor, and narrowing a JSON
        // body in Pretty and Tree. Here, not by the view switch: the
        // tab bar has no room left.
        h_flex()
            .flex_none()
            .when(layout.tight_bar, |row| row.gap_0p5())
            .when(!layout.tight_bar, |row| row.gap_1())
            .items_center()
            .when(can_restore, |this| {
                let button = Button::new("response-restore")
                    .secondary()
                    .small()
                    .compact()
                    .icon(gpui_kit::assets::IconName::Undo2)
                    .tooltip(t!("response.restore_request_tooltip").to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.api.update(cx, |api, cx| api.restore_shown_request(cx));
                    }));
                this.child(if layout.compact_restore {
                    button
                } else {
                    button.label(t!("response.restore_request").to_string())
                })
            })
            .when(searchable, |this| {
                this.child(
                    action_button("response-search", layout)
                        .icon(IconName::Search)
                        .selected(self.searching)
                        .tooltip_with_action(
                            t!("response.search").to_string(),
                            &gpui_kit::component::input::Search,
                            Some("Input"),
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_search(window, cx))),
                )
            })
            .when(filterable, |this| {
                this.child(
                    action_button("response-filter", layout)
                        .icon(gpui_kit::assets::IconName::Funnel)
                        .selected(self.filtering)
                        .tooltip(t!("response.filter").to_string())
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_filter(window, cx))),
                )
            })
            .child(
                action_button("response-copy-markdown", layout)
                    .icon(gpui_kit::assets::IconName::BookOpen)
                    .tooltip(t!("docs.copy_markdown").to_string())
                    .on_click(cx.listener(|this, _, window, cx| {
                        let md = {
                            let api = this.api.read(cx);
                            this.workspace.read(cx).export_api_markdown(api.api(), api.request())
                        };
                        cx.write_to_clipboard(ClipboardItem::new_string(md));
                        window.push_notification(Notification::success(t!("docs.markdown_copied").to_string()), cx);
                    })),
            )
            .child(self.render_code_copy_button(layout, cx))
            .children(self.render_ai_button(sending, editable, layout, cx))
            .child(self.render_history_button(response, editable, can_restore, layout, cx))
            .into_any_element()
    }

    fn render_code_copy_button(&self, layout: SummaryLayout, cx: &mut Context<Self>) -> AnyElement {
        let button = action_button("response-curl", layout).icon(gpui_kit::assets::IconName::Terminal);
        // A gRPC call is a grpcurl command; any other request is
        // offered in every client's code (#69).
        if self.api.read(cx).request().method == HttpMethod::Grpc {
            button
                .tooltip(t!("response.copy_grpcurl").to_string())
                .on_click(
                    cx.listener(|this, _, _, cx| this.api.update(cx, |api, cx| api.copy_code(CodeTarget::Curl, cx))),
                )
                .into_any_element()
        } else {
            let api = self.api.downgrade();
            button
                .tooltip(t!("response.copy_as").to_string())
                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| code_menu(menu, &api))
                .into_any_element()
        }
    }

    fn render_history_button(
        &self,
        response: Option<&HttpResponse>,
        editable: bool,
        can_restore: bool,
        layout: SummaryLayout,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let api = self.api.read(cx);
        let today = jiff::ZonedDateTime::now().date();
        let entries: Vec<HistoryRow> = api
            .responses()
            .iter()
            .map(|response| HistoryRow::of(response, today, cx))
            .collect();
        let history_empty = api.responses().is_empty();
        let shown_id = response.map(|r| r.id.clone());
        let this = cx.entity().downgrade();
        let history_menu = move |menu: PopupMenu, _: &mut Window, _: &mut Context<PopupMenu>| {
            build_history_menu(this.clone(), &entries, shown_id.as_deref(), editable, can_restore, menu)
        };
        action_button("response-history", layout)
            .icon(gpui_kit::assets::IconName::Clock)
            .tooltip(t!("response.history").to_string())
            .disabled(history_empty)
            .dropdown_menu_with_anchor(Anchor::TopRight, history_menu)
            .into_any_element()
    }

    fn render_ai_button(&self, sending: bool, editable: bool, layout: SummaryLayout, cx: &App) -> Option<AnyElement> {
        if sending {
            return None;
        }
        let shown = self.api.read(cx).shown_response().cloned()?;
        let cid = self.workspace.read(cx).collection().id.clone();
        AppStore::global(cx).ai_route_for(Some(&cid), cx)?;
        let is_error = shown.error.is_some()
            || shown.status.is_some_and(|s| s >= 400)
            || shown.grpc_status().is_some_and(|g| g.code != 0);
        let has_status = shown.status.is_some();

        let base = |id: &'static str| action_button(id, layout).icon(gpui_kit::assets::IconName::WandSparkles);
        if is_error && editable && has_status {
            let (ws, api) = (self.workspace.clone(), self.api.clone());
            Some(
                base("response-ai")
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                        let (ws1, api1, resp1) = (ws.clone(), api.clone(), shown.clone());
                        let (ws2, api2, resp2) = (ws.clone(), api.clone(), shown.clone());
                        menu.item(PopupMenuItem::new(t!("ai.explain_error").to_string()).on_click(
                            move |_, window, cx| {
                                super::super::ai_actions::open_explain_error(
                                    ws1.clone(),
                                    api1.clone(),
                                    Some(resp1.clone()),
                                    None,
                                    window,
                                    cx,
                                );
                            },
                        ))
                        .item(
                            PopupMenuItem::new(t!("ai.generate_assertions").to_string()).on_click(
                                move |_, window, cx| {
                                    super::super::ai_actions::open_generate_assertions(
                                        ws2.clone(),
                                        api2.clone(),
                                        resp2.clone(),
                                        window,
                                        cx,
                                    );
                                },
                            ),
                        )
                    })
                    .into_any_element(),
            )
        } else if is_error {
            let (ws, api, resp) = (self.workspace.clone(), self.api.clone(), shown);
            Some(
                base("response-ai-explain")
                    .tooltip(t!("ai.explain_error").to_string())
                    .on_click(move |_, window, cx| {
                        super::super::ai_actions::open_explain_error(
                            ws.clone(),
                            api.clone(),
                            Some(resp.clone()),
                            None,
                            window,
                            cx,
                        );
                    })
                    .into_any_element(),
            )
        } else if editable && has_status {
            let (ws, api, resp) = (self.workspace.clone(), self.api.clone(), shown);
            Some(
                base("response-ai-assert")
                    .tooltip(t!("ai.generate_assertions").to_string())
                    .on_click(move |_, window, cx| {
                        super::super::ai_actions::open_generate_assertions(
                            ws.clone(),
                            api.clone(),
                            resp.clone(),
                            window,
                            cx,
                        );
                    })
                    .into_any_element(),
            )
        } else {
            None
        }
    }
}

/// #69: an item for each client a request is copied as, cURL first; B6:
/// in their groups, a line between.
fn code_menu(menu: PopupMenu, api: &WeakEntity<ApiState>) -> PopupMenu {
    CodeTarget::GROUPS.iter().enumerate().fold(menu, |menu, (at, group)| {
        let menu = if at == 0 { menu } else { menu.separator() };
        group.iter().fold(menu, |menu, &target| {
            let api = api.clone();
            menu.item(PopupMenuItem::new(target.label()).on_click(move |_, _, cx| {
                let _ = api.update(cx, |api, cx| api.copy_code(target, cx));
            }))
        })
    })
}

/// F7.2: how big the body is — as it came, or as it was decoded from a
/// compressed one.
pub(super) fn status_color(status: u16, cx: &App) -> Hsla {
    let theme = cx.theme();
    match status_level(status) {
        StatusLevel::Success => theme.success,
        StatusLevel::Redirect => theme.info,
        StatusLevel::ClientError => theme.warning,
        StatusLevel::ServerError => theme.danger,
    }
}

/// A gRPC call's status in its colour: OK green, one the caller can mend
/// (an argument, a permission, what is not found) yellow, the server's red.
pub(super) fn grpc_color(status: &GrpcStatus, cx: &App) -> Hsla {
    let theme = cx.theme();
    match status.code {
        0 => theme.success,
        1 | 3 | 5 | 6 | 7 | 9 | 11 | 16 => theme.warning,
        _ => theme.danger,
    }
}

pub(super) fn body_size(response: &HttpResponse) -> String {
    match response.compression() {
        Some(_) => format_size(response.decoded_len()),
        None => format_size(response.size()),
    }
}

pub(super) fn status_badge_content(response: &HttpResponse, compact: bool, cx: &App) -> (String, Option<String>, Hsla) {
    match (response.grpc_status(), response.status) {
        (Some(grpc), _) => {
            let full = format!("{} {}", grpc.code, grpc.name());
            let label = if compact { grpc.code.to_string() } else { full.clone() };
            (label, compact.then_some(full), grpc_color(&grpc, cx))
        }
        (None, Some(code)) => {
            let full = format!("{code} {}", status_text(code));
            let label = if compact { code.to_string() } else { full.clone() };
            (label, compact.then_some(full), status_color(code, cx))
        }
        (None, None) => (t!("response.failed").to_string(), None, cx.theme().danger),
    }
}

fn action_button(id: &'static str, layout: SummaryLayout) -> Button {
    Button::new(id)
        .ghost()
        .with_size(layout.action_size())
        .when(!layout.tight_bar, |btn| {
            btn.min_w(crate::views::design::COMPACT_ACTION_MIN)
                .min_h(crate::views::design::COMPACT_ACTION_MIN)
        })
}

/// A status badge in its colour; truncates cleanly rather than slicing mid-glyph
/// when ultra-narrow.
pub(super) fn status_pill(id: &'static str, text: String, tooltip: Option<String>, color: Hsla) -> AnyElement {
    h_flex()
        .id(id)
        .flex_none()
        .max_w_full()
        .overflow_hidden()
        .min_h(px(24.))
        .h(rems(1.65))
        .px_2()
        .items_center()
        .rounded_full()
        .bg(color.opacity(0.16))
        .font_semibold()
        .text_color(color)
        .when_some(tooltip, |el, tip| {
            el.tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx))
        })
        .test_support()
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .child(crate::views::ellipsis_text(text)),
        )
        .into_any_element()
}

/// Assertion summary pill: keeps the full `"Assertions N/M"` label on wide
/// panes and switches to a vector icon + `"N/M"` count when the column is narrow.
pub(super) fn assertion_pill(passed: usize, total: usize, label: String, compact: bool, color: Hsla) -> AnyElement {
    let icon = if passed == total {
        IconName::Check
    } else {
        IconName::Close
    };
    h_flex()
        .min_w_0()
        .max_w_full()
        .overflow_hidden()
        .min_h(px(24.))
        .h(rems(1.65))
        .when(compact, |el| {
            el.px_1p5()
                .gap_1()
                .child(Icon::new(icon).xsmall().flex_none().text_color(color))
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .child(crate::views::ellipsis_text(format!("{passed}/{total}"))),
                )
        })
        .when(!compact, |el| {
            el.px_2().child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .child(crate::views::ellipsis_text(label)),
            )
        })
        .items_center()
        .rounded_full()
        .bg(color.opacity(0.16))
        .font_semibold()
        .text_color(color)
        .into_any_element()
}
