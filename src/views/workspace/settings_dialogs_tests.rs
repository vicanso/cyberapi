use super::*;
use crate::Extras;
use crate::states::{AppStore, ServerCopy};
use cyberapi_core::CollectionId;
use cyberapi_core::access::CollectionRole;
use cyberapi_core::model::Collection;
use cyberapi_core::prefs::AppPrefs;
use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
use cyberapi_store::{CollectionEdit, CollectionStore, MemoryStore, NewCollection, StoreFuture};
use gpui_kit::component::{Root, Theme, ThemeMode};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, TestAppContext, size};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

struct CountingEngine(Arc<AtomicUsize>);

impl HttpEngine for CountingEngine {
    fn send(&self, _: PreparedRequest) -> SendFuture {
        self.0.fetch_add(1, Ordering::Relaxed);
        Box::pin(async {
            Ok(cyberapi_core::response::Exchange {
                status: 200,
                body: br#"{"openapi":"3.0.3","paths":{"/v1/items":{"get":{"summary":"List items"}}}}"#.to_vec(),
                ..Default::default()
            })
        })
    }
}

struct Showing(Entity<FolderSettingsView>);

impl Render for Showing {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.0.clone())
    }
}

/// B10: FolderSettingsView saves the source URL + periodic auto-sync +
/// interval, does not carry over auto-sync to a newly typed URL without
/// opt-in, and prunes the old source when cleared.
#[gpui_kit::test]
async fn folder_settings_periodic_sync_requires_per_url_opt_in_and_prunes_on_clear(cx: &mut TestAppContext) {
    let store = MemoryStore::new();
    let storage = store.storage();
    let collection = pollster::block_on(storage.collections().create(NewCollection {
        name: "p".into(),
        ..Default::default()
    }))
    .expect("create");
    let folder = pollster::block_on(
        storage
            .tree()
            .create_folder(collection.id.clone(), None, "orders".into()),
    )
    .expect("folder")
    .item
    .id;

    let sent = Arc::new(AtomicUsize::new(0));
    let engine = Arc::new(CountingEngine(sent.clone()));
    cx.update(|cx| {
        gpui_kit::init(cx);
        AppStore::init(storage, engine, AppPrefs::default(), Extras::default(), cx);
    });
    let workspace = cx.new(|cx| {
        let sender = AppStore::global(cx).sender(cx);
        WorkspaceState::new(sender, collection, cx)
    });
    cx.run_until_parked();

    let mut view = None;
    let folder_id = folder.clone();
    let window: AnyWindowHandle = cx
        .open_window(size(px(800.), px(600.)), |window, cx| {
            let (_, _, built) = new_folder_settings_view(&workspace, folder_id, window, cx).expect("view");
            view = Some(built.clone());
            let showing = cx.new(|_| Showing(built));
            Root::new(showing, window, cx)
        })
        .into();
    let view = view.expect("built");
    cx.run_until_parked();

    // 1. Set URL + enable auto-sync with 5m interval and save.
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| {
            view.source.update(cx, |s, cx| {
                s.set_value("https://orders.test/openapi.json", window, cx);
            });
            view.want_auto_sync = Some(true);
            view.want_sync_interval = Some(5);
            assert!(view.save(cx));
        });
    })
    .expect("window");
    cx.run_until_parked();
    assert_eq!(sent.load(Ordering::Relaxed), 1, "initial auto-sync fetched and merged");
    workspace.read_with(cx, |ws, _| {
        assert_eq!(ws.folder_source(&folder), Some("https://orders.test/openapi.json"));
        assert!(ws.auto_syncs_source("https://orders.test/openapi.json"));
        assert_eq!(ws.source_sync_interval("https://orders.test/openapi.json"), 5);
        assert_eq!(ws.tree_data().apis.len(), 1);
    });

    // 2. Typing a different URL without checking auto-sync does NOT carry over auto-sync!
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| {
            view.source.update(cx, |s, cx| {
                s.set_value("http://10.0.0.8/openapi.json", window, cx);
            });
            assert_eq!(
                view.effective_sync("http://10.0.0.8/openapi.json", cx),
                (false, DEFAULT_SOURCE_SYNC_MINUTES)
            );
            assert!(view.save(cx));
        });
    })
    .expect("window");
    cx.run_until_parked();
    assert_eq!(sent.load(Ordering::Relaxed), 1, "untrusted new URL was not fetched");
    workspace.read_with(cx, |ws, _| {
        assert_eq!(ws.folder_source(&folder), Some("http://10.0.0.8/openapi.json"));
        assert!(!ws.auto_syncs_source("http://10.0.0.8/openapi.json"));
    });

    // 3. Opt in to the second URL, then clear the source URL and save -> prunes opt-in.
    workspace.update(cx, |ws, cx| {
        ws.set_auto_sync_source("http://10.0.0.8/openapi.json".into(), true, 15, cx);
    });
    cx.run_until_parked();
    assert_eq!(sent.load(Ordering::Relaxed), 2);
    cx.update_window(window, |_, window, cx| {
        view.update(cx, |view, cx| {
            view.source.update(cx, |s, cx| {
                s.set_value("", window, cx);
            });
            assert!(view.save(cx));
        });
    })
    .expect("window");
    cx.run_until_parked();
    workspace.read_with(cx, |ws, _| {
        assert_eq!(ws.folder_source(&folder), None);
        assert!(!ws.auto_syncs_source("http://10.0.0.8/openapi.json"));
    });
}

#[gpui_kit::test]
async fn folder_and_project_scripts_save_without_clobbering_other_settings(cx: &mut TestAppContext) {
    let store = MemoryStore::new();
    let storage = store.storage();
    let collection = pollster::block_on(storage.collections().create(NewCollection {
        name: "p".into(),
        ..Default::default()
    }))
    .expect("create");
    let folder = pollster::block_on(
        storage
            .tree()
            .create_folder(collection.id.clone(), None, "orders".into()),
    )
    .expect("folder")
    .item
    .id;
    pollster::block_on(storage.tree().set_folder_settings(
        collection.id.clone(),
        folder.clone(),
        FolderSettings {
            description: "keep-folder-desc".into(),
            ..Default::default()
        },
    ))
    .expect("folder settings");
    pollster::block_on(storage.tree().set_project_settings(
        collection.id.clone(),
        ProjectSettings {
            public_docs: true,
            ..Default::default()
        },
    ))
    .expect("project settings");

    let engine = Arc::new(CountingEngine(Arc::new(AtomicUsize::new(0))));
    cx.update(|cx| {
        gpui_kit::init(cx);
        AppStore::init(storage, engine, AppPrefs::default(), Extras::default(), cx);
    });
    let workspace = cx.new(|cx| {
        let sender = AppStore::global(cx).sender(cx);
        WorkspaceState::new(sender, collection, cx)
    });
    cx.run_until_parked();

    let mut folder_view = None;
    let folder_id = folder.clone();
    let window: AnyWindowHandle = cx
        .open_window(size(px(800.), px(600.)), |window, cx| {
            let (_, _, built) = new_folder_settings_view(&workspace, folder_id, window, cx).expect("view");
            folder_view = Some(built.clone());
            let showing = cx.new(|_| Showing(built));
            Root::new(showing, window, cx)
        })
        .into();
    let folder_view = folder_view.expect("built");
    cx.run_until_parked();

    cx.update_window(window, |_, window, cx| {
        folder_view.update(cx, |view, cx| {
            view.shared_script.update(cx, |shared, cx| {
                shared.set_value("export function fHelper(x) { return x; }", window, cx);
            });
            view.scripts.update(cx, |scripts, cx| {
                scripts.set_values("pm.variables.set('f', '1');", "pm.test('ok', () => {});", window, cx);
            });
            assert!(view.save(cx));
        });
        let editors = project_settings_editors(&workspace, window, cx);
        editors.shared.update(cx, |shared, cx| {
            shared.set_value("export function pHelper() { return 'v1'; }", window, cx);
        });
        editors.scripts.update(cx, |scripts, cx| {
            scripts.set_values("pm.variables.set('p', '2');", "console.log('done');", window, cx);
        });
        save_project_settings_editors(&workspace, &editors, cx);
    })
    .expect("window");
    cx.run_until_parked();

    workspace.read_with(cx, |ws, _| {
        let saved_folder = ws.folder(&folder).expect("folder");
        assert_eq!(saved_folder.settings.description, "keep-folder-desc");
        assert_eq!(saved_folder.settings.pre_request_script, "pm.variables.set('f', '1');");
        assert_eq!(saved_folder.settings.post_response_script, "pm.test('ok', () => {});");
        assert_eq!(
            saved_folder.settings.shared_script,
            "export function fHelper(x) { return x; }"
        );

        let saved_project = ws.project_settings();
        assert!(saved_project.public_docs);
        assert_eq!(saved_project.pre_request_script, "pm.variables.set('p', '2');");
        assert_eq!(saved_project.post_response_script, "console.log('done');");
        assert_eq!(
            saved_project.shared_script,
            "export function pHelper() { return 'v1'; }"
        );
    });
}

struct BlankRoot;

impl Render for BlankRoot {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full()
    }
}

fn open_blank_window(cx: &mut TestAppContext) -> AnyWindowHandle {
    cx.open_window(size(px(900.), px(700.)), |window, cx| {
        Root::new(cx.new(|_| BlankRoot), window, cx)
    })
    .into()
}

fn auth_dialog_has_toggle(ws: &Entity<WorkspaceState>, cx: &mut TestAppContext) -> bool {
    let win = open_blank_window(cx);
    cx.update_window(win, |_, window, cx| {
        open_project_auth(ws, window, cx);
        window.render_frame(cx);
        window.try_find("project-restrict-delete-section").is_some()
    })
    .expect("window")
}

struct EditorCollections(MemoryStore);

impl CollectionStore for EditorCollections {
    fn list(&self) -> StoreFuture<Vec<Collection>> {
        let call = self.0.list();
        Box::pin(async move {
            let mut found = call.await?;
            found.iter_mut().for_each(|c| c.role = CollectionRole::Editor);
            Ok(found)
        })
    }

    fn get(&self, id: CollectionId) -> StoreFuture<Collection> {
        let call = self.0.get(id);
        Box::pin(async move {
            let mut col = call.await?;
            col.role = CollectionRole::Editor;
            Ok(col)
        })
    }

    fn create(&self, input: NewCollection) -> StoreFuture<Collection> {
        self.0.create(input)
    }

    fn update(&self, id: CollectionId, edit: CollectionEdit) -> StoreFuture<Collection> {
        self.0.update(id, edit)
    }

    fn delete(&self, id: CollectionId) -> StoreFuture<()> {
        CollectionStore::delete(&self.0, id)
    }

    fn api_counts(&self) -> StoreFuture<BTreeMap<CollectionId, usize>> {
        self.0.api_counts()
    }
}

#[gpui_kit::test]
async fn project_settings_restrict_delete_toggle_respects_role_and_local_scope(cx: &mut TestAppContext) {
    let store = MemoryStore::new();
    let storage = store.storage();
    let local_col = pollster::block_on(storage.collections().create(NewCollection {
        name: "Local".into(),
        ..Default::default()
    }))
    .expect("local");
    let server_col = pollster::block_on(storage.collections().create(NewCollection {
        name: "Server".into(),
        ..Default::default()
    }))
    .expect("server");
    pollster::block_on(storage.tree().set_project_settings(
        server_col.id.clone(),
        ProjectSettings {
            public_docs: true,
            ..Default::default()
        },
    ))
    .expect("settings");
    let server_col = pollster::block_on(storage.collections().get(server_col.id)).expect("get");
    cx.update(|cx| {
        gpui_kit::init(cx);
        let engine = Arc::new(CountingEngine(Arc::new(AtomicUsize::new(0))));
        AppStore::init(storage.clone(), engine, AppPrefs::default(), Extras::default(), cx);
    });

    let local_ws = cx.new(|cx| WorkspaceState::new(AppStore::global(cx).sender(cx), local_col, cx));
    let mgr_ws = cx.new(|cx| {
        let copy = ServerCopy::page(&server_col, "mgr".into());
        WorkspaceState::server_copy(
            AppStore::global(cx).sender(cx),
            server_col.clone(),
            storage.clone(),
            copy,
            cx,
        )
    });
    cx.run_until_parked();
    assert!(!auth_dialog_has_toggle(&local_ws, cx));

    for dark in [false, true] {
        cx.update(|cx| Theme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx));
        assert!(auth_dialog_has_toggle(&mgr_ws, cx), "dark={dark}");
    }
    let window = open_blank_window(cx);
    cx.update_window(window, |_, window, cx| {
        let editors = project_settings_editors(&mgr_ws, window, cx);
        assert!(editors.server_project && editors.can_manage);
        editors.restrict_delete.update(cx, |toggle, _| toggle.checked = true);
        editors.require_review.update(cx, |toggle, _| toggle.checked = true);
        save_project_settings_editors(&mgr_ws, &editors, cx);
    })
    .expect("save manager");
    cx.run_until_parked();
    mgr_ws.read_with(cx, |ws, _| {
        assert!(
            ws.project_settings().restrict_delete_to_managers
                && ws.project_settings().require_review_for_editors
                && ws.project_settings().public_docs
        );
    });
    mgr_ws.update(cx, |ws, cx| ws.sync(false, cx));
    cx.run_until_parked();

    let editor_storage = cyberapi_store::Storage::new(
        Arc::new(EditorCollections(store.clone())),
        Arc::new(store.clone()),
        Arc::new(store.clone()),
        Arc::new(store.clone()),
        Arc::new(store.clone()),
        Arc::new(store.clone()),
        Arc::new(store),
    );
    let editor_col = pollster::block_on(editor_storage.collections().get(server_col.id)).expect("get synced");
    let edt_ws = cx.new(|cx| {
        let copy = ServerCopy::page(&editor_col, "edt".into());
        WorkspaceState::server_copy(AppStore::global(cx).sender(cx), editor_col, editor_storage, copy, cx)
    });
    cx.run_until_parked();
    assert!(auth_dialog_has_toggle(&edt_ws, cx));
    cx.update_window(window, |_, window, cx| {
        let editors = project_settings_editors(&edt_ws, window, cx);
        assert!(
            editors.server_project
                && !editors.can_manage
                && editors.restrict_delete.read(cx).checked
                && editors.require_review.read(cx).checked
        );
        editors.restrict_delete.update(cx, |toggle, _| toggle.checked = false);
        editors.require_review.update(cx, |toggle, _| toggle.checked = false);
        assert!(save_project_settings_editors(&edt_ws, &editors, cx));
    })
    .expect("save editor");
    cx.run_until_parked();
    edt_ws.read_with(cx, |ws, _| {
        assert!(ws.project_settings().restrict_delete_to_managers && ws.project_settings().require_review_for_editors);
    });
}

#[gpui_kit::test]
async fn project_settings_dialog_saves_host_mappings_and_preserves_other_fields(cx: &mut TestAppContext) {
    use cyberapi_core::host_map::HostMapping;

    let store = MemoryStore::new();
    let storage = store.storage();
    let col = pollster::block_on(storage.collections().create(NewCollection {
        name: "host-map-proj".into(),
        ..Default::default()
    }))
    .expect("create col");
    pollster::block_on(storage.tree().set_project_settings(
        col.id.clone(),
        ProjectSettings {
            public_docs: true,
            host_mappings: vec![HostMapping {
                enabled: true,
                host: "api.example.com".into(),
                port: Some(8443),
                address: "127.0.0.1".into(),
                description: "local".into(),
            }],
            ..Default::default()
        },
    ))
    .expect("set settings");
    let col = pollster::block_on(storage.collections().get(col.id)).expect("get col");

    cx.update(|cx| {
        gpui_kit::init(cx);
        let engine = Arc::new(CountingEngine(Arc::new(AtomicUsize::new(0))));
        AppStore::init(storage.clone(), engine, AppPrefs::default(), Extras::default(), cx);
    });
    let ws = cx.new(|cx| WorkspaceState::new(AppStore::global(cx).sender(cx), col, cx));
    cx.run_until_parked();

    let window = open_blank_window(cx);
    cx.update_window(window, |_, window, cx| {
        let editors = project_settings_editors(&ws, window, cx);
        let collected = editors.host_mappings.read(cx).validate_and_collect(cx).expect("valid");
        assert_eq!(collected.len(), 1);
        assert_eq!(collected[0].host, "api.example.com");

        // Adding a blank-host/malformed row prevents saving and reveals errors.
        editors.host_mappings.update(cx, |hm, cx| hm.add_empty(window, cx));
        assert!(editors.host_mappings.read(cx).validate_and_collect(cx).is_ok());

        // Making the new row malformed blocks saving (`returns false`) without clobbering settings.
        let bad_host = editors.host_mappings.read(cx).row_inputs(1).0.clone();
        bad_host.update(cx, |input, cx| input.set_value("invalid host", window, cx));
        assert!(!save_project_settings_editors(&ws, &editors, cx));

        // Clearing the invalid row lets saving succeed and preserves `public_docs`.
        bad_host.update(cx, |input, cx| input.set_value("", window, cx));
        assert!(save_project_settings_editors(&ws, &editors, cx));
    })
    .expect("check project host mappings");
    cx.run_until_parked();
    ws.read_with(cx, |ws, _| {
        assert!(ws.project_settings().public_docs);
        assert_eq!(ws.project_settings().host_mappings.len(), 1);
    });
}

#[gpui_kit::test]
async fn settings_dialogs_footer_uses_compact_close_for_viewer_and_pair_for_editor(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let window = open_blank_window(cx);
    cx.update_window(window, |_, window, cx| {
        window.open_dialog(cx, |dialog, _, cx| {
            crate::views::design::standard_dialog(dialog, cx)
                .title("Viewer Settings")
                .w(px(560.))
                .child(div().child("Read-only"))
                .footer(footer("viewer-save", false, |_, _, _| true))
        });
        window.render_frame(cx);
        window.render_frame(cx);
        let footer_close = window
            .within("gpui_component::dialog::footer::DialogFooter")
            .find("close");
        let rem = cx.theme().font_size;
        assert!(footer_close.bounds().size.width < px(160.));
        assert_eq!(
            footer_close.bounds().size.height,
            crate::views::design::FORM_CONTROL_HEIGHT.to_pixels(rem)
        );
        assert!(window.try_find("viewer-save").is_none());
        window.close_dialog(cx);
    })
    .expect("viewer footer");

    cx.update_window(window, |_, window, cx| {
        window.open_dialog(cx, |dialog, _, cx| {
            crate::views::design::standard_dialog(dialog, cx)
                .title("Editor Settings")
                .w(px(560.))
                .child(div().child("Editable"))
                .footer(footer("editor-save", true, |_, _, _| true))
        });
        window.render_frame(cx);
        window.render_frame(cx);
        assert!(window.try_find("editor-save").is_some());
        let footer_close = window
            .within("gpui_component::dialog::footer::DialogFooter")
            .find("close");
        assert!(footer_close.bounds().size.width > px(160.));
    })
    .expect("editor footer");
}
