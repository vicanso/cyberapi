use super::*;
use crate::Extras;
use crate::states::{AppStore, WorkspaceState};
use cyberapi_core::access::CollectionRole;
use cyberapi_core::assertions::{Assertion, Op, Subject};
use cyberapi_core::model::{Collection, HttpMethod, HttpRequest, ProjectSettings};
use cyberapi_core::prefs::{AppPrefs, SendPrefs, Timeouts};
use cyberapi_core::template::{NoEnv, NoFiles, NoOp};
use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
use cyberapi_service::Sender;
use cyberapi_store::{MemoryStore, NewCollection};
use gpui_kit::component::Root;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, TestAppContext, px, size};
use std::sync::Arc;

struct NoEngine;

impl HttpEngine for NoEngine {
    fn send(&self, _: PreparedRequest) -> SendFuture {
        Box::pin(std::future::pending())
    }
}

fn setup_schemas_dialog(
    role: CollectionRole,
    start_new: bool,
    cx: &mut TestAppContext,
) -> (Entity<WorkspaceState>, Entity<SchemasDialogView>, AnyWindowHandle) {
    cx.update(gpui_kit::init);
    let storage = MemoryStore::new().storage();
    let engine: Arc<dyn HttpEngine> = Arc::new(NoEngine);
    cx.update(|cx| {
        AppStore::init(
            storage.clone(),
            engine.clone(),
            AppPrefs::default(),
            Extras::default(),
            cx,
        );
    });
    let mut settings = ProjectSettings::default();
    settings.schemas.insert(
        "User".into(),
        SharedSchema {
            description: "User account".into(),
            schema: r##"{"type":"object","required":["id","name"],"properties":{"id":{"type":"string","format":"uuid"},"name":{"type":"string"},"friend":{"$ref":"#/components/schemas/TreeNode"}}}"##.into(),
        },
    );
    settings.schemas.insert(
        "TreeNode".into(),
        SharedSchema {
            description: "Recursive tree".into(),
            schema: r##"{"type":"object","required":["title"],"properties":{"title":{"type":"string"},"children":{"type":"array","items":{"$ref":"#/components/schemas/TreeNode"}}}}"##.into(),
        },
    );
    let created = pollster::block_on(storage.collections().create(NewCollection {
        name: "Schemas UI".into(),
        ..Default::default()
    }))
    .expect("create collection");
    let collection = Collection { role, ..created };
    pollster::block_on(storage.tree().set_project_settings(collection.id.clone(), settings)).expect("set settings");
    let inserted = pollster::block_on(
        storage
            .tree()
            .create_api(collection.id.clone(), None, "Create User".into()),
    )
    .expect("create api");
    let api_id = inserted.item.id;
    pollster::block_on(storage.tree().save_request(
        collection.id.clone(),
        api_id.clone(),
        HttpRequest {
            method: HttpMethod::Post,
            uri: "https://api.test/users".into(),
            request_schema: Some(r##"{"$ref":"#/components/schemas/User"}"##.into()),
            assertions: vec![Assertion {
                enabled: true,
                subject: Subject::Schema,
                op: Op::Conforms,
                expected: r##"{"$ref":"#/components/schemas/User"}"##.into(),
                imported: false,
                ..Default::default()
            }],
            ..Default::default()
        },
    ))
    .expect("save request");

    let sender = Sender {
        storage,
        engine,
        files: Arc::new(NoFiles("no files in tests")),
        env: Arc::new(NoEnv("no environment in tests")),
        op: Arc::new(NoOp("no 1Password in tests")),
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

    let mut view_slot = None;
    let window: AnyWindowHandle = cx
        .open_window(size(px(960.), px(640.)), |window, cx| {
            let view = cx.new(|cx| SchemasDialogView::new(workspace.clone(), start_new, window, cx));
            view_slot = Some(view.clone());
            Root::new(view, window, cx)
        })
        .into();
    cx.run_until_parked();
    (workspace, view_slot.expect("dialog view"), window)
}

#[gpui_kit::test]
async fn editor_can_create_preview_rename_and_delete_shared_schemas(cx: &mut TestAppContext) {
    let (workspace, dialog, window) = setup_schemas_dialog(CollectionRole::Editor, false, cx);

    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        dialog.update(cx, |view, cx| {
            assert_eq!(view.selected.as_deref(), Some("TreeNode"));
            view.select_schema(Some("User".into()), window, cx);
            assert_eq!(view.usages_cache.len(), 2);
            view.preview_open = true;
            view.refresh_preview(cx);
            let sample = view
                .preview_text
                .as_ref()
                .and_then(|r| r.as_ref().ok())
                .expect("sample preview");
            assert!(sample.contains("id"), "{sample}");

            view.start_new(window, cx);
            view.name_input.update(cx, |i, cx| i.set_value("Order", window, cx));
            view.desc_input
                .update(cx, |i, cx| i.set_value("Order entity", window, cx));
            view.schema_editor.update(cx, |ed, cx| {
                ed.set_value(
                    r#"{"type":"object","properties":{"total":{"type":"number"}}}"#,
                    window,
                    cx,
                )
            });
            view.save(cx);
        });
    })
    .expect("create and preview");
    cx.run_until_parked();

    workspace.read_with(cx, |ws, _| {
        assert!(ws.shared_schemas().contains_key("Order"));
    });

    cx.update_window(window, |_, window, cx| {
        dialog.update(cx, |view, cx| {
            view.select_schema(Some("User".into()), window, cx);
            view.name_input.update(cx, |i, cx| i.set_value("Account", window, cx));
            view.rename_selected(cx);
        });
    })
    .expect("rename");
    cx.run_until_parked();

    workspace.read_with(cx, |ws, cx| {
        assert!(!ws.shared_schemas().contains_key("User"));
        assert!(ws.shared_schemas().contains_key("Account"));
        let api = ws.api().expect("api").read(cx);
        assert!(
            api.request()
                .request_schema
                .as_deref()
                .is_some_and(|s| s.contains("#/components/schemas/Account"))
        );
    });

    cx.update_window(window, |_, window, cx| {
        window.resize(size(px(900.), px(600.)));
        window.set_rem_size(px(18.));
        window.render_frame(cx);
        dialog.update(cx, |view, cx| {
            view.select_schema(Some("Order".into()), window, cx);
            view.preview_open = true;
            view.refresh_preview(cx);
            view.request_delete(cx);
        });
        window.render_frame(cx);
        dialog.update(cx, |view, cx| {
            assert!(view.confirm_delete);
            view.confirm_delete_now(window, cx);
        });
        window.render_frame(cx);
    })
    .expect("delete");
    cx.run_until_parked();

    workspace.read_with(cx, |ws, _| {
        assert!(!ws.shared_schemas().contains_key("Order"));
    });
}

#[gpui_kit::test]
async fn viewer_mode_renders_read_only_without_mutating_project_schemas(cx: &mut TestAppContext) {
    let (workspace, dialog, window) = setup_schemas_dialog(CollectionRole::Viewer, true, cx);

    cx.update_window(window, |_, window, cx| {
        window.resize(size(px(720.), px(540.)));
        window.set_rem_size(px(18.));
        dialog.update(cx, |view, cx| {
            assert!(!view.editable);
            assert!(!view.creating_new);
            view.preview_open = true;
            view.refresh_preview(cx);
            assert!(!view.confirm_delete);
            view.save(cx);
        });
        window.render_frame(cx);
    })
    .expect("viewer render");
    cx.run_until_parked();

    workspace.read_with(cx, |ws, _| {
        assert_eq!(ws.shared_schemas().len(), 2);
    });
}
