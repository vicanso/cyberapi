//! Compact lifecycle status dots/badges and tag chip renderers shared across workspace views.

use cyberapi_core::model::ApiStatus;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex};
use gpui_kit::{AnyElement, App, Hsla, IntoElement as _, ParentElement as _, Styled as _, div, px, rems};
use rust_i18n::t;

/// Localized display label for an [`ApiStatus`].
pub(super) fn status_label(status: ApiStatus) -> String {
    match status {
        ApiStatus::None => t!("api.status.none").to_string(),
        ApiStatus::Developing => t!("api.status.developing").to_string(),
        ApiStatus::Released => t!("api.status.released").to_string(),
        ApiStatus::Deprecated => t!("api.status.deprecated").to_string(),
    }
}

/// Semantic accent color for a lifecycle status across light and dark themes.
pub(super) fn status_color(status: ApiStatus, cx: &App) -> Hsla {
    let theme = cx.theme();
    match status {
        ApiStatus::None => theme.muted_foreground,
        ApiStatus::Developing => theme.info,
        ApiStatus::Released => theme.success,
        ApiStatus::Deprecated => theme.warning,
    }
}

/// Shared status icon/dot glyph across badges, controls, and menus.
pub(super) fn status_glyph(status: ApiStatus, dot_px: f32, show_none_ring: bool, cx: &App) -> AnyElement {
    let color = status_color(status, cx);
    if status == ApiStatus::Deprecated {
        Icon::new(Icons::TriangleAlert)
            .xsmall()
            .text_color(color)
            .into_any_element()
    } else if status.is_none() && show_none_ring {
        div()
            .size(px(dot_px))
            .rounded_full()
            .border_1()
            .border_color(color)
            .into_any_element()
    } else {
        div().size(px(dot_px)).rounded_full().bg(color).into_any_element()
    }
}

fn render_status_dot(status: ApiStatus, cx: &App) -> Option<AnyElement> {
    (!matches!(status, ApiStatus::None | ApiStatus::Deprecated)).then(|| {
        div()
            .flex_none()
            .child(status_glyph(status, 6., false, cx))
            .into_any_element()
    })
}

/// Compact indicator for tree rows: warning badge for `Deprecated` and dot for `Developing`/`Released`.
pub(super) fn render_tree_status_indicator(status: ApiStatus, cx: &App) -> Option<AnyElement> {
    match status {
        ApiStatus::None => None,
        ApiStatus::Developing | ApiStatus::Released => render_status_dot(status, cx),
        ApiStatus::Deprecated => {
            let color = status_color(status, cx);
            Some(
                h_flex()
                    .flex_none()
                    .items_center()
                    .px_1()
                    .py(px(1.))
                    .rounded(cx.theme().radius)
                    .bg(color.opacity(0.14))
                    .text_color(color)
                    .text_size(rems(0.68))
                    .font_medium()
                    .child(status_label(status))
                    .into_any_element(),
            )
        }
    }
}

/// Ultra-compact tab indicator: warning icon pill for `Deprecated`, colored dot otherwise.
pub(super) fn render_tab_status_indicator(status: ApiStatus, cx: &App) -> Option<AnyElement> {
    match status {
        ApiStatus::None => None,
        ApiStatus::Developing | ApiStatus::Released => render_status_dot(status, cx),
        ApiStatus::Deprecated => Some(
            div()
                .flex_none()
                .px_1()
                .py(px(1.))
                .rounded(cx.theme().radius)
                .bg(status_color(status, cx).opacity(0.14))
                .child(status_glyph(status, 6., false, cx))
                .into_any_element(),
        ),
    }
}

/// Pill badge rendered in the command palette for any non-default status.
pub(super) fn render_status_pill(status: ApiStatus, cx: &App) -> Option<AnyElement> {
    if status.is_none() {
        return None;
    }
    let color = status_color(status, cx);
    Some(
        h_flex()
            .flex_none()
            .gap_1()
            .items_center()
            .px_1p5()
            .py(px(1.))
            .rounded_full()
            .bg(color.opacity(0.14))
            .text_color(color)
            .text_size(rems(0.68))
            .font_medium()
            .child(status_glyph(status, 5., false, cx))
            .child(status_label(status))
            .into_any_element(),
    )
}

/// Renders up to `max` inline tag pills plus a `+N` overflow badge.
pub(super) fn render_tag_chips_inline(tags: &[String], max: usize, cx: &App) -> Option<AnyElement> {
    if tags.is_empty() {
        return None;
    }
    let (border, muted, radius) = (cx.theme().border, cx.theme().muted_foreground, cx.theme().radius);
    let mut row = h_flex().flex_none().gap_1().items_center();
    for tag in &tags[..tags.len().min(max)] {
        row = row.child(
            div()
                .flex_none()
                .max_w(px(96.))
                .overflow_hidden()
                .px_1p5()
                .py(px(1.))
                .rounded(radius)
                .border_1()
                .border_color(border)
                .text_size(rems(0.68))
                .text_color(muted)
                .child(crate::views::ellipsis_text(format!("#{tag}"))),
        );
    }
    let overflow = tags.len().saturating_sub(max);
    if overflow > 0 {
        row = row.child(
            div()
                .flex_none()
                .text_size(rems(0.68))
                .text_color(muted)
                .child(format!("+{overflow}")),
        );
    }
    Some(row.into_any_element())
}
