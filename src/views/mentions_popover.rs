//! Title-bar `@mention` notification bell and popover (#11).

use crate::states::{AppStore, UnreadMentionsState, open_mention};
use crate::views::design::tabular_nums;
use crate::views::fixed_rem::fixed_rem;
use crate::views::stop_titlebar_drag;
use cyberapi_core::Timestamp;
use cyberapi_core::comments::CommentMention;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::empty::{Empty, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle};
use gpui_kit::component::popover::{Popover, PopoverState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, ColorName, Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit::{
    Anchor, AnyElement, App, Entity, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, div, px,
};
use rust_i18n::t;

/// Renders the unread `@mentions` bell button + popover in the main title bar
/// when a server-backed comments store is signed in.
pub fn mentions_chip(cx: &App) -> Option<AnyElement> {
    let store = AppStore::global(cx);
    if !store.has_account(cx) || store.comments(cx).is_none() {
        return None;
    }
    let mentions = store.mentions().clone();
    let count = mentions.read(cx).unread_count();
    let icon = if count > 0 { Icons::BellDot } else { Icons::Bell };
    let mut trigger = Button::new("title-mentions")
        .ghost()
        .small()
        .min_w(crate::views::design::TITLEBAR_CONTROL_HEIGHT)
        .min_h(crate::views::design::TITLEBAR_CONTROL_HEIGHT)
        .h(crate::views::design::TITLEBAR_CONTROL_HEIGHT)
        .icon(icon)
        .tooltip(t!("comments.mentions_tooltip").to_string());
    if count > 0 {
        let badge = if count > 99 {
            "99+".to_string()
        } else {
            count.to_string()
        };
        trigger = trigger.child(
            Tag::color(ColorName::Blue)
                .xsmall()
                .rounded_full()
                .child(div().font_features(tabular_nums()).child(badge)),
        );
    }

    Some(stop_titlebar_drag(
        "title-mentions-container",
        Popover::new("title-mentions-popover")
            .anchor(Anchor::TopRight)
            .p_3()
            .trigger(trigger)
            .content(move |_, window, cx| {
                let popover = cx.entity().downgrade();
                let rem = window.rem_size();
                fixed_rem(rem, render_mentions_popover(&mentions, popover, cx))
            }),
    ))
}

fn render_popover_header(mentions: &Entity<UnreadMentionsState>, loading: bool, empty: bool, cx: &App) -> AnyElement {
    let border = crate::views::design::subtle_hairline(cx);
    let refresh_entity = mentions.clone();
    let mark_all_entity = mentions.clone();
    h_flex()
        .pb_2()
        .border_b_1()
        .border_color(border)
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .text_sm()
                .font_semibold()
                .child(t!("comments.mentions_title").to_string()),
        )
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .child(
                    Button::new("mentions-refresh")
                        .ghost()
                        .small()
                        .icon(Icons::RefreshCw)
                        .loading(loading)
                        .tooltip(t!("comments.refresh").to_string())
                        .on_click(move |_, _, cx| refresh_entity.update(cx, |m, cx| m.refresh(cx))),
                )
                .child(
                    Button::new("mentions-mark-all")
                        .ghost()
                        .small()
                        .label(t!("comments.mark_all_read").to_string())
                        .disabled(empty)
                        .on_click(move |_, _, cx| mark_all_entity.update(cx, |m, cx| m.mark_all_read(cx))),
                ),
        )
        .into_any_element()
}

fn render_mentions_popover(
    mentions: &Entity<UnreadMentionsState>,
    popover: WeakEntity<PopoverState>,
    cx: &App,
) -> AnyElement {
    let state = mentions.read(cx);
    let items: Vec<CommentMention> = state.unread().to_vec();
    let header = render_popover_header(mentions, state.loading(), items.is_empty(), cx);
    let muted = cx.theme().muted_foreground;

    let body: AnyElement = if items.is_empty() {
        v_flex()
            .py_6()
            .items_center()
            .justify_center()
            .child(
                Empty::new().header(
                    EmptyHeader::new()
                        .media(
                            EmptyMedia::new()
                                .with_variant(EmptyMediaVariant::Icon)
                                .child(Icon::new(Icons::Bell).text_color(muted)),
                        )
                        .title(EmptyTitle::new().child(t!("comments.mentions_empty").to_string())),
                ),
            )
            .into_any_element()
    } else {
        div()
            .id("mentions-scroll")
            .max_h(px(340.))
            .overflow_y_scrollbar()
            .pt_1()
            .child(
                v_flex().gap_1p5().children(
                    items
                        .into_iter()
                        .map(|mention| render_mention_row(mention, popover.clone(), cx)),
                ),
            )
            .into_any_element()
    };

    v_flex()
        .w(px(360.))
        .gap_1()
        .child(header)
        .child(body)
        .into_any_element()
}

fn render_mention_row(mention: CommentMention, popover: WeakEntity<PopoverState>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let muted = theme.muted_foreground;
    let hover_bg = theme.accent.opacity(0.6);
    let wash = crate::views::design::active_wash(cx);
    let border = crate::views::design::subtle_hairline(cx);
    let collection = mention.collection.clone();
    let api = mention.api.clone();
    let mention_id = mention.id.clone();

    let where_label = match (mention.collection_name.trim(), mention.api_name.trim()) {
        ("", "") => mention.api.as_str().to_string(),
        ("", a) => a.to_string(),
        (c, "") => c.to_string(),
        (c, a) => format!("{c} / {a}"),
    };

    v_flex()
        .id(SharedString::from(format!("mention-row-{}", mention.id)))
        .p_2()
        .gap_1()
        .rounded_md()
        .border_1()
        .border_color(border)
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(wash))
        .on_click(move |_, window, cx| {
            let _ = popover.update(cx, |pop, cx| pop.dismiss(window, cx));
            open_mention(collection.clone(), api.clone(), mention_id.clone(), cx);
        })
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_xs()
                        .font_semibold()
                        .child(crate::views::ellipsis_text(mention.author_label().to_string())),
                )
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(muted)
                        .font_features(tabular_nums())
                        .child(format_mention_time(&mention.created_at)),
                ),
        )
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .text_xs()
                .text_color(muted)
                .child(crate::views::ellipsis_text(where_label)),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.foreground)
                .line_clamp(2)
                .child(mention.body),
        )
        .into_any_element()
}

fn format_mention_time(ts: &Timestamp) -> String {
    let raw = ts.to_rfc3339();
    raw.split('T')
        .nth(1)
        .and_then(|time| {
            raw.get(..10)
                .map(|date| format!("{date} {}", time.get(..5).unwrap_or(time)))
        })
        .unwrap_or(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Extras;
    use cyberapi_core::AccountId;
    use cyberapi_core::comments::{MentionAccount, NewComment};
    use cyberapi_core::directory::Me;
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::component::Root;
    use gpui_kit::component::theme::{Theme, ThemeMode};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, AppContext as _, Context, Render, TestAppContext, Window, size};
    use std::sync::Arc;

    struct NoEngine;
    impl HttpEngine for NoEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(std::future::pending())
        }
    }

    struct Host;
    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            h_flex()
                .p_2()
                .gap_2()
                .items_center()
                .children(mentions_chip(cx))
                .child(div().flex_1())
        }
    }

    #[gpui_kit::test]
    fn mentions_chip_renders_in_light_and_dark_with_unread_badge(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let store = MemoryStore::new();
        let bob = MentionAccount {
            id: AccountId::new("bob-id"),
            name: "bob".into(),
            display_name: "Bob".into(),
        };
        let alice = MentionAccount {
            id: AccountId::new("alice-id"),
            name: "alice".into(),
            display_name: "Alice".into(),
        };
        store.set_comment_actor(alice.clone()).expect("alice");
        let project = pollster::block_on(store.storage().collections().create(NewCollection {
            name: "Orders".into(),
            ..Default::default()
        }))
        .expect("project");
        let api = pollster::block_on(
            store
                .storage()
                .tree()
                .create_api(project.id.clone(), None, "List".into()),
        )
        .expect("api")
        .item;
        store
            .set_mentionable_accounts(project.id.clone(), vec![alice.clone(), bob.clone()])
            .expect("members");
        pollster::block_on(store.comments().add_comment(NewComment {
            collection: project.id.clone(),
            api: api.id.clone(),
            body: "Check status @bob".into(),
        }))
        .expect("add comment");
        store.set_comment_actor(bob.clone()).expect("switch to bob");

        let extras = Extras {
            comments: Some(store.comments()),
            sign_out: Some(Arc::new(|| Box::pin(async {}))),
            ..Default::default()
        };
        cx.update(|cx| {
            AppStore::for_test_with(store.storage(), Arc::new(NoEngine), extras, cx);
            AppStore::global(cx).state().clone().update(cx, |app, cx| {
                app.set_me(
                    Some(Me {
                        account: cyberapi_core::directory::AccountInfo {
                            id: bob.id.clone(),
                            name: bob.name.clone(),
                            display_name: bob.display_name.clone(),
                            admin: false,
                            disabled: false,
                            demo: false,
                            active_sessions: 0,
                        },
                        teams: Vec::new(),
                    }),
                    cx,
                );
            });
        });
        cx.run_until_parked();

        let handle: AnyWindowHandle = cx
            .open_window(size(px(480.), px(120.)), |window, cx| {
                let host = cx.new(|_| Host);
                Root::new(host, window, cx)
            })
            .into();
        for mode in [ThemeMode::Light, ThemeMode::Dark] {
            cx.update_window(handle, |_, window, cx| {
                Theme::change(mode, Some(window), cx);
                window.render_frame(cx);
            })
            .expect("frame");
        }
        cx.update(|cx| {
            assert_eq!(AppStore::global(cx).mentions().read(cx).unread_count(), 1);
        });
    }
}
