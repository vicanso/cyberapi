//! QuickJS VM setup, runtime limits (64 MiB memory, stack, 8 MiB ArrayBuffer,
//! 1,000 ms wall-clock + op-budget interrupt handler), and sequential layer execution.

use crate::expect::{ExpectProtos, ExpectProtosRef};
use crate::pm::PmCacheRef;
use crate::shared::{NoExternalModuleLoader, SharedExports, SharedExportsRef};
use crate::state::{FORBIDDEN_PREFIX, LayerState, SharedState, format_js_value};
use cyberapi_core::script::{
    MAX_SCRIPT_SOURCE_BYTES, ScriptError, ScriptErrorKind, ScriptLayer, ScriptPhase, ScriptPhaseInput,
    ScriptPhaseOutput, ScriptScope, ScriptTestResult, SharedTemplateOutcome,
};
use rquickjs::context::EvalOptions;
use rquickjs::convert::Coerced;
use rquickjs::function::{Opt, This};
use rquickjs::{Context, Ctx, Error, FromJs, Function, Runtime, String as JsString, Value};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use web_time::Instant;

const MAX_MEMORY_BYTES: usize = 64 * 1024 * 1024;
const MAX_STACK_BYTES: usize = 256 * 1024;
// 800 ms keeps QuickJS inside the 1,000 ms host runner / worker watchdog so
// hung regex loops abort cleanly inside the VM instead of abandoning threads.
const SCRIPT_TIMEOUT_NS: u64 = 800_000_000;
// QuickJS polls `interrupt_handler` every 10,000 bytecode jumps (`JS_INTERRUPT_COUNTER_INIT`).
// 200 bytecode polls (~2M jumps, 20x the old 100k Boa loop budget) plus 1 poll per 50
// `RegExp.prototype.exec` calls (~10k regex invocations) terminates spin loops in ~1-15 ms
// (well inside `SCRIPT_TIMEOUT` even on slow `-O0` CI). Backtracking polls *inside*
// `RegExp.prototype.exec` (`libregexp`) are excluded via `regexp_depth` so single
// catastrophic regexes always run up to `SCRIPT_TIMEOUT` (`ScriptErrorKind::Timeout`).
const MAX_BYTECODE_POLLS: u64 = 200;
const REGEXP_CALLS_PER_POLL: u64 = 50;
const OOM_PROBE: &str = match std::str::from_utf8(&[b' '; 64 * 1024]) {
    Ok(s) => s,
    Err(_) => "",
};

static TIME_EPOCH: OnceLock<Instant> = OnceLock::new();

fn now_ns() -> u64 {
    let elapsed = TIME_EPOCH.get_or_init(Instant::now).elapsed().as_nanos();
    u64::try_from(elapsed).unwrap_or(u64::MAX)
}

#[derive(Default)]
pub(crate) struct InterruptState {
    pub started_ns: AtomicU64,
    pub bytecode_polls: AtomicU64,
    pub regexp_calls: AtomicU64,
    pub regexp_depth: AtomicU32,
    pub timed_out: AtomicBool,
    pub op_budget_exceeded: AtomicBool,
    pub limit_error: AtomicBool,
}

impl InterruptState {
    pub(crate) fn new() -> Self {
        let state = Self::default();
        state.reset();
        state
    }

    pub(crate) fn reset(&self) {
        self.started_ns.store(now_ns(), Ordering::Relaxed);
        self.bytecode_polls.store(0, Ordering::Relaxed);
        self.regexp_calls.store(0, Ordering::Relaxed);
        self.regexp_depth.store(0, Ordering::Relaxed);
        self.timed_out.store(false, Ordering::Relaxed);
        self.op_budget_exceeded.store(false, Ordering::Relaxed);
        self.limit_error.store(false, Ordering::Relaxed);
    }

    fn elapsed_ns(&self) -> u64 {
        now_ns().saturating_sub(self.started_ns.load(Ordering::Relaxed))
    }

    fn should_discard_runtime(&self) -> bool {
        self.timed_out.load(Ordering::Relaxed)
            || self.op_budget_exceeded.load(Ordering::Relaxed)
            || self.limit_error.load(Ordering::Relaxed)
    }
}

struct WarmRuntime {
    rt: Runtime,
    interrupt: Arc<InterruptState>,
}

thread_local! {
    static WARM_RUNTIME: RefCell<Option<WarmRuntime>> = const { RefCell::new(None) };
}

struct SandboxCaches<'js> {
    shared: SharedExportsRef<'js>,
    pm: PmCacheRef<'js>,
    expect_protos: ExpectProtosRef<'js>,
}

impl<'js> SandboxCaches<'js> {
    fn new() -> Self {
        Self {
            shared: Rc::new(RefCell::new(SharedExports::default())),
            pm: Rc::new(RefCell::new(None)),
            expect_protos: Rc::new(RefCell::new(ExpectProtos::default())),
        }
    }
}

struct ClearCachesOnDrop<'a, 'js>(&'a SandboxCaches<'js>);

impl Drop for ClearCachesOnDrop<'_, '_> {
    fn drop(&mut self) {
        self.0.shared.borrow_mut().clear();
        *self.0.pm.borrow_mut() = None;
        self.0.expect_protos.borrow_mut().clear();
    }
}

pub(crate) fn run_phase_in_process(input: ScriptPhaseInput) -> ScriptPhaseOutput {
    if input.layers.iter().all(|layer| layer.source.trim().is_empty()) {
        if input.template_calls.is_empty() {
            return crate::empty_output(input);
        }
        return eval_template_calls(input);
    }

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

fn create_warm_runtime(scope: &ScriptScope) -> std::result::Result<WarmRuntime, Box<ScriptError>> {
    let map_init_err = |err: rquickjs::Error| {
        Box::new(ScriptError {
            kind: ScriptErrorKind::RuntimeLimit,
            scope: scope.clone(),
            message: err.to_string(),
            line: None,
            column: None,
            stack: None,
        })
    };

    let rt = Runtime::new().map_err(map_init_err)?;
    rt.set_memory_limit(MAX_MEMORY_BYTES);
    rt.set_max_stack_size(MAX_STACK_BYTES);
    rt.set_loader(NoExternalModuleLoader, NoExternalModuleLoader);

    let interrupt = Arc::new(InterruptState::new());
    let interrupt_cb = Arc::clone(&interrupt);
    rt.set_interrupt_handler(Some(Box::new(move || {
        if interrupt_cb.elapsed_ns() >= SCRIPT_TIMEOUT_NS {
            interrupt_cb.timed_out.store(true, Ordering::Relaxed);
            return true;
        }
        if interrupt_cb.regexp_depth.load(Ordering::Relaxed) == 0 {
            let polls = interrupt_cb.bytecode_polls.fetch_add(1, Ordering::Relaxed) + 1;
            if polls >= MAX_BYTECODE_POLLS {
                interrupt_cb.op_budget_exceeded.store(true, Ordering::Relaxed);
                return true;
            }
        }
        false
    })));

    Ok(WarmRuntime { rt, interrupt })
}

fn with_warm_context<T, F>(scope: &ScriptScope, f: F) -> std::result::Result<T, Box<ScriptError>>
where
    F: for<'js> FnOnce(&Ctx<'js>, &Arc<InterruptState>) -> std::result::Result<T, Box<ScriptError>>,
{
    let warm = match WARM_RUNTIME.with(|cell| cell.borrow_mut().take()) {
        Some(warm) => warm,
        None => create_warm_runtime(scope)?,
    };

    warm.interrupt.reset();

    let context = match Context::full(&warm.rt) {
        Ok(ctx) => ctx,
        Err(err) => {
            drop(warm);
            return Err(Box::new(ScriptError {
                kind: ScriptErrorKind::MemoryLimit,
                scope: scope.clone(),
                message: err.to_string(),
                line: None,
                column: None,
                stack: None,
            }));
        }
    };

    let res = context.with(|ctx| f(&ctx, &warm.interrupt));
    drop(context);

    let discard = warm.interrupt.should_discard_runtime()
        || matches!(
            &res,
            Err(err)
                if matches!(
                    err.kind,
                    ScriptErrorKind::MemoryLimit | ScriptErrorKind::RuntimeLimit | ScriptErrorKind::Timeout
                )
        );

    if discard {
        drop(warm);
    } else {
        warm.rt.run_gc();
        WARM_RUNTIME.with(|cell| {
            *cell.borrow_mut() = Some(warm);
        });
    }

    res
}

struct RegexpDepthGuard<'a>(&'a AtomicU32);

impl Drop for RegexpDepthGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn install_regexp_guard<'js>(ctx: &Ctx<'js>, interrupt: &Arc<InterruptState>) -> rquickjs::Result<()> {
    let interrupt_guard = Arc::clone(interrupt);
    let guard_fn = Function::new(
        ctx.clone(),
        move |orig: Function<'js>, this_val: Value<'js>, input: Opt<Value<'js>>| {
            let calls = interrupt_guard.regexp_calls.fetch_add(1, Ordering::Relaxed) + 1;
            if calls.is_multiple_of(REGEXP_CALLS_PER_POLL) {
                interrupt_guard.bytecode_polls.fetch_add(1, Ordering::Relaxed);
            }
            interrupt_guard.regexp_depth.fetch_add(1, Ordering::Relaxed);
            let _guard = RegexpDepthGuard(&interrupt_guard.regexp_depth);
            match input.0 {
                Some(arg) => orig.call::<_, Value<'js>>((This(this_val), arg)),
                None => orig.call::<_, Value<'js>>((This(this_val),)),
            }
        },
    )?;
    let installer: Function = ctx.eval(
        r#"(function(guardCall) {
            const origExec = RegExp.prototype.exec;
            if (typeof origExec !== "function") return;
            Object.defineProperty(RegExp.prototype, "exec", {
                value: function exec(string) {
                    return arguments.length === 0
                        ? guardCall(origExec, this)
                        : guardCall(origExec, this, string);
                },
                writable: true,
                enumerable: false,
                configurable: true,
            });
        })"#,
    )?;
    installer.call::<_, ()>((guard_fn,))
}

fn install_sandbox<'js>(
    ctx: &Ctx<'js>,
    scope: &ScriptScope,
    shared_layers: &[ScriptLayer],
    state: &SharedState,
    caches: &SandboxCaches<'js>,
    interrupt: &Arc<InterruptState>,
) -> std::result::Result<(), Box<ScriptError>> {
    install_regexp_guard(ctx, interrupt).map_err(|e| Box::new(classify_error(ctx, e, scope, interrupt)))?;
    crate::web_globals::install(ctx, state).map_err(|e| Box::new(classify_error(ctx, e, scope, interrupt)))?;
    crate::pm::install(ctx, state, &caches.shared, &caches.pm, &caches.expect_protos)
        .map_err(|e| Box::new(classify_error(ctx, e, scope, interrupt)))?;
    crate::bruno::install(ctx, state, &caches.shared)
        .map_err(|e| Box::new(classify_error(ctx, e, scope, interrupt)))?;

    let has_shared = shared_layers
        .iter()
        .any(|l| !l.source.trim().is_empty() || l.source.len() > MAX_SCRIPT_SOURCE_BYTES);
    if has_shared {
        let loaded = crate::shared::load_shared_layers(ctx, shared_layers, state, interrupt)?;
        *caches.shared.borrow_mut() = loaded;
    }
    state.borrow_mut().scope = scope.clone();
    Ok(())
}

fn eval_template_calls(input: ScriptPhaseInput) -> ScriptPhaseOutput {
    if input
        .shared_layers
        .iter()
        .all(|l| l.source.trim().is_empty() && l.source.len() <= MAX_SCRIPT_SOURCE_BYTES)
    {
        return ScriptPhaseOutput {
            request: input.request,
            runtime: input.variables.runtime,
            mutations: Vec::new(),
            logs: Vec::new(),
            tests: Vec::new(),
            template_results: vec![SharedTemplateOutcome::Unknown; input.template_calls.len()],
            error: None,
        };
    }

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

    let error = with_warm_context(&scope, |ctx, interrupt| {
        let caches = SandboxCaches::new();
        let _clear = ClearCachesOnDrop(&caches);
        install_sandbox(ctx, &scope, &input.shared_layers, &state_rc, &caches, interrupt)?;
        let exports = caches.shared.borrow();
        for call in &input.template_calls {
            results.push(crate::shared::call_shared_export(
                ctx, &exports, call, &state_rc, interrupt,
            ));
        }
        Ok(())
    })
    .err()
    .map(|err| *err);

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
    state: SharedState,
) -> std::result::Result<(), Box<ScriptError>> {
    let scope = layer.scope.clone();
    with_warm_context(&scope, |ctx, interrupt| {
        let caches = SandboxCaches::new();
        let _clear = ClearCachesOnDrop(&caches);
        install_sandbox(ctx, &scope, shared_layers, &state, &caches, interrupt)?;

        let mut opts = EvalOptions::default();
        opts.global = true;
        opts.strict = false;
        opts.filename = Some("script.js".to_string());
        ctx.eval_with_options::<(), _>(layer.source.as_bytes(), opts)
            .map_err(|err| Box::new(classify_error(ctx, err, &scope, interrupt)))
    })
}

pub(crate) fn is_limit_exception<'js>(ctx: &Ctx<'js>, exc: &Value<'js>) -> bool {
    if exc.is_uncatchable_error() {
        return true;
    }
    let Some(obj) = exc.as_object() else {
        return false;
    };
    let name = obj
        .get::<_, Option<Coerced<JsString<'js>>>>("name")
        .ok()
        .flatten()
        .and_then(|s| s.0.to_string_lossy().ok())
        .unwrap_or_default();
    let msg = obj
        .get::<_, Option<Coerced<JsString<'js>>>>("message")
        .ok()
        .flatten()
        .and_then(|s| s.0.to_string_lossy().ok())
        .unwrap_or_default();
    let _ = ctx;
    if name == "InternalError"
        && (msg.contains("out of memory") || msg.contains("stack overflow") || msg.contains("interrupted"))
    {
        return true;
    }
    name == "RangeError" && msg.contains("Maximum call stack size exceeded")
}

pub(crate) fn classify_error<'js>(
    ctx: &Ctx<'js>,
    err: Error,
    scope: &ScriptScope,
    interrupt: &InterruptState,
) -> ScriptError {
    let error = classify_error_inner(ctx, err, scope, interrupt);
    if matches!(
        error.kind,
        ScriptErrorKind::MemoryLimit | ScriptErrorKind::RuntimeLimit | ScriptErrorKind::Timeout
    ) {
        interrupt.limit_error.store(true, Ordering::Relaxed);
    }
    error
}

fn classify_error_inner<'js>(
    ctx: &Ctx<'js>,
    err: Error,
    scope: &ScriptScope,
    interrupt: &InterruptState,
) -> ScriptError {
    if interrupt.timed_out.load(Ordering::Relaxed) {
        return ScriptError {
            kind: ScriptErrorKind::Timeout,
            scope: scope.clone(),
            message: "script execution exceeded 1,000 ms timeout".to_string(),
            line: None,
            column: None,
            stack: None,
        };
    }
    if interrupt.op_budget_exceeded.load(Ordering::Relaxed) {
        return ScriptError {
            kind: ScriptErrorKind::RuntimeLimit,
            scope: scope.clone(),
            message: "script execution exceeded operation limit".to_string(),
            line: None,
            column: None,
            stack: None,
        };
    }
    if matches!(err, Error::Allocation) {
        return ScriptError {
            kind: ScriptErrorKind::MemoryLimit,
            scope: scope.clone(),
            message: "script exceeded 64 MiB VM memory limit".to_string(),
            line: None,
            column: None,
            stack: None,
        };
    }
    if !matches!(err, Error::Exception) {
        return ScriptError {
            kind: ScriptErrorKind::UncaughtException,
            scope: scope.clone(),
            message: err.to_string(),
            line: None,
            column: None,
            stack: None,
        };
    }

    let exc = ctx.catch();
    // When the heap is within ~200 bytes of `MAX_MEMORY_BYTES`, QuickJS's
    // `JS_ThrowOutOfMemory` fails to allocate `InternalError("out of memory")`
    // itself and falls back to throwing `JS_NULL` (`JS_ThrowError2`). Probe a
    // 64 KiB QuickJS string to distinguish OOM `JS_NULL` from `throw null;`.
    if exc.is_null() && JsString::from_str(ctx.clone(), OOM_PROBE).is_err() {
        let _ = ctx.catch();
        return ScriptError {
            kind: ScriptErrorKind::MemoryLimit,
            scope: scope.clone(),
            message: "out of memory".to_string(),
            line: None,
            column: None,
            stack: None,
        };
    }
    let uncatchable = exc.is_uncatchable_error();

    if let Some(obj) = exc.as_object() {
        let name = obj
            .get::<_, Option<Coerced<JsString<'js>>>>("name")
            .ok()
            .flatten()
            .and_then(|s| s.0.to_string_lossy().ok())
            .unwrap_or_default();
        let msg = obj
            .get::<_, Option<Coerced<JsString<'js>>>>("message")
            .ok()
            .flatten()
            .and_then(|s| s.0.to_string_lossy().ok())
            .unwrap_or_default();
        let stack = obj
            .get::<_, Option<Coerced<JsString<'js>>>>("stack")
            .ok()
            .flatten()
            .and_then(|s| s.0.to_string_lossy().ok())
            .filter(|s| !s.trim().is_empty());
        let (line, column) = stack.as_deref().map_or((None, None), parse_location_from_stack);

        // QuickJS marks *every* InternalError (`out of memory`, `string too long`,
        // `interrupted`) as uncatchable, so inspect `name`/`msg` before falling
        // back to generic uncatchable interruption handling.
        if name == "InternalError" {
            if msg.contains("out of memory") || msg.contains("string too long") {
                return ScriptError {
                    kind: ScriptErrorKind::MemoryLimit,
                    scope: scope.clone(),
                    message: if msg.is_empty() {
                        "out of memory".to_string()
                    } else {
                        msg
                    },
                    line,
                    column,
                    stack,
                };
            }
            if msg.contains("stack overflow") || msg.contains("interrupted") {
                return ScriptError {
                    kind: ScriptErrorKind::RuntimeLimit,
                    scope: scope.clone(),
                    message: msg,
                    line,
                    column,
                    stack,
                };
            }
        }
        if uncatchable {
            return ScriptError {
                kind: ScriptErrorKind::RuntimeLimit,
                scope: scope.clone(),
                message: if msg.is_empty() {
                    "script execution interrupted".to_string()
                } else {
                    msg
                },
                line,
                column,
                stack,
            };
        }

        if let Some(stripped) = msg.strip_prefix(FORBIDDEN_PREFIX) {
            return ScriptError {
                kind: ScriptErrorKind::ForbiddenApi,
                scope: scope.clone(),
                message: stripped.to_string(),
                line,
                column,
                stack,
            };
        }
        if msg.contains(FORBIDDEN_PREFIX) {
            return ScriptError {
                kind: ScriptErrorKind::ForbiddenApi,
                scope: scope.clone(),
                message: msg.replace(FORBIDDEN_PREFIX, ""),
                line,
                column,
                stack,
            };
        }

        if name == "SyntaxError" {
            return ScriptError {
                kind: ScriptErrorKind::Syntax,
                scope: scope.clone(),
                message: if msg.is_empty() {
                    format_js_value(ctx, &exc, 0, false)
                } else {
                    msg
                },
                line,
                column,
                stack,
            };
        }

        if name == "RangeError" {
            if msg.contains("Maximum call stack size exceeded") {
                return ScriptError {
                    kind: ScriptErrorKind::RuntimeLimit,
                    scope: scope.clone(),
                    message: msg,
                    line,
                    column,
                    stack,
                };
            }
            if msg.contains("maximum buffer size")
                || msg.contains("invalid array buffer length")
                || msg.contains("invalid array length")
            {
                return ScriptError {
                    kind: ScriptErrorKind::MemoryLimit,
                    scope: scope.clone(),
                    message: msg,
                    line,
                    column,
                    stack,
                };
            }
        }

        let display_msg = if !msg.is_empty() {
            msg
        } else {
            Coerced::<JsString<'js>>::from_js(ctx, exc.clone())
                .and_then(|s| s.0.to_string_lossy())
                .unwrap_or_else(|_| format_js_value(ctx, &exc, 0, false))
        };
        return ScriptError {
            kind: ScriptErrorKind::UncaughtException,
            scope: scope.clone(),
            message: display_msg,
            line,
            column,
            stack,
        };
    }

    let message = format_js_value(ctx, &exc, 0, false);
    if let Some(stripped) = message.strip_prefix(FORBIDDEN_PREFIX) {
        return ScriptError {
            kind: ScriptErrorKind::ForbiddenApi,
            scope: scope.clone(),
            message: stripped.to_string(),
            line: None,
            column: None,
            stack: None,
        };
    }
    ScriptError {
        kind: ScriptErrorKind::UncaughtException,
        scope: scope.clone(),
        message,
        line: None,
        column: None,
        stack: None,
    }
}

fn parse_location_from_stack(stack: &str) -> (Option<u32>, Option<u32>) {
    for line_str in stack.lines() {
        let trimmed = line_str.trim();
        let Some(rest) = trimmed.strip_prefix("at ") else {
            continue;
        };
        let loc = rest
            .rsplit_once('(')
            .map_or(rest, |(_, inner)| inner.trim_end_matches(')'));
        let parts: Vec<&str> = loc.rsplitn(3, ':').collect();
        if parts.len() >= 2
            && let Ok(col) = parts[0].parse::<u32>()
            && let Ok(line) = parts[1].parse::<u32>()
        {
            return (Some(line), Some(col));
        }
        if let Some((_, line_part)) = loc.rsplit_once(':')
            && let Ok(line) = line_part.parse::<u32>()
        {
            return (Some(line), None);
        }
    }
    (None, None)
}
