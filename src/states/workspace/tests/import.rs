use super::super::*;
use super::helpers::*;
use crate::states::Load;
use cyberapi_core::auth::Auth;
use cyberapi_core::import::{ImportBundle, Lost};
use cyberapi_core::model::{ImportSource, VariableCategory};
use gpui_kit::AppContext as _;
use std::sync::Arc;

use cyberapi_core::model::HttpMethod;
use cyberapi_store::{MemoryStore, NewVariable};
use gpui_kit::TestAppContext;

#[gpui_kit::test]
async fn a_new_api_is_selected_inside_its_opened_folder(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection, cx);
    state.update(cx, |state, cx| state.create_folder(None, "users".into(), cx));
    cx.run_until_parked();
    let users = find(&state, "users", cx);
    state.update(cx, |state, cx| {
        state.create_api(Some(users.clone()), "login".into(), cx)
    });
    cx.run_until_parked();

    assert_eq!(row_names(&state, cx), ["users", "  login"]);
    let login = find(&state, "login", cx);
    state.read_with(cx, |state, _| {
        assert_eq!(state.selected(), Some(&login));
        assert_eq!(state.opened_api().map(|api| api.name.as_str()), Some("login"));
    });
    // Its editor asks once whether it is new (the URI takes the keys).
    state.update(cx, |state, _| {
        assert!(state.take_created(&login));
        assert!(!state.take_created(&login));
    });
}

/// F10.5: a pasted cURL command is an API in its folder, opened.
#[gpui_kit::test]
async fn a_pasted_curl_command_is_opened_in_its_folder(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection, cx);
    state.update(cx, |state, cx| state.create_folder(None, "users".into(), cx));
    cx.run_until_parked();
    let users = find(&state, "users", cx);
    let bundle =
        cyberapi_core::import::curl_command("curl -X PUT 'https://a.test/v1/users/login?x=1'").expect("a command");
    state.update(cx, |state, cx| state.import(Some(users.clone()), bundle, cx));
    cx.run_until_parked();

    assert_eq!(row_names(&state, cx), ["users", "  login"]);
    let login = find(&state, "login", cx);
    state.read_with(cx, |state, _| {
        assert_eq!(state.selected(), Some(&login));
        assert_eq!(state.selected_folder(), Some(users.clone()), "the next goes beside it");
        let request = &state.opened_api().expect("opened").request;
        assert_eq!(
            (request.method, request.uri.as_str()),
            (HttpMethod::Put, "https://a.test/v1/users/login")
        );
    });
}

/// #65: a project made from an import takes it in once its tree has
/// loaded — given before, it waits; given after, it goes in at once.
#[gpui_kit::test]
async fn an_import_given_while_loading_waits_for_the_tree(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let bundle = cyberapi_core::import::parse(
        r#"{"info": {"name": "Shop"}, "item": [{"name": "orders", "item": [
            {"name": "list", "request": {"method": "GET", "url": "https://a.test/orders"}}
        ]}]}"#,
    )
    .expect("a collection");
    let state = cx.new(|cx| WorkspaceState::new(sender(&storage, true), collection.clone(), cx));
    state.update(cx, |state, cx| {
        assert_ne!(state.load, Load::Loaded, "still loading");
        state.import_when_loaded(Arc::new(bundle.clone()), cx);
    });
    cx.run_until_parked();
    assert_eq!(row_names(&state, cx), ["orders"]);
    find(&state, "list", cx);

    let other = open(&storage, project(&storage).await, cx);
    other.update(cx, |state, cx| state.import_when_loaded(Arc::new(bundle), cx));
    cx.run_until_parked();
    assert_eq!(row_names(&other, cx), ["orders"]);
    find(&other, "list", cx);
    // Once: loading again reads what was written, not a second import.
    state.update(cx, |state, cx| state.reload(cx));
    cx.run_until_parked();
    assert_eq!(row_names(&state, cx), ["orders"]);
}

/// B4: an import's auth becomes the project's when it has none, and its
/// named environments are made, or given what they lack.
#[gpui_kit::test]
async fn an_import_brings_its_auth_and_named_environments(cx: &mut TestAppContext) {
    use cyberapi_core::import::ImportEnvironment;
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let staging = storage
        .variables()
        .create_environment(collection.id.clone(), "Staging".into())
        .await
        .expect("an environment");
    storage
        .variables()
        .create(NewVariable {
            collection: collection.id.clone(),
            category: VariableCategory::Environment,
            name: "host".into(),
            value: "https://mine.test".into(),
            enabled: true,
            environment: Some(staging.id.clone()),
        })
        .await
        .expect("a variable");
    let state = open(&storage, collection.clone(), cx);
    cx.run_until_parked();
    let bundle = |auth| ImportBundle {
        auth,
        environments: vec![
            ImportEnvironment {
                name: "staging".into(),
                variables: vec![
                    ("host".into(), "https://theirs.test".into()),
                    ("token".into(), "t".into()),
                ],
                ..Default::default()
            },
            ImportEnvironment {
                name: "dev".into(),
                variables: vec![("host".into(), "http://localhost".into())],
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    state.update(cx, |state, cx| {
        state.import(
            None,
            bundle(Auth::Bearer {
                token: "{{token}}".into(),
            }),
            cx,
        )
    });
    cx.run_until_parked();
    state.read_with(cx, |state, _| {
        assert_eq!(
            state.project_settings().auth,
            Auth::Bearer {
                token: "{{token}}".into()
            }
        );
        let names: Vec<&str> = state.named_environments().iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            ["Staging", "dev"],
            "the one of the same name, in any case, is the project's"
        );
    });
    let variables = storage
        .variables()
        .list(collection.id.clone(), VariableCategory::Environment)
        .await
        .expect("variables");
    let in_staging: Vec<(&str, &str)> = variables
        .iter()
        .filter(|variable| variable.environment.as_ref() == Some(&staging.id))
        .map(|variable| (variable.name.as_str(), variable.value.as_str()))
        .collect();
    assert_eq!(
        in_staging,
        [("host", "https://mine.test"), ("token", "t")],
        "only what it lacks"
    );

    // The project's own auth stays.
    state.update(cx, |state, cx| {
        state.import(None, bundle(Auth::Bearer { token: "other".into() }), cx)
    });
    cx.run_until_parked();
    state.read_with(cx, |state, _| {
        assert_eq!(
            state.project_settings().auth,
            Auth::Bearer {
                token: "{{token}}".into()
            }
        );
        assert_eq!(state.named_environments().len(), 2, "made once");
    });
}

/// B3: imported again, an API the project has is left or updated, not
/// added twice; what is new goes into the folder of the same name; an
/// environment variable it has is not added twice.
#[gpui_kit::test]
async fn an_import_again_adds_only_what_is_new(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    let parse = |text: &str| cyberapi_core::import::parse(text).expect("a collection");
    let first = parse(
        r#"{"info": {"name": "Shop"}, "variable": [{"key": "host", "value": "https://a.test"}],
            "item": [{"name": "orders", "item": [
                {"name": "list", "request": {"method": "GET", "url": "{{host}}/orders"}}
            ]}]}"#,
    );
    let second = parse(
        r#"{"info": {"name": "Shop"}, "variable": [{"key": "host", "value": "https://a.test"}],
            "item": [{"name": "orders", "item": [
                {"name": "list", "request": {"method": "GET", "url": "{{host}}/orders?page=1",
                    "header": [{"key": "X-New", "value": "1"}]}},
                {"name": "make", "request": {"method": "POST", "url": "{{host}}/orders"}}
            ]}]}"#,
    );
    state.update(cx, |state, cx| state.import(None, first, cx));
    cx.run_until_parked();
    let apis = |cx: &mut TestAppContext| -> Vec<(String, String)> {
        state.read_with(cx, |state, _| {
            let mut apis: Vec<(String, String)> = state
                .tree_data()
                .apis
                .iter()
                .map(|api| (api.name.clone(), api.request.uri.clone()))
                .collect();
            apis.sort();
            apis
        })
    };

    state.update(cx, |state, cx| state.import_again(None, second.clone(), false, cx));
    cx.run_until_parked();
    assert_eq!(
        apis(cx),
        [
            ("list".to_string(), "{{host}}/orders".to_string()),
            ("make".to_string(), "{{host}}/orders".to_string())
        ],
        "the one it had left as it was"
    );
    let orders = find(&state, "orders", cx);
    let in_orders = state.read_with(cx, |state, _| {
        state
            .tree_data()
            .folders
            .iter()
            .filter(|folder| folder.name == "orders")
            .map(|folder| folder.children.len())
            .collect::<Vec<_>>()
    });
    assert_eq!(in_orders, [2], "into the folder it had, not a second one");
    let hosts = storage
        .variables()
        .list(collection.id.clone(), VariableCategory::Environment)
        .await
        .expect("variables");
    assert_eq!(hosts.iter().filter(|variable| variable.name == "host").count(), 1);

    state.update(cx, |state, cx| state.import_again(Some(orders), second, true, cx));
    cx.run_until_parked();
    assert_eq!(apis(cx).len(), 2, "nothing added");
    // Updated, as written: the query the import splits off the address,
    // its header.
    let kept = storage.tree().load(collection.id.clone()).await.expect("the tree");
    let list = kept.apis.iter().find(|api| api.name == "list").expect("list");
    assert_eq!(list.request.query[0].key, "page");
    assert_eq!(list.request.headers[0].key, "X-New");
}

/// B7: an import fetched from an address keeps it as the project's
/// source, with the folder it went into; syncing from it updates what
/// the project has, adds what is new there, removes nothing; forgotten,
/// the project keeps no source.
#[gpui_kit::test]
async fn a_project_syncs_from_the_address_it_was_imported_from(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    state.update(cx, |state, cx| state.create_folder(None, "spec".into(), cx));
    cx.run_until_parked();
    let spec = find(&state, "spec", cx);
    let parse = |text: &str| cyberapi_core::import::parse(text).expect("a collection");
    let url = "https://api.test/openapi.json".to_string();
    let mut first = parse(
        r#"{"info": {"name": "Shop"}, "item": [
            {"name": "list", "request": {"method": "GET", "url": "{{host}}/orders"}},
            {"name": "drop", "request": {"method": "DELETE", "url": "{{host}}/orders/:id"}}
        ]}"#,
    );
    first.source = Some(url.clone());
    state.update(cx, |state, cx| state.import(Some(spec.clone()), first, cx));
    cx.run_until_parked();
    let kept = storage.tree().load(collection.id.clone()).await.expect("the tree");
    assert_eq!(
        kept.settings.source,
        Some(ImportSource {
            url: url.clone(),
            folder: Some(spec.clone()),
            auto_sync_minutes: None,
        }),
        "kept, with the folder it went into"
    );

    let second = parse(
        r#"{"info": {"name": "Shop"}, "item": [
            {"name": "list", "request": {"method": "GET", "url": "{{host}}/orders?page=1"}},
            {"name": "make", "request": {"method": "POST", "url": "{{host}}/orders"}}
        ]}"#,
    );
    state.update(cx, |state, cx| state.sync_from_source(url.clone(), second, cx));
    cx.run_until_parked();
    let kept = storage.tree().load(collection.id.clone()).await.expect("the tree");
    let mut apis: Vec<(&str, &str)> = kept
        .apis
        .iter()
        .map(|api| (api.name.as_str(), api.request.uri.as_str()))
        .collect();
    apis.sort();
    assert_eq!(
        apis,
        [
            ("drop", "{{host}}/orders/:id"),
            ("list", "{{host}}/orders"),
            ("make", "{{host}}/orders"),
        ],
        "updated (the query split off), added, the one the source lacks left"
    );
    let in_spec = kept.folders.iter().find(|folder| folder.id == spec).expect("spec");
    assert_eq!(in_spec.children.len(), 3, "what is new goes where the source's went");

    // Q-3: the same address imported again, into the top level: the
    // source keeps its folder.
    let mut again = parse(
        r#"{"info": {"name": "Shop"}, "item": [{"name": "list", "request": {"method": "GET", "url": "{{host}}/orders"}}]}"#,
    );
    again.source = Some(url.clone());
    state.update(cx, |state, cx| state.import(None, again, cx));
    cx.run_until_parked();
    let kept = storage.tree().load(collection.id.clone()).await.expect("the tree");
    assert_eq!(
        kept.settings.source.and_then(|source| source.folder),
        Some(spec.clone())
    );
    // Another address goes where it was imported.
    let mut other = parse(
        r#"{"info": {"name": "Shop"}, "item": [{"name": "list", "request": {"method": "GET", "url": "{{host}}/orders"}}]}"#,
    );
    other.source = Some("https://api.test/v2.json".into());
    state.update(cx, |state, cx| state.import(None, other, cx));
    cx.run_until_parked();
    let kept = storage.tree().load(collection.id.clone()).await.expect("the tree");
    assert_eq!(
        kept.settings.source,
        Some(ImportSource {
            url: "https://api.test/v2.json".into(),
            folder: None,
            auto_sync_minutes: None,
        })
    );

    state.update(cx, |state, cx| state.forget_source(cx));
    cx.run_until_parked();
    let kept = storage.tree().load(collection.id.clone()).await.expect("the tree");
    assert_eq!(kept.settings.source, None);
}

/// B9: each folder can bind and sync its own source URL independently,
/// without colliding with sibling folders at the same path.
#[gpui_kit::test]
async fn a_folder_syncs_from_its_own_source(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    for name in ["users", "orders"] {
        state.update(cx, |state, cx| state.create_folder(None, name.into(), cx));
        cx.run_until_parked();
    }
    let users = find(&state, "users", cx);
    let orders = find(&state, "orders", cx);
    let parse = |text: &str| cyberapi_core::import::parse(text).expect("a collection");

    let mut users_v1 = parse(
        r#"{"info": {"name": "Users"}, "item": [
            {"name": "health", "request": {"method": "GET", "url": "{{users}}/health"}}
        ]}"#,
    );
    users_v1.folder_source = Some("https://users.test/openapi.json".into());
    state.update(cx, |state, cx| state.import(Some(users.clone()), users_v1, cx));
    cx.run_until_parked();

    let orders_v1 = parse(
        r#"{"info": {"name": "Orders"}, "item": [
            {"name": "health", "request": {"method": "GET", "url": "{{orders}}/health"}},
            {"name": "list", "request": {"method": "GET", "url": "{{orders}}/orders"}}
        ]}"#,
    );
    state.update(cx, |state, cx| {
        state.sync_folder_source(orders.clone(), "https://orders.test/openapi.json".into(), orders_v1, cx);
    });
    cx.run_until_parked();

    let kept = storage.tree().load(collection.id.clone()).await.expect("the tree");
    assert_eq!(kept.settings.source, None, "project source stays untouched");
    let users_folder = kept.folders.iter().find(|f| f.id == users).expect("users");
    let orders_folder = kept.folders.iter().find(|f| f.id == orders).expect("orders");
    assert_eq!(
        users_folder.settings.source.as_deref(),
        Some("https://users.test/openapi.json")
    );
    assert_eq!(
        orders_folder.settings.source.as_deref(),
        Some("https://orders.test/openapi.json")
    );
    assert_eq!(users_folder.children.len(), 1);
    assert_eq!(orders_folder.children.len(), 2, "orders gets its own /health");

    state.update(cx, |state, cx| state.forget_folder_source(orders.clone(), cx));
    cx.run_until_parked();
    let kept = storage.tree().load(collection.id.clone()).await.expect("the tree");
    let orders_folder = kept.folders.iter().find(|f| f.id == orders).expect("orders");
    assert_eq!(orders_folder.settings.source, None);
}

/// M1: importing, re-importing (including a zero-change merge), and manual
/// source sync emit `WorkspaceEvent::Imported` with the bundle's `lost` list.
#[gpui_kit::test]
async fn import_events_carry_lost_items(cx: &mut TestAppContext) {
    use cyberapi_core::import::LostKind;

    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection, cx);

    let seen: std::rc::Rc<std::cell::RefCell<Vec<Vec<Lost>>>> = std::rc::Rc::default();
    let seen_ref = seen.clone();
    cx.update(|cx| {
        cx.subscribe(&state, move |_, event, _| {
            if let WorkspaceEvent::Imported { lost, .. } = event {
                seen_ref.borrow_mut().push((**lost).clone());
            }
        })
        .detach();
    });

    let clean = cyberapi_core::import::parse(
        r#"{"info": {"name": "Shop"}, "item": [{"name": "ping", "request": {"method": "GET", "url": "https://a.test/ping"}}]}"#,
    )
    .expect("clean");
    state.update(cx, |state, cx| state.import(None, clean.clone(), cx));
    cx.run_until_parked();

    let with_lost = cyberapi_core::import::parse(
        r#"{"info": {"name": "Shop"}, "item": [
            {"name": "ping", "event": [{"listen": "test", "script": {"exec": ["pm.sendRequest('https://other.test');"]}}],
             "request": {"method": "GET", "url": "https://a.test/ping?x={{$customUnknown}}"}}
        ]}"#,
    )
    .expect("with lost");
    state.update(cx, |state, cx| state.import_again(None, with_lost.clone(), false, cx));
    cx.run_until_parked();

    state.update(cx, |state, cx| {
        state.sync_from_source("https://a.test/col.json".into(), with_lost, cx);
    });
    cx.run_until_parked();

    let seen = seen.borrow();
    assert_eq!(seen.len(), 3);
    assert!(seen[0].is_empty());
    assert_eq!(seen[1].len(), 2);
    assert!(matches!(&seen[1][0].kind, LostKind::Script { .. }));
    assert!(matches!(&seen[1][1].kind, LostKind::Template { expr } if expr == "{{$customUnknown}}"));
    assert_eq!(seen[2], seen[1]);
}
