//! Who has a project (browser build, §9.1–9.3), for its managers: the team
//! it belongs to — moved to another of the reader's — and the accounts and
//! teams it is also shared with, each with a role.

use crate::i18n;
use crate::states::{AppStore, DirectoryDone, DirectoryEvent, DirectoryState};
use crate::views::design;
use crate::views::inline_confirm::inline_confirm;
use crate::views::pick::pick;
use cyberapi_core::access::{CollectionRole, Grantee};
use cyberapi_core::directory::Grant;
use cyberapi_core::model::Collection;
use cyberapi_core::{CollectionId, TeamId};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, Render, Styled as _, Subscription, Window, div, px, rems,
};
use rust_i18n::t;
use std::rc::Rc;

const ROLES: [CollectionRole; 3] = [CollectionRole::Viewer, CollectionRole::Editor, CollectionRole::Manager];

fn roles() -> Vec<(CollectionRole, String)> {
    ROLES
        .into_iter()
        .map(|role| (role, i18n::collection_role(role)))
        .collect()
}

/// `on_moved` runs once the project belongs to another team.
pub fn open_access_dialog(
    collection: Collection,
    on_moved: impl Fn(&mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(directory) = AppStore::global(cx).directory(cx) else {
        return;
    };
    let state = cx.new(|_| DirectoryState::new(directory));
    let title = t!("access.title", name = collection.name).to_string();
    let editor = cx.new(|cx| AccessEditor::new(state, collection, Rc::new(on_moved), window, cx));
    window.open_dialog(cx, move |dialog, window, cx| {
        crate::views::design::standard_dialog(dialog, cx)
            .title(title.clone())
            .w(design::modal_width(45.5, 520., 820., window, cx))
            .child(crate::views::dialog_body(editor.clone()))
            .footer(design::dialog_close_footer(t!("common.close").to_string()))
            // Enter is a field's own, not the dialog's to close on.
            .on_ok(|_, _, _| false)
    });
}

struct AccessEditor {
    state: Entity<DirectoryState>,
    collection: Collection,
    add: Option<Grantee>,
    add_role: CollectionRole,
    /// The team the reader chose to move it to, not yet confirmed.
    moving: Option<(TeamId, String)>,
    _subscriptions: Vec<Subscription>,
}

impl AccessEditor {
    fn new(
        state: Entity<DirectoryState>,
        collection: Collection,
        on_moved: Rc<dyn Fn(&mut App)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let id = collection.id.clone();
        state.update(cx, |state, cx| {
            state.reload_me(cx);
            state.reload_accounts(cx);
            state.load_grants(id, cx);
        });
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.subscribe_in(&state, window, move |_, _, event, window, cx| match event {
                DirectoryEvent::Done(DirectoryDone::Transferred) => {
                    // The reader's own role may have changed with it.
                    window.close_dialog(cx);
                    window.push_notification(Notification::success(t!("access.moved").to_string()), cx);
                    on_moved(cx);
                }
                DirectoryEvent::Done(_) => {}
                DirectoryEvent::Failed(error) => {
                    window.push_notification(Notification::error(i18n::store_error(error)), cx);
                }
            }),
        ];
        Self {
            state,
            collection,
            add: None,
            add_role: CollectionRole::Viewer,
            moving: None,
            _subscriptions: subscriptions,
        }
    }

    fn id(&self) -> CollectionId {
        self.collection.id.clone()
    }

    /// The move to another team, asked about before it is made.
    fn render_moving(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (team, team_name) = self.moving.clone()?;
        let (cancelled, confirmed) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(
            inline_confirm(
                t!("access.move_title", project = self.collection.name, team = team_name).to_string(),
                t!("access.move_description", team = team_name).to_string(),
                None,
                t!("access.move").to_string(),
                move |_, cx| {
                    let _ = cancelled.update(cx, |this, cx| {
                        this.moving = None;
                        cx.notify();
                    });
                },
                move |_, cx| {
                    let team = team.clone();
                    let _ = confirmed.update(cx, |this, cx| {
                        this.moving = None;
                        let collection = this.id();
                        this.state.update(cx, |state, cx| state.transfer(collection, team, cx));
                    });
                },
                cx,
            )
            .into_any_element(),
        )
    }

    fn render_grant(&self, index: usize, grant: &Grant, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let kind = match grant.grantee {
            Grantee::Account(_) => t!("access.account"),
            Grantee::Team(_) => t!("access.team"),
        };
        let (state, collection, grantee) = (self.state.clone(), self.id(), grant.grantee.clone());
        let (removed_state, removed_collection, removed) = (state.clone(), collection.clone(), grantee.clone());
        h_flex()
            .id(("grant", index))
            .gap_2()
            .py_1()
            .items_center()
            .text_sm()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(crate::views::ellipsis_text(grant.name.clone())),
            )
            .child(div().w(rems(4.3)).text_xs().text_color(muted).child(kind.to_string()))
            .child(
                pick(
                    ("grant-role", index),
                    i18n::collection_role(grant.role),
                    roles(),
                    Some(grant.role),
                    false,
                    move |role, _, cx| {
                        let (collection, grantee) = (collection.clone(), grantee.clone());
                        state.update(cx, |state, cx| state.set_grant(collection, grantee, Some(role), cx));
                    },
                )
                .compact(),
            )
            .child(
                design::compact_icon_button(Button::new(("grant-remove", index)).ghost())
                    .icon(IconName::Close)
                    .tooltip(t!("common.delete").to_string())
                    .on_click(move |_, _, cx| {
                        let (collection, grantee) = (removed_collection.clone(), removed.clone());
                        removed_state.update(cx, |state, cx| state.set_grant(collection, grantee, None, cx));
                    }),
            )
    }
    fn grant_candidates(&self, owner: Option<&TeamId>, grants: &[Grant], cx: &App) -> Vec<(Grantee, String)> {
        let state = self.state.read(cx);
        let teams = state.me().map(|me| me.teams.as_slice()).unwrap_or(&[]);
        let me = state.me().map(|me| &me.account.id);
        let shared = |grantee: &Grantee| grants.iter().any(|grant| &grant.grantee == grantee);
        let mut candidates: Vec<(Grantee, String)> = teams
            .iter()
            .filter(|team| Some(&team.id) != owner && !team.personal)
            .map(|team| {
                (
                    Grantee::Team(team.id.clone()),
                    t!("access.team_named", name = team.name).to_string(),
                )
            })
            .filter(|(grantee, _)| !shared(grantee))
            .collect();
        candidates.extend(
            state
                .accounts()
                .iter()
                .filter(|account| !account.disabled && Some(&account.id) != me)
                .map(|account| {
                    (
                        Grantee::Account(account.id.clone()),
                        format!("{} ({})", account.label(), account.name),
                    )
                })
                .filter(|(grantee, _)| !shared(grantee)),
        );
        candidates
    }

    fn grants_list_max_h(&self, window: &Window, cx: &App) -> Pixels {
        let rem = cx.theme().font_size;
        let reserve = px(185.) + rem * if self.moving.is_some() { 18.5 } else { 11.2 };
        (window.bounds().size.height - reserve).clamp(px(72.), px(240.))
    }

    fn render_add_grant_bar(&self, candidates: Vec<(Grantee, String)>, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self
            .add
            .as_ref()
            .and_then(|add| candidates.iter().find(|(grantee, _)| grantee == add))
            .map(|(_, label)| label.clone());
        let view = cx.entity().downgrade();
        h_flex()
            .gap_2()
            .items_center()
            .child(pick(
                "grant-add-who",
                chosen.unwrap_or_else(|| t!("access.pick").to_string()),
                candidates,
                self.add.clone(),
                false,
                {
                    let view = view.clone();
                    move |grantee, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.add = Some(grantee);
                            cx.notify();
                        });
                    }
                },
            ))
            .child(pick(
                "grant-add-role",
                i18n::collection_role(self.add_role),
                roles(),
                Some(self.add_role),
                false,
                move |role, _, cx| {
                    let _ = view.update(cx, |this, cx| {
                        this.add_role = role;
                        cx.notify();
                    });
                },
            ))
            .child(div().flex_1())
            .child(
                Button::new("grant-add")
                    .primary()
                    .label(t!("access.share").to_string())
                    .disabled(self.add.is_none())
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(grantee) = this.add.take() {
                            let (collection, role) = (this.id(), this.add_role);
                            this.state
                                .update(cx, |state, cx| state.set_grant(collection, grantee, Some(role), cx));
                        }
                    })),
            )
            .into_any_element()
    }
}

impl Render for AccessEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, border) = (theme.muted_foreground, theme.border);
        let state = self.state.read(cx);
        let teams = state.me().map(|me| me.teams.clone()).unwrap_or_default();
        let grants: Vec<Grant> = state
            .grants(&self.collection.id)
            .map(<[Grant]>::to_vec)
            .unwrap_or_default();
        let owner = self.collection.owner.clone();
        let owner_name = teams
            .iter()
            .find(|team| Some(&team.id) == owner.as_ref())
            .map(|team| team.name.clone())
            .unwrap_or_else(|| t!("access.other_team").to_string());
        let team_options: Vec<(TeamId, String)> =
            teams.iter().map(|team| (team.id.clone(), team.name.clone())).collect();
        let candidates = self.grant_candidates(owner.as_ref(), &grants, cx);
        let view = cx.entity().downgrade();
        let names = team_options.clone();
        let current_owner = owner.clone();
        let grants_max_h = self.grants_list_max_h(window, cx);
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().text_sm().w(rems(7.85)).child(t!("access.belongs_to").to_string()))
                    .child(pick("access-owner", owner_name, team_options, owner, false, {
                        move |team: TeamId, _, cx| {
                            if Some(&team) == current_owner.as_ref() {
                                return;
                            }
                            let name = names
                                .iter()
                                .find(|(id, _)| id == &team)
                                .map(|(_, name)| name.clone())
                                .unwrap_or_default();
                            let _ = view.update(cx, |this, cx| {
                                this.moving = Some((team, name));
                                cx.notify();
                            });
                        }
                    })),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(t!("access.owner_hint").to_string()),
            )
            .children(self.render_moving(cx))
            .child(
                div()
                    .pt_2()
                    .border_t_1()
                    .border_color(border)
                    .text_xs()
                    .text_color(muted)
                    .child(t!("access.shared_with").to_string()),
            )
            .child(
                v_flex()
                    .id("grants")
                    .max_h(grants_max_h)
                    .overflow_y_scrollbar()
                    .when(grants.is_empty(), |this| {
                        this.child(
                            div()
                                .py_2()
                                .text_sm()
                                .text_color(muted)
                                .child(t!("access.none").to_string()),
                        )
                    })
                    .children(
                        grants
                            .iter()
                            .enumerate()
                            .map(|(index, grant)| self.render_grant(index, grant, cx).into_any_element()),
                    ),
            )
            .child(self.render_add_grant_bar(candidates, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_core::AccountId;
    use cyberapi_core::access::TeamRole;
    use cyberapi_core::directory::{
        AccountInfo, IssuedMcpToken, McpToken, Me, Member, NewInvite, NewMcpToken, SessionInfo, Team, TeamPlace,
    };
    use cyberapi_core::{InviteId, McpTokenId};
    use cyberapi_http::{HttpEngine, PreparedRequest, SendError, SendFuture};
    use cyberapi_store::{AccountEdit, DirectoryStore, MemoryStore, StoreFuture};
    use gpui_kit::component::{Root, Theme, ThemeMode};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, TestAppContext, size};
    use std::sync::Arc;

    struct NoEngine;
    impl HttpEngine for NoEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(async {
                Err(SendError::Invalid {
                    message: "unused".into(),
                })
            })
        }
    }

    struct MockAccessDir;
    impl DirectoryStore for MockAccessDir {
        fn me(&self) -> StoreFuture<Me> {
            Box::pin(async {
                Ok(Me {
                    account: AccountInfo {
                        id: AccountId::new("a1"),
                        name: "mgr".into(),
                        display_name: "Manager".into(),
                        admin: false,
                        disabled: false,
                        demo: false,
                        active_sessions: 1,
                    },
                    teams: vec![Team {
                        id: TeamId::new("t1"),
                        name: "Core".into(),
                        personal: false,
                        role: TeamRole::Owner,
                    }],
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
            let list = (0..12)
                .map(|i| Grant {
                    grantee: Grantee::Account(AccountId::new(format!("g{i}"))),
                    name: format!("User {i}"),
                    role: CollectionRole::Editor,
                })
                .collect();
            Box::pin(async move { Ok(list) })
        }
        fn set_grant(&self, _: CollectionId, _: Grantee, _: Option<CollectionRole>) -> StoreFuture<()> {
            unreachable!()
        }
        fn transfer(&self, _: CollectionId, _: TeamId) -> StoreFuture<()> {
            unreachable!()
        }
        fn invites(&self) -> StoreFuture<Vec<cyberapi_core::directory::Invite>> {
            Box::pin(async { Ok(Vec::new()) })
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
            Box::pin(async { Ok(Vec::new()) })
        }
        fn revoke_session(&self, _: String) -> StoreFuture<()> {
            Box::pin(async { Ok(()) })
        }
        fn revoke_other_sessions(&self) -> StoreFuture<u32> {
            Box::pin(async { Ok(0) })
        }
        fn revoke_account_sessions(&self, _: AccountId) -> StoreFuture<u32> {
            Box::pin(async { Ok(0) })
        }
    }

    struct BlankHost;
    impl Render for BlankHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    #[gpui_kit::test]
    async fn access_dialog_footer_fits_at_900x600_at_18px(cx: &mut TestAppContext) {
        let store = MemoryStore::new();
        let extras = crate::Extras {
            directory: Some(Arc::new(MockAccessDir)),
            sign_out: Some(Arc::new(|| Box::pin(async {}))),
            ..Default::default()
        };
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            AppStore::for_test_with(store.storage(), Arc::new(NoEngine), extras, cx);
            Theme::change(ThemeMode::Dark, None, cx);
            Theme::update(cx, |theme| {
                theme.font_size = px(18.);
            });
        });
        let collection = Collection {
            id: CollectionId::new("c1"),
            name: "Payments".into(),
            owner: Some(TeamId::new("t1")),
            role: CollectionRole::Manager,
            ..Default::default()
        };
        let handle: AnyWindowHandle = cx
            .open_window(size(px(900.), px(600.)), |window, cx| {
                window.set_rem_size(px(18.));
                Root::new(cx.new(|_| BlankHost), window, cx)
            })
            .into();
        cx.update_window(handle, |_, window, cx| {
            open_access_dialog(collection, |_| {}, window, cx)
        })
        .expect("open access dialog");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            let surface = window.find("surface");
            let footer_close = window
                .within("gpui_component::dialog::footer::DialogFooter")
                .find("close");
            let grant_add = window.find("grant-add");
            let close_bounds = footer_close.bounds();
            let add_bounds = grant_add.bounds();
            assert!(footer_close.visible());
            assert!(grant_add.visible());
            assert!(close_bounds.size.width < px(160.));
            assert_eq!(close_bounds.size.height, design::FORM_CONTROL_HEIGHT.to_pixels(px(18.)));
            assert!(
                add_bounds.bottom() <= close_bounds.top() - px(14.),
                "grant-add clipped: add={add_bounds:?} close={close_bounds:?}"
            );
            assert!(close_bounds.bottom() <= surface.bounds().bottom());
            assert!(close_bounds.bottom() <= px(600.));
            window
                .within("gpui_component::dialog::footer::DialogFooter")
                .click("close", cx);
            assert!(!window.has_active_dialog(cx));
        })
        .expect("verify access dialog at 900x600 18px");
    }
}
