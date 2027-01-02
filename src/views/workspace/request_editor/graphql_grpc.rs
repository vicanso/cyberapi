//! GraphQL and gRPC body editors, schema loading, formatting, and call controls.

use super::super::waited;
use super::super::{KEY_CONTEXT, Send as SendAction};
use super::RequestEditor;
use super::render_body::commentable_editor;
use crate::states::{ApiState, AppStore};
use crate::this_build;
use crate::views::graphql_hints;
use crate::views::template_hints::{self, HintSource};
use cyberapi_core::graphql::GraphQlBody;
use cyberapi_core::grpc::{FROM_REFLECTION, GrpcBody, MethodInfo};
use cyberapi_core::model::{ContentType, HttpMethod, HttpRequest};
use cyberapi_core::send::{self};
use cyberapi_core::template::Answers;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{EditorState, Input, InputEvent, InputState, RopeExt as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, PathPromptOptions,
    Styled as _, Subscription, WeakEntity, Window, div, px, relative, rems,
};
use rust_i18n::t;

/// A gRPC call's message editor: JSON, with the template hints.
pub(super) fn grpc_message_state(
    request: &HttpRequest,
    hints: &HintSource,
    window: &mut Window,
    cx: &mut Context<RequestEditor>,
) -> Entity<EditorState> {
    let message = if request.method == HttpMethod::Grpc {
        GrpcBody::read(&request.body).message
    } else {
        String::new()
    };
    let wrap = AppStore::global(cx).state().read(cx).prefs().text.wrap;
    cx.new(|cx| {
        let mut editor = EditorState::new(window, cx)
            .language("json")
            .line_number(true)
            .soft_wrap(wrap)
            .tab_size(crate::views::json_tab())
            .default_value(message);
        template_hints::complete_in(&mut editor, hints);
        editor
    })
}

/// The fields of a GraphQL body.
pub(super) struct GraphQlFields {
    pub(super) query: Entity<EditorState>,
    pub(super) variables: Entity<EditorState>,
    pub(super) operation: Entity<InputState>,
}

/// A GraphQL body's fields, filled from `request` when it is one. The
/// query is highlighted as GraphQL and the variables as JSON; both offer
/// the template hints, and the query the fields of `api`'s endpoint's
/// schema.
pub(super) fn graphql_fields(
    request: &HttpRequest,
    api: &Entity<ApiState>,
    hints: &HintSource,
    window: &mut Window,
    cx: &mut Context<RequestEditor>,
) -> GraphQlFields {
    let body = if request.content_type == ContentType::GraphQl {
        GraphQlBody::read(&request.body)
    } else {
        GraphQlBody::default()
    };
    let wrap = AppStore::global(cx).state().read(cx).prefs().text.wrap;
    let mut editor = |language: &'static str, text: String, cx: &mut Context<RequestEditor>| {
        cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .language(language)
                .line_number(true)
                .soft_wrap(wrap)
                .tab_size(crate::views::json_tab())
                .default_value(text);
            if language == "graphql" {
                graphql_hints::complete_in(&mut editor, api, hints);
            } else {
                template_hints::complete_in(&mut editor, hints);
            }
            editor
        })
    };
    let query = editor("graphql", body.query, cx);
    let variables = editor("json", body.variables, cx);
    let operation = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(t!("editor.graphql_operation").to_string())
            .default_value(body.operation_name)
    });
    GraphQlFields {
        query,
        variables,
        operation,
    }
}

fn grpc_method_menu(
    menu: PopupMenu,
    this: WeakEntity<RequestEditor>,
    current: &(String, String),
    methods: &[MethodInfo],
) -> PopupMenu {
    if methods.is_empty() {
        return menu.item(PopupMenuItem::label(t!("editor.grpc_no_methods").to_string()));
    }
    let mut menu = menu.max_h(px(420.)).scrollable(true);
    let mut service = "";
    for method in methods {
        // Each service's methods under its name.
        if method.service != service {
            service = &method.service;
            menu = menu.item(PopupMenuItem::label(service.to_string()));
        }
        let label = if method.client_streaming && method.server_streaming {
            format!("{} · {}", method.method, t!("editor.grpc_bidi_streaming"))
        } else if method.client_streaming {
            format!("{} · {}", method.method, t!("editor.grpc_client_streaming"))
        } else if method.server_streaming {
            format!("{} · {}", method.method, t!("editor.grpc_server_streaming"))
        } else {
            method.method.clone()
        };
        let (this, picked) = (this.clone(), (method.service.clone(), method.method.clone()));
        let checked = &picked == current;
        menu = menu.item(
            PopupMenuItem::new(label)
                .checked(checked)
                .on_click(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.choose_grpc_method(&picked.0, &picked.1, window, cx));
                }),
        );
    }
    menu
}

impl RequestEditor {
    pub(super) fn watch_graphql(
        fields: &GraphQlFields,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Subscription> {
        let mut watching = vec![
            cx.subscribe_in(&fields.query, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.save_graphql(cx);
                    this.mark_graphql_errors(cx);
                }
            }),
            cx.subscribe_in(&fields.variables, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.save_graphql(cx);
                }
            }),
            cx.subscribe_in(&fields.operation, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.save_graphql(cx);
                }
            }),
        ];
        watching.extend(template_hints::watch(&fields.query, window, cx));
        watching.extend(template_hints::watch(&fields.variables, window, cx));
        watching
    }

    /// A gRPC call's message, kept in its body as it changes.
    pub(super) fn watch_grpc(
        message: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Subscription> {
        let mut watching = vec![cx.subscribe_in(message, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.save_grpc(cx);
            }
        })];
        watching.extend(template_hints::watch(message, window, cx));
        watching
    }

    /// The call's body with the message as the editor holds it.
    pub(super) fn grpc_body(&self, cx: &App) -> String {
        let mut body = GrpcBody::read(&self.api.read(cx).request().body);
        body.message = self.grpc_message.read(cx).value().to_string();
        body.to_body()
    }

    fn save_grpc(&mut self, cx: &mut Context<Self>) {
        if self.api.read(cx).request().method != HttpMethod::Grpc {
            return;
        }
        let body = self.grpc_body(cx);
        self.api.update(cx, |api, cx| api.set_body(body, cx));
    }

    pub(super) fn set_grpc_message(&mut self, message: String, window: &mut Window, cx: &mut Context<Self>) {
        self.grpc_message
            .update(cx, |editor, cx| editor.set_value(message, window, cx));
        self.save_grpc(cx);
    }

    /// Calls `service`'s `method`. A message not written yet — empty, or the
    /// example of the method chosen before — becomes the new one's example.
    fn choose_grpc_method(&mut self, service: &str, method: &str, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.api.read(cx).grpc_example(cx);
        let example = self
            .api
            .update(cx, |api, cx| api.choose_grpc_method(service, method, cx));
        let written = self.grpc_message.read(cx).value().trim().to_string();
        let untouched = written.is_empty() || before.is_some_and(|before| before.trim() == written);
        if let Some(example) = example.filter(|_| untouched) {
            self.set_grpc_message(example, window, cx);
        }
    }

    /// Before asking the server something for the request (its schema, its
    /// reflection): what the fields hold is the request's — the address
    /// still being typed too (#56) — and there is an address to ask.
    fn ready_to_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.flush(cx);
        if self.api.read(cx).request().uri.trim().is_empty() {
            window.push_notification(Notification::error(t!("editor.address_first").to_string()), cx);
            self.uri.update(cx, |input, cx| input.focus(window, cx));
            return false;
        }
        true
    }

    /// The `.proto` files the reader picks, compiled for the definitions.
    fn import_protos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        let api = self.api.downgrade();
        window
            .spawn(cx, async move |cx| {
                if let Ok(Ok(Some(paths))) = picked.await
                    && !paths.is_empty()
                {
                    let _ = api.update(cx, |api, cx| api.import_protos(paths, cx));
                }
            })
            .detach();
    }

    /// The message indented, as the JSON body's Format does.
    fn format_grpc_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.grpc_message.read(cx).value().to_string();
        match send::format_json(&text) {
            Ok(pretty) => self.set_grpc_message(pretty, window, cx),
            Err(problem) => {
                let message = t!("editor.grpc_message_broken", reason = problem).to_string();
                window.push_notification(Notification::error(message), cx);
            }
        }
    }

    fn render_grpc_stream_actions(
        &self,
        body: &GrpcBody,
        open: bool,
        finished: bool,
        cx: &mut Context<Self>,
    ) -> impl FnOnce(gpui_kit::Div) -> gpui_kit::Div {
        let muted = cx.theme().muted_foreground;
        let both_streams = body.both_streams();
        let send_btn = crate::views::design::compact_button(Button::new("grpc-send-message").primary())
            .icon(gpui_kit::assets::IconName::Send)
            .label(t!("editor.ws_send_message").to_string())
            .disabled(!open || finished)
            .tooltip_with_action(t!("editor.ws_send_message").to_string(), &SendAction, Some(KEY_CONTEXT))
            .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)));
        let end_btn = (!both_streams).then(|| {
            crate::views::design::compact_button(Button::new("grpc-end-send").ghost())
                .label(t!("editor.grpc_end_send").to_string())
                .disabled(!open || finished)
                .tooltip(t!("editor.grpc_end_send_about").to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.api.update(cx, |api, cx| api.finish_grpc(cx));
                }))
        });
        move |row: gpui_kit::Div| {
            row.child(send_btn)
                .when_some(end_btn, |row, btn| row.child(btn))
                .when(!open, |row| {
                    row.child(div().min_w_0().overflow_hidden().text_xs().text_color(muted).child(
                        crate::views::ellipsis_text(if this_build::streams_bodies() {
                            t!("editor.grpc_message_hint").to_string()
                        } else {
                            t!("editor.grpc_stream_desktop_only").to_string()
                        }),
                    ))
                })
        }
    }

    fn render_grpc_method_button(
        &self,
        body: &GrpcBody,
        methods: Vec<MethodInfo>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        // The service by its own name: the package is in the menu.
        let chosen = (!body.service.is_empty()).then(|| {
            let service = body.service.rsplit('.').next().unwrap_or(&body.service);
            format!("{service}/{}", body.method)
        });
        let this = cx.entity().downgrade();
        let current = (body.service.clone(), body.method.clone());
        crate::views::design::compact_button(Button::new("grpc-method").ghost())
            .when(!body.service.is_empty(), |this| this.tooltip(body.path()))
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .min_w_0()
                    .child(div().min_w_0().overflow_hidden().child(crate::views::ellipsis_text(
                        chosen.unwrap_or_else(|| t!("editor.grpc_choose_method").to_string()),
                    )))
                    .child(Icon::new(IconName::ChevronDown).xsmall().text_color(muted)),
            )
            .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
                grpc_method_menu(menu, this.clone(), &current, &methods)
            })
            .into_any_element()
    }

    fn render_grpc_toolbar(&self, cx: &mut Context<Self>) -> gpui_kit::Div {
        let muted = cx.theme().muted_foreground;
        let (body, known, loading, open, finished) = {
            let api = self.api.read(cx);
            (
                api.grpc_body(),
                api.grpc_definitions(cx),
                api.loading_grpc(),
                api.call_open(),
                api.call_finished(),
            )
        };
        let methods = known
            .as_ref()
            .map(|known| known.definitions.methods())
            .unwrap_or_default();
        let source = match known.as_ref().map(|known| known.source.as_str()) {
            Some(FROM_REFLECTION) => t!("editor.grpc_from_reflection").to_string(),
            Some(files) => t!("editor.grpc_from_files", files = files).to_string(),
            None => t!("editor.grpc_no_source").to_string(),
        };
        h_flex()
            .min_h(px(34.))
            .flex_wrap()
            .gap_x_2()
            .gap_y_1()
            .px_3()
            .py_1()
            .items_center()
            .border_b_1()
            .border_color(crate::views::design::subtle_hairline(cx))
            .child(self.render_grpc_method_button(&body, methods, cx))
            .child(
                crate::views::design::compact_button(Button::new("grpc-reflect").ghost())
                    .icon(gpui_kit::assets::IconName::ListTree)
                    .label(t!("editor.grpc_reflect").to_string())
                    .loading(loading)
                    .tooltip(t!("editor.grpc_reflect_about").to_string())
                    .on_click(cx.listener(|this, _, window, cx| {
                        if this.ready_to_ask(window, cx) {
                            this.api.update(cx, |api, cx| api.load_grpc_reflection(cx));
                        }
                    })),
            )
            .when(this_build::reads_files(), |this| {
                this.child(
                    crate::views::design::compact_button(Button::new("grpc-import").ghost())
                        .icon(gpui_kit::assets::IconName::FileCode)
                        .label(t!("editor.grpc_import").to_string())
                        .disabled(loading)
                        .on_click(cx.listener(|this, _, window, cx| this.import_protos(window, cx))),
                )
            })
            .child(
                crate::views::design::compact_icon_button(Button::new("grpc-example").ghost())
                    .icon(gpui_kit::assets::IconName::Braces)
                    .tooltip(t!("editor.grpc_example").to_string())
                    .disabled(body.service.is_empty())
                    .on_click(cx.listener(|this, _, window, cx| {
                        if let Some(example) = this.api.read(cx).grpc_example(cx) {
                            this.set_grpc_message(example, window, cx);
                        }
                    })),
            )
            .child(
                crate::views::design::compact_icon_button(Button::new("grpc-format").ghost())
                    .icon(gpui_kit::assets::IconName::WandSparkles)
                    .tooltip(t!("editor.format").to_string())
                    .on_click(cx.listener(|this, _, window, cx| this.format_grpc_message(window, cx))),
            )
            .when(body.client_streams(), |this| {
                self.render_grpc_stream_actions(&body, open, finished, cx)(this)
            })
            .child(
                h_flex()
                    .flex_1()
                    .min_w(rems(6.5))
                    .justify_end()
                    .overflow_hidden()
                    .text_xs()
                    .text_color(muted)
                    .child(crate::views::ellipsis_text(source)),
            )
    }

    /// A gRPC call's body: which method it calls and where its definitions
    /// come from, then its message.
    pub(super) fn render_grpc(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .flex_1()
            .min_h_0()
            .child(self.render_grpc_toolbar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(commentable_editor(&self.grpc_message)),
            )
            .into_any_element()
    }

    /// The GraphQL fields as the body they make.
    pub(super) fn graphql_body(&self, cx: &App) -> String {
        GraphQlBody {
            query: self.graphql.query.read(cx).value().to_string(),
            variables: self.graphql.variables.read(cx).value().to_string(),
            operation_name: self.graphql.operation.read(cx).value().trim().to_string(),
        }
        .to_body()
    }

    fn save_graphql(&mut self, cx: &mut Context<Self>) {
        // A gRPC call keeps its content type unused: the fields are hidden.
        let request = self.api.read(cx).request();
        if request.content_type != ContentType::GraphQl || request.method == HttpMethod::Grpc {
            return;
        }
        let body = self.graphql_body(cx);
        self.api.update(cx, |api, cx| api.set_body(body, cx));
    }

    /// The GraphQL fields made again from the request.
    pub(super) fn rebuild_graphql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let request = self.api.read(cx).request().clone();
        self.graphql = graphql_fields(&request, &self.api, &self.hints, window, cx);
        let watching = Self::watch_graphql(&self.graphql, window, cx);
        self._subscriptions.extend(watching);
        self.marked = None;
        self.mark_graphql_errors(cx);
    }

    /// #70: where the shown response's errors are, marked in the query it
    /// was sent with — while the query is that one still: once it changes,
    /// the places are someone else's.
    pub(super) fn mark_graphql_errors(&mut self, cx: &mut Context<Self>) {
        let query = self.graphql.query.read(cx).value().to_string();
        let api = self.api.read(cx);
        let found = api
            .shown_response()
            .filter(|_| api.request().content_type == ContentType::GraphQl)
            .filter(|response| {
                response.request.content_type == ContentType::GraphQl
                    && GraphQlBody::read(&response.request.body).query == query
            });
        // What is marked already is not read again (PERF-2).
        let key = found.map(|response| (response.id.clone(), query.clone()));
        if key == self.marked {
            return;
        }
        let places = found
            .map(|response| api.graphql_errors(response).places.clone())
            .unwrap_or_default();
        self.marked = key;
        let marks: Vec<gpui_kit::base::input::Diagnostic> = places
            .into_iter()
            .map(|place| {
                // The word the place starts, or its one character.
                let line = query.lines().nth(place.line - 1).unwrap_or_default();
                let start = place.column - 1;
                let word = line
                    .chars()
                    .skip(start)
                    .take_while(|ch| ch.is_alphanumeric() || *ch == '_')
                    .count()
                    .max(1);
                let at =
                    |column: usize| gpui_kit::component::input::Position::new((place.line - 1) as u32, column as u32);
                gpui_kit::base::input::Diagnostic {
                    range: at(start)..at(start + word),
                    severity: gpui_kit::base::input::DiagnosticSeverity::Error,
                    message: place.message.into(),
                    ..Default::default()
                }
            })
            .collect();
        self.graphql.query.update(cx, |editor, cx| {
            if let Some(set) = editor.diagnostics_mut() {
                set.clear();
                set.extend(marks);
            }
            cx.notify();
        });
    }

    /// A GraphQL body: the query over the variables, with the operation to
    /// run beside the variables' title.
    pub(super) fn render_graphql(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let editor = commentable_editor;
        v_flex()
            .flex_1()
            .min_h_0()
            .child(div().flex_1().min_h_0().relative().child(editor(&self.graphql.query)))
            .child(
                h_flex()
                    .min_h(px(34.))
                    .py_1()
                    .px_3()
                    .flex_wrap()
                    .gap_x_2()
                    .gap_y_1()
                    .items_center()
                    .overflow_hidden()
                    .border_t_1()
                    .border_color(crate::views::design::subtle_hairline(cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w(rems(7.5))
                            .overflow_hidden()
                            .text_xs()
                            .text_color(muted)
                            .child(crate::views::ellipsis_text(t!("editor.graphql_variables").to_string())),
                    )
                    .child(
                        h_flex()
                            .flex_initial()
                            .min_w_0()
                            .gap_1p5()
                            .items_center()
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(t!("editor.graphql_operation_label").to_string()),
                            )
                            .child(
                                div()
                                    .w(rems(10.5))
                                    .min_w(rems(5.))
                                    .max_w_full()
                                    .flex_initial()
                                    .child(crate::views::design::compact_input(Input::new(&self.graphql.operation))),
                            ),
                    ),
            )
            .child(
                div()
                    .h(relative(0.35))
                    .flex_none()
                    .relative()
                    .child(editor(&self.graphql.variables)),
            )
            .into_any_element()
    }

    /// Asks the endpoint for its schema, once there is an address to ask.
    pub(super) fn fetch_schema(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ready_to_ask(window, cx) {
            self.api.update(cx, |api, cx| api.ask_schema(cx));
        }
    }

    pub(super) fn schema_actions(&self, cx: &mut Context<Self>) -> super::super::schema_browser::SchemaActions {
        let fetch_ed = cx.entity().downgrade();
        let fetch = std::rc::Rc::new(move |window: &mut Window, cx: &mut App| {
            let _ = fetch_ed.update(cx, |this, cx| this.fetch_schema(window, cx));
        });
        let load_sdl = this_build::reads_files().then(|| {
            let sdl_ed = cx.entity().downgrade();
            std::rc::Rc::new(move |window: &mut Window, cx: &mut App| {
                let _ = sdl_ed.update(cx, |this, cx| this.load_graphql_sdl(window, cx));
            }) as super::super::schema_browser::SchemaCallback
        });
        super::super::schema_browser::SchemaActions { fetch, load_sdl }
    }

    /// Picks a local `.graphql` / `.gql` SDL file, parses it, caches it on the
    /// workspace for autocomplete, and opens the schema browser.
    pub(super) fn load_graphql_sdl(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        let editor = cx.entity().downgrade();
        window
            .spawn(cx, async move |cx| {
                let Ok(Ok(Some(paths))) = picked.await else { return };
                let Some(path) = paths.into_iter().next() else { return };
                let parsed = cx
                    .background_spawn(async move {
                        let text = this_build::read_text(&path)?;
                        cyberapi_core::graphql_schema::Schema::from_sdl(&text)
                    })
                    .await;
                let _ = cx.update(|window, cx| match parsed {
                    Ok(schema) => {
                        let _ = editor.update(cx, |this, cx| {
                            let schema = std::sync::Arc::new(schema);
                            let count = schema.type_count();
                            this.api.update(cx, |api, cx| api.set_schema(schema.clone(), cx));
                            let note = crate::i18n::counted("editor.graphql_sdl_loaded", count);
                            window.push_notification(Notification::success(note), cx);
                            let actions = this.schema_actions(cx);
                            let query = this.graphql.query.clone();
                            super::super::schema_browser::open_schema_browser(schema, query, actions, window, cx);
                        });
                    }
                    Err(why) => {
                        let note = t!("editor.graphql_sdl_failed", why = why).to_string();
                        window.push_notification(Notification::error(note), cx);
                    }
                });
            })
            .detach();
    }

    /// The GraphQL query indented (#70), and its variables, as the JSON
    /// body's Format does. A query not complete stays as it is, and says
    /// why.
    pub(super) fn format_graphql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.graphql.query.read(cx).value().to_string();
        match cyberapi_core::graphql_format::format_query(&query) {
            Ok(formatted) if formatted != query => {
                self.graphql.query.update(cx, |editor, cx| {
                    // #75: the caret stays by the same word, not at the start.
                    let caret = cyberapi_core::graphql_format::caret_after_format(&query, editor.cursor(), &formatted);
                    editor.set_value(formatted, window, cx);
                    let position = editor.text().offset_to_position(caret);
                    editor.set_cursor_position(position, window, cx);
                });
            }
            Ok(_) => {}
            Err(why) => {
                use cyberapi_core::graphql_format::Unformatted;
                let reason = match why {
                    Unformatted::StringNotClosed => t!("editor.graphql_string_not_closed"),
                    Unformatted::Brackets => t!("editor.graphql_brackets"),
                    Unformatted::NotGraphQl(ch) => t!("editor.graphql_not_graphql", ch = ch),
                };
                let message = t!("editor.graphql_query_incomplete", reason = reason).to_string();
                window.push_notification(Notification::warning(message), cx);
            }
        }
        let text = self.graphql.variables.read(cx).value().to_string();
        if !text.trim().is_empty() {
            match send::format_json(&text) {
                Ok(pretty) => {
                    self.graphql
                        .variables
                        .update(cx, |editor, cx| editor.set_value(pretty, window, cx));
                }
                Err(problem) => {
                    let message = t!("editor.graphql_variables_broken", reason = problem).to_string();
                    window.push_notification(Notification::error(message), cx);
                }
            }
        }
        self.save_graphql(cx);
    }

    /// E3: subscribe over WebSocket. A page's bridge relays none, as for a
    /// WebSocket API. Once it is running the button is the stream's Stop.
    pub(super) fn graphql_subscribe_button(&self, compact: bool, cx: &mut Context<Self>) -> Button {
        Button::new("request-send")
            .primary()
            .small()
            .flex_none()
            .icon(gpui_kit::assets::IconName::Plug)
            .when(!compact, |btn| btn.label(t!("editor.graphql_subscribe").to_string()))
            .disabled(!this_build::opens_sockets())
            .tooltip(match this_build::opens_sockets() {
                true => t!("editor.graphql_subscribe_about").to_string(),
                false => t!("editor.graphql_ws_desktop_only").to_string(),
            })
            .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
    }

    /// E2: a client or bidirectional call's button: connect, give up
    /// connecting, or close it. A page's bridge relays none.
    pub(super) fn grpc_call_button(
        &self,
        sending: Option<web_time::Instant>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        let open = self.api.read(cx).call_open();
        match sending {
            Some(started) => Button::new("request-send")
                .danger()
                .small()
                .flex_none()
                .label(format!(
                    "{} {}",
                    if open {
                        t!("editor.ws_disconnect")
                    } else {
                        t!("editor.cancel_send")
                    },
                    waited(started, open)
                ))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.api
                        .update(cx, |api, cx| api.send_or_cancel(Answers::default(), cx));
                })),
            None => Button::new("request-send")
                .primary()
                .small()
                .flex_none()
                .icon(gpui_kit::assets::IconName::Plug)
                .when(!compact, |btn| btn.label(t!("editor.ws_connect").to_string()))
                .disabled(!this_build::streams_bodies())
                .tooltip(match this_build::streams_bodies() {
                    true => t!("editor.grpc_connect_about").to_string(),
                    false => t!("editor.grpc_stream_desktop_only").to_string(),
                })
                .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
        }
    }

    /// E1: a WebSocket's button: connect, give up connecting, or close it.
    pub(super) fn socket_button(
        &self,
        sending: Option<web_time::Instant>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        let open = self.api.read(cx).socket_open();
        match sending {
            Some(started) => Button::new("request-send")
                .danger()
                .small()
                .flex_none()
                .label(format!(
                    "{} {}",
                    if open {
                        t!("editor.ws_disconnect")
                    } else {
                        t!("editor.cancel_send")
                    },
                    waited(started, open)
                ))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.api
                        .update(cx, |api, cx| api.send_or_cancel(Answers::default(), cx));
                })),
            None => Button::new("request-send")
                .primary()
                .small()
                .flex_none()
                .icon(gpui_kit::assets::IconName::Plug)
                .when(!compact, |btn| btn.label(t!("editor.ws_connect").to_string()))
                // A page's bridge relays no WebSocket.
                .disabled(!this_build::opens_sockets())
                .tooltip(match this_build::opens_sockets() {
                    true => t!("editor.ws_connect_about").to_string(),
                    false => t!("editor.ws_desktop_only").to_string(),
                })
                .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
        }
    }
}
