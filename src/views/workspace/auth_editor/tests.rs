use self::fields::{CLIENT_KEY_ID, CLIENT_PRIVATE_KEY, DEVICE_AUTHORIZATION_URL};
use super::device_dialog::{DeviceAuthorizeView, open_device_dialog};
use super::*;
use crate::Extras;
use crate::states::AppStore;
use cyberapi_core::model::HttpRequest;
use cyberapi_core::oauth::{ClientAuth, DeviceCodeResponse, Grant, OAuth2};
use cyberapi_core::prefs::{AppPrefs, SendPrefs, Timeouts};
use cyberapi_core::send::PreparedRequest;
use cyberapi_http::{HttpEngine, SendError, SendFuture};
use cyberapi_service::{DeviceGrant, Sender};
use cyberapi_store::{MemoryStore, NewCollection};
use gpui_kit::component::select::SelectEvent;
use gpui_kit::component::{IndexPath, Root, Theme, ThemeMode, WindowExt as _};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AnyWindowHandle, AppContext as _, TestAppContext, px, size};
use std::sync::Arc;

struct DummyEngine;
impl HttpEngine for DummyEngine {
    fn send(&self, _: PreparedRequest) -> SendFuture {
        Box::pin(async {
            Err(SendError::Invalid {
                message: "unused".into(),
            })
        })
    }
}

struct ShowingEditor(Entity<AuthEditor>);
impl Render for ShowingEditor {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().p_4().child(self.0.clone())
    }
}

#[gpui_kit::test]
async fn oauth_device_code_and_private_key_jwt_render_and_toggle_mask_in_light_and_dark(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let collection = storage
        .collections()
        .create(NewCollection {
            name: "OAuthUI".into(),
            ..Default::default()
        })
        .await
        .expect("collection");

    for dark in [false, true] {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            AppStore::init(
                storage.clone(),
                Arc::new(DummyEngine),
                AppPrefs::default(),
                Extras::default(),
                cx,
            );
            Theme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
        });
        let workspace = cx.new(|cx| {
            let sender = AppStore::global(cx).sender(cx);
            WorkspaceState::new(sender, collection.clone(), cx)
        });
        cx.run_until_parked();

        let mut editor = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(860.), px(720.)), |window, cx| {
                let auth_editor = cx.new(|cx| AuthEditor::new(AuthFor::Project, workspace, window, cx));
                editor = Some(auth_editor.clone());
                let showing = cx.new(|_| ShowingEditor(auth_editor));
                Root::new(showing, window, cx)
            })
            .into();
        let editor = editor.expect("editor");
        cx.run_until_parked();

        // Switch kind -> OAuth2 (index 6 in PROJECT_KINDS), grant -> DeviceCode (index 4),
        // client_auth -> PrivateKeyJwt (index 2), and oauth_alg -> ES256 (index 6 in ASYMMETRIC).
        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |ed, cx| {
                ed.kind.update(cx, |s, cx| {
                    s.set_selected_index(Some(IndexPath::new(6)), window, cx);
                    cx.emit(SelectEvent::Confirm(Some(6)));
                });
                ed.grant.update(cx, |s, cx| {
                    s.set_selected_index(Some(IndexPath::new(4)), window, cx);
                    cx.emit(SelectEvent::Confirm(Some(4)));
                });
                ed.client_auth.update(cx, |s, cx| {
                    s.set_selected_index(Some(IndexPath::new(2)), window, cx);
                    cx.emit(SelectEvent::Confirm(Some(2)));
                });
                ed.oauth_alg.update(cx, |s, cx| {
                    s.set_selected_index(Some(IndexPath::new(6)), window, cx);
                    cx.emit(SelectEvent::Confirm(Some(6)));
                });
                ed.templated[DEVICE_AUTHORIZATION_URL]
                    .update(cx, |i, cx| i.set_value("https://id.test/device/code", window, cx));
                ed.templated[CLIENT_KEY_ID].update(cx, |i, cx| i.set_value("kid-ui", window, cx));
                ed.templated[CLIENT_PRIVATE_KEY].update(cx, |p, cx| {
                    p.set_value("-----BEGIN PRIVATE KEY-----abc-----END PRIVATE KEY-----", window, cx)
                });
            });
        })
        .expect("update controls");
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);

            assert!(
                window.try_find("oauth-device-url-row").is_some(),
                "device auth URL row should render (dark={dark})"
            );
            assert!(
                window.try_find("oauth-authorize").is_some(),
                "authorize button should render (dark={dark})"
            );
            assert!(
                window.try_find("oauth-private-key-row").is_some(),
                "private_key_jwt input row should render (dark={dark})"
            );

            let built = editor.read(cx).auth(cx);
            let Auth::OAuth2(oauth) = built else {
                panic!("expected OAuth2");
            };
            assert_eq!(oauth.grant, Grant::DeviceCode);
            assert_eq!(oauth.client_auth, ClientAuth::PrivateKeyJwt);
            assert_eq!(oauth.client_assertion_alg, JwtAlgorithm::ES256);
            assert_eq!(oauth.device_authorization_url, "https://id.test/device/code");
            assert_eq!(oauth.client_key_id, "kid-ui");
            assert!(
                editor.read(cx).templated[CLIENT_PRIVATE_KEY]
                    .read(cx)
                    .presentation()
                    .is_masked()
            );
        })
        .expect("window");

        // Toggle mask off and verify masked state flips cleanly.
        cx.update_window(window, |_, window, cx| {
            editor.update(cx, |ed, cx| {
                ed.templated[CLIENT_PRIVATE_KEY].update(cx, |s, cx| s.set_masked(false, window, cx));
            });
            window.render_frame(cx);
            assert!(
                !editor.read(cx).templated[CLIENT_PRIVATE_KEY]
                    .read(cx)
                    .presentation()
                    .is_masked()
            );
        })
        .expect("unmask");
    }
}

#[gpui_kit::test]
async fn device_authorize_dialog_renders_user_code_and_verification_url_in_light_and_dark(cx: &mut TestAppContext) {
    let storage = MemoryStore::new().storage();
    let sender = Sender {
        storage: storage.clone(),
        engine: Arc::new(DummyEngine),
        files: Arc::new(cyberapi_core::template::NoFiles("no files")),
        env: Arc::new(cyberapi_core::template::NoEnv("no env")),
        op: Arc::new(cyberapi_core::template::NoOp("no op")),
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
    let collection = storage
        .collections()
        .create(NewCollection {
            name: "DevDialog".into(),
            ..Default::default()
        })
        .await
        .expect("collection");
    let grant_req = HttpRequest {
        uri: "https://api.example.com/me".into(),
        auth: Auth::from(OAuth2 {
            grant: Grant::DeviceCode,
            device_authorization_url: "https://id.test/device/code".into(),
            token_url: "https://id.test/token".into(),
            client_id: "cli".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    // Build a deterministic DeviceGrant using a local one-shot mock engine.
    struct DeviceInitEngine;
    impl HttpEngine for DeviceInitEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(async {
                let body = br#"{"device_code":"dc-ui","user_code":"WXYZ-5678","verification_uri":"https://id.test/activate","verification_uri_complete":"https://id.test/activate?user_code=WXYZ-5678","expires_in":300,"interval":5}"#.to_vec();
                Ok(cyberapi_core::response::Exchange {
                    status: 200,
                    body_size: body.len() as u64,
                    body,
                    ..Default::default()
                })
            })
        }
    }
    let init_sender = Sender {
        engine: Arc::new(DeviceInitEngine),
        ..sender.clone()
    };
    let grant: DeviceGrant =
        cyberapi_service::prepare_device(&init_sender, &collection.id, &grant_req, &Default::default())
            .await
            .expect("prepare_device");
    assert_eq!(
        grant.response,
        DeviceCodeResponse {
            device_code: "dc-ui".into(),
            user_code: "WXYZ-5678".into(),
            verification_uri: "https://id.test/activate".into(),
            verification_uri_complete: Some("https://id.test/activate?user_code=WXYZ-5678".into()),
            expires_in: 300,
            interval: 5,
        }
    );

    struct DialogHost;
    impl Render for DialogHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full()
        }
    }

    for dark in [false, true] {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
            AppStore::init(
                storage.clone(),
                Arc::new(DummyEngine),
                AppPrefs::default(),
                Extras::default(),
                cx,
            );
            Theme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
        });
        let window: AnyWindowHandle = cx
            .open_window(size(px(800.), px(600.)), |window, cx| {
                let host = cx.new(|_| DialogHost);
                Root::new(host, window, cx)
            })
            .into();
        cx.run_until_parked();

        let (view, done_rx) = cx
            .update_window(window, |_, window, cx| {
                let (tx, rx) = futures::channel::oneshot::channel();
                let rem = cx.theme().font_size;
                let view =
                    cx.new(|cx| DeviceAuthorizeView::new(sender.clone(), grant.clone(), Some(tx), false, window, cx));
                let view_for_dialog = view.clone();
                window.open_dialog(cx, move |dialog, _, cx| {
                    crate::views::design::standard_dialog(dialog, cx)
                        .title(t!("editor.auth_device_dialog_title").to_string())
                        .w(px(460.))
                        .child(crate::views::dialog_body(crate::views::fixed_rem::fixed_rem(
                            rem,
                            view_for_dialog.clone(),
                        )))
                        .footer(
                            gpui_kit::component::dialog::DialogFooter::new().child(
                                gpui_kit::component::dialog::DialogClose::new()
                                    .trigger(|b| b.label(t!("editor.auth_authorize_cancel").to_string())),
                            ),
                        )
                });
                (view, rx)
            })
            .expect("open dialog");
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            window.render_frame(cx);
            assert!(window.try_find("device-user-code").is_some(), "dark={dark}");
            assert!(window.try_find("device-copy-code").is_some(), "dark={dark}");
            assert!(window.try_find("device-verification-uri").is_some(), "dark={dark}");
            assert!(window.try_find("device-open-url").is_some(), "dark={dark}");
            assert_eq!(window.find("device-open-url").disabled(), None, "dark={dark}");
            assert!(window.try_find("device-polling-status").is_some(), "dark={dark}");
            assert_eq!(window.find_all("close").len(), 2, "dark={dark}");
            assert!(window.has_active_dialog(cx));
        })
        .expect("dialog rendered");

        // Defense-in-depth: an unsafe URI scheme disables the Open Browser button.
        cx.update_window(window, |_, _, cx| {
            view.update(cx, |v, cx| v.set_launch_uri_for_test("javascript:alert(1)", cx));
        })
        .expect("update launch uri");
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("device-open-url").disabled(), Some(true), "dark={dark}");
        })
        .expect("disabled button rendered");

        // Closing the dialog drops `DeviceAuthorizeView` and cancels `done_rx`.
        cx.update_window(window, |_, window, cx| {
            window.close_dialog(cx);
            assert!(!window.has_active_dialog(cx));
            window.render_frame(cx);
            window.render_frame(cx);
        })
        .expect("closed");
        drop(view);
        cx.update(|_| {});
        cx.run_until_parked();
        assert!(done_rx.await.is_err(), "closing cancels outcome channel");
        // Verify helper signature compiles and runs cleanly as well.
        let _ = open_device_dialog;
    }
}
