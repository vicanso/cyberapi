//! Requests and Window section state initialization, commit helpers, and row
//! rendering for [`SettingsView`].

use super::{COMMIT_DELAY, Choices, SettingsView, certificates, host_mappings, setting_row};
use crate::states::AppStore;
use crate::this_build;
use crate::views::design;
use cyberapi_core::prefs::{AppPrefs, HttpVersion, SendPrefs, Timeouts, WindowPrefs};
use cyberapi_core::proxy::{ProxyMode, ProxyPrefs};
use cyberapi_core::redirect::MAX_REDIRECTS;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::select::Select;
use gpui_kit::component::switch::Switch;
use gpui_kit::{AnyElement, App, AppContext as _, Context, Entity, Subscription, Window, px, size};
use rust_i18n::t;

/// F14.10, in the list's order.
const HTTP_VERSIONS: [HttpVersion; 3] = [HttpVersion::Auto, HttpVersion::Http1, HttpVersion::Http2];

/// Which number a field holds, and so what leaving it saves.
#[derive(Clone, Copy)]
pub(super) enum Number {
    Timeout,
    WindowSize,
}

/// A proxy mode's name, as the list offers it.
fn proxy_mode_label(mode: ProxyMode) -> String {
    match mode {
        ProxyMode::Environment if this_build::system_proxy() => t!("settings.proxy_auto"),
        ProxyMode::Environment => t!("settings.proxy_environment"),
        ProxyMode::Manual => t!("settings.proxy_manual"),
        ProxyMode::Off => t!("settings.proxy_off"),
    }
    .to_string()
}

/// The proxy settings changed by `change`, read by the next request.
fn set_proxy(cx: &mut App, change: impl FnOnce(&mut ProxyPrefs)) {
    let app = AppStore::global(cx).state().clone();
    let mut sending = app.read(cx).prefs().sending.clone();
    change(&mut sending.proxy);
    app.update(cx, |app, cx| app.set_sending(sending, cx));
}

/// F14.8, F14.9: what a switch changes in how requests go out.
fn set_sending(change: fn(&mut SendPrefs, bool)) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
    move |checked, _, cx| {
        let app = AppStore::global(cx).state().clone();
        let mut sending = app.read(cx).prefs().sending.clone();
        change(&mut sending, *checked);
        app.update(cx, |app, cx| app.set_sending(sending, cx));
    }
}

pub(super) struct RequestsInit {
    pub http_version: Choices,
    pub proxy_mode: Choices,
    pub proxy_url: Entity<InputState>,
    pub proxy_bypass: Entity<InputState>,
    pub host_mappings: Entity<host_mappings::HostMappingsEditor>,
    pub connect: Entity<InputState>,
    pub write: Entity<InputState>,
    pub read: Entity<InputState>,
    pub width: Entity<InputState>,
    pub height: Entity<InputState>,
}

fn proxy_text(
    value: &str,
    placeholder: String,
    set: fn(&mut ProxyPrefs, String),
    window: &mut Window,
    cx: &mut Context<SettingsView>,
    subscriptions: &mut Vec<Subscription>,
) -> Entity<InputState> {
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder)
            .default_value(value.to_string())
    });
    subscriptions.push(cx.subscribe(&input, move |_, input, event: &InputEvent, cx| {
        if let InputEvent::Change = event {
            let text = input.read(cx).value().to_string();
            set_proxy(cx, |proxy| set(proxy, text));
        }
    }));
    input
}

fn number_field(
    value: u32,
    default: u32,
    kind: Number,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
    subscriptions: &mut Vec<Subscription>,
) -> Entity<InputState> {
    // Empty is the default, which the field shows greyed.
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(default.to_string())
            .default_value(if value == 0 { String::new() } else { value.to_string() })
    });
    subscriptions.push(
        cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, window, cx| {
            match event {
                InputEvent::Blur | InputEvent::PressEnter { .. } => commit(this, kind, window, cx),
                // Typing counts once it pauses: a field left by a
                // click on nothing focusable is never blurred.
                InputEvent::Change => {
                    this.pending = Some(cx.spawn_in(window, async move |this, cx| {
                        cx.background_executor().timer(COMMIT_DELAY).await;
                        let _ = this.update_in(cx, |this, window, cx| commit(this, kind, window, cx));
                    }));
                }
                _ => {}
            }
        }),
    );
    input
}

fn init_host_mappings(
    prefs: &AppPrefs,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
    subscriptions: &mut Vec<Subscription>,
) -> Entity<host_mappings::HostMappingsEditor> {
    let host_mappings = cx.new(|cx| {
        host_mappings::HostMappingsEditor::new("settings-hm", &prefs.sending.host_mappings, true, false, window, cx)
    });
    subscriptions.push(
        cx.subscribe(&host_mappings, |_, editor, _: &host_mappings::HostMappingsEvent, cx| {
            if let Ok(mappings) = editor.read(cx).validate_and_collect(cx) {
                let app = AppStore::global(cx).state().clone();
                let mut sending = app.read(cx).prefs().sending.clone();
                if sending.host_mappings != mappings {
                    sending.host_mappings = mappings;
                    app.update(cx, |app, cx| app.set_sending(sending, cx));
                }
            }
        }),
    );
    host_mappings
}

pub(super) fn init(
    prefs: &AppPrefs,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
    subscriptions: &mut Vec<Subscription>,
) -> RequestsInit {
    let http_version = SettingsView::choices(
        vec![
            t!("settings.http_auto").to_string(),
            t!("settings.http_1").to_string(),
            t!("settings.http_2").to_string(),
        ],
        HTTP_VERSIONS
            .iter()
            .position(|version| *version == prefs.sending.http_version)
            .unwrap_or(0),
        |index, cx| {
            let app = AppStore::global(cx).state().clone();
            let sending = SendPrefs {
                http_version: HTTP_VERSIONS[index],
                ..app.read(cx).prefs().sending.clone()
            };
            app.update(cx, |app, cx| app.set_sending(sending, cx));
        },
        window,
        cx,
        subscriptions,
    );

    // #60.
    let proxy_mode = SettingsView::choices(
        ProxyMode::ALL.iter().map(|mode| proxy_mode_label(*mode)).collect(),
        ProxyMode::ALL
            .iter()
            .position(|mode| *mode == prefs.sending.proxy.mode)
            .unwrap_or(0),
        |index, cx| {
            set_proxy(cx, |proxy| proxy.mode = ProxyMode::ALL[index]);
        },
        window,
        cx,
        subscriptions,
    );
    let proxy_url = proxy_text(
        &prefs.sending.proxy.url,
        "http://127.0.0.1:8080".to_string(),
        |proxy, text| proxy.url = text,
        window,
        cx,
        subscriptions,
    );
    let proxy_bypass = proxy_text(
        &prefs.sending.proxy.bypass,
        "internal.example.com, 10.0.0.5".to_string(),
        |proxy, text| proxy.bypass = text,
        window,
        cx,
        subscriptions,
    );
    let connect = number_field(
        prefs.timeouts.connect,
        Timeouts::DEFAULT_CONNECT,
        Number::Timeout,
        window,
        cx,
        subscriptions,
    );
    let write = number_field(
        prefs.timeouts.write,
        Timeouts::DEFAULT_WRITE,
        Number::Timeout,
        window,
        cx,
        subscriptions,
    );
    let read = number_field(
        prefs.timeouts.read,
        Timeouts::DEFAULT_READ,
        Number::Timeout,
        window,
        cx,
        subscriptions,
    );
    let width = number_field(
        prefs.window.width,
        WindowPrefs::DEFAULT_WIDTH,
        Number::WindowSize,
        window,
        cx,
        subscriptions,
    );
    let height = number_field(
        prefs.window.height,
        WindowPrefs::DEFAULT_HEIGHT,
        Number::WindowSize,
        window,
        cx,
        subscriptions,
    );
    let host_mappings = init_host_mappings(prefs, window, cx, subscriptions);
    RequestsInit {
        http_version,
        proxy_mode,
        proxy_url,
        proxy_bypass,
        host_mappings,
        connect,
        write,
        read,
        width,
        height,
    }
}

fn commit(view: &mut SettingsView, kind: Number, window: &mut Window, cx: &mut Context<SettingsView>) {
    view.pending = None;
    match kind {
        Number::Timeout => save_timeouts(view, window, cx),
        Number::WindowSize => save_size(view, window, cx),
    }
}

/// A field's number: empty is `0`; `None` when it is not one.
fn number(input: &Entity<InputState>, cx: &App) -> Option<u32> {
    let text = input.read(cx).value().trim().to_string();
    if text.is_empty() { Some(0) } else { text.parse().ok() }
}

/// F14.3.
fn save_timeouts(view: &SettingsView, window: &mut Window, cx: &mut Context<SettingsView>) {
    let read = |input| number(input, cx);
    let (Some(connect), Some(write), Some(read)) = (read(&view.connect), read(&view.write), read(&view.read)) else {
        window.push_notification(Notification::warning(t!("settings.not_a_number").to_string()), cx);
        return;
    };
    let app = AppStore::global(cx).state().clone();
    app.update(cx, |app, cx| app.set_timeouts(Timeouts { connect, write, read }, cx));
}

/// F14.2: a size of its own, applied to the main window now; at least
/// 900 × 600.
fn save_size(view: &SettingsView, window: &mut Window, cx: &mut Context<SettingsView>) {
    let (Some(width), Some(height)) = (number(&view.width, cx), number(&view.height, cx)) else {
        window.push_notification(Notification::warning(t!("settings.not_a_number").to_string()), cx);
        return;
    };
    let app = AppStore::global(cx).state().clone();
    let mut prefs = app.read(cx).prefs().window;
    prefs.width = if width == 0 {
        0
    } else {
        width.max(WindowPrefs::MIN_WIDTH)
    };
    prefs.height = if height == 0 {
        0
    } else {
        height.max(WindowPrefs::MIN_HEIGHT)
    };
    app.update(cx, |app, cx| app.set_window(prefs, cx));
    apply_window(view, prefs, cx);
}

fn set_maximized(view: &SettingsView, maximized: bool, cx: &mut Context<SettingsView>) {
    let app = AppStore::global(cx).state().clone();
    let prefs = WindowPrefs {
        maximized,
        ..app.read(cx).prefs().window
    };
    app.update(cx, |app, cx| app.set_window(prefs, cx));
    apply_window(view, prefs, cx);
}

/// Puts the main window at the size the settings name, when they name
/// one.
fn apply_window(view: &SettingsView, prefs: WindowPrefs, cx: &mut App) {
    let Some(main) = view.main else {
        return;
    };
    let _ = main.update(cx, |_, window, _| {
        if prefs.maximized {
            if !window.is_maximized() {
                window.zoom_window();
            }
        } else if prefs.width > 0 && prefs.height > 0 {
            if window.is_maximized() {
                window.zoom_window();
            }
            window.resize(size(px(prefs.width as f32), px(prefs.height as f32)));
        }
    });
}

/// #60: the proxy, on the desktop; its address and list when they are
/// the settings' own.
fn proxy_rows(view: &SettingsView, proxy: &ProxyPrefs, cx: &mut Context<SettingsView>) -> Vec<AnyElement> {
    if !this_build::proxies() {
        return Vec::new();
    }
    let mut rows = vec![setting_row(
        t!("settings.proxy").to_string(),
        Some(t!("settings.proxy_desc").to_string()),
        design::form_select(Select::new(&view.proxy_mode)),
        cx,
    )];
    if proxy.mode == ProxyMode::Environment && this_build::system_proxy() {
        rows.push(setting_row(
            t!("settings.proxy_system").to_string(),
            Some(t!("settings.proxy_system_desc").to_string()),
            Switch::new("settings-proxy-system")
                .checked(proxy.system)
                .on_click(|checked, _, cx| {
                    let on = *checked;
                    set_proxy(cx, |proxy| proxy.system = on);
                }),
            cx,
        ));
    }
    if proxy.mode == ProxyMode::Manual {
        rows.push(setting_row(
            t!("settings.proxy_url").to_string(),
            Some(t!("settings.proxy_url_desc").to_string()),
            design::form_input(Input::new(&view.proxy_url)),
            cx,
        ));
        rows.push(setting_row(
            t!("settings.proxy_bypass").to_string(),
            Some(t!("settings.proxy_bypass_desc").to_string()),
            design::form_input(Input::new(&view.proxy_bypass)),
            cx,
        ));
    }
    rows
}

pub(super) fn render_requests(
    view: &SettingsView,
    prefs: &AppPrefs,
    cx: &mut Context<SettingsView>,
) -> Vec<AnyElement> {
    vec![
        setting_row(
            t!("settings.http_version").to_string(),
            Some(t!("settings.http_version_desc").to_string()),
            design::form_select(Select::new(&view.http_version)),
            cx,
        ),
        setting_row(
            t!("settings.timeout_connect").to_string(),
            Some(t!("settings.timeout_connect_desc", default = Timeouts::DEFAULT_CONNECT).to_string()),
            design::form_input(Input::new(&view.connect)),
            cx,
        ),
        setting_row(
            t!("settings.timeout_write").to_string(),
            Some(t!("settings.timeout_write_desc", default = Timeouts::DEFAULT_WRITE).to_string()),
            design::form_input(Input::new(&view.write)),
            cx,
        ),
        setting_row(
            t!("settings.timeout_read").to_string(),
            Some(t!("settings.timeout_read_desc", default = Timeouts::DEFAULT_READ).to_string()),
            design::form_input(Input::new(&view.read)),
            cx,
        ),
        setting_row(
            t!("settings.follow_redirects").to_string(),
            Some(t!("settings.follow_redirects_desc", count = MAX_REDIRECTS).to_string()),
            Switch::new("settings-redirects")
                .checked(prefs.sending.follow_redirects)
                .on_click(set_sending(|sending, on| sending.follow_redirects = on)),
            cx,
        ),
        setting_row(
            t!("settings.verify_certs").to_string(),
            Some(t!("settings.verify_certs_desc").to_string()),
            Switch::new("settings-certs")
                .checked(!prefs.sending.accept_invalid_certs)
                .on_click(set_sending(|sending, on| sending.accept_invalid_certs = !on)),
            cx,
        ),
    ]
    .into_iter()
    .chain(proxy_rows(view, &prefs.sending.proxy, cx))
    // C5: certificates are files, which a page reads none of.
    .chain(match this_build::reads_files() {
        true => certificates::rows(&prefs.sending.certificates, cx),
        false => Vec::new(),
    })
    .chain(host_mappings::settings_rows(view, cx))
    .collect()
}

pub(super) fn render_window(view: &SettingsView, prefs: &AppPrefs, cx: &mut Context<SettingsView>) -> Vec<AnyElement> {
    vec![
        setting_row(
            t!("settings.maximized").to_string(),
            Some(t!("settings.maximized_desc").to_string()),
            Switch::new("settings-maximized")
                .checked(prefs.window.maximized)
                .on_click(cx.listener(|this, checked: &bool, _, cx| set_maximized(this, *checked, cx))),
            cx,
        ),
        setting_row(
            t!("settings.width").to_string(),
            Some(t!("settings.width_desc", min = WindowPrefs::MIN_WIDTH).to_string()),
            design::form_input(Input::new(&view.width)),
            cx,
        ),
        setting_row(
            t!("settings.height").to_string(),
            Some(t!("settings.height_desc", min = WindowPrefs::MIN_HEIGHT).to_string()),
            design::form_input(Input::new(&view.height)),
            cx,
        ),
    ]
}
