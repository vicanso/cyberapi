//! H3: Contextual AI routing, configuration state, and OpenAI-compatible SSE
//! streaming client (local endpoint on desktop, or bridge `/v1/ai/stream`).

use crate::ai_local::{self, AiLocalConfig};
use cyberapi_core::ai_actions::{
    AiChatRequest, ChatMessage, ServerAiStatus, build_openai_stream_body, chat_completions_url,
    parse_non_stream_completion, parse_provider_error,
};
use cyberapi_core::ai_stream::{AiStreamAggregator, AiStreamSummary};
use cyberapi_core::model::HttpMethod;
use cyberapi_core::prefs::Timeouts;
use cyberapi_core::send::PreparedRequest;
use cyberapi_core::sse;
use cyberapi_http::{HttpEngine, Progress, Stop, Watch, stop_signal};
use cyberapi_store_bridge::{Transport, ai_status, stream_ai};
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui_kit::{AppContext as _, Context};
use std::sync::{Arc, Mutex};
use web_time::Instant;

const MAX_FALLBACK_BYTES: usize = 512 * 1024;

/// Resolved AI destination for a request/workspace context.
#[derive(Clone)]
pub enum AiRoute {
    Local {
        endpoint: String,
        model: String,
        api_key: String,
    },
    Server {
        model: String,
        address: Option<String>,
        transport: Arc<dyn Transport>,
    },
}

impl std::fmt::Debug for AiRoute {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Local { endpoint, model, .. } => f
                .debug_struct("AiRoute::Local")
                .field("endpoint", endpoint)
                .field("model", model)
                .finish(),
            Self::Server { model, address, .. } => f
                .debug_struct("AiRoute::Server")
                .field("model", model)
                .field("address", address)
                .finish(),
        }
    }
}

impl AiRoute {
    /// Configured model name (`""` if server omitted one).
    pub fn model(&self) -> &str {
        match self {
            Self::Local { model, .. } | Self::Server { model, .. } => model,
        }
    }

    /// True when routed through the team `cyberapi-bridge` `/v1/ai/stream` proxy.
    pub fn is_server(&self) -> bool {
        matches!(self, Self::Server { .. })
    }

    /// Human-readable destination shown in the pre-call transparency header.
    pub fn target_display(&self) -> String {
        match self {
            Self::Local { endpoint, .. } => chat_completions_url(endpoint).unwrap_or_else(|| endpoint.clone()),
            Self::Server { address, .. } => match address.as_deref().filter(|s| !s.is_empty()) {
                Some(addr) => format!("{}/v1/ai/stream", addr.trim_end_matches('/')),
                None => "/v1/ai/stream".to_string(),
            },
        }
    }
}

/// Snapshot emitted incrementally while streaming AI tokens.
#[derive(Clone, Debug, Default)]
pub struct AiStreamProgress {
    pub summary: AiStreamSummary,
    pub head_wait_ms: Option<u64>,
}

/// Application state holding desktop-local AI settings and browser-bridge AI
/// availability.
pub struct AiState {
    local: AiLocalConfig,
    web_status: ServerAiStatus,
}

impl AiState {
    pub fn new(web_transport: Option<Arc<dyn Transport>>, cx: &mut Context<Self>) -> Self {
        let local = ai_local::read();
        let state = Self {
            local,
            web_status: ServerAiStatus::default(),
        };
        if let Some(transport) = web_transport {
            cx.spawn(async move |this, cx| {
                let status = cx
                    .background_spawn(async move { ai_status(&*transport).await.unwrap_or_default() })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.web_status = status;
                    cx.notify();
                });
            })
            .detach();
        }
        state
    }

    #[cfg(any(test, not(target_family = "wasm")))]
    pub(crate) fn empty_for_test() -> Self {
        Self {
            local: AiLocalConfig::default(),
            web_status: ServerAiStatus::default(),
        }
    }

    pub fn local(&self) -> &AiLocalConfig {
        &self.local
    }

    pub fn set_local(&mut self, config: AiLocalConfig, cx: &mut Context<Self>) -> bool {
        let normalized = AiLocalConfig {
            enabled: config.enabled,
            endpoint: config.endpoint.trim().to_string(),
            model: config.model.trim().to_string(),
            api_key: config.api_key,
        };
        let saved = ai_local::write(&normalized);
        self.local = normalized;
        cx.notify();
        saved
    }

    pub fn web_status(&self) -> &ServerAiStatus {
        &self.web_status
    }

    #[cfg(test)]
    pub(crate) fn set_web_status_for_test(&mut self, status: ServerAiStatus, cx: &mut Context<Self>) {
        self.web_status = status;
        cx.notify();
    }
}

struct StreamAcc {
    started: Instant,
    first_head_ms: Option<u64>,
    parser: sse::Parser,
    aggregator: AiStreamAggregator,
    raw_head: Vec<u8>,
}

impl StreamAcc {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            first_head_ms: None,
            parser: sse::Parser::default(),
            aggregator: AiStreamAggregator::new(),
            raw_head: Vec::new(),
        }
    }
}

fn build_local_request(
    endpoint: &str,
    model: &str,
    api_key: &str,
    request: &AiChatRequest,
) -> Result<PreparedRequest, String> {
    if model.trim().is_empty() {
        return Err("Enter an AI model name".to_string());
    }
    let url = chat_completions_url(endpoint)
        .ok_or_else(|| "Enter a valid http:// or https:// AI endpoint URL".to_string())?;
    let mut headers = vec![
        ("Content-Type".to_string(), "application/json".to_string()),
        ("Accept".to_string(), "text/event-stream".to_string()),
    ];
    let key = api_key.trim();
    if !key.is_empty() {
        headers.push(("Authorization".to_string(), format!("Bearer {key}")));
    }
    Ok(PreparedRequest {
        method: HttpMethod::Post,
        url,
        headers,
        body: build_openai_stream_body(model, &request.messages),
        timeouts: Timeouts::default().effective(),
        streams: true,
        ..Default::default()
    })
}

fn make_stream_watch(progress_tx: UnboundedSender<AiStreamProgress>, stop: Stop) -> (Arc<Mutex<StreamAcc>>, Watch) {
    let acc = Arc::new(Mutex::new(StreamAcc::new()));
    let state = acc.clone();
    let watch = Watch {
        progress: Arc::new(move |event| {
            let Ok(mut guard) = state.lock() else {
                return;
            };
            let at = guard.started.elapsed().as_millis() as u64;
            match event {
                Progress::Head { .. } => {
                    if guard.first_head_ms.is_none() {
                        guard.first_head_ms = Some(at);
                    }
                }
                Progress::Body(chunk) => {
                    if guard.raw_head.len() < MAX_FALLBACK_BYTES {
                        let room = MAX_FALLBACK_BYTES - guard.raw_head.len();
                        let take = chunk.len().min(room);
                        guard.raw_head.extend_from_slice(&chunk[..take]);
                    }
                    let events = guard.parser.feed(&chunk, Some(at));
                    if !events.is_empty() {
                        for ev in &events {
                            guard.aggregator.push(ev);
                        }
                        let _ = progress_tx.unbounded_send(AiStreamProgress {
                            summary: guard.aggregator.summary().clone(),
                            head_wait_ms: guard.first_head_ms,
                        });
                    }
                }
            }
        }),
        stop,
    };
    (acc, watch)
}

fn finish_stream_acc(
    acc: &Arc<Mutex<StreamAcc>>,
    status: u16,
    exchange_body: &[u8],
) -> Result<AiStreamProgress, String> {
    let mut guard = acc.lock().map_err(|_| "AI stream state poisoned".to_string())?;
    let at = guard.started.elapsed().as_millis() as u64;
    let parser = std::mem::take(&mut guard.parser);
    if let Some(ev) = parser.finish(Some(at)) {
        guard.aggregator.push(&ev);
    }
    let fallback_bytes = if exchange_body.is_empty() {
        guard.raw_head.as_slice()
    } else {
        exchange_body
    };
    if status >= 400 {
        return Err(parse_provider_error(status, fallback_bytes));
    }
    let head_wait_ms = guard.first_head_ms;
    let mut summary = guard.aggregator.summary().clone();
    if summary.chunks == 0
        && !fallback_bytes.is_empty()
        && let Some(non_stream) = parse_non_stream_completion(fallback_bytes)
    {
        summary = non_stream;
    }
    if summary.content.trim().is_empty() && summary.reasoning.trim().is_empty() {
        if !fallback_bytes.is_empty() {
            return Err(parse_provider_error(status, fallback_bytes));
        }
        return Err("AI provider returned an empty response".to_string());
    }
    Ok(AiStreamProgress { summary, head_wait_ms })
}

/// Executes an AI chat completion request across either desktop-local HTTP or
/// the team bridge's `/v1/ai/stream`, emitting incremental SSE progress.
pub async fn run_ai_chat(
    route: AiRoute,
    engine: Arc<dyn HttpEngine>,
    request: AiChatRequest,
    progress_tx: UnboundedSender<AiStreamProgress>,
    stop: Stop,
) -> Result<AiStreamProgress, String> {
    let (acc, watch) = make_stream_watch(progress_tx, stop);
    let outcome = match route {
        AiRoute::Local {
            endpoint,
            model,
            api_key,
        } => {
            let prepared = build_local_request(&endpoint, &model, &api_key, &request)?;
            engine
                .send_watched(prepared, watch)
                .await
                .map_err(|err| err.to_string())?
        }
        AiRoute::Server { transport, .. } => stream_ai(transport, &request, watch)
            .await
            .map_err(|err| err.to_string())?,
    };
    finish_stream_acc(&acc, outcome.status, &outcome.body)
}

/// Sends a one-shot connectivity probe to a desktop-local OpenAI-compatible
/// provider using the exact unsaved inputs shown in Settings -> AI.
pub async fn test_local_ai_connection(
    engine: Arc<dyn HttpEngine>,
    endpoint: String,
    model: String,
    api_key: String,
) -> Result<String, String> {
    let (tx, _rx) = unbounded();
    let (_stop_tx, stop) = stop_signal();
    let probe = AiChatRequest {
        messages: vec![ChatMessage {
            role: "user".to_string(),
            content: "Reply with the single word OK.".to_string(),
        }],
    };
    let result = run_ai_chat(
        AiRoute::Local {
            endpoint,
            model: model.clone(),
            api_key,
        },
        engine,
        probe,
        tx,
        stop,
    )
    .await?;
    Ok(result.summary.model.filter(|m| !m.is_empty()).unwrap_or(model))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Extras;
    use crate::server_local::{self, ServerFile};
    use crate::states::AppStore;
    use cyberapi_core::CollectionId;
    use cyberapi_core::response::Exchange;
    use cyberapi_core::sync::CopyBinding;
    use cyberapi_http::SendFuture;
    use cyberapi_store::{MemoryStore, ServerCopyStore};
    use futures::StreamExt as _;
    use gpui_kit::TestAppContext;
    use std::future::Future;
    use std::pin::Pin;

    #[derive(Default)]
    struct MockBridgeEngine {
        response_status: Mutex<u16>,
        response_body: Mutex<String>,
        sse_chunks: Mutex<Vec<Vec<u8>>>,
    }

    impl MockBridgeEngine {
        fn with_reply(status: u16, body: &str) -> Self {
            Self {
                response_status: Mutex::new(status),
                response_body: Mutex::new(body.to_string()),
                sse_chunks: Mutex::new(Vec::new()),
            }
        }

        fn with_sse(chunks: Vec<&str>) -> Self {
            Self {
                response_status: Mutex::new(200),
                response_body: Mutex::new(String::new()),
                sse_chunks: Mutex::new(chunks.into_iter().map(|s| s.as_bytes().to_vec()).collect()),
            }
        }
    }

    impl HttpEngine for MockBridgeEngine {
        fn send(&self, request: PreparedRequest) -> SendFuture {
            let (status, body) = if request.url.ends_with("/v1/store") {
                (
                    200,
                    r#"{"ok":{"account":{"id":"a1","name":"alice","displayName":"Alice","admin":false,"disabled":false},"teams":[]}}"#.to_string(),
                )
            } else if request.url.ends_with("/v1/ai") {
                (200, r#"{"enabled":true,"model":"server-gpt"}"#.to_string())
            } else {
                (
                    *self.response_status.lock().expect("lock"),
                    self.response_body.lock().expect("lock").clone(),
                )
            };
            Box::pin(async move {
                Ok(Exchange {
                    status,
                    body: body.into_bytes(),
                    ..Default::default()
                })
            })
        }

        fn send_watched(&self, _request: PreparedRequest, watch: Watch) -> SendFuture {
            let status = *self.response_status.lock().expect("lock");
            let chunks = self.sse_chunks.lock().expect("lock").clone();
            let body = self.response_body.lock().expect("lock").clone();
            Box::pin(async move {
                (watch.progress)(Progress::Head {
                    status,
                    headers: Vec::new(),
                });
                for chunk in chunks {
                    (watch.progress)(Progress::Body(chunk));
                }
                Ok(Exchange {
                    status,
                    body: body.into_bytes(),
                    ..Default::default()
                })
            })
        }
    }

    struct MockWebTransport;
    impl Transport for MockWebTransport {
        fn post(
            &self,
            path: &'static str,
            _body: Vec<u8>,
        ) -> Pin<Box<dyn Future<Output = Result<cyberapi_store_bridge::Response, String>> + Send>> {
            let body = if path == cyberapi_store_bridge::AI_STATUS_PATH {
                br#"{"enabled":true,"model":"web-gpt"}"#.to_vec()
            } else {
                Vec::new()
            };
            Box::pin(async move { Ok(cyberapi_store_bridge::Response { status: 200, body }) })
        }
    }

    #[gpui_kit::test]
    async fn routing_enforces_local_override_and_server_only_fallback(cx: &mut TestAppContext) {
        ai_local::clear_for_test();
        server_local::write(&ServerFile {
            address: "https://bridge.test".into(),
            token: Some("tok".into()),
            account: Some("a1".into()),
            ..Default::default()
        });

        let store = MemoryStore::new();
        let copies: Arc<dyn ServerCopyStore> = Arc::new(store.clone());
        let server_cid = CollectionId::new("server-col");
        let local_cid = CollectionId::new("local-col");
        copies
            .bind(CopyBinding {
                collection: server_cid.clone(),
                account: cyberapi_core::AccountId::new("a1"),
                base: Some(1),
                unsynced: false,
            })
            .await
            .expect("bind");

        let engine: Arc<dyn HttpEngine> = Arc::new(MockBridgeEngine::default());
        let storage = store.storage();
        let extras = Extras {
            copies: Some(copies),
            ..Default::default()
        };
        cx.update(|cx| AppStore::for_test_with(storage, engine, extras, cx));
        cx.run_until_parked();

        // Local AI unconfigured + signed into AI-enabled bridge:
        // server project gets Server route; purely local project and None stay hidden (`None`).
        cx.update(|cx| {
            let app = AppStore::global(cx);
            assert!(app.ai_route_for(None, cx).is_none());
            assert!(app.ai_route_for(Some(&local_cid), cx).is_none());
            let server_route = app
                .ai_route_for(Some(&server_cid), cx)
                .expect("server copy uses bridge AI");
            assert!(server_route.is_server());
            assert_eq!(server_route.model(), "server-gpt");
            assert_eq!(server_route.target_display(), "https://bridge.test/v1/ai/stream");
        });

        // Desktop local AI configured: overrides bridge AI for ALL projects.
        cx.update(|cx| {
            let ai = AppStore::global(cx).ai().clone();
            ai.update(cx, |state, cx| {
                state.set_local(
                    AiLocalConfig {
                        enabled: true,
                        endpoint: "http://127.0.0.1:11434/v1".into(),
                        model: "qwen2.5-coder".into(),
                        api_key: "sk-test".into(),
                    },
                    cx,
                );
            });
            let app = AppStore::global(cx);
            for cid in [None, Some(&local_cid), Some(&server_cid)] {
                let route = app.ai_route_for(cid, cx).expect("local AI applies everywhere");
                assert!(!route.is_server());
                assert_eq!(route.model(), "qwen2.5-coder");
            }
        });

        ai_local::clear_for_test();
        server_local::write(&ServerFile::default());
    }

    #[gpui_kit::test]
    async fn web_transport_uses_server_ai_when_enabled(cx: &mut TestAppContext) {
        ai_local::clear_for_test();
        let store = MemoryStore::new();
        let engine: Arc<dyn HttpEngine> = Arc::new(MockBridgeEngine::default());
        let extras = Extras {
            ai_transport: Some(Arc::new(MockWebTransport)),
            sign_out: Some(Arc::new(|| Box::pin(async {}))),
            ..Default::default()
        };
        cx.update(|cx| AppStore::for_test_with(store.storage(), engine, extras, cx));
        cx.run_until_parked();

        let cid = CollectionId::new("web-col");
        cx.update(|cx| {
            let app = AppStore::global(cx);
            let route = app.ai_route_for(Some(&cid), cx).expect("web AI enabled");
            assert!(route.is_server());
            assert_eq!(route.model(), "web-gpt");

            let ai = app.ai().clone();
            ai.update(cx, |state, cx| {
                state.set_web_status_for_test(ServerAiStatus::default(), cx);
            });
            assert!(AppStore::global(cx).ai_route_for(Some(&cid), cx).is_none());
        });
    }

    #[gpui_kit::test]
    async fn run_ai_chat_streams_sse_falls_back_to_json_and_parses_errors(_cx: &mut TestAppContext) {
        let sse_engine = Arc::new(MockBridgeEngine::with_sse(vec![
            "data: {\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{\"content\":\"Hello \"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"world\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
        ]));
        let (tx, mut rx) = unbounded();
        let (_stop_tx, stop) = stop_signal();
        let res = run_ai_chat(
            AiRoute::Local {
                endpoint: "https://api.openai.com/v1".into(),
                model: "gpt-4o".into(),
                api_key: "sk-1".into(),
            },
            sse_engine,
            AiChatRequest {
                messages: vec![ChatMessage {
                    role: "user".into(),
                    content: "hi".into(),
                }],
            },
            tx,
            stop,
        )
        .await
        .expect("sse");
        assert_eq!(res.summary.content, "Hello world");
        assert!(rx.next().await.is_some());

        // Non-stream JSON fallback
        let json_engine = Arc::new(MockBridgeEngine::with_reply(
            200,
            r#"{"model":"local-m","choices":[{"message":{"content":"Direct"}}]}"#,
        ));
        let (tx, _rx) = unbounded();
        let (_stop_tx, stop) = stop_signal();
        let direct = run_ai_chat(
            AiRoute::Local {
                endpoint: "http://127.0.0.1:11434/v1".into(),
                model: "local-m".into(),
                api_key: String::new(),
            },
            json_engine,
            AiChatRequest {
                messages: vec![ChatMessage {
                    role: "user".into(),
                    content: "hi".into(),
                }],
            },
            tx,
            stop,
        )
        .await
        .expect("json fallback");
        assert_eq!(direct.summary.content, "Direct");

        // Error body parsing
        let err_engine = Arc::new(MockBridgeEngine::with_reply(
            429,
            r#"{"error":{"message":"rate limit exceeded"}}"#,
        ));
        let (tx, _rx) = unbounded();
        let (_stop_tx, stop) = stop_signal();
        let err = run_ai_chat(
            AiRoute::Local {
                endpoint: "https://api.openai.com/v1".into(),
                model: "gpt-4o".into(),
                api_key: String::new(),
            },
            err_engine,
            AiChatRequest {
                messages: vec![ChatMessage {
                    role: "user".into(),
                    content: "hi".into(),
                }],
            },
            tx,
            stop,
        )
        .await
        .expect_err("error");
        assert!(err.contains("rate limit exceeded"), "{err}");
    }
}
