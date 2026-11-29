//! G2: a project's mock server on this machine's loopback address: each
//! request is answered by `cyberapi_core::mock::Routes`, which the app
//! replaces as the project changes, and told to the app for its log. It
//! stops when dropped.

use crate::native::AbortOnDrop;
use bytes::Bytes;
use cyberapi_core::mock::{Heard, MAX_MOCK_DELAY_MS, MockRequest, Routes};
use futures::channel::mpsc::UnboundedSender;
use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use std::convert::Infallible;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use tokio::net::TcpListener;
use tokio::runtime::Handle;

/// A running mock server.
pub struct MockServer {
    address: SocketAddr,
    routes: Arc<RwLock<Routes>>,
    delay_ms: Arc<AtomicU64>,
    _accepting: AbortOnDrop,
}

impl MockServer {
    /// Listens on `127.0.0.1:port` (any free port for `0`), on `runtime`,
    /// telling each request answered to `heard`. `Err` says why not: the
    /// port taken, say.
    pub async fn start(
        runtime: Handle,
        port: u16,
        routes: Routes,
        heard: UnboundedSender<Heard>,
    ) -> Result<Self, String> {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let listener = runtime
            .spawn(async move { TcpListener::bind(address).await })
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| format!("{address}: {error}"))?;
        let address = listener.local_addr().map_err(|error| error.to_string())?;
        let routes = Arc::new(RwLock::new(routes));
        let delay_ms = Arc::new(AtomicU64::new(0));
        let counter = Arc::new(AtomicU64::new(1));
        let shared = routes.clone();
        let delay_shared = delay_ms.clone();
        let accepting = runtime.spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (routes, delay_ms, counter, heard) =
                    (shared.clone(), delay_shared.clone(), counter.clone(), heard.clone());
                tokio::spawn(async move {
                    let service = service_fn(move |request| {
                        let (routes, delay_ms, counter, heard) =
                            (routes.clone(), delay_ms.clone(), counter.clone(), heard.clone());
                        async move { Ok::<_, Infallible>(answer(&routes, &delay_ms, &counter, request, &heard).await) }
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        });
        Ok(Self {
            address,
            routes,
            delay_ms,
            _accepting: AbortOnDrop(accepting.abort_handle()),
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// What answers from now on.
    pub fn set_routes(&self, routes: Routes) {
        if let Ok(mut current) = self.routes.write() {
            *current = routes;
        }
    }

    /// Simulated default latency in milliseconds (clamped to `MAX_MOCK_DELAY_MS`).
    pub fn set_delay_ms(&self, delay_ms: u64) {
        self.delay_ms.store(delay_ms.min(MAX_MOCK_DELAY_MS), Ordering::Relaxed);
    }
}

async fn answer(
    routes: &RwLock<Routes>,
    delay_ms: &AtomicU64,
    counter: &AtomicU64,
    request: hyper::Request<Incoming>,
    heard: &UnboundedSender<Heard>,
) -> hyper::Response<Full<Bytes>> {
    let method = request.method().as_str().to_string();
    let path = request
        .uri()
        .path_and_query()
        .map(|path| path.as_str().to_string())
        .unwrap_or_else(|| "/".into());
    let query = request.uri().query().map(str::to_string);
    let req_headers: Vec<(String, String)> = request
        .headers()
        .iter()
        .filter_map(|(k, v)| v.to_str().ok().map(|s| (k.as_str().to_string(), s.to_string())))
        .collect();
    let body = Limited::new(request.into_body(), 64 * 1024)
        .collect()
        .await
        .map(|collected| collected.to_bytes().to_vec())
        .unwrap_or_default();
    let default_delay_ms = delay_ms.load(Ordering::Relaxed);
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1)
        ^ counter
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let answered = routes
        .read()
        .map(|routes| {
            routes.respond(&MockRequest {
                method: &method,
                path: &path,
                query: query.as_deref(),
                headers: &req_headers,
                body: &body,
                seed,
                default_delay_ms,
            })
        })
        .unwrap_or_else(|_| cyberapi_core::mock::Answer {
            status: 500,
            headers: Vec::new(),
            body: Vec::new(),
            api: None,
            delay_ms: 0,
            source: None,
        });
    if answered.delay_ms > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(answered.delay_ms)).await;
    }
    let _ = heard.unbounded_send(Heard {
        at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.as_millis() as i64)
            .unwrap_or_default(),
        method,
        path,
        status: answered.status,
        api: answered.api.clone(),
        delay_ms: answered.delay_ms,
        source: answered.source.map(str::to_string),
    });
    let mut response = hyper::Response::builder().status(answered.status);
    for (name, value) in &answered.headers {
        response = response.header(name.as_str(), value.as_str());
    }
    response
        .body(Full::new(Bytes::from(answered.body)))
        .unwrap_or_else(|_| hyper::Response::new(Full::new(Bytes::new())))
}
