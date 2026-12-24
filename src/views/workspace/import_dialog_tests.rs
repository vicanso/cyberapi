use super::*;
use gpui_kit::component::Root;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, ClipboardItem, Focusable as _, TestAppContext, size};
use std::sync::Arc;

/// Answers `/spec` with a collection, anything else with a 404.
struct Specs;

impl cyberapi_http::HttpEngine for Specs {
    fn send(&self, request: cyberapi_http::PreparedRequest) -> cyberapi_http::SendFuture {
        let found = request.url.ends_with("/spec");
        Box::pin(async move {
            Ok(cyberapi_core::response::Exchange {
                status: if found { 200 } else { 404 },
                body: if found {
                    big_collection(2).into_bytes()
                } else {
                    Vec::new()
                },
                ..Default::default()
            })
        })
    }
}

/// An import view in a window, the app's state behind it; and how to
/// paste into its editor.
fn opened(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<ImportView>) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        crate::states::AppStore::init(
            cyberapi_store::MemoryStore::new().storage(),
            Arc::new(Specs),
            Default::default(),
            crate::Extras::default(),
            cx,
        );
    });
    let mut view = None;
    let window: AnyWindowHandle = cx
        .open_window(size(px(720.), px(480.)), |window, cx| {
            let import = cx.new(|cx| ImportView::new(None, None, window, cx));
            view = Some(import.clone());
            Root::new(import, window, cx)
        })
        .into();
    (window, view.expect("built"))
}

fn paste_into(window: AnyWindowHandle, view: &Entity<ImportView>, text: &str, cx: &mut TestAppContext) {
    cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
    cx.update_window(window, |_, window, cx| {
        view.read(cx).editor.read(cx).focus_handle(cx).focus(window, cx);
        window.render_frame(cx);
        window.press("secondary-v", cx);
    })
    .expect("the window is open");
    cx.run_until_parked();
}

/// B3: going into a project, the dialog counts the APIs it has already
/// — the same method to the same path — and updates them unless the
/// reader picks adding only the new ones.
#[gpui_kit::test]
async fn the_apis_a_project_has_are_counted(cx: &mut TestAppContext) {
    let (window, _) = opened(cx);
    let tree = TreeData {
        apis: vec![cyberapi_core::model::ApiSetting {
            id: "a-0".into(),
            name: "api 0".into(),
            request: cyberapi_core::model::HttpRequest {
                uri: "{{HOST}}/0/".into(),
                ..Default::default()
            },
            ..Default::default()
        }],
        ..Default::default()
    };
    let into = Arc::new(MergeInto {
        tree,
        parent: None,
        environment: Vec::new(),
    });
    let mut view = None;
    cx.update_window(window, |_, window, cx| {
        view = Some(cx.new(|cx| ImportView::new(Some(into), None, window, cx)));
    })
    .expect("the window is open");
    let view = view.expect("made");
    // The collection's `api 0` goes to `https://a.test/0/x…`: another path.
    let text = big_collection(1).replace("https://a.test/0/", "https://a.test/0");
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| view.fill(text, window, cx))
    })
    .expect("the window is open");
    cx.run_until_parked();
    let (known, update) = cx.read(|cx| (view.read(cx).known, view.read(cx).update));
    assert_eq!((known, update), (0, true), "another path; updating stays the default");
    let text = big_collection(1).replace(&"x".repeat(80), "");
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| view.fill(text, window, cx))
    })
    .expect("the window is open");
    cx.run_until_parked();
    let (known, update) = cx.read(|cx| (view.read(cx).known, view.read(cx).update));
    assert_eq!(
        (known, update),
        (1, true),
        "the same path; updated unless add-only is picked"
    );

    // #84: when the project's variable resolves to a different host than
    // the imported `.http` file's `@host`, it is not counted as known.
    let tree_with_host = TreeData {
        apis: vec![cyberapi_core::model::ApiSetting {
            id: "a-echo".into(),
            name: "echo".into(),
            request: cyberapi_core::model::HttpRequest {
                uri: "{{SwagTest}}/echo".into(),
                ..Default::default()
            },
            ..Default::default()
        }],
        ..Default::default()
    };
    let into_with_env = Arc::new(MergeInto {
        tree: tree_with_host,
        parent: None,
        environment: vec![("SwagTest".into(), "http://127.0.0.1:8765".into())],
    });
    let mut view2 = None;
    cx.update_window(window, |_, window, cx| {
        view2 = Some(cx.new(|cx| ImportView::new(Some(into_with_env), None, window, cx)));
    })
    .expect("the window is open");
    let view2 = view2.expect("made");
    let same_host_http = "@host = http://127.0.0.1:8765\n\n### Echo\nGET {{host}}/echo\n";
    cx.update_window(window, |_, window, cx| {
        view2.update(cx, |view, cx| view.fill(same_host_http.into(), window, cx))
    })
    .expect("the window is open");
    cx.run_until_parked();
    let (known, uris) = cx.read(|cx| (view2.read(cx).known, view2.read(cx).matched_uris.clone()));
    assert_eq!(known, 1);
    assert_eq!(
        uris,
        ["GET {{SwagTest}}/echo (http://127.0.0.1:8765/echo) → {{host}}/echo (http://127.0.0.1:8765/echo)"]
    );

    let other_host_http = "@host = http://other.example:9999\n\n### Echo\nGET {{host}}/echo\n";
    cx.update_window(window, |_, window, cx| {
        view2.update(cx, |view, cx| view.fill(other_host_http.into(), window, cx))
    })
    .expect("the window is open");
    cx.run_until_parked();
    let (known, uris) = cx.read(|cx| (view2.read(cx).known, view2.read(cx).matched_uris.clone()));
    assert_eq!(known, 0, "different resolved host is not matched");
    assert!(uris.is_empty());
}

/// B3: an address says what Fetch does, and Fetch puts what it holds in
/// its place; one that gives nothing says why.
#[gpui_kit::test]
async fn an_address_is_fetched(cx: &mut TestAppContext) {
    let (window, view) = opened(cx);
    paste_into(window, &view, "https://specs.test/spec", cx);
    cx.read(|cx| {
        let view = view.read(cx);
        assert_eq!(view.address.as_deref(), Some("https://specs.test/spec"));
        assert_eq!(view.found, Some(Ok(t!("import.fetch_hint").to_string())));
    });
    let fetch = |cx: &mut TestAppContext| {
        cx.update_window(window, |_, window, cx| {
            view.update(cx, |view, cx| view.fetch(window, cx))
        })
        .expect("the window is open");
        cx.run_until_parked();
    };
    fetch(cx);
    cx.read(|cx| {
        let view = view.read(cx);
        assert_eq!(view.text(cx).as_ref(), big_collection(2));
        assert!(view.address.is_none());
        assert!(
            matches!(&view.found, Some(Ok(found)) if found.contains("Postman")),
            "{:?}",
            view.found
        );
        // B7: kept as the project's source unless the reader says not.
        assert_eq!(view.source().as_deref(), Some("https://specs.test/spec"));
        assert_eq!(view.source_choice(), Some(t!("source.remember").to_string()));
    });
    view.update(cx, |view, _| view.remember = false);
    cx.read(|cx| assert_eq!(view.read(cx).source(), None));

    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| view.fill(String::new(), window, cx))
    })
    .expect("the window is open");
    cx.read(|cx| assert_eq!(view.read(cx).source_choice(), None, "a text not fetched has no source"));
    paste_into(window, &view, "https://specs.test/gone", cx);
    fetch(cx);
    cx.read(|cx| {
        let view = view.read(cx);
        assert_eq!(
            view.text(cx).as_ref(),
            "https://specs.test/gone",
            "what was there stays"
        );
        assert!(
            view.error.as_deref().is_some_and(|error| error.contains("404")),
            "{:?}",
            view.error
        );
    });
}

/// F10.1: a command or a JSON document fills the dialog; anything else
/// leaves it empty for the reader.
#[test]
fn only_what_imports_fills_the_dialog() {
    assert_eq!(importable("  curl https://a.test \n"), "curl https://a.test");
    assert_eq!(importable(r#"{"item":[]}"#), "{\n    \"item\": []\n}");
    assert_eq!(importable("hello"), "");
    assert_eq!(importable("{ not json }"), "");
    // YAML only when it is an API description (#59).
    let openapi = "openapi: 3.0.1\ninfo:\n  title: Pets\npaths: {}";
    assert_eq!(importable(&format!("\n{openapi}\n")), openapi);
    assert_eq!(importable("name: tree\nage: 3"), "");
    // B5: Bruno's files, its own text or OpenCollection's YAML.
    let bru = "meta {\n  name: a\n}\n\nget {\n  url: https://a.test\n}";
    assert_eq!(importable(&format!("{bru}\n")), bru);
    let collection = "opencollection: 1.0.0\ninfo:\n  name: Shop\nitems: []";
    assert_eq!(importable(collection), collection);
    let sdl = "type Query {\n  user(id: ID!): String\n}";
    assert_eq!(importable(sdl), sdl);
    assert_eq!(importable("query GetUser { user { id } }"), "");
    assert_eq!(importable(""), "");
    // A character of several bytes across the fourth: no panic.
    assert_eq!(importable("新建接口"), "");
    assert_eq!(importable("cu新"), "");
    // B3: an address, to fetch from.
    assert_eq!(
        importable(" https://a.test/openapi.yaml\n"),
        "https://a.test/openapi.yaml"
    );
    assert_eq!(importable("HTTP://a.test/x"), "HTTP://a.test/x");
    assert_eq!(importable("see https://a.test"), "");
    assert_eq!(importable("https://a.test/a b"), "");
    assert_eq!(importable("ftp://a.test/x"), "");
}

/// A document too big to show whole is kept as it came, not indented
/// to twice its size; one that is no JSON still fills nothing.
#[test]
fn a_big_document_stays_as_it_came() {
    let big = format!(r#"{{"item":[{}]}}"#, vec![r#"{"name":"a"}"#; HELD_ABOVE / 10].join(","));
    assert!(big.len() > HELD_ABOVE);
    assert_eq!(importable(&format!(" {big}\n")), big);
    let broken = format!("{}}}", &big[..big.len() - 2]);
    assert_eq!(importable(&broken), "");
}

/// The editor shows the start of a held text, cut on a character.
#[test]
fn a_held_text_shows_its_start() {
    let text = "新".repeat(HELD_SHOWN);
    let shown = shown_start(&text);
    assert!(shown.len() <= HELD_SHOWN && shown.len() > HELD_SHOWN - 3);
    assert!(text.starts_with(shown));
    assert_eq!(shown_start("short"), "short");
}

/// A Postman collection of `apis` requests, too big for the editor.
fn big_collection(apis: usize) -> String {
    let items: Vec<String> = (0..apis)
        .map(|n| {
            format!(
                r#"{{"name":"api {n}","request":{{"method":"GET","url":{{"raw":"https://a.test/{n}/{}"}}}}}}"#,
                "x".repeat(80)
            )
        })
        .collect();
    format!(
        r#"{{"info":{{"name":"big","schema":"https://schema.getpostman.com/json/collection/v2.1.0/collection.json"}},"item":[{}]}}"#,
        items.join(",")
    )
}

/// A big paste is held: the editor shows its start and what imports is
/// all of it. Anything pasted while a text is held takes its place, and
/// a small paste into the editor is still the editor's own.
#[gpui_kit::test]
async fn a_big_paste_is_held_beside_the_editor(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let mut view = None;
    let window: AnyWindowHandle = cx
        .open_window(size(px(720.), px(480.)), |window, cx| {
            let import = cx.new(|cx| ImportView::new(None, None, window, cx));
            view = Some(import.clone());
            Root::new(import, window, cx)
        })
        .into();
    let view = view.expect("built");
    let paste = |text: &str, cx: &mut TestAppContext| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.into()));
        cx.update_window(window, |_, window, cx| {
            view.read(cx).editor.read(cx).focus_handle(cx).focus(window, cx);
            window.render_frame(cx);
            window.press("secondary-v", cx);
        })
        .expect("the window is open");
        cx.run_until_parked();
    };
    let big = big_collection(3000);
    assert!(big.len() > HELD_ABOVE);
    paste(&big, cx);
    cx.read(|cx| {
        let view = view.read(cx);
        assert_eq!(view.text(cx).as_ref(), big, "the whole text imports");
        let shown = view.editor.read(cx).value();
        assert!(shown.len() <= HELD_SHOWN && big.starts_with(shown.as_ref()));
        assert!(matches!(view.found, Some(Ok(_))), "described: {:?}", view.found);
    });

    paste("curl https://a.test", cx);
    cx.read(|cx| {
        let view = view.read(cx);
        assert!(view.held.is_none());
        assert_eq!(view.text(cx).as_ref(), "curl https://a.test");
    });

    // The caret is at the start of the text it replaced.
    paste("curl https://b.test\n", cx);
    let text = cx.read(|cx| view.read(cx).text(cx));
    assert_eq!(text.as_ref(), "curl https://b.test\ncurl https://a.test");
}

/// B12: same-project directory imports keep IDs intact for exact alignment;
/// different-project imports and new-project imports regenerate IDs;
/// formats newer than `MODEL` are rejected with an upgrade message.
#[gpui_kit::test]
async fn b12_dir_preview_aligns_or_remaps_ids_and_rejects_newer_version(cx: &mut TestAppContext) {
    use cyberapi_core::dir_format;
    use cyberapi_core::model::{ApiSetting, HttpMethod, HttpRequest};
    use cyberapi_core::sync::ProjectConfig;
    use cyberapi_core::version::MODEL;

    cx.update(gpui_kit::init);
    let proj_id: cyberapi_core::CollectionId = "01PROJ00000000000000000001".into();
    let api_id: cyberapi_core::ItemId = "01API000000000000000000001".into();
    let cfg = ProjectConfig {
        name: "Orders".into(),
        apis: vec![ApiSetting {
            id: api_id.clone(),
            collection: proj_id.clone(),
            name: "List orders".into(),
            request: HttpRequest {
                method: HttpMethod::Get,
                uri: "https://api.test/orders".into(),
                ..Default::default()
            },
            ..Default::default()
        }],
        top_order: vec![api_id.clone()],
        ..Default::default()
    };
    let files = dir_format::export_dir(&proj_id, &cfg);
    let parsed = super::super::import_dir_preview::parse_dir_files(&files).expect("parsed");

    let target_same = super::super::import_dir_preview::DirImportTarget::Workspace {
        state: WeakEntity::new_invalid(),
        collection_id: proj_id.clone(),
        is_server_copy: false,
        local_item_count: 0,
    };
    let loaded_same = cx.update(|cx| {
        super::super::import_dir_preview::build_loaded_dir_import(
            "orders".into(),
            parsed.clone(),
            &target_same,
            cfg.clone(),
            cx,
        )
    });
    assert!(loaded_same.same_project);
    assert_eq!(loaded_same.effective.apis[0].id, api_id);

    let other_proj: cyberapi_core::CollectionId = "01PROJ00000000000000000099".into();
    let target_other = super::super::import_dir_preview::DirImportTarget::Workspace {
        state: WeakEntity::new_invalid(),
        collection_id: other_proj,
        is_server_copy: false,
        local_item_count: 0,
    };
    let loaded_other = cx.update(|cx| {
        super::super::import_dir_preview::build_loaded_dir_import(
            "orders".into(),
            parsed,
            &target_other,
            ProjectConfig::default(),
            cx,
        )
    });
    assert!(!loaded_other.same_project);
    assert_ne!(loaded_other.effective.apis[0].id, api_id);

    let future_files: Vec<(String, String)> = files
        .into_iter()
        .map(|(path, content)| {
            if path == dir_format::ROOT_FILE {
                (
                    path,
                    content.replacen(&format!("version: {MODEL}"), &format!("version: {}", MODEL + 1), 1),
                )
            } else {
                (path, content)
            }
        })
        .collect();
    let err = match super::super::import_dir_preview::parse_dir_files(&future_files) {
        Ok(_) => panic!("future format version should be rejected"),
        Err(message) => message,
    };
    assert!(err.contains(&(MODEL + 1).to_string()), "{err}");
}

#[test]
fn describe_identifies_paw_and_graphql_sdl_with_counts_and_lost_items() {
    let paw = r#"{
        "paw": {
            "name": "Demo",
            "requests": [
                {
                    "name": "Ping",
                    "method": "GET",
                    "url": { "type": "com.luckymarmot.CustomDynamicValue" }
                }
            ]
        }
    }"#;
    let (found, _, _, lost) = describe(paw, None);
    let summary = found.expect("found").expect("ok");
    assert!(summary.contains("Paw / RapidAPI"), "{summary}");
    assert_eq!(lost, 1);

    let sdl = "type Query { ping: String }\ntype Mutation { save: Boolean }\n";
    let (found_sdl, _, _, lost_sdl) = describe(sdl, None);
    let sdl_summary = found_sdl.expect("found sdl").expect("ok");
    assert!(sdl_summary.contains("GraphQL SDL"), "{sdl_summary}");
    assert_eq!(lost_sdl, 0);
}
