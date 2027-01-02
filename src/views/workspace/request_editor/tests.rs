use super::*;
use crate::Extras;
use cyberapi_core::model::KvParam;
use cyberapi_core::prefs::{AppPrefs, SendPrefs, TextPrefs, Timeouts};
use cyberapi_core::template::NoFiles;
use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
use cyberapi_service::Sender;
use cyberapi_store::{MemoryStore, NewCollection};
use gpui_kit::component::Root;
use gpui_kit::{AnyWindowHandle, TestAppContext, px, size};
use std::sync::Arc;

struct NoEngine;

impl HttpEngine for NoEngine {
    fn send(&self, _: PreparedRequest) -> SendFuture {
        Box::pin(std::future::pending())
    }
}

struct Blank;

impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn setup_editor(
    query_in_url: bool,
    request: HttpRequest,
    cx: &mut TestAppContext,
) -> (
    Entity<WorkspaceState>,
    Entity<ApiState>,
    Entity<RequestEditor>,
    AnyWindowHandle,
) {
    cx.update(gpui_kit::init);
    let store = MemoryStore::new();
    let storage = store.storage();
    let prefs = AppPrefs {
        text: TextPrefs {
            query_in_url,
            ..Default::default()
        },
        ..Default::default()
    };
    cx.update(|cx| {
        AppStore::init(storage.clone(), Arc::new(NoEngine), prefs, Extras::default(), cx);
    });
    let collection = pollster::block_on(storage.collections().create(NewCollection {
        name: "p".into(),
        ..Default::default()
    }))
    .expect("create");
    let inserted =
        pollster::block_on(storage.tree().create_api(collection.id.clone(), None, "users".into())).expect("create api");
    let api_id = inserted.item.id;
    pollster::block_on(
        storage
            .tree()
            .save_request(collection.id.clone(), api_id.clone(), request),
    )
    .expect("save request");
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
    let window: AnyWindowHandle = cx
        .open_window(size(px(800.), px(600.)), |window, cx| {
            Root::new(cx.new(|_| Blank), window, cx)
        })
        .into();
    let editor = cx
        .update_window(window, |_, window, cx| {
            cx.new(|cx| RequestEditor::new(workspace.clone(), api.clone(), window, cx))
        })
        .expect("window");
    cx.run_until_parked();
    (workspace, api, editor, window)
}

#[test]
fn the_address_menu_skips_a_blank_environment_name() {
    let variables = vec![
        (String::new(), String::new()),
        ("  ".into(), "http://unused".into()),
        ("api_host".into(), "http://api.example.com:7001".into()),
        ("host".into(), String::new()),
    ];
    let listed: Vec<&str> = prefix_choices(&variables)
        .into_iter()
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(listed, ["api_host", "host"]);
}

#[test]
fn test_uri_field_text_respects_query_in_url_mode() {
    let req = HttpRequest {
        uri: "{{HOST}}/api/users#top".into(),
        query: vec![
            KvParam {
                key: "page".into(),
                value: "1".into(),
                enabled: true,
                ..Default::default()
            },
            KvParam {
                key: "debug".into(),
                value: "1".into(),
                enabled: false,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    assert_eq!(uri_field_text(&req, false), "/api/users#top");
    assert_eq!(uri_field_text(&req, true), "/api/users?page=1#top");
}

#[gpui_kit::test]
async fn test_query_in_url_mode_and_live_switch(cx: &mut TestAppContext) {
    let initial = HttpRequest {
        method: HttpMethod::Get,
        uri: "{{HOST}}/users".into(),
        query: vec![
            KvParam {
                key: "page".into(),
                value: "1".into(),
                enabled: true,
                description: "Page number".into(),
                ..Default::default()
            },
            KvParam {
                key: "hidden".into(),
                value: "off".into(),
                enabled: false,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let (workspace, api, editor, window) = setup_editor(true, initial, cx);

    // In query_in_url == true mode, the URL input shows the formatted query
    // and the Query tab is hidden when there are no path parameters.
    assert_eq!(editor.read_with(cx, |ed, cx| ed.shown_uri(cx)), "/users?page=1");
    assert!(
        !editor.read_with(cx, |ed, cx| ed.visible_tabs(cx).contains(&RequestTab::Query)),
        "Query tab is hidden when query_in_url is true and there are no path parameters"
    );
    workspace.update(cx, |ws, cx| ws.set_tab(&api, RequestTab::Query, cx));
    assert_eq!(
        editor.read_with(cx, |ed, cx| ed.effective_tab(RequestTab::Query, cx)),
        RequestTab::Headers,
        "GET falls back from hidden Query tab to Headers"
    );

    // Editing the URL in query_in_url == true mode keeps `?` in the input
    // while saving clean base `uri` + parsed `query` (preserving metadata & disabled rows).
    cx.update_window(window, |_, window, cx| {
        editor.update(cx, |ed, cx| {
            ed.type_uri("/users?page=2&limit=50", window, cx);
            ed.take_query(window, cx);
            ed.save_uri(cx);
        });
    })
    .expect("window");
    assert_eq!(
        editor.read_with(cx, |ed, cx| ed.shown_uri(cx)),
        "/users?page=2&limit=50"
    );
    let saved = api.read_with(cx, |api, _| api.request().clone());
    assert_eq!(saved.uri, "{{HOST}}/users");
    assert_eq!(saved.query.len(), 3);
    assert_eq!(saved.query[0].key, "page");
    assert_eq!(saved.query[0].value, "2");
    assert_eq!(saved.query[0].description, "Page number");
    assert_eq!(saved.query[1].key, "limit");
    assert_eq!(saved.query[1].value, "50");
    assert!(!saved.query[2].enabled);
    assert_eq!(saved.query[2].key, "hidden");

    // Live switch from query_in_url = true -> false strips `?` from URL input
    // and populates the Query table editor.
    cx.update(|cx| {
        let app = AppStore::global(cx).state().clone();
        let text = TextPrefs {
            query_in_url: false,
            ..app.read(cx).prefs().text.clone()
        };
        app.update(cx, |app, cx| app.set_text(text, cx));
    });
    cx.run_until_parked();
    assert_eq!(editor.read_with(cx, |ed, cx| ed.shown_uri(cx)), "/users");
    assert!(editor.read_with(cx, |ed, cx| ed.visible_tabs(cx).contains(&RequestTab::Query)));
}

#[gpui_kit::test]
async fn test_binary_content_type_and_flush_preservation(cx: &mut TestAppContext) {
    let initial = HttpRequest {
        method: HttpMethod::Post,
        uri: "{{HOST}}/upload".into(),
        content_type: ContentType::Binary,
        body: "file:///tmp/photo.png".into(),
        ..Default::default()
    };
    let (_workspace, api, editor, window) = setup_editor(false, initial, cx);
    cx.update_window(window, |_, window, cx| {
        editor.update(cx, |ed, cx| {
            // Flushing preserves file:// paths rather than overwriting them with an empty code editor.
            ed.flush(cx);
            assert_eq!(api.read(cx).request().body, "file:///tmp/photo.png");

            // Setting an override MIME updates headers.
            ed.binary_content_type
                .update(cx, |input, cx| input.set_value("image/webp", window, cx));
            ed.sync_binary_content_type_to_headers(window, cx);
            assert!(
                api.read(cx)
                    .request()
                    .headers
                    .iter()
                    .any(|kv| kv.enabled && kv.key == "Content-Type" && kv.value == "image/webp")
            );

            // Clearing the override removes the enabled Content-Type header.
            ed.binary_content_type
                .update(cx, |input, cx| input.set_value("", window, cx));
            ed.sync_binary_content_type_to_headers(window, cx);
            assert!(
                !api.read(cx)
                    .request()
                    .headers
                    .iter()
                    .any(|kv| kv.enabled && kv.key.eq_ignore_ascii_case("content-type"))
            );
        });
    })
    .expect("window");
}

#[gpui_kit::test]
async fn missing_extraction_banner_renders_and_clears_when_extracted(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;

    let profile_req = HttpRequest {
        method: HttpMethod::Get,
        uri: "https://api.test/me".into(),
        auth: cyberapi_core::auth::Auth::Bearer {
            token: "{{token}}".into(),
        },
        ..Default::default()
    };
    let (workspace, _profile, editor, _window) = setup_editor(false, profile_req, cx);

    // Add Login API with an enabled `token` extraction.
    workspace.update(cx, |ws, cx| ws.create_api(None, "Login".into(), cx));
    cx.run_until_parked();
    let login_id = workspace
        .read_with(cx, |ws, _| {
            ws.tree_data()
                .apis
                .iter()
                .find(|api| api.name == "Login")
                .map(|api| api.id.clone())
        })
        .expect("login api");
    // Save via the open Login editor so WorkspaceState holds the updated extractions.
    workspace.update(cx, |ws, cx| ws.select(&login_id, cx));
    cx.run_until_parked();
    if let Some(login_state) = workspace.read_with(cx, |ws, _| ws.api().cloned()) {
        login_state.update(cx, |api, cx| {
            api.set_extractions(
                vec![cyberapi_core::assertions::Extraction {
                    enabled: true,
                    name: "token".into(),
                    subject: cyberapi_core::assertions::Subject::Json,
                    target: "$.token".into(),
                }],
                cx,
            );
            api.save_now(cx);
        });
    }
    cx.run_until_parked();

    // Missing extraction is detected on the `users` RequestEditor and renders cleanly.
    let missing = editor.read_with(cx, |ed, cx| ed.missing_extractions(cx));
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].producer_name, "Login");
    assert_eq!(missing[0].variables, ["token"]);

    let render_window: AnyWindowHandle = cx
        .open_window(size(px(800.), px(600.)), |window, cx| {
            Root::new(editor.clone(), window, cx)
        })
        .into();
    cx.update_window(render_window, |_, window, cx| {
        window.render_frame(cx);
    })
    .expect("render with missing banner");

    // Once Login extracts `token`, the missing banner clears cleanly.
    workspace.update(cx, |ws, cx| {
        ws.record_extractions(&login_id, vec![("token".into(), "jwt-123".into())], cx);
    });
    cx.run_until_parked();
    let after = editor.read_with(cx, |ed, cx| ed.missing_extractions(cx));
    assert!(after.is_empty());
    cx.update_window(render_window, |_, window, cx| {
        window.render_frame(cx);
    })
    .expect("render after extraction");
}

#[gpui_kit::test]
async fn format_json_handles_jsonl_relaxed_and_incomplete_bodies(cx: &mut TestAppContext) {
    let req = HttpRequest {
        method: HttpMethod::Post,
        uri: "https://api.test/batch".into(),
        content_type: ContentType::Json,
        ..Default::default()
    };
    let (_workspace, api, editor, window) = setup_editor(false, req, cx);

    let samples = [
        (
            "{\"a\":1}\n{\"b\":{{value(x)}}}\n",
            "{\n    \"a\": 1\n}\n{\n    \"b\": {{value(x)}}\n}",
        ),
        (
            "{name: 'alice', active: True, tags: ['x',],}",
            "{\n    \"name\": \"alice\",\n    \"active\": true,\n    \"tags\": [\n        \"x\"\n    ]\n}",
        ),
        (
            "{\"a\": 1, \"nested\": {\"b\": [2",
            "{\n    \"a\": 1,\n    \"nested\": {\n        \"b\": [\n            2",
        ),
    ];

    for (raw, expected) in samples {
        let _ = cx.update_window(window, |_, window, cx| {
            editor.update(cx, |ed, cx| {
                ed.focus_body_at(raw, 0, window, cx);
                ed.format_json(window, cx);
            });
        });
        assert_eq!(editor.read_with(cx, |ed, cx| ed.shown_body(cx)), expected);
        assert_eq!(api.read_with(cx, |a, _| a.request().body.clone()), expected);
    }
}

#[gpui_kit::test]
async fn url_bar_completes_environment_variables_and_keeps_path_params_out_of_prefix_menu(cx: &mut TestAppContext) {
    use gpui_kit::test::TestWindowExt as _;

    let initial = HttpRequest {
        method: HttpMethod::Post,
        uri: "{{iam_auth_host}}/auth/realms/:realm/token".into(),
        variables: vec![
            KvParam {
                key: "realm".into(),
                value: "{{realm}}".into(),
                enabled: true,
                ..Default::default()
            },
            KvParam {
                key: "api_only_param".into(),
                value: "99".into(),
                enabled: true,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let (workspace, api, editor, _window) = setup_editor(false, initial, cx);
    let collection = workspace.read_with(cx, |ws, _| ws.collection().id.clone());
    let storage = cx.read(|cx| AppStore::global(cx).storage().clone());
    storage
        .variables()
        .create(cyberapi_store::NewVariable {
            collection: collection.clone(),
            category: cyberapi_core::model::VariableCategory::Environment,
            name: "iam_auth_host".into(),
            value: "https://auth.test".into(),
            enabled: true,
            environment: None,
        })
        .await
        .expect("host var");
    storage
        .variables()
        .create(cyberapi_store::NewVariable {
            collection,
            category: cyberapi_core::model::VariableCategory::Environment,
            name: "realm".into(),
            value: "master".into(),
            enabled: true,
            environment: None,
        })
        .await
        .expect("realm var");
    workspace.update(cx, |ws, cx| {
        ws.refresh_variables(cyberapi_core::model::VariableCategory::Environment, cx);
    });
    cx.run_until_parked();

    // `:realm` and `:api_only_param` path variables must not leak into or shadow the
    // URL environment prefix picker choices.
    let choices = editor.read_with(cx, |ed, cx| ed.url_prefix_choices(None, cx));
    assert!(choices.contains(&("iam_auth_host".into(), "https://auth.test".into())));
    assert!(choices.contains(&("realm".into(), "master".into())));
    assert!(!choices.iter().any(|(name, _)| name == "api_only_param"));

    // Typing `/auth/realms/{{re` in the URL bar offers `realm` and Enter completes it
    // without triggering a send.
    let mut window_editor = None;
    let render_window: AnyWindowHandle = cx
        .open_window(size(px(900.), px(600.)), |window, cx| {
            let ed = cx.new(|cx| RequestEditor::new(workspace.clone(), api.clone(), window, cx));
            window_editor = Some(ed.clone());
            Root::new(ed, window, cx)
        })
        .into();
    let window_editor = window_editor.expect("window editor built");
    cx.run_until_parked();
    cx.update_window(render_window, |_, window, cx| {
        window.render_frame(cx);
        let uri_input = window_editor.read(cx).uri.clone();
        uri_input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
            input.replace("/auth/realms/{{re", window, cx);
        });
    })
    .expect("window");
    cx.run_until_parked();

    assert!(window_editor.read_with(cx, |ed, cx| ed.uri_hints.read(cx).is_open()));

    cx.update_window(render_window, |_, window, cx| {
        window.render_frame(cx);
        window.press("enter", cx);
    })
    .expect("window");
    cx.run_until_parked();

    assert_eq!(
        window_editor.read_with(cx, |ed, cx| ed.shown_uri(cx)),
        "/auth/realms/{{realm}}"
    );
    assert!(!window_editor.read_with(cx, |ed, cx| ed.uri_hints.read(cx).is_open()));
    assert!(api.read_with(cx, |a, _| a.sending_since().is_none()));
}

#[gpui_kit::test]
async fn unresolved_variables_banner_tracks_live_draft_renders_narrow_and_warns_non_blocking_on_send(
    cx: &mut TestAppContext,
) {
    use cyberapi_core::response::Exchange;
    use gpui_kit::test::TestWindowExt as _;
    use std::sync::Mutex;

    struct RecordingEngine {
        sent: Mutex<Vec<PreparedRequest>>,
    }

    impl HttpEngine for RecordingEngine {
        fn send(&self, request: PreparedRequest) -> SendFuture {
            self.sent.lock().expect("sent").push(request);
            Box::pin(async {
                Ok(Exchange {
                    status: 200,
                    body: b"ok".to_vec(),
                    ..Default::default()
                })
            })
        }
    }

    cx.update(gpui_kit::init);
    let store = MemoryStore::new();
    let storage = store.storage();
    let engine = Arc::new(RecordingEngine {
        sent: Mutex::new(Vec::new()),
    });
    cx.update(|cx| {
        AppStore::init(
            storage.clone(),
            engine.clone(),
            AppPrefs::default(),
            Extras::default(),
            cx,
        );
    });
    let collection = pollster::block_on(storage.collections().create(NewCollection {
        name: "p".into(),
        ..Default::default()
    }))
    .expect("create");
    let login =
        pollster::block_on(storage.tree().create_api(collection.id.clone(), None, "Login".into())).expect("login api");
    pollster::block_on(storage.tree().save_request(
        collection.id.clone(),
        login.item.id.clone(),
        HttpRequest {
            method: HttpMethod::Post,
            uri: "https://api.test/login".into(),
            extractions: vec![cyberapi_core::assertions::Extraction {
                enabled: true,
                name: "auth_tok".into(),
                subject: cyberapi_core::assertions::Subject::Json,
                target: "$.token".into(),
            }],
            ..Default::default()
        },
    ))
    .expect("save login");
    let target =
        pollster::block_on(storage.tree().create_api(collection.id.clone(), None, "Items".into())).expect("target api");
    pollster::block_on(storage.tree().save_request(
        collection.id.clone(),
        target.item.id.clone(),
        HttpRequest {
            method: HttpMethod::Get,
            uri: "https://api.test/items/:item_id".into(),
            headers: vec![KvParam {
                key: "Authorization".into(),
                value: "Bearer {{auth_tok}}".into(),
                enabled: true,
                ..Default::default()
            }],
            ..Default::default()
        },
    ))
    .expect("save target");

    let sender = Sender {
        storage: storage.clone(),
        engine: engine.clone(),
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
    let workspace = cx.new(|cx| WorkspaceState::new(sender, collection.clone(), cx));
    cx.run_until_parked();
    workspace.update(cx, |ws, cx| ws.select(&target.item.id, cx));
    cx.run_until_parked();
    let api = workspace.read_with(cx, |ws, _| ws.api().expect("selected").clone());

    let mut built_editor = None;
    let render_window: AnyWindowHandle = cx
        .open_window(size(px(360.), px(600.)), |window, cx| {
            let ed = cx.new(|cx| RequestEditor::new(workspace.clone(), api.clone(), window, cx));
            built_editor = Some(ed.clone());
            Root::new(ed, window, cx)
        })
        .into();
    let editor = built_editor.expect("editor");
    cx.run_until_parked();

    // Empty `:item_id` path param is not flagged, and `auth_tok` is owned by `missing_extractions`.
    assert!(editor.read_with(cx, |ed, cx| ed.unresolved_variables(cx).is_empty()));
    assert_eq!(editor.read_with(cx, |ed, cx| ed.missing_extractions(cx).len()), 1);

    // Live typing `{{missing_seg}}` in the URL bar updates `unresolved_variables` before blur
    // and renders cleanly alongside `missing_extractions` even in a narrow 360px window.
    cx.update_window(render_window, |_, window, cx| {
        editor.update(cx, |ed, cx| {
            ed.type_uri("https://api.test/items/:item_id/{{missing_seg}}/{{uuid()}}", window, cx);
        });
        window.render_frame(cx);
    })
    .expect("render narrow");
    assert_eq!(
        editor.read_with(cx, |ed, cx| ed.unresolved_variables(cx)),
        vec!["missing_seg"]
    );

    // Sending with unresolved variables pushes a non-blocking warning and proceeds with send.
    cx.update_window(render_window, |_, window, cx| {
        editor.update(cx, |ed, cx| ed.send(window, cx));
        assert_eq!(window.notifications(cx).len(), 1);
    })
    .expect("send with warning");
    cx.run_until_parked();
    assert_eq!(engine.sent.lock().expect("sent").len(), 1);

    // Defining `missing_seg` clears the unresolved indicator.
    storage
        .variables()
        .create(cyberapi_store::NewVariable {
            collection: collection.id,
            category: cyberapi_core::model::VariableCategory::Custom,
            name: "missing_seg".into(),
            value: "v1".into(),
            enabled: true,
            environment: None,
        })
        .await
        .expect("var");
    workspace.update(cx, |ws, cx| {
        ws.refresh_variables(cyberapi_core::model::VariableCategory::Custom, cx);
    });
    cx.run_until_parked();
    assert!(editor.read_with(cx, |ed, cx| ed.unresolved_variables(cx).is_empty()));
}

#[gpui_kit::test]
async fn get_body_tabs_color_fallback_and_curl_paste(cx: &mut TestAppContext) {
    let blank_get = HttpRequest {
        method: HttpMethod::Get,
        uri: "https://api.test/items".into(),
        ..Default::default()
    };
    let (workspace, api, editor, window) = setup_editor(false, blank_get, cx);

    // Non-GraphQL GET keeps Query first, includes Body second, defaults to Query,
    // and keeps the blue method badge color (`theme.info`).
    let tabs = editor.read_with(cx, |ed, cx| ed.visible_tabs(cx));
    assert_eq!(tabs[0], RequestTab::Query);
    assert_eq!(tabs[1], RequestTab::Body);
    assert_eq!(workspace.read_with(cx, |ws, cx| ws.tab(&api, cx)), RequestTab::Query);
    cx.update(|cx| {
        assert_eq!(
            crate::views::workspace::method_color(HttpMethod::Get, cx),
            cx.theme().info
        );
    });

    // In `query_in_url` mode, blank GET falls back from hidden Query to Headers,
    // whereas GET with a non-blank body falls back to Body.
    cx.update(|cx| {
        AppStore::global(cx).state().clone().update(cx, |app, cx| {
            app.set_text(
                TextPrefs {
                    query_in_url: true,
                    ..AppPrefs::default().text
                },
                cx,
            );
        });
    });
    assert_eq!(
        editor.read_with(cx, |ed, cx| ed.effective_tab(RequestTab::Query, cx)),
        RequestTab::Headers
    );

    // Pasting a `curl -X GET ... -d ...` command into the URI bar keeps GET,
    // sets the JSON body, and switches the active tab to Body.
    cx.update_window(window, |_, window, cx| {
        let filled = editor.update(cx, |ed, cx| {
            ed.fill_from_curl(
                "curl -X GET https://a.test/search -H 'Content-Type: application/json' -d '{\"q\":\"es\"}'",
                window,
                cx,
            )
        });
        assert!(filled);
    })
    .expect("fill curl");
    cx.run_until_parked();

    let updated = api.read_with(cx, |api, _| api.request().clone());
    assert_eq!(updated.method, HttpMethod::Get);
    assert_eq!(updated.content_type, ContentType::Json);
    assert_eq!(updated.body, r#"{"q":"es"}"#);
    assert_eq!(workspace.read_with(cx, |ws, cx| ws.tab(&api, cx)), RequestTab::Body);
    assert_eq!(
        editor.read_with(cx, |ed, cx| ed.effective_tab(RequestTab::Query, cx)),
        RequestTab::Body
    );
}

#[gpui_kit::test]
async fn json_body_toolbar_controls_share_exact_compact_height_across_ui_sizes(cx: &mut TestAppContext) {
    use gpui_kit::component::Theme;
    use gpui_kit::test::TestWindowExt as _;

    let req = HttpRequest {
        method: HttpMethod::Post,
        uri: "https://api.test/orders".into(),
        content_type: ContentType::Json,
        body: r#"{"ok":true}"#.into(),
        request_schema: Some(r#"{"type":"object","properties":{"ok":{"type":"boolean"}}}"#.into()),
        ..Default::default()
    };
    let (workspace, api, _editor, _window) = setup_editor(false, req, cx);
    workspace.update(cx, |ws, cx| ws.set_tab(&api, RequestTab::Body, cx));
    cx.run_until_parked();

    let mut built_editor = None;
    let render_window: AnyWindowHandle = cx
        .open_window(size(px(900.), px(600.)), |window, cx| {
            let ed = cx.new(|cx| RequestEditor::new(workspace.clone(), api.clone(), window, cx));
            built_editor = Some(ed.clone());
            Root::new(ed, window, cx)
        })
        .into();
    let _editor = built_editor.expect("editor");
    cx.run_until_parked();

    for ui_px in [14.0_f32, 18.0] {
        cx.update_window(render_window, |_, window, cx| {
            Theme::global_mut(cx).font_size = px(ui_px);
            window.set_rem_size(px(ui_px));
            window.render_frame(cx);

            let expected = f32::from(crate::views::design::COMPACT_CONTROL_HEIGHT.to_pixels(px(ui_px)));
            let body_type_h = f32::from(window.find("body-type").bounds().size.height);
            let body_format_h = f32::from(window.find("body-format").bounds().size.height);
            let body_sample_h = f32::from(window.find("body-sample").bounds().size.height);
            let json_text_h = f32::from(window.find(("request-json-view", 0usize)).bounds().size.height);
            let json_tree_h = f32::from(window.find(("request-json-view", 1usize)).bounds().size.height);

            for (name, h) in [
                ("body-type", body_type_h),
                ("body-format", body_format_h),
                ("body-sample", body_sample_h),
                ("request-json-view-text", json_text_h),
                ("request-json-view-tree", json_tree_h),
            ] {
                assert!(
                    (h - expected).abs() <= 0.5,
                    "ui={ui_px}: {name} height={h}, expected {expected}"
                );
                assert!(
                    (h - json_text_h).abs() <= 0.5,
                    "ui={ui_px}: {name} ({h}) must match request-json-view ({json_text_h})"
                );
            }
        })
        .expect("verify json body toolbar control heights");
    }
}
