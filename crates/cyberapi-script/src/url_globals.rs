//! Standard WHATWG `URL` and `URLSearchParams` backed by Rust's `url` crate.

use crate::lazy::define_lazy_global;
use crate::state::{SharedState, arg_str, array_len, throw_type};
use rquickjs::function::{Constructor, Opt, This};
use rquickjs::object::{Accessor, Property};
use rquickjs::{Array, Atom, Ctx, Function, Object, Result, Value};
use std::cell::RefCell;
use std::rc::Rc;

const URL_ID_PROP: &str = "__cyberapiUrlId";
const PARAMS_TAG_PROP: &str = "__cyberapiParamsTag";

#[derive(Clone)]
enum ParamsBacking {
    Linked(Rc<RefCell<url::Url>>),
    Owned(Rc<RefCell<Vec<(String, String)>>>),
}

impl ParamsBacking {
    fn tag(is_linked: bool, id: usize) -> String {
        if is_linked {
            format!("L:{id}")
        } else {
            format!("O:{id}")
        }
    }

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

pub(crate) fn install<'js>(ctx: &Ctx<'js>, state: &SharedState) -> Result<()> {
    let sp_state = state.clone();
    define_lazy_global(ctx, "URLSearchParams", move |c| {
        build_url_search_params_ctor(c, &sp_state).map(Constructor::into_value)
    })?;

    let u_state = state.clone();
    define_lazy_global(ctx, "URL", move |c| {
        build_url_ctor(c, &u_state).map(Constructor::into_value)
    })
}

fn build_url_search_params_ctor<'js>(ctx: &Ctx<'js>, state: &SharedState) -> Result<Constructor<'js>> {
    let proto = Object::new(ctx.clone())?;

    attach_sp_method(ctx, &proto, "get", 1, state, params_get)?;
    attach_sp_method(ctx, &proto, "getAll", 1, state, params_get_all)?;
    attach_sp_method(ctx, &proto, "has", 1, state, params_has)?;
    attach_sp_method(ctx, &proto, "set", 2, state, params_set)?;
    attach_sp_method(ctx, &proto, "append", 2, state, params_append)?;
    attach_sp_method(ctx, &proto, "delete", 1, state, params_delete)?;
    attach_sp_method(ctx, &proto, "toString", 0, state, params_to_string)?;
    attach_sp_method(ctx, &proto, "forEach", 1, state, params_for_each)?;
    attach_sp_method(ctx, &proto, "entries", 0, state, params_entries)?;
    attach_sp_method(ctx, &proto, "keys", 0, state, params_keys)?;
    attach_sp_method(ctx, &proto, "values", 0, state, params_values)?;

    let st = state.clone();
    let ctor = Constructor::new_prototype(ctx, proto, move |c: Ctx<'js>, first: Opt<Value<'js>>| {
        params_construct(&c, &st, first)
    })?;
    ctor.set_name("URLSearchParams")?;
    ctor.set_length(1)?;
    Ok(ctor)
}

fn attach_sp_method<'js>(
    ctx: &Ctx<'js>,
    proto: &Object<'js>,
    name: &str,
    len: usize,
    state: &SharedState,
    handler: fn(&Ctx<'js>, &ParamsBacking, &Value<'js>, &[Value<'js>]) -> Result<Value<'js>>,
) -> Result<()> {
    let st = state.clone();
    let f = Function::new(
        ctx.clone(),
        move |c: Ctx<'js>, this: This<Value<'js>>, args: rquickjs::function::Rest<Value<'js>>| {
            let backing = params_data(&c, &st, &this.0)?;
            handler(&c, &backing, &this.0, &args.0)
        },
    )?
    .with_length(len)?;
    proto.set(name, f)
}

fn build_url_ctor<'js>(ctx: &Ctx<'js>, state: &SharedState) -> Result<Constructor<'js>> {
    let proto = Object::new(ctx.clone())?;

    attach_url_accessor(&proto, "href", state, url_get_href, Some(url_set_href))?;
    attach_url_accessor(&proto, "origin", state, url_get_origin, None)?;
    attach_url_accessor(&proto, "protocol", state, url_get_protocol, Some(url_set_protocol))?;
    attach_url_accessor(&proto, "host", state, url_get_host, Some(url_set_host))?;
    attach_url_accessor(&proto, "hostname", state, url_get_hostname, Some(url_set_hostname))?;
    attach_url_accessor(&proto, "port", state, url_get_port, Some(url_set_port))?;
    attach_url_accessor(&proto, "pathname", state, url_get_pathname, Some(url_set_pathname))?;
    attach_url_accessor(&proto, "search", state, url_get_search, Some(url_set_search))?;
    attach_url_accessor(&proto, "hash", state, url_get_hash, Some(url_set_hash))?;

    {
        let st = state.clone();
        let getter = move |c: Ctx<'js>, this: This<Value<'js>>| -> Result<Value<'js>> {
            let id = url_id(&c, &this.0)?;
            let _ = url_data(&c, &st, &this.0)?;
            let sp_ctor: Object<'js> = c.globals().get("URLSearchParams")?;
            let sp_proto: Object<'js> = sp_ctor.get("prototype")?;
            let obj = Object::new_proto(c.clone(), Some(&sp_proto))?;
            obj.prop(PARAMS_TAG_PROP, Property::from(ParamsBacking::tag(true, id)))?;
            Ok(obj.into_value())
        };
        proto.prop("searchParams", Accessor::from(getter).enumerable().configurable())?;
    }

    for name in ["toString", "toJSON"] {
        let st = state.clone();
        let f = Function::new(ctx.clone(), move |c: Ctx<'js>, this: This<Value<'js>>| {
            let u = url_data(&c, &st, &this.0)?;
            url_get_href(&c, &u)
        })?
        .with_length(0)?;
        proto.set(name, f)?;
    }

    let st = state.clone();
    let ctor = Constructor::new_prototype(
        ctx,
        proto,
        move |c: Ctx<'js>, raw: Opt<Value<'js>>, base: Opt<Value<'js>>| url_construct(&c, &st, raw, base),
    )?;
    ctor.set_name("URL")?;
    ctor.set_length(2)?;
    Ok(ctor)
}

type UrlGetter<'js> = fn(&Ctx<'js>, &Rc<RefCell<url::Url>>) -> Result<Value<'js>>;
type UrlSetter<'js> = fn(&Ctx<'js>, &Rc<RefCell<url::Url>>, &Value<'js>) -> Result<()>;

fn attach_url_accessor<'js>(
    proto: &Object<'js>,
    name: &str,
    state: &SharedState,
    get_fn: UrlGetter<'js>,
    set_fn: Option<UrlSetter<'js>>,
) -> Result<()> {
    let st_get = state.clone();
    let getter = move |c: Ctx<'js>, this: This<Value<'js>>| -> Result<Value<'js>> {
        let url = url_data(&c, &st_get, &this.0)?;
        get_fn(&c, &url)
    };
    if let Some(setter_fn) = set_fn {
        let st_set = state.clone();
        let setter = move |c: Ctx<'js>, this: This<Value<'js>>, val: Opt<Value<'js>>| -> Result<()> {
            let url = url_data(&c, &st_set, &this.0)?;
            let v = val.0.unwrap_or_else(|| Value::new_undefined(c.clone()));
            setter_fn(&c, &url, &v)
        };
        proto.prop(name, Accessor::from(getter).set(setter).enumerable().configurable())
    } else {
        proto.prop(name, Accessor::from(getter).enumerable().configurable())
    }
}

fn url_construct<'js>(
    ctx: &Ctx<'js>,
    state: &SharedState,
    raw_arg: Opt<Value<'js>>,
    base_arg: Opt<Value<'js>>,
) -> Result<Value<'js>> {
    let raw_val = raw_arg.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let raw = arg_str(ctx, &raw_val)?;
    let parsed = if let Some(base_val) = base_arg.0.filter(|b| !b.is_undefined()) {
        let base_str = arg_str(ctx, &base_val)?;
        let base = url::Url::parse(&base_str).map_err(|err| throw_type(ctx, &format!("Invalid base URL: {err}")))?;
        base.join(&raw)
            .map_err(|err| throw_type(ctx, &format!("Invalid URL: {err}")))?
    } else {
        url::Url::parse(&raw).map_err(|err| throw_type(ctx, &format!("Invalid URL: {err}")))?
    };
    let id = {
        let mut st = state.borrow_mut();
        let id = st.urls.len();
        st.urls.push(Rc::new(RefCell::new(parsed)));
        id
    };
    let obj = Object::new(ctx.clone())?;
    obj.prop(URL_ID_PROP, Property::from(id as f64))?;
    Ok(obj.into_value())
}

fn url_id<'js>(ctx: &Ctx<'js>, this: &Value<'js>) -> Result<usize> {
    let obj = this
        .as_object()
        .ok_or_else(|| throw_type(ctx, "Illegal invocation on URL"))?;
    let val: Value<'js> = obj.get(URL_ID_PROP)?;
    let num = val
        .as_number()
        .ok_or_else(|| throw_type(ctx, "Illegal invocation on URL"))?;
    usize::try_from(num as i64).map_err(|_| throw_type(ctx, "Illegal invocation on URL"))
}

fn url_data<'js>(ctx: &Ctx<'js>, state: &SharedState, this: &Value<'js>) -> Result<Rc<RefCell<url::Url>>> {
    let id = url_id(ctx, this)?;
    state
        .borrow()
        .urls
        .get(id)
        .cloned()
        .ok_or_else(|| throw_type(ctx, "Illegal invocation on URL"))
}

fn js_str<'js>(ctx: &Ctx<'js>, s: &str) -> Result<Value<'js>> {
    rquickjs::String::from_str(ctx.clone(), s).map(rquickjs::String::into_value)
}

fn url_get_href<'js>(ctx: &Ctx<'js>, url: &Rc<RefCell<url::Url>>) -> Result<Value<'js>> {
    js_str(ctx, url.borrow().as_str())
}

fn url_set_href<'js>(ctx: &Ctx<'js>, url: &Rc<RefCell<url::Url>>, val: &Value<'js>) -> Result<()> {
    let raw = arg_str(ctx, val)?;
    let parsed = url::Url::parse(&raw).map_err(|err| throw_type(ctx, &format!("Invalid URL: {err}")))?;
    *url.borrow_mut() = parsed;
    Ok(())
}

fn url_get_origin<'js>(ctx: &Ctx<'js>, url: &Rc<RefCell<url::Url>>) -> Result<Value<'js>> {
    js_str(ctx, &url.borrow().origin().ascii_serialization())
}

fn url_get_protocol<'js>(ctx: &Ctx<'js>, url: &Rc<RefCell<url::Url>>) -> Result<Value<'js>> {
    js_str(ctx, &format!("{}:", url.borrow().scheme()))
}

fn url_set_protocol<'js>(ctx: &Ctx<'js>, url: &Rc<RefCell<url::Url>>, val: &Value<'js>) -> Result<()> {
    let text = arg_str(ctx, val)?;
    let scheme = text.trim_end_matches(':');
    let _ = url.borrow_mut().set_scheme(scheme);
    Ok(())
}

fn url_get_host<'js>(ctx: &Ctx<'js>, url: &Rc<RefCell<url::Url>>) -> Result<Value<'js>> {
    let borrowed = url.borrow();
    let host = borrowed.host_str().unwrap_or_default();
    let out = match borrowed.port() {
        Some(p) => format!("{host}:{p}"),
        None => host.to_string(),
    };
    js_str(ctx, &out)
}

fn url_set_host<'js>(ctx: &Ctx<'js>, url: &Rc<RefCell<url::Url>>, val: &Value<'js>) -> Result<()> {
    let text = arg_str(ctx, val)?;
    let mut borrowed = url.borrow_mut();
    if let Some((h, p)) = text.split_once(':') {
        let _ = borrowed.set_host(Some(h));
        let _ = borrowed.set_port(p.parse::<u16>().ok());
    } else {
        let _ = borrowed.set_host(Some(&text));
    }
    Ok(())
}

fn url_get_hostname<'js>(ctx: &Ctx<'js>, url: &Rc<RefCell<url::Url>>) -> Result<Value<'js>> {
    js_str(ctx, url.borrow().host_str().unwrap_or_default())
}

fn url_set_hostname<'js>(ctx: &Ctx<'js>, url: &Rc<RefCell<url::Url>>, val: &Value<'js>) -> Result<()> {
    let text = arg_str(ctx, val)?;
    let _ = url.borrow_mut().set_host(Some(&text));
    Ok(())
}

fn url_get_port<'js>(ctx: &Ctx<'js>, url: &Rc<RefCell<url::Url>>) -> Result<Value<'js>> {
    let out = url.borrow().port().map_or_else(String::new, |p| p.to_string());
    js_str(ctx, &out)
}

fn url_set_port<'js>(ctx: &Ctx<'js>, url: &Rc<RefCell<url::Url>>, val: &Value<'js>) -> Result<()> {
    let text = arg_str(ctx, val)?;
    let port = if text.is_empty() {
        None
    } else {
        text.parse::<u16>().ok()
    };
    let _ = url.borrow_mut().set_port(port);
    Ok(())
}

fn url_get_pathname<'js>(ctx: &Ctx<'js>, url: &Rc<RefCell<url::Url>>) -> Result<Value<'js>> {
    js_str(ctx, url.borrow().path())
}

fn url_set_pathname<'js>(ctx: &Ctx<'js>, url: &Rc<RefCell<url::Url>>, val: &Value<'js>) -> Result<()> {
    let text = arg_str(ctx, val)?;
    url.borrow_mut().set_path(&text);
    Ok(())
}

fn url_get_search<'js>(ctx: &Ctx<'js>, url: &Rc<RefCell<url::Url>>) -> Result<Value<'js>> {
    let out = match url.borrow().query() {
        Some(q) if !q.is_empty() => format!("?{q}"),
        _ => String::new(),
    };
    js_str(ctx, &out)
}

fn url_set_search<'js>(ctx: &Ctx<'js>, url: &Rc<RefCell<url::Url>>, val: &Value<'js>) -> Result<()> {
    let text = arg_str(ctx, val)?;
    let stripped = text.strip_prefix('?').unwrap_or(&text);
    url.borrow_mut().set_query((!stripped.is_empty()).then_some(stripped));
    Ok(())
}

fn url_get_hash<'js>(ctx: &Ctx<'js>, url: &Rc<RefCell<url::Url>>) -> Result<Value<'js>> {
    let out = match url.borrow().fragment() {
        Some(f) if !f.is_empty() => format!("#{f}"),
        _ => String::new(),
    };
    js_str(ctx, &out)
}

fn url_set_hash<'js>(ctx: &Ctx<'js>, url: &Rc<RefCell<url::Url>>, val: &Value<'js>) -> Result<()> {
    let text = arg_str(ctx, val)?;
    let stripped = text.strip_prefix('#').unwrap_or(&text);
    url.borrow_mut()
        .set_fragment((!stripped.is_empty()).then_some(stripped));
    Ok(())
}

fn params_construct<'js>(ctx: &Ctx<'js>, state: &SharedState, first: Opt<Value<'js>>) -> Result<Value<'js>> {
    let first = first.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let mut pairs = Vec::new();
    if !first.is_undefined() && !first.is_null() {
        if let Some(obj) = first.as_object() {
            if obj.is_array() {
                let len = array_len(obj);
                for i in 0..len {
                    let item: Value<'js> = obj.get(u32::try_from(i).unwrap_or(u32::MAX))?;
                    if let Some(sub) = item.as_object() {
                        let k_val: Value<'js> = sub.get(0u32)?;
                        let v_val: Value<'js> = sub.get(1u32)?;
                        pairs.push((arg_str(ctx, &k_val)?, arg_str(ctx, &v_val)?));
                    }
                }
            } else {
                for key_res in obj.keys::<Atom<'js>>() {
                    let atom = key_res?;
                    let k = atom.to_string_lossy()?;
                    let v_val: Value<'js> = obj.get(atom)?;
                    pairs.push((k, arg_str(ctx, &v_val)?));
                }
            }
        } else {
            let text = arg_str(ctx, &first)?;
            let query = text.strip_prefix('?').unwrap_or(&text);
            for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
                pairs.push((k.into_owned(), v.into_owned()));
            }
        }
    }
    let id = {
        let mut st = state.borrow_mut();
        let id = st.url_params.len();
        st.url_params.push(Rc::new(RefCell::new(pairs)));
        id
    };
    let obj = Object::new(ctx.clone())?;
    obj.prop(PARAMS_TAG_PROP, Property::from(ParamsBacking::tag(false, id)))?;
    Ok(obj.into_value())
}

fn params_data<'js>(ctx: &Ctx<'js>, state: &SharedState, this: &Value<'js>) -> Result<ParamsBacking> {
    let obj = this
        .as_object()
        .ok_or_else(|| throw_type(ctx, "Illegal invocation on URLSearchParams"))?;
    let tag: String = obj
        .get::<_, Option<String>>(PARAMS_TAG_PROP)?
        .ok_or_else(|| throw_type(ctx, "Illegal invocation on URLSearchParams"))?;
    let st = state.borrow();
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
    Err(throw_type(ctx, "Illegal invocation on URLSearchParams"))
}

fn params_get<'js>(
    ctx: &Ctx<'js>,
    backing: &ParamsBacking,
    _this: &Value<'js>,
    args: &[Value<'js>],
) -> Result<Value<'js>> {
    let arg0 = args
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let name = arg_str(ctx, &arg0)?;
    match backing.snapshot().into_iter().find(|(k, _)| k == &name) {
        Some((_, v)) => js_str(ctx, &v),
        None => Ok(Value::new_null(ctx.clone())),
    }
}

fn params_get_all<'js>(
    ctx: &Ctx<'js>,
    backing: &ParamsBacking,
    _this: &Value<'js>,
    args: &[Value<'js>],
) -> Result<Value<'js>> {
    let arg0 = args
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let name = arg_str(ctx, &arg0)?;
    let arr = Array::new(ctx.clone())?;
    let mut idx = 0;
    for (k, v) in backing.snapshot() {
        if k == name {
            arr.set(idx, v)?;
            idx += 1;
        }
    }
    Ok(arr.into_value())
}

fn params_has<'js>(
    ctx: &Ctx<'js>,
    backing: &ParamsBacking,
    _this: &Value<'js>,
    args: &[Value<'js>],
) -> Result<Value<'js>> {
    let arg0 = args
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let name = arg_str(ctx, &arg0)?;
    let expected = if let Some(v) = args.get(1).filter(|v| !v.is_undefined()) {
        Some(arg_str(ctx, v)?)
    } else {
        None
    };
    let found = backing
        .snapshot()
        .into_iter()
        .any(|(k, v)| k == name && expected.as_ref().is_none_or(|e| e == &v));
    Ok(Value::new_bool(ctx.clone(), found))
}

fn params_set<'js>(
    ctx: &Ctx<'js>,
    backing: &ParamsBacking,
    _this: &Value<'js>,
    args: &[Value<'js>],
) -> Result<Value<'js>> {
    let arg0 = args
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let arg1 = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let name = arg_str(ctx, &arg0)?;
    let value = arg_str(ctx, &arg1)?;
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
    Ok(Value::new_undefined(ctx.clone()))
}

fn params_append<'js>(
    ctx: &Ctx<'js>,
    backing: &ParamsBacking,
    _this: &Value<'js>,
    args: &[Value<'js>],
) -> Result<Value<'js>> {
    let arg0 = args
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let arg1 = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let name = arg_str(ctx, &arg0)?;
    let value = arg_str(ctx, &arg1)?;
    let mut pairs = backing.snapshot();
    pairs.push((name, value));
    backing.apply_pairs(&pairs);
    Ok(Value::new_undefined(ctx.clone()))
}

fn params_delete<'js>(
    ctx: &Ctx<'js>,
    backing: &ParamsBacking,
    _this: &Value<'js>,
    args: &[Value<'js>],
) -> Result<Value<'js>> {
    let arg0 = args
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let name = arg_str(ctx, &arg0)?;
    let expected = if let Some(v) = args.get(1).filter(|v| !v.is_undefined()) {
        Some(arg_str(ctx, v)?)
    } else {
        None
    };
    let mut pairs = backing.snapshot();
    pairs.retain(|(k, v)| !(k == &name && expected.as_ref().is_none_or(|e| e == v)));
    backing.apply_pairs(&pairs);
    Ok(Value::new_undefined(ctx.clone()))
}

fn params_to_string<'js>(
    ctx: &Ctx<'js>,
    backing: &ParamsBacking,
    _this: &Value<'js>,
    _args: &[Value<'js>],
) -> Result<Value<'js>> {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in backing.snapshot() {
        serializer.append_pair(&k, &v);
    }
    js_str(ctx, &serializer.finish())
}

fn params_for_each<'js>(
    ctx: &Ctx<'js>,
    backing: &ParamsBacking,
    this: &Value<'js>,
    args: &[Value<'js>],
) -> Result<Value<'js>> {
    let cb = args
        .first()
        .and_then(|v| v.clone().into_function())
        .ok_or_else(|| throw_type(ctx, "URLSearchParams.forEach requires a callback"))?;
    let this_arg = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    for (k, v) in backing.snapshot() {
        cb.call::<_, Value<'js>>((This(this_arg.clone()), v, k, this.clone()))?;
    }
    Ok(Value::new_undefined(ctx.clone()))
}

fn params_entries<'js>(
    ctx: &Ctx<'js>,
    backing: &ParamsBacking,
    _this: &Value<'js>,
    _args: &[Value<'js>],
) -> Result<Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, (k, v)) in backing.snapshot().into_iter().enumerate() {
        let pair = Array::new(ctx.clone())?;
        pair.set(0, k)?;
        pair.set(1, v)?;
        arr.set(idx, pair)?;
    }
    Ok(arr.into_value())
}

fn params_keys<'js>(
    ctx: &Ctx<'js>,
    backing: &ParamsBacking,
    _this: &Value<'js>,
    _args: &[Value<'js>],
) -> Result<Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, (k, _)) in backing.snapshot().into_iter().enumerate() {
        arr.set(idx, k)?;
    }
    Ok(arr.into_value())
}

fn params_values<'js>(
    ctx: &Ctx<'js>,
    backing: &ParamsBacking,
    _this: &Value<'js>,
    _args: &[Value<'js>],
) -> Result<Value<'js>> {
    let arr = Array::new(ctx.clone())?;
    for (idx, (_, v)) in backing.snapshot().into_iter().enumerate() {
        arr.set(idx, v)?;
    }
    Ok(arr.into_value())
}
