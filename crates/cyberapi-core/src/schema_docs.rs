//! F11: reading a JSON Schema as the nested list of input or output fields
//! the Docs tab shows — following its own `#/…` `$ref`s (stopping at cycles),
//! merging `allOf`, unwrapping `nullable` / `[T, "null"]` / two-branch
//! `anyOf` with `null`, and stepping into `properties` and `items`.
//!
//! [`infer_schema`] goes the other way: a JSON body or response becomes a
//! starter JSON Schema with empty `description` fields ready to fill in.

use crate::faker;
use crate::schemas::SharedSchema;
use crate::template::{self, Draws, Inputs};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashSet};

/// How deep nested fields are walked before stopping, so a recursive or
/// deeply nested schema stays bounded.
const MAX_DEPTH: usize = 12;

/// One field read off a JSON Schema for the Docs tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemaField {
    /// Its own label on its row (`email`, `items[]`, `[]`, `#1`).
    pub name: String,
    /// Its path from the root (`user.email`, `items[].sku`).
    pub path: String,
    /// How many levels inside the root it sits (`0` at the top).
    pub depth: usize,
    /// Its type as a short label (`string`, `integer (int64)`, `string?`,
    /// `array<object>`).
    pub kind: String,
    /// Whether its enclosing object lists it in `required`.
    pub required: bool,
    /// Its `description`, together with any `enum` or `default` note.
    pub description: String,
}

/// B11: a breaking or incompatible change between two versions of a JSON
/// Schema (`old` vs `new`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SchemaBreakingChange {
    /// A field present in the old schema was removed.
    RemovedField { path: String },
    /// A field's type changed between the old and new schemas.
    TypeChanged { path: String, from: String, to: String },
    /// A field became required (either newly added as required, or changed
    /// from optional to required).
    AddedRequired { path: String },
}

fn canonical_path(path: &str) -> &str {
    if path == "[]" {
        "[]"
    } else {
        path.strip_suffix("[]").unwrap_or(path)
    }
}

fn is_ancestor_path(ancestor: &str, child: &str) -> bool {
    child.strip_prefix(ancestor).is_some_and(|rest| rest.starts_with('.'))
}

fn is_compatible_type(old_kind: &str, new_kind: &str) -> bool {
    if old_kind == new_kind {
        return true;
    }
    let (old_base, old_null) = match old_kind.strip_suffix('?') {
        Some(base) => (base, true),
        None => (old_kind, false),
    };
    let (new_base, new_null) = match new_kind.strip_suffix('?') {
        Some(base) => (base, true),
        None => (new_kind, false),
    };
    if old_null && !new_null {
        return false;
    }
    if old_base == new_base {
        return true;
    }
    if let (Some(old_inner), Some(new_inner)) = (
        old_base.strip_prefix("array<").and_then(|s| s.strip_suffix('>')),
        new_base.strip_prefix("array<").and_then(|s| s.strip_suffix('>')),
    ) {
        return is_compatible_type(old_inner, new_inner);
    }
    false
}

/// B11: compares `old_schema` and `new_schema` and lists removed fields,
/// changed field types, and newly required fields.
pub fn breaking_changes_of_schema(old_schema: &str, new_schema: &str) -> Vec<SchemaBreakingChange> {
    static EMPTY: BTreeMap<String, SharedSchema> = BTreeMap::new();
    breaking_changes_of_schema_with_schemas(old_schema, new_schema, &EMPTY)
}

/// [`breaking_changes_of_schema`], resolving `$ref` against project shared components.
pub fn breaking_changes_of_schema_with_schemas(
    old_schema: &str,
    new_schema: &str,
    schemas: &BTreeMap<String, SharedSchema>,
) -> Vec<SchemaBreakingChange> {
    breaking_changes_between(old_schema, schemas, new_schema, schemas)
}

/// Compares `old_schema` (resolved against `old_schemas`) with `new_schema`
/// (resolved against `new_schemas`) to detect removed, retyped, or newly required fields.
pub fn breaking_changes_between(
    old_schema: &str,
    old_schemas: &BTreeMap<String, SharedSchema>,
    new_schema: &str,
    new_schemas: &BTreeMap<String, SharedSchema>,
) -> Vec<SchemaBreakingChange> {
    let (Ok(old_fields), Ok(new_fields)) = (
        fields_of_schema_with_schemas(old_schema, old_schemas),
        fields_of_schema_with_schemas(new_schema, new_schemas),
    ) else {
        return Vec::new();
    };
    if old_fields.is_empty() {
        return Vec::new();
    }
    let mut changes = Vec::new();
    for old in &old_fields {
        let old_canon = canonical_path(&old.path);
        match new_fields.iter().find(|f| canonical_path(&f.path) == old_canon) {
            None => {
                let ancestor_missing = old_fields.iter().any(|anc| {
                    is_ancestor_path(&anc.path, &old.path) && !new_fields.iter().any(|f| f.path == anc.path)
                });
                if !ancestor_missing {
                    changes.push(SchemaBreakingChange::RemovedField { path: old.path.clone() });
                }
            }
            Some(new) => {
                if !is_compatible_type(&old.kind, &new.kind) {
                    changes.push(SchemaBreakingChange::TypeChanged {
                        path: old.path.clone(),
                        from: old.kind.clone(),
                        to: new.kind.clone(),
                    });
                }
            }
        }
    }
    for new in &new_fields {
        if new.required {
            let new_canon = canonical_path(&new.path);
            let was_required = old_fields
                .iter()
                .find(|f| canonical_path(&f.path) == new_canon)
                .is_some_and(|old| old.required);
            if !was_required {
                let mandatory_from_root = new_fields
                    .iter()
                    .filter(|anc| is_ancestor_path(&anc.path, &new.path))
                    .all(|anc| {
                        (anc.required || anc.path == "[]")
                            && old_fields
                                .iter()
                                .any(|old| canonical_path(&old.path) == canonical_path(&anc.path))
                    });
                if mandatory_from_root {
                    changes.push(SchemaBreakingChange::AddedRequired { path: new.path.clone() });
                }
            }
        }
    }
    changes
}

/// The input or output fields `schema_json` describes, in display order, or
/// why `schema_json` does not read as a JSON Schema. An empty string yields
/// an empty list.
pub fn fields_of_schema(schema_json: &str) -> Result<Vec<SchemaField>, String> {
    static EMPTY: BTreeMap<String, SharedSchema> = BTreeMap::new();
    fields_of_schema_with_schemas(schema_json, &EMPTY)
}

/// [`fields_of_schema`], resolving `$ref` against project shared components.
pub fn fields_of_schema_with_schemas(
    schema_json: &str,
    schemas: &BTreeMap<String, SharedSchema>,
) -> Result<Vec<SchemaField>, String> {
    if schema_json.trim().is_empty() {
        return Ok(Vec::new());
    }
    let root: Value = crate::schemas::with_shared_schemas(schema_json, schemas)?;
    match &root {
        Value::Bool(_) => Ok(Vec::new()),
        Value::Object(_) => {
            let mut out = Vec::new();
            let mut visited = Vec::new();
            walk_root(&root, &root, &mut visited, &mut out);
            Ok(out)
        }
        _ => Err("a JSON Schema is a JSON object".into()),
    }
}

/// A starter JSON Schema read off an example JSON body or response, with
/// empty `"description"` fields on object properties ready to fill in.
pub fn infer_schema(value: &Value) -> Value {
    infer_node(value, false)
}

/// F13: generates a sample JSON value conforming to `schema_json`, using
/// `example`, `default`, `const`, `enum`, `allOf`, `oneOf` / `anyOf`,
/// internal `#/…` `$ref`s (stopping at cycles), and type / format defaults.
pub fn sample_of_schema(schema_json: &str) -> Result<Value, String> {
    static EMPTY: BTreeMap<String, SharedSchema> = BTreeMap::new();
    sample_of_schema_with_schemas(schema_json, &EMPTY)
}

/// [`sample_of_schema`], resolving `$ref` against project shared components.
pub fn sample_of_schema_with_schemas(
    schema_json: &str,
    schemas: &BTreeMap<String, SharedSchema>,
) -> Result<Value, String> {
    if schema_json.trim().is_empty() {
        return Err("the schema is empty".into());
    }
    let root: Value = crate::schemas::with_shared_schemas(schema_json, schemas)?;
    match &root {
        Value::Object(_) => {
            let mut visited = Vec::new();
            Ok(sample_node(&root, &root, &mut visited, 0))
        }
        _ => Err("a JSON Schema is a JSON object".into()),
    }
}

/// R8: generates a realistic fake JSON value conforming to `schema_json`,
/// deterministic for a given `seed` and honoring explicit schema values/ranges
/// plus field-name Faker inference.
pub fn mock_of_schema(schema_json: &str, seed: u64) -> Result<Value, String> {
    static EMPTY: BTreeMap<String, SharedSchema> = BTreeMap::new();
    mock_of_schema_with_schemas(schema_json, seed, &EMPTY)
}

/// [`mock_of_schema`], resolving `$ref` against project shared components.
pub fn mock_of_schema_with_schemas(
    schema_json: &str,
    seed: u64,
    schemas: &BTreeMap<String, SharedSchema>,
) -> Result<Value, String> {
    if schema_json.trim().is_empty() {
        return Err("the schema is empty".into());
    }
    let root: Value = crate::schemas::with_shared_schemas(schema_json, schemas)?;
    let Value::Object(_) = &root else {
        return Err("a JSON Schema is a JSON object".into());
    };
    let inputs = Inputs {
        now: 1_760_000_000_i64.saturating_add((seed % 86_400_000) as i64),
        draws: Draws::new(seed),
        ..Default::default()
    };
    let mut visited = Vec::new();
    Ok(mock_node(&root, &root, None, &inputs, &mut visited, 0))
}

fn mock_node(
    root: &Value,
    node: &Value,
    field_name: Option<&str>,
    inputs: &Inputs,
    visited: &mut Vec<String>,
    depth: usize,
) -> Value {
    if depth > MAX_DEPTH {
        return Value::Null;
    }
    let (resolved, pushed) = deref(root, node, visited);
    let (unwrapped, _) = unwrap_nullable(root, resolved);
    let (inner, inner_pushed) = if std::ptr::eq(unwrapped, resolved) {
        (resolved, 0)
    } else {
        deref(root, unwrapped, visited)
    };

    for key in ["example", "default", "const"] {
        if let Some(value) = node
            .get(key)
            .or_else(|| inner.get(key))
            .filter(|value| !value.is_null())
        {
            pop_visited(visited, inner_pushed + pushed);
            return value.clone();
        }
    }
    if let Some(values) = node.get("enum").or_else(|| inner.get("enum")).and_then(Value::as_array)
        && !values.is_empty()
    {
        let non_null: Vec<&Value> = values.iter().filter(|v| !v.is_null()).collect();
        let pool = if non_null.is_empty() {
            values.iter().collect::<Vec<_>>()
        } else {
            non_null
        };
        let idx = (inputs.draws.next() as usize) % pool.len();
        let chosen = pool[idx].clone();
        pop_visited(visited, inner_pushed + pushed);
        return chosen;
    }

    let mut properties = Vec::new();
    let mut required = HashSet::new();
    collect_object(root, inner, visited, &mut properties, &mut required);
    if !properties.is_empty() {
        let mut map = Map::new();
        for (name, prop) in properties {
            let value = mock_node(root, prop, Some(&name), inputs, visited, depth + 1);
            map.insert(name, value);
        }
        pop_visited(visited, inner_pushed + pushed);
        return Value::Object(map);
    }

    if let Some(branches) = union_branches(root, inner) {
        let non_null: Vec<&Value> = branches.iter().filter(|b| !is_null_branch(root, b)).collect();
        let pool = if non_null.is_empty() {
            branches.iter().collect::<Vec<_>>()
        } else {
            non_null
        };
        if !pool.is_empty() {
            let idx = (inputs.draws.next() as usize) % pool.len();
            let out = mock_node(root, pool[idx], field_name, inputs, visited, depth + 1);
            pop_visited(visited, inner_pushed + pushed);
            return out;
        }
    }

    let out = match primary_type(inner) {
        Some("array") => mock_array(root, node, inner, field_name, inputs, visited, depth),
        Some("string") => Value::String(mock_string(
            inner
                .get("format")
                .or_else(|| node.get("format"))
                .and_then(Value::as_str),
            field_name,
            inputs,
        )),
        Some("integer") => mock_integer(node, inner, inputs),
        Some("number") => mock_number(node, inner, inputs),
        Some("boolean") => json!(inputs.draws.next().is_multiple_of(2)),
        Some("null") => Value::Null,
        _ if inner.get("items").is_some() => mock_array(root, node, inner, field_name, inputs, visited, depth),
        _ => json!({}),
    };
    pop_visited(visited, inner_pushed + pushed);
    out
}

fn is_cycle_ref(node: &Value, visited: &[String]) -> bool {
    node.get("$ref")
        .and_then(Value::as_str)
        .and_then(|reference| reference.strip_prefix('#'))
        .map(|pointer| if pointer.is_empty() { "#" } else { pointer })
        .is_some_and(|key| visited.iter().any(|seen| seen == key))
}

fn mock_array(
    root: &Value,
    node: &Value,
    inner: &Value,
    field_name: Option<&str>,
    inputs: &Inputs,
    visited: &mut Vec<String>,
    depth: usize,
) -> Value {
    let Some(items) = inner.get("items") else {
        return json!([]);
    };
    let raw_min = inner
        .get("minItems")
        .or_else(|| node.get("minItems"))
        .and_then(Value::as_u64);
    if raw_min.is_none() && is_cycle_ref(items, visited) {
        return json!([]);
    }
    let min_items = raw_min.unwrap_or(1).clamp(1, 5);
    let max_items = inner
        .get("maxItems")
        .or_else(|| node.get("maxItems"))
        .and_then(Value::as_u64)
        .unwrap_or(2)
        .min(5)
        .max(min_items);
    let count = inputs.draws.between(min_items as i64, max_items as i64) as usize;
    let list = (0..count)
        .map(|_| mock_node(root, items, field_name, inputs, visited, depth + 1))
        .collect();
    Value::Array(list)
}

fn mock_integer(node: &Value, inner: &Value, inputs: &Inputs) -> Value {
    let min = inner
        .get("minimum")
        .or_else(|| node.get("minimum"))
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f.ceil() as i64)))
        .unwrap_or(1);
    let max = inner
        .get("maximum")
        .or_else(|| node.get("maximum"))
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f.floor() as i64)))
        .unwrap_or_else(|| min.saturating_add(999))
        .max(min);
    json!(inputs.draws.between(min, max))
}

fn mock_number(node: &Value, inner: &Value, inputs: &Inputs) -> Value {
    let min = inner
        .get("minimum")
        .or_else(|| node.get("minimum"))
        .and_then(Value::as_f64)
        .unwrap_or(1.0);
    let max = inner
        .get("maximum")
        .or_else(|| node.get("maximum"))
        .and_then(Value::as_f64)
        .unwrap_or(min + 999.0)
        .max(min);
    let frac = (inputs.draws.next() % 10_000) as f64 / 10_000.0;
    let rounded = ((min + (max - min) * frac) * 100.0).round() / 100.0;
    json!(rounded)
}

fn mock_string(format: Option<&str>, field_name: Option<&str>, inputs: &Inputs) -> String {
    let eval = |var: &str| faker::eval(var, inputs).unwrap_or_default();
    match format {
        Some("uuid") => return template::uuid(&inputs.draws),
        Some("email") => return eval("$randomEmail"),
        Some("uri" | "url") => return eval("$randomUrl"),
        Some("date-time") => return eval("$randomDateRecent"),
        Some("date") => {
            let ts = eval("$randomDateRecent");
            return ts.get(..10).unwrap_or("2026-01-01").to_string();
        }
        Some("ipv4") => return eval("$randomIP"),
        Some("ipv6") => return eval("$randomIPV6"),
        Some("hostname") => return eval("$randomDomainName"),
        _ => {}
    }

    let normalized = field_name
        .unwrap_or_default()
        .chars()
        .filter(|c| *c != '_' && *c != '-')
        .flat_map(char::to_lowercase)
        .collect::<String>();

    match normalized.as_str() {
        "email" => eval("$randomEmail"),
        "phone" | "mobile" | "tel" => eval("$randomPhoneNumber"),
        "avatar" | "photo" | "image" | "icon" => eval("$randomAvatarImage"),
        "url" | "link" | "website" | "href" => eval("$randomUrl"),
        name if name == "id" || name == "uuid" || name.ends_with("id") => template::uuid(&inputs.draws),
        "firstname" => eval("$randomFirstName"),
        "lastname" => eval("$randomLastName"),
        "username" | "login" => eval("$randomUserName"),
        "name" | "author" | "owner" => eval("$randomFullName"),
        "city" => eval("$randomCity"),
        "country" => eval("$randomCountry"),
        "address" | "street" => eval("$randomStreetAddress"),
        "company" | "org" => eval("$randomCompanyName"),
        "title" | "subject" => eval("$randomCatchPhrase"),
        "desc" | "bio" | "summary" | "note" | "content" | "message" | "body" => eval("$randomLoremSentence"),
        "currency" => eval("$randomCurrencyCode"),
        "color" => eval("$randomHexColor"),
        "ip" => eval("$randomIP"),
        "status" | "state" => {
            const STATES: [&str; 3] = ["active", "pending", "completed"];
            STATES[(inputs.draws.next() as usize) % STATES.len()].to_string()
        }
        _ => eval("$randomWord"),
    }
}

fn primary_type(node: &Value) -> Option<&str> {
    match node.get("type") {
        Some(Value::String(kind)) => Some(kind.as_str()),
        Some(Value::Array(kinds)) => kinds.iter().filter_map(Value::as_str).find(|kind| *kind != "null"),
        _ => None,
    }
}

fn sample_node(root: &Value, node: &Value, visited: &mut Vec<String>, depth: usize) -> Value {
    if depth > MAX_DEPTH {
        return Value::Null;
    }
    let (resolved, pushed) = deref(root, node, visited);
    let (unwrapped, _) = unwrap_nullable(root, resolved);
    let (inner, inner_pushed) = if std::ptr::eq(unwrapped, resolved) {
        (resolved, 0)
    } else {
        deref(root, unwrapped, visited)
    };

    for key in ["example", "default", "const"] {
        if let Some(value) = node
            .get(key)
            .or_else(|| inner.get(key))
            .filter(|value| !value.is_null())
        {
            pop_visited(visited, inner_pushed + pushed);
            return value.clone();
        }
    }
    if let Some(first) = node
        .get("enum")
        .or_else(|| inner.get("enum"))
        .and_then(Value::as_array)
        .and_then(|values| values.iter().find(|value| !value.is_null()).or_else(|| values.first()))
    {
        pop_visited(visited, inner_pushed + pushed);
        return first.clone();
    }

    let mut properties = Vec::new();
    let mut required = HashSet::new();
    collect_object(root, inner, visited, &mut properties, &mut required);
    if !properties.is_empty() {
        let mut map = Map::new();
        for (name, prop) in properties {
            map.insert(name, sample_node(root, prop, visited, depth + 1));
        }
        pop_visited(visited, inner_pushed + pushed);
        return Value::Object(map);
    }

    if let Some(branches) = union_branches(root, inner)
        && let Some(branch) = branches
            .iter()
            .find(|branch| !is_null_branch(root, branch))
            .or_else(|| branches.first())
    {
        let out = sample_node(root, branch, visited, depth + 1);
        pop_visited(visited, inner_pushed + pushed);
        return out;
    }

    let out = match primary_type(inner) {
        Some("array") => match inner.get("items") {
            Some(items) if !is_cycle_ref(items, visited) => json!([sample_node(root, items, visited, depth + 1)]),
            _ => json!([]),
        },
        Some("string") => match inner
            .get("format")
            .or_else(|| node.get("format"))
            .and_then(Value::as_str)
        {
            Some("date") => json!("2026-01-01"),
            Some("date-time") => json!("2026-01-01T00:00:00Z"),
            Some("uuid") => json!("00000000-0000-0000-0000-000000000000"),
            Some("email") => json!("user@example.com"),
            Some("uri" | "url") => json!("https://example.com"),
            _ => json!(""),
        },
        Some("integer" | "number") => inner
            .get("minimum")
            .or_else(|| node.get("minimum"))
            .cloned()
            .unwrap_or_else(|| json!(0)),
        Some("boolean") => json!(false),
        Some("null") => Value::Null,
        _ if inner.get("items").is_some() => match inner.get("items") {
            Some(items) if !is_cycle_ref(items, visited) => json!([sample_node(root, items, visited, depth + 1)]),
            _ => json!([]),
        },
        _ => json!({}),
    };
    pop_visited(visited, inner_pushed + pushed);
    out
}

fn infer_node(value: &Value, with_description: bool) -> Value {
    let mut map = match value {
        Value::Null => Map::from_iter([("type".into(), json!(["string", "null"]))]),
        Value::Bool(_) => Map::from_iter([("type".into(), json!("boolean"))]),
        Value::Number(number) if number.is_i64() || number.is_u64() => {
            Map::from_iter([("type".into(), json!("integer"))])
        }
        Value::Number(_) => Map::from_iter([("type".into(), json!("number"))]),
        Value::String(_) => Map::from_iter([("type".into(), json!("string"))]),
        Value::Array(items) => {
            let inner = items
                .first()
                .map(|first| infer_node(first, false))
                .unwrap_or_else(|| json!({}));
            Map::from_iter([("type".into(), json!("array")), ("items".into(), inner)])
        }
        Value::Object(fields) => {
            let properties: Map<String, Value> = fields
                .iter()
                .map(|(name, field)| (name.clone(), infer_node(field, true)))
                .collect();
            Map::from_iter([
                ("type".into(), json!("object")),
                ("properties".into(), Value::Object(properties)),
            ])
        }
    };
    if with_description {
        map.insert("description".into(), json!(""));
    }
    Value::Object(map)
}

/// `node` after following internal `#/…` `$ref`s that have not been entered
/// yet on `visited`. Returns the target schema and how many pointers were
/// pushed onto `visited` (so the caller can pop them after walking children).
fn deref<'a>(root: &'a Value, mut node: &'a Value, visited: &mut Vec<String>) -> (&'a Value, usize) {
    let mut pushed = 0;
    while let Some(reference) = node.get("$ref").and_then(Value::as_str) {
        let Some(pointer) = reference.strip_prefix('#') else {
            break;
        };
        let key = if pointer.is_empty() { "#" } else { pointer };
        if visited.iter().any(|seen| seen == key) {
            break;
        }
        let target = if pointer.is_empty() {
            Some(root)
        } else {
            root.pointer(pointer)
        };
        let Some(found) = target else {
            break;
        };
        visited.push(key.to_string());
        pushed += 1;
        node = found;
    }
    (node, pushed)
}

fn pop_visited(visited: &mut Vec<String>, count: usize) {
    visited.truncate(visited.len().saturating_sub(count));
}

fn is_null_branch(root: &Value, node: &Value) -> bool {
    let mut seen = Vec::new();
    let (resolved, _) = deref(root, node, &mut seen);
    resolved.get("type").and_then(Value::as_str) == Some("null")
}

/// Unwraps a 2-branch `anyOf` / `oneOf` where one branch is `{"type": "null"}`,
/// returning the non-null branch and marking it nullable.
fn unwrap_nullable<'a>(root: &'a Value, node: &'a Value) -> (&'a Value, bool) {
    for keyword in ["anyOf", "oneOf"] {
        if let Some(branches) = node.get(keyword).and_then(Value::as_array)
            && branches.len() == 2
        {
            if is_null_branch(root, &branches[0]) && !is_null_branch(root, &branches[1]) {
                return (&branches[1], true);
            }
            if is_null_branch(root, &branches[1]) && !is_null_branch(root, &branches[0]) {
                return (&branches[0], true);
            }
        }
    }
    (node, false)
}

/// Collects merged object `properties` (in order) and `required` names from
/// `node` and any `allOf` subschemas inside it.
fn collect_object<'a>(
    root: &'a Value,
    node: &'a Value,
    visited: &mut Vec<String>,
    properties: &mut Vec<(String, &'a Value)>,
    required: &mut HashSet<String>,
) {
    let (resolved, pushed) = deref(root, node, visited);
    let (inner, _) = unwrap_nullable(root, resolved);
    let (inner, inner_pushed) = if std::ptr::eq(inner, resolved) {
        (resolved, 0)
    } else {
        deref(root, inner, visited)
    };

    if let Some(req) = inner.get("required").and_then(Value::as_array) {
        for name in req.iter().filter_map(Value::as_str) {
            required.insert(name.to_string());
        }
    }
    if let Some(all_of) = inner.get("allOf").and_then(Value::as_array) {
        for sub in all_of {
            collect_object(root, sub, visited, properties, required);
        }
    }
    if let Some(props) = inner.get("properties").and_then(Value::as_object) {
        for (name, prop) in props {
            if let Some(slot) = properties.iter_mut().find(|(existing, _)| existing == name) {
                slot.1 = prop;
            } else {
                properties.push((name.clone(), prop));
            }
        }
    }

    pop_visited(visited, inner_pushed + pushed);
}

/// Polymorphic `oneOf` / `anyOf` branches (excluding the 2-branch nullable
/// case already unwrapped).
fn union_branches<'a>(root: &'a Value, node: &'a Value) -> Option<&'a [Value]> {
    for keyword in ["oneOf", "anyOf"] {
        if let Some(branches) = node.get(keyword).and_then(Value::as_array) {
            if branches.len() == 2 && (is_null_branch(root, &branches[0]) || is_null_branch(root, &branches[1])) {
                continue;
            }
            if !branches.is_empty() {
                return Some(branches.as_slice());
            }
        }
    }
    None
}

fn has_subfields(root: &Value, node: &Value, visited: &mut Vec<String>) -> bool {
    let mut props = Vec::new();
    let mut req = HashSet::new();
    collect_object(root, node, visited, &mut props, &mut req);
    if !props.is_empty() {
        return true;
    }
    let (resolved, pushed) = deref(root, node, visited);
    let (inner, _) = unwrap_nullable(root, resolved);
    let (inner, inner_pushed) = if std::ptr::eq(inner, resolved) {
        (resolved, 0)
    } else {
        deref(root, inner, visited)
    };
    let branches_have_props = union_branches(root, inner).is_some_and(|branches| {
        branches.iter().any(|branch| {
            let mut branch_props = Vec::new();
            let mut branch_req = HashSet::new();
            collect_object(root, branch, visited, &mut branch_props, &mut branch_req);
            !branch_props.is_empty()
        })
    });
    pop_visited(visited, inner_pushed + pushed);
    branches_have_props
}

fn type_label(root: &Value, original: &Value, resolved: &Value, extra_nullable: bool) -> String {
    let mut visited = Vec::new();
    type_label_depth(root, original, resolved, extra_nullable, &mut visited, 0)
}

fn type_label_depth(
    root: &Value,
    original: &Value,
    resolved: &Value,
    extra_nullable: bool,
    visited: &mut Vec<String>,
    depth: usize,
) -> String {
    if depth >= 6 {
        return "any".to_string();
    }
    let mut nullable = extra_nullable
        || original.get("nullable").and_then(Value::as_bool) == Some(true)
        || resolved.get("nullable").and_then(Value::as_bool) == Some(true);

    let mut base = match resolved.get("type") {
        Some(Value::String(kind)) if kind == "null" => "null".to_string(),
        Some(Value::String(kind)) => kind.clone(),
        Some(Value::Array(kinds)) => {
            let mut non_null = Vec::new();
            for kind in kinds.iter().filter_map(Value::as_str) {
                if kind == "null" {
                    nullable = true;
                } else {
                    non_null.push(kind);
                }
            }
            if non_null.is_empty() {
                "null".to_string()
            } else {
                non_null.join(" | ")
            }
        }
        _ => {
            if resolved.get("properties").is_some() || resolved.get("allOf").is_some() {
                "object".to_string()
            } else if resolved.get("items").is_some() {
                "array".to_string()
            } else if let Some(branches) = union_branches(root, resolved) {
                let mut names = Vec::new();
                for branch in branches {
                    let (target, pushed) = deref(root, branch, visited);
                    let label = target
                        .get("title")
                        .and_then(Value::as_str)
                        .filter(|title| !title.trim().is_empty())
                        .map(str::to_string)
                        .unwrap_or_else(|| type_label_depth(root, branch, target, false, visited, depth + 1));
                    pop_visited(visited, pushed);
                    if !label.is_empty() && !names.contains(&label) {
                        names.push(label);
                    }
                }
                if names.is_empty() {
                    "any".to_string()
                } else {
                    names.join(" | ")
                }
            } else if resolved.get("enum").is_some() {
                "enum".to_string()
            } else {
                "any".to_string()
            }
        }
    };

    if base == "array"
        && let Some(items) = resolved.get("items")
    {
        let (target, pushed1) = deref(root, items, visited);
        let (target, item_nullable) = unwrap_nullable(root, target);
        let (target, pushed2) = if std::ptr::eq(target, resolved) {
            (target, 0)
        } else {
            deref(root, target, visited)
        };
        let inner = type_label_depth(root, items, target, item_nullable, visited, depth + 1);
        pop_visited(visited, pushed1 + pushed2);
        base = format!("array<{inner}>");
    } else if let Some(format) = resolved
        .get("format")
        .or_else(|| original.get("format"))
        .and_then(Value::as_str)
        .filter(|format| !format.trim().is_empty())
    {
        base = format!("{base} ({format})");
    }

    if nullable && base != "null" && !base.ends_with('?') {
        base.push('?');
    }
    base
}

fn compact_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn description_of(original: &Value, resolved: &Value) -> String {
    let own = original
        .get("description")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let target = resolved
        .get("description")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let mut parts: Vec<String> = Vec::new();
    if let Some(desc) = own.or(target) {
        parts.push(desc.to_string());
    }
    if let Some(values) = resolved
        .get("enum")
        .or_else(|| original.get("enum"))
        .and_then(Value::as_array)
        .filter(|values| !values.is_empty())
    {
        let listed: Vec<String> = values.iter().take(12).map(compact_value).collect();
        let more = if values.len() > 12 { ", …" } else { "" };
        parts.push(format!("enum: {}{more}", listed.join(" | ")));
    }
    if let Some(default) = resolved
        .get("default")
        .or_else(|| original.get("default"))
        .filter(|value| !value.is_null())
    {
        parts.push(format!("default: {}", compact_value(default)));
    }
    parts.join(" · ")
}

fn walk_root(root: &Value, node: &Value, visited: &mut Vec<String>, out: &mut Vec<SchemaField>) {
    let (resolved, pushed) = deref(root, node, visited);
    let (unwrapped, nullable) = unwrap_nullable(root, resolved);
    let (inner, inner_pushed) = if std::ptr::eq(unwrapped, resolved) {
        (resolved, 0)
    } else {
        deref(root, unwrapped, visited)
    };

    let is_array = inner.get("type").and_then(Value::as_str) == Some("array") || inner.get("items").is_some();
    if is_array {
        let kind = type_label(root, node, inner, nullable);
        let description = description_of(node, inner);
        out.push(SchemaField {
            name: "[]".into(),
            path: "[]".into(),
            depth: 0,
            kind,
            required: false,
            description,
        });
        if let Some(items) = inner.get("items") {
            walk_children(root, items, "[]", 1, visited, out);
        }
        pop_visited(visited, inner_pushed + pushed);
        return;
    }

    let before = out.len();
    walk_children(root, inner, "", 0, visited, out);
    // A root scalar schema (`{"type": "string", "description": "JWT"}`): show
    // one row for the body itself when there were no object properties.
    if out.len() == before {
        let kind = type_label(root, node, inner, nullable);
        let description = description_of(node, inner);
        if kind != "object" || !description.is_empty() {
            out.push(SchemaField {
                name: "(body)".into(),
                path: String::new(),
                depth: 0,
                kind,
                required: false,
                description,
            });
        }
    }

    pop_visited(visited, inner_pushed + pushed);
}

fn walk_children(
    root: &Value,
    node: &Value,
    prefix: &str,
    depth: usize,
    visited: &mut Vec<String>,
    out: &mut Vec<SchemaField>,
) {
    if depth > MAX_DEPTH {
        return;
    }
    let mut properties = Vec::new();
    let mut required = HashSet::new();
    collect_object(root, node, visited, &mut properties, &mut required);

    for (name, prop) in properties {
        let is_req = required.contains(&name);
        walk_property(root, &name, prop, is_req, prefix, depth, visited, out);
    }

    let (resolved, pushed) = deref(root, node, visited);
    let (unwrapped, _) = unwrap_nullable(root, resolved);
    let (inner, inner_pushed) = if std::ptr::eq(unwrapped, resolved) {
        (resolved, 0)
    } else {
        deref(root, unwrapped, visited)
    };
    if let Some(branches) = union_branches(root, inner) {
        let any_structured = branches.iter().any(|branch| has_subfields(root, branch, visited));
        if any_structured {
            for (index, branch) in branches.iter().enumerate() {
                let (branch_resolved, branch_pushed) = deref(root, branch, visited);
                let title = branch_resolved
                    .get("title")
                    .or_else(|| branch.get("title"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|title| !title.is_empty());
                let label = match title {
                    Some(title) => format!("#{} {title}", index + 1),
                    None => format!("#{}", index + 1),
                };
                let branch_path = if prefix.is_empty() {
                    label.clone()
                } else {
                    format!("{prefix}.{label}")
                };
                out.push(SchemaField {
                    name: label,
                    path: branch_path.clone(),
                    depth,
                    kind: type_label(root, branch, branch_resolved, false),
                    required: false,
                    description: description_of(branch, branch_resolved),
                });
                walk_children(root, branch_resolved, &branch_path, depth + 1, visited, out);
                pop_visited(visited, branch_pushed);
            }
        }
    }
    pop_visited(visited, inner_pushed + pushed);
}

#[allow(clippy::too_many_arguments)]
fn walk_property(
    root: &Value,
    name: &str,
    prop: &Value,
    required: bool,
    prefix: &str,
    depth: usize,
    visited: &mut Vec<String>,
    out: &mut Vec<SchemaField>,
) {
    let (resolved, pushed) = deref(root, prop, visited);
    let (unwrapped, nullable) = unwrap_nullable(root, resolved);
    let (inner, inner_pushed) = if std::ptr::eq(unwrapped, resolved) {
        (resolved, 0)
    } else {
        deref(root, unwrapped, visited)
    };

    let is_array = inner.get("type").and_then(Value::as_str) == Some("array") || inner.get("items").is_some();
    let items_structured = is_array
        && inner
            .get("items")
            .is_some_and(|items| has_subfields(root, items, visited));

    let shown_name = if items_structured {
        format!("{name}[]")
    } else {
        name.to_string()
    };
    let path = match (prefix.is_empty(), items_structured) {
        (true, true) => format!("{name}[]"),
        (true, false) => name.to_string(),
        (false, true) => format!("{prefix}.{name}[]"),
        (false, false) => format!("{prefix}.{name}"),
    };
    let kind = type_label(root, prop, inner, nullable);
    let description = description_of(prop, inner);

    out.push(SchemaField {
        name: shown_name,
        path: path.clone(),
        depth,
        kind,
        required,
        description,
    });

    if depth < MAX_DEPTH {
        if items_structured {
            if let Some(items) = inner.get("items") {
                walk_children(root, items, &path, depth + 1, visited, out);
            }
        } else {
            walk_children(root, inner, &path, depth + 1, visited, out);
        }
    }

    pop_visited(visited, inner_pushed + pushed);
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn nested_objects_arrays_and_refs_become_an_indented_field_list() {
        let schema = json!({
            "type": "object",
            "required": ["email", "items"],
            "properties": {
                "email": {
                    "type": "string",
                    "format": "email",
                    "description": "Account email"
                },
                "nickname": {
                    "anyOf": [
                        { "type": "string" },
                        { "type": "null" }
                    ],
                    "description": "Optional handle"
                },
                "role": {
                    "type": "string",
                    "enum": ["admin", "member"],
                    "default": "member",
                    "description": "Access level"
                },
                "items": {
                    "type": "array",
                    "description": "Line items",
                    "items": { "$ref": "#/$defs/LineItem" }
                }
            },
            "$defs": {
                "LineItem": {
                    "allOf": [
                        {
                            "type": "object",
                            "required": ["sku"],
                            "properties": {
                                "sku": { "type": "string", "description": "Product SKU" }
                            }
                        },
                        {
                            "type": "object",
                            "properties": {
                                "qty": { "type": "integer", "format": "int32", "default": 1 }
                            }
                        }
                    ]
                }
            }
        });

        let fields = fields_of_schema(&schema.to_string()).expect("valid schema");
        assert_eq!(
            fields,
            vec![
                SchemaField {
                    name: "email".into(),
                    path: "email".into(),
                    depth: 0,
                    kind: "string (email)".into(),
                    required: true,
                    description: "Account email".into(),
                },
                SchemaField {
                    name: "nickname".into(),
                    path: "nickname".into(),
                    depth: 0,
                    kind: "string?".into(),
                    required: false,
                    description: "Optional handle".into(),
                },
                SchemaField {
                    name: "role".into(),
                    path: "role".into(),
                    depth: 0,
                    kind: "string".into(),
                    required: false,
                    description: "Access level · enum: admin | member · default: member".into(),
                },
                SchemaField {
                    name: "items[]".into(),
                    path: "items[]".into(),
                    depth: 0,
                    kind: "array<object>".into(),
                    required: true,
                    description: "Line items".into(),
                },
                SchemaField {
                    name: "sku".into(),
                    path: "items[].sku".into(),
                    depth: 1,
                    kind: "string".into(),
                    required: true,
                    description: "Product SKU".into(),
                },
                SchemaField {
                    name: "qty".into(),
                    path: "items[].qty".into(),
                    depth: 1,
                    kind: "integer (int32)".into(),
                    required: false,
                    description: "default: 1".into(),
                },
            ]
        );
    }

    #[test]
    fn recursive_refs_stop_without_looping() {
        let schema = json!({
            "$ref": "#/$defs/Node",
            "$defs": {
                "Node": {
                    "type": "object",
                    "required": ["name"],
                    "properties": {
                        "name": { "type": "string" },
                        "children": {
                            "type": "array",
                            "items": { "$ref": "#/$defs/Node" }
                        }
                    }
                }
            }
        });

        let fields = fields_of_schema(&schema.to_string()).expect("recursive schema terminates");
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].name, "name");
        assert_eq!(fields[1].name, "children");
        assert_eq!(fields[1].kind, "array<object>");
    }

    #[test]
    fn a_top_level_array_shows_its_root_and_item_fields() {
        let schema = json!({
            "type": "array",
            "description": "Users on this page",
            "items": {
                "type": "object",
                "required": ["id"],
                "properties": {
                    "id": { "type": "integer", "description": "User ID" }
                }
            }
        });

        let fields = fields_of_schema(&schema.to_string()).expect("array schema");
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].name, "[]");
        assert_eq!(fields[0].kind, "array<object>");
        assert_eq!(fields[0].description, "Users on this page");
        assert_eq!(fields[1].name, "id");
        assert_eq!(fields[1].depth, 1);
        assert!(fields[1].required);
    }

    #[test]
    fn inferring_a_schema_leaves_empty_descriptions_on_properties() {
        let example = json!({
            "user": "ann",
            "active": true,
            "roles": ["admin"]
        });
        let schema = infer_schema(&example);
        assert_eq!(
            schema,
            json!({
                "type": "object",
                "properties": {
                    "user": { "type": "string", "description": "" },
                    "active": { "type": "boolean", "description": "" },
                    "roles": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": ""
                    }
                }
            })
        );
    }

    #[test]
    fn sample_of_schema_builds_nested_json_from_types_defaults_and_refs() {
        let schema = json!({
            "type": "object",
            "allOf": [
                { "$ref": "#/$defs/Base" }
            ],
            "properties": {
                "email": { "type": "string", "format": "email" },
                "role": { "type": "string", "enum": ["admin", "member"] },
                "count": { "type": "integer", "minimum": 1 },
                "active": { "type": "boolean", "default": true },
                "items": {
                    "type": "array",
                    "items": { "$ref": "#/$defs/Item" }
                }
            },
            "$defs": {
                "Base": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "string", "format": "uuid" }
                    }
                },
                "Item": {
                    "type": "object",
                    "properties": {
                        "sku": { "type": "string", "example": "A-1" },
                        "qty": { "type": "integer" }
                    }
                }
            }
        });
        let sample = sample_of_schema(&schema.to_string()).expect("valid schema");
        assert_eq!(
            sample,
            json!({
                "id": "00000000-0000-0000-0000-000000000000",
                "email": "user@example.com",
                "role": "admin",
                "count": 1,
                "active": true,
                "items": [
                    {
                        "sku": "A-1",
                        "qty": 0
                    }
                ]
            })
        );
    }

    #[test]
    fn breaking_changes_lists_removed_type_changed_and_newly_required_fields() {
        let old = json!({
            "type": "object",
            "required": ["id"],
            "properties": {
                "id": { "type": "integer" },
                "name": { "type": "string" },
                "legacy": { "type": "boolean" }
            }
        });
        let new = json!({
            "type": "object",
            "required": ["id", "name", "tenant"],
            "properties": {
                "id": { "type": "string" },
                "name": { "type": "string" },
                "tenant": { "type": "string" }
            }
        });
        assert_eq!(
            breaking_changes_of_schema(&old.to_string(), &new.to_string()),
            vec![
                SchemaBreakingChange::TypeChanged {
                    path: "id".into(),
                    from: "integer".into(),
                    to: "string".into(),
                },
                SchemaBreakingChange::RemovedField { path: "legacy".into() },
                SchemaBreakingChange::AddedRequired { path: "name".into() },
                SchemaBreakingChange::AddedRequired { path: "tenant".into() },
            ]
        );

        // First-time schema addition does not flag required fields as breaking.
        assert!(breaking_changes_of_schema("", &new.to_string()).is_empty());

        // Removing a parent object only reports the parent once, and adding an
        // optional parent object with required subfields is not breaking.
        let nested_old = json!({
            "type": "object",
            "properties": {
                "user": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "integer" },
                        "email": { "type": "string" }
                    }
                }
            }
        });
        let nested_new = json!({
            "type": "object",
            "properties": {
                "filter": {
                    "type": "object",
                    "required": ["keyword"],
                    "properties": {
                        "keyword": { "type": "string" }
                    }
                }
            }
        });
        assert_eq!(
            breaking_changes_of_schema(&nested_old.to_string(), &nested_new.to_string()),
            vec![SchemaBreakingChange::RemovedField { path: "user".into() }]
        );
    }

    #[test]
    fn mock_of_schema_infers_faker_respects_constraints_and_is_deterministic() {
        let schema = json!({
            "type": "object",
            "$defs": {
                "Node": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" },
                        "next": { "$ref": "#/$defs/Node" }
                    }
                }
            },
            "properties": {
                "id": { "type": "string" },
                "email": { "type": "string" },
                "phone": { "type": "string" },
                "city": { "type": "string" },
                "company": { "type": "string" },
                "homepage": { "type": "string", "format": "uri" },
                "role": { "type": "string", "enum": ["admin", "member"] },
                "version": { "type": "string", "const": "v2" },
                "age": { "type": "integer", "minimum": 21, "maximum": 30 },
                "tags": {
                    "type": "array",
                    "minItems": 2,
                    "maxItems": 3,
                    "items": { "type": "string" }
                },
                "tree": { "$ref": "#/$defs/Node" }
            }
        })
        .to_string();

        let first = mock_of_schema(&schema, 123).expect("mock 123");
        let again = mock_of_schema(&schema, 123).expect("same seed");
        let other = mock_of_schema(&schema, 456).expect("mock 456");
        assert_eq!(first, again);
        assert_ne!(first, other);

        let id = first["id"].as_str().expect("id");
        assert_eq!(id.split('-').count(), 5, "uuid id: {id}");
        assert!(first["email"].as_str().expect("email").contains('@'));
        assert!(first["homepage"].as_str().expect("url").starts_with("https://"));
        assert!(matches!(first["role"].as_str(), Some("admin" | "member")));
        assert_eq!(first["version"], json!("v2"));
        let age = first["age"].as_i64().expect("age");
        assert!((21..=30).contains(&age));
        let tags = first["tags"].as_array().expect("tags");
        assert!((2..=3).contains(&tags.len()));
    }

    #[test]
    fn shared_schemas_resolve_in_fields_sample_mock_and_cyclic_array_type_label() {
        let schemas = BTreeMap::from([
            (
                "TreeNode".to_string(),
                SharedSchema {
                    description: "Recursive tree".into(),
                    schema: r##"{"type":"object","required":["name","children"],"properties":{"name":{"type":"string"},"children":{"type":"array","items":{"$ref":"#/components/schemas/TreeNode"}}}}"##.into(),
                },
            ),
            (
                "NodeList".to_string(),
                SharedSchema {
                    description: "Direct cyclic array".into(),
                    schema: r##"{"type":"object","properties":{"items":{"type":"array","items":{"$ref":"#/components/schemas/ListSelf"}}}}"##.into(),
                },
            ),
            (
                "ListSelf".to_string(),
                SharedSchema {
                    description: String::new(),
                    schema: r##"{"type":"array","items":{"$ref":"#/components/schemas/ListSelf"}}"##.into(),
                },
            ),
        ]);

        let tree_ref = r##"{"$ref":"#/components/schemas/TreeNode"}"##;
        let fields = fields_of_schema_with_schemas(tree_ref, &schemas).expect("fields");
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].name, "name");
        assert_eq!(fields[1].kind, "array<object>");

        let list_fields = fields_of_schema_with_schemas(r##"{"$ref":"#/components/schemas/NodeList"}"##, &schemas)
            .expect("cyclic array fields terminate");
        assert_eq!(list_fields[0].name, "items");
        assert!(list_fields[0].kind.starts_with("array<"));

        let sample = sample_of_schema_with_schemas(tree_ref, &schemas).expect("sample");
        let mock = mock_of_schema_with_schemas(tree_ref, 42, &schemas).expect("mock");
        let validator = crate::schema_cache::validator_with_schemas(tree_ref, &schemas).expect("validator");
        assert!(validator.is_valid(&sample), "sample should validate: {sample}");
        assert!(validator.is_valid(&mock), "mock should validate: {mock}");
    }
}
