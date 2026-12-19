//! Native OS-thread script runner with 1,000 ms wall-clock timeout and
//! concurrency protection against hung regex threads.

use crate::ScriptFuture;
use crate::empty_output;
use crate::vm::run_phase_in_process;
use cyberapi_core::script::{
    RuntimeValues, ScriptError, ScriptErrorKind, ScriptPhaseInput, ScriptPhaseOutput, ScriptRequestDraft, ScriptScope,
};
use futures::channel::oneshot;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

const SCRIPT_TIMEOUT: Duration = Duration::from_millis(1000);
const SCRIPT_STACK_BYTES: usize = 2 * 1024 * 1024;
const MAX_HUNG_THREADS: usize = 4;
const MAX_IDLE_WORKERS: usize = 4;

static HUNG_THREADS: AtomicUsize = AtomicUsize::new(0);

/// Runs each non-empty script phase on a pooled OS thread (`2 MiB` stack) with
/// a shared 1,000 ms watchdog timer.
#[derive(Debug, Default)]
pub struct ThreadedScriptRunner;

struct SharedRunState {
    finished: bool,
    timed_out: bool,
    sender: Option<oneshot::Sender<ScriptPhaseOutput>>,
}

struct WorkerJob {
    input: ScriptPhaseInput,
    shared: Arc<Mutex<SharedRunState>>,
}

struct WatchEntry {
    deadline: Instant,
    shared: Arc<Mutex<SharedRunState>>,
    scope: ScriptScope,
    fallback_request: ScriptRequestDraft,
    fallback_runtime: RuntimeValues,
}

fn idle_workers() -> &'static Mutex<Vec<SyncSender<WorkerJob>>> {
    static IDLE: OnceLock<Mutex<Vec<SyncSender<WorkerJob>>>> = OnceLock::new();
    IDLE.get_or_init(|| Mutex::new(Vec::with_capacity(MAX_IDLE_WORKERS)))
}

fn watchdog() -> &'static (Mutex<Vec<WatchEntry>>, Condvar) {
    static WATCHDOG: OnceLock<(Mutex<Vec<WatchEntry>>, Condvar)> = OnceLock::new();
    WATCHDOG.get_or_init(|| {
        let pair = (Mutex::new(Vec::new()), Condvar::new());
        let _ = std::thread::Builder::new()
            .name("cyberapi-script-watchdog".to_string())
            .stack_size(256 * 1024)
            .spawn(watchdog_loop);
        pair
    })
}

fn watchdog_loop() {
    let (lock, cvar) = watchdog();
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        while guard.is_empty() {
            guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
        guard.retain(|entry| !entry.shared.lock().unwrap_or_else(|e| e.into_inner()).finished);
        if guard.is_empty() {
            continue;
        }
        let now = Instant::now();
        let mut expired = Vec::new();
        let mut next_deadline: Option<Instant> = None;
        let mut idx = 0;
        while idx < guard.len() {
            if guard[idx].deadline <= now {
                expired.push(guard.swap_remove(idx));
            } else {
                next_deadline = Some(match next_deadline {
                    Some(cur) => cur.min(guard[idx].deadline),
                    None => guard[idx].deadline,
                });
                idx += 1;
            }
        }
        if !expired.is_empty() {
            drop(guard);
            for entry in expired {
                let mut st = entry.shared.lock().unwrap_or_else(|e| e.into_inner());
                if !st.finished {
                    st.timed_out = true;
                    HUNG_THREADS.fetch_add(1, Ordering::AcqRel);
                    let tx_opt = st.sender.take();
                    drop(st);
                    if let Some(sender) = tx_opt {
                        let _ = sender.send(ScriptPhaseOutput {
                            request: entry.fallback_request,
                            runtime: entry.fallback_runtime,
                            mutations: Vec::new(),
                            logs: Vec::new(),
                            tests: Vec::new(),
                            template_results: Vec::new(),
                            error: Some(ScriptError {
                                kind: ScriptErrorKind::Timeout,
                                scope: entry.scope,
                                message: "script execution exceeded 1,000 ms timeout".to_string(),
                                line: None,
                                column: None,
                                stack: None,
                            }),
                        });
                    }
                }
            }
            guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            continue;
        }
        if let Some(deadline) = next_deadline {
            let wait = deadline.saturating_duration_since(Instant::now());
            if !wait.is_zero() {
                let (g, _) = cvar.wait_timeout(guard, wait).unwrap_or_else(|e| e.into_inner());
                guard = g;
            }
        }
    }
}

fn worker_loop(tx: SyncSender<WorkerJob>, rx: Receiver<WorkerJob>) {
    while let Ok(job) = rx.recv() {
        let output = run_phase_in_process(job.input);
        let tx_opt = {
            let mut guard = job.shared.lock().unwrap_or_else(|e| e.into_inner());
            guard.finished = true;
            if guard.timed_out {
                HUNG_THREADS.fetch_sub(1, Ordering::AcqRel);
            }
            guard.sender.take()
        };
        if let Some(sender) = tx_opt {
            let _ = sender.send(output);
        }
        let mut idle = idle_workers().lock().unwrap_or_else(|e| e.into_inner());
        if idle.len() >= MAX_IDLE_WORKERS {
            break;
        }
        idle.push(tx.clone());
    }
}

fn dispatch_worker(job: WorkerJob) -> Result<(), String> {
    let mut pending = job;
    loop {
        let pooled = {
            let mut idle = idle_workers().lock().unwrap_or_else(|e| e.into_inner());
            idle.pop()
        };
        let Some(tx) = pooled else {
            break;
        };
        match tx.try_send(pending) {
            Ok(()) => return Ok(()),
            Err(TrySendError::Full(job) | TrySendError::Disconnected(job)) => pending = job,
        }
    }
    let (tx, rx) = sync_channel::<WorkerJob>(1);
    let tx_worker = tx.clone();
    if tx.try_send(pending).is_err() {
        return Err("worker channel unavailable".to_string());
    }
    std::thread::Builder::new()
        .name("cyberapi-script".to_string())
        .stack_size(SCRIPT_STACK_BYTES)
        .spawn(move || worker_loop(tx_worker, rx))
        .map(|_| ())
        .map_err(|err| err.to_string())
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
        let shared = Arc::new(Mutex::new(SharedRunState {
            finished: false,
            timed_out: false,
            sender: Some(tx),
        }));

        let fallback_request = input.request.clone();
        let fallback_runtime = input.variables.runtime.clone();
        let job = WorkerJob {
            input,
            shared: shared.clone(),
        };

        if let Err(err) = dispatch_worker(job) {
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

        let (lock, cvar) = watchdog();
        let mut entries = lock.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|entry| !entry.shared.lock().unwrap_or_else(|e| e.into_inner()).finished);
        entries.push(WatchEntry {
            deadline: Instant::now() + SCRIPT_TIMEOUT,
            shared,
            scope,
            fallback_request,
            fallback_runtime,
        });
        if entries.len() == 1 {
            cvar.notify_one();
        }

        Box::pin(async move { rx.await.unwrap_or_default() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ScriptRunner;
    use cyberapi_core::script::{ScriptLayer, ScriptPhase};

    #[test]
    fn catastrophic_regex_interrupts_without_hung_threads() {
        let runner = ThreadedScriptRunner;
        let started = Instant::now();
        let out = futures::executor::block_on(runner.run_phase(ScriptPhaseInput {
            phase: ScriptPhase::PreRequest,
            layers: vec![ScriptLayer {
                scope: ScriptScope::Project,
                source: "/^(a+)+$/.test('a'.repeat(32) + '!');".to_string(),
            }],
            ..Default::default()
        }));
        assert!(started.elapsed() < Duration::from_millis(1500));
        assert_eq!(out.error.map(|e| e.kind), Some(ScriptErrorKind::Timeout));
        assert_eq!(HUNG_THREADS.load(Ordering::Acquire), 0);
    }
}
