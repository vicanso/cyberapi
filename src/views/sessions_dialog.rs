//! Active login sessions of the signed-in account: inspect Web and Desktop
//! sessions with browser/device summary, IP address, last active time, and
//! expiry; revoke individual sessions or sign out all other devices.

use crate::i18n;
use crate::states::{AppStore, DirectoryDone, DirectoryEvent, DirectoryState};
use crate::views::fixed_rem::fixed_rem;
use crate::views::inline_confirm::inline_confirm;
use cyberapi_core::Timestamp;
use cyberapi_core::directory::{SessionInfo, SessionKind, summarize_user_agent};
use cyberapi_core::format::days_until;
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogClose, DialogFooter};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px, rems,
};
use rust_i18n::t;

/// Opens the active login sessions dialog for the currently signed-in account.
pub fn open_sessions_dialog(window: &mut Window, cx: &mut App) {
    let Some(directory) = AppStore::global(cx).directory(cx) else {
        return;
    };
    if window.has_active_dialog(cx) {
        return;
    }
    let state = cx.new(|_| DirectoryState::new(directory));
    let view = cx.new(|cx| SessionsView::new(state, window, cx));
    let rem = cx.theme().font_size;
    let viewport = window.bounds().size;
    let dialog_width = rems(44.)
        .to_pixels(rem)
        .max(px(580.))
        .min((viewport.width - px(32.)).max(px(440.)));
    window.open_dialog(cx, move |dialog, _, cx| {
        crate::views::design::standard_dialog(dialog, cx)
            .title(t!("sessions.title").to_string())
            .w(dialog_width)
            .child(crate::views::dialog_body(fixed_rem(rem, view.clone())))
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|button| button.label(t!("common.close").to_string()))),
            )
            .on_ok(|_, _, _| false)
    });
}

struct SessionsView {
    state: Entity<DirectoryState>,
    confirming_others: bool,
    _subscriptions: Vec<Subscription>,
}

impl SessionsView {
    fn new(state: Entity<DirectoryState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        state.update(cx, |state, cx| state.reload_sessions(cx));
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.subscribe_in(&state, window, |this, _, event, window, cx| match event {
                DirectoryEvent::Done(DirectoryDone::SessionRevoked) => {
                    window.push_notification(Notification::success(t!("sessions.revoked").to_string()), cx);
                }
                DirectoryEvent::Done(DirectoryDone::OtherSessionsRevoked(count)) => {
                    this.confirming_others = false;
                    let note = i18n::counted("sessions.revoked_others", *count as usize);
                    window.push_notification(Notification::success(note), cx);
                    cx.notify();
                }
                DirectoryEvent::Done(_) => {}
                DirectoryEvent::Failed(error) => {
                    window.push_notification(Notification::error(i18n::store_error(error)), cx);
                }
            }),
        ];
        Self {
            state,
            confirming_others: false,
            _subscriptions: subscriptions,
        }
    }

    fn render_toolbar(&self, loading: bool, other_count: usize, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        h_flex()
            .gap_2()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(muted)
                    .child(t!("sessions.hint").to_string()),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .items_center()
                    .child(
                        Button::new("sessions-refresh")
                            .outline()
                            .small()
                            .icon(IconName::RefreshCw)
                            .loading(loading)
                            .disabled(loading)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.state.update(cx, |state, cx| state.reload_sessions(cx));
                            })),
                    )
                    .child(
                        Button::new("sessions-revoke-others")
                            .outline()
                            .small()
                            .danger()
                            .disabled(loading || other_count == 0)
                            .label(t!("sessions.revoke_others").to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.confirming_others = true;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_confirm_others(&self, other_count: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.confirming_others {
            return None;
        }
        let cancelled = cx.entity().downgrade();
        let confirmed = cx.entity().downgrade();
        Some(
            inline_confirm(
                t!("sessions.revoke_others_title").to_string(),
                t!("sessions.revoke_others_desc", count = other_count).to_string(),
                None,
                t!("sessions.revoke_others").to_string(),
                move |_, cx| {
                    let _ = cancelled.update(cx, |this, cx| {
                        this.confirming_others = false;
                        cx.notify();
                    });
                },
                move |_, cx| {
                    let _ = confirmed.update(cx, |this, cx| {
                        this.state.update(cx, |state, cx| state.revoke_other_sessions(cx));
                    });
                },
                cx,
            )
            .into_any_element(),
        )
    }

    fn render_session_row(
        &self,
        index: usize,
        session: &SessionInfo,
        now: Timestamp,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let border = if session.current {
            theme.primary.opacity(0.45)
        } else {
            theme.border
        };
        let (icon, kind_label) = match session.kind {
            SessionKind::Web => (Icons::Globe, t!("sessions.kind_web").to_string()),
            SessionKind::Desktop => (Icons::Monitor, t!("sessions.kind_desktop").to_string()),
        };
        let summary = summarize_user_agent(&session.user_agent, session.kind);
        let raw_ua = session.user_agent.trim().to_string();
        let ip_label = if session.ip_addr.trim().is_empty() {
            t!("sessions.ip_unknown").to_string()
        } else {
            t!("sessions.ip", ip = session.ip_addr).to_string()
        };
        let active_label = t!(
            "sessions.last_active",
            time = i18n::relative_time(session.last_active_at, now)
        )
        .to_string();
        let expires_days = days_until(Timestamp::from_unix(session.expires_at), now);
        let expires_label = i18n::counted("sessions.expires_in", expires_days as usize);
        let session_id = session.id.clone();

        v_flex()
            .id(("session-row", index))
            .gap_1p5()
            .p_2p5()
            .rounded(theme.radius)
            .border_1()
            .border_color(border)
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .id(("session-ua", index))
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .items_center()
                            .when(!raw_ua.is_empty(), |row| {
                                row.tooltip(move |window, cx| Tooltip::new(raw_ua.clone()).build(window, cx))
                            })
                            .child(Icon::new(icon).small().text_color(muted))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_sm()
                                    .font_medium()
                                    .child(crate::views::ellipsis_text(summary)),
                            )
                            .child(Tag::secondary().small().child(kind_label))
                            .when(session.current, |row| {
                                row.child(Tag::success().small().child(t!("sessions.current").to_string()))
                            }),
                    )
                    .child(
                        div().flex_none().child(
                            Button::new(("session-revoke", index))
                                .ghost()
                                .small()
                                .disabled(session.current)
                                .label(t!("sessions.revoke").to_string())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let id = session_id.clone();
                                    this.state.update(cx, |state, cx| state.revoke_session(id, cx));
                                })),
                        ),
                    ),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .text_xs()
                    .text_color(muted)
                    .child(ip_label)
                    .child(active_label)
                    .child(expires_label),
            )
            .into_any_element()
    }
}

impl Render for SessionsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let rem = window.rem_size();
        let viewport_h = window.bounds().size.height;
        let view_max_h = (viewport_h - px(160.) - rem * 3.).clamp(px(210.), px(560.));
        let reserved = if self.confirming_others {
            px(100.) + rem * 6.
        } else {
            px(32.) + rem * 2.5
        };
        let list_max_h = (view_max_h - reserved).clamp(px(72.), px(360.));

        let state = self.state.read(cx);
        let loading = state.sessions_loading();
        let sessions = state.sessions().to_vec();
        let other_count = sessions.iter().filter(|session| !session.current).count();
        let now = Timestamp::from_zoned(&jiff::ZonedDateTime::now());
        let rows: Vec<AnyElement> = sessions
            .iter()
            .enumerate()
            .map(|(index, session)| self.render_session_row(index, session, now, cx))
            .collect();
        let has_rows = !rows.is_empty();

        let body: AnyElement = if loading && !has_rows {
            h_flex()
                .gap_2()
                .py_6()
                .justify_center()
                .items_center()
                .text_sm()
                .text_color(muted)
                .child(Spinner::new().small())
                .child(t!("sessions.loading").to_string())
                .into_any_element()
        } else if !has_rows {
            div()
                .py_6()
                .text_center()
                .text_sm()
                .text_color(muted)
                .child(t!("sessions.none").to_string())
                .into_any_element()
        } else {
            v_flex().gap_2().children(rows).into_any_element()
        };

        v_flex()
            .w_full()
            .max_h(view_max_h)
            .gap_3()
            .child(div().flex_none().child(self.render_toolbar(loading, other_count, cx)))
            .when_some(self.render_confirm_others(other_count, cx), |this, confirm| {
                this.child(div().flex_none().child(confirm))
            })
            .child(
                div()
                    .id("sessions-list")
                    .flex_shrink(1.)
                    .when(has_rows, |list| list.min_h(px(72.)))
                    .max_h(list_max_h)
                    .overflow_y_scrollbar()
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_core::AccountId;
    use cyberapi_core::access::{CollectionRole, Grantee, TeamRole};
    use cyberapi_core::directory::{
        AccountInfo, Grant, Invite, IssuedMcpToken, McpToken, Me, Member, NewInvite, NewMcpToken, Team, TeamPlace,
    };
    use cyberapi_core::{CollectionId, InviteId, McpTokenId, TeamId};
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_store::{AccountEdit, DirectoryStore, MemoryStore, Refusal, StoreError, StoreFuture};
    use gpui_kit::component::Root;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, TestAppContext, size};
    use std::sync::{Arc, Mutex};

    struct NoEngine;
    impl HttpEngine for NoEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(std::future::pending())
        }
    }

    struct MockDir {
        sessions: Mutex<Vec<SessionInfo>>,
    }

    impl DirectoryStore for MockDir {
        fn me(&self) -> StoreFuture<Me> {
            Box::pin(async {
                Ok(Me {
                    account: AccountInfo {
                        id: AccountId::new("a1"),
                        name: "alice".into(),
                        display_name: "Alice".into(),
                        admin: false,
                        disabled: false,
                        demo: false,
                        active_sessions: 2,
                    },
                    teams: Vec::new(),
                })
            })
        }
        fn accounts(&self) -> StoreFuture<Vec<AccountInfo>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn create_team(&self, _: String) -> StoreFuture<Team> {
            unreachable!()
        }
        fn rename_team(&self, _: TeamId, _: String) -> StoreFuture<()> {
            unreachable!()
        }
        fn delete_team(&self, _: TeamId) -> StoreFuture<()> {
            unreachable!()
        }
        fn members(&self, _: TeamId) -> StoreFuture<Vec<Member>> {
            unreachable!()
        }
        fn set_member(&self, _: TeamId, _: AccountId, _: Option<TeamRole>) -> StoreFuture<()> {
            unreachable!()
        }
        fn grants(&self, _: CollectionId) -> StoreFuture<Vec<Grant>> {
            unreachable!()
        }
        fn set_grant(&self, _: CollectionId, _: Grantee, _: Option<CollectionRole>) -> StoreFuture<()> {
            unreachable!()
        }
        fn transfer(&self, _: CollectionId, _: TeamId) -> StoreFuture<()> {
            unreachable!()
        }
        fn invites(&self) -> StoreFuture<Vec<Invite>> {
            unreachable!()
        }
        fn create_invite(&self, _: Option<TeamPlace>) -> StoreFuture<NewInvite> {
            unreachable!()
        }
        fn revoke_invite(&self, _: InviteId) -> StoreFuture<()> {
            unreachable!()
        }
        fn update_account(&self, _: AccountId, _: AccountEdit) -> StoreFuture<AccountInfo> {
            unreachable!()
        }
        fn reset_password(&self, _: AccountId, _: String) -> StoreFuture<()> {
            unreachable!()
        }
        fn change_password(&self, _: String, _: String) -> StoreFuture<()> {
            unreachable!()
        }
        fn mcp_tokens(&self) -> StoreFuture<Vec<McpToken>> {
            unreachable!()
        }
        fn issue_mcp_token(&self, _: NewMcpToken) -> StoreFuture<IssuedMcpToken> {
            unreachable!()
        }
        fn revoke_mcp_token(&self, _: McpTokenId) -> StoreFuture<()> {
            unreachable!()
        }
        fn sessions(&self) -> StoreFuture<Vec<SessionInfo>> {
            let list = self.sessions.lock().map(|s| s.clone()).unwrap_or_default();
            Box::pin(async move { Ok(list) })
        }
        fn revoke_session(&self, id: String) -> StoreFuture<()> {
            let mut guard = self.sessions.lock().expect("lock");
            if guard.iter().any(|s| s.id == id && s.current) {
                return Box::pin(async {
                    Err(StoreError::Refused {
                        reason: Refusal::CannotRevokeCurrentSession,
                    })
                });
            }
            guard.retain(|s| s.id != id);
            Box::pin(async { Ok(()) })
        }
        fn revoke_other_sessions(&self) -> StoreFuture<u32> {
            let mut guard = self.sessions.lock().expect("lock");
            let before = guard.len();
            guard.retain(|s| s.current);
            let removed = (before - guard.len()) as u32;
            Box::pin(async move { Ok(removed) })
        }
        fn revoke_account_sessions(&self, _: AccountId) -> StoreFuture<u32> {
            Box::pin(async { Ok(0) })
        }
    }

    #[gpui_kit::test]
    async fn sessions_dialog_lists_and_revokes_other_sessions(cx: &mut TestAppContext) {
        let now = Timestamp::from_unix(1_800_000_000);
        let dir = Arc::new(MockDir {
            sessions: Mutex::new(vec![
                SessionInfo {
                    id: "s-cur".into(),
                    kind: SessionKind::Web,
                    user_agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 Safari/605.1.15"
                        .into(),
                    ip_addr: "127.0.0.1".into(),
                    created_at: now,
                    last_active_at: now,
                    expires_at: 1_802_000_000,
                    current: true,
                },
                SessionInfo {
                    id: "s-desk".into(),
                    kind: SessionKind::Desktop,
                    user_agent: "CyberAPI/0.10.0 (macos; aarch64)".into(),
                    ip_addr: "10.0.0.5".into(),
                    created_at: now,
                    last_active_at: now,
                    expires_at: 1_802_000_000,
                    current: false,
                },
            ]),
        });
        let store = MemoryStore::new();
        let extras = crate::Extras {
            directory: Some(dir),
            sign_out: Some(Arc::new(|| Box::pin(async {}))),
            ..Default::default()
        };
        cx.update(|cx| {
            gpui_kit::init(cx);
            AppStore::for_test_with(store.storage(), Arc::new(NoEngine), extras, cx);
        });
        cx.update(|cx| cx.set_reduce_motion(true));
        let handle: AnyWindowHandle = cx
            .open_window(size(px(1024.), px(768.)), |window, cx| {
                Root::new(cx.new(|_| BlankHost), window, cx)
            })
            .into();
        cx.update_window(handle, |_, window, cx| open_sessions_dialog(window, cx))
            .expect("open dialog");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("sessions-revoke-others").is_some());
            assert!(window.try_find(("session-revoke", 1usize)).is_some());
            window.click("sessions-revoke-others", cx);
        })
        .expect("window");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("inline-ok", cx);
        })
        .expect("confirm");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find(("session-revoke", 1usize)).is_none());
            assert!(window.try_find(("session-revoke", 0usize)).is_some());
        })
        .expect("revoked");
    }

    struct BlankHost;
    impl Render for BlankHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    #[gpui_kit::test]
    async fn sessions_dialog_confirm_fits_inside_760x560_settings_window(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::component::Root;
        use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
        use gpui_kit::{AnyWindowHandle, size};
        use std::sync::Arc;

        let now = Timestamp::from_unix(1_800_000_000);
        let sample: Vec<SessionInfo> = (0..5)
            .map(|i| SessionInfo {
                id: format!("s-{i}"),
                kind: if i % 2 == 0 {
                    SessionKind::Desktop
                } else {
                    SessionKind::Web
                },
                user_agent: format!("Agent/{i}"),
                ip_addr: format!("10.0.0.{}", i + 1),
                created_at: now,
                last_active_at: now,
                expires_at: 1_802_000_000,
                current: i == 0,
            })
            .collect();
        let dir = Arc::new(MockDir {
            sessions: Mutex::new(sample),
        });
        let store = MemoryStore::new();
        let extras = crate::Extras {
            directory: Some(dir),
            sign_out: Some(Arc::new(|| Box::pin(async {}))),
            ..Default::default()
        };
        cx.update(|cx| {
            gpui_kit::init(cx);
            AppStore::for_test_with(store.storage(), Arc::new(NoEngine), extras, cx);
            cx.set_reduce_motion(true);
        });
        let handle: AnyWindowHandle = cx
            .open_window(size(px(760.), px(560.)), |window, cx| {
                Root::new(cx.new(|_| BlankHost), window, cx)
            })
            .into();
        cx.update_window(handle, |_, window, cx| open_sessions_dialog(window, cx))
            .expect("open dialog");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("sessions-revoke-others", cx);
        })
        .expect("click revoke others");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let surface = window.find("surface");
            let ok = window.find("inline-ok");
            let cancel = window.find("inline-cancel");
            let closes = window.find_all_by_label(t!("common.close").as_ref());
            assert_eq!(closes.len(), 2, "expected header + footer Close buttons");
            let close = closes
                .into_iter()
                .max_by(|a, b| {
                    a.bounds()
                        .origin
                        .y
                        .partial_cmp(&b.bounds().origin.y)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .expect("footer close");
            assert!(ok.visible());
            assert!(cancel.visible());
            assert!(close.visible());
            for elem in [&ok, &cancel, &close] {
                let bounds = elem.bounds();
                assert!(bounds.size.height >= px(20.), "clipped height: {bounds:?}");
                assert!(bounds.top() >= surface.bounds().top());
                assert!(bounds.bottom() <= surface.bounds().bottom());
                assert!(bounds.bottom() <= px(560.), "overflows 560px viewport: {bounds:?}");
            }
        })
        .expect("verify unclipped bounds");
    }
}
