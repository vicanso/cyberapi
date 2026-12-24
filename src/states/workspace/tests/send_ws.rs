use super::super::*;
use super::helpers::*;
use crate::states::ApiState;
use cyberapi_core::model::Collection;
use cyberapi_core::template::Answers;
use cyberapi_service::Sender;
use cyberapi_store::Storage;
use gpui_kit::AppContext as _;
use std::sync::Arc;
use std::time::Duration;

use crate::states::ApiEvent;
use crate::states::api::SAVE_DELAY;
use cyberapi_core::grpc::{Definitions, GrpcBody};
use cyberapi_core::model::{HttpMethod, HttpRequest};
use cyberapi_core::response::Exchange;
use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
use cyberapi_store::MemoryStore;
use gpui_kit::{Entity, TestAppContext};
use std::cell::RefCell;
use std::rc::Rc;

#[gpui_kit::test]
async fn the_editor_saves_at_once_or_after_a_pause(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    state.update(cx, |state, cx| state.create_api(None, "login".into(), cx));
    cx.run_until_parked();
    let api = editor(&state, cx);
    let id = api.read_with(cx, |api, _| api.api().clone());

    // F4.2: the method at once, and the tree's label follows.
    api.update(cx, |api, cx| api.set_method(HttpMethod::Post, cx));
    cx.run_until_parked();
    assert_eq!(stored(&storage, &collection, &id).method, HttpMethod::Post);
    state.read_with(cx, |state, _| {
        assert_eq!(state.tree().get(&id).map(|node| node.method()), Some(HttpMethod::Post));
    });

    // F4.11: typing waits; an empty row is not kept (F4.10).
    api.update(cx, |api, cx| {
        api.set_headers(vec![header("X-A", "1"), header(" ", "")], cx)
    });
    cx.run_until_parked();
    assert!(stored(&storage, &collection, &id).headers.is_empty(), "not yet");
    cx.executor().advance_clock(SAVE_DELAY);
    cx.run_until_parked();
    assert_eq!(stored(&storage, &collection, &id).headers, [header("X-A", "1")]);

    // Leaving the API saves what is still waiting.
    api.update(cx, |api, cx| api.set_query(vec![header("q", "x")], cx));
    drop(api);
    state.update(cx, |state, cx| state.create_api(None, "other".into(), cx));
    cx.run_until_parked();
    assert_eq!(stored(&storage, &collection, &id).query, [header("q", "x")]);
    let other = editor(&state, cx);
    assert_ne!(other.read_with(cx, |api, _| api.api().clone()), id);
}

/// F1: a scratch request is a tab and not a row of the tree. It uses the
/// reader's prefs, so it is still there on the next visit, and closing
/// its tab drops it. Saving it into a folder makes it an API.
#[gpui_kit::test]
async fn a_scratch_request_stays_until_it_is_saved_or_closed(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);

    state.update(cx, |state, cx| state.new_scratch("Scratch".into(), cx));
    cx.run_until_parked();
    let id = state.read_with(cx, |state, _| {
        let tabs = state.tabs();
        assert_eq!(tabs.len(), 1);
        assert!(tabs[0].scratch);
        assert!(state.tree().get(&tabs[0].id).is_none());
        tabs[0].id.clone()
    });
    assert!(row_names(&state, cx).is_empty(), "a scratch is not in the tree");

    let api = editor(&state, cx);
    api.update(cx, |api, cx| api.set_uri("http://scratch.test/one".into(), cx));
    // Still waiting: leaving the tab is what keeps it.
    api.update(cx, |api, cx| api.set_body("noted".into(), cx));
    drop(api);
    state.update(cx, |state, cx| state.create_api(None, "ping".into(), cx));
    cx.run_until_parked();
    state.read_with(cx, |state, _| {
        let scratch = state.scratch(&id).expect("the tab is still open");
        assert_eq!(scratch.request.uri, "http://scratch.test/one");
        assert_eq!(scratch.request.body, "noted");
        assert!(state.tabs().iter().any(|tab| tab.scratch && tab.id == id));
    });
    assert_eq!(row_names(&state, cx), ["ping"]);

    drop(state);
    let again = open(&storage, collection.clone(), cx);
    again.read_with(cx, |state, _| {
        let scratch = state.scratch(&id).expect("it survives the visit");
        assert_eq!(scratch.request.uri, "http://scratch.test/one");
        assert_eq!(scratch.request.body, "noted");
        assert!(state.tabs().iter().any(|tab| tab.id == id && tab.scratch));
    });
    again.update(cx, |state, cx| state.close_tab(&id, cx));
    cx.run_until_parked();
    drop(again);
    let closed = open(&storage, collection.clone(), cx);
    closed.read_with(cx, |state, _| {
        assert!(state.scratch(&id).is_none(), "closing the tab drops it");
        assert!(state.tabs().iter().all(|tab| tab.id != id));
    });

    closed.update(cx, |state, cx| state.create_folder(None, "users".into(), cx));
    cx.run_until_parked();
    let folder = find(&closed, "users", cx);
    closed.update(cx, |state, cx| state.new_scratch("Scratch".into(), cx));
    cx.run_until_parked();
    let scratch = editor(&closed, cx);
    let scratch_id = scratch.read_with(cx, |api, _| api.api().clone());
    scratch.update(cx, |api, cx| api.set_uri("http://scratch.test/two".into(), cx));
    drop(scratch);
    closed.update(cx, |state, cx| {
        state.save_scratch_into(scratch_id.clone(), Some(folder.clone()), cx)
    });
    cx.run_until_parked();

    let saved = find(&closed, "Scratch", cx);
    assert_eq!(stored(&storage, &collection, &saved).uri, "http://scratch.test/two");
    closed.read_with(cx, |state, _| {
        assert_eq!(state.tree().get(&saved).and_then(|node| node.parent()), Some(&folder));
        assert!(state.scratch(&scratch_id).is_none());
        assert!(state.tabs().iter().any(|tab| tab.id == saved && !tab.scratch));
        assert!(state.tabs().iter().all(|tab| tab.id != scratch_id));
    });
}

/// A pasted cURL command replaces the request whole, saved at once, and
/// the tree's label follows its method.
#[gpui_kit::test]
async fn a_replaced_request_is_saved_at_once(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    state.update(cx, |state, cx| state.create_api(None, "login".into(), cx));
    cx.run_until_parked();
    let api = editor(&state, cx);
    let id = api.read_with(cx, |api, _| api.api().clone());
    let replaced = Rc::new(RefCell::new(0));
    let counted = replaced.clone();
    let _events = cx.update(|cx| {
        cx.subscribe(&api, move |_, event, _| {
            if matches!(event, ApiEvent::RequestReplaced) {
                *counted.borrow_mut() += 1;
            }
        })
    });

    let request = HttpRequest {
        method: HttpMethod::Delete,
        uri: "https://a.test/x".into(),
        headers: vec![header("X-A", "1")],
        ..Default::default()
    };
    api.update(cx, |api, cx| api.replace_request(request.clone(), cx));
    cx.run_until_parked();
    assert_eq!(stored(&storage, &collection, &id), request);
    assert_eq!(*replaced.borrow(), 1);
    state.read_with(cx, |state, _| {
        assert_eq!(
            state.tree().get(&id).map(|node| node.method()),
            Some(HttpMethod::Delete)
        );
    });

    // The same request again changes nothing.
    api.update(cx, |api, cx| api.replace_request(request, cx));
    cx.run_until_parked();
    assert_eq!(*replaced.borrow(), 1);
}

/// A GraphQL endpoint's schema, asked for by one API, is offered to
/// every API of the project sent to the same URI, and to no other.
#[gpui_kit::test]
async fn a_schema_one_api_asked_for_serves_every_api_sent_there(cx: &mut TestAppContext) {
    struct Introspected;
    impl HttpEngine for Introspected {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            let body = r#"{"data": {"__schema": {"queryType": {"name": "Query"},
                "types": [{"kind": "OBJECT", "name": "Query", "fields": []}]}}}"#;
            Box::pin(async move {
                Ok(Exchange {
                    status: 200,
                    body: body.as_bytes().to_vec(),
                    ..Default::default()
                })
            })
        }
    }
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let introspected = Sender {
        engine: Arc::new(Introspected),
        ..sender(&storage, true)
    };
    let state = cx.new(|cx| WorkspaceState::new(introspected, collection.clone(), cx));
    cx.run_until_parked();
    state.update(cx, |state, cx| state.create_api(None, "me".into(), cx));
    cx.run_until_parked();
    let me = editor(&state, cx);
    me.update(cx, |api, cx| api.set_uri("http://gql.test/graphql".into(), cx));
    me.update(cx, |api, cx| api.ask_schema(cx));
    assert!(me.read_with(cx, |api, _| api.asking_schema()));
    cx.run_until_parked();
    me.read_with(cx, |api, cx| {
        assert!(!api.asking_schema());
        assert_eq!(api.schema(cx).map(|schema| schema.type_count()), Some(1));
        assert!(api.responses().is_empty(), "not in the history");
    });

    state.update(cx, |state, cx| state.create_api(None, "users".into(), cx));
    cx.run_until_parked();
    let users = editor(&state, cx);
    assert!(users.read_with(cx, |api, cx| api.schema(cx).is_none()));
    users.update(cx, |api, cx| api.set_uri(" http://gql.test/graphql ".into(), cx));
    assert!(
        users.read_with(cx, |api, cx| api.schema(cx).is_some()),
        "the same endpoint"
    );

    // An endpoint that answers with no schema says why.
    let plain = cx.new(|cx| WorkspaceState::new(sender(&storage, true), collection.clone(), cx));
    cx.run_until_parked();
    let api = editor(&plain, cx);
    let heard = Rc::new(RefCell::new(Vec::new()));
    let into = heard.clone();
    cx.update(|cx| {
        cx.subscribe(&api, move |_, event, _| {
            if let ApiEvent::NoSchema(why) = event {
                into.borrow_mut().push(why.clone());
            }
        })
        .detach();
    });
    api.update(cx, |api, cx| api.ask_schema(cx));
    cx.run_until_parked();
    assert!(heard.borrow()[0].starts_with("not JSON"), "{:?}", heard.borrow());
    assert!(api.read_with(cx, |api, cx| api.schema(cx).is_none()));
}

/// A gRPC call: the body becomes its message; `.proto` files give the
/// definitions, every API at the address is offered them, and a call
/// with no method takes the first it can make, with its example.
#[gpui_kit::test]
async fn a_grpc_call_takes_its_definitions_from_proto_files(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().expect("a folder");
    let proto = folder.path().join("shop.proto");
    std::fs::write(
        &proto,
        "syntax = \"proto3\";\npackage shop;\nimport \"google/protobuf/timestamp.proto\";\n\
         message Ask { string id = 1; google.protobuf.Timestamp at = 2; }\n\
         service Store { rpc Watch(Ask) returns (stream Ask); rpc Get(Ask) returns (Ask); }\n",
    )
    .expect("written");
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    state.update(cx, |state, cx| state.create_api(None, "get".into(), cx));
    cx.run_until_parked();
    let api = editor(&state, cx);
    let heard = Rc::new(RefCell::new(Vec::new()));
    let into = heard.clone();
    cx.update(|cx| {
        cx.subscribe(&api, move |_, event, _| match event {
            ApiEvent::RequestReplaced => into.borrow_mut().push("replaced".to_string()),
            ApiEvent::GrpcDefinitions { methods, example } => into
                .borrow_mut()
                .push(format!("{methods} {}", example.as_deref().unwrap_or("-"))),
            ApiEvent::NoGrpcDefinitions(why) => into.borrow_mut().push(why.clone()),
            _ => {}
        })
        .detach();
    });
    api.update(cx, |api, cx| {
        api.set_method(HttpMethod::Post, cx);
        api.set_body(r#"{"id": "7"}"#.into(), cx);
        api.set_uri("localhost:50051".into(), cx);
        api.set_method(HttpMethod::Grpc, cx);
    });
    let message = |api: &Entity<ApiState>, cx: &mut TestAppContext| {
        api.read_with(cx, |api, _| GrpcBody::read(&api.request().body))
    };
    assert_eq!(message(&api, cx).message, r#"{"id": "7"}"#);
    assert_eq!(heard.borrow().as_slice(), ["replaced"]);

    api.update(cx, |api, cx| api.import_protos(vec![proto], cx));
    assert!(api.read_with(cx, |api, _| api.loading_grpc()));
    cx.run_until_parked();
    assert_eq!(
        heard.borrow()[1],
        "2 {\n    \"id\": \"\",\n    \"at\": \"1970-01-01T00:00:00Z\"\n}",
        "Watch streams: Get is taken"
    );
    let body = message(&api, cx);
    assert_eq!((body.service.as_str(), body.method.as_str()), ("shop.Store", "Get"));
    assert_eq!(body.source, "shop.proto");
    assert_eq!(body.message, r#"{"id": "7"}"#, "what the reader wrote stays");
    let kept = Definitions::from_base64(&body.descriptors).expect("kept");
    assert_eq!(kept.methods().len(), 2);

    // Another API at the address is offered them.
    state.update(cx, |state, cx| state.create_api(None, "other".into(), cx));
    cx.run_until_parked();
    let other = editor(&state, cx);
    other.update(cx, |api, cx| {
        api.set_method(HttpMethod::Grpc, cx);
        api.set_uri(" localhost:50051 ".into(), cx);
    });
    let offered = other.read_with(cx, |api, cx| api.grpc_definitions(cx).map(|known| known.source.clone()));
    assert_eq!(offered.as_deref(), Some("shop.proto"));

    // Back to HTTP, the message is the body again.
    api.update(cx, |api, cx| api.set_method(HttpMethod::Post, cx));
    assert_eq!(api.read_with(cx, |api, _| api.request().body.clone()), r#"{"id": "7"}"#);

    // A file that does not compile says why; what was loaded stays.
    let refused = Rc::new(RefCell::new(Vec::new()));
    let into = refused.clone();
    cx.update(|cx| {
        cx.subscribe(&other, move |_, event, _| {
            if let ApiEvent::NoGrpcDefinitions(why) = event {
                into.borrow_mut().push(why.clone());
            }
        })
        .detach();
    });
    let broken = folder.path().join("broken.proto");
    std::fs::write(&broken, "syntax = \"proto3\";\nmessage {").expect("written");
    other.update(cx, |api, cx| api.import_protos(vec![broken], cx));
    cx.run_until_parked();
    assert_eq!(refused.borrow().len(), 1, "{:?}", refused.borrow());
    assert!(other.read_with(cx, |api, cx| api.grpc_definitions(cx).is_some()));
}

#[gpui_kit::test]
async fn sending_keeps_the_answer_and_a_second_click_cancels(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = cx.new(|cx| WorkspaceState::new(sender(&storage, true), collection.clone(), cx));
    cx.run_until_parked();
    state.update(cx, |state, cx| state.create_api(None, "ping".into(), cx));
    cx.run_until_parked();
    let api = editor(&state, cx);
    api.update(cx, |api, cx| api.set_uri(" http://ping.test ".into(), cx));
    api.update(cx, |api, cx| api.send_or_cancel(Answers::default(), cx));
    cx.run_until_parked();
    api.read_with(cx, |api, _| {
        assert_eq!(api.request().uri, "http://ping.test");
        assert!(api.sending_since().is_none());
        let shown = api.shown_response().expect("an answer");
        assert_eq!(shown.status, Some(200));
        assert_eq!(api.responses().len(), 1);
    });

    // A request that never answers is cancelled by sending again.
    let stuck = cx.new(|cx| WorkspaceState::new(sender(&storage, false), collection.clone(), cx));
    cx.run_until_parked();
    let api = editor(&stuck, cx);
    api.update(cx, |api, cx| api.send_or_cancel(Answers::default(), cx));
    cx.run_until_parked();
    assert!(api.read_with(cx, |api, _| api.sending_since().is_some()));
    api.update(cx, |api, cx| api.send_or_cancel(Answers::default(), cx));
    assert!(
        api.read_with(cx, |api, _| api.sending_since().is_some()),
        "a double click is one click"
    );
    std::thread::sleep(Duration::from_millis(210));
    api.update(cx, |api, cx| api.send_or_cancel(Answers::default(), cx));
    api.read_with(cx, |api, _| {
        assert!(api.sending_since().is_none(), "cancelled");
        assert_eq!(api.responses().len(), 1, "a cancelled request leaves nothing");
    });
}

/// PERF-2: a GraphQL answer's errors are read once for the response,
/// however often the panel and the editor ask.
#[gpui_kit::test]
async fn a_graphql_answers_errors_are_read_once(cx: &mut TestAppContext) {
    struct Failing;
    impl HttpEngine for Failing {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(async {
                Ok(Exchange {
                    status: 200,
                    body: br#"{"data": null, "errors": [{"message": "no such field",
                        "locations": [{"line": 2, "column": 3}], "path": ["me"]}]}"#
                        .to_vec(),
                    ..Default::default()
                })
            })
        }
    }
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let sender = Sender {
        engine: Arc::new(Failing),
        ..sender(&storage, true)
    };
    let state = cx.new(|cx| WorkspaceState::new(sender, collection, cx));
    cx.run_until_parked();
    state.update(cx, |state, cx| state.create_api(None, "me".into(), cx));
    cx.run_until_parked();
    let api = editor(&state, cx);
    api.update(cx, |api, cx| {
        api.set_method(HttpMethod::Post, cx);
        api.set_uri("https://a.test/graphql".into(), cx);
        api.set_content_type(cyberapi_core::model::ContentType::GraphQl, cx);
        api.send_or_cancel(Answers::default(), cx);
    });
    cx.run_until_parked();
    api.read_with(cx, |api, _| {
        let response = api.shown_response().expect("answered");
        let errors = api.graphql_errors(response);
        assert_eq!(errors.messages, ["no such field (me)"]);
        assert_eq!(
            errors
                .places
                .iter()
                .map(|place| (place.line, place.column))
                .collect::<Vec<_>>(),
            [(2, 3)]
        );
        assert!(Rc::ptr_eq(&errors, &api.graphql_errors(response)), "read once");
    });
}

type SocketServer = (
    futures::channel::mpsc::UnboundedReceiver<cyberapi_http::SocketOut>,
    futures::channel::mpsc::UnboundedSender<(cyberapi_http::SocketIn, u64)>,
);

/// E1: an engine whose WebSockets the test is the server of.
struct Sockets(Arc<std::sync::Mutex<Option<SocketServer>>>);

impl HttpEngine for Sockets {
    fn send(&self, _: PreparedRequest) -> SendFuture {
        Box::pin(std::future::pending())
    }
    fn open_socket(&self, _: PreparedRequest) -> cyberapi_http::OpenFuture {
        let (outgoing, sent) = futures::channel::mpsc::unbounded();
        let (told, incoming) = futures::channel::mpsc::unbounded();
        *self.0.lock().expect("server") = Some((sent, told));
        Box::pin(async move {
            Ok(cyberapi_http::Opened::Socket(cyberapi_http::Socket {
                status: 101,
                headers: Vec::new(),
                stats: Default::default(),
                outgoing,
                incoming,
            }))
        })
    }
}

/// E1: a WebSocket API opened on a [`Sockets`] engine, its workspace,
/// and its server.
async fn open_socket(
    cx: &mut TestAppContext,
) -> (
    Storage,
    Collection,
    Entity<WorkspaceState>,
    Entity<ApiState>,
    SocketServer,
) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let server = Arc::new(std::sync::Mutex::new(None));
    let sender = Sender {
        engine: Arc::new(Sockets(server.clone())),
        ..sender(&storage, true)
    };
    let state = cx.new(|cx| WorkspaceState::new(sender, collection.clone(), cx));
    cx.run_until_parked();
    state.update(cx, |state, cx| state.create_api(None, "chat".into(), cx));
    cx.run_until_parked();
    let api = editor(&state, cx);
    api.update(cx, |api, cx| {
        api.set_method(HttpMethod::WebSocket, cx);
        api.set_uri("ws://chat.test".into(), cx);
        api.set_body("hi".into(), cx);
    });
    api.update(cx, |api, cx| api.send_or_cancel(Answers::default(), cx));
    cx.run_until_parked();
    assert!(api.read_with(cx, |api, _| api.socket_open()), "open");
    let server = server.lock().expect("server").take().expect("opened");
    (storage, collection, state, api, server)
}

/// E1: a WebSocket API connects, hears and sends messages as they go,
/// and once closed keeps what went each way as its answer.
#[gpui_kit::test]
async fn a_websocket_connects_and_keeps_its_messages(cx: &mut TestAppContext) {
    use cyberapi_core::ws::{self, Frame};
    use cyberapi_http::{SocketIn, SocketOut};
    let (storage, collection, _state, api, (mut sent, told)) = open_socket(cx).await;

    told.unbounded_send((SocketIn::Message(Frame::Text("welcome".into())), 5))
        .expect("open");
    cx.run_until_parked();
    api.update(cx, |api, cx| api.send_message(Answers::default(), cx));
    cx.run_until_parked();
    assert_eq!(sent.try_recv().ok(), Some(SocketOut::Send(Frame::Text("hi".into()))));
    let live: Vec<(String, String)> = api.read_with(cx, |api, _| {
        let live = api.live().expect("live");
        assert_eq!(live.status, 101);
        live.events
            .iter()
            .map(|event| (event.event.clone(), event.data.clone()))
            .collect()
    });
    assert_eq!(
        live,
        [
            (ws::RECEIVED.to_string(), "welcome".to_string()),
            (ws::SENT.to_string(), "hi".to_string())
        ]
    );

    // Closed: the server is told, and once it answers it is kept.
    std::thread::sleep(Duration::from_millis(210));
    api.update(cx, |api, cx| api.send_or_cancel(Answers::default(), cx));
    cx.run_until_parked();
    assert_eq!(sent.try_recv().ok(), Some(SocketOut::Close));
    assert!(api.read_with(cx, |api, _| api.live().is_some_and(|live| live.stopping)));
    told.unbounded_send((
        SocketIn::Closed {
            code: Some(1000),
            reason: String::new(),
        },
        9,
    ))
    .expect("open");
    // What comes is taken in a frame at a time.
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    api.read_with(cx, |api, _| {
        assert!(!api.socket_open() && api.sending_since().is_none() && api.live().is_none());
        let shown = api.shown_response().expect("kept");
        assert_eq!(shown.status, Some(101));
        assert_eq!(
            shown
                .stream_events()
                .iter()
                .map(|event| event.data.as_str())
                .collect::<Vec<_>>(),
            ["welcome", "hi"]
        );
    });
    let api_id = api.read_with(cx, |api, _| api.api().clone());
    assert_eq!(
        storage
            .history()
            .list(collection.id, api_id)
            .await
            .expect("history")
            .len(),
        1
    );
}

/// PERF-6: once what went each way is as much as is kept, the socket
/// is closed, nothing more is kept, and what is says it was cut.
#[gpui_kit::test]
async fn a_websocket_is_closed_once_it_has_kept_the_most(cx: &mut TestAppContext) {
    use cyberapi_core::response::StreamEnd;
    use cyberapi_core::ws::Frame;
    use cyberapi_http::{SocketIn, SocketOut};
    let (_storage, _collection, _state, api, (mut sent, told)) = open_socket(cx).await;
    api.update(cx, |api, _| api.limit_live(64));
    let message = |text: &str| (SocketIn::Message(Frame::Text(text.into())), 5);
    told.unbounded_send(message("one")).expect("open");
    cx.run_until_parked();
    assert!(sent.try_recv().is_err(), "room for more");
    cx.executor().advance_clock(Duration::from_millis(100));
    for _ in 0..3 {
        told.unbounded_send(message("a longer message")).expect("open");
    }
    cx.run_until_parked();
    assert_eq!(sent.try_recv().ok(), Some(SocketOut::Close));
    assert!(api.read_with(cx, |api, _| api.live().is_some_and(|live| live.stopping)));
    // What comes while it closes is not kept, nor is what is sent.
    cx.executor().advance_clock(Duration::from_millis(100));
    told.unbounded_send(message("after")).expect("open");
    cx.run_until_parked();
    api.update(cx, |api, cx| api.send_message(Answers::default(), cx));
    cx.run_until_parked();
    assert!(sent.try_recv().is_err(), "nothing sent once closing");
    told.unbounded_send((
        SocketIn::Closed {
            code: Some(1000),
            reason: String::new(),
        },
        9,
    ))
    .expect("open");
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    api.read_with(cx, |api, _| {
        let shown = api.shown_response().expect("kept");
        assert_eq!(
            shown.stream.as_ref().map(|stream| stream.ended.clone()),
            Some(StreamEnd::Cut)
        );
        let kept: Vec<String> = shown.stream_events().into_iter().map(|event| event.data).collect();
        // The second reached the most: the third came after.
        assert_eq!(kept, ["one", "a longer message"]);
    });
}
