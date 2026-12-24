//! R12 (remainder): GraphQL SDL importer (`Queries`, `Mutations`,
//! `Subscriptions` folders of `ContentType::GraphQl` requests).

use super::{ImportBundle, ImportItem};
use crate::format::json as pretty_json;
use crate::graphql::GraphQlBody;
use crate::graphql_format::format_query;
use crate::graphql_schema::{FieldDef, Schema, TypeDef};
use crate::model::{ContentType, FolderSettings, HttpMethod, HttpRequest};
use serde_json::{Map, Value};

const MAX_SELECTION_DEPTH: usize = 3;
const MAX_INPUT_DEPTH: usize = 3;

pub(super) fn parse(text: &str) -> ImportBundle {
    let Ok(schema) = Schema::from_sdl(text) else {
        return ImportBundle::default();
    };
    let mut items = Vec::new();
    for (op_kind, root_name, folder_name) in [
        ("query", schema.query.as_deref(), "Queries"),
        ("mutation", schema.mutation.as_deref(), "Mutations"),
        ("subscription", schema.subscription.as_deref(), "Subscriptions"),
    ] {
        let Some(root_name) = root_name else { continue };
        let Some(root_def) = schema.types.get(root_name) else {
            continue;
        };
        let children: Vec<ImportItem> = root_def
            .fields
            .iter()
            .filter(|f| !f.name.starts_with("__"))
            .map(|field| build_operation(op_kind, field, &schema))
            .collect();
        if !children.is_empty() {
            items.push(ImportItem::Folder {
                name: folder_name.to_string(),
                children,
                settings: FolderSettings::default(),
            });
        }
    }
    if items.is_empty() {
        return ImportBundle::default();
    }
    ImportBundle {
        items,
        environment: vec![("baseUrl".into(), String::new())],
        ..Default::default()
    }
}

fn pascal_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for part in name.split('_').filter(|p| !p.is_empty()) {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    if out.is_empty() { "Operation".into() } else { out }
}

fn build_operation(op_kind: &str, field: &FieldDef, schema: &Schema) -> ImportItem {
    let op_name = pascal_case(&field.name);
    let mut vars_map = Map::new();
    let var_decls: Vec<String> = field
        .args
        .iter()
        .map(|arg| {
            let mut seen = Vec::new();
            vars_map.insert(
                arg.name.clone(),
                default_value(&arg.type_ref.display, schema, 0, &mut seen),
            );
            format!("${}: {}", arg.name, arg.type_ref.display)
        })
        .collect();
    let call_args: Vec<String> = field.args.iter().map(|a| format!("{}: ${}", a.name, a.name)).collect();

    let mut query = String::from(op_kind);
    query.push(' ');
    query.push_str(&op_name);
    if !var_decls.is_empty() {
        query.push('(');
        query.push_str(&var_decls.join(", "));
        query.push(')');
    }
    query.push_str(" { ");
    query.push_str(&field.name);
    if !call_args.is_empty() {
        query.push('(');
        query.push_str(&call_args.join(", "));
        query.push(')');
    }
    let mut seen_types = Vec::new();
    let selection = build_selection(&field.type_ref.named, schema, 0, &mut seen_types);
    if !selection.is_empty() {
        query.push_str(" { ");
        query.push_str(&selection);
        query.push_str(" }");
    }
    query.push_str(" }");

    let formatted = format_query(&query).unwrap_or(query);
    let variables = if vars_map.is_empty() {
        String::new()
    } else {
        pretty_json(&Value::Object(vars_map))
    };
    let gql_body = GraphQlBody {
        query: formatted,
        variables,
        operation_name: op_name,
    };

    ImportItem::Api {
        name: field.name.clone(),
        request: Box::new(HttpRequest {
            method: HttpMethod::Post,
            uri: "{{baseUrl}}/graphql".into(),
            content_type: ContentType::GraphQl,
            description: field.description.clone(),
            body: gql_body.to_body(),
            ..Default::default()
        }),
    }
}

fn default_value(display: &str, schema: &Schema, depth: usize, seen: &mut Vec<String>) -> Value {
    let trimmed = display.trim().trim_end_matches('!');
    if let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return Value::Array(vec![default_value(inner, schema, depth, seen)]);
    }
    match trimmed {
        "Int" => Value::Number(0.into()),
        "Float" => serde_json::json!(0.0),
        "Boolean" => Value::Bool(false),
        "String" | "ID" => Value::String(String::new()),
        name => match schema.types.get(name) {
            Some(def) if def.kind == "ENUM" => {
                Value::String(def.enum_values.first().map(|(v, _)| v.clone()).unwrap_or_default())
            }
            Some(def) if def.kind == "INPUT_OBJECT" => {
                if depth >= MAX_INPUT_DEPTH || seen.iter().any(|s| s == name) {
                    return Value::Object(Map::new());
                }
                seen.push(name.to_string());
                let mut obj = Map::new();
                for f in &def.input_fields {
                    obj.insert(
                        f.name.clone(),
                        default_value(&f.type_ref.display, schema, depth + 1, seen),
                    );
                }
                seen.pop();
                Value::Object(obj)
            }
            _ => Value::String(String::new()),
        },
    }
}

fn needs_selection(type_name: &str, schema: &Schema) -> bool {
    let Some(def) = schema.types.get(type_name) else {
        return false;
    };
    matches!(def.kind.as_str(), "OBJECT" | "INTERFACE" | "UNION")
}

fn build_selection(type_name: &str, schema: &Schema, depth: usize, seen: &mut Vec<String>) -> String {
    let Some(def) = schema.types.get(type_name) else {
        return String::new();
    };
    if !matches!(def.kind.as_str(), "OBJECT" | "INTERFACE" | "UNION") {
        return String::new();
    }
    if depth >= MAX_SELECTION_DEPTH || seen.iter().any(|t| t == type_name) {
        return "__typename".to_string();
    }
    seen.push(type_name.to_string());
    let parts = collect_selection_parts(def, schema, depth, seen);
    seen.pop();
    if parts.is_empty() {
        "__typename".to_string()
    } else {
        parts.join(" ")
    }
}

fn collect_selection_parts(def: &TypeDef, schema: &Schema, depth: usize, seen: &mut Vec<String>) -> Vec<String> {
    let mut parts = Vec::new();
    if matches!(def.kind.as_str(), "INTERFACE" | "UNION") {
        parts.push("__typename".to_string());
    }
    for field in &def.fields {
        if field.name.starts_with("__") {
            continue;
        }
        if field.args.iter().any(|a| a.type_ref.display.trim_end().ends_with('!')) {
            continue;
        }
        if needs_selection(&field.type_ref.named, schema) {
            if depth + 1 < MAX_SELECTION_DEPTH && !seen.iter().any(|t| t == &field.type_ref.named) {
                let inner = build_selection(&field.type_ref.named, schema, depth + 1, seen);
                if !inner.is_empty() {
                    parts.push(format!("{} {{ {inner} }}", field.name));
                }
            }
        } else {
            parts.push(field.name.clone());
        }
    }
    if matches!(def.kind.as_str(), "INTERFACE" | "UNION") && depth + 1 < MAX_SELECTION_DEPTH {
        for member in &def.possible_types {
            if seen.iter().any(|t| t == member) {
                continue;
            }
            let inner = build_selection(member, schema, depth + 1, seen);
            if !inner.is_empty() {
                parts.push(format!("... on {member} {{ {inner} }}"));
            }
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graphql::GraphQlBody;

    #[test]
    fn imports_queries_mutations_subscriptions_with_cyclic_and_input_guards() {
        let sdl = r#"
            enum Role { ADMIN GUEST }
            input NodeFilter {
                label: String
                parent: NodeFilter
            }
            interface Node {
                id: ID!
            }
            type User implements Node {
                id: ID!
                name: String!
                role: Role
                friends: [User!]!
                bestFriend: User
            }
            type Query {
                "Fetch a user"
                user(id: ID!, filter: NodeFilter): User
                ping: String
            }
            type Mutation {
                rename(id: ID!, name: String!): User
            }
            type Subscription {
                userChanged(id: ID!): User
            }
        "#;

        let bundle = parse(sdl);
        assert_eq!(bundle.environment, vec![("baseUrl".into(), String::new())]);
        assert_eq!(bundle.items.len(), 3);
        let ImportItem::Folder { name, children, .. } = &bundle.items[0] else {
            panic!("Queries folder");
        };
        assert_eq!(name, "Queries");
        assert_eq!(children.len(), 2);

        let ImportItem::Api { name, request } = &children[0] else {
            panic!("user api");
        };
        assert_eq!(name, "user");
        assert_eq!(request.method, HttpMethod::Post);
        assert_eq!(request.uri, "{{baseUrl}}/graphql");
        assert_eq!(request.content_type, ContentType::GraphQl);
        assert_eq!(request.description, "Fetch a user");

        let gql = GraphQlBody::read(&request.body);
        assert_eq!(gql.operation_name, "User");
        assert!(gql.query.contains("query User($id: ID!, $filter: NodeFilter)"));
        assert!(gql.query.contains("user(id: $id, filter: $filter)"));
        assert!(gql.query.contains("id"));
        assert!(gql.query.contains("name"));
        assert!(gql.query.contains("role"));
        let vars: Value = serde_json::from_str(&gql.variables).expect("vars json");
        assert_eq!(vars["id"], "");
        assert_eq!(vars["filter"]["label"], "");
        assert_eq!(vars["filter"]["parent"], serde_json::json!({}));

        let ImportItem::Api { request: ping_req, .. } = &children[1] else {
            panic!("ping");
        };
        let ping_gql = GraphQlBody::read(&ping_req.body);
        assert!(!ping_gql.query.contains("ping {"));

        let ImportItem::Folder { name: mut_name, .. } = &bundle.items[1] else {
            panic!("Mutations folder");
        };
        assert_eq!(mut_name, "Mutations");
        let ImportItem::Folder { name: sub_name, .. } = &bundle.items[2] else {
            panic!("Subscriptions folder");
        };
        assert_eq!(sub_name, "Subscriptions");
    }
}
