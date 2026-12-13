//! Standard Web/sandbox globals: `console`, `atob`/`btoa`, `CryptoJS`,
//! `require('crypto-js')`, `URL`/`URLSearchParams`, and explicit traps for
//! forbidden network/navigation APIs.

use crate::crypto_js::build_crypto_js;
use crate::lazy::define_lazy_global;
use crate::state::{arg_str, forbidden, format_js_value, state_rc};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{Context, JsArgs, JsNativeError, JsResult, JsValue, NativeFunction, js_string};
use cyberapi_core::script::ScriptLogLevel;

pub(crate) fn install(context: &mut Context) -> JsResult<()> {
    define_lazy_global("console", build_console, context)?;
    context.register_global_builtin_callable(js_string!("atob"), 1, NativeFunction::from_fn_ptr(js_atob))?;
    context.register_global_builtin_callable(js_string!("btoa"), 1, NativeFunction::from_fn_ptr(js_btoa))?;

    define_lazy_global("CryptoJS", |ctx| Ok(build_crypto_js(ctx).into()), context)?;
    context.register_global_builtin_callable(js_string!("require"), 1, NativeFunction::from_fn_ptr(js_require))?;

    crate::url_globals::install(context)?;
    install_forbidden_traps(context)
}

fn build_console(context: &mut Context) -> JsResult<JsValue> {
    let console = ObjectInitializer::new(context)
        .function(NativeFunction::from_fn_ptr(console_log), js_string!("log"), 0)
        .function(NativeFunction::from_fn_ptr(console_info), js_string!("info"), 0)
        .function(NativeFunction::from_fn_ptr(console_warn), js_string!("warn"), 0)
        .function(NativeFunction::from_fn_ptr(console_error), js_string!("error"), 0)
        .function(NativeFunction::from_fn_ptr(console_debug), js_string!("debug"), 0)
        .build();
    Ok(console.into())
}

fn log_args(level: ScriptLogLevel, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let parts: Vec<String> = args.iter().map(|arg| format_js_value(arg, context, 0, false)).collect();
    let msg = parts.join(" ");
    let rc = state_rc(context)?;
    rc.borrow_mut().push_log(level, msg);
    Ok(JsValue::undefined())
}

fn console_log(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    log_args(ScriptLogLevel::Log, args, context)
}

fn console_info(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    log_args(ScriptLogLevel::Info, args, context)
}

fn console_warn(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    log_args(ScriptLogLevel::Warn, args, context)
}

fn console_error(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    log_args(ScriptLogLevel::Error, args, context)
}

fn console_debug(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    log_args(ScriptLogLevel::Debug, args, context)
}

fn js_btoa(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let text = arg_str(args.get_or_undefined(0), context)?;
    let mut bytes = Vec::with_capacity(text.len());
    for ch in text.chars() {
        let code = ch as u32;
        if code > 0xff {
            return Err(JsNativeError::typ()
                .with_message("btoa failed: string contains characters outside Latin1 range")
                .into());
        }
        bytes.push(code as u8);
    }
    let encoded = STANDARD.encode(bytes);
    Ok(JsValue::from(js_string!(encoded.as_str())))
}

fn js_atob(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let text = arg_str(args.get_or_undefined(0), context)?;
    let cleaned: String = text.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let bytes = STANDARD
        .decode(cleaned.as_bytes())
        .map_err(|err| JsNativeError::typ().with_message(format!("atob failed: {err}")))?;
    let out: String = bytes.into_iter().map(char::from).collect();
    Ok(JsValue::from(js_string!(out.as_str())))
}

fn js_require(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let name = arg_str(args.get_or_undefined(0), context)?;
    if name == "crypto-js" {
        return context.global_object().get(js_string!("CryptoJS"), context);
    }
    Err(forbidden(format!(
        "require('{name}') is not supported; built-in CryptoJS, URL, and atob/btoa are already available"
    )))
}

fn install_forbidden_traps(context: &mut Context) -> JsResult<()> {
    for (name, fn_ptr) in [
        (
            "fetch",
            trap_network as fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>,
        ),
        ("XMLHttpRequest", trap_network),
        ("WebSocket", trap_network),
    ] {
        let f = NativeFunction::from_fn_ptr(fn_ptr).to_js_function(context.realm());
        context.register_global_property(js_string!(name), f, Attribute::all())?;
    }
    define_lazy_global("postman", build_postman, context)
}

fn build_postman(context: &mut Context) -> JsResult<JsValue> {
    let postman = ObjectInitializer::new(context)
        .function(
            NativeFunction::from_fn_ptr(trap_set_next_request),
            js_string!("setNextRequest"),
            1,
        )
        .build();
    Ok(postman.into())
}

fn trap_network(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    Err(forbidden(
        "network APIs (fetch / XMLHttpRequest / WebSocket) are disabled in CyberAPI's pure-computation sandbox",
    ))
}

pub(crate) fn trap_set_next_request(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    Err(forbidden(
        "setNextRequest is not supported; CyberAPI runs folders and collections in tree order",
    ))
}
