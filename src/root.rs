//! The main window's content: the title bar and the page the route names.

use crate::APP_NAME;
use crate::i18n;
use crate::states::{AppEvent, AppStore, Route, WorkspaceState};
use crate::views::{
    DashboardView, OpenPalette, ROOT_CONTEXT, WorkspaceView, follow_update, open_about_dialog, open_accounts_dialog,
    open_cookies_dialog, open_mcp_dialog, open_palette, open_password_dialog, open_project_auth,
    open_self_check_dialog, open_sessions_dialog, open_settings, open_shortcuts_dialog, open_teams_dialog,
    open_variables_dialog, update_chip,
};
use cyberapi_core::model::VariableCategory;
#[cfg(not(target_family = "wasm"))]
use cyberapi_core::prefs::{MonitorPlacement, fills_monitor};
use cyberapi_core::prefs::{MotionPreference, TextPrefs, ThemeMode};
use gpui_kit::assets::IconName as Icons;
use gpui_kit::base::motion::{MotionStatus, Transition, TransitionState};
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, Theme, ThemeMode as ComponentThemeMode, TitleBar, WindowExt as _, h_flex,
    try_parse_color, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, Styled as _, Subscription, WeakEntity, Window, div, hsla, px,
};
#[cfg(not(target_family = "wasm"))]
use gpui_kit::{Pixels, Task};
use rust_i18n::t;
use std::path::PathBuf;
#[cfg(not(target_family = "wasm"))]
use std::time::Duration;

#[cfg(not(target_family = "wasm"))]
fn monitor_id(window: &Window, cx: &App) -> Option<String> {
    Some(window.display(cx)?.uuid().ok()?.to_string())
}

#[cfg(not(target_family = "wasm"))]
fn window_is_zoomed(window: &Window, cx: &App) -> bool {
    if window.is_maximized() || window.is_fullscreen() || window.is_simple_fullscreen() {
        return true;
    }
    let Some(display) = window.display(cx) else {
        return false;
    };
    let visible = display.visible_bounds().size;
    fills_monitor(
        px_u32(window.bounds().size.width),
        px_u32(window.bounds().size.height),
        px_u32(visible.width),
        px_u32(visible.height),
    )
}

#[cfg(not(target_family = "wasm"))]
fn px_i32(value: Pixels) -> i32 {
    f32::from(value).round() as i32
}

#[cfg(not(target_family = "wasm"))]
fn px_u32(value: Pixels) -> u32 {
    let rounded = f32::from(value).round();
    if rounded.is_sign_negative() { 0 } else { rounded as u32 }
}

enum Page {
    Dashboard(Entity<DashboardView>),
    Workspace(Entity<WorkspaceView>),
}

pub struct CyberApi {
    page: Page,
    route_fade: Option<TransitionState<f32>>,
    /// The settings the window was last drawn with, to see what changed.
    theme: ThemeMode,
    text: TextPrefs,
    language: Option<String>,
    motion: MotionPreference,
    translucent: bool,
    _subscriptions: Vec<Subscription>,
    /// A windowed position waiting until it stops moving. A zoom drops it,
    /// so an animation frame never becomes the size to restore.
    #[cfg(not(target_family = "wasm"))]
    pending_window: Option<(String, MonitorPlacement)>,
    #[cfg(not(target_family = "wasm"))]
    window_save: Option<Task<()>>,
    /// The latest sample was a zoom or a frame that fills the monitor.
    #[cfg(not(target_family = "wasm"))]
    zoomed: bool,
}

impl CyberApi {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = AppStore::global(cx).state().clone();
        let prefs = state.read(cx).prefs().clone();
        apply_theme(prefs.theme, &prefs.text, window, cx);
        crate::views::design::apply_motion_preference(prefs.motion, cx);
        let mut subscriptions = vec![
            // F14.1: "follow the system" keeps following it.
            cx.observe_window_appearance(window, |_, window, cx| {
                let prefs = AppStore::global(cx).state().read(cx).prefs().clone();
                if prefs.theme == ThemeMode::System {
                    apply_theme(prefs.theme, &prefs.text, window, cx);
                }
            }),
            cx.observe_in(&state, window, |this, _, window, cx| {
                this.follow_settings(window, cx);
                this.follow_route(window, cx);
            }),
            cx.subscribe_in(&state, window, |this, _, event, window, cx| {
                let note = match event {
                    AppEvent::BackedUp(path) => Notification::success(t!("backup.saved", path = path).to_string()),
                    AppEvent::Restored => {
                        // The list again, read from what was restored.
                        let route = AppStore::global(cx).state().read(cx).route().clone();
                        this.page = Self::page_for(route, window, cx);
                        this.sync_dashboard_url(cx);
                        cx.notify();
                        Notification::success(t!("backup.restored").to_string())
                    }
                    AppEvent::Cleared => {
                        let route = AppStore::global(cx).state().read(cx).route().clone();
                        this.page = Self::page_for(route, window, cx);
                        this.sync_dashboard_url(cx);
                        cx.notify();
                        Notification::success(t!("settings.cleared").to_string())
                    }
                    AppEvent::Failed(error) => Notification::error(i18n::store_error(error)),
                    AppEvent::BackupFailed(failure) => Notification::error(i18n::backup_error(failure)),
                    AppEvent::FileFailed(message) => Notification::error(message.clone()),
                };
                window.push_notification(note, cx);
            }),
        ];
        // The desktop looks for a newer release a moment after it opens.
        if let Some(updates) = AppStore::global(cx).updates().cloned() {
            subscriptions.push(cx.observe(&updates, |_, _, cx| cx.notify()));
            subscriptions.push(cx.subscribe_in(&updates, window, |_, _, event, window, cx| {
                follow_update(event, window, cx);
            }));
            updates.update(cx, |updates, cx| updates.check_at_start(cx));
        }
        if let Some(local_mcp) = AppStore::global(cx).local_mcp().cloned() {
            subscriptions.push(cx.observe(&local_mcp, |_, _, cx| cx.notify()));
        }
        let mentions = AppStore::global(cx).mentions().clone();
        subscriptions.push(cx.observe(&mentions, |_, _, cx| cx.notify()));
        let page = Self::page_for(state.read(cx).route().clone(), window, cx);
        let prefs = state.read(cx).prefs().clone();
        let root = Self {
            page,
            route_fade: None,
            theme: prefs.theme,
            text: prefs.text,
            language: prefs.language,
            motion: prefs.motion,
            translucent: prefs.translucent_materials,
            _subscriptions: subscriptions,
            #[cfg(not(target_family = "wasm"))]
            pending_window: None,
            #[cfg(not(target_family = "wasm"))]
            window_save: None,
            #[cfg(not(target_family = "wasm"))]
            zoomed: false,
        };
        Self::open(root, window, cx)
    }

    #[cfg(not(target_family = "wasm"))]
    fn open(mut self, window: &mut Window, cx: &mut Context<Self>) -> Self {
        self.watch_window(window, cx);
        self.set_title(window, cx);
        self.sync_dashboard_url(cx);
        self
    }

    #[cfg(target_family = "wasm")]
    fn open(self, window: &mut Window, cx: &mut Context<Self>) -> Self {
        self.set_title(window, cx);
        self.sync_dashboard_url(cx);
        self
    }

    /// The window's position on its monitor, written once it settles.
    /// macOS close only hides, so quitting flushes whatever is still waiting.
    #[cfg(not(target_family = "wasm"))]
    fn watch_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self._subscriptions
            .push(cx.observe_window_bounds(window, |this, window, cx| {
                this.sample_window(window, cx);
            }));
        self._subscriptions
            .push(cx.observe_window_display(window, |this, window, cx| {
                this.sample_window(window, cx);
            }));
        self._subscriptions.push(cx.on_app_quit(|this, cx| {
            if !this.zoomed {
                this.commit_pending(cx);
            }
            this.pending_window = None;
            this.window_save = None;
            let state = AppStore::global(cx).state().clone();
            let (prefs, gate) = state.update(cx, |state, _| state.prefs_to_flush());
            let call = AppStore::global(cx).storage().prefs().set_app(prefs);
            let turn = gate.lock_arc();
            async move {
                let _turn = turn.await;
                if let Err(error) = call.await {
                    tracing::warn!(%error, "the settings could not be saved");
                }
            }
        }));
    }

    /// A settled windowed frame is kept. A zoom, a fullscreen, or a frame
    /// that fills the monitor (a Fill) is kept as being zoomed there, over
    /// the size from before the double-click: the next launch opens zoomed,
    /// and returns to that size.
    #[cfg(not(target_family = "wasm"))]
    fn sample_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = monitor_id(window, cx) else {
            return;
        };
        let zoomed = window_is_zoomed(window, cx);
        self.zoomed = zoomed;
        if zoomed {
            self.pending_window = None;
            self.window_save = None;
            let state = AppStore::global(cx).state().clone();
            state.update(cx, |state, cx| {
                state.note_monitor(&id, MonitorPlacement::default(), true, cx);
            });
            return;
        }
        let placement = MonitorPlacement {
            x: px_i32(window.bounds().origin.x),
            y: px_i32(window.bounds().origin.y),
            width: px_u32(window.viewport_size().width),
            height: px_u32(window.viewport_size().height),
            zoomed: false,
        };
        if !placement.usable() {
            return;
        }
        if self
            .pending_window
            .as_ref()
            .is_some_and(|(pending_id, pending)| pending_id == &id && *pending == placement)
        {
            return;
        }
        self.pending_window = Some((id, placement));
        self.window_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let _ = this.update(cx, |this, cx| this.commit_pending(cx));
        }));
    }

    #[cfg(not(target_family = "wasm"))]
    fn commit_pending(&mut self, cx: &mut Context<Self>) {
        let Some((id, placement)) = self.pending_window.take() else {
            return;
        };
        self.window_save = None;
        let state = AppStore::global(cx).state().clone();
        state.update(cx, |state, cx| {
            state.note_monitor(&id, placement, false, cx);
        });
    }

    fn page_for(route: Route, window: &mut Window, cx: &mut Context<Self>) -> Page {
        match route {
            // A new list each visit: what changed in a project shows in its
            // "last modified" on the way back.
            Route::Dashboard => Page::Dashboard(cx.new(|cx| DashboardView::new(window, cx))),
            Route::Workspace(collection) => {
                // A project made from an import takes it in as it opens (#65).
                let state = AppStore::global(cx).state().clone();
                let import = state.update(cx, |state, _| state.take_import(&collection.id));
                // F2: opened at one of its APIs.
                let selecting = state.update(cx, |state, _| state.take_selecting(&collection.id));
                let opening_response = state.update(cx, |state, _| state.take_opening_response(&collection.id));
                let view = cx.new(|cx| WorkspaceView::new(collection, window, cx));
                if let Some(import) = import {
                    view.update(cx, |view, cx| view.import_when_loaded(import, cx));
                }
                if let Some((api, response_id)) = opening_response {
                    let workspace = view.read(cx).state().clone();
                    workspace.update(cx, |workspace, cx| {
                        workspace.open_response_when_loaded(api, response_id, cx)
                    });
                } else if let Some(api) = selecting {
                    let workspace = view.read(cx).state().clone();
                    workspace.update(cx, |workspace, cx| workspace.select_when_loaded(api, cx));
                }
                Page::Workspace(view)
            }
        }
    }

    /// F14.1 / F14.6 / F15.2: a new theme, text size or language shows at
    /// once. A new language builds the page again, so the strings its fields
    /// were made with are the new language's too; an open project keeps its
    /// state, so nothing it holds is read again or lost.
    fn follow_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prefs = AppStore::global(cx).state().read(cx).prefs().clone();
        if prefs.theme != self.theme {
            self.theme = prefs.theme;
            self.text = prefs.text.clone();
            apply_theme(prefs.theme, &prefs.text, window, cx);
        } else if prefs.text != self.text {
            self.text = prefs.text.clone();
            apply_text(&prefs.text, window, cx);
        }
        if prefs.motion != self.motion {
            self.motion = prefs.motion;
            crate::views::design::apply_motion_preference(prefs.motion, cx);
            window.refresh();
        }
        if prefs.translucent_materials != self.translucent {
            self.translucent = prefs.translucent_materials;
            window.set_background_appearance(crate::views::design::window_background_appearance(cx));
            cx.refresh_windows();
            cx.notify();
        }
        if prefs.language != self.language {
            self.language = prefs.language.clone();
            crate::i18n::apply(prefs.language.as_deref());
            self.page = match &self.page {
                Page::Workspace(view) => {
                    let state = view.read(cx).state().clone();
                    Page::Workspace(cx.new(|cx| WorkspaceView::with_state(state, window, cx)))
                }
                Page::Dashboard(_) => {
                    let route = AppStore::global(cx).state().read(cx).route().clone();
                    Self::page_for(route, window, cx)
                }
            };
            window.refresh();
            cx.notify();
        }
    }

    /// Swaps the page when the route names another one.
    fn follow_route(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let route = AppStore::global(cx).state().read(cx).route().clone();
        let current = match (&self.page, &route) {
            (Page::Dashboard(_), Route::Dashboard) => true,
            (Page::Workspace(view), Route::Workspace(collection)) => view.read(cx).collection_id() == &collection.id,
            _ => false,
        };
        if !current {
            self.page = Self::page_for(route, window, cx);
            self.begin_route_fade(window, cx);
            self.set_title(window, cx);
            self.sync_dashboard_url(cx);
            cx.notify();
            return;
        }
        match &self.page {
            Page::Dashboard(_) => self.sync_dashboard_url(cx),
            Page::Workspace(view) => {
                if let Route::Workspace(collection) = &route {
                    let app_state = AppStore::global(cx).state().clone();
                    let selecting = app_state.update(cx, |app, _| app.take_selecting(&collection.id));
                    let opening_response = app_state.update(cx, |app, _| app.take_opening_response(&collection.id));
                    let has_deep_link = app_state.read(cx).has_deep_link(&collection.id);
                    if let Some((api, response_id)) = opening_response {
                        let workspace = view.read(cx).state().clone();
                        workspace.update(cx, |workspace, cx| {
                            workspace.open_response_when_loaded(api, response_id, cx)
                        });
                    } else if let Some(api) = selecting {
                        let workspace = view.read(cx).state().clone();
                        workspace.update(cx, |workspace, cx| workspace.select_when_loaded(api, cx));
                    }
                    view.update(cx, |view, cx| {
                        if has_deep_link {
                            view.open_pending_deep_link(window, cx);
                        }
                        view.sync_url_now(cx);
                    });
                }
            }
        }
    }

    fn sync_dashboard_url(&self, cx: &mut App) {
        if !matches!(self.page, Page::Dashboard(_)) {
            return;
        }
        let app = AppStore::global(cx).state().clone();
        let ready = !app.read(cx).is_route_settling() && *app.read(cx).route() == Route::Dashboard;
        if !ready {
            return;
        }
        let replace_only = app.update(cx, |app, _| app.take_replace_next_url());
        crate::this_build::sync_browser_url(None, None, None, true, replace_only);
    }

    fn begin_route_fade(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if cx.reduce_motion() {
            self.route_fade = None;
            return;
        }
        let policy = Transition::new(cx.theme().motion.duration_fast);
        let fade = TransitionState::default();
        let _ = fade.sample(0.0_f32, policy, window, cx);
        self.route_fade = Some(fade);
    }

    /// F1.5: the project list is the app's name; a workspace names the
    /// window itself, after its selected API.
    fn set_title(&self, window: &mut Window, cx: &App) {
        if *AppStore::global(cx).state().read(cx).route() == Route::Dashboard {
            window.set_window_title(APP_NAME);
        }
    }

    fn render_title(&self, cx: &mut Context<Self>) -> AnyElement {
        let (pins, title) = match &self.page {
            Page::Workspace(view) => (
                Some(view.read(cx).pins().clone()),
                Some(view.read(cx).title_name().clone()),
            ),
            Page::Dashboard(_) => (None, None),
        };
        match AppStore::global(cx).state().read(cx).route() {
            Route::Dashboard => div().text_sm().child(APP_NAME).into_any_element(),
            // F1.9: Home > project, then the pins (F12.2), which take the
            // rest of the bar. The selected request is the tree's selected
            // row and, when pinned, the open tab; not repeated here.
            Route::Workspace(_) => h_flex()
                .flex_1()
                .flex_basis(px(0.))
                .min_w_0()
                .overflow_hidden()
                .items_center()
                .gap_1p5()
                .child(crate::views::stop_titlebar_drag(
                    "title-back-container",
                    Button::new("title-back")
                        .ghost()
                        .small()
                        .min_h(crate::views::design::TITLEBAR_CONTROL_HEIGHT)
                        .px_2()
                        .icon(IconName::ArrowLeft)
                        .label(t!("workspace.back").to_string())
                        .on_click(|_, _, cx| {
                            let state = AppStore::global(cx).state().clone();
                            state.update(cx, |state, cx| state.go_home(cx));
                        }),
                ))
                .child(div().text_sm().text_color(cx.theme().muted_foreground).child("/"))
                .children(title)
                .children(pins)
                .into_any_element(),
        }
    }
}

fn apply_theme(mode: ThemeMode, text: &TextPrefs, window: &mut Window, cx: &mut App) {
    match mode {
        ThemeMode::System => Theme::sync_system_appearance(Some(window), cx),
        ThemeMode::Light => Theme::change(ComponentThemeMode::Light, Some(window), cx),
        ThemeMode::Dark => Theme::change(ComponentThemeMode::Dark, Some(window), cx),
    }
    // A theme change may set its own size and faces; these stay.
    // Ghost hover paints `accent`, and the dark variant then halves its alpha.
    // The stock accent sits on the page, so the wash disappears. A list row
    // paints the same token solid, so the step stops at neutral-200 / 600:
    // neutral-300 / 500 read as a bar. `Theme::update` copies the color onto
    // `tokens.accent`, which is what the button reads.
    let dark = Theme::global(cx).mode.is_dark();
    let accent = try_parse_color(if dark { "neutral-600" } else { "neutral-200" }).expect("neutral scale");
    Theme::update(cx, |theme| {
        theme.accent = accent;
        crate::views::design::apply_motion_tokens(theme);
        // Notes come up in the bottom corner: in the top one they lay over
        // the response's buttons (text or tree, copy) for as long as they
        // stayed, and opening a project with unsynced changes shows one.
        theme.notification.placement = Anchor::BottomRight;
        // The dark theme's backdrop hardly darkens a page that is dark already;
        // a dialog should stand off it as it does in the light one.
        if dark {
            theme.overlay = hsla(0., 0., 0., 0.55);
        }
    });
    apply_text(text, window, cx);
}

/// F14.6: the interface's size is the rem everything is measured in; the
/// code editors read theirs when they draw.
fn apply_text(text: &TextPrefs, window: &mut Window, cx: &mut App) {
    let ui_font = crate::this_build::resolve_ui_font(&text.ui_font, cx);
    let mono_font = crate::this_build::resolve_editor_font(&text.editor_font, cx);
    Theme::update(cx, |theme| {
        theme.font_size = px(text.ui() as f32);
        theme.mono_font_size = px(text.editor() as f32);
        if let Some(ui_font) = ui_font {
            theme.font_family = ui_font.into();
        }
        theme.mono_font_family = mono_font.into();
    });
    window.refresh();
}

impl CyberApi {
    /// The settings menu (F14): in a project, its variables (M8) first; on
    /// the project list, where this build backs up, backing up and
    /// restoring (F13.3); where it signs in, the account last (§9).
    fn render_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let workspace = match &self.page {
            Page::Workspace(view) => Some(view.read(cx).state().downgrade()),
            Page::Dashboard(_) => None,
        };
        let backs_up = AppStore::global(cx).backups().is_some();
        let signs_in = AppStore::global(cx).has_account(cx);
        let checks_updates = AppStore::global(cx).updates().is_some();
        Button::new("title-settings")
            .ghost()
            .small()
            .min_w(crate::views::design::TITLEBAR_CONTROL_HEIGHT)
            .min_h(crate::views::design::TITLEBAR_CONTROL_HEIGHT)
            .icon(IconName::Settings)
            .tooltip(t!("menu.settings").to_string())
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu: PopupMenu, _, cx| {
                let menu = match workspace.clone() {
                    Some(workspace) => discard_item(
                        [
                            (VariableCategory::Environment, t!("variables.env_title"), Icons::Globe),
                            (VariableCategory::Custom, t!("variables.custom_title"), Icons::Braces),
                            (
                                VariableCategory::GlobalRequestHeader,
                                t!("variables.headers_title"),
                                Icons::Heading,
                            ),
                        ]
                        .into_iter()
                        .fold(menu, |menu, (category, label, icon)| {
                            let workspace = workspace.clone();
                            menu.item(PopupMenuItem::new(label.to_string()).icon(icon).on_click(
                                move |_, window, cx| {
                                    if let Some(workspace) = workspace.upgrade() {
                                        open_variables_dialog(&workspace, category, window, cx);
                                    }
                                },
                            ))
                        })
                        // #66: beside the global headers, the other thing
                        // every API of the project takes.
                        .item({
                            let workspace = workspace.clone();
                            PopupMenuItem::new(t!("project_auth.menu").to_string())
                                .icon(Icons::KeyRound)
                                .on_click(move |_, window, cx| {
                                    if let Some(workspace) = workspace.upgrade() {
                                        open_project_auth(&workspace, window, cx);
                                    }
                                })
                        }),
                        workspace,
                        cx,
                    ),
                    None if backs_up => menu
                        .item(
                            PopupMenuItem::new(t!("backup.back_up").to_string())
                                .icon(Icons::DatabaseBackup)
                                .on_click(|_, _, cx| {
                                    let state = AppStore::global(cx).state().clone();
                                    state.update(cx, |state, cx| state.back_up(cx));
                                }),
                        )
                        .item(
                            PopupMenuItem::new(t!("backup.restore").to_string())
                                .icon(Icons::ArchiveRestore)
                                .on_click(|_, window, cx| pick_backup(window, cx)),
                        ),
                    None => menu,
                };
                let cookies_ws = workspace.clone();
                let menu = menu
                    .separator()
                    .item(
                        PopupMenuItem::new(t!("cookies.title").to_string())
                            .icon(Icons::Cookie)
                            .on_click(move |_, window, cx| {
                                open_cookies_dialog(cookies_ws.as_ref().and_then(WeakEntity::upgrade), window, cx)
                            }),
                    )
                    .item(
                        PopupMenuItem::new(t!("settings.title").to_string())
                            .icon(Icons::Settings)
                            .on_click(|_, window, cx| open_settings(window, cx)),
                    )
                    .item(
                        PopupMenuItem::new(t!("shortcuts.title").to_string())
                            .icon(Icons::Keyboard)
                            .on_click(|_, window, cx| open_shortcuts_dialog(window, cx)),
                    );
                let menu = if checks_updates {
                    menu.item(
                        PopupMenuItem::new(t!("update.check_menu").to_string())
                            .icon(Icons::RefreshCw)
                            .on_click(|_, _, cx| {
                                if let Some(updates) = AppStore::global(cx).updates().cloned() {
                                    updates.update(cx, |updates, cx| updates.check(true, cx));
                                }
                            }),
                    )
                } else {
                    menu
                };
                let menu = menu.item(
                    PopupMenuItem::new(t!("about.open_dialog").to_string())
                        .icon(Icons::Info)
                        .on_click(|_, window, cx| open_about_dialog(window, cx)),
                );
                if signs_in {
                    account_items(menu, cx)
                } else if let Some(local_mcp) = AppStore::global(cx).local_mcp() {
                    let label = if local_mcp.read(cx).running() {
                        t!("mcp.menu_running", port = local_mcp.read(cx).port()).to_string()
                    } else {
                        t!("mcp.menu").to_string()
                    };
                    menu.separator().item(
                        PopupMenuItem::new(label)
                            .icon(Icons::Bot)
                            .on_click(|_, window, cx| open_mcp_dialog(window, cx)),
                    )
                } else {
                    menu
                }
            })
    }
}

/// A server project's unsynced changes given up, once asked
/// (`docs/server-sync.md` §3.3); nothing when there are none.
fn discard_item(menu: PopupMenu, workspace: WeakEntity<WorkspaceState>, cx: &App) -> PopupMenu {
    if !workspace
        .upgrade()
        .is_some_and(|workspace| workspace.read(cx).unsynced())
    {
        return menu;
    }
    menu.separator().item(
        PopupMenuItem::new(t!("sync.discard").to_string())
            .icon(Icons::Undo2)
            .danger()
            .on_click(move |_, window, cx| {
                let Some(workspace) = workspace.upgrade() else { return };
                window.open_alert_dialog(cx, move |alert, _, cx| {
                    let workspace = workspace.clone();
                    crate::views::design::standard_alert(alert, cx)
                        .title(t!("sync.discard_title").to_string())
                        .description(t!("sync.discard_description").to_string())
                        .confirm()
                        .ok_text(t!("sync.discard").to_string())
                        .ok_variant(ButtonVariant::Danger)
                        .cancel_text(t!("common.cancel").to_string())
                        .on_ok(move |_, _, cx| {
                            workspace.update(cx, |state, cx| state.take_server(cx));
                            true
                        })
                });
            }),
    )
}

/// Who is signed in, and what they do about it (§9).
fn account_items(menu: PopupMenu, cx: &App) -> PopupMenu {
    let me = AppStore::global(cx).state().read(cx).me().map(|me| me.account.clone());
    let admin = me.as_ref().is_some_and(|me| me.admin);
    let demo = me.as_ref().is_some_and(|me| me.demo);
    let menu = match &me {
        Some(me) => menu.separator().item(
            PopupMenuItem::new(t!("account.signed_in_as", name = me.label()).to_string())
                .icon(Icons::CircleUser)
                .disabled(true),
        ),
        None => menu.separator(),
    };
    let menu = menu.item(
        PopupMenuItem::new(t!("account.teams").to_string())
            .icon(Icons::Users)
            .on_click(|_, window, cx| open_teams_dialog(window, cx)),
    );
    let menu = if admin {
        menu.item(
            PopupMenuItem::new(t!("account.accounts").to_string())
                .icon(Icons::UserCog)
                .on_click(|_, window, cx| open_accounts_dialog(window, cx)),
        )
        .item(
            PopupMenuItem::new(t!("self_check.menu").to_string())
                .icon(Icons::Server)
                .on_click(|_, window, cx| open_self_check_dialog(window, cx)),
        )
    } else {
        menu
    };
    menu.item(
        PopupMenuItem::new(t!("sessions.menu").to_string())
            .icon(Icons::MonitorSmartphone)
            .on_click(|_, window, cx| open_sessions_dialog(window, cx)),
    )
    .item(
        PopupMenuItem::new(t!("mcp.menu").to_string())
            .icon(Icons::Bot)
            .on_click(|_, window, cx| open_mcp_dialog(window, cx)),
    )
    .item(
        PopupMenuItem::new(t!("account.change_password").to_string())
            .icon(Icons::KeyRound)
            .disabled(demo)
            .on_click(|_, window, cx| open_password_dialog(window, cx)),
    )
    .item(
        PopupMenuItem::new(t!("account.sign_out").to_string())
            .icon(Icons::LogOut)
            .on_click(|_, _, cx| {
                let state = AppStore::global(cx).state().clone();
                state.update(cx, |state, cx| state.sign_out(cx));
            }),
    )
}

/// F13.2: the backup to restore, picked and then confirmed.
fn pick_backup(window: &mut Window, cx: &mut App) {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: None,
    });
    window
        .spawn(cx, async move |cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = cx.update(|window, cx| confirm_restore(path, window, cx));
        })
        .detach();
}

fn confirm_restore(path: PathBuf, window: &mut Window, cx: &mut App) {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let path = path.clone();
        crate::views::design::standard_alert(alert, cx)
            .title(t!("backup.restore_title", name = name).to_string())
            .description(t!("backup.restore_description").to_string())
            .confirm()
            .ok_text(t!("backup.restore_ok").to_string())
            .ok_variant(ButtonVariant::Danger)
            .cancel_text(t!("common.cancel").to_string())
            .on_ok(move |_, _, cx| {
                let state = AppStore::global(cx).state().clone();
                state.update(cx, |state, cx| state.restore(path.clone(), cx));
                true
            })
    });
}

impl Render for CyberApi {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(not(target_family = "wasm"))]
        if crate::master_key::take_lost_key_notice() {
            cx.defer_in(window, |_, window, cx| {
                window.push_notification(Notification::warning(t!("master_key.lost_notice").to_string()), cx);
            });
        }
        let store = AppStore::global(cx);
        let app_entity = store.state().clone();
        let has_transport = store.bridge_transport(cx).is_some();
        if has_transport
            && app_entity.read(cx).has_pending_self_check()
            && !window.has_active_dialog(cx)
            && !crate::views::has_active_side_drawer(window, cx)
        {
            cx.defer_in(window, move |_, window, cx| {
                if app_entity.update(cx, |app, _| app.take_pending_self_check()) {
                    open_self_check_dialog(window, cx);
                }
            });
        }
        let page_opacity = if let Some(fade) = &self.route_fade {
            let policy = Transition::new(cx.theme().motion.duration_fast);
            let sample = fade.sample(1.0_f32, policy, window, cx);
            if !matches!(sample.status, MotionStatus::Delayed | MotionStatus::Running) {
                self.route_fade = None;
            }
            sample.value.clamp(0., 1.)
        } else {
            1.0
        };
        let page = match &self.page {
            Page::Dashboard(view) => view.clone().into_any_element(),
            Page::Workspace(view) => view.clone().into_any_element(),
        };
        let theme = cx.theme();
        let translucent = crate::views::design::translucent_active(cx);
        let root_bg = theme.background;
        let titlebar_bg = crate::views::design::titlebar_bg(cx);
        let hairline = crate::views::design::subtle_hairline(cx);
        v_flex()
            .key_context(ROOT_CONTEXT)
            // F2: ⌘/Ctrl-K, on every page.
            .on_action(cx.listener(|this, _: &OpenPalette, window, cx| {
                let workspace = match &this.page {
                    Page::Workspace(view) => Some(view.read(cx).state().clone()),
                    Page::Dashboard(_) => None,
                };
                open_palette(workspace, window, cx);
            }))
            .size_full()
            .when(!translucent, |this| this.bg(root_bg))
            .text_color(theme.foreground)
            .child(
                TitleBar::new()
                    .w_full()
                    .overflow_hidden()
                    .bg(titlebar_bg)
                    .border_color(hairline)
                    .child(
                        h_flex()
                            .flex_1()
                            .flex_basis(px(0.))
                            .min_w_0()
                            .overflow_hidden()
                            .items_center()
                            // Explicit 0px flex-basis (not flex_1()'s 0% + w(px(0.))):
                            // Taffy treats 0% as indefinite during MinContent sizing
                            // of the kit's bar and ignores w(px(0.)), so many pins
                            // would otherwise push the menu out of the window.
                            .child(
                                h_flex()
                                    .flex_1()
                                    .flex_basis(px(0.))
                                    .min_w_0()
                                    .overflow_hidden()
                                    .child(self.render_title(cx)),
                            )
                            .child(
                                h_flex()
                                    .flex_none()
                                    .pr_2()
                                    .gap_1()
                                    .items_center()
                                    .children(crate::views::mentions_chip(cx))
                                    .children(update_chip(cx))
                                    .child(crate::views::stop_titlebar_drag(
                                        "title-settings-container",
                                        self.render_menu(cx),
                                    )),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .when(page_opacity < 1.0, |this| this.opacity(page_opacity))
                    .child(page),
            )
    }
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
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, TestAppContext, size};
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::Arc;

    struct NoEngine;
    impl HttpEngine for NoEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(std::future::pending())
        }
    }

    #[gpui_kit::test]
    fn mentions_change_notifies_cyber_api_titlebar(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let store = MemoryStore::new();
        let alice = MentionAccount {
            id: AccountId::new("alice-id"),
            name: "alice".into(),
            display_name: "Alice".into(),
        };
        let bob = MentionAccount {
            id: AccountId::new("bob-id"),
            name: "bob".into(),
            display_name: "Bob".into(),
        };
        store.set_comment_actor(alice.clone()).expect("alice");
        let project = pollster::block_on(store.storage().collections().create(NewCollection {
            name: "Titlebar".into(),
            ..Default::default()
        }))
        .expect("project");
        let api = pollster::block_on(
            store
                .storage()
                .tree()
                .create_api(project.id.clone(), None, "Get".into()),
        )
        .expect("api")
        .item;
        store
            .set_mentionable_accounts(project.id.clone(), vec![alice, bob.clone()])
            .expect("members");
        pollster::block_on(store.comments().add_comment(NewComment {
            collection: project.id,
            api: api.id,
            body: "Ping @bob".into(),
        }))
        .expect("comment");
        store.set_comment_actor(bob.clone()).expect("bob");

        let extras = Extras {
            comments: Some(store.comments()),
            sign_out: Some(Arc::new(|| Box::pin(async {}))),
            ..Default::default()
        };
        cx.update(|cx| {
            AppStore::for_test_with(store.storage(), Arc::new(NoEngine), extras, cx);
        });

        let mut root_entity: Option<Entity<CyberApi>> = None;
        let handle: AnyWindowHandle = cx
            .open_window(size(px(900.), px(600.)), |window, cx| {
                let app = cx.new(|cx| CyberApi::new(window, cx));
                root_entity = Some(app.clone());
                Root::new(app, window, cx)
            })
            .into();
        let app_view = root_entity.expect("root");
        cx.run_until_parked();

        let notified = Rc::new(Cell::new(false));
        let flag = notified.clone();
        cx.update(|cx| {
            cx.observe(&app_view, move |_, cx| {
                flag.set(true);
                let _ = cx;
            })
            .detach();
            AppStore::global(cx).state().clone().update(cx, |app, cx| {
                app.set_me(
                    Some(Me {
                        account: cyberapi_core::directory::AccountInfo {
                            id: bob.id,
                            name: bob.name,
                            display_name: bob.display_name,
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
        assert!(notified.get(), "CyberApi must observe mentions refresh");

        notified.set(false);
        cx.update(|cx| {
            AppStore::global(cx)
                .mentions()
                .clone()
                .update(cx, |mentions, cx| mentions.mark_all_read(cx));
        });
        cx.run_until_parked();
        assert!(notified.get(), "CyberApi must observe mentions mark_all_read");
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
        })
        .expect("frame");
    }
}
