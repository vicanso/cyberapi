//! Project card rendering, status badges, sync chips, and context menu actions.

use super::DashboardView;
use crate::i18n;
use crate::states::{AppStore, DashboardState, ServerStatus};
use crate::views::design;
use crate::views::marked::marked;
use cyberapi_core::access::CollectionRole;
use cyberapi_core::format::{Ago, ago};
use cyberapi_core::model::Collection;
use cyberapi_core::{CollectionId, Timestamp};
use gpui_kit::assets::IconName as Icons;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, Context, Entity, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, WeakEntity, div, px, rems,
};
use rust_i18n::t;

/// What a card's menu acts on.
#[derive(Clone)]
pub(super) struct CardActions {
    collection: Collection,
    view: WeakEntity<DashboardView>,
    manages: bool,
    shares: bool,
    /// The project has changes the server has not had.
    unsynced: bool,
    /// G1: one of this machine's, which may go to the server.
    uploads: bool,
}

impl DashboardView {
    pub(super) fn render_card(
        &self,
        collection: &Collection,
        keyword: &str,
        now: Timestamp,
        view: WeakEntity<Self>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let state = self.state.read(cx);
        let api_count = state.api_count(&collection.id);
        let unsynced = state.unsynced(&collection.id);
        let syncing = state.syncing(&collection.id);
        let unreachable = state.unreachable(&collection.id, cx).map(|reason| {
            crate::views::unreachable_note(format!("collection-unreachable-{}", collection.id).into(), &reason, cx)
        });
        let sync = unsynced.map(|behind| sync_chip(collection.id.clone(), behind, syncing, unreachable, &self.state));
        let place = place_of(collection, state.from_server(&collection.id), cx);
        let actions = CardActions {
            collection: collection.clone(),
            view: view.clone(),
            manages: collection.role.can_manage(),
            shares: collection.owner.is_some() && AppStore::global(cx).directory(cx).is_some(),
            unsynced: unsynced.is_some(),
            uploads: state.uploads(&collection.id),
        };
        let context_actions = actions.clone();
        let key = collection.id.to_string();
        let highlighted = self.highlighted.as_ref() == Some(&collection.id);
        let opened = collection.clone();
        let theme = cx.theme();
        let (muted, hover_bg, radius) = (theme.muted_foreground, theme.list_hover, theme.radius_lg);
        let (surface, border, hover_border, shadow, hover_shadow, active_bg) = (
            design::card_surface(cx),
            design::card_border(cx),
            design::card_hover_border(cx),
            design::card_shadow(cx),
            design::card_hover_shadow(cx),
            design::active_card_bg(cx),
        );

        let card = v_flex()
            .id(SharedString::from(format!("collection-{key}")))
            .relative()
            .min_h(rems(7.25))
            .justify_between()
            .gap_3()
            .p_4()
            .rounded(radius)
            .border_1()
            .border_color(border)
            .bg(surface)
            .shadow(shadow)
            .hover(move |style| {
                style
                    .border_color(hover_border)
                    .bg(hover_bg)
                    .shadow(hover_shadow.clone())
            });
        self.apply_card_highlight(card, &key, highlighted, &view, cx)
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
                            .child(self.render_card_header(collection, &key, keyword, actions, cx))
                            .child(description_line(&key, &collection.description, muted)),
                    ),
            )
            .child(render_card_footer(
                collection.updated_at,
                now,
                sync,
                place,
                api_count,
                cx,
            ))
    }

    fn render_card_header(
        &self,
        collection: &Collection,
        key: &str,
        keyword: &str,
        actions: CardActions,
        cx: &App,
    ) -> impl IntoElement {
        let more_tip = t!("dashboard.more", name = collection.name).to_string();
        h_flex()
            .items_center()
            .gap_1p5()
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
            .children(self.render_card_source_icon(collection, key, cx))
            .children(self.render_card_cloud_icon(collection, key, cx))
            .child(
                // The menu's own clicks must not open or press-flash the card.
                div()
                    .id(SharedString::from(format!("collection-actions-{key}")))
                    .flex_none()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        Button::new(SharedString::from(format!("collection-more-{key}")))
                            .ghost()
                            .small()
                            .min_w(px(28.))
                            .min_h(px(28.))
                            .icon(IconName::Ellipsis)
                            .tooltip(more_tip)
                            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| card_menu(menu, &actions)),
                    ),
            )
    }

    fn render_card_source_icon(&self, collection: &Collection, key: &str, cx: &App) -> Option<AnyElement> {
        let (url, auto_sync) = self.state.read(cx).source_info(&collection.id)?;
        let is_server = self.state.read(cx).serves_docs(Some(&collection.id));
        let tip = match auto_sync {
            Some(minutes) if is_server => {
                t!("dashboard.source_server_auto_sync", url = url, minutes = minutes).to_string()
            }
            Some(minutes) => t!("dashboard.source_auto_sync", url = url, minutes = minutes).to_string(),
            None => t!("dashboard.source_bound", url = url).to_string(),
        };
        let color = if auto_sync.is_some() {
            cx.theme().green
        } else {
            cx.theme().muted_foreground
        };
        Some(
            div()
                .id(SharedString::from(format!("collection-source-{key}")))
                .flex_none()
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .child(Icon::new(Icons::RefreshCw).xsmall().text_color(color))
                .into_any_element(),
        )
    }

    fn render_card_cloud_icon(&self, collection: &Collection, key: &str, cx: &App) -> Option<AnyElement> {
        let state = self.state.read(cx);
        if !state.from_server(&collection.id) {
            return None;
        }
        let unreached = state.unreachable(&collection.id, cx).is_some();
        let (icon, tip, color) = if unreached {
            (Icons::CloudOff, t!("dashboard.on_server_unreached"), cx.theme().warning)
        } else {
            (Icons::Cloud, t!("dashboard.on_server"), cx.theme().blue)
        };
        let tip = tip.to_string();
        Some(
            div()
                .id(SharedString::from(format!("collection-cloud-{key}")))
                .flex_none()
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .child(Icon::new(icon).small().text_color(color))
                .into_any_element(),
        )
    }
}

fn render_card_footer(
    updated_at: Timestamp,
    now: Timestamp,
    sync: Option<AnyElement>,
    place: Option<String>,
    api_count: Option<usize>,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let (muted, muted_bg) = (theme.muted_foreground, theme.muted);
    h_flex()
        .pl(rems(3.25))
        .pt_0p5()
        .gap_2()
        .items_center()
        .text_xs()
        .text_color(muted)
        .font_features(design::tabular_nums())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(updated_label(updated_at, now)),
        )
        .children(sync)
        .when_some(place, |this, place| this.child(div().min_w_0().truncate().child(place)))
        .when_some(api_count, |this, count| {
            this.child(
                div()
                    .flex_none()
                    .px_2()
                    .py_0p5()
                    .rounded_full()
                    .bg(muted_bg)
                    .text_color(muted)
                    .child(i18n::counted("workspace.api", count)),
            )
        })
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

/// A card's word that its changes are not on the server yet — and that the
/// server moved on too, when it did — and the button that syncs them
/// (`docs/server-sync.md` §3.2, §3.3).
fn sync_chip(
    id: CollectionId,
    behind: bool,
    syncing: bool,
    unreachable: Option<AnyElement>,
    state: &Entity<DashboardState>,
) -> AnyElement {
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
        // Its clicks must not open or press-flash the project card.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
                .small()
                .min_w(px(26.))
                .min_h(px(26.))
                .icon(Icons::CloudUpload)
                .tooltip(t!("sync.sync").to_string())
                .loading(syncing)
                .on_click(move |_, _, cx| state.update(cx, |state, cx| state.sync(&id, false, cx)))
                .into_any_element(),
        })
        .into_any_element()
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
                        crate::views::open_access_dialog(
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

/// A card's description on one line under the name, the whole of it on
/// hover. The line stays present when empty so cards share a steady rhythm.
fn description_line(key: &str, description: &str, muted: Hsla) -> impl IntoElement {
    let description = SharedString::from(description.trim().to_string());
    let painted = description.clone();
    div()
        .id(SharedString::from(format!("collection-description-{key}")))
        .h(rems(1.3))
        .text_xs()
        .text_color(muted)
        .overflow_hidden()
        .when(!description.is_empty(), |this| {
            this.child(
                gpui_kit::canvas(
                    move |bounds, window, _cx| {
                        let rem = window.rem_size();
                        let font_size = rem * 0.75;
                        let line_height = window.pixel_snap(rem * 1.3);
                        let shown = gpui_kit::base::plot::label::truncate_text_to_width(
                            &painted,
                            font_size,
                            bounds.size.width.as_f32(),
                            window,
                        );
                        let run = gpui_kit::TextRun {
                            len: shown.len(),
                            font: window.text_style().font(),
                            color: muted,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let line = window.text_system().shape_line(shown, font_size, &[run], None);
                        (line, line_height)
                    },
                    move |bounds, (line, line_height), window, cx| {
                        let _ = line.paint(bounds.origin, line_height, gpui_kit::TextAlign::Left, None, window, cx);
                    },
                )
                .size_full(),
            )
            .tooltip(move |window, cx| Tooltip::new(description.clone()).build(window, cx))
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
        .size(rems(2.5))
        .flex_none()
        .rounded(theme.radius_lg)
        .border_1()
        .border_color(color.opacity(0.24))
        .items_center()
        .justify_center()
        .bg(color.opacity(0.15))
        .text_base()
        .font_semibold()
        .text_color(color)
        .child(letter)
}

/// A server project's: the team it belongs to, unless the reader's own
/// space, and the reader's role where it is less than managing. This
/// machine's, said as such where the desktop lists them among a server's.
fn place_of(collection: &Collection, from_server: bool, cx: &App) -> Option<String> {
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
