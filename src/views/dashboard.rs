//! The project list (M2): find, order, open, create, edit and delete
//! projects. The data and the changes belong to `DashboardState`; this draws
//! them and forwards what the reader asks for.

mod keyboard;

use super::workspace::ProjectImportSource;
use crate::i18n;
use crate::states::{AppStore, DashboardEvent, DashboardState, Load, ProjectSourceEdit, ServerStatus};
use crate::views::group_dialog::open_group_dialog;
use crate::views::marked::marked;
use crate::views::name_dialog::ok_button;
use crate::views::open_access_dialog;
use crate::views::open_merge_conflict_dialog;
use crate::views::pick::pick;
use cyberapi_core::access::CollectionRole;
use cyberapi_core::collection::{SortOrder, group_names, group_of, grouped};
use cyberapi_core::directory::Team;
use cyberapi_core::format::{Ago, ago};
use cyberapi_core::model::{Collection, ImportSource};
use cyberapi_core::prefs::{DEFAULT_SOURCE_SYNC_MINUTES, SOURCE_SYNC_INTERVALS, WorkspacePrefs};
use cyberapi_core::{CollectionId, TeamId, Timestamp};
use cyberapi_store::{CollectionEdit, NewCollection};
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::dialog::{DialogClose, DialogFooter};
use gpui_kit::component::empty::{
    Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, Hsla,
    InteractiveElement as _, IntoElement, KeyBinding, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, WeakEntity, Window, div, px, rems,
};
use rust_i18n::t;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

gpui_kit::actions!(dashboard, [FocusSearch]);

pub(crate) use keyboard::{CardDown, CardLeft, CardRight, CardUp};

pub(crate) const KEY_CONTEXT: &str = "Dashboard";

/// `secondary-f` puts the caret in the search box, as zedis's list does.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([super::secondary_binding(
        cx,
        "secondary-f",
        FocusSearch,
        Some(KEY_CONTEXT),
    )]);
    keyboard::bind_keys(cx);
}

/// The same with Cmd, for a page in a Mac's browser, where `secondary` is
/// Ctrl (`workspace::bind_mac_page_keys`).
pub fn bind_mac_page_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("cmd-f", FocusSearch, Some(KEY_CONTEXT))]);
}

/// Every order the sort menu offers, in its order.
const SORT_ORDERS: [SortOrder; 5] = [
    SortOrder::LastModified,
    SortOrder::NameAsc,
    SortOrder::NameDesc,
    SortOrder::NewestFirst,
    SortOrder::OldestFirst,
];

fn sort_label(order: SortOrder) -> SharedString {
    match order {
        SortOrder::LastModified => t!("dashboard.sort_last_modified"),
        SortOrder::NameAsc => t!("dashboard.sort_name_asc"),
        SortOrder::NameDesc => t!("dashboard.sort_name_desc"),
        SortOrder::OldestFirst => t!("dashboard.sort_oldest_first"),
        SortOrder::NewestFirst => t!("dashboard.sort_newest_first"),
    }
    .to_string()
    .into()
}

pub struct DashboardView {
    state: Entity<DashboardState>,
    search: Entity<InputState>,
    highlighted: Option<CollectionId>,
    grid_scroll: ScrollHandle,
    reveal_highlighted: Rc<Cell<bool>>,
    /// The page's keys reach it from wherever focus is on it.
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl DashboardView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = AppStore::global(cx).clone();
        let scope = store.draft_scope(cx);
        let server = store.server().cloned();
        let state = cx.new(|cx| DashboardState::new(store.storage().clone(), scope, server, cx));
        let search = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("dashboard.search").to_string())
                .clean_on_escape()
        });
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            // The sort order lives in the application's settings, and the
            // drafts are the signed-in reader's.
            cx.observe(store.state(), |this, _, cx| {
                let scope = AppStore::global(cx).draft_scope(cx);
                this.state.update(cx, |state, cx| state.set_scope(scope, cx));
                cx.notify();
            }),
            cx.subscribe_in(&state, window, |_, this_state, event, window, cx| match event {
                DashboardEvent::Failed(error) => {
                    window.push_notification(Notification::error(i18n::store_error(error)), cx);
                }
                DashboardEvent::SourceFailed(why) => {
                    window.push_notification(Notification::error(why.clone()), cx);
                }
                DashboardEvent::Deleted(id) => {
                    let app = AppStore::global(cx).state().clone();
                    app.update(cx, |app, cx| app.forget_project(id, cx));
                }
                // A new project is made to be worked in: it opens, and takes
                // in what it was made from (#65).
                DashboardEvent::Created(collection, import) => {
                    let app = AppStore::global(cx).state().clone();
                    app.update(cx, |app, cx| match import {
                        Some(import) => app.open_importing(collection.clone(), import.clone(), cx),
                        None => app.open_collection(collection.clone(), cx),
                    });
                }
                DashboardEvent::Unsynced => {
                    window.push_notification(Notification::info(t!("sync.first_change").to_string()), cx);
                }
                DashboardEvent::NotKept => {
                    window.push_notification(Notification::warning(t!("sync.not_kept").to_string()), cx);
                }
                DashboardEvent::Uploaded(collection) => {
                    window.push_notification(
                        Notification::success(t!("sync.uploaded", name = collection.name).to_string()),
                        cx,
                    );
                }
                DashboardEvent::ImportReport(lost) => {
                    if !lost.is_empty() {
                        let lost = lost.clone();
                        window.defer(cx, move |window, cx| {
                            super::workspace::open_import_report_dialog(lost, window, cx);
                        });
                    }
                }
                DashboardEvent::Synced(collection) => {
                    window.push_notification(
                        Notification::success(t!("sync.synced_project", name = collection.name).to_string()),
                        cx,
                    );
                }
                DashboardEvent::AutoMerged(collection) => {
                    window.push_notification(
                        Notification::success(t!("sync.auto_merged_project", name = collection.name).to_string()),
                        cx,
                    );
                }
                DashboardEvent::MergeConflict(prepared) => {
                    let state = this_state.clone();
                    let id = prepared.collection.id.clone();
                    let prepared = (**prepared).clone();
                    open_merge_conflict_dialog(
                        prepared,
                        window,
                        cx,
                        move |resolved, prev_theirs, rev, local_count, cx| {
                            let id = id.clone();
                            state.update(cx, |state, cx| {
                                state.apply_merge(id, resolved, prev_theirs, rev, local_count, cx);
                            });
                        },
                    );
                }
            }),
            cx.subscribe(&search, |this, _, event, cx| match event {
                InputEvent::Change => {
                    this.highlighted = None;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => this.open_first_found(cx),
                _ => {}
            }),
            // Back to the window: what changed on the server meanwhile.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.state.update(cx, |state, cx| state.refresh(cx));
                }
            }),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            state,
            search,
            highlighted: None,
            grid_scroll: ScrollHandle::new(),
            reveal_highlighted: Rc::new(Cell::new(false)),
            focus,
            _subscriptions: subscriptions,
        }
    }

    /// Enter in the search: the first project it found, as the list
    /// shows them.
    fn open_first_found(&mut self, cx: &mut Context<Self>) {
        let keyword = self.search.read(cx).value().to_string();
        if keyword.trim().is_empty() {
            return;
        }
        let app = AppStore::global(cx).state().clone();
        let prefs = app.read(cx).prefs();
        let first = grouped(
            self.state.read(cx).collections(),
            &prefs.project_groups,
            &keyword,
            prefs.collection_sort,
        )
        .into_iter()
        .find_map(|group| group.collections.first().map(|collection| (*collection).clone()));
        if let Some(collection) = first {
            app.update(cx, |app, cx| app.open_collection(collection, cx));
        }
    }

    /// The form for a new project, or for changing `existing` (F2.2 / F2.3).
    /// #65: paste or pick a collection, then name the project it makes.
    fn open_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let then = move |import: ProjectImportSource, window: &mut Window, cx: &mut App| {
            // Once the import dialog has closed: a page draws one dialog.
            let view = view.clone();
            window.defer(cx, move |window, cx| {
                let _ = view.update(cx, |this, cx| this.open_editor_for(None, Some(import), window, cx));
            });
        };
        super::workspace::open_import_project_dialog(then, window, cx);
    }

    fn open_editor(&mut self, existing: Option<Collection>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_editor_for(existing, None, window, cx);
    }

    /// F2.2 / F2.3; a new project made from `import` is named after it.
    fn open_editor_for(
        &mut self,
        existing: Option<Collection>,
        import: Option<ProjectImportSource>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (title, ok_label) = match (&existing, &import) {
            (Some(_), _) => (t!("dashboard.edit_title"), t!("common.save")),
            (None, Some(_)) => (t!("dashboard.import_title"), t!("common.create")),
            (None, None) => (t!("dashboard.create_title"), t!("common.create")),
        };
        let (title, ok_label): (SharedString, SharedString) = (title.to_string().into(), ok_label.to_string().into());
        let state = self.state.clone();
        let editor = cx.new(|cx| ProjectEditorView::new(state, existing, import, window, cx));
        let focus_once = Cell::new(true);

        window.open_dialog(cx, move |dialog, window, cx| {
            if focus_once.replace(false) {
                let name = editor.read(cx).name.clone();
                name.focus_handle(cx).focus(window, cx);
            }
            let on_ok = {
                let editor = editor.clone();
                move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
                    editor.update(cx, |view, cx| view.submit(cx))
                }
            };
            crate::views::design::standard_dialog(dialog, cx)
                .title(title.clone())
                .w(px(500.))
                .child(crate::views::dialog_body(editor.clone()))
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|button| button.label(t!("common.cancel").to_string())))
                        .child(ok_button("collection-dialog-ok", ok_label.clone(), on_ok.clone())),
                )
                .on_ok(on_ok)
        });
    }

    /// F2.4: name the project and what goes with it before deleting.
    /// The reader's group for `collection`.
    fn open_group(&mut self, collection: Collection, window: &mut Window, cx: &mut Context<Self>) {
        let app = AppStore::global(cx).state().clone();
        let groups = &app.read(cx).prefs().project_groups;
        let current = group_of(groups, &collection.id).unwrap_or_default().to_string();
        let others: Vec<String> = group_names(groups)
            .into_iter()
            .filter(|name| *name != current)
            .collect();
        let id = collection.id.clone();
        open_group_dialog(
            window,
            cx,
            t!("dashboard.group_title", name = collection.name).to_string().into(),
            t!("dashboard.group_placeholder").to_string().into(),
            current,
            others,
            move |name, cx| app.update(cx, |app, cx| app.set_project_group(id.clone(), &name, cx)),
        );
    }

    /// G1: where on the server one of this machine's projects goes — a team
    /// of the account's, or its own space — before it goes there.
    fn open_upload(&mut self, collection: Collection, window: &mut Window, cx: &mut Context<Self>) {
        let Some(server) = AppStore::global(cx).server() else {
            return;
        };
        let ServerStatus::SignedIn(me) = server.read(cx).status() else {
            return;
        };
        let teams = me.teams.clone();
        // A team's first: uploading is mostly for the team.
        let first = teams
            .iter()
            .find(|team| !team.personal)
            .or(teams.first())
            .map(|team| team.id.clone());
        let Some(first) = first else { return };
        let chosen: Rc<RefCell<TeamId>> = Rc::new(RefCell::new(first));
        let state = self.state.clone();
        window.open_dialog(cx, move |dialog, _, cx| {
            let name = |team: &Team| match team.personal {
                true => format!("{} · {}", team.name, t!("teams.personal")),
                false => team.name.clone(),
            };
            let picked = chosen.borrow().clone();
            let label = teams
                .iter()
                .find(|team| team.id == picked)
                .map(name)
                .unwrap_or_default();
            let options: Vec<(TeamId, String)> = teams.iter().map(|team| (team.id.clone(), name(team))).collect();
            let choose = chosen.clone();
            let submit = {
                let (state, chosen, id) = (state.clone(), chosen.clone(), collection.id.clone());
                move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
                    let owner = chosen.borrow().clone();
                    state.update(cx, |state, cx| state.upload(&id, Some(owner), cx));
                    true
                }
            };
            crate::views::design::standard_dialog(dialog, cx)
                .title(t!("sync.upload_title", name = collection.name).to_string())
                .w(px(480.))
                .child(crate::views::dialog_body(
                    v_flex()
                        .gap_3()
                        .child(div().text_sm().child(t!("sync.upload_description").to_string()))
                        .child(
                            v_flex()
                                .gap_1p5()
                                .child(div().text_sm().font_medium().child(t!("dashboard.team").to_string()))
                                .child(h_flex().child(pick(
                                    "upload-team",
                                    label,
                                    options,
                                    Some(picked),
                                    false,
                                    move |id, window, _| {
                                        *choose.borrow_mut() = id;
                                        window.refresh();
                                    },
                                ))),
                        ),
                ))
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|button| button.label(t!("common.cancel").to_string())))
                        .child(crate::views::name_dialog::ok_button(
                            "upload-ok",
                            t!("sync.upload_ok").to_string(),
                            submit.clone(),
                        )),
                )
                .on_ok(submit)
        });
    }

    /// A group of the reader's renamed — into another, merging them — or
    /// undone.
    fn open_rename_group(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let app = AppStore::global(cx).state().clone();
        let others: Vec<String> = group_names(&app.read(cx).prefs().project_groups)
            .into_iter()
            .filter(|other| *other != name)
            .collect();
        open_group_dialog(
            window,
            cx,
            t!("dashboard.rename_group_title", name = name).to_string().into(),
            t!("dashboard.rename_group_placeholder").to_string().into(),
            name.clone(),
            others,
            move |to, cx| app.update(cx, |app, cx| app.rename_group(&name, &to, cx)),
        );
    }

    /// A group of the reader's undone, once asked: its `count` projects go
    /// back to those in none. The projects themselves are not touched.
    fn confirm_ungroup(&mut self, name: String, count: usize, window: &mut Window, cx: &mut Context<Self>) {
        let app = AppStore::global(cx).state().clone();
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let (app, name) = (app.clone(), name.clone());
            crate::views::design::standard_alert(alert, cx)
                .title(t!("dashboard.ungroup_title", name = name).to_string())
                .description(i18n::counted("dashboard.ungroup_description", count))
                .confirm()
                .ok_text(t!("dashboard.ungroup_ok").to_string())
                .cancel_text(t!("common.cancel").to_string())
                .on_ok(move |_, _, cx| {
                    app.update(cx, |app, cx| app.rename_group(&name, "", cx));
                    true
                })
        });
    }

    /// Server-sync §3.3: the project's unsynced changes given up.
    fn confirm_discard(&mut self, collection: Collection, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.clone();
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let (state, id) = (state.clone(), collection.id.clone());
            crate::views::design::standard_alert(alert, cx)
                .title(t!("sync.discard_title").to_string())
                .description(t!("sync.discard_description").to_string())
                .confirm()
                .ok_text(t!("sync.discard").to_string())
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(t!("common.cancel").to_string())
                .on_ok(move |_, _, cx| {
                    state.update(cx, |state, cx| state.discard(&id, cx));
                    true
                })
        });
    }

    fn confirm_delete(&mut self, collection: Collection, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.clone();
        // How many APIs go, when that was read and there are some.
        let description = match self.state.read(cx).api_count(&collection.id) {
            Some(0) | None => t!("dashboard.delete_description").to_string(),
            Some(count) => t!(
                "dashboard.delete_description_count",
                apis = i18n::counted("workspace.api", count)
            )
            .to_string(),
        };
        // Server-sync §2: the changes not synced go with it.
        let description = match self.state.read(cx).unsynced(&collection.id) {
            Some(_) => format!("{description}\n{}", t!("sync.delete_loses_draft")),
            None => description,
        };
        // F6: where it could come back from.
        let backed_up = crate::this_build::backs_up_by_itself()
            && crate::states::AppStore::global(cx)
                .state()
                .read(cx)
                .prefs()
                .backups
                .auto;
        let description = match backed_up {
            true => format!("{description}\n{}", t!("dashboard.delete_backed_up")),
            false => description,
        };
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let (state, id) = (state.clone(), collection.id.clone());
            crate::views::design::standard_alert(alert, cx)
                .title(t!("dashboard.delete_title", name = collection.name).to_string())
                .description(description.clone())
                .confirm()
                .ok_text(t!("common.delete").to_string())
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(t!("common.cancel").to_string())
                .on_ok(move |_, _, cx| {
                    state.update(cx, |state, cx| state.delete(id.clone(), cx));
                    true
                })
        });
    }

    /// `shown` is how many a search found, out of `total`.
    fn render_toolbar(
        &self,
        sort: SortOrder,
        total: usize,
        shown: Option<usize>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let shortcut = Kbd::binding_for_action(&FocusSearch, Some(KEY_CONTEXT), window);
        let translucent = crate::views::design::translucent_active(cx);
        let toolbar_bg = crate::views::design::titlebar_bg(cx);
        let hairline = crate::views::design::subtle_hairline(cx);
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let bg = theme.background;
        h_flex()
            .flex_wrap()
            .px_6()
            .py_4()
            .gap_x_3()
            .gap_y_2()
            .items_center()
            .bg(if translucent { toolbar_bg } else { bg })
            .border_b_1()
            .border_color(hairline)
            .child(div().text_lg().font_semibold().child(t!("dashboard.title").to_string()))
            .child(
                div()
                    .px_1p5()
                    .rounded_full()
                    .bg(cx.theme().muted)
                    .text_xs()
                    .text_color(muted)
                    .font_features(crate::views::design::tabular_nums())
                    .child(match shown {
                        Some(shown) => format!("{shown} / {total}"),
                        None => total.to_string(),
                    }),
            )
            .child(
                self.wrap_search_input(
                    Input::new(&self.search)
                        .w(px(260.))
                        .small()
                        .cleanable(true)
                        .prefix(Icon::new(IconName::Search).text_color(muted))
                        .when_some(shortcut, |input, shortcut| input.suffix(shortcut)),
                    cx,
                ),
            )
            .child(
                Button::new("dashboard-sort")
                    .outline()
                    .small()
                    .icon(IconName::SortAscending)
                    .label(sort_label(sort))
                    .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
                        SORT_ORDERS.into_iter().fold(menu, |menu, order| {
                            menu.item(PopupMenuItem::new(sort_label(order)).checked(order == sort).on_click(
                                move |_, _, cx| {
                                    let state = AppStore::global(cx).state().clone();
                                    state.update(cx, |state, cx| state.set_collection_sort(order, cx));
                                },
                            ))
                        })
                    }),
            )
            .child(div().flex_1().min_w(px(0.)))
            // The server's list again, at once.
            .when(self.state.read(cx).hears_server(), |this| {
                this.child(
                    Button::new("dashboard-refresh")
                        .ghost()
                        .small()
                        .icon(Icons::RotateCw)
                        .tooltip(t!("dashboard.refresh").to_string())
                        .on_click(cx.listener(|this, _, _, cx| this.state.update(cx, |state, cx| state.refresh(cx)))),
                )
            })
            .child(
                Button::new("dashboard-history")
                    .outline()
                    .small()
                    .icon(Icons::Clock)
                    .label(t!("global_history.button").to_string())
                    .tooltip(t!("global_history.tooltip").to_string())
                    .on_click(|_, window, cx| crate::views::open_global_history_dialog(window, cx)),
            )
            .child(
                Button::new("dashboard-import")
                    .outline()
                    .small()
                    .icon(Icons::Import)
                    .label(t!("import.title").to_string())
                    .on_click(cx.listener(|this, _, window, cx| this.open_import(window, cx))),
            )
            .child(
                Button::new("dashboard-new")
                    .primary()
                    .small()
                    .icon(IconName::Plus)
                    .label(t!("dashboard.new").to_string())
                    .on_click(cx.listener(|this, _, window, cx| this.open_editor(None, window, cx))),
            )
    }

    fn render_card(
        &self,
        collection: &Collection,
        keyword: &str,
        now: Timestamp,
        view: WeakEntity<Self>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let api_count = self.state.read(cx).api_count(&collection.id);
        let unsynced = self.state.read(cx).unsynced(&collection.id);
        let syncing = self.state.read(cx).syncing(&collection.id);
        // A copy's server out of reach: said where its sync button is.
        let unreachable = self.state.read(cx).unreachable(&collection.id, cx).map(|reason| {
            crate::views::unreachable_note(format!("collection-unreachable-{}", collection.id).into(), &reason, cx)
        });
        let sync = unsynced.map(|behind| sync_chip(collection.id.clone(), behind, syncing, unreachable, &self.state));
        let theme = cx.theme();
        let (ring, muted) = (theme.ring, theme.muted_foreground);
        let radius = theme.radius_lg;
        let surface = crate::views::design::card_surface(cx);
        let hover_bg = theme.list_hover;
        let border = crate::views::design::card_border(cx);
        let shadow = crate::views::design::card_shadow(cx);
        let hover_shadow = crate::views::design::card_hover_shadow(cx);
        let active_bg = crate::views::design::active_card_bg(cx);
        let key = collection.id.to_string();
        let highlighted = self.highlighted.as_ref() == Some(&collection.id);
        let highlight_view = view.clone();
        let opened = collection.clone();
        let actions = CardActions {
            collection: collection.clone(),
            view,
            // Changing the project is its managers' (§9.2); the desktop's
            // only reader manages everything. Its group is the reader's own.
            manages: collection.role.can_manage(),
            // Only a server's project is given to others.
            shares: collection.owner.is_some() && AppStore::global(cx).directory(cx).is_some(),
            unsynced: unsynced.is_some(),
            uploads: self.state.read(cx).uploads(&collection.id),
        };
        // The same menu on a right click, as the tree's rows have theirs.
        let context_actions = actions.clone();
        let place = place_of(collection, self.state.read(cx).from_server(&collection.id), cx);
        // Every card of a row as tall as the row, the time at the bottom.
        let card = v_flex()
            .id(SharedString::from(format!("collection-{key}")))
            .relative()
            .justify_between()
            .gap_3()
            .p_4()
            .rounded(radius)
            .border_1()
            .border_color(border)
            .bg(surface)
            .shadow(shadow)
            .cursor_pointer()
            .hover(move |style| style.border_color(ring).bg(hover_bg).shadow(hover_shadow.clone()));
        self.apply_card_highlight(card, &key, highlighted, &highlight_view, cx)
            .active(move |style| style.bg(active_bg))
            .on_click(move |_, _, cx| {
                let state = AppStore::global(cx).state().clone();
                state.update(cx, |state, cx| state.open_collection(opened.clone(), cx));
            })
            .context_menu(move |menu, _, _| card_menu(menu, &context_actions))
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .child(project_mark(&collection.name, cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_base()
                                            .font_semibold()
                                            .line_height(rems(1.3))
                                            .child(marked(&collection.name, keyword, cx)),
                                    )
                                    // UI-6: a project bound to an OpenAPI / source
                                    // URL shows its sync icon on the card, green
                                    // when periodic auto-sync is enabled.
                                    .when_some(
                                        self.state.read(cx).source_info(&collection.id),
                                        |this, (url, auto_sync)| {
                                            let is_server = self.state.read(cx).serves_docs(Some(&collection.id));
                                            let tip = match auto_sync {
                                                Some(minutes) if is_server => t!(
                                                    "dashboard.source_server_auto_sync",
                                                    url = url,
                                                    minutes = minutes
                                                )
                                                .to_string(),
                                                Some(minutes) => {
                                                    t!("dashboard.source_auto_sync", url = url, minutes = minutes)
                                                        .to_string()
                                                }
                                                None => t!("dashboard.source_bound", url = url).to_string(),
                                            };
                                            let color = if auto_sync.is_some() {
                                                cx.theme().green
                                            } else {
                                                cx.theme().muted_foreground
                                            };
                                            this.child(
                                                div()
                                                    .id(SharedString::from(format!("collection-source-{key}")))
                                                    .flex_none()
                                                    .tooltip(move |window, cx| {
                                                        Tooltip::new(tip.clone()).build(window, cx)
                                                    })
                                                    .child(Icon::new(Icons::RefreshCw).xsmall().text_color(color)),
                                            )
                                        },
                                    )
                                    // A server project's copy, among this
                                    // machine's own; crossed out while its
                                    // server cannot be reached.
                                    .when(self.state.read(cx).from_server(&collection.id), |this| {
                                        let unreached = self.state.read(cx).unreachable(&collection.id, cx).is_some();
                                        // In colour, to be told from the menu's
                                        // dots at a glance.
                                        let (icon, tip, color) = if unreached {
                                            (Icons::CloudOff, t!("dashboard.on_server_unreached"), cx.theme().warning)
                                        } else {
                                            (Icons::Cloud, t!("dashboard.on_server"), cx.theme().blue)
                                        };
                                        let tip = tip.to_string();
                                        this.child(
                                            div()
                                                .id(SharedString::from(format!("collection-cloud-{key}")))
                                                .flex_none()
                                                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                                                .child(Icon::new(icon).small().text_color(color)),
                                        )
                                    })
                                    .child(
                                        // The menu's own clicks must not open the project.
                                        div()
                                            .id(SharedString::from(format!("collection-actions-{key}")))
                                            .on_click(|_, _, cx| cx.stop_propagation())
                                            .child(
                                                Button::new(SharedString::from(format!("collection-more-{key}")))
                                                    .ghost()
                                                    .xsmall()
                                                    .icon(IconName::Ellipsis)
                                                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                                                        card_menu(menu, &actions)
                                                    }),
                                            ),
                                    ),
                            )
                            .child(description_line(&key, &collection.description, muted)),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .pl(px(44.))
                    .text_xs()
                    .text_color(muted)
                    .font_features(crate::views::design::tabular_nums())
                    .child(div().flex_1().child(updated_label(collection.updated_at, now)))
                    .children(sync)
                    .when_some(place, |this, place| this.child(div().truncate().child(place)))
                    .when_some(api_count, |this, count| {
                        this.child(div().flex_none().child(i18n::counted("workspace.api", count)))
                    }),
            )
    }

    fn render_body(&self, sort: SortOrder, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let keyword = self.search.read(cx).value().to_string();
        let state = self.state.read(cx);
        let load = state.load().clone();
        let total = state.collections().len();
        let app = AppStore::global(cx).state().read(cx);
        // The reader's groups, each with whether it is folded; a search
        // shows what it found, folded or not.
        let searching = !keyword.trim().is_empty();
        let groups: Vec<(Option<String>, Vec<Collection>, bool)> =
            grouped(state.collections(), &app.prefs().project_groups, &keyword, sort)
                .into_iter()
                .map(|group| {
                    let folded = !searching && app.is_group_folded(group.name.as_deref());
                    (group.name, group.collections.into_iter().cloned().collect(), folded)
                })
                .collect();

        match load {
            Load::Loading if total == 0 => h_flex()
                .flex_1()
                .justify_center()
                .items_center()
                .gap_2()
                .text_color(cx.theme().muted_foreground)
                .child(Spinner::new())
                .child(t!("dashboard.loading").to_string())
                .into_any_element(),
            Load::Failed(error) if total == 0 => notice(
                IconName::CircleX,
                t!("dashboard.load_failed").to_string(),
                i18n::store_error(&error),
                vec![
                    Button::new("dashboard-retry")
                        .outline()
                        .label(t!("common.retry").to_string())
                        .on_click(cx.listener(|this, _, _, cx| this.state.update(cx, |state, cx| state.reload(cx)))),
                ],
            ),
            _ if total == 0 => notice(
                IconName::FolderOpen,
                t!("dashboard.empty_title").to_string(),
                t!("dashboard.empty_description").to_string(),
                vec![
                    Button::new("dashboard-empty-new")
                        .primary()
                        .icon(IconName::Plus)
                        .label(t!("dashboard.new").to_string())
                        .on_click(cx.listener(|this, _, window, cx| this.open_editor(None, window, cx))),
                    Button::new("dashboard-empty-import")
                        .outline()
                        .icon(Icons::Import)
                        .label(t!("import.title").to_string())
                        .on_click(cx.listener(|this, _, window, cx| this.open_import(window, cx))),
                ],
            ),
            _ if groups.is_empty() => notice(
                IconName::Search,
                t!("dashboard.no_match", keyword = keyword.trim()).to_string(),
                String::new(),
                Vec::new(),
            ),
            _ => {
                let now = Timestamp::from_zoned(&jiff::ZonedDateTime::now());
                // Two columns at the narrowest window, more as it widens.
                let columns = keyboard::columns_for_width(window.viewport_size().width) as u16;
                // No groups yet: the plain grid, without a heading over it.
                let body = if groups.iter().all(|(name, _, _)| name.is_none()) {
                    let collections: Vec<Collection> = groups.into_iter().flat_map(|(_, list, _)| list).collect();
                    self.render_grid(&collections, &keyword, columns, now, cx)
                } else {
                    let mut sections = Vec::new();
                    for (index, (name, collections, folded)) in groups.into_iter().enumerate() {
                        let header = self.render_group_header(index, name, collections.len(), folded, cx);
                        let grid = (!folded).then(|| self.render_grid(&collections, &keyword, columns, now, cx));
                        sections.push(v_flex().gap_3().child(header).children(grid));
                    }
                    v_flex().gap_6().children(sections).into_any_element()
                };
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("dashboard-grid")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.grid_scroll)
                            .px_6()
                            .pt_4()
                            .pb_6()
                            .child(body),
                    )
                    .child(div().absolute().inset_0().child(Scrollbar::vertical(&self.grid_scroll)))
                    .into_any_element()
            }
        }
    }

    fn render_grid(
        &self,
        collections: &[Collection],
        keyword: &str,
        columns: u16,
        now: Timestamp,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = cx.entity().downgrade();
        let cards: Vec<AnyElement> = collections
            .iter()
            .map(|collection| {
                self.render_card(collection, keyword, now, view.clone(), cx)
                    .into_any_element()
            })
            .collect();
        div()
            .grid()
            .grid_cols(columns)
            .gap_4()
            .children(cards)
            .into_any_element()
    }

    /// A group's heading: a click folds or unfolds it; a named group can be
    /// renamed.
    fn render_group_header(
        &self,
        index: usize,
        name: Option<String>,
        count: usize,
        folded: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let view = cx.entity().downgrade();
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let label = name.clone().unwrap_or_else(|| t!("dashboard.ungrouped").to_string());
        let toggled = name.clone();
        let hover = theme.accent;
        let wash = crate::views::design::active_wash(cx);
        let radius = theme.radius;
        h_flex()
            .id(("dashboard-group", index))
            .gap_2()
            .px_1p5()
            .py_0p5()
            .rounded(radius)
            .items_center()
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .active(move |style| style.bg(wash))
            .on_click(move |_, _, cx| {
                let app = AppStore::global(cx).state().clone();
                app.update(cx, |app, cx| app.toggle_group(toggled.as_deref(), cx));
            })
            .child(
                Icon::new(if folded {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronDown
                })
                .xsmall()
                .text_color(muted),
            )
            .child(div().text_sm().font_semibold().child(label))
            .child(
                div()
                    .px_1p5()
                    .rounded_full()
                    .bg(theme.muted)
                    .text_xs()
                    .text_color(muted)
                    .child(count.to_string()),
            )
            .when_some(name, |this, name| {
                this.child(
                    // The menu's own clicks must not fold the group.
                    div()
                        .id(("dashboard-group-actions", index))
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            Button::new(("dashboard-group-more", index))
                                .ghost()
                                .xsmall()
                                .icon(IconName::Ellipsis)
                                .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
                                    let (name, view) = (name.clone(), view.clone());
                                    let (ungrouped, ungroup_view) = (name.clone(), view.clone());
                                    menu.item(
                                        PopupMenuItem::new(t!("dashboard.rename_group").to_string())
                                            .icon(Icons::Pencil)
                                            .on_click(move |_, window, cx| {
                                                let _ = view.update(cx, |this, cx| {
                                                    this.open_rename_group(name.clone(), window, cx)
                                                });
                                            }),
                                    )
                                    .item(
                                        PopupMenuItem::new(t!("dashboard.ungroup").to_string())
                                            .icon(Icons::Ungroup)
                                            .on_click(move |_, window, cx| {
                                                let _ = ungroup_view.update(cx, |this, cx| {
                                                    this.confirm_ungroup(ungrouped.clone(), count, window, cx)
                                                });
                                            }),
                                    )
                                }),
                        ),
                )
            })
            .into_any_element()
    }
}

/// When the project last changed, as long ago as it was.
fn updated_label(at: Timestamp, now: Timestamp) -> String {
    let ago_text = |time: String| t!("dashboard.updated_ago", time = time).to_string();
    match ago(at, now) {
        Ago::JustNow => ago_text(t!("time.just_now").to_string()),
        Ago::Minutes(n) => ago_text(t!("time.minutes_ago", n = n).to_string()),
        Ago::Hours(n) => ago_text(t!("time.hours_ago", n = n).to_string()),
        Ago::Days(n) => ago_text(t!("time.days_ago", n = n).to_string()),
        Ago::On(date) => t!("dashboard.updated", time = date).to_string(),
    }
}

/// What a card's menu acts on.
#[derive(Clone)]
struct CardActions {
    collection: Collection,
    view: WeakEntity<DashboardView>,
    manages: bool,
    shares: bool,
    /// The project has changes the server has not had.
    unsynced: bool,
    /// G1: one of this machine's, which may go to the server.
    uploads: bool,
}

/// A card's word that its changes are not on the server yet — and that the
/// server moved on too, when it did — and the button that syncs them
/// (`docs/server-sync.md` §3.2, §3.3).
fn sync_chip(
    id: CollectionId,
    behind: bool,
    syncing: bool,
    unreachable: Option<AnyElement>,
    state: &Entity<DashboardState>,
) -> impl IntoElement {
    let key = id.to_string();
    let (label, hint) = if behind {
        (t!("sync.unsynced_behind"), t!("sync.unsynced_behind_hint"))
    } else {
        (t!("sync.unsynced"), t!("sync.unsynced_hint"))
    };
    let hint = hint.to_string();
    let state = state.clone();
    h_flex()
        .id(SharedString::from(format!("collection-sync-{key}")))
        .flex_none()
        .items_center()
        .gap_1()
        // Its clicks must not open the project.
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(
            div()
                .id(SharedString::from(format!("collection-unsynced-{key}")))
                .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
                .child(crate::views::unsynced_tag().child(label.to_string())),
        )
        .child(match unreachable {
            Some(note) => note,
            None => Button::new(SharedString::from(format!("collection-push-{key}")))
                .ghost()
                .xsmall()
                .icon(Icons::CloudUpload)
                .tooltip(t!("sync.sync").to_string())
                .loading(syncing)
                .on_click(move |_, _, cx| state.update(cx, |state, cx| state.sync(&id, false, cx)))
                .into_any_element(),
        })
}

/// A card's menu: changing the project for its managers (F2.3, §9.2), its
/// group for anyone — the group is the reader's own — and deleting it last
/// (F2.4).
fn card_menu(menu: PopupMenu, actions: &CardActions) -> PopupMenu {
    let CardActions {
        collection,
        view,
        manages,
        shares,
        unsynced,
        uploads,
    } = actions;
    let mut menu = menu;
    if *uploads {
        let (uploaded, upload_view) = (collection.clone(), view.clone());
        menu = menu
            .item(
                PopupMenuItem::new(t!("sync.upload").to_string())
                    .icon(Icons::CloudUpload)
                    .on_click(move |_, window, cx| {
                        let _ = upload_view.update(cx, |this, cx| this.open_upload(uploaded.clone(), window, cx));
                    }),
            )
            .separator();
    }
    if *unsynced {
        let (synced, sync_view) = (collection.id.clone(), view.clone());
        let (discarded, discard_view) = (collection.clone(), view.clone());
        menu = menu
            .item(
                PopupMenuItem::new(t!("sync.sync").to_string())
                    .icon(Icons::CloudUpload)
                    .on_click(move |_, _, cx| {
                        let _ = sync_view.update(cx, |this, cx| {
                            this.state.update(cx, |state, cx| state.sync(&synced, false, cx))
                        });
                    }),
            )
            .item(
                PopupMenuItem::new(t!("sync.discard").to_string())
                    .icon(Icons::Undo2)
                    .danger()
                    .on_click(move |_, window, cx| {
                        let _ = discard_view.update(cx, |this, cx| this.confirm_discard(discarded.clone(), window, cx));
                    }),
            )
            .separator();
    }
    if *manages {
        let (edited, edit_view) = (collection.clone(), view.clone());
        menu = menu.item(
            PopupMenuItem::new(t!("common.edit").to_string())
                .icon(Icons::Pencil)
                .on_click(move |_, window, cx| {
                    let _ = edit_view.update(cx, |this, cx| this.open_editor(Some(edited.clone()), window, cx));
                }),
        );
        if *shares {
            let (shared, share_view) = (collection.clone(), view.clone());
            menu = menu.item(
                PopupMenuItem::new(t!("access.menu").to_string())
                    .icon(Icons::Users)
                    .on_click(move |_, window, cx| {
                        let reload = share_view.clone();
                        open_access_dialog(
                            shared.clone(),
                            move |cx| {
                                let _ =
                                    reload.update(cx, |this, cx| this.state.update(cx, |state, cx| state.reload(cx)));
                            },
                            window,
                            cx,
                        );
                    }),
            );
        }
    }
    if crate::this_build::card_opens_docs() {
        let id = collection.id.clone();
        menu = menu.item(
            PopupMenuItem::new(t!("docs.online_open").to_string())
                .icon(Icons::BookOpen)
                .on_click(move |_, window, cx| {
                    let server = cx.try_global::<AppStore>().and_then(|store| store.server_address(cx));
                    let url = crate::this_build::bridge_endpoint(server.as_deref(), &format!("v1/docs/{id}"));
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(url.clone()));
                    window.push_notification(Notification::info(t!("docs.online_copied").to_string()), cx);
                    cx.open_url(&url);
                }),
        );
    }
    let (grouped, group_view) = (collection.clone(), view.clone());
    menu = menu.item(
        PopupMenuItem::new(t!("dashboard.group").to_string())
            .icon(Icons::FolderInput)
            .on_click(move |_, window, cx| {
                let _ = group_view.update(cx, |this, cx| this.open_group(grouped.clone(), window, cx));
            }),
    );
    if *manages {
        let (deleted, delete_view) = (collection.clone(), view.clone());
        menu = menu.separator().item(
            PopupMenuItem::new(t!("common.delete").to_string())
                .icon(Icons::Trash)
                .danger()
                .on_click(move |_, window, cx| {
                    let _ = delete_view.update(cx, |this, cx| this.confirm_delete(deleted.clone(), window, cx));
                }),
        );
    }
    menu
}

/// A labelled form row, with the reason it was refused under it.
fn field(label: String, input: impl IntoElement, error: Option<String>, cx: &App) -> impl IntoElement {
    v_flex()
        .gap_1p5()
        .child(div().text_sm().font_medium().child(label))
        .child(input)
        .when_some(error, |this, error| {
            this.child(div().text_xs().text_color(cx.theme().danger).child(error))
        })
}

/// A centred state of the whole list: empty, failed, nothing found.
fn notice(icon: IconName, title: String, description: String, actions: Vec<Button>) -> AnyElement {
    v_flex()
        .flex_1()
        .justify_center()
        .items_center()
        .child(
            Empty::new()
                .header(
                    EmptyHeader::new()
                        .media(
                            EmptyMedia::new()
                                .with_variant(EmptyMediaVariant::Icon)
                                .child(Icon::new(icon)),
                        )
                        .title(EmptyTitle::new().child(title))
                        .when(!description.is_empty(), |header| {
                            header.description(EmptyDescription::new().child(description))
                        }),
                )
                .when(!actions.is_empty(), |empty| {
                    empty.content(EmptyContent::new().child(h_flex().gap_2().children(actions)))
                }),
        )
        .into_any_element()
}

impl Render for DashboardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A closed dialog leaves nothing focused; the page takes it back, so
        // its keys keep working.
        if window.focused(cx).is_none() {
            self.focus.focus(window, cx);
        }
        let app = AppStore::global(cx).state().read(cx);
        let sort = app.prefs().collection_sort;
        let collections = self.state.read(cx).collections();
        let total = collections.len();
        // While searching, how many of them it found.
        let keyword = self.search.read(cx).value().to_string();
        let shown = (!keyword.trim().is_empty()).then(|| {
            grouped(collections, &app.prefs().project_groups, &keyword, sort)
                .iter()
                .map(|group| group.collections.len())
                .sum()
        });
        let body_bg = crate::views::design::dashboard_surface(cx);
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.search.focus_handle(cx).focus(window, cx);
            }))
            .on_action(cx.listener(|this, _: &keyboard::CardLeft, window, cx| {
                this.move_card_selection(keyboard::Direction::Left, window, cx);
            }))
            .on_action(cx.listener(|this, _: &keyboard::CardRight, window, cx| {
                this.move_card_selection(keyboard::Direction::Right, window, cx);
            }))
            .on_action(cx.listener(|this, _: &keyboard::CardUp, window, cx| {
                this.move_card_selection(keyboard::Direction::Up, window, cx);
            }))
            .on_action(cx.listener(|this, _: &keyboard::CardDown, window, cx| {
                this.move_card_selection(keyboard::Direction::Down, window, cx);
            }))
            .on_action(cx.listener(|this, _: &keyboard::OpenCard, _, cx| {
                this.open_highlighted_card(cx);
            }))
            .child(self.render_toolbar(sort, total, shown, window, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .bg(body_bg)
                    .child(self.render_body(sort, window, cx)),
            )
    }
}

/// A card's description on one line under the name, the whole of it on
/// hover. The line is there without one too, so every card is as tall.
fn description_line(key: &str, description: &str, muted: Hsla) -> impl IntoElement {
    let description = SharedString::from(description.trim().to_string());
    div()
        .id(SharedString::from(format!("collection-description-{key}")))
        .h(px(18.))
        .text_xs()
        .text_color(muted)
        .truncate()
        .child(description.clone())
        .when(!description.is_empty(), |this| {
            this.tooltip(move |window, cx| Tooltip::new(description.clone()).build(window, cx))
        })
}

/// A stable tinted initial, so neighbouring projects are not the same slab.
/// Hues only: the theme's primary is a grey in the dark theme, which read
/// as a project switched off.
fn project_mark(name: &str, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let palette = [theme.blue, theme.green, theme.yellow, theme.magenta, theme.cyan];
    let index = name.bytes().fold(0usize, |sum, byte| sum.wrapping_add(byte as usize));
    let color = palette[index % palette.len()];
    let letter = name.chars().next().unwrap_or('·').to_uppercase().to_string();
    h_flex()
        .size(px(32.))
        .flex_none()
        .rounded(theme.radius)
        .items_center()
        .justify_center()
        .bg(color.opacity(0.18))
        .text_sm()
        .font_semibold()
        .text_color(color)
        .child(letter)
}

/// A server project's: the team it belongs to, unless the reader's own
/// space, and the reader's role where it is less than managing. This
/// machine's, said as such where the desktop lists them among a server's.
fn place_of(collection: &Collection, from_server: bool, cx: &App) -> Option<String> {
    // A server project's copy kept from before the server answered: its
    // team is not known here, and it is no project of this computer's.
    if collection.owner.is_none() && from_server {
        return None;
    }
    if collection.owner.is_none() {
        let beside_server = AppStore::global(cx)
            .server()
            .is_some_and(|server| matches!(server.read(cx).status(), ServerStatus::SignedIn(_)));
        return beside_server.then(|| t!("dashboard.this_computer").to_string());
    }
    let me = AppStore::global(cx).state().read(cx).me()?;
    let team = me.teams.iter().find(|team| Some(&team.id) == collection.owner.as_ref());
    let team = match team {
        Some(team) if team.personal => None,
        Some(team) => Some(team.name.clone()),
        None => Some(t!("dashboard.shared").to_string()),
    };
    let role = (collection.role < CollectionRole::Manager).then(|| i18n::collection_role(collection.role));
    match (team, role) {
        (Some(team), Some(role)) => Some(format!("{team} · {role}")),
        (one, other) => one.or(other),
    }
}

/// The browser build's choice of team for a new project.
fn team_field(team: &Rc<RefCell<Option<TeamId>>>, cx: &App) -> Option<AnyElement> {
    let store = AppStore::global(cx);
    // A page's projects are its teams'; the desktop's, signed in, this
    // machine's (`None`) or a team's on its server (`docs/server-sync.md`
    // §2).
    let (teams, here) = if store.signs_in() {
        (store.state().read(cx).me()?.teams.clone(), None)
    } else {
        let server = store.server()?.read(cx);
        server.account()?;
        let ServerStatus::SignedIn(me) = server.status() else {
            return None;
        };
        (me.teams.clone(), Some(t!("dashboard.this_computer").to_string()))
    };
    let chosen = match &here {
        Some(_) => team.borrow().clone(),
        None => team
            .borrow()
            .clone()
            .or_else(|| teams.first().map(|first| first.id.clone())),
    };
    // The reader's own space by what it is, not only by their name.
    let name = |team: &Team| match team.personal {
        true => format!("{} · {}", team.name, t!("teams.personal")),
        false => team.name.clone(),
    };
    let label = teams
        .iter()
        .find(|candidate| Some(&candidate.id) == chosen.as_ref())
        .map(name)
        .or_else(|| here.clone())
        .unwrap_or_default();
    let options: Vec<(Option<TeamId>, String)> = here
        .map(|here| (None, here))
        .into_iter()
        .chain(teams.iter().map(|team| (Some(team.id.clone()), name(team))))
        .collect();
    let team = team.clone();
    Some(
        v_flex()
            .gap_1p5()
            .child(div().text_sm().font_medium().child(t!("dashboard.team").to_string()))
            .child(h_flex().child(pick(
                "collection-team",
                label,
                options,
                Some(chosen),
                false,
                move |id, window, _| {
                    *team.borrow_mut() = id;
                    window.refresh();
                },
            )))
            .into_any_element(),
    )
}

/// F2.2 / F2.3 / B7 / B10: form body for creating or editing a project,
/// including its optional OpenAPI / source URL and periodic auto-sync schedule.
pub(crate) struct ProjectEditorView {
    state: Entity<DashboardState>,
    existing: Option<Collection>,
    import: Option<ProjectImportSource>,
    pub(crate) name: Entity<InputState>,
    pub(crate) description: Entity<InputState>,
    name_missing: bool,
    team: Rc<RefCell<Option<TeamId>>>,
    pub(crate) source: Entity<InputState>,
    pub(crate) source_error: Option<String>,
    source_touched: bool,
    setting_default_source: bool,
    existing_source: Option<ImportSource>,
    initial_dir_source: Option<ImportSource>,
    existing_prefs: WorkspacePrefs,
    source_loaded: bool,
    server_statuses: Vec<cyberapi_store_bridge::SourceSyncStatus>,
    pub(crate) want_auto_sync: Option<bool>,
    pub(crate) want_sync_interval: Option<u32>,
    /// The project's stored flag, once read. A new project starts private.
    existing_public_docs: bool,
    /// The reader's choice, once they move the checkbox.
    want_public_docs: Option<bool>,
    /// An existing project's flag has been read. Until then a save does not
    /// write one, so opening and saving at once cannot turn a public page off.
    public_loaded: bool,
    _subscriptions: Vec<Subscription>,
}

impl ProjectEditorView {
    pub(crate) fn new(
        state: Entity<DashboardState>,
        existing: Option<Collection>,
        import: Option<ProjectImportSource>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let default_name = match (&existing, &import) {
            (Some(collection), _) => collection.name.clone(),
            (None, Some(ProjectImportSource::Bundle(bundle))) => bundle.name.clone().unwrap_or_default(),
            (None, Some(ProjectImportSource::Dir(config))) => config.name.clone(),
            (None, None) => String::new(),
        };
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("dashboard.name_placeholder").to_string())
                .default_value(default_name)
        });
        let default_description = match (&existing, &import) {
            (Some(collection), _) => collection.description.clone(),
            (None, Some(ProjectImportSource::Dir(config))) => config.description.clone(),
            _ => String::new(),
        };
        let description = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("common.optional").to_string())
                .default_value(default_description)
        });
        let initial_dir_source = import.as_ref().and_then(|source| match source {
            ProjectImportSource::Dir(config) => config.settings.source.clone(),
            ProjectImportSource::Bundle(_) => None,
        });
        let initial_source = import
            .as_ref()
            .and_then(|source| match source {
                ProjectImportSource::Bundle(bundle) => bundle.source.clone(),
                ProjectImportSource::Dir(config) => config.settings.source.as_ref().map(|source| source.url.clone()),
            })
            .unwrap_or_default();
        let existing_public_docs = match &import {
            Some(ProjectImportSource::Dir(config)) => config.settings.public_docs,
            _ => false,
        };
        let source = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://api.example.com/openapi.json")
                .default_value(initial_source)
        });

        let subscriptions = vec![
            cx.subscribe(&name, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) && this.name_missing {
                    this.name_missing = false;
                    cx.notify();
                }
            }),
            cx.subscribe(&source, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) && !this.setting_default_source {
                    this.source_touched = true;
                    this.source_error = None;
                    let typed = this.source.read(cx).value().trim().to_string();
                    let matches_existing = this.existing_source.as_ref().is_some_and(|s| s.url == typed);
                    if !matches_existing {
                        this.want_auto_sync = None;
                    }
                    cx.notify();
                }
            }),
        ];

        if let Some(collection) = &existing {
            let fut = state.read(cx).load_project_source(&collection.id);
            let status_task = state.read(cx).fetch_server_source_status(&collection.id, cx);
            cx.spawn_in(window, async move |this, cx| {
                if let Ok((loaded_source, prefs, public_docs)) = cx.background_spawn(fut).await {
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.existing_source = loaded_source.clone();
                        this.existing_prefs = prefs;
                        this.existing_public_docs = public_docs;
                        this.public_loaded = true;
                        this.source_loaded = true;
                        if !this.source_touched
                            && let Some(url) = loaded_source.map(|s| s.url)
                        {
                            this.setting_default_source = true;
                            this.source.update(cx, |input, cx| input.set_value(url, window, cx));
                            this.setting_default_source = false;
                        }
                        cx.notify();
                    });
                }
            })
            .detach();
            cx.spawn_in(window, async move |this, cx| {
                let statuses = status_task.await;
                if !statuses.is_empty() {
                    let _ = this.update(cx, |this, cx| {
                        this.server_statuses = statuses;
                        cx.notify();
                    });
                }
            })
            .detach();
        }

        let source_loaded = existing.is_none();
        let public_loaded = existing.is_none();
        Self {
            state,
            existing,
            import,
            name,
            description,
            name_missing: false,
            team: Rc::default(),
            source,
            source_error: None,
            source_touched: false,
            setting_default_source: false,
            existing_source: None,
            initial_dir_source,
            existing_prefs: WorkspacePrefs::default(),
            source_loaded,
            server_statuses: Vec::new(),
            want_auto_sync: None,
            want_sync_interval: None,
            existing_public_docs,
            want_public_docs: None,
            public_loaded,
            _subscriptions: subscriptions,
        }
    }

    /// The online page exists for a server project. A new desktop project
    /// has one only when it is created on a team, which is what the team
    /// picker holds.
    fn offers_public_docs(&self, cx: &App) -> bool {
        let state = self.state.read(cx);
        if let Some(collection) = &self.existing {
            return state.serves_docs(Some(&collection.id));
        }
        state.serves_docs(None) || self.team.borrow().is_some()
    }

    pub(crate) fn effective_sync(&self, url: &str, is_server: bool) -> (bool, u32) {
        let trimmed = url.trim();
        let (saved_sync, saved_interval) = if is_server {
            let source = self.existing_source.as_ref().or(self.initial_dir_source.as_ref());
            let matched = source.filter(|s| !trimmed.is_empty() && s.url.trim() == trimmed);
            let mins = matched.and_then(|s| s.auto_sync_minutes);
            (
                mins.is_some(),
                mins.map(cyberapi_core::prefs::clamp_source_sync_minutes)
                    .unwrap_or(DEFAULT_SOURCE_SYNC_MINUTES),
            )
        } else {
            let saved_sync = !trimmed.is_empty() && self.existing_prefs.auto_sync_sources.contains_key(trimmed);
            let saved_interval = self
                .existing_prefs
                .auto_sync_sources
                .get(trimmed)
                .copied()
                .map(cyberapi_core::prefs::clamp_source_sync_minutes)
                .unwrap_or(DEFAULT_SOURCE_SYNC_MINUTES);
            (saved_sync, saved_interval)
        };
        (
            self.want_auto_sync.unwrap_or(saved_sync),
            self.want_sync_interval.unwrap_or(saved_interval),
        )
    }

    pub(crate) fn submit(&mut self, cx: &mut Context<Self>) -> bool {
        let name_value = self.name.read(cx).value().trim().to_string();
        if name_value.is_empty() {
            self.name_missing = true;
            cx.notify();
            return false;
        }
        let description_value = self.description.read(cx).value().trim().to_string();
        let is_server = self.offers_public_docs(cx);
        let source_ready = self.source_loaded
            || self.source_touched
            || self.want_auto_sync.is_some()
            || self.want_sync_interval.is_some();
        if let Some(collection) = &self.existing
            && !source_ready
        {
            let id = collection.id.clone();
            self.state.update(cx, |state, cx| {
                state.update(
                    id,
                    CollectionEdit {
                        name: name_value,
                        description: description_value,
                    },
                    cx,
                );
            });
            return true;
        }
        let typed_source = self.source.read(cx).value().trim().to_string();
        let source_url = if typed_source.is_empty() {
            None
        } else {
            match super::workspace::address(&typed_source) {
                Some(url) => Some(url.to_string()),
                None => {
                    self.source_error = Some(t!("source.not_address").to_string());
                    cx.notify();
                    return false;
                }
            }
        };
        let (auto_sync, interval_minutes) = source_url
            .as_deref()
            .map(|url| self.effective_sync(url, is_server))
            .unwrap_or((false, DEFAULT_SOURCE_SYNC_MINUTES));
        let public_docs = if is_server && (self.public_loaded || self.want_public_docs.is_some()) {
            Some(self.want_public_docs.unwrap_or(self.existing_public_docs))
        } else {
            None
        };
        let source_edit = ProjectSourceEdit {
            url: source_url,
            auto_sync,
            interval_minutes,
            public_docs,
        };
        let existing = self.existing.clone();
        let import = self.import.clone();
        let owner = self.team.borrow().clone();
        self.state.update(cx, |state, cx| match existing {
            Some(collection) => state.update_with_source(
                collection.id,
                CollectionEdit {
                    name: name_value,
                    description: description_value,
                },
                Some(source_edit),
                cx,
            ),
            None => {
                let input = NewCollection {
                    name: name_value,
                    description: description_value,
                    owner,
                    id: None,
                };
                match import {
                    Some(ProjectImportSource::Bundle(bundle)) => {
                        state.create_with_source(input, Some(*bundle), Some(source_edit), cx);
                    }
                    Some(ProjectImportSource::Dir(config)) => {
                        state.create_from_dir(input, *config, Some(source_edit), cx);
                    }
                    None => state.create_with_source(input, None, Some(source_edit), cx),
                }
            }
        });
        true
    }

    fn render_source_section(&self, is_server: bool, cx: &mut Context<Self>) -> AnyElement {
        let (warning, muted) = (cx.theme().warning, cx.theme().muted_foreground);
        let editing = self.existing.is_some();
        let source_pending = editing && !self.source_loaded;
        let typed = self.source.read(cx).value().trim().to_string();
        let valid_url = super::workspace::address(&typed);
        let local = valid_url.is_some_and(cyberapi_core::import::local_address);
        let (auto_sync, sync_interval) = valid_url
            .map(|url| self.effective_sync(url, is_server))
            .unwrap_or((false, DEFAULT_SOURCE_SYNC_MINUTES));
        let sync_label = if is_server {
            t!("source.server_auto_sync").to_string()
        } else {
            t!("source.auto_sync").to_string()
        };
        let status_el = if is_server && auto_sync {
            let now = Timestamp::from_zoned(&jiff::ZonedDateTime::now());
            self.server_statuses
                .iter()
                .find(|s| s.folder.is_none() && s.url.trim() == typed)
                .and_then(|s| {
                    crate::views::source_status::render_server_sync_status(
                        "project-editor-server-sync-status".into(),
                        s,
                        now,
                        cx,
                    )
                })
        } else {
            None
        };
        v_flex()
            .gap_2()
            .child(field(
                t!("folder_settings.source_title").to_string(),
                Input::new(&self.source).disabled(source_pending),
                self.source_error.clone(),
                cx,
            ))
            .when(source_pending, |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(t!("source.loading").to_string()),
                )
            })
            .when(local, |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(warning)
                        .child(t!("source.local").to_string()),
                )
            })
            .when(valid_url.is_some() && !source_pending, |this| {
                this.child(
                    v_flex()
                        .gap_1p5()
                        .child(
                            Checkbox::new("project-source-auto-sync")
                                .checked(auto_sync)
                                .label(sync_label)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.want_auto_sync = Some(!auto_sync);
                                    if this.want_sync_interval.is_none() {
                                        this.want_sync_interval = Some(sync_interval);
                                    }
                                    cx.notify();
                                })),
                        )
                        .when(auto_sync, |col| {
                            col.child(
                                h_flex()
                                    .gap_1p5()
                                    .items_center()
                                    .pl_6()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(t!("source.sync_interval").to_string()),
                                    )
                                    .children(SOURCE_SYNC_INTERVALS.into_iter().map(|mins| {
                                        let chosen = sync_interval == mins;
                                        let label = t!("source.interval_minutes", minutes = mins).to_string();
                                        Button::new(("project-source-interval", mins as usize))
                                            .xsmall()
                                            .when(chosen, |b| b.primary())
                                            .when(!chosen, |b| b.outline())
                                            .label(label)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.want_auto_sync = Some(true);
                                                this.want_sync_interval = Some(mins);
                                                cx.notify();
                                            }))
                                    })),
                            )
                            .when(is_server, |col| {
                                col.child(
                                    div()
                                        .pl_6()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(t!("source.server_auto_sync_hint").to_string()),
                                )
                            })
                            .when_some(status_el, |col, el| col.child(div().pl_6().child(el)))
                        }),
                )
            })
            .into_any_element()
    }
}

impl Render for ProjectEditorView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let creating = self.existing.is_none();
        let is_server = self.offers_public_docs(cx);
        let holds = self.import.as_ref().map(|import| {
            let (apis, folders) = match import {
                ProjectImportSource::Bundle(bundle) => bundle.counts(),
                ProjectImportSource::Dir(config) => (config.apis.len(), config.folders.len()),
            };
            t!(
                "dashboard.import_holds",
                apis = i18n::counted("workspace.api", apis),
                folders = i18n::counted("import.folder", folders)
            )
            .to_string()
        });

        v_flex()
            .gap_4()
            .child(field(
                t!("common.name").to_string(),
                Input::new(&self.name),
                self.name_missing.then(|| t!("errors.name_required").to_string()),
                cx,
            ))
            .child(field(
                t!("common.description").to_string(),
                Input::new(&self.description),
                None,
                cx,
            ))
            .when_some(
                creating.then(|| team_field(&self.team, cx)).flatten(),
                |this, team_el| this.child(team_el),
            )
            .child(self.render_source_section(is_server, cx))
            .when(self.offers_public_docs(cx), |this| {
                let public_docs = self.want_public_docs.unwrap_or(self.existing_public_docs);
                let editing = self.existing.is_some();
                // The stored flag arrives after the dialog opens. Until then
                // the box shows the private default, so it cannot be moved.
                let pending = editing && !self.public_loaded;
                this.child(
                    v_flex()
                        .gap_1p5()
                        .child(div().text_sm().font_medium().child(t!("docs.public_title").to_string()))
                        .child(
                            Checkbox::new("project-public-docs")
                                .checked(public_docs)
                                .disabled(pending)
                                .label(t!("docs.public_switch").to_string())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.want_public_docs = Some(!public_docs);
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(muted)
                                .child(t!("docs.public_hint").to_string()),
                        )
                        .when(pending, |column| {
                            column.child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(t!("docs.public_loading").to_string()),
                            )
                        })
                        .when(editing && !pending, |column| {
                            column.child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(t!("docs.public_after_sync").to_string()),
                            )
                        }),
                )
            })
            .when_some(holds, |this, holds| {
                this.child(div().text_sm().text_color(muted).child(holds))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_core::model::{ImportSource, ProjectSettings};
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::component::Root;
    use gpui_kit::{AnyWindowHandle, TestAppContext, size};
    use std::sync::Arc;

    struct StaticSpecEngine(&'static [u8]);

    impl HttpEngine for StaticSpecEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            let body = self.0.to_vec();
            Box::pin(async move {
                Ok(cyberapi_core::response::Exchange {
                    status: 200,
                    body,
                    ..Default::default()
                })
            })
        }
    }

    struct ShowingEditor(Entity<ProjectEditorView>);

    impl Render for ShowingEditor {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }

    #[gpui_kit::test]
    async fn early_submit_before_source_loaded_keeps_existing_source(cx: &mut TestAppContext) {
        let store = MemoryStore::new();
        let storage = store.storage();
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "Original".into(),
                ..Default::default()
            })
            .await
            .expect("create");
        let existing_source = ImportSource {
            url: "https://example.com/openapi.json".into(),
            folder: None,
            auto_sync_minutes: Some(15),
        };
        storage
            .tree()
            .set_project_settings(
                collection.id.clone(),
                ProjectSettings {
                    source: Some(existing_source.clone()),
                    ..Default::default()
                },
            )
            .await
            .expect("set settings");

        let engine: Arc<dyn HttpEngine> = Arc::new(StaticSpecEngine(br#"{"openapi":"3.0.3","paths":{}}"#));
        cx.update(|cx| {
            gpui_kit::init(cx);
            AppStore::for_test(storage.clone(), engine, cx);
        });
        let state = cx.new(|cx| DashboardState::new(storage.clone(), None, None, cx));
        cx.run_until_parked();

        let mut view = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(800.), px(600.)), |window, cx| {
                let editor =
                    cx.new(|cx| ProjectEditorView::new(state.clone(), Some(collection.clone()), None, window, cx));
                view = Some(editor.clone());
                let showing = cx.new(|_| ShowingEditor(editor));
                Root::new(showing, window, cx)
            })
            .into();
        let editor = view.expect("built");

        // Submit before `load_project_source` background task finishes.
        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |editor, cx| {
                assert!(!editor.source_loaded);
                editor.name.update(cx, |input, cx| {
                    input.set_value("Renamed", window, cx);
                });
                assert!(editor.submit(cx));
            });
        })
        .expect("window is open");
        cx.run_until_parked();

        let outline = storage.tree().outline(collection.id.clone()).await.expect("outline");
        assert_eq!(outline.outline.settings.source, Some(existing_source));
        let updated = storage.collections().get(collection.id).await.expect("get");
        assert_eq!(updated.name, "Renamed");
    }

    #[gpui_kit::test]
    async fn server_project_editor_submit_stores_auto_sync_in_import_source_not_prefs(cx: &mut TestAppContext) {
        let server = MemoryStore::new().storage();
        let engine: Arc<dyn HttpEngine> = Arc::new(StaticSpecEngine(br#"{"openapi":"3.0.3","paths":{}}"#));
        cx.update(|cx| {
            gpui_kit::init(cx);
            AppStore::for_test(server.clone(), engine, cx);
        });
        let state = cx.new(|cx| DashboardState::new(server.clone(), Some("alice".into()), None, cx));
        cx.run_until_parked();

        let mut view = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(800.), px(600.)), |window, cx| {
                let editor = cx.new(|cx| ProjectEditorView::new(state.clone(), None, None, window, cx));
                view = Some(editor.clone());
                let showing = cx.new(|_| ShowingEditor(editor));
                Root::new(showing, window, cx)
            })
            .into();
        let editor = view.expect("built");
        cx.run_until_parked();

        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |editor, cx| {
                editor.name.update(cx, |input, cx| {
                    input.set_value("Server API", window, cx);
                });
                editor.source.update(cx, |input, cx| {
                    input.set_value("https://example.com/openapi.json", window, cx);
                });
                editor.want_auto_sync = Some(true);
                editor.want_sync_interval = Some(15);
                assert!(editor.submit(cx));
            });
        })
        .expect("window is open");
        cx.run_until_parked();

        let cols = state.read_with(cx, |s, _| s.collections().to_vec());
        assert_eq!(cols.len(), 1);
        let settings = server
            .tree()
            .outline(cols[0].id.clone())
            .await
            .expect("outline")
            .outline
            .settings;
        assert_eq!(
            settings.source,
            Some(ImportSource {
                url: "https://example.com/openapi.json".into(),
                folder: None,
                auto_sync_minutes: Some(15),
            })
        );
        let prefs = server.prefs().workspace(cols[0].id.clone()).await.unwrap_or_default();
        assert!(prefs.auto_sync_sources.is_empty());
    }

    #[gpui_kit::test]
    async fn arrow_keys_navigate_project_cards_reset_on_search_and_enter_opens(cx: &mut TestAppContext) {
        use cyberapi_core::prefs::AppPrefs;
        use gpui_kit::test::TestWindowExt as _;

        let store = MemoryStore::new();
        let storage = store.storage();
        let alpha = storage
            .collections()
            .create(NewCollection {
                name: "Alpha".into(),
                ..Default::default()
            })
            .await
            .expect("create alpha");
        let beta = storage
            .collections()
            .create(NewCollection {
                name: "Beta".into(),
                ..Default::default()
            })
            .await
            .expect("create beta");
        let gamma = storage
            .collections()
            .create(NewCollection {
                name: "Gamma".into(),
                ..Default::default()
            })
            .await
            .expect("create gamma");

        let prefs = AppPrefs {
            collection_sort: SortOrder::NameAsc,
            ..Default::default()
        };
        let engine: Arc<dyn HttpEngine> = Arc::new(StaticSpecEngine(b"{}"));
        cx.update(|cx| {
            gpui_kit::init(cx);
            bind_keys(cx);
            AppStore::init(storage.clone(), engine, prefs, crate::Extras::default(), cx);
        });

        let mut view = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(900.), px(600.)), |window, cx| {
                let dashboard = cx.new(|cx| DashboardView::new(window, cx));
                view = Some(dashboard.clone());
                Root::new(dashboard, window, cx)
            })
            .into();
        let view = view.expect("dashboard view");
        cx.run_until_parked();

        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press("down", cx);
            assert!(window.try_find(format!("collection-highlight-{}", alpha.id)).is_some());

            window.press("right", cx);
            assert!(window.try_find(format!("collection-highlight-{}", beta.id)).is_some());

            // 2 columns at 900px width: Down from Beta (row 0 col 1) lands on Gamma (row 1 col 0).
            window.press("down", cx);
            assert!(window.try_find(format!("collection-highlight-{}", gamma.id)).is_some());

            window.press("up", cx);
            assert!(window.try_find(format!("collection-highlight-{}", alpha.id)).is_some());

            // Typing in search emits InputEvent::Change and resets highlight cleanly.
            window.press("secondary-f", cx);
            window.input("Gam", cx);
        })
        .expect("window is open");
        cx.run_until_parked();

        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(view.read(cx).highlighted, None);

            // Escape clears search; pressing Escape again returns focus to grid.
            window.press("escape", cx);
            window.press("escape", cx);
        })
        .expect("window is open");
        cx.run_until_parked();

        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.press("down", cx);
            window.press("right", cx);
            assert_eq!(view.read(cx).highlighted, Some(beta.id.clone()));
            window.press("enter", cx);
        })
        .expect("window is open");
        cx.run_until_parked();

        cx.read(|cx| {
            let route = AppStore::global(cx).state().read(cx).route().clone();
            assert_eq!(route, crate::states::Route::Workspace(beta));
        });
    }
}
