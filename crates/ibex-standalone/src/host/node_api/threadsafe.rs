//! @ref LLP 0019.003#61-native-addons — producers exchange opaque packets with the owning JS thread.
use super::*;
use crate::host::{EVENT_LOOP, HostEvent};
use ibex_vm::{HostRoot, VmError};
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Condvar, Mutex, mpsc::Sender},
    thread::{self, ThreadId},
};

const QUEUE_FULL: Status = 15;
const CLOSING: Status = 16;
type CallJs = unsafe extern "C" fn(*const Env, Raw, Raw, Raw);

// SAFETY: These are addon-owned opaque pointers. Only the JS thread passes a
// packet to the addon for consumption. We never dereference either pointer.
#[derive(Clone, Copy)]
struct Packet(Raw);
unsafe impl Send for Packet {}
unsafe impl Sync for Packet {}

struct State {
    items: VecDeque<Packet>,
    users: usize,
    aborted: bool,
    notified: bool,
    sender: Option<Sender<HostEvent>>,
}

// No VM, environment, or callback addresses are reachable from a producer.
struct Shared {
    id: usize,
    owner: ThreadId,
    context: Packet,
    capacity: usize,
    state: Mutex<State>,
    space: Condvar,
}

impl Shared {
    fn notify(&self, state: &mut State) {
        if state.notified {
            return;
        }
        if let Some(tx) = &state.sender {
            state.notified = tx.send(HostEvent::NativeWork(self.id)).is_ok();
        }
    }

    fn release(&self, state: &mut State, abort: bool) {
        state.users -= 1;
        state.aborted |= abort;
        if state.aborted || state.users == 0 {
            self.space.notify_all();
            self.notify(state);
        }
    }
}

// A detached producer can outlive its VM. Hand out non-reused process IDs,
// never pointers into a VM or an allocation that shutdown could free. Take
// a strong reference before touching the queue, then release the table lock
// before blocking or executing callbacks. No JavaScript is rooted here.
static QUEUES: Mutex<BTreeMap<usize, Arc<Shared>>> = Mutex::new(BTreeMap::new());

fn lookup(handle: Raw) -> Option<Arc<Shared>> {
    QUEUES.lock().unwrap().get(&handle.addr()).cloned()
}

pub(super) struct CallbackQueue {
    shared: Arc<Shared>,
    env: Rc<Env>,
    callback: Option<HostRoot>,
    async_context: Option<HostRoot>,
    call_js: Option<CallJs>,
    finalize: Option<Finalize>,
    data: Raw,
    pub(super) referenced: bool,
}

impl Drop for CallbackQueue {
    fn drop(&mut self) {
        // The finalizer may join a producer that has acquired the queue
        // but has yet to read its context. Keep the ID until it returns.
        QUEUES.lock().unwrap().remove(&self.shared.id);
    }
}

impl CallbackQueue {
    pub(super) fn close(&self) {
        let mut state = self.shared.state.lock().unwrap();
        state.aborted = true;
        state.sender = None;
        self.shared.space.notify_all();
    }

    fn discard(&self) {
        let items = std::mem::take(&mut self.shared.state.lock().unwrap().items);
        if let Some(call) = self.call_js {
            for item in items {
                unsafe { call(ptr::null(), ptr::null_mut(), self.shared.context.0, item.0) }
            }
        }
    }

    pub(super) fn teardown(self) {
        self.discard();
        if let Some(finalize) = self.finalize {
            unsafe { finalize(Rc::as_ptr(&self.env), self.data, self.shared.context.0) };
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_threadsafe_function(
    env: *const Env,
    function: Raw,
    resource: Raw,
    name: Raw,
    capacity: usize,
    users: usize,
    data: Raw,
    finalize: Option<Finalize>,
    context: Raw,
    call_js: Option<CallJs>,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| {
        if users == 0
            || out.is_null()
            || f.get(name).is_none()
            || (!resource.is_null() && !f.get(resource).is_some_and(|v| v.is_object()))
        {
            return INVALID;
        }
        let Some(id) = work::next_id() else {
            return FAILED;
        };
        let callback = if function.is_null() {
            if call_js.is_none() {
                return INVALID;
            }
            None
        } else {
            let Some(cb) = f.get(function) else {
                return INVALID;
            };
            if !ibex_vm::proxy::is_callable(f.scope.vm_ref(), cb) {
                return 5;
            }
            Some(f.scope.vm().pin_host_root(cb, 0))
        };
        let shared = Arc::new(Shared {
            id,
            owner: thread::current().id(),
            capacity,
            context: Packet(context),
            state: Mutex::new(State {
                items: VecDeque::new(),
                users,
                aborted: false,
                notified: false,
                sender: Some(EVENT_LOOP.with(|el| el.borrow().sender())),
            }),
            space: Condvar::new(),
        });
        let async_context = work::capture_context(f.scope.vm());
        let Some(h) = host(f.scope.vm()) else {
            return FAILED;
        };
        h.callbacks.insert(
            id,
            CallbackQueue {
                shared: shared.clone(),
                env: f.env.clone(),
                callback,
                async_context,
                call_js,
                finalize,
                data,
                referenced: true,
            },
        );
        QUEUES.lock().unwrap().insert(id, shared);
        unsafe { out.write(ptr::without_provenance_mut(id)) };
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_threadsafe_function_context(handle: Raw, out: *mut Raw) -> Status {
    let Some(q) = lookup(handle) else {
        return if handle.is_null() { INVALID } else { CLOSING };
    };
    if out.is_null() {
        return INVALID;
    }
    unsafe { out.write(q.context.0) };
    OK
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_acquire_threadsafe_function(handle: Raw) -> Status {
    let Some(q) = lookup(handle) else {
        return if handle.is_null() { INVALID } else { CLOSING };
    };
    let mut state = q.state.lock().unwrap();
    if state.aborted || state.users == 0 {
        return CLOSING;
    }
    let Some(n) = state.users.checked_add(1) else {
        return FAILED;
    };
    state.users = n;
    OK
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_release_threadsafe_function(handle: Raw, mode: i32) -> Status {
    let Some(q) = lookup(handle) else {
        return if handle.is_null() { INVALID } else { CLOSING };
    };
    let mut state = q.state.lock().unwrap();
    if state.users == 0 || !matches!(mode, 0 | 1) {
        return INVALID;
    }
    q.release(&mut state, mode == 1);
    OK
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_call_threadsafe_function(handle: Raw, data: Raw, mode: i32) -> Status {
    let Some(q) = lookup(handle) else {
        return if handle.is_null() { INVALID } else { CLOSING };
    };
    let mut state = q.state.lock().unwrap();
    if state.users == 0 || !matches!(mode, 0 | 1) {
        return INVALID;
    }
    while !state.aborted && q.capacity != 0 && state.items.len() >= q.capacity {
        if mode == 0 {
            return QUEUE_FULL;
        }
        // The only possible consumer cannot park waiting for itself.
        if q.owner == thread::current().id() {
            return 21;
        }
        state = q.space.wait(state).unwrap();
    }
    if state.aborted {
        q.release(&mut state, false);
        return CLOSING;
    }
    state.items.push_back(Packet(data));
    q.notify(&mut state);
    OK
}

fn set_ref(env: *const Env, handle: Raw, referenced: bool) -> Status {
    with_pending(env, |f| {
        let Some(h) = host(f.scope.vm()) else {
            return INVALID;
        };
        let Some(cb) = h
            .callbacks
            .get_mut(&handle.addr())
            .filter(|c| Rc::ptr_eq(&c.env, &f.env))
        else {
            return INVALID;
        };
        cb.referenced = referenced;
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_ref_threadsafe_function(env: *const Env, handle: Raw) -> Status {
    set_ref(env, handle, true)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_unref_threadsafe_function(env: *const Env, handle: Raw) -> Status {
    set_ref(env, handle, false)
}

fn callback(vm: &Vm, id: usize) -> Option<&CallbackQueue> {
    crate::host::source_loader::NativeState::get(vm)?
        .addons.as_ref()?
        .callbacks
        .get(&id)
}

pub(super) fn complete(vm: &mut Vm, id: usize) -> Result<(), VmError> {
    let Some(cb) = callback(vm, id) else {
        return Ok(());
    };
    let context = cb.async_context.as_ref().and_then(|r| vm.read_host_root(r));
    work::dispatch_context(vm, context, work::Delivery::Threadsafe(id))
}

pub(super) fn deliver(vm: &mut Vm, id: usize) -> Result<Value, Value> {
    let Some(cb) = callback(vm, id) else {
        return Ok(Value::UNDEFINED);
    };
    let shared = cb.shared.clone();
    // One entry per host event leaves a microtask checkpoint between calls.
    let item = {
        let mut state = shared.state.lock().unwrap();
        state.notified = false;
        if state.aborted {
            None
        } else if let Some(item) = state.items.pop_front() {
            shared.space.notify_one();
            if !state.items.is_empty() || state.users == 0 {
                shared.notify(&mut state);
            }
            Some(item)
        } else if state.users == 0 {
            None
        } else {
            return Ok(Value::UNDEFINED);
        }
    };
    let Some(item) = item else {
        let mut cb = host(vm).unwrap().callbacks.remove(&id).unwrap();
        cb.close();
        cb.discard();
        if let Some(root) = cb.callback.take() {
            vm.unpin_host_root(root);
        }
        if let Some(root) = cb.async_context.take() {
            vm.unpin_host_root(root);
        }
        if let Some(finalize) = cb.finalize {
            return invoke(
                vm,
                &cb.env,
                Value::UNDEFINED,
                None,
                &[],
                cb.data,
                |env, _, _| {
                    unsafe { finalize(env, cb.data, shared.context.0) };
                    ptr::null_mut()
                },
            );
        }
        return Ok(Value::UNDEFINED);
    };
    let env = cb.env.clone();
    let call_js = cb.call_js;
    let function = cb.callback.as_ref().and_then(|r| vm.read_host_root(r));
    if let Some(call_js) = call_js {
        invoke(
            vm,
            &env,
            function.unwrap_or(Value::UNDEFINED),
            None,
            &[],
            item.0,
            |env, _, local| {
                let cb = if function.is_some() {
                    local
                } else {
                    ptr::null_mut()
                };
                unsafe { call_js(env, cb, shared.context.0, item.0) };
                ptr::null_mut()
            },
        )
    } else {
        vm.call_value(function.unwrap(), Value::UNDEFINED, &[])
    }
}
