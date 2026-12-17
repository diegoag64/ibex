//! @ref LLP 0019.003#45-worker-threads — one trusted source VM and event loop per OS thread.

use super::{
    CLI_ARGV, CliHostHandle, EVENT_LOOP, HostEvent, alloc_str_val,
    run_shim_init, throw_io,
};
use crate::bundler::{BundlerMode, compile_for_run};
use super::ports::Packet;
use ibex_shared_mem::{SharedMemPolicy, SharedMemWakeup, WaiterRegistration};
use ibex_value::Value;
use ibex_vm::{
    InterruptHandle, Vm, VmConfig, VmError, alloc_external_native_fn, coerce::to_string_val,
    register_named_external_native,
};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::Sender,
    },
    thread,
    time::{Duration, Instant},
};

pub enum Event {
    Online(u64),
    Exit(u64, i32, Option<String>),
    Wake,
}

#[derive(Clone, Copy)]
struct Profile {
    web: bool,
    crypto: bool,
    lockdown: bool,
}

struct Stop {
    interrupt: InterruptHandle,
    cancelled: Arc<AtomicBool>,
    wake: Mutex<Option<Sender<HostEvent>>>,
}

impl Stop {
    fn new() -> Self {
        Self {
            interrupt: InterruptHandle::new(),
            cancelled: Arc::new(AtomicBool::new(false)),
            wake: Mutex::new(None),
        }
    }
    fn request(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.interrupt.request_abort();
        self.on_ready();
    }
}
struct Worker {
    stop: Arc<Stop>,
    handle: thread::JoinHandle<()>,
    referenced: bool,
}
// @ref LLP 0019.003#45-worker-threads — share only owned strings, never
// VM values or the Rust process environment. Preserve insertion order.
#[derive(Default)]
struct Environment {
    keys: Vec<String>,
    values: HashMap<String, String>,
}

impl Environment {
    fn set(&mut self, name: String, value: Option<String>) {
        if let Some(value) = value {
            if self.values.insert(name.clone(), value).is_none() {
                self.keys.push(name);
            }
        } else if self.values.remove(&name).is_some() {
            self.keys.retain(|key| key != &name);
        }
    }
}
type SharedEnv = Arc<Mutex<Environment>>;

struct State {
    profile: Profile,
    id: u64,
    initial: Option<Packet>,
    stop: Arc<Stop>,
    env: Option<SharedEnv>,
    children: HashMap<u64, Worker>,
    deadlines: Vec<Instant>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

fn sender() -> Sender<HostEvent> {
    EVENT_LOOP.with(|el| el.borrow().sender())
}

fn init(
    profile: Profile,
    id: u64,
    initial: Option<Packet>,
    stop: Arc<Stop>,
    env: Option<SharedEnv>,
) {
    STATE.with_borrow_mut(|slot| {
        *slot = Some(State {
            profile,
            id,
            initial,
            stop,
            env,
            children: HashMap::new(),
            deadlines: Vec::new(),
        })
    });
}

pub fn install_source_host(
    vm: &mut Vm,
    argv: Vec<String>,
    web: bool,
    crypto: bool,
    lockdown: bool,
) -> Result<CliHostHandle, VmError> {
    let profile = Profile {
        web,
        crypto,
        lockdown,
    };
    let stop = Arc::new(Stop::new());
    init(profile, 0, None, stop.clone(), None);
    profile.install(vm, argv, stop).inspect_err(|_| shutdown())
}

pub(super) fn shutdown() {
    if let Some(state) = STATE.with_borrow_mut(Option::take) {
        for worker in state.children.values() {
            worker.stop.request();
        }
        for (_, worker) in state.children {
            let _ = worker.handle.join();
        }
    }
}

pub(super) fn is_worker() -> bool {
    STATE.with_borrow(|slot| slot.as_ref().is_some_and(|s| s.id != 0))
}

pub(super) fn active() -> bool {
    STATE.with_borrow(|slot| {
        slot.as_ref().is_some_and(|s| s.children.values().any(|c| c.referenced))
    })
}

impl SharedMemWakeup for Stop {
    fn on_ready(&self) {
        if let Some(tx) = self.wake.lock().unwrap().as_ref() {
            let _ = tx.send(HostEvent::Worker(Event::Wake));
        }
    }
    fn schedule_timeout(&self, _: WaiterRegistration, deadline: Instant) {
        // Called on the registering VM. The shared-memory library resolves all
        // due registrations under its waiter lock at the next checkpoint.
        STATE.with_borrow_mut(|slot| slot.as_mut().unwrap().deadlines.push(deadline));
    }
}

pub(super) fn bound_wait(max: Duration) -> Duration {
    STATE.with_borrow(|slot| {
        slot.as_ref()
            .and_then(|s| s.deadlines.iter().min())
            .map_or(max, |t| {
                max.min(t.saturating_duration_since(Instant::now()))
            })
    })
}

pub(super) fn checkpoint(vm: &mut Vm) -> Result<(), VmError> {
    let pending = ibex_shared_mem::pending_wait_async_count(vm);
    STATE.with_borrow_mut(|slot| {
        if let Some(state) = slot {
            EVENT_LOOP.with_borrow_mut(|el| el.rules.sweep());
            if state.stop.cancelled.load(Ordering::Acquire)
                || (state.id != 0 && CliHostHandle::explicit_exit_code().is_some())
            {
                return Err(VmError::Thrown("Worker stopped".into()));
            }
            if pending == 0 {
                state.deadlines.clear();
            } else {
                let now = Instant::now();
                state.deadlines.retain(|t| *t > now);
            }
        }
        Ok(())
    })?;
    if pending != 0 {
        ibex_shared_mem::drain_wait_async(vm)?;
    }
    Ok(())
}

impl Profile {
    // @ref LLP 0019.003#6-source-loader — register the worker dispatcher only
    // from this entry. A reference from shared host setup links the compiler
    // into the stub even when no workers are ever allowed to start.
    fn install(
        self,
        vm: &mut Vm,
        argv: Vec<String>,
        stop: Arc<Stop>,
    ) -> Result<CliHostHandle, VmError> {
        // @ref LLP 0012#7-host-api-cratesibex-shared-mem — only trusted CLI threads can block.
        ibex_shared_mem::install(
            vm,
            SharedMemPolicy {
                can_block: true,
                interrupt: Some(stop.cancelled.clone()),
                wakeup: Some(stop.clone()),
                ..SharedMemPolicy::default()
            },
        )?;
        let handle = super::source_loader::install_source_host(vm, argv, self.web, self.crypto, self.lockdown)?;
        #[cfg(feature = "wasm")]
        if is_worker() {
            super::wasm::install(vm)?;
        }
        *stop.wake.lock().unwrap() = Some(sender());
        let module = register_named_external_native(vm, "ibex-standalone/workers", dispatch);
        let host = alloc_external_native_fn(vm, "workerHost", module, 0)
            .map_err(|_| VmError::OutOfMemory)?;
        let args = [Value::from_object(host), vm.root_at(handle.root_idx)];
        run_shim_init(
            vm,
            include_bytes!(concat!(env!("OUT_DIR"), "/cli_workers.ibc")),
            &args,
        )?;
        vm.sync_state_from_heap();
        Ok(handle)
    }
}

struct Parent {
    zone: Option<ibex_vm::host::HostTimeZone>,
    events: Sender<HostEvent>,
    directory: super::ports::Directory,
}

fn run(
    path: PathBuf,
    profile: Profile,
    id: u64,
    initial: Packet,
    stop: Arc<Stop>,
    parent: &Parent,
    env: Option<SharedEnv>,
) -> Result<i32, String> {
    let mut vm = Vm::new(VmConfig {
        lockdown: false,
        ..VmConfig::default()
    })
    .map_err(|e| e.to_string())?;
    vm.host_env.time_zone = parent.zone.clone();
    vm.set_interrupt_handle(Some(stop.interrupt.clone()));
    let exe = if crate::capabilities::restricted() {
        "ibex".to_owned()
    } else {
        std::env::current_exe().map_err(|e| e.to_string())?.to_string_lossy().into_owned()
    };
    let mut argv = vec![exe];
    if !path.as_os_str().is_empty() {
        argv.push(path.to_string_lossy().into_owned());
    }
    init(profile, id, Some(initial), stop.clone(), env);
    let handle = profile
        .install(&mut vm, argv, stop.clone())
        .map_err(|e| e.to_string())?;
    if stop.cancelled.load(Ordering::Acquire) {
        return Ok(1);
    }
    EVENT_LOOP.with_borrow_mut(|el| el.broadcasts.directory = parent.directory.clone());
    let _ = parent.events.send(HostEvent::Worker(Event::Online(id)));
    // @ref LLP 0019.003#45-worker-threads — inline programs use the launch
    // directory as their base. The private loader has no user entry to run.
    let base = if path.as_os_str().is_empty() {
        std::path::Path::new(".")
    } else {
        &path
    };
    let start = if super::source_loader::install(&mut vm, base, &[]).map_err(|e| e.to_string())? {
        let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/cli_start.ibc"));
        vm.run_source_module(bytes.to_vec(), Vec::new())
    } else if path.as_os_str().is_empty() {
        Ok(Value::UNDEFINED)
    } else {
        let compiled = compile_for_run(&path, BundlerMode::Native).map_err(|e| {
            if e.diagnostics.iter().any(|d| d.code == "E_SYNTAX") {
                format!("SyntaxError: {}", e.message)
            } else {
                e.message
            }
        })?;
        vm.run_source_module(compiled.ibc_bytes, compiled.source_files)
    };
    let result = handle.finish_entry(&mut vm, start).and_then(|value| {
        if let Some(reason) = vm.promise_rejection(value) {
            return Err(VmError::Thrown(vm.inspect_thrown(reason).summary));
        }
        handle.run_until_idle(&mut vm)
    });
    if let Some(code) = CliHostHandle::explicit_exit_code() {
        return Ok(code);
    }
    result.map_err(|e| match e {
        VmError::Thrown(msg) => msg,
        _ => e.to_string(),
    })?;
    Ok(handle.exit_code(&mut vm))
}

fn launch(vm: &Vm, state: &mut State, path: PathBuf, packet: Packet, share: bool) -> std::io::Result<u64> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let stop = Arc::new(Stop::new());
    let child = stop.clone();
    let profile = state.profile;
    let env = if share { state.env.clone() } else { None };
    let parent = EVENT_LOOP.with_borrow(|el| Parent {
        zone: vm.host_env.time_zone.clone(),
        events: el.sender(),
        directory: el.broadcasts.directory.clone(),
    });
    let authority = crate::capabilities::current();
    let handle = thread::Builder::new()
        .name(format!("ibex-worker-{id}"))
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if let Some(policy) = authority {
                    crate::capabilities::install(policy)?;
                } else {
                    crate::capabilities::allow_all()?;
                }
                run(path, profile, id, packet, child.clone(), &parent, env)
            }))
            .unwrap_or_else(|_| Err("Worker panicked".into()));
            shutdown();
            let (code, error) = if child.cancelled.load(Ordering::Acquire) {
                (1, None)
            } else {
                match result {
                    Ok(n) => (n, None),
                    Err(e) => (1, Some(e)),
                }
            };
            let _ = parent.events.send(HostEvent::Worker(Event::Exit(id, code, error)));
        })?;
    state.children.insert(
        id,
        Worker {
            stop,
            handle,
            referenced: true,
        },
    );
    Ok(id)
}

pub(super) fn deliver(handle: &CliHostHandle, vm: &mut Vm, event: Event) -> Result<(), VmError> {
    let (kind, id, code, error) = match event {
        Event::Wake => return Ok(()),
        Event::Online(id) => (1, id, 0, None),
        Event::Exit(id, code, error) => {
            if let Some(worker) = STATE.with_borrow_mut(|s| s.as_mut()?.children.remove(&id)) {
                let _ = worker.handle.join();
            }
            (2, id, code, error)
        }
    };
    let message = match error {
        Some(e) => alloc_str_val(vm, &e).map_err(|_| VmError::OutOfMemory)?,
        None => Value::UNDEFINED,
    };
    handle.call_hook(
        vm,
        "onWorkerEvent",
        &[
            Value::from_f64(kind as f64),
            Value::from_f64(id as f64),
            Value::from_f64(code as f64),
            message,
        ],
    )
}

// Private operation numbers shared with the compiled cli_workers.js bridge.
const THREAD: u64 = 0;
const SPAWN: u64 = 7;
const INITIAL: u64 = 8;
const KEEP: u64 = 9;
const STOP: u64 = 10;
const ARGV: u64 = 11;
const WAIT: u64 = 12;
const RULES: u64 = 13;
const ENV_INIT: u64 = 14;
const ENV_GET: u64 = 15;
const ENV_SET: u64 = 16;
const ENV_KEYS: u64 = 17;

fn dispatch(vm: &mut Vm, _: Value, args: &[Value], _: u16) -> Result<Value, Value> {
    let number = |i: usize| args.get(i).and_then(|v| v.as_f64()).unwrap_or_default() as u64;
    let op = number(0);
    let id = number(1);
    let enable = args.get(2).and_then(|v| v.as_bool()).unwrap_or(false);
    STATE.with_borrow_mut(|slot| {
        let s = slot
            .as_mut()
            .ok_or_else(|| throw_io(vm, "Worker host is closed"))?;
        match op {
            THREAD => return Ok(Value::from_f64(s.id as f64)),
            RULES => return EVENT_LOOP.with_borrow_mut(|el| el.rules.sync(vm, args, id as usize)),
            ENV_INIT => {
                let mut items = super::proc_ops::read_js_string_array(vm, args[1])?.into_iter();
                let mut env = Environment::default();
                while let (Some(key), Some(value)) = (items.next(), items.next()) {
                    env.set(key, Some(value));
                }
                s.env = Some(Arc::new(Mutex::new(env)));
            }
            ENV_GET | ENV_SET | ENV_KEYS => {
                // Release the lock before allocating in the receiving VM.
                let env = s
                    .env
                    .as_ref()
                    .ok_or_else(|| throw_io(vm, "No shared worker environment"))?;
                if op == ENV_KEYS {
                    let keys = env.lock().unwrap().keys.clone();
                    return super::alloc_str_array(vm, &keys);
                }
                let mut name = to_string_val(vm, args[1])?;
                if let Some(end) = name.find('\0') {
                    name.truncate(end);
                }
                if op == ENV_GET {
                    let value = env.lock().unwrap().values.get(&name).cloned();
                    return value.map_or(Ok(Value::UNDEFINED), |v| alloc_str_val(vm, &v));
                }
                let value = args.get(2).map(|v| to_string_val(vm, *v)).transpose()?;
                env.lock().unwrap().set(name, value);
            }
            WAIT => return EVENT_LOOP.with_borrow_mut(|el| {
                let packet = el.ports.get(&id).and_then(|p| p.wait(&s.stop.cancelled).ok())
                    .ok_or_else(|| throw_io(vm, "Module loader thread exited during registration"))?;
                packet.decode(vm, el)
            }),
            SPAWN => {
                let path = PathBuf::from(to_string_val(vm, args[1])?);
                if let Some(policy) = crate::capabilities::current() {
                    if !policy.worker {
                        return Err(crate::capabilities::denied(vm, "worker", ""));
                    }
                    if !path.as_os_str().is_empty() {
                        policy
                            .load(&path, false)
                            .map_err(|_| crate::capabilities::error(vm, "module.load"))?;
                    }
                }
                let packet = EVENT_LOOP.with_borrow_mut(|el| Packet::encode(vm, el, args, None))?;
                let share = args.get(6).and_then(|v| v.as_bool()).unwrap_or(false);
                let id = launch(vm, s, path, packet, share).map_err(|e| throw_io(vm, &e.to_string()))?;
                return Ok(Value::from_f64(id as f64));
            }
            INITIAL => {
                if let Some(packet) = s.initial.take() {
                    return EVENT_LOOP.with_borrow_mut(|el| packet.decode(vm, el));
                }
            }
            KEEP => {
                if let Some(worker) = s.children.get_mut(&id) {
                    worker.referenced = enable;
                }
            }
            STOP => {
                if let Some(worker) = s.children.get_mut(&id) {
                    worker.stop.request();
                }
            }
            ARGV => {
                if let Some(label) = args.get(1) {
                    let args = super::proc_ops::read_js_string_array(vm, *label)?;
                    CLI_ARGV.with_borrow_mut(|v| v.extend(args));
                }
            }
            _ => {}
        }
        Ok(Value::UNDEFINED)
    })
}
