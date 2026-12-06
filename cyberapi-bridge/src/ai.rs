//! H3: Server-side OpenAI-compatible AI forwarding proxy (`--ai-*`).
//!
//! Credentials remain strictly on the bridge; clients query `/v1/ai` for public
//! availability/model metadata and POST prompts to `/v1/ai/stream`, receiving
//! streamed NDJSON [`StreamReply`] chunks subject to per-account rate limiting.

use crate::{AbortOnDrop, Bridge, auth::signed_in, ndjson};
use axum::extract::{Json, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use cyberapi_core::ai_actions::{
    AiChatRequest, ServerAiStatus, build_openai_stream_body, chat_completions_url, parse_provider_error,
};
use cyberapi_core::model::HttpMethod;
use cyberapi_core::prefs::{HttpVersion, Timeouts};
use cyberapi_core::self_check::redact_url_credentials;
use cyberapi_http::{HttpEngine, PreparedRequest, Watch, stop_signal};
use cyberapi_store_bridge::{SendReply, StreamReply};
use futures::StreamExt as _;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

/// Default maximum `/v1/ai/stream` calls per account in a 60-second window.
pub const DEFAULT_AI_RATE_LIMIT: usize = 20;
const RATE_WINDOW: Duration = Duration::from_secs(60);
const MAX_MESSAGES: usize = 8;
const MAX_TOTAL_PROMPT_BYTES: usize = 128 * 1024;
const MAX_IN_FLIGHT_AI: usize = 16;

/// Server-wide OpenAI-compatible AI configuration passed at startup (`main.rs`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AiOptions {
    pub endpoint: Option<String>,
    pub model: Option<String>,
    pub api_key: Option<String>,
    pub rate_limit_per_minute: usize,
}

#[derive(Default)]
struct RateLimiter(Mutex<HashMap<String, VecDeque<Instant>>>);

impl RateLimiter {
    fn allow(&self, account: &str, limit: usize, now: Instant) -> bool {
        let mut guard = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let recent = guard.entry(account.to_string()).or_default();
        while recent.front().is_some_and(|at| now.duration_since(*at) >= RATE_WINDOW) {
            recent.pop_front();
        }
        if recent.len() >= limit {
            return false;
        }
        recent.push_back(now);
        true
    }
}

/// Runtime AI forwarding state held by [`Bridge`].
#[derive(Clone)]
pub(crate) struct AiService {
    endpoint_url: String,
    model: String,
    api_key: Option<String>,
    rate_limit: usize,
    limiter: Arc<RateLimiter>,
    slots: Arc<Semaphore>,
    engine: Arc<dyn HttpEngine>,
}

impl AiService {
    pub(crate) fn configure(options: AiOptions, engine: Arc<dyn HttpEngine>) -> Result<Option<Self>, String> {
        let endpoint_raw = options.endpoint.as_deref().map(str::trim).unwrap_or_default();
        let model = options.model.as_deref().map(str::trim).unwrap_or_default();
        if endpoint_raw.is_empty() && model.is_empty() {
            return Ok(None);
        }
        if endpoint_raw.is_empty() || model.is_empty() {
            return Err("both --ai-endpoint and --ai-model are required when enabling server AI".into());
        }
        let endpoint_url = chat_completions_url(endpoint_raw)
            .ok_or_else(|| format!("invalid --ai-endpoint URL (expected http:// or https://): {endpoint_raw}"))?;
        let rate_limit = options.rate_limit_per_minute;
        if rate_limit == 0 {
            return Err("--ai-rate-limit must be at least 1".into());
        }
        let api_key = options
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        Ok(Some(Self {
            endpoint_url,
            model: model.to_string(),
            api_key,
            rate_limit,
            limiter: Arc::new(RateLimiter::default()),
            slots: Arc::new(Semaphore::new(MAX_IN_FLIGHT_AI)),
            engine,
        }))
    }

    pub(crate) fn status(&self) -> ServerAiStatus {
        ServerAiStatus {
            enabled: true,
            model: Some(self.model.clone()),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn endpoint_url(&self) -> &str {
        &self.endpoint_url
    }

    /// G10: probes the configured OpenAI-compatible chat completions endpoint with a short timeout.
    pub(crate) async fn check_connectivity(&self) -> Result<String, String> {
        let _permit = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| "AI proxy is busy".to_string())?;
        let mut headers = vec![
            ("content-type".to_string(), "application/json".to_string()),
            ("accept".to_string(), "application/json".to_string()),
        ];
        if let Some(key) = &self.api_key {
            headers.push(("authorization".to_string(), format!("Bearer {key}")));
        }
        let body = serde_json::to_vec(&serde_json::json!({
            "model": self.model,
            "stream": false,
            "messages": [{ "role": "user", "content": "Reply with OK." }],
        }))
        .map_err(|e| e.to_string())?;
        let prepared = PreparedRequest {
            method: HttpMethod::Post,
            url: self.endpoint_url.clone(),
            headers,
            body,
            timeouts: Timeouts {
                connect: 10,
                write: 10,
                read: 15,
            },
            accept_invalid_certs: false,
            http_version: HttpVersion::Auto,
            streams: false,
            ..Default::default()
        };
        let exchange = self.engine.send(prepared).await.map_err(|e| e.to_string())?;
        if !(200..300).contains(&exchange.status) {
            return Err(parse_provider_error(exchange.status, &exchange.body));
        }
        let valid_reply = serde_json::from_slice::<serde_json::Value>(&exchange.body)
            .ok()
            .and_then(|val| val.get("choices").and_then(|c| c.as_array()).map(|_| ()))
            .is_some();
        if !valid_reply {
            return Err("AI endpoint did not return an OpenAI chat completions JSON response".into());
        }
        Ok(format!(
            "{} ({})",
            self.model,
            redact_url_credentials(&self.endpoint_url)
        ))
    }
}

fn validate_chat_request(req: &AiChatRequest) -> Result<(), &'static str> {
    if req.messages.is_empty() {
        return Err("messages must not be empty");
    }
    if req.messages.len() > MAX_MESSAGES {
        return Err("too many messages");
    }
    let mut total = 0usize;
    for msg in &req.messages {
        if !matches!(msg.role.as_str(), "system" | "user" | "assistant") {
            return Err("unsupported message role");
        }
        total = total.saturating_add(msg.content.len());
    }
    if total > MAX_TOTAL_PROMPT_BYTES {
        return Err("prompt exceeds 128 KB limit");
    }
    Ok(())
}

/// `GET` / `POST /v1/ai`: tells a signed-in client whether the bridge forwards AI actions.
pub async fn status(State(bridge): State<Bridge>, headers: HeaderMap) -> Response {
    if let Err(status) = signed_in(&bridge.inner.store, &headers).await {
        return status.into_response();
    }
    let info = bridge
        .inner
        .ai
        .as_ref()
        .map_or_else(ServerAiStatus::default, AiService::status);
    axum::Json(info).into_response()
}

/// `POST /v1/ai/stream`: forwards OpenAI Chat Completions requests for the signed-in account.
pub async fn stream(State(bridge): State<Bridge>, headers: HeaderMap, Json(req): Json<AiChatRequest>) -> Response {
    let account = match signed_in(&bridge.inner.store, &headers).await {
        Ok(account) => account,
        Err(status) => return status.into_response(),
    };
    let Some(ai) = &bridge.inner.ai else {
        return (StatusCode::NOT_FOUND, "AI is not configured on this server").into_response();
    };
    if let Err(reason) = validate_chat_request(&req) {
        return (StatusCode::BAD_REQUEST, reason).into_response();
    }
    if !ai.limiter.allow(account.id.as_str(), ai.rate_limit, Instant::now()) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "60")],
            "too many AI requests; try again later",
        )
            .into_response();
    }
    let Ok(permit) = ai.slots.clone().try_acquire_owned() else {
        return (StatusCode::TOO_MANY_REQUESTS, "AI proxy is busy; try again later").into_response();
    };
    let mut out_headers = vec![
        ("content-type".to_string(), "application/json".to_string()),
        ("accept".to_string(), "text/event-stream".to_string()),
        ("accept-encoding".to_string(), "identity".to_string()),
    ];
    if let Some(key) = &ai.api_key {
        out_headers.push(("authorization".to_string(), format!("Bearer {key}")));
    }
    let prepared = PreparedRequest {
        method: HttpMethod::Post,
        url: ai.endpoint_url.clone(),
        headers: out_headers,
        body: build_openai_stream_body(&ai.model, &req.messages),
        timeouts: Timeouts {
            connect: 15,
            write: 30,
            read: 120,
        },
        accept_invalid_certs: false,
        http_version: HttpVersion::Auto,
        streams: true,
        ..Default::default()
    };

    tracing::info!(account = %account.id, model = %ai.model, "ai proxy stream");

    let (lines, answer) = futures::channel::mpsc::unbounded::<Vec<u8>>();
    let told = lines.clone();
    let (keep_going, stop) = stop_signal();
    let watch = Watch {
        progress: Arc::new(move |progress| {
            let _ = told.unbounded_send(StreamReply::Progress(progress).line());
        }),
        stop,
    };
    let engine = ai.engine.clone();
    let task = tokio::spawn(async move {
        let _permit = permit;
        let _keep_going = keep_going;
        let reply = match engine.send_watched(prepared, watch).await {
            Ok(mut exchange) => {
                if exchange.stream.is_some() {
                    exchange.body.clear();
                }
                SendReply::Ok(Box::new(exchange))
            }
            Err(error) => SendReply::Err(error),
        };
        let _ = lines.unbounded_send(StreamReply::Done(reply).line());
    });
    let guard = AbortOnDrop(task.abort_handle());
    let body = answer.map(move |line| {
        let _ = &guard;
        Ok::<_, std::convert::Infallible>(line)
    });
    ndjson(axum::body::Body::from_stream(body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_core::ai_actions::ChatMessage;
    use cyberapi_http::{SendError, SendFuture};

    struct DummyEngine;
    impl HttpEngine for DummyEngine {
        fn send(&self, _: PreparedRequest) -> SendFuture {
            Box::pin(async {
                Err(SendError::Http {
                    message: "unused".into(),
                })
            })
        }
    }

    #[test]
    fn configure_defaults_off_and_validates_pairs() {
        let eng = Arc::new(DummyEngine);
        assert!(
            AiService::configure(AiOptions::default(), eng.clone())
                .expect("disabled")
                .is_none()
        );
        let partial = AiService::configure(
            AiOptions {
                endpoint: Some("https://api.openai.com/v1".into()),
                ..Default::default()
            },
            eng.clone(),
        );
        assert!(partial.is_err());

        let ready = AiService::configure(
            AiOptions {
                endpoint: Some("http://127.0.0.1:11434/v1".into()),
                model: Some("qwen2.5-coder".into()),
                api_key: Some("  secret-k  ".into()),
                rate_limit_per_minute: 5,
            },
            eng,
        )
        .expect("configured")
        .expect("some");
        assert_eq!(ready.endpoint_url(), "http://127.0.0.1:11434/v1/chat/completions");
        assert_eq!(
            ready.status(),
            ServerAiStatus {
                enabled: true,
                model: Some("qwen2.5-coder".into())
            }
        );
    }

    #[test]
    fn rate_limiter_enforces_per_account_sliding_window() {
        let limiter = RateLimiter::default();
        let t0 = Instant::now();
        assert!(limiter.allow("acc-a", 2, t0));
        assert!(limiter.allow("acc-a", 2, t0));
        assert!(!limiter.allow("acc-a", 2, t0));
        assert!(limiter.allow("acc-b", 2, t0));
        assert!(limiter.allow("acc-a", 2, t0 + Duration::from_secs(61)));
    }

    #[test]
    fn validates_chat_messages_strictly() {
        let empty = AiChatRequest { messages: vec![] };
        assert!(validate_chat_request(&empty).is_err());

        let bad_role = AiChatRequest {
            messages: vec![ChatMessage {
                role: "tool".into(),
                content: "x".into(),
            }],
        };
        assert!(validate_chat_request(&bad_role).is_err());
    }
}
