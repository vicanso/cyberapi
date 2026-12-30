//! The pinned APIs as tabs in the title bar (M12), after a divider and a pin
//! so they read as a bar of their own, not more of the path before them:
//! the number (where Cmd/Ctrl and it opens the pin), the method and the
//! name; the one in the editor in the tree's selected color. A click opens
//! it without moving the tree's selection; the close button, shown on the
//! open tab and on the one under the pointer, unpins. More than the bar
//! holds: a button at its end lists them all.

use super::{KEY_CONTEXT, method_color, method_label, pin_action};
use crate::states::WorkspaceState;
use cyberapi_core::ItemId;
use cyberapi_core::model::HttpMethod;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AppContext as _, Context, DragMoveEvent, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Point, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, px, rems,
};
use rust_i18n::t;

#[derive(Clone)]
struct DraggedPin {
    id: ItemId,
    name: SharedString,
    method: HttpMethod,
    grab_offset: Point<Pixels>,
}

impl Render for DraggedPin {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let pill = h_flex()
            .px_2p5()
            .py_1()
            .gap_1p5()
            .items_center()
            .rounded(theme.radius)
            .border_1()
            .border_color(crate::views::design::overlay_border(cx))
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .text_xs()
            .shadow_lg()
            .child(
                div()
                    .text_size(rems(0.7))
                    .font_bold()
                    .text_color(method_color(self.method, cx))
                    .child(method_label(self.method)),
            )
            .child(
                div()
                    .max_w(px(180.))
                    .overflow_hidden()
                    .child(crate::views::ellipsis_text(self.name.clone())),
            );
        // Sit slightly below the top-bar pin row so the preview never clips at y=0
        // or obscures the pin strip's drop line and parting neighbor gap.
        let x = (self.grab_offset.x - px(140.)).max(px(0.));
        let y = (self.grab_offset.y + px(12.)).max(px(20.));
        div().child(pill.relative().left(x).top(y))
    }
}

pub struct PinsBar {
    state: Entity<WorkspaceState>,
    /// The row of tags, which scrolls sideways when they do not fit.
    scroll: ScrollHandle,
    /// Some tags are past the bar's end, as last laid out.
    overflowing: bool,
    dragging: Option<ItemId>,
    drop_target: Option<(ItemId, bool)>,
    _subscription: Subscription,
}

impl PinsBar {
    pub fn new(state: Entity<WorkspaceState>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&state, |_, _, cx| cx.notify());
        Self {
            state,
            scroll: ScrollHandle::new(),
            overflowing: false,
            dragging: None,
            drop_target: None,
            _subscription: subscription,
        }
    }

    /// Whether the tags fit is known once they are laid out: checked after
    /// each frame, drawn again only when it changed.
    fn watch_overflow(&self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        window.on_next_frame(move |_, cx| {
            let _ = view.update(cx, |this, cx| {
                let overflowing = this.scroll.max_offset().x > px(0.5);
                if overflowing != this.overflowing {
                    this.overflowing = overflowing;
                    cx.notify();
                }
            });
        });
    }
}

impl Render for PinsBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !cx.has_active_drag() {
            self.drop_target = None;
            self.dragging = None;
        }
        self.watch_overflow(window, cx);
        let all = self.overflowing.then(|| self.render_all());
        let state = self.state.read(cx);
        let selected = state.opened().cloned();
        let pinned: Vec<_> = state
            .pinned()
            .into_iter()
            .map(|api| (api.id.clone(), api.name.clone(), api.request.method))
            .collect();
        let any = !pinned.is_empty();
        let shortcuts = crate::this_build::takes_browser_keys();
        let (
            primary,
            list_active,
            list_active_border,
            foreground,
            secondary,
            secondary_hover,
            border,
            secondary_foreground,
            muted_foreground,
            radius,
            title_bar,
        ) = {
            let theme = cx.theme();
            (
                theme.primary,
                theme.list_active,
                theme.list_active_border,
                theme.foreground,
                theme.secondary,
                theme.secondary_hover,
                theme.border,
                theme.secondary_foreground,
                theme.muted_foreground,
                theme.radius,
                theme.title_bar,
            )
        };
        let fade_edge = if crate::views::design::translucent_active(cx) {
            title_bar.opacity(0.96)
        } else {
            title_bar
        };
        let pin_icon_color = crate::views::design::vibrant_muted(cx);
        let pin_count = pinned.len();
        let drop_gap = self.drop_target.as_ref().and_then(|(target_id, after)| {
            pinned
                .iter()
                .position(|(id, ..)| id == target_id)
                .map(|ix| if *after { ix + 1 } else { ix })
        });
        let tags: Vec<_> = pinned
            .into_iter()
            .enumerate()
            .map(|(index, (id, name, method))| {
                let active = selected.as_ref() == Some(&id);
                let (select_id, unpin_id, menu_id) = (id.clone(), id.clone(), id.clone());
                let drag_id = id.clone();
                let target_id = id.clone();
                let is_dragging = self.dragging.as_ref() == Some(&id);
                let drop_side = self
                    .drop_target
                    .as_ref()
                    .filter(|(target, _)| *target == id)
                    .map(|&(_, after)| after);
                let (part_before, part_after) = crate::views::design::drag_part_offsets(
                    "pin-part",
                    &id,
                    crate::views::design::drag_part_targets(index, pin_count, drop_gap),
                    window,
                    cx,
                );
                let dragged_pin = DraggedPin {
                    id: id.clone(),
                    name: name.clone().into(),
                    method,
                    grab_offset: Point::default(),
                };
                let drag_view = cx.entity().downgrade();
                let menu_state = self.state.downgrade();
                let group = SharedString::from(format!("pin-{index}"));
                // The whole name, and the key that selects it.
                let action = pin_action(index).filter(|_| shortcuts);
                let tip_name = name.clone();
                h_flex()
                    .id(("pin", index))
                    .group(group.clone())
                    .relative()
                    .tooltip(move |window, cx| {
                        let tooltip = Tooltip::new(tip_name.clone());
                        match &action {
                            Some(action) => tooltip.action(action.as_ref(), Some(KEY_CONTEXT)),
                            None => tooltip,
                        }
                        .build(window, cx)
                    })
                    .flex_none()
                    .max_w(px(200.))
                    .min_h(px(24.))
                    .h(rems(1.72))
                    .ml(part_before)
                    .mr(part_after)
                    .pl_2p5()
                    .pr_1p5()
                    .gap_1()
                    .items_center()
                    .rounded(radius)
                    .border_1()
                    .text_xs()
                    .when(is_dragging, |tag| tag.opacity(0.45))
                    .occlude()
                    .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .on_drag(dragged_pin, move |dragged, offset, _, cx| {
                        let _ = drag_view.update(cx, |this, cx| {
                            this.dragging = Some(drag_id.clone());
                            cx.notify();
                        });
                        let mut preview = dragged.clone();
                        preview.grab_offset = offset;
                        cx.new(|_| preview)
                    })
                    .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<DraggedPin>, _, cx| {
                        let dragged_id = event.drag(cx).id.clone();
                        this.dragging = Some(dragged_id.clone());
                        let next = if dragged_id == target_id {
                            None
                        } else {
                            let bounds = event.bounds;
                            let after = event.event.position.x > bounds.left() + bounds.size.width / 2.;
                            Some((target_id.clone(), after))
                        };
                        if this.drop_target != next {
                            this.drop_target = next;
                            cx.notify();
                        }
                    }))
                    .on_drop(cx.listener(|this, dragged: &DraggedPin, _, cx| {
                        this.dragging = None;
                        let Some((target, after)) = this.drop_target.take() else {
                            cx.notify();
                            return;
                        };
                        let id = dragged.id.clone();
                        this.state
                            .update(cx, |state, cx| state.move_pin(&id, &target, after, cx));
                        cx.notify();
                    }))
                    .when_some(drop_side, |tag, after| {
                        let bar = div().absolute().top_0().bottom_0().w(px(2.)).bg(primary);
                        tag.child(if after {
                            if index + 1 == pin_count {
                                bar.right(-part_after * 0.5)
                            } else {
                                bar.right(-part_after - px(3.))
                            }
                        } else if index == 0 {
                            bar.left(-part_before * 0.5)
                        } else {
                            bar.left(-part_before - px(3.))
                        })
                    })
                    .map(|tag| {
                        if active {
                            let selected_active = crate::views::design::active_selected_bg(cx);
                            tag.bg(list_active)
                                .border_color(list_active_border)
                                .text_color(foreground)
                                .active(move |style| style.bg(selected_active))
                        } else {
                            let wash = crate::views::design::active_wash(cx);
                            tag.bg(secondary)
                                .border_color(border)
                                .text_color(secondary_foreground)
                                .hover(move |style| style.bg(secondary_hover))
                                .active(move |style| style.bg(wash))
                        }
                    })
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap_1p5()
                            .items_center()
                            .when(shortcuts, |row| {
                                row.child(div().text_color(muted_foreground).child(format!("{}", index + 1)))
                            })
                            .child(
                                div()
                                    .text_size(rems(0.7))
                                    .font_bold()
                                    .text_color(method_color(method, cx))
                                    .child(method_label(method)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .child(crate::views::ellipsis_text(name)),
                            ),
                    )
                    .child(
                        div()
                            .flex_none()
                            .when(!active, |close| {
                                close.invisible().group_hover(group, |style| style.visible())
                            })
                            .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                Button::new(("unpin", index))
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .min_w(px(20.))
                                    .min_h(px(20.))
                                    .icon(IconName::Close)
                                    .tooltip(t!("workspace.unpin").to_string())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.state
                                            .update(cx, |state, cx| state.set_pinned(&unpin_id, false, cx));
                                    })),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.state.update(cx, |state, cx| state.open_pin(&select_id, cx));
                    }))
                    .context_menu(move |menu, _, _| {
                        // F7: on the desktop, in a window of its own.
                        let menu = if crate::this_build::opens_windows() {
                            let (apart, apart_id) = (menu_state.clone(), menu_id.clone());
                            menu.item(
                                PopupMenuItem::new(t!("apart.open").to_string()).on_click(move |_, _, cx| {
                                    let _ = apart.update(cx, |state, cx| state.part(&apart_id, cx));
                                }),
                            )
                            .separator()
                        } else {
                            menu
                        };
                        let (unpin, unpin_id) = (menu_state.clone(), menu_id.clone());
                        menu.item(
                            PopupMenuItem::new(t!("workspace.unpin").to_string()).on_click(move |_, _, cx| {
                                let _ = unpin.update(cx, |state, cx| state.set_pinned(&unpin_id, false, cx));
                            }),
                        )
                    })
            })
            .collect();
        let (fade_left, fade_right) = crate::views::design::horizontal_edge_fades(&self.scroll, self.overflowing);
        let row = h_flex()
            .id("pins")
            .flex_1()
            .flex_basis(px(0.))
            .min_w_0()
            .gap_1()
            .items_center()
            .overflow_x_scroll()
            .track_scroll(&self.scroll)
            .children(tags);
        let scroller = h_flex()
            .relative()
            .flex_1()
            .flex_basis(px(0.))
            .min_w_0()
            .items_center()
            .child(row)
            .when(fade_left, |strip| {
                strip.child(crate::views::design::edge_fade_mask(fade_edge, true, px(18.)))
            })
            .when(fade_right, |strip| {
                strip.child(crate::views::design::edge_fade_mask(fade_edge, false, px(18.)))
            });
        h_flex()
            .flex_1()
            .flex_basis(px(0.))
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .when(any, |bar| {
                bar.child(div().flex_none().mx_2().w(px(1.)).h(px(16.)).bg(border))
                    .child(
                        Icon::new(Icons::Pin)
                            .xsmall()
                            .flex_none()
                            .mr_1p5()
                            .text_color(pin_icon_color),
                    )
            })
            .child(scroller)
            .when_some(all, |bar, all| {
                bar.child(crate::views::stop_titlebar_drag("pins-all-container", all))
            })
    }
}

impl PinsBar {
    /// Every pin, for when some are past the bar's end: a choice opens it,
    /// and brings its tag into view.
    fn render_all(&self) -> impl IntoElement + use<> {
        let state = self.state.downgrade();
        let scroll = self.scroll.clone();
        Button::new("pins-all")
            .ghost()
            .small()
            .min_w(crate::views::design::TITLEBAR_CONTROL_HEIGHT)
            .min_h(crate::views::design::TITLEBAR_CONTROL_HEIGHT)
            .flex_none()
            .icon(IconName::ChevronDown)
            .tooltip(t!("workspace.all_pins").to_string())
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                let Some(workspace) = state.upgrade() else {
                    return menu;
                };
                let workspace = workspace.read(cx);
                let opened = workspace.opened().cloned();
                let pins: Vec<_> = workspace
                    .pinned()
                    .into_iter()
                    .map(|api| (api.id.clone(), api.request.method, api.name.clone()))
                    .collect();
                pins.into_iter()
                    .enumerate()
                    .fold(menu, |menu, (index, (id, method, name))| {
                        let (state, scroll) = (state.clone(), scroll.clone());
                        let checked = opened.as_ref() == Some(&id);
                        let a11y_label = format!("{} {} {name}", index + 1, method.as_str());
                        let item = PopupMenuItem::element(move |_, cx| {
                            h_flex()
                                .gap_1p5()
                                .items_center()
                                .max_w(px(320.))
                                .child(
                                    div()
                                        .text_color(cx.theme().muted_foreground)
                                        .font_features(crate::views::design::tabular_nums())
                                        .child(format!("{}", index + 1)),
                                )
                                .child(
                                    div()
                                        .text_size(rems(0.7))
                                        .font_bold()
                                        .text_color(method_color(method, cx))
                                        .child(method_label(method)),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .child(crate::views::ellipsis_text(name.clone())),
                                )
                        })
                        .accessibility_label(a11y_label);
                        menu.item(item.checked(checked).on_click(move |_, _, cx| {
                            scroll.scroll_to_item(index);
                            let _ = state.update(cx, |state, cx| state.open_pin(&id, cx));
                        }))
                    })
            })
    }
}
