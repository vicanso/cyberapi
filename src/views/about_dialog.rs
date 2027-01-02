//! The standalone About dialog (R3): version, Git commit with copy button,
//! build time, platform/architecture, data model version, license, GitHub
//! homepage link, and desktop update check trigger.

use crate::APP_NAME;
#[cfg(not(target_family = "wasm"))]
use crate::states::{AppStore, UpdatePhase};
use crate::this_build;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Icon, StyledExt as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, ClipboardItem, IntoElement, ParentElement as _, SharedString, Styled as _, Window, div, img, px,
    rems,
};
use rust_i18n::t;
use std::cell::Cell;
use std::rc::Rc;

/// Opens the standalone About dialog when no other dialog is active on `window`.
pub fn open_about_dialog(window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    let copied = Rc::new(Cell::new(false));
    let icon = this_build::app_icon();
    window.open_dialog(cx, move |dialog, _, cx| {
        let font_size = cx.theme().font_size;
        let body = render_about_body(&icon, &copied, cx);
        super::design::standard_dialog(dialog, cx)
            .title(t!("about.title").to_string())
            .w(rems(30.).to_pixels(font_size))
            .child(super::dialog_body(body))
            .footer(super::design::dialog_close_footer(t!("common.close").to_string()))
            .on_ok(|_, _, _| false)
    });
}

fn about_row(label: String, value: AnyElement, muted: gpui_kit::Hsla) -> AnyElement {
    h_flex()
        .gap_3()
        .py_1()
        .items_center()
        .justify_between()
        .text_xs()
        .child(div().w(rems(6.5)).flex_none().text_color(muted).child(label))
        .child(
            h_flex()
                .flex_1()
                .min_w_0()
                .justify_end()
                .items_center()
                .gap_1()
                .child(value),
        )
        .into_any_element()
}

fn about_text_value(value: SharedString) -> AnyElement {
    div()
        .min_w_0()
        .overflow_hidden()
        .font_medium()
        .child(super::ellipsis_text(value))
        .into_any_element()
}

fn about_rows(copied: &Rc<Cell<bool>>, muted: gpui_kit::Hsla) -> Vec<AnyElement> {
    let mut rows: Vec<AnyElement> = vec![about_row(
        t!("about.version").to_string(),
        about_text_value(cyberapi_core::version::VERSION.into()),
        muted,
    )];

    if let Some(commit) = cyberapi_core::version::COMMIT {
        let is_copied = copied.get();
        let copied_flag = copied.clone();
        let copy_tip = if is_copied {
            t!("about.copied").to_string()
        } else {
            t!("about.copy_commit").to_string()
        };
        let commit_val = h_flex()
            .gap_1()
            .items_center()
            .child(div().font_medium().child(commit))
            .child(
                super::design::compact_icon_button(Button::new("about-copy-commit").ghost())
                    .icon(Icon::new(if is_copied { IconName::Check } else { IconName::Copy }))
                    .tooltip(copy_tip)
                    .on_click(move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(commit.to_string()));
                        copied_flag.set(true);
                        window.refresh();
                    }),
            )
            .into_any_element();
        rows.push(about_row(t!("about.commit").to_string(), commit_val, muted));
    }

    if let Some(build_time) = cyberapi_core::version::BUILD_TIME {
        rows.push(about_row(
            t!("about.build_time").to_string(),
            about_text_value(build_time.into()),
            muted,
        ));
    }
    rows.push(about_row(
        t!("about.renderer").to_string(),
        about_text_value(crate::BuildVariant::current().renderer().into()),
        muted,
    ));
    rows.push(about_row(
        t!("about.platform").to_string(),
        about_text_value(this_build::platform().into()),
        muted,
    ));
    if let Some(os_version) = this_build::os_version() {
        rows.push(about_row(
            t!("about.os_version").to_string(),
            about_text_value(os_version.into()),
            muted,
        ));
    }
    rows.push(about_row(
        t!("about.model").to_string(),
        about_text_value(format!("v{}", cyberapi_core::version::MODEL).into()),
        muted,
    ));
    rows.push(about_row(
        t!("about.license").to_string(),
        about_text_value(env!("CARGO_PKG_LICENSE").into()),
        muted,
    ));
    rows
}

fn render_about_body(icon: &gpui_kit::ImageSource, copied: &Rc<Cell<bool>>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (muted, border, card_bg) = (theme.muted_foreground, theme.border, theme.secondary.opacity(0.35));
    let repo = env!("CARGO_PKG_REPOSITORY");

    let header = h_flex()
        .gap_3()
        .items_center()
        .child(img(icon.clone()).w(px(52.)).h(px(52.)).rounded_lg().flex_none())
        .child(
            v_flex()
                .gap_0p5()
                .flex_1()
                .min_w_0()
                .child(div().text_base().font_semibold().child(APP_NAME))
                .child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(t!("about.description").to_string()),
                ),
        );

    let card = v_flex()
        .px_3()
        .py_2()
        .rounded_md()
        .border_1()
        .border_color(border)
        .bg(card_bg)
        .children(about_rows(copied, muted));

    let links = h_flex()
        .gap_2()
        .items_center()
        .justify_between()
        .child(
            super::design::compact_button(Button::new("about-homepage").ghost())
                .icon(Icon::new(IconName::ExternalLink))
                .label(t!("about.homepage").to_string())
                .on_click(move |_, _, cx| cx.open_url(repo)),
        )
        .children(desktop_update_action(cx));

    v_flex()
        .gap_3()
        .child(header)
        .child(card)
        .child(links)
        .into_any_element()
}

#[cfg(not(target_family = "wasm"))]
fn desktop_update_action(cx: &App) -> Option<AnyElement> {
    let updates = cx.try_global::<AppStore>().and_then(|store| store.updates().cloned())?;
    let state = updates.read(cx);
    let phase = state.phase();
    if let Some(info) = state.available() {
        let label = t!("update.found", version = info.version).to_string();
        return Some(
            super::design::compact_button(Button::new("about-update-available").primary())
                .label(label)
                .on_click(|_, window, cx| {
                    window.close_dialog(cx);
                    super::update_dialog::open_update_dialog(window, cx);
                })
                .into_any_element(),
        );
    }
    let checking = matches!(phase, UpdatePhase::Checking { .. });
    Some(
        super::design::compact_button(Button::new("about-check-updates").outline())
            .loading(checking)
            .label(if checking {
                t!("update.checking").to_string()
            } else {
                t!("about.check_updates").to_string()
            })
            .on_click(move |_, window, cx| {
                window.close_dialog(cx);
                updates.update(cx, |updates, cx| updates.check(true, cx));
            })
            .into_any_element(),
    )
}

#[cfg(target_family = "wasm")]
fn desktop_update_action(_cx: &App) -> Option<AnyElement> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn about_metadata_is_present() {
        assert!(!cyberapi_core::version::VERSION.is_empty());
        assert!(cyberapi_core::version::BUILD_TIME.is_some());
        assert!(!crate::BuildVariant::current().renderer().is_empty());
        assert!(!this_build::platform().is_empty());
        assert!(!env!("CARGO_PKG_LICENSE").is_empty());
        assert!(!env!("CARGO_PKG_REPOSITORY").is_empty());
    }
}
