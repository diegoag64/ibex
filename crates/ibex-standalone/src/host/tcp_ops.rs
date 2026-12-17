//! @ref LLP 0019.003#51-duplex-tcp — TCP handles live in the standalone event loop.
//! Tokio owns the I/O. Only bytes, addresses and handle IDs cross the VM boundary.

use super::event_loop::HostEvent;
use super::net_ops::net_runtime_spawn;
use super::{
    CliHostHandle, EVENT_LOOP, alloc_str_val, alloc_u8_array, extract_bytes, set_prop, throw_io,
};
use ibex_value::Value;
use ibex_vm::{Vm, VmError, coerce::to_string_val, object::alloc_object_with_proto};
use socket2::{Domain, SockRef, Socket, TcpKeepalive, Type};
use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener as StdListener, ToSocketAddrs};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpSocket, TcpStream, lookup_host};

mod listener;
mod mailbox;
pub(super) use mailbox::InTransit;
use mailbox::Mailbox;
#[cfg(unix)]
pub(super) use listener::{cluster_listener, inherited_listener};
pub(super) use listener::{BoundListener, SocketGuard, bind_path};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, oneshot};

pub(super) const LISTEN: u16 = 82;
pub(super) const CONNECT: u16 = 83;
pub(super) const READ: u16 = 84;
pub(super) const WRITE: u16 = 85;
pub(super) const CLOSE: u16 = 86;
pub(super) const SET_REF: u16 = 87;
pub(super) const OPTIONS: u16 = 88;
#[cfg(unix)]
pub(super) const ADOPT: u16 = 148;
pub(super) const TLS_PAIR: u16 = 149;
pub(super) const TLS_CONTEXT: u16 = 165;
pub(super) const TLS_PEER: u16 = 167;

pub(super) const OPS: &[(&str, u16)] = &[
    ("tcpListen", LISTEN),
    ("tcpConnect", CONNECT),
    ("tcpTlsPair", TLS_PAIR),
    ("tlsContext", TLS_CONTEXT),
    ("tlsPeer", TLS_PEER),
    ("tcpRead", READ),
    ("tcpWrite", WRITE),
    ("tcpClose", CLOSE),
    ("tcpRef", SET_REF),
    ("tcpOptions", OPTIONS),
];

const CHUNK: usize = 64 * 1024;
const MAX_ACCEPTED: usize = 1024;

pub struct TcpEvent(u64);

enum Notice {
    #[cfg(unix)]
    Adopted(Transport),
    Accept(Transport, OwnedSemaphorePermit),
    Resolved(Vec<String>),
    Connected(Transport, Option<Negotiated>),
    Secure(Negotiated),
    Upgrade(Transport, Vec<u8>),
    Data(Vec<u8>),
    Written,
    End,
    Finish,
    Error(&'static str, io::Error),
    Closed,
}

enum Request {
    Read(usize),
    Write(Vec<u8>),
    Finish,
}

struct Handle {
    mailbox: Mailbox,
    movable: bool,
    refed: bool,
    // Idle, paused or read-ended sockets alone do not keep Node running.
    reading: bool,
    writing: bool,
    tls_ready: bool,
    peer: Box<[rustls_pki_types::CertificateDer<'static>]>,
    acceptor: Option<tokio_rustls::TlsAcceptor>,
    cancel: Option<oneshot::Sender<()>>,
    requests: Option<mpsc::Sender<Request>>,
    stream: Option<Transport>,
    guard: Option<Box<SocketGuard>>,
    #[cfg(unix)]
    shared: Option<std::os::fd::OwnedFd>,
}

#[derive(Default)]
pub(super) struct TcpHandles {
    next: u64,
    entries: HashMap<u64, Handle>,
    contexts: HashMap<u64, Arc<rustls::ClientConfig>>,
    #[cfg(unix)]
    queues: HashMap<u64, mpsc::Sender<socket2::Socket>>,
}

impl TcpHandles {
    pub(super) fn clear(&mut self) {
        // Dropping the cancellation senders also interrupts connect, DNS and idle accepts.
        self.entries.clear();
        self.contexts.clear();
        #[cfg(unix)]
        self.queues.clear();
    }

    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.contexts.is_empty()
    }

    pub(super) fn is_active(&self) -> bool {
        self.entries.values().any(|h| {
            h.cancel.is_none()
                || h.writing
                || (h.refed
                    && (h.requests.is_none() || (h.stream.is_none() && !h.tls_ready) || h.reading))
        })
    }
}

struct Task {
    id: u64,
    tx: Mailbox,
    cancel: oneshot::Receiver<()>,
}

impl Task {
    fn register(
        requests: Option<mpsc::Sender<Request>>,
        stream: Option<Transport>,
        guard: Option<Box<SocketGuard>>,
    ) -> Self {
        let (stop, cancel) = oneshot::channel();
        EVENT_LOOP.with(|el| {
            let mut el = el.borrow_mut();
            let id = el.tcp.reserve();
            let tx = Mailbox::new(id, el.sender());
            el.tcp.entries.insert(
                id,
                Handle {
                    mailbox: tx.clone(),
                    movable: matches!(stream, Some(Transport::Tcp(_))),
                    refed: true,
                    reading: false,
                    writing: false,
                    tls_ready: false,
                    peer: Box::default(),
                    acceptor: None,
                    cancel: Some(stop),
                    requests,
                    stream,
                    guard,
                    #[cfg(unix)]
                    shared: None,
                },
            );
            Self { id, tx, cancel }
        })
    }

    fn spawn<F>(self, syscall: &'static str, work: F)
    where
        F: Future<Output = io::Result<()>> + Send + 'static,
    {
        let Self { tx, cancel, .. } = self;
        net_runtime_spawn(async move {
            tokio::pin!(work);
            let result = tokio::select! {
                biased;
                stop = cancel => {
                    // @ref LLP 0019.003#51-duplex-tcp — give a submitted
                    // write one nonblocking poll on explicit destroy().
                    if stop.is_ok() {
                        use futures_util::FutureExt;
                        let _ = work.as_mut().now_or_never();
                    }
                    Ok(())
                },
                result = &mut work => result,
            };
            if let Err(e) = result {
                let _ = tx.send(Notice::Error(syscall, e));
            }
            let _ = tx.send(Notice::Closed);
        });
    }
}

// @ref LLP 0019.003#51-duplex-tcp — HTTP and TCP set the same options before binding.
pub(super) fn bind_tcp(
    addr: SocketAddr,
    backlog: i32,
    only_v6: bool,
    reuse_port: bool,
) -> io::Result<StdListener> {
    let socket = Socket::new(Domain::for_address(addr), Type::STREAM, None)?;
    #[cfg(unix)]
    socket.set_reuse_address(true)?;
    if addr.is_ipv6() {
        socket.set_only_v6(only_v6)?;
    }
    if reuse_port {
        // Node requires load distribution. Darwin's SO_REUSEPORT only
        // allows duplicate binds and does not provide that guarantee.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        socket.set_reuse_port(true)?;
        #[cfg(target_os = "freebsd")]
        socket.set_reuse_port_lb(true)?;
        #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "freebsd")))]
        return Err(io::ErrorKind::Unsupported.into());
    }
    socket.set_nonblocking(true)?;
    socket.bind(&addr.into())?;
    socket.listen(backlog)?;
    Ok(socket.into())
}

fn bind(
    host: &str,
    port: u16,
    backlog: i32,
    only_v6: bool,
    reuse_port: bool,
) -> io::Result<StdListener> {
    let listen = |addr| bind_tcp(addr, backlog, only_v6, reuse_port);
    if host.is_empty() {
        return listen(([0u16; 8], port).into()).or_else(|err| {
            if only_v6 || err.kind() == io::ErrorKind::AddrInUse {
                Err(err)
            } else {
                listen(([0u8; 4], port).into())
            }
        });
    }
    let addr = (host, port)
        .to_socket_addrs()?
        .next()
        .ok_or(io::ErrorKind::NotFound)?;
    listen(addr)
}

fn listen(
    listener: BoundListener,
    guard: Option<Box<SocketGuard>>,
    shared_only: bool,
) -> io::Result<u64> {
    // Retain an exportable endpoint while Tokio owns the accept loop.
    #[cfg(unix)]
    let shared = match &listener {
        BoundListener::Tcp(s) => Some(s.try_clone()?.into()),
        BoundListener::Unix(s) => Some(s.try_clone()?.into()),
        BoundListener::Cluster(_) => None,
    };
    let task = Task::register(None, None, guard);
    let id = task.id;
    EVENT_LOOP.with_borrow_mut(|el| {
        let h = el.tcp.entries.get_mut(&id).unwrap();
        h.movable = !shared_only && matches!(listener, BoundListener::Tcp(_));
        #[cfg(unix)]
        {
            h.shared = shared;
        }
    });
    if shared_only {
        task.spawn("listen", std::future::pending());
    } else {
        let future = accept(task.tx.clone(), listener);
        task.spawn("accept", future);
    }
    Ok(id)
}

async fn accept(tx: Mailbox, listener: BoundListener) -> io::Result<()> {
    let mut listener = listener.register()?;
    let slots = Arc::new(Semaphore::new(MAX_ACCEPTED));
    loop {
        let slot = slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| io::ErrorKind::Interrupted)?;
        let stream = listener.accept().await?;
        tx.send(Notice::Accept(stream, slot))?;
    }
}

// @ref LLP 0019.003#51-duplex-tcp — one host handle per attempt.
// Deadlines cover the TCP handshake only. JS owns address selection and
// can cancel before a new socket is opened, even on synchronous lookup.
struct Connect {
    address: String,
    port: u16,
    local: String,
    local_port: u16,
    timeout_ms: u64,
}

impl Connect {
    async fn open(self) -> io::Result<TcpStream> {
        let ip = self
            .address
            .parse::<IpAddr>()
            .map_err(|_| io::ErrorKind::InvalidInput)?;
        let addr = SocketAddr::new(ip, self.port);
        let socket = if addr.is_ipv6() {
            TcpSocket::new_v6()
        } else {
            TcpSocket::new_v4()
        }?;
        if !self.local.is_empty() || self.local_port != 0 {
            let local = if !self.local.is_empty() {
                self.local
                    .parse::<IpAddr>()
                    .map_err(|_| io::ErrorKind::AddrNotAvailable)?
            } else if addr.is_ipv4() {
                IpAddr::from([0; 4])
            } else {
                IpAddr::from([0; 8])
            };
            socket.bind(SocketAddr::new(local, self.local_port))?;
        }
        if self.timeout_ms == 0 {
            return socket.connect(addr).await;
        }
        let timeout = Duration::from_millis(self.timeout_ms.clamp(10, i32::MAX as u64));
        tokio::time::timeout(timeout, socket.connect(addr))
            .await
            .map_err(|_| io::ErrorKind::TimedOut)?
    }
}

// Hosts without the system DNS module still use the same JS selection
// and error path. Never resolve an address returned by a custom lookup.
fn resolve(host: String) -> u64 {
    let task = Task::register(None, None, None);
    let id = task.id;
    let tx = task.tx.clone();
    task.spawn("getaddrinfo", async move {
        let ips = lookup_host((host.as_str(), 0))
            .await
            .map_err(|_| io::ErrorKind::NotFound)?
            .map(|addr| addr.ip().to_string())
            .collect();
        tx.send(Notice::Resolved(ips))
    });
    id
}

// @ref LLP 0019.003#52-http-client — share a single descriptor between
// Rustls/cleartext I/O on Tokio and the VM thread's socket option calls.
#[derive(Clone)]
pub(super) enum Transport {
    Tcp(Arc<TcpStream>),
    #[cfg(unix)]
    Unix(Arc<tokio::net::UnixStream>),
}

impl Transport {
    pub(super) fn tcp(&self) -> Option<&TcpStream> {
        match self {
            Self::Tcp(s) => Some(s),
            #[cfg(unix)]
            Self::Unix(_) => None,
        }
    }
    pub(super) fn endpoints(&self) -> io::Result<Option<(SocketAddr, SocketAddr)>> {
        match self {
            Self::Tcp(s) => Ok(Some((s.local_addr()?, s.peer_addr()?))),
            #[cfg(unix)]
            Self::Unix(_) => Ok(None),
        }
    }
    async fn open(options: Connect, path: Option<String>) -> io::Result<Self> {
        if let Some(name) = path {
            if name.is_empty() || name.contains('\0') {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            #[cfg(unix)]
            return Ok(Self::Unix(Arc::new(
                tokio::net::UnixStream::connect(name).await?,
            )));
            #[cfg(not(unix))]
            return Err(io::ErrorKind::Unsupported.into());
        }
        Ok(Self::Tcp(Arc::new(options.open().await?)))
    }
}

impl AsyncRead for Transport {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        loop {
            let result = match &*self {
                Self::Tcp(s) => {
                    ready!(s.poll_read_ready(cx))?;
                    s.try_read_buf(buf)
                }
                #[cfg(unix)]
                Self::Unix(s) => {
                    ready!(s.poll_read_ready(cx))?;
                    s.try_read_buf(buf)
                }
            };
            match result {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                result => return Poll::Ready(result.map(|_| ())),
            }
        }
    }
}

impl AsyncWrite for Transport {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        loop {
            let result = match &*self {
                Self::Tcp(s) => {
                    ready!(s.poll_write_ready(cx))?;
                    s.try_write(buf)
                }
                #[cfg(unix)]
                Self::Unix(s) => {
                    ready!(s.poll_write_ready(cx))?;
                    s.try_write(buf)
                }
            };
            match result {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                result => return Poll::Ready(result),
            }
        }
    }
    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let socket = match &*self {
            Self::Tcp(s) => SockRef::from(&**s),
            #[cfg(unix)]
            Self::Unix(s) => SockRef::from(&**s),
        };
        // @ref LLP 0019.003#51-duplex-tcp — a peer may fully disconnect after
        // EOF, before the automatic write half-close. Node finishes normally
        // on ENOTCONN here. Keep errors from actual writes observable.
        Poll::Ready(match socket.shutdown(Shutdown::Write) {
            Err(e) if e.kind() == io::ErrorKind::NotConnected => Ok(()),
            result => result,
        })
    }
}

struct TlsOptions {
    name: String,
    tls: ClientTls,
    protocols: Vec<Vec<u8>>,
}

// @ref LLP 0019.003#51-duplex-tcp — ALPN IDs are length-prefixed bytes.
// Check the entire list before starting a worker, including binary input.
fn protocols(vm: &mut Vm, value: Value) -> Result<Vec<Vec<u8>>, Value> {
    if value.is_undefined() {
        return Ok(Vec::new());
    }
    let bytes = extract_bytes(vm, value)?;
    let mut rest = bytes.as_slice();
    let mut list = Vec::new();
    while let Some((&len, tail)) = rest.split_first() {
        let n = usize::from(len);
        if n == 0 || n > tail.len() || bytes.len() > 65533 {
            return Err(throw_io(vm, "Invalid ALPN protocol list"));
        }
        list.push(tail[..n].to_vec());
        rest = &tail[n..];
    }
    Ok(list)
}

struct Negotiated {
    version: &'static str,
    alpn: Option<Vec<u8>>,
    name: Option<String>,
    peer: Box<[rustls_pki_types::CertificateDer<'static>]>,
}

impl Negotiated {
    fn new(session: &rustls::CommonState, name: Option<&str>) -> Self {
        Self {
            version: match session.protocol_version() {
                Some(rustls::ProtocolVersion::TLSv1_3) => "TLSv1.3",
                Some(rustls::ProtocolVersion::TLSv1_2) => "TLSv1.2",
                _ => "unknown",
            },
            alpn: session.alpn_protocol().map(<[u8]>::to_vec),
            name: name.map(str::to_owned),
            peer: session.peer_certificates().unwrap_or_default().into(),
        }
    }

    fn attach(self, vm: &mut Vm, obj: Value) -> Result<Value, Value> {
        let root = vm.push_root(obj);
        let result = (|| {
            let version = alloc_str_val(vm, self.version)?;
            set_prop(vm, root, "version", version)?;
            if let Some(bytes) = self.alpn {
                let alpn = alloc_u8_array(vm, bytes)?;
                set_prop(vm, root, "alpn", alpn)?;
            }
            if let Some(name) = self.name {
                let name = alloc_str_val(vm, &name)?;
                set_prop(vm, root, "servername", name)?;
            }
            Ok(vm.root_at(root))
        })();
        vm.pop_roots(root);
        result
    }
}

type PemIdentity = (
    Vec<rustls_pki_types::CertificateDer<'static>>,
    rustls_pki_types::PrivateKeyDer<'static>,
);

pub(super) fn pem_identity(vm: &mut Vm, cert: Value, key: Value) -> Result<PemIdentity, Value> {
    use rustls_pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
    let chain = CertificateDer::pem_slice_iter(&extract_bytes(vm, cert)?)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| throw_io(vm, "Invalid HTTPS certificate chain"))?;
    let mut bytes = extract_bytes(vm, key)?;
    let private = PrivateKeyDer::from_pem_slice(&bytes);
    bytes.fill(0);
    Ok((
        chain,
        private.map_err(|_| throw_io(vm, "Invalid HTTPS private key"))?,
    ))
}

// @ref LLP 0019.003#52-http-client — retain an immutable configuration
// for the lifetime of a context. A connection takes its own reference
// before starting DNS or network work, including when wrapping a Duplex.
fn create_context(
    vm: &mut Vm,
    ca: Value,
    cert: Value,
    key: Value,
    version: u8,
) -> Result<Value, Value> {
    let ca = ca.is_string().then(|| to_string_val(vm, ca)).transpose()?;
    let versions: &[&rustls::SupportedProtocolVersion] = match version {
        12 => &[&rustls::version::TLS12],
        13 => &[&rustls::version::TLS13],
        0 => rustls::DEFAULT_VERSIONS,
        _ => return Err(throw_io(vm, "Invalid TLS protocol versions")),
    };
    let builder =
        super::net_ops::client_builder(ca.as_deref(), versions).map_err(|e| throw_io(vm, &e))?;
    let config = if cert.is_undefined() && key.is_undefined() {
        builder.with_no_client_auth()
    } else {
        let (chain, private) = pem_identity(vm, cert, key)?;
        builder
            .with_client_auth_cert(chain, private)
            .map_err(|_| throw_io(vm, "Invalid or mismatched TLS client credentials"))?
    };
    Ok(EVENT_LOOP.with_borrow_mut(|el| {
        let tcp = &mut el.tcp;
        tcp.next += 1;
        tcp.contexts.insert(tcp.next, Arc::new(config));
        Value::from_f64(tcp.next as f64)
    }))
}

// @ref LLP 0019.003#53-http2-client — keep ordinary trust bundle parsing
// on the worker. Never substitute default roots for an expired context.
pub(super) enum ClientTls {
    Default,
    Pem(String),
    Context(Arc<rustls::ClientConfig>),
}

impl ClientTls {
    pub(super) fn read(vm: &mut Vm, value: Value) -> Result<Self, Value> {
        if value.is_undefined() {
            if crate::capabilities::restricted() {
                return super::net_ops::restricted_tls()
                    .map(Self::Context)
                    .map_err(|e| throw_io(vm, &e));
            }
            Ok(Self::Default)
        } else if value.is_string() {
            Ok(Self::Pem(to_string_val(vm, value)?))
        } else {
            let id = value.as_f64().unwrap_or_default() as u64;
            EVENT_LOOP
                .with_borrow(|el| el.tcp.contexts.get(&id).cloned())
                .map(Self::Context)
                .ok_or_else(|| throw_io(vm, "Invalid TLS client context"))
        }
    }

    pub(super) fn config(self) -> io::Result<Arc<rustls::ClientConfig>> {
        match self {
            Self::Default => super::net_ops::tls_config().map_err(io::Error::other),
            Self::Context(config) => Ok(config),
            Self::Pem(ca) => super::net_ops::client_builder(Some(&ca), rustls::DEFAULT_VERSIONS)
                .map(|builder| Arc::new(builder.with_no_client_auth()))
                .map_err(io::Error::other),
        }
    }
}

impl TlsOptions {
    async fn handshake<S: AsyncRead + AsyncWrite + Unpin>(
        self,
        stream: S,
    ) -> io::Result<tokio_rustls::client::TlsStream<S>> {
        let name = rustls_pki_types::ServerName::try_from(self.name).map_err(io::Error::other)?;
        let mut config = self.tls.config()?;
        if !self.protocols.is_empty() {
            Arc::make_mut(&mut config).alpn_protocols = self.protocols;
        }
        tokio_rustls::TlsConnector::from(config)
            .connect(name, stream)
            .await
    }
}

// The writer can stall while a peer is filling our read window. Select
// cancellation-safe single reads and writes, keeping partial progress across
// calls. Acknowledge only after flushing Rustls' own encrypted buffers.
async fn transfer<S: AsyncRead + AsyncWrite + Unpin>(
    tx: Mailbox,
    stream: S,
    mut requests: mpsc::Receiver<Request>,
) -> io::Result<()> {
    let (mut reader, mut writer) = tokio::io::split(stream);
    let mut incoming = Vec::new();
    let mut pending = Vec::new();
    let mut offset = 0;
    let mut finishing = false;
    loop {
        tokio::select! {
            cmd = requests.recv() => match cmd {
                Some(Request::Read(size)) => incoming.resize(size, 0),
                Some(Request::Write(bytes)) => {
                    if bytes.is_empty() {
                        tx.send(Notice::Written)?;
                    } else {
                        pending = bytes;
                        offset = 0;
                    }
                }
                Some(Request::Finish) => finishing = true,
                None => return Ok(()),
            },
            result = reader.read(&mut incoming), if !incoming.is_empty() => {
                let n = result?;
                incoming.truncate(n);
                let notice = if n == 0 { Notice::End } else { Notice::Data(std::mem::take(&mut incoming)) };
                tx.send(notice)?;
            }
            result = async {
                if finishing {
                    writer.shutdown().await.map(|_| None)
                } else if offset == pending.len() {
                    writer.flush().await.map(|_| None)
                } else {
                    writer.write(&pending[offset..]).await.map(Some)
                }
            }, if finishing || !pending.is_empty() => match result {
                Ok(Some(0)) => return tx.send(Notice::Error("write", io::ErrorKind::WriteZero.into())),
                Ok(Some(n)) => offset += n,
                Ok(None) if finishing => {
                    finishing = false;
                    tx.send(Notice::Finish)?;
                }
                Ok(None) => {
                    pending = Vec::new();
                    tx.send(Notice::Written)?;
                }
                Err(e) => return tx.send(Notice::Error(if finishing { "shutdown" } else { "write" }, e)),
            }
        }
    }
}

enum TlsEndpoint {
    Client(TlsOptions),
    Server(tokio_rustls::TlsAcceptor),
}

// @ref LLP 0019.003#53-http2-client — run a native protocol over a
// caller's Duplex. The socket driver supplies read credit in both directions.
pub(super) fn protocol_pipe() -> (tokio::io::DuplexStream, u64) {
    let (inner, outer) = tokio::io::duplex(CHUNK);
    let (packets, rx) = mpsc::channel(2);
    let wire = Task::register(Some(packets), None, None);
    let (tx, id) = (wire.tx.clone(), wire.id);
    wire.spawn("read", transfer(tx, outer, rx));
    (inner, id)
}

// @ref LLP 0019.003#52-http-client — leave the supplied Duplex in charge
// of its reads and writes, including any data it has already buffered.
// Two bounded pipes carry ciphertext. Only the verified side sees plaintext.
fn tls_pair(vm: &mut Vm, tls: TlsEndpoint) -> Result<Value, Value> {
    use ibex_heap::ElementsKind;
    use ibex_vm::array::{alloc_array, array_push};
    let pair = alloc_array(vm, 2, ElementsKind::PackedValues)
        .map_err(|_| throw_io(vm, "Cannot allocate TLS handles"))?;
    let (requests, rx) = mpsc::channel(2);
    let app = Task::register(Some(requests), None, None);
    let (inner, wire_id) = protocol_pipe();
    for id in [app.id, wire_id] {
        // The two slots were allocated together before registering either task.
        array_push(vm, pair, Value::from_f64(id as f64))
            .map_err(|_| throw_io(vm, "Cannot store TLS handle"))?;
    }
    let tx = app.tx.clone();
    app.spawn("tls", async move {
        let secure = match tls {
            TlsEndpoint::Client(opts) => {
                tokio_rustls::TlsStream::Client(opts.handshake(inner).await?)
            }
            TlsEndpoint::Server(acceptor) => {
                tokio_rustls::TlsStream::Server(acceptor.accept(inner).await?)
            }
        };
        let name = match &secure {
            tokio_rustls::TlsStream::Server(s) => s.get_ref().1.server_name(),
            _ => None,
        };
        tx.send(Notice::Secure(Negotiated::new(secure.get_ref().1, name)))?;
        if let Err(e) = transfer(tx.clone(), secure, rx).await {
            tx.send(Notice::Error("read", e))?;
        }
        Ok(())
    });
    Ok(Value::from_object(pair))
}

fn connect(options: Connect, tls: Option<TlsOptions>, path: Option<String>) -> u64 {
    let (requests, rx) = mpsc::channel(2);
    let task = Task::register(Some(requests), None, None);
    let id = task.id;
    let tx = task.tx.clone();
    task.spawn("connect", async move {
        let stream = Transport::open(options, path).await?;
        let io = stream.clone();
        let result = if let Some(tls) = tls {
            let secure = match tls.handshake(io).await {
                Ok(conn) => conn,
                Err(e) => return tx.send(Notice::Error("tls", e)),
            };
            let info = Negotiated::new(secure.get_ref().1, None);
            tx.send(Notice::Connected(stream, Some(info)))?;
            transfer(tx.clone(), secure, rx).await
        } else {
            tx.send(Notice::Connected(stream, None))?;
            transfer(tx.clone(), io, rx).await
        };
        if let Err(e) = result {
            tx.send(Notice::Error("read", e))?;
        }
        Ok(())
    });
    id
}

// @ref LLP 0019.003#44-child-processes — the endpoint is already connected.
// Register it with the usual duplex driver without emitting a connect event.
#[cfg(unix)]
pub(super) fn pipe(socket: std::os::unix::net::UnixStream) -> u64 {
    let (requests, rx) = mpsc::channel(2);
    let task = Task::register(Some(requests), None, None);
    let id = task.id;
    let tx = task.tx.clone();
    task.spawn("read", async move {
        socket.set_nonblocking(true)?;
        let stream = Transport::Unix(Arc::new(tokio::net::UnixStream::from_std(socket)?));
        tx.send(Notice::Adopted(stream.clone()))?;
        transfer(tx, stream, rx).await
    });
    id
}

// @ref LLP 0019.003#44-child-processes — adopt a received socket in the
// usual nonblocking driver. A callback can forward it immediately, before
// the network thread has registered it and returned the Adopted event.
#[cfg(unix)]
pub(super) fn import_handle(
    vm: &mut Vm,
    fd: std::os::fd::OwnedFd,
    server: bool,
) -> Result<Value, Value> {
    let socket = Socket::from(fd);
    let fail = |vm: &mut Vm, e: io::Error| error_value(vm, "recvmsg", &e);
    if socket.r#type().map_err(|e| fail(vm, e))? != Type::STREAM {
        return Err(throw_io(vm, "Expected a stream socket"));
    }
    let local = socket.local_addr().map_err(|e| fail(vm, e))?;
    socket.set_nonblocking(true).map_err(|e| fail(vm, e))?;
    if server {
        if socket.peer_addr().is_ok() {
            return Err(throw_io(vm, "Expected a listening socket"));
        }
        let listener = if local.is_unix() {
            BoundListener::Unix(socket.into())
        } else {
            BoundListener::Tcp(socket.into())
        };
        let id = listen(listener, None, false).map_err(|e| fail(vm, e))?;
        let info = addresses(vm, id, local.as_socket(), None)?;
        if let Some(path) = local.as_pathname() {
            let root = vm.push_root(info);
            let res = alloc_str_val(vm, &path.to_string_lossy())
                .and_then(|v| set_prop(vm, root, "path", v));
            let info = vm.root_at(root);
            vm.pop_roots(root);
            res?;
            return Ok(info);
        }
        return Ok(info);
    }
    adopt_stream(vm, socket, local.as_socket(), None)
}

#[cfg(unix)]
fn adopt_stream(
    vm: &mut Vm,
    socket: Socket,
    local: Option<SocketAddr>,
    guard: Option<Box<SocketGuard>>,
) -> Result<Value, Value> {
    let fail = |vm: &mut Vm, e: io::Error| error_value(vm, "open", &e);
    let remote = socket.peer_addr().map_err(|e| fail(vm, e))?;
    let copy = socket.try_clone().map_err(|e| fail(vm, e))?;
    let (requests, rx) = mpsc::channel(2);
    let task = Task::register(Some(requests), None, guard);
    let id = task.id;
    EVENT_LOOP
        .with_borrow_mut(|el| el.tcp.entries.get_mut(&id).unwrap().shared = Some(copy.into()));
    let tx = task.tx.clone();
    task.spawn("read", async move {
        let stream = Transport::adopt(socket)?;
        tx.send(Notice::Adopted(stream.clone()))?;
        transfer(tx, stream, rx).await
    });
    addresses(vm, id, local, remote.as_socket())
}

fn accepted(stream: Transport, slot: OwnedSemaphorePermit) -> u64 {
    let (requests, rx) = mpsc::channel(2);
    let task = Task::register(Some(requests), Some(stream.clone()), None);
    let id = task.id;
    let tx = task.tx.clone();
    task.spawn("read", async move {
        let _slot = slot;
        transfer(tx, stream, rx).await
    });
    id
}

// @ref LLP 0019.003#5-http-server — move the transport, buffered head
// and connection permit together. The VM never waits on the HTTP worker.
pub(super) trait HttpIo: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> HttpIo for T {}

pub(super) struct Upgrade {
    pub io: Box<dyn HttpIo>,
    pub stream: Transport,
    pub head: Vec<u8>,
    pub slot: OwnedSemaphorePermit,
}

pub(super) fn upgrade() -> (u64, oneshot::Sender<Upgrade>) {
    let (send, receive) = oneshot::channel::<Upgrade>();
    let (requests, rx) = mpsc::channel(2);
    let task = Task::register(Some(requests), None, None);
    let id = task.id;
    let tx = task.tx.clone();
    task.spawn("read", async move {
        let Ok(Upgrade {
            io,
            stream,
            head,
            slot: _slot,
        }) = receive.await
        else {
            return Ok(());
        };
        tx.send(Notice::Upgrade(stream, head))?;
        transfer(tx, io, rx).await
    });
    (id, send)
}

pub(super) fn addresses(
    vm: &mut Vm,
    id: u64,
    local: Option<SocketAddr>,
    remote: Option<SocketAddr>,
) -> Result<Value, Value> {
    let obj = alloc_object_with_proto(vm, vm.roots.intrinsics.object_proto, 5)
        .map_err(|_| throw_io(vm, "Cannot allocate TCP address"))?;
    let root = vm.push_root(Value::from_object(obj));
    let result = (|| {
        set_prop(vm, root, "id", Value::from_f64(id as f64))?;
        let Some(local) = local else {
            return Ok(vm.root_at(root));
        };
        let ip = alloc_str_val(vm, &local.ip().to_string())?;
        set_prop(vm, root, "address", ip)?;
        set_prop(vm, root, "port", Value::from_f64(local.port() as f64))?;
        if let Some(remote) = remote {
            let peer = alloc_str_val(vm, &remote.ip().to_string())?;
            set_prop(vm, root, "remoteAddress", peer)?;
            set_prop(
                vm,
                root,
                "remotePort",
                Value::from_f64(remote.port() as f64),
            )?;
        }
        Ok(vm.root_at(root))
    })();
    vm.pop_roots(root);
    result
}

pub(super) fn error_value(vm: &mut Vm, syscall: &str, err: &io::Error) -> Value {
    let code = match err.kind() {
        _ if syscall == "tls" => "ERR_TLS_HANDSHAKE_FAILED",
        io::ErrorKind::NotFound if err.raw_os_error().is_some() => "ENOENT",
        io::ErrorKind::NotFound => "ENOTFOUND",
        #[cfg(unix)]
        _ if err.raw_os_error() == Some(libc::ENOTSOCK) => "ENOTSOCK",
        #[cfg(unix)]
        _ if err.raw_os_error() == Some(libc::EMSGSIZE) => "EMSGSIZE",
        #[cfg(windows)]
        _ if err.raw_os_error() == Some(windows_sys::Win32::Networking::WinSock::WSAEMSGSIZE) => "EMSGSIZE",
        #[cfg(unix)]
        _ if err.raw_os_error() == Some(libc::EAFNOSUPPORT) => "EAFNOSUPPORT",
        #[cfg(unix)]
        _ if err.raw_os_error() == Some(libc::ENOBUFS) => "ENOBUFS",
        io::ErrorKind::Unsupported => "ENOTSUP",
        io::ErrorKind::PermissionDenied => "EACCES",
        io::ErrorKind::AddrInUse => "EADDRINUSE",
        io::ErrorKind::AddrNotAvailable => "EADDRNOTAVAIL",
        io::ErrorKind::ConnectionRefused => "ECONNREFUSED",
        io::ErrorKind::ConnectionReset => "ECONNRESET",
        io::ErrorKind::ConnectionAborted => "ECONNABORTED",
        io::ErrorKind::NetworkUnreachable => "ENETUNREACH",
        io::ErrorKind::HostUnreachable => "EHOSTUNREACH",
        io::ErrorKind::NotConnected => "ENOTCONN",
        io::ErrorKind::TimedOut => "ETIMEDOUT",
        io::ErrorKind::BrokenPipe => "EPIPE",
        io::ErrorKind::InvalidInput => "EINVAL",
        _ => "EIO",
    };
    let syscall = if code == "ENOTFOUND" {
        "getaddrinfo"
    } else {
        syscall
    };
    let error = throw_io(vm, &format!("{syscall} {code}: {err}"));
    let root = vm.push_root(error);
    for (key, text) in [("code", code), ("syscall", syscall)] {
        if let Ok(s) = alloc_str_val(vm, text) {
            let _ = set_prop(vm, root, key, s);
        }
    }
    let errno = match code {
        "ENOTFOUND" => -3008,
        #[cfg(unix)]
        "ENOTSUP" => -libc::ENOTSUP,
        _ => -err.raw_os_error().unwrap_or(5),
    };
    let _ = set_prop(vm, root, "errno", Value::from_f64(errno as f64));
    let result = vm.root_at(root);
    vm.pop_roots(root);
    result
}

// @ref LLP 0019.003#51-duplex-tcp — TCP and HTTP look up the transport in
// separate tables. Only the option arguments after the ID are shared.
pub(super) fn socket_options(stream: &TcpStream, args: &[Value]) -> io::Result<()> {
    let flag = |i: usize| args.get(i).and_then(|v| v.as_bool());
    if let Some(no_delay) = flag(1) {
        stream.set_nodelay(no_delay)?;
    }
    match flag(2) {
        None => Ok(()),
        Some(false) => SockRef::from(stream).set_keepalive(false),
        Some(true) => {
            let number = |i: usize| args.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0);
            keep_alive(stream, number(3) as u64, number(4) as i32, number(5) as u32)
        }
    }
}

pub(super) fn keep_alive(
    stream: &TcpStream,
    delay: u64,
    interval: i32,
    count: u32,
) -> io::Result<()> {
    let mut params = TcpKeepalive::new();
    if delay > 0 {
        params = params.with_time(Duration::from_secs(delay.min(i32::MAX as u64)));
    }
    #[cfg(any(
        target_vendor = "apple",
        target_os = "linux",
        target_os = "android",
        target_os = "freebsd",
        target_os = "windows"
    ))]
    {
        params = params
            .with_interval(Duration::from_secs(interval.max(1) as u64))
            .with_retries(if count == 0 { 10 } else { count });
    }
    SockRef::from(stream).set_tcp_keepalive(&params)
}

pub(super) fn dispatch(vm: &mut Vm, args: &[Value], op: u16) -> Result<Value, Value> {
    let arg = |i: usize| args.get(i).copied().unwrap_or(Value::UNDEFINED);
    let number = |i| arg(i).as_f64().unwrap_or(0.0);
    let boolean = |i| arg(i).as_bool().unwrap_or(false);
    let id = number(0) as u64;
    match op {
        #[cfg(unix)]
        ADOPT => {
            let Ok((socket, file)) = super::fs_ops::SocketFile::claim_stream(id as i32, None) else {
                return Ok(Value::UNDEFINED);
            };
            let addr = socket
                .local_addr()
                .map_err(|e| error_value(vm, "getsockname", &e))?;
            let guard = Box::new(SocketGuard::Descriptor { _file: file });
            adopt_stream(vm, socket, addr.as_socket(), Some(guard))
        }
        LISTEN => {
            let acceptor = if boolean(8) {
                let alpn = protocols(vm, arg(11))?;
                Some(super::http_server_ops::server_tls(vm, &args[9..], alpn)?)
            } else {
                None
            };
            let host = to_string_val(vm, arg(0))?;
            let backlog = number(2) as i32;
            let cluster = number(6) as i64;
            super::permissions::endpoint(
                vm,
                &host,
                number(1) as u16,
                true,
                boolean(4) || arg(13).is_number() || cluster != 0,
            )?;
            let (listener, addr, guard) = if arg(13).is_number() {
                #[cfg(unix)]
                {
                    let (listener, addr, guard) = inherited_listener(number(13) as i32, backlog)
                        .map_err(|e| error_value(vm, "listen", &e))?;
                    (listener, addr, Some(guard))
                }
                #[cfg(not(unix))]
                return Err(throw_io(vm, "Inherited listeners require Unix"));
            } else if cluster != 0 {
                #[cfg(unix)]
                {
                    let listener =
                        cluster_listener(cluster).map_err(|e| error_value(vm, "listen", &e))?;
                    let addr = if boolean(4) {
                        None
                    } else {
                        Some(SocketAddr::new(
                            host.parse()
                                .map_err(|_| throw_io(vm, "Invalid cluster address"))?,
                            number(1) as u16,
                        ))
                    };
                    (listener, addr, None)
                }
                #[cfg(not(unix))]
                return Err(throw_io(vm, "Cluster requires Unix IPC"));
            } else if boolean(4) {
                let (listener, guard) = bind_path(&host, backlog, number(5) as u32)
                    .map_err(|e| error_value(vm, "listen", &e))?;
                (listener, None, Some(guard))
            } else {
                let listener = bind(&host, number(1) as u16, backlog, boolean(3), boolean(12))
                    .map_err(|e| error_value(vm, "listen", &e))?;
                let addr = listener
                    .local_addr()
                    .map_err(|e| error_value(vm, "getsockname", &e))?;
                (BoundListener::Tcp(listener), Some(addr), None)
            };
            let id =
                listen(listener, guard, boolean(7)).map_err(|e| error_value(vm, "listen", &e))?;
            if acceptor.is_some() {
                EVENT_LOOP
                    .with_borrow_mut(|el| el.tcp.entries.get_mut(&id).unwrap().acceptor = acceptor);
            }
            addresses(vm, id, addr, None)
        }
        TLS_CONTEXT if arg(0).is_number() => {
            EVENT_LOOP.with_borrow_mut(|el| el.tcp.contexts.remove(&id));
            Ok(Value::UNDEFINED)
        }
        TLS_CONTEXT => create_context(vm, arg(0), arg(1), arg(2), number(3) as u8),
        // @ref LLP 0019.003#51-duplex-tcp — copy the requested public
        // certificate only when JS inspects a completed handshake.
        TLS_PEER => {
            let der = EVENT_LOOP.with_borrow(|el| {
                let socket = el.tcp.entries.get(&id)?;
                Some(socket.peer.get(number(1) as usize)?.as_ref().to_vec())
            });
            match der {
                Some(bytes) => alloc_u8_array(vm, bytes),
                None => Ok(Value::UNDEFINED),
            }
        }
        TLS_PAIR if arg(0).is_number() => {
            // Clone the listener's config before the application can close
            // it. Established connections outlive the listening socket.
            let acceptor = EVENT_LOOP
                .with_borrow(|el| el.tcp.entries.get(&id)?.acceptor.clone())
                .ok_or_else(|| throw_io(vm, "Missing TLS listener"))?;
            tls_pair(vm, TlsEndpoint::Server(acceptor))
        }
        TLS_PAIR => {
            let name = to_string_val(vm, arg(0))?;
            let tls = ClientTls::read(vm, arg(1))?;
            let protocols = protocols(vm, arg(2))?;
            tls_pair(
                vm,
                TlsEndpoint::Client(TlsOptions {
                    name,
                    tls,
                    protocols,
                }),
            )
        }
        CONNECT => {
            let address = to_string_val(vm, arg(0))?;
            super::permissions::endpoint(
                vm,
                &address,
                number(1) as u16,
                false,
                arg(1).is_undefined() || arg(7).is_string(),
            )?;
            if arg(1).is_undefined() {
                return Ok(Value::from_f64(resolve(address) as f64));
            }
            let options = Connect {
                address,
                port: number(1) as u16,
                local: to_string_val(vm, arg(2))?,
                local_port: number(3) as u16,
                timeout_ms: number(4) as u64,
            };
            if crate::capabilities::restricted()
                && (!options.local.is_empty() || options.local_port != 0)
            {
                return Err(crate::capabilities::denied(vm, "net.bind", ""));
            }
            let tls = if arg(5).is_string() {
                Some(TlsOptions {
                    name: to_string_val(vm, arg(5))?,
                    protocols: protocols(vm, arg(8))?,
                    tls: ClientTls::read(vm, arg(6))?,
                })
            } else {
                None
            };
            let path = if arg(7).is_string() {
                Some(to_string_val(vm, arg(7))?)
            } else {
                None
            };
            Ok(Value::from_f64(connect(options, tls, path) as f64))
        }
        READ | WRITE => {
            let cmd = if op == READ {
                Request::Read((number(1) as usize).clamp(1, CHUNK))
            } else if arg(1).is_null() {
                Request::Finish
            } else {
                Request::Write(extract_bytes(vm, arg(1))?)
            };
            let ok = EVENT_LOOP.with(|el| {
                let mut el = el.borrow_mut();
                let Some(h) = el.tcp.entries.get_mut(&id) else {
                    return false;
                };
                let active = if op == READ {
                    &mut h.reading
                } else {
                    &mut h.writing
                };
                if *active || h.cancel.is_none() {
                    return false;
                }
                *active = h
                    .requests
                    .as_ref()
                    .is_some_and(|tx| tx.try_send(cmd).is_ok());
                *active
            });
            Ok(Value::from_bool(ok))
        }
        CLOSE | SET_REF | OPTIONS => {
            let result = EVENT_LOOP.with(|el| -> io::Result<()> {
                let mut el = el.borrow_mut();
                let Some(handle) = el.tcp.entries.get_mut(&id) else {
                    return Ok(());
                };
                if op == SET_REF {
                    handle.refed = boolean(1);
                } else if op == CLOSE {
                    if let Some(cancel) = handle.cancel.take()
                        && handle.writing
                        && !boolean(1)
                    {
                        let _ = cancel.send(());
                    }
                    #[cfg(unix)]
                    handle.shared.take();
                    handle.guard.take();
                    if let Some(Transport::Tcp(stream)) = handle.stream.take()
                        && boolean(1)
                    {
                        SockRef::from(&*stream).set_linger(Some(Duration::ZERO))?;
                    }
                } else if let Some(stream) = handle.stream.as_ref().and_then(Transport::tcp) {
                    return socket_options(stream, args);
                }
                Ok(())
            });
            // @ref LLP 0019.003#51-duplex-tcp — a failed tuning hint returns a
            // status to the handle. Let I/O report the peer's actual reset.
            if op == OPTIONS {
                let status = result.err().map_or(0, |e| -e.raw_os_error().unwrap_or(5));
                return Ok(Value::from_f64(status as f64));
            }
            result.map_err(|e| error_value(vm, "setsockopt", &e))?;
            Ok(Value::UNDEFINED)
        }
        _ => Ok(Value::UNDEFINED),
    }
}

pub(super) fn deliver(host: &CliHostHandle, vm: &mut Vm, event: TcpEvent) -> Result<(), VmError> {
    let TcpEvent(id) = event;
    let Some(mut notice) = EVENT_LOOP.with_borrow(|el| el.tcp.entries.get(&id)?.mailbox.receive())
    else {
        return Ok(());
    };
    let live = EVENT_LOOP.with(|el| {
        let mut el = el.borrow_mut();
        if matches!(notice, Notice::Closed) {
            return el.tcp.entries.remove(&id).is_some();
        }
        let Some(h) = el.tcp.entries.get_mut(&id) else {
            return false;
        };
        if matches!(notice, Notice::Secure(_)) {
            h.tls_ready = true;
        }
        match &mut notice {
            Notice::Secure(info) | Notice::Connected(_, Some(info)) => {
                h.peer = std::mem::take(&mut info.peer);
            }
            Notice::Written | Notice::Finish => h.writing = false,
            Notice::Data(_) | Notice::End => h.reading = false,
            _ => {}
        }
        h.cancel.is_some()
    });
    if !live {
        return Ok(());
    }
    let (kind, value) = match notice {
        #[cfg(unix)]
        Notice::Adopted(stream) => {
            EVENT_LOOP.with_borrow_mut(|el| {
                if let Some(h) = el.tcp.entries.get_mut(&id) {
                    h.shared.take();
                    h.movable = stream.tcp().is_some();
                    h.stream = Some(stream);
                }
            });
            return Ok(());
        }
        Notice::Accept(stream, slot) => {
            let Ok(endpoints) = stream.endpoints() else {
                return Ok(());
            };
            let (local, peer) = endpoints.unzip();
            let child = accepted(stream, slot);
            (
                "accept",
                addresses(vm, child, local, peer).map_err(|_| VmError::OutOfMemory)?,
            )
        }
        Notice::Resolved(ips) => (
            "resolved",
            super::alloc_str_array(vm, &ips).map_err(|_| VmError::OutOfMemory)?,
        ),
        Notice::Upgrade(stream, head) => {
            EVENT_LOOP.with(|el| {
                if let Some(h) = el.borrow_mut().tcp.entries.get_mut(&id) {
                    h.stream = Some(stream);
                }
            });
            (
                "upgrade",
                alloc_u8_array(vm, head).map_err(|_| VmError::OutOfMemory)?,
            )
        }
        Notice::Connected(stream, tls) => {
            let (local, peer) = match stream.endpoints() {
                Ok(pair) => pair.unzip(),
                Err(e) => {
                    // @ref LLP 0019.003#51-duplex-tcp — connect succeeded on
                    // the I/O thread. Prefer a pending reset over Darwin's
                    // EINVAL if the peer vanished before this notification.
                    // Keep getpeername as the syscall. Retrying another
                    // address here would abandon the connected I/O task.
                    let cause = stream.tcp().and_then(|s| s.take_error().ok().flatten());
                    let err = cause.unwrap_or_else(|| {
                        if cfg!(target_os = "macos") && e.raw_os_error() == Some(libc::EINVAL) {
                            io::Error::from_raw_os_error(libc::ECONNRESET)
                        } else {
                            e
                        }
                    });
                    let error = error_value(vm, "getpeername", &err);
                    return emit(host, vm, id, "error", error);
                }
            };
            EVENT_LOOP.with(|el| {
                if let Some(h) = el.borrow_mut().tcp.entries.get_mut(&id) {
                    h.movable = tls.is_none() && stream.tcp().is_some();
                    h.stream = Some(stream);
                }
            });
            let addr = addresses(vm, id, local, peer).map_err(|_| VmError::OutOfMemory)?;
            (
                "connect",
                match tls {
                    Some(info) => info.attach(vm, addr).map_err(|_| VmError::OutOfMemory)?,
                    None => addr,
                },
            )
        }
        Notice::Data(bytes) => (
            "data",
            alloc_u8_array(vm, bytes).map_err(|_| VmError::OutOfMemory)?,
        ),
        Notice::Secure(info) => {
            let obj = alloc_object_with_proto(vm, vm.roots.intrinsics.object_proto, 3)
                .map_err(|_| VmError::OutOfMemory)?;
            (
                "secure",
                info.attach(vm, Value::from_object(obj))
                    .map_err(|_| VmError::OutOfMemory)?,
            )
        }
        Notice::Written => ("written", Value::UNDEFINED),
        Notice::End => ("end", Value::UNDEFINED),
        Notice::Finish => ("finish", Value::UNDEFINED),
        Notice::Closed => ("close", Value::UNDEFINED),
        Notice::Error(syscall, e) => ("error", error_value(vm, syscall, &e)),
    };
    emit(host, vm, id, kind, value)
}

fn emit(
    host: &CliHostHandle,
    vm: &mut Vm,
    id: u64,
    kind: &str,
    value: Value,
) -> Result<(), VmError> {
    let mut scope = vm.root_scope();
    let data = scope.root(value);
    let name = alloc_str_val(scope.vm(), kind).map_err(|_| VmError::OutOfMemory)?;
    let args = [Value::from_f64(id as f64), name, scope.get(data)];
    host.call_hook(scope.vm(), "onTcp", &args)
}

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
#[tokio::test(flavor = "current_thread")]
async fn socket_options_reach_the_kernel() -> io::Result<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let _client = TcpStream::connect(listener.local_addr()?).await?;
    let (stream, _) = listener.accept().await?;
    let sock = SockRef::from(&stream);
    let yes = Value::from_bool(true);
    let no = Value::from_bool(false);
    let num = Value::from_f64;
    socket_options(&stream, &[num(1.), yes, yes, num(5.), num(2.), num(3.)])?;
    assert!(stream.nodelay()? && sock.keepalive()?);
    assert_eq!(sock.tcp_keepalive_time()?, Duration::from_secs(5));
    assert_eq!(sock.tcp_keepalive_interval()?, Duration::from_secs(2));
    assert_eq!(sock.tcp_keepalive_retries()?, 3);
    socket_options(&stream, &[num(1.), no, yes])?;
    assert!(!stream.nodelay()? && sock.keepalive()?);
    assert_eq!(sock.tcp_keepalive_interval()?, Duration::from_secs(1));
    assert_eq!(sock.tcp_keepalive_retries()?, 10);
    socket_options(&stream, &[num(1.), Value::UNDEFINED, no])?;
    assert!(!sock.keepalive()?);
    Ok(())
}
