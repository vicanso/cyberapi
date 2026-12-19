//! Browser (`wasm32`) script runner.
//!
//! When compiled for `wasm32-unknown-unknown` (the main `cyberapi-web` bundle),
//! blank scripts short-circuit in 0 ms and non-empty scripts execute inside a
//! lazy-loaded, isolated Web Worker (`./wasm/script_worker.js`) running
//! `cyberapi_script_worker.wasm` (`wasm32-wasip1` + QuickJS) under a 1,000 ms
//! hard termination watchdog. When compiled with `feature = "wasm-vm"` (inside
//! the worker module itself), calls run directly in-process via QuickJS.

use crate::ScriptFuture;
use cyberapi_core::script::ScriptPhaseInput;

#[cfg(not(feature = "wasm-vm"))]
mod browser_worker {
    use crate::{ScriptFuture, empty_output};
    use cyberapi_core::script::{
        RuntimeValues, ScriptError, ScriptErrorKind, ScriptPhaseInput, ScriptPhaseOutput, ScriptRequestDraft,
        ScriptScope,
    };
    use futures::channel::oneshot;
    use js_sys::{JSON, Object, Reflect};
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use wasm_bindgen::JsCast as _;
    use wasm_bindgen::JsValue;
    use wasm_bindgen::closure::Closure;
    use web_sys::{ErrorEvent, MessageEvent, Window, Worker};

    const WORKER_TIMEOUT_MS: i32 = 1000;

    struct WorkerHandle {
        worker: Worker,
        _onmessage: Closure<dyn FnMut(MessageEvent)>,
        _onerror: Closure<dyn FnMut(ErrorEvent)>,
    }

    struct ActiveJob {
        id: u64,
        scope: ScriptScope,
        fallback_request: ScriptRequestDraft,
        fallback_runtime: RuntimeValues,
        tx: Option<oneshot::Sender<ScriptPhaseOutput>>,
        timeout_id: Option<i32>,
        _timeout_cb: Option<Closure<dyn FnMut()>>,
    }

    struct QueuedJob {
        input: ScriptPhaseInput,
        tx: oneshot::Sender<ScriptPhaseOutput>,
    }

    #[derive(Default)]
    struct WorkerManager {
        next_id: u64,
        worker: Option<WorkerHandle>,
        active: Option<ActiveJob>,
        queue: VecDeque<QueuedJob>,
    }

    thread_local! {
        static MANAGER: RefCell<WorkerManager> = RefCell::new(WorkerManager::default());
    }

    pub fn dispatch(input: ScriptPhaseInput) -> ScriptFuture {
        if input.layers.iter().all(|layer| layer.source.trim().is_empty()) && input.template_calls.is_empty() {
            return Box::pin(std::future::ready(empty_output(input)));
        }
        let fallback_request = input.request.clone();
        let fallback_runtime = input.variables.runtime.clone();
        let scope = primary_scope(&input);

        let (tx, rx) = oneshot::channel();
        MANAGER.with(|cell| {
            let mut mgr = cell.borrow_mut();
            mgr.queue.push_back(QueuedJob { input, tx });
            mgr.pump();
        });

        Box::pin(async move {
            rx.await.unwrap_or_else(|_| {
                failure_output(
                    scope,
                    fallback_request,
                    fallback_runtime,
                    ScriptErrorKind::RuntimeLimit,
                    "script worker response channel closed".to_string(),
                )
            })
        })
    }

    fn primary_scope(input: &ScriptPhaseInput) -> ScriptScope {
        input
            .layers
            .iter()
            .find(|layer| !layer.source.trim().is_empty())
            .or_else(|| input.shared_layers.last())
            .map_or(ScriptScope::Project, |layer| layer.scope.clone())
    }

    fn worker_url() -> String {
        let rev = match cyberapi_core::version::COMMIT {
            Some(commit) if !cyberapi_core::version::VERSION.contains(commit) => {
                format!("{}-{commit}", cyberapi_core::version::VERSION)
            }
            _ => cyberapi_core::version::VERSION.to_string(),
        };
        format!("./wasm/script_worker.js?v={rev}")
    }

    fn failure_output(
        scope: ScriptScope,
        request: ScriptRequestDraft,
        runtime: RuntimeValues,
        kind: ScriptErrorKind,
        message: String,
    ) -> ScriptPhaseOutput {
        ScriptPhaseOutput {
            request,
            runtime,
            mutations: Vec::new(),
            logs: Vec::new(),
            tests: Vec::new(),
            template_results: Vec::new(),
            error: Some(ScriptError {
                kind,
                scope,
                message,
                line: None,
                column: None,
                stack: None,
            }),
        }
    }

    fn browser_window() -> Option<Window> {
        web_sys::window()
    }

    fn clear_job_timeout(job: &mut ActiveJob) {
        if let Some(id) = job.timeout_id.take()
            && let Some(win) = browser_window()
        {
            win.clear_timeout_with_handle(id);
        }
        job._timeout_cb = None;
    }

    impl WorkerManager {
        fn reset_worker(&mut self) {
            if let Some(handle) = self.worker.take() {
                handle.worker.set_onmessage(None);
                handle.worker.set_onerror(None);
                handle.worker.terminate();
            }
        }

        fn ensure_worker(&mut self) -> Result<&Worker, String> {
            if self.worker.is_none() {
                let worker = Worker::new(&worker_url())
                    .map_err(|err| format!("failed to spawn script worker: {}", js_error_text(&err)))?;
                let onmessage = Closure::wrap(Box::new(|event: MessageEvent| {
                    on_worker_message(&event);
                }) as Box<dyn FnMut(MessageEvent)>);
                let onerror = Closure::wrap(Box::new(|event: ErrorEvent| {
                    on_worker_error(&event);
                }) as Box<dyn FnMut(ErrorEvent)>);
                worker.set_onmessage(Some(onmessage.as_ref().unchecked_ref()));
                worker.set_onerror(Some(onerror.as_ref().unchecked_ref()));
                self.worker = Some(WorkerHandle {
                    worker,
                    _onmessage: onmessage,
                    _onerror: onerror,
                });
            }
            self.worker
                .as_ref()
                .map(|handle| &handle.worker)
                .ok_or_else(|| "script worker handle unavailable".to_string())
        }

        fn pump(&mut self) {
            while self.active.is_none() {
                let Some(queued) = self.queue.pop_front() else {
                    return;
                };
                if queued.tx.is_canceled() {
                    continue;
                }
                let scope = primary_scope(&queued.input);
                let fallback_request = queued.input.request.clone();
                let fallback_runtime = queued.input.variables.runtime.clone();

                let input_json = match serde_json::to_string(&queued.input) {
                    Ok(json) => json,
                    Err(err) => {
                        let _ = queued.tx.send(failure_output(
                            scope,
                            fallback_request,
                            fallback_runtime,
                            ScriptErrorKind::RuntimeLimit,
                            format!("failed to serialize script input: {err}"),
                        ));
                        continue;
                    }
                };

                let Some(win) = browser_window() else {
                    let _ = queued.tx.send(failure_output(
                        scope,
                        fallback_request,
                        fallback_runtime,
                        ScriptErrorKind::RuntimeLimit,
                        "browser window unavailable for script worker".to_string(),
                    ));
                    continue;
                };

                self.next_id = self.next_id.wrapping_add(1).max(1);
                let id = self.next_id;

                let worker = match self.ensure_worker() {
                    Ok(w) => w,
                    Err(msg) => {
                        let _ = queued.tx.send(failure_output(
                            scope,
                            fallback_request,
                            fallback_runtime,
                            ScriptErrorKind::RuntimeLimit,
                            msg,
                        ));
                        continue;
                    }
                };

                let msg = Object::new();
                #[allow(clippy::cast_precision_loss)]
                let id_js = JsValue::from_f64(id as f64);
                let _ = Reflect::set(&msg, &JsValue::from_str("id"), &id_js);
                let _ = Reflect::set(&msg, &JsValue::from_str("input"), &JsValue::from_str(&input_json));

                let timeout_cb = Closure::wrap(Box::new(move || {
                    on_worker_timeout(id);
                }) as Box<dyn FnMut()>);
                let timeout_id = win
                    .set_timeout_with_callback_and_timeout_and_arguments_0(
                        timeout_cb.as_ref().unchecked_ref(),
                        WORKER_TIMEOUT_MS,
                    )
                    .ok();

                if let Err(err) = worker.post_message(&msg) {
                    if let Some(tid) = timeout_id {
                        win.clear_timeout_with_handle(tid);
                    }
                    self.reset_worker();
                    let _ = queued.tx.send(failure_output(
                        scope,
                        fallback_request,
                        fallback_runtime,
                        ScriptErrorKind::RuntimeLimit,
                        format!("failed to post script to worker: {}", js_error_text(&err)),
                    ));
                    continue;
                }

                self.active = Some(ActiveJob {
                    id,
                    scope,
                    fallback_request,
                    fallback_runtime,
                    tx: Some(queued.tx),
                    timeout_id,
                    _timeout_cb: Some(timeout_cb),
                });
            }
        }

        fn finish_active(&mut self, output: ScriptPhaseOutput) {
            if let Some(mut job) = self.active.take() {
                clear_job_timeout(&mut job);
                if let Some(tx) = job.tx.take() {
                    let _ = tx.send(output);
                }
            }
            self.pump();
        }
    }

    fn on_worker_message(event: &MessageEvent) {
        let data = event.data();
        let Ok(id_val) = Reflect::get(&data, &JsValue::from_str("id")) else {
            return;
        };
        let Some(id_f64) = id_val.as_f64() else {
            return;
        };
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let msg_id = id_f64 as u64;

        MANAGER.with(|cell| {
            let mut mgr = cell.borrow_mut();
            let Some(active) = mgr.active.as_ref() else {
                return;
            };
            if active.id != msg_id {
                return;
            }
            let scope = active.scope.clone();
            let fallback_request = active.fallback_request.clone();
            let fallback_runtime = active.fallback_runtime.clone();

            let output = match Reflect::get(&data, &JsValue::from_str("output")) {
                Ok(out_val) => {
                    let json_opt = out_val
                        .as_string()
                        .or_else(|| JSON::stringify(&out_val).ok().and_then(|s| s.as_string()));
                    match json_opt {
                        Some(json) => serde_json::from_str::<ScriptPhaseOutput>(&json).unwrap_or_else(|err| {
                            failure_output(
                                scope,
                                fallback_request,
                                fallback_runtime,
                                ScriptErrorKind::RuntimeLimit,
                                format!("invalid script worker output: {err}"),
                            )
                        }),
                        None => failure_output(
                            scope,
                            fallback_request,
                            fallback_runtime,
                            ScriptErrorKind::RuntimeLimit,
                            "script worker returned empty output".to_string(),
                        ),
                    }
                }
                Err(err) => failure_output(
                    scope,
                    fallback_request,
                    fallback_runtime,
                    ScriptErrorKind::RuntimeLimit,
                    format!("script worker reply missing output: {}", js_error_text(&err)),
                ),
            };
            mgr.finish_active(output);
        });
    }

    fn on_worker_error(event: &ErrorEvent) {
        MANAGER.with(|cell| {
            let mut mgr = cell.borrow_mut();
            let active_fallback = mgr.active.as_ref().map(|active| {
                (
                    active.scope.clone(),
                    active.fallback_request.clone(),
                    active.fallback_runtime.clone(),
                )
            });
            mgr.reset_worker();
            let Some((scope, fallback_request, fallback_runtime)) = active_fallback else {
                return;
            };
            let msg = event.message();
            let detail = if msg.is_empty() {
                "script worker failed to load or crashed".to_string()
            } else {
                format!("script worker error: {msg}")
            };
            let out = failure_output(
                scope,
                fallback_request,
                fallback_runtime,
                ScriptErrorKind::RuntimeLimit,
                detail,
            );
            mgr.finish_active(out);
        });
    }

    fn on_worker_timeout(id: u64) {
        MANAGER.with(|cell| {
            let mut mgr = cell.borrow_mut();
            let active_fallback = match mgr.active.as_ref() {
                Some(active) if active.id == id => Some((
                    active.scope.clone(),
                    active.fallback_request.clone(),
                    active.fallback_runtime.clone(),
                )),
                _ => None,
            };
            let Some((scope, fallback_request, fallback_runtime)) = active_fallback else {
                return;
            };
            mgr.reset_worker();
            let out = failure_output(
                scope,
                fallback_request,
                fallback_runtime,
                ScriptErrorKind::Timeout,
                "script execution exceeded 1,000 ms timeout".to_string(),
            );
            mgr.finish_active(out);
        });
    }

    fn js_error_text(val: &JsValue) -> String {
        val.as_string()
            .or_else(|| {
                Reflect::get(val, &JsValue::from_str("message"))
                    .ok()
                    .and_then(|m| m.as_string())
            })
            .unwrap_or_else(|| format!("{val:?}"))
    }
}

/// Executes pre-request / post-response scripts in the browser build.
#[derive(Debug, Default)]
pub struct WasmScriptRunner;

impl crate::ScriptRunner for WasmScriptRunner {
    #[cfg(not(feature = "wasm-vm"))]
    fn run_phase(&self, input: ScriptPhaseInput) -> ScriptFuture {
        browser_worker::dispatch(input)
    }

    #[cfg(feature = "wasm-vm")]
    fn run_phase(&self, input: ScriptPhaseInput) -> ScriptFuture {
        let out = crate::run_phase_in_process(input);
        Box::pin(std::future::ready(out))
    }
}
