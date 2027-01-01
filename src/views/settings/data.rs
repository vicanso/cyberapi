//! Data, Updates, and About section initialization and row rendering for
//! [`SettingsView`].

use super::appearance::{SizeFieldConfig, size_description, size_field};
use super::{SettingsView, setting_row};
use crate::states::{AppStore, UpdatePhase};
use crate::this_build;
use crate::views::inline_confirm::inline_confirm;
use crate::views::update_dialog::open_update_dialog;
use cyberapi_core::prefs::{AppPrefs, SendPrefs};
use cyberapi_core::response::{DISPLAY_MIB, DISPLAY_SIZES, HISTORY_LIMIT, HISTORY_SIZES};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{InputState, NumberInput};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    Styled as _, Subscription, Window, div, rems,
};
use rust_i18n::t;
use std::ops::RangeInclusive;
use std::time::Duration;

/// The project's home: its releases (and the nightly), its issues.
const HOMEPAGE: &str = env!("CARGO_PKG_REPOSITORY");

/// What the Data section clears or resets, once confirmed (F15.3).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Clearing {
    History,
    Workspaces,
    Settings,
}

/// D4: the history sizes the settings offer, as the field takes them.
fn history_sizes() -> RangeInclusive<u32> {
    *HISTORY_SIZES.start() as u32..=*HISTORY_SIZES.end() as u32
}

/// How many MiB of a text body the settings offer.
fn display_sizes() -> RangeInclusive<u32> {
    DISPLAY_SIZES
}

pub(super) fn init_fields(
    prefs: &AppPrefs,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
    subscriptions: &mut Vec<Subscription>,
) -> (Entity<InputState>, Entity<InputState>) {
    // D4.
    let history_size = size_field(
        SizeFieldConfig {
            value: prefs.sending.history_size() as u32,
            sizes: history_sizes(),
            default: HISTORY_LIMIT as u32,
            current: |prefs: &AppPrefs| prefs.sending.history_size() as u32,
            store: |size, cx: &mut App| {
                let app = AppStore::global(cx).state().clone();
                let sending = SendPrefs {
                    history_size: size,
                    ..app.read(cx).prefs().sending.clone()
                };
                app.update(cx, |app, cx| app.set_sending(sending, cx));
            },
        },
        window,
        cx,
        subscriptions,
    );
    let display_mib = size_field(
        SizeFieldConfig {
            value: prefs.sending.display_mib(),
            sizes: display_sizes(),
            default: DISPLAY_MIB,
            current: |prefs: &AppPrefs| prefs.sending.display_mib(),
            store: |size, cx: &mut App| {
                let app = AppStore::global(cx).state().clone();
                let sending = SendPrefs {
                    display_mib: size,
                    ..app.read(cx).prefs().sending.clone()
                };
                app.update(cx, |app, cx| app.set_sending(sending, cx));
            },
        },
        window,
        cx,
        subscriptions,
    );
    (history_size, display_mib)
}

/// F15.3: where the data is, and what of the reader's own can be
/// cleared. Each asks first, under its row.
pub(super) fn render_data(view: &SettingsView, cx: &mut Context<SettingsView>) -> (Vec<AnyElement>, Option<usize>) {
    let mut rows = vec![setting_row(
        t!("settings.data").to_string(),
        Some(this_build::data_location()),
        div().children(this_build::shows_data().then(|| {
            Button::new("settings-show-data")
                .outline()
                .small()
                .label(t!("settings.show_data").to_string())
                .on_click(|_, _, cx| this_build::show_data(cx))
        })),
        cx,
    )];
    // The log files, for a reader to send when something goes wrong.
    if let Some(days) = this_build::log_days() {
        rows.push(setting_row(
            t!("settings.logs").to_string(),
            Some(t!("settings.logs_desc", days = days).to_string()),
            Button::new("settings-show-logs")
                .outline()
                .small()
                .label(t!("settings.show_logs").to_string())
                .on_click(|_, _, cx| this_build::show_logs(cx)),
            cx,
        ));
    }
    // F6: the desktop's own backups, a day apart.
    if this_build::backs_up_by_itself() {
        let auto = AppStore::global(cx).state().read(cx).prefs().backups.auto;
        rows.push(setting_row(
            t!("settings.auto_backup").to_string(),
            Some(t!("settings.auto_backup_desc", kept = cyberapi_core::backup::KEPT).to_string()),
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    Button::new("settings-show-backups")
                        .outline()
                        .small()
                        .label(t!("settings.show_backups").to_string())
                        .on_click(|_, _, cx| this_build::show_backups(cx)),
                )
                .child(
                    Switch::new("settings-auto-backup")
                        .checked(auto)
                        .on_click(|checked, _, cx| {
                            let app = AppStore::global(cx).state().clone();
                            app.update(cx, |app, cx| app.set_auto_backup(*checked, cx));
                        }),
                ),
            cx,
        ));
    }
    // D4: what the history keeps, then how much of a text body shows.
    rows.push(setting_row(
        t!("settings.history_size").to_string(),
        Some(size_description(
            history_sizes(),
            HISTORY_LIMIT as u32,
            "settings.history_size_desc",
        )),
        NumberInput::new(&view.history_size).small(),
        cx,
    ));
    // The wire view uses the same number. Hex and the JSON tree do not.
    rows.push(setting_row(
        t!("settings.display_mib").to_string(),
        Some(size_description(
            display_sizes(),
            DISPLAY_MIB,
            "settings.display_mib_desc",
        )),
        NumberInput::new(&view.display_mib).small(),
        cx,
    ));
    let confirm_ix = append_clearing_rows(view, &mut rows, cx);
    (rows, confirm_ix)
}

fn append_clearing_rows(
    view: &SettingsView,
    rows: &mut Vec<AnyElement>,
    cx: &mut Context<SettingsView>,
) -> Option<usize> {
    let mut confirm_ix = None;
    for (clearing, id, label, description, action) in [
        (
            Clearing::History,
            "settings-clear-history",
            t!("settings.clear_history"),
            t!("settings.clear_history_description"),
            t!("settings.clear"),
        ),
        (
            Clearing::Workspaces,
            "settings-clear-workspaces",
            t!("settings.clear_workspaces"),
            t!("settings.clear_workspaces_description"),
            t!("settings.clear"),
        ),
        (
            Clearing::Settings,
            "settings-reset",
            t!("settings.reset"),
            t!("settings.reset_description"),
            t!("settings.reset_action"),
        ),
    ] {
        rows.push(setting_row(
            label.to_string(),
            Some(description.to_string()),
            Button::new(id)
                .outline()
                .small()
                .label(action.to_string())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.confirming = Some(clearing);
                    let span = if cx.reduce_motion() {
                        Duration::ZERO
                    } else {
                        Duration::from_millis(320)
                    };
                    this.confirm_scroll_until = Some(cx.background_executor().now() + span);
                    cx.notify();
                })),
            cx,
        ));
        if let Some(confirm) = render_confirm(view, clearing, cx) {
            confirm_ix = Some(rows.len());
            rows.push(confirm);
        }
    }
    confirm_ix
}

fn render_confirm(view: &SettingsView, clearing: Clearing, cx: &mut Context<SettingsView>) -> Option<AnyElement> {
    if view.confirming != Some(clearing) {
        return None;
    }
    let (title, description, ok) = match clearing {
        Clearing::History => (
            t!("settings.clear_history"),
            t!("settings.clear_history_description"),
            t!("settings.clear"),
        ),
        Clearing::Workspaces => (
            t!("settings.clear_workspaces"),
            t!("settings.clear_workspaces_description"),
            t!("settings.clear"),
        ),
        Clearing::Settings => (
            t!("settings.reset_title"),
            t!("settings.reset_description"),
            t!("settings.reset_action"),
        ),
    };
    let cancel = cx.entity().downgrade();
    let entity = cancel.clone();
    Some(
        div()
            .id(("settings-confirm", clearing as usize))
            .w_full()
            .pb_2()
            .child(inline_confirm(
                title.to_string(),
                description.to_string(),
                None,
                ok.to_string(),
                move |_, cx| {
                    let _ = cancel.update(cx, |this, cx| {
                        this.confirming = None;
                        this.confirm_scroll_until = None;
                        cx.notify();
                    });
                },
                move |window, cx| {
                    let app = AppStore::global(cx).state().clone();
                    app.update(cx, |app, cx| match clearing {
                        Clearing::History => app.clear_history(cx),
                        Clearing::Workspaces => app.clear_workspaces(cx),
                        Clearing::Settings => app.reset_prefs(cx),
                    });
                    let _ = entity.update(cx, |this, cx| {
                        this.confirming = None;
                        this.confirm_scroll_until = None;
                        // Every field shows the default now.
                        if clearing == Clearing::Settings {
                            this.rebuild(window, cx);
                        }
                        cx.notify();
                    });
                },
                cx,
            ))
            .into_any_element(),
    )
}

/// F1.7: what this build is, and where it comes from.
/// The desktop's update check: asked for now, and whether it runs at
/// start. A release found here is shown in the main window, where the
/// title bar's chip opens it again.
pub(super) fn render_updates(view: &SettingsView, cx: &mut Context<SettingsView>) -> Vec<AnyElement> {
    let Some(updates) = AppStore::global(cx).updates().cloned() else {
        return Vec::new();
    };
    let state = updates.read(cx);
    let phase = state.phase();
    let (status, found) = match (phase, state.available()) {
        (UpdatePhase::Checking { .. }, _) => (t!("update.checking").to_string(), false),
        (UpdatePhase::Installed, _) => (t!("update.installed_short").to_string(), true),
        (UpdatePhase::Downloading, Some(info)) => {
            (t!("update.downloading_short", version = info.version).to_string(), true)
        }
        (_, Some(info)) => (t!("update.found", version = info.version).to_string(), true),
        _ => (
            view.update_note
                .clone()
                .unwrap_or_else(|| t!("update.check_desc", version = crate::VERSION).to_string()),
            false,
        ),
    };
    let control = if found {
        let main = view.main;
        Button::new("settings-update-show")
            .outline()
            .small()
            .label(t!("update.show").to_string())
            .on_click(move |_, _, cx| {
                if let Some(main) = main {
                    let _ = main.update(cx, |_, window, cx| {
                        window.activate_window();
                        open_update_dialog(window, cx);
                    });
                }
            })
    } else {
        Button::new("settings-update-check")
            .outline()
            .small()
            .label(t!("update.check").to_string())
            .loading(matches!(phase, UpdatePhase::Checking { .. }))
            .on_click(move |_, _, cx| updates.update(cx, |updates, cx| updates.check(true, cx)))
    };
    let auto_check = AppStore::global(cx).state().read(cx).prefs().updates.auto_check;
    vec![
        setting_row(t!("update.check").to_string(), Some(status), control, cx),
        setting_row(
            t!("update.auto_check").to_string(),
            Some(t!("update.auto_check_desc").to_string()),
            Switch::new("settings-update-auto")
                .checked(auto_check)
                .on_click(|checked, _, cx| {
                    let app = AppStore::global(cx).state().clone();
                    app.update(cx, |app, cx| app.set_auto_update_check(*checked, cx));
                }),
            cx,
        ),
    ]
}

pub(super) fn render_about(cx: &mut Context<SettingsView>) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let mut rows: Vec<(String, SharedString)> = vec![(
        t!("settings.version").to_string(),
        cyberapi_core::version::describe().into(),
    )];
    if let Some(commit) = cyberapi_core::version::COMMIT {
        rows.push((t!("settings.commit").to_string(), commit.into()));
    }
    if let Some(build_time) = cyberapi_core::version::BUILD_TIME {
        rows.push((t!("settings.build_time").to_string(), build_time.into()));
    }
    rows.push((
        t!("settings.renderer").to_string(),
        crate::BuildVariant::current().renderer().into(),
    ));
    rows.push((
        t!("settings.model").to_string(),
        format!("v{}", cyberapi_core::version::MODEL).into(),
    ));
    rows.push((t!("settings.platform").to_string(), this_build::platform().into()));
    if let Some(version) = this_build::os_version() {
        rows.push((t!("settings.os_version").to_string(), version.into()));
    }
    rows.push(("User-Agent".to_string(), this_build::user_agent().into()));
    rows.push((t!("settings.license").to_string(), "Apache-2.0".into()));
    let line = |label: String, value: AnyElement| {
        h_flex()
            .gap_3()
            .py_1p5()
            .items_start()
            .text_sm()
            .child(div().w(rems(8.)).flex_none().text_color(muted).child(label))
            .child(h_flex().flex_1().min_w_0().child(value))
    };
    v_flex()
        // A long value (a browser's whole user agent) wraps inside the
        // dialog rather than running past its edge.
        .children(
            rows.into_iter()
                .map(|(label, value)| line(label, div().flex_1().min_w_0().child(value).into_any_element())),
        )
        .child(line(
            t!("settings.homepage").to_string(),
            Button::new("settings-homepage")
                .link()
                .small()
                .label(HOMEPAGE.trim_start_matches("https://"))
                .on_click(|_, _, cx| cx.open_url(HOMEPAGE))
                .into_any_element(),
        ))
        .into_any_element()
}
