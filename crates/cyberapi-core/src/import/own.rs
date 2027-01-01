//! CyberAPI's own export (F10.3 / M11): a JSON array of folder and API
//! records as the old app held them — a folder's `children` comma-separated,
//! an API's request a JSON string in `setting`. Both apps read what the
//! other writes; a folder's settings (#66) are this app's alone, in
//! `settings`, which the old app passes over.

use super::{ImportBundle, ImportEnvironment, ImportItem};
use crate::ItemId;
use crate::auth::Auth;
use crate::model::{ApiSetting, Environment, Folder, FolderSettings, HttpRequest, Variable, VariableCategory, legacy};
use crate::tree::TreeData;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProjectExport {
    #[serde(default)]
    cyberapi: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Auth::is_inherit")]
    auth: Auth,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pre_request_script: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    post_response_script: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    shared_script: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    run_plans: Vec<crate::run_plan::RunPlan>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    schemas: std::collections::BTreeMap<String, crate::schemas::SharedSchema>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    environment: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    environments: Vec<ImportEnvironment>,
    #[serde(default)]
    records: Vec<Record>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    id: String,
    #[serde(default)]
    collection: String,
    #[serde(default)]
    name: String,
    /// `http` for an API; a folder has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    setting: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    children: Option<String>,
    /// A folder's, when it sets something.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    settings: Option<FolderSettings>,
    #[serde(default)]
    created_at: String,
    #[serde(default)]
    updated_at: String,
}

/// The text form, for a file or the clipboard.
pub fn parse_own(text: &str) -> Option<ImportBundle> {
    serde_json::from_str::<Value>(text).ok().map(|json| parse_value(&json))
}

/// One record, an array of them, or a [`ProjectExport`] envelope carrying
/// project auth and environments. The top level is what no folder lists; a
/// folder's children keep its order; what lists itself, or loops, is cut.
pub(super) fn parse_value(json: &Value) -> ImportBundle {
    if let Value::Object(map) = json
        && (map.contains_key("cyberapi") || map.get("records").is_some_and(Value::is_array))
        && let Ok(exported) = serde_json::from_value::<ProjectExport>(json.clone())
    {
        return ImportBundle {
            items: bundle_items(&exported.records),
            environment: exported.environment,
            name: exported.name.filter(|name| !name.trim().is_empty()),
            auth: exported.auth,
            pre_request_script: exported.pre_request_script,
            post_response_script: exported.post_response_script,
            shared_script: exported.shared_script,
            run_plans: exported.run_plans,
            schemas: exported.schemas,
            environments: exported.environments,
            ..Default::default()
        };
    }
    let values: Vec<&Value> = match json {
        Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };
    let records: Vec<Record> = values
        .into_iter()
        .filter_map(|value| serde_json::from_value(value.clone()).ok())
        .collect();
    ImportBundle {
        items: bundle_items(&records),
        ..Default::default()
    }
}

fn bundle_items(records: &[Record]) -> Vec<ImportItem> {
    let by_id: HashMap<&str, &Record> = records.iter().map(|record| (record.id.as_str(), record)).collect();
    let children_of = |record: &Record| -> Vec<ItemId> {
        record
            .children
            .as_deref()
            .map(legacy::parse_id_list)
            .unwrap_or_default()
    };
    let listed: HashSet<ItemId> = records
        .iter()
        .filter(|record| record.category.as_deref() != Some("http"))
        .flat_map(children_of)
        .collect();

    fn build(
        record: &Record,
        by_id: &HashMap<&str, &Record>,
        children_of: &dyn Fn(&Record) -> Vec<ItemId>,
        visiting: &mut HashSet<String>,
    ) -> Option<ImportItem> {
        if record.category.as_deref() == Some("http") {
            return Some(ImportItem::Api {
                name: record.name.clone(),
                request: Box::new(HttpRequest::from_json_lenient(
                    record.setting.as_deref().unwrap_or("{}"),
                )),
            });
        }
        if !visiting.insert(record.id.clone()) {
            return None;
        }
        let children = children_of(record)
            .iter()
            .filter_map(|id| by_id.get(id.as_str()))
            .filter_map(|child| build(child, by_id, children_of, visiting))
            .collect();
        visiting.remove(&record.id);
        Some(ImportItem::Folder {
            name: record.name.clone(),
            children,
            settings: record.settings.clone().unwrap_or_default(),
        })
    }

    let mut visiting = HashSet::new();
    records
        .iter()
        .filter(|record| !listed.contains(&ItemId::new(record.id.as_str())))
        .filter_map(|record| build(record, &by_id, &children_of, &mut visiting))
        .collect()
}

/// A4: the tree an export holds, with the ids it was written with — a
/// `get` names an API by its id — for a run outside the app. The top level
/// is what no folder lists, in the file's order; a folder lists only what
/// the file has.
pub fn tree_data(json: &Value) -> TreeData {
    let values: Vec<&Value> = match json {
        Value::Array(items) => items.iter().collect(),
        Value::Object(map) if map.contains_key("cyberapi") || map.get("records").is_some_and(Value::is_array) => map
            .get("records")
            .and_then(Value::as_array)
            .map(|items| items.iter().collect())
            .unwrap_or_default(),
        other => vec![other],
    };
    let records: Vec<Record> = values
        .into_iter()
        .filter_map(|value| serde_json::from_value(value.clone()).ok())
        .collect();
    let ids: HashSet<&str> = records.iter().map(|record| record.id.as_str()).collect();
    let mut data = TreeData::default();
    for record in &records {
        let id = ItemId::new(record.id.as_str());
        if record.category.as_deref() == Some("http") {
            data.apis.push(ApiSetting {
                id,
                name: record.name.clone(),
                request: HttpRequest::from_json_lenient(record.setting.as_deref().unwrap_or("{}")),
                ..Default::default()
            });
        } else {
            data.folders.push(Folder {
                id,
                collection: Default::default(),
                name: record.name.clone(),
                children: record
                    .children
                    .as_deref()
                    .map(legacy::parse_id_list)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|child| ids.contains(child.as_str()))
                    .collect(),
                settings: record.settings.clone().unwrap_or_default(),
                created_at: Default::default(),
                updated_at: Default::default(),
            });
        }
    }
    let listed: HashSet<ItemId> = data.folders.iter().flat_map(|folder| folder.children.clone()).collect();
    data.top_order = records
        .iter()
        .map(|record| ItemId::new(record.id.as_str()))
        .filter(|id| !listed.contains(id))
        .collect();
    data
}

fn folder_record_masked(folder: &Folder) -> Record {
    let mut settings = folder.settings.clone();
    settings.auth = settings.auth.mask_private_key_for_export();
    Record {
        id: folder.id.to_string(),
        collection: folder.collection.to_string(),
        name: folder.name.clone(),
        category: None,
        setting: None,
        children: Some(folder.children.iter().map(ItemId::as_str).collect::<Vec<_>>().join(",")),
        settings: (!settings.is_empty()).then_some(settings),
        created_at: folder.created_at.to_rfc3339(),
        updated_at: folder.updated_at.to_rfc3339(),
    }
}

fn api_record_with(api: &ApiSetting, mask_private_key: bool) -> Record {
    let setting = if mask_private_key {
        let mut req = api.request.clone();
        req.auth = req.auth.mask_private_key_for_export();
        req.to_json()
    } else {
        api.request.to_json()
    };
    Record {
        id: api.id.to_string(),
        collection: api.collection.to_string(),
        name: api.name.clone(),
        category: Some("http".into()),
        setting: Some(setting),
        children: None,
        settings: None,
        created_at: api.created_at.to_rfc3339(),
        updated_at: api.updated_at.to_rfc3339(),
    }
}

fn pretty(records: &impl Serialize) -> String {
    // Plain records serialize.
    crate::format::json(records)
}

/// F3.9: one API as its record, for the clipboard; importing the text adds
/// the API back.
pub fn api_config(api: &ApiSetting) -> String {
    pretty(&api_record_with(api, false))
}

/// F11.1 / F11.2: the whole project, or one folder with everything under it
/// — its folders too, so the hierarchy comes back on import (#6). Folders
/// first, then APIs, indented by four spaces as before.
pub fn export(data: &TreeData, folder: Option<&ItemId>) -> String {
    let folders: Vec<&Folder> = match folder {
        None => data.folders.iter().collect(),
        Some(root) => {
            let mut inside: Vec<&ItemId> = vec![root];
            let mut found = Vec::new();
            while let Some(id) = inside.pop() {
                if let Some(folder) = data.folders.iter().find(|folder| &folder.id == id)
                    && !found.iter().any(|seen: &&Folder| seen.id == folder.id)
                {
                    found.push(folder);
                    inside.extend(folder.children.iter());
                }
            }
            // In store order, like the whole project.
            data.folders
                .iter()
                .filter(|folder| found.iter().any(|seen| seen.id == folder.id))
                .collect()
        }
    };
    let apis: Vec<&ApiSetting> = match folder {
        None => data.apis.iter().collect(),
        Some(_) => data
            .apis
            .iter()
            .filter(|api| folders.iter().any(|folder| folder.children.contains(&api.id)))
            .collect(),
    };
    let records: Vec<Record> = folders
        .into_iter()
        .map(folder_record_masked)
        .chain(apis.into_iter().map(|api| api_record_with(api, true)))
        .collect();
    pretty(&records)
}

/// F11.1 / R4: exports the whole project, keeping project auth, shared and
/// named environment variables (with secrets masked), and environment colors /
/// production flags when present; falls back to the plain record array when
/// none of that project metadata is set.
pub fn export_project(data: &TreeData, name: &str, variables: &[Variable], environments: &[Environment]) -> String {
    let secrets = &data.settings.secret_variables;
    let shown_value = |variable: &Variable| -> String {
        if secrets.contains(&variable.id) {
            String::new()
        } else {
            variable.value.clone()
        }
    };
    let shared: Vec<(String, String)> = variables
        .iter()
        .filter(|variable| {
            variable.category == VariableCategory::Environment && variable.environment.is_none() && variable.enabled
        })
        .map(|variable| (variable.name.clone(), shown_value(variable)))
        .collect();
    let named: Vec<ImportEnvironment> = environments
        .iter()
        .map(|environment| ImportEnvironment {
            name: environment.name.clone(),
            variables: variables
                .iter()
                .filter(|variable| {
                    variable.category == VariableCategory::Environment
                        && variable.environment.as_ref() == Some(&environment.id)
                        && variable.enabled
                })
                .map(|variable| (variable.name.clone(), shown_value(variable)))
                .collect(),
            color: data.settings.environment_colors.get(&environment.id).copied(),
            protected: data.settings.protects(Some(&environment.id)),
        })
        .collect();
    let trimmed_name = name.trim();
    let records: Vec<Record> = data
        .folders
        .iter()
        .map(folder_record_masked)
        .chain(data.apis.iter().map(|api| api_record_with(api, true)))
        .collect();
    if data.settings.auth.is_inherit()
        && data.settings.pre_request_script.trim().is_empty()
        && data.settings.post_response_script.trim().is_empty()
        && data.settings.shared_script.trim().is_empty()
        && shared.is_empty()
        && named.is_empty()
        && data.settings.environment_colors.is_empty()
        && data.settings.protected_environments.is_empty()
        && data.settings.run_plans.is_empty()
        && data.settings.schemas.is_empty()
    {
        return pretty(&records);
    }
    pretty(&ProjectExport {
        cyberapi: crate::version::MODEL,
        name: (!trimmed_name.is_empty()).then(|| trimmed_name.to_string()),
        auth: data.settings.auth.mask_private_key_for_export(),
        pre_request_script: data.settings.pre_request_script.clone(),
        post_response_script: data.settings.post_response_script.clone(),
        shared_script: data.settings.shared_script.clone(),
        run_plans: data.settings.run_plans.clone(),
        schemas: data.settings.schemas.clone(),
        environment: shared,
        environments: named,
        records,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::HttpMethod;
    use crate::{CollectionId, Timestamp};
    use pretty_assertions::assert_eq;

    fn folder(id: &str, name: &str, children: &[&str]) -> Folder {
        Folder {
            id: ItemId::from(id),
            collection: CollectionId::from("c"),
            name: name.into(),
            children: children.iter().map(|id| ItemId::from(*id)).collect(),
            settings: Default::default(),
            created_at: Timestamp::parse_lenient("2024-01-01T00:00:00Z"),
            updated_at: Timestamp::parse_lenient("2024-01-01T00:00:00Z"),
        }
    }

    fn api(id: &str, name: &str, uri: &str) -> ApiSetting {
        ApiSetting {
            id: ItemId::from(id),
            collection: CollectionId::from("c"),
            name: name.into(),
            request: HttpRequest {
                method: HttpMethod::Post,
                uri: uri.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn sample() -> TreeData {
        TreeData {
            folders: vec![folder("f1", "users", &["a1", "f2"]), folder("f2", "admin", &["a2"])],
            apis: vec![
                api("a1", "login", "/login"),
                api("a2", "ban", "/ban"),
                api("a3", "health", "/health"),
            ],
            ..Default::default()
        }
    }

    fn names(items: &[ImportItem]) -> Vec<String> {
        items
            .iter()
            .map(|item| match item {
                ImportItem::Api { name, .. } => name.clone(),
                ImportItem::Folder { name, children, .. } => format!("{name}[{}]", names(children).join(",")),
            })
            .collect()
    }

    #[test]
    fn an_export_reads_back_as_the_same_tree() {
        let text = export(&sample(), None);
        assert!(text.contains("\n    {\n        \"id\": \"f1\""), "four spaces: {text}");
        let bundle = parse_own(&text).expect("JSON");
        assert_eq!(names(&bundle.items), ["users[login,admin[ban]]", "health"]);
        let ImportItem::Folder { children, .. } = &bundle.items[0] else {
            panic!("a folder first");
        };
        let ImportItem::Api { request, .. } = &children[0] else {
            panic!("an API first");
        };
        assert_eq!((request.method, request.uri.as_str()), (HttpMethod::Post, "/login"));
    }

    #[test]
    fn a_folder_exports_with_its_folders() {
        let bundle = parse_own(&export(&sample(), Some(&ItemId::from("f1")))).expect("JSON");
        assert_eq!(names(&bundle.items), ["users[login,admin[ban]]"]);
        let inner = parse_own(&export(&sample(), Some(&ItemId::from("f2")))).expect("JSON");
        assert_eq!(names(&inner.items), ["admin[ban]"]);
    }

    #[test]
    fn an_apis_config_reads_back_as_the_api() {
        let text = api_config(&api("a1", "login", "/login"));
        let bundle = parse_own(&text).expect("JSON");
        assert_eq!(names(&bundle.items), ["login"]);
        let ImportItem::Api { request, .. } = &bundle.items[0] else {
            panic!("an API");
        };
        assert_eq!((request.method, request.uri.as_str()), (HttpMethod::Post, "/login"));
    }

    #[test]
    fn the_old_apps_records_and_loops_read() {
        let text = r#"[
            {"id": "x", "name": "loop", "children": "y"},
            {"id": "y", "name": "back", "children": "x,z"},
            {"id": "z", "category": "http", "name": "inner", "setting": "{\"method\":\"PUT\"}"},
            {"id": "solo", "category": "http", "name": "solo", "setting": "not json"}
        ]"#;
        let bundle = parse_own(text).expect("JSON");
        // x and y list each other: neither is on top, so only solo is.
        assert_eq!(names(&bundle.items), ["solo"]);
        let single = parse_own(r#"{"id": "z", "category": "http", "name": "one", "setting": "{}"}"#).expect("JSON");
        assert_eq!(names(&single.items), ["one"]);
    }

    #[test]
    fn project_export_keeps_environment_colors_and_masks_secrets() {
        use crate::environments::EnvironmentColor;
        use crate::model::ProjectSettings;

        let mut data = sample();
        data.settings = ProjectSettings {
            auth: Auth::Bearer { token: "t".into() },
            secret_variables: vec!["v-sec".into()],
            pre_request_script: "console.log('pre');".into(),
            post_response_script: "pm.test('ok', () => {});".into(),
            shared_script: "export function sign(v) { return 's:' + v; }".into(),
            protected_environments: vec!["e-prod".into()],
            environment_colors: [
                ("e-stg".into(), EnvironmentColor::Blue),
                ("e-prod".into(), EnvironmentColor::Red),
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        };
        let envs = vec![
            Environment {
                id: "e-stg".into(),
                name: "Staging".into(),
                ..Default::default()
            },
            Environment {
                id: "e-prod".into(),
                name: "Prod".into(),
                ..Default::default()
            },
        ];
        let vars = vec![
            Variable {
                id: "v-shared".into(),
                collection: "c".into(),
                category: VariableCategory::Environment,
                name: "HOST".into(),
                value: "https://example.test".into(),
                enabled: true,
                environment: None,
                created_at: Default::default(),
                updated_at: Default::default(),
            },
            Variable {
                id: "v-sec".into(),
                collection: "c".into(),
                category: VariableCategory::Environment,
                name: "API_KEY".into(),
                value: "top-secret".into(),
                enabled: true,
                environment: Some("e-prod".into()),
                created_at: Default::default(),
                updated_at: Default::default(),
            },
        ];
        let exported = export_project(&data, "Shop", &vars, &envs);
        assert!(!exported.contains("top-secret"));
        let bundle = super::super::parse(&exported).expect("parse CyberAPI export");
        assert_eq!(bundle.name.as_deref(), Some("Shop"));
        assert_eq!(bundle.auth, Auth::Bearer { token: "t".into() });
        assert_eq!(bundle.environment, [("HOST".into(), "https://example.test".into())]);
        assert_eq!(bundle.environments.len(), 2);
        assert_eq!(bundle.environments[0].color, Some(EnvironmentColor::Blue));
        assert!(!bundle.environments[0].protected);
        assert_eq!(bundle.environments[1].color, Some(EnvironmentColor::Red));
        assert!(bundle.environments[1].protected);
        assert_eq!(bundle.environments[1].variables, [("API_KEY".into(), String::new())]);
        let config = crate::run::project(&exported).expect("run::project");
        assert_eq!(config.folders.len(), 2);
        assert_eq!(
            config.settings.environment_color(Some(&config.environments[0].id)),
            Some(EnvironmentColor::Blue)
        );
        assert_eq!(
            config.settings.shared_script,
            "export function sign(v) { return 's:' + v; }"
        );
        assert!(config.settings.protects(Some(&config.environments[1].id)));
    }

    #[test]
    fn project_export_masks_raw_oauth_private_key_while_preserving_templates() {
        use crate::jwt_bearer::JwtAlgorithm;
        use crate::model::ProjectSettings;
        use crate::oauth::{ClientAuth, Grant, OAuth2};

        let mut data = sample();
        data.settings = ProjectSettings {
            auth: Auth::from(OAuth2 {
                grant: Grant::DeviceCode,
                device_authorization_url: "https://id.test/device/code".into(),
                token_url: "https://id.test/token".into(),
                client_id: "c1".into(),
                client_auth: ClientAuth::PrivateKeyJwt,
                client_assertion_alg: JwtAlgorithm::EdDSA,
                client_private_key: "-----BEGIN PRIVATE KEY-----\nRAW-PEM\n-----END PRIVATE KEY-----".into(),
                client_key_id: "kid-1".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        data.apis[0].request.auth = Auth::from(OAuth2 {
            grant: Grant::ClientCredentials,
            token_url: "https://id.test/token".into(),
            client_id: "c2".into(),
            client_auth: ClientAuth::PrivateKeyJwt,
            client_private_key: "{{SECRET_PEM}}".into(),
            ..Default::default()
        });
        let exported = export_project(&data, "OAuth", &[], &[]);
        assert!(!exported.contains("RAW-PEM"));
        assert!(exported.contains("{{SECRET_PEM}}"));
    }
}
