//! Chai BDD assertion comparison helpers (`expect_chai`) used by `expect.rs`.

use crate::state::{arg_str, array_len, format_js_value, js_to_json};
use boa_engine::object::builtins::{JsArray, JsRegExp};
use boa_engine::property::PropertyKey;
use boa_engine::{Context, JsNativeError, JsObject, JsResult, JsValue, JsVariant, js_string};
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
    pub(crate) fn fail(&self, detail: String) -> boa_engine::JsError {
        let msg = match &self.message {
            Some(prefix) if !prefix.is_empty() => format!("{prefix}: {detail}"),
            _ => detail,
        };
        JsNativeError::error().with_message(msg).into()
    }

    pub(crate) fn assert_cond(&self, raw_ok: bool, pos_msg: String, neg_msg: String) -> JsResult<()> {
        let passed = if self.negated { !raw_ok } else { raw_ok };
        if passed {
            Ok(())
        } else {
            Err(self.fail(if self.negated { neg_msg } else { pos_msg }))
        }
    }
}

pub(crate) fn is_truthy(val: &JsValue) -> bool {
    val.to_boolean()
}

pub(crate) fn is_nan_val(val: &JsValue) -> bool {
    matches!(val.variant(), JsVariant::Float64(n) if n.is_nan())
}

pub(crate) fn is_empty_val(val: &JsValue, context: &mut Context) -> JsResult<bool> {
    match val.variant() {
        JsVariant::String(s) => Ok(s.is_empty()),
        JsVariant::Object(obj) => {
            if obj.is_array() {
                Ok(array_len(&obj, context)? == 0)
            } else {
                Ok(obj.own_property_keys(context)?.is_empty())
            }
        }
        JsVariant::Null | JsVariant::Undefined => Ok(true),
        _ => Ok(false),
    }
}

pub(crate) fn length_of(val: &JsValue, context: &mut Context) -> JsResult<usize> {
    match val.variant() {
        JsVariant::String(s) => Ok(s.to_std_string_escaped().chars().count()),
        JsVariant::Object(obj) => {
            if obj.is_array() {
                let len = array_len(&obj, context)?;
                Ok(usize::try_from(len).unwrap_or(usize::MAX))
            } else {
                let len_val = obj.get(js_string!("length"), context)?;
                if let Some(n) = len_val.as_number() {
                    Ok(usize::try_from(n as i64).unwrap_or(0))
                } else {
                    Err(JsNativeError::typ()
                        .with_message("target does not have a length property")
                        .into())
                }
            }
        }
        _ => Err(JsNativeError::typ()
            .with_message("expected a string, array, or object with length")
            .into()),
    }
}

pub(crate) fn type_name_of(val: &JsValue, context: &mut Context) -> String {
    match val.variant() {
        JsVariant::Undefined => "undefined".into(),
        JsVariant::Null => "null".into(),
        JsVariant::Boolean(_) => "boolean".into(),
        JsVariant::Integer32(_) | JsVariant::Float64(_) => "number".into(),
        JsVariant::BigInt(_) => "bigint".into(),
        JsVariant::String(_) => "string".into(),
        JsVariant::Symbol(_) => "symbol".into(),
        JsVariant::Object(obj) => {
            if obj.is_array() {
                "array".into()
            } else if obj.is_callable() {
                "function".into()
            } else if JsRegExp::from_object(obj.clone()).is_ok() {
                "regexp".into()
            } else {
                let _ = context;
                "object".into()
            }
        }
    }
}

pub(crate) fn strict_eq(a: &JsValue, b: &JsValue) -> bool {
    a.strict_equals(b)
}

pub(crate) fn deep_eq(a: &JsValue, b: &JsValue, context: &mut Context, depth: usize) -> JsResult<bool> {
    if depth > 64 {
        return Err(JsNativeError::range()
            .with_message("deep equality recursion depth exceeded")
            .into());
    }
    if a.strict_equals(b) {
        return Ok(true);
    }
    if is_nan_val(a) && is_nan_val(b) {
        return Ok(true);
    }
    let (Some(oa), Some(ob)) = (a.as_object(), b.as_object()) else {
        return Ok(false);
    };
    if oa.is_array() != ob.is_array() {
        return Ok(false);
    }
    if oa.is_array() {
        let la = array_len(&oa, context)?;
        let lb = array_len(&ob, context)?;
        if la != lb {
            return Ok(false);
        }
        for i in 0..la {
            let va = oa.get(i, context)?;
            let vb = ob.get(i, context)?;
            if !deep_eq(&va, &vb, context, depth + 1)? {
                return Ok(false);
            }
        }
        return Ok(true);
    }
    if let (Ok(ra), Ok(rb)) = (JsRegExp::from_object(oa.clone()), JsRegExp::from_object(ob.clone())) {
        return Ok(ra.to_string(context)? == rb.to_string(context)?);
    }
    let keys_a = string_or_index_keys(&oa, context)?;
    let keys_b = string_or_index_keys(&ob, context)?;
    if keys_a.len() != keys_b.len() {
        return Ok(false);
    }
    for key in &keys_a {
        let pkey = PropertyKey::from(js_string!(key.as_str()));
        if !ob.has_own_property(pkey.clone(), context)? {
            return Ok(false);
        }
        let va = oa.get(pkey.clone(), context)?;
        let vb = ob.get(pkey, context)?;
        if !deep_eq(&va, &vb, context, depth + 1)? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn string_or_index_keys(obj: &JsObject, context: &mut Context) -> JsResult<Vec<String>> {
    let mut keys = Vec::new();
    for key in obj.own_property_keys(context)? {
        match key {
            PropertyKey::String(s) => keys.push(s.to_std_string_escaped()),
            PropertyKey::Index(i) => keys.push(i.get().to_string()),
            PropertyKey::Symbol(_) => {}
        }
    }
    Ok(keys)
}

pub(crate) fn value_includes(
    haystack: &JsValue,
    needle: &JsValue,
    deep: bool,
    context: &mut Context,
) -> JsResult<bool> {
    if let Some(s) = haystack.as_string() {
        let sub = arg_str(needle, context)?;
        return Ok(s.to_std_string_escaped().contains(&sub));
    }
    let Some(obj) = haystack.as_object() else {
        return Ok(false);
    };
    if obj.is_array() {
        let len = array_len(&obj, context)?;
        for i in 0..len {
            let item = obj.get(i, context)?;
            let matched = if deep {
                deep_eq(&item, needle, context, 0)?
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
        return Err(JsNativeError::typ()
            .with_message("expected include target to be an object subset, array, or string")
            .into());
    };
    for key in string_or_index_keys(&needle_obj, context)? {
        let pkey = PropertyKey::from(js_string!(key.as_str()));
        if !obj.has_property(pkey.clone(), context)? {
            return Ok(false);
        }
        let actual_v = obj.get(pkey.clone(), context)?;
        let expected_v = needle_obj.get(pkey, context)?;
        let matched = if deep {
            deep_eq(&actual_v, &expected_v, context, 0)?
        } else {
            strict_eq(&actual_v, &expected_v)
        };
        if !matched {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn get_property_path(
    target: &JsValue,
    path: &str,
    nested: bool,
    own: bool,
    context: &mut Context,
) -> JsResult<(bool, JsValue)> {
    let Some(mut cur_obj) = target.as_object() else {
        return Ok((false, JsValue::undefined()));
    };
    if !nested {
        let pkey = PropertyKey::from(js_string!(path));
        let exists = if own {
            cur_obj.has_own_property(pkey.clone(), context)?
        } else {
            cur_obj.has_property(pkey.clone(), context)?
        };
        let val = if exists {
            cur_obj.get(pkey, context)?
        } else {
            JsValue::undefined()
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
        return Ok((false, JsValue::undefined()));
    }
    for (idx, seg) in segments.iter().enumerate() {
        let pkey = PropertyKey::from(js_string!(seg.as_str()));
        let exists = if own && idx == 0 {
            cur_obj.has_own_property(pkey.clone(), context)?
        } else {
            cur_obj.has_property(pkey.clone(), context)?
        };
        if !exists {
            return Ok((false, JsValue::undefined()));
        }
        let next = cur_obj.get(pkey, context)?;
        if idx + 1 == segments.len() {
            return Ok((true, next));
        }
        let Some(next_obj) = next.as_object() else {
            return Ok((false, JsValue::undefined()));
        };
        cur_obj = next_obj;
    }
    Ok((false, JsValue::undefined()))
}

pub(crate) fn collect_expected_keys(args: &[JsValue], context: &mut Context) -> JsResult<Vec<String>> {
    let mut keys = Vec::new();
    if args.len() == 1
        && let Some(obj) = args[0].as_object()
    {
        if obj.is_array() {
            let arr = JsArray::from_object(obj)?;
            let len = arr.length(context)?;
            for i in 0..len {
                keys.push(arg_str(&arr.get(i, context)?, context)?);
            }
            return Ok(keys);
        }
        return string_or_index_keys(&obj, context);
    }
    for arg in args {
        keys.push(arg_str(arg, context)?);
    }
    Ok(keys)
}

pub(crate) fn check_keys(
    target: &JsValue,
    expected: &[String],
    flags: &ExpectFlags,
    context: &mut Context,
) -> JsResult<()> {
    let obj = target
        .as_object()
        .ok_or_else(|| JsNativeError::typ().with_message("expected an object for .keys()"))?;
    let actual_keys: Vec<String> = string_or_index_keys(&obj, context)?;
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
        matched,
        format!("expected object to have {mode} keys {expected:?}, got {actual_keys:?}"),
        format!("expected object not to have {mode} keys {expected:?}"),
    )
}

pub(crate) fn regex_test(pattern: &JsValue, text: &str, context: &mut Context) -> JsResult<bool> {
    if let Some(obj) = pattern.as_object()
        && let Ok(re) = JsRegExp::from_object(obj)
    {
        return re.test(js_string!(text), context);
    }
    let pat = arg_str(pattern, context)?;
    let re = JsRegExp::new(js_string!(pat.as_str()), js_string!(""), context)?;
    re.test(js_string!(text), context)
}

pub(crate) fn num_of(val: &JsValue) -> JsResult<f64> {
    val.as_number().ok_or_else(|| {
        JsNativeError::typ()
            .with_message("expected a number for numeric assertion")
            .into()
    })
}

pub(crate) fn same_json_number_or_val(a: &JsValue, b: &JsValue, context: &mut Context) -> bool {
    if a.strict_equals(b) {
        return true;
    }
    match (js_to_json(a, context, 0), js_to_json(b, context, 0)) {
        (Ok(Some(ja)), Ok(Some(jb))) => ja == jb,
        _ => false,
    }
}

pub(crate) fn fmt_val(v: &JsValue, context: &mut Context) -> String {
    format_js_value(v, context, 0, true)
}
