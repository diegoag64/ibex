//! @ref LLP 0019.003#45-worker-threads — each port has one owner. Messages remain
//! in its inbox during transfer and can be consumed without pumping host events.
use super::{EVENT_LOOP, HostEvent, event_loop::EventLoop};
use crate::host::{
    alloc_array, alloc_array_buffer_from_box, array_push, extract_bytes, fs_io::Descriptor, fs_ops,
    get_prop_by_atom, throw_io,
};
use ibex_heap::ElementsKind;
#[cfg(feature = "workers")]
use ibex_shared_mem::{SharedBacking, export_shared_buffer, import_shared_buffer};
use ibex_value::Value;
use ibex_vm::{
    Vm,
    string_es2024::{alloc_utf16_units, value_to_utf16_units},
};
#[cfg(feature = "workers")]
use std::sync::{Condvar, atomic::AtomicBool};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
        mpsc::Sender,
    },
};

#[derive(Default)]
struct Inbox {
    owner: Option<Sender<HostEvent>>,
    listening: bool,
    closed: bool,
    queue: VecDeque<Packet>,
    #[cfg(feature = "workers")]
    waiter: Option<Arc<Condvar>>,
}

impl Inbox {
    fn notify(&self, id: u64) {
        #[cfg(feature = "workers")]
        if let Some(waiter) = &self.waiter {
            waiter.notify_one();
        }
        if let Some(tx) = &self.owner {
            let _ = tx.send(HostEvent::MessagePort(id));
        }
    }
}

pub(super) struct Port {
    id: u64,
    inbox: Arc<Mutex<Inbox>>,
    peer: Weak<Mutex<Inbox>>,
    pub(super) referenced: bool,
}

impl Drop for Port {
    fn drop(&mut self) {
        if let Some(peer) = self.peer.upgrade() {
            let mut peer = peer.lock().unwrap();
            peer.closed = true;
            peer.notify(self.id ^ 1);
        }
    }
}

static NEXT: AtomicU64 = AtomicU64::new(2);

impl Port {
    pub(super) fn pair(state: &mut EventLoop) -> u64 {
        let id = NEXT.fetch_add(2, Ordering::Relaxed);
        let a = Arc::<Mutex<Inbox>>::default();
        let b = Arc::<Mutex<Inbox>>::default();
        for (id, own, other) in [(id, &a, &b), (id + 1, &b, &a)] {
            let port = Port {
                id,
                inbox: own.clone(),
                peer: Arc::downgrade(other),
                referenced: false,
            };
            port.attach(state);
        }
        id
    }
    fn attach(self, state: &mut EventLoop) {
        {
            let mut inbox = self.inbox.lock().unwrap();
            inbox.owner = Some(state.sender());
            if inbox.closed {
                inbox.notify(self.id);
            }
        }
        state.ports.insert(self.id, self);
    }
    fn detach(&mut self) {
        self.referenced = false;
        let mut inbox = self.inbox.lock().unwrap();
        inbox.owner = None;
        inbox.listening = false;
    }
    pub(super) fn listen(&self, enable: bool) {
        let mut inbox = self.inbox.lock().unwrap();
        if enable && !inbox.listening {
            for _ in &inbox.queue {
                inbox.notify(self.id);
            }
            if inbox.closed {
                inbox.notify(self.id);
            }
        }
        inbox.listening = enable;
    }
    // @ref LLP 0019.003#45-worker-threads — close during delivery leaves
    // the already signaled FIFO readable. Reject later sends at the lock.
    pub(super) fn drain_on_close(&self) -> bool {
        let mut inbox = self.inbox.lock().unwrap();
        if !inbox.listening || inbox.queue.is_empty() {
            return false;
        }
        inbox.closed = true;
        true
    }
    pub(super) fn send(&self, packet: Packet) {
        if let Some(peer) = self.peer.upgrade() {
            let mut inbox = peer.lock().unwrap();
            if inbox.closed {
                return;
            }
            inbox.queue.push_back(packet);
            if inbox.listening {
                inbox.notify(self.id ^ 1);
            }
            #[cfg(feature = "workers")]
            if !inbox.listening
                && let Some(waiter) = &inbox.waiter
            {
                waiter.notify_one();
            }
        }
    }
    // @ref LLP 0019.003#6-source-loader — register() must finish initialization
    // synchronously. Wait only on the private reply port, never run other jobs.
    #[cfg(feature = "workers")]
    pub(super) fn wait(&self, cancelled: &AtomicBool) -> Result<Packet, ()> {
        let mut inbox = self.inbox.lock().unwrap();
        let ready = inbox.waiter.get_or_insert_with(Default::default).clone();
        while inbox.queue.is_empty() && !inbox.closed && !cancelled.load(Ordering::Acquire) {
            // A parent can terminate this worker independently of the peer.
            inbox = ready
                .wait_timeout(inbox, std::time::Duration::from_millis(100))
                .unwrap()
                .0;
        }
        inbox.queue.pop_front().ok_or(())
    }
    pub(super) fn receive(&self, force: bool) -> Result<Packet, Value> {
        let mut inbox = self.inbox.lock().unwrap();
        if (force || inbox.listening)
            && let Some(message) = inbox.queue.pop_front()
        {
            if inbox.closed && inbox.queue.is_empty() {
                inbox.notify(self.id);
            }
            return Ok(message);
        }
        if inbox.closed && inbox.queue.is_empty() {
            Err(Value::NULL)
        } else {
            Err(Value::UNDEFINED)
        }
    }
}

// @ref LLP 0019.003#45-worker-threads — a standalone invocation and its
// descendant workers share a directory. Other hosts on the same Rust
// process must not be able to subscribe by guessing a name.
type Name = Arc<str>;
type Mail = BTreeMap<u64, VecDeque<Arc<Vec<Field>>>>;

#[derive(Default)]
struct Pending {
    mail: Mail,
    signaled: bool,
}

struct Subscriber {
    pending: Arc<Mutex<Pending>>,
    tx: Sender<HostEvent>,
}

type Members = HashMap<u64, Subscriber>;

#[derive(Clone, Default)]
pub(super) struct Directory(Arc<Mutex<HashMap<Name, Members>>>);

struct Channel {
    name: Name,
    referenced: bool,
}

#[derive(Default)]
pub(super) struct Broadcasts {
    pub(super) directory: Directory,
    channels: HashMap<u64, Channel>,
    pending: Arc<Mutex<Pending>>,
    current: Mail,
    deferred: bool,
}

impl Broadcasts {
    fn open(&mut self, name: Name, tx: Sender<HostEvent>) -> u64 {
        let id = NEXT.fetch_add(2, Ordering::Relaxed);
        let subscriber = Subscriber {
            pending: self.pending.clone(),
            tx,
        };
        self.directory
            .0
            .lock()
            .unwrap()
            .entry(name.clone())
            .or_default()
            .insert(id, subscriber);
        self.channels.insert(
            id,
            Channel {
                name,
                referenced: true,
            },
        );
        id
    }

    fn close(&mut self, id: u64) {
        let Some(channel) = self.channels.remove(&id) else {
            return;
        };
        {
            let mut names = self.directory.0.lock().unwrap();
            if let Some(members) = names.get_mut(&channel.name) {
                members.remove(&id);
                if members.is_empty() {
                    names.remove(&channel.name);
                }
            }
        }
        self.pending.lock().unwrap().mail.remove(&id);
        self.current.remove(&id);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.channels.is_empty()
    }

    pub(super) fn active(&self) -> bool {
        self.channels.values().any(|c| c.referenced)
    }

    fn post(&self, id: u64, packet: Packet) {
        let Some(channel) = self.channels.get(&id) else {
            return;
        };
        let fields = Arc::new(packet.fields);
        let names = self.directory.0.lock().unwrap();
        if let Some(members) = names.get(&channel.name) {
            for (&target, subscriber) in members {
                if target == id {
                    continue;
                }
                let mut pending = subscriber.pending.lock().unwrap();
                pending
                    .mail
                    .entry(target)
                    .or_default()
                    .push_back(fields.clone());
                // Synchronous readers may empty this queue without pumping
                // the event loop. Keep at most one outstanding wakeup per VM.
                if !pending.signaled {
                    pending.signaled = true;
                    let _ = subscriber.tx.send(HostEvent::Broadcast);
                }
            }
        }
    }

    // Dispatch the current batch by creation order. New posts wait for
    // the next batch so a busy sender cannot starve later subscribers.
    fn next(&mut self, active: bool) -> Option<u64> {
        if !active && self.current.is_empty() {
            self.deferred = true;
            return None;
        }
        if self.current.is_empty() {
            self.current = std::mem::take(&mut self.pending.lock().unwrap().mail);
        }
        self.current.keys().next().copied()
    }

    fn receive(&mut self, id: u64) -> Option<Packet> {
        fn pop(mail: &mut Mail, id: u64) -> Option<Arc<Vec<Field>>> {
            let queue = mail.get_mut(&id)?;
            let data = queue.pop_front();
            if queue.is_empty() {
                mail.remove(&id);
            }
            data
        }
        let fields = pop(&mut self.current, id)
            .or_else(|| pop(&mut self.pending.lock().unwrap().mail, id))?;
        // Ordinary bytes become private to this receiver. Shared buffers and
        // compiled modules retain the same backing as a direct port message.
        Some(Packet {
            fields: Arc::unwrap_or_clone(fields),
            ports: Vec::new(),
            #[cfg(feature = "net")]
            tcp: Vec::new(),
        })
    }
}

impl Drop for Broadcasts {
    fn drop(&mut self) {
        for id in self.channels.keys().copied().collect::<Vec<_>>() {
            self.close(id);
        }
    }
}

impl EventLoop {
    // An unref'ed channel must not start a turn on its own. beforeExit can
    // make the loop live again, in which case the same packets are ready.
    pub(super) fn resume_broadcasts(&mut self) {
        if std::mem::take(&mut self.broadcasts.deferred) {
            let _ = self.sender().send(HostEvent::Broadcast);
        }
    }
}

pub(super) fn deliver_broadcast(
    handle: &super::CliHostHandle,
    vm: &mut Vm,
) -> Result<(), ibex_vm::VmError> {
    let active = super::has_active_work(vm);
    if let Some(id) = EVENT_LOOP.with_borrow_mut(|el| el.broadcasts.next(active)) {
        handle.call_hook(vm, "onPortEvent", &[Value::from_f64(id as f64)])?;
    }
    EVENT_LOOP.with_borrow(|el| {
        let bus = &el.broadcasts;
        if bus.deferred {
            return;
        }
        let mut pending = bus.pending.lock().unwrap();
        pending.signaled = !bus.current.is_empty() || !pending.mail.is_empty();
        if pending.signaled {
            let _ = el.sender().send(HostEvent::Broadcast);
        }
    });
    Ok(())
}

// @ref LLP 0019.003#45-worker-threads — a cloned BlockList shares
// appends. Its private shared buffer identifies the allocation across
// VMs without exposing a numeric process-wide handle to JS.
#[cfg(feature = "workers")]
type Rules = Arc<Mutex<Vec<String>>>;

#[cfg(feature = "workers")]
#[derive(Default)]
pub(super) struct SharedRules(Vec<(Weak<SharedBacking>, Rules)>);

#[cfg(feature = "workers")]
impl SharedRules {
    pub(super) fn sweep(&mut self) {
        self.0.retain(|(key, _)| key.strong_count() != 0);
    }

    fn find(&self, key: &Arc<SharedBacking>) -> Option<Rules> {
        self.0
            .iter()
            .find(|(k, _)| std::ptr::eq(k.as_ptr(), Arc::as_ptr(key)))
            .map(|(_, rules)| rules.clone())
    }

    pub(super) fn sync(
        &mut self,
        vm: &mut Vm,
        args: &[Value],
        offset: usize,
    ) -> Result<Value, Value> {
        let key = args
            .get(2)
            .and_then(|v| export_shared_buffer(vm, *v))
            .ok_or_else(|| throw_io(vm, "Missing shared block list"))?;
        let add = args.get(3).copied().unwrap_or(Value::UNDEFINED);
        if add.is_object() {
            let items = crate::host::proc_ops::read_js_string_array(vm, add)?;
            self.0
                .push((Arc::downgrade(&key), Arc::new(Mutex::new(items))));
            return Ok(Value::UNDEFINED);
        }
        let rules = self
            .find(&key)
            .ok_or_else(|| throw_io(vm, "Unknown shared block list"))?;
        let item = if add.is_string() {
            Some(ibex_vm::coerce::to_string_val(vm, add)?)
        } else {
            None
        };
        let pending = {
            let mut entries = rules.lock().unwrap();
            if let Some(text) = item {
                entries.push(text);
            }
            entries.get(offset..).unwrap_or_default().to_vec()
        };
        crate::host::alloc_str_array(vm, &pending)
    }
}

// No Value, heap pointer or borrowed slice escapes the sender. JS records
// object identity and view offsets.
#[derive(Clone)]
enum Field {
    File(Arc<Descriptor>),
    #[cfg(feature = "wasm")]
    Module(Arc<crate::host::wasm::Compiled>),
    Number(f64),
    Text(Vec<u16>),
    Bytes(Box<[u8]>),
    #[cfg(feature = "workers")]
    Shared(Arc<SharedBacking>, Option<Rules>),
}
pub(super) struct Packet {
    fields: Vec<Field>,
    ports: Vec<Port>,
    #[cfg(feature = "net")]
    tcp: Vec<(usize, super::tcp_ops::InTransit)>,
}

fn item(vm: &mut Vm, array: Value, key: &str) -> Value {
    let atom = vm.roots.atoms.intern(key);
    get_prop_by_atom(vm, array, atom)
}

impl Packet {
    pub(super) fn encode(
        vm: &mut Vm,
        state: &mut EventLoop,
        args: &[Value],
        source: Option<u64>,
    ) -> Result<Self, Value> {
        let mut scope = vm.root_scope();
        let roots = scope.root_slice(args);
        let count =
            |vm: &mut Vm, array: Value| item(vm, array, "length").as_f64().unwrap_or(0.) as usize;
        let payload = scope.slice_get(roots, 2);
        let len = count(scope.vm(), payload);
        let mut fields = Vec::with_capacity(len);
        for i in 0..len {
            let array = scope.slice_get(roots, 2);
            let vm = scope.vm();
            let value = item(vm, array, &i.to_string());
            #[cfg(feature = "wasm")]
            if value.is_object()
                && let Some(module) = crate::host::wasm::compiled(vm, value)
            {
                fields.push(Field::Module(module));
                continue;
            }
            fields.push(if let Some(n) = value.as_f64() {
                Field::Number(n)
            } else if value.is_string() {
                Field::Text(value_to_utf16_units(vm, value)?)
            } else {
                #[cfg(feature = "workers")]
                if let Some(backing) = export_shared_buffer(vm, value) {
                    let rules = state.rules.find(&backing);
                    fields.push(Field::Shared(backing, rules));
                    continue;
                }
                Field::Bytes(extract_bytes(vm, value)?.into_boxed_slice())
            });
        }
        let list = scope.slice_get(roots, 3);
        let mut ids = Vec::new();
        for i in 0..count(scope.vm(), list) {
            let id = item(scope.vm(), list, &i.to_string())
                .as_f64()
                .unwrap_or_default() as u64;
            if !state.ports.contains_key(&id) || source == Some(id) || ids.contains(&id) {
                return Err(throw_io(scope.vm(), "Invalid port transfer"));
            }
            ids.push(id);
        }
        // @ref LLP 0019.003#45-worker-threads — validate all (fd, field)
        // pairs before detaching. A slot of -1 means transfer and discard.
        // An unread packet drops its own references without needing a VM.
        let moves = scope.slice_get(roots, 5);
        let mut files = Vec::new();
        for i in (0..count(scope.vm(), moves)).step_by(2) {
            let vm = scope.vm();
            let fd = item(vm, moves, &i.to_string()).as_f64().unwrap_or(-1.) as i32;
            let slot = item(vm, moves, &(i + 1).to_string())
                .as_f64()
                .unwrap_or(-2.) as i64;
            let Some(file) = fs_ops::lookup_fd(fd) else {
                return Err(throw_io(vm, "File descriptor has been closed"));
            };
            if files.contains(&fd) {
                return Err(throw_io(vm, "Duplicate file transfer"));
            }
            if slot != -1 {
                let Some(field @ Field::Number(_)) = fields.get_mut(slot as usize) else {
                    return Err(throw_io(vm, "Invalid file transfer"));
                };
                *field = Field::File(file);
            }
            files.push(fd);
        }
        #[cfg(feature = "net")]
        let mut moving = Vec::new();
        #[cfg(feature = "net")]
        if args.len() > 7 {
            let list = scope.slice_get(roots, 7);
            for i in (0..count(scope.vm(), list)).step_by(2) {
                let list = scope.slice_get(roots, 7);
                let id = item(scope.vm(), list, &i.to_string()).as_f64().unwrap_or(0.) as u64;
                let list = scope.slice_get(roots, 7);
                let slot = item(scope.vm(), list, &(i + 1).to_string())
                    .as_f64()
                    .unwrap_or(-2.) as i64;
                if !state.tcp.movable(id)
                    || moving.iter().any(|(old, _)| *old == id)
                    || slot != -1 && !matches!(fields.get(slot as usize), Some(Field::Number(_)))
                {
                    return Err(throw_io(scope.vm(), "Invalid TCP transfer"));
                }
                moving.push((id, slot));
            }
        }
        let buffers = scope.slice_get(roots, 4);
        for i in 0..count(scope.vm(), buffers) {
            let buffers = scope.slice_get(roots, 4);
            let vm = scope.vm();
            let buffer = item(vm, buffers, &i.to_string());
            vm.detach_array_buffer(buffer)
                .map_err(|_| throw_io(vm, "Cannot transfer ArrayBuffer"))?;
        }
        for fd in files {
            fs_ops::remove_fd(fd);
        }
        let ports = ids
            .into_iter()
            .map(|id| {
                let mut port = state.ports.remove(&id).unwrap();
                port.detach();
                port
            })
            .collect();
        #[cfg(feature = "net")]
        let tcp = moving
            .into_iter()
            .filter_map(|(id, slot)| {
                let handle = state.tcp.take(id);
                (slot >= 0).then_some((slot as usize, handle))
            })
            .collect();
        Ok(Self {
            fields,
            ports,
            #[cfg(feature = "net")]
            tcp,
        })
    }

    pub(super) fn contains_target(&self, source: u64) -> bool {
        self.ports.iter().any(|p| p.id == (source ^ 1))
    }

    // @ref LLP 0019.003#45-worker-threads — the context transport accepts
    // only scalars and owned bytes. Drop the entire packet before publishing
    // any descriptor or endpoint if it needs another host capability.
    fn for_context(&mut self) -> bool {
        #[cfg(feature = "net")]
        if !self.tcp.is_empty() {
            return false;
        }
        if self.fields.iter().any(|v| !matches!(v, Field::Number(_) | Field::Text(_) | Field::Bytes(_))) {
            return false;
        }
        // The parent creates wrappers only for endpoints owned by this
        // packet. Never accept an endpoint number from script code.
        self.fields.extend(self.ports.iter().map(|p| Field::Number(p.id as f64)));
        self.fields.push(Field::Number(self.ports.len() as f64));
        true
    }

    pub(super) fn decode(self, vm: &mut Vm, state: &mut EventLoop) -> Result<Value, Value> {
        let mut scope = vm.root_scope();
        let vm = scope.vm();
        let array = alloc_array(vm, self.fields.len(), ElementsKind::PackedValues)
            .map_err(|_| throw_io(vm, "Cannot allocate worker message"))?;
        let root = scope.root(Value::from_object(array));
        let mut files = Vec::new();
        let fields = self.fields;
        #[cfg(feature = "net")]
        let (fields, tcp) = {
            let mut fields = fields;
            let mut tcp = Vec::new();
            for (slot, handle) in self.tcp {
                let id = state.tcp.reserve();
                fields[slot] = Field::Number(id as f64);
                tcp.push((id, handle));
            }
            (fields, tcp)
        };
        for field in fields {
            let vm = scope.vm();
            let value = match field {
                Field::File(file) => {
                    let id = fs_ops::reserve_fd();
                    files.push((id, file));
                    Value::from_f64(id as f64)
                }
                #[cfg(feature = "wasm")]
                Field::Module(module) => crate::host::wasm::receive(vm, module)?,
                Field::Number(n) => Value::from_f64(n),
                Field::Text(units) => Value::from_string(alloc_utf16_units(vm, &units)?),
                Field::Bytes(buf) => Value::from_object(
                    alloc_array_buffer_from_box(vm, buf)
                        .map_err(|_| throw_io(vm, "Cannot allocate message buffer"))?,
                ),
                #[cfg(feature = "workers")]
                Field::Shared(backing, rules) => {
                    if let Some(rules) = rules
                        && state.rules.find(&backing).is_none()
                    {
                        state.rules.0.push((Arc::downgrade(&backing), rules));
                    }
                    import_shared_buffer(vm, backing)
                        .map_err(|_| throw_io(vm, "Cannot import shared buffer"))?
                }
            };
            let arr = scope.get(root).as_ptr().unwrap();
            array_push(scope.vm(), arr, value)
                .map_err(|_| throw_io(scope.vm(), "Cannot append message field"))?;
        }
        // Publish descriptors only after all VM allocations succeeded.
        for (id, file) in files {
            fs_ops::install_fd(id, file);
        }
        #[cfg(feature = "net")]
        for (id, handle) in tcp {
            let sender = state.sender();
            state.tcp.install(id, handle, sender);
        }
        for port in self.ports {
            port.attach(state);
        }
        Ok(scope.get(root))
    }
}

// @ref LLP 0019.003#45-worker-threads — port operations are available
// in a compiler-free stub. Only the source dispatcher can start a worker.
pub(super) const OP: u16 = 166;
const PAIR: u64 = 1;
const POST: u64 = 2;
const RECEIVE: u64 = 3;
const REF: u64 = 4;
const LISTEN: u64 = 5;
const CLOSE: u64 = 6;
const SUBSCRIBE: u64 = 7;
const BROADCAST: u64 = 8;

pub(super) fn dispatch(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let number = |i: usize| args.get(i).and_then(|v| v.as_f64()).unwrap_or_default() as u64;
    let id = number(1);
    let enable = args.get(2).and_then(|v| v.as_bool()).unwrap_or(false);
    EVENT_LOOP.with_borrow_mut(|state| {
        match number(0) {
            PAIR => return Ok(Value::from_f64(Port::pair(state) as f64)),
            SUBSCRIBE => {
                // Node exposes the full JS string but routes on the UTF-8
                // name up to the first NUL, replacing lone surrogates.
                let units = value_to_utf16_units(vm, args[1])?;
                let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
                let name = String::from_utf16_lossy(&units[..end]);
                let id = state.broadcasts.open(name.into(), state.sender());
                return Ok(Value::from_f64(id as f64));
            }
            BROADCAST => {
                let packet = Packet::encode(vm, state, args, Some(id))?;
                state.broadcasts.post(id, packet);
            }
            POST => {
                // Even after close, serialize and consume transfers. Dropping
                // an undeliverable packet also releases any stream endpoints.
                let packet = Packet::encode(vm, state, args, Some(id))?;
                // Never enqueue the receiver into its own inbox.
                if packet.contains_target(id) {
                    return Ok(Value::FALSE);
                }
                if let Some(port) = state.ports.get(&id) {
                    port.send(packet);
                }
            }
            RECEIVE => {
                if let Some(port) = state.ports.get(&id) {
                    return match port.receive(enable) {
                        Ok(mut packet) => {
                            if args.get(3) == Some(&Value::TRUE) && !packet.for_context() {
                                return Ok(Value::FALSE);
                            }
                            packet.decode(vm, state)
                        }
                        Err(empty) => Ok(empty),
                    };
                }
                if let Some(packet) = state.broadcasts.receive(id) {
                    return packet.decode(vm, state);
                }
            }
            REF => {
                if let Some(port) = state.ports.get_mut(&id) {
                    port.referenced = enable;
                } else if let Some(channel) = state.broadcasts.channels.get_mut(&id) {
                    channel.referenced = enable;
                }
            }
            LISTEN => {
                if let Some(port) = state.ports.get(&id) {
                    port.listen(enable);
                }
            }
            CLOSE => {
                if enable && state.ports.get(&id).is_some_and(Port::drain_on_close) {
                    return Ok(Value::TRUE);
                }
                if state.ports.remove(&id).is_none() {
                    state.broadcasts.close(id);
                }
            }
            _ => return Err(throw_io(vm, "Unknown message port operation")),
        }
        Ok(Value::UNDEFINED)
    })
}

#[test]
fn broadcast_wakes_once_and_never_crosses_independent_hosts() {
    let mut main = EventLoop::new();
    let mut child = EventLoop::new();
    let mut other = EventLoop::new();
    child.broadcasts.directory = main.broadcasts.directory.clone();
    let sender = main.broadcasts.open("same".into(), main.sender());
    let target = child.broadcasts.open("same".into(), child.sender());
    let unrelated = other.broadcasts.open("same".into(), other.sender());
    for i in 0..256 {
        main.broadcasts.post(
            sender,
            Packet {
                fields: vec![Field::Number(i as f64)],
                ports: Vec::new(),
                #[cfg(feature = "net")]
                tcp: Vec::new(),
            },
        );
        let packet = child.broadcasts.receive(target).unwrap();
        assert!(matches!(packet.fields[0], Field::Number(n) if n == i as f64));
    }
    assert!(main.try_recv_event().is_none());
    assert!(other.try_recv_event().is_none());
    assert!(other.broadcasts.receive(unrelated).is_none());
    assert!(matches!(child.try_recv_event(), Some(HostEvent::Broadcast)));
    assert!(child.try_recv_event().is_none());
    drop(child);
    main.broadcasts.close(sender);
    assert!(main.broadcasts.directory.0.lock().unwrap().is_empty());
}
