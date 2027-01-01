use super::ResponsePanel;
use super::body::{editor_text, effective_response_language};
use super::summary::{SummaryLayout, status_badge_content};
use crate::Extras;
use crate::json_view_local::JsonView;
use crate::states::{AppStore, WorkspaceState};
use cyberapi_core::assertions::{Assertion, Op, Subject};
use cyberapi_core::model::{HttpMethod, HttpRequest};
use cyberapi_core::prefs::{AppPrefs, SendPrefs, Timeouts};
use cyberapi_core::response::{HttpResponse, TREE_LIMIT, WRAP_LINE_LIMIT, unwrappable_line};
use cyberapi_core::template::NoFiles;
use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
use cyberapi_service::Sender;
use cyberapi_store::{MemoryStore, NewCollection};
use gpui_kit::component::Root;
use gpui_kit::component::Size;
use gpui_kit::component::resizable::ResizableState;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext, px, size};
use std::sync::Arc;

/// Text stops at the settings' limit. Bytes keep the hex limit.
#[test]
fn a_text_body_is_clipped_at_the_settings_limit_and_bytes_are_not() {
    let text = HttpResponse {
        headers: vec![("content-type".into(), "text/plain".into())],
        body: b"abcdef".to_vec(),
        ..Default::default()
    };
    let (_, shown, clipped, hex) = editor_text(&text, false, 4);
    assert!(!hex);
    assert_eq!(shown, "abcd");
    assert_eq!(clipped, Some(4));
    let (_, shown, clipped, _) = editor_text(&text, false, 6);
    assert_eq!(shown, "abcdef");
    assert_eq!(clipped, None);

    let bytes = HttpResponse {
        headers: vec![("content-type".into(), "application/octet-stream".into())],
        body: vec![0, 1, 2, 3, 255],
        ..Default::default()
    };
    let (_, _, clipped, hex) = editor_text(&bytes, false, 1);
    assert!(hex);
    assert_eq!(clipped, None, "hex keeps its own limit");
}

#[test]
fn test_new_response_opens_pretty() {
    assert_eq!(JsonView::default(), JsonView::Pretty);
    let resp = HttpResponse {
        headers: vec![("content-type".into(), "application/json".into())],
        body: br#"{"a":1,"b":[true,false]}"#.to_vec(),
        ..Default::default()
    };
    let pretty = JsonView::default() == JsonView::Pretty;
    let (lang, shown, clipped, hex) = editor_text(&resp, pretty, 256 * 1024);
    assert_eq!(lang, "json");
    assert!(!hex);
    assert_eq!(clipped, None);
    assert_eq!(
        shown,
        "{\n    \"a\": 1,\n    \"b\": [\n        true,\n        false\n    ]\n}"
    );
}

#[test]
fn test_huge_response_json_prefix_performance() {
    let mut body = Vec::with_capacity(512 * 1024);
    body.extend_from_slice(br#"{"items":["#);
    while body.len() < 300 * 1024 {
        body.extend_from_slice(br#"{"id":12345,"name":"cyberapi"},"#);
    }
    body.extend_from_slice(br#"{"id":99999}]}"#);

    let resp = HttpResponse {
        headers: vec![("content-type".into(), "application/json".into())],
        body,
        ..Default::default()
    };
    let limit = 64 * 1024;
    let (lang, shown, clipped, hex) = editor_text(&resp, true, limit);
    assert_eq!(lang, "json");
    assert!(!hex);
    assert_eq!(clipped, Some(limit));
    assert!(shown.starts_with("{\n    \"items\": [\n        {\n            \"id\": 12345"));
}

#[test]
fn test_json_tree_limit_safeguard() {
    assert_eq!(TREE_LIMIT, 16 * 1024 * 1024);
    let oversized = TREE_LIMIT + 1;
    assert!(oversized > TREE_LIMIT);
}

#[test]
fn test_wrap_line_limit_safeguard() {
    assert_eq!(WRAP_LINE_LIMIT, 64 * 1024);
    let short = "a\nb\nc";
    assert_eq!(unwrappable_line(short), None);
    let long_line = "x".repeat(WRAP_LINE_LIMIT + 10);
    assert_eq!(unwrappable_line(&long_line), Some(WRAP_LINE_LIMIT + 10));
}

#[test]
fn test_malformed_json_fallback_lossy() {
    let malformed = HttpResponse {
        headers: vec![("content-type".into(), "application/json".into())],
        body: b"{\"unclosed\": 123".to_vec(),
        ..Default::default()
    };
    let (lang, shown, clipped, hex) = editor_text(&malformed, true, 256 * 1024);
    assert_eq!(lang, "json");
    assert!(!hex);
    assert_eq!(clipped, None);
    assert_eq!(shown, "{\"unclosed\": 123");
}

#[test]
fn long_lines_skip_highlighting_only_when_single_threaded() {
    assert_eq!(effective_response_language("json", None, false), "json");
    assert_eq!(
        effective_response_language("json", Some(WRAP_LINE_LIMIT + 1), false),
        "text"
    );
    assert_eq!(
        effective_response_language("json", Some(WRAP_LINE_LIMIT + 1), true),
        "json"
    );
}

struct NoEngine;

impl HttpEngine for NoEngine {
    fn send(&self, _: PreparedRequest) -> SendFuture {
        Box::pin(std::future::pending())
    }
}

#[gpui_kit::test]
async fn response_panel_renders_restore_action_for_diverged_history_across_widths(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = MemoryStore::new();
    let storage = store.storage();
    cx.update(|cx| {
        AppStore::init(
            storage.clone(),
            Arc::new(NoEngine),
            AppPrefs::default(),
            Extras::default(),
            cx,
        );
    });
    let collection = pollster::block_on(storage.collections().create(NewCollection {
        name: "p".into(),
        ..Default::default()
    }))
    .expect("create collection");
    let inserted =
        pollster::block_on(storage.tree().create_api(collection.id.clone(), None, "users".into())).expect("create api");
    let api_id = inserted.item.id;
    let first = pollster::block_on(storage.history().add(
        HttpResponse {
            collection: collection.id.clone(),
            api: api_id.clone(),
            request: HttpRequest {
                uri: "https://old.test/v1".into(),
                ..Default::default()
            },
            status: Some(200),
            body: br#"{"ok":true}"#.to_vec(),
            ..Default::default()
        },
        10,
    ))
    .expect("add first");
    pollster::block_on(storage.tree().save_request(
        collection.id.clone(),
        api_id.clone(),
        HttpRequest {
            uri: "https://draft.test/v2".into(),
            ..Default::default()
        },
    ))
    .expect("save active draft");

    let sender = Sender {
        storage,
        engine: Arc::new(NoEngine),
        files: Arc::new(NoFiles("no files in tests")),
        env: Arc::new(cyberapi_core::template::NoEnv("no environment in tests")),
        op: Arc::new(cyberapi_core::template::NoOp("no 1Password in tests")),
        user_agent: "CyberAPI/test".into(),
        timeouts: Timeouts::default(),
        sending: SendPrefs::default(),
        inherited: Default::default(),
        environment: None,
        tokens: Default::default(),
        secrets: Default::default(),
        runtime: Vec::new(),
        cookie_scope: Default::default(),
        scripts: Default::default(),
    };
    let workspace = cx.new(|cx| WorkspaceState::new(sender, collection, cx));
    cx.run_until_parked();
    workspace.update(cx, |ws, cx| ws.select(&api_id, cx));
    cx.run_until_parked();
    let api = workspace.read_with(cx, |ws, _| ws.api().expect("selected api").clone());
    api.update(cx, |api, cx| api.choose_response(&first.id, cx));
    cx.run_until_parked();
    assert!(api.read_with(cx, |api, _| api.can_restore_shown_request()));

    for width in [900., 340.] {
        let mut built: Option<Entity<ResponsePanel>> = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(width), px(540.)), |window, cx| {
                let panel = cx.new(|cx| ResponsePanel::new(workspace.clone(), api.clone(), window, cx));
                built = Some(panel.clone());
                Root::new(panel, window, cx)
            })
            .into();
        let panel = built.expect("panel");
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert!(panel.read(cx).shown_body(cx).contains("\"ok\": true"));
        })
        .expect("render wide/narrow");
    }

    api.update(cx, |api, cx| api.restore_shown_request(cx));
    cx.run_until_parked();
    api.read_with(cx, |api, _| {
        assert_eq!(api.request().uri, "https://old.test/v1");
        assert!(!api.can_restore_shown_request());
    });
}

#[gpui_kit::test]
async fn response_panel_renders_compact_summary_at_240px_and_18px_font(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let narrow = SummaryLayout::for_rems(240.0 / 18.0);
    assert!(narrow.tight_bar);
    assert!(narrow.ultra_tight);
    assert!(narrow.compact_assertions);
    assert!(narrow.compact_restore);
    assert_eq!(narrow.action_size(), Size::XSmall);

    let wide = SummaryLayout::for_rems(32.0);
    assert!(!wide.tight_bar);
    assert!(!wide.ultra_tight);
    assert_eq!(wide.action_size(), Size::Small);

    cx.update(|cx| {
        let ok_200 = HttpResponse {
            status: Some(200),
            ..Default::default()
        };
        assert_eq!(status_badge_content(&ok_200, true, cx).0, "200");
        assert_eq!(status_badge_content(&ok_200, true, cx).1.as_deref(), Some("200 OK"));
        assert_eq!(status_badge_content(&ok_200, false, cx).0, "200 OK");
        assert_eq!(status_badge_content(&ok_200, false, cx).1, None);

        let grpc_ok = HttpResponse {
            request: HttpRequest {
                method: HttpMethod::Grpc,
                ..Default::default()
            },
            headers: vec![("grpc-status".into(), "0".into())],
            status: Some(200),
            ..Default::default()
        };
        assert_eq!(status_badge_content(&grpc_ok, true, cx).0, "0");
        assert_eq!(status_badge_content(&grpc_ok, true, cx).1.as_deref(), Some("0 OK"));
    });

    let store = MemoryStore::new();
    let storage = store.storage();
    cx.update(|cx| {
        AppStore::init(
            storage.clone(),
            Arc::new(NoEngine),
            AppPrefs::default(),
            Extras::default(),
            cx,
        );
    });
    let collection = pollster::block_on(storage.collections().create(NewCollection {
        name: "p".into(),
        ..Default::default()
    }))
    .expect("create collection");
    let inserted =
        pollster::block_on(storage.tree().create_api(collection.id.clone(), None, "users".into())).expect("create api");
    let api_id = inserted.item.id;
    let first = pollster::block_on(storage.history().add(
        HttpResponse {
            collection: collection.id.clone(),
            api: api_id.clone(),
            request: HttpRequest {
                uri: "https://old.test/v1".into(),
                ..Default::default()
            },
            status: Some(200),
            body: br#"{"ok":true}"#.to_vec(),
            ..Default::default()
        },
        10,
    ))
    .expect("add first");
    pollster::block_on(storage.tree().save_request(
        collection.id.clone(),
        api_id.clone(),
        HttpRequest {
            uri: "https://draft.test/v2".into(),
            assertions: vec![Assertion {
                subject: Subject::Status,
                op: Op::Equals,
                expected: "200".into(),
                ..Default::default()
            }],
            ..Default::default()
        },
    ))
    .expect("save active draft");

    let sender = Sender {
        storage,
        engine: Arc::new(NoEngine),
        files: Arc::new(NoFiles("no files in tests")),
        env: Arc::new(cyberapi_core::template::NoEnv("no environment in tests")),
        op: Arc::new(cyberapi_core::template::NoOp("no 1Password in tests")),
        user_agent: "CyberAPI/test".into(),
        timeouts: Timeouts::default(),
        sending: SendPrefs::default(),
        inherited: Default::default(),
        environment: None,
        tokens: Default::default(),
        secrets: Default::default(),
        runtime: Vec::new(),
        cookie_scope: Default::default(),
        scripts: Default::default(),
    };
    let workspace = cx.new(|cx| WorkspaceState::new(sender, collection, cx));
    cx.run_until_parked();
    workspace.update(cx, |ws, cx| ws.select(&api_id, cx));
    cx.run_until_parked();
    let api = workspace.read_with(cx, |ws, _| ws.api().expect("selected api").clone());
    api.update(cx, |api, cx| api.choose_response(&first.id, cx));
    cx.run_until_parked();

    let mut built: Option<Entity<ResponsePanel>> = None;
    let window: AnyWindowHandle = cx
        .open_window(size(px(720.), px(600.)), |window, cx| {
            window.set_rem_size(px(18.));
            let columns = cx.new(|_| ResizableState::default());
            let panel = cx.new(|cx| {
                let mut panel = ResponsePanel::new(workspace.clone(), api.clone(), window, cx);
                panel.set_column_slot(super::super::column_slot::ColumnSlot::workspace(columns, 1), cx);
                panel
            });
            built = Some(panel.clone());
            Root::new(panel, window, cx)
        })
        .into();
    let panel = built.expect("panel");
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.set_rem_size(px(18.));
        let col_rems = panel.read(cx).column_slot.width_rems(window, cx);
        assert!(col_rems < 16.0, "expected ultra-tight ~13.33 rem, got {col_rems}");
        window.render_frame(cx);
        assert!(panel.read(cx).shown_body(cx).contains("\"ok\": true"));
    })
    .expect("render 240px column at 18px rem");
}

#[gpui_kit::test]
async fn info_tab_shows_sent_host_override(cx: &mut TestAppContext) {
    use super::ResponseTab;
    use cyberapi_core::response::SentRequest;

    let store = MemoryStore::new();
    let storage = store.storage();
    cx.update(|cx| {
        gpui_kit::init(cx);
        AppStore::init(
            storage.clone(),
            Arc::new(NoEngine),
            AppPrefs::default(),
            Extras::default(),
            cx,
        );
    });
    let collection = pollster::block_on(storage.collections().create(NewCollection {
        name: "p".into(),
        ..Default::default()
    }))
    .expect("create collection");
    let inserted =
        pollster::block_on(storage.tree().create_api(collection.id.clone(), None, "users".into())).expect("create api");
    let api_id = inserted.item.id;
    let resp = pollster::block_on(storage.history().add(
        HttpResponse {
            collection: collection.id.clone(),
            api: api_id.clone(),
            status: Some(200),
            sent: Some(SentRequest {
                method: "GET".into(),
                url: "https://api.example.com/v1".into(),
                host_override: Some("127.0.0.1".into()),
                headers: Vec::new(),
                body: None,
                body_size: 0,
            }),
            ..Default::default()
        },
        10,
    ))
    .expect("add response");

    let sender = Sender {
        storage,
        engine: Arc::new(NoEngine),
        files: Arc::new(NoFiles("no files in tests")),
        env: Arc::new(cyberapi_core::template::NoEnv("no environment in tests")),
        op: Arc::new(cyberapi_core::template::NoOp("no 1Password in tests")),
        user_agent: "CyberAPI/test".into(),
        timeouts: Timeouts::default(),
        sending: SendPrefs::default(),
        inherited: Default::default(),
        environment: None,
        tokens: Default::default(),
        secrets: Default::default(),
        runtime: Vec::new(),
        cookie_scope: Default::default(),
        scripts: Default::default(),
    };
    let workspace = cx.new(|cx| WorkspaceState::new(sender, collection, cx));
    cx.run_until_parked();
    workspace.update(cx, |ws, cx| ws.select(&api_id, cx));
    cx.run_until_parked();
    let api = workspace.read_with(cx, |ws, _| ws.api().expect("api").clone());
    api.update(cx, |api, cx| api.choose_response(&resp.id, cx));
    cx.run_until_parked();

    let mut built: Option<Entity<ResponsePanel>> = None;
    let window: AnyWindowHandle = cx
        .open_window(size(px(720.), px(600.)), |window, cx| {
            let panel = cx.new(|cx| {
                let mut panel = ResponsePanel::new(workspace.clone(), api.clone(), window, cx);
                panel.tab = ResponseTab::Info;
                panel
            });
            built = Some(panel.clone());
            Root::new(panel, window, cx)
        })
        .into();
    let _panel = built.expect("panel");
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find(("response-sent-host-override", 0usize)).is_some());
    })
    .expect("rendered sent host_override row");
}
