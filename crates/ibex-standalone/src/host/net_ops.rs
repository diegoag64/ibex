//! Feature-gated `+net` outbound `fetch()` transport (`LLP 0019`, Panel Choice `B1-tokio/hyper`).
//!
//! Architecture:
//! - Lazily spawns ONE dedicated background `tokio` (`current_thread`) I/O thread on first
//!   `fetch()` call so non-network runs pay **0 ms** reactor startup.
//! - Uses `hyper` HTTP/1.1 client + `tokio_rustls` (`ring` backend) + `rustls_platform_verifier`
//!   (native OS CA store on macOS Security.framework / Windows CryptoAPI / Linux system bundle).
//! - Honors `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, and `NO_PROXY` env vars (including HTTP
//!   `CONNECT` tunneling for HTTPS through HTTP proxies).
//! - Implements single-hop WHATWG Fetch redirects (`follow`/`manual`/`error`, max 20 hops),
//!   `AbortSignal` mid-flight cancellation, incremental HTTP content decoding,
//!   and wire-level streaming `Response.body` via `ibex-web-core`'s
//!   `make_streaming_fetch_response` + `http_stream_deliver_*` bridge!

use super::EVENT_LOOP;
use super::event_loop::HostEvent;
mod decoding;
mod upload;
use http::Uri;
use http_body_util::{BodyExt, Either, Full};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use ibex_value::Value;
use ibex_vm::object::put_own_prop_unchecked;
use ibex_vm::{HostPromise, HostRoot, Vm, VmError, alloc_external_native_fn};
use ibex_web_core::{
    AbortHookId, HttpStreamHostActions, aborted_signal_reason, extract_streaming_fetch_request,
    http_stream_deliver_chunk_owned, http_stream_deliver_close, http_stream_deliver_error,
    make_streaming_fetch_response, register_abort_hook, set_http_stream_host, unregister_abort_hook,
};
use ibex_web_data::{Headers, HttpMethod, HttpRequest, HttpResponse, RedirectMode};
use rustls::ClientConfig;
use rustls_pki_types::ServerName;
use rustls_platform_verifier::BuilderVerifierExt;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::env;
use std::fs::File;
use std::future::Future;
use std::io::BufReader as StdBufReader;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::{Notify, mpsc as tokio_mpsc, oneshot};
use tokio_rustls::TlsConnector;

pub const OP_GLOBAL_FETCH: u16 = 80;
pub const OP_IP_FAMILY: u16 = 81;
pub const OP_FETCH_UPLOAD: u16 = 153;
const MAX_REDIRECTS: usize = 20;
const MAX_COMPRESSED_FETCH_BYTES: usize = 64 * 1024 * 1024;
const MAX_DECOMPRESSED_FETCH_BYTES: usize = 128 * 1024 * 1024;
const MAX_STREAM_PULL_WINDOW: usize = 256 * 1024;
const STREAM_DELIVER_CHUNK_CAP: usize = 64 * 1024;
const MAX_PROXY_CONNECT_HEADER_LINES: usize = 128;
const MAX_PROXY_CONNECT_HEADER_BYTES: usize = 64 * 1024;
const POOL_MAX_IDLE_PER_KEY: usize = 6;
const POOL_MAX_TOTAL_IDLE: usize = 32;
const POOL_IDLE_TTL: Duration = Duration::from_secs(60);

/// Events delivered from the dedicated Tokio network thread to the single-threaded VM EventLoop.
pub enum NetEvent {
    UploadPull { id: u64, hop: u32, reply: upload::Reply },
    UploadDone { id: u64 },
    UploadFailed { id: u64, reason: HostRoot },
    Headers {
        id: u64,
        head: HttpResponse,
        has_body: bool,
    },
    Chunk {
        id: u64,
        bytes: Vec<u8>,
    },
    Close {
        id: u64,
    },
    Error {
        id: u64,
        message: String,
    },
}

/// Bounded pull-credit gate bridging JS `ReadableStream.pull()` to Tokio hyper reads (`LLP 0025` §6).
///
/// @ref LLP 0025#6-phase-0-concrete-ibex-standalone-plumbing — pull-driven HTTP stream backpressure
struct StreamPullGate {
    credit: AtomicUsize,
    notify: Notify,
}

impl StreamPullGate {
    fn new() -> Self {
        Self {
            credit: AtomicUsize::new(0),
            notify: Notify::new(),
        }
    }

    fn grant(&self, bytes: usize) {
        // Pipeline up to 128 KiB per active pull (hard-capped at MAX_STREAM_PULL_WINDOW = 256 KiB)
        // so Tokio reads ahead while JS scans, eliminating 16 KiB lock-step ping-pongs (`LLP 0026.001` §2.1).
        let add = bytes.max(128 * 1024);
        let mut cur = self.credit.load(Ordering::Acquire);
        loop {
            let next = cur.saturating_add(add).min(MAX_STREAM_PULL_WINDOW);
            match self
                .credit
                .compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => {
                    if next > cur {
                        self.notify.notify_one();
                    }
                    break;
                }
                Err(actual) => cur = actual,
            }
        }
    }

    fn consume(&self, sent: usize) {
        let mut cur = self.credit.load(Ordering::Acquire);
        loop {
            let next = cur.saturating_sub(sent);
            match self
                .credit
                .compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => break,
                Err(actual) => cur = actual,
            }
        }
    }

    async fn wait_for_credit(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.credit.load(Ordering::Acquire) > 0 {
                return;
            }
            notified.await;
        }
    }
}

struct NetTaskCmd {
    policy: Option<Arc<crate::capabilities::Policy>>,
    id: u64,
    req: HttpRequest,
    upload: Option<upload::Upload>,
    cancel_rx: oneshot::Receiver<()>,
    pull_gate: Arc<StreamPullGate>,
    event_tx: std::sync::mpsc::Sender<HostEvent>,
}

// @ref LLP 0019.003#47-node-and-web-streams — keep the signal alive
// through header settlement. Response streams and uploads have their own
// observers and can outlive this registration.
struct FetchSignal {
    root: HostRoot,
    hook: AbortHookId,
}

impl FetchSignal {
    fn release(self, vm: &mut Vm) -> Option<Value> {
        unregister_abort_hook(self.hook);
        let signal = vm.read_host_root(&self.root);
        vm.unpin_host_root(self.root);
        signal
    }
}

struct PendingFetch {
    promise: Option<HostPromise>,
    upload: Option<upload::Reader>,
    signal: Option<FetchSignal>,
    headers_delivered: bool,
    body_refed: bool,
    streaming: bool,
}

thread_local! {
    static PENDING_FETCHES: RefCell<HashMap<u64, PendingFetch>> = RefCell::new(HashMap::new());
}

enum NetWorkerMsg {
    Fetch(NetTaskCmd),
    Spawn(Pin<Box<dyn Future<Output = ()> + Send + 'static>>),
}

static NEXT_FETCH_ID: AtomicU64 = AtomicU64::new(1);
static NET_CMD_TX: OnceLock<tokio_mpsc::UnboundedSender<NetWorkerMsg>> = OnceLock::new();
static CANCEL_MAP: OnceLock<Mutex<HashMap<u64, oneshot::Sender<()>>>> = OnceLock::new();
static PULL_MAP: OnceLock<Mutex<HashMap<u64, Arc<StreamPullGate>>>> = OnceLock::new();
static TLS_CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();

fn cancel_map() -> &'static Mutex<HashMap<u64, oneshot::Sender<()>>> {
    CANCEL_MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn pull_map() -> &'static Mutex<HashMap<u64, Arc<StreamPullGate>>> {
    PULL_MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn trigger_cancel(id: u64) {
    pull_map().lock().unwrap().remove(&id);
    if let Some(tx) = cancel_map().lock().unwrap().remove(&id) {
        let _ = tx.send(());
    }
}

// @ref LLP 0019.004#5-where-to-enforce — never inherit a compatibility TLS cache.
pub(super) fn restricted_tls() -> Result<Arc<ClientConfig>, String> {
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(rustls::DEFAULT_VERSIONS)
        .map_err(|e| e.to_string())?;
    Ok(Arc::new(
        builder
            .with_platform_verifier()
            .map_err(|e| e.to_string())?
            .with_no_client_auth(),
    ))
}

pub(crate) fn tls_config() -> Result<Arc<ClientConfig>, String> {
    if let Some(cfg) = TLS_CONFIG.get() {
        return Ok(cfg.clone());
    }
    let config = client_builder(None, rustls::DEFAULT_VERSIONS)?.with_no_client_auth();
    let arc = Arc::new(config);
    let _ = TLS_CONFIG.set(arc.clone());
    Ok(arc)
}

// @ref LLP 0019.003#52-http-client — explicit contexts and ordinary TLS
// clients share the same trust policy. An explicit CA replaces the defaults.
pub(super) fn client_builder(
    ca: Option<&str>,
    versions: &[&'static rustls::SupportedProtocolVersion],
) -> Result<rustls::ConfigBuilder<ClientConfig, rustls::client::WantsClientCert>, String> {
    use rustls_pki_types::{CertificateDer, pem::PemObject};
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(versions)
        .map_err(|e| format!("TLS protocol versions error: {e}"))?;
    if let Some(pem) = ca {
        let mut store = rustls::RootCertStore::empty();
        for der in CertificateDer::pem_slice_iter(pem.as_bytes()) {
            let cert = der.map_err(|e| format!("Invalid CA PEM: {e}"))?;
            store
                .add(cert)
                .map_err(|e| format!("Invalid CA certificate: {e}"))?;
        }
        return Ok(builder.with_root_certificates(store));
    }

    // Honor SSL_CERT_FILE / NODE_EXTRA_CA_CERTS custom PEM bundles when configured.
    let extra_ca_path = crate::capabilities::ambient("NODE_EXTRA_CA_CERTS")
        .or_else(|| crate::capabilities::ambient("SSL_CERT_FILE"))
        .filter(|s| !s.trim().is_empty());

    if let Some(ca_path) = extra_ca_path {
        let f = File::open(&ca_path).map_err(|e| format!("open CA bundle {ca_path}: {e}"))?;
        let mut rd = StdBufReader::new(f);
        let mut store = rustls::RootCertStore::empty();
        for cert in CertificateDer::pem_reader_iter(&mut rd) {
            let der = cert.map_err(|e| format!("parse CA PEM {ca_path}: {e}"))?;
            let _ = store.add(der);
        }
        Ok(builder.with_root_certificates(store))
    } else {
        builder
            .with_platform_verifier()
            .map_err(|e| format!("platform TLS verifier init error: {e}"))
    }
}

fn net_worker_tx() -> &'static tokio_mpsc::UnboundedSender<NetWorkerMsg> {
    NET_CMD_TX.get_or_init(|| {
        let (tx, mut rx) = tokio_mpsc::unbounded_channel::<NetWorkerMsg>();
        thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .enable_time()
                .build()
                .expect("failed to build ibex-standalone tokio current_thread runtime");
            rt.block_on(async move {
                let local = tokio::task::LocalSet::new();
                local
                    .run_until(async move {
                        while let Some(msg) = rx.recv().await {
                            match msg {
                                NetWorkerMsg::Fetch(cmd) => {
                                    tokio::task::spawn_local(async move {
                                        run_fetch_task(cmd).await;
                                    });
                                }
                                NetWorkerMsg::Spawn(fut) => {
                                    tokio::task::spawn_local(fut);
                                }
                            }
                        }
                    })
                    .await;
            });
        });
        tx
    })
}

pub(crate) fn net_runtime_spawn<F>(fut: F)
where
    F: Future<Output = ()> + Send + 'static,
{
    let _ = net_worker_tx().send(NetWorkerMsg::Spawn(Box::pin(fut)));
}

struct StandaloneStreamActions;
impl HttpStreamHostActions for StandaloneStreamActions {
    fn on_pull(&mut self, stream_id: u64, max_bytes: usize) {
        let needs_ref = PENDING_FETCHES.with(|m| {
            let mut map = m.borrow_mut();
            if let Some(pf) = map.get_mut(&stream_id)
                && !pf.body_refed
            {
                pf.body_refed = true;
                return true;
            }
            false
        });
        if needs_ref {
            EVENT_LOOP.with(|el| el.borrow_mut().inc_net());
        }
        if let Some(gate) = pull_map().lock().unwrap().get(&stream_id).cloned() {
            gate.grant(max_bytes);
        }
    }
    fn on_cancel(&mut self, stream_id: u64, _reason: String) {
        trigger_cancel(stream_id);
    }
}

/// Install `globalThis.fetch` and register the streaming body host sink on `vm`.
pub fn install_net_fetch(vm: &mut Vm, mod_id: u16) -> Result<(), VmError> {
    let stale_ids: Vec<u64> = PENDING_FETCHES.with(|m| {
        let mut map = m.borrow_mut();
        let ids: Vec<u64> = map.keys().copied().collect();
        map.clear();
        ids
    });
    for id in stale_ids {
        trigger_cancel(id);
    }
    set_http_stream_host(vm, Some(Box::new(StandaloneStreamActions)));
    let fn_ptr =
        alloc_external_native_fn(vm, "fetch", mod_id, OP_GLOBAL_FETCH).map_err(|_| VmError::OutOfMemory)?;
    let atom = vm.roots.atoms.intern("fetch");
    let g = vm.roots.intrinsics.global_obj;
    put_own_prop_unchecked(vm, g, atom, Value::from_object(fn_ptr)).map_err(|_| VmError::OutOfMemory)?;
    Ok(())
}

/// Node accepts a zone on an IPv6 address, but not on IPv4.
fn parse_ip(address: &str) -> Option<std::net::IpAddr> {
    let Some((ip, zone)) = address.split_once('%') else {
        return address.parse().ok();
    };
    if zone.is_empty()
        || !zone
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b':' | b'-'))
    {
        return None;
    }
    ip.parse().ok().map(std::net::IpAddr::V6)
}

pub fn dispatch_net(vm: &mut Vm, args: &[Value], op: u16) -> Result<Value, Value> {
    if op == OP_FETCH_UPLOAD {
        upload::deliver(vm, args);
        return Ok(Value::UNDEFINED);
    }
    if op == OP_IP_FAMILY {
        let value = args.first().copied().unwrap_or(Value::UNDEFINED);
        let address = ibex_vm::coerce::to_string_val(vm, value)?;
        let ip = parse_ip(&address);
        // @ref LLP 0019.003#51-duplex-tcp — retain every bit of an IPv6
        // literal. SocketAddress and isIP must agree about valid inputs.
        if args.get(1).and_then(|v| v.as_bool()) == Some(true) {
            let Some(ip) = ip else { return Ok(Value::NULL) };
            let bits = match ip {
                std::net::IpAddr::V4(ip) => u128::from(ip.to_ipv6_mapped()),
                std::net::IpAddr::V6(ip) => u128::from(ip),
            };
            return super::alloc_str_array(vm, &[ip.to_string(), bits.to_string()]);
        }
        return Ok(Value::from_f64(match ip {
            Some(std::net::IpAddr::V4(_)) => 4.,
            Some(std::net::IpAddr::V6(_)) => 6.,
            None => 0.,
        }));
    }
    if op != OP_GLOBAL_FETCH {
        return Ok(Value::UNDEFINED);
    }
    let (req, signal_opt, reader) = match extract_streaming_fetch_request(vm, args) {
        Ok(request) => request,
        Err(reason) => {
            // Request throws synchronously. fetch consumes that exception
            // and returns a rejected Promise to the calling frame.
            use ibex_vm::abi::{DISPATCH_OK, DISPATCH_THROW};
            if vm.state.status == DISPATCH_THROW {
                vm.state.status = DISPATCH_OK;
                vm.roots.pending_exception = Value::UNDEFINED;
                vm.state.exception = Value::UNDEFINED;
                vm.clear_diagnostics();
            } else if vm.state.status != DISPATCH_OK {
                return Err(reason);
            }
            // @ref LLP 0019.003#47-node-and-web-streams — propagate a
            // synchronous failure through Fetch's promise reaction.
            let rejected = ibex_vm::promise::builtin_promise_reject(vm, &[reason])?;
            return ibex_vm::promise::builtin_promise_then(vm, rejected, &[]);
        }
    };
    // @ref LLP 0019.003#31-paths — reuse request validation and return the
    // local response promise before registering any network work.
    if req.url.starts_with("blob:") {
        let mut scope = vm.root_scope();
        let signal = scope.root(signal_opt.unwrap_or(Value::UNDEFINED));
        let web = ibex_web_core::stream_access(scope.vm());
        let key = scope.vm().roots.atoms.intern("fetchObjectURL");
        let fetch = ibex_vm::object::get_prop_by_atom(scope.vm(), web, key);
        if fetch.is_undefined() {
            return Err(scope.vm().make_type_error("Object URLs are unavailable"));
        }
        let fetch = scope.root(fetch);
        let url = super::alloc_str_val(scope.vm(), &req.url)?;
        let url = scope.root(url);
        let range = match req.headers.get("range") {
            Ok(Some(text)) => super::alloc_str_val(scope.vm(), &text)?,
            _ => Value::UNDEFINED,
        };
        let args = [scope.get(url), Value::from_bool(req.method.as_str() == "GET"), range, scope.get(signal)];
        let callback = scope.get(fetch);
        return scope.vm().call_value(callback, Value::UNDEFINED, &args);
    }
    // @ref LLP 0005.001#tier-3--persistent-hostroot-hostpromise-bounded-overdraw-fuel-and-idle-drain-cratesibex-vmsrchostrs — creating the Promise can move both objects.
    let (promise_val, host_promise, signal_opt, reader, replayable) = {
        let mut scope = vm.root_scope();
        let signal = signal_opt.map(|v| scope.root(v));
        let reader = reader.map(|v| scope.root(v));
        let replayable = reader.is_some_and(|root| {
            let key = scope.vm().roots.atoms.intern("replayable");
            let callback = scope.get(root);
            ibex_vm::object::get_prop_by_atom(scope.vm(), callback, key).as_bool() == Some(true)
        });
        let (value, hp) = scope.vm().create_host_promise(0)
            .map_err(|_| scope.vm().make_type_error("OOM creating fetch Promise"))?;
        (value, hp, signal.map(|h| scope.get(h)), reader.map(|h| scope.get(h)), replayable)
    };
    let r_p = vm.push_root(promise_val);
    let id = NEXT_FETCH_ID.fetch_add(1, Ordering::Relaxed);
    let upload = reader.map(|callback| upload::Reader::new(vm, callback, signal_opt, id));

    let (cancel_tx, cancel_rx) = oneshot::channel();
    cancel_map().lock().unwrap().insert(id, cancel_tx);
    let pull_gate = Arc::new(StreamPullGate::new());
    pull_map().lock().unwrap().insert(id, pull_gate.clone());
    let signal = signal_opt.and_then(|sig| {
        let hook = register_abort_hook(vm, sig, Box::new(move || trigger_cancel(id))).ok()?;
        Some(FetchSignal { root: vm.pin_host_root(sig, 0), hook })
    });

    let has_upload = upload.is_some();
    PENDING_FETCHES.with(|m| {
        m.borrow_mut().insert(
            id,
            PendingFetch {
                promise: Some(host_promise),
                upload,
                signal,
                headers_delivered: false,
                body_refed: false,
                streaming: false,
            },
        );
    });

    let event_tx = EVENT_LOOP.with(|el| {
        let mut el = el.borrow_mut();
        el.inc_net();
        el.sender()
    });

    let _ = net_worker_tx().send(NetWorkerMsg::Fetch(NetTaskCmd {
        policy: crate::capabilities::current(),
        id,
        req,
        upload: has_upload.then(|| upload::Upload::new(id, event_tx.clone(), replayable)),
        cancel_rx,
        pull_gate,
        event_tx,
    }));

    let out = vm.root_at(r_p);
    vm.pop_roots(r_p);
    Ok(out)
}

/// Apply one `NetEvent` on the VM thread inside `EventLoop::run_until_idle`.
pub fn handle_net_event(vm: &mut Vm, ev: NetEvent) -> Result<(), VmError> {
    match ev {
        NetEvent::UploadPull { id, hop, reply } => upload::pull(vm, id, hop, reply),
        NetEvent::UploadDone { id } => upload::done(vm, id),
        NetEvent::UploadFailed { id, reason } => {
            let hp = PENDING_FETCHES.with(|m| m.borrow_mut().get_mut(&id)?.promise.take());
            let error = vm.read_host_root(&reason);
            vm.unpin_host_root(reason);
            if let (Some(hp), Some(error)) = (hp, error) {
                vm.reject_host_promise(&hp, error)?;
            }
        }
        NetEvent::Headers { id, head, has_body } => {
            let (hp_opt, sig_root, had_header_ref) = PENDING_FETCHES.with(|m| {
                let mut map = m.borrow_mut();
                if let Some(pf) = map.get_mut(&id) {
                    let had_ref = !pf.headers_delivered;
                    pf.headers_delivered = true;
                    pf.streaming = has_body;
                    let sig = pf.signal.take();
                    let hp = pf.promise.take();
                    if !has_body && pf.upload.is_none() {
                        map.remove(&id);
                    }
                    (hp, sig, had_ref)
                } else {
                    (None, None, false)
                }
            });
            let sig_val = sig_root.and_then(|signal| signal.release(vm));
            if had_header_ref {
                EVENT_LOOP.with(|el| el.borrow_mut().dec_net());
            }
            if !has_body {
                cancel_map().lock().unwrap().remove(&id);
                pull_map().lock().unwrap().remove(&id);
            }
            if let Some(hp) = hp_opt {
                // The signal can fire after the worker has queued headers
                // but before the VM has delivered them to the caller.
                if let Some(sig) = sig_val
                    && let Some(reason) = aborted_signal_reason(vm, sig)?
                {
                    return vm.reject_host_promise(&hp, reason);
                }
                let resp_val = if has_body {
                    make_streaming_fetch_response(vm, id, &head, sig_val)?
                } else {
                    ibex_web_core::make_fetch_response(vm, &head)?
                };
                vm.resolve_host_promise(&hp, resp_val)?;
            }
        }
        NetEvent::Chunk { id, bytes } => {
            let _ = http_stream_deliver_chunk_owned(vm, id, bytes);
        }
        NetEvent::Close { id } => {
            let had_ref = PENDING_FETCHES.with(|m| {
                let mut map = m.borrow_mut();
                let Some(pf) = map.get_mut(&id) else { return false };
                let had_ref = !pf.headers_delivered || pf.body_refed;
                pf.streaming = false;
                if pf.upload.is_none() {
                    map.remove(&id);
                }
                had_ref
            });
            cancel_map().lock().unwrap().remove(&id);
            pull_map().lock().unwrap().remove(&id);
            if had_ref {
                EVENT_LOOP.with(|el| el.borrow_mut().dec_net());
            }
            let _ = http_stream_deliver_close(vm, id);
        }
        NetEvent::Error { id, message } => {
            let pf_opt = PENDING_FETCHES.with(|m| m.borrow_mut().remove(&id));
            cancel_map().lock().unwrap().remove(&id);
            pull_map().lock().unwrap().remove(&id);
            if pf_opt
                .as_ref()
                .is_some_and(|pf| !pf.headers_delivered || pf.body_refed)
            {
                EVENT_LOOP.with(|el| el.borrow_mut().dec_net());
            }
            if let Some(pf) = pf_opt {
                if let Some(reader) = pf.upload {
                    reader.finish(vm);
                }
                let signal = pf.signal.and_then(|signal| signal.release(vm));
                if let Some(hp) = pf.promise {
                    let reason = match signal {
                        Some(sig) => aborted_signal_reason(vm, sig)?,
                        None => None,
                    };
                    let err = reason.unwrap_or_else(|| {
                        if message.starts_with("ERR_ACCESS_DENIED:") {
                            crate::capabilities::error(vm, "net.fetch")
                        } else {
                            vm.make_type_error(&message)
                        }
                    });
                    vm.reject_host_promise(&hp, err)?;
                } else if pf.streaming {
                    let err = vm.make_type_error(&message);
                    let _ = http_stream_deliver_error(vm, id, err);
                }
            }
        }
    }
    Ok(())
}

fn should_bypass_proxy(host: &str) -> bool {
    let no_proxy = env::var("NO_PROXY")
        .or_else(|_| env::var("no_proxy"))
        .unwrap_or_default();
    if no_proxy.trim().is_empty() {
        return false;
    }
    let h = host.to_ascii_lowercase();
    for entry in no_proxy.split(',') {
        let e = entry.trim().to_ascii_lowercase();
        if e.is_empty() {
            continue;
        }
        if e == "*" {
            return true;
        }
        let pat = e.trim_start_matches('.');
        if h == pat || h.ends_with(&format!(".{pat}")) {
            return true;
        }
    }
    false
}

fn proxy_for_scheme(scheme: &str, host: &str) -> Option<String> {
    if should_bypass_proxy(host) {
        return None;
    }
    let var = if scheme == "https" {
        env::var("HTTPS_PROXY")
            .or_else(|_| env::var("https_proxy"))
            .or_else(|_| env::var("ALL_PROXY"))
            .or_else(|_| env::var("all_proxy"))
    } else {
        env::var("HTTP_PROXY")
            .or_else(|_| env::var("http_proxy"))
            .or_else(|_| env::var("ALL_PROXY"))
            .or_else(|_| env::var("all_proxy"))
    };
    var.ok().filter(|s| !s.trim().is_empty())
}

async fn connect_via_http_proxy(proxy_url: &str, target_host: &str, target_port: u16) -> Result<TcpStream, String> {
    let puri: Uri = proxy_url
        .parse()
        .map_err(|e| format!("invalid proxy URL {proxy_url}: {e}"))?;
    let phost = puri.host().ok_or_else(|| "proxy URL missing host".to_string())?;
    let pport = puri.port_u16().unwrap_or(8080);
    let mut stream = TcpStream::connect((phost, pport))
        .await
        .map_err(|e| format!("proxy connect {phost}:{pport}: {e}"))?;
    let req = format!(
        "CONNECT {target_host}:{target_port} HTTP/1.1\r\nHost: {target_host}:{target_port}\r\n\r\n"
    );
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| format!("proxy CONNECT write: {e}"))?;
    let mut reader = BufReader::new(&mut stream);
    let mut status_line = String::new();
    let mut total_bytes = 0usize;
    let n = reader
        .read_line(&mut status_line)
        .await
        .map_err(|e| format!("proxy CONNECT read: {e}"))?;
    total_bytes += n;
    if total_bytes > MAX_PROXY_CONNECT_HEADER_BYTES {
        return Err("proxy CONNECT response header too large".to_string());
    }
    let mut parts = status_line.split_ascii_whitespace();
    let proto_ok = parts
        .next()
        .is_some_and(|p| p.eq_ignore_ascii_case("HTTP/1.1") || p.eq_ignore_ascii_case("HTTP/1.0"));
    let code_ok = parts.next() == Some("200");
    if !proto_ok || !code_ok {
        return Err(format!("proxy CONNECT rejected: {}", status_line.trim()));
    }
    for _ in 0..MAX_PROXY_CONNECT_HEADER_LINES {
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .await
            .map_err(|e| format!("proxy CONNECT headers: {e}"))?;
        total_bytes += n;
        if total_bytes > MAX_PROXY_CONNECT_HEADER_BYTES {
            return Err("proxy CONNECT response headers too large".to_string());
        }
        if line == "\r\n" || line == "\n" || line.is_empty() {
            return Ok(stream);
        }
    }
    Err("proxy CONNECT response exceeded header limit".to_string())
}

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
struct PoolKey {
    scheme: String,
    host: String,
    port: u16,
    proxy: Option<String>,
}

type RequestBody = Either<Full<Bytes>, upload::Upload>;
type Http1Sender = hyper::client::conn::http1::SendRequest<RequestBody>;

struct IdleConn {
    sender: Http1Sender,
    returned_at: Instant,
}

#[derive(Default)]
struct ConnPool {
    idle: HashMap<PoolKey, VecDeque<IdleConn>>,
    total_idle: usize,
}

impl ConnPool {
    fn take(&mut self, key: &PoolKey) -> Option<Http1Sender> {
        let now = Instant::now();
        let queue = self.idle.get_mut(key)?;
        while let Some(entry) = queue.pop_back() {
            self.total_idle = self.total_idle.saturating_sub(1);
            if now.duration_since(entry.returned_at) <= POOL_IDLE_TTL && !entry.sender.is_closed() {
                if queue.is_empty() {
                    self.idle.remove(key);
                }
                return Some(entry.sender);
            }
        }
        self.idle.remove(key);
        None
    }

    fn put(&mut self, key: PoolKey, sender: Http1Sender) {
        if sender.is_closed() {
            return;
        }
        let now = Instant::now();
        // Opportunistically evict expired entries when approaching total cap.
        if self.total_idle >= POOL_MAX_TOTAL_IDLE {
            self.idle.retain(|_, q| {
                while let Some(front) = q.front() {
                    if now.duration_since(front.returned_at) > POOL_IDLE_TTL
                        || front.sender.is_closed()
                    {
                        q.pop_front();
                        self.total_idle = self.total_idle.saturating_sub(1);
                    } else {
                        break;
                    }
                }
                !q.is_empty()
            });
        }
        if self.total_idle >= POOL_MAX_TOTAL_IDLE {
            // Evict one oldest entry from any bucket.
            if let Some(evict_key) = self.idle.keys().next().cloned()
                && let Some(q) = self.idle.get_mut(&evict_key)
                && q.pop_front().is_some()
            {
                self.total_idle = self.total_idle.saturating_sub(1);
                if q.is_empty() {
                    self.idle.remove(&evict_key);
                }
            }
        }
        let q = self.idle.entry(key).or_default();
        while q.len() >= POOL_MAX_IDLE_PER_KEY {
            q.pop_front();
            self.total_idle = self.total_idle.saturating_sub(1);
        }
        q.push_back(IdleConn {
            sender,
            returned_at: now,
        });
        self.total_idle += 1;
    }
}

thread_local! {
    static HTTP_CONN_POOL: RefCell<ConnPool> = RefCell::new(ConnPool::default());
}

fn pool_take(key: &PoolKey) -> Option<Http1Sender> {
    HTTP_CONN_POOL.with(|p| p.borrow_mut().take(key))
}

fn pool_put(key: PoolKey, sender: Http1Sender) {
    HTTP_CONN_POOL.with(|p| p.borrow_mut().put(key, sender));
}

struct PooledSender {
    key: PoolKey,
    sender: Option<Http1Sender>,
    reusable: bool,
}

impl PooledSender {
    fn new(key: PoolKey, sender: Http1Sender, reusable: bool) -> Self {
        Self {
            key,
            sender: Some(sender),
            reusable,
        }
    }

    fn return_if_reusable(mut self) {
        if self.reusable
            && let Some(mut sender) = self.sender.take()
            && !sender.is_closed()
        {
            let key = self.key.clone();
            tokio::task::spawn_local(async move {
                // Only re-pool once the connection task confirms it is ready for the next request.
                if sender.ready().await.is_ok() && !sender.is_closed() {
                    pool_put(key, sender);
                }
            });
        }
    }
}

async fn dial_http1(
    scheme: &str,
    host: &str,
    port: u16,
    proxy: Option<&str>,
    pinned: Option<std::net::SocketAddr>,
) -> Result<Http1Sender, String> {
    if scheme == "https" {
        let tcp = if let Some(addr) = pinned {
            TcpStream::connect(addr).await.map_err(|e| e.to_string())?
        } else if let Some(px) = proxy {
            connect_via_http_proxy(px, host, port).await?
        } else {
            TcpStream::connect((host, port))
                .await
                .map_err(|e| format!("TCP connect {host}:{port}: {e}"))?
        };
        let _ = tcp.set_nodelay(true);
        let tls_cfg = if pinned.is_some() {
            restricted_tls()?
        } else {
            tls_config()?
        };
        let connector = TlsConnector::from(tls_cfg);
        let server_name = ServerName::try_from(host.to_string())
            .map_err(|_| format!("invalid TLS server name: {host}"))?;
        let tls_stream = connector
            .connect(server_name, tcp)
            .await
            .map_err(|e| format!("TLS handshake {host}: {e}"))?;
        let io = TokioIo::new(tls_stream);
        let (sender, conn) = hyper::client::conn::http1::handshake(io)
            .await
            .map_err(|e| format!("HTTP/1.1 handshake: {e}"))?;
        tokio::task::spawn_local(async move {
            let _ = conn.await;
        });
        Ok(sender)
    } else {
        let tcp = if let Some(px) = proxy {
            let puri: Uri = px.parse().map_err(|e| format!("invalid proxy URL: {e}"))?;
            let phost = puri.host().ok_or_else(|| "proxy missing host".to_string())?;
            let pport = puri.port_u16().unwrap_or(8080);
            TcpStream::connect((phost, pport))
                .await
                .map_err(|e| format!("proxy connect {phost}:{pport}: {e}"))?
        } else {
            TcpStream::connect((host, port))
                .await
                .map_err(|e| format!("TCP connect {host}:{port}: {e}"))?
        };
        let _ = tcp.set_nodelay(true);
        let io = TokioIo::new(tcp);
        let (sender, conn) = hyper::client::conn::http1::handshake(io)
            .await
            .map_err(|e| format!("HTTP/1.1 handshake: {e}"))?;
        tokio::task::spawn_local(async move {
            let _ = conn.await;
        });
        Ok(sender)
    }
}

fn build_hyper_request(
    method: &str,
    https: bool,
    req_target: &str,
    host_header: &str,
    req_headers: &Headers,
    body: RequestBody,
) -> Result<(hyper::Request<RequestBody>, bool), String> {
    let mut builder = hyper::Request::builder()
        .method(method)
        .uri(req_target)
        .header("host", host_header)
        .header("user-agent", "ibex-standalone/0.1");

    let mut req_closes = false;
    for (k, v) in req_headers.raw_entries() {
        if k.eq_ignore_ascii_case("host") {
            continue;
        }
        if k.eq_ignore_ascii_case("connection") && v.to_ascii_lowercase().contains("close") {
            req_closes = true;
        }
        builder = builder.header(k.as_str(), v.as_str());
    }
    // A range requests the original representation. Keep caller-provided
    // codings and append identity just as Node does for an explicit range.
    if req_headers.has("range").unwrap_or(false) {
        builder = builder.header("accept-encoding", "identity");
    } else if !req_headers.has("accept-encoding").unwrap_or(false) {
        let encodings = if https && cfg!(feature = "zlib") {
            "br, gzip, deflate, zstd"
        } else {
            "gzip, deflate"
        };
        builder = builder.header("accept-encoding", encodings);
    }

    if matches!(body, Either::Right(_)) && !req_headers.has("content-length").unwrap_or(false) {
        builder = builder.header("transfer-encoding", "chunked");
    }
    let hreq = builder
        .body(body)
        .map_err(|e| format!("failed to build HTTP request: {e}"))?;
    Ok((hreq, req_closes))
}

async fn send_single_hop(
    policy: Option<&crate::capabilities::Policy>,
    method: &str,
    url: &str,
    req_headers: &Headers,
    body_bytes: Option<Bytes>,
    mut upload: Option<upload::Upload>,
) -> Result<(u16, String, Headers, hyper::body::Incoming, PooledSender), String> {
    let uri: Uri = url
        .parse()
        .map_err(|e| format!("TypeError: invalid URL {url}: {e}"))?;
    let scheme = uri.scheme_str().unwrap_or("http");
    if scheme != "http" && scheme != "https" {
        return Err(format!("unsupported URL scheme: {scheme}"));
    }
    let host = uri
        .host()
        .ok_or_else(|| format!("URL missing host: {url}"))?
        .to_string();
    let default_port = if scheme == "https" { 443 } else { 80 };
    let port = uri.port_u16().unwrap_or(default_port);
    let host_header = if uri.port_u16().is_some() {
        format!("{host}:{port}")
    } else {
        host.clone()
    };

    let pinned = if let Some(p) = policy {
        Some(
            super::permissions::fetch_peer(p, &uri, method, req_headers, || {
                tokio::net::lookup_host((host.as_str(), port))
            })
            .await?,
        )
    } else {
        None
    };
    let proxy = if policy.is_some() {
        None
    } else {
        proxy_for_scheme(scheme, &host)
    };
    let path_and_query = uri.path_and_query().map(|pq| pq.as_str()).unwrap_or("/");
    let req_target = if scheme == "http" && proxy.is_some() {
        url.to_string()
    } else {
        path_and_query.to_string()
    };

    let pool_key = PoolKey {
        scheme: scheme.to_ascii_lowercase(),
        host: host.to_ascii_lowercase(),
        port,
        proxy: proxy.clone(),
    };

    // A stale idle socket is harmless until send_request takes the body.
    // Afterwards only a buffered body can be sent again.
    let streaming = upload.is_some();
    let (resp, sender, req_closes) = loop {
        let (mut sender, pooled) = if policy.is_none()
            && let Some(mut saved) = pool_take(&pool_key)
        {
            if saved.ready().await.is_err() {
                continue;
            }
            (saved, true)
        } else {
            (
                dial_http1(scheme, &host, port, proxy.as_deref(), pinned).await?,
                false,
            )
        };
        let body = match upload.take() {
            Some(reader) => Either::Right(reader),
            None => Either::Left(Full::new(body_bytes.clone().unwrap_or_default())),
        };
        let (hreq, closes) = build_hyper_request(
            method, scheme == "https", &req_target, &host_header, req_headers, body,
        )?;
        match sender.send_request(hreq).await {
            Ok(resp) => break (resp, sender, closes),
            Err(_) if pooled && !streaming => continue,
            Err(e) => return Err(format!("HTTP request failed: {e}")),
        }
    };

    let status = resp.status().as_u16();
    let status_text = resp.status().canonical_reason().unwrap_or("").to_string();
    let mut resp_closes = resp.version() == http::Version::HTTP_10;
    let mut out_headers = Headers::new();
    for (k, v) in resp.headers() {
        if let Ok(vs) = v.to_str() {
            if k.as_str().eq_ignore_ascii_case("connection")
                && vs.to_ascii_lowercase().contains("close")
            {
                resp_closes = true;
            }
            let _ = out_headers.append(k.as_str(), vs);
        }
    }
    let pooled = PooledSender::new(
        pool_key,
        sender,
        policy.is_none() && !req_closes && !resp_closes,
    );
    Ok((status, status_text, out_headers, resp.into_body(), pooled))
}

fn url_origin(url: &str) -> Option<(String, String, u16)> {
    let uri: Uri = url.parse().ok()?;
    let scheme = uri.scheme_str()?.to_ascii_lowercase();
    let host = uri.host()?.to_ascii_lowercase();
    let default_port = if scheme == "https" { 443 } else { 80 };
    let port = uri.port_u16().unwrap_or(default_port);
    Some((scheme, host, port))
}

fn resolve_redirect_url(base: &str, location: &str) -> Result<String, String> {
    if location.starts_with("http://") || location.starts_with("https://") {
        return Ok(location.to_string());
    }
    let bu: Uri = base
        .parse()
        .map_err(|e| format!("invalid base URL {base}: {e}"))?;
    let scheme = bu.scheme_str().unwrap_or("http");
    let auth = bu
        .authority()
        .ok_or_else(|| "base URL missing authority".to_string())?;
    if location.starts_with("//") {
        return Ok(format!("{scheme}:{location}"));
    }
    if location.starts_with('/') {
        return Ok(format!("{scheme}://{auth}{location}"));
    }
    let base_path = bu.path();
    let dir = match base_path.rfind('/') {
        Some(idx) => &base_path[..=idx],
        None => "/",
    };
    Ok(format!("{scheme}://{auth}{dir}{location}"))
}

async fn run_fetch_task(cmd: NetTaskCmd) {
    let NetTaskCmd {
        policy,
        id,
        req,
        mut upload,
        mut cancel_rx,
        pull_gate,
        event_tx,
    } = cmd;

    let mut cur_url = req.url.clone();
    let mut cur_method = req.method.as_str().to_string();
    let mut cur_headers = req.headers.clone();
    let mut cur_body = req.body.as_ref().map(|b| Bytes::copy_from_slice(b.as_slice()));
    let mut redirected = false;
    let mut hops = 0usize;

    let res = loop {
        let streaming = upload.is_some();
        let replay = upload.as_ref().and_then(upload::Upload::next_hop);
        let hop_fut = send_single_hop(
            policy.as_deref(),
            &cur_method,
            &cur_url,
            &cur_headers,
            cur_body.clone(),
            upload.take(),
        );
        let hop = tokio::select! {
            _ = &mut cancel_rx => {
                let _ = event_tx.send(HostEvent::Net(NetEvent::Error {
                    id,
                    message: "The operation was aborted".to_string(),
                }));
                return;
            }
            r = hop_fut => r,
        };

        let (status, status_text, headers, body, pooled) = match hop {
            Ok(v) => v,
            Err(e) => {
                let _ = event_tx.send(HostEvent::Net(NetEvent::Error { id, message: e }));
                return;
            }
        };

        let is_redirect = matches!(status, 301 | 302 | 303 | 307 | 308);
        if is_redirect {
            let loc = headers.get("location").ok().flatten();
            if let Some(loc_str) = loc {
                match req.redirect {
                    RedirectMode::Error => {
                        let _ = event_tx.send(HostEvent::Net(NetEvent::Error {
                            id,
                            message: "fetch failed: redirect mode is error".to_string(),
                        }));
                        return;
                    }
                    RedirectMode::Manual => break (status, status_text, headers, body, pooled),
                    RedirectMode::Follow => {
                        // @ref LLP 0019.003#47-node-and-web-streams —
                        // a caller-supplied stream has no replay source.
                        if streaming && replay.is_none() && status != 303 {
                            let _ = event_tx.send(HostEvent::Net(NetEvent::Error {
                                id, message: "fetch failed".into(),
                            }));
                            return;
                        }
                        hops += 1;
                        if hops > MAX_REDIRECTS {
                            let _ = event_tx.send(HostEvent::Net(NetEvent::Error {
                                id,
                                message: "fetch failed: too many redirects".to_string(),
                            }));
                            return;
                        }
                        let next_url = match resolve_redirect_url(&cur_url, &loc_str) {
                            Ok(u) => u,
                            Err(e) => {
                                let _ = event_tx
                                    .send(HostEvent::Net(NetEvent::Error { id, message: e }));
                                return;
                            }
                        };
                        let cross_origin = url_origin(&cur_url) != url_origin(&next_url);
                        cur_url = next_url;
                        redirected = true;
                        if status == 303 || ((status == 301 || status == 302) && cur_method == "POST") {
                            cur_method = HttpMethod::get().as_str().to_string();
                            cur_body = None;
                            for name in ["content-length", "content-type", "content-encoding",
                                         "content-language", "content-location", "transfer-encoding"] {
                                let _ = cur_headers.delete(name);
                            }
                        } else {
                            upload = replay;
                        }
                        if cross_origin {
                            let _ = cur_headers.delete("authorization");
                            let _ = cur_headers.delete("cookie");
                            let _ = cur_headers.delete("proxy-authorization");
                        }
                        continue;
                    }
                }
            }
        }
        break (status, status_text, headers, body, pooled);
    };

    let (status, status_text, headers, mut body, pooled) = res;
    let content_enc = headers
        .get("content-encoding")
        .ok()
        .flatten()
        .map(|s| s.to_ascii_lowercase());
    let is_head = cur_method.eq_ignore_ascii_case("HEAD");
    let has_body = !is_head && !ibex_web_data::is_null_body_status(status);
    // Preserve the wire headers, including the compressed Content-Length.
    let mut decoders = match content_enc.as_deref().filter(|_| has_body) {
        Some(value) => match decoding::response_decoders(value) {
            Ok(layers) => layers,
            Err(e) => {
                let _ = event_tx.send(HostEvent::Net(NetEvent::Error {
                    id,
                    message: e.to_string(),
                }));
                return;
            }
        },
        None => Vec::new(),
    };
    let head = HttpResponse {
        status,
        status_text,
        url: cur_url,
        redirected,
        headers,
        body: None,
    };

    if event_tx
        .send(HostEvent::Net(NetEvent::Headers { id, head, has_body }))
        .is_err()
    {
        return;
    }

    if !has_body {
        drop(body);
        pooled.return_if_reusable();
        return;
    }

    let mut compressed_bytes_read: usize = 0;

    loop {
        // Wait for JS consumer pull credit before reading the next frame from the TCP socket.
        tokio::select! {
            _ = &mut cancel_rx => {
                let _ = event_tx.send(HostEvent::Net(NetEvent::Error {
                    id,
                    message: "The operation was aborted".to_string(),
                }));
                return;
            }
            _ = pull_gate.wait_for_credit() => {}
        }

        let next_frame = tokio::select! {
            _ = &mut cancel_rx => {
                let _ = event_tx.send(HostEvent::Net(NetEvent::Error {
                    id,
                    message: "The operation was aborted".to_string(),
                }));
                return;
            }
            f = body.frame() => f,
        };
        match next_frame {
            Some(Ok(frame)) => {
                let Some(data) = frame.data_ref() else {
                    continue;
                };
                if data.is_empty() {
                    continue;
                }
                if !decoders.is_empty() {
                    compressed_bytes_read = compressed_bytes_read.saturating_add(data.len());
                    if compressed_bytes_read > MAX_COMPRESSED_FETCH_BYTES {
                        let _ = event_tx.send(HostEvent::Net(NetEvent::Error {
                            id,
                            message: format!(
                                "HTTP compressed response exceeded {MAX_COMPRESSED_FETCH_BYTES} byte limit"
                            ),
                        }));
                        return;
                    }
                }
                if !decoding::deliver(
                    id, data.clone(), &mut decoders, &pull_gate, &mut cancel_rx, &event_tx,
                )
                .await
                {
                    return;
                }
            }
            Some(Err(e)) => {
                let _ = event_tx.send(HostEvent::Net(NetEvent::Error {
                    id,
                    message: format!("HTTP body read error: {e}"),
                }));
                return;
            }
            None => {
                while !decoders.is_empty() {
                    let dec = decoders.remove(0);
                    match dec.finish() {
                        Ok(tail) => {
                            if !tail.is_empty()
                                && !decoding::deliver(
                                    id,
                                    tail.into(),
                                    &mut decoders,
                                    &pull_gate,
                                    &mut cancel_rx,
                                    &event_tx,
                                )
                                .await
                            {
                                return;
                            }
                        }
                        Err(e) => {
                            let _ = event_tx.send(HostEvent::Net(NetEvent::Error {
                                id,
                                message: format!("HTTP decompression failed: {e}"),
                            }));
                            return;
                        }
                    }
                }
                drop(body);
                pooled.return_if_reusable();
                let _ = event_tx.send(HostEvent::Net(NetEvent::Close { id }));
                return;
            }
        }
    }
}

async fn deliver_pull_gated(
    id: u64,
    bytes: Vec<u8>,
    pull_gate: &StreamPullGate,
    cancel_rx: &mut oneshot::Receiver<()>,
    event_tx: &std::sync::mpsc::Sender<HostEvent>,
) -> bool {
    if bytes.len() <= STREAM_DELIVER_CHUNK_CAP {
        let len = bytes.len();
        if event_tx
            .send(HostEvent::Net(NetEvent::Chunk { id, bytes }))
            .is_err()
        {
            return false;
        }
        pull_gate.consume(len);
        return true;
    }
    let mut off = 0usize;
    while off < bytes.len() {
        if off > 0 {
            tokio::select! {
                _ = &mut *cancel_rx => {
                    let _ = event_tx.send(HostEvent::Net(NetEvent::Error {
                        id,
                        message: "The operation was aborted".to_string(),
                    }));
                    return false;
                }
                _ = pull_gate.wait_for_credit() => {}
            }
        }
        let end = (off + STREAM_DELIVER_CHUNK_CAP).min(bytes.len());
        let slice = bytes[off..end].to_vec();
        let len = slice.len();
        if event_tx
            .send(HostEvent::Net(NetEvent::Chunk { id, bytes: slice }))
            .is_err()
        {
            return false;
        }
        pull_gate.consume(len);
        off = end;
    }
    true
}
