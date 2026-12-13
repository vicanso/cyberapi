//! Boa VM setup, sandbox hooks, runtime limits, and sequential layer execution.

use crate::state::{FORBIDDEN_PREFIX, LayerState};
use boa_engine::context::{ContextBuilder, HostHooks};
use boa_engine::{Context, JsError, JsNativeErrorKind, Source};
use cyberapi_core::script::{
    MAX_SCRIPT_SOURCE_BYTES, ScriptError, ScriptErrorKind, ScriptLayer, ScriptPhase, ScriptPhaseInput,
    ScriptPhaseOutput, ScriptScope, ScriptTestResult,
};
use std::cell::RefCell;
use std::rc::Rc;
use web_time::Instant;

const MAX_BUFFER_BYTES: u64 = 8 * 1024 * 1024;
const RECURSION_LIMIT: usize = 64;
const LOOP_ITERATION_LIMIT: u64 = 100_000;
const STACK_SIZE_LIMIT: usize = 1024;

#[derive(Debug, Clone, Copy)]
struct SandboxHooks;

impl HostHooks for SandboxHooks {
    fn max_buffer_size(&self, _context: &mut Context) -> u64 {
        MAX_BUFFER_BYTES
    }
}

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

pub(crate) fn run_phase_in_process(input: ScriptPhaseInput) -> ScriptPhaseOutput {
    if input.layers.iter().all(|layer| layer.source.trim().is_empty()) {
        if input.template_calls.is_empty() {
            return empty_output(input);
        }
        return eval_template_calls(input);
    }

    let _collect = CollectOnDrop;
    let started_at = Instant::now();
    let shared_layers = input.shared_layers;
    let mut current_draft = input.request;
    let mut current_vars = input.variables;
    let response = input.response;
    let cookies = input.cookies;
    let mut info = input.info;
    if info.event_name.is_empty() {
        info.event_name = input.phase.event_name().to_string();
    }

    let mut all_mutations = Vec::new();
    let mut all_logs = Vec::new();
    let mut log_bytes = 0usize;
    let mut logs_truncated = false;
    let mut all_tests = Vec::new();
    let mut tests_truncated = false;
    let mut first_error: Option<ScriptError> = None;

    for layer in input.layers {
        if layer.source.trim().is_empty() {
            continue;
        }
        if layer.source.len() > MAX_SCRIPT_SOURCE_BYTES {
            let err = ScriptError {
                kind: ScriptErrorKind::TooLarge,
                scope: layer.scope.clone(),
                message: format!(
                    "script size ({} bytes) exceeds {} KiB limit",
                    layer.source.len(),
                    MAX_SCRIPT_SOURCE_BYTES / 1024
                ),
                line: None,
                column: None,
                stack: None,
            };
            if input.phase == ScriptPhase::PreRequest {
                return ScriptPhaseOutput {
                    request: current_draft,
                    runtime: current_vars.runtime,
                    mutations: all_mutations,
                    logs: all_logs,
                    tests: all_tests,
                    template_results: Vec::new(),
                    error: Some(err),
                };
            }
            all_tests.push(ScriptTestResult {
                name: format!("{} post-response script", layer.scope.label()),
                scope: layer.scope,
                passed: false,
                error: Some(err.message.clone()),
            });
            first_error.get_or_insert(err);
            continue;
        }

        let state = LayerState {
            phase: input.phase,
            scope: layer.scope.clone(),
            started_at,
            draft: current_draft,
            response: response.clone(),
            cached_response_json: None,
            cookies: cookies.clone(),
            variables: current_vars,
            info: info.clone(),
            mutations: Vec::new(),
            logs: all_logs,
            log_bytes,
            logs_truncated,
            tests: all_tests,
            tests_truncated,
            replace_counter: 0,
            urls: Vec::new(),
            url_params: Vec::new(),
        };
        let state_rc = Rc::new(RefCell::new(state));
        let eval_res = run_single_layer(&layer, &shared_layers, state_rc.clone());

        let mut finished = state_rc.borrow_mut();
        current_draft = std::mem::take(&mut finished.draft);
        current_vars = std::mem::take(&mut finished.variables);
        all_logs = std::mem::take(&mut finished.logs);
        log_bytes = finished.log_bytes;
        logs_truncated = finished.logs_truncated;
        all_tests = std::mem::take(&mut finished.tests);
        tests_truncated = finished.tests_truncated;
        all_mutations.append(&mut finished.mutations);

        if let Err(err) = eval_res {
            let err = *err;
            if input.phase == ScriptPhase::PreRequest {
                return ScriptPhaseOutput {
                    request: current_draft,
                    runtime: current_vars.runtime,
                    mutations: all_mutations,
                    logs: all_logs,
                    tests: all_tests,
                    template_results: Vec::new(),
                    error: Some(err),
                };
            }
            all_tests.push(ScriptTestResult {
                name: format!("{} post-response script", layer.scope.label()),
                scope: layer.scope.clone(),
                passed: false,
                error: Some(err.message.clone()),
            });
            first_error.get_or_insert(err);
        }
    }

    ScriptPhaseOutput {
        request: current_draft,
        runtime: current_vars.runtime,
        mutations: all_mutations,
        logs: all_logs,
        tests: all_tests,
        template_results: Vec::new(),
        error: first_error,
    }
}

thread_local! {
    static SANDBOX_HOOKS: Rc<SandboxHooks> = Rc::new(SandboxHooks);
    static NO_MODULE_LOADER: Rc<crate::shared::NoExternalModuleLoader> =
        Rc::new(crate::shared::NoExternalModuleLoader);
    static EMPTY_SHARED_EXPORTS: Rc<crate::shared::SharedExports> =
        Rc::new(crate::shared::SharedExports::default());
}

fn build_sandbox_context(
    scope: &ScriptScope,
    shared_layers: &[ScriptLayer],
    state: Rc<RefCell<LayerState>>,
) -> Result<(Context, Rc<crate::shared::SharedExports>), Box<ScriptError>> {
    let hooks = SANDBOX_HOOKS.with(Rc::clone);
    let loader = NO_MODULE_LOADER.with(Rc::clone);
    let mut context = ContextBuilder::new()
        .host_hooks(hooks)
        .module_loader(loader)
        .build()
        .map_err(|err| {
            Box::new(ScriptError {
                kind: ScriptErrorKind::UncaughtException,
                scope: scope.clone(),
                message: err.to_string(),
                line: None,
                column: None,
                stack: None,
            })
        })?;

    {
        let limits = context.runtime_limits_mut();
        limits.set_recursion_limit(RECURSION_LIMIT);
        limits.set_loop_iteration_limit(LOOP_ITERATION_LIMIT);
        limits.set_stack_size_limit(STACK_SIZE_LIMIT);
    }

    context.insert_data(state.clone());
    crate::web_globals::install(&mut context).map_err(|e| Box::new(classify_error(&e, scope, &mut context)))?;
    crate::pm::install(&mut context).map_err(|e| Box::new(classify_error(&e, scope, &mut context)))?;
    crate::bruno::install(&mut context).map_err(|e| Box::new(classify_error(&e, scope, &mut context)))?;

    let shared = if shared_layers
        .iter()
        .all(|l| l.source.trim().is_empty() && l.source.len() <= MAX_SCRIPT_SOURCE_BYTES)
    {
        EMPTY_SHARED_EXPORTS.with(Rc::clone)
    } else {
        Rc::new(crate::shared::load_shared_layers(shared_layers, &mut context)?)
    };
    context.insert_data(shared.clone());
    state.borrow_mut().scope = scope.clone();
    Ok((context, shared))
}

struct CollectOnDrop;

impl Drop for CollectOnDrop {
    fn drop(&mut self) {
        // Reclaim dead Boa GC arenas right after a layer's Context drops so
        // persistent pooled script worker threads stay near zero steady-state heap.
        boa_engine::gc::force_collect();
    }
}

fn eval_template_calls(input: ScriptPhaseInput) -> ScriptPhaseOutput {
    let _collect = CollectOnDrop;
    let started_at = Instant::now();
    let scope = input
        .shared_layers
        .last()
        .map(|l| l.scope.clone())
        .unwrap_or(ScriptScope::Project);
    let mut info = input.info;
    if info.event_name.is_empty() {
        info.event_name = ScriptPhase::PreRequest.event_name().to_string();
    }
    let state = LayerState {
        phase: ScriptPhase::PreRequest,
        scope: scope.clone(),
        started_at,
        draft: input.request.clone(),
        response: None,
        cached_response_json: None,
        cookies: input.cookies,
        variables: input.variables.clone(),
        info,
        mutations: Vec::new(),
        logs: Vec::new(),
        log_bytes: 0,
        logs_truncated: false,
        tests: Vec::new(),
        tests_truncated: false,
        replace_counter: 0,
        urls: Vec::new(),
        url_params: Vec::new(),
    };
    let state_rc = Rc::new(RefCell::new(state));
    let mut results = Vec::with_capacity(input.template_calls.len());
    let error = match build_sandbox_context(&scope, &input.shared_layers, state_rc.clone()) {
        Ok((mut context, shared)) => {
            for call in &input.template_calls {
                results.push(crate::shared::call_shared_export(&shared, call, &mut context));
            }
            None
        }
        Err(err) => Some(*err),
    };
    let mut finished = state_rc.borrow_mut();
    ScriptPhaseOutput {
        request: input.request,
        runtime: input.variables.runtime,
        mutations: Vec::new(),
        logs: std::mem::take(&mut finished.logs),
        tests: Vec::new(),
        template_results: results,
        error,
    }
}

fn run_single_layer(
    layer: &ScriptLayer,
    shared_layers: &[ScriptLayer],
    state: Rc<RefCell<LayerState>>,
) -> Result<(), Box<ScriptError>> {
    let scope = layer.scope.clone();
    let (mut context, _) = build_sandbox_context(&scope, shared_layers, state)?;

    context
        .eval(Source::from_bytes(layer.source.as_bytes()))
        .map(|_| ())
        .map_err(|err| Box::new(classify_error(&err, &scope, &mut context)))
}

pub(crate) fn classify_error(err: &JsError, scope: &ScriptScope, context: &mut Context) -> ScriptError {
    if let Some(engine) = err.as_engine() {
        return ScriptError {
            kind: ScriptErrorKind::RuntimeLimit,
            scope: scope.clone(),
            message: engine.to_string(),
            line: None,
            column: None,
            stack: None,
        };
    }

    let full = err.to_string();
    let (line, column) = parse_location_from_text(&full);
    if let Ok(native) = err.try_native(context) {
        let msg = native.message().trim().to_string();
        if let Some(stripped) = msg.strip_prefix(FORBIDDEN_PREFIX) {
            return ScriptError {
                kind: ScriptErrorKind::ForbiddenApi,
                scope: scope.clone(),
                message: stripped.to_string(),
                line,
                column,
                stack: stack_part(&full),
            };
        }
        if matches!(native.kind(), JsNativeErrorKind::Syntax) {
            return ScriptError {
                kind: ScriptErrorKind::Syntax,
                scope: scope.clone(),
                message: if msg.is_empty() { full.clone() } else { msg },
                line,
                column,
                stack: stack_part(&full),
            };
        }
        if matches!(native.kind(), JsNativeErrorKind::Range)
            && (msg.contains("maximum buffer size") || msg.contains("array length"))
        {
            return ScriptError {
                kind: ScriptErrorKind::MemoryLimit,
                scope: scope.clone(),
                message: msg,
                line,
                column,
                stack: stack_part(&full),
            };
        }
    }

    let message = if let Some(stripped) = full.strip_prefix(FORBIDDEN_PREFIX) {
        stripped.to_string()
    } else if full.contains(FORBIDDEN_PREFIX) {
        let cleaned = full.replace(FORBIDDEN_PREFIX, "");
        return ScriptError {
            kind: ScriptErrorKind::ForbiddenApi,
            scope: scope.clone(),
            message: cleaned,
            line,
            column,
            stack: stack_part(&full),
        };
    } else {
        full.lines().next().unwrap_or(&full).to_string()
    };

    ScriptError {
        kind: ScriptErrorKind::UncaughtException,
        scope: scope.clone(),
        message,
        line,
        column,
        stack: stack_part(&full),
    }
}

fn stack_part(full: &str) -> Option<String> {
    full.contains('\n').then(|| full.to_string())
}

fn parse_location_from_text(text: &str) -> (Option<u32>, Option<u32>) {
    for needle in ["at line ", " at ", "location "] {
        if let Some(pos) = text.find(needle) {
            let tail = &text[pos + needle.len()..];
            let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(line) = digits.parse::<u32>() {
                let rest = &tail[digits.len()..];
                if let Some(after_colon) = rest.strip_prefix(':') {
                    let col_digits: String = after_colon.chars().take_while(|c| c.is_ascii_digit()).collect();
                    if let Ok(col) = col_digits.parse::<u32>() {
                        return (Some(line), Some(col));
                    }
                }
                return (Some(line), None);
            }
        }
    }
    (None, None)
}
