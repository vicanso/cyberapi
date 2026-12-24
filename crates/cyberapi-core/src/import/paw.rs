//! R12 (remainder): Paw / RapidAPI JSON export importer.
//!
//! Imports requests, group/folder hierarchies (both nested trees and
//! parent-id-linked flat lists), headers, query & path parameters,
//! JSON/text/XML/form/multipart/GraphQL/binary bodies, Basic/Bearer/API key/
//! Digest/OAuth 2.0/AWS SigV4 auth, and `environmentDomains` / `environments`.
//! Recognized `com.luckymarmot.*` dynamic values (environment variables, UUID,
//! timestamp) convert to CyberAPI templates; unrecognized dynamic extensions
//! and unsupported auth/body kinds are reported via [`lost`].

use super::lost::{self, Lost};
use super::{ImportBundle, ImportEnvironment, ImportItem, api, content_type_of, guess_content_type, kv};
use crate::auth::{Auth, KeyPlace};
use crate::aws_sigv4::AwsSigV4;
use crate::graphql::GraphQlBody;
use crate::model::{ContentType, FolderSettings, HttpRequest, KvParam};
use crate::oauth::{ClientAuth, Grant, OAuth2};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

#[cfg(test)]
#[path = "paw_tests.rs"]
mod tests;

fn doc(json: &Value) -> &Value {
    for key in ["paw", "rapidapi", "rapidApi", "document"] {
        if let Some(inner) = json.get(key)
            && inner.is_object()
            && (inner.get("requests").is_some()
                || inner.get("groups").is_some()
                || inner.get("items").is_some()
                || inner.get("environmentDomains").is_some()
                || inner.get("environments").is_some())
        {
            return inner;
        }
    }
    json
}

/// Whether `json` looks like a Paw or RapidAPI export document.
pub(super) fn is_paw(json: &Value) -> bool {
    let Some(map) = json.as_object() else {
        return false;
    };
    if map.contains_key("paw")
        || map.contains_key("pawVersion")
        || map.contains_key("rapidapi")
        || map.contains_key("rapidApi")
        || map.contains_key("environmentDomains")
    {
        return true;
    }
    let root = doc(json);
    let Some(rmap) = root.as_object() else {
        return false;
    };
    if rmap.contains_key("environmentDomains") {
        return true;
    }
    if rmap.contains_key("folders")
        || rmap.contains_key("cyberapi")
        || rmap.contains_key("collectionName")
        || rmap.contains_key("colName")
    {
        return false;
    }
    let has_groups = rmap.get("groups").is_some_and(Value::is_array);
    let has_reqs = rmap.get("requests").is_some_and(Value::is_array);
    if !(has_groups || has_reqs) {
        return false;
    }
    rmap.get("requests")
        .and_then(Value::as_array)
        .is_some_and(|reqs| reqs.iter().any(|r| r.get("url").is_some() || r.get("uri").is_some()))
        || has_groups
}

pub(super) fn name(json: &Value) -> Option<&str> {
    let root = doc(json);
    root.get("name")
        .or_else(|| root.pointer("/info/name"))
        .and_then(Value::as_str)
}

pub(super) fn parse(json: &Value) -> ImportBundle {
    let root = doc(json);
    let mut lost = Vec::new();
    let items = parse_hierarchy(root, &mut lost);
    let (environment, environments) = parse_environments(root, &mut lost);
    ImportBundle {
        items,
        environment,
        environments,
        name: name(json).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string),
        lost,
        ..Default::default()
    }
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn bool_flag(value: &Value, key: &str) -> Option<bool> {
    match value.get(key) {
        Some(Value::Bool(flag)) => Some(*flag),
        Some(Value::String(text)) => match text.trim().to_ascii_lowercase().as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn is_enabled(value: &Value) -> bool {
    bool_flag(value, "enabled") != Some(false) && bool_flag(value, "disabled") != Some(true)
}

fn resolve_paw_value(value: Option<&Value>, target: &str, lost: &mut Vec<Lost>) -> String {
    let Some(value) = value else {
        return String::new();
    };
    match value {
        Value::String(text) => text.clone(),
        Value::Number(num) => num.to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Array(parts) => parts
            .iter()
            .map(|part| resolve_paw_value(Some(part), target, lost))
            .collect(),
        Value::Object(map) => {
            if let Some(Value::Array(components)) = map.get("components") {
                return components
                    .iter()
                    .map(|part| resolve_paw_value(Some(part), target, lost))
                    .collect();
            }
            if let Some(kind) = map.get("type").and_then(Value::as_str) {
                return convert_dynamic_value(kind, map, target, lost);
            }
            if map.contains_key("data") {
                return resolve_paw_value(map.get("data"), target, lost);
            }
            String::new()
        }
        Value::Null => String::new(),
    }
}

fn convert_dynamic_value(kind: &str, map: &Map<String, Value>, target: &str, lost: &mut Vec<Lost>) -> String {
    let short = kind.rsplit('.').next().unwrap_or(kind);
    match short {
        "EnvironmentVariableDynamicValue" | "EnvironmentVariable" => {
            let var = map
                .get("environmentVariable")
                .and_then(|v| v.as_str().or_else(|| v.get("name").and_then(Value::as_str)))
                .or_else(|| map.get("variableName").and_then(Value::as_str))
                .or_else(|| map.get("name").and_then(Value::as_str))
                .unwrap_or_default()
                .trim();
            if var.is_empty() {
                push_dynamic_lost(lost, target, kind);
                String::new()
            } else {
                format!("{{{{{var}}}}}")
            }
        }
        "UUIDDynamicValue" | "UuidDynamicValue" => "{{uuid()}}".into(),
        "TimestampDynamicValue" => "{{timestamp()}}".into(),
        _ => {
            push_dynamic_lost(lost, target, kind);
            let label = short.strip_suffix("DynamicValue").unwrap_or(short);
            format!("{{{{paw:{label}}}}}")
        }
    }
}

fn push_dynamic_lost(lost: &mut Vec<Lost>, target: &str, kind: &str) {
    let expr = format!("paw:{kind}");
    if !lost.iter().any(|entry| {
        entry.target == target
            && matches!(&entry.kind, super::LostKind::Template { expr: existing } if existing == &expr)
    }) {
        lost.push(Lost {
            target: target.to_string(),
            kind: super::LostKind::Template { expr },
        });
    }
}

fn parse_hierarchy(root: &Value, lost: &mut Vec<Lost>) -> Vec<ImportItem> {
    let mut items = Vec::new();
    let has_nested_tree = root.get("items").is_some_and(Value::is_array);
    if has_nested_tree && let Some(list) = root.get("items").and_then(Value::as_array) {
        items.extend(walk_nested(list, "", lost));
        return items;
    }

    let groups = root
        .get("groups")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let requests = root
        .get("requests")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    if groups.is_empty() {
        return walk_nested(requests, "", lost);
    }

    let by_id: HashMap<&str, &Value> = groups
        .iter()
        .filter_map(|g| {
            let id = text(g, "id").trim();
            (!id.is_empty()).then_some((id, g))
        })
        .collect();
    if by_id.is_empty() {
        items.extend(walk_nested(groups, "", lost));
        items.extend(walk_nested(requests, "", lost));
        return items;
    }

    let mut visited = HashSet::new();
    for group in groups {
        let parent = parent_id_of(group);
        if parent.is_none_or(|p| !by_id.contains_key(p)) {
            let id = text(group, "id").trim();
            if let Some(item) = build_group_from_flat(group, id, groups, requests, "", &mut visited, lost) {
                items.push(item);
            }
        }
    }
    for req in requests {
        if parent_id_of(req).is_none_or(|p| !by_id.contains_key(p)) {
            items.push(parse_request(req, "", lost));
        }
    }
    items
}

fn parent_id_of(value: &Value) -> Option<&str> {
    ["parent", "parentId", "group", "groupId"]
        .into_iter()
        .find_map(|key| value.get(key).and_then(Value::as_str).map(str::trim))
        .filter(|s| !s.is_empty())
}

fn walk_nested(list: &[Value], prefix: &str, lost: &mut Vec<Lost>) -> Vec<ImportItem> {
    let mut out = Vec::new();
    for entry in list {
        let kind = text(entry, "type").trim();
        let is_group = kind.eq_ignore_ascii_case("group")
            || kind.eq_ignore_ascii_case("folder")
            || entry.get("children").is_some_and(Value::is_array)
            || entry.get("items").is_some_and(Value::is_array)
            || (entry.get("requests").is_some_and(Value::is_array) && entry.get("url").is_none());
        if is_group {
            let folder_name = text(entry, "name").trim();
            let folder_name = if folder_name.is_empty() { "Group" } else { folder_name };
            let path = lost::join_path(prefix, folder_name);
            let mut children = Vec::new();
            for key in ["items", "children", "groups", "requests"] {
                if let Some(sub) = entry.get(key).and_then(Value::as_array) {
                    children.extend(walk_nested(sub, &path, lost));
                }
            }
            out.push(ImportItem::Folder {
                name: folder_name.to_string(),
                children,
                settings: FolderSettings::default(),
            });
        } else {
            out.push(parse_request(entry, prefix, lost));
        }
    }
    out
}

fn build_group_from_flat<'a>(
    group: &'a Value,
    group_id: &'a str,
    groups: &'a [Value],
    requests: &'a [Value],
    prefix: &str,
    visited: &mut HashSet<String>,
    lost: &mut Vec<Lost>,
) -> Option<ImportItem> {
    if !group_id.is_empty() && !visited.insert(group_id.to_string()) {
        return None;
    }
    let folder_name = text(group, "name").trim();
    let folder_name = if folder_name.is_empty() { "Group" } else { folder_name };
    let path = lost::join_path(prefix, folder_name);
    let mut children = Vec::new();

    for key in ["items", "children", "requests"] {
        if let Some(nested) = group.get(key).and_then(Value::as_array) {
            children.extend(walk_nested(nested, &path, lost));
        }
    }
    if !group_id.is_empty() {
        for sub in groups {
            if parent_id_of(sub) == Some(group_id) {
                let sub_id = text(sub, "id").trim();
                if let Some(item) = build_group_from_flat(sub, sub_id, groups, requests, &path, visited, lost) {
                    children.push(item);
                }
            }
        }
        for req in requests {
            if parent_id_of(req) == Some(group_id) {
                children.push(parse_request(req, &path, lost));
            }
        }
    }
    Some(ImportItem::Folder {
        name: folder_name.to_string(),
        children,
        settings: FolderSettings::default(),
    })
}

fn parse_request(value: &Value, prefix: &str, lost: &mut Vec<Lost>) -> ImportItem {
    let raw_name = text(value, "name").trim();
    let preliminary_target = lost::join_path(prefix, if raw_name.is_empty() { "Request" } else { raw_name });
    let url = resolve_paw_value(value.get("url").or_else(|| value.get("uri")), &preliminary_target, lost);
    let method = text(value, "method");
    let method = if method.trim().is_empty() { "GET" } else { method };
    let (name, mut request) = api(raw_name, method, &url);
    let target = lost::join_path(prefix, &name);

    request.description = text(value, "description").trim().to_string();
    request.headers = parse_kv_source(value.get("headers"), &target, lost);
    for key in ["queryParams", "urlParams", "parameters"] {
        request.query.extend(parse_kv_source(value.get(key), &target, lost));
    }
    for key in ["pathParams", "pathParameters"] {
        request.variables.extend(parse_kv_source(value.get(key), &target, lost));
    }
    request.auth = parse_auth(value, &target, lost);
    apply_body(value, &mut request, &target, lost);

    ImportItem::Api {
        name,
        request: Box::new(request),
    }
}

fn parse_kv_source(source: Option<&Value>, target: &str, lost: &mut Vec<Lost>) -> Vec<KvParam> {
    let Some(source) = source else {
        return Vec::new();
    };
    match source {
        Value::Object(map) => map
            .iter()
            .map(|(k, v)| kv(k, &resolve_paw_value(Some(v), target, lost), true))
            .collect(),
        Value::Array(items) => items
            .iter()
            .filter_map(|item| {
                let key = item
                    .get("name")
                    .or_else(|| item.get("key"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .trim();
                (!key.is_empty()).then(|| {
                    let val = resolve_paw_value(item.get("value"), target, lost);
                    let mut param = kv(key, &val, is_enabled(item));
                    param.description = text(item, "description").trim().to_string();
                    param
                })
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn apply_body(value: &Value, request: &mut HttpRequest, target: &str, lost: &mut Vec<Lost>) {
    if let Some(json_body) = value.get("jsonBody") {
        set_json_or_text_body(json_body, ContentType::Json, request, target, lost);
        return;
    }
    if let Some(form) = value.get("formUrlEncoded") {
        let params = parse_kv_source(Some(form), target, lost);
        request.content_type = ContentType::Form;
        request.body = serde_json::to_string(&params).unwrap_or_default();
        return;
    }
    if let Some(mp) = value.get("multipartBody") {
        let params = parse_multipart_items(Some(mp), target, lost);
        request.content_type = ContentType::Multipart;
        request.body = serde_json::to_string(&params).unwrap_or_default();
        return;
    }
    if let Some(gql) = value.get("graphql").or_else(|| value.get("graphqlBody")) {
        apply_graphql_body(gql, request, target, lost);
        return;
    }
    let Some(body) = value.get("body") else { return };
    if body.is_string() || body.is_array() || body.get("components").is_some() {
        let raw = resolve_paw_value(Some(body), target, lost);
        let ct = request
            .headers
            .iter()
            .find(|h| h.enabled && h.key.eq_ignore_ascii_case("content-type"))
            .and_then(|h| content_type_of(&h.value))
            .unwrap_or_else(|| guess_content_type(&raw));
        request.content_type = ct;
        request.body = raw;
        return;
    }
    let kind = text(body, "type").trim();
    let kind = if kind.is_empty() {
        text(body, "mode").trim()
    } else {
        kind
    };
    match kind.to_ascii_lowercase().as_str() {
        "" | "raw" | "text" | "plain" | "json" | "xml" => {
            let ct = match kind.to_ascii_lowercase().as_str() {
                "json" => ContentType::Json,
                "xml" => ContentType::Xml,
                "text" | "plain" => ContentType::Plain,
                _ => guess_content_type(&resolve_paw_value(
                    body.get("raw").or_else(|| body.get("text")),
                    target,
                    lost,
                )),
            };
            if let Some(raw_val) = body
                .get("json")
                .or_else(|| body.get("raw"))
                .or_else(|| body.get("text"))
                .or_else(|| body.get("value"))
            {
                set_json_or_text_body(raw_val, ct, request, target, lost);
            }
        }
        "form" | "urlencoded" | "formurlencoded" | "x-www-form-urlencoded" => {
            let params = parse_kv_source(body.get("params").or_else(|| body.get("fields")), target, lost);
            request.content_type = ContentType::Form;
            request.body = serde_json::to_string(&params).unwrap_or_default();
        }
        "multipart" | "formdata" | "form-data" => {
            let params = parse_multipart_items(body.get("params").or_else(|| body.get("fields")), target, lost);
            request.content_type = ContentType::Multipart;
            request.body = serde_json::to_string(&params).unwrap_or_default();
        }
        "graphql" => apply_graphql_body(body, request, target, lost),
        "file" | "binary" => {
            let path = resolve_paw_value(body.get("file").or_else(|| body.get("src")), target, lost);
            let path = path.trim();
            request.content_type = ContentType::Binary;
            request.body = if path.is_empty() || path.starts_with("file://") {
                path.to_string()
            } else {
                format!("file://{path}")
            };
        }
        other => lost::push_body(lost, target, other),
    }
}

fn set_json_or_text_body(
    value: &Value,
    default_ct: ContentType,
    request: &mut HttpRequest,
    target: &str,
    lost: &mut Vec<Lost>,
) {
    request.content_type = default_ct;
    request.body = match value {
        Value::Object(map) if !map.contains_key("components") && !map.contains_key("type") => {
            crate::format::json(value)
        }
        Value::Array(items) if items.iter().all(|v| v.is_object() || v.is_number() || v.is_boolean()) => {
            crate::format::json(value)
        }
        _ => resolve_paw_value(Some(value), target, lost),
    };
}

fn parse_multipart_items(source: Option<&Value>, target: &str, lost: &mut Vec<Lost>) -> Vec<KvParam> {
    let Some(items) = source.and_then(Value::as_array) else {
        return parse_kv_source(source, target, lost);
    };
    items
        .iter()
        .filter_map(|item| {
            let key = item
                .get("name")
                .or_else(|| item.get("key"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim();
            if key.is_empty() {
                return None;
            }
            let is_file = text(item, "type").eq_ignore_ascii_case("file") || item.get("file").is_some();
            let raw = if is_file {
                let p = resolve_paw_value(item.get("file").or_else(|| item.get("value")), target, lost);
                if p.trim().is_empty() || p.trim().starts_with("file://") {
                    p.trim().to_string()
                } else {
                    format!("file://{}", p.trim())
                }
            } else {
                resolve_paw_value(item.get("value"), target, lost)
            };
            Some(kv(key, &raw, is_enabled(item)))
        })
        .collect()
}

fn apply_graphql_body(value: &Value, request: &mut HttpRequest, target: &str, lost: &mut Vec<Lost>) {
    let query = resolve_paw_value(value.get("query"), target, lost);
    let variables = match value.get("variables") {
        Some(Value::Object(_)) => crate::format::json(value.get("variables").unwrap_or(&Value::Null)),
        other => resolve_paw_value(other, target, lost),
    };
    request.content_type = ContentType::GraphQl;
    request.body = GraphQlBody {
        query,
        variables,
        operation_name: text(value, "operationName").to_string(),
    }
    .to_body();
}

fn parse_auth(value: &Value, target: &str, lost: &mut Vec<Lost>) -> Auth {
    if let Some(basic) = value.get("httpBasicAuth").and_then(Value::as_object) {
        return Auth::Basic {
            username: resolve_paw_value(basic.get("username"), target, lost),
            password: resolve_paw_value(basic.get("password"), target, lost),
        };
    }
    let Some(auth) = value.get("auth").filter(|a| !a.is_null()) else {
        return Auth::Inherit;
    };
    let ty = text(auth, "type").trim();
    let kind = if ty.is_empty() { text(auth, "scheme").trim() } else { ty };
    match kind.to_ascii_lowercase().as_str() {
        "" | "inherit" => Auth::Inherit,
        "none" => Auth::None,
        "basic" => Auth::Basic {
            username: resolve_paw_value(auth.get("username"), target, lost),
            password: resolve_paw_value(auth.get("password"), target, lost),
        },
        "bearer" => Auth::Bearer {
            token: resolve_paw_value(auth.get("token"), target, lost),
        },
        "digest" => Auth::Digest {
            username: resolve_paw_value(auth.get("username"), target, lost),
            password: resolve_paw_value(auth.get("password"), target, lost),
        },
        "apikey" | "api_key" | "api-key" => Auth::ApiKey {
            name: resolve_paw_value(auth.get("key").or_else(|| auth.get("name")), target, lost),
            value: resolve_paw_value(auth.get("value"), target, lost),
            place: if text(auth, "in").eq_ignore_ascii_case("query") {
                KeyPlace::Query
            } else {
                KeyPlace::Header
            },
        },
        "oauth2" => parse_oauth2(auth, target, lost),
        "awssigv4" | "aws_sigv4" | "aws" => Auth::AwsSigV4(Box::new(AwsSigV4 {
            access_key: resolve_paw_value(auth.get("accessKey").or_else(|| auth.get("accessKeyId")), target, lost),
            secret_key: resolve_paw_value(auth.get("secretKey"), target, lost),
            session_token: resolve_paw_value(auth.get("sessionToken"), target, lost),
            region: resolve_paw_value(auth.get("region"), target, lost),
            service: resolve_paw_value(auth.get("service"), target, lost),
        })),
        other => {
            lost::push_auth(lost, target, other);
            Auth::Inherit
        }
    }
}

fn parse_oauth2(auth: &Value, target: &str, lost: &mut Vec<Lost>) -> Auth {
    let grant = match text(auth, "grantType").to_ascii_lowercase().as_str() {
        "password" => Grant::Password,
        "authorization_code" | "authorizationcode" => Grant::AuthorizationCode,
        "implicit" => Grant::Implicit,
        "device_code" | "devicecode" | "urn:ietf:params:oauth:grant-type:device_code" => Grant::DeviceCode,
        _ => Grant::ClientCredentials,
    };
    let client_auth = match text(auth, "clientAuth").to_ascii_lowercase().as_str() {
        "body" => ClientAuth::Body,
        "private_key_jwt" | "privatekeyjwt" => ClientAuth::PrivateKeyJwt,
        _ => ClientAuth::Header,
    };
    Auth::from(OAuth2 {
        grant,
        token_url: resolve_paw_value(
            auth.get("tokenUrl").or_else(|| auth.get("accessTokenUrl")),
            target,
            lost,
        ),
        authorization_url: resolve_paw_value(auth.get("authorizationUrl"), target, lost),
        device_authorization_url: resolve_paw_value(auth.get("deviceAuthorizationUrl"), target, lost),
        client_id: resolve_paw_value(auth.get("clientId"), target, lost),
        client_secret: resolve_paw_value(auth.get("clientSecret"), target, lost),
        scope: resolve_paw_value(auth.get("scope"), target, lost),
        username: resolve_paw_value(auth.get("username"), target, lost),
        password: resolve_paw_value(auth.get("password"), target, lost),
        client_auth,
        ..Default::default()
    })
}

fn parse_environments(root: &Value, lost: &mut Vec<Lost>) -> (Vec<(String, String)>, Vec<ImportEnvironment>) {
    let mut shared = Vec::new();
    let mut named = Vec::new();

    if let Some(domains) = root.get("environmentDomains").and_then(Value::as_array) {
        let single_domain = domains.len() == 1;
        for domain in domains {
            let domain_name = text(domain, "name").trim();
            if let Some(envs) = domain.get("environments").and_then(Value::as_array) {
                for env in envs {
                    let env_name = text(env, "name").trim();
                    let label = match (single_domain, domain_name.is_empty(), env_name.is_empty()) {
                        (true, _, false) | (_, true, false) => env_name.to_string(),
                        (_, false, false) => format!("{domain_name} / {env_name}"),
                        (_, false, true) => domain_name.to_string(),
                        _ => "Environment".to_string(),
                    };
                    let vars = parse_env_vars(env.get("values").or_else(|| env.get("variables")), lost);
                    named.push(ImportEnvironment {
                        name: label,
                        variables: vars,
                        ..Default::default()
                    });
                }
            } else {
                shared.extend(parse_env_vars(
                    domain.get("variables").or_else(|| domain.get("values")),
                    lost,
                ));
            }
        }
    }

    match root.get("environments") {
        Some(Value::Array(list)) => {
            for env in list {
                let env_name = text(env, "name").trim();
                if env_name.is_empty() {
                    continue;
                }
                let vars = parse_env_vars(env.get("variables").or_else(|| env.get("values")), lost);
                named.push(ImportEnvironment {
                    name: env_name.to_string(),
                    variables: vars,
                    ..Default::default()
                });
            }
        }
        Some(Value::Object(map)) => {
            for (env_name, val) in map {
                let vars = parse_env_vars(Some(val), lost);
                named.push(ImportEnvironment {
                    name: env_name.clone(),
                    variables: vars,
                    ..Default::default()
                });
            }
        }
        _ => {}
    }

    (shared, named)
}

fn parse_env_vars(value: Option<&Value>, lost: &mut Vec<Lost>) -> Vec<(String, String)> {
    match value {
        Some(Value::Object(map)) => map
            .iter()
            .map(|(k, v)| (k.clone(), resolve_paw_value(Some(v), "", lost)))
            .collect(),
        Some(Value::Array(_)) => parse_kv_source(value, "", lost)
            .into_iter()
            .filter(|p| p.enabled && !p.key.is_empty())
            .map(|p| (p.key, p.value))
            .collect(),
        _ => Vec::new(),
    }
}
