//! @ref LLP 0019.003#53-http2-client — one connection driver per session.
//! Never hold a VM pointer on Tokio. The VM owns cancellation and read credit.
use super::{
    CliHostHandle, EVENT_LOOP, alloc_str_array, alloc_str_val, alloc_u8_array,
    event_loop::HostEvent, extract_bytes, net_ops::net_runtime_spawn,
    proc_ops::read_js_string_array, tcp_ops::ClientTls, throw_io,
};
use h2::{Reason, SendStream, client};
use http::{HeaderMap, Request, Version};
use hyper::body::Bytes;
use ibex_value::Value;
use ibex_vm::{Vm, VmError, coerce::to_string_val};
use std::{collections::HashMap, future::poll_fn, io, sync::mpsc::Sender};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    sync::{mpsc, oneshot},
};

pub(super) mod listener;
mod settings;

pub(super) const CONNECT: u16 = 121;
pub(super) const REQUEST: u16 = 122;
pub(super) const WRITE: u16 = 123;
pub(super) const READ: u16 = 124;
pub(super) const CLOSE: u16 = 125;
pub(super) const SET_REF: u16 = 126;
pub(super) const RESPOND: u16 = 155;

pub struct Event(u64, Notice);

enum Notice {
    Incoming(Box<listener::Offer>),
    Connect,
    Settings(Vec<u8>),
    SettingsAck,
    Ready(u32),
    Response(Vec<String>, bool),
    Trailers(Vec<String>),
    Data(Bytes),
    Written,
    Reset(u32),
    End,
    Error(Failure),
    Closed,
}

struct Failure(&'static str, String, u32);

// poll_reset returns a bare Reason. A read can observe the same reset
// as an h2::Error instead. Keep both paths distinct from GOAWAY.
fn stream_failure(e: h2::Error) -> Notice {
    match e.reason() {
        Some(code) if !e.is_go_away() => Notice::Reset(code.into()),
        _ => Notice::Error(e.into()),
    }
}

impl From<h2::Error> for Failure {
    fn from(e: h2::Error) -> Self {
        let code = if e.is_reset() {
            "ERR_HTTP2_STREAM_ERROR"
        } else {
            "ERR_HTTP2_SESSION_ERROR"
        };
        Self(code, e.to_string(), e.reason().map_or(0, u32::from))
    }
}

fn tls_error(error: impl ToString) -> Failure {
    Failure("ERR_TLS_HANDSHAKE_FAILED", error.to_string(), 0)
}

struct Session {
    requests: mpsc::UnboundedSender<Open>,
    start: Option<oneshot::Sender<()>>,
    stop: oneshot::Sender<()>,
    refed: bool,
}

// @ref LLP 0019.003#53-http2-client — one ordered queue for both
// directions. Trailing HEADERS carry END_STREAM instead of final DATA.
enum Write {
    Data(Bytes),
    End,
    Trailers(HeaderMap),
}

struct Stream {
    head: Option<oneshot::Sender<listener::Head>>,
    write: mpsc::Sender<Write>,
    read: mpsc::Sender<()>,
    reset: oneshot::Sender<u32>,
}

struct Open {
    id: u64,
    request: Request<()>,
    end: bool,
    writes: mpsc::Receiver<Write>,
    reads: mpsc::Receiver<()>,
    reset: oneshot::Receiver<u32>,
}

#[derive(Default)]
pub(super) struct Handles {
    next: u64,
    sessions: HashMap<u64, Session>,
    streams: HashMap<u64, Stream>,
}

impl Handles {
    pub(super) fn is_active(&self) -> bool {
        self.sessions.values().any(|s| s.refed)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.sessions.is_empty() && self.streams.is_empty()
    }

    pub(super) fn clear(&mut self) {
        self.streams.clear();
        self.sessions.clear();
    }
}

fn post(tx: &Sender<HostEvent>, id: u64, event: Notice) {
    let _ = tx.send(HostEvent::Http2(Event(id, event)));
}

struct Connection {
    host: String,
    port: u16,
    server_name: Option<String>,
    tls: ClientTls,
    settings: Vec<u8>,
    supplied: Option<(tokio::io::DuplexStream, oneshot::Receiver<()>)>,
}

impl Connection {
    async fn run(
        self,
        tx: Sender<HostEvent>,
        id: u64,
        requests: mpsc::UnboundedReceiver<Open>,
    ) -> Result<(), Failure> {
        if let Some((socket, start)) = self.supplied {
            // A queued request must not become ready before the supplied
            // socket connects and, for TLS, finishes negotiating h2.
            if start.await.is_err() {
                return Ok(());
            }
            return drive(socket, tx, id, requests, self.settings).await;
        }
        let tcp = TcpStream::connect((self.host.as_str(), self.port))
            .await
            .map_err(|e| {
                let code = match e.kind() {
                    io::ErrorKind::ConnectionRefused => "ECONNREFUSED",
                    io::ErrorKind::TimedOut => "ETIMEDOUT",
                    io::ErrorKind::ConnectionReset => "ECONNRESET",
                    _ => "ENOTFOUND",
                };
                Failure(code, e.to_string(), 0)
            })?;
        let _ = tcp.set_nodelay(true);
        if let Some(name) = self.server_name {
            // Set ALPN on this session's copy, never on the shared HTTP/1 client config.
            let mut config = self.tls.config().map_err(tls_error)?;
            std::sync::Arc::make_mut(&mut config).alpn_protocols = vec![b"h2".to_vec()];
            let name = rustls_pki_types::ServerName::try_from(name).map_err(tls_error)?;
            let tls = tokio_rustls::TlsConnector::from(config)
                .connect(name, tcp)
                .await
                .map_err(tls_error)?;
            if tls.get_ref().1.alpn_protocol() != Some(b"h2") {
                return Err(tls_error("The server did not negotiate h2"));
            }
            drive(tls, tx, id, requests, self.settings).await
        } else {
            drive(tcp, tx, id, requests, self.settings).await
        }
    }
}

async fn drive<T: AsyncRead + AsyncWrite + Unpin>(
    io: T,
    tx: Sender<HostEvent>,
    id: u64,
    mut requests: mpsc::UnboundedReceiver<Open>,
    settings: Vec<u8>,
) -> Result<(), Failure> {
    let mut builder = client::Builder::new();
    // Do not advertise support for accepting server push without a JS handler.
    builder
        .enable_push(false)
        .max_header_list_size(65535)
        .initial_connection_window_size(1024 * 1024);
    for pair in settings.as_chunks::<6>().0 {
        let key = u16::from_be_bytes([pair[0], pair[1]]);
        let value = u32::from_be_bytes([pair[2], pair[3], pair[4], pair[5]]);
        match key {
            1 => builder.header_table_size(value),
            3 => builder.max_concurrent_streams(value),
            4 if value <= 0x7fff_ffff => builder.initial_window_size(value),
            5 if (16384..=16777215).contains(&value) => builder.max_frame_size(value),
            6 => builder.max_header_list_size(value),
            _ => continue,
        };
    }
    let io = settings::Observed::new(io, tx.clone(), id);
    let (mut client, mut driver) = builder.handshake::<_, Bytes>(io).await?;
    post(&tx, id, Notice::Connect);
    // Polling the transport must continue while the peer's concurrent stream limit
    // stalls ready(). Start streams in submission order and drive the bodies independently.
    let mut streams = tokio::task::JoinSet::new();
    let start = async {
        while let Some(mut open) = requests.recv().await {
            while streams.try_join_next().is_some() {}
            tokio::select! {
                biased;
                _ = &mut open.reset => continue,
                ready = poll_fn(|cx| client.poll_ready(cx)) => ready?,
            }
            match client.send_request(open.request, open.end) {
                Ok((response, mut send)) => {
                    let tx = tx.clone();
                    // The ID is assigned now. Notify in request order,
                    // independent of when each body task is scheduled.
                    let id = open.id;
                    post(&tx, id, Notice::Ready(send.stream_id().as_u32()));
                    streams.spawn(async move {
                        let io = async {
                            let write = upload(&tx, id, &mut send, open.writes, open.end);
                            let read = download(&tx, id, response, open.reads);
                            tokio::pin!(write, read);
                            // A reset can stop a write while the reader still
                            // holds DATA followed by the actual reset code.
                            // Drain those frames before reporting the failure.
                            tokio::select! {
                                result = &mut read => { result?; write.await }
                                result = &mut write => { read.await?; result }
                            }
                        };
                        tokio::select! {
                            biased;
                            reason = open.reset => send.send_reset(Reason::from(reason.unwrap_or(8))),
                            result = io => if let Err(e) = result {
                                post(&tx, id, stream_failure(e));
                            }
                        }
                    });
                }
                Err(e) => post(&tx, open.id, Notice::Error(e.into())),
            }
        }
        Ok::<_, h2::Error>(())
    };
    tokio::select! {
        biased;
        result = start => result?,
        result = &mut driver => result?,
    }
    // @ref LLP 0019.003#53-http2-client — GOAWAY and the final
    // response may arrive together. Queue every per-stream terminal
    // event before reporting a clean session close to the VM.
    drop(requests);
    drop(client);
    drop(driver);
    while streams.join_next().await.is_some() {}
    Ok(())
}

async fn upload(
    tx: &Sender<HostEvent>,
    id: u64,
    send: &mut SendStream<Bytes>,
    mut writes: mpsc::Receiver<Write>,
    end: bool,
) -> Result<(), h2::Error> {
    if end {
        return Ok(());
    }
    // A handler can leave a response open indefinitely between writes.
    // Observe a peer reset even after the receive half reached EOF.
    loop {
        // Only an explicit end write finishes the body. Dropping the
        // sender on close leaves the outer reset receiver in charge.
        let data = tokio::select! {
            result = poll_fn(|cx| send.poll_reset(cx)) => return Err(result?.into()),
            Some(data) = writes.recv() => data,
        };
        let Write::Data(mut bytes) = data else {
            if let Write::Trailers(fields) = data {
                send.send_trailers(fields)?;
            } else {
                send.send_data(Bytes::new(), true)?;
            }
            post(tx, id, Notice::Written);
            return Ok(());
        };
        while !bytes.is_empty() {
            send.reserve_capacity(bytes.len());
            let Some(capacity) = poll_fn(|cx| send.poll_capacity(cx)).await else {
                return Err(Reason::STREAM_CLOSED.into());
            };
            let n = capacity?.min(bytes.len());
            if n != 0 {
                send.send_data(bytes.split_to(n), false)?;
            }
        }
        post(tx, id, Notice::Written);
    }
}

fn headers(map: &HeaderMap) -> Vec<String> {
    let mut values = Vec::with_capacity(map.len() * 2);
    for (name, value) in map {
        values.push(name.to_string());
        values.push(value.as_bytes().iter().copied().map(char::from).collect());
    }
    values
}

async fn download(
    tx: &Sender<HostEvent>,
    id: u64,
    response: client::ResponseFuture,
    reads: mpsc::Receiver<()>,
) -> Result<(), h2::Error> {
    let (head, body) = response.await?.into_parts();
    let mut fields = headers(&head.headers);
    fields.extend([":status".into(), head.status.as_str().into()]);
    post(tx, id, Notice::Response(fields, body.is_end_stream()));
    receive_body(tx, id, body, reads, None).await
}

// @ref LLP 0019.003#54-http2-server — server streams share the listener
// budget. Both directions return transport credit only after JS demand.
async fn receive_body(
    tx: &Sender<HostEvent>,
    id: u64,
    mut body: h2::RecvStream,
    mut reads: mpsc::Receiver<()>,
    budget: Option<std::sync::Arc<tokio::sync::Semaphore>>,
) -> Result<(), h2::Error> {
    while let Some(data) = body.data().await {
        let bytes = data?;
        let len = bytes.len();
        if len == 0 {
            continue;
        }
        let _credit = if let Some(budget) = &budget {
            let units = len.div_ceil(super::http_server_ops::BODY_BUDGET_UNIT);
            Some(
                budget
                    .clone()
                    .acquire_many_owned(units as u32)
                    .await
                    .map_err(|_| Reason::CANCEL)?,
            )
        } else {
            None
        };
        post(tx, id, Notice::Data(bytes));
        // One outstanding frame. A paused JS reader withholds WINDOW_UPDATE.
        if reads.recv().await.is_none() {
            return Ok(());
        }
        body.flow_control().release_capacity(len)?;
    }
    if let Some(map) = body.trailers().await? {
        post(tx, id, Notice::Trailers(headers(&map)));
    }
    post(tx, id, Notice::End);
    Ok(())
}

fn request(fields: &[String], sensitive: &[String]) -> Result<Request<()>, http::Error> {
    let mut request = Request::builder()
        .version(Version::HTTP_2)
        .method(fields[0].as_str())
        .uri(fields[1].as_str())
        .body(())?;
    *request.headers_mut() = header_map(&fields[2..], sensitive)?;
    Ok(request)
}

fn header_map(fields: &[String], sensitive: &[String]) -> Result<HeaderMap, http::Error> {
    let mut map = HeaderMap::new();
    for pair in fields.as_chunks::<2>().0 {
        let bytes: Vec<u8> = pair[1].chars().map(|c| c as u8).collect();
        let name = pair[0].as_str();
        let mut value = http::HeaderValue::from_bytes(&bytes)?;
        if matches!(name, "authorization" | "proxy-authorization" | "cookie")
            || sensitive.iter().any(|k| k.eq_ignore_ascii_case(name))
        {
            value.set_sensitive(true);
        }
        map.try_append(http::HeaderName::from_bytes(name.as_bytes())?, value)?;
    }
    Ok(map)
}

fn read_headers(vm: &mut Vm, pairs: Value, sensitive: Value) -> Result<HeaderMap, Value> {
    let fields = read_js_string_array(vm, pairs)?;
    if !fields.len().is_multiple_of(2) {
        return Err(throw_io(vm, "Invalid HTTP/2 header pairs"));
    }
    let names = read_js_string_array(vm, sensitive)?;
    header_map(&fields, &names).map_err(|e| throw_io(vm, &e.to_string()))
}

#[test]
fn never_index_marked_request_fields() {
    let fields = [
        "GET",
        "https://localhost/",
        "x-private",
        "test",
        "x-other",
        "ordinary",
    ]
    .map(str::to_owned);
    let req = request(&fields, &["X-Private".into()]).unwrap();
    assert!(req.headers()["x-private"].is_sensitive());
    assert!(!req.headers()["x-other"].is_sensitive());
}

pub(super) fn dispatch(vm: &mut Vm, args: &[Value], op: u16) -> Result<Value, Value> {
    let arg = |i: usize| args.get(i).copied().unwrap_or(Value::UNDEFINED);
    let number = |i| arg(i).as_f64().unwrap_or(0.0);
    let id = number(0) as u64;
    let flag = arg(1).as_bool().unwrap_or(false);
    let ok = match op {
        CONNECT => {
            let mut conn = Connection {
                host: to_string_val(vm, arg(0))?,
                port: number(1) as u16,
                server_name: arg(2)
                    .is_string()
                    .then(|| to_string_val(vm, arg(2)))
                    .transpose()?,
                tls: ClientTls::read(vm, arg(3))?,
                settings: extract_bytes(vm, arg(4))?,
                supplied: None,
            };
            let (pair, start) = if arg(5).as_bool() == Some(true) {
                let array =
                    ibex_vm::array::alloc_array(vm, 2, ibex_heap::ElementsKind::PackedValues)
                        .map_err(|_| throw_io(vm, "Cannot allocate HTTP/2 handles"))?;
                let (socket, wire) = super::tcp_ops::protocol_pipe();
                let (start, wait) = oneshot::channel();
                conn.supplied = Some((socket, wait));
                (Some((array, wire)), Some(start))
            } else {
                (None, None)
            };
            let (requests, rx) = mpsc::unbounded_channel();
            let (stop, mut cancel) = oneshot::channel();
            let (id, tx) = EVENT_LOOP.with(|el| {
                let mut el = el.borrow_mut();
                el.http2.next += 1;
                let id = el.http2.next;
                el.http2.sessions.insert(
                    id,
                    Session {
                        requests,
                        start,
                        stop,
                        refed: true,
                    },
                );
                (id, el.sender())
            });
            let handle = if let Some((pair, wire)) = pair {
                for n in [id, wire] {
                    ibex_vm::array::array_push(vm, pair, Value::from_f64(n as f64))
                        .map_err(|_| throw_io(vm, "Cannot store HTTP/2 handle"))?;
                }
                Value::from_object(pair)
            } else {
                Value::from_f64(id as f64)
            };
            net_runtime_spawn(async move {
                tokio::select! {
                    _ = &mut cancel => (),
                    result = conn.run(tx.clone(), id, rx) => if let Err(e) = result {
                        post(&tx, id, Notice::Error(e));
                    }
                }
                post(&tx, id, Notice::Closed);
            });
            return Ok(handle);
        }
        REQUEST => {
            let fields = read_js_string_array(vm, arg(1))?;
            if fields.len() < 2 || !fields.len().is_multiple_of(2) {
                return Err(throw_io(vm, "Invalid HTTP/2 header pairs"));
            }
            let sensitive = read_js_string_array(vm, arg(3))?;
            let request = request(&fields, &sensitive).map_err(|e| throw_io(vm, &e.to_string()))?;
            let end = arg(2).as_bool().unwrap_or(false);
            let (write, writes) = mpsc::channel(1);
            let (read, reads) = mpsc::channel(1);
            let (reset, reset_rx) = oneshot::channel();
            let stream = EVENT_LOOP
                .with(|el| {
                    let mut el = el.borrow_mut();
                    let h = &mut el.http2;
                    let session = h.sessions.get(&id)?;
                    h.next += 1;
                    let id = h.next;
                    session
                        .requests
                        .send(Open {
                            id,
                            request,
                            end,
                            writes,
                            reads,
                            reset: reset_rx,
                        })
                        .ok()?;
                    h.streams.insert(
                        id,
                        Stream {
                            write,
                            read,
                            reset,
                            head: None,
                        },
                    );
                    Some(id)
                })
                .ok_or_else(|| throw_io(vm, "HTTP/2 session closed"))?;
            return Ok(Value::from_f64(stream as f64));
        }
        RESPOND => {
            let mut head = http::Response::builder()
                .version(Version::HTTP_2)
                .status(number(1) as u16)
                .body(())
                .map_err(|e| throw_io(vm, &e.to_string()))?;
            *head.headers_mut() = read_headers(vm, arg(2), arg(4))?;
            let end = arg(3).as_bool().unwrap_or(false);
            // A peer reset can already be queued behind the incoming
            // request. The VM observes closure at that event, never in
            // the middle of the handler that was handed a live stream.
            EVENT_LOOP.with_borrow_mut(|el| {
                let Some(tx) = el.http2.streams.get_mut(&id).and_then(|s| s.head.take()) else {
                    return false;
                };
                let _ = tx.send((head, end));
                true
            })
        }
        WRITE => {
            let data = if !arg(1).is_null() {
                Write::Data(Bytes::from(extract_bytes(vm, arg(1))?))
            } else if arg(2).is_object() {
                Write::Trailers(read_headers(vm, arg(2), arg(3))?)
            } else {
                Write::End
            };
            EVENT_LOOP.with(|el| {
                el.borrow().http2.streams.get(&id).is_some_and(|s| {
                    // As with the head, a queued reset or connection
                    // close settles the in-flight callback in JS.
                    !matches!(
                        s.write.try_send(data),
                        Err(mpsc::error::TrySendError::Full(_))
                    )
                })
            })
        }
        READ => EVENT_LOOP.with_borrow_mut(|el| {
            let h = &mut el.http2;
            if let Some(s) = h.streams.get(&id) {
                s.read.try_send(()).is_ok()
            } else {
                h.sessions
                    .get_mut(&id)
                    .and_then(|s| s.start.take())
                    .is_some_and(|tx| tx.send(()).is_ok())
            }
        }),
        SET_REF => EVENT_LOOP.with(|el| {
            el.borrow_mut()
                .http2
                .sessions
                .get_mut(&id)
                .is_some_and(|s| {
                    s.refed = flag;
                    true
                })
        }),
        CLOSE => EVENT_LOOP.with(|el| {
            let mut el = el.borrow_mut();
            let handles = &mut el.http2;
            if let Some(s) = handles.streams.remove(&id) {
                let _ = s.reset.send(number(1) as u32);
            } else if let Some(s) = handles.sessions.remove(&id) {
                let _ = s.stop.send(());
            }
            true
        }),
        _ => false,
    };
    Ok(Value::from_bool(ok))
}

pub(super) fn deliver(
    host: &CliHostHandle,
    vm: &mut Vm,
    Event(id, notice): Event,
) -> Result<(), VmError> {
    if !matches!(notice, Notice::Incoming(_))
        && !EVENT_LOOP.with_borrow(|el| {
            el.http2.sessions.contains_key(&id) || el.http2.streams.contains_key(&id)
        })
    {
        return Ok(());
    }
    let fields = |vm: &mut Vm, pairs: &[String]| {
        alloc_str_array(vm, pairs).map_err(|_| VmError::OutOfMemory)
    };
    let mut id = id;
    let (kind, value) = match notice {
        Notice::Incoming(offer) => {
            let offer = *offer;
            let data = fields(vm, &offer.fields)?;
            id = EVENT_LOOP.with_borrow_mut(|el| {
                el.http2.next += 1;
                let id = el.http2.next;
                el.http2.streams.insert(id, offer.stream);
                id
            });
            if offer.assigned.send(id).is_err() {
                EVENT_LOOP.with_borrow_mut(|el| el.http2.streams.remove(&id));
                return Ok(());
            }
            ("incoming", data)
        }
        Notice::Connect => ("connect", Value::UNDEFINED),
        Notice::Settings(bytes) => (
            "remoteSettings",
            alloc_u8_array(vm, bytes).map_err(|_| VmError::OutOfMemory)?,
        ),
        Notice::SettingsAck => ("localSettings", Value::UNDEFINED),
        Notice::Ready(n) => ("ready", Value::from_f64(n as f64)),
        Notice::Response(items, end) => (
            if end { "responseEnd" } else { "response" },
            fields(vm, &items)?,
        ),
        Notice::Trailers(items) => ("trailers", fields(vm, &items)?),
        Notice::Data(bytes) => (
            "data",
            alloc_u8_array(vm, bytes.to_vec()).map_err(|_| VmError::OutOfMemory)?,
        ),
        Notice::Reset(n) => ("reset", Value::from_f64(n as f64)),
        Notice::Written => ("written", Value::UNDEFINED),
        Notice::End => ("end", Value::UNDEFINED),
        Notice::Closed => ("close", Value::UNDEFINED),
        Notice::Error(Failure(code, message, reason)) => (
            "error",
            fields(vm, &[code.into(), message, reason.to_string()])?,
        ),
    };
    let mut scope = vm.root_scope();
    let data = scope.root(value);
    let kind = alloc_str_val(scope.vm(), kind).map_err(|_| VmError::OutOfMemory)?;
    let args = [Value::from_f64(id as f64), kind, scope.get(data)];
    host.call_hook(scope.vm(), "onHttp2", &args)
}
