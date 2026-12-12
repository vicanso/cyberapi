//! H3: Contextual AI actions dialog (Assertions, Scripts, Explain Error, Sample Body)
//! with outgoing prompt preview, secret masking, 32 KB body cap notice, live SSE
//! streaming, and explicit confirmation before applying changes.

mod prompt;
mod render;

use self::prompt::{ActionKind, CandidateAssertion, build_prepared_prompt, instruction_placeholder};
use crate::states::{AiRoute, AiStreamProgress, ApiState, AppStore, WorkspaceState, run_ai_chat};
use cyberapi_core::ai_actions::{
    AiChatRequest, AiScriptTarget, PreparedAiPrompt, extract_code_block, extract_json_body, parse_generated_assertions,
};
use cyberapi_core::assertions::check as check_assertion;
use cyberapi_core::response::HttpResponse;
use cyberapi_service::PreScriptFailure;
use futures::StreamExt as _;
use futures::channel::oneshot;
use futures::future::Either;
use gpui_kit::component::dialog::{DialogClose, DialogFooter};
use gpui_kit::component::input::{EditorState, Input, InputEvent, InputState, TabSize};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, v_flex};
use gpui_kit::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Task,
    Window, div, px,
};
use rust_i18n::t;
use serde_json::Value;
use std::rc::Rc;
use std::sync::Arc;

pub(in crate::views::workspace) type ApplyTextCallback = Rc<dyn Fn(String, &mut Window, &mut App)>;

/// H3 Spot 1: Generates assertions from a live or selected response.
pub(in crate::views::workspace) fn open_generate_assertions(
    workspace: Entity<WorkspaceState>,
    api: Entity<ApiState>,
    response: Arc<HttpResponse>,
    window: &mut Window,
    cx: &mut App,
) {
    let cid = workspace.read(cx).collection().id.clone();
    let Some(route) = AppStore::global(cx).ai_route_for(Some(&cid), cx) else {
        return;
    };
    let body_json = response
        .body_text()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok());
    open_modal(
        t!("ai.dialog_assertions_title").to_string(),
        cx.new(|cx| {
            AiActionDialog::new(
                workspace,
                route,
                ActionKind::Assertions {
                    api,
                    response,
                    body_json,
                    candidates: Vec::new(),
                },
                window,
                cx,
            )
        }),
        window,
        cx,
    );
}

/// H3 Spot 2: Writes or edits pre-request, post-response, or shared JS scripts.
#[expect(
    clippy::too_many_arguments,
    reason = "context opener passes target, buffers, and apply callback straight to the modal"
)]
pub(in crate::views::workspace) fn open_write_script(
    workspace: Entity<WorkspaceState>,
    api: Option<Entity<ApiState>>,
    target: AiScriptTarget,
    current_script: String,
    shared_signatures: Vec<String>,
    on_apply: ApplyTextCallback,
    window: &mut Window,
    cx: &mut App,
) {
    let cid = workspace.read(cx).collection().id.clone();
    let Some(route) = AppStore::global(cx).ai_route_for(Some(&cid), cx) else {
        return;
    };
    open_modal(
        t!("ai.dialog_script_title").to_string(),
        cx.new(|cx| {
            let result_editor = code_editor("javascript", "", window, cx);
            AiActionDialog::new(
                workspace,
                route,
                ActionKind::Script {
                    api,
                    target,
                    current_script,
                    shared_signatures,
                    on_apply,
                    result_editor,
                },
                window,
                cx,
            )
        }),
        window,
        cx,
    );
}

/// H3 Spot 3: Explains a transport error, pre-request script failure, or HTTP/gRPC error.
pub(in crate::views::workspace) fn open_explain_error(
    workspace: Entity<WorkspaceState>,
    api: Entity<ApiState>,
    response: Option<Arc<HttpResponse>>,
    pre_failure: Option<PreScriptFailure>,
    window: &mut Window,
    cx: &mut App,
) {
    let cid = workspace.read(cx).collection().id.clone();
    let Some(route) = AppStore::global(cx).ai_route_for(Some(&cid), cx) else {
        return;
    };
    open_modal(
        t!("ai.dialog_explain_title").to_string(),
        cx.new(|cx| {
            AiActionDialog::new(
                workspace,
                route,
                ActionKind::Explain {
                    api,
                    response,
                    pre_failure,
                },
                window,
                cx,
            )
        }),
        window,
        cx,
    );
}

/// H3 Spot 4: Generates a realistic 4-space indented JSON sample request body.
pub(in crate::views::workspace) fn open_generate_sample_body(
    workspace: Entity<WorkspaceState>,
    api: Entity<ApiState>,
    schema: Option<String>,
    current_body: String,
    on_apply: ApplyTextCallback,
    window: &mut Window,
    cx: &mut App,
) {
    let cid = workspace.read(cx).collection().id.clone();
    let Some(route) = AppStore::global(cx).ai_route_for(Some(&cid), cx) else {
        return;
    };
    open_modal(
        t!("ai.dialog_body_title").to_string(),
        cx.new(|cx| {
            let result_editor = code_editor("json", "", window, cx);
            AiActionDialog::new(
                workspace,
                route,
                ActionKind::SampleBody {
                    api,
                    schema,
                    current_body,
                    on_apply,
                    result_editor,
                },
                window,
                cx,
            )
        }),
        window,
        cx,
    );
}

fn open_modal(title: String, view: Entity<AiActionDialog>, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, _, cx| {
        crate::views::design::standard_dialog(dialog, cx)
            .title(title.clone())
            .w(px(720.))
            .child(crate::views::dialog_body(view.clone()))
            .footer(
                DialogFooter::new()
                    .child(DialogClose::new().trigger(|button| button.label(t!("common.close").to_string()))),
            )
            // Confirmation is action-specific inside the body; Enter does not confirm blindly.
            .on_ok(|_, _, _| false)
    });
}

fn code_editor(language: &'static str, text: &str, window: &mut Window, cx: &mut App) -> Entity<EditorState> {
    cx.new(|cx| {
        EditorState::new(window, cx)
            .language(language)
            .line_number(true)
            .soft_wrap(true)
            .tab_size(TabSize {
                tab_size: 4,
                hard_tabs: false,
            })
            .default_value(text.to_string())
    })
}

pub(super) struct AiActionDialog {
    workspace: Entity<WorkspaceState>,
    route: AiRoute,
    kind: ActionKind,
    instruction: Entity<InputState>,
    preview_open: bool,
    preview_editor: Entity<EditorState>,
    prepared: PreparedAiPrompt,
    streaming: bool,
    stop_tx: Option<oneshot::Sender<()>>,
    latest_progress: Option<AiStreamProgress>,
    raw_content: String,
    error: Option<String>,
    _task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl AiActionDialog {
    fn new(
        workspace: Entity<WorkspaceState>,
        route: AiRoute,
        kind: ActionKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = instruction_placeholder(&kind);
        let instruction = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let preview_editor = code_editor("markdown", "", window, cx);
        let mut subscriptions = vec![
            cx.subscribe_in(&instruction, window, |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::Change) && !this.streaming {
                    this.refresh_prompt(window, cx);
                    cx.notify();
                }
            }),
        ];
        if let ActionKind::SampleBody { result_editor, .. } = &kind {
            subscriptions.push(cx.subscribe_in(result_editor, window, |_, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }));
        }
        let mut dialog = Self {
            workspace,
            route,
            kind,
            instruction,
            preview_open: true,
            preview_editor,
            prepared: PreparedAiPrompt::default(),
            streaming: false,
            stop_tx: None,
            latest_progress: None,
            raw_content: String::new(),
            error: None,
            _task: None,
            _subscriptions: subscriptions,
        };
        dialog.refresh_prompt(window, cx);
        dialog
    }

    fn refresh_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let instruction = self.instruction.read(cx).value().to_string();
        let prepared = build_prepared_prompt(&self.kind, &self.workspace, &instruction, cx);
        let preview = prepared.preview_text();
        self.prepared = prepared;
        self.preview_editor
            .update(cx, |ed, cx| ed.set_value(preview, window, cx));
    }

    fn can_start(&self, cx: &App) -> bool {
        if self.streaming {
            return false;
        }
        if let ActionKind::Script { current_script, .. } = &self.kind {
            return !(current_script.trim().is_empty() && self.instruction.read(cx).value().trim().is_empty());
        }
        true
    }

    fn start_generation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_start(cx) {
            return;
        }
        self.refresh_prompt(window, cx);
        self.preview_open = false;
        self.streaming = true;
        self.error = None;
        self.raw_content.clear();
        self.latest_progress = None;
        match &mut self.kind {
            ActionKind::Assertions { candidates, .. } => candidates.clear(),
            ActionKind::Script { result_editor, .. } | ActionKind::SampleBody { result_editor, .. } => {
                result_editor.update(cx, |ed, cx| ed.set_value(String::new(), window, cx));
            }
            ActionKind::Explain { .. } => {}
        }
        cx.notify();

        let route = self.route.clone();
        let engine = AppStore::global(cx).sender(cx).engine;
        let chat_req = AiChatRequest {
            messages: self.prepared.messages.clone(),
        };
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        let (stop_tx, stop) = cyberapi_http::stop_signal();
        self.stop_tx = Some(stop_tx);
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            let mut call_fut = cx.background_spawn(run_ai_chat(route, engine, chat_req, tx, stop));
            let outcome = loop {
                match futures::future::select(rx.next(), &mut call_fut).await {
                    Either::Left((Some(progress), _)) => {
                        let _ = this.update_in(cx, |view, window, cx| {
                            view.apply_progress(progress, false, window, cx);
                        });
                    }
                    Either::Left((None, _)) => break call_fut.await,
                    Either::Right((result, _)) => {
                        while let Ok(progress) = rx.try_recv() {
                            let _ = this.update_in(cx, |view, window, cx| {
                                view.apply_progress(progress, false, window, cx);
                            });
                        }
                        break result;
                    }
                }
            };
            let _ = this.update_in(cx, |view, window, cx| {
                view.streaming = false;
                view.stop_tx = None;
                match outcome {
                    Ok(final_progress) => view.apply_progress(final_progress, true, window, cx),
                    Err(err) => {
                        view.error = Some(err);
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn stop_generation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(());
        }
        self._task = None;
        self.streaming = false;
        if let Some(progress) = self.latest_progress.clone() {
            self.apply_progress(progress, true, window, cx);
        } else {
            cx.notify();
        }
    }

    fn apply_progress(
        &mut self,
        progress: AiStreamProgress,
        finished: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.raw_content = progress.summary.content.clone();
        self.latest_progress = Some(progress);
        match &mut self.kind {
            ActionKind::Assertions {
                response,
                body_json,
                candidates,
                ..
            } => {
                if finished && let Ok(parsed) = parse_generated_assertions(&self.raw_content) {
                    *candidates = parsed
                        .into_iter()
                        .map(|assertion| {
                            let passed = check_assertion(&assertion, response, body_json.as_ref())
                                .ok()
                                .map(|c| c.passed);
                            CandidateAssertion {
                                assertion,
                                checked: true,
                                passed,
                            }
                        })
                        .collect();
                }
            }
            ActionKind::Script { result_editor, .. } => {
                let code = extract_code_block(&self.raw_content);
                result_editor.update(cx, |ed, cx| ed.set_value(code, window, cx));
            }
            ActionKind::SampleBody { result_editor, .. } => {
                let text = if finished {
                    extract_json_body(&self.raw_content).unwrap_or_else(|_| extract_code_block(&self.raw_content))
                } else {
                    extract_code_block(&self.raw_content)
                };
                result_editor.update(cx, |ed, cx| ed.set_value(text, window, cx));
            }
            ActionKind::Explain { .. } => {}
        }
        cx.notify();
    }
}

impl Render for AiActionDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_2p5()
            .child(self.render_header(cx))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(t!("ai.instruction_label").to_string()),
                    )
                    .child(Input::new(&self.instruction).small()),
            )
            .child(self.render_preview(cx))
            .child(self.render_controls(cx))
            .child(self.render_output(cx))
    }
}
