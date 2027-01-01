//! Read-only project snapshot endpoint for `cyberapi-cli` (`POST /v1/cli/project`).
//!
//! Authenticates exclusively with an account's `cat_` MCP token sent in a
//! request header (`Authorization: Bearer cat_…` or `X-CyberAPI-Token: cat_…`),
//! enforces the per-account MCP call rate limit, resolves the requested project
//! against the caller's visible projects, and returns `CliProjectSnapshot`
//! with all secret variable values scrubbed to `""`.

use crate::Bridge;
use crate::auth::{hash_token, unix_now};
use crate::mcp::CALLS_PER_MINUTE;
use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use cyberapi_core::VariableId;
use cyberapi_core::directory::{MCP_TOKEN_PREFIX, McpToken};
use cyberapi_core::model::Collection;
use cyberapi_core::sync::ProjectConfig;
use cyberapi_core::version::MODEL;
use cyberapi_store::StoreError;
use cyberapi_store_bridge::{CliProjectRequest, CliProjectSnapshot, MODEL_HEADER};
use cyberapi_store_sql::Account;
use serde_json::json;
use std::collections::HashSet;
use std::time::Instant;

/// Serves `POST /v1/cli/project` for `cyberapi-cli`.
pub(crate) async fn handle(State(bridge): State<Bridge>, headers: HeaderMap, body: Bytes) -> Response {
    let Some((account, token)) = authenticate_mcp(&bridge, &headers).await else {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
            Json(json!({
                "error": "an MCP token header is required (Authorization: Bearer cat_… or X-CyberAPI-Token: cat_…)"
            })),
        )
            .into_response();
    };
    if !bridge.inner.mcp_calls.allow(account.id.as_str(), Instant::now()) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "60")],
            Json(json!({
                "error": format!("more than {CALLS_PER_MINUTE} calls in a minute: wait a little and try again")
            })),
        )
            .into_response();
    }
    let request: CliProjectRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(error) => {
            return json_error(StatusCode::BAD_REQUEST, format!("invalid request body: {error}"));
        }
    };
    let wanted = request.project.trim();
    if wanted.is_empty() {
        return json_error(StatusCode::BAD_REQUEST, "project id or name is required");
    }

    let storage = bridge.inner.store.scoped(account.id.clone());
    let visible = match storage.collections().list().await {
        Ok(list) => list,
        Err(error) => return crate::internal(error),
    };
    let mut collection = match resolve_project(&visible, wanted) {
        Ok(found) => found,
        Err((status, message)) => return json_error(status, message),
    };

    let config_at = match storage.tree().config(collection.id.clone()).await {
        Ok(config_at) => config_at,
        Err(StoreError::NotFound { .. }) => return json_error(StatusCode::NOT_FOUND, "project not found"),
        Err(StoreError::Forbidden { .. }) => return json_error(StatusCode::FORBIDDEN, "access denied"),
        Err(error) => return crate::internal(error),
    };
    collection.revision = config_at.revision;
    let mut config = config_at.config;
    scrub_secrets(&mut config);

    tracing::info!(
        account = %account.name,
        token = %token.name,
        project = %collection.id,
        "cli project snapshot"
    );

    let mut response = Json(CliProjectSnapshot {
        collection,
        revision: config_at.revision,
        config,
    })
    .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(MODEL_HEADER, HeaderValue::from(MODEL));
    response
}

fn json_error(status: StatusCode, message: impl Into<String>) -> Response {
    (status, Json(json!({ "error": message.into() }))).into_response()
}

/// Extracts a header-only `cat_` MCP token from `Authorization: Bearer cat_…`
/// or `X-CyberAPI-Token: cat_…`. Rejects cookies, desktop bearer tokens, and
/// non-`cat_` values.
fn mcp_header_token(headers: &HeaderMap) -> Option<&str> {
    if let Some(auth) = headers.get(header::AUTHORIZATION) {
        let value = auth.to_str().ok()?;
        let token = value
            .strip_prefix("Bearer ")
            .or_else(|| value.strip_prefix("bearer "))?
            .trim();
        return token.starts_with(MCP_TOKEN_PREFIX).then_some(token);
    }
    headers
        .get("x-cyberapi-token")
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|token| token.starts_with(MCP_TOKEN_PREFIX))
}

async fn authenticate_mcp(bridge: &Bridge, headers: &HeaderMap) -> Option<(Account, McpToken)> {
    let token = mcp_header_token(headers)?;
    let hash = hash_token(token);
    match bridge.inner.store.mcp_token_account(&hash, unix_now()).await {
        Ok(found) => found,
        Err(error) => {
            tracing::warn!(%error, "an MCP token could not be looked up");
            None
        }
    }
}

/// Resolves `wanted` against `projects`: exact `CollectionId` first, else
/// case-insensitive `Collection.name`. Ambiguous names return 400 listing
/// `<id> (<name>)` so CI can disambiguate.
fn resolve_project(projects: &[Collection], wanted: &str) -> Result<Collection, (StatusCode, String)> {
    if let Some(exact) = projects.iter().find(|c| c.id.as_str() == wanted) {
        return Ok(exact.clone());
    }
    let needle = wanted.to_lowercase();
    let matches: Vec<&Collection> = projects.iter().filter(|c| c.name.to_lowercase() == needle).collect();
    match matches.as_slice() {
        [] => Err((StatusCode::NOT_FOUND, format!("project {wanted:?} not found"))),
        [one] => Ok((*one).clone()),
        many => {
            let mut choices: Vec<String> = many.iter().map(|c| format!("{} ({})", c.id, c.name)).collect();
            choices.sort();
            Err((
                StatusCode::BAD_REQUEST,
                format!(
                    "multiple projects match {wanted:?}: {}; pass the project id instead",
                    choices.join(", ")
                ),
            ))
        }
    }
}

fn scrub_secrets(config: &mut ProjectConfig) {
    if config.settings.secret_variables.is_empty() {
        return;
    }
    let secret_ids: HashSet<&VariableId> = config.settings.secret_variables.iter().collect();
    for variable in &mut config.variables {
        if secret_ids.contains(&variable.id) {
            variable.value.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_core::CollectionId;
    use cyberapi_core::model::{ProjectSettings, Variable, VariableCategory};

    #[test]
    fn mcp_header_token_accepts_only_cat_headers() {
        let mut headers = HeaderMap::new();
        assert_eq!(mcp_header_token(&headers), None);

        headers.insert(header::COOKIE, HeaderValue::from_static("cyberapi_session=sess"));
        assert_eq!(mcp_header_token(&headers), None);

        headers.insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer desktop_tok"));
        assert_eq!(mcp_header_token(&headers), None);

        // Even with X-CyberAPI-Token present, non-cat_ Authorization is refused.
        headers.insert("x-cyberapi-token", HeaderValue::from_static("cat_via_hdr"));
        assert_eq!(mcp_header_token(&headers), None);

        headers.remove(header::AUTHORIZATION);
        assert_eq!(mcp_header_token(&headers), Some("cat_via_hdr"));

        headers.insert("x-cyberapi-token", HeaderValue::from_static("desktop_tok"));
        assert_eq!(mcp_header_token(&headers), None);

        headers.insert(header::AUTHORIZATION, HeaderValue::from_static("bearer cat_via_auth"));
        assert_eq!(mcp_header_token(&headers), Some("cat_via_auth"));
    }

    #[test]
    fn resolve_project_matches_id_then_case_insensitive_name_and_lists_ambiguities() {
        let projects = vec![
            Collection {
                id: CollectionId::new("01PROJ_A"),
                name: "Shop".into(),
                ..Default::default()
            },
            Collection {
                id: CollectionId::new("01PROJ_B"),
                name: "shop".into(),
                ..Default::default()
            },
            Collection {
                id: CollectionId::new("01PROJ_C"),
                name: "Billing".into(),
                ..Default::default()
            },
        ];

        assert_eq!(
            resolve_project(&projects, "01PROJ_B").expect("id match").id,
            CollectionId::new("01PROJ_B")
        );
        assert_eq!(
            resolve_project(&projects, "BILLING").expect("name match").id,
            CollectionId::new("01PROJ_C")
        );
        let (status, msg) = resolve_project(&projects, "Shop").expect_err("ambiguous");
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(
            msg.contains("01PROJ_A (Shop)") && msg.contains("01PROJ_B (shop)"),
            "{msg}"
        );

        let (status, _) = resolve_project(&projects, "Unknown").expect_err("missing");
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[test]
    fn scrub_secrets_clears_only_secret_variables() {
        let s1 = VariableId::new("v1");
        let p1 = VariableId::new("v2");
        let mut config = ProjectConfig {
            variables: vec![
                Variable {
                    id: s1.clone(),
                    collection: CollectionId::default(),
                    category: VariableCategory::Environment,
                    name: "API_KEY".into(),
                    value: "leaked".into(),
                    enabled: true,
                    environment: None,
                    created_at: Default::default(),
                    updated_at: Default::default(),
                },
                Variable {
                    id: p1,
                    collection: CollectionId::default(),
                    category: VariableCategory::Environment,
                    name: "HOST".into(),
                    value: "https://api.example".into(),
                    enabled: true,
                    environment: None,
                    created_at: Default::default(),
                    updated_at: Default::default(),
                },
            ],
            settings: ProjectSettings {
                secret_variables: vec![s1],
                ..Default::default()
            },
            ..Default::default()
        };
        scrub_secrets(&mut config);
        assert_eq!(config.variables[0].value, "");
        assert_eq!(config.variables[1].value, "https://api.example");
    }
}
