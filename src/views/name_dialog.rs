//! A dialog that asks for one name: a new API or folder (F3.4); and the
//! confirming button every form dialog uses.

use crate::views::design;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogClose, DialogFooter};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, AppContext as _, ClickEvent, Focusable as _, IntoElement, ParentElement as _, SharedString, Styled as _,
    Window, div, rems,
};
use rust_i18n::t;
use std::cell::Cell;
use std::rc::Rc;

/// A dialog's confirming button: it calls `submit` itself and closes the
/// dialog when that answers `true`. The dialog's `on_ok` takes the same
/// `submit`, for the keyboard.
///
/// Not `DialogAction`, whose `Confirm` in the browser build reaches the
/// focused input — which takes `Confirm` as its Enter — instead of the
/// dialog, so the button did nothing there (gpui-kit 0.8).
pub fn ok_button(
    id: &'static str,
    label: impl Into<SharedString>,
    submit: impl Fn(&ClickEvent, &mut Window, &mut App) -> bool + 'static,
) -> impl IntoElement {
    // Laid out as `DialogAction` lays out its button, beside the cancel one.
    div().size_full().child(
        Button::new(id)
            .primary()
            .label(label)
            .on_click(move |event, window, cx| {
                if submit(event, window, cx) {
                    window.close_dialog(cx);
                }
            }),
    )
}

/// Asks for a name and hands it, trimmed and not blank, to `on_ok`.
pub fn open_name_dialog(
    window: &mut Window,
    cx: &mut App,
    title: SharedString,
    placeholder: SharedString,
    ok_label: SharedString,
    on_ok: impl Fn(String, &mut App) + 'static,
) {
    open_name_dialog_with(
        window,
        cx,
        title,
        placeholder,
        String::new(),
        ok_label,
        move |name, _, cx| on_ok(name, cx),
    );
}

/// As [`open_name_dialog`], the field starting with `value`, and `on_ok`
/// given the window, to say how it went.
pub fn open_name_dialog_with(
    window: &mut Window,
    cx: &mut App,
    title: SharedString,
    placeholder: SharedString,
    value: String,
    ok_label: SharedString,
    on_ok: impl Fn(String, &mut Window, &mut App) + 'static,
) {
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder)
            .default_value(value)
    });
    let missing = Rc::new(Cell::new(false));
    let on_ok = Rc::new(on_ok);
    let field = input.clone();
    window.open_dialog(cx, move |dialog, _, cx| {
        let submit = {
            let (input, missing, on_ok) = (input.clone(), missing.clone(), on_ok.clone());
            move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
                let name = input.read(cx).value().trim().to_string();
                if name.is_empty() {
                    missing.set(true);
                    window.refresh();
                    return false;
                }
                on_ok(name, window, cx);
                true
            }
        };
        crate::views::design::standard_dialog(dialog, cx)
            .title(title.clone())
            .w(rems(30.).to_pixels(cx.theme().font_size))
            .child(crate::views::dialog_body(
                v_flex()
                    .gap_1p5()
                    .child(div().text_sm().font_medium().child(t!("common.name").to_string()))
                    .child(design::form_input(Input::new(&input)))
                    .when(missing.get(), |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().danger)
                                .child(t!("errors.name_required").to_string()),
                        )
                    }),
            ))
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|button| button.label(t!("common.cancel").to_string())))
                    .child(ok_button("name-dialog-ok", ok_label.clone(), submit.clone())),
            )
            .on_ok(submit)
    });
    // After the dialog took focus for itself, so typing starts in the field.
    field.focus_handle(cx).focus(window, cx);
}
