//! Postman/Insomnia `pm.*` global API (`pm.variables`, `pm.environment`,
//! `pm.collectionVariables`, `pm.globals`, `pm.request`, `pm.cookies`,
//! `pm.response`, `pm.info`, `pm.test`, `pm.expect`) and disabled call traps.

use crate::expect::{build_response_to, js_pm_expect, js_pm_test};
use crate::pm_request::build_request;
use crate::state::{
    VarScope, arg_str, clear_runtime_vars, forbidden, json_to_js, map_to_js_object, require_post_phase,
    set_runtime_var, state_rc, unset_runtime_var,
};
use crate::web_globals::trap_set_next_request;
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{Context, JsArgs, JsNativeError, JsObject, JsResult, JsValue, NativeFunction, js_string};
use serde_json::Value;

pub(crate) fn install(context: &mut Context) -> JsResult<()> {
    let variables = build_var_bag(VarScope::All, context);
    let environment = build_var_bag(VarScope::Environment, context);
    let collection_vars = build_var_bag(VarScope::Collection, context);
    let globals = build_var_bag(VarScope::Collection, context);
    let cookies = build_cookies(context);
    let request = build_request(context);
    let info = build_info(context)?;
    let execution = ObjectInitializer::new(context)
        .function(
            NativeFunction::from_fn_ptr(trap_set_next_request),
            js_string!("setNextRequest"),
            1,
        )
        .build();

    let resp_get = NativeFunction::from_fn_ptr(pm_response_getter).to_js_function(context.realm());

    let pm = ObjectInitializer::new(context)
        .property(js_string!("variables"), variables, Attribute::all())
        .property(js_string!("environment"), environment, Attribute::all())
        .property(js_string!("collectionVariables"), collection_vars, Attribute::all())
        .property(js_string!("globals"), globals, Attribute::all())
        .property(js_string!("cookies"), cookies, Attribute::all())
        .property(js_string!("request"), request, Attribute::all())
        .property(js_string!("info"), info, Attribute::all())
        .property(js_string!("execution"), execution, Attribute::all())
        .accessor(
            js_string!("response"),
            Some(resp_get),
            None,
            Attribute::CONFIGURABLE | Attribute::ENUMERABLE,
        )
        .function(NativeFunction::from_fn_ptr(js_pm_test), js_string!("test"), 2)
        .function(NativeFunction::from_fn_ptr(js_pm_expect), js_string!("expect"), 2)
        .function(
            NativeFunction::from_fn_ptr(trap_send_request),
            js_string!("sendRequest"),
            2,
        )
        .build();

    context.register_global_property(js_string!("pm"), pm.clone(), Attribute::all())?;
    context.register_global_property(js_string!("insomnia"), pm, Attribute::all())?;
    context.register_global_builtin_callable(js_string!("test"), 2, NativeFunction::from_fn_ptr(js_pm_test))?;
    context.register_global_builtin_callable(js_string!("expect"), 2, NativeFunction::from_fn_ptr(js_pm_expect))
}

fn scope_code(scope: VarScope) -> u8 {
    match scope {
        VarScope::All => 0,
        VarScope::Environment => 1,
        VarScope::Collection => 2,
    }
}

fn scope_from_code(code: u8) -> Option<VarScope> {
    match code {
        0 => Some(VarScope::All),
        1 => Some(VarScope::Environment),
        2 => Some(VarScope::Collection),
        _ => None,
    }
}

fn trap_send_request(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    Err(forbidden(
        "pm.sendRequest is disabled by CyberAPI's pure-computation sandbox; extract variables and chain requests in a Runner",
    ))
}

fn build_var_bag(scope: VarScope, context: &mut Context) -> JsObject {
    let mut init = ObjectInitializer::with_native_data(scope_code(scope), context);
    init.function(NativeFunction::from_fn_ptr(bag_get), js_string!("get"), 1)
        .function(NativeFunction::from_fn_ptr(bag_has), js_string!("has"), 1)
        .function(NativeFunction::from_fn_ptr(bag_set), js_string!("set"), 2)
        .function(NativeFunction::from_fn_ptr(bag_unset), js_string!("unset"), 1)
        .function(NativeFunction::from_fn_ptr(bag_clear), js_string!("clear"), 0)
        .function(NativeFunction::from_fn_ptr(bag_to_object), js_string!("toObject"), 0)
        .function(NativeFunction::from_fn_ptr(bag_replace_in), js_string!("replaceIn"), 1);
    if scope == VarScope::Environment {
        let name_get = NativeFunction::from_fn_ptr(env_name_getter).to_js_function(init.context().realm());
        init.accessor(
            js_string!("name"),
            Some(name_get),
            None,
            Attribute::CONFIGURABLE | Attribute::ENUMERABLE,
        );
    }
    init.build()
}

fn bag_scope(this: &JsValue) -> JsResult<VarScope> {
    let obj = this
        .as_object()
        .ok_or_else(|| JsNativeError::typ().with_message("invalid variable scope"))?;
    obj.downcast_ref::<u8>()
        .map(|v| *v)
        .and_then(scope_from_code)
        .ok_or_else(|| JsNativeError::typ().with_message("invalid variable scope").into())
}

fn env_name_getter(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let rc = state_rc(context)?;
    let name = rc.borrow().variables.env_name.clone();
    Ok(JsValue::from(js_string!(name.as_str())))
}

fn bag_get(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let scope = bag_scope(this)?;
    let key = arg_str(args.get_or_undefined(0), context)?;
    let rc = state_rc(context)?;
    let val = rc.borrow().get_var(scope, key.trim());
    Ok(val.map_or(JsValue::undefined(), |v| JsValue::from(js_string!(v.as_str()))))
}

fn bag_has(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let scope = bag_scope(this)?;
    let key = arg_str(args.get_or_undefined(0), context)?;
    let rc = state_rc(context)?;
    let found = rc.borrow().get_var(scope, key.trim()).is_some();
    Ok(JsValue::from(found))
}

fn bag_set(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let key = arg_str(args.get_or_undefined(0), context)?;
    set_runtime_var(&key, args.get_or_undefined(1), context)?;
    Ok(JsValue::undefined())
}

fn bag_unset(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let key = arg_str(args.get_or_undefined(0), context)?;
    unset_runtime_var(&key, context)?;
    Ok(JsValue::undefined())
}

fn bag_clear(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    clear_runtime_vars(context)?;
    Ok(JsValue::undefined())
}

fn bag_to_object(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let scope = bag_scope(this)?;
    let map = state_rc(context)?.borrow().to_object_map(scope);
    Ok(map_to_js_object(&map, context).into())
}

fn bag_replace_in(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let text = arg_str(args.get_or_undefined(0), context)?;
    let rendered = state_rc(context)?
        .borrow_mut()
        .interpolate(&text)
        .map_err(|msg| JsNativeError::error().with_message(msg))?;
    Ok(JsValue::from(js_string!(rendered.as_str())))
}

fn build_cookies(context: &mut Context) -> JsObject {
    ObjectInitializer::new(context)
        .function(NativeFunction::from_fn_ptr(cookies_get), js_string!("get"), 1)
        .function(NativeFunction::from_fn_ptr(cookies_has), js_string!("has"), 1)
        .function(
            NativeFunction::from_fn_ptr(cookies_to_object),
            js_string!("toObject"),
            0,
        )
        .function(NativeFunction::from_fn_ptr(cookies_jar_trap), js_string!("jar"), 0)
        .build()
}

fn cookies_get(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let name = arg_str(args.get_or_undefined(0), context)?;
    let rc = state_rc(context)?;
    let state = rc.borrow();
    Ok(state
        .cookies
        .get(&name)
        .map_or(JsValue::undefined(), |v| JsValue::from(js_string!(v.as_str()))))
}

fn cookies_has(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let name = arg_str(args.get_or_undefined(0), context)?;
    let rc = state_rc(context)?;
    let has = rc.borrow().cookies.contains_key(&name);
    Ok(JsValue::from(has))
}

fn cookies_to_object(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let map = state_rc(context)?.borrow().cookies.clone();
    Ok(map_to_js_object(&map, context).into())
}

fn cookies_jar_trap(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    Err(forbidden(
        "pm.cookies.jar is disabled; use pm.request.headers or server Set-Cookie headers",
    ))
}

fn build_info(context: &mut Context) -> JsResult<JsObject> {
    let info = state_rc(context)?.borrow().info.clone();
    Ok(ObjectInitializer::new(context)
        .property(
            js_string!("eventName"),
            js_string!(info.event_name.as_str()),
            Attribute::READONLY,
        )
        .property(
            js_string!("requestName"),
            js_string!(info.request_name.as_str()),
            Attribute::READONLY,
        )
        .property(
            js_string!("requestId"),
            js_string!(info.request_id.as_str()),
            Attribute::READONLY,
        )
        .property(js_string!("iteration"), info.iteration, Attribute::READONLY)
        .property(js_string!("iterationCount"), info.iteration_count, Attribute::READONLY)
        .build())
}

fn pm_response_getter(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let resp = require_post_phase(context)?;
    let headers_obj = ObjectInitializer::new(context)
        .function(NativeFunction::from_fn_ptr(resp_hdr_get), js_string!("get"), 1)
        .function(NativeFunction::from_fn_ptr(resp_hdr_has), js_string!("has"), 2)
        .function(
            NativeFunction::from_fn_ptr(resp_hdr_to_object),
            js_string!("toObject"),
            0,
        )
        .function(NativeFunction::from_fn_ptr(resp_hdr_each), js_string!("each"), 1)
        .build();

    let obj = ObjectInitializer::new(context)
        .property(
            js_string!("code"),
            resp.status,
            Attribute::READONLY | Attribute::ENUMERABLE,
        )
        .property(
            js_string!("status"),
            js_string!(resp.status_text.as_str()),
            Attribute::READONLY | Attribute::ENUMERABLE,
        )
        .property(
            js_string!("responseTime"),
            resp.latency_ms as f64,
            Attribute::READONLY | Attribute::ENUMERABLE,
        )
        .property(
            js_string!("responseSize"),
            resp.body_size as f64,
            Attribute::READONLY | Attribute::ENUMERABLE,
        )
        .property(
            js_string!("headers"),
            headers_obj,
            Attribute::READONLY | Attribute::ENUMERABLE,
        )
        .function(NativeFunction::from_fn_ptr(resp_text), js_string!("text"), 0)
        .function(NativeFunction::from_fn_ptr(resp_json), js_string!("json"), 0)
        .build();

    let to_chain = build_response_to(JsValue::from(obj.clone()), context);
    obj.set(js_string!("to"), to_chain, false, context)?;
    Ok(obj.into())
}

fn resp_hdr_get(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let resp = require_post_phase(context)?;
    let name = arg_str(args.get_or_undefined(0), context)?;
    let found = resp
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(&name))
        .map(|(_, v)| v.as_str());
    Ok(found.map_or(JsValue::undefined(), |v| JsValue::from(js_string!(v))))
}

fn resp_hdr_has(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let resp = require_post_phase(context)?;
    let name = arg_str(args.get_or_undefined(0), context)?;
    let expected = args
        .get(1)
        .filter(|v| !v.is_undefined() && !v.is_null())
        .map(|v| arg_str(v, context))
        .transpose()?;
    let found = resp
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(&name))
        .map(|(_, v)| v.as_str());
    let ok = match (found, expected) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(actual), Some(exp)) => actual == exp,
    };
    Ok(JsValue::from(ok))
}

fn resp_hdr_to_object(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let resp = require_post_phase(context)?;
    let mut map = std::collections::BTreeMap::new();
    for (k, v) in resp.headers {
        map.insert(k, v);
    }
    Ok(map_to_js_object(&map, context).into())
}

fn resp_hdr_each(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let resp = require_post_phase(context)?;
    let cb = args
        .get_or_undefined(0)
        .as_callable()
        .ok_or_else(|| JsNativeError::typ().with_message("each requires a callback function"))?;
    for (k, v) in resp.headers {
        let entry = ObjectInitializer::new(context)
            .property(js_string!("key"), js_string!(k.as_str()), Attribute::all())
            .property(js_string!("value"), js_string!(v.as_str()), Attribute::all())
            .build();
        cb.call(&JsValue::undefined(), &[entry.into()], context)?;
    }
    Ok(JsValue::undefined())
}

pub(crate) fn resp_text(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let resp = require_post_phase(context)?;
    if resp.body_omitted_for_script {
        return Err(JsNativeError::typ()
            .with_message("response body exceeds 2 MiB bridge script limit")
            .into());
    }
    let text = String::from_utf8_lossy(&resp.body);
    Ok(JsValue::from(js_string!(text.as_ref())))
}

pub(crate) fn parse_response_json_result(context: &mut Context) -> JsResult<Value> {
    let rc = state_rc(context)?;
    {
        let state = rc.borrow();
        if let Some(cached) = &state.cached_response_json {
            return match cached {
                Ok(v) => Ok(v.clone()),
                Err(msg) => Err(JsNativeError::syntax().with_message(msg.clone()).into()),
            };
        }
    }
    let resp = require_post_phase(context)?;
    if resp.body_omitted_for_script {
        return Err(JsNativeError::typ()
            .with_message("response body exceeds 2 MiB bridge script limit")
            .into());
    }
    let parsed: Result<Value, String> = serde_json::from_slice(&resp.body).map_err(|err| err.to_string());
    rc.borrow_mut().cached_response_json = Some(parsed.clone());
    match parsed {
        Ok(val) => Ok(val),
        Err(msg) => Err(JsNativeError::syntax().with_message(msg).into()),
    }
}

fn resp_json(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let val = parse_response_json_result(context)?;
    json_to_js(&val, context)
}
