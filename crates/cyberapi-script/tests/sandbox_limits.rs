//! Sandbox security limits, multi-layer isolation, console caps, and 1s timeout tests.

use cyberapi_core::ItemId;
use cyberapi_core::script::{
    MAX_SCRIPT_CONSOLE_LINES, MAX_SCRIPT_SOURCE_BYTES, ScriptErrorKind, ScriptLayer, ScriptPhase, ScriptPhaseInput,
    ScriptRequestDraft, ScriptScope, ScriptVariableLayers,
};
use cyberapi_script::{default_runner, run_phase_in_process};
use pretty_assertions::assert_eq;

fn layers_input(phase: ScriptPhase, layers: Vec<(ScriptScope, &str)>) -> ScriptPhaseInput {
    ScriptPhaseInput {
        phase,
        layers: layers
            .into_iter()
            .map(|(scope, source)| ScriptLayer {
                scope,
                source: source.to_string(),
            })
            .collect(),
        request: ScriptRequestDraft::default(),
        response: None,
        cookies: Default::default(),
        variables: ScriptVariableLayers::default(),
        info: Default::default(),
        ..Default::default()
    }
}

#[test]
fn fresh_context_per_layer_isolates_locals_while_forwarding_runtime() {
    let input = layers_input(
        ScriptPhase::PreRequest,
        vec![
            (
                ScriptScope::Project,
                "let secretLocal = 42; pm.environment.set('fromProj', 'p1'); pm.request.headers.add({key:'X-Layer',value:'proj'});",
            ),
            (
                ScriptScope::Api {
                    id: ItemId::new("a1"),
                    name: "API".into(),
                },
                "if (typeof secretLocal !== 'undefined') throw new Error('leaked!'); pm.environment.set('fromApi', pm.environment.get('fromProj') + '+a');",
            ),
        ],
    );
    let out = run_phase_in_process(input);
    assert_eq!(out.error, None);
    assert_eq!(out.runtime.get("fromProj"), Some("p1"));
    assert_eq!(out.runtime.get("fromApi"), Some("p1+a"));
}

#[test]
fn post_response_error_becomes_failed_test_and_runs_next_layer() {
    let mut input = layers_input(
        ScriptPhase::PostResponse,
        vec![
            (ScriptScope::Project, "throw new Error('project boom');"),
            (
                ScriptScope::Api {
                    id: ItemId::new("a1"),
                    name: "API".into(),
                },
                "pm.test('api still runs', () => pm.expect(1).to.equal(1));",
            ),
        ],
    );
    input.response = Some(Default::default());
    let out = run_phase_in_process(input);
    assert!(out.error.is_some());
    assert_eq!(out.tests.len(), 2);
    assert!(!out.tests[0].passed);
    assert!(out.tests[1].passed);
}

#[test]
fn enforces_source_size_loop_recursion_buffer_and_console_limits() {
    let too_big = ";".repeat(MAX_SCRIPT_SOURCE_BYTES + 1);
    let out_big = run_phase_in_process(layers_input(
        ScriptPhase::PreRequest,
        vec![(ScriptScope::Project, &too_big)],
    ));
    assert_eq!(out_big.error.map(|e| e.kind), Some(ScriptErrorKind::TooLarge));

    let out_loop = run_phase_in_process(layers_input(
        ScriptPhase::PreRequest,
        vec![(ScriptScope::Project, "while (true) {}")],
    ));
    assert_eq!(out_loop.error.map(|e| e.kind), Some(ScriptErrorKind::RuntimeLimit));

    let out_regex_loop = run_phase_in_process(layers_input(
        ScriptPhase::PreRequest,
        vec![(ScriptScope::Project, r#"while (true) { /a/.test("a"); }"#)],
    ));
    assert_eq!(
        out_regex_loop.error.map(|e| e.kind),
        Some(ScriptErrorKind::RuntimeLimit)
    );

    let out_rec = run_phase_in_process(layers_input(
        ScriptPhase::PreRequest,
        vec![(ScriptScope::Project, "function f(n){ return f(n+1); } f(0);")],
    ));
    assert_eq!(out_rec.error.map(|e| e.kind), Some(ScriptErrorKind::RuntimeLimit));

    let out_buf = run_phase_in_process(layers_input(
        ScriptPhase::PreRequest,
        vec![(ScriptScope::Project, "new ArrayBuffer(16 * 1024 * 1024);")],
    ));
    assert_eq!(out_buf.error.map(|e| e.kind), Some(ScriptErrorKind::MemoryLimit));

    let out_logs = run_phase_in_process(layers_input(
        ScriptPhase::PreRequest,
        vec![(
            ScriptScope::Project,
            "for (let i = 0; i < 150; i++) console.log('line', i);",
        )],
    ));
    assert_eq!(out_logs.error, None);
    assert_eq!(out_logs.logs.len(), MAX_SCRIPT_CONSOLE_LINES);
}

#[test]
fn threaded_runner_aborts_catastrophic_regex_within_timeout() {
    let runner = default_runner();
    let input = layers_input(
        ScriptPhase::PreRequest,
        vec![(ScriptScope::Project, "/^(a+)+$/.test('a'.repeat(32) + '!');")],
    );
    let out = futures::executor::block_on(runner.run_phase(input));
    assert_eq!(out.error.map(|e| e.kind), Some(ScriptErrorKind::Timeout));

    let replace_out = run_phase_in_process(layers_input(
        ScriptPhase::PreRequest,
        vec![(ScriptScope::Project, "('a'.repeat(32) + '!').replace(/^(a+)+$/g, '')")],
    ));
    assert_eq!(replace_out.error.map(|e| e.kind), Some(ScriptErrorKind::Timeout));
}

#[test]
fn memory_bomb_string_doubling_and_typed_array_caps() {
    let bomb = run_phase_in_process(layers_input(
        ScriptPhase::PreRequest,
        vec![(
            ScriptScope::Project,
            r#"let s = "x".repeat(1024); for (let i = 0; i < 28; i++) { s = s + s; }"#,
        )],
    ));
    assert_eq!(
        bomb.error.as_ref().map(|e| e.kind),
        Some(ScriptErrorKind::MemoryLimit),
        "{:?}",
        bomb.error
    );

    for src in [
        "const arr = []; for (let i = 0; i < 20000; i++) arr.push(new Uint8Array(4096));",
        "new Uint8Array(16 * 1024 * 1024);",
        "new Int32Array(3 * 1024 * 1024);",
        "new ((new ArrayBuffer(0)).constructor)(16 * 1024 * 1024);",
        "new Uint8Array(1024).buffer.transfer(16 * 1024 * 1024);",
    ] {
        let out = run_phase_in_process(layers_input(ScriptPhase::PreRequest, vec![(ScriptScope::Project, src)]));
        assert_eq!(
            out.error.as_ref().map(|e| e.kind),
            Some(ScriptErrorKind::MemoryLimit),
            "{src}: {:?}",
            out.error
        );
    }

    let thrown_null = run_phase_in_process(layers_input(
        ScriptPhase::PreRequest,
        vec![(ScriptScope::Project, "throw null;")],
    ));
    assert_eq!(
        thrown_null.error.map(|e| e.kind),
        Some(ScriptErrorKind::UncaughtException)
    );
}

#[test]
fn repeated_catastrophic_regex_runs_complete_under_1s_without_leaking_threads() {
    let runner = default_runner();
    // Run more than MAX_HUNG_THREADS (4) sequentially; each must interrupt cleanly inside
    // QuickJS (< 1s) without leaving threads stranded in the watchdog pool.
    for i in 0..6 {
        let started = std::time::Instant::now();
        let out = futures::executor::block_on(runner.run_phase(layers_input(
            ScriptPhase::PreRequest,
            vec![(ScriptScope::Project, "/^(a+)+$/.test('a'.repeat(32) + '!');")],
        )));
        let elapsed = started.elapsed();
        assert_eq!(
            out.error.as_ref().map(|e| e.kind),
            Some(ScriptErrorKind::Timeout),
            "iteration {i}: {:?}",
            out.error
        );
        assert!(
            elapsed < std::time::Duration::from_millis(1500),
            "iteration {i} took {elapsed:?}"
        );
    }
}

#[test]
fn gc_cycles_on_globals_and_builtins_free_runtime_cleanly() {
    let script = r#"
        const cycle = {};
        cycle.self = cycle;
        globalThis.cycle = globalThis;
        CryptoJS.cycle = cycle;
        pm.variables.cycle = pm;
        RegExp.prototype.cycle = cycle;
        if (!/a/.test("abc")) throw new Error("re");
        const u = new URL("https://example.com/a?b=1");
        u.self = u;
        pm.variables.set("u", u.searchParams.get("b"));
    "#;
    for _ in 0..3 {
        let out = run_phase_in_process(layers_input(
            ScriptPhase::PreRequest,
            vec![(ScriptScope::Project, script)],
        ));
        assert_eq!(out.error, None);
        assert_eq!(out.runtime.get("u"), Some("1"));
    }
}

#[test]
fn warm_runtime_skips_empty_layers_resets_budgets_and_discards_after_limits() {
    // Empty and whitespace-only layers short-circuit without runtime side effects.
    let blank = run_phase_in_process(layers_input(
        ScriptPhase::PreRequest,
        vec![
            (ScriptScope::Project, ""),
            (
                ScriptScope::Api {
                    id: ItemId::new("a0"),
                    name: "Blank".into(),
                },
                "   \n\t  ",
            ),
        ],
    ));
    assert_eq!(blank.error, None);

    // Multiple warm runs with loops well below MAX_BYTECODE_POLLS must not accumulate
    // bytecode poll counts across runs, and global state must remain isolated.
    for i in 0..10 {
        let src = format!(
            "if (typeof leaked !== 'undefined') throw new Error('leaked'); globalThis.leaked = {i}; let sum = 0; for (let j = 0; j < 2000; j++) sum += j; pm.variables.set('sum', String(sum));"
        );
        let out = run_phase_in_process(layers_input(
            ScriptPhase::PreRequest,
            vec![
                (ScriptScope::Project, "   "),
                (
                    ScriptScope::Api {
                        id: ItemId::new("a1"),
                        name: "Loop".into(),
                    },
                    &src,
                ),
            ],
        ));
        assert_eq!(out.error, None, "iteration {i}");
        assert_eq!(out.runtime.get("sum"), Some("1999000"));
    }

    // Limit errors (op budget, memory limit, timeout) discard the thread-local Runtime
    // and subsequent runs on the same thread recreate a healthy Runtime.
    for (src, expected_kind) in [
        ("while (true) {}", ScriptErrorKind::RuntimeLimit),
        ("new ArrayBuffer(16 * 1024 * 1024);", ScriptErrorKind::MemoryLimit),
        ("/^(a+)+$/.test('a'.repeat(30) + '!');", ScriptErrorKind::Timeout),
    ] {
        let err_out = run_phase_in_process(layers_input(ScriptPhase::PreRequest, vec![(ScriptScope::Project, src)]));
        assert_eq!(err_out.error.as_ref().map(|e| e.kind), Some(expected_kind), "{src}");

        let ok_out = run_phase_in_process(layers_input(
            ScriptPhase::PreRequest,
            vec![(
                ScriptScope::Project,
                "pm.variables.set('recovered', CryptoJS.SHA256('ok').toString());",
            )],
        ));
        assert_eq!(ok_out.error, None, "recovery after {expected_kind:?}");
        assert_eq!(
            ok_out.runtime.get("recovered").map(str::len),
            Some(64),
            "expected valid sha256 after recovery"
        );
    }
}
