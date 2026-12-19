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
    Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
    rems,
};
use rust_i18n::t;

#[derive(Clone)]
struct DraggedPin {
    id: ItemId,
    name: SharedString,
    method: HttpMethod,
}

impl Render for DraggedPin {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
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
            .child(div().max_w(px(180.)).truncate().child(self.name.clone()))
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
        let pinned = state.pinned();
        let any = !pinned.is_empty();
        let shortcuts = crate::this_build::takes_browser_keys();
        let theme = cx.theme();
        let primary = theme.primary;
        let tags = pinned.into_iter().enumerate().map(|(index, api)| {
            let active = selected.as_ref() == Some(&api.id);
            let (select_id, unpin_id, menu_id) = (api.id.clone(), api.id.clone(), api.id.clone());
            let drag_id = api.id.clone();
            let target_id = api.id.clone();
            let is_dragging = self.dragging.as_ref() == Some(&api.id);
            let drop_side = self
                .drop_target
                .as_ref()
                .filter(|(target, _)| *target == api.id)
                .map(|&(_, after)| after);
            let dragged_pin = DraggedPin {
                id: api.id.clone(),
                name: api.name.clone().into(),
                method: api.request.method,
            };
            let drag_view = cx.entity().downgrade();
            let menu_state = self.state.downgrade();
            let group = SharedString::from(format!("pin-{index}"));
            // The whole name, and the key that selects it.
            let action = pin_action(index).filter(|_| shortcuts);
            let name = api.name.clone();
            h_flex()
                .id(("pin", index))
                .group(group.clone())
                .relative()
                .tooltip(move |window, cx| {
                    let tooltip = Tooltip::new(name.clone());
                    match &action {
                        Some(action) => tooltip.action(action.as_ref(), Some(KEY_CONTEXT)),
                        None => tooltip,
                    }
                    .build(window, cx)
                })
                .flex_none()
                .max_w(px(200.))
                .h(rems(1.57))
                .pl_2p5()
                .pr_1()
                .gap_0p5()
                .items_center()
                .rounded(theme.radius)
                .border_1()
                .text_xs()
                .when(is_dragging, |tag| tag.opacity(0.45))
                .cursor_pointer()
                .occlude()
                .on_mouse_down(gpui_kit::MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .on_drag(dragged_pin, move |dragged, _, _, cx| {
                    let _ = drag_view.update(cx, |this, cx| {
                        this.dragging = Some(drag_id.clone());
                        cx.notify();
                    });
                    cx.new(|_| dragged.clone())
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
                    tag.child(if after { bar.right_0() } else { bar.left_0() })
                })
                .map(|tag| {
                    if active {
                        tag.bg(theme.list_active)
                            .border_color(theme.list_active_border)
                            .text_color(theme.foreground)
                    } else {
                        let hover = theme.secondary_hover;
                        let wash = crate::views::design::active_wash(cx);
                        tag.bg(theme.secondary)
                            .border_color(theme.border)
                            .text_color(theme.secondary_foreground)
                            .hover(move |style| style.bg(hover))
                            .active(move |style| style.bg(wash))
                    }
                })
                .child(
                    h_flex()
                        .min_w_0()
                        .gap_1p5()
                        .items_center()
                        .when(shortcuts, |row| {
                            row.child(div().text_color(theme.muted_foreground).child(format!("{}", index + 1)))
                        })
                        .child(
                            div()
                                .text_size(rems(0.7))
                                .font_bold()
                                .text_color(method_color(api.request.method, cx))
                                .child(method_label(api.request.method)),
                        )
                        .child(div().min_w_0().truncate().child(api.name.clone())),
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
        });
        let row = h_flex()
            .id("pins")
            .flex_1()
            .flex_basis(px(0.))
            .min_w_0()
            .gap_1()
            .items_center()
            .overflow_x_scroll()
            .track_scroll(&self.scroll)
            .children(tags.collect::<Vec<_>>());
        h_flex()
            .flex_1()
            .flex_basis(px(0.))
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .when(any, |bar| {
                bar.child(div().flex_none().mx_2().w(px(1.)).h(px(16.)).bg(theme.border))
                    .child(
                        Icon::new(Icons::Pin)
                            .xsmall()
                            .flex_none()
                            .mr_1p5()
                            .text_color(theme.muted_foreground),
                    )
            })
            .child(row)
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
            .xsmall()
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
                                .child(div().min_w_0().truncate().child(name.clone()))
                        });
                        menu.item(item.checked(checked).on_click(move |_, _, cx| {
                            scroll.scroll_to_item(index);
                            let _ = state.update(cx, |state, cx| state.open_pin(&id, cx));
                        }))
                    })
            })
    }
}
