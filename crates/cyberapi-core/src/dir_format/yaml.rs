//! Deterministic YAML document schemas and normalization helpers (`B12`).

use super::DirFormatError;
use crate::auth::Auth;
use crate::environments::EnvironmentColor;
use crate::model::{
    ApiSetting, ApiStatus, ContentType, Example, Folder, FolderSettings, HttpMethod, HttpRequest, ImportSource,
    KvParam, ProjectSettings, Variable, VariableCategory, normalize_tags,
};
use crate::prefs::RequestSettings;
use crate::{CollectionId, EnvironmentId, ItemId, VariableId};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct RootDoc {
    pub version: u32,
    pub id: CollectionId,
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "DirProjectSettings::is_empty")]
    pub settings: DirProjectSettings,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub environments: Vec<DirEnvironment>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<DirVariable>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub custom_variables: Vec<DirVariable>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub global_headers: Vec<DirVariable>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<ItemId>,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct DirProjectSettings {
    #[serde(skip_serializing_if = "Auth::is_inherit")]
    pub auth: Auth,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<ImportSource>,
    #[serde(skip_serializing_if = "is_false")]
    pub public_docs: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub restrict_delete_to_managers: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub require_review_for_editors: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pre_request_script: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub post_response_script: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub shared_script: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub host_mappings: Vec<crate::host_map::HostMapping>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub run_plans: Vec<crate::run_plan::RunPlan>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub schemas: BTreeMap<String, crate::schemas::SharedSchema>,
}

impl DirProjectSettings {
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct DirEnvironment {
    pub id: EnvironmentId,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<EnvironmentColor>,
    #[serde(skip_serializing_if = "is_false")]
    pub protected: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<DirVariable>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub custom_variables: Vec<DirVariable>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub global_headers: Vec<DirVariable>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct DirVariable {
    pub id: VariableId,
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub value: String,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub enabled: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub secret: bool,
}

impl Default for DirVariable {
    fn default() -> Self {
        Self {
            id: VariableId::default(),
            name: String::new(),
            value: String::new(),
            enabled: true,
            secret: false,
        }
    }
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct FolderDoc {
    pub id: ItemId,
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "Auth::is_inherit")]
    pub auth: Auth,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<KvParam>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<KvParam>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_auto_sync_minutes: Option<u32>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pre_request_script: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub post_response_script: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub shared_script: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub order: Vec<ItemId>,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct ApiDoc {
    pub id: ItemId,
    pub name: String,
    pub method: HttpMethod,
    pub uri: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "is_default_content_type")]
    pub content_type: ContentType,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub query: Vec<KvParam>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<KvParam>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<KvParam>,
    #[serde(skip_serializing_if = "Auth::is_inherit")]
    pub authentication: Auth,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub body: String,
    #[serde(skip_serializing_if = "RequestSettings::is_empty")]
    pub settings: RequestSettings,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub assertions: Vec<crate::assertions::Assertion>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub extractions: Vec<crate::assertions::Extraction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_schema: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pre_request_script: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub post_response_script: String,
    #[serde(skip_serializing_if = "ApiStatus::is_none")]
    pub status: ApiStatus,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<DirExample>,
    #[serde(flatten, skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct DirExample {
    pub name: String,
    pub status: u16,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<(String, String)>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub body: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct VersionProbe {
    version: Option<u32>,
}

fn default_true() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn is_default_content_type(content_type: &ContentType) -> bool {
    *content_type == ContentType::Json
}

/// Normalizes CRLF / CR line endings to `\n` so YAML emits deterministic `|` block scalars.
pub(crate) fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Ensures JSON object keys inside `HttpRequest.extra` are canonically ordered recursively.
pub(crate) fn sorted_extra(extra: &Map<String, Value>) -> BTreeMap<String, Value> {
    extra.iter().map(|(k, v)| (k.clone(), sort_json_value(v))).collect()
}

pub(crate) fn sort_json_value(value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(normalize_newlines(text)),
        Value::Array(items) => Value::Array(items.iter().map(sort_json_value).collect()),
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by_key(|(a, _)| *a);
            let mut ordered = Map::new();
            for (k, v) in entries {
                ordered.insert(k.clone(), sort_json_value(v));
            }
            Value::Object(ordered)
        }
        other => other.clone(),
    }
}

pub(crate) fn normalize_kv_list(list: &[KvParam]) -> Vec<KvParam> {
    list.iter()
        .map(|kv| KvParam {
            key: kv.key.clone(),
            value: normalize_newlines(&kv.value),
            enabled: kv.enabled,
            description: normalize_newlines(&kv.description),
            schema_type: kv.schema_type.clone(),
            required: kv.required,
            format: kv.format.clone(),
            schema_enum: kv.schema_enum.clone(),
        })
        .collect()
}

pub(crate) fn to_yaml_string<T: Serialize>(doc: &T, path: &str) -> Result<String, DirFormatError> {
    let options = serde_saphyr::ser_options! {
        indent_step: 2,
        folded_wrap_chars: usize::MAX,
    };
    let mut rendered =
        serde_saphyr::to_string_with_options(doc, options).map_err(|error| DirFormatError::InvalidYaml {
            path: path.to_string(),
            message: error.to_string(),
        })?;
    rendered = normalize_newlines(&rendered);
    if !rendered.ends_with('\n') {
        rendered.push('\n');
    }
    Ok(rendered)
}

pub(crate) fn parse_root(path: &str, text: &str) -> Result<RootDoc, DirFormatError> {
    let probe: VersionProbe = serde_saphyr::from_str(text).map_err(|error| DirFormatError::InvalidYaml {
        path: path.to_string(),
        message: error.to_string(),
    })?;
    let Some(version) = probe.version else {
        return Err(DirFormatError::InvalidYaml {
            path: path.to_string(),
            message: "missing format version".into(),
        });
    };
    if version == 0 {
        return Err(DirFormatError::InvalidYaml {
            path: path.to_string(),
            message: "invalid format version 0".into(),
        });
    }
    if version > crate::version::MODEL {
        return Err(DirFormatError::NewerVersion {
            found: version,
            supported: crate::version::MODEL,
        });
    }
    let root: RootDoc = serde_saphyr::from_str(text).map_err(|error| DirFormatError::InvalidYaml {
        path: path.to_string(),
        message: error.to_string(),
    })?;
    if root.id.as_str().trim().is_empty() {
        return Err(DirFormatError::MissingId { path: path.to_string() });
    }
    Ok(root)
}

pub(crate) fn parse_folder(path: &str, text: &str) -> Result<FolderDoc, DirFormatError> {
    let doc: FolderDoc = serde_saphyr::from_str(text).map_err(|error| DirFormatError::InvalidYaml {
        path: path.to_string(),
        message: error.to_string(),
    })?;
    if doc.id.as_str().trim().is_empty() {
        return Err(DirFormatError::MissingId { path: path.to_string() });
    }
    Ok(doc)
}

pub(crate) fn parse_api(path: &str, text: &str) -> Result<ApiDoc, DirFormatError> {
    let doc: ApiDoc = serde_saphyr::from_str(text).map_err(|error| DirFormatError::InvalidYaml {
        path: path.to_string(),
        message: error.to_string(),
    })?;
    if doc.id.as_str().trim().is_empty() {
        return Err(DirFormatError::MissingId { path: path.to_string() });
    }
    Ok(doc)
}

pub(crate) fn doc_to_folder(collection: &CollectionId, doc: FolderDoc, children: Vec<ItemId>) -> Folder {
    Folder {
        id: doc.id,
        collection: collection.clone(),
        name: doc.name,
        children,
        settings: FolderSettings {
            auth: doc.auth,
            headers: doc.headers,
            description: doc.description,
            variables: doc.variables,
            source: doc.source,
            source_auto_sync_minutes: doc.source_auto_sync_minutes,
            pre_request_script: doc.pre_request_script,
            post_response_script: doc.post_response_script,
            shared_script: doc.shared_script,
        },
        created_at: Default::default(),
        updated_at: Default::default(),
    }
}

pub(crate) fn folder_to_doc(folder: &Folder) -> FolderDoc {
    FolderDoc {
        id: folder.id.clone(),
        name: folder.name.clone(),
        description: normalize_newlines(&folder.settings.description),
        auth: folder.settings.auth.mask_private_key_for_export(),
        headers: normalize_kv_list(&folder.settings.headers),
        variables: normalize_kv_list(&folder.settings.variables),
        source: folder.settings.source.clone(),
        source_auto_sync_minutes: folder.settings.source_auto_sync_minutes,
        pre_request_script: normalize_newlines(&folder.settings.pre_request_script),
        post_response_script: normalize_newlines(&folder.settings.post_response_script),
        shared_script: normalize_newlines(&folder.settings.shared_script),
        order: folder.children.clone(),
    }
}

pub(crate) fn api_to_doc(api: &ApiSetting) -> ApiDoc {
    let request = &api.request;
    ApiDoc {
        id: api.id.clone(),
        name: api.name.clone(),
        method: request.method,
        uri: request.uri.clone(),
        description: normalize_newlines(&request.description),
        content_type: request.content_type,
        query: normalize_kv_list(&request.query),
        headers: normalize_kv_list(&request.headers),
        variables: normalize_kv_list(&request.variables),
        authentication: request.auth.mask_private_key_for_export(),
        body: normalize_newlines(&request.body),
        settings: request.settings,
        assertions: request
            .assertions
            .iter()
            .map(|a| crate::assertions::Assertion {
                expected: normalize_newlines(&a.expected),
                ..a.clone()
            })
            .collect(),
        extractions: request.extractions.clone(),
        request_schema: request.request_schema.as_deref().map(normalize_newlines),
        pre_request_script: normalize_newlines(&request.pre_request_script),
        post_response_script: normalize_newlines(&request.post_response_script),
        status: request.status,
        tags: normalize_tags(request.tags.iter().cloned()),
        examples: request
            .examples
            .iter()
            .map(|example| DirExample {
                name: example.name.clone(),
                status: example.status,
                headers: example.headers.clone(),
                body: normalize_newlines(&example.body),
            })
            .collect(),
        extra: sorted_extra(&request.extra),
    }
}

pub(crate) fn doc_to_api(collection: &CollectionId, doc: ApiDoc) -> ApiSetting {
    let extra: Map<String, Value> = doc.extra.into_iter().collect();
    ApiSetting {
        id: doc.id,
        collection: collection.clone(),
        name: doc.name,
        category: crate::model::ApiCategory::Http,
        request: HttpRequest {
            method: doc.method,
            uri: doc.uri,
            content_type: doc.content_type,
            body: doc.body,
            query: doc.query,
            headers: doc.headers,
            auth: doc.authentication,
            settings: doc.settings,
            assertions: doc.assertions,
            extractions: doc.extractions,
            description: doc.description,
            examples: doc
                .examples
                .into_iter()
                .map(|example| Example {
                    name: example.name,
                    status: example.status,
                    headers: example.headers,
                    body: example.body,
                })
                .collect(),
            variables: doc.variables,
            request_schema: doc.request_schema.filter(|schema| !schema.trim().is_empty()),
            pre_request_script: doc.pre_request_script,
            post_response_script: doc.post_response_script,
            status: doc.status,
            tags: normalize_tags(doc.tags),
            extra,
        },
        created_at: Default::default(),
        updated_at: Default::default(),
    }
}

pub(crate) fn build_dir_vars(
    variables: &[Variable],
    secrets: &[VariableId],
    environment: Option<&EnvironmentId>,
    category: VariableCategory,
) -> Vec<DirVariable> {
    variables
        .iter()
        .filter(|var| var.environment.as_ref() == environment && var.category == category)
        .map(|var| {
            let secret = secrets.contains(&var.id);
            DirVariable {
                id: var.id.clone(),
                name: var.name.clone(),
                value: if secret {
                    String::new()
                } else {
                    normalize_newlines(&var.value)
                },
                enabled: var.enabled,
                secret,
            }
        })
        .collect()
}

pub(crate) fn push_parsed_vars(
    dir_vars: Vec<DirVariable>,
    collection: &CollectionId,
    environment: Option<&EnvironmentId>,
    category: VariableCategory,
    out: &mut Vec<Variable>,
    secrets: &mut Vec<VariableId>,
    seen_ids: &mut std::collections::HashSet<String>,
) -> Result<(), DirFormatError> {
    for var in dir_vars {
        if var.id.as_str().trim().is_empty() {
            return Err(DirFormatError::MissingId { path: ROOT_FILE.into() });
        }
        if !seen_ids.insert(var.id.as_str().to_string()) {
            return Err(DirFormatError::DuplicateId { id: var.id.to_string() });
        }
        if var.secret && !secrets.contains(&var.id) {
            secrets.push(var.id.clone());
        }
        out.push(Variable {
            id: var.id,
            collection: collection.clone(),
            category,
            name: var.name,
            value: if var.secret { String::new() } else { var.value },
            enabled: var.enabled,
            environment: environment.cloned(),
            created_at: Default::default(),
            updated_at: Default::default(),
        });
    }
    Ok(())
}

pub(crate) use super::ROOT_FILE;

/// Reconstructs `ProjectSettings` from parsed root document pieces.
pub(crate) fn assemble_project_settings(
    settings: DirProjectSettings,
    secret_variables: Vec<VariableId>,
    protected_environments: Vec<EnvironmentId>,
    environment_colors: BTreeMap<EnvironmentId, EnvironmentColor>,
) -> ProjectSettings {
    ProjectSettings {
        auth: settings.auth,
        secret_variables,
        source: settings.source,
        protected_environments,
        environment_colors,
        public_docs: settings.public_docs,
        restrict_delete_to_managers: settings.restrict_delete_to_managers,
        require_review_for_editors: settings.require_review_for_editors,
        pre_request_script: settings.pre_request_script,
        post_response_script: settings.post_response_script,
        shared_script: settings.shared_script,
        host_mappings: settings.host_mappings,
        run_plans: settings.run_plans,
        schemas: settings.schemas,
    }
}
