//! Variable reference analysis, missing extraction producer matching, and
//! unresolved `{{variable}}` detection for HTTP/GraphQL/gRPC/WebSocket requests.

use crate::inherit::Inherited;
use crate::model::{HttpMethod, HttpRequest, Variable, VariableCategory, path_param_names, split_env_prefix};
use crate::send::{
    append_body_texts, enabled, global_headers, raw_path_param, strip_json_comments, templated_texts,
    uri_templated_tail,
};
use crate::template;

fn is_bare_var_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('$') && !name.contains(['(', ')', '.', ' ', '\t', '\r', '\n', '{', '}'])
}

fn push_var_ref(refs: &mut Vec<(String, bool)>, name: &str, env_only: bool) {
    let name = name.trim();
    if name.is_empty() {
        return;
    }
    if let Some(existing) = refs.iter_mut().find(|(seen, _)| seen == name) {
        if !env_only {
            existing.1 = false;
        }
    } else {
        refs.push((name.to_string(), env_only));
    }
}

fn scan_template_var_refs(text: &str, out: &mut Vec<(String, bool)>, collapse_env_only: bool) {
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.get(1..).and_then(|tail| tail.find("}}")).map(|at| at + 1) else {
            break;
        };
        let inner = &after[..end];
        let whole = &rest[start..start + 2 + end + 2];
        if let Some(expr) = template::parse_inner(whole, inner) {
            if expr.chain.last().map(String::as_str) == Some("value")
                && let Some(param) = expr.params.first()
            {
                let name = param.trim();
                if !name.is_empty() {
                    if collapse_env_only {
                        push_var_ref(out, name, false);
                    } else {
                        out.push((name.to_string(), false));
                    }
                }
            }
        } else {
            let trimmed = inner.trim();
            if is_bare_var_name(trimmed) {
                if collapse_env_only {
                    push_var_ref(out, trimmed, false);
                } else {
                    out.push((trimmed.to_string(), false));
                }
            }
        }
        rest = &rest[start + 2 + end + 2..];
    }
}

/// Collects variable names referenced by `request` (leading URI `{{ENV}}`,
/// path params `:p`/`{p}`, `{{value(name)}}` chains, and bare `{{name}}` across
/// URI, query, headers, body, path param values, global/inherited headers, and
/// effective auth), paired with whether the reference is environment-only.
pub fn referenced_variables(
    request: &HttpRequest,
    variables: &[Variable],
    inherited: &Inherited,
) -> Vec<(String, bool)> {
    let mut refs: Vec<(String, bool)> = Vec::new();
    if let (Some(name), _) = split_env_prefix(request.uri.trim())
        && is_bare_var_name(name)
    {
        push_var_ref(&mut refs, name, true);
    }
    for name in path_param_names(&request.uri) {
        push_var_ref(&mut refs, &name, false);
    }
    for text in templated_texts(request, variables, inherited) {
        scan_template_var_refs(text.as_ref(), &mut refs, true);
    }
    refs
}

/// Returns whether `name` currently resolves to a non-empty value from session
/// `extracted`, `request.variables`, `inherited.variables`, or active `variables`
/// (`Environment`-only when `env_only` is `true`, else `Custom | Environment`).
fn has_variable_value(
    request: &HttpRequest,
    variables: &[Variable],
    inherited: &Inherited,
    extracted: &[(String, String)],
    name: &str,
    env_only: bool,
) -> bool {
    if extracted.iter().any(|(known, _)| known == name) {
        return true;
    }
    if request.variables.iter().any(|kv| {
        kv.enabled
            && kv.key.trim() == name
            && !kv.value.is_empty()
            && !crate::inherit::is_self_reference(name, &kv.value)
    }) {
        return true;
    }
    if inherited.variables.iter().any(|kv| {
        kv.enabled
            && kv.key.trim() == name
            && !kv.value.is_empty()
            && !crate::inherit::is_self_reference(name, &kv.value)
    }) {
        return true;
    }
    variables.iter().any(|v| {
        v.enabled
            && v.name == name
            && !v.value.is_empty()
            && if env_only {
                v.category == VariableCategory::Environment
            } else {
                matches!(v.category, VariableCategory::Custom | VariableCategory::Environment)
            }
    })
}

fn nested_variable_value<'a>(
    variables: &'a [Variable],
    inherited: &'a Inherited,
    name: &str,
    env_only: bool,
) -> Option<&'a str> {
    if !env_only
        && let Some(kv) = inherited.variables.iter().rev().find(|kv| {
            kv.enabled
                && kv.key.trim() == name
                && !kv.value.is_empty()
                && !crate::inherit::is_self_reference(name, &kv.value)
        })
    {
        return Some(kv.value.as_str());
    }
    if !env_only
        && let Some(var) = enabled(variables, VariableCategory::Custom).find(|v| v.name == name && !v.value.is_empty())
    {
        return Some(var.value.as_str());
    }
    enabled(variables, VariableCategory::Environment)
        .find(|v| v.name == name && !v.value.is_empty())
        .map(|v| v.value.as_str())
}

fn collect_explicit_var_refs(
    request: &HttpRequest,
    variables: &[Variable],
    inherited: &Inherited,
) -> Vec<(String, bool)> {
    let mut refs: Vec<(String, bool)> = Vec::new();
    if let (Some(name), _) = split_env_prefix(request.uri.trim())
        && is_bare_var_name(name)
    {
        refs.push((name.to_string(), true));
    }
    scan_template_var_refs(&uri_templated_tail(&request.uri, variables), &mut refs, false);
    let active_paths = path_param_names(&request.uri);
    for kv in &request.variables {
        if kv.enabled && active_paths.iter().any(|name| name == kv.key.trim()) {
            scan_template_var_refs(&kv.value, &mut refs, false);
        }
    }
    for name in &active_paths {
        let request_has_non_self = request.variables.iter().any(|kv| {
            kv.enabled
                && kv.key.trim() == name
                && !kv.value.is_empty()
                && !crate::inherit::is_self_reference(name, &kv.value)
        });
        if !request_has_non_self && let Some(raw) = raw_path_param(request, variables, inherited, &[], name) {
            scan_template_var_refs(raw, &mut refs, false);
        }
    }
    for kv in request.query.iter().filter(|kv| kv.enabled) {
        scan_template_var_refs(&kv.value, &mut refs, false);
    }
    for kv in request.headers.iter().filter(|kv| kv.enabled) {
        scan_template_var_refs(&kv.value, &mut refs, false);
    }
    for v in global_headers(variables) {
        scan_template_var_refs(&v.value, &mut refs, false);
    }
    for kv in inherited.sent_headers() {
        scan_template_var_refs(&kv.value, &mut refs, false);
    }
    for text in inherited.auth(&request.auth).templates() {
        scan_template_var_refs(text, &mut refs, false);
    }
    let mut body_texts = Vec::new();
    append_body_texts(&mut body_texts, request);
    if request.method == HttpMethod::WebSocket && request.body.contains("{{") {
        body_texts.push(strip_json_comments(&request.body).into());
    }
    for text in body_texts {
        scan_template_var_refs(text.as_ref(), &mut refs, false);
    }
    refs
}

/// R7: finds variables referenced by `request` (leading URI `{{ENV}}`,
/// path params `:p`/`{p}`, `{{value(name)}}` including chains like
/// `{{b64.value(name)}}`, and bare `{{name}}` across URI, query, headers,
/// body, path param values, global/inherited headers, and effective auth)
/// that currently have no non-empty value from session `extracted`, API own,
/// folder, active environment, or shared variables, and are produced by another
/// API's enabled extraction.
///
/// `variables` must already be filtered for the active environment with
/// secrets filled (empty string when a secret has no value).
/// `producers` must be ordered by preference (nearest in tree first, excluding
/// the current API itself): `(api_id, api_name, enabled_extraction_names)`.
pub fn missing_extractions(
    request: &HttpRequest,
    variables: &[Variable],
    inherited: &Inherited,
    extracted: &[(String, String)],
    producers: &[(crate::ItemId, String, Vec<String>)],
) -> Vec<crate::assertions::MissingExtraction> {
    if producers.is_empty() {
        return Vec::new();
    }
    let any_missing_candidate = producers
        .iter()
        .flat_map(|(_, _, names)| names.iter())
        .any(|name| !extracted.iter().any(|(known, _)| known == name));
    if !any_missing_candidate {
        return Vec::new();
    }

    let refs: Vec<(String, bool)> = referenced_variables(request, variables, inherited);

    let mut out: Vec<crate::assertions::MissingExtraction> = Vec::new();
    for (name, env_only) in refs {
        if has_variable_value(request, variables, inherited, extracted, &name, env_only) {
            continue;
        }
        let Some((producer_id, producer_name, _)) = producers
            .iter()
            .find(|(_, _, names)| names.iter().any(|candidate| candidate == &name))
        else {
            continue;
        };
        if let Some(existing) = out.iter_mut().find(|entry| &entry.producer_id == producer_id) {
            if !existing.variables.contains(&name) {
                existing.variables.push(name);
            }
        } else {
            out.push(crate::assertions::MissingExtraction {
                producer_id: producer_id.clone(),
                producer_name: producer_name.clone(),
                variables: vec![name],
            });
        }
    }
    out
}

/// Returns unique undefined `{{variable}}` names across the active `request`
/// (URI prefix & path, enabled path/query/header/form rows, global/inherited
/// headers, effective auth, and active body) that have no value and no
/// matching extraction producer (those are owned by [`missing_extractions`]).
pub fn unresolved_variables(
    request: &HttpRequest,
    variables: &[Variable],
    inherited: &Inherited,
    extracted: &[(String, String)],
    producers: &[(crate::ItemId, String, Vec<String>)],
) -> Vec<String> {
    let mut queue: Vec<(String, bool, usize)> = collect_explicit_var_refs(request, variables, inherited)
        .into_iter()
        .map(|(name, env_only)| (name, env_only, 0))
        .collect();
    let mut visited: Vec<(String, bool)> = Vec::new();
    let mut unresolved: Vec<String> = Vec::new();
    let mut index = 0;

    while index < queue.len() {
        let (name, env_only, depth) = queue[index].clone();
        index += 1;
        if visited
            .iter()
            .any(|(seen, seen_env)| seen == &name && *seen_env == env_only)
        {
            continue;
        }
        visited.push((name.clone(), env_only));

        if !has_variable_value(request, variables, inherited, extracted, &name, env_only) {
            let has_producer = producers
                .iter()
                .any(|(_, _, names)| names.iter().any(|candidate| candidate == &name));
            if !has_producer && !unresolved.contains(&name) {
                unresolved.push(name);
            }
            continue;
        }

        if depth < 4
            && let Some(nested) = nested_variable_value(variables, inherited, &name, env_only)
            && nested.contains("{{")
        {
            let mut nested_refs = Vec::new();
            scan_template_var_refs(nested, &mut nested_refs, false);
            for (child_name, child_env_only) in nested_refs {
                queue.push((child_name, child_env_only, depth + 1));
            }
        }
    }

    unresolved
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::Auth;
    use crate::graphql::GraphQlBody;
    use crate::grpc::GrpcBody;
    use crate::model::{ContentType, KvParam};
    use pretty_assertions::assert_eq;

    fn kv(key: &str, value: &str) -> KvParam {
        KvParam {
            key: key.into(),
            value: value.into(),
            enabled: true,
            ..Default::default()
        }
    }

    fn variable(category: VariableCategory, name: &str, value: &str, enabled: bool) -> Variable {
        Variable {
            id: crate::VariableId::new(name),
            collection: crate::CollectionId::new("col"),
            category,
            name: name.into(),
            value: value.into(),
            enabled,
            environment: None,
            created_at: crate::Timestamp::default(),
            updated_at: crate::Timestamp::default(),
        }
    }

    #[test]
    fn missing_extractions_detects_unresolved_references_and_clears_when_provided() {
        let login_id = crate::ItemId::new("login");
        let refresh_id = crate::ItemId::new("refresh");
        let producers = vec![
            (
                login_id.clone(),
                "Login".to_string(),
                vec!["token".to_string(), "baseUrl".to_string(), "userId".to_string()],
            ),
            (
                refresh_id.clone(),
                "Refresh".to_string(),
                vec!["refreshToken".to_string()],
            ),
        ];
        let req = HttpRequest {
            method: HttpMethod::Post,
            uri: "{{baseUrl}}/users/:userId".into(),
            headers: vec![kv("X-Refresh", "{{value(refreshToken)}}")],
            body: r#"{"sig": "{{b64.value(sig)}}", "id": "{{$randomUUID}}", "now": "{{timestamp()}}"}"#.into(),
            auth: Auth::Bearer {
                token: "{{token}}".into(),
            },
            ..Default::default()
        };

        let found = missing_extractions(&req, &[], &Inherited::default(), &[], &producers);
        assert_eq!(
            found,
            vec![
                crate::assertions::MissingExtraction {
                    producer_id: login_id.clone(),
                    producer_name: "Login".into(),
                    variables: vec!["baseUrl".into(), "userId".into(), "token".into()],
                },
                crate::assertions::MissingExtraction {
                    producer_id: refresh_id.clone(),
                    producer_name: "Refresh".into(),
                    variables: vec!["refreshToken".into()],
                },
            ]
        );

        let empty_env = variable(VariableCategory::Custom, "token", "", true);
        let non_empty_env = variable(
            VariableCategory::Environment,
            "baseUrl",
            "https://api.example.com",
            true,
        );
        let partially_satisfied = missing_extractions(
            &req,
            &[empty_env, non_empty_env],
            &Inherited::default(),
            &[("userId".into(), "42".into()), ("refreshToken".into(), "r1".into())],
            &producers,
        );
        assert_eq!(
            partially_satisfied,
            vec![crate::assertions::MissingExtraction {
                producer_id: login_id.clone(),
                producer_name: "Login".into(),
                variables: vec!["token".into()],
            }]
        );

        let chain_req = HttpRequest {
            method: HttpMethod::Get,
            uri: "https://api.example.com/me".into(),
            headers: vec![kv("X-Sig", "{{b64.value(token)}}")],
            ..Default::default()
        };
        assert_eq!(
            missing_extractions(&chain_req, &[], &Inherited::default(), &[], &producers),
            vec![crate::assertions::MissingExtraction {
                producer_id: login_id,
                producer_name: "Login".into(),
                variables: vec!["token".into()],
            }]
        );
        assert!(
            missing_extractions(
                &chain_req,
                &[],
                &Inherited::default(),
                &[("token".into(), "abc".into())],
                &producers
            )
            .is_empty()
        );
    }

    #[test]
    fn unresolved_variables_detects_active_refs_and_skips_builtins_producers_and_empty_path_params() {
        let variables = [
            variable(VariableCategory::Environment, "defined_env", "https://api.test", true),
            variable(VariableCategory::Custom, "defined_custom", "ok", true),
            variable(
                VariableCategory::Custom,
                "nested_ok",
                "https://{{missing_nested}}",
                true,
            ),
            variable(VariableCategory::Custom, "id", "{{unused_missing}}", true),
            variable(VariableCategory::Custom, "custom_host", "https://wrong.test", true),
            variable(VariableCategory::Custom, "disabled_var", "x", false),
        ];
        let producers = vec![(
            crate::ItemId::new("login"),
            "Login".to_string(),
            vec!["extracted_token".to_string()],
        )];

        let form_body = serde_json::to_string(&vec![
            kv("active", "{{missing_form}}"),
            KvParam {
                key: "off".into(),
                value: "{{ignored_form}}".into(),
                enabled: false,
                ..Default::default()
            },
        ])
        .expect("form json");
        let req = HttpRequest {
            method: HttpMethod::Post,
            uri: "{{missing_env}}/users/:empty_colon/{empty_brace}/{{missing_path}}".into(),
            variables: vec![
                kv("empty_colon", ""),
                kv("empty_brace", ""),
                KvParam {
                    key: "disabled_path".into(),
                    value: "{{ignored_path}}".into(),
                    enabled: false,
                    ..Default::default()
                },
            ],
            query: vec![
                kv("q", "{{missing_query}}"),
                KvParam {
                    key: "off_q".into(),
                    value: "{{ignored_query}}".into(),
                    enabled: false,
                    ..Default::default()
                },
            ],
            headers: vec![
                kv("X-Header", "{{missing_header}} {{defined_custom}}"),
                kv("X-Nested", "{{nested_ok}}"),
                kv("X-Disabled", "{{disabled_var}}"),
                KvParam {
                    key: "X-Off".into(),
                    value: "{{ignored_header}}".into(),
                    enabled: false,
                    ..Default::default()
                },
            ],
            auth: Auth::Bearer {
                token: "{{extracted_token}} {{missing_auth}}".into(),
            },
            content_type: ContentType::Form,
            body: form_body,
            ..Default::default()
        };
        assert_eq!(
            unresolved_variables(&req, &variables, &Inherited::default(), &[], &producers),
            vec![
                "missing_env",
                "missing_path",
                "missing_query",
                "missing_header",
                "disabled_var",
                "missing_auth",
                "missing_form",
                "missing_nested",
            ]
        );

        let json_req = HttpRequest {
            method: HttpMethod::Post,
            uri: "{{$randomUrl}}/items/:self_ref/:populated_ref".into(),
            variables: vec![
                kv("self_ref", "{{self_ref}}"),
                kv("populated_ref", "{{missing_path_tpl}}"),
            ],
            content_type: ContentType::Json,
            body: r#"{
                // "commented": "{{ignored_comment}}",
                "id": "{{uuid()}}",
                "ts": "{{timestamp()}}",
                "now": "{{now(%Y-%m-%d)}}",
                "rnd": "{{random(1, 10)}}",
                "str": "{{randomString(8)}}",
                "name": "{{cnName()}}",
                "phone": "{{cnPhone()}}",
                "card": "{{cnIdCard()}}",
                "dyn": "{{$randomEmail}} {{$guid}} {{$randomInt}}",
                "g": "{{g(login, $.data.id)}}",
                "prompt": "{{prompt(OTP)}}",
                "file": "{{openFile()}}",
                "env": "{{env(HOME)}}",
                "shared": "{{mySharedHelper(foo)}}",
                "chained_ok": "{{b64.value(defined_custom)}}",
                "chained_missing": "{{b64.value(missing_body)}}",
                "dup": "{{missing_body}}",
                "direct": "{{missing_body_two}}"
            }"#
            .into(),
            ..Default::default()
        };
        assert_eq!(
            unresolved_variables(&json_req, &variables, &Inherited::default(), &[], &producers),
            vec!["self_ref", "missing_path_tpl", "missing_body", "missing_body_two"]
        );

        let env_and_nested = HttpRequest {
            method: HttpMethod::Post,
            uri: "{{custom_host}}/check".into(),
            headers: vec![kv("X-Url", "{{nested_ok}}")],
            content_type: ContentType::Json,
            body: r#"{"id": "{{uuid()}}"}"#.into(),
            ..Default::default()
        };
        assert_eq!(
            unresolved_variables(&env_and_nested, &variables, &Inherited::default(), &[], &producers),
            vec!["custom_host", "missing_nested"]
        );

        let env_fn_uri = HttpRequest {
            uri: "{{env(HOST)}}/items".into(),
            ..Default::default()
        };
        assert!(unresolved_variables(&env_fn_uri, &variables, &Inherited::default(), &[], &producers).is_empty());

        let gql_req = HttpRequest {
            method: HttpMethod::Get,
            uri: "https://api.test/graphql".into(),
            content_type: ContentType::GraphQl,
            body: GraphQlBody {
                query: "query { user(id: {{gql_id}}) { name } }".into(),
                variables: r#"{"token": "{{gql_tok}}"}"#.into(),
                ..Default::default()
            }
            .to_body(),
            ..Default::default()
        };
        assert_eq!(
            unresolved_variables(&gql_req, &variables, &Inherited::default(), &[], &producers),
            vec!["gql_id", "gql_tok"]
        );

        let grpc_req = HttpRequest {
            method: HttpMethod::Grpc,
            uri: "grpc.test:443".into(),
            body: GrpcBody {
                message: r#"{"id": "{{grpc_id}}"}"#.into(),
                ..Default::default()
            }
            .to_body(),
            ..Default::default()
        };
        assert_eq!(
            unresolved_variables(&grpc_req, &variables, &Inherited::default(), &[], &producers),
            vec!["grpc_id"]
        );

        let ws_req = HttpRequest {
            method: HttpMethod::WebSocket,
            uri: "wss://api.test/ws".into(),
            body: r#"{"token":"{{ws_missing}}","id":"{{uuid()}}"}"#.into(),
            ..Default::default()
        };
        assert_eq!(
            unresolved_variables(&ws_req, &variables, &Inherited::default(), &[], &producers),
            vec!["ws_missing"]
        );
    }
}
