//! The selected API's request (M4): method, environment and URI, the send
//! button, and the Body / Query / Header / Auth tabs. One per selected API;
//! everything it edits goes to the API's `ApiState`.

// The action, named apart from the `Send` trait.
use super::auth_editor::{AuthEditor, AuthFor};
use crate::states::{ApiEvent, ApiState, AppStore, WorkspaceState};
use crate::views::json_tree::JsonTree;
use crate::views::kv_editor::{KvEditor, KvEvent, KvOptions};
use crate::views::template_hints::{self, HintSource};
use cyberapi_core::import::format_uri_with_query;
use cyberapi_core::model::{ContentType, HttpMethod, HttpRequest, split_env_prefix};
use cyberapi_core::prefs::RequestTab;
use cyberapi_core::send::{self, form_fields};
#[cfg(test)]
use gpui_kit::App;
use gpui_kit::component::dialog::ANIMATION_DURATION;
use gpui_kit::component::input::{EditorState, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, StyledExt as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div,
};
use rust_i18n::t;
use std::collections::HashMap;
use std::time::Duration;

/// How long after the last keystroke the JSON body is checked.
pub(super) const JSON_CHECK_AFTER: Duration = Duration::from_millis(300);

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
    /// #11: per-API collaboration comments and `@username` mentions.
    comments: Entity<super::comments_panel::CommentsPanel>,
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
pub(super) fn uri_field_text(request: &HttpRequest, query_in_url: bool) -> String {
    if query_in_url {
        let full = format_uri_with_query(&request.uri, &request.query);
        split_env_prefix(&full).1.to_string()
    } else {
        split_env_prefix(&request.uri).1.to_string()
    }
}

mod graphql_grpc;
mod render_bar;
mod render_body;
mod send_flow;
#[cfg(test)]
mod tests;
mod uri_and_body;

use graphql_grpc::{GraphQlFields, graphql_fields, grpc_message_state};
use render_body::body_state;

/// What the body type menu calls a content type: its MIME type, GraphQL, or
/// Binary / File (since a binary file's MIME follows its filename).
pub(super) fn content_type_label(content_type: ContentType) -> String {
    match content_type {
        ContentType::Binary => t!("editor.body_binary").to_string(),
        ContentType::GraphQl => "GraphQL".to_string(),
        other => other.as_str().to_string(),
    }
}

pub(super) fn content_type_header(headers: &[cyberapi_core::model::KvParam]) -> String {
    headers
        .iter()
        .rev()
        .find(|kv| kv.enabled && kv.key.trim().eq_ignore_ascii_case("content-type"))
        .map(|kv| kv.value.clone())
        .unwrap_or_default()
}

/// Names the address menu can put in front of the URI. Adding a variable
/// writes a blank row at once (`VariablesState::add`); with no name it
/// draws as an empty band, and choosing it would write `{{}}`.
pub(super) fn prefix_choices(variables: &[(String, String)]) -> Vec<&(String, String)> {
    variables.iter().filter(|(name, _)| !name.trim().is_empty()).collect()
}

/// What the address field says while empty: a gRPC call's address is
/// `host:port` more often than a URL, and it takes no cURL command (#73).
pub(super) fn uri_placeholder(method: HttpMethod) -> String {
    match method {
        HttpMethod::Grpc => t!("editor.grpc_uri_placeholder"),
        HttpMethod::WebSocket => t!("editor.ws_uri_placeholder"),
        _ => t!("editor.uri_placeholder"),
    }
    .to_string()
}

/// How many of the settings an API sets of its own (#71).
pub(super) fn overridden(settings: &cyberapi_core::prefs::RequestSettings) -> usize {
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
        let comments = {
            let (workspace, api) = (workspace.clone(), api.clone());
            cx.new(|cx| super::comments_panel::CommentsPanel::new(workspace, api, window, cx))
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
            comments,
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
                                                    .overflow_hidden()
                                                    .text_xs()
                                                    .text_color(muted)
                                                    .tooltip(move |window, cx| {
                                                        gpui_kit::component::tooltip::Tooltip::new(
                                                            path_hint_tip.clone(),
                                                        )
                                                        .build(window, cx)
                                                    })
                                                    .child(crate::views::ellipsis_text(path_hint)),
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
            RequestTab::Comments => self.comments.clone().into_any_element(),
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
        let unresolved = self.unresolved_variables(cx);
        v_flex()
            .size_full()
            .child(self.render_bar(window, cx))
            .when(!missing.is_empty(), |column| {
                column.child(self.render_missing_extractions(&missing, cx))
            })
            .when(!unresolved.is_empty(), |column| {
                column.child(self.render_unresolved_variables(&unresolved, cx))
            })
            .when(scratch, |column| column.child(self.scratch_note(cx)))
            .child(self.render_tabs(tab, cx))
            .child(v_flex().flex_1().min_h_0().child(content))
    }
}
