//! Standard WHATWG `URL` and `URLSearchParams` backed by Rust's `url` crate.

use crate::state::{arg_str, array_len, state_rc};
use boa_engine::context::intrinsics::StandardConstructor;
use boa_engine::object::builtins::JsArray;
use boa_engine::object::{ConstructorBuilder, ObjectInitializer};
use boa_engine::property::{Attribute, PropertyKey};
use boa_engine::{Context, JsArgs, JsNativeError, JsObject, JsResult, JsValue, NativeFunction, js_string};
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone)]
enum ParamsBacking {
    Linked(Rc<RefCell<url::Url>>),
    Owned(Rc<RefCell<Vec<(String, String)>>>),
}

impl ParamsBacking {
    fn tag(&self, id: usize) -> String {
        match self {
            Self::Linked(_) => format!("L:{id}"),
            Self::Owned(_) => format!("O:{id}"),
        }
    }
}

impl ParamsBacking {
    fn snapshot(&self) -> Vec<(String, String)> {
        match self {
            Self::Linked(url_rc) => url_rc
                .borrow()
                .query_pairs()
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect(),
            Self::Owned(pairs) => pairs.borrow().clone(),
        }
    }

    fn apply_pairs(&self, pairs: &[(String, String)]) {
        match self {
            Self::Linked(url_rc) => {
                let mut url = url_rc.borrow_mut();
                if pairs.is_empty() {
                    url.set_query(None);
                } else {
                    let mut serializer = url.query_pairs_mut();
                    serializer.clear();
                    for (k, v) in pairs {
                        serializer.append_pair(k, v);
                    }
                }
            }
            Self::Owned(list) => {
                *list.borrow_mut() = pairs.to_vec();
            }
        }
    }
}

pub(crate) fn install(context: &mut Context) -> JsResult<()> {
    let params_ctor = build_url_search_params_ctor(context);
    context.register_global_property(
        js_string!("URLSearchParams"),
        params_ctor.constructor(),
        Attribute::all(),
    )?;

    let url_ctor = build_url_ctor(context);
    context.register_global_property(js_string!("URL"), url_ctor.constructor(), Attribute::all())
}

fn build_url_search_params_ctor(context: &mut Context) -> StandardConstructor {
    let mut builder = ConstructorBuilder::new(context, NativeFunction::from_fn_ptr(params_construct));
    builder
        .name("URLSearchParams")
        .length(1)
        .method(NativeFunction::from_fn_ptr(params_get), js_string!("get"), 1)
        .method(NativeFunction::from_fn_ptr(params_get_all), js_string!("getAll"), 1)
        .method(NativeFunction::from_fn_ptr(params_has), js_string!("has"), 1)
        .method(NativeFunction::from_fn_ptr(params_set), js_string!("set"), 2)
        .method(NativeFunction::from_fn_ptr(params_append), js_string!("append"), 2)
        .method(NativeFunction::from_fn_ptr(params_delete), js_string!("delete"), 1)
        .method(NativeFunction::from_fn_ptr(params_to_string), js_string!("toString"), 0)
        .method(NativeFunction::from_fn_ptr(params_for_each), js_string!("forEach"), 1)
        .method(NativeFunction::from_fn_ptr(params_entries), js_string!("entries"), 0)
        .method(NativeFunction::from_fn_ptr(params_keys), js_string!("keys"), 0)
        .method(NativeFunction::from_fn_ptr(params_values), js_string!("values"), 0);
    builder.build()
}

fn build_url_ctor(context: &mut Context) -> StandardConstructor {
    let href_get = NativeFunction::from_fn_ptr(url_get_href).to_js_function(context.realm());
    let href_set = NativeFunction::from_fn_ptr(url_set_href).to_js_function(context.realm());
    let origin_get = NativeFunction::from_fn_ptr(url_get_origin).to_js_function(context.realm());
    let proto_get = NativeFunction::from_fn_ptr(url_get_protocol).to_js_function(context.realm());
    let proto_set = NativeFunction::from_fn_ptr(url_set_protocol).to_js_function(context.realm());
    let host_get = NativeFunction::from_fn_ptr(url_get_host).to_js_function(context.realm());
    let host_set = NativeFunction::from_fn_ptr(url_set_host).to_js_function(context.realm());
    let hostname_get = NativeFunction::from_fn_ptr(url_get_hostname).to_js_function(context.realm());
    let hostname_set = NativeFunction::from_fn_ptr(url_set_hostname).to_js_function(context.realm());
    let port_get = NativeFunction::from_fn_ptr(url_get_port).to_js_function(context.realm());
    let port_set = NativeFunction::from_fn_ptr(url_set_port).to_js_function(context.realm());
    let path_get = NativeFunction::from_fn_ptr(url_get_pathname).to_js_function(context.realm());
    let path_set = NativeFunction::from_fn_ptr(url_set_pathname).to_js_function(context.realm());
    let search_get = NativeFunction::from_fn_ptr(url_get_search).to_js_function(context.realm());
    let search_set = NativeFunction::from_fn_ptr(url_set_search).to_js_function(context.realm());
    let hash_get = NativeFunction::from_fn_ptr(url_get_hash).to_js_function(context.realm());
    let hash_set = NativeFunction::from_fn_ptr(url_set_hash).to_js_function(context.realm());
    let sp_get = NativeFunction::from_fn_ptr(url_get_search_params).to_js_function(context.realm());

    let attr = Attribute::CONFIGURABLE | Attribute::ENUMERABLE;
    let mut builder = ConstructorBuilder::new(context, NativeFunction::from_fn_ptr(url_construct));
    builder
        .name("URL")
        .length(2)
        .accessor(js_string!("href"), Some(href_get), Some(href_set), attr)
        .accessor(js_string!("origin"), Some(origin_get), None, attr)
        .accessor(js_string!("protocol"), Some(proto_get), Some(proto_set), attr)
        .accessor(js_string!("host"), Some(host_get), Some(host_set), attr)
        .accessor(js_string!("hostname"), Some(hostname_get), Some(hostname_set), attr)
        .accessor(js_string!("port"), Some(port_get), Some(port_set), attr)
        .accessor(js_string!("pathname"), Some(path_get), Some(path_set), attr)
        .accessor(js_string!("search"), Some(search_get), Some(search_set), attr)
        .accessor(js_string!("hash"), Some(hash_get), Some(hash_set), attr)
        .accessor(js_string!("searchParams"), Some(sp_get), None, attr)
        .method(NativeFunction::from_fn_ptr(url_get_href), js_string!("toString"), 0)
        .method(NativeFunction::from_fn_ptr(url_get_href), js_string!("toJSON"), 0);
    builder.build()
}

fn prototype_of(global_name: &str, context: &mut Context) -> JsResult<JsObject> {
    let ctor = context.global_object().get(js_string!(global_name), context)?;
    let ctor_obj = ctor
        .as_object()
        .ok_or_else(|| JsNativeError::typ().with_message("missing global constructor"))?;
    let proto = ctor_obj.get(js_string!("prototype"), context)?;
    proto.as_object().ok_or_else(|| {
        JsNativeError::typ()
            .with_message("missing constructor prototype")
            .into()
    })
}

fn url_construct(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let raw = arg_str(args.get_or_undefined(0), context)?;
    let parsed = if args.get(1).is_some_and(|b| !b.is_undefined()) {
        let base_str = arg_str(args.get_or_undefined(1), context)?;
        let base = url::Url::parse(&base_str)
            .map_err(|err| JsNativeError::typ().with_message(format!("Invalid base URL: {err}")))?;
        base.join(&raw)
            .map_err(|err| JsNativeError::typ().with_message(format!("Invalid URL: {err}")))?
    } else {
        url::Url::parse(&raw).map_err(|err| JsNativeError::typ().with_message(format!("Invalid URL: {err}")))?
    };
    let proto = prototype_of("URL", context)?;
    let id = {
        let rc = state_rc(context)?;
        let mut st = rc.borrow_mut();
        let id = st.urls.len();
        st.urls.push(Rc::new(RefCell::new(parsed)));
        id
    };
    let obj = ObjectInitializer::with_native_data_and_proto(id, proto, context).build();
    Ok(obj.into())
}

fn url_data(this: &JsValue, context: &Context) -> JsResult<Rc<RefCell<url::Url>>> {
    let obj = this
        .as_object()
        .ok_or_else(|| JsNativeError::typ().with_message("Illegal invocation on URL"))?;
    let id = obj
        .downcast_ref::<usize>()
        .map(|v| *v)
        .ok_or_else(|| JsNativeError::typ().with_message("Illegal invocation on URL"))?;
    state_rc(context)?
        .borrow()
        .urls
        .get(id)
        .cloned()
        .ok_or_else(|| JsNativeError::typ().with_message("Illegal invocation on URL").into())
}

fn url_id(this: &JsValue) -> JsResult<usize> {
    let obj = this
        .as_object()
        .ok_or_else(|| JsNativeError::typ().with_message("Illegal invocation on URL"))?;
    obj.downcast_ref::<usize>()
        .map(|v| *v)
        .ok_or_else(|| JsNativeError::typ().with_message("Illegal invocation on URL").into())
}

fn url_get_href(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let url = url_data(this, context)?;
    let href = url.borrow().as_str().to_string();
    Ok(JsValue::from(js_string!(href.as_str())))
}

fn url_set_href(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let url = url_data(this, context)?;
    let raw = arg_str(args.get_or_undefined(0), context)?;
    let parsed =
        url::Url::parse(&raw).map_err(|err| JsNativeError::typ().with_message(format!("Invalid URL: {err}")))?;
    *url.borrow_mut() = parsed;
    Ok(JsValue::undefined())
}

fn url_get_origin(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let url = url_data(this, context)?;
    let origin = url.borrow().origin().ascii_serialization();
    Ok(JsValue::from(js_string!(origin.as_str())))
}

fn url_get_protocol(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let url = url_data(this, context)?;
    let proto = format!("{}:", url.borrow().scheme());
    Ok(JsValue::from(js_string!(proto.as_str())))
}

fn url_set_protocol(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let url = url_data(this, context)?;
    let val = arg_str(args.get_or_undefined(0), context)?;
    let scheme = val.trim_end_matches(':');
    let _ = url.borrow_mut().set_scheme(scheme);
    Ok(JsValue::undefined())
}

fn url_get_host(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let url = url_data(this, context)?;
    let borrowed = url.borrow();
    let host = borrowed.host_str().unwrap_or_default();
    let out = match borrowed.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.to_string(),
    };
    Ok(JsValue::from(js_string!(out.as_str())))
}

fn url_set_host(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let url = url_data(this, context)?;
    let val = arg_str(args.get_or_undefined(0), context)?;
    let mut borrowed = url.borrow_mut();
    if let Some((h, p)) = val.split_once(':') {
        let _ = borrowed.set_host(Some(h));
        let _ = borrowed.set_port(p.parse::<u16>().ok());
    } else {
        let _ = borrowed.set_host(Some(&val));
    }
    Ok(JsValue::undefined())
}

fn url_get_hostname(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let url = url_data(this, context)?;
    let out = url.borrow().host_str().unwrap_or_default().to_string();
    Ok(JsValue::from(js_string!(out.as_str())))
}

fn url_set_hostname(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let url = url_data(this, context)?;
    let val = arg_str(args.get_or_undefined(0), context)?;
    let _ = url.borrow_mut().set_host(Some(&val));
    Ok(JsValue::undefined())
}

fn url_get_port(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let url = url_data(this, context)?;
    let out = url.borrow().port().map_or_else(String::new, |p| p.to_string());
    Ok(JsValue::from(js_string!(out.as_str())))
}

fn url_set_port(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let url = url_data(this, context)?;
    let val = arg_str(args.get_or_undefined(0), context)?;
    let port = if val.is_empty() { None } else { val.parse::<u16>().ok() };
    let _ = url.borrow_mut().set_port(port);
    Ok(JsValue::undefined())
}

fn url_get_pathname(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let url = url_data(this, context)?;
    let out = url.borrow().path().to_string();
    Ok(JsValue::from(js_string!(out.as_str())))
}

fn url_set_pathname(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let url = url_data(this, context)?;
    let val = arg_str(args.get_or_undefined(0), context)?;
    url.borrow_mut().set_path(&val);
    Ok(JsValue::undefined())
}

fn url_get_search(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let url = url_data(this, context)?;
    let out = match url.borrow().query() {
        Some(q) if !q.is_empty() => format!("?{q}"),
        _ => String::new(),
    };
    Ok(JsValue::from(js_string!(out.as_str())))
}

fn url_set_search(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let url = url_data(this, context)?;
    let val = arg_str(args.get_or_undefined(0), context)?;
    let stripped = val.strip_prefix('?').unwrap_or(&val);
    url.borrow_mut().set_query((!stripped.is_empty()).then_some(stripped));
    Ok(JsValue::undefined())
}

fn url_get_hash(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let url = url_data(this, context)?;
    let out = match url.borrow().fragment() {
        Some(f) if !f.is_empty() => format!("#{f}"),
        _ => String::new(),
    };
    Ok(JsValue::from(js_string!(out.as_str())))
}

fn url_set_hash(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let url = url_data(this, context)?;
    let val = arg_str(args.get_or_undefined(0), context)?;
    let stripped = val.strip_prefix('#').unwrap_or(&val);
    url.borrow_mut()
        .set_fragment((!stripped.is_empty()).then_some(stripped));
    Ok(JsValue::undefined())
}

fn url_get_search_params(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let id = url_id(this)?;
    let _ = url_data(this, context)?;
    let proto = prototype_of("URLSearchParams", context)?;
    let obj = ObjectInitializer::with_native_data_and_proto(format!("L:{id}"), proto, context).build();
    Ok(obj.into())
}

fn params_construct(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let first = args.get_or_undefined(0);
    let mut pairs = Vec::new();
    if !first.is_undefined() && !first.is_null() {
        if let Some(obj) = first.as_object() {
            if obj.is_array() {
                let len = array_len(&obj, context)?;
                for i in 0..len {
                    let item = obj.get(i, context)?;
                    if let Some(sub) = item.as_object() {
                        let k = arg_str(&sub.get(0, context)?, context)?;
                        let v = arg_str(&sub.get(1, context)?, context)?;
                        pairs.push((k, v));
                    }
                }
            } else {
                for key in obj.own_property_keys(context)? {
                    if let PropertyKey::String(k_js) = key {
                        let k = k_js.to_std_string_escaped();
                        let v = arg_str(&obj.get(k_js, context)?, context)?;
                        pairs.push((k, v));
                    }
                }
            }
        } else {
            let text = arg_str(first, context)?;
            let query = text.strip_prefix('?').unwrap_or(&text);
            for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
                pairs.push((k.into_owned(), v.into_owned()));
            }
        }
    }
    let id = {
        let rc = state_rc(context)?;
        let mut st = rc.borrow_mut();
        let id = st.url_params.len();
        st.url_params.push(Rc::new(RefCell::new(pairs)));
        id
    };
    let proto = prototype_of("URLSearchParams", context)?;
    let tag = ParamsBacking::Owned(Rc::default()).tag(id);
    let obj = ObjectInitializer::with_native_data_and_proto(tag, proto, context).build();
    Ok(obj.into())
}

fn params_data(this: &JsValue, context: &Context) -> JsResult<ParamsBacking> {
    let obj = this
        .as_object()
        .ok_or_else(|| JsNativeError::typ().with_message("Illegal invocation on URLSearchParams"))?;
    let tag = obj
        .downcast_ref::<String>()
        .map(|s| s.clone())
        .ok_or_else(|| JsNativeError::typ().with_message("Illegal invocation on URLSearchParams"))?;
    let rc = state_rc(context)?;
    let st = rc.borrow();
    if let Some(rest) = tag.strip_prefix("L:")
        && let Ok(id) = rest.parse::<usize>()
        && let Some(u) = st.urls.get(id)
    {
        return Ok(ParamsBacking::Linked(u.clone()));
    }
    if let Some(rest) = tag.strip_prefix("O:")
        && let Ok(id) = rest.parse::<usize>()
        && let Some(p) = st.url_params.get(id)
    {
        return Ok(ParamsBacking::Owned(p.clone()));
    }
    Err(JsNativeError::typ()
        .with_message("Illegal invocation on URLSearchParams")
        .into())
}

fn params_get(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let name = arg_str(args.get_or_undefined(0), context)?;
    let pairs = params_data(this, context)?.snapshot();
    match pairs.into_iter().find(|(k, _)| k == &name) {
        Some((_, v)) => Ok(JsValue::from(js_string!(v.as_str()))),
        None => Ok(JsValue::null()),
    }
}

fn params_get_all(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let name = arg_str(args.get_or_undefined(0), context)?;
    let items: Vec<JsValue> = params_data(this, context)?
        .snapshot()
        .into_iter()
        .filter(|(k, _)| k == &name)
        .map(|(_, v)| JsValue::from(js_string!(v.as_str())))
        .collect();
    Ok(JsArray::from_iter(items, context).into())
}

fn params_has(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let name = arg_str(args.get_or_undefined(0), context)?;
    let expected = if args.get(1).is_some_and(|v| !v.is_undefined()) {
        Some(arg_str(args.get_or_undefined(1), context)?)
    } else {
        None
    };
    let found = params_data(this, context)?
        .snapshot()
        .into_iter()
        .any(|(k, v)| k == name && expected.as_ref().is_none_or(|e| e == &v));
    Ok(JsValue::from(found))
}

fn params_set(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let name = arg_str(args.get_or_undefined(0), context)?;
    let value = arg_str(args.get_or_undefined(1), context)?;
    let backing = params_data(this, context)?;
    let mut pairs = backing.snapshot();
    let mut replaced = false;
    pairs.retain_mut(|(k, v)| {
        if *k == name {
            if !replaced {
                *v = value.clone();
                replaced = true;
                true
            } else {
                false
            }
        } else {
            true
        }
    });
    if !replaced {
        pairs.push((name, value));
    }
    backing.apply_pairs(&pairs);
    Ok(JsValue::undefined())
}

fn params_append(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let name = arg_str(args.get_or_undefined(0), context)?;
    let value = arg_str(args.get_or_undefined(1), context)?;
    let backing = params_data(this, context)?;
    let mut pairs = backing.snapshot();
    pairs.push((name, value));
    backing.apply_pairs(&pairs);
    Ok(JsValue::undefined())
}

fn params_delete(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let name = arg_str(args.get_or_undefined(0), context)?;
    let expected = if args.get(1).is_some_and(|v| !v.is_undefined()) {
        Some(arg_str(args.get_or_undefined(1), context)?)
    } else {
        None
    };
    let backing = params_data(this, context)?;
    let mut pairs = backing.snapshot();
    pairs.retain(|(k, v)| !(k == &name && expected.as_ref().is_none_or(|e| e == v)));
    backing.apply_pairs(&pairs);
    Ok(JsValue::undefined())
}

fn params_to_string(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let pairs = params_data(this, context)?.snapshot();
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        serializer.append_pair(&k, &v);
    }
    let out = serializer.finish();
    Ok(JsValue::from(js_string!(out.as_str())))
}

fn params_for_each(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let cb = args
        .get_or_undefined(0)
        .as_callable()
        .ok_or_else(|| JsNativeError::typ().with_message("URLSearchParams.forEach requires a callback"))?;
    let this_arg = args.get_or_undefined(1);
    for (k, v) in params_data(this, context)?.snapshot() {
        cb.call(
            this_arg,
            &[
                JsValue::from(js_string!(v.as_str())),
                JsValue::from(js_string!(k.as_str())),
                this.clone(),
            ],
            context,
        )?;
    }
    Ok(JsValue::undefined())
}

fn params_entries(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let entries: Vec<JsValue> = params_data(this, context)?
        .snapshot()
        .into_iter()
        .map(|(k, v)| {
            JsArray::from_iter(
                [
                    JsValue::from(js_string!(k.as_str())),
                    JsValue::from(js_string!(v.as_str())),
                ],
                context,
            )
            .into()
        })
        .collect();
    Ok(JsArray::from_iter(entries, context).into())
}

fn params_keys(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let keys: Vec<JsValue> = params_data(this, context)?
        .snapshot()
        .into_iter()
        .map(|(k, _)| JsValue::from(js_string!(k.as_str())))
        .collect();
    Ok(JsArray::from_iter(keys, context).into())
}

fn params_values(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let vals: Vec<JsValue> = params_data(this, context)?
        .snapshot()
        .into_iter()
        .map(|(_, v)| JsValue::from(js_string!(v.as_str())))
        .collect();
    Ok(JsArray::from_iter(vals, context).into())
}
