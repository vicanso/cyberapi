//! Connection pooling for `NativeEngine::send_pooled` (load tests and batch runs).

use crate::native::{
    Desktop, Forward, Reading, Timed, Timeline, build, build_exchange, dial, format_version, pairs, seconds, timed_out,
};
use crate::spill::read_body_or_spill;
use crate::{Exchange, PreparedRequest, SendError, TargetPolicy};
use bytes::Bytes;
use cyberapi_core::certificates::ClientCertificate;
use cyberapi_core::prefs::HttpVersion;
use cyberapi_core::proxy::{ProxyDecision, ProxyKind, ProxyPrefs};
use cyberapi_core::response::HttpStats;
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::client::conn::{http1, http2};
use hyper_util::rt::{TokioExecutor, TokioIo};
use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::time::timeout;
use url::Url;

const MAX_IDLE_PER_KEY: usize = 32;
const IDLE_TTL: Duration = Duration::from_secs(30);
const MAX_POOL_KEYS: usize = 256;

#[derive(Default)]
pub(crate) struct ConnectionPool {
    buckets: Mutex<HashMap<PoolKey, Bucket>>,
    next_h2_id: AtomicU64,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct PoolKey {
    scheme: String,
    host: String,
    port: u16,
    http_version: HttpVersion,
    accept_invalid_certs: bool,
    proxy: ProxyKey,
    tls: Option<(Option<ClientCertificate>, Vec<String>)>,
    host_override: Option<std::net::IpAddr>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ProxyKey {
    Disabled,
    Direct,
    Use(u8, String, u16, Option<(String, String)>),
    System(ProxyPrefs),
}

#[derive(Clone)]
struct H2Entry {
    id: u64,
    sender: http2::SendRequest<Full<Bytes>>,
    base_stats: HttpStats,
}

struct H1Entry {
    sender: http1::SendRequest<Full<Bytes>>,
    timeline: Arc<Mutex<Timeline>>,
    forward: Option<Forward>,
    base_stats: HttpStats,
    last_used: Instant,
}

#[derive(Default)]
struct Bucket {
    h2: Option<H2Entry>,
    h1: VecDeque<H1Entry>,
    known_h1: bool,
    init_lock: Arc<tokio::sync::Mutex<()>>,
}

enum Acquired {
    H2(H2Entry, Option<Arc<tokio::sync::Mutex<()>>>),
    H1(H1Entry),
    Miss(Option<Arc<tokio::sync::Mutex<()>>>),
}

struct ExchangeCtx<'a> {
    pool: &'a ConnectionPool,
    key: &'a PoolKey,
    request: &'a PreparedRequest,
    url: &'a Url,
    reading: &'a Reading,
    started: Instant,
}

enum Retry {
    Stale,
    Err(SendError),
}

fn reused_stats(s: &HttpStats) -> HttpStats {
    HttpStats {
        remote_addr: s.remote_addr.clone(),
        is_https: s.is_https,
        cipher: s.cipher.clone(),
        proxy: s.proxy.clone(),
        ..Default::default()
    }
}

fn finish_retry(res: Result<Exchange, Retry>) -> Result<Exchange, SendError> {
    res.map_err(|r| match r {
        Retry::Err(err) => err,
        Retry::Stale => SendError::Http {
            message: "connection closed".into(),
        },
    })
}

impl ExchangeCtx<'_> {
    fn io_limit(&self) -> Duration {
        seconds(self.request.timeouts.write) + seconds(self.request.timeouts.read)
    }

    fn timed_out(&self) -> SendError {
        timed_out("response", self.request.timeouts.write + self.request.timeouts.read)
    }
}

impl Bucket {
    fn evict_stale(&mut self) {
        if self.h2.as_ref().is_some_and(|h2| h2.sender.is_closed()) {
            self.h2 = None;
        }
        self.h1
            .retain(|item| item.last_used.elapsed() <= IDLE_TTL && !item.sender.is_closed());
    }
}

impl ConnectionPool {
    fn with_bucket<R>(&self, key: &PoolKey, prune: bool, f: impl FnOnce(&mut Bucket) -> R) -> R {
        let mut guard = self.buckets.lock().unwrap_or_else(|e| e.into_inner());
        if prune && guard.len() > MAX_POOL_KEYS {
            guard.retain(|_, b| {
                b.evict_stale();
                b.h2.is_some() || !b.h1.is_empty()
            });
        }
        f(guard.entry(key.clone()).or_default())
    }

    fn acquire(&self, key: &PoolKey, https: bool) -> Acquired {
        self.with_bucket(key, false, |b| {
            let lock = (key.http_version == HttpVersion::Http2
                || (https && key.http_version == HttpVersion::Auto && !b.known_h1))
                .then(|| b.init_lock.clone());
            if let Some(h2) = &b.h2 {
                if !h2.sender.is_closed() {
                    return Acquired::H2(h2.clone(), lock);
                }
                b.h2 = None;
            }
            while let Some(entry) = b.h1.pop_back() {
                if entry.last_used.elapsed() <= IDLE_TTL && !entry.sender.is_closed() {
                    return Acquired::H1(entry);
                }
            }
            Acquired::Miss(lock)
        })
    }

    fn store_h2(&self, key: &PoolKey, sender: http2::SendRequest<Full<Bytes>>, base_stats: HttpStats) -> H2Entry {
        let id = self.next_h2_id.fetch_add(1, Ordering::Relaxed);
        let entry = H2Entry { id, sender, base_stats };
        self.with_bucket(key, true, |b| {
            b.known_h1 = false;
            b.h2 = Some(entry.clone());
        });
        entry
    }

    fn release_h1(&self, key: &PoolKey, mut entry: H1Entry) {
        if entry.sender.is_closed() {
            return;
        }
        entry.last_used = Instant::now();
        self.with_bucket(key, true, |b| {
            b.evict_stale();
            while b.h1.len() >= MAX_IDLE_PER_KEY {
                b.h1.pop_front();
            }
            b.h1.push_back(entry);
        });
    }
}

fn pool_key(request: &PreparedRequest, url: &Url, desktop: &Desktop) -> Result<PoolKey, SendError> {
    let scheme = url.scheme().to_ascii_lowercase();
    let https = match scheme.as_str() {
        "http" => false,
        "https" => true,
        other => {
            return Err(SendError::Invalid {
                message: format!("{other}: only http and https"),
            });
        }
    };
    let host = url
        .host_str()
        .ok_or_else(|| SendError::Invalid {
            message: format!("{}: no host", request.url),
        })?
        .to_ascii_lowercase();
    let port = url.port_or_known_default().unwrap_or(if https { 443 } else { 80 });
    let proxy = if !desktop.proxies {
        ProxyKey::Disabled
    } else {
        match cyberapi_core::proxy::decide(&request.proxy, url, |n| std::env::var(n).ok())
            .map_err(|message| SendError::Proxy { message })?
        {
            ProxyDecision::Direct => ProxyKey::Direct,
            ProxyDecision::Use(p) => {
                let k = match p.kind {
                    ProxyKind::Http => 0,
                    ProxyKind::Socks5 { remote_dns: false } => 1,
                    ProxyKind::Socks5 { remote_dns: true } => 2,
                };
                ProxyKey::Use(k, p.host, p.port, p.auth)
            }
            ProxyDecision::System => ProxyKey::System(request.proxy.clone()),
        }
    };
    let tls = (https && desktop.certificates).then(|| (request.tls.client.clone(), request.tls.authorities.clone()));
    let host_override = desktop.host_mappings.then_some(request.host_override).flatten();
    Ok(PoolKey {
        scheme,
        host,
        port,
        http_version: request.http_version,
        accept_invalid_certs: request.accept_invalid_certs,
        proxy,
        tls,
        host_override,
    })
}

pub(crate) async fn exchange_pooled(
    pool: Arc<ConnectionPool>,
    request: PreparedRequest,
    policy: TargetPolicy,
    desktop: Desktop,
    reading: Reading,
) -> Result<Exchange, SendError> {
    let started = Instant::now();
    let url = Url::parse(&request.url).map_err(|e| SendError::Invalid {
        message: format!("{}: {e}", request.url),
    })?;
    let key = pool_key(&request, &url, &desktop)?;
    let https = key.scheme == "https";
    let ctx = ExchangeCtx {
        pool: &pool,
        key: &key,
        request: &request,
        url: &url,
        reading: &reading,
        started,
    };
    let init_lock = match pool.acquire(&key, https) {
        Acquired::H2(entry, lock) => match send_h2(&ctx, entry, None, true).await {
            Err(Retry::Stale) => lock,
            other => return finish_retry(other),
        },
        Acquired::H1(entry) => match send_h1(&ctx, entry, None, true).await {
            Err(Retry::Stale) => None,
            other => return finish_retry(other),
        },
        Acquired::Miss(lock) => lock,
    };
    let mut guard = match init_lock.as_ref() {
        Some(lock) => Some(lock.lock().await),
        None => None,
    };
    if guard.is_some()
        && let Acquired::H2(entry, _) = pool.acquire(&key, https)
    {
        drop(guard.take());
        match send_h2(&ctx, entry, None, true).await {
            Err(Retry::Stale) => {}
            other => return finish_retry(other),
        }
    }
    dial_and_send(&ctx, guard, &policy, &desktop).await
}

async fn dial_and_send(
    ctx: &ExchangeCtx<'_>,
    mut guard: Option<tokio::sync::MutexGuard<'_, ()>>,
    policy: &TargetPolicy,
    desktop: &Desktop,
) -> Result<Exchange, SendError> {
    let dialed = dial(ctx.request, ctx.url, policy, desktop, false).await?;
    let (dial_stats, base_stats) = (dialed.stats.clone(), reused_stats(&dialed.stats));
    let http_err = |e: hyper::Error| SendError::Http { message: e.to_string() };
    let limit = ctx.io_limit();
    if dialed.h2 {
        let h2 = http2::handshake(TokioExecutor::new(), TokioIo::new(dialed.stream));
        let (sender, conn) = timeout(limit, h2)
            .await
            .map_err(|_| ctx.timed_out())?
            .map_err(http_err)?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        let entry = ctx.pool.store_h2(ctx.key, sender, base_stats);
        drop(guard.take());
        return finish_retry(send_h2(ctx, entry, Some(dial_stats), false).await);
    }
    ctx.pool.with_bucket(ctx.key, true, |b| b.known_h1 = true);
    drop(guard.take());
    let timeline = Arc::new(Mutex::new(Timeline::default()));
    let io = TokioIo::new(Timed {
        inner: dialed.stream,
        timeline: timeline.clone(),
    });
    let (sender, conn) = timeout(limit, http1::handshake(io))
        .await
        .map_err(|_| ctx.timed_out())?
        .map_err(http_err)?;
    tokio::spawn(async move {
        let _ = conn.await;
    });
    let entry = H1Entry {
        sender,
        timeline,
        forward: dialed.forward,
        base_stats,
        last_used: Instant::now(),
    };
    finish_retry(send_h1(ctx, entry, Some(dial_stats), false).await)
}

async fn await_head<F>(ctx: &ExchangeCtx<'_>, reused: bool, fut: F) -> Result<http::Response<Incoming>, Retry>
where
    F: Future<Output = hyper::Result<http::Response<Incoming>>>,
{
    match timeout(ctx.io_limit(), fut).await {
        Ok(Ok(resp)) => Ok(resp),
        Ok(Err(_)) if reused => Err(Retry::Stale),
        Ok(Err(err)) => Err(Retry::Err(SendError::Http {
            message: err.to_string(),
        })),
        Err(_) => Err(Retry::Err(ctx.timed_out())),
    }
}

async fn send_h2(
    ctx: &ExchangeCtx<'_>,
    mut entry: H2Entry,
    dial_stats: Option<HttpStats>,
    reused: bool,
) -> Result<Exchange, Retry> {
    let outgoing = build(ctx.request, ctx.url, true, None).map_err(Retry::Err)?;
    let begun = Instant::now();
    let response = match await_head(ctx, reused, async {
        entry.sender.ready().await?;
        entry.sender.send_request(outgoing).await
    })
    .await
    {
        Ok(resp) => resp,
        Err(err) => {
            ctx.pool.with_bucket(ctx.key, false, |b| {
                if b.h2.as_ref().is_some_and(|e| e.id == entry.id) {
                    b.h2 = None;
                }
            });
            return Err(err);
        }
    };
    let headers_at = Instant::now();
    let mut stats = dial_stats.unwrap_or_else(|| entry.base_stats.clone());
    stats.server_processing = headers_at.saturating_duration_since(begun);
    let (mut exchange, ended) = finish_body(ctx, response, stats, begun).await.map_err(Retry::Err)?;
    exchange.stats.content_transfer = ended.saturating_duration_since(headers_at);
    Ok(exchange)
}

async fn send_h1(
    ctx: &ExchangeCtx<'_>,
    mut entry: H1Entry,
    dial_stats: Option<HttpStats>,
    reused: bool,
) -> Result<Exchange, Retry> {
    let outgoing = match build(ctx.request, ctx.url, false, entry.forward.as_ref()) {
        Ok(req) => req,
        Err(err) => {
            ctx.pool.release_h1(ctx.key, entry);
            return Err(Retry::Err(err));
        }
    };
    if let Ok(mut line) = entry.timeline.lock() {
        *line = Timeline::default();
    }
    let begun = Instant::now();
    let response = await_head(ctx, reused, async {
        entry.sender.ready().await?;
        entry.sender.send_request(outgoing).await
    })
    .await?;
    if let Ok(mut line) = entry.timeline.lock() {
        line.headers = Some(Instant::now());
    }
    let http_version = response.version();
    let stats = dial_stats.unwrap_or_else(|| entry.base_stats.clone());
    let line = entry.timeline.lock().map(|line| line.clone()).unwrap_or_default();
    let (mut exchange, ended) = finish_body(ctx, response, stats, begun).await.map_err(Retry::Err)?;
    if let (Some(first_write), Some(last_write)) = (line.first_write, line.last_write) {
        exchange.stats.send = last_write.saturating_duration_since(first_write);
        if let Some(began) = line.first_read.or(line.headers) {
            exchange.stats.server_processing = began.saturating_duration_since(last_write);
            exchange.stats.content_transfer = ended.saturating_duration_since(began);
        }
    }
    if !(exchange.truncated
        || wants_close(&ctx.request.headers, true, http_version)
        || wants_close(&exchange.headers, false, http_version))
    {
        ctx.pool.release_h1(ctx.key, entry);
    }
    Ok(exchange)
}

async fn finish_body(
    ctx: &ExchangeCtx<'_>,
    response: http::Response<Incoming>,
    mut stats: HttpStats,
    begun: Instant,
) -> Result<(Exchange, Instant), SendError> {
    stats.version = format_version(response.version());
    let status = response.status().as_u16();
    let headers = pairs(response.headers());
    let left = ctx.io_limit().saturating_sub(begun.elapsed());
    let (raw, truncated, trailers) = timeout(
        left,
        read_body_or_spill(response.into_body(), ctx.reading.limit, ctx.reading.spill.clone()),
    )
    .await
    .map_err(|_| ctx.timed_out())??;
    let ended = Instant::now();
    stats.total = ended.saturating_duration_since(ctx.started);
    let exchange = build_exchange(
        (status, headers),
        (raw, truncated, trailers),
        stats,
        None,
        ctx.reading.limit,
        ctx.reading.spill.clone(),
    )
    .await?;
    Ok((exchange, ended))
}

fn wants_close(headers: &[(String, String)], is_request: bool, version: http::Version) -> bool {
    let has = |proxy_hdr: bool, target: &str| {
        headers.iter().any(|(name, value)| {
            (name.eq_ignore_ascii_case("connection") || (proxy_hdr && name.eq_ignore_ascii_case("proxy-connection")))
                && value.split(',').any(|tok| tok.trim().eq_ignore_ascii_case(target))
        })
    };
    has(!is_request, "close") || (!is_request && version == http::Version::HTTP_10 && !has(true, "keep-alive"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HttpEngine, NativeEngine};
    use cyberapi_core::model::HttpMethod;
    use cyberapi_core::prefs::Timeouts;
    use hyper::service::service_fn;
    use std::net::SocketAddr;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    async fn serve(h2: bool, close: bool, drop_second: bool) -> (SocketAddr, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let accepts = Arc::new(AtomicUsize::new(0));
        let bg = accepts.clone();
        tokio::spawn(async move {
            let mut first = true;
            while let Ok((mut stream, peer)) = listener.accept().await {
                bg.fetch_add(1, Ordering::SeqCst);
                let drop_next = std::mem::replace(&mut first, false) && drop_second;
                tokio::spawn(async move {
                    if drop_second {
                        let mut buf = [0u8; 512];
                        let _ = stream.read(&mut buf).await;
                        let _ = stream
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                            .await;
                        if drop_next {
                            let _ = stream.read(&mut buf).await;
                        }
                        return;
                    }
                    let body = peer.port().to_string();
                    let svc = service_fn(move |_| {
                        let b = if close {
                            hyper::Response::builder().header("connection", "close")
                        } else {
                            hyper::Response::builder()
                        };
                        std::future::ready(b.body(Full::new(Bytes::from(body.clone()))))
                    });
                    let io = TokioIo::new(stream);
                    if h2 {
                        let _ = hyper::server::conn::http2::Builder::new(TokioExecutor::new())
                            .serve_connection(io, svc)
                            .await;
                    } else {
                        let _ = hyper::server::conn::http1::Builder::new()
                            .serve_connection(io, svc)
                            .await;
                    }
                });
            }
        });
        (addr, accepts)
    }

    fn req(addr: SocketAddr, http_version: HttpVersion) -> PreparedRequest {
        PreparedRequest {
            method: HttpMethod::Get,
            url: format!("http://{addr}/ping"),
            timeouts: Timeouts::default().effective(),
            http_version,
            ..Default::default()
        }
    }

    async fn hit(e: &NativeEngine, addr: SocketAddr, ver: HttpVersion) -> Vec<u8> {
        e.send_pooled(req(addr, ver)).await.expect("pooled").body
    }

    #[tokio::test]
    async fn send_pooled_http1_reuse_close_and_retry() {
        let (addr, accepts) = serve(false, false, false).await;
        let engine = NativeEngine::new(tokio::runtime::Handle::current(), TargetPolicy::Anywhere);
        let unpooled = futures::future::join_all((0..3).map(|_| engine.send(req(addr, HttpVersion::Http1)))).await;
        let ports: std::collections::HashSet<_> = unpooled.into_iter().map(|r| r.expect("send").body).collect();
        assert_eq!((accepts.load(Ordering::SeqCst), ports.len()), (3, 3));
        let mut seq = Vec::new();
        for _ in 0..5 {
            seq.push(hit(&engine, addr, HttpVersion::Http1).await);
        }
        assert_eq!(accepts.load(Ordering::SeqCst), 4);
        assert!(seq.iter().all(|p| p == &seq[0]));

        let mut close_req = req(addr, HttpVersion::Http1);
        close_req.headers.push(("Connection".into(), "close".into()));
        let first = engine.send_pooled(close_req).await.expect("close").body;
        assert_ne!(first, hit(&engine, addr, HttpVersion::Http1).await);
        assert_eq!(accepts.load(Ordering::SeqCst), 5);

        let (c_addr, c_acc) = serve(false, true, false).await;
        let a = hit(&engine, c_addr, HttpVersion::Http1).await;
        assert_ne!(a, hit(&engine, c_addr, HttpVersion::Http1).await);
        assert_eq!(c_acc.load(Ordering::SeqCst), 2);

        let (s_addr, s_acc) = serve(false, false, true).await;
        assert_eq!(hit(&engine, s_addr, HttpVersion::Http1).await, b"ok");
        assert_eq!(hit(&engine, s_addr, HttpVersion::Http1).await, b"ok");
        assert_eq!(s_acc.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn send_pooled_http2_multiplex_and_target_policy() {
        let (addr, accepts) = serve(true, false, false).await;
        let engine = NativeEngine::new(tokio::runtime::Handle::current(), TargetPolicy::Anywhere);
        let futs = (0..4).map(|_| engine.send_pooled(req(addr, HttpVersion::Http2)));
        let res: Vec<_> = futures::future::join_all(futs)
            .await
            .into_iter()
            .map(|r| r.expect("h2"))
            .collect();
        assert_eq!(accepts.load(Ordering::SeqCst), 1);
        assert!(res.iter().all(|e| e.stats.version == "HTTP/2" && e.body == res[0].body));
        let denied = NativeEngine::new(
            tokio::runtime::Handle::current(),
            TargetPolicy::PublicOnly { allowed: vec![] },
        );
        let err = denied.send_pooled(req(addr, HttpVersion::Http1)).await;
        assert!(matches!(err, Err(SendError::Forbidden { .. })));
    }

    #[test]
    fn pool_key_isolates_host_override_when_desktop_enabled() {
        let mut r_none = req(SocketAddr::from(([127, 0, 0, 1], 8080)), HttpVersion::Http1);
        r_none.url = "http://api.example.invalid:8080/ping".into();
        let mut r_a = r_none.clone();
        r_a.host_override = Some(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
        let mut r_b = r_none.clone();
        r_b.host_override = Some(std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 2)));

        let url = Url::parse(&r_none.url).expect("url");
        let desktop = Desktop {
            proxies: false,
            certificates: false,
            host_mappings: true,
        };
        let k_none = pool_key(&r_none, &url, &desktop).expect("k_none");
        let k_a = pool_key(&r_a, &url, &desktop).expect("k_a");
        let k_b = pool_key(&r_b, &url, &desktop).expect("k_b");
        assert_ne!(k_none, k_a);
        assert_ne!(k_a, k_b);
        assert_ne!(k_none, k_b);

        let bridge = Desktop {
            proxies: false,
            certificates: false,
            host_mappings: false,
        };
        assert_eq!(
            pool_key(&r_none, &url, &bridge).expect("bridge none"),
            pool_key(&r_a, &url, &bridge).expect("bridge mapped")
        );
    }

    #[tokio::test]
    async fn send_pooled_isolates_connections_by_host_override() {
        let (addr, accepts) = serve(false, false, false).await;
        let engine = NativeEngine::new(tokio::runtime::Handle::current(), TargetPolicy::Anywhere).with_host_mappings();

        let mut mapped = PreparedRequest {
            method: HttpMethod::Get,
            url: format!("http://example.invalid:{}/ping", addr.port()),
            timeouts: Timeouts::default().effective(),
            http_version: HttpVersion::Http1,
            host_override: Some(addr.ip()),
            ..Default::default()
        };
        let first = engine.send_pooled(mapped.clone()).await.expect("mapped 1").body;
        let second = engine.send_pooled(mapped.clone()).await.expect("mapped 2").body;
        assert_eq!(first, second);
        assert_eq!(accepts.load(Ordering::SeqCst), 1);

        // Removing `host_override` must NOT reuse the `127.0.0.1`-mapped pooled socket.
        mapped.host_override = None;
        mapped.timeouts = Timeouts {
            connect: 1,
            read: 1,
            write: 1,
        }
        .effective();
        let unmapped = engine.send_pooled(mapped).await;
        assert!(
            unmapped.is_err(),
            "expected unmapped pooled request to miss the 127.0.0.1 pool bucket, got {unmapped:?}"
        );
        assert_eq!(accepts.load(Ordering::SeqCst), 1);
    }
}
