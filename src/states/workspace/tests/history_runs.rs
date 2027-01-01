use super::super::*;
use super::helpers::*;
use cyberapi_core::auth::Auth;
use cyberapi_core::model::VariableCategory;
use cyberapi_core::response::HttpResponse;
use cyberapi_core::template::Answers;
use cyberapi_core::template_hints;
use cyberapi_service::Sender;
use gpui_kit::AppContext as _;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use crate::states::ApiEvent;
use crate::states::api::SAVE_DELAY;
use cyberapi_core::model::{HttpMethod, HttpRequest};
use cyberapi_core::response::Exchange;
use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
use cyberapi_store::MemoryStore;
use gpui_kit::TestAppContext;
use std::cell::RefCell;
use std::rc::Rc;

/// PERF-8: only the newest answer is held whole; the one before it is
/// as the history keeps it, its big body left out.
#[gpui_kit::test]
async fn only_the_newest_answer_is_held_whole(cx: &mut TestAppContext) {
    use cyberapi_core::response::HISTORY_BODY_LIMIT;
    struct Big;
    impl HttpEngine for Big {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(async {
                Ok(Exchange {
                    status: 200,
                    body: vec![b'x'; HISTORY_BODY_LIMIT + 1],
                    ..Default::default()
                })
            })
        }
    }
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let sender = Sender {
        engine: Arc::new(Big),
        ..sender(&storage, true)
    };
    let state = cx.new(|cx| WorkspaceState::new(sender, collection, cx));
    cx.run_until_parked();
    state.update(cx, |state, cx| state.create_api(None, "big".into(), cx));
    cx.run_until_parked();
    let api = editor(&state, cx);
    api.update(cx, |api, cx| api.set_uri("https://a.test".into(), cx));
    for _ in 0..2 {
        // Not a double click.
        std::thread::sleep(Duration::from_millis(210));
        api.update(cx, |api, cx| api.send_or_cancel(Answers::default(), cx));
        cx.run_until_parked();
    }
    api.read_with(cx, |api, _| {
        let held: Vec<(usize, Option<u64>)> = api
            .responses()
            .iter()
            .map(|response| (response.body.len(), response.body_omitted))
            .collect();
        let whole = HISTORY_BODY_LIMIT + 1;
        assert_eq!(held, [(whole, None), (0, Some(whole as u64))]);
    });
}

/// PERF-10: a gRPC call's body is read once for each body it has: the
/// editor asks for it in every frame.
#[gpui_kit::test]
async fn a_grpc_body_is_read_once_for_each_body(cx: &mut TestAppContext) {
    use cyberapi_core::grpc::GrpcBody;
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection, cx);
    state.update(cx, |state, cx| state.create_api(None, "call".into(), cx));
    cx.run_until_parked();
    let api = editor(&state, cx);
    let body = |method: &str| {
        GrpcBody {
            service: "shop.Store".into(),
            method: method.into(),
            ..Default::default()
        }
        .to_body()
    };
    api.update(cx, |api, cx| {
        api.set_method(HttpMethod::Grpc, cx);
        api.set_body(body("Get"), cx);
    });
    api.update(cx, |api, cx| {
        let first = api.grpc_body();
        assert_eq!(first.method, "Get");
        assert!(Rc::ptr_eq(&first, &api.grpc_body()), "read once");
        api.set_body(body("List"), cx);
        let changed = api.grpc_body();
        assert_eq!(changed.method, "List", "read again once it changed");
    });
}

/// PERF-9: an opened API holds its history as a list shows it, its
/// newest whole; one chosen is read whole before it is shown, and the
/// one shown before goes back to its summary.
#[gpui_kit::test]
async fn the_history_is_read_whole_only_where_shown(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let api = storage
        .tree()
        .create_api(collection.id.clone(), None, "a".into())
        .await
        .expect("create")
        .item;
    let mut ids = Vec::new();
    for n in 0..3 {
        let kept = storage
            .history()
            .add(
                HttpResponse {
                    collection: collection.id.clone(),
                    api: api.id.clone(),
                    status: Some(200),
                    body: format!("body {n}").into_bytes(),
                    ..Default::default()
                },
                10,
            )
            .await
            .expect("add");
        ids.push(kept.id);
    }
    let state = open(&storage, collection, cx);
    state.update(cx, |state, cx| state.select(&api.id, cx));
    cx.run_until_parked();
    let editor = editor(&state, cx);
    let bodies = |cx: &mut TestAppContext| -> (Vec<String>, String) {
        editor.read_with(cx, |api, _| {
            let held = api
                .responses()
                .iter()
                .map(|response| String::from_utf8_lossy(&response.body).into_owned())
                .collect();
            let shown = api.shown_response().expect("shown");
            (held, String::from_utf8_lossy(&shown.body).into_owned())
        })
    };
    assert_eq!(
        bodies(cx),
        (vec!["body 2".into(), String::new(), String::new()], "body 2".into())
    );
    editor.update(cx, |api, cx| api.choose_response(&ids[0], cx));
    cx.run_until_parked();
    assert_eq!(
        bodies(cx),
        (vec!["body 2".into(), String::new(), "body 0".into()], "body 0".into())
    );
    editor.update(cx, |api, cx| api.choose_response(&ids[1], cx));
    cx.run_until_parked();
    assert_eq!(
        bodies(cx),
        (vec!["body 2".into(), "body 1".into(), String::new()], "body 1".into()),
        "the one shown before is a summary again"
    );
    let whole = editor.read_with(cx, |api, _| api.whole_response(&ids[0]));
    assert_eq!(whole.await.expect("whole").body, b"body 0");
}

#[gpui_kit::test]
async fn choosing_a_response_puts_its_request_back(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    state.update(cx, |state, cx| state.create_api(None, "ping".into(), cx));
    cx.run_until_parked();
    let api = editor(&state, cx);
    api.update(cx, |api, cx| api.set_uri("http://first.test".into(), cx));
    api.update(cx, |api, cx| api.send_or_cancel(Answers::default(), cx));
    cx.run_until_parked();
    let first = api.read_with(cx, |api, _| api.responses()[0].id.clone());
    api.update(cx, |api, cx| api.set_uri("http://second.test".into(), cx));
    cx.run_until_parked();
    // Leave an unsaved debounced edit in the editor to ensure choose_response
    // preserves it and restore_shown_request flushes it first.
    api.update(cx, |api, cx| api.set_body("unsaved-draft".into(), cx));

    let replaced = Rc::new(RefCell::new(0));
    let seen = replaced.clone();
    cx.update(|cx| {
        cx.subscribe(&api, move |_, event, _| {
            if matches!(event, ApiEvent::RequestReplaced) {
                *seen.borrow_mut() += 1;
            }
        })
        .detach();
    });
    api.update(cx, |api, cx| api.choose_response(&first, cx));
    api.read_with(cx, |api, _| {
        assert_eq!(api.request().uri, "http://second.test");
        assert_eq!(api.request().body, "unsaved-draft");
        assert_eq!(api.shown_response().map(|r| r.id.clone()), Some(first.clone()));
        assert!(api.can_restore_shown_request());
    });
    assert_eq!(*replaced.borrow(), 0, "choosing history does not overwrite draft");

    // Explicit restore flushes any pending edit, puts the historical request
    // back into the editor, and only persists on the next edit (F7.10).
    api.update(cx, |api, cx| api.restore_shown_request(cx));
    api.read_with(cx, |api, _| {
        assert_eq!(api.request().uri, "http://first.test");
        assert_eq!(api.request().body, "");
        assert!(!api.can_restore_shown_request());
    });
    assert_eq!(*replaced.borrow(), 1);
    let id = api.read_with(cx, |api, _| api.api().clone());
    // Not saved until it is changed (F7.10): not by sending it,
    cx.run_until_parked();
    let flushed = stored(&storage, &collection, &id);
    assert_eq!(
        (flushed.uri.as_str(), flushed.body.as_str()),
        ("http://second.test", "unsaved-draft")
    );
    std::thread::sleep(Duration::from_millis(210));
    api.update(cx, |api, cx| api.send_or_cancel(Answers::default(), cx));
    cx.run_until_parked();
    assert_eq!(stored(&storage, &collection, &id).uri, "http://second.test");
    // nor by leaving the API.
    drop(api);
    state.update(cx, |state, cx| state.create_api(None, "other".into(), cx));
    cx.run_until_parked();
    assert_eq!(stored(&storage, &collection, &id).uri, "http://second.test");

    // Changed, it is saved whole.
    state.update(cx, |state, cx| state.select(&id, cx));
    cx.run_until_parked();
    let api = editor(&state, cx);
    api.update(cx, |api, cx| api.choose_response(&first, cx));
    api.update(cx, |api, cx| api.restore_shown_request(cx));
    api.update(cx, |api, cx| api.set_method(HttpMethod::Put, cx));
    cx.run_until_parked();
    let saved = stored(&storage, &collection, &id);
    assert_eq!(
        (saved.method, saved.uri.as_str()),
        (HttpMethod::Put, "http://first.test")
    );

    api.update(cx, |api, cx| api.clear_history(cx));
    cx.run_until_parked();
    assert!(api.read_with(cx, |api, _| {
        api.shown_response().is_none() && !api.can_restore_shown_request()
    }));
}

/// Selecting a partial historical response loads its full body without
/// overwriting the active draft in the editor.
#[gpui_kit::test]
async fn choosing_a_partial_response_loads_body_without_overwriting_draft(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let api_item = storage
        .tree()
        .create_api(collection.id.clone(), None, "a".into())
        .await
        .expect("create")
        .item;
    let old = storage
        .history()
        .add(
            HttpResponse {
                collection: collection.id.clone(),
                api: api_item.id.clone(),
                request: HttpRequest {
                    uri: "http://old.test".into(),
                    ..Default::default()
                },
                status: Some(200),
                body: b"old-body".to_vec(),
                ..Default::default()
            },
            10,
        )
        .await
        .expect("add old");
    let _new = storage
        .history()
        .add(
            HttpResponse {
                collection: collection.id.clone(),
                api: api_item.id.clone(),
                request: HttpRequest {
                    uri: "http://new.test".into(),
                    ..Default::default()
                },
                status: Some(200),
                body: b"new-body".to_vec(),
                ..Default::default()
            },
            10,
        )
        .await
        .expect("add new");
    storage
        .tree()
        .save_request(
            collection.id.clone(),
            api_item.id.clone(),
            HttpRequest {
                uri: "http://active-draft.test".into(),
                ..Default::default()
            },
        )
        .await
        .expect("save active");

    let state = open(&storage, collection, cx);
    state.update(cx, |state, cx| state.select(&api_item.id, cx));
    cx.run_until_parked();
    let api = editor(&state, cx);
    api.update(cx, |api, cx| api.choose_response(&old.id, cx));
    cx.run_until_parked();

    api.read_with(cx, |api, _| {
        let shown = api.shown_response().expect("shown");
        assert_eq!(shown.id, old.id);
        assert_eq!(shown.body, b"old-body");
        assert_eq!(api.request().uri, "http://active-draft.test");
        assert!(api.can_restore_shown_request());
    });

    api.update(cx, |api, cx| api.restore_shown_request(cx));
    api.read_with(cx, |api, _| {
        assert_eq!(api.request().uri, "http://old.test");
        assert!(!api.can_restore_shown_request());
    });
}

/// F2: an API asked for while the project loads is selected once it
/// and the reader's state of it are read, over the selection kept.
#[gpui_kit::test]
async fn an_api_asked_for_while_loading_is_selected(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    state.update(cx, |state, cx| state.create_api(None, "a".into(), cx));
    state.update(cx, |state, cx| state.create_api(None, "b".into(), cx));
    cx.run_until_parked();
    let (a, b) = (find(&state, "a", cx), find(&state, "b", cx));
    assert_eq!(
        state.read_with(cx, |state, _| state.opened_api().map(|api| api.id.clone())),
        Some(b)
    );
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    drop(state);
    let state = cx.new(|cx| WorkspaceState::new(sender(&storage, true), collection.clone(), cx));
    state.update(cx, |state, cx| state.select_when_loaded(a.clone(), cx));
    cx.run_until_parked();
    assert_eq!(
        state.read_with(cx, |state, _| state.opened_api().map(|api| api.id.clone())),
        Some(a),
        "the one asked for, not the one kept"
    );
}

/// A3: a run sends the APIs in the tree's order, once for each row,
/// and says how each went; what it sent is in the histories.
#[gpui_kit::test]
async fn a_run_sends_in_order_and_says_how_each_went(cx: &mut TestAppContext) {
    use cyberapi_core::assertions::{Assertion, Op, Subject};
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    for (name, uri) in [("a", "http://a.test/1"), ("b", "http://b.test/2")] {
        state.update(cx, |state, cx| state.create_api(None, name.into(), cx));
        cx.run_until_parked();
        let api = editor(&state, cx);
        api.update(cx, |api, cx| api.set_uri(uri.into(), cx));
        if name == "b" {
            api.update(cx, |api, cx| {
                api.set_assertions(
                    vec![Assertion {
                        subject: Subject::Status,
                        op: Op::Equals,
                        expected: "201".into(),
                        ..Default::default()
                    }],
                    cx,
                )
            });
        }
        cx.executor().advance_clock(SAVE_DELAY);
        cx.run_until_parked();
    }
    let run = cx.new(|cx| crate::states::RunState::new(state.clone(), None, cx));
    let names: Vec<String> = run.read_with(cx, |run, _| run.planned().iter().map(|p| p.name.clone()).collect());
    assert_eq!(names, ["b", "a"], "the tree's order: a new API goes first");
    run.update(cx, |run, cx| {
        run.start("n\n1\n2", HashMap::new(), cyberapi_core::run::RunOptions::default(), cx)
    })
    .expect("the data reads");
    assert!(run.read_with(cx, |run, _| run.running()));
    for _ in 0..10 {
        cx.executor().advance_clock(Duration::from_millis(60));
        cx.run_until_parked();
    }
    run.read_with(cx, |run, _| {
        assert!(!run.running(), "over");
        assert_eq!(run.passes(), 2);
        let places: Vec<(usize, usize)> = run.results().iter().map(|r| (r.pass, r.step)).collect();
        assert_eq!(places, [(0, 0), (0, 1), (1, 0), (1, 1)]);
        assert_eq!(run.tally(), (2, 2), "b's 200 is not the 201 it asks for");
    });
    let a = find(&state, "a", cx);
    let kept = storage.history().list(collection.id.clone(), a).await.expect("list");
    assert_eq!(kept.len(), 2, "each send kept");
    // Data that does not read starts nothing.
    let started = run.update(cx, |run, cx| {
        run.start("[1", HashMap::new(), cyberapi_core::run::RunOptions::default(), cx)
    });
    assert!(started.is_err());
    assert_eq!(
        run.read_with(cx, |run, _| run.results().len()),
        4,
        "the last run still shown"
    );
}

/// M2 / R7: manual sends extract into the session runtime layer (never
/// saved into variables/project), re-hydrate on reopen without opening the
/// extractor tab, and can be triggered directly from a dependent API.
#[gpui_kit::test]
async fn manual_send_extractions_apply_rehydrate_and_send_producer(cx: &mut TestAppContext) {
    use cyberapi_core::assertions::{Extraction, Subject};
    use std::sync::Mutex;

    struct AuthFlowEngine {
        token: &'static str,
        seen: Mutex<Vec<PreparedRequest>>,
    }
    impl HttpEngine for AuthFlowEngine {
        fn send(&self, req: PreparedRequest) -> SendFuture {
            self.seen.lock().expect("seen").push(req.clone());
            let token = self.token;
            let body = if req.url.ends_with("/login") {
                format!(r#"{{"token":"{token}"}}"#).into_bytes()
            } else {
                b"{}".to_vec()
            };
            Box::pin(async move {
                Ok(Exchange {
                    status: 200,
                    body,
                    ..Default::default()
                })
            })
        }
    }

    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let engine = Arc::new(AuthFlowEngine {
        token: "jwt-xyz",
        seen: Mutex::new(Vec::new()),
    });
    let make_sender = |eng: Arc<AuthFlowEngine>| Sender {
        engine: eng,
        ..sender(&storage, true)
    };
    let state = cx.new(|cx| WorkspaceState::new(make_sender(engine.clone()), collection.clone(), cx));
    cx.run_until_parked();

    // Create Login (extracts `token`) and Profile (`Authorization: Bearer {{token}}`).
    state.update(cx, |state, cx| state.create_api(None, "Login".into(), cx));
    cx.run_until_parked();
    let login_id = find(&state, "Login", cx);
    let login_editor = editor(&state, cx);
    login_editor.update(cx, |api, cx| {
        api.set_uri("https://api.test/login".into(), cx);
        api.set_extractions(
            vec![Extraction {
                enabled: true,
                name: "token".into(),
                subject: Subject::Json,
                target: "$.token".into(),
            }],
            cx,
        );
        api.save_now(cx);
    });
    cx.run_until_parked();

    state.update(cx, |state, cx| state.create_api(None, "Profile".into(), cx));
    cx.run_until_parked();
    let profile_id = find(&state, "Profile", cx);
    let profile_editor = editor(&state, cx);
    profile_editor.update(cx, |api, cx| {
        api.set_uri("https://api.test/profile".into(), cx);
        api.set_auth(
            Auth::Bearer {
                token: "{{token}}".into(),
            },
            cx,
        );
        api.save_now(cx);
    });
    cx.run_until_parked();

    // Before sending Login, Profile detects Login as the missing producer.
    let missing = state.read_with(cx, |ws, cx| {
        ws.missing_extractions(&profile_id, profile_editor.read(cx).request(), None, cx)
    });
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].producer_id, login_id);
    assert_eq!(missing[0].variables, ["token"]);

    // Trigger producer send directly from Profile without changing selection.
    let send_task = state.update(cx, |ws, cx| {
        ws.send_producer(login_id.clone(), Answers::default(), None, cx)
    });
    let outcome = send_task.await;
    assert!(matches!(
        outcome,
        ProducerSendResult::Answered {
            status: Some(200),
            ref extracted,
            ..
        } if extracted == &vec!["token".to_string()]
    ));
    cx.run_until_parked();
    state.read_with(cx, |ws, cx| {
        assert_eq!(ws.selected(), Some(&profile_id), "selection stays on Profile");
        assert_eq!(ws.runtime_values(), [("token".into(), "jwt-xyz".into())]);
        assert!(
            ws.missing_extractions(&profile_id, profile_editor.read(cx).request(), None, cx)
                .is_empty()
        );
    });

    // Manual send of Profile uses extracted runtime token, without writing any project variables.
    profile_editor.update(cx, |api, cx| api.send_or_cancel(Answers::default(), cx));
    cx.run_until_parked();
    {
        let seen = engine.seen.lock().expect("seen");
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[1].header("authorization"), Some("Bearer jwt-xyz"));
    }
    assert!(
        storage
            .variables()
            .list(collection.id.clone(), VariableCategory::Custom)
            .await
            .expect("custom")
            .is_empty(),
        "extractions are never written to project variables"
    );

    // Simulate restart: reopen WorkspaceState on the same storage (Profile was last selected,
    // so Login is NOT opened in a tab yet). Re-hydration recovers `token` from Login's latest response.
    drop(profile_editor);
    drop(login_editor);
    drop(state);
    let reopened = cx.new(|cx| WorkspaceState::new(make_sender(engine.clone()), collection.clone(), cx));
    cx.run_until_parked();
    reopened.read_with(cx, |ws, cx| {
        assert_eq!(ws.selected(), Some(&profile_id));
        assert_eq!(ws.runtime_values(), [("token".into(), "jwt-xyz".into())]);
        let resolved = ws.resolve_var(
            "token",
            template_hints::VarRefKind::Value,
            Some(&profile_id),
            None,
            None,
        );
        assert_eq!(resolved.value.as_deref(), Some("jwt-xyz"));
        assert_eq!(resolved.source, template_hints::VarSource::Extracted("Login".into()));
        assert!(
            ws.missing_extractions(&profile_id, &ws.opened_api().expect("profile").request, None, cx)
                .is_empty()
        );
    });
}

/// A7: a load test sends the API so many times and counts them; none
/// is kept in its history.
#[gpui_kit::test]
async fn a_load_test_counts_what_it_sent(cx: &mut TestAppContext) {
    use cyberapi_core::load::{Limit, Plan};
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    state.update(cx, |state, cx| state.create_api(None, "a".into(), cx));
    cx.run_until_parked();
    let api = editor(&state, cx);
    api.update(cx, |api, cx| api.set_uri("http://a.test/1".into(), cx));
    cx.executor().advance_clock(SAVE_DELAY);
    cx.run_until_parked();
    let a = find(&state, "a", cx);
    let load = cx.new(|cx| crate::states::LoadState::new(state.clone(), a.clone(), cx));
    let plan = Plan {
        senders: 3,
        limit: Limit::Count(7),
        ..Default::default()
    };
    load.update(cx, |load, cx| load.start(plan, HashMap::new(), cx));
    assert!(load.read_with(cx, |load, _| load.running()));
    for _ in 0..10 {
        cx.executor().advance_clock(Duration::from_millis(400));
        cx.run_until_parked();
    }
    load.read_with(cx, |load, _| {
        assert!(!load.running(), "over");
        assert_eq!(load.failure(), None);
        assert_eq!((load.summary().sent, load.summary().failed), (7, 0));
        assert_eq!(load.plan(), Some(plan));
    });
    let kept = storage.history().list(collection.id.clone(), a).await.expect("list");
    assert!(kept.is_empty(), "nothing kept");
}

/// D4: the project's newest responses, any API's; one picked opens its
/// API and is shown there, its request put back.
#[gpui_kit::test]
async fn the_recent_list_opens_a_response_where_it_was(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    state.update(cx, |state, cx| state.create_api(None, "a".into(), cx));
    state.update(cx, |state, cx| state.create_api(None, "b".into(), cx));
    cx.run_until_parked();
    let (a, b) = (find(&state, "a", cx), find(&state, "b", cx));
    let mut kept = Vec::new();
    for (api, uri) in [
        (&a, "http://a.test/1"),
        (&a, "http://a.test/2"),
        (&b, "http://b.test/1"),
    ] {
        let response = HttpResponse {
            collection: collection.id.clone(),
            api: api.clone(),
            request: HttpRequest {
                uri: uri.into(),
                ..Default::default()
            },
            status: Some(200),
            body: b"{}".to_vec(),
            ..Default::default()
        };
        kept.push(
            storage
                .history()
                .add(response, cyberapi_core::response::HISTORY_LIMIT)
                .await
                .expect("kept"),
        );
    }
    state.update(cx, |state, cx| state.load_recent(cx));
    assert!(state.read_with(cx, |state, _| state.recent().is_none()), "being read");
    cx.run_until_parked();
    let listed: Vec<String> = state.read_with(cx, |state, _| match state.recent() {
        Some(Ok(responses)) => responses.iter().map(|response| response.id.clone()).collect(),
        other => panic!("read: {other:?}"),
    });
    assert_eq!(listed, [kept[2].id.as_str(), kept[1].id.as_str(), kept[0].id.as_str()]);
    assert_eq!(
        state.read_with(cx, |state, _| state.api_name(&a).map(str::to_string)),
        Some("a".into())
    );

    // `b` is open; the oldest of `a` is picked without overwriting `a`'s active request.
    state.update(cx, |state, cx| state.open_response(&a, &kept[0].id, cx));
    cx.run_until_parked();
    let api = editor(&state, cx);
    api.read_with(cx, |api, _| {
        assert_eq!(api.api(), &a);
        assert_eq!(
            api.shown_response().map(|shown| shown.id.clone()),
            Some(kept[0].id.clone())
        );
        assert_eq!(api.request().uri, "");
        assert!(api.can_restore_shown_request());
    });
    api.update(cx, |api, cx| api.restore_shown_request(cx));
    api.read_with(cx, |api, _| {
        assert_eq!(api.request().uri, "http://a.test/1");
        assert!(!api.can_restore_shown_request());
    });
}

#[gpui_kit::test]
async fn saved_run_plan_preserves_settings_executes_conditions_and_tallies_skips(cx: &mut TestAppContext) {
    use crate::states::{RunState, RunTarget};
    use cyberapi_core::assertions::{Assertion, Extraction, Op, Subject};
    use cyberapi_core::run_plan::{RunPlan, RunPlanStep, StepCondition};
    use std::sync::Mutex;

    struct LoginFlowEngine {
        hits: Mutex<Vec<String>>,
    }
    impl HttpEngine for LoginFlowEngine {
        fn send(&self, req: PreparedRequest) -> SendFuture {
            self.hits.lock().expect("hits").push(req.url.clone());
            let body = if req.url.ends_with("/login") {
                br#"{"token":"tok-9"}"#.to_vec()
            } else {
                b"{}".to_vec()
            };
            Box::pin(async move {
                Ok(Exchange {
                    status: 200,
                    body,
                    ..Default::default()
                })
            })
        }
    }

    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let engine = Arc::new(LoginFlowEngine {
        hits: Mutex::new(Vec::new()),
    });
    let state = cx.new(|cx| {
        let mut s = sender(&storage, false);
        s.engine = engine.clone();
        WorkspaceState::new(s, collection.clone(), cx)
    });
    cx.run_until_parked();

    // Preserve pre-existing settings fields when saving a run plan.
    state.update(cx, |ws, cx| {
        let mut settings = ws.project_settings().clone();
        settings.public_docs = true;
        ws.set_project_settings(settings, cx);
    });
    cx.run_until_parked();

    state.update(cx, |ws, cx| ws.create_api(None, "login".into(), cx));
    state.update(cx, |ws, cx| ws.create_api(None, "profile".into(), cx));
    cx.run_until_parked();
    let login = find(&state, "login", cx);
    let profile = find(&state, "profile", cx);

    state.update(cx, |ws, cx| ws.select(&login, cx));
    cx.run_until_parked();
    editor(&state, cx).update(cx, |api, cx| {
        api.set_uri("http://plan.test/login".into(), cx);
        api.set_extractions(
            vec![Extraction {
                name: "token".into(),
                subject: Subject::Json,
                target: "$.token".into(),
                ..Default::default()
            }],
            cx,
        );
    });
    cx.run_until_parked();
    state.update(cx, |ws, cx| ws.select(&profile, cx));
    cx.run_until_parked();
    editor(&state, cx).update(cx, |api, cx| {
        api.set_uri("http://plan.test/profile".into(), cx);
        api.set_assertions(
            vec![Assertion {
                enabled: true,
                subject: Subject::Status,
                op: Op::Equals,
                expected: "200".into(),
                ..Default::default()
            }],
            cx,
        );
    });
    cx.executor().advance_clock(SAVE_DELAY);
    cx.run_until_parked();

    let missing_id = cyberapi_core::ItemId::new("01MISSING00000000000000001");
    let saved = state
        .update(cx, |ws, cx| {
            ws.save_run_plan(
                RunPlan {
                    id: String::new(),
                    name: "Auth Chain".into(),
                    description: "Login once then reuse token".into(),
                    steps: vec![
                        RunPlanStep {
                            id: String::new(),
                            api: login.clone(),
                            enabled: true,
                            condition: StepCondition::VarMissing { name: "token".into() },
                        },
                        RunPlanStep {
                            id: String::new(),
                            api: profile.clone(),
                            enabled: true,
                            condition: StepCondition::VarExists { name: "token".into() },
                        },
                        RunPlanStep {
                            id: String::new(),
                            api: missing_id,
                            enabled: true,
                            condition: StepCondition::Always,
                        },
                    ],
                    delay_ms: 0,
                    retries: 0,
                    bail: true,
                },
                cx,
            )
        })
        .expect("saved plan");
    cx.run_until_parked();
    assert!(!saved.id.is_empty());
    state.read_with(cx, |ws, _| {
        assert!(ws.project_settings().public_docs, "unrelated settings preserved");
        assert_eq!(ws.run_plans().len(), 1);
    });

    let run = cx.new(|cx| RunState::with_target(state.clone(), RunTarget::Plan(saved.id.clone()), cx));
    run.update(cx, |r, cx| {
        r.start(
            "n\n1\n2",
            HashMap::new(),
            cyberapi_core::run::RunOptions {
                delay_ms: 0,
                retries: 0,
                bail: true,
            },
            cx,
        )
    })
    .expect("start plan");
    for _ in 0..10 {
        cx.executor().advance_clock(Duration::from_millis(60));
        cx.run_until_parked();
    }

    run.read_with(cx, |r, cx| {
        assert!(!r.running());
        assert_eq!(r.passes(), 2);
        // Pass 1: login (pass), profile (pass), missing (skip)
        // Pass 2: login (skip), profile (pass), missing (skip)
        assert_eq!(r.tally(), (3, 0));
        assert_eq!(r.skipped_count(), 3);
        let (suite, cases) = r.report_cases(cx);
        assert_eq!(suite, "Auth Chain");
        assert_eq!(cases.len(), 6);
        assert_eq!(cases.iter().filter(|c| c.skipped.is_some()).count(), 3);
    });
    assert_eq!(
        *engine.hits.lock().expect("hits"),
        [
            "http://plan.test/login",
            "http://plan.test/profile",
            "http://plan.test/profile",
        ]
    );
}
