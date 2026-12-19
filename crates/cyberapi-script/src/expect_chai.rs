//! Chai BDD assertion comparison helpers (`expect_chai`) used by `expect.rs`.

use crate::state::{
    arg_str, array_len, format_js_value, js_to_bool, js_to_json, throw_generic, throw_range, throw_type,
};
use rquickjs::convert::Coerced;
use rquickjs::function::{Constructor, This};
use rquickjs::{Array, Atom, Ctx, Filter, FromJs, Function, Object, Result, String as JsString, Type, Value};
use std::collections::HashSet;

#[derive(Clone, Debug)]
pub(crate) struct ExpectFlags {
    pub message: Option<String>,
    pub negated: bool,
    pub any: bool,
    pub all: bool,
    pub include_mode: bool,
}

impl ExpectFlags {
    pub(crate) fn fail<'js>(&self, ctx: &Ctx<'js>, detail: String) -> rquickjs::Error {
        let msg = match &self.message {
            Some(prefix) if !prefix.is_empty() => format!("{prefix}: {detail}"),
            _ => detail,
        };
        throw_generic(ctx, &msg)
    }

    pub(crate) fn assert_cond<'js>(
        &self,
        ctx: &Ctx<'js>,
        raw_ok: bool,
        pos_msg: String,
        neg_msg: String,
    ) -> Result<()> {
        let passed = if self.negated { !raw_ok } else { raw_ok };
        if passed {
            Ok(())
        } else {
            Err(self.fail(ctx, if self.negated { neg_msg } else { pos_msg }))
        }
    }
}

pub(crate) fn is_truthy<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> bool {
    js_to_bool(ctx, val)
}

pub(crate) fn is_nan_val<'js>(val: &Value<'js>) -> bool {
    val.as_float().is_some_and(f64::is_nan)
}

pub(crate) fn is_empty_val<'js>(val: &Value<'js>) -> Result<bool> {
    match val.type_of() {
        Type::String => Ok(val
            .as_string()
            .and_then(|s| s.to_string_lossy().ok())
            .is_some_and(|s| s.is_empty())),
        Type::Array => Ok(val.as_array().is_some_and(|a| a.is_empty())),
        Type::Null | Type::Undefined | Type::Uninitialized => Ok(true),
        _ => {
            if let Some(obj) = val.as_object() {
                Ok(obj.keys::<Atom<'js>>().next().is_none())
            } else {
                Ok(false)
            }
        }
    }
}

pub(crate) fn length_of<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<usize> {
    match val.type_of() {
        Type::String => {
            let text = val
                .as_string()
                .ok_or_else(|| throw_type(ctx, "invalid string"))?
                .to_string_lossy()?;
            Ok(text.chars().count())
        }
        Type::Array => Ok(val.as_array().map_or(0, Array::len)),
        _ => {
            if let Some(obj) = val.as_object() {
                let len_val: Value<'js> = obj.get("length")?;
                if let Some(n) = len_val.as_number() {
                    Ok(usize::try_from(n as i64).unwrap_or(0))
                } else {
                    Err(throw_type(ctx, "target does not have a length property"))
                }
            } else {
                Err(throw_type(ctx, "expected a string, array, or object with length"))
            }
        }
    }
}

pub(crate) fn is_regexp<'js>(ctx: &Ctx<'js>, obj: &Object<'js>) -> Result<bool> {
    let regexp_ctor: Value<'js> = ctx.globals().get("RegExp")?;
    Ok(obj.is_instance_of(&regexp_ctor))
}

pub(crate) fn type_name_of<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> String {
    match val.type_of() {
        Type::Undefined | Type::Uninitialized => "undefined".into(),
        Type::Null => "null".into(),
        Type::Bool => "boolean".into(),
        Type::Int | Type::Float => "number".into(),
        Type::BigInt => "bigint".into(),
        Type::String => "string".into(),
        Type::Symbol => "symbol".into(),
        Type::Array => "array".into(),
        Type::Function | Type::Constructor => "function".into(),
        _ => {
            if let Some(obj) = val.as_object()
                && is_regexp(ctx, obj).unwrap_or(false)
            {
                "regexp".into()
            } else {
                "object".into()
            }
        }
    }
}

pub(crate) fn strict_eq<'js>(a: &Value<'js>, b: &Value<'js>) -> bool {
    a.strict_eq(b)
}

pub(crate) fn deep_eq<'js>(ctx: &Ctx<'js>, a: &Value<'js>, b: &Value<'js>, depth: usize) -> Result<bool> {
    if depth > 64 {
        return Err(throw_range(ctx, "deep equality recursion depth exceeded"));
    }
    if a.strict_eq(b) {
        return Ok(true);
    }
    if is_nan_val(a) && is_nan_val(b) {
        return Ok(true);
    }
    if a.is_function() || b.is_function() {
        return Ok(false);
    }
    let (Some(oa), Some(ob)) = (a.as_object(), b.as_object()) else {
        return Ok(false);
    };
    if oa.is_array() != ob.is_array() {
        return Ok(false);
    }
    if oa.is_array() {
        let la = array_len(oa);
        let lb = array_len(ob);
        if la != lb {
            return Ok(false);
        }
        for i in 0..la {
            let idx = u32::try_from(i).unwrap_or(u32::MAX);
            let va: Value<'js> = oa.get(idx)?;
            let vb: Value<'js> = ob.get(idx)?;
            if !deep_eq(ctx, &va, &vb, depth + 1)? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    let ra = is_regexp(ctx, oa)?;
    let rb = is_regexp(ctx, ob)?;
    if ra || rb {
        if !(ra && rb) {
            return Ok(false);
        }
        let sa = Coerced::<JsString<'js>>::from_js(ctx, a.clone())?.0.to_string_lossy()?;
        let sb = Coerced::<JsString<'js>>::from_js(ctx, b.clone())?.0.to_string_lossy()?;
        return Ok(sa == sb);
    }
    let keys_a = string_or_index_keys(oa)?;
    let keys_b = string_or_index_keys(ob)?;
    if keys_a.len() != keys_b.len() {
        return Ok(false);
    }
    for key in &keys_a {
        if !has_own_prop(ob, key) {
            return Ok(false);
        }
        let va: Value<'js> = oa.get(key.as_str())?;
        let vb: Value<'js> = ob.get(key.as_str())?;
        if !deep_eq(ctx, &va, &vb, depth + 1)? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn has_own_prop<'js>(obj: &Object<'js>, name: &str) -> bool {
    obj.own_keys::<Atom<'js>>(Filter::new().string()).any(|res| {
        res.ok()
            .and_then(|atom| atom.to_string_lossy().ok())
            .is_some_and(|k| k == name)
    })
}

pub(crate) fn string_or_index_keys<'js>(obj: &Object<'js>) -> Result<Vec<String>> {
    let mut keys = Vec::new();
    for key_res in obj.keys::<Atom<'js>>() {
        let atom = key_res?;
        keys.push(atom.to_string_lossy()?);
    }
    Ok(keys)
}

pub(crate) fn value_includes<'js>(
    ctx: &Ctx<'js>,
    haystack: &Value<'js>,
    needle: &Value<'js>,
    deep: bool,
) -> Result<bool> {
    if let Some(s) = haystack.as_string() {
        let sub = arg_str(ctx, needle)?;
        return Ok(s.to_string_lossy()?.contains(&sub));
    }
    let Some(obj) = haystack.as_object() else {
        return Ok(false);
    };
    if obj.is_array() {
        let len = array_len(obj);
        for i in 0..len {
            let item: Value<'js> = obj.get(u32::try_from(i).unwrap_or(u32::MAX))?;
            let matched = if deep {
                deep_eq(ctx, &item, needle, 0)?
            } else {
                strict_eq(&item, needle)
            };
            if matched {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    let Some(needle_obj) = needle.as_object() else {
        return Err(throw_type(
            ctx,
            "expected include target to be an object subset, array, or string",
        ));
    };
    for key in string_or_index_keys(needle_obj)? {
        if !obj.contains_key(key.as_str())? {
            return Ok(false);
        }
        let actual_v: Value<'js> = obj.get(key.as_str())?;
        let expected_v: Value<'js> = needle_obj.get(key.as_str())?;
        let matched = if deep {
            deep_eq(ctx, &actual_v, &expected_v, 0)?
        } else {
            strict_eq(&actual_v, &expected_v)
        };
        if !matched {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn get_property_path<'js>(
    ctx: &Ctx<'js>,
    target: &Value<'js>,
    path: &str,
    nested: bool,
    own: bool,
) -> Result<(bool, Value<'js>)> {
    let Some(mut cur_obj) = target.as_object().cloned() else {
        return Ok((false, Value::new_undefined(ctx.clone())));
    };
    if !nested {
        let exists = if own {
            has_own_prop(&cur_obj, path)
        } else {
            cur_obj.contains_key(path)?
        };
        let val = if exists {
            cur_obj.get(path)?
        } else {
            Value::new_undefined(ctx.clone())
        };
        return Ok((exists, val));
    }
    let segments: Vec<String> = path
        .replace('[', ".")
        .replace(']', "")
        .split('.')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if segments.is_empty() {
        return Ok((false, Value::new_undefined(ctx.clone())));
    }
    for (idx, seg) in segments.iter().enumerate() {
        let exists = if own && idx == 0 {
            has_own_prop(&cur_obj, seg)
        } else {
            cur_obj.contains_key(seg.as_str())?
        };
        if !exists {
            return Ok((false, Value::new_undefined(ctx.clone())));
        }
        let next: Value<'js> = cur_obj.get(seg.as_str())?;
        if idx + 1 == segments.len() {
            return Ok((true, next));
        }
        let Some(next_obj) = next.as_object() else {
            return Ok((false, Value::new_undefined(ctx.clone())));
        };
        cur_obj = next_obj.clone();
    }
    Ok((false, Value::new_undefined(ctx.clone())))
}

pub(crate) fn collect_expected_keys<'js>(ctx: &Ctx<'js>, args: &[Value<'js>]) -> Result<Vec<String>> {
    let mut keys = Vec::new();
    if args.len() == 1
        && let Some(obj) = args[0].as_object()
    {
        if obj.is_array() {
            let len = array_len(obj);
            for i in 0..len {
                let elem: Value<'js> = obj.get(u32::try_from(i).unwrap_or(u32::MAX))?;
                keys.push(arg_str(ctx, &elem)?);
            }
            return Ok(keys);
        }
        return string_or_index_keys(obj);
    }
    for arg in args {
        keys.push(arg_str(ctx, arg)?);
    }
    Ok(keys)
}

pub(crate) fn check_keys<'js>(
    ctx: &Ctx<'js>,
    target: &Value<'js>,
    expected: &[String],
    flags: &ExpectFlags,
) -> Result<()> {
    let obj = target
        .as_object()
        .ok_or_else(|| throw_type(ctx, "expected an object for .keys()"))?;
    let actual_keys: Vec<String> = string_or_index_keys(obj)?;
    let actual_set: HashSet<&str> = actual_keys.iter().map(String::as_str).collect();
    let expected_set: HashSet<&str> = expected.iter().map(String::as_str).collect();
    let matched = if flags.any {
        expected_set.iter().any(|k| actual_set.contains(k))
    } else if flags.include_mode || flags.all {
        expected_set.is_subset(&actual_set)
    } else {
        actual_set == expected_set
    };
    let mode = if flags.any { "any of" } else { "" };
    flags.assert_cond(
        ctx,
        matched,
        format!("expected object to have {mode} keys {expected:?}, got {actual_keys:?}"),
        format!("expected object not to have {mode} keys {expected:?}"),
    )
}

pub(crate) fn regex_test<'js>(ctx: &Ctx<'js>, pattern: &Value<'js>, text: &str) -> Result<bool> {
    let re = if let Some(obj) = pattern.as_object()
        && is_regexp(ctx, obj)?
    {
        obj.clone()
    } else {
        let pat = arg_str(ctx, pattern)?;
        let ctor: Constructor<'js> = ctx.globals().get("RegExp")?;
        ctor.construct((pat, ""))?
    };
    let test_fn: Function<'js> = re.get("test")?;
    test_fn.call((This(re), text))
}

pub(crate) fn num_of<'js>(ctx: &Ctx<'js>, val: &Value<'js>) -> Result<f64> {
    val.as_number()
        .ok_or_else(|| throw_type(ctx, "expected a number for numeric assertion"))
}

pub(crate) fn same_json_number_or_val<'js>(ctx: &Ctx<'js>, a: &Value<'js>, b: &Value<'js>) -> bool {
    if a.strict_eq(b) {
        return true;
    }
    match (js_to_json(ctx, a, 0), js_to_json(ctx, b, 0)) {
        (Ok(Some(ja)), Ok(Some(jb))) => ja == jb,
        _ => false,
    }
}

pub(crate) fn fmt_val<'js>(ctx: &Ctx<'js>, v: &Value<'js>) -> String {
    format_js_value(ctx, v, 0, true)
}
