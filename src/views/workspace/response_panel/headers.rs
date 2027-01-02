//! Response headers and cookies tabs with search filtering and row copy actions.

use super::{copy, note};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::Input;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Styled as _, div,
    relative, rems,
};
use rust_i18n::t;

impl super::ResponsePanel {
    /// The rows, or `empty` said when there are none.
    pub(super) fn render_headers(
        &self,
        id: &'static str,
        rows: Vec<(String, String)>,
        empty: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if rows.is_empty() {
            return note(empty, Vec::new(), cx);
        }
        let query = self.header_filter.read(cx).value().trim().to_ascii_lowercase();
        let filtered: Vec<(String, String)> = if query.is_empty() {
            rows
        } else {
            rows.into_iter()
                .filter(|(name, value)| {
                    name.to_ascii_lowercase().contains(&query) || value.to_ascii_lowercase().contains(&query)
                })
                .collect()
        };
        let all_copied = filtered
            .iter()
            .map(|(name, value)| format!("{name}: {value}"))
            .collect::<Vec<_>>()
            .join("\n");
        let muted = cx.theme().muted_foreground;
        v_flex()
            .id(id)
            .size_full()
            .overflow_y_scrollbar()
            .p_2()
            .gap_1p5()
            .child(
                h_flex()
                    .px_2()
                    .gap_2()
                    .items_center()
                    .child(
                        div().flex_1().max_w(rems(18.5)).child(
                            crate::views::design::compact_input(Input::new(&self.header_filter))
                                .prefix(Icon::new(IconName::Search).xsmall().text_color(muted))
                                .cleanable(true),
                        ),
                    )
                    .child(
                        crate::views::design::compact_button(
                            Button::new(SharedString::from(format!("{id}-copy-all"))).ghost(),
                        )
                        .icon(IconName::Copy)
                        .label(t!("response.copy_all").to_string())
                        .disabled(filtered.is_empty())
                        .on_click(move |_, window, cx| copy(all_copied.clone(), window, cx)),
                    ),
            )
            .child(if filtered.is_empty() {
                div()
                    .px_2()
                    .py_2()
                    .text_sm()
                    .text_color(muted)
                    .child(t!("response.filter_headers_empty").to_string())
                    .into_any_element()
            } else {
                field_rows(id, filtered, cx).into_any_element()
            })
            .into_any_element()
    }
}

/// A sent request's headers: name, value and where it came from, the
/// value — as shown — copied by the button its row shows on hover.
pub(super) fn sent_rows(rows: Vec<(String, String, String)>, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let (muted, hover) = (theme.muted_foreground, theme.list_hover);
    v_flex()
        .text_sm()
        .children(rows.into_iter().enumerate().map(move |(index, (name, value, from))| {
            let group = SharedString::from(format!("response-sent-{index}"));
            let copied = value.clone();
            h_flex()
                .group(group.clone())
                .px_2()
                .py_1()
                .gap_3()
                .items_start()
                .rounded(theme.radius)
                .hover(move |style| style.bg(hover))
                .child(
                    div()
                        .w(rems(12.85))
                        .max_w(relative(0.45))
                        .flex_none()
                        .overflow_hidden()
                        .text_color(muted)
                        .child(name),
                )
                .child(div().flex_1().min_w_0().child(value))
                .child(div().flex_none().text_xs().text_color(muted).child(from))
                .child(
                    div()
                        .flex_none()
                        .invisible()
                        .group_hover(group, |style| style.visible())
                        .child(
                            Button::new(("response-sent-copy", index))
                                .ghost()
                                .small()
                                .icon(IconName::Copy)
                                .tooltip(t!("common.copy").to_string())
                                .on_click(move |_, window, cx| copy(copied.clone(), window, cx)),
                        ),
                )
        }))
}

/// Names and values, each value copied by the button its row shows on
/// hover: the text itself cannot be selected.
pub(super) fn field_rows(id: &'static str, rows: Vec<(String, String)>, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let (muted, hover) = (theme.muted_foreground, theme.list_hover);
    v_flex()
        .text_sm()
        .children(rows.into_iter().enumerate().map(move |(index, (name, value))| {
            let group = SharedString::from(format!("{id}-{index}"));
            let copied = value.clone();
            h_flex()
                .group(group.clone())
                .px_2()
                .py_1()
                .gap_3()
                .items_start()
                .rounded(theme.radius)
                .hover(move |style| style.bg(hover))
                .child(
                    div()
                        .w(rems(12.85))
                        .max_w(relative(0.45))
                        .flex_none()
                        .overflow_hidden()
                        .text_color(muted)
                        .child(name),
                )
                .child(div().flex_1().min_w_0().child(value))
                .child(
                    div()
                        .flex_none()
                        .invisible()
                        .group_hover(group, |style| style.visible())
                        .child(
                            Button::new((id, index))
                                .ghost()
                                .small()
                                .icon(IconName::Copy)
                                .tooltip(t!("common.copy").to_string())
                                .on_click(move |_, window, cx| copy(copied.clone(), window, cx)),
                        ),
                )
        }))
}
