//! URI, query/path parameter sync, body editing, content-type switching, and JSON checks.

use super::super::auth_editor::{AuthEditor, AuthFor};
use super::super::tell_unsent_body;
use super::super::{ai_actions, assertions_editor, docs_editor, request_settings, scripts_editor};
use super::graphql_grpc::grpc_message_state;
use super::render_body::body_state;
use super::{JSON_CHECK_AFTER, RequestEditor, content_type_header, uri_field_text, uri_placeholder};
use crate::json_view_local::JsonView;
use crate::states::AppStore;
use crate::this_build;
use crate::views::kv_editor::{KvEditor, KvEvent, KvOptions};
use crate::views::template_hints::{self};
use cyberapi_core::import::{parse_uri_into_query, request_from_curl, split_url};
use cyberapi_core::model::{ContentType, HttpMethod, HttpRequest, split_env_prefix};
use cyberapi_core::send::{self, form_fields, unsent_body};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::input::{EditorState, InputEvent};
use gpui_kit::component::notification::Notification;
use gpui_kit::{App, AppContext as _, Context, Entity, PathPromptOptions, Subscription, Task, Window};
use rust_i18n::t;

impl RequestEditor {
    /// Works out why the JSON body would not parse once typing stops, off
    /// the main thread: at each keystroke, a big body was parsed whole
    /// (PERF-10).
    pub(super) fn check_json(&mut self, cx: &mut Context<Self>) {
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
            let Ok((body, schema, shared_schemas)) = this.update(cx, |this, cx| {
                let schema = this.active_request_schema(cx);
                let shared_schemas = this.workspace.read(cx).project_settings().schemas.clone();
                this.checked_schema = schema.clone();
                (this.api.read(cx).request().body.clone(), schema, shared_schemas)
            }) else {
                return;
            };
            let (problem, schema_problem) = cx
                .background_spawn(async move {
                    let problem = send::json_problem(&body);
                    let schema_problem = match (&problem, &schema) {
                        (None, Some(schema)) => {
                            send::request_schema_problem_with_schemas(&body, schema, &shared_schemas)
                        }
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
    pub(super) fn body_shows_tree(&self, cx: &App) -> bool {
        self.body_as_tree
            .unwrap_or(AppStore::global(cx).state().read(cx).json_view() == JsonView::Tree)
    }

    pub(super) fn sync_body_tree(&mut self, cx: &mut Context<Self>) {
        let text = send::strip_json_comments(&self.body.read(cx).value());
        self.json_tree.update(cx, |tree, cx| tree.set_text(&text, cx));
    }

    /// Fill the tree from the editor when this body is actually drawn as one.
    pub(super) fn sync_body_tree_if_shown(&mut self, cx: &mut Context<Self>) {
        if self.api.read(cx).request().content_type == ContentType::Json && self.body_shows_tree(cx) {
            self.sync_body_tree(cx);
        }
    }

    pub(super) fn watch_body(body: &Entity<EditorState>, window: &mut Window, cx: &mut Context<Self>) -> Subscription {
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

    /// F7.10: the request came back from the history; every field reads it.
    pub(super) fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
            cx.new(|cx| request_settings::RequestSettingsView::new(api, window, cx))
        };
        self.assertions = {
            let (workspace, api) = (self.workspace.clone(), self.api.clone());
            cx.new(|cx| assertions_editor::AssertionsEditor::new(workspace, api, window, cx))
        };
        self.scripts = {
            let (workspace, api) = (self.workspace.clone(), self.api.clone());
            cx.new(|cx| scripts_editor::ScriptsEditor::new(workspace, api, window, cx))
        };
        self.docs = {
            let api = self.api.clone();
            cx.new(|cx| docs_editor::DocsEditor::new(api, window, cx))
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
    pub(in crate::views::workspace) fn flush(&mut self, cx: &mut Context<Self>) {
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
    pub(super) fn take_curl(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let text = self.uri.read(cx).value().to_string();
        self.fill_from_curl(&text, window, cx)
    }

    pub(super) fn fill_from_curl(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(request) = request_from_curl(text) else {
            return false;
        };
        let unsent = unsent_body(&request).then_some(request.method);
        let focus_get_body = request.method == HttpMethod::Get
            && request.content_type != ContentType::GraphQl
            && !cyberapi_core::send::body_is_blank(&request);
        self.api.update(cx, |api, cx| api.replace_request(request, cx));
        // The fields read the request now, not once the event is handled:
        // Enter sends at once, and sending first saves what the fields hold
        // — the URL field still the command (#55).
        self.reload(window, cx);
        if focus_get_body {
            let api = self.api.clone();
            self.workspace.update(cx, |ws, cx| {
                ws.set_tab(&api, cyberapi_core::prefs::RequestTab::Body, cx)
            });
        }
        window.push_notification(Notification::success(t!("editor.curl_filled").to_string()), cx);
        if let Some(method) = unsent {
            tell_unsent_body(method, window, cx);
        }
        true
    }

    /// #50: a query in the URI field goes to the end of the Query list, and
    /// the field keeps the rest, so each parameter has one place. Moved as
    /// the field is committed, not as it is typed, which would take the
    /// text from under the caret. Skipped when `query_in_url` is enabled (R5).
    pub(super) fn take_query(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
    pub(in crate::views::workspace) fn apply_query_in_url_mode(
        &mut self,
        query_in_url: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
    pub(super) fn current_full_uri(&self, cx: &App) -> String {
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

    pub(super) fn path_rows_from(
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

    pub(super) fn sync_path_params(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn save_uri(&mut self, cx: &mut Context<Self>) {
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
    pub(super) fn take_prefix(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.uri.read(cx).value().trim().to_string();
        let (Some(_), rest) = split_env_prefix(&text) else {
            return;
        };
        let rest = rest.to_string();
        self.save_uri(cx);
        self.uri.update(cx, |input, cx| input.set_value(rest, window, cx));
    }

    /// F4.4: the environment variable the URI starts with, or none.
    pub(super) fn set_environment(&mut self, name: Option<String>, cx: &mut Context<Self>) {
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
    pub(super) fn set_content_type(&mut self, content_type: ContentType, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn apply_content_type(
        &mut self,
        content_type: ContentType,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    pub(super) fn sync_binary_content_type_to_headers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
    pub(super) fn pick_binary_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(super) fn clear_binary_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_binary_file(String::new(), window, cx);
    }

    /// F4.7: JSON/JSONL indented by four spaces, normalizing relaxed syntax
    /// and falling back to lexical indentation while keeping templates intact.
    pub(super) fn format_json(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
    pub(super) fn active_request_schema(&self, cx: &App) -> Option<String> {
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
    pub(super) fn generate_sample_body(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(schema) = self.active_request_schema(cx) else {
            return;
        };
        let shared = &self.workspace.read(cx).project_settings().schemas;
        match cyberapi_core::schema_docs::sample_of_schema_with_schemas(&schema, shared) {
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
    pub(super) fn open_ai_sample_body(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        ai_actions::open_generate_sample_body(
            self.workspace.clone(),
            self.api.clone(),
            schema,
            current_body,
            on_apply,
            window,
            cx,
        );
    }
}
