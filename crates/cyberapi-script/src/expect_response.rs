//! Response assertion chains (`pm.response.to.be.*` / `pm.response.to.have.*`).

use crate::expect::expect_state;
use crate::expect_chai::{fmt_val, is_regexp, regex_test};
use crate::state::{SharedState, arg_str, js_to_json, require_post_phase, throw_type};
use rquickjs::function::{Rest, This};
use rquickjs::object::Accessor;
use rquickjs::{Ctx, Function, Object, Result, Value};
use serde_json::Value as JsonValue;

pub(crate) fn attach_response_assertions<'js>(ctx: &Ctx<'js>, obj: &Object<'js>, state: &SharedState) -> Result<()> {
    attach_status_check(ctx, obj, state, "ok", 200, "OK")?;
    attach_status_check(ctx, obj, state, "accepted", 202, "Accepted")?;
    attach_status_check(ctx, obj, state, "badRequest", 400, "Bad Request")?;
    attach_status_check(ctx, obj, state, "unauthorized", 401, "Unauthorized")?;
    attach_status_check(ctx, obj, state, "forbidden", 403, "Forbidden")?;
    attach_status_check(ctx, obj, state, "notFound", 404, "Not Found")?;
    attach_status_check(ctx, obj, state, "rateLimited", 429, "Too Many Requests")?;

    attach_range_check(ctx, obj, state, "info", 100, 199, "1xx info")?;
    attach_range_check(ctx, obj, state, "success", 200, 299, "2xx success")?;
    attach_range_check(ctx, obj, state, "redirection", 300, 399, "3xx redirection")?;
    attach_range_check(ctx, obj, state, "clientError", 400, 499, "4xx clientError")?;
    attach_range_check(ctx, obj, state, "serverError", 500, 599, "5xx serverError")?;
    attach_range_check(ctx, obj, state, "error", 400, 599, "4xx/5xx error")?;

    attach_resp_getter(ctx, obj, state, "json", resp_be_json)?;
    attach_resp_getter(ctx, obj, state, "withBody", resp_be_with_body)?;

    attach_resp_method(ctx, obj, state, "status", 1, resp_have_status)?;
    attach_resp_method(ctx, obj, state, "header", 2, resp_have_header)?;
    attach_resp_method(ctx, obj, state, "body", 1, resp_have_body)?;
    attach_resp_method(ctx, obj, state, "jsonBody", 2, resp_have_json_body)?;
    attach_resp_method(ctx, obj, state, "jsonSchema", 1, resp_have_json_schema)?;
    Ok(())
}

fn attach_status_check<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    state: &SharedState,
    name: &str,
    code: u16,
    label: &'static str,
) -> Result<()> {
    let st = state.clone();
    let getter = move |c: Ctx<'js>, this: This<Value<'js>>| check_status_exact(&c, &st, &this.0, code, label);
    let _ = ctx;
    obj.prop(name, Accessor::from(getter).configurable())
}

fn attach_range_check<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    state: &SharedState,
    name: &str,
    lo: u16,
    hi: u16,
    label: &'static str,
) -> Result<()> {
    let st = state.clone();
    let getter = move |c: Ctx<'js>, this: This<Value<'js>>| check_status_range(&c, &st, &this.0, lo, hi, label);
    let _ = ctx;
    obj.prop(name, Accessor::from(getter).configurable())
}

fn attach_resp_getter<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    state: &SharedState,
    name: &str,
    func: for<'a> fn(&Ctx<'a>, &SharedState, &Value<'a>) -> Result<Value<'a>>,
) -> Result<()> {
    let _ = ctx;
    let st = state.clone();
    let getter = move |c: Ctx<'js>, this: This<Value<'js>>| func(&c, &st, &this.0);
    obj.prop(name, Accessor::from(getter).configurable())
}

fn attach_resp_method<'js>(
    ctx: &Ctx<'js>,
    obj: &Object<'js>,
    state: &SharedState,
    name: &str,
    len: usize,
    func: for<'a> fn(&Ctx<'a>, &SharedState, &Value<'a>, &[Value<'a>]) -> Result<Value<'a>>,
) -> Result<()> {
    let st = state.clone();
    let f = Function::new(
        ctx.clone(),
        move |c: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>| func(&c, &st, &this.0, &args.0),
    )?
    .with_length(len)?;
    obj.set(name, f)
}

fn check_status_exact<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    this: &Value<'js>,
    code: u16,
    label: &str,
) -> Result<Value<'js>> {
    let state = expect_state(ctx, this)?;
    let flags = state.flags();
    let resp = require_post_phase(ctx, shared)?;
    flags.assert_cond(
        ctx,
        resp.status == code,
        format!("expected response status {code} ({label}) but got {}", resp.status),
        format!("expected response status not to be {code}"),
    )?;
    Ok(this.clone())
}

fn check_status_range<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    this: &Value<'js>,
    lo: u16,
    hi: u16,
    label: &str,
) -> Result<Value<'js>> {
    let state = expect_state(ctx, this)?;
    let flags = state.flags();
    let resp = require_post_phase(ctx, shared)?;
    flags.assert_cond(
        ctx,
        (lo..=hi).contains(&resp.status),
        format!("expected response to be {label} ({lo}-{hi}) but got {}", resp.status),
        format!("expected response not to be {label}"),
    )?;
    Ok(this.clone())
}

fn resp_be_with_body<'js>(ctx: &Ctx<'js>, shared: &SharedState, this: &Value<'js>) -> Result<Value<'js>> {
    let state = expect_state(ctx, this)?;
    let flags = state.flags();
    let resp = require_post_phase(ctx, shared)?;
    flags.assert_cond(
        ctx,
        resp.body_size > 0 || !resp.body.is_empty(),
        "expected response to have a non-empty body".to_string(),
        "expected response to have an empty body".to_string(),
    )?;
    Ok(this.clone())
}

fn resp_be_json<'js>(ctx: &Ctx<'js>, shared: &SharedState, this: &Value<'js>) -> Result<Value<'js>> {
    let state = expect_state(ctx, this)?;
    let flags = state.flags();
    let is_json = crate::pm::parse_response_json_result(ctx, shared).is_ok();
    flags.assert_cond(
        ctx,
        is_json,
        "expected response body to be valid JSON".to_string(),
        "expected response body not to be valid JSON".to_string(),
    )?;
    Ok(this.clone())
}

fn resp_have_status<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    this: &Value<'js>,
    args: &[Value<'js>],
) -> Result<Value<'js>> {
    let state = expect_state(ctx, this)?;
    let flags = state.flags();
    let resp = require_post_phase(ctx, shared)?;
    let expected = args
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let ok = if let Some(code) = expected.as_number() {
        f64::from(resp.status) == code
    } else {
        let s = arg_str(ctx, &expected)?;
        resp.status_text.eq_ignore_ascii_case(&s)
    };
    flags.assert_cond(
        ctx,
        ok,
        format!(
            "expected response status {}, got {} ({})",
            fmt_val(ctx, &expected),
            resp.status,
            resp.status_text
        ),
        format!("expected response status not to be {}", fmt_val(ctx, &expected)),
    )?;
    Ok(this.clone())
}

fn resp_have_header<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    this: &Value<'js>,
    args: &[Value<'js>],
) -> Result<Value<'js>> {
    let state = expect_state(ctx, this)?;
    let flags = state.flags();
    let resp = require_post_phase(ctx, shared)?;
    let arg0 = args
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let name = arg_str(ctx, &arg0)?;
    let found = resp
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(&name))
        .map(|(_, v)| v.as_str());
    let ok = match (found, args.get(1).filter(|v| !v.is_undefined())) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(actual), Some(exp_val)) => {
            let exp = arg_str(ctx, exp_val)?;
            actual == exp
        }
    };
    flags.assert_cond(
        ctx,
        ok,
        format!("expected response to have header {name:?}"),
        format!("expected response not to have header {name:?}"),
    )?;
    Ok(this.clone())
}

fn resp_have_body<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    this: &Value<'js>,
    args: &[Value<'js>],
) -> Result<Value<'js>> {
    let state = expect_state(ctx, this)?;
    let flags = state.flags();
    let resp = require_post_phase(ctx, shared)?;
    if resp.body_omitted_for_script {
        return Err(throw_type(ctx, "response body exceeds 2 MiB bridge script limit"));
    }
    let text = String::from_utf8_lossy(&resp.body);
    let exp = args
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let ok = if exp.as_object().is_some_and(|o| is_regexp(ctx, o).unwrap_or(false)) {
        regex_test(ctx, &exp, &text)?
    } else {
        text.as_ref() == arg_str(ctx, &exp)?
    };
    flags.assert_cond(
        ctx,
        ok,
        format!("expected response body to match {}", fmt_val(ctx, &exp)),
        format!("expected response body not to match {}", fmt_val(ctx, &exp)),
    )?;
    Ok(this.clone())
}

fn resp_have_json_body<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    this: &Value<'js>,
    args: &[Value<'js>],
) -> Result<Value<'js>> {
    let state = expect_state(ctx, this)?;
    let flags = state.flags();
    let body_json = crate::pm::parse_response_json_result(ctx, shared)?;
    let arg0 = args
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let ok = if let Some(arg1) = args.get(1).filter(|v| !v.is_undefined()) {
        let path = arg_str(ctx, &arg0)?;
        let expected = js_to_json(ctx, arg1, 0)?.ok_or_else(|| throw_type(ctx, "expected JSON value"))?;
        json_dot_lookup(&body_json, &path) == Some(&expected)
    } else if let Some(path_str) = arg0.as_string() {
        let path = path_str.to_string_lossy()?;
        json_dot_lookup(&body_json, &path).is_some()
    } else {
        let expected = js_to_json(ctx, &arg0, 0)?.ok_or_else(|| throw_type(ctx, "expected JSON value"))?;
        body_json == expected
    };
    flags.assert_cond(
        ctx,
        ok,
        "expected JSON body to match".to_string(),
        "expected JSON body not to match".to_string(),
    )?;
    Ok(this.clone())
}

fn resp_have_json_schema<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    this: &Value<'js>,
    args: &[Value<'js>],
) -> Result<Value<'js>> {
    let state = expect_state(ctx, this)?;
    let flags = state.flags();
    let body_json = crate::pm::parse_response_json_result(ctx, shared)?;
    let arg0 = args
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let schema = js_to_json(ctx, &arg0, 0)?.ok_or_else(|| throw_type(ctx, "jsonSchema requires a schema object"))?;
    let validator =
        jsonschema::validator_for(&schema).map_err(|err| throw_type(ctx, &format!("invalid JSON schema: {err}")))?;
    let first_err = validator
        .iter_errors(&body_json)
        .next()
        .map(|err| format!("{}: {err}", err.instance_path()));
    flags.assert_cond(
        ctx,
        first_err.is_none(),
        format!(
            "expected JSON response to match schema ({})",
            first_err.as_deref().unwrap_or("mismatch")
        ),
        "expected JSON response not to match schema".to_string(),
    )?;
    Ok(this.clone())
}

fn json_dot_lookup<'a>(root: &'a JsonValue, path: &str) -> Option<&'a JsonValue> {
    let clean = path.strip_prefix('$').unwrap_or(path);
    let mut current = root;
    for part in clean
        .replace('[', ".")
        .replace(']', "")
        .split('.')
        .filter(|s| !s.is_empty())
    {
        current = match current {
            JsonValue::Object(map) => map.get(part)?,
            JsonValue::Array(arr) => arr.get(part.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(current)
}
