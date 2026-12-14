//! Feature-gated `+net` local HTTP/1.1 server (`globalThis.Ibex.serve`, `LLP 0019.002`).
//!
//! Architecture:
//! - Reuses `net_ops::net_runtime_spawn()`'s lazily spawned `tokio` (`current_thread`) runtime
//!   (0 threads until `Ibex.serve()` is invoked; 0 bytes in `ibex-vm`/`ibex-cli`/`cli`/`crypto`).
//! - Binds TCP listeners and Node socket paths on the calling JS thread so `port: 0` returns
//!   the OS-assigned ephemeral port immediately and `EADDRINUSE`/`EACCES` throw synchronously.
//! - Enforces RFC 9112 `Host` validation, default loopback DNS-rebinding protection (`403`),
//!   opt-in `allowedOrigins` checking (`403`), per-request `maxRequestBodyBytes` (`413`),
//!   server-wide 32 MiB aggregate buffered-body byte semaphore, and bounded 64-request pending
//!   dispatch semaphore. Only the Node listener receives body frames after dispatch.
//! - Outbound streaming uses non-blocking `try_send` fast path + `HostPromise`-backed
//!   `reserve_owned()` on `Full` so the single-threaded VM never blocks or deadlocks on
//!   in-process `fetch()` <-> `Ibex.serve` streaming.
//!
//! @ref LLP 0019.002#4-architecture-security--concurrency-model — local HTTP/1.1 server engine

use super::event_loop::HostEvent;
use super::net_ops::net_runtime_spawn;
use super::{EVENT_LOOP, alloc_str_val, extract_bytes, set_prop, throw_errno, throw_io};
use http::{HeaderName, HeaderValue, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::body::{Bytes, Frame, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use ibex_heap::ElementsKind;
use ibex_value::Value;
use ibex_vm::array::{alloc_array, array_get, array_len, array_push};
use ibex_vm::coerce::to_string_val;
use ibex_vm::object::{alloc_object_with_proto, get_prop_by_atom};
use ibex_vm::{HostPromise, Vm, VmError};
use ibex_web_core::{make_server_request, take_server_response};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr, TcpListener as StdTcpListener, ToSocketAddrs};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc as tokio_mpsc, oneshot};
use super::tcp_ops::{self, BoundListener, HttpIo, SocketPath, Upgrade};

mod upload;

pub const OP_HTTP_SRV_LISTEN: u16 = 90;
pub const OP_HTTP_SRV_STOP: u16 = 91;
pub const OP_HTTP_SRV_SET_REF: u16 = 92;
pub const OP_HTTP_SRV_RESPOND_FULL: u16 = 93;
pub const OP_HTTP_SRV_RESP_HEAD: u16 = 94;
pub const OP_HTTP_SRV_RESP_CHUNK: u16 = 95;
pub const OP_HTTP_SRV_RESP_END: u16 = 96;
pub const OP_HTTP_SRV_RESP_ABORT: u16 = 97;
pub const OP_HTTP_SRV_MAKE_REQUEST: u16 = 98;
pub const OP_HTTP_SRV_TAKE_RESPONSE: u16 = 99;
pub const OP_HTTP_SRV_CLOSE_CONNECTION: u16 = 118;
pub const OP_HTTPS_CHECK: u16 = 132;
pub const OP_HTTP_SRV_UPGRADE: u16 = 134;
pub const OP_HTTP_SRV_READ: u16 = 136;
pub const OP_HTTP_SRV_CONNECTIONS: u16 = 137;

const BODY_BUDGET_UNIT: usize = 4096;
const MAX_GLOBAL_INFLIGHT_BODY_BYTES: usize = 32 * 1024 * 1024;
const MAX_GLOBAL_BODY_PERMITS: usize = MAX_GLOBAL_INFLIGHT_BODY_BYTES / BODY_BUDGET_UNIT;
const MAX_PENDING_DISPATCH: usize = 64;
const OUTBOUND_CHUNK_CHANNEL_CAP: usize = 16;

static NEXT_SERVER_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_CONNECTION_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_REQ_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_PROMISE_ID: AtomicU64 = AtomicU64::new(1);

// @ref LLP 0019.003#5-http-server — ownership ends on close or a single HTTP upgrade.
pub struct HttpConnection {
    id: u64,
    endpoints: Option<(SocketAddr, SocketAddr)>,
    tls: Option<TlsInfo>,
    dispatched: AtomicBool,
    close: tokio::sync::Notify,
    upgrade: Mutex<Option<oneshot::Sender<Upgrade>>>,
}

/// Events posted from the Tokio HTTP server tasks into the single-threaded VM `EventLoop`.
pub enum HttpServerEvent {
    Request {
        server_id: u64,
        connection: Option<Arc<HttpConnection>>,
        req_id: u64,
        method: String,
        url: String,
        headers: Vec<(String, String)>,
        streaming: bool,
        body: Option<Vec<u8>>,
        _body_permits: Vec<OwnedSemaphorePermit>,
        _dispatch_permit: OwnedSemaphorePermit,
    },
    Upload {
        id: u64,
        part: upload::Part,
    },
    ChunkAck {
        promise_id: u64,
        ok: bool,
    },
    ClientClosed {
        req_id: u64,
    },
    ConnectionClosed {
        id: u64,
    },
    ResponseFlushed {
        server_id: u64,
        req_id: u64,
    },
    Stopped {
        server_id: u64,
    },
}

/// Control handle stored in `EventLoop::http_servers` so `reset()` and `Drop` always close
/// open listening sockets and abort leaked tasks cleanly across multi-VM / embedded lifetimes.
pub struct HttpServerControl {
    pub refed: bool,
    shutdown_tx: Option<oneshot::Sender<bool>>,
    stop_promise: Option<HostPromise>,
    path: Option<Box<SocketPath>>,
    capacity: usize,
    slots: Arc<Semaphore>,
}

impl HttpServerControl {
    pub fn trigger_shutdown(&mut self, force: bool) {
        if let Some(tx) = self.shutdown_tx.take() {
            self.path.take();
            let _ = tx.send(force);
        }
    }
}

struct ServerConfig {
    node_http: bool,
    tls: Option<tokio_rustls::TlsAcceptor>,
    server_id: u64,
    bound_addr: Option<SocketAddr>,
    is_loopback: bool,
    idle_timeout: Option<Duration>,
    max_body_bytes: usize,
    slots: Arc<Semaphore>,
    allowed_hosts: Option<Vec<String>>,
    allowed_origins: Option<Vec<String>>,
    body_budget: Arc<Semaphore>,
    dispatch_budget: Arc<Semaphore>,
    in_flight_reqs: Arc<AtomicUsize>,
    drain_notify: Arc<tokio::sync::Notify>,
}

enum OutboundBody {
    Full(Bytes),
    Stream(StreamingRespBody),
}

struct OutboundResponse {
    status: StatusCode,
    headers: Vec<(String, String)>,
    body: OutboundBody,
    done_guard: Option<ResponseFlushGuard>,
}

// A response can finish while Hyper is still reading its request. Keep
// graceful shutdown waiting for both sides of that exchange.
struct InFlight(Arc<ServerConfig>);

impl Drop for InFlight {
    fn drop(&mut self) {
        if self.0.in_flight_reqs.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.0.drain_notify.notify_waiters();
        }
    }
}

struct ResponseFlushGuard {
    server_id: u64,
    req_id: u64,
    _active: Arc<InFlight>,
    event_tx: std::sync::mpsc::Sender<HostEvent>,
    client_closed_sent: Arc<AtomicBool>,
    finished_normally: bool,
}

impl Drop for ResponseFlushGuard {
    fn drop(&mut self) {
        if !self.finished_normally && !self.client_closed_sent.swap(true, Ordering::AcqRel) {
            let _ = self
                .event_tx
                .send(HostEvent::HttpServer(HttpServerEvent::ClientClosed {
                    req_id: self.req_id,
                }));
        }
        let _ = self
            .event_tx
            .send(HostEvent::HttpServer(HttpServerEvent::ResponseFlushed {
                server_id: self.server_id,
                req_id: self.req_id,
            }));
    }
}

enum StreamFrame {
    Chunk(Bytes),
    Abort,
}

struct StreamingRespBody {
    rx: tokio_mpsc::Receiver<StreamFrame>,
    done_guard: Option<ResponseFlushGuard>,
    remaining: Option<u64>,
    ended: bool,
}

impl hyper::body::Body for StreamingRespBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        if self.ended {
            return Poll::Ready(None);
        }
        match self.rx.poll_recv(cx) {
            Poll::Ready(Some(StreamFrame::Chunk(b))) => {
                // Hyper can drop a fixed-length body immediately after
                // the last byte. No final poll for EOF is guaranteed.
                if let Some(n) = self.remaining {
                    let left = n.saturating_sub(b.len() as u64);
                    self.remaining = Some(left);
                    if left == 0 && let Some(guard) = &mut self.done_guard {
                        guard.finished_normally = true;
                    }
                }
                Poll::Ready(Some(Ok(Frame::data(b))))
            }
            Poll::Ready(Some(StreamFrame::Abort)) => {
                self.ended = true;
                self.done_guard.take();
                Poll::Ready(Some(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "response stream aborted",
                ))))
            }
            Poll::Ready(None) => {
                self.ended = true;
                if let Some(mut g) = self.done_guard.take() {
                    g.finished_normally = true;
                }
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

struct FullRespBody {
    inner: Full<Bytes>,
    done_guard: Option<ResponseFlushGuard>,
}

impl hyper::body::Body for FullRespBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        match Pin::new(&mut self.inner).poll_frame(cx) {
            Poll::Ready(Some(Ok(f))) => Poll::Ready(Some(Ok(f))),
            Poll::Ready(Some(Err(never))) => match never {},
            Poll::Ready(None) => {
                if let Some(mut g) = self.done_guard.take() {
                    g.finished_normally = true;
                }
                Poll::Ready(None)
            }
            Poll::Pending => Poll::Pending,
        }
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        self.inner.size_hint()
    }
}

enum HyperRespBody {
    Full(FullRespBody),
    Stream(StreamingRespBody),
}

impl hyper::body::Body for HyperRespBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        match self.get_mut() {
            Self::Full(b) => Pin::new(b).poll_frame(cx),
            Self::Stream(b) => Pin::new(b).poll_frame(cx),
        }
    }

    fn is_end_stream(&self) -> bool {
        match self {
            Self::Full(b) => b.is_end_stream(),
            Self::Stream(b) => b.is_end_stream(),
        }
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        match self {
            Self::Full(b) => b.size_hint(),
            Self::Stream(b) => b.size_hint(),
        }
    }
}

struct PendingReqChannels {
    upload: Option<upload::Reader>,
    upgrade: Option<Arc<HttpConnection>>,
    head_tx: Option<oneshot::Sender<OutboundResponse>>,
    stream_tx: Option<tokio_mpsc::Sender<StreamFrame>>,
    guard: Option<ResponseFlushGuard>,
}

thread_local! {
    static HTTP_CONNECTIONS: RefCell<HashMap<u64, Arc<HttpConnection>>> = RefCell::new(HashMap::new());
    static PENDING_CHUNK_PROMISES: RefCell<HashMap<u64, HostPromise>> = RefCell::new(HashMap::new());
    static PENDING_REQ_HANDLES: RefCell<Arc<Mutex<HashMap<u64, PendingReqChannels>>>> =
        RefCell::new(Arc::new(Mutex::new(HashMap::new())));
}

fn shared_pending_map() -> Arc<Mutex<HashMap<u64, PendingReqChannels>>> {
    PENDING_REQ_HANDLES.with(|m| m.borrow().clone())
}

/// Reset per-VM HTTP server thread-local maps (called on `install_cli_host` / `EventLoop::reset`).
pub fn reset_http_server_state() {
    HTTP_CONNECTIONS.with(|m| {
        for (_, connection) in m.borrow_mut().drain() {
            connection.close.notify_one();
        }
    });
    PENDING_CHUNK_PROMISES.with(|m| m.borrow_mut().clear());
    PENDING_REQ_HANDLES.with(|m| {
        let mut cell = m.borrow_mut();
        cell.lock().unwrap().clear();
        *cell = Arc::new(Mutex::new(HashMap::new()));
    });
}

fn read_opt_string_vec(vm: &mut Vm, val: Value) -> Result<Option<Vec<String>>, Value> {
    if val.is_undefined() || val.is_null() {
        return Ok(None);
    }
    let Some(ptr) = val.as_ptr().filter(|_| val.is_object()) else {
        return Ok(None);
    };
    let r = vm.push_root(val);
    let n = array_len(vm, ptr);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let elem = array_get(vm, vm.root_at(r).as_ptr().unwrap(), i);
        let s = to_string_val(vm, elem).inspect_err(|_| vm.pop_roots(r))?;
        out.push(s.to_ascii_lowercase());
    }
    vm.pop_roots(r);
    Ok(Some(out))
}

fn read_header_pairs(vm: &mut Vm, val: Value) -> Result<Vec<(String, String)>, Value> {
    let mut out = Vec::new();
    let Some(ptr) = val.as_ptr().filter(|_| val.is_object()) else {
        return Ok(out);
    };
    let r = vm.push_root(val);
    let n = array_len(vm, ptr);
    for i in 0..n {
        let pair = array_get(vm, vm.root_at(r).as_ptr().unwrap(), i);
        let Some(pp) = pair.as_ptr().filter(|_| pair.is_object()) else {
            continue;
        };
        let rp = vm.push_root(pair);
        let kv = array_get(vm, pp, 0);
        let k = to_string_val(vm, kv).inspect_err(|_| vm.pop_roots(r))?;
        let vv = array_get(vm, vm.root_at(rp).as_ptr().unwrap(), 1);
        let v = to_string_val(vm, vv).inspect_err(|_| vm.pop_roots(r))?;
        vm.pop_roots(rp);
        out.push((k, v));
    }
    vm.pop_roots(r);
    Ok(out)
}

fn format_bound_host(ip: IpAddr) -> String {
    ip.to_string()
}

fn is_loopback_ip(ip: IpAddr) -> bool {
    ip.is_loopback()
}

/// Extract validated RFC 9112 `Host` hostname (lowercased, brackets kept for IPv6) and full
/// authority string. Rejects empty, whitespace, userinfo (`@`), or malformed authorities.
fn validate_host_header(raw: &str) -> Result<(String, String), ()> {
    if raw.is_empty() || raw.contains('@') || raw.bytes().any(|b| b <= 0x20 || b >= 0x7f) {
        return Err(());
    }
    let auth: http::uri::Authority = raw.parse().map_err(|_| ())?;
    if auth.as_str().contains('@') {
        return Err(());
    }
    let host = auth.host().to_ascii_lowercase();
    if host.is_empty() {
        return Err(());
    }
    Ok((host, auth.as_str().to_string()))
}

fn is_allowed_loopback_host(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1")
}

fn simple_response(status: StatusCode, body: &'static str) -> hyper::Response<HyperRespBody> {
    hyper::Response::builder()
        .status(status)
        .header("content-type", "text/plain;charset=UTF-8")
        .header("connection", "close")
        .body(HyperRespBody::Full(FullRespBody {
            inner: Full::new(Bytes::from_static(body.as_bytes())),
            done_guard: None,
        }))
        .unwrap()
}

fn build_hyper_response(out: OutboundResponse) -> hyper::Response<HyperRespBody> {
    let mut b = hyper::Response::builder().status(out.status);
    for (k, v) in out.headers {
        if let (Ok(hn), Ok(hv)) = (
            HeaderName::from_bytes(k.as_bytes()),
            HeaderValue::from_str(&v),
        ) {
            b = b.header(hn, hv);
        }
    }
    let body = match out.body {
        OutboundBody::Full(bytes) => HyperRespBody::Full(FullRespBody {
            inner: Full::new(bytes),
            done_guard: out.done_guard,
        }),
        OutboundBody::Stream(sb) => HyperRespBody::Stream(sb),
    };
    b.body(body)
        .unwrap_or_else(|_| simple_response(StatusCode::INTERNAL_SERVER_ERROR, "Invalid response"))
}

struct TokioHttpTimer;

impl hyper::rt::Timer for TokioHttpTimer {
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn hyper::rt::Sleep>> {
        Box::pin(TokioSleep(Box::pin(tokio::time::sleep(duration))))
    }

    fn sleep_until(&self, deadline: std::time::Instant) -> Pin<Box<dyn hyper::rt::Sleep>> {
        Box::pin(TokioSleep(Box::pin(tokio::time::sleep_until(
            tokio::time::Instant::from_std(deadline),
        ))))
    }
}

struct TokioSleep(Pin<Box<tokio::time::Sleep>>);

impl std::future::Future for TokioSleep {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        self.0.as_mut().poll(cx)
    }
}

impl hyper::rt::Sleep for TokioSleep {}

async fn handle_hyper_request(
    req: hyper::Request<Incoming>,
    cfg: Arc<ServerConfig>,
    connection: Option<Arc<HttpConnection>>,
    event_tx: std::sync::mpsc::Sender<HostEvent>,
    pending_map: Arc<Mutex<HashMap<u64, PendingReqChannels>>>,
) -> io::Result<hyper::Response<HyperRespBody>> {
    // 1. Validate Host header (RFC 9112 + loopback DNS-rebinding protection).
    let host_authority = match req.headers().get(http::header::HOST) {
        Some(hv) => {
            let Ok(hs) = hv.to_str() else {
                return Ok(simple_response(StatusCode::BAD_REQUEST, "Bad Host header"));
            };
            let Ok((host_lc, auth)) = validate_host_header(hs) else {
                return Ok(simple_response(StatusCode::BAD_REQUEST, "Bad Host header"));
            };
            if let Some(ref list) = cfg.allowed_hosts {
                if !list.iter().any(|h| h == &host_lc || h == &auth.to_ascii_lowercase()) {
                    return Ok(simple_response(StatusCode::FORBIDDEN, "Host not allowed"));
                }
            } else if cfg.is_loopback && !is_allowed_loopback_host(&host_lc) {
                return Ok(simple_response(
                    StatusCode::FORBIDDEN,
                    "DNS rebinding rejected: non-loopback Host header",
                ));
            }
            auth
        }
        None => {
            if req.version() == http::Version::HTTP_11 {
                return Ok(simple_response(StatusCode::BAD_REQUEST, "Missing Host header"));
            }
            cfg.bound_addr.map_or_else(|| "localhost".into(), |addr| addr.to_string())
        }
    };

    // 2. Optional Origin allowlist check in Rust before touching JS.
    if let Some(ref allowed) = cfg.allowed_origins
        && let Some(ov) = req.headers().get(http::header::ORIGIN)
    {
        let Ok(os) = ov.to_str() else {
            return Ok(simple_response(StatusCode::FORBIDDEN, "Origin not allowed"));
        };
        let olc = os.to_ascii_lowercase();
        if !allowed.iter().any(|a| a == &olc) {
            return Ok(simple_response(StatusCode::FORBIDDEN, "Origin not allowed"));
        }
    }

    // 3. Early Content-Length 413 check before reading any body bytes.
    if let Some(cl_val) = req.headers().get(http::header::CONTENT_LENGTH)
        && let Ok(s) = cl_val.to_str()
        && let Ok(cl) = s.trim().parse::<usize>()
        && cl > cfg.max_body_bytes
    {
        return Ok(simple_response(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Payload Too Large",
        ));
    }

    let method = req.method().as_str().to_string();
    let upgrade = connection.as_ref().filter(|_| {
        req.version() == http::Version::HTTP_11
            && req.headers().contains_key(http::header::UPGRADE)
            && req.headers().get_all(http::header::CONNECTION).iter().any(|v| {
                v.to_str().is_ok_and(|s| s.split(',').any(|t| t.trim().eq_ignore_ascii_case("upgrade")))
            })
    }).cloned();
    let path_and_query = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/");
    let path_norm = if path_and_query.starts_with('/') {
        path_and_query.to_string()
    } else {
        format!("/{path_and_query}")
    };
    let scheme = if cfg.tls.is_some() { "https" } else { "http" };
    let full_url = format!("{scheme}://{host_authority}{path_norm}");

    let mut headers: Vec<(String, String)> = Vec::with_capacity(req.headers().len());
    for (k, v) in req.headers() {
        if let Ok(vs) = v.to_str() {
            headers.push((k.as_str().to_string(), vs.to_string()));
        }
    }

    // @ref LLP 0019.003#5-http-server — only the Node server pulls
    // request bodies incrementally. The Web listener gets a validated body.
    let mut incoming = req.into_body();
    let streaming = cfg.node_http && !hyper::body::Body::is_end_stream(&incoming);
    let (upload, source) = if streaming {
        let (reader, source) = upload::channel();
        (Some(reader), Some(source))
    } else {
        (None, None)
    };
    let (body, body_permits) = if streaming {
        (None, Vec::new())
    } else {
        match upload::collect(&cfg, &mut incoming).await {
            Ok(result) => result,
            Err(status) => return Ok(upload::rejected(status)),
        }
    };

    // 5. Acquire bounded pending-dispatch permit so EventLoop queue never grows unboundedly.
    let dispatch_permit = match cfg.dispatch_budget.clone().acquire_owned().await {
        Ok(p) => p,
        Err(_) => return Ok(simple_response(StatusCode::SERVICE_UNAVAILABLE, "Server closing")),
    };

    let req_id = NEXT_REQ_ID.fetch_add(1, Ordering::Relaxed);
    let (head_tx, head_rx) = oneshot::channel::<OutboundResponse>();
    let client_closed_sent = Arc::new(AtomicBool::new(false));
    cfg.in_flight_reqs.fetch_add(1, Ordering::AcqRel);
    let active = Arc::new(InFlight(cfg.clone()));
    let guard = ResponseFlushGuard {
        server_id: cfg.server_id,
        req_id,
        _active: active.clone(),
        event_tx: event_tx.clone(),
        client_closed_sent: client_closed_sent.clone(),
        finished_normally: false,
    };

    pending_map.lock().unwrap().insert(
        req_id,
        PendingReqChannels {
            upload,
            upgrade,
            head_tx: Some(head_tx),
            stream_tx: None,
            guard: Some(guard),
        },
    );

    if let Some(conn) = &connection {
        conn.dispatched.store(true, Ordering::Release);
    }
    if event_tx
        .send(HostEvent::HttpServer(HttpServerEvent::Request {
            server_id: cfg.server_id,
            connection: connection.clone(),
            streaming,
            req_id,
            method,
            url: full_url,
            headers,
            body,
            _body_permits: body_permits,
            _dispatch_permit: dispatch_permit,
        }))
        .is_err()
    {
        pending_map.lock().unwrap().remove(&req_id);
        return Ok(simple_response(StatusCode::SERVICE_UNAVAILABLE, "Server closed"));
    }

    // Wait for JS handler to send response head (or detect client cancellation if hyper drops future).
    struct CancelBeforeHead {
        req_id: u64,
        pending_map: Arc<Mutex<HashMap<u64, PendingReqChannels>>>,
        event_tx: std::sync::mpsc::Sender<HostEvent>,
        client_closed_sent: Arc<AtomicBool>,
        armed: bool,
    }
    impl Drop for CancelBeforeHead {
        fn drop(&mut self) {
            if self.armed {
                self.pending_map.lock().unwrap().remove(&self.req_id);
                if !self.client_closed_sent.swap(true, Ordering::AcqRel) {
                    let _ = self
                        .event_tx
                        .send(HostEvent::HttpServer(HttpServerEvent::ClientClosed {
                            req_id: self.req_id,
                        }));
                }
            }
        }
    }

    let mut cancel_guard = CancelBeforeHead {
        req_id,
        pending_map: pending_map.clone(),
        event_tx: event_tx.clone(),
        client_closed_sent,
        armed: true,
    };

    let response = if let (Some(source), Some(conn)) = (source, connection) {
        match source.respond(active, incoming, req_id, event_tx, head_rx, conn).await {
            Ok(result) => result,
            Err(status) => return Ok(upload::rejected(status)),
        }
    } else {
        head_rx.await
    };
    match response {
        Ok(out_resp) => {
            cancel_guard.armed = false;
            Ok(build_hyper_response(out_resp))
        }
        Err(_) => {
            cancel_guard.armed = false;
            // @ref LLP 0019.003#5-http-server — dropping a Node response
            // after writeHead can race socket closure. Never synthesize a
            // different response if the head channel closes first.
            if cfg.node_http {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "response aborted",
                ));
            }
            Ok(simple_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Handler failed to produce a response",
            ))
        }
    }
}

// @ref LLP 0019.003#5-http-server — validate before binding. Missing credentials
// may create a server but can never send a connection to the plaintext parser.
fn tls_acceptor(vm: &mut Vm, args: &[Value]) -> Result<tokio_rustls::TlsAcceptor, Value> {
    use rustls_pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
    // Same provider as the HTTPS and raw TLS clients.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| throw_io(vm, "HTTPS protocol configuration failed"))?
        .with_no_client_auth();
    let cert = args.first().copied().unwrap_or(Value::UNDEFINED);
    let key = args.get(1).copied().unwrap_or(Value::UNDEFINED);
    let mut config = if cert.is_undefined() && key.is_undefined() {
        builder.with_cert_resolver(Arc::new(rustls::server::ResolvesServerCertUsingSni::new()))
    } else {
        let chain = CertificateDer::pem_slice_iter(&extract_bytes(vm, cert)?)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| throw_io(vm, "Invalid HTTPS certificate chain"))?;
        let mut bytes = extract_bytes(vm, key)?;
        let private = PrivateKeyDer::from_pem_slice(&bytes);
        bytes.fill(0);
        let private = private.map_err(|_| throw_io(vm, "Invalid HTTPS private key"))?;
        builder.with_single_cert(chain, private)
            .map_err(|_| throw_io(vm, "Invalid or mismatched HTTPS credentials"))?
    };
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(tokio_rustls::TlsAcceptor::from(Arc::new(config)))
}

struct TlsInfo {
    name: Option<String>,
    alpn: bool,
    version: &'static str,
}

// Share one HTTP/1 driver, including its cancellation and resource accounting.
async fn run_server_loop(
    std_listener: BoundListener,
    cfg: Arc<ServerConfig>,
    mut shutdown_rx: oneshot::Receiver<bool>,
    event_tx: std::sync::mpsc::Sender<HostEvent>,
    pending_map: Arc<Mutex<HashMap<u64, PendingReqChannels>>>,
) {
    let listener = match std_listener.register() {
        Ok(l) => l,
        Err(_) => {
            let _ = event_tx.send(HostEvent::HttpServer(HttpServerEvent::Stopped {
                server_id: cfg.server_id,
            }));
            return;
        }
    };

    let conn_abort_notify = Arc::new(tokio::sync::Notify::new());
    let force_shutdown = loop {
        tokio::select! {
            res = &mut shutdown_rx => {
                break res.unwrap_or(true);
            }
            accepted = listener.accept() => {
                let stream = match accepted {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                if let Some(s) = stream.tcp() { let _ = s.set_nodelay(true); }
                let permit = match cfg.slots.clone().try_acquire_owned() {
                    Ok(p) => p,
                    Err(_) => {
                        drop(stream);
                        continue;
                    }
                };
                let cfg_c = cfg.clone();
                let tx_c = event_tx.clone();
                let pm_c = pending_map.clone();
                let stopped = conn_abort_notify.clone().notified_owned();
                tokio::task::spawn_local(async move {
                    let Ok(endpoints) = stream.endpoints() else { return };
                    let raw = stream.clone();
                    tokio::pin!(stopped);
                    let (io, tls): (Box<dyn HttpIo>, _) = if let Some(acceptor) = &cfg_c.tls {
                        let stream = tokio::select! {
                            _ = &mut stopped => return,
                            result = tokio::time::timeout(Duration::from_secs(10), acceptor.accept(stream)) => {
                                let Ok(Ok(stream)) = result else { return };
                                stream
                            }
                        };
                        let session = stream.get_ref().1;
                        let info = TlsInfo {
                            name: session.server_name().map(str::to_owned),
                            alpn: session.alpn_protocol() == Some(b"http/1.1"),
                            version: match session.protocol_version() {
                                Some(rustls::ProtocolVersion::TLSv1_3) => "TLSv1.3",
                                Some(rustls::ProtocolVersion::TLSv1_2) => "TLSv1.2",
                                _ => return,
                            },
                        };
                        (Box::new(stream), Some(info))
                    } else {
                        (Box::new(stream), None)
                    };
                    let connection = cfg_c.node_http.then(|| Arc::new(HttpConnection {
                        id: NEXT_CONNECTION_ID.fetch_add(1, Ordering::Relaxed),
                        endpoints,
                        tls,
                        dispatched: AtomicBool::new(false),
                        upgrade: Mutex::new(None),
                        close: tokio::sync::Notify::new(),
                    }));
                    let io = TokioIo::new(io);
                    let mut builder = http1::Builder::new();
                    builder.timer(TokioHttpTimer);
                    if let Some(dur) = cfg_c.idle_timeout {
                        builder.header_read_timeout(dur);
                    } else {
                        builder.header_read_timeout(None);
                    }
                    let cfg_svc = cfg_c.clone();
                    let tx_svc = tx_c.clone();
                    let pm_svc = pm_c.clone();
                    let conn_svc = connection.clone();
                    let svc = service_fn(move |req| {
                        handle_hyper_request(req, cfg_svc.clone(), conn_svc.clone(), tx_svc.clone(), pm_svc.clone())
                    });
                    let mut conn = builder.serve_connection(io, svc);
                    tokio::select! {
                        _ = &mut conn => {}
                        _ = async {
                            if let Some(c) = &connection {
                                c.close.notified().await;
                            } else {
                                std::future::pending::<()>().await;
                            }
                        } => {
                            // No response has been submitted. Hand over all bytes Hyper
                            // read beyond the request before starting a raw socket read.
                            if let Some(c) = &connection
                                && let Some(sender) = c.upgrade.lock().unwrap().take()
                            {
                                let parts = conn.into_parts();
                                let _ = sender.send(Upgrade {
                                    io: parts.io.into_inner(),
                                    stream: raw,
                                    head: parts.read_buf.to_vec(),
                                    slot: permit,
                                });
                                return;
                            }
                        }
                        _ = &mut stopped => {
                            Pin::new(&mut conn).graceful_shutdown();
                        }
                    }
                    // A rejected request never creates a JS socket or queues a close event.
                    if let Some(c) = connection && c.dispatched.load(Ordering::Acquire) {
                        let _ = tx_c.send(HostEvent::HttpServer(HttpServerEvent::ConnectionClosed {
                            id: c.id,
                        }));
                    }
                });
            }
        }
    };

    drop(listener);
    if force_shutdown {
        conn_abort_notify.notify_waiters();
        // Also drop any pending request channels belonging to this server.
        let mut pm = pending_map.lock().unwrap();
        pm.retain(|_, ch| {
            ch.guard
                .as_ref()
                .is_none_or(|g| g.server_id != cfg.server_id)
        });
    } else {
        // Graceful stop: wait until all in-flight requests have flushed to the socket.
        let drain_wait = async {
            loop {
                let notified = cfg.drain_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if cfg.in_flight_reqs.load(Ordering::Acquire) == 0 {
                    break;
                }
                notified.await;
            }
        };
        let timeout = cfg.idle_timeout.unwrap_or(Duration::from_secs(30));
        let _ = tokio::time::timeout(timeout, drain_wait).await;
        conn_abort_notify.notify_waiters();
    }

    let _ = event_tx.send(HostEvent::HttpServer(HttpServerEvent::Stopped {
        server_id: cfg.server_id,
    }));
}

pub fn dispatch_http_server(vm: &mut Vm, args: &[Value], op: u16) -> Result<Value, Value> {
    match op {
        OP_HTTPS_CHECK => tls_acceptor(vm, args).map(|_| Value::UNDEFINED),
        OP_HTTP_SRV_CONNECTIONS => {
            let id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
            let count = EVENT_LOOP.with(|el| el.borrow().http_servers.get(&id)
                .map_or(0, |ctrl| ctrl.capacity - ctrl.slots.available_permits()));
            Ok(Value::from_f64(count as f64))
        }
        OP_HTTP_SRV_READ => {
            let id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
            let pending = shared_pending_map();
            if let Some(reader) = pending.lock().unwrap().get(&id).and_then(|p| p.upload.as_ref()) {
                reader.pull();
            }
            Ok(Value::UNDEFINED)
        }
        OP_HTTP_SRV_UPGRADE => {
            let req_id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
            let pending = shared_pending_map();
            let mut map = pending.lock().unwrap();
            let Some(p) = map.get_mut(&req_id).filter(|p| p.head_tx.is_some()) else {
                return Ok(Value::UNDEFINED);
            };
            let Some(c) = p.upgrade.as_ref().cloned() else { return Ok(Value::UNDEFINED) };
            if p.upload.as_ref().is_some_and(|u| u.handoff.is_some()) {
                return Ok(Value::UNDEFINED);
            }
            let (id, send) = tcp_ops::upgrade();
            if let Some(reader) = &mut p.upload {
                reader.handoff = Some(send);
            } else {
                p.upgrade = None;
                p.handoff(&c, send);
            }
            Ok(Value::from_f64(id as f64))
        }
        OP_HTTP_SRV_CLOSE_CONNECTION => {
            let id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
            HTTP_CONNECTIONS.with(|m| {
                if let Some(connection) = m.borrow().get(&id) {
                    connection.close.notify_one();
                }
            });
            Ok(Value::UNDEFINED)
        }
        OP_HTTP_SRV_LISTEN => {
            let tls = if args.get(8).and_then(|v| v.as_bool()) == Some(true) {
                Some(tls_acceptor(vm, &args[9..])?)
            } else {
                None
            };
            let hostname = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            let port = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0) as u16;
            let idle_secs = args.get(2).and_then(|v| v.as_f64()).unwrap_or(30.0);
            let max_body = args
                .get(3)
                .and_then(|v| v.as_f64())
                .unwrap_or((4 * 1024 * 1024) as f64) as usize;
            let max_conns = args.get(4).and_then(|v| v.as_f64()).unwrap_or(64.0) as usize;
            let allowed_hosts = read_opt_string_vec(vm, args.get(5).copied().unwrap_or(Value::NULL))?;
            let allowed_origins =
                read_opt_string_vec(vm, args.get(6).copied().unwrap_or(Value::NULL))?;

            let node_http = args.get(7).and_then(|v| v.as_bool()).unwrap_or(false);
            let (std_listener, bound_addr, path) = if let Some(v) = args.get(11).filter(|v| v.is_string()) {
                if !node_http || super::EMBEDDED_CONFIG.with(|c| c.borrow().is_some()) {
                    return Err(throw_io(vm, "Local socket paths require standalone Node networking"));
                }
                let path = to_string_val(vm, *v)?;
                let backlog = args.get(12).and_then(|v| v.as_f64()).unwrap_or(511.0) as i32;
                let mode = args.get(13).and_then(|v| v.as_f64()).unwrap_or(0.0) as u32;
                let (listener, guard) = tcp_ops::bind_path(&path, backlog, mode)
                    .map_err(|e| tcp_ops::error_value(vm, "listen", &e))?;
                (listener, None, Some(guard))
            } else {
                let bind_host = if hostname.eq_ignore_ascii_case("localhost") {
                    "127.0.0.1"
                } else {
                    hostname.as_str()
                };
                let addr: SocketAddr = if let Ok(ip) = bind_host.parse::<IpAddr>() {
                    SocketAddr::new(ip, port)
                } else {
                    (bind_host, port)
                        .to_socket_addrs()
                        .map_err(|e| throw_errno(vm, &e, "listen", Some(&hostname)))?
                        .next()
                        .ok_or_else(|| {
                            throw_io(vm, &format!("Ibex.serve: failed to resolve hostname {hostname:?}"))
                        })?
                };

                let std_listener = StdTcpListener::bind(addr)
                    .map_err(|e| throw_errno(vm, &e, "listen", Some(&format!("{hostname}:{port}"))))?;
                std_listener
                    .set_nonblocking(true)
                    .map_err(|e| throw_errno(vm, &e, "listen", None))?;
                let bound_addr = std_listener
                    .local_addr()
                    .map_err(|e| throw_errno(vm, &e, "listen", None))?;
                (BoundListener::Tcp(std_listener), Some(bound_addr), None)
            };

            let server_id = NEXT_SERVER_ID.fetch_add(1, Ordering::Relaxed);
            let capacity = max_conns.clamp(1, 1024);
            let slots = Arc::new(Semaphore::new(capacity));
            let (shutdown_tx, shutdown_rx) = oneshot::channel::<bool>();
            let event_tx = EVENT_LOOP.with(|el| {
                let mut el = el.borrow_mut();
                el.http_servers.insert(
                    server_id,
                    HttpServerControl {
                        refed: true,
                        shutdown_tx: Some(shutdown_tx),
                        stop_promise: None,
                        path,
                        capacity,
                        slots: slots.clone(),
                    },
                );
                el.sender()
            });

            let idle_timeout = if idle_secs > 0.0 {
                Some(Duration::from_secs_f64(idle_secs.clamp(0.1, 300.0)))
            } else {
                None
            };
            let cfg = Arc::new(ServerConfig {
                node_http,
                tls,
                server_id,
                bound_addr,
                is_loopback: bound_addr.is_none_or(|addr| is_loopback_ip(addr.ip())),
                idle_timeout,
                max_body_bytes: max_body.min(64 * 1024 * 1024),
                slots,
                allowed_hosts,
                allowed_origins,
                body_budget: Arc::new(Semaphore::new(MAX_GLOBAL_BODY_PERMITS)),
                dispatch_budget: Arc::new(Semaphore::new(MAX_PENDING_DISPATCH)),
                in_flight_reqs: Arc::new(AtomicUsize::new(0)),
                drain_notify: Arc::new(tokio::sync::Notify::new()),
            });
            let pending_map = shared_pending_map();
            net_runtime_spawn(async move {
                run_server_loop(std_listener, cfg, shutdown_rx, event_tx, pending_map).await;
            });

            let obj = alloc_object_with_proto(vm, vm.roots.intrinsics.object_proto, 4)
                .map_err(|_| throw_io(vm, "OOM"))?;
            let r_o = vm.push_root(Value::from_object(obj));
            let res = (|| -> Result<(), Value> {
                set_prop(vm, r_o, "id", Value::from_f64(server_id as f64))?;
                if let Some(addr) = bound_addr {
                    let h_s = alloc_str_val(vm, &format_bound_host(addr.ip()))?;
                    set_prop(vm, r_o, "hostname", h_s)?;
                    set_prop(vm, r_o, "port", Value::from_f64(addr.port() as f64))?;
                }
                Ok(())
            })();
            let out = vm.root_at(r_o);
            vm.pop_roots(r_o);
            res?;
            Ok(out)
        }
        OP_HTTP_SRV_STOP => {
            let server_id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
            let force = args.get(1).and_then(|v| v.as_bool()).unwrap_or(false);
            let exists = EVENT_LOOP.with(|el| el.borrow().http_servers.contains_key(&server_id));
            if !exists {
                return Ok(Value::UNDEFINED);
            }
            let (p_val, hp) = vm
                .create_host_promise(0)
                .map_err(|_| throw_io(vm, "OOM creating stop promise"))?;
            EVENT_LOOP.with(|el| {
                if let Some(ctrl) = el.borrow_mut().http_servers.get_mut(&server_id) {
                    ctrl.stop_promise = Some(hp);
                    ctrl.trigger_shutdown(force);
                }
            });
            Ok(p_val)
        }
        OP_HTTP_SRV_SET_REF => {
            let server_id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
            let refed = args.get(1).and_then(|v| v.as_bool()).unwrap_or(true);
            EVENT_LOOP.with(|el| {
                if let Some(ctrl) = el.borrow_mut().http_servers.get_mut(&server_id) {
                    ctrl.refed = refed;
                }
            });
            Ok(Value::UNDEFINED)
        }
        OP_HTTP_SRV_RESPOND_FULL => {
            let req_id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
            let status_u16 = args.get(1).and_then(|v| v.as_f64()).unwrap_or(200.0) as u16;
            let status = StatusCode::from_u16(status_u16).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            let headers = read_header_pairs(vm, args.get(3).copied().unwrap_or(Value::UNDEFINED))?;
            let body_arg = args.get(4).copied().unwrap_or(Value::NULL);
            let body_bytes = if body_arg.is_null() || body_arg.is_undefined() {
                Bytes::new()
            } else {
                Bytes::from(extract_bytes(vm, body_arg)?)
            };
            let entry = shared_pending_map().lock().unwrap().remove(&req_id);
            if let Some(mut ch) = entry
                && let Some(tx) = ch.head_tx.take()
            {
                let _ = tx.send(OutboundResponse {
                    status,
                    headers,
                    body: OutboundBody::Full(body_bytes),
                    done_guard: ch.guard.take(),
                });
                return Ok(Value::TRUE);
            }
            Ok(Value::FALSE)
        }
        OP_HTTP_SRV_RESP_HEAD => {
            let req_id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
            let status_u16 = args.get(1).and_then(|v| v.as_f64()).unwrap_or(200.0) as u16;
            let status = StatusCode::from_u16(status_u16).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            let headers = read_header_pairs(vm, args.get(3).copied().unwrap_or(Value::UNDEFINED))?;
            let (stream_tx, stream_rx) = tokio_mpsc::channel::<StreamFrame>(OUTBOUND_CHUNK_CHANNEL_CAP);
            // @ref LLP 0019.003#5-http-server — queue the first write
            // before waking Hyper. It occupies one normal channel slot.
            if let Some(&chunk) = args.get(5).filter(|v| !v.is_undefined()) {
                let frame = StreamFrame::Chunk(Bytes::from(extract_bytes(vm, chunk)?));
                if stream_tx.try_send(frame).is_err() {
                    return Ok(Value::FALSE);
                }
            }
            let shared = shared_pending_map();
            let mut map = shared.lock().unwrap();
            if let Some(ch) = map.get_mut(&req_id)
                && let Some(head_tx) = ch.head_tx.take()
            {
                let remaining = if args.get(4).and_then(|v| v.as_bool()) == Some(false) {
                    Some(0)
                } else {
                    headers.iter()
                        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                        .and_then(|(_, value)| value.trim().parse::<u64>().ok())
                };
                let mut guard = ch.guard.take();
                if remaining == Some(0) && let Some(g) = &mut guard {
                    g.finished_normally = true;
                }
                if args.get(6).and_then(|v| v.as_bool()) == Some(true) {
                    drop(stream_tx);
                } else {
                    ch.stream_tx = Some(stream_tx);
                }
                let ok = head_tx
                    .send(OutboundResponse {
                        status,
                        headers,
                        body: OutboundBody::Stream(StreamingRespBody {
                            rx: stream_rx,
                            done_guard: guard,
                            remaining,
                            ended: false,
                        }),
                        done_guard: None,
                    })
                    .is_ok();
                if !ok {
                    map.remove(&req_id);
                }
                return Ok(Value::from_bool(ok));
            }
            Ok(Value::FALSE)
        }
        OP_HTTP_SRV_RESP_CHUNK => {
            let req_id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
            let chunk_bytes = Bytes::from(extract_bytes(
                vm,
                args.get(1).copied().unwrap_or(Value::UNDEFINED),
            )?);
            let tx_opt = shared_pending_map()
                .lock()
                .unwrap()
                .get(&req_id)
                .and_then(|ch| ch.stream_tx.clone());
            let Some(tx) = tx_opt else {
                return Ok(Value::FALSE);
            };
            match tx.try_send(StreamFrame::Chunk(chunk_bytes)) {
                Ok(()) => Ok(Value::TRUE),
                Err(tokio_mpsc::error::TrySendError::Closed(_)) => {
                    shared_pending_map().lock().unwrap().remove(&req_id);
                    Ok(Value::FALSE)
                }
                Err(tokio_mpsc::error::TrySendError::Full(frame)) => {
                    let (p_val, hp) = vm
                        .create_host_promise(0)
                        .map_err(|_| throw_io(vm, "OOM creating backpressure promise"))?;
                    let promise_id = NEXT_PROMISE_ID.fetch_add(1, Ordering::Relaxed);
                    PENDING_CHUNK_PROMISES.with(|m| m.borrow_mut().insert(promise_id, hp));
                    let event_tx = EVENT_LOOP.with(|el| el.borrow().sender());
                    net_runtime_spawn(async move {
                        let ok = match tx.reserve_owned().await {
                            Ok(permit) => {
                                permit.send(frame);
                                true
                            }
                            Err(_) => false,
                        };
                        let _ = event_tx.send(HostEvent::HttpServer(HttpServerEvent::ChunkAck {
                            promise_id,
                            ok,
                        }));
                    });
                    Ok(p_val)
                }
            }
        }
        OP_HTTP_SRV_RESP_END => {
            let req_id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
            // Finish the outgoing stream now. Its request can still be
            // streaming and needs its read handle through the final frame.
            let pending = shared_pending_map();
            let mut map = pending.lock().unwrap();
            if let Some(p) = map.get_mut(&req_id) {
                p.stream_tx = None;
                if p.upload.is_none() {
                    map.remove(&req_id);
                }
            }
            Ok(Value::UNDEFINED)
        }
        OP_HTTP_SRV_RESP_ABORT => {
            let req_id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
            if let Some(ch) = shared_pending_map().lock().unwrap().remove(&req_id)
                && let Some(tx) = ch.stream_tx
            {
                let _ = tx.try_send(StreamFrame::Abort);
            }
            Ok(Value::UNDEFINED)
        }
        OP_HTTP_SRV_MAKE_REQUEST => {
            let method = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            let url = to_string_val(vm, args.get(1).copied().unwrap_or(Value::UNDEFINED))?;
            let headers = read_header_pairs(vm, args.get(2).copied().unwrap_or(Value::UNDEFINED))?;
            let body_arg = args.get(3).copied().unwrap_or(Value::NULL);
            let body = if body_arg.is_null() || body_arg.is_undefined() {
                None
            } else {
                Some(extract_bytes(vm, body_arg)?)
            };
            let sig = args.get(4).copied().unwrap_or(Value::UNDEFINED);
            make_server_request(vm, &method, &url, &headers, body, sig)
                .map_err(|e| throw_io(vm, &format!("failed to construct Request: {e}")))
        }
        OP_HTTP_SRV_TAKE_RESPONSE => {
            let resp = args.first().copied().unwrap_or(Value::UNDEFINED);
            take_server_response(vm, resp)
        }
        _ => Ok(Value::UNDEFINED),
    }
}

/// Apply one `HttpServerEvent` on the single-threaded VM `EventLoop`.
pub fn handle_http_server_event(
    vm: &mut Vm,
    server_handle_root: Option<usize>,
    ev: HttpServerEvent,
) -> Result<(), VmError> {
    match ev {
        HttpServerEvent::Request {
            server_id,
            connection,
            req_id,
            method,
            url,
            headers,
            body,
            streaming,
            _body_permits,
            _dispatch_permit,
        } => {
            EVENT_LOOP.with(|el| el.borrow_mut().in_flight_http_requests += 1);
            let Some(root_idx) = server_handle_root else {
                shared_pending_map().lock().unwrap().remove(&req_id);
                return Ok(());
            };
            let mut scope = vm.root_scope();
            let connection_id = connection.as_ref().map_or(0, |c| c.id);
            let endpoints = if let Some(c) = connection
                && HTTP_CONNECTIONS.with(|m| m.borrow_mut().insert(c.id, c.clone()).is_none())
            {
                let addresses = if let Some((local, peer)) = c.endpoints {
                    let a = scope.vm().alloc_str(&local.ip().to_string()).map_err(|_| VmError::OutOfMemory)?;
                    let a = scope.root(Value::from_string(a));
                    let b = scope.vm().alloc_str(&peer.ip().to_string()).map_err(|_| VmError::OutOfMemory)?;
                    Some((a, local.port(), scope.root(Value::from_string(b)), peer.port()))
                } else {
                    None
                };
                let tls = if let Some(info) = &c.tls {
                    let name = if let Some(name) = &info.name {
                        let s = scope.vm().alloc_str(name).map_err(|_| VmError::OutOfMemory)?;
                        Value::from_string(s)
                    } else {
                        Value::FALSE
                    };
                    let name = scope.root(name);
                    let version = scope.vm().alloc_str(info.version).map_err(|_| VmError::OutOfMemory)?;
                    Some((name, info.alpn, scope.root(Value::from_string(version))))
                } else {
                    None
                };
                Some((addresses, tls))
            } else {
                None
            };
            let m_s = scope
                .vm()
                .alloc_str(&method)
                .map_err(|_| VmError::OutOfMemory)?;
            let h_m = scope.root(Value::from_string(m_s));
            let u_s = scope.vm().alloc_str(&url).map_err(|_| VmError::OutOfMemory)?;
            let h_u = scope.root(Value::from_string(u_s));
            let hdr_arr = alloc_array(scope.vm(), headers.len(), ElementsKind::PackedValues)
                .map_err(|_| VmError::OutOfMemory)?;
            let h_hdrs = scope.root(Value::from_object(hdr_arr));
            for (k, v) in &headers {
                let pair = alloc_array(scope.vm(), 2, ElementsKind::PackedValues)
                    .map_err(|_| VmError::OutOfMemory)?;
                let h_pair = scope.root(Value::from_object(pair));
                let ks = scope.vm().alloc_str(k).map_err(|_| VmError::OutOfMemory)?;
                let pp = scope.get_ptr(h_pair);
                let _ = array_push(scope.vm(), pp, Value::from_string(ks));
                let vs = scope.vm().alloc_str(v).map_err(|_| VmError::OutOfMemory)?;
                let pp = scope.get_ptr(h_pair);
                let _ = array_push(scope.vm(), pp, Value::from_string(vs));
                let pv = scope.get(h_pair);
                let hp = scope.get_ptr(h_hdrs);
                let _ = array_push(scope.vm(), hp, pv);
            }
            let body_v = match body {
                None if streaming => Value::UNDEFINED,
                Some(b) => super::alloc_u8_array(scope.vm(), b).map_err(|_| VmError::OutOfMemory)?,
                None => Value::NULL,
            };
            let h_body = scope.root(body_v);
            // Release Rust-side body & dispatch permits as soon as bytes are handed into JS!
            drop(_body_permits);
            drop(_dispatch_permit);

            let srv_obj = scope.vm_ref().root_at(root_idx);
            let a_fn = scope.vm().roots.atoms.intern("onHttpRequest");
            let fn_val = get_prop_by_atom(scope.vm(), srv_obj, a_fn);
            if fn_val.is_object() {
                let mut args = [
                    Value::from_f64(server_id as f64),
                    Value::from_f64(req_id as f64),
                    scope.get(h_m),
                    scope.get(h_u),
                    scope.get(h_hdrs),
                    scope.get(h_body),
                    Value::from_f64(connection_id as f64),
                    Value::UNDEFINED,
                    Value::UNDEFINED,
                    Value::UNDEFINED,
                    Value::UNDEFINED,
                    Value::UNDEFINED,
                    Value::UNDEFINED,
                    Value::UNDEFINED,
                ];
                if let Some((addresses, tls)) = endpoints {
                    if let Some((local, local_port, peer, peer_port)) = addresses {
                        args[7] = scope.get(local);
                        args[8] = Value::from_f64(local_port as f64);
                        args[9] = scope.get(peer);
                        args[10] = Value::from_f64(peer_port as f64);
                    }
                    if let Some((name, alpn, version)) = tls {
                        args[11] = scope.get(name);
                        args[12] = Value::from_bool(alpn);
                        args[13] = scope.get(version);
                    }
                }
                let _ = scope.vm().call_value(fn_val, Value::UNDEFINED, &args);
            }
        }
        HttpServerEvent::Upload { id, part } => {
            if let Some(root) = server_handle_root {
                upload::deliver(vm, root, id, part)?;
            }
        }
        HttpServerEvent::ChunkAck { promise_id, ok } => {
            let hp = PENDING_CHUNK_PROMISES.with(|m| m.borrow_mut().remove(&promise_id));
            if let Some(hp) = hp {
                let _ = vm.resolve_host_promise(&hp, Value::from_bool(ok));
            }
        }
        HttpServerEvent::ClientClosed { req_id } => {
            shared_pending_map().lock().unwrap().remove(&req_id);
            if let Some(root_idx) = server_handle_root {
                let srv_obj = vm.root_at(root_idx);
                let a_fn = vm.roots.atoms.intern("onHttpClientClosed");
                let fn_val = get_prop_by_atom(vm, srv_obj, a_fn);
                if fn_val.is_object() {
                    let _ =
                        vm.call_value(fn_val, Value::UNDEFINED, &[Value::from_f64(req_id as f64)]);
                }
            }
        }
        HttpServerEvent::ConnectionClosed { id } => {
            HTTP_CONNECTIONS.with(|m| m.borrow_mut().remove(&id));
            if let Some(root_idx) = server_handle_root {
                let srv_obj = vm.root_at(root_idx);
                let key = vm.roots.atoms.intern("onHttpConnectionClosed");
                let callback = get_prop_by_atom(vm, srv_obj, key);
                if callback.is_object() {
                    let _ =
                        vm.call_value(callback, Value::UNDEFINED, &[Value::from_f64(id as f64)]);
                }
            }
        }
        HttpServerEvent::ResponseFlushed {
            server_id: _,
            req_id: _,
        } => {
            EVENT_LOOP.with(|el| {
                let mut el = el.borrow_mut();
                el.in_flight_http_requests = el.in_flight_http_requests.saturating_sub(1);
            });
        }
        HttpServerEvent::Stopped { server_id } => {
            let hp_opt = EVENT_LOOP.with(|el| {
                el.borrow_mut()
                    .http_servers
                    .remove(&server_id)
                    .and_then(|c| c.stop_promise)
            });
            if let Some(hp) = hp_opt {
                let _ = vm.resolve_host_promise(&hp, Value::UNDEFINED);
            }
        }
    }
    Ok(())
}
