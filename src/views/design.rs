//! Shared Apple-inspired design tokens: restrained critically damped motion,
//! layered materials (macOS vibrancy with crisp opaque fallbacks), subtle
//! shadows/specular highlights, pointer-down feedback, and OpenType tabular
//! numerals.

use crate::states::AppStore;
use crate::this_build;
use cyberapi_core::prefs::MotionPreference;
use gpui_kit::base::motion::spring;
use gpui_kit::base::{ReduceMotionPreference, Spring, set_reduce_motion_preference};
use gpui_kit::component::button::{Button, ButtonGroup};
use gpui_kit::component::dialog::{AlertDialog, Dialog, DialogClose, DialogEntrance, DialogFooter};
use gpui_kit::component::input::Input;
use gpui_kit::component::select::{Select, SelectDelegate, SelectItem};
use gpui_kit::component::{ActiveTheme as _, Colorize as _, Sizable as _, Theme};
use gpui_kit::{
    App, BoxShadow, Div, FontFeatures, Hsla, ParentElement as _, Pixels, Rems, ScrollHandle, SharedString, Styled as _,
    Window, WindowBackgroundAppearance, div, hsla, linear_color_stop, linear_gradient, px, rems,
};
use std::sync::LazyLock;
use std::time::Duration;

/// Comfortable hit-target height for interactive controls inside the 34px window title bar.
pub(crate) const TITLEBAR_CONTROL_HEIGHT: Pixels = px(26.);

/// Standard `rem`-scaled height for modal dialog forms, settings rows, and workspace forms (`28px` at `14px` UI font).
pub(crate) const FORM_CONTROL_HEIGHT: Rems = rems(2.0);

/// Compact `rem`-scaled height for dense rule rows, sub-toolbars, and list-row actions (`24.5px` at `14px` UI font).
pub(crate) const COMPACT_CONTROL_HEIGHT: Rems = rems(1.75);

/// Minimum hit-target square for compact icon buttons in 36px/44px workspace headers.
pub(crate) const COMPACT_ACTION_MIN: Pixels = px(26.);

/// Standard form `Input` (`2.0rem` height) with restrained vertical padding so
/// single-line text never clips at smaller UI font sizes (`12px`–`14px`).
pub(crate) fn form_input(input: Input) -> Input {
    input.py(px(2.))
}

/// Standard form `Select` (`2.0rem` height) with restrained vertical padding so
/// the selected label never clips at smaller UI font sizes (`12px`–`14px`).
pub(crate) fn form_select<D>(select: Select<D>) -> Select<D>
where
    D: SelectDelegate + 'static,
    <D::Item as SelectItem>::Value: PartialEq + Clone,
{
    select.py(px(2.))
}

/// Compact `Input` (`1.75rem` height) for dense toolbars, filters, and list/rule rows.
pub(crate) fn compact_input(input: Input) -> Input {
    input.small().h(COMPACT_CONTROL_HEIGHT).min_h(COMPACT_CONTROL_HEIGHT)
}

/// Compact `Select` (`1.75rem` height) for dense multi-column rule rows.
pub(crate) fn compact_select<D>(select: Select<D>) -> Select<D>
where
    D: SelectDelegate + 'static,
    <D::Item as SelectItem>::Value: PartialEq + Clone,
{
    select.small().h(COMPACT_CONTROL_HEIGHT).min_h(COMPACT_CONTROL_HEIGHT)
}

/// Compact `Button` (`1.75rem` height) for dense toolbars and inline row actions.
pub(crate) fn compact_button(button: Button) -> Button {
    button.small().h(COMPACT_CONTROL_HEIGHT).min_h(COMPACT_CONTROL_HEIGHT)
}

/// Square compact icon `Button` (`1.75rem × 1.75rem`) for dense toolbars and row icon actions.
pub(crate) fn compact_icon_button(button: Button) -> Button {
    button
        .small()
        .w(COMPACT_CONTROL_HEIGHT)
        .h(COMPACT_CONTROL_HEIGHT)
        .min_w(COMPACT_CONTROL_HEIGHT)
        .min_h(COMPACT_CONTROL_HEIGHT)
}

/// Compact outlined `ButtonGroup` whose child buttons should use `compact_button`.
pub(crate) fn compact_button_group(group: ButtonGroup) -> ButtonGroup {
    group.compact().small().outline()
}

/// Applies restrained, developer-tool-grade critically damped motion tokens
/// across the component library.
pub(crate) fn apply_motion_tokens(theme: &mut Theme) {
    theme.motion.duration_fast = Duration::from_millis(110);
    theme.motion.duration_normal = Duration::from_millis(170);
    theme.motion.duration_slow = Duration::from_millis(240);
    theme.motion.spring_control = Spring::new(Duration::from_millis(180));
    theme.motion.spring_move = Spring::new(Duration::from_millis(260))
        .with_damping(1.0)
        .with_epsilon(0.1);
    theme.motion.distance_short = rems(0.35);
    theme.motion.distance_medium = rems(0.6);
}

/// Synchronizes GPUI's reduced-motion setting with the user's preference and
/// platform/browser signals.
pub(crate) fn apply_motion_preference(pref: MotionPreference, cx: &mut App) {
    let mapped = match pref {
        MotionPreference::System => ReduceMotionPreference::System,
        MotionPreference::Reduce => ReduceMotionPreference::Reduce,
        MotionPreference::Allow => ReduceMotionPreference::Allow,
    };
    set_reduce_motion_preference(mapped, cx);
    if pref == MotionPreference::System {
        this_build::apply_system_motion(cx);
    }
}

/// Whether native blurred translucent materials are active on this window.
pub(crate) fn translucent_active(cx: &App) -> bool {
    this_build::supports_translucent_materials()
        && !this_build::system_reduces_transparency()
        && AppStore::global_translucent(cx)
}

/// Window backdrop appearance for new and live desktop windows.
pub(crate) fn window_background_appearance(cx: &App) -> WindowBackgroundAppearance {
    if translucent_active(cx) {
        WindowBackgroundAppearance::Blurred
    } else {
        WindowBackgroundAppearance::Opaque
    }
}

/// Background fill for the top window title bar.
pub(crate) fn titlebar_bg(cx: &App) -> Hsla {
    let theme = cx.theme();
    if translucent_active(cx) {
        theme.title_bar.opacity(if theme.is_dark() { 0.80 } else { 0.84 })
    } else {
        theme.title_bar
    }
}

/// Edge-fade color for horizontal scroll masks inside the top title bar (`PinsBar`),
/// tuned so translucent vibrancy stays crisp without double-tinting a dark block.
pub(crate) fn pins_fade_edge(cx: &App) -> Hsla {
    let theme = cx.theme();
    if translucent_active(cx) {
        theme.title_bar.opacity(if theme.is_dark() { 0.68 } else { 0.76 })
    } else {
        theme.title_bar
    }
}

/// Recessed trough fill for the workspace open-API tab strip and its flanking toggle buttons.
pub(crate) fn tab_bar_bg(cx: &App) -> Hsla {
    let theme = cx.theme();
    let bg = theme.background;
    let tab_bar = theme.tab_bar;
    if (tab_bar.l - bg.l).abs() >= 0.03 {
        tab_bar
    } else if theme.is_dark() {
        if bg.l > 0.08 { bg.darken(0.22) } else { bg.lighten(0.6) }
    } else {
        bg.darken(0.04)
    }
}

/// Background fill for primary navigation sidebars (workspace tree, settings nav).
pub(crate) fn sidebar_bg(cx: &App) -> Hsla {
    let theme = cx.theme();
    let dark = theme.is_dark();
    if translucent_active(cx) {
        if dark {
            theme.title_bar.opacity(0.80)
        } else {
            theme.sidebar.opacity(0.84)
        }
    } else if dark {
        theme.title_bar
    } else {
        theme.background.darken(0.025)
    }
}

/// Soft low-contrast divider hairline for dense workspace chrome.
pub(crate) fn subtle_hairline(cx: &App) -> Hsla {
    let theme = cx.theme();
    theme.foreground.opacity(if theme.is_dark() { 0.09 } else { 0.08 })
}

/// Higher-contrast muted foreground on translucent/vibrant sidebars so folder
/// counts, chevrons, and subtle icons remain legible over varied desktop hues.
pub(crate) fn vibrant_muted(cx: &App) -> Hsla {
    let theme = cx.theme();
    if translucent_active(cx) {
        theme.foreground.opacity(if theme.is_dark() { 0.66 } else { 0.68 })
    } else {
        theme.muted_foreground
    }
}

/// Translucent-aware canvas fill for the dashboard project grid so native
/// window vibrancy remains softly perceptible without washing out dark-mode
/// card contrast.
pub(crate) fn dashboard_surface(cx: &App) -> Hsla {
    let theme = cx.theme();
    if translucent_active(cx) {
        theme.background.opacity(if theme.is_dark() { 0.94 } else { 0.90 })
    } else {
        theme.background
    }
}

/// Elevated floating surface for right-side drawers, ensuring dark themes lift
/// cleanly above `theme.background` even when `theme.popover == theme.background`.
/// Kept opaque so underlying sharp workspace text never bleeds through without
/// per-layer backdrop blur.
pub(crate) fn drawer_surface(cx: &App) -> Hsla {
    let theme = cx.theme();
    let bg = theme.background;
    if theme.is_dark() {
        if (theme.popover.l - bg.l).abs() >= 0.03 {
            theme.popover
        } else {
            bg.lighten(1.25)
        }
    } else {
        theme.popover
    }
}

/// Resting fill for dashboard project cards.
pub(crate) fn card_surface(cx: &App) -> Hsla {
    let theme = cx.theme();
    if theme.is_dark() {
        theme.background.lighten(1.0)
    } else {
        theme.background.darken(0.02)
    }
}

/// Crisp card border that catches light gently in dark mode.
pub(crate) fn card_border(cx: &App) -> Hsla {
    let theme = cx.theme();
    if theme.is_dark() {
        gpui_kit::white().opacity(0.09)
    } else {
        theme.border.opacity(0.9)
    }
}

/// Elevated card border on pointer hover, visually distinct from keyboard focus (`theme.ring`).
pub(crate) fn card_hover_border(cx: &App) -> Hsla {
    let theme = cx.theme();
    theme.foreground.opacity(if theme.is_dark() { 0.22 } else { 0.18 })
}

/// Layered resting shadow (and dark-mode top specular catchlight) for cards,
/// calibrated to GPUI's gaussian sigma blur radius.
pub(crate) fn card_shadow(cx: &App) -> Vec<BoxShadow> {
    if cx.theme().is_dark() {
        vec![
            BoxShadow::new(px(0.), px(1.), gpui_kit::white().opacity(0.06)).inset(),
            BoxShadow::new(px(0.), px(1.), gpui_kit::black().opacity(0.18)).blur_radius(px(2.)),
        ]
    } else {
        vec![BoxShadow::new(px(0.), px(1.), gpui_kit::black().opacity(0.04)).blur_radius(px(1.5))]
    }
}

/// Subtle elevation shift on card hover.
pub(crate) fn card_hover_shadow(cx: &App) -> Vec<BoxShadow> {
    if cx.theme().is_dark() {
        vec![
            BoxShadow::new(px(0.), px(1.), gpui_kit::white().opacity(0.10)).inset(),
            BoxShadow::new(px(0.), px(2.), gpui_kit::black().opacity(0.26)).blur_radius(px(4.5)),
        ]
    } else {
        vec![BoxShadow::new(px(0.), px(2.), gpui_kit::black().opacity(0.07)).blur_radius(px(4.))]
    }
}

/// Immediate pointer-down wash for custom list rows, tabs, and pills.
pub(crate) fn active_wash(cx: &App) -> Hsla {
    let theme = cx.theme();
    theme.foreground.opacity(if theme.is_dark() { 0.12 } else { 0.08 })
}

/// Immediate pointer-down surface for selected rows, pins, and nav items,
/// preserving the active tint while giving crisp tactile press feedback.
pub(crate) fn active_selected_bg(cx: &App) -> Hsla {
    cx.theme().list_active.blend(active_wash(cx))
}

/// Immediate pointer-down surface for dashboard cards.
pub(crate) fn active_card_bg(cx: &App) -> Hsla {
    let theme = cx.theme();
    if theme.is_dark() {
        theme.background.lighten(1.0).lighten(0.35)
    } else {
        theme.background.darken(0.05)
    }
}

/// Light scrim behind contextual right-side drawers so workspace context stays visible.
pub(crate) fn drawer_scrim(cx: &App) -> Hsla {
    hsla(0., 0., 0., if cx.theme().is_dark() { 0.24 } else { 0.16 })
}

/// Horizontal drop shadow separating right-side drawers from workspace content,
/// attenuated by `opacity` (pass `progress.powi(3)` on translucent frames so
/// uncomposited shadows do not bleed through while fading).
pub(crate) fn drawer_shadow(opacity: f32, cx: &App) -> Vec<BoxShadow> {
    let alpha = (if cx.theme().is_dark() { 0.42 } else { 0.14 }) * opacity.clamp(0., 1.);
    vec![BoxShadow::new(px(-8.), px(0.), gpui_kit::black().opacity(alpha)).blur_radius(px(28.))]
}

/// Crisp floating surface border, brighter on dark backgrounds.
pub(crate) fn overlay_border(cx: &App) -> Hsla {
    if cx.theme().is_dark() {
        gpui_kit::white().opacity(0.13)
    } else {
        cx.theme().border
    }
}

/// OpenType `tnum` feature for aligned, jitter-free dynamic numeric readouts.
pub(crate) fn tabular_nums() -> FontFeatures {
    static TABULAR: LazyLock<FontFeatures> = LazyLock::new(crate::this_build::tabular_nums);
    TABULAR.clone()
}

/// Computes a `rem`-scaled modal width clamped to `[min_px, max_px]` and the
/// window viewport width (leaving `32px` horizontal breathing room, minimum `360px`).
pub(crate) fn modal_width(preferred_rems: f32, min_px: f32, max_px: f32, window: &Window, cx: &App) -> Pixels {
    let rem = cx.theme().font_size;
    let avail = (window.bounds().size.width - px(32.)).max(px(360.));
    rems(preferred_rems)
        .to_pixels(rem)
        .clamp(px(min_px), px(max_px))
        .min(avail)
}

/// Computes a `rem`-scaled right-side drawer width clamped to `[min_px, max_px]`
/// and the window viewport width (leaving `48px` horizontal breathing room, minimum `320px`).
pub(crate) fn drawer_width(preferred_rems: f32, min_px: f32, max_px: f32, window: &Window, cx: &App) -> Pixels {
    let rem = cx.theme().font_size;
    let avail = (window.bounds().size.width - px(48.)).max(px(320.));
    rems(preferred_rems)
        .to_pixels(rem)
        .clamp(px(min_px), px(max_px))
        .min(avail)
}

/// Standard modal dialog presentation (`FadeSlide`, crisp border in dark mode).
pub(crate) fn standard_dialog(dialog: Dialog, cx: &App) -> Dialog {
    use gpui_kit::Styled as _;
    dialog
        .entrance(DialogEntrance::FadeSlide)
        .border_color(overlay_border(cx))
}

/// Instant command-palette presentation (`Fade`, minimal latency).
pub(crate) fn instant_dialog(dialog: Dialog, cx: &App) -> Dialog {
    use gpui_kit::Styled as _;
    dialog.entrance(DialogEntrance::Fade).border_color(overlay_border(cx))
}

/// Standard alert dialog presentation (`FadeSlide`, crisp border in dark mode).
pub(crate) fn standard_alert(alert: AlertDialog, cx: &App) -> AlertDialog {
    use gpui_kit::Styled as _;
    alert
        .entrance(DialogEntrance::FadeSlide)
        .border_color(overlay_border(cx))
}

/// Single-button dismissal footer that keeps `DialogClose` compact and right-aligned
/// (`DialogClose` renders `div().size_full()`, which otherwise stretches 100% across `DialogFooter`).
pub(crate) fn dialog_close_footer(label: impl Into<SharedString>) -> DialogFooter {
    let label = label.into();
    DialogFooter::new().child(
        div()
            .flex_none()
            .child(DialogClose::new().trigger(move |button| button.label(label))),
    )
}

/// Computes horizontal `(before, after)` parting margin targets around a
/// pending drag-insertion `drop_gap` (`0..=count`) in a reorderable strip.
pub(crate) fn drag_part_targets(index: usize, count: usize, drop_gap: Option<usize>) -> (Pixels, Pixels) {
    let Some(gap) = drop_gap else {
        return (px(0.), px(0.));
    };
    let before = if index == gap {
        if gap == 0 { px(10.) } else { px(6.) }
    } else {
        px(0.)
    };
    let after = if index + 1 == gap {
        if gap == count { px(10.) } else { px(6.) }
    } else {
        px(0.)
    };
    (before, after)
}

/// Animates horizontal `(before, after)` parting margins with `spring_control`.
pub(crate) fn drag_part_offsets(
    key_prefix: &str,
    id: &cyberapi_core::ItemId,
    targets: (Pixels, Pixels),
    window: &mut Window,
    cx: &mut App,
) -> (Pixels, Pixels) {
    let policy = cx.theme().motion.spring_control.with_epsilon(0.1);
    let key: SharedString = format!("{key_prefix}-{id}").into();
    let before = spring((key.clone(), "before"), targets.0, policy, window, cx);
    let after = spring((key, "after"), targets.1, policy, window, cx);
    (before, after)
}

/// Computes `(fade_left, fade_right)` flags for a horizontal scroll container.
pub(crate) fn horizontal_edge_fade_flags(offset_x: Pixels, max_x: Pixels, overflowing: bool) -> (bool, bool) {
    let fade_left = offset_x < px(-0.5);
    let fade_right = (overflowing || max_x > px(0.5)) && (max_x + offset_x > px(0.5));
    (fade_left, fade_right)
}

/// Returns `(fade_left, fade_right)` by reading `scroll` offsets (recording
/// dependency invalidation on scroll).
pub(crate) fn horizontal_edge_fades(scroll: &ScrollHandle, overflowing: bool) -> (bool, bool) {
    horizontal_edge_fade_flags(scroll.offset().x, scroll.max_offset().x, overflowing)
}

/// Non-interactive gradient mask softening clipped edges on horizontal scroll rows.
pub(crate) fn edge_fade_mask(edge_color: Hsla, leading: bool, width: Pixels) -> Div {
    let (from, to) = if leading {
        (edge_color, edge_color.opacity(0.))
    } else {
        (edge_color.opacity(0.), edge_color)
    };
    let overlay = div().absolute().top_0().bottom_0().w(width).bg(linear_gradient(
        90.,
        linear_color_stop(from, 0.),
        linear_color_stop(to, 1.),
    ));
    if leading { overlay.left_0() } else { overlay.right_0() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_part_targets_open_leading_middle_and_trailing_gaps() {
        assert_eq!(drag_part_targets(0, 3, None), (px(0.), px(0.)));
        assert_eq!(drag_part_targets(0, 3, Some(0)), (px(10.), px(0.)));
        assert_eq!(drag_part_targets(1, 3, Some(0)), (px(0.), px(0.)));

        assert_eq!(drag_part_targets(0, 3, Some(1)), (px(0.), px(6.)));
        assert_eq!(drag_part_targets(1, 3, Some(1)), (px(6.), px(0.)));
        assert_eq!(drag_part_targets(2, 3, Some(1)), (px(0.), px(0.)));

        assert_eq!(drag_part_targets(2, 3, Some(3)), (px(0.), px(10.)));
    }

    #[test]
    fn horizontal_edge_fade_flags_cover_all_scroll_positions() {
        assert_eq!(horizontal_edge_fade_flags(px(0.), px(0.), false), (false, false));
        assert_eq!(horizontal_edge_fade_flags(px(0.), px(120.), true), (false, true));
        assert_eq!(horizontal_edge_fade_flags(px(-60.), px(120.), true), (true, true));
        assert_eq!(horizontal_edge_fade_flags(px(-120.), px(120.), true), (true, false));
    }

    #[gpui_kit::test]
    async fn dialog_close_footer_button_is_compact_and_matches_form_control_height(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::component::Root;
        use gpui_kit::component::WindowExt as _;
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{AnyWindowHandle, AppContext as _, Context, IntoElement, Render, size};

        struct BlankHost;
        impl Render for BlankHost {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full()
            }
        }

        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let handle: AnyWindowHandle = cx
            .open_window(size(px(640.), px(480.)), |window, cx| {
                Root::new(cx.new(|_| BlankHost), window, cx)
            })
            .into();
        cx.update_window(handle, |_, window, cx| {
            window.open_dialog(cx, |dialog, _, cx| {
                standard_dialog(dialog, cx)
                    .title("Test Dialog")
                    .w(px(520.))
                    .child(div().child("Body"))
                    .footer(dialog_close_footer("Close"))
            });
            window.render_frame(cx);
            window.render_frame(cx);
            let surface = window.find("surface");
            let footer_close = window
                .within("gpui_component::dialog::footer::DialogFooter")
                .find("close");
            let bounds = footer_close.bounds();
            let rem = cx.theme().font_size;
            assert!(
                bounds.size.width < px(160.),
                "expected compact footer close button, got {bounds:?}"
            );
            assert!(
                bounds.left() > surface.bounds().left() + surface.bounds().size.width / 2.,
                "expected right-aligned close button inside {:?}, got {bounds:?}",
                surface.bounds()
            );
            assert_eq!(
                bounds.size.height,
                FORM_CONTROL_HEIGHT.to_pixels(rem),
                "expected height matching FORM_CONTROL_HEIGHT (2.0 * rem), got {bounds:?}"
            );
            window
                .within("gpui_component::dialog::footer::DialogFooter")
                .click("close", cx);
            assert!(!window.has_active_dialog(cx));
        })
        .expect("verify dialog_close_footer geometry");
    }

    #[gpui_kit::test]
    async fn modal_width_scales_in_rems_and_clamps_to_bounds_and_narrow_viewports(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::component::{Root, Theme};
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{AnyWindowHandle, AppContext as _, Context, IntoElement, Render, size};

        struct BlankHost;
        impl Render for BlankHost {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full()
            }
        }

        cx.update(|cx| {
            gpui_kit::init(cx);
            Theme::update(cx, |theme| theme.font_size = px(14.));
        });
        let handle: AnyWindowHandle = cx
            .open_window(size(px(1280.), px(820.)), |window, cx| {
                window.set_rem_size(px(14.));
                Root::new(cx.new(|_| BlankHost), window, cx)
            })
            .into();

        // 1280x820 @ 14px: scales smoothly in rems within [min_px, max_px].
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(modal_width(56., 640., 920., window, cx), px(784.));
            assert_eq!(modal_width(45.5, 520., 820., window, cx), px(637.));
            assert_eq!(modal_width(37., 440., 680., window, cx), px(518.));
        })
        .expect("1280x820 at 14px");

        // 1280x820 @ 18px: expands up to max_px without exceeding viewport.
        cx.update(|cx| {
            Theme::update(cx, |theme| theme.font_size = px(18.));
        });
        cx.update_window(handle, |_, window, cx| {
            window.set_rem_size(px(18.));
            window.render_frame(cx);
            assert_eq!(modal_width(56., 640., 920., window, cx), px(920.));
            assert_eq!(modal_width(45.5, 520., 820., window, cx), px(819.));
            assert_eq!(modal_width(37., 440., 680., window, cx), px(666.));
        })
        .expect("1280x820 at 18px");

        // 900x600 @ 18px: large modals clamp to viewport - 32px (868px), while smaller ones keep rem width.
        cx.update_window(handle, |_, window, cx| {
            window.resize(size(px(900.), px(600.)));
            window.render_frame(cx);
            assert_eq!(modal_width(56., 640., 920., window, cx), px(868.));
            assert_eq!(modal_width(54., 620., 900., window, cx), px(868.));
            assert_eq!(modal_width(45.5, 520., 820., window, cx), px(819.));
        })
        .expect("900x600 at 18px");

        // Ultra-narrow viewport floors available width at 360px.
        cx.update_window(handle, |_, window, cx| {
            window.resize(size(px(340.), px(600.)));
            window.render_frame(cx);
            assert_eq!(modal_width(45.5, 520., 820., window, cx), px(360.));
        })
        .expect("340x600 floor");
    }

    #[gpui_kit::test]
    async fn drawer_width_scales_in_rems_and_clamps_to_viewport(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::component::{Root, Theme};
        use gpui_kit::test::TestWindowExt as _;
        use gpui_kit::{AnyWindowHandle, AppContext as _, Context, IntoElement, Render, size};

        struct BlankHost;
        impl Render for BlankHost {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full()
            }
        }

        cx.update(|cx| {
            gpui_kit::init(cx);
            Theme::update(cx, |theme| theme.font_size = px(14.));
        });
        let handle: AnyWindowHandle = cx
            .open_window(size(px(1280.), px(820.)), |window, cx| {
                window.set_rem_size(px(14.));
                Root::new(cx.new(|_| BlankHost), window, cx)
            })
            .into();

        let near = |actual: Pixels, expected: f32| {
            assert!(
                (actual - px(expected)).abs() < px(0.1),
                "expected ~{expected}px, got {actual:?}"
            );
        };

        // 1280x820 @ 14px: scales cleanly in rems within [min_px, max_px].
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            near(drawer_width(37.15, 480., 700., window, cx), 520.1);
            near(drawer_width(45.7, 560., 840., window, cx), 639.8);
            assert_eq!(drawer_width(30., 380., 580., window, cx), px(420.));
        })
        .expect("1280x820 at 14px");

        // 1280x820 @ 18px: expands up to max_px without exceeding viewport - 48px.
        cx.update(|cx| {
            Theme::update(cx, |theme| theme.font_size = px(18.));
        });
        cx.update_window(handle, |_, window, cx| {
            window.set_rem_size(px(18.));
            window.render_frame(cx);
            near(drawer_width(37.15, 480., 700., window, cx), 668.7);
            near(drawer_width(54.3, 640., 980., window, cx), 977.4);
            assert_eq!(drawer_width(30., 380., 580., window, cx), px(540.));
        })
        .expect("1280x820 at 18px");

        // 900x600 @ 18px: large drawers clamp to viewport - 48px (852px).
        cx.update_window(handle, |_, window, cx| {
            window.resize(size(px(900.), px(600.)));
            window.render_frame(cx);
            assert_eq!(drawer_width(54.3, 640., 980., window, cx), px(852.));
            assert_eq!(drawer_width(55.7, 640., 1000., window, cx), px(852.));
            near(drawer_width(37.15, 480., 700., window, cx), 668.7);
        })
        .expect("900x600 at 18px");
    }
}
