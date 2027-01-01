//! Shared OpenAPI / import source bundle merging onto a [`ProjectConfig`].
//!
//! Used by both server-side scheduled source sync on `cyberapi-bridge` and
//! client-side source sync helpers so merging follows the exact same rules
//! without mutating storage when upstream has no actual changes.

use cyberapi_core::import::{ImportBundle, merge};
use cyberapi_core::model::{Collection, FolderSettings, ProjectSettings, VariableCategory};
use cyberapi_core::sync::ProjectConfig;
use cyberapi_core::tree::TreeData;
use cyberapi_core::{CollectionId, EnvironmentId, ItemId};
use cyberapi_store::{MemoryStore, NewVariable, Storage, StoreError};

/// Result of merging a fetched [`ImportBundle`] into a project snapshot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceSyncMerge {
    /// Updated full configuration when anything changed; `None` when the
    /// project already matched upstream (so callers skip DB writes and do not
    /// bump the project revision).
    pub config: Option<ProjectConfig>,
    /// Number of newly added APIs.
    pub added: usize,
    /// Number of existing APIs whose request or name changed.
    pub updated: usize,
}

/// Merges `bundle` onto `config` for either the project-level source
/// (`folder == None`) or a folder-level source (`folder == Some(folder_id)`).
pub async fn merge_source_bundle(
    collection: &Collection,
    config: ProjectConfig,
    folder: Option<&ItemId>,
    bundle: ImportBundle,
) -> Result<SourceSyncMerge, StoreError> {
    if folder.is_some_and(|id| !config.folders.iter().any(|found| &found.id == id)) {
        return Ok(SourceSyncMerge::default());
    }

    let mem = MemoryStore::new();
    mem.hold(collection.clone(), config.clone())?;
    let storage = mem.storage();
    let data = storage.tree().load(collection.id.clone()).await?;

    let merge = match folder {
        Some(folder_id) => merge::merge_folder(&data, folder_id, &bundle.items, true),
        None => {
            let project_folder = data
                .settings
                .source
                .as_ref()
                .and_then(|source| source.folder.as_ref())
                .filter(|folder_id| data.folders.iter().any(|known| &known.id == *folder_id))
                .cloned();
            merge::merge(&data, project_folder.as_ref(), &bundle.items, true)
        }
    };

    let (added_apis, added_folders) = merge.added();
    let changed_apis = merge.changed();
    let meta_changes = has_metadata_changes(&config, folder, &bundle);
    if added_apis == 0 && added_folders == 0 && changed_apis == 0 && !meta_changes {
        return Ok(SourceSyncMerge::default());
    }

    let updated_settings = apply_bundle_settings(&storage, &collection.id, &data, folder, &bundle).await?;
    for (id, request) in merge.updates {
        storage.tree().save_request(collection.id.clone(), id, request).await?;
    }
    for (id, name) in merge.renames {
        storage.tree().rename(collection.id.clone(), id, name).await?;
    }
    for (place, items) in merge.additions {
        storage.tree().import(collection.id.clone(), place, items).await?;
    }
    if folder.is_none() {
        apply_bundle_environments(&storage, &collection.id, updated_settings, &bundle).await?;
    }

    Ok(SourceSyncMerge {
        config: Some(mem.project(&collection.id)?),
        added: added_apis,
        updated: changed_apis,
    })
}

fn non_empty_diff(incoming: &str, current: &str) -> bool {
    !incoming.trim().is_empty() && incoming != current
}

fn has_metadata_changes(config: &ProjectConfig, folder: Option<&ItemId>, bundle: &ImportBundle) -> bool {
    let has_schema_changes = bundle
        .schemas
        .iter()
        .any(|(name, incoming)| config.settings.schemas.get(name) != Some(incoming));
    if let Some(folder_id) = folder {
        let Some(found) = config.folders.iter().find(|f| &f.id == folder_id) else {
            return false;
        };
        return has_schema_changes
            || non_empty_diff(&bundle.pre_request_script, &found.settings.pre_request_script)
            || non_empty_diff(&bundle.post_response_script, &found.settings.post_response_script)
            || non_empty_diff(&bundle.shared_script, &found.settings.shared_script);
    }

    if has_schema_changes || (bundle.auth.signs() && !config.settings.auth.signs()) {
        return true;
    }
    if non_empty_diff(&bundle.pre_request_script, &config.settings.pre_request_script)
        || non_empty_diff(&bundle.post_response_script, &config.settings.post_response_script)
        || non_empty_diff(&bundle.shared_script, &config.settings.shared_script)
    {
        return true;
    }
    let has_new_root_var = bundle.environment.iter().any(|(name, value)| {
        (!name.trim().is_empty() || !value.trim().is_empty())
            && !config.variables.iter().any(|var| {
                var.category == VariableCategory::Environment && var.environment.is_none() && var.name == *name
            })
    });
    if has_new_root_var {
        return true;
    }
    bundle.environments.iter().any(|env| {
        let trimmed = env.name.trim();
        if trimmed.is_empty() {
            return false;
        }
        let Some(existing) = config
            .environments
            .iter()
            .find(|known| known.name.eq_ignore_ascii_case(trimmed))
        else {
            return true;
        };
        let has_new_env_var = env.variables.iter().any(|(name, value)| {
            (!name.trim().is_empty() || !value.trim().is_empty())
                && !config.variables.iter().any(|var| {
                    var.category == VariableCategory::Environment
                        && var.environment.as_ref() == Some(&existing.id)
                        && var.name == *name
                })
        });
        has_new_env_var
            || (env.color.is_some() && !config.settings.environment_colors.contains_key(&existing.id))
            || (env.protected && !config.settings.protected_environments.contains(&existing.id))
    })
}

async fn apply_bundle_settings(
    storage: &Storage,
    collection: &CollectionId,
    data: &TreeData,
    folder: Option<&ItemId>,
    bundle: &ImportBundle,
) -> Result<ProjectSettings, StoreError> {
    if let Some(folder_id) = folder {
        if let Some(found) = data.folders.iter().find(|f| &f.id == folder_id) {
            let mut settings = FolderSettings {
                ..found.settings.clone()
            };
            let mut dirty = false;
            if non_empty_diff(&bundle.pre_request_script, &settings.pre_request_script) {
                settings.pre_request_script = bundle.pre_request_script.clone();
                dirty = true;
            }
            if non_empty_diff(&bundle.post_response_script, &settings.post_response_script) {
                settings.post_response_script = bundle.post_response_script.clone();
                dirty = true;
            }
            if non_empty_diff(&bundle.shared_script, &settings.shared_script) {
                settings.shared_script = bundle.shared_script.clone();
                dirty = true;
            }
            if dirty {
                storage
                    .tree()
                    .set_folder_settings(collection.clone(), folder_id.clone(), settings)
                    .await?;
            }
        }
        let mut settings = data.settings.clone();
        let mut schemas_dirty = false;
        for (name, schema) in &bundle.schemas {
            if settings.schemas.get(name) != Some(schema) {
                settings.schemas.insert(name.clone(), schema.clone());
                schemas_dirty = true;
            }
        }
        if schemas_dirty {
            storage
                .tree()
                .set_project_settings(collection.clone(), settings.clone())
                .await?;
        }
        return Ok(settings);
    }

    let mut settings = data.settings.clone();
    let mut dirty = false;
    for (name, schema) in &bundle.schemas {
        if settings.schemas.get(name) != Some(schema) {
            settings.schemas.insert(name.clone(), schema.clone());
            dirty = true;
        }
    }
    if bundle.auth.signs() && !settings.auth.signs() {
        settings.auth = bundle.auth.clone();
        dirty = true;
    }
    if non_empty_diff(&bundle.pre_request_script, &settings.pre_request_script) {
        settings.pre_request_script = bundle.pre_request_script.clone();
        dirty = true;
    }
    if non_empty_diff(&bundle.post_response_script, &settings.post_response_script) {
        settings.post_response_script = bundle.post_response_script.clone();
        dirty = true;
    }
    if non_empty_diff(&bundle.shared_script, &settings.shared_script) {
        settings.shared_script = bundle.shared_script.clone();
        dirty = true;
    }
    if dirty {
        storage
            .tree()
            .set_project_settings(collection.clone(), settings.clone())
            .await?;
    }
    Ok(settings)
}

async fn apply_bundle_environments(
    storage: &Storage,
    collection: &CollectionId,
    mut settings: ProjectSettings,
    bundle: &ImportBundle,
) -> Result<(), StoreError> {
    let existing_vars = storage
        .variables()
        .list(collection.clone(), VariableCategory::Environment)
        .await?;
    for (name, value) in &bundle.environment {
        if (!name.trim().is_empty() || !value.trim().is_empty())
            && !existing_vars.iter().any(|v| v.environment.is_none() && v.name == *name)
        {
            storage
                .variables()
                .create(NewVariable {
                    collection: collection.clone(),
                    category: VariableCategory::Environment,
                    environment: None,
                    name: name.clone(),
                    value: value.clone(),
                    enabled: true,
                })
                .await?;
        }
    }

    let existing_envs = storage.variables().environments(collection.clone()).await?;
    let mut imported_meta: Vec<(EnvironmentId, Option<_>, bool)> = Vec::new();
    for imported_env in &bundle.environments {
        let name = imported_env.name.trim();
        if name.is_empty() {
            continue;
        }
        let env_id = if let Some(existing) = existing_envs.iter().find(|e| e.name.eq_ignore_ascii_case(name)) {
            existing.id.clone()
        } else {
            storage
                .variables()
                .create_environment(collection.clone(), name.to_string())
                .await?
                .id
        };
        for (var_name, value) in &imported_env.variables {
            let exists = existing_vars
                .iter()
                .any(|v| v.environment.as_ref() == Some(&env_id) && v.name == *var_name);
            if (!var_name.trim().is_empty() || !value.trim().is_empty()) && !exists {
                storage
                    .variables()
                    .create(NewVariable {
                        collection: collection.clone(),
                        category: VariableCategory::Environment,
                        environment: Some(env_id.clone()),
                        name: var_name.clone(),
                        value: value.clone(),
                        enabled: true,
                    })
                    .await?;
            }
        }
        imported_meta.push((env_id, imported_env.color, imported_env.protected));
    }

    let mut settings_changed = false;
    for (id, color, protected) in imported_meta {
        if let Some(color) = color
            && !settings.environment_colors.contains_key(&id)
        {
            settings.environment_colors.insert(id.clone(), color);
            settings_changed = true;
        }
        if protected && !settings.protected_environments.contains(&id) {
            settings.protected_environments.push(id);
            settings_changed = true;
        }
    }
    if settings_changed {
        storage
            .tree()
            .set_project_settings(collection.clone(), settings)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_core::auth::Auth;
    use cyberapi_core::import;
    use cyberapi_core::model::{Folder, HttpMethod, ImportSource, KvParam};

    fn test_collection() -> Collection {
        Collection {
            id: CollectionId::new("01JCOLLECTION0000000000001"),
            name: "Shop".into(),
            description: String::new(),
            revision: 1,
            ..Default::default()
        }
    }

    #[test]
    fn initial_sync_adds_endpoints_and_repeat_sync_is_noop() {
        pollster::block_on(async {
            let collection = test_collection();
            let config = ProjectConfig {
                name: collection.name.clone(),
                settings: ProjectSettings {
                    source: Some(ImportSource {
                        url: "https://api.test/openapi.json".into(),
                        folder: None,
                        auto_sync_minutes: Some(15),
                    }),
                    ..Default::default()
                },
                ..Default::default()
            };
            let spec = r#"{
                "openapi": "3.0.3",
                "info": { "title": "Shop", "version": "1.0" },
                "paths": {
                    "/items": {
                        "get": {
                            "summary": "List items",
                            "parameters": [{ "name": "limit", "in": "query", "schema": { "type": "integer" } }]
                        }
                    }
                }
            }"#;
            let bundle = import::parse(spec).expect("parse openapi");

            let first = merge_source_bundle(&collection, config, None, bundle.clone())
                .await
                .expect("first merge");
            assert_eq!(first.added, 1);
            assert_eq!(first.updated, 0);
            let merged_config = first.config.expect("should produce updated config");
            assert_eq!(merged_config.apis.len(), 1);
            assert_eq!(
                merged_config.settings.source.as_ref().and_then(|s| s.auto_sync_minutes),
                Some(15)
            );

            // Second merge with identical spec must be a complete no-op (`config: None`).
            let second = merge_source_bundle(&collection, merged_config, None, bundle)
                .await
                .expect("second merge");
            assert_eq!(second, SourceSyncMerge::default());
        });
    }

    #[test]
    fn update_preserves_reader_param_values_and_auth_secrets() {
        pollster::block_on(async {
            let collection = test_collection();
            let initial_spec = r#"{
                "openapi": "3.0.3",
                "info": { "title": "Shop", "version": "1.0" },
                "paths": {
                    "/items": {
                        "get": {
                            "summary": "List items",
                            "parameters": [{ "name": "limit", "in": "query", "schema": { "type": "integer" } }]
                        }
                    }
                }
            }"#;
            let initial_bundle = import::parse(initial_spec).expect("initial parse");
            let mut config = merge_source_bundle(&collection, ProjectConfig::default(), None, initial_bundle)
                .await
                .expect("initial")
                .config
                .expect("config");

            // Reader fills in a query parameter value and bearer token.
            config.apis[0].request.query[0].value = "42".into();
            config.apis[0].request.auth = Auth::Bearer {
                token: "my-secret-token".into(),
            };

            let updated_spec = r#"{
                "openapi": "3.0.3",
                "info": { "title": "Shop", "version": "2.0" },
                "paths": {
                    "/items": {
                        "get": {
                            "summary": "List all items",
                            "description": "Updated docs",
                            "security": [{ "bearerAuth": [] }],
                            "parameters": [
                                { "name": "limit", "in": "query", "schema": { "type": "integer" } },
                                { "name": "cursor", "in": "query", "schema": { "type": "string" } }
                            ]
                        }
                    },
                    "/orders": {
                        "post": { "summary": "Create order" }
                    }
                },
                "components": {
                    "securitySchemes": {
                        "bearerAuth": { "type": "http", "scheme": "bearer" }
                    }
                }
            }"#;
            let updated_bundle = import::parse(updated_spec).expect("updated parse");
            let merged = merge_source_bundle(&collection, config, None, updated_bundle)
                .await
                .expect("update merge");
            assert_eq!(merged.added, 1);
            assert_eq!(merged.updated, 1);
            let next = merged.config.expect("updated config");
            assert_eq!(next.apis.len(), 2);

            let items = next
                .apis
                .iter()
                .find(|a| a.request.method == HttpMethod::Get)
                .expect("items api");
            assert_eq!(items.name, "List all items");
            assert_eq!(items.request.description, "Updated docs");
            assert_eq!(
                items.request.query,
                vec![
                    KvParam {
                        key: "limit".into(),
                        value: "42".into(),
                        enabled: true,
                        schema_type: "integer".into(),
                        required: Some(false),
                        ..Default::default()
                    },
                    KvParam {
                        key: "cursor".into(),
                        value: String::new(),
                        enabled: true,
                        schema_type: "string".into(),
                        required: Some(false),
                        ..Default::default()
                    },
                ]
            );
            assert_eq!(
                items.request.auth,
                Auth::Bearer {
                    token: "my-secret-token".into()
                }
            );
        });
    }

    #[test]
    fn folder_scoped_sync_only_touches_target_folder() {
        pollster::block_on(async {
            let collection = test_collection();
            let folder_id = ItemId::new("01JFOLDER00000000000000001");
            let other_id = ItemId::new("01JFOLDER00000000000000002");
            let config = ProjectConfig {
                name: collection.name.clone(),
                folders: vec![
                    Folder {
                        id: folder_id.clone(),
                        collection: collection.id.clone(),
                        name: "Users".into(),
                        children: Vec::new(),
                        settings: FolderSettings {
                            source: Some("https://users.test/openapi.json".into()),
                            source_auto_sync_minutes: Some(30),
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    Folder {
                        id: other_id.clone(),
                        collection: collection.id.clone(),
                        name: "Billing".into(),
                        children: Vec::new(),
                        ..Default::default()
                    },
                ],
                top_order: vec![folder_id.clone(), other_id.clone()],
                ..Default::default()
            };
            let spec = r#"{
                "openapi": "3.0.3",
                "info": { "title": "Users", "version": "1.0" },
                "paths": {
                    "/users": { "get": { "summary": "List users" } }
                }
            }"#;
            let bundle = import::parse(spec).expect("parse");

            let merged = merge_source_bundle(&collection, config, Some(&folder_id), bundle)
                .await
                .expect("folder merge");
            assert_eq!(merged.added, 1);
            let next = merged.config.expect("updated config");
            let users_folder = next.folders.iter().find(|f| f.id == folder_id).expect("users");
            assert_eq!(users_folder.children.len(), 1);
            assert_eq!(users_folder.settings.source_auto_sync_minutes, Some(30));
            let billing_folder = next.folders.iter().find(|f| f.id == other_id).expect("billing");
            assert!(billing_folder.children.is_empty());
        });
    }

    #[test]
    fn source_sync_imports_and_updates_shared_component_schemas() {
        pollster::block_on(async {
            let collection = test_collection();
            let config = ProjectConfig {
                name: collection.name.clone(),
                settings: ProjectSettings {
                    source: Some(ImportSource {
                        url: "https://api.test/openapi.json".into(),
                        folder: None,
                        auto_sync_minutes: None,
                    }),
                    ..Default::default()
                },
                ..Default::default()
            };
            let spec_v1 = r##"{
                "openapi": "3.0.3",
                "info": { "title": "Shop", "version": "1.0" },
                "components": {
                    "schemas": {
                        "User": {
                            "type": "object",
                            "description": "User v1",
                            "properties": { "id": { "type": "string" } }
                        }
                    }
                },
                "paths": {}
            }"##;
            let bundle_v1 = import::parse(spec_v1).expect("parse v1");
            let first = merge_source_bundle(&collection, config, None, bundle_v1.clone())
                .await
                .expect("first sync");
            let merged_v1 = first.config.expect("should apply schemas");
            assert_eq!(merged_v1.settings.schemas["User"].description, "User v1");

            let noop = merge_source_bundle(&collection, merged_v1.clone(), None, bundle_v1)
                .await
                .expect("repeat sync");
            assert_eq!(noop, SourceSyncMerge::default());

            let spec_v2 = r##"{
                "openapi": "3.0.3",
                "info": { "title": "Shop", "version": "2.0" },
                "components": {
                    "schemas": {
                        "User": {
                            "type": "object",
                            "description": "User v2",
                            "properties": { "id": { "type": "string" }, "email": { "type": "string" } }
                        }
                    }
                },
                "paths": {}
            }"##;
            let bundle_v2 = import::parse(spec_v2).expect("parse v2");
            let second = merge_source_bundle(&collection, merged_v1, None, bundle_v2)
                .await
                .expect("second sync");
            let merged_v2 = second.config.expect("should update schemas");
            assert_eq!(merged_v2.settings.schemas["User"].description, "User v2");
            assert!(merged_v2.settings.schemas["User"].schema.contains("email"));
        });
    }
}
