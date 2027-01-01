use super::*;
use crate::auth::{Auth, KeyPlace};
use crate::model::KvParam;
use crate::response::{HeaderSource, SENT_BODY_LIMIT};
use crate::template::NoFiles;
use crate::{CollectionId, VariableId};
use pretty_assertions::assert_eq;

fn variable(category: VariableCategory, name: &str, value: &str, enabled: bool) -> Variable {
    Variable {
        id: VariableId::new(name),
        collection: CollectionId::new("c"),
        category,
        name: name.into(),
        value: value.into(),
        enabled,
        environment: None,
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

struct OneFile;

impl FileReader for OneFile {
    fn read(&self, file: &str, _: Option<template::BaseDir>) -> Result<Vec<u8>, String> {
        match file {
            "/home/me/a.png" => Ok(vec![1, 2, 3]),
            _ => Err("missing".into()),
        }
    }
}

fn prepare_with(request: &HttpRequest, variables: &[Variable]) -> Result<PreparedRequest, PrepareError> {
    prepare_inheriting(request, variables, &Inherited::default())
}

fn prepare_inheriting(
    request: &HttpRequest,
    variables: &[Variable],
    inherited: &Inherited,
) -> Result<PreparedRequest, PrepareError> {
    prepare(
        request,
        &Context {
            variables,
            template: &Inputs {
                now: 7,
                ..Default::default()
            },
            files: &OneFile,
            user_agent: "CyberAPI/test",
            timeouts: Timeouts::default(),
            accept_invalid_certs: false,
            http_version: HttpVersion::Auto,
            proxy: &ProxyPrefs::default(),
            boundary: "XYZ",
            inherited,
            environment: None,
            host_mappings: &[],
        },
    )
}

#[test]
fn json_is_formatted_with_its_templates_as_written() {
    let body =
        "{\"z\":1,\n// a note\n\"a\":{{value(x)}},\"c\":\"id-{{get(01J, token)}}\",\"q\":\"say \\\"{{hi}}\\\"\"}";
    assert_eq!(
        format_json(body),
        Ok("{\n    \"z\": 1,\n    \"a\": {{value(x)}},\n    \"c\": \"id-{{get(01J, token)}}\",\n    \"q\": \"say \\\"{{hi}}\\\"\"\n}".to_string())
    );
    assert!(format_json("{\"a\": 1 \"b\": 2}").is_err());
}

#[test]
fn a_json_body_s_problem_is_placed_where_the_editor_shows_it() {
    // Comments and templates are what they become: this parses.
    let fine = "{\n  // the tenant\n  \"a\": {{value(id)}},\n  \"b\": \"{{get(01J, token)}}\"\n}";
    assert_eq!(json_problem(fine), None);
    assert_eq!(json_problem("  "), None);
    // A comma missing on line 4, counted with the comment line in.
    let broken = "{\n  // the tenant\n  \"a\": 1\n  \"b\": 2\n}";
    let problem = json_problem(broken).expect("a problem");
    assert!(problem.contains("line 4 column 3"), "{problem}");
    // Commenting out the final property leaves a comma on the line above,
    // which both validation and sending strip.
    let last_commented = "{\n  \"a\": 1,\n  // \"b\": 2\n}";
    assert_eq!(json_problem(last_commented), None);
    assert_eq!(strip_json_comments(last_commented), "{\n  \"a\": 1\n}");
    // Newline-separated JSONL (compact or multi-line formatted) parses cleanly.
    assert_eq!(json_problem("{\"a\": 1}\n{\"b\": {{value(x)}}}"), None);
    assert_eq!(json_problem("{\n    \"a\": 1\n}\n{\n    \"b\": 2\n}   "), None);
    assert!(json_problem("{\"a\": 1}\n{\"b\": }").is_some_and(|why| why.contains("line 2")));
    assert!(json_problem("{\"a\": 1} \"b\"").is_some());
}

#[test]
fn toggling_json_comments_comments_and_uncomments_lines_while_keeping_selection() {
    let original = "{\n  \"a\": 1,\n  \"b\": 2\n}";
    // Caret on `"b"` on line 3 (offset 14..14).
    let (range, replacement, selection) = toggle_json_comment(original, 14..14);
    assert_eq!(range, 12..20);
    assert_eq!(replacement, "  // \"b\": 2");
    assert_eq!(selection, 17..17);

    let mut commented = original.to_string();
    commented.replace_range(range, &replacement);
    assert_eq!(commented, "{\n  \"a\": 1,\n  // \"b\": 2\n}");
    assert_eq!(strip_json_comments(&commented), "{\n  \"a\": 1\n}");
    assert_eq!(json_problem(&commented), None);

    // Toggle again at the new caret position restores the original line and caret.
    let (range, replacement, selection) = toggle_json_comment(&commented, selection);
    commented.replace_range(range, &replacement);
    assert_eq!(commented, original);
    assert_eq!(selection, 14..14);

    // Multi-line selection across both properties comments both at their shared indent.
    let (range, replacement, selection) = toggle_json_comment(original, 4..18);
    let mut both = original.to_string();
    both.replace_range(range, &replacement);
    assert_eq!(both, "{\n  // \"a\": 1,\n  // \"b\": 2\n}");
    assert_eq!(strip_json_comments(&both), "{\n}");
    let (range, replacement, _) = toggle_json_comment(&both, selection);
    both.replace_range(range, &replacement);
    assert_eq!(both, original);
}

#[test]
fn a_json_body_is_checked_against_its_request_schema() {
    let schema = r#"{
        "type": "object",
        "required": ["name"],
        "properties": {
            "name": { "type": "string" },
            "age": { "type": "integer" }
        }
    }"#;
    assert_eq!(request_schema_problem(r#"{"name": "Ada", "age": 30}"#, schema), None);
    assert_eq!(request_schema_problem(r#"{"name": "{{user}}"}"#, schema), None);
    let problem = request_schema_problem(r#"{"age": "thirty"}"#, schema).expect("schema mismatch");
    assert!(problem.contains("name"), "{problem}");
    assert!(problem.contains("/age"), "{problem}");
}

/// E1: a WebSocket goes to its `ws://` address over HTTP/1.1, signed
/// in as any request, its body the message rendered and no body type.
#[test]
fn a_websocket_is_prepared_with_its_message() {
    let variables = [variable(
        VariableCategory::Environment,
        "HOST",
        "https://chat.test",
        true,
    )];
    let request = HttpRequest {
        method: HttpMethod::WebSocket,
        uri: "{{HOST}}/ws".into(),
        query: vec![kv("room", "lobby")],
        auth: Auth::Bearer { token: "t".into() },
        body: "{\"at\": {{ts()}}}".into(),
        ..Default::default()
    };
    let prepared = prepare_with(&request, &variables).expect("prepare");
    assert_eq!(prepared.url, "wss://chat.test/ws?room=lobby");
    assert_eq!(prepared.http_version, HttpVersion::Http1);
    assert_eq!(prepared.header("authorization"), Some("Bearer t"));
    assert_eq!(prepared.header("content-type"), None);
    assert_eq!(String::from_utf8_lossy(&prepared.body), "{\"at\": 7}");
}

#[test]
fn the_environment_variable_and_query_make_the_url() {
    let variables = [
        variable(VariableCategory::Environment, "HOST", "http://off", false),
        variable(VariableCategory::Environment, "HOST", "https://api.test", true),
        variable(VariableCategory::Environment, "HOST", "http://second", true),
    ];
    let request = HttpRequest {
        uri: " {{HOST}}/users?a=1 ".into(),
        query: vec![kv("q", "a b&c"), kv("t", "{{ts()}}"), KvParam::default()],
        ..Default::default()
    };
    let prepared = prepare_with(&request, &variables).expect("prepare");
    assert_eq!(prepared.url, "https://api.test/users?a=1&q=a+b%26c&t=7");
    assert_eq!(prepared.method, HttpMethod::Get);
    assert_eq!(prepared.timeouts, Timeouts::default().effective());

    // No such variable: the URI stays as written, and sending says why.
    assert_eq!(resolve_uri("{{NOPE}}/x", &variables), "{{NOPE}}/x");
    let unknown = HttpRequest {
        uri: "{{NOPE}}/x".into(),
        ..Default::default()
    };
    assert_eq!(
        prepare_with(&unknown, &variables),
        Err(PrepareError::Environment {
            name: "NOPE".into(),
            within: None
        })
    );
    let disabled = [variable(VariableCategory::Environment, "HOST", "http://off", false)];
    let only_off = HttpRequest {
        uri: "{{HOST}}/x".into(),
        ..Default::default()
    };
    assert_eq!(
        prepare_with(&only_off, &disabled),
        Err(PrepareError::Environment {
            name: "HOST".into(),
            within: None
        }),
        "a disabled one is none"
    );
    let broken = HttpRequest {
        uri: "http://[::1/x".into(),
        ..Default::default()
    };
    assert!(matches!(
        prepare_with(&broken, &variables),
        Err(PrepareError::Url { .. })
    ));
    // No scheme is plain HTTP.
    let bare = HttpRequest {
        uri: "localhost:8080/a".into(),
        ..Default::default()
    };
    assert_eq!(
        prepare_with(&bare, &[]).expect("prepare").url,
        "http://localhost:8080/a"
    );
}

#[test]
fn the_requests_own_headers_win() {
    let variables = [
        variable(VariableCategory::GlobalRequestHeader, "X-Team", "global", true),
        variable(VariableCategory::GlobalRequestHeader, "X-Trace", "{{ts()}}", true),
        variable(VariableCategory::GlobalRequestHeader, "X-Off", "no", false),
        // Unfinished rows (#50): no value, no name.
        variable(VariableCategory::GlobalRequestHeader, "X-Empty", " ", true),
        variable(VariableCategory::GlobalRequestHeader, " ", "orphan", true),
    ];
    let request = HttpRequest {
        uri: "http://a.test".into(),
        headers: vec![
            kv("x-team", "mine"),
            kv("user-agent", "curl/8"),
            KvParam {
                key: "X-Disabled".into(),
                value: "v".into(),
                enabled: false,
                ..Default::default()
            },
        ],
        auth: Auth::Basic {
            username: "user".into(),
            password: "pass".into(),
        },
        ..Default::default()
    };
    let prepared = prepare_with(&request, &variables).expect("prepare");
    assert_eq!(
        prepared.headers,
        [
            ("user-agent".to_string(), "curl/8".to_string()),
            ("x-team".to_string(), "mine".to_string()),
            ("X-Trace".to_string(), "7".to_string()),
            ("Authorization".to_string(), "Basic dXNlcjpwYXNz".to_string()),
        ]
    );
    assert!(prepared.body.is_empty());
}

/// #66: a token or a key is a template; a key goes in the header or
/// the query it names, the request's own of the same name winning.
/// #66: the folders' headers go after the global ones and before the
/// request's own; inheriting signs in as above it.
#[test]
fn an_api_takes_its_folders_headers_and_auth() {
    let variables = [variable(
        VariableCategory::GlobalRequestHeader,
        "X-Team",
        "global",
        true,
    )];
    let inherited = Inherited {
        headers: vec![
            kv("X-Team", "outer"),
            kv("X-Team", "inner"),
            kv("X-Folder", "{{ts()}}"),
            KvParam {
                key: "X-Off".into(),
                value: "1".into(),
                enabled: false,
                ..Default::default()
            },
            kv("Authorization", "Basic folder-header"),
        ],
        auth: Auth::Bearer {
            token: "f{{ts()}}".into(),
        },
        ..Default::default()
    };
    let request = HttpRequest {
        uri: "http://a.test".into(),
        headers: vec![kv("X-Folder", "mine")],
        ..Default::default()
    };
    let prepared = prepare_inheriting(&request, &variables, &inherited).expect("prepare");
    assert_eq!(prepared.header("x-team"), Some("inner"));
    assert_eq!(prepared.header("x-folder"), Some("mine"), "the request's own wins");
    assert_eq!(prepared.header("x-off"), None);
    assert_eq!(
        prepared.header("authorization"),
        Some("Bearer f7"),
        "auth over a folder's header"
    );
    let own = HttpRequest {
        auth: Auth::None,
        ..request
    };
    let prepared = prepare_inheriting(&own, &variables, &inherited).expect("prepare");
    assert_eq!(
        prepared.header("authorization"),
        Some("Basic folder-header"),
        "none of its own: the folder's header stays"
    );
}

#[test]
fn auth_signs_with_its_templates_rendered() {
    let bearer = HttpRequest {
        uri: "http://a.test".into(),
        auth: Auth::Bearer {
            token: "{{ts()}}".into(),
        },
        ..Default::default()
    };
    assert_eq!(
        prepare_with(&bearer, &[]).expect("prepare").header("authorization"),
        Some("Bearer 7")
    );
    let request = |place| HttpRequest {
        uri: "http://a.test/v1?x=1".into(),
        auth: Auth::ApiKey {
            name: "api_key".into(),
            value: "k{{ts()}}".into(),
            place,
        },
        ..Default::default()
    };
    let in_header = prepare_with(&request(KeyPlace::Header), &[]).expect("prepare");
    assert_eq!(in_header.header("api_key"), Some("k7"));
    assert_eq!(in_header.url, "http://a.test/v1?x=1");
    let in_query = prepare_with(&request(KeyPlace::Query), &[]).expect("prepare");
    assert_eq!(in_query.url, "http://a.test/v1?x=1&api_key=k7");
    assert_eq!(in_query.header("api_key"), None);
    let named = HttpRequest {
        query: vec![kv("api_key", "mine")],
        ..request(KeyPlace::Query)
    };
    assert_eq!(
        prepare_with(&named, &[]).expect("prepare").url,
        "http://a.test/v1?x=1&api_key=mine"
    );
}

#[test]
fn bodies_go_only_with_body_methods_when_non_empty() {
    let mut request = HttpRequest {
        method: HttpMethod::Head,
        uri: "http://a.test".into(),
        body: "{\n  // a comment\n  \"t\": \"{{ts()}}\"\n}".into(),
        ..Default::default()
    };
    assert!(prepare_with(&request, &[]).expect("prepare").body.is_empty());

    request.method = HttpMethod::Options;
    assert!(prepare_with(&request, &[]).expect("prepare").body.is_empty());

    // #110: GET sends its body and Content-Type when non-empty, and omits
    // both when blank.
    request.method = HttpMethod::Get;
    let prepared = prepare_with(&request, &[]).expect("prepare");
    assert_eq!(String::from_utf8_lossy(&prepared.body), "{\n  \"t\": \"7\"\n}");
    assert_eq!(prepared.header("content-type"), Some("application/json"));

    let blank_get = HttpRequest {
        method: HttpMethod::Get,
        uri: "http://a.test".into(),
        content_type: ContentType::Json,
        body: " \n".into(),
        ..Default::default()
    };
    let prepared = prepare_with(&blank_get, &[]).expect("prepare");
    assert!(prepared.body.is_empty());
    assert_eq!(prepared.header("content-type"), None);

    let disabled_form_get = HttpRequest {
        method: HttpMethod::Get,
        uri: "http://a.test".into(),
        content_type: ContentType::Form,
        body: serde_json::to_string(&[KvParam {
            key: "q".into(),
            value: "1".into(),
            enabled: false,
            ..Default::default()
        }])
        .expect("json"),
        ..Default::default()
    };
    let prepared = prepare_with(&disabled_form_get, &[]).expect("prepare");
    assert!(prepared.body.is_empty());
    assert_eq!(prepared.header("content-type"), None);

    request.method = HttpMethod::Post;
    let prepared = prepare_with(&request, &[]).expect("prepare");
    assert_eq!(String::from_utf8_lossy(&prepared.body), "{\n  \"t\": \"7\"\n}");
    assert_eq!(prepared.header("content-type"), Some("application/json"));

    // The request's own Content-Type stays.
    request.headers = vec![kv("Content-Type", "application/vnd.api+json")];
    let prepared = prepare_with(&request, &[]).expect("prepare");
    assert_eq!(prepared.header("Content-Type"), Some("application/vnd.api+json"));

    // #83: an empty POST body sends no automatic Content-Type, while an
    // explicit Content-Type header stays.
    let empty_post = HttpRequest {
        method: HttpMethod::Post,
        uri: "http://a.test".into(),
        content_type: ContentType::Json,
        body: String::new(),
        ..Default::default()
    };
    let prepared = prepare_with(&empty_post, &[]).expect("prepare");
    assert!(prepared.body.is_empty());
    assert_eq!(prepared.header("content-type"), None);
    let explicit = HttpRequest {
        headers: vec![kv("Content-Type", "application/json")],
        ..empty_post
    };
    assert_eq!(
        prepare_with(&explicit, &[]).expect("prepare").header("content-type"),
        Some("application/json")
    );
}

/// #58: what went out, each header said where it came from, with the
/// ones the engine adds.
#[test]
fn the_sent_request_says_where_each_header_came_from() {
    let request = HttpRequest {
        method: HttpMethod::Post,
        headers: vec![kv("X-Trace", "{{uuid()}}")],
        auth: Auth::Basic {
            username: "u".into(),
            password: "p".into(),
        },
        ..Default::default()
    };
    let prepared = PreparedRequest {
        method: HttpMethod::Post,
        url: "http://a.test:8080/v1?x=1".into(),
        headers: vec![
            ("User-Agent".into(), "CyberAPI/test".into()),
            ("X-Tenant".into(), "t1".into()),
            ("X-Folder".into(), "f".into()),
            ("Authorization".into(), "Basic dTpw".into()),
            ("X-Trace".into(), "4f1e".into()),
            ("Content-Type".into(), "application/json".into()),
            ("Cookie".into(), "sid=1".into()),
        ],
        body: b"{\"a\": 1}".to_vec(),
        ..Default::default()
    };
    let inherited = Inherited {
        headers: vec![kv("x-folder", "f")],
        ..Default::default()
    };
    let sent = sent_request(&prepared, &request, &inherited, &["x-tenant".into()], true, "HTTP/1.1");
    let seen: Vec<(&str, &str, HeaderSource)> = sent
        .headers
        .iter()
        .map(|header| (header.name.as_str(), header.value.as_str(), header.from))
        .collect();
    assert_eq!(
        seen,
        [
            ("Host", "a.test:8080", HeaderSource::Default),
            ("Accept-Encoding", ACCEPT_ENCODING, HeaderSource::Default),
            ("User-Agent", "CyberAPI/test", HeaderSource::Default),
            ("X-Tenant", "t1", HeaderSource::Global),
            ("X-Folder", "f", HeaderSource::Folder),
            ("Authorization", "Basic dTpw", HeaderSource::Auth),
            ("X-Trace", "4f1e", HeaderSource::Request),
            ("Content-Type", "application/json", HeaderSource::Body),
            ("Cookie", "sid=1", HeaderSource::Cookie),
            ("Content-Length", "8", HeaderSource::Default),
        ]
    );
    assert_eq!(
        (sent.method.as_str(), sent.url.as_str()),
        ("POST", "http://a.test:8080/v1?x=1")
    );
    assert_eq!((sent.body.as_deref(), sent.body_size), (Some("{\"a\": 1}"), 8));

    // Over HTTP/2 there is no Host; a body that is not text is not kept
    // as text; a long one keeps its start.
    let binary = PreparedRequest {
        body: vec![0, 0, 0, 0, 3, 0xff, 0xfe, 1],
        ..prepared.clone()
    };
    let sent = sent_request(&binary, &request, &inherited, &[], false, "HTTP/2");
    assert!(sent.headers.iter().all(|header| header.name != "Host"));
    assert_eq!(
        sent.headers
            .iter()
            .find(|header| header.name == "Cookie")
            .map(|header| header.from),
        Some(HeaderSource::Default),
        "the request's own, not the jar's"
    );
    assert_eq!((sent.body, sent.body_size), (None, 8));
    let long = PreparedRequest {
        body: "é".repeat(SENT_BODY_LIMIT).into_bytes(),
        ..prepared
    };
    let sent = sent_request(&long, &request, &inherited, &[], false, "HTTP/1.1");
    assert_eq!(sent.body.map(|body| body.len()), Some(SENT_BODY_LIMIT));
    assert_eq!(sent.body_size, 2 * SENT_BODY_LIMIT as u64);
}

#[test]
fn a_delete_sends_a_body_only_when_it_has_one() {
    let mut request = HttpRequest {
        method: HttpMethod::Delete,
        uri: "http://a.test".into(),
        body: "{\"ids\": [1, 2]}".into(),
        ..Default::default()
    };
    let prepared = prepare_with(&request, &[]).expect("prepare");
    assert_eq!(String::from_utf8_lossy(&prepared.body), "{\"ids\": [1, 2]}");
    assert_eq!(prepared.header("content-type"), Some("application/json"));
    assert!(!unsent_body(&request));

    // No body, no Content-Type: a DELETE as it went before.
    request.body = " \n".into();
    let prepared = prepare_with(&request, &[]).expect("prepare");
    assert!(prepared.body.is_empty());
    assert_eq!(prepared.header("content-type"), None);
    request.content_type = ContentType::Form;
    request.body = serde_json::to_string(&[KvParam {
        key: "a".into(),
        value: "1".into(),
        enabled: false,
        ..Default::default()
    }])
    .expect("json");
    assert_eq!(
        prepare_with(&request, &[]).expect("prepare").header("content-type"),
        None
    );

    // An OPTIONS keeps its body unsent, which can be said.
    request.method = HttpMethod::Options;
    request.content_type = ContentType::Json;
    request.body = "{}".into();
    assert!(prepare_with(&request, &[]).expect("prepare").body.is_empty());
    assert!(unsent_body(&request));
}

#[test]
fn a_graphql_post_sends_json_and_a_get_sends_parameters() {
    let body = crate::graphql::GraphQlBody {
        query: "query User($id: ID!) { user(id: $id) { name } }".into(),
        variables: "{\n    // the stamp\n    \"id\": \"{{ts()}}\"\n}".into(),
        operation_name: "User".into(),
    };
    let mut request = HttpRequest {
        method: HttpMethod::Post,
        uri: "http://a.test/graphql".into(),
        content_type: ContentType::GraphQl,
        body: body.to_body(),
        ..Default::default()
    };
    let prepared = prepare_with(&request, &[]).expect("prepare");
    let sent: serde_json::Value = serde_json::from_slice(&prepared.body).expect("JSON");
    assert_eq!(
        sent,
        serde_json::json!({
            "query": "query User($id: ID!) { user(id: $id) { name } }",
            "variables": {"id": "7"},
            "operationName": "User"
        }),
        "templates run, comments go"
    );
    assert_eq!(prepared.header("content-type"), Some("application/json"));
    assert_eq!(prepared.header("accept"), None, "a query is answered with JSON");

    // A subscription asks for an event stream, unless the request
    // asks for something else.
    let subscription = HttpRequest {
        body: crate::graphql::GraphQlBody {
            query: "subscription { tick }".into(),
            ..Default::default()
        }
        .to_body(),
        ..request.clone()
    };
    let prepared = prepare_with(&subscription, &[]).expect("prepare");
    assert_eq!(prepared.header("accept"), Some("text/event-stream"));
    let own = HttpRequest {
        headers: vec![kv("Accept", "multipart/mixed")],
        ..subscription
    };
    let prepared = prepare_with(&own, &[]).expect("prepare");
    assert_eq!(prepared.header("accept"), Some("multipart/mixed"));

    request.method = HttpMethod::Get;
    let prepared = prepare_with(&request, &[]).expect("prepare");
    assert!(prepared.body.is_empty());
    let url = url::Url::parse(&prepared.url).expect("a URL");
    let params: Vec<(String, String)> = url.query_pairs().into_owned().collect();
    assert_eq!(params[1], ("variables".to_string(), r#"{"id":"7"}"#.to_string()));
    assert_eq!(params[2], ("operationName".to_string(), "User".to_string()));

    request.method = HttpMethod::Post;
    request.body = crate::graphql::GraphQlBody {
        query: "{ a }".into(),
        variables: "{ broken".into(),
        ..Default::default()
    }
    .to_body();
    assert!(matches!(
        prepare_with(&request, &[]),
        Err(PrepareError::GraphQlVariables { .. })
    ));
}

#[test]
fn form_fields_are_encoded_like_encode_uri_component() {
    let fields = vec![
        kv("a b", "1+1=2 & {{ts()}}"),
        KvParam {
            key: "off".into(),
            value: "x".into(),
            enabled: false,
            ..Default::default()
        },
        kv("名", "值!*'()"),
    ];
    let request = HttpRequest {
        method: HttpMethod::Put,
        uri: "http://a.test".into(),
        content_type: ContentType::Form,
        body: serde_json::to_string(&fields).expect("json"),
        ..Default::default()
    };
    let prepared = prepare_with(&request, &[]).expect("prepare");
    assert_eq!(
        String::from_utf8_lossy(&prepared.body),
        "a%20b=1%2B1%3D2%20%26%207&%E5%90%8D=%E5%80%BC!*'()"
    );
    assert_eq!(
        prepared.header("Content-Type"),
        Some("application/x-www-form-urlencoded")
    );
}

#[test]
fn multipart_sends_files_by_name() {
    let fields = vec![
        kv("note", "hi {{ts()}}"),
        kv("file", "file:///home/me/a.png"),
        kv("", "nameless"),
    ];
    let request = HttpRequest {
        method: HttpMethod::Post,
        uri: "http://a.test".into(),
        content_type: ContentType::Multipart,
        body: serde_json::to_string(&fields).expect("json"),
        ..Default::default()
    };
    let prepared = prepare_with(&request, &[]).expect("prepare");
    let mut expected = b"--XYZ\r\nContent-Disposition: form-data; name=\"note\"\r\n\r\nhi 7\r\n\
--XYZ\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.png\"\r\nContent-Type: image/png\r\n\r\n"
        .to_vec();
    expected.extend_from_slice(&[1, 2, 3]);
    expected.extend_from_slice(b"\r\n--XYZ--\r\n");
    assert_eq!(prepared.body, expected);
    assert_eq!(
        prepared.header("content-type"),
        Some("multipart/form-data; boundary=XYZ")
    );

    // F9: a bare `file://` asks for a file before sending and takes the
    // picked path; templates in `file://…` paths also resolve.
    let unpicked = HttpRequest {
        body: serde_json::to_string(&[kv("avatar", "file://")]).expect("json"),
        ..request.clone()
    };
    assert!(needs(&unpicked, &[], &Inherited::default()).picks_file);
    let picked = prepare(
        &unpicked,
        &Context {
            variables: &[],
            template: &Inputs {
                answers: template::Answers {
                    file: Some("/home/me/a.png".into()),
                    ..Default::default()
                },
                ..Default::default()
            },
            files: &OneFile,
            user_agent: "CyberAPI/test",
            timeouts: Timeouts::default(),
            accept_invalid_certs: false,
            http_version: HttpVersion::Auto,
            proxy: &ProxyPrefs::default(),
            boundary: "XYZ",
            inherited: &Inherited::default(),
            environment: None,
            host_mappings: &[],
        },
    )
    .expect("picked file");
    assert!(
        String::from_utf8_lossy(&picked.body)
            .contains("Content-Disposition: form-data; name=\"avatar\"; filename=\"a.png\"\r\nContent-Type: image/png")
    );

    // F9b: a page's pick is bytes held under an id, not a filesystem path,
    // and it does not ask for a path before sending.
    let page = HttpRequest {
        body: serde_json::to_string(&[kv("shot", "webfile://abc/photo.png")]).expect("json"),
        ..request.clone()
    };
    assert!(!needs(&page, &[], &Inherited::default()).picks_file);
    assert_eq!(page_file("webfile://abc/photo.png"), Some(("abc", "photo.png")));
    assert!(page_file("file:///tmp/a.png").is_none());
    struct Held;
    impl FileReader for Held {
        fn read(&self, file: &str, _: Option<template::BaseDir>) -> Result<Vec<u8>, String> {
            if file == "webfile://abc" {
                Ok(b"png".to_vec())
            } else {
                Err("missing".into())
            }
        }
    }
    let sent = prepare(
        &page,
        &Context {
            variables: &[],
            template: &Inputs::default(),
            files: &Held,
            user_agent: "CyberAPI/test",
            timeouts: Timeouts::default(),
            accept_invalid_certs: false,
            http_version: HttpVersion::Auto,
            proxy: &ProxyPrefs::default(),
            boundary: "XYZ",
            inherited: &Inherited::default(),
            environment: None,
            host_mappings: &[],
        },
    )
    .expect("page file");
    let body = String::from_utf8_lossy(&sent.body);
    assert!(body.contains(
        "Content-Disposition: form-data; name=\"shot\"; filename=\"photo.png\"\r\nContent-Type: image/png\r\n\r\npng"
    ));
    assert!(!body.contains("webfile://"));

    let missing = HttpRequest {
        body: serde_json::to_string(&[kv("f", "file:///nope")]).expect("json"),
        ..request
    };
    assert_eq!(
        prepare(
            &missing,
            &Context {
                variables: &[],
                template: &Inputs::default(),
                files: &NoFiles("no files here"),
                user_agent: "",
                timeouts: Timeouts::default(),
                accept_invalid_certs: false,
                http_version: HttpVersion::Auto,
                proxy: &ProxyPrefs::default(),
                boundary: "B",
                inherited: &Inherited::default(),
                environment: None,
                host_mappings: &[],
            }
        ),
        Err(PrepareError::Template {
            source: TemplateError::ReadFile {
                file: "/nope".into(),
                message: "no files here".into()
            }
        })
    );
}

/// A gRPC call goes as an HTTP/2 POST to its method's path at the
/// address, the message encoded, the metadata its headers, no query.
#[test]
fn a_grpc_call_is_an_http2_post_of_its_encoded_message() {
    let variables = [variable(
        VariableCategory::Environment,
        "SHOP",
        "grpcs://shop.test",
        true,
    )];
    let call = crate::grpc::tests::body("Get");
    let request = HttpRequest {
        method: HttpMethod::Grpc,
        uri: "{{SHOP}}".into(),
        body: GrpcBody {
            message: r#"{"id": "{{timestamp()}}"}"#.into(),
            ..call.clone()
        }
        .to_body(),
        query: vec![kv("q", "1")],
        headers: vec![kv("authorization", "Bearer t"), kv("Content-Type", "text/plain")],
        ..Default::default()
    };
    let prepared = prepare_with(&request, &variables).expect("prepared");
    assert_eq!(prepared.method, HttpMethod::Post);
    assert_eq!(prepared.url, "https://shop.test/shop.Store/Get");
    assert_eq!(prepared.http_version, HttpVersion::Http2);
    assert_eq!(prepared.header("content-type"), Some("application/grpc"));
    assert_eq!(prepared.header("te"), Some("trailers"));
    assert_eq!(prepared.header("authorization"), Some("Bearer t"));
    assert_eq!(prepared.body, [0, 0, 0, 0, 3, 0x0a, 1, b'7'], "the template ran");
    assert_eq!(
        needs(&request, &variables, &Inherited::default()).responses,
        Vec::<String>::new()
    );

    let unknown = HttpRequest {
        body: GrpcBody {
            message: r#"{"nope": 1}"#.into(),
            ..call
        }
        .to_body(),
        ..request
    };
    assert!(matches!(
        prepare_with(&unknown, &variables),
        Err(PrepareError::Grpc { message }) if message.contains("shop.Ask")
    ));
}

#[test]
fn needs_cover_body_query_headers_global_headers_and_auth() {
    let variables = [variable(
        VariableCategory::GlobalRequestHeader,
        "X",
        "{{get(g, a)}}",
        true,
    )];
    let request = HttpRequest {
        method: HttpMethod::Post,
        body: "{{get(b, a)}}".into(),
        query: vec![kv("q", "{{get(q, a)}}")],
        headers: vec![kv("h", "{{of()}}")],
        auth: Auth::Bearer {
            token: "{{get(t, a)}}".into(),
        },
        ..Default::default()
    };
    let inherited = Inherited {
        headers: vec![kv("F", "{{get(f, a)}}")],
        ..Default::default()
    };
    let needs = needs(&request, &variables, &inherited);
    assert_eq!(needs.responses, ["b", "q", "g", "f", "t"]);
    assert!(needs.picks_file);
}

#[test]
fn fill_values_is_what_the_old_app_sent_before_functions() {
    let variables = [
        variable(VariableCategory::Environment, "HOST", "https://h", true),
        variable(VariableCategory::GlobalRequestHeader, "X-G", "g", true),
        variable(VariableCategory::GlobalRequestHeader, "X-Empty", "", true),
    ];
    let request = HttpRequest {
        uri: "{{HOST}}/a".into(),
        headers: vec![kv("X-A", "a")],
        ..Default::default()
    };
    let filled = fill_values(&request, &variables);
    assert_eq!(filled.uri, "https://h/a");
    assert_eq!(filled.headers, [kv("X-A", "a"), kv("X-G", "g")]);
}

#[test]
fn prepared_requests_cross_the_bridge_as_json() {
    let prepared = PreparedRequest {
        body: vec![0, 159, 146, 150],
        ..Default::default()
    };
    let json = serde_json::to_string(&prepared).expect("json");
    assert!(json.contains("\"body\":\"AJ+Slg==\""), "{json}");
    assert_eq!(serde_json::from_str::<PreparedRequest>(&json).expect("read"), prepared);
}

#[test]
fn path_params_fall_back_when_blank_and_evaluate_templates_from_folder_or_run_values() {
    let request = HttpRequest {
        uri: "https://api.example.com/orders/:id/items/{sku}".into(),
        // `id` has an empty value row (as synced from URI), `sku` has a default.
        variables: vec![kv("id", ""), kv("sku", "req-sku")],
        ..Default::default()
    };
    let inherited = Inherited {
        variables: vec![kv("id", "{{timestamp()}}")],
        ..Default::default()
    };
    let values = inherited.values(&request.variables, &[("sku".into(), "run-sku".into())]);
    let vars = crate::run::with_values(&[], &values);
    let inputs = Inputs {
        now: 7,
        custom: vars
            .iter()
            .filter(|v| v.category == VariableCategory::Custom)
            .map(|v| (v.name.clone(), v.value.clone()))
            .collect(),
        ..Default::default()
    };
    let prepared = prepare(
        &request,
        &Context {
            variables: &vars,
            template: &inputs,
            files: &NoFiles("no files"),
            user_agent: "CyberAPI",
            timeouts: Timeouts::default(),
            accept_invalid_certs: false,
            http_version: HttpVersion::Auto,
            proxy: &ProxyPrefs::default(),
            boundary: "B",
            inherited: &inherited,
            environment: None,
            host_mappings: &[],
        },
    )
    .expect("prepared");
    assert_eq!(prepared.url, "https://api.example.com/orders/7/items/run-sku");

    // Also verify direct Inputs.custom (without run::with_values) overrides request.variables
    let direct_inputs = Inputs {
        now: 9,
        custom: vec![("sku".into(), "direct-{{timestamp()}}".into())],
        ..Default::default()
    };
    let direct_prepared = prepare(
        &request,
        &Context {
            variables: &[],
            template: &direct_inputs,
            files: &NoFiles("no files"),
            user_agent: "CyberAPI",
            timeouts: Timeouts::default(),
            accept_invalid_certs: false,
            http_version: HttpVersion::Auto,
            proxy: &ProxyPrefs::default(),
            boundary: "B",
            inherited: &inherited,
            environment: None,
            host_mappings: &[],
        },
    )
    .expect("direct prepared");
    assert_eq!(direct_prepared.url, "https://api.example.com/orders/9/items/direct-9");
}

#[test]
fn binary_body_sends_file_bytes_with_guessed_or_overridden_content_type() {
    assert_eq!(binary_file_name("file:///tmp/photo.png"), Some("photo.png"));
    assert_eq!(binary_file_name("webfile://abc/report.pdf"), Some("report.pdf"));
    assert_eq!(binary_file_name("file://"), None);
    assert_eq!(binary_display_path("file:///tmp/photo.png"), Some("/tmp/photo.png"));
    assert_eq!(binary_display_path("webfile://abc/report.pdf"), Some("report.pdf"));
    assert_eq!(binary_display_path("file://"), None);
    assert_eq!(guessed_binary_content_type("file:///tmp/photo.png"), "image/png");
    assert_eq!(guessed_binary_content_type(""), "application/octet-stream");

    struct FakeFiles;
    impl FileReader for FakeFiles {
        fn read(&self, file: &str, _: Option<template::BaseDir>) -> Result<Vec<u8>, String> {
            match file {
                "/tmp/photo.png" => Ok(vec![0x89, 0x50, 0x4e, 0x47]),
                "/picked/data.bin" => Ok(vec![1, 2, 3]),
                "webfile://abc" => Ok(b"%PDF-1.4".to_vec()),
                _ => Err("missing file".into()),
            }
        }
    }
    let run_prepare = |req: &HttpRequest, answers: template::Answers| {
        let inputs = Inputs {
            answers,
            ..Default::default()
        };
        let proxy = ProxyPrefs::default();
        let inherited = Inherited::default();
        prepare(
            req,
            &Context {
                variables: &[],
                template: &inputs,
                files: &FakeFiles,
                user_agent: "CyberAPI/test",
                timeouts: Timeouts::default(),
                accept_invalid_certs: false,
                http_version: HttpVersion::Auto,
                proxy: &proxy,
                boundary: "B",
                inherited: &inherited,
                environment: None,
                host_mappings: &[],
            },
        )
    };

    let request = HttpRequest {
        method: HttpMethod::Post,
        uri: "https://api.test/upload".into(),
        content_type: ContentType::Binary,
        body: "file:///tmp/photo.png".into(),
        ..Default::default()
    };
    assert!(!needs(&request, &[], &Inherited::default()).picks_file);
    let prepared = run_prepare(&request, Default::default()).expect("prepared");
    assert_eq!(prepared.body, vec![0x89, 0x50, 0x4e, 0x47]);
    assert_eq!(prepared.header("content-type"), Some("image/png"));
    let sent = sent_request(&prepared, &request, &Inherited::default(), &[], false, "HTTP/2");
    assert_eq!(sent.body, None);
    assert_eq!(sent.body_size, 4);

    let custom = HttpRequest {
        headers: vec![kv("Content-Type", "image/webp")],
        ..request.clone()
    };
    let custom_prepared = run_prepare(&custom, Default::default()).expect("custom");
    assert_eq!(custom_prepared.header("content-type"), Some("image/webp"));

    let web = HttpRequest {
        body: "webfile://abc/report.pdf".into(),
        ..request.clone()
    };
    let web_prepared = run_prepare(&web, Default::default()).expect("web");
    assert_eq!(web_prepared.body, b"%PDF-1.4");
    assert_eq!(web_prepared.header("content-type"), Some("application/pdf"));

    let unpicked = HttpRequest {
        body: "file://".into(),
        ..request.clone()
    };
    assert!(needs(&unpicked, &[], &Inherited::default()).picks_file);
    let picked = run_prepare(
        &unpicked,
        template::Answers {
            file: Some("/picked/data.bin".into()),
            ..Default::default()
        },
    )
    .expect("picked");
    assert_eq!(picked.body, vec![1, 2, 3]);
    assert_eq!(picked.header("content-type"), Some("application/octet-stream"));

    let missing = HttpRequest {
        body: "file:///nope.bin".into(),
        ..request
    };
    assert_eq!(
        run_prepare(&missing, Default::default()),
        Err(PrepareError::Template {
            source: TemplateError::ReadFile {
                file: "/nope.bin".into(),
                message: "missing file".into(),
            }
        })
    );
}

#[test]
fn jwt_bearer_signs_header_and_query_with_templates_and_respects_overrides() {
    use crate::auth::{Auth, KeyPlace};
    use crate::jwt_bearer::{JwtAlgorithm, JwtBearer};
    use jsonwebtoken::{DecodingKey, Validation, decode};

    let request = HttpRequest {
        method: HttpMethod::Post,
        uri: "https://api.test/orders".into(),
        auth: Auth::from(JwtBearer {
            algorithm: JwtAlgorithm::HS256,
            secret: "{{jwt_secret}}".into(),
            secret_base64: false,
            payload: r#"{"sub":"{{user}}","iat":{{timestamp()}}}"#.into(),
            header: r#"{"kid":"k1"}"#.into(),
            place: KeyPlace::Header,
            prefix: "JWT".into(),
            query_param: "token".into(),
        }),
        ..Default::default()
    };
    let inputs = Inputs {
        now: 7,
        custom: vec![
            ("jwt_secret".into(), "super-secret".into()),
            ("user".into(), "alice".into()),
        ],
        ..Default::default()
    };
    let run_prepare = |req: &HttpRequest| {
        let proxy = ProxyPrefs::default();
        let inherited = Inherited::default();
        prepare(
            req,
            &Context {
                variables: &[],
                template: &inputs,
                files: &OneFile,
                user_agent: "CyberAPI/test",
                timeouts: Timeouts::default(),
                accept_invalid_certs: false,
                http_version: HttpVersion::Auto,
                proxy: &proxy,
                boundary: "XYZ",
                inherited: &inherited,
                environment: None,
                host_mappings: &[],
            },
        )
    };
    let prepared = run_prepare(&request).expect("prepared");
    assert!(prepared.jwt_bearer);
    let auth_header = prepared.header("authorization").expect("Authorization");
    let token = auth_header.strip_prefix("JWT ").expect("JWT prefix");
    let mut validation = Validation::new(jsonwebtoken::Algorithm::HS256);
    validation.validate_exp = false;
    validation.required_spec_claims.clear();
    let dec_key = DecodingKey::from_secret(b"super-secret").expect("secret key");
    let decoded = decode::<serde_json::Value>(token, &dec_key, &validation).expect("valid jwt");
    assert_eq!(decoded.header.kid.as_deref(), Some("k1"));
    assert_eq!(decoded.claims["sub"], serde_json::json!("alice"));
    assert_eq!(decoded.claims["iat"], serde_json::json!(7));

    // Query placement with empty secret errors cleanly; query placement with secret appends query param.
    let empty_query_req = HttpRequest {
        auth: Auth::from(JwtBearer {
            place: KeyPlace::Query,
            query_param: "access_token".into(),
            ..Default::default()
        }),
        ..request.clone()
    };
    assert!(matches!(run_prepare(&empty_query_req), Err(PrepareError::Jwt { .. })));

    let query_req = HttpRequest {
        auth: Auth::from(JwtBearer {
            algorithm: JwtAlgorithm::HS256,
            secret: "super-secret".into(),
            payload: r#"{"scope":"read"}"#.into(),
            place: KeyPlace::Query,
            query_param: "access_token".into(),
            ..Default::default()
        }),
        ..request.clone()
    };
    let query_prepared = run_prepare(&query_req).expect("query prepared");
    assert!(query_prepared.jwt_bearer);
    assert!(query_prepared.header("authorization").is_none());
    let parsed = url::Url::parse(&query_prepared.url).expect("url");
    let (_, q_tok) = parsed
        .query_pairs()
        .find(|(k, _)| k == "access_token")
        .expect("query jwt");
    let dec_key = DecodingKey::from_secret(b"super-secret").expect("secret key");
    let decoded_q = decode::<serde_json::Value>(q_tok.as_ref(), &dec_key, &validation).expect("valid query jwt");
    assert_eq!(decoded_q.claims["scope"], serde_json::json!("read"));

    // Explicit Authorization header on the request wins (#3) without failing on missing secret.
    let override_req = HttpRequest {
        headers: vec![kv("Authorization", "Bearer manual")],
        auth: Auth::from(JwtBearer::default()),
        ..request
    };
    let override_prepared = run_prepare(&override_req).expect("override ok");
    assert!(!override_prepared.jwt_bearer);
    assert_eq!(override_prepared.header("authorization"), Some("Bearer manual"));
}

#[test]
fn issue_109_self_ref_path_params_and_url_templates_resolve_environment_variables() {
    let variables = [
        variable(
            VariableCategory::Environment,
            "iam_auth_host",
            "https://auth.test",
            true,
        ),
        variable(VariableCategory::Environment, "realm", "my-realm", true),
        variable(VariableCategory::Custom, "client", "portal", true),
    ];
    let inputs = Inputs {
        now: 42,
        custom: custom_and_env_values(&variables),
        ..Default::default()
    };
    let run_prepare = |req: &HttpRequest, vars: &[Variable], inp: &Inputs| {
        prepare(
            req,
            &Context {
                variables: vars,
                template: inp,
                files: &NoFiles("no files"),
                user_agent: "CyberAPI",
                timeouts: Timeouts::default(),
                accept_invalid_certs: false,
                http_version: HttpVersion::Auto,
                proxy: &ProxyPrefs::default(),
                boundary: "B",
                inherited: &Inherited::default(),
                environment: None,
                host_mappings: &[],
            },
        )
    };

    // Case 1: `:realm` path param whose value is self-referential `{{realm}}`.
    let path_req = HttpRequest {
        method: HttpMethod::Post,
        uri: "{{iam_auth_host}}/auth/realms/:realm/protocol/openid-connect/token".into(),
        variables: vec![kv("realm", "{{realm}}")],
        ..Default::default()
    };
    assert_eq!(
        run_prepare(&path_req, &variables, &inputs).expect("prepare").url,
        "https://auth.test/auth/realms/my-realm/protocol/openid-connect/token"
    );

    // Case 2: direct `{{realm}}` and `{{ts()}}` inside URL path.
    let tpl_req = HttpRequest {
        method: HttpMethod::Get,
        uri: "{{iam_auth_host}}/auth/realms/{{realm}}/items/{{ts()}}".into(),
        query: vec![kv("client", "{{client}}")],
        ..Default::default()
    };
    assert_eq!(
        run_prepare(&tpl_req, &variables, &inputs).expect("prepare").url,
        "https://auth.test/auth/realms/my-realm/items/42?client=portal"
    );

    // Case 3: `needs` picks up `{{prompt(...)}}` inside URL path.
    let prompt_req = HttpRequest {
        uri: "{{iam_auth_host}}/auth/realms/{{prompt(Code)}}/token".into(),
        ..Default::default()
    };
    let gathered = needs(&prompt_req, &variables, &Inherited::default());
    assert_eq!(gathered.prompts.len(), 1);
    assert_eq!(gathered.prompts[0].label, "Code");

    // Case 4: `referenced_variables` preserves `env_only = true` for leading `{{baseUrl}}`
    // while detecting `{{realm}}` in path and self-ref `:realm` for `missing_extractions`.
    let producers = vec![(
        crate::ItemId::new("setup"),
        "Setup".to_string(),
        vec!["baseUrl".to_string(), "realm".to_string()],
    )];
    let custom_base = [variable(
        VariableCategory::Custom,
        "baseUrl",
        "https://wrong.test",
        true,
    )];
    let missing_req = HttpRequest {
        uri: "{{baseUrl}}/realms/:realm/sub/{{realm}}".into(),
        variables: vec![kv("realm", "{{realm}}")],
        ..Default::default()
    };
    let refs = referenced_variables(&missing_req, &custom_base, &Inherited::default());
    assert!(refs.contains(&("baseUrl".into(), true)), "{refs:?}");
    assert!(refs.contains(&("realm".into(), false)), "{refs:?}");
    let missing = missing_extractions(&missing_req, &custom_base, &Inherited::default(), &[], &producers);
    assert_eq!(missing[0].variables, vec!["baseUrl", "realm"]);

    // Missing leading prefix still produces PrepareError::Environment.
    let unknown_prefix = HttpRequest {
        uri: "{{NOPE}}/realms/{{realm}}".into(),
        ..Default::default()
    };
    assert_eq!(
        run_prepare(&unknown_prefix, &variables, &inputs),
        Err(PrepareError::Environment {
            name: "NOPE".into(),
            within: None,
        })
    );
}

#[test]
fn preview_uri_expands_path_params_templates_and_keeps_masked_secrets() {
    let variables = [
        variable(VariableCategory::Environment, "HOST", "https://auth.test", true),
        variable(VariableCategory::Environment, "realm", "master", true),
        variable(VariableCategory::Environment, "secret_seg", crate::secrets::MASK, true),
    ];
    let inherited = Inherited::default();
    let req = HttpRequest {
        uri: "{{HOST}}/realms/:realm/tokens/{{secret_seg}}/{{ts()}}".into(),
        variables: vec![kv("realm", "{{realm}}")],
        ..Default::default()
    };
    assert_eq!(
        preview_uri(&req, &variables, &inherited),
        "https://auth.test/realms/master/tokens/••••/{{ts()}}"
    );
    let secret_path_req = HttpRequest {
        uri: "{{HOST}}/realms/:secret_seg/tokens".into(),
        variables: vec![kv("secret_seg", "{{secret_seg}}")],
        ..Default::default()
    };
    assert_eq!(
        preview_uri(&secret_path_req, &variables, &inherited),
        "https://auth.test/realms/••••/tokens"
    );
}

#[test]
fn prepare_populates_host_override_with_project_precedence_and_skips_wire_serialization() {
    use crate::host_map::HostMapping;
    use std::net::{IpAddr, Ipv4Addr};

    let mapping = |host: &str, port: Option<u16>, address: &str| HostMapping {
        enabled: true,
        host: host.into(),
        port,
        address: address.into(),
        description: String::new(),
    };
    let inherited = Inherited {
        host_mappings: vec![mapping("*.example.com", None, "{{GRAY_IP}}")],
        ..Default::default()
    };
    let global = vec![
        mapping("api.example.com", Some(443), "10.0.0.99"),
        mapping("global.test", Some(8080), "::1"),
    ];
    let inputs = Inputs {
        custom: vec![("GRAY_IP".into(), "127.0.0.2".into())],
        ..Default::default()
    };
    let proxy = ProxyPrefs::default();

    let project_req = HttpRequest {
        uri: "https://api.example.com/v1/users".into(),
        ..Default::default()
    };
    let prepared = prepare(
        &project_req,
        &Context {
            variables: &[],
            template: &inputs,
            files: &OneFile,
            user_agent: "CyberAPI/test",
            timeouts: Timeouts::default(),
            accept_invalid_certs: false,
            http_version: HttpVersion::Auto,
            proxy: &proxy,
            boundary: "B",
            inherited: &inherited,
            environment: None,
            host_mappings: &global,
        },
    )
    .expect("prepared project override");
    assert_eq!(prepared.host_override, Some(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 2))));

    // `host_override` MUST NEVER cross the wire to cyberapi-bridge!
    let wire_json = serde_json::to_string(&prepared).expect("json");
    assert!(!wire_json.contains("hostOverride"), "{wire_json}");
    assert!(!wire_json.contains("127.0.0.2"), "{wire_json}");

    let sent = sent_request(&prepared, &project_req, &inherited, &[], false, "HTTP/1.1");
    assert_eq!(sent.host_override.as_deref(), Some("127.0.0.2"));

    // Falls back to global rule when project has no match.
    let global_req = HttpRequest {
        uri: "http://global.test:8080/ping".into(),
        ..Default::default()
    };
    let global_prepared = prepare(
        &global_req,
        &Context {
            variables: &[],
            template: &inputs,
            files: &OneFile,
            user_agent: "CyberAPI/test",
            timeouts: Timeouts::default(),
            accept_invalid_certs: false,
            http_version: HttpVersion::Auto,
            proxy: &proxy,
            boundary: "B",
            inherited: &inherited,
            environment: None,
            host_mappings: &global,
        },
    )
    .expect("prepared global override");
    assert_eq!(global_prepared.host_override, Some("::1".parse().expect("v6")));
}
