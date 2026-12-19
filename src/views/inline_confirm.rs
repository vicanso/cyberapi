//! A question asked inside a dialog or settings panel, not in one stacked on
//! it: revealed smoothly from the row that asked it (`MotionReveal` +
//! `spring_control`, or a fast opacity cross-fade under reduced motion).

use gpui_kit::base::motion::{MotionReveal, ReducedMotion, Transition, spring, transition};
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId,
    ParentElement as _, Pixels, Styled as _, Window, div,
};
use rust_i18n::t;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_CONFIRM_GEN: AtomicU64 = AtomicU64::new(1);

type ConfirmAction = Box<dyn Fn(&mut Window, &mut App) + 'static>;

/// `title` and `description`, with what to ask in `content` (or nothing),
/// a cancel button and one that does `ok`.
pub fn inline_confirm(
    title: String,
    description: String,
    content: Option<AnyElement>,
    ok: String,
    on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    on_ok: impl Fn(&mut Window, &mut App) + 'static,
    _cx: &App,
) -> impl IntoElement {
    InlineConfirm {
        id: ElementId::Name("inline-confirm-reveal".into()),
        title,
        description,
        content,
        ok,
        on_cancel: Some(Box::new(on_cancel)),
        on_ok: Some(Box::new(on_ok)),
    }
}

struct InlineConfirm {
    id: ElementId,
    title: String,
    description: String,
    content: Option<AnyElement>,
    ok: String,
    on_cancel: Option<ConfirmAction>,
    on_ok: Option<ConfirmAction>,
}

#[derive(Clone, Copy)]
struct ConfirmRevealState {
    generation: u64,
    primed: bool,
}

impl Element for InlineConfirm {
    type RequestLayoutState = Option<AnyElement>;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let (generation, primed) = window.with_element_state(
            global_id.expect("InlineConfirm must have an id"),
            |state: Option<ConfirmRevealState>, _| match state {
                Some(state) => ((state.generation, state.primed), state),
                None => {
                    let generation = NEXT_CONFIRM_GEN.fetch_add(1, Ordering::Relaxed);
                    let stored = ConfirmRevealState {
                        generation,
                        primed: true,
                    };
                    ((generation, false), stored)
                }
            },
        );
        let motion = cx.theme().motion.clone();
        let (reveal_progress, opacity) = if cx.reduce_motion() {
            let id = ElementId::NamedInteger("inline-confirm-fade".into(), generation);
            let policy = Transition::new(motion.duration_fast).reduced_motion(ReducedMotion::Continue);
            if !primed {
                let _ = transition(id.clone(), 0.0_f32, policy.clone(), window, cx);
            }
            let opacity = transition(id, 1.0_f32, policy, window, cx).clamp(0., 1.);
            (None, opacity)
        } else {
            let id = ElementId::NamedInteger("inline-confirm-spring".into(), generation);
            if !primed {
                // Prime at 0.0 then retarget to 1.0 in the same frame so the
                // very next frame immediately advances from 0.0 toward 1.0.
                let _ = spring(id.clone(), 0.0_f32, motion.spring_control, window, cx);
            }
            let progress = spring(id, 1.0_f32, motion.spring_control, window, cx).clamp(0., 1.);
            (Some(progress), progress)
        };

        let theme = cx.theme();
        let on_cancel = self.on_cancel.take().expect("InlineConfirm rendered once");
        let on_ok = self.on_ok.take().expect("InlineConfirm rendered once");
        let card = v_flex()
            .w_full()
            .gap_2()
            .p_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.danger)
            .opacity(opacity)
            .child(div().text_sm().font_semibold().child(self.title.clone()))
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(self.description.clone()),
            )
            .children(self.content.take())
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("inline-cancel")
                            .outline()
                            .small()
                            .label(t!("common.cancel").to_string())
                            .on_click(move |_, window, cx| on_cancel(window, cx)),
                    )
                    .child(
                        Button::new("inline-ok")
                            .small()
                            .with_variant(ButtonVariant::Danger)
                            .label(self.ok.clone())
                            .on_click(move |_, window, cx| on_ok(window, cx)),
                    ),
            );

        let mut built = match reveal_progress {
            Some(progress) => MotionReveal::new(("inline-confirm-mask", generation), progress, card.into_any_element())
                .into_any_element(),
            None => card.into_any_element(),
        };
        let layout_id = built.request_layout(window, cx);
        (layout_id, Some(built))
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        if let Some(built) = layout.as_mut() {
            built.prepaint(window, cx);
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        layout: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(built) = layout.as_mut() {
            built.paint(window, cx);
        }
    }
}
