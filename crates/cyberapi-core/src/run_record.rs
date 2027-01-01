//! A12: persisted run records shared by manual runs (the runner) and
//! scheduled monitors (`G7`), with secret-masked, 1 KB-bounded failure details,
//! JUnit/HTML case conversion, and two-run comparison. Response bodies and
//! headers are never stored in a run record.

use crate::assertions::{Assertion, Checked, Outcomes};
use crate::model::HttpMethod;
use crate::response::HttpResponse;
use crate::run::{self, Case, Place};
use crate::secrets::{self, SecretValues};
use crate::{CollectionId, EnvironmentId, ItemId, Timestamp};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;

/// Maximum number of manual run records kept per project.
pub const MANUAL_RUN_LIMIT: usize = 20;

/// Maximum byte length kept for recorded failure actuals and error messages.
pub const MAX_ACTUAL_BYTES: usize = 1024;

/// Minimum absolute latency change (ms) considered notable when comparing runs.
pub const NOTABLE_DELTA_MS: u64 = 100;

/// What started a recorded run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RunTrigger {
    Manual {
        #[serde(default)]
        by: String,
    },
    Monitor {
        #[serde(default)]
        id: String,
        #[serde(default)]
        name: String,
    },
}

impl Default for RunTrigger {
    fn default() -> Self {
        Self::Manual { by: String::new() }
    }
}

impl RunTrigger {
    /// Monitor identifier when triggered by a scheduled monitor (`G7`), or
    /// `None` for manual runs.
    pub fn monitor_id(&self) -> Option<&str> {
        match self {
            Self::Manual { .. } => None,
            Self::Monitor { id, .. } => Some(id.as_str()),
        }
    }
}

/// Outcome of one API execution within a run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StepStatus {
    #[default]
    Passed,
    Failed,
    Skipped,
}

/// Origin of a recorded check inside a step (`Assertion` now, `ScriptTest` in A5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckKind {
    #[default]
    Assertion,
    ScriptTest,
}

/// Result of a single assertion or script test in a step.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CheckRecord {
    pub kind: CheckKind,
    pub label: String,
    pub passed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Persisted result of one API send inside a run (without response body or headers).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RunStepRecord {
    pub pass: u32,
    pub api: ItemId,
    pub name: String,
    pub folders: String,
    pub method: HttpMethod,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_text: Option<String>,
    pub duration_ms: u64,
    pub attempts: u32,
    pub outcome: StepStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub checks: Vec<CheckRecord>,
}

/// Full record of a manual runner or scheduled monitor execution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RunRecord {
    pub id: String,
    pub collection: CollectionId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<ItemId>,
    pub target_name: String,
    pub trigger: RunTrigger,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment_id: Option<EnvironmentId>,
    pub environment_name: String,
    pub started_at: Timestamp,
    pub duration_ms: u64,
    pub passes: u32,
    pub total: u32,
    pub passed: u32,
    pub failed: u32,
    pub skipped: u32,
    pub steps: Vec<RunStepRecord>,
}

impl Default for RunRecord {
    fn default() -> Self {
        Self {
            id: String::new(),
            collection: CollectionId::default(),
            folder: None,
            target_name: String::new(),
            trigger: RunTrigger::default(),
            environment_id: None,
            environment_name: String::new(),
            started_at: Timestamp::default(),
            duration_ms: 0,
            passes: 1,
            total: 0,
            passed: 0,
            failed: 0,
            skipped: 0,
            steps: Vec::new(),
        }
    }
}

impl RunRecord {
    /// Returns a lightweight copy without per-step details for summary listings.
    pub fn summary(self) -> Self {
        Self {
            steps: Vec::new(),
            ..self
        }
    }

    /// Recomputes `total`, `passed`, `failed`, and `skipped` counters from `steps`.
    pub fn recount(&mut self) {
        self.total = u32::try_from(self.steps.len()).unwrap_or(u32::MAX);
        self.passed = u32::try_from(
            self.steps
                .iter()
                .filter(|step| step.outcome == StepStatus::Passed)
                .count(),
        )
        .unwrap_or(u32::MAX);
        self.failed = u32::try_from(
            self.steps
                .iter()
                .filter(|step| step.outcome == StepStatus::Failed)
                .count(),
        )
        .unwrap_or(u32::MAX);
        self.skipped = u32::try_from(
            self.steps
                .iter()
                .filter(|step| step.outcome == StepStatus::Skipped)
                .count(),
        )
        .unwrap_or(u32::MAX);
    }
}

/// Inputs required to construct a [`RunStepRecord`] from a completed step.
pub struct StepInput<'a> {
    pub pass: usize,
    pub api: ItemId,
    pub place: &'a Place,
    pub fallback_method: HttpMethod,
    pub fallback_uri: &'a str,
    pub attempts: u32,
    pub response: &'a Result<HttpResponse, String>,
    pub outcomes: &'a Outcomes,
    pub assertions: &'a [Assertion],
    pub script_tests: &'a [crate::script::ScriptTestResult],
    pub secrets: &'a SecretValues,
    pub skipped: Option<&'a str>,
}

/// Masks secret values first, then truncates to [`MAX_ACTUAL_BYTES`] on a
/// valid UTF-8 character boundary.
pub fn sanitize_text(text: &str, values: &SecretValues) -> String {
    let masked = secrets::mask(text, values);
    if masked.len() <= MAX_ACTUAL_BYTES {
        return masked;
    }
    let mut end = MAX_ACTUAL_BYTES;
    while end > 0 && !masked.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &masked[..end])
}

/// Converts an execution step result into a compact, secret-masked [`RunStepRecord`].
pub fn step_from_result(input: StepInput<'_>) -> RunStepRecord {
    let pass = u32::try_from(input.pass).unwrap_or(u32::MAX);
    if let Some(reason) = input.skipped {
        return RunStepRecord {
            pass,
            api: input.api,
            name: input.place.name.clone(),
            folders: input.place.folders.clone(),
            method: input.fallback_method,
            path: sanitize_text(input.fallback_uri, input.secrets),
            status: None,
            status_text: None,
            duration_ms: 0,
            attempts: 0,
            outcome: StepStatus::Skipped,
            error: Some(sanitize_text(reason, input.secrets)),
            checks: Vec::new(),
        };
    }
    let mut checks: Vec<CheckRecord> = input
        .outcomes
        .iter()
        .filter_map(|(index, outcome)| {
            let assertion = input.assertions.get(*index)?;
            let label = sanitize_text(&run::assertion_label(assertion), input.secrets);
            Some(match outcome {
                Ok(Checked { passed: true, .. }) => CheckRecord {
                    kind: CheckKind::Assertion,
                    label,
                    passed: true,
                    actual: None,
                    error: None,
                },
                Ok(Checked { actual, .. }) => CheckRecord {
                    kind: CheckKind::Assertion,
                    label,
                    passed: false,
                    actual: actual.as_deref().map(|value| sanitize_text(value, input.secrets)),
                    error: None,
                },
                Err(problem) => CheckRecord {
                    kind: CheckKind::Assertion,
                    label,
                    passed: false,
                    actual: None,
                    error: Some(sanitize_text(&run::assertion_problem(problem), input.secrets)),
                },
            })
        })
        .collect();
    for test in input.script_tests {
        let label = if test.scope == crate::script::ScriptScope::Project
            || matches!(&test.scope, crate::script::ScriptScope::Api { id, .. } if id == &input.api)
        {
            test.name.clone()
        } else {
            format!("[{}] {}", test.scope.label(), test.name)
        };
        checks.push(CheckRecord {
            kind: CheckKind::ScriptTest,
            label: sanitize_text(&label, input.secrets),
            passed: test.passed,
            actual: None,
            error: test.error.as_deref().map(|err| sanitize_text(err, input.secrets)),
        });
    }

    let pass = u32::try_from(input.pass).unwrap_or(u32::MAX);
    match input.response {
        Ok(response) => {
            let outcome = if run::held_with_scripts(response, input.outcomes, input.script_tests) {
                StepStatus::Passed
            } else {
                StepStatus::Failed
            };
            RunStepRecord {
                pass,
                api: input.api,
                name: input.place.name.clone(),
                folders: input.place.folders.clone(),
                method: response.request.method,
                path: sanitize_text(&response.sent_path(), input.secrets),
                status: response.status,
                status_text: response
                    .grpc_status()
                    .map(|grpc| format!("{} {}", grpc.code, grpc.name())),
                duration_ms: u64::try_from(response.latency.as_millis()).unwrap_or(u64::MAX),
                attempts: input.attempts,
                outcome,
                error: response.error.as_deref().map(|err| sanitize_text(err, input.secrets)),
                checks,
            }
        }
        Err(why) => RunStepRecord {
            pass,
            api: input.api,
            name: input.place.name.clone(),
            folders: input.place.folders.clone(),
            method: input.fallback_method,
            path: sanitize_text(input.fallback_uri, input.secrets),
            status: None,
            status_text: None,
            duration_ms: 0,
            attempts: input.attempts,
            outcome: StepStatus::Failed,
            error: Some(sanitize_text(why, input.secrets)),
            checks,
        },
    }
}

/// Readable failure lines for one step (checks + transport error).
pub fn step_failure_lines(step: &RunStepRecord) -> Vec<String> {
    let mut lines: Vec<String> = step.error.iter().cloned().collect();
    for check in &step.checks {
        if check.passed {
            continue;
        }
        if let Some(error) = &check.error {
            lines.push(format!("! {}: {error}", check.label));
        } else if let Some(actual) = &check.actual {
            lines.push(format!("✗ {}: was {actual}", check.label));
        } else {
            lines.push(format!("✗ {}: nothing there", check.label));
        }
    }
    if lines.is_empty() && step.outcome == StepStatus::Failed {
        lines.push("an error status, and no assertion asks for it".into());
    }
    lines
}

/// Converts a stored [`RunRecord`] into `(suite_name, cases)` for JUnit XML or
/// HTML report export.
pub fn report_cases(record: &RunRecord) -> (String, Vec<Case>) {
    let suite = if record.target_name.trim().is_empty() {
        "Run".into()
    } else {
        record.target_name.clone()
    };
    let numbered = record.passes > 1;
    let cases = record
        .steps
        .iter()
        .map(|step| {
            let name = if numbered {
                format!("{} [{}]", step.name, step.pass + 1)
            } else {
                step.name.clone()
            };
            let status = match (&step.status_text, step.status, step.outcome) {
                (Some(grpc), _, _) => grpc.clone(),
                (None, Some(code), _) => code.to_string(),
                (None, None, StepStatus::Skipped) => "skipped".into(),
                (None, None, _) if step.error.is_some() => "not sent".into(),
                (None, None, _) => "failed".into(),
            };
            let (failure, skipped) = match step.outcome {
                StepStatus::Passed => (None, None),
                StepStatus::Skipped => (None, Some(step.error.clone().unwrap_or_else(|| "skipped".into()))),
                StepStatus::Failed => {
                    let lines = step_failure_lines(step);
                    (
                        Some(if lines.is_empty() {
                            "did not hold".into()
                        } else {
                            lines.join("\n")
                        }),
                        None,
                    )
                }
            };
            Case {
                name,
                group: step.folders.clone(),
                seconds: step.duration_ms as f64 / 1000.0,
                failure,
                skipped,
                method: step.status.map(|_| step.method),
                path: step.path.clone(),
                status,
            }
        })
        .collect();
    (suite, cases)
}

/// A step whose pass/fail outcome changed between two runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComparedStep {
    pub api: ItemId,
    pub pass: u32,
    pub folders: String,
    pub name: String,
    pub method: HttpMethod,
    pub path: String,
    pub previous_outcome: Option<StepStatus>,
    pub current: RunStepRecord,
}

/// A matched step whose latency shifted significantly between two runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DurationDelta {
    pub api: ItemId,
    pub pass: u32,
    pub folders: String,
    pub name: String,
    pub method: HttpMethod,
    pub path: String,
    pub previous_ms: u64,
    pub current_ms: u64,
    /// Absolute difference (`|current_ms - previous_ms|`).
    pub abs_diff_ms: u64,
}

/// Differences found when aligning `current` against an earlier `previous` run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunComparison {
    pub newly_failed: Vec<ComparedStep>,
    pub newly_passed: Vec<ComparedStep>,
    pub newly_skipped: Vec<ComparedStep>,
    pub duration_changes: Vec<DurationDelta>,
}

impl RunComparison {
    pub fn is_empty(&self) -> bool {
        self.newly_failed.is_empty()
            && self.newly_passed.is_empty()
            && self.newly_skipped.is_empty()
            && self.duration_changes.is_empty()
    }
}

/// Aligns the steps of `previous` and `current` by `(api, pass)` (falling back
/// to `(folders, name, pass)`), reporting newly failed, newly passed, and
/// notable latency changes (`>= 100 ms` and `>= 1.5x`).
pub fn compare_runs(previous: &RunRecord, current: &RunRecord) -> RunComparison {
    let mut used_prev = vec![false; previous.steps.len()];
    let mut matched: Vec<Option<usize>> = vec![None; current.steps.len()];

    for (curr_idx, curr) in current.steps.iter().enumerate() {
        if let Some(prev_idx) = previous
            .steps
            .iter()
            .enumerate()
            .position(|(idx, prev)| !used_prev[idx] && prev.api == curr.api && prev.pass == curr.pass)
        {
            used_prev[prev_idx] = true;
            matched[curr_idx] = Some(prev_idx);
        }
    }

    for (curr_idx, curr) in current.steps.iter().enumerate() {
        if matched[curr_idx].is_some() {
            continue;
        }
        if let Some(prev_idx) = previous.steps.iter().enumerate().position(|(idx, prev)| {
            !used_prev[idx] && prev.folders == curr.folders && prev.name == curr.name && prev.pass == curr.pass
        }) {
            used_prev[prev_idx] = true;
            matched[curr_idx] = Some(prev_idx);
        }
    }

    let mut out = RunComparison::default();
    for (curr_idx, curr) in current.steps.iter().enumerate() {
        let prev = matched[curr_idx].map(|idx| &previous.steps[idx]);
        let prev_outcome = prev.map(|step| step.outcome);
        if curr.outcome == StepStatus::Failed && prev_outcome != Some(StepStatus::Failed) {
            out.newly_failed.push(ComparedStep {
                api: curr.api.clone(),
                pass: curr.pass,
                folders: curr.folders.clone(),
                name: curr.name.clone(),
                method: curr.method,
                path: curr.path.clone(),
                previous_outcome: prev_outcome,
                current: curr.clone(),
            });
        } else if curr.outcome == StepStatus::Passed && prev_outcome == Some(StepStatus::Failed) {
            out.newly_passed.push(ComparedStep {
                api: curr.api.clone(),
                pass: curr.pass,
                folders: curr.folders.clone(),
                name: curr.name.clone(),
                method: curr.method,
                path: curr.path.clone(),
                previous_outcome: prev_outcome,
                current: curr.clone(),
            });
        } else if curr.outcome == StepStatus::Skipped && prev_outcome != Some(StepStatus::Skipped) {
            out.newly_skipped.push(ComparedStep {
                api: curr.api.clone(),
                pass: curr.pass,
                folders: curr.folders.clone(),
                name: curr.name.clone(),
                method: curr.method,
                path: curr.path.clone(),
                previous_outcome: prev_outcome,
                current: curr.clone(),
            });
        }

        if let Some(prev) = prev
            && prev.status.is_some()
            && curr.status.is_some()
            && prev.outcome != StepStatus::Skipped
            && curr.outcome != StepStatus::Skipped
        {
            let abs_diff = curr.duration_ms.abs_diff(prev.duration_ms);
            let hi = curr.duration_ms.max(prev.duration_ms);
            let lo = curr.duration_ms.min(prev.duration_ms);
            if abs_diff >= NOTABLE_DELTA_MS && u128::from(hi) * 2 >= u128::from(lo) * 3 {
                out.duration_changes.push(DurationDelta {
                    api: curr.api.clone(),
                    pass: curr.pass,
                    folders: curr.folders.clone(),
                    name: curr.name.clone(),
                    method: curr.method,
                    path: curr.path.clone(),
                    previous_ms: prev.duration_ms,
                    current_ms: curr.duration_ms,
                    abs_diff_ms: abs_diff,
                });
            }
        }
    }

    out.duration_changes
        .sort_by_key(|delta| (Reverse(delta.abs_diff_ms), delta.api.to_string(), delta.pass));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::VariableId;
    use crate::assertions::{Assertion, Op, Problem, Subject};
    use crate::model::HttpRequest;
    use pretty_assertions::assert_eq;
    use std::collections::BTreeMap;
    use std::time::Duration;

    fn secret_map(pairs: &[(&str, &str)]) -> SecretValues {
        SecretValues(
            pairs
                .iter()
                .map(|(id, val)| (VariableId::new(*id), (*val).to_string()))
                .collect::<BTreeMap<_, _>>(),
        )
    }

    #[test]
    fn sanitize_text_masks_secrets_before_truncating_on_utf8_boundary() {
        // Case 1: secret straddling byte 1024 must still be masked (never leaving partial plaintext).
        let mut raw = "x".repeat(1020);
        raw.push_str("secret_token_tail");
        let secrets = secret_map(&[("k", "secret_token_tail")]);
        let sanitized = sanitize_text(&raw, &secrets);
        assert!(sanitized.len() <= MAX_ACTUAL_BYTES + '…'.len_utf8());
        assert!(!sanitized.contains("secret"));
        assert!(!sanitized.contains("tail"));
        assert!(sanitized.contains('•'));
        assert!(sanitized.ends_with('…'));

        // Case 2: masking a long secret shortens text under 1024 bytes when possible.
        let long_secret = "super_long_secret_value_0123456789";
        let secrets2 = secret_map(&[("k", long_secret)]);
        let mut short_after_mask = "x".repeat(1000);
        short_after_mask.push_str(long_secret);
        let kept = sanitize_text(&short_after_mask, &secrets2);
        assert_eq!(kept.len(), 1000 + crate::secrets::MASK.len());
        assert!(kept.ends_with(crate::secrets::MASK));

        // Multi-byte UTF-8 boundary: 341 * 3 = 1023 bytes + 3-byte char at end -> must cut cleanly at 1023.
        let cjk = "字".repeat(345);
        let cut = sanitize_text(&cjk, &SecretValues::default());
        assert!(cut.ends_with('…'));
        assert_eq!(cut.trim_end_matches('…').len(), 1023);
    }

    #[test]
    fn step_from_result_omits_body_and_captures_failed_checks_and_errors() {
        let api = ItemId::new("api-1");
        let place = Place {
            folders: "users".into(),
            name: "create".into(),
        };
        let secrets = secret_map(&[("token", "my-secret-value")]);
        let resp = Ok(HttpResponse {
            id: "r1".into(),
            api: api.clone(),
            collection: CollectionId::new("c1"),
            request: HttpRequest {
                method: HttpMethod::Post,
                uri: "https://api.test/users".into(),
                ..Default::default()
            },
            url: "https://api.test/users?key=my-secret-value".into(),
            status: Some(500),
            body: b"huge secret response body".to_vec(),
            latency: Duration::from_millis(185),
            ..Default::default()
        });
        let assertions = vec![
            Assertion {
                subject: Subject::Status,
                op: Op::Equals,
                expected: "200".into(),
                ..Default::default()
            },
            Assertion {
                subject: Subject::Json,
                target: "$.token".into(),
                op: Op::Equals,
                expected: "ok".into(),
                ..Default::default()
            },
        ];
        let outcomes = vec![
            (
                0,
                Ok(Checked {
                    passed: false,
                    actual: Some("500".into()),
                }),
            ),
            (1, Err(Problem::NotJson)),
        ];
        let script_tests = vec![crate::script::ScriptTestResult {
            name: "token ok".into(),
            scope: crate::script::ScriptScope::Project,
            passed: false,
            error: Some("bad my-secret-value".into()),
        }];
        let step = step_from_result(StepInput {
            pass: 0,
            api: api.clone(),
            place: &place,
            fallback_method: HttpMethod::Post,
            fallback_uri: "/users",
            attempts: 2,
            response: &resp,
            outcomes: &outcomes,
            assertions: &assertions,
            script_tests: &script_tests,
            secrets: &secrets,
            skipped: None,
        });
        assert_eq!(step.outcome, StepStatus::Failed);
        assert_eq!(step.path, "/users?key=••••");
        assert_eq!(step.status, Some(500));
        assert_eq!(step.duration_ms, 185);
        assert_eq!(step.attempts, 2);
        assert_eq!(step.checks.len(), 3);
        assert_eq!(step.checks[2].kind, CheckKind::ScriptTest);
        assert_eq!(step.checks[2].error.as_deref(), Some("bad ••••"));
        assert!(!step.checks[0].passed);
        assert_eq!(step.checks[0].actual.as_deref(), Some("500"));
        assert_eq!(step.checks[1].error.as_deref(), Some("the body is no JSON"));
        let json = serde_json::to_string(&step).expect("serialize");
        assert!(!json.contains("huge secret response body"));
    }

    #[test]
    fn report_cases_feed_junit_and_html_report() {
        let record = RunRecord {
            id: "run-1".into(),
            collection: CollectionId::new("c1"),
            target_name: "Orders".into(),
            passes: 2,
            steps: vec![
                RunStepRecord {
                    pass: 0,
                    api: ItemId::new("a1"),
                    name: "List".into(),
                    folders: "v1".into(),
                    method: HttpMethod::Get,
                    path: "/orders".into(),
                    status: Some(200),
                    duration_ms: 42,
                    attempts: 1,
                    outcome: StepStatus::Passed,
                    ..Default::default()
                },
                RunStepRecord {
                    pass: 1,
                    api: ItemId::new("a2"),
                    name: "Pay".into(),
                    folders: "v1".into(),
                    method: HttpMethod::Post,
                    path: "/pay".into(),
                    status: Some(502),
                    duration_ms: 120,
                    attempts: 1,
                    outcome: StepStatus::Failed,
                    checks: vec![CheckRecord {
                        kind: CheckKind::Assertion,
                        label: "status equals 200".into(),
                        passed: false,
                        actual: Some("502".into()),
                        error: None,
                    }],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let (suite, cases) = report_cases(&record);
        assert_eq!(suite, "Orders");
        assert_eq!(cases.len(), 2);
        assert_eq!(cases[0].name, "List [1]");
        assert_eq!(cases[0].failure, None);
        assert_eq!(cases[1].name, "Pay [2]");
        assert!(cases[1].failure.as_deref().is_some_and(|f| f.contains("was 502")));

        let xml = run::junit(&suite, &cases);
        assert!(xml.contains("tests=\"2\" failures=\"1\""));
        let html = run::html_report(&suite, &cases);
        assert!(html.contains("List [1]"));
        assert!(html.contains("status equals 200: was 502"));
    }

    #[test]
    fn compare_runs_classifies_regressions_fixes_and_notable_latency() {
        let step = |id: &str, outcome: StepStatus, ms: u64| RunStepRecord {
            pass: 0,
            api: ItemId::new(id),
            name: id.into(),
            folders: String::new(),
            method: HttpMethod::Get,
            path: format!("/{id}"),
            status: Some(200),
            duration_ms: ms,
            attempts: 1,
            outcome,
            ..Default::default()
        };
        let previous = RunRecord {
            id: "r1".into(),
            steps: vec![
                step("stable", StepStatus::Passed, 100),
                step("fixed", StepStatus::Failed, 90),
                step("regressed", StepStatus::Passed, 50),
                step("jitter", StepStatus::Passed, 20),       // +30ms (too small)
                step("slower", StepStatus::Passed, 100),      // 100 -> 260 (+160ms, 2.6x)
                step("small-ratio", StepStatus::Passed, 500), // 500 -> 620 (+120ms, 1.24x < 1.5x)
            ],
            ..Default::default()
        };
        let current = RunRecord {
            id: "r2".into(),
            steps: vec![
                step("stable", StepStatus::Passed, 110),
                step("fixed", StepStatus::Passed, 85),
                step("regressed", StepStatus::Failed, 60),
                step("jitter", StepStatus::Passed, 50),
                step("slower", StepStatus::Passed, 260),
                step("small-ratio", StepStatus::Passed, 620),
                step("new-fail", StepStatus::Failed, 40),
            ],
            ..Default::default()
        };
        let cmp = compare_runs(&previous, &current);
        let failed_ids: Vec<&str> = cmp.newly_failed.iter().map(|s| s.api.as_str()).collect();
        let passed_ids: Vec<&str> = cmp.newly_passed.iter().map(|s| s.api.as_str()).collect();
        let slow_ids: Vec<&str> = cmp.duration_changes.iter().map(|s| s.api.as_str()).collect();
        assert_eq!(failed_ids, vec!["regressed", "new-fail"]);
        assert_eq!(passed_ids, vec!["fixed"]);
        assert_eq!(slow_ids, vec!["slower"]);
        assert_eq!(cmp.duration_changes[0].previous_ms, 100);
        assert_eq!(cmp.duration_changes[0].current_ms, 260);
        assert_eq!(cmp.duration_changes[0].abs_diff_ms, 160);
    }

    #[test]
    fn skipped_steps_round_trip_and_export_as_junit_skipped_and_html_skipped() {
        let legacy: RunRecord =
            serde_json::from_str(r#"{"id":"old-1","targetName":"Legacy","steps":[{"name":"A","outcome":"passed"}]}"#)
                .expect("legacy record without skipped field");
        assert_eq!(legacy.skipped, 0);
        assert_eq!(legacy.steps[0].outcome, StepStatus::Passed);

        let record = RunRecord {
            id: "r-skip".into(),
            collection: CollectionId::new("c1"),
            target_name: "Smoke Plan".into(),
            passes: 1,
            steps: vec![
                RunStepRecord {
                    pass: 0,
                    api: ItemId::new("a1"),
                    name: "Login".into(),
                    folders: "auth".into(),
                    method: HttpMethod::Post,
                    path: "/login".into(),
                    outcome: StepStatus::Skipped,
                    error: Some("variable TOKEN already exists".into()),
                    ..Default::default()
                },
                RunStepRecord {
                    pass: 0,
                    api: ItemId::new("a2"),
                    name: "Me".into(),
                    folders: "auth".into(),
                    method: HttpMethod::Get,
                    path: "/me".into(),
                    status: Some(200),
                    duration_ms: 15,
                    attempts: 1,
                    outcome: StepStatus::Passed,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let (suite, cases) = report_cases(&record);
        let xml = run::junit(&suite, &cases);
        assert!(xml.contains("tests=\"2\" failures=\"0\" skipped=\"1\""));
        assert!(xml.contains("<skipped message=\"variable TOKEN already exists\"/>"));
        assert!(!xml.contains("<failure"));

        let html = run::html_report(&suite, &cases);
        assert!(html.contains("Passed: <strong>1</strong>"));
        assert!(html.contains("Failed: <strong>0</strong>"));
        assert!(html.contains("Skipped: <strong>1</strong>"));
        assert!(html.contains("badge skip"));

        let prev = RunRecord {
            id: "r-prev".into(),
            steps: vec![RunStepRecord {
                pass: 0,
                api: ItemId::new("a1"),
                name: "Login".into(),
                folders: "auth".into(),
                method: HttpMethod::Post,
                path: "/login".into(),
                status: Some(200),
                outcome: StepStatus::Passed,
                ..Default::default()
            }],
            ..Default::default()
        };
        let cmp = compare_runs(&prev, &record);
        assert_eq!(cmp.newly_skipped.len(), 1);
        assert_eq!(cmp.newly_skipped[0].previous_outcome, Some(StepStatus::Passed));
    }
}
