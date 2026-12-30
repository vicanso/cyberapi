//! G7 / R16a: notification channels tab (list + create/edit webhook preset form).

use crate::views::inline_confirm::inline_confirm;
use crate::views::pick::pick;
use cyberapi_core::monitor::{ChannelInput, ChannelKind, NotificationChannel, valid_channel_url};
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, SharedString, Styled as _,
    Window, div,
};
use rust_i18n::t;

pub(super) struct ChannelForm {
    editing_id: Option<String>,
    name: Entity<InputState>,
    kind: ChannelKind,
    url: Entity<InputState>,
    on_monitor: bool,
    on_project_change: bool,
    enabled: bool,
    error: Option<String>,
}

impl ChannelForm {
    pub(super) fn new(
        existing: Option<&NotificationChannel>,
        window: &mut Window,
        cx: &mut Context<super::MonitorsView>,
    ) -> Self {
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("monitors.channel_name_placeholder").to_string())
                .default_value(existing.map(|c| c.name.clone()).unwrap_or_default())
        });
        let url = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://hooks.example.com/...")
                .default_value(existing.map(|c| c.url.clone()).unwrap_or_default())
        });
        Self {
            editing_id: existing.map(|c| c.id.clone()),
            name,
            kind: existing.map_or(ChannelKind::Webhook, |c| c.kind),
            url,
            on_monitor: existing.is_none_or(|c| c.on_monitor),
            on_project_change: existing.is_some_and(|c| c.on_project_change),
            enabled: existing.is_none_or(|c| c.enabled),
            error: None,
        }
    }

    fn build_input(&self, cx: &App) -> Result<ChannelInput, String> {
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() {
            return Err(t!("errors.name_required").to_string());
        }
        let url = self.url.read(cx).value().trim().to_string();
        if !valid_channel_url(&url) {
            return Err(t!("errors.refused_bad_channel_url").to_string());
        }
        Ok(ChannelInput {
            name,
            kind: self.kind,
            url,
            on_monitor: self.on_monitor,
            on_project_change: self.on_project_change,
            enabled: self.enabled,
        })
    }
}

pub(super) fn channel_kind_label(kind: ChannelKind) -> String {
    match kind {
        ChannelKind::Webhook => t!("monitors.kind_webhook"),
        ChannelKind::Feishu => t!("monitors.kind_feishu"),
        ChannelKind::DingTalk => t!("monitors.kind_dingtalk"),
        ChannelKind::WeCom => t!("monitors.kind_wecom"),
        ChannelKind::Slack => t!("monitors.kind_slack"),
    }
    .to_string()
}

pub(super) fn render_channels_tab(
    channels: &[NotificationChannel],
    channel_form: Option<&ChannelForm>,
    deleting: Option<&str>,
    busy: bool,
    editable: bool,
    cx: &mut Context<super::MonitorsView>,
) -> AnyElement {
    if let Some(form) = channel_form {
        return render_channel_form(form, busy, cx);
    }
    let theme = cx.theme();
    let (muted, border) = (theme.muted_foreground, theme.border);

    v_flex()
        .gap_2()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(t!("monitors.channels_hint").to_string()),
                )
                .when(editable, |row| {
                    row.child(
                        Button::new("channel-new")
                            .primary()
                            .small()
                            .icon(IconName::Plus)
                            .label(t!("monitors.new_channel").to_string())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.deleting_channel = None;
                                this.channel_form = Some(ChannelForm::new(None, window, cx));
                                cx.notify();
                            })),
                    )
                }),
        )
        .when(channels.is_empty(), |col| {
            col.child(
                div()
                    .py_6()
                    .text_sm()
                    .text_color(muted)
                    .child(t!("monitors.no_channels").to_string()),
            )
        })
        .children(channels.iter().map(|ch| {
            let is_deleting = deleting == Some(ch.id.as_str());
            render_channel_row(ch, editable, is_deleting, border, muted, cx)
        }))
        .into_any_element()
}

fn render_channel_row(
    ch: &NotificationChannel,
    editable: bool,
    is_deleting: bool,
    border: gpui_kit::Hsla,
    muted: gpui_kit::Hsla,
    cx: &mut Context<super::MonitorsView>,
) -> AnyElement {
    let mut tags = vec![channel_kind_label(ch.kind)];
    if ch.on_monitor {
        tags.push(t!("monitors.event_monitor").to_string());
    }
    if ch.on_project_change {
        tags.push(t!("monitors.event_project_change").to_string());
    }
    if !ch.enabled {
        tags.push(t!("monitors.disabled_tag").to_string());
    }
    let ch_edit = ch.clone();
    let ch_del_req = ch.id.clone();
    let ch_del_ok = ch.id.clone();

    v_flex()
        .gap_1p5()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(border)
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_sm()
                        .font_medium()
                        .child(crate::views::ellipsis_text(ch.name.clone())),
                )
                .child(div().text_xs().text_color(muted).child(tags.join(" · ")))
                .when(editable, |row| {
                    let edit_id = SharedString::from(format!("channel-edit-{}", ch.id));
                    let del_id = SharedString::from(format!("channel-delete-{}", ch.id));
                    row.child(
                        Button::new(edit_id)
                            .outline()
                            .small()
                            .icon(Icons::Pencil)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.deleting_channel = None;
                                this.channel_form = Some(ChannelForm::new(Some(&ch_edit), window, cx));
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new(del_id)
                            .outline()
                            .small()
                            .icon(Icons::Trash)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.deleting_channel = Some(ch_del_req.clone());
                                cx.notify();
                            })),
                    )
                }),
        )
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .text_xs()
                .text_color(muted)
                .child(crate::views::ellipsis_text(ch.url.clone())),
        )
        .when(is_deleting, |card| {
            card.child(inline_confirm(
                t!("monitors.delete_channel_title").to_string(),
                t!("monitors.delete_channel_desc", name = ch.name).to_string(),
                None,
                t!("common.delete").to_string(),
                {
                    let view = cx.entity();
                    move |_, cx| {
                        view.update(cx, |this, cx| {
                            this.deleting_channel = None;
                            cx.notify();
                        });
                    }
                },
                {
                    let view = cx.entity();
                    move |_, cx| {
                        let cid = ch_del_ok.clone();
                        view.update(cx, |this, cx| {
                            this.deleting_channel = None;
                            this.monitors.update(cx, |s, cx| s.delete_channel(cid, cx));
                        });
                    }
                },
                cx,
            ))
        })
        .into_any_element()
}

fn render_channel_form(form: &ChannelForm, busy: bool, cx: &mut Context<super::MonitorsView>) -> AnyElement {
    let view = cx.entity();
    let danger = cx.theme().danger;
    let title = if form.editing_id.is_some() {
        t!("monitors.edit_channel").to_string()
    } else {
        t!("monitors.new_channel").to_string()
    };
    let kind_opts: Vec<(ChannelKind, String)> = ChannelKind::ALL
        .into_iter()
        .map(|k| (k, channel_kind_label(k)))
        .collect();

    v_flex()
        .gap_3()
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .child(div().text_sm().font_semibold().child(title))
                .child(
                    Button::new("channel-form-back")
                        .outline()
                        .small()
                        .label(t!("common.cancel").to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.channel_form = None;
                            cx.notify();
                        })),
                ),
        )
        .child(
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .child(t!("monitors.name_label").to_string()),
                )
                .child(Input::new(&form.name).small()),
        )
        .child(
            h_flex()
                .gap_3()
                .items_center()
                .child(
                    h_flex()
                        .gap_1p5()
                        .items_center()
                        .child(div().text_xs().child(t!("monitors.channel_kind").to_string()))
                        .child(pick(
                            "channel-kind-pick",
                            channel_kind_label(form.kind),
                            kind_opts,
                            Some(form.kind),
                            false,
                            move |chosen, _, cx| {
                                view.update(cx, |this, cx| {
                                    if let Some(form) = &mut this.channel_form {
                                        form.kind = chosen;
                                    }
                                    cx.notify();
                                });
                            },
                        )),
                )
                .child(
                    h_flex()
                        .gap_1p5()
                        .items_center()
                        .child(div().text_xs().child(t!("monitors.enabled").to_string()))
                        .child(
                            Switch::new("channel-enabled")
                                .checked(form.enabled)
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    if let Some(form) = &mut this.channel_form {
                                        form.enabled = *checked;
                                        cx.notify();
                                    }
                                })),
                        ),
                ),
        )
        .child(
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_medium()
                        .child(t!("monitors.channel_url").to_string()),
                )
                .child(Input::new(&form.url).small()),
        )
        .child(
            h_flex()
                .gap_4()
                .child(
                    Checkbox::new("channel-on-monitor")
                        .checked(form.on_monitor)
                        .label(t!("monitors.event_monitor").to_string())
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            if let Some(form) = &mut this.channel_form {
                                form.on_monitor = *checked;
                                cx.notify();
                            }
                        })),
                )
                .child(
                    Checkbox::new("channel-on-project")
                        .checked(form.on_project_change)
                        .label(t!("monitors.event_project_change").to_string())
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            if let Some(form) = &mut this.channel_form {
                                form.on_project_change = *checked;
                                cx.notify();
                            }
                        })),
                ),
        )
        .when_some(form.error.clone(), |col, msg| {
            col.child(div().text_xs().text_color(danger).child(msg))
        })
        .child(
            h_flex().justify_end().child(
                Button::new("channel-form-save")
                    .primary()
                    .small()
                    .disabled(busy)
                    .label(t!("common.save").to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        let res = this
                            .channel_form
                            .as_ref()
                            .map(|f| (f.editing_id.clone(), f.build_input(cx)));
                        match res {
                            Some((editing_id, Ok(input))) => {
                                this.monitors.update(cx, |s, cx| s.save_channel(editing_id, input, cx));
                            }
                            Some((_, Err(msg))) => {
                                if let Some(form) = &mut this.channel_form {
                                    form.error = Some(msg);
                                }
                                cx.notify();
                            }
                            None => {}
                        }
                    })),
            ),
        )
        .into_any_element()
}
