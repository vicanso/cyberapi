//! Project-level shared JSON Schema components (`components.schemas`) with `$ref`
//! resolution, validation, usage discovery, and safe rename refactoring.

use crate::assertions::Subject;
use crate::format;
use crate::model::{HttpRequest, ProjectSettings};
use crate::tree::TreeData;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write as _;

const COMPONENTS_PREFIX: &str = "#/components/schemas/";
const DEFINITIONS_PREFIX: &str = "#/definitions/";

/// A reusable JSON Schema component stored at the project level
/// (`ProjectSettings::schemas`, MODEL 36) and referenced via
/// `{"$ref": "#/components/schemas/<Name>"}` or `{"$ref": "#/definitions/<Name>"}`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedSchema {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub schema: String,
}

/// Where a shared schema is referenced within a project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SchemaUsageKind {
    ApiRequestSchema,
    ApiAssertion { assertion_index: usize },
    SharedSchema { schema_name: String },
}

/// One reference to a shared schema found in a project's APIs or other shared schemas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemaUsage {
    pub kind: SchemaUsageKind,
    pub label: String,
    pub api_id: Option<crate::ItemId>,
}

/// Validates a component name using OpenAPI 3 `components.schemas` key rules
/// (`^[a-zA-Z0-9._-]+$`, excluding `.` and `..`).
pub fn is_valid_schema_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// Content fingerprint over `shared` used to key validator and assertion caches.
pub fn shared_fingerprint(shared: &BTreeMap<String, SharedSchema>) -> String {
    if shared.is_empty() {
        return String::new();
    }
    let mut hasher = Sha256::new();
    for (name, item) in shared {
        hasher.update((name.len() as u64).to_le_bytes());
        hasher.update(name.as_bytes());
        hasher.update((item.description.len() as u64).to_le_bytes());
        hasher.update(item.description.as_bytes());
        hasher.update((item.schema.len() as u64).to_le_bytes());
        hasher.update(item.schema.as_bytes());
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Parses `raw_schema`, and when `shared` is non-empty and the schema (or a shared schema)
/// references `#/components/schemas/` or `#/definitions/`, injects valid JSON schemas from
/// `shared` so local JSON pointers resolve natively without external HTTP resolvers.
pub fn with_shared_schemas(raw_schema: &str, shared: &BTreeMap<String, SharedSchema>) -> Result<Value, String> {
    let mut doc: Value = serde_json::from_str(raw_schema).map_err(|err| err.to_string())?;
    if shared.is_empty() || !doc.is_object() {
        return Ok(doc);
    }

    let (mut uses_components, mut uses_definitions) = (false, false);
    collect_ref_prefixes(&doc, &mut uses_components, &mut uses_definitions);
    if !uses_components && !uses_definitions {
        return Ok(doc);
    }

    let parsed = parse_valid_shared_schemas(shared);
    if parsed.is_empty() {
        return Ok(doc);
    }
    for schema_val in parsed.values() {
        collect_ref_prefixes(schema_val, &mut uses_components, &mut uses_definitions);
    }

    if let Some(root) = doc.as_object_mut() {
        if uses_components {
            inject_components_schemas(root, &parsed);
        }
        if uses_definitions {
            inject_definitions(root, &parsed);
        }
    }
    Ok(doc)
}

/// Validates a schema string (optionally against `shared` components) for editor feedback.
pub fn validate_schema_source(raw: &str, shared: &BTreeMap<String, SharedSchema>) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("the schema is empty".to_string());
    }
    let parsed: Value = serde_json::from_str(trimmed).map_err(|err| err.to_string())?;
    if !parsed.is_object() && !parsed.is_boolean() {
        return Err("a JSON Schema must be a JSON object or boolean".to_string());
    }
    crate::schema_cache::validator_with_schemas(trimmed, shared).map(|_| ())
}

/// Finds all references to shared schema `name` across `tree`'s APIs and `tree.settings.schemas`.
pub fn find_schema_usages(tree: &TreeData, name: &str) -> Vec<SchemaUsage> {
    if name.is_empty() {
        return Vec::new();
    }
    let mut usages = Vec::new();
    for api in &tree.apis {
        let label = api_label(&api.name, &api.request);
        if api
            .request
            .request_schema
            .as_deref()
            .is_some_and(|raw| schema_references_component(raw, name))
        {
            usages.push(SchemaUsage {
                kind: SchemaUsageKind::ApiRequestSchema,
                label: label.clone(),
                api_id: Some(api.id.clone()),
            });
        }
        for (index, assertion) in api.request.assertions.iter().enumerate() {
            if assertion.subject == Subject::Schema && schema_references_component(&assertion.expected, name) {
                usages.push(SchemaUsage {
                    kind: SchemaUsageKind::ApiAssertion { assertion_index: index },
                    label: label.clone(),
                    api_id: Some(api.id.clone()),
                });
            }
        }
    }
    for (other_name, shared) in &tree.settings.schemas {
        if other_name != name && schema_references_component(&shared.schema, name) {
            usages.push(SchemaUsage {
                kind: SchemaUsageKind::SharedSchema {
                    schema_name: other_name.clone(),
                },
                label: other_name.clone(),
                api_id: None,
            });
        }
    }
    usages
}

/// Renames `old` to `new` in `settings.schemas` and updates every exact `$ref` token
/// (`#/components/schemas/<old>` and `#/definitions/<old>`) across `settings.schemas`,
/// `tree.apis`, and (when populated) `tree.settings.schemas`. Returns the number of
/// `$ref` values updated.
pub fn rename_schema_in_project(
    settings: &mut ProjectSettings,
    tree: &mut TreeData,
    old: &str,
    new: &str,
) -> Result<usize, String> {
    if !is_valid_schema_name(new) {
        return Err(format!("invalid schema name: {new}"));
    }
    if old == new {
        if !settings.schemas.contains_key(old) {
            return Err(format!("schema not found: {old}"));
        }
        return Ok(0);
    }
    if settings.schemas.contains_key(new) {
        return Err(format!("schema already exists: {new}"));
    }
    let Some(entry) = settings.schemas.remove(old) else {
        return Err(format!("schema not found: {old}"));
    };
    settings.schemas.insert(new.to_string(), entry);

    let mut rewritten = 0usize;
    for shared in settings.schemas.values_mut() {
        let (updated, count) = rewrite_schema_refs(&shared.schema, old, new);
        if count > 0 {
            shared.schema = updated;
            rewritten += count;
        }
    }
    for api in &mut tree.apis {
        rewritten += rewrite_request_schema_refs(&mut api.request, old, new);
    }
    if !tree.settings.schemas.is_empty() {
        tree.settings.schemas = settings.schemas.clone();
    }
    Ok(rewritten)
}

/// Updates `$ref` pointers referencing schema `old` to `new` in a single request's
/// `request_schema` and `Subject::Schema` assertions, returning occurrences updated.
pub fn rewrite_request_schema_refs(request: &mut HttpRequest, old: &str, new: &str) -> usize {
    let mut rewritten = 0usize;
    if let Some(raw_req) = request.request_schema.as_deref() {
        let (updated_req, count) = rewrite_schema_refs(raw_req, old, new);
        if count > 0 {
            request.request_schema = Some(updated_req);
            rewritten += count;
        }
    }
    for assertion in &mut request.assertions {
        if assertion.subject == Subject::Schema {
            let (updated_exp, count) = rewrite_schema_refs(&assertion.expected, old, new);
            if count > 0 {
                assertion.expected = updated_exp;
                rewritten += count;
            }
        }
    }
    rewritten
}

/// Rewrites `#/definitions/<Name>` references inside `value` into `#/components/schemas/<Name>`.
pub fn normalize_definition_refs(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(reference)) = map.get_mut("$ref")
                && let Some(rest) = reference.strip_prefix(DEFINITIONS_PREFIX)
            {
                *reference = format!("{COMPONENTS_PREFIX}{rest}");
            }
            for child in map.values_mut() {
                normalize_definition_refs(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                normalize_definition_refs(item);
            }
        }
        _ => {}
    }
}

/// Checks whether `raw_schema` contains any `$ref` pointing to component `name`
/// (with strict pointer token boundaries so `User` never matches `UserProfile`).
pub fn schema_references_component(raw_schema: &str, name: &str) -> bool {
    let trimmed = raw_schema.trim();
    if trimmed.is_empty() || name.is_empty() {
        return false;
    }
    if let Ok(doc) = serde_json::from_str::<Value>(trimmed) {
        return value_references_component(&doc, name);
    }
    raw_text_has_ref_token(trimmed, name)
}

fn api_label(name: &str, request: &HttpRequest) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        request.uri.clone()
    } else {
        trimmed.to_string()
    }
}

fn split_component_ref(reference: &str) -> Option<(&'static str, &str, &str)> {
    for prefix in [COMPONENTS_PREFIX, DEFINITIONS_PREFIX] {
        if let Some(rest) = reference.strip_prefix(prefix)
            && !rest.is_empty()
        {
            return Some(match rest.find('/') {
                Some(pos) => (prefix, &rest[..pos], &rest[pos..]),
                None => (prefix, rest, ""),
            });
        }
    }
    None
}

fn collect_ref_prefixes(value: &Value, uses_components: &mut bool, uses_definitions: &mut bool) {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(reference)) = map.get("$ref") {
                if reference.starts_with(COMPONENTS_PREFIX) {
                    *uses_components = true;
                } else if reference.starts_with(DEFINITIONS_PREFIX) {
                    *uses_definitions = true;
                }
            }
            for child in map.values() {
                collect_ref_prefixes(child, uses_components, uses_definitions);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_ref_prefixes(item, uses_components, uses_definitions);
            }
        }
        _ => {}
    }
}

fn parse_valid_shared_schemas(shared: &BTreeMap<String, SharedSchema>) -> BTreeMap<String, Value> {
    let mut parsed = BTreeMap::new();
    for (name, entry) in shared {
        let trimmed = entry.schema.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<Value>(trimmed)
            && (value.is_object() || value.is_boolean())
        {
            parsed.insert(name.clone(), value);
        }
    }
    parsed
}

fn inject_components_schemas(root: &mut Map<String, Value>, parsed: &BTreeMap<String, Value>) {
    let components_entry = root
        .entry("components".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(components) = components_entry.as_object_mut() else {
        return;
    };
    let schemas_entry = components
        .entry("schemas".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(schemas_map) = schemas_entry.as_object_mut() else {
        return;
    };
    for (name, value) in parsed {
        schemas_map.entry(name.clone()).or_insert_with(|| value.clone());
    }
}

fn inject_definitions(root: &mut Map<String, Value>, parsed: &BTreeMap<String, Value>) {
    let defs_entry = root
        .entry("definitions".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(defs_map) = defs_entry.as_object_mut() else {
        return;
    };
    for (name, value) in parsed {
        defs_map.entry(name.clone()).or_insert_with(|| value.clone());
    }
}

fn value_references_component(value: &Value, name: &str) -> bool {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(reference)) = map.get("$ref")
                && split_component_ref(reference).is_some_and(|(_, target, _)| target == name)
            {
                return true;
            }
            map.values().any(|child| value_references_component(child, name))
        }
        Value::Array(items) => items.iter().any(|child| value_references_component(child, name)),
        _ => false,
    }
}

fn raw_text_has_ref_token(raw: &str, name: &str) -> bool {
    for prefix in [COMPONENTS_PREFIX, DEFINITIONS_PREFIX] {
        let needle = format!("{prefix}{name}");
        let mut search = raw;
        while let Some(pos) = search.find(&needle) {
            let after = &search[pos + needle.len()..];
            if after.starts_with(['"', '/', '\\']) || after.is_empty() {
                return true;
            }
            search = &search[pos + needle.len()..];
        }
    }
    false
}

fn rewrite_schema_refs(raw: &str, old: &str, new: &str) -> (String, usize) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return (raw.to_string(), 0);
    }
    let Ok(mut doc) = serde_json::from_str::<Value>(trimmed) else {
        return (raw.to_string(), 0);
    };
    let count = rewrite_refs_in_value(&mut doc, old, new);
    if count == 0 {
        return (raw.to_string(), 0);
    }
    let serialized = if raw.contains('\n') {
        format::json(&doc)
    } else {
        serde_json::to_string(&doc).unwrap_or_else(|_| raw.to_string())
    };
    (serialized, count)
}

fn rewrite_refs_in_value(value: &mut Value, old: &str, new: &str) -> usize {
    match value {
        Value::Object(map) => {
            let mut count = 0;
            if let Some(Value::String(reference)) = map.get_mut("$ref")
                && let Some((prefix, target, suffix)) = split_component_ref(reference)
                && target == old
            {
                *reference = format!("{prefix}{new}{suffix}");
                count += 1;
            }
            for child in map.values_mut() {
                count += rewrite_refs_in_value(child, old, new);
            }
            count
        }
        Value::Array(items) => items
            .iter_mut()
            .map(|child| rewrite_refs_in_value(child, old, new))
            .sum(),
        _ => 0,
    }
}

#[cfg(test)]
#[path = "schemas_tests.rs"]
mod tests;
