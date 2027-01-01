//! Sidebar tree lifecycle status & tag filter popover, active strip, and row badges.

use super::status_tags_bar::{status_color, status_glyph, status_label};
use crate::states::WorkspaceState;
use cyberapi_core::model::ApiStatus;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, Entity, IntoElement, ParentElement as _, Styled as _, WeakEntity, div, px, rems,
};
use rust_i18n::t;

/// Funnel button beside the tree search field; hidden when the project has no
/// lifecycle statuses or custom tags yet and no active filter.
pub(super) fn render_filter_button(state: &Entity<WorkspaceState>, cx: &App) -> Option<AnyElement> {
    let workspace = state.read(cx);
    if !workspace.has_status_or_tags() {
        return None;
    }
    let filter = workspace.filter().clone();
    let active = !filter.is_empty();
    let primary = cx.theme().primary;
    let weak = state.downgrade();

    Some(
        Button::new("tree-filter")
            .ghost()
            .small()
            .min_w(crate::views::design::COMPACT_ACTION_MIN)
            .min_h(crate::views::design::COMPACT_ACTION_MIN)
            .when(active, |btn| btn.bg(primary.opacity(0.14)))
            .tooltip(t!("workspace.search_filter_hint").to_string())
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::new(Icons::Funnel)
                            .small()
                            .when(active, |icon| icon.text_color(primary)),
                    )
                    .when(active, |el| {
                        el.child(
                            div()
                                .absolute()
                                .top(px(-2.))
                                .right(px(-2.))
                                .size(px(6.))
                                .rounded_full()
                                .bg(primary),
                        )
                    }),
            )
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, cx| filter_menu(menu, &weak, cx))
            .into_any_element(),
    )
}

fn filter_menu(menu: PopupMenu, state: &WeakEntity<WorkspaceState>, cx: &App) -> PopupMenu {
    let Some(workspace) = state.upgrade() else {
        return menu;
    };
    let ws = workspace.read(cx);
    let filter = ws.filter().clone();
    let project_tags = ws.project_tags();

    let mut menu = menu;
    if !filter.is_empty() {
        let clear_ws = state.clone();
        menu = menu
            .item(
                PopupMenuItem::new(t!("workspace.filter_clear").to_string())
                    .icon(IconName::Close)
                    .on_click(move |_, _, cx| {
                        let _ = clear_ws.update(cx, |ws, cx| ws.clear_filter(cx));
                    }),
            )
            .separator();
    }

    menu = menu.item(PopupMenuItem::label(t!("workspace.filter_status_section").to_string()));
    let all_statuses = state.clone();
    menu = menu.item(
        PopupMenuItem::new(t!("workspace.filter_all_statuses").to_string())
            .checked(filter.status.is_none())
            .on_click(move |_, _, cx| {
                let _ = all_statuses.update(cx, |ws, cx| ws.set_status_filter(None, cx));
            }),
    );
    for choice in [ApiStatus::Developing, ApiStatus::Released, ApiStatus::Deprecated] {
        let pick_ws = state.clone();
        let label = status_label(choice);
        let a11y = label.clone();
        let item = PopupMenuItem::element(move |_, cx| {
            h_flex()
                .gap_1p5()
                .items_center()
                .child(status_glyph(choice, 6., false, cx))
                .child(div().text_sm().child(label.clone()))
        })
        .accessibility_label(a11y)
        .checked(filter.status == Some(choice))
        .on_click(move |_, _, cx| {
            let _ = pick_ws.update(cx, |ws, cx| {
                let next = (ws.filter().status != Some(choice)).then_some(choice);
                ws.set_status_filter(next, cx);
            });
        });
        menu = menu.item(item);
    }

    if !project_tags.is_empty() {
        menu = menu
            .separator()
            .item(PopupMenuItem::label(t!("workspace.filter_tag_section").to_string()));
        let all_tags = state.clone();
        menu = menu.item(
            PopupMenuItem::new(t!("workspace.filter_all_tags").to_string())
                .checked(filter.tag.is_none())
                .on_click(move |_, _, cx| {
                    let _ = all_tags.update(cx, |ws, cx| ws.set_tag_filter(None, cx));
                }),
        );
        for tag in project_tags {
            let pick_ws = state.clone();
            let chosen = tag.clone();
            let active = filter.tag.as_deref().is_some_and(|t| t.eq_ignore_ascii_case(&tag));
            menu = menu.item(
                PopupMenuItem::new(format!("#{tag}"))
                    .checked(active)
                    .on_click(move |_, _, cx| {
                        let tag_val = chosen.clone();
                        let _ = pick_ws.update(cx, |ws, cx| {
                            let same = ws
                                .filter()
                                .tag
                                .as_deref()
                                .is_some_and(|t| t.eq_ignore_ascii_case(&tag_val));
                            ws.set_tag_filter((!same).then_some(tag_val), cx);
                        });
                    }),
            );
        }
    }
    menu
}

/// Compact summary strip below the search bar showing active filter pills with
/// one-click removal.
pub(super) fn render_active_filter_strip(state: &Entity<WorkspaceState>, cx: &App) -> Option<AnyElement> {
    let filter = state.read(cx).filter().clone();
    if filter.is_empty() {
        return None;
    }
    let theme = cx.theme();
    let (hairline, muted, radius) = (
        crate::views::design::subtle_hairline(cx),
        theme.muted_foreground,
        theme.radius,
    );
    let mut strip = h_flex()
        .px_2()
        .py_1()
        .gap_1()
        .items_center()
        .border_b_1()
        .border_color(hairline);

    if let Some(status) = filter.status {
        let color = status_color(status, cx);
        let clear_status = state.downgrade();
        strip = strip.child(
            h_flex()
                .flex_none()
                .gap_1()
                .items_center()
                .px_1p5()
                .py(px(1.))
                .rounded(radius)
                .bg(color.opacity(0.14))
                .text_size(rems(0.70))
                .text_color(color)
                .child(status_label(status))
                .child(
                    Button::new("tree-clear-status")
                        .ghost()
                        .xsmall()
                        .compact()
                        .min_w(px(14.))
                        .min_h(px(14.))
                        .icon(IconName::Close)
                        .on_click(move |_, _, cx| {
                            let _ = clear_status.update(cx, |ws, cx| ws.set_status_filter(None, cx));
                        }),
                ),
        );
    }
    if let Some(tag) = filter.tag {
        let clear_tag = state.downgrade();
        strip = strip.child(
            h_flex()
                .min_w_0()
                .gap_1()
                .items_center()
                .px_1p5()
                .py(px(1.))
                .rounded(radius)
                .border_1()
                .border_color(theme.border)
                .text_size(rems(0.70))
                .text_color(muted)
                .child(
                    div()
                        .max_w(px(120.))
                        .overflow_hidden()
                        .child(crate::views::ellipsis_text(format!("#{tag}"))),
                )
                .child(
                    Button::new("tree-clear-tag")
                        .ghost()
                        .xsmall()
                        .compact()
                        .min_w(px(14.))
                        .min_h(px(14.))
                        .icon(IconName::Close)
                        .on_click(move |_, _, cx| {
                            let _ = clear_tag.update(cx, |ws, cx| ws.set_tag_filter(None, cx));
                        }),
                ),
        );
    }

    let clear_all = state.downgrade();
    strip = strip.child(div().flex_1()).child(
        Button::new("tree-filter-clear-all")
            .ghost()
            .xsmall()
            .compact()
            .label(t!("workspace.filter_clear").to_string())
            .on_click(move |_, _, cx| {
                let _ = clear_all.update(cx, |ws, cx| ws.clear_filter(cx));
            }),
    );

    Some(strip.into_any_element())
}
