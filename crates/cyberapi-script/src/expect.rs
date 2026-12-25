//! `pm.test`, global `test`, and Chai BDD `pm.expect` / `expect` chain builder.

use crate::expect_chai::{ExpectFlags, fmt_val, is_empty_val, is_nan_val, is_truthy, length_of, num_of};
use crate::expect_methods::{
    method_above, method_below, method_close_to, method_eql, method_equal, method_include, method_keys, method_least,
    method_match, method_most, method_one_of, method_property, method_satisfy, method_string, method_throw,
    method_type, method_within,
};
use crate::expect_response::attach_response_assertions;
use crate::state::{SharedState, arg_str, format_js_value, is_thenable, throw_type};
use rquickjs::convert::Coerced;
use rquickjs::function::{Opt, Rest, This};
use rquickjs::object::{Accessor, Property};
use rquickjs::{Ctx, Error, FromJs as _, Function, Object, Result, String as JsString, Value};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Clone, Default)]
pub(crate) struct ExpectProtos<'js> {
    pub base: Option<Object<'js>>,
    pub response: Option<Object<'js>>,
}

pub(crate) type ExpectProtosRef<'js> = Rc<RefCell<ExpectProtos<'js>>>;

impl<'js> ExpectProtos<'js> {
    pub(crate) fn clear(&mut self) {
        self.base = None;
        self.response = None;
    }
}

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
    #[serde(skip_serializing_if = "Option::is_none")]
    state_attached: Option<bool>,
}

#[derive(Clone, Debug)]
pub(crate) struct ExpectState<'js> {
    pub actual: Value<'js>,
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

impl<'js> ExpectState<'js> {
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
            state_attached: None,
        };
        serde_json::to_string(&meta).unwrap_or_default()
    }

    fn from_meta_and_actual(meta: ExpectMeta, actual: Value<'js>) -> Self {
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

pub(crate) fn js_pm_test<'js>(
    ctx: &Ctx<'js>,
    state: &SharedState,
    name_arg: Opt<Value<'js>>,
    cb_arg: Opt<Value<'js>>,
) -> Result<()> {
    let name_val = name_arg.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let name = arg_str(ctx, &name_val)?;
    let callback = cb_arg
        .0
        .and_then(Value::into_function)
        .ok_or_else(|| throw_type(ctx, "pm.test(name, fn) requires a callback function"))?;

    match callback.call::<_, Value<'js>>(()) {
        Ok(ret) => {
            if is_thenable(&ret)? {
                state.borrow_mut().push_test(
                    ctx,
                    name,
                    false,
                    Some("async tests are not supported in pure-computation scripts".to_string()),
                )?;
            } else {
                state.borrow_mut().push_test(ctx, name, true, None)?;
            }
        }
        Err(Error::Allocation) => return Err(Error::Allocation),
        Err(Error::Exception) => {
            let exc = ctx.catch();
            if crate::vm::is_limit_exception(ctx, &exc) {
                return Err(ctx.throw(exc));
            }
            let message = extract_js_error_message(ctx, &exc);
            state.borrow_mut().push_test(ctx, name, false, Some(message))?;
        }
        Err(other) => {
            state
                .borrow_mut()
                .push_test(ctx, name, false, Some(other.to_string()))?;
        }
    }
    Ok(())
}

pub(crate) fn extract_js_error_message<'js>(ctx: &Ctx<'js>, exc: &Value<'js>) -> String {
    if let Some(obj) = exc.as_object() {
        if let Ok(Some(msg)) = obj.get::<_, Option<Coerced<JsString<'js>>>>("message")
            && let Ok(text) = msg.0.to_string_lossy()
        {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        if let Ok(text) = Coerced::<JsString<'js>>::from_js(ctx, exc.clone()).and_then(|s| s.0.to_string_lossy()) {
            return text;
        }
    }
    format_js_value(ctx, exc, 0, false)
}

pub(crate) fn js_pm_expect<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    protos: &ExpectProtosRef<'js>,
    actual: Opt<Value<'js>>,
    msg: Opt<Value<'js>>,
) -> Result<Value<'js>> {
    let actual = actual.0.unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let message = msg
        .0
        .filter(|v| !v.is_undefined() && !v.is_null())
        .map(|v| arg_str(ctx, &v))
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
    build_expect_with_include_and_length(ctx, shared, protos, state).map(Object::into_value)
}

pub(crate) fn build_response_to<'js>(
    ctx: &Ctx<'js>,
    response_obj: Value<'js>,
    shared: &SharedState,
    protos: &ExpectProtosRef<'js>,
) -> Result<Object<'js>> {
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
    build_expect_with_include_and_length(ctx, shared, protos, state)
}

fn ensure_expect_proto<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    protos: &ExpectProtosRef<'js>,
    is_response: bool,
) -> Result<Object<'js>> {
    if !is_response && let Some(base) = protos.borrow().base.as_ref() {
        return Ok(base.clone());
    }
    if is_response && let Some(resp) = protos.borrow().response.as_ref() {
        return Ok(resp.clone());
    }

    let base = if let Some(existing) = protos.borrow().base.as_ref() {
        existing.clone()
    } else {
        let proto = Object::new(ctx.clone())?;
        attach_expect_chains(ctx, shared, protos, &proto)?;
        protos.borrow_mut().base = Some(proto.clone());
        proto
    };

    if !is_response {
        return Ok(base);
    }

    let resp_proto = Object::new_proto(ctx.clone(), Some(&base))?;
    attach_response_assertions(ctx, &resp_proto, shared)?;
    protos.borrow_mut().response = Some(resp_proto.clone());
    Ok(resp_proto)
}

fn attach_expect_chains<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    protos: &ExpectProtosRef<'js>,
    obj: &Object<'js>,
) -> Result<()> {
    for prop in [
        "to", "be", "been", "is", "that", "which", "and", "has", "have", "with", "at", "of", "same", "but", "does",
        "still", "also",
    ] {
        let sh = shared.clone();
        let pr = protos.clone();
        obj.prop(
            prop,
            Accessor::from(move |c: Ctx<'js>, this: This<Value<'js>>| get_chain_same(&c, &sh, &pr, this))
                .configurable(),
        )?;
    }

    type ModifierGetter =
        for<'a> fn(&Ctx<'a>, &SharedState, &ExpectProtosRef<'a>, This<Value<'a>>) -> Result<Value<'a>>;
    type PropAssertGetter<'a> = fn(Ctx<'a>, This<Value<'a>>) -> Result<Value<'a>>;

    let modifiers: [(&str, ModifierGetter); 6] = [
        ("not", get_mod_not),
        ("deep", get_mod_deep),
        ("nested", get_mod_nested),
        ("own", get_mod_own),
        ("any", get_mod_any),
        ("all", get_mod_all),
    ];
    for (name, getter) in modifiers {
        let sh = shared.clone();
        let pr = protos.clone();
        obj.prop(
            name,
            Accessor::from(move |c: Ctx<'js>, this: This<Value<'js>>| getter(&c, &sh, &pr, this)).configurable(),
        )?;
    }

    let prop_asserts: [(&str, PropAssertGetter<'js>); 8] = [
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
        obj.prop(name, Accessor::from(getter).configurable())?;
    }

    attach_expect_methods(ctx, shared, protos, obj)
}

fn attach_expect_methods<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    protos: &ExpectProtosRef<'js>,
    obj: &Object<'js>,
) -> Result<()> {
    type ExpectMethodFn<'a> = fn(Ctx<'a>, This<Value<'a>>, Rest<Value<'a>>) -> Result<Value<'a>>;

    let methods: [(&str, ExpectMethodFn<'js>, usize); 33] = [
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
        ("keys", method_keys, 1),
        ("key", method_keys, 1),
        ("oneOf", method_one_of, 1),
        ("satisfy", method_satisfy, 1),
        ("satisfies", method_satisfy, 1),
        ("throw", method_throw, 1),
        ("throws", method_throw, 1),
        ("Throw", method_throw, 1),
    ];
    for (name, ptr, len) in methods {
        obj.set(name, Function::new(ctx.clone(), ptr)?.with_length(len)?)?;
    }

    let sh_prop = shared.clone();
    let pr_prop = protos.clone();
    obj.set(
        "property",
        Function::new(
            ctx.clone(),
            move |c: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>| {
                method_property(&c, &sh_prop, &pr_prop, this, &args.0)
            },
        )?
        .with_length(2)?,
    )?;

    let sh_len = shared.clone();
    let pr_len = protos.clone();
    obj.prop(
        "lengthOf",
        Accessor::from(move |c: Ctx<'js>, this: This<Value<'js>>| get_length_of(&c, &sh_len, &pr_len, this))
            .configurable(),
    )?;
    for name in ["include", "includes", "contain", "contains"] {
        let sh_inc = shared.clone();
        let pr_inc = protos.clone();
        obj.prop(
            name,
            Accessor::from(move |c: Ctx<'js>, this: This<Value<'js>>| get_include_fn(&c, &sh_inc, &pr_inc, this))
                .configurable(),
        )?;
    }

    Ok(())
}

pub(crate) fn expect_state<'js>(ctx: &Ctx<'js>, this: &Value<'js>) -> Result<ExpectState<'js>> {
    if let Some(obj) = this.as_object() {
        if let Ok(Some(raw_meta)) = obj.get::<_, Option<String>>("__expectMeta")
            && let Ok(meta) = serde_json::from_str::<ExpectMeta>(&raw_meta)
        {
            let actual: Value<'js> = obj.get("__actual")?;
            return Ok(ExpectState::from_meta_and_actual(meta, actual));
        }
        if let Ok(Some(inner_obj)) = obj.get::<_, Option<Object<'js>>>("__expectState")
            && let Ok(Some(raw_meta)) = inner_obj.get::<_, Option<String>>("__expectMeta")
            && let Ok(meta) = serde_json::from_str::<ExpectMeta>(&raw_meta)
        {
            let actual: Value<'js> = inner_obj.get("__actual")?;
            return Ok(ExpectState::from_meta_and_actual(meta, actual));
        }
    }
    Err(throw_type(ctx, "invalid expect assertion target"))
}

pub(crate) fn build_expect_with_include_and_length<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    protos: &ExpectProtosRef<'js>,
    state: ExpectState<'js>,
) -> Result<Object<'js>> {
    let meta_json = state.meta_json();
    let proto = ensure_expect_proto(ctx, shared, protos, state.is_response_chain)?;
    let obj = Object::new_proto(ctx.clone(), Some(&proto))?;
    obj.prop("__expectMeta", Property::from(meta_json))?;
    obj.prop("__actual", Property::from(state.actual))?;
    Ok(obj)
}

fn get_chain_same<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    protos: &ExpectProtosRef<'js>,
    this: This<Value<'js>>,
) -> Result<Value<'js>> {
    let state = expect_state(ctx, &this.0)?;
    build_expect_with_include_and_length(ctx, shared, protos, state).map(Object::into_value)
}

fn get_mod_not<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    protos: &ExpectProtosRef<'js>,
    this: This<Value<'js>>,
) -> Result<Value<'js>> {
    let mut state = expect_state(ctx, &this.0)?;
    state.negated = !state.negated;
    build_expect_with_include_and_length(ctx, shared, protos, state).map(Object::into_value)
}

fn get_mod_deep<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    protos: &ExpectProtosRef<'js>,
    this: This<Value<'js>>,
) -> Result<Value<'js>> {
    let mut state = expect_state(ctx, &this.0)?;
    state.deep = true;
    build_expect_with_include_and_length(ctx, shared, protos, state).map(Object::into_value)
}

fn get_mod_nested<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    protos: &ExpectProtosRef<'js>,
    this: This<Value<'js>>,
) -> Result<Value<'js>> {
    let mut state = expect_state(ctx, &this.0)?;
    state.nested = true;
    build_expect_with_include_and_length(ctx, shared, protos, state).map(Object::into_value)
}

fn get_mod_own<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    protos: &ExpectProtosRef<'js>,
    this: This<Value<'js>>,
) -> Result<Value<'js>> {
    let mut state = expect_state(ctx, &this.0)?;
    state.own = true;
    build_expect_with_include_and_length(ctx, shared, protos, state).map(Object::into_value)
}

fn get_mod_any<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    protos: &ExpectProtosRef<'js>,
    this: This<Value<'js>>,
) -> Result<Value<'js>> {
    let mut state = expect_state(ctx, &this.0)?;
    state.any = true;
    build_expect_with_include_and_length(ctx, shared, protos, state).map(Object::into_value)
}

fn get_mod_all<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    protos: &ExpectProtosRef<'js>,
    this: This<Value<'js>>,
) -> Result<Value<'js>> {
    let mut state = expect_state(ctx, &this.0)?;
    state.all = true;
    build_expect_with_include_and_length(ctx, shared, protos, state).map(Object::into_value)
}

fn get_length_of<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    protos: &ExpectProtosRef<'js>,
    this: This<Value<'js>>,
) -> Result<Value<'js>> {
    let state = expect_state(ctx, &this.0)?;
    let len = length_of(ctx, &state.actual)?;
    let len_state = ExpectState {
        actual: Value::new_number(ctx.clone(), i64::try_from(len).unwrap_or(i64::MAX) as f64),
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
    let chain_obj = build_expect_with_include_and_length(ctx, shared, protos, len_state)?;
    let fn_obj = Function::new(ctx.clone(), call_length_of)?.with_length(1)?;
    fn_obj.prop("__expectState", Property::from(chain_obj.clone()))?;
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
        let val: Value<'js> = chain_obj.get(prop)?;
        fn_obj.set(prop, val)?;
    }
    Ok(fn_obj.into_value())
}

fn call_length_of<'js>(ctx: Ctx<'js>, this: This<Value<'js>>, args: Rest<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    let flags = state.flags();
    let actual_len = length_of(&ctx, &state.actual)?;
    let arg0 = args
        .0
        .first()
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let expected = num_of(&ctx, &arg0)? as usize;
    flags.assert_cond(
        &ctx,
        actual_len == expected,
        format!("expected target to have length {expected} but got {actual_len}"),
        format!("expected target not to have length {expected}"),
    )?;
    Ok(this.0)
}

fn get_include_fn<'js>(
    ctx: &Ctx<'js>,
    shared: &SharedState,
    protos: &ExpectProtosRef<'js>,
    this: This<Value<'js>>,
) -> Result<Value<'js>> {
    let state = expect_state(ctx, &this.0)?;
    let mut keys_state = state;
    keys_state.include_mode = true;
    let chain_obj = build_expect_with_include_and_length(ctx, shared, protos, keys_state)?;
    let fn_obj = Function::new(ctx.clone(), method_include)?.with_length(1)?;
    fn_obj.prop("__expectState", Property::from(chain_obj.clone()))?;
    for prop in ["keys", "key", "not", "deep", "any", "all"] {
        let val: Value<'js> = chain_obj.get(prop)?;
        fn_obj.set(prop, val)?;
    }
    Ok(fn_obj.into_value())
}

fn assert_ok<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    state.flags().assert_cond(
        &ctx,
        is_truthy(&ctx, &state.actual),
        format!("expected {} to be truthy", fmt_val(&ctx, &state.actual)),
        format!("expected {} not to be truthy", fmt_val(&ctx, &state.actual)),
    )?;
    Ok(this.0)
}

fn assert_true<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    state.flags().assert_cond(
        &ctx,
        state.actual.as_bool() == Some(true),
        format!("expected {} to be true", fmt_val(&ctx, &state.actual)),
        "expected value not to be true".to_string(),
    )?;
    Ok(this.0)
}

fn assert_false<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    state.flags().assert_cond(
        &ctx,
        state.actual.as_bool() == Some(false),
        format!("expected {} to be false", fmt_val(&ctx, &state.actual)),
        "expected value not to be false".to_string(),
    )?;
    Ok(this.0)
}

fn assert_null<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    state.flags().assert_cond(
        &ctx,
        state.actual.is_null(),
        format!("expected {} to be null", fmt_val(&ctx, &state.actual)),
        "expected value not to be null".to_string(),
    )?;
    Ok(this.0)
}

fn assert_undefined<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    state.flags().assert_cond(
        &ctx,
        state.actual.is_undefined(),
        format!("expected {} to be undefined", fmt_val(&ctx, &state.actual)),
        "expected value not to be undefined".to_string(),
    )?;
    Ok(this.0)
}

fn assert_nan<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    state.flags().assert_cond(
        &ctx,
        is_nan_val(&state.actual),
        format!("expected {} to be NaN", fmt_val(&ctx, &state.actual)),
        "expected value not to be NaN".to_string(),
    )?;
    Ok(this.0)
}

fn assert_exist<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    let exists = !state.actual.is_null() && !state.actual.is_undefined();
    state.flags().assert_cond(
        &ctx,
        exists,
        format!("expected {} to exist", fmt_val(&ctx, &state.actual)),
        format!("expected {} not to exist", fmt_val(&ctx, &state.actual)),
    )?;
    Ok(this.0)
}

fn assert_empty<'js>(ctx: Ctx<'js>, this: This<Value<'js>>) -> Result<Value<'js>> {
    let state = expect_state(&ctx, &this.0)?;
    let empty = is_empty_val(&state.actual)?;
    state.flags().assert_cond(
        &ctx,
        empty,
        format!("expected {} to be empty", fmt_val(&ctx, &state.actual)),
        format!("expected {} not to be empty", fmt_val(&ctx, &state.actual)),
    )?;
    Ok(this.0)
}
