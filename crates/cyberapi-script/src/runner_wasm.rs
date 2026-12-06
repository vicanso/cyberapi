//! Browser (`wasm32`) in-tab script runner.

use crate::ScriptFuture;
use crate::vm::run_phase_in_process;
use cyberapi_core::script::ScriptPhaseInput;

/// Executes scripts synchronously inside the browser tab without spinning a second Wasm bundle.
#[derive(Debug, Default)]
pub struct WasmScriptRunner;

impl crate::ScriptRunner for WasmScriptRunner {
    fn run_phase(&self, input: ScriptPhaseInput) -> ScriptFuture {
        let out = run_phase_in_process(input);
        Box::pin(std::future::ready(out))
    }
}
