//! Response assertion chains (`pm.response.to.be.*` / `pm.response.to.have.*`).

use crate::expect::expect_state;
use crate::expect_chai::{fmt_val, regex_test};
use crate::state::{arg_str, js_to_json, require_post_phase};
use boa_engine::object::ObjectInitializer;
use boa_engine::object::builtins::JsRegExp;
use boa_engine::property::Attribute;
use boa_engine::realm::Realm;
use boa_engine::{Context, JsArgs, JsNativeError, JsResult, JsValue, NativeFunction, js_string};
use serde_json::Value;

type JsCallback = fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>;

pub(crate) fn attach_response_assertions(init: &mut ObjectInitializer<'_>, realm: &Realm) {
    let be_checks: &[(&str, JsCallback)] = &[
        ("ok", resp_be_ok),
        ("accepted", resp_be_accepted),
        ("badRequest", resp_be_bad_request),
        ("unauthorized", resp_be_unauthorized),
        ("forbidden", resp_be_forbidden),
        ("notFound", resp_be_not_found),
        ("rateLimited", resp_be_rate_limited),
        ("success", resp_be_success),
        ("redirection", resp_be_redirection),
        ("clientError", resp_be_client_error),
        ("serverError", resp_be_server_error),
        ("error", resp_be_error),
        ("info", resp_be_info),
        ("json", resp_be_json),
        ("withBody", resp_be_with_body),
    ];
    for &(name, ptr) in be_checks {
        let f = NativeFunction::from_fn_ptr(ptr).to_js_function(realm);
        init.accessor(js_string!(name), Some(f), None, Attribute::CONFIGURABLE);
    }

    init.function(NativeFunction::from_fn_ptr(resp_have_status), js_string!("status"), 1);
    init.function(NativeFunction::from_fn_ptr(resp_have_header), js_string!("header"), 2);
    init.function(NativeFunction::from_fn_ptr(resp_have_body), js_string!("body"), 1);
    init.function(
        NativeFunction::from_fn_ptr(resp_have_json_body),
        js_string!("jsonBody"),
        2,
    );
    init.function(
        NativeFunction::from_fn_ptr(resp_have_json_schema),
        js_string!("jsonSchema"),
        1,
    );
}

fn check_status_exact(this: &JsValue, code: u16, label: &str, context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let resp = require_post_phase(context)?;
    flags.assert_cond(
        resp.status == code,
        format!("expected response status {code} ({label}) but got {}", resp.status),
        format!("expected response status not to be {code}"),
    )?;
    Ok(this.clone())
}

fn check_status_range(this: &JsValue, lo: u16, hi: u16, label: &str, context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let resp = require_post_phase(context)?;
    flags.assert_cond(
        (lo..=hi).contains(&resp.status),
        format!("expected response to be {label} ({lo}-{hi}) but got {}", resp.status),
        format!("expected response not to be {label}"),
    )?;
    Ok(this.clone())
}

fn resp_be_ok(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    check_status_exact(this, 200, "OK", context)
}
fn resp_be_accepted(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    check_status_exact(this, 202, "Accepted", context)
}
fn resp_be_bad_request(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    check_status_exact(this, 400, "Bad Request", context)
}
fn resp_be_unauthorized(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    check_status_exact(this, 401, "Unauthorized", context)
}
fn resp_be_forbidden(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    check_status_exact(this, 403, "Forbidden", context)
}
fn resp_be_not_found(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    check_status_exact(this, 404, "Not Found", context)
}
fn resp_be_rate_limited(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    check_status_exact(this, 429, "Too Many Requests", context)
}
fn resp_be_info(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    check_status_range(this, 100, 199, "1xx info", context)
}
fn resp_be_success(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    check_status_range(this, 200, 299, "2xx success", context)
}
fn resp_be_redirection(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    check_status_range(this, 300, 399, "3xx redirection", context)
}
fn resp_be_client_error(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    check_status_range(this, 400, 499, "4xx clientError", context)
}
fn resp_be_server_error(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    check_status_range(this, 500, 599, "5xx serverError", context)
}
fn resp_be_error(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    check_status_range(this, 400, 599, "4xx/5xx error", context)
}

fn resp_be_with_body(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let resp = require_post_phase(context)?;
    flags.assert_cond(
        resp.body_size > 0 || !resp.body.is_empty(),
        "expected response to have a non-empty body".to_string(),
        "expected response to have an empty body".to_string(),
    )?;
    Ok(this.clone())
}

fn resp_be_json(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let is_json = crate::pm::parse_response_json_result(context).is_ok();
    flags.assert_cond(
        is_json,
        "expected response body to be valid JSON".to_string(),
        "expected response body not to be valid JSON".to_string(),
    )?;
    Ok(this.clone())
}

fn resp_have_status(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let resp = require_post_phase(context)?;
    let expected = args.get_or_undefined(0);
    let ok = if let Some(code) = expected.as_number() {
        f64::from(resp.status) == code
    } else {
        let s = arg_str(expected, context)?;
        resp.status_text.eq_ignore_ascii_case(&s)
    };
    flags.assert_cond(
        ok,
        format!(
            "expected response status {}, got {} ({})",
            fmt_val(expected, context),
            resp.status,
            resp.status_text
        ),
        format!("expected response status not to be {}", fmt_val(expected, context)),
    )?;
    Ok(this.clone())
}

fn resp_have_header(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let resp = require_post_phase(context)?;
    let name = arg_str(args.get_or_undefined(0), context)?;
    let found = resp
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(&name))
        .map(|(_, v)| v.as_str());
    let ok = match (found, args.get(1).filter(|v| !v.is_undefined())) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(actual), Some(exp_val)) => {
            let exp = arg_str(exp_val, context)?;
            actual == exp
        }
    };
    flags.assert_cond(
        ok,
        format!("expected response to have header {name:?}"),
        format!("expected response not to have header {name:?}"),
    )?;
    Ok(this.clone())
}

fn resp_have_body(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let resp = require_post_phase(context)?;
    if resp.body_omitted_for_script {
        return Err(JsNativeError::typ()
            .with_message("response body exceeds 2 MiB bridge script limit")
            .into());
    }
    let text = String::from_utf8_lossy(&resp.body);
    let exp = args.get_or_undefined(0);
    let ok = if exp
        .as_object()
        .is_some_and(|o| JsRegExp::from_object(o.clone()).is_ok())
    {
        regex_test(exp, &text, context)?
    } else {
        text.as_ref() == arg_str(exp, context)?
    };
    flags.assert_cond(
        ok,
        format!("expected response body to match {}", fmt_val(exp, context)),
        format!("expected response body not to match {}", fmt_val(exp, context)),
    )?;
    Ok(this.clone())
}

fn resp_have_json_body(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let body_json = crate::pm::parse_response_json_result(context)?;
    let ok = if args.len() >= 2 && !args[1].is_undefined() {
        let path = arg_str(args.get_or_undefined(0), context)?;
        let expected = js_to_json(args.get_or_undefined(1), context, 0)?
            .ok_or_else(|| JsNativeError::typ().with_message("expected JSON value"))?;
        json_dot_lookup(&body_json, &path) == Some(&expected)
    } else if let Some(path_str) = args.get_or_undefined(0).as_string() {
        let path = path_str.to_std_string_escaped();
        json_dot_lookup(&body_json, &path).is_some()
    } else {
        let expected = js_to_json(args.get_or_undefined(0), context, 0)?
            .ok_or_else(|| JsNativeError::typ().with_message("expected JSON value"))?;
        body_json == expected
    };
    flags.assert_cond(
        ok,
        "expected JSON body to match".to_string(),
        "expected JSON body not to match".to_string(),
    )?;
    Ok(this.clone())
}

fn resp_have_json_schema(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let body_json = crate::pm::parse_response_json_result(context)?;
    let schema = js_to_json(args.get_or_undefined(0), context, 0)?
        .ok_or_else(|| JsNativeError::typ().with_message("jsonSchema requires a schema object"))?;
    let validator = jsonschema::validator_for(&schema)
        .map_err(|err| JsNativeError::typ().with_message(format!("invalid JSON schema: {err}")))?;
    let first_err = validator
        .iter_errors(&body_json)
        .next()
        .map(|err| format!("{}: {err}", err.instance_path()));
    flags.assert_cond(
        first_err.is_none(),
        format!(
            "expected JSON response to match schema ({})",
            first_err.as_deref().unwrap_or("mismatch")
        ),
        "expected JSON response not to match schema".to_string(),
    )?;
    Ok(this.clone())
}

fn json_dot_lookup<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let clean = path.strip_prefix('$').unwrap_or(path);
    let mut current = root;
    for part in clean
        .replace('[', ".")
        .replace(']', "")
        .split('.')
        .filter(|s| !s.is_empty())
    {
        current = match current {
            Value::Object(map) => map.get(part)?,
            Value::Array(arr) => arr.get(part.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(current)
}
