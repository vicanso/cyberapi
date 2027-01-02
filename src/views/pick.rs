//! A trigger button that shows the current choice and drops a menu of all of
//! them — aligned in height, padding, border, and caret with `Select` / `Input`.

use crate::views::design::{COMPACT_CONTROL_HEIGHT, FORM_CONTROL_HEIGHT};
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::{Anchor, App, ElementId, IntoElement, Length, RenderOnce, Styled as _, Window, px, rems};
use std::rc::Rc;

type ChooseCallback<T> = Rc<dyn Fn(T, &mut Window, &mut App)>;

/// Dropdown picker trigger sharing exact tier heights and chrome with `Select`/`Input`.
#[derive(IntoElement)]
pub struct Pick<T: PartialEq + Clone + 'static> {
    id: ElementId,
    label: String,
    options: Vec<(T, String)>,
    chosen: Option<T>,
    disabled: bool,
    compact: bool,
    full_width: bool,
    min_w: Option<Length>,
    on_choose: ChooseCallback<T>,
}

impl<T: PartialEq + Clone + 'static> Pick<T> {
    /// Uses the compact tier (`1.75rem`) for dense rule rows and list-row actions.
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    /// Stretches the trigger across the full container width.
    pub fn full_width(mut self) -> Self {
        self.full_width = true;
        self
    }

    /// Overrides the default tier minimum width.
    #[allow(dead_code)]
    pub fn min_w(mut self, width: impl Into<Length>) -> Self {
        self.min_w = Some(width.into());
        self
    }
}

impl<T: PartialEq + Clone + 'static> RenderOnce for Pick<T> {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let on_choose = self.on_choose;
        let mut button = Button::new(self.id).outline();
        button = if self.compact {
            button
                .small()
                .h(COMPACT_CONTROL_HEIGHT)
                .min_h(COMPACT_CONTROL_HEIGHT)
                .px(px(8.))
        } else {
            button.h(FORM_CONTROL_HEIGHT).min_h(FORM_CONTROL_HEIGHT).px(px(10.))
        };
        button = button.border_color(cx.theme().input);
        button = if self.full_width {
            button.w_full()
        } else {
            let min_w = self.min_w.unwrap_or_else(|| {
                if self.compact {
                    rems(6.0).into()
                } else {
                    rems(7.0).into()
                }
            });
            button.min_w(min_w)
        };
        button
            .label(self.label)
            .dropdown_caret(true)
            .disabled(self.disabled)
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
                self.options.iter().fold(menu, |menu, (value, text)| {
                    let (value, on_choose) = (value.clone(), on_choose.clone());
                    let checked = self.chosen.as_ref() == Some(&value);
                    menu.item(
                        PopupMenuItem::new(text.clone())
                            .checked(checked)
                            .on_click(move |_, window, cx| on_choose(value.clone(), window, cx)),
                    )
                })
            })
    }
}

/// Builds a form-tier (`2.0rem`) picker trigger; call `.compact()` or `.full_width()` as needed.
pub fn pick<T: PartialEq + Clone + 'static>(
    id: impl Into<ElementId>,
    label: String,
    options: Vec<(T, String)>,
    chosen: Option<T>,
    disabled: bool,
    on_choose: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Pick<T> {
    Pick {
        id: id.into(),
        label,
        options,
        chosen,
        disabled,
        compact: false,
        full_width: false,
        min_w: None,
        on_choose: Rc::new(on_choose),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::design;
    use gpui_kit::assets::IconName;
    use gpui_kit::component::button::ButtonVariants as _;
    use gpui_kit::component::input::{Input, InputState};
    use gpui_kit::component::select::{Select, SelectItem, SelectState};
    use gpui_kit::component::{IndexPath, Root, Theme, h_flex, v_flex};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Context, Entity, InteractiveElement as _, ParentElement as _, Render,
        SharedString, TestAppContext, div, size,
    };

    #[derive(Clone)]
    struct TestChoice(&'static str);

    impl SelectItem for TestChoice {
        type Value = &'static str;

        fn title(&self) -> SharedString {
            self.0.into()
        }

        fn value(&self) -> &&'static str {
            &self.0
        }
    }

    struct SizingHarness {
        form_input: Entity<InputState>,
        compact_input: Entity<InputState>,
        form_select: Entity<SelectState<Vec<TestChoice>>>,
        compact_select: Entity<SelectState<Vec<TestChoice>>>,
    }

    impl Render for SizingHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            v_flex()
                .w(px(640.))
                .p_4()
                .gap_3()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(pick(
                            "form-pick",
                            "Alpha".into(),
                            vec![(0usize, "Alpha".into())],
                            Some(0),
                            false,
                            |_, _, _| {},
                        ))
                        .child(
                            pick(
                                "form-min-pick",
                                "Wide".into(),
                                vec![(0usize, "Wide".into())],
                                Some(0),
                                false,
                                |_, _, _| {},
                            )
                            .min_w(rems(10.)),
                        )
                        .child(
                            div()
                                .w(rems(8.))
                                .child(design::form_input(Input::new(&self.form_input))),
                        )
                        .child(
                            div()
                                .id("form-select-box")
                                .w(rems(8.))
                                .child(design::form_select(Select::new(&self.form_select))),
                        )
                        .child(Button::new("form-btn").outline().label("Apply")),
                )
                .child(
                    pick(
                        "form-full-pick",
                        "Full Width".into(),
                        vec![(0usize, "Full Width".into())],
                        Some(0),
                        false,
                        |_, _, _| {},
                    )
                    .full_width(),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(
                            pick(
                                "compact-pick",
                                "Compact".into(),
                                vec![(0usize, "Compact".into())],
                                Some(0),
                                false,
                                |_, _, _| {},
                            )
                            .compact(),
                        )
                        .child(
                            div()
                                .w(rems(8.))
                                .child(design::compact_input(Input::new(&self.compact_input))),
                        )
                        .child(
                            div()
                                .id("compact-select-box")
                                .w(rems(8.))
                                .child(design::compact_select(Select::new(&self.compact_select))),
                        )
                        .child(design::compact_button(Button::new("compact-btn").outline()).label("Item"))
                        .child(design::compact_icon_button(Button::new("compact-icon").ghost()).icon(IconName::Plus)),
                )
        }
    }

    #[gpui_kit::test]
    async fn two_tier_controls_align_without_clipping_across_ui_sizes(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let mut harness = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(800.), px(600.)), |window, cx| {
                let view = cx.new(|cx| SizingHarness {
                    form_input: cx.new(|cx| InputState::new(window, cx).default_value("Hello")),
                    compact_input: cx.new(|cx| InputState::new(window, cx).default_value("Tag")),
                    form_select: cx
                        .new(|cx| SelectState::new(vec![TestChoice("Auto")], Some(IndexPath::new(0)), window, cx)),
                    compact_select: cx
                        .new(|cx| SelectState::new(vec![TestChoice("JSON")], Some(IndexPath::new(0)), window, cx)),
                });
                harness = Some(view.clone());
                Root::new(view, window, cx)
            })
            .into();
        let harness = harness.expect("harness");
        cx.run_until_parked();

        for ui_px in [14.0_f32, 18.0, 12.0] {
            cx.update_window(window, |_, window, cx| {
                Theme::global_mut(cx).font_size = px(ui_px);
                window.set_rem_size(px(ui_px));
                window.render_frame(cx);

                let (form_in_id, compact_in_id, form_sel_id, compact_sel_id) = {
                    let h = harness.read(cx);
                    (
                        h.form_input.entity_id(),
                        h.compact_input.entity_id(),
                        h.form_select.entity_id(),
                        h.compact_select.entity_id(),
                    )
                };
                let form_pick_h = f32::from(window.find("form-pick").bounds().size.height);
                let form_min_b = window.find("form-min-pick").bounds();
                let form_min_h = f32::from(form_min_b.size.height);
                let form_full_b = window.find("form-full-pick").bounds();
                let form_in_h = f32::from(window.find(("input", form_in_id)).bounds().size.height);
                let form_sel_b = window.find(("select", form_sel_id)).bounds();
                let form_sel_h = f32::from(form_sel_b.size.height);
                let form_btn_h = f32::from(window.find("form-btn").bounds().size.height);

                let expected_form = 2.0 * ui_px;
                for (name, h) in [
                    ("form-pick", form_pick_h),
                    ("form-min-pick", form_min_h),
                    ("form-full-pick", f32::from(form_full_b.size.height)),
                    ("form-input", form_in_h),
                    ("form-select", form_sel_h),
                    ("form-btn", form_btn_h),
                ] {
                    assert!(
                        (h - expected_form).abs() <= 1.0,
                        "ui={ui_px}: {name} height={h}, expected ~{expected_form}"
                    );
                    assert!(
                        (h - form_pick_h).abs() <= 0.5,
                        "ui={ui_px}: {name} ({h}) diverged from form-pick ({form_pick_h})"
                    );
                }
                assert!(
                    form_min_b.size.width >= px(10.0 * ui_px) - px(1.0),
                    "ui={ui_px}: min_w pick too narrow: {form_min_b:?}"
                );
                assert!(
                    form_full_b.size.width > px(500.),
                    "ui={ui_px}: full_width pick did not stretch: {form_full_b:?}"
                );

                let compact_pick_h = f32::from(window.find("compact-pick").bounds().size.height);
                let compact_in_h = f32::from(window.find(("input", compact_in_id)).bounds().size.height);
                let compact_sel_h = f32::from(window.find(("select", compact_sel_id)).bounds().size.height);
                let compact_btn_h = f32::from(window.find("compact-btn").bounds().size.height);
                let compact_icon_b = window.find("compact-icon").bounds();

                let expected_compact = 1.75 * ui_px;
                for (name, h) in [
                    ("compact-pick", compact_pick_h),
                    ("compact-input", compact_in_h),
                    ("compact-select", compact_sel_h),
                    ("compact-btn", compact_btn_h),
                    ("compact-icon", f32::from(compact_icon_b.size.height)),
                ] {
                    assert!(
                        (h - expected_compact).abs() <= 1.0,
                        "ui={ui_px}: {name} height={h}, expected ~{expected_compact}"
                    );
                    assert!(
                        (h - compact_pick_h).abs() <= 0.5,
                        "ui={ui_px}: {name} ({h}) diverged from compact-pick ({compact_pick_h})"
                    );
                }
                assert!(
                    (f32::from(compact_icon_b.size.width) - expected_compact).abs() <= 1.0,
                    "ui={ui_px}: compact icon width={:?}, expected ~{expected_compact}",
                    compact_icon_b.size.width
                );
            })
            .expect("verify control heights");
        }
    }
}
