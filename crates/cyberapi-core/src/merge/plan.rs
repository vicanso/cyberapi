use super::items::normalize_tree;
use super::{ApiSnapshot, ConflictChoice, ConflictKind, FolderSnapshot, MergeConflict, OrderMap, merge_order_generic};
use crate::model::{ApiSetting, Environment, Folder, ProjectSettings, Variable};
use crate::sync::ProjectConfig;
use crate::{EnvironmentId, ItemId, VariableId};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MergePlan {
    pub(super) base_name: String,
    pub(super) base_description: String,
    pub(super) base_settings: ProjectSettings,
    pub(super) auto_folders: Vec<FolderSnapshot>,
    pub(super) auto_apis: Vec<ApiSnapshot>,
    pub(super) auto_environments: Vec<Environment>,
    pub(super) auto_variables: Vec<Variable>,
    pub(super) base_orders: OrderMap,
    pub(super) mine_orders: OrderMap,
    pub(super) theirs_orders: OrderMap,
    pub(super) base_env_order: Option<Vec<EnvironmentId>>,
    pub(super) mine_env_order: Vec<EnvironmentId>,
    pub(super) theirs_env_order: Vec<EnvironmentId>,
}

struct BuildAcc {
    name: String,
    description: String,
    settings: ProjectSettings,
    folders: Vec<(Folder, Option<ItemId>)>,
    apis: Vec<(ApiSetting, Option<ItemId>)>,
    environments: Vec<Environment>,
    variables: Vec<Variable>,
    env_remaps: Vec<(EnvironmentId, EnvironmentId)>,
}

impl MergePlan {
    pub(super) fn build(&self, conflicts: &[MergeConflict], choices: &[ConflictChoice]) -> ProjectConfig {
        let mut acc = BuildAcc {
            name: self.base_name.clone(),
            description: self.base_description.clone(),
            settings: self.base_settings.clone(),
            folders: self
                .auto_folders
                .iter()
                .map(|snap| (snap.folder.clone(), snap.parent.clone()))
                .collect(),
            apis: self
                .auto_apis
                .iter()
                .map(|snap| (snap.api.clone(), snap.parent.clone()))
                .collect(),
            environments: self.auto_environments.clone(),
            variables: self.auto_variables.clone(),
            env_remaps: Vec::new(),
        };
        for (conflict, choice) in conflicts.iter().zip(choices.iter().copied()) {
            apply_conflict(&mut acc, conflict, choice == ConflictChoice::Mine);
        }
        self.finalize(acc)
    }

    fn finalize(&self, mut acc: BuildAcc) -> ProjectConfig {
        for (from, to) in &acc.env_remaps {
            for var in &mut acc.variables {
                if var.environment.as_ref() == Some(from) {
                    var.environment = Some(to.clone());
                }
            }
        }
        let valid_envs: HashSet<EnvironmentId> = acc.environments.iter().map(|e| e.id.clone()).collect();
        for var in &mut acc.variables {
            if var.environment.as_ref().is_some_and(|e| !valid_envs.contains(e)) {
                var.environment = None;
            }
        }
        let env_order = merge_order_generic(
            self.base_env_order.as_deref(),
            &self.mine_env_order,
            &self.theirs_env_order,
            &valid_envs,
        );
        let mut env_by_id: HashMap<EnvironmentId, Environment> =
            acc.environments.into_iter().map(|e| (e.id.clone(), e)).collect();
        let ordered_envs: Vec<Environment> = env_order.into_iter().filter_map(|id| env_by_id.remove(&id)).collect();

        let valid_vars: HashSet<VariableId> = acc.variables.iter().map(|v| v.id.clone()).collect();
        acc.settings.secret_variables.retain(|id| valid_vars.contains(id));
        acc.settings.protected_environments.retain(|id| valid_envs.contains(id));
        acc.settings.environment_colors.retain(|id, _| valid_envs.contains(id));

        let (folders, apis, top_order) = normalize_tree(
            acc.folders,
            acc.apis,
            &self.base_orders,
            &self.mine_orders,
            &self.theirs_orders,
        );
        ProjectConfig {
            name: acc.name,
            description: acc.description,
            folders,
            apis,
            top_order,
            variables: acc.variables,
            settings: acc.settings,
            environments: ordered_envs,
        }
    }
}

fn apply_conflict(acc: &mut BuildAcc, conflict: &MergeConflict, pick_mine: bool) {
    match &conflict.kind {
        ConflictKind::ProjectName { mine, theirs, .. } => {
            acc.name = if pick_mine { mine.clone() } else { theirs.clone() };
        }
        ConflictKind::ProjectDescription { mine, theirs, .. } => {
            acc.description = if pick_mine { mine.clone() } else { theirs.clone() };
        }
        ConflictKind::ProjectSettings(c) => {
            acc.settings = if pick_mine {
                c.mine_resolved.clone()
            } else {
                c.theirs_resolved.clone()
            };
        }
        ConflictKind::Folder(c) => {
            if let Some(snap) = if pick_mine { c.mine.as_ref() } else { c.theirs.as_ref() } {
                let mut folder = snap.folder.clone();
                if let Some(n) = &c.auto_name {
                    folder.name = n.clone();
                }
                if let Some(s) = &c.auto_settings {
                    folder.settings = s.clone();
                }
                let parent = c.auto_parent.clone().unwrap_or_else(|| snap.parent.clone());
                acc.folders.push((folder, parent));
            }
        }
        ConflictKind::Api(c) => {
            if let Some(snap) = if pick_mine { c.mine.as_ref() } else { c.theirs.as_ref() } {
                let mut api = snap.api.clone();
                if let Some(n) = &c.auto_name {
                    api.name = n.clone();
                }
                if let Some(cat) = c.auto_category {
                    api.category = cat;
                }
                if let Some(r) = &c.auto_request {
                    api.request = r.clone();
                }
                let parent = c.auto_parent.clone().unwrap_or_else(|| snap.parent.clone());
                acc.apis.push((api, parent));
            }
        }
        ConflictKind::Environment(c) => {
            if let (Some(mc), Some(tc)) = (&c.mine_collide, &c.theirs_collide) {
                if pick_mine {
                    acc.environments.push(mc.clone());
                    acc.env_remaps.push((tc.id.clone(), mc.id.clone()));
                } else {
                    acc.environments.push(tc.clone());
                    acc.env_remaps.push((mc.id.clone(), tc.id.clone()));
                }
            } else if let Some(env) = if pick_mine { c.mine.as_ref() } else { c.theirs.as_ref() } {
                acc.environments.push(env.clone());
            }
        }
        ConflictKind::Variable(c) => {
            if let Some(var) = if pick_mine { c.mine.as_ref() } else { c.theirs.as_ref() } {
                let mut var = var.clone();
                if let Some(cat) = c.auto_category {
                    var.category = cat;
                }
                if let Some(n) = &c.auto_name {
                    var.name = n.clone();
                }
                if let Some(v) = &c.auto_value {
                    var.value = v.clone();
                }
                if let Some(e) = c.auto_enabled {
                    var.enabled = e;
                }
                if let Some(env) = &c.auto_environment {
                    var.environment = env.clone();
                }
                acc.variables.push(var);
            }
        }
    }
}
