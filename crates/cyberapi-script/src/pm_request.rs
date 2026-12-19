//! `pm.request` builder and callbacks (split out of `pm.rs`).

use crate::draft::{
    add_header, add_query, body_mode, get_header, get_query, has_header, has_query, headers_map, merged_headers,
    parse_kv_arg, parse_url_parts, path_with_query, query_map, remove_header, remove_query, set_method,
    update_raw_body, upsert_header, upsert_query,
};
use crate::state::{SharedState, arg_str, js_to_json, map_to_js_object, require_pre_phase, throw_type};
use cyberapi_core::format;
use cyberapi_core::graphql::GraphQlBody;
use cyberapi_core::model::ContentType;
use cyberapi_core::send::form_fields;
use rquickjs::function::{Opt, Rest};
use rquickjs::object::{Accessor, Property};
use rquickjs::{Array, Ctx, Function, Object, Result, Value};

pub(crate) fn build_request<'js>(ctx: &Ctx<'js>, state: &SharedState) -> Result<Object<'js>> {
    let req = Object::new(ctx.clone())?;

    let st_mg = state.clone();
    let method_get = move |c: Ctx<'js>| -> Result<Value<'js>> {
        let m = st_mg.borrow().draft.method.as_str();
        rquickjs::String::from_str(c, m).map(rquickjs::String::into_value)
    };
    let st_ms = state.clone();
    let method_set = move |c: Ctx<'js>, arg: Opt<Value<'js>>| -> Result<()> {
        require_pre_phase(&c, &st_ms)?;
        let val = arg.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
        let raw = arg_str(&c, &val)?;
        set_method(&mut st_ms.borrow_mut().draft, &raw).map_err(|msg| throw_type(&c, msg))
    };
    req.prop(
        "method",
        Accessor::from(method_get).set(method_set).enumerable().configurable(),
    )?;

    let st_ug = state.clone();
    let url_get = move |c: Ctx<'js>| -> Result<Value<'js>> { build_url_obj(&c, &st_ug).map(Object::into_value) };
    let st_us = state.clone();
    let url_set = move |c: Ctx<'js>, arg: Opt<Value<'js>>| -> Result<()> {
        require_pre_phase(&c, &st_us)?;
        let val = arg.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
        let next = arg_str(&c, &val)?;
        st_us.borrow_mut().draft.uri = next;
        Ok(())
    };
    req.prop("url", Accessor::from(url_get).set(url_set).enumerable().configurable())?;

    req.prop(
        "headers",
        Property::from(build_req_headers(ctx, state)?)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    req.prop(
        "body",
        Property::from(build_req_body(ctx, state)?)
            .writable()
            .enumerable()
            .configurable(),
    )?;
    Ok(req)
}

fn build_url_obj<'js>(ctx: &Ctx<'js>, state: &SharedState) -> Result<Object<'js>> {
    let query_obj = Object::new(ctx.clone())?;
    attach_state_method(ctx, &query_obj, "get", 1, state, query_get)?;
    attach_state_method(ctx, &query_obj, "has", 1, state, query_has)?;
    attach_state_method(ctx, &query_obj, "add", 2, state, query_add)?;
    attach_state_method(ctx, &query_obj, "upsert", 2, state, query_upsert)?;
    attach_state_method(ctx, &query_obj, "remove", 1, state, query_remove)?;
    attach_state_method(ctx, &query_obj, "clear", 0, state, query_clear)?;
    attach_state_method(ctx, &query_obj, "toObject", 0, state, query_to_object)?;
    attach_state_method(ctx, &query_obj, "each", 1, state, query_each)?;

    let url_obj = Object::new(ctx.clone())?;
    url_obj.set("query", query_obj)?;
    attach_state_method(ctx, &url_obj, "toString", 0, state, url_to_str)?;
    attach_state_method(ctx, &url_obj, "valueOf", 0, state, url_to_str)?;
    attach_state_method(ctx, &url_obj, "getHost", 0, state, url_get_host)?;
    attach_state_method(ctx, &url_obj, "getPath", 0, state, url_get_path)?;
    attach_state_method(ctx, &url_obj, "getPathWithQuery", 0, state, url_get_path_with_query)?;
    Ok(url_obj)
}

fn attach_state_method<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    name: &str,
    len: usize,
    state: &SharedState,
    func: for<'a> fn(&Ctx<'a>, &SharedState, &[Value<'a>]) -> Result<Value<'a>>,
) -> Result<()> {
    let st = state.clone();
    let f = Function::new(ctx.clone(), move |c: Ctx<'js>, args: Rest<Value<'js>>| {
        func(&c, &st, &args.0)
    })?
    .with_length(len)?;
    obj.set(name, f)
}

fn js_str<'js>(ctx: &Ctx<'js>, s: &str) -> Result<Value<'js>> {
    rquickjs::String::from_str(ctx.clone(), s).map(rquickjs::String::into_value)
}

fn url_to_str<'js>(ctx: &Ctx<'js>, state: &SharedState, _args: &[Value<'js>]) -> Result<Value<'js>> {
    let uri = state.borrow().draft.uri.clone();
    js_str(ctx, &uri)
}

fn url_get_host<'js>(ctx: &Ctx<'js>, state: &SharedState, _args: &[Value<'js>]) -> Result<Value<'js>> {
    let uri = state.borrow().draft.uri.clone();
    let host = parse_url_parts(&uri)
        .and_then(|u| u.host_str().map(str::to_string))
        .filter(|h| h != "placeholder.invalid")
        .unwrap_or_default();
    js_str(ctx, &host)
}

fn url_get_path<'js>(ctx: &Ctx<'js>, state: &SharedState, _args: &[Value<'js>]) -> Result<Value<'js>> {
    let uri = state.borrow().draft.uri.clone();
    let path = parse_url_parts(&uri).map_or_else(|| uri, |u| u.path().to_string());
    js_str(ctx, &path)
}

fn url_get_path_with_query<'js>(ctx: &Ctx<'js>, state: &SharedState, _args: &[Value<'js>]) -> Result<Value<'js>> {
    let out = path_with_query(&state.borrow().draft);
    js_str(ctx, &out)
}

fn query_get<'js>(ctx: &Ctx<'js>, state: &SharedState, args: &[Value<'js>]) -> Result<Value<'js>> {
    let arg0 = args
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let key = arg_str(ctx, &arg0)?;
    match get_query(&state.borrow().draft, &key) {
        Some(v) => js_str(ctx, &v),
        None => Ok(Value::new_undefined(ctx.clone())),
    }
}

fn query_has<'js>(ctx: &Ctx<'js>, state: &SharedState, args: &[Value<'js>]) -> Result<Value<'js>> {
    let arg0 = args
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let key = arg_str(ctx, &arg0)?;
    Ok(Value::new_bool(ctx.clone(), has_query(&state.borrow().draft, &key)))
}

fn query_add<'js>(ctx: &Ctx<'js>, state: &SharedState, args: &[Value<'js>]) -> Result<Value<'js>> {
    require_pre_phase(ctx, state)?;
    let (k, v) = parse_kv_arg(ctx, args)?;
    add_query(&mut state.borrow_mut().draft, &k, &v);
    Ok(Value::new_undefined(ctx.clone()))
}

fn query_upsert<'js>(ctx: &Ctx<'js>, state: &SharedState, args: &[Value<'js>]) -> Result<Value<'js>> {
    require_pre_phase(ctx, state)?;
    let (k, v) = parse_kv_arg(ctx, args)?;
    upsert_query(&mut state.borrow_mut().draft, &k, &v);
    Ok(Value::new_undefined(ctx.clone()))
}

fn query_remove<'js>(ctx: &Ctx<'js>, state: &SharedState, args: &[Value<'js>]) -> Result<Value<'js>> {
    require_pre_phase(ctx, state)?;
    let arg0 = args
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let key = arg_str(ctx, &arg0)?;
    remove_query(&mut state.borrow_mut().draft, &key);
    Ok(Value::new_undefined(ctx.clone()))
}

fn query_clear<'js>(ctx: &Ctx<'js>, state: &SharedState, _args: &[Value<'js>]) -> Result<Value<'js>> {
    require_pre_phase(ctx, state)?;
    state.borrow_mut().draft.query.clear();
    Ok(Value::new_undefined(ctx.clone()))
}

fn query_to_object<'js>(ctx: &Ctx<'js>, state: &SharedState, _args: &[Value<'js>]) -> Result<Value<'js>> {
    let map = query_map(&state.borrow().draft);
    map_to_js_object(ctx, &map).map(Object::into_value)
}

fn query_each<'js>(ctx: &Ctx<'js>, state: &SharedState, args: &[Value<'js>]) -> Result<Value<'js>> {
    let cb = args
        .first()
        .and_then(|v| v.clone().into_function())
        .ok_or_else(|| throw_type(ctx, "each requires a callback function"))?;
    let pairs: Vec<(String, String)> = state
        .borrow()
        .draft
        .query
        .iter()
        .filter(|kv| kv.enabled && !kv.key.trim().is_empty())
        .map(|kv| (kv.key.clone(), kv.value.clone()))
        .collect();
    for (k, v) in pairs {
        let entry = Object::new(ctx.clone())?;
        entry.set("key", k)?;
        entry.set("value", v)?;
        cb.call::<_, Value<'js>>((entry,))?;
    }
    Ok(Value::new_undefined(ctx.clone()))
}

fn build_req_headers<'js>(ctx: &Ctx<'js>, state: &SharedState) -> Result<Object<'js>> {
    let hdr = Object::new(ctx.clone())?;
    attach_state_method(ctx, &hdr, "get", 1, state, hdr_get)?;
    attach_state_method(ctx, &hdr, "has", 2, state, hdr_has)?;
    attach_state_method(ctx, &hdr, "add", 1, state, hdr_add)?;
    attach_state_method(ctx, &hdr, "upsert", 1, state, hdr_upsert)?;
    attach_state_method(ctx, &hdr, "remove", 1, state, hdr_remove)?;
    attach_state_method(ctx, &hdr, "toObject", 0, state, hdr_to_object)?;
    attach_state_method(ctx, &hdr, "each", 1, state, hdr_each)?;
    Ok(hdr)
}

fn hdr_get<'js>(ctx: &Ctx<'js>, state: &SharedState, args: &[Value<'js>]) -> Result<Value<'js>> {
    let arg0 = args
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let key = arg_str(ctx, &arg0)?;
    match get_header(&state.borrow().draft, &key) {
        Some(v) => js_str(ctx, &v),
        None => Ok(Value::new_undefined(ctx.clone())),
    }
}

fn hdr_has<'js>(ctx: &Ctx<'js>, state: &SharedState, args: &[Value<'js>]) -> Result<Value<'js>> {
    let arg0 = args
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let key = arg_str(ctx, &arg0)?;
    let expected = args
        .get(1)
        .filter(|v| !v.is_undefined() && !v.is_null())
        .map(|v| arg_str(ctx, v))
        .transpose()?;
    let ok = has_header(&state.borrow().draft, &key, expected.as_deref());
    Ok(Value::new_bool(ctx.clone(), ok))
}

fn hdr_add<'js>(ctx: &Ctx<'js>, state: &SharedState, args: &[Value<'js>]) -> Result<Value<'js>> {
    require_pre_phase(ctx, state)?;
    let (k, v) = parse_kv_arg(ctx, args)?;
    add_header(&mut state.borrow_mut().draft, &k, &v);
    Ok(Value::new_undefined(ctx.clone()))
}

fn hdr_upsert<'js>(ctx: &Ctx<'js>, state: &SharedState, args: &[Value<'js>]) -> Result<Value<'js>> {
    require_pre_phase(ctx, state)?;
    let (k, v) = parse_kv_arg(ctx, args)?;
    upsert_header(&mut state.borrow_mut().draft, &k, &v);
    Ok(Value::new_undefined(ctx.clone()))
}

fn hdr_remove<'js>(ctx: &Ctx<'js>, state: &SharedState, args: &[Value<'js>]) -> Result<Value<'js>> {
    require_pre_phase(ctx, state)?;
    let arg0 = args
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let key = arg_str(ctx, &arg0)?;
    remove_header(&mut state.borrow_mut().draft, &key);
    Ok(Value::new_undefined(ctx.clone()))
}

fn hdr_to_object<'js>(ctx: &Ctx<'js>, state: &SharedState, _args: &[Value<'js>]) -> Result<Value<'js>> {
    let map = headers_map(&state.borrow().draft);
    map_to_js_object(ctx, &map).map(Object::into_value)
}

fn hdr_each<'js>(ctx: &Ctx<'js>, state: &SharedState, args: &[Value<'js>]) -> Result<Value<'js>> {
    let cb = args
        .first()
        .and_then(|v| v.clone().into_function())
        .ok_or_else(|| throw_type(ctx, "each requires a callback function"))?;
    let pairs = merged_headers(&state.borrow().draft);
    for (k, v) in pairs {
        let entry = Object::new(ctx.clone())?;
        entry.set("key", k)?;
        entry.set("value", v)?;
        cb.call::<_, Value<'js>>((entry,))?;
    }
    Ok(Value::new_undefined(ctx.clone()))
}

fn build_req_body<'js>(ctx: &Ctx<'js>, state: &SharedState) -> Result<Object<'js>> {
    let body = Object::new(ctx.clone())?;

    let st_mode = state.clone();
    body.prop(
        "mode",
        Accessor::from(move |c: Ctx<'js>| js_str(&c, body_mode(st_mode.borrow().draft.content_type)))
            .configurable()
            .enumerable(),
    )?;

    let st_rg = state.clone();
    let st_rs = state.clone();
    body.prop(
        "raw",
        Accessor::from(move |c: Ctx<'js>| {
            let raw = st_rg.borrow().draft.body.clone();
            js_str(&c, &raw)
        })
        .set(move |c: Ctx<'js>, arg: Opt<Value<'js>>| -> Result<()> {
            require_pre_phase(&c, &st_rs)?;
            let val = arg.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
            let raw = arg_str(&c, &val)?;
            update_raw_body(&mut st_rs.borrow_mut().draft, raw).map_err(|msg| throw_type(&c, msg))
        })
        .enumerable()
        .configurable(),
    )?;

    let st_ue = state.clone();
    body.prop(
        "urlencoded",
        Accessor::from(move |c: Ctx<'js>| body_get_urlencoded(&c, &st_ue))
            .enumerable()
            .configurable(),
    )?;
    let st_fd = state.clone();
    body.prop(
        "formdata",
        Accessor::from(move |c: Ctx<'js>| body_get_formdata(&c, &st_fd))
            .enumerable()
            .configurable(),
    )?;
    let st_gql = state.clone();
    body.prop(
        "graphql",
        Accessor::from(move |c: Ctx<'js>| body_get_graphql(&c, &st_gql))
            .enumerable()
            .configurable(),
    )?;

    attach_state_method(ctx, &body, "toString", 0, state, |c, st, _| {
        let raw = st.borrow().draft.body.clone();
        js_str(c, &raw)
    })?;
    attach_state_method(ctx, &body, "update", 1, state, body_update)?;
    Ok(body)
}

fn body_update<'js>(ctx: &Ctx<'js>, state: &SharedState, args: &[Value<'js>]) -> Result<Value<'js>> {
    require_pre_phase(ctx, state)?;
    let arg = args
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let raw = if arg.as_object().is_some() {
        let val = js_to_json(ctx, &arg, 0)?.ok_or_else(|| throw_type(ctx, "cannot serialize body object"))?;
        format::json(&val)
    } else {
        arg_str(ctx, &arg)?
    };
    update_raw_body(&mut state.borrow_mut().draft, raw).map_err(|msg| throw_type(ctx, msg))?;
    Ok(Value::new_undefined(ctx.clone()))
}

fn kv_fields_to_js<'js>(ctx: &Ctx<'js>, raw: &str) -> Result<Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, kv) in form_fields(raw).into_iter().enumerate() {
        let item = Object::new(ctx.clone())?;
        item.set("key", kv.key)?;
        item.set("value", kv.value)?;
        item.set("enabled", kv.enabled)?;
        arr.set(idx, item)?;
    }
    Ok(arr.into_value())
}

fn body_get_urlencoded<'js>(ctx: &Ctx<'js>, state: &SharedState) -> Result<Value<'js>> {
    let (ct, body) = {
        let st = state.borrow();
        (st.draft.content_type, st.draft.body.clone())
    };
    if ct == ContentType::Form {
        kv_fields_to_js(ctx, &body)
    } else {
        Array::new(ctx.clone()).map(Array::into_value)
    }
}

fn body_get_formdata<'js>(ctx: &Ctx<'js>, state: &SharedState) -> Result<Value<'js>> {
    let (ct, body) = {
        let st = state.borrow();
        (st.draft.content_type, st.draft.body.clone())
    };
    if ct == ContentType::Multipart {
        kv_fields_to_js(ctx, &body)
    } else {
        Array::new(ctx.clone()).map(Array::into_value)
    }
}

fn body_get_graphql<'js>(ctx: &Ctx<'js>, state: &SharedState) -> Result<Value<'js>> {
    let body = state.borrow().draft.body.clone();
    let gql = GraphQlBody::read(&body);
    let obj = Object::new(ctx.clone())?;
    obj.set("query", gql.query)?;
    obj.set("variables", gql.variables)?;
    obj.set("operationName", gql.operation_name)?;
    Ok(obj.into_value())
}
