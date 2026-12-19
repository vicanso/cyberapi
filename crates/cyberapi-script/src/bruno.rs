//! Bruno compatibility globals: `bru`, `req`, and `res` (PostResponse only).

use crate::draft::{get_header, headers_map, remove_header, set_method, update_raw_body, upsert_header};
use crate::lazy::define_lazy_global;
use crate::pm::parse_response_json_result;
use crate::shared::{SharedExportsRef, replace_in_with_shared};
use crate::state::{
    SharedState, VarScope, arg_str, forbidden, js_to_json, json_to_js, map_to_js_object, require_post_phase,
    require_pre_phase, set_runtime_var, throw_type, unset_runtime_var,
};
use crate::web_globals::trap_set_next_request;
use cyberapi_core::format;
use cyberapi_core::model::ContentType;
use rquickjs::function::Opt;
use rquickjs::object::{Accessor, Property};
use rquickjs::{Atom, Ctx, Function, Object, Result, Value};
use std::collections::BTreeMap;

pub(crate) fn install<'js>(ctx: &Ctx<'js>, state: &SharedState, shared: &SharedExportsRef<'js>) -> Result<()> {
    let st_bru = state.clone();
    let sh_bru = shared.clone();
    define_lazy_global(ctx, "bru", move |c| {
        build_bru(c, &st_bru, &sh_bru).map(Object::into_value)
    })?;

    let st_req = state.clone();
    define_lazy_global(ctx, "req", move |c| build_req(c, &st_req).map(Object::into_value))?;

    let st_res = state.clone();
    ctx.globals().prop(
        "res",
        Accessor::from(move |c: Ctx<'js>| res_getter(&c, &st_res))
            .enumerable()
            .configurable(),
    )
}

fn build_bru<'js>(ctx: &Ctx<'js>, state: &SharedState, shared: &SharedExportsRef<'js>) -> Result<Object<'js>> {
    let bru = Object::new(ctx.clone())?;

    let st = state.clone();
    bru.set(
        "getVar",
        Function::new(ctx.clone(), move |c: Ctx<'js>, key: Opt<Value<'js>>| {
            let val = key.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
            let k = arg_str(&c, &val)?;
            match st.borrow().get_var(VarScope::All, k.trim()) {
                Some(v) => rquickjs::String::from_str(c, &v).map(rquickjs::String::into_value),
                None => Ok(Value::new_undefined(c)),
            }
        })?
        .with_length(1)?,
    )?;

    let st = state.clone();
    bru.set(
        "hasVar",
        Function::new(ctx.clone(), move |c: Ctx<'js>, key: Opt<Value<'js>>| {
            let val = key.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
            let k = arg_str(&c, &val)?;
            Ok::<_, rquickjs::Error>(st.borrow().get_var(VarScope::All, k.trim()).is_some())
        })?
        .with_length(1)?,
    )?;

    let st = state.clone();
    bru.set(
        "setVar",
        Function::new(
            ctx.clone(),
            move |c: Ctx<'js>, key: Opt<Value<'js>>, val: Opt<Value<'js>>| {
                let k_val = key.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
                let v_val = val.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
                let k = arg_str(&c, &k_val)?;
                set_runtime_var(&c, &st, &k, &v_val)
            },
        )?
        .with_length(2)?,
    )?;

    let st = state.clone();
    let delete_var = Function::new(ctx.clone(), move |c: Ctx<'js>, key: Opt<Value<'js>>| {
        let val = key.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
        let k = arg_str(&c, &val)?;
        unset_runtime_var(&st, &k);
        Ok::<_, rquickjs::Error>(())
    })?
    .with_length(1)?;
    bru.set("deleteVar", delete_var.clone())?;
    bru.set("deleteEnvVar", delete_var)?;

    let st = state.clone();
    bru.set(
        "getEnvVar",
        Function::new(ctx.clone(), move |c: Ctx<'js>, key: Opt<Value<'js>>| {
            let val = key.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
            let k = arg_str(&c, &val)?;
            match st.borrow().get_var(VarScope::Environment, k.trim()) {
                Some(v) => rquickjs::String::from_str(c, &v).map(rquickjs::String::into_value),
                None => Ok(Value::new_undefined(c)),
            }
        })?
        .with_length(1)?,
    )?;

    let st = state.clone();
    bru.set(
        "setEnvVar",
        Function::new(
            ctx.clone(),
            move |c: Ctx<'js>, key: Opt<Value<'js>>, val: Opt<Value<'js>>| {
                let k_val = key.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
                let v_val = val.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
                let k = arg_str(&c, &k_val)?;
                set_runtime_var(&c, &st, &k, &v_val)
            },
        )?
        .with_length(2)?,
    )?;

    let st = state.clone();
    bru.set(
        "getEnvName",
        Function::new(ctx.clone(), move || st.borrow().variables.env_name.clone())?.with_length(0)?,
    )?;

    bru.set(
        "getProcessEnv",
        Function::new(ctx.clone(), |c: Ctx<'js>| Value::new_undefined(c))?.with_length(1)?,
    )?;

    let st = state.clone();
    let sh = shared.clone();
    bru.set(
        "interpolate",
        Function::new(ctx.clone(), move |c: Ctx<'js>, arg: Opt<Value<'js>>| {
            let val = arg.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
            let text = arg_str(&c, &val)?;
            replace_in_with_shared(&c, &st, &sh, &text)
        })?
        .with_length(1)?,
    )?;

    bru.set(
        "sleep",
        Function::new(ctx.clone(), |c: Ctx<'js>| -> Result<Value<'js>> {
            Err(forbidden(
                &c,
                "bru.sleep is disabled by CyberAPI's pure-computation sandbox",
            ))
        })?
        .with_length(1)?,
    )?;
    bru.set(
        "sendRequest",
        Function::new(ctx.clone(), |c: Ctx<'js>| -> Result<Value<'js>> {
            Err(forbidden(
                &c,
                "bru.sendRequest is disabled by CyberAPI's pure-computation sandbox",
            ))
        })?
        .with_length(1)?,
    )?;
    bru.set(
        "setNextRequest",
        Function::new(ctx.clone(), trap_set_next_request)?.with_length(1)?,
    )?;

    Ok(bru)
}

fn build_req<'js>(ctx: &Ctx<'js>, state: &SharedState) -> Result<Object<'js>> {
    let req = Object::new(ctx.clone())?;

    let st = state.clone();
    req.set(
        "getUrl",
        Function::new(ctx.clone(), move || st.borrow().draft.uri.clone())?.with_length(0)?,
    )?;

    let st = state.clone();
    req.set(
        "setUrl",
        Function::new(ctx.clone(), move |c: Ctx<'js>, arg: Opt<Value<'js>>| {
            require_pre_phase(&c, &st)?;
            let val = arg.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
            st.borrow_mut().draft.uri = arg_str(&c, &val)?;
            Ok::<_, rquickjs::Error>(())
        })?
        .with_length(1)?,
    )?;

    let st = state.clone();
    req.set(
        "getMethod",
        Function::new(ctx.clone(), move || st.borrow().draft.method.as_str().to_string())?.with_length(0)?,
    )?;

    let st = state.clone();
    req.set(
        "setMethod",
        Function::new(ctx.clone(), move |c: Ctx<'js>, arg: Opt<Value<'js>>| {
            require_pre_phase(&c, &st)?;
            let val = arg.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
            let m = arg_str(&c, &val)?;
            set_method(&mut st.borrow_mut().draft, &m).map_err(|msg| throw_type(&c, msg))
        })?
        .with_length(1)?,
    )?;

    let st = state.clone();
    req.set(
        "getHeader",
        Function::new(ctx.clone(), move |c: Ctx<'js>, arg: Opt<Value<'js>>| {
            let val = arg.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
            let name = arg_str(&c, &val)?;
            match get_header(&st.borrow().draft, &name) {
                Some(v) => rquickjs::String::from_str(c, &v).map(rquickjs::String::into_value),
                None => Ok(Value::new_undefined(c)),
            }
        })?
        .with_length(1)?,
    )?;

    let st = state.clone();
    req.set(
        "getHeaders",
        Function::new(ctx.clone(), move |c: Ctx<'js>| {
            let map = headers_map(&st.borrow().draft);
            map_to_js_object(&c, &map)
        })?
        .with_length(0)?,
    )?;

    let st = state.clone();
    req.set(
        "setHeader",
        Function::new(
            ctx.clone(),
            move |c: Ctx<'js>, arg0: Opt<Value<'js>>, arg1: Opt<Value<'js>>| {
                require_pre_phase(&c, &st)?;
                let name_val = arg0.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
                let val_val = arg1.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
                let name = arg_str(&c, &name_val)?;
                let val = arg_str(&c, &val_val)?;
                upsert_header(&mut st.borrow_mut().draft, &name, &val);
                Ok::<_, rquickjs::Error>(())
            },
        )?
        .with_length(2)?,
    )?;

    let st = state.clone();
    req.set(
        "setHeaders",
        Function::new(ctx.clone(), move |c: Ctx<'js>, arg0: Opt<Value<'js>>| {
            require_pre_phase(&c, &st)?;
            let obj = arg0
                .0
                .and_then(|v| v.into_object())
                .ok_or_else(|| throw_type(&c, "req.setHeaders expects an object"))?;
            let mut pairs = Vec::new();
            for key_res in obj.keys::<Atom<'js>>() {
                let atom = key_res?;
                let k = atom.to_string_lossy()?;
                let v_val: Value<'js> = obj.get(atom)?;
                pairs.push((k, arg_str(&c, &v_val)?));
            }
            let mut borrowed = st.borrow_mut();
            for (k, v) in pairs {
                upsert_header(&mut borrowed.draft, &k, &v);
            }
            Ok::<_, rquickjs::Error>(())
        })?
        .with_length(1)?,
    )?;

    let st = state.clone();
    req.set(
        "deleteHeader",
        Function::new(ctx.clone(), move |c: Ctx<'js>, arg0: Opt<Value<'js>>| {
            require_pre_phase(&c, &st)?;
            let val = arg0.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
            let name = arg_str(&c, &val)?;
            remove_header(&mut st.borrow_mut().draft, &name);
            Ok::<_, rquickjs::Error>(())
        })?
        .with_length(1)?,
    )?;

    let st = state.clone();
    req.set(
        "getBody",
        Function::new(ctx.clone(), move |c: Ctx<'js>, arg0: Opt<Value<'js>>| {
            let raw_flag = arg0
                .0
                .and_then(|v| v.into_object())
                .and_then(|o| o.get::<_, Option<bool>>("raw").ok().flatten())
                .unwrap_or(false);
            let (ct, body) = {
                let borrowed = st.borrow();
                (borrowed.draft.content_type, borrowed.draft.body.clone())
            };
            if !raw_flag
                && ct == ContentType::Json
                && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&body)
            {
                return json_to_js(&c, &parsed);
            }
            rquickjs::String::from_str(c, &body).map(rquickjs::String::into_value)
        })?
        .with_length(1)?,
    )?;

    let st = state.clone();
    req.set(
        "setBody",
        Function::new(ctx.clone(), move |c: Ctx<'js>, arg0: Opt<Value<'js>>| {
            require_pre_phase(&c, &st)?;
            let arg = arg0.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
            let (raw, make_json) = if arg.as_object().is_some() {
                let json = js_to_json(&c, &arg, 0)?.ok_or_else(|| throw_type(&c, "cannot serialize body object"))?;
                (format::json(&json), true)
            } else {
                (arg_str(&c, &arg)?, false)
            };
            let mut borrowed = st.borrow_mut();
            update_raw_body(&mut borrowed.draft, raw).map_err(|msg| throw_type(&c, msg))?;
            if make_json {
                borrowed.draft.content_type = ContentType::Json;
            }
            Ok::<_, rquickjs::Error>(())
        })?
        .with_length(1)?,
    )?;

    req.set("getAuthMode", Function::new(ctx.clone(), || "inherit")?.with_length(0)?)?;

    Ok(req)
}

fn res_getter<'js>(ctx: &Ctx<'js>, state: &SharedState) -> Result<Value<'js>> {
    let resp = require_post_phase(ctx, state)?;
    let mut headers_map_val = BTreeMap::new();
    for (k, v) in &resp.headers {
        headers_map_val.insert(k.clone(), v.clone());
    }
    let headers_obj = map_to_js_object(ctx, &headers_map_val)?;
    let body_val = if resp.body_omitted_for_script {
        Value::new_undefined(ctx.clone())
    } else if let Ok(json) = parse_response_json_result(ctx, state) {
        json_to_js(ctx, &json)?
    } else {
        let text = String::from_utf8_lossy(&resp.body);
        rquickjs::String::from_str(ctx.clone(), text.as_ref())?.into_value()
    };

    let obj = Object::new(ctx.clone())?;
    obj.prop("status", Property::from(resp.status).enumerable())?;
    obj.prop("statusText", Property::from(resp.status_text.as_str()).enumerable())?;
    obj.prop("headers", Property::from(headers_obj).enumerable())?;
    obj.prop("body", Property::from(body_val).enumerable())?;
    obj.prop("responseTime", Property::from(resp.latency_ms as f64).enumerable())?;

    let st = state.clone();
    obj.set(
        "getStatus",
        Function::new(ctx.clone(), move |c: Ctx<'js>| {
            require_post_phase(&c, &st).map(|r| r.status)
        })?
        .with_length(0)?,
    )?;

    let st = state.clone();
    obj.set(
        "getStatusText",
        Function::new(ctx.clone(), move |c: Ctx<'js>| {
            require_post_phase(&c, &st).map(|r| r.status_text)
        })?
        .with_length(0)?,
    )?;

    let st = state.clone();
    obj.set(
        "getHeader",
        Function::new(ctx.clone(), move |c: Ctx<'js>, arg0: Opt<Value<'js>>| {
            let r = require_post_phase(&c, &st)?;
            let val = arg0.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
            let name = arg_str(&c, &val)?;
            let found = r
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(&name))
                .map(|(_, v)| v.as_str());
            match found {
                Some(v) => rquickjs::String::from_str(c, v).map(rquickjs::String::into_value),
                None => Ok(Value::new_undefined(c)),
            }
        })?
        .with_length(1)?,
    )?;

    let st = state.clone();
    obj.set(
        "getHeaders",
        Function::new(ctx.clone(), move |c: Ctx<'js>| {
            let r = require_post_phase(&c, &st)?;
            let mut map = BTreeMap::new();
            for (k, v) in r.headers {
                map.insert(k, v);
            }
            map_to_js_object(&c, &map)
        })?
        .with_length(0)?,
    )?;

    let st = state.clone();
    obj.set(
        "getBody",
        Function::new(ctx.clone(), move |c: Ctx<'js>| {
            let r = require_post_phase(&c, &st)?;
            if r.body_omitted_for_script {
                return Err(throw_type(&c, "response body exceeds 2 MiB bridge script limit"));
            }
            if let Ok(json) = parse_response_json_result(&c, &st) {
                return json_to_js(&c, &json);
            }
            let text = String::from_utf8_lossy(&r.body);
            rquickjs::String::from_str(c, text.as_ref()).map(rquickjs::String::into_value)
        })?
        .with_length(0)?,
    )?;

    let st = state.clone();
    obj.set(
        "getResponseTime",
        Function::new(ctx.clone(), move |c: Ctx<'js>| {
            require_post_phase(&c, &st).map(|r| r.latency_ms as f64)
        })?
        .with_length(0)?,
    )?;

    Ok(obj.into_value())
}
