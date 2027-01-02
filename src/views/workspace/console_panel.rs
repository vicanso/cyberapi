//! A5: Script `console.*` output viewer and pre-request script error card
//! rendered inside [`super::response_panel::ResponsePanel`].

use super::scripts_editor::scope_label;
use crate::states::ApiState;
use cyberapi_core::script::{ScriptLogEntry, ScriptLogLevel};
use cyberapi_service::PreScriptFailure;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{
    ActiveTheme as _, ColorName, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, WindowExt as _,
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Styled as _, Subscription, Window, div, rems,
};
use rust_i18n::t;

/// Panel displaying chronological, already secret-masked script console logs
/// captured during pre-request and post-response script runs.
pub(super) struct ConsolePanel {
    api: Entity<ApiState>,
    issues_only: bool,
    _observe: Subscription,
}

impl ConsolePanel {
    pub(super) fn new(api: Entity<ApiState>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&api, |_, _, cx| cx.notify());
        Self {
            api,
            issues_only: false,
            _observe: observe,
        }
    }
}

fn level_color(level: ScriptLogLevel) -> ColorName {
    match level {
        ScriptLogLevel::Log | ScriptLogLevel::Debug => ColorName::Gray,
        ScriptLogLevel::Info => ColorName::Blue,
        ScriptLogLevel::Warn => ColorName::Amber,
        ScriptLogLevel::Error => ColorName::Red,
    }
}

fn format_logs_for_clipboard(logs: &[&ScriptLogEntry]) -> String {
    let mut out = String::new();
    for entry in logs {
        let line = format!(
            "[{}] [{}] +{}ms {}\n",
            entry.level.as_str(),
            scope_label(&entry.scope),
            entry.elapsed_ms,
            entry.message
        );
        out.push_str(&line);
    }
    out
}

fn truncated_stack(stack: &str) -> String {
    let lines: Vec<&str> = stack.lines().take(6).collect();
    let mut joined = lines.join("\n");
    if joined.len() > 512 {
        let boundary = joined.floor_char_boundary(512);
        joined.truncate(boundary);
        joined.push('…');
    } else if stack.lines().count() > 6 {
        joined.push_str("\n…");
    }
    joined
}

/// Action callback used to switch straight to the Console tab from an error card.
pub(super) type OpenConsoleAction = (&'static str, Box<dyn Fn(&mut Window, &mut App) + 'static>);

/// Renders a prominent error card explaining a failed pre-request script.
pub(super) fn render_pre_script_error(
    failure: &PreScriptFailure,
    open_console_id: Option<OpenConsoleAction>,
    explain_action: Option<OpenConsoleAction>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (danger, muted, foreground, mono) = (
        theme.danger,
        theme.muted_foreground,
        theme.foreground,
        theme.mono_font_family.clone(),
    );
    let err = &failure.error;
    let title = t!("scripts.pre_error_title", scope = scope_label(&err.scope)).to_string();
    let location = match (err.line, err.column) {
        (Some(line), Some(col)) => Some(t!("scripts.error_location", line = line, col = col).to_string()),
        (Some(line), None) => Some(t!("scripts.error_line", line = line).to_string()),
        _ => None,
    };
    let stack = err
        .stack
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(truncated_stack);

    v_flex()
        .gap_1p5()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(danger.opacity(0.6))
        .bg(danger.opacity(0.08))
        .child(
            h_flex()
                .justify_between()
                .items_center()
                .gap_2()
                .child(
                    h_flex()
                        .gap_1p5()
                        .items_center()
                        .min_w_0()
                        .child(Icon::new(IconName::CircleAlert).small().text_color(danger))
                        .child(div().text_sm().font_semibold().text_color(danger).child(title))
                        .when_some(location, |row, loc| {
                            row.child(div().text_xs().text_color(muted).child(loc))
                        }),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .when_some(explain_action, |actions, (id, on_click)| {
                            actions.child(
                                crate::views::design::compact_button(Button::new(id).ghost())
                                    .icon(gpui_kit::assets::IconName::WandSparkles)
                                    .label(t!("ai.explain_error").to_string())
                                    .on_click(move |_, window, cx| on_click(window, cx)),
                            )
                        })
                        .when_some(open_console_id, |actions, (id, on_click)| {
                            actions.child(
                                crate::views::design::compact_button(Button::new(id).ghost())
                                    .label(t!("console.open_logs").to_string())
                                    .on_click(move |_, window, cx| on_click(window, cx)),
                            )
                        }),
                ),
        )
        .child(
            div()
                .text_xs()
                .font_family(mono.clone())
                .text_color(foreground)
                .child(err.message.clone()),
        )
        .when_some(stack, |card, stack| {
            card.child(div().text_xs().font_family(mono).text_color(muted).child(stack))
        })
        .into_any_element()
}

impl ConsolePanel {
    fn render_toolbar(
        &self,
        has_any: bool,
        has_visible: bool,
        clipboard_text: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let border = cx.theme().border;
        h_flex()
            .px_3()
            .py_1p5()
            .justify_between()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(border)
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(
                        crate::views::design::compact_button(Button::new("console-filter-all"))
                            .when(!self.issues_only, |button| button.primary())
                            .when(self.issues_only, |button| button.ghost())
                            .label(t!("console.filter_all").to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.issues_only = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        crate::views::design::compact_button(Button::new("console-filter-issues"))
                            .when(self.issues_only, |button| button.primary())
                            .when(!self.issues_only, |button| button.ghost())
                            .label(t!("console.filter_issues").to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.issues_only = true;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(
                        crate::views::design::compact_button(Button::new("console-copy-all").ghost())
                            .icon(IconName::Copy)
                            .label(t!("console.copy_all").to_string())
                            .disabled(!has_visible)
                            .on_click(move |_, window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(clipboard_text.clone()));
                                window.push_notification(Notification::success(t!("common.copied").to_string()), cx);
                            }),
                    )
                    .child(
                        crate::views::design::compact_button(Button::new("console-clear").ghost())
                            .icon(gpui_kit::assets::IconName::Trash)
                            .label(t!("console.clear").to_string())
                            .disabled(!has_any)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.api.update(cx, |api, cx| api.clear_console_logs(cx));
                            })),
                    ),
            )
            .into_any_element()
    }
}

impl Render for ConsolePanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted, foreground, danger, warning, mono) = (
            theme.border,
            theme.muted_foreground,
            theme.foreground,
            theme.danger,
            theme.warning,
            theme.mono_font_family.clone(),
        );
        let all_logs = self.api.read(cx).console_logs().to_vec();
        let visible: Vec<&ScriptLogEntry> = all_logs
            .iter()
            .filter(|entry| !self.issues_only || matches!(entry.level, ScriptLogLevel::Warn | ScriptLogLevel::Error))
            .collect();
        let has_any = !all_logs.is_empty();
        let clipboard_text = format_logs_for_clipboard(&visible);
        let toolbar = self.render_toolbar(has_any, !visible.is_empty(), clipboard_text, cx);

        let body: AnyElement = if visible.is_empty() {
            let empty_text = if has_any {
                t!("console.empty_filtered")
            } else {
                t!("console.empty")
            }
            .to_string();
            v_flex()
                .flex_1()
                .justify_center()
                .items_center()
                .p_6()
                .child(div().text_sm().text_color(muted).child(empty_text))
                .into_any_element()
        } else {
            let rows = visible.iter().enumerate().map(|(index, entry)| {
                let color = match entry.level {
                    ScriptLogLevel::Error => danger,
                    ScriptLogLevel::Warn => warning,
                    _ => foreground,
                };
                h_flex()
                    .id(("console-row", index))
                    .w_full()
                    .px_3()
                    .py_1p5()
                    .gap_2()
                    .items_start()
                    .border_b_1()
                    .border_color(border.opacity(0.5))
                    .text_xs()
                    .child(Tag::color(level_color(entry.level)).small().child(entry.level.as_str()))
                    .child(div().flex_none().text_color(muted).child(scope_label(&entry.scope)))
                    .child(
                        div()
                            .min_w(rems(3.6))
                            .flex_none()
                            .font_family(mono.clone())
                            .font_features(crate::views::design::tabular_nums())
                            .text_color(muted)
                            .child(format!("+{}ms", entry.elapsed_ms)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(mono.clone())
                            .text_color(color)
                            .child(entry.message.clone()),
                    )
            });
            div()
                .id("console-log-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .child(v_flex().children(rows))
                .into_any_element()
        };

        v_flex().size_full().child(toolbar).child(body)
    }
}
