//! Stateless comment card, empty-state, and author-badge rendering helpers (#11).

use crate::views::design::tabular_nums;
use cyberapi_core::Timestamp;
use cyberapi_core::comments::ApiComment;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, ColorName, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Hsla, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString, Styled as _,
    Window, div, px,
};
use rust_i18n::t;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};

const PALETTE: [ColorName; 6] = [
    ColorName::Blue,
    ColorName::Green,
    ColorName::Amber,
    ColorName::Purple,
    ColorName::Orange,
    ColorName::Red,
];

pub(super) type RetryAction = Box<dyn Fn(&mut Window, &mut App) + 'static>;
pub(super) type CardAction = Box<dyn Fn(&mut Window, &mut App) + 'static>;

pub(super) struct CommentCardHandlers {
    pub(super) on_ask_delete: Option<CardAction>,
    pub(super) on_cancel_delete: CardAction,
    pub(super) on_confirm_delete: CardAction,
}

pub(super) fn render_comment_card(
    comment: &ApiComment,
    confirming: bool,
    handlers: CommentCardHandlers,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let border = crate::views::design::subtle_hairline(cx);
    let bg = crate::views::design::card_surface(cx);
    let header = render_comment_header(comment, confirming, handlers.on_ask_delete, cx);
    let mentions_row = (!comment.mentions.is_empty()).then(|| {
        h_flex()
            .gap_1()
            .flex_wrap()
            .children(comment.mentions.iter().map(|name| {
                Tag::color(ColorName::Blue)
                    .small()
                    .rounded_full()
                    .child(format!("@{name}"))
            }))
    });
    let confirm_bar = confirming
        .then(|| render_delete_confirm(&comment.id, handlers.on_cancel_delete, handlers.on_confirm_delete, cx));

    v_flex()
        .id(SharedString::from(format!("comment-card-{}", comment.id)))
        .gap_1p5()
        .p_2p5()
        .rounded_md()
        .border_1()
        .border_color(border)
        .bg(bg)
        .child(header)
        .child(div().text_sm().text_color(theme.foreground).child(comment.body.clone()))
        .children(mentions_row)
        .children(confirm_bar)
        .into_any_element()
}

fn render_comment_header(
    comment: &ApiComment,
    confirming: bool,
    on_ask_delete: Option<CardAction>,
    cx: &App,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let (avatar_bg, avatar_fg, initial) = author_badge(comment.author.as_str(), comment.author_label(), cx);
    let handle = (comment.author_label() != comment.author_name).then(|| format!("@{}", comment.author_name));
    let time_text = format_comment_time(&comment.created_at);

    h_flex()
        .gap_2()
        .items_center()
        .justify_between()
        .child(
            h_flex()
                .min_w_0()
                .gap_1p5()
                .items_center()
                .child(
                    div()
                        .flex_none()
                        .size(px(20.))
                        .rounded_full()
                        .bg(avatar_bg)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(10.))
                        .font_bold()
                        .text_color(avatar_fg)
                        .child(initial),
                )
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_xs()
                        .font_semibold()
                        .child(crate::views::ellipsis_text(comment.author_label().to_string())),
                )
                .when_some(handle, |row, handle| {
                    row.child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_xs()
                            .text_color(muted)
                            .child(crate::views::ellipsis_text(handle)),
                    )
                })
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(muted)
                        .font_features(tabular_nums())
                        .child(time_text),
                ),
        )
        .when(!confirming, |row| {
            row.when_some(on_ask_delete, |row, on_click| {
                row.child(
                    crate::views::design::compact_icon_button(
                        Button::new(SharedString::from(format!("comment-del-{}", comment.id))).ghost(),
                    )
                    .icon(Icons::Trash)
                    .tooltip(t!("comments.delete").to_string())
                    .on_click(move |_, window, cx| on_click(window, cx)),
                )
            })
        })
        .into_any_element()
}

fn render_delete_confirm(comment_id: &str, on_cancel: CardAction, on_confirm: CardAction, cx: &App) -> AnyElement {
    let border = crate::views::design::subtle_hairline(cx);
    let muted = cx.theme().muted_foreground;
    h_flex()
        .mt_1()
        .pt_1p5()
        .border_t_1()
        .border_color(border)
        .gap_2()
        .items_center()
        .justify_end()
        .child(
            div()
                .flex_1()
                .text_xs()
                .text_color(muted)
                .child(t!("comments.delete_confirm").to_string()),
        )
        .child(
            crate::views::design::compact_button(
                Button::new(SharedString::from(format!("comment-cancel-{comment_id}"))).ghost(),
            )
            .label(t!("common.cancel").to_string())
            .on_click(move |_, window, cx| on_cancel(window, cx)),
        )
        .child(
            crate::views::design::compact_button(
                Button::new(SharedString::from(format!("comment-confirm-{comment_id}")))
                    .with_variant(ButtonVariant::Danger),
            )
            .label(t!("common.delete").to_string())
            .on_click(move |_, window, cx| on_confirm(window, cx)),
        )
        .into_any_element()
}

fn author_badge(account_key: &str, label: &str, cx: &App) -> (Hsla, Hsla, String) {
    let mut hasher = DefaultHasher::new();
    account_key.hash(&mut hasher);
    let color = PALETTE[(hasher.finish() as usize) % PALETTE.len()];
    let dark = cx.theme().mode.is_dark();
    let bg = color
        .scale(if dark { 400 } else { 500 })
        .opacity(if dark { 0.25 } else { 0.16 });
    let fg = color.scale(if dark { 300 } else { 700 });
    let initial = label
        .trim()
        .chars()
        .next()
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "?".to_string());
    (bg, fg, initial)
}

fn format_comment_time(ts: &Timestamp) -> String {
    let raw = ts.to_rfc3339();
    raw.split('T')
        .nth(1)
        .and_then(|time| {
            raw.get(..10)
                .map(|date| format!("{date} {}", time.get(..5).unwrap_or(time)))
        })
        .unwrap_or(raw)
}

pub(super) fn centered_note(
    icon: Icons,
    title: String,
    description: Option<String>,
    retry: Option<(String, RetryAction)>,
    cx: &App,
) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .flex_1()
        .min_h_0()
        .items_center()
        .justify_center()
        .p_6()
        .gap_3()
        .child(
            Empty::new().header(
                EmptyHeader::new()
                    .media(
                        EmptyMedia::new()
                            .with_variant(EmptyMediaVariant::Icon)
                            .child(Icon::new(icon).text_color(muted)),
                    )
                    .title(EmptyTitle::new().child(title))
                    .when_some(description, |header, text| {
                        header.description(EmptyDescription::new().child(text))
                    }),
            ),
        )
        .when_some(retry, |col, (label, action)| {
            col.child(
                crate::views::design::compact_button(Button::new("comments-retry").outline())
                    .label(label)
                    .on_click(move |_, window, cx| action(window, cx)),
            )
        })
        .into_any_element()
}
