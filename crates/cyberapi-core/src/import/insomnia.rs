//! An Insomnia export (format 4) as folders and APIs (F10.3).
//!
//! `request_group`s are folders, nested by `parentId`; `request`s are APIs;
//! the `data` of `environment`s are environment variables. Insomnia writes a
//! variable as `{{ _.name }}`; it comes in as this app's `{{name}}`.
//!
//! B4: a request's and a folder's `authentication` — Basic, Bearer, API
//! key, Digest — come in as this app's (#66); the base environment's data
//! are the variables every environment shares, and each sub-environment is
//! a named environment.

use super::lost::{self, Lost, ScriptPhase};
use super::script;
use super::{ImportBundle, ImportEnvironment, ImportItem, api, content_type_of, guess_content_type, kv};
use crate::auth::{Auth, KeyPlace};
use crate::environments::EnvironmentColor;
use crate::graphql::GraphQlBody;
use crate::model::{ContentType, FolderSettings, HttpRequest, KvParam};
use crate::oauth::{ClientAuth, Grant, OAuth2};
use serde_json::Value;

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// `{{ _.host }}` → `{{host}}`.
fn variables(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find("}}") {
            Some(end) => {
                let name = after[..end].trim();
                let name = name.strip_prefix("_.").unwrap_or(name);
                out.push_str(&format!("{{{{{name}}}}}"));
                rest = &after[end + 2..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

fn pairs(value: Option<&Value>) -> Vec<KvParam> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    kv(
                        text(item, "name"),
                        &variables(text(item, "value")),
                        !item.get("disabled").and_then(Value::as_bool).unwrap_or(false),
                    )
                    .with_description(text(item, "description").trim())
                })
                .collect()
        })
        .unwrap_or_default()
}

fn collect_scripts(resource: &Value, pre: &mut String, post: &mut String, target: &str, lost: &mut Vec<Lost>) {
    script::apply_container_script(
        pre,
        post,
        lost,
        target,
        ScriptPhase::PreRequest,
        text(resource, "preRequestScript"),
    );
    script::apply_container_script(
        pre,
        post,
        lost,
        target,
        ScriptPhase::PostResponse,
        text(resource, "afterResponseScript"),
    );
}

fn collect_item_scripts(resource: &Value, target: &str, built: &mut HttpRequest, lost: &mut Vec<Lost>) {
    script::apply_script(
        built,
        lost,
        target,
        ScriptPhase::PreRequest,
        text(resource, "preRequestScript"),
    );
    script::apply_script(
        built,
        lost,
        target,
        ScriptPhase::PostResponse,
        text(resource, "afterResponseScript"),
    );
}

fn request(resource: &Value, prefix: &str, lost: &mut Vec<Lost>) -> ImportItem {
    let (name, mut built) = api(
        text(resource, "name"),
        text(resource, "method"),
        &variables(text(resource, "url")),
    );
    // F3: initialize description before script conversion so unconverted
    // statements append cleanly below it.
    built.description = text(resource, "description").trim().to_string();
    let target = lost::join_path(prefix, &name);
    collect_item_scripts(resource, &target, &mut built, lost);
    built.query.extend(pairs(resource.get("parameters")));
    built.headers = pairs(resource.get("headers"));
    built.headers.retain(|header| {
        if header.key.eq_ignore_ascii_case("content-type")
            && let Some(known) = content_type_of(&header.value)
        {
            built.content_type = known;
            return false;
        }
        true
    });
    if let Some(body) = resource.get("body") {
        let mime = text(body, "mimeType");
        if let Some(known) = content_type_of(mime) {
            built.content_type = known;
        }
        match built.content_type {
            ContentType::Form | ContentType::Multipart => {
                built.body = serde_json::to_string(&pairs(body.get("params"))).unwrap_or_default();
            }
            // `{"query": …, "variables": {…}}` as text.
            ContentType::GraphQl => {
                built.body = GraphQlBody::read(&variables(text(body, "text"))).to_body();
            }
            _ => {
                let file_name = text(body, "fileName").trim();
                let raw_text = variables(text(body, "text"));
                if !file_name.is_empty() || (built.content_type == ContentType::Binary && raw_text.is_empty()) {
                    built.content_type = ContentType::Binary;
                    built.body = format!("file://{file_name}");
                    if !mime.is_empty()
                        && !mime.eq_ignore_ascii_case(ContentType::Binary.as_str())
                        && !built
                            .headers
                            .iter()
                            .any(|header| header.key.eq_ignore_ascii_case("content-type"))
                    {
                        built.headers.push(kv("Content-Type", mime, true));
                    }
                } else {
                    built.body = raw_text;
                    if mime.is_empty() && !built.body.is_empty() {
                        built.content_type = guess_content_type(&built.body);
                    }
                }
            }
        }
    }
    if let Some(own) = resource
        .get("authentication")
        .and_then(|value| auth(value, &target, lost))
    {
        built.auth = own;
    }
    ImportItem::Api {
        name,
        request: Box::new(built),
    }
}

/// B4: an `authentication` object as this app's; `None` where there is
/// none (`{}`) or a kind this app has no counterpart of (OAuth asked in a
/// browser, AWS…),
/// which then inherits. One switched off signs in with nothing.
fn auth(value: &Value, target: &str, lost: &mut Vec<Lost>) -> Option<Auth> {
    let field = |key: &str| variables(text(value, key));
    if value.get("disabled").and_then(Value::as_bool) == Some(true) {
        return Some(Auth::None);
    }
    let kind = text(value, "type");
    Some(match kind {
        "none" => Auth::None,
        "basic" => Auth::Basic {
            username: field("username"),
            password: field("password"),
        },
        "digest" => Auth::Digest {
            username: field("username"),
            password: field("password"),
        },
        "bearer" => Auth::Bearer { token: field("token") },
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
            let place_str = {
                let a = field("addTokenTo");
                if !a.is_empty() {
                    a
                } else {
                    let b = field("addTo");
                    if !b.is_empty() { b } else { field("placement") }
                }
            };
            let place = if matches!(place_str.trim(), "query" | "queryParam" | "queryParams") {
                KeyPlace::Query
            } else {
                KeyPlace::Header
            };
            let prefix = value
                .get("headerPrefix")
                .or_else(|| value.get("prefix"))
                .and_then(Value::as_str)
                .map(variables)
                .unwrap_or_else(|| "Bearer".into());
            let secret_base64 = value
                .get("isSecretBase64Encoded")
                .or_else(|| value.get("secretBase64"))
                .and_then(Value::as_bool)
                .unwrap_or_else(|| field("isSecretBase64Encoded").eq_ignore_ascii_case("true"));
            let query_param = {
                let q = field("queryParamKey");
                if !q.trim().is_empty() {
                    q
                } else {
                    let q2 = field("queryParam");
                    if q2.trim().is_empty() { "token".into() } else { q2 }
                }
            };
            Auth::from(JwtBearer {
                algorithm,
                secret: field("secret"),
                secret_base64,
                payload,
                header: field("header"),
                place,
                prefix,
                query_param,
            })
        }
        "apikey" => Auth::ApiKey {
            name: field("key"),
            value: field("value"),
            place: if text(value, "addTo") == "queryParams" {
                KeyPlace::Query
            } else {
                KeyPlace::Header
            },
        },
        // C4: the grants asked without a browser.
        "oauth2" => {
            use crate::jwt_bearer::JwtAlgorithm;
            let grant_type = text(value, "grantType");
            let grant = match grant_type {
                "client_credentials" => Grant::ClientCredentials,
                "password" => Grant::Password,
                "authorization_code" => Grant::AuthorizationCode,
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
            let client_auth = match text(value, "clientAuthentication") {
                "private_key_jwt" | "privateKeyJwt" => ClientAuth::PrivateKeyJwt,
                _ if value.get("credentialsInBody").and_then(Value::as_bool) == Some(true) => ClientAuth::Body,
                _ => ClientAuth::Header,
            };
            Auth::from(OAuth2 {
                grant,
                token_url: field("accessTokenUrl"),
                authorization_url: {
                    let url = field("authorizationUrl");
                    if url.is_empty() { field("authUrl") } else { url }
                },
                device_authorization_url: {
                    let url = field("deviceAuthorizationUrl");
                    if url.is_empty() {
                        field("device_authorization_url")
                    } else {
                        url
                    }
                },
                redirect_port: crate::oauth::redirect_port_of(&field("redirectUri")),
                client_id: field("clientId"),
                client_secret: field("clientSecret"),
                client_assertion_alg: JwtAlgorithm::parse(&field("clientAssertionAlg"))
                    .filter(|alg| !alg.is_symmetric())
                    .unwrap_or(JwtAlgorithm::RS256),
                client_private_key: field("clientPrivateKey"),
                client_key_id: field("clientKeyId"),
                username: field("username"),
                password: field("password"),
                scope: field("scope"),
                audience: field("audience"),
                resource: field("resource"),
                client_auth,
            })
        }
        "aws" => Auth::from(crate::aws_sigv4::AwsSigV4 {
            access_key: field("accessKeyId"),
            secret_key: field("secretAccessKey"),
            session_token: field("sessionToken"),
            region: field("region"),
            service: field("service"),
        }),
        _ => {
            lost::push_auth(lost, target, kind);
            return None;
        }
    })
}

/// An environment's data, name and value as text.
fn data(resource: &Value) -> Vec<(String, String)> {
    resource
        .get("data")
        .and_then(Value::as_object)
        .map(|data| {
            data.iter()
                .map(|(key, value)| {
                    let value = match value {
                        Value::String(text) => variables(text),
                        other => other.to_string(),
                    };
                    (key.clone(), value)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn children(resources: &[Value], parent: &str, prefix: &str, lost: &mut Vec<Lost>) -> Vec<ImportItem> {
    resources
        .iter()
        .filter(|resource| text(resource, "parentId") == parent)
        .filter_map(|resource| match text(resource, "_type") {
            "request" => Some(request(resource, prefix, lost)),
            "request_group" => {
                let name = text(resource, "name").to_string();
                let target = lost::join_path(prefix, &name);
                let mut folder_pre = String::new();
                let mut folder_post = String::new();
                collect_scripts(resource, &mut folder_pre, &mut folder_post, &target, lost);
                let folder_auth = resource
                    .get("authentication")
                    .and_then(|value| auth(value, &target, lost))
                    .unwrap_or_default();
                Some(ImportItem::Folder {
                    name,
                    children: children(resources, text(resource, "_id"), &target, lost),
                    settings: FolderSettings {
                        auth: folder_auth,
                        headers: Vec::new(),
                        description: text(resource, "description").trim().to_string(),
                        variables: Vec::new(),
                        pre_request_script: folder_pre,
                        post_response_script: folder_post,
                        ..Default::default()
                    },
                })
            }
            _ => None,
        })
        .collect()
}

pub(super) fn parse(json: &Value) -> ImportBundle {
    let resources: Vec<Value> = json
        .get("resources")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut lost = Vec::new();
    let mut root_pre = String::new();
    let mut root_post = String::new();
    for resource in resources
        .iter()
        .filter(|resource| text(resource, "_type") == "workspace")
    {
        collect_scripts(resource, &mut root_pre, &mut root_post, "", &mut lost);
    }
    // Whatever hangs on a workspace (or on nothing this file has) is on top.
    let ids: Vec<&str> = resources
        .iter()
        .filter(|resource| matches!(text(resource, "_type"), "request" | "request_group"))
        .map(|resource| text(resource, "_id"))
        .collect();
    let mut tops: Vec<&str> = Vec::new();
    for resource in &resources {
        let parent = text(resource, "parentId");
        if matches!(text(resource, "_type"), "request" | "request_group")
            && !ids.contains(&parent)
            && !tops.contains(&parent)
        {
            tops.push(parent);
        }
    }
    let items = tops
        .into_iter()
        .flat_map(|top| children(&resources, top, "", &mut lost))
        .collect();
    // A sub-environment hangs on another environment; the base one on the
    // workspace.
    let environments: Vec<&Value> = resources
        .iter()
        .filter(|resource| text(resource, "_type") == "environment")
        .collect();
    let ids: Vec<&str> = environments.iter().map(|resource| text(resource, "_id")).collect();
    let (subs, bases): (Vec<&Value>, Vec<&Value>) = environments
        .into_iter()
        .partition(|resource| ids.contains(&text(resource, "parentId")));
    let mut bundle = ImportBundle {
        items,
        environment: bases.into_iter().flat_map(data).collect(),
        environments: subs
            .into_iter()
            .map(|resource| ImportEnvironment {
                name: text(resource, "name").trim().to_string(),
                variables: data(resource),
                color: EnvironmentColor::from_external(text(resource, "color")),
                protected: false,
            })
            .filter(|environment| !environment.name.is_empty())
            .collect(),
        pre_request_script: root_pre,
        post_response_script: root_post,
        lost,
        ..Default::default()
    };
    lost::scan_insomnia_tags(&mut bundle);
    bundle
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::HttpMethod;
    use pretty_assertions::assert_eq;

    #[test]
    fn groups_nest_by_parent() {
        let json: Value = serde_json::from_str(
            r#"{"_type": "export", "__export_format": 4, "resources": [
                {"_id": "req_2", "_type": "request", "parentId": "fld_1", "name": "login", "method": "POST",
                 "url": "{{ _.host }}/login", "body": {"mimeType": "application/json", "text": "{\"a\": \"{{ _.user }}\"}"},
                 "parameters": [{"name": "v", "value": "1"}], "headers": [{"name": "X-A", "value": "a", "disabled": true}],
                 "authentication": {"type": "basic", "username": "u", "password": "p"}},
                {"_id": "fld_1", "_type": "request_group", "parentId": "wrk_1", "name": "users"},
                {"_id": "req_1", "_type": "request", "parentId": "wrk_1", "name": "health", "method": "GET", "url": "https://a.test/h"},
                {"_id": "req_3", "_type": "request", "parentId": "wrk_1", "name": "me", "method": "POST", "url": "{{ _.host }}/graphql",
                 "body": {"mimeType": "application/graphql", "text": "{\"query\": \"{ me(id: $id) { id } }\", \"variables\": {\"id\": \"{{ _.user }}\"}}"}},
                {"_id": "env_1", "_type": "environment", "parentId": "wrk_1", "data": {"host": "https://a.test", "port": 8080}},
                {"_id": "wrk_1", "_type": "workspace", "name": "Shop"}
            ]}"#,
        )
        .expect("JSON");
        let bundle = parse(&json);
        assert_eq!(
            bundle.environment,
            [
                ("host".to_string(), "https://a.test".to_string()),
                ("port".to_string(), "8080".to_string())
            ]
        );
        let ImportItem::Folder { name, children, .. } = &bundle.items[0] else {
            panic!("a folder first: {:?}", bundle.items);
        };
        assert_eq!(name, "users");
        let ImportItem::Api { request, .. } = &children[0] else {
            panic!("an API");
        };
        assert_eq!(request.method, HttpMethod::Post);
        assert_eq!(request.uri, "{{host}}/login");
        assert_eq!(request.body, "{\"a\": \"{{user}}\"}");
        assert_eq!(request.content_type, ContentType::Json);
        assert_eq!(request.query, [kv("v", "1", true)]);
        assert_eq!(request.headers, [kv("X-A", "a", false)]);
        assert_eq!(
            request.auth,
            Auth::Basic {
                username: "u".into(),
                password: "p".into()
            }
        );
        assert!(matches!(&bundle.items[1], ImportItem::Api { name, .. } if name == "health"));
        let ImportItem::Api { request, .. } = &bundle.items[2] else {
            panic!("an API");
        };
        assert_eq!(request.content_type, ContentType::GraphQl);
        let graphql = GraphQlBody::read(&request.body);
        assert_eq!(graphql.query, "{ me(id: $id) { id } }");
        assert_eq!(
            graphql.variables, "{\n    \"id\": \"{{user}}\"\n}",
            "its templates as this app writes them"
        );
    }

    /// B4: requests' and folders' auth; the base environment shared, each
    /// sub-environment named.
    #[test]
    fn auth_and_sub_environments() {
        let json: Value = serde_json::from_str(
            r#"{"_type": "export", "__export_format": 4, "resources": [
                {"_id": "wrk_1", "_type": "workspace", "name": "Shop"},
                {"_id": "env_base", "_type": "environment", "parentId": "wrk_1", "name": "Base", "data": {"host": "https://shop.test"}},
                {"_id": "env_dev", "_type": "environment", "parentId": "env_base", "name": "dev", "data": {"host": "http://localhost:8080", "token": "{{ _.secret }}"}},
                {"_id": "fld_1", "_type": "request_group", "parentId": "wrk_1", "name": "admin",
                 "authentication": {"type": "bearer", "token": "{{ _.token }}"}},
                {"_id": "req_1", "_type": "request", "parentId": "fld_1", "name": "stats", "method": "GET",
                 "url": "{{ _.host }}/stats", "authentication": {}},
                {"_id": "req_2", "_type": "request", "parentId": "wrk_1", "name": "key", "method": "GET",
                 "url": "{{ _.host }}/k", "authentication": {"type": "apikey", "key": "X-Key", "value": "v", "addTo": "queryParams"}},
                {"_id": "req_3", "_type": "request", "parentId": "wrk_1", "name": "off", "method": "GET",
                 "url": "{{ _.host }}/off", "authentication": {"type": "basic", "username": "u", "password": "p", "disabled": true}}
            ]}"#,
        )
        .expect("JSON");
        let bundle = parse(&json);
        assert_eq!(
            bundle.environment,
            [("host".to_string(), "https://shop.test".to_string())]
        );
        assert_eq!(
            bundle.environments,
            [ImportEnvironment {
                name: "dev".into(),
                variables: vec![
                    ("host".into(), "http://localhost:8080".into()),
                    ("token".into(), "{{secret}}".into())
                ],
                ..Default::default()
            }]
        );
        let ImportItem::Folder { settings, children, .. } = &bundle.items[0] else {
            panic!("a folder");
        };
        assert_eq!(
            settings.auth,
            Auth::Bearer {
                token: "{{token}}".into()
            }
        );
        let auth = |item: &ImportItem| match item {
            ImportItem::Api { request, .. } => request.auth.clone(),
            ImportItem::Folder { .. } => panic!("an API"),
        };
        assert_eq!(auth(&children[0]), Auth::Inherit, "an empty one inherits");
        assert_eq!(
            auth(&bundle.items[1]),
            Auth::ApiKey {
                name: "X-Key".into(),
                value: "v".into(),
                place: KeyPlace::Query
            }
        );
        assert_eq!(auth(&bundle.items[2]), Auth::None, "switched off");
    }

    #[test]
    fn nunjucks_tags_scripts_auth_and_file_body_are_reported() {
        use super::super::LostKind;
        let doc = r#"{
            "_type": "export",
            "__export_format": 4,
            "resources": [
                {"_id": "wrk_1", "_type": "workspace", "name": "Shop", "preRequestScript": "insomnia.variables.set('x', '1');"},
                {"_id": "fld_1", "_type": "request_group", "parentId": "wrk_1", "name": "Auth", "afterResponseScript": "console.log('folder');"},
                {"_id": "req_1", "_type": "request", "parentId": "fld_1", "name": "Upload", "method": "POST",
                 "url": "https://a.test/{% uuid 'v4' %}",
                 "headers": [{"name": "X-A", "value": "{% now 'iso-8601' %}"}],
                 "body": {"mimeType": "image/png", "fileName": "/tmp/a.bin"},
                 "authentication": {"type": "oauth2", "grantType": "token_exchange"},
                 "preRequestScript": "console.log('req');",
                 "afterResponseScript": "insomnia.test('ok', () => {});"}
            ]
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
        assert_eq!(bundle.pre_request_script, "insomnia.variables.set('x', '1');");
        assert_eq!(folder_settings.post_response_script, "console.log('folder');");
        assert_eq!(upload.pre_request_script, "console.log('req');");
        assert_eq!(upload.post_response_script, "insomnia.test('ok', () => {});");
        assert_eq!(upload.content_type, ContentType::Binary);
        assert_eq!(upload.body, "file:///tmp/a.bin");
        assert!(
            upload
                .headers
                .iter()
                .any(|h| h.key == "Content-Type" && h.value == "image/png")
        );
        assert_eq!(
            bundle.lost,
            vec![
                Lost {
                    target: "Auth / Upload".into(),
                    kind: LostKind::Auth {
                        kind: "oauth2 (token_exchange)".into(),
                    },
                },
                Lost {
                    target: "Auth / Upload".into(),
                    kind: LostKind::Template {
                        expr: "{% uuid 'v4' %}".into(),
                    },
                },
                Lost {
                    target: "Auth / Upload".into(),
                    kind: LostKind::Template {
                        expr: "{% now 'iso-8601' %}".into(),
                    },
                },
            ]
        );
    }

    #[test]
    fn after_response_script_converts_and_keeps_unconverted_in_script_field() {
        let doc = r#"{
            "_type": "export",
            "__export_format": 4,
            "resources": [
                {"_id": "wrk_1", "_type": "workspace", "name": "Shop"},
                {"_id": "req_1", "_type": "request", "parentId": "wrk_1", "name": "Login", "method": "POST",
                 "url": "https://a.test/login", "description": "Sign in.",
                 "afterResponseScript": "const json = insomnia.response.json();\ninsomnia.response.to.have.status(200);\ninsomnia.environment.set('token', json.token);\nconsole.log('logged in');"}
            ]
        }"#;
        let bundle = super::super::parse(doc).expect("parsed");
        let ImportItem::Api { request: login, .. } = &bundle.items[0] else {
            panic!("api");
        };
        assert_eq!(login.assertions.len(), 1);
        assert_eq!(login.assertions[0].expected, "200");
        assert_eq!(login.extractions.len(), 1);
        assert_eq!(login.extractions[0].name, "token");
        assert_eq!(login.extractions[0].target, "$.token");
        assert_eq!(login.description, "Sign in.");
        assert_eq!(login.post_response_script, "console.log('logged in');");
        assert!(bundle.lost.is_empty());
    }

    #[test]
    fn jwt_and_implicit_oauth_import() {
        use crate::jwt_bearer::{JwtAlgorithm, JwtBearer};
        let doc = r#"{
            "_type": "export",
            "__export_format": 4,
            "resources": [
                {"_id": "wrk_1", "_type": "workspace", "name": "Shop"},
                {"_id": "req_jwt", "_type": "request", "parentId": "wrk_1", "name": "JwtApi", "method": "GET",
                 "url": "https://a.test/jwt",
                 "authentication": {"type": "jwt", "algorithm": "HS384", "secret": "{{ _.jwtKey }}", "secretBase64": true,
                    "payload": "{\"sub\":\"u1\"}", "header": "{\"kid\":\"1\"}", "addTokenTo": "query", "queryParamKey": "auth", "headerPrefix": ""}},
                {"_id": "req_imp", "_type": "request", "parentId": "wrk_1", "name": "ImpApi", "method": "GET",
                 "url": "https://a.test/imp",
                 "authentication": {"type": "oauth2", "grantType": "implicit", "authorizationUrl": "https://id.test/auth", "clientId": "spa", "scope": "read"}}
            ]
        }"#;
        let bundle = super::super::parse(doc).expect("parsed");
        assert!(bundle.lost.is_empty(), "{:?}", bundle.lost);
        let ImportItem::Api { request: jwt_req, .. } = &bundle.items[0] else {
            panic!("jwt api");
        };
        assert_eq!(
            jwt_req.auth,
            Auth::from(JwtBearer {
                algorithm: JwtAlgorithm::HS384,
                secret: "{{jwtKey}}".into(),
                secret_base64: true,
                payload: r#"{"sub":"u1"}"#.into(),
                header: r#"{"kid":"1"}"#.into(),
                place: KeyPlace::Query,
                prefix: String::new(),
                query_param: "auth".into(),
            })
        );
        let ImportItem::Api { request: imp_req, .. } = &bundle.items[1] else {
            panic!("imp api");
        };
        assert_eq!(
            imp_req.auth,
            Auth::from(OAuth2 {
                grant: Grant::Implicit,
                authorization_url: "https://id.test/auth".into(),
                client_id: "spa".into(),
                scope: "read".into(),
                ..Default::default()
            })
        );
    }

    #[test]
    fn sub_environment_color_maps_into_palette() {
        let doc = r##"{
            "_type": "export",
            "__export_format": 4,
            "resources": [
                {"_id": "wrk_1", "_type": "workspace", "name": "Shop"},
                {"_id": "env_base", "_type": "environment", "parentId": "wrk_1", "name": "Base", "data": {}},
                {"_id": "env_stg", "_type": "environment", "parentId": "env_base", "name": "Staging", "color": "#3b82f6", "data": {"host": "https://stg.test"}},
                {"_id": "env_prod", "_type": "environment", "parentId": "env_base", "name": "Prod", "color": "#ef4444", "data": {"host": "https://api.test"}}
            ]
        }"##;
        let bundle = super::super::parse(doc).expect("parsed");
        assert_eq!(bundle.environments.len(), 2);
        assert_eq!(bundle.environments[0].name, "Staging");
        assert_eq!(bundle.environments[0].color, Some(EnvironmentColor::Blue));
        assert_eq!(bundle.environments[1].name, "Prod");
        assert_eq!(bundle.environments[1].color, Some(EnvironmentColor::Red));
    }
}
