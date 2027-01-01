//! H3: Pure domain helpers for built-in contextual AI actions
//! (prompt construction with secret masking and 32 KB response-body truncation,
//! OpenAI-compatible Chat Completions endpoint/payload handling, and output
//! parsing for assertions, scripts, JSON samples, and error explanations).

use crate::ai_stream::AiStreamSummary;
use crate::assertions::{Assertion, Op, Subject, TYPES};
use crate::mcp;
use crate::model::KvParam;
use crate::response::{BodyKind, HttpResponse};
use crate::script::{ScriptError, ScriptScope};
use crate::secrets::{self, SecretValues};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Maximum response body bytes included in outgoing AI prompts (H3).
pub const MAX_AI_RESPONSE_BODY_BYTES: usize = 32 * 1024;
/// Maximum request body / schema / script snippet bytes included in context.
pub const MAX_AI_CONTEXT_BYTES: usize = 16 * 1024;

/// A single OpenAI Chat Completions message.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

/// Request sent to `cyberapi-bridge`'s `POST /v1/ai/stream` forwarding route.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiChatRequest {
    pub messages: Vec<ChatMessage>,
}

/// Public availability returned by `GET/POST /v1/ai` (never includes secret keys).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ServerAiStatus {
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// Which kind of script is being written or refined.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiScriptTarget {
    PreRequest,
    PostResponse,
    SharedModule,
}

/// Prompt ready for user inspection and dispatch, recording whether a large
/// response body was truncated to [`MAX_AI_RESPONSE_BODY_BYTES`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreparedAiPrompt {
    pub messages: Vec<ChatMessage>,
    pub body_truncated_from: Option<usize>,
}

impl PreparedAiPrompt {
    /// Human-readable preview shown in the dialog before calling the model.
    pub fn preview_text(&self) -> String {
        self.messages
            .iter()
            .map(|msg| format!("[{}]\n{}", msg.role, msg.content))
            .collect::<Vec<_>>()
            .join("\n\n---\n\n")
    }
}

pub struct AssertPromptInput<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub response: &'a HttpResponse,
    pub instruction: &'a str,
    pub secrets: &'a SecretValues,
    pub locale: &'a str,
}

pub struct ScriptPromptInput<'a> {
    pub target: AiScriptTarget,
    pub current_script: &'a str,
    pub api_name: Option<&'a str>,
    pub method: Option<&'a str>,
    pub uri: Option<&'a str>,
    pub request_headers: &'a [KvParam],
    pub shared_signatures: &'a [String],
    pub instruction: &'a str,
    pub secrets: &'a SecretValues,
    pub locale: &'a str,
}

pub struct ExplainErrorInput<'a> {
    pub method: &'a str,
    pub url: &'a str,
    pub request_headers: &'a [(String, String)],
    pub request_body: Option<&'a str>,
    pub script_error: Option<&'a ScriptError>,
    pub response: Option<&'a HttpResponse>,
    pub instruction: &'a str,
    pub secrets: &'a SecretValues,
    pub locale: &'a str,
}

pub struct SampleBodyInput<'a> {
    pub api_name: &'a str,
    pub method: &'a str,
    pub uri: &'a str,
    pub description: &'a str,
    pub query: &'a [KvParam],
    pub request_schema: Option<&'a str>,
    pub shared_schemas: &'a std::collections::BTreeMap<String, crate::schemas::SharedSchema>,
    pub current_body: &'a str,
    pub instruction: &'a str,
    pub secrets: &'a SecretValues,
    pub locale: &'a str,
}

/// Normalizes an OpenAI-compatible base or full endpoint URL into the target
/// `.../chat/completions` URL. Returns `None` when not valid `http(s)://`.
pub fn chat_completions_url(endpoint: &str) -> Option<String> {
    let trimmed = endpoint.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    let parsed = url::Url::parse(trimmed).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
        return None;
    }
    let path = parsed.path().trim_end_matches('/');
    if path.ends_with("/chat/completions") {
        return Some(trimmed.to_string());
    }
    let last_segment = path.rsplit('/').next().unwrap_or_default();
    let has_version_or_provider_prefix = last_segment == "openai"
        || (last_segment.starts_with('v')
            && last_segment.len() >= 2
            && last_segment[1..].bytes().all(|b| b.is_ascii_digit()));
    if has_version_or_provider_prefix {
        Some(format!("{trimmed}/chat/completions"))
    } else {
        Some(format!("{trimmed}/v1/chat/completions"))
    }
}

/// Serializes an OpenAI Chat Completions streaming request body.
pub fn build_openai_stream_body(model: &str, messages: &[ChatMessage]) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "model": model.trim(),
        "messages": messages,
        "stream": true,
    }))
    .unwrap_or_default()
}

/// Parses a non-streaming OpenAI Chat Completions JSON reply if a gateway
/// answered `application/json` instead of SSE chunks.
pub fn parse_non_stream_completion(body: &[u8]) -> Option<AiStreamSummary> {
    let parsed: Value = serde_json::from_slice(body).ok()?;
    let choices = parsed.get("choices")?.as_array()?;
    let first = choices.first()?;
    let message = first.get("message")?;
    let content = message.get("content").and_then(Value::as_str).unwrap_or_default();
    let reasoning = message
        .get("reasoning_content")
        .or_else(|| message.get("reasoning"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    if content.is_empty() && reasoning.is_empty() {
        return None;
    }
    let mut summary = AiStreamSummary {
        detected: true,
        provider: Some("OpenAI"),
        model: parsed.get("model").and_then(Value::as_str).map(str::to_string),
        finish_reason: first.get("finish_reason").and_then(Value::as_str).map(str::to_string),
        content: content.to_string(),
        reasoning: reasoning.to_string(),
        chunks: 1,
        ..Default::default()
    };
    if let Some(usage) = parsed.get("usage").and_then(Value::as_object) {
        summary.usage.input_tokens = usage.get("prompt_tokens").and_then(Value::as_u64);
        summary.usage.output_tokens = usage.get("completion_tokens").and_then(Value::as_u64);
        summary.usage.total_tokens = usage.get("total_tokens").and_then(Value::as_u64);
    }
    Some(summary)
}

/// Extracts a concise error message from an OpenAI-compatible HTTP error reply.
pub fn parse_provider_error(status: u16, body: &[u8]) -> String {
    if let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(body)
        && let Some(msg) = obj
            .get("error")
            .and_then(Value::as_object)
            .and_then(|err| err.get("message"))
            .and_then(Value::as_str)
            .filter(|msg| !msg.trim().is_empty())
    {
        return format!("HTTP {status}: {}", msg.trim());
    }
    let raw = String::from_utf8_lossy(body);
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        format!("HTTP {status}")
    } else {
        let (excerpt, _) = truncate_utf8_bytes(trimmed, 512);
        format!("HTTP {status}: {excerpt}")
    }
}

/// Truncates `text` to at most `max_bytes` on a UTF-8 char boundary, returning
/// `Some(original_bytes)` when truncation occurred.
pub fn truncate_utf8_bytes(text: &str, max_bytes: usize) -> (&str, Option<usize>) {
    if text.len() <= max_bytes {
        return (text, None);
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (&text[..end], Some(text.len()))
}

fn mask_text(text: &str, secrets: &SecretValues) -> String {
    secrets::mask(text, secrets)
}

fn mask_bounded(text: &str, secrets: &SecretValues, max_bytes: usize) -> (String, Option<usize>) {
    let masked = mask_text(text, secrets);
    let (prefix, trunc) = truncate_utf8_bytes(&masked, max_bytes);
    (prefix.to_string(), trunc)
}

fn format_headers_for_ai(headers: &[(String, String)], secrets: &SecretValues) -> String {
    if headers.is_empty() {
        return "(none)".to_string();
    }
    headers
        .iter()
        .take(40)
        .map(|(name, value)| {
            let clean = mcp::masked(name, value);
            format!("{name}: {}", mask_text(&clean, secrets))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_kv_headers_for_ai(headers: &[KvParam], secrets: &SecretValues) -> String {
    let pairs: Vec<(String, String)> = headers
        .iter()
        .filter(|kv| kv.enabled && !kv.key.trim().is_empty())
        .map(|kv| (kv.key.clone(), kv.value.clone()))
        .collect();
    format_headers_for_ai(&pairs, secrets)
}

fn format_response_body_for_ai(response: &HttpResponse, secrets: &SecretValues) -> (String, Option<usize>) {
    if let Some(omitted) = response.body_omitted {
        return (
            format!("[response body omitted in history; original size {omitted} bytes]"),
            Some(omitted as usize),
        );
    }
    if response.body_file.is_some() {
        let size = response.decoded_len();
        return (
            format!("[response body streamed to disk; original size {size} bytes]"),
            Some(size as usize),
        );
    }
    if response.body.is_empty() {
        return ("(empty body)".to_string(), None);
    }
    if let Some(text) = response.body_text() {
        let masked = mask_text(&text, secrets);
        let original_len = response.body.len().max(masked.len());
        let (prefix, truncated_masked) = truncate_utf8_bytes(&masked, MAX_AI_RESPONSE_BODY_BYTES);
        if response.body.len() > MAX_AI_RESPONSE_BODY_BYTES || truncated_masked.is_some() {
            return (
                format!("{prefix}\n\n[truncated: sent first 32 KB of {original_len} bytes]"),
                Some(original_len),
            );
        }
        return (masked, None);
    }
    let kind = match response.body_kind() {
        BodyKind::Image => "image",
        BodyKind::Pdf => "pdf",
        _ => "binary",
    };
    (format!("[{kind} response body; {} bytes]", response.body_size), None)
}

fn locale_hint(locale: &str) -> &'static str {
    if locale.starts_with("zh") {
        "Simplified Chinese (简体中文)"
    } else {
        "English"
    }
}

/// Builds the masked prompt for generating declarative assertions from a response.
pub fn build_assertions_prompt(input: &AssertPromptInput<'_>) -> PreparedAiPrompt {
    let url = mask_text(input.url, input.secrets);
    let headers = format_headers_for_ai(&input.response.headers, input.secrets);
    let (body_preview, truncated_from) = format_response_body_for_ai(input.response, input.secrets);
    let status = input
        .response
        .status
        .map_or_else(|| "none".to_string(), |s| s.to_string());
    let extra = input.instruction.trim();
    let user_note = if extra.is_empty() {
        "Focus on status code and critical response structure/values."
    } else {
        extra
    };
    let system = concat!(
        "You generate declarative HTTP/API assertions for CyberAPI.\n",
        "Return ONLY a JSON array (3 to 8 items) with no commentary.\n",
        "Each element schema:\n",
        "{\"subject\":\"status|header|json|body|latency|size\",\"target\":\"...\",\"op\":\"equals|notEquals|contains|notContains|matches|exists|notExists|less|greater|isType\",\"expected\":\"...\"}\n",
        "Rules: header names go in target; JSONPath (starting with $.) goes in target for subject='json'; ",
        "for latency/size ops use less/greater with integer ms/bytes string; ",
        "for isType expected must be one of: string, number, boolean, null, array, object; ",
        "exists/notExists leave expected empty."
    );
    let user = format!(
        "Request: {} {url}\nStatus: {status}\nLatency: {} ms\nResponse headers:\n{headers}\n\nResponse body:\n{body_preview}\n\nUser preference: {}",
        input.method,
        input.response.latency.as_millis(),
        mask_text(user_note, input.secrets),
    );
    PreparedAiPrompt {
        messages: vec![
            ChatMessage {
                role: "system".into(),
                content: system.into(),
            },
            ChatMessage {
                role: "user".into(),
                content: user,
            },
        ],
        body_truncated_from: truncated_from,
    }
}

/// Builds the masked prompt for writing or updating pure-computation scripts.
pub fn build_script_prompt(input: &ScriptPromptInput<'_>) -> PreparedAiPrompt {
    let target_desc = match input.target {
        AiScriptTarget::PreRequest => "pre-request script (runs before templates and sending)",
        AiScriptTarget::PostResponse => "post-response script (runs after extractions, before assertions)",
        AiScriptTarget::SharedModule => {
            "shared ES module script (`export function name(...) { ... }`; usable in templates `{{name(...)}}` and pre/post scripts)"
        }
    };
    let (current_masked, _) = mask_bounded(input.current_script.trim(), input.secrets, MAX_AI_CONTEXT_BYTES);
    let headers = format_kv_headers_for_ai(input.request_headers, input.secrets);
    let shared = if input.shared_signatures.is_empty() {
        "(none)".to_string()
    } else {
        input.shared_signatures.join(", ")
    };
    let api_line = match (input.api_name, input.method, input.uri) {
        (Some(name), Some(method), Some(uri)) => format!("{name} ({method} {})", mask_text(uri, input.secrets)),
        _ => "(project / folder level)".to_string(),
    };
    let system = concat!(
        "You write JavaScript for CyberAPI's pure-computation Boa JS sandbox.\n",
        "Supported APIs: pm.environment, pm.collectionVariables, pm.globals, pm.variables, pm.request (headers/url/method), ",
        "pm.response (code, status, text(), json(), headers, responseTime), pm.test(name, fn), pm.expect(...), ",
        "bru.* aliases, CryptoJS (MD5, SHA1, SHA256, HmacSHA256, enc.Hex, enc.Base64), URL, URLSearchParams, atob, btoa, console.*.\n",
        "Forbidden APIs (never emit): pm.sendRequest, bru.sendRequest, fetch, setTimeout, setInterval, require('fs'), process, external import statements.\n",
        "Return ONLY valid JavaScript inside one ```javascript block or plain code without surrounding prose."
    );
    let user = format!(
        "Target: {target_desc}\nContext API: {api_line}\nConfigured request headers:\n{headers}\nAvailable shared script functions: {shared}\n\nExisting script:\n```javascript\n{current_masked}\n```\n\nTask: {}\nKeep comments brief ({}).",
        mask_text(input.instruction.trim(), input.secrets),
        locale_hint(input.locale),
    );
    PreparedAiPrompt {
        messages: vec![
            ChatMessage {
                role: "system".into(),
                content: system.into(),
            },
            ChatMessage {
                role: "user".into(),
                content: user,
            },
        ],
        body_truncated_from: None,
    }
}

fn format_scope_tag(scope: &ScriptScope) -> String {
    match scope {
        ScriptScope::Project => "Project".into(),
        ScriptScope::Folder { name, .. } => format!("Folder: {name}"),
        ScriptScope::Api { name, .. } => format!("API: {name}"),
    }
}

/// Builds the masked prompt for diagnosing a failed request, script error, or HTTP/gRPC error response.
pub fn build_explain_error_prompt(input: &ExplainErrorInput<'_>) -> PreparedAiPrompt {
    let url = mask_text(input.url, input.secrets);
    let req_headers = format_headers_for_ai(input.request_headers, input.secrets);
    let req_body = input
        .request_body
        .filter(|b| !b.trim().is_empty())
        .map(|b| mask_bounded(b, input.secrets, MAX_AI_CONTEXT_BYTES).0)
        .unwrap_or_else(|| "(empty)".into());
    let mut details = Vec::new();
    let mut truncated_from = None;
    if let Some(err) = input.script_error {
        let scope = format_scope_tag(&err.scope);
        let pos = match (err.line, err.column) {
            (Some(l), Some(c)) => format!("line {l}, col {c}"),
            (Some(l), None) => format!("line {l}"),
            _ => "unknown location".into(),
        };
        details.push(format!(
            "Pre-request script failure ({scope}, {pos}): {}",
            mask_text(&err.message, input.secrets)
        ));
    }
    if let Some(resp) = input.response {
        if let Some(err) = &resp.error {
            details.push(format!("Transport error: {}", mask_text(err, input.secrets)));
        }
        if let Some(status) = resp.status {
            details.push(format!("Response HTTP status: {status}"));
        }
        if let Some(grpc) = resp.grpc_status() {
            details.push(format!("gRPC status: {} ({})", grpc.code, grpc.name()));
        }
        let resp_headers = format_headers_for_ai(&resp.headers, input.secrets);
        let (resp_body, trunc) = format_response_body_for_ai(resp, input.secrets);
        truncated_from = trunc;
        details.push(format!("Response headers:\n{resp_headers}"));
        details.push(format!("Response body:\n{resp_body}"));
    }
    let extra = input.instruction.trim();
    let question = if extra.is_empty() {
        "Explain the likely root cause and concrete fixes/checks in concise Markdown."
    } else {
        extra
    };
    let system = format!(
        "You are an API debugging assistant embedded in CyberAPI. Respond in {} using concise Markdown: \
         1) Summary of what failed, 2) Likely causes, 3) Practical verification checklist. Never invent unseen headers or credentials.",
        locale_hint(input.locale),
    );
    let user = format!(
        "Request: {} {url}\nRequest headers:\n{req_headers}\n\nRequest body:\n{req_body}\n\nObserved outcome:\n{}\n\nFocus: {}",
        input.method,
        details.join("\n\n"),
        mask_text(question, input.secrets),
    );
    PreparedAiPrompt {
        messages: vec![
            ChatMessage {
                role: "system".into(),
                content: system,
            },
            ChatMessage {
                role: "user".into(),
                content: user,
            },
        ],
        body_truncated_from: truncated_from,
    }
}

/// Builds the masked prompt for generating a realistic JSON request body sample.
pub fn build_sample_body_prompt(input: &SampleBodyInput<'_>) -> PreparedAiPrompt {
    let uri = mask_text(input.uri, input.secrets);
    let (desc, _) = mask_bounded(input.description.trim(), input.secrets, 4 * 1024);
    let schema = input
        .request_schema
        .map(|s| {
            let trimmed = s.trim();
            let expanded = if input.shared_schemas.is_empty() {
                trimmed.to_string()
            } else {
                crate::schemas::with_shared_schemas(trimmed, input.shared_schemas)
                    .map(|val| crate::format::json(&val))
                    .unwrap_or_else(|_| trimmed.to_string())
            };
            mask_bounded(&expanded, input.secrets, MAX_AI_CONTEXT_BYTES).0
        })
        .unwrap_or_else(|| "(none)".into());
    let current = mask_bounded(input.current_body.trim(), input.secrets, 4 * 1024).0;
    let query = input
        .query
        .iter()
        .filter(|kv| kv.enabled && !kv.key.trim().is_empty())
        .map(|kv| {
            format!(
                "{}={}",
                kv.key,
                mask_text(&mcp::masked(&kv.key, &kv.value), input.secrets)
            )
        })
        .collect::<Vec<_>>()
        .join("&");
    let system = "You generate realistic JSON request body samples for API testing in CyberAPI. Return ONLY valid JSON (object or array) with no prose or comments.";
    let extra = input.instruction.trim();
    let user = format!(
        "API: {} ({} {uri})\nQuery params: {}\nDocumentation:\n{}\n\nJSON Schema:\n{schema}\n\nCurrent body:\n{}\n\nAdditional instruction: {}",
        input.api_name,
        input.method,
        if query.is_empty() { "(none)" } else { &query },
        if desc.is_empty() { "(none)" } else { &desc },
        if current.is_empty() { "(empty)" } else { &current },
        mask_text(
            if extra.is_empty() {
                "Generate realistic example values."
            } else {
                extra
            },
            input.secrets
        ),
    );
    PreparedAiPrompt {
        messages: vec![
            ChatMessage {
                role: "system".into(),
                content: system.into(),
            },
            ChatMessage {
                role: "user".into(),
                content: user,
            },
        ],
        body_truncated_from: None,
    }
}

/// Strips surrounding ```...``` markdown fences when an LLM wraps its output.
pub fn extract_code_block(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(after_open) = trimmed.strip_prefix("```") {
        let body = after_open.find('\n').map_or(after_open, |nl| &after_open[nl + 1..]);
        if let Some(end) = body.rfind("```") {
            return body[..end].trim().to_string();
        }
        return body.trim().to_string();
    }
    trimmed.to_string()
}

/// Parses a JSON sample body returned by the LLM and formats it with 4-space indentation.
pub fn extract_json_body(raw: &str) -> Result<String, String> {
    let stripped = extract_code_block(raw);
    if let Ok(value) = serde_json::from_str::<Value>(&stripped) {
        return Ok(crate::format::json(&value));
    }
    if let (Some(start), Some(end)) = (stripped.find(['{', '[']), stripped.rfind(['}', ']']))
        && start <= end
        && let Ok(value) = serde_json::from_str::<Value>(&stripped[start..=end])
    {
        return Ok(crate::format::json(&value));
    }
    Err("model response did not contain valid JSON".to_string())
}

/// Parses and validates an assertion array produced by an LLM.
pub fn parse_generated_assertions(raw: &str) -> Result<Vec<Assertion>, String> {
    let stripped = extract_code_block(raw);
    let candidate = extract_array_or_object_slice(&stripped).ok_or_else(|| "no JSON array found".to_string())?;
    let val: Value = serde_json::from_str(candidate).map_err(|e| format!("invalid assertions JSON: {e}"))?;
    let rows = match val {
        Value::Array(items) => items,
        Value::Object(mut map) => match map.remove("assertions") {
            Some(Value::Array(items)) => items,
            _ => return Err("expected JSON array of assertions".into()),
        },
        _ => return Err("expected JSON array of assertions".into()),
    };
    let mut out = Vec::new();
    for row in rows {
        let Ok(mut parsed) = serde_json::from_value::<Assertion>(row) else {
            continue;
        };
        if matches!(parsed.subject, Subject::Schema | Subject::Snapshot) {
            continue;
        }
        if !parsed.subject.ops().contains(&parsed.op) {
            continue;
        }
        parsed.target = parsed.target.trim().to_string();
        parsed.expected = parsed.expected.trim().to_string();
        if parsed.subject.has_target() && parsed.target.is_empty() {
            continue;
        }
        if parsed.op.takes_value() && parsed.expected.is_empty() {
            continue;
        }
        if parsed.op == Op::IsType && !TYPES.contains(&parsed.expected.as_str()) {
            continue;
        }
        parsed.enabled = true;
        parsed.imported = false;
        if !out.contains(&parsed) {
            out.push(parsed);
        }
    }
    if out.is_empty() {
        return Err("no valid assertions found in model output".into());
    }
    Ok(out)
}

fn extract_array_or_object_slice(text: &str) -> Option<&str> {
    if text.starts_with('[') || text.starts_with('{') {
        return Some(text);
    }
    if let (Some(a), Some(b)) = (text.find('['), text.rfind(']'))
        && a <= b
    {
        return Some(&text[a..=b]);
    }
    if let (Some(a), Some(b)) = (text.find('{'), text.rfind('}'))
        && a <= b
    {
        return Some(&text[a..=b]);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::VariableId;
    use pretty_assertions::assert_eq;
    use std::collections::BTreeMap;
    use std::time::Duration;

    fn test_secrets() -> SecretValues {
        SecretValues(BTreeMap::from([(
            VariableId::from("v1"),
            "super-secret-value-123".to_string(),
        )]))
    }

    #[test]
    fn normalizes_openai_chat_completions_urls() {
        assert_eq!(
            chat_completions_url("https://api.openai.com").as_deref(),
            Some("https://api.openai.com/v1/chat/completions")
        );
        assert_eq!(
            chat_completions_url("https://api.openai.com/v1/").as_deref(),
            Some("https://api.openai.com/v1/chat/completions")
        );
        assert_eq!(
            chat_completions_url("http://127.0.0.1:11434/v1").as_deref(),
            Some("http://127.0.0.1:11434/v1/chat/completions")
        );
        assert_eq!(
            chat_completions_url("https://open.bigmodel.cn/api/paas/v4").as_deref(),
            Some("https://open.bigmodel.cn/api/paas/v4/chat/completions")
        );
        assert_eq!(
            chat_completions_url("https://custom.example/llm/chat/completions").as_deref(),
            Some("https://custom.example/llm/chat/completions")
        );
        assert_eq!(chat_completions_url("ftp://bad.test"), None);
        assert_eq!(chat_completions_url("not a url"), None);
    }

    #[test]
    fn truncates_cjk_response_at_32kb_and_masks_secrets_and_auth_headers() {
        let mut raw_body = "你好super-secret-value-123".repeat(2000);
        raw_body.push_str("TAIL_NEVER_SENT");
        let resp = HttpResponse {
            status: Some(200),
            headers: vec![
                ("authorization".into(), "Bearer super-secret-value-123".into()),
                ("x-request-id".into(), "req-99".into()),
            ],
            body: raw_body.as_bytes().to_vec(),
            body_size: raw_body.len() as u64,
            latency: Duration::from_millis(42),
            ..Default::default()
        };
        let prompt = build_assertions_prompt(&AssertPromptInput {
            method: "GET",
            url: "https://api.test/orders?secret=super-secret-value-123",
            response: &resp,
            instruction: "",
            secrets: &test_secrets(),
            locale: "zh-CN",
        });
        assert!(prompt.body_truncated_from.is_some());
        let joined = prompt.preview_text();
        assert!(!joined.contains("super-secret-value-123"));
        assert!(!joined.contains("TAIL_NEVER_SENT"));
        assert!(joined.contains("authorization: ***"));
        assert!(joined.contains("••••"));
        assert!(joined.contains("[truncated: sent first 32 KB"));
    }

    #[test]
    fn parses_fenced_assertions_and_rejects_invalid_ops() {
        let llm = r#"Here you go:
```json
[
  {"subject": "status", "target": "", "op": "equals", "expected": "200"},
  {"subject": "json", "target": "$.data.id", "op": "exists", "expected": ""},
  {"subject": "json", "target": "", "op": "equals", "expected": "bad-missing-target"},
  {"subject": "status", "target": "", "op": "conforms", "expected": "{}"},
  {"subject": "json", "target": "$.active", "op": "isType", "expected": "boolean"}
]
```"#;
        let parsed = parse_generated_assertions(llm).expect("assertions");
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].subject, Subject::Status);
        assert_eq!(parsed[1].subject, Subject::Json);
        assert_eq!(parsed[1].op, Op::Exists);
        assert_eq!(parsed[2].expected, "boolean");
    }

    #[test]
    fn formats_extracted_json_sample_with_four_spaces() {
        let raw = "```json\n{\"user\":{\"id\":1,\"name\":\"Alice\"}}\n```";
        let formatted = extract_json_body(raw).expect("valid json");
        assert!(formatted.contains("    \"user\": {\n        \"id\": 1"));
    }

    #[test]
    fn sample_body_prompt_expands_shared_schema_refs() {
        let shared = std::collections::BTreeMap::from([(
            "User".to_string(),
            crate::schemas::SharedSchema {
                description: "User entity".into(),
                schema: r#"{"type":"object","properties":{"email":{"type":"string"}}}"#.into(),
            },
        )]);
        let prompt = build_sample_body_prompt(&SampleBodyInput {
            api_name: "Create User",
            method: "POST",
            uri: "https://api.test/users",
            description: "",
            query: &[],
            request_schema: Some(r##"{"$ref":"#/components/schemas/User"}"##),
            shared_schemas: &shared,
            current_body: "",
            instruction: "",
            secrets: &SecretValues::default(),
            locale: "en",
        });
        let text = prompt.preview_text();
        assert!(text.contains("\"components\""), "{text}");
        assert!(text.contains("\"email\""), "{text}");
    }
}
