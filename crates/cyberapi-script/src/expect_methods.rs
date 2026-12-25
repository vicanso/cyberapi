//! Chai BDD assertion method implementations (split out of `expect.rs`).

use crate::expect::{
    ExpectProtosRef, ExpectState, build_expect_with_include_and_length, expect_state, extract_js_error_message,
};
use crate::expect_chai::{
    check_keys, collect_expected_keys, deep_eq, fmt_val, get_property_path, num_of, regex_test,
    same_json_number_or_val, strict_eq, type_name_of, value_includes,
};
use crate::state::{SharedState, arg_str, array_len, js_to_bool, throw_type};
use rquickjs::function::{Rest, This};
use rquickjs::{Ctx, Error, Result, Value};

pub(crate) fn method_equal<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    let flags = state.flags();
    let expected = args
        .0
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let ok = if state.deep {
        deep_eq(&ctx, &state.actual, &expected, 0)?
    } else {
        strict_eq(&state.actual, &expected)
    };
    flags.assert_cond(
        &ctx,
        ok,
        format!(
            "expected {} to equal {}",
            fmt_val(&ctx, &state.actual),
            fmt_val(&ctx, &expected)
        ),
        format!(
            "expected {} not to equal {}",
            fmt_val(&ctx, &state.actual),
            fmt_val(&ctx, &expected)
        ),
    )?;
    Ok(this.0)
}

pub(crate) fn method_eql<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    let flags = state.flags();
    let expected = args
        .0
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let ok = deep_eq(&ctx, &state.actual, &expected, 0)?;
    flags.assert_cond(
        &ctx,
        ok,
        format!(
            "expected {} to deeply equal {}",
            fmt_val(&ctx, &state.actual),
            fmt_val(&ctx, &expected)
        ),
        format!(
            "expected {} not to deeply equal {}",
            fmt_val(&ctx, &state.actual),
            fmt_val(&ctx, &expected)
        ),
    )?;
    Ok(this.0)
}

pub(crate) fn method_type<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    let flags = state.flags();
    let arg0 = args
        .0
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let expected = arg_str(&ctx, &arg0)?.to_ascii_lowercase();
    let actual_ty = type_name_of(&ctx, &state.actual);
    flags.assert_cond(
        &ctx,
        actual_ty == expected,
        format!("expected {actual_ty} to be a {expected}"),
        format!("expected {actual_ty} not to be a {expected}"),
    )?;
    Ok(this.0)
}

pub(crate) fn method_include<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    let flags = state.flags();
    let needle = args
        .0
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let ok = value_includes(&ctx, &state.actual, &needle, state.deep)?;
    flags.assert_cond(
        &ctx,
        ok,
        format!(
            "expected {} to include {}",
            fmt_val(&ctx, &state.actual),
            fmt_val(&ctx, &needle)
        ),
        format!(
            "expected {} not to include {}",
            fmt_val(&ctx, &state.actual),
            fmt_val(&ctx, &needle)
        ),
    )?;
    Ok(this.0)
}

pub(crate) fn method_above<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    let flags = state.flags();
    let a = num_of(&ctx, &state.actual)?;
    let arg0 = args
        .0
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let b = num_of(&ctx, &arg0)?;
    flags.assert_cond(
        &ctx,
        a > b,
        format!("expected {a} to be above {b}"),
        format!("expected {a} not to be above {b}"),
    )?;
    Ok(this.0)
}

pub(crate) fn method_least<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    let flags = state.flags();
    let a = num_of(&ctx, &state.actual)?;
    let arg0 = args
        .0
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let b = num_of(&ctx, &arg0)?;
    flags.assert_cond(
        &ctx,
        a >= b,
        format!("expected {a} to be at least {b}"),
        format!("expected {a} to be below {b}"),
    )?;
    Ok(this.0)
}

pub(crate) fn method_below<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    let flags = state.flags();
    let a = num_of(&ctx, &state.actual)?;
    let arg0 = args
        .0
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let b = num_of(&ctx, &arg0)?;
    flags.assert_cond(
        &ctx,
        a < b,
        format!("expected {a} to be below {b}"),
        format!("expected {a} not to be below {b}"),
    )?;
    Ok(this.0)
}

pub(crate) fn method_most<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    let flags = state.flags();
    let a = num_of(&ctx, &state.actual)?;
    let arg0 = args
        .0
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let b = num_of(&ctx, &arg0)?;
    flags.assert_cond(
        &ctx,
        a <= b,
        format!("expected {a} to be at most {b}"),
        format!("expected {a} to be above {b}"),
    )?;
    Ok(this.0)
}

pub(crate) fn method_within<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    let flags = state.flags();
    let a = num_of(&ctx, &state.actual)?;
    let arg0 = args
        .0
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let arg1 = args
        .0
        .get(1)
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let lo = num_of(&ctx, &arg0)?;
    let hi = num_of(&ctx, &arg1)?;
    flags.assert_cond(
        &ctx,
        a >= lo && a <= hi,
        format!("expected {a} to be within {lo}..{hi}"),
        format!("expected {a} not to be within {lo}..{hi}"),
    )?;
    Ok(this.0)
}

pub(crate) fn method_close_to<'js>(
    ctx: Ctx<'js>,
    this: This<Value<'js>>,
    args: Rest<Value<'js>>,
) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    let flags = state.flags();
    let a = num_of(&ctx, &state.actual)?;
    let arg0 = args
        .0
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let arg1 = args
        .0
        .get(1)
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let expected = num_of(&ctx, &arg0)?;
    let delta = num_of(&ctx, &arg1)?;
    flags.assert_cond(
        &ctx,
        (a - expected).abs() <= delta,
        format!("expected {a} to be close to {expected} +/- {delta}"),
        format!("expected {a} not to be close to {expected} +/- {delta}"),
    )?;
    Ok(this.0)
}

pub(crate) fn method_match<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    let flags = state.flags();
    let text = arg_str(&ctx, &state.actual)?;
    let pat = args
        .0
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let matched = regex_test(&ctx, &pat, &text)?;
    flags.assert_cond(
        &ctx,
        matched,
        format!("expected {text:?} to match {}", fmt_val(&ctx, &pat)),
        format!("expected {text:?} not to match {}", fmt_val(&ctx, &pat)),
    )?;
    Ok(this.0)
}

pub(crate) fn method_string<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    let flags = state.flags();
    let text = arg_str(&ctx, &state.actual)?;
    let arg0 = args
        .0
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let sub = arg_str(&ctx, &arg0)?;
    flags.assert_cond(
        &ctx,
        text.contains(&sub),
        format!("expected {text:?} to contain string {sub:?}"),
        format!("expected {text:?} not to contain string {sub:?}"),
    )?;
    Ok(this.0)
}

pub(crate) fn method_property<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    protos: &ExpectProtosRef<'js>,
    this: This<Value<'js>>,
    args: &[Value<'js>],
) -> Result<Value<'js>> {
    let state = expect_state(ctx, &this.0)?;
    let flags = state.flags();
    let arg0 = args
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let path = arg_str(ctx, &arg0)?;
    let (exists, found) = get_property_path(ctx, &state.actual, &path, state.nested, state.own)?;
    if let Some(expected) = args.get(1).filter(|v| !v.is_undefined()) {
        let val_ok = if exists {
            if state.deep {
                deep_eq(ctx, &found, expected, 0)?
            } else {
                strict_eq(&found, expected)
            }
        } else {
            false
        };
        flags.assert_cond(
            ctx,
            val_ok,
            format!(
                "expected target to have property {path:?} equal to {}",
                fmt_val(ctx, expected)
            ),
            format!(
                "expected target not to have property {path:?} equal to {}",
                fmt_val(ctx, expected)
            ),
        )?;
    } else {
        flags.assert_cond(
            ctx,
            exists,
            format!("expected target to have property {path:?}"),
            format!("expected target not to have property {path:?}"),
        )?;
    }
    Ok(build_expect_with_include_and_length(
        ctx,
        shared,
        protos,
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
    )?
    .into_value())
}

pub(crate) fn method_keys<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    let flags = state.flags();
    let expected = collect_expected_keys(&ctx, &args.0)?;
    check_keys(&ctx, &state.actual, &expected, &flags)?;
    Ok(this.0)
}

pub(crate) fn method_one_of<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    let flags = state.flags();
    let list = args
        .0
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let obj = list
        .as_object()
        .filter(|o| o.is_array())
        .ok_or_else(|| throw_type(&ctx, "oneOf requires an array"))?;
    let len = array_len(obj);
    let mut found = false;
    for i in 0..len {
        let item: Value<'js> = obj.get(u32::try_from(i).unwrap_or(u32::MAX))?;
        if same_json_number_or_val(&ctx, &state.actual, &item) {
            found = true;
            break;
        }
    }
    flags.assert_cond(
        &ctx,
        found,
        format!(
            "expected {} to be oneOf {}",
            fmt_val(&ctx, &state.actual),
            fmt_val(&ctx, &list)
        ),
        format!(
            "expected {} not to be oneOf {}",
            fmt_val(&ctx, &state.actual),
            fmt_val(&ctx, &list)
        ),
    )?;
    Ok(this.0)
}

pub(crate) fn method_satisfy<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    let flags = state.flags();
    let pred = args
        .0
        .first()
        .and_then(|v| v.clone().into_function())
        .ok_or_else(|| throw_type(&ctx, "satisfy requires a predicate function"))?;
    let res: Value<'js> = pred.call((state.actual.clone(),))?;
    flags.assert_cond(
        &ctx,
        js_to_bool(&ctx, &res),
        format!("expected {} to satisfy predicate", fmt_val(&ctx, &state.actual)),
        format!("expected {} not to satisfy predicate", fmt_val(&ctx, &state.actual)),
    )?;
    Ok(this.0)
}

pub(crate) fn method_throw<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    let flags = state.flags();
    let func = state
        .actual
        .clone()
        .into_function()
        .ok_or_else(|| throw_type(&ctx, "expected a function to test throw()"))?;
    let threw = match func.call::<_, Value<'js>>(()) {
        Ok(_) => None,
        Err(Error::Allocation) => return Err(Error::Allocation),
        Err(Error::Exception) => {
            let exc = ctx.catch();
            if crate::vm::is_limit_exception(&ctx, &exc) {
                return Err(ctx.throw(exc));
            }
            Some(extract_js_error_message(&ctx, &exc))
        }
        Err(other) => Some(other.to_string()),
    };
    let expected = args.0.first().filter(|v| !v.is_undefined() && !v.is_null());
    let matched = match (&threw, expected) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(msg), Some(pat)) => {
            if pat.is_function() {
                true
            } else {
                regex_test(&ctx, pat, msg).unwrap_or_else(|_| arg_str(&ctx, pat).is_ok_and(|s| msg.contains(&s)))
            }
        }
    };
    flags.assert_cond(
        &ctx,
        matched,
        "expected function to throw matching error".to_string(),
        "expected function not to throw".to_string(),
    )?;
    Ok(this.0)
}
