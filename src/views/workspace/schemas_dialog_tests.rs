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

fn setup_schemas_workspace(
    role: CollectionRole,
    with_schemas: bool,
    cx: &mut TestAppContext,
) -> Entity<WorkspaceState> {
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
    if with_schemas {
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
    }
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
    workspace
}

fn setup_schemas_dialog(
    role: CollectionRole,
    start_new: bool,
    cx: &mut TestAppContext,
) -> (Entity<WorkspaceState>, Entity<SchemasDialogView>, AnyWindowHandle) {
    let workspace = setup_schemas_workspace(role, true, cx);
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

struct RestoreLocale(String);

impl Drop for RestoreLocale {
    fn drop(&mut self) {
        rust_i18n::set_locale(&self.0);
    }
}

struct BlankHost;

impl gpui_kit::Render for BlankHost {
    fn render(&mut self, _: &mut gpui_kit::Window, _: &mut gpui_kit::Context<Self>) -> impl gpui_kit::IntoElement {
        gpui_kit::div().size_full()
    }
}

fn open_18px_english_schemas_dialog(with_schemas: bool, cx: &mut TestAppContext) -> (RestoreLocale, AnyWindowHandle) {
    use gpui_kit::AppContext as _;
    use gpui_kit::component::Theme;

    let locale_guard = RestoreLocale(rust_i18n::locale().to_string());
    rust_i18n::set_locale("en");

    let workspace = setup_schemas_workspace(CollectionRole::Editor, with_schemas, cx);
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        Theme::update(cx, |theme| theme.font_size = px(18.));
    });

    let window: AnyWindowHandle = cx
        .open_window(size(px(900.), px(600.)), |window, cx| {
            window.set_rem_size(px(18.));
            Root::new(cx.new(|_| BlankHost), window, cx)
        })
        .into();
    cx.update_window(window, |_, window, cx| {
        open_schemas_dialog(workspace.clone(), window, cx);
    })
    .expect("open schemas dialog");
    cx.run_until_parked();
    (locale_guard, window)
}

#[gpui_kit::test]
async fn schemas_dialog_18px_english_narrow_keeps_description_label_single_line(cx: &mut TestAppContext) {
    use gpui_kit::component::ActiveTheme as _;
    use gpui_kit::rems;

    let (_locale_guard, window) = open_18px_english_schemas_dialog(true, cx);

    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);

        let rem = cx.theme().font_size;
        let surface = window.find("surface").bounds();
        assert!(surface.size.width > px(0.), "surface missing: {surface:?}");
        assert!(surface.right() <= px(900.), "surface clipped right: {surface:?}");
        assert!(surface.bottom() <= px(600.), "surface clipped bottom: {surface:?}");

        let name_label = window.find("schemas-name-label");
        let desc_label = window.find("schemas-description-label");
        let sidebar = window.find("schemas-sidebar");
        assert!(name_label.visible());
        assert!(desc_label.visible());
        assert!(sidebar.visible());

        let name_bounds = name_label.bounds();
        let desc_bounds = desc_label.bounds();
        let sidebar_bounds = sidebar.bounds();
        assert!(
            name_bounds.size.height <= rem * 1.6,
            "Name label wrapped at 18px: {name_bounds:?}"
        );
        assert!(
            desc_bounds.size.height <= rem * 1.6,
            "Description label wrapped at 18px: {desc_bounds:?}"
        );
        assert!(
            (sidebar_bounds.size.width - rems(14.0).to_pixels(rem)).abs() <= px(1.),
            "expected sidebar width 252px at 18px, got {sidebar_bounds:?}"
        );
    })
    .expect("verify schemas dialog geometry at 18px 900x600");
}

#[gpui_kit::test]
async fn schemas_dialog_18px_english_narrow_empty_detail_wraps_inside_surface(cx: &mut TestAppContext) {
    use gpui_kit::component::ActiveTheme as _;

    let (_locale_guard, window) = open_18px_english_schemas_dialog(false, cx);

    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.render_frame(cx);

        let rem = cx.theme().font_size;
        let surface = window.find("surface").bounds();
        let sidebar = window.find("schemas-sidebar").bounds();
        let empty_detail = window.find("schemas-empty-detail");
        assert!(empty_detail.visible());
        let empty_bounds = empty_detail.bounds();
        assert!(
            empty_bounds.left() >= sidebar.right(),
            "empty detail overlapped sidebar: empty={empty_bounds:?} sidebar={sidebar:?}"
        );
        assert!(
            empty_bounds.right() <= surface.right() - px(8.),
            "empty detail clipped right edge of surface: empty={empty_bounds:?} surface={surface:?}"
        );
        assert!(
            empty_bounds.bottom() <= surface.bottom(),
            "empty detail clipped bottom edge of surface: empty={empty_bounds:?} surface={surface:?}"
        );
        assert!(
            empty_bounds.size.height > rem,
            "expected wrapped multi-line empty detail height > 1rem at 18px narrow, got {empty_bounds:?}"
        );
    })
    .expect("verify empty schemas detail wraps inside dialog surface");
}
