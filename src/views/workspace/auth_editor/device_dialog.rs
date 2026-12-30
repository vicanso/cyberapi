//! RFC 8628 Device Authorization Grant modal (`Grant::DeviceCode`), usable on
//! both desktop and web.

use crate::views::fixed_rem::fixed_rem;
use cyberapi_service::{DeviceGrant, DevicePollStep, Sender, poll_device_once};
use futures::channel::oneshot;
use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{DialogClose, DialogFooter};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::{
    App, AppContext as _, ClipboardItem, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Styled as _, Task, Window, div, rems,
};
use rust_i18n::t;
use web_time::{Duration, Instant};

/// Outcome delivered back to [`super::AuthEditor`] when the device dialog completes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum DeviceOutcome {
    Authorized,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DeviceStatus {
    Polling { interval_secs: u64, slowed_down: bool },
    Failed(String),
}

/// Opens the Device Authorization dialog and polls `grant.login.token_url`
/// until authorized, cancelled, expired, or denied.
pub(super) fn open_device_dialog(
    window: &mut Window,
    cx: &mut App,
    sender: Sender,
    grant: DeviceGrant,
) -> oneshot::Receiver<DeviceOutcome> {
    let (done_tx, done_rx) = oneshot::channel();
    let rem = cx.theme().font_size;
    let view = cx.new(|cx| DeviceAuthorizeView::new(sender, grant, Some(done_tx), true, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        crate::views::design::standard_dialog(dialog, cx)
            .title(t!("editor.auth_device_dialog_title").to_string())
            .w(rems(33.).to_pixels(rem))
            .child(crate::views::dialog_body(fixed_rem(rem, view.clone())))
            .footer(DialogFooter::new().child(
                DialogClose::new().trigger(|button| button.label(t!("editor.auth_authorize_cancel").to_string())),
            ))
            .on_ok(|_, _, _| false)
    });
    done_rx
}

pub(super) struct DeviceAuthorizeView {
    user_code: String,
    verification_uri: String,
    launch_uri: String,
    status: DeviceStatus,
    copied: bool,
    done_tx: Option<oneshot::Sender<DeviceOutcome>>,
    _polling: Option<Task<()>>,
}

impl DeviceAuthorizeView {
    pub(super) fn new(
        sender: Sender,
        grant: DeviceGrant,
        done_tx: Option<oneshot::Sender<DeviceOutcome>>,
        start_poll: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let user_code = grant.response.user_code.clone();
        let verification_uri = grant.response.verification_uri.clone();
        let launch_uri = grant
            .response
            .verification_uri_complete
            .clone()
            .unwrap_or_else(|| verification_uri.clone());
        let interval_secs = grant.response.interval.max(1);
        let handle = window.window_handle();
        let polling = start_poll.then(|| {
            cx.spawn(async move |this, cx| {
                let mut interval = interval_secs;
                let max_wait = Duration::from_secs(grant.response.expires_in.max(1));
                let started = Instant::now();
                loop {
                    let elapsed = started.elapsed();
                    if elapsed >= max_wait {
                        let msg = "OAuth 2.0: the device code has expired".to_string();
                        let _ = this.update(cx, |this, cx| {
                            this.status = DeviceStatus::Failed(msg.clone());
                            if let Some(tx) = this.done_tx.take() {
                                let _ = tx.send(DeviceOutcome::Failed(msg));
                            }
                            cx.notify();
                        });
                        break;
                    }
                    let wait = Duration::from_secs(interval).min(max_wait - elapsed);
                    cx.background_executor().timer(wait).await;
                    let step = cx
                        .background_spawn({
                            let sender = sender.clone();
                            let grant = grant.clone();
                            async move { poll_device_once(&sender, &grant, interval).await }
                        })
                        .await;
                    match step {
                        Ok(DevicePollStep::Authorized) => {
                            let _ = this.update(cx, |this, _| {
                                if let Some(tx) = this.done_tx.take() {
                                    let _ = tx.send(DeviceOutcome::Authorized);
                                }
                            });
                            let _ = cx.update_window(handle, |_, window, cx| {
                                window.close_dialog(cx);
                            });
                            break;
                        }
                        Ok(DevicePollStep::Pending {
                            interval_secs: next,
                            slowed_down,
                        }) => {
                            interval = next;
                            let _ = this.update(cx, |this, cx| {
                                this.status = DeviceStatus::Polling {
                                    interval_secs: next,
                                    slowed_down,
                                };
                                cx.notify();
                            });
                        }
                        Err(why) => {
                            let _ = this.update(cx, |this, cx| {
                                this.status = DeviceStatus::Failed(why.clone());
                                if let Some(tx) = this.done_tx.take() {
                                    let _ = tx.send(DeviceOutcome::Failed(why));
                                }
                                cx.notify();
                            });
                            break;
                        }
                    }
                }
            })
        });
        Self {
            user_code,
            verification_uri,
            launch_uri,
            status: DeviceStatus::Polling {
                interval_secs,
                slowed_down: false,
            },
            copied: false,
            done_tx,
            _polling: polling,
        }
    }

    #[cfg(test)]
    pub(super) fn set_launch_uri_for_test(&mut self, uri: impl Into<String>, cx: &mut gpui_kit::Context<Self>) {
        self.launch_uri = uri.into();
        cx.notify();
    }
}

impl Render for DeviceAuthorizeView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, border, danger, mono, bg) = (
            theme.muted_foreground,
            theme.border,
            theme.danger,
            theme.mono_font_family.clone(),
            theme.secondary,
        );
        let code_for_copy = self.user_code.clone();
        let url_for_open = self.launch_uri.clone();
        let copied = self.copied;

        v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child(t!("editor.auth_device_dialog_hint").to_string()),
            )
            .child(
                v_flex()
                    .gap_1p5()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(muted)
                            .child(t!("editor.auth_device_user_code").to_string()),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .px_3()
                            .py_2()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(border)
                            .bg(bg)
                            .items_center()
                            .child(
                                div()
                                    .id("device-user-code")
                                    .test_support()
                                    .flex_1()
                                    .min_w_0()
                                    .text_lg()
                                    .font_bold()
                                    .font_family(mono)
                                    .child(self.user_code.clone()),
                            )
                            .child(
                                Button::new("device-copy-code")
                                    .outline()
                                    .small()
                                    .icon(Icon::new(if copied { IconName::Check } else { IconName::Copy }))
                                    .label(t!("common.copy").to_string())
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(code_for_copy.clone()));
                                        this.copied = true;
                                        window.push_notification(
                                            Notification::success(t!("editor.auth_device_code_copied").to_string()),
                                            cx,
                                        );
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .gap_1p5()
                    .child(
                        div()
                            .text_xs()
                            .font_medium()
                            .text_color(muted)
                            .child(t!("editor.auth_device_verification_uri").to_string()),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .id("device-verification-uri")
                                    .test_support()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_xs()
                                    .child(crate::views::ellipsis_text(self.verification_uri.clone())),
                            )
                            .child(
                                Button::new("device-open-url")
                                    .primary()
                                    .small()
                                    .disabled(!cyberapi_core::oauth::is_http_url(&self.launch_uri))
                                    .icon(Icon::new(IconName::ExternalLink))
                                    .label(t!("editor.auth_device_open_browser").to_string())
                                    .on_click(move |_, _, cx| {
                                        if cyberapi_core::oauth::is_http_url(&url_for_open) {
                                            cx.open_url(&url_for_open);
                                        }
                                    }),
                            ),
                    ),
            )
            .child(match &self.status {
                DeviceStatus::Polling {
                    interval_secs,
                    slowed_down,
                } => h_flex()
                    .id("device-polling-status")
                    .test_support()
                    .gap_2()
                    .items_center()
                    .text_xs()
                    .text_color(muted)
                    .child(Spinner::new().small())
                    .child(if *slowed_down {
                        t!("editor.auth_device_slow_down", seconds = interval_secs).to_string()
                    } else {
                        t!("editor.auth_device_polling", seconds = interval_secs).to_string()
                    })
                    .into_any_element(),
                DeviceStatus::Failed(message) => div()
                    .id("device-polling-status")
                    .test_support()
                    .text_xs()
                    .text_color(danger)
                    .child(message.clone())
                    .into_any_element(),
            })
    }
}
