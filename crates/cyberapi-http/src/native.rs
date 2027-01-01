//! The engine of the desktop and the bridge: one new connection per request,
//! as the old app made, on hyper's connection-level client so every phase is
//! timed on this request's own connection (#1) — resolve, connect, TLS, then
//! the stream itself records when the request was written, and the answer's
//! start is when its first byte came over HTTP/1.1 and its headers over
//! HTTP/2, whose connection exchanges frames of its own before that.
//!
//! HTTP/2 where TLS agrees on it, or straight away over plain HTTP when the
//! request asks for it (F14.10); HTTP/1.1 otherwise. Redirects are not
//! followed (the send pipeline follows them when the reader asks, one
//! request per hop). `gzip`, `br`, `zstd` and `deflate` bodies — and one
//! encoded several times, as its `Content-Encoding` lists — are
//! decompressed, away from the async threads, with their size as received
//! kept; at most [`RESPONSE_LIMIT`] of a body is read either way. A request
//! may take any certificate (F14.9); the handshake is still verified to be
//! with the holder of the one presented. Header values that are not UTF-8
//! are read lossily instead of failing the request (#11). The connect
//! timeout bounds resolving, connecting and TLS; the write and read timeouts
//! together bound the exchange after that — but for an event stream someone
//! watches (`HttpEngine::send_watched`), which is read for as long as it
//! goes on, and ends when nothing came for the read timeout.
//!
//! An engine made [`NativeEngine::with_proxies`] (the desktop's) goes
//! through the proxy a request names (#60): an HTTP proxy is sent a plain
//! request whole and tunnels the rest with `CONNECT`, a SOCKS5 proxy is
//! asked to connect. The bridge's goes straight to every server, whatever a
//! request says: a page must not reach past the bridge's address rules.
//!
//! One made [`NativeEngine::with_certificates`] (the desktop's, again)
//! presents the client certificate a request names and trusts the
//! authorities it lists besides the system's (C5, `client_tls`). The
//! bridge's reads no such files: they would be its own machine's.

use crate::spill::{DESKTOP_SPILL_MAX, RawBody, SpillConfig, decompress_or_spill, read_body_or_spill};
use crate::{
    CallFuture, Exchange, HttpEngine, OpenFuture, PreparedRequest, Progress, SendError, SendFuture, TargetPolicy, Watch,
};
use bytes::Bytes;
use cyberapi_core::prefs::HttpVersion;
use cyberapi_core::proxy::ProxyKind;
use cyberapi_core::response::{HttpStats, RESPONSE_LIMIT, StreamEnd, StreamInfo};
use cyberapi_core::sse;
use http_body_util::{BodyExt as _, Full};
use hyper::body::Incoming;
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use std::any::Any;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::runtime::Handle;
use tokio::task::AbortHandle;
use tokio::time::timeout;
use url::{Host, Url};

/// Sends on a tokio runtime: the bridge's own, or one the desktop keeps for
/// it (gpui's executor is not tokio).
pub struct NativeEngine {
    runtime: Handle,
    policy: TargetPolicy,
    body_limit: usize,
    spill_dir: Option<PathBuf>,
    spill_max: u64,
    proxies: bool,
    certificates: bool,
    host_mappings: bool,
    pool: Arc<crate::pool::ConnectionPool>,
}

impl NativeEngine {
    pub fn new(runtime: Handle, policy: TargetPolicy) -> Self {
        Self {
            runtime,
            policy,
            body_limit: RESPONSE_LIMIT,
            spill_dir: None,
            spill_max: DESKTOP_SPILL_MAX,
            proxies: false,
            certificates: false,
            host_mappings: false,
            pool: Arc::new(crate::pool::ConnectionPool::default()),
        }
    }

    /// Goes through the proxy each request names, or the environment's
    /// (#60): the desktop's engine, not the bridge's.
    pub fn with_proxies(mut self) -> Self {
        self.proxies = true;
        self
    }

    /// Reads the certificate files each request names (C5): the desktop's
    /// engine, not the bridge's.
    pub fn with_certificates(mut self) -> Self {
        self.certificates = true;
        self
    }

    /// Connects directly to `PreparedRequest::host_override` for matching
    /// domains instead of DNS lookup: desktop GUI and `cyberapi-cli` only,
    /// never enabled on `cyberapi-bridge`.
    pub fn with_host_mappings(mut self) -> Self {
        self.host_mappings = true;
        self
    }

    /// Streams bodies exceeding [`Self::body_limit`] cleanly to temporary files
    /// in `dir` instead of truncating in RAM (desktop only).
    pub fn with_spill_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.spill_dir = Some(dir.into());
        self
    }

    #[doc(hidden)]
    pub fn with_spill_max(mut self, max_bytes: u64) -> Self {
        self.spill_max = max_bytes;
        self
    }

    /// Reads at most `limit` bytes of a body, as it comes and decompressed;
    /// [`RESPONSE_LIMIT`] unless set.
    pub fn body_limit(mut self, limit: usize) -> Self {
        self.body_limit = limit;
        self
    }
}

impl HttpEngine for NativeEngine {
    fn send(&self, request: PreparedRequest) -> SendFuture {
        self.spawned(request, None)
    }

    fn send_pooled(&self, request: PreparedRequest) -> SendFuture {
        self.spawned_pooled(request)
    }

    fn send_watched(&self, request: PreparedRequest, watch: Watch) -> SendFuture {
        self.spawned(request, Some(watch))
    }

    fn supports_host_mappings(&self) -> bool {
        self.host_mappings
    }

    /// E1: dropped before it is open, the opening stops; once open, the
    /// socket carries on until its `outgoing` goes.
    fn open_socket(&self, request: PreparedRequest) -> OpenFuture {
        let task = self.runtime.spawn(crate::socket::open(
            request,
            self.policy.clone(),
            Desktop {
                proxies: self.proxies,
                certificates: self.certificates,
                host_mappings: self.host_mappings,
            },
        ));
        let guard = AbortOnDrop(task.abort_handle());
        Box::pin(async move {
            let _guard = guard;
            task.await.unwrap_or_else(|error| {
                Err(SendError::Http {
                    message: error.to_string(),
                })
            })
        })
    }

    /// E2: dropped before it is open, the opening stops. Once open, the
    /// call carries on until its `outgoing` goes.
    fn open_call(&self, request: PreparedRequest) -> CallFuture {
        let task = self.runtime.spawn(crate::call::open(
            request,
            self.policy.clone(),
            Desktop {
                proxies: self.proxies,
                certificates: self.certificates,
                host_mappings: self.host_mappings,
            },
        ));
        let guard = AbortOnDrop(task.abort_handle());
        Box::pin(async move {
            let _guard = guard;
            task.await.unwrap_or_else(|error| {
                Err(SendError::Http {
                    message: error.to_string(),
                })
            })
        })
    }
}

impl NativeEngine {
    fn spawned(&self, request: PreparedRequest, watch: Option<Watch>) -> SendFuture {
        let task = self.runtime.spawn(exchange(
            request,
            self.policy.clone(),
            Desktop {
                proxies: self.proxies,
                certificates: self.certificates,
                host_mappings: self.host_mappings,
            },
            Reading {
                limit: self.body_limit,
                watch,
                spill: self.spill_dir.clone().map(|dir| SpillConfig {
                    dir,
                    max_bytes: self.spill_max.max(self.body_limit as u64),
                }),
            },
        ));
        let guard = AbortOnDrop(task.abort_handle());
        Box::pin(async move {
            let _guard = guard;
            task.await.unwrap_or_else(|error| {
                Err(SendError::Http {
                    message: error.to_string(),
                })
            })
        })
    }

    fn spawned_pooled(&self, request: PreparedRequest) -> SendFuture {
        let task = self.runtime.spawn(crate::pool::exchange_pooled(
            self.pool.clone(),
            request,
            self.policy.clone(),
            Desktop {
                proxies: self.proxies,
                certificates: self.certificates,
                host_mappings: self.host_mappings,
            },
            Reading {
                limit: self.body_limit,
                watch: None,
                spill: self.spill_dir.clone().map(|dir| SpillConfig {
                    dir,
                    max_bytes: self.spill_max.max(self.body_limit as u64),
                }),
            },
        ));
        let guard = AbortOnDrop(task.abort_handle());
        Box::pin(async move {
            let _guard = guard;
            task.await.unwrap_or_else(|error| {
                Err(SendError::Http {
                    message: error.to_string(),
                })
            })
        })
    }
}

/// Cancels a spawned task when its owner goes: a dropped send stops its
/// request, and a finished one closes its connection.
pub(crate) struct AbortOnDrop(pub(crate) AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The client's TLS: the roots checked, or any certificate taken, offering
/// the protocols `version` allows.
fn tls_config(accept_invalid_certs: bool, version: HttpVersion) -> Arc<rustls::ClientConfig> {
    static CHECKED: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    static ANY: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    let base = if accept_invalid_certs { &ANY } else { &CHECKED };
    let mut config = (**base.get_or_init(|| Arc::new(client_config(!accept_invalid_certs)))).clone();
    config.alpn_protocols = alpn(version);
    Arc::new(config)
}

/// The protocols `version` allows a handshake to offer.
pub(crate) fn alpn(version: HttpVersion) -> Vec<Vec<u8>> {
    match version {
        HttpVersion::Auto => vec![b"h2".to_vec(), b"http/1.1".to_vec()],
        HttpVersion::Http1 => vec![b"http/1.1".to_vec()],
        HttpVersion::Http2 => vec![b"h2".to_vec()],
    }
}

/// The system's roots, as the old app used; Mozilla's when the system
/// offers none. Read once.
pub(crate) fn system_roots() -> &'static rustls::RootCertStore {
    static ROOTS: OnceLock<rustls::RootCertStore> = OnceLock::new();
    ROOTS.get_or_init(|| {
        let mut roots = rustls::RootCertStore::empty();
        for cert in rustls_native_certs::load_native_certs().certs {
            let _ = roots.add(cert);
        }
        if roots.is_empty() {
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        }
        roots
    })
}

fn client_config(check_certs: bool) -> rustls::ClientConfig {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .expect("ring supports the default TLS versions");
    if check_certs {
        builder
            .with_root_certificates(system_roots().clone())
            .with_no_client_auth()
    } else {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyCertificate(provider)))
            .with_no_client_auth()
    }
}

/// Takes the certificate a server presents, whoever issued it and whatever
/// name it is for, and still checks the server signs with its key.
#[derive(Debug)]
pub(crate) struct AnyCertificate(pub(crate) Arc<CryptoProvider>);

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

pub(crate) fn seconds(value: u32) -> Duration {
    Duration::from_secs(u64::from(value))
}

pub(crate) fn timed_out(phase: &str, seconds: u32) -> SendError {
    SendError::Timeout {
        phase: phase.to_string(),
        seconds,
    }
}

/// How an answer's body is read: at most `limit` bytes of it, and an event
/// stream as it comes when someone watches.
pub(crate) struct Reading {
    pub(crate) limit: usize,
    pub(crate) watch: Option<Watch>,
    pub(crate) spill: Option<SpillConfig>,
}

/// What only the desktop's engine does.
pub(crate) struct Desktop {
    pub proxies: bool,
    pub certificates: bool,
    pub host_mappings: bool,
}

pub(crate) async fn exchange(
    request: PreparedRequest,
    policy: TargetPolicy,
    desktop: Desktop,
    reading: Reading,
) -> Result<Exchange, SendError> {
    let started = Instant::now();
    let url = Url::parse(&request.url).map_err(|error| SendError::Invalid {
        message: format!("{}: {error}", request.url),
    })?;
    let dialed = dial(&request, &url, &policy, &desktop, false).await?;
    over(
        dialed.stream,
        &request,
        &url,
        dialed.stats,
        started,
        dialed.h2,
        dialed.forward,
        reading,
    )
    .await
}

/// A connection's stream, plain or over TLS.
pub(crate) trait Io: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

/// A connection made for a request: its stream, its timings so far,
/// whether TLS agreed on HTTP/2, and how a plain request goes to an HTTP
/// proxy (#60).
pub(crate) struct Dialed {
    pub stream: Box<dyn Io>,
    pub stats: HttpStats,
    pub h2: bool,
    pub(crate) forward: Option<Forward>,
}

/// Connects to where `url` (`http` or `https`) is — through the request's
/// proxy, if the engine takes one — within the connect timeout: resolved,
/// connected and TLS done, each timed. An HTTP proxy tunnels a plain request
/// only for HTTP/2, or when `tunnel` asks (a WebSocket's).
pub(crate) async fn dial(
    request: &PreparedRequest,
    url: &Url,
    policy: &TargetPolicy,
    desktop: &Desktop,
    tunnel: bool,
) -> Result<Dialed, SendError> {
    let timeouts = request.timeouts;
    let invalid = |message: String| SendError::Invalid { message };
    let https = match url.scheme() {
        "http" => false,
        "https" => true,
        other => return Err(invalid(format!("{other}: only http and https"))),
    };
    let host = url
        .host()
        .ok_or_else(|| invalid(format!("{}: no host", request.url)))?
        .to_owned();
    let port = url.port_or_known_default().unwrap_or(if https { 443 } else { 80 });
    let connect_limit = seconds(timeouts.connect);
    let proxy_failed = |message: String| SendError::Proxy { message };
    let via = if desktop.proxies {
        match cyberapi_core::proxy::decide(&request.proxy, url, |name| std::env::var(name).ok())
            .map_err(proxy_failed)?
        {
            cyberapi_core::proxy::ProxyDecision::Direct => None,
            cyberapi_core::proxy::ProxyDecision::Use(proxy) => Some(proxy),
            cyberapi_core::proxy::ProxyDecision::System => {
                crate::system_proxy::resolve(url, desktop).await.map_err(proxy_failed)?
            }
        }
    } else {
        None
    };
    // Where the connection goes: the proxy, when there is one.
    let (dial, dial_port) = match &via {
        Some(proxy) => {
            let written = if proxy.host.contains(':') {
                format!("[{}]", proxy.host)
            } else {
                proxy.host.clone()
            };
            (
                Host::parse(&written).map_err(|error| proxy_failed(error.to_string()))?,
                proxy.port,
            )
        }
        None => (host.clone(), port),
    };

    let mut stats = HttpStats {
        is_https: https,
        ..Default::default()
    };
    let connecting = async {
        let addresses: Vec<SocketAddr> = match &dial {
            Host::Ipv4(ip) => vec![SocketAddr::new((*ip).into(), dial_port)],
            Host::Ipv6(ip) => vec![SocketAddr::new((*ip).into(), dial_port)],
            Host::Domain(name) => match (desktop.host_mappings && via.is_none(), request.host_override) {
                (true, Some(ip)) => vec![SocketAddr::new(ip, dial_port)],
                _ => {
                    let resolving = Instant::now();
                    let found = tokio::net::lookup_host((name.as_str(), dial_port))
                        .await
                        .map_err(|error| SendError::Dns {
                            host: name.to_string(),
                            message: error.to_string(),
                        })?
                        .collect();
                    stats.dns = resolving.elapsed();
                    found
                }
            },
        };
        let refused = addresses.first().map(SocketAddr::ip);
        let permitted: Vec<SocketAddr> = addresses.into_iter().filter(|a| policy.permits(a.ip())).collect();
        if permitted.is_empty() {
            // A name says where it led, which is what an allowed range names.
            let target = match (&dial, refused) {
                (Host::Domain(name), Some(address)) => format!("{name} ({address})"),
                _ => dial.to_string(),
            };
            return Err(SendError::Forbidden { target });
        }
        let connecting = Instant::now();
        let mut last_error = None;
        // Each address gets its share of the time, so one that never answers
        // (an unreachable IPv6 route) cannot keep the next from being tried.
        let share = (connect_limit / permitted.len().max(1) as u32).max(Duration::from_secs(1));
        for address in permitted {
            let attempt = timeout(share, TcpStream::connect(address))
                .await
                .unwrap_or_else(|_| Err(std::io::Error::from(std::io::ErrorKind::TimedOut)));
            match attempt {
                Ok(stream) => {
                    stats.tcp = connecting.elapsed();
                    stats.remote_addr = address.to_string();
                    let _ = stream.set_nodelay(true);
                    return Ok(stream);
                }
                Err(error) => last_error = Some(error),
            }
        }
        Err(SendError::Connect {
            message: last_error.map(|e| e.to_string()).unwrap_or_default(),
        })
    };
    let mut stream = timeout(connect_limit, connecting)
        .await
        .map_err(|_| timed_out("connect", timeouts.connect))??;

    // #60: through the proxy — a tunnel to the server, or, for a plain
    // request to an HTTP proxy, the request sent to it whole (`forward`).
    let mut forward = None;
    if let Some(proxy) = &via {
        let tunnelling = Instant::now();
        let authority = format!("{}:{port}", url.host_str().unwrap_or_default());
        let through = async {
            match proxy.kind {
                ProxyKind::Socks5 { remote_dns } => {
                    let target = match &host {
                        Host::Domain(name) if !remote_dns => {
                            let resolving = Instant::now();
                            let found = tokio::net::lookup_host((name.as_str(), port))
                                .await
                                .map_err(|error| error.to_string())?
                                .next()
                                .ok_or(format!("{name} has no address"))?;
                            stats.dns += resolving.elapsed();
                            match found.ip() {
                                std::net::IpAddr::V4(address) => Host::Ipv4(address),
                                std::net::IpAddr::V6(address) => Host::Ipv6(address),
                            }
                        }
                        other => other.clone(),
                    };
                    crate::proxy::socks5(&mut stream, proxy, &target, port).await
                }
                ProxyKind::Http if https || tunnel || request.http_version == HttpVersion::Http2 => {
                    crate::proxy::tunnel(&mut stream, proxy, &authority).await
                }
                ProxyKind::Http => {
                    forward = Some(Forward {
                        authorization: crate::proxy::authorization(proxy),
                    });
                    Ok(())
                }
            }
        };
        timeout(connect_limit, through)
            .await
            .map_err(|_| timed_out("proxy", timeouts.connect))?
            .map_err(proxy_failed)?;
        stats.tcp += tunnelling.elapsed();
        stats.proxy = proxy.display();
    }

    if https {
        let shaking = Instant::now();
        let name = match &host {
            Host::Domain(name) => ServerName::try_from(name.to_string()),
            Host::Ipv4(ip) => Ok(ServerName::IpAddress(std::net::IpAddr::V4(*ip).into())),
            Host::Ipv6(ip) => Ok(ServerName::IpAddress(std::net::IpAddr::V6(*ip).into())),
        }
        .map_err(|error| invalid(error.to_string()))?;
        let config = if desktop.certificates && !request.tls.is_plain() {
            crate::client_tls::config(&request.tls, !request.accept_invalid_certs, request.http_version)?
        } else {
            tls_config(request.accept_invalid_certs, request.http_version)
        };
        let tls = timeout(
            connect_limit,
            tokio_rustls::TlsConnector::from(config).connect(name, stream),
        )
        .await
        .map_err(|_| timed_out("TLS", timeouts.connect))?
        .map_err(|error| {
            let message = error.to_string();
            match error.get_ref().and_then(|inner| inner.downcast_ref::<rustls::Error>()) {
                Some(rustls::Error::InvalidCertificate(_)) => SendError::Certificate { message },
                _ => SendError::Tls { message },
            }
        })?;
        stats.tls = shaking.elapsed();
        let session = tls.get_ref().1;
        stats.cipher = session
            .negotiated_cipher_suite()
            .map(|suite| format!("{:?}", suite.suite()))
            .unwrap_or_default();
        let h2 = session.alpn_protocol() == Some(b"h2".as_slice());
        if request.http_version == HttpVersion::Http2 && !h2 {
            return Err(SendError::Http {
                message: "the server did not agree to HTTP/2".to_string(),
            });
        }
        Ok(Dialed {
            stream: Box::new(tls),
            stats,
            h2,
            forward: None,
        })
    } else {
        Ok(Dialed {
            stream: Box::new(stream),
            stats,
            h2: request.http_version == HttpVersion::Http2,
            forward,
        })
    }
}

/// A plain request an HTTP proxy is sent whole (#60): with the address in
/// full on its first line, and the proxy's sign-in.
#[derive(Clone)]
pub(crate) struct Forward {
    pub(crate) authorization: Option<String>,
}

/// The exchange on a connected stream, in HTTP/2 when `h2`.
#[allow(clippy::too_many_arguments)]
async fn over<S>(
    stream: S,
    request: &PreparedRequest,
    url: &Url,
    mut stats: HttpStats,
    started: Instant,
    h2: bool,
    forward: Option<Forward>,
    reading: Reading,
) -> Result<Exchange, SendError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let timeouts = request.timeouts;
    let limit = seconds(timeouts.write) + seconds(timeouts.read);
    let http_error = |error: hyper::Error| SendError::Http {
        message: error.to_string(),
    };
    let timeline = Arc::new(Mutex::new(Timeline::default()));
    let io = TokioIo::new(Timed {
        inner: stream,
        timeline: timeline.clone(),
    });
    let outgoing = build(request, url, h2, forward.as_ref())?.map(|inner| TimedBody {
        inner,
        timeline: timeline.clone(),
    });
    let begun = Instant::now();
    let answer = async {
        // The connection runs on a task of its own, and both it and the
        // sender stay until the body is read.
        let (response, _kept): (_, (AbortOnDrop, Box<dyn Any + Send>)) = if h2 {
            let (mut sender, connection) = hyper::client::conn::http2::handshake(TokioExecutor::new(), io)
                .await
                .map_err(http_error)?;
            let connection = AbortOnDrop(tokio::spawn(connection).abort_handle());
            // The preface and the settings are the connection's: the
            // request starts after them.
            if let Ok(mut line) = timeline.lock() {
                *line = Timeline::default();
            }
            let response = sender.send_request(outgoing).await.map_err(http_error)?;
            (response, (connection, Box::new(sender)))
        } else {
            let (mut sender, connection) = hyper::client::conn::http1::handshake(io).await.map_err(http_error)?;
            let connection = AbortOnDrop(tokio::spawn(connection).abort_handle());
            let response = sender.send_request(outgoing).await.map_err(http_error)?;
            (response, (connection, Box::new(sender)))
        };
        if let Ok(mut line) = timeline.lock() {
            line.headers = Some(Instant::now());
        }
        let version = format_version(response.version());
        let status = response.status().as_u16();
        let headers = pairs(response.headers());
        Ok::<_, SendError>((response, _kept, version, status, headers))
    };
    let late = || timed_out("response", timeouts.write + timeouts.read);
    let (response, _kept, version, status, headers) = timeout(limit, answer).await.map_err(|_| late())??;
    // An event stream someone watches is read as it comes, for as long as
    // it goes on (a compressed one could not be shown as it comes); any
    // other body within what is left of the time.
    // `none` is no encoding either, though only some servers say it.
    let encoded = headers.iter().any(|(name, value)| {
        name == "content-encoding" && !["identity", "none", ""].contains(&value.trim().to_ascii_lowercase().as_str())
    });
    let Reading {
        limit: body_limit,
        watch,
        spill,
    } = reading;
    let watched = watch.filter(|_| (sse::is_event_stream(&headers) || request.streams) && !encoded);
    let (raw, truncated, trailers, stream) = match watched {
        Some(watch) => {
            (watch.progress)(Progress::Head {
                status,
                headers: headers.clone(),
            });
            let (raw, trailers, stream) = read_stream(response.into_body(), body_limit, &watch, timeouts.read).await;
            (
                RawBody::Memory(raw),
                stream.ended == StreamEnd::Cut,
                trailers,
                Some(stream),
            )
        }
        None => {
            let left = limit.saturating_sub(begun.elapsed());
            let (raw, truncated, trailers) = timeout(
                left,
                read_body_or_spill(response.into_body(), body_limit, spill.clone()),
            )
            .await
            .map_err(|_| late())??;
            (raw, truncated, trailers, None)
        }
    };
    let ended = Instant::now();

    let line = timeline.lock().map(|line| line.clone()).unwrap_or_default();
    if let (Some(first_write), Some(last_write)) = (line.first_write, line.last_write) {
        // Over HTTP/2 the connection writes on after the request, and reads
        // the server's settings before any answer.
        let (sent, began) = if h2 {
            (line.sent.unwrap_or(last_write), line.headers)
        } else {
            (last_write, line.first_read.or(line.headers))
        };
        stats.send = sent.saturating_duration_since(first_write);
        if let Some(began) = began {
            stats.server_processing = began.saturating_duration_since(sent);
            stats.content_transfer = ended.saturating_duration_since(began);
        }
    }
    stats.total = ended.duration_since(started);
    stats.version = version;

    build_exchange(
        (status, headers),
        (raw, truncated, trailers),
        stats,
        stream,
        body_limit,
        spill,
    )
    .await
}

pub(crate) fn format_version(version: http::Version) -> String {
    match version {
        http::Version::HTTP_2 => "HTTP/2".to_string(),
        http::Version::HTTP_11 => "HTTP/1.1".to_string(),
        http::Version::HTTP_10 => "HTTP/1.0".to_string(),
        other => format!("{other:?}"),
    }
}

pub(crate) async fn build_exchange(
    (status, headers): (u16, Vec<(String, String)>),
    (raw, truncated, trailers): (RawBody, bool, Vec<(String, String)>),
    stats: HttpStats,
    stream: Option<StreamInfo>,
    body_limit: usize,
    spill: Option<SpillConfig>,
) -> Result<Exchange, SendError> {
    let body_size = raw.len();
    let encoding = headers
        .iter()
        .find(|(name, _)| name == "content-encoding")
        .map(|(_, value)| value.clone());
    let (final_raw, truncated) = match encoding {
        // Inflating is work for a thread of its own: on an async thread it
        // holds up every other request there.
        Some(encoding) => tokio::task::spawn_blocking(move || {
            decompress_or_spill(&encoding, raw, truncated, body_limit, spill.as_ref())
        })
        .await
        .map_err(|error| SendError::Http {
            message: error.to_string(),
        })?,
        None => (raw, truncated),
    };
    let (body, body_file, body_file_size) = final_raw.into_parts();
    Ok(Exchange {
        status,
        headers,
        body,
        body_size,
        stats,
        truncated,
        trailers,
        stream,
        body_file,
        body_file_size,
    })
}

/// Header names in lower case with their values, in the order they came;
/// a value that is not UTF-8 read lossily (#11).
pub(crate) fn pairs(map: &http::HeaderMap) -> Vec<(String, String)> {
    map.iter()
        .map(|(name, value)| {
            (
                name.as_str().to_ascii_lowercase(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect()
}

/// An event stream, read as it comes: each piece told to `watch`, until
/// the server ends it, nothing comes for `quiet` seconds, the body reaches
/// `limit` or the reader stops it. What came, the trailers, and when and
/// how.
async fn read_stream(
    mut body: Incoming,
    limit: usize,
    watch: &Watch,
    quiet: u32,
) -> (Vec<u8>, Vec<(String, String)>, StreamInfo) {
    let head = Instant::now();
    let mut raw = Vec::new();
    let mut trailers = Vec::new();
    let mut arrivals = Vec::new();
    let mut stop = watch.stop.clone();
    let ended = loop {
        let frame = tokio::select! {
            _ = &mut stop => break StreamEnd::Stopped,
            frame = timeout(seconds(quiet), body.frame()) => frame,
        };
        let frame = match frame {
            Err(_) => break StreamEnd::Quiet { seconds: quiet },
            Ok(None) => break StreamEnd::Closed,
            Ok(Some(Err(error))) => {
                break StreamEnd::Failed {
                    message: error.to_string(),
                };
            }
            Ok(Some(Ok(frame))) => frame,
        };
        match frame.into_data() {
            Ok(data) if !data.is_empty() => {
                let room = limit - raw.len();
                let piece = &data[..data.len().min(room)];
                raw.extend_from_slice(piece);
                arrivals.push((raw.len() as u64, head.elapsed().as_millis() as u64));
                (watch.progress)(Progress::Body(piece.to_vec()));
                if data.len() > room {
                    break StreamEnd::Cut;
                }
            }
            Ok(_) => {}
            Err(frame) => {
                if let Ok(fields) = frame.into_trailers() {
                    trailers.extend(pairs(&fields));
                }
            }
        }
    };
    (raw, trailers, StreamInfo { arrivals, ended })
}

/// The body, up to `limit` bytes, whether there was more, and the trailers
/// after it.
pub(crate) async fn read_body(
    mut body: Incoming,
    limit: usize,
) -> Result<(Vec<u8>, bool, Vec<(String, String)>), hyper::Error> {
    let hint = usize::try_from(hyper::body::Body::size_hint(&body).lower())
        .unwrap_or(0)
        .min(limit)
        .min(8 * 1024 * 1024);
    let mut raw = Vec::with_capacity(hint);
    let mut trailers = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = match frame?.into_data() {
            Ok(data) => {
                let room = limit - raw.len();
                if data.len() > room {
                    raw.extend_from_slice(&data[..room]);
                    return Ok((raw, true, trailers));
                }
                raw.extend_from_slice(&data);
                continue;
            }
            Err(frame) => frame,
        };
        if let Ok(fields) = frame.into_trailers() {
            trailers.extend(pairs(&fields));
        }
    }
    Ok((raw, false, trailers))
}

/// What HTTP/2 forbids: a connection's own headers. `Host` is its
/// authority there, and `TE` may only ask for trailers.
const HTTP1_ONLY: [&str; 5] = [
    "connection",
    "keep-alive",
    "proxy-connection",
    "transfer-encoding",
    "upgrade",
];

/// The request, with `Accept-Encoding` unless it names its own. Over
/// HTTP/1.1 in origin form with `Host` — or, to a proxy (`forward`), the
/// address in full and the proxy's sign-in; over HTTP/2 with the address in
/// full, a `Host` the request names as its authority, and the headers
/// HTTP/2 forbids left out.
pub(crate) fn build(
    request: &PreparedRequest,
    url: &Url,
    h2: bool,
    forward: Option<&Forward>,
) -> Result<http::Request<Full<Bytes>>, SendError> {
    let invalid = |message: String| SendError::Invalid { message };
    let mut target = url.path().to_string();
    if let Some(query) = url.query() {
        target.push('?');
        target.push_str(query);
    }
    let authority = match request.header("host") {
        Some(host) => host.trim().to_string(),
        None => {
            let host = url.host_str().unwrap_or_default();
            match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_string(),
            }
        }
    };
    let mut builder = http::Request::builder().method(
        http::Method::from_bytes(request.method.as_str().as_bytes()).map_err(|error| invalid(error.to_string()))?,
    );
    builder = if h2 {
        builder
            .version(http::Version::HTTP_2)
            .uri(format!("{}://{authority}{target}", url.scheme()))
    } else {
        let builder = match forward {
            Some(_) => {
                let mut whole = url.clone();
                whole.set_fragment(None);
                builder.uri(whole.as_str())
            }
            None => builder.uri(target),
        };
        let builder = match forward.and_then(|forward| forward.authorization.as_deref()) {
            Some(authorization) => builder.header("Proxy-Authorization", authorization),
            None => builder,
        };
        if request.header("host").is_none() {
            builder.header("Host", authority)
        } else {
            builder
        }
    };
    if request.header("accept-encoding").is_none() {
        builder = builder.header("Accept-Encoding", cyberapi_core::send::ACCEPT_ENCODING);
    }
    for (name, value) in &request.headers {
        let lower = name.trim().to_ascii_lowercase();
        if h2
            && (HTTP1_ONLY.contains(&lower.as_str())
                || lower == "host"
                || (lower == "te" && !value.trim().eq_ignore_ascii_case("trailers")))
        {
            continue;
        }
        let name = http::HeaderName::from_bytes(name.trim().as_bytes())
            .map_err(|_| invalid(format!("{name:?} is not a header name")))?;
        let value = http::HeaderValue::from_bytes(value.as_bytes())
            .map_err(|_| invalid(format!("the value of {name} is not a header value")))?;
        builder = builder.header(name, value);
    }
    builder
        .body(Full::new(Bytes::from(request.body.clone())))
        .map_err(|error| invalid(error.to_string()))
}

/// When the request went out and the answer began, as the stream saw it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Timeline {
    pub(crate) first_write: Option<Instant>,
    /// The last write before the answer: the request's end over HTTP/1.1.
    pub(crate) last_write: Option<Instant>,
    /// The connection has taken all of the request's body.
    pub(crate) body_taken: bool,
    /// The first write after that: the request's end over HTTP/2, whose
    /// connection goes on writing for itself — answering the server's
    /// settings, which from a server far away arrive after the request.
    pub(crate) sent: Option<Instant>,
    pub(crate) first_read: Option<Instant>,
    /// When the answer's headers were in.
    pub(crate) headers: Option<Instant>,
}

pub(crate) struct Timed<S> {
    pub(crate) inner: S,
    pub(crate) timeline: Arc<Mutex<Timeline>>,
}

impl<S> Timed<S> {
    fn wrote(&self) {
        // Until the answer's headers: over HTTP/2 the request's frames go
        // out after the server's settings were read.
        if let Ok(mut line) = self.timeline.lock()
            && line.headers.is_none()
        {
            let now = Instant::now();
            line.first_write.get_or_insert(now);
            line.last_write = Some(now);
            if line.body_taken && line.sent.is_none() {
                line.sent = Some(now);
            }
        }
    }
}

/// The request's body, telling the timeline when the connection has taken
/// all of it: what it writes next ends the request.
struct TimedBody {
    inner: Full<Bytes>,
    timeline: Arc<Mutex<Timeline>>,
}

impl TimedBody {
    fn taken(&self) {
        if let Ok(mut line) = self.timeline.lock() {
            line.body_taken = true;
        }
    }
}

impl hyper::body::Body for TimedBody {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<hyper::body::Frame<Bytes>, Self::Error>>> {
        let polled = Pin::new(&mut self.inner).poll_frame(cx);
        if matches!(polled, Poll::Ready(None)) || self.inner.is_end_stream() {
            self.taken();
        }
        polled
    }

    /// An empty body goes with the headers, unasked for.
    fn is_end_stream(&self) -> bool {
        let end = self.inner.is_end_stream();
        if end {
            self.taken();
        }
        end
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        self.inner.size_hint()
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Timed<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let poll = Pin::new(&mut self.inner).poll_read(cx, buf);
        if matches!(poll, Poll::Ready(Ok(())))
            && buf.filled().len() > before
            && let Ok(mut line) = self.timeline.lock()
        {
            line.first_read.get_or_insert_with(Instant::now);
        }
        poll
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Timed<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        let poll = Pin::new(&mut self.inner).poll_write(cx, buf);
        if matches!(poll, Poll::Ready(Ok(written)) if written > 0) {
            self.wrote();
        }
        poll
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[std::io::IoSlice<'_>],
    ) -> Poll<std::io::Result<usize>> {
        let poll = Pin::new(&mut self.inner).poll_write_vectored(cx, bufs);
        if matches!(poll, Poll::Ready(Ok(written)) if written > 0) {
            self.wrote();
        }
        poll
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}
