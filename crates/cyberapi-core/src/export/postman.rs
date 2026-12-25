//! B2: a Postman collection (v2.1). Folders keep their hierarchy and their
//! auth; a request its query and headers (those switched off too), its
//! body in Postman's mode for it, and its auth. The collection signs in as
//! the project does, or as the exported folder does; the variables every
//! environment shares are its variables. This app's `{{NAME}}` is
//! Postman's syntax already.

use super::{Item, exported_auth, items};
use crate::ItemId;
use crate::auth::{Auth, KeyPlace};
use crate::graphql::GraphQlBody;
use crate::model::{ContentType, HttpMethod, HttpRequest, KvParam};
use crate::oauth::{ClientAuth, Grant};
use crate::send::form_fields;
use crate::tree::TreeData;
use serde_json::{Map, Value, json};

const SCHEMA: &str = "https://schema.getpostman.com/json/collection/v2.1.0/collection.json";

/// The collection of `folder`, or of the whole project, named `name`, with
/// `variables` as its own.
pub fn postman(data: &TreeData, folder: Option<&ItemId>, name: &str, variables: &[(String, String)]) -> String {
    let mut collection = Map::new();
    collection.insert("info".into(), json!({"name": name, "schema": SCHEMA}));
    collection.insert(
        "item".into(),
        Value::Array(items(data, folder).iter().map(item).collect()),
    );
    if let Some(auth) = auth(&exported_auth(data, folder)) {
        collection.insert("auth".into(), auth);
    }
    if !variables.is_empty() {
        collection.insert(
            "variable".into(),
            variables
                .iter()
                .map(|(key, value)| json!({"key": key, "value": value, "type": "string"}))
                .collect(),
        );
    }
    let (root_pre, root_post) = match folder {
        None => (
            data.settings.pre_request_script.clone(),
            data.settings.post_response_script.clone(),
        ),
        Some(id) => {
            let inherited = crate::inherit::inherited(data, id);
            let mut pre: Vec<String> = inherited.pre_scripts.into_iter().map(|layer| layer.source).collect();
            let mut post: Vec<String> = inherited.post_scripts.into_iter().map(|layer| layer.source).collect();
            if let Some(found) = data.folders.iter().find(|f| &f.id == id) {
                if !found.settings.pre_request_script.trim().is_empty() {
                    pre.push(found.settings.pre_request_script.clone());
                }
                if !found.settings.post_response_script.trim().is_empty() {
                    post.push(found.settings.post_response_script.clone());
                }
            }
            (pre.join("\n\n"), post.join("\n\n"))
        }
    };
    let root_events = events(&root_pre, &root_post);
    if !root_events.is_empty() {
        collection.insert("event".into(), Value::Array(root_events));
    }
    crate::format::json(&Value::Object(collection))
}

fn events(pre: &str, post: &str) -> Vec<Value> {
    let mut out = Vec::new();
    for (listen, source) in [("prerequest", pre), ("test", post)] {
        if !source.trim().is_empty() {
            let lines: Vec<Value> = source.lines().map(|line| json!(line)).collect();
            out.push(json!({
                "listen": listen,
                "script": {
                    "type": "text/javascript",
                    "exec": lines,
                },
            }));
        }
    }
    out
}

/// Postman's `auth`; nothing for inheriting, Postman's default.
fn auth(auth: &Auth) -> Option<Value> {
    let fields = |kind: &str, fields: &[(&str, &str)]| {
        let listed: Vec<Value> = fields
            .iter()
            .map(|(key, value)| json!({"key": key, "value": value, "type": "string"}))
            .collect();
        json!({"type": kind, kind: listed})
    };
    Some(match auth {
        Auth::Inherit => return None,
        Auth::None => json!({"type": "noauth"}),
        Auth::Basic { username, password } => fields("basic", &[("username", username), ("password", password)]),
        Auth::Digest { username, password } => fields("digest", &[("username", username), ("password", password)]),
        Auth::Bearer { token } => fields("bearer", &[("token", token)]),
        Auth::JwtBearer(jwt) => {
            let listed = vec![
                json!({"key": "algorithm", "value": jwt.algorithm.as_str(), "type": "string"}),
                json!({"key": "secret", "value": jwt.secret, "type": "string"}),
                json!({"key": "isSecretBase64Encoded", "value": jwt.secret_base64, "type": "boolean"}),
                json!({"key": "payload", "value": jwt.payload, "type": "string"}),
                json!({"key": "header", "value": jwt.header, "type": "string"}),
                json!({"key": "addTokenTo", "value": match jwt.place {
                    KeyPlace::Header => "header",
                    KeyPlace::Query => "queryParam",
                }, "type": "string"}),
                json!({"key": "headerPrefix", "value": jwt.prefix, "type": "string"}),
                json!({"key": "queryParamKey", "value": jwt.query_param, "type": "string"}),
            ];
            json!({"type": "jwt", "jwt": listed})
        }
        // C4 / R6: the grant Postman asks with. The authorization code is the
        // PKCE one: the desktop opens the browser. A fixed callback port
        // goes out as the loopback URI it listens on.
        Auth::OAuth2(oauth) => {
            let oauth = oauth.mask_private_key_for_export();
            let grant = match oauth.grant {
                Grant::ClientCredentials => "client_credentials",
                Grant::Password => "password_credentials",
                Grant::AuthorizationCode => "authorization_code_with_pkce",
                Grant::Implicit => "implicit",
                Grant::DeviceCode => "device_code",
            };
            let client = match oauth.client_auth {
                ClientAuth::Header => "header",
                ClientAuth::Body => "body",
                ClientAuth::PrivateKeyJwt => "private_key_jwt",
            };
            let redirect = crate::oauth::redirect_uri(oauth.redirect_port);
            let mut pairs = vec![
                ("grant_type", grant),
                ("authUrl", oauth.authorization_url.as_str()),
                ("accessTokenUrl", oauth.token_url.as_str()),
                ("clientId", oauth.client_id.as_str()),
                ("clientSecret", oauth.client_secret.as_str()),
                ("username", oauth.username.as_str()),
                ("password", oauth.password.as_str()),
                ("scope", oauth.scope.as_str()),
                ("audience", oauth.audience.as_str()),
                ("resource", oauth.resource.as_str()),
                ("client_authentication", client),
                ("addTokenTo", "header"),
            ];
            if !oauth.device_authorization_url.is_empty() {
                pairs.push(("deviceAuthorizationUrl", oauth.device_authorization_url.as_str()));
            }
            if oauth.client_auth == ClientAuth::PrivateKeyJwt {
                pairs.push(("clientAssertionAlg", oauth.client_assertion_alg.as_str()));
                if !oauth.client_key_id.is_empty() {
                    pairs.push(("clientKeyId", oauth.client_key_id.as_str()));
                }
                if !oauth.client_private_key.is_empty() {
                    pairs.push(("clientPrivateKey", oauth.client_private_key.as_str()));
                }
            }
            if oauth.redirect_port != 0 {
                pairs.push(("redirect_uri", redirect.as_str()));
            }
            fields("oauth2", &pairs)
        }
        Auth::AwsSigV4(aws) => fields(
            "awsv4",
            &[
                ("accessKey", aws.access_key.as_str()),
                ("secretKey", aws.secret_key.as_str()),
                ("sessionToken", aws.session_token.as_str()),
                ("region", aws.region.as_str()),
                ("service", aws.service.as_str()),
            ],
        ),
        Auth::ApiKey { name, value, place } => fields(
            "apikey",
            &[
                ("key", name),
                ("value", value),
                (
                    "in",
                    match place {
                        KeyPlace::Header => "header",
                        KeyPlace::Query => "query",
                    },
                ),
            ],
        ),
    })
}

/// D5: a folder's or a request's variables, as Postman's item `variable`.
fn variables(variables: &[KvParam]) -> Value {
    variables
        .iter()
        .map(|kv| {
            let mut variable = json!({"key": kv.key, "value": kv.value, "type": "string"});
            if !kv.enabled {
                variable["disabled"] = json!(true);
            }
            if !kv.description.trim().is_empty() {
                variable["description"] = json!(kv.description.trim());
            }
            variable
        })
        .collect()
}

fn item(item: &Item<'_>) -> Value {
    match item {
        Item::Folder(folder, children) => {
            let mut out = json!({"name": folder.name, "item": children.iter().map(self::item).collect::<Vec<_>>()});
            if let Some(auth) = auth(&folder.settings.auth) {
                out["auth"] = auth;
            }
            // F3.
            if !folder.settings.description.trim().is_empty() {
                out["description"] = json!(folder.settings.description.trim());
            }
            // D5.
            if !folder.settings.variables.is_empty() {
                out["variable"] = variables(&folder.settings.variables);
            }
            let folder_events = events(
                &folder.settings.pre_request_script,
                &folder.settings.post_response_script,
            );
            if !folder_events.is_empty() {
                out["event"] = Value::Array(folder_events);
            }
            out
        }
        Item::Api(api) => {
            let mut out = json!({"name": api.name, "request": request(&api.request)});
            // D5.
            if !api.request.variables.is_empty() {
                out["variable"] = variables(&api.request.variables);
            }
            let api_events = events(&api.request.pre_request_script, &api.request.post_response_script);
            if !api_events.is_empty() {
                out["event"] = Value::Array(api_events);
            }
            // F3: its examples, as Postman's saved responses.
            if !api.request.examples.is_empty() {
                out["response"] = api
                    .request
                    .examples
                    .iter()
                    .map(|example| {
                        json!({
                            "name": example.name,
                            "code": example.status,
                            "status": crate::response::status_text(example.status),
                            "header": example.headers.iter().map(|(key, value)| json!({"key": key, "value": value})).collect::<Vec<_>>(),
                            "body": example.body,
                        })
                    })
                    .collect();
            }
            out
        }
    }
}

/// `[{key, value, disabled, description}]`.
fn pairs(list: &[KvParam]) -> Vec<Value> {
    list.iter()
        .filter(|kv| !kv.key.trim().is_empty())
        .map(|kv| {
            let mut pair = json!({"key": kv.key, "value": kv.value});
            if !kv.enabled {
                pair["disabled"] = Value::Bool(true);
            }
            if !kv.description.trim().is_empty() {
                pair["description"] = json!(kv.description.trim());
            }
            pair
        })
        .collect()
}

fn request(request: &HttpRequest) -> Value {
    let mut headers = pairs(&request.headers);
    let query: Vec<&KvParam> = request
        .query
        .iter()
        .filter(|kv| kv.enabled && !kv.key.is_empty())
        .collect();
    let mut raw = request.uri.clone();
    for (index, kv) in query.iter().enumerate() {
        let joint = if index == 0 && !raw.contains('?') { '?' } else { '&' };
        raw.push(joint);
        raw.push_str(&kv.key);
        raw.push('=');
        raw.push_str(&kv.value);
    }
    let mut url = json!({"raw": raw});
    if !request.query.is_empty() {
        url["query"] = Value::Array(pairs(&request.query));
    }
    let named = |name: &str| {
        request
            .headers
            .iter()
            .any(|kv| kv.enabled && kv.key.trim().eq_ignore_ascii_case(name))
    };
    let body = if request.has_body_tab() {
        match request.content_type {
            ContentType::Json | ContentType::Xml | ContentType::Plain if !request.body.trim().is_empty() => {
                let language = match request.content_type {
                    ContentType::Json => "json",
                    ContentType::Xml => "xml",
                    _ => "text",
                };
                // Postman sends what its headers say, so the type goes there.
                if !named("content-type") {
                    headers.push(json!({"key": "Content-Type", "value": request.content_type.as_str()}));
                }
                Some(json!({"mode": "raw", "raw": request.body, "options": {"raw": {"language": language}}}))
            }
            ContentType::Form => {
                let fields = form_fields(&request.body);
                if matches!(request.method, HttpMethod::Get | HttpMethod::Delete)
                    && fields.iter().all(|kv| kv.key.trim().is_empty())
                {
                    None
                } else {
                    Some(json!({"mode": "urlencoded", "urlencoded": pairs(&fields)}))
                }
            }
            ContentType::Multipart => {
                let fields: Vec<Value> = form_fields(&request.body)
                    .iter()
                    .filter(|kv| !kv.key.trim().is_empty())
                    .map(|kv| {
                        let mut field = match kv.value.strip_prefix("file://") {
                            Some(path) => json!({"key": kv.key, "type": "file", "src": path}),
                            None => json!({"key": kv.key, "type": "text", "value": kv.value}),
                        };
                        if !kv.enabled {
                            field["disabled"] = Value::Bool(true);
                        }
                        if !kv.description.trim().is_empty() {
                            field["description"] = json!(kv.description.trim());
                        }
                        field
                    })
                    .collect();
                if matches!(request.method, HttpMethod::Get | HttpMethod::Delete) && fields.is_empty() {
                    None
                } else {
                    Some(json!({"mode": "formdata", "formdata": fields}))
                }
            }
            ContentType::GraphQl => {
                let graphql = GraphQlBody::read(&request.body);
                Some(json!({"mode": "graphql", "graphql": {"query": graphql.query, "variables": graphql.variables}}))
            }
            ContentType::Binary if !request.body.trim().is_empty() => {
                let src = crate::send::binary_display_path(&request.body).unwrap_or_default();
                Some(json!({"mode": "file", "file": {"src": src}}))
            }
            _ => None,
        }
    } else {
        None
    };
    let mut out = json!({"method": request.method.as_str(), "header": headers, "url": url});
    // F3.
    if !request.description.trim().is_empty() {
        out["description"] = json!(request.description.trim());
    }
    if let Some(body) = body {
        out["body"] = body;
    }
    if let Some(auth) = auth(&request.auth) {
        out["auth"] = auth;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ApiCategory, ApiSetting, Folder, FolderSettings, HttpMethod, ProjectSettings};
    use crate::{CollectionId, ItemId};
    use pretty_assertions::assert_eq;

    fn api(id: &str, name: &str, request: HttpRequest) -> ApiSetting {
        ApiSetting {
            id: ItemId::new(id),
            collection: CollectionId::new("c"),
            name: name.into(),
            category: ApiCategory::Http,
            request,
            created_at: Default::default(),
            updated_at: Default::default(),
        }
    }

    fn kv(key: &str, value: &str, enabled: bool) -> KvParam {
        KvParam {
            key: key.into(),
            value: value.into(),
            enabled,
            ..Default::default()
        }
    }

    fn shop() -> TreeData {
        TreeData {
            folders: vec![Folder {
                id: ItemId::new("f1"),
                collection: CollectionId::new("c"),
                name: "orders".into(),
                children: vec![ItemId::new("a1"), ItemId::new("a2")],
                settings: FolderSettings {
                    auth: Auth::ApiKey {
                        name: "X-Key".into(),
                        value: "{{key}}".into(),
                        place: KeyPlace::Header,
                    },
                    headers: Vec::new(),
                    description: "Orders, made and listed.".into(),
                    variables: vec![kv("status", "paid", true)],
                    ..Default::default()
                },
                created_at: Default::default(),
                updated_at: Default::default(),
            }],
            apis: vec![
                api(
                    "a1",
                    "list",
                    HttpRequest {
                        method: HttpMethod::Get,
                        uri: "{{HOST}}/orders".into(),
                        query: vec![kv("page", "1", true), kv("debug", "1", false)],
                        headers: vec![kv("Accept", "application/json", true)],
                        variables: vec![kv("size", "20", true), kv("trace", "1", false)],
                        ..Default::default()
                    },
                ),
                api(
                    "a2",
                    "create",
                    HttpRequest {
                        method: HttpMethod::Post,
                        uri: "{{HOST}}/orders".into(),
                        content_type: ContentType::Json,
                        body: "{\"sku\": \"a\"}".into(),
                        auth: Auth::Basic {
                            username: "u".into(),
                            password: "p".into(),
                        },
                        description: "Makes an order.".into(),
                        examples: vec![crate::model::Example {
                            name: "made".into(),
                            status: 201,
                            headers: vec![("Content-Type".into(), "application/json".into())],
                            body: "{\"id\": 7}".into(),
                        }],
                        ..Default::default()
                    },
                ),
                api(
                    "a3",
                    "grpc",
                    HttpRequest {
                        method: HttpMethod::Grpc,
                        uri: "localhost:50051".into(),
                        ..Default::default()
                    },
                ),
            ],
            top_order: vec![ItemId::new("f1"), ItemId::new("a3")],
            settings: ProjectSettings {
                auth: Auth::Bearer {
                    token: "{{token}}".into(),
                },
                ..Default::default()
            },
        }
    }

    /// What this app writes, its own Postman import reads back the same.
    #[test]
    fn a_collection_reads_back_as_it_was() {
        let text = postman(&shop(), None, "Shop", &[("HOST".into(), "https://shop.test".into())]);
        let bundle = crate::import::parse(&text).expect("a collection");
        assert_eq!(bundle.name.as_deref(), Some("Shop"));
        assert_eq!(
            bundle.auth,
            Auth::Bearer {
                token: "{{token}}".into()
            }
        );
        assert_eq!(
            bundle.environment,
            [("HOST".to_string(), "https://shop.test".to_string())]
        );
        assert_eq!(bundle.items.len(), 1, "the gRPC call is left out");
        let crate::import::ImportItem::Folder {
            name,
            children,
            settings,
        } = &bundle.items[0]
        else {
            panic!("a folder");
        };
        assert_eq!(name, "orders");
        assert_eq!(settings.auth, shop().folders[0].settings.auth);
        let requests: Vec<&HttpRequest> = children
            .iter()
            .map(|child| match child {
                crate::import::ImportItem::Api { request, .. } => &**request,
                crate::import::ImportItem::Folder { .. } => panic!("an API"),
            })
            .collect();
        assert_eq!(requests[0].uri, "{{HOST}}/orders");
        assert_eq!(requests[0].query, [kv("page", "1", true), kv("debug", "1", false)]);
        assert_eq!(requests[0].headers, [kv("Accept", "application/json", true)]);
        assert_eq!(requests[1].method, HttpMethod::Post);
        assert_eq!(requests[1].content_type, ContentType::Json);
        assert_eq!(requests[1].body, "{\"sku\": \"a\"}");
        assert_eq!(requests[1].auth, shop().apis[1].request.auth);
        // F3: what it is for, and its examples.
        assert_eq!(requests[1].description, "Makes an order.");
        assert_eq!(requests[1].examples, shop().apis[1].request.examples);
        assert_eq!(settings.description, "Orders, made and listed.");
        // D5: the folder's variables and a request's, switched off ones too.
        assert_eq!(settings.variables, shop().folders[0].settings.variables);
        assert_eq!(requests[0].variables, shop().apis[0].request.variables);
    }

    /// C4: OAuth goes as Postman's, and this app's import reads it back.
    #[test]
    fn oauth_comes_back() {
        let oauth = Auth::from(crate::oauth::OAuth2 {
            grant: Grant::Password,
            token_url: "{{ID}}/token".into(),
            client_id: "app".into(),
            client_secret: "{{value(secret)}}".into(),
            username: "me".into(),
            password: "pw".into(),
            scope: "read".into(),
            audience: "https://api.test".into(),
            client_auth: ClientAuth::Body,
            ..Default::default()
        });
        let mut data = shop();
        data.settings.auth = oauth.clone();
        let text = postman(&data, None, "shop", &[]);
        let bundle = crate::import::parse(&text).expect("a collection");
        assert_eq!(bundle.auth, oauth);
    }

    /// A folder alone signs in as it does, its own or from above.
    #[test]
    fn a_folder_takes_its_auth_along() {
        let text = postman(&shop(), Some(&ItemId::new("f1")), "orders", &[]);
        let json: Value = serde_json::from_str(&text).expect("JSON");
        assert_eq!(json["auth"]["type"], "apikey");
        assert_eq!(json["item"].as_array().map(Vec::len), Some(2));
        assert!(json.get("variable").is_none());
    }

    /// F10: query, header, formdata and variable descriptions round-trip.
    #[test]
    fn parameter_descriptions_come_back() {
        let form =
            serde_json::to_string(&[kv("file", "file:///a.png", true).with_description("Attachment")]).expect("JSON");
        let data = TreeData {
            folders: Vec::new(),
            apis: vec![api(
                "a1",
                "upload",
                HttpRequest {
                    method: HttpMethod::Post,
                    uri: "{{HOST}}/upload".into(),
                    query: vec![kv("page", "1", true).with_description("Page number")],
                    headers: vec![kv("X-Key", "k", true).with_description("Client key")],
                    variables: vec![kv("limit", "10", true).with_description("Batch limit")],
                    content_type: ContentType::Multipart,
                    body: form,
                    ..Default::default()
                },
            )],
            top_order: vec![ItemId::new("a1")],
            settings: ProjectSettings::default(),
        };
        let text = postman(&data, None, "files", &[]);
        let bundle = crate::import::parse(&text).expect("a collection");
        let crate::import::ImportItem::Api { request, .. } = &bundle.items[0] else {
            panic!("expected an API");
        };
        assert_eq!(request.query[0].description, "Page number");
        assert_eq!(request.headers[0].description, "Client key");
        assert_eq!(request.variables[0].description, "Batch limit");
        assert_eq!(form_fields(&request.body)[0].description, "Attachment");
    }

    #[test]
    fn parameter_schema_is_not_written() {
        let data = TreeData {
            folders: Vec::new(),
            apis: vec![api(
                "a1",
                "list",
                HttpRequest {
                    method: HttpMethod::Get,
                    uri: "/pets".into(),
                    query: vec![kv("status", "open", true).with_param_schema("string", Some(true), "uuid", ["open"])],
                    ..Default::default()
                },
            )],
            top_order: vec![ItemId::new("a1")],
            settings: ProjectSettings::default(),
        };
        let text = postman(&data, None, "Shop", &[]);
        assert!(text.contains("status"));
        assert!(!text.contains("uuid"));
        assert!(!text.contains("schema_type"));
    }

    #[test]
    fn binary_body_exports_and_imports_round_trip() {
        let data = TreeData {
            folders: Vec::new(),
            apis: vec![api(
                "a1",
                "upload",
                HttpRequest {
                    method: HttpMethod::Post,
                    uri: "https://files.test/upload".into(),
                    headers: vec![kv("Content-Type", "image/png", true)],
                    content_type: ContentType::Binary,
                    body: "file:///tmp/photo.png".into(),
                    ..Default::default()
                },
            )],
            top_order: vec![ItemId::new("a1")],
            settings: ProjectSettings::default(),
        };
        let text = postman(&data, None, "Files", &[]);
        let bundle = crate::import::parse(&text).expect("collection");
        let crate::import::ImportItem::Api { request, .. } = &bundle.items[0] else {
            panic!("api");
        };
        assert_eq!(request.content_type, ContentType::Binary);
        assert_eq!(request.body, "file:///tmp/photo.png");
        assert!(
            request
                .headers
                .iter()
                .any(|h| h.key == "Content-Type" && h.value == "image/png")
        );
    }

    #[test]
    fn jwt_bearer_and_oauth_implicit_round_trip() {
        use crate::jwt_bearer::{JwtAlgorithm, JwtBearer};
        use crate::oauth::OAuth2;

        let jwt = Auth::from(JwtBearer {
            algorithm: JwtAlgorithm::ES256,
            secret: "{{private_key}}".into(),
            secret_base64: false,
            payload: r#"{"sub":"123"}"#.into(),
            header: r#"{"kid":"k1"}"#.into(),
            place: KeyPlace::Header,
            prefix: String::new(),
            query_param: "token".into(),
        });
        let implicit = Auth::from(OAuth2 {
            grant: Grant::Implicit,
            authorization_url: "https://id.test/authorize".into(),
            redirect_port: 8765,
            client_id: "spa".into(),
            scope: "read".into(),
            ..Default::default()
        });
        let data = TreeData {
            folders: Vec::new(),
            apis: vec![api(
                "a1",
                "imp",
                HttpRequest {
                    method: HttpMethod::Get,
                    uri: "https://api.test/imp".into(),
                    auth: implicit.clone(),
                    ..Default::default()
                },
            )],
            top_order: vec![ItemId::new("a1")],
            settings: ProjectSettings {
                auth: jwt.clone(),
                ..Default::default()
            },
        };
        let text = postman(&data, None, "AuthTest", &[]);
        let bundle = crate::import::parse(&text).expect("collection");
        assert!(bundle.lost.is_empty(), "{:?}", bundle.lost);
        assert_eq!(bundle.auth, jwt);
        let crate::import::ImportItem::Api { request, .. } = &bundle.items[0] else {
            panic!("api");
        };
        assert_eq!(request.auth, implicit);
    }

    #[test]
    fn device_code_and_private_key_jwt_round_trip_and_mask_raw_pem() {
        use crate::jwt_bearer::JwtAlgorithm;
        use crate::oauth::OAuth2;

        let templated = Auth::from(OAuth2 {
            grant: Grant::DeviceCode,
            device_authorization_url: "https://id.test/device/code".into(),
            token_url: "https://id.test/token".into(),
            client_id: "device-cli".into(),
            client_auth: ClientAuth::PrivateKeyJwt,
            client_assertion_alg: JwtAlgorithm::ES256,
            client_private_key: "{{DEVICE_PEM}}".into(),
            client_key_id: "kid-pm".into(),
            scope: "openid".into(),
            ..Default::default()
        });
        let raw_pem = Auth::from(OAuth2 {
            grant: Grant::ClientCredentials,
            token_url: "https://id.test/token".into(),
            client_id: "svc".into(),
            client_auth: ClientAuth::PrivateKeyJwt,
            client_private_key: "-----BEGIN PRIVATE KEY-----\nLITERAL-KEY\n-----END PRIVATE KEY-----".into(),
            ..Default::default()
        });
        let data = TreeData {
            folders: Vec::new(),
            apis: vec![api(
                "a1",
                "svc",
                HttpRequest {
                    method: HttpMethod::Get,
                    uri: "https://api.test/svc".into(),
                    auth: raw_pem,
                    ..Default::default()
                },
            )],
            top_order: vec![ItemId::new("a1")],
            settings: ProjectSettings {
                auth: templated.clone(),
                ..Default::default()
            },
        };
        let text = postman(&data, None, "DeviceJwt", &[]);
        assert!(!text.contains("LITERAL-KEY"));
        let bundle = crate::import::parse(&text).expect("collection");
        assert_eq!(bundle.auth, templated);
    }
}
