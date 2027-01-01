//! F3 / F11: an API's Docs tab — what it is for, its input and output fields
//! (from its parameters, its request JSON Schema, and its response JSON
//! Schema assertion, both editable right here), and the answers kept as
//! examples of what it returns.

use super::docs_fields;
use super::status_tags_bar::StatusTagsBar;
use crate::states::{ApiEvent, ApiState};
use crate::views::name_dialog::ok_button;
use cyberapi_core::assertions::Subject;
use cyberapi_core::model::{ContentType, Example, HttpRequest};
use cyberapi_core::response::{StatusLevel, format_size, status_level};
use cyberapi_core::schema_docs;
use cyberapi_core::send;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogClose, DialogFooter};
use gpui_kit::component::input::{Editor, EditorState, InputEvent};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, px, relative, rems,
};
use rust_i18n::t;

/// The most of an example's body shown.
const SHOWN: usize = 64 * 1024;

/// A starter JSON Schema when there is no JSON body or response to infer from.
const SCHEMA_EXAMPLE: &str = "{\n    \"type\": \"object\",\n    \"required\": [\"id\"],\n    \"properties\": {\n        \"id\": {\n            \"type\": \"integer\",\n            \"description\": \"\"\n        }\n    }\n}\n";

fn example_shown(body: &str) -> &str {
    &body[..body.floor_char_boundary(SHOWN)]
}

fn example_language(example: &Example) -> &'static str {
    let content_type = example.content_type().map(str::to_ascii_lowercase).unwrap_or_default();
    if content_type.contains("json") {
        "json"
    } else if content_type.contains("html") || content_type.contains("xml") {
        "html"
    } else if example.body.len() <= SHOWN
        && matches!(example.body.trim_start().as_bytes().first(), Some(b'{' | b'['))
        && serde_json::from_str::<serde_json::Value>(&example.body).is_ok()
    {
        "json"
    } else {
        "text"
    }
}

fn example_height(shown: &str, mono_font_size: Pixels) -> Pixels {
    let mut lines: usize = 0;
    for line in shown.lines() {
        lines += line.len().div_ceil(72).max(1);
        if lines >= 20 {
            break;
        }
    }
    px((lines.max(1) as f32 * (f32::from(mono_font_size) * 1.5) + 20.).clamp(60., 260.))
}

fn copy_example(body: String, window: &mut Window, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(body));
    window.push_notification(Notification::success(t!("common.copied").to_string()), cx);
}

struct OpenExample {
    index: usize,
    editor: Entity<EditorState>,
    body: String,
    language: &'static str,
}

pub struct DocsEditor {
    api: Entity<ApiState>,
    status_tags: Entity<StatusTagsBar>,
    description: Entity<EditorState>,
    /// F16: whether the description is shown as an editor (`true`) or as
    /// rendered Markdown (`false`) when non-empty.
    editing_description: bool,
    /// The example opened to read, with its read-only code editor.
    open: Option<OpenExample>,
    _subscriptions: Vec<Subscription>,
}

impl DocsEditor {
    pub fn new(api: Entity<ApiState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = api.read(cx).request().description.clone();
        let editable = api
            .read(cx)
            .workspace()
            .upgrade()
            .is_none_or(|workspace| workspace.read(cx).editable());
        let editing_description = editable && text.trim().is_empty();
        let status_tags = cx.new(|cx| StatusTagsBar::new(api.clone(), window, cx));
        let description = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .line_number(false)
                .soft_wrap(true)
                .placeholder(t!("docs.placeholder").to_string());
            editor.set_value(text, window, cx);
            editor
        });
        let mut subscriptions = vec![
            cx.observe_in(&api, window, |this, _, window, cx| {
                this.sync_open_example(window, cx);
                cx.notify();
            }),
            cx.subscribe_in(&api, window, |this, api, event: &ApiEvent, window, cx| {
                if matches!(event, ApiEvent::RequestReplaced) {
                    let text = api.read(cx).request().description.clone();
                    this.sync_open_example(window, cx);
                    if this.description.read(cx).value().as_ref() != text {
                        this.description
                            .update(cx, |editor, cx| editor.set_value(text.clone(), window, cx));
                    }
                    this.editing_description = this.editable(cx) && text.trim().is_empty();
                    cx.notify();
                }
            }),
            cx.subscribe(&description, |this, editor, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) && this.editable(cx) {
                    let text = editor.read(cx).value().to_string();
                    this.api.update(cx, |api, cx| api.set_description(text, cx));
                }
            }),
        ];
        if let Some(workspace) = api.read(cx).workspace().upgrade() {
            subscriptions.push(cx.observe(&workspace, |this, workspace, cx| {
                if !workspace.read(cx).editable() {
                    this.editing_description = false;
                }
                cx.notify();
            }));
        }
        Self {
            api,
            status_tags,
            description,
            editing_description,
            open: None,
            _subscriptions: subscriptions,
        }
    }

    fn build_example_editor(
        shown: &str,
        language: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<EditorState> {
        cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language)
                .line_number(false)
                .tab_size(crate::views::json_tab())
                .soft_wrap(true)
                .searchable(false)
                .default_value(shown.to_string())
        })
    }

    fn toggle_example(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.as_ref().is_some_and(|open| open.index == at) {
            self.open = None;
            cx.notify();
            return;
        }
        let Some(example) = self.api.read(cx).request().examples.get(at).cloned() else {
            return;
        };
        let shown = example_shown(&example.body);
        let language = example_language(&example);
        let editor = Self::build_example_editor(shown, language, window, cx);
        self.open = Some(OpenExample {
            index: at,
            editor,
            body: shown.to_string(),
            language,
        });
        cx.notify();
    }

    fn sync_open_example(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.open.as_ref().map(|open| open.index) else {
            return;
        };
        let Some(example) = self.api.read(cx).request().examples.get(index).cloned() else {
            self.open = None;
            return;
        };
        let shown = example_shown(&example.body);
        let language = example_language(&example);
        let needs_rebuild = self.open.as_ref().is_some_and(|open| open.language != language);
        if needs_rebuild {
            let editor = Self::build_example_editor(shown, language, window, cx);
            if let Some(open) = &mut self.open {
                open.editor = editor;
                open.language = language;
                open.body = shown.to_string();
            }
            return;
        }
        let editor = self
            .open
            .as_ref()
            .filter(|open| open.body != shown)
            .map(|open| open.editor.clone());
        if let Some(editor) = editor {
            editor.update(cx, |editor, cx| editor.set_value(shown.to_string(), window, cx));
            if let Some(open) = &mut self.open {
                open.body = shown.to_string();
            }
        }
    }

    fn editable(&self, cx: &App) -> bool {
        self.api
            .read(cx)
            .workspace()
            .upgrade()
            .is_none_or(|workspace| workspace.read(cx).editable())
    }

    /// R3: copies standalone Markdown documentation for this API to the clipboard.
    fn copy_markdown(&self, window: &mut Window, cx: &mut Context<Self>) {
        let md = {
            let api = self.api.read(cx);
            if let Some(workspace) = api.workspace().upgrade() {
                workspace.read(cx).export_api_markdown(api.api(), api.request())
            } else {
                let setting = cyberapi_core::model::ApiSetting {
                    id: api.api().clone(),
                    name: String::new(),
                    request: api.request().clone(),
                    ..Default::default()
                };
                cyberapi_core::markdown_docs::render_api(&cyberapi_core::tree::TreeData::default(), &setting, &[])
            }
        };
        cx.write_to_clipboard(ClipboardItem::new_string(md));
        window.push_notification(Notification::success(t!("docs.markdown_copied").to_string()), cx);
    }

    /// F11: opens a JSON editor dialog for either the request body schema
    /// (`is_request = true`) or the response body schema (`Subject::Schema`).
    fn edit_schema(&mut self, is_request: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (existing, imported, sample) = {
            let api = self.api.read(cx);
            let request = api.request();
            if is_request {
                let sample = (request.content_type == ContentType::Json)
                    .then(|| serde_json::from_str::<serde_json::Value>(&request.body).ok())
                    .flatten();
                (request.request_schema.clone(), false, sample)
            } else {
                let (schema, imported) = match api.response_schema() {
                    Some((text, imported)) => (Some(text.to_string()), imported),
                    None => (None, false),
                };
                let sample = api
                    .shown_response()
                    .and_then(|response| response.body_json())
                    .or_else(|| {
                        request
                            .examples
                            .iter()
                            .find_map(|example| serde_json::from_str::<serde_json::Value>(&example.body).ok())
                    });
                (schema, imported, sample)
            }
        };
        let has_existing = existing.as_ref().is_some_and(|text| !text.trim().is_empty());
        let initial = match &existing {
            Some(text) if !text.trim().is_empty() => text.clone(),
            _ => match &sample {
                Some(value) => cyberapi_core::format::json(&schema_docs::infer_schema(value)),
                None => SCHEMA_EXAMPLE.to_string(),
            },
        };
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("json")
                .line_number(true)
                .soft_wrap(false)
                .tab_size(crate::views::json_tab())
                .default_value(initial)
        });
        let api = self.api.downgrade();
        let workspace = self.api.read(cx).workspace().clone();
        let title = if is_request {
            t!("docs.request_schema_title").to_string()
        } else {
            t!("docs.response_schema_title").to_string()
        };
        let infer_label = if is_request {
            t!("docs.infer_from_body").to_string()
        } else {
            t!("docs.infer_from_response").to_string()
        };

        window.open_dialog(cx, move |dialog, _, cx| {
            let save = {
                let (editor, api) = (editor.clone(), api.clone());
                move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
                    let written = editor.read(cx).value().to_string();
                    let next = (!written.trim().is_empty()).then_some(written);
                    let _ = api.update(cx, |api, cx| {
                        if is_request {
                            api.set_request_schema(next, cx);
                        } else {
                            api.set_response_schema(next, cx);
                        }
                    });
                    true
                }
            };
            let muted = cx.theme().muted_foreground;
            let sample_for_btn = sample.clone();
            let editor_for_infer = editor.clone();
            let editor_for_ref = editor.clone();
            let ws_for_ref = workspace.clone();
            let editor_for_fmt = editor.clone();
            let api_for_clear = api.clone();

            crate::views::design::standard_dialog(dialog, cx)
                .title(title.clone())
                .w(rems(45.7).to_pixels(cx.theme().font_size))
                .child(crate::views::dialog_body(
                    v_flex()
                        .gap_2()
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(t!("docs.schema_hint").to_string()),
                                )
                                .child(
                                    h_flex()
                                        .gap_1()
                                        .flex_none()
                                        .child(super::schemas_dialog::reference_shared_schema_button(
                                            "docs-schema-ref",
                                            editor_for_ref,
                                            ws_for_ref,
                                        ))
                                        .when_some(sample_for_btn, |this, sample_val| {
                                            let label = infer_label.clone();
                                            this.child(
                                                Button::new("docs-schema-infer").ghost().small().label(label).on_click(
                                                    move |_, window, cx| {
                                                        let text = cyberapi_core::format::json(
                                                            &schema_docs::infer_schema(&sample_val),
                                                        );
                                                        editor_for_infer.update(cx, |state, cx| {
                                                            state.set_value(text, window, cx);
                                                        });
                                                    },
                                                ),
                                            )
                                        })
                                        .child(
                                            Button::new("docs-schema-format")
                                                .ghost()
                                                .small()
                                                .label(t!("editor.format").to_string())
                                                .on_click(move |_, window, cx| {
                                                    let raw = editor_for_fmt.read(cx).value().to_string();
                                                    match send::format_json(&raw) {
                                                        Ok(pretty) => {
                                                            editor_for_fmt.update(cx, |state, cx| {
                                                                state.set_value(pretty, window, cx);
                                                            });
                                                        }
                                                        Err(problem) => {
                                                            window.push_notification(Notification::error(problem), cx);
                                                        }
                                                    }
                                                }),
                                        ),
                                ),
                        )
                        .when(imported, |this| {
                            this.child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(t!("assertions.schema_imported").to_string()),
                            )
                        })
                        .child(
                            div()
                                .h(px(360.))
                                .border_1()
                                .border_color(cx.theme().border)
                                .rounded_md()
                                .child(Editor::new(&editor).h_full().bordered(false)),
                        ),
                ))
                .footer(
                    DialogFooter::new()
                        .when(has_existing, |footer| {
                            footer.child(
                                div().flex_none().child(
                                    Button::new("docs-schema-clear")
                                        .ghost()
                                        .label(t!("docs.clear_schema").to_string())
                                        .on_click(move |_, window, cx| {
                                            let _ = api_for_clear.update(cx, |api, cx| {
                                                if is_request {
                                                    api.set_request_schema(None, cx);
                                                } else {
                                                    api.set_response_schema(None, cx);
                                                }
                                            });
                                            window.close_dialog(cx);
                                        }),
                                ),
                            )
                        })
                        .child(DialogClose::new().trigger(|button| button.label(t!("common.cancel").to_string())))
                        .child(ok_button("docs-schema-save", t!("common.save").to_string(), save)),
                )
                .on_ok(|_, _, _| false)
        });
    }

    fn matched_source(&self, cx: &App) -> Option<HttpRequest> {
        let api = self.api.read(cx);
        let workspace = api.workspace().upgrade()?;
        workspace
            .read(cx)
            .matched_source_request(api.api(), api.request())
            .cloned()
    }

    fn render_inputs(&self, matched: Option<&HttpRequest>, editable: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, muted, warning) = (theme.border, theme.muted_foreground, theme.warning);
        let request = self.api.read(cx).request().clone();
        let (active_schema, schema_from_source) = match &request.request_schema {
            Some(schema) => (Some(schema.as_str()), false),
            None => (matched.and_then(|m| m.request_schema.as_deref()), true),
        };
        let shared_schemas = self
            .api
            .read(cx)
            .workspace()
            .upgrade()
            .map(|ws| ws.read(cx).project_settings().schemas.clone())
            .unwrap_or_default();
        let (rows, schema_problem) =
            docs_fields::collect_input_rows(&request, matched, active_schema, &shared_schemas, cx);
        let empty = rows.is_empty() && schema_problem.is_none();
        v_flex()
            .pt_2()
            .gap_1p5()
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(div().text_sm().font_semibold().child(t!("docs.inputs").to_string()))
                            .when(schema_from_source && active_schema.is_some(), |this| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(format!("({})", t!("docs.from_source"))),
                                )
                            }),
                    )
                    .when(editable, |this| {
                        this.child(
                            Button::new("docs-edit-request-schema")
                                .ghost()
                                .small()
                                .label(t!("docs.edit_request_schema").to_string())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.edit_schema(true, window, cx);
                                })),
                        )
                    }),
            )
            .when_some(schema_problem, |this, problem| {
                this.child(div().text_xs().text_color(warning).child(problem))
            })
            .when(empty, |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(t!("docs.no_inputs").to_string()),
                )
            })
            .when(!rows.is_empty(), |this| {
                this.child(v_flex().border_b_1().border_color(border).children(rows))
            })
            .into_any_element()
    }

    fn render_outputs(&self, matched: Option<&HttpRequest>, editable: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, muted, warning) = (theme.border, theme.muted_foreground, theme.warning);
        let own_schema = self
            .api
            .read(cx)
            .response_schema()
            .map(|(schema, _)| schema.to_string());
        let (response_schema, from_source) = match own_schema {
            Some(schema) => (Some(schema), false),
            None => (
                matched.and_then(|m| {
                    m.assertions
                        .iter()
                        .filter(|assertion| assertion.subject == Subject::Schema)
                        .max_by_key(|assertion| assertion.enabled)
                        .map(|assertion| assertion.expected.clone())
                }),
                true,
            ),
        };

        let mut rows: Vec<AnyElement> = Vec::new();
        let mut schema_problem: Option<String> = None;
        let shared_schemas = self
            .api
            .read(cx)
            .workspace()
            .upgrade()
            .map(|ws| ws.read(cx).project_settings().schemas.clone())
            .unwrap_or_default();
        if let Some(schema) = &response_schema {
            match schema_docs::fields_of_schema_with_schemas(schema, &shared_schemas) {
                Ok(fields) => {
                    for (index, field) in fields.iter().enumerate() {
                        rows.push(docs_fields::render_schema_field("docs-out-schema", index, field, cx));
                    }
                }
                Err(why) => {
                    schema_problem = Some(t!("docs.bad_schema", why = why).to_string());
                }
            }
        }

        let empty = rows.is_empty() && schema_problem.is_none();
        v_flex()
            .pt_2()
            .gap_1p5()
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(div().text_sm().font_semibold().child(t!("docs.outputs").to_string()))
                            .when(from_source && response_schema.is_some(), |this| {
                                this.child(
                                    div()
                                        .text_xs()
                                        .text_color(muted)
                                        .child(format!("({})", t!("docs.from_source"))),
                                )
                            }),
                    )
                    .when(editable, |this| {
                        this.child(
                            Button::new("docs-edit-response-schema")
                                .ghost()
                                .small()
                                .label(t!("docs.edit_response_schema").to_string())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.edit_schema(false, window, cx);
                                })),
                        )
                    }),
            )
            .when_some(schema_problem, |this, problem| {
                this.child(div().text_xs().text_color(warning).child(problem))
            })
            .when(empty, |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(t!("docs.no_outputs").to_string()),
                )
            })
            .when(!rows.is_empty(), |this| {
                this.child(v_flex().border_b_1().border_color(border).children(rows))
            })
            .into_any_element()
    }

    fn render_example_row(&self, at: usize, example: &Example, editable: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, muted, mono_size) = (theme.border, theme.muted_foreground, theme.mono_font_size);
        let color = match status_level(example.status) {
            StatusLevel::Success => theme.success,
            StatusLevel::Redirect => theme.info,
            StatusLevel::ClientError => theme.warning,
            StatusLevel::ServerError => theme.danger,
        };
        let note = [
            example.content_type().map(str::to_string),
            Some(format_size(example.body.len() as u64)),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
        let shown = example_shown(&example.body);
        let clipped = example.body.len() > SHOWN;
        let full_body = example.body.clone();
        let body_empty = full_body.is_empty();
        let open_editor = self
            .open
            .as_ref()
            .filter(|open| open.index == at)
            .map(|open| open.editor.clone());
        let clipped_note = clipped.then(|| {
            div()
                .mt_1()
                .text_xs()
                .text_color(muted)
                .child(t!("docs.example_clipped", size = format_size(shown.len() as u64)).to_string())
        });
        let height = example_height(shown, mono_size);
        let theme = cx.theme();
        let (hover, radius) = (theme.accent, theme.radius);
        let wash = crate::views::design::active_wash(cx);

        v_flex()
            .border_t_1()
            .border_color(border)
            .py_1()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        h_flex()
                            .id(("example", at))
                            .flex_1()
                            .flex_basis(px(0.))
                            .min_w_0()
                            .overflow_hidden()
                            .gap_3()
                            .px_1p5()
                            .py_0p5()
                            .rounded(radius)
                            .items_center()
                            .hover(move |s| s.bg(hover))
                            .active(move |s| s.bg(wash))
                            .on_click(cx.listener(move |this, _, window, cx| this.toggle_example(at, window, cx)))
                            .child(
                                div()
                                    .w(rems(2.6))
                                    .flex_none()
                                    .font_semibold()
                                    .font_features(crate::views::design::tabular_nums())
                                    .text_color(color)
                                    .child(example.status.to_string()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .child(crate::views::ellipsis_text(example.name.clone())),
                            )
                            .child(
                                div()
                                    .max_w(relative(0.55))
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(crate::views::ellipsis_text(note)),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .flex_none()
                            .items_center()
                            .child(
                                Button::new(("example-copy", at))
                                    .ghost()
                                    .small()
                                    .icon(IconName::Copy)
                                    .tooltip(SharedString::from(t!("common.copy").to_string()))
                                    .disabled(body_empty)
                                    .on_click(move |_, window, cx| copy_example(full_body.clone(), window, cx)),
                            )
                            .when(editable, |this| {
                                this.child(
                                    Button::new(("example-remove", at))
                                        .ghost()
                                        .small()
                                        .icon(IconName::Close)
                                        .tooltip(SharedString::from(t!("common.delete").to_string()))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open = None;
                                            this.api.update(cx, |api, cx| api.remove_example(at, cx));
                                        })),
                                )
                            }),
                    ),
            )
            .when_some(open_editor, |this, editor| {
                this.children(clipped_note).child(
                    div()
                        .id(("example-body", at))
                        .mt_1()
                        .h(height)
                        .border_1()
                        .border_color(border)
                        .rounded_md()
                        .overflow_hidden()
                        .child(Editor::new(&editor).w_full().h_full().readonly(true).bordered(false)),
                )
            })
            .into_any_element()
    }

    fn render_examples(&self, editable: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let examples = self.api.read(cx).request().examples.clone();
        let rows: Vec<AnyElement> = examples
            .iter()
            .enumerate()
            .map(|(at, example)| self.render_example_row(at, example, editable, cx))
            .collect();
        let empty = rows.is_empty();
        v_flex()
            .pt_2()
            .gap_1p5()
            .child(div().text_sm().font_semibold().child(t!("docs.examples").to_string()))
            .when(empty, |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(t!("docs.no_examples").to_string()),
                )
            })
            .when(!empty, |this| {
                this.child(v_flex().border_b_1().border_color(border).children(rows))
            })
            .into_any_element()
    }
}

impl Render for DocsEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted) = (theme.border, theme.muted_foreground);
        let editable = self.editable(cx);
        let matched = self.matched_source(cx);
        let inputs = self.render_inputs(matched.as_ref(), editable, cx);
        let outputs = self.render_outputs(matched.as_ref(), editable, cx);
        let examples = self.render_examples(editable, cx);
        let desc_text = self.description.read(cx).value().to_string();
        let has_desc = !desc_text.trim().is_empty();
        let show_markdown = has_desc && (!self.editing_description || !editable);
        v_flex()
            .id("request-docs")
            .size_full()
            .overflow_y_scrollbar()
            .px_3()
            .py_2()
            .gap_2()
            .child(self.status_tags.clone())
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .child(t!("docs.description").to_string()),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .child(
                                Button::new("docs-copy-markdown")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Copy)
                                    .label(t!("docs.copy_markdown").to_string())
                                    .on_click(cx.listener(|this, _, window, cx| this.copy_markdown(window, cx))),
                            )
                            .when(editable && has_desc, |this| {
                                let label = if show_markdown {
                                    t!("common.edit").to_string()
                                } else {
                                    t!("docs.preview").to_string()
                                };
                                this.child(
                                    Button::new("docs-toggle-markdown")
                                        .ghost()
                                        .small()
                                        .label(label)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.editing_description = !this.editing_description;
                                            cx.notify();
                                        })),
                                )
                            }),
                    ),
            )
            .child(if show_markdown {
                div()
                    .id("docs-markdown-scroll")
                    .max_h(px(240.))
                    .overflow_y_scrollbar()
                    .p_2()
                    .border_1()
                    .border_color(border)
                    .rounded_md()
                    .child(TextView::markdown("docs-markdown", desc_text))
                    .into_any_element()
            } else if editable {
                div()
                    .h(px(140.))
                    .border_1()
                    .border_color(border)
                    .rounded_md()
                    .child(Editor::new(&self.description).w_full().h_full().bordered(false))
                    .into_any_element()
            } else {
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(t!("docs.placeholder").to_string())
                    .into_any_element()
            })
            .child(inputs)
            .child(outputs)
            .child(examples)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Extras;
    use crate::states::{AppStore, WorkspaceState};
    use cyberapi_core::model::{HttpMethod, KvParam};
    use cyberapi_core::prefs::{AppPrefs, SendPrefs, Timeouts};
    use cyberapi_core::template::NoFiles;
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_service::Sender;
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::component::Root;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, TestAppContext, size};
    use std::sync::Arc;

    struct NoEngine;

    impl HttpEngine for NoEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(std::future::pending())
        }
    }

    fn example_with(content_type: Option<&str>, body: &str) -> Example {
        Example {
            name: "sample".into(),
            status: 200,
            headers: content_type
                .map(|ct| vec![("Content-Type".into(), ct.into())])
                .unwrap_or_default(),
            body: body.into(),
        }
    }

    fn setup_docs_editor(
        request: HttpRequest,
        cx: &mut TestAppContext,
    ) -> (
        Entity<WorkspaceState>,
        Entity<ApiState>,
        Entity<DocsEditor>,
        AnyWindowHandle,
    ) {
        cx.update(gpui_kit::init);
        let store = MemoryStore::new();
        let storage = store.storage();
        cx.update(|cx| {
            AppStore::init(
                storage.clone(),
                Arc::new(NoEngine),
                AppPrefs::default(),
                Extras::default(),
                cx,
            );
        });
        let collection = pollster::block_on(storage.collections().create(NewCollection {
            name: "p".into(),
            ..Default::default()
        }))
        .expect("create collection");
        let inserted = pollster::block_on(storage.tree().create_api(collection.id.clone(), None, "orders".into()))
            .expect("create api");
        let api_id = inserted.item.id;
        pollster::block_on(
            storage
                .tree()
                .save_request(collection.id.clone(), api_id.clone(), request),
        )
        .expect("save request");
        let sender = Sender {
            storage,
            engine: Arc::new(NoEngine),
            files: Arc::new(NoFiles("no files in tests")),
            env: Arc::new(cyberapi_core::template::NoEnv("no environment in tests")),
            op: Arc::new(cyberapi_core::template::NoOp("no 1Password in tests")),
            user_agent: "CyberAPI/test".into(),
            timeouts: Timeouts::default(),
            sending: SendPrefs::default(),
            inherited: Default::default(),
            environment: None,
            tokens: Default::default(),
            secrets: Default::default(),
            runtime: Vec::new(),
            cookie_scope: Default::default(),
            scripts: Default::default(),
        };
        let workspace = cx.new(|cx| WorkspaceState::new(sender, collection, cx));
        cx.run_until_parked();
        workspace.update(cx, |ws, cx| ws.select(&api_id, cx));
        cx.run_until_parked();
        let api = workspace.read_with(cx, |ws, _| ws.api().expect("selected api").clone());
        let mut docs = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(800.), px(600.)), |window, cx| {
                let view = cx.new(|cx| DocsEditor::new(api.clone(), window, cx));
                docs = Some(view.clone());
                Root::new(view, window, cx)
            })
            .into();
        cx.run_until_parked();
        (workspace, api, docs.expect("docs editor"), window)
    }

    #[test]
    fn example_language_detects_json_html_and_plain() {
        assert_eq!(
            example_language(&example_with(Some("application/json; charset=utf-8"), "{}")),
            "json"
        );
        assert_eq!(example_language(&example_with(Some("text/html"), "<p>hi</p>")), "html");
        assert_eq!(example_language(&example_with(Some("application/xml"), "<a/>")), "html");
        assert_eq!(example_language(&example_with(None, "{\"ok\":true}")), "json");
        assert_eq!(example_language(&example_with(None, " [1, 2]")), "json");

        let oversized_json = format!("{{\"data\":\"{}\"}}", "x".repeat(SHOWN + 10));
        assert_eq!(
            example_language(&example_with(Some("application/json"), &oversized_json)),
            "json"
        );
        assert_eq!(example_language(&example_with(None, &oversized_json)), "text");
        assert_eq!(example_language(&example_with(None, "pong")), "text");
    }

    #[test]
    fn example_height_scales_and_clamps() {
        let size = px(13.);
        assert_eq!(example_height("", size), px(60.));

        let five_lines = "a\nb\nc\nd\ne";
        let mid = example_height(five_lines, size);
        assert!(mid > px(60.) && mid < px(260.));

        let wrapped = "a".repeat(200);
        assert!(example_height(&wrapped, size) > px(60.));

        let fifty_lines = "line\n".repeat(50);
        assert_eq!(example_height(&fifty_lines, size), px(260.));
    }

    #[gpui_kit::test]
    async fn docs_editor_opens_syncs_and_copies_full_example(cx: &mut TestAppContext) {
        let json_body = "{\n    \"ok\": true\n}".to_string();
        let large_body = "x".repeat(SHOWN + 500);
        let request = HttpRequest {
            method: HttpMethod::Get,
            uri: "https://example.test/orders".into(),
            examples: vec![
                Example {
                    name: "ok".into(),
                    status: 200,
                    headers: vec![("content-type".into(), "application/json".into())],
                    body: json_body.clone(),
                },
                Example {
                    name: "large".into(),
                    status: 200,
                    headers: vec![("content-type".into(), "text/plain".into())],
                    body: large_body.clone(),
                },
            ],
            ..Default::default()
        };
        let (_workspace, api, docs, window) = setup_docs_editor(request, cx);

        cx.update_window(window, |_, window, cx| {
            docs.update(cx, |docs, cx| docs.toggle_example(0, window, cx));
            window.render_frame(cx);
            let open = docs.read(cx).open.as_ref().expect("first example opened");
            assert_eq!(open.index, 0);
            assert_eq!(open.language, "json");
            assert_eq!(open.editor.read(cx).value().as_ref(), json_body);
        })
        .expect("open json example");

        cx.update_window(window, |_, window, cx| {
            docs.update(cx, |docs, cx| docs.toggle_example(1, window, cx));
            window.render_frame(cx);
            let open = docs.read(cx).open.as_ref().expect("large example opened");
            assert_eq!(open.index, 1);
            assert_eq!(open.language, "text");
            assert_eq!(open.editor.read(cx).value().len(), SHOWN);

            copy_example(large_body.clone(), window, cx);
            assert_eq!(
                cx.read_from_clipboard().and_then(|item| item.text()),
                Some(large_body.clone()),
            );

            docs.update(cx, |docs, cx| docs.toggle_example(1, window, cx));
            assert!(docs.read(cx).open.is_none());

            docs.update(cx, |docs, cx| docs.toggle_example(1, window, cx));
            assert!(docs.read(cx).open.is_some());
        })
        .expect("open and copy large example");

        api.update(cx, |api, cx| api.remove_example(1, cx));
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(docs.read(cx).open.is_none());

            docs.update(cx, |docs, cx| docs.toggle_example(0, window, cx));
            window.render_frame(cx);
            assert_eq!(docs.read(cx).open.as_ref().map(|open| open.index), Some(0));

            docs.update(cx, |docs, cx| docs.toggle_example(0, window, cx));
            assert!(docs.read(cx).open.is_none());
        })
        .expect("sync clears removed example");
    }

    #[gpui_kit::test]
    async fn docs_editor_builds_and_copies_markdown(cx: &mut TestAppContext) {
        let request = HttpRequest {
            method: HttpMethod::Get,
            uri: "https://api.example.com/orders/:order_id".into(),
            description: "Fetches order details.".into(),
            auth: cyberapi_core::auth::Auth::Bearer {
                token: "super-secret-token-value".into(),
            },
            query: vec![KvParam {
                key: "include".into(),
                value: "items".into(),
                description: "Related fields".into(),
                enabled: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        let (_workspace, _api, docs, window) = setup_docs_editor(request, cx);
        cx.update_window(window, |_, window, cx| {
            docs.update(cx, |docs, cx| docs.copy_markdown(window, cx));
            let copied = cx
                .read_from_clipboard()
                .and_then(|item| item.text())
                .expect("copied markdown");
            assert!(copied.contains("## orders"));
            assert!(copied.contains("`GET` `https://api.example.com/orders/:order_id`"));
            assert!(copied.contains("### Parameters"));
            assert!(copied.contains("`order_id`"));
            assert!(copied.contains("`include`"));
            assert!(!copied.contains("super-secret-token-value"));
        })
        .expect("copy markdown");
    }

    #[gpui_kit::test]
    async fn docs_fields_render_narrow_and_18px_without_panics(cx: &mut TestAppContext) {
        let request = HttpRequest {
            method: HttpMethod::Post,
            uri: "https://api.example.com/orders/:order_id".into(),
            variables: vec![KvParam {
                key: "order_id".into(),
                schema_type: "string".into(),
                required: Some(true),
                format: "uuid".into(),
                description: "订单唯一编号".into(),
                enabled: true,
                ..Default::default()
            }],
            query: vec![KvParam {
                key: "status".into(),
                value: "paid".into(),
                schema_type: "string".into(),
                required: Some(false),
                schema_enum: vec!["pending".into(), "paid".into(), "shipped".into()],
                description: "订单状态筛选条件".into(),
                enabled: true,
                ..Default::default()
            }],
            headers: vec![KvParam {
                key: "X-Trace-Id".into(),
                value: "abc".into(),
                schema_type: "string".into(),
                required: Some(true),
                description: "链路追踪标识".into(),
                enabled: true,
                ..Default::default()
            }],
            request_schema: Some(
                r#"{"type":"object","required":["customerId"],"properties":{"customerId":{"type":"string","description":"客户编号"},"items":{"type":"array","description":"商品明细列表"}}}"#.into(),
            ),
            ..Default::default()
        };
        let (_workspace, _api, _docs, window) = setup_docs_editor(request, cx);
        cx.update_window(window, |_, window, cx| {
            window.resize(size(px(460.), px(600.)));
            window.set_rem_size(px(18.));
            window.render_frame(cx);
        })
        .expect("render docs fields at 18px in narrow window");
    }

    #[gpui_kit::test]
    async fn status_and_tags_propagate_and_render_without_panics(cx: &mut TestAppContext) {
        use cyberapi_core::model::ApiStatus;
        use cyberapi_core::search::ApiFilter;

        let (workspace, api, _docs, window) = setup_docs_editor(HttpRequest::default(), cx);
        api.update(cx, |api, cx| {
            api.set_status(ApiStatus::Deprecated, cx);
            api.set_tags(vec!["#Auth".into(), " v1 ".into(), "Auth".into()], cx);
        });
        cx.run_until_parked();

        workspace.read_with(cx, |ws, _| {
            assert!(ws.has_status_or_tags());
            assert_eq!(ws.project_tags(), vec!["Auth", "v1"]);
            assert_eq!(ws.tabs()[0].status, ApiStatus::Deprecated);
            let id = ws.tabs()[0].id.clone();
            assert_eq!(ws.tree().get(&id).expect("node").status(), ApiStatus::Deprecated);
            assert_eq!(ws.tree().get(&id).expect("node").tags(), &["Auth", "v1"]);
        });

        workspace.update(cx, |ws, cx| {
            ws.set_filter(
                ApiFilter {
                    status: Some(ApiStatus::Deprecated),
                    tag: Some("auth".into()),
                },
                cx,
            );
            assert_eq!(ws.rows().len(), 1);
            ws.set_status_filter(Some(ApiStatus::Released), cx);
            assert!(ws.rows().is_empty());
            ws.clear_filter(cx);
            assert_eq!(ws.rows().len(), 1);
        });

        cx.update_window(window, |_, window, cx| {
            window.resize(size(px(460.), px(600.)));
            window.set_rem_size(px(18.));
            window.render_frame(cx);
        })
        .expect("render docs with status and tags");
    }
}
