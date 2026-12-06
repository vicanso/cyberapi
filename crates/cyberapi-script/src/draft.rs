//! Helpers mutating and reading [`ScriptRequestDraft`] (`pm.request` and Bruno `req`).

use boa_engine::Context;
use cyberapi_core::model::{ContentType, HttpMethod, KvParam};
use cyberapi_core::script::ScriptRequestDraft;
use std::collections::BTreeMap;

pub(crate) fn merged_headers(draft: &ScriptRequestDraft) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let push_or_replace = |list: &mut Vec<(String, String)>, key: &str, val: String| {
        if let Some(existing) = list.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
            existing.0 = key.to_string();
            existing.1 = val;
        } else {
            list.push((key.to_string(), val));
        }
    };
    for kv in draft.filter_headers(&draft.inherited_headers) {
        let name = kv.key.trim();
        if kv.enabled && !name.is_empty() {
            push_or_replace(&mut out, name, kv.value);
        }
    }
    for kv in &draft.headers {
        let name = kv.key.trim();
        if kv.enabled && !name.is_empty() {
            push_or_replace(&mut out, name, kv.value.clone());
        }
    }
    out
}

pub(crate) fn get_header(draft: &ScriptRequestDraft, name: &str) -> Option<String> {
    let target = name.trim();
    if target.is_empty() {
        return None;
    }
    merged_headers(draft)
        .into_iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(target))
        .map(|(_, v)| v)
}

pub(crate) fn has_header(draft: &ScriptRequestDraft, name: &str, expected: Option<&str>) -> bool {
    match get_header(draft, name) {
        Some(val) => expected.is_none_or(|exp| val == exp),
        None => false,
    }
}

pub(crate) fn headers_map(draft: &ScriptRequestDraft) -> BTreeMap<String, String> {
    merged_headers(draft).into_iter().collect()
}

pub(crate) fn mark_inherited_removed(draft: &mut ScriptRequestDraft, name: &str) {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return;
    }
    if !draft
        .removed_inherited_headers
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(trimmed))
    {
        draft.removed_inherited_headers.push(trimmed.to_string());
    }
}

pub(crate) fn add_header(draft: &mut ScriptRequestDraft, key: &str, value: &str) {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return;
    }
    draft.headers.push(KvParam {
        key: trimmed.to_string(),
        value: value.to_string(),
        enabled: true,
        ..Default::default()
    });
}

pub(crate) fn upsert_header(draft: &mut ScriptRequestDraft, key: &str, value: &str) {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return;
    }
    mark_inherited_removed(draft, trimmed);
    let mut updated = false;
    draft.headers.retain_mut(|kv| {
        if kv.key.trim().eq_ignore_ascii_case(trimmed) {
            if !updated {
                kv.key = trimmed.to_string();
                kv.value = value.to_string();
                kv.enabled = true;
                updated = true;
                true
            } else {
                false
            }
        } else {
            true
        }
    });
    if !updated {
        add_header(draft, trimmed, value);
    }
}

pub(crate) fn remove_header(draft: &mut ScriptRequestDraft, key: &str) {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return;
    }
    mark_inherited_removed(draft, trimmed);
    draft.headers.retain(|kv| !kv.key.trim().eq_ignore_ascii_case(trimmed));
}

pub(crate) fn get_query(draft: &ScriptRequestDraft, key: &str) -> Option<String> {
    let trimmed = key.trim();
    draft
        .query
        .iter()
        .rev()
        .find(|kv| kv.enabled && kv.key.trim() == trimmed)
        .map(|kv| kv.value.clone())
}

pub(crate) fn has_query(draft: &ScriptRequestDraft, key: &str) -> bool {
    get_query(draft, key).is_some()
}

pub(crate) fn query_map(draft: &ScriptRequestDraft) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for kv in &draft.query {
        let name = kv.key.trim();
        if kv.enabled && !name.is_empty() {
            out.insert(name.to_string(), kv.value.clone());
        }
    }
    out
}

pub(crate) fn add_query(draft: &mut ScriptRequestDraft, key: &str, value: &str) {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return;
    }
    draft.query.push(KvParam {
        key: trimmed.to_string(),
        value: value.to_string(),
        enabled: true,
        ..Default::default()
    });
}

pub(crate) fn upsert_query(draft: &mut ScriptRequestDraft, key: &str, value: &str) {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return;
    }
    let mut updated = false;
    draft.query.retain_mut(|kv| {
        if kv.key.trim() == trimmed {
            if !updated {
                kv.key = trimmed.to_string();
                kv.value = value.to_string();
                kv.enabled = true;
                updated = true;
                true
            } else {
                false
            }
        } else {
            true
        }
    });
    if !updated {
        add_query(draft, trimmed, value);
    }
}

pub(crate) fn remove_query(draft: &mut ScriptRequestDraft, key: &str) {
    let trimmed = key.trim();
    draft.query.retain(|kv| kv.key.trim() != trimmed);
}

pub(crate) fn set_method(draft: &mut ScriptRequestDraft, raw: &str) -> Result<(), &'static str> {
    if matches!(draft.method, HttpMethod::Grpc | HttpMethod::WebSocket) {
        return Err("pm.request.method cannot be changed for gRPC or WebSocket APIs");
    }
    let next = HttpMethod::parse_lenient(raw);
    if matches!(next, HttpMethod::Grpc | HttpMethod::WebSocket) {
        return Err("pm.request.method cannot switch an HTTP request to gRPC or WebSocket");
    }
    draft.method = next;
    Ok(())
}

pub(crate) fn body_mode(content_type: ContentType) -> &'static str {
    match content_type {
        ContentType::Form => "urlencoded",
        ContentType::Multipart => "formdata",
        ContentType::Binary => "file",
        ContentType::GraphQl => "graphql",
        ContentType::Json | ContentType::Xml | ContentType::Plain => "raw",
    }
}

pub(crate) fn update_raw_body(draft: &mut ScriptRequestDraft, raw: String) -> Result<(), &'static str> {
    if draft.content_type == ContentType::Binary {
        return Err("binary file request body path cannot be modified from scripts");
    }
    draft.body = raw;
    Ok(())
}

pub(crate) fn parse_url_parts(raw: &str) -> Option<url::Url> {
    if let Ok(parsed) = url::Url::parse(raw) {
        return Some(parsed);
    }
    let trimmed = raw.trim();
    let after_prefix = if let Some(rest) = trimmed.strip_prefix("{{") {
        rest.find("}}").map(|i| &rest[i + 2..]).unwrap_or(trimmed)
    } else {
        trimmed
    };
    let path = if after_prefix.starts_with('/') {
        after_prefix.to_string()
    } else {
        format!("/{after_prefix}")
    };
    url::Url::parse(&format!("http://placeholder.invalid{path}")).ok()
}

pub(crate) fn path_with_query(draft: &ScriptRequestDraft) -> String {
    let base_path = parse_url_parts(&draft.uri).map_or_else(
        || draft.uri.clone(),
        |u| {
            let mut out = u.path().to_string();
            if let Some(q) = u.query() {
                out.push('?');
                out.push_str(q);
            }
            out
        },
    );
    let enabled_q: Vec<String> = draft
        .query
        .iter()
        .filter(|kv| kv.enabled && !kv.key.trim().is_empty())
        .map(|kv| format!("{}={}", kv.key.trim(), kv.value))
        .collect();
    if enabled_q.is_empty() {
        base_path
    } else if base_path.contains('?') {
        format!("{base_path}&{}", enabled_q.join("&"))
    } else {
        format!("{base_path}?{}", enabled_q.join("&"))
    }
}

pub(crate) fn parse_kv_arg(
    args: &[boa_engine::JsValue],
    context: &mut Context,
) -> boa_engine::JsResult<(String, String)> {
    use boa_engine::{JsArgs, JsNativeError, js_string};
    let first = args.get_or_undefined(0);
    if let Some(obj) = first.as_object() {
        let key_val = obj.get(js_string!("key"), context)?;
        let key = crate::state::arg_str(&key_val, context)?;
        let val_val = obj.get(js_string!("value"), context)?;
        let value = if val_val.is_undefined() || val_val.is_null() {
            String::new()
        } else {
            crate::state::arg_str(&val_val, context)?
        };
        return Ok((key, value));
    }
    let text = crate::state::arg_str(first, context)?;
    if args.len() >= 2 {
        let value = crate::state::arg_str(args.get_or_undefined(1), context)?;
        return Ok((text, value));
    }
    if let Some((k, v)) = text.split_once(':') {
        return Ok((k.trim().to_string(), v.trim().to_string()));
    }
    Err(JsNativeError::typ()
        .with_message("expected { key, value }, (key, value), or 'Key: Value'")
        .into())
}
