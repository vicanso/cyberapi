//! Pure 3-way merge of server project configurations (`ProjectConfig`) by ULID/ID.
//!
//! Disjoint edits across metadata, folders, APIs, variables, environments, and
//! sibling orders auto-merge deterministically without cycles or dangling IDs.
//! Conflicting edits emit typed [`MergeConflict`] items that preserve all
//! non-conflicting changes when resolved.

mod items;
mod plan;
mod vars;

use crate::diff::{self, Compared};
use crate::format;
use crate::model::{
    ApiCategory, ApiSetting, Environment, Folder, FolderSettings, HttpRequest, ProjectSettings, Variable,
    VariableCategory,
};
use crate::sync::ProjectConfig;
use crate::versions::{self, ChangeSummary, request_text};
use crate::{EnvironmentId, ItemId, VariableId};
use items::{collect_orders, merge_items};
use plan::MergePlan;
use serde::Serialize;
use snafu::Snafu;
use std::collections::{HashMap, HashSet};
use vars::{merge_environments, merge_project_settings, merge_variables};

pub(crate) type OrderMap = HashMap<Option<ItemId>, Vec<ItemId>>;

/// Which side the reader chooses for a single conflict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictChoice {
    Mine,
    Theirs,
}

/// Why an entity or field conflicted between local and server edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemConflictReason {
    Edited,
    Renamed,
    Moved,
    Cycle,
    DeletedByTheirs,
    DeletedByMine,
    DuplicateName,
}

/// Folder state paired with its resolved parent folder (`None` = top level).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderSnapshot {
    pub folder: Folder,
    pub parent: Option<ItemId>,
}

/// API state paired with its resolved parent folder (`None` = top level).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiSnapshot {
    pub api: ApiSetting,
    pub parent: Option<ItemId>,
}

/// Conflicting project settings details.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectSettingsConflict {
    pub base: Option<ProjectSettings>,
    pub mine: ProjectSettings,
    pub theirs: ProjectSettings,
    pub mine_resolved: ProjectSettings,
    pub theirs_resolved: ProjectSettings,
}

/// Conflicting folder details.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderConflict {
    pub id: ItemId,
    pub name: String,
    pub base: Option<FolderSnapshot>,
    pub mine: Option<FolderSnapshot>,
    pub theirs: Option<FolderSnapshot>,
    pub auto_name: Option<String>,
    pub auto_settings: Option<FolderSettings>,
    pub auto_parent: Option<Option<ItemId>>,
    pub reasons: Vec<ItemConflictReason>,
}

/// Conflicting API details.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiConflict {
    pub id: ItemId,
    pub name: String,
    pub base: Option<ApiSnapshot>,
    pub mine: Option<ApiSnapshot>,
    pub theirs: Option<ApiSnapshot>,
    pub auto_name: Option<String>,
    pub auto_category: Option<ApiCategory>,
    pub auto_request: Option<HttpRequest>,
    pub auto_parent: Option<Option<ItemId>>,
    pub reasons: Vec<ItemConflictReason>,
}

/// Conflicting environment details.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvironmentConflict {
    pub id: EnvironmentId,
    pub name: String,
    pub base: Option<Environment>,
    pub mine: Option<Environment>,
    pub theirs: Option<Environment>,
    pub mine_collide: Option<Environment>,
    pub theirs_collide: Option<Environment>,
    pub reasons: Vec<ItemConflictReason>,
}

/// Conflicting variable details.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VariableConflict {
    pub id: VariableId,
    pub name: String,
    pub category: VariableCategory,
    pub environment_name: Option<String>,
    pub base: Option<Variable>,
    pub mine: Option<Variable>,
    pub theirs: Option<Variable>,
    pub auto_category: Option<VariableCategory>,
    pub auto_name: Option<String>,
    pub auto_value: Option<String>,
    pub auto_enabled: Option<bool>,
    pub auto_environment: Option<Option<EnvironmentId>>,
    pub reasons: Vec<ItemConflictReason>,
}

/// A single conflict produced by [`merge_configs`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConflictKind {
    ProjectName {
        base: Option<String>,
        mine: String,
        theirs: String,
    },
    ProjectDescription {
        base: Option<String>,
        mine: String,
        theirs: String,
    },
    ProjectSettings(Box<ProjectSettingsConflict>),
    Folder(Box<FolderConflict>),
    Api(Box<ApiConflict>),
    Environment(Box<EnvironmentConflict>),
    Variable(Box<VariableConflict>),
}

/// A typed conflict item ready for UI presentation and resolution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeConflict {
    pub kind: ConflictKind,
    reasons: Vec<ItemConflictReason>,
}

impl MergeConflict {
    pub(crate) fn new(kind: ConflictKind, reasons: Vec<ItemConflictReason>) -> Self {
        Self { kind, reasons }
    }

    pub fn reasons(&self) -> &[ItemConflictReason] {
        &self.reasons
    }

    pub fn display_name(&self) -> &str {
        match &self.kind {
            ConflictKind::ProjectName { mine, .. } => mine,
            ConflictKind::ProjectDescription { .. } | ConflictKind::ProjectSettings(_) => "",
            ConflictKind::Folder(c) => &c.name,
            ConflictKind::Api(c) => &c.name,
            ConflictKind::Environment(c) => &c.name,
            ConflictKind::Variable(c) => &c.name,
        }
    }

    /// Formats `(mine_text, theirs_text)` for diff rendering.
    pub fn diff_texts(&self, mine_folders: &[Folder], theirs_folders: &[Folder]) -> (String, String) {
        match &self.kind {
            ConflictKind::ProjectName { mine, theirs, .. } | ConflictKind::ProjectDescription { mine, theirs, .. } => {
                (mine.clone(), theirs.clone())
            }
            ConflictKind::ProjectSettings(c) => (json_pretty(&c.mine_resolved), json_pretty(&c.theirs_resolved)),
            ConflictKind::Folder(c) => (
                c.mine
                    .as_ref()
                    .map(|s| format_folder(s, mine_folders))
                    .unwrap_or_default(),
                c.theirs
                    .as_ref()
                    .map(|s| format_folder(s, theirs_folders))
                    .unwrap_or_default(),
            ),
            ConflictKind::Api(c) => (
                c.mine.as_ref().map(|s| format_api(s, mine_folders)).unwrap_or_default(),
                c.theirs
                    .as_ref()
                    .map(|s| format_api(s, theirs_folders))
                    .unwrap_or_default(),
            ),
            ConflictKind::Environment(c) => (
                c.mine_collide
                    .as_ref()
                    .or(c.mine.as_ref())
                    .map(|env| format!("name: {}", env.name))
                    .unwrap_or_default(),
                c.theirs_collide
                    .as_ref()
                    .or(c.theirs.as_ref())
                    .map(|env| format!("name: {}", env.name))
                    .unwrap_or_default(),
            ),
            ConflictKind::Variable(c) => (
                c.mine.as_ref().map(format_variable).unwrap_or_default(),
                c.theirs.as_ref().map(format_variable).unwrap_or_default(),
            ),
        }
    }

    /// Computes line-by-line diff (`theirs` -> `mine`) via [`diff::compare`].
    pub fn compare_lines(&self, mine_folders: &[Folder], theirs_folders: &[Folder]) -> Compared {
        let (mine, theirs) = self.diff_texts(mine_folders, theirs_folders);
        diff::compare(&theirs, &mine)
    }
}

/// Counts of changes auto-merged cleanly without conflict.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AutoMergeSummary {
    pub from_mine: ChangeSummary,
    pub from_theirs: ChangeSummary,
}

impl AutoMergeSummary {
    pub fn total(&self) -> usize {
        self.from_mine.total + self.from_theirs.total
    }
}

/// Failure applying conflict choices.
#[derive(Clone, Debug, PartialEq, Eq, Snafu)]
pub enum MergeApplyError {
    #[snafu(display("expected {expected} conflict choices, got {actual}"))]
    WrongChoiceCount { expected: usize, actual: usize },
    #[snafu(display("conflict #{index} has no resolution"))]
    Unresolved { index: usize },
}

/// Result of [`merge_configs`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeOutcome {
    pub merged: ProjectConfig,
    pub auto_summary: AutoMergeSummary,
    pub conflicts: Vec<MergeConflict>,
    plan: MergePlan,
}

impl MergeOutcome {
    /// Applies per-conflict user choices and guarantees a valid acyclic [`ProjectConfig`].
    pub fn apply(&self, choices: &[Option<ConflictChoice>]) -> Result<ProjectConfig, MergeApplyError> {
        if choices.len() != self.conflicts.len() {
            return Err(MergeApplyError::WrongChoiceCount {
                expected: self.conflicts.len(),
                actual: choices.len(),
            });
        }
        let mut resolved = Vec::with_capacity(choices.len());
        for (index, choice) in choices.iter().enumerate() {
            match choice {
                Some(pick) => resolved.push(*pick),
                None => return Err(MergeApplyError::Unresolved { index }),
            }
        }
        Ok(self.plan.build(&self.conflicts, &resolved))
    }

    /// Convenience helper resolving every conflict to the same side.
    pub fn apply_all(&self, choice: ConflictChoice) -> ProjectConfig {
        let picks = vec![choice; self.conflicts.len()];
        self.plan.build(&self.conflicts, &picks)
    }
}

/// Performs a 3-way merge of `mine` and `theirs` against optional `base`.
pub fn merge_configs(base: Option<&ProjectConfig>, mine: &ProjectConfig, theirs: &ProjectConfig) -> MergeOutcome {
    merge_configs_with_partial_base(base, mine, theirs, &HashSet::new())
}

/// Performs a 3-way merge where APIs in `unhydrated_base_apis` lack full request
/// bodies in `base` (falling back to 2-way comparison for those requests while
/// still 3-way merging names, moves, and all other items).
pub fn merge_configs_with_partial_base(
    base: Option<&ProjectConfig>,
    mine: &ProjectConfig,
    theirs: &ProjectConfig,
    unhydrated_base_apis: &HashSet<ItemId>,
) -> MergeOutcome {
    let mut conflicts = Vec::new();
    let (base_name, base_description, base_settings) = merge_project_meta(base, mine, theirs, &mut conflicts);

    let (auto_environments, env_conflicts) = merge_environments(base, mine, theirs);
    conflicts.extend(env_conflicts);
    let (auto_variables, var_conflicts) = merge_variables(base, mine, theirs);
    conflicts.extend(var_conflicts);
    let (auto_folders, auto_apis, item_conflicts) = merge_items(base, mine, theirs, unhydrated_base_apis);
    conflicts.extend(item_conflicts);

    let plan = MergePlan {
        base_name,
        base_description,
        base_settings,
        auto_folders,
        auto_apis,
        auto_environments,
        auto_variables,
        base_orders: base.map(collect_orders).unwrap_or_default(),
        mine_orders: collect_orders(mine),
        theirs_orders: collect_orders(theirs),
        base_env_order: base.map(|b| b.environments.iter().map(|e| e.id.clone()).collect()),
        mine_env_order: mine.environments.iter().map(|e| e.id.clone()).collect(),
        theirs_env_order: theirs.environments.iter().map(|e| e.id.clone()).collect(),
    };
    let merged = plan.build(&conflicts, &vec![ConflictChoice::Theirs; conflicts.len()]);
    let mine_defaulted = plan.build(&conflicts, &vec![ConflictChoice::Mine; conflicts.len()]);
    let auto_summary = AutoMergeSummary {
        from_mine: versions::changes(theirs, &merged).summary(),
        from_theirs: versions::changes(mine, &mine_defaulted).summary(),
    };
    MergeOutcome {
        merged,
        auto_summary,
        conflicts,
        plan,
    }
}

fn merge_project_meta(
    base: Option<&ProjectConfig>,
    mine: &ProjectConfig,
    theirs: &ProjectConfig,
    conflicts: &mut Vec<MergeConflict>,
) -> (String, String, ProjectSettings) {
    let base_name = merge_scalar(base.map(|b| &b.name), &mine.name, &theirs.name).unwrap_or_else(|| {
        conflicts.push(MergeConflict::new(
            ConflictKind::ProjectName {
                base: base.map(|b| b.name.clone()),
                mine: mine.name.clone(),
                theirs: theirs.name.clone(),
            },
            vec![ItemConflictReason::Renamed],
        ));
        theirs.name.clone()
    });
    let base_description = merge_scalar(base.map(|b| &b.description), &mine.description, &theirs.description)
        .unwrap_or_else(|| {
            conflicts.push(MergeConflict::new(
                ConflictKind::ProjectDescription {
                    base: base.map(|b| b.description.clone()),
                    mine: mine.description.clone(),
                    theirs: theirs.description.clone(),
                },
                vec![ItemConflictReason::Edited],
            ));
            theirs.description.clone()
        });
    let (base_settings, settings_conflict) =
        merge_project_settings(base.map(|b| &b.settings), &mine.settings, &theirs.settings);
    if let Some((mine_resolved, theirs_resolved)) = settings_conflict {
        conflicts.push(MergeConflict::new(
            ConflictKind::ProjectSettings(Box::new(ProjectSettingsConflict {
                base: base.map(|b| b.settings.clone()),
                mine: mine.settings.clone(),
                theirs: theirs.settings.clone(),
                mine_resolved,
                theirs_resolved,
            })),
            vec![ItemConflictReason::Edited],
        ));
    }
    (base_name, base_description, base_settings)
}

/// 3-way merges sibling order lists for a container (`top_order` or `folder.children`).
pub fn merge_order(
    base: Option<&[ItemId]>,
    mine: &[ItemId],
    theirs: &[ItemId],
    valid: &HashSet<ItemId>,
) -> Vec<ItemId> {
    merge_order_generic(base, mine, theirs, valid)
}

pub(crate) fn merge_order_generic<Id: Eq + std::hash::Hash + Clone>(
    base: Option<&[Id]>,
    mine: &[Id],
    theirs: &[Id],
    valid: &HashSet<Id>,
) -> Vec<Id> {
    let m_valid = dedup_filtered(mine, valid);
    let t_valid = dedup_filtered(theirs, valid);
    let Some(base) = base else {
        let common_set: HashSet<Id> = m_valid.iter().filter(|id| t_valid.contains(id)).cloned().collect();
        let spine = dedup_filtered(theirs, &common_set);
        return insert_additions(spine, &[], &m_valid, &t_valid, &common_set);
    };
    let b_valid = dedup_filtered(base, valid);
    let common_set: HashSet<Id> = b_valid
        .iter()
        .filter(|id| m_valid.contains(id) && t_valid.contains(id))
        .cloned()
        .collect();
    let b_common = dedup_filtered(base, &common_set);
    let m_common = dedup_filtered(mine, &common_set);
    let t_common = dedup_filtered(theirs, &common_set);
    let spine = if t_common == b_common && m_common != b_common {
        m_common
    } else {
        t_common
    };
    insert_additions(spine, base, &m_valid, &t_valid, &common_set)
}

fn insert_additions<Id: Eq + std::hash::Hash + Clone>(
    spine: Vec<Id>,
    base: &[Id],
    m_valid: &[Id],
    t_valid: &[Id],
    common_set: &HashSet<Id>,
) -> Vec<Id> {
    let mut anchored: HashMap<Option<Id>, Vec<Id>> = HashMap::new();
    let mut push_anchored = |side: &[Id]| {
        let mut last_anchor: Option<Id> = None;
        for id in side {
            if common_set.contains(id) {
                last_anchor = Some(id.clone());
            } else {
                let anchor = resolve_live_anchor(last_anchor.as_ref(), base, common_set);
                let bucket = anchored.entry(anchor).or_default();
                if !bucket.contains(id) {
                    bucket.push(id.clone());
                }
            }
        }
    };
    push_anchored(m_valid);
    push_anchored(t_valid);

    let mut out = Vec::with_capacity(spine.len() + anchored.values().map(Vec::len).sum::<usize>());
    let mut seen = HashSet::new();
    for extra in anchored.remove(&None).into_iter().flatten() {
        if seen.insert(extra.clone()) {
            out.push(extra);
        }
    }
    for id in spine {
        if seen.insert(id.clone()) {
            out.push(id.clone());
        }
        for extra in anchored.remove(&Some(id)).into_iter().flatten() {
            if seen.insert(extra.clone()) {
                out.push(extra);
            }
        }
    }
    for extra in anchored.into_values().flatten() {
        if seen.insert(extra.clone()) {
            out.push(extra);
        }
    }
    out
}

fn resolve_live_anchor<Id: Eq + std::hash::Hash + Clone>(
    anchor: Option<&Id>,
    base: &[Id],
    common_set: &HashSet<Id>,
) -> Option<Id> {
    let target = anchor?;
    if common_set.contains(target) {
        return Some(target.clone());
    }
    let pos = base.iter().position(|id| id == target)?;
    base[..pos].iter().rev().find(|id| common_set.contains(*id)).cloned()
}

fn dedup_filtered<Id: Eq + std::hash::Hash + Clone>(list: &[Id], keep: &HashSet<Id>) -> Vec<Id> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for id in list {
        if keep.contains(id) && seen.insert(id.clone()) {
            out.push(id.clone());
        }
    }
    out
}

pub(crate) fn merge_scalar<T: PartialEq + Clone>(base: Option<&T>, mine: &T, theirs: &T) -> Option<T> {
    if mine == theirs {
        return Some(mine.clone());
    }
    let base = base?;
    if mine == base {
        return Some(theirs.clone());
    }
    if theirs == base {
        return Some(mine.clone());
    }
    None
}

pub(crate) fn merge_id_set<Id: Eq + std::hash::Hash + Clone>(
    base: Option<&[Id]>,
    mine: &[Id],
    theirs: &[Id],
) -> Vec<Id> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let b_set: HashSet<&Id> = base.into_iter().flatten().collect();
    let m_set: HashSet<&Id> = mine.iter().collect();
    let t_set: HashSet<&Id> = theirs.iter().collect();
    for id in mine.iter().chain(theirs) {
        if seen.contains(id) {
            continue;
        }
        let keep = (m_set.contains(id) && t_set.contains(id)) || base.is_none() || !b_set.contains(id);
        if keep {
            seen.insert(id.clone());
            out.push(id.clone());
        }
    }
    out
}

fn json_pretty<T: Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .map(|json| format::json(&json))
        .unwrap_or_default()
}

fn folder_path(parent: Option<&ItemId>, folders: &[Folder]) -> String {
    let mut parts = Vec::new();
    let mut cur = parent.cloned();
    let mut guard = 0usize;
    while let Some(id) = cur {
        guard += 1;
        if guard > folders.len() {
            break;
        }
        let Some(folder) = folders.iter().find(|f| f.id == id) else {
            break;
        };
        parts.push(folder.name.clone());
        cur = folders
            .iter()
            .find(|other| other.children.contains(&id))
            .map(|other| other.id.clone());
    }
    parts.reverse();
    if parts.is_empty() {
        "/".into()
    } else {
        parts.join(" / ")
    }
}

fn format_folder(snap: &FolderSnapshot, folders: &[Folder]) -> String {
    let mut text = format!(
        "name: {}\nlocation: {}",
        snap.folder.name,
        folder_path(snap.parent.as_ref(), folders)
    );
    if !snap.folder.settings.is_empty() {
        text.push_str("\n--- settings ---\n");
        text.push_str(&json_pretty(&snap.folder.settings));
    }
    text
}

fn format_api(snap: &ApiSnapshot, folders: &[Folder]) -> String {
    format!(
        "name: {}\nlocation: {}\n{}",
        snap.api.name,
        folder_path(snap.parent.as_ref(), folders),
        request_text(&snap.api.request)
    )
}

fn format_variable(var: &Variable) -> String {
    format!(
        "name: {}\ncategory: {}\nenabled: {}\nvalue: {}",
        var.name,
        var.category.as_str(),
        var.enabled,
        var.value
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::Auth;
    use crate::model::{HttpMethod, KvParam};
    use crate::tree::Tree;
    use pretty_assertions::assert_eq;

    fn folder(id: &str, name: &str, children: &[&str]) -> Folder {
        Folder {
            id: ItemId::from(id),
            name: name.into(),
            children: children.iter().map(|c| ItemId::from(*c)).collect(),
            ..Default::default()
        }
    }

    fn api(id: &str, name: &str, uri: &str, body: &str) -> ApiSetting {
        ApiSetting {
            id: ItemId::from(id),
            name: name.into(),
            request: HttpRequest {
                method: HttpMethod::Post,
                uri: uri.into(),
                body: body.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn var(id: &str, name: &str, value: &str, env: Option<&str>) -> Variable {
        Variable {
            id: VariableId::from(id),
            collection: "c".into(),
            category: VariableCategory::Environment,
            name: name.into(),
            value: value.into(),
            enabled: true,
            environment: env.map(EnvironmentId::from),
            created_at: Default::default(),
            updated_at: Default::default(),
        }
    }

    fn env(id: &str, name: &str) -> Environment {
        Environment {
            id: EnvironmentId::from(id),
            collection: "c".into(),
            name: name.into(),
            ..Default::default()
        }
    }

    fn base_cfg() -> ProjectConfig {
        ProjectConfig {
            name: "Shop".into(),
            description: "API docs".into(),
            folders: vec![folder("f-users", "Users", &["a-login", "a-me"])],
            apis: vec![
                api("a-login", "Login", "/login", r#"{"u":"a"}"#),
                api("a-me", "Me", "/me", ""),
                api("a-ping", "Ping", "/ping", ""),
            ],
            top_order: vec!["f-users".into(), "a-ping".into()],
            variables: vec![var("v-host", "HOST", "https://base.test", Some("e-dev"))],
            environments: vec![env("e-dev", "dev")],
            ..Default::default()
        }
    }

    #[test]
    fn disjoint_edits_across_entities_auto_merge_with_zero_conflicts() {
        let base = base_cfg();
        let mut mine = base.clone();
        mine.apis[0].request.body = r#"{"u":"mine"}"#.into();
        mine.apis.push(api("a-mine", "Mine New", "/mine", ""));
        mine.top_order.insert(0, "a-mine".into());
        mine.settings.public_docs = true;
        mine.variables[0].value = "https://mine.test".into();

        let mut theirs = base.clone();
        theirs.apis[1].request.uri = "/v2/me".into();
        theirs.apis.push(api("a-theirs", "Theirs New", "/theirs", ""));
        theirs.folders[0].children.push("a-theirs".into());
        theirs.settings.auth = Auth::Bearer { token: "tok".into() };
        theirs.environments.push(env("e-prod", "prod"));

        let out = merge_configs(Some(&base), &mine, &theirs);
        assert!(out.conflicts.is_empty(), "{:?}", out.conflicts);
        assert!(out.auto_summary.total() > 0);
        assert!(out.merged.settings.public_docs);
        assert_eq!(out.merged.settings.auth, Auth::Bearer { token: "tok".into() });
        assert_eq!(
            out.merged
                .apis
                .iter()
                .find(|a| a.id == "a-login".into())
                .expect("login")
                .request
                .body,
            r#"{"u":"mine"}"#
        );
        assert_eq!(
            out.merged
                .apis
                .iter()
                .find(|a| a.id == "a-me".into())
                .expect("me")
                .request
                .uri,
            "/v2/me"
        );
        assert_eq!(
            out.merged.top_order,
            vec!["a-mine".into(), "f-users".into(), "a-ping".into()]
        );
        assert_eq!(
            out.merged.folders[0].children,
            vec!["a-login".into(), "a-me".into(), "a-theirs".into()]
        );
        assert_eq!(out.merged.variables[0].value, "https://mine.test");
        assert_eq!(out.merged.environments.len(), 2);
    }

    #[test]
    fn same_api_disjoint_rename_and_request_edit_auto_merge() {
        let base = base_cfg();
        let mut mine = base.clone();
        mine.apis[0].name = "Sign In".into();
        let mut theirs = base.clone();
        theirs.apis[0].request.uri = "/v2/login".into();

        let out = merge_configs(Some(&base), &mine, &theirs);
        assert!(out.conflicts.is_empty());
        let login = out
            .merged
            .apis
            .iter()
            .find(|a| a.id == "a-login".into())
            .expect("login");
        assert_eq!(login.name, "Sign In");
        assert_eq!(login.request.uri, "/v2/login");
    }

    #[test]
    fn same_api_conflicting_edits_emit_conflict_and_apply_choices() {
        let base = base_cfg();
        let mut mine = base.clone();
        mine.apis[0].request.body = r#"{"u":"mine"}"#.into();
        mine.apis[1].name = "Current User".into();

        let mut theirs = base.clone();
        theirs.apis[0].request.body = r#"{"u":"theirs"}"#.into();

        let out = merge_configs(Some(&base), &mine, &theirs);
        assert_eq!(out.conflicts.len(), 1);
        assert_eq!(out.conflicts[0].display_name(), "Login");
        let compared = out.conflicts[0].compare_lines(&mine.folders, &theirs.folders);
        assert!(!compared.same());

        let err = out.apply(&[None]).expect_err("unresolved");
        assert_eq!(err, MergeApplyError::Unresolved { index: 0 });

        let resolved_mine = out.apply(&[Some(ConflictChoice::Mine)]).expect("apply mine");
        assert_eq!(
            resolved_mine
                .apis
                .iter()
                .find(|a| a.id == "a-login".into())
                .expect("login")
                .request
                .body,
            r#"{"u":"mine"}"#
        );
        assert_eq!(
            resolved_mine
                .apis
                .iter()
                .find(|a| a.id == "a-me".into())
                .expect("me")
                .name,
            "Current User",
            "auto-merged rename preserved"
        );

        let resolved_theirs = out.apply(&[Some(ConflictChoice::Theirs)]).expect("apply theirs");
        assert_eq!(
            resolved_theirs
                .apis
                .iter()
                .find(|a| a.id == "a-login".into())
                .expect("login")
                .request
                .body,
            r#"{"u":"theirs"}"#
        );
    }

    #[test]
    fn modified_vs_deleted_and_folder_descendant_conflicts_are_detected() {
        let base = base_cfg();
        let mut mine = base.clone();
        mine.apis[0].request.uri = "/edited-login".into();
        mine.apis.push(api("a-inside", "Inside Users", "/inside", ""));
        mine.folders[0].children.push("a-inside".into());

        let mut theirs = base.clone();
        theirs.folders.clear();
        theirs.apis.retain(|a| a.id == "a-ping".into());
        theirs.top_order = vec!["a-ping".into()];

        let out = merge_configs(Some(&base), &mine, &theirs);
        assert_eq!(out.conflicts.len(), 2, "{:?}", out.conflicts);

        let kept = out.apply_all(ConflictChoice::Mine);
        let tree = Tree::build(&kept.tree());
        assert!(tree.contains(&"f-users".into()));
        assert!(tree.contains(&"a-login".into()));
        assert!(tree.contains(&"a-inside".into()));
        assert!(!tree.contains(&"a-me".into()));

        let dropped = out.apply_all(ConflictChoice::Theirs);
        let tree = Tree::build(&dropped.tree());
        assert!(!tree.contains(&"f-users".into()));
        assert!(!tree.contains(&"a-login".into()));
        assert!(tree.contains(&"a-inside".into()));
        assert_eq!(tree.get(&"a-inside".into()).expect("lifted").parent(), None);
    }

    #[test]
    fn cross_folder_moves_detect_cycle_and_guarantee_acyclic_tree() {
        let base = ProjectConfig {
            name: "Tree".into(),
            folders: vec![folder("f1", "F1", &[]), folder("f2", "F2", &[])],
            top_order: vec!["f1".into(), "f2".into()],
            ..Default::default()
        };
        let mut mine = base.clone();
        mine.folders[1].children = vec!["f1".into()];
        mine.top_order = vec!["f2".into()];

        let mut theirs = base.clone();
        theirs.folders[0].children = vec!["f2".into()];
        theirs.top_order = vec!["f1".into()];

        let out = merge_configs(Some(&base), &mine, &theirs);
        assert!(!out.conflicts.is_empty());
        assert!(
            out.conflicts
                .iter()
                .any(|c| c.reasons().contains(&ItemConflictReason::Cycle))
        );
        let picks: Vec<Option<ConflictChoice>> = out
            .conflicts
            .iter()
            .enumerate()
            .map(|(i, _)| {
                Some(if i == 0 {
                    ConflictChoice::Mine
                } else {
                    ConflictChoice::Theirs
                })
            })
            .collect();
        let resolved = out.apply(&picks).expect("resolved");
        let tree = Tree::build(&resolved.tree());
        assert!(tree.roots().count() >= 1);
        assert!(tree.contains(&"f1".into()) && tree.contains(&"f2".into()));
        assert!(!(tree.is_inside(&"f1".into(), &"f2".into()) && tree.is_inside(&"f2".into(), &"f1".into())));
    }

    #[test]
    fn missing_base_and_duplicate_env_names_fall_back_gracefully() {
        let mut mine = base_cfg();
        mine.environments.push(env("e-m", "Staging"));
        mine.variables.push(var("v-m", "M", "1", Some("e-m")));
        mine.folders[0].settings.headers.push(KvParam {
            key: "X-M".into(),
            value: "1".into(),
            enabled: true,
            ..Default::default()
        });

        let mut theirs = base_cfg();
        theirs.environments.push(env("e-t", "staging"));
        theirs.variables.push(var("v-t", "T", "2", Some("e-t")));
        theirs.apis[0].request.body = r#"{"u":"other"}"#.into();

        let out = merge_configs(None, &mine, &theirs);
        assert_eq!(out.conflicts.len(), 3, "{:?}", out.conflicts);
        let resolved = out.apply_all(ConflictChoice::Mine);
        assert_eq!(
            resolved
                .environments
                .iter()
                .filter(|e| e.name.eq_ignore_ascii_case("staging"))
                .count(),
            1
        );
        assert!(resolved.variables.iter().any(|v| v.id == "v-m".into()));
        assert!(resolved.variables.iter().any(|v| v.id == "v-t".into()));
    }

    #[test]
    fn merge_order_preserves_disjoint_adds_and_prunes_deletes() {
        let base: Vec<ItemId> = ["a", "b", "c"].into_iter().map(ItemId::from).collect();
        let mine: Vec<ItemId> = ["m1", "a", "m2", "b"].into_iter().map(ItemId::from).collect();
        let theirs: Vec<ItemId> = ["a", "b", "c", "t1"].into_iter().map(ItemId::from).collect();
        let valid: HashSet<ItemId> = ["m1", "a", "m2", "b", "t1"].into_iter().map(ItemId::from).collect();
        let merged = merge_order(Some(&base), &mine, &theirs, &valid);
        assert_eq!(
            merged,
            ["m1", "a", "m2", "b", "t1"]
                .into_iter()
                .map(ItemId::from)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn partial_base_uses_two_way_for_unhydrated_api_only() {
        let mut base = base_cfg();
        base.apis[0].request.body = String::new();
        let mut mine = base_cfg();
        mine.apis[0].request.body = "mine".into();
        mine.apis[1].name = "Renamed Me".into();
        let mut theirs = base_cfg();
        theirs.apis[0].request.body = "theirs".into();

        let unhydrated = HashSet::from([ItemId::from("a-login")]);
        let out = merge_configs_with_partial_base(Some(&base), &mine, &theirs, &unhydrated);
        assert_eq!(out.conflicts.len(), 1);
        assert_eq!(out.conflicts[0].display_name(), "Login");
        let resolved = out.apply_all(ConflictChoice::Theirs);
        assert_eq!(
            resolved.apis.iter().find(|a| a.id == "a-me".into()).expect("me").name,
            "Renamed Me"
        );
    }

    #[test]
    fn restrict_delete_to_managers_merges_disjointly_and_conflicts_on_mismatch() {
        let base = base_cfg();
        let mut mine = base.clone();
        mine.apis[0].request.body = r#"{"u":"edited"}"#.into();
        let mut theirs = base.clone();
        theirs.settings.restrict_delete_to_managers = true;

        let auto = merge_configs(Some(&base), &mine, &theirs);
        assert!(auto.conflicts.is_empty(), "{:?}", auto.conflicts);
        assert!(auto.merged.settings.restrict_delete_to_managers);
        assert_eq!(
            auto.merged
                .apis
                .iter()
                .find(|a| a.id == "a-login".into())
                .expect("login")
                .request
                .body,
            r#"{"u":"edited"}"#
        );

        let mut mine_conflict = base.clone();
        mine_conflict.settings.restrict_delete_to_managers = true;
        let conflict = merge_configs(None, &mine_conflict, &base);
        assert!(
            conflict
                .conflicts
                .iter()
                .any(|c| matches!(c.kind, ConflictKind::ProjectSettings(_)))
        );
        let kept_mine = conflict.apply_all(ConflictChoice::Mine);
        assert!(kept_mine.settings.restrict_delete_to_managers);
        let kept_theirs = conflict.apply_all(ConflictChoice::Theirs);
        assert!(!kept_theirs.settings.restrict_delete_to_managers);
    }

    #[test]
    fn require_review_for_editors_merges_disjointly_and_conflicts_on_mismatch() {
        let base = base_cfg();
        let mut mine = base.clone();
        mine.apis[0].request.body = r#"{"u":"edited"}"#.into();
        let mut theirs = base.clone();
        theirs.settings.require_review_for_editors = true;

        let auto = merge_configs(Some(&base), &mine, &theirs);
        assert!(auto.conflicts.is_empty(), "{:?}", auto.conflicts);
        assert!(auto.merged.settings.require_review_for_editors);
        assert_eq!(
            auto.merged
                .apis
                .iter()
                .find(|a| a.id == "a-login".into())
                .expect("login")
                .request
                .body,
            r#"{"u":"edited"}"#
        );

        let mut mine_conflict = base.clone();
        mine_conflict.settings.require_review_for_editors = true;
        let conflict = merge_configs(None, &mine_conflict, &base);
        assert!(
            conflict
                .conflicts
                .iter()
                .any(|c| matches!(c.kind, ConflictKind::ProjectSettings(_)))
        );
        let kept_mine = conflict.apply_all(ConflictChoice::Mine);
        assert!(kept_mine.settings.require_review_for_editors);
        let kept_theirs = conflict.apply_all(ConflictChoice::Theirs);
        assert!(!kept_theirs.settings.require_review_for_editors);
    }

    #[test]
    fn host_mappings_merge_disjointly_and_conflict_on_concurrent_edits() {
        let base = base_cfg();
        let mapping = |ip: &str| crate::host_map::HostMapping {
            enabled: true,
            host: "api.example.com".into(),
            port: Some(443),
            address: ip.into(),
            description: String::new(),
        };

        let mut mine = base.clone();
        mine.apis[0].request.body = r#"{"u":"edited"}"#.into();
        let mut theirs = base.clone();
        theirs.settings.host_mappings = vec![mapping("127.0.0.1")];

        let auto = merge_configs(Some(&base), &mine, &theirs);
        assert!(auto.conflicts.is_empty(), "{:?}", auto.conflicts);
        assert_eq!(auto.merged.settings.host_mappings, vec![mapping("127.0.0.1")]);

        let mut mine_conflict = base.clone();
        mine_conflict.settings.host_mappings = vec![mapping("10.0.0.1")];
        let conflict = merge_configs(Some(&base), &mine_conflict, &theirs);
        assert!(
            conflict
                .conflicts
                .iter()
                .any(|c| matches!(c.kind, ConflictKind::ProjectSettings(_)))
        );
        assert_eq!(
            conflict.apply_all(ConflictChoice::Mine).settings.host_mappings,
            vec![mapping("10.0.0.1")]
        );
        assert_eq!(
            conflict.apply_all(ConflictChoice::Theirs).settings.host_mappings,
            vec![mapping("127.0.0.1")]
        );
    }

    #[test]
    fn api_status_and_tags_merge_disjointly_and_conflict_on_concurrent_status_change() {
        let base = base_cfg();
        let mut mine = base.clone();
        mine.apis[0].request.status = crate::model::ApiStatus::Deprecated;
        mine.apis[0].request.tags = vec!["auth".into(), "legacy".into()];
        let mut theirs = base.clone();
        theirs.apis[0].request.uri = "/v2/login".into();
        theirs.apis[0].request.tags = vec!["public".into()];

        let auto = merge_configs(Some(&base), &mine, &theirs);
        assert!(auto.conflicts.is_empty(), "{:?}", auto.conflicts);
        let merged = auto
            .merged
            .apis
            .iter()
            .find(|a| a.id == "a-login".into())
            .expect("login");
        assert_eq!(merged.request.status, crate::model::ApiStatus::Deprecated);
        assert_eq!(merged.request.uri, "/v2/login");
        assert_eq!(merged.request.tags, vec!["auth", "legacy", "public"]);

        let mut theirs_status = base.clone();
        theirs_status.apis[0].request.status = crate::model::ApiStatus::Released;
        let conflict = merge_configs(Some(&base), &mine, &theirs_status);
        assert_eq!(conflict.conflicts.len(), 1);
        assert!(conflict.conflicts[0].reasons().contains(&ItemConflictReason::Edited));
        let (mine_diff, theirs_diff) = conflict.conflicts[0].diff_texts(&mine.folders, &theirs_status.folders);
        assert!(mine_diff.contains("deprecated"));
        assert!(theirs_diff.contains("released"));
        assert_eq!(
            conflict.apply_all(ConflictChoice::Mine).apis[0].request.status,
            crate::model::ApiStatus::Deprecated
        );
        assert_eq!(
            conflict.apply_all(ConflictChoice::Theirs).apis[0].request.status,
            crate::model::ApiStatus::Released
        );
    }

    #[test]
    fn run_plans_merge_disjointly_by_id_and_conflict_on_same_plan_edits() {
        use crate::run_plan::{RunPlan, RunPlanStep, StepCondition};

        let plan = |id: &str, name: &str, bail: bool| RunPlan {
            id: id.into(),
            name: name.into(),
            steps: vec![RunPlanStep {
                id: format!("s-{id}"),
                api: ItemId::from("a-login"),
                enabled: true,
                condition: StepCondition::Always,
            }],
            bail,
            ..Default::default()
        };

        let mut base = base_cfg();
        base.settings.run_plans = vec![plan("p1", "Base", false), plan("p2", "Old", false)];

        let mut mine = base.clone();
        mine.settings.run_plans[0].delay_ms = 200;
        mine.settings.run_plans.remove(1);
        mine.settings.run_plans.push(plan("p3", "Mine New", true));

        let mut theirs = base.clone();
        theirs.settings.run_plans.push(plan("p4", "Theirs New", false));

        let auto = merge_configs(Some(&base), &mine, &theirs);
        assert!(auto.conflicts.is_empty(), "{:?}", auto.conflicts);
        let ids: Vec<&str> = auto.merged.settings.run_plans.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["p1", "p3", "p4"]);
        assert_eq!(auto.merged.settings.run_plans[0].delay_ms, 200);

        let mut theirs_conflict = base.clone();
        theirs_conflict.settings.run_plans[0].bail = true;
        theirs_conflict.settings.run_plans[0].steps[0].condition = StepCondition::PreviousPassed;

        let conflict = merge_configs(Some(&base), &mine, &theirs_conflict);
        assert!(
            conflict
                .conflicts
                .iter()
                .any(|c| matches!(c.kind, ConflictKind::ProjectSettings(_)))
        );
        let mine_res = conflict.apply_all(ConflictChoice::Mine);
        assert_eq!(mine_res.settings.run_plans[0].delay_ms, 200);
        assert!(!mine_res.settings.run_plans[0].bail);
        assert!(mine_res.settings.run_plans.iter().any(|p| p.id == "p3"));
        let theirs_res = conflict.apply_all(ConflictChoice::Theirs);
        assert!(theirs_res.settings.run_plans[0].bail);
        assert_eq!(
            theirs_res.settings.run_plans[0].steps[0].condition,
            StepCondition::PreviousPassed
        );
        assert!(theirs_res.settings.run_plans.iter().any(|p| p.id == "p3"));
    }

    #[test]
    fn shared_schemas_merge_disjointly_by_name_and_conflict_on_same_schema_edits() {
        let schema = |desc: &str, ty: &str| crate::schemas::SharedSchema {
            description: desc.into(),
            schema: format!(r#"{{"type":"{ty}"}}"#),
        };
        let mut base = ProjectConfig::default();
        base.settings
            .schemas
            .insert("User".into(), schema("Base user", "object"));
        base.settings.schemas.insert("Legacy".into(), schema("Old", "string"));

        let mut mine = base.clone();
        mine.settings
            .schemas
            .insert("User".into(), schema("Mine user", "object"));
        mine.settings.schemas.remove("Legacy");
        mine.settings
            .schemas
            .insert("Order".into(), schema("Mine order", "object"));

        let mut theirs = base.clone();
        theirs
            .settings
            .schemas
            .insert("Token".into(), schema("Theirs token", "string"));

        let auto = merge_configs(Some(&base), &mine, &theirs);
        assert!(auto.conflicts.is_empty(), "{:?}", auto.conflicts);
        assert_eq!(
            auto.merged.settings.schemas.get("User").expect("User").description,
            "Mine user"
        );
        assert!(!auto.merged.settings.schemas.contains_key("Legacy"));
        assert!(auto.merged.settings.schemas.contains_key("Order"));
        assert!(auto.merged.settings.schemas.contains_key("Token"));

        let mut theirs_conflict = theirs.clone();
        theirs_conflict
            .settings
            .schemas
            .insert("User".into(), schema("Theirs user", "string"));
        let conflict = merge_configs(Some(&base), &mine, &theirs_conflict);
        assert!(
            conflict
                .conflicts
                .iter()
                .any(|c| matches!(c.kind, ConflictKind::ProjectSettings(_)))
        );
        let mine_res = conflict.apply_all(ConflictChoice::Mine);
        assert_eq!(mine_res.settings.schemas["User"].description, "Mine user");
        assert!(mine_res.settings.schemas.contains_key("Token"));
        let theirs_res = conflict.apply_all(ConflictChoice::Theirs);
        assert_eq!(theirs_res.settings.schemas["User"].description, "Theirs user");
        assert!(theirs_res.settings.schemas.contains_key("Order"));
    }
}
