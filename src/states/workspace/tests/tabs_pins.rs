use super::super::*;
use super::helpers::*;
use cyberapi_core::ItemId;
use cyberapi_core::prefs::{RequestTab, WorkspacePrefs};

use cyberapi_core::model::HttpMethod;
use cyberapi_store::MemoryStore;
use gpui_kit::{Entity, TestAppContext};
use std::cell::RefCell;
use std::rc::Rc;

/// Each change saves the whole state; the last one made is the one kept,
/// however the saves are scheduled.
#[gpui_kit::test]
async fn the_last_state_is_the_one_saved(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    state.update(cx, |state, cx| state.create_folder(None, "users".into(), cx));
    cx.run_until_parked();
    let users = find(&state, "users", cx);
    state.update(cx, |state, cx| {
        for _ in 0..9 {
            state.toggle_folder(&users, cx);
        }
    });
    cx.run_until_parked();
    let kept = storage.prefs().workspace(collection.id.clone()).await.expect("prefs");
    assert_eq!(kept, state.read_with(cx, |state, _| state.prefs.clone()));
}

#[gpui_kit::test]
async fn the_readers_state_survives_a_reopening(cx: &mut TestAppContext) {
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
    cx.run_until_parked();
    let kept = storage.prefs().workspace(collection.id.clone()).await.expect("prefs");
    assert!(kept.pinned.is_empty(), "pins stay on this machine");
    assert_eq!(crate::pins_local::get("", &collection.id), Some(vec![login.clone()]));

    let again = open(&storage, collection, cx);
    assert_eq!(row_names(&again, cx), ["users", "  login"], "the folder stays open");
    again.read_with(cx, |state, _| {
        assert_eq!(state.selected(), Some(&login));
        assert_eq!(state.pinned().len(), 1);
    });

    again.update(cx, |state, cx| state.collapse_all(cx));
    cx.run_until_parked();
    assert_eq!(row_names(&again, cx), ["users"]);

    // Chosen in the tree, the API shows again.
    again.update(cx, |state, cx| state.select(&login, cx));
    assert_eq!(row_names(&again, cx), ["users", "  login"]);
}

/// F12.2 / #92: a pin opens its API and selects that row, so the strong
/// highlight is the API in the editor. Its folder opens so the row
/// shows. Unpinning it keeps it open, now as an ordinary tab.
#[gpui_kit::test]
async fn a_pin_opens_its_api_and_selects_its_row(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection, cx);
    state.update(cx, |state, cx| state.create_folder(None, "users".into(), cx));
    cx.run_until_parked();
    let users = find(&state, "users", cx);
    state.update(cx, |state, cx| state.create_api(Some(users), "login".into(), cx));
    cx.run_until_parked();
    let login = find(&state, "login", cx);
    state.update(cx, |state, cx| state.create_api(None, "ping".into(), cx));
    cx.run_until_parked();
    let ping = find(&state, "ping", cx);
    state.update(cx, |state, cx| {
        state.set_pinned(&login, true, cx);
        state.collapse_all(cx);
    });
    cx.run_until_parked();
    let editing = |state: &Entity<WorkspaceState>, cx: &mut TestAppContext| {
        state.read_with(cx, |state, cx| state.api().map(|api| api.read(cx).api().clone()))
    };

    state.update(cx, |state, cx| state.open_pin(&login, cx));
    let editor_login = state
        .read_with(cx, |state, _| state.api().cloned())
        .expect("login editor");
    editor_login.update(cx, |api, cx| api.set_uri("{{BASE}}/v1/login".into(), cx));
    cx.run_until_parked();
    state.read_with(cx, |state, _| {
        assert_eq!(state.selected(), Some(&login), "the tree follows the pin");
        assert_eq!(state.opened(), Some(&login));
        assert!(
            state.tabs().iter().all(|tab| tab.id != login),
            "a pinned API is not repeated in open tabs"
        );
        assert_eq!(
            state.kept_api(&login).map(|api| api.entity_id()),
            Some(editor_login.entity_id()),
            "its editor state is still kept"
        );
    });
    assert_eq!(editing(&state, cx), Some(login.clone()));
    assert_eq!(row_names(&state, cx), ["ping", "users", "  login"], "its folder opens");

    // Another row takes the editor, and the highlight, with it.
    state.update(cx, |state, cx| state.select(&ping, cx));
    assert_eq!(editing(&state, cx), Some(ping.clone()));

    // Unpinning the open pin keeps it: the tree already followed it,
    // so it becomes an ordinary tab.
    state.update(cx, |state, cx| state.open_pin(&login, cx));
    assert_eq!(editing(&state, cx), Some(login.clone()));
    state.update(cx, |state, cx| state.set_pinned(&login, false, cx));
    assert_eq!(editing(&state, cx), Some(login.clone()));
    state.read_with(cx, |state, _| {
        assert_eq!(state.selected(), Some(&login));
        assert!(state.tabs().iter().any(|tab| tab.id == login));
    });

    // Unpinned and selected again, it appears in open tabs with its folder and path.
    state.update(cx, |state, cx| state.select(&login, cx));
    state.read_with(cx, |state, _| {
        let tab_login = state.tabs().into_iter().find(|tab| tab.id == login).expect("tab login");
        assert_eq!(tab_login.folders, "users");
        assert_eq!(tab_login.path, "/v1/login");
    });
}

#[gpui_kit::test]
async fn pinned_apis_stay_out_of_open_tabs(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    for name in ["a", "b"] {
        state.update(cx, |state, cx| state.create_api(None, name.into(), cx));
        cx.run_until_parked();
    }
    let (a, b) = (find(&state, "a", cx), find(&state, "b", cx));
    let tab_ids = |state: &Entity<WorkspaceState>, cx: &mut TestAppContext| -> Vec<ItemId> {
        state.read_with(cx, |state, _| state.tabs().into_iter().map(|tab| tab.id).collect())
    };
    assert_eq!(tab_ids(&state, cx), vec![a.clone(), b.clone()]);

    // Pinning removes `b` from open tabs while keeping its editor in `kept` and `apart`.
    let editor_b = editor(&state, cx);
    state.update(cx, |state, cx| {
        state.part(&b, cx);
        state.set_pinned(&b, true, cx);
    });
    cx.run_until_parked();
    assert_eq!(tab_ids(&state, cx), vec![a.clone()]);
    state.read_with(cx, |state, _| {
        assert!(!state.prefs.open.contains(&b));
        assert!(state.is_apart(&b), "apart window stays alive when pinned");
        assert_eq!(
            state.kept_api(&b).map(|api| api.entity_id()),
            Some(editor_b.entity_id())
        );
    });
    state.update(cx, |state, cx| state.join(&b, cx));

    // Selecting or opening a pinned API does not put it back into `tabs()`.
    state.update(cx, |state, cx| state.select(&a, cx));
    state.update(cx, |state, cx| state.open_pin(&b, cx));
    assert_eq!(tab_ids(&state, cx), vec![a.clone()]);
    state.update(cx, |state, cx| state.select(&b, cx));
    assert_eq!(tab_ids(&state, cx), vec![a.clone()]);

    // Unpinning the currently open API puts it back into `tabs()`.
    state.update(cx, |state, cx| state.set_pinned(&b, false, cx));
    cx.run_until_parked();
    assert_eq!(tab_ids(&state, cx), vec![a.clone(), b.clone()]);

    // Saved `prefs.open` entries that are pinned are cleaned up on load.
    state.update(cx, |state, cx| state.set_pinned(&a, true, cx));
    cx.run_until_parked();
    storage
        .prefs()
        .set_workspace(
            collection.id.clone(),
            WorkspacePrefs {
                open: vec![a.clone(), b.clone()],
                selected: Some(b.clone()),
                ..Default::default()
            },
        )
        .await
        .expect("prefs");
    let reopened = open(&storage, collection, cx);
    assert_eq!(tab_ids(&reopened, cx), vec![b.clone()]);

    // Parting a pinned API that has never been opened in this session
    // creates its kept editor without disturbing the main window's open API.
    reopened.read_with(cx, |state, _| {
        assert!(state.kept_api(&a).is_none());
        assert_eq!(state.opened(), Some(&b));
    });
    reopened.update(cx, |state, cx| state.part(&a, cx));
    cx.run_until_parked();
    reopened.read_with(cx, |state, _| {
        assert!(state.is_apart(&a));
        assert!(state.kept_api(&a).is_some());
        assert_eq!(state.opened(), Some(&b), "main window keeps its open API");
    });
    reopened.update(cx, |state, cx| state.join(&a, cx));

    // When no tree row is selected and a pin is open, unpinning keeps it open as a tab.
    reopened.update(cx, |state, cx| {
        state.close_all_tabs(cx);
        state.open_pin(&a, cx);
        state.set_pinned(&a, false, cx);
    });
    cx.run_until_parked();
    assert_eq!(tab_ids(&reopened, cx), vec![a.clone()]);
    reopened.read_with(cx, |state, _| assert_eq!(state.opened(), Some(&a)));
}

/// F1: each API opened is a tab beside the one before; a tab shown
/// again has its editor as it was; closing opens the one beside it; the
/// tabs come back with the project, and those of APIs deleted go.
#[gpui_kit::test]
async fn opened_apis_stay_open_as_tabs(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    for name in ["a", "b", "c"] {
        state.update(cx, |state, cx| state.create_api(None, name.into(), cx));
        cx.run_until_parked();
    }
    let (a, b, c) = (find(&state, "a", cx), find(&state, "b", cx), find(&state, "c", cx));
    let tabs = |state: &Entity<WorkspaceState>, cx: &mut TestAppContext| -> Vec<String> {
        state.read_with(cx, |state, _| state.tabs().iter().map(|api| api.name.clone()).collect())
    };
    let opened = |state: &Entity<WorkspaceState>, cx: &mut TestAppContext| {
        state.read_with(cx, |state, _| state.opened().cloned())
    };
    assert_eq!(tabs(&state, cx), ["a", "b", "c"]);

    // Shown again: the same editor, its edits and all.
    state.update(cx, |state, cx| state.select(&a, cx));
    let editor_a = editor(&state, cx);
    editor_a.update(cx, |api, cx| api.set_uri("http://a.test/".into(), cx));
    state.update(cx, |state, cx| state.select(&b, cx));
    state.update(cx, |state, cx| state.select(&a, cx));
    assert_eq!(editor(&state, cx).entity_id(), editor_a.entity_id());

    // Under Stable Top-5, a new fourth tab joins without displacing the first three.
    state.update(cx, |state, cx| state.create_api(None, "d".into(), cx));
    cx.run_until_parked();
    let d = find(&state, "d", cx);
    assert_eq!(tabs(&state, cx), ["a", "b", "c", "d"]);

    // Next and previous, round the ends, without reshuffling the strip.
    state.update(cx, |state, cx| state.step_tab(-1, cx));
    assert_eq!(opened(&state, cx), Some(c.clone()));
    state.update(cx, |state, cx| state.step_tab(2, cx));
    assert_eq!(opened(&state, cx), Some(a.clone()));
    assert_eq!(tabs(&state, cx), ["a", "b", "c", "d"]);

    // Closing the open one opens the one after it, else the one before.
    state.update(cx, |state, cx| state.close_tab(&a, cx));
    assert_eq!(
        (tabs(&state, cx), opened(&state, cx)),
        (vec!["b".into(), "c".into(), "d".into()], Some(b.clone()))
    );
    state.update(cx, |state, cx| state.close_tab(&d, cx));
    assert_eq!(opened(&state, cx), Some(b.clone()), "not the open one");
    state.update(cx, |state, cx| state.select(&c, cx));
    state.update(cx, |state, cx| state.close_tab(&c, cx));
    assert_eq!(
        (tabs(&state, cx), opened(&state, cx)),
        (vec!["b".to_string()], Some(b.clone()))
    );
    // What its editor held is saved as it closes.
    cx.run_until_parked();
    assert_eq!(stored(&storage, &collection, &a).uri, "http://a.test/");

    // They come back with the project.
    let again = open(&storage, collection.clone(), cx);
    assert_eq!(tabs(&again, cx), ["b"]);
    assert_eq!(opened(&again, cx), Some(b.clone()));

    // The others, or all.
    state.update(cx, |state, cx| state.select(&a, cx));
    state.update(cx, |state, cx| state.select(&c, cx));
    assert_eq!(tabs(&state, cx), ["b", "a", "c"]);
    state.update(cx, |state, cx| state.close_other_tabs(&a, cx));
    assert_eq!(
        (tabs(&state, cx), opened(&state, cx)),
        (vec!["a".to_string()], Some(a.clone()))
    );
    state.update(cx, |state, cx| state.close_all_tabs(cx));
    assert!(tabs(&state, cx).is_empty());
    assert!(state.read_with(cx, |state, _| state.api().is_none()), "nothing open");

    // A deleted API's tab goes, and the one beside it opens.
    state.update(cx, |state, cx| state.select(&b, cx));
    state.update(cx, |state, cx| state.select(&c, cx));
    state.update(cx, |state, cx| state.delete(c.clone(), cx));
    cx.run_until_parked();
    assert_eq!((tabs(&state, cx), opened(&state, cx)), (vec!["b".to_string()], Some(b)));
}

/// F7: a tab goes into a window of its own with its editor as it was,
/// is told so, and comes back; closing it ends that.
#[gpui_kit::test]
async fn a_tab_goes_apart_and_comes_back(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    for name in ["a", "b"] {
        state.update(cx, |state, cx| state.create_api(None, name.into(), cx));
        cx.run_until_parked();
    }
    let (a, b) = (find(&state, "a", cx), find(&state, "b", cx));
    let parted = Rc::new(RefCell::new(Vec::new()));
    let told = parted.clone();
    let _subscription = cx.update(|cx| {
        cx.subscribe(&state, move |_, event: &WorkspaceEvent, _| {
            if let WorkspaceEvent::Parted(id) = event {
                told.borrow_mut().push(id.clone());
            }
        })
    });
    state.update(cx, |state, cx| state.select(&a, cx));
    let editor_a = editor(&state, cx);
    // B is open but not shown yet: shown so, it has an editor to take.
    state.update(cx, |state, cx| state.part(&b, cx));
    state.update(cx, |state, cx| state.part(&a, cx));
    cx.run_until_parked();
    assert_eq!(*parted.borrow(), [b.clone(), a.clone()]);
    state.read_with(cx, |state, _| {
        assert!(state.is_apart(&a) && state.is_apart(&b));
        assert_eq!(
            state.kept_api(&a).map(|api| api.entity_id()),
            Some(editor_a.entity_id()),
            "the editor it had"
        );
    });
    state.update(cx, |state, cx| state.join(&a, cx));
    state.update(cx, |state, cx| state.close_tab(&b, cx));
    state.read_with(cx, |state, _| {
        assert!(!state.is_apart(&a), "back");
        assert!(!state.is_apart(&b) && state.kept_api(&b).is_none(), "closed");
    });
    // Not an open tab: nothing.
    state.update(cx, |state, cx| state.part(&b, cx));
    assert_eq!(parted.borrow().len(), 2);
}

/// F1: past `MAX_TABS`, the tab shown longest ago closes.
#[gpui_kit::test]
async fn past_the_limit_the_tab_shown_longest_ago_closes(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection, cx);
    for at in 0..MAX_TABS {
        state.update(cx, |state, cx| state.create_api(None, format!("api {at}"), cx));
        cx.run_until_parked();
    }
    // The first shown again: the second is the one shown longest ago.
    let first = find(&state, "api 0", cx);
    state.update(cx, |state, cx| state.select(&first, cx));
    state.update(cx, |state, cx| state.create_api(None, "one more".into(), cx));
    cx.run_until_parked();
    let names: Vec<String> = state.read_with(cx, |state, _| state.tabs().iter().map(|api| api.name.clone()).collect());
    assert_eq!(names.len(), MAX_TABS);
    assert!(!names.contains(&"api 1".to_string()), "{names:?}");
    assert!(names.contains(&"api 0".to_string()) && names.contains(&"one more".to_string()));
}

/// A document that still carries pins (the old place) is copied onto
/// this machine and then stored without them. An empty list here is the
/// reader's, and is not filled back in from that document.
#[gpui_kit::test]
async fn pins_in_the_document_move_onto_this_machine(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let api = storage
        .tree()
        .create_api(collection.id.clone(), None, "login".into())
        .await
        .expect("an API")
        .item
        .id;
    storage
        .prefs()
        .set_workspace(
            collection.id.clone(),
            WorkspacePrefs {
                pinned: vec![api.clone()],
                ..Default::default()
            },
        )
        .await
        .expect("prefs");

    let state = open(&storage, collection.clone(), cx);
    state.read_with(cx, |state, _| assert_eq!(state.pinned().len(), 1));
    let kept = storage.prefs().workspace(collection.id.clone()).await.expect("prefs");
    assert!(kept.pinned.is_empty());
    assert_eq!(crate::pins_local::get("", &collection.id), Some(vec![api.clone()]));

    state.update(cx, |state, cx| state.set_pinned(&api, false, cx));
    cx.run_until_parked();
    storage
        .prefs()
        .set_workspace(
            collection.id.clone(),
            WorkspacePrefs {
                pinned: vec![api.clone()],
                ..Default::default()
            },
        )
        .await
        .expect("the old pins");
    let again = open(&storage, collection, cx);
    again.read_with(cx, |state, _| assert!(state.pinned().is_empty()));
}

#[gpui_kit::test]
async fn move_tab_and_move_pin_reorder_and_persist(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let mut ids = Vec::new();
    for name in ["a", "b", "c"] {
        let api = storage
            .tree()
            .create_api(collection.id.clone(), None, name.into())
            .await
            .expect("api")
            .item
            .id;
        ids.push(api);
    }
    let state = open(&storage, collection.clone(), cx);
    state.update(cx, |state, cx| {
        state.select(&ids[0], cx);
        state.select(&ids[1], cx);
        state.select(&ids[2], cx);
    });
    cx.run_until_parked();

    let (a, c) = (ids[0].clone(), ids[2].clone());
    state.update(cx, |state, cx| state.move_tab(&a, &c, true, cx));
    cx.run_until_parked();
    state.read_with(cx, |state, _| {
        let order: Vec<_> = state.tabs().into_iter().map(|tab| tab.id).collect();
        assert_eq!(order, vec![ids[1].clone(), ids[2].clone(), ids[0].clone()]);
    });
    let prefs = storage.prefs().workspace(collection.id.clone()).await.expect("prefs");
    assert_eq!(prefs.open, vec![ids[1].clone(), ids[2].clone(), ids[0].clone()]);

    state.update(cx, |state, cx| {
        state.set_pinned(&ids[0], true, cx);
        state.set_pinned(&ids[1], true, cx);
        state.set_pinned(&ids[2], true, cx);
    });
    state.update(cx, |state, cx| state.move_pin(&c, &a, false, cx));
    cx.run_until_parked();
    state.read_with(cx, |state, _| {
        let order: Vec<_> = state.pinned().into_iter().map(|api| api.id.clone()).collect();
        assert_eq!(order, vec![ids[2].clone(), ids[0].clone(), ids[1].clone()]);
    });
    assert_eq!(
        crate::pins_local::get("", &collection.id),
        Some(vec![ids[2].clone(), ids[0].clone(), ids[1].clone()])
    );
}

#[gpui_kit::test]
async fn the_tab_is_kept_per_api(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    state.update(cx, |state, cx| state.create_api(None, "a".into(), cx));
    cx.run_until_parked();
    let tab = |state: &Entity<WorkspaceState>, cx: &mut TestAppContext| {
        let api = editor(state, cx);
        state.read_with(cx, |state, cx| state.tab(&api, cx))
    };
    assert_eq!(tab(&state, cx), RequestTab::Query);
    let a = editor(&state, cx);
    state.update(cx, |state, cx| state.set_tab(&a, RequestTab::Auth, cx));
    cx.run_until_parked();
    let again = open(&storage, collection.clone(), cx);
    assert_eq!(tab(&again, cx), RequestTab::Auth);

    // F4.12: another method opens on its default tab.
    a.update(cx, |api, cx| api.set_method(HttpMethod::Post, cx));
    cx.run_until_parked();
    assert_eq!(tab(&state, cx), RequestTab::Body);
    let again = open(&storage, collection, cx);
    assert_eq!(tab(&again, cx), RequestTab::Body);

    // BUG-4: with `b` opened, `a`'s own tab is still `a`'s — as its
    // editor in a window of its own shows it — and picking one for `a`
    // leaves `b`'s alone.
    state.update(cx, |state, cx| state.create_api(None, "b".into(), cx));
    cx.run_until_parked();
    let b = editor(&state, cx);
    assert_ne!(a.entity_id(), b.entity_id());
    state.update(cx, |state, cx| state.set_tab(&a, RequestTab::Headers, cx));
    assert_eq!(state.read_with(cx, |state, cx| state.tab(&a, cx)), RequestTab::Headers);
    assert_eq!(state.read_with(cx, |state, cx| state.tab(&b, cx)), RequestTab::Query);
}

#[gpui_kit::test]
async fn stable_top5_frecency_keeps_top5_order_promotes_sixth_and_retains_history(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    for name in ["a", "b", "c", "d", "e", "f"] {
        state.update(cx, |state, cx| state.create_api(None, name.into(), cx));
        cx.run_until_parked();
    }
    let ids: Vec<ItemId> = ["a", "b", "c", "d", "e", "f"]
        .iter()
        .map(|name| find(&state, name, cx))
        .collect();
    let (a, _b, c, d, e, f) = (&ids[0], &ids[1], &ids[2], &ids[3], &ids[4], &ids[5]);
    let tab_names = |state: &Entity<WorkspaceState>, cx: &mut TestAppContext| -> Vec<String> {
        state.read_with(cx, |state, _| state.tabs().into_iter().map(|tab| tab.name).collect())
    };
    assert_eq!(tab_names(&state, cx), ["a", "b", "c", "d", "e", "f"]);

    // Boosting `a`, `c`, `d`, `e` leaves `b` strictly weakest in Top-5 while
    // keeping all Top-5 positions completely frozen.
    state.update(cx, |state, cx| {
        state.record_tab_send(a, cx);
        state.record_tab_send(d, cx);
        state.record_tab_send(c, cx);
        state.record_tab_send(c, cx);
        state.record_tab_send(e, cx);
        state.record_tab_send(e, cx);
    });
    assert_eq!(tab_names(&state, cx), ["a", "b", "c", "d", "e", "f"]);

    // Switching to `f` via `select_tab` updates usage without jumping position.
    state.update(cx, |state, cx| state.select_tab(f, cx));
    assert_eq!(tab_names(&state, cx), ["a", "b", "c", "d", "e", "f"]);

    // Sending `f` until it outscores weakest Top-5 (`b`, score 1.0) promotes `f`
    // to slot #5 and demotes `b` to #6.
    state.update(cx, |state, cx| state.record_tab_send(f, cx));
    assert_eq!(tab_names(&state, cx), ["a", "c", "d", "e", "f", "b"]);

    // Closing a tab preserves its recorded Frecency history for reopening.
    state.update(cx, |state, cx| state.close_tab(f, cx));
    state.read_with(cx, |state, _| assert!(state.prefs.tab_usage.contains_key(f)));
    cx.run_until_parked();

    // Reopening the project keeps Frecency order.
    let reopened = open(&storage, collection, cx);
    assert_eq!(tab_names(&reopened, cx), ["a", "c", "d", "e", "b"]);
    reopened.update(cx, |state, cx| state.select(f, cx));
    assert_eq!(tab_names(&reopened, cx), ["a", "c", "d", "e", "f", "b"]);
}

#[gpui_kit::test]
async fn close_right_tabs_closes_trailing_tabs_and_preserves_usage(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection, cx);
    for name in ["a", "b", "c", "d"] {
        state.update(cx, |state, cx| state.create_api(None, name.into(), cx));
        cx.run_until_parked();
    }
    let b = find(&state, "b", cx);
    let d = find(&state, "d", cx);
    // Currently opened is `d` (to the right of `b`).
    assert_eq!(state.read_with(cx, |state, _| state.opened().cloned()), Some(d.clone()));

    state.update(cx, |state, cx| state.close_right_tabs(&b, cx));
    let names: Vec<String> = state.read_with(cx, |state, _| state.tabs().into_iter().map(|t| t.name).collect());
    assert_eq!(names, ["a", "b"]);
    assert_eq!(state.read_with(cx, |state, _| state.opened().cloned()), Some(b));
    state.read_with(cx, |state, _| assert!(state.prefs.tab_usage.contains_key(&d)));
}
