//! A5: Pre-request and Post-response JavaScript editors (`ScriptFields` reusable
//! in Project/Folder settings and `ScriptsEditor` in the request workspace tab).

use crate::states::{ApiEvent, ApiState, AppStore, WorkspaceState};
use cyberapi_core::ai_actions::AiScriptTarget;
use cyberapi_core::script::{MAX_SCRIPT_SOURCE_BYTES, ScriptPhase, ScriptScope};
use cyberapi_core::send;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Editor, EditorState, InputEvent, TabSize};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme as _, ColorName, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Styled as _, Subscription, Window, div, px,
};
use rust_i18n::t;
use std::rc::Rc;

/// Events emitted by [`ScriptFields`] when either script buffer changes.
pub(super) enum ScriptFieldsEvent {
    Changed { pre: String, post: String },
}

impl EventEmitter<ScriptFieldsEvent> for ScriptFields {}

struct SnippetSpec {
    key: &'static str,
    phase: ScriptPhase,
    code: &'static str,
}

const SNIPPETS: &[SnippetSpec] = &[
    SnippetSpec {
        key: "scripts.snippet_env",
        phase: ScriptPhase::PreRequest,
        code: "const current = pm.environment.get(\"token\");\npm.environment.set(\"request_id\", pm.variables.replaceIn(\"{{$guid}}\"));\n",
    },
    SnippetSpec {
        key: "scripts.snippet_hmac",
        phase: ScriptPhase::PreRequest,
        code: "const ts = Date.now().toString();\nconst sig = CryptoJS.HmacSHA256(ts, pm.environment.get(\"secret\") || \"\").toString(CryptoJS.enc.Hex);\npm.request.headers.upsert({ key: \"X-Timestamp\", value: ts });\npm.request.headers.upsert({ key: \"X-Signature\", value: sig });\n",
    },
    SnippetSpec {
        key: "scripts.snippet_status_json",
        phase: ScriptPhase::PostResponse,
        code: "pm.test(\"Status is 200\", function () {\n    pm.response.to.have.status(200);\n    const data = pm.response.json();\n    pm.expect(data).to.be.an(\"object\");\n});\n",
    },
    SnippetSpec {
        key: "scripts.snippet_latency",
        phase: ScriptPhase::PostResponse,
        code: "pm.test(\"Response time < 500ms\", function () {\n    pm.expect(pm.response.responseTime).to.be.below(500);\n});\n",
    },
];

/// Formats a localized label describing where a script or log originated.
pub(super) fn scope_label(scope: &ScriptScope) -> String {
    match scope {
        ScriptScope::Project => t!("scripts.scope_project").to_string(),
        ScriptScope::Folder { name, .. } => t!("scripts.scope_folder", name = name).to_string(),
        ScriptScope::Api { .. } => t!("scripts.scope_api").to_string(),
    }
}

fn new_script_editor(
    text: String,
    placeholder: String,
    wrap: bool,
    window: &mut Window,
    cx: &mut Context<ScriptFields>,
) -> Entity<EditorState> {
    cx.new(|cx| {
        EditorState::new(window, cx)
            .language("javascript")
            .line_number(true)
            .soft_wrap(wrap)
            .tab_size(TabSize {
                tab_size: 4,
                hard_tabs: false,
            })
            .placeholder(placeholder)
            .default_value(text)
    })
}

type AiScriptContext = (Entity<WorkspaceState>, Option<Entity<ApiState>>, Vec<String>);

/// Reusable pre-request / post-response editor pair with phase toggle, snippet
/// presets, byte-size warning, and `TextPrefs` wrap tracking.
pub(super) struct ScriptFields {
    pre: Entity<EditorState>,
    post: Entity<EditorState>,
    active: ScriptPhase,
    editable: bool,
    compact: bool,
    wrap: bool,
    ai_context: Option<AiScriptContext>,
    _subscriptions: Vec<Subscription>,
}

impl ScriptFields {
    pub(super) fn new(
        pre_text: String,
        post_text: String,
        editable: bool,
        compact: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let app = AppStore::global(cx).state().clone();
        let wrap = app.read(cx).prefs().text.wrap;
        let pre = new_script_editor(pre_text, t!("scripts.pre_placeholder").to_string(), wrap, window, cx);
        let post = new_script_editor(post_text, t!("scripts.post_placeholder").to_string(), wrap, window, cx);

        let subscriptions = vec![
            cx.subscribe_in(&pre, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let (pre, post) = this.values(cx);
                    cx.emit(ScriptFieldsEvent::Changed { pre, post });
                    cx.notify();
                }
            }),
            cx.subscribe_in(&post, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    let (pre, post) = this.values(cx);
                    cx.emit(ScriptFieldsEvent::Changed { pre, post });
                    cx.notify();
                }
            }),
            cx.observe_in(&app, window, |this, app, window, cx| {
                let wrap = app.read(cx).prefs().text.wrap;
                if wrap != this.wrap {
                    this.wrap = wrap;
                    this.pre.update(cx, |ed, cx| ed.set_soft_wrap(wrap, window, cx));
                    this.post.update(cx, |ed, cx| ed.set_soft_wrap(wrap, window, cx));
                    cx.notify();
                }
            }),
        ];

        Self {
            pre,
            post,
            active: ScriptPhase::PreRequest,
            editable,
            compact,
            wrap,
            ai_context: None,
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn with_ai_context(
        mut self,
        workspace: Entity<WorkspaceState>,
        api: Option<Entity<ApiState>>,
        shared_signatures: Vec<String>,
    ) -> Self {
        self.ai_context = Some((workspace, api, shared_signatures));
        self
    }

    pub(super) fn apply_active_script(&mut self, code: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editable {
            return;
        }
        let target = match self.active {
            ScriptPhase::PreRequest => self.pre.clone(),
            ScriptPhase::PostResponse => self.post.clone(),
        };
        target.update(cx, |editor, cx| {
            editor.set_value(code, window, cx);
            editor.focus(window, cx);
        });
        let (pre, post) = self.values(cx);
        cx.emit(ScriptFieldsEvent::Changed { pre, post });
        cx.notify();
    }

    pub(super) fn values(&self, cx: &App) -> (String, String) {
        (
            self.pre.read(cx).value().to_string(),
            self.post.read(cx).value().to_string(),
        )
    }

    pub(super) fn set_values(&mut self, pre_text: &str, post_text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.pre.read(cx).value() != pre_text {
            self.pre
                .update(cx, |ed, cx| ed.set_value(pre_text.to_string(), window, cx));
        }
        if self.post.read(cx).value() != post_text {
            self.post
                .update(cx, |ed, cx| ed.set_value(post_text.to_string(), window, cx));
        }
        cx.notify();
    }

    pub(super) fn set_editable(&mut self, editable: bool, cx: &mut Context<Self>) {
        if self.editable != editable {
            self.editable = editable;
            cx.notify();
        }
    }

    fn insert_snippet(&mut self, snippet: &'static SnippetSpec, window: &mut Window, cx: &mut Context<Self>) {
        if !self.editable {
            return;
        }
        if snippet.key != "scripts.snippet_env" {
            self.active = snippet.phase;
        }
        let target = match self.active {
            ScriptPhase::PreRequest => self.pre.clone(),
            ScriptPhase::PostResponse => self.post.clone(),
        };
        target.update(cx, |editor, cx| {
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

    fn render_phase_button(
        &self,
        id: &'static str,
        phase: ScriptPhase,
        label: String,
        has_code: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        let selected = self.active == phase;
        let dot_color = if selected {
            cx.theme().primary_foreground
        } else {
            cx.theme().primary
        };
        crate::views::design::compact_button(Button::new(id))
            .when(selected, |button| button.primary())
            .when(!selected, |button| button.ghost())
            .child(h_flex().gap_1p5().items_center().child(label).when(has_code, |row| {
                row.child(div().w(px(6.)).h(px(6.)).rounded_full().bg(dot_color))
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.active = phase;
                cx.notify();
            }))
    }

    fn render_toolbar(
        &self,
        pre_non_empty: bool,
        post_non_empty: bool,
        too_large: bool,
        active_len: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let danger = cx.theme().danger;
        let this = cx.entity().downgrade();
        let can_ai = self.editable
            && self.ai_context.as_ref().is_some_and(|(ws, _, _)| {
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
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(self.render_phase_button(
                        "script-phase-pre",
                        ScriptPhase::PreRequest,
                        t!("scripts.pre_request").to_string(),
                        pre_non_empty,
                        cx,
                    ))
                    .child(self.render_phase_button(
                        "script-phase-post",
                        ScriptPhase::PostResponse,
                        t!("scripts.post_response").to_string(),
                        post_non_empty,
                        cx,
                    )),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .when(too_large, |row| {
                        row.child(div().text_xs().text_color(danger).child(
                            t!("scripts.too_large", bytes = active_len, max = MAX_SCRIPT_SOURCE_BYTES).to_string(),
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
                            crate::views::design::compact_button(Button::new("script-ai-write").ghost())
                                .icon(gpui_kit::assets::IconName::WandSparkles)
                                .label(t!("ai.write_script").to_string())
                                .on_click(move |_, window, cx| {
                                    let Some(view) = this_for_ai.upgrade() else { return };
                                    let (ws, api, shared, target, current) = {
                                        let fields = view.read(cx);
                                        let Some((ws, api, shared)) = fields.ai_context.clone() else {
                                            return;
                                        };
                                        let (pre, post) = fields.values(cx);
                                        let (target, current) = match fields.active {
                                            ScriptPhase::PreRequest => (AiScriptTarget::PreRequest, pre),
                                            ScriptPhase::PostResponse => (AiScriptTarget::PostResponse, post),
                                        };
                                        (ws, api, shared, target, current)
                                    };
                                    let weak = view.downgrade();
                                    let on_apply = Rc::new(move |code: String, window: &mut Window, cx: &mut App| {
                                        let _ = weak.update(cx, |fields, cx| {
                                            fields.apply_active_script(code, window, cx);
                                        });
                                    });
                                    super::ai_actions::open_write_script(
                                        ws, api, target, current, shared, on_apply, window, cx,
                                    );
                                }),
                        )
                    })
                    .when(self.editable, |row| {
                        row.child(
                            crate::views::design::compact_button(Button::new("script-snippets").ghost())
                                .label(t!("scripts.snippets").to_string())
                                .icon(IconName::ChevronDown)
                                .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                                    SNIPPETS.iter().fold(menu, |menu, snippet| {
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
}

impl Render for ScriptFields {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, danger) = (theme.border, theme.danger);
        let (pre_val, post_val) = self.values(cx);
        let pre_non_empty = !pre_val.trim().is_empty();
        let post_non_empty = !post_val.trim().is_empty();
        let (active_editor, active_len) = match self.active {
            ScriptPhase::PreRequest => (&self.pre, pre_val.len()),
            ScriptPhase::PostResponse => (&self.post, post_val.len()),
        };
        let too_large = active_len > MAX_SCRIPT_SOURCE_BYTES;
        let bar = self.render_toolbar(pre_non_empty, post_non_empty, too_large, active_len, cx);

        let editor_for_comment = active_editor.clone();
        let editable = self.editable;
        let editor_box = div()
            .w_full()
            .when(self.compact, |box_div| box_div.h(px(190.)))
            .when(!self.compact, |box_div| box_div.flex_1().min_h(px(180.)))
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
                Editor::new(active_editor)
                    .w_full()
                    .h_full()
                    .bordered(false)
                    .readonly(!self.editable),
            );

        v_flex()
            .gap_2()
            .when(!self.compact, |root| root.flex_1().min_h_0())
            .child(bar)
            .child(editor_box)
    }
}

/// Request-tab wrapper around [`ScriptFields`] showing inherited project/folder
/// scripts and forwarding changes into [`ApiState`].
pub(super) struct ScriptsEditor {
    api: Entity<ApiState>,
    workspace: Entity<WorkspaceState>,
    fields: Entity<ScriptFields>,
    _subscriptions: Vec<Subscription>,
}

impl ScriptsEditor {
    pub(super) fn new(
        workspace: Entity<WorkspaceState>,
        api: Entity<ApiState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (pre, post, editable, shared_signatures) = {
            let api_ref = api.read(cx);
            let req = api_ref.request();
            let shared_signatures = workspace
                .read(cx)
                .inherited(api_ref.api())
                .shared_exports()
                .into_iter()
                .map(|func| func.signature())
                .collect();
            (
                req.pre_request_script.clone(),
                req.post_response_script.clone(),
                api_ref.editable(),
                shared_signatures,
            )
        };
        let fields = cx.new(|cx| {
            ScriptFields::new(pre, post, editable, false, window, cx).with_ai_context(
                workspace.clone(),
                Some(api.clone()),
                shared_signatures,
            )
        });

        let subscriptions = vec![
            cx.subscribe(&fields, |this, _, event: &ScriptFieldsEvent, cx| match event {
                ScriptFieldsEvent::Changed { pre, post } => {
                    this.api.update(cx, |api, cx| {
                        api.set_pre_request_script(pre.clone(), cx);
                        api.set_post_response_script(post.clone(), cx);
                    });
                }
            }),
            cx.subscribe_in(&api, window, |this, api, event, window, cx| {
                if matches!(event, ApiEvent::RequestReplaced) {
                    let req = api.read(cx).request().clone();
                    this.fields.update(cx, |fields, cx| {
                        fields.set_values(&req.pre_request_script, &req.post_response_script, window, cx);
                    });
                }
            }),
            cx.observe(&api, |this, api, cx| {
                let editable = api.read(cx).editable();
                this.fields.update(cx, |fields, cx| fields.set_editable(editable, cx));
                cx.notify();
            }),
            cx.observe(&workspace, |_, _, cx| cx.notify()),
        ];

        Self {
            api,
            workspace,
            fields,
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn values(&self, cx: &App) -> (String, String) {
        self.fields.read(cx).values(cx)
    }
}

impl Render for ScriptsEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, border, accent) = (theme.muted_foreground, theme.border, theme.accent);
        let api_id = self.api.read(cx).api().clone();
        let (sources, shared_exports) = {
            let ws = self.workspace.read(cx);
            let inherited = ws.inherited(&api_id);
            let sources: Vec<String> = inherited.script_sources().iter().map(scope_label).collect();
            let shared_exports = inherited.shared_exports();
            (sources, shared_exports)
        };
        let inherited_banner: Option<AnyElement> = (!sources.is_empty()).then(|| {
            let text = t!("scripts.inherited_from", sources = sources.join(" · ")).to_string();
            div()
                .w_full()
                .min_w_0()
                .px_2p5()
                .py_1p5()
                .rounded_md()
                .border_1()
                .border_color(border)
                .bg(accent.opacity(0.35))
                .text_xs()
                .text_color(muted)
                .child(text)
                .into_any_element()
        });
        let shared_banner: Option<AnyElement> = (!shared_exports.is_empty()).then(|| {
            let functions = shared_exports
                .iter()
                .map(|func| {
                    t!(
                        "shared_script.inherited_item",
                        sig = func.signature(),
                        scope = scope_label(&func.scope)
                    )
                    .to_string()
                })
                .collect::<Vec<_>>()
                .join(" · ");
            let text = t!("scripts.shared_available", functions = functions).to_string();
            div()
                .w_full()
                .min_w_0()
                .px_2p5()
                .py_1p5()
                .rounded_md()
                .border_1()
                .border_color(border)
                .bg(accent.opacity(0.35))
                .text_xs()
                .text_color(muted)
                .child(text)
                .into_any_element()
        });

        v_flex()
            .id("request-scripts")
            .size_full()
            .p_3()
            .gap_2p5()
            .child(div().text_xs().text_color(muted).child(t!("scripts.hint").to_string()))
            .children(inherited_banner)
            .children(shared_banner)
            .child(self.fields.clone())
    }
}
