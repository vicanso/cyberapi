//! A5: pure domain types and masking rules for pre-request and
//! post-response scripts and persisted session runtime variables (`ADR 0003`).
//!
//! No JavaScript engine, clock or RNG lives here: execution happens in
//! `cyberapi-script` (L1) and `cyberapi-bridge --script-worker` (A5b).

use crate::ItemId;
#[cfg(feature = "full")]
use crate::model::HttpRequest;
use crate::model::{ContentType, HttpMethod, KvParam};
use crate::secrets::{self, SecretValues};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// Maximum UTF-8 byte length of a single script layer (64 KiB).
pub const MAX_SCRIPT_SOURCE_BYTES: usize = 64 * 1024;
/// Maximum number of `console.*` entries captured per script phase.
pub const MAX_SCRIPT_CONSOLE_LINES: usize = 100;
/// Maximum UTF-8 byte length of a single formatted `console.*` line (4 KiB).
pub const MAX_SCRIPT_CONSOLE_LINE_BYTES: usize = 4 * 1024;
/// Maximum total formatted `console.*` bytes captured per script phase (64 KiB).
pub const MAX_SCRIPT_CONSOLE_TOTAL_BYTES: usize = 64 * 1024;
/// Maximum number of `pm.test` assertions collected per script phase.
pub const MAX_SCRIPT_TESTS_PER_PHASE: usize = 200;
/// Maximum UTF-8 byte length of a session runtime variable key (1 KiB).
pub const MAX_RUNTIME_VAR_KEY_BYTES: usize = 1024;
/// Maximum UTF-8 byte length of a single session runtime variable value (64 KiB).
pub const MAX_RUNTIME_VAR_VALUE_BYTES: usize = 64 * 1024;
/// Maximum total UTF-8 byte length of all session runtime variables in a project (512 KiB).
pub const MAX_RUNTIME_TOTAL_BYTES: usize = 512 * 1024;
/// Maximum response body size forwarded into a bridge `--script-worker` process (2 MiB).
pub const MAX_BRIDGE_RESPONSE_BODY_FOR_SCRIPT: usize = 2 * 1024 * 1024;

/// Which execution phase a script runs in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScriptPhase {
    #[default]
    PreRequest,
    PostResponse,
}

impl ScriptPhase {
    /// Postman `pm.info.eventName` value for this phase.
    pub fn event_name(self) -> &'static str {
        match self {
            Self::PreRequest => "prerequest",
            Self::PostResponse => "test",
        }
    }
}

/// Which item level owns a script layer, log entry, test outcome, or error.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ScriptScope {
    #[default]
    Project,
    Folder {
        id: ItemId,
        name: String,
    },
    Api {
        id: ItemId,
        name: String,
    },
}

impl ScriptScope {
    /// Human-readable English fallback label for non-UI diagnostics and logs.
    pub fn label(&self) -> String {
        match self {
            Self::Project => "project".to_string(),
            Self::Folder { name, .. } => format!("folder {name}"),
            Self::Api { name, .. } => name.clone(),
        }
    }
}

/// One script source attached at a specific inheritance layer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScriptLayer {
    pub scope: ScriptScope,
    pub source: String,
}

/// Severity of a `console.*` call captured from a script.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScriptLogLevel {
    #[default]
    Log,
    Info,
    Warn,
    Error,
    Debug,
}

impl ScriptLogLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Log => "LOG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
            Self::Debug => "DEBUG",
        }
    }
}

/// One masked console output entry captured during script execution.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScriptLogEntry {
    pub level: ScriptLogLevel,
    pub scope: ScriptScope,
    pub message: String,
    pub elapsed_ms: u64,
}

/// One `pm.test` / `test` assertion result recorded by a script.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScriptTestResult {
    pub name: String,
    pub scope: ScriptScope,
    pub passed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Classification of a script failure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScriptErrorKind {
    TooLarge,
    Syntax,
    #[default]
    UncaughtException,
    ForbiddenApi,
    RuntimeLimit,
    Timeout,
    MemoryLimit,
}

/// Structured script failure with source scope and optional location/stack.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScriptError {
    pub kind: ScriptErrorKind,
    pub scope: ScriptScope,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stack: Option<String>,
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}]", self.scope.label())?;
        if let Some(line) = self.line {
            match self.column {
                Some(col) => write!(f, " line {line}:{col}")?,
                None => write!(f, " line {line}")?,
            }
        }
        write!(f, ": {}", self.message)
    }
}

/// Persisted session-level runtime variables for one project and one reader (`ADR 0003`).
///
/// Written by response extractions (`A2`) and script variable setters
/// (`pm.*.set`, `bru.set*`). Never synced, backed up, or exported.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RuntimeValues(pub BTreeMap<String, String>);

impl RuntimeValues {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn total_bytes(&self) -> usize {
        self.0.iter().map(|(k, v)| k.len() + v.len()).sum()
    }

    pub fn to_pairs(&self) -> Vec<(String, String)> {
        self.0.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    /// Sets or updates `key`, enforcing key/value and total runtime layer limits.
    pub fn try_set(&mut self, key: &str, value: String) -> Result<(), &'static str> {
        let key = key.trim();
        if key.is_empty() {
            return Ok(());
        }
        if key.len() > MAX_RUNTIME_VAR_KEY_BYTES {
            return Err("runtime variable name exceeds 1 KiB limit");
        }
        if value.len() > MAX_RUNTIME_VAR_VALUE_BYTES {
            return Err("runtime variable value exceeds 64 KiB limit");
        }
        let prev = self.0.get(key).map_or(0, |old| key.len() + old.len());
        let next_total = self.total_bytes().saturating_sub(prev) + key.len() + value.len();
        if next_total > MAX_RUNTIME_TOTAL_BYTES {
            return Err("session runtime variables exceed 512 KiB project limit");
        }
        self.0.insert(key.to_string(), value);
        Ok(())
    }

    /// Applies ordered mutations produced by a script phase, returning whether
    /// any entry changed.
    pub fn apply_mutations(&mut self, mutations: &[RuntimeMutation]) -> bool {
        let before = self.0.clone();
        for mutation in mutations {
            match mutation {
                RuntimeMutation::Set { key, value } => {
                    let _ = self.try_set(key, value.clone());
                }
                RuntimeMutation::Unset { key } => {
                    self.0.remove(key.trim());
                }
                RuntimeMutation::ClearAll => {
                    self.0.clear();
                }
            }
        }
        self.0 != before
    }

    /// Applies extracted `(name, value)` pairs into this runtime layer, returning
    /// whether any entry changed.
    pub fn apply_extracted(&mut self, pairs: &[(String, String)]) -> bool {
        let before = self.0.clone();
        for (name, value) in pairs {
            let _ = self.try_set(name, value.clone());
        }
        self.0 != before
    }
}

/// Ordered state change made to `RuntimeValues` during a script phase.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum RuntimeMutation {
    Set { key: String, value: String },
    Unset { key: String },
    ClearAll,
}

/// In-flight mutable request view exposed to `pm.request` and Bruno `req`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScriptRequestDraft {
    pub method: HttpMethod,
    pub uri: String,
    pub query: Vec<KvParam>,
    pub headers: Vec<KvParam>,
    /// Inherited enabled headers (global + folder) visible for inspection and override.
    pub inherited_headers: Vec<KvParam>,
    /// Case-insensitive header names removed or overridden by script calls.
    pub removed_inherited_headers: Vec<String>,
    pub content_type: ContentType,
    pub body: String,
}

impl ScriptRequestDraft {
    /// Builds an in-flight draft from `request` and enabled inherited/global headers.
    #[cfg(feature = "full")]
    pub fn from_request(request: &HttpRequest, inherited_headers: Vec<KvParam>) -> Self {
        Self {
            method: request.method,
            uri: request.uri.clone(),
            query: request.query.clone(),
            headers: request.headers.clone(),
            inherited_headers,
            removed_inherited_headers: Vec::new(),
            content_type: request.content_type,
            body: request.body.clone(),
        }
    }

    /// Writes pre-request script edits onto a cloned `HttpRequest` used for sending.
    #[cfg(feature = "full")]
    pub fn apply_to_request(&self, request: &mut HttpRequest) {
        request.method = self.method;
        request.uri = self.uri.clone();
        request.query = self.query.clone();
        request.headers = self.headers.clone();
        request.content_type = self.content_type;
        request.body = self.body.clone();
    }

    /// Returns `inherited` headers excluding any suppressed by pre-request script calls.
    pub fn filter_headers(&self, headers: &[KvParam]) -> Vec<KvParam> {
        headers
            .iter()
            .filter(|kv| {
                let name = kv.key.trim();
                !self
                    .removed_inherited_headers
                    .iter()
                    .any(|removed| removed.eq_ignore_ascii_case(name))
            })
            .cloned()
            .collect()
    }
}

/// Read-only response snapshot passed into post-response scripts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScriptResponseView {
    pub status: u16,
    pub status_text: String,
    pub latency_ms: u64,
    pub body_size: u64,
    pub headers: Vec<(String, String)>,
    #[serde(with = "crate::send::base64_bytes")]
    pub body: Vec<u8>,
    /// Set when the bridge omits a body exceeding [`MAX_BRIDGE_RESPONSE_BODY_FOR_SCRIPT`].
    pub body_omitted_for_script: bool,
}

/// Contextual request metadata exposed via `pm.info`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScriptInfo {
    pub event_name: String,
    pub request_name: String,
    pub request_id: String,
    pub iteration: u32,
    pub iteration_count: u32,
}

/// Structured variable layers read by `pm.*` and `bru.*` inside the sandbox.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScriptVariableLayers {
    pub shared_vars: Vec<(String, String)>,
    pub env_name: String,
    pub env_vars: Vec<(String, String)>,
    pub folder_vars: Vec<(String, String)>,
    pub api_vars: Vec<(String, String)>,
    pub run_row_vars: Vec<(String, String)>,
    pub runtime: RuntimeValues,
    pub dynamic_vars_seed: u64,
}

/// A13: one template expression invocation targeting an exported shared-script function.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SharedTemplateCall {
    pub name: String,
    pub args: Vec<String>,
}

/// A13: outcome returned for a [`SharedTemplateCall`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", content = "value", rename_all = "camelCase")]
pub enum SharedTemplateOutcome {
    #[default]
    Unknown,
    Value(String),
    Failed(String),
}

/// Input payload passed to `ScriptRunner::run_phase` (and serialized to `--script-worker`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScriptPhaseInput {
    pub phase: ScriptPhase,
    pub layers: Vec<ScriptLayer>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared_layers: Vec<ScriptLayer>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub template_calls: Vec<SharedTemplateCall>,
    pub request: ScriptRequestDraft,
    pub response: Option<ScriptResponseView>,
    pub cookies: BTreeMap<String, String>,
    pub variables: ScriptVariableLayers,
    pub info: ScriptInfo,
}

/// Output returned by `ScriptRunner::run_phase` (and deserialized from `--script-worker`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScriptPhaseOutput {
    pub request: ScriptRequestDraft,
    pub runtime: RuntimeValues,
    pub mutations: Vec<RuntimeMutation>,
    pub logs: Vec<ScriptLogEntry>,
    pub tests: Vec<ScriptTestResult>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub template_results: Vec<SharedTemplateOutcome>,
    pub error: Option<ScriptError>,
}

/// Masks every secret value across all script logs, test error messages, and fatal error details.
pub fn mask_phase_output(output: &mut ScriptPhaseOutput, values: &SecretValues) {
    if values.is_empty() {
        return;
    }
    for log in &mut output.logs {
        log.message = secrets::mask(&log.message, values);
    }
    for test in &mut output.tests {
        if let Some(error) = &mut test.error {
            *error = secrets::mask(error, values);
        }
    }
    for outcome in &mut output.template_results {
        if let SharedTemplateOutcome::Failed(msg) = outcome {
            *msg = secrets::mask(msg, values);
        }
    }
    if let Some(error) = &mut output.error {
        mask_error(error, values);
    }
}

/// Masks secret values inside a [`ScriptError`].
pub fn mask_error(error: &mut ScriptError, values: &SecretValues) {
    if values.is_empty() {
        return;
    }
    error.message = secrets::mask(&error.message, values);
    if let Some(stack) = &mut error.stack {
        *stack = secrets::mask(stack, values);
    }
}

/// Truncates a string on a UTF-8 character boundary to at most `max_bytes`.
pub fn clip_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes.saturating_sub(1);
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::VariableId;
    use pretty_assertions::assert_eq;

    #[test]
    fn runtime_values_enforce_limits_and_mutations() {
        let mut rt = RuntimeValues::default();
        assert!(rt.apply_mutations(&[
            RuntimeMutation::Set {
                key: "token".into(),
                value: "abc".into(),
            },
            RuntimeMutation::Set {
                key: "temp".into(),
                value: "123".into(),
            },
            RuntimeMutation::Unset { key: "temp".into() },
        ]));
        assert_eq!(rt.get("token"), Some("abc"));
        assert_eq!(rt.get("temp"), None);

        assert!(
            rt.try_set("too_big", "x".repeat(MAX_RUNTIME_VAR_VALUE_BYTES + 1))
                .is_err()
        );

        assert!(rt.apply_mutations(&[RuntimeMutation::ClearAll]));
        assert!(rt.is_empty());
    }

    #[test]
    fn phase_output_masks_secrets_everywhere() {
        let mut secrets = SecretValues::default();
        secrets.0.insert(VariableId::new("sec"), "super-secret-value".into());
        let mut out = ScriptPhaseOutput {
            logs: vec![ScriptLogEntry {
                message: "token=super-secret-value".into(),
                ..Default::default()
            }],
            tests: vec![ScriptTestResult {
                name: "auth".into(),
                passed: false,
                error: Some("got super-secret-value".into()),
                ..Default::default()
            }],
            error: Some(ScriptError {
                message: "failed for super-secret-value".into(),
                stack: Some("at line 1 super-secret-value".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        mask_phase_output(&mut out, &secrets);
        assert_eq!(out.logs[0].message, "token=••••");
        assert_eq!(out.tests[0].error.as_deref(), Some("got ••••"));
        assert_eq!(out.error.as_ref().expect("err").message, "failed for ••••");
        assert_eq!(
            out.error.as_ref().expect("err").stack.as_deref(),
            Some("at line 1 ••••")
        );
    }
}
