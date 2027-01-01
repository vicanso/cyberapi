//! CyberAPI's use cases (L2 in `docs/architecture.md` §3): what the states
//! ask for, written once over the store and engine traits so the desktop and
//! the browser run the same code.

#![forbid(unsafe_code)]

pub mod backup;
pub mod dir_zip;
pub mod graphql_ws;
pub mod grpc_stream;
mod load;
mod load_scenario;
pub mod mcp;
mod oauth;
mod prereq;
mod run;
mod send;
mod send_flow;
mod send_scripts;
pub mod socket;
pub mod source_sync;

pub use load::{LoadExecution, LoadScenarioStep, LoadSingle, LoadTarget, load, load_with};
pub use oauth::{
    CodeGrant, DeviceGrant, DevicePollStep, Tokens, exchange_code, keep_token, poll_device, poll_device_once,
    prepare_code, prepare_device,
};
pub use run::{
    PlannedStep, RunPlanExecution, RunStep, SleepFn, StepResult, run, run_planned_with_options, run_with_options,
};
pub use send::{SendFailure, Sender, code, fetch_text, introspect, reflect, send, send_detailed, send_watched};
pub use send_scripts::{PreScriptFailure, ScriptEngine, SendMeta, SendOptions, SendOutcome};
