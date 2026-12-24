//! The selected API's request (M4): method, environment and URI, the send
//! button, and the Body / Query / Header / Auth tabs. One per selected API;
//! everything it edits goes to the API's `ApiState`.

// The action, named apart from the `Send` trait.
use super::auth_editor::{AuthEditor, AuthFor};
use super::prompt_dialog::open_prompt_dialog;
use super::{KEY_CONTEXT, Send as SendAction, ToggleComment, method_color};
use crate::json_view_local::JsonView;
use crate::states::{ApiEvent, ApiState, AppStore, WorkspaceState};
use crate::this_build;
use crate::views::graphql_hints;
use crate::views::json_tree::{JsonTree, json_view_switch};
use crate::views::kv_editor::{KvEditor, KvEvent, KvOptions};
use crate::views::open_variables_dialog;
use crate::views::template_hints::{self, HintSource};
use cyberapi_core::graphql::GraphQlBody;
use cyberapi_core::grpc::{FROM_REFLECTION, GrpcBody};
use cyberapi_core::import::{format_uri_with_query, parse_uri_into_query, request_from_curl, split_url};
use cyberapi_core::model::{ContentType, HttpMethod, HttpRequest, VariableCategory, split_env_prefix};
use cyberapi_core::prefs::RequestTab;
use cyberapi_core::send::{self, form_fields, unsent_body};
use cyberapi_core::template::Answers;
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::dialog::ANIMATION_DURATION;
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState, RopeExt as _};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    Window, div, px, relative, rems,
};
use rust_i18n::t;
use std::collections::HashMap;
use std::time::Duration;

/// How long after the last keystroke the JSON body is checked.
const JSON_CHECK_AFTER: Duration = Duration::from_millis(300);

/// The headers one types most, offered in the header list's menu: the
/// name, and the value's usual start.
pub(super) const COMMON_HEADERS: [(&str, &str); 7] = [
    ("Content-Type", "application/json"),
    ("Accept", "application/json"),
    ("Authorization", "Bearer "),
    ("Cache-Control", "no-cache"),
    ("Cookie", ""),
    ("User-Agent", ""),
    ("X-Requested-With", "XMLHttpRequest"),
];

/// A header list's line as text, for its bulk editor (#43).
pub(super) const HEADER_EXAMPLE: &str = "Accept: application/json";

/// The editor column's share of what the tree leaves, as the presets set
/// it (F4.14).
pub const EDITOR_SHARES: [f32; 3] = [0.3, 0.5, 0.7];

pub enum RequestEditorEvent {
    /// A preset asks for the editor column at this share (F4.14).
    EditorShare(f32),
}

impl EventEmitter<RequestEditorEvent> for RequestEditor {}

pub struct RequestEditor {
    workspace: Entity<WorkspaceState>,
    api: Entity<ApiState>,
    uri: Entity<InputState>,
    uri_hints: Entity<template_hints::InputHints>,
    body: Entity<EditorState>,
    /// R1: editable `Content-Type` header override for `ContentType::Binary`
    /// (placeholder shows the MIME type guessed from the selected filename).
    binary_content_type: Entity<InputState>,
    /// A GraphQL body's query, variables and operation, edited apart and
    /// kept together (`cyberapi_core::graphql::GraphQlBody`).
    graphql: GraphQlFields,
    /// #71: the API's own sending settings.
    settings: Entity<super::request_settings::RequestSettingsView>,
    /// A1: what its answers are checked against.
    assertions: Entity<super::assertions_editor::AssertionsEditor>,
    /// A5: pre-request / post-response JavaScript editor.
    scripts: Entity<super::scripts_editor::ScriptsEditor>,
    /// F3.
    docs: Entity<super::docs_editor::DocsEditor>,
    /// The response whose GraphQL errors the query marks, and the query it
    /// was sent with (#70).
    marked: Option<(String, String)>,
    /// A gRPC call's message (`cyberapi_core::grpc::GrpcBody`); the rest of
    /// the call is the API state's.
    grpc_message: Entity<EditorState>,
    form: Entity<KvEditor>,
    /// F12: URL `:param` and `{param}` path parameters, stored in
    /// `HttpRequest.variables`.
    path_params: Entity<KvEditor>,
    /// F12 / Q-1: remembers a path parameter's row while editing the URI so
    /// changing `:u` -> `:user_id` or temporarily removing a placeholder
    /// does not leave ghost variables in `HttpRequest.variables` or lose
    /// the value, description or recorded schema.
    path_drafts: HashMap<String, cyberapi_core::model::KvParam>,
    query: Entity<KvEditor>,
    headers: Entity<KvEditor>,
    auth: Entity<AuthEditor>,
    /// Redraws the elapsed time while a request is out.
    ticker: Option<Task<()>>,
    /// Why the JSON body would not parse, worked out once typing stops.
    json_problem: Option<String>,
    /// A10: why the JSON body does not conform to its `request_schema`.
    schema_problem: Option<String>,
    /// The `active_request_schema` last checked by `check_json` (BUG-10).
    checked_schema: Option<String>,
    /// That being worked out; a newer change drops it.
    json_check: Task<()>,
    /// The body as a tree, when this API's JSON is shown that way.
    json_tree: Entity<JsonTree>,
    /// `Some` while this API is showing the reader's choice. `None` follows
    /// the saved default, including when that default changes.
    body_as_tree: Option<bool>,
    /// Whether the body editor wraps long lines (F14.7).
    wrap: bool,
    /// Whether query parameters are edited directly in the URL input (`?k=v`)
    /// instead of the standalone Query table (`TextPrefs::query_in_url`, R5).
    query_in_url: bool,
    /// What typing `{{` in the body or a value offers (M6).
    hints: HintSource,
    column_slot: super::column_slot::ColumnSlot,
    _subscriptions: Vec<Subscription>,
}

/// Formats the URL input text from `request` according to `query_in_url` (R5),
/// stripping the leading `{{ENV}}` prefix which is shown in the environment picker.
fn uri_field_text(request: &HttpRequest, query_in_url: bool) -> String {
    if query_in_url {
        let full = format_uri_with_query(&request.uri, &request.query);
        split_env_prefix(&full).1.to_string()
    } else {
        split_env_prefix(&request.uri).1.to_string()
    }
}

/// Wraps `state` in a full-bleed pane that handles `Ctrl + /` (`Cmd + /` on
/// macOS) by toggling line comments (`#` for GraphQL, `//` for JSON/body).
fn commentable_editor(state: &Entity<EditorState>) -> gpui_kit::Div {
    let editor = state.clone();
    div()
        .absolute()
        .inset_0()
        .on_action(move |_: &ToggleComment, window, cx| {
            editor.update(cx, |editor, cx| {
                let marker = if editor.language_name().as_ref() == "graphql" {
                    "#"
                } else {
                    "//"
                };
                let text = editor.value().to_string();
                let selected = editor.selected_range();
                let (range, replacement, next_selection) = send::toggle_line_comment(&text, selected, marker);
                editor.set_selected_range(range, cx);
                editor.replace(replacement, window, cx);
                editor.set_selected_range(next_selection, cx);
            });
        })
        .child(Editor::new(state).w_full().h_full().bordered(false))
}

/// The body editor for a content type: JSON and XML (in HTML's grammar)
/// are highlighted (tree-sitter on desktop, syntect on the web). Long
/// lines wrap as the settings say (F14.7).
fn body_state(
    request: &HttpRequest,
    hints: &HintSource,
    window: &mut Window,
    cx: &mut Context<RequestEditor>,
) -> Entity<EditorState> {
    let language = match request.content_type {
        ContentType::Json => "json",
        ContentType::Xml => "html",
        _ => "text",
    };
    let text = if request.content_type.is_key_value() || request.content_type == ContentType::Binary {
        String::new()
    } else {
        request.body.clone()
    };
    let wrap = AppStore::global(cx).state().read(cx).prefs().text.wrap;
    cx.new(|cx| {
        let mut body = EditorState::new(window, cx)
            .language(language)
            .line_number(true)
            .soft_wrap(wrap)
            .tab_size(crate::views::json_tab())
            .default_value(text);
        template_hints::complete_in(&mut body, hints);
        crate::views::fix_editor_search(cx);
        body
    })
}

/// What the body type menu calls a content type: its MIME type, GraphQL, or
/// Binary / File (since a binary file's MIME follows its filename).
fn content_type_label(content_type: ContentType) -> String {
    match content_type {
        ContentType::Binary => t!("editor.body_binary").to_string(),
        ContentType::GraphQl => "GraphQL".to_string(),
        other => other.as_str().to_string(),
    }
}

fn content_type_header(headers: &[cyberapi_core::model::KvParam]) -> String {
    headers
        .iter()
        .rev()
        .find(|kv| kv.enabled && kv.key.trim().eq_ignore_ascii_case("content-type"))
        .map(|kv| kv.value.clone())
        .unwrap_or_default()
}

/// A gRPC call's message editor: JSON, with the template hints.
fn grpc_message_state(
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
        crate::views::fix_editor_search(cx);
        editor
    })
}

/// The fields of a GraphQL body.
struct GraphQlFields {
    query: Entity<EditorState>,
    variables: Entity<EditorState>,
    operation: Entity<InputState>,
}

/// A GraphQL body's fields, filled from `request` when it is one. The
/// query is highlighted as GraphQL and the variables as JSON; both offer
/// the template hints, and the query the fields of `api`'s endpoint's
/// schema.
fn graphql_fields(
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
            crate::views::fix_editor_search(cx);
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

/// Names the address menu can put in front of the URI. Adding a variable
/// writes a blank row at once (`VariablesState::add`); with no name it
/// draws as an empty band, and choosing it would write `{{}}`.
fn prefix_choices(variables: &[(String, String)]) -> Vec<&(String, String)> {
    variables.iter().filter(|(name, _)| !name.trim().is_empty()).collect()
}

/// What the address field says while empty: a gRPC call's address is
/// `host:port` more often than a URL, and it takes no cURL command (#73).
fn uri_placeholder(method: HttpMethod) -> String {
    match method {
        HttpMethod::Grpc => t!("editor.grpc_uri_placeholder"),
        HttpMethod::WebSocket => t!("editor.ws_uri_placeholder"),
        _ => t!("editor.uri_placeholder"),
    }
    .to_string()
}

/// How many of the settings an API sets of its own (#71).
fn overridden(settings: &cyberapi_core::prefs::RequestSettings) -> usize {
    let timeouts = [
        settings.timeouts.connect,
        settings.timeouts.write,
        settings.timeouts.read,
    ];
    timeouts.iter().filter(|seconds| **seconds > 0).count()
        + usize::from(settings.follow_redirects.is_some())
        + usize::from(settings.accept_invalid_certs.is_some())
        + usize::from(settings.http_version.is_some())
}

impl RequestEditor {
    pub fn new(
        workspace: Entity<WorkspaceState>,
        api: Entity<ApiState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let request = api.read(cx).request().clone();
        let query_in_url = AppStore::global(cx).state().read(cx).prefs().text.query_in_url;
        let uri = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(uri_placeholder(request.method))
                .default_value(uri_field_text(&request, query_in_url))
        });
        let hints = HintSource::for_api(&workspace, &api);
        let uri_hints = cx.new(|cx| template_hints::InputHints::new(uri.clone(), hints.clone(), cx));
        let body = body_state(&request, &hints, window, cx);
        let binary_content_type = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(send::guessed_binary_content_type(&request.body))
                .default_value(content_type_header(&request.headers))
        });
        let graphql = graphql_fields(&request, &api, &hints, window, cx);
        let grpc_message = grpc_message_state(&request, &hints, window, cx);
        // Values that are templates offer the hints.
        let kv = |list, options, hints: Option<&HintSource>, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let kv = KvEditor::new(list, options, window, cx);
                match hints {
                    Some(hints) => kv.hints(hints.clone()),
                    None => kv,
                }
            })
        };
        let fields = form_fields(&request.body);
        let form = kv(
            &fields,
            KvOptions {
                files: request.content_type == ContentType::Multipart,
                ..Default::default()
            },
            Some(&hints),
            window,
            cx,
        );
        let path_drafts: HashMap<String, cyberapi_core::model::KvParam> = request
            .variables
            .iter()
            .filter(|kv| !kv.key.trim().is_empty())
            .map(|kv| (kv.key.trim().to_string(), kv.clone()))
            .collect();
        let path_list = cyberapi_core::model::sync_path_variables(&request.uri, &request.variables);
        let path_params = kv(
            &path_list,
            KvOptions {
                fixed_keys: true,
                example: "id: 1",
                ..Default::default()
            },
            Some(&hints),
            window,
            cx,
        );
        let query = kv(
            &request.query,
            KvOptions {
                example: "page: 1",
                ..Default::default()
            },
            Some(&hints),
            window,
            cx,
        );
        let headers = kv(
            &request.headers,
            KvOptions {
                presets: &COMMON_HEADERS,
                example: HEADER_EXAMPLE,
                ..Default::default()
            },
            Some(&hints),
            window,
            cx,
        );
        let auth = {
            let (api, workspace) = (api.clone(), workspace.clone());
            cx.new(|cx| AuthEditor::new(AuthFor::Api(api), workspace, window, cx))
        };
        let settings = {
            let api = api.clone();
            cx.new(|cx| super::request_settings::RequestSettingsView::new(api, window, cx))
        };
        let assertions = {
            let (workspace, api) = (workspace.clone(), api.clone());
            cx.new(|cx| super::assertions_editor::AssertionsEditor::new(workspace, api, window, cx))
        };
        let scripts = {
            let (workspace, api) = (workspace.clone(), api.clone());
            cx.new(|cx| super::scripts_editor::ScriptsEditor::new(workspace, api, window, cx))
        };
        let docs = {
            let api = api.clone();
            cx.new(|cx| super::docs_editor::DocsEditor::new(api, window, cx))
        };
        let mut subscriptions = vec![
            cx.observe(&api, |this, _, cx| {
                this.follow_sending(cx);
                this.mark_graphql_errors(cx);
                if this.active_request_schema(cx) != this.checked_schema {
                    this.check_json(cx);
                }
                cx.notify();
            }),
            cx.observe(&workspace, |this, _, cx| {
                if this.active_request_schema(cx) != this.checked_schema {
                    this.check_json(cx);
                }
                cx.notify();
            }),
            cx.subscribe_in(&api, window, |this, _, event, window, cx| match event {
                ApiEvent::RequestReplaced => this.reload(window, cx),
                ApiEvent::NotSent(message) => {
                    window.push_notification(Notification::error(message.clone()), cx);
                }
                ApiEvent::NoEnvironment { name, within } => {
                    let message = match within {
                        Some(within) => t!("editor.environment_missing_in", name = name, within = within),
                        None => t!("editor.environment_missing", name = name),
                    }
                    .to_string();
                    window.push_notification(Notification::error(message), cx);
                }
                ApiEvent::EnvUnset(name) => {
                    let message = t!("editor.env_unset", name = name).to_string();
                    window.push_notification(Notification::error(message), cx);
                }
                ApiEvent::GraphQlVariables(reason) => {
                    let message = t!("editor.graphql_variables_broken", reason = reason).to_string();
                    window.push_notification(Notification::error(message), cx);
                }
                ApiEvent::Code(target, code) => {
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(code.clone()));
                    window.push_notification(Notification::success(crate::views::copied_code(*target, code)), cx);
                }
                ApiEvent::Saved(path) => {
                    window.push_notification(Notification::success(t!("export.saved", path = path).to_string()), cx);
                }
                ApiEvent::NotSaved(message) => {
                    window.push_notification(Notification::error(message.clone()), cx);
                }
                ApiEvent::NoSchema(reason) => {
                    let message = t!("editor.graphql_no_schema", reason = reason).to_string();
                    window.push_notification(Notification::error(message), cx);
                }
                ApiEvent::GrpcDefinitions { methods, example } => {
                    let message = crate::i18n::counted("editor.grpc_loaded", *methods);
                    window.push_notification(Notification::success(message), cx);
                    if let Some(example) = example
                        && this.grpc_message.read(cx).value().trim().is_empty()
                    {
                        this.set_grpc_message(example.clone(), window, cx);
                    }
                }
                ApiEvent::NoGrpcDefinitions(reason) => {
                    let message = t!("editor.grpc_no_definitions", reason = reason).to_string();
                    window.push_notification(Notification::error(message), cx);
                }
                ApiEvent::Failed(_) => {}
            }),
            // F4.3: the URI is saved as the field is left, or on Enter —
            // which also sends it, when there is one (F3.12). Cmd/Ctrl+Enter
            // is the workspace's own Send. A cURL command there becomes the
            // request first; a query, the Query list's (#50).
            cx.subscribe_in(&uri, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => {
                    this.sync_path_params(window, cx);
                    cx.notify();
                }
                InputEvent::Blur => {
                    if !this.take_curl(window, cx) {
                        this.take_query(window, cx);
                        this.take_prefix(window, cx);
                        this.save_uri(cx);
                        this.sync_path_params(window, cx);
                    }
                }
                InputEvent::PressEnter { secondary, .. } => {
                    // A cURL command typed, or pasted in a page (which hands
                    // the field the text rather than the paste to the hook),
                    // is the request Enter then sends.
                    if !this.take_curl(window, cx) {
                        this.take_query(window, cx);
                        this.take_prefix(window, cx);
                        this.save_uri(cx);
                        this.sync_path_params(window, cx);
                    }
                    let has_uri = !this.api.read(cx).request().uri.trim().is_empty();
                    if !*secondary && has_uri {
                        this.send(window, cx);
                    }
                }
                _ => {}
            }),
            cx.subscribe(&path_params, |this, _, KvEvent::Changed(list), cx| {
                for row in list {
                    let key = row.key.trim();
                    if !key.is_empty() {
                        this.path_drafts.insert(key.to_string(), row.clone());
                    }
                }
                let uri = this.current_full_uri(cx);
                let synced = cyberapi_core::model::sync_path_variables(&uri, list);
                this.api.update(cx, |api, cx| api.set_variables(synced, cx));
            }),
            cx.subscribe(&query, |this, _, KvEvent::Changed(list), cx| {
                this.api.update(cx, |api, cx| api.set_query(list.clone(), cx));
            }),
            cx.subscribe_in(&headers, window, |this, _, KvEvent::Changed(list), window, cx| {
                this.api.update(cx, |api, cx| api.set_headers(list.clone(), cx));
                let next = content_type_header(list);
                this.binary_content_type.update(cx, |input, cx| {
                    if input.value() != next {
                        input.set_value(next, window, cx);
                    }
                });
            }),
            cx.subscribe_in(
                &binary_content_type,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.sync_binary_content_type_to_headers(window, cx);
                    }
                },
            ),
            cx.subscribe(&form, |this, _, KvEvent::Changed(list), cx| {
                this.api.update(cx, |api, cx| api.set_form(list.clone(), cx));
            }),
        ];
        subscriptions.push(Self::watch_body(&body, window, cx));
        subscriptions.extend(template_hints::watch(&body, window, cx));
        subscriptions.extend(Self::watch_graphql(&graphql, window, cx));
        subscriptions.extend(Self::watch_grpc(&grpc_message, window, cx));
        let app = AppStore::global(cx).state().clone();
        let wrap = app.read(cx).prefs().text.wrap;
        subscriptions.push(cx.observe_in(&app, window, |this, app, window, cx| {
            let text_prefs = &app.read(cx).prefs().text;
            let wrap = text_prefs.wrap;
            let query_in_url = text_prefs.query_in_url;
            if wrap != this.wrap {
                this.wrap = wrap;
                for editor in [
                    &this.body,
                    &this.graphql.query,
                    &this.graphql.variables,
                    &this.grpc_message,
                ] {
                    editor.update(cx, |editor, cx| editor.set_soft_wrap(wrap, window, cx));
                }
            }
            if query_in_url != this.query_in_url {
                this.apply_query_in_url_mode(query_in_url, window, cx);
            }
            this.sync_body_tree_if_shown(cx);
            cx.notify();
        }));
        subscriptions.push(cx.observe(&uri_hints, |_, _, cx| cx.notify()));
        let json_tree = cx.new(JsonTree::new);
        let mut editor = Self {
            workspace,
            api,
            uri,
            uri_hints,
            body,
            binary_content_type,
            graphql,
            marked: None,
            settings,
            grpc_message,
            form,
            path_params,
            path_drafts,
            query,
            headers,
            auth,
            assertions,
            scripts,
            docs,
            ticker: None,
            json_problem: None,
            schema_problem: None,
            checked_schema: None,
            json_check: Task::ready(()),
            json_tree,
            body_as_tree: None,
            wrap,
            query_in_url,
            hints,
            column_slot: super::column_slot::ColumnSlot::default(),
            _subscriptions: subscriptions,
        };
        editor.follow_sending(cx);
        editor.check_json(cx);
        editor.sync_body_tree_if_shown(cx);
        editor
    }

    pub(super) fn set_column_slot(&mut self, slot: super::column_slot::ColumnSlot, cx: &mut Context<Self>) {
        if let Some(columns) = slot.entity() {
            self._subscriptions.push(cx.observe(columns, |_, _, cx| cx.notify()));
        }
        self.column_slot = slot;
    }

    /// Works out why the JSON body would not parse once typing stops, off
    /// the main thread: at each keystroke, a big body was parsed whole
    /// (PERF-10).
    fn check_json(&mut self, cx: &mut Context<Self>) {
        self.checked_schema = self.active_request_schema(cx);
        if self.api.read(cx).request().content_type != ContentType::Json {
            self.json_check = Task::ready(());
            if self.json_problem.take().is_some() | self.schema_problem.take().is_some() {
                cx.notify();
            }
            return;
        }
        self.json_check = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(JSON_CHECK_AFTER).await;
            let Ok((body, schema)) = this.update(cx, |this, cx| {
                let schema = this.active_request_schema(cx);
                this.checked_schema = schema.clone();
                (this.api.read(cx).request().body.clone(), schema)
            }) else {
                return;
            };
            let (problem, schema_problem) = cx
                .background_spawn(async move {
                    let problem = send::json_problem(&body);
                    let schema_problem = match (&problem, &schema) {
                        (None, Some(schema)) => send::request_schema_problem(&body, schema),
                        _ => None,
                    };
                    (problem, schema_problem)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if problem != this.json_problem || schema_problem != this.schema_problem {
                    this.json_problem = problem;
                    this.schema_problem = schema_problem;
                    cx.notify();
                }
            });
        });
    }

    /// The tree, when this API was switched to it; otherwise the default.
    fn body_shows_tree(&self, cx: &App) -> bool {
        self.body_as_tree
            .unwrap_or(AppStore::global(cx).state().read(cx).json_view() == JsonView::Tree)
    }

    fn sync_body_tree(&mut self, cx: &mut Context<Self>) {
        let text = send::strip_json_comments(&self.body.read(cx).value());
        self.json_tree.update(cx, |tree, cx| tree.set_text(&text, cx));
    }

    #[cfg(test)]
    pub(super) fn focus_body_at(&mut self, text: &str, offset: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.api.update(cx, |api, cx| api.set_body(text.to_string(), cx));
        self.body.update(cx, |body, cx| {
            body.set_value(text.to_string(), window, cx);
            body.focus(window, cx);
            body.set_selected_range(offset..offset, cx);
        });
    }

    #[cfg(test)]
    pub(super) fn shown_body(&self, cx: &App) -> String {
        self.body.read(cx).value().to_string()
    }

    /// Fill the tree from the editor when this body is actually drawn as one.
    fn sync_body_tree_if_shown(&mut self, cx: &mut Context<Self>) {
        if self.api.read(cx).request().content_type == ContentType::Json && self.body_shows_tree(cx) {
            self.sync_body_tree(cx);
        }
    }

    /// The address field's text. Tests read it to see which API the panel shows.
    #[cfg(test)]
    pub(super) fn shown_uri(&self, cx: &App) -> String {
        self.uri.read(cx).value().to_string()
    }

    /// `text` in the address field, not given to the API yet: typed, and
    /// neither entered nor left.
    #[cfg(test)]
    pub(super) fn type_uri(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.uri
            .update(cx, |uri, cx| uri.set_value(text.to_string(), window, cx));
    }

    /// The keys to the URI field now, its text selected to type over (#64).
    pub fn focus_uri_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.uri.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    }

    /// The keys to the URI field — once the name dialog that made the API
    /// has closed: it hands focus back at the end of its animation, over
    /// any given before.
    pub fn focus_uri(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(*ANIMATION_DURATION).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.uri.update(cx, |input, cx| input.focus(window, cx));
            });
        })
        .detach();
    }

    fn watch_body(body: &Entity<EditorState>, window: &mut Window, cx: &mut Context<Self>) -> Subscription {
        cx.subscribe_in(body, window, |this, body, event: &InputEvent, _, cx| {
            // A gRPC call's body is its own editor's: this one is hidden.
            if matches!(event, InputEvent::Change) && this.api.read(cx).request().method != HttpMethod::Grpc {
                let text = body.read(cx).value().to_string();
                this.api.update(cx, |api, cx| api.set_body(text, cx));
                this.check_json(cx);
                this.sync_body_tree_if_shown(cx);
            }
        })
    }

    /// A GraphQL body's fields, kept together as the body whenever one of
    /// them changes.
    fn watch_graphql(fields: &GraphQlFields, window: &mut Window, cx: &mut Context<Self>) -> Vec<Subscription> {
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
    fn watch_grpc(message: &Entity<EditorState>, window: &mut Window, cx: &mut Context<Self>) -> Vec<Subscription> {
        let mut watching = vec![cx.subscribe_in(message, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.save_grpc(cx);
            }
        })];
        watching.extend(template_hints::watch(message, window, cx));
        watching
    }

    /// The call's body with the message as the editor holds it.
    fn grpc_body(&self, cx: &App) -> String {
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

    fn set_grpc_message(&mut self, message: String, window: &mut Window, cx: &mut Context<Self>) {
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

    /// A gRPC call's body: which method it calls and where its definitions
    /// come from, then its message.
    fn render_grpc(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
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
        // The service by its own name: the package is in the menu.
        let chosen = (!body.service.is_empty()).then(|| {
            let service = body.service.rsplit('.').next().unwrap_or(&body.service);
            format!("{service}/{}", body.method)
        });
        let methods = known
            .as_ref()
            .map(|known| known.definitions.methods())
            .unwrap_or_default();
        let this = cx.entity().downgrade();
        let current = (body.service.clone(), body.method.clone());
        let method_menu = move |menu: gpui_kit::component::menu::PopupMenu,
                                _: &mut Window,
                                _: &mut Context<gpui_kit::component::menu::PopupMenu>| {
            if methods.is_empty() {
                return menu.item(PopupMenuItem::label(t!("editor.grpc_no_methods").to_string()));
            }
            let mut menu = menu.max_h(px(420.)).scrollable(true);
            let mut service = "";
            for method in &methods {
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
                let checked = picked == current;
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .checked(checked)
                        .on_click(move |_, window, cx| {
                            let _ =
                                this.update(cx, |this, cx| this.choose_grpc_method(&picked.0, &picked.1, window, cx));
                        }),
                );
            }
            menu
        };
        let source = match known.as_ref().map(|known| known.source.as_str()) {
            Some(FROM_REFLECTION) => t!("editor.grpc_from_reflection").to_string(),
            Some(files) => t!("editor.grpc_from_files", files = files).to_string(),
            None => t!("editor.grpc_no_source").to_string(),
        };
        let toolbar = h_flex()
            .gap_2()
            .px_2()
            .py_1()
            .items_center()
            .overflow_hidden()
            .child(
                Button::new("grpc-method")
                    .ghost()
                    .xsmall()
                    .when(!body.service.is_empty(), |this| this.tooltip(body.path()))
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .child(chosen.unwrap_or_else(|| t!("editor.grpc_choose_method").to_string())),
                            )
                            .child(Icon::new(IconName::ChevronDown).xsmall().text_color(muted)),
                    )
                    .dropdown_menu_with_anchor(Anchor::TopLeft, method_menu),
            )
            .child(
                Button::new("grpc-reflect")
                    .ghost()
                    .xsmall()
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
                    Button::new("grpc-import")
                        .ghost()
                        .xsmall()
                        .icon(gpui_kit::assets::IconName::FileCode)
                        .label(t!("editor.grpc_import").to_string())
                        .disabled(loading)
                        .on_click(cx.listener(|this, _, window, cx| this.import_protos(window, cx))),
                )
            })
            .child(
                Button::new("grpc-example")
                    .ghost()
                    .xsmall()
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
                Button::new("grpc-format")
                    .ghost()
                    .xsmall()
                    .icon(gpui_kit::assets::IconName::WandSparkles)
                    .tooltip(t!("editor.format").to_string())
                    .on_click(cx.listener(|this, _, window, cx| this.format_grpc_message(window, cx))),
            )
            .when(body.client_streams(), |this| {
                this.child(
                    Button::new("grpc-send-message")
                        .primary()
                        .xsmall()
                        .icon(gpui_kit::assets::IconName::Send)
                        .label(t!("editor.ws_send_message").to_string())
                        .disabled(!open || finished)
                        .tooltip_with_action(t!("editor.ws_send_message").to_string(), &SendAction, Some(KEY_CONTEXT))
                        .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
                )
                .when(!body.both_streams(), |this| {
                    this.child(
                        Button::new("grpc-end-send")
                            .ghost()
                            .xsmall()
                            .label(t!("editor.grpc_end_send").to_string())
                            .disabled(!open || finished)
                            .tooltip(t!("editor.grpc_end_send_about").to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.api.update(cx, |api, cx| api.finish_grpc(cx));
                            })),
                    )
                })
                .when(!open, |this| {
                    this.child(div().min_w_0().truncate().text_xs().text_color(muted).child(
                        if this_build::streams_bodies() {
                            t!("editor.grpc_message_hint").to_string()
                        } else {
                            t!("editor.grpc_stream_desktop_only").to_string()
                        },
                    ))
                })
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_right()
                    .text_xs()
                    .text_color(muted)
                    .truncate()
                    .child(source),
            );
        v_flex()
            .flex_1()
            .min_h_0()
            .child(toolbar)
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
    fn graphql_body(&self, cx: &App) -> String {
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
    fn rebuild_graphql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
    fn mark_graphql_errors(&mut self, cx: &mut Context<Self>) {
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

    /// F7.10: the request came back from the history; every field reads it.
    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let request = self.api.read(cx).request().clone();
        self.query_in_url = AppStore::global(cx).state().read(cx).prefs().text.query_in_url;
        let rest = uri_field_text(&request, self.query_in_url);
        self.uri.update(cx, |input, cx| {
            input.set_value(rest, window, cx);
            input.set_placeholder(uri_placeholder(request.method), window, cx);
        });
        self.uri_hints.update(cx, |hints, cx| hints.close(cx));
        self.body = body_state(&request, &self.hints, window, cx);
        self._subscriptions.push(Self::watch_body(&self.body, window, cx));
        self._subscriptions
            .extend(template_hints::watch(&self.body, window, cx));
        self.rebuild_graphql(window, cx);
        self.settings = {
            let api = self.api.clone();
            cx.new(|cx| super::request_settings::RequestSettingsView::new(api, window, cx))
        };
        self.assertions = {
            let (workspace, api) = (self.workspace.clone(), self.api.clone());
            cx.new(|cx| super::assertions_editor::AssertionsEditor::new(workspace, api, window, cx))
        };
        self.scripts = {
            let (workspace, api) = (self.workspace.clone(), self.api.clone());
            cx.new(|cx| super::scripts_editor::ScriptsEditor::new(workspace, api, window, cx))
        };
        self.docs = {
            let api = self.api.clone();
            cx.new(|cx| super::docs_editor::DocsEditor::new(api, window, cx))
        };
        self.auth = {
            let (api, workspace) = (self.api.clone(), self.workspace.clone());
            cx.new(|cx| AuthEditor::new(AuthFor::Api(api), workspace, window, cx))
        };
        self.grpc_message = grpc_message_state(&request, &self.hints, window, cx);
        let watching = Self::watch_grpc(&self.grpc_message, window, cx);
        self._subscriptions.extend(watching);
        self.form.update(cx, |form, cx| {
            form.set_files(request.content_type == ContentType::Multipart, cx);
            form.set_list(&form_fields(&request.body), window, cx);
        });
        self.path_drafts.clear();
        for kv in &request.variables {
            let key = kv.key.trim();
            if !key.is_empty() {
                self.path_drafts.insert(key.to_string(), kv.clone());
            }
        }
        let path_list = self.current_path_rows(&request.uri, cx);
        self.path_params
            .update(cx, |kv, cx| kv.set_list(&path_list, window, cx));
        self.query.update(cx, |kv, cx| kv.set_list(&request.query, window, cx));
        self.headers
            .update(cx, |kv, cx| kv.set_list(&request.headers, window, cx));
        self.check_json(cx);
        self.sync_body_tree_if_shown(cx);
        self.sync_binary_content_type_input(&request, window, cx);
        cx.notify();
    }

    /// Hands the API what the fields hold now, ahead of their own delays:
    /// what was typed just before sending goes with it.
    pub(super) fn flush(&mut self, cx: &mut Context<Self>) {
        self.save_uri(cx);
        let query = (!self.query_in_url).then(|| self.query.read(cx).list(cx));
        let (headers, path_rows) = (self.headers.read(cx).list(cx), self.path_params.read(cx).list(cx));
        for row in &path_rows {
            let key = row.key.trim();
            if !key.is_empty() {
                self.path_drafts.insert(key.to_string(), row.clone());
            }
        }
        let (method, content_type, uri, variables) = {
            let request = self.api.read(cx).request();
            (
                request.method,
                request.content_type,
                request.uri.clone(),
                request.variables.clone(),
            )
        };
        let next_vars = self.path_rows_from(&uri, &path_rows, &variables);
        let body = match content_type {
            // A gRPC call's body is its message's, whatever the type.
            _ if method == HttpMethod::Grpc => Some(self.grpc_body(cx)),
            ContentType::GraphQl => Some(self.graphql_body(cx)),
            ContentType::Binary => None,
            _ if content_type.is_key_value() => None,
            _ => Some(self.body.read(cx).value().to_string()),
        };
        let form = (content_type.is_key_value() && method != HttpMethod::Grpc).then(|| self.form.read(cx).list(cx));
        let (pre_script, post_script) = self.scripts.read(cx).values(cx);
        self.api.update(cx, |api, cx| {
            if let Some(query) = query {
                api.set_query(query, cx);
            }
            api.set_headers(headers, cx);
            if next_vars != variables {
                api.set_variables(next_vars, cx);
            }
            match (body, form) {
                (Some(body), _) => api.set_body(body, cx),
                (_, Some(form)) => api.set_form(form, cx),
                _ => {}
            }
            api.set_pre_request_script(pre_script, cx);
            api.set_post_response_script(post_script, cx);
        });
    }

    /// A cURL command in the URI field becomes the request (F10.3 in place):
    /// method, URL, query, headers and body. Answers whether it was one.
    fn take_curl(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let text = self.uri.read(cx).value().to_string();
        self.fill_from_curl(&text, window, cx)
    }

    fn fill_from_curl(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(request) = request_from_curl(text) else {
            return false;
        };
        let unsent = unsent_body(&request).then_some(request.method);
        self.api.update(cx, |api, cx| api.replace_request(request, cx));
        // The fields read the request now, not once the event is handled:
        // Enter sends at once, and sending first saves what the fields hold
        // — the URL field still the command (#55).
        self.reload(window, cx);
        window.push_notification(Notification::success(t!("editor.curl_filled").to_string()), cx);
        if let Some(method) = unsent {
            super::tell_unsent_body(method, window, cx);
        }
        true
    }

    /// #50: a query in the URI field goes to the end of the Query list, and
    /// the field keeps the rest, so each parameter has one place. Moved as
    /// the field is committed, not as it is typed, which would take the
    /// text from under the caret. Skipped when `query_in_url` is enabled (R5).
    fn take_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.query_in_url {
            return;
        }
        let text = self.uri.read(cx).value().to_string();
        if !text.contains('?') {
            return;
        }
        let (rest, pairs) = split_url(text.trim());
        self.uri.update(cx, |input, cx| input.set_value(rest, window, cx));
        if pairs.is_empty() {
            return;
        }
        let mut query = self.query.read(cx).list(cx);
        query.extend(pairs);
        self.query.update(cx, |kv, cx| kv.set_list(&query, window, cx));
        self.api.update(cx, |api, cx| api.set_query(query, cx));
    }

    /// Switches between the standalone Query table mode (`false`) and inline
    /// URL query editing (`true`) without losing parameters or metadata (R5).
    pub(super) fn apply_query_in_url_mode(&mut self, query_in_url: bool, window: &mut Window, cx: &mut Context<Self>) {
        if query_in_url == self.query_in_url {
            return;
        }
        if query_in_url {
            // Table -> URL inline: commit any pending `?query` in the URI field
            // and flush the Query table into `ApiState`, then format the full URL.
            self.take_query(window, cx);
            self.take_prefix(window, cx);
            self.save_uri(cx);
            let table_query = self.query.read(cx).list(cx);
            self.api.update(cx, |api, cx| api.set_query(table_query, cx));
            self.query_in_url = true;
            let rest = uri_field_text(self.api.read(cx).request(), true);
            self.uri.update(cx, |input, cx| input.set_value(rest, window, cx));
        } else {
            // URL inline -> Table: split the URL input into clean URI + query
            // list (preserving descriptions, schemas, and disabled rows), then
            // update both the URL field and the Query table editor.
            self.take_prefix(window, cx);
            self.save_uri(cx);
            self.query_in_url = false;
            let request = self.api.read(cx).request().clone();
            let rest = uri_field_text(&request, false);
            self.uri.update(cx, |input, cx| input.set_value(rest, window, cx));
            self.query.update(cx, |kv, cx| kv.set_list(&request.query, window, cx));
        }
        self.sync_path_params(window, cx);
    }

    /// The environment prefix, then what the field holds.
    fn current_full_uri(&self, cx: &App) -> String {
        let rest = self.uri.read(cx).value().trim().to_string();
        if split_env_prefix(&rest).0.is_some() {
            rest
        } else {
            let prefix = split_env_prefix(&self.api.read(cx).request().uri)
                .0
                .map(|name| format!("{{{{{name}}}}}"))
                .unwrap_or_default();
            format!("{prefix}{rest}")
        }
    }

    fn path_rows_from(
        &self,
        uri: &str,
        current_rows: &[cyberapi_core::model::KvParam],
        saved_vars: &[cyberapi_core::model::KvParam],
    ) -> Vec<cyberapi_core::model::KvParam> {
        let mut combined: Vec<cyberapi_core::model::KvParam> = Vec::new();
        for row in current_rows {
            let key = row.key.trim();
            if !key.is_empty() && !combined.iter().any(|existing| existing.key.trim() == key) {
                combined.push(row.clone());
            }
        }
        for (key, draft) in &self.path_drafts {
            if !combined.iter().any(|existing| existing.key.trim() == key) {
                let enabled = saved_vars
                    .iter()
                    .find(|existing| existing.key.trim() == key)
                    .map(|existing| existing.enabled)
                    .unwrap_or(true);
                let mut kv = draft.clone();
                kv.key = key.clone();
                kv.enabled = enabled;
                combined.push(kv);
            }
        }
        for row in saved_vars {
            let key = row.key.trim();
            if !key.is_empty() && !combined.iter().any(|existing| existing.key.trim() == key) {
                combined.push(row.clone());
            }
        }
        cyberapi_core::model::sync_path_variables(uri, &combined)
    }

    fn current_path_rows(&self, uri: &str, cx: &App) -> Vec<cyberapi_core::model::KvParam> {
        let saved_vars = &self.api.read(cx).request().variables;
        self.path_rows_from(uri, &[], saved_vars)
    }

    fn sync_path_params(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let uri = self.current_full_uri(cx);
        let current_rows = self.path_params.read(cx).list(cx);
        for row in &current_rows {
            let key = row.key.trim();
            if !key.is_empty() {
                self.path_drafts.insert(key.to_string(), row.clone());
            }
        }
        let next_rows = {
            let saved_vars = &self.api.read(cx).request().variables;
            self.path_rows_from(&uri, &current_rows, saved_vars)
        };
        let same_keys =
            current_rows.len() == next_rows.len() && current_rows.iter().zip(&next_rows).all(|(a, b)| a == b);
        if !same_keys {
            self.path_params
                .update(cx, |kv, cx| kv.set_list(&next_rows, window, cx));
        }
    }

    fn save_uri(&mut self, cx: &mut Context<Self>) {
        let full_uri = self.current_full_uri(cx);
        let (uri, next_query) = if self.query_in_url {
            let (clean_uri, parsed_query) = parse_uri_into_query(&full_uri, &self.api.read(cx).request().query);
            (clean_uri, Some(parsed_query))
        } else {
            (full_uri, None)
        };
        let current_rows = self.path_params.read(cx).list(cx);
        for row in &current_rows {
            let key = row.key.trim();
            if !key.is_empty() {
                self.path_drafts.insert(key.to_string(), row.clone());
            }
        }
        let next_vars = {
            let saved_vars = &self.api.read(cx).request().variables;
            self.path_rows_from(&uri, &current_rows, saved_vars)
        };
        self.api.update(cx, |api, cx| {
            api.set_uri(uri, cx);
            if let Some(next_query) = next_query
                && api.request().query != next_query
            {
                api.set_query(next_query, cx);
            }
            if api.request().variables != next_vars {
                api.set_variables(next_vars, cx);
            }
        });
    }

    /// F4.4: a `{{NAME}}` typed at the start of the field is the URI's
    /// prefix, which the picker beside it shows: the field keeps the rest.
    fn take_prefix(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.uri.read(cx).value().trim().to_string();
        let (Some(_), rest) = split_env_prefix(&text) else {
            return;
        };
        let rest = rest.to_string();
        self.save_uri(cx);
        self.uri.update(cx, |input, cx| input.set_value(rest, window, cx));
    }

    /// F4.4: the environment variable the URI starts with, or none.
    fn set_environment(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        let rest = self.uri.read(cx).value().trim().to_string();
        let full_uri = match name {
            Some(name) => format!("{{{{{name}}}}}{rest}"),
            None => rest,
        };
        if self.query_in_url {
            let (clean_uri, next_query) = parse_uri_into_query(&full_uri, &self.api.read(cx).request().query);
            self.api.update(cx, |api, cx| {
                api.set_uri(clean_uri, cx);
                if api.request().query != next_query {
                    api.set_query(next_query, cx);
                }
            });
        } else {
            self.api.update(cx, |api, cx| api.set_uri(full_uri, cx));
        }
    }

    /// F4.6: a new content type empties the body; one with something in it
    /// asks first.
    fn set_content_type(&mut self, content_type: ContentType, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.api.read(cx).request().clone();
        if current.content_type == content_type {
            return;
        }
        if current.body.trim().is_empty() {
            self.apply_content_type(content_type, window, cx);
            return;
        }
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let this = this.clone();
            crate::views::design::standard_alert(alert, cx)
                .title(t!("editor.change_type_title").to_string())
                .description(t!("editor.change_type_description").to_string())
                .confirm()
                .ok_text(t!("editor.change_type_ok").to_string())
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(t!("common.cancel").to_string())
                .on_ok(move |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.apply_content_type(content_type, window, cx));
                    true
                })
        });
    }

    fn apply_content_type(&mut self, content_type: ContentType, window: &mut Window, cx: &mut Context<Self>) {
        self.api.update(cx, |api, cx| api.set_content_type(content_type, cx));
        let request = self.api.read(cx).request().clone();
        self.body = body_state(&request, &self.hints, window, cx);
        self._subscriptions.push(Self::watch_body(&self.body, window, cx));
        self._subscriptions
            .extend(template_hints::watch(&self.body, window, cx));
        self.rebuild_graphql(window, cx);
        self.check_json(cx);
        self.sync_body_tree_if_shown(cx);
        let hints = self.hints.clone();
        self.form = cx.new(|cx| {
            KvEditor::new(
                &[],
                KvOptions {
                    files: content_type == ContentType::Multipart,
                    ..Default::default()
                },
                window,
                cx,
            )
            .hints(hints)
        });
        self._subscriptions
            .push(cx.subscribe(&self.form, |this, _, KvEvent::Changed(list), cx| {
                this.api.update(cx, |api, cx| api.set_form(list.clone(), cx));
            }));
        self.sync_binary_content_type_input(&request, window, cx);
        cx.notify();
    }

    fn sync_binary_content_type_input(&self, request: &HttpRequest, window: &mut Window, cx: &mut Context<Self>) {
        let header_mime = content_type_header(&request.headers);
        let placeholder = send::guessed_binary_content_type(&request.body);
        self.binary_content_type.update(cx, |input, cx| {
            if input.value() != header_mime {
                input.set_value(header_mime, window, cx);
            }
            input.set_placeholder(placeholder, window, cx);
        });
    }

    fn sync_binary_content_type_to_headers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.binary_content_type.read(cx).value().trim().to_string();
        let mut headers = self.api.read(cx).request().headers.clone();
        let mut updated = false;
        if typed.is_empty() {
            let before = headers.len();
            headers.retain(|kv| !(kv.enabled && kv.key.trim().eq_ignore_ascii_case("content-type")));
            updated = headers.len() != before;
        } else if let Some(existing) = headers
            .iter_mut()
            .rev()
            .find(|kv| kv.enabled && kv.key.trim().eq_ignore_ascii_case("content-type"))
        {
            if existing.value != typed {
                existing.value = typed;
                updated = true;
            }
        } else {
            headers.push(cyberapi_core::model::KvParam {
                key: "Content-Type".into(),
                value: typed,
                enabled: true,
                ..Default::default()
            });
            updated = true;
        }
        if updated {
            self.headers.update(cx, |kv, cx| kv.set_list(&headers, window, cx));
            self.api.update(cx, |api, cx| api.set_headers(headers, cx));
        }
    }

    fn set_binary_file(&mut self, value: String, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = send::guessed_binary_content_type(&value);
        self.api.update(cx, |api, cx| api.set_body(value, cx));
        self.binary_content_type
            .update(cx, |input, cx| input.set_placeholder(placeholder, window, cx));
    }

    /// R1: picks a single file for a `ContentType::Binary` body (`file://` path
    /// on desktop, `webfile://<id>/<name>` in the browser).
    fn pick_binary_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if this_build::picks_page_files() {
            let picked = this_build::pick_file_bytes();
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Some(picked)) = picked.await else {
                    return;
                };
                let _ = this.update_in(cx, |this, window, cx| match picked {
                    this_build::PageFile::TooBig => {
                        window.push_notification(Notification::warning(t!("editor.file_too_big").to_string()), cx);
                    }
                    this_build::PageFile::Chosen { marker } => {
                        this.set_binary_file(marker, window, cx);
                    }
                });
            })
            .detach();
            return;
        }
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.set_binary_file(format!("file://{}", path.display()), window, cx);
            });
        })
        .detach();
    }

    fn clear_binary_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_binary_file(String::new(), window, cx);
    }

    /// F4.7: JSON/JSONL indented by four spaces, normalizing relaxed syntax
    /// and falling back to lexical indentation while keeping templates intact.
    fn format_json(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.body.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        match cyberapi_core::json_body_format::format_body(&text) {
            Ok(cyberapi_core::json_body_format::FormattedBody::Valid(pretty)) => {
                // set_value does not emit Change, so update api, checks and tree here.
                self.body
                    .update(cx, |body, cx| body.set_value(pretty.clone(), window, cx));
                self.api.update(cx, |api, cx| api.set_body(pretty, cx));
                self.check_json(cx);
                self.sync_body_tree_if_shown(cx);
            }
            Ok(cyberapi_core::json_body_format::FormattedBody::BestEffort { text: pretty, problem }) => {
                self.body
                    .update(cx, |body, cx| body.set_value(pretty.clone(), window, cx));
                self.api.update(cx, |api, cx| api.set_body(pretty, cx));
                self.check_json(cx);
                self.sync_body_tree_if_shown(cx);
                window.push_notification(
                    Notification::warning(t!("editor.json_formatted_best_effort", why = problem).to_string()),
                    cx,
                );
            }
            Err(error) => {
                window.push_notification(Notification::warning(format!("{}: {error}", t!("editor.not_json"))), cx);
            }
        }
    }

    /// F13: the request JSON Schema this API carries directly, or the one
    /// matched from a live-polled OpenAPI source (B10).
    fn active_request_schema(&self, cx: &App) -> Option<String> {
        let api = self.api.read(cx);
        if let Some(schema) = api
            .request()
            .request_schema
            .as_deref()
            .map(str::trim)
            .filter(|schema| !schema.is_empty())
        {
            return Some(schema.to_string());
        }
        self.workspace
            .read(cx)
            .matched_source_request(api.api(), api.request())
            .and_then(|matched| matched.request_schema.as_deref())
            .map(str::trim)
            .filter(|schema| !schema.is_empty())
            .map(str::to_string)
    }

    /// F13: fills the JSON body with a sample generated from its request
    /// schema.
    fn generate_sample_body(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(schema) = self.active_request_schema(cx) else {
            return;
        };
        match cyberapi_core::schema_docs::sample_of_schema(&schema) {
            Ok(sample) => {
                let pretty = cyberapi_core::format::json(&sample);
                self.body
                    .update(cx, |body, cx| body.set_value(pretty.clone(), window, cx));
                self.api.update(cx, |api, cx| api.set_body(pretty, cx));
                self.check_json(cx);
                self.sync_body_tree_if_shown(cx);
                cx.notify();
            }
            Err(why) => {
                window.push_notification(Notification::warning(t!("docs.bad_schema", why = why).to_string()), cx);
            }
        }
    }

    /// H3 Spot 4: Opens the AI modal to generate a realistic 4-space JSON body.
    fn open_ai_sample_body(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.api.read(cx).editable() {
            return;
        }
        let schema = self.active_request_schema(cx);
        let current_body = self.body.read(cx).value().to_string();
        let this = cx.entity().downgrade();
        let on_apply = std::rc::Rc::new(move |pretty: String, window: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, cx| {
                this.body
                    .update(cx, |body, cx| body.set_value(pretty.clone(), window, cx));
                this.api.update(cx, |api, cx| api.set_body(pretty, cx));
                this.check_json(cx);
                this.sync_body_tree_if_shown(cx);
                cx.notify();
            });
        });
        super::ai_actions::open_generate_sample_body(
            self.workspace.clone(),
            self.api.clone(),
            schema,
            current_body,
            on_apply,
            window,
            cx,
        );
    }

    /// F5.1: sends — after asking for what its `prompt`s (D1) and its
    /// `openFile` need, and in production whether it should (D6) — or
    /// cancels the request on its way.
    pub fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush(cx);
        let api = self.api.read(cx);
        // E1 / E2: on an open socket or call, the message goes. While it is
        // still connecting, this cancels it.
        if api.sending_since().is_some() && !api.socket_open() && !api.call_open() {
            self.api
                .update(cx, |api, cx| api.send_or_cancel(Answers::default(), cx));
            return;
        }
        // A10: when the API has a request schema, check the JSON body before
        // sending and warn without blocking.
        if api.sending_since().is_none()
            && api.request().method.has_body()
            && api.request().content_type == ContentType::Json
            && let Some(schema) = self.active_request_schema(cx)
            && let Some(problem) = send::request_schema_problem(&api.request().body, &schema)
        {
            window.push_notification(
                Notification::warning(t!("editor.schema_problem", why = problem).to_string()),
                cx,
            );
        }
        let api = self.api.read(cx);
        // D6: what starts — not a message on what is open — in production.
        let workspace = self.workspace.read(cx);
        let effective_env = api.effective_environment(workspace);
        if api.sending_since().is_none()
            && workspace.asks_before_in(api.request(), effective_env.map(|env| &env.id), cx)
        {
            let request = api.request();
            let resolved_uri = workspace.resolved_uri_for(api.api(), request, effective_env.map(|env| &env.id));
            let what = match (request.content_type, request.method) {
                (ContentType::GraphQl, HttpMethod::Get | HttpMethod::Post) => format!("mutation {resolved_uri}"),
                (_, method) => format!("{} {resolved_uri}", method.as_str()),
            };
            let environment = effective_env
                .map(|environment| environment.name.clone())
                .unwrap_or_default();
            let (editor, workspace) = (cx.entity().downgrade(), self.workspace.downgrade());
            super::production_confirm::confirm_production(environment, what, window, cx, move |stop, window, cx| {
                if stop {
                    let _ = workspace.update(cx, |workspace, cx| workspace.stop_asking(cx));
                }
                let _ = editor.update(cx, |editor, cx| editor.send_unasked(window, cx));
            });
            return;
        }
        self.send_unasked(window, cx);
    }

    /// Sends, once whatever asks first (D6) has.
    fn send_unasked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let api = self.api.read(cx);
        let workspace = self.workspace.read(cx);
        let inherited = workspace.inherited(api.api());
        let effective_env = api.effective_environment(workspace).map(|env| &env.id);
        let needs = send::needs(api.request(), &workspace.global_headers_for(effective_env), &inherited);
        let picks_file = needs.picks_file && this_build::reads_files();
        if needs.prompts.is_empty() {
            self.pick_and_send(picks_file, HashMap::new(), cx);
            return;
        }
        let typed = api.typed(cx).prompts;
        let editor = cx.entity().downgrade();
        open_prompt_dialog(window, cx, needs.prompts, &typed, move |prompts, _, cx| {
            let _ = editor.update(cx, |editor, cx| editor.pick_and_send(picks_file, prompts, cx));
        });
    }

    /// Sends with what was typed for its `prompt`s — after asking for the
    /// file an `openFile` needs, when it needs one.
    fn pick_and_send(&mut self, picks_file: bool, prompts: HashMap<String, String>, cx: &mut Context<Self>) {
        // E1: a message on the open WebSocket; files are not asked for.
        if self.api.read(cx).socket_open() {
            self.api
                .update(cx, |api, cx| api.send_message(Answers { file: None, prompts }, cx));
            return;
        }
        // E2: a message on the open gRPC call.
        if self.api.read(cx).call_open() {
            self.api
                .update(cx, |api, cx| api.send_grpc_message(Answers { file: None, prompts }, cx));
            return;
        }
        if !picks_file {
            self.api
                .update(cx, |api, cx| api.send_or_cancel(Answers { file: None, prompts }, cx));
            return;
        }
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        let api = self.api.downgrade();
        cx.spawn(async move |_, cx| {
            let file = match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let file = file.map(|path| path.display().to_string());
            let _ = api.update(cx, |api, cx| api.send_or_cancel(Answers { file, prompts }, cx));
        })
        .detach();
    }

    /// Ticks while a request is out, for the time it has taken: once a
    /// second while a stream is open, which may be for hours (PERF-6).
    fn follow_sending(&mut self, cx: &mut Context<Self>) {
        let sending = self.api.read(cx).sending_since().is_some();
        if sending && self.ticker.is_none() {
            self.ticker = Some(cx.spawn(async move |this, cx| {
                let mut tick = super::waited_tick(false);
                loop {
                    cx.background_executor().timer(tick).await;
                    let Ok(live) = this.update(cx, |this, cx| {
                        cx.notify();
                        this.api.read(cx).live().is_some()
                    }) else {
                        return;
                    };
                    tick = super::waited_tick(live);
                }
            }));
        } else if !sending {
            self.ticker = None;
        }
    }

    /// Leading `{{ENV}}` choices offered in the URL bar's environment picker
    /// (excludes API path parameters so `:param` rows never leak into it).
    fn url_prefix_choices(
        &self,
        effective_env: Option<&cyberapi_core::EnvironmentId>,
        cx: &App,
    ) -> Vec<(String, String)> {
        let workspace = self.workspace.read(cx);
        let base_vars = workspace.environments_for(effective_env);
        let mut environments: Vec<(String, String)> = base_vars
            .iter()
            .map(|variable| (variable.name.clone(), variable.value.clone()))
            .collect();
        // D5: folders' variables and session runtime values stand in for the
        // environment's of the same names.
        let api_id = self.api.read(cx).api().clone();
        let runtime_values = workspace.runtime_values();
        for (name, value) in workspace
            .inherited(&api_id)
            .values_over(&base_vars, &[], &runtime_values)
        {
            environments.retain(|(given, _)| *given != name);
            environments.push((name, value));
        }
        environments
    }

    fn render_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let col_rems = self.column_slot.width_rems(window, cx);
        let compact_bar = col_rems < 25.0;
        let compact_send = col_rems < 22.0;
        // What the bar shows of the request, not its body (PERF-10).
        let (uri, method, content_type, client_streams) = {
            let api = self.api.read(cx);
            let request = api.request();
            (
                request.uri.clone(),
                request.method,
                request.content_type,
                request.method == HttpMethod::Grpc && api.grpc_body().client_streams(),
            )
        };
        let sending = self.api.read(cx).sending_since();
        let streaming = self.api.read(cx).live().is_some();
        let (env, _) = split_env_prefix(&uri);
        let env = env.map(str::to_string);
        let effective_env = self
            .api
            .read(cx)
            .effective_environment(self.workspace.read(cx))
            .map(|env| &env.id);
        let environments = self.url_prefix_choices(effective_env, cx);
        let api_id = self.api.read(cx).api().clone();
        // What the prefix stands for: the address the request goes to.
        // A prefix nothing enabled stands for is sent as it is written.
        let env_resolved = env.as_ref().map(|name| {
            self.workspace.read(cx).resolve_var(
                name,
                cyberapi_core::template_hints::VarRefKind::EnvPrefix,
                Some(&api_id),
                None,
                effective_env,
            )
        });
        let env_value = env_resolved.as_ref().and_then(|r| r.value.clone());
        let env_tooltip = match (&env, &env_resolved) {
            (Some(name), Some(resolved)) if resolved.value.is_some() => {
                let source = template_hints::format_source(&resolved.source, resolved.secret);
                let val = resolved.value.as_deref().unwrap_or_default();
                format!("{{{{{name}}}}} = {val} ({source})")
            }
            (Some(name), _) => t!("editor.environment_missing", name = name).to_string(),
            (None, _) => t!("editor.environment").to_string(),
        };
        // UI-9: when the address bar references `{{ENV}}`, `{{var}}`, or `:param`,
        // hovering over the URI input previews the resolved URL and variable layers.
        let uri_tooltip = (!self.uri_hints.read(cx).is_open())
            .then(|| {
                let full_uri = self.current_full_uri(cx);
                let var_preview = self.hints.preview_uri_tooltip(&full_uri, cx);
                (env.is_some() || var_preview.is_some()).then(|| {
                    let request = self.api.read(cx).request();
                    let resolved_uri = if full_uri == request.uri {
                        self.workspace
                            .read(cx)
                            .resolved_uri_for(&api_id, request, effective_env)
                    } else {
                        let mut draft = request.clone();
                        draft.uri = full_uri;
                        self.workspace.read(cx).resolved_uri_for(&api_id, &draft, effective_env)
                    };
                    let mut lines = vec![t!("hints.resolved_uri", uri = resolved_uri).to_string()];
                    if let Some(vars) = var_preview {
                        lines.push(vars);
                    }
                    lines.join("\n")
                })
            })
            .flatten();
        let this = cx.entity().downgrade();
        let paste = this.clone();
        let method_menu = {
            let this = this.clone();
            let current = method;
            move |menu: gpui_kit::component::menu::PopupMenu,
                  _: &mut Window,
                  _: &mut Context<gpui_kit::component::menu::PopupMenu>| {
                HttpMethod::EDITABLE.iter().fold(menu, |menu, method| {
                    let (this, method) = (this.clone(), *method);
                    // Each in the colour the tree gives it.
                    let item = PopupMenuItem::element(move |_, cx| {
                        div()
                            .w(px(64.))
                            .text_xs()
                            .font_bold()
                            .text_color(method_color(method, cx))
                            .child(method.as_str())
                    })
                    .accessibility_label(method.as_str());
                    menu.item(item.checked(method == current).on_click(move |_, window, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.api.update(cx, |api, cx| api.set_method(method, cx));
                            this.uri.update(cx, |input, cx| {
                                input.set_placeholder(uri_placeholder(method), window, cx)
                            });
                        });
                    }))
                })
            }
        };
        let env_menu = {
            let this = this.clone();
            let env_now = env.clone();
            move |menu: gpui_kit::component::menu::PopupMenu,
                  _: &mut Window,
                  _: &mut Context<gpui_kit::component::menu::PopupMenu>| {
                let clear = this.clone();
                let menu = menu.item(PopupMenuItem::new(t!("editor.no_environment").to_string()).on_click(
                    move |_, _, cx| {
                        let _ = clear.update(cx, |this, cx| this.set_environment(None, cx));
                    },
                ));
                let listed = prefix_choices(&environments);
                let menu = if listed.is_empty() {
                    menu.separator()
                        .item(PopupMenuItem::new(t!("editor.no_environments").to_string()).disabled(true))
                } else {
                    menu.separator()
                };
                let manage = this.clone();
                listed
                    .into_iter()
                    .fold(menu, |menu, (name, value)| {
                        let (this, chosen) = (this.clone(), name.clone());
                        let (label, address) = (name.clone(), value.clone());
                        let a11y_label = if value.is_empty() {
                            name.clone()
                        } else {
                            format!("{name} {value}")
                        };
                        // The name, and the address it stands for in grey.
                        let item = PopupMenuItem::element(move |_, cx| {
                            h_flex()
                                .gap_3()
                                .max_w(px(420.))
                                .child(div().flex_none().child(label.clone()))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(address.clone()),
                                )
                        })
                        .accessibility_label(a11y_label);
                        menu.item(item.checked(env_now.as_ref() == Some(name)).on_click(move |_, _, cx| {
                            let chosen = chosen.clone();
                            let _ = this.update(cx, |this, cx| this.set_environment(Some(chosen), cx));
                        }))
                    })
                    .separator()
                    // F4.4: the dialog the variables are kept in.
                    .item(
                        PopupMenuItem::new(t!("editor.manage_environments").to_string()).on_click(
                            move |_, window, cx| {
                                let Some(this) = manage.upgrade() else { return };
                                let workspace = this.read(cx).workspace.clone();
                                open_variables_dialog(&workspace, VariableCategory::Environment, window, cx);
                            },
                        ),
                    )
            }
        };
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let hairline = crate::views::design::subtle_hairline(cx);
        let method_color = method_color(method, cx);
        let env_color = if env_value.is_some() { theme.info } else { theme.warning };
        // F4.1–F4.4: the method, the environment and the URI read as one
        // address, the way a browser's bar does.
        let address = h_flex()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .h(px(30.))
            .items_center()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.input)
            .bg(theme.background)
            .child(
                Button::new("request-method")
                    .ghost()
                    .small()
                    .compact()
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            // As wide as OPTIONS for every method: the
                            // address after it stays put from one API
                            // to the next.
                            .child(
                                div()
                                    .when(!compact_bar, |el| el.w(rems(3.5)))
                                    .text_xs()
                                    .font_bold()
                                    .text_color(method_color)
                                    .child(method.as_str()),
                            )
                            .child(Icon::new(IconName::ChevronDown).xsmall().text_color(muted)),
                    )
                    .dropdown_menu_with_anchor(Anchor::TopLeft, method_menu),
            )
            .child(div().w(px(1.)).h(px(16.)).bg(hairline))
            .child(
                Button::new("request-env")
                    .ghost()
                    .xsmall()
                    .ml_1()
                    .child(match &env {
                        // The whole name; a long one is cut, and the
                        // tooltip and the menu still give it all.
                        // UI-3: a small chevron beside the name shows at a
                        // glance that the environment prefix is a picker.
                        Some(name) => h_flex()
                            .gap_1()
                            .items_center()
                            .px_1p5()
                            .rounded(theme.radius)
                            .bg(env_color.opacity(0.14))
                            .text_color(env_color)
                            .text_xs()
                            .font_medium()
                            .child(
                                div()
                                    .max_w(if compact_bar { rems(4.5) } else { rems(8.) })
                                    .truncate()
                                    .child(name.clone()),
                            )
                            .child(Icon::new(IconName::ChevronDown).xsmall().text_color(env_color)),
                        None => h_flex()
                            .gap_1()
                            .items_center()
                            .text_xs()
                            .text_color(muted)
                            .child(
                                div()
                                    .when(compact_bar, |el| el.max_w(rems(3.5)).truncate())
                                    .child(t!("editor.environment").to_string()),
                            )
                            .child(Icon::new(IconName::ChevronDown).xsmall().text_color(muted)),
                    })
                    .tooltip(env_tooltip)
                    .dropdown_menu_with_anchor(Anchor::TopLeft, env_menu),
            )
            .child(
                div()
                    .id("request-uri")
                    .flex_1()
                    .when(compact_bar, |el| el.min_w(rems(3.5)))
                    .when(!compact_bar, |el| el.min_w_0())
                    .when_some(uri_tooltip, |el, tip| {
                        el.tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                        })
                    })
                    .child(template_hints::InputHints::render_around(
                        &self.uri_hints,
                        Input::new(&self.uri)
                            .small()
                            .appearance(false)
                            .on_paste(move |clipboard, window, cx| {
                                // A pasted cURL command fills the request in rather
                                // than landing in the field. A pasted URL lands,
                                // and its query then goes to the list (#50).
                                let Some(text) = clipboard.text() else { return false };
                                paste
                                    .update(cx, |this, cx| {
                                        if this.fill_from_curl(&text, window, cx) {
                                            return true;
                                        }
                                        if text.contains('?') {
                                            cx.defer_in(window, |this, window, cx| {
                                                if !this.query_in_url {
                                                    this.take_query(window, cx);
                                                }
                                                this.save_uri(cx);
                                            });
                                        }
                                        false
                                    })
                                    .unwrap_or(false)
                            }),
                        cx,
                    )),
            )
            // Send sits in the bar, not in `Input::suffix`. The field is 24px
            // tall once its own padding is in, and suffix is for an icon.
            .child(
                match sending {
                    // E1: a WebSocket connects, and is closed or given up.
                    _ if method == HttpMethod::WebSocket => self.socket_button(sending, compact_send, cx),
                    // E2: a method that streams from the client connects.
                    _ if client_streams => self.grpc_call_button(sending, compact_send, cx),
                    // E3: a GraphQL API written at a WebSocket address subscribes.
                    None if content_type == ContentType::GraphQl
                        && cyberapi_core::graphql_ws::written_as_socket(&uri) =>
                    {
                        self.graphql_subscribe_button(compact_send, cx)
                    }
                    // An event stream coming is stopped, and kept.
                    Some(started) => Button::new("request-send")
                        .danger()
                        .small()
                        .label(format!(
                            "{} {}",
                            if streaming {
                                t!("editor.stop_stream")
                            } else {
                                t!("editor.cancel_send")
                            },
                            super::waited(started, streaming)
                        ))
                        .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
                    None => Button::new("request-send")
                        .primary()
                        .small()
                        .icon(gpui_kit::assets::IconName::Send)
                        .when(!compact_send, |btn| btn.label(t!("editor.send").to_string()))
                        .tooltip_with_action(t!("editor.send").to_string(), &SendAction, Some(KEY_CONTEXT))
                        .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
                }
                .mr_1(),
            );
        let can_load = this_build::load_tests()
            && method != HttpMethod::WebSocket
            && !client_streams
            && !(content_type == ContentType::GraphQl && cyberapi_core::graphql_ws::written_as_socket(&uri));
        h_flex()
            .h(px(44.))
            .when(compact_bar, |bar| bar.px_2().gap_1())
            .when(!compact_bar, |bar| bar.px_3().gap_1p5())
            .items_center()
            .border_b_1()
            .border_color(hairline)
            .child(address)
            .when(can_load, |bar| {
                bar.child(
                    Button::new("request-load-test")
                        .ghost()
                        .small()
                        .flex_none()
                        .icon(gpui_kit::assets::IconName::Gauge)
                        .tooltip(t!("load.menu").to_string())
                        .on_click(cx.listener(|this, _, window, cx| this.open_load_test(window, cx))),
                )
            })
    }

    /// A7 / R6: opens the load test dialog for the active tab after flushing
    /// unsaved editor changes so the test reflects the current request.
    fn open_load_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush(cx);
        let id = self.api.read(cx).api().clone();
        let name = {
            let workspace = self.workspace.read(cx);
            workspace
                .tree()
                .get(&id)
                .map(|node| node.name().to_string())
                .or_else(|| {
                    workspace
                        .tabs()
                        .into_iter()
                        .find(|tab| tab.id == id)
                        .map(|tab| tab.name)
                })
                .unwrap_or_default()
        };
        super::load_dialog::open_load_dialog(self.workspace.clone(), id, name, window, cx);
    }

    /// Returns the tabs shown in the tab bar for the current request and
    /// `query_in_url` setting (R5: hides `RequestTab::Query` when `query_in_url`
    /// is enabled and the URL has no `:param`/`{param}` path parameters).
    pub(super) fn visible_tabs(&self, cx: &App) -> Vec<RequestTab> {
        let request = self.api.read(cx).request();
        let has_path = !cyberapi_core::model::path_param_names(&self.current_full_uri(cx)).is_empty();
        RequestTab::for_request(request)
            .iter()
            .copied()
            .filter(|tab| !(*tab == RequestTab::Query && self.query_in_url && !has_path))
            .collect()
    }

    /// Resolves `tab` to a visible fallback when `RequestTab::Query` is hidden
    /// in `query_in_url` mode (`RequestTab::Body` for methods with a body tab,
    /// `RequestTab::Headers` for bodyless methods like GET/HEAD, R5).
    pub(super) fn effective_tab(&self, tab: RequestTab, cx: &App) -> RequestTab {
        let has_path = !cyberapi_core::model::path_param_names(&self.current_full_uri(cx)).is_empty();
        if self.query_in_url && !has_path && tab == RequestTab::Query {
            if self.api.read(cx).request().has_body_tab() {
                RequestTab::Body
            } else {
                RequestTab::Headers
            }
        } else {
            tab
        }
    }

    fn render_tabs(&self, tab: RequestTab, cx: &mut Context<Self>) -> impl IntoElement {
        // Read where it is: a clone of the request in each frame copied its
        // body and examples (PERF-10).
        let request = self.api.read(cx).request();
        let tabs = self.visible_tabs(cx);
        let path_count = cyberapi_core::model::path_param_names(&self.current_full_uri(cx)).len();
        // F4.13: how many entries are sent. A `//` line stays in the list and
        // is not counted (#43).
        let count = |list: &[cyberapi_core::model::KvParam]| list.iter().filter(|row| row.enabled).count();
        // A gRPC call's body is its message, its headers the metadata.
        let grpc = request.method == HttpMethod::Grpc;
        let query_in_url = self.query_in_url;
        let label = |tab: &RequestTab| {
            let (name, count) = match tab {
                RequestTab::Body if grpc || request.method == HttpMethod::WebSocket => (t!("editor.grpc_message"), 0),
                RequestTab::Headers if grpc => (t!("editor.grpc_metadata"), count(&request.headers)),
                RequestTab::Body => (
                    t!("editor.body"),
                    if request.content_type.is_key_value() {
                        count(&form_fields(&request.body))
                    } else {
                        0
                    },
                ),
                RequestTab::Query => (
                    t!("editor.query"),
                    if query_in_url {
                        path_count
                    } else {
                        count(&request.query) + path_count
                    },
                ),
                RequestTab::Headers => (t!("editor.headers"), count(&request.headers)),
                // #66 / #85: one when it signs in itself and has credentials filled in.
                RequestTab::Auth => (t!("editor.auth"), usize::from(request.auth.has_credentials())),
                // A5: count non-empty pre/post scripts on this request.
                RequestTab::Scripts => (
                    t!("editor.scripts"),
                    usize::from(!request.pre_request_script.trim().is_empty())
                        + usize::from(!request.post_response_script.trim().is_empty()),
                ),
                // A1 / #80: how many are on and have their expected value filled in.
                RequestTab::Assertions => (
                    t!("editor.assertions"),
                    request
                        .assertions
                        .iter()
                        .filter(|assertion| assertion.is_active())
                        .count(),
                ),
                // #71: how many it sets of its own.
                RequestTab::Settings => (t!("editor.settings"), overridden(&request.settings)),
                // F3: how many examples it keeps.
                RequestTab::Docs => (t!("editor.docs"), request.examples.len()),
            };
            if count > 0 {
                format!("{name} ({count})")
            } else {
                name.to_string()
            }
        };
        let labels: Vec<String> = tabs.iter().map(label).collect();
        let (workspace, api) = (self.workspace.downgrade(), self.api.clone());
        let owned: Vec<RequestTab> = tabs.to_vec();
        // F4.14: the column at 30%, 50% or 70% of what the tree leaves. One
        // button saying the share it is at, the presets in its menu: the
        // tabs beside it keep the room.
        let share = AppStore::global(cx).state().read(cx).prefs().columns.editor_ratio;
        let percent = |share: f32| format!("{:.0}%", share * 100.);
        let editor = cx.entity().downgrade();
        let share_menu = move |menu: gpui_kit::component::menu::PopupMenu,
                               _: &mut Window,
                               _: &mut Context<gpui_kit::component::menu::PopupMenu>| {
            EDITOR_SHARES.iter().fold(menu, |menu, preset| {
                let (editor, preset) = (editor.clone(), *preset);
                menu.item(
                    PopupMenuItem::new(percent(preset))
                        .checked((share - preset).abs() < 0.01)
                        .on_click(move |_, _, cx| {
                            let _ = editor.update(cx, |_, cx| cx.emit(RequestEditorEvent::EditorShare(preset)));
                        }),
                )
            })
        };
        let muted = cx.theme().muted_foreground;
        let presets = Button::new("editor-share")
            .ghost()
            .xsmall()
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .text_xs()
                    .text_color(muted)
                    .child(percent(share))
                    .child(Icon::new(IconName::ChevronDown).xsmall()),
            )
            .tooltip(t!("editor.share_tooltip", share = percent(share)).to_string())
            .dropdown_menu_with_anchor(Anchor::TopRight, share_menu);
        TabBar::new("request-tabs")
            .underline()
            .small()
            .menu(true)
            .px_2()
            .selected_index(tabs.iter().position(|t| *t == tab).unwrap_or(0))
            .children(labels.into_iter().map(|label| Tab::new().label(label)))
            .suffix(
                h_flex()
                    .flex_none()
                    .items_center()
                    .ml_1()
                    .child(
                        div()
                            .w(px(1.))
                            .h(rems(0.85))
                            .mr_1()
                            .bg(crate::views::design::subtle_hairline(cx)),
                    )
                    .child(presets),
            )
            .on_click(move |index, _, cx| {
                if let Some(tab) = owned.get(*index) {
                    let _ = workspace.update(cx, |workspace, cx| workspace.set_tab(&api, *tab, cx));
                }
            })
    }

    /// A GraphQL body: the query over the variables, with the operation to
    /// run beside the variables' title.
    fn render_graphql(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let editor = commentable_editor;
        v_flex()
            .flex_1()
            .min_h_0()
            .child(div().flex_1().min_h_0().relative().child(editor(&self.graphql.query)))
            .child(
                h_flex()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .items_center()
                    .border_t_1()
                    .border_color(crate::views::design::subtle_hairline(cx))
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(muted)
                            .child(t!("editor.graphql_variables").to_string()),
                    )
                    .child(div().w(px(180.)).child(Input::new(&self.graphql.operation).xsmall())),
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
    fn fetch_schema(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ready_to_ask(window, cx) {
            self.api.update(cx, |api, cx| api.ask_schema(cx));
        }
    }

    /// The GraphQL query indented (#70), and its variables, as the JSON
    /// body's Format does. A query not complete stays as it is, and says
    /// why.
    fn format_graphql(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
    fn graphql_subscribe_button(&self, compact: bool, cx: &mut Context<Self>) -> Button {
        Button::new("request-send")
            .primary()
            .small()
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
    fn grpc_call_button(&self, sending: Option<web_time::Instant>, compact: bool, cx: &mut Context<Self>) -> Button {
        let open = self.api.read(cx).call_open();
        match sending {
            Some(started) => Button::new("request-send")
                .danger()
                .small()
                .label(format!(
                    "{} {}",
                    if open {
                        t!("editor.ws_disconnect")
                    } else {
                        t!("editor.cancel_send")
                    },
                    super::waited(started, open)
                ))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.api
                        .update(cx, |api, cx| api.send_or_cancel(Answers::default(), cx));
                })),
            None => Button::new("request-send")
                .primary()
                .small()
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
    fn socket_button(&self, sending: Option<web_time::Instant>, compact: bool, cx: &mut Context<Self>) -> Button {
        let open = self.api.read(cx).socket_open();
        match sending {
            Some(started) => Button::new("request-send")
                .danger()
                .small()
                .label(format!(
                    "{} {}",
                    if open {
                        t!("editor.ws_disconnect")
                    } else {
                        t!("editor.cancel_send")
                    },
                    super::waited(started, open)
                ))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.api
                        .update(cx, |api, cx| api.send_or_cancel(Answers::default(), cx));
                })),
            None => Button::new("request-send")
                .primary()
                .small()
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

    /// E1: a WebSocket's message: the text the next send sends, its
    /// templates rendered then, and the button that sends it once open.
    fn render_message(&self, cx: &mut Context<Self>) -> AnyElement {
        let content_type = self.api.read(cx).request().content_type;
        let open = self.api.read(cx).socket_open();
        let muted = cx.theme().muted_foreground;
        let toolbar = h_flex()
            .gap_2()
            .px_2()
            .py_1()
            .items_center()
            .child(
                Button::new("ws-send-message")
                    .primary()
                    .xsmall()
                    .icon(gpui_kit::assets::IconName::Send)
                    .label(t!("editor.ws_send_message").to_string())
                    .disabled(!open)
                    .tooltip_with_action(t!("editor.ws_send_message").to_string(), &SendAction, Some(KEY_CONTEXT))
                    .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
            )
            .when(content_type == ContentType::Json, |this| {
                this.child(
                    Button::new("body-format")
                        .ghost()
                        .xsmall()
                        .icon(gpui_kit::assets::IconName::WandSparkles)
                        .label(t!("editor.format").to_string())
                        .on_click(cx.listener(|this, _, window, cx| this.format_json(window, cx))),
                )
            })
            .when(!open, |this| {
                this.child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .text_color(muted)
                        .child(t!("editor.ws_message_hint").to_string()),
                )
            });
        v_flex()
            .flex_1()
            .min_h_0()
            .child(toolbar)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .child(commentable_editor(&self.body)),
            )
            .into_any_element()
    }

    fn render_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let (method, current) = {
            let request = self.api.read(cx).request();
            (request.method, request.content_type)
        };
        if method == HttpMethod::Grpc {
            return self.render_grpc(cx);
        }
        if method == HttpMethod::WebSocket {
            return self.render_message(cx);
        }
        let this = cx.entity().downgrade();
        let type_menu = move |menu: gpui_kit::component::menu::PopupMenu,
                              _: &mut Window,
                              _: &mut Context<gpui_kit::component::menu::PopupMenu>| {
            ContentType::ALL.iter().fold(menu, |menu, content_type| {
                let (this, content_type) = (this.clone(), *content_type);
                menu.item(
                    PopupMenuItem::new(content_type_label(content_type))
                        .checked(content_type == current)
                        .on_click(move |_, window, cx| {
                            let _ = this.update(cx, |this, cx| this.set_content_type(content_type, window, cx));
                        }),
                )
            })
        };
        let toolbar = h_flex()
            .gap_2()
            .px_2()
            .py_1()
            .items_center()
            .child(
                Button::new("body-type")
                    .ghost()
                    .xsmall()
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .child(content_type_label(current))
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .xsmall()
                                    .text_color(cx.theme().muted_foreground),
                            ),
                    )
                    .dropdown_menu_with_anchor(Anchor::TopLeft, type_menu),
            )
            .when(current == ContentType::Json, |this| {
                let tree = self.body_shows_tree(cx);
                let has_schema = self.active_request_schema(cx).is_some();
                let can_ai_body = self.api.read(cx).editable()
                    && AppStore::global(cx)
                        .ai_route_for(Some(&self.workspace.read(cx).collection().id), cx)
                        .is_some();
                this.child(
                    Button::new("body-format")
                        .ghost()
                        .xsmall()
                        .icon(gpui_kit::assets::IconName::WandSparkles)
                        .label(t!("editor.format").to_string())
                        .on_click(cx.listener(|this, _, window, cx| this.format_json(window, cx))),
                )
                .when(has_schema, |this| {
                    this.child(
                        Button::new("body-sample")
                            .ghost()
                            .xsmall()
                            .icon(gpui_kit::assets::IconName::Braces)
                            .label(t!("editor.generate_sample").to_string())
                            .tooltip(t!("editor.generate_sample_about").to_string())
                            .on_click(cx.listener(|this, _, window, cx| this.generate_sample_body(window, cx))),
                    )
                })
                .when(can_ai_body, |this| {
                    this.child(
                        Button::new("body-ai-sample")
                            .ghost()
                            .xsmall()
                            .icon(gpui_kit::assets::IconName::WandSparkles)
                            .label(t!("ai.generate_body").to_string())
                            .on_click(cx.listener(|this, _, window, cx| this.open_ai_sample_body(window, cx))),
                    )
                })
                .child(json_view_switch(
                    "request-json-view",
                    tree,
                    cx.listener(|this, picks: &Vec<usize>, _, cx| {
                        this.body_as_tree = Some(picks.first().copied() == Some(1));
                        this.sync_body_tree_if_shown(cx);
                        cx.notify();
                    }),
                ))
            })
            // Before it is sent: where the JSON or its schema (A10) goes wrong.
            .when_some(
                self.json_problem
                    .as_ref()
                    .map(|why| t!("editor.json_problem", why = why).to_string())
                    .or_else(|| {
                        self.schema_problem
                            .as_ref()
                            .map(|why| t!("editor.schema_problem", why = why).to_string())
                    }),
                |this, message| {
                    let warning = cx.theme().warning;
                    this.child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .justify_end()
                            .gap_1()
                            .items_center()
                            .text_xs()
                            .text_color(warning)
                            .child(Icon::new(IconName::TriangleAlert).xsmall().text_color(warning))
                            .child(div().min_w_0().truncate().child(message)),
                    )
                },
            );
        let toolbar = toolbar.when(current == ContentType::GraphQl, |this| {
            // The schema the query's fields are offered from: asked for
            // here, and asked again after the endpoint changed.
            let (asking, schema) = {
                let api = self.api.read(cx);
                (api.asking_schema(), api.schema(cx))
            };
            let label = match &schema {
                Some(schema) => crate::i18n::counted("editor.graphql_schema_types", schema.type_count()),
                None => t!("editor.graphql_schema").to_string(),
            };
            this.child(
                Button::new("body-format-graphql")
                    .ghost()
                    .xsmall()
                    .icon(gpui_kit::assets::IconName::WandSparkles)
                    .label(t!("editor.format").to_string())
                    .tooltip(t!("editor.format_graphql_about").to_string())
                    .on_click(cx.listener(|this, _, window, cx| this.format_graphql(window, cx))),
            )
            .child(
                Button::new("body-graphql-schema")
                    .ghost()
                    .xsmall()
                    .icon(gpui_kit::assets::IconName::ListTree)
                    .label(label)
                    .loading(asking)
                    .tooltip(match schema {
                        Some(_) => t!("editor.graphql_schema_browse").to_string(),
                        None => t!("editor.graphql_schema_about").to_string(),
                    })
                    // #70: a schema here is browsed, and fetched again from
                    // there; none yet is asked for.
                    .on_click(cx.listener(|this, _, window, cx| match this.api.read(cx).schema(cx) {
                        Some(schema) => {
                            let editor = cx.entity().downgrade();
                            let fetch = move |window: &mut Window, cx: &mut App| {
                                let _ = editor.update(cx, |this, cx| this.fetch_schema(window, cx));
                            };
                            let query = this.graphql.query.clone();
                            super::schema_browser::open_schema_browser(schema, query, fetch, window, cx);
                        }
                        None => this.fetch_schema(window, cx),
                    })),
            )
        });
        let content: AnyElement = if current == ContentType::GraphQl {
            self.render_graphql(cx)
        } else if current == ContentType::Binary {
            self.render_binary(cx)
        } else if current.is_key_value() {
            div()
                .id("request-form")
                .flex_1()
                .min_h_0()
                .overflow_y_scrollbar()
                .px_2()
                .pb_2()
                .child(self.form.clone())
                .into_any_element()
        } else if current == ContentType::Json && self.body_shows_tree(cx) {
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .child(div().absolute().inset_0().child(self.json_tree.clone()))
                .into_any_element()
        } else {
            div()
                .flex_1()
                .min_h_0()
                .relative()
                .child(commentable_editor(&self.body))
                .into_any_element()
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .child(toolbar)
            .child(content)
            .into_any_element()
    }

    /// R1: file picker card + guessed/overridden `Content-Type` input for a
    /// `ContentType::Binary` request body.
    fn render_binary(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (border, muted, secondary, radius, foreground) = (
            theme.border,
            theme.muted_foreground,
            theme.secondary,
            theme.radius,
            theme.foreground,
        );
        let body = self.api.read(cx).request().body.clone();
        let trimmed = body.trim();
        let file_info: AnyElement = if trimmed.is_empty() {
            div()
                .text_xs()
                .text_color(muted)
                .child(t!("editor.binary_no_file").to_string())
                .into_any_element()
        } else if trimmed == "file://" {
            div()
                .text_xs()
                .text_color(muted)
                .child(t!("editor.binary_unpicked").to_string())
                .into_any_element()
        } else if let Some((_, name)) = send::page_file(trimmed) {
            h_flex()
                .gap_2()
                .items_center()
                .min_w_0()
                .child(
                    Icon::new(gpui_kit::assets::IconName::Paperclip)
                        .small()
                        .text_color(muted),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .text_color(foreground)
                        .child(t!("editor.page_file", name = name).to_string()),
                )
                .into_any_element()
        } else {
            let name = send::binary_file_name(trimmed).unwrap_or(trimmed).to_string();
            let path = send::binary_display_path(trimmed).unwrap_or(trimmed).to_string();
            v_flex()
                .gap_0p5()
                .min_w_0()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .min_w_0()
                        .child(
                            Icon::new(gpui_kit::assets::IconName::Paperclip)
                                .small()
                                .text_color(muted),
                        )
                        .child(div().min_w_0().truncate().text_sm().font_medium().child(name)),
                )
                .child(div().min_w_0().truncate().text_xs().text_color(muted).child(path))
                .when(this_build::picks_page_files(), |this| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(t!("editor.binary_desktop_path").to_string()),
                    )
                })
                .into_any_element()
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .p_3()
            .gap_3()
            .child(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(radius)
                    .border_1()
                    .border_color(border)
                    .bg(secondary.opacity(0.3))
                    .child(file_info)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("binary-pick")
                                    .outline()
                                    .xsmall()
                                    .icon(Icon::new(gpui_kit::assets::IconName::Paperclip))
                                    .label(t!("editor.choose_file").to_string())
                                    .on_click(cx.listener(|this, _, window, cx| this.pick_binary_file(window, cx))),
                            )
                            .when(!trimmed.is_empty(), |this| {
                                this.child(
                                    Button::new("binary-clear")
                                        .ghost()
                                        .xsmall()
                                        .label(t!("editor.binary_clear").to_string())
                                        .on_click(
                                            cx.listener(|this, _, window, cx| this.clear_binary_file(window, cx)),
                                        ),
                                )
                            }),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(div().text_xs().text_color(muted).child("Content-Type"))
                            .child(div().w(px(260.)).child(Input::new(&self.binary_content_type).small())),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(t!("editor.binary_content_type_hint").to_string()),
                    ),
            )
            .into_any_element()
    }

    /// F1: a scratch request, and — for someone who may edit the project —
    /// the way to put it in the tree.
    fn scratch_note(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let editable = self.workspace.read(cx).editable();
        let id = self.api.read(cx).api().clone();
        let name = self
            .workspace
            .read(cx)
            .scratch(&id)
            .map(|scratch| scratch.name.clone())
            .unwrap_or_default();
        let weak = self.workspace.downgrade();
        let theme = cx.theme();
        h_flex()
            .flex_none()
            .h(px(28.))
            .px_3()
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(crate::views::design::subtle_hairline(cx))
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(t!("workspace.scratch_hint").to_string()),
            )
            .when(editable, |row| {
                row.child(
                    Button::new("save-scratch")
                        .ghost()
                        .xsmall()
                        .flex_none()
                        .label(t!("workspace.save_scratch").to_string())
                        .on_click(move |_, window, cx| {
                            super::move_dialog::open_save_scratch_dialog(
                                weak.clone(),
                                id.clone(),
                                name.clone(),
                                window,
                                cx,
                            );
                        }),
                )
            })
    }

    /// R7: missing extractions referenced by this request that come from
    /// another API's enabled extraction and currently have no value.
    fn missing_extractions(&self, cx: &App) -> Vec<cyberapi_core::assertions::MissingExtraction> {
        let api = self.api.read(cx);
        let workspace = self.workspace.read(cx);
        let effective_env = api.effective_environment(workspace).map(|env| &env.id);
        let full_uri = self.current_full_uri(cx);
        let request = api.request();
        if full_uri == request.uri {
            workspace.missing_extractions(api.api(), request, effective_env, cx)
        } else {
            let mut draft = request.clone();
            draft.uri = full_uri;
            workspace.missing_extractions(api.api(), &draft, effective_env, cx)
        }
    }

    /// R7: compact bar under the URI bar offering to send a producer API
    /// when a referenced variable has not yet been extracted (never auto-sends).
    fn render_missing_extractions(
        &self,
        missing: &[cyberapi_core::assertions::MissingExtraction],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted, warning) = (theme.border, theme.muted_foreground, theme.warning);
        let workspace = self.workspace.read(cx);
        v_flex()
            .flex_none()
            .border_b_1()
            .border_color(border)
            .bg(warning.opacity(0.06))
            .children(missing.iter().take(3).enumerate().map(|(index, item)| {
                let producer_id = item.producer_id.clone();
                let producer_name = item.producer_name.clone();
                let expected_vars = item.variables.clone();
                let sending = workspace.is_sending_producer(&producer_id, cx);
                let vars_text = item
                    .variables
                    .iter()
                    .map(|name| format!("{{{{{name}}}}}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                h_flex()
                    .id(("missing-extraction", index))
                    .h(px(28.))
                    .px_3()
                    .gap_2()
                    .items_center()
                    .when(index > 0, |row| row.border_t_1().border_color(border.opacity(0.6)))
                    .child(Icon::new(IconName::TriangleAlert).xsmall().text_color(warning))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(muted)
                            .child(t!("editor.missing_extraction", vars = vars_text, api = producer_name).to_string()),
                    )
                    .child(
                        Button::new(("send-producer", index))
                            .outline()
                            .xsmall()
                            .flex_none()
                            .loading(sending)
                            .disabled(sending)
                            .label(t!("editor.send_producer", api = producer_name).to_string())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.send_producer(producer_id.clone(), expected_vars.clone(), window, cx);
                            })),
                    )
            }))
    }

    fn send_producer(
        &mut self,
        producer_id: cyberapi_core::ItemId,
        expected_vars: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.read(cx).is_sending_producer(&producer_id, cx) {
            return;
        }
        if !self
            .workspace
            .read(cx)
            .bodies_present(std::slice::from_ref(&producer_id))
        {
            let handle = window.window_handle();
            let editor = cx.entity().downgrade();
            self.workspace.update(cx, |workspace, cx| {
                workspace.with_bodies(
                    vec![producer_id.clone()],
                    Box::new(move |_, cx| {
                        let pid = producer_id;
                        let expected = expected_vars;
                        cx.defer(move |cx| {
                            let _ = handle.update(cx, |_, window, cx| {
                                let _ = editor.update(cx, |editor, cx| {
                                    editor.send_producer_loaded(pid, expected, window, cx);
                                });
                            });
                        });
                    }),
                    cx,
                );
            });
            return;
        }
        self.send_producer_loaded(producer_id, expected_vars, window, cx);
    }

    fn send_producer_loaded(
        &mut self,
        producer_id: cyberapi_core::ItemId,
        expected_vars: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = self.workspace.read(cx);
        let Some(producer_request) = workspace.producer_request(&producer_id, cx) else {
            return;
        };
        let effective_env = self.api.read(cx).effective_environment(workspace);
        if workspace.asks_before_in(&producer_request, effective_env.map(|env| &env.id), cx) {
            let resolved_uri =
                workspace.resolved_uri_for(&producer_id, &producer_request, effective_env.map(|env| &env.id));
            let what = match (producer_request.content_type, producer_request.method) {
                (ContentType::GraphQl, HttpMethod::Get | HttpMethod::Post) => format!("mutation {resolved_uri}"),
                (_, method) => format!("{} {resolved_uri}", method.as_str()),
            };
            let environment = effective_env
                .map(|environment| environment.name.clone())
                .unwrap_or_default();
            let (editor, workspace_weak) = (cx.entity().downgrade(), self.workspace.downgrade());
            super::production_confirm::confirm_production(environment, what, window, cx, move |stop, window, cx| {
                if stop {
                    let _ = workspace_weak.update(cx, |workspace, cx| workspace.stop_asking(cx));
                }
                let _ = editor.update(cx, |editor, cx| {
                    editor.send_producer_unasked(producer_id.clone(), expected_vars.clone(), window, cx);
                });
            });
            return;
        }
        self.send_producer_unasked(producer_id, expected_vars, window, cx);
    }

    fn send_producer_unasked(
        &mut self,
        producer_id: cyberapi_core::ItemId,
        expected_vars: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = self.workspace.read(cx);
        let Some(producer_request) = workspace.producer_request(&producer_id, cx) else {
            return;
        };
        let inherited = workspace.inherited(&producer_id);
        let effective_env = self.api.read(cx).effective_environment(workspace).map(|env| &env.id);
        let needs = send::needs(
            &producer_request,
            &workspace.global_headers_for(effective_env),
            &inherited,
        );
        let picks_file = needs.picks_file && this_build::reads_files();
        if needs.prompts.is_empty() {
            self.pick_and_send_producer(producer_id, expected_vars, picks_file, HashMap::new(), window, cx);
            return;
        }
        let typed = crate::states::typed_prompts(&workspace.collection().id, cx);
        let editor = cx.entity().downgrade();
        open_prompt_dialog(window, cx, needs.prompts, &typed, move |prompts, window, cx| {
            let _ = editor.update(cx, |editor, cx| {
                editor.pick_and_send_producer(
                    producer_id.clone(),
                    expected_vars.clone(),
                    picks_file,
                    prompts,
                    window,
                    cx,
                );
            });
        });
    }

    fn pick_and_send_producer(
        &mut self,
        producer_id: cyberapi_core::ItemId,
        expected_vars: Vec<String>,
        picks_file: bool,
        prompts: HashMap<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !picks_file {
            self.execute_producer_send(producer_id, expected_vars, Answers { file: None, prompts }, window, cx);
            return;
        }
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let file = match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let file = file.map(|path| path.display().to_string());
            let _ = this.update_in(cx, |editor, window, cx| {
                editor.execute_producer_send(producer_id, expected_vars, Answers { file, prompts }, window, cx);
            });
        })
        .detach();
    }

    fn execute_producer_send(
        &mut self,
        producer_id: cyberapi_core::ItemId,
        expected_vars: Vec<String>,
        answers: Answers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (collection, producer_name, effective_env) = {
            let workspace = self.workspace.read(cx);
            let api = self.api.read(cx);
            (
                workspace.collection().id.clone(),
                workspace.api_display_name(&producer_id),
                api.effective_environment(workspace).cloned(),
            )
        };
        crate::states::remember_typed(&collection, &answers.prompts, cx);
        let task = self
            .workspace
            .update(cx, |ws, cx| ws.send_producer(producer_id, answers, effective_env, cx));
        let handle = window.window_handle();
        cx.spawn(async move |_, cx| {
            let outcome = task.await;
            let _ = handle.update(cx, |_, window, cx| match outcome {
                crate::states::ProducerSendResult::Answered {
                    status,
                    error,
                    extracted,
                } => {
                    let got_expected = expected_vars.iter().any(|name| extracted.contains(name));
                    if !extracted.is_empty() && (got_expected || expected_vars.is_empty()) {
                        window.push_notification(
                            Notification::success(
                                t!(
                                    "editor.producer_extracted",
                                    api = producer_name,
                                    vars = extracted.join(", ")
                                )
                                .to_string(),
                            ),
                            cx,
                        );
                    } else {
                        let status_text = status
                            .map(|code| code.to_string())
                            .or(error)
                            .unwrap_or_else(|| "—".to_string());
                        window.push_notification(
                            Notification::warning(
                                t!(
                                    "editor.producer_no_extract",
                                    api = producer_name,
                                    status = status_text,
                                    vars = expected_vars.join(", ")
                                )
                                .to_string(),
                            ),
                            cx,
                        );
                    }
                }
                crate::states::ProducerSendResult::Failed(failure) => {
                    window.push_notification(
                        Notification::warning(
                            t!(
                                "editor.producer_failed",
                                api = producer_name,
                                reason = failure.to_string()
                            )
                            .to_string(),
                        ),
                        cx,
                    );
                }
                crate::states::ProducerSendResult::Missing => {}
            });
        })
        .detach();
    }
}

impl Render for RequestEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let raw_tab = self.workspace.read(cx).tab(&self.api, cx);
        let tab = self.effective_tab(raw_tab, cx);
        let content: AnyElement = match tab {
            RequestTab::Body => self.render_body(cx),
            // A long list scrolls rather than running off the column.
            RequestTab::Query => {
                let has_path = !cyberapi_core::model::path_param_names(&self.current_full_uri(cx)).is_empty();
                let muted = cx.theme().muted_foreground;
                let path_hint = t!("editor.path_params_hint").to_string();
                let path_hint_tip = path_hint.clone();
                div()
                    .id("request-query")
                    .size_full()
                    .overflow_y_scrollbar()
                    .p_2()
                    .child(if has_path {
                        v_flex()
                            .gap_3()
                            .child(
                                v_flex()
                                    .gap_1()
                                    .child(
                                        h_flex()
                                            .px_1()
                                            .gap_2()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .items_center()
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .text_xs()
                                                    .font_semibold()
                                                    .text_color(muted)
                                                    .child(t!("editor.path_params").to_string()),
                                            )
                                            .child(
                                                div()
                                                    .id("request-path-params-hint")
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .tooltip(move |window, cx| {
                                                        gpui_kit::component::tooltip::Tooltip::new(
                                                            path_hint_tip.clone(),
                                                        )
                                                        .build(window, cx)
                                                    })
                                                    .child(path_hint),
                                            ),
                                    )
                                    .child(self.path_params.clone()),
                            )
                            .when(!self.query_in_url, |column| {
                                column.child(
                                    v_flex()
                                        .gap_1()
                                        .pt_2()
                                        .border_t_1()
                                        .border_color(crate::views::design::subtle_hairline(cx))
                                        .child(
                                            div()
                                                .px_1()
                                                .text_xs()
                                                .font_semibold()
                                                .text_color(muted)
                                                .child(t!("editor.query").to_string()),
                                        )
                                        .child(self.query.clone()),
                                )
                            })
                            .into_any_element()
                    } else {
                        self.query.clone().into_any_element()
                    })
                    .into_any_element()
            }
            RequestTab::Headers => div()
                .id("request-headers")
                .size_full()
                .overflow_y_scrollbar()
                .p_2()
                .child(self.headers.clone())
                .into_any_element(),
            RequestTab::Settings => self.settings.clone().into_any_element(),
            RequestTab::Scripts => self.scripts.clone().into_any_element(),
            RequestTab::Assertions => self.assertions.clone().into_any_element(),
            RequestTab::Docs => self.docs.clone().into_any_element(),
            RequestTab::Auth => div()
                .id("request-auth")
                .size_full()
                .overflow_y_scrollbar()
                .px_3()
                .py_2()
                .child(self.auth.clone())
                .into_any_element(),
        };
        let scratch = self.api.read(cx).is_scratch();
        let missing = self.missing_extractions(cx);
        v_flex()
            .size_full()
            .child(self.render_bar(window, cx))
            .when(!missing.is_empty(), |column| {
                column.child(self.render_missing_extractions(&missing, cx))
            })
            .when(scratch, |column| column.child(self.scratch_note(cx)))
            .child(self.render_tabs(tab, cx))
            .child(v_flex().flex_1().min_h_0().child(content))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Extras;
    use cyberapi_core::model::KvParam;
    use cyberapi_core::prefs::{AppPrefs, SendPrefs, TextPrefs, Timeouts};
    use cyberapi_core::template::NoFiles;
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_service::Sender;
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::component::Root;
    use gpui_kit::{AnyWindowHandle, TestAppContext, size};
    use std::sync::Arc;

    struct NoEngine;

    impl HttpEngine for NoEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(std::future::pending())
        }
    }

    struct Blank;

    impl Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    fn setup_editor(
        query_in_url: bool,
        request: HttpRequest,
        cx: &mut TestAppContext,
    ) -> (
        Entity<WorkspaceState>,
        Entity<ApiState>,
        Entity<RequestEditor>,
        AnyWindowHandle,
    ) {
        cx.update(gpui_kit::init);
        let store = MemoryStore::new();
        let storage = store.storage();
        let prefs = AppPrefs {
            text: TextPrefs {
                query_in_url,
                ..Default::default()
            },
            ..Default::default()
        };
        cx.update(|cx| {
            AppStore::init(storage.clone(), Arc::new(NoEngine), prefs, Extras::default(), cx);
        });
        let collection = pollster::block_on(storage.collections().create(NewCollection {
            name: "p".into(),
            ..Default::default()
        }))
        .expect("create");
        let inserted = pollster::block_on(storage.tree().create_api(collection.id.clone(), None, "users".into()))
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
        let window: AnyWindowHandle = cx
            .open_window(size(px(800.), px(600.)), |window, cx| {
                Root::new(cx.new(|_| Blank), window, cx)
            })
            .into();
        let editor = cx
            .update_window(window, |_, window, cx| {
                cx.new(|cx| RequestEditor::new(workspace.clone(), api.clone(), window, cx))
            })
            .expect("window");
        cx.run_until_parked();
        (workspace, api, editor, window)
    }

    #[test]
    fn the_address_menu_skips_a_blank_environment_name() {
        let variables = vec![
            (String::new(), String::new()),
            ("  ".into(), "http://unused".into()),
            ("api_host".into(), "http://api.example.com:7001".into()),
            ("host".into(), String::new()),
        ];
        let listed: Vec<&str> = prefix_choices(&variables)
            .into_iter()
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(listed, ["api_host", "host"]);
    }

    #[test]
    fn test_uri_field_text_respects_query_in_url_mode() {
        let req = HttpRequest {
            uri: "{{HOST}}/api/users#top".into(),
            query: vec![
                KvParam {
                    key: "page".into(),
                    value: "1".into(),
                    enabled: true,
                    ..Default::default()
                },
                KvParam {
                    key: "debug".into(),
                    value: "1".into(),
                    enabled: false,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(uri_field_text(&req, false), "/api/users#top");
        assert_eq!(uri_field_text(&req, true), "/api/users?page=1#top");
    }

    #[gpui_kit::test]
    async fn test_query_in_url_mode_and_live_switch(cx: &mut TestAppContext) {
        let initial = HttpRequest {
            method: HttpMethod::Get,
            uri: "{{HOST}}/users".into(),
            query: vec![
                KvParam {
                    key: "page".into(),
                    value: "1".into(),
                    enabled: true,
                    description: "Page number".into(),
                    ..Default::default()
                },
                KvParam {
                    key: "hidden".into(),
                    value: "off".into(),
                    enabled: false,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let (workspace, api, editor, window) = setup_editor(true, initial, cx);

        // In query_in_url == true mode, the URL input shows the formatted query
        // and the Query tab is hidden when there are no path parameters.
        assert_eq!(editor.read_with(cx, |ed, cx| ed.shown_uri(cx)), "/users?page=1");
        assert!(
            !editor.read_with(cx, |ed, cx| ed.visible_tabs(cx).contains(&RequestTab::Query)),
            "Query tab is hidden when query_in_url is true and there are no path parameters"
        );
        workspace.update(cx, |ws, cx| ws.set_tab(&api, RequestTab::Query, cx));
        assert_eq!(
            editor.read_with(cx, |ed, cx| ed.effective_tab(RequestTab::Query, cx)),
            RequestTab::Headers,
            "GET falls back from hidden Query tab to Headers"
        );

        // Editing the URL in query_in_url == true mode keeps `?` in the input
        // while saving clean base `uri` + parsed `query` (preserving metadata & disabled rows).
        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |ed, cx| {
                ed.type_uri("/users?page=2&limit=50", window, cx);
                ed.take_query(window, cx);
                ed.save_uri(cx);
            });
        })
        .expect("window");
        assert_eq!(
            editor.read_with(cx, |ed, cx| ed.shown_uri(cx)),
            "/users?page=2&limit=50"
        );
        let saved = api.read_with(cx, |api, _| api.request().clone());
        assert_eq!(saved.uri, "{{HOST}}/users");
        assert_eq!(saved.query.len(), 3);
        assert_eq!(saved.query[0].key, "page");
        assert_eq!(saved.query[0].value, "2");
        assert_eq!(saved.query[0].description, "Page number");
        assert_eq!(saved.query[1].key, "limit");
        assert_eq!(saved.query[1].value, "50");
        assert!(!saved.query[2].enabled);
        assert_eq!(saved.query[2].key, "hidden");

        // Live switch from query_in_url = true -> false strips `?` from URL input
        // and populates the Query table editor.
        cx.update(|cx| {
            let app = AppStore::global(cx).state().clone();
            let text = TextPrefs {
                query_in_url: false,
                ..app.read(cx).prefs().text.clone()
            };
            app.update(cx, |app, cx| app.set_text(text, cx));
        });
        cx.run_until_parked();
        assert_eq!(editor.read_with(cx, |ed, cx| ed.shown_uri(cx)), "/users");
        assert!(editor.read_with(cx, |ed, cx| ed.visible_tabs(cx).contains(&RequestTab::Query)));
    }

    #[gpui_kit::test]
    async fn test_binary_content_type_and_flush_preservation(cx: &mut TestAppContext) {
        let initial = HttpRequest {
            method: HttpMethod::Post,
            uri: "{{HOST}}/upload".into(),
            content_type: ContentType::Binary,
            body: "file:///tmp/photo.png".into(),
            ..Default::default()
        };
        let (_workspace, api, editor, window) = setup_editor(false, initial, cx);
        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |ed, cx| {
                // Flushing preserves file:// paths rather than overwriting them with an empty code editor.
                ed.flush(cx);
                assert_eq!(api.read(cx).request().body, "file:///tmp/photo.png");

                // Setting an override MIME updates headers.
                ed.binary_content_type
                    .update(cx, |input, cx| input.set_value("image/webp", window, cx));
                ed.sync_binary_content_type_to_headers(window, cx);
                assert!(
                    api.read(cx)
                        .request()
                        .headers
                        .iter()
                        .any(|kv| kv.enabled && kv.key == "Content-Type" && kv.value == "image/webp")
                );

                // Clearing the override removes the enabled Content-Type header.
                ed.binary_content_type
                    .update(cx, |input, cx| input.set_value("", window, cx));
                ed.sync_binary_content_type_to_headers(window, cx);
                assert!(
                    !api.read(cx)
                        .request()
                        .headers
                        .iter()
                        .any(|kv| kv.enabled && kv.key.eq_ignore_ascii_case("content-type"))
                );
            });
        })
        .expect("window");
    }

    #[gpui_kit::test]
    async fn missing_extraction_banner_renders_and_clears_when_extracted(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;

        let profile_req = HttpRequest {
            method: HttpMethod::Get,
            uri: "https://api.test/me".into(),
            auth: cyberapi_core::auth::Auth::Bearer {
                token: "{{token}}".into(),
            },
            ..Default::default()
        };
        let (workspace, _profile, editor, _window) = setup_editor(false, profile_req, cx);

        // Add Login API with an enabled `token` extraction.
        workspace.update(cx, |ws, cx| ws.create_api(None, "Login".into(), cx));
        cx.run_until_parked();
        let login_id = workspace
            .read_with(cx, |ws, _| {
                ws.tree_data()
                    .apis
                    .iter()
                    .find(|api| api.name == "Login")
                    .map(|api| api.id.clone())
            })
            .expect("login api");
        // Save via the open Login editor so WorkspaceState holds the updated extractions.
        workspace.update(cx, |ws, cx| ws.select(&login_id, cx));
        cx.run_until_parked();
        if let Some(login_state) = workspace.read_with(cx, |ws, _| ws.api().cloned()) {
            login_state.update(cx, |api, cx| {
                api.set_extractions(
                    vec![cyberapi_core::assertions::Extraction {
                        enabled: true,
                        name: "token".into(),
                        subject: cyberapi_core::assertions::Subject::Json,
                        target: "$.token".into(),
                    }],
                    cx,
                );
                api.save_now(cx);
            });
        }
        cx.run_until_parked();

        // Missing extraction is detected on the `users` RequestEditor and renders cleanly.
        let missing = editor.read_with(cx, |ed, cx| ed.missing_extractions(cx));
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].producer_name, "Login");
        assert_eq!(missing[0].variables, ["token"]);

        let render_window: AnyWindowHandle = cx
            .open_window(size(px(800.), px(600.)), |window, cx| {
                Root::new(editor.clone(), window, cx)
            })
            .into();
        cx.update_window(render_window, |_, window, cx| {
            window.render_frame(cx);
        })
        .expect("render with missing banner");

        // Once Login extracts `token`, the missing banner clears cleanly.
        workspace.update(cx, |ws, cx| {
            ws.record_extractions(&login_id, vec![("token".into(), "jwt-123".into())], cx);
        });
        cx.run_until_parked();
        let after = editor.read_with(cx, |ed, cx| ed.missing_extractions(cx));
        assert!(after.is_empty());
        cx.update_window(render_window, |_, window, cx| {
            window.render_frame(cx);
        })
        .expect("render after extraction");
    }

    #[gpui_kit::test]
    async fn format_json_handles_jsonl_relaxed_and_incomplete_bodies(cx: &mut TestAppContext) {
        let req = HttpRequest {
            method: HttpMethod::Post,
            uri: "https://api.test/batch".into(),
            content_type: ContentType::Json,
            ..Default::default()
        };
        let (_workspace, api, editor, window) = setup_editor(false, req, cx);

        let samples = [
            (
                "{\"a\":1}\n{\"b\":{{value(x)}}}\n",
                "{\n    \"a\": 1\n}\n{\n    \"b\": {{value(x)}}\n}",
            ),
            (
                "{name: 'alice', active: True, tags: ['x',],}",
                "{\n    \"name\": \"alice\",\n    \"active\": true,\n    \"tags\": [\n        \"x\"\n    ]\n}",
            ),
            (
                "{\"a\": 1, \"nested\": {\"b\": [2",
                "{\n    \"a\": 1,\n    \"nested\": {\n        \"b\": [\n            2",
            ),
        ];

        for (raw, expected) in samples {
            let _ = cx.update_window(window, |_, window, cx| {
                editor.update(cx, |ed, cx| {
                    ed.focus_body_at(raw, 0, window, cx);
                    ed.format_json(window, cx);
                });
            });
            assert_eq!(editor.read_with(cx, |ed, cx| ed.shown_body(cx)), expected);
            assert_eq!(api.read_with(cx, |a, _| a.request().body.clone()), expected);
        }
    }

    #[gpui_kit::test]
    async fn url_bar_completes_environment_variables_and_keeps_path_params_out_of_prefix_menu(cx: &mut TestAppContext) {
        use gpui_kit::test::TestWindowExt as _;

        let initial = HttpRequest {
            method: HttpMethod::Post,
            uri: "{{iam_auth_host}}/auth/realms/:realm/token".into(),
            variables: vec![
                KvParam {
                    key: "realm".into(),
                    value: "{{realm}}".into(),
                    enabled: true,
                    ..Default::default()
                },
                KvParam {
                    key: "api_only_param".into(),
                    value: "99".into(),
                    enabled: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let (workspace, api, editor, _window) = setup_editor(false, initial, cx);
        let collection = workspace.read_with(cx, |ws, _| ws.collection().id.clone());
        let storage = cx.read(|cx| AppStore::global(cx).storage().clone());
        storage
            .variables()
            .create(cyberapi_store::NewVariable {
                collection: collection.clone(),
                category: cyberapi_core::model::VariableCategory::Environment,
                name: "iam_auth_host".into(),
                value: "https://auth.test".into(),
                enabled: true,
                environment: None,
            })
            .await
            .expect("host var");
        storage
            .variables()
            .create(cyberapi_store::NewVariable {
                collection,
                category: cyberapi_core::model::VariableCategory::Environment,
                name: "realm".into(),
                value: "master".into(),
                enabled: true,
                environment: None,
            })
            .await
            .expect("realm var");
        workspace.update(cx, |ws, cx| {
            ws.refresh_variables(cyberapi_core::model::VariableCategory::Environment, cx);
        });
        cx.run_until_parked();

        // `:realm` and `:api_only_param` path variables must not leak into or shadow the
        // URL environment prefix picker choices.
        let choices = editor.read_with(cx, |ed, cx| ed.url_prefix_choices(None, cx));
        assert!(choices.contains(&("iam_auth_host".into(), "https://auth.test".into())));
        assert!(choices.contains(&("realm".into(), "master".into())));
        assert!(!choices.iter().any(|(name, _)| name == "api_only_param"));

        // Typing `/auth/realms/{{re` in the URL bar offers `realm` and Enter completes it
        // without triggering a send.
        let mut window_editor = None;
        let render_window: AnyWindowHandle = cx
            .open_window(size(px(900.), px(600.)), |window, cx| {
                let ed = cx.new(|cx| RequestEditor::new(workspace.clone(), api.clone(), window, cx));
                window_editor = Some(ed.clone());
                Root::new(ed, window, cx)
            })
            .into();
        let window_editor = window_editor.expect("window editor built");
        cx.run_until_parked();
        cx.update_window(render_window, |_, window, cx| {
            window.render_frame(cx);
            let uri_input = window_editor.read(cx).uri.clone();
            uri_input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
                input.replace("/auth/realms/{{re", window, cx);
            });
        })
        .expect("window");
        cx.run_until_parked();

        assert!(window_editor.read_with(cx, |ed, cx| ed.uri_hints.read(cx).is_open()));

        cx.update_window(render_window, |_, window, cx| {
            window.render_frame(cx);
            window.press("enter", cx);
        })
        .expect("window");
        cx.run_until_parked();

        assert_eq!(
            window_editor.read_with(cx, |ed, cx| ed.shown_uri(cx)),
            "/auth/realms/{{realm}}"
        );
        assert!(!window_editor.read_with(cx, |ed, cx| ed.uri_hints.read(cx).is_open()));
        assert!(api.read_with(cx, |a, _| a.sending_since().is_none()));
    }
}
