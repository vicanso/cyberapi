use super::super::*;
use super::helpers::*;
use cyberapi_core::code::CodeTarget;
use cyberapi_core::environments::EnvironmentColor;
use cyberapi_core::model::{FolderSettings, ProjectSettings, Variable, VariableCategory};
use cyberapi_core::template::Answers;
use cyberapi_core::template_hints;
use gpui_kit::AppContext as _;
use std::collections::HashMap;
use std::sync::Arc;

use crate::states::ApiEvent;
use cyberapi_core::model::{HttpMethod, HttpRequest, KvParam};
use cyberapi_store::{MemoryStore, NewVariable};
use gpui_kit::{Entity, TestAppContext};
use std::cell::RefCell;
use std::rc::Rc;

/// The global request headers are kept beside the environment, so a
/// send knows the file an `openFile` in one asks for.
#[gpui_kit::test]
async fn the_global_headers_are_kept(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let variable = |category, name: &str, value: &str| NewVariable {
        collection: collection.id.clone(),
        category,
        name: name.into(),
        value: value.into(),
        enabled: true,
        environment: None,
    };
    for new in [
        variable(VariableCategory::Environment, "dev", "http://dev"),
        variable(VariableCategory::GlobalRequestHeader, "X-Sign", "{{openFile()}}"),
    ] {
        storage.variables().create(new).await.expect("create");
    }
    let state = open(&storage, collection.clone(), cx);
    let names = |state: &Entity<WorkspaceState>, cx: &mut TestAppContext| {
        state.read_with(cx, |state, _| {
            let names = |list: &[Variable]| list.iter().map(|v| v.name.clone()).collect::<Vec<_>>();
            let environment: Vec<Variable> = state.environments();
            (names(&environment), names(&state.global_headers()))
        })
    };
    assert_eq!(names(&state, cx), (vec!["dev".into()], vec!["X-Sign".into()]));
    let needs = state.read_with(cx, |state, _| {
        cyberapi_core::send::needs(&HttpRequest::default(), &state.global_headers(), &Default::default())
    });
    assert!(needs.picks_file);

    let new = variable(VariableCategory::GlobalRequestHeader, "X-Trace", "1");
    storage.variables().create(new).await.expect("create");
    state.update(cx, |state, cx| {
        state.refresh_variables(VariableCategory::GlobalRequestHeader, cx)
    });
    cx.run_until_parked();
    assert_eq!(names(&state, cx).1, ["X-Sign", "X-Trace"]);

    // #61: in a named environment its variables stand in for the shared
    // ones; the choice is the reader's, kept with their state.
    let staging = storage
        .variables()
        .create_environment(collection.id.clone(), "staging".into())
        .await
        .expect("an environment");
    let mut theirs = variable(VariableCategory::GlobalRequestHeader, "X-Trace", "staging");
    theirs.environment = Some(staging.id.clone());
    storage.variables().create(theirs).await.expect("create");
    state.update(cx, |state, cx| {
        state.refresh_variables(VariableCategory::GlobalRequestHeader, cx)
    });
    state.update(cx, |state, cx| state.refresh_environments(cx));
    cx.run_until_parked();
    let values = |state: &Entity<WorkspaceState>, cx: &mut TestAppContext| {
        state.read_with(cx, |state, _| {
            state
                .global_headers()
                .into_iter()
                .map(|header| header.value)
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(
        values(&state, cx),
        ["{{openFile()}}", "1"],
        "none chosen: the shared ones"
    );
    state.update(cx, |state, cx| state.set_environment(Some(staging.id.clone()), cx));
    cx.run_until_parked();
    assert_eq!(values(&state, cx), ["{{openFile()}}", "staging"]);
    let kept = storage.prefs().workspace(collection.id.clone()).await.expect("prefs");
    assert_eq!(kept.environment, Some(staging.id));
}

/// M6: what `{{` offers, the custom variables kept up to date.
#[gpui_kit::test]
async fn the_template_hints_know_the_variables_and_the_apis(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let variable = |name: &str, enabled: bool| NewVariable {
        collection: collection.id.clone(),
        category: VariableCategory::Custom,
        name: name.into(),
        value: format!("{name}-value"),
        enabled,
        environment: None,
    };
    storage
        .variables()
        .create(variable("token", true))
        .await
        .expect("create");
    storage
        .variables()
        .create(variable("off", false))
        .await
        .expect("create");
    let state = open(&storage, collection.clone(), cx);
    state.update(cx, |state, cx| state.create_folder(None, "users".into(), cx));
    cx.run_until_parked();
    let users = find(&state, "users", cx);
    state.update(cx, |state, cx| state.create_api(Some(users), "login".into(), cx));
    state.update(cx, |state, cx| state.create_api(None, "ping".into(), cx));
    cx.run_until_parked();
    let login = find(&state, "login", cx);

    let sources = state.read_with(cx, |state, _| state.hint_sources(true));
    assert_eq!(
        sources.custom,
        [("token".to_string(), "token-value".to_string())],
        "the enabled ones"
    );
    let apis: Vec<(&str, &str)> = sources
        .apis
        .iter()
        .map(|api| (api.name.as_str(), api.place.as_str()))
        .collect();
    assert_eq!(apis, [("login", "users"), ("ping", "")], "the one being edited last");
    assert_eq!(sources.apis[0].id, login.as_str());
    assert!(sources.machine);

    storage
        .variables()
        .create(variable("tenant", true))
        .await
        .expect("create");
    state.update(cx, |state, cx| state.refresh_variables(VariableCategory::Custom, cx));
    cx.run_until_parked();
    let names = state.read_with(cx, |state, _| state.hint_sources(false).custom.len());
    assert_eq!(names, 2);
}

#[gpui_kit::test]
async fn hints_and_preview_include_env_vars_mask_secrets_and_penetrate_self_refs(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let staging = storage
        .variables()
        .create_environment(collection.id.clone(), "Staging".into())
        .await
        .expect("env");
    storage
        .variables()
        .create(NewVariable {
            collection: collection.id.clone(),
            category: VariableCategory::Environment,
            name: "iam_auth_host".into(),
            value: "https://auth.staging.test".into(),
            enabled: true,
            environment: Some(staging.id.clone()),
        })
        .await
        .expect("host");
    storage
        .variables()
        .create(NewVariable {
            collection: collection.id.clone(),
            category: VariableCategory::Environment,
            name: "realm".into(),
            value: "staging-realm".into(),
            enabled: true,
            environment: Some(staging.id.clone()),
        })
        .await
        .expect("realm");
    let secret_env = storage
        .variables()
        .create(NewVariable {
            collection: collection.id.clone(),
            category: VariableCategory::Environment,
            name: "client_secret".into(),
            value: String::new(),
            enabled: true,
            environment: Some(staging.id.clone()),
        })
        .await
        .expect("secret env");

    let state = open(&storage, collection.clone(), cx);
    state.update(cx, |state, cx| {
        state.set_environment(Some(staging.id.clone()), cx);
        state.set_secret(&secret_env, true, cx);
        state.set_secret_value(secret_env.id.clone(), "top-secret".into(), cx);
        state.create_api(None, "token".into(), cx);
    });
    cx.run_until_parked();
    let token_id = find(&state, "token", cx);
    let req = HttpRequest {
        method: HttpMethod::Post,
        uri: "{{iam_auth_host}}/auth/realms/:realm/clients/{{client_secret}}".into(),
        variables: vec![cyberapi_core::model::KvParam {
            key: "realm".into(),
            value: "{{realm}}".into(),
            enabled: true,
            ..Default::default()
        }],
        ..Default::default()
    };
    storage
        .tree()
        .save_request(collection.id.clone(), token_id.clone(), req.clone())
        .await
        .expect("save");
    state.update(cx, |state, cx| state.reload(cx));
    cx.run_until_parked();

    state.read_with(cx, |state, _| {
        let sources = state.hint_sources_for(HintTarget::Api(&token_id), false);
        assert!(
            sources
                .custom
                .contains(&("iam_auth_host".into(), "https://auth.staging.test".into()))
        );
        assert!(sources.custom.contains(&("realm".into(), "staging-realm".into())));
        assert!(
            sources
                .custom
                .contains(&("client_secret".into(), cyberapi_core::secrets::MASK.into()))
        );

        // Hovering `{{realm}}` inside `:realm` penetrates the self-ref to Staging env.
        let resolved_realm = state.resolve_var(
            "realm",
            template_hints::VarRefKind::Value,
            Some(&token_id),
            Some(&req.variables),
            Some(&staging.id),
        );
        assert_eq!(resolved_realm.value.as_deref(), Some("staging-realm"));
        assert_eq!(
            resolved_realm.source,
            template_hints::VarSource::NamedEnv("Staging".into())
        );

        // Hovering `{{client_secret}}` shows masked secret from Staging env.
        let resolved_secret = state.resolve_var(
            "client_secret",
            template_hints::VarRefKind::Value,
            Some(&token_id),
            Some(&req.variables),
            Some(&staging.id),
        );
        assert_eq!(resolved_secret.value.as_deref(), Some(cyberapi_core::secrets::MASK));
        assert!(resolved_secret.secret);

        // `resolved_uri_for` expands leading `{{iam_auth_host}}`, `:realm`, and `{{client_secret}}`.
        assert_eq!(
            state.resolved_uri_for(&token_id, &req, Some(&staging.id)),
            "https://auth.staging.test/auth/realms/staging-realm/clients/••••"
        );
    });
}

/// A13: `hint_sources_for` surfaces nearest-wins shared script exports and
/// folder variables for Project / Folder / API targets.
#[gpui_kit::test]
async fn hint_sources_for_tracks_project_and_folder_shared_functions(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    state.update(cx, |state, cx| {
        state.set_project_settings(
            ProjectSettings {
                shared_script: "export function sign(a) { return a; }\nexport function projOnly() { return 'p'; }"
                    .into(),
                ..Default::default()
            },
            cx,
        );
        state.create_folder(None, "users".into(), cx);
    });
    cx.run_until_parked();
    let users = find(&state, "users", cx);
    state.update(cx, |state, cx| {
        state.set_folder_settings(
            users.clone(),
            FolderSettings {
                variables: vec![cyberapi_core::model::KvParam {
                    key: "folder_var".into(),
                    value: "fv".into(),
                    enabled: true,
                    ..Default::default()
                }],
                shared_script: "export function sign(a, b) { return a + b; }\nexport function fOnly(x) { return x; }"
                    .into(),
                ..Default::default()
            },
            cx,
        );
        state.create_api(Some(users.clone()), "login".into(), cx);
    });
    cx.run_until_parked();
    let login = find(&state, "login", cx);

    state.read_with(cx, |state, _| {
        let proj = state.hint_sources_for(HintTarget::Project, false);
        assert_eq!(
            proj.shared_functions.iter().map(|f| f.signature()).collect::<Vec<_>>(),
            vec!["sign(a)", "projOnly()"]
        );

        let folder_src = state.hint_sources_for(HintTarget::Folder(&users), false);
        assert!(
            folder_src
                .custom
                .contains(&("folder_var".to_string(), "fv".to_string()))
        );
        let folder_sigs: Vec<String> = folder_src.shared_functions.iter().map(|f| f.signature()).collect();
        assert_eq!(folder_sigs, vec!["sign(a, b)", "projOnly()", "fOnly(x)"]);

        let api_src = state.hint_sources_for(HintTarget::Api(&login), false);
        assert_eq!(
            api_src
                .shared_functions
                .iter()
                .map(|f| f.signature())
                .collect::<Vec<_>>(),
            vec!["sign(a, b)", "projOnly()", "fOnly(x)"]
        );
    });
}

/// M6: the last answer a `get` path's fields come from, read once and
/// again only after the API answers anew.
#[gpui_kit::test]
async fn an_apis_last_answer_is_read_for_its_fields_until_it_answers_again(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    state.update(cx, |state, cx| state.create_api(None, "login".into(), cx));
    cx.run_until_parked();
    let login = find(&state, "login", cx);
    let answer = |body: &str| cyberapi_core::response::HttpResponse {
        api: login.clone(),
        collection: collection.id.clone(),
        status: Some(200),
        body: body.as_bytes().to_vec(),
        ..Default::default()
    };
    storage
        .history()
        .add(answer(r#"{"token": "t-1"}"#), cyberapi_core::response::HISTORY_LIMIT)
        .await
        .expect("kept");

    let read = |state: &Entity<WorkspaceState>, cx: &mut TestAppContext| {
        state.update(cx, |state, cx| state.answer(login.clone(), cx))
    };
    let token = |value: &str| Some(Arc::new(serde_json::json!({ "token": value })));
    assert_eq!(read(&state, cx).await, token("t-1"));

    // Kept: a newer answer is not read until the API is said to have one.
    storage
        .history()
        .add(answer(r#"{"token": "t-2"}"#), cyberapi_core::response::HISTORY_LIMIT)
        .await
        .expect("kept");
    assert_eq!(read(&state, cx).await, token("t-1"));
    state.update(cx, |state, _| state.forget_answer(&login));
    assert_eq!(read(&state, cx).await, token("t-2"));

    // Not JSON: nothing to offer.
    storage
        .history()
        .add(answer("plain text"), cyberapi_core::response::HISTORY_LIMIT)
        .await
        .expect("kept");
    state.update(cx, |state, _| state.forget_answer(&login));
    assert_eq!(read(&state, cx).await, None);
}

/// D6: an environment marked as production is the project's to keep;
/// in it, what may change something is asked about, until the reader
/// says to stop asking in this project.
#[gpui_kit::test]
async fn sends_in_production_are_asked_about(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = open(&storage, collection.clone(), cx);
    let prod = storage
        .variables()
        .create_environment(collection.id.clone(), "prod".into())
        .await
        .expect("an environment");
    state.update(cx, |state, cx| state.refresh_environments(cx));
    cx.run_until_parked();
    let post = HttpRequest {
        method: HttpMethod::Post,
        ..Default::default()
    };
    let get = HttpRequest::default();
    let asks = |request: &HttpRequest, cx: &mut TestAppContext| {
        state.read_with(cx, |state, cx| state.asks_before(request, cx))
    };
    state.update(cx, |state, cx| state.set_production(prod.id.clone(), true, cx));
    cx.run_until_parked();
    assert!(!asks(&post, cx), "not while in no environment");

    // BUG-19: a change made before the last is written keeps it.
    let token = storage
        .variables()
        .create(NewVariable {
            collection: collection.id.clone(),
            category: VariableCategory::Environment,
            name: "TOKEN".into(),
            value: "t".into(),
            enabled: true,
            environment: None,
        })
        .await
        .expect("a variable");
    let qa = storage
        .variables()
        .create_environment(collection.id.clone(), "qa".into())
        .await
        .expect("an environment");
    state.update(cx, |state, cx| {
        state.set_production(qa.id.clone(), true, cx);
        state.set_secret(&token, true, cx);
    });
    cx.run_until_parked();
    let kept = storage.tree().load(collection.id.clone()).await.expect("load").settings;
    assert_eq!(kept.protected_environments, [prod.id.clone(), qa.id.clone()]);
    assert_eq!(kept.secret_variables, std::slice::from_ref(&token.id));
    state.update(cx, |state, cx| state.set_production(qa.id.clone(), false, cx));
    cx.run_until_parked();
    state.update(cx, |state, cx| state.set_environment(Some(prod.id.clone()), cx));
    cx.run_until_parked();
    assert!(state.read_with(cx, |state, _| state.in_production()));
    assert!(asks(&post, cx));
    assert!(!asks(&get, cx), "a GET goes");
    let kept = storage.tree().load(collection.id.clone()).await.expect("the tree");
    assert_eq!(
        kept.settings.protected_environments,
        vec![prod.id.clone()],
        "the project's"
    );

    state.update(cx, |state, cx| state.stop_asking(cx));
    assert!(!asks(&post, cx), "not again while the app runs");

    state.update(cx, |state, cx| state.set_production(prod.id.clone(), false, cx));
    cx.run_until_parked();
    let kept = storage.tree().load(collection.id.clone()).await.expect("the tree");
    assert!(kept.settings.protected_environments.is_empty());
}

#[gpui_kit::test]
async fn environment_colors_persist_default_to_red_when_protected_and_clean_on_delete(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let staging = storage
        .variables()
        .create_environment(collection.id.clone(), "staging".into())
        .await
        .expect("staging");
    let prod = storage
        .variables()
        .create_environment(collection.id.clone(), "prod".into())
        .await
        .expect("prod");
    let state = open(&storage, collection.clone(), cx);
    cx.run_until_parked();

    state.update(cx, |state, cx| {
        state.set_environment_color(staging.id.clone(), Some(EnvironmentColor::Blue), cx);
        state.set_production(prod.id.clone(), true, cx);
    });
    cx.run_until_parked();

    state.read_with(cx, |state, _| {
        assert_eq!(
            state.explicit_environment_color(&staging.id),
            Some(EnvironmentColor::Blue)
        );
        assert_eq!(state.environment_color(Some(&staging.id)), Some(EnvironmentColor::Blue));
        assert_eq!(state.explicit_environment_color(&prod.id), None);
        assert_eq!(state.environment_color(Some(&prod.id)), Some(EnvironmentColor::Red));
    });

    let kept = storage.tree().load(collection.id.clone()).await.expect("load").settings;
    assert_eq!(kept.environment_color(Some(&staging.id)), Some(EnvironmentColor::Blue));
    assert_eq!(kept.environment_color(Some(&prod.id)), Some(EnvironmentColor::Red));

    state.update(cx, |state, cx| {
        state.clean_deleted_environment(&prod.id, &[], cx);
        state.clean_deleted_environment(&staging.id, &[], cx);
    });
    cx.run_until_parked();

    let kept = storage.tree().load(collection.id.clone()).await.expect("load").settings;
    assert!(kept.protected_environments.is_empty());
    assert!(kept.environment_colors.is_empty());
}

/// #50: a URI that starts with an environment variable nobody enabled
/// is said as that, by its name, not as the URL it would leave.
#[gpui_kit::test]
async fn an_unknown_environment_variable_is_named(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = cx.new(|cx| WorkspaceState::new(sender(&storage, true), collection.clone(), cx));
    cx.run_until_parked();
    state.update(cx, |state, cx| state.create_api(None, "ping".into(), cx));
    cx.run_until_parked();
    let api = editor(&state, cx);
    let heard = Rc::new(RefCell::new(Vec::new()));
    let into = heard.clone();
    cx.update(|cx| {
        cx.subscribe(&api, move |_, event, _| match event {
            ApiEvent::NoEnvironment { name, .. } => into.borrow_mut().push(format!("no {name}")),
            ApiEvent::NotSent(message) => into.borrow_mut().push(message.clone()),
            _ => {}
        })
        .detach();
    });
    api.update(cx, |api, cx| api.set_uri("{{host}}/echo".into(), cx));
    api.update(cx, |api, cx| api.send_or_cancel(Answers::default(), cx));
    cx.run_until_parked();
    assert_eq!(heard.borrow().as_slice(), ["no host"]);
    assert!(api.read_with(cx, |api, _| api.responses().is_empty()), "nothing sent");
}

/// D1: what was typed for a prompt is kept while the app runs, for its
/// project alone, and the request's code takes it.
#[gpui_kit::test]
async fn what_was_typed_for_a_prompt_is_kept_for_its_project(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let state = cx.new(|cx| WorkspaceState::new(sender(&storage, true), collection.clone(), cx));
    cx.run_until_parked();
    state.update(cx, |state, cx| state.create_api(None, "verify".into(), cx));
    cx.run_until_parked();
    let api = editor(&state, cx);
    api.update(cx, |api, cx| api.set_uri("http://example.test/".into(), cx));
    let query = vec![KvParam {
        key: "code".into(),
        value: "{{prompt(code)}}".into(),
        enabled: true,
        ..Default::default()
    }];
    api.update(cx, |api, cx| api.set_query(query, cx));
    let answers = Answers {
        file: None,
        prompts: HashMap::from([("code".to_string(), "123456".to_string())]),
    };
    api.update(cx, |api, cx| api.send_or_cancel(answers, cx));
    cx.run_until_parked();
    assert_eq!(
        api.read_with(cx, |api, cx| api.typed(cx).prompts),
        HashMap::from([("code".to_string(), "123456".to_string())])
    );
    let elsewhere = cyberapi_core::CollectionId::new("another");
    assert!(
        cx.read(|cx| crate::states::api::typed_prompts(&elsewhere, cx))
            .is_empty()
    );

    let heard = Rc::new(RefCell::new(Vec::new()));
    let into = heard.clone();
    cx.update(|cx| {
        cx.subscribe(&state, move |_, event, _| {
            if let WorkspaceEvent::Code(_, code) = event {
                into.borrow_mut().push(code.clone());
            }
        })
        .detach();
    });
    let id = state
        .read_with(cx, |state, _| state.selected().cloned())
        .expect("selected");
    state.update(cx, |state, cx| state.copy_code(&id, CodeTarget::Curl, cx));
    cx.run_until_parked();
    assert!(heard.borrow()[0].contains("code=123456"), "{:?}", heard.borrow());
}

#[gpui_kit::test]
async fn unresolved_variables_respects_secrets_folders_and_producers(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = project(&storage).await;
    let folder = storage
        .tree()
        .create_folder(collection.id.clone(), None, "Auth".into())
        .await
        .expect("folder");
    let secret_var = storage
        .variables()
        .create(NewVariable {
            collection: collection.id.clone(),
            category: VariableCategory::Custom,
            name: "api_secret".into(),
            value: String::new(),
            enabled: true,
            environment: None,
        })
        .await
        .expect("secret var");
    storage
        .variables()
        .create(NewVariable {
            collection: collection.id.clone(),
            category: VariableCategory::Environment,
            name: "base_url".into(),
            value: "https://api.test".into(),
            enabled: true,
            environment: None,
        })
        .await
        .expect("base url");
    storage
        .tree()
        .set_project_settings(
            collection.id.clone(),
            ProjectSettings {
                secret_variables: vec![secret_var.id.clone()],
                ..Default::default()
            },
        )
        .await
        .expect("settings");
    storage
        .tree()
        .set_folder_settings(
            collection.id.clone(),
            folder.item.id.clone(),
            FolderSettings {
                variables: vec![KvParam {
                    key: "folder_key".into(),
                    value: "folder-1".into(),
                    enabled: true,
                    ..Default::default()
                }],
                ..Default::default()
            },
        )
        .await
        .expect("folder settings");

    let state = open(&storage, collection.clone(), cx);
    state.update(cx, |ws, cx| ws.create_api(None, "Login".into(), cx));
    cx.run_until_parked();
    let login_editor = editor(&state, cx);
    login_editor.update(cx, |api, cx| {
        api.set_extractions(
            vec![cyberapi_core::assertions::Extraction {
                enabled: true,
                name: "extracted_tok".into(),
                subject: cyberapi_core::assertions::Subject::Json,
                target: "$.token".into(),
            }],
            cx,
        );
        api.save_now(cx);
    });
    cx.run_until_parked();

    state.update(cx, |ws, cx| {
        ws.create_api(Some(folder.item.id.clone()), "Target".into(), cx);
    });
    cx.run_until_parked();
    let target_id = find(&state, "Target", cx);
    let target_req = HttpRequest {
        method: HttpMethod::Post,
        uri: "{{base_url}}/items/:item_id/{{missing_path}}".into(),
        variables: vec![KvParam {
            key: "item_id".into(),
            value: String::new(),
            enabled: true,
            ..Default::default()
        }],
        headers: vec![
            header("X-Secret", "{{api_secret}}"),
            header("X-Folder", "{{folder_key}}"),
            header("X-Token", "{{extracted_tok}}"),
        ],
        body: r#"{"id":"{{uuid()}}","body":"{{missing_body}}"}"#.into(),
        ..Default::default()
    };

    // Before filling `api_secret`, both `api_secret` and undefined vars show;
    // `extracted_tok` belongs to `missing_extractions` and `:item_id` is skipped.
    state.read_with(cx, |ws, cx| {
        assert!(ws.has_environment_variable_named("base_url"));
        assert!(!ws.has_environment_variable_named("missing_body"));
        assert_eq!(
            ws.unresolved_variables(&target_id, &target_req, None, cx),
            vec!["missing_path", "api_secret", "missing_body"]
        );
        let missing = ws.missing_extractions(&target_id, &target_req, None, cx);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].variables, ["extracted_tok"]);
    });

    // Filling reader's secret value resolves `api_secret`.
    state.update(cx, |ws, cx| {
        ws.set_secret_value(secret_var.id.clone(), "my-secret".into(), cx);
    });
    cx.run_until_parked();
    state.read_with(cx, |ws, cx| {
        assert_eq!(
            ws.unresolved_variables(&target_id, &target_req, None, cx),
            vec!["missing_path", "missing_body"]
        );
    });
}
