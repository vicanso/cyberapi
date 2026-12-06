//! Native OS-thread script runner with 1,000 ms wall-clock timeout and
//! concurrency protection against hung regex threads.

use crate::ScriptFuture;
use crate::vm::{empty_output, run_phase_in_process};
use cyberapi_core::script::{ScriptError, ScriptErrorKind, ScriptPhaseInput, ScriptPhaseOutput, ScriptScope};
use futures::channel::oneshot;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const SCRIPT_TIMEOUT: Duration = Duration::from_millis(1000);
const SCRIPT_STACK_BYTES: usize = 2 * 1024 * 1024;
const MAX_HUNG_THREADS: usize = 4;

static HUNG_THREADS: AtomicUsize = AtomicUsize::new(0);

/// Runs each non-empty script phase on a fresh OS thread with a 1,000 ms timeout.
#[derive(Debug, Default)]
pub struct ThreadedScriptRunner;

struct SharedRunState {
    finished: bool,
    timed_out: bool,
    sender: Option<oneshot::Sender<ScriptPhaseOutput>>,
}

impl crate::ScriptRunner for ThreadedScriptRunner {
    fn run_phase(&self, input: ScriptPhaseInput) -> ScriptFuture {
        if input.layers.iter().all(|layer| layer.source.trim().is_empty()) && input.template_calls.is_empty() {
            return Box::pin(std::future::ready(empty_output(input)));
        }

        let scope = input
            .layers
            .iter()
            .find(|l| !l.source.trim().is_empty())
            .or_else(|| input.shared_layers.last())
            .map_or(ScriptScope::Project, |l| l.scope.clone());

        if HUNG_THREADS.load(Ordering::Acquire) >= MAX_HUNG_THREADS {
            let mut out = empty_output(input);
            out.error = Some(ScriptError {
                kind: ScriptErrorKind::RuntimeLimit,
                scope,
                message: "script sandbox has too many timed-out scripts still winding down; try again shortly"
                    .to_string(),
                line: None,
                column: None,
                stack: None,
            });
            return Box::pin(std::future::ready(out));
        }

        let (tx, rx) = oneshot::channel();
        let shared = Arc::new((
            Mutex::new(SharedRunState {
                finished: false,
                timed_out: false,
                sender: Some(tx),
            }),
            Condvar::new(),
        ));

        let fallback_request = input.request.clone();
        let fallback_runtime = input.variables.runtime.clone();
        let worker_shared = shared.clone();
        let worker_spawn = std::thread::Builder::new()
            .name("cyberapi-script".to_string())
            .stack_size(SCRIPT_STACK_BYTES)
            .spawn(move || {
                let output = run_phase_in_process(input);
                let (lock, cvar) = &*worker_shared;
                let tx_opt = {
                    let mut guard = match lock.lock() {
                        Ok(g) => g,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    guard.finished = true;
                    if guard.timed_out {
                        HUNG_THREADS.fetch_sub(1, Ordering::AcqRel);
                    }
                    cvar.notify_one();
                    guard.sender.take()
                };
                if let Some(sender) = tx_opt {
                    let _ = sender.send(output);
                }
            });

        if let Err(err) = worker_spawn {
            let mut out = ScriptPhaseOutput {
                request: fallback_request,
                runtime: fallback_runtime,
                ..Default::default()
            };
            out.error = Some(ScriptError {
                kind: ScriptErrorKind::RuntimeLimit,
                scope,
                message: format!("failed to spawn script sandbox thread: {err}"),
                line: None,
                column: None,
                stack: None,
            });
            return Box::pin(std::future::ready(out));
        }

        let watchdog_shared = shared.clone();
        let _ = std::thread::Builder::new()
            .name("cyberapi-script-timer".to_string())
            .stack_size(256 * 1024)
            .spawn(move || {
                let (lock, cvar) = &*watchdog_shared;
                let guard = match lock.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                let (mut guard, wait_res) = match cvar.wait_timeout_while(guard, SCRIPT_TIMEOUT, |s| !s.finished) {
                    Ok(pair) => pair,
                    Err(poisoned) => poisoned.into_inner(),
                };
                if !guard.finished && wait_res.timed_out() {
                    guard.timed_out = true;
                    HUNG_THREADS.fetch_add(1, Ordering::AcqRel);
                    let tx_opt = guard.sender.take();
                    drop(guard);
                    if let Some(sender) = tx_opt {
                        let _ = sender.send(ScriptPhaseOutput {
                            request: fallback_request,
                            runtime: fallback_runtime,
                            mutations: Vec::new(),
                            logs: Vec::new(),
                            tests: Vec::new(),
                            template_results: Vec::new(),
                            error: Some(ScriptError {
                                kind: ScriptErrorKind::Timeout,
                                scope,
                                message: "script execution exceeded 1,000 ms timeout".to_string(),
                                line: None,
                                column: None,
                                stack: None,
                            }),
                        });
                    }
                }
            });

        Box::pin(async move { rx.await.unwrap_or_default() })
    }
}
