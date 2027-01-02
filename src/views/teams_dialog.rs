//! The reader's teams (`docs/architecture.md` §9.1, browser build): make
//! one, rename, delete or leave it, and choose who is in it and as what —
//! an account there is already, or someone invited to make one
//! (`docs/server-sync.md` §5). What the reader may not change is shown, not
//! offered.

use crate::i18n;
use crate::states::{AppStore, DirectoryDone, DirectoryEvent, DirectoryState};
use crate::views::design;
use crate::views::inline_confirm::inline_confirm;
use crate::views::invites::{copy_link, invites_section};
use crate::views::pick::pick;
use cyberapi_core::access::TeamRole;
use cyberapi_core::directory::{Member, Team, TeamPlace};
use cyberapi_core::{AccountId, TeamId};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px, rems,
};
use rust_i18n::t;
use std::rc::Rc;

const ROLES: [TeamRole; 3] = [TeamRole::Member, TeamRole::Admin, TeamRole::Owner];

pub fn open_teams_dialog(window: &mut Window, cx: &mut App) {
    let Some(directory) = AppStore::global(cx).directory(cx) else {
        return;
    };
    let state = cx.new(|_| DirectoryState::new(directory));
    let editor = cx.new(|cx| TeamsEditor::new(state, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        crate::views::design::standard_dialog(dialog, cx)
            .title(t!("teams.title").to_string())
            .w(rems(58.5).to_pixels(cx.theme().font_size))
            .child(crate::views::dialog_body(editor.clone()))
            .footer(design::dialog_close_footer(t!("common.close").to_string()))
            // Enter is a field's own, not the dialog's to close on.
            .on_ok(|_, _, _| false)
    });
}

/// The roles `mine` may give: an owner gives any, an admin not owner.
fn roles_given_by(mine: TeamRole) -> Vec<(TeamRole, String)> {
    ROLES
        .into_iter()
        .filter(|role| mine == TeamRole::Owner || *role != TeamRole::Owner)
        .map(|role| (role, i18n::team_role(role)))
        .collect()
}

/// Whether `mine` may change or remove a member who is `theirs`.
fn may_change(mine: TeamRole, theirs: TeamRole) -> bool {
    mine >= TeamRole::Admin && (theirs != TeamRole::Owner || mine == TeamRole::Owner)
}

/// What a confirmed change does.
type TeamChange = Rc<dyn Fn(&mut DirectoryState, &mut Context<DirectoryState>)>;

/// A change to a team waiting for the reader to confirm it.
struct Pending {
    team: TeamId,
    title: String,
    description: String,
    ok: String,
    then: TeamChange,
}

struct TeamsEditor {
    state: Entity<DirectoryState>,
    selected: Option<TeamId>,
    /// A team just made, selected before the list read again has it: until
    /// then it is not a selection that is gone.
    awaited: Option<TeamId>,
    pending: Option<Pending>,
    new_team: Entity<InputState>,
    /// The selected team's name, where the reader may change it, and
    /// which team it is the name of.
    name: Option<Entity<InputState>>,
    name_for: Option<TeamId>,
    add_account: Option<AccountId>,
    add_role: TeamRole,
    _name_subscription: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl TeamsEditor {
    fn new(state: Entity<DirectoryState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        state.update(cx, |state, cx| {
            state.reload_me(cx);
            state.reload_accounts(cx);
            state.load_invites(cx);
        });
        let new_team = cx.new(|cx| InputState::new(window, cx).placeholder(t!("teams.new_placeholder").to_string()));
        let subscriptions = vec![
            cx.observe_in(&state, window, |this, state, window, cx| {
                // The first team once they are read, or again when the
                // selected one is gone.
                let teams: Vec<Team> = state.read(cx).me().map(|me| me.teams.clone()).unwrap_or_default();
                let listed = |id: &TeamId| teams.iter().any(|team| &team.id == id);
                if this.awaited.as_ref().is_some_and(listed) {
                    this.awaited = None;
                }
                let gone = this.awaited.is_none() && this.selected.as_ref().is_none_or(|selected| !listed(selected));
                if gone && let Some(first) = teams.first() {
                    this.select(first.id.clone(), window, cx);
                }
                // A team just made is in the list only now.
                this.sync_name(window, cx);
                cx.notify();
            }),
            cx.subscribe_in(&state, window, |this, _, event, window, cx| match event {
                DirectoryEvent::Done(DirectoryDone::TeamCreated(team)) => {
                    this.new_team.update(cx, |input, cx| input.set_value("", window, cx));
                    this.awaited = Some(team.clone());
                    this.select(team.clone(), window, cx);
                }
                DirectoryEvent::Done(DirectoryDone::InviteCreated(link)) => copy_link(link, window, cx),
                DirectoryEvent::Done(_) => {}
                DirectoryEvent::Failed(error) => {
                    window.push_notification(Notification::error(i18n::store_error(error)), cx);
                }
            }),
            cx.subscribe_in(&new_team, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.create(window, cx);
                }
            }),
        ];
        Self {
            state,
            selected: None,
            awaited: None,
            pending: None,
            new_team,
            name: None,
            name_for: None,
            add_account: None,
            add_role: TeamRole::Member,
            _name_subscription: None,
            _subscriptions: subscriptions,
        }
    }

    fn team(&self, cx: &App) -> Option<Team> {
        let selected = self.selected.as_ref()?;
        let me = self.state.read(cx).me()?;
        me.teams.iter().find(|team| &team.id == selected).cloned()
    }

    fn select(&mut self, id: TeamId, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some(id.clone());
        self.pending = None;
        self.add_account = None;
        self.add_role = TeamRole::Member;
        self.sync_name(window, cx);
        self.state.update(cx, |state, cx| state.load_members(id, cx));
        cx.notify();
    }

    /// The name is a field only where the reader may change it.
    fn sync_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let team = self
            .team(cx)
            .filter(|team| !team.personal && team.role >= TeamRole::Admin);
        let wanted = team.as_ref().map(|team| team.id.clone());
        if self.name_for == wanted {
            return;
        }
        self.name_for = wanted;
        self.name = None;
        self._name_subscription = None;
        if let Some(team) = team {
            let input = cx.new(|cx| InputState::new(window, cx).default_value(team.name.clone()));
            let renamed = team.id.clone();
            self._name_subscription = Some(cx.subscribe_in(&input, window, move |this, input, event, _, cx| {
                if matches!(event, InputEvent::Blur | InputEvent::PressEnter { .. }) {
                    let name = input.read(cx).value().trim().to_string();
                    let current = this.team(cx).map(|team| team.name).unwrap_or_default();
                    if !name.is_empty() && name != current {
                        let team = renamed.clone();
                        this.state.update(cx, |state, cx| state.rename_team(team, name, cx));
                    }
                }
            }));
            self.name = Some(input);
        }
    }

    fn create(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let name = self.new_team.read(cx).value().trim().to_string();
        if !name.is_empty() {
            self.state.update(cx, |state, cx| state.create_team(name, cx));
        }
    }

    /// Asks in the right column before `then` changes `team`.
    fn confirm(
        &mut self,
        team: TeamId,
        title: String,
        description: String,
        ok: String,
        cx: &mut Context<Self>,
        then: impl Fn(&mut DirectoryState, &mut Context<DirectoryState>) + 'static,
    ) {
        self.pending = Some(Pending {
            team,
            title,
            description,
            ok,
            then: Rc::new(then),
        });
        cx.notify();
    }

    fn render_pending(&self, team: &TeamId, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pending = self.pending.as_ref().filter(|pending| &pending.team == team)?;
        let (cancelled, confirmed) = (cx.entity().downgrade(), cx.entity().downgrade());
        Some(
            inline_confirm(
                pending.title.clone(),
                pending.description.clone(),
                None,
                pending.ok.clone(),
                move |_, cx| {
                    let _ = cancelled.update(cx, |this, cx| {
                        this.pending = None;
                        cx.notify();
                    });
                },
                move |_, cx| {
                    let _ = confirmed.update(cx, |this, cx| {
                        if let Some(pending) = this.pending.take() {
                            this.state.update(cx, |state, cx| (pending.then)(state, cx));
                        }
                        cx.notify();
                    });
                },
                cx,
            )
            .into_any_element(),
        )
    }

    fn render_teams(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, active, radius, rem) = (theme.muted_foreground, theme.accent, theme.radius, theme.font_size);
        let wash = crate::views::design::active_wash(cx);
        let teams: Vec<Team> = self.state.read(cx).me().map(|me| me.teams.clone()).unwrap_or_default();
        let selected = self.selected.clone();
        let list_h = (window.bounds().size.height - px(190.) - rem * 6.5).clamp(px(140.), px(340.));
        v_flex()
            .w(rems(17.))
            .flex_none()
            .gap_2()
            .child(
                v_flex()
                    .id("teams")
                    .h(list_h)
                    .overflow_y_scrollbar()
                    .gap_0p5()
                    .children(teams.into_iter().enumerate().map(|(index, team)| {
                        let id = team.id.clone();
                        let is_selected = selected.as_ref() == Some(&team.id);
                        let press_bg = if is_selected { active.blend(wash) } else { wash };
                        let role = if team.personal {
                            t!("teams.personal").to_string()
                        } else {
                            i18n::team_role(team.role)
                        };
                        h_flex()
                            .id(("team", index))
                            .px_2()
                            .py_1p5()
                            .gap_2()
                            .rounded(radius)
                            .when(is_selected, |this| this.bg(active))
                            .hover(move |style| style.bg(active))
                            .active(move |style| style.bg(press_bg))
                            .on_click(cx.listener(move |this, _, window, cx| this.select(id.clone(), window, cx)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_sm()
                                    .child(crate::views::ellipsis_text(team.name.clone())),
                            )
                            .child(div().text_xs().text_color(muted).child(role))
                    })),
            )
            .child(
                h_flex()
                    .gap_1()
                    .child(div().flex_1().child(design::form_input(Input::new(&self.new_team))))
                    .child(
                        Button::new("team-create")
                            .primary()
                            .icon(IconName::Plus)
                            .tooltip(t!("teams.create").to_string())
                            .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
                    ),
            )
    }

    fn render_member(&self, index: usize, member: &Member, team: &Team, cx: &mut Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let me = self.state.read(cx).me().map(|me| me.account.id.clone());
        let mine = member.account.id == me.clone().unwrap_or_default();
        let changeable = !team.personal && !mine && may_change(team.role, member.role);
        let (state, team_id, account) = (self.state.clone(), team.id.clone(), member.account.id.clone());
        let (removed_state, removed_team, removed_account) = (state.clone(), team_id.clone(), account.clone());
        h_flex()
            .id(("member", index))
            .gap_2()
            .py_1()
            .items_center()
            .text_sm()
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1p5()
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .child(crate::views::ellipsis_text(member.account.label().to_string())),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_xs()
                            .text_color(muted)
                            .child(crate::views::ellipsis_text(member.account.name.clone())),
                    )
                    .when(mine, |this| {
                        this.child(div().text_xs().text_color(muted).child(t!("teams.you").to_string()))
                    }),
            )
            .child(
                pick(
                    ("member-role", index),
                    i18n::team_role(member.role),
                    roles_given_by(team.role),
                    Some(member.role),
                    !changeable,
                    move |role, _, cx| {
                        let (team, account) = (team_id.clone(), account.clone());
                        state.update(cx, |state, cx| state.set_member(team, account, Some(role), cx));
                    },
                )
                .compact(),
            )
            .child(
                design::compact_icon_button(Button::new(("member-remove", index)).ghost())
                    .icon(IconName::Close)
                    .tooltip(t!("teams.remove").to_string())
                    .disabled(!changeable)
                    .on_click(move |_, _, cx| {
                        let (team, account) = (removed_team.clone(), removed_account.clone());
                        removed_state.update(cx, |state, cx| state.set_member(team, account, None, cx));
                    }),
            )
            .into_any_element()
    }

    fn render_add_member_bar(
        &self,
        team: &Team,
        candidates: Vec<(AccountId, String)>,
        chosen: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let border = cx.theme().border;
        let add_team = team.id.clone();
        let invite_team = team.id.clone();
        h_flex()
            .gap_2()
            .flex_wrap()
            .pt_2()
            .border_t_1()
            .border_color(border)
            .items_center()
            .child(pick(
                "member-add-account",
                chosen.unwrap_or_else(|| t!("teams.pick_account").to_string()),
                candidates,
                self.add_account.clone(),
                false,
                {
                    let view = cx.entity().downgrade();
                    move |account, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.add_account = Some(account);
                            cx.notify();
                        });
                    }
                },
            ))
            .child(pick(
                "member-add-role",
                i18n::team_role(self.add_role),
                roles_given_by(team.role),
                Some(self.add_role),
                false,
                {
                    let view = cx.entity().downgrade();
                    move |role, _, cx| {
                        let _ = view.update(cx, |this, cx| {
                            this.add_role = role;
                            cx.notify();
                        });
                    }
                },
            ))
            .child(div().flex_1())
            .child(
                Button::new("member-invite")
                    .outline()
                    .label(t!("teams.invite").to_string())
                    .tooltip(t!("teams.invite_hint").to_string())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let place = TeamPlace {
                            team: invite_team.clone(),
                            role: this.add_role,
                        };
                        this.state.update(cx, |state, cx| state.create_invite(Some(place), cx));
                    })),
            )
            .child(
                Button::new("member-add")
                    .primary()
                    .label(t!("teams.add_member").to_string())
                    .disabled(self.add_account.is_none())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(account) = this.add_account.take() {
                            let (team, role) = (add_team.clone(), this.add_role);
                            this.state
                                .update(cx, |state, cx| state.set_member(team, account, Some(role), cx));
                        }
                    })),
            )
            .into_any_element()
    }

    fn render_team_header(&self, team: &Team, me: AccountId, cx: &mut Context<Self>) -> AnyElement {
        let title: AnyElement = match &self.name {
            Some(input) => div()
                .flex_1()
                .child(design::compact_input(Input::new(input)))
                .into_any_element(),
            None => div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .font_semibold()
                .child(crate::views::ellipsis_text(team.name.clone()))
                .into_any_element(),
        };
        let (leave_name, delete_name) = (team.name.clone(), team.name.clone());
        let (leave_team, delete_team) = (team.id.clone(), team.id.clone());
        h_flex()
            .gap_2()
            .items_center()
            .child(title)
            .when(!team.personal, |this| {
                this.child(
                    design::compact_button(Button::new("team-leave").outline())
                        .label(t!("teams.leave").to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let (team, me) = (leave_team.clone(), me.clone());
                            this.confirm(
                                team.clone(),
                                t!("teams.leave_title", name = leave_name).to_string(),
                                t!("teams.leave_description").to_string(),
                                t!("teams.leave").to_string(),
                                cx,
                                move |state, cx| state.set_member(team.clone(), me.clone(), None, cx),
                            );
                        })),
                )
            })
            .when(!team.personal && team.role == TeamRole::Owner, |this| {
                this.child(
                    design::compact_button(Button::new("team-delete").outline())
                        .label(t!("teams.delete").to_string())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let team = delete_team.clone();
                            this.confirm(
                                team.clone(),
                                t!("teams.delete_title", name = delete_name).to_string(),
                                t!("teams.delete_description").to_string(),
                                t!("common.delete").to_string(),
                                cx,
                                move |state, cx| state.delete_team(team.clone(), cx),
                            );
                        })),
                )
            })
            .into_any_element()
    }

    fn render_team(&self, team: Team, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, rem) = (theme.muted_foreground, theme.font_size);
        let state = self.state.read(cx);
        let members: Vec<Member> = state.members(&team.id).map(<[Member]>::to_vec).unwrap_or_default();
        let candidates: Vec<(AccountId, String)> = state
            .accounts()
            .iter()
            .filter(|account| !account.disabled && !members.iter().any(|member| member.account.id == account.id))
            .map(|account| (account.id.clone(), format!("{} ({})", account.label(), account.name)))
            .collect();
        let chosen = self
            .add_account
            .as_ref()
            .and_then(|id| candidates.iter().find(|(candidate, _)| candidate == id))
            .map(|(_, label)| label.clone());
        let adds = !team.personal && team.role >= TeamRole::Admin;
        let me = state.me().map(|me| me.account.id.clone()).unwrap_or_default();
        let pending = self.render_pending(&team.id, cx);
        let invites = invites_section(&self.state, Some(&team.id), cx);
        let mut reserve = px(180.) + rem * 7.2;
        if adds {
            let wrap_extra = if window.bounds().size.width < px(1100.) {
                4.4
            } else {
                2.2
            };
            reserve += px(16.) + rem * wrap_extra;
        }
        if team.personal {
            reserve += px(12.) + rem * 2.6;
        }
        if pending.is_some() {
            reserve += px(20.) + rem * 6.5;
        }
        if invites.is_some() {
            reserve += px(16.) + rem * 4.5;
        }
        let members_h = (window.bounds().size.height - reserve).clamp(px(90.), px(250.));
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_3()
            .child(self.render_team_header(&team, me, cx))
            .children(pending)
            .when(team.personal, |this| {
                this.child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child(t!("teams.personal_hint").to_string()),
                )
            })
            .child(div().text_xs().text_color(muted).child(t!("teams.members").to_string()))
            .child(
                v_flex().id("members").h(members_h).overflow_y_scrollbar().children(
                    members
                        .iter()
                        .enumerate()
                        .map(|(index, member)| self.render_member(index, member, &team, cx)),
                ),
            )
            .when(adds, |this| {
                this.child(self.render_add_member_bar(&team, candidates, chosen, cx))
            })
            .when_some(invites, |this, invites| this.child(invites))
            .into_any_element()
    }
}

impl Render for TeamsEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let team = self.team(cx);
        let right: AnyElement = match team {
            Some(team) => self.render_team(team, window, cx),
            None => div()
                .flex_1()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(SharedString::from(t!("teams.none").to_string()))
                .into_any_element(),
        };
        h_flex()
            .gap_4()
            .items_stretch()
            .child(
                div()
                    .pr_4()
                    .border_r_1()
                    .border_color(crate::views::design::subtle_hairline(cx))
                    .child(self.render_teams(window, cx)),
            )
            .child(right)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admins_do_not_touch_owners() {
        assert!(may_change(TeamRole::Owner, TeamRole::Owner));
        assert!(may_change(TeamRole::Admin, TeamRole::Member));
        assert!(!may_change(TeamRole::Admin, TeamRole::Owner));
        assert!(!may_change(TeamRole::Member, TeamRole::Member));
        assert_eq!(roles_given_by(TeamRole::Admin).len(), 2);
        assert_eq!(roles_given_by(TeamRole::Owner).len(), 3);
    }

    #[gpui_kit::test]
    async fn teams_dialog_footer_fits_at_900x600_at_18px(cx: &mut gpui_kit::TestAppContext) {
        use cyberapi_core::access::CollectionRole;
        use cyberapi_core::directory::{
            AccountInfo, Grant, IssuedMcpToken, McpToken, Me, NewInvite, NewMcpToken, SessionInfo,
        };
        use cyberapi_core::{CollectionId, InviteId, McpTokenId};
        use cyberapi_http::{HttpEngine, PreparedRequest, SendError, SendFuture};
        use cyberapi_store::{AccountEdit, DirectoryStore, MemoryStore, StoreFuture};
        use gpui_kit::component::{Root, Theme, ThemeMode};
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{AnyWindowHandle, AppContext as _, size};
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

        struct MockTeamsDir;
        impl DirectoryStore for MockTeamsDir {
            fn me(&self) -> StoreFuture<Me> {
                Box::pin(async {
                    Ok(Me {
                        account: AccountInfo {
                            id: AccountId::new("a1"),
                            name: "owner".into(),
                            display_name: "Owner".into(),
                            admin: true,
                            disabled: false,
                            demo: false,
                            active_sessions: 1,
                        },
                        teams: (0..12)
                            .map(|i| Team {
                                id: TeamId::new(format!("t{i}")),
                                name: format!("Team {i}"),
                                personal: false,
                                role: TeamRole::Owner,
                            })
                            .collect(),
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
                let list = (0..15)
                    .map(|i| Member {
                        account: AccountInfo {
                            id: AccountId::new(format!("m{i}")),
                            name: format!("user_{i}"),
                            display_name: format!("User {i}"),
                            admin: false,
                            disabled: false,
                            demo: false,
                            active_sessions: 0,
                        },
                        role: if i == 0 { TeamRole::Owner } else { TeamRole::Member },
                    })
                    .collect();
                Box::pin(async move { Ok(list) })
            }
            fn set_member(&self, _: TeamId, _: AccountId, _: Option<TeamRole>) -> StoreFuture<()> {
                unreachable!()
            }
            fn grants(&self, _: CollectionId) -> StoreFuture<Vec<Grant>> {
                unreachable!()
            }
            fn set_grant(
                &self,
                _: CollectionId,
                _: cyberapi_core::access::Grantee,
                _: Option<CollectionRole>,
            ) -> StoreFuture<()> {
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

        let store = MemoryStore::new();
        let extras = crate::Extras {
            directory: Some(Arc::new(MockTeamsDir)),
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
        let handle: AnyWindowHandle = cx
            .open_window(size(px(900.), px(600.)), |window, cx| {
                window.set_rem_size(px(18.));
                Root::new(cx.new(|_| BlankHost), window, cx)
            })
            .into();
        cx.update_window(handle, |_, window, cx| open_teams_dialog(window, cx))
            .expect("open teams dialog");
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            let surface = window.find("surface");
            let footer_close = window
                .within("gpui_component::dialog::footer::DialogFooter")
                .find("close");
            let add_member = window.find("member-add");
            let close_bounds = footer_close.bounds();
            let add_bounds = add_member.bounds();
            assert!(footer_close.visible());
            assert!(
                add_member.visible(),
                "member-add not visible: add={add_bounds:?} close={close_bounds:?} surface={:?}",
                surface.bounds()
            );
            assert!(close_bounds.size.width < px(160.));
            assert_eq!(close_bounds.size.height, design::FORM_CONTROL_HEIGHT.to_pixels(px(18.)));
            assert!(
                add_bounds.bottom() <= close_bounds.top() - px(14.),
                "member-add clipped vertically: add={add_bounds:?} close={close_bounds:?}"
            );
            assert!(
                add_bounds.right() <= surface.bounds().right() - px(16.),
                "member-add clipped horizontally: add={add_bounds:?} surface={:?}",
                surface.bounds()
            );
            assert!(close_bounds.bottom() <= surface.bounds().bottom());
            assert!(close_bounds.bottom() <= px(600.));
            window
                .within("gpui_component::dialog::footer::DialogFooter")
                .click("close", cx);
            assert!(!window.has_active_dialog(cx));
        })
        .expect("verify teams dialog at 900x600 18px");
    }
}
