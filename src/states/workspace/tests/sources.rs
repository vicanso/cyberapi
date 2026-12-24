use super::helpers::*;
use crate::states::AppStore;
use cyberapi_core::model::{FolderSettings, ImportSource, ProjectSettings};
use std::sync::Arc;

use cyberapi_core::model::{HttpMethod, HttpRequest};
use cyberapi_store::MemoryStore;
use gpui_kit::TestAppContext;

/// B10: bound sources are only polled when opted in on this device, stay
/// read-only (never pushing `collection.revision`), match hand-built APIs
/// by method + path, and stop if another editor changes the URL (Q-1).
#[gpui_kit::test]
async fn opted_in_sources_are_polled_read_only_and_match_field_docs(cx: &mut TestAppContext) {
    struct CannedEngine {
        calls: Arc<std::sync::atomic::AtomicUsize>,
        spec: String,
    }
    impl cyberapi_http::HttpEngine for CannedEngine {
        fn send(&self, _: cyberapi_http::PreparedRequest) -> cyberapi_http::SendFuture {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let body = self.spec.as_bytes().to_vec();
            Box::pin(async move {
                Ok(cyberapi_core::response::Exchange {
                    status: 200,
                    body,
                    ..Default::default()
                })
            })
        }
    }

    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let folder = storage
        .tree()
        .create_folder(collection.id.clone(), None, "orders".into())
        .await
        .expect("folder")
        .item
        .id;
    storage
        .tree()
        .set_folder_settings(
            collection.id.clone(),
            folder.clone(),
            FolderSettings {
                source: Some("https://orders.test/openapi.json".into()),
                ..Default::default()
            },
        )
        .await
        .expect("folder source");
    let hand_api = storage
        .tree()
        .create_api(collection.id.clone(), Some(folder.clone()), "createOrder".into())
        .await
        .expect("api")
        .item
        .id;
    let hand_req = HttpRequest {
        method: HttpMethod::Post,
        uri: "{{HOST}}/v1/orders".into(),
        content_type: cyberapi_core::model::ContentType::Json,
        body: r#"{"sku": "book"}"#.into(),
        ..Default::default()
    };
    storage
        .tree()
        .save_request(collection.id.clone(), hand_api.clone(), hand_req.clone())
        .await
        .expect("save request");

    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let spec = r#"{"openapi": "3.0.3", "paths": {"/v1/orders": {"post": {
        "parameters": [{"name": "dryRun", "in": "query", "description": "Check only"}],
        "requestBody": {"content": {"application/json": {"schema": {
            "type": "object",
            "required": ["sku"],
            "properties": {"sku": {"type": "string", "description": "Item SKU"}}
        }}}},
        "responses": {"200": {"description": "OK", "content": {"application/json": {"schema": {
            "type": "object",
            "properties": {"orderId": {"type": "string", "description": "Created order ULID"}}
        }}}}}
    }}}}"#
        .to_string();
    let engine = Arc::new(CannedEngine {
        calls: calls.clone(),
        spec,
    });
    let storage_for_app = storage.clone();
    cx.update(|cx| {
        gpui_kit::init(cx);
        AppStore::init(
            storage_for_app,
            engine,
            cyberapi_core::prefs::AppPrefs::default(),
            crate::Extras::default(),
            cx,
        );
    });

    let rev_before = storage
        .collections()
        .get(collection.id.clone())
        .await
        .expect("collection")
        .revision;

    // Without opt-in, opening the project never fetches the bound URL.
    let state = open(&storage, collection.clone(), cx);
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 0);

    // Opting in fetches immediately (read-only) and matches the hand-built API.
    state.update(cx, |state, cx| {
        state.set_auto_fetch_source("https://orders.test/openapi.json".into(), true, cx);
    });
    cx.run_until_parked();
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);

    let rev_after = storage
        .collections()
        .get(collection.id.clone())
        .await
        .expect("collection")
        .revision;
    assert_eq!(rev_after, rev_before, "read-only poll never bumps project revision");

    state.read_with(cx, |state, _| {
        let matched = state
            .matched_source_request(&hand_api, &hand_req)
            .expect("matched by method + path");
        assert_eq!(matched.query[0].description, "Check only");
        assert!(
            matched
                .request_schema
                .as_deref()
                .is_some_and(|s| s.contains("Item SKU"))
        );
        assert!(matched.assertions[0].expected.contains("Created order ULID"));
        assert_eq!(state.source_updates(Some(&folder)), Some((0, 1)));
    });

    // If another editor changes the folder source URL, the new URL is NOT
    // auto-fetched because it is not in this reader's auto_fetch_sources.
    state.update(cx, |state, cx| {
        state.set_folder_source(folder.clone(), Some("http://10.0.0.9/openapi.json".into()), cx);
    });
    cx.run_until_parked();
    state.update(cx, |state, cx| state.refresh_opted_in_sources(cx));
    cx.run_until_parked();
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "changed URL is never fetched without explicit opt-in"
    );
}

/// B10: periodic auto-sync automatically merges new and updated APIs from
/// an opted-in source at the configured interval, preserves reader values
/// and open-tab edits, never deletes missing APIs, writes nothing when
/// upstream is unchanged, and stops if the source URL is changed.
#[gpui_kit::test]
async fn periodic_auto_sync_merges_updates_and_respects_interval_without_redundant_writes(cx: &mut TestAppContext) {
    struct DynamicEngine {
        calls: Arc<std::sync::atomic::AtomicUsize>,
        spec: Arc<std::sync::Mutex<String>>,
    }
    impl cyberapi_http::HttpEngine for DynamicEngine {
        fn send(&self, _: cyberapi_http::PreparedRequest) -> cyberapi_http::SendFuture {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let body = self.spec.lock().expect("spec").as_bytes().to_vec();
            Box::pin(async move {
                Ok(cyberapi_core::response::Exchange {
                    status: 200,
                    body,
                    ..Default::default()
                })
            })
        }
    }

    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    storage
        .tree()
        .set_project_settings(
            collection.id.clone(),
            ProjectSettings {
                source: Some(ImportSource {
                    url: "https://api.test/openapi.json".into(),
                    folder: None,
                    auto_sync_minutes: None,
                }),
                ..Default::default()
            },
        )
        .await
        .expect("project source");

    let order_api = storage
        .tree()
        .create_api(collection.id.clone(), None, "createOrder".into())
        .await
        .expect("order api")
        .item
        .id;
    let initial_order_req = HttpRequest {
        method: HttpMethod::Post,
        uri: "{{HOST}}/v1/orders".into(),
        query: vec![cyberapi_core::model::KvParam {
            key: "dryRun".into(),
            value: "true".into(),
            description: "Custom reader note".into(),
            enabled: false,
            ..Default::default()
        }],
        content_type: cyberapi_core::model::ContentType::Json,
        body: r#"{"sku": "book"}"#.into(),
        ..Default::default()
    };
    storage
        .tree()
        .save_request(collection.id.clone(), order_api.clone(), initial_order_req)
        .await
        .expect("save order api");

    let legacy_api = storage
        .tree()
        .create_api(collection.id.clone(), None, "legacyPing".into())
        .await
        .expect("legacy api")
        .item
        .id;
    storage
        .tree()
        .save_request(
            collection.id.clone(),
            legacy_api.clone(),
            HttpRequest {
                method: HttpMethod::Get,
                uri: "{{HOST}}/v1/ping".into(),
                ..Default::default()
            },
        )
        .await
        .expect("save legacy api");

    let spec_v1 = r#"{"openapi": "3.0.3", "paths": {
        "/v1/orders": {"post": {
            "parameters": [
                {"name": "dryRun", "in": "query", "description": "Upstream dry run"},
                {"name": "region", "in": "query", "description": "Target region"}
            ],
            "requestBody": {"content": {"application/json": {"schema": {
                "type": "object",
                "required": ["sku"],
                "properties": {
                    "sku": {"type": "string", "description": "Item SKU"},
                    "qty": {"type": "integer", "description": "Quantity"}
                }
            }}}}
        }},
        "/v1/orders/{id}": {"get": {
            "summary": "Get order"
        }}
    }}"#
    .to_string();

    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let spec = Arc::new(std::sync::Mutex::new(spec_v1));
    let engine = Arc::new(DynamicEngine {
        calls: calls.clone(),
        spec: spec.clone(),
    });
    let storage_for_app = storage.clone();
    cx.update(|cx| {
        gpui_kit::init(cx);
        AppStore::init(
            storage_for_app,
            engine,
            cyberapi_core::prefs::AppPrefs::default(),
            crate::Extras::default(),
            cx,
        );
    });

    let state = open(&storage, collection.clone(), cx);
    // The request loads when the tab opens. The edit waits until it has.
    state.update(cx, |state, cx| state.select(&order_api, cx));
    cx.run_until_parked();
    state.update(cx, |state, cx| {
        if let Some(api) = state.api().cloned() {
            api.update(cx, |api, cx| {
                api.set_body(r#"{"sku": "magazine"}"#.into(), cx);
            });
        }
    });

    // Opt in to periodic auto-sync with a 5-minute interval.
    state.update(cx, |state, cx| {
        state.set_auto_sync_source("https://api.test/openapi.json".into(), true, 5, cx);
    });
    cx.run_until_parked();
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);

    state.read_with(cx, |state, cx| {
        assert!(state.auto_syncs_source("https://api.test/openapi.json"));
        assert_eq!(state.source_sync_interval("https://api.test/openapi.json"), 5);
        assert_eq!(
            state.tree_data().apis.len(),
            3,
            "existing 2 APIs (legacyPing kept) + 1 newly added GET /v1/orders/{{id}}"
        );
        let updated_order = state
            .tree_data()
            .apis
            .iter()
            .find(|a| a.id == order_api)
            .expect("order api");
        assert_eq!(updated_order.request.query.len(), 2);
        assert_eq!(updated_order.request.query[0].key, "dryRun");
        assert_eq!(updated_order.request.query[0].value, "true", "reader value preserved");
        assert!(updated_order.request.query[0].enabled, "the document's switch");
        assert_eq!(updated_order.request.query[0].description, "Upstream dry run");
        assert_eq!(updated_order.name, "POST /v1/orders");
        assert_eq!(updated_order.request.query[1].key, "region");
        assert!(
            updated_order.request.body.contains("magazine") && updated_order.request.body.contains("qty"),
            "unsaved open-tab body value preserved and new schema field merged: {}",
            updated_order.request.body
        );
        let open_api = state.api().expect("open tab").read(cx);
        assert_eq!(open_api.request().query.len(), 2);
        assert!(open_api.request().body.contains("magazine"));
    });

    let rev_after_first_sync = storage
        .collections()
        .get(collection.id.clone())
        .await
        .expect("collection")
        .revision;

    // Ticking 4 minutes (< 5-minute interval) does not fetch again.
    for _ in 0..4 {
        state.update(cx, |state, cx| state.tick_source_poll(cx));
    }
    cx.run_until_parked();
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);

    // 5th minute tick triggers a background fetch; since spec is unchanged,
    // no store writes occur and revision stays identical.
    state.update(cx, |state, cx| state.tick_source_poll(cx));
    cx.run_until_parked();
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 2);
    let rev_after_noop_poll = storage
        .collections()
        .get(collection.id.clone())
        .await
        .expect("collection")
        .revision;
    assert_eq!(
        rev_after_noop_poll, rev_after_first_sync,
        "unchanged upstream spec must not write or bump revision"
    );

    // Upstream adds a new DELETE endpoint; after 5 more minute ticks it is
    // automatically merged into the project.
    *spec.lock().expect("spec") = r#"{"openapi": "3.0.3", "paths": {
        "/v1/orders": {"post": {
            "parameters": [
                {"name": "dryRun", "in": "query", "description": "Upstream dry run"},
                {"name": "region", "in": "query", "description": "Target region"}
            ]
        }},
        "/v1/orders/{id}": {
            "get": {"summary": "Get order"},
            "delete": {"summary": "Cancel order"}
        }
    }}"#
    .to_string();
    for _ in 0..5 {
        state.update(cx, |state, cx| state.tick_source_poll(cx));
    }
    cx.run_until_parked();
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 3);
    state.read_with(cx, |state, _| {
        assert_eq!(state.tree_data().apis.len(), 4, "DELETE /v1/orders/{{id}} auto-added");
        assert!(
            state
                .tree_data()
                .apis
                .iter()
                .any(|a| a.request.method == HttpMethod::Delete)
        );
    });

    // Changing the interval on an already-enabled source while elapsed == 0
    // does not fire a redundant network fetch.
    state.update(cx, |state, cx| {
        state.set_auto_sync_source("https://api.test/openapi.json".into(), true, 15, cx);
        state.set_auto_sync_source("https://api.test/openapi.json".into(), true, 5, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::Relaxed),
        3,
        "changing interval on an active source must not fire a redundant fetch"
    );

    // When the same source URL is bound to both the project's target folder
    // and that folder's own source setting, a periodic sync must not import
    // duplicate APIs into the folder.
    let sub_folder = storage
        .tree()
        .create_folder(collection.id.clone(), None, "orders_group".into())
        .await
        .expect("subfolder")
        .item
        .id;
    state.update(cx, |state, cx| {
        state.reload(cx);
    });
    cx.run_until_parked();
    state.update(cx, |state, cx| {
        state.set_project_settings(
            ProjectSettings {
                source: Some(ImportSource {
                    url: "https://api.test/openapi.json".into(),
                    folder: Some(sub_folder.clone()),
                    auto_sync_minutes: None,
                }),
                ..state.project_settings().clone()
            },
            cx,
        );
        state.set_folder_source(sub_folder.clone(), Some("https://api.test/openapi.json".into()), cx);
    });
    cx.run_until_parked();
    *spec.lock().expect("spec") = r#"{"openapi": "3.0.3", "paths": {
        "/v1/orders": {"post": {
            "parameters": [
                {"name": "dryRun", "in": "query", "description": "Upstream dry run"},
                {"name": "region", "in": "query", "description": "Target region"}
            ]
        }},
        "/v1/orders/{id}": {
            "get": {"summary": "Get order"},
            "delete": {"summary": "Cancel order"},
            "patch": {"summary": "Update order"}
        }
    }}"#
    .to_string();
    for _ in 0..5 {
        state.update(cx, |state, cx| state.tick_source_poll(cx));
    }
    cx.run_until_parked();
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 4);
    state.read_with(cx, |state, _| {
        let patch_count = state
            .tree_data()
            .apis
            .iter()
            .filter(|a| a.request.method == HttpMethod::Patch)
            .count();
        assert_eq!(
            patch_count, 1,
            "PATCH /v1/orders/{{id}} imported once even when project source and folder source share the same URL and folder"
        );
    });

    // Changing the project and folder source URL invalidates auto-sync until opted in again.
    state.update(cx, |state, cx| {
        state.set_source_url("http://10.0.0.9/openapi.json".into(), cx);
        state.set_folder_source(sub_folder.clone(), Some("http://10.0.0.9/openapi.json".into()), cx);
    });
    for _ in 0..5 {
        state.update(cx, |state, cx| state.tick_source_poll(cx));
    }
    cx.run_until_parked();
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::Relaxed),
        4,
        "changed source URL is never auto-synced without explicit opt-in"
    );
}
