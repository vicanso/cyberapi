use super::super::*;
use super::helpers::*;
use cyberapi_core::ItemId;
use cyberapi_core::import::ImportItem;
use cyberapi_core::model::{ApiSetting, Collection, Folder, FolderSettings, ProjectSettings};
use cyberapi_core::sync::{ConfigAt, ProjectConfig};
use cyberapi_core::tree::{Placement, Row, TreeData};
use cyberapi_store::{Storage, StoreError, StoreFuture};
use gpui_kit::AppContext as _;
use std::sync::Arc;
use std::time::Duration;

use crate::states::api::SAVE_DELAY;
use cyberapi_core::access::CollectionRole;
use cyberapi_core::model::{HttpMethod, HttpRequest};
use cyberapi_core::tree::TreeError;
use cyberapi_store::MemoryStore;
use gpui_kit::TestAppContext;
use std::cell::RefCell;
use std::rc::Rc;

/// F6: a deleted folder comes back with its ids, its place, what its
/// APIs held and the reader's pins; the history of what stayed stays.
#[gpui_kit::test]
async fn a_delete_is_undone(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let tree = storage.tree();
    let users = tree
        .create_folder(collection.id.clone(), None, "users".into())
        .await
        .expect("a folder")
        .item;
    let login = tree
        .create_api(collection.id.clone(), Some(users.id.clone()), "login".into())
        .await
        .expect("an API")
        .item;
    let request = HttpRequest {
        method: HttpMethod::Post,
        uri: "https://a.test/login".into(),
        description: "signs in".into(),
        ..Default::default()
    };
    tree.save_request(collection.id.clone(), login.id.clone(), request.clone())
        .await
        .expect("its request");
    let health = tree
        .create_api(collection.id.clone(), None, "health".into())
        .await
        .expect("an API")
        .item;
    let state = open(&storage, collection.clone(), cx);
    state.update(cx, |state, cx| state.set_pinned(&login.id, true, cx));
    cx.run_until_parked();
    let before = storage.tree().load(collection.id.clone()).await.expect("the tree");

    let counts = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = counts.clone();
    cx.update(|cx| {
        cx.subscribe(&state, move |_, event: &WorkspaceEvent, _| {
            if let WorkspaceEvent::Deleted { count, apis, .. } = event {
                seen.lock().expect("seen").push((*count, *apis));
            }
        })
        .detach()
    });
    state.update(cx, |state, cx| state.delete(users.id.clone(), cx));
    cx.run_until_parked();
    assert_eq!(*counts.lock().expect("seen"), [(1, 1)]);
    assert!(state.read_with(cx, |state, _| state.pinned().is_empty()));

    // Not one that is not the last.
    state.update(cx, |state, cx| state.undo_delete(7, cx));
    cx.run_until_parked();
    assert_eq!(
        storage
            .tree()
            .load(collection.id.clone())
            .await
            .expect("tree")
            .apis
            .len(),
        1
    );

    state.update(cx, |state, cx| state.undo_delete(1, cx));
    cx.run_until_parked();
    let after = storage.tree().load(collection.id.clone()).await.expect("the tree");
    assert_eq!(after.top_order, before.top_order);
    assert_eq!(after.folders.iter().map(|f| &f.id).collect::<Vec<_>>(), [&users.id]);
    let back = after.apis.iter().find(|api| api.id == login.id).expect("login is back");
    assert_eq!(back.request, request);
    assert!(after.apis.iter().any(|api| api.id == health.id));
    assert_eq!(
        state.read_with(cx, |state, _| state
            .pinned()
            .iter()
            .map(|api| api.id.clone())
            .collect::<Vec<_>>()),
        vec![login.id.clone()],
        "pinned again"
    );

    // Once only, and not after it is forgotten.
    state.update(cx, |state, cx| state.delete(health.id.clone(), cx));
    cx.run_until_parked();
    state.update(cx, |state, _| state.forget_undo(2));
    state.update(cx, |state, cx| state.undo_delete(2, cx));
    cx.run_until_parked();
    let last = storage.tree().load(collection.id.clone()).await.expect("the tree");
    assert!(!last.apis.iter().any(|api| api.id == health.id));
    assert_eq!(
        counts.lock().expect("seen").last(),
        Some(&(2, 1)),
        "a number of its own"
    );

    // BUG-9: an earlier delete's time running out leaves the last one
    // to undo.
    state.update(cx, |state, cx| state.delete(users.id.clone(), cx));
    cx.run_until_parked();
    assert_eq!(counts.lock().expect("seen").last(), Some(&(3, 1)));
    state.update(cx, |state, _| {
        state.forget_undo(1);
        state.forget_undo(2);
    });
    state.update(cx, |state, cx| state.undo_delete(3, cx));
    cx.run_until_parked();
    let last = storage.tree().load(collection.id.clone()).await.expect("the tree");
    assert!(last.folders.iter().any(|folder| folder.id == users.id), "back");

    // BUG-24: one back already, as the server's was taken, is not
    // written again.
    let whole = storage.tree().config(collection.id.clone()).await.expect("config");
    state.update(cx, |state, cx| state.delete(users.id.clone(), cx));
    cx.run_until_parked();
    let deleted = storage.tree().config(collection.id.clone()).await.expect("config");
    let revision = storage
        .tree()
        .replace(collection.id.clone(), whole.config.clone(), Some(deleted.revision))
        .await
        .expect("back as it was");
    state.update(cx, |state, cx| state.undo_delete(4, cx));
    cx.run_until_parked();
    let now = storage.tree().config(collection.id.clone()).await.expect("config");
    assert_eq!((now.revision, now.config), (revision, whole.config), "not written");
}

use cyberapi_core::CollectionId;
use cyberapi_core::tree::TreeChange;
use cyberapi_store::TreeStore;

/// PERF-1: the rows are made again only when what they show changes —
/// the tree, the keyword, the open folders — not each time asked.
#[gpui_kit::test]
async fn the_rows_are_made_once_for_what_they_show(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection, cx);
    state.update(cx, |state, cx| state.create_folder(None, "users".into(), cx));
    cx.run_until_parked();
    let users = find(&state, "users", cx);
    let rows = |cx: &mut TestAppContext| state.read_with(cx, |state, _| state.rows());
    let names = |rows: &[Row], cx: &mut TestAppContext| -> Vec<String> {
        state.read_with(cx, |state, _| {
            rows.iter()
                .filter_map(|row| state.tree().get(&row.id).map(|node| node.name().to_string()))
                .collect()
        })
    };
    let first = rows(cx);
    assert!(Rc::ptr_eq(&first, &rows(cx)), "the same rows, not made again");

    state.update(cx, |state, cx| {
        state.create_api(Some(users.clone()), "login".into(), cx)
    });
    cx.run_until_parked();
    let built = rows(cx);
    assert!(!Rc::ptr_eq(&first, &built), "the tree changed");
    assert!(state.read_with(cx, |state, _| state.prefs.expanded.contains(&users)));
    assert_eq!(names(&built, cx), ["users", "login"]);
    // The tree alone: the open folders are as they were.
    state.update(cx, |state, cx| state.create_api(None, "health".into(), cx));
    cx.run_until_parked();
    assert_eq!(names(&rows(cx), cx), ["health", "users", "login"]);

    state.update(cx, |state, cx| state.toggle_folder(&users, cx));
    let folded = rows(cx);
    assert_eq!(names(&folded, cx), ["health", "users"], "the folder closed");

    state.update(cx, |state, cx| state.set_keyword("log".into(), cx));
    let found = rows(cx);
    assert_eq!(names(&found, cx), ["users", "login"], "found inside");
    assert!(Rc::ptr_eq(&found, &rows(cx)));
}

/// A project's tree where, while `races` lasts, someone else's write
/// lands right after each read of it whole.
struct Racing {
    inner: MemoryStore,
    races: Arc<std::sync::atomic::AtomicU32>,
}

impl TreeStore for Racing {
    fn load(&self, collection: CollectionId) -> StoreFuture<TreeData> {
        self.inner.load(collection)
    }
    fn create_folder(
        &self,
        collection: CollectionId,
        parent: Option<ItemId>,
        name: String,
    ) -> StoreFuture<cyberapi_store::Inserted<Folder>> {
        self.inner.create_folder(collection, parent, name)
    }
    fn create_api(
        &self,
        collection: CollectionId,
        parent: Option<ItemId>,
        name: String,
    ) -> StoreFuture<cyberapi_store::Inserted<ApiSetting>> {
        self.inner.create_api(collection, parent, name)
    }
    fn rename(&self, collection: CollectionId, item: ItemId, name: String) -> StoreFuture<()> {
        self.inner.rename(collection, item, name)
    }
    fn save_request(&self, collection: CollectionId, api: ItemId, request: HttpRequest) -> StoreFuture<ApiSetting> {
        self.inner.save_request(collection, api, request)
    }
    fn set_folder_settings(
        &self,
        collection: CollectionId,
        folder: ItemId,
        settings: FolderSettings,
    ) -> StoreFuture<Folder> {
        self.inner.set_folder_settings(collection, folder, settings)
    }
    fn set_project_settings(&self, collection: CollectionId, settings: ProjectSettings) -> StoreFuture<()> {
        self.inner.set_project_settings(collection, settings)
    }
    fn move_item(&self, collection: CollectionId, item: ItemId, to: Placement) -> StoreFuture<TreeChange> {
        self.inner.move_item(collection, item, to)
    }
    fn import(
        &self,
        collection: CollectionId,
        parent: Option<ItemId>,
        items: Vec<ImportItem>,
    ) -> StoreFuture<cyberapi_store::Imported> {
        self.inner.import(collection, parent, items)
    }
    fn delete(&self, collection: CollectionId, item: ItemId) -> StoreFuture<cyberapi_core::tree::Removal> {
        self.inner.delete(collection, item)
    }
    fn config(&self, collection: CollectionId) -> StoreFuture<ConfigAt> {
        let (inner, races) = (self.inner.clone(), self.races.clone());
        Box::pin(async move {
            let at = inner.config(collection.clone()).await?;
            let raced = races
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |left| left.checked_sub(1))
                .is_ok();
            if raced {
                inner.create_folder(collection, None, "theirs".into()).await?;
            }
            Ok(at)
        })
    }
    fn replace(&self, collection: CollectionId, config: ProjectConfig, base: Option<u64>) -> StoreFuture<u64> {
        self.inner.replace(collection, config, base)
    }
    fn outline(&self, collection: CollectionId) -> StoreFuture<cyberapi_core::sync::OutlineAt> {
        self.inner.outline(collection)
    }
    fn api(&self, collection: CollectionId, api: ItemId) -> StoreFuture<ApiSetting> {
        self.inner.api(collection, api)
    }
    fn merge(
        &self,
        collection: CollectionId,
        changes: cyberapi_core::sync::ProjectChanges,
        base: Option<u64>,
    ) -> StoreFuture<u64> {
        self.inner.merge(collection, changes, base)
    }
}

/// BUG-10: an undo whose write a save beats is read again and made;
/// one that cannot be made stays to undo, and says so again.
#[gpui_kit::test]
async fn an_undo_a_save_beats_is_tried_again(cx: &mut TestAppContext) {
    let inner = MemoryStore::new();
    let races = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let backend = Arc::new(inner.clone());
    let storage = Storage::new(
        backend.clone(),
        Arc::new(Racing {
            inner,
            races: races.clone(),
        }),
        backend.clone(),
        backend.clone(),
        backend.clone(),
        backend.clone(),
        backend,
    );
    let collection = project(&storage).await;
    let users = storage
        .tree()
        .create_folder(collection.id.clone(), None, "users".into())
        .await
        .expect("a folder")
        .item
        .id;
    let state = open(&storage, collection.clone(), cx);
    let told = Rc::new(RefCell::new(Vec::new()));
    let seen = told.clone();
    cx.update(|cx| {
        cx.subscribe(&state, move |_, event: &WorkspaceEvent, _| match event {
            WorkspaceEvent::Deleted { count, .. } => seen.borrow_mut().push(format!("deleted {count}")),
            WorkspaceEvent::Failed(_) => seen.borrow_mut().push("failed".into()),
            _ => {}
        })
        .detach()
    });
    let has_users = |cx: &mut TestAppContext| {
        state.read_with(cx, |state, _| {
            state.data.folders.iter().any(|folder| folder.id == users)
        })
    };

    state.update(cx, |state, cx| state.delete(users.clone(), cx));
    cx.run_until_parked();
    races.store(1, Ordering::Relaxed);
    state.update(cx, |state, cx| state.undo_delete(1, cx));
    cx.run_until_parked();
    assert!(has_users(cx), "read again, and undone");
    assert_eq!(*told.borrow(), ["deleted 1"]);

    // Beaten every time: not undone, and it can still be.
    state.update(cx, |state, cx| state.delete(users.clone(), cx));
    cx.run_until_parked();
    races.store(2, Ordering::Relaxed);
    state.update(cx, |state, cx| state.undo_delete(2, cx));
    cx.run_until_parked();
    assert!(!has_users(cx));
    assert_eq!(*told.borrow(), ["deleted 1", "deleted 2", "deleted 2", "failed"]);
    state.update(cx, |state, cx| state.undo_delete(2, cx));
    cx.run_until_parked();
    assert!(has_users(cx), "undone the second time asked");
}

#[gpui_kit::test]
async fn moves_and_keywords_follow_the_core_rules(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection, cx);
    for name in ["a", "b"] {
        state.update(cx, |state, cx| state.create_folder(None, name.into(), cx));
    }
    state.update(cx, |state, cx| state.create_api(None, "登录".into(), cx));
    cx.run_until_parked();
    // New items go first on the top level.
    assert_eq!(row_names(&state, cx), ["登录", "b", "a"]);

    let (a, login) = (find(&state, "a", cx), find(&state, "登录", cx));
    state.update(cx, |state, cx| {
        state.move_item(
            login.clone(),
            Placement {
                parent: Some(a.clone()),
                before: None,
            },
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(row_names(&state, cx), ["b", "a", "  登录"], "the target folder opens");

    state.update(cx, |state, cx| state.set_keyword("dl".into(), cx));
    assert_eq!(row_names(&state, cx), ["a", "  登录"]);

    // A refused move changes nothing and says why.
    let failures: Rc<RefCell<Vec<StoreError>>> = Rc::default();
    let seen = failures.clone();
    cx.update(|cx| {
        cx.subscribe(&state, move |_, event, _| {
            if let WorkspaceEvent::Failed(error) = event {
                seen.borrow_mut().push(error.clone());
            }
        })
        .detach();
    });
    state.update(cx, |state, cx| state.set_keyword(String::new(), cx));
    state.update(cx, |state, cx| {
        state.move_item(
            a.clone(),
            Placement {
                parent: Some(a.clone()),
                before: None,
            },
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(row_names(&state, cx), ["b", "a", "  登录"]);
    assert_eq!(
        failures.borrow().as_slice(),
        [StoreError::Tree {
            source: TreeError::Cycle { id: a }
        }]
    );
}

#[gpui_kit::test]
async fn other_readers_changes_show_on_the_next_beat(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let every = Duration::from_secs(10);
    let state =
        cx.new(|cx| WorkspaceState::with_poll(sender(&storage, true), collection.clone(), None, Some(every), cx));
    cx.run_until_parked();
    assert!(row_names(&state, cx).is_empty());

    // Someone else, straight through the store.
    storage
        .tree()
        .create_api(collection.id.clone(), None, "theirs".into())
        .await
        .expect("create");
    cx.run_until_parked();
    assert!(row_names(&state, cx).is_empty(), "not before the beat");

    cx.executor().advance_clock(every);
    cx.run_until_parked();
    assert_eq!(row_names(&state, cx), ["theirs"]);
}

/// A copy sits right after its API, with its request, selected.
#[gpui_kit::test]
async fn a_copy_goes_beside_its_api(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    for name in ["a", "b"] {
        state.update(cx, |state, cx| state.create_api(None, name.into(), cx));
        cx.run_until_parked();
    }
    let a = find(&state, "a", cx);
    state.update(cx, |state, cx| state.select(&a, cx));
    cx.run_until_parked();
    let api = editor(&state, cx);
    api.update(cx, |api, cx| api.set_method(HttpMethod::Post, cx));
    cx.run_until_parked();
    // Typed, and not saved yet: the copy has it all the same.
    api.update(cx, |api, cx| api.set_headers(vec![header("X-A", "1")], cx));

    // A new API goes first on the top level: "b" is above "a".
    assert_eq!(row_names(&state, cx), ["b", "a"]);

    // The last item's copy is imported where it belongs, last.
    state.update(cx, |state, cx| state.duplicate(&a, "a copy".into(), cx));
    cx.run_until_parked();
    assert_eq!(row_names(&state, cx), ["b", "a", "a copy"]);
    let copy = find(&state, "a copy", cx);
    assert_eq!(stored(&storage, &collection, &copy).method, HttpMethod::Post);
    assert_eq!(stored(&storage, &collection, &copy).headers, [header("X-A", "1")]);
    state.read_with(cx, |state, _| assert_eq!(state.selected(), Some(&copy)));

    // Any other's is moved up beside it.
    let b = find(&state, "b", cx);
    state.update(cx, |state, cx| state.duplicate(&b, "b copy".into(), cx));
    cx.run_until_parked();
    assert_eq!(row_names(&state, cx), ["b", "b copy", "a", "a copy"]);
}

/// §9.2: a viewer edits and sends, but nothing it changes is saved.
#[gpui_kit::test]
async fn a_viewers_edits_stay_its_own(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let manager = open(&storage, collection.clone(), cx);
    manager.update(cx, |state, cx| state.create_api(None, "login".into(), cx));
    cx.run_until_parked();
    let id = editor(&manager, cx).read_with(cx, |api, _| api.api().clone());

    let viewer = open(
        &storage,
        Collection {
            role: CollectionRole::Viewer,
            ..collection.clone()
        },
        cx,
    );
    assert!(!viewer.read_with(cx, |state, _| state.editable()));
    viewer.update(cx, |state, cx| state.select(&id, cx));
    cx.run_until_parked();
    let api = editor(&viewer, cx);
    api.update(cx, |api, cx| {
        api.set_method(HttpMethod::Post, cx);
        api.set_uri("http://viewer.test".into(), cx);
    });
    cx.executor().advance_clock(SAVE_DELAY);
    cx.run_until_parked();
    drop(api);
    drop(viewer);
    cx.run_until_parked();
    let request = stored(&storage, &collection, &id);
    assert_eq!((request.method, request.uri.as_str()), (HttpMethod::Get, ""));
}

#[gpui_kit::test]
async fn deleting_clears_what_pointed_at_it(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    state.update(cx, |state, cx| state.create_folder(None, "users".into(), cx));
    cx.run_until_parked();
    let users = find(&state, "users", cx);
    state.update(cx, |state, cx| {
        state.create_api(Some(users.clone()), "login".into(), cx)
    });
    cx.run_until_parked();
    let login = find(&state, "login", cx);
    state.update(cx, |state, cx| state.set_pinned(&login, true, cx));
    state.update(cx, |state, cx| state.delete(users.clone(), cx));
    cx.run_until_parked();

    state.read_with(cx, |state, _| {
        assert!(state.rows().is_empty());
        assert_eq!(state.selected(), None);
        assert!(state.pinned().is_empty());
        assert!(state.tree().is_empty());
    });
    // And from the store: a reopening finds nothing either.
    let again = open(&storage, collection, cx);
    assert!(row_names(&again, cx).is_empty());
}

#[gpui_kit::test]
async fn selecting_missing_api_on_load_emits_not_found_and_settles_url_ready(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    let events: Rc<RefCell<Vec<StoreError>>> = Rc::default();
    let heard = events.clone();
    cx.update(|cx| {
        cx.subscribe(&state, move |_, event, _| {
            if let WorkspaceEvent::Failed(error) = event {
                heard.borrow_mut().push(error.clone());
            }
        })
        .detach();
    });

    state.update(cx, |state, cx| state.select_when_loaded(ItemId::new("missing-api"), cx));
    cx.run_until_parked();

    state.read_with(cx, |state, _| {
        assert!(state.url_ready());
        assert_eq!(state.waiting_select(), None);
        assert_eq!(state.opened_api(), None);
    });
    assert!(matches!(
        events.borrow().as_slice(),
        [StoreError::NotFound {
            what: cyberapi_store::Entity::Api,
            ..
        }]
    ));
}
