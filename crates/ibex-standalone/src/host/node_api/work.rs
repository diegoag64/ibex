//! @ref LLP 0019.003#61-native-addons — run execute off-thread, then complete on the owning VM.
use super::*;
use crate::host::{EVENT_LOOP, HostEvent};
use ibex_vm::{HostRoot, VmError};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, AtomicUsize, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};

type Execute = unsafe extern "C" fn(*const Env, Raw);
type Complete = unsafe extern "C" fn(*const Env, Status, Raw);
const QUEUED: u8 = 0;
const RUNNING: u8 = 1;
const CANCEL: u8 = 2;
const FINISHED: u8 = 3;
const CANCELLED: u8 = 4;
const DELIVERED: u8 = 5;
static NEXT: AtomicUsize = AtomicUsize::new(1);

thread_local! {
    static WORKER: Cell<bool> = const {Cell::new(false)};
}
pub(super) fn on_worker() -> bool {
    WORKER.get()
}

pub(super) struct Work {
    execute: Execute,
    complete: Option<Complete>,
    data: Raw,
    context: Option<HostRoot>,
    state: Option<Arc<AtomicU8>>,
}

struct Job {
    id: usize,
    execute: Execute,
    env: *const Env,
    data: Raw,
    state: Arc<AtomicU8>,
    sender: mpsc::Sender<HostEvent>,
}

// SAFETY: Trusted addons must keep data thread-safe and valid through completion.
// The worker only forwards the opaque env to execute. The pool joins before the
// owner frees any environment, library, or VM backing store.
unsafe impl Send for Job {}

impl Job {
    fn run(self) {
        let result = if self
            .state
            .compare_exchange(QUEUED, RUNNING, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            unsafe { (self.execute)(self.env, self.data) };
            FINISHED
        } else {
            CANCELLED
        };
        self.state.store(result, Ordering::Release);
        let _ = self.sender.send(HostEvent::NativeWork(self.id));
    }
}

#[derive(Default)]
pub(super) struct Pool {
    queue: Option<mpsc::Sender<Job>>,
    threads: Vec<JoinHandle<()>>,
    pending: HashMap<usize, Rc<Env>>,
    delivering: Option<(Rc<Env>, Complete, Status, Raw)>,
}

impl Pool {
    fn enqueue(&mut self, job: Job, env: Rc<Env>) -> Result<(), ()> {
        if self.queue.is_none() {
            let (tx, rx) = mpsc::channel::<Job>();
            let rx = Arc::new(Mutex::new(rx));
            for _ in 0..4 {
                let inbox = rx.clone();
                let worker = thread::Builder::new()
                    .name("ibex-addon".into())
                    .spawn(move || {
                        WORKER.set(true);
                        loop {
                            let next = inbox.lock().unwrap().recv();
                            let Ok(job) = next else { break };
                            job.run();
                        }
                    });
                let Ok(worker) = worker else { break };
                self.threads.push(worker);
            }
            if self.threads.is_empty() {
                return Err(());
            }
            self.queue = Some(tx);
        }
        let id = job.id;
        self.queue.as_ref().unwrap().send(job).map_err(|_| ())?;
        self.pending.insert(id, env);
        Ok(())
    }

    pub(super) fn shutdown(&mut self) {
        self.queue.take();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

pub(in crate::host) fn has_work(vm: &mut Vm) -> bool {
    host(vm).is_some_and(|h| !h.workers.pending.is_empty())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_async_work(
    env: *const Env,
    resource: Raw,
    name: Raw,
    execute: Option<Execute>,
    complete: Option<Complete>,
    data: Raw,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| {
        let Some(execute) = execute else {
            return INVALID;
        };
        if out.is_null()
            || f.get(name).is_none()
            || (!resource.is_null() && !f.get(resource).is_some_and(|v| v.is_object()))
        {
            return INVALID;
        }
        // IDs are global so late notifications from an abandoned realm cannot
        // complete a different job installed on the same thread.
        let Ok(id) = NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        else {
            return FAILED;
        };
        let vm = f.scope.vm();
        let atom = vm.state.async_context_atom;
        let context = if atom == 0 {
            None
        } else {
            let global = Value::from_object(vm.roots.intrinsics.global_obj);
            let dispatch = ibex_vm::object::get_prop_by_atom(vm, global, atom);
            Some(vm.pin_host_root(dispatch, 0))
        };
        f.env.work.borrow_mut().insert(
            id,
            Work {
                execute,
                complete,
                data,
                context,
                state: None,
            },
        );
        unsafe { out.write(ptr::without_provenance_mut(id)) };
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_queue_async_work(env: *const Env, handle: Raw) -> Status {
    with_frame(env, |f| {
        let id = handle.addr();
        let mut works = f.env.work.borrow_mut();
        let Some(work) = works.get_mut(&id) else {
            return INVALID;
        };
        if work.state.is_some() {
            return FAILED;
        }
        let state = Arc::new(AtomicU8::new(QUEUED));
        let job = Job {
            id,
            execute: work.execute,
            env,
            data: work.data,
            state: state.clone(),
            sender: EVENT_LOOP.with(|el| el.borrow().sender()),
        };
        let Some(h) = host(f.scope.vm()) else {
            return FAILED;
        };
        if h.workers.enqueue(job, f.env.clone()).is_err() {
            return FAILED;
        }
        work.state = Some(state);
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_cancel_async_work(env: *const Env, handle: Raw) -> Status {
    with_pending(env, |f| {
        let works = f.env.work.borrow();
        let Some(work) = works.get(&handle.addr()) else {
            return INVALID;
        };
        let Some(state) = &work.state else {
            return FAILED;
        };
        if state
            .compare_exchange(QUEUED, CANCEL, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            OK
        } else {
            FAILED
        }
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_delete_async_work(env: *const Env, handle: Raw) -> Status {
    with_pending(env, |f| {
        let mut works = f.env.work.borrow_mut();
        let Some(work) = works.get(&handle.addr()) else {
            return INVALID;
        };
        if work
            .state
            .as_ref()
            .is_some_and(|s| s.load(Ordering::Acquire) != DELIVERED)
        {
            return FAILED;
        }
        if let Some(context) = works.remove(&handle.addr()).unwrap().context {
            f.scope.vm().unpin_host_root(context);
        }
        OK
    })
}

// The private async-context dispatcher calls this synchronously. Take the
// delivery first so complete can delete the work and queue another job.
fn deliver(vm: &mut Vm, _: Value, _: &[Value], _: u16) -> Result<Value, Value> {
    let Some((env, callback, status, data)) = host(vm).and_then(|h| h.workers.delivering.take())
    else {
        return Ok(Value::UNDEFINED);
    };
    invoke(vm, &env, Value::UNDEFINED, None, &[], data, |env, _, _| {
        unsafe { callback(env, status, data) };
        ptr::null_mut()
    })
}

pub(in crate::host) fn complete(vm: &mut Vm, id: usize) -> Result<(), VmError> {
    let Some(env) = host(vm).and_then(|h| h.workers.pending.get(&id)).cloned() else {
        return Ok(());
    };
    let (callback, status, data, context) = {
        let works = env.work.borrow();
        let work = &works[&id];
        let state = work.state.as_ref().unwrap();
        let status = match state.load(Ordering::Acquire) {
            FINISHED => OK,
            CANCELLED => 11, // napi_cancelled
            _ => return Ok(()),
        };
        state.store(DELIVERED, Ordering::Release);
        (
            work.complete,
            status,
            work.data,
            work.context.as_ref().and_then(|h| vm.read_host_root(h)),
        )
    };
    host(vm).unwrap().workers.pending.remove(&id);
    let Some(callback) = callback else {
        return Ok(());
    };
    host(vm).unwrap().workers.delivering = Some((env, callback, status, data));
    let result = if let Some(dispatch) = context {
        let mut scope = vm.root_scope();
        let dispatch = scope.root(dispatch);
        let module = register_external_native(scope.vm(), deliver);
        let cb = ibex_vm::alloc_external_native_method(scope.vm(), "", module, 0)
            .map_err(|_| VmError::OutOfMemory)?;
        let dispatch = scope.get(dispatch);
        scope
            .vm()
            .call_value(dispatch, Value::UNDEFINED, &[Value::from_object(cb)])
    } else {
        deliver(vm, Value::UNDEFINED, &[], 0)
    };
    host(vm).unwrap().workers.delivering = None;
    result
        .map(|_| ())
        .map_err(|e| VmError::Thrown(vm.format_value(e)))
}
