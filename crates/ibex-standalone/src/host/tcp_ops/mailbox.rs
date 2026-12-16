//! @ref LLP 0019.003#45-worker-threads — the shared Tokio runtime
//! continues to own the socket. Only the destination for VM events moves.
use super::{Handle, HostEvent, Notice, TcpEvent, TcpHandles};
use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex, mpsc::Sender};

struct Inbox {
    owner: Option<(u64, Sender<HostEvent>)>,
    pending: VecDeque<Notice>,
}

// A wakeup carries only the local handle ID. Removing that ID makes any
// already queued wakeup harmless. Notices, including accepted connections
// and their permits, stay in order across the gap between event loops.
#[derive(Clone)]
pub(super) struct Mailbox(Arc<Mutex<Inbox>>);

impl Mailbox {
    pub(super) fn new(id: u64, tx: Sender<HostEvent>) -> Self {
        Self(Arc::new(Mutex::new(Inbox {
            owner: Some((id, tx)),
            pending: VecDeque::new(),
        })))
    }

    pub(super) fn send(&self, notice: Notice) -> io::Result<()> {
        let mut inbox = self.0.lock().unwrap();
        if let Some((id, tx)) = &inbox.owner {
            tx.send(HostEvent::Tcp(TcpEvent(*id)))
                .map_err(|_| io::ErrorKind::Interrupted)?;
        }
        inbox.pending.push_back(notice);
        Ok(())
    }

    pub(super) fn receive(&self) -> Option<Notice> {
        self.0.lock().unwrap().pending.pop_front()
    }
}

// No JS values or source event loop pointers travel in the packet.
// Dropping an unread packet drops the cancellation sender as usual.
pub(in crate::host) struct InTransit(Handle);

impl TcpHandles {
    pub(in crate::host) fn movable(&self, id: u64) -> bool {
        self.entries
            .get(&id)
            .is_some_and(|h| h.movable && h.cancel.is_some() && !h.writing && h.acceptor.is_none())
    }

    pub(in crate::host) fn take(&mut self, id: u64) -> InTransit {
        let handle = self.entries.remove(&id).expect("validated TCP transfer");
        handle.mailbox.0.lock().unwrap().owner = None;
        InTransit(handle)
    }

    pub(in crate::host) fn reserve(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    pub(in crate::host) fn install(&mut self, id: u64, moved: InTransit, tx: Sender<HostEvent>) {
        let InTransit(mut handle) = moved;
        handle.refed = true;
        {
            let mut inbox = handle.mailbox.0.lock().unwrap();
            for _ in 0..inbox.pending.len() {
                let _ = tx.send(HostEvent::Tcp(TcpEvent(id)));
            }
            inbox.owner = Some((id, tx));
        }
        self.entries.insert(id, handle);
    }
}
