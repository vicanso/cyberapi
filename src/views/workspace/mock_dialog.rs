//! G2 / R8: the project's mock server: port, simulated latency, Start / Stop,
//! where it listens, how many APIs answer with examples or response schemas,
//! and the requests it answered, newest first. Closing the dialog leaves it
//! running; it stops with the project.

use crate::states::{MockState, WorkspaceState};
use crate::views::design::tabular_nums;
use cyberapi_core::mock::Heard;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px, rems,
};
use rust_i18n::t;

pub fn open_mock_dialog(workspace: Entity<WorkspaceState>, window: &mut Window, cx: &mut App) {
    let mock = workspace.update(cx, |workspace, cx| workspace.mock(cx));
    let view = cx.new(|cx| MockView::new(mock, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        crate::views::design::standard_dialog(dialog, cx)
            .title(t!("mock.title").to_string())
            .w(px(640.))
            .on_ok(|_, _, _| false)
            .child(crate::views::dialog_body(view.clone()))
            .footer(
                DialogFooter::new().child(
                    Button::new("mock-close")
                        .label(t!("common.close").to_string())
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    });
}

struct MockView {
    mock: Entity<MockState>,
    port: Entity<InputState>,
    delay: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl MockView {
    fn new(mock: Entity<MockState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (current_port, current_delay) = {
            let state = mock.read(cx);
            (state.port(), state.delay_ms())
        };
        let port = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(crate::states::MOCK_PORT.to_string())
                .default_value(current_port.to_string())
        });
        let delay = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("0")
                .default_value(current_delay.to_string())
        });
        let subscriptions = vec![
            cx.observe(&mock, |_, _, cx| cx.notify()),
            cx.subscribe(&port, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change)
                    && let Ok(port) = input.read(cx).value().trim().parse::<u16>()
                {
                    this.mock.update(cx, |mock, cx| mock.set_port(port, cx));
                }
            }),
            cx.subscribe(&delay, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let raw = input.read(cx).value();
                    let trimmed = raw.trim();
                    let typed = if trimmed.is_empty() {
                        Some(0)
                    } else {
                        trimmed.parse::<u64>().ok()
                    };
                    if let Some(ms) = typed {
                        this.mock.update(cx, |mock, cx| mock.set_delay_ms(ms, cx));
                    }
                }
            }),
        ];
        Self {
            mock,
            port,
            delay,
            _subscriptions: subscriptions,
        }
    }

    fn render_control(&self, address: Option<&str>, starting: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let delay_field = h_flex()
            .gap_1p5()
            .items_center()
            .flex_none()
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(t!("mock.delay").to_string()),
            )
            .child(div().w(rems(5.7)).child(Input::new(&self.delay).small()));

        match address {
            Some(address) => {
                let copied = address.to_string();
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_sm()
                            .font_family(theme.mono_font_family.clone())
                            .child(crate::views::ellipsis_text(address.to_string())),
                    )
                    .child(
                        Button::new("mock-copy")
                            .ghost()
                            .small()
                            .icon(IconName::Copy)
                            .tooltip(t!("mock.copy").to_string())
                            .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))),
                    )
                    .child(div().flex_1())
                    .child(delay_field)
                    .child(
                        Button::new("mock-stop")
                            .danger()
                            .small()
                            .label(t!("mock.stop").to_string())
                            .on_click(cx.listener(|this, _, _, cx| this.mock.update(cx, |mock, cx| mock.stop(cx)))),
                    )
                    .into_any_element()
            }
            None => h_flex()
                .gap_2()
                .items_center()
                .child(div().text_sm().child(t!("mock.port").to_string()))
                .child(div().w(rems(6.0)).child(Input::new(&self.port).small()))
                .child(delay_field)
                .child(div().flex_1())
                .child(
                    Button::new("mock-start")
                        .primary()
                        .small()
                        .label(t!("mock.start").to_string())
                        .loading(starting)
                        .on_click(cx.listener(|this, _, _, cx| this.mock.update(cx, |mock, cx| mock.start(cx)))),
                )
                .into_any_element(),
        }
    }
}

fn render_server_url_card(url: String, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (muted, border, mono) = (theme.muted_foreground, theme.border, theme.mono_font_family.clone());
    let copied = url.clone();
    v_flex()
        .gap_1p5()
        .p_2p5()
        .border_1()
        .border_color(border)
        .rounded(theme.radius)
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(t!("mock.server_url").to_string()),
        )
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_sm()
                        .font_family(mono)
                        .child(crate::views::ellipsis_text(url)),
                )
                .child(
                    Button::new("mock-copy-server")
                        .ghost()
                        .small()
                        .icon(IconName::Copy)
                        .tooltip(t!("mock.copy").to_string())
                        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(t!("mock.server_hint").to_string()),
        )
        .into_any_element()
}

fn render_heard_row(index: usize, heard: &Heard, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (muted, border, info) = (theme.muted_foreground, theme.border, theme.info);
    let when = jiff::Timestamp::from_millisecond(heard.at)
        .map(|at| {
            at.to_zoned_datetime(jiff::tz::TimeZone::system())
                .strftime("%H:%M:%S")
                .to_string()
        })
        .unwrap_or_default();
    let status_color = if heard.status < 400 {
        theme.success
    } else if heard.status < 500 {
        theme.warning
    } else {
        theme.danger
    };
    let is_schema = heard.source.as_deref() == Some("schema");
    let delay_label = (heard.delay_ms > 0).then(|| format!("{} ms", heard.delay_ms));

    h_flex()
        .id(("mock-heard", index))
        .gap_2()
        .py_1()
        .border_t_1()
        .border_color(border)
        .text_xs()
        .items_center()
        .child(
            div()
                .w(rems(4.5))
                .flex_none()
                .text_color(muted)
                .font_features(tabular_nums())
                .child(when),
        )
        .child(div().w(rems(3.8)).flex_none().child(heard.method.clone()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .child(crate::views::ellipsis_text(heard.path.clone())),
        )
        .when(is_schema, |this| {
            this.child(
                div()
                    .px_1p5()
                    .py_0p5()
                    .rounded_sm()
                    .bg(info.opacity(0.14))
                    .text_color(info)
                    .flex_none()
                    .child(t!("mock.source_schema").to_string()),
            )
        })
        .when_some(delay_label, |this, ms| {
            this.child(div().flex_none().text_color(muted).child(ms))
        })
        .child(
            div()
                .w(rems(2.6))
                .flex_none()
                .text_color(status_color)
                .font_features(tabular_nums())
                .child(heard.status.to_string()),
        )
        .child(
            div()
                .w(rems(8.5))
                .flex_none()
                .overflow_hidden()
                .text_color(muted)
                .child(crate::views::ellipsis_text(heard.api.clone().unwrap_or_default())),
        )
        .into_any_element()
}

impl Render for MockView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mock = self.mock.read(cx);
        let server_url = mock.server_url(cx);
        let (address, starting, error) = (mock.address(), mock.starting(), mock.error().map(str::to_string));
        let counts = mock.counts();
        let heard = mock.heard().to_vec();
        let serves_local = crate::this_build::serves_mocks();
        let theme = cx.theme();
        let (muted, danger) = (theme.muted_foreground, theme.danger);
        let control = self.render_control(address.as_deref(), starting, cx);
        let rows: Vec<AnyElement> = heard
            .iter()
            .enumerate()
            .map(|(index, heard)| render_heard_row(index, heard, cx))
            .collect();
        let answering_text = if counts.with_schema > 0 {
            t!(
                "mock.answering_detail",
                apis = counts.apis,
                answering = counts.answering,
                examples = counts.with_examples,
                schemas = counts.with_schema
            )
            .to_string()
        } else {
            t!("mock.answering", apis = counts.apis, answering = counts.answering).to_string()
        };

        v_flex()
            .gap_3()
            .when_some(server_url.clone(), |this, url| {
                this.child(render_server_url_card(url, cx))
            })
            .when(serves_local, |this| {
                this.child(div().text_sm().text_color(muted).child(t!("mock.about").to_string()))
                    .child(control)
                    .when_some(error, |this, error| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(danger)
                                .child(t!("mock.failed", why = error).to_string()),
                        )
                    })
            })
            .when(address.is_some() || server_url.is_some() || counts.apis > 0, |this| {
                this.child(div().text_xs().text_color(muted).child(answering_text))
            })
            .when(address.is_some(), |this| {
                this.child(
                    v_flex()
                        .gap_1()
                        .child(div().text_sm().child(t!("mock.heard").to_string()))
                        .child(match rows.is_empty() {
                            true => div()
                                .py_3()
                                .text_xs()
                                .text_color(muted)
                                .child(t!("mock.none_heard").to_string())
                                .into_any_element(),
                            false => div()
                                .id("mock-log")
                                .max_h(px(260.))
                                .overflow_y_scroll()
                                .child(v_flex().children(rows))
                                .into_any_element(),
                        }),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Extras;
    use crate::states::AppStore;
    use cyberapi_core::assertions::{Assertion, Subject};
    use cyberapi_core::model::{HttpMethod, HttpRequest};
    use cyberapi_core::prefs::{AppPrefs, SendPrefs, Timeouts};
    use cyberapi_core::template::NoFiles;
    use cyberapi_http::{HttpEngine, PreparedRequest, SendFuture};
    use cyberapi_service::Sender;
    use cyberapi_store::{MemoryStore, NewCollection};
    use gpui_kit::component::Root;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AnyWindowHandle, TestAppContext, size};
    use std::sync::Arc;

    struct NoEngine;

    impl HttpEngine for NoEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(std::future::pending())
        }
    }

    #[gpui_kit::test]
    async fn mock_view_updates_delay_and_renders_schema_counts(cx: &mut TestAppContext) {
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
        let collection = pollster::block_on(storage.collections().create(NewCollection {
            name: "p".into(),
            ..Default::default()
        }))
        .expect("create collection");
        let inserted = pollster::block_on(storage.tree().create_api(collection.id.clone(), None, "users".into()))
            .expect("create api");
        let api_id = inserted.item.id;
        pollster::block_on(storage.tree().save_request(
            collection.id.clone(),
            api_id,
            HttpRequest {
                method: HttpMethod::Get,
                uri: "/users".into(),
                assertions: vec![Assertion {
                    enabled: true,
                    subject: Subject::Schema,
                    expected: r#"{"type":"object","properties":{"email":{"type":"string"}}}"#.into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
        ))
        .expect("save request");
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
        let mock = workspace.update(cx, |ws, cx| ws.mock(cx));

        let mut view = None;
        let window: AnyWindowHandle = cx
            .open_window(size(px(680.), px(520.)), |window, cx| {
                let mv = cx.new(|cx| MockView::new(mock.clone(), window, cx));
                view = Some(mv.clone());
                Root::new(mv, window, cx)
            })
            .into();
        let view = view.expect("mock view");
        cx.run_until_parked();

        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(mock.read(cx).counts().with_schema, 1);
            let delay_input = view.read(cx).delay.clone();
            delay_input.update(cx, |input, cx| {
                input.set_value("", window, cx);
                input.focus(window, cx);
            });
            window.render_frame(cx);
            window.input("250", cx);
            window.render_frame(cx);
        })
        .expect("render mock view");
        cx.run_until_parked();
        cx.read(|cx| {
            assert_eq!(mock.read(cx).delay_ms(), 250);
        });
    }
}
