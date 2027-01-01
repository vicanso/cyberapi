use super::helpers::{open, project};
use cyberapi_core::assertions::{Assertion, Op, Subject};
use cyberapi_core::model::{HttpRequest, ProjectSettings};
use cyberapi_core::response::HttpResponse;
use cyberapi_core::schemas::SharedSchema;
use cyberapi_store::MemoryStore;
use gpui_kit::TestAppContext;

#[gpui_kit::test]
async fn schema_rename_updates_kept_tabs_scratch_and_invalidates_checks(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let api_res = storage
        .tree()
        .create_api(collection.id.clone(), None, "Create User".into())
        .await
        .expect("api");
    let api_id = api_res.item.id;
    storage
        .tree()
        .save_request(
            collection.id.clone(),
            api_id.clone(),
            HttpRequest {
                request_schema: Some(r##"{"$ref":"#/components/schemas/User"}"##.into()),
                assertions: vec![Assertion {
                    enabled: true,
                    subject: Subject::Schema,
                    op: Op::Conforms,
                    expected: r##"{"$ref":"#/components/schemas/User"}"##.into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
        )
        .await
        .expect("save api");

    let mut settings = ProjectSettings::default();
    settings.schemas.insert(
        "User".into(),
        SharedSchema {
            description: "User".into(),
            schema: r#"{"type":"object","required":["id"],"properties":{"id":{"type":"integer"}}}"#.into(),
        },
    );
    settings.schemas.insert(
        "UserProfile".into(),
        SharedSchema {
            description: "Profile".into(),
            schema: r#"{"type":"object","properties":{"bio":{"type":"string"}}}"#.into(),
        },
    );
    storage
        .tree()
        .set_project_settings(collection.id.clone(), settings)
        .await
        .expect("settings");

    storage
        .history()
        .add(
            HttpResponse {
                collection: collection.id.clone(),
                api: api_id.clone(),
                status: Some(200),
                body: br#"{"id": 1}"#.to_vec(),
                ..Default::default()
            },
            10,
        )
        .await
        .expect("add response");

    let ws = open(&storage, collection.clone(), cx);
    cx.run_until_parked();
    ws.update(cx, |ws, cx| {
        ws.select(&api_id, cx);
        ws.new_scratch("Draft".into(), cx);
    });
    cx.run_until_parked();

    // Put a schema ref on the scratch tab as well, then switch back to the saved API.
    let scratch_id = ws.read_with(cx, |ws, _| ws.opened().cloned().expect("scratch"));
    ws.update(cx, |ws, cx| {
        let scratch = ws.api().expect("scratch").clone();
        scratch.update(cx, |api, cx| {
            api.set_request_schema(Some(r##"{"$ref":"#/components/schemas/User"}"##.into()), cx);
        });
        ws.select(&api_id, cx);
    });
    cx.run_until_parked();

    // Verify response assertion checks react when the shared schema definition changes.
    let api_entity = ws.read_with(cx, |ws, _| ws.api().expect("api").clone());
    cx.read(|cx| {
        let outcomes = api_entity.read(cx).checks(cx).expect("checks");
        assert!(outcomes[0].1.as_ref().expect("ok").passed);
    });

    ws.update(cx, |ws, cx| {
        ws.upsert_shared_schema(
            "User".into(),
            SharedSchema {
                description: "User".into(),
                schema: r#"{"type":"object","required":["id","email"],"properties":{"id":{"type":"integer"},"email":{"type":"string"}}}"#.into(),
            },
            cx,
        )
        .expect("update schema");
    });
    cx.run_until_parked();
    cx.read(|cx| {
        let outcomes = api_entity.read(cx).checks(cx).expect("re-evaluated checks");
        assert!(!outcomes[0].1.as_ref().expect("ok").passed);
    });

    ws.update(cx, |ws, cx| {
        ws.rename_shared_schema("User".into(), "Account".into(), cx)
            .expect("rename");
    });
    cx.run_until_parked();

    ws.read_with(cx, |ws, cx| {
        assert!(!ws.shared_schemas().contains_key("User"));
        assert!(ws.shared_schemas().contains_key("Account"));
        assert!(ws.shared_schemas().contains_key("UserProfile"));
        let req = ws.api().expect("api").read(cx).request();
        assert_eq!(
            req.request_schema.as_deref(),
            Some(r##"{"$ref":"#/components/schemas/Account"}"##)
        );
        assert_eq!(
            req.assertions[0].expected,
            r##"{"$ref":"#/components/schemas/Account"}"##
        );
        let scratch_req = ws.kept_api(&scratch_id).expect("scratch kept").read(cx).request();
        assert_eq!(
            scratch_req.request_schema.as_deref(),
            Some(r##"{"$ref":"#/components/schemas/Account"}"##)
        );
    });
}
