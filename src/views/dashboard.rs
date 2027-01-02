//! The project list (M2): find, order, open, create, edit and delete
//! projects. The data and the changes belong to `DashboardState`; this draws
//! them and forwards what the reader asks for.

mod card;
mod editor;
mod keyboard;

use self::editor::ProjectEditorView;
use super::workspace::ProjectImportSource;
use crate::i18n;
use crate::states::{AppStore, DashboardEvent, DashboardState, Load, ServerStatus};
use crate::views::group_dialog::open_group_dialog;
use crate::views::name_dialog::ok_button;
use crate::views::open_merge_conflict_dialog;
use crate::views::pick::pick;
use cyberapi_core::collection::{SortOrder, group_names, group_of, grouped};
use cyberapi_core::directory::Team;
use cyberapi_core::model::Collection;
use cyberapi_core::{CollectionId, TeamId, Timestamp};
use gpui_kit::assets::IconName as Icons;
use gpui_kit::base::ScrollBounce;
use gpui_kit::base::motion::{MotionReveal, spring};
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogClose, DialogFooter};
use gpui_kit::component::empty::{
    Empty, EmptyContent, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle,
};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::Scrollbar;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, InteractiveElement as _,
    IntoElement, KeyBinding, MouseButton, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window, div, px, rems,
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

    fn open_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let then = move |import: ProjectImportSource, window: &mut Window, cx: &mut App| {
            let view = view.clone();
            window.defer(cx, move |window, cx| {
                let _ = view.update(cx, |this, cx| this.open_editor_for(None, Some(import), window, cx));
            });
        };
        super::workspace::open_import_project_dialog(then, window, cx);
    }

    pub(super) fn open_editor(&mut self, existing: Option<Collection>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_editor_for(existing, None, window, cx);
    }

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
                .w(crate::views::design::modal_width(35.7, 440., 650., window, cx))
                .child(crate::views::dialog_body(editor.clone()))
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|button| button.label(t!("common.cancel").to_string())))
                        .child(ok_button("collection-dialog-ok", ok_label.clone(), on_ok.clone())),
                )
                .on_ok(on_ok)
        });
    }

    pub(super) fn open_group(&mut self, collection: Collection, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn open_upload(&mut self, collection: Collection, window: &mut Window, cx: &mut Context<Self>) {
        let Some(server) = AppStore::global(cx).server() else {
            return;
        };
        let ServerStatus::SignedIn(me) = server.read(cx).status() else {
            return;
        };
        let teams = me.teams.clone();
        let first = teams
            .iter()
            .find(|team| !team.personal)
            .or(teams.first())
            .map(|team| team.id.clone());
        let Some(first) = first else { return };
        let chosen: Rc<RefCell<TeamId>> = Rc::new(RefCell::new(first));
        let state = self.state.clone();
        window.open_dialog(cx, move |dialog, window, cx| {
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
                .w(crate::views::design::modal_width(34.3, 420., 620., window, cx))
                .child(crate::views::dialog_body(
                    v_flex()
                        .gap_3()
                        .child(div().text_sm().child(t!("sync.upload_description").to_string()))
                        .child(
                            v_flex()
                                .gap_1p5()
                                .child(div().text_sm().font_medium().child(t!("dashboard.team").to_string()))
                                .child(
                                    pick(
                                        "upload-team",
                                        label,
                                        options,
                                        Some(picked),
                                        false,
                                        move |id, window, _| {
                                            *choose.borrow_mut() = id;
                                            window.refresh();
                                        },
                                    )
                                    .full_width(),
                                ),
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

    pub(super) fn confirm_discard(&mut self, collection: Collection, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn confirm_delete(&mut self, collection: Collection, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.clone();
        let description = match self.state.read(cx).api_count(&collection.id) {
            Some(0) | None => t!("dashboard.delete_description").to_string(),
            Some(count) => t!(
                "dashboard.delete_description_count",
                apis = i18n::counted("workspace.api", count)
            )
            .to_string(),
        };
        let description = match self.state.read(cx).unsynced(&collection.id) {
            Some(_) => format!("{description}\n{}", t!("sync.delete_loses_draft")),
            None => description,
        };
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
        let (muted, muted_bg, bg) = (theme.muted_foreground, theme.muted, theme.background);
        h_flex()
            .flex_wrap()
            .px_6()
            .py_3()
            .gap_x_3()
            .gap_y_2()
            .items_center()
            .bg(if translucent { toolbar_bg } else { bg })
            .border_b_1()
            .border_color(hairline)
            .child(div().text_lg().font_semibold().child(t!("dashboard.title").to_string()))
            .child(
                div()
                    .min_h(rems(1.4))
                    .px_2()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(muted_bg)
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
                    crate::views::design::form_input(Input::new(&self.search))
                        .w(rems(20.))
                        .cleanable(true)
                        .prefix(Icon::new(IconName::Search).text_color(muted))
                        .when_some(shortcut, |input, shortcut| input.suffix(shortcut)),
                    cx,
                ),
            )
            .child(
                Button::new("dashboard-sort")
                    .outline()
                    .icon(IconName::SortAscending)
                    .label(sort_label(sort))
                    .dropdown_caret(true)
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
            .when(self.state.read(cx).hears_server(), |this| {
                this.child(
                    Button::new("dashboard-refresh")
                        .ghost()
                        .icon(Icons::RotateCw)
                        .tooltip(t!("dashboard.refresh").to_string())
                        .on_click(cx.listener(|this, _, _, cx| this.state.update(cx, |state, cx| state.refresh(cx)))),
                )
            })
            .child(
                Button::new("dashboard-history")
                    .outline()
                    .icon(Icons::Clock)
                    .label(t!("global_history.button").to_string())
                    .tooltip(t!("global_history.tooltip").to_string())
                    .on_click(|_, window, cx| crate::views::open_global_history_dialog(window, cx)),
            )
            .child(
                Button::new("dashboard-import")
                    .outline()
                    .icon(Icons::Import)
                    .label(t!("import.title").to_string())
                    .on_click(cx.listener(|this, _, window, cx| this.open_import(window, cx))),
            )
            .child(
                Button::new("dashboard-new")
                    .primary()
                    .icon(IconName::Plus)
                    .label(t!("dashboard.new").to_string())
                    .on_click(cx.listener(|this, _, window, cx| this.open_editor(None, window, cx))),
            )
    }

    fn render_body(&self, sort: SortOrder, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let keyword = self.search.read(cx).value().to_string();
        let state = self.state.read(cx);
        let load = state.load().clone();
        let total = state.collections().len();
        let app = AppStore::global(cx).state().read(cx);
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
                let columns = keyboard::columns_for_width(window.viewport_size().width) as u16;
                let body = if groups.iter().all(|(name, _, _)| name.is_none()) {
                    let collections: Vec<Collection> = groups.into_iter().flat_map(|(_, list, _)| list).collect();
                    self.render_grid(&collections, &keyword, columns, now, cx)
                } else {
                    self.render_grouped_sections(groups, &keyword, columns, now, window, cx)
                };
                let grid = div()
                    .id("dashboard-grid")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.grid_scroll)
                    .px_6()
                    .pt_4()
                    .pb_6()
                    .child(body);
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(ScrollBounce::new("dashboard-grid-bounce", &self.grid_scroll, grid))
                    .child(div().absolute().inset_0().child(Scrollbar::vertical(&self.grid_scroll)))
                    .into_any_element()
            }
        }
    }

    fn render_grouped_sections(
        &self,
        groups: Vec<(Option<String>, Vec<Collection>, bool)>,
        keyword: &str,
        columns: u16,
        now: Timestamp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let policy = cx.theme().motion.spring_control;
        let mut sections = Vec::with_capacity(groups.len());
        for (index, (name, collections, folded)) in groups.into_iter().enumerate() {
            let group_key: SharedString = match &name {
                Some(name) => format!("dashboard-group-reveal:{name}").into(),
                None => "dashboard-group-reveal:__ungrouped".into(),
            };
            let target = if folded { 0.0_f32 } else { 1.0_f32 };
            let raw_progress = spring(group_key.clone(), target, policy, window, cx).clamp(0.0, 1.0);
            let progress = if !folded {
                raw_progress.max(f32::MIN_POSITIVE)
            } else {
                raw_progress
            };
            let header = self.render_group_header(index, name, collections.len(), folded, cx);
            let grid_inner = div()
                .id(("dashboard-group-grid", index))
                .test_support()
                .px_3()
                .pt_3()
                .pb_2()
                .opacity(progress)
                .child(self.render_grid(&collections, keyword, columns, now, cx))
                .into_any_element();
            let reveal = div()
                .mx(px(-12.))
                .id(("dashboard-group-reveal-box", index))
                .test_support()
                .child(MotionReveal::new(
                    SharedString::from(format!("{group_key}-mask")),
                    progress,
                    grid_inner,
                ));
            sections.push(v_flex().child(header).child(reveal));
        }
        v_flex().gap_4().children(sections).into_any_element()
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
        let group_hover_id = SharedString::from(format!("dashboard-group-row-{index}"));
        h_flex()
            .id(("dashboard-group", index))
            .group(group_hover_id.clone())
            .test_support()
            .self_start()
            .min_h(rems(2.0))
            .gap_2()
            .px_2()
            .py_1()
            .rounded(radius)
            .items_center()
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
                    .min_w(rems(1.35))
                    .min_h(rems(1.35))
                    .px_1p5()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(theme.muted)
                    .text_xs()
                    .text_color(muted)
                    .font_features(crate::views::design::tabular_nums())
                    .child(count.to_string()),
            )
            .when_some(name, |this, name| {
                this.child(
                    // The menu's own clicks must not fold or press-flash the group.
                    div()
                        .id(("dashboard-group-actions", index))
                        .opacity(0.65)
                        .group_hover(group_hover_id, |style| style.opacity(1.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            crate::views::design::compact_icon_button(
                                Button::new(("dashboard-group-more", index)).ghost(),
                            )
                            .icon(IconName::Ellipsis)
                            .dropdown_menu_with_anchor(
                                Anchor::TopLeft,
                                move |menu, _, _| {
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
                                },
                            ),
                        ),
                )
            })
            .into_any_element()
    }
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
        if window.focused(cx).is_none() {
            self.focus.focus(window, cx);
        }
        let app = AppStore::global(cx).state().read(cx);
        let sort = app.prefs().collection_sort;
        let collections = self.state.read(cx).collections();
        let total = collections.len();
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

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::component::Root;
    use gpui_kit::test::TestWindowExt as _;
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

    #[gpui_kit::test]
    async fn arrow_keys_navigate_project_cards_reset_on_search_and_enter_opens(cx: &mut TestAppContext) {
        use cyberapi_core::prefs::AppPrefs;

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

    #[gpui_kit::test]
    async fn group_fold_animates_with_interruptible_spring_and_snaps_on_reduce_motion(cx: &mut TestAppContext) {
        use cyberapi_core::prefs::AppPrefs;
        use std::collections::BTreeMap;
        use std::time::Duration;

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

        let mut project_groups = BTreeMap::new();
        project_groups.insert(alpha.id.clone(), "Core".to_string());
        let prefs = AppPrefs {
            project_groups,
            ..Default::default()
        };
        let engine: Arc<dyn HttpEngine> = Arc::new(StaticSpecEngine(b"{}"));
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::component::Theme::update(cx, crate::views::design::apply_motion_tokens);
            bind_keys(cx);
            AppStore::init(storage.clone(), engine, prefs, crate::Extras::default(), cx);
        });

        let window: AnyWindowHandle = cx
            .open_window(size(px(900.), px(600.)), |window, cx| {
                let dashboard = cx.new(|cx| DashboardView::new(window, cx));
                Root::new(dashboard, window, cx)
            })
            .into();
        cx.run_until_parked();

        // Initially unfolded: complete measure pass and verify open height + no 1-frame collapse flash when starting to fold.
        let full_height = cx
            .update_window(window, |_, window, cx| {
                window.render_frame(cx);
                window.render_frame(cx);
                let reveal_box = window.find(("dashboard-group-reveal-box", 0usize)).bounds();
                assert!(reveal_box.size.height > px(80.), "grid should be open: {reveal_box:?}");
                assert!(window.try_find(("dashboard-group-grid", 0usize)).is_some());
                // Click group header to fold and render immediately: must not collapse to 0px on frame 1.
                window.click(("dashboard-group", 0usize), cx);
                window.render_frame(cx);
                let frame_one = window.find(("dashboard-group-reveal-box", 0usize)).bounds();
                assert!(
                    frame_one.size.height > px(0.),
                    "fold start must not flash 0px on frame 1: {frame_one:?}"
                );
                reveal_box.size.height
            })
            .expect("open window");
        cx.run_until_parked();

        // Mid-flight after 80ms: height is partially collapsed (interruptible reveal).
        cx.executor().advance_clock(Duration::from_millis(80));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let mid = window.find(("dashboard-group-reveal-box", 0usize)).bounds();
            assert!(
                mid.size.height > px(0.) && mid.size.height < full_height,
                "expected mid-flight reveal height between 0 and {full_height:?}, got {:?}",
                mid.size.height
            );
            // Reverse mid-flight back open!
            window.click(("dashboard-group", 0usize), cx);
            window.render_frame(cx);
        })
        .expect("mid-flight fold");
        cx.run_until_parked();

        // Settles open cleanly.
        cx.executor().advance_clock(Duration::from_millis(450));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let reopened = window.find(("dashboard-group-reveal-box", 0usize)).bounds();
            assert!(
                (reopened.size.height - full_height).abs() < px(1.),
                "expected settled open height near {full_height:?}, got {:?}",
                reopened.size.height
            );
            // Fold to completion.
            window.click(("dashboard-group", 0usize), cx);
            window.render_frame(cx);
        })
        .expect("fold to completion");
        cx.run_until_parked();

        cx.executor().advance_clock(Duration::from_millis(500));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let settled = window.find(("dashboard-group-reveal-box", 0usize)).bounds();
            assert_eq!(settled.size.height, px(0.));
            assert!(
                window.try_find(("dashboard-group-grid", 0usize)).is_none(),
                "settled folded group keeps child excluded from prepaint/hit-testing"
            );
        })
        .expect("settled fold unmounted");

        // Under reduce_motion(true), folding/unfolding snaps in a single frame.
        cx.update(|cx| cx.set_reduce_motion(true));
        cx.update_window(window, |_, window, cx| {
            window.click(("dashboard-group", 0usize), cx);
            window.render_frame(cx);
            assert_eq!(
                window.find(("dashboard-group-reveal-box", 0usize)).bounds().size.height,
                full_height
            );
            assert!(window.try_find(("dashboard-group-grid", 0usize)).is_some());
            window.click(("dashboard-group", 0usize), cx);
            window.render_frame(cx);
            assert_eq!(
                window.find(("dashboard-group-reveal-box", 0usize)).bounds().size.height,
                px(0.)
            );
            assert!(window.try_find(("dashboard-group-grid", 0usize)).is_none());
        })
        .expect("reduce motion instant snap");
    }
}
