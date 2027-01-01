//! Request send orchestration, prompt/file picking, and missing-extraction producer sends.

use super::super::prompt_dialog::open_prompt_dialog;
use super::RequestEditor;
use crate::this_build;
use crate::views::open_variables_dialog;
use cyberapi_core::import::parse_uri_into_query;
use cyberapi_core::model::{ContentType, HttpMethod, HttpRequest, VariableCategory, split_env_prefix};
use cyberapi_core::send::{self};
use cyberapi_core::template::Answers;
use gpui_kit::component::button::Button;
use gpui_kit::component::notification::Notification;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Context, InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use rust_i18n::t;
use std::borrow::Cow;
use std::collections::HashMap;

fn format_unresolved_vars(unresolved: &[String]) -> String {
    unresolved
        .iter()
        .map(|name| format!("{{{{{name}}}}}"))
        .collect::<Vec<_>>()
        .join(", ")
}

impl RequestEditor {
    /// F5.1: sends — after asking for what its `prompt`s (D1) and its
    /// `openFile` need, and in production whether it should (D6) — or
    /// cancels the request on its way.
    pub fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush(cx);
        let api = self.api.read(cx);
        // E1 / E2: on an open socket or call, the message goes. While it is
        // still connecting, this cancels it.
        if api.sending_since().is_some() && !api.socket_open() && !api.call_open() {
            self.api
                .update(cx, |api, cx| api.send_or_cancel(Answers::default(), cx));
            return;
        }
        // A10: when the API has a request schema, check the JSON body before
        // sending and warn without blocking.
        if api.sending_since().is_none()
            && api.request().method.has_body()
            && api.request().content_type == ContentType::Json
            && let Some(schema) = self.active_request_schema(cx)
            && let Some(problem) = send::request_schema_problem_with_schemas(
                &api.request().body,
                &schema,
                &self.workspace.read(cx).project_settings().schemas,
            )
        {
            window.push_notification(
                Notification::warning(t!("editor.schema_problem", why = problem).to_string()),
                cx,
            );
        }
        // Warn without blocking when the request still references undefined `{{variable}}`s.
        if self.api.read(cx).sending_since().is_none() {
            let unresolved = self.unresolved_variables(cx);
            if !unresolved.is_empty() {
                let vars = format_unresolved_vars(&unresolved);
                window.push_notification(
                    Notification::warning(t!("editor.unresolved_variables_warning", vars = vars).to_string()),
                    cx,
                );
            }
        }
        let api = self.api.read(cx);
        // D6: what starts — not a message on what is open — in production.
        let workspace = self.workspace.read(cx);
        let effective_env = api.effective_environment(workspace);
        if api.sending_since().is_none()
            && workspace.asks_before_in(api.request(), effective_env.map(|env| &env.id), cx)
        {
            let request = api.request();
            let resolved_uri = workspace.resolved_uri_for(api.api(), request, effective_env.map(|env| &env.id));
            let what = match (request.content_type, request.method) {
                (ContentType::GraphQl, HttpMethod::Get | HttpMethod::Post) => format!("mutation {resolved_uri}"),
                (_, method) => format!("{} {resolved_uri}", method.as_str()),
            };
            let environment = effective_env
                .map(|environment| environment.name.clone())
                .unwrap_or_default();
            let (editor, workspace) = (cx.entity().downgrade(), self.workspace.downgrade());
            super::super::production_confirm::confirm_production(
                environment,
                what,
                window,
                cx,
                move |stop, window, cx| {
                    if stop {
                        let _ = workspace.update(cx, |workspace, cx| workspace.stop_asking(cx));
                    }
                    let _ = editor.update(cx, |editor, cx| editor.send_unasked(window, cx));
                },
            );
            return;
        }
        self.send_unasked(window, cx);
    }

    /// Sends, once whatever asks first (D6) has.
    fn send_unasked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let api = self.api.read(cx);
        let workspace = self.workspace.read(cx);
        let inherited = workspace.inherited(api.api());
        let effective_env = api.effective_environment(workspace).map(|env| &env.id);
        let needs = send::needs_with_host_mappings(
            api.request(),
            &workspace.global_headers_for(effective_env),
            &inherited,
            crate::states::active_host_mappings(cx),
        );
        let picks_file = needs.picks_file && this_build::reads_files();
        if needs.prompts.is_empty() {
            self.pick_and_send(picks_file, HashMap::new(), cx);
            return;
        }
        let typed = api.typed(cx).prompts;
        let editor = cx.entity().downgrade();
        open_prompt_dialog(window, cx, needs.prompts, &typed, move |prompts, _, cx| {
            let _ = editor.update(cx, |editor, cx| editor.pick_and_send(picks_file, prompts, cx));
        });
    }

    /// Sends with what was typed for its `prompt`s — after asking for the
    /// file an `openFile` needs, when it needs one.
    fn pick_and_send(&mut self, picks_file: bool, prompts: HashMap<String, String>, cx: &mut Context<Self>) {
        // E1: a message on the open WebSocket; files are not asked for.
        if self.api.read(cx).socket_open() {
            self.api
                .update(cx, |api, cx| api.send_message(Answers { file: None, prompts }, cx));
            return;
        }
        // E2: a message on the open gRPC call.
        if self.api.read(cx).call_open() {
            self.api
                .update(cx, |api, cx| api.send_grpc_message(Answers { file: None, prompts }, cx));
            return;
        }
        if !picks_file {
            self.api
                .update(cx, |api, cx| api.send_or_cancel(Answers { file: None, prompts }, cx));
            return;
        }
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        let api = self.api.downgrade();
        cx.spawn(async move |_, cx| {
            let file = match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let file = file.map(|path| path.display().to_string());
            let _ = api.update(cx, |api, cx| api.send_or_cancel(Answers { file, prompts }, cx));
        })
        .detach();
    }

    /// Ticks while a request is out, for the time it has taken: once a
    /// second while a stream is open, which may be for hours (PERF-6).
    pub(super) fn follow_sending(&mut self, cx: &mut Context<Self>) {
        let sending = self.api.read(cx).sending_since().is_some();
        if sending && self.ticker.is_none() {
            self.ticker = Some(cx.spawn(async move |this, cx| {
                let mut tick = super::super::waited_tick(false);
                loop {
                    cx.background_executor().timer(tick).await;
                    let Ok(live) = this.update(cx, |this, cx| {
                        cx.notify();
                        this.api.read(cx).live().is_some()
                    }) else {
                        return;
                    };
                    tick = super::super::waited_tick(live);
                }
            }));
        } else if !sending {
            self.ticker = None;
        }
    }

    fn live_request_draft<'a>(&self, request: &'a HttpRequest, cx: &App) -> Cow<'a, HttpRequest> {
        let full_uri = self.current_full_uri(cx);
        if full_uri == request.uri {
            return Cow::Borrowed(request);
        }
        let mut draft = request.clone();
        if self.query_in_url {
            let (clean_uri, parsed_query) = parse_uri_into_query(&full_uri, &request.query);
            draft.uri = clean_uri;
            draft.query = parsed_query;
        } else {
            draft.uri = full_uri;
        }
        Cow::Owned(draft)
    }

    /// R7: missing extractions referenced by this request that come from
    /// another API's enabled extraction and currently have no value.
    pub(super) fn missing_extractions(&self, cx: &App) -> Vec<cyberapi_core::assertions::MissingExtraction> {
        let api = self.api.read(cx);
        let workspace = self.workspace.read(cx);
        let effective_env = api.effective_environment(workspace).map(|env| &env.id);
        let draft = self.live_request_draft(api.request(), cx);
        workspace.missing_extractions(api.api(), draft.as_ref(), effective_env, cx)
    }

    /// Unique undefined `{{variable}}` names across the live request draft
    /// (excluding variables owned by `missing_extractions` and built-in/shared calls).
    pub(super) fn unresolved_variables(&self, cx: &App) -> Vec<String> {
        let api = self.api.read(cx);
        let workspace = self.workspace.read(cx);
        let effective_env = api.effective_environment(workspace).map(|env| &env.id);
        let draft = self.live_request_draft(api.request(), cx);
        workspace.unresolved_variables(api.api(), draft.as_ref(), effective_env, cx)
    }

    fn unresolved_variables_category(&self, unresolved: &[String], cx: &App) -> VariableCategory {
        let full_uri = self.current_full_uri(cx);
        if let (Some(prefix), _) = split_env_prefix(full_uri.trim())
            && unresolved.iter().any(|name| name == prefix)
        {
            return VariableCategory::Environment;
        }
        let workspace = self.workspace.read(cx);
        if unresolved
            .iter()
            .any(|name| workspace.has_environment_variable_named(name))
        {
            return VariableCategory::Environment;
        }
        VariableCategory::Custom
    }

    /// Compact, non-intrusive bar below the URL bar listing undefined
    /// `{{variable}}` names with a quick shortcut to open the Variables dialog.
    pub(super) fn render_unresolved_variables(
        &self,
        unresolved: &[String],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, warning) = (theme.muted_foreground, theme.warning);
        let hairline = crate::views::design::subtle_hairline(cx);
        let bg = warning.opacity(0.06);
        let vars_text = format_unresolved_vars(unresolved);
        let message = t!("editor.unresolved_variables", vars = vars_text).to_string();
        let tip = message.clone();
        let category = self.unresolved_variables_category(unresolved, cx);
        h_flex()
            .id("unresolved-variables-banner")
            .flex_none()
            .min_h(px(32.))
            .py_1()
            .px_3()
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(hairline)
            .bg(bg)
            .child(Icon::new(IconName::TriangleAlert).xsmall().text_color(warning))
            .child(
                div()
                    .id("unresolved-variables-list")
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_xs()
                    .text_color(muted)
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .child(crate::views::ellipsis_text(message)),
            )
            .child(
                Button::new("open-unresolved-variables")
                    .outline()
                    .small()
                    .compact()
                    .flex_none()
                    .label(t!("editor.open_variables").to_string())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let workspace = this.workspace.clone();
                        open_variables_dialog(&workspace, category, window, cx);
                    })),
            )
    }

    /// R7: compact bar under the URI bar offering to send a producer API
    /// when a referenced variable has not yet been extracted (never auto-sends).
    pub(super) fn render_missing_extractions(
        &self,
        missing: &[cyberapi_core::assertions::MissingExtraction],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let (muted, warning) = (theme.muted_foreground, theme.warning);
        let hairline = crate::views::design::subtle_hairline(cx);
        let workspace = self.workspace.read(cx);
        v_flex()
            .flex_none()
            .border_b_1()
            .border_color(hairline)
            .bg(warning.opacity(0.06))
            .children(missing.iter().take(3).enumerate().map(|(index, item)| {
                let producer_id = item.producer_id.clone();
                let producer_name = item.producer_name.clone();
                let expected_vars = item.variables.clone();
                let sending = workspace.is_sending_producer(&producer_id, cx);
                let vars_text = item
                    .variables
                    .iter()
                    .map(|name| format!("{{{{{name}}}}}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                h_flex()
                    .id(("missing-extraction", index))
                    .min_h(px(32.))
                    .py_1()
                    .px_3()
                    .gap_2()
                    .items_center()
                    .when(index > 0, |row| row.border_t_1().border_color(hairline))
                    .child(Icon::new(IconName::TriangleAlert).xsmall().text_color(warning))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_xs()
                            .text_color(muted)
                            .child(crate::views::ellipsis_text(
                                t!("editor.missing_extraction", vars = vars_text, api = producer_name).to_string(),
                            )),
                    )
                    .child(
                        Button::new(("send-producer", index))
                            .outline()
                            .small()
                            .compact()
                            .flex_none()
                            .loading(sending)
                            .disabled(sending)
                            .label(t!("editor.send_producer", api = producer_name).to_string())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.send_producer(producer_id.clone(), expected_vars.clone(), window, cx);
                            })),
                    )
            }))
    }

    fn send_producer(
        &mut self,
        producer_id: cyberapi_core::ItemId,
        expected_vars: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.read(cx).is_sending_producer(&producer_id, cx) {
            return;
        }
        if !self
            .workspace
            .read(cx)
            .bodies_present(std::slice::from_ref(&producer_id))
        {
            let handle = window.window_handle();
            let editor = cx.entity().downgrade();
            self.workspace.update(cx, |workspace, cx| {
                workspace.with_bodies(
                    vec![producer_id.clone()],
                    Box::new(move |_, cx| {
                        let pid = producer_id;
                        let expected = expected_vars;
                        cx.defer(move |cx| {
                            let _ = handle.update(cx, |_, window, cx| {
                                let _ = editor.update(cx, |editor, cx| {
                                    editor.send_producer_loaded(pid, expected, window, cx);
                                });
                            });
                        });
                    }),
                    cx,
                );
            });
            return;
        }
        self.send_producer_loaded(producer_id, expected_vars, window, cx);
    }

    fn send_producer_loaded(
        &mut self,
        producer_id: cyberapi_core::ItemId,
        expected_vars: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = self.workspace.read(cx);
        let Some(producer_request) = workspace.producer_request(&producer_id, cx) else {
            return;
        };
        let effective_env = self.api.read(cx).effective_environment(workspace);
        if workspace.asks_before_in(&producer_request, effective_env.map(|env| &env.id), cx) {
            let resolved_uri =
                workspace.resolved_uri_for(&producer_id, &producer_request, effective_env.map(|env| &env.id));
            let what = match (producer_request.content_type, producer_request.method) {
                (ContentType::GraphQl, HttpMethod::Get | HttpMethod::Post) => format!("mutation {resolved_uri}"),
                (_, method) => format!("{} {resolved_uri}", method.as_str()),
            };
            let environment = effective_env
                .map(|environment| environment.name.clone())
                .unwrap_or_default();
            let (editor, workspace_weak) = (cx.entity().downgrade(), self.workspace.downgrade());
            super::super::production_confirm::confirm_production(
                environment,
                what,
                window,
                cx,
                move |stop, window, cx| {
                    if stop {
                        let _ = workspace_weak.update(cx, |workspace, cx| workspace.stop_asking(cx));
                    }
                    let _ = editor.update(cx, |editor, cx| {
                        editor.send_producer_unasked(producer_id.clone(), expected_vars.clone(), window, cx);
                    });
                },
            );
            return;
        }
        self.send_producer_unasked(producer_id, expected_vars, window, cx);
    }

    fn send_producer_unasked(
        &mut self,
        producer_id: cyberapi_core::ItemId,
        expected_vars: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = self.workspace.read(cx);
        let Some(producer_request) = workspace.producer_request(&producer_id, cx) else {
            return;
        };
        let inherited = workspace.inherited(&producer_id);
        let effective_env = self.api.read(cx).effective_environment(workspace).map(|env| &env.id);
        let needs = send::needs_with_host_mappings(
            &producer_request,
            &workspace.global_headers_for(effective_env),
            &inherited,
            crate::states::active_host_mappings(cx),
        );
        let picks_file = needs.picks_file && this_build::reads_files();
        if needs.prompts.is_empty() {
            self.pick_and_send_producer(producer_id, expected_vars, picks_file, HashMap::new(), window, cx);
            return;
        }
        let typed = crate::states::typed_prompts(&workspace.collection().id, cx);
        let editor = cx.entity().downgrade();
        open_prompt_dialog(window, cx, needs.prompts, &typed, move |prompts, window, cx| {
            let _ = editor.update(cx, |editor, cx| {
                editor.pick_and_send_producer(
                    producer_id.clone(),
                    expected_vars.clone(),
                    picks_file,
                    prompts,
                    window,
                    cx,
                );
            });
        });
    }

    fn pick_and_send_producer(
        &mut self,
        producer_id: cyberapi_core::ItemId,
        expected_vars: Vec<String>,
        picks_file: bool,
        prompts: HashMap<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !picks_file {
            self.execute_producer_send(producer_id, expected_vars, Answers { file: None, prompts }, window, cx);
            return;
        }
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let file = match picked.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let file = file.map(|path| path.display().to_string());
            let _ = this.update_in(cx, |editor, window, cx| {
                editor.execute_producer_send(producer_id, expected_vars, Answers { file, prompts }, window, cx);
            });
        })
        .detach();
    }

    fn execute_producer_send(
        &mut self,
        producer_id: cyberapi_core::ItemId,
        expected_vars: Vec<String>,
        answers: Answers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (collection, producer_name, effective_env) = {
            let workspace = self.workspace.read(cx);
            let api = self.api.read(cx);
            (
                workspace.collection().id.clone(),
                workspace.api_display_name(&producer_id),
                api.effective_environment(workspace).cloned(),
            )
        };
        crate::states::remember_typed(&collection, &answers.prompts, cx);
        let task = self
            .workspace
            .update(cx, |ws, cx| ws.send_producer(producer_id, answers, effective_env, cx));
        let handle = window.window_handle();
        cx.spawn(async move |_, cx| {
            let outcome = task.await;
            let _ = handle.update(cx, |_, window, cx| match outcome {
                crate::states::ProducerSendResult::Answered {
                    status,
                    error,
                    extracted,
                } => {
                    let got_expected = expected_vars.iter().any(|name| extracted.contains(name));
                    if !extracted.is_empty() && (got_expected || expected_vars.is_empty()) {
                        window.push_notification(
                            Notification::success(
                                t!(
                                    "editor.producer_extracted",
                                    api = producer_name,
                                    vars = extracted.join(", ")
                                )
                                .to_string(),
                            ),
                            cx,
                        );
                    } else {
                        let status_text = status
                            .map(|code| code.to_string())
                            .or(error)
                            .unwrap_or_else(|| "—".to_string());
                        window.push_notification(
                            Notification::warning(
                                t!(
                                    "editor.producer_no_extract",
                                    api = producer_name,
                                    status = status_text,
                                    vars = expected_vars.join(", ")
                                )
                                .to_string(),
                            ),
                            cx,
                        );
                    }
                }
                crate::states::ProducerSendResult::Failed(failure) => {
                    window.push_notification(
                        Notification::warning(
                            t!(
                                "editor.producer_failed",
                                api = producer_name,
                                reason = failure.to_string()
                            )
                            .to_string(),
                        ),
                        cx,
                    );
                }
                crate::states::ProducerSendResult::Missing => {}
            });
        })
        .detach();
    }
}
