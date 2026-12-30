//! R4: shared palette mapping, environment color dots, button styling, and
//! compact color-swatch picker for named environments.

use cyberapi_core::environments::EnvironmentColor;
use gpui_kit::component::button::{Button, ButtonCustomVariant, ButtonVariants as _};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, ColorName, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Div, Hsla, InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window,
    div, px,
};
use rust_i18n::t;

/// Maps each `EnvironmentColor` to its `gpui_kit` Tailwind palette hue.
/// `Yellow` uses `Amber` so light-mode pill text keeps crisp contrast.
pub fn color_name(color: EnvironmentColor) -> ColorName {
    match color {
        EnvironmentColor::Red => ColorName::Red,
        EnvironmentColor::Orange => ColorName::Orange,
        EnvironmentColor::Yellow => ColorName::Amber,
        EnvironmentColor::Green => ColorName::Green,
        EnvironmentColor::Blue => ColorName::Blue,
        EnvironmentColor::Purple => ColorName::Purple,
        EnvironmentColor::Gray => ColorName::Gray,
    }
}

pub fn dot_hsla(color: EnvironmentColor, is_dark: bool) -> Hsla {
    color_name(color).scale(if is_dark { 400 } else { 500 })
}

pub fn env_dot(color: EnvironmentColor, on_primary: bool, cx: &App) -> Div {
    let dot = div()
        .flex_none()
        .size(px(8.))
        .rounded_full()
        .bg(dot_hsla(color, cx.theme().mode.is_dark()));
    if on_primary {
        dot.border_1().border_color(gpui_kit::white().opacity(0.8))
    } else {
        dot
    }
}

pub fn style_env_button(button: Button, explicit: Option<EnvironmentColor>, production: bool, cx: &App) -> Button {
    if let Some(color) = explicit {
        let is_dark = cx.theme().mode.is_dark();
        let hue = color_name(color);
        let style = ButtonCustomVariant::new(cx)
            .color(
                hue.scale(if is_dark { 400 } else { 500 })
                    .opacity(if is_dark { 0.28 } else { 0.22 }),
            )
            .hover(hue.scale(500).opacity(if is_dark { 0.36 } else { 0.28 }))
            .active(hue.scale(500).opacity(if is_dark { 0.44 } else { 0.36 }))
            .foreground(hue.scale(if is_dark { 300 } else { 700 }));
        button.custom(style)
    } else if production {
        button.danger()
    } else {
        button.outline()
    }
}

pub fn env_menu_row(name: String, color: Option<EnvironmentColor>, cx: &App) -> Div {
    h_flex()
        .gap_1p5()
        .items_center()
        .when_some(color, |row, color| row.child(env_dot(color, false, cx)))
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .child(crate::views::ellipsis_text(name)),
        )
}

pub fn color_label(color: Option<EnvironmentColor>) -> String {
    match color {
        None => t!("environments.color_default").to_string(),
        Some(EnvironmentColor::Red) => t!("environments.color_red").to_string(),
        Some(EnvironmentColor::Orange) => t!("environments.color_orange").to_string(),
        Some(EnvironmentColor::Yellow) => t!("environments.color_yellow").to_string(),
        Some(EnvironmentColor::Green) => t!("environments.color_green").to_string(),
        Some(EnvironmentColor::Blue) => t!("environments.color_blue").to_string(),
        Some(EnvironmentColor::Purple) => t!("environments.color_purple").to_string(),
        Some(EnvironmentColor::Gray) => t!("environments.color_gray").to_string(),
    }
}

pub fn color_picker(
    current: Option<EnvironmentColor>,
    on_pick: impl Fn(Option<EnvironmentColor>, &mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    let is_dark = theme.mode.is_dark();
    let (primary, muted, border, transparent) =
        (theme.primary, theme.muted_foreground, theme.border, theme.transparent);
    let wash = crate::views::design::active_wash(cx);
    let mut row = h_flex().gap_1().items_center().mr_2().child(
        div()
            .text_xs()
            .text_color(muted)
            .mr_1()
            .child(t!("environments.color").to_string()),
    );
    let choices: Vec<Option<EnvironmentColor>> = std::iter::once(None)
        .chain(EnvironmentColor::ALL.into_iter().map(Some))
        .collect();
    for (index, choice) in choices.into_iter().enumerate() {
        let selected = current == choice;
        let tip = color_label(choice);
        let pick = on_pick.clone();
        let inner = match choice {
            Some(color) => div()
                .size(gpui_kit::rems(0.95))
                .rounded_full()
                .bg(dot_hsla(color, is_dark)),
            None => div()
                .size(gpui_kit::rems(0.95))
                .rounded_full()
                .border_1()
                .border_color(muted),
        };
        row = row.child(
            div()
                .id(("env-color-swatch", index))
                .flex_none()
                .size(gpui_kit::rems(1.57))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .border_1()
                .border_color(if selected {
                    primary
                } else if choice.is_none() {
                    transparent
                } else {
                    border.opacity(0.45)
                })
                .when(selected, |el| el.bg(primary.opacity(0.14)))
                .active(move |style| style.bg(wash))
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(move |_, window, cx| pick(choice, window, cx))
                .child(inner),
        );
    }
    row
}
