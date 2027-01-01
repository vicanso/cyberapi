//! G2 / R8: a project answering as a mock server would, from its APIs'
//! examples (F3) or response JSON Schema with built-in Faker data. A request
//! is matched to an API by its method and its path — the API's address without
//! its prefix variable, scheme, host and query; a segment written `{{id}}`,
//! `:id` or `{id}` matches any — the more fixed segments the better. Examples
//! can carry `[k=v]` / `[header:k=v]` / `[body:a.b=v]` conditions, or be
//! picked by `x-mock-example`; callers can also force schema generation
//! (`x-mock-dynamic: true`), override status (`x-mock-status`), or simulate
//! latency (`x-mock-delay`). Every answer lets any origin read it, and a CORS
//! preflight is answered, so a page being built can call it.

use crate::ItemId;
use crate::assertions::{Assertion, Subject};
use crate::model::{Example, HttpMethod, split_env_prefix};
use crate::schema_docs;
use crate::tree::TreeData;
use serde_json::{Value, json};

/// The header that picks an example by its name.
pub const EXAMPLE_HEADER: &str = "x-mock-example";
/// Overrides the HTTP status code of a matched mock response (`100..=599`).
pub const STATUS_HEADER: &str = "x-mock-status";
/// Overrides simulated response latency in milliseconds (`0..=MAX_MOCK_DELAY_MS`).
pub const DELAY_HEADER: &str = "x-mock-delay";
/// Forces generating a dynamic response from the API's response JSON Schema.
pub const DYNAMIC_HEADER: &str = "x-mock-dynamic";
/// Upper bound for simulated mock latency on the local desktop server.
pub const MAX_MOCK_DELAY_MS: u64 = 10_000;

/// Summary counts of a project's mock coverage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MockCounts {
    pub apis: usize,
    pub with_examples: usize,
    pub with_schema: usize,
    pub answering: usize,
}

/// Incoming request properties used to match and synthesize a mock response.
#[derive(Clone, Debug, Default)]
pub struct MockRequest<'a> {
    pub method: &'a str,
    pub path: &'a str,
    pub query: Option<&'a str>,
    pub headers: &'a [(String, String)],
    pub body: &'a [u8],
    pub seed: u64,
    pub default_delay_ms: u64,
}

/// What answers where.
#[derive(Clone, Debug, Default)]
pub struct Routes {
    routes: Vec<Route>,
    schemas: std::collections::BTreeMap<String, crate::schemas::SharedSchema>,
}

#[derive(Clone, Debug)]
struct Route {
    api: ItemId,
    name: String,
    method: HttpMethod,
    /// `None` for one that matches any segment.
    segments: Vec<Option<String>>,
    examples: Vec<Example>,
    response_schema: Option<String>,
}

/// How a request is answered: what to send, simulated delay, source kind, and for the log, which API.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// The API that answered, by name.
    pub api: Option<String>,
    pub delay_ms: u64,
    pub source: Option<&'static str>,
}

/// A request the server answered, for its log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heard {
    /// Milliseconds since the epoch.
    pub at: i64,
    pub method: String,
    pub path: String,
    pub status: u16,
    pub api: Option<String>,
    pub delay_ms: u64,
    pub source: Option<String>,
}

/// The path an API's address asks for, without its prefix variable,
/// scheme, host, query and fragment.
fn path_of(uri: &str) -> String {
    let (_, rest) = split_env_prefix(uri.trim());
    let rest = match rest.split_once("://") {
        Some((_, after)) => after.find('/').map_or("/", |at| &after[at..]),
        None => rest,
    };
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    format!("/{}", rest.trim_start_matches('/'))
}

fn segments(path: &str) -> Vec<&str> {
    path.split('/').filter(|segment| !segment.is_empty()).collect()
}

fn wildcard(segment: &str) -> bool {
    segment.contains("{{") || segment.starts_with(':') || (segment.starts_with('{') && segment.ends_with('}'))
}

fn route_response_schema(assertions: &[Assertion]) -> Option<String> {
    assertions
        .iter()
        .filter(|assertion| assertion.subject == Subject::Schema && !assertion.expected.trim().is_empty())
        .max_by_key(|assertion| assertion.enabled)
        .map(|assertion| assertion.expected.clone())
}

impl Routes {
    /// The project's HTTP APIs; a gRPC call or a WebSocket answers none.
    pub fn of(data: &TreeData) -> Self {
        Self {
            routes: data
                .apis
                .iter()
                .filter(|api| !matches!(api.request.method, HttpMethod::Grpc | HttpMethod::WebSocket))
                .map(|api| Route {
                    api: api.id.clone(),
                    name: api.name.clone(),
                    method: api.request.method,
                    segments: segments(&path_of(&api.request.uri))
                        .into_iter()
                        .map(|segment| (!wildcard(segment)).then(|| segment.to_string()))
                        .collect(),
                    examples: api.request.examples.clone(),
                    response_schema: route_response_schema(&api.request.assertions),
                })
                .collect(),
            schemas: data.settings.schemas.clone(),
        }
    }

    /// How many APIs answer, and how many of them have an example or response schema.
    pub fn count(&self) -> (usize, usize) {
        let counts = self.counts_detail();
        (counts.apis, counts.answering)
    }

    /// Detailed breakdown of APIs with saved examples vs response schemas.
    pub fn counts_detail(&self) -> MockCounts {
        let mut counts = MockCounts {
            apis: self.routes.len(),
            ..Default::default()
        };
        for route in &self.routes {
            let has_examples = !route.examples.is_empty();
            let has_schema = route.response_schema.is_some();
            if has_examples {
                counts.with_examples += 1;
            }
            if has_schema {
                counts.with_schema += 1;
            }
            if has_examples || has_schema {
                counts.answering += 1;
            }
        }
        counts
    }

    /// The answer to `method` `path` (its query left on or not); `wanted`
    /// names an example; `preflight_headers`, what a CORS preflight asks to send.
    pub fn answer(&self, method: &str, path: &str, wanted: Option<&str>, preflight_headers: Option<&str>) -> Answer {
        let mut headers = Vec::new();
        if let Some(wanted) = wanted {
            headers.push((EXAMPLE_HEADER.to_string(), wanted.to_string()));
        }
        if let Some(asked) = preflight_headers {
            headers.push(("access-control-request-method".to_string(), "GET".to_string()));
            headers.push(("access-control-request-headers".to_string(), asked.to_string()));
        }
        self.respond(&MockRequest {
            method,
            path,
            query: None,
            headers: &headers,
            body: &[],
            seed: 1,
            default_delay_ms: 0,
        })
    }

    /// Full R8 response resolution supporting schema/faker fallback, conditional
    /// examples, status overrides, and simulated latency.
    pub fn respond(&self, req: &MockRequest<'_>) -> Answer {
        let preflight = header_value(req.headers, "access-control-request-method")
            .is_some()
            .then(|| header_value(req.headers, "access-control-request-headers").unwrap_or_default());
        if req.method.eq_ignore_ascii_case("OPTIONS") && preflight.is_some() {
            return preflight_answer(preflight.unwrap_or_default());
        }

        let (raw_path, inline_query) = split_path_query(req.path);
        let query_str = req.query.filter(|q| !q.is_empty()).unwrap_or(inline_query);
        let query_pairs: Vec<(String, String)> =
            url::form_urlencoded::parse(query_str.as_bytes()).into_owned().collect();

        let wanted = header_value(req.headers, EXAMPLE_HEADER)
            .or_else(|| query_value(&query_pairs, "_mock_example"))
            .map(str::trim)
            .filter(|name| !name.is_empty());
        let force_dynamic = is_truthy(header_value(req.headers, DYNAMIC_HEADER))
            || wanted.is_some_and(|name| name.eq_ignore_ascii_case("@schema"));
        let status_override = header_value(req.headers, STATUS_HEADER)
            .or_else(|| query_value(&query_pairs, "_mock_status"))
            .and_then(parse_status);
        let delay_ms = header_value(req.headers, DELAY_HEADER)
            .or_else(|| query_value(&query_pairs, "_mock_delay"))
            .and_then(|raw| raw.trim().parse::<u64>().ok())
            .unwrap_or(req.default_delay_ms)
            .min(MAX_MOCK_DELAY_MS);

        let asked = segments(raw_path);
        let found: Vec<&Route> = self
            .routes
            .iter()
            .filter(|route| route_matches(route, &asked))
            .collect();
        let Some(route) = found
            .iter()
            .filter(|route| route.method.as_str().eq_ignore_ascii_case(req.method))
            .max_by_key(|route| fixed_count(route))
        else {
            if found.is_empty() {
                return error_answer(
                    404,
                    format!("no API of the project answers {} {raw_path}", req.method),
                    None,
                    0,
                );
            }
            let mut allowed: Vec<&str> = found.iter().map(|route| route.method.as_str()).collect();
            allowed.dedup();
            let mut answer = error_answer(405, format!("{raw_path} is not answered to {}", req.method), None, 0);
            answer.headers.push(("Allow".into(), allowed.join(", ")));
            return answer;
        };

        let body_json = (!req.body.is_empty() && !force_dynamic && wanted.is_none())
            .then(|| serde_json::from_slice::<Value>(req.body).ok())
            .flatten();

        if force_dynamic {
            return schema_answer(route, &self.schemas, req.seed, status_override, delay_ms);
        }

        if let Some(name) = wanted {
            let picked = route.examples.iter().find(|example| {
                let (base, _) = parse_example_name(&example.name);
                example.name.trim().eq_ignore_ascii_case(name) || base.eq_ignore_ascii_case(name)
            });
            return match picked {
                Some(example) => example_answer(route, example, status_override, delay_ms),
                None => error_answer(
                    404,
                    format!("{} has no example named {name:?}", route.name),
                    Some(route.name.clone()),
                    delay_ms,
                ),
            };
        }

        if let Some(example) = pick_example(route, &query_pairs, req.headers, body_json.as_ref()) {
            return example_answer(route, example, status_override, delay_ms);
        }
        if route.response_schema.is_some() {
            return schema_answer(route, &self.schemas, req.seed, status_override, delay_ms);
        }
        if let Some(status) = status_override {
            return Answer {
                status,
                headers: cors(vec![
                    ("Content-Type".into(), "application/json".into()),
                    ("X-CyberAPI-Mock".into(), "status".into()),
                ]),
                body: crate::format::json(&json!({ "status": status, "mock": true })).into_bytes(),
                api: Some(route.name.clone()),
                delay_ms,
                source: Some("status"),
            };
        }
        error_answer(
            404,
            format!(
                "{} has no example or response schema to answer with: keep one from its history or set a response schema",
                route.name
            ),
            Some(route.name.clone()),
            delay_ms,
        )
    }

    /// The API that answers, for tests and the log.
    pub fn api_of(&self, method: &str, path: &str) -> Option<&ItemId> {
        let asked = segments(path);
        self.routes
            .iter()
            .filter(|route| route.method.as_str().eq_ignore_ascii_case(method))
            .filter(|route| route_matches(route, &asked))
            .max_by_key(|route| fixed_count(route))
            .map(|route| &route.api)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Condition<'a> {
    Query(&'a str, &'a str),
    Header(&'a str, &'a str),
    Body(&'a str, &'a str),
}

fn cors(mut headers: Vec<(String, String)>) -> Vec<(String, String)> {
    headers.push(("Access-Control-Allow-Origin".into(), "*".into()));
    headers.push(("Access-Control-Expose-Headers".into(), "*".into()));
    headers
}

fn preflight_answer(asked_headers: &str) -> Answer {
    let mut headers = vec![
        (
            "Access-Control-Allow-Methods".into(),
            "GET, POST, PUT, PATCH, DELETE, HEAD, OPTIONS".into(),
        ),
        ("Access-Control-Max-Age".into(), "600".into()),
    ];
    if !asked_headers.is_empty() {
        headers.push(("Access-Control-Allow-Headers".into(), asked_headers.to_string()));
    }
    Answer {
        status: 204,
        headers: cors(headers),
        body: Vec::new(),
        api: None,
        delay_ms: 0,
        source: None,
    }
}

fn error_answer(status: u16, error: String, api: Option<String>, delay_ms: u64) -> Answer {
    Answer {
        status,
        headers: cors(vec![("Content-Type".into(), "application/json".into())]),
        body: crate::format::json(&json!({ "error": error })).into_bytes(),
        api,
        delay_ms,
        source: None,
    }
}

fn example_answer(route: &Route, example: &Example, status_override: Option<u16>, delay_ms: u64) -> Answer {
    // What the server sent about its body as it came, when, and who it
    // was, is not this one's.
    const DROPPED: [&str; 7] = [
        "content-length",
        "content-encoding",
        "transfer-encoding",
        "connection",
        "keep-alive",
        "date",
        "server",
    ];
    let mut headers: Vec<(String, String)> = example
        .headers
        .iter()
        .filter(|(name, _)| !DROPPED.contains(&name.to_ascii_lowercase().as_str()))
        .filter(|(name, _)| !name.to_ascii_lowercase().starts_with("access-control-"))
        .cloned()
        .collect();
    if example.content_type().is_none() {
        let kind = match serde_json::from_str::<Value>(&example.body) {
            Ok(_) => "application/json",
            Err(_) => "text/plain; charset=utf-8",
        };
        headers.push(("Content-Type".into(), kind.into()));
    }
    headers.push(("X-CyberAPI-Mock".into(), "example".into()));
    Answer {
        status: status_override.unwrap_or(example.status),
        headers: cors(headers),
        body: example.body.clone().into_bytes(),
        api: Some(route.name.clone()),
        delay_ms,
        source: Some("example"),
    }
}

fn schema_answer(
    route: &Route,
    schemas: &std::collections::BTreeMap<String, crate::schemas::SharedSchema>,
    seed: u64,
    status_override: Option<u16>,
    delay_ms: u64,
) -> Answer {
    let Some(schema) = &route.response_schema else {
        return error_answer(
            404,
            format!("{} has no response schema to generate from", route.name),
            Some(route.name.clone()),
            delay_ms,
        );
    };
    match schema_docs::mock_of_schema_with_schemas(schema, seed, schemas) {
        Ok(value) => Answer {
            status: status_override.unwrap_or(200),
            headers: cors(vec![
                ("Content-Type".into(), "application/json".into()),
                ("X-CyberAPI-Mock".into(), "schema".into()),
            ]),
            body: crate::format::json(&value).into_bytes(),
            api: Some(route.name.clone()),
            delay_ms,
            source: Some("schema"),
        },
        Err(why) => error_answer(
            500,
            format!("{} has an invalid response schema: {why}", route.name),
            Some(route.name.clone()),
            delay_ms,
        ),
    }
}

fn route_matches(route: &Route, asked: &[&str]) -> bool {
    route.segments.len() == asked.len()
        && route
            .segments
            .iter()
            .zip(asked)
            .all(|(segment, asked)| segment.as_deref().is_none_or(|fixed| fixed == *asked))
}

fn fixed_count(route: &Route) -> usize {
    route.segments.iter().filter(|segment| segment.is_some()).count()
}

fn split_path_query(path: &str) -> (&str, &str) {
    let without_frag = path.split('#').next().unwrap_or_default();
    match without_frag.split_once('?') {
        Some((path, query)) => (path, query),
        None => (without_frag, ""),
    }
}

fn header_value<'a>(headers: &'a [(String, String)], target: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(target))
        .map(|(_, value)| value.as_str())
}

fn query_value<'a>(pairs: &'a [(String, String)], target: &str) -> Option<&'a str> {
    pairs
        .iter()
        .find(|(name, _)| name == target)
        .map(|(_, value)| value.as_str())
}

fn is_truthy(value: Option<&str>) -> bool {
    value.is_some_and(|raw| matches!(raw.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

fn parse_status(raw: &str) -> Option<u16> {
    let code = raw.trim().parse::<u16>().ok()?;
    (100..=599).contains(&code).then_some(code)
}

fn parse_example_name(name: &str) -> (&str, Vec<Condition<'_>>) {
    let trimmed = name.trim();
    let Some(without_end) = trimmed.strip_suffix(']') else {
        return (trimmed, Vec::new());
    };
    let Some((base, conds_raw)) = without_end.rsplit_once('[') else {
        return (trimmed, Vec::new());
    };
    let parts: Vec<&str> = conds_raw.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return (trimmed, Vec::new());
    }
    let mut parsed = Vec::with_capacity(parts.len());
    for part in parts {
        let Some((lhs, rhs)) = part.split_once('=') else {
            return (trimmed, Vec::new());
        };
        let lhs = lhs.trim();
        let rhs = rhs.trim();
        if lhs.is_empty() {
            return (trimmed, Vec::new());
        }
        let cond = if let Some(key) = lhs.strip_prefix("header:") {
            Condition::Header(key.trim(), rhs)
        } else if let Some(path) = lhs.strip_prefix("body:") {
            Condition::Body(path.trim(), rhs)
        } else if let Some(key) = lhs.strip_prefix("query:") {
            Condition::Query(key.trim(), rhs)
        } else {
            Condition::Query(lhs, rhs)
        };
        parsed.push(cond);
    }
    (base.trim(), parsed)
}

fn pick_example<'a>(
    route: &'a Route,
    query: &[(String, String)],
    headers: &[(String, String)],
    body_json: Option<&Value>,
) -> Option<&'a Example> {
    let mut first_unconditional = None;
    for example in &route.examples {
        let (_, conds) = parse_example_name(&example.name);
        if conds.is_empty() {
            if first_unconditional.is_none() {
                first_unconditional = Some(example);
            }
            continue;
        }
        if conds
            .iter()
            .all(|cond| condition_matches(cond, query, headers, body_json))
        {
            return Some(example);
        }
    }
    first_unconditional.or_else(|| route.examples.first())
}

fn condition_matches(
    cond: &Condition<'_>,
    query: &[(String, String)],
    headers: &[(String, String)],
    body_json: Option<&Value>,
) -> bool {
    match cond {
        Condition::Query(k, v) => query.iter().any(|(qk, qv)| qk == k && qv == v),
        Condition::Header(k, v) => header_value(headers, k).is_some_and(|hv| hv.trim() == *v),
        Condition::Body(path, v) => body_json.is_some_and(|doc| json_path_eq(doc, path, v)),
    }
}

fn json_path_eq(doc: &Value, path: &str, expected: &str) -> bool {
    let mut cur = doc;
    for segment in path.split('.').filter(|s| !s.is_empty()) {
        cur = match cur {
            Value::Object(map) => match map.get(segment) {
                Some(next) => next,
                None => return false,
            },
            Value::Array(items) => match segment.parse::<usize>().ok().and_then(|idx| items.get(idx)) {
                Some(next) => next,
                None => return false,
            },
            _ => return false,
        };
    }
    match cur {
        Value::String(s) => s == expected,
        Value::Number(n) => n.to_string() == expected,
        Value::Bool(b) => (if *b { "true" } else { "false" }) == expected,
        Value::Null => expected == "null",
        Value::Array(_) | Value::Object(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ApiSetting, HttpRequest};
    use pretty_assertions::assert_eq;

    fn api(id: &str, method: HttpMethod, uri: &str, examples: Vec<Example>) -> ApiSetting {
        ApiSetting {
            id: ItemId::new(id),
            name: id.into(),
            request: HttpRequest {
                method,
                uri: uri.into(),
                examples,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn example(name: &str, status: u16, body: &str) -> Example {
        Example {
            name: name.into(),
            status,
            headers: vec![
                ("content-length".into(), "999".into()),
                ("Date".into(), "Tue, 27 Oct 2026 14:07:06 GMT".into()),
                ("x-trace".into(), "t".into()),
            ],
            body: body.into(),
        }
    }

    fn routes() -> Routes {
        Routes::of(&TreeData {
            apis: vec![
                api(
                    "user",
                    HttpMethod::Get,
                    "{{HOST}}/users/{{value(id)}}",
                    vec![example("ok", 200, r#"{"id":1}"#), example("missing", 404, "no")],
                ),
                api(
                    "me",
                    HttpMethod::Get,
                    "https://api.test/users/me?x=1",
                    vec![example("me", 200, "me")],
                ),
                api("make", HttpMethod::Post, "/users", Vec::new()),
                api("call", HttpMethod::Grpc, "localhost:50051", Vec::new()),
            ],
            ..Default::default()
        })
    }

    #[test]
    fn a_request_finds_its_api_by_method_and_path() {
        let routes = routes();
        assert_eq!(routes.count(), (3, 2), "a gRPC call answers none");
        assert_eq!(routes.api_of("GET", "/users/7"), Some(&ItemId::new("user")));
        assert_eq!(
            routes.api_of("GET", "/users/me"),
            Some(&ItemId::new("me")),
            "the more fixed"
        );
        assert_eq!(routes.api_of("get", "/users/me/"), Some(&ItemId::new("me")));
        assert_eq!(routes.api_of("POST", "/users"), Some(&ItemId::new("make")));
        assert_eq!(routes.api_of("GET", "/orders"), None);
    }

    #[test]
    fn it_answers_with_an_example() {
        let routes = routes();
        let answer = routes.answer("GET", "/users/7?verbose=1", None, None);
        assert_eq!(answer.status, 200);
        assert_eq!(answer.body, br#"{"id":1}"#);
        assert_eq!(answer.api.as_deref(), Some("user"));
        assert!(answer.headers.contains(&("x-trace".into(), "t".into())));
        assert!(
            answer
                .headers
                .contains(&("Content-Type".into(), "application/json".into()))
        );
        assert!(
            !answer
                .headers
                .iter()
                .any(|(name, _)| name == "content-length" || name == "Date"),
            "not this answer's"
        );
        assert!(
            answer
                .headers
                .contains(&("Access-Control-Allow-Origin".into(), "*".into()))
        );

        let picked = routes.answer("GET", "/users/7", Some("Missing"), None);
        assert_eq!((picked.status, picked.body.as_slice()), (404, b"no".as_slice()));
        let text = routes.answer("GET", "/users/me", None, None);
        assert!(
            text.headers
                .contains(&("Content-Type".into(), "text/plain; charset=utf-8".into()))
        );
    }

    #[test]
    fn what_cannot_be_answered_says_why() {
        let routes = routes();
        let none = routes.answer("GET", "/orders", None, None);
        assert_eq!(none.status, 404);
        assert!(String::from_utf8_lossy(&none.body).contains("no API of the project answers GET /orders"));
        let no_example = routes.answer("POST", "/users", None, None);
        assert_eq!((no_example.status, no_example.api.as_deref()), (404, Some("make")));
        assert!(String::from_utf8_lossy(&no_example.body).contains("no example"));
        let wrong = routes.answer("DELETE", "/users", None, None);
        assert_eq!(wrong.status, 405);
        assert!(wrong.headers.contains(&("Allow".into(), "POST".into())));
        let unnamed = routes.answer("GET", "/users/7", Some("other"), None);
        let said: serde_json::Value = serde_json::from_slice(&unnamed.body).expect("JSON");
        assert_eq!(said["error"], "user has no example named \"other\"");
    }

    #[test]
    fn a_preflight_is_answered() {
        let answer = routes().answer("OPTIONS", "/users/7", None, Some("content-type, x-token"));
        assert_eq!(answer.status, 204);
        assert!(
            answer
                .headers
                .contains(&("Access-Control-Allow-Headers".into(), "content-type, x-token".into()))
        );
        assert!(
            answer
                .headers
                .contains(&("Access-Control-Allow-Origin".into(), "*".into()))
        );
    }

    #[test]
    fn schema_fallback_and_dynamic_override_generate_json() {
        let schema = json!({
            "type": "object",
            "properties": {
                "id": { "type": "string" },
                "email": { "type": "string" },
                "age": { "type": "integer", "minimum": 18, "maximum": 60 }
            }
        })
        .to_string();
        let tree = TreeData {
            apis: vec![
                ApiSetting {
                    id: ItemId::new("schema_only"),
                    name: "schema_only".into(),
                    request: HttpRequest {
                        method: HttpMethod::Get,
                        uri: "/profiles".into(),
                        assertions: vec![Assertion {
                            enabled: true,
                            subject: Subject::Schema,
                            expected: schema.clone(),
                            ..Default::default()
                        }],
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ApiSetting {
                    id: ItemId::new("both"),
                    name: "both".into(),
                    request: HttpRequest {
                        method: HttpMethod::Get,
                        uri: "/both".into(),
                        examples: vec![example("static", 200, r#"{"static":true}"#)],
                        assertions: vec![Assertion {
                            enabled: true,
                            subject: Subject::Schema,
                            expected: schema,
                            ..Default::default()
                        }],
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let routes = Routes::of(&tree);
        assert_eq!(
            routes.counts_detail(),
            MockCounts {
                apis: 2,
                with_examples: 1,
                with_schema: 2,
                answering: 2,
            }
        );

        let fallback = routes.respond(&MockRequest {
            method: "GET",
            path: "/profiles",
            seed: 42,
            ..Default::default()
        });
        assert_eq!(fallback.status, 200);
        assert_eq!(fallback.source, Some("schema"));
        assert!(fallback.headers.contains(&("X-CyberAPI-Mock".into(), "schema".into())));
        let parsed: Value = serde_json::from_slice(&fallback.body).expect("json");
        assert!(parsed["email"].as_str().unwrap_or_default().contains('@'));

        let dyn_headers = vec![(DYNAMIC_HEADER.into(), "true".into())];
        let forced = routes.respond(&MockRequest {
            method: "GET",
            path: "/both",
            headers: &dyn_headers,
            seed: 7,
            ..Default::default()
        });
        assert_eq!(forced.source, Some("schema"));
        let forced_json: Value = serde_json::from_slice(&forced.body).expect("json");
        assert!(forced_json.get("email").is_some());

        let at_schema = routes.respond(&MockRequest {
            method: "GET",
            path: "/both?_mock_example=@schema",
            seed: 9,
            ..Default::default()
        });
        assert_eq!(at_schema.source, Some("schema"));
    }

    #[test]
    fn conditional_examples_match_query_header_body_and_fallback() {
        let tree = TreeData {
            apis: vec![ApiSetting {
                id: ItemId::new("orders"),
                name: "orders".into(),
                request: HttpRequest {
                    method: HttpMethod::Post,
                    uri: "/orders".into(),
                    examples: vec![
                        example("default", 200, r#"{"kind":"default"}"#),
                        example(
                            "vip [header:x-role=admin, body:user.tier=vip]",
                            200,
                            r#"{"kind":"vip"}"#,
                        ),
                        example("paid [status=paid]", 200, r#"{"kind":"paid"}"#),
                        example("not found [id=0]", 404, r#"{"kind":"missing"}"#),
                    ],
                    ..Default::default()
                },
                ..Default::default()
            }],
            ..Default::default()
        };
        let routes = Routes::of(&tree);

        let paid = routes.respond(&MockRequest {
            method: "POST",
            path: "/orders?status=paid",
            ..Default::default()
        });
        assert_eq!(paid.body, br#"{"kind":"paid"}"#);

        let headers = vec![("X-Role".into(), "admin".into())];
        let vip = routes.respond(&MockRequest {
            method: "POST",
            path: "/orders?status=paid",
            headers: &headers,
            body: br#"{"user":{"tier":"vip"}}"#,
            ..Default::default()
        });
        assert_eq!(vip.body, br#"{"kind":"vip"}"#);

        let fallback = routes.respond(&MockRequest {
            method: "POST",
            path: "/orders?status=pending",
            ..Default::default()
        });
        assert_eq!(fallback.body, br#"{"kind":"default"}"#);

        // Explicit header matches base name before `[...]`
        let by_base = vec![(EXAMPLE_HEADER.into(), "not found".into())];
        let picked = routes.respond(&MockRequest {
            method: "POST",
            path: "/orders",
            headers: &by_base,
            ..Default::default()
        });
        assert_eq!(picked.status, 404);
        assert_eq!(picked.body, br#"{"kind":"missing"}"#);
    }

    #[test]
    fn status_and_delay_overrides_clamp_and_apply() {
        let mut r = routes();
        let headers = vec![
            (STATUS_HEADER.into(), "503".into()),
            (DELAY_HEADER.into(), "99999".into()),
        ];
        let ans = r.respond(&MockRequest {
            method: "GET",
            path: "/users/1",
            headers: &headers,
            default_delay_ms: 50,
            ..Default::default()
        });
        assert_eq!(ans.status, 503);
        assert_eq!(ans.delay_ms, MAX_MOCK_DELAY_MS);

        let by_query = r.respond(&MockRequest {
            method: "POST",
            path: "/users?_mock_status=202&_mock_delay=250",
            default_delay_ms: 50,
            ..Default::default()
        });
        assert_eq!(by_query.status, 202);
        assert_eq!(by_query.delay_ms, 250);
        assert_eq!(by_query.source, Some("status"));

        let default_delayed = r.respond(&MockRequest {
            method: "GET",
            path: "/users/1",
            default_delay_ms: 180,
            ..Default::default()
        });
        assert_eq!(default_delayed.delay_ms, 180);

        // Preflight stays immediate and untouched
        let pre = r.answer("OPTIONS", "/users/1", None, Some("x-token"));
        assert_eq!(pre.delay_ms, 0);
        let _ = &mut r;
    }

    #[test]
    fn schema_mock_resolves_shared_component_ref_and_cycles() {
        let mut settings = crate::model::ProjectSettings::default();
        settings.schemas.insert(
            "User".into(),
            crate::schemas::SharedSchema {
                description: "User".into(),
                schema: r##"{"type":"object","required":["id","email","tree"],"properties":{"id":{"type":"string","format":"uuid"},"email":{"type":"string","format":"email"},"tree":{"$ref":"#/components/schemas/TreeNode"}}}"##.into(),
            },
        );
        settings.schemas.insert(
            "TreeNode".into(),
            crate::schemas::SharedSchema {
                description: "Tree".into(),
                schema: r##"{"type":"object","required":["name","children"],"properties":{"name":{"type":"string"},"children":{"type":"array","items":{"$ref":"#/components/schemas/TreeNode"}}}}"##.into(),
            },
        );
        let tree = TreeData {
            settings: settings.clone(),
            apis: vec![ApiSetting {
                id: ItemId::new("a1"),
                collection: crate::CollectionId::new("c1"),
                name: "Get User".into(),
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: "https://api.test/user".into(),
                    assertions: vec![Assertion {
                        enabled: true,
                        subject: Subject::Schema,
                        expected: r##"{"$ref":"#/components/schemas/User"}"##.into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                ..Default::default()
            }],
            top_order: vec![ItemId::new("a1")],
            ..Default::default()
        };
        let routes = Routes::of(&tree);
        let answer = routes.respond(&MockRequest {
            method: "GET",
            path: "/user",
            query: Some("_mock_example=@schema"),
            seed: 7,
            ..Default::default()
        });
        assert_eq!(answer.status, 200);
        assert_eq!(answer.source, Some("schema"));
        let body: Value = serde_json::from_slice(&answer.body).expect("json body");
        assert!(body["email"].as_str().expect("email").contains('@'));
        let validator =
            crate::schema_cache::validator_with_schemas(r##"{"$ref":"#/components/schemas/User"}"##, &settings.schemas)
                .expect("validator");
        assert!(validator.is_valid(&body), "generated mock invalid: {body}");
    }
}
