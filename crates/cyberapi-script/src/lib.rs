//! L1 JS script sandbox (`A5` / `A5b`) backed by `QuickJS` (`rquickjs`).
//!
//! Pure domain types live in `cyberapi_core::script` (L0). This crate executes
//! pre-request and post-response script layers with per-layer isolated `QuickJS`
//! runtimes, `pm.*` / `bru.*` / `CryptoJS` / Chai `expect` globals, VM
//! execution limits, and cross-platform runners (`ThreadedScriptRunner` on
//! native desktop/CLI and `WasmScriptRunner` in the browser).

#![forbid(unsafe_code)]

#[cfg(any(not(target_family = "wasm"), feature = "wasm-vm"))]
mod bruno;
#[cfg(any(not(target_family = "wasm"), feature = "wasm-vm"))]
mod crypto_js;
#[cfg(any(not(target_family = "wasm"), feature = "wasm-vm"))]
mod draft;
#[cfg(any(not(target_family = "wasm"), feature = "wasm-vm"))]
mod expect;
#[cfg(any(not(target_family = "wasm"), feature = "wasm-vm"))]
mod expect_chai;
#[cfg(any(not(target_family = "wasm"), feature = "wasm-vm"))]
mod expect_methods;
#[cfg(any(not(target_family = "wasm"), feature = "wasm-vm"))]
mod expect_response;
#[cfg(any(not(target_family = "wasm"), feature = "wasm-vm"))]
mod lazy;
#[cfg(any(not(target_family = "wasm"), feature = "wasm-vm"))]
mod pm;
#[cfg(any(not(target_family = "wasm"), feature = "wasm-vm"))]
mod pm_request;
#[cfg(not(target_family = "wasm"))]
mod runner_native;
#[cfg(target_family = "wasm")]
mod runner_wasm;
#[cfg(any(not(target_family = "wasm"), feature = "wasm-vm"))]
mod shared;
#[cfg(any(not(target_family = "wasm"), feature = "wasm-vm"))]
mod state;
#[cfg(any(not(target_family = "wasm"), feature = "wasm-vm"))]
mod url_globals;
#[cfg(any(not(target_family = "wasm"), feature = "wasm-vm"))]
mod vm;
#[cfg(any(not(target_family = "wasm"), feature = "wasm-vm"))]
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
/// Web uses [`WasmScriptRunner`] (Web Worker with `wasm-vm`, or stub when compiled
/// without `wasm-vm`), and `cyberapi-bridge` (`A5b`) implements [`ScriptRunner`]
/// with its isolated `--script-worker` subprocess.
pub trait ScriptRunner: Send + Sync {
    fn run_phase(&self, input: ScriptPhaseInput) -> ScriptFuture;
}

#[cfg_attr(all(target_family = "wasm", feature = "wasm-vm"), allow(dead_code))]
pub(crate) fn empty_output(input: ScriptPhaseInput) -> ScriptPhaseOutput {
    ScriptPhaseOutput {
        request: input.request,
        runtime: input.variables.runtime,
        mutations: Vec::new(),
        logs: Vec::new(),
        tests: Vec::new(),
        template_results: Vec::new(),
        error: None,
    }
}

/// Executes a script phase synchronously inside the calling thread using `QuickJS`.
#[cfg(any(not(target_family = "wasm"), feature = "wasm-vm"))]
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
