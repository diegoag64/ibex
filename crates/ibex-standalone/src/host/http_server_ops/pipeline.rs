//! @ref LLP 0019.003#5-http-server — bounded HTTP/1 read-ahead. A handler
//! can wait for a later request before starting its response. Hyper asks
//! for one response at a time, so retain the original bytes for its writer
//! and only dispatch complete, independently parsed bodyless requests.
use super::*;
use crate::host::http_client_ops::HeadBudget;
pub(super) use crate::host::http_client_ops::HeaderLimits;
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
    information: response::Information,
    reply: Handler,
    admitted: Option<oneshot::Receiver<()>>,
}

// @ref LLP 0019.003#5-http-server — reject a method as soon as its
// prefix cannot form a Node request. Hyper accepts extension methods
// and otherwise waits for the rest of a head that may never arrive.
#[derive(Clone)]
pub struct ParseError {
    pub(super) packet: Vec<u8>,
    pub(super) parsed: usize,
    pub(super) reason: &'static str,
}

impl ParseError {
    fn overflow(packet: &[u8], parsed: usize) -> Self {
        Self {
            packet: packet[..packet.len().min(MAX_BYTES)].to_vec(),
            parsed,
            reason: "Header overflow",
        }
    }
}

impl HeaderLimits {
    fn exceeded(self, req: &Request) -> bool {
        req.headers().len() > self.count
            || req.uri().to_string().len()
                + req
                    .headers()
                    .iter()
                    .map(|(k, v)| k.as_str().len() + v.len())
                    .sum::<usize>()
                >= self.size
    }
}

pub(super) struct Methods(Vec<Vec<u8>>);

// Keep method state independent of raw-header presentation. A token
// may span multiple reads, but never retain a header or body here.
#[derive(Default)]
struct Prefix {
    bytes: [u8; 16],
    len: usize,
    known: bool,
    done: bool,
}

impl Methods {
    pub(super) fn new(vm: &mut Vm, args: &[Value]) -> Result<Self, Value> {
        let Some(raw) = args.get(27).filter(|value| value.is_string()) else {
            return Ok(Self(Vec::new()));
        };
        let list = to_string_val(vm, *raw)?;
        Ok(Self(
            list.split_ascii_whitespace()
                .map(|s| s.as_bytes().to_vec())
                .collect(),
        ))
    }

    fn invalid(&self, prefix: &mut Prefix, packet: &[u8], start: usize) -> Option<ParseError> {
        if prefix.done || self.0.is_empty() {
            return None;
        }
        let first = &packet[start..];
        if prefix.len == 0
            && (first.starts_with(b"GET ")
                || first.starts_with(b"POST ")
                || first.starts_with(b"HEAD "))
        {
            prefix.done = true;
            return None;
        }
        // A method split across reads reports the offset in the failing
        // packet. Leading empty lines may precede the first token.
        for (i, &b) in first.iter().enumerate() {
            if prefix.len == 0 && matches!(b, b'\r' | b'\n') {
                continue;
            }
            if b == b' ' && prefix.known {
                prefix.done = true;
                return None;
            }
            prefix.bytes[prefix.len] = b;
            prefix.len += 1;
            let word = &prefix.bytes[..prefix.len];
            let mut matched = false;
            let mut exact = false;
            for method in &self.0 {
                if method.starts_with(word) {
                    matched = true;
                    exact |= method.len() == prefix.len;
                }
            }
            // The parser also recognizes prefixes of the HTTP/2 preface
            // and RTSP verbs before it knows the request protocol.
            if !matched
                && ![
                    "PRI",
                    "DESCRIBE",
                    "ANNOUNCE",
                    "SETUP",
                    "PLAY",
                    "PAUSE",
                    "TEARDOWN",
                    "GET_PARAMETER",
                    "SET_PARAMETER",
                    "REDIRECT",
                    "RECORD",
                    "FLUSH",
                ]
                .iter()
                .any(|s| s.as_bytes().starts_with(word))
            {
                return Some(ParseError {
                    parsed: start + i,
                    packet: packet[..packet.len().min(MAX_BYTES)].to_vec(),
                    reason: if prefix.known {
                        "Expected space after method"
                    } else {
                        "Invalid method encountered"
                    },
                });
            }
            prefix.known = exact;
            if prefix.len == prefix.bytes.len() {
                prefix.done = true;
                return None;
            }
        }
        None
    }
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
    pub(super) writer: response::Writer,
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
    rejected: bool,
    peer_ended: bool,
    ordinary_upload: bool,
    prefix: Prefix,
    limits: HeaderLimits,
    head: HeadBudget,
    pub(super) buffered: Vec<u8>,
    last_head_bytes: usize,
    parsed: usize,
    searched: usize,
    observed: Vec<u8>,
    body_left: Option<u64>,
    trailers: Option<Arc<Mutex<TrailerCapture>>>,
}

// @ref LLP 0019.003#5-http-server — retain wire spelling and interleaving
// for rawHeaders. This copy is presentation only. Never use it for routing,
// framing, admission or dispatch. Hyper owns all four decisions.
#[derive(Clone)]
pub(super) struct WireFields(pub Vec<(String, String)>);

fn remember_fields(req: &mut Request, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    let mut slots = [httparse::EMPTY_HEADER; 100];
    let mut extra;
    let mut head = if req.headers().len() <= slots.len() {
        httparse::Request::new(&mut slots)
    } else {
        extra = vec![httparse::EMPTY_HEADER; req.headers().len()];
        httparse::Request::new(&mut extra)
    };
    if !matches!(head.parse(bytes), Ok(httparse::Status::Complete(n)) if n == bytes.len())
        || head.headers.len() != req.headers().len()
    {
        return;
    }
    if let Some(fields) = matched(head.headers, req.headers()) {
        req.extensions_mut().insert(fields);
    }
}

// HeaderMap groups repeated fields. Require byte equality within
// every group before exposing the original sequence.
fn matched(raw: &[httparse::Header<'_>], headers: &http::HeaderMap) -> Option<WireFields> {
    if raw.len() != headers.len() {
        return None;
    }
    // @ref LLP 0019.003#5-http-server — in wire order the two iterators
    // prove both occurrence and value equality without a second table.
    // Interleaved duplicates can still match in per-name order.
    if !raw.iter().zip(headers).all(|(field, (name, value))| {
        name.as_str().eq_ignore_ascii_case(field.name) && value.as_bytes() == field.value
    }) {
        let mut seen = HashMap::new();
        for field in raw {
            let name = HeaderName::from_bytes(field.name.as_bytes()).ok()?;
            let value = seen
                .entry(name.clone())
                .or_insert_with(|| headers.get_all(name).into_iter())
                .next()?;
            if value.as_bytes() != field.value {
                return None;
            }
        }
    }
    let fields = raw
        .iter()
        .map(|field| {
            // An ASCII slice copies directly. Even valid multibyte UTF-8
            // must expand byte for byte for Node's Latin-1 presentation.
            let value = match std::str::from_utf8(field.value) {
                Ok(s) if s.is_ascii() => s.to_owned(),
                _ => field.value.iter().copied().map(char::from).collect(),
            };
            (field.name.to_owned(), value)
        })
        .collect();
    Some(WireFields(fields))
}

// @ref LLP 0019.003#5-http-server — copy only chunk size lines and final
// fields. No decision here changes the bytes or boundaries sent to Hyper.
#[derive(Default)]
pub(super) struct TrailerCapture {
    line: Vec<u8>,
    skip: u64,
    final_chunk: bool,
    stopped: bool,
}

impl TrailerCapture {
    fn observe(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() && !self.stopped {
            if self.skip > 0 {
                let n = self.skip.min(bytes.len() as u64);
                self.skip -= n;
                bytes = &bytes[n as usize..];
                continue;
            }
            let n = bytes
                .iter()
                .position(|b| *b == b'\n')
                .map_or(bytes.len(), |i| i + 1);
            if self.line.len() + n > MAX_BYTES {
                self.stopped = true;
                return;
            }
            self.line.extend_from_slice(&bytes[..n]);
            bytes = &bytes[n..];
            if self.final_chunk {
                self.stopped = self.line == b"\r\n" || self.line.ends_with(b"\r\n\r\n");
            } else if self.line.ends_with(b"\n") {
                let Ok(httparse::Status::Complete((_, size))) =
                    httparse::parse_chunk_size(&self.line)
                else {
                    self.stopped = true;
                    return;
                };
                self.line.clear();
                self.final_chunk = size == 0;
                if size > 0 {
                    self.skip = size.saturating_add(2);
                }
            }
        }
    }

    pub(super) fn fields(&self, headers: &http::HeaderMap) -> Option<WireFields> {
        if !self.final_chunk || !self.stopped {
            return None;
        }
        let mut slots = [httparse::EMPTY_HEADER; 100];
        let httparse::Status::Complete((_, raw)) =
            httparse::parse_headers(&self.line, &mut slots).ok()?
        else {
            return None;
        };
        matched(raw, headers)
    }
}

fn ordinary(req: &Request) -> bool {
    req.version() == http::Version::HTTP_11
        && req.method() != http::Method::CONNECT
        && !req.headers().contains_key(http::header::UPGRADE)
        && !req.headers().contains_key(http::header::EXPECT)
}

fn eligible(req: &Request) -> bool {
    ordinary(req) && hyper::body::Body::is_end_stream(req.body())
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
        buffered: Vec<u8>,
        limits: HeaderLimits,
    ) -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self {
            writer: response::Writer::default(),
            cfg,
            connection,
            tx,
            pending,
            queue: VecDeque::new(),
            admitted: None,
            waiting: false,
            streaming: std::sync::Weak::new(),
            enabled: true,
            rejected: false,
            peer_ended: false,
            ordinary_upload: false,
            prefix: Prefix::default(),
            limits,
            head: HeadBudget::default(),
            buffered,
            last_head_bytes: 0,
            parsed: 0,
            searched: 0,
            observed: Vec::new(),
            body_left: Some(0),
            trailers: None,
        }))
    }

    fn dispatch(
        &self,
        req: Request,
        admitted: Option<oneshot::Sender<()>>,
        information: &response::Information,
    ) -> Handler {
        Box::pin(handle_hyper_request(
            req,
            self.cfg.clone(),
            Some(self.connection.clone()),
            self.tx.clone(),
            self.pending.clone(),
            admitted,
            Some(information.clone()),
        ))
    }

    pub(super) fn serve(
        shared: &Arc<Mutex<Self>>,
        mut req: Request,
    ) -> impl Future<Output = Reply> + use<> {
        let mut state = shared.lock().unwrap();
        let head_only = req.method() == http::Method::HEAD;
        let next = state.queue.pop_front();
        // Hyper may already own bytes after a chunked upload. Check its
        // actual message before dispatch when we could not observe a head.
        let overflow = next.is_none() && !state.head.complete() && state.limits.exceeded(&req);
        if next.is_none() {
            remember_fields(&mut req, &state.observed);
        }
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
        state.trailers = state.body_left.is_none().then(|| {
            let capture = Arc::new(Mutex::new(TrailerCapture::default()));
            req.extensions_mut().insert(capture.clone());
            capture
        });
        state.ordinary_upload = state.body_left != Some(0) && ordinary(&req);
        state.enabled &= eligible(&req);
        state.waiting = state.enabled && !closing(&req);
        // Only Hyper can establish that the suffix starts another head.
        // Deliver the failure in the same VM turn as the valid request,
        // before a pipe's EOF can incorrectly finish a successful reply.
        if !overflow
            && state.waiting
            && next.is_none()
            && !state.buffered.is_empty()
            && let Some(mut error) = state
                .cfg
                .methods
                .invalid(&mut Prefix::default(), &state.buffered, 0)
                .or_else(|| {
                    HeadBudget::default()
                        .charge(&state.buffered, state.limits)
                        .map(|offset| ParseError::overflow(&state.buffered, offset))
                })
        {
            let n = state.last_head_bytes.min(state.observed.len());
            if n + error.packet.len() <= MAX_BYTES {
                error.packet.splice(
                    ..0,
                    state.observed[state.observed.len() - n..].iter().copied(),
                );
                error.parsed += n;
            }
            req.extensions_mut().insert(error);
            state.rejected = true;
            state.waiting = false;
        }
        state.observed.clear();
        state.last_head_bytes = 0;
        state.prefix = Prefix::default();
        state.head = HeadBudget::default();
        let task: Handler = if overflow {
            state.reject(ParseError::overflow(&[], 0));
            Box::pin(pending())
        } else if let Some(Queued {
            head,
            information,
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
            state.writer.begin(information);
            reply
        } else {
            let signal = if state.waiting || state.ordinary_upload {
                let (tx, rx) = oneshot::channel();
                state.admitted = Some(rx);
                Some(tx)
            } else {
                None
            };
            let information = response::Information::default();
            let handler = state.dispatch(req, signal, &information);
            state.writer.begin(information);
            handler
        };
        let shared = shared.clone();
        futures_util::future::Either::Right(async move {
            let mut result = task.await;
            let mut state = shared.lock().unwrap();
            if let Ok(reply) = &mut result {
                state.writer.enqueue(reply, head_only);
            }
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

    fn reject(&mut self, error: ParseError) {
        self.rejected = true;
        let event = HttpServerEvent::ParseError {
            id: self.connection.id,
            error,
        };
        let _ = self.tx.send(HostEvent::HttpServer(event));
    }

    pub(super) fn stopped(&self) -> bool {
        self.rejected
    }

    pub(super) fn awaiting_close(&self) -> bool {
        self.peer_ended && self.buffered.is_empty()
    }

    // @ref LLP 0019.003#5-http-server — EOF can arrive before the VM
    // has seen the request or after the last response has drained. Order
    // it behind admitted heads and keep their bytes for Hyper replay.
    pub(super) fn end_input(&mut self) -> bool {
        // A client may append blank lines after a fixed-length body.
        // Hyper has already seen them. They do not start a new request.
        if !self.observed.is_empty()
            && !(self.ordinary_upload && self.observed.chunks(2).all(|line| line == b"\r\n"))
        {
            return false;
        }
        if self.ordinary_upload {
            if self.connection.defer_upload_eof() {
                self.peer_ended = true;
                return true;
            }
            if !self.connection.upload_complete() {
                return false;
            }
        } else if !self.enabled || (!self.holding() && !self.connection.upload_complete()) {
            return false;
        }
        let event = HttpServerEvent::PeerEnd {
            id: self.connection.id,
        };
        self.peer_ended = self.tx.send(HostEvent::HttpServer(event)).is_ok();
        self.peer_ended
    }

    // Hyper may read the entire body before it first polls the service.
    // Register the exchange before reading past the head, so a peer FIN
    // after a small upload cannot cancel the undispatched request.
    pub(super) fn poll_admission(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        if let Some(admitted) = self.admitted.as_mut() {
            if ready!(Pin::new(admitted).poll(cx)).is_err() {
                return Poll::Pending;
            }
            self.admitted = None;
        }
        Poll::Ready(())
    }

    pub(super) fn read(
        &mut self,
        cx: &mut Context<'_>,
        io: &mut (impl AsyncRead + Unpin),
        bytes: &mut Vec<u8>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        // Return via Tracked's ordinary read-ahead path so each response
        // registers a fresh reader wakeup for any remaining buffered heads.
        if self.peer_ended {
            return Poll::Pending;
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
            if let Some(error) =
                self.cfg
                    .methods
                    .invalid(&mut Prefix::default(), &bytes[..limit], self.parsed)
            {
                self.reject(error);
                return Poll::Pending;
            }
            if let Some(n) = boundary(&bytes[self.searched..limit], &[]) {
                let end = self.searched + n;
                let raw = &bytes[self.parsed..end];
                if let Some(offset) = HeadBudget::default().charge(raw, self.limits) {
                    self.reject(ParseError::overflow(bytes, self.parsed + offset));
                    return Poll::Pending;
                }
                let Some(mut req) = parse(raw, self.limits).filter(eligible) else {
                    self.enabled = false;
                    return Poll::Pending;
                };
                remember_fields(&mut req, raw);
                let mut head = hyper::Request::new(());
                *head.method_mut() = req.method().clone();
                *head.uri_mut() = req.uri().clone();
                *head.headers_mut() = req.headers().clone();
                let (sent, accepted) = oneshot::channel();
                let information = response::Information::default();
                let reply = self.dispatch(req, Some(sent), &information);
                self.queue.push_back(Queued {
                    head,
                    information,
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
                if self.parsed == bytes.len() && self.end_input() {
                    return Poll::Pending;
                }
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
            if let Some(capture) = &self.trailers {
                capture.lock().unwrap().observe(buf);
            }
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
                if self.enabled
                    && let Some(error) = self.cfg.methods.invalid(&mut self.prefix, buf, 0)
                {
                    self.reject(error);
                    return 0;
                }
                if let Some(parsed) = self.head.charge(&buf[..n], self.limits) {
                    self.reject(ParseError::overflow(buf, parsed));
                    return 0;
                }
                if self.observed.len() + n <= MAX_BYTES {
                    self.observed.extend_from_slice(&buf[..n]);
                    self.last_head_bytes = n;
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

fn parse(bytes: &[u8], limits: HeaderLimits) -> Option<Request> {
    let parsed = Mutex::new(None);
    let service = service_fn(|req| {
        *parsed.lock().unwrap() = Some(req);
        pending::<Reply>()
    });
    let mut conn = http1::Builder::new()
        .max_headers(limits.count)
        .half_close(true)
        .serve_connection(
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_fields_require_equal_values_in_each_name_group() {
        let mut headers = http::HeaderMap::new();
        headers.append("a", HeaderValue::from_static("one"));
        headers.append("b", HeaderValue::from_static("two"));
        headers.append("a", HeaderValue::from_bytes(b"\xe9").unwrap());
        let first = httparse::Header { name: "A", value: b"one" };
        let second = httparse::Header { name: "b", value: b"two" };
        let last = httparse::Header { name: "a", value: b"\xe9" };
        for raw in [[first, last, second], [first, second, last]] {
            let fields = matched(&raw, &headers).unwrap().0;
            assert_eq!(fields[0].0, "A");
            assert_eq!(fields.iter().find(|(k, _)| k == "a").unwrap().1, "é");
            assert_eq!(fields[1].0, raw[1].name);
        }
        assert!(matched(&[last, first, second], &headers).is_none());
        assert!(matched(&[last, second, first], &headers).is_none());
        assert!(matched(&[first, second, second], &headers).is_none());
        assert!(matched(&[first, second], &headers).is_none());

        // Bytes which form valid UTF-8 are still independent Latin-1 characters.
        let mut utf = http::HeaderMap::new();
        utf.insert("x", HeaderValue::from_bytes("é".as_bytes()).unwrap());
        let raw = [httparse::Header { name: "X", value: "é".as_bytes() }];
        assert_eq!(matched(&raw, &utf).unwrap().0[0].1, "\u{c3}\u{a9}");
    }
}
