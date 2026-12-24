use super::*;
use crate::Extras;
use crate::states::AppStore;
use cyberapi_core::model::{FolderSettings, HttpMethod, HttpRequest, KvParam, ProjectSettings, VariableCategory};
use cyberapi_core::prefs::{AppPrefs, SendPrefs, Timeouts};
use cyberapi_core::secrets;
use cyberapi_core::template::NoFiles;
use cyberapi_core::template_hints::{VarLayer, VarSource};
use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
use cyberapi_service::Sender;
use cyberapi_store::{MemoryStore, NewCollection, NewVariable};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{Root, Theme, ThemeMode};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, Render, TestAppContext, px, size};
use std::sync::Arc;

struct NoEngine;

impl HttpEngine for NoEngine {
    fn send(&self, _: PreparedRequest) -> SendFuture {
        Box::pin(std::future::pending())
    }
}

struct MarkdownHost(String);

impl Render for MarkdownHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().p_2().child(TextView::markdown("hover-preview", self.0.clone()))
    }
}

#[test]
fn formatters_render_multi_layer_chain_and_keep_secrets_masked() {
    let single = ResolvedVar {
        name: "HOST".into(),
        value: Some("https://api.test".into()),
        source: VarSource::Shared,
        secret: false,
        chain: vec![VarLayer {
            value: "https://api.test".into(),
            source: VarSource::Shared,
            secret: false,
            passed_through: false,
            expanded: false,
        }],
    };
    let single_md = format_hover_markdown(&single);
    assert!(!single_md.contains("---"), "{single_md}");
    let single_line = format_preview_line(&single);
    assert!(!single_line.contains("; "), "{single_line}");

    let multi = ResolvedVar {
        name: "API_KEY".into(),
        value: Some("runtime-override".into()),
        source: VarSource::Runtime,
        secret: false,
        chain: vec![
            VarLayer {
                value: "runtime-override".into(),
                source: VarSource::Runtime,
                secret: false,
                passed_through: false,
                expanded: false,
            },
            VarLayer {
                value: "{{API_KEY}}".into(),
                source: VarSource::ApiOwn,
                secret: false,
                passed_through: true,
                expanded: false,
            },
            VarLayer {
                value: "{{b64(••••)}}".into(),
                source: VarSource::Folder("Auth".into()),
                secret: true,
                passed_through: false,
                expanded: true,
            },
            VarLayer {
                value: secrets::MASK.into(),
                source: VarSource::NamedEnv("Staging".into()),
                secret: true,
                passed_through: false,
                expanded: false,
            },
            VarLayer {
                value: secrets::MASK.into(),
                source: VarSource::Shared,
                secret: true,
                passed_through: false,
                expanded: false,
            },
        ],
    };
    let multi_md = format_hover_markdown(&multi);
    assert!(multi_md.contains("---"), "{multi_md}");
    assert!(multi_md.contains("{{b64(••••)}}"), "{multi_md}");
    assert!(multi_md.contains("Staging"), "{multi_md}");
    assert!(multi_md.contains("{{API_KEY}}"), "{multi_md}");

    let multi_line = format_preview_line(&multi);
    assert!(multi_line.contains("runtime-override"), "{multi_line}");
    assert!(multi_line.contains("{{b64(••••)}}"), "{multi_line}");
    assert!(multi_line.contains("Staging"), "{multi_line}");
    assert!(
        !multi_line.contains("{{API_KEY}}"),
        "pass-through excluded: {multi_line}"
    );

    let env_tip = format_env_tooltip(&multi);
    assert!(env_tip.starts_with("{{API_KEY}} = runtime-override"), "{env_tip}");
    assert!(env_tip.contains("Staging"), "{env_tip}");
}

#[gpui_kit::test]
async fn hover_provider_and_preview_tooltips_render_multi_layer_chain_and_mask_secrets(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let store = MemoryStore::new();
    let storage = store.storage();
    cx.update(|cx| {
        AppStore::init(
            storage.clone(),
            Arc::new(NoEngine),
            AppPrefs::default(),
            Extras::default(),
            cx,
        );
    });
    let collection = storage
        .collections()
        .create(NewCollection {
            name: "p".into(),
            ..Default::default()
        })
        .await
        .expect("create collection");
    let staging = storage
        .variables()
        .create_environment(collection.id.clone(), "Staging".into())
        .await
        .expect("staging env");
    storage
        .variables()
        .create(NewVariable {
            collection: collection.id.clone(),
            category: VariableCategory::Environment,
            name: "host".into(),
            value: "https://shared.test".into(),
            enabled: true,
            environment: None,
        })
        .await
        .expect("shared host");
    storage
        .variables()
        .create(NewVariable {
            collection: collection.id.clone(),
            category: VariableCategory::Environment,
            name: "host".into(),
            value: "https://staging.test".into(),
            enabled: true,
            environment: Some(staging.id.clone()),
        })
        .await
        .expect("staging host");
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
        .tree()
        .set_project_settings(
            collection.id.clone(),
            ProjectSettings {
                secret_variables: vec![secret_var.id.clone()],
                ..Default::default()
            },
        )
        .await
        .expect("project settings");
    let folder = storage
        .tree()
        .create_folder(collection.id.clone(), None, "Auth".into())
        .await
        .expect("folder");
    storage
        .tree()
        .set_folder_settings(
            collection.id.clone(),
            folder.item.id.clone(),
            FolderSettings {
                variables: vec![
                    KvParam {
                        key: "host".into(),
                        value: "https://folder.test".into(),
                        enabled: true,
                        ..Default::default()
                    },
                    KvParam {
                        key: "api_secret".into(),
                        value: "{{b64.value(api_secret)}}".into(),
                        enabled: true,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            },
        )
        .await
        .expect("folder settings");
    let login = storage
        .tree()
        .create_api(collection.id.clone(), None, "Login".into())
        .await
        .expect("login");
    let target = storage
        .tree()
        .create_api(collection.id.clone(), Some(folder.item.id.clone()), "Profile".into())
        .await
        .expect("profile");
    let body = r#"{"host":"{{host}}","secret":"{{value(api_secret)}}"}"#.to_string();
    storage
        .tree()
        .save_request(
            collection.id.clone(),
            target.item.id.clone(),
            HttpRequest {
                method: HttpMethod::Post,
                uri: "{{host}}/users".into(),
                body: body.clone(),
                ..Default::default()
            },
        )
        .await
        .expect("save target");

    let sender = Sender {
        storage,
        engine: Arc::new(NoEngine),
        files: Arc::new(NoFiles("no files in tests")),
        env: Arc::new(cyberapi_core::template::NoEnv("no environment in tests")),
        op: Arc::new(cyberapi_core::template::NoOp("no 1Password in tests")),
        user_agent: "CyberAPI/test".into(),
        timeouts: Timeouts::default(),
        sending: SendPrefs::default(),
        inherited: Default::default(),
        environment: None,
        tokens: Default::default(),
        secrets: Default::default(),
        runtime: Vec::new(),
        cookie_scope: Default::default(),
        scripts: Default::default(),
    };
    let workspace = cx.new(|cx| WorkspaceState::new(sender, collection, cx));
    cx.run_until_parked();
    workspace.update(cx, |ws, cx| {
        ws.set_environment(Some(staging.id.clone()), cx);
        ws.set_secret_value(secret_var.id.clone(), "super-secret-plaintext".into(), cx);
        ws.record_extractions(&login.item.id, vec![("host".into(), "https://runtime.test".into())], cx);
        ws.select(&target.item.id, cx);
    });
    cx.run_until_parked();

    let api = workspace.read_with(cx, |ws, _| ws.api().expect("selected").clone());
    let source = HintSource::for_api(&workspace, &api);

    let (uri_tip, field_tip) = cx.read(|cx| {
        (
            source.preview_uri_tooltip("{{host}}/users", cx).expect("uri tip"),
            source.preview_tooltip("{{value(api_secret)}}", cx).expect("field tip"),
        )
    });
    assert!(uri_tip.contains("https://runtime.test"), "{uri_tip}");
    assert!(uri_tip.contains("https://folder.test"), "{uri_tip}");
    assert!(uri_tip.contains("https://staging.test"), "{uri_tip}");
    assert!(uri_tip.contains("https://shared.test"), "{uri_tip}");
    assert!(!field_tip.contains("super-secret-plaintext"), "{field_tip}");
    assert!(field_tip.contains("{{b64(••••)}}"), "{field_tip}");
    assert!(field_tip.contains(secrets::MASK), "{field_tip}");

    let host_offset = body.find("{{host}}").expect("host offset") + 2;
    let secret_offset = body.find("{{value(api_secret)}}").expect("secret offset") + 2;
    let hover_window: AnyWindowHandle = cx
        .open_window(size(px(480.), px(360.)), |window, cx| {
            Root::new(cx.new(|_| MarkdownHost(String::new())), window, cx)
        })
        .into();
    let (host_md, secret_md) = cx
        .update_window(hover_window, |_, window, cx| {
            let rope = Rope::from(body.as_str());
            let provider = EditorHover(source.clone());
            let host_hover = provider.hover(&rope, host_offset, window, cx);
            let secret_hover = provider.hover(&rope, secret_offset, window, cx);
            (host_hover, secret_hover)
        })
        .expect("window");
    let host_md = match host_md.await.expect("host hover").expect("host result").contents {
        HoverContents::Markup(m) => m.value,
        other => panic!("unexpected hover contents: {other:?}"),
    };
    let secret_md = match secret_md.await.expect("secret hover").expect("secret result").contents {
        HoverContents::Markup(m) => m.value,
        other => panic!("unexpected hover contents: {other:?}"),
    };
    assert!(host_md.contains("https://runtime.test"), "{host_md}");
    assert!(host_md.contains("https://folder.test"), "{host_md}");
    assert!(host_md.contains("https://staging.test"), "{host_md}");
    assert!(host_md.contains("https://shared.test"), "{host_md}");
    assert!(!secret_md.contains("super-secret-plaintext"), "{secret_md}");
    assert!(secret_md.contains("{{b64(••••)}}"), "{secret_md}");
    assert!(secret_md.contains(secrets::MASK), "{secret_md}");

    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        let md = format!("{host_md}\n\n{secret_md}");
        cx.update_window(hover_window, |view, window, cx| {
            Theme::change(mode, Some(window), cx);
            let root = view.downcast::<Root>().expect("root");
            let host = root.read(cx).view().clone().downcast::<MarkdownHost>().expect("host");
            host.update(cx, |host, cx| {
                host.0 = md;
                cx.notify();
            });
            window.render_frame(cx);
        })
        .expect("render theme");
    }
}
