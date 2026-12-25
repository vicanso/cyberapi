//! Postman/Insomnia `pm.*` global API (`pm.variables`, `pm.environment`,
//! `pm.collectionVariables`, `pm.globals`, `pm.request`, `pm.cookies`,
//! `pm.response`, `pm.info`, `pm.test`, `pm.expect`) and disabled call traps.

use crate::expect::{ExpectProtosRef, build_response_to, js_pm_expect, js_pm_test};
use crate::lazy::{define_lazy_global, define_lazy_property};
use crate::pm_request::build_request;
use crate::shared::{SharedExportsRef, replace_in_with_shared};
use crate::state::{
    SharedState, VarScope, arg_str, clear_runtime_vars, forbidden, json_to_js, map_to_js_object, require_post_phase,
    set_runtime_var, throw_syntax, throw_type, unset_runtime_var,
};
use crate::web_globals::trap_set_next_request;
use rquickjs::function::Opt;
use rquickjs::object::{Accessor, Property};
use rquickjs::{Ctx, Function, Object, Result, Value};
use serde_json::Value as JsonValue;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

pub(crate) type PmCacheRef<'js> = Rc<RefCell<Option<Object<'js>>>>;

pub(crate) fn install<'js>(
    ctx: &Ctx<'js>,
    state: &SharedState,
    shared: &SharedExportsRef<'js>,
    pm_cache: &PmCacheRef<'js>,
    expect_protos: &ExpectProtosRef<'js>,
) -> Result<()> {
    let st_pm = state.clone();
    let sh_pm = shared.clone();
    let cache_pm = pm_cache.clone();
    let protos_pm = expect_protos.clone();
    define_lazy_global(ctx, "pm", move |c| {
        get_or_build_pm(c, &st_pm, &sh_pm, &cache_pm, &protos_pm).map(Object::into_value)
    })?;

    let st_ins = state.clone();
    let sh_ins = shared.clone();
    let cache_ins = pm_cache.clone();
    let protos_ins = expect_protos.clone();
    define_lazy_global(ctx, "insomnia", move |c| {
        get_or_build_pm(c, &st_ins, &sh_ins, &cache_ins, &protos_ins).map(Object::into_value)
    })?;

    let st_gtest = state.clone();
    define_lazy_global(ctx, "test", move |c| {
        let st = st_gtest.clone();
        Function::new(
            c.clone(),
            move |ctx_in: Ctx<'js>, name: Opt<Value<'js>>, cb: Opt<Value<'js>>| js_pm_test(&ctx_in, &st, name, cb),
        )?
        .with_length(2)
        .map(Function::into_value)
    })?;

    let st_gexpect = state.clone();
    let protos_gexpect = expect_protos.clone();
    define_lazy_global(ctx, "expect", move |c| {
        let st = st_gexpect.clone();
        let pr = protos_gexpect.clone();
        Function::new(
            c.clone(),
            move |ctx_in: Ctx<'js>, actual: Opt<Value<'js>>, msg: Opt<Value<'js>>| {
                js_pm_expect(&ctx_in, &st, &pr, actual, msg)
            },
        )?
        .with_length(2)
        .map(Function::into_value)
    })?;
    Ok(())
}

fn get_or_build_pm<'js>(
    ctx: &Ctx<'js>,
    state: &SharedState,
    shared: &SharedExportsRef<'js>,
    pm_cache: &PmCacheRef<'js>,
    expect_protos: &ExpectProtosRef<'js>,
) -> Result<Object<'js>> {
    if let Some(existing) = pm_cache.borrow().as_ref() {
        return Ok(existing.clone());
    }
    let pm = build_pm_object(ctx, state, shared, expect_protos)?;
    *pm_cache.borrow_mut() = Some(pm.clone());
    Ok(pm)
}

fn build_pm_object<'js>(
    ctx: &Ctx<'js>,
    state: &SharedState,
    shared: &SharedExportsRef<'js>,
    expect_protos: &ExpectProtosRef<'js>,
) -> Result<Object<'js>> {
    let pm = Object::new(ctx.clone())?;

    let st_resp = state.clone();
    let pr_resp = expect_protos.clone();
    pm.prop(
        "response",
        Accessor::from(move |c: Ctx<'js>| pm_response_getter(&c, &st_resp, &pr_resp))
            .enumerable()
            .configurable(),
    )?;

    let st_test = state.clone();
    pm.set(
        "test",
        Function::new(
            ctx.clone(),
            move |c: Ctx<'js>, name: Opt<Value<'js>>, cb: Opt<Value<'js>>| js_pm_test(&c, &st_test, name, cb),
        )?
        .with_length(2)?,
    )?;

    let st_expect = state.clone();
    let pr_expect = expect_protos.clone();
    pm.set(
        "expect",
        Function::new(
            ctx.clone(),
            move |c: Ctx<'js>, actual: Opt<Value<'js>>, msg: Opt<Value<'js>>| {
                js_pm_expect(&c, &st_expect, &pr_expect, actual, msg)
            },
        )?
        .with_length(2)?,
    )?;
    pm.set(
        "sendRequest",
        Function::new(ctx.clone(), trap_send_request)?.with_length(2)?,
    )?;

    for (name, scope) in [
        ("variables", VarScope::All),
        ("environment", VarScope::Environment),
        ("collectionVariables", VarScope::Collection),
        ("globals", VarScope::Collection),
    ] {
        let st = state.clone();
        let sh = shared.clone();
        define_lazy_property(&pm, name, move |c| {
            build_var_bag(c, &st, &sh, scope).map(Object::into_value)
        })?;
    }

    let st_ck = state.clone();
    define_lazy_property(&pm, "cookies", move |c| {
        build_cookies(c, &st_ck).map(Object::into_value)
    })?;

    let st_rq = state.clone();
    define_lazy_property(&pm, "request", move |c| {
        build_request(c, &st_rq).map(Object::into_value)
    })?;

    let st_info = state.clone();
    define_lazy_property(&pm, "info", move |c| build_info(c, &st_info).map(Object::into_value))?;

    define_lazy_property(&pm, "execution", build_execution)?;
    Ok(pm)
}

fn build_execution<'js>(ctx: &Ctx<'js>) -> Result<Value<'js>> {
    let execution = Object::new(ctx.clone())?;
    execution.set(
        "setNextRequest",
        Function::new(ctx.clone(), trap_set_next_request)?.with_length(1)?,
    )?;
    Ok(execution.into_value())
}

fn trap_send_request<'js>(ctx: Ctx<'js>) -> Result<Value<'js>> {
    Err(forbidden(
        &ctx,
        "pm.sendRequest is disabled by CyberAPI's pure-computation sandbox; extract variables and chain requests in a Runner",
    ))
}

fn build_var_bag<'js>(
    ctx: &Ctx<'js>,
    state: &SharedState,
    shared: &SharedExportsRef<'js>,
    scope: VarScope,
) -> Result<Object<'js>> {
    let bag = Object::new(ctx.clone())?;

    let st = state.clone();
    bag.set(
        "get",
        Function::new(ctx.clone(), move |c: Ctx<'js>, key: Opt<Value<'js>>| {
            let k_val = key.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
            let k = arg_str(&c, &k_val)?;
            let val = st.borrow().get_var(scope, k.trim());
            match val {
                Some(v) => rquickjs::String::from_str(c, &v).map(rquickjs::String::into_value),
                None => Ok(Value::new_undefined(c)),
            }
        })?
        .with_length(1)?,
    )?;

    let st = state.clone();
    bag.set(
        "has",
        Function::new(ctx.clone(), move |c: Ctx<'js>, key: Opt<Value<'js>>| {
            let k_val = key.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
            let k = arg_str(&c, &k_val)?;
            Ok::<_, rquickjs::Error>(st.borrow().get_var(scope, k.trim()).is_some())
        })?
        .with_length(1)?,
    )?;

    let st = state.clone();
    bag.set(
        "set",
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
    bag.set(
        "unset",
        Function::new(ctx.clone(), move |c: Ctx<'js>, key: Opt<Value<'js>>| {
            let k_val = key.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
            let k = arg_str(&c, &k_val)?;
            unset_runtime_var(&st, &k);
            Ok::<_, rquickjs::Error>(())
        })?
        .with_length(1)?,
    )?;

    let st = state.clone();
    bag.set(
        "clear",
        Function::new(ctx.clone(), move || {
            clear_runtime_vars(&st);
        })?
        .with_length(0)?,
    )?;

    let st = state.clone();
    bag.set(
        "toObject",
        Function::new(ctx.clone(), move |c: Ctx<'js>| {
            let map = st.borrow().to_object_map(scope);
            map_to_js_object(&c, &map)
        })?
        .with_length(0)?,
    )?;

    let st = state.clone();
    let sh = shared.clone();
    bag.set(
        "replaceIn",
        Function::new(ctx.clone(), move |c: Ctx<'js>, text_arg: Opt<Value<'js>>| {
            let val = text_arg.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
            let text = arg_str(&c, &val)?;
            replace_in_with_shared(&c, &st, &sh, &text)
        })?
        .with_length(1)?,
    )?;

    if scope == VarScope::Environment {
        let st = state.clone();
        bag.prop(
            "name",
            Accessor::from(move |c: Ctx<'js>| {
                let name = st.borrow().variables.env_name.clone();
                rquickjs::String::from_str(c, &name).map(rquickjs::String::into_value)
            })
            .enumerable()
            .configurable(),
        )?;
    }

    Ok(bag)
}

fn build_cookies<'js>(ctx: &Ctx<'js>, state: &SharedState) -> Result<Object<'js>> {
    let cookies = Object::new(ctx.clone())?;

    let st = state.clone();
    cookies.set(
        "get",
        Function::new(ctx.clone(), move |c: Ctx<'js>, name: Opt<Value<'js>>| {
            let val = name.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
            let key = arg_str(&c, &val)?;
            let found = st.borrow().cookies.get(&key).cloned();
            match found {
                Some(v) => rquickjs::String::from_str(c, &v).map(rquickjs::String::into_value),
                None => Ok(Value::new_undefined(c)),
            }
        })?
        .with_length(1)?,
    )?;

    let st = state.clone();
    cookies.set(
        "has",
        Function::new(ctx.clone(), move |c: Ctx<'js>, name: Opt<Value<'js>>| {
            let val = name.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
            let key = arg_str(&c, &val)?;
            Ok::<_, rquickjs::Error>(st.borrow().cookies.contains_key(&key))
        })?
        .with_length(1)?,
    )?;

    let st = state.clone();
    cookies.set(
        "toObject",
        Function::new(ctx.clone(), move |c: Ctx<'js>| {
            let map = st.borrow().cookies.clone();
            map_to_js_object(&c, &map)
        })?
        .with_length(0)?,
    )?;

    cookies.set(
        "jar",
        Function::new(ctx.clone(), |c: Ctx<'js>| -> Result<Value<'js>> {
            Err(forbidden(
                &c,
                "pm.cookies.jar is disabled; use pm.request.headers or server Set-Cookie headers",
            ))
        })?
        .with_length(0)?,
    )?;

    Ok(cookies)
}

fn build_info<'js>(ctx: &Ctx<'js>, state: &SharedState) -> Result<Object<'js>> {
    let info = state.borrow().info.clone();
    let obj = Object::new(ctx.clone())?;
    obj.prop("eventName", Property::from(info.event_name.as_str()))?;
    obj.prop("requestName", Property::from(info.request_name.as_str()))?;
    obj.prop("requestId", Property::from(info.request_id.as_str()))?;
    obj.prop("iteration", Property::from(info.iteration))?;
    obj.prop("iterationCount", Property::from(info.iteration_count))?;
    Ok(obj)
}

fn pm_response_getter<'js>(
    ctx: &Ctx<'js>,
    state: &SharedState,
    expect_protos: &ExpectProtosRef<'js>,
) -> Result<Value<'js>> {
    let resp = require_post_phase(ctx, state)?;

    let headers_obj = Object::new(ctx.clone())?;
    let st = state.clone();
    headers_obj.set(
        "get",
        Function::new(ctx.clone(), move |c: Ctx<'js>, arg: Opt<Value<'js>>| {
            let r = require_post_phase(&c, &st)?;
            let val = arg.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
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
    headers_obj.set(
        "has",
        Function::new(
            ctx.clone(),
            move |c: Ctx<'js>, arg0: Opt<Value<'js>>, arg1: Opt<Value<'js>>| {
                let r = require_post_phase(&c, &st)?;
                let name_val = arg0.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
                let name = arg_str(&c, &name_val)?;
                let expected = arg1
                    .0
                    .filter(|v| !v.is_undefined() && !v.is_null())
                    .map(|v| arg_str(&c, &v))
                    .transpose()?;
                let found = r
                    .headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(&name))
                    .map(|(_, v)| v.as_str());
                Ok::<_, rquickjs::Error>(match (found, expected) {
                    (None, _) => false,
                    (Some(_), None) => true,
                    (Some(actual), Some(exp)) => actual == exp,
                })
            },
        )?
        .with_length(2)?,
    )?;

    let st = state.clone();
    headers_obj.set(
        "toObject",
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
    headers_obj.set(
        "each",
        Function::new(ctx.clone(), move |c: Ctx<'js>, cb_arg: Opt<Value<'js>>| {
            let r = require_post_phase(&c, &st)?;
            let cb = cb_arg
                .0
                .and_then(Value::into_function)
                .ok_or_else(|| throw_type(&c, "each requires a callback function"))?;
            for (k, v) in r.headers {
                let entry = Object::new(c.clone())?;
                entry.set("key", k)?;
                entry.set("value", v)?;
                cb.call::<_, Value<'js>>((entry,))?;
            }
            Ok::<_, rquickjs::Error>(())
        })?
        .with_length(1)?,
    )?;

    let obj = Object::new(ctx.clone())?;
    obj.prop("code", Property::from(resp.status).enumerable())?;
    obj.prop("status", Property::from(resp.status_text.as_str()).enumerable())?;
    obj.prop("responseTime", Property::from(resp.latency_ms as f64).enumerable())?;
    obj.prop("responseSize", Property::from(resp.body_size as f64).enumerable())?;
    obj.prop("headers", Property::from(headers_obj).enumerable())?;

    let st = state.clone();
    obj.set(
        "text",
        Function::new(ctx.clone(), move |c: Ctx<'js>| {
            let r = require_post_phase(&c, &st)?;
            if r.body_omitted_for_script {
                return Err(throw_type(&c, "response body exceeds 2 MiB bridge script limit"));
            }
            let text = String::from_utf8_lossy(&r.body);
            rquickjs::String::from_str(c, text.as_ref()).map(rquickjs::String::into_value)
        })?
        .with_length(0)?,
    )?;

    let st = state.clone();
    obj.set(
        "json",
        Function::new(ctx.clone(), move |c: Ctx<'js>| {
            let val = parse_response_json_result(&c, &st)?;
            json_to_js(&c, &val)
        })?
        .with_length(0)?,
    )?;

    let to_chain = build_response_to(ctx, obj.clone().into_value(), state, expect_protos)?;
    obj.set("to", to_chain)?;
    Ok(obj.into_value())
}

pub(crate) fn parse_response_json_result<'js>(ctx: &Ctx<'js>, state: &SharedState) -> Result<JsonValue> {
    {
        let borrowed = state.borrow();
        if let Some(cached) = &borrowed.cached_response_json {
            return match cached {
                Ok(v) => Ok(v.clone()),
                Err(msg) => Err(throw_syntax(ctx, msg)),
            };
        }
    }
    let resp = require_post_phase(ctx, state)?;
    if resp.body_omitted_for_script {
        return Err(throw_type(ctx, "response body exceeds 2 MiB bridge script limit"));
    }
    let parsed: std::result::Result<JsonValue, String> =
        serde_json::from_slice(&resp.body).map_err(|err| err.to_string());
    state.borrow_mut().cached_response_json = Some(parsed.clone());
    match parsed {
        Ok(val) => Ok(val),
        Err(msg) => Err(throw_syntax(ctx, &msg)),
    }
}
