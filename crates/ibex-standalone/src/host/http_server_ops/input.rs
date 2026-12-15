//! Let a connection listener route a plain HTTP socket before Hyper consumes
//! its bytes. An adopted socket can receive the already-read prefix via JS.
//! @ref LLP 0019.003#5-http-server — native HTTP socket handoff
use super::*;
use std::task::ready;
use tokio::io::{AsyncRead, ReadBuf};

pub(super) struct Replay {
    budget: Arc<Semaphore>,
    sender: tokio_mpsc::Sender<Chunk>,
    release: Mutex<Option<oneshot::Sender<()>>>,
}

impl Replay {
    pub(super) fn received(&self) {
        self.release.lock().unwrap().take();
    }
}

struct Chunk {
    bytes: Bytes,
    permit: OwnedSemaphorePermit,
    shared: bool,
}

pub(super) fn replay(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
    let Some(connection) = HTTP_CONNECTIONS.with_borrow(|m| m.get(&id).cloned()) else {
        return Ok(Value::FALSE);
    };
    let Some(replay) = &connection.replay else {
        return Ok(Value::FALSE);
    };
    if args.get(1).is_some_and(|v| v.is_null()) {
        replay.received();
        return Ok(Value::TRUE);
    }
    let chunk = extract_bytes(vm, args.get(1).copied().unwrap_or(Value::UNDEFINED))?;
    if chunk.is_empty() {
        return Ok(Value::TRUE);
    }
    let units = chunk.len().div_ceil(BODY_BUDGET_UNIT);
    let Ok(permit) = replay.budget.clone().try_acquire_many_owned(units as u32) else {
        return Ok(Value::FALSE);
    };
    let shared = args.get(2).and_then(|v| v.as_bool()) == Some(true);
    Ok(Value::from_bool(
        replay
            .sender
            .try_send(Chunk {
                bytes: chunk.into(),
                permit,
                shared,
            })
            .is_ok(),
    ))
}

#[cfg(unix)]
pub(in crate::host) fn duplicate(id: u64) -> io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::AsFd;
    let stream = HTTP_CONNECTIONS.with_borrow(|m| {
        let c = m.get(&id)?;
        if c.tls.is_some() || c.h2 {
            return None;
        }
        c.tcp.upgrade()
    });
    stream
        .ok_or(io::ErrorKind::NotConnected)?
        .as_fd()
        .try_clone_to_owned()
}

pub(super) struct Input {
    id: u64,
    events: std::sync::mpsc::Sender<HostEvent>,
    ready: Option<oneshot::Receiver<bool>>,
    observe: bool,
    detached: bool,
    replay: Option<tokio_mpsc::Receiver<Chunk>>,
    release: Option<oneshot::Receiver<()>>,
    shared: bool,
    bytes: Bytes,
    permit: Option<OwnedSemaphorePermit>,
}

impl Input {
    pub(super) fn new(
        id: u64,
        events: std::sync::mpsc::Sender<HostEvent>,
        budget: Option<Arc<Semaphore>>,
    ) -> (Box<Self>, Option<Replay>, oneshot::Sender<bool>) {
        let (send, ready) = oneshot::channel();
        let mut replay = None;
        let mut release = None;
        let handle = budget.map(|budget| {
            let (sender, receiver) = tokio_mpsc::channel(64);
            replay = Some(receiver);
            let (done, ready) = oneshot::channel();
            release = Some(ready);
            Replay {
                budget,
                sender,
                release: Mutex::new(Some(done)),
            }
        });
        let input = Self {
            id,
            events,
            ready: Some(ready),
            observe: false,
            detached: false,
            replay,
            release,
            shared: false,
            bytes: Bytes::new(),
            permit: None,
        };
        (Box::new(input), handle, send)
    }

    pub(super) fn append_head(&mut self, head: &mut Vec<u8>) {
        head.extend_from_slice(&self.bytes);
        if let Some(queue) = &mut self.replay {
            while let Ok(chunk) = queue.try_recv() {
                head.extend_from_slice(&chunk.bytes);
            }
        }
    }
}

pub(super) struct Reader<'a> {
    pub io: &'a mut Box<dyn HttpIo>,
    pub input: &'a mut Option<Box<Input>>,
    pub bytes_read: &'a AtomicU64,
}

impl AsyncRead for Reader<'_> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let Self { io, input, bytes_read } = &mut *self;
        // @ref LLP 0019.003#5-http-server — count the plaintext once, before
        // a data listener, HTTP read-ahead or an upgrade can reuse the bytes.
        let mut read_socket = |cx: &mut Context<'_>, buf: &mut ReadBuf<'_>| {
            let start = buf.filled().len();
            let result = Pin::new(&mut **io).poll_read(cx, buf);
            let n = buf.filled().len() - start;
            if n > 0 { bytes_read.fetch_add(n as u64, Ordering::Relaxed); }
            result
        };
        let Some(state) = input.as_mut() else {
            return read_socket(cx, buf);
        };
        if state.detached {
            return Poll::Pending;
        }
        loop {
            if let Some(ack) = &mut state.ready {
                // One read in flight. A transferred descriptor must never be
                // read again or shut down by the original HTTP driver.
                match ready!(Pin::new(ack).poll(cx)) {
                    Ok(observe) => state.observe = observe,
                    Err(_) => {
                        // The close notification drops this driver's copy.
                        // Reporting EOF or an error to Hyper can shut down
                        // the socket while the child is adopting its copy.
                        state.detached = true;
                        return Poll::Pending;
                    }
                }
                state.ready = None;
            }
            if state.bytes.is_empty()
                && let Some(rx) = &mut state.replay
                && let Poll::Ready(Some(chunk)) = rx.poll_recv(cx)
            {
                state.bytes = chunk.bytes;
                state.permit = Some(chunk.permit);
                state.shared = chunk.shared;
            }
            if !state.bytes.is_empty() {
                let len = state.bytes.len().min(buf.remaining());
                buf.put_slice(&state.bytes.split_to(len));
                if state.bytes.is_empty() {
                    state.permit = None;
                }
                return Poll::Ready(Ok(()));
            }
            // A parent forwarding data with keepOpen still reads the same
            // descriptor. Mixing kernel reads with its IPC chunks would
            // reorder the upload. Hyper tells us when framing is complete.
            if state.shared
                && let Some(release) = &mut state.release
            {
                let _ = ready!(Pin::new(release).poll(cx));
                state.release = None;
            }
            if !state.observe {
                if state.replay.is_none() {
                    // No data listener at accept. The remaining reads on
                    // ordinary connections go directly to the transport.
                    **input = None;
                }
                return read_socket(cx, buf);
            }
            let mut read = buf.take(64 * 1024);
            ready!(read_socket(cx, &mut read))?;
            if read.filled().is_empty() {
                return Poll::Ready(Ok(()));
            }
            state.bytes = Bytes::copy_from_slice(read.filled());
            let (send, ack) = oneshot::channel();
            state.ready = Some(ack);
            let event = HttpServerEvent::SocketData {
                id: state.id,
                bytes: state.bytes.clone(),
                ack: send,
            };
            if state.events.send(HostEvent::HttpServer(event)).is_err() {
                return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
            }
        }
    }
}

pub(super) fn deliver(
    vm: &mut Vm,
    root: Option<usize>,
    id: u64,
    bytes: Bytes,
    ack: oneshot::Sender<bool>,
) -> Result<(), VmError> {
    let Some(root) = root else { return Ok(()) };
    let mut scope = vm.root_scope();
    let data = crate::host::alloc_u8_array(scope.vm(), bytes.to_vec())
        .map_err(|_| VmError::OutOfMemory)?;
    let data = scope.root(data);
    let obj = scope.vm_ref().root_at(root);
    let atom = scope.vm().roots.atoms.intern("onHttpSocketData");
    let callback = get_prop_by_atom(scope.vm(), obj, atom);
    let args = [Value::from_f64(id as f64), scope.get(data)];
    let result = scope
        .vm()
        .call_value(callback, Value::UNDEFINED, &args)
        .map_err(|exc| VmError::Thrown(scope.vm().format_value(exc)))?;
    if let Some(observe) = result.as_bool() {
        let _ = ack.send(observe);
    }
    Ok(())
}
