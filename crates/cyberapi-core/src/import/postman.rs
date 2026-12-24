//! A Postman collection (v2.0 / v2.1) as folders and APIs (F10.3).
//!
//! An item with a `request` is an API, one without is a folder; the
//! collection's `variable`s become environment variables. Unlike before,
//! headers, Basic auth and form bodies come along too (#28). Postman's
//! `{{name}}` is this app's prefix syntax already.
//!
//! B4: a request's, a folder's and the collection's `auth` — Basic,
//! Bearer, API key, Digest, none — come in as this app's (#66); a kind it
//! has no counterpart of (OAuth, AWS, Hawk…) inherits. A Postman
//! environment file is a named environment.

use super::lost::{self, Lost, ScriptPhase};
use super::script;
use super::{ImportBundle, ImportEnvironment, ImportItem, api, content_type_of, guess_content_type, kv};
use crate::auth::{Auth, KeyPlace};
use crate::graphql::GraphQlBody;
use crate::model::{ContentType, Example, FolderSettings, HttpRequest, KvParam};
use crate::oauth::{ClientAuth, Grant, OAuth2};
use serde_json::Value;

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// `[{key, value, disabled}]`.
fn pairs(value: Option<&Value>, key: &str) -> Vec<KvParam> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    kv(
                        text(item, key),
                        text(item, "value"),
                        !item.get("disabled").and_then(Value::as_bool).unwrap_or(false),
                    )
                    .with_description(description(item.get("description")))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A value as text: a variable's may be a number or a flag.
fn as_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn collect_events(value: &Value, pre: &mut String, post: &mut String, target: &str, lost: &mut Vec<Lost>) {
    for (phase, source) in event_sources(value) {
        script::apply_container_script(pre, post, lost, target, phase, &source);
    }
}

fn collect_item_events(value: &Value, target: &str, built: &mut HttpRequest, lost: &mut Vec<Lost>) {
    for (phase, source) in event_sources(value) {
        script::apply_script(built, lost, target, phase, &source);
    }
}

fn event_sources(value: &Value) -> Vec<(ScriptPhase, String)> {
    let Some(events) = value.get("event").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for event in events {
        if event.get("disabled").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let phase = match text(event, "listen") {
            "prerequest" => ScriptPhase::PreRequest,
            "test" => ScriptPhase::Test,
            _ => ScriptPhase::Other,
        };
        let Some(script_obj) = event.get("script") else {
            continue;
        };
        let source = match script_obj.get("exec") {
            Some(Value::Array(lines)) => lines.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n"),
            Some(Value::String(text)) => text.clone(),
            _ => String::new(),
        };
        out.push((phase, source));
    }
    out
}

/// B4: an `auth` object as this app's; `None` for a kind it has no
/// counterpart of, which then inherits. v2.1 lists the fields
/// (`[{key, value}]`), v2.0 names them (`{username: …}`).
fn auth(value: &Value, target: &str, lost: &mut Vec<Lost>) -> Option<Auth> {
    let kind = text(value, "type");
    let fields = value.get(kind);
    let opt_field = |key: &str| match fields {
        Some(Value::Array(items)) => items
            .iter()
            .find(|item| text(item, "key") == key)
            .map(|item| as_text(item.get("value"))),
        Some(object) => object.get(key).map(|val| as_text(Some(val))),
        None => None,
    };
    let field = |key: &str| opt_field(key).unwrap_or_default();
    // C4: an extra parameter of the token request, as newer Postman keeps
    // its audience and resource; else one of the fields.
    let token_param = |name: &str| {
        let params = match fields {
            Some(Value::Array(items)) => items
                .iter()
                .find(|item| text(item, "key") == "tokenRequestParams")
                .and_then(|item| item.get("value")),
            Some(object) => object.get("tokenRequestParams"),
            None => None,
        };
        params
            .and_then(Value::as_array)
            .and_then(|params| {
                params
                    .iter()
                    .find(|param| text(param, "key") == name && param.get("enabled") != Some(&Value::Bool(false)))
            })
            .map(|param| as_text(param.get("value")))
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| field(name))
    };
    Some(match kind {
        "inherit" => Auth::Inherit,
        "noauth" => Auth::None,
        "basic" => Auth::Basic {
            username: field("username"),
            password: field("password"),
        },
        "digest" => Auth::Digest {
            username: field("username"),
            password: field("password"),
        },
        "bearer" => Auth::Bearer { token: field("token") },
        "apikey" => Auth::ApiKey {
            name: field("key"),
            value: field("value"),
            place: if field("in") == "query" {
                KeyPlace::Query
            } else {
                KeyPlace::Header
            },
        },
        // C4: the grants asked without a browser, and the authorization
        // code with PKCE (the desktop opens the browser).
        "oauth2" => {
            use crate::jwt_bearer::JwtAlgorithm;
            let grant_type = field("grant_type");
            let grant = match grant_type.as_str() {
                "client_credentials" => Grant::ClientCredentials,
                "password_credentials" => Grant::Password,
                "authorization_code" | "authorization_code_with_pkce" => Grant::AuthorizationCode,
                "implicit" => Grant::Implicit,
                "device_code" | "urn:ietf:params:oauth:grant-type:device_code" => Grant::DeviceCode,
                _ => {
                    let kind = if grant_type.trim().is_empty() {
                        "oauth2".to_string()
                    } else {
                        format!("oauth2 ({})", grant_type.trim())
                    };
                    lost::push_auth(lost, target, &kind);
                    return None;
                }
            };
            let device_authorization_url = {
                let url = field("deviceAuthorizationUrl");
                if url.is_empty() {
                    field("device_authorization_url")
                } else {
                    url
                }
            };
            let client_assertion_alg = JwtAlgorithm::parse(&field("clientAssertionAlg"))
                .filter(|alg| !alg.is_symmetric())
                .unwrap_or(JwtAlgorithm::RS256);
            Auth::from(OAuth2 {
                grant,
                token_url: field("accessTokenUrl"),
                authorization_url: field("authUrl"),
                device_authorization_url,
                redirect_port: ["redirect_uri", "redirectUri", "callback"]
                    .into_iter()
                    .map(field)
                    .find_map(|uri| {
                        let port = crate::oauth::redirect_port_of(&uri);
                        (port != 0).then_some(port)
                    })
                    .unwrap_or(0),
                client_id: field("clientId"),
                client_secret: field("clientSecret"),
                client_assertion_alg,
                client_private_key: field("clientPrivateKey"),
                client_key_id: field("clientKeyId"),
                username: field("username"),
                password: field("password"),
                scope: field("scope"),
                audience: token_param("audience"),
                resource: token_param("resource"),
                client_auth: match field("client_authentication").as_str() {
                    "body" => ClientAuth::Body,
                    "private_key_jwt" | "privateKeyJwt" => ClientAuth::PrivateKeyJwt,
                    _ => ClientAuth::Header,
                },
            })
        }
        "awsv4" => Auth::from(crate::aws_sigv4::AwsSigV4 {
            access_key: field("accessKey"),
            secret_key: field("secretKey"),
            session_token: field("sessionToken"),
            region: field("region"),
            service: field("service"),
        }),
        "jwt" => {
            use crate::jwt_bearer::{JwtAlgorithm, JwtBearer};
            let raw_alg = field("algorithm");
            let algorithm = if raw_alg.trim().is_empty() {
                JwtAlgorithm::HS256
            } else if let Some(alg) = JwtAlgorithm::parse(&raw_alg) {
                alg
            } else {
                lost::push_auth(lost, target, &format!("jwt ({})", raw_alg.trim()));
                return None;
            };
            let payload = {
                let p = field("payload");
                if p.trim().is_empty() { "{}".into() } else { p }
            };
            let header = opt_field("header")
                .filter(|h| !h.is_empty())
                .or_else(|| opt_field("headers"))
                .unwrap_or_default();
            let place = if matches!(field("addTokenTo").trim(), "query" | "queryParam" | "query_param") {
                KeyPlace::Query
            } else {
                KeyPlace::Header
            };
            let prefix = opt_field("headerPrefix").unwrap_or_else(|| "Bearer".into());
            let query_param = {
                let q = field("queryParamKey");
                if q.trim().is_empty() { "token".into() } else { q }
            };
            Auth::from(JwtBearer {
                algorithm,
                secret: field("secret"),
                secret_base64: field("isSecretBase64Encoded").eq_ignore_ascii_case("true"),
                payload,
                header,
                place,
                prefix,
                query_param,
            })
        }
        _ => {
            lost::push_auth(lost, target, kind);
            return None;
        }
    })
}

fn item(value: &Value, prefix: &str, lost: &mut Vec<Lost>) -> Option<ImportItem> {
    let name = text(value, "name");
    let Some(request) = value.get("request") else {
        let target = lost::join_path(prefix, name);
        let mut folder_pre = String::new();
        let mut folder_post = String::new();
        collect_events(value, &mut folder_pre, &mut folder_post, &target, lost);
        let folder_auth = value
            .get("auth")
            .and_then(|value| auth(value, &target, lost))
            .unwrap_or_default();
        let children = value
            .get("item")
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(|child| item(child, &target, lost)).collect())
            .unwrap_or_default();
        return Some(ImportItem::Folder {
            name: name.to_string(),
            children,
            settings: FolderSettings {
                auth: folder_auth,
                headers: Vec::new(),
                description: description(value.get("description")),
                // D5.
                variables: pairs(value.get("variable"), "key"),
                pre_request_script: folder_pre,
                post_response_script: folder_post,
                ..Default::default()
            },
        });
    };
    // A request may be just its URL.
    if let Some(url) = request.as_str() {
        let (name, mut request) = api(name, "GET", url);
        let target = lost::join_path(prefix, &name);
        collect_item_events(value, &target, &mut request, lost);
        return Some(ImportItem::Api {
            name,
            request: Box::new(request),
        });
    }
    let url = match request.get("url") {
        Some(Value::String(url)) => url.clone(),
        Some(url) => text(url, "raw").to_string(),
        None => String::new(),
    };
    let (name, mut built) = api(name, text(request, "method"), &url);
    built.description = description(request.get("description"));
    let target = lost::join_path(prefix, &name);
    collect_item_events(value, &target, &mut built, lost);
    // The query list, where the URL object has one, says which are off.
    let listed = pairs(request.get("url").and_then(|url| url.get("query")), "key");
    if !listed.is_empty() {
        built.query = listed;
    }
    built.headers = pairs(request.get("header"), "key");
    if let Some(at) = built
        .headers
        .iter()
        .position(|header| header.key.eq_ignore_ascii_case("content-type") && content_type_of(&header.value).is_some())
    {
        let header = built.headers.remove(at);
        built.content_type = content_type_of(&header.value).unwrap_or_default();
    }
    if let Some(body) = request.get("body") {
        match text(body, "mode") {
            "raw" => {
                built.body = text(body, "raw").to_string();
                let language = body
                    .get("options")
                    .and_then(|options| options.get("raw"))
                    .map(|raw| text(raw, "language"))
                    .unwrap_or_default();
                built.content_type = match language {
                    "json" => ContentType::Json,
                    "xml" => ContentType::Xml,
                    "text" => ContentType::Plain,
                    _ => guess_content_type(&built.body),
                };
            }
            // Its own mode: the query and the variables as text.
            "graphql" => {
                let graphql = body.get("graphql").unwrap_or(&Value::Null);
                built.content_type = ContentType::GraphQl;
                built.body = GraphQlBody {
                    query: text(graphql, "query").to_string(),
                    variables: text(graphql, "variables").to_string(),
                    operation_name: String::new(),
                }
                .to_body();
            }
            "urlencoded" => {
                built.content_type = ContentType::Form;
                built.body = serde_json::to_string(&pairs(body.get("urlencoded"), "key")).unwrap_or_default();
            }
            "formdata" => {
                built.content_type = ContentType::Multipart;
                let fields: Vec<KvParam> = body
                    .get("formdata")
                    .and_then(Value::as_array)
                    .map(|fields| {
                        fields
                            .iter()
                            .map(|field| {
                                let value = if text(field, "type") == "file" {
                                    format!("file://{}", text(field, "src"))
                                } else {
                                    text(field, "value").to_string()
                                };
                                kv(
                                    text(field, "key"),
                                    &value,
                                    !field.get("disabled").and_then(Value::as_bool).unwrap_or(false),
                                )
                                .with_description(description(field.get("description")))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                built.body = serde_json::to_string(&fields).unwrap_or_default();
            }
            "file" => {
                built.content_type = ContentType::Binary;
                let src = body
                    .get("file")
                    .map(|file| text(file, "src").trim())
                    .unwrap_or_default();
                built.body = format!("file://{src}");
            }
            "" | "none" => {}
            other => lost::push_body(lost, &target, other),
        }
    }
    if let Some(own) = request.get("auth").and_then(|value| auth(value, &target, lost)) {
        built.auth = own;
    }
    // D5 & F12: the item's own variables, and any URL path variables (`url.variable`).
    let mut variables = pairs(request.get("url").and_then(|url| url.get("variable")), "key");
    for own in pairs(value.get("variable"), "key") {
        if let Some(existing) = variables.iter_mut().find(|v| v.key.trim() == own.key.trim()) {
            *existing = own;
        } else {
            variables.push(own);
        }
    }
    built.variables = variables;
    // F3: saved responses as examples.
    built.examples = value
        .get("response")
        .and_then(Value::as_array)
        .map(|responses| responses.iter().filter_map(example).collect())
        .unwrap_or_default();
    Some(ImportItem::Api {
        name,
        request: Box::new(built),
    })
}

/// F3: a description: text, or `{content}`.
fn description(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.trim().to_string(),
        Some(object @ Value::Object(_)) => text(object, "content").trim().to_string(),
        _ => String::new(),
    }
}

/// F3: a saved response as an example; one with no status code is none.
fn example(response: &Value) -> Option<Example> {
    let status = response.get("code").and_then(Value::as_u64)?;
    Some(Example {
        name: text(response, "name").trim().to_string(),
        status: u16::try_from(status).ok()?,
        headers: response
            .get("header")
            .and_then(Value::as_array)
            .map(|headers| {
                headers
                    .iter()
                    .map(|header| (text(header, "key").to_string(), text(header, "value").to_string()))
                    .collect()
            })
            .unwrap_or_default(),
        body: text(response, "body").to_string(),
    })
}

pub(super) fn parse(json: &Value) -> ImportBundle {
    let mut lost = Vec::new();
    let mut root_pre = String::new();
    let mut root_post = String::new();
    collect_events(json, &mut root_pre, &mut root_post, "", &mut lost);
    let root_auth = json
        .get("auth")
        .and_then(|value| auth(value, "", &mut lost))
        .unwrap_or_default();
    let items = json
        .get("item")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(|child| item(child, "", &mut lost)).collect())
        .unwrap_or_default();
    ImportBundle {
        items,
        environment: json
            .get("variable")
            .and_then(Value::as_array)
            .map(|variables| {
                variables
                    .iter()
                    .map(|variable| (text(variable, "key").to_string(), text(variable, "value").to_string()))
                    .collect()
            })
            .unwrap_or_default(),
        auth: root_auth,
        pre_request_script: root_pre,
        post_response_script: root_post,
        lost,
        ..Default::default()
    }
}

/// B4: a Postman environment file as a named environment: its enabled
/// values.
pub(super) fn parse_environment(json: &Value) -> ImportBundle {
    let name = text(json, "name").trim();
    let variables = json
        .get("values")
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter(|value| value.get("enabled").and_then(Value::as_bool).unwrap_or(true))
                .map(|value| (text(value, "key").to_string(), as_text(value.get("value"))))
                .filter(|(key, _)| !key.trim().is_empty())
                .collect()
        })
        .unwrap_or_default();
    ImportBundle {
        environments: vec![ImportEnvironment {
            name: if name.is_empty() {
                "Postman".into()
            } else {
                name.to_string()
            },
            variables,
            ..Default::default()
        }],
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{HttpMethod, HttpRequest};
    use pretty_assertions::assert_eq;

    #[test]
    fn folders_requests_and_variables() {
        let json: Value = serde_json::from_str(
            r#"{
            "info": {"name": "Shop", "schema": "https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},
            "item": [
                {"name": "users", "item": [
                    {"name": "login", "request": {
                        "method": "POST",
                        "header": [{"key": "Content-Type", "value": "application/json"}, {"key": "X-Off", "value": "1", "disabled": true}],
                        "url": {"raw": "{{host}}/login?debug=1", "query": [{"key": "debug", "value": "1", "disabled": true}]},
                        "body": {"mode": "raw", "raw": "{\"a\":1}", "options": {"raw": {"language": "json"}}},
                        "auth": {"type": "basic", "basic": [{"key": "password", "value": "p"}, {"key": "username", "value": "u"}]}
                    }}
                ]},
                {"name": "form", "request": {"method": "PUT", "url": "https://a.test/f",
                    "body": {"mode": "urlencoded", "urlencoded": [{"key": "k", "value": "v"}]}}},
                {"name": "me", "request": {"method": "POST", "url": "{{host}}/graphql",
                    "body": {"mode": "graphql", "graphql": {"query": "query { me { id } }", "variables": "{\"a\": 1}"}}}},
                {"name": "bare", "request": "https://a.test/bare"}
            ],
            "variable": [{"key": "host", "value": "https://shop.test"}]
        }"#,
        )
        .expect("JSON");
        let bundle = parse(&json);
        assert_eq!(
            bundle.environment,
            [("host".to_string(), "https://shop.test".to_string())]
        );
        let ImportItem::Folder { name, children, .. } = &bundle.items[0] else {
            panic!("a folder");
        };
        assert_eq!(name, "users");
        assert_eq!(
            children[0],
            ImportItem::Api {
                name: "login".into(),
                request: Box::new(HttpRequest {
                    method: HttpMethod::Post,
                    uri: "{{host}}/login".into(),
                    content_type: ContentType::Json,
                    body: "{\"a\":1}".into(),
                    query: vec![kv("debug", "1", false)],
                    headers: vec![kv("X-Off", "1", false)],
                    auth: Auth::Basic {
                        username: "u".into(),
                        password: "p".into()
                    },
                    ..Default::default()
                }),
            }
        );
        let ImportItem::Api { request, .. } = &bundle.items[1] else {
            panic!("an API");
        };
        assert_eq!(request.content_type, ContentType::Form);
        assert_eq!(request.body, r#"[{"key":"k","value":"v","enabled":true}]"#);
        let ImportItem::Api { request, .. } = &bundle.items[2] else {
            panic!("an API");
        };
        assert_eq!(request.content_type, ContentType::GraphQl);
        let graphql = GraphQlBody::read(&request.body);
        assert_eq!(
            (graphql.query.as_str(), graphql.variables.as_str()),
            ("query { me { id } }", "{\"a\": 1}")
        );
        let ImportItem::Api { request, .. } = &bundle.items[3] else {
            panic!("an API");
        };
        assert_eq!(
            (request.method, request.uri.as_str()),
            (HttpMethod::Get, "https://a.test/bare")
        );
    }

    /// B4: the collection's, a folder's and a request's auth, in v2.1's
    /// list and v2.0's named form; a kind with no counterpart inherits.
    #[test]
    fn auth_comes_in_at_every_level() {
        let json: Value = serde_json::from_str(
            r#"{"info": {"name": "Shop"},
                "auth": {"type": "bearer", "bearer": [{"key": "token", "value": "{{token}}", "type": "string"}]},
                "item": [
                    {"name": "admin", "auth": {"type": "apikey", "apikey": [
                        {"key": "key", "value": "X-Key"}, {"key": "value", "value": "k"}, {"key": "in", "value": "query"}]},
                     "item": [{"name": "stats", "request": {"method": "GET", "url": "{{host}}/stats",
                        "auth": {"type": "noauth"}}}]},
                    {"name": "legacy", "request": {"method": "GET", "url": "{{host}}/old",
                        "auth": {"type": "digest", "digest": {"username": "u", "password": "p"}}}},
                    {"name": "oauth", "request": {"method": "GET", "url": "{{host}}/o",
                        "auth": {"type": "oauth2", "oauth2": []}}}
                ]}"#,
        )
        .expect("JSON");
        let bundle = parse(&json);
        assert_eq!(
            bundle.auth,
            Auth::Bearer {
                token: "{{token}}".into()
            }
        );
        let ImportItem::Folder { settings, children, .. } = &bundle.items[0] else {
            panic!("a folder");
        };
        assert_eq!(
            settings.auth,
            Auth::ApiKey {
                name: "X-Key".into(),
                value: "k".into(),
                place: KeyPlace::Query
            }
        );
        let request_auth = |item: &ImportItem| match item {
            ImportItem::Api { request, .. } => request.auth.clone(),
            ImportItem::Folder { .. } => panic!("an API"),
        };
        assert_eq!(request_auth(&children[0]), Auth::None);
        assert_eq!(
            request_auth(&bundle.items[1]),
            Auth::Digest {
                username: "u".into(),
                password: "p".into()
            }
        );
        assert_eq!(
            request_auth(&bundle.items[2]),
            Auth::Inherit,
            "OAuth has no counterpart yet"
        );
    }

    /// B4: a Postman environment file is a named environment of its
    /// enabled values.
    #[test]
    fn an_environment_file_is_a_named_environment() {
        let text = r#"{"id": "e1", "name": "staging", "_postman_variable_scope": "environment",
            "values": [{"key": "host", "value": "https://staging.test", "enabled": true},
                       {"key": "port", "value": 8443, "enabled": true},
                       {"key": "old", "value": "x", "enabled": false}]}"#;
        assert_eq!(
            super::super::detect(text).map(|(format, _)| format),
            Ok(super::super::Format::PostmanEnvironment)
        );
        let bundle = super::super::parse(text).expect("a bundle");
        assert_eq!(
            bundle.environments,
            [ImportEnvironment {
                name: "staging".into(),
                variables: vec![
                    ("host".into(), "https://staging.test".into()),
                    ("port".into(), "8443".into())
                ],
                ..Default::default()
            }]
        );
        assert!(bundle.items.is_empty() && bundle.name.is_none());
    }

    #[test]
    fn scripts_unsupported_auth_and_file_body_are_reported() {
        use super::super::LostKind;
        let doc = r#"{
            "info": {"name": "Shop"},
            "event": [
                {"listen": "prerequest", "script": {"exec": ["console.log('root')"]}},
                {"listen": "test", "script": {"exec": ["", "   "]}, "disabled": false},
                {"listen": "test", "disabled": true, "script": {"exec": ["disabled()"]}}
            ],
            "item": [{
                "name": "Auth",
                "event": [{"listen": "prerequest", "script": {"exec": ["folderPre()"]}}],
                "item": [{
                    "name": "Upload",
                    "event": [{"listen": "test", "script": {"exec": ["pm.test('ok', () => {});"]}}],
                    "request": {
                        "method": "POST",
                        "url": "{{host}}/upload/{{$customUnknown}}?email={{$randomEmail}}",
                        "auth": {"type": "hawk"},
                        "body": {"mode": "file", "file": {"src": "/tmp/a.bin"}}
                    }
                }, {
                    "name": "WeirdBody",
                    "request": {
                        "method": "POST",
                        "url": "{{host}}/weird",
                        "body": {"mode": "custom"}
                    }
                }]
            }]
        }"#;
        let bundle = super::super::parse(doc).expect("parsed");
        let ImportItem::Folder {
            settings: folder_settings,
            children,
            ..
        } = &bundle.items[0]
        else {
            panic!("folder");
        };
        let ImportItem::Api { request: upload, .. } = &children[0] else {
            panic!("upload");
        };
        assert_eq!(bundle.pre_request_script, "console.log('root')");
        assert_eq!(folder_settings.pre_request_script, "folderPre()");
        assert_eq!(upload.content_type, ContentType::Binary);
        assert_eq!(upload.body, "file:///tmp/a.bin");
        assert_eq!(upload.post_response_script, "pm.test('ok', () => {});");
        assert_eq!(
            bundle.lost,
            vec![
                Lost {
                    target: "Auth / Upload".into(),
                    kind: LostKind::Auth { kind: "hawk".into() },
                },
                Lost {
                    target: "Auth / WeirdBody".into(),
                    kind: LostKind::Body { kind: "custom".into() },
                },
                Lost {
                    target: "Auth / Upload".into(),
                    kind: LostKind::Template {
                        expr: "{{$customUnknown}}".into(),
                    },
                },
            ]
        );
    }

    #[test]
    fn item_scripts_convert_to_assertions_and_extractions_with_fallback() {
        use super::super::{LostKind, ScriptPhase};
        let doc = r#"{
            "info": {"name": "Shop"},
            "item": [{
                "name": "Login",
                "event": [{
                    "listen": "test",
                    "script": {
                        "exec": [
                            "const json = pm.response.json();",
                            "pm.test('ok', () => {",
                            "  pm.response.to.have.status(200);",
                            "  pm.expect(pm.response.responseTime).to.be.below(400);",
                            "});",
                            "pm.environment.set('token', json.token);"
                        ]
                    }
                }],
                "request": {
                    "method": "POST",
                    "url": "https://a.test/login",
                    "description": "Sign in."
                }
            }, {
                "name": "Mixed",
                "event": [{
                    "listen": "test",
                    "script": {
                        "exec": [
                            "pm.response.to.have.status(201);",
                            "pm.sendRequest('https://b.test', () => {});",
                            "customAudit();"
                        ]
                    }
                }],
                "request": {
                    "method": "POST",
                    "url": "https://a.test/items",
                    "description": "Create item."
                }
            }]
        }"#;
        let bundle = super::super::parse(doc).expect("parsed");
        let ImportItem::Api { request: login, .. } = &bundle.items[0] else {
            panic!("login");
        };
        assert_eq!(login.assertions.len(), 2);
        assert_eq!(login.extractions.len(), 1);
        assert_eq!(login.extractions[0].name, "token");
        assert_eq!(login.description, "Sign in.");
        assert!(login.post_response_script.is_empty());

        let ImportItem::Api { request: mixed, .. } = &bundle.items[1] else {
            panic!("mixed");
        };
        assert_eq!(mixed.assertions.len(), 1);
        assert_eq!(mixed.description, "Create item.");
        assert!(mixed.post_response_script.contains("customAudit();"));
        assert!(mixed.post_response_script.contains("pm.sendRequest"));
        assert_eq!(
            bundle.lost,
            vec![Lost {
                target: "Mixed".into(),
                kind: LostKind::Script {
                    phase: ScriptPhase::Test,
                    source: "pm.sendRequest('https://b.test', () => {});".into(),
                },
            }]
        );
    }
}
