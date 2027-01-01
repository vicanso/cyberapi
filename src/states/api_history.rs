//! Response history loading, summary parking/unparking, JSON prewarming,
//! assertions/extractions evaluation, GraphQL response error parsing, and body
//! file export/reveal operations for [`ApiState`].

use super::api::{ApiEvent, ApiState};
use super::api_stream::not_sent;
use super::{Load, run_store};
use crate::this_build;
use cyberapi_core::assertions::{self, Assertion, Extraction, Outcomes, Problem, Subject};
use cyberapi_core::model::ContentType;
use cyberapi_core::response::{HISTORY_BODY_LIMIT, HttpResponse};
use cyberapi_core::script::{ScriptLogEntry, ScriptTestResult};
use cyberapi_service::{SendFailure, SendOutcome};
use cyberapi_store::{StoreError, StoreFuture};
use gpui_kit::{AppContext as _, Context};
use std::rc::Rc;
use std::sync::Arc;

/// PERF-3b: response bodies larger than this are parsed as JSON on a
/// background thread before assertions, extractions or GraphQL errors
/// inspect them.
const ASYNC_JSON_BYTES: usize = 256 * 1024;

/// What a GraphQL answer's `errors` say, and where in the query.
#[derive(Default)]
pub struct GraphQlErrors {
    pub messages: Vec<String>,
    pub places: Vec<cyberapi_core::graphql::ErrorPlace>,
}

/// A1: outcomes, with the response, assertions, and shared schema fingerprint they came of.
pub(super) type Checks = (String, Vec<Assertion>, String, Rc<Outcomes>);

impl ApiState {
    pub fn responses(&self) -> &[Arc<HttpResponse>] {
        &self.responses
    }

    pub fn history(&self) -> &Load {
        &self.history
    }

    /// F7.12: the newest response, or the one chosen from the history.
    pub fn shown_response(&self) -> Option<&Arc<HttpResponse>> {
        match &self.shown {
            Some(id) => self.responses.iter().find(|response| &response.id == id),
            None => self.responses.first(),
        }
    }

    /// The history read again: answers the page kept until a sync are in
    /// it now (#52), or a run sent the API (A3).
    pub fn reload_history(&mut self, cx: &mut Context<Self>) {
        self.load_history(cx);
    }

    /// PERF-9: the history as a list shows it, and its newest, the one
    /// shown, whole: an API opened read every response with its body.
    pub(super) fn load_history(&mut self, cx: &mut Context<Self>) {
        let (storage, collection, api) = (self.sender.storage.clone(), self.collection.clone(), self.api.clone());
        let call: StoreFuture<(Vec<HttpResponse>, bool)> = Box::pin(async move {
            let history = storage.history();
            let mut responses = history.summaries(collection.clone(), api.clone()).await?;
            let mut newest_whole = false;
            if let Some(newest) = responses.first_mut() {
                match history.get(collection, api, newest.id.clone()).await {
                    Ok(whole) => {
                        *newest = whole;
                        newest_whole = true;
                    }
                    // Gone meanwhile: it is read again as it is chosen.
                    Err(StoreError::NotFound { .. }) => {}
                    Err(error) => return Err(error),
                }
            }
            Ok((responses, newest_whole))
        });
        run_store(cx, call, |this, result, cx| {
            match result {
                Ok((responses, newest_whole)) => {
                    let skip = usize::from(newest_whole);
                    this.partial = responses
                        .iter()
                        .skip(skip)
                        .map(|response| response.id.clone())
                        .collect();
                    this.responses = responses.into_iter().map(Arc::new).collect();
                    this.history = Load::Loaded;
                    if let Some(id) = this.wanted.take() {
                        this.choose_response(&id, cx);
                    }
                    // One chosen that is gone (kept again under a new id)
                    // gives way to the newest.
                    if this
                        .shown
                        .as_ref()
                        .is_some_and(|id| !this.responses.iter().any(|response| &response.id == id))
                    {
                        this.shown = None;
                    }
                    this.prewarm_shown_json(cx);
                }
                Err(error) => {
                    this.history = Load::Failed(error.clone());
                    cx.emit(ApiEvent::Failed(error));
                }
            }
            cx.notify();
        });
    }

    /// A1: what the API's answers are checked against.
    pub fn set_assertions(&mut self, assertions: Vec<Assertion>, cx: &mut Context<Self>) {
        if self.request.assertions != assertions {
            self.request.assertions = assertions;
            self.prewarm_shown_json(cx);
            self.save_later(cx);
        }
    }

    /// A8: appends `assertion` from the response JSON tree if an identical
    /// row is not already present.
    pub fn add_assertion(&mut self, assertion: Assertion, cx: &mut Context<Self>) {
        if !self.request.assertions.contains(&assertion) {
            self.request.assertions.push(assertion);
            *self.checks.borrow_mut() = None;
            self.prewarm_shown_json(cx);
            self.save_later(cx);
        }
    }

    /// H3: appends multiple generated assertions in order, skipping duplicates.
    pub fn add_assertions(&mut self, assertions: Vec<Assertion>, cx: &mut Context<Self>) {
        let mut added = false;
        for assertion in assertions {
            if !self.request.assertions.contains(&assertion) {
                self.request.assertions.push(assertion);
                added = true;
            }
        }
        if added {
            *self.checks.borrow_mut() = None;
            self.prewarm_shown_json(cx);
            self.save_later(cx);
        }
    }

    /// A8: appends `extraction` from the response JSON tree if the same
    /// target is not already extracted.
    pub fn add_extraction(&mut self, extraction: Extraction, cx: &mut Context<Self>) {
        let exists = self
            .request
            .extractions
            .iter()
            .any(|each| each.subject == extraction.subject && each.target == extraction.target);
        if !exists {
            self.request.extractions.push(extraction);
            self.prewarm_shown_json(cx);
            self.sync_extractions_to_workspace(cx);
            self.save_later(cx);
        }
    }

    /// A1: how the shown response holds up to the API's assertions as they
    /// are now. `None` with no response, while one streams in, or with no
    /// assertion on.
    pub fn checks(&self, cx: &gpui_kit::App) -> Option<Rc<Outcomes>> {
        if self.live.is_some() {
            return None;
        }
        let response = self.shown_response()?;
        let assertions = &self.request.assertions;
        if !assertions.iter().any(|assertion| assertion.enabled) {
            return None;
        }
        let schemas = self
            .workspace
            .upgrade()
            .map(|ws| ws.read(cx).project_settings().schemas.clone())
            .unwrap_or_default();
        let schema_fp = cyberapi_core::schemas::shared_fingerprint(&schemas);
        if let Some((id, of, fp, outcomes)) = &*self.checks.borrow()
            && id == &response.id
            && of == assertions
            && *fp == schema_fp
        {
            return Some(outcomes.clone());
        }
        let json = if assertions::reads_json(assertions) {
            if self.parsing_json.as_ref().is_some_and(|(id, _)| id == &response.id) {
                return None;
            }
            self.json_of(response)
        } else {
            None
        };
        let outcomes = Rc::new(assertions::check_all_with_schemas(
            assertions,
            response,
            json.as_deref(),
            &self.request.examples,
            &schemas,
        ));
        *self.checks.borrow_mut() = Some((response.id.clone(), assertions.clone(), schema_fp, outcomes.clone()));
        Some(outcomes)
    }

    /// F11: the API's response JSON Schema assertion (`Subject::Schema`), and
    /// whether it came from an OpenAPI import.
    pub fn response_schema(&self) -> Option<(&str, bool)> {
        self.request
            .assertions
            .iter()
            .filter(|assertion| assertion.subject == Subject::Schema)
            .max_by_key(|assertion| assertion.enabled)
            .map(|assertion| (assertion.expected.as_str(), assertion.imported))
    }

    /// F11: sets or clears the API's response JSON Schema assertion from Docs.
    /// Once edited by the reader, it is marked as their own (`imported = false`).
    pub fn set_response_schema(&mut self, schema: Option<String>, cx: &mut Context<Self>) {
        let schema = schema.filter(|text| !text.trim().is_empty());
        match schema {
            Some(text) => {
                let found = self
                    .request
                    .assertions
                    .iter_mut()
                    .filter(|assertion| assertion.subject == Subject::Schema)
                    .max_by_key(|assertion| assertion.enabled);
                match found {
                    Some(existing) => {
                        if existing.expected == text {
                            return;
                        }
                        existing.expected = text;
                        existing.imported = false;
                    }
                    None => {
                        self.request.assertions.push(Assertion {
                            enabled: true,
                            subject: Subject::Schema,
                            target: String::new(),
                            op: cyberapi_core::assertions::Op::Conforms,
                            expected: text,
                            imported: false,
                        });
                    }
                }
            }
            None => {
                let before = self.request.assertions.len();
                self.request
                    .assertions
                    .retain(|assertion| assertion.subject != Subject::Schema);
                if self.request.assertions.len() == before {
                    return;
                }
            }
        }
        *self.checks.borrow_mut() = None;
        self.save_later(cx);
    }

    /// A5: script test outcomes recorded for the currently shown response.
    pub fn script_tests(&self) -> &[ScriptTestResult] {
        self.shown_response()
            .map_or(&[], |response| response.script_tests.as_slice())
    }

    /// A5: combined pass/total count across declarative assertions and `pm.test` checks.
    pub fn combined_test_tally(&self, cx: &gpui_kit::App) -> (usize, usize) {
        let (mut passed, mut total) = self
            .checks(cx)
            .map(|outcomes| assertions::tally(&outcomes))
            .unwrap_or((0, 0));
        let script_tests = self.script_tests();
        passed += script_tests.iter().filter(|test| test.passed).count();
        total += script_tests.len();
        (passed, total)
    }

    /// A5: console log entries visible for the current pre-script error or shown response.
    pub fn console_logs(&self) -> &[ScriptLogEntry] {
        if let Some(failure) = &self.pre_script_failure {
            return &failure.logs;
        }
        let Some(response) = self.shown_response() else {
            return &[];
        };
        if self.hidden_logs_for.as_deref() == Some(response.id.as_str()) {
            return &[];
        }
        &response.script_logs
    }

    /// A5: clears console entries currently displayed in the Console tab.
    pub fn clear_console_logs(&mut self, cx: &mut Context<Self>) {
        if let Some(failure) = self.pre_script_failure.as_mut() {
            failure.logs.clear();
            cx.notify();
            return;
        }
        if let Some(response) = self.shown_response() {
            self.hidden_logs_for = Some(response.id.clone());
            cx.notify();
        }
    }

    /// A2 / M2: the API's extractions, as the editor has them.
    pub fn set_extractions(&mut self, extractions: Vec<Extraction>, cx: &mut Context<Self>) {
        if self.request.extractions != extractions {
            self.request.extractions = extractions;
            self.prewarm_shown_json(cx);
            self.sync_extractions_to_workspace(cx);
            self.save_later(cx);
        }
    }

    /// M2: recomputes session extracted values for this API from its newest
    /// full response (or clears them when extractions were removed/disabled).
    fn sync_extractions_to_workspace(&self, cx: &mut Context<Self>) {
        let extracted = self
            .responses
            .first()
            .filter(|newest| !self.partial.contains(&newest.id))
            .map(|newest| assertions::extract_all(&self.request.extractions, newest))
            .unwrap_or_default();
        let api = self.api.clone();
        let workspace = self.workspace.clone();
        // Deferred so callers inside an outer `workspace.update` do not panic
        // on GPUI entity re-entrancy.
        cx.defer(move |cx| {
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.replace_api_extractions(&api, extracted, cx)
            });
        });
    }

    /// A2: what `extraction` would take from the shown response, for the
    /// editor to show; `None` with no response, or while one streams in.
    pub fn taken(&self, extraction: &Extraction) -> Option<Result<Option<String>, Problem>> {
        if self.live.is_some() {
            return None;
        }
        let response = self.shown_response()?;
        let json = if extraction.subject == Subject::Json {
            if self.parsing_json.as_ref().is_some_and(|(id, _)| id == &response.id) {
                return None;
            }
            self.json_of(response)
        } else {
            None
        };
        Some(assertions::extract(extraction, response, json.as_deref()))
    }

    /// `response`'s GraphQL errors, read once: from the JSON the assertions
    /// read too.
    pub fn graphql_errors(&self, response: &HttpResponse) -> Rc<GraphQlErrors> {
        if let Some((id, errors)) = &*self.graphql_errors.borrow()
            && id == &response.id
        {
            return errors.clone();
        }
        if self.parsing_json.as_ref().is_some_and(|(id, _)| id == &response.id) {
            return Rc::default();
        }
        let errors = Rc::new(
            self.json_of(response)
                .map(|json| GraphQlErrors {
                    messages: cyberapi_core::graphql::errors_in(&json),
                    places: cyberapi_core::graphql::error_places_in(&json),
                })
                .unwrap_or_default(),
        );
        *self.graphql_errors.borrow_mut() = Some((response.id.clone(), errors.clone()));
        errors
    }

    fn json_of(&self, response: &HttpResponse) -> Option<Arc<serde_json::Value>> {
        if let Some((id, json)) = &*self.checked_json.borrow()
            && id == &response.id
        {
            return json.clone();
        }
        let json = response.body_json().map(Arc::new);
        *self.checked_json.borrow_mut() = Some((response.id.clone(), json.clone()));
        json
    }

    /// PERF-3b: parses a large shown response body as JSON on a background
    /// thread when assertions, extractions or GraphQL errors will read it, so
    /// the first render after a large response arrives does not stall.
    pub(super) fn prewarm_shown_json(&mut self, cx: &mut Context<Self>) {
        let Some(response) = self.shown_response().cloned() else {
            return;
        };
        if response.body.len() <= ASYNC_JSON_BYTES {
            return;
        }
        let needs_json = assertions::reads_json(&self.request.assertions)
            || self
                .request
                .extractions
                .iter()
                .any(|extraction| extraction.enabled && extraction.subject == Subject::Json)
            || self.request.content_type == ContentType::GraphQl;
        if !needs_json {
            return;
        }
        if self
            .checked_json
            .borrow()
            .as_ref()
            .is_some_and(|(id, _)| id == &response.id)
            || self.parsing_json.as_ref().is_some_and(|(id, _)| id == &response.id)
        {
            return;
        }
        let id = response.id.clone();
        let parsing_id = id.clone();
        let work = cx.background_spawn(async move { response.body_json().map(Arc::new) });
        let task = cx.spawn(async move |this, cx| {
            let json = work.await;
            let _ = this.update(cx, |this, cx| {
                if this.parsing_json.as_ref().is_some_and(|(current, _)| current == &id) {
                    this.parsing_json = None;
                }
                *this.checked_json.borrow_mut() = Some((id.clone(), json));
                *this.checks.borrow_mut() = None;
                *this.graphql_errors.borrow_mut() = None;
                cx.notify();
            });
        });
        self.parsing_json = Some((parsing_id, task));
    }

    /// Returns cached parsed JSON `Arc<Value>` for `response_id`, if ready.
    pub fn cached_response_json(&self, response_id: &str) -> Option<Arc<serde_json::Value>> {
        self.checked_json
            .borrow()
            .as_ref()
            .filter(|(id, _)| id == response_id)
            .and_then(|(_, json)| json.clone())
    }

    /// Stores a parsed JSON `Arc<Value>` for `response_id` so the panel,
    /// tree view, and assertion evaluator share one parsed document.
    pub fn store_parsed_json(&self, response_id: String, json: Option<Arc<serde_json::Value>>) {
        let already = self
            .checked_json
            .borrow()
            .as_ref()
            .is_some_and(|(id, _)| id == &response_id);
        if !already {
            *self.checked_json.borrow_mut() = Some((response_id, json));
        }
    }

    /// Drops heavy response bodies and parsed caches when this tab moves into
    /// the background, retaining summaries and unpersisted live responses.
    pub fn park(&mut self) {
        if self.sending.is_some() || self.live.is_some() || self.socket.is_some() || self.call.is_some() {
            return;
        }
        *self.checked_json.borrow_mut() = None;
        self.parsing_json = None;
        *self.graphql_errors.borrow_mut() = None;
        *self.own_grpc.borrow_mut() = None;
        *self.grpc_body.borrow_mut() = None;
        for response in &mut self.responses {
            if !self.partial.contains(&response.id) && response.kept() {
                self.partial.insert(response.id.clone());
                *response = Arc::new(response.summary_ref());
            }
        }
    }

    /// Restores the currently shown response body if it was parked while
    /// this tab sat in the background, preserving editor request edits.
    pub fn unpark(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.shown_response().map(|response| response.id.clone()) else {
            return;
        };
        if !self.partial.contains(&id) || self.reading.is_some() {
            return;
        }
        self.reading = Some(id.clone());
        let call = self.whole_response(&id);
        run_store(cx, call, |this, result, cx| {
            let Some(reading_id) = this.reading.take() else {
                return;
            };
            if let Ok(whole) = result
                && whole.id == reading_id
            {
                if let Some(slot) = this.responses.iter_mut().find(|r| r.id == reading_id) {
                    *slot = Arc::new(whole);
                }
                this.partial.remove(&reading_id);
                this.prewarm_shown_json(cx);
                cx.notify();
            }
        });
    }

    pub(super) fn answered_outcome(&mut self, result: Result<SendOutcome, SendFailure>, cx: &mut Context<Self>) {
        self.sending = None;
        self.live = None;
        self.socket = None;
        self.call = None;
        match result {
            Ok(outcome) => {
                self.pre_script_failure = None;
                self.hidden_logs_for = None;
                let response = outcome.response;
                if response.error.is_none()
                    && (!response.body.is_empty() || response.body_file.is_some())
                    && response.attachment_name().is_some()
                {
                    self.save_response_body(&response, cx);
                }
                let api = self.api.clone();
                self.store_response(response);
                let _ = self.workspace.update(cx, |workspace, cx| {
                    workspace.forget_answer(&api);
                    workspace.apply_runtime_outcome(
                        &api,
                        outcome.extracted,
                        outcome.runtime,
                        outcome.runtime_changed,
                        cx,
                    );
                });
            }
            Err(SendFailure::PreScript { failure }) => {
                self.pre_script_failure = Some(*failure);
                self.hidden_logs_for = None;
            }
            Err(failure) => cx.emit(not_sent(failure)),
        }
        cx.notify();
    }

    fn store_response(&mut self, response: HttpResponse) {
        self.responses.insert(0, Arc::new(response));
        self.responses.truncate(self.sender.sending.history_size());
        if let Some(before) = self.responses.get_mut(1) {
            if before.kept() {
                self.partial.insert(before.id.clone());
                *before = Arc::new(HttpResponse::clone(before).summary());
            } else if before.body.len() > HISTORY_BODY_LIMIT || before.body_file.is_some() {
                *before = Arc::new(before.for_history());
            }
        }
        self.shown = None;
    }

    pub(super) fn answered(&mut self, result: Result<HttpResponse, SendFailure>, cx: &mut Context<Self>) {
        self.sending = None;
        self.live = None;
        self.socket = None;
        self.call = None;
        match result {
            Ok(response) => {
                self.pre_script_failure = None;
                self.hidden_logs_for = None;
                // F7.5: an answer that names its file is saved as it
                // arrives — never when chosen from the history.
                if response.error.is_none()
                    && (!response.body.is_empty() || response.body_file.is_some())
                    && response.attachment_name().is_some()
                {
                    self.save_response_body(&response, cx);
                }
                let api = self.api.clone();
                let extracted = if self.request.extractions.is_empty() {
                    Vec::new()
                } else {
                    assertions::extract_all(&self.request.extractions, &response)
                };
                self.store_response(response);
                self.prewarm_shown_json(cx);
                let _ = self.workspace.update(cx, |workspace, cx| {
                    workspace.forget_answer(&api);
                    if !extracted.is_empty() {
                        workspace.record_extractions(&api, extracted, cx);
                    }
                });
            }
            Err(SendFailure::PreScript { failure }) => {
                self.pre_script_failure = Some(*failure);
                self.hidden_logs_for = None;
            }
            Err(failure) => cx.emit(not_sent(failure)),
        }
        cx.notify();
    }

    /// The shown response's body, whole, in the downloads folder.
    pub fn save_body(&mut self, cx: &mut Context<Self>) {
        if let Some(response) = self.shown_response().cloned() {
            self.save_response_body(&response, cx);
        }
    }

    fn save_response_body(&self, response: &HttpResponse, cx: &mut Context<Self>) {
        let name = response.file_name();
        let saving = if let Some(source) = response.body_file.clone() {
            cx.background_spawn(async move { this_build::copy_file_to_downloads(&source, &name) })
        } else {
            let body = response.body.clone();
            cx.background_spawn(async move { this_build::save_to_downloads(&name, &body) })
        };
        self.emit_save(saving, cx);
    }

    /// F7.4: the shown body opened outside the app.
    pub fn view_body(&mut self, cx: &mut Context<Self>) {
        let Some(response) = self.shown_response() else {
            return;
        };
        let outcome = if let Some(path) = response.body_file.as_deref() {
            this_build::open_spilled_file(path, cx)
        } else {
            this_build::view_outside(&response.file_name(), &response.media_type(), &response.body, cx)
        };
        if let Err(message) = outcome {
            cx.emit(ApiEvent::NotSaved(message));
        }
    }

    /// Reveals a streamed-to-disk response body file in the system file manager.
    pub fn reveal_body(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.shown_response().and_then(|response| response.body_file.as_deref()) else {
            return;
        };
        if let Err(message) = this_build::reveal_spilled_file(path, cx) {
            cx.emit(ApiEvent::NotSaved(message));
        }
    }

    fn emit_save(&self, saving: gpui_kit::Task<Result<String, String>>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let event = match saving.await {
                Ok(path) => ApiEvent::Saved(path),
                Err(message) => ApiEvent::NotSaved(message),
            };
            let _ = this.update(cx, |_, cx| cx.emit(event));
        })
        .detach();
    }

    /// D4: a response from the project's recent list, chosen as one from
    /// the API's history is — now, or once the history is read.
    pub fn show_response(&mut self, id: String, cx: &mut Context<Self>) {
        match self.history {
            Load::Loading => self.wanted = Some(id),
            _ if self.responses.iter().any(|response| response.id == id) => self.choose_response(&id, cx),
            // F1: an editor kept open since before the response was: its
            // history read again first.
            _ => {
                self.wanted = Some(id);
                self.load_history(cx);
            }
        }
    }

    /// D4: two responses of the history, by id, to compare.
    pub fn response(&self, id: &str) -> Option<Arc<HttpResponse>> {
        self.responses.iter().find(|response| response.id == id).cloned()
    }

    /// PERF-9: one of the history read whole — at once, when it is held
    /// so.
    pub fn whole_response(&self, id: &str) -> StoreFuture<HttpResponse> {
        if !self.partial.contains(id)
            && let Some(response) = self.response(id)
        {
            let response = HttpResponse::clone(&response);
            return Box::pin(async move { Ok(response) });
        }
        self.sender
            .storage
            .history()
            .get(self.collection.clone(), self.api.clone(), id.to_string())
    }

    /// PERF-9: reads `id` whole, then chooses it; what is shown stays till
    /// then. Of the rest, only the newest stays whole.
    fn read_whole(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.reading.as_deref() == Some(id) {
            return;
        }
        self.reading = Some(id.to_string());
        let call = self.whole_response(id);
        run_store(cx, call, |this, result, cx| {
            let Some(id) = this.reading.take() else { return };
            match result {
                Ok(whole) if whole.id == id => {
                    for (at, response) in this.responses.iter_mut().enumerate() {
                        if response.id == id {
                            *response = Arc::new(whole.clone());
                        } else if at > 0 && !this.partial.contains(&response.id) && response.kept() {
                            *response = Arc::new(HttpResponse::clone(response).summary());
                            this.partial.insert(response.id.clone());
                        }
                    }
                    this.partial.remove(&id);
                    this.choose_response(&id, cx);
                }
                Ok(_) => {}
                Err(error) => cx.emit(ApiEvent::Failed(error)),
            }
            cx.notify();
        });
    }

    /// F7.10: views a response of the history without overwriting the
    /// active request in the editor.
    pub fn choose_response(&mut self, id: &str, cx: &mut Context<Self>) {
        // PERF-9: what is shown is held whole.
        if self.partial.contains(id) {
            return self.read_whole(id, cx);
        }
        let Some(response) = self.responses.iter().find(|response| response.id == id) else {
            return;
        };
        self.pre_script_failure = None;
        self.hidden_logs_for = None;
        self.shown = Some(response.id.clone());
        self.prewarm_shown_json(cx);
        cx.notify();
    }

    /// Whether the currently shown historical response carries a request
    /// different from the active request in the editor.
    pub fn can_restore_shown_request(&self) -> bool {
        self.shown_response().is_some_and(|shown| shown.request != self.request)
    }

    /// F7.10: explicitly puts the shown response's request back into the
    /// editor, flushing any pending edit first and saving the restored request
    /// only on the next edit.
    pub fn restore_shown_request(&mut self, cx: &mut Context<Self>) {
        let Some(restored) = self
            .shown_response()
            .filter(|shown| shown.request != self.request)
            .map(|shown| shown.request.clone())
        else {
            return;
        };
        // An edit still waiting is kept first.
        self.save_now(cx);
        self.request = restored;
        // F7.10: the restored request is saved by the next edit, and not
        // before — leaving the API or sending it writes nothing.
        self.saved = Some(self.request.clone());
        cx.emit(ApiEvent::RequestReplaced);
        cx.notify();
    }

    /// F7.11.
    pub fn clear_history(&mut self, cx: &mut Context<Self>) {
        let call = self
            .sender
            .storage
            .history()
            .clear(self.collection.clone(), self.api.clone());
        run_store(cx, call, |this, result, cx| {
            match result {
                Ok(()) => {
                    this.responses.clear();
                    this.partial.clear();
                    this.shown = None;
                    let api = this.api.clone();
                    let _ = this.workspace.update(cx, |workspace, cx| {
                        workspace.forget_answer(&api);
                        workspace.clear_api_extractions(&api, cx);
                    });
                }
                Err(error) => cx.emit(ApiEvent::Failed(error)),
            }
            cx.notify();
        });
    }
}
