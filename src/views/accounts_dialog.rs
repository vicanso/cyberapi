//! Every account, for a system administrator (browser build, §9.1): invite
//! someone to make one (`docs/server-sync.md` §5), make an account an
//! administrator or not, disable it, reset its password.

use crate::i18n;
use crate::states::{AppStore, DirectoryDone, DirectoryEvent, DirectoryState};
use crate::views::design;
use crate::views::inline_confirm::inline_confirm;
use crate::views::invites::{copy_link, invites_section};
use cyberapi_core::directory::{AccountInfo, valid_password};
use cyberapi_store::AccountEdit;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, Hsla, InteractiveElement as _, IntoElement,
    ParentElement as _, Rems, Render, Styled as _, Subscription, Window, div, px, rems,
};
use rust_i18n::t;

const NAME_W: Rems = rems(5.5);
const ADMIN_W: Rems = rems(5.6);
const DEMO_W: Rems = rems(3.5);
const DISABLED_W: Rems = rems(3.8);
const SESSIONS_W: Rems = rems(3.8);
const RESET_W: Rems = rems(8.3);
const SIGN_OUT_W: Rems = rems(7.5);
const TABLE_MIN_W: Rems = rems(44.2);

pub fn open_accounts_dialog(window: &mut Window, cx: &mut App) {
    let Some(directory) = AppStore::global(cx).directory(cx) else {
        return;
    };
    let state = cx.new(|_| DirectoryState::new(directory));
    let editor = cx.new(|cx| AccountsEditor::new(state, window, cx));
    let rem = cx.theme().font_size;
    let viewport = window.bounds().size;
    let dialog_width = rems(68.)
        .to_pixels(rem)
        .max(px(950.))
        .min((viewport.width - px(32.)).max(px(560.)));
    window.open_dialog(cx, move |dialog, _, cx| {
        crate::views::design::standard_dialog(dialog, cx)
            .title(t!("accounts.title").to_string())
            .w(dialog_width)
            .child(crate::views::dialog_body(editor.clone()))
            .footer(design::dialog_close_footer(t!("common.close").to_string()))
            // Enter is a field's own, not the dialog's to close on.
            .on_ok(|_, _, _| false)
    });
}

enum Confirming {
    ResetPassword(AccountInfo, Entity<InputState>),
    ForceSignOut(AccountInfo),
}

struct AccountsEditor {
    state: Entity<DirectoryState>,
    confirming: Option<Confirming>,
    _subscriptions: Vec<Subscription>,
}

impl AccountsEditor {
    fn new(state: Entity<DirectoryState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        state.update(cx, |state, cx| {
            state.reload_me(cx);
            state.reload_accounts(cx);
            state.load_invites(cx);
        });
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.subscribe_in(&state, window, |this, _, event, window, cx| match event {
                DirectoryEvent::Done(DirectoryDone::InviteCreated(link)) => copy_link(link, window, cx),
                DirectoryEvent::Done(DirectoryDone::PasswordReset) => {
                    this.confirming = None;
                    window.push_notification(Notification::success(t!("password.reset_done").to_string()), cx);
                    cx.notify();
                }
                DirectoryEvent::Done(DirectoryDone::AccountSessionsRevoked(count)) => {
                    this.confirming = None;
                    let note = i18n::counted("accounts.force_sign_out_done", *count as usize);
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
            confirming: None,
            _subscriptions: subscriptions,
        }
    }

    fn start_reset(&mut self, account: AccountInfo, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(t!("password.new").to_string())
        });
        input.focus_handle(cx).focus(window, cx);
        self.confirming = Some(Confirming::ResetPassword(account, input));
        cx.notify();
    }

    fn start_force_sign_out(&mut self, account: AccountInfo, cx: &mut Context<Self>) {
        self.confirming = Some(Confirming::ForceSignOut(account));
        cx.notify();
    }

    fn render_confirming(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let confirming = self.confirming.as_ref()?;
        let (cancelled, confirmed) = (cx.entity().downgrade(), cx.entity().downgrade());
        match confirming {
            Confirming::ResetPassword(account, input) => {
                let account = account.clone();
                let input = input.clone();
                Some(
                    inline_confirm(
                        t!("password.reset_title", name = account.label()).to_string(),
                        t!("password.reset_hint").to_string(),
                        Some(design::form_input(Input::new(&input).mask_toggle()).into_any_element()),
                        t!("password.reset").to_string(),
                        move |_, cx| {
                            let _ = cancelled.update(cx, |this, cx| {
                                this.confirming = None;
                                cx.notify();
                            });
                        },
                        move |window, cx| {
                            let password = input.read(cx).value().to_string();
                            if !valid_password(&password) {
                                let warning = t!("errors.refused_password_too_short").to_string();
                                window.push_notification(Notification::warning(warning), cx);
                                return;
                            }
                            let id = account.id.clone();
                            let _ = confirmed.update(cx, |this, cx| {
                                this.state
                                    .update(cx, |state, cx| state.reset_password(id, password, cx));
                            });
                        },
                        cx,
                    )
                    .into_any_element(),
                )
            }
            Confirming::ForceSignOut(account) => {
                let account = account.clone();
                Some(
                    inline_confirm(
                        t!("accounts.force_sign_out_title", name = account.label()).to_string(),
                        t!("accounts.force_sign_out_desc", count = account.active_sessions).to_string(),
                        None,
                        t!("accounts.force_sign_out").to_string(),
                        move |_, cx| {
                            let _ = cancelled.update(cx, |this, cx| {
                                this.confirming = None;
                                cx.notify();
                            });
                        },
                        move |_, cx| {
                            let id = account.id.clone();
                            let _ = confirmed.update(cx, |this, cx| {
                                this.state.update(cx, |state, cx| state.revoke_account_sessions(id, cx));
                            });
                        },
                        cx,
                    )
                    .into_any_element(),
                )
            }
        }
    }

    fn edit(&mut self, account: &AccountInfo, admin: bool, disabled: bool, demo: bool, cx: &mut Context<Self>) {
        let edit = AccountEdit {
            display_name: account.display_name.clone(),
            admin,
            disabled,
            demo,
        };
        let id = account.id.clone();
        self.state.update(cx, |state, cx| state.update_account(id, edit, cx));
    }

    fn render_header(&self, muted: Hsla) -> AnyElement {
        h_flex()
            .gap_1()
            .text_xs()
            .text_color(muted)
            .child(div().w(NAME_W).child(t!("accounts.name").to_string()))
            .child(
                div()
                    .flex_1()
                    .min_w(rems(4.2))
                    .child(t!("accounts.display_name").to_string()),
            )
            .child(div().w(ADMIN_W).child(t!("accounts.admin").to_string()))
            .child(div().w(DEMO_W).child(t!("accounts.demo").to_string()))
            .child(div().w(DISABLED_W).child(t!("accounts.disabled").to_string()))
            .child(div().w(SESSIONS_W).child(t!("accounts.sessions").to_string()))
            .child(div().w(RESET_W))
            .child(div().w(SIGN_OUT_W))
            .into_any_element()
    }

    fn render_row(&self, index: usize, account: AccountInfo, yourself: bool, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let (for_admin, for_demo, for_disabled, for_reset, for_sign_out) = (
            account.clone(),
            account.clone(),
            account.clone(),
            account.clone(),
            account.clone(),
        );
        let sessions_cell = if account.active_sessions > 0 {
            Tag::secondary()
                .small()
                .child(account.active_sessions.to_string())
                .into_any_element()
        } else {
            div().text_xs().text_color(muted).child("0").into_any_element()
        };
        h_flex()
            .id(("account", index))
            .gap_1()
            .py_1()
            .items_center()
            .text_sm()
            .child(
                div()
                    .w(NAME_W)
                    .overflow_hidden()
                    .child(crate::views::ellipsis_text(account.name)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(rems(4.2))
                    .overflow_hidden()
                    .text_color(muted)
                    .child(crate::views::ellipsis_text(account.display_name)),
            )
            .child(
                div().w(ADMIN_W).child(
                    Checkbox::new(("account-admin", index))
                        .checked(account.admin)
                        .disabled(yourself)
                        .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                            let account = for_admin.clone();
                            this.edit(&account, *checked, account.disabled, account.demo, cx);
                        })),
                ),
            )
            .child(
                div()
                    .w(DEMO_W)
                    .child(
                        Checkbox::new(("account-demo", index))
                            .checked(account.demo)
                            .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                                let account = for_demo.clone();
                                this.edit(&account, account.admin, account.disabled, *checked, cx);
                            })),
                    ),
            )
            .child(
                div().w(DISABLED_W).child(
                    Checkbox::new(("account-disabled", index))
                        .checked(account.disabled)
                        .disabled(yourself)
                        .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                            let account = for_disabled.clone();
                            this.edit(&account, account.admin, *checked, account.demo, cx);
                        })),
                ),
            )
            .child(div().w(SESSIONS_W).child(sessions_cell))
            .child(
                div().w(RESET_W).child(
                    design::compact_button(Button::new(("account-reset", index)).ghost())
                        .label(t!("accounts.reset_password").to_string())
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.start_reset(for_reset.clone(), window, cx)),
                        ),
                ),
            )
            .child(
                div().w(SIGN_OUT_W).child(
                    design::compact_button(Button::new(("account-force-sign-out", index)).ghost())
                        .disabled(account.active_sessions == 0)
                        .label(t!("accounts.force_sign_out").to_string())
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.start_force_sign_out(for_sign_out.clone(), cx)),
                        ),
                ),
            )
            .into_any_element()
    }

    fn render_invite_bar(&self, muted: Hsla, border: Hsla, cx: &mut Context<Self>) -> AnyElement {
        h_flex()
            .gap_2()
            .pt_2()
            .items_center()
            .border_t_1()
            .border_color(border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(muted)
                    .child(t!("accounts.invite_hint").to_string()),
            )
            .child(
                Button::new("account-invite")
                    .primary()
                    .icon(IconName::Plus)
                    .label(t!("accounts.invite").to_string())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.state.update(cx, |state, cx| state.create_invite(None, cx));
                    })),
            )
            .into_any_element()
    }
}

impl Render for AccountsEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, border, rem) = (theme.muted_foreground, theme.border, theme.font_size);
        let state = self.state.read(cx);
        let me = state.me().map(|me| me.account.id.clone());
        let accounts = state.accounts().to_vec();
        let rows: Vec<AnyElement> = accounts
            .into_iter()
            .enumerate()
            .map(|(index, account)| {
                let yourself = me.as_ref() == Some(&account.id);
                self.render_row(index, account, yourself, cx)
            })
            .collect();
        let invites = invites_section(&self.state, None, cx);
        let mut reserve = px(190.) + rem * 9.5;
        if self.confirming.is_some() {
            reserve += px(20.) + rem * 6.8;
        }
        if invites.is_some() {
            reserve += px(16.) + rem * 4.5;
        }
        let list_max_h = (window.bounds().size.height - reserve).clamp(px(80.), px(360.));
        let table = v_flex()
            .min_w(TABLE_MIN_W)
            .w_full()
            .gap_1()
            .child(self.render_header(muted))
            .child(
                div()
                    .id("accounts")
                    .flex_shrink(1.)
                    .min_h(px(72.))
                    .max_h(list_max_h)
                    .overflow_y_scrollbar()
                    .children(rows),
            );
        v_flex()
            .w_full()
            .gap_2()
            .child(div().text_sm().text_color(muted).child(t!("accounts.hint").to_string()))
            .child(div().id("accounts-x").w_full().overflow_x_scrollbar().child(table))
            .children(self.render_confirming(cx))
            .when_some(invites, |this, invites| this.child(invites))
            .child(self.render_invite_bar(muted, border, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_core::AccountId;
    use cyberapi_core::access::{CollectionRole, Grantee, TeamRole};
    use cyberapi_core::directory::{
        Grant, Invite, IssuedMcpToken, McpToken, Me, Member, NewInvite, NewMcpToken, SessionInfo, Team, TeamPlace,
    };
    use cyberapi_core::{CollectionId, InviteId, McpTokenId, TeamId};
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_store::{AccountEdit, DirectoryStore, MemoryStore, StoreError, StoreFuture};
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

    struct MockAdminDir {
        accounts: Mutex<Vec<AccountInfo>>,
        revoked_for: Mutex<Vec<AccountId>>,
    }

    impl DirectoryStore for MockAdminDir {
        fn me(&self) -> StoreFuture<Me> {
            Box::pin(async {
                Ok(Me {
                    account: AccountInfo {
                        id: AccountId::new("a1"),
                        name: "admin".into(),
                        display_name: "Admin".into(),
                        admin: true,
                        disabled: false,
                        demo: false,
                        active_sessions: 1,
                    },
                    teams: Vec::new(),
                })
            })
        }
        fn accounts(&self) -> StoreFuture<Vec<AccountInfo>> {
            let list = self.accounts.lock().map(|a| a.clone()).unwrap_or_default();
            Box::pin(async move { Ok(list) })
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
            Box::pin(async { Ok(Vec::new()) })
        }
        fn create_invite(&self, _: Option<TeamPlace>) -> StoreFuture<NewInvite> {
            unreachable!()
        }
        fn revoke_invite(&self, _: InviteId) -> StoreFuture<()> {
            unreachable!()
        }
        fn update_account(&self, _: AccountId, _: AccountEdit) -> StoreFuture<AccountInfo> {
            Box::pin(async {
                Err(StoreError::Forbidden {
                    needed: CollectionRole::Viewer,
                })
            })
        }
        fn reset_password(&self, _: AccountId, _: String) -> StoreFuture<()> {
            Box::pin(async { Ok(()) })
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
            Box::pin(async { Ok(Vec::new()) })
        }
        fn revoke_session(&self, _: String) -> StoreFuture<()> {
            Box::pin(async { Ok(()) })
        }
        fn revoke_other_sessions(&self) -> StoreFuture<u32> {
            Box::pin(async { Ok(0) })
        }
        fn revoke_account_sessions(&self, account: AccountId) -> StoreFuture<u32> {
            let mut accounts = self.accounts.lock().expect("lock");
            let mut count = 0;
            if let Some(found) = accounts.iter_mut().find(|a| a.id == account) {
                count = found.active_sessions;
                found.active_sessions = 0;
            }
            self.revoked_for.lock().expect("lock").push(account);
            Box::pin(async move { Ok(count) })
        }
    }

    struct BlankHost;
    impl Render for BlankHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui_kit::test]
    async fn accounts_dialog_displays_sessions_and_forces_sign_out(cx: &mut TestAppContext) {
        let dir = Arc::new(MockAdminDir {
            accounts: Mutex::new(vec![
                AccountInfo {
                    id: AccountId::new("a1"),
                    name: "admin".into(),
                    display_name: "Admin".into(),
                    admin: true,
                    disabled: false,
                    demo: false,
                    active_sessions: 1,
                },
                AccountInfo {
                    id: AccountId::new("a2"),
                    name: "bob".into(),
                    display_name: "Bob".into(),
                    admin: false,
                    disabled: false,
                    demo: false,
                    active_sessions: 3,
                },
                AccountInfo {
                    id: AccountId::new("a3"),
                    name: "carol".into(),
                    display_name: "Carol".into(),
                    admin: false,
                    disabled: false,
                    demo: false,
                    active_sessions: 0,
                },
            ]),
            revoked_for: Mutex::new(Vec::new()),
        });
        let store = MemoryStore::new();
        let extras = crate::Extras {
            directory: Some(dir.clone()),
            sign_out: Some(Arc::new(|| Box::pin(async {}))),
            ..Default::default()
        };
        cx.update(|cx| {
            gpui_kit::init(cx);
            AppStore::for_test_with(store.storage(), Arc::new(NoEngine), extras, cx);
        });
        cx.update(|cx| cx.set_reduce_motion(true));
        let handle: AnyWindowHandle = cx
            .open_window(size(px(1200.), px(800.)), |window, cx| {
                Root::new(cx.new(|_| BlankHost), window, cx)
            })
            .into();
        cx.update_window(handle, |_, window, cx| open_accounts_dialog(window, cx))
            .expect("open dialog");
        cx.run_until_parked();

        // Carol (index 2, 0 sessions) is disabled; Bob (index 1, 3 sessions) opens inline_confirm.
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(("account-force-sign-out", 2usize), cx);
        })
        .expect("window");
        cx.run_until_parked();
        assert!(dir.revoked_for.lock().expect("lock").is_empty());

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(("account-force-sign-out", 1usize), cx);
        })
        .expect("window");
        cx.run_until_parked();

        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click("inline-ok", cx);
        })
        .expect("confirm");
        cx.run_until_parked();
        assert_eq!(
            dir.revoked_for.lock().expect("lock").as_slice(),
            &[AccountId::new("a2")]
        );
    }

    #[gpui_kit::test]
    async fn accounts_dialog_columns_fit_at_900px_18px(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::component::Root;
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{AnyWindowHandle, size};
        use std::sync::Arc;

        let accounts: Vec<AccountInfo> = (0..15)
            .map(|i| AccountInfo {
                id: AccountId::new(format!("a{}", i + 1)),
                name: if i == 0 { "alice".into() } else { format!("user_{i}") },
                display_name: if i == 0 {
                    "Alice Admin".into()
                } else {
                    format!("User {i}")
                },
                admin: i == 0,
                disabled: false,
                demo: false,
                active_sessions: 2,
            })
            .collect();
        let dir = Arc::new(MockAdminDir {
            accounts: Mutex::new(accounts),
            revoked_for: Mutex::new(Vec::new()),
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
            gpui_kit::component::Theme::update(cx, |theme| {
                theme.font_size = px(18.);
            });
        });
        let handle: AnyWindowHandle = cx
            .open_window(size(px(900.), px(600.)), |window, cx| {
                window.set_rem_size(px(18.));
                Root::new(cx.new(|_| BlankHost), window, cx)
            })
            .into();
        cx.update_window(handle, |_, window, cx| open_accounts_dialog(window, cx))
            .expect("open accounts dialog");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            let surface = window.find("surface");
            let sign_out = window.find(("account-force-sign-out", 0usize));
            let invite = window.find("account-invite");
            let footer_close = window
                .within("gpui_component::dialog::footer::DialogFooter")
                .find("close");
            let close_bounds = footer_close.bounds();
            let invite_bounds = invite.bounds();
            assert!(sign_out.visible());
            assert!(sign_out.bounds().right() <= surface.bounds().right() - px(16.));
            assert!(sign_out.bounds().right() <= px(900.));
            assert!(footer_close.visible());
            assert!(
                invite.visible(),
                "account-invite not visible: invite={invite_bounds:?} close={close_bounds:?} surface={:?}",
                surface.bounds()
            );
            assert!(close_bounds.size.width < px(160.));
            assert_eq!(close_bounds.size.height, design::FORM_CONTROL_HEIGHT.to_pixels(px(18.)));
            assert!(
                invite_bounds.bottom() <= close_bounds.top() - px(14.),
                "account-invite clipped vertically: invite={invite_bounds:?} close={close_bounds:?}"
            );
            assert!(
                invite_bounds.right() <= surface.bounds().right() - px(16.),
                "account-invite clipped horizontally: invite={invite_bounds:?} surface={:?}",
                surface.bounds()
            );
            assert!(close_bounds.bottom() <= surface.bounds().bottom());
            assert!(close_bounds.bottom() <= px(600.));
        })
        .expect("verify accounts layout at 900x600 18px");
    }
}
