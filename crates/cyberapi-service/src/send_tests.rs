use super::*;
use cyberapi_core::cookie::parse_set_cookie;
use cyberapi_core::grpc;
use cyberapi_core::model::{ContentType, HttpMethod, KvParam, VariableCategory};
use cyberapi_core::response::{Exchange, HeaderSource, HttpStats};
use cyberapi_core::response::{StreamEnd, StreamInfo};
use cyberapi_core::template::{BaseDir, Env, NoEnv, NoOp, Op, TemplateError};
use cyberapi_http::{SendError, SendFuture};
use cyberapi_store::{MemoryStore, NewCollection, NewVariable};
use pretty_assertions::assert_eq;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

/// Answers a request with its URL's route, else with `answer`, and
/// keeps what it was sent.
struct Engine {
    answer: Result<Exchange, SendError>,
    routes: Mutex<HashMap<String, Exchange>>,
    sent: Mutex<Vec<PreparedRequest>>,
    host_mappings: bool,
}

impl HttpEngine for Engine {
    fn send(&self, request: PreparedRequest) -> SendFuture {
        let routed = self.routes.lock().expect("routes").get(&request.url).cloned();
        if let Ok(mut sent) = self.sent.lock() {
            sent.push(request);
        }
        let answer = routed.map(Ok).unwrap_or_else(|| self.answer.clone());
        Box::pin(async move { answer })
    }

    fn supports_host_mappings(&self) -> bool {
        self.host_mappings
    }
}

struct Files;

impl FileReader for Files {
    fn read(&self, file: &str, _: Option<BaseDir>) -> Result<Vec<u8>, String> {
        match file {
            "token.txt" => Ok(b"from-file".to_vec()),
            _ => Err("no such file".into()),
        }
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

struct Setup {
    storage: Storage,
    engine: Arc<Engine>,
    sender: Sender,
    collection: CollectionId,
}

fn setup(answer: Result<Exchange, SendError>) -> Setup {
    let storage = MemoryStore::new().storage();
    let engine = Arc::new(Engine {
        answer,
        routes: Mutex::default(),
        sent: Mutex::new(Vec::new()),
        host_mappings: false,
    });
    let collection = pollster::block_on(storage.collections().create(NewCollection {
        name: "p".into(),
        ..Default::default()
    }))
    .expect("create")
    .id;
    let sender = Sender {
        storage: storage.clone(),
        engine: engine.clone(),
        files: Arc::new(Files),
        env: Arc::new(NoEnv("no environment in tests")),
        op: Arc::new(NoOp("no 1Password in tests")),
        user_agent: "CyberAPI/test".into(),
        timeouts: Timeouts::default(),
        sending: SendPrefs::default(),
        inherited: Inherited::default(),
        environment: None,
        tokens: Default::default(),
        secrets: Default::default(),
        runtime: Vec::new(),
        cookie_scope: CookieScope::Shared,
        scripts: Default::default(),
    };
    Setup {
        storage,
        engine,
        sender,
        collection,
    }
}

fn variable(setup: &Setup, category: VariableCategory, name: &str, value: &str) {
    pollster::block_on(setup.storage.variables().create(NewVariable {
        collection: setup.collection.clone(),
        category,
        name: name.into(),
        value: value.into(),
        enabled: true,
        environment: None,
    }))
    .expect("create a variable");
}

fn new_api(setup: &Setup, name: &str) -> ItemId {
    pollster::block_on(
        setup
            .storage
            .tree()
            .create_api(setup.collection.clone(), None, name.into()),
    )
    .expect("create an API")
    .item
    .id
}

fn ok(status: u16, body: &str) -> Result<Exchange, SendError> {
    Ok(Exchange {
        status,
        headers: vec![("content-type".into(), "application/json".into())],
        body: body.as_bytes().to_vec(),
        body_size: body.len() as u64,
        ..Default::default()
    })
}

/// A7: every send of a load test told, none kept; one that ends by its
/// count sends that many. A WebSocket is not load tested.
#[test]
fn a_load_test_sends_so_many_and_keeps_none() {
    use cyberapi_core::load::{Limit, Plan};
    let setup = setup(ok(200, "ok"));
    variable(&setup, VariableCategory::Environment, "HOST", "https://api.test");
    let api = new_api(&setup, "ping");
    let samples = Arc::new(Mutex::new(Vec::new()));
    let told = samples.clone();
    let plan = Plan {
        senders: 4,
        limit: Limit::Count(10),
        ..Default::default()
    };
    pollster::block_on(crate::load::load(
        setup.sender.clone(),
        setup.collection.clone(),
        HttpRequest {
            uri: "{{HOST}}/ping".into(),
            ..Default::default()
        },
        Answers::default(),
        plan,
        Arc::new(move |sample| told.lock().expect("samples").push(sample)),
    ))
    .expect("sent");
    let samples = samples.lock().expect("samples");
    assert_eq!(samples.len(), 10);
    assert!(
        samples
            .iter()
            .all(|sample| sample.status == Some(200) && sample.size == 2 && !sample.failed())
    );
    let sent = setup.engine.sent.lock().expect("sent");
    assert_eq!(sent.len(), 10);
    assert!(sent.iter().all(|request| request.url == "https://api.test/ping"));
    let kept = pollster::block_on(setup.storage.history().list(setup.collection.clone(), api)).expect("list");
    assert!(kept.is_empty(), "nothing kept");

    let socket = pollster::block_on(crate::load::load(
        setup.sender.clone(),
        setup.collection.clone(),
        HttpRequest {
            method: HttpMethod::WebSocket,
            uri: "wss://api.test".into(),
            ..Default::default()
        },
        Answers::default(),
        plan,
        Arc::new(|_| {}),
    ));
    assert!(socket.is_err());
}

/// The schema is asked of the API's endpoint as the API is sent — its
/// environment, its headers — and kept nowhere.
#[test]
fn a_schema_is_asked_for_as_the_api_would_be_sent() {
    let answer = r#"{"data": {"__schema": {"queryType": {"name": "Query"}, "types": [
        {"kind": "OBJECT", "name": "Query", "fields": [{"name": "me", "args": [], "type": {"kind": "SCALAR", "name": "ID"}}]}
    ]}}}"#;
    let setup = setup(ok(200, answer));
    variable(&setup, VariableCategory::Environment, "HOST", "https://api.test");
    let api = new_api(&setup, "me");
    let request = HttpRequest {
        method: HttpMethod::Get,
        uri: "{{HOST}}/graphql".into(),
        headers: vec![kv("Authorization", "Bearer t")],
        content_type: ContentType::GraphQl,
        body: GraphQlBody {
            query: "{ me }".into(),
            ..Default::default()
        }
        .to_body(),
        ..Default::default()
    };
    let schema = pollster::block_on(introspect(
        setup.sender.clone(),
        setup.collection.clone(),
        request,
        Answers::default(),
    ))
    .expect("a schema");
    assert_eq!(schema.query.as_deref(), Some("Query"));
    let sent = setup.engine.sent.lock().expect("sent").clone();
    assert_eq!(
        (sent[0].method, sent[0].url.as_str()),
        (HttpMethod::Post, "https://api.test/graphql")
    );
    assert_eq!(sent[0].header("authorization"), Some("Bearer t"));
    let body: serde_json::Value = serde_json::from_slice(&sent[0].body).expect("JSON");
    assert_eq!(body["query"], serde_json::json!(INTROSPECTION_QUERY));
    let history = pollster::block_on(setup.storage.history().list(setup.collection.clone(), api)).expect("list");
    assert!(history.is_empty(), "not kept");

    let refused = setup_refusing();
    let request = HttpRequest {
        uri: "https://api.test/graphql".into(),
        ..Default::default()
    };
    let why = pollster::block_on(introspect(
        refused.sender.clone(),
        refused.collection.clone(),
        request,
        Answers::default(),
    ));
    assert_eq!(why, Err("introspection is off".into()));
}

/// `package shop; message Ask { string id = 1; }
/// service Store { rpc Get(Ask) returns (Ask); rpc Watch(Ask) returns (stream Ask); }`,
/// encoded.
fn shop_proto() -> Vec<u8> {
    use prost::Message as _;
    use prost_types::field_descriptor_proto::{Label, Type};
    prost_types::FileDescriptorProto {
        name: Some("shop.proto".into()),
        package: Some("shop".into()),
        syntax: Some("proto3".into()),
        message_type: vec![prost_types::DescriptorProto {
            name: Some("Ask".into()),
            field: vec![prost_types::FieldDescriptorProto {
                name: Some("id".into()),
                number: Some(1),
                r#type: Some(Type::String as i32),
                label: Some(Label::Optional as i32),
                json_name: Some("id".into()),
                ..Default::default()
            }],
            ..Default::default()
        }],
        service: vec![prost_types::ServiceDescriptorProto {
            name: Some("Store".into()),
            method: vec![
                prost_types::MethodDescriptorProto {
                    name: Some("Get".into()),
                    input_type: Some(".shop.Ask".into()),
                    output_type: Some(".shop.Ask".into()),
                    ..Default::default()
                },
                prost_types::MethodDescriptorProto {
                    name: Some("Watch".into()),
                    input_type: Some(".shop.Ask".into()),
                    output_type: Some(".shop.Ask".into()),
                    server_streaming: Some(true),
                    ..Default::default()
                },
                prost_types::MethodDescriptorProto {
                    name: Some("Upload".into()),
                    input_type: Some(".shop.Ask".into()),
                    output_type: Some(".shop.Ask".into()),
                    client_streaming: Some(true),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }],
        ..Default::default()
    }
    .encode_to_vec()
}

/// A length-delimited field `tag` holding `inner`.
fn field(tag: u32, inner: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    prost::encoding::encode_key(tag, prost::encoding::WireType::LengthDelimited, &mut out);
    prost::encoding::encode_varint(inner.len() as u64, &mut out);
    out.extend_from_slice(inner);
    out
}

/// A gRPC answer: `body` and the trailers with `status`.
fn grpc_answer(body: Vec<u8>, status: &str, message: &str) -> Exchange {
    Exchange {
        status: 200,
        headers: vec![("content-type".into(), "application/grpc".into())],
        body_size: body.len() as u64,
        body,
        trailers: vec![
            ("grpc-status".into(), status.into()),
            ("grpc-message".into(), message.into()),
        ],
        ..Default::default()
    }
}

/// Reflection is asked at v1, then at v1alpha where the server has only
/// that; the definitions it gives encode a call, sent as HTTP/2 to the
/// method's path, whose reply is kept read as JSON.
#[test]
fn a_grpc_call_is_made_with_the_definitions_reflection_gives() {
    let setup = setup(Ok(grpc_answer(Vec::new(), "14", "down")));
    variable(&setup, VariableCategory::Environment, "SHOP", "grpc://shop.test:50051");
    let request = HttpRequest {
        method: HttpMethod::Grpc,
        uri: "{{SHOP}}".into(),
        headers: vec![kv("authorization", "Bearer t")],
        ..Default::default()
    };
    let [v1, v1alpha] = reflection::PATHS.map(|path| format!("http://shop.test:50051{path}"));
    let services = grpc::frame(&field(6, &field(1, &field(1, b"shop.Store"))));
    let files = grpc::frame(&field(4, &field(1, &shop_proto())));
    {
        let mut routes = setup.engine.routes.lock().expect("routes");
        routes.insert(v1.clone(), grpc_answer(Vec::new(), "12", "unknown service"));
        routes.insert(v1alpha.clone(), grpc_answer([services, files].concat(), "0", ""));
    }
    let definitions = pollster::block_on(reflect(
        setup.sender.clone(),
        setup.collection.clone(),
        request.clone(),
        Answers::default(),
    ))
    .expect("definitions");
    assert_eq!(
        definitions
            .methods()
            .iter()
            .map(|m| m.method.as_str())
            .collect::<Vec<_>>(),
        ["Get", "Watch", "Upload"]
    );
    let asked: Vec<_> = setup.engine.sent.lock().expect("sent").drain(..).collect();
    assert_eq!(
        asked.iter().map(|sent| sent.url.as_str()).collect::<Vec<_>>(),
        [v1.as_str(), v1alpha.as_str(), v1alpha.as_str()],
        "v1, then v1alpha's services and their files"
    );
    assert!(asked.iter().all(|sent| sent.header("authorization") == Some("Bearer t")
        && sent.http_version == cyberapi_core::prefs::HttpVersion::Http2));

    // The call, and its reply read as JSON.
    let api = new_api(&setup, "get");
    let call = HttpRequest {
        body: GrpcBody {
            service: "shop.Store".into(),
            method: "Get".into(),
            message: r#"{"id": "7"}"#.into(),
            descriptors: definitions.kept_for("shop.Store").expect("kept"),
            source: grpc::FROM_REFLECTION.into(),
        }
        .to_body(),
        ..request
    };
    let get = "http://shop.test:50051/shop.Store/Get".to_string();
    let reply = grpc::frame(&field(1, b"8"));
    setup
        .engine
        .routes
        .lock()
        .expect("routes")
        .insert(get.clone(), grpc_answer(reply, "0", ""));
    let send_it = |call: &HttpRequest| {
        pollster::block_on(send(
            setup.sender.clone(),
            setup.collection.clone(),
            api.clone(),
            call.clone(),
            Answers::default(),
        ))
        .expect("sent")
    };
    let response = send_it(&call);
    assert_eq!(String::from_utf8_lossy(&response.body), "{\n    \"id\": \"8\"\n}");
    assert_eq!(response.body_kind(), cyberapi_core::response::BodyKind::Json);
    assert_eq!(response.grpc_status().map(|status| status.name()), Some("OK"));
    assert_eq!(
        (response.size(), response.compression()),
        (8, None),
        "as it came: read, not inflated"
    );
    let sent = setup.engine.sent.lock().expect("sent").pop().expect("sent");
    assert_eq!((sent.method, sent.url.as_str()), (HttpMethod::Post, get.as_str()));
    assert_eq!(sent.body, grpc::frame(&field(1, b"7")));

    // E2: a method that streams from the client is not sent from here.
    let upload = HttpRequest {
        body: GrpcBody {
            method: "Upload".into(),
            ..GrpcBody::read(&call.body)
        }
        .to_body(),
        ..call.clone()
    };
    let refused = pollster::block_on(send(
        setup.sender.clone(),
        setup.collection.clone(),
        api.clone(),
        upload,
        Answers::default(),
    ));
    assert_eq!(refused.map(|response| response.status), Err(SendFailure::GrpcStream));

    // A call that failed: its status, no message.
    setup.engine.routes.lock().expect("routes").remove(&get);
    let failed = send_it(&call);
    let status = failed.grpc_status().expect("a status");
    assert_eq!((status.name(), status.message.as_str()), ("UNAVAILABLE", "down"));
    assert!(failed.body.is_empty() && failed.notice.is_none());

    // BUG-8: load tested, a call that fails so is a failure, though
    // its HTTP status is 200.
    let samples = Arc::new(Mutex::new(Vec::new()));
    let told = samples.clone();
    pollster::block_on(crate::load::load(
        setup.sender.clone(),
        setup.collection.clone(),
        call.clone(),
        Answers::default(),
        cyberapi_core::load::Plan {
            senders: 1,
            limit: cyberapi_core::load::Limit::Count(2),
            ..Default::default()
        },
        Arc::new(move |sample| told.lock().expect("samples").push(sample)),
    ))
    .expect("sent");
    let samples = samples.lock().expect("samples");
    assert_eq!(samples.len(), 2);
    assert!(
        samples
            .iter()
            .all(|sample| sample.status == Some(200) && sample.grpc == Some(14) && sample.failed())
    );

    // A reply the definitions do not read is kept as it came, with why.
    setup
        .engine
        .routes
        .lock()
        .expect("routes")
        .insert(get, grpc_answer(grpc::frame(&[0xff]), "0", ""));
    let unread = send_it(&call);
    assert_eq!(unread.body, grpc::frame(&[0xff]));
    assert!(unread.notice.is_some_and(|why| why.contains("not a shop.Ask")));

    // A streamed reply: the call says so, and the replies are kept a
    // line each with when each came.
    let watch = HttpRequest {
        body: GrpcBody {
            method: "Watch".into(),
            ..GrpcBody::read(&call.body)
        }
        .to_body(),
        ..call
    };
    let replies = [grpc::frame(&field(1, b"1")), grpc::frame(&field(1, b"2"))].concat();
    let streamed = Exchange {
        stream: Some(StreamInfo {
            arrivals: vec![(8, 3), (16, 900)],
            ended: StreamEnd::Stopped,
        }),
        ..grpc_answer(replies, "0", "")
    };
    setup
        .engine
        .routes
        .lock()
        .expect("routes")
        .insert("http://shop.test:50051/shop.Store/Watch".into(), streamed);
    let response = send_it(&watch);
    assert!(
        setup
            .engine
            .sent
            .lock()
            .expect("sent")
            .pop()
            .is_some_and(|sent| sent.streams)
    );
    assert_eq!(
        String::from_utf8_lossy(&response.body),
        "{\"id\":\"1\"}\n{\"id\":\"2\"}\n"
    );
    let stream = response.stream.clone().expect("a stream");
    assert_eq!(
        (stream.arrivals, stream.ended),
        (vec![(11, 3), (22, 900)], StreamEnd::Stopped)
    );
    assert!(response.is_stream());
    assert_eq!(response.stream_events()[1].kind(), "Ask");
}

/// An event stream's arrivals and end are kept with its answer.
#[test]
fn a_streams_arrivals_and_end_are_kept() {
    let stream = StreamInfo {
        arrivals: vec![(9, 4), (18, 60)],
        ended: StreamEnd::Stopped,
    };
    let setup = setup(Ok(Exchange {
        status: 200,
        headers: vec![("content-type".into(), "text/event-stream".into())],
        body: b"data: 0\n\ndata: 1\n\n".to_vec(),
        stream: Some(stream.clone()),
        ..Default::default()
    }));
    let api = new_api(&setup, "events");
    let (_stop, stopped) = cyberapi_http::stop_signal();
    let watch = Watch {
        progress: Arc::new(|_| {}),
        stop: stopped,
    };
    let request = HttpRequest {
        uri: "https://api.test/events".into(),
        ..Default::default()
    };
    let response = pollster::block_on(send_watched(
        setup.sender.clone(),
        setup.collection.clone(),
        api.clone(),
        request,
        Answers::default(),
        Some(watch),
    ))
    .expect("sent");
    assert_eq!(response.stream.as_ref(), Some(&stream));
    let kept = pollster::block_on(setup.storage.history().list(setup.collection.clone(), api)).expect("list");
    assert_eq!(kept[0].stream.as_ref(), Some(&stream));
}

fn setup_refusing() -> Setup {
    setup(ok(200, r#"{"errors": [{"message": "introspection is off"}]}"#))
}

/// A3: each pass sends the APIs in order; a row's values and what one
/// API takes from its answer (A2) are read by the requests after it,
/// in place of the project's; every send is kept in the history.
#[test]
fn a_run_hands_what_one_takes_to_the_next() {
    use cyberapi_core::assertions::{Assertion, Extraction, Op, Subject};
    let setup = setup(ok(200, "{}"));
    variable(&setup, VariableCategory::Environment, "HOST", "https://api.test");
    variable(&setup, VariableCategory::Custom, "user", "from the project");
    let login = new_api(&setup, "login");
    let me = new_api(&setup, "me");
    setup.engine.routes.lock().expect("routes").insert(
        "https://api.test/login".into(),
        ok(200, r#"{"token": "t-9"}"#).expect("an answer"),
    );
    let steps = vec![
        crate::RunStep {
            api: login.clone(),
            name: "login".into(),
            request: HttpRequest {
                method: HttpMethod::Post,
                uri: "{{HOST}}/login".into(),
                content_type: ContentType::Json,
                body: r#"{"user": "{{value(user)}}"}"#.into(),
                extractions: vec![Extraction {
                    name: "token".into(),
                    subject: Subject::Json,
                    target: "$.token".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            inherited: Inherited::default(),
            condition: Default::default(),
        },
        crate::RunStep {
            api: me.clone(),
            name: "me".into(),
            request: HttpRequest {
                uri: "{{HOST}}/me".into(),
                headers: vec![kv("Authorization", "Bearer {{value(token)}}")],
                assertions: vec![Assertion {
                    subject: Subject::Status,
                    op: Op::Equals,
                    expected: "201".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            inherited: Inherited::default(),
            condition: Default::default(),
        },
    ];
    let rows = vec![
        vec![("user".to_string(), "ann".to_string())],
        vec![("user".to_string(), "bob".to_string())],
    ];
    let told = Arc::new(Mutex::new(Vec::new()));
    let telling = told.clone();
    pollster::block_on(crate::run(
        setup.sender.clone(),
        setup.collection.clone(),
        steps,
        rows,
        Answers::default(),
        Arc::new(move |result| telling.lock().expect("told").push(result)),
    ));
    let sent = setup.engine.sent.lock().expect("sent").clone();
    let bodies: Vec<String> = sent
        .iter()
        .map(|prepared| String::from_utf8_lossy(&prepared.body).into_owned())
        .collect();
    assert_eq!(
        bodies,
        [r#"{"user": "ann"}"#, "", r#"{"user": "bob"}"#, ""],
        "each pass in order, the row's value read"
    );
    assert_eq!(sent[1].header("Authorization"), Some("Bearer t-9"), "the token taken");
    let told = told.lock().expect("told").clone();
    let places: Vec<(usize, usize)> = told.iter().map(|result| (result.pass, result.step)).collect();
    assert_eq!(places, [(0, 0), (0, 1), (1, 0), (1, 1)]);
    assert_eq!(told[0].extracted, [("token".to_string(), "t-9".to_string())]);
    assert!(told[0].held(), "answered, nothing to check");
    assert!(!told[1].held(), "a 200 where 201 was asked");
    assert!(
        told[0].response.as_ref().expect("answered").body.is_empty(),
        "told as a list shows it"
    );
    let kept = pollster::block_on(setup.storage.history().list(setup.collection.clone(), login)).expect("list");
    assert_eq!(kept.len(), 2, "every send kept");
}

#[test]
fn variables_functions_and_history_come_together() {
    let setup = setup(ok(200, r#"{"token": "t-9"}"#));
    variable(&setup, VariableCategory::Environment, "HOST", "https://api.test");
    variable(&setup, VariableCategory::Custom, "tenant", "acme");
    variable(
        &setup,
        VariableCategory::GlobalRequestHeader,
        "X-Tenant",
        "{{value(tenant)}}",
    );
    let login = new_api(&setup, "login");
    let me = new_api(&setup, "me");

    // The first API's answer is what the second reads.
    let first = pollster::block_on(send(
        setup.sender.clone(),
        setup.collection.clone(),
        login.clone(),
        HttpRequest {
            uri: "{{HOST}}/login".into(),
            ..Default::default()
        },
        Answers::default(),
    ))
    .expect("sent");
    assert_eq!(first.status, Some(200));
    assert!(!first.id.is_empty(), "kept in the history");
    assert!(first.kept());

    let request = HttpRequest {
        method: HttpMethod::Post,
        uri: "{{HOST}}/me".into(),
        content_type: ContentType::Json,
        body: r#"{"file": "{{rtf(token.txt)}}", "picked": "{{of()}}"}"#.into(),
        headers: vec![kv("Authorization", &format!("Bearer {{{{get({login}, token)}}}}"))],
        ..Default::default()
    };
    let second = pollster::block_on(send(
        setup.sender.clone(),
        setup.collection.clone(),
        me.clone(),
        request.clone(),
        Answers {
            file: Some("/tmp/a.png".into()),
            ..Default::default()
        },
    ))
    .expect("sent");

    let sent = setup.engine.sent.lock().expect("sent").clone();
    let prepared = &sent[1];
    assert_eq!(prepared.url, "https://api.test/me");
    assert_eq!(prepared.header("Authorization"), Some("Bearer t-9"));
    assert_eq!(prepared.header("X-Tenant"), Some("acme"));
    assert_eq!(prepared.header("User-Agent"), Some("CyberAPI/test"));
    assert_eq!(
        String::from_utf8_lossy(&prepared.body),
        r#"{"file": "from-file", "picked": "/tmp/a.png"}"#
    );

    // The history keeps the request as the API held it, and where it
    // went.
    assert_eq!(second.request, request);
    assert_eq!(second.url, "https://api.test/me");
    assert!(second.latency >= Duration::from_millis(1));
    let history = pollster::block_on(setup.storage.history().list(setup.collection.clone(), me)).expect("list");
    assert_eq!(history, [second]);
}

#[test]
fn a_prompt_goes_out_as_answered_and_never_unanswered() {
    let setup = setup(ok(200, "{}"));
    variable(
        &setup,
        VariableCategory::GlobalRequestHeader,
        "X-Tenant",
        "{{prompt(tenant, acme)}}",
    );
    let api = new_api(&setup, "verify");
    let request = HttpRequest {
        uri: "https://api.test/verify".into(),
        headers: vec![kv("X-Code", "{{prompt(code)}}")],
        ..Default::default()
    };
    let send_with = |prompts: &[(&str, &str)]| {
        pollster::block_on(send(
            setup.sender.clone(),
            setup.collection.clone(),
            api.clone(),
            request.clone(),
            Answers {
                file: None,
                prompts: prompts.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            },
        ))
    };
    // An AI assistant's send asks no one: nothing goes out.
    assert_eq!(
        send_with(&[("code", "1")]),
        Err(SendFailure::Unanswered {
            labels: vec!["tenant".into()]
        })
    );
    assert!(setup.engine.sent.lock().expect("sent").is_empty());

    send_with(&[("code", "123456"), ("tenant", "beta")]).expect("sent");
    let sent = setup.engine.sent.lock().expect("sent").pop().expect("sent");
    assert_eq!(sent.header("X-Code"), Some("123456"));
    assert_eq!(sent.header("X-Tenant"), Some("beta"));

    // Its code takes what was typed, and the start or the label stands.
    let curl = pollster::block_on(code(
        setup.sender.clone(),
        setup.collection.clone(),
        request.clone(),
        Answers::default(),
        CodeTarget::Curl,
    ))
    .expect("code");
    assert!(
        curl.contains("X-Code: code") && curl.contains("X-Tenant: acme"),
        "{curl}"
    );
}

#[test]
fn env_is_read_for_the_names_written_and_an_unset_one_stops_the_send() {
    struct Machine(Mutex<Vec<Vec<String>>>);
    impl EnvReader for Machine {
        fn read(&self, names: &[String]) -> Env {
            self.0.lock().expect("asked").push(names.to_vec());
            Env::Read(
                names
                    .iter()
                    .map(|name| (name.clone(), (name == "TOKEN").then(|| "t-env".to_string())))
                    .collect(),
            )
        }
    }
    let mut setup = setup(ok(200, "{}"));
    let machine = Arc::new(Machine(Mutex::default()));
    setup.sender.env = machine.clone();
    let api = new_api(&setup, "me");
    let send_with = |headers: Vec<KvParam>| {
        pollster::block_on(send(
            setup.sender.clone(),
            setup.collection.clone(),
            api.clone(),
            HttpRequest {
                uri: "https://api.test/me".into(),
                headers,
                ..Default::default()
            },
            Answers::default(),
        ))
    };
    send_with(vec![kv("Authorization", "Bearer {{env(TOKEN)}}")]).expect("sent");
    let sent = setup.engine.sent.lock().expect("sent").pop().expect("sent");
    assert_eq!(sent.header("Authorization"), Some("Bearer t-env"));

    assert_eq!(
        send_with(vec![kv("X-Key", "{{env(MISSING)}}")]),
        Err(SendFailure::Prepare {
            source: PrepareError::Template {
                source: TemplateError::EnvUnset { name: "MISSING".into() }
            }
        })
    );
    assert!(setup.engine.sent.lock().expect("sent").is_empty(), "not sent");

    // A request without env asks the machine nothing.
    send_with(vec![kv("X-Plain", "1")]).expect("sent");
    assert_eq!(
        *machine.0.lock().expect("asked"),
        [vec!["TOKEN".to_string()], vec!["MISSING".to_string()]]
    );
}

#[test]
fn op_secrets_are_resolved_for_wire_masked_in_history_and_never_leaked_in_code_or_errors() {
    struct Vault(Mutex<Vec<Vec<String>>>);
    impl OpReader for Vault {
        fn read(&self, refs: &[String]) -> Op {
            self.0.lock().expect("asked").push(refs.to_vec());
            Op::Read(
                refs.iter()
                    .map(|r| {
                        (
                            r.clone(),
                            (r == "op://Vault/Item/token").then(|| "op-live-secret-99".to_string()),
                        )
                    })
                    .collect(),
            )
        }
    }
    let mut setup = setup(ok(200, "{}"));
    let vault = Arc::new(Vault(Mutex::default()));
    setup.sender.op = vault.clone();
    let api = new_api(&setup, "op-api");

    // 1. Valid op:// resolves on wire, masks in SentRequest, response.url, and stored history.
    let req = HttpRequest {
        method: HttpMethod::Post,
        uri: r#"https://api.test/items?k={{op("op://Vault/Item/token")}}"#.into(),
        headers: vec![kv("Authorization", r#"Bearer {{op("op://Vault/Item/token")}}"#)],
        content_type: ContentType::Json,
        body: r#"{"secret":"{{op("op://Vault/Item/token")}}"}"#.into(),
        ..Default::default()
    };
    let response = pollster::block_on(send(
        setup.sender.clone(),
        setup.collection.clone(),
        api.clone(),
        req.clone(),
        Answers::default(),
    ))
    .expect("sent");
    let on_wire = setup.engine.sent.lock().expect("sent").pop().expect("sent");
    assert_eq!(on_wire.header("Authorization"), Some("Bearer op-live-secret-99"));
    assert!(on_wire.url.contains("k=op-live-secret-99"), "{}", on_wire.url);
    assert_eq!(
        String::from_utf8_lossy(&on_wire.body),
        r#"{"secret":"op-live-secret-99"}"#
    );

    let kept =
        pollster::block_on(setup.storage.history().list(setup.collection.clone(), api.clone())).expect("history");
    for shown in [&response, &kept[0]] {
        assert!(!shown.url.contains("op-live-secret-99"), "{}", shown.url);
        assert!(shown.url.contains(secrets::MASK), "{}", shown.url);
        let sent = shown.sent.as_ref().expect("sent");
        assert!(!sent.url.contains("op-live-secret-99"), "{}", sent.url);
        let auth = sent.headers.iter().find(|h| h.name == "Authorization").expect("auth");
        assert_eq!(auth.value, "Bearer ••••");
        assert_eq!(sent.body.as_deref(), Some(r#"{"secret":"••••"}"#));
    }

    // 2. Copy as code NEVER calls OpReader or embeds the resolved secret.
    let curl = pollster::block_on(code(
        setup.sender.clone(),
        setup.collection.clone(),
        req,
        Answers::default(),
        CodeTarget::Curl,
    ))
    .expect("code");
    assert!(!curl.contains("op-live-secret-99"), "{curl}");
    assert!(curl.contains("<op://Vault/Item/token>"), "{curl}");
    assert_eq!(vault.0.lock().expect("asked").len(), 1, "code did not invoke OpReader");
}

#[test]
fn op_rejects_missing_bad_prefix_and_noop_before_network() {
    struct Vault;
    impl OpReader for Vault {
        fn read(&self, refs: &[String]) -> Op {
            Op::Read(refs.iter().map(|r| (r.clone(), None)).collect())
        }
    }
    let mut setup = setup(ok(200, "{}"));
    setup.sender.op = Arc::new(Vault);
    let api = new_api(&setup, "op-err");

    let missing = HttpRequest {
        uri: "https://api.test/items".into(),
        headers: vec![kv("X-Key", r#"{{op("op://Vault/Item/missing")}}"#)],
        ..Default::default()
    };
    assert_eq!(
        pollster::block_on(send(
            setup.sender.clone(),
            setup.collection.clone(),
            api.clone(),
            missing,
            Answers::default(),
        )),
        Err(SendFailure::Prepare {
            source: PrepareError::Template {
                source: TemplateError::OpUnset {
                    reference: "op://Vault/Item/missing".into(),
                }
            }
        })
    );
    assert!(setup.engine.sent.lock().expect("sent").is_empty());

    let bad_prefix = HttpRequest {
        uri: "https://api.test/items".into(),
        headers: vec![kv("X-Key", r#"{{op("http://not-op")}}"#)],
        ..Default::default()
    };
    assert!(matches!(
        pollster::block_on(send(
            setup.sender.clone(),
            setup.collection.clone(),
            api.clone(),
            bad_prefix,
            Answers::default(),
        )),
        Err(SendFailure::Prepare {
            source: PrepareError::Template {
                source: TemplateError::Params { .. }
            }
        })
    ));

    let noop_sender = Sender {
        op: Arc::new(NoOp("op disabled")),
        ..setup.sender.clone()
    };
    let valid = HttpRequest {
        uri: "https://api.test/items".into(),
        headers: vec![kv("X-Key", r#"{{op("op://Vault/Item/token")}}"#)],
        ..Default::default()
    };
    assert_eq!(
        pollster::block_on(send(
            noop_sender,
            setup.collection.clone(),
            api,
            valid,
            Answers::default(),
        )),
        Err(SendFailure::Prepare {
            source: PrepareError::Template {
                source: TemplateError::OpUnread {
                    reference: "op://Vault/Item/token".into(),
                    message: "op disabled".into(),
                }
            }
        })
    );
}

/// C2: a 401 that asks for Digest is answered once, and the answer is
/// what the history keeps; a request with its own Authorization, or a
/// challenge not answered, ends at the 401.
#[test]
fn a_digest_challenge_is_answered_once() {
    struct Camera {
        qop: &'static str,
        asked: Mutex<Vec<PreparedRequest>>,
    }
    impl HttpEngine for Camera {
        fn send(&self, request: PreparedRequest) -> SendFuture {
            self.asked.lock().expect("asked").push(request.clone());
            let answer = match request.header("authorization") {
                Some(signed) if signed.starts_with("Digest ") => ok(200, "{}"),
                _ => Ok(Exchange {
                    status: 401,
                    headers: vec![(
                        "www-authenticate".into(),
                        format!(
                            r#"Digest realm="cam", nonce="n1", qop="{}", algorithm=SHA-256"#,
                            self.qop
                        ),
                    )],
                    ..Default::default()
                }),
            };
            Box::pin(async move { answer })
        }
    }
    let setup = setup(ok(200, "{}"));
    let api = new_api(&setup, "camera");
    let send_to = |setup: &Setup, qop: &'static str, headers: Vec<KvParam>| {
        let camera = Arc::new(Camera {
            qop,
            asked: Mutex::default(),
        });
        let sender = Sender {
            engine: camera.clone(),
            ..setup.sender.clone()
        };
        let response = pollster::block_on(send(
            sender,
            setup.collection.clone(),
            api.clone(),
            HttpRequest {
                uri: "http://cam.test/ISAPI/info?x=1".into(),
                headers,
                auth: cyberapi_core::auth::Auth::Digest {
                    username: "admin".into(),
                    password: "secret".into(),
                },
                ..Default::default()
            },
            Answers::default(),
        ))
        .expect("sent");
        let asked = camera.asked.lock().expect("asked").clone();
        (response, asked)
    };

    let (response, asked) = send_to(&setup, "auth", Vec::new());
    assert_eq!(response.status, Some(200));
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0].header("authorization"), None, "asked first without");
    let signed = asked[1].header("authorization").expect("signed");
    assert!(
        signed.starts_with(
            r#"Digest username="admin", realm="cam", nonce="n1", uri="/ISAPI/info?x=1", algorithm=SHA-256, response=""#
        ),
        "{signed}"
    );
    let sent = response.sent.expect("sent");
    let header = sent.headers.iter().find(|h| h.name == "Authorization").expect("kept");
    assert_eq!(header.from, HeaderSource::Auth);

    // The request's own Authorization wins: no Digest.
    let (response, asked) = send_to(&setup, "auth", vec![kv("Authorization", "Bearer mine")]);
    assert_eq!((response.status, asked.len()), (Some(401), 1));

    // A challenge it does not answer: the 401, and why.
    let (response, asked) = send_to(&setup, "auth-int", Vec::new());
    assert_eq!((response.status, asked.len()), (Some(401), 1));
    assert!(response.notice.expect("why").contains("qop auth-int"));
}

/// C4: a token is asked for once and kept; one the API refuses is
/// asked for again, with the refresh token first; a token that cannot
/// be had is the answer, and why. Code takes the kept one, asking none.
#[test]
fn an_oauth_token_is_asked_for_once_and_again_when_refused() {
    /// Gives t1, t2…, and takes only the newest.
    struct Id {
        given: Mutex<u32>,
        fails: bool,
        asked: Mutex<Vec<PreparedRequest>>,
    }
    impl HttpEngine for Id {
        fn send(&self, request: PreparedRequest) -> SendFuture {
            self.asked.lock().expect("asked").push(request.clone());
            let mut given = self.given.lock().expect("given");
            let answer = match request.url.as_str() {
                "https://id.test/token" if self.fails => ok(401, r#"{"error":"invalid_client"}"#),
                "https://id.test/token" => {
                    *given += 1;
                    ok(
                        200,
                        &format!(
                            r#"{{"access_token":"t{0}","expires_in":3600,"refresh_token":"r{0}"}}"#,
                            *given
                        ),
                    )
                }
                _ if request.header("authorization") == Some(&format!("Bearer t{given}")) => ok(200, "{}"),
                _ => ok(401, "{}"),
            };
            Box::pin(async move { answer })
        }
    }
    let setup = setup(ok(200, "{}"));
    let api = new_api(&setup, "oauth");
    let request = HttpRequest {
        uri: "https://api.test/a".into(),
        auth: cyberapi_core::auth::Auth::from(cyberapi_core::oauth::OAuth2 {
            token_url: "https://id.test/token".into(),
            client_id: "app".into(),
            client_secret: "s".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let id = Arc::new(Id {
        given: Mutex::new(0),
        fails: false,
        asked: Mutex::default(),
    });
    let sender = Sender {
        engine: id.clone(),
        ..setup.sender.clone()
    };
    let send_one = |sender: &Sender| {
        pollster::block_on(send(
            sender.clone(),
            setup.collection.clone(),
            api.clone(),
            request.clone(),
            Answers::default(),
        ))
        .expect("sent")
    };
    let asked = |id: &Id| -> Vec<(String, String)> {
        id.asked
            .lock()
            .expect("asked")
            .drain(..)
            .map(|asked| {
                let said = match asked.url.as_str() {
                    "https://id.test/token" => String::from_utf8_lossy(&asked.body).to_string(),
                    _ => asked.header("authorization").unwrap_or_default().to_string(),
                };
                (asked.url, said)
            })
            .collect()
    };

    let response = send_one(&sender);
    assert_eq!(response.status, Some(200));
    assert_eq!(
        asked(&id),
        [
            (
                "https://id.test/token".to_string(),
                "grant_type=client_credentials".to_string()
            ),
            ("https://api.test/a".into(), "Bearer t1".into()),
        ]
    );
    let sent = response.sent.expect("sent");
    let header = sent.headers.iter().find(|h| h.name == "Authorization").expect("kept");
    assert_eq!(header.from, HeaderSource::Auth, "masked as the auth's");

    // Kept: not asked for again.
    assert_eq!(send_one(&sender).status, Some(200));
    assert_eq!(
        asked(&id),
        [("https://api.test/a".to_string(), "Bearer t1".to_string())]
    );

    // Refused: refreshed, and sent again once.
    *id.given.lock().expect("given") = 5;
    assert_eq!(send_one(&sender).status, Some(200));
    assert_eq!(
        asked(&id),
        [
            ("https://api.test/a".to_string(), "Bearer t1".to_string()),
            (
                "https://id.test/token".into(),
                "grant_type=refresh_token&refresh_token=r1".into()
            ),
            ("https://api.test/a".into(), "Bearer t6".into()),
        ]
    );

    // Code takes the kept token; with none kept, says where one is had.
    let code_of = |sender: &Sender| {
        pollster::block_on(code(
            sender.clone(),
            setup.collection.clone(),
            request.clone(),
            Answers::default(),
            CodeTarget::Curl,
        ))
        .expect("code")
    };
    assert!(code_of(&sender).contains("Authorization: Bearer t6"));
    let fresh = Sender {
        tokens: Default::default(),
        ..sender.clone()
    };
    assert!(code_of(&fresh).contains("Bearer <an access token from https://id.test/token>"));
    assert_eq!(asked(&id), [], "code asks for none");

    // No token: nothing goes to the API, and the answer says why.
    let refusing = Arc::new(Id {
        given: Mutex::new(0),
        fails: true,
        asked: Mutex::default(),
    });
    let response = send_one(&Sender {
        engine: refusing.clone(),
        tokens: Default::default(),
        ..sender.clone()
    });
    assert_eq!(response.status, None);
    assert_eq!(
        response.error.as_deref(),
        Some("OAuth 2.0: no token from https://id.test/token: 401 invalid_client")
    );
    assert_eq!(asked(&refusing).len(), 1);
}

/// C4: an authorization code is not posted as client credentials. With
/// no refresh token, nothing is sent and the answer says to authorize
/// in the desktop app. Exchanging a code keeps the token the next send
/// uses, and that send does not ask the token endpoint again.
#[test]
fn an_authorization_code_is_not_asked_until_the_desktop_has_one() {
    struct Id(Mutex<Vec<PreparedRequest>>);
    impl HttpEngine for Id {
        fn send(&self, request: PreparedRequest) -> SendFuture {
            self.0.lock().expect("asked").push(request.clone());
            let answer = if request.url == "https://id.test/token" {
                ok(200, r#"{"access_token":"t1","expires_in":3600,"refresh_token":"r1"}"#)
            } else if request.header("authorization") == Some("Bearer t1") {
                ok(200, "{}")
            } else {
                ok(401, "{}")
            };
            Box::pin(async move { answer })
        }
    }
    let setup = setup(ok(200, "{}"));
    let api = new_api(&setup, "code");
    let request = HttpRequest {
        uri: "https://api.test/a".into(),
        auth: cyberapi_core::auth::Auth::from(cyberapi_core::oauth::OAuth2 {
            grant: cyberapi_core::oauth::Grant::AuthorizationCode,
            authorization_url: "https://id.test/authorize".into(),
            token_url: "https://id.test/token".into(),
            client_id: "app".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let id = Arc::new(Id(Mutex::default()));
    let sender = Sender {
        engine: id.clone(),
        tokens: Default::default(),
        ..setup.sender.clone()
    };
    let response = pollster::block_on(send(
        sender.clone(),
        setup.collection.clone(),
        api.clone(),
        request.clone(),
        Answers::default(),
    ))
    .expect("sent");
    assert_eq!(response.status, None);
    assert_eq!(
        response.error.as_deref(),
        Some("OAuth 2.0: authorize this API in the desktop app first")
    );
    assert!(id.0.lock().expect("asked").is_empty(), "no client_credentials post");

    let grant = pollster::block_on(crate::oauth::prepare_code(
        &sender,
        &setup.collection,
        &request,
        &Answers::default(),
    ))
    .expect("prepared");
    let url = grant.authorize_url(8765).expect("authorize url");
    assert!(url.contains("response_type=code"), "{url}");
    assert!(url.contains("code_challenge_method=S256"), "{url}");
    assert!(
        url.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A8765%2Fcallback"),
        "{url}"
    );
    pollster::block_on(crate::oauth::exchange_code(&sender, &grant, 8765, "abc")).expect("exchanged");
    let asked = id.0.lock().expect("asked").drain(..).collect::<Vec<_>>();
    assert_eq!(asked.len(), 1);
    let body = String::from_utf8(asked[0].body.clone()).expect("form");
    assert!(body.starts_with("grant_type=authorization_code"), "{body}");
    assert!(body.contains("code=abc"), "{body}");
    assert!(
        body.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A8765%2Fcallback"),
        "{body}"
    );
    assert!(body.contains("code_verifier="), "{body}");
    assert!(!body.contains("client_credentials"), "{body}");
    assert!(!body.contains("scope="), "{body}");

    let response =
        pollster::block_on(send(sender, setup.collection.clone(), api, request, Answers::default())).expect("sent");
    assert_eq!(response.status, Some(200));
    let asked = id.0.lock().expect("asked").drain(..).collect::<Vec<_>>();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].url, "https://api.test/a");
    assert_eq!(asked[0].header("authorization"), Some("Bearer t1"));
}

/// C4: the app's tokens are the reader's, kept in their store under a
/// hash: after a restart the kept one signs, and none is asked for.
#[test]
fn the_apps_oauth_tokens_outlive_it() {
    struct Id(Mutex<usize>);
    impl HttpEngine for Id {
        fn send(&self, request: PreparedRequest) -> SendFuture {
            let answer = if request.url == "https://id.test/token" {
                *self.0.lock().expect("asked") += 1;
                ok(200, r#"{"access_token":"t1","expires_in":3600}"#)
            } else if request.header("authorization") == Some("Bearer t1") {
                ok(200, "{}")
            } else {
                ok(401, "{}")
            };
            Box::pin(async move { answer })
        }
    }
    let setup = setup(ok(200, "{}"));
    let api = new_api(&setup, "kept");
    let request = HttpRequest {
        uri: "https://api.test/a".into(),
        auth: cyberapi_core::auth::Auth::from(cyberapi_core::oauth::OAuth2 {
            token_url: "https://id.test/token".into(),
            client_id: "app".into(),
            client_secret: "the-secret".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let id = Arc::new(Id(Mutex::new(0)));
    let send_with_tokens = |tokens: Arc<Tokens>| {
        pollster::block_on(send(
            Sender {
                engine: id.clone(),
                tokens,
                ..setup.sender.clone()
            },
            setup.collection.clone(),
            api.clone(),
            request.clone(),
            Answers::default(),
        ))
        .expect("sent")
    };
    assert_eq!(send_with_tokens(Arc::new(Tokens::stored())).status, Some(200));
    assert_eq!(*id.0.lock().expect("asked"), 1);
    let kept = pollster::block_on(setup.storage.prefs().oauth_tokens()).expect("kept");
    assert_eq!(kept.0.len(), 1);
    let (key, token) = kept.0.iter().next().expect("one");
    assert_eq!(key.len(), 64);
    assert_eq!(token.access_token, "t1");
    assert!(token.expires_at.is_some());
    let doc = serde_json::to_string(&kept).expect("JSON");
    assert!(!doc.contains("the-secret") && !doc.contains("id.test"), "{doc}");

    // As the app starts again: the kept one signs.
    assert_eq!(send_with_tokens(Arc::new(Tokens::stored())).status, Some(200));
    assert_eq!(*id.0.lock().expect("asked"), 1, "none asked for");
    // A run's live in memory alone.
    assert_eq!(send_with_tokens(Arc::new(Tokens::default())).status, Some(200));
    assert_eq!(*id.0.lock().expect("asked"), 2);
}

/// D3: a secret variable's value is the reader's, filled in as it is
/// sent; what the history keeps of the request has it masked.
#[test]
fn secret_values_are_filled_in_and_kept_masked() {
    let setup = setup(ok(200, "{}"));
    variable(&setup, VariableCategory::Custom, "key", "");
    let key = pollster::block_on(
        setup
            .storage
            .variables()
            .list(setup.collection.clone(), VariableCategory::Custom),
    )
    .expect("variables")[0]
        .id
        .clone();
    let api = new_api(&setup, "secret");
    let sender = Sender {
        secrets: SecretValues(std::collections::BTreeMap::from([(key, "s3cret-key".to_string())])),
        ..setup.sender.clone()
    };
    let response = pollster::block_on(send(
        sender,
        setup.collection.clone(),
        api.clone(),
        HttpRequest {
            uri: "http://a.test/x".into(),
            headers: vec![kv("X-Key", "{{value(key)}}")],
            query: vec![kv("k", "{{value(key)}}")],
            ..Default::default()
        },
        Answers::default(),
    ))
    .expect("sent");
    let asked = setup.engine.sent.lock().expect("sent")[0].clone();
    assert_eq!(asked.header("x-key"), Some("s3cret-key"));
    assert!(asked.url.ends_with("k=s3cret-key"), "{}", asked.url);
    let kept = pollster::block_on(setup.storage.history().list(setup.collection.clone(), api)).expect("history");
    for shown in [&response, &kept[0]] {
        let sent = shown.sent.as_ref().expect("sent");
        let header = sent.headers.iter().find(|h| h.name == "X-Key").expect("header");
        assert_eq!(header.value, secrets::MASK);
        assert!(
            !sent.url.contains("s3cret") && !shown.url.contains("s3cret"),
            "{}",
            sent.url
        );
    }
}

#[test]
fn cookies_come_back_with_later_requests() {
    let setup = setup(Ok(Exchange {
        status: 200,
        headers: vec![
            ("set-cookie".into(), "sid=s-1; Path=/; HttpOnly".into()),
            ("set-cookie".into(), "other=o; Domain=elsewhere.test".into()),
        ],
        ..Default::default()
    }));
    let api = new_api(&setup, "login");
    let request = |uri: &str, headers: Vec<KvParam>| HttpRequest {
        uri: uri.into(),
        headers,
        ..Default::default()
    };
    let send_one = |request: HttpRequest| {
        pollster::block_on(send(
            setup.sender.clone(),
            setup.collection.clone(),
            api.clone(),
            request,
            Answers::default(),
        ))
        .expect("sent")
    };
    send_one(request("https://api.test/login", vec![]));
    let jar = pollster::block_on(setup.storage.cookies().list(CookieScope::Shared)).expect("cookies");
    assert_eq!(jar.len(), 1, "a cookie for another site is not kept: {jar:?}");
    assert_eq!((jar[0].name.as_str(), jar[0].domain.as_str()), ("sid", "api.test"));

    let jars = send_one(request("https://api.test/me", vec![]));
    send_one(request("https://other.test/", vec![]));
    let own = send_one(request("https://api.test/me", vec![kv("Cookie", "mine=1")]));
    let sent = setup.engine.sent.lock().expect("sent").clone();
    assert_eq!(sent[1].header("cookie"), Some("sid=s-1"));
    assert_eq!(sent[2].header("cookie"), None);
    assert_eq!(sent[3].header("cookie"), Some("mine=1"), "the request's own wins");
    // #58: the history says what went, and where its cookie came from.
    let cookie = |response: &HttpResponse| {
        let sent = response.sent.as_ref().expect("kept as sent");
        sent.headers
            .iter()
            .find(|header| header.name.eq_ignore_ascii_case("cookie"))
            .map(|header| (header.value.clone(), header.from))
    };
    assert_eq!(cookie(&jars), Some(("sid=s-1".into(), HeaderSource::Cookie)));
    assert_eq!(cookie(&own), Some(("mine=1".into(), HeaderSource::Request)));
    let kept =
        pollster::block_on(setup.storage.history().list(setup.collection.clone(), api.clone())).expect("history");
    assert!(kept.iter().all(|response| response.sent.is_some()));

    // R19: isolated project scope keeps cookies out of the shared jar.
    let project_sender = Sender {
        cookie_scope: CookieScope::Project(setup.collection.clone()),
        ..setup.sender.clone()
    };
    let isolated_login = setup_request_exchange(
        &project_sender,
        &setup.collection,
        &api,
        request("https://isolated.test/login", vec![]),
    );
    assert_eq!(isolated_login.status, Some(200));
    assert!(
        pollster::block_on(setup.storage.cookies().list(CookieScope::Shared))
            .expect("shared cookies")
            .iter()
            .all(|c| c.domain != "isolated.test")
    );
    assert_eq!(
        pollster::block_on(
            setup
                .storage
                .cookies()
                .list(CookieScope::Project(setup.collection.clone()))
        )
        .expect("project cookies")
        .len(),
        1
    );
}

fn setup_request_exchange(
    sender: &Sender,
    collection: &cyberapi_core::CollectionId,
    api: &ItemId,
    request: HttpRequest,
) -> HttpResponse {
    pollster::block_on(send(
        sender.clone(),
        collection.clone(),
        api.clone(),
        request,
        Answers::default(),
    ))
    .expect("sent")
}

fn redirect(to: &str, cookie: Option<&str>) -> Exchange {
    let mut headers = vec![("location".to_string(), to.to_string())];
    headers.extend(cookie.map(|cookie| ("set-cookie".to_string(), cookie.to_string())));
    Exchange {
        status: 302,
        headers,
        stats: HttpStats {
            total: Duration::from_millis(30),
            ..Default::default()
        },
        ..Default::default()
    }
}

fn route(setup: &Setup, url: &str, exchange: Exchange) {
    setup.engine.routes.lock().expect("routes").insert(url.into(), exchange);
}

fn send_to(setup: &Setup, method: HttpMethod, uri: &str) -> HttpResponse {
    let api = new_api(setup, "a");
    pollster::block_on(send(
        setup.sender.clone(),
        setup.collection.clone(),
        api,
        HttpRequest {
            method,
            uri: uri.into(),
            content_type: ContentType::Json,
            body: "{}".into(),
            ..Default::default()
        },
        Answers::default(),
    ))
    .expect("sent")
}

/// #71: an API's own settings stand in for the reader's.
#[test]
fn an_apis_own_settings_go_out_with_it() {
    let setup = setup(Ok(Exchange {
        status: 200,
        body: b"me".to_vec(),
        ..Default::default()
    }));
    route(&setup, "https://api.test/login", redirect("/me", None));
    let api = new_api(&setup, "login");
    let request = HttpRequest {
        method: HttpMethod::Get,
        uri: "https://api.test/login".into(),
        settings: cyberapi_core::prefs::RequestSettings {
            timeouts: Timeouts {
                connect: 3,
                ..Timeouts::default()
            },
            follow_redirects: Some(true),
            accept_invalid_certs: Some(true),
            http_version: Some(cyberapi_core::prefs::HttpVersion::Http1),
        },
        ..Default::default()
    };
    // The reader's settings follow no redirect and check certificates.
    assert!(!setup.sender.sending.follow_redirects && !setup.sender.sending.accept_invalid_certs);
    let answer = pollster::block_on(send(
        setup.sender.clone(),
        setup.collection.clone(),
        api,
        request.clone(),
        Answers::default(),
    ))
    .expect("sent");
    assert_eq!(answer.status, Some(200), "followed, as the API says");
    let sent = setup.engine.sent.lock().expect("sent").clone();
    assert!(sent.iter().all(|hop| hop.accept_invalid_certs));
    assert!(
        sent.iter()
            .all(|hop| hop.http_version == cyberapi_core::prefs::HttpVersion::Http1)
    );
    assert_eq!(sent[0].timeouts.connect, 3);
    assert_eq!(
        sent[0].timeouts.read,
        Timeouts::DEFAULT_READ,
        "not set here: the reader's"
    );
    // Its code too: curl follows and takes any certificate.
    let curl = pollster::block_on(code(
        setup.sender.clone(),
        setup.collection.clone(),
        request,
        Answers::default(),
        CodeTarget::Curl,
    ))
    .expect("code");
    assert!(
        curl.contains("--location") && curl.contains("--insecure") && curl.contains("--http1.1"),
        "{curl}"
    );
}

/// #66: what the API takes from its folders and project goes out with
/// it, and the history says where each header came from.
#[test]
fn an_api_sends_what_it_inherits() {
    let mut setup = setup(Ok(Exchange {
        status: 200,
        ..Default::default()
    }));
    setup.sender.inherited = Inherited {
        headers: vec![KvParam {
            key: "X-Team".into(),
            value: "users".into(),
            enabled: true,
            ..Default::default()
        }],
        auth: cyberapi_core::auth::Auth::Bearer { token: "t0".into() },
        ..Default::default()
    };
    let api = new_api(&setup, "me");
    let request = HttpRequest {
        uri: "https://api.test/me".into(),
        ..Default::default()
    };
    let answer = pollster::block_on(send(
        setup.sender.clone(),
        setup.collection.clone(),
        api,
        request.clone(),
        Answers::default(),
    ))
    .expect("sent");
    let sent = setup.engine.sent.lock().expect("sent")[0].clone();
    assert_eq!(sent.header("x-team"), Some("users"));
    assert_eq!(sent.header("authorization"), Some("Bearer t0"));
    let from = |name: &str| {
        answer
            .sent
            .as_ref()
            .and_then(|sent| {
                sent.headers
                    .iter()
                    .find(|header| header.name.eq_ignore_ascii_case(name))
            })
            .map(|header| header.from)
    };
    assert_eq!(from("x-team"), Some(HeaderSource::Folder));
    assert_eq!(from("authorization"), Some(HeaderSource::Auth));
    // Its code too.
    let curl = pollster::block_on(code(
        setup.sender.clone(),
        setup.collection.clone(),
        request,
        Answers::default(),
        CodeTarget::Curl,
    ))
    .expect("code");
    assert!(curl.contains("X-Team: users") && curl.contains("Bearer t0"), "{curl}");
}

/// D5: a folder's variables and the API's own stand in for the
/// environment's and the project's custom ones of the same names, the
/// API's before the folder's.
#[test]
fn an_api_reads_its_own_and_its_folders_variables() {
    let mut setup = setup(Ok(Exchange {
        status: 200,
        ..Default::default()
    }));
    variable(&setup, VariableCategory::Environment, "HOST", "https://shared.test");
    variable(&setup, VariableCategory::Custom, "team", "project");
    variable(&setup, VariableCategory::Custom, "page", "0");
    let kv = |key: &str, value: &str| KvParam {
        key: key.into(),
        value: value.into(),
        enabled: true,
        ..Default::default()
    };
    setup.sender.inherited = Inherited {
        variables: vec![kv("HOST", "https://folder.test"), kv("team", "folder"), kv("page", "1")],
        ..Default::default()
    };
    let api = new_api(&setup, "list");
    let request = HttpRequest {
        uri: "{{HOST}}/list".into(),
        query: vec![kv("team", "{{value(team)}}"), kv("page", "{{value(page)}}")],
        variables: vec![kv("page", "2")],
        ..Default::default()
    };
    pollster::block_on(send(
        setup.sender.clone(),
        setup.collection.clone(),
        api,
        request,
        Answers::default(),
    ))
    .expect("sent");
    let sent = setup.engine.sent.lock().expect("sent")[0].clone();
    assert_eq!(sent.url, "https://folder.test/list?team=folder&page=2");
}

/// #61: in a named environment, its variables stand in for the shared
/// ones; a prefix neither has says which environment it was sent in.
#[test]
fn an_api_is_sent_in_the_readers_environment() {
    let mut setup = setup(Ok(Exchange {
        status: 200,
        ..Default::default()
    }));
    variable(&setup, VariableCategory::Environment, "HOST", "https://shared.test");
    let prod = pollster::block_on(
        setup
            .storage
            .variables()
            .create_environment(setup.collection.clone(), "prod".into()),
    )
    .expect("an environment");
    pollster::block_on(setup.storage.variables().create(NewVariable {
        collection: setup.collection.clone(),
        category: VariableCategory::Environment,
        name: "HOST".into(),
        value: "https://prod.test".into(),
        enabled: true,
        environment: Some(prod.id.clone()),
    }))
    .expect("prod's HOST");
    let api = new_api(&setup, "me");
    let request = HttpRequest {
        uri: "{{HOST}}/me".into(),
        ..Default::default()
    };
    let send_in = |setup: &Setup, request: &HttpRequest| {
        pollster::block_on(send(
            setup.sender.clone(),
            setup.collection.clone(),
            api.clone(),
            request.clone(),
            Answers::default(),
        ))
    };
    send_in(&setup, &request).expect("sent");
    setup.sender.environment = Some(prod.clone());
    send_in(&setup, &request).expect("sent");
    let urls: Vec<String> = setup
        .engine
        .sent
        .lock()
        .expect("sent")
        .iter()
        .map(|sent| sent.url.clone())
        .collect();
    assert_eq!(urls, ["https://shared.test/me", "https://prod.test/me"]);
    let missing = HttpRequest {
        uri: "{{API}}/me".into(),
        ..Default::default()
    };
    match send_in(&setup, &missing) {
        Err(SendFailure::Prepare {
            source: send::PrepareError::Environment { name, within },
        }) => assert_eq!((name.as_str(), within.as_deref()), ("API", Some("prod"))),
        other => panic!("expected the prefix missing in prod, got {other:?}"),
    }
}

#[test]
fn redirects_are_answers_unless_followed() {
    let mut setup = setup(Ok(Exchange {
        status: 200,
        body: b"me".to_vec(),
        stats: HttpStats {
            total: Duration::from_millis(20),
            ..Default::default()
        },
        ..Default::default()
    }));
    route(&setup, "https://api.test/login", redirect("/me", Some("sid=1; Path=/")));
    let answer = send_to(&setup, HttpMethod::Post, "https://api.test/login");
    assert_eq!(answer.status, Some(302), "not followed by default");
    assert_eq!(setup.engine.sent.lock().expect("sent").len(), 1);

    setup.sender.sending.follow_redirects = true;
    let answer = send_to(&setup, HttpMethod::Post, "https://api.test/login");
    assert_eq!(answer.status, Some(200));
    assert_eq!(answer.body, b"me".to_vec());
    assert_eq!(answer.url, "https://api.test/me", "where the answer came from");
    assert_eq!(answer.request.method, HttpMethod::Post, "the request kept is the API's");
    assert_eq!(answer.latency, Duration::from_millis(50), "every hop's time");
    let sent = setup.engine.sent.lock().expect("sent").clone();
    let me = &sent[2];
    assert_eq!((me.method, me.body.is_empty()), (HttpMethod::Get, true));
    assert_eq!(
        me.header("cookie"),
        Some("sid=1"),
        "the first hop's cookie goes to the next"
    );
    let kept = pollster::block_on(
        setup
            .storage
            .history()
            .list(setup.collection.clone(), answer.api.clone()),
    )
    .expect("history");
    assert_eq!(kept.len(), 1, "one answer per send, not one per hop");
}

#[test]
fn each_hop_gets_the_jars_cookies_for_where_it_goes() {
    let mut setup = setup(ok(200, "{}"));
    setup.sender.sending.follow_redirects = true;
    pollster::block_on(setup.storage.cookies().put(
        CookieScope::Shared,
        vec![
            parse_set_cookie("a=1", &url::Url::parse("https://a.test/").expect("url"), now()).expect("cookie"),
            parse_set_cookie("b=2", &url::Url::parse("https://b.test/").expect("url"), now()).expect("cookie"),
        ],
    ))
    .expect("cookies");
    route(&setup, "https://a.test/", redirect("https://b.test/", None));
    route(&setup, "https://a.test/mine", redirect("/", None));
    send_to(&setup, HttpMethod::Get, "https://a.test/");
    let sent = setup.engine.sent.lock().expect("sent").clone();
    assert_eq!(sent[0].header("cookie"), Some("a=1"));
    assert_eq!(sent[1].header("cookie"), Some("b=2"));

    // The request's own Cookie stays with its origin, then the jar's go.
    let api = new_api(&setup, "mine");
    pollster::block_on(send(
        setup.sender.clone(),
        setup.collection.clone(),
        api,
        HttpRequest {
            uri: "https://a.test/mine".into(),
            headers: vec![kv("Cookie", "mine=1")],
            ..Default::default()
        },
        Answers::default(),
    ))
    .expect("sent");
    let sent = setup.engine.sent.lock().expect("sent").clone();
    let cookies: Vec<_> = sent[2..].iter().map(|request| request.header("cookie")).collect();
    assert_eq!(cookies, vec![Some("mine=1"), Some("mine=1"), Some("b=2")]);
}

/// B3: an import's text fetched: redirects followed whatever the
/// settings say, nothing kept; why when there is none.
#[test]
fn a_fetch_follows_redirects_and_keeps_nothing() {
    let setup = setup(ok(200, "openapi: 3.0.0"));
    route(&setup, "https://specs.test/latest", redirect("/v2.yaml", None));
    let fetch = |url: &str| pollster::block_on(fetch_text(setup.sender.clone(), url.into()));
    assert_eq!(fetch(" https://specs.test/latest ").as_deref(), Ok("openapi: 3.0.0"));
    let sent = setup.engine.sent.lock().expect("sent").clone();
    assert_eq!(
        sent.iter().map(|request| request.url.as_str()).collect::<Vec<_>>(),
        ["https://specs.test/latest", "https://specs.test/v2.yaml"]
    );
    assert_eq!(sent[0].header("user-agent"), Some("CyberAPI/test"));
    assert_eq!(sent[0].header("cookie"), None);
    assert!(
        pollster::block_on(setup.storage.cookies().list(CookieScope::Shared))
            .expect("cookies")
            .is_empty()
    );
    route(&setup, "https://specs.test/gone", ok(404, "no").expect("an answer"));
    assert_eq!(
        fetch("https://specs.test/gone"),
        Err("https://specs.test/gone answered 404".into())
    );
    assert!(fetch("specs.test/v2.yaml").is_err(), "no address");
    assert!(fetch("file:///etc/passwd").is_err(), "no http address");
    route(&setup, "https://specs.test/a", redirect("/b", None));
    route(&setup, "https://specs.test/b", redirect("/a", None));
    assert_eq!(fetch("https://specs.test/a"), Err("stopped after 10 redirects".into()));
}

#[test]
fn a_redirect_loop_stops() {
    let mut setup = setup(ok(200, "{}"));
    setup.sender.sending.follow_redirects = true;
    route(&setup, "https://api.test/a", redirect("/b", None));
    route(&setup, "https://api.test/b", redirect("/a", None));
    let answer = send_to(&setup, HttpMethod::Get, "https://api.test/a");
    assert_eq!(answer.status, None);
    assert_eq!(answer.error.as_deref(), Some("stopped after 10 redirects"));
    assert_eq!(setup.engine.sent.lock().expect("sent").len(), MAX_REDIRECTS + 1);
}

#[test]
fn curl_is_what_sending_would_send() {
    let setup = setup(ok(200, "{}"));
    variable(&setup, VariableCategory::Environment, "HOST", "https://api.test");
    let request = HttpRequest {
        uri: "{{HOST}}/me".into(),
        query: vec![kv("v", "{{md5(a)}}")],
        ..Default::default()
    };
    let as_code = |target| {
        pollster::block_on(code(
            setup.sender.clone(),
            setup.collection.clone(),
            request.clone(),
            Answers::default(),
            target,
        ))
        .expect("code")
    };
    assert_eq!(
        as_code(CodeTarget::Curl),
        "curl --request GET \\\n  --url 'https://api.test/me?v=0cc175b9c0f1b6a831c399e269772661' \\\n  --header 'User-Agent: CyberAPI/test'"
    );
    // #69: another client's code, prepared the same way.
    assert_eq!(
        as_code(CodeTarget::Httpie),
        "http --verbose GET 'https://api.test/me?v=0cc175b9c0f1b6a831c399e269772661' 'User-Agent:CyberAPI/test'"
    );
    assert!(setup.engine.sent.lock().expect("sent").is_empty(), "nothing is sent");
}

#[test]
fn a_failed_exchange_is_kept_with_its_reason() {
    let setup = setup(Err(SendError::Connect {
        message: "refused".into(),
    }));
    let api = new_api(&setup, "down");
    let response = pollster::block_on(send(
        setup.sender.clone(),
        setup.collection.clone(),
        api.clone(),
        HttpRequest {
            uri: "http://down.test".into(),
            ..Default::default()
        },
        Answers::default(),
    ))
    .expect("an answer, of a kind");
    assert_eq!(response.status, None);
    assert_eq!(response.error.as_deref(), Some("could not connect: refused"));
    assert_eq!(response.url, "http://down.test/", "where it was going");
    assert!(response.latency >= Duration::from_millis(1));
    let history = pollster::block_on(setup.storage.history().list(setup.collection.clone(), api)).expect("list");
    assert_eq!(history.len(), 1);
}

/// #17: a body too big for the history shows in full, and the history
/// keeps its size.
#[test]
fn a_big_answer_shows_whole_and_is_kept_without_its_body() {
    let big = "x".repeat(cyberapi_core::response::HISTORY_BODY_LIMIT + 10);
    let setup = setup(ok(200, &big));
    let api = new_api(&setup, "export");
    let response = pollster::block_on(send(
        setup.sender.clone(),
        setup.collection.clone(),
        api.clone(),
        HttpRequest {
            uri: "http://big.test".into(),
            ..Default::default()
        },
        Answers::default(),
    ))
    .expect("an answer");
    assert_eq!(response.body.len(), big.len());
    assert!(!response.id.is_empty(), "the id the history gave");
    let history = pollster::block_on(setup.storage.history().list(setup.collection.clone(), api)).expect("list");
    assert_eq!(history[0].id, response.id);
    assert!(history[0].body.is_empty());
    assert_eq!(history[0].body_omitted, Some(big.len() as u64));
}

#[test]
fn spilled_body_is_preserved_for_caller_and_omitted_for_history() {
    let spill_path = std::path::PathBuf::from("/tmp/spilled-test.bin");
    let setup = setup(Ok(Exchange {
        status: 200,
        headers: vec![("content-type".into(), "application/json".into())],
        body: Vec::new(),
        body_size: 20 * 1024 * 1024,
        body_file: Some(spill_path.clone()),
        body_file_size: Some(80 * 1024 * 1024),
        ..Default::default()
    }));
    let api = new_api(&setup, "export");
    let response = pollster::block_on(send(
        setup.sender.clone(),
        setup.collection.clone(),
        api.clone(),
        HttpRequest {
            uri: "http://big.test".into(),
            ..Default::default()
        },
        Answers::default(),
    ))
    .expect("an answer");
    assert_eq!(response.body_file.as_ref(), Some(&spill_path));
    assert_eq!(response.body_file_size, Some(80 * 1024 * 1024));
    assert!(response.body.is_empty());

    let history = pollster::block_on(setup.storage.history().list(setup.collection.clone(), api)).expect("list");
    assert_eq!(history[0].id, response.id);
    assert!(history[0].body_file.is_none());
    assert_eq!(history[0].body_omitted, Some(80 * 1024 * 1024));
}

#[test]
fn what_cannot_be_prepared_is_not_sent_or_kept() {
    let setup = setup(ok(200, "{}"));
    let api = new_api(&setup, "files");
    let failure = pollster::block_on(send(
        setup.sender.clone(),
        setup.collection.clone(),
        api.clone(),
        HttpRequest {
            method: HttpMethod::Post,
            uri: "http://a.test".into(),
            body: "{{rf(missing.bin)}}".into(),
            ..Default::default()
        },
        Answers::default(),
    ));
    assert_eq!(
        failure,
        Err(SendFailure::Prepare {
            source: PrepareError::Template {
                source: TemplateError::ReadFile {
                    file: "missing.bin".into(),
                    message: "no such file".into()
                }
            }
        })
    );
    assert!(setup.engine.sent.lock().expect("sent").is_empty());
    let history = pollster::block_on(setup.storage.history().list(setup.collection.clone(), api)).expect("list");
    assert!(history.is_empty());
}

#[test]
fn an_answer_the_history_cannot_keep_is_still_one_of_its_own() {
    // An API the store does not know, as one only in a page's draft is
    // to the server.
    let setup = setup(ok(200, "{}"));
    let before = now();
    let answer = || {
        pollster::block_on(send(
            setup.sender.clone(),
            setup.collection.clone(),
            "only-in-a-draft".into(),
            HttpRequest {
                uri: "http://a.test".into(),
                ..Default::default()
            },
            Answers::default(),
        ))
        .expect("sent")
    };
    let (first, second) = (answer(), answer());
    // Told apart, as the panel and the history menu tell them; and
    // known not to be kept, as the panel says.
    assert!(!first.id.is_empty());
    assert_ne!(first.id, second.id);
    assert!(!first.kept() && !second.kept());
    assert!(first.created_at >= before, "{:?}", first.created_at);
}

#[test]
fn runtime_extracted_values_apply_to_manual_sends_and_code_and_yield_to_run_values() {
    let mut setup = setup(ok(200, "{}"));
    variable(&setup, VariableCategory::Environment, "HOST", "https://env.test");
    variable(&setup, VariableCategory::Custom, "token", "env-token");
    setup.sender.inherited = Inherited {
        variables: vec![kv("token", "folder-token")],
        ..Default::default()
    };
    setup.sender.runtime = vec![
        ("HOST".into(), "https://runtime.test".into()),
        ("token".into(), "runtime-token".into()),
        ("id".into(), "42".into()),
    ];
    let api = new_api(&setup, "profile");
    let request = HttpRequest {
        uri: "{{HOST}}/users/:id".into(),
        headers: vec![kv("X-Bare", "{{token}}"), kv("X-Fn", "{{value(token)}}")],
        variables: vec![kv("id", "99")],
        ..Default::default()
    };

    // Manual send: runtime values override API own (:id), folder, env, and shared.
    pollster::block_on(send(
        setup.sender.clone(),
        setup.collection.clone(),
        api.clone(),
        request.clone(),
        Answers::default(),
    ))
    .expect("sent");
    let sent = setup.engine.sent.lock().expect("sent")[0].clone();
    assert_eq!(sent.url, "https://runtime.test/users/42");
    assert_eq!(sent.header("x-bare"), Some("runtime-token"));
    assert_eq!(sent.header("x-fn"), Some("runtime-token"));

    // Copy as Code uses runtime values too.
    let curl = pollster::block_on(code(
        setup.sender.clone(),
        setup.collection.clone(),
        request.clone(),
        Answers::default(),
        CodeTarget::Curl,
    ))
    .expect("code");
    assert!(curl.contains("https://runtime.test/users/42"), "{curl}");
    assert!(curl.contains("runtime-token"), "{curl}");

    // Runner pass values override session runtime values.
    pollster::block_on(send_with(
        setup.sender.clone(),
        setup.collection.clone(),
        api,
        request,
        Answers::default(),
        None,
        &[("token".into(), "pass-token".into())],
    ))
    .expect("sent with run values");
    let sent_run = setup.engine.sent.lock().expect("sent")[1].clone();
    assert_eq!(sent_run.header("x-bare"), Some("pass-token"));
    assert_eq!(sent_run.header("x-fn"), Some("pass-token"));
    assert_eq!(sent_run.url, "https://runtime.test/users/42");
}

#[test]
fn oauth_implicit_requires_browser_authorize_then_keeps_token() {
    let setup = setup(ok(200, "{}"));
    let api = new_api(&setup, "implicit");
    let request = HttpRequest {
        uri: "https://api.test/me".into(),
        auth: cyberapi_core::auth::Auth::from(cyberapi_core::oauth::OAuth2 {
            grant: cyberapi_core::oauth::Grant::Implicit,
            authorization_url: "https://id.test/authorize".into(),
            client_id: "spa".into(),
            scope: "read".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let sender = Sender {
        tokens: Default::default(),
        ..setup.sender.clone()
    };

    let unauthorized = pollster::block_on(send(
        sender.clone(),
        setup.collection.clone(),
        api.clone(),
        request.clone(),
        Answers::default(),
    ))
    .expect("send");
    assert_eq!(unauthorized.status, None);
    assert_eq!(
        unauthorized.error.as_deref(),
        Some("OAuth 2.0: authorize this API in the desktop app first")
    );

    let grant = pollster::block_on(crate::oauth::prepare_code(
        &sender,
        &setup.collection,
        &request,
        &Answers::default(),
    ))
    .expect("prepared");
    assert!(grant.is_implicit());
    let url = grant.authorize_url(9123).expect("url");
    assert!(url.contains("response_type=token"), "{url}");
    assert!(!url.contains("code_challenge"), "{url}");

    pollster::block_on(crate::oauth::keep_token(
        &sender,
        &grant,
        cyberapi_core::oauth::Token {
            access_token: "imp-tok".into(),
            expires_in: Some(3600),
            refresh_token: None,
        },
    ));
    let authorized = pollster::block_on(send(sender, setup.collection.clone(), api, request, Answers::default()))
        .expect("sent with token");
    assert_eq!(authorized.status, Some(200));
    let sent_reqs = setup.engine.sent.lock().expect("sent");
    assert_eq!(sent_reqs.len(), 1);
    assert_eq!(sent_reqs[0].header("authorization"), Some("Bearer imp-tok"));
}

#[test]
fn jwt_bearer_sends_signed_token_with_expiry_note_in_code() {
    let setup = setup(ok(200, "{}"));
    let api = new_api(&setup, "jwt");
    let request = HttpRequest {
        uri: "https://api.test/orders".into(),
        auth: cyberapi_core::auth::Auth::from(cyberapi_core::jwt_bearer::JwtBearer {
            algorithm: cyberapi_core::jwt_bearer::JwtAlgorithm::HS256,
            secret: "s3cr3t".into(),
            payload: r#"{"sub":"u1","iat":{{timestamp()}}}"#.into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    let res = pollster::block_on(send(
        setup.sender.clone(),
        setup.collection.clone(),
        api,
        request.clone(),
        Answers::default(),
    ))
    .expect("sent");
    assert_eq!(res.status, Some(200));
    let sent_req = &setup.engine.sent.lock().expect("sent")[0];
    let header = sent_req.header("authorization").expect("Authorization");
    assert!(header.starts_with("Bearer "), "{header}");
    assert_eq!(header.matches('.').count(), 2);

    let fetch_code = pollster::block_on(code(
        setup.sender,
        setup.collection,
        request,
        Answers::default(),
        CodeTarget::Fetch,
    ))
    .expect("code");
    assert!(fetch_code.contains("signed at copy time"), "{fetch_code}");
}

#[test]
fn issue_109_send_and_curl_resolve_environment_vars_in_self_ref_path_params_and_url_templates() {
    let setup = setup(ok(200, "{}"));
    variable(
        &setup,
        VariableCategory::Environment,
        "iam_auth_host",
        "https://iam.test",
    );
    variable(&setup, VariableCategory::Environment, "realm", "acme");

    // Case 1: `:realm` path parameter set to `{{realm}}` (Issue #109 screenshot).
    let api1 = new_api(&setup, "token-path-param");
    let req1 = HttpRequest {
        method: HttpMethod::Post,
        uri: "{{iam_auth_host}}/auth/realms/:realm/protocol/openid-connect/token".into(),
        variables: vec![kv("realm", "{{realm}}")],
        ..Default::default()
    };
    let res1 = pollster::block_on(send(
        setup.sender.clone(),
        setup.collection.clone(),
        api1,
        req1.clone(),
        Answers::default(),
    ))
    .expect("sent req1");
    assert_eq!(res1.status, Some(200));
    assert_eq!(
        setup.engine.sent.lock().expect("sent")[0].url,
        "https://iam.test/auth/realms/acme/protocol/openid-connect/token"
    );
    let curl1 = pollster::block_on(code(
        setup.sender.clone(),
        setup.collection.clone(),
        req1,
        Answers::default(),
        CodeTarget::Curl,
    ))
    .expect("curl1");
    assert!(
        curl1.contains("https://iam.test/auth/realms/acme/protocol/openid-connect/token"),
        "{curl1}"
    );

    // Case 2: direct `{{realm}}` in URL path.
    let api2 = new_api(&setup, "token-url-template");
    let req2 = HttpRequest {
        method: HttpMethod::Post,
        uri: "{{iam_auth_host}}/auth/realms/{{realm}}/protocol/openid-connect/token".into(),
        ..Default::default()
    };
    pollster::block_on(send(
        setup.sender.clone(),
        setup.collection.clone(),
        api2,
        req2.clone(),
        Answers::default(),
    ))
    .expect("sent req2");
    assert_eq!(
        setup.engine.sent.lock().expect("sent")[1].url,
        "https://iam.test/auth/realms/acme/protocol/openid-connect/token"
    );
    let curl2 = pollster::block_on(code(
        setup.sender,
        setup.collection,
        req2,
        Answers::default(),
        CodeTarget::Curl,
    ))
    .expect("curl2");
    assert!(
        curl2.contains("https://iam.test/auth/realms/acme/protocol/openid-connect/token"),
        "{curl2}"
    );
}

#[test]
fn host_mappings_resolve_templates_precedence_redirects_and_honor_engine_capability() {
    use cyberapi_core::host_map::HostMapping;

    let setup = setup(ok(200, "{}"));
    variable(&setup, VariableCategory::Custom, "GLOBAL_IP", "10.0.0.9");
    variable(&setup, VariableCategory::Environment, "GRAY_IP", "127.0.0.1");
    let api = new_api(&setup, "mapped");
    let req = HttpRequest {
        method: HttpMethod::Get,
        uri: "https://api.example.com:8443/v1/ping".into(),
        ..Default::default()
    };

    // 1. Engine without host mapping support (bridge/web): never sets host_override and never
    // evaluates host-mapping templates even if project/global rules contain them.
    let mut disabled_sender = setup.sender.clone();
    disabled_sender.inherited.host_mappings = vec![HostMapping {
        enabled: true,
        host: "api.example.com".into(),
        port: Some(8443),
        address: "{{missing_or_env}}".into(),
        description: String::new(),
    }];
    let disabled_res = pollster::block_on(send(
        disabled_sender,
        setup.collection.clone(),
        api.clone(),
        req.clone(),
        Answers::default(),
    ))
    .expect("disabled engine ignores host_mappings");
    assert_eq!(
        disabled_res.sent.as_ref().and_then(|s| s.host_override.as_deref()),
        None
    );

    // 2. Engine with host mappings enabled (desktop/CLI): project overrides global,
    // template inside address renders, SentRequest records host_override, cURL emits --resolve,
    // and redirect across hosts resolves the redirect target's host mapping too.
    let enabled_engine = Arc::new(Engine {
        answer: Ok(Exchange {
            status: 200,
            body: b"{}".to_vec(),
            stats: HttpStats {
                version: "HTTP/1.1".into(),
                ..Default::default()
            },
            ..Default::default()
        }),
        routes: Mutex::new(HashMap::from([(
            "https://api.example.com:8443/v1/ping".to_string(),
            Exchange {
                status: 302,
                headers: vec![("Location".into(), "https://next.example.com/final".into())],
                stats: HttpStats {
                    version: "HTTP/1.1".into(),
                    ..Default::default()
                },
                ..Default::default()
            },
        )])),
        sent: Mutex::new(Vec::new()),
        host_mappings: true,
    });
    let mut sender = setup.sender.clone();
    sender.engine = enabled_engine.clone();
    sender.sending.follow_redirects = true;
    sender.sending.host_mappings = vec![
        HostMapping {
            enabled: true,
            host: "api.example.com".into(),
            port: None,
            address: "{{GLOBAL_IP}}".into(),
            description: String::new(),
        },
        HostMapping {
            enabled: true,
            host: "next.example.com".into(),
            port: Some(443),
            address: "::1".into(),
            description: String::new(),
        },
    ];
    sender.inherited.host_mappings = vec![HostMapping {
        enabled: true,
        host: "*.example.com".into(),
        port: Some(8443),
        address: "{{GRAY_IP}}".into(),
        description: String::new(),
    }];

    let res = pollster::block_on(send(
        sender.clone(),
        setup.collection.clone(),
        api,
        req.clone(),
        Answers::default(),
    ))
    .expect("mapped redirect send");

    let sent_reqs = enabled_engine.sent.lock().expect("sent");
    assert_eq!(sent_reqs.len(), 2);
    assert_eq!(
        sent_reqs[0].host_override,
        Some(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST))
    );
    assert_eq!(
        sent_reqs[1].host_override,
        Some(std::net::IpAddr::V6(std::net::Ipv6Addr::LOCALHOST))
    );
    assert_eq!(res.sent.as_ref().and_then(|s| s.host_override.as_deref()), Some("::1"));

    let curl = pollster::block_on(code(
        sender,
        setup.collection,
        req,
        Answers::default(),
        CodeTarget::Curl,
    ))
    .expect("curl with resolve");
    assert!(curl.contains("--resolve api.example.com:8443:127.0.0.1"), "{curl}");
}
