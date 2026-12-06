//! `pm.test`, global `test`, and Chai BDD `pm.expect` / `expect` chain builder.

use crate::expect_chai::{ExpectFlags, fmt_val, is_empty_val, is_nan_val, is_truthy, length_of, num_of};
use crate::expect_methods::{
    method_above, method_below, method_close_to, method_eql, method_equal, method_include, method_keys, method_least,
    method_match, method_most, method_one_of, method_property, method_satisfy, method_string, method_throw,
    method_type, method_within,
};
use crate::expect_response::attach_response_assertions;
use crate::state::{arg_str, is_thenable, state_rc};
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{Context, JsArgs, JsNativeError, JsObject, JsResult, JsValue, NativeFunction, js_string};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct ExpectMeta {
    message: Option<String>,
    negated: bool,
    deep: bool,
    nested: bool,
    own: bool,
    any: bool,
    all: bool,
    include_mode: bool,
    is_response_chain: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct ExpectState {
    pub actual: JsValue,
    pub message: Option<String>,
    pub negated: bool,
    pub deep: bool,
    pub nested: bool,
    pub own: bool,
    pub any: bool,
    pub all: bool,
    pub include_mode: bool,
    pub is_response_chain: bool,
}

impl ExpectState {
    fn meta_json(&self) -> String {
        let meta = ExpectMeta {
            message: self.message.clone(),
            negated: self.negated,
            deep: self.deep,
            nested: self.nested,
            own: self.own,
            any: self.any,
            all: self.all,
            include_mode: self.include_mode,
            is_response_chain: self.is_response_chain,
        };
        serde_json::to_string(&meta).unwrap_or_default()
    }

    fn from_meta_and_actual(meta: ExpectMeta, actual: JsValue) -> Self {
        Self {
            actual,
            message: meta.message,
            negated: meta.negated,
            deep: meta.deep,
            nested: meta.nested,
            own: meta.own,
            any: meta.any,
            all: meta.all,
            include_mode: meta.include_mode,
            is_response_chain: meta.is_response_chain,
        }
    }

    pub(crate) fn flags(&self) -> ExpectFlags {
        ExpectFlags {
            message: self.message.clone(),
            negated: self.negated,
            any: self.any,
            all: self.all,
            include_mode: self.include_mode,
        }
    }
}

pub(crate) fn js_pm_test(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let name = arg_str(args.get_or_undefined(0), context)?;
    let callback = args
        .get_or_undefined(1)
        .as_callable()
        .ok_or_else(|| JsNativeError::typ().with_message("pm.test(name, fn) requires a callback function"))?;

    match callback.call(&JsValue::undefined(), &[], context) {
        Ok(ret) => {
            if is_thenable(&ret, context)? {
                let rc = state_rc(context)?;
                rc.borrow_mut().push_test(
                    name,
                    false,
                    Some("async tests are not supported in pure-computation scripts".to_string()),
                )?;
            } else {
                let rc = state_rc(context)?;
                rc.borrow_mut().push_test(name, true, None)?;
            }
        }
        Err(err) => {
            if err.as_engine().is_some() {
                return Err(err);
            }
            let message = extract_js_error_message(&err, context);
            let rc = state_rc(context)?;
            rc.borrow_mut().push_test(name, false, Some(message))?;
        }
    }
    Ok(JsValue::undefined())
}

pub(crate) fn extract_js_error_message(err: &boa_engine::JsError, context: &mut Context) -> String {
    if let Ok(native) = err.try_native(context) {
        let msg = native.message().trim();
        if !msg.is_empty() {
            return msg.to_string();
        }
    }
    if let Some(opaque) = err.as_opaque()
        && let Ok(s) = opaque.to_string(context)
    {
        return s.to_std_string_escaped();
    }
    err.to_string()
}

pub(crate) fn js_pm_expect(_: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let actual = args.get_or_undefined(0).clone();
    let message = args
        .get(1)
        .filter(|v| !v.is_undefined() && !v.is_null())
        .map(|v| arg_str(v, context))
        .transpose()?;
    let state = ExpectState {
        actual,
        message,
        negated: false,
        deep: false,
        nested: false,
        own: false,
        any: false,
        all: false,
        include_mode: false,
        is_response_chain: false,
    };
    Ok(build_expect_with_include_and_length(state, context).into())
}

pub(crate) fn build_response_to(response_obj: JsValue, context: &mut Context) -> JsObject {
    let state = ExpectState {
        actual: response_obj,
        message: None,
        negated: false,
        deep: false,
        nested: false,
        own: false,
        any: false,
        all: false,
        include_mode: false,
        is_response_chain: true,
    };
    build_expect_with_include_and_length(state, context)
}

type JsCallback = fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>;

fn attach_expect_chains(init: &mut ObjectInitializer<'_>, is_response: bool) {
    let realm = init.context().realm().clone();
    let chain_get = NativeFunction::from_fn_ptr(get_chain_same).to_js_function(&realm);
    for prop in [
        "to", "be", "been", "is", "that", "which", "and", "has", "have", "with", "at", "of", "same", "but", "does",
        "still", "also",
    ] {
        init.accessor(js_string!(prop), Some(chain_get.clone()), None, Attribute::CONFIGURABLE);
    }

    let modifiers: [(&str, JsCallback); 6] = [
        ("not", get_mod_not),
        ("deep", get_mod_deep),
        ("nested", get_mod_nested),
        ("own", get_mod_own),
        ("any", get_mod_any),
        ("all", get_mod_all),
    ];
    for (name, getter) in modifiers {
        let f = NativeFunction::from_fn_ptr(getter).to_js_function(&realm);
        init.accessor(js_string!(name), Some(f), None, Attribute::CONFIGURABLE);
    }

    let prop_asserts: [(&str, JsCallback); 8] = [
        ("ok", assert_ok),
        ("true", assert_true),
        ("false", assert_false),
        ("null", assert_null),
        ("undefined", assert_undefined),
        ("NaN", assert_nan),
        ("exist", assert_exist),
        ("empty", assert_empty),
    ];
    for (name, getter) in prop_asserts {
        let f = NativeFunction::from_fn_ptr(getter).to_js_function(&realm);
        init.accessor(js_string!(name), Some(f), None, Attribute::CONFIGURABLE);
    }

    let methods: [(&str, JsCallback, usize); 28] = [
        ("equal", method_equal, 1),
        ("equals", method_equal, 1),
        ("eq", method_equal, 1),
        ("eql", method_eql, 1),
        ("eqls", method_eql, 1),
        ("a", method_type, 1),
        ("an", method_type, 1),
        ("above", method_above, 1),
        ("gt", method_above, 1),
        ("greaterThan", method_above, 1),
        ("least", method_least, 1),
        ("gte", method_least, 1),
        ("greaterThanOrEqual", method_least, 1),
        ("below", method_below, 1),
        ("lt", method_below, 1),
        ("lessThan", method_below, 1),
        ("most", method_most, 1),
        ("lte", method_most, 1),
        ("lessThanOrEqual", method_most, 1),
        ("within", method_within, 2),
        ("closeTo", method_close_to, 2),
        ("approximately", method_close_to, 2),
        ("match", method_match, 1),
        ("matches", method_match, 1),
        ("string", method_string, 1),
        ("property", method_property, 2),
        ("keys", method_keys, 1),
        ("key", method_keys, 1),
    ];
    for (name, ptr, len) in methods {
        init.function(NativeFunction::from_fn_ptr(ptr), js_string!(name), len);
    }
    for (name, ptr, len) in [
        ("oneOf", method_one_of as JsCallback, 1),
        ("satisfy", method_satisfy, 1),
        ("satisfies", method_satisfy, 1),
        ("throw", method_throw, 1),
        ("throws", method_throw, 1),
        ("Throw", method_throw, 1),
    ] {
        init.function(NativeFunction::from_fn_ptr(ptr), js_string!(name), len);
    }

    if is_response {
        attach_response_assertions(init, &realm);
    }
}

pub(crate) fn expect_state(this: &JsValue, context: &mut Context) -> JsResult<ExpectState> {
    if let Some(obj) = this.as_object() {
        if let Some(raw_meta) = obj.downcast_ref::<String>()
            && let Ok(meta) = serde_json::from_str::<ExpectMeta>(&raw_meta)
        {
            let actual = obj.get(js_string!("__actual"), context)?;
            return Ok(ExpectState::from_meta_and_actual(meta, actual));
        }
        if let Ok(inner) = obj.get(js_string!("__expectState"), context)
            && let Some(inner_obj) = inner.as_object()
            && let Some(raw_meta) = inner_obj.downcast_ref::<String>()
            && let Ok(meta) = serde_json::from_str::<ExpectMeta>(&raw_meta)
        {
            let actual = inner_obj.get(js_string!("__actual"), context)?;
            return Ok(ExpectState::from_meta_and_actual(meta, actual));
        }
    }
    Err(JsNativeError::typ()
        .with_message("invalid expect assertion target")
        .into())
}

pub(crate) fn build_expect_with_include_and_length(state: ExpectState, context: &mut Context) -> JsObject {
    let meta_json = state.meta_json();
    let is_resp = state.is_response_chain;
    let actual = state.actual;
    let mut init = ObjectInitializer::with_native_data(meta_json, context);
    init.property(js_string!("__actual"), actual, Attribute::empty());
    attach_expect_chains(&mut init, is_resp);

    let len_getter = NativeFunction::from_fn_ptr(get_length_of).to_js_function(init.context().realm());
    init.accessor(js_string!("lengthOf"), Some(len_getter), None, Attribute::CONFIGURABLE);

    let inc_getter = NativeFunction::from_fn_ptr(get_include_fn).to_js_function(init.context().realm());
    for name in ["include", "includes", "contain", "contains"] {
        init.accessor(
            js_string!(name),
            Some(inc_getter.clone()),
            None,
            Attribute::CONFIGURABLE,
        );
    }

    init.build()
}

fn get_chain_same(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    Ok(build_expect_with_include_and_length(state, context).into())
}

fn get_mod_not(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut state = expect_state(this, context)?;
    state.negated = !state.negated;
    Ok(build_expect_with_include_and_length(state, context).into())
}

fn get_mod_deep(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut state = expect_state(this, context)?;
    state.deep = true;
    Ok(build_expect_with_include_and_length(state, context).into())
}

fn get_mod_nested(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut state = expect_state(this, context)?;
    state.nested = true;
    Ok(build_expect_with_include_and_length(state, context).into())
}

fn get_mod_own(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut state = expect_state(this, context)?;
    state.own = true;
    Ok(build_expect_with_include_and_length(state, context).into())
}

fn get_mod_any(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut state = expect_state(this, context)?;
    state.any = true;
    Ok(build_expect_with_include_and_length(state, context).into())
}

fn get_mod_all(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let mut state = expect_state(this, context)?;
    state.all = true;
    Ok(build_expect_with_include_and_length(state, context).into())
}

fn get_length_of(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let len = length_of(&state.actual, context)?;
    let len_state = ExpectState {
        actual: JsValue::from(i64::try_from(len).unwrap_or(i64::MAX) as f64),
        message: state.message.clone(),
        negated: state.negated,
        deep: false,
        nested: false,
        own: false,
        any: false,
        all: false,
        include_mode: false,
        is_response_chain: false,
    };
    let chain_obj = build_expect_with_include_and_length(len_state, context);
    let func = NativeFunction::from_fn_ptr(call_length_of).to_js_function(context.realm());
    let fn_obj: JsObject = func.into();
    fn_obj.set(js_string!("__expectState"), chain_obj.clone(), false, context)?;
    for prop in [
        "to",
        "be",
        "at",
        "of",
        "above",
        "gt",
        "greaterThan",
        "least",
        "gte",
        "greaterThanOrEqual",
        "below",
        "lt",
        "lessThan",
        "most",
        "lte",
        "lessThanOrEqual",
        "within",
        "equal",
        "eq",
        "not",
    ] {
        let val = chain_obj.get(js_string!(prop), context)?;
        fn_obj.set(js_string!(prop), val, false, context)?;
    }
    Ok(fn_obj.into())
}

fn call_length_of(this: &JsValue, args: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let flags = state.flags();
    let actual_len = length_of(&state.actual, context)?;
    let expected = num_of(args.get_or_undefined(0))? as usize;
    flags.assert_cond(
        actual_len == expected,
        format!("expected target to have length {expected} but got {actual_len}"),
        format!("expected target not to have length {expected}"),
    )?;
    Ok(this.clone())
}

fn get_include_fn(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let mut keys_state = state.clone();
    keys_state.include_mode = true;
    let chain_obj = build_expect_with_include_and_length(keys_state, context);
    let func = NativeFunction::from_fn_ptr(method_include).to_js_function(context.realm());
    let fn_obj: JsObject = func.into();
    fn_obj.set(js_string!("__expectState"), chain_obj.clone(), false, context)?;
    for prop in ["keys", "key", "not", "deep", "any", "all"] {
        let val = chain_obj.get(js_string!(prop), context)?;
        fn_obj.set(js_string!(prop), val, false, context)?;
    }
    Ok(fn_obj.into())
}

fn assert_ok(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    state.flags().assert_cond(
        is_truthy(&state.actual),
        format!("expected {} to be truthy", fmt_val(&state.actual, context)),
        format!("expected {} not to be truthy", fmt_val(&state.actual, context)),
    )?;
    Ok(this.clone())
}

fn assert_true(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    state.flags().assert_cond(
        state.actual.as_boolean() == Some(true),
        format!("expected {} to be true", fmt_val(&state.actual, context)),
        "expected value not to be true".to_string(),
    )?;
    Ok(this.clone())
}

fn assert_false(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    state.flags().assert_cond(
        state.actual.as_boolean() == Some(false),
        format!("expected {} to be false", fmt_val(&state.actual, context)),
        "expected value not to be false".to_string(),
    )?;
    Ok(this.clone())
}

fn assert_null(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    state.flags().assert_cond(
        state.actual.is_null(),
        format!("expected {} to be null", fmt_val(&state.actual, context)),
        "expected value not to be null".to_string(),
    )?;
    Ok(this.clone())
}

fn assert_undefined(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    state.flags().assert_cond(
        state.actual.is_undefined(),
        format!("expected {} to be undefined", fmt_val(&state.actual, context)),
        "expected value not to be undefined".to_string(),
    )?;
    Ok(this.clone())
}

fn assert_nan(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    state.flags().assert_cond(
        is_nan_val(&state.actual),
        format!("expected {} to be NaN", fmt_val(&state.actual, context)),
        "expected value not to be NaN".to_string(),
    )?;
    Ok(this.clone())
}

fn assert_exist(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let exists = !state.actual.is_null() && !state.actual.is_undefined();
    state.flags().assert_cond(
        exists,
        format!("expected {} to exist", fmt_val(&state.actual, context)),
        format!("expected {} not to exist", fmt_val(&state.actual, context)),
    )?;
    Ok(this.clone())
}

fn assert_empty(this: &JsValue, _: &[JsValue], context: &mut Context) -> JsResult<JsValue> {
    let state = expect_state(this, context)?;
    let empty = is_empty_val(&state.actual, context)?;
    state.flags().assert_cond(
        empty,
        format!("expected {} to be empty", fmt_val(&state.actual, context)),
        format!("expected {} not to be empty", fmt_val(&state.actual, context)),
    )?;
    Ok(this.clone())
}
