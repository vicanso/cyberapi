use super::*;
use crate::states::ServerCopy;
use cyberapi_core::access::CollectionRole;
use cyberapi_core::local_only::{LocalItems, Place};
use cyberapi_core::model::{ProjectSettings, VariableCategory};
use cyberapi_core::reviews::ReviewStatus;
use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
use cyberapi_store::{CollectionStore, MemoryStore, NewCollection, NewVariable, ReviewStore};
use gpui_kit::component::Root;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, ElementId, TestAppContext, size};
use std::sync::Arc;

struct NoEngine;

impl HttpEngine for NoEngine {
    fn send(&self, _: PreparedRequest) -> SendFuture {
        Box::pin(std::future::pending())
    }
}

struct EditorCollections(MemoryStore);

impl CollectionStore for EditorCollections {
    fn list(&self) -> cyberapi_store::StoreFuture<Vec<cyberapi_core::model::Collection>> {
        let call = self.0.storage().collections().list();
        Box::pin(async move {
            Ok(call
                .await?
                .into_iter()
                .map(|mut c| {
                    c.role = CollectionRole::Editor;
                    c
                })
                .collect())
        })
    }
    fn get(&self, id: cyberapi_core::CollectionId) -> cyberapi_store::StoreFuture<cyberapi_core::model::Collection> {
        let call = self.0.storage().collections().get(id);
        Box::pin(async move {
            let mut c = call.await?;
            c.role = CollectionRole::Editor;
            Ok(c)
        })
    }
    fn api_counts(
        &self,
    ) -> cyberapi_store::StoreFuture<std::collections::BTreeMap<cyberapi_core::CollectionId, usize>> {
        self.0.storage().collections().api_counts()
    }
    fn create(&self, input: NewCollection) -> cyberapi_store::StoreFuture<cyberapi_core::model::Collection> {
        self.0.storage().collections().create(input)
    }
    fn update(
        &self,
        id: cyberapi_core::CollectionId,
        edit: cyberapi_store::CollectionEdit,
    ) -> cyberapi_store::StoreFuture<cyberapi_core::model::Collection> {
        self.0.storage().collections().update(id, edit)
    }
    fn delete(&self, id: cyberapi_core::CollectionId) -> cyberapi_store::StoreFuture<()> {
        self.0.storage().collections().delete(id)
    }
}

struct TitleHost {
    title: Entity<super::super::project_title::ProjectTitle>,
}

impl Render for TitleHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(gpui_kit::component::TitleBar::new().w_full().child(self.title.clone()))
    }
}

fn setup_editor_server(store: &MemoryStore) -> (cyberapi_store::Storage, cyberapi_core::model::Collection) {
    let storage = store.storage();
    let col = pollster::block_on(storage.collections().create(NewCollection {
        name: "reviewed-svc".into(),
        ..Default::default()
    }))
    .expect("create");
    pollster::block_on(storage.tree().set_project_settings(
        col.id.clone(),
        ProjectSettings {
            require_review_for_editors: true,
            ..Default::default()
        },
    ))
    .expect("settings");
    let editor_storage = cyberapi_store::Storage::new(
        Arc::new(EditorCollections(store.clone())),
        Arc::new(store.clone()),
        Arc::new(store.clone()),
        Arc::new(store.clone()),
        Arc::new(store.clone()),
        Arc::new(store.clone()),
        Arc::new(store.clone()),
    );
    let editor_col = pollster::block_on(editor_storage.collections().get(col.id)).expect("get");
    (editor_storage, editor_col)
}

#[gpui_kit::test]
async fn submit_review_excludes_local_only_and_editor_sync_opens_submit_dialog(cx: &mut TestAppContext) {
    let store = MemoryStore::new();
    let (editor_server, col) = setup_editor_server(&store);
    let secret = pollster::block_on(store.storage().variables().create(NewVariable {
        collection: col.id.clone(),
        category: VariableCategory::Environment,
        name: "TOKEN".into(),
        value: String::new(),
        enabled: true,
        environment: None,
    }))
    .expect("secret");
    pollster::block_on(store.storage().tree().set_project_settings(
        col.id.clone(),
        ProjectSettings {
            require_review_for_editors: true,
            secret_variables: vec![secret.id.clone()],
            ..Default::default()
        },
    ))
    .expect("settings");
    let col = pollster::block_on(editor_server.collections().get(col.id)).expect("get");

    let engine: Arc<dyn HttpEngine> = Arc::new(NoEngine);
    let reviews_handle: Arc<dyn ReviewStore> = store.reviews();
    let extras = crate::Extras {
        reviews: Some(reviews_handle.clone()),
        ..Default::default()
    };
    cx.update(|cx| {
        gpui_kit::init(cx);
        AppStore::for_test_with(store.storage(), engine, extras, cx);
    });

    let workspace = cx.new(|cx| {
        let mut sender = AppStore::global(cx).sender(cx);
        let copy = ServerCopy::page(&col, "editor-scope".into());
        sender.storage = copy.0.storage(&editor_server);
        WorkspaceState::server_copy(sender, col.clone(), editor_server.clone(), copy, cx)
    });
    cx.run_until_parked();

    workspace.update(cx, |ws, cx| {
        ws.create_api(None, "Orders".into(), cx);
        ws.create_folder(None, "MyScratch".into(), cx);
    });
    cx.run_until_parked();

    let tree_data = pollster::block_on(workspace.read_with(cx, |ws, _| ws.storage().tree().load(col.id.clone())))
        .expect("load tree");
    let local_folder_id = tree_data
        .folders
        .iter()
        .find(|f| f.name == "MyScratch")
        .expect("folder")
        .id
        .clone();
    workspace.update(cx, |ws, cx| {
        ws.set_local(&local_folder_id, true, cx);
    });
    cx.run_until_parked();
    let _ = Place::default();
    let _ = LocalItems::default();

    // Clicking sync in TitleBar when `require_review_for_editors` is true opens the Submit review UI instead of syncing directly.
    let window: AnyWindowHandle = cx
        .open_window(size(px(1080.), px(760.)), |window, cx| {
            let title = cx.new(|cx| super::super::project_title::ProjectTitle::new(workspace.clone(), cx));
            let root_content = cx.new(|_| TitleHost { title });
            Root::new(root_content, window, cx)
        })
        .into();

    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("sync-push", cx);
    })
    .expect("click sync-push");
    cx.run_until_parked();

    assert!(workspace.read_with(cx, |ws, _| ws.unsynced()));
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        assert!(window.try_find("review-submit-confirm").is_some());
        let footer_close = window
            .within("gpui_component::dialog::footer::DialogFooter")
            .find("close");
        assert!(footer_close.bounds().size.width < px(200.));
    })
    .expect("submit pane open");

    let reviews_state = cx.new(|cx| ReviewsState::new(workspace.clone(), true, cx));
    cx.run_until_parked();
    reviews_state.update(cx, |state, cx| {
        let draft = state.draft().and_then(|res| res.as_ref().ok()).expect("draft prepared");
        assert_eq!(draft.local_only_count, 1);
        assert!(draft.proposed.folders.iter().all(|f| f.id != local_folder_id));
        assert!(draft.proposed.apis.iter().any(|a| a.name == "Orders"));
        state.submit("Add Orders API".into(), "Needed for checkout".into(), cx);
    });
    cx.run_until_parked();

    let created_id = reviews_state.read_with(cx, |state, _| {
        let list = state.list().and_then(|r| r.as_ref().ok()).expect("list");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].status, ReviewStatus::Open);
        list[0].id.clone()
    });
    assert_eq!(workspace.read_with(cx, |ws, _| ws.open_review_count()), 1);

    // Open-review count pill renders in TitleBar while a review is Open.
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("reviews-open-pill").is_some());
    })
    .expect("pill rendered");

    // Manager approves review -> project updates and open_review_count drops to 0.
    pollster::block_on(reviews_handle.approve_review(col.id.clone(), created_id, "LGTM".into())).expect("approve");
    workspace.update(cx, |ws, cx| ws.refresh_open_review_count(cx));
    cx.run_until_parked();
    assert_eq!(workspace.read_with(cx, |ws, _| ws.open_review_count()), 0);
    let live = pollster::block_on(store.storage().tree().config(col.id)).expect("live");
    assert!(live.config.apis.iter().any(|a| a.name == "Orders"));
    assert!(live.config.folders.iter().all(|f| f.id != local_folder_id));
}

#[gpui_kit::test]
async fn manager_dialog_approve_reject_and_workspace_refresh(cx: &mut TestAppContext) {
    let store = MemoryStore::new();
    let server = store.storage();
    let col = pollster::block_on(server.collections().create(NewCollection {
        name: "mgr-reviews".into(),
        ..Default::default()
    }))
    .expect("create");
    let api = pollster::block_on(server.tree().create_api(col.id.clone(), None, "Users".into()))
        .expect("api")
        .item;
    let base_at = pollster::block_on(server.tree().config(col.id.clone())).expect("cfg");
    let mut proposed_reject = base_at.config.clone();
    proposed_reject.apis[0].name = "RejectMe".into();
    let r1 = pollster::block_on(store.reviews().submit_review(cyberapi_core::reviews::NewChangeReview {
        collection: col.id.clone(),
        title: "Rename to RejectMe".into(),
        description: String::new(),
        base_revision: base_at.revision,
        proposed: proposed_reject,
        base_config: None,
    }))
    .expect("r1");

    let mut proposed_approve = base_at.config.clone();
    proposed_approve.apis[0].name = "UsersV2".into();
    let r2 = pollster::block_on(store.reviews().submit_review(cyberapi_core::reviews::NewChangeReview {
        collection: col.id.clone(),
        title: "Upgrade Users".into(),
        description: "v2".into(),
        base_revision: base_at.revision,
        proposed: proposed_approve,
        base_config: None,
    }))
    .expect("r2");

    let reviews_handle: Arc<dyn ReviewStore> = store.reviews();
    let extras = crate::Extras {
        reviews: Some(reviews_handle),
        ..Default::default()
    };
    cx.update(|cx| {
        gpui_kit::init(cx);
        AppStore::for_test_with(server.clone(), Arc::new(NoEngine), extras, cx);
    });

    let workspace = cx.new(|cx| {
        let mut sender = AppStore::global(cx).sender(cx);
        let copy = ServerCopy::page(&col, "mgr-scope".into());
        sender.storage = copy.0.storage(&server);
        WorkspaceState::server_copy(sender, col.clone(), server.clone(), copy, cx)
    });
    cx.run_until_parked();
    assert_eq!(workspace.read_with(cx, |ws, _| ws.open_review_count()), 2);

    let window: AnyWindowHandle = cx
        .open_window(size(px(1100.), px(780.)), |window, cx| {
            let title = cx.new(|cx| super::super::project_title::ProjectTitle::new(workspace.clone(), cx));
            let root_content = cx.new(|_| TitleHost { title });
            Root::new(root_content, window, cx)
        })
        .into();

    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("reviews-open-pill", cx);
    })
    .expect("open reviews via pill");
    cx.run_until_parked();

    // Click reject -> advance reveal animation -> inline_confirm -> confirm!
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx));
        assert!(window.try_find("review-approve").is_some());
        assert!(window.try_find("review-reject").is_some());
        window.click("review-reject", cx);
    })
    .expect("click reject");
    cx.executor().advance_clock(std::time::Duration::from_millis(350));
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("inline-ok", cx);
    })
    .expect("confirm reject");
    cx.run_until_parked();

    // List is newest-first (`r2` selected first): reject `r2`, then select `r1` and approve it!
    let after_reject = pollster::block_on(store.reviews().get_review(col.id.clone(), r2.id)).expect("get r2");
    assert_eq!(after_reject.summary.status, ReviewStatus::Rejected);

    // Select `r1` (`Rename to RejectMe`) and approve via inline confirm -> workspace pulls `RejectMe`!
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(ElementId::Name(format!("review-row-{}", r1.id).into()), cx);
    })
    .expect("select r1");
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("review-approve", cx);
    })
    .expect("click approve");
    cx.executor().advance_clock(std::time::Duration::from_millis(350));
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("inline-ok", cx);
    })
    .expect("confirm approve");
    cx.run_until_parked();

    let after_approve = pollster::block_on(store.reviews().get_review(col.id.clone(), r1.id)).expect("get r1");
    assert_eq!(after_approve.summary.status, ReviewStatus::Approved);
    assert_eq!(workspace.read_with(cx, |ws, _| ws.open_review_count()), 0);
    let refreshed = pollster::block_on(server.tree().api(col.id, api.id)).expect("api");
    assert_eq!(refreshed.name, "RejectMe");
}
