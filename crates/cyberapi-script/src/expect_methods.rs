//! Chai BDD assertion method implementations (split out of `expect.rs`).

use crate::expect::{ExpectState, build_expect_with_include_and_length, expect_state, extract_js_error_message};
use crate::expect_chai::{
    check_keys, collect_expected_keys, deep_eq, fmt_val, get_property_path, num_of, regex_test,
    same_json_number_or_val, strict_eq, type_name_of, value_includes,
};
use crate::state::{arg_str, array_len};
use boa_engine::{Context, JsArgs, JsNativeError, JsResult, JsValue};

pub(crate) fn method_equal(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let expected = args.get_or_undefined(0);
    let ok = if state.deep {
        deep_eq(&state.actual, expected, context, 0)?
    } else {
        strict_eq(&state.actual, expected)
    };
    flags.assert_cond(
        ok,
        format!(
            "expected {} to equal {}",
            fmt_val(&state.actual, context),
            fmt_val(expected, context)
        ),
        format!(
            "expected {} not to equal {}",
            fmt_val(&state.actual, context),
            fmt_val(expected, context)
        ),
    )?;
    Ok(this.clone())
}

pub(crate) fn method_eql(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let expected = args.get_or_undefined(0);
    let ok = deep_eq(&state.actual, expected, context, 0)?;
    flags.assert_cond(
        ok,
        format!(
            "expected {} to deeply equal {}",
            fmt_val(&state.actual, context),
            fmt_val(expected, context)
        ),
        format!(
            "expected {} not to deeply equal {}",
            fmt_val(&state.actual, context),
            fmt_val(expected, context)
        ),
    )?;
    Ok(this.clone())
}

pub(crate) fn method_type(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let expected = arg_str(args.get_or_undefined(0), context)?.to_ascii_lowercase();
    let actual_ty = type_name_of(&state.actual, context);
    flags.assert_cond(
        actual_ty == expected,
        format!("expected {actual_ty} to be a {expected}"),
        format!("expected {actual_ty} not to be a {expected}"),
    )?;
    Ok(this.clone())
}

pub(crate) fn method_include(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let needle = args.get_or_undefined(0);
    let ok = value_includes(&state.actual, needle, state.deep, context)?;
    flags.assert_cond(
        ok,
        format!(
            "expected {} to include {}",
            fmt_val(&state.actual, context),
            fmt_val(needle, context)
        ),
        format!(
            "expected {} not to include {}",
            fmt_val(&state.actual, context),
            fmt_val(needle, context)
        ),
    )?;
    Ok(this.clone())
}

pub(crate) fn method_above(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let a = num_of(&state.actual)?;
    let b = num_of(args.get_or_undefined(0))?;
    flags.assert_cond(
        a > b,
        format!("expected {a} to be above {b}"),
        format!("expected {a} not to be above {b}"),
    )?;
    Ok(this.clone())
}

pub(crate) fn method_least(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let a = num_of(&state.actual)?;
    let b = num_of(args.get_or_undefined(0))?;
    flags.assert_cond(
        a >= b,
        format!("expected {a} to be at least {b}"),
        format!("expected {a} to be below {b}"),
    )?;
    Ok(this.clone())
}

pub(crate) fn method_below(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let a = num_of(&state.actual)?;
    let b = num_of(args.get_or_undefined(0))?;
    flags.assert_cond(
        a < b,
        format!("expected {a} to be below {b}"),
        format!("expected {a} not to be below {b}"),
    )?;
    Ok(this.clone())
}

pub(crate) fn method_most(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let a = num_of(&state.actual)?;
    let b = num_of(args.get_or_undefined(0))?;
    flags.assert_cond(
        a <= b,
        format!("expected {a} to be at most {b}"),
        format!("expected {a} to be above {b}"),
    )?;
    Ok(this.clone())
}

pub(crate) fn method_within(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let a = num_of(&state.actual)?;
    let lo = num_of(args.get_or_undefined(0))?;
    let hi = num_of(args.get_or_undefined(1))?;
    flags.assert_cond(
        a >= lo && a <= hi,
        format!("expected {a} to be within {lo}..{hi}"),
        format!("expected {a} not to be within {lo}..{hi}"),
    )?;
    Ok(this.clone())
}

pub(crate) fn method_close_to(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let a = num_of(&state.actual)?;
    let expected = num_of(args.get_or_undefined(0))?;
    let delta = num_of(args.get_or_undefined(1))?;
    flags.assert_cond(
        (a - expected).abs() <= delta,
        format!("expected {a} to be close to {expected} +/- {delta}"),
        format!("expected {a} not to be close to {expected} +/- {delta}"),
    )?;
    Ok(this.clone())
}

pub(crate) fn method_match(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let text = arg_str(&state.actual, context)?;
    let pat = args.get_or_undefined(0);
    let matched = regex_test(pat, &text, context)?;
    flags.assert_cond(
        matched,
        format!("expected {:?} to match {}", text, fmt_val(pat, context)),
        format!("expected {:?} not to match {}", text, fmt_val(pat, context)),
    )?;
    Ok(this.clone())
}

pub(crate) fn method_string(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let text = arg_str(&state.actual, context)?;
    let sub = arg_str(args.get_or_undefined(0), context)?;
    flags.assert_cond(
        text.contains(&sub),
        format!("expected {:?} to contain string {:?}", text, sub),
        format!("expected {:?} not to contain string {:?}", text, sub),
    )?;
    Ok(this.clone())
}

pub(crate) fn method_property(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let path = arg_str(args.get_or_undefined(0), context)?;
    let (exists, found) = get_property_path(&state.actual, &path, state.nested, state.own, context)?;
    if args.len() >= 2 && !args[1].is_undefined() {
        let expected = &args[1];
        let val_ok = if exists {
            if state.deep {
                deep_eq(&found, expected, context, 0)?
            } else {
                strict_eq(&found, expected)
            }
        } else {
            false
        };
        flags.assert_cond(
            val_ok,
            format!(
                "expected target to have property {path:?} equal to {}",
                fmt_val(expected, context)
            ),
            format!(
                "expected target not to have property {path:?} equal to {}",
                fmt_val(expected, context)
            ),
        )?;
    } else {
        flags.assert_cond(
            exists,
            format!("expected target to have property {path:?}"),
            format!("expected target not to have property {path:?}"),
        )?;
    }
    Ok(build_expect_with_include_and_length(
        ExpectState {
            actual: found,
            message: state.message,
            negated: false,
            deep: false,
            nested: false,
            own: false,
            any: false,
            all: false,
            include_mode: false,
            is_response_chain: false,
        },
        context,
    )
    .into())
}

pub(crate) fn method_keys(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let expected = collect_expected_keys(args, context)?;
    check_keys(&state.actual, &expected, &flags, context)?;
    Ok(this.clone())
}

pub(crate) fn method_one_of(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let list = args.get_or_undefined(0);
    let obj = list
        .as_object()
        .filter(|o| o.is_array())
        .ok_or_else(|| JsNativeError::typ().with_message("oneOf requires an array"))?;
    let len = array_len(&obj, context)?;
    let mut found = false;
    for i in 0..len {
        let item = obj.get(i, context)?;
        if same_json_number_or_val(&state.actual, &item, context) {
            found = true;
            break;
        }
    }
    flags.assert_cond(
        found,
        format!(
            "expected {} to be oneOf {}",
            fmt_val(&state.actual, context),
            fmt_val(list, context)
        ),
        format!(
            "expected {} not to be oneOf {}",
            fmt_val(&state.actual, context),
            fmt_val(list, context)
        ),
    )?;
    Ok(this.clone())
}

pub(crate) fn method_satisfy(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let pred = args
        .get_or_undefined(0)
        .as_callable()
        .ok_or_else(|| JsNativeError::typ().with_message("satisfy requires a predicate function"))?;
    let res = pred.call(&JsValue::undefined(), std::slice::from_ref(&state.actual), context)?;
    flags.assert_cond(
        res.to_boolean(),
        format!("expected {} to satisfy predicate", fmt_val(&state.actual, context)),
        format!("expected {} not to satisfy predicate", fmt_val(&state.actual, context)),
    )?;
    Ok(this.clone())
}

pub(crate) fn method_throw(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let func = state
        .actual
        .as_callable()
        .ok_or_else(|| JsNativeError::typ().with_message("expected a function to test throw()"))?;
    let threw = match func.call(&JsValue::undefined(), &[], context) {
        Ok(_) => None,
        Err(err) if err.as_engine().is_some() => return Err(err),
        Err(err) => Some(extract_js_error_message(&err, context)),
    };
    let expected = args.first().filter(|v| !v.is_undefined() && !v.is_null());
    let matched = match (&threw, expected) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(msg), Some(pat)) => {
            if pat.as_object().is_some_and(|o| o.is_callable()) {
                true
            } else {
                regex_test(pat, msg, context).unwrap_or_else(|_| arg_str(pat, context).is_ok_and(|s| msg.contains(&s)))
            }
        }
    };
    flags.assert_cond(
        matched,
        "expected function to throw matching error".to_string(),
        "expected function not to throw".to_string(),
    )?;
    Ok(this.clone())
}
