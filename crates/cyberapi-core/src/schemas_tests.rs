use super::*;
use crate::assertions::Assertion;
use crate::model::{ApiSetting, ProjectSettings};
use crate::tree::TreeData;
use crate::{CollectionId, ItemId};

fn sample_shared() -> BTreeMap<String, SharedSchema> {
    BTreeMap::from([
        (
            "User".to_string(),
            SharedSchema {
                description: "User account".to_string(),
                schema: r##"{"type":"object","required":["id","email"],"properties":{"id":{"type":"string"},"email":{"type":"string","format":"email"},"profile":{"$ref":"#/components/schemas/UserProfile"}}}"##.to_string(),
            },
        ),
        (
            "UserProfile".to_string(),
            SharedSchema {
                description: "Extended profile".to_string(),
                schema: r#"{"type":"object","properties":{"bio":{"type":"string"}}}"#.to_string(),
            },
        ),
        (
            "TreeNode".to_string(),
            SharedSchema {
                description: "Recursive tree node".to_string(),
                schema: r##"{"type":"object","required":["name"],"properties":{"name":{"type":"string"},"children":{"type":"array","items":{"$ref":"#/components/schemas/TreeNode"}}}}"##.to_string(),
            },
        ),
    ])
}

#[test]
fn valid_schema_names_follow_openapi_token_rules() {
    assert!(is_valid_schema_name("User"));
    assert!(is_valid_schema_name("v1.User_Profile-2"));
    assert!(!is_valid_schema_name(""));
    assert!(!is_valid_schema_name("."));
    assert!(!is_valid_schema_name(".."));
    assert!(!is_valid_schema_name("User Profile"));
    assert!(!is_valid_schema_name("User/Item"));
    assert!(!is_valid_schema_name("User#1"));
}

#[test]
fn with_shared_schemas_injects_components_and_definitions_without_overwriting_local() {
    let shared = sample_shared();
    let untouched = with_shared_schemas(r#"{"type":"object"}"#, &shared).expect("plain");
    assert!(untouched.get("components").is_none());

    let raw = r##"{"$ref":"#/components/schemas/User"}"##;
    let resolved = with_shared_schemas(raw, &shared).expect("resolved");
    assert!(resolved["components"]["schemas"]["User"].is_object());
    assert!(resolved["components"]["schemas"]["UserProfile"].is_object());
    assert!(resolved.get("definitions").is_none());

    let def_raw = r##"{"$ref":"#/definitions/User"}"##;
    let with_defs = with_shared_schemas(def_raw, &shared).expect("definitions");
    assert!(with_defs["definitions"]["User"].is_object());

    let local_override =
        r##"{"$ref":"#/components/schemas/User","components":{"schemas":{"User":{"type":"string"}}}}"##;
    let kept_local = with_shared_schemas(local_override, &shared).expect("local override");
    assert_eq!(kept_local["components"]["schemas"]["User"]["type"], "string");
    assert!(kept_local["components"]["schemas"]["UserProfile"].is_object());
}

#[test]
fn with_shared_schemas_ignores_invalid_sibling_entries_and_validates_cyclic_schemas() {
    let mut shared = sample_shared();
    shared.insert(
        "BrokenDraft".to_string(),
        SharedSchema {
            description: String::new(),
            schema: "{not json".to_string(),
        },
    );
    let tree_ref = r##"{"$ref":"#/components/schemas/TreeNode"}"##;
    assert!(validate_schema_source(tree_ref, &shared).is_ok());

    let validator = crate::schema_cache::validator_with_schemas(tree_ref, &shared).expect("compile cycle");
    assert!(validator.is_valid(&serde_json::json!({
        "name": "root",
        "children": [
            { "name": "leaf", "children": [] }
        ]
    })));
    assert!(!validator.is_valid(&serde_json::json!({
        "name": "root",
        "children": [
            { "children": [] }
        ]
    })));
}

#[test]
fn rename_schema_respects_prefix_boundary_and_rewrites_all_locations() {
    let mut settings = ProjectSettings {
        schemas: sample_shared(),
        ..Default::default()
    };
    settings.schemas.insert(
        "Order".to_string(),
        SharedSchema {
            description: String::new(),
            schema: r##"{"type":"object","properties":{"owner":{"$ref":"#/components/schemas/User"},"profile":{"$ref":"#/components/schemas/UserProfile"}}}"##.to_string(),
        },
    );

    let cid = CollectionId::new("c1");
    let api_id = ItemId::new("a1");
    let mut tree = TreeData {
        settings: settings.clone(),
        folders: Vec::new(),
        apis: vec![ApiSetting {
            id: api_id,
            collection: cid,
            name: "Create Order".to_string(),
            request: HttpRequest {
                request_schema: Some(r##"{"$ref":"#/components/schemas/User"}"##.to_string()),
                assertions: vec![Assertion {
                    enabled: true,
                    subject: Subject::Schema,
                    target: String::new(),
                    op: crate::assertions::Op::Conforms,
                    expected: "{\n    \"allOf\": [\n        {\n            \"$ref\": \"#/definitions/User/properties/id\"\n        },\n        {\n            \"$ref\": \"#/components/schemas/UserProfile\"\n        }\n    ]\n}".to_string(),
                    imported: false,
                }],
                ..Default::default()
            },
            ..Default::default()
        }],
        top_order: Vec::new(),
    };

    let usages = find_schema_usages(&tree, "User");
    assert_eq!(usages.len(), 3);
    assert!(usages.iter().any(|u| u.kind == SchemaUsageKind::ApiRequestSchema));
    assert!(
        usages
            .iter()
            .any(|u| u.kind == SchemaUsageKind::ApiAssertion { assertion_index: 0 })
    );
    assert!(usages.iter().any(|u| {
        u.kind
            == SchemaUsageKind::SharedSchema {
                schema_name: "Order".to_string(),
            }
    }));

    let rewritten = rename_schema_in_project(&mut settings, &mut tree, "User", "Account").expect("rename");
    assert_eq!(rewritten, 3);
    assert!(!settings.schemas.contains_key("User"));
    assert!(settings.schemas.contains_key("Account"));
    assert!(settings.schemas.contains_key("UserProfile"));

    assert_eq!(
        tree.apis[0].request.request_schema.as_deref(),
        Some(r##"{"$ref":"#/components/schemas/Account"}"##)
    );
    let assertion_expected = &tree.apis[0].request.assertions[0].expected;
    assert!(assertion_expected.contains("#/definitions/Account/properties/id"));
    assert!(assertion_expected.contains("#/components/schemas/UserProfile"));
    assert!(
        settings.schemas["Order"]
            .schema
            .contains("#/components/schemas/Account")
    );
    assert!(
        settings.schemas["Order"]
            .schema
            .contains("#/components/schemas/UserProfile")
    );
    assert!(tree.settings.schemas.contains_key("Account"));
}

#[test]
fn project_settings_schemas_serde_round_trip() {
    let settings = ProjectSettings {
        schemas: sample_shared(),
        ..Default::default()
    };
    let json = serde_json::to_string(&settings).expect("serialize");
    let decoded: ProjectSettings = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(decoded.schemas, settings.schemas);

    let empty_json = serde_json::to_string(&ProjectSettings::default()).expect("empty serialize");
    assert!(!empty_json.contains("schemas"));
}
