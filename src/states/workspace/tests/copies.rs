//! Server-sync §3–4: a server project in a page.

use super::super::*;
use super::helpers::*;
use crate::states::Load;
use crate::states::copy::{self, ServerCopy};
use cyberapi_core::ItemId;
use cyberapi_core::model::Collection;
use cyberapi_core::template::Answers;
use cyberapi_core::tree::Placement;
use cyberapi_store::Storage;
use gpui_kit::AppContext as _;
use std::sync::Arc;
use std::time::Duration;

use crate::states::api::SAVE_DELAY;
use cyberapi_core::access::CollectionRole;
use cyberapi_core::model::HttpMethod;
use cyberapi_store::{MemoryStore, NewCollection};
use gpui_kit::{Entity, TestAppContext};
use std::cell::RefCell;
use std::rc::Rc;

use crate::drafts_local;

const BEAT: Duration = Duration::from_secs(10);
const READER: &str = "alice";

/// Projects the reader only views.
struct Viewing(MemoryStore);

impl cyberapi_store::CollectionStore for Viewing {
    fn list(&self) -> cyberapi_store::StoreFuture<Vec<Collection>> {
        let call = self.0.list();
        Box::pin(async move {
            let mut found = call.await?;
            for collection in &mut found {
                collection.role = CollectionRole::Viewer;
            }
            Ok(found)
        })
    }

    fn get(&self, id: cyberapi_core::CollectionId) -> cyberapi_store::StoreFuture<Collection> {
        let call = self.0.get(id);
        Box::pin(async move {
            Ok(Collection {
                role: CollectionRole::Viewer,
                ..call.await?
            })
        })
    }

    fn create(&self, input: NewCollection) -> cyberapi_store::StoreFuture<Collection> {
        self.0.create(input)
    }

    fn update(
        &self,
        id: cyberapi_core::CollectionId,
        edit: cyberapi_store::CollectionEdit,
    ) -> cyberapi_store::StoreFuture<Collection> {
        self.0.update(id, edit)
    }

    fn delete(&self, id: cyberapi_core::CollectionId) -> cyberapi_store::StoreFuture<()> {
        cyberapi_store::CollectionStore::delete(&self.0, id)
    }

    fn api_counts(
        &self,
    ) -> cyberapi_store::StoreFuture<std::collections::BTreeMap<cyberapi_core::CollectionId, usize>> {
        self.0.api_counts()
    }
}

/// A server project opened as a page opens it, and what it said.
fn open_copy(
    server: &Storage,
    collection: Collection,
    cx: &mut TestAppContext,
) -> (Entity<WorkspaceState>, Rc<RefCell<Vec<String>>>) {
    let state = cx.new(|cx| {
        let copy = ServerCopy::page(&collection, READER.into());
        WorkspaceState::with_poll(
            sender(server, true),
            collection,
            Some((server.clone(), copy)),
            Some(BEAT),
            cx,
        )
    });
    let told: Rc<RefCell<Vec<String>>> = Rc::default();
    let heard = told.clone();
    cx.update(|cx| {
        cx.subscribe(&state, move |_, event: &WorkspaceEvent, _| {
            heard.borrow_mut().push(format!("{event:?}"));
        })
        .detach();
    });
    cx.run_until_parked();
    (state, told)
}

fn created_apis(draft: &drafts_local::Draft) -> usize {
    draft
        .changes
        .ops
        .iter()
        .filter(|op| matches!(op, cyberapi_core::sync::ProjectOp::CreateApi { .. }))
        .count()
}

fn server_rows(server: &Storage, collection: &Collection) -> Vec<String> {
    let data = pollster::block_on(server.tree().load(collection.id.clone())).expect("load");
    let mut names: Vec<String> = data.apis.into_iter().map(|api| api.name).collect();
    names.sort();
    names
}

fn unsynced(state: &Entity<WorkspaceState>, cx: &mut TestAppContext) -> bool {
    state.read_with(cx, |state, _| state.unsynced())
}

fn beat(cx: &mut TestAppContext) {
    cx.executor().advance_clock(BEAT);
    cx.run_until_parked();
}

#[gpui_kit::test]
async fn changes_wait_in_the_draft_until_synced(cx: &mut TestAppContext) {
    let server = MemoryStore::new().storage();
    let collection = project(&server).await;
    let (state, told) = open_copy(&server, collection.clone(), cx);
    assert!(state.read_with(cx, |state, _| state.syncs()));
    assert!(!unsynced(&state, cx));

    state.update(cx, |state, cx| state.create_api(None, "mine".into(), cx));
    state.update(cx, |state, cx| state.create_folder(None, "users".into(), cx));
    cx.run_until_parked();
    assert_eq!(row_names(&state, cx), ["users", "mine"]);
    assert!(server_rows(&server, &collection).is_empty(), "not on the server");
    assert!(unsynced(&state, cx));
    assert_eq!(told.borrow().as_slice(), ["FirstChange"], "told once");
    // PERF-13: written once the changes pause.
    assert_eq!(drafts_local::get(READER, &collection.id), None, "not at each change");
    cx.executor().advance_clock(copy::KEEP_DRAFT_AFTER);
    cx.run_until_parked();
    let draft = drafts_local::get(READER, &collection.id).expect("a draft");
    assert_eq!(draft.base, Some(collection.revision));
    assert_eq!(created_apis(&draft), 1);
    // The page hidden, what waits is written at once.
    state.update(cx, |state, cx| state.create_api(None, "hidden".into(), cx));
    cx.run_until_parked();
    crate::set_page_visible(false);
    crate::set_page_visible(true);
    let draft = drafts_local::get(READER, &collection.id).expect("a draft");
    assert_eq!(created_apis(&draft), 2);
    // A beat keeps it: the server has not moved.
    beat(cx);
    assert_eq!(row_names(&state, cx), ["hidden", "users", "mine"]);

    // A refresh finds it, and what waited as the project closed.
    state.update(cx, |state, cx| state.create_api(None, "closing".into(), cx));
    cx.run_until_parked();
    drop(state);
    // Released as the app next flushes what happened.
    cx.update(|_| {});
    let draft = drafts_local::get(READER, &collection.id).expect("a draft");
    assert_eq!(created_apis(&draft), 3);
    let (again, told) = open_copy(&server, collection.clone(), cx);
    assert_eq!(row_names(&again, cx), ["closing", "hidden", "users", "mine"]);
    assert_eq!(told.borrow().as_slice(), ["KeptUnsynced { behind: false }"]);

    // The editor's typing goes too, without its pause.
    let mine = find(&again, "mine", cx);
    again.update(cx, |state, cx| state.select(&mine, cx));
    cx.run_until_parked();
    editor(&again, cx).update(cx, |api, cx| api.set_headers(vec![header("X-A", "1")], cx));
    again.update(cx, |state, cx| state.sync(false, cx));
    cx.run_until_parked();
    assert_eq!(server_rows(&server, &collection), ["closing", "hidden", "mine"]);
    assert_eq!(stored(&server, &collection, &mine).headers, [header("X-A", "1")]);
    assert!(!unsynced(&again, cx));
    assert_eq!(drafts_local::get(READER, &collection.id), None, "the draft goes");
    assert!(told.borrow().iter().any(|event| event == "Synced"));
    // Its own push is no news on the next beat.
    beat(cx);
    assert!(!again.read_with(cx, |state, _| state.server_moved()));
}

/// The children of the folder `id`, as the copy has them.
fn children(state: &Entity<WorkspaceState>, id: &ItemId, cx: &mut TestAppContext) -> Vec<ItemId> {
    state.read_with(cx, |state, _| {
        state
            .data
            .folders
            .iter()
            .find(|folder| &folder.id == id)
            .map(|folder| folder.children.clone())
            .unwrap_or_default()
    })
}

/// Server-sync §3.4: what the reader keeps to themselves stays here
/// — out of every sync, back after every pull — and changing it is
/// nothing to sync.
#[gpui_kit::test]
async fn the_readers_own_items_stay_here(cx: &mut TestAppContext) {
    let server = MemoryStore::new().storage();
    let collection = project(&server).await;
    let users = server
        .tree()
        .create_folder(collection.id.clone(), None, "users".into())
        .await
        .expect("create")
        .item
        .id;
    let login = server
        .tree()
        .create_api(collection.id.clone(), Some(users.clone()), "login".into())
        .await
        .expect("create")
        .item
        .id;
    let collection = server.collections().get(collection.id.clone()).await.expect("get");
    let (state, told) = open_copy(&server, collection.clone(), cx);
    let can = |state: &Entity<WorkspaceState>, id: &ItemId, cx: &mut TestAppContext| {
        state.read_with(cx, |state, _| state.can_make_local(id))
    };
    assert!(!can(&state, &users, cx), "the server's stay the server's");

    state.update(cx, |state, cx| {
        state.create_folder(Some(users.clone()), "mine".into(), cx)
    });
    cx.run_until_parked();
    let mine = find(&state, "mine", cx);
    assert!(unsynced(&state, cx), "new, and so far to sync");
    assert!(can(&state, &mine, cx));
    state.update(cx, |state, cx| state.set_local(&mine, true, cx));
    cx.run_until_parked();
    assert!(!unsynced(&state, cx), "what is new is the reader's own");
    assert!(state.read_with(cx, |state, _| state.is_local_root(&mine)));

    // Made inside it, the reader's own too: nothing to sync.
    state.update(cx, |state, cx| {
        state.create_api(Some(mine.clone()), "scratch".into(), cx)
    });
    cx.run_until_parked();
    let scratch = find(&state, "scratch", cx);
    assert!(state.read_with(cx, |state, _| state.local_members().contains(&scratch)));
    assert!(!unsynced(&state, cx));

    // BUG-3: deleted and put back, still the reader's own.
    state.update(cx, |state, cx| state.delete(mine.clone(), cx));
    cx.run_until_parked();
    let count = state.read_with(cx, |state, _| state.undo.as_ref().map(|undo| undo.count));
    state.update(cx, |state, cx| state.undo_delete(count.expect("undoable"), cx));
    cx.run_until_parked();
    assert_eq!(find(&state, "scratch", cx), scratch, "back");
    assert!(state.read_with(cx, |state, _| state.is_local_root(&mine)));
    assert!(!unsynced(&state, cx), "nothing of it to sync");

    // The server's do not go into it.
    let into_mine = Placement {
        parent: Some(mine.clone()),
        before: None,
    };
    state.update(cx, |state, cx| state.move_item(login.clone(), into_mine, cx));
    cx.run_until_parked();
    assert!(told.borrow().iter().any(|event| event == "NotIntoLocal"));
    assert_eq!(children(&state, &users, cx), [login.clone(), mine.clone()]);

    // A change to the server's syncs; the sync leaves the reader's out.
    state.update(cx, |state, cx| state.rename(login.clone(), "sign in".into(), cx));
    cx.run_until_parked();
    assert!(unsynced(&state, cx));
    state.update(cx, |state, cx| state.sync(false, cx));
    cx.run_until_parked();
    assert_eq!(server_rows(&server, &collection), ["sign in"]);
    let on_server = server.tree().load(collection.id.clone()).await.expect("load");
    assert_eq!(on_server.folders.len(), 1, "no folder of the reader's");
    assert!(!unsynced(&state, cx));

    // Someone adds theirs: the pull puts the reader's back in place.
    let logout = server
        .tree()
        .create_api(collection.id.clone(), Some(users.clone()), "logout".into())
        .await
        .expect("create")
        .item
        .id;
    beat(cx);
    assert_eq!(children(&state, &users, cx), [login.clone(), mine.clone(), logout]);
    assert_eq!(children(&state, &mine, cx), std::slice::from_ref(&scratch));
    assert!(!unsynced(&state, cx));

    // A refresh still has it.
    drop(state);
    let (again, _) = open_copy(&server, collection.clone(), cx);
    assert_eq!(find(&again, "scratch", cx), scratch);
    assert!(!unsynced(&again, cx));

    // Made to sync after all, it goes up with the next sync.
    again.update(cx, |state, cx| state.set_local(&mine, false, cx));
    cx.run_until_parked();
    assert!(unsynced(&again, cx));
    again.update(cx, |state, cx| state.sync(false, cx));
    cx.run_until_parked();
    assert_eq!(server_rows(&server, &collection), ["logout", "scratch", "sign in"]);
}

#[gpui_kit::test]
async fn nothing_unsynced_follows_the_server(cx: &mut TestAppContext) {
    let server = MemoryStore::new().storage();
    let collection = project(&server).await;
    let (state, _) = open_copy(&server, collection.clone(), cx);
    server
        .tree()
        .create_api(collection.id.clone(), None, "theirs".into())
        .await
        .expect("create");
    beat(cx);
    assert_eq!(row_names(&state, cx), ["theirs"]);
    assert!(!unsynced(&state, cx));
}

/// An edit made while a pull is out is the reader's: the pull does
/// not land over it.
#[gpui_kit::test]
async fn a_pull_does_not_land_over_an_edit(cx: &mut TestAppContext) {
    let server = MemoryStore::new().storage();
    let collection = project(&server).await;
    let api = server
        .tree()
        .create_api(collection.id.clone(), None, "login".into())
        .await
        .expect("create");
    let (state, _) = open_copy(&server, collection.clone(), cx);
    state.update(cx, |state, cx| state.select(&api.item.id, cx));
    cx.run_until_parked();
    state.update(cx, |state, cx| state.pull(cx));
    editor(&state, cx).update(cx, |api, cx| api.set_method(HttpMethod::Post, cx));
    cx.run_until_parked();
    assert!(unsynced(&state, cx));
    cx.executor().advance_clock(copy::KEEP_DRAFT_AFTER);
    cx.run_until_parked();
    let draft = drafts_local::get(READER, &collection.id).expect("a draft");
    assert!(draft.changes.ops.iter().any(|op| {
        matches!(
            op,
            cyberapi_core::sync::ProjectOp::SaveRequest { request, .. }
                if request.method == HttpMethod::Post
        )
    }));
    let copy = state.read_with(cx, |state, _| state.data.apis[0].request.method);
    assert_eq!(copy, HttpMethod::Post);
}

#[gpui_kit::test]
async fn disjoint_edits_auto_merge_on_sync(cx: &mut TestAppContext) {
    let server = MemoryStore::new().storage();
    let collection = project(&server).await;
    let (state, told) = open_copy(&server, collection.clone(), cx);
    state.update(cx, |state, cx| state.create_api(None, "mine".into(), cx));
    cx.run_until_parked();
    server
        .tree()
        .create_api(collection.id.clone(), None, "theirs".into())
        .await
        .expect("create");

    // The look keeps the reader's and says the server moved.
    beat(cx);
    assert_eq!(row_names(&state, cx), ["mine"]);
    assert!(state.read_with(cx, |state, _| state.server_moved()));

    // Disjoint additions auto-merge against `theirs_rev` without a conflict dialog.
    state.update(cx, |state, cx| state.sync(false, cx));
    cx.run_until_parked();
    assert!(
        told.borrow().iter().any(|event| event.starts_with("AutoMerged(")),
        "{:?}",
        told.borrow()
    );
    assert_eq!(server_rows(&server, &collection), ["mine", "theirs"]);
    assert_eq!(row_names(&state, cx), ["mine", "theirs"]);
    assert!(!unsynced(&state, cx));
    assert!(!state.read_with(cx, |state, _| state.server_moved()));
}

#[gpui_kit::test]
async fn conflicting_edits_emit_merge_conflict_resolve_preserve_local_and_waiting_history(cx: &mut TestAppContext) {
    use cyberapi_core::merge::ConflictChoice;

    let server = MemoryStore::new().storage();
    let collection = project(&server).await;
    let login = server
        .tree()
        .create_api(collection.id.clone(), None, "login".into())
        .await
        .expect("create")
        .item;
    let collection = server.collections().get(collection.id.clone()).await.expect("get");

    let (state, _) = open_copy(&server, collection.clone(), cx);
    let captured: Rc<RefCell<Option<crate::states::PreparedMerge>>> = Rc::default();
    let auto_events: Rc<RefCell<usize>> = Rc::default();
    let cap = captured.clone();
    let autos = auto_events.clone();
    cx.update(|cx| {
        cx.subscribe(&state, move |_, event: &WorkspaceEvent, _| match event {
            WorkspaceEvent::MergeConflict(prepared) => *cap.borrow_mut() = Some((**prepared).clone()),
            WorkspaceEvent::AutoMerged(_) => *autos.borrow_mut() += 1,
            _ => {}
        })
        .detach();
    });

    // Edit `login` locally, keep a local-only API, and send on a newly created API.
    state.update(cx, |state, cx| state.select(&login.id, cx));
    cx.run_until_parked();
    editor(&state, cx).update(cx, |api, cx| {
        api.set_uri("https://mine.test/login".into(), cx);
    });
    cx.executor().advance_clock(SAVE_DELAY);
    cx.run_until_parked();

    state.update(cx, |state, cx| state.create_api(None, "local-only".into(), cx));
    cx.run_until_parked();
    let local_id = state
        .read_with(cx, |state, _| state.selected().cloned())
        .expect("local");
    state.update(cx, |state, cx| state.set_local(&local_id, true, cx));
    cx.run_until_parked();

    state.update(cx, |state, cx| state.create_api(None, "waiting-api".into(), cx));
    cx.run_until_parked();
    let waiting_id = state
        .read_with(cx, |state, _| state.selected().cloned())
        .expect("waiting");
    let waiting_editor = editor(&state, cx);
    waiting_editor.update(cx, |api, cx| api.set_uri("http://example.test/".into(), cx));
    waiting_editor.update(cx, |api, cx| api.send_or_cancel(Answers::default(), cx));
    cx.executor().advance_clock(SAVE_DELAY);
    cx.run_until_parked();
    assert!(
        waiting_editor.read_with(cx, |api, _| api.shown_response().is_some_and(|r| r.waits_for_sync())),
        "response queued while offline/unsynced"
    );

    // Meanwhile on the server: conflicting change on `login` + disjoint API `server-extra`.
    let mut server_login = server
        .tree()
        .api(collection.id.clone(), login.id.clone())
        .await
        .expect("api");
    server_login.request.uri = "https://server.test/login".into();
    server
        .tree()
        .save_request(collection.id.clone(), login.id.clone(), server_login.request)
        .await
        .expect("save server login");
    server
        .tree()
        .create_api(collection.id.clone(), None, "server-extra".into())
        .await
        .expect("create server-extra");

    state.update(cx, |state, cx| state.sync(false, cx));
    cx.run_until_parked();
    let prepared = captured.borrow_mut().take().expect("merge conflict emitted");
    assert_eq!(prepared.outcome.conflicts.len(), 1);
    assert_eq!(prepared.local_count, 1, "local-only item excluded from server merge");
    assert!(
        prepared
            .outcome
            .merged
            .apis
            .iter()
            .any(|api| api.name == "server-extra"),
        "disjoint server addition preserved in outcome"
    );
    assert!(
        !prepared.outcome.merged.apis.iter().any(|api| api.id == local_id),
        "local-only item must not appear in merge payload"
    );
    assert_eq!(server_rows(&server, &collection), ["login", "server-extra"]);

    // Resolve `login` conflict by picking Mine and apply.
    let resolved = prepared.outcome.apply(&[Some(ConflictChoice::Mine)]).expect("resolved");
    state.update(cx, |state, cx| {
        state.apply_merge(resolved, prepared.theirs, prepared.theirs_rev, prepared.local_count, cx);
    });
    cx.run_until_parked();

    assert_eq!(*auto_events.borrow(), 1);
    assert!(!unsynced(&state, cx));
    assert_eq!(
        server_rows(&server, &collection),
        ["login", "server-extra", "waiting-api"]
    );
    let pushed_login = server
        .tree()
        .api(collection.id.clone(), login.id.clone())
        .await
        .expect("login");
    assert_eq!(pushed_login.request.uri, "https://mine.test/login");
    let mut visible_rows = row_names(&state, cx);
    visible_rows.sort();
    assert_eq!(
        visible_rows,
        ["local-only", "login", "server-extra", "waiting-api"],
        "local-only item preserved locally alongside merged server items"
    );
    assert!(state.read_with(cx, |state, _| state.is_local_root(&local_id)));

    // Waiting response migrated to server history, and active editor refreshed cleanly.
    let kept_history = server
        .history()
        .list(collection.id.clone(), waiting_id.clone())
        .await
        .expect("history");
    assert_eq!(kept_history.len(), 1);
    state.update(cx, |state, cx| state.select(&login.id, cx));
    cx.run_until_parked();
    let refreshed_uri = editor(&state, cx).read_with(cx, |api, _| api.request().uri.clone());
    assert_eq!(refreshed_uri, "https://mine.test/login");
}

#[gpui_kit::test]
async fn taking_the_servers_drops_the_readers_changes(cx: &mut TestAppContext) {
    let server = MemoryStore::new().storage();
    let collection = project(&server).await;
    let api = server
        .tree()
        .create_api(collection.id.clone(), None, "login".into())
        .await
        .expect("create");
    let collection = server.collections().get(collection.id.clone()).await.expect("get");
    let (state, told) = open_copy(&server, collection.clone(), cx);
    state.update(cx, |state, cx| state.select(&api.item.id, cx));
    cx.run_until_parked();
    editor(&state, cx).update(cx, |api, cx| api.set_method(HttpMethod::Post, cx));
    cx.run_until_parked();
    // Typing that waits for its pause goes too.
    editor(&state, cx).update(cx, |api, cx| api.set_query(vec![header("q", "x")], cx));
    assert!(unsynced(&state, cx));

    state.update(cx, |state, cx| state.take_server(cx));
    cx.executor().advance_clock(SAVE_DELAY);
    cx.run_until_parked();
    assert!(!unsynced(&state, cx));
    assert_eq!(drafts_local::get(READER, &collection.id), None);
    let request = editor(&state, cx).read_with(cx, |api, _| api.request().clone());
    assert_eq!((request.method, request.query.len()), (HttpMethod::Get, 0));
    assert!(told.borrow().iter().any(|event| event == "TookServers"));
}

#[gpui_kit::test]
async fn an_api_made_here_has_no_history_yet(cx: &mut TestAppContext) {
    let server = MemoryStore::new().storage();
    let collection = project(&server).await;
    let (state, _) = open_copy(&server, collection.clone(), cx);
    state.update(cx, |state, cx| state.create_api(None, "mine".into(), cx));
    cx.run_until_parked();
    let history = editor(&state, cx).read_with(cx, |api, _| api.history().clone());
    assert_eq!(history, Load::Loaded, "not a failure: the server has none");
}

/// #52, #53: an answer of an API only the page knows stays while
/// the project is open, and goes into the history with the sync
/// that takes the API to the server.
#[gpui_kit::test]
async fn an_answer_of_an_api_made_here_waits_in_the_page_until_synced(cx: &mut TestAppContext) {
    let server = MemoryStore::new().storage();
    let collection = project(&server).await;
    let (state, _) = open_copy(&server, collection.clone(), cx);
    state.update(cx, |state, cx| state.create_api(None, "first".into(), cx));
    cx.run_until_parked();
    let first = state
        .read_with(cx, |state, _| state.selected().cloned())
        .expect("selected");
    let api = editor(&state, cx);
    api.update(cx, |api, cx| api.set_uri("http://example.test/".into(), cx));
    api.update(cx, |api, cx| api.send_or_cancel(Answers::default(), cx));
    cx.run_until_parked();
    let shown = api
        .read_with(cx, |api, _| api.shown_response().cloned())
        .expect("answered");
    assert!(shown.waits_for_sync() && !shown.kept());

    // Another API, and back: the answer is still there.
    state.update(cx, |state, cx| state.create_api(None, "second".into(), cx));
    cx.run_until_parked();
    state.update(cx, |state, cx| state.select(&first, cx));
    cx.run_until_parked();
    let back = editor(&state, cx).read_with(cx, |api, _| api.responses().to_vec());
    assert_eq!(
        back.iter().map(|response| response.id.clone()).collect::<Vec<_>>(),
        std::slice::from_ref(&shown.id)
    );

    // Synced: the server's history has it, and so does the panel.
    state.update(cx, |state, cx| state.sync(false, cx));
    cx.run_until_parked();
    let kept = server
        .history()
        .list(collection.id.clone(), first.clone())
        .await
        .expect("the API is on the server");
    assert_eq!(kept.len(), 1);
    let shown = editor(&state, cx)
        .read_with(cx, |api, _| api.shown_response().cloned())
        .expect("shown");
    assert!(shown.kept(), "the note goes");
    assert_eq!(shown.id, kept[0].id);
}

#[gpui_kit::test]
async fn a_viewer_has_nothing_to_sync(cx: &mut TestAppContext) {
    let memory = MemoryStore::new();
    let server = memory.storage();
    let collection = project(&server).await;
    let (editor_state, _) = open_copy(&server, collection.clone(), cx);
    editor_state.update(cx, |state, cx| state.create_api(None, "mine".into(), cx));
    cx.run_until_parked();
    drop(editor_state);

    // The same server, which now says the reader only views it.
    let viewing = Storage::new(
        Arc::new(Viewing(memory.clone())),
        Arc::new(memory.clone()),
        Arc::new(memory.clone()),
        Arc::new(memory.clone()),
        Arc::new(memory.clone()),
        Arc::new(memory.clone()),
        Arc::new(memory),
    );
    let (state, told) = open_copy(&viewing, collection, cx);
    assert!(row_names(&state, cx).is_empty(), "the server's, not the draft");
    assert!(!state.read_with(cx, |state, _| state.syncs()));
    assert!(!unsynced(&state, cx));
    assert!(told.borrow().is_empty());
}

struct Editing(MemoryStore);

impl cyberapi_store::CollectionStore for Editing {
    fn list(&self) -> cyberapi_store::StoreFuture<Vec<Collection>> {
        let call = self.0.list();
        Box::pin(async move {
            let mut found = call.await?;
            for collection in &mut found {
                collection.role = CollectionRole::Editor;
            }
            Ok(found)
        })
    }

    fn get(&self, id: cyberapi_core::CollectionId) -> cyberapi_store::StoreFuture<Collection> {
        let call = self.0.get(id);
        Box::pin(async move {
            Ok(Collection {
                role: CollectionRole::Editor,
                ..call.await?
            })
        })
    }

    fn create(&self, input: NewCollection) -> cyberapi_store::StoreFuture<Collection> {
        self.0.create(input)
    }

    fn update(
        &self,
        id: cyberapi_core::CollectionId,
        edit: cyberapi_store::CollectionEdit,
    ) -> cyberapi_store::StoreFuture<Collection> {
        self.0.update(id, edit)
    }

    fn delete(&self, id: cyberapi_core::CollectionId) -> cyberapi_store::StoreFuture<()> {
        cyberapi_store::CollectionStore::delete(&self.0, id)
    }

    fn api_counts(
        &self,
    ) -> cyberapi_store::StoreFuture<std::collections::BTreeMap<cyberapi_core::CollectionId, usize>> {
        self.0.api_counts()
    }
}

#[gpui_kit::test]
async fn editor_deletion_restriction_blocks_synced_items_but_keeps_local_and_scratch(cx: &mut TestAppContext) {
    use cyberapi_core::model::ProjectSettings;

    let memory = MemoryStore::new();
    let manager_storage = memory.storage();
    let col = project(&manager_storage).await;
    let synced_folder = manager_storage
        .tree()
        .create_folder(col.id.clone(), None, "synced-folder".into())
        .await
        .expect("folder")
        .item
        .id;
    let synced_api = manager_storage
        .tree()
        .create_api(col.id.clone(), Some(synced_folder.clone()), "synced-api".into())
        .await
        .expect("api")
        .item
        .id;
    let target_col = project(&manager_storage).await;
    manager_storage
        .tree()
        .set_project_settings(
            col.id.clone(),
            ProjectSettings {
                restrict_delete_to_managers: true,
                ..Default::default()
            },
        )
        .await
        .expect("restrict");

    let editor_storage = Storage::new(
        Arc::new(Editing(memory.clone())),
        Arc::new(memory.clone()),
        Arc::new(memory.clone()),
        Arc::new(memory.clone()),
        Arc::new(memory.clone()),
        Arc::new(memory.clone()),
        Arc::new(memory),
    );
    cx.update(|cx| {
        AppStore::init(
            manager_storage.clone(),
            sender(&manager_storage, false).engine,
            Default::default(),
            Default::default(),
            cx,
        );
    });
    let editor_col = editor_storage.collections().get(col.id.clone()).await.expect("get");
    let (state, told) = open_copy(&editor_storage, editor_col, cx);

    // Synced folder & API are blocked from deletion/moving for Editors, while copy stays allowed.
    state.read_with(cx, |s, _| {
        assert!(!s.can_delete_item(&synced_folder));
        assert!(!s.can_delete_item(&synced_api));
    });
    state.update(cx, |s, cx| s.delete(synced_api.clone(), cx));
    cx.run_until_parked();
    assert!(told.borrow().iter().any(|ev| ev.contains("Forbidden")));
    assert_eq!(find(&state, "synced-api", cx), synced_api);

    let failed_len = told.borrow().len();
    state.update(cx, |s, cx| {
        s.transfer(synced_api.clone(), target_col.clone(), None, true, cx);
    });
    cx.run_until_parked();
    assert!(told.borrow()[failed_len..].iter().any(|ev| ev.contains("Forbidden")));
    assert!(
        manager_storage
            .tree()
            .load(target_col.id.clone())
            .await
            .expect("target")
            .apis
            .is_empty()
    );

    // Copy (`moving: false`) still works for Editor.
    state.update(cx, |s, cx| {
        s.transfer(synced_api.clone(), target_col.clone(), None, false, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        manager_storage
            .tree()
            .load(target_col.id.clone())
            .await
            .expect("target")
            .apis
            .len(),
        1
    );

    // Editor cannot toggle `restrict_delete_to_managers` off via `set_project_settings`.
    let before_settings_len = told.borrow().len();
    state.update(cx, |s, cx| s.set_project_settings(ProjectSettings::default(), cx));
    cx.run_until_parked();
    assert!(
        told.borrow()[before_settings_len..]
            .iter()
            .any(|ev| ev.contains("Forbidden"))
    );
    assert!(state.read_with(cx, |s, _| s.project_settings().restrict_delete_to_managers));
}

#[gpui_kit::test]
async fn editor_deletion_restriction_keeps_scratch_local_and_manager_powers(cx: &mut TestAppContext) {
    use cyberapi_core::model::ProjectSettings;

    let memory = MemoryStore::new();
    let manager_storage = memory.storage();
    let col = project(&manager_storage).await;
    let synced_api = manager_storage
        .tree()
        .create_api(col.id.clone(), None, "synced-api".into())
        .await
        .expect("api")
        .item
        .id;
    manager_storage
        .tree()
        .set_project_settings(
            col.id.clone(),
            ProjectSettings {
                restrict_delete_to_managers: true,
                ..Default::default()
            },
        )
        .await
        .expect("restrict");

    let editor_storage = Storage::new(
        Arc::new(Editing(memory.clone())),
        Arc::new(memory.clone()),
        Arc::new(memory.clone()),
        Arc::new(memory.clone()),
        Arc::new(memory.clone()),
        Arc::new(memory.clone()),
        Arc::new(memory),
    );
    cx.update(|cx| {
        AppStore::init(
            manager_storage.clone(),
            sender(&manager_storage, false).engine,
            Default::default(),
            Default::default(),
            cx,
        );
    });
    let editor_col = editor_storage.collections().get(col.id.clone()).await.expect("get");
    let (state, told) = open_copy(&editor_storage, editor_col, cx);

    // Editor CAN still delete their own `scratch` tabs and `local_only` items!
    state.update(cx, |s, cx| s.new_scratch("Editor Scratch".into(), cx));
    cx.run_until_parked();
    let scratch_id = state.read_with(cx, |s, _| s.selected().cloned()).expect("scratch");
    assert!(state.read_with(cx, |s, _| s.can_delete_item(&scratch_id)));
    state.update(cx, |s, cx| s.close_tab(&scratch_id, cx));
    cx.run_until_parked();
    assert!(state.read_with(cx, |s, _| !s.is_scratch(&scratch_id)));

    state.update(cx, |s, cx| s.create_api(None, "local-item".into(), cx));
    cx.run_until_parked();
    let local_api = find(&state, "local-item", cx);
    state.update(cx, |s, cx| s.set_local(&local_api, true, cx));
    cx.run_until_parked();
    assert!(state.read_with(cx, |s, _| s.can_delete_item(&local_api)));
    state.update(cx, |s, cx| s.delete(local_api.clone(), cx));
    cx.run_until_parked();
    assert!(state.read_with(cx, |s, _| s.tree().get(&local_api).is_none()));

    // Directory import dropping synced items is blocked for Editor.
    let mut cfg = manager_storage.tree().config(col.id.clone()).await.expect("cfg").config;
    cfg.apis.retain(|a| a.id != synced_api);
    cfg.top_order.retain(|id| id != &synced_api);
    let before_dir_len = told.borrow().len();
    state.update(cx, |s, cx| s.apply_dir_import(cfg, cx));
    cx.run_until_parked();
    assert!(
        told.borrow()[before_dir_len..]
            .iter()
            .any(|ev| ev.contains("Forbidden"))
    );
    assert_eq!(find(&state, "synced-api", cx), synced_api);

    // Manager can still delete synced items when `restrict_delete_to_managers` is enabled.
    let mgr_col = manager_storage.collections().get(col.id.clone()).await.expect("mgr");
    let (mgr_state, _) = open_copy(&manager_storage, mgr_col, cx);
    assert!(mgr_state.read_with(cx, |s, _| s.can_delete_item(&synced_api)));
    mgr_state.update(cx, |s, cx| s.delete(synced_api.clone(), cx));
    cx.run_until_parked();
    assert!(mgr_state.read_with(cx, |s, _| s.tree().get(&synced_api).is_none()));
}
