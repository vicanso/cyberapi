//! Per-layer sandbox state, variable precedence (`ADR 0003`), logging caps,
//! exception helpers, and depth-bounded JSON / `rquickjs::Value` helpers.

use cyberapi_core::script::{
    MAX_SCRIPT_CONSOLE_LINE_BYTES, MAX_SCRIPT_CONSOLE_LINES, MAX_SCRIPT_CONSOLE_TOTAL_BYTES,
    MAX_SCRIPT_TESTS_PER_PHASE, RuntimeMutation, ScriptInfo, ScriptLogEntry, ScriptLogLevel, ScriptPhase,
    ScriptRequestDraft, ScriptResponseView, ScriptScope, ScriptTestResult, ScriptVariableLayers, clip_utf8,
};
use cyberapi_core::template::{Answers, Draws, Env, Inputs, Op};
use rquickjs::convert::Coerced;
use rquickjs::object::Property;
use rquickjs::{
    Array, Atom, Constructor, Ctx, Error, Exception, FromJs, Object, Result, String as JsString, Type, Value,
};
use serde_json::{Map, Value as JsonValue};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;
use web_time::{Instant, SystemTime, UNIX_EPOCH};

/// Marker prefix embedded into forbidden-API errors so `vm.rs` classifies them
/// cleanly as `ScriptErrorKind::ForbiddenApi`.
pub(crate) const FORBIDDEN_PREFIX: &str = "[forbidden-api] ";

const MAX_JSON_DEPTH: usize = 64;

pub(crate) type SharedState = Rc<RefCell<LayerState>>;
type SharedQueryPairs = Rc<RefCell<Vec<(String, String)>>>;

/// Shared mutable state for one executing script layer, captured by sandbox closures.
#[derive(Debug)]
pub(crate) struct LayerState {
    pub phase: ScriptPhase,
    pub scope: ScriptScope,
    pub started_at: Instant,
    pub draft: ScriptRequestDraft,
    pub response: Option<ScriptResponseView>,
    pub cached_response_json: Option<std::result::Result<JsonValue, String>>,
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

    pub(crate) fn interpolation_inputs(&mut self) -> Inputs {
        self.replace_counter = self.replace_counter.wrapping_add(1);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
        let seed = self.variables.dynamic_vars_seed ^ self.replace_counter.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        Inputs {
            now,
            custom: self.effective_pairs_first_wins(),
            responses: Default::default(),
            answers: Answers::default(),
            env: Env::Unread("host environment variables are unavailable inside scripts".to_string()),
            op: Op::Unread("1Password op() templates are unavailable inside scripts".to_string()),
            utc_offset: 0,
            draws: Draws::new(seed),
            shared: Default::default(),
        }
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

    pub(crate) fn push_test<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: String,
        passed: bool,
        error: Option<String>,
    ) -> Result<()> {
        if self.tests.len() >= MAX_SCRIPT_TESTS_PER_PHASE {
            self.tests_truncated = true;
            return Err(throw_range(
                ctx,
                &format!("pm.test limit exceeded ({MAX_SCRIPT_TESTS_PER_PHASE} assertions per phase)"),
            ));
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

/// Throws a JS `Error` / `TypeError` / `RangeError` / `SyntaxError` without QuickJS's
/// 256-byte C printf buffer truncation.
pub(crate) fn throw_error<'js>(ctx: &Ctx<'js>, ctor_name: &str, msg: &str) -> Error {
    if let Ok(ctor) = ctx.globals().get::<_, Constructor<'js>>(ctor_name)
        && let Ok(val) = ctor.construct::<_, Value<'js>>((msg,))
    {
        return ctx.throw(val);
    }
    Exception::throw_message(ctx, msg)
}

pub(crate) fn throw_type<'js>(ctx: &Ctx<'js>, msg: &str) -> Error {
    throw_error(ctx, "TypeError", msg)
}

pub(crate) fn throw_range<'js>(ctx: &Ctx<'js>, msg: &str) -> Error {
    throw_error(ctx, "RangeError", msg)
}

pub(crate) fn throw_syntax<'js>(ctx: &Ctx<'js>, msg: &str) -> Error {
    throw_error(ctx, "SyntaxError", msg)
}

pub(crate) fn throw_generic<'js>(ctx: &Ctx<'js>, msg: &str) -> Error {
    throw_error(ctx, "Error", msg)
}

pub(crate) fn forbidden<'js>(ctx: &Ctx<'js>, msg: impl Into<String>) -> Error {
    throw_type(ctx, &format!("{FORBIDDEN_PREFIX}{}", msg.into()))
}

pub(crate) fn require_pre_phase<'js>(ctx: &Ctx<'js>, state: &SharedState) -> Result<()> {
    if state.borrow().phase == ScriptPhase::PostResponse {
        return Err(throw_type(
            ctx,
            "pm.request / req cannot be mutated in post-response scripts",
        ));
    }
    Ok(())
}

pub(crate) fn require_post_phase<'js>(ctx: &Ctx<'js>, state: &SharedState) -> Result<ScriptResponseView> {
    let borrowed = state.borrow();
    if borrowed.phase != ScriptPhase::PostResponse {
        return Err(throw_type(
            ctx,
            "pm.response / res is only available in post-response scripts",
        ));
    }
    borrowed
        .response
        .clone()
        .ok_or_else(|| throw_type(ctx, "pm.response / res has no response in this phase"))
}

pub(crate) fn arg_str<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<String> {
    if val.is_symbol() {
        return Err(throw_type(ctx, "cannot convert Symbol to string"));
    }
    Coerced::<JsString<'js>>::from_js(ctx, val.clone())?.0.to_string_lossy()
}

pub(crate) fn js_to_bool<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> bool {
    Coerced::<bool>::from_js(ctx, val.clone()).is_ok_and(|c| c.0)
}

pub(crate) fn coerce_runtime_value<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> Result<String> {
    match value.type_of() {
        Type::Null | Type::Undefined | Type::Uninitialized => Ok(String::new()),
        Type::String => value
            .as_string()
            .ok_or_else(|| throw_type(ctx, "invalid string"))?
            .to_string_lossy(),
        Type::Bool | Type::Int | Type::Float | Type::BigInt => Coerced::<JsString<'js>>::from_js(ctx, value.clone())?
            .0
            .to_string_lossy(),
        Type::Symbol => Err(throw_type(ctx, "cannot store a Symbol in runtime variables")),
        Type::Function | Type::Constructor => {
            Err(throw_type(ctx, "cannot serialize a function into runtime variables"))
        }
        _ => {
            let Some(json) = js_to_json(ctx, value, 0)? else {
                return Err(throw_type(ctx, "value cannot be serialized to JSON"));
            };
            serde_json::to_string(&json).map_err(|err| throw_type(ctx, &err.to_string()))
        }
    }
}

pub(crate) fn set_runtime_var<'js>(ctx: &Ctx<'js>, state: &SharedState, key: &str, value: &Value<'js>) -> Result<()> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let text = coerce_runtime_value(ctx, value)?;
    let mut borrowed = state.borrow_mut();
    if let Err(msg) = borrowed.variables.runtime.try_set(trimmed, text.clone()) {
        return Err(throw_range(ctx, msg));
    }
    borrowed.mutations.push(RuntimeMutation::Set {
        key: trimmed.to_string(),
        value: text,
    });
    Ok(())
}

pub(crate) fn unset_runtime_var(state: &SharedState, key: &str) {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return;
    }
    let mut borrowed = state.borrow_mut();
    borrowed.variables.runtime.0.remove(trimmed);
    borrowed.mutations.push(RuntimeMutation::Unset {
        key: trimmed.to_string(),
    });
}

pub(crate) fn clear_runtime_vars(state: &SharedState) {
    let mut borrowed = state.borrow_mut();
    borrowed.variables.runtime.0.clear();
    borrowed.mutations.push(RuntimeMutation::ClearAll);
}

fn push_reversed_pairs(dst: &mut Vec<(String, String)>, slice: &[(String, String)]) {
    for (k, v) in slice.iter().rev() {
        dst.push((k.clone(), v.clone()));
    }
}

pub(crate) fn array_len<'js>(obj: &Object<'js>) -> usize {
    if let Some(arr) = obj.clone().into_array() {
        return arr.len();
    }
    match obj.get::<_, Value<'js>>("length") {
        Ok(val) => val.as_number().map_or(0, |n| usize::try_from(n as i64).unwrap_or(0)),
        Err(_) => 0,
    }
}

pub(crate) fn map_to_js_object<'js>(ctx: &Ctx<'js>, map: &BTreeMap<String, String>) -> Result<Object<'js>> {
    let obj = Object::new(ctx.clone())?;
    for (k, v) in map {
        obj.prop(
            k.as_str(),
            Property::from(v.as_str()).writable().enumerable().configurable(),
        )?;
    }
    Ok(obj)
}

pub(crate) fn json_to_js<'js>(ctx: &Ctx<'js>, value: &JsonValue) -> Result<Value<'js>> {
    let raw = serde_json::to_string(value).map_err(|err| throw_type(ctx, &err.to_string()))?;
    ctx.json_parse(raw)
}

pub(crate) fn js_to_json<'js>(ctx: &Ctx<'js>, value: &Value<'js>, depth: usize) -> Result<Option<JsonValue>> {
    let mut seen = HashSet::new();
    js_to_json_inner(ctx, value, depth, &mut seen)
}

fn js_to_json_inner<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    depth: usize,
    seen: &mut HashSet<Object<'js>>,
) -> Result<Option<JsonValue>> {
    if depth > MAX_JSON_DEPTH {
        return Err(throw_range(ctx, "object nesting depth exceeds limit"));
    }
    match value.type_of() {
        Type::Undefined | Type::Uninitialized | Type::Symbol | Type::Function | Type::Constructor => Ok(None),
        Type::Null => Ok(Some(JsonValue::Null)),
        Type::Bool => Ok(Some(JsonValue::Bool(value.as_bool().unwrap_or(false)))),
        Type::Int => Ok(Some(JsonValue::from(value.as_int().unwrap_or(0)))),
        Type::Float => {
            let n = value.as_float().unwrap_or(0.0);
            Ok(Some(
                serde_json::Number::from_f64(n).map_or(JsonValue::Null, JsonValue::Number),
            ))
        }
        Type::String => {
            let text = value
                .as_string()
                .ok_or_else(|| throw_type(ctx, "invalid string"))?
                .to_string_lossy()?;
            Ok(Some(JsonValue::String(text)))
        }
        Type::BigInt => Err(throw_type(ctx, "cannot convert BigInt to JSON")),
        _ => {
            let Some(obj) = value.as_object() else {
                return Ok(None);
            };
            if !seen.insert(obj.clone()) {
                return Err(throw_type(ctx, "converting circular structure to JSON"));
            }
            let out = if obj.is_array() {
                let arr_ref = Array::from_value(value.clone())?;
                let len = arr_ref.len();
                let mut arr = Vec::with_capacity(len.min(10_000));
                for idx in 0..len {
                    let elem: Value<'js> = arr_ref.get(idx)?;
                    let val = js_to_json_inner(ctx, &elem, depth + 1, seen)?.unwrap_or(JsonValue::Null);
                    arr.push(val);
                }
                Ok(Some(JsonValue::Array(arr)))
            } else {
                let mut map = Map::new();
                for key_res in obj.keys::<Atom<'js>>() {
                    let atom = key_res?;
                    let key_name = atom.to_string_lossy()?;
                    let val: Value<'js> = obj.get(atom)?;
                    if let Some(json_val) = js_to_json_inner(ctx, &val, depth + 1, seen)? {
                        map.insert(key_name, json_val);
                    }
                }
                Ok(Some(JsonValue::Object(map)))
            };
            seen.remove(obj);
            out
        }
    }
}

pub(crate) fn is_thenable<'js>(value: &Value<'js>) -> Result<bool> {
    if value.is_promise() {
        return Ok(true);
    }
    let Some(obj) = value.as_object() else {
        return Ok(false);
    };
    let then: Value<'js> = obj.get("then")?;
    Ok(then.is_function())
}

pub(crate) fn format_js_value<'js>(ctx: &Ctx<'js>, value: &Value<'js>, depth: usize, quote_strings: bool) -> String {
    if depth > 8 {
        return "…".to_string();
    }
    let mut seen = HashSet::new();
    format_js_value_seen(ctx, value, depth, quote_strings, &mut seen)
}

fn format_object<'js>(ctx: &Ctx<'js>, obj: &Object<'js>, depth: usize, seen: &mut HashSet<Object<'js>>) -> String {
    if !seen.insert(obj.clone()) {
        return "[Circular]".to_string();
    }
    let out = if obj.is_array() {
        let len = array_len(obj).min(100);
        let mut items = Vec::with_capacity(len);
        for i in 0..len {
            let item = obj
                .get::<_, Value<'js>>(u32::try_from(i).unwrap_or(u32::MAX))
                .unwrap_or_else(|_| Value::new_undefined(ctx.clone()));
            items.push(format_js_value_seen(ctx, &item, depth + 1, true, seen));
        }
        format!("[{}]", items.join(", "))
    } else if let Ok(Some(json)) = js_to_json_inner(ctx, obj.as_value(), depth, &mut seen.clone()) {
        serde_json::to_string(&json).unwrap_or_else(|_| "[Object]".to_string())
    } else if let Ok(str_val) = Coerced::<JsString<'js>>::from_js(ctx, obj.as_value().clone()) {
        str_val.0.to_string_lossy().unwrap_or_else(|_| "[Object]".to_string())
    } else {
        "[Object]".to_string()
    };
    seen.remove(obj);
    out
}

fn format_js_value_seen<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    depth: usize,
    quote_strings: bool,
    seen: &mut HashSet<Object<'js>>,
) -> String {
    if depth > 8 {
        return "…".to_string();
    }
    match value.type_of() {
        Type::Undefined | Type::Uninitialized => "undefined".to_string(),
        Type::Null => "null".to_string(),
        Type::Bool => value.as_bool().unwrap_or(false).to_string(),
        Type::Int => value.as_int().unwrap_or(0).to_string(),
        Type::Float => {
            let n = value.as_float().unwrap_or(0.0);
            if n.is_nan() {
                "NaN".to_string()
            } else if n.is_infinite() {
                if n.is_sign_negative() {
                    "-Infinity".to_string()
                } else {
                    "Infinity".to_string()
                }
            } else {
                Coerced::<JsString<'js>>::from_js(ctx, value.clone())
                    .and_then(|s| s.0.to_string_lossy())
                    .unwrap_or_else(|_| n.to_string())
            }
        }
        Type::String => {
            let text = value
                .as_string()
                .and_then(|s| s.to_string_lossy().ok())
                .unwrap_or_default();
            if quote_strings {
                serde_json::to_string(&text).unwrap_or(text)
            } else {
                text
            }
        }
        Type::BigInt => {
            let text = Coerced::<JsString<'js>>::from_js(ctx, value.clone())
                .and_then(|s| s.0.to_string_lossy())
                .unwrap_or_else(|_| "0".to_string());
            format!("{text}n")
        }
        Type::Symbol => {
            let desc = value
                .as_symbol()
                .and_then(|sym| sym.description().ok())
                .and_then(|d| d.as_string().and_then(|s| s.to_string_lossy().ok()))
                .unwrap_or_default();
            format!("Symbol({desc})")
        }
        Type::Function | Type::Constructor => "[Function]".to_string(),
        _ => {
            if let Some(obj) = value.as_object() {
                format_object(ctx, obj, depth, seen)
            } else {
                "undefined".to_string()
            }
        }
    }
}
