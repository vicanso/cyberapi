use super::*;
use crate::assertions::{Assertion, Extraction, Op, Subject};
use crate::auth::{Auth, KeyPlace};
use crate::environments::EnvironmentColor;
use crate::model::{ContentType, Example, FolderSettings, HttpMethod, HttpRequest, ImportSource, KvParam};
use crate::prefs::{HttpVersion, RequestSettings, Timeouts};
use serde_json::{Map, json};

fn sample_project() -> (CollectionId, ProjectConfig) {
    let cid = CollectionId::new("01JTESTCOLLECTION0000000001");
    let env_prod = EnvironmentId::new("01JENVPROD0000000000000001");
    let env_staging = EnvironmentId::new("01JENVSTAG0000000000000002");

    let var_shared = VariableId::new("01JVARSHARED00000000000001");
    let var_secret = VariableId::new("01JVARSECRET00000000000002");
    let var_prod_host = VariableId::new("01JVARPRODHST0000000000003");
    let var_custom = VariableId::new("01JVARCUSTOM00000000000004");
    let var_header = VariableId::new("01JVARHEADER00000000000005");

    let folder_users = ItemId::new("01JFOLDUSERS00000000000001");
    let folder_dup_a = ItemId::new("01JFOLDDUPLA00000000000002");
    let folder_dup_b = ItemId::new("01JFOLDDUPLB00000000000003");

    let api_login = ItemId::new("01JAPILOGIN000000000000001");
    let api_users_list = ItemId::new("01JAPIUSRLST00000000000002");
    let api_dup_a = ItemId::new("01JAPIDUPLAA00000000000003");
    let api_dup_b = ItemId::new("01JAPIDUPLBB00000000000004");
    let api_reserved_root = ItemId::new("01JAPICBRAPI00000000000005");

    let mut extra = Map::new();
    extra.insert("zFutureField".into(), json!({ "b": 2, "a": 1 }));
    extra.insert(
        "futureCustomPlugin".into(),
        json!("console.log('hi')\nconsole.log('bye')"),
    );

    let mut env_colors = BTreeMap::new();
    env_colors.insert(env_staging.clone(), EnvironmentColor::Blue);

    let config = ProjectConfig {
        name: "Orders & Auth".into(),
        description: "Core service endpoints.\r\nSecond line.".into(),
        folders: vec![
            Folder {
                id: folder_users.clone(),
                collection: cid.clone(),
                name: "Users 用户".into(),
                children: vec![api_users_list.clone(), folder_dup_a.clone(), folder_dup_b.clone()],
                settings: FolderSettings {
                    auth: Auth::Bearer {
                        token: "{{TOKEN}}".into(),
                    },
                    headers: vec![KvParam {
                        key: "X-Folder".into(),
                        value: "users".into(),
                        enabled: true,
                        description: "Tag header".into(),
                        ..Default::default()
                    }],
                    description: "User management\r\nLine two".into(),
                    variables: vec![KvParam {
                        key: "SCOPE".into(),
                        value: "admin".into(),
                        enabled: true,
                        ..Default::default()
                    }],
                    source: Some("https://example.com/users.yaml".into()),
                    source_auto_sync_minutes: Some(30),
                    pre_request_script: "pm.variables.set('folder', '1');\r\nconsole.log('folder');".into(),
                    post_response_script: "pm.test('folder ok', () => pm.response.to.be.ok);".into(),
                    shared_script: "export function fSign(v) {\r\n  return 'f:' + v;\r\n}".into(),
                },
                ..Default::default()
            },
            Folder {
                id: folder_dup_a.clone(),
                collection: cid.clone(),
                name: "Same Name".into(),
                children: vec![api_dup_a.clone()],
                settings: FolderSettings::default(),
                ..Default::default()
            },
            Folder {
                id: folder_dup_b.clone(),
                collection: cid.clone(),
                name: "Same Name".into(),
                children: vec![api_dup_b.clone()],
                settings: FolderSettings::default(),
                ..Default::default()
            },
        ],
        apis: vec![
            ApiSetting {
                id: api_login.clone(),
                collection: cid.clone(),
                name: "Login / Auth".into(),
                request: HttpRequest {
                    method: HttpMethod::Post,
                    uri: "{{BASE}}/login".into(),
                    content_type: ContentType::Json,
                    body: "{\r\n  \"user\": \"alice\",\r\n  \"pass\": \"{{PASS}}\"\r\n}".into(),
                    description: "Multiline request notes\nwith two lines".into(),
                    query: vec![KvParam {
                        key: "verbose".into(),
                        value: "1".into(),
                        enabled: true,
                        ..Default::default()
                    }],
                    headers: vec![KvParam {
                        key: "X-Trace".into(),
                        value: "true".into(),
                        enabled: false,
                        description: "Trace toggle".into(),
                        schema_type: "boolean".into(),
                        required: Some(false),
                        format: String::new(),
                        schema_enum: vec!["true".into(), "false".into()],
                    }],
                    variables: vec![KvParam {
                        key: "ROLE".into(),
                        value: "reader".into(),
                        enabled: true,
                        ..Default::default()
                    }],
                    auth: Auth::ApiKey {
                        name: "X-Key".into(),
                        value: "{{API_KEY}}".into(),
                        place: KeyPlace::Header,
                    },
                    settings: RequestSettings {
                        timeouts: Timeouts {
                            connect: 1500,
                            write: 0,
                            read: 5000,
                        },
                        follow_redirects: Some(false),
                        accept_invalid_certs: Some(true),
                        http_version: Some(HttpVersion::Http2),
                    },
                    assertions: vec![Assertion {
                        enabled: true,
                        subject: Subject::Status,
                        target: String::new(),
                        op: Op::Equals,
                        expected: "200".into(),
                        imported: false,
                    }],
                    extractions: vec![Extraction {
                        enabled: true,
                        name: "TOKEN".into(),
                        subject: Subject::Json,
                        target: "$.token".into(),
                    }],
                    request_schema: Some("{\n  \"type\": \"object\"\n}".into()),
                    pre_request_script: "const sig = 'a';\r\npm.request.headers.upsert({key: 'X-Sig', value: sig});"
                        .into(),
                    post_response_script: "pm.test('login ok', () => {\r\n  pm.response.to.have.status(200);\r\n});"
                        .into(),
                    examples: vec![Example {
                        name: "ok".into(),
                        status: 200,
                        headers: vec![("content-type".into(), "application/json".into())],
                        body: "{\n  \"token\": \"abc\"\n}".into(),
                    }],
                    extra,
                    ..Default::default()
                },
                ..Default::default()
            },
            ApiSetting {
                id: api_users_list.clone(),
                collection: cid.clone(),
                name: "_folder".into(),
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: "{{BASE}}/users".into(),
                    ..Default::default()
                },
                ..Default::default()
            },
            ApiSetting {
                id: api_dup_a.clone(),
                collection: cid.clone(),
                name: "Fetch Item".into(),
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: "{{BASE}}/a".into(),
                    ..Default::default()
                },
                ..Default::default()
            },
            ApiSetting {
                id: api_dup_b.clone(),
                collection: cid.clone(),
                name: "Fetch Item".into(),
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: "{{BASE}}/b".into(),
                    ..Default::default()
                },
                ..Default::default()
            },
            ApiSetting {
                id: api_reserved_root.clone(),
                collection: cid.clone(),
                name: "cyberapi".into(),
                request: HttpRequest {
                    method: HttpMethod::Get,
                    uri: "{{BASE}}/health".into(),
                    ..Default::default()
                },
                ..Default::default()
            },
        ],
        top_order: vec![folder_users.clone(), api_login.clone(), api_reserved_root.clone()],
        variables: vec![
            Variable {
                id: var_shared,
                collection: cid.clone(),
                category: VariableCategory::Environment,
                name: "BASE".into(),
                value: "https://shared.example.com".into(),
                enabled: true,
                environment: None,
                created_at: Default::default(),
                updated_at: Default::default(),
            },
            Variable {
                id: var_secret.clone(),
                collection: cid.clone(),
                category: VariableCategory::Environment,
                name: "API_KEY".into(),
                value: "super-secret-do-not-export".into(),
                enabled: true,
                environment: None,
                created_at: Default::default(),
                updated_at: Default::default(),
            },
            Variable {
                id: var_header,
                collection: cid.clone(),
                category: VariableCategory::GlobalRequestHeader,
                name: "X-Client".into(),
                value: "cyberapi".into(),
                enabled: true,
                environment: None,
                created_at: Default::default(),
                updated_at: Default::default(),
            },
            Variable {
                id: var_prod_host,
                collection: cid.clone(),
                category: VariableCategory::Environment,
                name: "BASE".into(),
                value: "https://prod.example.com".into(),
                enabled: true,
                environment: Some(env_prod.clone()),
                created_at: Default::default(),
                updated_at: Default::default(),
            },
            Variable {
                id: var_custom,
                collection: cid.clone(),
                category: VariableCategory::Custom,
                name: "TENANT".into(),
                value: "acme".into(),
                enabled: false,
                environment: Some(env_staging.clone()),
                created_at: Default::default(),
                updated_at: Default::default(),
            },
        ],
        settings: ProjectSettings {
            auth: Auth::None,
            secret_variables: vec![var_secret],
            source: Some(ImportSource {
                url: "https://example.com/openapi.yaml".into(),
                folder: Some(folder_users),
                auto_sync_minutes: Some(15),
            }),
            protected_environments: vec![env_prod.clone()],
            environment_colors: env_colors,
            public_docs: true,
            restrict_delete_to_managers: true,
            require_review_for_editors: true,
            pre_request_script: "console.log('project pre');".into(),
            post_response_script: "console.log('project post');".into(),
            shared_script: "export function sign(v) {\n  return 'p:' + v;\n}".into(),
            host_mappings: vec![crate::host_map::HostMapping {
                enabled: true,
                host: "api.example.com".into(),
                port: Some(8443),
                address: "127.0.0.1".into(),
                description: "local gateway".into(),
            }],
            ..Default::default()
        },
        environments: vec![
            Environment {
                id: env_prod,
                collection: cid.clone(),
                name: "Prod".into(),
                ..Default::default()
            },
            Environment {
                id: env_staging,
                collection: cid.clone(),
                name: "Staging".into(),
                ..Default::default()
            },
        ],
    };
    (cid, config)
}

#[test]
fn export_is_deterministic_masks_secrets_and_round_trips() {
    let (id, config) = sample_project();
    let first = export_dir(&id, &config);
    let second = export_dir(&id, &config);
    assert_eq!(first, second, "directory export must be byte-identical across runs");

    // Secrets are never written in plaintext; line endings are normalized to `\n` and use `|`.
    for (path, content) in &first {
        assert!(!content.contains('\r'), "{path} must normalize CR/CRLF");
        assert!(
            !content.contains("super-secret-do-not-export"),
            "{path} leaked a secret"
        );
    }
    let login_file = first
        .iter()
        .find(|(path, _)| path.ends_with("login-auth.yaml"))
        .expect("login-auth.yaml present");
    assert!(
        login_file.1.contains("body: |") || login_file.1.contains("body: |-"),
        "expected literal block scalar in:\n{}",
        login_file.1
    );
    assert!(
        first.iter().any(|(p, _)| p == ROOT_FILE),
        "cyberapi.yaml should exist at root"
    );
    // Reserved root file names never overwrite `cyberapi.yaml` or `_folder.yaml`.
    assert!(
        first.iter().any(|(p, _)| p.starts_with("cyberapi-01JAPICB")),
        "reserved api name should get id8 suffix: {:#?}",
        first.iter().map(|(p, _)| p).collect::<Vec<_>>()
    );
    assert!(
        first.iter().any(|(p, _)| p.ends_with("/_folder-01JAPIUS.yaml")),
        "reserved _folder api name should get id8 suffix"
    );

    let parsed = parse_dir(&first).expect("round-trip parse");
    assert_eq!(parsed.id, id);

    // Expected config matches original except secret value stripped to `""` and `\r\n` -> `\n`.
    let mut expected = config.clone();
    expected.description = "Core service endpoints.\nSecond line.".into();
    expected.folders[0].settings.description = "User management\nLine two".into();
    expected.folders[0].settings.pre_request_script = "pm.variables.set('folder', '1');\nconsole.log('folder');".into();
    expected.folders[0].settings.shared_script = "export function fSign(v) {\n  return 'f:' + v;\n}".into();
    expected.apis[0].request.body = "{\n  \"user\": \"alice\",\n  \"pass\": \"{{PASS}}\"\n}".into();
    expected.apis[0].request.pre_request_script =
        "const sig = 'a';\npm.request.headers.upsert({key: 'X-Sig', value: sig});".into();
    expected.apis[0].request.post_response_script =
        "pm.test('login ok', () => {\n  pm.response.to.have.status(200);\n});".into();
    expected.variables[1].value.clear();
    expected.folders.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
    expected.apis.sort_by(|a, b| a.id.as_str().cmp(b.id.as_str()));
    assert_eq!(parsed.config, expected);

    // Input file order from filesystem/zip must not change parsed ProjectConfig.
    let reversed: Vec<(String, String)> = first.into_iter().rev().collect();
    let parsed_rev = parse_dir(&reversed).expect("reversed file order parses identically");
    assert_eq!(parsed_rev, parsed);
}

#[test]
fn parsing_ignores_filenames_and_respects_order_and_nested_zip_prefix() {
    let (id, config) = sample_project();
    let exported = export_dir(&id, &config);

    // Rename every non-meta filename and directory while keeping `id` and `order`, and wrap under `my-export/`.
    let mut renamed = Vec::new();
    for (path, content) in exported {
        let new_path = if path == ROOT_FILE {
            format!("my-export/{ROOT_FILE}")
        } else if path.ends_with(&format!("/{FOLDER_FILE}")) {
            format!("my-export/{path}")
        } else if path.ends_with(".yaml") {
            let dir = path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
            if dir.is_empty() {
                format!("my-export/renamed-{}.yaml", renamed.len())
            } else {
                format!("my-export/{dir}/renamed-{}.yaml", renamed.len())
            }
        } else {
            path
        };
        renamed.push((new_path, content));
    }
    renamed.push(("my-export/.git/config".into(), "ignored".into()));
    renamed.push(("__MACOSX/cyberapi.yaml".into(), "ignored".into()));

    let parsed = parse_dir(&renamed).expect("renamed files with wrapper prefix parse cleanly");
    assert_eq!(parsed.id, id);
    assert_eq!(parsed.config.top_order, config.top_order);
    let users_id = &config.folders[0].id;
    let parsed_users = parsed
        .config
        .folders
        .iter()
        .find(|f| &f.id == users_id)
        .expect("users folder");
    assert_eq!(parsed_users.children, config.folders[0].children);
}

#[test]
fn rejects_newer_format_version() {
    let root = format!(
        "version: {}\nid: 01JTESTCOLLECTION0000000001\nname: Future\n",
        crate::version::MODEL + 1
    );
    let err = parse_dir(&[(ROOT_FILE.into(), root)]).expect_err("newer version must fail");
    assert_eq!(
        err,
        DirFormatError::NewerVersion {
            found: crate::version::MODEL + 1,
            supported: crate::version::MODEL
        }
    );
}

#[test]
fn remap_ids_regenerates_all_ids_and_preserves_references() {
    let (_, config) = sample_project();
    let mut seq = 1u32;
    let remapped = remap_ids(&config, || {
        let id = format!("01JREMAPPED{seq:015}");
        seq += 1;
        id
    });

    assert_ne!(remapped.folders[0].id, config.folders[0].id);
    assert_ne!(remapped.apis[0].id, config.apis[0].id);
    assert_ne!(remapped.environments[0].id, config.environments[0].id);
    assert_ne!(remapped.variables[0].id, config.variables[0].id);

    assert!(remapped.top_order.contains(&remapped.folders[0].id));
    assert_eq!(
        remapped.settings.source.as_ref().and_then(|s| s.folder.as_ref()),
        Some(&remapped.folders[0].id)
    );
    assert_eq!(
        remapped.settings.protected_environments,
        vec![remapped.environments[0].id.clone()]
    );
    assert_eq!(
        remapped.settings.environment_colors.get(&remapped.environments[1].id),
        Some(&EnvironmentColor::Blue)
    );
    assert_eq!(
        remapped.settings.secret_variables,
        vec![remapped.variables[1].id.clone()]
    );
    let remapped_prod_var = remapped
        .variables
        .iter()
        .find(|v| v.name == "BASE" && v.environment.is_some())
        .expect("remapped prod variable");
    assert_eq!(remapped_prod_var.environment, Some(remapped.environments[0].id.clone()));
}

#[test]
fn mirror_dir_formats_team_and_personal_paths_safely() {
    assert_eq!(
        mirror_dir("Core API Team", false, "Billing Service", "01JAPICOLL0000000000000001"),
        "Core API Team/billing-service-01JAPICO"
    );
    assert_eq!(
        mirror_dir("研发 / Backend", false, "订单接口", "01JAPICOLL0000000000000001"),
        "研发 - Backend/订单接口-01JAPICO"
    );
    assert_eq!(mirror_dir("ann", true, "My App", "c1"), "personal-ann/my-app-c1");
    assert_eq!(
        mirror_dir("alice.smith", true, "Auth", "01JABCDEF12345"),
        "personal-alice.smith/auth-01JABCDE"
    );
    assert_eq!(
        mirror_dir("../.git", false, "AUX", "01JAPICOLL0000000000000001"),
        "team/item-01JAPICO"
    );
    assert_eq!(
        mirror_dir(".git", true, "...", "01JAPICOLL0000000000000001"),
        "personal-user/item-01JAPICO"
    );
}

#[test]
fn oauth_device_and_private_key_jwt_round_trip_and_mask_raw_pem() {
    use crate::jwt_bearer::JwtAlgorithm;
    use crate::oauth::{ClientAuth, Grant, OAuth2};

    let (id, mut config) = sample_project();
    config.settings.auth = Auth::from(OAuth2 {
        grant: Grant::DeviceCode,
        device_authorization_url: "https://id.test/device/code".into(),
        token_url: "https://id.test/token".into(),
        client_id: "device-cli".into(),
        client_auth: ClientAuth::PrivateKeyJwt,
        client_assertion_alg: JwtAlgorithm::ES256,
        client_private_key: "-----BEGIN PRIVATE KEY-----\nRAW-SECRET\n-----END PRIVATE KEY-----".into(),
        client_key_id: "kid-dir".into(),
        scope: "openid".into(),
        ..Default::default()
    });
    config.apis[0].request.auth = Auth::from(OAuth2 {
        grant: Grant::ClientCredentials,
        token_url: "https://id.test/token".into(),
        client_id: "svc".into(),
        client_auth: ClientAuth::PrivateKeyJwt,
        client_assertion_alg: JwtAlgorithm::EdDSA,
        client_private_key: "{{OP_PEM}}".into(),
        client_key_id: "kid-tpl".into(),
        ..Default::default()
    });
    let exported = export_dir(&id, &config);
    for (path, content) in &exported {
        assert!(!content.contains("RAW-SECRET"), "{path} leaked literal private key");
    }
    let parsed = parse_dir(&exported).expect("parse dir");
    let Auth::OAuth2(proj_oauth) = parsed.config.settings.auth else {
        panic!("expected project oauth");
    };
    assert_eq!(proj_oauth.grant, Grant::DeviceCode);
    assert_eq!(proj_oauth.device_authorization_url, "https://id.test/device/code");
    assert_eq!(proj_oauth.client_auth, ClientAuth::PrivateKeyJwt);
    assert_eq!(proj_oauth.client_assertion_alg, JwtAlgorithm::ES256);
    assert_eq!(proj_oauth.client_key_id, "kid-dir");
    assert!(proj_oauth.client_private_key.is_empty());

    let parsed_api = parsed
        .config
        .apis
        .iter()
        .find(|a| a.id == config.apis[0].id)
        .expect("api");
    let Auth::OAuth2(api_oauth) = &parsed_api.request.auth else {
        panic!("expected api oauth");
    };
    assert_eq!(api_oauth.client_assertion_alg, JwtAlgorithm::EdDSA);
    assert_eq!(api_oauth.client_private_key, "{{OP_PEM}}");
    assert_eq!(api_oauth.client_key_id, "kid-tpl");
}

#[test]
fn api_status_and_tags_round_trip_through_dir_format() {
    let (id, mut config) = sample_project();
    config.apis[0].request.status = crate::model::ApiStatus::Deprecated;
    config.apis[0].request.tags = vec!["auth".into(), "legacy".into()];
    config.apis[1].request.status = crate::model::ApiStatus::None;
    config.apis[1].request.tags = Vec::new();

    let exported = export_dir(&id, &config);
    let login_yaml = exported
        .iter()
        .find(|(path, _)| path.ends_with(".yaml") && path.contains("login"))
        .map(|(_, body)| body.as_str())
        .expect("login yaml");
    assert!(login_yaml.contains("status: deprecated"), "{login_yaml}");
    assert!(login_yaml.contains("auth"), "{login_yaml}");

    let parsed = parse_dir(&exported).expect("parse dir");
    let parsed_login = parsed
        .config
        .apis
        .iter()
        .find(|a| a.id == config.apis[0].id)
        .expect("login");
    assert_eq!(parsed_login.request.status, crate::model::ApiStatus::Deprecated);
    assert_eq!(parsed_login.request.tags, vec!["auth", "legacy"]);
}

#[test]
fn run_plans_round_trip_and_remap_ids_through_dir_format() {
    use crate::run_plan::{RunPlan, RunPlanStep, StepCondition};

    let (id, mut config) = sample_project();
    let api_login = config.apis[0].id.clone();
    let api_users = config.apis[1].id.clone();
    config.settings.run_plans = vec![RunPlan {
        id: "01JPLAN0000000000000000001".into(),
        name: "Auth Flow".into(),
        description: "Login first\r\nthen list users".into(),
        steps: vec![
            RunPlanStep {
                id: "01JSTEP0000000000000000001".into(),
                api: api_login.clone(),
                enabled: true,
                condition: StepCondition::VarMissing { name: "TOKEN".into() },
            },
            RunPlanStep {
                id: "01JSTEP0000000000000000002".into(),
                api: api_users.clone(),
                enabled: true,
                condition: StepCondition::PreviousPassed,
            },
            RunPlanStep {
                id: "01JSTEP0000000000000000003".into(),
                api: api_users.clone(),
                enabled: false,
                condition: StepCondition::VarEquals {
                    name: "ENV".into(),
                    value: "staging".into(),
                },
            },
        ],
        delay_ms: 100,
        retries: 2,
        bail: true,
    }];

    let exported = export_dir(&id, &config);
    let root_yaml = exported
        .iter()
        .find(|(path, _)| path == ROOT_FILE)
        .map(|(_, content)| content.as_str())
        .expect("cyberapi.yaml");
    assert!(root_yaml.contains("runPlans"), "{root_yaml}");
    assert!(root_yaml.contains("varMissing"), "{root_yaml}");

    let parsed = parse_dir(&exported).expect("parse dir");
    assert_eq!(parsed.config.settings.run_plans.len(), 1);
    let parsed_plan = &parsed.config.settings.run_plans[0];
    assert_eq!(parsed_plan.id, "01JPLAN0000000000000000001");
    assert_eq!(parsed_plan.description, "Login first\nthen list users");
    assert_eq!(parsed_plan.steps, config.settings.run_plans[0].steps);

    let mut seq = 1u32;
    let remapped = remap_ids(&parsed.config, || {
        let next = format!("01JREMAP{seq:018}");
        seq += 1;
        next
    });
    let remapped_plan = &remapped.settings.run_plans[0];
    assert_ne!(remapped_plan.id, parsed_plan.id);
    assert_ne!(remapped_plan.steps[0].id, parsed_plan.steps[0].id);
    assert!(remapped.apis.iter().any(|a| a.id == remapped_plan.steps[0].api));
    assert_ne!(remapped_plan.steps[0].api, api_login);
    assert_eq!(remapped_plan.steps[1].api, remapped_plan.steps[2].api);
}

#[test]
fn shared_schemas_round_trip_inside_root_yaml_and_coexist_with_schemas_folder() {
    use crate::model::{ApiSetting, Folder, HttpRequest, ProjectSettings};
    use crate::schemas::SharedSchema;
    use std::collections::BTreeMap;

    let id = CollectionId::new("c-schemas");
    let folder_id = ItemId::new("f-schemas");
    let api_id = ItemId::new("a-schemas");
    let mut schemas = BTreeMap::new();
    schemas.insert(
        "User".into(),
        SharedSchema {
            description: "Account model\nline 2".into(),
            schema: r#"{"type":"object","required":["id"],"properties":{"id":{"type":"string"}}}"#.into(),
        },
    );
    schemas.insert(
        "TreeNode".into(),
        SharedSchema {
            description: String::new(),
            schema: r##"{"type":"object","properties":{"children":{"type":"array","items":{"$ref":"#/components/schemas/TreeNode"}}}}"##.into(),
        },
    );

    let config = ProjectConfig {
        name: "Schema Project".into(),
        folders: vec![Folder {
            id: folder_id.clone(),
            collection: id.clone(),
            name: "schemas".into(),
            children: vec![api_id.clone()],
            ..Default::default()
        }],
        apis: vec![ApiSetting {
            id: api_id.clone(),
            collection: id.clone(),
            name: "getUser".into(),
            request: HttpRequest {
                uri: "https://api.test/user".into(),
                request_schema: Some(r##"{"$ref":"#/components/schemas/User"}"##.into()),
                ..Default::default()
            },
            ..Default::default()
        }],
        top_order: vec![folder_id],
        settings: ProjectSettings {
            schemas: schemas.clone(),
            ..Default::default()
        },
        ..Default::default()
    };

    let exported = export_dir(&id, &config);
    let root_yaml = exported
        .iter()
        .find(|(path, _)| path == ROOT_FILE)
        .map(|(_, content)| content.as_str())
        .expect("cyberapi.yaml");
    assert!(root_yaml.contains("schemas:"), "{root_yaml}");
    assert!(
        exported.iter().any(|(path, _)| path == "schemas/_folder.yaml"),
        "a folder named 'schemas' must remain a normal API folder"
    );

    let parsed = parse_dir(&exported).expect("parse dir");
    assert_eq!(parsed.config.settings.schemas, schemas);

    let mut seq = 1u32;
    let remapped = remap_ids(&parsed.config, || {
        let next = format!("01JSCHEMAREMAP{seq:012}");
        seq += 1;
        next
    });
    assert_eq!(remapped.settings.schemas, schemas);
}
