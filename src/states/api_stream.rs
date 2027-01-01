//! Live HTTP/SSE, WebSocket, GraphQL WebSocket, and streaming gRPC session
//! driving for [`ApiState`].

use super::api::{ApiEvent, ApiState};
use cyberapi_core::CollectionId;
use cyberapi_core::grpc::{self, GrpcBody, ReplyReader};
use cyberapi_core::model::{ContentType, HttpMethod};
use cyberapi_core::response::StreamEnd;
use cyberapi_core::send::PrepareError;
use cyberapi_core::sse;
use cyberapi_core::template::{Answers, TemplateError};
use cyberapi_core::ws::{self, Frame};
use cyberapi_http::{CallIn, CallOut, Progress, SocketIn, SocketOut, Watch, stop_signal};
use cyberapi_service::graphql_ws::{self, Heard};
use cyberapi_service::grpc_stream;
use cyberapi_service::socket::{self, Connected, LiveSocket};
use cyberapi_service::{SendFailure, SendMeta, SendOptions};
use futures::StreamExt as _;
use futures::channel::{mpsc, oneshot};
use gpui_kit::{App, AppContext as _, Context, Global, Task};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use web_time::Instant;

/// D1: what was typed for each `prompt`, by project, while the app runs.
#[derive(Default)]
struct Typed(HashMap<CollectionId, HashMap<String, String>>);

impl Global for Typed {}

/// Keeps what was typed for `collection`'s `prompt`s, for the next time
/// one asks (D1).
pub fn remember_typed(collection: &CollectionId, prompts: &HashMap<String, String>, cx: &mut App) {
    if prompts.is_empty() {
        return;
    }
    cx.default_global::<Typed>()
        .0
        .entry(collection.clone())
        .or_default()
        .extend(prompts.clone());
}

/// What was typed for the `prompt`s of `collection`'s requests while the app
/// runs, by label.
pub fn typed_prompts(collection: &CollectionId, cx: &App) -> HashMap<String, String> {
    cx.try_global::<Typed>()
        .and_then(|typed| typed.0.get(collection))
        .cloned()
        .unwrap_or_default()
}

/// Why nothing was sent, as the view hears it.
pub(super) fn not_sent(failure: SendFailure) -> ApiEvent {
    match failure {
        SendFailure::Prepare {
            source: PrepareError::Environment { name, within },
        } => ApiEvent::NoEnvironment { name, within },
        SendFailure::Prepare {
            source: PrepareError::GraphQlVariables { message },
        } => ApiEvent::GraphQlVariables(message),
        SendFailure::Prepare {
            source: PrepareError::HostMapping { host, address },
        } => {
            ApiEvent::NotSent(rust_i18n::t!("editor.host_mapping_invalid", host = host, address = address).to_string())
        }
        SendFailure::Prepare {
            source: PrepareError::Template {
                source: TemplateError::EnvUnset { name },
            },
        } => ApiEvent::EnvUnset(name),
        SendFailure::Prepare {
            source:
                PrepareError::Template {
                    source: ref err @ (TemplateError::OpUnset { .. } | TemplateError::OpUnread { .. }),
                },
        } => ApiEvent::NotSent(crate::i18n::template_error(err)),
        other => ApiEvent::NotSent(other.to_string()),
    }
}

/// How long the live stream waits between redraws: pieces that come
/// faster are taken in together.
const LIVE_FRAME: Duration = Duration::from_millis(50);

/// A request on its way.
pub(super) struct Sending {
    pub started: Instant,
    pub _task: Task<()>,
    /// What an event stream tells as it comes, taken in.
    pub _follow: Task<()>,
    /// Ends an event stream: what came is the answer.
    pub stop: Option<oneshot::Sender<()>>,
    /// Reads a gRPC call's streamed reply, when it makes one.
    pub replies: Option<ReplyReader>,
}

/// How a live stream's pieces become events.
enum Reader {
    Events(sse::Parser),
    Replies(ReplyReader),
    /// A WebSocket's messages, each an event as it goes or comes (E1).
    Socket,
}

/// E1: an open WebSocket: what the reader sends goes out on it, and what
/// went each way is kept, for the history once it ends.
pub(super) struct OpenSocket {
    pub outgoing: mpsc::UnboundedSender<SocketOut>,
    pub messages: Vec<(bool, Frame, u64)>,
    /// When it opened: a message's time is after it.
    pub opened: Instant,
    /// What went each way reached the most kept: it is being closed, and
    /// nothing more is kept (PERF-6).
    pub cut: bool,
}

/// E2: an open gRPC call whose request streams. Messages go out on it one
/// at a time; what went each way is kept once it ends. Dropping `outgoing`
/// gives the call up, so it stays until the answer has been read.
pub(super) struct OpenCall {
    pub outgoing: mpsc::UnboundedSender<CallOut>,
    /// `(sent, text, milliseconds after it opened)`.
    pub messages: Vec<(bool, String, u64)>,
    pub opened: Instant,
    /// The request is done (a client stream's "finish"). A bidirectional
    /// call never is, until it ends.
    pub finished: bool,
    pub bidi: bool,
    /// What went each way reached the most kept: it is given up, and
    /// nothing more is kept (PERF-6).
    pub cut: bool,
    pub reader: Option<ReplyReader>,
    pub status: Option<u16>,
    pub headers: Vec<(String, String)>,
    pub trailers: Vec<(String, String)>,
    pub failed: Option<String>,
}

/// An event stream's answer, or a gRPC call's streamed reply, as it comes.
pub struct LiveStream {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub events: Vec<sse::Event>,
    reader: Reader,
    /// When the head came: an event's time is after it.
    head: Instant,
    /// The reader asked it to end; the answer is on its way.
    pub stopping: bool,
}

impl LiveStream {
    fn new(status: u16, headers: Vec<(String, String)>, replies: Option<ReplyReader>) -> Self {
        // An event stream says so; any other stream is the call's replies.
        let reader = match replies {
            Some(replies) if !sse::is_event_stream(&headers) => Reader::Replies(replies),
            _ => Reader::Events(sse::Parser::new()),
        };
        Self {
            status,
            headers,
            body: Vec::new(),
            events: Vec::new(),
            reader,
            head: Instant::now(),
            stopping: false,
        }
    }

    pub fn is_sse(&self) -> bool {
        matches!(self.reader, Reader::Events(_))
    }

    pub fn head(&self) -> Instant {
        self.head
    }

    fn take(&mut self, piece: &[u8]) {
        self.body.extend_from_slice(piece);
        let at = Some(self.head.elapsed().as_millis() as u64);
        let events = match &mut self.reader {
            Reader::Events(parser) => parser.feed(piece, at),
            Reader::Replies(replies) => replies.feed(piece, at),
            Reader::Socket => Vec::new(),
        };
        self.events.extend(events);
    }

    /// PERF-6: what came holds the most a stream keeps, as an event
    /// stream's body does at the most the engine reads.
    fn full(&self, limit: usize) -> bool {
        self.body.len() >= limit
    }

    /// E1: a WebSocket's, its messages added as they go and come.
    fn socket(status: u16, headers: Vec<(String, String)>) -> Self {
        Self {
            status,
            headers,
            body: Vec::new(),
            events: Vec::new(),
            reader: Reader::Socket,
            head: Instant::now(),
            stopping: false,
        }
    }

    /// E1: a message, `sent` or come, `at` milliseconds after it opened:
    /// a line of the body as it will be kept, and an event.
    fn message(&mut self, sent: bool, frame: &Frame, at: u64) {
        let (line, _) = ws::transcript(&[(sent, frame.clone(), at)]);
        self.body.extend(line);
        self.events.push(ws::event(sent, frame, at));
    }

    /// E3: a GraphQL subscription over a WebSocket, its results added as
    /// they come.
    fn graphql(status: u16, headers: Vec<(String, String)>) -> Self {
        Self {
            status,
            headers,
            body: Vec::new(),
            events: Vec::new(),
            reader: Reader::Socket,
            head: Instant::now(),
            stopping: false,
        }
    }

    /// E2: a gRPC call that streams from the client, before its headers.
    /// Status 0 is not an answer yet; the panel draws no status for it.
    fn call() -> Self {
        Self::socket(0, Vec::new())
    }

    /// E2: one turn, sent or received, as the history will keep it.
    fn grpc_turn(&mut self, sent: bool, text: &str, at: u64) {
        let (line, _) = grpc::transcript(&[(sent, text.to_string(), at)]);
        self.body.extend(line);
        self.events.push(grpc::turn_event(sent, text, Some(at)));
    }

    /// E3: one result. `at` is milliseconds after the connection opened.
    fn graphql_event(&mut self, heard: &Heard) {
        self.body
            .extend(cyberapi_core::graphql_ws::line(&heard.kind, &heard.data));
        self.events.push(sse::Event {
            event: heard.kind.clone(),
            data: heard.data.clone(),
            at: Some(heard.at),
            ..Default::default()
        });
    }
}

impl ApiState {
    /// The event stream being answered, while it comes.
    pub fn live(&self) -> Option<&LiveStream> {
        self.live.as_ref()
    }

    /// PERF-6: a test's limit on what a stream keeps.
    #[cfg(test)]
    pub fn limit_live(&mut self, limit: usize) {
        self.live_limit = limit;
    }

    pub(super) fn start_standard_send(&mut self, answers: Answers, cx: &mut Context<Self>) {
        if self.request.method == HttpMethod::WebSocket {
            return self.connect(answers, cx);
        }
        // E2: a method that streams from the client is connected to. A page
        // reaches the engine's refusal and keeps it, as a WebSocket does.
        if self.request.method == HttpMethod::Grpc && GrpcBody::read(&self.request.body).client_streams() {
            return self.connect_grpc(answers, cx);
        }
        // E3: a GraphQL API whose address is (or may be) a WebSocket
        // subscribes instead of sending. An address that renders as HTTP
        // still sends.
        if self.request.content_type == ContentType::GraphQl
            && cyberapi_core::graphql_ws::might_subscribe(&self.request.uri)
        {
            return self.subscribe_graphql(answers, cx);
        }
        let (told, mut telling) = mpsc::unbounded::<Progress>();
        let (stop, stopped) = stop_signal();
        let watch = Watch {
            progress: Arc::new(move |progress| {
                let _ = told.unbounded_send(progress);
            }),
            stop: stopped,
        };
        let replies = (self.request.method == HttpMethod::Grpc)
            .then(|| GrpcBody::read(&self.request.body).reply_reader())
            .flatten();
        let api_name = self
            .workspace
            .upgrade()
            .map(|ws| ws.read(cx).api_display_name(&self.api))
            .unwrap_or_default();
        let call = cyberapi_service::send_detailed(
            self.sender(cx),
            self.collection.clone(),
            self.api.clone(),
            self.request.clone(),
            SendOptions {
                answers,
                watch: Some(watch),
                values: &[],
                meta: SendMeta {
                    api_name,
                    iteration: 0,
                    iteration_count: 1,
                },
                raw_variables: None,
            },
        );
        let task = cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(call).await;
            let _ = this.update(cx, |this, cx| this.answered_outcome(result, cx));
        });
        // What comes in a frame's time is taken in together.
        let follow = cx.spawn(async move |this, cx| {
            while let Some(first) = telling.next().await {
                let mut told = vec![first];
                while let Ok(more) = telling.try_recv() {
                    told.push(more);
                }
                if this.update(cx, |this, cx| this.told(told, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(LIVE_FRAME).await;
            }
        });
        self.sending = Some(Sending {
            started: Instant::now(),
            _task: task,
            _follow: follow,
            stop: Some(stop),
            replies,
        });
        cx.notify();
    }

    /// E3: subscribes when the rendered address is a WebSocket, and sends
    /// otherwise. Results show as they come; stopping sends `complete`.
    fn subscribe_graphql(&mut self, answers: Answers, cx: &mut Context<Self>) {
        let (told, mut telling) = mpsc::unbounded::<Progress>();
        let (stop, stopped) = stop_signal();
        let watch = Watch {
            progress: Arc::new(move |progress| {
                let _ = told.unbounded_send(progress);
            }),
            stop: stopped,
        };
        let sender = self.sender(cx);
        let collection = self.collection.clone();
        let api = self.api.clone();
        let request = self.request.clone();
        let call = graphql_ws::subscribe(
            sender.clone(),
            collection.clone(),
            api.clone(),
            request.clone(),
            answers.clone(),
        );
        let task = cx.spawn(async move |this, cx| match cx.background_spawn(call).await {
            Ok(graphql_ws::Started::Http) => {
                let result = cx
                    .background_spawn(cyberapi_service::send_watched(
                        sender,
                        collection,
                        api,
                        request,
                        answers,
                        Some(watch),
                    ))
                    .await;
                let _ = this.update(cx, |this, cx| this.answered(result, cx));
            }
            Ok(graphql_ws::Started::Kept(response)) => {
                let _ = this.update(cx, |this, cx| this.answered(Ok(*response), cx));
            }
            Err(failure) => {
                let _ = this.update(cx, |this, cx| this.answered(Err(failure), cx));
            }
            Ok(graphql_ws::Started::Open(subscription)) => {
                drop(watch);
                let status = subscription.status;
                let headers = subscription.headers.clone();
                let (events_tx, mut heard) = mpsc::unbounded();
                let (stop_tx, stop_rx) = oneshot::channel();
                // `cx` here is the task's, whose spawn takes the app alone.
                let listening = this.clone();
                let follow = cx.spawn(async move |cx| {
                    // What comes in a frame's time is taken in together.
                    while let Some(first) = heard.next().await {
                        let mut events = vec![first];
                        while let Ok(more) = heard.try_recv() {
                            events.push(more);
                        }
                        if listening
                            .update(cx, |this, cx| {
                                if let Some(live) = this.live.as_mut() {
                                    for event in &events {
                                        live.graphql_event(event);
                                    }
                                }
                                cx.notify();
                            })
                            .is_err()
                        {
                            return;
                        }
                        cx.background_executor().timer(LIVE_FRAME).await;
                    }
                });
                if this
                    .update(cx, |this, cx| {
                        this.live = Some(LiveStream::graphql(status, headers));
                        if let Some(sending) = this.sending.as_mut() {
                            sending._follow = follow;
                            sending.stop = Some(stop_tx);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
                let response = cx
                    .background_spawn(graphql_ws::drive(sender, *subscription, events_tx, stop_rx))
                    .await;
                let _ = this.update(cx, |this, cx| this.answered(Ok(response), cx));
            }
        });
        let follow = cx.spawn(async move |this, cx| {
            while let Some(first) = telling.next().await {
                let mut batch = vec![first];
                while let Ok(more) = telling.try_recv() {
                    batch.push(more);
                }
                if this.update(cx, |this, cx| this.told(batch, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(LIVE_FRAME).await;
            }
        });
        self.sending = Some(Sending {
            started: Instant::now(),
            _task: task,
            _follow: follow,
            stop: Some(stop),
            replies: None,
        });
        cx.notify();
    }

    /// E1: opens the WebSocket. Once open, what comes is heard till it
    /// ends; then what went each way is kept, and shown as its answer.
    fn connect(&mut self, answers: Answers, cx: &mut Context<Self>) {
        let sender = self.sender(cx);
        let call = socket::connect(
            sender.clone(),
            self.collection.clone(),
            self.api.clone(),
            self.request.clone(),
            answers,
        );
        let task = cx.spawn(async move |this, cx| {
            let opened = match cx.background_spawn(call).await {
                Ok(Connected::Open(opened)) => *opened,
                Ok(Connected::Kept(response)) => {
                    let _ = this.update(cx, |this, cx| this.answered(Ok(*response), cx));
                    return;
                }
                Err(failure) => {
                    let _ = this.update(cx, |this, cx| this.answered(Err(failure), cx));
                    return;
                }
            };
            let LiveSocket {
                status,
                headers,
                outgoing,
                mut incoming,
                head,
            } = opened;
            if this
                .update(cx, |this, cx| {
                    this.live = Some(LiveStream::socket(status, headers));
                    this.socket = Some(OpenSocket {
                        outgoing,
                        messages: Vec::new(),
                        opened: Instant::now(),
                        cut: false,
                    });
                    cx.notify();
                })
                .is_err()
            {
                return;
            }
            let mut last = SocketIn::Closed {
                code: None,
                reason: String::new(),
            };
            // What comes in a frame's time is taken in together (PERF-6).
            while let Some(first) = incoming.next().await {
                let mut came = vec![first];
                while let Ok(more) = incoming.try_recv() {
                    came.push(more);
                }
                let Ok(ended) = this.update(cx, |this, cx| this.heard_socket(came, cx)) else {
                    return;
                };
                if let Some(ended) = ended {
                    last = ended;
                    break;
                }
                cx.background_executor().timer(LIVE_FRAME).await;
            }
            let Ok((messages, stopping, cut)) = this.update(cx, |this, _| {
                let (messages, cut) = this
                    .socket
                    .take()
                    .map(|socket| (socket.messages, socket.cut))
                    .unwrap_or_default();
                (messages, this.live.as_ref().is_some_and(|live| live.stopping), cut)
            }) else {
                return;
            };
            let ended = match cut {
                true => StreamEnd::Cut,
                false => socket::ending(&last, stopping),
            };
            let kept = cx.background_spawn(socket::keep(sender, head, messages, ended)).await;
            let _ = this.update(cx, |this, cx| this.answered(Ok(kept), cx));
        });
        self.sending = Some(Sending {
            started: Instant::now(),
            _task: task,
            _follow: Task::ready(()),
            stop: None,
            replies: None,
        });
        cx.notify();
    }

    /// E1: what came on the open WebSocket, kept and shown; what ended it,
    /// when something did.
    fn heard_socket(&mut self, came: Vec<(SocketIn, u64)>, cx: &mut Context<Self>) -> Option<SocketIn> {
        cx.notify();
        for (came, at) in came {
            let SocketIn::Message(frame) = came else {
                return Some(came);
            };
            self.keep_message(false, frame, at);
        }
        None
    }

    /// E1: a message that went or came on the open WebSocket, kept — till
    /// what is kept is full: then the socket is closed, and nothing more
    /// kept (PERF-6).
    fn keep_message(&mut self, sent: bool, frame: Frame, at: u64) {
        let (Some(socket), Some(live)) = (self.socket.as_mut(), self.live.as_mut()) else {
            return;
        };
        if socket.cut {
            return;
        }
        live.message(sent, &frame, at);
        socket.messages.push((sent, frame, at));
        if live.full(self.live_limit) {
            socket.cut = true;
            live.stopping = true;
            let _ = socket.outgoing.unbounded_send(SocketOut::Close);
        }
    }

    /// E1: whether the WebSocket is open, so a message can go.
    pub fn socket_open(&self) -> bool {
        self.socket.is_some()
    }

    /// E1: sends the body as it is now, its templates rendered, on the
    /// open WebSocket. `answers` are the reader's to its `prompt`s.
    pub fn send_message(&mut self, answers: Answers, cx: &mut Context<Self>) {
        if self.socket.is_none() {
            return;
        }
        self.save_now(cx);
        self.pre_script_failure = None;
        self.hidden_logs_for = None;
        remember_typed(&self.collection, &answers.prompts, cx);
        self.note_tab_send(cx);
        let call = socket::prepared_message(self.sender(cx), self.collection.clone(), self.request.clone(), answers);
        cx.spawn(async move |this, cx| {
            let rendered = cx.background_spawn(call).await;
            let _ = this.update(cx, |this, cx| match rendered {
                Ok(msg) => this.say(msg.wire, msg.shown, cx),
                Err(failure) => cx.emit(not_sent(failure)),
            });
        })
        .detach();
    }

    fn say(&mut self, wire: String, shown: String, cx: &mut Context<Self>) {
        let Some(socket) = self.socket.as_mut() else { return };
        if socket.cut {
            return;
        }
        let at = socket.opened.elapsed().as_millis() as u64;
        if socket
            .outgoing
            .unbounded_send(SocketOut::Send(Frame::Text(wire)))
            .is_ok()
        {
            self.keep_message(true, Frame::Text(shown), at);
        }
        cx.notify();
    }

    /// E2: opens a gRPC call that streams from the client. The editor's
    /// message is not sent with it; each one goes out after, framed.
    /// Headers may arrive only once the request is finished, so the panel
    /// shows the turns from the moment it opens.
    fn connect_grpc(&mut self, answers: Answers, cx: &mut Context<Self>) {
        let sender = self.sender(cx);
        let call = grpc_stream::connect(
            sender.clone(),
            self.collection.clone(),
            self.api.clone(),
            self.request.clone(),
            answers,
        );
        let task = cx.spawn(async move |this, cx| {
            let opened = match cx.background_spawn(call).await {
                Ok(grpc_stream::Connected::Open(opened)) => *opened,
                Ok(grpc_stream::Connected::Kept(response)) => {
                    let _ = this.update(cx, |this, cx| this.answered(Ok(*response), cx));
                    return;
                }
                Err(failure) => {
                    let _ = this.update(cx, |this, cx| this.answered(Err(failure), cx));
                    return;
                }
            };
            let grpc_stream::OpenedCall {
                outgoing,
                mut incoming,
                reader,
                bidi,
                head,
            } = opened;
            if this
                .update(cx, |this, cx| {
                    this.live = Some(LiveStream::call());
                    this.call = Some(OpenCall {
                        outgoing,
                        messages: Vec::new(),
                        opened: Instant::now(),
                        finished: false,
                        bidi,
                        cut: false,
                        reader,
                        status: None,
                        headers: Vec::new(),
                        trailers: Vec::new(),
                        failed: None,
                    });
                    cx.notify();
                })
                .is_err()
            {
                return;
            }
            // What comes in a frame's time is taken in together (PERF-6).
            while let Some(first) = incoming.next().await {
                let mut came = vec![first];
                while let Ok(more) = incoming.try_recv() {
                    came.push(more);
                }
                let ended = this
                    .update(cx, |this, cx| came.into_iter().any(|came| this.heard(came, cx)))
                    .unwrap_or(true);
                if ended {
                    break;
                }
                cx.background_executor().timer(LIVE_FRAME).await;
            }
            // `outgoing` is dropped only now: dropping it earlier would
            // reset a call whose request was finished and whose reply is
            // still on its way.
            let Ok((call, stopping)) = this.update(cx, |this, _| {
                let stopping = this.live.as_ref().is_some_and(|live| live.stopping);
                (this.call.take(), stopping)
            }) else {
                return;
            };
            let Some(call) = call else { return };
            let OpenCall {
                messages,
                status,
                headers,
                trailers,
                failed,
                cut,
                ..
            } = call;
            let ended = if cut {
                StreamEnd::Cut
            } else if stopping {
                StreamEnd::Stopped
            } else if let Some(message) = failed {
                StreamEnd::Failed { message }
            } else {
                StreamEnd::Closed
            };
            let kept = cx
                .background_spawn(grpc_stream::keep(
                    sender, head, status, headers, trailers, messages, ended,
                ))
                .await;
            let _ = this.update(cx, |this, cx| this.answered(Ok(kept), cx));
        });
        self.sending = Some(Sending {
            started: Instant::now(),
            _task: task,
            _follow: Task::ready(()),
            stop: None,
            replies: None,
        });
        cx.notify();
    }

    /// One thing the call said. `true` when the call has ended.
    fn heard(&mut self, came: CallIn, cx: &mut Context<Self>) -> bool {
        let at = self
            .call
            .as_ref()
            .map(|call| call.opened.elapsed().as_millis() as u64)
            .unwrap_or(0);
        match came {
            CallIn::Head { status, headers } => {
                if let Some(call) = self.call.as_mut() {
                    call.status = Some(status);
                    call.headers = headers.clone();
                }
                if let Some(live) = self.live.as_mut() {
                    live.status = status;
                    live.headers = headers;
                }
                cx.notify();
                false
            }
            CallIn::Data(bytes) => {
                let texts = {
                    let Some(call) = self.call.as_mut() else { return true };
                    match call.reader.as_mut() {
                        Some(reader) => reader
                            .feed(&bytes, Some(at))
                            .into_iter()
                            .map(|event| event.data)
                            .collect(),
                        None => vec![format!("binary, {} bytes", bytes.len())],
                    }
                };
                for text in texts {
                    self.turn(false, text, at, cx);
                }
                false
            }
            CallIn::Trailers(fields) => {
                if let Some(call) = self.call.as_mut() {
                    call.trailers.extend(fields);
                }
                false
            }
            CallIn::Ended => true,
            CallIn::Failed(message) => {
                if let Some(call) = self.call.as_mut() {
                    call.failed = Some(message);
                }
                true
            }
        }
    }

    /// A turn of the open call, shown now and kept when it ends — till
    /// what is kept is full: then the call is given up, and nothing more
    /// kept (PERF-6).
    fn turn(&mut self, sent: bool, text: String, at: u64, cx: &mut Context<Self>) {
        cx.notify();
        let (Some(call), Some(live)) = (self.call.as_mut(), self.live.as_mut()) else {
            return;
        };
        if call.cut {
            return;
        }
        live.grpc_turn(sent, &text, at);
        call.messages.push((sent, text, at));
        if live.full(self.live_limit) {
            call.cut = true;
            live.stopping = true;
            let _ = call.outgoing.unbounded_send(CallOut::Cancel);
        }
    }

    /// E2: whether the call is open, so a message can go.
    pub fn call_open(&self) -> bool {
        self.call.is_some()
    }

    /// E2: the request of a client stream has been finished. Nothing more
    /// is sent; the reply may still be coming.
    pub fn call_finished(&self) -> bool {
        self.call.as_ref().is_some_and(|call| call.finished)
    }

    /// E2: sends the message as it is now, its templates rendered, framed,
    /// on the open call.
    pub fn send_grpc_message(&mut self, answers: Answers, cx: &mut Context<Self>) {
        if self.call.as_ref().is_none_or(|call| call.finished) {
            return;
        }
        self.save_now(cx);
        self.pre_script_failure = None;
        self.hidden_logs_for = None;
        remember_typed(&self.collection, &answers.prompts, cx);
        self.note_tab_send(cx);
        let call =
            grpc_stream::prepared_message(self.sender(cx), self.collection.clone(), self.request.clone(), answers);
        cx.spawn(async move |this, cx| {
            let rendered = cx.background_spawn(call).await;
            let _ = this.update(cx, |this, cx| match rendered {
                Ok(msg) => this.say_grpc(msg.shown, msg.framed, cx),
                Err(failure) => cx.emit(not_sent(failure)),
            });
        })
        .detach();
    }

    fn say_grpc(&mut self, shown: String, framed: Vec<u8>, cx: &mut Context<Self>) {
        let Some(call) = self.call.as_mut() else { return };
        if call.finished || call.cut {
            return;
        }
        let at = call.opened.elapsed().as_millis() as u64;
        if call.outgoing.unbounded_send(CallOut::Data(framed)).is_ok() {
            let text = if shown.trim().is_empty() { "{}".into() } else { shown };
            self.turn(true, text, at, cx);
        }
        cx.notify();
    }

    /// E2: the request of a client stream is done. The one reply comes after.
    pub fn finish_grpc(&mut self, cx: &mut Context<Self>) {
        let Some(call) = self.call.as_mut() else { return };
        if call.bidi || call.finished {
            return;
        }
        let _ = call.outgoing.unbounded_send(CallOut::Finish);
        call.finished = true;
        cx.notify();
    }

    fn told(&mut self, told: Vec<Progress>, cx: &mut Context<Self>) {
        // Told after the answer came: it is shown already.
        if self.sending.is_none() {
            return;
        }
        for progress in told {
            match progress {
                Progress::Head { status, headers } => {
                    let replies = self.sending.as_mut().and_then(|sending| sending.replies.take());
                    self.live = Some(LiveStream::new(status, headers, replies));
                }
                Progress::Body(piece) => {
                    if let Some(live) = self.live.as_mut() {
                        live.take(&piece);
                    }
                }
            }
        }
        cx.notify();
    }
}
