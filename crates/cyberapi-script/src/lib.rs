//! L1 JS script sandbox (`A5` / `A5b`) backed by `boa_engine`.
//!
//! Pure domain types live in `cyberapi_core::script` (L0). This crate executes
//! pre-request and post-response script layers with per-layer isolated `Boa`
//! contexts, `pm.*` / `bru.*` / `CryptoJS` / Chai `expect` globals, VM
//! execution limits, and cross-platform runners (`ThreadedScriptRunner` on
//! native desktop/CLI and `WasmScriptRunner` in the browser).

#![forbid(unsafe_code)]

mod bruno;
mod crypto_js;
mod draft;
mod expect;
mod expect_chai;
mod expect_methods;
mod expect_response;
mod lazy;
mod pm;
mod pm_request;
#[cfg(not(target_family = "wasm"))]
mod runner_native;
#[cfg(target_family = "wasm")]
mod runner_wasm;
mod shared;
mod state;
mod url_globals;
mod vm;
mod web_globals;

use cyberapi_core::script::{ScriptPhaseInput, ScriptPhaseOutput};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// Boxed future returned by [`ScriptRunner::run_phase`].
pub type ScriptFuture = Pin<Box<dyn Future<Output = ScriptPhaseOutput> + Send>>;

/// Asynchronous abstraction over how a script phase is isolated and run.
///
/// Desktop/CLI uses [`ThreadedScriptRunner`] (1,000 ms OS thread timeout),
/// Web uses [`WasmScriptRunner`] (in-tab synchronous execution), and
/// `cyberapi-bridge` (`A5b`) implements [`ScriptRunner`] with its isolated
/// `--script-worker` subprocess.
pub trait ScriptRunner: Send + Sync {
    fn run_phase(&self, input: ScriptPhaseInput) -> ScriptFuture;
}

/// Executes a script phase synchronously inside the calling thread using `Boa`.
pub fn run_phase_in_process(input: ScriptPhaseInput) -> ScriptPhaseOutput {
    vm::run_phase_in_process(input)
}

/// Returns the default [`ScriptRunner`] for the current compilation target.
pub fn default_runner() -> Arc<dyn ScriptRunner> {
    #[cfg(not(target_family = "wasm"))]
    {
        Arc::new(runner_native::ThreadedScriptRunner)
    }
    #[cfg(target_family = "wasm")]
    {
        Arc::new(runner_wasm::WasmScriptRunner)
    }
}
