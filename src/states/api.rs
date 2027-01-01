//! The selected API (M4, M5, M7): the request as the editor holds it, its
//! saving, sending it, and its responses.
//!
//! One per selected API, made by the workspace, so an edit can only ever be
//! saved to the API it was made on — the old app checked "the API the edit
//! was made on is still the selected one" before each save (F4.11); here the
//! state *is* the API's. Method and URI save at once (F4.2 / F4.3), the rest
//! 300 ms after the last change; whatever is still unsaved when the state goes
//! (another API selected, the project left) is saved then.
//!
//! Sending (F5.1): one request at a time; sending again while one is out
//! cancels it, and a cancelled request is dropped — its connection closes
//! (#2) — rather than left to finish unseen. A second click within 200 ms of
//! the first is taken as a double click and ignored.
//!
//! An answer that is an event stream (`cyberapi_core::sse`) shows as it
//! comes ([`LiveStream`]); sending again then stops it, and what came is
//! the answer, kept like any other.
//!
//! A gRPC call (`cyberapi_core::grpc`) is encoded with definitions: from the
//! server's reflection, or `.proto` files on the desktop. The project keeps
//! the ones loaded for an address, for every API sent there; the API keeps
//! the files its chosen service needs.
//!
//! What was typed for a request's `prompt`s (D1) is kept while the app runs,
//! by project, never saved: the next send's dialog starts with it, and the
//! request's code, schema and reflection take it.

use super::api_history::Checks;
#[allow(unused_imports)]
pub use super::api_history::GraphQlErrors;
use super::api_stream::not_sent;
#[allow(unused_imports)]
pub use super::api_stream::{LiveStream, remember_typed, typed_prompts};
use super::api_stream::{OpenCall, OpenSocket, Sending};
use super::{Load, WorkspaceState, run_serial};
use crate::this_build;
use cyberapi_core::auth::Auth;
use cyberapi_core::code::CodeTarget;
use cyberapi_core::graphql_schema::Schema;
use cyberapi_core::grpc::{self, Definitions, FROM_REFLECTION, GrpcBody};
use cyberapi_core::model::{
    ApiSetting, ApiStatus, ContentType, Example, HttpMethod, HttpRequest, KvParam, normalize_tags,
};
use cyberapi_core::prefs::RequestSettings;
use cyberapi_core::response::{HttpResponse, RESPONSE_LIMIT};
use cyberapi_core::template::Answers;
use cyberapi_core::{CollectionId, ItemId};
use cyberapi_http::{CallOut, SocketOut};
use cyberapi_service::{PreScriptFailure, Sender};
use cyberapi_store::StoreError;
use gpui_kit::{App, AppContext as _, Context, EventEmitter, Task, WeakEntity};
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tracing::warn;
use web_time::Instant;

/// How long typing waits before it is saved (F4.11).
pub const SAVE_DELAY: Duration = Duration::from_millis(300);
/// A send this soon after the last one is the same click (F5.1).
const DOUBLE_CLICK: Duration = Duration::from_millis(200);

#[derive(Clone, Debug)]
pub enum ApiEvent {
    /// A change could not be saved, or the history could not be read.
    Failed(StoreError),
    /// Nothing was sent: the request could not be prepared (F5.7).
    NotSent(String),
    /// Nothing was sent: the URI starts with an environment variable no
    /// enabled one is named as (#50). Its name, and the named environment
    /// it was sent in (#61), for the view to say.
    NoEnvironment { name: String, within: Option<String> },
    /// Nothing was sent: `env(NAME)` (D2) names a variable this machine has
    /// not set.
    EnvUnset(String),
    /// Nothing was sent: a GraphQL body's variables are not a JSON object
    /// once their templates ran. Why, for the view to say.
    GraphQlVariables(String),
    /// The request was replaced from the history or a cURL paste: the editor's
    /// fields read it again.
    RequestReplaced,
    /// The code asked for (F7.8, #69), for the clipboard: what it is
    /// written as, and the code.
    Code(CodeTarget, String),
    /// A body was saved in the downloads folder, there (F7.5).
    Saved(String),
    /// A body could not be saved, or opened outside the app: why.
    NotSaved(String),
    /// A GraphQL endpoint gave no schema: why.
    NoSchema(String),
    /// gRPC definitions were loaded, with this many methods; the example
    /// message of the method a call without one took, for a message not
    /// written yet.
    GrpcDefinitions { methods: usize, example: Option<String> },
    /// No gRPC definitions: why.
    NoGrpcDefinitions(String),
}

/// gRPC definitions, and where they came from (`GrpcBody::source`).
pub struct GrpcDefinitions {
    pub definitions: Definitions,
    pub source: String,
}

pub struct ApiState {
    pub(super) sender: Sender,
    pub(super) workspace: WeakEntity<WorkspaceState>,
    pub(super) collection: CollectionId,
    pub(super) api: ItemId,
    /// A viewer's edits stay here: they send, and are never saved (§9.2).
    editable: bool,
    /// F1: a scratch request. Its edits are the reader's, in the workspace
    /// prefs, even a viewer's. Closing the tab drops them.
    scratch: bool,
    /// The workspace's pref saves, so a scratch written as the editor goes
    /// lands after the one already on its way.
    pref_saves: Arc<async_lock::Mutex<()>>,
    pub(super) request: HttpRequest,
    /// What the store has, as far as this state knows; `None` after a save
    /// failed, so the next one goes out whatever it holds.
    pub(super) saved: Option<HttpRequest>,
    save_task: Option<Task<()>>,
    /// The saves, one at a time in the order made: each writes the whole
    /// request, and one that landed after a later one would undo it.
    saves: Arc<async_lock::Mutex<()>>,
    pub(super) sending: Option<Sending>,
    /// The event stream being answered, while it comes.
    pub(super) live: Option<LiveStream>,
    /// PERF-6: the most a WebSocket's or a streaming gRPC call's messages
    /// keep; [`RESPONSE_LIMIT`], a test's less.
    pub(super) live_limit: usize,
    /// E1: the WebSocket open, while it is.
    pub(super) socket: Option<OpenSocket>,
    /// E2: the gRPC call open, while it is.
    pub(super) call: Option<OpenCall>,
    last_send: Option<Instant>,
    /// Newest first (F7.9). Shared, so the panel takes one for each frame
    /// without copying its body.
    pub(super) responses: Vec<Arc<HttpResponse>>,
    pub(super) history: Load,
    /// The response the panel shows: the newest unless one was chosen.
    pub(super) shown: Option<String>,
    /// D4: one asked for from the project's recent list before the history
    /// was read: chosen once it is.
    pub(super) wanted: Option<String>,
    /// PERF-9: the responses held as a list shows them, without their
    /// bodies: each is read whole before it is shown. The newest, and the
    /// one shown, are held whole.
    pub(super) partial: HashSet<String>,
    /// PERF-9: the response being read whole, chosen once it is.
    pub(super) reading: Option<String>,
    /// A GraphQL endpoint's schema being asked for.
    asking_schema: Option<Task<()>>,
    /// gRPC definitions being loaded.
    loading_grpc: Option<Task<()>>,
    /// The gRPC definitions the body keeps, read once for the descriptors
    /// it keeps: what the view draws asks for them every frame.
    pub(super) own_grpc: RefCell<Option<(String, Option<Arc<GrpcDefinitions>>)>>,
    /// PERF-10: a gRPC call's body read, by the body it was read from: the
    /// view draws it every frame, and it holds the definitions in base64.
    pub(super) grpc_body: RefCell<Option<(String, Rc<GrpcBody>)>>,
    /// A1: the shown response's body read as JSON, once for each response:
    /// every keystroke in an assertion checks it again.
    pub(super) checked_json: RefCell<Option<(String, Option<Arc<serde_json::Value>>)>>,
    /// PERF-3b: a large response body being parsed as JSON in the background.
    pub(super) parsing_json: Option<(String, Task<()>)>,
    /// A1: the last outcomes; the editor and the panel ask for them every
    /// frame.
    pub(super) checks: RefCell<Option<Checks>>,
    /// PERF-2: a GraphQL answer's errors, by the response they are of: the
    /// panel asks every frame, the query editor at every change.
    pub(super) graphql_errors: RefCell<Option<(String, Rc<GraphQlErrors>)>>,
    /// F7b: when open in a window of its own, the environment this tab sends
    /// in instead of the workspace's (`None` = follow workspace,
    /// `Some(None)` = no environment, `Some(Some(id))` = named environment).
    environment_override: Option<Option<cyberapi_core::EnvironmentId>>,
    /// A5: structured error + console logs from a failed pre-request script.
    pub(super) pre_script_failure: Option<PreScriptFailure>,
    /// A5: response id whose console panel output the user temporarily cleared.
    pub(super) hidden_logs_for: Option<String>,
}

impl EventEmitter<ApiEvent> for ApiState {}

impl ApiState {
    pub fn new(
        sender: Sender,
        workspace: WeakEntity<WorkspaceState>,
        api: &ApiSetting,
        editable: bool,
        scratch: bool,
        pref_saves: Arc<async_lock::Mutex<()>>,
        cx: &mut Context<Self>,
    ) -> Self {
        // An edit not saved yet is saved as the state goes.
        cx.on_release(|this, cx| {
            if this.scratch {
                // Closing the tab marks it saved and drops it. What is left
                // unsaved — the project was left — is written after the
                // prefs save already on its way, and only while the scratch
                // is still there.
                if this.saved.as_ref() == Some(&this.request) {
                    return;
                }
                let (saves, storage, collection) = (
                    this.pref_saves.clone(),
                    this.sender.storage.clone(),
                    this.collection.clone(),
                );
                let (id, request) = (this.api.clone(), this.request.clone());
                cx.background_spawn(async move {
                    let _turn = saves.lock().await;
                    let Ok(mut prefs) = storage.prefs().workspace(collection.clone()).await else {
                        return;
                    };
                    let Some(scratch) = prefs.scratches.iter_mut().find(|scratch| scratch.id == id) else {
                        return;
                    };
                    scratch.request = request;
                    if let Err(error) = storage.prefs().set_workspace(collection, prefs).await {
                        warn!(%error, "the scratch request could not be saved");
                    }
                })
                .detach();
                return;
            }
            if this.editable && this.saved.as_ref() != Some(&this.request) {
                let call = this.sender.storage.tree().save_request(
                    this.collection.clone(),
                    this.api.clone(),
                    this.request.clone(),
                );
                cx.background_spawn(async move {
                    if let Err(error) = call.await {
                        warn!(%error, "the request could not be saved");
                    }
                })
                .detach();
            }
        })
        .detach();
        let mut state = Self {
            sender,
            workspace,
            collection: api.collection.clone(),
            api: api.id.clone(),
            editable,
            scratch,
            pref_saves,
            request: api.request.clone(),
            saved: Some(api.request.clone()),
            save_task: None,
            saves: Arc::default(),
            sending: None,
            live_limit: RESPONSE_LIMIT,
            live: None,
            socket: None,
            call: None,
            last_send: None,
            responses: Vec::new(),
            history: Load::Loading,
            shown: None,
            wanted: None,
            partial: HashSet::new(),
            reading: None,
            asking_schema: None,
            loading_grpc: None,
            own_grpc: RefCell::new(None),
            grpc_body: RefCell::new(None),
            checked_json: RefCell::new(None),
            parsing_json: None,
            checks: RefCell::new(None),
            graphql_errors: RefCell::new(None),
            environment_override: None,
            pre_script_failure: None,
            hidden_logs_for: None,
        };
        state.load_history(cx);
        state
    }

    pub fn api(&self) -> &ItemId {
        &self.api
    }

    /// F1: this editor holds a scratch request, not an API in the tree.
    pub fn is_scratch(&self) -> bool {
        self.scratch
    }

    /// Whether the reader may change the project's requests: a viewer's
    /// edits stay their own (§9.2).
    pub fn editable(&self) -> bool {
        self.editable
    }

    /// The project it is of, for what lists the project's (D4).
    pub fn workspace(&self) -> &WeakEntity<WorkspaceState> {
        &self.workspace
    }

    /// Whether the editor holds a change the store has not had.
    pub fn has_unsaved(&self) -> bool {
        self.editable && self.saved.as_ref() != Some(&self.request)
    }

    /// Drops the change not saved yet, so the state goes without saving it:
    /// what it would be saved into is being replaced (`docs/server-sync.md`
    /// §3.3, the server's over the reader's).
    pub fn forget_unsaved(&mut self) {
        self.save_task = None;
        self.saved = Some(self.request.clone());
    }

    pub fn request(&self) -> &HttpRequest {
        &self.request
    }

    /// When the request on its way was sent, if one is.
    pub fn sending_since(&self) -> Option<Instant> {
        self.sending.as_ref().map(|sending| sending.started)
    }

    /// Whether this API is kept local, out of the sync (server-sync §3.4).
    pub fn local_only(&self, cx: &App) -> bool {
        self.workspace
            .upgrade()
            .is_some_and(|workspace| workspace.read(cx).local_members().contains(&self.api))
    }

    /// F4.2: saved at once. To or from gRPC, the body becomes the call's
    /// message, or the message the body; the editor reads it again.
    pub fn set_method(&mut self, method: HttpMethod, cx: &mut Context<Self>) {
        if self.request.method != method {
            let body = grpc::switched_body(&self.request.body, self.request.method, method);
            let mut replaced = body != self.request.body;
            self.request.body = body;
            self.request.method = method;
            // E1: a WebSocket's message is text; a form or a GraphQL body
            // reads as the text it is kept as.
            if method == HttpMethod::WebSocket
                && (self.request.content_type.is_key_value()
                    || matches!(self.request.content_type, ContentType::GraphQl | ContentType::Binary))
            {
                self.request.content_type = ContentType::Json;
                replaced = true;
            }
            self.save_now(cx);
            let api = self.api.clone();
            let _ = self
                .workspace
                .update(cx, |workspace, cx| workspace.method_changed(&api, cx));
            if replaced {
                cx.emit(ApiEvent::RequestReplaced);
            }
        }
    }

    /// F4.3: called as the URI field is left; saved at once, trimmed.
    pub fn set_uri(&mut self, uri: String, cx: &mut Context<Self>) {
        let uri = uri.trim().to_string();
        if self.request.uri != uri {
            self.request.uri = uri;
            self.save_now(cx);
        }
    }

    /// F4.6: a new type starts an empty body (the view asks first when the
    /// body is not empty).
    pub fn set_content_type(&mut self, content_type: ContentType, cx: &mut Context<Self>) {
        if self.request.content_type != content_type {
            self.request.content_type = content_type;
            self.request.body.clear();
            self.save_now(cx);
        }
    }

    /// F4.7: text bodies are kept trimmed; form bodies as their list's JSON.
    pub fn set_body(&mut self, body: String, cx: &mut Context<Self>) {
        let body = if self.request.content_type.is_key_value() {
            body
        } else {
            body.trim().to_string()
        };
        if self.request.body != body {
            self.request.body = body;
            self.save_later(cx);
        }
    }

    /// The whole request at once (a cURL command pasted as the URI), saved
    /// at once; the editor reads it back.
    pub fn replace_request(&mut self, request: HttpRequest, cx: &mut Context<Self>) {
        if self.request == request {
            return;
        }
        let method_changed = self.request.method != request.method;
        self.request = request;
        self.save_now(cx);
        if method_changed {
            let api = self.api.clone();
            let _ = self
                .workspace
                .update(cx, |workspace, cx| workspace.method_changed(&api, cx));
        }
        cx.emit(ApiEvent::RequestReplaced);
    }

    /// Updates the in-memory request to match what was already persisted to the
    /// store (e.g. after project-wide find-and-replace or an external MCP
    /// write), clearing any pending debounce without issuing a duplicate save.
    pub fn set_stored_request(&mut self, request: HttpRequest, cx: &mut Context<Self>) {
        self.forget_unsaved();
        if self.request == request {
            return;
        }
        self.request = request;
        cx.emit(ApiEvent::RequestReplaced);
        cx.notify();
    }

    /// F4.8: a form or multipart body's fields. A gRPC call's body is its
    /// own: the hidden list writes nothing there.
    pub fn set_form(&mut self, fields: Vec<KvParam>, cx: &mut Context<Self>) {
        if self.request.method == HttpMethod::Grpc {
            return;
        }
        self.set_body(serde_json::to_string(&kept(fields)).unwrap_or_default(), cx);
    }

    pub fn set_query(&mut self, query: Vec<KvParam>, cx: &mut Context<Self>) {
        let query = kept(query);
        if self.request.query != query {
            self.request.query = query;
            self.save_later(cx);
        }
    }

    pub fn set_headers(&mut self, headers: Vec<KvParam>, cx: &mut Context<Self>) {
        let headers = kept(headers);
        if self.request.headers != headers {
            self.request.headers = headers;
            self.save_later(cx);
        }
    }

    /// #66: how the API signs in.
    pub fn set_auth(&mut self, auth: Auth, cx: &mut Context<Self>) {
        if self.request.auth != auth {
            self.request.auth = auth;
            self.save_later(cx);
        }
    }

    /// F3: what the API is for, as the editor has it.
    pub fn set_description(&mut self, description: String, cx: &mut Context<Self>) {
        if self.request.description != description {
            self.request.description = description;
            self.save_later(cx);
        }
    }

    pub fn set_status(&mut self, status: ApiStatus, cx: &mut Context<Self>) {
        if (!self.editable && !self.scratch) || self.request.status == status {
            return;
        }
        self.request.status = status;
        self.notify_workspace_meta(cx);
        self.save_now(cx);
    }

    pub fn set_tags(&mut self, tags: Vec<String>, cx: &mut Context<Self>) {
        let tags = normalize_tags(tags);
        if (!self.editable && !self.scratch) || self.request.tags == tags {
            return;
        }
        self.request.tags = tags;
        self.notify_workspace_meta(cx);
        self.save_now(cx);
    }

    pub fn add_tag(&mut self, tag: String, cx: &mut Context<Self>) {
        let mut next = self.request.tags.clone();
        next.push(tag);
        self.set_tags(next, cx);
    }

    pub fn remove_tag(&mut self, tag: &str, cx: &mut Context<Self>) {
        let next: Vec<String> = self
            .request
            .tags
            .iter()
            .filter(|existing| existing.as_str() != tag)
            .cloned()
            .collect();
        self.set_tags(next, cx);
    }

    fn notify_workspace_meta(&self, cx: &mut Context<Self>) {
        if self.scratch {
            return;
        }
        let id = self.api.clone();
        let status = self.request.status;
        let tags = self.request.tags.clone();
        let workspace = self.workspace.clone();
        cx.defer(move |cx| {
            let _ = workspace.update(cx, |ws, cx| ws.api_meta_changed(&id, status, tags, cx));
        });
    }

    /// F11: the request body's JSON Schema, as edited in Docs; blank clears it.
    pub fn set_request_schema(&mut self, schema: Option<String>, cx: &mut Context<Self>) {
        let schema = schema.filter(|text| !text.trim().is_empty());
        if self.request.request_schema != schema {
            self.request.request_schema = schema;
            self.save_later(cx);
        }
    }

    /// F3: the response shown kept as an example named `name`; `false` when
    /// it cannot be one — no status, no text, or too long.
    pub fn keep_example(&mut self, name: &str, cx: &mut Context<Self>) -> bool {
        let Some(example) = self.shown_response().and_then(|shown| Example::of(shown, name)) else {
            return false;
        };
        self.request.examples.push(example);
        self.save_later(cx);
        true
    }

    /// F3: the example at `at` no longer kept.
    pub fn remove_example(&mut self, at: usize, cx: &mut Context<Self>) {
        if at < self.request.examples.len() {
            self.request.examples.remove(at);
            self.save_later(cx);
        }
    }

    /// A5: the API's pre-request script, saved once typing settles.
    pub fn set_pre_request_script(&mut self, script: String, cx: &mut Context<Self>) {
        if self.request.pre_request_script != script {
            self.request.pre_request_script = script;
            self.save_later(cx);
        }
    }

    /// A5: the API's post-response script, saved once typing settles.
    pub fn set_post_response_script(&mut self, script: String, cx: &mut Context<Self>) {
        if self.request.post_response_script != script {
            self.request.post_response_script = script;
            self.save_later(cx);
        }
    }

    /// A5: structured failure from the most recent failed pre-request script.
    pub fn pre_script_failure(&self) -> Option<&PreScriptFailure> {
        self.pre_script_failure.as_ref()
    }

    /// D5: the API's own variables.
    pub fn set_variables(&mut self, variables: Vec<KvParam>, cx: &mut Context<Self>) {
        let variables = kept(variables);
        if self.request.variables != variables {
            self.request.variables = variables;
            self.save_later(cx);
        }
    }

    /// #71: the API's own sending settings.
    pub fn set_settings(&mut self, settings: RequestSettings, cx: &mut Context<Self>) {
        if self.request.settings != settings {
            self.request.settings = settings;
            self.save_later(cx);
        }
    }

    pub(super) fn save_later(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let _ = this.update(cx, |this, cx| this.save_now(cx));
        }));
    }

    /// Saves what the editor holds, unless the store has it already.
    /// A scratch request is kept in the reader's prefs, a viewer's too.
    pub fn save_now(&mut self, cx: &mut Context<Self>) {
        self.save_task = None;
        cx.notify();
        if self.scratch {
            if self.saved.as_ref() == Some(&self.request) {
                return;
            }
            let request = self.request.clone();
            self.saved = Some(request.clone());
            let id = self.api.clone();
            let workspace = self.workspace.clone();
            // Leaving a tab, and a push, call this while the workspace is
            // already being updated. The scratch is written once that returns.
            cx.defer(move |cx| {
                let _ = workspace.update(cx, |workspace, cx| workspace.keep_scratch(&id, request, cx));
            });
            return;
        }
        if !self.editable || self.saved.as_ref() == Some(&self.request) {
            return;
        }
        let request = self.request.clone();
        let call = self
            .sender
            .storage
            .tree()
            .save_request(self.collection.clone(), self.api.clone(), request.clone());
        // Marked saved now, so a change while the call is out saves again.
        self.saved = Some(request.clone());
        run_serial(cx, &self.saves, call, move |this, result, cx| match result {
            Ok(setting) => {
                let _ = this
                    .workspace
                    .update(cx, |workspace, cx| workspace.api_saved(setting, cx));
            }
            Err(error) => {
                // Not saved after all: the next save goes out — unless the
                // editor has moved on to a request of the history meanwhile.
                if this.saved.as_ref() == Some(&request) {
                    this.saved = None;
                }
                cx.emit(ApiEvent::Failed(error));
            }
        });
    }

    pub(super) fn note_tab_send(&self, cx: &mut Context<Self>) {
        let (workspace, api_id) = (self.workspace.clone(), self.api.clone());
        cx.defer(move |cx| {
            let _ = workspace.update(cx, |workspace, cx| workspace.record_tab_send(&api_id, cx));
        });
    }

    /// F5.1: sends, or cancels the request on its way. `answers` are the
    /// reader's to the `openFile` and the `prompt`s the request needs; what
    /// was typed is kept for the next time.
    pub fn send_or_cancel(&mut self, answers: Answers, cx: &mut Context<Self>) {
        if self.last_send.is_some_and(|last| last.elapsed() < DOUBLE_CLICK) {
            return;
        }
        self.last_send = Some(Instant::now());
        // E1: an open WebSocket is closed — the server is told, and what
        // went each way is kept once it answers.
        if let Some(socket) = &self.socket {
            let _ = socket.outgoing.unbounded_send(SocketOut::Close);
            if let Some(live) = self.live.as_mut() {
                live.stopping = true;
            }
            cx.notify();
            return;
        }
        // E2: an open call is given up. This is before the generic branch:
        // the call's task has no stop signal, so that branch would do nothing.
        if self.call.is_some() {
            if let Some(call) = self.call.as_mut() {
                let _ = call.outgoing.unbounded_send(CallOut::Cancel);
            }
            if let Some(live) = self.live.as_mut() {
                live.stopping = true;
            }
            cx.notify();
            return;
        }
        if let Some(sending) = self.sending.as_mut() {
            // An event stream that has begun ends, and is kept; any other
            // request is dropped.
            match self.live.as_mut() {
                Some(live) => {
                    if let Some(stop) = sending.stop.take() {
                        let _ = stop.send(());
                        live.stopping = true;
                    }
                }
                None => self.sending = None,
            }
            cx.notify();
            return;
        }
        self.save_now(cx);
        self.pre_script_failure = None;
        self.hidden_logs_for = None;
        remember_typed(&self.collection, &answers.prompts, cx);
        self.note_tab_send(cx);
        self.start_standard_send(answers, cx);
    }

    /// Timeouts and how a request goes out are read when it goes out. The
    /// sender was built when this API was opened, so a change in settings
    /// would otherwise wait for the next launch (#42). A workspace opened on
    /// its own, as the state tests do, has no app state and keeps the
    /// settings it set.
    /// What was typed for the project's `prompt`s while the app runs.
    pub fn typed(&self, cx: &App) -> Answers {
        Answers {
            file: None,
            prompts: typed_prompts(&self.collection, cx),
        }
    }

    pub(super) fn sender(&mut self, cx: &App) -> Sender {
        if let Some(store) = cx.try_global::<super::AppStore>() {
            let prefs = store.state().read(cx).prefs();
            self.sender.timeouts = prefs.timeouts;
            self.sender.sending = prefs.sending.clone();
        }
        // #66, #61, F7b: what the API takes from its folders and project now,
        // and the environment it sends in (its window's override or the
        // workspace's).
        if let Some(workspace) = self.workspace.upgrade() {
            let workspace = workspace.read(cx);
            self.sender.inherited = workspace.inherited(&self.api);
            self.sender.environment = self.effective_environment(workspace).cloned();
            // D3: the reader's values of the secret ones.
            self.sender.secrets = workspace.secrets();
            // M2: session runtime values extracted from responses.
            self.sender.runtime = workspace.runtime_values();
            // R19: shared or project-isolated cookie jar.
            self.sender.cookie_scope = workspace.cookie_scope();
        }
        self.sender.clone()
    }

    pub fn set_cookie_scope(&mut self, scope: cyberapi_core::cookie::CookieScope) {
        self.sender.cookie_scope = scope;
    }

    /// F7b: the environment override set for this tab while it is in a window
    /// of its own (`None` = follow the workspace).
    pub fn environment_override(&self) -> Option<Option<&cyberapi_core::EnvironmentId>> {
        self.environment_override.as_ref().map(Option::as_ref)
    }

    /// F7b: overrides the environment this tab sends in while in a window of
    /// its own, or returns to following the workspace (`None`).
    pub fn set_environment_override(
        &mut self,
        environment: Option<Option<cyberapi_core::EnvironmentId>>,
        cx: &mut Context<Self>,
    ) {
        if self.environment_override != environment {
            self.environment_override = environment;
            cx.notify();
        }
    }

    /// F7b: the named environment this tab effectively sends in.
    pub fn effective_environment<'a>(
        &self,
        workspace: &'a WorkspaceState,
    ) -> Option<&'a cyberapi_core::model::Environment> {
        match &self.environment_override {
            Some(None) => None,
            Some(Some(id)) => workspace
                .named_environments()
                .iter()
                .find(|environment| &environment.id == id)
                .or_else(|| workspace.current_environment()),
            None => workspace.current_environment(),
        }
    }

    /// The schema of the GraphQL endpoint the request goes to, as this API
    /// or another sent there asked for it.
    pub fn schema(&self, cx: &App) -> Option<Arc<Schema>> {
        self.workspace.upgrade()?.read(cx).schema(&self.request.uri)
    }

    pub fn asking_schema(&self) -> bool {
        self.asking_schema.is_some()
    }

    /// Asks the endpoint for its schema with the introspection query, sent
    /// as the request would be; the project keeps the answer for every API
    /// sent there. Nothing goes into the history.
    pub fn ask_schema(&mut self, cx: &mut Context<Self>) {
        if self.asking_schema.is_some() {
            return;
        }
        let uri = self.request.uri.clone();
        let call = cyberapi_service::introspect(
            self.sender(cx),
            self.collection.clone(),
            self.request.clone(),
            self.typed(cx),
        );
        self.asking_schema = Some(cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(call).await;
            let _ = this.update(cx, |this, cx| {
                this.asking_schema = None;
                match result {
                    Ok(schema) => {
                        let schema = Arc::new(schema);
                        let _ = this
                            .workspace
                            .update(cx, |workspace, cx| workspace.keep_schema(&uri, schema, cx));
                    }
                    Err(why) => cx.emit(ApiEvent::NoSchema(why)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Stores a locally loaded GraphQL SDL [`Schema`] for the current URI so
    /// autocomplete and the schema browser work immediately.
    pub fn set_schema(&mut self, schema: Arc<Schema>, cx: &mut Context<Self>) {
        let uri = self.request.uri.clone();
        if let Some(workspace) = self.workspace.upgrade() {
            workspace.update(cx, |workspace, cx| workspace.keep_schema(&uri, schema, cx));
        }
        cx.notify();
    }

    /// The gRPC definitions the call's method is chosen from: the ones the
    /// project keeps for its address — loaded by this API or another sent
    /// there — or else the ones its body keeps.
    pub fn grpc_definitions(&self, cx: &App) -> Option<Arc<GrpcDefinitions>> {
        let known = self
            .workspace
            .upgrade()
            .and_then(|workspace| workspace.read(cx).grpc_definitions(&self.request.uri));
        known.or_else(|| self.own_grpc_definitions())
    }

    /// A gRPC call's body, read once for each body it has.
    pub fn grpc_body(&self) -> Rc<GrpcBody> {
        let mut memo = self.grpc_body.borrow_mut();
        if let Some((read_from, body)) = memo.as_ref()
            && *read_from == self.request.body
        {
            return body.clone();
        }
        let body = Rc::new(GrpcBody::read(&self.request.body));
        *memo = Some((self.request.body.clone(), body.clone()));
        body
    }

    fn own_grpc_definitions(&self) -> Option<Arc<GrpcDefinitions>> {
        let body = self.grpc_body();
        let mut memo = self.own_grpc.borrow_mut();
        if let Some((descriptors, read)) = memo.as_ref()
            && *descriptors == body.descriptors
        {
            return read.clone();
        }
        let read = body.definitions().and_then(Result::ok).map(|definitions| {
            Arc::new(GrpcDefinitions {
                definitions,
                source: body.source.clone(),
            })
        });
        *memo = Some((body.descriptors.clone(), read.clone()));
        read
    }

    pub fn loading_grpc(&self) -> bool {
        self.loading_grpc.is_some()
    }

    /// Asks the server's reflection for its definitions, with the request's
    /// address and metadata.
    pub fn load_grpc_reflection(&mut self, cx: &mut Context<Self>) {
        let call = cyberapi_service::reflect(
            self.sender(cx),
            self.collection.clone(),
            self.request.clone(),
            self.typed(cx),
        );
        self.load_grpc(call, FROM_REFLECTION.to_string(), cx);
    }

    /// Compiles `.proto` files for the definitions (the desktop).
    pub fn import_protos(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let names: Vec<String> = paths
            .iter()
            .filter_map(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        let compiling = async move { this_build::compile_protos(&paths) };
        self.load_grpc(compiling, names.join(", "), cx);
    }

    fn load_grpc(
        &mut self,
        loading: impl Future<Output = Result<Definitions, String>> + Send + 'static,
        source: String,
        cx: &mut Context<Self>,
    ) {
        if self.loading_grpc.is_some() {
            return;
        }
        let uri = self.request.uri.clone();
        self.loading_grpc = Some(cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(loading).await;
            let _ = this.update(cx, |this, cx| this.grpc_loaded(result, &uri, source, cx));
        }));
        cx.notify();
    }

    fn grpc_loaded(&mut self, result: Result<Definitions, String>, uri: &str, source: String, cx: &mut Context<Self>) {
        self.loading_grpc = None;
        match result {
            Ok(definitions) => {
                let known = Arc::new(GrpcDefinitions { definitions, source });
                let _ = self.workspace.update(cx, |workspace, cx| {
                    workspace.keep_grpc_definitions(uri, known.clone(), cx)
                });
                let methods = known.definitions.methods();
                // A call with no method yet takes the first unary one, else
                // the first it can make.
                let example = if GrpcBody::read(&self.request.body).service.is_empty() {
                    methods
                        .iter()
                        .find(|method| !method.client_streaming && !method.server_streaming)
                        .or_else(|| methods.iter().find(|method| !method.client_streaming))
                        .and_then(|method| self.choose_grpc_method_in(&known, &method.service, &method.method, cx))
                } else {
                    None
                };
                cx.emit(ApiEvent::GrpcDefinitions {
                    methods: methods.len(),
                    example,
                });
            }
            Err(why) => cx.emit(ApiEvent::NoGrpcDefinitions(why)),
        }
        cx.notify();
    }

    /// Chooses the method the call makes, keeping the definitions its
    /// service needs. Answers the example of its message, for the view to
    /// put in a message not written yet.
    pub fn choose_grpc_method(&mut self, service: &str, method: &str, cx: &mut Context<Self>) -> Option<String> {
        let known = self.grpc_definitions(cx)?;
        self.choose_grpc_method_in(&known, service, method, cx)
    }

    fn choose_grpc_method_in(
        &mut self,
        known: &GrpcDefinitions,
        service: &str,
        method: &str,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let mut body = GrpcBody::read(&self.request.body);
        body.descriptors = known.definitions.kept_for(service)?;
        body.service = service.to_string();
        body.method = method.to_string();
        body.source = known.source.clone();
        self.request.body = body.to_body();
        self.save_now(cx);
        known.definitions.example(service, method)
    }

    /// The example message of the method the call makes.
    pub fn grpc_example(&self, cx: &App) -> Option<String> {
        let body = GrpcBody::read(&self.request.body);
        self.grpc_definitions(cx)?
            .definitions
            .example(&body.service, &body.method)
    }

    /// F7.8 / #69: the request as the editor holds it, as code.
    pub fn copy_code(&mut self, target: CodeTarget, cx: &mut Context<Self>) {
        let call = cyberapi_service::code(
            self.sender(cx),
            self.collection.clone(),
            self.request.clone(),
            self.typed(cx),
            target,
        );
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(call).await;
            let _ = this.update(cx, |_, cx| match result {
                Ok(code) => cx.emit(ApiEvent::Code(target, code)),
                Err(failure) => cx.emit(not_sent(failure)),
            });
        })
        .detach();
    }
}

/// F4.10: rows with neither a key nor a value are not kept.
fn kept(list: Vec<KvParam>) -> Vec<KvParam> {
    list.into_iter()
        .filter(|kv| !kv.key.trim().is_empty() || !kv.value.trim().is_empty())
        .collect()
}
