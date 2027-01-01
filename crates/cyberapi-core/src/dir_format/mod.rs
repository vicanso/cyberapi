//! B12: CyberAPI's YAML directory format (`cyberapi.yaml`, `_folder.yaml`, `<slug>.yaml`).
//!
//! Pure domain conversion between a project (`CollectionId`, [`ProjectConfig`])
//! and a deterministic list of `(relative_path, yaml_text)` entries.

mod slug;
#[cfg(test)]
mod tests;
mod yaml;

pub use slug::{mirror_dir, short_id, slug};

use crate::environments::EnvironmentColor;
use crate::model::{ApiSetting, Environment, Folder, ProjectSettings, Variable, VariableCategory};
use crate::sync::ProjectConfig;
use crate::{CollectionId, EnvironmentId, ItemId, VariableId};
use snafu::Snafu;
use std::collections::{BTreeMap, HashMap, HashSet};

pub const ROOT_FILE: &str = "cyberapi.yaml";
pub const FOLDER_FILE: &str = "_folder.yaml";

/// A parsed directory-format project carrying its project ID and configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirProject {
    pub id: CollectionId,
    pub config: ProjectConfig,
}

/// Extracts only the recorded project ID from a root `cyberapi.yaml` text.
pub fn root_project_id(root_yaml: &str) -> Option<CollectionId> {
    #[derive(serde::Deserialize)]
    struct MinimalRoot {
        id: CollectionId,
    }
    serde_saphyr::from_str::<MinimalRoot>(root_yaml)
        .ok()
        .map(|root| root.id)
        .filter(|id| !id.as_str().trim().is_empty())
}

#[derive(Clone, Debug, PartialEq, Eq, Snafu)]
pub enum DirFormatError {
    #[snafu(display("no {ROOT_FILE} found in the directory"))]
    MissingRoot,
    #[snafu(display(
        "directory format version {found} is newer than supported version {supported}; please upgrade CyberAPI"
    ))]
    NewerVersion { found: u32, supported: u32 },
    #[snafu(display("invalid YAML in {path}: {message}"))]
    InvalidYaml { path: String, message: String },
    #[snafu(display("missing id in {path}"))]
    MissingId { path: String },
    #[snafu(display("duplicate id {id}"))]
    DuplicateId { id: String },
    #[snafu(display("directory {path} has YAML files without a {FOLDER_FILE}"))]
    MissingFolderMeta { path: String },
    #[snafu(display("unsafe relative path {path}"))]
    UnsafePath { path: String },
}

/// Exports `(id, config)` as a deterministic, byte-identical list of `(relative_path, content)`.
pub fn export_dir(id: &CollectionId, config: &ProjectConfig) -> Vec<(String, String)> {
    let secrets = &config.settings.secret_variables;
    let environments = config
        .environments
        .iter()
        .map(|env| yaml::DirEnvironment {
            id: env.id.clone(),
            name: env.name.clone(),
            color: config.settings.environment_colors.get(&env.id).copied(),
            protected: config.settings.protected_environments.contains(&env.id),
            variables: yaml::build_dir_vars(&config.variables, secrets, Some(&env.id), VariableCategory::Environment),
            custom_variables: yaml::build_dir_vars(&config.variables, secrets, Some(&env.id), VariableCategory::Custom),
            global_headers: yaml::build_dir_vars(
                &config.variables,
                secrets,
                Some(&env.id),
                VariableCategory::GlobalRequestHeader,
            ),
        })
        .collect();

    let root = yaml::RootDoc {
        version: crate::version::MODEL,
        id: id.clone(),
        name: config.name.clone(),
        description: yaml::normalize_newlines(&config.description),
        settings: yaml::DirProjectSettings {
            auth: config.settings.auth.mask_private_key_for_export(),
            source: config.settings.source.clone(),
            public_docs: config.settings.public_docs,
            restrict_delete_to_managers: config.settings.restrict_delete_to_managers,
            require_review_for_editors: config.settings.require_review_for_editors,
            pre_request_script: yaml::normalize_newlines(&config.settings.pre_request_script),
            post_response_script: yaml::normalize_newlines(&config.settings.post_response_script),
            shared_script: yaml::normalize_newlines(&config.settings.shared_script),
            host_mappings: config.settings.host_mappings.clone(),
            run_plans: config
                .settings
                .run_plans
                .iter()
                .map(|plan| crate::run_plan::RunPlan {
                    description: yaml::normalize_newlines(&plan.description),
                    ..plan.clone()
                })
                .collect(),
            schemas: config
                .settings
                .schemas
                .iter()
                .map(|(name, item)| {
                    (
                        name.clone(),
                        crate::schemas::SharedSchema {
                            description: yaml::normalize_newlines(&item.description),
                            schema: yaml::normalize_newlines(&item.schema),
                        },
                    )
                })
                .collect(),
        },
        environments,
        variables: yaml::build_dir_vars(&config.variables, secrets, None, VariableCategory::Environment),
        custom_variables: yaml::build_dir_vars(&config.variables, secrets, None, VariableCategory::Custom),
        global_headers: yaml::build_dir_vars(&config.variables, secrets, None, VariableCategory::GlobalRequestHeader),
        order: config.top_order.clone(),
    };

    let mut files = Vec::new();
    if let Ok(content) = yaml::to_yaml_string(&root, ROOT_FILE) {
        files.push((ROOT_FILE.to_string(), content));
    }

    let folders: HashMap<&ItemId, &Folder> = config.folders.iter().map(|f| (&f.id, f)).collect();
    let apis: HashMap<&ItemId, &ApiSetting> = config.apis.iter().map(|a| (&a.id, a)).collect();
    let mut visited = HashSet::new();
    let mut state = ExportState {
        folders: &folders,
        apis: &apis,
        visited: &mut visited,
        files: &mut files,
    };

    export_children(&mut state, &config.top_order, "", true);

    // Preserve any orphaned folders or APIs in deterministic id order so nothing is dropped silently.
    let mut orphan_folders: Vec<&Folder> = config
        .folders
        .iter()
        .filter(|folder| !state.visited.contains(&folder.id))
        .collect();
    orphan_folders.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
    let mut orphan_apis: Vec<&ApiSetting> = config
        .apis
        .iter()
        .filter(|api| !state.visited.contains(&api.id))
        .collect();
    orphan_apis.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));

    let orphan_ids: Vec<ItemId> = orphan_folders
        .into_iter()
        .map(|f| f.id.clone())
        .chain(orphan_apis.into_iter().map(|a| a.id.clone()))
        .collect();
    if !orphan_ids.is_empty() {
        export_children(&mut state, &orphan_ids, "", true);
    }

    files.sort_by(|(a, _), (b, _)| match (a == ROOT_FILE, b == ROOT_FILE) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => a.cmp(b),
    });
    files
}

struct ExportState<'a> {
    folders: &'a HashMap<&'a ItemId, &'a Folder>,
    apis: &'a HashMap<&'a ItemId, &'a ApiSetting>,
    visited: &'a mut HashSet<ItemId>,
    files: &'a mut Vec<(String, String)>,
}

fn export_children(state: &mut ExportState<'_>, ids: &[ItemId], dir_prefix: &str, is_root: bool) {
    let mut used_dirs = HashSet::new();
    let mut used_files = HashSet::new();
    let file_reserved: &[&str] = if is_root {
        &["cyberapi", "_folder"]
    } else {
        &["_folder"]
    };

    for id in ids {
        if let Some(folder) = state.folders.get(id) {
            if !state.visited.insert(folder.id.clone()) {
                continue;
            }
            let dir_stem = slug::alloc_stem(&mut used_dirs, &[], &folder.name, folder.id.as_str());
            let folder_prefix = if dir_prefix.is_empty() {
                dir_stem
            } else {
                format!("{dir_prefix}/{dir_stem}")
            };
            let meta_path = format!("{folder_prefix}/{FOLDER_FILE}");
            if let Ok(content) = yaml::to_yaml_string(&yaml::folder_to_doc(folder), &meta_path) {
                state.files.push((meta_path, content));
            }
            export_children(state, &folder.children, &folder_prefix, false);
        } else if let Some(api) = state.apis.get(id) {
            if !state.visited.insert(api.id.clone()) {
                continue;
            }
            let file_stem = slug::alloc_stem(&mut used_files, file_reserved, &api.name, api.id.as_str());
            let file_path = if dir_prefix.is_empty() {
                format!("{file_stem}.yaml")
            } else {
                format!("{dir_prefix}/{file_stem}.yaml")
            };
            if let Ok(content) = yaml::to_yaml_string(&yaml::api_to_doc(api), &file_path) {
                state.files.push((file_path, content));
            }
        }
    }
}

/// Parses a list of `(relative_path, content)` YAML files back into a [`DirProject`].
///
/// Alignment ignores filenames/slugs and uses the recorded IDs and `order` arrays.
pub fn parse_dir(files: &[(String, String)]) -> Result<DirProject, DirFormatError> {
    let normalized = clean_and_strip_prefix(files)?;
    let (_, root_text) = normalized
        .iter()
        .find(|(path, _)| path == ROOT_FILE)
        .ok_or(DirFormatError::MissingRoot)?;
    let root = yaml::parse_root(ROOT_FILE, root_text)?;
    let collection_id = root.id.clone();

    let tree = parse_tree(&collection_id, &root.order, &normalized)?;
    let env_vars = parse_variables_and_envs(
        &collection_id,
        root.environments,
        root.variables,
        root.custom_variables,
        root.global_headers,
    )?;

    Ok(DirProject {
        id: collection_id,
        config: ProjectConfig {
            name: root.name,
            description: root.description,
            folders: tree.folders,
            apis: tree.apis,
            top_order: tree.top_order,
            variables: env_vars.variables,
            settings: yaml::assemble_project_settings(
                root.settings,
                env_vars.secrets,
                env_vars.protected_envs,
                env_vars.env_colors,
            ),
            environments: env_vars.environments,
        },
    })
}

struct ParsedEnvVars {
    variables: Vec<Variable>,
    environments: Vec<Environment>,
    secrets: Vec<VariableId>,
    protected_envs: Vec<EnvironmentId>,
    env_colors: BTreeMap<EnvironmentId, EnvironmentColor>,
}

fn parse_variables_and_envs(
    collection_id: &CollectionId,
    dir_envs: Vec<yaml::DirEnvironment>,
    shared_env: Vec<yaml::DirVariable>,
    shared_custom: Vec<yaml::DirVariable>,
    shared_headers: Vec<yaml::DirVariable>,
) -> Result<ParsedEnvVars, DirFormatError> {
    let mut variables = Vec::new();
    let mut environments = Vec::new();
    let mut secrets = Vec::new();
    let mut protected_envs = Vec::new();
    let mut env_colors = BTreeMap::new();
    let mut seen_ids = HashSet::new();

    for (vars, category) in [
        (shared_env, VariableCategory::Environment),
        (shared_custom, VariableCategory::Custom),
        (shared_headers, VariableCategory::GlobalRequestHeader),
    ] {
        yaml::push_parsed_vars(
            vars,
            collection_id,
            None,
            category,
            &mut variables,
            &mut secrets,
            &mut seen_ids,
        )?;
    }

    for env in dir_envs {
        if env.id.as_str().trim().is_empty() {
            return Err(DirFormatError::MissingId { path: ROOT_FILE.into() });
        }
        if !seen_ids.insert(env.id.as_str().to_string()) {
            return Err(DirFormatError::DuplicateId { id: env.id.to_string() });
        }
        if let Some(color) = env.color {
            env_colors.insert(env.id.clone(), color);
        }
        if env.protected && !protected_envs.contains(&env.id) {
            protected_envs.push(env.id.clone());
        }
        for (vars, category) in [
            (env.variables, VariableCategory::Environment),
            (env.custom_variables, VariableCategory::Custom),
            (env.global_headers, VariableCategory::GlobalRequestHeader),
        ] {
            yaml::push_parsed_vars(
                vars,
                collection_id,
                Some(&env.id),
                category,
                &mut variables,
                &mut secrets,
                &mut seen_ids,
            )?;
        }
        environments.push(Environment {
            id: env.id,
            collection: collection_id.clone(),
            name: env.name,
            created_at: Default::default(),
            updated_at: Default::default(),
        });
    }

    Ok(ParsedEnvVars {
        variables,
        environments,
        secrets,
        protected_envs,
        env_colors,
    })
}

struct ParsedTree {
    folders: Vec<Folder>,
    apis: Vec<ApiSetting>,
    top_order: Vec<ItemId>,
}

fn parse_tree(
    collection_id: &CollectionId,
    root_order: &[ItemId],
    files: &[(String, String)],
) -> Result<ParsedTree, DirFormatError> {
    let mut seen_item_ids = HashSet::new();
    let mut folder_docs: BTreeMap<String, yaml::FolderDoc> = BTreeMap::new();
    let mut dir_api_ids: BTreeMap<String, Vec<ItemId>> = BTreeMap::new();
    let mut apis: Vec<ApiSetting> = Vec::new();
    let mut non_empty_dirs: HashSet<String> = HashSet::new();

    for (path, text) in files {
        if path == ROOT_FILE {
            continue;
        }
        let (dir, file) = match path.rsplit_once('/') {
            Some((d, f)) => (d.to_string(), f),
            None => (String::new(), path.as_str()),
        };
        if !dir.is_empty() {
            let mut cur = dir.as_str();
            while !cur.is_empty() {
                non_empty_dirs.insert(cur.to_string());
                cur = cur.rsplit_once('/').map(|(parent, _)| parent).unwrap_or("");
            }
        }
        if file == FOLDER_FILE {
            let doc = yaml::parse_folder(path, text)?;
            if !seen_item_ids.insert(doc.id.as_str().to_string()) {
                return Err(DirFormatError::DuplicateId { id: doc.id.to_string() });
            }
            folder_docs.insert(dir, doc);
        } else {
            let doc = yaml::parse_api(path, text)?;
            if !seen_item_ids.insert(doc.id.as_str().to_string()) {
                return Err(DirFormatError::DuplicateId { id: doc.id.to_string() });
            }
            let api = yaml::doc_to_api(collection_id, doc);
            dir_api_ids.entry(dir).or_default().push(api.id.clone());
            apis.push(api);
        }
    }

    for dir in &non_empty_dirs {
        if !folder_docs.contains_key(dir) {
            return Err(DirFormatError::MissingFolderMeta { path: dir.clone() });
        }
    }

    let mut child_dirs_of: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for dir in folder_docs.keys() {
        let parent = dir.rsplit_once('/').map(|(p, _)| p.to_string()).unwrap_or_default();
        child_dirs_of.entry(parent).or_default().push(dir.clone());
    }

    let top_present: Vec<ItemId> = child_dirs_of
        .get("")
        .into_iter()
        .flatten()
        .filter_map(|dir| folder_docs.get(dir).map(|doc| doc.id.clone()))
        .chain(dir_api_ids.get("").into_iter().flatten().cloned())
        .collect();
    let top_order = ordered_level(root_order, top_present);

    let mut folders = Vec::with_capacity(folder_docs.len());
    for (dir, doc) in &folder_docs {
        let present: Vec<ItemId> = child_dirs_of
            .get(dir)
            .into_iter()
            .flatten()
            .filter_map(|sub| folder_docs.get(sub).map(|child| child.id.clone()))
            .chain(dir_api_ids.get(dir).into_iter().flatten().cloned())
            .collect();
        let children = ordered_level(&doc.order, present);
        folders.push(yaml::doc_to_folder(
            collection_id,
            FolderDocRef::clone_doc(doc),
            children,
        ));
    }
    folders.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
    apis.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));

    Ok(ParsedTree {
        folders,
        apis,
        top_order,
    })
}

struct FolderDocRef;
impl FolderDocRef {
    fn clone_doc(doc: &yaml::FolderDoc) -> yaml::FolderDoc {
        yaml::FolderDoc {
            id: doc.id.clone(),
            name: doc.name.clone(),
            description: doc.description.clone(),
            auth: doc.auth.clone(),
            headers: doc.headers.clone(),
            variables: doc.variables.clone(),
            source: doc.source.clone(),
            source_auto_sync_minutes: doc.source_auto_sync_minutes,
            pre_request_script: doc.pre_request_script.clone(),
            post_response_script: doc.post_response_script.clone(),
            shared_script: doc.shared_script.clone(),
            order: doc.order.clone(),
        }
    }
}

fn ordered_level(declared: &[ItemId], present: Vec<ItemId>) -> Vec<ItemId> {
    let mut present_set: HashSet<ItemId> = present.into_iter().collect();
    let mut ordered = Vec::new();
    for id in declared {
        if present_set.remove(id) {
            ordered.push(id.clone());
        }
    }
    let mut rest: Vec<ItemId> = present_set.into_iter().collect();
    rest.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    ordered.extend(rest);
    ordered
}

fn clean_and_strip_prefix(files: &[(String, String)]) -> Result<Vec<(String, String)>, DirFormatError> {
    let mut out = Vec::new();
    for (raw_path, content) in files {
        let normalized = raw_path.replace('\\', "/");
        let trimmed = normalized.trim_start_matches("./").trim_start_matches('/');
        if trimmed.is_empty() {
            continue;
        }
        let segments: Vec<&str> = trimmed.split('/').collect();
        if segments.contains(&"..") {
            return Err(DirFormatError::UnsafePath { path: raw_path.clone() });
        }
        if segments.iter().any(|seg| seg.starts_with('.') || *seg == "__MACOSX") {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if !lower.ends_with(".yaml") && !lower.ends_with(".yml") {
            continue;
        }
        out.push((trimmed.to_string(), content.clone()));
    }

    if !out.iter().any(|(path, _)| path == ROOT_FILE) {
        let nested_roots: Vec<&str> = out
            .iter()
            .filter_map(|(path, _)| path.strip_suffix(&format!("/{ROOT_FILE}")))
            .filter(|prefix| !prefix.contains('/'))
            .collect();
        if nested_roots.len() == 1 {
            let prefix = format!("{}/", nested_roots[0]);
            out = out
                .into_iter()
                .filter_map(|(path, content)| path.strip_prefix(&prefix).map(|rel| (rel.to_string(), content)))
                .collect();
        }
    }

    Ok(out)
}

/// Regenerates all folder, API, environment, and variable ULIDs in `config` while
/// updating every internal reference (used when importing into another or new project).
pub fn remap_ids(config: &ProjectConfig, mut next_id: impl FnMut() -> String) -> ProjectConfig {
    let mut item_map: HashMap<ItemId, ItemId> = HashMap::new();
    for folder in &config.folders {
        item_map.insert(folder.id.clone(), ItemId::new(next_id()));
    }
    for api in &config.apis {
        item_map.insert(api.id.clone(), ItemId::new(next_id()));
    }
    let env_map: HashMap<EnvironmentId, EnvironmentId> = config
        .environments
        .iter()
        .map(|e| (e.id.clone(), EnvironmentId::new(next_id())))
        .collect();
    let var_map: HashMap<VariableId, VariableId> = config
        .variables
        .iter()
        .map(|v| (v.id.clone(), VariableId::new(next_id())))
        .collect();

    let map_item = |id: &ItemId| item_map.get(id).cloned().unwrap_or_else(|| id.clone());
    let folders = config
        .folders
        .iter()
        .map(|f| Folder {
            id: map_item(&f.id),
            children: f.children.iter().map(map_item).collect(),
            ..f.clone()
        })
        .collect();
    let apis = config
        .apis
        .iter()
        .map(|a| ApiSetting {
            id: map_item(&a.id),
            ..a.clone()
        })
        .collect();
    let top_order = config.top_order.iter().map(map_item).collect();
    let environments = config
        .environments
        .iter()
        .map(|e| Environment {
            id: env_map.get(&e.id).cloned().unwrap_or_else(|| e.id.clone()),
            ..e.clone()
        })
        .collect();
    let variables = config
        .variables
        .iter()
        .map(|v| Variable {
            id: var_map.get(&v.id).cloned().unwrap_or_else(|| v.id.clone()),
            environment: v
                .environment
                .as_ref()
                .map(|id| env_map.get(id).cloned().unwrap_or_else(|| id.clone())),
            ..v.clone()
        })
        .collect();
    let settings = ProjectSettings {
        auth: config.settings.auth.clone(),
        secret_variables: config
            .settings
            .secret_variables
            .iter()
            .map(|id| var_map.get(id).cloned().unwrap_or_else(|| id.clone()))
            .collect(),
        source: config
            .settings
            .source
            .as_ref()
            .map(|source| crate::model::ImportSource {
                url: source.url.clone(),
                folder: source.folder.as_ref().map(map_item),
                auto_sync_minutes: source.auto_sync_minutes,
            }),
        protected_environments: config
            .settings
            .protected_environments
            .iter()
            .map(|id| env_map.get(id).cloned().unwrap_or_else(|| id.clone()))
            .collect(),
        environment_colors: config
            .settings
            .environment_colors
            .iter()
            .map(|(id, color)| (env_map.get(id).cloned().unwrap_or_else(|| id.clone()), *color))
            .collect(),
        public_docs: config.settings.public_docs,
        restrict_delete_to_managers: config.settings.restrict_delete_to_managers,
        require_review_for_editors: config.settings.require_review_for_editors,
        pre_request_script: config.settings.pre_request_script.clone(),
        post_response_script: config.settings.post_response_script.clone(),
        shared_script: config.settings.shared_script.clone(),
        host_mappings: config.settings.host_mappings.clone(),
        run_plans: config
            .settings
            .run_plans
            .iter()
            .map(|plan| crate::run_plan::RunPlan {
                id: next_id(),
                steps: plan
                    .steps
                    .iter()
                    .map(|step| crate::run_plan::RunPlanStep {
                        id: next_id(),
                        api: map_item(&step.api),
                        ..step.clone()
                    })
                    .collect(),
                ..plan.clone()
            })
            .collect(),
        schemas: config.settings.schemas.clone(),
    };

    ProjectConfig {
        name: config.name.clone(),
        description: config.description.clone(),
        folders,
        apis,
        top_order,
        variables,
        settings,
        environments,
    }
}
