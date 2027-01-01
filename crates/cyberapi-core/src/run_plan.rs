//! Declarative runner orchestration (`RunPlan`): custom step ordering
//! (including repeated APIs) and declarative skip conditions evaluated without
//! scripting control flow (ADR-0002). Pure domain logic, wasm32-compatible.

use crate::ItemId;
use crate::inherit::Inherited;
use crate::model::{KvParam, Variable, VariableCategory};
use crate::run::{self, RunOptions};
use serde::{Deserialize, Serialize};

/// Declarative pre-step condition determining whether a [`RunPlanStep`] runs
/// or is skipped in the current pass.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum StepCondition {
    /// Always execute this step.
    #[default]
    Always,
    /// Execute only when no earlier non-skipped step failed in this pass.
    PreviousPassed,
    /// Execute only when `name` resolves to a non-empty effective value.
    VarExists {
        #[serde(default)]
        name: String,
    },
    /// Execute only when `name` is unset or resolves to an empty value.
    VarMissing {
        #[serde(default)]
        name: String,
    },
    /// Execute only when `name` resolves to `value` (unset compares as `""`).
    VarEquals {
        #[serde(default)]
        name: String,
        #[serde(default)]
        value: String,
    },
    /// Execute only when `name` does not resolve to `value` (unset compares as `""`).
    VarNotEquals {
        #[serde(default)]
        name: String,
        #[serde(default)]
        value: String,
    },
}

/// Outcome of evaluating a [`StepCondition`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConditionOutcome {
    Run,
    Skip(String),
}

/// Discriminant for [`StepCondition`] used by pickers and UI editors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepConditionKind {
    Always,
    PreviousPassed,
    VarExists,
    VarMissing,
    VarEquals,
    VarNotEquals,
}

impl StepConditionKind {
    pub const ALL: [Self; 6] = [
        Self::Always,
        Self::PreviousPassed,
        Self::VarExists,
        Self::VarMissing,
        Self::VarEquals,
        Self::VarNotEquals,
    ];

    pub fn from_condition(condition: &StepCondition) -> Self {
        match condition {
            StepCondition::Always => Self::Always,
            StepCondition::PreviousPassed => Self::PreviousPassed,
            StepCondition::VarExists { .. } => Self::VarExists,
            StepCondition::VarMissing { .. } => Self::VarMissing,
            StepCondition::VarEquals { .. } => Self::VarEquals,
            StepCondition::VarNotEquals { .. } => Self::VarNotEquals,
        }
    }

    pub fn needs_var(self) -> bool {
        !matches!(self, Self::Always | Self::PreviousPassed)
    }

    pub fn needs_value(self) -> bool {
        matches!(self, Self::VarEquals | Self::VarNotEquals)
    }

    pub const fn locale_key(self) -> &'static str {
        match self {
            Self::Always => "run.cond_always",
            Self::PreviousPassed => "run.cond_previous_passed",
            Self::VarExists => "run.cond_var_exists",
            Self::VarMissing => "run.cond_var_missing",
            Self::VarEquals => "run.cond_var_equals",
            Self::VarNotEquals => "run.cond_var_not_equals",
        }
    }

    pub fn build(self, name: String, value: String) -> StepCondition {
        match self {
            Self::Always => StepCondition::Always,
            Self::PreviousPassed => StepCondition::PreviousPassed,
            Self::VarExists => StepCondition::VarExists { name },
            Self::VarMissing => StepCondition::VarMissing { name },
            Self::VarEquals => StepCondition::VarEquals { name, value },
            Self::VarNotEquals => StepCondition::VarNotEquals { name, value },
        }
    }
}

impl StepCondition {
    pub fn is_always(&self) -> bool {
        matches!(self, Self::Always)
    }

    pub fn variable_name(&self) -> Option<&str> {
        match self {
            Self::VarExists { name }
            | Self::VarMissing { name }
            | Self::VarEquals { name, .. }
            | Self::VarNotEquals { name, .. } => Some(name.as_str()),
            Self::Always | Self::PreviousPassed => None,
        }
    }

    /// Evaluates this condition against pass outcome state and effective variables.
    ///
    /// Never includes actual variable values in skip messages so secret values
    /// are never exposed.
    pub fn evaluate(
        &self,
        previous_passed: bool,
        row: &[(String, String)],
        runtime: &[(String, String)],
        inherited: &Inherited,
        own_vars: &[KvParam],
        base_vars: &[Variable],
    ) -> ConditionOutcome {
        match self {
            Self::Always => ConditionOutcome::Run,
            Self::PreviousPassed => {
                if previous_passed {
                    ConditionOutcome::Run
                } else {
                    ConditionOutcome::Skip("previous step failed".into())
                }
            }
            Self::VarExists { name } => {
                let key = name.trim();
                let val = resolve_var(key, row, runtime, inherited, own_vars, base_vars);
                if val.as_deref().is_some_and(|v| !v.is_empty()) {
                    ConditionOutcome::Run
                } else {
                    ConditionOutcome::Skip(format!("variable {key} is missing or empty"))
                }
            }
            Self::VarMissing { name } => {
                let key = name.trim();
                let val = resolve_var(key, row, runtime, inherited, own_vars, base_vars);
                if val.as_deref().is_none_or(str::is_empty) {
                    ConditionOutcome::Run
                } else {
                    ConditionOutcome::Skip(format!("variable {key} already exists"))
                }
            }
            Self::VarEquals { name, value } => {
                let key = name.trim();
                let val = resolve_var(key, row, runtime, inherited, own_vars, base_vars);
                if val.as_deref().unwrap_or("") == value {
                    ConditionOutcome::Run
                } else {
                    ConditionOutcome::Skip(format!("variable {key} != {value}"))
                }
            }
            Self::VarNotEquals { name, value } => {
                let key = name.trim();
                let val = resolve_var(key, row, runtime, inherited, own_vars, base_vars);
                if val.as_deref().unwrap_or("") != value {
                    ConditionOutcome::Run
                } else {
                    ConditionOutcome::Skip(format!("variable {key} == {value}"))
                }
            }
        }
    }
}

fn default_true() -> bool {
    true
}

/// One step inside a saved [`RunPlan`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RunPlanStep {
    #[serde(default)]
    pub id: String,
    pub api: ItemId,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "StepCondition::is_always")]
    pub condition: StepCondition,
}

impl Default for RunPlanStep {
    fn default() -> Self {
        Self {
            id: String::new(),
            api: ItemId::default(),
            enabled: true,
            condition: StepCondition::Always,
        }
    }
}

/// Saved runner scenario with explicit step ordering, skip conditions, and
/// execution options (`delay_ms`, `retries`, `bail`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RunPlan {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub steps: Vec<RunPlanStep>,
    #[serde(default)]
    pub delay_ms: u32,
    #[serde(default)]
    pub retries: u32,
    #[serde(default)]
    pub bail: bool,
}

impl RunPlan {
    pub fn options(&self) -> RunOptions {
        RunOptions {
            delay_ms: self.delay_ms,
            retries: self.retries,
            bail: self.bail,
        }
        .bounded()
    }
}

/// Resolves a run plan by exact ID first, then by trimmed case-insensitive name.
pub fn find_plan<'a>(plans: &'a [RunPlan], name_or_id: &str) -> Option<&'a RunPlan> {
    let needle = name_or_id.trim();
    if needle.is_empty() {
        return None;
    }
    plans
        .iter()
        .find(|plan| plan.id == needle)
        .or_else(|| plans.iter().find(|plan| plan.name.trim().eq_ignore_ascii_case(needle)))
}

/// Resolves the effective value of `name` using the runner's variable
/// precedence: pass data `row` > session `runtime` > API `own_vars` >
/// `inherited` folder variables > enabled project `base_vars` (`Custom` before
/// `Environment`, already narrowed to the selected named environment).
pub fn resolve_var(
    name: &str,
    row: &[(String, String)],
    runtime: &[(String, String)],
    inherited: &Inherited,
    own_vars: &[KvParam],
    base_vars: &[Variable],
) -> Option<String> {
    let key = name.trim();
    if key.is_empty() {
        return None;
    }
    let mut given = runtime.to_vec();
    for (k, v) in row {
        run::set(&mut given, k, v.clone());
    }
    let layered = inherited.values_over(base_vars, own_vars, &given);
    if let Some((_, val)) = layered.iter().rfind(|(k, _)| k.trim() == key) {
        return Some(val.clone());
    }
    base_vars
        .iter()
        .find(|v| v.enabled && v.category == VariableCategory::Custom && v.name.trim() == key)
        .or_else(|| {
            base_vars
                .iter()
                .find(|v| v.enabled && v.category == VariableCategory::Environment && v.name.trim() == key)
        })
        .map(|v| v.value.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CollectionId, EnvironmentId, Timestamp, VariableId, environments};
    use pretty_assertions::assert_eq;

    fn var(cat: VariableCategory, name: &str, value: &str, enabled: bool, env: Option<&str>) -> Variable {
        Variable {
            id: VariableId::new(format!("{name}-{value}")),
            collection: CollectionId::new("c"),
            category: cat,
            name: name.into(),
            value: value.into(),
            enabled,
            environment: env.map(EnvironmentId::new),
            created_at: Timestamp::default(),
            updated_at: Timestamp::default(),
        }
    }

    fn kv(key: &str, value: &str, enabled: bool) -> KvParam {
        KvParam {
            key: key.into(),
            value: value.into(),
            enabled,
            ..Default::default()
        }
    }

    #[test]
    fn step_condition_and_run_plan_serde_round_trip_with_defaults() {
        let plan = RunPlan {
            id: "01PLAN00000000000000000001".into(),
            name: "Auth Smoke".into(),
            description: String::new(),
            steps: vec![
                RunPlanStep {
                    id: "01STEP00000000000000000001".into(),
                    api: ItemId::new("api-login"),
                    enabled: true,
                    condition: StepCondition::VarMissing { name: "TOKEN".into() },
                },
                RunPlanStep {
                    id: "01STEP00000000000000000002".into(),
                    api: ItemId::new("api-me"),
                    enabled: true,
                    condition: StepCondition::Always,
                },
                RunPlanStep {
                    id: "01STEP00000000000000000003".into(),
                    api: ItemId::new("api-me"),
                    enabled: false,
                    condition: StepCondition::PreviousPassed,
                },
            ],
            delay_ms: 150,
            retries: 2,
            bail: true,
        };
        let json = serde_json::to_string(&plan).expect("serialize");
        assert!(!json.contains("description"));
        assert!(json.contains("\"kind\":\"varMissing\""));
        assert!(json.contains("\"kind\":\"previousPassed\""));
        assert!(!json.contains("\"kind\":\"always\""));

        let back: RunPlan = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, plan);

        let minimal: RunPlan = serde_json::from_str(r#"{"name":"Min","steps":[{"api":"a1"}]}"#).expect("minimal");
        assert!(minimal.steps[0].enabled);
        assert_eq!(minimal.steps[0].condition, StepCondition::Always);
    }

    #[test]
    fn variable_precedence_and_all_conditions_evaluate_correctly() {
        let env_prod = EnvironmentId::new("prod");
        let raw_vars = vec![
            var(VariableCategory::Environment, "HOST", "https://shared", true, None),
            var(
                VariableCategory::Environment,
                "HOST",
                "https://prod",
                true,
                Some("prod"),
            ),
            var(VariableCategory::Custom, "ROLE", "shared-role", true, None),
            var(VariableCategory::Environment, "ROLE", "env-role", true, Some("prod")),
            var(VariableCategory::Custom, "DISABLED", "secret", false, None),
            var(VariableCategory::Custom, "EMPTY", "", true, None),
        ];
        let base = environments::effective(&raw_vars, Some(&env_prod));
        let inherited = Inherited {
            variables: vec![kv("ROLE", "folder-role", true), kv("HOST", "{{HOST}}", true)],
            ..Default::default()
        };
        let own = vec![kv("OWN", "api-own", true)];
        let runtime = vec![("TOKEN".into(), "rt-token".into()), ("ROLE".into(), "rt-role".into())];
        let row = vec![("ROLE".into(), "row-role".into()), ("EMPTY_ROW".into(), "".into())];

        assert_eq!(
            resolve_var("ROLE", &row, &runtime, &inherited, &own, &base).as_deref(),
            Some("row-role")
        );
        assert_eq!(
            resolve_var("TOKEN", &row, &runtime, &inherited, &own, &base).as_deref(),
            Some("rt-token")
        );
        assert_eq!(
            resolve_var("OWN", &row, &runtime, &inherited, &own, &base).as_deref(),
            Some("api-own")
        );
        assert_eq!(
            resolve_var("HOST", &row, &runtime, &inherited, &own, &base).as_deref(),
            Some("https://prod"),
            "self-reference in folder falls through to selected named environment"
        );
        assert_eq!(resolve_var("DISABLED", &row, &runtime, &inherited, &own, &base), None);

        assert_eq!(
            StepCondition::Always.evaluate(false, &row, &runtime, &inherited, &own, &base),
            ConditionOutcome::Run
        );
        assert_eq!(
            StepCondition::PreviousPassed.evaluate(true, &row, &runtime, &inherited, &own, &base),
            ConditionOutcome::Run
        );
        assert!(matches!(
            StepCondition::PreviousPassed.evaluate(false, &row, &runtime, &inherited, &own, &base),
            ConditionOutcome::Skip(_)
        ));
        assert_eq!(
            StepCondition::VarExists { name: "TOKEN".into() }.evaluate(true, &row, &runtime, &inherited, &own, &base),
            ConditionOutcome::Run
        );
        assert!(matches!(
            StepCondition::VarExists { name: "EMPTY".into() }.evaluate(true, &row, &runtime, &inherited, &own, &base),
            ConditionOutcome::Skip(_)
        ));
        assert!(matches!(
            StepCondition::VarExists {
                name: "EMPTY_ROW".into()
            }
            .evaluate(true, &row, &runtime, &inherited, &own, &base),
            ConditionOutcome::Skip(_)
        ));
        assert_eq!(
            StepCondition::VarMissing { name: "MISSING".into() }
                .evaluate(true, &row, &runtime, &inherited, &own, &base),
            ConditionOutcome::Run
        );
        let skip_msg =
            StepCondition::VarMissing { name: "TOKEN".into() }.evaluate(true, &row, &runtime, &inherited, &own, &base);
        assert!(matches!(skip_msg, ConditionOutcome::Skip(ref msg) if !msg.contains("rt-token")));
        assert_eq!(
            StepCondition::VarEquals {
                name: "ROLE".into(),
                value: "row-role".into()
            }
            .evaluate(true, &row, &runtime, &inherited, &own, &base),
            ConditionOutcome::Run
        );
        assert_eq!(
            StepCondition::VarEquals {
                name: "MISSING".into(),
                value: String::new()
            }
            .evaluate(true, &row, &runtime, &inherited, &own, &base),
            ConditionOutcome::Run
        );
        assert_eq!(
            StepCondition::VarNotEquals {
                name: "ROLE".into(),
                value: "other".into()
            }
            .evaluate(true, &row, &runtime, &inherited, &own, &base),
            ConditionOutcome::Run
        );
        assert!(matches!(
            StepCondition::VarNotEquals {
                name: "ROLE".into(),
                value: "row-role".into()
            }
            .evaluate(true, &row, &runtime, &inherited, &own, &base),
            ConditionOutcome::Skip(_)
        ));
    }

    #[test]
    fn find_plan_prefers_exact_id_then_case_insensitive_name() {
        let p1 = RunPlan {
            id: "01PLAN001".into(),
            name: "Smoke".into(),
            ..Default::default()
        };
        let p2 = RunPlan {
            id: "Smoke".into(),
            name: "Other".into(),
            ..Default::default()
        };
        let plans = vec![p1, p2];
        assert_eq!(find_plan(&plans, "01PLAN001").map(|p| p.name.as_str()), Some("Smoke"));
        assert_eq!(find_plan(&plans, "Smoke").map(|p| p.name.as_str()), Some("Other"));
        assert_eq!(find_plan(&plans, "  smoke  ").map(|p| p.id.as_str()), Some("01PLAN001"));
        assert!(find_plan(&plans, "missing").is_none());
    }
}
