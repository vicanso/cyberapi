//! Interactive API lifecycle status selector and custom tag editor bar.

pub(super) use super::status_badges::{
    render_status_pill, render_tab_status_indicator, render_tag_chips_inline, render_tree_status_indicator,
    status_color, status_glyph, status_label,
};
use crate::states::ApiState;
use cyberapi_core::model::{ApiStatus, normalize_tags};
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity,
    Window, div, px,
};
use rust_i18n::t;

/// Compact lifecycle status picker pill for the RequestEditor top bar.
pub(super) fn render_request_status_control(
    api: &Entity<ApiState>,
    editable: bool,
    ultra_narrow: bool,
    cx: &App,
) -> Option<AnyElement> {
    let status = api.read(cx).request().status;
    if ultra_narrow && status.is_none() {
        return None;
    }
    let (label, color, weak) = (status_label(status), status_color(status, cx), api.downgrade());
    let mut button = Button::new("request-status-pill")
        .ghost()
        .small()
        .compact()
        .min_h(crate::views::design::COMPACT_ACTION_MIN)
        .min_w(crate::views::design::COMPACT_ACTION_MIN)
        .flex_none()
        .tooltip(format!("{}: {label}", t!("api.status.label")))
        .disabled(!editable);
    if status.is_none() {
        button = button.icon(Icons::CircleDot);
    } else {
        button = button.px_1p5().bg(color.opacity(0.12)).child(
            h_flex()
                .gap_1()
                .items_center()
                .child(status_glyph(status, 6., false, cx))
                .when(!ultra_narrow, |row| {
                    row.child(div().text_xs().font_medium().text_color(color).child(label.clone()))
                }),
        );
    }
    Some(
        button
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                status_menu(menu, &weak, status, cx)
            })
            .into_any_element(),
    )
}

pub(super) fn status_menu(menu: PopupMenu, api: &WeakEntity<ApiState>, current: ApiStatus, _cx: &App) -> PopupMenu {
    ApiStatus::ALL.into_iter().fold(menu, |menu, choice| {
        let (target, label) = (api.clone(), status_label(choice));
        let item = PopupMenuItem::element(move |_, cx| {
            h_flex()
                .gap_1p5()
                .items_center()
                .child(status_glyph(choice, 6., true, cx))
                .child(div().text_sm().child(label.clone()))
        })
        .accessibility_label(status_label(choice))
        .checked(choice == current)
        .on_click(move |_, _, cx| {
            let _ = target.update(cx, |api, cx| api.set_status(choice, cx));
        });
        menu.item(item)
    })
}

/// Interactive status selector and tag manager rendered inside `DocsEditor`.
pub(super) struct StatusTagsBar {
    api: Entity<ApiState>,
    tag_input: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl StatusTagsBar {
    pub(super) fn new(api: Entity<ApiState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let tag_input = cx.new(|cx| InputState::new(window, cx).placeholder(t!("api.tags.placeholder").to_string()));
        let subscriptions = vec![
            cx.observe(&api, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &tag_input,
                window,
                |this, input, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.commit_input(window, cx),
                    InputEvent::Change if input.read(cx).value().contains([',', '，']) => {
                        this.commit_input(window, cx);
                    }
                    _ => {}
                },
            ),
        ];
        Self {
            api,
            tag_input,
            _subscriptions: subscriptions,
        }
    }

    fn editable(&self, cx: &App) -> bool {
        self.api
            .read(cx)
            .workspace()
            .upgrade()
            .is_none_or(|ws| ws.read(cx).editable())
    }

    fn commit_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editable(cx) {
            return;
        }
        let raw = self.tag_input.read(cx).value().to_string();
        let additions = normalize_tags(raw.split([',', '，']).map(str::to_owned));
        self.tag_input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        if additions.is_empty() {
            return;
        }
        self.api.update(cx, |api, cx| {
            let mut next = api.request().tags.clone();
            next.extend(additions);
            api.set_tags(next, cx);
        });
    }
}

fn render_tag_chip(ix: usize, tag: &str, api: &WeakEntity<ApiState>, editable: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (chip_tip, remove_tip) = (format!("#{tag}"), t!("api.tags.remove", tag = tag).to_string());
    let (remove_api, remove_target) = (api.clone(), tag.to_string());
    h_flex()
        .id(("docs-tag-chip", ix))
        .gap_1()
        .items_center()
        .px_2()
        .py(px(2.))
        .rounded_full()
        .bg(theme.secondary.opacity(0.6))
        .border_1()
        .border_color(theme.border)
        .text_xs()
        .tooltip(move |window, cx| Tooltip::new(chip_tip.clone()).build(window, cx))
        .child(
            div()
                .max_w(px(140.))
                .overflow_hidden()
                .child(crate::views::ellipsis_text(format!("#{tag}"))),
        )
        .when(editable, |chip| {
            chip.child(
                Button::new(SharedString::from(format!("docs-tag-remove-{ix}")))
                    .ghost()
                    .xsmall()
                    .compact()
                    .min_w(px(16.))
                    .min_h(px(16.))
                    .icon(IconName::Close)
                    .tooltip(remove_tip)
                    .on_click(move |_, _, cx| {
                        let _ = remove_api.update(cx, |api, cx| api.remove_tag(&remove_target, cx));
                    }),
            )
        })
        .into_any_element()
}

fn render_quickpick(api: WeakEntity<ApiState>, project_tags: Vec<String>, current: Vec<String>) -> AnyElement {
    Button::new("docs-tags-quickpick")
        .ghost()
        .small()
        .compact()
        .min_h(px(24.))
        .icon(Icons::Tag)
        .tooltip(t!("api.tags.quick_pick").to_string())
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            if project_tags.is_empty() {
                return menu.item(PopupMenuItem::new(t!("api.tags.no_suggestions").to_string()).disabled(true));
            }
            project_tags.iter().fold(menu, |menu, tag| {
                let attached = current.iter().any(|existing| existing == tag);
                let (target, tag_val) = (api.clone(), tag.clone());
                menu.item(
                    PopupMenuItem::new(format!("#{tag}"))
                        .checked(attached)
                        .on_click(move |_, _, cx| {
                            let _ = target.update(cx, |api, cx| {
                                if attached {
                                    api.remove_tag(&tag_val, cx);
                                } else {
                                    api.add_tag(tag_val.clone(), cx);
                                }
                            });
                        }),
                )
            })
        })
        .into_any_element()
}

impl Render for StatusTagsBar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted, bg, radius) = (theme.border, theme.muted_foreground, theme.secondary, theme.radius);
        let editable = self.editable(cx);
        let (status, tags) = {
            let req = self.api.read(cx).request();
            (req.status, req.tags.clone())
        };
        let color = status_color(status, cx);
        let weak = self.api.downgrade();
        let status_btn = Button::new("docs-api-status")
            .outline()
            .small()
            .compact()
            .min_h(px(26.))
            .disabled(!editable)
            .when(!status.is_none(), |btn| btn.bg(color.opacity(0.10)))
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .px_1()
                    .child(status_glyph(status, 6., true, cx))
                    .child(
                        div()
                            .text_xs()
                            .text_color(if status.is_none() { muted } else { color })
                            .when(!status.is_none(), |el| el.font_medium())
                            .child(status_label(status)),
                    )
                    .when(editable, |row| {
                        row.child(Icon::new(IconName::ChevronDown).xsmall().text_color(muted))
                    }),
            )
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, cx| status_menu(menu, &weak, status, cx));

        let project_tags = self
            .api
            .read(cx)
            .workspace()
            .upgrade()
            .map(|ws| ws.read(cx).project_tags())
            .unwrap_or_default();
        let mut tags_row = h_flex().flex_1().min_w_0().flex_wrap().gap_1p5().items_center();
        if tags.is_empty() && !editable {
            tags_row = tags_row.child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(t!("api.tags.empty").to_string()),
            );
        } else {
            for (ix, tag) in tags.iter().enumerate() {
                tags_row = tags_row.child(render_tag_chip(ix, tag, &self.api.downgrade(), editable, cx));
            }
        }
        if editable {
            tags_row = tags_row
                .child(
                    div()
                        .w(px(136.))
                        .child(Input::new(&self.tag_input).small().cleanable(true)),
                )
                .child(render_quickpick(self.api.downgrade(), project_tags, tags));
        }

        v_flex()
            .p_2()
            .rounded(radius)
            .border_1()
            .border_color(border)
            .bg(bg.opacity(0.28))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .font_medium()
                            .text_color(muted)
                            .child(t!("api.status.label").to_string()),
                    )
                    .child(status_btn)
                    .child(div().w(px(1.)).h(px(14.)).bg(border))
                    .child(Icon::new(Icons::Tags).xsmall().text_color(muted))
                    .child(tags_row),
            )
    }
}
