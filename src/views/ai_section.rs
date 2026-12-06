//! H3: Desktop-local OpenAI-compatible AI configuration panel inside Settings.

use crate::ai_local::AiLocalConfig;
use crate::states::{AppStore, test_local_ai_connection};
use crate::views::settings::setting_row;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Window, div,
};
use rust_i18n::t;

/// Settings panel for configuring an optional OpenAI-compatible desktop AI
/// provider (stored in `<data_dir>/ai.json` with encrypted key).
pub struct AiSection {
    enabled: bool,
    endpoint: Entity<InputState>,
    model: Entity<InputState>,
    api_key: Entity<InputState>,
    testing: bool,
    test_outcome: Option<Result<String, String>>,
    _subscriptions: Vec<Subscription>,
}

impl AiSection {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let ai_state = AppStore::global(cx).ai().clone();
        let initial = ai_state.read(cx).local().clone();
        let endpoint = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://api.openai.com/v1")
                .default_value(initial.endpoint.clone())
        });
        let model = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("gpt-4o-mini")
                .default_value(initial.model.clone())
        });
        let api_key = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("sk-…")
                .default_value(initial.api_key.clone())
        });
        let subscriptions = vec![
            cx.observe(&ai_state, |_, _, cx| cx.notify()),
            cx.subscribe_in(&endpoint, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.test_outcome = None;
                    cx.notify();
                }
            }),
            cx.subscribe_in(&model, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.test_outcome = None;
                    cx.notify();
                }
            }),
        ];
        Self {
            enabled: initial.enabled,
            endpoint,
            model,
            api_key,
            testing: false,
            test_outcome: None,
            _subscriptions: subscriptions,
        }
    }

    fn current_config(&self, cx: &Context<Self>) -> AiLocalConfig {
        AiLocalConfig {
            enabled: self.enabled,
            endpoint: self.endpoint.read(cx).value().trim().to_string(),
            model: self.model.read(cx).value().trim().to_string(),
            api_key: self.api_key.read(cx).value().to_string(),
        }
    }

    fn persist(&mut self, notify: bool, window: &mut Window, cx: &mut Context<Self>) {
        let cfg = self.current_config(cx);
        if cfg.enabled && (cfg.endpoint.is_empty() || cfg.model.is_empty()) {
            if notify {
                window.push_notification(Notification::warning(t!("settings.ai_save_missing").to_string()), cx);
            }
            return;
        }
        let ai = AppStore::global(cx).ai().clone();
        ai.update(cx, |ai, cx| ai.set_local(cfg, cx));
        if notify {
            window.push_notification(Notification::success(t!("ai.saved").to_string()), cx);
        }
        cx.notify();
    }

    fn test_connection(&mut self, cx: &mut Context<Self>) {
        if self.testing {
            return;
        }
        let cfg = self.current_config(cx);
        self.testing = true;
        self.test_outcome = None;
        cx.notify();
        let engine = AppStore::global(cx).sender(cx).engine;
        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_spawn(test_local_ai_connection(engine, cfg.endpoint, cfg.model, cfg.api_key))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.testing = false;
                this.test_outcome = Some(outcome);
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for AiSection {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let server_fallback = !self.enabled
            && AppStore::global(cx)
                .server()
                .is_some_and(|srv| srv.read(cx).ai_status().enabled);

        v_flex()
            .gap_1()
            .child(setting_row(
                t!("settings.ai_enable").to_string(),
                Some(t!("settings.ai_enable_desc").to_string()),
                Switch::new("settings-ai-enabled")
                    .checked(self.enabled)
                    .on_click(cx.listener(|this, checked: &bool, window, cx| {
                        this.enabled = *checked;
                        this.persist(false, window, cx);
                        cx.notify();
                    })),
                cx,
            ))
            .child(setting_row(
                t!("settings.ai_endpoint").to_string(),
                Some(t!("settings.ai_endpoint_desc").to_string()),
                Input::new(&self.endpoint).small(),
                cx,
            ))
            .child(setting_row(
                t!("settings.ai_model").to_string(),
                Some(t!("settings.ai_model_desc").to_string()),
                Input::new(&self.model).small(),
                cx,
            ))
            .child(setting_row(
                t!("settings.ai_api_key").to_string(),
                Some(t!("settings.ai_api_key_desc").to_string()),
                Input::new(&self.api_key).small().mask_toggle(),
                cx,
            ))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .py_2()
                    .child(
                        Button::new("settings-ai-test")
                            .outline()
                            .small()
                            .loading(self.testing)
                            .disabled(self.testing)
                            .label(t!("ai.test_connection").to_string())
                            .on_click(cx.listener(|this, _, _, cx| this.test_connection(cx))),
                    )
                    .child(
                        Button::new("settings-ai-save")
                            .primary()
                            .small()
                            .label(t!("common.save").to_string())
                            .on_click(cx.listener(|this, _, window, cx| this.persist(true, window, cx))),
                    ),
            )
            .when_some(self.test_outcome.as_ref(), |col, outcome| {
                let alert = match outcome {
                    Ok(model) => Alert::success("settings-ai-test-result", t!("ai.test_ok", model = model).to_string()),
                    Err(reason) => Alert::error(
                        "settings-ai-test-result",
                        t!("ai.test_failed", reason = reason).to_string(),
                    ),
                };
                col.child(div().pt_1().child(alert))
            })
            .when(server_fallback, |col| {
                col.child(div().pt_1().child(Alert::info(
                    "settings-ai-fallback",
                    t!("settings.ai_server_fallback_note").to_string(),
                )))
            })
            .child(
                div()
                    .pt_2()
                    .text_xs()
                    .text_color(muted)
                    .child(t!("settings.ai_privacy_note").to_string()),
            )
    }
}
