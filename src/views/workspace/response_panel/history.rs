//! Response history row formatting, history dropdown menu, and Keep Example dialog.

use super::summary::{body_size, grpc_color, status_color};
use crate::states::ApiState;
use cyberapi_core::model::HttpMethod;
use cyberapi_core::response::{HttpResponse, format_duration, status_text};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{App, Entity, Hsla, IntoElement, ParentElement as _, Styled as _, WeakEntity, Window, div, px, rems};
use rust_i18n::t;

/// A history entry as the menu lists it, and the project's recent list (D4).
#[derive(Clone)]
pub(crate) struct HistoryRow {
    pub(crate) id: String,
    color: Hsla,
    status: String,
    measures: String,
    when: String,
    method: HttpMethod,
    path: String,
}

impl HistoryRow {
    /// Its status in its colour, how long it took, how big it was, when.
    pub(crate) fn of(response: &HttpResponse, today: jiff::civil::Date, cx: &App) -> Self {
        let (status, color) = match (response.grpc_status(), response.status) {
            (Some(grpc), _) => (grpc.code.to_string(), grpc_color(&grpc, cx)),
            (None, Some(code)) => (code.to_string(), status_color(code, cx)),
            (None, None) => (t!("response.failed").to_string(), cx.theme().danger),
        };
        let at = response.created_at.in_zone(&jiff::tz::TimeZone::system());
        let when = if at.date() == today {
            at.strftime("%H:%M:%S")
        } else {
            at.strftime("%m-%d %H:%M")
        };
        // A failure has no size: only how long it took to fail.
        let measures = match response.status {
            Some(_) => format!("{} · {}", format_duration(response.latency), body_size(response)),
            None => format_duration(response.latency),
        };
        HistoryRow {
            id: response.id.clone(),
            color,
            status,
            measures,
            when: when.to_string(),
            method: response.request.method,
            path: response.sent_path(),
        }
    }

    /// Plain-text summary for assistive technologies when used inside `PopupMenuItem::element`.
    pub(super) fn accessibility_label(&self) -> String {
        format!(
            "{} {} {} {} {}",
            self.status,
            self.measures,
            self.method.as_str(),
            self.path,
            self.when
        )
    }

    /// Two lines: the answer, then what it sent; `name` before the path,
    /// the API it was of, where that is not plain.
    pub(crate) fn render(&self, name: Option<&str>, width: Option<f32>, cx: &App) -> impl IntoElement + use<> {
        let muted = cx.theme().muted_foreground;
        let name_max = width.map_or(px(180.), |w| px(w * 0.4));
        v_flex()
            .map(|this| match width {
                Some(w) => this.w(px(w)),
                None => this.w_full().min_w_0(),
            })
            .font_features(crate::views::design::tabular_nums())
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(
                        div()
                            .w(rems(2.85))
                            .flex_none()
                            .font_semibold()
                            .text_color(self.color)
                            .child(self.status.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .child(crate::views::ellipsis_text(self.measures.clone())),
                    )
                    .child(div().flex_none().text_color(muted).child(self.when.clone())),
            )
            // What it sent: the method, and where.
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .text_xs()
                    .child(
                        div()
                            .w(rems(2.85))
                            .flex_none()
                            .font_semibold()
                            .text_color(super::super::method_color(self.method, cx))
                            .child(super::super::method_label(self.method)),
                    )
                    .when_some(name.map(str::to_string), |row, name| {
                        row.child(
                            div()
                                .flex_none()
                                .max_w(name_max)
                                .overflow_hidden()
                                .child(crate::views::ellipsis_text(name)),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_color(muted)
                            .child(crate::views::ellipsis_text(self.path.clone())),
                    ),
            )
    }
}

pub(super) fn build_history_menu(
    this: WeakEntity<super::ResponsePanel>,
    entries: &[HistoryRow],
    shown_id: Option<&str>,
    editable: bool,
    can_restore: bool,
    menu: PopupMenu,
) -> PopupMenu {
    // Selecting one only views its response; restoring the request is explicit.
    let menu = menu.label(t!("response.history_restores").to_string());
    let menu = entries.iter().fold(menu, |menu, row| {
        let (this, id) = (this.clone(), row.id.clone());
        let a11y_label = row.accessibility_label();
        let row = row.clone();
        menu.item(
            PopupMenuItem::element(move |_, cx| row.render(None, Some(300.), cx))
                .accessibility_label(a11y_label)
                .checked(shown_id == Some(id.as_str()))
                .on_click(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| {
                        this.api.update(cx, |api, cx| api.choose_response(&id, cx));
                    });
                }),
        )
    });
    let (restore, clear, compare, recent) = (this.clone(), this.clone(), this.clone(), this.clone());
    let example = this.clone();
    let comparable = entries.len() >= 2;
    menu.separator()
        .when(can_restore, |menu| {
            menu.item(
                PopupMenuItem::new(t!("response.restore_request").to_string())
                    .icon(gpui_kit::assets::IconName::Undo2)
                    .on_click(move |_, _, cx| {
                        let _ = restore.update(cx, |this, cx| {
                            this.api.update(cx, |api, cx| api.restore_shown_request(cx));
                        });
                    }),
            )
        })
        // F3: the response shown, kept with the API.
        .when(editable && shown_id.is_some(), |menu| {
            menu.item(
                PopupMenuItem::new(t!("docs.keep_example").to_string()).on_click(move |_, window, cx| {
                    if let Some(this) = example.upgrade() {
                        let api = this.read(cx).api.clone();
                        keep_example(api, window, cx);
                    }
                }),
            )
        })
        // D4.
        .when(comparable, |menu| {
            menu.item(
                PopupMenuItem::new(t!("compare.open").to_string()).on_click(move |_, window, cx| {
                    if let Some(this) = compare.upgrade() {
                        let api = this.read(cx).api.clone();
                        super::super::compare_dialog::open_compare_dialog(api, window, cx);
                    }
                }),
            )
        })
        .item(
            PopupMenuItem::new(t!("recent.open").to_string()).on_click(move |_, window, cx| {
                let workspace = recent
                    .upgrade()
                    .and_then(|this| this.read(cx).api.read(cx).workspace().upgrade());
                if let Some(workspace) = workspace {
                    super::super::recent_dialog::open_recent_dialog(workspace, window, cx);
                }
            }),
        )
        .item(
            PopupMenuItem::new(t!("response.clear_history").to_string())
                .danger()
                .on_click(move |_, _, cx| {
                    let _ = clear.update(cx, |this, cx| this.api.update(cx, |api, cx| api.clear_history(cx)));
                }),
        )
}

/// F3: asks for a name and keeps the response shown as an example; says
/// why when it cannot be one.
fn keep_example(api: Entity<ApiState>, window: &mut Window, cx: &mut App) {
    let suggested = api
        .read(cx)
        .shown_response()
        .and_then(|shown| shown.status)
        .map(|status| format!("{status} {}", status_text(status)))
        .unwrap_or_default();
    crate::views::name_dialog::open_name_dialog_with(
        window,
        cx,
        t!("docs.keep_example_title").to_string().into(),
        t!("docs.example_name").to_string().into(),
        suggested,
        t!("common.save").to_string().into(),
        move |name, window, cx| {
            let kept = api.update(cx, |api, cx| api.keep_example(&name, cx));
            let note = if kept {
                Notification::success(t!("docs.example_kept").to_string())
            } else {
                Notification::warning(t!("docs.example_refused").to_string())
            };
            window.push_notification(note, cx);
        },
    );
}
