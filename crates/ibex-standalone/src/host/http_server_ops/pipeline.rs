//! @ref LLP 0019.003#5-http-server — bounded HTTP/1 read-ahead. A handler
//! can wait for a later request before starting its response. Hyper asks
//! for one response at a time, so retain the original bytes for its writer
//! and only dispatch complete, independently parsed bodyless requests.
use super::*;
use std::collections::VecDeque;
use std::future::pending;
use std::task::ready;
use tokio::io::{AsyncRead, ReadBuf};

const MAX_BYTES: usize = 32 * 1024;
const MAX_REQUESTS: usize = 16;
type Request = hyper::Request<Incoming>;
type Reply = io::Result<hyper::Response<HyperRespBody>>;
type Handler = Pin<Box<dyn Future<Output = Reply> + Send>>;

struct Queued {
    head: hyper::Request<()>,
    reply: Handler,
    admitted: Option<oneshot::Receiver<()>>,
}

impl Queued {
    // Poll only up to event delivery. If the listener's dispatch queue
    // fills, the semaphore registers the connection task for a retry.
    fn start(&mut self, cx: &mut Context<'_>) -> Poll<bool> {
        let Some(signal) = self.admitted.as_mut() else {
            return Poll::Ready(true);
        };
        if let Poll::Ready(result) = self.reply.as_mut().poll(cx) {
            self.reply = Box::pin(std::future::ready(result));
        }
        let sent = ready!(Pin::new(signal).poll(cx)).is_ok();
        self.admitted = None;
        Poll::Ready(sent && !closing(&self.head))
    }
}

pub(super) struct Pipeline {
    cfg: Arc<ServerConfig>,
    connection: Arc<HttpConnection>,
    tx: std::sync::mpsc::Sender<HostEvent>,
    pending: Arc<Mutex<HashMap<u64, PendingReqChannels>>>,
    queue: VecDeque<Queued>,
    // Only look past a request after dispatch has acquired its permit and
    // sent the event. The socket and the service are polled by one task.
    admitted: Option<oneshot::Receiver<()>>,
    waiting: bool,
    streaming: std::sync::Weak<InFlight>,
    enabled: bool,
    parsed: usize,
    searched: usize,
    observed: Vec<u8>,
    body_left: Option<u64>,
}

// @ref LLP 0019.003#5-http-server — retain wire spelling and interleaving
// for rawHeaders. This copy is presentation only. Never use it for routing,
// framing, admission or dispatch. Hyper owns all four decisions.
#[derive(Clone)]
pub(super) struct WireFields(pub Vec<(String, String)>);

fn remember_fields(req: &mut Request, bytes: &[u8]) {
    if bytes.is_empty() || req.headers().len() > 100 {
        return;
    }
    let mut slots = [httparse::EMPTY_HEADER; 100];
    let mut head = httparse::Request::new(&mut slots);
    if !matches!(head.parse(bytes), Ok(httparse::Status::Complete(n)) if n == bytes.len())
        || head.headers.len() != req.headers().len()
    {
        return;
    }
    // HeaderMap groups repeated fields. Require byte equality within
    // every group before exposing the original sequence.
    let mut seen = HashMap::new();
    let mut fields = Vec::with_capacity(head.headers.len());
    for field in head.headers {
        let Ok(name) = HeaderName::from_bytes(field.name.as_bytes()) else {
            return;
        };
        let index = seen.entry(name.clone()).or_insert(0);
        let Some(value) = req.headers().get_all(name).iter().nth(*index) else {
            return;
        };
        if value.as_bytes() != field.value {
            return;
        }
        *index += 1;
        fields.push((
            field.name.to_owned(),
            field.value.iter().copied().map(char::from).collect(),
        ));
    }
    req.extensions_mut().insert(WireFields(fields));
}

fn eligible(req: &Request) -> bool {
    req.version() == http::Version::HTTP_11
        && hyper::body::Body::is_end_stream(req.body())
        && req.method() != http::Method::CONNECT
        && !req.headers().contains_key(http::header::UPGRADE)
        && !req.headers().contains_key(http::header::EXPECT)
}

fn closing<T>(req: &hyper::Request<T>) -> bool {
    req.headers()
        .get_all(http::header::CONNECTION)
        .iter()
        .any(|v| {
            v.to_str().map_or(true, |s| {
                s.split(',').any(|t| t.trim().eq_ignore_ascii_case("close"))
            })
        })
}

impl Pipeline {
    pub(super) fn new(
        cfg: Arc<ServerConfig>,
        connection: Arc<HttpConnection>,
        tx: std::sync::mpsc::Sender<HostEvent>,
        pending: Arc<Mutex<HashMap<u64, PendingReqChannels>>>,
    ) -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self {
            cfg,
            connection,
            tx,
            pending,
            queue: VecDeque::new(),
            admitted: None,
            waiting: false,
            streaming: std::sync::Weak::new(),
            enabled: true,
            parsed: 0,
            searched: 0,
            observed: Vec::new(),
            body_left: Some(0),
        }))
    }

    fn dispatch(&self, req: Request, admitted: Option<oneshot::Sender<()>>) -> Handler {
        Box::pin(handle_hyper_request(
            req,
            self.cfg.clone(),
            Some(self.connection.clone()),
            self.tx.clone(),
            self.pending.clone(),
            admitted,
        ))
    }

    pub(super) fn serve(
        shared: &Arc<Mutex<Self>>,
        mut req: Request,
    ) -> impl Future<Output = Reply> + use<> {
        let mut state = shared.lock().unwrap();
        let next = state.queue.pop_front();
        if next.is_none() {
            remember_fields(&mut req, &state.observed);
        }
        state.observed.clear();
        // A fixed length gives the exact offset of the next head. Leave
        // chunk decoding entirely to Hyper.
        state.body_left = if hyper::body::Body::is_end_stream(req.body()) {
            Some(0)
        } else {
            req.headers()
                .get(http::header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()?.parse().ok())
        };
        // Once an upload has begun, its framing and any bytes following
        // the body belong exclusively to the connection's own parser.
        state.enabled &= eligible(&req);
        state.waiting = state.enabled && !closing(&req);
        let task = if let Some(Queued {
            head,
            reply,
            admitted,
        }) = next
        {
            if !eligible(&req)
                || req.method() != head.method()
                || req.uri() != head.uri()
                || req.headers() != head.headers()
            {
                return futures_util::future::Either::Left(async {
                    Err(io::Error::other("HTTP pipeline replay mismatch"))
                });
            }
            state.admitted = admitted;
            reply
        } else {
            let signal = if state.waiting {
                let (tx, rx) = oneshot::channel();
                state.admitted = Some(rx);
                Some(tx)
            } else {
                None
            };
            state.dispatch(req, signal)
        };
        let shared = shared.clone();
        futures_util::future::Either::Right(async move {
            let result = task.await;
            let mut state = shared.lock().unwrap();
            // Once the service future has returned headers, Hyper can
            // still be waiting for writes from the same handler.
            if state.waiting
                && let Ok(response) = &result
                && let HyperRespBody::Stream(body) = response.body()
                && let Some(guard) = &body.done_guard
            {
                state.streaming = Arc::downgrade(&guard._active);
            }
            state.waiting = false;
            state.admitted = None;
            result
        })
    }

    pub(super) fn read(
        &mut self,
        cx: &mut Context<'_>,
        io: &mut Box<dyn HttpIo>,
        bytes: &mut Vec<u8>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if let Some(admitted) = self.admitted.as_mut() {
            if ready!(Pin::new(admitted).poll(cx)).is_err() {
                return Poll::Pending;
            }
            self.admitted = None;
        }
        loop {
            if let Some(last) = self.queue.back_mut()
                && !ready!(last.start(cx))
            {
                self.enabled = false;
                return Poll::Pending;
            }
            if self.queue.len() == MAX_REQUESTS {
                return Poll::Pending;
            }
            let limit = bytes.len().min(MAX_BYTES);
            if let Some(n) = boundary(&bytes[self.searched..limit], &[]) {
                let end = self.searched + n;
                let Some(mut req) = parse(&bytes[self.parsed..end]).filter(eligible) else {
                    self.enabled = false;
                    return Poll::Pending;
                };
                remember_fields(&mut req, &bytes[self.parsed..end]);
                let mut head = hyper::Request::new(());
                *head.method_mut() = req.method().clone();
                *head.uri_mut() = req.uri().clone();
                *head.headers_mut() = req.headers().clone();
                let (sent, accepted) = oneshot::channel();
                let reply = self.dispatch(req, Some(sent));
                self.queue.push_back(Queued {
                    head,
                    reply,
                    admitted: Some(accepted),
                });
                self.parsed = end;
                self.searched = end;
                continue;
            }
            self.searched = self.parsed.max(limit.saturating_sub(2));
            if bytes.len() >= MAX_BYTES {
                return Poll::Pending;
            }
            let mut input = buf.take(MAX_BYTES - bytes.len());
            ready!(Pin::new(&mut *io).poll_read(cx, &mut input))?;
            if input.filled().is_empty() {
                return Poll::Ready(Ok(()));
            }
            bytes.extend_from_slice(input.filled());
        }
    }

    pub(super) fn holding(&self) -> bool {
        self.enabled && (self.waiting || self.streaming.strong_count() > 0)
    }

    pub(super) fn consumed(&mut self, n: usize) {
        self.parsed = self.parsed.saturating_sub(n);
        self.searched = self.searched.saturating_sub(n);
    }

    pub(super) fn split(&mut self, buf: &[u8], tail: &[u8]) -> usize {
        if buf.is_empty() {
            return 0;
        }
        if self.body_left.is_none() {
            self.observed.clear();
        }
        // Hyper may have buffered the last body bytes before calling
        // the service. A completed upload supersedes our byte count.
        if self.body_left != Some(0) && self.connection.upload_complete() {
            self.body_left = Some(0);
        }
        if let Some(left) = self.body_left.as_mut() {
            if *left != 0 {
                let n = (*left).min(buf.len() as u64);
                *left -= n;
                return n as usize;
            }
            let n = boundary(buf, tail).unwrap_or(buf.len());
            if self.queue.is_empty() {
                if self.observed.len() + n <= MAX_BYTES {
                    self.observed.extend_from_slice(&buf[..n]);
                } else {
                    self.observed.clear();
                    self.body_left = None;
                }
            }
            return n;
        }
        // Hyper can read the next head before the upload task observes
        // EOF. Only consider a whole head in one read after a blank line.
        // A lookalike in a body cannot split a read or survive another
        // read. As usual, remember_fields must also match Hyper's request.
        if buf.len() <= MAX_BYTES && (tail == b"\r\n\r\n" || tail.ends_with(b"\n\n")) {
            let mut slots = [httparse::EMPTY_HEADER; 100];
            let mut head = httparse::Request::new(&mut slots);
            if matches!(head.parse(buf), Ok(httparse::Status::Complete(n)) if n == buf.len()) {
                self.observed.extend_from_slice(buf);
            }
        }
        buf.len()
    }
}

// A possible blank line is only a point to split a read. The same Hyper
// parser must consume the entire slice as exactly one bodyless request.
fn boundary(bytes: &[u8], tail: &[u8]) -> Option<usize> {
    let mut lf = tail.ends_with(b"\n");
    let mut cr = tail.ends_with(b"\n\r");
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\n' && (lf || cr) {
            return Some(i + 1);
        }
        cr = lf && b == b'\r';
        lf = b == b'\n';
    }
    None
}

fn parse(bytes: &[u8]) -> Option<Request> {
    let parsed = Mutex::new(None);
    let service = service_fn(|req| {
        *parsed.lock().unwrap() = Some(req);
        pending::<Reply>()
    });
    let mut conn = http1::Builder::new().half_close(true).serve_connection(
        TokioIo::new(tokio::io::join(bytes, tokio::io::sink())),
        service,
    );
    let mut cx = Context::from_waker(std::task::Waker::noop());
    let _ = Pin::new(&mut conn).poll_without_shutdown(&mut cx);
    let parts = conn.into_parts();
    if !parts.read_buf.is_empty() || !parts.io.into_inner().into_inner().0.is_empty() {
        return None;
    }
    parsed.into_inner().unwrap()
}
