//! G2: the mock server answers from a project's examples, and tells what
//! it answered.

use cyberapi_core::ItemId;
use cyberapi_core::mock::Routes;
use cyberapi_core::model::{ApiSetting, Example, HttpMethod, HttpRequest};
use cyberapi_core::prefs::Timeouts;
use cyberapi_core::tree::TreeData;
use cyberapi_http::{HttpEngine, MockServer, NativeEngine, PreparedRequest, TargetPolicy};
use futures::StreamExt as _;
use pretty_assertions::assert_eq;

fn routes(body: &str) -> Routes {
    Routes::of(&TreeData {
        apis: vec![ApiSetting {
            id: ItemId::new("user"),
            name: "user".into(),
            request: HttpRequest {
                method: HttpMethod::Get,
                uri: "{{HOST}}/users/{{value(id)}}".into(),
                examples: vec![Example {
                    name: "ok".into(),
                    status: 201,
                    headers: vec![("x-trace".into(), "t".into())],
                    body: body.into(),
                }],
                ..Default::default()
            },
            ..Default::default()
        }],
        ..Default::default()
    })
}

#[tokio::test]
async fn a_mock_server_answers_from_examples() {
    let (heard, mut told) = futures::channel::mpsc::unbounded();
    let server = MockServer::start(tokio::runtime::Handle::current(), 0, routes(r#"{"id":7}"#), heard)
        .await
        .expect("started");
    let address = server.address();
    assert!(address.ip().is_loopback());
    let engine = NativeEngine::new(tokio::runtime::Handle::current(), TargetPolicy::Anywhere);
    let get = |path: &str| PreparedRequest {
        method: HttpMethod::Get,
        url: format!("http://{address}{path}"),
        timeouts: Timeouts::default().effective(),
        ..Default::default()
    };
    let exchange = engine.send(get("/users/7?x=1")).await.expect("an answer");
    assert_eq!(exchange.status, 201);
    assert_eq!(exchange.body, br#"{"id":7}"#);
    assert!(exchange.headers.contains(&("x-trace".into(), "t".into())));
    assert!(
        exchange
            .headers
            .contains(&("access-control-allow-origin".into(), "*".into()))
    );
    let first = told.next().await.expect("told");
    assert_eq!(
        (
            first.method.as_str(),
            first.path.as_str(),
            first.status,
            first.api.as_deref()
        ),
        ("GET", "/users/7?x=1", 201, Some("user"))
    );

    // The project changed: what answers changes with it.
    server.set_routes(routes("changed"));
    let exchange = engine.send(get("/users/8")).await.expect("an answer");
    assert_eq!(exchange.body, b"changed");
    let missing = engine.send(get("/orders")).await.expect("an answer");
    assert_eq!(missing.status, 404);

    // Dropped, it stops.
    drop(server);
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert!(engine.send(get("/users/7")).await.is_err(), "nothing listens");
}

#[tokio::test]
async fn a_mock_server_supports_schema_conditions_status_and_delay() {
    use cyberapi_core::assertions::{Assertion, Subject};

    let tree = TreeData {
        apis: vec![
            ApiSetting {
                id: ItemId::new("schema_api"),
                name: "schema_api".into(),
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: "/profiles".into(),
                    assertions: vec![Assertion {
                        enabled: true,
                        subject: Subject::Schema,
                        expected:
                            r#"{"type":"object","properties":{"email":{"type":"string"},"id":{"type":"string"}}}"#
                                .into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                ..Default::default()
            },
            ApiSetting {
                id: ItemId::new("cond_api"),
                name: "cond_api".into(),
                request: HttpRequest {
                    method: HttpMethod::Post,
                    uri: "/orders".into(),
                    examples: vec![
                        Example {
                            name: "default".into(),
                            status: 200,
                            headers: Vec::new(),
                            body: r#"{"mode":"default"}"#.into(),
                        },
                        Example {
                            name: "vip [body:tier=vip]".into(),
                            status: 200,
                            headers: Vec::new(),
                            body: r#"{"mode":"vip"}"#.into(),
                        },
                    ],
                    ..Default::default()
                },
                ..Default::default()
            },
        ],
        ..Default::default()
    };

    let (heard, mut told) = futures::channel::mpsc::unbounded();
    let server = MockServer::start(tokio::runtime::Handle::current(), 0, Routes::of(&tree), heard)
        .await
        .expect("started");
    let address = server.address();
    let engine = NativeEngine::new(tokio::runtime::Handle::current(), TargetPolicy::Anywhere);

    let schema_res = engine
        .send(PreparedRequest {
            method: HttpMethod::Get,
            url: format!("http://{address}/profiles"),
            timeouts: Timeouts::default().effective(),
            ..Default::default()
        })
        .await
        .expect("schema answer");
    assert_eq!(schema_res.status, 200);
    assert!(String::from_utf8_lossy(&schema_res.body).contains('@'));
    let log1 = told.next().await.expect("heard 1");
    assert_eq!(log1.source.as_deref(), Some("schema"));

    server.set_delay_ms(40);
    let start = std::time::Instant::now();
    let cond_res = engine
        .send(PreparedRequest {
            method: HttpMethod::Post,
            url: format!("http://{address}/orders"),
            headers: vec![("x-mock-status".into(), "201".into())],
            body: br#"{"tier":"vip"}"#.to_vec(),
            timeouts: Timeouts::default().effective(),
            ..Default::default()
        })
        .await
        .expect("cond answer");
    assert!(start.elapsed() >= std::time::Duration::from_millis(35));
    assert_eq!(cond_res.status, 201);
    assert_eq!(cond_res.body, br#"{"mode":"vip"}"#);
    let log2 = told.next().await.expect("heard 2");
    assert_eq!(log2.delay_ms, 40);
    assert_eq!(log2.source.as_deref(), Some("example"));
}

#[tokio::test]
async fn a_port_taken_is_said() {
    let (heard, _told) = futures::channel::mpsc::unbounded();
    let first = MockServer::start(tokio::runtime::Handle::current(), 0, Routes::default(), heard.clone())
        .await
        .expect("started");
    let taken = MockServer::start(
        tokio::runtime::Handle::current(),
        first.address().port(),
        Routes::default(),
        heard,
    )
    .await;
    assert!(taken.is_err(), "the port is taken");
}

#[tokio::test]
async fn mock_server_generates_json_from_shared_schema_ref() {
    use cyberapi_core::assertions::{Assertion, Op, Subject};
    use cyberapi_core::model::ProjectSettings;
    use cyberapi_core::schemas::SharedSchema;

    let mut settings = ProjectSettings::default();
    settings.schemas.insert(
        "TreeNode".into(),
        SharedSchema {
            description: "Recursive node".into(),
            schema: r##"{"type":"object","required":["title","children"],"properties":{"title":{"type":"string"},"children":{"type":"array","items":{"$ref":"#/components/schemas/TreeNode"}}}}"##.into(),
        },
    );
    let routes = Routes::of(&TreeData {
        settings,
        apis: vec![ApiSetting {
            id: ItemId::new("node"),
            name: "node".into(),
            request: HttpRequest {
                method: HttpMethod::Get,
                uri: "https://api.test/nodes".into(),
                assertions: vec![Assertion {
                    enabled: true,
                    subject: Subject::Schema,
                    op: Op::Conforms,
                    expected: r##"{"$ref":"#/components/schemas/TreeNode"}"##.into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            ..Default::default()
        }],
        ..Default::default()
    });
    let (heard, mut told) = futures::channel::mpsc::unbounded();
    let server = MockServer::start(tokio::runtime::Handle::current(), 0, routes, heard)
        .await
        .expect("started");
    let engine = NativeEngine::new(tokio::runtime::Handle::current(), TargetPolicy::Anywhere);
    let res = engine
        .send(PreparedRequest {
            method: HttpMethod::Get,
            url: format!("http://{}/nodes?_mock_example=@schema", server.address()),
            timeouts: Timeouts::default().effective(),
            ..Default::default()
        })
        .await
        .expect("mock response");
    assert_eq!(res.status, 200);
    let parsed_text = std::str::from_utf8(&res.body).expect("utf8 json body");
    assert!(parsed_text.contains("\"title\""), "{parsed_text}");
    assert!(parsed_text.contains("\"children\""), "{parsed_text}");
    let log = told.next().await.expect("heard");
    assert_eq!(log.source.as_deref(), Some("schema"));
}
