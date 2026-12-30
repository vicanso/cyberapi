//! Window-level presentation plugin and symmetric-spring right-side drawer.
//!
//! `AppleShellPlugin` mounts cleanly onto `gpui_base::Root`:
//! 1. Synchronizes desktop `WindowBackgroundAppearance` (`Blurred` vs `Opaque`)
//!    live across windows without restarting.
//! 2. Clears `Root`'s opaque background fill when macOS vibrancy is active so
//!    translucent title bars and sidebars show native window blur.
//! 3. Hosts `SideDrawer` for contextual "browse while keeping workspace
//!    context visible" panels with symmetric horizontal enter/exit motion,
//!    light scrim dismissal, and automatic reduced-motion cross-fade fallback.

use super::design;
use gpui_kit::base::motion::{MotionStatus, ReducedMotion, Transition, spring, transition_with_status};
use gpui_kit::base::{FocusTrapElement as _, Root, RootPlugin};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _, StyledExt as _, TITLE_BAR_HEIGHT, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    ParentElement as _, Pixels, Render, SharedString, Styled as _, TestSupportExt as _, WeakFocusHandle, Window,
    WindowBackgroundAppearance, deferred, div, px,
};
use rust_i18n::t;
use std::rc::Rc;

const DRAWER_PRIORITY: usize = 9;
const MAX_TRAVEL: f32 = 360.0;
const DRAWER_SPRING_KEY: &str = "side-drawer-spring";
const DRAWER_FADE_KEY: &str = "side-drawer-fade";

type DrawerBuilder = Rc<dyn Fn(SideDrawer, &mut Window, &mut App) -> SideDrawer + 'static>;

/// Builder for a contextual right-side drawer mounted by [`open_side_drawer`].
pub struct SideDrawer {
    title: SharedString,
    width: Pixels,
    scrollable: bool,
    body: Option<AnyElement>,
    footer: Option<AnyElement>,
}

impl SideDrawer {
    fn new() -> Self {
        Self {
            title: SharedString::default(),
            width: px(520.),
            scrollable: true,
            body: None,
            footer: None,
        }
    }

    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = title.into();
        self
    }

    pub fn width(mut self, width: Pixels) -> Self {
        self.width = width;
        self
    }

    pub fn scrollable(mut self, scrollable: bool) -> Self {
        self.scrollable = scrollable;
        self
    }

    pub fn child(mut self, body: impl IntoElement) -> Self {
        self.body = Some(body.into_any_element());
        self
    }

    pub fn footer(mut self, footer: impl IntoElement) -> Self {
        self.footer = Some(footer.into_any_element());
        self
    }
}

#[derive(Clone)]
struct ActiveDrawer {
    id: usize,
    closing: bool,
    focus_handle: FocusHandle,
    previous_focus: Option<WeakFocusHandle>,
    builder: DrawerBuilder,
}

/// Window presentation plugin registered once during `launch`.
pub struct AppleShellPlugin {
    drawer: Option<ActiveDrawer>,
    next_id: usize,
    primed_spring: bool,
    primed_fade: bool,
    last_appearance: Option<WindowBackgroundAppearance>,
}

impl AppleShellPlugin {
    fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self {
            drawer: None,
            next_id: 0,
            primed_spring: false,
            primed_fade: false,
            last_appearance: None,
        }
    }

    fn entity(window: &Window, cx: &App) -> Option<Entity<Self>> {
        window.root::<Root>()??.read(cx).plugin::<Self>()
    }

    fn open<F>(&mut self, build: F, window: &mut Window, cx: &mut Context<Self>)
    where
        F: Fn(SideDrawer, &mut Window, &mut App) -> SideDrawer + 'static,
    {
        let (id, focus_handle, previous_focus) = match &self.drawer {
            Some(existing) => (
                existing.id,
                existing.focus_handle.clone(),
                existing
                    .previous_focus
                    .clone()
                    .or_else(|| window.focused(cx).map(|handle| handle.downgrade())),
            ),
            None => {
                let id = self.next_id;
                self.next_id += 1;
                self.primed_spring = false;
                self.primed_fade = false;
                (
                    id,
                    cx.focus_handle(),
                    window.focused(cx).map(|handle| handle.downgrade()),
                )
            }
        };
        focus_handle.focus(window, cx);
        self.drawer = Some(ActiveDrawer {
            id,
            closing: false,
            focus_handle: focus_handle.clone(),
            previous_focus,
            builder: Rc::new(build),
        });
        schedule_initial_focus(focus_handle, window, cx);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drawer) = self.drawer.as_mut() else {
            return;
        };
        if drawer.closing {
            return;
        }
        if drawer.focus_handle.contains_focused(window, cx) {
            let restore = drawer.previous_focus.clone().and_then(|handle| handle.upgrade());
            window.blur(cx);
            if let Some(handle) = restore {
                window.focus(&handle, cx);
            }
        }
        let instant = cx.reduce_motion() && cx.theme().motion.duration_fast.is_zero();
        if instant {
            self.drawer = None;
            self.primed_spring = false;
            self.primed_fade = false;
        } else {
            drawer.closing = true;
        }
        cx.notify();
    }
}

/// Registers [`AppleShellPlugin`] on `gpui_base::Root`. Call once after `gpui_kit::init`.
pub fn register_shell_plugin(cx: &mut App) {
    Root::register_plugin::<AppleShellPlugin>(cx, AppleShellPlugin::new);
}

/// Opens a right-side contextual drawer, or falls back to a standard dialog
/// if the host window was created without [`AppleShellPlugin`] (e.g. unit tests).
pub fn open_side_drawer(
    window: &mut Window,
    cx: &mut App,
    build: impl Fn(SideDrawer, &mut Window, &mut App) -> SideDrawer + 'static,
) {
    if let Some(plugin) = AppleShellPlugin::entity(window, cx) {
        plugin.update(cx, |this, cx| this.open(build, window, cx));
        return;
    }
    let built = Rc::new(build);
    window.open_dialog(cx, move |dialog, window, cx| {
        let drawer = built(SideDrawer::new(), window, cx);
        let mut dialog = design::standard_dialog(dialog, cx)
            .title(drawer.title)
            .w(drawer.width)
            .on_ok(|_, _, _| false);
        if let Some(body) = drawer.body {
            dialog = dialog.child(body);
        }
        if let Some(footer) = drawer.footer {
            dialog = dialog.footer(footer);
        }
        dialog
    });
}

/// Closes the active right-side drawer (or fallback dialog).
pub fn close_side_drawer(window: &mut Window, cx: &mut App) {
    if let Some(plugin) = AppleShellPlugin::entity(window, cx)
        && plugin.read(cx).drawer.is_some()
    {
        plugin.update(cx, |this, cx| this.close(window, cx));
        return;
    }
    window.close_dialog(cx);
}

/// Returns whether a right-side drawer is currently mounted and not closing.
pub fn has_active_side_drawer(window: &Window, cx: &App) -> bool {
    AppleShellPlugin::entity(window, cx)
        .is_some_and(|plugin| plugin.read(cx).drawer.as_ref().is_some_and(|drawer| !drawer.closing))
}

fn schedule_initial_focus(container: FocusHandle, window: &mut Window, cx: &mut App) {
    window.defer(cx, move |window, cx| {
        if !container.is_focused(window) {
            return;
        }
        let mut visited = Vec::new();
        window.focus_next(cx);
        while !container.contains_focused(window, cx) {
            let focused = window.focused(cx);
            if visited.contains(&focused) {
                container.focus(window, cx);
                break;
            }
            visited.push(focused);
            window.focus_next(cx);
        }
    });
}

fn schedule_removal(plugin: &Entity<AppleShellPlugin>, drawer_id: usize, window: &mut Window, cx: &mut App) {
    let plugin = plugin.clone();
    window.defer(cx, move |_, cx| {
        plugin.update(cx, |this, cx| {
            if this
                .drawer
                .as_ref()
                .is_some_and(|drawer| drawer.closing && drawer.id == drawer_id)
            {
                this.drawer = None;
                this.primed_spring = false;
                this.primed_fade = false;
                cx.notify();
            }
        });
    });
}

impl RootPlugin for AppleShellPlugin {
    fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let desired = design::window_background_appearance(cx);
        if self.last_appearance != Some(desired) {
            self.last_appearance = Some(desired);
            window.set_background_appearance(desired);
        }
    }

    fn style(&self, surface: &mut gpui_kit::Stateful<gpui_kit::Div>, _window: &mut Window, cx: &mut App) {
        if design::translucent_active(cx) {
            surface.style().background = Some(gpui_kit::transparent_black().into());
        }
    }

    fn has_open_layers(&self, _cx: &App) -> bool {
        self.drawer.is_some()
    }
}

impl Render for AppleShellPlugin {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(active) = self.drawer.clone() else {
            return div().into_any_element();
        };

        let motion = cx.theme().motion.clone();
        let target = if active.closing { 0.0_f32 } else { 1.0_f32 };
        let reduce_motion = cx.reduce_motion();
        let (progress, settled_closed) = if reduce_motion {
            let policy = Transition::new(motion.duration_fast).reduced_motion(ReducedMotion::Continue);
            if !self.primed_fade {
                let _ = transition_with_status(DRAWER_FADE_KEY, 0.0_f32, policy.clone(), window, cx);
                self.primed_fade = true;
            }
            let sample = transition_with_status(DRAWER_FADE_KEY, target, policy, window, cx);
            let progress = sample.value.clamp(0., 1.);
            let settled = active.closing
                && progress <= 0.001
                && !matches!(sample.status, MotionStatus::Delayed | MotionStatus::Running);
            (progress, settled)
        } else {
            let policy = motion.spring_move.with_epsilon(0.001);
            if !self.primed_spring {
                let _ = spring(DRAWER_SPRING_KEY, 0.0_f32, policy, window, cx);
                self.primed_spring = true;
            }
            let raw = spring(DRAWER_SPRING_KEY, target, policy, window, cx);
            let progress = raw.clamp(0., 1.);
            (progress, active.closing && raw == 0.0)
        };

        if settled_closed {
            schedule_removal(&cx.entity(), active.id, window, cx);
            return div().into_any_element();
        }

        let built = (active.builder)(SideDrawer::new(), window, cx);
        let viewport = window.viewport_size();
        let width = built.width.min((viewport.width - px(48.)).max(px(320.)));
        let travel = px(f32::from(width).min(MAX_TRAVEL));
        let offset_x = if reduce_motion {
            px(0.)
        } else {
            travel * (1. - progress)
        };

        let foreground = cx.theme().foreground;
        let border = design::overlay_border(cx);
        let surface = design::drawer_surface(cx);
        let scrim = design::drawer_scrim(cx).opacity(progress);
        let closing = active.closing;

        let panel = v_flex()
            .id(("side-drawer-panel", active.id))
            .test_support()
            .when(!closing, |panel| panel.occlude())
            .absolute()
            .top_0()
            .right(-offset_x)
            .bottom_0()
            .w(width)
            .bg(surface)
            .text_color(foreground)
            .border_l_1()
            .border_color(border)
            .shadow(design::drawer_shadow(progress.powi(3), cx))
            .opacity(progress)
            .track_focus(&active.focus_handle)
            .when(!closing, |panel| {
                panel.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            })
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if !closing && event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    close_side_drawer(window, cx);
                }
            })
            .child(
                h_flex()
                    .flex_none()
                    .h(px(44.))
                    .px_4()
                    .justify_between()
                    .items_center()
                    .border_b_1()
                    .border_color(design::subtle_hairline(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .pr_2()
                            .text_sm()
                            .font_semibold()
                            .child(crate::views::ellipsis_text(built.title)),
                    )
                    .child(
                        Button::new("side-drawer-close")
                            .ghost()
                            .small()
                            .icon(IconName::Close)
                            .tooltip(t!("common.close").to_string())
                            .on_click(|_, window, cx| close_side_drawer(window, cx)),
                    ),
            )
            .child(div().flex_1().min_h_0().overflow_hidden().map(|this| {
                let container = v_flex().size_full().p_4().gap_3();
                if built.scrollable {
                    this.child(container.overflow_y_scrollbar().children(built.body))
                } else {
                    this.child(container.overflow_hidden().children(built.body))
                }
            }))
            .when_some(built.footer, |this, footer| {
                this.child(
                    h_flex()
                        .flex_none()
                        .px_4()
                        .py_3()
                        .border_t_1()
                        .border_color(design::subtle_hairline(cx))
                        .justify_end()
                        .items_center()
                        .gap_2()
                        .child(footer),
                )
            });

        let panel = if closing {
            panel.into_any_element()
        } else {
            panel
                .focus_trap(("side-drawer-trap", active.id), &active.focus_handle)
                .into_any_element()
        };

        let overlay = div()
            .id(("side-drawer-overlay", active.id))
            .test_support()
            .overflow_hidden()
            .absolute()
            .top(TITLE_BAR_HEIGHT)
            .left_0()
            .right_0()
            .bottom_0()
            .bg(scrim)
            .when(!closing, |this| {
                this.occlude().on_mouse_down(MouseButton::Left, |_, window, cx| {
                    cx.stop_propagation();
                    close_side_drawer(window, cx);
                })
            })
            .child(panel);

        deferred(overlay).with_priority(DRAWER_PRIORITY).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::TestAppContext;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, Render, point, size};
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    struct Host {
        clicks: Rc<Cell<usize>>,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let clicks = self.clicks.clone();
            div()
                .size_full()
                .child(div().id("host-button").test_support().size(px(120.)).on_mouse_down(
                    MouseButton::Left,
                    move |_, _, _| {
                        clicks.set(clicks.get() + 1);
                    },
                ))
        }
    }

    fn setup(cx: &mut TestAppContext) -> (gpui_kit::AnyWindowHandle, Rc<Cell<usize>>) {
        let clicks = Rc::new(Cell::new(0));
        cx.update(|cx| {
            gpui_kit::init(cx);
            gpui_kit::component::Theme::update(cx, design::apply_motion_tokens);
            register_shell_plugin(cx);
        });
        let count = clicks.clone();
        let handle = cx.open_window(size(px(1000.), px(700.)), |window, cx| {
            Root::new(cx.new(|_| Host { clicks: count }), window, cx)
        });
        (handle.into(), clicks)
    }

    #[gpui_kit::test]
    async fn opens_and_closes_on_escape_scrim_interrupt_and_reduced_motion(cx: &mut TestAppContext) {
        let (window, host_clicks) = setup(cx);
        cx.update_window(window, |_, window, cx| {
            open_side_drawer(window, cx, |drawer, _, _| {
                drawer
                    .title("Shortcuts")
                    .width(px(420.))
                    .child(div().id("drawer-body").test_support().child("hello"))
            });
            window.render_frame(cx);
            assert!(has_active_side_drawer(window, cx));
            assert!(window.try_find("drawer-body").is_some());
        })
        .expect("open drawer");
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            // Escape dismisses the open drawer.
            window.press("escape", cx);
            assert!(!has_active_side_drawer(window, cx));
        })
        .expect("escape closes drawer");
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
        })
        .expect("finish exit");
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("drawer-body").is_none());
        })
        .expect("drawer unmounted after escape");

        // Clicking the left scrim dismisses the open drawer, and closing does not block background input.
        cx.update_window(window, |_, window, cx| {
            open_side_drawer(window, cx, |drawer, _, _| {
                drawer
                    .title("Recent")
                    .width(px(420.))
                    .child(div().id("drawer-scrim-test").test_support().child("hello"))
            });
            window.render_frame(cx);
            assert!(has_active_side_drawer(window, cx));
        })
        .expect("reopen drawer");
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.click_at(("side-drawer-overlay", 1usize), point(px(40.), px(120.)), cx);
            assert!(!has_active_side_drawer(window, cx));
            // Clicking background control while closing passes straight through.
            window.click("host-button", cx);
            assert_eq!(host_clicks.get(), 1);
        })
        .expect("scrim closes drawer without blocking background");

        // Reopening mid-close reverses smoothly from live position rather than jumping to 0.0.
        cx.executor().advance_clock(Duration::from_millis(80));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            let mid_x = window.find(("side-drawer-panel", 1usize)).bounds().origin.x;
            assert!(mid_x > px(580.) && mid_x < px(920.), "mid-close x={mid_x:?}");
            open_side_drawer(window, cx, |drawer, _, _| {
                drawer
                    .title("Recent")
                    .width(px(420.))
                    .child(div().id("drawer-reopened").test_support().child("back"))
            });
            window.render_frame(cx);
            assert!(has_active_side_drawer(window, cx));
            let reversed_x = window.find(("side-drawer-trap", 1usize)).bounds().origin.x;
            assert!(
                reversed_x < px(920.),
                "reopening mid-close must reverse from live position rather than resetting to offscreen ({reversed_x:?})"
            );
        })
        .expect("interrupt mid-close");
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            close_side_drawer(window, cx);
            window.render_frame(cx);
        })
        .expect("close reopened");
        cx.executor().advance_clock(Duration::from_millis(500));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
        })
        .expect("finish reopened exit");
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("drawer-reopened").is_none());
        })
        .expect("drawer unmounted after reopen close");

        // Reduced motion keeps offset_x == 0 and performs a duration_fast opacity fade instead of 0ms vanish.
        cx.update(|cx| cx.set_reduce_motion(true));
        cx.update_window(window, |_, window, cx| {
            open_side_drawer(window, cx, |drawer, _, _| {
                drawer
                    .title("Recent")
                    .width(px(520.))
                    .child(div().id("drawer-reduced").test_support().child("fade"))
            });
            window.render_frame(cx);
            assert!(has_active_side_drawer(window, cx));
            assert!(window.try_find("drawer-reduced").is_some());
        })
        .expect("reduced motion open");
        cx.executor().advance_clock(Duration::from_millis(150));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find(("side-drawer-trap", 2usize)).bounds().right(), px(1000.));
            close_side_drawer(window, cx);
            window.render_frame(cx);
            assert!(!has_active_side_drawer(window, cx));
            // Still mounted during duration_fast (110ms) cross-fade, with zero horizontal slide.
            assert!(window.try_find("drawer-reduced").is_some());
            assert_eq!(window.find(("side-drawer-panel", 2usize)).bounds().right(), px(1000.));
        })
        .expect("reduced motion mid-fade");
        cx.executor().advance_clock(Duration::from_millis(150));
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
        })
        .expect("reduced motion fade finish");
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("drawer-reduced").is_none());
        })
        .expect("reduced motion unmounted after cross-fade");
    }
}
