//! CyberAPI, as a library.
//!
//! The desktop binary next to this file only calls [`run`]. The split exists
//! so the views can be compiled into the browser build as well: `cyberapi-web`
//! sets up the page's platform and its stores itself and enters through
//! [`launch`], which is everything both builds share.

// The app's strings. The current locale is rust-i18n's, shared with
// gpui-component, and set by `i18n::apply`.
rust_i18n::i18n!("locales", fallback = "en");

#[cfg(not(any(feature = "gpui-pre", feature = "gpui-fast")))]
compile_error!("enable either `gpui-pre` (default) or `gpui-fast`");

#[cfg(all(feature = "gpui-fast", target_family = "wasm"))]
compile_error!("`gpui-fast` is a desktop build: cyberapi-web names the default engine's web platform");

mod ai_local;
#[cfg(not(target_family = "wasm"))]
mod assets;
mod build_variant;
pub(crate) use build_variant::BuildVariant;
mod drafts_local;
mod i18n;
mod json_view_local;
mod local_items;
#[cfg(not(target_family = "wasm"))]
mod master_key;
mod mcp_local;
#[cfg(not(target_family = "wasm"))]
mod op_cli;
mod pacing;
#[cfg(not(target_family = "wasm"))]
mod paths;
mod pins_local;
mod root;
mod server_local;
#[cfg(not(target_family = "wasm"))]
mod shell_env;
pub mod states;
#[cfg(not(target_family = "wasm"))]
mod syntax;
mod this_build;
#[cfg(not(target_family = "wasm"))]
mod update_install;
mod views;
#[cfg(not(target_family = "wasm"))]
#[doc(hidden)]
pub use views::WorkspaceView;

/// The browser page's `visibilitychange`, handed in by `cyberapi-web`. A
/// page that is hidden may be closed next: its drafts are written now
/// (PERF-13).
pub fn set_page_visible(visible: bool) {
    pacing::set_page_visible(visible);
    if !visible {
        states::keep_due_drafts();
    }
}

/// Records the browser's `prefers-reduced-motion` state and re-applies the
/// current application motion policy immediately.
pub fn set_system_reduce_motion(reduced: bool, cx: &mut App) {
    this_build::set_web_system_reduce_motion(reduced);
    if let Some(store) = cx.try_global::<AppStore>() {
        let motion = store.state().read(cx).prefs().motion;
        views::design::apply_motion_preference(motion, cx);
        cx.refresh_windows();
    }
}

/// Applies a browser `popstate` / `hashchange` location hash to the running app.
pub fn apply_location_hash(hash: &str, cx: &mut App) {
    use gpui_kit::component::WindowExt as _;

    if !this_build::accept_external_hash(hash) {
        return;
    }
    let target = this_build::parse_browser_hash(hash);
    if matches!(target, this_build::BrowserHash::Other) {
        return;
    }
    for handle in cx.windows() {
        let _ = handle.update(cx, |_, window, cx| {
            if views::has_active_side_drawer(window, cx) {
                views::close_side_drawer(window, cx);
            }
            if window.has_active_dialog(cx) {
                window.close_all_dialogs(cx);
            }
        });
    }
    if let Some(store) = cx.try_global::<AppStore>() {
        let state = store.state().clone();
        state.update(cx, |state, cx| state.open_browser_hash(target, cx));
    }
}

use crate::root::CyberApi;
use crate::states::AppStore;
use crate::views::StartupError;
use cyberapi_core::prefs::{AppPrefs, MonitorPlacement, WindowPrefs, opening_monitor};
use cyberapi_http::HttpEngine;
use cyberapi_store::{
    BackupStore, CommentStore, DirectoryStore, MonitorStore, ReviewStore, ServerCopyStore, Storage, VersionStore,
};
use gpui_kit::component::TitleBar;
use gpui_kit::{
    App, AppContext as _, Bounds, DisplayId, Entity, Pixels, Render, Size, Window, WindowBounds, WindowOptions, point,
    px, size,
};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tracing::error;

pub const APP_NAME: &str = "Cyber API";
/// The release's version, or a nightly's own (`cyberapi_core::version`).
pub const VERSION: &str = cyberapi_core::version::VERSION;

/// The identifier the original Tauri build used; Linux groups windows by it.
const APP_ID: &str = "com.bigtree.cyberapi";

gpui_kit::actions!(
    cyberapi,
    [
        OpenAbout,
        OpenSettings,
        Quit,
        Hide,
        HideOthers,
        ShowAll,
        Minimize,
        Zoom,
        ToggleFullScreen,
        CloseWindow
    ]
);

/// The desktop's tokio runtime, the one requests go out on: a mock server
/// (G2) listens on it too.
#[cfg(not(target_family = "wasm"))]
pub(crate) struct Runtime(pub(crate) tokio::runtime::Handle);

#[cfg(not(target_family = "wasm"))]
impl gpui_kit::Global for Runtime {}

/// What only one of the builds has; the other leaves it `None`.
#[derive(Clone, Default)]
pub struct Extras {
    /// The desktop's backups (M13).
    pub backups: Option<Arc<dyn BackupStore>>,
    /// The desktop's copies of server projects (`docs/server-sync.md` §6).
    pub copies: Option<Arc<dyn ServerCopyStore>>,
    /// The browser's accounts and teams (`docs/architecture.md` §9.4).
    pub directory: Option<Arc<dyn DirectoryStore>>,
    /// G4: the browser's projects' versions, on the bridge.
    pub versions: Option<Arc<dyn VersionStore>>,
    /// G7: server-only scheduled monitors and notification channels.
    pub monitors: Option<Arc<dyn MonitorStore>>,
    /// #11: server-only per-API comments and `@username` mentions.
    pub comments: Option<Arc<dyn CommentStore>>,
    /// Step 8: server-only lightweight change reviews.
    pub reviews: Option<Arc<dyn ReviewStore>>,
    /// H3: the browser's transport to the bridge for `/v1/ai` and `/v1/ai/stream`.
    pub ai_transport: Option<Arc<dyn cyberapi_store_bridge::Transport>>,
    /// Ends the browser's login; the page then asks for one again.
    pub sign_out: Option<SignOut>,
}

/// Ending a login: the work, as a future to run.
pub type SignOut = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// Everything the desktop `main` does.
#[cfg(not(target_family = "wasm"))]
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    // Kept to the end: what is queued for the log file is written out then.
    let _log = init_logger();
    tracing::info!(
        version = %cyberapi_core::version::describe(),
        renderer = BuildVariant::current().renderer(),
        "cyberapi launch"
    );
    // Before the platform starts: the first window needs the settings.
    let opened = open_desktop_storage();
    // Requests go out on a runtime of their own, alive as long as the app.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(
            std::thread::available_parallelism()
                .map(|n| n.get().clamp(2, 8))
                .unwrap_or(4),
        )
        .thread_name("cyberapi-http")
        .enable_all()
        .build()?;
    // The reader's proxy, or the environment's (#60); the reader's client
    // certificates and authorities (C5); desktop oversized response spill dir.
    let mut engine = cyberapi_http::NativeEngine::new(runtime.handle().clone(), cyberapi_http::TargetPolicy::Anywhere)
        .with_proxies()
        .with_certificates()
        .with_host_mappings();
    if let Some(dir) = paths::spills_dir() {
        cyberapi_http::clean_stale_spills(&dir);
        engine = engine.with_spill_dir(dir);
    }
    let engine: Arc<dyn HttpEngine> = Arc::new(engine);
    // A diagnosis switch: the app without AccessKit. On a Mac with a Touch
    // Bar, closing a second window crashed: AccessKit's adapter, dropped with
    // the window, sets its view's class back, under the Touch Bar's KVO
    // observers of the same view. Set, it tells whether that is the clash.
    let app = if std::env::var_os("CYBERAPI_NO_ACCESSIBILITY").is_some() {
        gpui_kit::Application::new_inaccessible(gpui_kit::platform::current_platform(false))
    } else {
        gpui_kit::application()
    };
    let handle = runtime.handle().clone();
    app.with_assets(assets::Assets).run(move |cx| {
        // Must come before anything that uses a component.
        gpui_kit::init(cx);
        cx.set_global(Runtime(handle));
        syntax::register_languages();
        match opened {
            Ok((storage, store, prefs)) => {
                let extras = Extras {
                    backups: Some(store.clone()),
                    copies: Some(store),
                    ..Default::default()
                };
                launch(cx, storage, engine, prefs, extras)
            }
            Err(message) => launch_failed(cx, message),
        }
    });
    drop(runtime);
    Ok(())
}

/// Logs go to the terminal, when there is one, and to a file a day in the
/// data directory's `logs` (`paths::LOG_PREFIX` and the day), the last
/// `paths::LOG_DAYS` kept: an app opened from the Dock or a file manager
/// has no terminal, and a reader sends the files when something goes
/// wrong. A panic is logged too, with where it happened. `RUST_LOG` picks
/// the level; `info` without it. The guard writes out what is still
/// queued when it goes: `run` keeps it to the end.
#[cfg(not(target_family = "wasm"))]
fn init_logger() -> Option<tracing_appender::non_blocking::WorkerGuard> {
    use tracing_subscriber::prelude::*;
    use tracing_subscriber::{EnvFilter, fmt};

    let filter = || EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let file = paths::logs_dir().map(|dir| {
        std::fs::create_dir_all(&dir)
            .map_err(|error| format!("{}: {error}", dir.display()))
            .and_then(|()| {
                tracing_appender::rolling::Builder::new()
                    .rotation(tracing_appender::rolling::Rotation::DAILY)
                    .filename_prefix(paths::LOG_PREFIX)
                    .max_log_files(paths::LOG_DAYS)
                    .build(&dir)
                    .map_err(|error| format!("{}: {error}", dir.display()))
            })
    });
    let (file, guard, failed) = match file {
        Some(Ok(appender)) => {
            let (writer, guard) = tracing_appender::non_blocking(appender);
            let layer = fmt::layer().with_ansi(false).with_writer(writer).with_filter(filter());
            (Some(layer), Some(guard), None)
        }
        Some(Err(why)) => (None, None, Some(why)),
        None => (None, None, None),
    };
    tracing_subscriber::registry()
        .with(fmt::layer().with_filter(filter()))
        .with(file)
        .init();
    if let Some(why) = failed {
        tracing::warn!(%why, "the log files cannot be written: the terminal alone gets them");
    }
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        tracing::error!(%info, %backtrace, "panicked");
        report(info);
    }));
    guard
}

/// The data directory's database, with the Tauri app's data copied in on the
/// first launch (D2): as the stores, as itself — for backups (M13) and the
/// copies of server projects — and the reader's settings.
#[cfg(not(target_family = "wasm"))]
fn open_desktop_storage() -> Result<(Storage, Arc<cyberapi_store_turso::TursoStore>, AppPrefs), String> {
    use cyberapi_store_turso::{TursoStore, copy_legacy_data};
    use tracing::{info, warn};

    let dir = paths::data_dir().ok_or("this system names no data directory")?;
    let database = dir.join(paths::DATABASE_FILE);
    if let Some(legacy) = paths::legacy_dir() {
        match copy_legacy_data(&legacy, &database) {
            Ok(copied) if copied.database => info!(from = %legacy.display(), "copied the Tauri app's data"),
            Ok(_) => {}
            // Starting empty beats not starting: the old data stays where it
            // is, and the next launch tries again.
            Err(e) => warn!(error = %e, from = %legacy.display(), "the Tauri app's data could not be copied"),
        }
    }
    info!(database = %database.display(), "opening the store");
    let store = pollster::block_on(TursoStore::open_with_cipher(
        &database,
        Arc::new(master_key::MasterKeyCipher),
    ))
    .map_err(|e| format!("{}: {}", database.display(), i18n::store_error(&e)))?;
    let storage = store.storage();
    import_legacy_cookies(&storage, &dir);
    let prefs = pollster::block_on(storage.prefs().app()).unwrap_or_else(|e| {
        warn!(error = %e, "the settings could not be read; using the defaults");
        AppPrefs::default()
    });
    Ok((storage, Arc::new(store), prefs))
}

/// D4: the Tauri app's cookie jar, copied beside the database as
/// `legacy-cookies.json`, goes into the store once; the file is renamed so
/// the next launch leaves it be. A jar that cannot be read stays for a later
/// launch to try again.
#[cfg(not(target_family = "wasm"))]
fn import_legacy_cookies(storage: &Storage, dir: &std::path::Path) {
    use tracing::{info, warn};

    let file = dir.join("legacy-cookies.json");
    let Ok(text) = std::fs::read_to_string(&file) else {
        return;
    };
    let cookies = cyberapi_core::cookie::parse_legacy_jar(&text);
    let count = cookies.len();
    match pollster::block_on(
        storage
            .cookies()
            .put(cyberapi_core::cookie::CookieScope::Shared, cookies),
    ) {
        Ok(()) => {
            info!(count, "imported the Tauri app's cookies");
            if let Err(e) = std::fs::rename(&file, dir.join("legacy-cookies.imported.json")) {
                warn!(error = %e, "the imported cookie jar could not be renamed");
            }
        }
        Err(e) => warn!(error = %e, "the Tauri app's cookies could not be imported"),
    }
}

/// Opens the main window on `storage`, sending with `engine`, with what
/// only this build has in `extras`. Both builds call this once the platform
/// is up and `gpui_kit::init` has run: the desktop from [`run`], the browser
/// from `cyberapi-web`.
pub fn launch(cx: &mut App, storage: Storage, engine: Arc<dyn HttpEngine>, prefs: AppPrefs, extras: Extras) {
    i18n::apply(prefs.language.as_deref());
    this_build::add_fonts(cx);
    AppStore::init(storage, engine, prefs, extras, cx);
    // A Mac page's Cmd keys first: both sets work, and the shortcuts shown
    // are the last bound. The kit writes Cmd in a page as "Win", so a hint
    // reads Ctrl+F, which works there too, rather than a wrong Win+F.
    if this_build::mac_page() {
        views::bind_mac_page_keys(cx);
        views::bind_dashboard_mac_page_keys(cx);
        views::bind_palette_mac_page_keys(cx);
    }
    views::bind_workspace_keys(cx);
    views::bind_dashboard_keys(cx);
    views::bind_palette_keys(cx);
    views::register_shell_plugin(cx);
    watch_mac_menu_language(cx);
    open_main_window(cx, |window, cx| cx.new(|cx| CyberApi::new(window, cx)));
}

#[cfg(target_os = "macos")]
fn watch_mac_menu_language(cx: &mut App) {
    let app_state = AppStore::global(cx).state().clone();
    let mut last_language = app_state.read(cx).prefs().language.clone();
    cx.observe(&app_state, move |state, cx| {
        let language = state.read(cx).prefs().language.clone();
        if language != last_language {
            last_language = language.clone();
            i18n::apply(language.as_deref());
            install_mac_menus(cx);
        }
    })
    .detach();
}

#[cfg(not(target_os = "macos"))]
fn watch_mac_menu_language(_: &mut App) {}

/// A window that says why the data could not be opened, in place of the app.
pub fn launch_failed(cx: &mut App, message: String) {
    i18n::apply(None);
    open_main_window(cx, move |window, cx| {
        // No settings to read: the system's light or dark, as their default.
        gpui_kit::component::Theme::sync_system_appearance(Some(window), cx);
        cx.new(|_| StartupError::new(message))
    });
}

fn open_main_window<V: Render>(cx: &mut App, build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static) {
    #[cfg(target_os = "macos")]
    install_mac_menus(cx);
    // Closing the window hides the app on macOS (F1.4); elsewhere the last
    // window closing is the app quitting. The settings window alone is not
    // the app, nor a tab's own (F7).
    #[cfg(not(any(target_os = "macos", target_family = "wasm")))]
    cx.on_window_closed(|cx, _| {
        if cx
            .windows()
            .into_iter()
            .all(|window| views::is_settings_window(window, cx) || views::is_apart_window(window, cx))
        {
            cx.quit();
        }
    })
    .detach();

    cx.activate(true);
    let opened = gpui_kit::open_window(main_window_options(cx), cx, move |window, cx| {
        #[cfg(target_os = "macos")]
        {
            window.on_window_should_close(cx, |_window, cx| {
                cx.hide();
                false
            });
            // Created hidden (see `show`) and revealed once the first themed
            // frame has painted, so the default white backing never shows.
            window.on_next_frame(|window, _cx| window.activate_window());
        }
        build(window, cx)
    });
    cx.spawn(async move |_| {
        if let Err(e) = opened.await {
            error!(error = %e, "the main window could not be opened");
        }
    })
    .detach();
}

fn main_window_options(cx: &App) -> WindowOptions {
    // F1.3: the size the settings name, at least 720 × 600. A connected
    // monitor with a recorded position uses that instead (see
    // `remembered_bounds`).
    let window = cx
        .try_global::<AppStore>()
        .map(|store| store.state().read(cx).prefs().window)
        .unwrap_or_default();
    let (width, height) = if window.width > 0 && window.height > 0 {
        (
            window.width.max(WindowPrefs::MIN_WIDTH),
            window.height.max(WindowPrefs::MIN_HEIGHT),
        )
    } else {
        (WindowPrefs::DEFAULT_WIDTH, WindowPrefs::DEFAULT_HEIGHT)
    };
    let chosen = size(px(width as f32), px(height as f32));
    let (display_id, bounds, zoomed) =
        remembered_bounds(chosen, cx).unwrap_or_else(|| (None, Bounds::centered(None, chosen, cx), false));
    let window_bounds = if window.maximized || zoomed {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    };
    let mut titlebar = TitleBar::title_bar_options();
    // The title bar is drawn by the app, but the OS still lists the window
    // by this name (task switcher, window menu).
    titlebar.title = Some(APP_NAME.into());
    WindowOptions {
        window_bounds: Some(window_bounds),
        display_id,
        // F14.2: the smallest size the settings allow.
        window_min_size: Some(size(
            px(WindowPrefs::MIN_WIDTH as f32),
            px(WindowPrefs::MIN_HEIGHT as f32),
        )),
        titlebar: Some(titlebar),
        app_id: Some(APP_ID.to_string()),
        // Only macOS paints a hidden window. Windows drives frames with
        // WM_PAINT, which a hidden window never receives, and Wayland cannot
        // reliably reveal a window that was never mapped.
        show: cfg!(not(target_os = "macos")),
        window_background: views::design::window_background_appearance(cx),
        ..TitleBar::window_options()
    }
}

/// The monitor the window opens on, by the displays' stable ids: the one it
/// was on last while that is connected, else a connected one with a recorded
/// position, the default display first. A recorded position is kept inside
/// that monitor's visible area; without one the window is centered there at
/// `chosen`, the size the settings name. The last value: the window was
/// zoomed there when it left, so it opens zoomed, over that frame.
fn remembered_bounds(chosen: Size<Pixels>, cx: &App) -> Option<(Option<DisplayId>, Bounds<Pixels>, bool)> {
    let prefs = cx.try_global::<AppStore>()?.state().read(cx).prefs();
    let primary = cx.primary_display().map(|display| display.id());
    let mut displays: Vec<_> = cx
        .displays()
        .into_iter()
        .filter_map(|display| Some((display.uuid().ok()?.to_string(), display)))
        .collect();
    displays.sort_by_key(|(_, display)| Some(display.id()) != primary);
    let ids: Vec<&str> = displays.iter().map(|(id, _)| id.as_str()).collect();
    let (wanted, placement) = opening_monitor(&prefs.monitors, &prefs.last_monitor, &ids)?;
    let display = &displays.iter().find(|(id, _)| id == wanted)?.1;
    let zoomed = placement.is_some_and(|placement| placement.zoomed);
    let Some(placement) = placement.filter(|placement| placement.usable()) else {
        return Some((
            Some(display.id()),
            Bounds::centered(Some(display.id()), chosen, cx),
            zoomed,
        ));
    };
    let visible = display.visible_bounds();
    let whole = |value: Pixels| f32::from(value).round() as i32;
    let placement = placement.fitted(MonitorPlacement {
        x: whole(visible.origin.x),
        y: whole(visible.origin.y),
        width: whole(visible.size.width).max(0) as u32,
        height: whole(visible.size.height).max(0) as u32,
        zoomed: false,
    });
    Some((
        Some(display.id()),
        Bounds {
            origin: point(px(placement.x as f32), px(placement.y as f32)),
            size: size(px(placement.width as f32), px(placement.height as f32)),
        },
        zoomed,
    ))
}

#[cfg(target_os = "macos")]
struct MacMenusRegistered;

#[cfg(target_os = "macos")]
impl gpui_kit::Global for MacMenusRegistered {}

#[cfg(target_os = "macos")]
fn mac_menus() -> [gpui_kit::Menu; 3] {
    use gpui_kit::component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
    use gpui_kit::{Menu, MenuItem, OsAction};
    use rust_i18n::t;

    // The bundle's name (`[package.metadata.bundle]`), which macOS shows as
    // the application menu's title; its items say the same.
    const BUNDLE_NAME: &str = "CyberAPI";

    [
        Menu::new(BUNDLE_NAME).items([
            MenuItem::action(t!("menu.about", name = BUNDLE_NAME).to_string(), OpenAbout),
            MenuItem::separator(),
            MenuItem::action(t!("menu.settings_ellipsis").to_string(), OpenSettings),
            MenuItem::separator(),
            MenuItem::action(t!("menu.hide", name = BUNDLE_NAME).to_string(), Hide),
            MenuItem::action(t!("menu.hide_others").to_string(), HideOthers),
            MenuItem::action(t!("menu.show_all").to_string(), ShowAll),
            MenuItem::separator(),
            MenuItem::action(t!("menu.quit", name = BUNDLE_NAME).to_string(), Quit),
        ]),
        Menu::new(t!("menu.edit").to_string()).items([
            MenuItem::os_action(t!("menu.undo").to_string(), Undo, OsAction::Undo),
            MenuItem::os_action(t!("menu.redo").to_string(), Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action(t!("menu.cut").to_string(), Cut, OsAction::Cut),
            MenuItem::os_action(t!("menu.copy").to_string(), Copy, OsAction::Copy),
            MenuItem::os_action(t!("menu.paste").to_string(), Paste, OsAction::Paste),
            MenuItem::os_action(t!("menu.select_all").to_string(), SelectAll, OsAction::SelectAll),
        ]),
        // GPUI's macOS platform layer literally checks `menu_config.name == "Window"`
        // to register `NSApplication setWindowsMenu:`. Keep the menu title `"Window"`.
        Menu::new("Window").items([
            MenuItem::action(t!("menu.minimize").to_string(), Minimize),
            MenuItem::action(t!("menu.zoom").to_string(), Zoom),
            MenuItem::action(t!("menu.enter_full_screen").to_string(), ToggleFullScreen),
            MenuItem::separator(),
            MenuItem::action(t!("menu.close_window").to_string(), CloseWindow),
        ]),
    ]
}

/// The menu bar. Closing the window only hides the app on macOS, so the
/// application menu is where Quit lives; Edit's items act on the focused
/// field, Window's on the main window.
#[cfg(target_os = "macos")]
fn install_mac_menus(cx: &mut App) {
    use gpui_kit::KeyBinding;

    // After the dispatch: a menu's action comes while the window is being
    // updated, when it cannot be updated again (#44: Zoom and Minimize did
    // nothing).
    fn on_window(cx: &mut App, act: impl FnOnce(&mut Window, &mut App) + 'static) {
        if let Some(window) = cx.active_window() {
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, window, cx| act(window, cx));
            });
        }
    }

    if !cx.has_global::<MacMenusRegistered>() {
        cx.set_global(MacMenusRegistered);
        cx.on_action(|_: &OpenAbout, cx| on_window(cx, views::open_about_dialog));
        cx.on_action(|_: &OpenSettings, cx| on_window(cx, views::open_settings));
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_action(|_: &Hide, cx| cx.hide());
        cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
        cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
        cx.on_action(|_: &Minimize, cx| on_window(cx, |window, _| window.minimize_window()));
        cx.on_action(|_: &Zoom, cx| on_window(cx, |window, _| window.zoom_window()));
        cx.on_action(|_: &ToggleFullScreen, cx| on_window(cx, |window, _| window.toggle_fullscreen()));
        // As the close button does (F1.4).
        cx.on_action(|_: &CloseWindow, cx| cx.hide());
        cx.bind_keys([
            KeyBinding::new("cmd-,", OpenSettings, None),
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-h", Hide, None),
            KeyBinding::new("alt-cmd-h", HideOthers, None),
            KeyBinding::new("cmd-m", Minimize, None),
            KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
            KeyBinding::new("cmd-w", CloseWindow, None),
        ]);
    }
    cx.set_menus(mac_menus());
}

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_core::prefs::AppPrefs;
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::TestAppContext;
    use gpui_kit::base::Root;
    use gpui_kit::test::TestWindowExt as _;

    struct NoEngine;

    impl HttpEngine for NoEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(std::future::pending())
        }
    }

    fn reset_local_test_state() {
        crate::server_local::write(&crate::server_local::ServerFile::default());
        crate::mcp_local::write(&crate::mcp_local::McpFile::default());
        #[cfg(not(target_family = "wasm"))]
        crate::ai_local::clear_for_test();
    }

    /// Catches `#108`-class startup frame-freeze regressions on both GPUI and
    /// GPUI Fast across macOS, Linux, and Windows by exercising the full
    /// `launch` -> `Root` -> `CyberApi` -> `DashboardView` first-frame render.
    #[gpui_kit::test]
    async fn startup_launch_renders_first_frame_without_stalling(cx: &mut TestAppContext) {
        reset_local_test_state();
        let store = MemoryStore::new();
        store
            .storage()
            .collections()
            .create(NewCollection {
                name: "Smoke Project".into(),
                ..Default::default()
            })
            .await
            .expect("seed collection");

        cx.update(|cx| {
            gpui_kit::init(cx);
            launch(
                cx,
                store.storage(),
                Arc::new(NoEngine),
                AppPrefs::default(),
                Extras::default(),
            );
        });
        cx.run_until_parked();

        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "launch must open exactly one main window");
        let handle = windows[0];
        cx.update_window(handle, |_, window, cx| {
            assert!(
                window.root::<Root>().flatten().is_some(),
                "main window must be hosted by gpui_kit Root"
            );
            window.render_frame(cx);
            assert!(
                window.try_find("title-settings").is_some(),
                "first startup frame must render the root title-bar settings button"
            );
        })
        .expect("main window should remain open after first frame");

        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("title-settings").visible());
            assert!(window.find("dashboard-new").visible());
        })
        .expect("main window should remain open after startup tasks settle");
    }

    /// Verifies reopening the last project at startup transitions through
    /// `AppState::reopen_last_page` into `WorkspaceView` and renders frames
    /// cleanly without stalling.
    #[gpui_kit::test]
    async fn startup_reopen_workspace_renders_first_frame_without_stalling(cx: &mut TestAppContext) {
        reset_local_test_state();
        let store = MemoryStore::new();
        let storage = store.storage();
        let collection = storage
            .collections()
            .create(NewCollection {
                name: "Smoke Workspace".into(),
                ..Default::default()
            })
            .await
            .expect("seed workspace collection");
        storage
            .tree()
            .create_api(collection.id.clone(), None, "ping".into())
            .await
            .expect("seed workspace api");

        let prefs = AppPrefs {
            last_collection: Some(collection.id),
            ..Default::default()
        };
        cx.update(|cx| {
            gpui_kit::init(cx);
            launch(cx, storage, Arc::new(NoEngine), prefs, Extras::default());
        });
        cx.run_until_parked();

        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "launch must open exactly one main window");
        let handle = windows[0];
        cx.update_window(handle, |_, window, cx| {
            assert!(window.root::<Root>().flatten().is_some());
            window.render_frame(cx);
            assert!(window.find("title-settings").visible());
            assert!(window.find("title-back").visible());
        })
        .expect("workspace startup window should remain open after first frame");

        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("title-settings").visible());
            assert!(window.find("title-back").visible());
        })
        .expect("workspace startup window should remain open after parked load");
    }

    /// Verifies the startup-error fallback window renders cleanly when opening
    /// desktop storage fails.
    #[gpui_kit::test]
    async fn startup_error_window_renders_first_frame(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            launch_failed(cx, "simulated storage open failure".into());
        });
        cx.run_until_parked();

        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "launch_failed must open one fallback window");
        cx.update_window(windows[0], |_, window, cx| {
            assert!(window.root::<Root>().flatten().is_some());
            window.render_frame(cx);
            assert!(window.find("startup-copy").visible());
        })
        .expect("startup error window should remain open");
    }

    #[cfg(target_os = "macos")]
    #[gpui_kit::test]
    async fn mac_menus_localize_on_language_change_and_keep_window_title(cx: &mut TestAppContext) {
        struct RestoreLocale(&'static str);
        impl Drop for RestoreLocale {
            fn drop(&mut self) {
                rust_i18n::set_locale(self.0);
            }
        }
        let _restore = RestoreLocale("en");
        reset_local_test_state();
        let store = MemoryStore::new();
        let prefs = AppPrefs {
            language: Some("en".into()),
            ..Default::default()
        };
        cx.update(|cx| {
            gpui_kit::init(cx);
            launch(cx, store.storage(), Arc::new(NoEngine), prefs, Extras::default());
        });
        cx.run_until_parked();

        let menus = cx.update(|cx| cx.get_menus()).expect("menus installed");
        assert_eq!(menus.len(), 3);
        assert_eq!(menus[0].name, "CyberAPI");
        assert_eq!(menus[1].name, "Edit");
        assert_eq!(menus[2].name, "Window", "GPUI requires literal \"Window\"");
        let names = |menu: &gpui_kit::OwnedMenu| {
            menu.items
                .iter()
                .filter_map(|item| match item {
                    gpui_kit::OwnedMenuItem::Action { name, .. } => Some(name.to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert!(names(&menus[0]).contains(&"Settings…".to_string()));
        assert!(names(&menus[2]).contains(&"Minimize".to_string()));

        cx.update(|cx| {
            let app = AppStore::global(cx).state().clone();
            app.update(cx, |app, cx| app.set_language(Some("zh-CN".into()), cx));
        });
        cx.run_until_parked();

        let zh_menus = cx.update(|cx| cx.get_menus()).expect("menus refreshed");
        assert_eq!(zh_menus[0].name, "CyberAPI");
        assert_eq!(zh_menus[1].name, "编辑");
        assert_eq!(
            zh_menus[2].name, "Window",
            "GPUI still requires literal \"Window\" after localization"
        );
        assert!(names(&zh_menus[0]).contains(&"设置…".to_string()));
        assert!(names(&zh_menus[1]).contains(&"撤销".to_string()));
        assert!(names(&zh_menus[2]).contains(&"最小化".to_string()));
    }
}
