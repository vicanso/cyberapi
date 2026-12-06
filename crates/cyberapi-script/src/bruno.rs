//! Bruno compatibility globals: `bru`, `req`, and `res` (PostResponse only).

use crate::draft::{get_header, headers_map, remove_header, set_method, update_raw_body, upsert_header};
use crate::pm::parse_response_json_result;
use crate::state::{
    VarScope, arg_str, forbidden, js_to_json, json_to_js, map_to_js_object, require_post_phase, require_pre_phase,
    set_runtime_var, state_rc, unset_runtime_var,
};
use crate::web_globals::trap_set_next_request;
use boa_engine::object::ObjectInitializer;
use boa_engine::property::{Attribute, PropertyKey};
use boa_engine::{Context, JsArgs, JsNativeError, JsObject, JsResult, JsValue, NativeFunction, js_string};
use cyberapi_core::format;
use cyberapi_core::model::ContentType;

pub(crate) fn install(context: &mut Context) -> JsResult<()> {
    let bru = build_bru(context);
    let req = build_req(context);
    let res_get = NativeFunction::from_fn_ptr(res_getter).to_js_function(context.realm());

    context.register_global_property(js_string!("bru"), bru, Attribute::all())?;
    context.register_global_property(js_string!("req"), req, Attribute::all())?;
    context
        .global_object()
        .define_property_or_throw(
            js_string!("res"),
            boa_engine::property::PropertyDescriptor::builder()
                .get(res_get)
                .enumerable(true)
                .configurable(true),
            context,
        )
        .map(|_| ())
}

fn build_bru(context: &mut Context) -> JsObject {
    ObjectInitializer::new(context)
        .function(NativeFunction::from_fn_ptr(bru_get_var), js_string!("getVar"), 1)
        .function(NativeFunction::from_fn_ptr(bru_has_var), js_string!("hasVar"), 1)
        .function(NativeFunction::from_fn_ptr(bru_set_var), js_string!("setVar"), 2)
        .function(NativeFunction::from_fn_ptr(bru_delete_var), js_string!("deleteVar"), 1)
        .function(NativeFunction::from_fn_ptr(bru_get_env_var), js_string!("getEnvVar"), 1)
        .function(NativeFunction::from_fn_ptr(bru_set_env_var), js_string!("setEnvVar"), 2)
        .function(
            NativeFunction::from_fn_ptr(bru_delete_var),
            js_string!("deleteEnvVar"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(bru_get_env_name),
            js_string!("getEnvName"),
            0,
        )
        .function(
            NativeFunction::from_fn_ptr(bru_get_process_env),
            js_string!("getProcessEnv"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(bru_interpolate),
            js_string!("interpolate"),
            1,
        )
        .function(NativeFunction::from_fn_ptr(bru_sleep_trap), js_string!("sleep"), 1)
        .function(NativeFunction::from_fn_ptr(bru_send_trap), js_string!("sendRequest"), 1)
        .function(
            NativeFunction::from_fn_ptr(trap_set_next_request),
            js_string!("setNextRequest"),
            1,
        )
        .build()
}

fn bru_get_var(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let key = arg_str(args.get_or_undefined(0), context)?;
    let val = state_rc(context)?.borrow().get_var(VarScope::All, key.trim());
    Ok(val.map_or(JsValue::undefined(), |v| JsValue::from(js_string!(v.as_str()))))
}

fn bru_has_var(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let key = arg_str(args.get_or_undefined(0), context)?;
    let has = state_rc(context)?.borrow().get_var(VarScope::All, key.trim()).is_some();
    Ok(JsValue::from(has))
}

fn bru_set_var(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let key = arg_str(args.get_or_undefined(0), context)?;
    set_runtime_var(&key, args.get_or_undefined(1), context)?;
    Ok(JsValue::undefined())
}

fn bru_delete_var(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let key = arg_str(args.get_or_undefined(0), context)?;
    unset_runtime_var(&key, context)?;
    Ok(JsValue::undefined())
}

fn bru_get_env_var(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let key = arg_str(args.get_or_undefined(0), context)?;
    let val = state_rc(context)?.borrow().get_var(VarScope::Environment, key.trim());
    Ok(val.map_or(JsValue::undefined(), |v| JsValue::from(js_string!(v.as_str()))))
}

fn bru_set_env_var(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let key = arg_str(args.get_or_undefined(0), context)?;
    set_runtime_var(&key, args.get_or_undefined(1), context)?;
    Ok(JsValue::undefined())
}

fn bru_get_env_name(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let name = state_rc(context)?.borrow().variables.env_name.clone();
    Ok(JsValue::from(js_string!(name.as_str())))
}

fn bru_get_process_env(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::undefined())
}

fn bru_interpolate(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let text = arg_str(args.get_or_undefined(0), context)?;
    let rendered = state_rc(context)?
        .borrow_mut()
        .interpolate(&text)
        .map_err(|msg| JsNativeError::error().with_message(msg))?;
    Ok(JsValue::from(js_string!(rendered.as_str())))
}

fn bru_sleep_trap(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    Err(forbidden(
        "bru.sleep is disabled by CyberAPI's pure-computation sandbox",
    ))
}

fn bru_send_trap(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    Err(forbidden(
        "bru.sendRequest is disabled by CyberAPI's pure-computation sandbox",
    ))
}

fn build_req(context: &mut Context) -> JsObject {
    ObjectInitializer::new(context)
        .function(NativeFunction::from_fn_ptr(req_get_url), js_string!("getUrl"), 0)
        .function(NativeFunction::from_fn_ptr(req_set_url), js_string!("setUrl"), 1)
        .function(NativeFunction::from_fn_ptr(req_get_method), js_string!("getMethod"), 0)
        .function(NativeFunction::from_fn_ptr(req_set_method), js_string!("setMethod"), 1)
        .function(NativeFunction::from_fn_ptr(req_get_header), js_string!("getHeader"), 1)
        .function(
            NativeFunction::from_fn_ptr(req_get_headers),
            js_string!("getHeaders"),
            0,
        )
        .function(NativeFunction::from_fn_ptr(req_set_header), js_string!("setHeader"), 2)
        .function(
            NativeFunction::from_fn_ptr(req_set_headers),
            js_string!("setHeaders"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(req_delete_header),
            js_string!("deleteHeader"),
            1,
        )
        .function(NativeFunction::from_fn_ptr(req_get_body), js_string!("getBody"), 1)
        .function(NativeFunction::from_fn_ptr(req_set_body), js_string!("setBody"), 1)
        .function(
            NativeFunction::from_fn_ptr(req_get_auth_mode),
            js_string!("getAuthMode"),
            0,
        )
        .build()
}

fn req_get_url(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let uri = state_rc(context)?.borrow().draft.uri.clone();
    Ok(JsValue::from(js_string!(uri.as_str())))
}

fn req_set_url(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_pre_phase(context)?;
    let url = arg_str(args.get_or_undefined(0), context)?;
    state_rc(context)?.borrow_mut().draft.uri = url;
    Ok(JsValue::undefined())
}

fn req_get_method(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let m = state_rc(context)?.borrow().draft.method.as_str();
    Ok(JsValue::from(js_string!(m)))
}

fn req_set_method(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_pre_phase(context)?;
    let m = arg_str(args.get_or_undefined(0), context)?;
    set_method(&mut state_rc(context)?.borrow_mut().draft, &m).map_err(|msg| JsNativeError::typ().with_message(msg))?;
    Ok(JsValue::undefined())
}

fn req_get_header(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let name = arg_str(args.get_or_undefined(0), context)?;
    let found = get_header(&state_rc(context)?.borrow().draft, &name);
    Ok(found.map_or(JsValue::undefined(), |v| JsValue::from(js_string!(v.as_str()))))
}

fn req_get_headers(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let map = headers_map(&state_rc(context)?.borrow().draft);
    Ok(map_to_js_object(&map, context).into())
}

fn req_set_header(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_pre_phase(context)?;
    let name = arg_str(args.get_or_undefined(0), context)?;
    let val = arg_str(args.get_or_undefined(1), context)?;
    upsert_header(&mut state_rc(context)?.borrow_mut().draft, &name, &val);
    Ok(JsValue::undefined())
}

fn req_set_headers(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_pre_phase(context)?;
    let obj = args
        .get_or_undefined(0)
        .as_object()
        .ok_or_else(|| JsNativeError::typ().with_message("req.setHeaders expects an object"))?;
    let mut pairs = Vec::new();
    for key in obj.own_property_keys(context)? {
        if let PropertyKey::String(k_js) = key {
            let v_val = obj.get(k_js.clone(), context)?;
            pairs.push((k_js.to_std_string_escaped(), arg_str(&v_val, context)?));
        }
    }
    let rc = state_rc(context)?;
    let mut state = rc.borrow_mut();
    for (k, v) in pairs {
        upsert_header(&mut state.draft, &k, &v);
    }
    Ok(JsValue::undefined())
}

fn req_delete_header(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_pre_phase(context)?;
    let name = arg_str(args.get_or_undefined(0), context)?;
    remove_header(&mut state_rc(context)?.borrow_mut().draft, &name);
    Ok(JsValue::undefined())
}

fn req_get_body(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let raw_flag = args
        .get_or_undefined(0)
        .as_object()
        .and_then(|o| o.get(js_string!("raw"), context).ok())
        .and_then(|v| v.as_boolean())
        .unwrap_or(false);
    let (ct, body) = {
        let rc = state_rc(context)?;
        let d = &rc.borrow().draft;
        (d.content_type, d.body.clone())
    };
    if !raw_flag
        && ct == ContentType::Json
        && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&body)
    {
        return json_to_js(&parsed, context);
    }
    Ok(JsValue::from(js_string!(body.as_str())))
}

fn req_set_body(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_pre_phase(context)?;
    let arg = args.get_or_undefined(0);
    let (raw, make_json) = if arg.as_object().is_some() {
        let json = js_to_json(arg, context, 0)?
            .ok_or_else(|| JsNativeError::typ().with_message("cannot serialize body object"))?;
        (format::json(&json), true)
    } else {
        (arg_str(arg, context)?, false)
    };
    let rc = state_rc(context)?;
    let mut state = rc.borrow_mut();
    update_raw_body(&mut state.draft, raw).map_err(|msg| JsNativeError::typ().with_message(msg))?;
    if make_json {
        state.draft.content_type = ContentType::Json;
    }
    Ok(JsValue::undefined())
}

fn req_get_auth_mode(_: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(js_string!("inherit")))
}

fn res_getter(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let resp = require_post_phase(context)?;
    let mut headers_map_val = std::collections::BTreeMap::new();
    for (k, v) in &resp.headers {
        headers_map_val.insert(k.clone(), v.clone());
    }
    let headers_obj = map_to_js_object(&headers_map_val, context);
    let body_val = if resp.body_omitted_for_script {
        JsValue::undefined()
    } else if let Ok(json) = parse_response_json_result(context) {
        json_to_js(&json, context)?
    } else {
        let text = String::from_utf8_lossy(&resp.body);
        JsValue::from(js_string!(text.as_ref()))
    };

    Ok(ObjectInitializer::new(context)
        .property(
            js_string!("status"),
            resp.status,
            Attribute::READONLY | Attribute::ENUMERABLE,
        )
        .property(
            js_string!("statusText"),
            js_string!(resp.status_text.as_str()),
            Attribute::READONLY | Attribute::ENUMERABLE,
        )
        .property(
            js_string!("headers"),
            headers_obj,
            Attribute::READONLY | Attribute::ENUMERABLE,
        )
        .property(
            js_string!("body"),
            body_val,
            Attribute::READONLY | Attribute::ENUMERABLE,
        )
        .property(
            js_string!("responseTime"),
            resp.latency_ms as f64,
            Attribute::READONLY | Attribute::ENUMERABLE,
        )
        .function(NativeFunction::from_fn_ptr(res_get_status), js_string!("getStatus"), 0)
        .function(
            NativeFunction::from_fn_ptr(res_get_status_text),
            js_string!("getStatusText"),
            0,
        )
        .function(NativeFunction::from_fn_ptr(res_get_header), js_string!("getHeader"), 1)
        .function(
            NativeFunction::from_fn_ptr(res_get_headers),
            js_string!("getHeaders"),
            0,
        )
        .function(NativeFunction::from_fn_ptr(res_get_body), js_string!("getBody"), 0)
        .function(
            NativeFunction::from_fn_ptr(res_get_response_time),
            js_string!("getResponseTime"),
            0,
        )
        .build()
        .into())
}

fn res_get_status(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(require_post_phase(context)?.status))
}

fn res_get_status_text(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let text = require_post_phase(context)?.status_text;
    Ok(JsValue::from(js_string!(text.as_str())))
}

fn res_get_header(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let resp = require_post_phase(context)?;
    let name = arg_str(args.get_or_undefined(0), context)?;
    let found = resp
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(&name))
        .map(|(_, v)| v.as_str());
    Ok(found.map_or(JsValue::undefined(), |v| JsValue::from(js_string!(v))))
}

fn res_get_headers(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let resp = require_post_phase(context)?;
    let mut map = std::collections::BTreeMap::new();
    for (k, v) in resp.headers {
        map.insert(k, v);
    }
    Ok(map_to_js_object(&map, context).into())
}

fn res_get_body(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let resp = require_post_phase(context)?;
    if resp.body_omitted_for_script {
        return Err(JsNativeError::typ()
            .with_message("response body exceeds 2 MiB bridge script limit")
            .into());
    }
    if let Ok(json) = parse_response_json_result(context) {
        return json_to_js(&json, context);
    }
    let text = String::from_utf8_lossy(&resp.body);
    Ok(JsValue::from(js_string!(text.as_ref())))
}

fn res_get_response_time(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(require_post_phase(context)?.latency_ms as f64))
}
