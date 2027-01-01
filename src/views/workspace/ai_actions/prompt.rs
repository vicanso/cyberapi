//! H3: Contextual prompt construction (with secret redaction) and assertion
//! description helpers for [`super::AiActionDialog`].

use crate::states::{ApiState, WorkspaceState};
use cyberapi_core::ai_actions::{
    AiScriptTarget, AssertPromptInput, ExplainErrorInput, PreparedAiPrompt, SampleBodyInput, ScriptPromptInput,
    build_assertions_prompt, build_explain_error_prompt, build_sample_body_prompt, build_script_prompt,
};
use cyberapi_core::assertions::Assertion;
use cyberapi_core::mcp::{masked, masked_params, masked_request_body};
use cyberapi_core::response::HttpResponse;
use cyberapi_service::PreScriptFailure;
use gpui_kit::component::input::EditorState;
use gpui_kit::{App, Entity};
use rust_i18n::t;
use serde_json::Value;
use std::sync::Arc;

pub(super) struct CandidateAssertion {
    pub(super) assertion: Assertion,
    pub(super) checked: bool,
    pub(super) passed: Option<bool>,
}

pub(super) enum ActionKind {
    Assertions {
        api: Entity<ApiState>,
        response: Arc<HttpResponse>,
        body_json: Option<Value>,
        candidates: Vec<CandidateAssertion>,
    },
    Script {
        api: Option<Entity<ApiState>>,
        target: AiScriptTarget,
        current_script: String,
        shared_signatures: Vec<String>,
        on_apply: super::ApplyTextCallback,
        result_editor: Entity<EditorState>,
    },
    Explain {
        api: Entity<ApiState>,
        response: Option<Arc<HttpResponse>>,
        pre_failure: Option<PreScriptFailure>,
    },
    SampleBody {
        api: Entity<ApiState>,
        schema: Option<String>,
        current_body: String,
        on_apply: super::ApplyTextCallback,
        result_editor: Entity<EditorState>,
    },
}

pub(super) fn build_prepared_prompt(
    kind: &ActionKind,
    workspace: &Entity<WorkspaceState>,
    instruction: &str,
    cx: &App,
) -> PreparedAiPrompt {
    let secrets = workspace.read(cx).secrets();
    let locale = rust_i18n::locale().to_string();
    match kind {
        ActionKind::Assertions { api, response, .. } => {
            let req = api.read(cx).request();
            build_assertions_prompt(&AssertPromptInput {
                method: req.method.as_str(),
                url: &req.uri,
                response,
                instruction,
                secrets: &secrets,
                locale: &locale,
            })
        }
        ActionKind::Script {
            api,
            target,
            current_script,
            shared_signatures,
            ..
        } => {
            let (api_name, method, uri, masked_headers) = match api {
                Some(api_ent) => {
                    let req = api_ent.read(cx).request();
                    let name = workspace.read(cx).api_display_name(api_ent.read(cx).api());
                    (
                        Some(name),
                        Some(req.method.as_str().to_string()),
                        Some(req.uri.clone()),
                        masked_params(&req.headers),
                    )
                }
                None => (None, None, None, Vec::new()),
            };
            build_script_prompt(&ScriptPromptInput {
                target: *target,
                current_script,
                api_name: api_name.as_deref(),
                method: method.as_deref(),
                uri: uri.as_deref(),
                request_headers: &masked_headers,
                shared_signatures,
                instruction,
                secrets: &secrets,
                locale: &locale,
            })
        }
        ActionKind::Explain {
            api,
            response,
            pre_failure,
        } => {
            let req = api.read(cx).request();
            let headers: Vec<(String, String)> = req
                .headers
                .iter()
                .filter(|h| h.enabled && !h.key.trim().is_empty())
                .map(|h| (h.key.clone(), masked(&h.key, &h.value)))
                .collect();
            let req_body = masked_request_body(req.method, req.content_type, &req.body);
            build_explain_error_prompt(&ExplainErrorInput {
                method: req.method.as_str(),
                url: &req.uri,
                request_headers: &headers,
                request_body: (!req_body.trim().is_empty()).then_some(req_body.as_str()),
                script_error: pre_failure.as_ref().map(|f| &f.error),
                response: response.as_deref(),
                instruction,
                secrets: &secrets,
                locale: &locale,
            })
        }
        ActionKind::SampleBody {
            api,
            schema,
            current_body,
            ..
        } => {
            let req = api.read(cx).request();
            let shared_schemas = &workspace.read(cx).project_settings().schemas;
            let api_name = workspace.read(cx).api_display_name(api.read(cx).api());
            let query = masked_params(&req.query);
            let masked_body = masked_request_body(req.method, req.content_type, current_body);
            build_sample_body_prompt(&SampleBodyInput {
                api_name: &api_name,
                method: req.method.as_str(),
                uri: &req.uri,
                description: &req.description,
                query: &query,
                request_schema: schema.as_deref(),
                shared_schemas,
                current_body: &masked_body,
                instruction,
                secrets: &secrets,
                locale: &locale,
            })
        }
    }
}

pub(super) fn instruction_placeholder(kind: &ActionKind) -> String {
    match kind {
        ActionKind::Assertions { .. } => t!("ai.instruction_assertions_ph"),
        ActionKind::Script { .. } => t!("ai.instruction_script_ph"),
        ActionKind::Explain { .. } => t!("ai.instruction_explain_ph"),
        ActionKind::SampleBody { .. } => t!("ai.instruction_body_ph"),
    }
    .to_string()
}

pub(super) fn describe_assertion(assertion: &Assertion) -> String {
    let subj = crate::views::workspace::assertions_editor::subject_label(assertion.subject);
    let op = crate::views::workspace::assertions_editor::op_label(assertion.op);
    let target = assertion.target.trim();
    let expected = assertion.expected.trim();
    match (target.is_empty(), expected.is_empty()) {
        (true, true) => format!("{subj} {op}"),
        (true, false) => format!("{subj} {op} {expected}"),
        (false, true) => format!("{subj} ({target}) {op}"),
        (false, false) => format!("{subj} ({target}) {op} {expected}"),
    }
}
