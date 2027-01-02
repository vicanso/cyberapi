//! H3: Rendering sections and confirmation views for [`super::AiActionDialog`].

use super::AiActionDialog;
use super::prompt::{ActionKind, CandidateAssertion, describe_assertion};
use crate::states::ApiState;
use crate::views::design;
use crate::views::workspace::ai_stream_view;
use cyberapi_core::assertions::Assertion;
use cyberapi_core::format;
use gpui_kit::base::motion::{MotionReveal, spring};
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::component::{
    ActiveTheme as _, ColorName, Disableable as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Window, div, px, rems,
};
use rust_i18n::t;
use serde_json::Value;

impl AiActionDialog {
    pub(super) fn render_header(&self, cx: &App) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let kind_label = if self.route.is_server() {
            t!("ai.route_server")
        } else {
            t!("ai.route_local")
        }
        .to_string();
        let target = self.route.target_display();
        let model = self.route.model().to_string();

        v_flex()
            .gap_1p5()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .child(Tag::color(ColorName::Blue).small().child(kind_label))
                    .when(!model.is_empty(), |row| {
                        row.child(Tag::color(ColorName::Gray).small().child(model))
                    })
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_xs()
                            .text_color(muted)
                            .child(crate::views::ellipsis_text(target)),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(t!("ai.masked_notice").to_string()),
            )
            .children(self.prepared.body_truncated_from.map(|bytes| {
                Alert::warning(
                    "ai-body-truncated",
                    t!("ai.truncated_notice", bytes = bytes).to_string(),
                )
            }))
            .into_any_element()
    }

    pub(super) fn render_preview(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, muted, hover) = (theme.border, theme.muted_foreground, theme.accent);
        let wash = design::active_wash(cx);
        let bytes = self.prepared.preview_text().len();
        let icon = if self.preview_open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let target = if self.preview_open { 1.0_f32 } else { 0.0_f32 };
        let raw_progress = spring("ai-preview-reveal", target, theme.motion.spring_control, window, cx).clamp(0.0, 1.0);
        let progress = if self.preview_open {
            raw_progress.max(f32::MIN_POSITIVE)
        } else {
            raw_progress
        };
        let editor = div()
            .w_full()
            .h(px(145.))
            .border_t_1()
            .border_color(border)
            .opacity(progress)
            .child(
                Editor::new(&self.preview_editor)
                    .w_full()
                    .h_full()
                    .bordered(false)
                    .readonly(true),
            )
            .into_any_element();

        v_flex()
            .w_full()
            .border_1()
            .border_color(border)
            .rounded_md()
            .overflow_hidden()
            .child(
                h_flex()
                    .id("ai-preview-toggle")
                    .px_2p5()
                    .py_1p5()
                    .gap_1p5()
                    .items_center()
                    .hover(move |style| style.bg(hover))
                    .active(move |style| style.bg(wash))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.preview_open = !this.preview_open;
                        cx.notify();
                    }))
                    .child(Icon::new(icon).xsmall().text_color(muted))
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .font_features(design::tabular_nums())
                            .child(t!("ai.preview_toggle", bytes = bytes).to_string()),
                    ),
            )
            .child(MotionReveal::new("ai-preview-reveal-mask", progress, editor))
            .into_any_element()
    }

    pub(super) fn render_controls(&self, cx: &mut Context<Self>) -> AnyElement {
        let has_attempt = self.latest_progress.is_some() || !self.raw_content.is_empty();
        let run_label = if has_attempt {
            t!("ai.regenerate")
        } else {
            t!("ai.generate")
        }
        .to_string();
        let metrics = self
            .latest_progress
            .as_ref()
            .map(|p| ai_stream_view::format_metrics(&p.summary, p.head_wait_ms))
            .unwrap_or_default();
        let can_start = self.can_start(cx);
        let muted = cx.theme().muted_foreground;

        v_flex()
            .gap_1()
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Button::new("ai-run-generate")
                                    .primary()
                                    .icon(gpui_kit::assets::IconName::WandSparkles)
                                    .label(run_label)
                                    .disabled(!can_start)
                                    .on_click(cx.listener(|this, _, window, cx| this.start_generation(window, cx))),
                            )
                            .when(self.streaming, |row| {
                                row.child(
                                    Button::new("ai-run-stop")
                                        .danger()
                                        .label(t!("ai.stop").to_string())
                                        .on_click(cx.listener(|this, _, window, cx| this.stop_generation(window, cx))),
                                )
                                .child(Spinner::new().small())
                                .child(div().text_xs().text_color(muted).child(t!("ai.generating").to_string()))
                            }),
                    )
                    .child(
                        h_flex().gap_1p5().items_center().flex_wrap().children(
                            metrics
                                .into_iter()
                                .map(|m| Tag::color(ColorName::Gray).small().child(m)),
                        ),
                    ),
            )
            .when(!can_start && !self.streaming, |col| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(t!("ai.script_need_instruction").to_string()),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_output(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);

        if let Some(error) = &self.error {
            return Alert::error("ai-action-error", error.clone()).into_any_element();
        }
        if !self.streaming && self.raw_content.trim().is_empty() {
            return div()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(border)
                .text_xs()
                .text_color(muted)
                .child(t!("ai.no_output_yet").to_string())
                .into_any_element();
        }

        match &self.kind {
            ActionKind::Assertions { api, candidates, .. } => self.render_assertions_output(api, candidates, cx),
            ActionKind::Script {
                on_apply,
                result_editor,
                ..
            } => self.render_script_output(on_apply, result_editor, cx),
            ActionKind::SampleBody {
                on_apply,
                result_editor,
                ..
            } => self.render_body_output(on_apply, result_editor, cx),
            ActionKind::Explain { .. } => render_explain_output(&self.raw_content, border),
        }
    }

    fn render_assertions_output(
        &self,
        api: &Entity<ApiState>,
        candidates: &[CandidateAssertion],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let border = theme.border;
        if self.streaming {
            return div()
                .id("ai-assertions-streaming")
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(border)
                .max_h(px(220.))
                .overflow_y_scrollbar()
                .child(
                    div()
                        .text_xs()
                        .font_family(theme.mono_font_family.clone())
                        .child(self.raw_content.clone()),
                )
                .into_any_element();
        }
        if candidates.is_empty() {
            return Alert::warning("ai-assertions-empty", t!("ai.assertions_empty").to_string()).into_any_element();
        }
        let selected_count = candidates.iter().filter(|c| c.checked).count();
        let picked: Vec<Assertion> = candidates
            .iter()
            .filter(|c| c.checked)
            .map(|c| c.assertion.clone())
            .collect();
        let api = api.clone();

        v_flex()
            .gap_2()
            .child(
                v_flex()
                    .id("ai-assertions-candidates")
                    .border_1()
                    .border_color(border)
                    .rounded_md()
                    .max_h(px(220.))
                    .overflow_y_scrollbar()
                    .children(candidates.iter().enumerate().map(|(index, item)| {
                        let badge = match item.passed {
                            Some(true) => Tag::color(ColorName::Green)
                                .small()
                                .child(t!("ai.assert_pass").to_string()),
                            Some(false) => Tag::color(ColorName::Amber)
                                .small()
                                .child(t!("ai.assert_fail").to_string()),
                            None => Tag::color(ColorName::Gray)
                                .small()
                                .child(t!("ai.assert_untested").to_string()),
                        };
                        h_flex()
                            .min_w_0()
                            .overflow_hidden()
                            .px_2p5()
                            .py_1p5()
                            .gap_2()
                            .items_center()
                            .border_b_1()
                            .border_color(border.opacity(0.5))
                            .child(Checkbox::new(("ai-assert-pick", index)).checked(item.checked).on_click(
                                cx.listener(move |this, checked: &bool, _, cx| {
                                    if let ActionKind::Assertions { candidates, .. } = &mut this.kind
                                        && let Some(row) = candidates.get_mut(index)
                                    {
                                        row.checked = *checked;
                                        cx.notify();
                                    }
                                }),
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_xs()
                                    .child(crate::views::ellipsis_text(describe_assertion(&item.assertion))),
                            )
                            .child(div().flex_none().child(badge))
                    })),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("ai-apply-assertions")
                        .primary()
                        .disabled(selected_count == 0)
                        .label(t!("ai.add_assertions", count = selected_count).to_string())
                        .on_click(move |_, window, cx| {
                            api.update(cx, |api, cx| api.add_assertions(picked.clone(), cx));
                            window.close_dialog(cx);
                        }),
                ),
            )
            .into_any_element()
    }

    fn render_script_output(
        &self,
        on_apply: &super::ApplyTextCallback,
        result_editor: &Entity<EditorState>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let on_apply = on_apply.clone();
        let editor = result_editor.clone();
        v_flex()
            .gap_2()
            .child(
                div()
                    .w_full()
                    .h(px(210.))
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded_md()
                    .overflow_hidden()
                    .child(Editor::new(result_editor).w_full().h_full().bordered(false)),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("ai-apply-script")
                        .primary()
                        .disabled(self.streaming)
                        .label(t!("ai.apply_script").to_string())
                        .on_click(move |_, window, cx| {
                            let code = editor.read(cx).value().to_string();
                            on_apply(code, window, cx);
                            window.close_dialog(cx);
                        }),
                ),
            )
            .into_any_element()
    }

    fn render_body_output(
        &self,
        on_apply: &super::ApplyTextCallback,
        result_editor: &Entity<EditorState>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let raw = result_editor.read(cx).value().to_string();
        let valid = serde_json::from_str::<Value>(&raw).ok();
        let on_apply = on_apply.clone();

        v_flex()
            .gap_2()
            .child(
                div()
                    .w_full()
                    .h(px(210.))
                    .border_1()
                    .border_color(theme.border)
                    .rounded_md()
                    .overflow_hidden()
                    .child(Editor::new(result_editor).w_full().h_full().bordered(false)),
            )
            .when(!self.streaming && valid.is_none(), |col| {
                col.child(
                    div()
                        .text_xs()
                        .text_color(theme.warning)
                        .child(t!("ai.invalid_json_hint").to_string()),
                )
            })
            .child(
                h_flex().justify_end().child(
                    Button::new("ai-apply-body")
                        .primary()
                        .disabled(self.streaming || valid.is_none())
                        .label(t!("ai.replace_body").to_string())
                        .on_click(move |_, window, cx| {
                            if let Some(val) = valid.as_ref() {
                                on_apply(format::json(val), window, cx);
                                window.close_dialog(cx);
                            }
                        }),
                ),
            )
            .into_any_element()
    }
}

fn render_explain_output(raw_content: &str, border: gpui_kit::Hsla) -> AnyElement {
    let style = TextViewStyle::default()
        .paragraph_gap(rems(0.45))
        .heading_font_size(|level, _| match level {
            1 => px(16.),
            2 => px(15.),
            _ => px(14.),
        });
    let copied = raw_content.to_string();
    v_flex()
        .gap_2()
        .child(
            div()
                .id("ai-explain-scroll")
                .w_full()
                .h(px(240.))
                .p_2p5()
                .rounded_md()
                .border_1()
                .border_color(border)
                .overflow_y_scrollbar()
                .child(TextView::markdown("ai-explain-markdown", raw_content.to_string()).style(style)),
        )
        .child(
            h_flex().justify_end().child(
                Button::new("ai-copy-explain")
                    .outline()
                    .icon(IconName::Copy)
                    .label(t!("common.copy").to_string())
                    .on_click(move |_, window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                        window.push_notification(Notification::success(t!("common.copied").to_string()), cx);
                    }),
            ),
        )
        .into_any_element()
}
