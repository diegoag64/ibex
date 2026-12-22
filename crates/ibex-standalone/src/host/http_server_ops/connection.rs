//! @ref LLP 0019.003#5-http-server — a socket exists before the first
//! header. Keep the read deadline separate from application inactivity.
use super::*;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::sync::watch;
use tokio::time::Instant;

// @ref LLP 0019.003#54-http2-server — plaintext listeners expect a
// preface. TLS listeners use ALPN and may explicitly allow HTTP/1.1.
pub(super) struct Http2 {
    allow_http1: bool,
    settings: Vec<u8>,
    session_bytes: usize,
}

impl Http2 {
    pub(super) fn options(vm: &mut Vm, args: &[Value]) -> Result<Option<Self>, Value> {
        if args.get(7).and_then(|v| v.as_bool()) != Some(true)
            || !args.get(24).is_some_and(|v| v.is_object())
        {
            return Ok(None);
        }
        Ok(Some(Self {
            settings: extract_bytes(vm, args[24])?,
            session_bytes: (args.get(26).and_then(|v| v.as_f64()).unwrap_or(10.0) * 1_000_000.0)
                .clamp(1_000_000.0, u32::MAX as f64) as usize,
            allow_http1: args.get(25).and_then(|v| v.as_bool()) == Some(true),
        }))
    }
    pub(super) fn alpn(&self) -> Vec<Vec<u8>> {
        let mut protocols = vec![b"h2".to_vec()];
        if self.allow_http1 {
            protocols.push(b"http/1.1".to_vec());
        }
        protocols
    }
}

pub(super) fn count(args: &[Value]) -> Result<Value, Value> {
    let id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
    let count = EVENT_LOOP.with(|el| el.borrow().http_servers.get(&id)
        .map_or(0, |ctrl| ctrl.capacity - ctrl.slots.available_permits()));
    Ok(Value::from_f64(count as f64))
}

pub(super) fn bytes_read(args: &[Value]) -> Result<Value, Value> {
    let id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
    let n = HTTP_CONNECTIONS.with_borrow(|m| {
        m.get(&id).map_or(0, |c| c.bytes_read.load(Ordering::Relaxed))
    });
    Ok(Value::from_f64(n as f64))
}

pub(super) fn options(args: &[Value]) -> Result<Value, Value> {
    let id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
    let stream = HTTP_CONNECTIONS.with_borrow(|m| m.get(&id)?.tcp.upgrade());
    if let Some(stream) = stream {
        let _ = tcp_ops::socket_options(&stream, args);
    }
    Ok(Value::UNDEFINED)
}

pub(super) struct SocketOptions {
    adopted: bool,
    no_delay: bool,
    keep_alive: bool,
    initial_delay: u64,
}

impl SocketOptions {
    pub(super) fn new(args: &[Value], node: bool) -> Self {
        Self {
            adopted: node && args.get(22).and_then(|v| v.as_f64()).is_some_and(|n| n > 0.0),
            no_delay: !node || args.get(17).and_then(|v| v.as_bool()) != Some(false),
            keep_alive: node && args.get(18).and_then(|v| v.as_bool()) == Some(true),
            initial_delay: args.get(19).and_then(|v| v.as_f64()).unwrap_or(0.0) as u64 / 1000,
        }
    }

    pub(super) fn apply(&self, socket: &tokio::net::TcpStream) {
        let _ = socket.set_nodelay(self.no_delay);
        if self.keep_alive {
            let _ = tcp_ops::keep_alive(socket, self.initial_delay, 1, 10);
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Limits {
    headers: Duration,
    request: Duration,
    interval: Duration,
    epoch: Instant,
}

impl Limits {
    pub(super) fn new(args: &[Value]) -> Self {
        let millis = |i: usize| {
            Duration::from_millis(args.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0) as u64)
        };
        Self {
            headers: millis(14),
            request: millis(15),
            interval: millis(16),
            epoch: Instant::now(),
        }
    }

    fn deadline(self, state: State) -> Option<Instant> {
        let timeout = match state.phase {
            Phase::New | Phase::Headers if !self.headers.is_zero() => self.headers,
            Phase::New | Phase::Headers | Phase::Upload => self.request,
            _ => return None,
        };
        if timeout.is_zero() {
            return None;
        }
        let end = state.start.checked_add(timeout)?;
        // Check on the first listener interval at or after this deadline.
        // No periodic work is needed for idle or completed requests.
        let step = self.interval.as_millis().max(1);
        let elapsed = end.duration_since(self.epoch).as_millis();
        let ms = elapsed.div_ceil(step) * step;
        self.epoch
            .checked_add(Duration::from_millis(ms.try_into().ok()?))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    New,
    Headers,
    Upload,
    Responding,
    Idle,
}

#[derive(Clone, Copy)]
pub(super) struct State {
    phase: Phase,
    active: usize,
    draining: bool,
    start: Instant,
    id: u64,
    committed: bool,
    read_ahead: Option<Instant>,
    upload_eof: bool,
    release_reader: bool,
}

impl State {
    fn new() -> Self {
        Self {
            phase: Phase::New,
            active: 0,
            draining: false,
            start: Instant::now(),
            id: 0,
            committed: false,
            read_ahead: None,
            upload_eof: false,
            release_reader: false,
        }
    }
    fn idle(self) -> bool {
        self.active == 0 && matches!(self.phase, Phase::New | Phase::Idle)
    }
}

impl HttpConnection {
    // @ref LLP 0019.003#5-http-server — wake the same task that owns
    // Hyper's response writer. Keep the abort notification independent.
    pub(super) fn drain(&self) {
        self.state.send_modify(|s| s.draining = true);
    }

    pub(super) fn idle(&self) -> bool {
        self.state.borrow().idle()
    }

    pub(super) fn upload_complete(&self) -> bool {
        matches!(self.state.borrow().phase, Phase::Responding | Phase::Idle)
    }

    pub(super) fn mark_exhausted(&self) {
        // Never read another request from a transport with a pending body.
        if self.state.borrow().phase == Phase::Responding {
            self.exhausted.store(true, Ordering::Release);
        }
    }

    fn read(&self, partial: bool) {
        self.state.send_if_modified(|s| {
            if s.phase == Phase::Upload {
                return false;
            }
            // A successful bodyless dispatch confirms a complete head.
            // If the read ended mid-line, Hyper also buffered the start
            // of the next one. Remember its time without copying headers.
            s.read_ahead = partial.then(Instant::now);
            if !s.idle() {
                return false;
            }
            if s.phase == Phase::Idle {
                s.start = Instant::now();
            }
            s.phase = Phase::Headers;
            true
        });
    }

    pub(super) fn begin(self: &Arc<Self>, id: u64, upload: bool) -> Exchange {
        if !upload && let Some(replay) = &self.replay {
            replay.received();
        }
        self.state.send_modify(|s| {
            // Hyper may already have the next request in its read buffer.
            if s.phase != Phase::Headers {
                s.start = Instant::now();
            }
            s.phase = if upload {
                s.read_ahead = None;
                Phase::Upload
            } else {
                Phase::Responding
            };
            s.id = id;
            s.active += 1;
            s.committed = false;
        });
        Exchange(self.clone(), id)
    }

    // @ref LLP 0019.003#5-http-server — the connection can finish reading
    // before the upload task sees Hyper's final frame. Publish peer EOF
    // after that frame, or let the reader report a short body.
    pub(super) fn defer_upload_eof(&self) -> bool {
        self.state.send_if_modified(|s| {
            if s.phase != Phase::Upload {
                return false;
            }
            s.upload_eof = true;
            true
        })
    }

    pub(super) async fn upload_eof(&self, id: u64) {
        let mut events = self.state.subscribe();
        let _ = events.wait_for(|s| s.id == id && s.upload_eof).await;
    }

    // Only a detached upload can outlive its Hyper service future.
    // Its reader has already requested another frame on this connection.
    pub(super) fn release_reader(&self, id: u64) -> bool {
        self.state.send_if_modified(|s| {
            if s.id != id || !s.committed || !s.upload_eof || s.phase != Phase::Upload {
                return false;
            }
            s.release_reader = true;
            true
        })
    }

    pub(super) fn received(&self, id: u64, tx: &std::sync::mpsc::Sender<HostEvent>) {
        if let Some(replay) = &self.replay {
            replay.received();
        }
        self.state.send_if_modified(|s| {
            if s.id != id || s.phase != Phase::Upload {
                return false;
            }
            s.phase = Phase::Responding;
            if s.upload_eof {
                let _ = tx.send(HostEvent::HttpServer(HttpServerEvent::PeerEnd { id: self.id }));
            }
            true
        });
    }

    pub(super) fn committed(&self, id: u64) {
        self.state.send_if_modified(|s| {
            if s.id != id || s.phase != Phase::Upload {
                return false;
            }
            s.committed = true;
            true
        });
    }

    async fn wait(&self, limits: Limits, mut closing: watch::Receiver<bool>) -> Action {
        let mut events = self.state.subscribe();
        loop {
            let state = *events.borrow_and_update();
            let stopping = *closing.borrow_and_update();
            // Wait until the response bodies have been consumed. Asking
            // Hyper to stop earlier can append Connection: close to the
            // headers that the application already committed.
            if (state.draining && state.active == 0) || (stopping && state.idle()) {
                return Action::Drain;
            }
            if state.release_reader {
                return Action::ReleaseReader;
            }
            let deadline = limits.deadline(state);
            tokio::select! {
                biased;
                _ = events.changed() => {}
                result = closing.changed() => {
                    if result.is_err() { return Action::Close; }
                }
                _ = async {
                    if let Some(end) = deadline {
                        tokio::time::sleep_until(end).await
                    } else {
                        std::future::pending::<()>().await
                    }
                } => return if state.committed { Action::Close } else { Action::Timeout },
            }
        }
    }
}

// Retained until both the response and the upload are finished. An old
// upload may release its last permit after another request has started.
pub(super) struct Exchange(Arc<HttpConnection>, u64);
impl Drop for Exchange {
    fn drop(&mut self) {
        self.0.state.send_if_modified(|s| {
            // A later request may have been rejected while the earlier
            // response is still streaming. The socket stays busy for both.
            s.active -= 1;
            if s.id != self.1 {
                return s.active == 0;
            }
            if let Some(start) = s.read_ahead.take() {
                s.start = start;
                s.phase = Phase::Headers;
            } else {
                s.phase = Phase::Idle;
            }
            true
        });
    }
}

// Only observe an actual read. Idle keep-alive time does not count
// towards the next header deadline. Hyper remains the sole HTTP parser.
struct Tracked {
    blocked_reader: Option<std::task::Waker>,
    pipeline: Arc<Mutex<pipeline::Pipeline>>,
    tail: [u8; 4],
    input: Option<Box<input::Input>>,
    io: Box<dyn HttpIo>,
    connection: Arc<HttpConnection>,
}
impl AsyncRead for Tracked {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let mut pipe = this.pipeline.lock().unwrap();
        if pipe.stopped() || pipe.awaiting_close() {
            return Poll::Pending;
        }
        std::task::ready!(pipe.poll_admission(cx));
        let mut reader = input::Reader {
            io: &mut this.io, input: &mut this.input, bytes_read: &this.connection.bytes_read,
        };
        if pipe.holding() {
            let mut bytes = std::mem::take(&mut pipe.buffered);
            let result = pipe.read(cx, &mut reader, &mut bytes, buf);
            pipe.buffered = bytes;
            if result.is_pending() && !pipe.buffered.is_empty() {
                this.blocked_reader = Some(cx.waker().clone());
            }
            return result;
        }
        this.blocked_reader = None;
        let n = buf.filled().len();
        let result = if pipe.buffered.is_empty() {
            let result = Pin::new(&mut reader).poll_read(cx, buf);
            let bytes = &buf.filled()[n..];
            if bytes.is_empty() && matches!(result, Poll::Ready(Ok(()))) && pipe.end_input() {
                return Poll::Pending;
            }
            let len = pipe.split(bytes, &this.tail);
            if len < bytes.len() {
                pipe.buffered.extend_from_slice(&bytes[len..]);
                buf.set_filled(n + len);
            }
            result
        } else {
            let mut bytes = std::mem::take(&mut pipe.buffered);
            let max = buf.remaining().min(bytes.len());
            let len = pipe.split(&bytes[..max], &this.tail);
            buf.put_slice(&bytes[..len]);
            bytes.drain(..len);
            pipe.buffered = bytes;
            pipe.consumed(len);
            Poll::Ready(Ok(()))
        };
        if pipe.stopped() {
            return Poll::Pending;
        }
        let ahead = !pipe.buffered.is_empty();
        drop(pipe);
        let bytes = &buf.filled()[n..];
        if !bytes.is_empty() {
            // The empty line terminating a head can straddle reads.
            // The suffix hints at timing and field spelling, never framing.
            let take = bytes.len().min(4);
            self.tail.rotate_left(take);
            self.tail[4 - take..].copy_from_slice(&bytes[bytes.len() - take..]);
            let partial = ahead || (self.tail != *b"\r\n\r\n" && !self.tail.ends_with(b"\n\n"));
            self.connection.read(partial);
        }
        result
    }
}
impl AsyncWrite for Tracked {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = &mut *self;
        this.pipeline
            .lock()
            .unwrap()
            .writer
            .poll_write(cx, &mut this.io, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        // @ref LLP 0019.003#5-http-server — Hyper can suspend reads while
        // the response owns the pipeline. Buffered heads need a wakeup
        // when that response finishes, even if no more socket bytes arrive.
        let this = &mut *self;
        let mut pipe = this.pipeline.lock().unwrap();
        if !pipe.holding()
            && let Some(reader) = this.blocked_reader.take()
        {
            reader.wake();
        }
        // Hyper polls flush even while the service waits for the final head.
        std::task::ready!(pipe.writer.poll_information(cx, &mut this.io))?;
        drop(pipe);
        Pin::new(&mut this.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.connection.exhausted.load(Ordering::Acquire) {
            Pin::new(&mut self.io).poll_flush(cx)
        } else {
            Pin::new(&mut self.io).poll_shutdown(cx)
        }
    }
}

enum Action {
    ReleaseReader,
    Exhausted,
    Drain,
    Close,
    Timeout,
}

pub(super) struct Listener {
    pub cfg: Arc<ServerConfig>,
    pub tx: std::sync::mpsc::Sender<HostEvent>,
    pub pending: Arc<Mutex<HashMap<u64, PendingReqChannels>>>,
    pub closing: watch::Receiver<bool>,
}

impl Listener {
    pub(super) async fn serve(
        self,
        stream: tcp_ops::Transport,
        permit: OwnedSemaphorePermit,
        stopped: impl Future<Output = ()>,
        buffered: Vec<u8>,
    ) {
        let Self {
            cfg,
            tx,
            pending,
            mut closing,
        } = self;
        let Ok(endpoints) = stream.endpoints() else {
            return;
        };
        let raw = stream.clone();
        tokio::pin!(stopped);
        let mut h2 = cfg.h2.as_ref();
        let (io, tls): (Box<dyn HttpIo>, _) = if let Some(acceptor) = &cfg.tls {
            let stream = tokio::select! {
                _ = &mut stopped => return,
                _ = closing.changed(), if cfg.node_http => return,
                result = tokio::time::timeout(Duration::from_secs(10), acceptor.accept(stream)) => {
                    let Ok(Ok(stream)) = result else { return };
                    stream
                }
            };
            let session = stream.get_ref().1;
            if let Some(protocol) = h2
                && session.alpn_protocol() != Some(b"h2")
            {
                if !protocol.allow_http1 {
                    return;
                }
                h2 = None;
            }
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

        let mut builder = http1::Builder::new();
        builder
            .timer(TokioHttpTimer)
            .header_read_timeout(cfg.idle_timeout);
        if !cfg.node_http {
            let svc = service_fn(move |req| {
                handle_hyper_request(
                    req,
                    cfg.clone(),
                    None,
                    tx.clone(),
                    pending.clone(),
                    None,
                    None,
                )
            });
            let mut conn = builder.serve_connection(TokioIo::new(io), svc);
            tokio::select! {
                _ = &mut conn => {}
                _ = &mut stopped => Pin::new(&mut conn).graceful_shutdown(),
            }
            return;
        }
        let id = NEXT_CONNECTION_ID.fetch_add(1, Ordering::Relaxed);
        let (mut input, replay) = if h2.is_none() && tls.is_none() {
            let budget = cfg.socket.adopted.then(|| cfg.body_budget.clone());
            let (input, replay) = input::Input::new(id, tx.clone(), budget);
            (Some(input), replay)
        } else {
            (None, None)
        };
        let (ready, accepted) = oneshot::channel();
        let c = Arc::new(HttpConnection {
            bytes_read: AtomicU64::new(0),
            h2: h2.is_some(),
            id,
            replay,
            // @ref LLP 0019.003#5-http-server — pending VM events must
            // never keep the underlying HTTP or TLS connection open.
            tcp: match &raw {
                tcp_ops::Transport::Tcp(s) => Arc::downgrade(s),
                #[cfg(unix)]
                tcp_ops::Transport::Unix(_) => std::sync::Weak::new(),
            },
            endpoints,
            tls,
            exhausted: AtomicBool::new(false),
            state: watch::channel(State::new()).0,
            upgrade: Mutex::new(None),
            close: tokio::sync::Notify::new(),
        });
        let dispatch = tokio::select! {
            _ = &mut stopped => return,
            _ = closing.changed() => return,
            result = cfg.dispatch_budget.clone().acquire_owned() => {
                let Ok(permit) = result else { return };
                permit
            }
        };
        if tx
            .send(HostEvent::HttpServer(HttpServerEvent::Connected {
                server_id: cfg.server_id,
                connection: c.clone(),
                _permit: dispatch,
                ready: h2.is_none().then_some(ready),
            }))
            .is_err()
        {
            return;
        }

        if let Some(protocol) = h2 {
            let driver = crate::host::http2_ops::listener::Driver {
                connection: c.id,
                loopback: cfg.is_loopback,
                tx: tx.clone(),
                dispatch: cfg.dispatch_budget.clone(),
                budget: cfg.body_budget.clone(),
                session_bytes: protocol.session_bytes,
            };
            let drain = async {
                let mut changes = c.state.subscribe();
                tokio::select! {
                    _ = closing.changed() => (),
                    _ = changes.wait_for(|s|s.draining) => (),
                }
            };
            tokio::select! {
                _ = driver.serve(io, &protocol.settings, drain) => (),
                _ = &mut stopped => (),
                _ = c.close.notified() => (),
            }
            let _ = tx.send(HostEvent::HttpServer(HttpServerEvent::ConnectionClosed {
                id: c.id,
            }));
            return;
        }
        // @ref LLP 0019.003#5-http-server — snapshot the parser limits
        // before accepting any HTTP/1 bytes, including an adopted prefix.
        let settings = tokio::select! {
            result = accepted => result.ok(),
            _ = &mut stopped => None,
            _ = c.close.notified() => None,
        };
        let Some((observe, limits)) = settings else {
            let _ = tx.send(HostEvent::HttpServer(HttpServerEvent::ConnectionClosed { id: c.id }));
            return;
        };
        if let Some(input) = &mut input {
            input.observe = observe;
        }
        // Node allows sendDate to vary on every response.
        builder
            .max_headers(limits.count)
            .title_case_headers(true)
            .auto_date_header(false)
            .writev(false);
        let pipeline =
            pipeline::Pipeline::new(cfg.clone(), c.clone(), tx.clone(), pending, buffered, limits);
        let mut io = Tracked {
            io,
            connection: c.clone(),
            pipeline: pipeline.clone(),
            blocked_reader: None,
            tail: [0; 4],
            input,
        };
        loop {
            let svc = service_fn(|req| pipeline::Pipeline::serve(&pipeline, req));
            let mut conn = builder.serve_connection(TokioIo::new(io), svc);
            let action = tokio::select! {
                result = &mut conn => {
                    if result.is_ok() && c.exhausted.swap(false,Ordering::AcqRel) {
                        Action::Exhausted
                    } else { Action::Close }
                },
                _ = &mut stopped => Action::Close,
                _ = c.close.notified() => {
                    // @ref LLP 0019.003#5-http-server — a write and
                    // next-tick destroy can wake this task together.
                    // Give committed bytes one nonblocking chance to
                    // reach the peer. Never wait for another frame.
                    use futures_util::FutureExt;
                    if c.state.borrow().phase == Phase::Responding {
                        let _ = (&mut conn).now_or_never();
                    }
                    Action::Close
                },
                action = c.wait(cfg.limits, closing.clone()) => action,
            };
            if let Some(sender) = c.upgrade.lock().unwrap().take() {
                let parts = conn.into_parts();
                let mut tracked = parts.io.into_inner();
                let mut head = parts.read_buf.to_vec();
                let state = pipeline.lock().unwrap();
                if !state.stopped() {
                    head.extend_from_slice(&state.buffered);
                }
                drop(state);
                if let Some(input) = &mut tracked.input {
                    input.append_head(&mut head);
                }
                // @ref LLP 0019.003#5-http-server — retire the HTTP reader
                // with its final count before TCP can deliver an upgrade.
                let _ = tx.send(HostEvent::HttpServer(HttpServerEvent::ConnectionClosed { id: c.id }));
                let _ = sender.send(Upgrade {
                    io: tracked.io,
                    stream: raw,
                    head,
                    slot: permit,
                });
                return;
            }
            match action {
                Action::Exhausted => {
                    // @ref LLP 0019.003#5-http-server — Hyper finished
                    // sending the last allowed reply with Connection: close.
                    // Feed any read-ahead to the same parser and validation
                    // path for dropRequest, preserving the connection slot.
                    let parts = conn.into_parts();
                    io = parts.io.into_inner();
                    if !parts.read_buf.is_empty() {
                        pipeline
                            .lock()
                            .unwrap()
                            .buffered
                            .splice(..0, parts.read_buf.iter().copied());
                    }
                    continue;
                }
                Action::ReleaseReader => {
                    // @ref LLP 0019.003#5-http-server — Hyper may still
                    // hold the body sender while waiting for a new head.
                    // Release it before closing the socket. The detached
                    // reader must deliver decoded trailers or report abort.
                    let _transport = conn.into_parts();
                    let mut changes = c.state.subscribe();
                    tokio::select! {
                        _ = changes.wait_for(|s| s.phase != Phase::Upload) => (),
                        _ = c.close.notified() => (),
                        _ = &mut stopped => (),
                    }
                }
                Action::Drain => {
                    Pin::new(&mut conn).graceful_shutdown();
                    tokio::select! { _ = &mut stopped => {}, _ = &mut conn => {}, _ = c.close.notified() => {} }
                }
                Action::Timeout => {
                    let mut io = conn.into_parts().io.into_inner().io;
                    let reply = async {
                        io.write_all(b"HTTP/1.1 408 Request Timeout\r\nConnection: close\r\n\r\n")
                            .await?;
                        io.shutdown().await
                    };
                    let _ = tokio::time::timeout(Duration::from_secs(1), reply).await;
                }
                Action::Close => {}
            }
            break;
        }
        let _ = tx.send(HostEvent::HttpServer(HttpServerEvent::ConnectionClosed {
            id: c.id,
        }));
    }
}

// @ref LLP 0019.003#5-http-server — ask after the dispatched handlers
// have run. Hyper must only drain replies that JS has actually ended.
pub(super) fn peer_end(vm: &mut Vm, root: Option<usize>, id: u64) -> Result<(), VmError> {
    let Some(c) = HTTP_CONNECTIONS.with_borrow(|m| m.get(&id).cloned()) else {
        return Ok(());
    };
    let Some(root) = root else {
        c.close.notify_one();
        return Ok(());
    };
    let key = vm.roots.atoms.intern("onHttpPeerEnd");
    let callback = get_prop_by_atom(vm, vm.root_at(root), key);
    let result = vm.call_value(callback, Value::UNDEFINED, &[Value::from_f64(id as f64)]);
    if result == Ok(Value::TRUE) {
        c.drain();
    } else {
        c.close.notify_one();
    }
    result.map(|_| ()).map_err(|exc| VmError::Thrown(vm.format_value(exc)))
}

// @ref LLP 0019.003#5-http-server — IncomingMessage consumes an alternating
// list of raw names and values. Keep the nested pairs for Web Request.
pub(super) fn request_headers(
    vm: &mut Vm,
    headers: Vec<(String, String)>,
    node: bool,
) -> Result<Value, VmError> {
    let mut scope = vm.root_scope();
    let len = if node { 2 * headers.len() } else { headers.len() };
    let array = alloc_array(scope.vm(), len, ElementsKind::PackedValues)
        .map_err(|_| VmError::OutOfMemory)?;
    let all = scope.root(Value::from_object(array));
    for (name, value) in headers {
        let dest = if node {
            all
        } else {
            let pair = alloc_array(scope.vm(), 2, ElementsKind::PackedValues)
                .map_err(|_| VmError::OutOfMemory)?;
            scope.root(Value::from_object(pair))
        };
        for text in [name, value] {
            let string = scope.vm().alloc_str(&text).map_err(|_| VmError::OutOfMemory)?;
            let ptr = scope.get_ptr(dest);
            array_push(scope.vm(), ptr, Value::from_string(string)).map_err(|_| VmError::OutOfMemory)?;
        }
        if !node {
            let pair = scope.get(dest);
            let ptr = scope.get_ptr(all);
            array_push(scope.vm(), ptr, pair).map_err(|_| VmError::OutOfMemory)?;
        }
    }
    Ok(scope.get(all))
}

pub(super) fn closed(vm: &mut Vm, root: Option<usize>, id: u64) {
    let bytes = HTTP_CONNECTIONS.with_borrow_mut(|m| m.remove(&id))
        .map_or(0, |c| c.bytes_read.load(Ordering::Relaxed));
    if let Some(root) = root {
        let obj = vm.root_at(root);
        let key = vm.roots.atoms.intern("onHttpConnectionClosed");
        let callback = get_prop_by_atom(vm, obj, key);
        if callback.is_object() {
            let args = [Value::from_f64(id as f64), Value::from_f64(bytes as f64)];
            let _ = vm.call_value(callback, Value::UNDEFINED, &args);
        }
    }
}

// @ref LLP 0019.003#5-http-server — on a parser error the listener may
// write a custom reply. Transfer the existing transport and permit just
// as for CONNECT. Never feed rejected input back to an HTTP handler.
pub(super) fn parse_error(
    vm: &mut Vm,
    root: Option<usize>,
    id: u64,
    request: u64,
    error: pipeline::ParseError,
) -> Result<(), VmError> {
    let Some(c) = HTTP_CONNECTIONS.with_borrow(|m| m.get(&id).cloned()) else {
        return Ok(());
    };
    let Some(root) = root else {
        c.close.notify_one();
        return Ok(());
    };
    let mut scope = vm.root_scope();
    let packet =
        super::super::alloc_u8_array(scope.vm(), error.packet).map_err(|_| VmError::OutOfMemory)?;
    let packet = scope.root(packet);
    let reason = scope.vm().alloc_str(error.reason).map_err(|_| VmError::OutOfMemory)?;
    let key = scope.vm().roots.atoms.intern("onHttpParseError");
    let obj = scope.vm_ref().root_at(root);
    let callback = get_prop_by_atom(scope.vm(), obj, key);
    let (tcp, sender) = tcp_ops::upgrade();
    let args = [
        Value::from_f64(id as f64),
        Value::from_f64(tcp as f64),
        scope.get(packet),
        Value::from_f64(error.parsed as f64),
        Value::from_string(reason),
        Value::from_f64(request as f64),
    ];
    if scope
        .vm()
        .call_value(callback, Value::UNDEFINED, &args)
        .ok()
        == Some(Value::TRUE)
    {
        *c.upgrade.lock().unwrap() = Some(sender);
        HTTP_CONNECTIONS.with_borrow_mut(|m| m.remove(&id));
        c.close.notify_one();
    } else {
        c.drain();
    }
    Ok(())
}

pub(super) fn deliver(
    vm: &mut Vm,
    root: Option<usize>,
    server_id: u64,
    c: Arc<HttpConnection>,
    ready: Option<oneshot::Sender<(bool, pipeline::HeaderLimits)>>,
) -> Result<(), VmError> {
    let Some(root) = root else {
        c.close.notify_one();
        return Ok(());
    };
    HTTP_CONNECTIONS.with(|m| m.borrow_mut().insert(c.id, c.clone()));
    let mut scope = vm.root_scope();
    let addresses = if let Some((local, peer)) = c.endpoints {
        let a = scope
            .vm()
            .alloc_str(&local.ip().to_string())
            .map_err(|_| VmError::OutOfMemory)?;
        let a = scope.root(Value::from_string(a));
        let b = scope
            .vm()
            .alloc_str(&peer.ip().to_string())
            .map_err(|_| VmError::OutOfMemory)?;
        Some((
            a,
            local.port(),
            scope.root(Value::from_string(b)),
            peer.port(),
        ))
    } else {
        None
    };
    let tls = if let Some(info) = &c.tls {
        let name = if let Some(name) = &info.name {
            let s = scope
                .vm()
                .alloc_str(name)
                .map_err(|_| VmError::OutOfMemory)?;
            Value::from_string(s)
        } else {
            Value::FALSE
        };
        let name = scope.root(name);
        let version = scope
            .vm()
            .alloc_str(info.version)
            .map_err(|_| VmError::OutOfMemory)?;
        Some((name, info.alpn, scope.root(Value::from_string(version))))
    } else {
        None
    };

    let mut args = [Value::UNDEFINED; 10];
    args[9] = Value::from_bool(c.h2);
    args[0] = Value::from_f64(server_id as f64);
    args[1] = Value::from_f64(c.id as f64);
    if let Some((local, local_port, peer, peer_port)) = addresses {
        args[2] = scope.get(local);
        args[3] = Value::from_f64(local_port as f64);
        args[4] = scope.get(peer);
        args[5] = Value::from_f64(peer_port as f64);
    }
    if let Some((name, alpn, version)) = tls {
        args[6] = scope.get(name);
        args[7] = Value::from_bool(alpn);
        args[8] = scope.get(version);
    }

    let obj = scope.vm_ref().root_at(root);
    let key = scope.vm().roots.atoms.intern("onHttpConnection");
    let callback = get_prop_by_atom(scope.vm(), obj, key);
    if callback.is_object() {
        let result = scope
            .vm()
            .call_value(callback, Value::UNDEFINED, &args)
            .map_err(|err| VmError::Thrown(scope.vm().format_value(err)))?;
        if let Some(ready) = ready && !result.is_null() {
            let mut limits = pipeline::HeaderLimits::default();
            let observe = if result.is_object() {
                let object = scope.root(result);
                let mut field = |name: &str| {
                    let key = scope.vm().roots.atoms.intern(name);
                    let value = scope.get(object);
                    get_prop_by_atom(scope.vm(), value, key)
                };
                let count = field("count").as_f64().unwrap_or(1000.0) as usize;
                let size = field("size").as_f64().unwrap_or(16384.0) as usize;
                limits = pipeline::HeaderLimits::new(count, size);
                field("observe")
            } else {
                result
            };
            let _ = ready.send((observe.as_bool() == Some(true), limits));
        }
    }
    Ok(())
}
