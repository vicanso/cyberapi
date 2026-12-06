//! `pm.request` builder and callbacks (split out of `pm.rs`).

use crate::draft::{
    add_header, add_query, body_mode, get_header, get_query, has_header, has_query, headers_map, merged_headers,
    parse_kv_arg, parse_url_parts, path_with_query, query_map, remove_header, remove_query, set_method,
    update_raw_body, upsert_header, upsert_query,
};
use crate::state::{arg_str, js_to_json, map_to_js_object, require_pre_phase, state_rc};
use boa_engine::object::ObjectInitializer;
use boa_engine::object::builtins::JsArray;
use boa_engine::property::Attribute;
use boa_engine::{Context, JsArgs, JsNativeError, JsObject, JsResult, JsValue, NativeFunction, js_string};
use cyberapi_core::format;
use cyberapi_core::graphql::GraphQlBody;
use cyberapi_core::model::ContentType;
use cyberapi_core::send::form_fields;

pub(crate) fn build_request(context: &mut Context) -> JsObject {
    let method_get = NativeFunction::from_fn_ptr(req_get_method).to_js_function(context.realm());
    let method_set = NativeFunction::from_fn_ptr(req_set_method).to_js_function(context.realm());
    let url_get = NativeFunction::from_fn_ptr(req_get_url).to_js_function(context.realm());
    let url_set = NativeFunction::from_fn_ptr(req_set_url).to_js_function(context.realm());
    let headers = build_req_headers(context);
    let body = build_req_body(context);

    ObjectInitializer::new(context)
        .accessor(
            js_string!("method"),
            Some(method_get),
            Some(method_set),
            Attribute::CONFIGURABLE | Attribute::ENUMERABLE,
        )
        .accessor(
            js_string!("url"),
            Some(url_get),
            Some(url_set),
            Attribute::CONFIGURABLE | Attribute::ENUMERABLE,
        )
        .property(js_string!("headers"), headers, Attribute::all())
        .property(js_string!("body"), body, Attribute::all())
        .build()
}

fn req_get_method(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let rc = state_rc(context)?;
    let m = rc.borrow().draft.method.as_str();
    Ok(JsValue::from(js_string!(m)))
}

fn req_set_method(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_pre_phase(context)?;
    let raw = arg_str(args.get_or_undefined(0), context)?;
    let rc = state_rc(context)?;
    let mut state = rc.borrow_mut();
    set_method(&mut state.draft, &raw).map_err(|msg| JsNativeError::typ().with_message(msg))?;
    Ok(JsValue::undefined())
}

fn req_get_url(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let query_obj = ObjectInitializer::new(context)
        .function(NativeFunction::from_fn_ptr(query_get), js_string!("get"), 1)
        .function(NativeFunction::from_fn_ptr(query_has), js_string!("has"), 1)
        .function(NativeFunction::from_fn_ptr(query_add), js_string!("add"), 2)
        .function(NativeFunction::from_fn_ptr(query_upsert), js_string!("upsert"), 2)
        .function(NativeFunction::from_fn_ptr(query_remove), js_string!("remove"), 1)
        .function(NativeFunction::from_fn_ptr(query_clear), js_string!("clear"), 0)
        .function(NativeFunction::from_fn_ptr(query_to_object), js_string!("toObject"), 0)
        .function(NativeFunction::from_fn_ptr(query_each), js_string!("each"), 1)
        .build();
    Ok(ObjectInitializer::new(context)
        .property(js_string!("query"), query_obj, Attribute::all())
        .function(NativeFunction::from_fn_ptr(url_to_str), js_string!("toString"), 0)
        .function(NativeFunction::from_fn_ptr(url_to_str), js_string!("valueOf"), 0)
        .function(NativeFunction::from_fn_ptr(url_get_host), js_string!("getHost"), 0)
        .function(NativeFunction::from_fn_ptr(url_get_path), js_string!("getPath"), 0)
        .function(
            NativeFunction::from_fn_ptr(url_get_path_with_query),
            js_string!("getPathWithQuery"),
            0,
        )
        .build()
        .into())
}

fn req_set_url(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_pre_phase(context)?;
    let next = arg_str(args.get_or_undefined(0), context)?;
    let rc = state_rc(context)?;
    rc.borrow_mut().draft.uri = next;
    Ok(JsValue::undefined())
}

fn url_to_str(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let uri = state_rc(context)?.borrow().draft.uri.clone();
    Ok(JsValue::from(js_string!(uri.as_str())))
}

fn url_get_host(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let uri = state_rc(context)?.borrow().draft.uri.clone();
    let host = parse_url_parts(&uri)
        .and_then(|u| u.host_str().map(str::to_string))
        .filter(|h| h != "placeholder.invalid")
        .unwrap_or_default();
    Ok(JsValue::from(js_string!(host.as_str())))
}

fn url_get_path(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let uri = state_rc(context)?.borrow().draft.uri.clone();
    let path = parse_url_parts(&uri).map_or_else(|| uri, |u| u.path().to_string());
    Ok(JsValue::from(js_string!(path.as_str())))
}

fn url_get_path_with_query(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let rc = state_rc(context)?;
    let out = path_with_query(&rc.borrow().draft);
    Ok(JsValue::from(js_string!(out.as_str())))
}

fn query_get(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let key = arg_str(args.get_or_undefined(0), context)?;
    let val = get_query(&state_rc(context)?.borrow().draft, &key);
    Ok(val.map_or(JsValue::undefined(), |v| JsValue::from(js_string!(v.as_str()))))
}

fn query_has(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let key = arg_str(args.get_or_undefined(0), context)?;
    let has = has_query(&state_rc(context)?.borrow().draft, &key);
    Ok(JsValue::from(has))
}

fn query_add(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_pre_phase(context)?;
    let (k, v) = parse_kv_arg(args, context)?;
    add_query(&mut state_rc(context)?.borrow_mut().draft, &k, &v);
    Ok(JsValue::undefined())
}

fn query_upsert(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_pre_phase(context)?;
    let (k, v) = parse_kv_arg(args, context)?;
    upsert_query(&mut state_rc(context)?.borrow_mut().draft, &k, &v);
    Ok(JsValue::undefined())
}

fn query_remove(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_pre_phase(context)?;
    let key = arg_str(args.get_or_undefined(0), context)?;
    remove_query(&mut state_rc(context)?.borrow_mut().draft, &key);
    Ok(JsValue::undefined())
}

fn query_clear(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_pre_phase(context)?;
    state_rc(context)?.borrow_mut().draft.query.clear();
    Ok(JsValue::undefined())
}

fn query_to_object(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let map = query_map(&state_rc(context)?.borrow().draft);
    Ok(map_to_js_object(&map, context).into())
}

fn query_each(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let cb = args
        .get_or_undefined(0)
        .as_callable()
        .ok_or_else(|| JsNativeError::typ().with_message("each requires a callback function"))?;
    let pairs: Vec<(String, String)> = state_rc(context)?
        .borrow()
        .draft
        .query
        .iter()
        .filter(|kv| kv.enabled && !kv.key.trim().is_empty())
        .map(|kv| (kv.key.clone(), kv.value.clone()))
        .collect();
    for (k, v) in pairs {
        let entry = ObjectInitializer::new(context)
            .property(js_string!("key"), js_string!(k.as_str()), Attribute::all())
            .property(js_string!("value"), js_string!(v.as_str()), Attribute::all())
            .build();
        cb.call(&JsValue::undefined(), &[entry.into()], context)?;
    }
    Ok(JsValue::undefined())
}

fn build_req_headers(context: &mut Context) -> JsObject {
    ObjectInitializer::new(context)
        .function(NativeFunction::from_fn_ptr(hdr_get), js_string!("get"), 1)
        .function(NativeFunction::from_fn_ptr(hdr_has), js_string!("has"), 2)
        .function(NativeFunction::from_fn_ptr(hdr_add), js_string!("add"), 1)
        .function(NativeFunction::from_fn_ptr(hdr_upsert), js_string!("upsert"), 1)
        .function(NativeFunction::from_fn_ptr(hdr_remove), js_string!("remove"), 1)
        .function(NativeFunction::from_fn_ptr(hdr_to_object), js_string!("toObject"), 0)
        .function(NativeFunction::from_fn_ptr(hdr_each), js_string!("each"), 1)
        .build()
}

fn hdr_get(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let key = arg_str(args.get_or_undefined(0), context)?;
    let found = get_header(&state_rc(context)?.borrow().draft, &key);
    Ok(found.map_or(JsValue::undefined(), |v| JsValue::from(js_string!(v.as_str()))))
}

fn hdr_has(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let key = arg_str(args.get_or_undefined(0), context)?;
    let expected = args
        .get(1)
        .filter(|v| !v.is_undefined() && !v.is_null())
        .map(|v| arg_str(v, context))
        .transpose()?;
    let ok = has_header(&state_rc(context)?.borrow().draft, &key, expected.as_deref());
    Ok(JsValue::from(ok))
}

fn hdr_add(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_pre_phase(context)?;
    let (k, v) = parse_kv_arg(args, context)?;
    add_header(&mut state_rc(context)?.borrow_mut().draft, &k, &v);
    Ok(JsValue::undefined())
}

fn hdr_upsert(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_pre_phase(context)?;
    let (k, v) = parse_kv_arg(args, context)?;
    upsert_header(&mut state_rc(context)?.borrow_mut().draft, &k, &v);
    Ok(JsValue::undefined())
}

fn hdr_remove(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_pre_phase(context)?;
    let key = arg_str(args.get_or_undefined(0), context)?;
    remove_header(&mut state_rc(context)?.borrow_mut().draft, &key);
    Ok(JsValue::undefined())
}

fn hdr_to_object(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let map = headers_map(&state_rc(context)?.borrow().draft);
    Ok(map_to_js_object(&map, context).into())
}

fn hdr_each(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let cb = args
        .get_or_undefined(0)
        .as_callable()
        .ok_or_else(|| JsNativeError::typ().with_message("each requires a callback function"))?;
    let pairs = merged_headers(&state_rc(context)?.borrow().draft);
    for (k, v) in pairs {
        let entry = ObjectInitializer::new(context)
            .property(js_string!("key"), js_string!(k.as_str()), Attribute::all())
            .property(js_string!("value"), js_string!(v.as_str()), Attribute::all())
            .build();
        cb.call(&JsValue::undefined(), &[entry.into()], context)?;
    }
    Ok(JsValue::undefined())
}

fn build_req_body(context: &mut Context) -> JsObject {
    let mode_get = NativeFunction::from_fn_ptr(body_get_mode).to_js_function(context.realm());
    let raw_get = NativeFunction::from_fn_ptr(body_get_raw).to_js_function(context.realm());
    let raw_set = NativeFunction::from_fn_ptr(body_set_raw).to_js_function(context.realm());
    let urlenc_get = NativeFunction::from_fn_ptr(body_get_urlencoded).to_js_function(context.realm());
    let formdata_get = NativeFunction::from_fn_ptr(body_get_formdata).to_js_function(context.realm());
    let gql_get = NativeFunction::from_fn_ptr(body_get_graphql).to_js_function(context.realm());

    ObjectInitializer::new(context)
        .accessor(
            js_string!("mode"),
            Some(mode_get),
            None,
            Attribute::CONFIGURABLE | Attribute::ENUMERABLE,
        )
        .accessor(
            js_string!("raw"),
            Some(raw_get),
            Some(raw_set),
            Attribute::CONFIGURABLE | Attribute::ENUMERABLE,
        )
        .accessor(
            js_string!("urlencoded"),
            Some(urlenc_get),
            None,
            Attribute::CONFIGURABLE | Attribute::ENUMERABLE,
        )
        .accessor(
            js_string!("formdata"),
            Some(formdata_get),
            None,
            Attribute::CONFIGURABLE | Attribute::ENUMERABLE,
        )
        .accessor(
            js_string!("graphql"),
            Some(gql_get),
            None,
            Attribute::CONFIGURABLE | Attribute::ENUMERABLE,
        )
        .function(NativeFunction::from_fn_ptr(body_get_raw), js_string!("toString"), 0)
        .function(NativeFunction::from_fn_ptr(body_update), js_string!("update"), 1)
        .build()
}

fn body_get_mode(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let ct = state_rc(context)?.borrow().draft.content_type;
    Ok(JsValue::from(js_string!(body_mode(ct))))
}

fn body_get_raw(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let raw = state_rc(context)?.borrow().draft.body.clone();
    Ok(JsValue::from(js_string!(raw.as_str())))
}

fn body_set_raw(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_pre_phase(context)?;
    let raw = arg_str(args.get_or_undefined(0), context)?;
    update_raw_body(&mut state_rc(context)?.borrow_mut().draft, raw)
        .map_err(|msg| JsNativeError::typ().with_message(msg))?;
    Ok(JsValue::undefined())
}

fn body_update(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    require_pre_phase(context)?;
    let arg = args.get_or_undefined(0);
    let raw = if arg.as_object().is_some() {
        let val = js_to_json(arg, context, 0)?
            .ok_or_else(|| JsNativeError::typ().with_message("cannot serialize body object"))?;
        format::json(&val)
    } else {
        arg_str(arg, context)?
    };
    update_raw_body(&mut state_rc(context)?.borrow_mut().draft, raw)
        .map_err(|msg| JsNativeError::typ().with_message(msg))?;
    Ok(JsValue::undefined())
}

fn kv_fields_to_js(_content_type: ContentType, raw: &str, context: &mut Context) -> JsValue {
    let items: Vec<JsValue> = form_fields(raw)
        .into_iter()
        .map(|kv| {
            ObjectInitializer::new(context)
                .property(js_string!("key"), js_string!(kv.key.as_str()), Attribute::all())
                .property(js_string!("value"), js_string!(kv.value.as_str()), Attribute::all())
                .property(js_string!("enabled"), kv.enabled, Attribute::all())
                .build()
                .into()
        })
        .collect();
    JsArray::from_iter(items, context).into()
}

fn body_get_urlencoded(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let (ct, body) = {
        let rc = state_rc(context)?;
        let d = &rc.borrow().draft;
        (d.content_type, d.body.clone())
    };
    if ct == ContentType::Form {
        Ok(kv_fields_to_js(ct, &body, context))
    } else {
        Ok(JsArray::from_iter(std::iter::empty::<JsValue>(), context).into())
    }
}

fn body_get_formdata(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let (ct, body) = {
        let rc = state_rc(context)?;
        let d = &rc.borrow().draft;
        (d.content_type, d.body.clone())
    };
    if ct == ContentType::Multipart {
        Ok(kv_fields_to_js(ct, &body, context))
    } else {
        Ok(JsArray::from_iter(std::iter::empty::<JsValue>(), context).into())
    }
}

fn body_get_graphql(_: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let body = state_rc(context)?.borrow().draft.body.clone();
    let gql = GraphQlBody::read(&body);
    Ok(ObjectInitializer::new(context)
        .property(js_string!("query"), js_string!(gql.query.as_str()), Attribute::all())
        .property(
            js_string!("variables"),
            js_string!(gql.variables.as_str()),
            Attribute::all(),
        )
        .property(
            js_string!("operationName"),
            js_string!(gql.operation_name.as_str()),
            Attribute::all(),
        )
        .build()
        .into())
}
