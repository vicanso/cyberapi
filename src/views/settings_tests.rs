use super::*;
use crate::Extras;
use cyberapi_core::prefs::{AppPrefs, HttpVersion, MotionPreference, SendPrefs, TextPrefs, ThemeMode, Timeouts};
use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
use cyberapi_store::MemoryStore;
use gpui_kit::TestAppContext;
use gpui_kit::component::Root;
use gpui_kit::component::input::InputEvent;
use gpui_kit::size;
use gpui_kit::test::TestWindowExt as _;
use std::sync::Arc;

struct NoEngine;

impl HttpEngine for NoEngine {
    fn send(&self, _: PreparedRequest) -> SendFuture {
        Box::pin(std::future::pending())
    }
}

fn open(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<SettingsView>) {
    let store = MemoryStore::new();
    cx.update(|cx| {
        gpui_kit::init(cx);
        AppStore::init(
            store.storage(),
            Arc::new(NoEngine),
            AppPrefs::default(),
            Extras::default(),
            cx,
        );
    });
    let mut view = None;
    // Tall enough that the Data section's confirmation is on screen: a
    // click lands only on what is.
    let handle = cx.open_window(size(px(760.), px(1200.)), |window, cx| {
        let settings = cx.new(|cx| SettingsView::new(None, window, cx));
        view = Some(settings.clone());
        Root::new(settings, window, cx)
    });
    (handle.into(), view.expect("the window built the settings"))
}

fn prefs(cx: &mut TestAppContext) -> AppPrefs {
    cx.read(|cx| AppStore::global(cx).state().read(cx).prefs().clone())
}

fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, ids: &[&'static str]) {
    for id in ids {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(*id, cx);
        })
        .expect("the window is open");
        cx.run_until_parked();
    }
}

/// Puts `text` in a field and leaves it, as a person does.
fn enter(cx: &mut TestAppContext, handle: AnyWindowHandle, input: &Entity<InputState>, text: &str) -> String {
    cx.update_window(handle, |_, window, cx| {
        input.update(cx, |input, cx| {
            input.set_value(text.to_string(), window, cx);
            cx.emit(InputEvent::Blur);
        });
    })
    .expect("the window is open");
    cx.run_until_parked();
    cx.read(|cx| input.read(cx).value().to_string())
}

/// Each section lists its own settings, and its switches save what they
/// say.
#[gpui_kit::test]
async fn the_sections_hold_their_switches(cx: &mut TestAppContext) {
    let (handle, _) = open(cx);
    let shown = |cx: &mut TestAppContext, id: &'static str| {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        })
        .expect("the window is open")
    };
    assert!(!shown(cx, "settings-wrap"), "the Editor section's, not the first's");
    if this_build::supports_translucent_materials() {
        assert!(prefs(cx).translucent_materials);
        click(cx, handle, &["settings-translucent"]);
        assert!(!prefs(cx).translucent_materials);
    }

    click(
        cx,
        handle,
        &[
            "settings-editor",
            "settings-wrap",
            "settings-tabs",
            "settings-query-in-url",
        ],
    );
    assert!(!prefs(cx).text.wrap);
    assert!(!prefs(cx).text.show_tabs);
    assert!(prefs(cx).text.query_in_url);
    click(
        cx,
        handle,
        &["settings-requests", "settings-redirects", "settings-certs"],
    );
    assert_eq!(
        prefs(cx).sending,
        SendPrefs {
            follow_redirects: true,
            accept_invalid_certs: true,
            http_version: HttpVersion::Auto,
            ..Default::default()
        }
    );
    assert!(!shown(cx, "settings-wrap"));
}

/// F14.6: a size is kept within its range, and the default as `0`.
#[gpui_kit::test]
async fn a_text_size_is_saved_within_its_range(cx: &mut TestAppContext) {
    let (handle, view) = open(cx);
    let ui = cx.read(|cx| view.read(cx).ui_size.clone());
    assert_eq!(cx.read(|cx| ui.read(cx).value().to_string()), "14");

    assert_eq!(enter(cx, handle, &ui, "16"), "16");
    assert_eq!(prefs(cx).text.ui_size, 16);
    assert_eq!(enter(cx, handle, &ui, "25"), "18", "the largest offered");
    assert_eq!(prefs(cx).text.ui_size, 18);
    assert_eq!(enter(cx, handle, &ui, "big"), "18", "what is in effect");
    assert_eq!(enter(cx, handle, &ui, "14"), "14");
    assert_eq!(prefs(cx).text.ui_size, 0, "the default follows a new default");

    let editor = cx.read(|cx| view.read(cx).editor_size.clone());
    assert_eq!(enter(cx, handle, &editor, "5"), "11", "the smallest offered");
    assert_eq!(prefs(cx).text.editor_size, 11);
}

/// A text body shows 1 or 2 MiB; the default is stored as `0`.
#[gpui_kit::test]
async fn the_shown_body_is_saved_within_its_range(cx: &mut TestAppContext) {
    let (handle, view) = open(cx);
    let field = cx.read(|cx| view.read(cx).display_mib.clone());
    assert_eq!(cx.read(|cx| field.read(cx).value().to_string()), "1");

    assert_eq!(enter(cx, handle, &field, "2"), "2");
    assert_eq!(prefs(cx).sending.display_mib, 2);
    assert_eq!(prefs(cx).sending.display_limit(), 2 * 1024 * 1024);
    assert_eq!(enter(cx, handle, &field, "9"), "2", "the most offered");
    assert_eq!(prefs(cx).sending.display_mib, 2);
    assert_eq!(enter(cx, handle, &field, "0"), "1", "the smallest offered");
    assert_eq!(prefs(cx).sending.display_mib, 0, "the default follows a new default");
}

/// The lists save what is picked in them; putting every setting back
/// shows the defaults in every field.
#[gpui_kit::test]
async fn the_lists_save_and_a_reset_shows_the_defaults(cx: &mut TestAppContext) {
    let (handle, view) = open(cx);
    let pick = |cx: &mut TestAppContext, list: fn(&SettingsView) -> Choices, index: usize| {
        cx.update(|cx| {
            list(view.read(cx)).update(cx, |_, cx| cx.emit(SelectEvent::Confirm(Some(index))));
        });
        cx.run_until_parked();
    };
    pick(cx, |view| view.theme.clone(), 2);
    assert_eq!(prefs(cx).theme, ThemeMode::Dark);
    pick(cx, |view| view.motion.clone(), 1);
    assert_eq!(prefs(cx).motion, MotionPreference::Reduce);
    pick(cx, |view| view.language.clone(), 2);
    assert_eq!(prefs(cx).language.as_deref(), Some("en"));
    pick(cx, |view| view.http_version.clone(), 1);
    assert_eq!(prefs(cx).sending.http_version, HttpVersion::Http1);
    let connect = cx.read(|cx| view.read(cx).connect.clone());
    enter(cx, handle, &connect, "30");
    assert_eq!(prefs(cx).timeouts.connect, 30);

    click(cx, handle, &["settings-data", "settings-reset"]);
    cx.executor().advance_clock(Duration::from_millis(350));
    click(cx, handle, &["inline-ok"]);
    assert_eq!(prefs(cx).theme, ThemeMode::System);
    assert_eq!(prefs(cx).motion, MotionPreference::System);
    assert!(prefs(cx).translucent_materials);
    assert_eq!(prefs(cx).timeouts, Timeouts::default());
    assert_eq!(prefs(cx).sending, SendPrefs::default());
    let connect = cx.read(|cx| view.read(cx).connect.clone());
    assert_eq!(
        cx.read(|cx| connect.read(cx).value().to_string()),
        "",
        "the field was built anew"
    );
    assert_eq!(
        cx.read(|cx| view.read(cx).section),
        Section::Data,
        "on the same section"
    );
}

#[gpui_kit::test]
async fn test_web_settings_about_inline_rendering(cx: &mut TestAppContext) {
    let (handle, view) = open(cx);
    click(cx, handle, &["settings-about"]);
    assert_eq!(cx.read(|cx| view.read(cx).section), Section::About);
    let (has_homepage, has_dialog) = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            (
                window.try_find("settings-homepage").is_some(),
                window.has_active_dialog(cx),
            )
        })
        .expect("the window is open");
    assert!(has_homepage, "About section renders inline with homepage link");
    assert!(!has_dialog, "About section never stacks a second dialog");
}

/// #97: picking UI and editor fonts saves them independently, picking
/// the default clears them, and resetting settings restores the defaults.
#[gpui_kit::test]
async fn font_selectors_save_and_reset_independently(cx: &mut TestAppContext) {
    let (handle, view) = open(cx);
    let (ui_selector, editor_selector, _subs) = cx
        .update_window(handle, |_, window, cx| {
            view.update(cx, |_, cx| {
                let mut subs = Vec::new();
                let ui = appearance::font_selector(
                    appearance::FontConfig {
                        default_label: "System (Default)".into(),
                        fonts: vec!["Inter".into(), "PingFang SC".into()],
                        saved: "Inter",
                        default_name: None,
                        set: |text, font| text.ui_font = font,
                    },
                    window,
                    cx,
                    &mut subs,
                );
                let editor = appearance::font_selector(
                    appearance::FontConfig {
                        default_label: "JetBrains Mono (Default)".into(),
                        fonts: vec!["Fira Code".into(), "Menlo".into()],
                        saved: "Fira Code",
                        default_name: Some(TextPrefs::DEFAULT_EDITOR_FONT),
                        set: |text, font| text.editor_font = font,
                    },
                    window,
                    cx,
                    &mut subs,
                );
                (ui, editor, subs)
            })
        })
        .expect("the window is open");
    assert_eq!(
        cx.read(|cx| ui_selector.read(cx).selected_index(cx)),
        Some(IndexPath::new(1))
    );
    assert_eq!(
        cx.read(|cx| editor_selector.read(cx).selected_index(cx)),
        Some(IndexPath::new(1))
    );

    cx.update(|cx| {
        ui_selector.update(cx, |_, cx| cx.emit(SelectEvent::Confirm(Some("PingFang SC".into()))));
        editor_selector.update(cx, |_, cx| cx.emit(SelectEvent::Confirm(Some("Menlo".into()))));
    });
    cx.run_until_parked();
    assert_eq!(prefs(cx).text.ui_font, "PingFang SC");
    assert_eq!(prefs(cx).text.editor_font, "Menlo");

    cx.update(|cx| {
        ui_selector.update(cx, |_, cx| cx.emit(SelectEvent::Confirm(Some(String::new()))));
    });
    cx.run_until_parked();
    assert_eq!(prefs(cx).text.ui_font, "");
    assert_eq!(prefs(cx).text.editor_font, "Menlo");

    cx.update(|cx| {
        ui_selector.update(cx, |_, cx| cx.emit(SelectEvent::Confirm(Some("Inter".into()))));
        editor_selector.update(cx, |_, cx| cx.emit(SelectEvent::Confirm(Some(String::new()))));
    });
    cx.run_until_parked();
    assert_eq!(prefs(cx).text.ui_font, "Inter");
    assert_eq!(prefs(cx).text.editor_font, "");

    cx.update(|cx| {
        editor_selector.update(cx, |_, cx| cx.emit(SelectEvent::Confirm(Some("Fira Code".into()))));
    });
    cx.run_until_parked();
    click(cx, handle, &["settings-data", "settings-reset"]);
    cx.executor().advance_clock(Duration::from_millis(350));
    click(cx, handle, &["inline-ok"]);
    assert_eq!(prefs(cx).text.ui_font, "");
    assert_eq!(prefs(cx).text.editor_font, "");
}

#[gpui_kit::test]
async fn confirming_data_clear_in_short_window_scrolls_confirm_into_view(cx: &mut TestAppContext) {
    let store = MemoryStore::new();
    cx.update(|cx| {
        gpui_kit::init(cx);
        AppStore::init(
            store.storage(),
            Arc::new(NoEngine),
            AppPrefs::default(),
            Extras::default(),
            cx,
        );
    });
    let mut view = None;
    let handle: AnyWindowHandle = cx
        .open_window(size(px(760.), px(520.)), |window, cx| {
            let settings = cx.new(|cx| SettingsView::new(None, window, cx));
            view = Some(settings.clone());
            Root::new(settings, window, cx)
        })
        .into();
    let view = view.expect("settings built");

    click(cx, handle, &["settings-data"]);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // Scroll to reveal the Clear button near the fold in a short window,
        // just as a real user does on the Local data section.
        let scroll = view.read(cx).scroll.clone();
        let max = scroll.max_offset();
        assert!(max.y > px(0.));
        scroll.set_offset(point(px(0.), -max.y));
        window.render_frame(cx);
        window.click("settings-clear-history", cx);
    })
    .expect("clicked clear history");
    cx.executor().advance_clock(Duration::from_millis(350));
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let viewport = view.read(cx).scroll.bounds();
        let ok = window.find("inline-ok");
        let cancel = window.find("inline-cancel");
        assert!(ok.visible());
        assert!(cancel.visible());
        assert!(
            ok.bounds().right() >= viewport.right() - px(64.),
            "confirm card ok button {:?} should span to right edge of {:?}",
            ok.bounds(),
            viewport
        );
        assert!(
            ok.bounds().bottom() <= viewport.bottom() + px(1.),
            "ok button {:?} must stay inside viewport {:?}",
            ok.bounds(),
            viewport
        );
    })
    .expect("confirm scrolled into view");

    // Under reduced motion, confirmation still exposes its buttons immediately.
    click(cx, handle, &["inline-cancel"]);
    cx.update(|cx| cx.set_reduce_motion(true));
    click(cx, handle, &["settings-clear-history"]);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("inline-ok").visible());
    })
    .expect("reduced motion confirm visible");
}

#[gpui_kit::test]
async fn requests_host_mappings_validate_and_save_to_send_prefs(cx: &mut TestAppContext) {
    let (handle, view) = open(cx);
    click(cx, handle, &["settings-requests"]);
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let scroll = view.read(cx).scroll.clone();
        let max = scroll.max_offset();
        scroll.set_offset(point(px(0.), -max.y));
        window.render_frame(cx);
        window.click("settings-hm-add", cx);
    })
    .expect("scrolled to host mappings and clicked add");
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let scroll = view.read(cx).scroll.clone();
        let max = scroll.max_offset();
        scroll.set_offset(point(px(0.), -max.y));
        window.render_frame(cx);
    })
    .expect("scrolled new host mapping row into view");
    let (host, port, address) = cx.read(|cx| {
        let (h, p, a) = view.read(cx).host_mappings.read(cx).row_inputs(0);
        (h.clone(), p.clone(), a.clone())
    });
    assert_eq!(enter(cx, handle, &host, "api.example.com"), "api.example.com");
    assert_eq!(enter(cx, handle, &port, "8443"), "8443");
    assert_eq!(enter(cx, handle, &address, "127.0.0.1"), "127.0.0.1");
    assert_eq!(prefs(cx).sending.host_mappings.len(), 1);
    assert_eq!(prefs(cx).sending.host_mappings[0].host, "api.example.com");
    assert_eq!(prefs(cx).sending.host_mappings[0].port, Some(8443));
    assert_eq!(prefs(cx).sending.host_mappings[0].address, "127.0.0.1");

    // Typing an invalid IP does not overwrite valid persisted rules.
    assert_eq!(enter(cx, handle, &address, "not-an-ip"), "not-an-ip");
    assert_eq!(prefs(cx).sending.host_mappings[0].address, "127.0.0.1");

    // Fixing to a template IP saves cleanly.
    assert_eq!(enter(cx, handle, &address, "{{GRAY_IP}}"), "{{GRAY_IP}}");
    assert_eq!(prefs(cx).sending.host_mappings[0].address, "{{GRAY_IP}}");
}
