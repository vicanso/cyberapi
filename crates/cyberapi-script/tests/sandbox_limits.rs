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
}
