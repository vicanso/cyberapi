//! A13: Reusable ES module shared script editor used in Project auth & scripts
//! and Folder settings dialogs, with live export summary, outer inheritance
//! display, built-in template collision warning, and `TextPrefs` wrap tracking.

use super::scripts_editor::scope_label;
use crate::states::{AppStore, WorkspaceState};
use cyberapi_core::ai_actions::AiScriptTarget;
use cyberapi_core::script::{MAX_SCRIPT_SOURCE_BYTES, ScriptScope};
use cyberapi_core::send;
use cyberapi_core::shared_script::{ExportedFunction, parse_exports, shadowed_builtins};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState, InputEvent, TabSize};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, ColorName, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Subscription, Window, div, px, rems,
};
use rust_i18n::t;
use std::collections::HashSet;
use std::rc::Rc;

struct SharedSnippetSpec {
    key: &'static str,
    code: &'static str,
}

const SHARED_SNIPPETS: &[SharedSnippetSpec] = &[
    SharedSnippetSpec {
        key: "shared_script.snippet_sign",
        code: "export function sign(payload) {\n    return CryptoJS.HmacSHA256(String(payload ?? \"\"), \"secret\").toString(CryptoJS.enc.Hex);\n}\n",
    },
    SharedSnippetSpec {
        key: "shared_script.snippet_meta",
        code: "export function requestMeta(tag) {\n    return { tag: String(tag ?? \"default\"), ts: Date.now() };\n}\n",
    },
];

/// Project or folder ES module shared script editor.
pub(super) struct SharedScriptEditor {
    editor: Entity<EditorState>,
    scope: ScriptScope,
    inherited_outer: Vec<ExportedFunction>,
    editable: bool,
    wrap: bool,
    workspace: Option<Entity<WorkspaceState>>,
    _subscriptions: Vec<Subscription>,
}

impl SharedScriptEditor {
    pub(super) fn new(
        text: String,
        scope: ScriptScope,
        inherited_outer: Vec<ExportedFunction>,
        editable: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let app = AppStore::global(cx).state().clone();
        let wrap = app.read(cx).prefs().text.wrap;
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("javascript")
                .line_number(true)
                .soft_wrap(wrap)
                .tab_size(TabSize {
                    tab_size: 4,
                    hard_tabs: false,
                })
                .placeholder(t!("shared_script.placeholder").to_string())
                .default_value(text)
        });
        let subscriptions = vec![
            cx.subscribe_in(&editor, window, |_, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.observe_in(&app, window, |this, app, window, cx| {
                let wrap = app.read(cx).prefs().text.wrap;
                if wrap != this.wrap {
                    this.wrap = wrap;
                    this.editor.update(cx, |ed, cx| ed.set_soft_wrap(wrap, window, cx));
                    cx.notify();
                }
            }),
        ];
        Self {
            editor,
            scope,
            inherited_outer,
            editable,
            wrap,
            workspace: None,
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn with_workspace(mut self, workspace: Entity<WorkspaceState>) -> Self {
        self.workspace = Some(workspace);
        self
    }

    pub(super) fn apply_script(&mut self, code: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editable {
            return;
        }
        self.editor.update(cx, |editor, cx| {
            editor.set_value(code, window, cx);
            editor.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn value(&self, cx: &App) -> String {
        self.editor.read(cx).value().to_string()
    }

    #[cfg(test)]
    pub(super) fn set_value(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.read(cx).value() != text {
            self.editor
                .update(cx, |ed, cx| ed.set_value(text.to_string(), window, cx));
        }
        cx.notify();
    }

    fn insert_snippet(&mut self, snippet: &'static SharedSnippetSpec, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editable {
            return;
        }
        self.editor.update(cx, |editor, cx| {
            let current = editor.value().to_string();
            let next = if current.trim().is_empty() {
                snippet.code.to_string()
            } else if current.ends_with('\n') {
                format!("{current}\n{}", snippet.code)
            } else {
                format!("{current}\n\n{}", snippet.code)
            };
            editor.set_value(next, window, cx);
            editor.focus(window, cx);
        });
        cx.notify();
    }

    fn render_header(&self, exports: &[ExportedFunction], byte_len: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let summary = if exports.is_empty() {
            t!("shared_script.no_exports").to_string()
        } else {
            let list = exports
                .iter()
                .map(ExportedFunction::signature)
                .collect::<Vec<_>>()
                .join(", ");
            t!("shared_script.exports", list = list).to_string()
        };
        let too_large = byte_len > MAX_SCRIPT_SOURCE_BYTES;
        let this = cx.entity().downgrade();
        let can_ai = self.editable
            && self.workspace.as_ref().is_some_and(|ws| {
                AppStore::global(cx)
                    .ai_route_for(Some(&ws.read(cx).collection().id), cx)
                    .is_some()
            });
        let this_for_ai = this.clone();

        h_flex()
            .flex_wrap()
            .justify_between()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .flex_basis(px(0.))
                    .min_w(rems(8.))
                    .overflow_hidden()
                    .text_xs()
                    .text_color(muted)
                    .child(crate::views::ellipsis_text(summary)),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .items_center()
                    .when(too_large, |row| {
                        row.child(div().text_xs().text_color(danger).child(
                            t!("scripts.too_large", bytes = byte_len, max = MAX_SCRIPT_SOURCE_BYTES).to_string(),
                        ))
                    })
                    .when(!self.editable, |row| {
                        row.child(
                            Tag::color(ColorName::Gray)
                                .small()
                                .child(t!("scripts.read_only").to_string()),
                        )
                    })
                    .when(can_ai, |row| {
                        row.child(
                            Button::new("shared-script-ai-write")
                                .ghost()
                                .small()
                                .icon(gpui_kit::assets::IconName::WandSparkles)
                                .label(t!("ai.write_script").to_string())
                                .on_click(move |_, window, cx| {
                                    let Some(view) = this_for_ai.upgrade() else { return };
                                    let (ws, current, shared) = {
                                        let ed = view.read(cx);
                                        let Some(ws) = ed.workspace.clone() else { return };
                                        let shared =
                                            ed.inherited_outer.iter().map(ExportedFunction::signature).collect();
                                        (ws, ed.value(cx), shared)
                                    };
                                    let weak = view.downgrade();
                                    let on_apply = Rc::new(move |code: String, window: &mut Window, cx: &mut App| {
                                        let _ = weak.update(cx, |ed, cx| ed.apply_script(code, window, cx));
                                    });
                                    super::ai_actions::open_write_script(
                                        ws,
                                        None,
                                        AiScriptTarget::SharedModule,
                                        current,
                                        shared,
                                        on_apply,
                                        window,
                                        cx,
                                    );
                                }),
                        )
                    })
                    .when(self.editable, |row| {
                        row.child(
                            Button::new("shared-script-snippets")
                                .ghost()
                                .small()
                                .label(t!("scripts.snippets").to_string())
                                .icon(IconName::ChevronDown)
                                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                                    SHARED_SNIPPETS.iter().fold(menu, |menu, snippet| {
                                        let this = this.clone();
                                        menu.item(PopupMenuItem::new(t!(snippet.key).to_string()).on_click(
                                            move |_, window, cx| {
                                                let _ = this.update(cx, |view, cx| {
                                                    view.insert_snippet(snippet, window, cx);
                                                });
                                            },
                                        ))
                                    })
                                }),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_inherited_banner(&self, exports: &[ExportedFunction], cx: &App) -> Option<AnyElement> {
        if self.inherited_outer.is_empty() {
            return None;
        }
        let local_names: HashSet<&str> = exports.iter().map(|func| func.name.as_str()).collect();
        let list = self
            .inherited_outer
            .iter()
            .map(|func| {
                let sig = func.signature();
                let scope = scope_label(&func.scope);
                if local_names.contains(func.name.as_str()) {
                    t!("shared_script.overridden_mark", sig = sig, scope = scope).to_string()
                } else {
                    t!("shared_script.inherited_item", sig = sig, scope = scope).to_string()
                }
            })
            .collect::<Vec<_>>()
            .join(" · ");
        let theme = cx.theme();
        Some(
            div()
                .w_full()
                .min_w_0()
                .px_2p5()
                .py_1p5()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .bg(theme.accent.opacity(0.35))
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(t!("shared_script.inherited_from", list = list).to_string())
                .into_any_element(),
        )
    }

    fn render_shadow_banner(&self, source: &str, cx: &App) -> Option<AnyElement> {
        let shadowed = shadowed_builtins(source);
        if shadowed.is_empty() {
            return None;
        }
        let warning = cx.theme().warning;
        let text = t!("shared_script.builtin_shadow_warning", names = shadowed.join(", ")).to_string();
        Some(
            div()
                .w_full()
                .min_w_0()
                .px_2p5()
                .py_1p5()
                .rounded_md()
                .border_1()
                .border_color(warning.opacity(0.45))
                .bg(warning.opacity(0.12))
                .text_xs()
                .text_color(warning)
                .child(text)
                .into_any_element(),
        )
    }
}

impl Render for SharedScriptEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let source = self.editor.read(cx).value().to_string();
        let byte_len = source.len();
        let exports = parse_exports(&source, &self.scope);
        let too_large = byte_len > MAX_SCRIPT_SOURCE_BYTES;
        let theme = cx.theme();
        let (border, danger) = (theme.border, theme.danger);
        let editor_for_comment = self.editor.clone();
        let editable = self.editable;

        let editor_box = div()
            .w_full()
            .h(px(170.))
            .border_1()
            .border_color(if too_large { danger } else { border })
            .rounded_md()
            .overflow_hidden()
            .on_action(move |_: &super::ToggleComment, window, cx| {
                if !editable {
                    return;
                }
                editor_for_comment.update(cx, |editor, cx| {
                    let text = editor.value().to_string();
                    let selected = editor.selected_range();
                    let (range, replacement, next_selection) = send::toggle_line_comment(&text, selected, "//");
                    editor.set_selected_range(range, cx);
                    editor.replace(replacement, window, cx);
                    editor.set_selected_range(next_selection, cx);
                });
            })
            .child(
                Editor::new(&self.editor)
                    .w_full()
                    .h_full()
                    .bordered(false)
                    .readonly(!self.editable),
            );

        v_flex()
            .gap_2()
            .child(self.render_header(&exports, byte_len, cx))
            .children(self.render_inherited_banner(&exports, cx))
            .children(self.render_shadow_banner(&source, cx))
            .child(editor_box)
    }
}
