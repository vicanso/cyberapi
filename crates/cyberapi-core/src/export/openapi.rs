//! B1: an OpenAPI 3.0 document, as YAML. An API's address is a server and
//! a path: the value its `{{NAME}}` prefix has in the reader's environment,
//! or the scheme and host it is written with; a server other than the first
//! is named on its path. A path segment that is a variable (`{{id}}`) is a
//! path parameter (`{id}`). Query and header parameters carry their values
//! as examples, a body is an example with a schema read off it, and the
//! folders an API is in are its tag. How the project, a folder or an API
//! signs in becomes a security scheme — what kind, never the values. A gRPC
//! call has no place in it.

use super::{Item, exported_auth, items};
use crate::ItemId;
use crate::auth::{Auth, KeyPlace};
use crate::graphql::GraphQlBody;
use crate::inherit;
use crate::model::{ApiSetting, ContentType, HttpMethod, HttpRequest, split_env_prefix};
use crate::oauth::Grant;
use crate::send::form_fields;
use crate::tree::TreeData;
use serde_json::{Map, Value, json};

/// Headers OpenAPI describes in other ways, which a parameter may not name.
const UNNAMED_HEADERS: [&str; 3] = ["accept", "content-type", "authorization"];

/// The document of `folder`, or of the whole project, titled `title`;
/// `variables` give an address's `{{NAME}}` prefix its value.
pub fn openapi(data: &TreeData, folder: Option<&ItemId>, title: &str, variables: &[(String, String)]) -> String {
    let mut apis: Vec<(&ApiSetting, String)> = Vec::new();
    fn flatten<'a>(items: &[Item<'a>], tag: &str, out: &mut Vec<(&'a ApiSetting, String)>) {
        for item in items {
            match item {
                Item::Api(api) => out.push((api, tag.to_string())),
                Item::Folder(folder, children) => {
                    let tag = if tag.is_empty() {
                        folder.name.clone()
                    } else {
                        format!("{tag} / {}", folder.name)
                    };
                    flatten(children, &tag, out);
                }
            }
        }
    }
    flatten(&items(data, folder), "", &mut apis);

    let global = exported_auth(data, folder);
    let mut schemes = Map::new();
    let mut servers: Vec<String> = Vec::new();
    let mut paths = Map::new();
    let mut tags: Vec<String> = Vec::new();
    for (api, tag) in &apis {
        let request = &api.request;
        let (server, path) = address(&request.uri, variables);
        if let Some(server) = &server
            && !servers.contains(server)
        {
            servers.push(server.clone());
        }
        let (path, path_parameters) = templated_path(&path);
        let item = paths.entry(path.clone()).or_insert_with(|| json!({}));
        let method = request.method.as_str().to_ascii_lowercase();
        if item.get(&method).is_some() {
            continue;
        }
        if let Some(server) = &server
            && servers.first() != Some(server)
        {
            item["servers"] = json!([{"url": server}]);
        }
        let mut operation = Map::new();
        operation.insert("summary".into(), json!(api.name));
        if request.status == crate::model::ApiStatus::Deprecated {
            operation.insert("deprecated".into(), json!(true));
        }
        // F3.
        if !request.description.trim().is_empty() {
            operation.insert("description".into(), json!(request.description.trim()));
        }
        if !request.tags.is_empty() {
            operation.insert("tags".into(), json!(request.tags));
            for op_tag in &request.tags {
                if !tags.contains(op_tag) {
                    tags.push(op_tag.clone());
                }
            }
        } else if !tag.is_empty() {
            operation.insert("tags".into(), json!([tag]));
            if !tags.contains(tag) {
                tags.push(tag.clone());
            }
        }
        let parameters = parameters(request, &path_parameters);
        if !parameters.is_empty() {
            operation.insert("parameters".into(), Value::Array(parameters));
        }
        if let Some(body) = request_body(request) {
            operation.insert("requestBody".into(), body);
        }
        operation.insert("responses".into(), responses(request));
        let effective = inherit::inherited(data, &api.id).auth(&request.auth).clone();
        if effective != global {
            let security = match scheme(&effective) {
                Some((name, scheme)) => {
                    schemes.insert(name.clone(), scheme);
                    json!([{ name: scopes(&effective) }])
                }
                None => json!([]),
            };
            operation.insert("security".into(), security);
        }
        item[&method] = Value::Object(operation);
    }

    let mut document = Map::new();
    document.insert("openapi".into(), json!("3.0.3"));
    document.insert("info".into(), json!({"title": title, "version": "1.0.0"}));
    if !servers.is_empty() {
        document.insert(
            "servers".into(),
            Value::Array(servers.into_iter().map(|url| json!({ "url": url })).collect()),
        );
    }
    if !tags.is_empty() {
        document.insert(
            "tags".into(),
            Value::Array(tags.into_iter().map(|name| json!({ "name": name })).collect()),
        );
    }
    if let Some((name, scheme)) = scheme(&global) {
        schemes.insert(name.clone(), scheme);
        document.insert("security".into(), json!([{ name: scopes(&global) }]));
    }
    document.insert("paths".into(), Value::Object(paths));
    let component_schemas = export_component_schemas(&data.settings.schemas);
    if !schemes.is_empty() || !component_schemas.is_empty() {
        let mut components = Map::new();
        if !schemes.is_empty() {
            components.insert("securitySchemes".into(), Value::Object(schemes));
        }
        if !component_schemas.is_empty() {
            components.insert("schemas".into(), Value::Object(component_schemas));
        }
        document.insert("components".into(), Value::Object(components));
    }
    serde_saphyr::to_string(&Value::Object(document)).unwrap_or_default()
}

fn export_component_schemas(
    schemas: &std::collections::BTreeMap<String, crate::schemas::SharedSchema>,
) -> Map<String, Value> {
    let mut out = Map::new();
    for (name, item) in schemas {
        let Ok(mut doc) = serde_json::from_str::<Value>(item.schema.trim()) else {
            continue;
        };
        crate::schemas::normalize_definition_refs(&mut doc);
        if let Some(obj) = doc.as_object_mut()
            && !item.description.trim().is_empty()
            && !obj.contains_key("description")
        {
            obj.insert("description".into(), json!(item.description.trim()));
        }
        out.insert(name.clone(), super::schema_30::openapi_30(&doc));
    }
    out
}

/// The server and the path of an address: its `{{NAME}}` prefix's value,
/// or its scheme and host. One that is neither is a path alone.
fn address(uri: &str, variables: &[(String, String)]) -> (Option<String>, String) {
    let uri = uri.split(['?', '#']).next().unwrap_or_default().trim();
    let rooted = |path: &str| {
        if path.starts_with('/') {
            path.to_string()
        } else {
            format!("/{path}")
        }
    };
    if let (Some(name), rest) = split_env_prefix(uri) {
        let server = variables
            .iter()
            .find(|(variable, _)| variable == name)
            .map(|(_, value)| value.trim_end_matches('/').to_string())
            .unwrap_or_else(|| format!("{{{{{name}}}}}"));
        return (Some(server), rooted(rest));
    }
    match url::Url::parse(uri) {
        Ok(url) if url.has_host() => {
            let host = url.host_str().unwrap_or_default();
            let server = match url.port() {
                Some(port) => format!("{}://{host}:{port}", url.scheme()),
                None => format!("{}://{host}", url.scheme()),
            };
            (Some(server), rooted(url.path()))
        }
        _ => (None, rooted(uri)),
    }
}

/// `/users/{{id}}` or `/users/:id` or `/users/{id}` as `/users/{id}`, and the names so made.
fn templated_path(path: &str) -> (String, Vec<String>) {
    let valid = |name: &str| {
        let mut chars = name.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    };
    let mut names = Vec::new();
    let mut push = |name: &str| {
        if !names.iter().any(|seen| seen == name) {
            names.push(name.to_string());
        }
    };
    let segments: Vec<String> = path
        .split('/')
        .map(|segment| {
            let double = segment
                .strip_prefix("{{")
                .and_then(|rest| rest.strip_suffix("}}"))
                .map(str::trim)
                .filter(|name| valid(name));
            if let Some(name) = double {
                push(name);
                return format!("{{{name}}}");
            }
            if let Some(name) = segment.strip_prefix(':').filter(|name| valid(name)) {
                push(name);
                return format!("{{{name}}}");
            }
            let bytes = segment.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'{' {
                    if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                        if let Some(close) = segment[i + 2..].find("}}") {
                            i += 2 + close + 2;
                            continue;
                        }
                        break;
                    }
                    if let Some(close) = segment[i + 1..].find('}') {
                        let candidate = &segment[i + 1..i + 1 + close];
                        if valid(candidate) {
                            push(candidate);
                        }
                        i += 1 + close + 1;
                        continue;
                    }
                }
                i += 1;
            }
            segment.to_string()
        })
        .collect();
    (segments.join("/"), names)
}

/// A value as an example: text, unless it reads as a number or a flag.
fn example(value: &str) -> Value {
    match serde_json::from_str::<Value>(value.trim()) {
        Ok(found @ (Value::Number(_) | Value::Bool(_))) => found,
        _ => Value::String(value.to_string()),
    }
}

fn parameters(request: &HttpRequest, path: &[String]) -> Vec<Value> {
    let mut out: Vec<Value> = path
        .iter()
        .map(|name| {
            let mut param = json!({"name": name, "in": "path", "required": true, "schema": {"type": "string"}});
            if let Some(kv) = request.variables.iter().find(|kv| kv.key.trim() == name) {
                if !kv.value.trim().is_empty() {
                    param["example"] = example(&kv.value);
                }
                if !kv.description.trim().is_empty() {
                    param["description"] = json!(kv.description.trim());
                }
                write_recorded(&mut param, kv);
            }
            param
        })
        .collect();
    for (place, list) in [("query", &request.query), ("header", &request.headers)] {
        for kv in list.iter().filter(|kv| !kv.key.trim().is_empty()) {
            let name = kv.key.trim();
            if place == "header" && UNNAMED_HEADERS.contains(&name.to_ascii_lowercase().as_str()) {
                continue;
            }
            let example = example(&kv.value);
            let mut param = json!({
                "name": name,
                "in": place,
                "required": false,
                "schema": schema_of(&example),
                "example": example,
            });
            if !kv.description.trim().is_empty() {
                param["description"] = json!(kv.description.trim());
            }
            write_recorded(&mut param, kv);
            out.push(param);
        }
    }
    out
}

/// A recorded parameter's facts, on top of the schema guessed from its
/// example. Nothing recorded leaves that guess alone.
fn write_recorded(param: &mut Value, kv: &crate::model::KvParam) {
    if !kv.schema_recorded() {
        return;
    }
    if let Some(required) = kv.required {
        param["required"] = json!(required);
    }
    if let Some(schema) = recorded_schema(kv) {
        param["schema"] = schema;
    }
}

/// The schema object for facts that name a type, format or enum.
fn recorded_schema(kv: &crate::model::KvParam) -> Option<Value> {
    if kv.schema_type.is_empty() && kv.format.is_empty() && kv.schema_enum.is_empty() {
        return None;
    }
    let mut schema = Map::new();
    match kv.schema_type.as_str() {
        "oneOf" | "anyOf" | "allOf" => {
            schema.insert(kv.schema_type.clone(), json!([{}]));
        }
        schema_type if schema_type.starts_with("array<") && schema_type.ends_with('>') => {
            let item = &schema_type["array<".len()..schema_type.len() - 1];
            schema.insert("type".into(), json!("array"));
            if !item.is_empty() {
                schema.insert("items".into(), json!({"type": item}));
            }
        }
        schema_type if !schema_type.is_empty() => {
            schema.insert("type".into(), json!(schema_type));
        }
        _ => {}
    }
    if !kv.format.is_empty() {
        schema.insert("format".into(), json!(kv.format));
    }
    if !kv.schema_enum.is_empty() {
        schema.insert(
            "enum".into(),
            Value::Array(kv.schema_enum.iter().map(|text| enum_value(text)).collect()),
        );
    }
    Some(Value::Object(schema))
}

/// A stored enum value back as JSON: a number, bool or null when the text
/// is that JSON, otherwise a string.
fn enum_value(text: &str) -> Value {
    match serde_json::from_str::<Value>(text) {
        Ok(value @ (Value::Bool(_) | Value::Number(_) | Value::Null)) => value,
        _ => Value::String(text.to_string()),
    }
}

/// The JSON Schema of an example, as far as the example tells it.
/// F3: an operation's responses — its examples, each under its status, a
/// JSON one with a schema read off it; a plain 200 when it keeps none.
fn responses(request: &crate::model::HttpRequest) -> Value {
    let mut out = Map::new();
    for example in &request.examples {
        let status = example.status.to_string();
        let entry = out.entry(status.clone()).or_insert_with(|| {
            json!({"description": if example.name.is_empty() { crate::response::status_text(example.status).to_string() } else { example.name.clone() }})
        });
        let media = example
            .content_type()
            .map(|value| value.split(';').next().unwrap_or_default().trim().to_string())
            .filter(|media| !media.is_empty())
            .unwrap_or_else(|| "text/plain".into());
        let content = entry
            .as_object_mut()
            .map(|entry| entry.entry("content").or_insert_with(|| json!({})));
        let Some(Value::Object(content)) = content else {
            continue;
        };
        if content.contains_key(&media) {
            continue;
        }
        let value = serde_json::from_str::<Value>(&example.body)
            .ok()
            .filter(|_| media.contains("json"))
            .unwrap_or_else(|| json!(example.body));
        let mut body = Map::new();
        if value.is_object() || value.is_array() {
            body.insert("schema".into(), schema_of(&value));
        }
        body.insert("example".into(), value);
        content.insert(media, Value::Object(body));
    }
    if out.is_empty() {
        out.insert("200".into(), json!({"description": "OK"}));
    }
    // A6: a schema the answer is checked against says it better than one
    // read off an example: the first 2xx answer's JSON has it.
    let checked = request
        .assertions
        .iter()
        .filter(|assertion| assertion.enabled && assertion.subject == crate::assertions::Subject::Schema)
        .find_map(|assertion| serde_json::from_str::<Value>(&assertion.expected).ok())
        .map(|mut val| {
            crate::schemas::normalize_definition_refs(&mut val);
            val
        });
    if let Some(schema) = checked {
        let status = out
            .keys()
            .find(|status| status.starts_with('2'))
            .cloned()
            .unwrap_or_else(|| "200".into());
        let entry = out.entry(status).or_insert_with(|| json!({"description": "OK"}));
        if let Some(entry) = entry.as_object_mut() {
            let content = entry.entry("content").or_insert_with(|| json!({}));
            if let Some(content) = content.as_object_mut() {
                let media = content
                    .keys()
                    .find(|media| media.contains("json"))
                    .cloned()
                    .unwrap_or_else(|| "application/json".into());
                let body = content.entry(media).or_insert_with(|| json!({}));
                if let Some(body) = body.as_object_mut() {
                    // BUG-22: as 3.0 writes it.
                    body.insert("schema".into(), super::schema_30::openapi_30(&schema));
                }
            }
        }
    }
    Value::Object(out)
}

fn schema_of(value: &Value) -> Value {
    match value {
        Value::Null => json!({"nullable": true}),
        Value::Bool(_) => json!({"type": "boolean"}),
        Value::Number(number) if number.is_i64() || number.is_u64() => json!({"type": "integer"}),
        Value::Number(_) => json!({"type": "number"}),
        Value::String(_) => json!({"type": "string"}),
        Value::Array(items) => json!({
            "type": "array",
            "items": items.first().map(schema_of).unwrap_or_else(|| json!({})),
        }),
        Value::Object(fields) => {
            let properties: Map<String, Value> = fields
                .iter()
                .map(|(name, value)| (name.clone(), schema_of(value)))
                .collect();
            json!({"type": "object", "properties": properties})
        }
    }
}

fn request_body(request: &HttpRequest) -> Option<Value> {
    if !request.has_body_tab() || request.sends_graphql_in_query() {
        return None;
    }
    let has_written_schema = request
        .request_schema
        .as_deref()
        .is_some_and(|text| !text.trim().is_empty());
    if matches!(request.method, HttpMethod::Get | HttpMethod::Delete)
        && crate::send::body_is_blank(request)
        && !has_written_schema
    {
        return None;
    }
    let written_schema = (request.content_type == ContentType::Json)
        .then_some(request.request_schema.as_deref())
        .flatten()
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .map(|mut schema| {
            crate::schemas::normalize_definition_refs(&mut schema);
            super::schema_30::openapi_30(&schema)
        });
    let content = match request.content_type {
        _ if request.content_type != ContentType::GraphQl
            && !request.content_type.is_key_value()
            && request.content_type != ContentType::Binary
            && request.body.trim().is_empty()
            && written_schema.is_none() =>
        {
            return None;
        }
        ContentType::Binary => {
            let mime = request
                .headers
                .iter()
                .find(|kv| kv.enabled && kv.key.trim().eq_ignore_ascii_case("content-type"))
                .map(|kv| kv.value.trim().to_string())
                .filter(|mime| !mime.is_empty())
                .unwrap_or_else(|| crate::send::guessed_binary_content_type(&request.body));
            json!({ mime: {"schema": {"type": "string", "format": "binary"}} })
        }
        ContentType::Json if request.body.trim().is_empty() => {
            json!({"application/json": {"schema": written_schema.unwrap_or_else(|| json!({"type": "object"}))}})
        }
        ContentType::Json => match serde_json::from_str::<Value>(&request.body) {
            Ok(example) => {
                let schema = written_schema.unwrap_or_else(|| schema_of(&example));
                json!({"application/json": {"schema": schema, "example": example}})
            }
            // Templates in it: as written.
            Err(_) => {
                let schema = written_schema.unwrap_or_else(|| json!({"type": "object"}));
                json!({"application/json": {"schema": schema, "example": request.body}})
            }
        },
        ContentType::Xml => json!({"application/xml": {"schema": {"type": "string"}, "example": request.body}}),
        ContentType::Plain => json!({"text/plain": {"schema": {"type": "string"}, "example": request.body}}),
        ContentType::GraphQl => {
            let graphql = GraphQlBody::read(&request.body);
            let variables = serde_json::from_str::<Value>(&graphql.variables).unwrap_or_else(|_| json!({}));
            let example = json!({"query": graphql.query, "variables": variables});
            json!({"application/json": {"schema": schema_of(&example), "example": example}})
        }
        ContentType::Form | ContentType::Multipart => {
            let multipart = request.content_type == ContentType::Multipart;
            let mut properties = Map::new();
            for kv in form_fields(&request.body).iter().filter(|kv| !kv.key.trim().is_empty()) {
                let mut property = match kv.value.strip_prefix("file://") {
                    Some(_) if multipart => json!({"type": "string", "format": "binary"}),
                    _ => {
                        let example = example(&kv.value);
                        let mut schema = schema_of(&example);
                        schema["example"] = example;
                        schema
                    }
                };
                if !kv.description.trim().is_empty() {
                    property["description"] = json!(kv.description.trim());
                }
                properties.insert(kv.key.trim().to_string(), property);
            }
            let kind = if multipart {
                "multipart/form-data"
            } else {
                "application/x-www-form-urlencoded"
            };
            json!({ kind: {"schema": {"type": "object", "properties": properties}} })
        }
    };
    Some(json!({ "content": content }))
}

/// The scopes a requirement asks for: OAuth's (C4), else none.
fn scopes(auth: &Auth) -> Vec<&str> {
    match auth {
        Auth::OAuth2(oauth) => oauth.scope.split_whitespace().collect(),
        _ => Vec::new(),
    }
}

/// A security scheme for how a request signs in, and its name; none for
/// none.
fn scheme(auth: &Auth) -> Option<(String, Value)> {
    Some(match auth {
        Auth::Inherit | Auth::None | Auth::AwsSigV4(_) => return None,
        Auth::Basic { .. } => ("basicAuth".into(), json!({"type": "http", "scheme": "basic"})),
        Auth::Bearer { .. } => ("bearerAuth".into(), json!({"type": "http", "scheme": "bearer"})),
        Auth::JwtBearer(jwt) => match jwt.place {
            KeyPlace::Header => (
                "bearerAuth".into(),
                json!({"type": "http", "scheme": "bearer", "bearerFormat": "JWT"}),
            ),
            KeyPlace::Query => {
                let param = jwt.effective_query_param();
                let safe: String = param
                    .chars()
                    .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
                    .collect();
                (
                    format!("jwt_query_{safe}"),
                    json!({"type": "apiKey", "in": "query", "name": param}),
                )
            }
        },
        Auth::Digest { .. } => ("digestAuth".into(), json!({"type": "http", "scheme": "digest"})),
        // C4 / R6: the flow, where its token is had and the scopes it asks.
        Auth::OAuth2(oauth) => {
            let flow = match oauth.grant {
                Grant::ClientCredentials => "clientCredentials",
                Grant::Password => "password",
                Grant::AuthorizationCode => "authorizationCode",
                Grant::Implicit => "implicit",
                Grant::DeviceCode => "x-deviceCode",
            };
            let scopes: Map<String, Value> = oauth
                .scope
                .split_whitespace()
                .map(|scope| (scope.to_string(), json!("")))
                .collect();
            let mut body = Map::new();
            if oauth.grant != Grant::Implicit {
                body.insert("tokenUrl".into(), json!(oauth.token_url.trim()));
            }
            if oauth.grant.uses_browser() {
                body.insert("authorizationUrl".into(), json!(oauth.authorization_url.trim()));
            }
            if oauth.grant == Grant::DeviceCode {
                body.insert(
                    "deviceAuthorizationUrl".into(),
                    json!(oauth.device_authorization_url.trim()),
                );
            }
            body.insert("scopes".into(), Value::Object(scopes));
            ("oauth2".into(), json!({"type": "oauth2", "flows": {flow: body}}))
        }
        Auth::ApiKey { name, place, .. } => {
            let place = match place {
                KeyPlace::Header => "header",
                KeyPlace::Query => "query",
            };
            let safe: String = name
                .trim()
                .chars()
                .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
                .collect();
            (
                format!("apiKey_{place}_{safe}"),
                json!({"type": "apiKey", "in": place, "name": name.trim()}),
            )
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ApiCategory, Folder, FolderSettings, HttpMethod, KvParam, ProjectSettings};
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

    fn kv(key: &str, value: &str) -> KvParam {
        KvParam {
            key: key.into(),
            value: value.into(),
            enabled: true,
            ..Default::default()
        }
    }

    fn shop() -> TreeData {
        TreeData {
            folders: vec![Folder {
                id: ItemId::new("f1"),
                collection: CollectionId::new("c"),
                name: "users".into(),
                children: vec![ItemId::new("a1"), ItemId::new("a2")],
                settings: FolderSettings::default(),
                created_at: Default::default(),
                updated_at: Default::default(),
            }],
            apis: vec![
                api(
                    "a1",
                    "get user",
                    HttpRequest {
                        method: HttpMethod::Get,
                        uri: "{{HOST}}/users/{{id}}".into(),
                        query: vec![kv("expand", "true"), kv("page", "2")],
                        headers: vec![kv("X-Trace", "t"), kv("Accept", "application/json")],
                        // A6.
                        assertions: vec![crate::assertions::Assertion::imported_schema(
                            &json!({"type": "object", "required": ["id"], "properties": {"note": {"type": ["string", "null"]}}}),
                        )],
                        ..Default::default()
                    },
                ),
                api(
                    "a2",
                    "create user",
                    HttpRequest {
                        method: HttpMethod::Post,
                        uri: "{{HOST}}/users".into(),
                        content_type: ContentType::Json,
                        body: r#"{"name": "ann", "age": 3, "tags": ["a"]}"#.into(),
                        auth: Auth::ApiKey {
                            name: "X-Key".into(),
                            value: "secret".into(),
                            place: KeyPlace::Header,
                        },
                        ..Default::default()
                    },
                ),
                api(
                    "a3",
                    "health",
                    HttpRequest {
                        method: HttpMethod::Get,
                        uri: "https://status.test:8443/health".into(),
                        auth: Auth::None,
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

    fn document() -> Value {
        let yaml = openapi(
            &shop(),
            None,
            "Shop",
            &[("HOST".into(), "https://shop.test/api/".into())],
        );
        assert!(
            !yaml.contains("secret") && !yaml.contains("{{token}}"),
            "no values of auth: {yaml}"
        );
        serde_saphyr::from_str(&yaml).expect("YAML")
    }

    #[test]
    fn servers_paths_and_parameters() {
        let doc = document();
        assert_eq!(doc["openapi"], "3.0.3");
        assert_eq!(
            doc["servers"],
            json!([{"url": "https://shop.test/api"}, {"url": "https://status.test:8443"}])
        );
        let get = &doc["paths"]["/users/{id}"]["get"];
        assert_eq!(get["summary"], "get user");
        // A6: what the answer is checked against is its schema, as 3.0
        // writes it (BUG-22).
        assert_eq!(
            get["responses"]["200"]["content"]["application/json"]["schema"],
            json!({"type": "object", "required": ["id"], "properties": {"note": {"type": "string", "nullable": true}}})
        );
        assert_eq!(get["tags"], json!(["users"]));
        let parameters = get["parameters"].as_array().expect("parameters");
        let named: Vec<(&str, &str)> = parameters
            .iter()
            .map(|parameter| {
                (
                    parameter["in"].as_str().unwrap_or(""),
                    parameter["name"].as_str().unwrap_or(""),
                )
            })
            .collect();
        assert_eq!(
            named,
            [
                ("path", "id"),
                ("query", "expand"),
                ("query", "page"),
                ("header", "X-Trace")
            ]
        );
        assert_eq!(parameters[1]["example"], json!(true));
        assert_eq!(parameters[2]["schema"], json!({"type": "integer"}));
        assert_eq!(
            doc["paths"]["/health"]["servers"],
            json!([{"url": "https://status.test:8443"}]),
            "another server on its path"
        );
        assert!(doc["paths"]["/users/{id}"]["get"]["responses"].get("200").is_some());
    }

    #[test]
    fn recorded_parameter_schema_is_written_back() {
        let data = TreeData {
            apis: vec![api(
                "a1",
                "list",
                HttpRequest {
                    method: HttpMethod::Get,
                    uri: "/pets/{{id}}".into(),
                    query: vec![
                        kv("status", "open").with_param_schema(
                            "array<string>",
                            Some(true),
                            "date-time",
                            ["open", "shut"],
                        ),
                        kv("page", "2"),
                    ],
                    headers: vec![kv("X-Choice", "").with_param_schema("oneOf", Some(false), "", Vec::<String>::new())],
                    variables: vec![kv("id", "1").with_param_schema("", Some(false), "", Vec::<String>::new())],
                    ..Default::default()
                },
            )],
            top_order: vec![ItemId::new("a1")],
            ..Default::default()
        };
        let doc: Value = serde_saphyr::from_str(&openapi(&data, None, "Shop", &[])).expect("YAML");
        let parameters = doc["paths"]["/pets/{id}"]["get"]["parameters"]
            .as_array()
            .expect("parameters");
        let named = |name: &str| {
            parameters
                .iter()
                .find(|parameter| parameter["name"] == name)
                .expect(name)
        };
        assert_eq!(named("id")["required"], json!(false));
        assert_eq!(named("id")["schema"], json!({"type": "string"}));
        assert_eq!(named("status")["required"], json!(true));
        assert_eq!(
            named("status")["schema"],
            json!({"type": "array", "items": {"type": "string"}, "format": "date-time", "enum": ["open", "shut"]})
        );
        assert_eq!(named("page")["required"], json!(false));
        assert_eq!(named("page")["schema"], json!({"type": "integer"}));
        assert_eq!(named("X-Choice")["required"], json!(false));
        assert_eq!(named("X-Choice")["schema"], json!({"oneOf": [{}]}));
    }

    #[test]
    fn bodies_carry_an_example_and_its_schema() {
        let doc = document();
        let content = &doc["paths"]["/users"]["post"]["requestBody"]["content"]["application/json"];
        assert_eq!(content["example"], json!({"name": "ann", "age": 3, "tags": ["a"]}));
        assert_eq!(
            content["schema"],
            json!({"type": "object", "properties": {
                "name": {"type": "string"},
                "age": {"type": "integer"},
                "tags": {"type": "array", "items": {"type": "string"}}
            }})
        );
    }

    #[test]
    fn auth_is_security_without_values() {
        let doc = document();
        assert_eq!(doc["security"], json!([{"bearerAuth": []}]));
        assert_eq!(
            doc["components"]["securitySchemes"],
            json!({
                "apiKey_header_X_Key": {"type": "apiKey", "in": "header", "name": "X-Key"},
                "bearerAuth": {"type": "http", "scheme": "bearer"}
            })
        );
        assert_eq!(
            doc["paths"]["/users"]["post"]["security"],
            json!([{"apiKey_header_X_Key": []}])
        );
        assert_eq!(doc["paths"]["/health"]["get"]["security"], json!([]), "none");
        assert!(
            doc["paths"]["/users/{id}"]["get"].get("security").is_none(),
            "the project's"
        );
    }

    /// C4: OAuth is its flow, its token URL and the scopes asked; its
    /// client is the reader's to fill again.
    #[test]
    fn oauth_is_its_flow_and_comes_back() {
        let oauth = Auth::from(crate::oauth::OAuth2 {
            grant: Grant::Password,
            token_url: "https://id.test/token".into(),
            client_id: "app".into(),
            client_secret: "s".into(),
            username: "me".into(),
            password: "pw".into(),
            scope: "read write".into(),
            ..Default::default()
        });
        let mut data = shop();
        data.settings.auth = oauth;
        let yaml = openapi(&data, None, "Shop", &[]);
        let doc: Value = serde_saphyr::from_str(&yaml).expect("YAML");
        assert_eq!(doc["security"], json!([{"oauth2": ["read", "write"]}]));
        assert_eq!(
            doc["components"]["securitySchemes"]["oauth2"],
            json!({"type": "oauth2", "flows": {"password": {"tokenUrl": "https://id.test/token", "scopes": {"read": "", "write": ""}}}})
        );
        let bundle = crate::import::parse(&yaml).expect("a document");
        assert_eq!(
            bundle.auth,
            Auth::from(crate::oauth::OAuth2 {
                grant: Grant::Password,
                token_url: "https://id.test/token".into(),
                scope: "read write".into(),
                ..Default::default()
            })
        );
    }

    /// This app's own import reads the document back.
    #[test]
    fn it_imports_back() {
        let yaml = openapi(&shop(), None, "Shop", &[("HOST".into(), "https://shop.test".into())]);
        let bundle = crate::import::parse(&yaml).expect("a document");
        assert_eq!(bundle.counts(), (3, 1));
        assert_eq!(bundle.auth, Auth::Bearer { token: String::new() });
    }

    /// F10: parameter and form field descriptions go out and import back.
    #[test]
    fn parameter_descriptions_come_back() {
        let form = serde_json::to_string(&[
            kv("avatar", "file://").with_description("Avatar PNG"),
            kv("note", "hi").with_description("Short bio"),
        ])
        .expect("JSON");
        let data = TreeData {
            folders: Vec::new(),
            apis: vec![api(
                "a1",
                "upload",
                HttpRequest {
                    method: HttpMethod::Post,
                    uri: "{{HOST}}/upload".into(),
                    query: vec![kv("dryRun", "false").with_description("Validate without saving")],
                    headers: vec![kv("X-Trace", "1").with_description("Correlation id")],
                    content_type: ContentType::Multipart,
                    body: form,
                    ..Default::default()
                },
            )],
            top_order: vec![ItemId::new("a1")],
            settings: ProjectSettings::default(),
        };
        let yaml = openapi(&data, None, "Files", &[("HOST".into(), "https://files.test".into())]);
        let bundle = crate::import::parse(&yaml).expect("a document");
        let crate::import::ImportItem::Api { request, .. } = &bundle.items[0] else {
            panic!("expected an API");
        };
        assert_eq!(request.query[0].description, "Validate without saving");
        assert_eq!(request.headers[0].description, "Correlation id");
        let fields = form_fields(&request.body);
        assert_eq!(fields[0].description, "Avatar PNG");
        assert_eq!(fields[1].description, "Short bio");
    }

    /// F11: an API's written request_schema goes out in requestBody and imports back.
    #[test]
    fn request_schema_exports_and_imports_back() {
        let data = TreeData {
            folders: Vec::new(),
            apis: vec![api(
                "a1",
                "createUser",
                HttpRequest {
                    method: HttpMethod::Post,
                    uri: "{{HOST}}/users".into(),
                    content_type: ContentType::Json,
                    body: r#"{"email": "ann@acme.test"}"#.into(),
                    request_schema: Some(
                        r#"{"type":"object","required":["email"],"properties":{"email":{"type":"string","description":"Primary email"}}}"#.into(),
                    ),
                    ..Default::default()
                },
            )],
            top_order: vec![ItemId::new("a1")],
            settings: ProjectSettings::default(),
        };
        let yaml = openapi(&data, None, "Users", &[("HOST".into(), "https://users.test".into())]);
        let bundle = crate::import::parse(&yaml).expect("a document");
        let crate::import::ImportItem::Api { request, .. } = &bundle.items[0] else {
            panic!("expected an API");
        };
        let fields = crate::schema_docs::fields_of_schema(request.request_schema.as_deref().expect("request schema"))
            .expect("fields");
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].name, "email");
        assert!(fields[0].required);
        assert_eq!(fields[0].description, "Primary email");
    }

    #[test]
    fn binary_body_exports_and_imports_round_trip() {
        let data = TreeData {
            folders: Vec::new(),
            apis: vec![api(
                "a1",
                "uploadBinary",
                HttpRequest {
                    method: HttpMethod::Post,
                    uri: "{{HOST}}/upload".into(),
                    content_type: ContentType::Binary,
                    body: "file:///tmp/photo.png".into(),
                    ..Default::default()
                },
            )],
            top_order: vec![ItemId::new("a1")],
            settings: ProjectSettings::default(),
        };
        let yaml = openapi(&data, None, "Files", &[("HOST".into(), "https://files.test".into())]);
        let bundle = crate::import::parse(&yaml).expect("document");
        assert!(bundle.lost.is_empty());
        let crate::import::ImportItem::Api { request, .. } = &bundle.items[0] else {
            panic!("api");
        };
        assert_eq!(request.content_type, ContentType::Binary);
        assert_eq!(request.body, "file://");
        assert!(
            request
                .headers
                .iter()
                .any(|h| h.key == "Content-Type" && h.value == "image/png")
        );
    }

    #[test]
    fn device_code_flow_round_trips_through_openapi_without_leaking_private_key() {
        use crate::jwt_bearer::JwtAlgorithm;
        use crate::oauth::{ClientAuth, OAuth2};

        let oauth = Auth::from(OAuth2 {
            grant: Grant::DeviceCode,
            device_authorization_url: "https://id.test/device/code".into(),
            token_url: "https://id.test/token".into(),
            client_id: "device-cli".into(),
            client_auth: ClientAuth::PrivateKeyJwt,
            client_assertion_alg: JwtAlgorithm::ES256,
            client_private_key: "-----BEGIN PRIVATE KEY-----\nSECRET-OPENAPI\n-----END PRIVATE KEY-----".into(),
            client_key_id: "k1".into(),
            scope: "openid offline_access".into(),
            ..Default::default()
        });
        let mut data = shop();
        data.settings.auth = oauth;
        let yaml = openapi(&data, None, "Shop", &[]);
        assert!(!yaml.contains("SECRET-OPENAPI"));
        let bundle = crate::import::parse(&yaml).expect("document");
        assert_eq!(
            bundle.auth,
            Auth::from(OAuth2 {
                grant: Grant::DeviceCode,
                device_authorization_url: "https://id.test/device/code".into(),
                token_url: "https://id.test/token".into(),
                scope: "openid offline_access".into(),
                ..Default::default()
            })
        );
    }

    #[test]
    fn get_request_body_only_exports_when_present_and_non_graphql() {
        let mut disabled_form = Vec::new();
        let mut off = kv("q", "rust");
        off.enabled = false;
        disabled_form.push(off);
        let data = TreeData {
            folders: Vec::new(),
            apis: vec![
                api(
                    "a1",
                    "search",
                    HttpRequest {
                        method: HttpMethod::Get,
                        uri: "https://es.test/_search".into(),
                        content_type: ContentType::Json,
                        body: r#"{"query":{"match_all":{}}}"#.into(),
                        ..Default::default()
                    },
                ),
                api(
                    "a2",
                    "emptyFormGet",
                    HttpRequest {
                        method: HttpMethod::Get,
                        uri: "https://es.test/empty-form".into(),
                        content_type: ContentType::Form,
                        body: serde_json::to_string(&disabled_form).expect("json"),
                        ..Default::default()
                    },
                ),
                api(
                    "a3",
                    "emptyBinaryGet",
                    HttpRequest {
                        method: HttpMethod::Get,
                        uri: "https://es.test/empty-bin".into(),
                        content_type: ContentType::Binary,
                        ..Default::default()
                    },
                ),
                api(
                    "a4",
                    "graphqlGet",
                    HttpRequest {
                        method: HttpMethod::Get,
                        uri: "https://es.test/graphql".into(),
                        content_type: ContentType::GraphQl,
                        body: GraphQlBody {
                            query: "{ ping }".into(),
                            ..Default::default()
                        }
                        .to_body(),
                        ..Default::default()
                    },
                ),
            ],
            top_order: vec![
                ItemId::new("a1"),
                ItemId::new("a2"),
                ItemId::new("a3"),
                ItemId::new("a4"),
            ],
            settings: ProjectSettings::default(),
        };
        let doc: Value = serde_saphyr::from_str(&openapi(&data, None, "Search", &[])).expect("YAML");
        assert_eq!(
            doc["paths"]["/_search"]["get"]["requestBody"]["content"]["application/json"]["example"],
            json!({"query": {"match_all": {}}})
        );
        assert!(doc["paths"]["/empty-form"]["get"].get("requestBody").is_none());
        assert!(doc["paths"]["/empty-bin"]["get"].get("requestBody").is_none());
        assert!(doc["paths"]["/graphql"]["get"].get("requestBody").is_none());
    }

    #[test]
    fn deprecated_status_and_custom_tags_export_and_fallback_to_folder() {
        let mut tagged = api(
            "a1",
            "Legacy List",
            HttpRequest {
                method: HttpMethod::Get,
                uri: "https://api.test/items".into(),
                status: crate::model::ApiStatus::Deprecated,
                tags: vec!["Catalog".into(), "Public".into()],
                ..Default::default()
            },
        );
        tagged.collection = "c".into();
        let mut fallback = api(
            "a2",
            "Create Item",
            HttpRequest {
                method: HttpMethod::Post,
                uri: "https://api.test/items".into(),
                status: crate::model::ApiStatus::Released,
                ..Default::default()
            },
        );
        fallback.collection = "c".into();
        let folder = Folder {
            id: ItemId::new("f1"),
            collection: "c".into(),
            name: "ItemsFolder".into(),
            children: vec![ItemId::new("a1"), ItemId::new("a2")],
            ..Default::default()
        };
        let data = TreeData {
            folders: vec![folder],
            apis: vec![tagged, fallback],
            top_order: vec![ItemId::new("f1")],
            settings: ProjectSettings::default(),
        };
        let yaml = openapi(&data, None, "Catalog API", &[]);
        let doc: Value = serde_saphyr::from_str(&yaml).expect("YAML");
        let get_op = &doc["paths"]["/items"]["get"];
        assert_eq!(get_op["deprecated"], json!(true));
        assert_eq!(get_op["tags"], json!(["Catalog", "Public"]));

        let post_op = &doc["paths"]["/items"]["post"];
        assert!(post_op.get("deprecated").is_none());
        assert_eq!(post_op["tags"], json!(["ItemsFolder"]));
    }

    #[test]
    fn shared_schemas_export_to_components_schemas_and_round_trip() {
        let mut settings = ProjectSettings::default();
        settings.schemas.insert(
            "User".into(),
            crate::schemas::SharedSchema {
                description: "Account model".into(),
                schema: r#"{"type":"object","required":["id"],"properties":{"id":{"type":"integer"}}}"#.into(),
            },
        );
        settings.schemas.insert(
            "TreeNode".into(),
            crate::schemas::SharedSchema {
                description: String::new(),
                schema: r##"{"type":"object","properties":{"children":{"type":"array","items":{"$ref":"#/components/schemas/TreeNode"}}}}"##.into(),
            },
        );
        let data = TreeData {
            folders: Vec::new(),
            apis: vec![api(
                "a1",
                "createUser",
                HttpRequest {
                    method: HttpMethod::Post,
                    uri: "https://users.test/users".into(),
                    content_type: ContentType::Json,
                    request_schema: Some(r##"{"$ref":"#/components/schemas/User"}"##.into()),
                    assertions: vec![crate::assertions::Assertion {
                        enabled: true,
                        subject: crate::assertions::Subject::Schema,
                        expected: r##"{"$ref":"#/components/schemas/TreeNode"}"##.into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            )],
            top_order: vec![ItemId::new("a1")],
            settings,
        };

        let yaml = openapi(&data, None, "Users", &[]);
        let doc: Value = serde_saphyr::from_str(&yaml).expect("YAML");
        assert!(doc["components"]["schemas"]["User"].is_object());
        assert_eq!(doc["components"]["schemas"]["User"]["description"], "Account model");
        assert_eq!(
            doc["paths"]["/users"]["post"]["requestBody"]["content"]["application/json"]["schema"]["$ref"],
            "#/components/schemas/User"
        );
        assert_eq!(
            doc["paths"]["/users"]["post"]["responses"]["200"]["content"]["application/json"]["schema"]["$ref"],
            "#/components/schemas/TreeNode"
        );

        let bundle = crate::import::parse(&yaml).expect("re-import");
        assert_eq!(bundle.schemas.len(), 2);
        assert!(bundle.schemas.contains_key("User"));
        assert!(
            bundle.schemas["TreeNode"]
                .schema
                .contains("#/components/schemas/TreeNode")
        );
    }
}
