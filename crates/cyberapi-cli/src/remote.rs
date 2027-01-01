//! Remote server project snapshot loading and secret variable injection for `cyberapi-cli`.

use cyberapi_core::host_map::{HostMapping, resolve_host_mapping};
use cyberapi_core::model::{Collection, HttpMethod};
use cyberapi_core::prefs::{HttpVersion, Timeouts};
use cyberapi_core::secrets::SecretValues;
use cyberapi_core::sync::ProjectConfig;
use cyberapi_core::{CollectionId, VariableId, version};
use cyberapi_http::{HttpEngine as _, NativeEngine, PreparedRequest};
use cyberapi_store::{MemoryStore, NewCollection, Storage};
use cyberapi_store_bridge::{CLI_PROJECT_PATH, CliProjectRequest, CliProjectSnapshot, model_header};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

/// Validated project input source for `cyberapi-cli run`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ProjectSource<'a> {
    File(&'a Path),
    Remote {
        server: &'a str,
        token: &'a str,
        project: &'a str,
    },
}

/// Validates mutually exclusive local `<FILE>` vs remote `--server`/`--token`/`--project` flags.
pub(crate) fn validate_source<'a>(
    file: Option<&'a Path>,
    server: Option<&'a str>,
    token: Option<&'a str>,
    project: Option<&'a str>,
) -> Result<ProjectSource<'a>, String> {
    let non_blank = |opt: Option<&'a str>| opt.map(str::trim).filter(|s| !s.is_empty());
    let server = non_blank(server);
    let token = non_blank(token);
    let project = non_blank(project);

    if let Some(path) = file {
        if server.is_some() || token.is_some() || project.is_some() {
            return Err("cannot combine positional <FILE> with --server, --token, or --project".into());
        }
        return Ok(ProjectSource::File(path));
    }

    let mut missing = Vec::new();
    if server.is_none() {
        missing.push("--server");
    }
    if token.is_none() {
        missing.push("--token");
    }
    if project.is_none() {
        missing.push("--project");
    }
    if !missing.is_empty() {
        if missing.len() == 3 {
            return Err("provide either a project <FILE> or all three of --server, --token, and --project".into());
        }
        return Err(format!(
            "remote run requires --server, --token, and --project (missing: {})",
            missing.join(", ")
        ));
    }

    match (server, token, project) {
        (Some(server), Some(token), Some(project)) => Ok(ProjectSource::Remote { server, token, project }),
        _ => Err("provide either a project <FILE> or all three of --server, --token, and --project".into()),
    }
}

/// Normalizes a bridge URL (`http://` or `https://`), stripping trailing `/`
/// while preserving any optional base path prefix.
pub(crate) fn normalize_server_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return Err("invalid --server URL: expected http:// or https:// URL".into());
    }
    let mut parsed = url::Url::parse(trimmed)
        .map_err(|_| format!("invalid --server URL {trimmed:?}: expected http:// or https://"))?;
    if !matches!(parsed.scheme(), "http" | "https") || !parsed.has_host() {
        return Err(format!(
            "invalid --server URL {trimmed:?}: expected http:// or https:// with a host"
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(format!(
            "invalid --server URL {trimmed:?}: query and fragment are not allowed"
        ));
    }
    let clean_path = parsed.path().trim_end_matches('/').to_string();
    parsed.set_path(&clean_path);
    Ok(parsed.to_string().trim_end_matches('/').to_string())
}

/// Fetches a read-only project snapshot from `POST <server>/v1/cli/project`
/// using `engine`, honoring `--insecure` and `--resolve`. Never prints `token`.
pub(crate) async fn fetch_snapshot(
    engine: &NativeEngine,
    server: &str,
    token: &str,
    project: &str,
    insecure: bool,
    resolves: &[HostMapping],
) -> Result<CliProjectSnapshot, String> {
    let base_url = normalize_server_url(server)?;
    let endpoint = format!("{base_url}{CLI_PROJECT_PATH}");
    let parsed = url::Url::parse(&endpoint).map_err(|e| format!("invalid server URL {base_url}: {e}"))?;
    let host_override = match (parsed.host(), parsed.port_or_known_default()) {
        (Some(url::Host::Domain(host)), Some(port)) if !resolves.is_empty() => {
            resolve_host_mapping(resolves, &[], host, port, |text| Ok(text.to_string()))
                .map_err(|e| format!("invalid --resolve for server {host}: {e}"))?
        }
        _ => None,
    };

    let (model_key, model_val) = model_header();
    let body = serde_json::to_vec(&CliProjectRequest {
        project: project.trim().to_string(),
    })
    .map_err(|e| e.to_string())?;
    let request = PreparedRequest {
        method: HttpMethod::Post,
        url: endpoint,
        headers: vec![
            ("content-type".into(), "application/json".into()),
            ("accept".into(), "application/json".into()),
            (model_key.into(), model_val),
            ("user-agent".into(), format!("CyberAPI/{} (cli)", version::VERSION)),
            ("authorization".into(), format!("Bearer {}", token.trim())),
        ],
        body,
        timeouts: Timeouts::default().effective(),
        accept_invalid_certs: insecure,
        http_version: HttpVersion::Auto,
        streams: false,
        proxy: Default::default(),
        digest: None,
        oauth: None,
        aws_sigv4: None,
        jwt_bearer: false,
        tls: Default::default(),
        host_override,
    };

    let exchange = engine
        .send(request)
        .await
        .map_err(|error| format!("failed to reach server {base_url}: {error}"))?;
    match exchange.status {
        200 => serde_json::from_slice::<CliProjectSnapshot>(&exchange.body)
            .map_err(|error| format!("invalid snapshot response from {base_url}: {error}")),
        401 => Err(
            "authentication failed (HTTP 401): check --token / CYBERAPI_TOKEN (a valid, unrevoked cat_… MCP token is required)"
                .into(),
        ),
        403 => Err(with_error_detail(
            "access denied (HTTP 403): token account lacks access to this project",
            &exchange.body,
        )),
        404 => Err(with_error_detail("project not found on server (HTTP 404)", &exchange.body)),
        400 => Err(with_error_detail("invalid project request (HTTP 400)", &exchange.body)),
        429 => Err(with_error_detail(
            "rate limited by server (HTTP 429): wait and retry",
            &exchange.body,
        )),
        status => Err(with_error_detail(&format!("server returned HTTP {status}"), &exchange.body)),
    }
}

fn with_error_detail(prefix: &str, body: &[u8]) -> String {
    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(body)
        && let Some(msg) = value.get("error").and_then(serde_json::Value::as_str)
    {
        let trimmed = msg.trim();
        if !trimmed.is_empty() {
            return format!("{prefix}: {trimmed}");
        }
    }
    let text = String::from_utf8_lossy(body);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix}: {trimmed}")
    }
}

/// Normalizes a variable name to the `CYBERAPI_SECRET_<SUFFIX>` env var format:
/// ASCII alphanumeric characters become uppercase, all others become `_`.
pub(crate) fn normalize_secret_env_suffix(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}

/// Resolved secret values for `Sender.secrets` / `PrefStore` plus transient values for report masking.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SecretResolution {
    pub store_values: SecretValues,
    pub mask_values: SecretValues,
}

/// Resolves secret variable values for `config.settings.secret_variables` by name:
/// 1. CLI `--secret NAME=VALUE` (last occurrence wins)
/// 2. Process env `CYBERAPI_SECRET_<NAME>` exact
/// 3. Process env `CYBERAPI_SECRET_<NORMALIZED_UPPER_NAME>`
pub(crate) fn resolve_secrets(config: &ProjectConfig, cli_secrets: &[(String, String)]) -> SecretResolution {
    resolve_secrets_with(config, cli_secrets, |key| {
        (!key.contains('=') && !key.contains('\0'))
            .then(|| std::env::var(key).ok())
            .flatten()
    })
}

pub(crate) fn resolve_secrets_with(
    config: &ProjectConfig,
    cli_secrets: &[(String, String)],
    env_get: impl Fn(&str) -> Option<String>,
) -> SecretResolution {
    let mut resolved = BTreeMap::<VariableId, String>::new();
    if !config.settings.secret_variables.is_empty() {
        let secret_ids: HashSet<&VariableId> = config.settings.secret_variables.iter().collect();
        for variable in &config.variables {
            if !secret_ids.contains(&variable.id) {
                continue;
            }
            let name = variable.name.trim();
            if name.is_empty() {
                continue;
            }
            let cli_val = cli_secrets
                .iter()
                .rev()
                .find(|(given, _)| given == name)
                .map(|(_, val)| val.clone());
            let value = cli_val
                .or_else(|| env_get(&format!("CYBERAPI_SECRET_{name}")))
                .or_else(|| env_get(&format!("CYBERAPI_SECRET_{}", normalize_secret_env_suffix(name))));
            if let Some(val) = value {
                resolved.insert(variable.id.clone(), val);
            }
        }
    }
    let store_values = SecretValues(resolved);
    let mask_values = store_values.with_transient(cli_secrets.iter().map(|(_, val)| val.as_str()));
    SecretResolution {
        store_values,
        mask_values,
    }
}

/// Populates an in-memory `MemoryStore` preserving ULIDs (`NewCollection { id }` +
/// `TreeStore::replace`) and persists resolved secret values in `PrefStore`.
pub(crate) async fn prepare_memory_storage(
    remote_collection: Option<&Collection>,
    config: &ProjectConfig,
    secret_values: &SecretValues,
) -> Result<(Storage, CollectionId), String> {
    let storage = MemoryStore::new().storage();
    let new_collection = match remote_collection {
        Some(remote) => NewCollection {
            id: Some(remote.id.clone()),
            name: if config.name.trim().is_empty() {
                remote.name.clone()
            } else {
                config.name.clone()
            },
            description: config.description.clone(),
            owner: None,
        },
        None => NewCollection {
            name: config.name.clone(),
            ..Default::default()
        },
    };
    let created = storage
        .collections()
        .create(new_collection)
        .await
        .map_err(|error| error.to_string())?;
    storage
        .tree()
        .replace(created.id.clone(), config.clone(), None)
        .await
        .map_err(|error| error.to_string())?;
    if !secret_values.is_empty() {
        storage
            .prefs()
            .set_secret_values(created.id.clone(), secret_values.clone())
            .await
            .map_err(|error| error.to_string())?;
    }
    Ok((storage, created.id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_core::model::{ProjectSettings, Variable, VariableCategory};
    use std::collections::HashMap;

    #[test]
    fn validate_source_checks_file_vs_remote_combinations() {
        assert_eq!(
            validate_source(Some(Path::new("p.json")), None, None, None),
            Ok(ProjectSource::File(Path::new("p.json")))
        );
        assert!(validate_source(Some(Path::new("p.json")), Some("https://host"), None, None).is_err());
        assert!(validate_source(Some(Path::new("p.json")), None, Some("cat_1"), None).is_err());
        assert!(validate_source(Some(Path::new("p.json")), None, None, Some("Demo")).is_err());

        assert!(validate_source(None, None, None, None).is_err());
        assert!(validate_source(None, Some("https://host"), None, Some("Demo")).is_err());
        assert!(validate_source(None, Some("https://host"), Some("cat_1"), Some(" ")).is_err());

        assert_eq!(
            validate_source(None, Some(" https://host "), Some(" cat_1 "), Some(" Demo ")),
            Ok(ProjectSource::Remote {
                server: "https://host",
                token: "cat_1",
                project: "Demo",
            })
        );
    }

    #[test]
    fn normalize_server_url_preserves_subpath_and_strips_trailing_slash() {
        assert_eq!(
            normalize_server_url("https://api.example.com/").expect("ok"),
            "https://api.example.com"
        );
        assert_eq!(
            normalize_server_url("https://api.example.com/cyberapi/").expect("ok"),
            "https://api.example.com/cyberapi"
        );
        assert_eq!(
            normalize_server_url("http://127.0.0.1:7380/sub/path///").expect("ok"),
            "http://127.0.0.1:7380/sub/path"
        );
        assert!(normalize_server_url("").is_err());
        assert!(normalize_server_url("ftp://example.com").is_err());
        assert!(normalize_server_url("https://example.com?a=1").is_err());
        assert!(normalize_server_url("https://example.com#frag").is_err());
        assert!(normalize_server_url("https://ex ample.com").is_err());
    }

    #[test]
    fn resolve_secrets_honors_cli_then_exact_env_then_normalized_env() {
        let v_cli = VariableId::new("v_cli");
        let v_exact = VariableId::new("v_exact");
        let v_norm = VariableId::new("v_norm");
        let v_plain = VariableId::new("v_plain");
        let var = |id: &VariableId, name: &str| Variable {
            id: id.clone(),
            collection: CollectionId::default(),
            category: VariableCategory::Environment,
            name: name.into(),
            value: String::new(),
            enabled: true,
            environment: None,
            created_at: Default::default(),
            updated_at: Default::default(),
        };
        let config = ProjectConfig {
            variables: vec![
                var(&v_cli, "api-key"),
                var(&v_exact, "db.pass"),
                var(&v_norm, "auth-token"),
                var(&v_plain, "PUBLIC"),
            ],
            settings: ProjectSettings {
                secret_variables: vec![v_cli.clone(), v_exact.clone(), v_norm.clone()],
                ..Default::default()
            },
            ..Default::default()
        };
        let env: HashMap<&str, &str> = HashMap::from([
            ("CYBERAPI_SECRET_api-key", "from-exact-env"),
            ("CYBERAPI_SECRET_API_KEY", "from-norm-env"),
            ("CYBERAPI_SECRET_db.pass", "exact-db-secret"),
            ("CYBERAPI_SECRET_DB_PASS", "norm-db-secret"),
            ("CYBERAPI_SECRET_AUTH_TOKEN", "norm-auth-secret"),
            ("CYBERAPI_SECRET_PUBLIC", "should-not-inject"),
        ]);
        let res = resolve_secrets_with(
            &config,
            &[
                ("api-key".into(), "old".into()),
                ("api-key".into(), "cli-secret".into()),
            ],
            |k| env.get(k).map(|s| (*s).to_string()),
        );
        assert_eq!(res.store_values.get(&v_cli), Some("cli-secret"));
        assert_eq!(res.store_values.get(&v_exact), Some("exact-db-secret"));
        assert_eq!(res.store_values.get(&v_norm), Some("norm-auth-secret"));
        assert_eq!(res.store_values.get(&v_plain), None);
    }
}
