use super::{
    ConflictKind, EnvironmentConflict, ItemConflictReason, MergeConflict, VariableConflict, merge_id_set,
    merge_order_generic, merge_scalar,
};
use crate::environments::EnvironmentColor;
use crate::model::{Environment, FolderSettings, ProjectSettings, Variable, VariableCategory};
use crate::run_plan::RunPlan;
use crate::sync::ProjectConfig;
use crate::{EnvironmentId, VariableId};
use std::collections::{BTreeMap, HashMap, HashSet};

enum Step<T> {
    Auto(T),
    Conflict(MergeConflict),
    Drop,
}

impl<T> Step<T> {
    fn push_into(self, auto: &mut Vec<T>, conflicts: &mut Vec<MergeConflict>) {
        match self {
            Self::Auto(v) => auto.push(v),
            Self::Conflict(c) => conflicts.push(c),
            Self::Drop => {}
        }
    }
}

struct MergedSettingsFields {
    auth: Option<crate::auth::Auth>,
    source: Option<Option<crate::model::ImportSource>>,
    public_docs: Option<bool>,
    restrict_delete_to_managers: Option<bool>,
    require_review_for_editors: Option<bool>,
    pre_request_script: Option<String>,
    post_response_script: Option<String>,
    shared_script: Option<String>,
    host_mappings: Option<Vec<crate::host_map::HostMapping>>,
    secret_variables: Vec<crate::VariableId>,
    protected_environments: Vec<crate::EnvironmentId>,
    colors: MergedEnvColors,
    run_plans: MergedRunPlans,
    schemas: MergedSharedSchemas,
}

impl MergedSettingsFields {
    fn build(&self, mine: &ProjectSettings, theirs: &ProjectSettings, mine_side: bool) -> ProjectSettings {
        let pick = |m: &str, t: &str| if mine_side { m.to_string() } else { t.to_string() };
        ProjectSettings {
            auth: self.auth.clone().unwrap_or_else(|| {
                if mine_side {
                    mine.auth.clone()
                } else {
                    theirs.auth.clone()
                }
            }),
            secret_variables: self.secret_variables.clone(),
            source: self.source.clone().unwrap_or_else(|| {
                if mine_side {
                    mine.source.clone()
                } else {
                    theirs.source.clone()
                }
            }),
            protected_environments: self.protected_environments.clone(),
            environment_colors: if mine_side {
                self.colors.mine.clone()
            } else {
                self.colors.theirs.clone()
            },
            public_docs: self.public_docs.unwrap_or(if mine_side {
                mine.public_docs
            } else {
                theirs.public_docs
            }),
            restrict_delete_to_managers: self.restrict_delete_to_managers.unwrap_or(if mine_side {
                mine.restrict_delete_to_managers
            } else {
                theirs.restrict_delete_to_managers
            }),
            require_review_for_editors: self.require_review_for_editors.unwrap_or(if mine_side {
                mine.require_review_for_editors
            } else {
                theirs.require_review_for_editors
            }),
            pre_request_script: self
                .pre_request_script
                .clone()
                .unwrap_or_else(|| pick(&mine.pre_request_script, &theirs.pre_request_script)),
            post_response_script: self
                .post_response_script
                .clone()
                .unwrap_or_else(|| pick(&mine.post_response_script, &theirs.post_response_script)),
            shared_script: self
                .shared_script
                .clone()
                .unwrap_or_else(|| pick(&mine.shared_script, &theirs.shared_script)),
            host_mappings: self.host_mappings.clone().unwrap_or_else(|| {
                if mine_side {
                    mine.host_mappings.clone()
                } else {
                    theirs.host_mappings.clone()
                }
            }),
            run_plans: if mine_side {
                self.run_plans.mine.clone()
            } else {
                self.run_plans.theirs.clone()
            },
            schemas: if mine_side {
                self.schemas.mine.clone()
            } else {
                self.schemas.theirs.clone()
            },
        }
    }
}

pub(super) fn merge_project_settings(
    base: Option<&ProjectSettings>,
    mine: &ProjectSettings,
    theirs: &ProjectSettings,
) -> (ProjectSettings, Option<(ProjectSettings, ProjectSettings)>) {
    let mut conflicted = false;
    let colors = merge_env_colors(
        base.map(|b| &b.environment_colors),
        &mine.environment_colors,
        &theirs.environment_colors,
    );
    conflicted |= colors.conflicted;
    let run_plans = merge_run_plans(base.map(|b| b.run_plans.as_slice()), &mine.run_plans, &theirs.run_plans);
    conflicted |= run_plans.conflicted;
    let schemas = merge_shared_schemas(base.map(|b| &b.schemas), &mine.schemas, &theirs.schemas);
    conflicted |= schemas.conflicted;
    let fields = MergedSettingsFields {
        auth: pick_opt(
            merge_scalar(base.map(|b| &b.auth), &mine.auth, &theirs.auth),
            &mut conflicted,
        ),
        source: pick_opt(
            merge_scalar(base.map(|b| &b.source), &mine.source, &theirs.source),
            &mut conflicted,
        ),
        public_docs: pick_opt(
            merge_scalar(base.map(|b| &b.public_docs), &mine.public_docs, &theirs.public_docs),
            &mut conflicted,
        ),
        restrict_delete_to_managers: pick_opt(
            merge_scalar(
                base.map(|b| &b.restrict_delete_to_managers),
                &mine.restrict_delete_to_managers,
                &theirs.restrict_delete_to_managers,
            ),
            &mut conflicted,
        ),
        require_review_for_editors: pick_opt(
            merge_scalar(
                base.map(|b| &b.require_review_for_editors),
                &mine.require_review_for_editors,
                &theirs.require_review_for_editors,
            ),
            &mut conflicted,
        ),
        pre_request_script: pick_opt(
            merge_scalar(
                base.map(|b| &b.pre_request_script),
                &mine.pre_request_script,
                &theirs.pre_request_script,
            ),
            &mut conflicted,
        ),
        post_response_script: pick_opt(
            merge_scalar(
                base.map(|b| &b.post_response_script),
                &mine.post_response_script,
                &theirs.post_response_script,
            ),
            &mut conflicted,
        ),
        shared_script: pick_opt(
            merge_scalar(
                base.map(|b| &b.shared_script),
                &mine.shared_script,
                &theirs.shared_script,
            ),
            &mut conflicted,
        ),
        host_mappings: pick_opt(
            merge_scalar(
                base.map(|b| &b.host_mappings),
                &mine.host_mappings,
                &theirs.host_mappings,
            ),
            &mut conflicted,
        ),
        secret_variables: merge_id_set(
            base.map(|b| b.secret_variables.as_slice()),
            &mine.secret_variables,
            &theirs.secret_variables,
        ),
        protected_environments: merge_id_set(
            base.map(|b| b.protected_environments.as_slice()),
            &mine.protected_environments,
            &theirs.protected_environments,
        ),
        colors,
        run_plans,
        schemas,
    };
    let merged_colors = fields.colors.merged.clone();
    let merged_plans = fields.run_plans.merged.clone();
    let merged_schemas = fields.schemas.merged.clone();
    let default_merged = ProjectSettings {
        environment_colors: merged_colors,
        run_plans: merged_plans,
        schemas: merged_schemas,
        ..fields.build(mine, theirs, false)
    };
    (
        default_merged,
        conflicted.then(|| (fields.build(mine, theirs, true), fields.build(mine, theirs, false))),
    )
}

fn pick_opt<T>(value: Option<T>, conflicted: &mut bool) -> Option<T> {
    if value.is_none() {
        *conflicted = true;
    }
    value
}

struct MergedEnvColors {
    merged: BTreeMap<EnvironmentId, EnvironmentColor>,
    mine: BTreeMap<EnvironmentId, EnvironmentColor>,
    theirs: BTreeMap<EnvironmentId, EnvironmentColor>,
    conflicted: bool,
}

fn merge_env_colors(
    base: Option<&BTreeMap<EnvironmentId, EnvironmentColor>>,
    mine: &BTreeMap<EnvironmentId, EnvironmentColor>,
    theirs: &BTreeMap<EnvironmentId, EnvironmentColor>,
) -> MergedEnvColors {
    let mut merged = BTreeMap::new();
    let mut mine_map = BTreeMap::new();
    let mut theirs_map = BTreeMap::new();
    let mut conflicted = false;
    let mut sorted: Vec<&EnvironmentId> = mine
        .keys()
        .chain(theirs.keys())
        .chain(base.into_iter().flat_map(BTreeMap::keys))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    sorted.sort();
    for key in sorted {
        let b = base.and_then(|map| map.get(key).copied());
        let m = mine.get(key).copied();
        let t = theirs.get(key).copied();
        match merge_scalar(base.map(|_| &b), &m, &t) {
            Some(Some(color)) => {
                merged.insert(key.clone(), color);
                mine_map.insert(key.clone(), color);
                theirs_map.insert(key.clone(), color);
            }
            Some(None) => {}
            None => {
                conflicted = true;
                if let Some(color) = m {
                    mine_map.insert(key.clone(), color);
                }
                if let Some(color) = t {
                    theirs_map.insert(key.clone(), color);
                    merged.insert(key.clone(), color);
                }
            }
        }
    }
    MergedEnvColors {
        merged,
        mine: mine_map,
        theirs: theirs_map,
        conflicted,
    }
}

struct MergedSharedSchemas {
    merged: BTreeMap<String, crate::schemas::SharedSchema>,
    mine: BTreeMap<String, crate::schemas::SharedSchema>,
    theirs: BTreeMap<String, crate::schemas::SharedSchema>,
    conflicted: bool,
}

fn merge_shared_schemas(
    base: Option<&BTreeMap<String, crate::schemas::SharedSchema>>,
    mine: &BTreeMap<String, crate::schemas::SharedSchema>,
    theirs: &BTreeMap<String, crate::schemas::SharedSchema>,
) -> MergedSharedSchemas {
    let mut merged = BTreeMap::new();
    let mut mine_map = BTreeMap::new();
    let mut theirs_map = BTreeMap::new();
    let mut conflicted = false;
    let mut sorted: Vec<&String> = mine
        .keys()
        .chain(theirs.keys())
        .chain(base.into_iter().flat_map(BTreeMap::keys))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    sorted.sort();
    for key in sorted {
        let b = base.and_then(|map| map.get(key).cloned());
        let m = mine.get(key).cloned();
        let t = theirs.get(key).cloned();
        match merge_scalar(base.map(|_| &b), &m, &t) {
            Some(Some(schema)) => {
                merged.insert(key.clone(), schema.clone());
                mine_map.insert(key.clone(), schema.clone());
                theirs_map.insert(key.clone(), schema);
            }
            Some(None) => {}
            None => {
                conflicted = true;
                if let Some(schema) = m {
                    mine_map.insert(key.clone(), schema);
                }
                if let Some(schema) = t {
                    theirs_map.insert(key.clone(), schema.clone());
                    merged.insert(key.clone(), schema);
                }
            }
        }
    }
    MergedSharedSchemas {
        merged,
        mine: mine_map,
        theirs: theirs_map,
        conflicted,
    }
}

struct MergedRunPlans {
    merged: Vec<RunPlan>,
    mine: Vec<RunPlan>,
    theirs: Vec<RunPlan>,
    conflicted: bool,
}

fn merge_run_plans(base: Option<&[RunPlan]>, mine: &[RunPlan], theirs: &[RunPlan]) -> MergedRunPlans {
    let b_map: HashMap<&str, &RunPlan> = base.into_iter().flatten().map(|p| (p.id.as_str(), p)).collect();
    let m_map: HashMap<&str, &RunPlan> = mine.iter().map(|p| (p.id.as_str(), p)).collect();
    let t_map: HashMap<&str, &RunPlan> = theirs.iter().map(|p| (p.id.as_str(), p)).collect();

    let mut seen = HashSet::new();
    let mut merged_map: HashMap<String, RunPlan> = HashMap::new();
    let mut mine_map: HashMap<String, RunPlan> = HashMap::new();
    let mut theirs_map: HashMap<String, RunPlan> = HashMap::new();
    let mut conflicted = false;

    for plan in mine.iter().chain(theirs).chain(base.into_iter().flatten()) {
        if !seen.insert(plan.id.clone()) {
            continue;
        }
        let key = plan.id.as_str();
        let b = b_map.get(key).copied().cloned();
        let m = m_map.get(key).copied().cloned();
        let t = t_map.get(key).copied().cloned();
        match merge_scalar(base.map(|_| &b), &m, &t) {
            Some(Some(resolved)) => {
                merged_map.insert(plan.id.clone(), resolved.clone());
                mine_map.insert(plan.id.clone(), resolved.clone());
                theirs_map.insert(plan.id.clone(), resolved);
            }
            Some(None) => {}
            None => {
                conflicted = true;
                if let Some(mp) = m {
                    mine_map.insert(plan.id.clone(), mp);
                }
                if let Some(tp) = t {
                    theirs_map.insert(plan.id.clone(), tp.clone());
                    merged_map.insert(plan.id.clone(), tp);
                }
            }
        }
    }

    let order_ids = |plans: &[RunPlan]| -> Vec<String> { plans.iter().map(|p| p.id.clone()).collect() };
    let b_ids = base.map(order_ids);
    let m_ids = order_ids(mine);
    let t_ids = order_ids(theirs);

    let collect_ordered = |ids: Vec<String>, map: &mut HashMap<String, RunPlan>| -> Vec<RunPlan> {
        let mut out: Vec<RunPlan> = ids.into_iter().filter_map(|id| map.remove(&id)).collect();
        let mut rest: Vec<RunPlan> = map.drain().map(|(_, p)| p).collect();
        rest.sort_by(|a, b| a.id.cmp(&b.id));
        out.extend(rest);
        out
    };

    let merged_valid: HashSet<String> = merged_map.keys().cloned().collect();
    let merged_ids = merge_order_generic(b_ids.as_deref(), &m_ids, &t_ids, &merged_valid);
    let merged = collect_ordered(merged_ids, &mut merged_map);

    let mine_valid: HashSet<String> = mine_map.keys().cloned().collect();
    let mine_ids = merge_order_generic(b_ids.as_deref(), &m_ids, &t_ids, &mine_valid);
    let mine_out = collect_ordered(mine_ids, &mut mine_map);

    let theirs_valid: HashSet<String> = theirs_map.keys().cloned().collect();
    let theirs_ids = merge_order_generic(b_ids.as_deref(), &m_ids, &t_ids, &theirs_valid);
    let theirs_out = collect_ordered(theirs_ids, &mut theirs_map);

    MergedRunPlans {
        merged,
        mine: mine_out,
        theirs: theirs_out,
        conflicted,
    }
}

pub(super) fn merge_folder_settings(
    base: Option<&FolderSettings>,
    mine: &FolderSettings,
    theirs: &FolderSettings,
) -> Option<FolderSettings> {
    Some(FolderSettings {
        auth: merge_scalar(base.map(|b| &b.auth), &mine.auth, &theirs.auth)?,
        headers: merge_scalar(base.map(|b| &b.headers), &mine.headers, &theirs.headers)?,
        description: merge_scalar(base.map(|b| &b.description), &mine.description, &theirs.description)?,
        variables: merge_scalar(base.map(|b| &b.variables), &mine.variables, &theirs.variables)?,
        source: merge_scalar(base.map(|b| &b.source), &mine.source, &theirs.source)?,
        source_auto_sync_minutes: merge_scalar(
            base.map(|b| &b.source_auto_sync_minutes),
            &mine.source_auto_sync_minutes,
            &theirs.source_auto_sync_minutes,
        )?,
        pre_request_script: merge_scalar(
            base.map(|b| &b.pre_request_script),
            &mine.pre_request_script,
            &theirs.pre_request_script,
        )?,
        post_response_script: merge_scalar(
            base.map(|b| &b.post_response_script),
            &mine.post_response_script,
            &theirs.post_response_script,
        )?,
        shared_script: merge_scalar(
            base.map(|b| &b.shared_script),
            &mine.shared_script,
            &theirs.shared_script,
        )?,
    })
}

pub(super) fn merge_environments(
    base: Option<&ProjectConfig>,
    mine: &ProjectConfig,
    theirs: &ProjectConfig,
) -> (Vec<Environment>, Vec<MergeConflict>) {
    let b_map: HashMap<&EnvironmentId, &Environment> = base
        .into_iter()
        .flat_map(|b| b.environments.iter().map(|e| (&e.id, e)))
        .collect();
    let m_map: HashMap<&EnvironmentId, &Environment> = mine.environments.iter().map(|e| (&e.id, e)).collect();
    let t_map: HashMap<&EnvironmentId, &Environment> = theirs.environments.iter().map(|e| (&e.id, e)).collect();

    let mut seen = HashSet::new();
    let mut auto = Vec::new();
    let mut conflicts = Vec::new();
    for env in mine
        .environments
        .iter()
        .chain(&theirs.environments)
        .chain(base.into_iter().flat_map(|b| b.environments.iter()))
    {
        if !seen.insert(env.id.clone()) {
            continue;
        }
        let b = b_map.get(&env.id).copied();
        let m = m_map.get(&env.id).copied();
        let t = t_map.get(&env.id).copied();
        merge_one_env(base, mine, theirs, b, m, t).push_into(&mut auto, &mut conflicts);
    }
    resolve_env_name_collisions(&m_map, &t_map, &mut auto, &mut conflicts);
    (auto, conflicts)
}

fn merge_one_env(
    base: Option<&ProjectConfig>,
    mine: &ProjectConfig,
    theirs: &ProjectConfig,
    b: Option<&Environment>,
    m: Option<&Environment>,
    t: Option<&Environment>,
) -> Step<Environment> {
    match (m, t) {
        (Some(m_env), Some(t_env)) => match merge_scalar(b.map(|e| &e.name), &m_env.name, &t_env.name) {
            Some(name) => Step::Auto(Environment { name, ..t_env.clone() }),
            None => Step::Conflict(env_conflict(
                m_env.id.clone(),
                m_env.name.clone(),
                b,
                Some(m_env),
                Some(t_env),
                ItemConflictReason::Renamed,
            )),
        },
        (Some(m_env), None) => {
            let used = b.is_some_and(|be| be.name != m_env.name) || env_used_by_side_changes(&m_env.id, mine, base);
            if b.is_none() {
                Step::Auto(m_env.clone())
            } else if used {
                Step::Conflict(env_conflict(
                    m_env.id.clone(),
                    m_env.name.clone(),
                    b,
                    Some(m_env),
                    None,
                    ItemConflictReason::DeletedByTheirs,
                ))
            } else {
                Step::Drop
            }
        }
        (None, Some(t_env)) => {
            let used = b.is_some_and(|be| be.name != t_env.name) || env_used_by_side_changes(&t_env.id, theirs, base);
            if b.is_none() {
                Step::Auto(t_env.clone())
            } else if used {
                Step::Conflict(env_conflict(
                    t_env.id.clone(),
                    t_env.name.clone(),
                    b,
                    None,
                    Some(t_env),
                    ItemConflictReason::DeletedByMine,
                ))
            } else {
                Step::Drop
            }
        }
        (None, None) => Step::Drop,
    }
}

fn env_conflict(
    id: EnvironmentId,
    name: String,
    base: Option<&Environment>,
    mine: Option<&Environment>,
    theirs: Option<&Environment>,
    reason: ItemConflictReason,
) -> MergeConflict {
    MergeConflict::new(
        ConflictKind::Environment(Box::new(EnvironmentConflict {
            id,
            name,
            base: base.cloned(),
            mine: mine.cloned(),
            theirs: theirs.cloned(),
            mine_collide: None,
            theirs_collide: None,
            reasons: vec![reason],
        })),
        vec![reason],
    )
}

fn resolve_env_name_collisions(
    m_map: &HashMap<&EnvironmentId, &Environment>,
    t_map: &HashMap<&EnvironmentId, &Environment>,
    auto: &mut Vec<Environment>,
    conflicts: &mut Vec<MergeConflict>,
) {
    let mut by_norm: HashMap<String, Vec<usize>> = HashMap::new();
    for (idx, env) in auto.iter().enumerate() {
        by_norm
            .entry(env.name.trim().to_ascii_lowercase())
            .or_default()
            .push(idx);
    }
    let mut remove_indices = HashSet::new();
    for indices in by_norm.values().filter(|v| v.len() >= 2) {
        let first = &auto[indices[0]];
        for &other_idx in &indices[1..] {
            let second = &auto[other_idx];
            let (m_env, t_env) = if m_map.contains_key(&first.id) && t_map.contains_key(&second.id) {
                (first.clone(), second.clone())
            } else {
                (second.clone(), first.clone())
            };
            remove_indices.insert(indices[0]);
            remove_indices.insert(other_idx);
            conflicts.push(MergeConflict::new(
                ConflictKind::Environment(Box::new(EnvironmentConflict {
                    id: t_env.id.clone(),
                    name: t_env.name.clone(),
                    base: None,
                    mine: None,
                    theirs: None,
                    mine_collide: Some(m_env),
                    theirs_collide: Some(t_env),
                    reasons: vec![ItemConflictReason::DuplicateName],
                })),
                vec![ItemConflictReason::DuplicateName],
            ));
        }
    }
    let mut idx = 0usize;
    auto.retain(|_| {
        let keep = !remove_indices.contains(&idx);
        idx += 1;
        keep
    });
}

fn env_used_by_side_changes(env_id: &EnvironmentId, side: &ProjectConfig, base: Option<&ProjectConfig>) -> bool {
    side.variables.iter().any(|var| {
        var.environment.as_ref() == Some(env_id)
            && match base.and_then(|b| b.variables.iter().find(|bv| bv.id == var.id)) {
                None => true,
                Some(bv) => var_tuple(bv) != var_tuple(var),
            }
    })
}

fn var_tuple(var: &Variable) -> (VariableCategory, &str, &str, bool, Option<&EnvironmentId>) {
    (
        var.category,
        var.name.as_str(),
        var.value.as_str(),
        var.enabled,
        var.environment.as_ref(),
    )
}

fn env_display_name(env_id: Option<&EnvironmentId>, mine: &ProjectConfig, theirs: &ProjectConfig) -> Option<String> {
    let id = env_id?;
    theirs
        .environments
        .iter()
        .chain(&mine.environments)
        .find(|env| &env.id == id)
        .map(|env| env.name.clone())
}

pub(super) fn merge_variables(
    base: Option<&ProjectConfig>,
    mine: &ProjectConfig,
    theirs: &ProjectConfig,
) -> (Vec<Variable>, Vec<MergeConflict>) {
    let b_map: HashMap<&VariableId, &Variable> = base
        .into_iter()
        .flat_map(|b| b.variables.iter().map(|v| (&v.id, v)))
        .collect();
    let m_map: HashMap<&VariableId, &Variable> = mine.variables.iter().map(|v| (&v.id, v)).collect();
    let t_map: HashMap<&VariableId, &Variable> = theirs.variables.iter().map(|v| (&v.id, v)).collect();

    let mut seen = HashSet::new();
    let mut auto = Vec::new();
    let mut conflicts = Vec::new();
    for var in mine
        .variables
        .iter()
        .chain(&theirs.variables)
        .chain(base.into_iter().flat_map(|b| b.variables.iter()))
    {
        if !seen.insert(var.id.clone()) {
            continue;
        }
        let b = b_map.get(&var.id).copied();
        let step = match (m_map.get(&var.id).copied(), t_map.get(&var.id).copied()) {
            (Some(mv), Some(tv)) => merge_both_var(mine, theirs, b, mv, tv),
            (Some(mv), None) => push_deleted_var(mine, theirs, b, Some(mv), None),
            (None, Some(tv)) => push_deleted_var(mine, theirs, b, None, Some(tv)),
            (None, None) => Step::Drop,
        };
        step.push_into(&mut auto, &mut conflicts);
    }
    (auto, conflicts)
}

fn merge_both_var(
    mine: &ProjectConfig,
    theirs: &ProjectConfig,
    b: Option<&Variable>,
    mv: &Variable,
    tv: &Variable,
) -> Step<Variable> {
    let category = merge_scalar(b.map(|v| &v.category), &mv.category, &tv.category);
    let name = merge_scalar(b.map(|v| &v.name), &mv.name, &tv.name);
    let value = merge_scalar(b.map(|v| &v.value), &mv.value, &tv.value);
    let enabled = merge_scalar(b.map(|v| &v.enabled), &mv.enabled, &tv.enabled);
    let environment = merge_scalar(b.map(|v| &v.environment), &mv.environment, &tv.environment);
    if let (Some(category), Some(name), Some(value), Some(enabled), Some(environment)) =
        (category, name.clone(), value.clone(), enabled, environment.clone())
    {
        return Step::Auto(Variable {
            category,
            name,
            value,
            enabled,
            environment,
            ..tv.clone()
        });
    }
    let mut reasons = Vec::new();
    if name.is_none() {
        reasons.push(ItemConflictReason::Renamed);
    }
    if environment.is_none() || category.is_none() {
        reasons.push(ItemConflictReason::Moved);
    }
    if value.is_none() || enabled.is_none() {
        reasons.push(ItemConflictReason::Edited);
    }
    let env_name = env_display_name(
        environment
            .as_ref()
            .and_then(|e| e.as_ref())
            .or(mv.environment.as_ref())
            .or(tv.environment.as_ref()),
        mine,
        theirs,
    );
    Step::Conflict(MergeConflict::new(
        ConflictKind::Variable(Box::new(VariableConflict {
            id: mv.id.clone(),
            name: mv.name.clone(),
            category: mv.category,
            environment_name: env_name,
            base: b.cloned(),
            mine: Some(mv.clone()),
            theirs: Some(tv.clone()),
            auto_category: category,
            auto_name: name,
            auto_value: value,
            auto_enabled: enabled,
            auto_environment: environment,
            reasons: reasons.clone(),
        })),
        reasons,
    ))
}

fn push_deleted_var(
    mine: &ProjectConfig,
    theirs: &ProjectConfig,
    b: Option<&Variable>,
    mv: Option<&Variable>,
    tv: Option<&Variable>,
) -> Step<Variable> {
    let (present, reason) = match (mv, tv) {
        (Some(v), None) => (v, ItemConflictReason::DeletedByTheirs),
        (None, Some(v)) => (v, ItemConflictReason::DeletedByMine),
        _ => return Step::Drop,
    };
    let Some(bv) = b else {
        return Step::Auto(present.clone());
    };
    if var_tuple(bv) == var_tuple(present) {
        return Step::Drop;
    }
    let env_name = env_display_name(present.environment.as_ref(), mine, theirs);
    let reasons = vec![reason];
    Step::Conflict(MergeConflict::new(
        ConflictKind::Variable(Box::new(VariableConflict {
            id: present.id.clone(),
            name: present.name.clone(),
            category: present.category,
            environment_name: env_name,
            base: Some(bv.clone()),
            mine: mv.cloned(),
            theirs: tv.cloned(),
            auto_category: None,
            auto_name: None,
            auto_value: None,
            auto_enabled: None,
            auto_environment: None,
            reasons: reasons.clone(),
        })),
        reasons,
    ))
}
