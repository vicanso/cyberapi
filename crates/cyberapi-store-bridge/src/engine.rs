//! HTTP request forwarding and deployment endpoint clients over a [`Transport`].

use crate::{
    AI_STATUS_PATH, AI_STREAM_PATH, GIT_MIRROR_IMPORT_PATH, GIT_MIRROR_STATUS_PATH, PRESENCE_PATH, SELF_CHECK_PATH,
    SEND_PATH, SEND_STREAM_PATH, SOURCE_SYNC_STATUS_PATH, SendReply, SourceSyncStatus, SourceSyncStatusRequest,
    StreamReply, Transport,
};
use cyberapi_core::CollectionId;
use cyberapi_core::ai_actions::{AiChatRequest, ServerAiStatus};
use cyberapi_core::presence::{ApiViewer, PresenceHeartbeat, PresenceReply};
use cyberapi_core::response::{StreamEnd, StreamInfo};
use cyberapi_core::self_check::{
    GitMirrorImportRequest, GitMirrorSnapshot, GitMirrorStatus, GitMirrorStatusRequest, SelfCheckReport,
};
use cyberapi_http::{Exchange, HttpEngine, PreparedRequest, Progress, SendError, SendFuture, Watch};
use futures::StreamExt as _;
use std::sync::Arc;

/// Sending through the bridge — the browser's engine. Dropping the future
/// stops waiting; the bridge finishes the request on its own (it is bounded by
/// its timeouts).
#[derive(Clone)]
pub struct BridgeHttpEngine {
    transport: Arc<dyn Transport>,
}

impl BridgeHttpEngine {
    pub fn new(transport: Arc<dyn Transport>) -> Self {
        Self { transport }
    }
}

/// Queries whether the bridge has an AI proxy enabled. Older bridges without
/// the route (`404`) are treated as disabled rather than failing.
pub async fn ai_status(transport: &dyn Transport) -> Result<ServerAiStatus, String> {
    let response = transport.post(AI_STATUS_PATH, Vec::new()).await?;
    match response.status {
        200 => serde_json::from_slice::<ServerAiStatus>(&response.body).map_err(|e| e.to_string()),
        404 => Ok(ServerAiStatus::default()),
        status => Err(format!(
            "the bridge answered {status}: {}",
            String::from_utf8_lossy(&response.body)
        )),
    }
}

/// G10: executes live deployment self-checks on the bridge (system administrator only).
pub async fn run_self_check(transport: &dyn Transport) -> Result<SelfCheckReport, String> {
    let response = transport.post(SELF_CHECK_PATH, b"{}".to_vec()).await?;
    match response.status {
        200 => serde_json::from_slice::<SelfCheckReport>(&response.body).map_err(|e| e.to_string()),
        401 => Err("not signed in".into()),
        403 => Err("only a system administrator may run deployment self-checks".into()),
        404 => Err("this bridge does not support deployment self-checks".into()),
        status => Err(format!(
            "the bridge answered {status}: {}",
            String::from_utf8_lossy(&response.body)
        )),
    }
}

/// G9b: queries whether Git mirroring is active on the bridge (optionally scoped to `collection`).
pub async fn git_mirror_status(
    transport: &dyn Transport,
    collection: Option<CollectionId>,
) -> Result<GitMirrorStatus, String> {
    let body = serde_json::to_vec(&GitMirrorStatusRequest { collection }).map_err(|e| e.to_string())?;
    let response = transport.post(GIT_MIRROR_STATUS_PATH, body).await?;
    match response.status {
        200 => serde_json::from_slice::<GitMirrorStatus>(&response.body).map_err(|e| e.to_string()),
        404 | 405 => Ok(GitMirrorStatus::default()),
        status => Err(format!(
            "the bridge answered {status}: {}",
            String::from_utf8_lossy(&response.body)
        )),
    }
}

/// G9b: fetches the latest committed YAML directory snapshot for `collection` from the mirror remote.
pub async fn fetch_git_mirror_project(
    transport: &dyn Transport,
    collection: CollectionId,
) -> Result<GitMirrorSnapshot, String> {
    let body = serde_json::to_vec(&GitMirrorImportRequest { collection }).map_err(|e| e.to_string())?;
    let response = transport.post(GIT_MIRROR_IMPORT_PATH, body).await?;
    match response.status {
        200 => serde_json::from_slice::<GitMirrorSnapshot>(&response.body).map_err(|e| e.to_string()),
        401 => Err("not signed in".into()),
        403 => Err("you do not have permission to edit this project".into()),
        status => {
            let text = String::from_utf8_lossy(&response.body).trim().to_string();
            if text.is_empty() {
                Err(format!("the bridge answered {status}"))
            } else {
                Err(text)
            }
        }
    }
}

/// Queries persisted server-side scheduled source sync statuses for `collection`.
/// Older bridges without this endpoint (`404`/`405`) return an empty list.
pub async fn fetch_source_sync_status(
    transport: &dyn Transport,
    collection: CollectionId,
) -> Result<Vec<SourceSyncStatus>, String> {
    let body = serde_json::to_vec(&SourceSyncStatusRequest { collection }).map_err(|e| e.to_string())?;
    let response = transport.post(SOURCE_SYNC_STATUS_PATH, body).await?;
    match response.status {
        200 => serde_json::from_slice::<Vec<SourceSyncStatus>>(&response.body).map_err(|e| e.to_string()),
        404 | 405 => Ok(Vec::new()),
        status => Err(format!(
            "the bridge answered {status}: {}",
            String::from_utf8_lossy(&response.body)
        )),
    }
}

/// Sends an ephemeral presence heartbeat for a shared server project and
/// returns active teammates (excluding caller).
/// Older bridges without `/v1/presence` (`404`/`405`) return an empty list.
pub async fn send_presence(transport: &dyn Transport, heartbeat: &PresenceHeartbeat) -> Result<Vec<ApiViewer>, String> {
    let body = serde_json::to_vec(heartbeat).map_err(|e| e.to_string())?;
    let response = transport.post(PRESENCE_PATH, body).await?;
    match response.status {
        200 => serde_json::from_slice::<PresenceReply>(&response.body)
            .map(|reply| reply.peers)
            .map_err(|e| e.to_string()),
        404 | 405 => Ok(Vec::new()),
        status => Err(format!(
            "the bridge answered {status}: {}",
            String::from_utf8_lossy(&response.body)
        )),
    }
}

/// H3: streams an OpenAI-compatible AI chat completion via the bridge's `/v1/ai/stream`.
pub fn stream_ai(transport: Arc<dyn Transport>, request: &AiChatRequest, watch: Watch) -> SendFuture {
    let body = match serde_json::to_vec(request) {
        Ok(body) => body,
        Err(error) => {
            return Box::pin(async move {
                Err(SendError::Bridge {
                    message: error.to_string(),
                })
            });
        }
    };
    stream_watched_ndjson(transport, AI_STREAM_PATH, body, watch)
}

fn stream_watched_ndjson(transport: Arc<dyn Transport>, path: &'static str, body: Vec<u8>, watch: Watch) -> SendFuture {
    Box::pin(async move {
        let bridge = |message: String| SendError::Bridge { message };
        let mut streamed = transport.post_stream(path, body).await.map_err(bridge)?;
        if streamed.status != 200 {
            let mut answer = Vec::new();
            while let Some(Ok(piece)) = streamed.pieces.next().await {
                answer.extend(piece);
            }
            return Err(bridge(match streamed.status {
                401 => "not signed in".into(),
                status => format!("answered {status}: {}", String::from_utf8_lossy(&answer)),
            }));
        }
        let mut told = Told::new();
        let mut line = Vec::new();
        let mut stop = watch.stop.clone();
        loop {
            let next = match futures::future::select(&mut stop, streamed.pieces.next()).await {
                futures::future::Either::Left(_) => return told.ended(StreamEnd::Stopped),
                futures::future::Either::Right((next, _)) => next,
            };
            let piece = match next {
                Some(Ok(piece)) => piece,
                Some(Err(message)) => return told.ended(StreamEnd::Failed { message }),
                None => {
                    let message = "the bridge ended the answer early".to_string();
                    return told.ended(StreamEnd::Failed { message });
                }
            };
            for byte in piece {
                if byte != b'\n' {
                    line.push(byte);
                    continue;
                }
                let reply: StreamReply =
                    serde_json::from_slice(&std::mem::take(&mut line)).map_err(|e| bridge(e.to_string()))?;
                match reply {
                    StreamReply::Progress(progress) => {
                        told.add(&progress);
                        (watch.progress)(progress);
                    }
                    StreamReply::Done(SendReply::Ok(mut exchange)) => {
                        if exchange.stream.is_some() {
                            exchange.body = told.body;
                        }
                        return Ok(*exchange);
                    }
                    StreamReply::Done(SendReply::Err(error)) => return Err(error),
                }
            }
        }
    })
}

impl HttpEngine for BridgeHttpEngine {
    fn send(&self, request: PreparedRequest) -> SendFuture {
        let transport = self.transport.clone();
        Box::pin(async move {
            let bridge = |message: String| SendError::Bridge { message };
            let body = serde_json::to_vec(&request).map_err(|e| bridge(e.to_string()))?;
            let response = transport.post(SEND_PATH, body).await.map_err(bridge)?;
            match response.status {
                200 => {}
                401 => return Err(bridge("not signed in".into())),
                status => {
                    return Err(bridge(format!(
                        "answered {status}: {}",
                        String::from_utf8_lossy(&response.body)
                    )));
                }
            }
            match serde_json::from_slice(&response.body).map_err(|e| bridge(e.to_string()))? {
                SendReply::Ok(exchange) => Ok(*exchange),
                SendReply::Err(error) => Err(error),
            }
        })
    }

    fn send_watched(&self, request: PreparedRequest, watch: Watch) -> SendFuture {
        let bridge = |message: String| SendError::Bridge { message };
        let body = match serde_json::to_vec(&request).map_err(|e| bridge(e.to_string())) {
            Ok(body) => body,
            Err(error) => return Box::pin(async move { Err(error) }),
        };
        stream_watched_ndjson(self.transport.clone(), SEND_STREAM_PATH, body, watch)
    }
}

/// What a watched send was told so far: what the page keeps of an event
/// stream it stops, or that breaks off, before the bridge's own account of
/// it.
struct Told {
    /// When the send began: how long a stream it ends took.
    started: web_time::Instant,
    status: u16,
    headers: Vec<(String, String)>,
    /// When the head came; `None` before it did.
    head: Option<web_time::Instant>,
    body: Vec<u8>,
    arrivals: Vec<(u64, u64)>,
}

impl Told {
    fn new() -> Self {
        Self {
            started: web_time::Instant::now(),
            status: 0,
            headers: Vec::new(),
            head: None,
            body: Vec::new(),
            arrivals: Vec::new(),
        }
    }

    fn add(&mut self, progress: &Progress) {
        match progress {
            Progress::Head { status, headers } => {
                self.status = *status;
                self.headers = headers.clone();
                self.head = Some(web_time::Instant::now());
            }
            Progress::Body(piece) => {
                self.body.extend_from_slice(piece);
                let at = self.head.map_or(0, |head| head.elapsed().as_millis() as u64);
                self.arrivals.push((self.body.len() as u64, at));
            }
        }
    }

    /// The exchange of a stream that ended here, before the bridge said
    /// so; a send that had not begun one has none.
    fn ended(self, ended: StreamEnd) -> Result<Exchange, SendError> {
        if self.head.is_none() {
            return Err(SendError::Bridge {
                message: match ended {
                    StreamEnd::Failed { message } => message,
                    _ => "stopped".into(),
                },
            });
        }
        Ok(Exchange {
            status: self.status,
            headers: self.headers,
            stats: cyberapi_core::response::HttpStats {
                total: self.started.elapsed(),
                ..Default::default()
            },
            body_size: self.body.len() as u64,
            body: self.body,
            stream: Some(StreamInfo {
                arrivals: self.arrivals,
                ended,
            }),
            ..Default::default()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Response, Streamed};
    use std::future::Future;
    use std::pin::Pin;

    /// A bridge answering a watched send with these lines, then — when
    /// `open` — nothing more, its stream left open.
    struct Streaming {
        lines: Vec<StreamReply>,
        open: bool,
    }

    impl Transport for Streaming {
        fn post(&self, _: &'static str, _: Vec<u8>) -> Pin<Box<dyn Future<Output = Result<Response, String>> + Send>> {
            Box::pin(async { Err("not posted".to_string()) })
        }

        fn post_stream(
            &self,
            path: &'static str,
            _: Vec<u8>,
        ) -> Pin<Box<dyn Future<Output = Result<Streamed, String>> + Send>> {
            assert_eq!(path, SEND_STREAM_PATH);
            // A line split across pieces too.
            let mut pieces: Vec<Result<Vec<u8>, String>> = Vec::new();
            for line in &self.lines {
                let line = line.line();
                let (a, b) = line.split_at(line.len() / 2);
                pieces.push(Ok(a.to_vec()));
                pieces.push(Ok(b.to_vec()));
            }
            let open = self.open;
            let pieces = futures::stream::iter(pieces).chain(futures::stream::once(async move {
                if open {
                    std::future::pending::<()>().await;
                }
                Err("closed".to_string())
            }));
            Box::pin(async move {
                Ok(Streamed {
                    status: 200,
                    pieces: Box::pin(pieces),
                })
            })
        }
    }

    fn watch() -> (
        Watch,
        Arc<std::sync::Mutex<Vec<Progress>>>,
        futures::channel::oneshot::Sender<()>,
    ) {
        let told = Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = told.clone();
        let (stop, stopped) = cyberapi_http::stop_signal();
        let watch = Watch {
            progress: Arc::new(move |progress| kept.lock().expect("told").push(progress)),
            stop: stopped,
        };
        (watch, told, stop)
    }

    /// The bridge's lines are told as they come; its exchange takes the
    /// body the pieces made. Stopped before the bridge's last line, the
    /// exchange is what came.
    #[test]
    fn a_watched_send_is_told_as_the_bridge_streams_it() {
        let head = Progress::Head {
            status: 200,
            headers: vec![("content-type".into(), "text/event-stream".into())],
        };
        let pieces = [
            Progress::Body(b"data: 0\n\n".to_vec()),
            Progress::Body(b"data: 1\n\n".to_vec()),
        ];
        let stream = StreamInfo {
            arrivals: vec![(9, 5), (18, 50)],
            ended: StreamEnd::Closed,
        };
        let done = Exchange {
            status: 200,
            stream: Some(stream.clone()),
            ..Default::default()
        };
        let mut lines = vec![StreamReply::Progress(head.clone())];
        lines.extend(pieces.iter().cloned().map(StreamReply::Progress));
        lines.push(StreamReply::Done(SendReply::Ok(Box::new(done))));
        let engine = BridgeHttpEngine::new(Arc::new(Streaming { lines, open: false }));
        let (watched, told, _stop) = watch();
        let exchange =
            futures::executor::block_on(engine.send_watched(PreparedRequest::default(), watched)).expect("an exchange");
        assert_eq!(exchange.body, b"data: 0\n\ndata: 1\n\n");
        assert_eq!(exchange.stream, Some(stream));
        assert_eq!(told.lock().expect("told").len(), 3);

        let lines = vec![StreamReply::Progress(head), StreamReply::Progress(pieces[0].clone())];
        let engine = BridgeHttpEngine::new(Arc::new(Streaming { lines, open: true }));
        let (watched, told, stop) = watch();
        let sending = engine.send_watched(PreparedRequest::default(), watched);
        let waiting = std::thread::spawn(move || futures::executor::block_on(sending));
        while told.lock().expect("told").len() < 2 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let _ = stop.send(());
        let stopped = waiting.join().expect("joined").expect("an exchange");
        assert_eq!((stopped.status, stopped.body.as_slice()), (200, &b"data: 0\n\n"[..]));
        assert_eq!(stopped.stream.map(|stream| stream.ended), Some(StreamEnd::Stopped));
        assert!(stopped.stats.total > std::time::Duration::ZERO, "how long it took");
    }
}
