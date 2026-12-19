//! Browser (`wasm32`) script runner stub; `web-worker` owns the Web Worker wiring.

use crate::{ScriptFuture, empty_output};
use cyberapi_core::script::ScriptPhaseInput;

/// Stub `wasm32` script runner when `wasm-vm` is not enabled.
#[derive(Debug, Default)]
pub struct WasmScriptRunner;

impl crate::ScriptRunner for WasmScriptRunner {
    #[cfg(not(feature = "wasm-vm"))]
    fn run_phase(&self, input: ScriptPhaseInput) -> ScriptFuture {
        Box::pin(std::future::ready(empty_output(input)))
    }

    #[cfg(feature = "wasm-vm")]
    fn run_phase(&self, input: ScriptPhaseInput) -> ScriptFuture {
        let out = crate::run_phase_in_process(input);
        Box::pin(std::future::ready(out))
    }
}
