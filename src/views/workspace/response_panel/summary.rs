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
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _, StyledExt as _, WindowExt as _,
    h_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, ClipboardItem, Context, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div, px,
};
use rust_i18n::t;

impl super::ResponsePanel {
    pub(super) fn render_summary(
        &self,
        response: Option<&HttpResponse>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let col_rems = self.column_slot.width_rems(window, cx);
        let compact_assertions = col_rems < 26.0;
        let tight_bar = col_rems < 21.5;
        let compact_restore = col_rems < 28.0;
        let status = self.render_summary_status(response, compact_assertions, tight_bar, cx);
        let actions = self.render_summary_actions(response, compact_restore, cx);

        h_flex()
            .gap_1()
            .when(tight_bar, |bar| bar.px_2())
            .when(!tight_bar, |bar| bar.px_3())
            .min_h(px(44.))
            .items_center()
            .overflow_hidden()
            .border_b_1()
            .border_color(crate::views::design::subtle_hairline(cx))
            .child(
                div()
                    .flex_1()
                    .flex_basis(px(0.))
                    .min_w_0()
                    .overflow_hidden()
                    .child(status),
            )
            .child(actions)
            .into_any_element()
    }

    fn render_summary_status(
        &self,
        response: Option<&HttpResponse>,
        compact_assertions: bool,
        tight_bar: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let api = self.api.read(cx);
        match (api.sending_since(), response) {
            (Some(started), _) => self.render_sending_status(started, cx),
            (None, Some(response)) => self.render_response_status(response, compact_assertions, tight_bar, cx),
            (None, None) => div().into_any_element(),
        }
    }

    fn render_sending_status(&self, started: web_time::Instant, cx: &App) -> AnyElement {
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
                this.child(pill(
                    format!("{status} {}", status_text(status)),
                    status_color(status, cx),
                ))
            })
            .child(Spinner::new().small())
            .child(div().min_w_0().truncate().text_sm().text_color(muted).child(text))
            .into_any_element()
    }

    fn render_response_status(
        &self,
        response: &HttpResponse,
        compact_assertions: bool,
        tight_bar: bool,
        cx: &App,
    ) -> AnyElement {
        let show_inline_size = !tight_bar;
        let muted = cx.theme().muted_foreground;
        // A gRPC call's own status, where it gave one.
        let shown = match (response.grpc_status(), response.status) {
            (Some(grpc), _) => Some((format!("{} {}", grpc.code, grpc.name()), grpc_color(&grpc, cx))),
            (None, Some(code)) => Some((format!("{code} {}", status_text(code)), status_color(code, cx))),
            (None, None) => None,
        };
        let status = match shown {
            Some((text, color)) => pill(text, color),
            None => pill(t!("response.failed").to_string(), cx.theme().danger),
        };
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
        let (passed, total) = self.api.read(cx).combined_test_tally();
        let checked = (total > 0).then(|| self.render_assertion_badge(passed, total, compact_assertions, cx));
        let latency_text = format_duration(response.latency);
        let latency_tip = (!show_inline_size)
            .then(|| size.as_ref().map(|size| format!("{latency_text} · {size}")))
            .flatten();

        h_flex()
            .when(tight_bar, |row| row.gap_1p5())
            .when(!tight_bar, |row| row.gap_2())
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .text_sm()
            .font_features(crate::views::design::tabular_nums())
            .child(status)
            .child(
                div()
                    .id("response-latency")
                    .flex_none()
                    .whitespace_nowrap()
                    .text_color(muted)
                    .when_some(latency_tip, |el, tip| {
                        el.tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                        })
                    })
                    .child(latency_text),
            )
            .children(show_inline_size.then_some(size).flatten().map(|size| {
                let tip = size.clone();
                div()
                    .id("response-size")
                    .min_w_0()
                    .truncate()
                    .text_color(muted)
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                    })
                    .child(size)
            }))
            .children(checked)
            .into_any_element()
    }

    fn render_assertion_badge(
        &self,
        passed: usize,
        total: usize,
        compact: bool,
        cx: &App,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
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
            .overflow_hidden()
            .rounded_full()
            .cursor_pointer()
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
            .child(assertion_pill(passed, total, label, compact, color))
    }

    fn render_summary_actions(
        &self,
        response: Option<&HttpResponse>,
        compact_restore: bool,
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
            .gap_0p5()
            .items_center()
            .when(can_restore, |this| {
                let button = Button::new("response-restore")
                    .secondary()
                    .xsmall()
                    .compact()
                    .icon(gpui_kit::assets::IconName::Undo2)
                    .tooltip(t!("response.restore_request_tooltip").to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.api.update(cx, |api, cx| api.restore_shown_request(cx));
                    }));
                this.child(if compact_restore {
                    button
                } else {
                    button.label(t!("response.restore_request").to_string())
                })
            })
            .when(searchable, |this| {
                this.child(
                    Button::new("response-search")
                        .ghost()
                        .small()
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
                    Button::new("response-filter")
                        .ghost()
                        .small()
                        .icon(gpui_kit::assets::IconName::Funnel)
                        .selected(self.filtering)
                        .tooltip(t!("response.filter").to_string())
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_filter(window, cx))),
                )
            })
            .child(
                Button::new("response-copy-markdown")
                    .ghost()
                    .small()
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
            .child(self.render_code_copy_button(cx))
            .children(self.render_ai_button(sending, editable, cx))
            .child(self.render_history_button(response, editable, can_restore, cx))
            .into_any_element()
    }

    fn render_code_copy_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let button = Button::new("response-curl")
            .ghost()
            .small()
            .icon(gpui_kit::assets::IconName::Terminal);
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
        Button::new("response-history")
            .ghost()
            .small()
            .icon(gpui_kit::assets::IconName::Clock)
            .tooltip(t!("response.history").to_string())
            .disabled(history_empty)
            .dropdown_menu_with_anchor(Anchor::TopRight, history_menu)
            .into_any_element()
    }

    fn render_ai_button(&self, sending: bool, editable: bool, cx: &App) -> Option<AnyElement> {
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

        if is_error && editable && has_status {
            let (ws, api) = (self.workspace.clone(), self.api.clone());
            Some(
                Button::new("response-ai")
                    .ghost()
                    .small()
                    .icon(gpui_kit::assets::IconName::WandSparkles)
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
                Button::new("response-ai-explain")
                    .ghost()
                    .small()
                    .icon(gpui_kit::assets::IconName::WandSparkles)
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
                Button::new("response-ai-assert")
                    .ghost()
                    .small()
                    .icon(gpui_kit::assets::IconName::WandSparkles)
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

/// A status in its colour.
fn pill(text: String, color: Hsla) -> AnyElement {
    h_flex()
        .flex_none()
        .h(px(22.))
        .px_2()
        .items_center()
        .whitespace_nowrap()
        .rounded_full()
        .bg(color.opacity(0.16))
        .font_semibold()
        .text_color(color)
        .child(text)
        .into_any_element()
}

/// Assertion summary pill: keeps the full `"Assertions N/M"` label on wide
/// panes and switches to a vector icon + `"N/M"` count when the column is narrow.
fn assertion_pill(passed: usize, total: usize, label: String, compact: bool, color: Hsla) -> AnyElement {
    if compact {
        let icon = if passed == total {
            IconName::Check
        } else {
            IconName::Close
        };
        h_flex()
            .min_w_0()
            .max_w_full()
            .overflow_hidden()
            .h(px(22.))
            .px_1p5()
            .gap_1()
            .items_center()
            .rounded_full()
            .bg(color.opacity(0.16))
            .font_semibold()
            .text_color(color)
            .child(Icon::new(icon).xsmall().flex_none().text_color(color))
            .child(div().min_w_0().truncate().child(format!("{passed}/{total}")))
            .into_any_element()
    } else {
        h_flex()
            .min_w_0()
            .max_w_full()
            .overflow_hidden()
            .h(px(22.))
            .px_2()
            .items_center()
            .rounded_full()
            .bg(color.opacity(0.16))
            .font_semibold()
            .text_color(color)
            .child(div().min_w_0().truncate().child(label))
            .into_any_element()
    }
}
