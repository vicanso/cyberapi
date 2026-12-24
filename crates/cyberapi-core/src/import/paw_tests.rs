use super::*;
use crate::import::LostKind;

#[test]
fn imports_paw_groups_requests_auth_environments_and_reports_dynamic_values() {
    let raw = r#"{
        "paw": {
            "name": "RapidAPI Paw Demo",
            "groups": [
                { "id": "g-root", "name": "Users" },
                { "id": "g-sub", "name": "Admin", "parentId": "g-root" }
            ],
            "requests": [
                {
                    "id": "r-1",
                    "name": "Get User",
                    "parentId": "g-sub",
                    "method": "GET",
                    "url": {
                        "components": [
                            { "type": "com.luckymarmot.EnvironmentVariableDynamicValue", "environmentVariable": "BASE_URL" },
                            "/users/",
                            { "type": "com.luckymarmot.JSONPathDynamicValue", "keyPath": "$.id" }
                        ]
                    },
                    "headers": {
                        "X-Request-Id": { "type": "com.luckymarmot.UUIDDynamicValue" },
                        "X-Ts": { "type": "com.luckymarmot.TimestampDynamicValue" }
                    },
                    "queryParams": [
                        { "name": "active", "value": "true", "enabled": true }
                    ],
                    "auth": {
                        "type": "bearer",
                        "token": { "type": "com.luckymarmot.EnvironmentVariableDynamicValue", "name": "API_TOKEN" }
                    }
                },
                {
                    "id": "r-2",
                    "name": "Create Item",
                    "parentId": "g-root",
                    "method": "POST",
                    "url": "https://api.test/items",
                    "jsonBody": { "title": "Widget" },
                    "auth": { "type": "kerberos-spnego" }
                },
                {
                    "id": "r-3",
                    "name": "Top Query",
                    "method": "POST",
                    "url": "https://api.test/graphql",
                    "graphql": {
                        "query": "{ ping }",
                        "variables": { "a": 1 },
                        "operationName": "Ping"
                    }
                }
            ],
            "environmentDomains": [
                {
                    "name": "API",
                    "environments": [
                        { "name": "Staging", "values": { "BASE_URL": "https://staging.api.test" } },
                        { "name": "Prod", "values": { "BASE_URL": "https://api.test" } }
                    ]
                }
            ]
        }
    }"#;

    let json: Value = serde_json::from_str(raw).expect("json");
    assert!(is_paw(&json));
    let bundle = parse(&json);
    assert_eq!(bundle.name.as_deref(), Some("RapidAPI Paw Demo"));
    assert_eq!(bundle.environments.len(), 2);
    assert_eq!(bundle.environments[0].name, "Staging");
    assert_eq!(
        bundle.environments[0].variables,
        vec![("BASE_URL".into(), "https://staging.api.test".into())]
    );

    let ImportItem::Folder {
        name: root_name,
        children: root_kids,
        ..
    } = &bundle.items[0]
    else {
        panic!("expected Users folder");
    };
    assert_eq!(root_name, "Users");
    assert_eq!(root_kids.len(), 2);

    let ImportItem::Folder {
        name: sub_name,
        children: sub_kids,
        ..
    } = &root_kids[0]
    else {
        panic!("expected Admin subfolder");
    };
    assert_eq!(sub_name, "Admin");
    let ImportItem::Api {
        name: get_name,
        request: get_req,
    } = &sub_kids[0]
    else {
        panic!("expected Get User API");
    };
    assert_eq!(get_name, "Get User");
    assert_eq!(get_req.uri, "{{BASE_URL}}/users/{{paw:JSONPath}}");
    assert_eq!(get_req.headers[0].value, "{{uuid()}}");
    assert_eq!(get_req.headers[1].value, "{{timestamp()}}");
    assert_eq!(get_req.query[0].key, "active");
    assert_eq!(
        get_req.auth,
        Auth::Bearer {
            token: "{{API_TOKEN}}".into()
        }
    );

    let ImportItem::Api { request: post_req, .. } = &root_kids[1] else {
        panic!("Create Item");
    };
    assert_eq!(post_req.content_type, ContentType::Json);
    assert!(post_req.body.contains("\"title\": \"Widget\""));

    let ImportItem::Api { request: gql_req, .. } = &bundle.items[1] else {
        panic!("Top Query");
    };
    assert_eq!(gql_req.content_type, ContentType::GraphQl);

    assert!(bundle.lost.iter().any(|l| {
        l.target == "Users / Admin / Get User"
            && matches!(&l.kind, LostKind::Template { expr } if expr == "paw:com.luckymarmot.JSONPathDynamicValue")
    }));
    assert!(bundle.lost.iter().any(|l| {
        l.target == "Users / Create Item" && matches!(&l.kind, LostKind::Auth { kind } if kind == "kerberos-spnego")
    }));
}

#[test]
fn does_not_misidentify_hoppscotch_thunder_or_http_environments_as_paw() {
    let hoppscotch = serde_json::json!({
        "name": "Hopp",
        "folders": [],
        "requests": [{ "endpoint": "https://a.test", "method": "GET" }]
    });
    assert!(!is_paw(&hoppscotch));

    let http_env = serde_json::json!({
        "dev": { "host": "https://dev.test" }
    });
    assert!(!is_paw(&http_env));
}
