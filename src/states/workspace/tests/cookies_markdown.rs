use super::super::*;
use super::helpers::*;
use cyberapi_core::auth::Auth;
use cyberapi_core::cookie::CookieScope;
use cyberapi_core::export::ExportFormat;
use cyberapi_core::model::{ProjectSettings, VariableCategory};

use crate::states::api::SAVE_DELAY;
use cyberapi_core::model::{HttpMethod, HttpRequest};
use cyberapi_store::{MemoryStore, NewVariable};
use gpui_kit::TestAppContext;
use std::cell::RefCell;
use std::rc::Rc;

#[gpui_kit::test]
async fn har_and_http_export_skip_secrets_and_use_expected_filenames(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    storage
        .variables()
        .create(NewVariable {
            collection: collection.id.clone(),
            category: VariableCategory::Environment,
            name: "HOST".into(),
            value: "https://api.example.test".into(),
            enabled: true,
            environment: None,
        })
        .await
        .expect("host var");
    let secret_var = storage
        .variables()
        .create(NewVariable {
            collection: collection.id.clone(),
            category: VariableCategory::Environment,
            name: "SECRET_KEY".into(),
            value: "top-secret-value".into(),
            enabled: true,
            environment: None,
        })
        .await
        .expect("secret var");
    storage
        .variables()
        .create(NewVariable {
            collection: collection.id.clone(),
            category: VariableCategory::Custom,
            name: "PAGE_SIZE".into(),
            value: "25".into(),
            enabled: true,
            environment: None,
        })
        .await
        .expect("custom var");
    storage
        .variables()
        .create(NewVariable {
            collection: collection.id.clone(),
            category: VariableCategory::GlobalRequestHeader,
            name: "X-Client".into(),
            value: "cyber".into(),
            enabled: true,
            environment: None,
        })
        .await
        .expect("global header");

    let state = open(&storage, collection.clone(), cx);
    state.update(cx, |state, cx| {
        state.set_secret(&secret_var, true, cx);
        state.create_api(None, "health".into(), cx);
    });
    cx.run_until_parked();
    let api = editor(&state, cx);
    api.update(cx, |api, cx| api.set_uri("{{HOST}}/health".into(), cx));
    cx.executor().advance_clock(SAVE_DELAY);
    cx.run_until_parked();

    let ((har_name, har_text), (http_name, http_text), (md_name, md_text)) = state.read_with(cx, |state, _| {
        (
            state.export(None, ExportFormat::Har),
            state.export(None, ExportFormat::Http),
            state.export(None, ExportFormat::Markdown),
        )
    });

    assert_eq!(har_name, format!("{}.har", collection.name));
    assert!(har_text.contains("https://api.example.test/health"));
    assert!(har_text.contains("X-Client"));
    assert!(!har_text.contains("top-secret-value"));

    assert_eq!(http_name, format!("{}.http", collection.name));
    assert!(http_text.contains("@HOST = https://api.example.test"));
    assert!(http_text.contains("@PAGE_SIZE = 25"));
    assert!(!http_text.contains("@SECRET_KEY"));
    assert!(!http_text.contains("top-secret-value"));
    assert!(http_text.contains("GET {{HOST}}/health"));
    assert!(http_text.contains("X-Client: cyber"));

    assert_eq!(md_name, format!("{}.md", collection.name));
    assert!(md_text.contains(&format!("# {}", collection.name)));
    assert!(md_text.contains("### health"));
    assert!(!md_text.contains("top-secret-value"));
}

#[gpui_kit::test]
async fn isolated_cookies_pref_updates_scope_and_keeps_project_jar_on_disable(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    cx.run_until_parked();

    state.read_with(cx, |state, _| {
        assert!(!state.isolated_cookies());
        assert_eq!(state.cookie_scope(), CookieScope::Shared);
    });

    storage
        .cookies()
        .put(
            CookieScope::Project(collection.id.clone()),
            vec![cyberapi_core::cookie::Cookie {
                name: "sid".into(),
                value: "kept".into(),
                domain: "api.test".into(),
                path: "/".into(),
                ..Default::default()
            }],
        )
        .await
        .expect("put isolated");

    state.update(cx, |state, cx| state.set_isolated_cookies(true, cx));
    cx.run_until_parked();
    state.read_with(cx, |state, cx| {
        assert!(state.isolated_cookies());
        assert_eq!(state.cookie_scope(), CookieScope::Project(collection.id.clone()));
        assert_eq!(
            state.run_sender(cx).cookie_scope,
            CookieScope::Project(collection.id.clone())
        );
    });
    assert!(
        storage
            .prefs()
            .workspace(collection.id.clone())
            .await
            .expect("prefs")
            .isolated_cookies
    );

    state.update(cx, |state, cx| state.set_isolated_cookies(false, cx));
    cx.run_until_parked();
    state.read_with(cx, |state, cx| {
        assert!(!state.isolated_cookies());
        assert_eq!(state.cookie_scope(), CookieScope::Shared);
        assert_eq!(state.run_sender(cx).cookie_scope, CookieScope::Shared);
    });
    assert_eq!(
        storage
            .cookies()
            .list(CookieScope::Project(collection.id.clone()))
            .await
            .expect("project jar preserved")
            .len(),
        1
    );
}

#[gpui_kit::test]
async fn copy_markdown_covers_api_folder_and_project_with_envs_live_edits_and_masked_secrets(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let folder = storage
        .tree()
        .create_folder(collection.id.clone(), None, "Orders".into())
        .await
        .expect("folder")
        .item;
    let api_open = storage
        .tree()
        .create_api(collection.id.clone(), Some(folder.id.clone()), "Create Order".into())
        .await
        .expect("api_open")
        .item;
    storage
        .tree()
        .save_request(
            collection.id.clone(),
            api_open.id.clone(),
            HttpRequest {
                method: HttpMethod::Post,
                uri: "{{HOST}}/orders".into(),
                description: "Original description".into(),
                auth: Auth::Bearer {
                    token: "top-secret-bearer".into(),
                },
                ..Default::default()
            },
        )
        .await
        .expect("save api_open");
    let api_lazy = storage
        .tree()
        .create_api(collection.id.clone(), Some(folder.id.clone()), "List Orders".into())
        .await
        .expect("api_lazy")
        .item;
    storage
        .tree()
        .save_request(
            collection.id.clone(),
            api_lazy.id.clone(),
            HttpRequest {
                method: HttpMethod::Get,
                uri: "{{HOST}}/orders".into(),
                description: "Lazy fetched body".into(),
                ..Default::default()
            },
        )
        .await
        .expect("save api_lazy");

    let prod = storage
        .variables()
        .create_environment(collection.id.clone(), "Prod".into())
        .await
        .expect("env");
    storage
        .variables()
        .create(NewVariable {
            collection: collection.id.clone(),
            category: VariableCategory::Environment,
            name: "HOST".into(),
            value: "https://api.example.com".into(),
            enabled: true,
            environment: Some(prod.id.clone()),
        })
        .await
        .expect("public host");
    let secret_host = storage
        .variables()
        .create(NewVariable {
            collection: collection.id.clone(),
            category: VariableCategory::Environment,
            name: "HOST".into(),
            value: "https://secret-host.internal".into(),
            enabled: true,
            environment: None,
        })
        .await
        .expect("secret host");
    storage
        .tree()
        .set_project_settings(
            collection.id.clone(),
            ProjectSettings {
                secret_variables: vec![secret_host.id],
                ..Default::default()
            },
        )
        .await
        .expect("set secrets");

    let state = open(&storage, collection.clone(), cx);
    let events: Rc<RefCell<Vec<(MarkdownScope, String)>>> = Rc::default();
    let heard = events.clone();
    cx.update(|cx| {
        cx.subscribe(&state, move |_, event, _| {
            if let WorkspaceEvent::Markdown(scope, md) = event {
                heard.borrow_mut().push((*scope, md.clone()));
            }
        })
        .detach();
    });

    // 1. Copy an unloaded API lazily loads its body and includes `### Base URL` with secrets masked.
    state.update(cx, |state, cx| state.copy_api_markdown(api_lazy.id.clone(), cx));
    cx.run_until_parked();
    {
        let recorded = events.borrow();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].0, MarkdownScope::Api);
        assert!(recorded[0].1.starts_with("## List Orders\n"));
        assert!(recorded[0].1.contains("Lazy fetched body"));
        assert!(recorded[0].1.contains("### Base URL\n"));
        assert!(recorded[0].1.contains("| Prod | `https://api.example.com` |"));
        assert!(recorded[0].1.contains("| Shared | `***` |"));
        assert!(!recorded[0].1.contains("secret-host.internal"));
    }

    // 2. Open `api_open`, make a live unsaved edit, and copy folder & project Markdown.
    state.update(cx, |state, cx| state.select(&api_open.id, cx));
    cx.run_until_parked();
    let open_entity = state.read_with(cx, |state, _| state.api().cloned().expect("open api"));
    open_entity.update(cx, |api, cx| {
        api.set_description("Unsaved live description".into(), cx);
    });

    state.update(cx, |state, cx| state.copy_folder_markdown(folder.id.clone(), cx));
    state.update(cx, |state, cx| state.copy_project_markdown(cx));
    cx.run_until_parked();

    let recorded = events.borrow();
    assert_eq!(recorded.len(), 3);
    assert_eq!(recorded[1].0, MarkdownScope::Folder);
    assert!(recorded[1].1.starts_with("# Orders\n"));
    assert!(recorded[1].1.contains("Unsaved live description"));
    assert!(recorded[1].1.contains("Lazy fetched body"));
    assert!(!recorded[1].1.contains("top-secret-bearer"));
    assert!(!recorded[1].1.contains("secret-host.internal"));

    assert_eq!(recorded[2].0, MarkdownScope::Project);
    assert!(recorded[2].1.starts_with(&format!("# {}\n", collection.name)));
    assert!(recorded[2].1.contains("Unsaved live description"));
    assert!(recorded[2].1.contains("## Base URL\n"));
    assert!(!recorded[2].1.contains("top-secret-bearer"));
    assert!(!recorded[2].1.contains("secret-host.internal"));
}
