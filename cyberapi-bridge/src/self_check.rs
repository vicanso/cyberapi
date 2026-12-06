//! G10: Non-persisted bridge deployment self-check endpoint (`POST` / `GET /v1/self-check`).

use crate::Bridge;
use crate::auth::signed_in;
use crate::git_repo::check_push_access;
use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use cyberapi_core::self_check::{
    CheckSection, SelfCheckItem, SelfCheckReport, SelfCheckStatus, redact_url_credentials,
};
use cyberapi_store_sql::Dialect;

/// Executes live deployment checks on `cyberapi-bridge` for system administrators only.
pub(crate) async fn handle(State(bridge): State<Bridge>, headers: HeaderMap) -> Response {
    let account = match signed_in(&bridge.inner.store, &headers).await {
        Ok(account) => account,
        Err(status) => return status.into_response(),
    };
    if !account.admin {
        return (
            StatusCode::FORBIDDEN,
            "only a system administrator may run deployment self-checks",
        )
            .into_response();
    }

    let (database, allow_target, oidc, git_mirror, ai, monitor) = tokio::join!(
        check_database(&bridge),
        check_allow_target(&bridge),
        check_oidc(&bridge),
        check_git_mirror(&bridge),
        check_ai(&bridge),
        check_monitor_scheduler(&bridge),
    );

    Json(SelfCheckReport {
        items: vec![database, allow_target, oidc, git_mirror, ai, monitor],
    })
    .into_response()
}

async fn check_database(bridge: &Bridge) -> SelfCheckItem {
    let dialect = match bridge.inner.store.dialect() {
        Dialect::Postgres => "PostgreSQL",
        Dialect::MySql => "MySQL",
    };
    match bridge.inner.store.account_count().await {
        Ok(_) => SelfCheckItem {
            section: CheckSection::Database,
            status: SelfCheckStatus::Ok,
            note: Some(dialect.to_string()),
            error: None,
        },
        Err(err) => SelfCheckItem {
            section: CheckSection::Database,
            status: SelfCheckStatus::Error,
            note: Some(dialect.to_string()),
            error: Some(err.to_string()),
        },
    }
}

async fn check_allow_target(bridge: &Bridge) -> SelfCheckItem {
    let targets = &bridge.inner.allow_targets;
    let note = (!targets.is_empty()).then(|| targets.join(", "));
    SelfCheckItem {
        section: CheckSection::AllowTarget,
        status: SelfCheckStatus::Ok,
        note,
        error: None,
    }
}

async fn check_oidc(bridge: &Bridge) -> SelfCheckItem {
    let Some(oidc) = &bridge.inner.oidc else {
        return SelfCheckItem {
            section: CheckSection::Oidc,
            status: SelfCheckStatus::Unconfigured,
            note: None,
            error: None,
        };
    };
    match oidc.check_health(bridge.inner.engine.as_ref()).await {
        Ok(issuer) => SelfCheckItem {
            section: CheckSection::Oidc,
            status: SelfCheckStatus::Ok,
            note: Some(issuer),
            error: None,
        },
        Err(reason) => SelfCheckItem {
            section: CheckSection::Oidc,
            status: SelfCheckStatus::Error,
            note: None,
            error: Some(reason),
        },
    }
}

async fn check_git_mirror(bridge: &Bridge) -> SelfCheckItem {
    let Some((service, _)) = &bridge.inner.git_mirror else {
        return SelfCheckItem {
            section: CheckSection::GitMirror,
            status: SelfCheckStatus::Unconfigured,
            note: None,
            error: None,
        };
    };
    let repo_cfg = service.repo().clone();
    let note = Some(format!(
        "{} ({})",
        redact_url_credentials(&repo_cfg.url),
        repo_cfg.branch
    ));
    match tokio::task::spawn_blocking(move || check_push_access(&repo_cfg)).await {
        Ok(Ok(())) => SelfCheckItem {
            section: CheckSection::GitMirror,
            status: SelfCheckStatus::Ok,
            note,
            error: None,
        },
        Ok(Err(reason)) => SelfCheckItem {
            section: CheckSection::GitMirror,
            status: SelfCheckStatus::Error,
            note,
            error: Some(reason),
        },
        Err(join_err) => SelfCheckItem {
            section: CheckSection::GitMirror,
            status: SelfCheckStatus::Error,
            note,
            error: Some(join_err.to_string()),
        },
    }
}

async fn check_ai(bridge: &Bridge) -> SelfCheckItem {
    let Some(ai) = &bridge.inner.ai else {
        return SelfCheckItem {
            section: CheckSection::Ai,
            status: SelfCheckStatus::Unconfigured,
            note: None,
            error: None,
        };
    };
    match ai.check_connectivity().await {
        Ok(summary) => SelfCheckItem {
            section: CheckSection::Ai,
            status: SelfCheckStatus::Ok,
            note: Some(summary),
            error: None,
        },
        Err(reason) => SelfCheckItem {
            section: CheckSection::Ai,
            status: SelfCheckStatus::Error,
            note: None,
            error: Some(reason),
        },
    }
}

async fn check_monitor_scheduler(bridge: &Bridge) -> SelfCheckItem {
    match bridge.inner.monitors.check_health().await {
        Ok(key_state) => SelfCheckItem {
            section: CheckSection::MonitorScheduler,
            status: SelfCheckStatus::Ok,
            note: Some(key_state.to_string()),
            error: None,
        },
        Err(reason) => SelfCheckItem {
            section: CheckSection::MonitorScheduler,
            status: SelfCheckStatus::Error,
            note: None,
            error: Some(reason),
        },
    }
}
