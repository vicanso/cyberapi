//! Per-layer sandbox state, variable precedence (`ADR 0003`), logging caps,
//! and depth-bounded JSON / `JsValue` conversion helpers.

use boa_engine::object::ObjectInitializer;
use boa_engine::object::builtins::JsArray;
use boa_engine::property::{Attribute, PropertyKey};
use boa_engine::{Context, JsError, JsNativeError, JsObject, JsResult, JsValue, JsVariant, js_string};
use cyberapi_core::script::{
    MAX_SCRIPT_CONSOLE_LINE_BYTES, MAX_SCRIPT_CONSOLE_LINES, MAX_SCRIPT_CONSOLE_TOTAL_BYTES,
    MAX_SCRIPT_TESTS_PER_PHASE, RuntimeMutation, ScriptInfo, ScriptLogEntry, ScriptLogLevel, ScriptPhase,
    ScriptRequestDraft, ScriptResponseView, ScriptScope, ScriptTestResult, ScriptVariableLayers, clip_utf8,
};
use cyberapi_core::template::{self, Answers, Draws, Env, Inputs, NoFiles};
use serde_json::{Map, Value};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;
use web_time::{Instant, SystemTime, UNIX_EPOCH};

/// Marker prefix embedded into forbidden-API errors so `vm.rs` classifies them
/// cleanly as `ScriptErrorKind::ForbiddenApi`.
pub(crate) const FORBIDDEN_PREFIX: &str = "[forbidden-api] ";

const MAX_JSON_DEPTH: usize = 64;

type SharedQueryPairs = Rc<RefCell<Vec<(String, String)>>>;

/// Shared mutable state for one executing script layer (`context.insert_data`).
#[derive(Debug)]
pub(crate) struct LayerState {
    pub phase: ScriptPhase,
    pub scope: ScriptScope,
    pub started_at: Instant,
    pub draft: ScriptRequestDraft,
    pub response: Option<ScriptResponseView>,
    pub cached_response_json: Option<Result<Value, String>>,
    pub cookies: BTreeMap<String, String>,
    pub variables: ScriptVariableLayers,
    pub info: ScriptInfo,
    pub mutations: Vec<RuntimeMutation>,
    pub logs: Vec<ScriptLogEntry>,
    pub log_bytes: usize,
    pub logs_truncated: bool,
    pub tests: Vec<ScriptTestResult>,
    pub tests_truncated: bool,
    pub replace_counter: u64,
    pub urls: Vec<Rc<RefCell<url::Url>>>,
    pub url_params: Vec<SharedQueryPairs>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VarScope {
    All,
    Environment,
    Collection,
}

impl LayerState {
    pub(crate) fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.started_at.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    pub(crate) fn get_var(&self, scope: VarScope, key: &str) -> Option<String> {
        let find_pair = |list: &[(String, String)]| list.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.clone());
        match scope {
            VarScope::All => find_pair(&self.variables.run_row_vars)
                .or_else(|| self.variables.runtime.get(key).map(str::to_string))
                .or_else(|| find_pair(&self.variables.api_vars))
                .or_else(|| find_pair(&self.variables.folder_vars))
                .or_else(|| find_pair(&self.variables.env_vars))
                .or_else(|| find_pair(&self.variables.shared_vars)),
            VarScope::Environment => self
                .variables
                .runtime
                .get(key)
                .map(str::to_string)
                .or_else(|| find_pair(&self.variables.env_vars)),
            VarScope::Collection => self
                .variables
                .runtime
                .get(key)
                .map(str::to_string)
                .or_else(|| find_pair(&self.variables.api_vars))
                .or_else(|| find_pair(&self.variables.folder_vars))
                .or_else(|| find_pair(&self.variables.shared_vars)),
        }
    }

    pub(crate) fn to_object_map(&self, scope: VarScope) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        let insert_all = |dst: &mut BTreeMap<String, String>, src: &[(String, String)]| {
            for (k, v) in src {
                dst.insert(k.clone(), v.clone());
            }
        };
        match scope {
            VarScope::All => {
                insert_all(&mut out, &self.variables.shared_vars);
                insert_all(&mut out, &self.variables.env_vars);
                insert_all(&mut out, &self.variables.folder_vars);
                insert_all(&mut out, &self.variables.api_vars);
                for (k, v) in &self.variables.runtime.0 {
                    out.insert(k.clone(), v.clone());
                }
                insert_all(&mut out, &self.variables.run_row_vars);
            }
            VarScope::Environment => {
                insert_all(&mut out, &self.variables.env_vars);
                for (k, v) in &self.variables.runtime.0 {
                    out.insert(k.clone(), v.clone());
                }
            }
            VarScope::Collection => {
                insert_all(&mut out, &self.variables.shared_vars);
                insert_all(&mut out, &self.variables.folder_vars);
                insert_all(&mut out, &self.variables.api_vars);
                for (k, v) in &self.variables.runtime.0 {
                    out.insert(k.clone(), v.clone());
                }
            }
        }
        out
    }

    /// Ordered `(name, value)` pairs where the FIRST match wins (`template::render` semantics).
    pub(crate) fn effective_pairs_first_wins(&self) -> Vec<(String, String)> {
        let mut pairs = Vec::new();
        push_reversed_pairs(&mut pairs, &self.variables.run_row_vars);
        for (k, v) in &self.variables.runtime.0 {
            pairs.push((k.clone(), v.clone()));
        }
        push_reversed_pairs(&mut pairs, &self.variables.api_vars);
        push_reversed_pairs(&mut pairs, &self.variables.folder_vars);
        push_reversed_pairs(&mut pairs, &self.variables.env_vars);
        push_reversed_pairs(&mut pairs, &self.variables.shared_vars);
        pairs
    }

    pub(crate) fn interpolate(&mut self, text: &str) -> Result<String, String> {
        self.replace_counter = self.replace_counter.wrapping_add(1);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
        let seed = self.variables.dynamic_vars_seed ^ self.replace_counter.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let inputs = Inputs {
            now,
            custom: self.effective_pairs_first_wins(),
            responses: Default::default(),
            answers: Answers::default(),
            env: Env::Unread("host environment variables are unavailable inside scripts".to_string()),
            utc_offset: 0,
            draws: Draws::new(seed),
        };
        template::render(
            text,
            &inputs,
            &NoFiles("file reading templates are unavailable inside scripts"),
        )
        .map_err(|err| err.to_string())
    }

    pub(crate) fn push_log(&mut self, level: ScriptLogLevel, raw_message: String) {
        if self.logs.len() >= MAX_SCRIPT_CONSOLE_LINES {
            self.logs_truncated = true;
            return;
        }
        let remaining = MAX_SCRIPT_CONSOLE_TOTAL_BYTES.saturating_sub(self.log_bytes);
        if remaining == 0 {
            self.logs_truncated = true;
            return;
        }
        let max_line = MAX_SCRIPT_CONSOLE_LINE_BYTES.min(remaining);
        let message = clip_utf8(&raw_message, max_line);
        if message.len() < raw_message.len() {
            self.logs_truncated = true;
        }
        self.log_bytes = self.log_bytes.saturating_add(message.len());
        self.logs.push(ScriptLogEntry {
            level,
            scope: self.scope.clone(),
            message,
            elapsed_ms: self.elapsed_ms(),
        });
    }

    pub(crate) fn push_test(&mut self, name: String, passed: bool, error: Option<String>) -> JsResult<()> {
        if self.tests.len() >= MAX_SCRIPT_TESTS_PER_PHASE {
            self.tests_truncated = true;
            return Err(JsNativeError::range()
                .with_message(format!(
                    "pm.test limit exceeded ({MAX_SCRIPT_TESTS_PER_PHASE} assertions per phase)"
                ))
                .into());
        }
        self.tests.push(ScriptTestResult {
            name,
            scope: self.scope.clone(),
            passed,
            error,
        });
        Ok(())
    }
}

pub(crate) fn state_rc(context: &Context) -> JsResult<Rc<RefCell<LayerState>>> {
    context.get_data::<Rc<RefCell<LayerState>>>().cloned().ok_or_else(|| {
        JsNativeError::error()
            .with_message("script sandbox state is not initialized")
            .into()
    })
}

pub(crate) fn forbidden(msg: impl Into<String>) -> JsError {
    JsNativeError::typ()
        .with_message(format!("{FORBIDDEN_PREFIX}{}", msg.into()))
        .into()
}

pub(crate) fn require_pre_phase(context: &Context) -> JsResult<()> {
    let rc = state_rc(context)?;
    let state = rc.borrow();
    if state.phase == ScriptPhase::PostResponse {
        return Err(JsNativeError::typ()
            .with_message("pm.request / req cannot be mutated in post-response scripts")
            .into());
    }
    Ok(())
}

pub(crate) fn require_post_phase(context: &Context) -> JsResult<ScriptResponseView> {
    let rc = state_rc(context)?;
    let state = rc.borrow();
    if state.phase != ScriptPhase::PostResponse {
        return Err(JsNativeError::typ()
            .with_message("pm.response / res is only available in post-response scripts")
            .into());
    }
    state.response.clone().ok_or_else(|| {
        JsNativeError::typ()
            .with_message("pm.response / res has no response in this phase")
            .into()
    })
}

pub(crate) fn arg_str(val: &JsValue, context: &mut Context) -> JsResult<String> {
    if val.is_symbol() {
        return Err(JsNativeError::typ()
            .with_message("cannot convert Symbol to string")
            .into());
    }
    Ok(val.to_string(context)?.to_std_string_escaped())
}

pub(crate) fn coerce_runtime_value(value: &JsValue, context: &mut Context) -> JsResult<String> {
    match value.variant() {
        JsVariant::Null | JsVariant::Undefined => Ok(String::new()),
        JsVariant::String(s) => Ok(s.to_std_string_escaped()),
        JsVariant::Boolean(_) | JsVariant::Integer32(_) | JsVariant::Float64(_) | JsVariant::BigInt(_) => {
            Ok(value.to_string(context)?.to_std_string_escaped())
        }
        JsVariant::Symbol(_) => Err(JsNativeError::typ()
            .with_message("cannot store a Symbol in runtime variables")
            .into()),
        JsVariant::Object(obj) => {
            if obj.is_callable() {
                return Err(JsNativeError::typ()
                    .with_message("cannot serialize a function into runtime variables")
                    .into());
            }
            let Some(json) = js_to_json(value, context, 0)? else {
                return Err(JsNativeError::typ()
                    .with_message("value cannot be serialized to JSON")
                    .into());
            };
            serde_json::to_string(&json).map_err(|err| JsNativeError::typ().with_message(err.to_string()).into())
        }
    }
}

pub(crate) fn set_runtime_var(key: &str, value: &JsValue, context: &mut Context) -> JsResult<()> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let text = coerce_runtime_value(value, context)?;
    let rc = state_rc(context)?;
    let mut state = rc.borrow_mut();
    if let Err(msg) = state.variables.runtime.try_set(trimmed, text.clone()) {
        return Err(JsNativeError::range().with_message(msg).into());
    }
    state.mutations.push(RuntimeMutation::Set {
        key: trimmed.to_string(),
        value: text,
    });
    Ok(())
}

pub(crate) fn unset_runtime_var(key: &str, context: &Context) -> JsResult<()> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let rc = state_rc(context)?;
    let mut state = rc.borrow_mut();
    state.variables.runtime.0.remove(trimmed);
    state.mutations.push(RuntimeMutation::Unset {
        key: trimmed.to_string(),
    });
    Ok(())
}

pub(crate) fn clear_runtime_vars(context: &Context) -> JsResult<()> {
    let rc = state_rc(context)?;
    let mut state = rc.borrow_mut();
    state.variables.runtime.0.clear();
    state.mutations.push(RuntimeMutation::ClearAll);
    Ok(())
}

fn push_reversed_pairs(dst: &mut Vec<(String, String)>, slice: &[(String, String)]) {
    for (k, v) in slice.iter().rev() {
        dst.push((k.clone(), v.clone()));
    }
}

pub(crate) fn array_len(obj: &JsObject, context: &mut Context) -> JsResult<u64> {
    if obj.is_array() {
        return JsArray::from_object(obj.clone())?.length(context);
    }
    let val = obj.get(js_string!("length"), context)?;
    if val.is_undefined() || val.is_null() {
        Ok(0)
    } else {
        val.to_u32(context).map(u64::from)
    }
}

pub(crate) fn map_to_js_object(map: &BTreeMap<String, String>, context: &mut Context) -> JsObject {
    let mut init = ObjectInitializer::new(context);
    for (k, v) in map {
        init.property(js_string!(k.as_str()), js_string!(v.as_str()), Attribute::all());
    }
    init.build()
}

pub(crate) fn json_to_js(value: &Value, context: &mut Context) -> JsResult<JsValue> {
    JsValue::from_json(value, context)
}

pub(crate) fn js_to_json(value: &JsValue, context: &mut Context, depth: usize) -> JsResult<Option<Value>> {
    let mut seen = HashSet::new();
    js_to_json_inner(value, context, depth, &mut seen)
}

fn js_to_json_inner(
    value: &JsValue,
    context: &mut Context,
    depth: usize,
    seen: &mut HashSet<JsObject>,
) -> JsResult<Option<Value>> {
    if depth > MAX_JSON_DEPTH {
        return Err(JsNativeError::range()
            .with_message("object nesting depth exceeds limit")
            .into());
    }
    match value.variant() {
        JsVariant::Undefined | JsVariant::Symbol(_) => Ok(None),
        JsVariant::Null => Ok(Some(Value::Null)),
        JsVariant::Boolean(b) => Ok(Some(Value::Bool(b))),
        JsVariant::Integer32(n) => Ok(Some(Value::from(n))),
        JsVariant::Float64(n) => Ok(Some(serde_json::Number::from_f64(n).map_or(Value::Null, Value::Number))),
        JsVariant::String(s) => Ok(Some(Value::String(s.to_std_string_escaped()))),
        JsVariant::BigInt(_) => Err(JsNativeError::typ()
            .with_message("cannot convert BigInt to JSON")
            .into()),
        JsVariant::Object(obj) => {
            if obj.is_callable() {
                return Ok(None);
            }
            if !seen.insert(obj.clone()) {
                return Err(JsNativeError::typ()
                    .with_message("converting circular structure to JSON")
                    .into());
            }
            let out = if obj.is_array() {
                let len = array_len(&obj, context)?;
                let mut arr = Vec::with_capacity(usize::try_from(len).unwrap_or(0).min(10_000));
                for idx in 0..len {
                    let elem = obj.get(idx, context)?;
                    let val = js_to_json_inner(&elem, context, depth + 1, seen)?.unwrap_or(Value::Null);
                    arr.push(val);
                }
                Ok(Some(Value::Array(arr)))
            } else {
                let mut map = Map::new();
                for key in obj.own_property_keys(context)? {
                    let PropertyKey::String(key_str) = key else {
                        if let PropertyKey::Index(idx) = key {
                            let val = obj.get(idx.get(), context)?;
                            if let Some(json_val) = js_to_json_inner(&val, context, depth + 1, seen)? {
                                map.insert(idx.get().to_string(), json_val);
                            }
                        }
                        continue;
                    };
                    let val = obj.get(key_str.clone(), context)?;
                    if let Some(json_val) = js_to_json_inner(&val, context, depth + 1, seen)? {
                        map.insert(key_str.to_std_string_escaped(), json_val);
                    }
                }
                Ok(Some(Value::Object(map)))
            };
            seen.remove(&obj);
            out
        }
    }
}

pub(crate) fn is_thenable(value: &JsValue, context: &mut Context) -> JsResult<bool> {
    let Some(obj) = value.as_object() else {
        return Ok(false);
    };
    let then = obj.get(js_string!("then"), context)?;
    Ok(then.as_object().is_some_and(|f| f.is_callable()))
}

pub(crate) fn format_js_value(value: &JsValue, context: &mut Context, depth: usize, quote_strings: bool) -> String {
    if depth > 8 {
        return "…".to_string();
    }
    match value.variant() {
        JsVariant::Undefined => "undefined".to_string(),
        JsVariant::Null => "null".to_string(),
        JsVariant::Boolean(b) => b.to_string(),
        JsVariant::Integer32(n) => n.to_string(),
        JsVariant::Float64(n) => {
            if n.is_nan() {
                "NaN".to_string()
            } else if n.is_infinite() {
                if n.is_sign_negative() {
                    "-Infinity".to_string()
                } else {
                    "Infinity".to_string()
                }
            } else {
                value
                    .to_string(context)
                    .map_or_else(|_| n.to_string(), |s| s.to_std_string_escaped())
            }
        }
        JsVariant::String(s) => {
            let text = s.to_std_string_escaped();
            if quote_strings {
                serde_json::to_string(&text).unwrap_or(text)
            } else {
                text
            }
        }
        JsVariant::BigInt(b) => format!("{b}n"),
        JsVariant::Symbol(sym) => format!(
            "Symbol({})",
            sym.description()
                .map_or_else(String::new, |s| s.to_std_string_escaped())
        ),
        JsVariant::Object(obj) => {
            if obj.is_callable() {
                return "[Function]".to_string();
            }
            let mut seen = HashSet::new();
            format_object(&obj, context, depth, &mut seen)
        }
    }
}

fn format_object(obj: &JsObject, context: &mut Context, depth: usize, seen: &mut HashSet<JsObject>) -> String {
    if !seen.insert(obj.clone()) {
        return "[Circular]".to_string();
    }
    let out = if obj.is_array() {
        let len = array_len(obj, context).unwrap_or(0).min(100);
        let mut items = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
        for i in 0..len {
            let item = obj.get(i, context).unwrap_or_default();
            items.push(format_js_value_seen(&item, context, depth + 1, true, seen));
        }
        format!("[{}]", items.join(", "))
    } else if let Ok(json) = js_to_json_inner(&JsValue::from(obj.clone()), context, depth, &mut seen.clone())
        && let Some(json) = json
    {
        serde_json::to_string(&json).unwrap_or_else(|_| "[Object]".to_string())
    } else if let Ok(str_val) = JsValue::from(obj.clone()).to_string(context) {
        str_val.to_std_string_escaped()
    } else {
        "[Object]".to_string()
    };
    seen.remove(obj);
    out
}

fn format_js_value_seen(
    value: &JsValue,
    context: &mut Context,
    depth: usize,
    quote_strings: bool,
    seen: &mut HashSet<JsObject>,
) -> String {
    if depth > 8 {
        return "…".to_string();
    }
    if let Some(obj) = value.as_object() {
        if obj.is_callable() {
            return "[Function]".to_string();
        }
        return format_object(&obj, context, depth, seen);
    }
    format_js_value(value, context, depth, quote_strings)
}
