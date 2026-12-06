//! G7 / R16a: shared outbound webhook dispatch, `--max-sends` concurrency
//! accounting (`CountedEngine`), and external URL construction for notification
//! deep links.

use crate::in_flight::InFlight;
use cyberapi_core::model::HttpMethod;
use cyberapi_core::prefs::Timeouts;
use cyberapi_core::send::PreparedRequest;
use cyberapi_core::version;
use cyberapi_core::versions::{ProjectChangeAlert, format_project_change_alert};
use cyberapi_http::{HttpEngine, SendFuture, Watch};
use cyberapi_store_sql::{ProjectSyncEvent, SqlStore};
use serde_json::Value;
use std::sync::Arc;

/// Wraps an [`HttpEngine`] so every outbound request reserves a slot from the
/// bridge's `--max-sends` concurrency budget (`InFlight::start_global`).
#[derive(Clone)]
pub(crate) struct CountedEngine {
    pub(crate) engine: Arc<dyn HttpEngine>,
    pub(crate) in_flight: Arc<InFlight>,
}

impl HttpEngine for CountedEngine {
    fn send(&self, request: PreparedRequest) -> SendFuture {
        let engine = self.engine.clone();
        let in_flight = self.in_flight.clone();
        Box::pin(async move {
            let _permit = in_flight.start_global()?;
            engine.send(request).await
        })
    }

    fn send_watched(&self, request: PreparedRequest, watch: Watch) -> SendFuture {
        let engine = self.engine.clone();
        let in_flight = self.in_flight.clone();
        Box::pin(async move {
            let _permit = in_flight.start_global()?;
            engine.send_watched(request, watch).await
        })
    }
}

/// Sends one JSON webhook notification using `engine` (enforcing
/// `TargetPolicy::PublicOnly` + `--allow-target` and `InFlight`).
pub(crate) async fn send_webhook(engine: &dyn HttpEngine, url: &str, payload: &Value) -> Result<(), String> {
    let body = serde_json::to_vec(payload).map_err(|err| err.to_string())?;
    let request = PreparedRequest {
        method: HttpMethod::Post,
        url: url.to_string(),
        headers: vec![
            ("Content-Type".into(), "application/json".into()),
            ("User-Agent".into(), format!("CyberAPI/{} (webhook)", version::VERSION)),
        ],
        body,
        timeouts: Timeouts {
            connect: 10,
            write: 15,
            read: 15,
        },
        ..Default::default()
    };
    let exchange = engine.send(request).await.map_err(|err| err.to_string())?;
    if exchange.status >= 400 {
        return Err(format!("webhook answered HTTP {}", exchange.status));
    }
    Ok(())
}

/// Delivers R16a project-sync notifications to all enabled channels subscribing
/// to project changes (`on_project_change`). Never blocks or fails the sync.
pub(crate) async fn send_project_sync_notifications(
    store: &SqlStore,
    counted_engine: &CountedEngine,
    public_url: Option<&str>,
    event: ProjectSyncEvent,
) {
    let channels = match store.project_channels(&event.collection).await {
        Ok(channels) => channels,
        Err(error) => {
            tracing::warn!(collection = %event.collection, %error, "failed loading project notification channels");
            return;
        }
    };
    let targets: Vec<_> = channels
        .into_iter()
        .filter(|ch| ch.enabled && ch.on_project_change)
        .collect();
    if targets.is_empty() {
        return;
    }
    let compare_url = public_url.map(|base| match event.version_id.as_deref() {
        Some(vid) => format!("{base}/#project={}&version={vid}", event.collection),
        None => format!("{base}/#project={}&version=latest", event.collection),
    });
    let alert = ProjectChangeAlert {
        project_id: &event.collection,
        project_name: &event.project_name,
        actor: &event.actor,
        revision: event.revision,
        version_id: event.version_id.as_deref(),
        synced_at: event.synced_at,
        summary: event.summary,
        compare_url: compare_url.as_deref(),
    };
    for channel in targets {
        let payload = format_project_change_alert(&alert, channel.kind);
        if let Err(error) = send_webhook(counted_engine, &channel.url, &payload).await {
            tracing::warn!(
                collection = %event.collection,
                channel = %channel.id,
                revision = event.revision,
                %error,
                "project change webhook failed"
            );
        }
    }
}

/// Resolves the external base URL used in monitor/project-change notification
/// deep links, preferring `--public-url` or deriving origin + `base_path` from
/// `--oidc-redirect`.
pub(crate) fn public_base_url(
    configured: Option<&str>,
    oidc_redirect: Option<&str>,
    base_path: &str,
) -> Option<String> {
    if let Some(raw) = configured.map(str::trim).filter(|s| !s.is_empty())
        && let Ok(parsed) = url::Url::parse(raw)
        && matches!(parsed.scheme(), "http" | "https")
        && parsed.host_str().is_some()
    {
        return Some(raw.trim_end_matches('/').to_string());
    }
    if let Some(redirect) = oidc_redirect.map(str::trim).filter(|s| !s.is_empty())
        && let Ok(parsed) = url::Url::parse(redirect)
        && matches!(parsed.scheme(), "http" | "https")
        && let Some(host) = parsed.host_str()
    {
        let origin = match parsed.port() {
            Some(port) => format!("{}://{host}:{port}", parsed.scheme()),
            None => format!("{}://{host}", parsed.scheme()),
        };
        let prefix = base_path.trim_end_matches('/');
        return Some(format!("{origin}{prefix}"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_public_base_url_from_explicit_or_oidc_redirect() {
        assert_eq!(
            public_base_url(
                Some("https://api.example.com/cyberapi/"),
                Some("https://other.test/v1/oidc/callback"),
                "/cyberapi"
            ),
            Some("https://api.example.com/cyberapi".into())
        );
        assert_eq!(
            public_base_url(
                None,
                Some("https://sso.example.com:8443/prefix/v1/oidc/callback"),
                "/prefix"
            ),
            Some("https://sso.example.com:8443/prefix".into())
        );
        assert_eq!(public_base_url(None, None, ""), None);
    }
}
