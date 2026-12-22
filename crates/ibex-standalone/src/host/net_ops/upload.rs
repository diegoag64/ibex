//! @ref LLP 0019.003#47-node-and-web-streams — Hyper's demand is the
//! only source of reads. Never carry a VM pointer to the network thread.
use super::{Bytes, EVENT_LOOP, HostEvent, HostRoot, NetEvent, PENDING_FETCHES, Value, Vm};
use hyper::body::{Body, Frame};
use ibex_web_core::{AbortHookId, register_abort_hook, unregister_abort_hook};
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::task::{Context, Poll, ready};
use tokio::sync::oneshot;

type Chunk = Result<Option<Bytes>, io::Error>;
pub(super) type Reply = oneshot::Sender<Chunk>;

/// Only the VM thread touches the reader or resolves the pending pull.
pub(super) struct Reader {
    callback: HostRoot,
    hop: u32,
    waiting: Option<Reply>,
    abort: Option<AbortHookId>,
}

impl Reader {
    pub(super) fn new(vm: &mut Vm, callback: Value, signal: Option<Value>, id: u64) -> Self {
        EVENT_LOOP.with(|el| el.borrow_mut().inc_net());
        // A peer may finish its response while a request read is still
        // pending. The response task's cancellation channel is gone then.
        let abort = signal.and_then(|sig| {
            let events = EVENT_LOOP.with(|el| el.borrow().sender());
            register_abort_hook(
                vm,
                sig,
                Box::new(move || {
                    let _ = events.send(HostEvent::Net(NetEvent::UploadDone { id }));
                }),
            )
            .ok()
        });
        Self {
            callback: vm.pin_host_root(callback, 0),
            hop: 0,
            waiting: None,
            abort,
        }
    }

    pub(super) fn finish(self, vm: &mut Vm) {
        EVENT_LOOP.with(|el| el.borrow_mut().dec_net());
        if let Some(hook) = self.abort {
            unregister_abort_hook(hook);
        }
        if let Some(callback) = vm.read_host_root(&self.callback) {
            // A dropped request can be waiting for a JS read indefinitely.
            // Tell the closure to cancel the underlying source in that case.
            let _ = vm.call_value(callback, Value::UNDEFINED, &[]);
        }
        vm.unpin_host_root(self.callback);
    }
}

pub(super) fn pull(vm: &mut Vm, id: u64, hop: u32, reply: Reply) {
    let callback = PENDING_FETCHES.with(|fetches| {
        let mut map = fetches.borrow_mut();
        let reader = map.get_mut(&id)?.upload.as_mut()?;
        if hop < reader.hop {
            return None;
        }
        reader.hop = hop;
        let callback = vm.read_host_root(&reader.callback)?;
        reader.waiting = Some(reply);
        Some(callback)
    });
    // Reader code may re-enter fetch(), even synchronously.
    if let Some(callback) = callback
        && vm
            .call_value(
                callback,
                Value::UNDEFINED,
                &[Value::from_f64(id as f64), Value::from_f64(hop as f64)],
            )
            .is_err()
    {
        drop(take_reply(id));
    }
}

fn take_reply(id: u64) -> Option<Reply> {
    PENDING_FETCHES.with(|m| m.borrow_mut().get_mut(&id)?.upload.as_mut()?.waiting.take())
}

pub(super) fn deliver(vm: &mut Vm, args: &[Value]) {
    let Some(id) = args.first().and_then(|v| v.as_f64()) else {
        return;
    };
    let id = id as u64;
    let Some(reply) = take_reply(id) else { return };
    let chunk = match args.get(1).copied() {
        Some(v) if v.is_null() => Ok(None),
        Some(v) if v.is_object() => super::super::extract_bytes(vm, v)
            .map(|bytes| Some(Bytes::from(bytes)))
            .map_err(|_| io::Error::other("invalid upload frame")),
        _ => {
            // Preserve the JS cause. Settlement is only legal when idle,
            // so queue it before letting Hyper observe the failed frame.
            if let Some(&error) = args.get(2) {
                let reason = vm.pin_host_root(error, 0);
                let event = NetEvent::UploadFailed { id, reason };
                EVENT_LOOP.with(|el| {
                    let _ = el.borrow().sender().send(HostEvent::Net(event));
                });
            }
            Err(io::Error::other("request body stream failed"))
        }
    };
    let _ = reply.send(chunk);
}

pub(super) fn done(vm: &mut Vm, id: u64) {
    let reader = PENDING_FETCHES.with(|fetches| {
        let mut map = fetches.borrow_mut();
        let pending = map.get_mut(&id)?;
        let reader = pending.upload.take();
        if pending.headers_delivered && !pending.streaming {
            map.remove(&id);
        }
        reader
    });
    if let Some(reader) = reader {
        reader.finish(vm);
    }
}

// @ref LLP 0019.003#47-node-and-web-streams — retain the callback until
// the last hop releases it, even if Hyper finishes before response headers.
struct Session {
    id: u64,
    events: Sender<HostEvent>,
}

/// One frame of credit per poll. Only a Blob source permits another hop.
pub(super) struct Upload {
    session: Arc<Session>,
    hop: u32,
    replayable: bool,
    pending: Option<oneshot::Receiver<Chunk>>,
}

impl Upload {
    pub(super) fn new(id: u64, events: Sender<HostEvent>, replayable: bool) -> Self {
        Self {
            session: Arc::new(Session { id, events }),
            hop: 0,
            replayable,
            pending: None,
        }
    }

    pub(super) fn next_hop(&self) -> Option<Self> {
        self.replayable.then(|| Self {
            session: self.session.clone(),
            hop: self.hop + 1,
            replayable: true,
            pending: None,
        })
    }
}

impl Body for Upload {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        let this = &mut *self;
        let pending = this.pending.get_or_insert_with(|| {
            let (reply, rx) = oneshot::channel();
            let _ = this
                .session
                .events
                .send(HostEvent::Net(NetEvent::UploadPull {
                    id: this.session.id,
                    hop: this.hop,
                    reply,
                }));
            rx
        });
        let result = ready!(Pin::new(pending).poll(cx));
        this.pending = None;
        let chunk = result.unwrap_or_else(|_| Err(io::Error::other("upload cancelled")));
        Poll::Ready(chunk.transpose().map(|bytes| bytes.map(Frame::data)))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self
            .events
            .send(HostEvent::Net(NetEvent::UploadDone { id: self.id }));
    }
}
