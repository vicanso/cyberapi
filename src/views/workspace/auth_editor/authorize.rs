//! Browser loopback and RFC 8628 device-code OAuth 2.0 authorization flows
//! for [`AuthEditor`].

use super::{AuthEditor, AuthFor, device_dialog};
use cyberapi_core::CollectionId;
use cyberapi_core::model::HttpRequest;
use cyberapi_core::oauth::Grant;
use cyberapi_core::template::Answers;
use futures::future::FutureExt as _;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;
use gpui_kit::{AnyWindowHandle, App, AppContext as _, AsyncApp, Context, WeakEntity, Window};
use rust_i18n::t;
use std::time::Duration;

/// How long the desktop waits for the browser to come back to the loopback.
const AUTHORIZE_WAIT: Duration = Duration::from_secs(180);

/// What the last authorization attempt came to.
pub(super) enum AuthNote {
    Waiting,
    Done,
    Cancelled,
    TimedOut,
    Failed(String),
}

impl AuthNote {
    pub(super) fn text(&self) -> String {
        match self {
            AuthNote::Waiting => t!("editor.auth_authorize_waiting"),
            AuthNote::Done => t!("editor.auth_authorized"),
            AuthNote::Cancelled => t!("editor.auth_authorize_cancelled"),
            AuthNote::TimedOut => t!("editor.auth_authorize_timeout"),
            AuthNote::Failed(text) => return text.clone(),
        }
        .to_string()
    }
}

fn settle(
    this: &WeakEntity<AuthEditor>,
    cx: &mut AsyncApp,
    window: AnyWindowHandle,
    note: AuthNote,
    toast: Option<String>,
    ok: bool,
) {
    if let Some(text) = toast {
        let _ = cx.update_window(window, |_, window, cx| {
            let toast = match ok {
                true => Notification::success(text),
                false => Notification::error(text),
            };
            window.push_notification(toast, cx);
        });
    }
    let _ = this.update(cx, |this, cx| {
        this.authorizing = None;
        this.note = Some(note);
        cx.notify();
    });
}

impl AuthEditor {
    pub(super) fn authorize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.authorizing.is_some() {
            self.authorizing = None;
            self.note = Some(AuthNote::Cancelled);
            cx.notify();
            return;
        }
        if self.grant_now(cx) == Grant::DeviceCode {
            self.authorize_device(window, cx);
        } else if crate::this_build::opens_oauth_browser() {
            self.authorize_browser(window, cx);
        }
    }

    fn synthetic_auth_request(&self, cx: &App) -> (cyberapi_service::Sender, CollectionId, HttpRequest, Answers) {
        let request = HttpRequest {
            uri: "https://127.0.0.1/".into(),
            auth: self.auth(cx),
            ..Default::default()
        };
        let workspace = self.workspace.read(cx);
        let mut sender = workspace.run_sender(cx);
        sender.inherited = Default::default();
        let collection = workspace.collection().id.clone();
        let answers = match &self.owner {
            AuthFor::Api(api) => api.read(cx).typed(cx),
            AuthFor::Folder(_) | AuthFor::Project => Answers::default(),
        };
        (sender, collection, request, answers)
    }

    fn authorize_device(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (sender, collection, request, answers) = self.synthetic_auth_request(cx);
        let window_handle = window.window_handle();
        let polling_sender = sender.clone();
        self.note = Some(AuthNote::Waiting);
        self.authorizing = Some(cx.spawn(async move |this, cx| {
            let prepared = cx
                .background_spawn(async move {
                    cyberapi_service::prepare_device(&sender, &collection, &request, &answers).await
                })
                .await;
            let grant = match prepared {
                Ok(grant) => grant,
                Err(error) => {
                    settle(
                        &this,
                        cx,
                        window_handle,
                        AuthNote::Failed(error.clone()),
                        Some(error),
                        false,
                    );
                    return;
                }
            };
            let rx = match cx.update_window(window_handle, |_, window, cx| {
                device_dialog::open_device_dialog(window, cx, polling_sender, grant)
            }) {
                Ok(rx) => rx,
                Err(_) => return,
            };
            match rx.await {
                Ok(device_dialog::DeviceOutcome::Authorized) => {
                    let text = t!("editor.auth_authorized").to_string();
                    settle(&this, cx, window_handle, AuthNote::Done, Some(text), true);
                }
                Ok(device_dialog::DeviceOutcome::Failed(error)) => {
                    settle(
                        &this,
                        cx,
                        window_handle,
                        AuthNote::Failed(error.clone()),
                        Some(error),
                        false,
                    );
                }
                Err(_) => settle(&this, cx, window_handle, AuthNote::Cancelled, None, false),
            }
        }));
        cx.notify();
    }

    fn authorize_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (sender, collection, request, answers) = self.synthetic_auth_request(cx);
        let window = window.window_handle();
        let exchanging = sender.clone();
        self.note = Some(AuthNote::Waiting);
        self.authorizing = Some(cx.spawn(async move |this, cx| {
            let prepared = cx
                .background_spawn(async move {
                    cyberapi_service::prepare_code(&sender, &collection, &request, &answers).await
                })
                .await;
            let grant = match prepared {
                Ok(grant) => grant,
                Err(error) => {
                    settle(&this, cx, window, AuthNote::Failed(error.clone()), Some(error), false);
                    return;
                }
            };
            let listening = match this.update(cx, |_, cx| {
                crate::this_build::listen_oauth(grant.port(), grant.state.clone(), grant.is_implicit(), cx)
            }) {
                Ok(task) => task,
                Err(_) => return,
            };
            let listened = match listening.await {
                Ok(listened) => listened,
                Err(error) => {
                    settle(&this, cx, window, AuthNote::Failed(error.clone()), Some(error), false);
                    return;
                }
            };
            let bound = listened.port();
            let url = match grant.authorize_url(bound) {
                Ok(url) => url,
                Err(error) => {
                    drop(listened);
                    settle(&this, cx, window, AuthNote::Failed(error.clone()), Some(error), false);
                    return;
                }
            };
            cx.update(|cx| cx.open_url(&url));
            let callback = match futures::future::select(
                listened.finish().boxed_local(),
                cx.background_executor().timer(AUTHORIZE_WAIT).boxed_local(),
            )
            .await
            {
                futures::future::Either::Left((callback, _)) => callback,
                futures::future::Either::Right((_, waiting)) => {
                    drop(waiting);
                    let text = t!("editor.auth_authorize_timeout").to_string();
                    settle(&this, cx, window, AuthNote::TimedOut, Some(text), false);
                    return;
                }
            };
            let callback = match callback {
                Ok(callback) => callback,
                Err(error) => {
                    settle(&this, cx, window, AuthNote::Failed(error.clone()), Some(error), false);
                    return;
                }
            };
            let authorized = cx
                .background_spawn(async move {
                    match callback {
                        crate::this_build::OauthCallback::Code(code) => {
                            cyberapi_service::exchange_code(&exchanging, &grant, bound, &code).await
                        }
                        crate::this_build::OauthCallback::Token(token) => {
                            cyberapi_service::keep_token(&exchanging, &grant, token).await;
                            Ok(())
                        }
                    }
                })
                .await;
            match authorized {
                Ok(()) => {
                    let text = t!("editor.auth_authorized").to_string();
                    settle(&this, cx, window, AuthNote::Done, Some(text), true);
                }
                Err(error) => settle(&this, cx, window, AuthNote::Failed(error.clone()), Some(error), false),
            }
        }));
        cx.notify();
    }
}
