//! A13: QuickJS ES module evaluation and template dispatch for project and folder
//! shared scripts (`shared_script`).

use crate::state::{SharedState, forbidden, throw_generic};
use crate::vm::{InterruptState, classify_error};
use cyberapi_core::script::{
    MAX_SCRIPT_SOURCE_BYTES, ScriptError, ScriptErrorKind, ScriptLayer, ScriptScope, SharedTemplateCall,
    SharedTemplateOutcome,
};
use cyberapi_core::template::{self, NoFiles};
use rquickjs::function::Args;
use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::module::Declared;
use rquickjs::object::Property;
use rquickjs::{Atom, Ctx, Error, Function, Module, Result, Value};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

const MAX_SHARED_ROUNDS: usize = 8;
const IMPORT_FORBIDDEN_MSG: &str = "import is disabled in CyberAPI's pure-computation sandbox; define shared functions directly in project or folder shared scripts";

/// Built-in sandbox/ECMAScript globals that a shared module must never clobber on `globalThis`.
fn is_protected_global(name: &str) -> bool {
    matches!(
        name,
        "pm" | "bru"
            | "insomnia"
            | "postman"
            | "CryptoJS"
            | "require"
            | "console"
            | "expect"
            | "test"
            | "req"
            | "res"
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
            | "SharedArrayBuffer"
            | "DataView"
            | "Int8Array"
            | "Uint8Array"
            | "Uint8ClampedArray"
            | "Int16Array"
            | "Uint16Array"
            | "Int32Array"
            | "Uint32Array"
            | "Float16Array"
            | "Float32Array"
            | "Float64Array"
            | "BigInt64Array"
            | "BigUint64Array"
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

impl Resolver for NoExternalModuleLoader {
    fn resolve<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        _base: &str,
        _name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> Result<String> {
        Err(forbidden(ctx, IMPORT_FORBIDDEN_MSG))
    }
}

impl Loader for NoExternalModuleLoader {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        _name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> Result<Module<'js, Declared>> {
        Err(forbidden(ctx, IMPORT_FORBIDDEN_MSG))
    }
}

/// Callable and shadowed non-callable bindings exported across `Project -> folder` shared scripts.
#[derive(Debug, Default)]
pub(crate) struct SharedExports<'js> {
    callables: BTreeMap<String, (Function<'js>, ScriptScope)>,
    non_callables: BTreeSet<String>,
}

pub(crate) type SharedExportsRef<'js> = Rc<RefCell<SharedExports<'js>>>;

impl<'js> SharedExports<'js> {
    pub(crate) fn is_empty(&self) -> bool {
        self.callables.is_empty() && self.non_callables.is_empty()
    }

    pub(crate) fn clear(&mut self) {
        self.callables.clear();
        self.non_callables.clear();
    }
}

/// Evaluates `shared_layers` (`Project -> outer folder -> inner folder`) as isolated ES modules,
/// registering non-protected callable exports onto `globalThis` and returning the callable registry.
pub(crate) fn load_shared_layers<'js>(
    ctx: &Ctx<'js>,
    shared_layers: &[ScriptLayer],
    state: &SharedState,
    interrupt: &InterruptState,
) -> std::result::Result<SharedExports<'js>, Box<ScriptError>> {
    let mut exports = SharedExports::default();
    for (idx, layer) in shared_layers.iter().enumerate() {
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
        eval_shared_module(ctx, idx, layer, &mut exports, state, interrupt)?;
    }
    Ok(exports)
}

fn eval_shared_module<'js>(
    ctx: &Ctx<'js>,
    idx: usize,
    layer: &ScriptLayer,
    exports: &mut SharedExports<'js>,
    state: &SharedState,
    interrupt: &InterruptState,
) -> std::result::Result<(), Box<ScriptError>> {
    state.borrow_mut().scope = layer.scope.clone();
    let module_name = format!("shared_{idx}.mjs");
    let declared = Module::declare(ctx.clone(), module_name, layer.source.as_bytes())
        .map_err(|err| Box::new(classify_error(ctx, err, &layer.scope, interrupt)))?;
    let (evaluated, promise) = declared
        .eval()
        .map_err(|err| Box::new(classify_error(ctx, err, &layer.scope, interrupt)))?;
    match promise.finish::<()>() {
        Ok(()) => {}
        Err(Error::WouldBlock) => {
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
        Err(err) => {
            return Err(Box::new(classify_error(ctx, err, &layer.scope, interrupt)));
        }
    }

    let namespace = evaluated
        .namespace()
        .map_err(|err| Box::new(classify_error(ctx, err, &layer.scope, interrupt)))?;
    let globals = ctx.globals();

    for key_res in namespace.keys::<Atom<'js>>() {
        let atom = key_res.map_err(|err| Box::new(classify_error(ctx, err, &layer.scope, interrupt)))?;
        let name = atom
            .to_string_lossy()
            .map_err(|err| Box::new(classify_error(ctx, err, &layer.scope, interrupt)))?;
        if name == "default" {
            continue;
        }
        let val: Value<'js> = namespace
            .get(atom)
            .map_err(|err| Box::new(classify_error(ctx, err, &layer.scope, interrupt)))?;
        if let Some(func) = val.clone().into_function() {
            exports.non_callables.remove(&name);
            exports.callables.insert(name.clone(), (func, layer.scope.clone()));
            if !is_protected_global(&name) {
                let _ = globals.prop(
                    name.as_str(),
                    Property::from(val).writable().enumerable().configurable(),
                );
            }
        } else {
            exports.callables.remove(&name);
            exports.non_callables.insert(name.clone());
            if !is_protected_global(&name) && globals.contains_key(name.as_str()).unwrap_or(false) {
                let _ = globals.remove(name.as_str());
            }
        }
    }
    Ok(())
}

/// Invokes one exported shared-script function for template resolution, coercing return values:
/// string verbatim, `undefined` -> `""`, non-string -> `JSON.stringify(value)`.
pub(crate) fn call_shared_export<'js>(
    ctx: &Ctx<'js>,
    exports: &SharedExports<'js>,
    call: &SharedTemplateCall,
    state: &SharedState,
    interrupt: &InterruptState,
) -> SharedTemplateOutcome {
    let Some((func, scope)) = exports.callables.get(&call.name) else {
        if exports.non_callables.contains(&call.name) {
            return SharedTemplateOutcome::Failed(format!("shared script export '{}' is not a function", call.name));
        }
        return SharedTemplateOutcome::Unknown;
    };
    state.borrow_mut().scope = scope.clone();

    let mut args = Args::new(ctx.clone(), call.args.len());
    for arg in &call.args {
        if let Err(err) = args.push_arg(arg.as_str()) {
            return SharedTemplateOutcome::Failed(classify_error(ctx, err, scope, interrupt).message);
        }
    }

    let ret: Value<'js> = match func.call_arg(args) {
        Ok(val) => val,
        Err(err) => return SharedTemplateOutcome::Failed(classify_error(ctx, err, scope, interrupt).message),
    };
    coerce_template_return(ctx, &ret, scope, interrupt)
}

fn coerce_template_return<'js>(
    ctx: &Ctx<'js>,
    val: &Value<'js>,
    scope: &ScriptScope,
    interrupt: &InterruptState,
) -> SharedTemplateOutcome {
    if let Some(s) = val.as_string() {
        return match s.to_string_lossy() {
            Ok(text) => SharedTemplateOutcome::Value(text),
            Err(err) => SharedTemplateOutcome::Failed(classify_error(ctx, err, scope, interrupt).message),
        };
    }
    if val.is_undefined() {
        return SharedTemplateOutcome::Value(String::new());
    }
    match ctx.json_stringify(val.clone()) {
        Ok(Some(out)) => match out.to_string_lossy() {
            Ok(text) => SharedTemplateOutcome::Value(text),
            Err(err) => SharedTemplateOutcome::Failed(classify_error(ctx, err, scope, interrupt).message),
        },
        Ok(None) => SharedTemplateOutcome::Value(String::new()),
        Err(err) => SharedTemplateOutcome::Failed(classify_error(ctx, err, scope, interrupt).message),
    }
}

/// Evaluates `pm.variables.replaceIn(text)` inside an active QuickJS `Ctx`, resolving
/// any shared-script template calls synchronously against `SharedExports`.
pub(crate) fn replace_in_with_shared<'js>(
    ctx: &Ctx<'js>,
    state: &SharedState,
    shared: &SharedExportsRef<'js>,
    text: &str,
) -> Result<String> {
    let inputs = state.borrow_mut().interpolation_inputs();
    let no_files = NoFiles("file reading templates are unavailable inside scripts");
    let prev_scope = state.borrow().scope.clone();
    let dummy_interrupt = InterruptState::default();

    let exports = shared.borrow();
    if !exports.is_empty() {
        for _ in 0..MAX_SHARED_ROUNDS {
            let pending = template::pending_shared_calls(&[text], &inputs, &no_files);
            if pending.is_empty() {
                break;
            }
            let mut unresolved = false;
            for call in pending {
                let outcome = call_shared_export(ctx, &exports, &call, state, &dummy_interrupt);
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
    drop(exports);
    state.borrow_mut().scope = prev_scope;

    template::render(text, &inputs, &no_files).map_err(|err| throw_generic(ctx, &err.to_string()))
}
