//! A13: Boa ES module evaluation and template dispatch for project and folder
//! shared scripts (`shared_script`).

use crate::state::{FORBIDDEN_PREFIX, state_rc};
use crate::vm::classify_error;
use boa_engine::builtins::promise::PromiseState;
use boa_engine::module::{ModuleLoader, Referrer};
use boa_engine::property::PropertyKey;
use boa_engine::{Context, JsError, JsNativeError, JsObject, JsResult, JsValue, Module, Source, js_string};
use cyberapi_core::script::{
    MAX_SCRIPT_SOURCE_BYTES, ScriptError, ScriptErrorKind, ScriptLayer, ScriptScope, SharedTemplateCall,
    SharedTemplateOutcome,
};
use cyberapi_core::template::{self, NoFiles};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::rc::Rc;

const MAX_SHARED_ROUNDS: usize = 8;

/// Built-in sandbox/ECMAScript globals that a shared module must never clobber on `globalThis`.
fn is_protected_global(name: &str) -> bool {
    matches!(
        name,
        "pm" | "bru"
            | "CryptoJS"
            | "require"
            | "console"
            | "expect"
            | "test"
            | "globalThis"
            | "URL"
            | "URLSearchParams"
            | "atob"
            | "btoa"
            | "Object"
            | "Function"
            | "Array"
            | "String"
            | "Number"
            | "Boolean"
            | "Symbol"
            | "BigInt"
            | "Math"
            | "Date"
            | "RegExp"
            | "Error"
            | "TypeError"
            | "RangeError"
            | "SyntaxError"
            | "ReferenceError"
            | "URIError"
            | "EvalError"
            | "JSON"
            | "Map"
            | "Set"
            | "WeakMap"
            | "WeakSet"
            | "ArrayBuffer"
            | "DataView"
            | "Uint8Array"
            | "Promise"
            | "Reflect"
            | "Proxy"
            | "parseInt"
            | "parseFloat"
            | "isNaN"
            | "isFinite"
            | "encodeURI"
            | "encodeURIComponent"
            | "decodeURI"
            | "decodeURIComponent"
            | "Infinity"
            | "NaN"
            | "undefined"
            | "fetch"
            | "XMLHttpRequest"
            | "WebSocket"
            | "setTimeout"
            | "setInterval"
            | "setImmediate"
            | "eval"
            | "importScripts"
    )
}

/// Refuses all external ES `import` requests inside the pure-computation sandbox.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct NoExternalModuleLoader;

impl ModuleLoader for NoExternalModuleLoader {
    fn load_imported_module(
        self: Rc<Self>,
        _referrer: Referrer,
        _request: boa_engine::module::ModuleRequest,
        _context: &RefCell<&mut Context>,
    ) -> impl Future<Output = JsResult<Module>> {
        std::future::ready(Err(JsNativeError::typ()
            .with_message(format!(
                "{FORBIDDEN_PREFIX}import is disabled in CyberAPI's pure-computation sandbox; define shared functions directly in project or folder shared scripts"
            ))
            .into()))
    }
}

/// Callable and shadowed non-callable bindings exported across `Project -> folder` shared scripts.
#[derive(Debug, Default, Clone)]
pub(crate) struct SharedExports {
    callables: BTreeMap<String, (JsObject, ScriptScope)>,
    non_callables: BTreeSet<String>,
}

impl SharedExports {
    pub(crate) fn is_empty(&self) -> bool {
        self.callables.is_empty() && self.non_callables.is_empty()
    }
}

/// Evaluates `shared_layers` (`Project -> outer folder -> inner folder`) as isolated ES modules,
/// registering non-protected callable exports onto `globalThis` and returning the callable registry.
pub(crate) fn load_shared_layers(
    shared_layers: &[ScriptLayer],
    context: &mut Context,
) -> Result<SharedExports, Box<ScriptError>> {
    let mut exports = SharedExports::default();
    for layer in shared_layers {
        if layer.source.len() > MAX_SCRIPT_SOURCE_BYTES {
            return Err(Box::new(ScriptError {
                kind: ScriptErrorKind::TooLarge,
                scope: layer.scope.clone(),
                message: format!(
                    "shared script size ({} bytes) exceeds {} KiB limit",
                    layer.source.len(),
                    MAX_SCRIPT_SOURCE_BYTES / 1024
                ),
                line: None,
                column: None,
                stack: None,
            }));
        }
        if layer.source.trim().is_empty() {
            continue;
        }
        eval_shared_module(layer, &mut exports, context)?;
    }
    Ok(exports)
}

fn eval_shared_module(
    layer: &ScriptLayer,
    exports: &mut SharedExports,
    context: &mut Context,
) -> Result<(), Box<ScriptError>> {
    if let Ok(rc) = state_rc(context) {
        rc.borrow_mut().scope = layer.scope.clone();
    }
    let module = Module::parse(Source::from_bytes(layer.source.as_bytes()), None, context)
        .map_err(|err| Box::new(classify_error(&err, &layer.scope, context)))?;
    let promise = module.load_link_evaluate(context);
    context
        .run_jobs()
        .map_err(|err| Box::new(classify_error(&err, &layer.scope, context)))?;
    match promise.state() {
        PromiseState::Fulfilled(_) => {}
        PromiseState::Rejected(reason) => {
            let err = JsError::from_opaque(reason);
            return Err(Box::new(classify_error(&err, &layer.scope, context)));
        }
        PromiseState::Pending => {
            return Err(Box::new(ScriptError {
                kind: ScriptErrorKind::UncaughtException,
                scope: layer.scope.clone(),
                message: "shared script module did not settle synchronously (async module bodies are unsupported)"
                    .to_string(),
                line: None,
                column: None,
                stack: None,
            }));
        }
    }

    let namespace = module.namespace(context);
    let keys = namespace
        .own_property_keys(context)
        .map_err(|err| Box::new(classify_error(&err, &layer.scope, context)))?;
    for key in keys {
        let PropertyKey::String(key_js) = &key else {
            continue;
        };
        let name = key_js.to_std_string_escaped();
        if name == "default" {
            continue;
        }
        let val = namespace
            .get(key.clone(), context)
            .map_err(|err| Box::new(classify_error(&err, &layer.scope, context)))?;
        if let Some(obj) = val.as_object().filter(|obj| obj.is_callable()) {
            exports.non_callables.remove(&name);
            exports.callables.insert(name.clone(), (obj, layer.scope.clone()));
            if !is_protected_global(&name) {
                let _ = context
                    .global_object()
                    .set(js_string!(name.as_str()), val, false, context);
            }
        } else {
            exports.callables.remove(&name);
            exports.non_callables.insert(name.clone());
            if !is_protected_global(&name) {
                let _ = context
                    .global_object()
                    .delete_property_or_throw(js_string!(name.as_str()), context);
            }
        }
    }
    Ok(())
}

/// Invokes one exported shared-script function for template resolution, coercing return values:
/// string verbatim, `undefined` -> `""`, non-string -> `JSON.stringify(value)`.
pub(crate) fn call_shared_export(
    exports: &SharedExports,
    call: &SharedTemplateCall,
    context: &mut Context,
) -> SharedTemplateOutcome {
    let Some((func, scope)) = exports.callables.get(&call.name) else {
        if exports.non_callables.contains(&call.name) {
            return SharedTemplateOutcome::Failed(format!("shared script export '{}' is not a function", call.name));
        }
        return SharedTemplateOutcome::Unknown;
    };
    if let Ok(rc) = state_rc(context) {
        rc.borrow_mut().scope = scope.clone();
    }
    let js_args: Vec<JsValue> = call
        .args
        .iter()
        .map(|arg| JsValue::from(js_string!(arg.as_str())))
        .collect();
    let ret = match func.call(&JsValue::undefined(), &js_args, context) {
        Ok(val) => val,
        Err(err) => return SharedTemplateOutcome::Failed(classify_error(&err, scope, context).message),
    };
    coerce_template_return(&ret, scope, context)
}

fn coerce_template_return(val: &JsValue, scope: &ScriptScope, context: &mut Context) -> SharedTemplateOutcome {
    if let Some(s) = val.as_string() {
        return SharedTemplateOutcome::Value(s.to_std_string_escaped());
    }
    if val.is_undefined() {
        return SharedTemplateOutcome::Value(String::new());
    }
    let Ok(json_obj) = context.global_object().get(js_string!("JSON"), context) else {
        return SharedTemplateOutcome::Failed("JSON global unavailable".into());
    };
    let Some(json_obj) = json_obj.as_object() else {
        return SharedTemplateOutcome::Failed("JSON global is not an object".into());
    };
    let Ok(stringify_val) = json_obj.get(js_string!("stringify"), context) else {
        return SharedTemplateOutcome::Failed("JSON.stringify unavailable".into());
    };
    let Some(stringify_fn) = stringify_val.as_object().filter(|o| o.is_callable()) else {
        return SharedTemplateOutcome::Failed("JSON.stringify is not callable".into());
    };
    match stringify_fn.call(&JsValue::from(json_obj), std::slice::from_ref(val), context) {
        Ok(out) => {
            if let Some(s) = out.as_string() {
                SharedTemplateOutcome::Value(s.to_std_string_escaped())
            } else if out.is_undefined() {
                SharedTemplateOutcome::Value(String::new())
            } else {
                SharedTemplateOutcome::Value(out.display().to_string())
            }
        }
        Err(err) => SharedTemplateOutcome::Failed(classify_error(&err, scope, context).message),
    }
}

/// Evaluates `pm.variables.replaceIn(text)` inside an active `Context`, resolving
/// any shared-script template calls synchronously against `SharedExports`.
pub(crate) fn replace_in_with_shared(text: &str, context: &mut Context) -> JsResult<String> {
    let inputs = {
        let rc = state_rc(context)?;
        let mut borrowed = rc.borrow_mut();
        borrowed.interpolation_inputs()
    };
    let no_files = NoFiles("file reading templates are unavailable inside scripts");
    let exports = context.get_data::<Rc<SharedExports>>().cloned();
    let prev_scope = state_rc(context).ok().map(|rc| rc.borrow().scope.clone());

    if let Some(exports) = exports
        && !exports.is_empty()
    {
        for _ in 0..MAX_SHARED_ROUNDS {
            let pending = template::pending_shared_calls(&[text], &inputs, &no_files);
            if pending.is_empty() {
                break;
            }
            let mut unresolved = false;
            for call in pending {
                let outcome = call_shared_export(&exports, &call, context);
                if matches!(
                    outcome,
                    SharedTemplateOutcome::Unknown | SharedTemplateOutcome::Failed(_)
                ) {
                    unresolved = true;
                }
                inputs.shared.record(call, outcome);
            }
            if unresolved {
                break;
            }
        }
    }

    if let (Some(scope), Ok(rc)) = (prev_scope, state_rc(context)) {
        rc.borrow_mut().scope = scope;
    }

    template::render(text, &inputs, &no_files)
        .map_err(|err| JsNativeError::error().with_message(err.to_string()).into())
}
