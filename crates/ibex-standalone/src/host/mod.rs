//! Modular Tier 1 + opt-in CLI host for `ibex-stub` (`LLP 0019`).
//!
//! Organizes host operations into pay-for-what-you-use feature modules:
//! - Always in `cli`: `event_loop`, `proc_ops`, `fs_ops`
//! - `#[cfg(feature = "zlib")]`: `zlib_ops` (gzip, deflate, Brotli and Zstandard)
//! - `#[cfg(feature = "crypto")]`: `crypto_ops` (`node:crypto` + `ibex-web-core/subtle-crypto`)
//! - `#[cfg(feature = "net")]`: `net_ops` (`fetch()` via `B1-tokio/hyper` + `rustls` + OS CA store)

mod child_io;
mod ports;
#[cfg(any(feature = "builder", feature = "wasm"))]
mod native_state;
#[cfg(unix)]
mod ipc;
#[cfg(unix)]
pub use ipc::capture_parent_channel;
mod child_ops;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod os_ops;
#[cfg(feature = "workers")]
mod workers;
#[cfg(feature = "workers")]
pub use workers::install_source_host;
#[cfg(all(feature = "builder", not(feature = "workers")))]
pub use source_loader::install_source_host;
pub(crate) mod constants;
#[cfg(feature = "crypto")]
pub mod crypto_ops;
#[cfg(all(feature = "net", unix))]
mod dns_ops;
#[cfg(feature = "net")]
mod dgram_ops;
pub mod event_loop;
mod fs_io;
pub mod fs_ops;
mod fs_watch;
#[cfg(feature = "net")]
mod http_client_ops;
#[cfg(feature = "net")]
mod http2_ops;
#[cfg(feature = "net")]
pub mod http_server_ops;
#[cfg(feature = "net")]
pub mod net_ops;
#[cfg(all(feature = "node-api", any(target_os = "macos", target_os = "linux")))]
mod node_api;
pub mod proc_ops;
mod time_zone;
mod strings;
#[cfg(feature = "builder")]
mod source_loader;
#[cfg(feature = "builder")]
mod script_context;
#[cfg(feature = "wasm")]
mod wasm;
#[cfg(feature = "wasm")]
pub use wasm::install as install_wasm;
#[cfg(feature = "net")]
mod tcp_ops;
#[cfg(feature = "builder")]
pub use source_loader::{install_command_loader, install_source_loader, install_source_loader_with_preloads, install_test_loader};
#[cfg(feature = "sqlite")]
pub mod sqlite_ops;
#[cfg(feature = "net")]
pub mod ws_ops;
#[cfg(feature = "zlib")]
pub mod zlib_ops;
use crate::vfs::EmbeddedVfs;
use event_loop::{EventLoop, HostEvent, attach_signal_bridge, ignore_sigpipe_once};
use ibex_heap::{ArrayBufferCell, CellHeader, CellKind, ElementsKind, TypedArrayCell, TypedArrayKind};
use ibex_value::{HeapPtr32, Value};
use ibex_vm::array::{alloc_array, array_push};
use ibex_vm::coerce::to_string_val;
use ibex_vm::object::{alloc_object_with_proto, get_prop_by_atom, put_own_prop_unchecked};
use ibex_vm::stack_trace::make_error_with_proto;
use ibex_vm::typed_array::{
    alloc_array_buffer_from_box, alloc_typed_array_view, is_typed_array_detached,
};
use ibex_vm::{
    ConsoleLevel, ExternalNativeFn, HostConsole, Vm, VmError, alloc_external_native_fn,
    register_named_external_native,
};
use std::cell::{Cell, RefCell};
use std::io;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

/// Output sink callback for embedded hosts: `(is_stderr, bytes)`.
pub type OutputSink = Arc<dyn Fn(bool, &[u8]) + Send + Sync>;
/// Exit callback for embedded hosts: replaces `std::process::exit(code)`.
pub type ExitHook = Arc<dyn Fn(i32) + Send + Sync>;
/// Background invalidation hook for embedded TUI hosts: `tui.invalidate(source?)`.
pub type InvalidateHook = Arc<dyn Fn(Option<&str>) + Send + Sync>;

/// Configuration for embedding `ibex-standalone` inside a parent host that owns the OS
/// terminal, signals, and outer poll loop (e.g., `exact-tui-stub`, `LLP 0019.001`).
///
/// @ref LLP 0019.001#31-process--tty-ownership-exact-terminal-is-sole-owner — embedded host mode
#[derive(Clone, Default)]
pub struct EmbeddedHostConfig {
    /// Allow spawning the fd-0 stdin reader thread (`false` when parent owns TTY;
    /// `true` when fd 0 is piped and parent opened `/dev/tty` for interactive input).
    pub allow_stdin: bool,
    /// Allow `process.stdin.setRawMode` to mutate `termios` (`false` when parent owns TTY).
    pub allow_raw_mode: bool,
    /// Install raw `SIGINT`/`SIGTERM` signal bridge (`false` when parent owns signals/RawGuard).
    pub install_signal_bridge: bool,
    /// Sink for `process.stdout`, `process.stderr`, and `console.*` output.
    pub output_sink: Option<OutputSink>,
    /// Callback invoked by `process.exit(code)` instead of `std::process::exit(code)`.
    pub on_exit: Option<ExitHook>,
    /// Callback invoked by ambient `tui.invalidate(source?)`.
    pub on_invalidate: Option<InvalidateHook>,
}

static CLI_CONSOLE_IBC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cli_console.ibc"));
static CLI_STACK_IBC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cli_stack.ibc"));
static CLI_ASYNC_IBC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cli_async.ibc"));
static CLI_CLONE_IBC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cli_clone.ibc"));
static CLI_STREAMS_IBC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cli_streams.ibc"));
static CLI_CORE_IBC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cli_core.ibc"));
static CLI_UTILS_IBC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cli_utils.ibc"));
#[cfg(feature = "crypto")]
static CLI_EXTRAS_IBC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cli_extras.ibc"));
#[cfg(feature = "sqlite")]
static CLI_SQLITE_IBC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cli_sqlite.ibc"));

thread_local! {
    pub(crate) static CLI_ARGV: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    pub(crate) static START_INSTANT: RefCell<Option<Instant>> = const { RefCell::new(None) };
    pub(crate) static EXPLICIT_EXIT: RefCell<Option<i32>> = const { RefCell::new(None) };
    pub(crate) static EVENT_LOOP: RefCell<EventLoop> = RefCell::new(EventLoop::new());
    pub(crate) static EMBEDDED_VFS: RefCell<Arc<EmbeddedVfs>> = RefCell::new(Arc::new(EmbeddedVfs::new()));
    pub(crate) static EMBEDDED_CONFIG: RefCell<Option<EmbeddedHostConfig>> = const { RefCell::new(None) };
}

/// Mount an [`EmbeddedVfs`] for transparent `node:fs` reads inside this process.
pub fn set_embedded_vfs(vfs: EmbeddedVfs) {
    EMBEDDED_VFS.with(|cell| *cell.borrow_mut() = Arc::new(vfs));
}

/// Return freed small/medium malloc magazines back to OS footprint accounting on sustained idle
/// (`LLP 0026.001` §2.3).
fn purge_allocator_pages() {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        unsafe {
            let _ = malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> std::ffi::c_int;
        }
        unsafe {
            let _ = malloc_trim(0);
        }
    }
}

/// Handle returned by [`install_cli_host`] or [`attach_restored_cli_host`].
pub struct CliHostHandle {
    root_idx: usize,
    #[cfg_attr(not(feature = "net"), allow(dead_code))]
    http_server_root_idx: Option<usize>,
    idle_since: Cell<Option<Instant>>,
    last_idle_ext_epoch: Cell<u64>,
    last_registry_major: Cell<u64>,
}

impl Drop for CliHostHandle {
    fn drop(&mut self) {
        let _ = EVENT_LOOP.try_with(|el| {
            if let Ok(mut el) = el.try_borrow_mut() {
                el.ports.clear();
                el.broadcasts = Default::default();
                el.children.clear();
                #[cfg(unix)]
                el.channels.clear();
                el.watches = Default::default();
                el.shutdown_network();
            }
        });
        #[cfg(feature = "workers")]
        workers::shutdown();
    }
}

impl CliHostHandle {
    fn new(root_idx: usize, http_server_root_idx: Option<usize>) -> Self {
        Self {
            root_idx,
            http_server_root_idx,
            idle_since: Cell::new(None),
            last_idle_ext_epoch: Cell::new(0),
            last_registry_major: Cell::new(0),
        }
    }

    /// Drive the unified single-threaded EventLoop until all `ref`'d timers, streaming `stdin`,
    /// async child processes, sockets, servers and in-flight `fetch()` requests complete.
    pub fn run_until_idle(&self, vm: &mut Vm) -> Result<(), VmError> {
        const IDLE_RECLAIM_DELAY: Duration = Duration::from_millis(250);
        const IDLE_RECLAIM_THRESHOLD_BYTES: usize = 256 * 1024;

        loop {
            #[cfg(feature = "workers")]
            workers::checkpoint(vm)?;
            // 1. Finish the previous turn before selecting timers.
            self.drain_jobs(vm)?;

            // @ref LLP 0019.003#4-scheduling — an unref'ed immediate
            // alone cannot start a turn, even if its deadline has passed.
            let due = if has_active_work(vm) {
                EVENT_LOOP.with(|el| el.borrow_mut().pop_due_timers())
            } else {
                Vec::new()
            };
            let mut progressed = !due.is_empty();
            for id in due {
                self.call_hook(vm, "onTimer", &[Value::from_f64(id as f64)])?;
                self.drain_jobs(vm)?;
            }

            // 3. Bound each burst so continuously ready sockets cannot starve timers.
            // Pull one event at a time so each chunk/message runs its microtask handler
            // (and releases short-lived external buffers) before allocating the next chunk.
            for _ in 0..64 {
                let Some(ev) = EVENT_LOOP.with(|el| el.borrow().try_recv_event()) else {
                    break;
                };
                progressed = true;
                self.dispatch_event(vm, ev)?;
                self.drain_jobs(vm)?;
            }

            #[cfg(all(feature = "node-api", any(target_os = "macos", target_os = "linux")))]
            let progressed = node_api::pump(self, vm)? || progressed;
            if progressed {
                self.idle_since.set(None);
            }
            // 4. Exit when no active handles remain
            let mut active = has_active_work(vm);
            if self.sweep_weak_refs(vm, !active)? {
                self.drain_jobs(vm)?;
                active = has_active_work(vm);
            }
            if !active {
                let code = self.exit_code(vm);
                self.call_hook(vm, "onBeforeExit", &[Value::from_f64(code as f64)])?;
                self.drain_jobs(vm)?;
                let still_active = has_active_work(vm);
                if !still_active {
                    let final_code = self.exit_code(vm);
                    // Exit listeners often perform final assertions. Surface a throw
                    // just like a failure in any other synchronous host callback.
                    return self.call_hook(vm, "onExit", &[Value::from_f64(final_code as f64)]);
                }
                EVENT_LOOP.with_borrow_mut(|el| el.resume_broadcasts());
                continue;
            }

            // 5. Park until next HostEvent or earliest timer deadline.
            // If sustained idle (>= 250ms with no timers/events) AND uncollected burst
            // allocations exist, run one major GC + allocator pressure relief and disarm
            // so parked tabs settle with zero periodic wakeups (`LLP 0026.001` §2.3).
            if !progressed {
                let (nursery_dirty, _ext_live, ext_allocs, _major_gcs) = vm.reclaim_telemetry();
                let ext_delta = ext_allocs.saturating_sub(self.last_idle_ext_epoch.get());
                let armed = nursery_dirty >= IDLE_RECLAIM_THRESHOLD_BYTES
                    || ext_delta >= IDLE_RECLAIM_THRESHOLD_BYTES as u64;
                let ev = if armed {
                    let now = Instant::now();
                    let since = self.idle_since.get().unwrap_or_else(|| {
                        self.idle_since.set(Some(now));
                        now
                    });
                    let elapsed = now.duration_since(since);
                    if elapsed >= IDLE_RECLAIM_DELAY {
                        let _ = vm.collect_major();
                        purge_allocator_pages();
                        let (_, _, new_ext_allocs, _) = vm.reclaim_telemetry();
                        self.last_idle_ext_epoch.set(new_ext_allocs);
                        self.idle_since.set(None);
                        EVENT_LOOP.with(|el| el.borrow_mut().wait_next())
                    } else {
                        let wait = IDLE_RECLAIM_DELAY
                            .saturating_sub(elapsed)
                            .max(Duration::from_millis(5));
                        EVENT_LOOP.with(|el| el.borrow_mut().wait_next_bounded(wait))
                    }
                } else {
                    self.idle_since.set(None);
                    EVENT_LOOP.with(|el| el.borrow_mut().wait_next())
                };
                if let Some(ev) = ev {
                    self.idle_since.set(None);
                    self.dispatch_event(vm, ev)?;
                    self.drain_jobs(vm)?;
                }
            }
        }
    }

    /// @ref LLP 0019.003#48-standalone-finalizers — use the same between-turn
    /// weak pass as native resources. Registration alone never keeps a loop alive.
    fn sweep_weak_refs(&self, vm: &mut Vm, idle: bool) -> Result<bool, VmError> {
        #[cfg(any(feature = "builder", feature = "wasm"))]
        let native_sweep = native_state::NativeState::sweep(vm, idle)?;
        #[cfg(not(any(feature = "builder", feature = "wasm")))]
        let native_sweep = false;
        let epoch = vm.reclaim_telemetry().3;
        if !idle && !native_sweep && epoch == self.last_registry_major.get() {
            return Ok(false);
        }
        self.last_registry_major.set(epoch);
        let atom = vm.roots.atoms.intern("onFinalize");
        if !get_prop_by_atom(vm, vm.root_at(self.root_idx), atom).is_object() {
            return Ok(native_sweep);
        }
        if !native_sweep {
            vm.clear_weak_refs()?;
            self.last_registry_major.set(vm.reclaim_telemetry().3);
        }
        self.call_hook(vm, "onFinalize", &[])?;
        Ok(true)
    }

    fn dispatch_event(&self, vm: &mut Vm, ev: HostEvent) -> Result<(), VmError> {
        match ev {
            HostEvent::StdinChunk(bytes) => {
                let v = alloc_u8_array(vm, bytes).map_err(|_| VmError::OutOfMemory)?;
                self.call_hook(vm, "onStdinChunk", &[v])
            }
            #[cfg(feature = "workers")]
            HostEvent::Worker(event) => workers::deliver(self, vm, event),
            HostEvent::MessagePort(id) => self.call_hook(vm, "onPortEvent", &[Value::from_f64(id as f64)]),
            HostEvent::Broadcast => ports::deliver_broadcast(self, vm),
            HostEvent::Fs(event) => fs_ops::deliver(self, vm, *event),
            #[cfg(feature = "crypto")]
            HostEvent::Crypto(id, result) => crypto_ops::deliver(self, vm, id, result),
            HostEvent::FsWatch(event) => fs_watch::deliver(self, vm, *event),
            HostEvent::StdinEof => {
                EVENT_LOOP.with(|el| el.borrow_mut().mark_stdin_eof());
                self.call_hook(vm, "onStdinEof", &[])
            }
            #[cfg(unix)]
            HostEvent::Ipc(id, event) => ipc::deliver(self, vm, id, event),
            HostEvent::ChildRead(id, fd, bytes) => {
                let data = if bytes.is_empty() {
                    Value::NULL
                } else {
                    alloc_u8_array(vm, bytes).map_err(|_| VmError::OutOfMemory)?
                };
                self.call_hook(vm, "onChildEvent", &[
                    Value::from_f64(id as f64), Value::from_f64(fd as f64), data,
                ])
            }
            HostEvent::ChildWritten(id, fd, error) => {
                child_ops::finish_write(id, fd);
                let result = error.map_or(Value::NULL, |kind| throw_errno(vm, &kind.into(), "write", None));
                self.call_hook(vm, "onChildEvent", &[
                    Value::from_f64(id as f64), Value::from_f64(-(fd as f64)), result,
                ])
            }
            HostEvent::ChildExit(id, code) => self.call_hook(vm, "onChildEvent", &[
                Value::from_f64(id as f64), Value::from_f64(3.0), Value::from_f64(code as f64),
            ]),
            HostEvent::Signal(sig) => {
                let v = alloc_str_val(vm, sig).map_err(|_| VmError::OutOfMemory)?;
                self.call_hook(vm, "onSignal", &[v])
            }
            #[cfg(feature = "net")]
            HostEvent::Tcp(ev) => tcp_ops::deliver(self, vm, ev),
            #[cfg(feature = "net")]
            HostEvent::Datagram(ev) => dgram_ops::deliver(self, vm, ev),
            #[cfg(feature = "net")]
            HostEvent::Http2(ev) => http2_ops::deliver(self, vm, ev),
            #[cfg(all(feature = "net", unix))]
            HostEvent::Dns(ev) => dns_ops::deliver(vm, ev),
            #[cfg(feature = "net")]
            HostEvent::Net(net_ev) => net_ops::handle_net_event(vm, net_ev),
            #[cfg(feature = "net")]
            HostEvent::Ws(ws_ev) => ws_ops::handle_ws_event(vm, ws_ev),
            #[cfg(feature = "net")]
            HostEvent::HttpServer(srv_ev) => {
                http_server_ops::handle_http_server_event(vm, self.http_server_root_idx, srv_ev)
            }
            #[cfg(all(feature = "node-api", any(target_os = "macos", target_os = "linux")))]
            HostEvent::NativeWork(id) => node_api::complete(vm, id),
            HostEvent::Wake => Ok(()),
        }
    }

    /// Clone a sender for waking or posting events into this thread's `EventLoop`.
    pub fn event_sender(&self) -> Sender<HostEvent> {
        EVENT_LOOP.with(|el| el.borrow().sender())
    }

    /// Drive one non-blocking (or bounded-wait) pump of timers, microtasks, and queued
    /// `HostEvent`s for an embedder-owned worker thread (`LLP 0019.001`).
    ///
    /// Returns `Ok(true)` if any timer, microtask, or event was processed.
    pub fn pump_once(&self, vm: &mut Vm, wait: Option<Duration>) -> Result<bool, VmError> {
        self.drain_jobs(vm)?;
        let mut progressed = false;
        let due = EVENT_LOOP.with(|el| el.borrow_mut().pop_due_timers());
        if !due.is_empty() {
            progressed = true;
            for id in due {
                self.call_hook(vm, "onTimer", &[Value::from_f64(id as f64)])?;
                self.drain_jobs(vm)?;
            }
        }

        let queued = EVENT_LOOP.with(|el| el.borrow().try_drain_events());
        if !queued.is_empty() {
            progressed = true;
            for ev in queued {
                self.dispatch_event(vm, ev)?;
                self.drain_jobs(vm)?;
            }
        }
        #[cfg(all(feature = "node-api", any(target_os = "macos", target_os = "linux")))]
        let mut progressed = node_api::pump(self, vm)? || progressed;
        if !progressed
            && let Some(max_wait) = wait
            && let Some(ev) = EVENT_LOOP.with(|el| el.borrow_mut().wait_next_bounded(max_wait))
        {
            progressed = true;
            self.dispatch_event(vm, ev)?;
            self.drain_jobs(vm)?;
        }

        Ok(progressed)
    }

    /// @ref LLP 0019.003#4-scheduling — each host callback ends a turn. A promise
    /// reaction can enqueue ticks, and those ticks can in turn schedule more jobs.
    pub fn drain_jobs(&self, vm: &mut Vm) -> Result<(), VmError> {
        self.call_hook(vm, "drainTicks", &[])?;
        loop {
            vm.drain_microtasks()?;
            if self.invoke_hook(vm, "drainTicks", &[Value::TRUE])?.as_bool() == Some(true) {
                continue;
            }
            // A tick can still attach a catch. After each batch of reports
            // give ticks and reactions the same opportunity before timers.
            let reported = vm.drain_rejection_events(|vm, promise, reason, context| {
                let handled = Value::from_bool(reason.is_none());
                let args = [promise, handled, reason.unwrap_or(Value::UNDEFINED), context];
                self.call_hook(vm, "onRejection", &args)
            })?;
            if !reported {
                #[cfg(feature = "builder")]
                vm.finish_gc_job();
                return Ok(());
            }
            self.call_hook(vm, "drainTicks", &[])?;
        }
    }

    /// Inline entries lack the source loader that normally installs execArgv.
    pub fn runtime_flags(&self, vm: &mut Vm, flags: &[String]) -> Result<(), VmError> {
        let args = alloc_str_array(vm, flags).map_err(|_| VmError::OutOfMemory)?;
        self.call_hook(vm, "runtimeFlags", &[args])
    }

    fn call_hook(&self, vm: &mut Vm, name: &str, args: &[Value]) -> Result<(), VmError> {
        self.invoke_hook(vm, name, args).map(|_| ())
    }

    fn invoke_hook(&self, vm: &mut Vm, name: &str, args: &[Value]) -> Result<Value, VmError> {
        let obj = vm.root_at(self.root_idx);
        let atom = vm.roots.atoms.intern(name);
        let fn_val = get_prop_by_atom(vm, obj, atom);
        if !fn_val.is_object() {
            return Ok(Value::UNDEFINED);
        }
        vm.call_value(fn_val, Value::UNDEFINED, args)
            .map_err(|exc| VmError::Thrown(vm.format_value(exc)))
    }

    /// Read `process.exitCode` (defaulting to `0`), or an explicit `process.exit(code)` code.
    pub fn exit_code(&self, vm: &mut Vm) -> i32 {
        if let Some(code) = EXPLICIT_EXIT.with(|c| *c.borrow()) {
            return code;
        }
        let obj = vm.root_at(self.root_idx);
        let atom = vm.roots.atoms.intern("getExitCode");
        let fn_val = get_prop_by_atom(vm, obj, atom);
        match vm.call_value(fn_val, Value::UNDEFINED, &[]) {
            Ok(v) => v.as_f64().unwrap_or(0.0) as i32,
            Err(_) => 1,
        }
    }

    /// Returns `Some(code)` if JS called `process.exit(code)`.
    pub fn explicit_exit_code() -> Option<i32> {
        EXPLICIT_EXIT.with(|c| *c.borrow())
    }

    /// Reject `--snapshot` capture if any live host handles exist.
    pub fn check_snapshot_clean() -> Result<(), String> {
        #[cfg(feature = "sqlite")]
        if sqlite_ops::has_open_databases() {
            return Err("cannot capture --snapshot with an open SQLite database".into());
        }
        EVENT_LOOP.with(|el| el.borrow().check_snapshot_clean())
    }
}

/// Named external native dispatchers for restoring an `IBS0` snapshot with `ibex-standalone`.
pub fn snapshot_natives() -> Vec<(&'static str, ExternalNativeFn)> {
    let mut out = ibex_web_core::snapshot_natives();
    out.push(("ibex-standalone/cli", dispatch_cli_host));
    out
}

/// Re-bind live OS `argv`, `env`, `osInfo`, `ttySize`, and monotonic clock onto a restored `IBS0` VM.
pub fn attach_restored_cli_host(vm: &mut Vm, argv: Vec<String>) -> Result<CliHostHandle, VmError> {
    attach_restored_cli_host_inner(vm, argv, None)
}

/// Re-bind a restored `IBS0` VM inside an embedded parent host (`LLP 0019.001`).
pub fn attach_restored_cli_host_embedded(
    vm: &mut Vm,
    argv: Vec<String>,
    embedded: EmbeddedHostConfig,
) -> Result<CliHostHandle, VmError> {
    attach_restored_cli_host_inner(vm, argv, Some(embedded))
}

fn attach_restored_cli_host_inner(
    vm: &mut Vm,
    argv: Vec<String>,
    embedded: Option<EmbeddedHostConfig>,
) -> Result<CliHostHandle, VmError> {
    if embedded.is_none() {
        vm.enable_rejection_events();
    }
    let install_signals = embedded.as_ref().is_none_or(|c| c.install_signal_bridge);
    let output_sink = embedded.as_ref().and_then(|c| c.output_sink.clone());
    let has_invalidate = embedded.as_ref().is_some_and(|c| c.on_invalidate.is_some());
    EMBEDDED_CONFIG.with(|cell| *cell.borrow_mut() = embedded);

    ignore_sigpipe_once();
    fs_ops::reset_fd_table();
    #[cfg(feature = "crypto")]
    crypto_ops::reset();
    #[cfg(feature = "zlib")]
    zlib_ops::reset();
    #[cfg(feature = "sqlite")]
    sqlite_ops::reset_sqlite_conns();
    #[cfg(feature = "net")]
    http_server_ops::reset_http_server_state();
    CLI_ARGV.with(|cell| *cell.borrow_mut() = argv);
    START_INSTANT.with(|cell| *cell.borrow_mut() = Some(Instant::now()));
    EXPLICIT_EXIT.with(|cell| *cell.borrow_mut() = None);
    let tx = EVENT_LOOP.with(|el| {
        let mut el = el.borrow_mut();
        el.reset();
        el.sender()
    });
    let intr = vm.interrupt_handle().cloned().unwrap_or_else(|| {
        let h = ibex_vm::InterruptHandle::new();
        vm.set_interrupt_handle(Some(h.clone()));
        h
    });
    if install_signals {
        attach_signal_bridge(tx, intr);
    }
    if let Some(sink) = output_sink {
        vm.host_env.console = Some(HostConsole::new(move |level, msg| {
            let is_err = matches!(level, ConsoleLevel::Warn | ConsoleLevel::Error);
            let mut line = Vec::with_capacity(msg.len() + 1);
            line.extend_from_slice(msg.as_bytes());
            line.push(b'\n');
            sink(is_err, &line);
        }));
    }

    let mod_id = register_named_external_native(vm, "ibex-standalone/cli", dispatch_cli_host);
    #[cfg(feature = "net")]
    {
        net_ops::install_net_fetch(vm, mod_id)?;
        ws_ops::attach_net_websocket(vm);
    }
    if has_invalidate {
        install_tui_global(vm, mod_id)?;
    }

    let handle_val = vm.get_global("__ibex_cli_handle");
    if !handle_val.is_object() {
        return Err(VmError::Thrown(
            "snapshot missing __ibex_cli_handle".to_string(),
        ));
    }
    let root_idx = vm.push_root(handle_val);
    let http_server_root_idx = {
        let srv_val = vm.get_global("__ibex_http_server_handle");
        if srv_val.is_object() {
            Some(vm.push_root(srv_val))
        } else {
            None
        }
    };
    let atom = vm.roots.atoms.intern("refreshRuntime");
    let refresh_fn = get_prop_by_atom(vm, vm.root_at(root_idx), atom);
    vm.call_value(refresh_fn, Value::UNDEFINED, &[])
        .map_err(|exc| VmError::Thrown(vm.format_value(exc)))?;
    vm.sync_state_from_heap();
    Ok(CliHostHandle::new(root_idx, http_server_root_idx))
}

fn inflate_shim_ibc(raw: &[u8]) -> Result<Vec<u8>, VmError> {
    use flate2::read::DeflateDecoder;
    use std::io::Read as _;
    let mut out = Vec::with_capacity(raw.len().saturating_mul(2));
    DeflateDecoder::new(raw)
        .read_to_end(&mut out)
        .map_err(|e| VmError::Thrown(format!("failed to inflate embedded CLI shim: {e}")))?;
    Ok(out)
}

fn run_shim_init(vm: &mut Vm, ibc: &[u8], args: &[Value]) -> Result<Value, VmError> {
    let mut rooted = Vec::with_capacity(args.len());
    let base = if let Some(&first) = args.first() {
        let r0 = vm.push_root(first);
        rooted.push(r0);
        for &a in &args[1..] {
            rooted.push(vm.push_root(a));
        }
        Some(r0)
    } else {
        None
    };

    let decoded = match inflate_shim_ibc(ibc) {
        Ok(b) => b,
        Err(e) => {
            if let Some(b) = base {
                vm.pop_roots(b);
            }
            return Err(e);
        }
    };

    let ns = match vm.run_module(decoded) {
        Ok(v) => v,
        Err(e) => {
            if let Some(b) = base {
                vm.pop_roots(b);
            }
            return Err(e);
        }
    };
    let r_ns = vm.push_root(ns);
    let a_init = vm.roots.atoms.intern("init");
    let ns_live = vm.root_at(r_ns);
    let init_fn = get_prop_by_atom(vm, ns_live, a_init);
    let live_args: Vec<Value> = rooted.iter().map(|&idx| vm.root_at(idx)).collect();
    let res = vm.call_value(init_fn, Value::UNDEFINED, &live_args);
    vm.pop_roots(base.unwrap_or(r_ns));
    res.map_err(|exc| VmError::Thrown(vm.format_value(exc)))
}

/// Install `ibex-web-core` + modular Tier 1 CLI host (`process`, `Buffer`, `fs`, `path`, etc.).
pub fn install_cli_host(
    vm: &mut Vm,
    argv: Vec<String>,
    enable_web_fetch: bool,
    lockdown: bool,
) -> Result<CliHostHandle, VmError> {
    install_cli_host_with_profile(vm, argv, enable_web_fetch, cfg!(feature = "crypto"), lockdown)
}

/// Install the compiled-in features of the local runner with optional crypto.
pub fn install_cli_host_with_profile(
    vm: &mut Vm,
    argv: Vec<String>,
    enable_web_fetch: bool,
    enable_crypto: bool,
    lockdown: bool,
) -> Result<CliHostHandle, VmError> {
    let net = cfg!(feature = "net") && enable_web_fetch;
    install_cli_host_with_net_profile(vm, argv, enable_web_fetch, enable_crypto, net, lockdown)
}

struct HostFeatures {
    source: bool,
    crypto: bool,
    net: bool,
    sqlite: bool,
}

/// @ref LLP 0019.003#3-built-in-identity-and-discovery — snapshot only the target stub's built-ins.
#[cfg(feature = "builder")]
pub fn install_snapshot_host(
    vm: &mut Vm,
    enable_web_fetch: bool,
    profile: crate::bundler::StubProfile,
    lockdown: bool,
) -> Result<CliHostHandle, VmError> {
    use crate::bundler::StubProfile;
    let features = HostFeatures {
        source: false,
        crypto: matches!(
            profile,
            StubProfile::Crypto | StubProfile::Net | StubProfile::Sqlite
        ),
        net: matches!(profile, StubProfile::Net | StubProfile::Sqlite),
        sqlite: profile == StubProfile::Sqlite,
    };
    install_cli_host_inner(vm, Vec::new(), enable_web_fetch, features, lockdown, None)
}

/// Like [`install_cli_host_with_profile`], explicitly gating networking.
pub fn install_cli_host_with_net_profile(
    vm: &mut Vm,
    argv: Vec<String>,
    enable_web_fetch: bool,
    enable_crypto: bool,
    enable_net: bool,
    lockdown: bool,
) -> Result<CliHostHandle, VmError> {
    install_cli_host_inner(
        vm,
        argv,
        enable_web_fetch,
        HostFeatures {
            crypto: enable_crypto,
            net: enable_net,
            source: false,
            sqlite: cfg!(feature = "sqlite"),
        },
        lockdown,
        None,
    )
}

/// Install `ibex-standalone` CLI host in embedded mode inside a parent host that owns the
/// OS terminal, signals, and outer event loop (`LLP 0019.001`).
pub fn install_cli_host_embedded(
    vm: &mut Vm,
    argv: Vec<String>,
    enable_web_fetch: bool,
    enable_crypto: bool,
    lockdown: bool,
    embedded: EmbeddedHostConfig,
) -> Result<CliHostHandle, VmError> {
    install_cli_host_inner(
        vm,
        argv,
        enable_web_fetch,
        HostFeatures {
            crypto: enable_crypto,
            net: cfg!(feature = "net") && enable_web_fetch,
            source: false,
            sqlite: cfg!(feature = "sqlite"),
        },
        lockdown,
        Some(embedded),
    )
}

fn install_tui_global(vm: &mut Vm, mod_id: u16) -> Result<(), VmError> {
    let tui_obj = alloc_object_with_proto(vm, vm.roots.intrinsics.object_proto, 2)
        .map_err(|_| VmError::OutOfMemory)?;
    let r_t = vm.push_root(Value::from_object(tui_obj));
    let inv_fn = alloc_external_native_fn(vm, "invalidate", mod_id, proc_ops::OP_TUI_INVALIDATE)
        .map_err(|_| {
            vm.pop_roots(r_t);
            VmError::OutOfMemory
        })?;
    let a_inv = vm.roots.atoms.intern("invalidate");
    let t_ptr = vm.root_at(r_t).as_ptr().unwrap();
    put_own_prop_unchecked(vm, t_ptr, a_inv, Value::from_object(inv_fn)).map_err(|_| {
        vm.pop_roots(r_t);
        VmError::OutOfMemory
    })?;
    let a_tui = vm.roots.atoms.intern("tui");
    let g = vm.roots.intrinsics.global_obj;
    let tui_val = vm.root_at(r_t);
    put_own_prop_unchecked(vm, g, a_tui, tui_val).map_err(|_| {
        vm.pop_roots(r_t);
        VmError::OutOfMemory
    })?;
    vm.pop_roots(r_t);
    Ok(())
}

fn bind_cli_global(vm: &mut Vm, name: &str, value: Value) -> Result<(), VmError> {
    let atom = vm.roots.atoms.intern(name);
    let global = vm.roots.intrinsics.global_obj;
    ibex_vm::object::put_own_prop_with_attrs(vm, global, atom, value, ibex_vm::shape::PROP_NON_ENUM)
        .map_err(|_| VmError::OutOfMemory)
}

fn install_cli_host_inner(
    vm: &mut Vm,
    argv: Vec<String>,
    enable_web_fetch: bool,
    features: HostFeatures,
    lockdown: bool,
    embedded: Option<EmbeddedHostConfig>,
) -> Result<CliHostHandle, VmError> {
    let HostFeatures {
        source,
        crypto: enable_crypto,
        net: enable_net,
        sqlite: enable_sqlite,
    } = features;
    #[cfg(not(feature = "sqlite"))]
    let _ = enable_sqlite;
    let standalone = embedded.is_none();
    #[cfg(feature = "workers")]
    let embedded = if workers::is_worker() { Some(EmbeddedHostConfig::default()) } else { embedded };
    let install_signals = embedded.as_ref().is_none_or(|c| c.install_signal_bridge);
    let output_sink = embedded.as_ref().and_then(|c| c.output_sink.clone());
    let has_invalidate = embedded.as_ref().is_some_and(|c| c.on_invalidate.is_some());
    EMBEDDED_CONFIG.with(|cell| *cell.borrow_mut() = embedded);

    ignore_sigpipe_once();
    fs_ops::reset_fd_table();
    #[cfg(feature = "crypto")]
    crypto_ops::reset();
    #[cfg(feature = "zlib")]
    zlib_ops::reset();
    #[cfg(feature = "sqlite")]
    sqlite_ops::reset_sqlite_conns();
    #[cfg(feature = "net")]
    http_server_ops::reset_http_server_state();
    CLI_ARGV.with(|cell| *cell.borrow_mut() = argv);
    START_INSTANT.with(|cell| *cell.borrow_mut() = Some(Instant::now()));
    EXPLICIT_EXIT.with(|cell| *cell.borrow_mut() = None);
    let tx = EVENT_LOOP.with(|el| {
        let mut el = el.borrow_mut();
        el.reset();
        el.sender()
    });
    let intr = vm.interrupt_handle().cloned().unwrap_or_else(|| {
        let h = ibex_vm::InterruptHandle::new();
        vm.set_interrupt_handle(Some(h.clone()));
        h
    });
    if install_signals {
        attach_signal_bridge(tx, intr);
    }
    if let Some(sink) = output_sink {
        vm.host_env.console = Some(HostConsole::new(move |level, msg| {
            let is_err = matches!(level, ConsoleLevel::Warn | ConsoleLevel::Error);
            let mut line = Vec::with_capacity(msg.len() + 1);
            line.extend_from_slice(msg.as_bytes());
            line.push(b'\n');
            sink(is_err, &line);
        }));
    }

    ibex_web_core::install(vm)?;
    #[cfg(feature = "web-fetch")]
    if enable_web_fetch {
        ibex_web_core::install_web_fetch(vm)?;
    }
    #[cfg(not(feature = "web-fetch"))]
    let _ = enable_web_fetch;

    #[cfg(feature = "net")]
    if enable_web_fetch && enable_net {
        ws_ops::install_net_websocket(vm)?;
    }
    #[cfg(not(feature = "net"))]
    let _ = enable_net;

    #[cfg(feature = "crypto")]
    if enable_crypto {
        ibex_web_core::install_subtle_crypto(vm)?;
    }
    #[cfg(not(feature = "crypto"))]
    let _ = enable_crypto;

    let mod_id = register_named_external_native(vm, "ibex-standalone/cli", dispatch_cli_host);
    // Wrap only the default stdio sink before console is frozen.
    if vm.host_env.console.is_none() && vm.print_sink.is_none() {
        proc_ops::install_console(vm, standalone, mod_id)?;
    }
    // @ref LLP 0019.003#3-built-in-identity-and-discovery — install the standalone
    // stack accessors before freezing Error. The embedded host keeps VM diagnostics.
    if standalone {
        strings::install(vm, mod_id)?;
        #[cfg(feature = "intl")]
        {
            let collate = alloc_external_native_fn(vm, "collate", mod_id, strings::COLLATE)
                .map_err(|_| VmError::OutOfMemory)?;
            run_shim_init(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_intl.ibc")),
                &[Value::from_object(collate), Value::from_bool(lockdown)])?;
        }
    }
    #[cfg(feature = "web-fetch")]
    if standalone && enable_web_fetch {
        let web = ibex_web_core::stream_access(vm);
        run_shim_init(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_blob_url.ibc")), &[web])?;
    }
    let bridge = alloc_object_with_proto(vm, HeapPtr32::NULL, 64).map_err(|_| VmError::OutOfMemory)?;
    let r_b = vm.push_root(Value::from_object(bridge));
    if standalone {
        let args = [Value::from_bool(lockdown), vm.root_at(r_b)];
        run_shim_init(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_performance.ibc")), &args)
            .inspect_err(|_| vm.pop_roots(r_b))?;
    }
    // @ref LLP 0019.003#32-binary-data — protect pooled ArrayBuffers before lockdown.
    let limits = [Value::from_bool(standalone), Value::from_f64(vm.heap.max_heap_bytes as f64)];
    let buffers = run_shim_init(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_buffer.ibc")), &limits)
        .inspect_err(|_| vm.pop_roots(r_b))?;
    let r_buffers = vm.push_root(buffers);
    if standalone {
        // @ref LLP 0019.003#46-test-runner — install the private clock
        // selector before lockdown freezes AbortSignal.
        let mocks = include_bytes!(concat!(env!("OUT_DIR"), "/cli_test_mock.ibc"));
        let args = [vm.root_at(r_b), ibex_web_core::event_listener_access(vm)];
        run_shim_init(vm, mocks, &args).inspect_err(|_| vm.pop_roots(r_b))?;
    }
    let bindings = if standalone {
        proc_ops::install_intrinsics(vm, mod_id, source && lockdown).inspect_err(|_| vm.pop_roots(r_b))?
    } else {
        Vec::new()
    };
    if lockdown {
        ibex_web_core::lockdown_web_core(vm);
        // Publish only after the originals have been hardened.
        for (name, root) in bindings {
            let atom = vm.roots.atoms.intern(name);
            let global = vm.roots.intrinsics.global_obj;
            let attrs = ibex_vm::shape::PROP_FROZEN_HIDDEN;
            ibex_vm::object::put_own_prop_with_attrs(vm, global, atom, vm.root_at(root), attrs)
                .map_err(|_| VmError::OutOfMemory).inspect_err(|_| vm.pop_roots(r_b))?;
        }
        // @ref LLP 0019.003#3-built-in-identity-and-discovery — adapters
        // and fake clocks can replace selected standalone bindings. Keep
        // original objects, prototypes and embedded bindings frozen.
        if standalone {
            let clocks = ["Date", "Intl", "queueMicrotask", "performance"];
            let fetch = ["Request", "Response", "Headers", "FormData", "Blob", "File"];
            let sockets = ["WebSocket", "CloseEvent", "MessageEvent", "ErrorEvent"];
            let web = fetch.into_iter().chain(sockets);
            let enabled = cfg!(feature = "web-fetch") && enable_web_fetch;
            for name in clocks.into_iter().chain(web.filter(|_| enabled)) {
                let value = vm.get_global(name);
                if value.is_object() {
                    bind_cli_global(vm, name, value).inspect_err(|_| vm.pop_roots(r_b))?;
                }
            }
        }
    }

    #[cfg(feature = "net")]
    if enable_web_fetch && enable_net {
        net_ops::install_net_fetch(vm, mod_id).inspect_err(|_| vm.pop_roots(r_b))?;
    }

    #[allow(unused_mut)]
    let mut ops: Vec<(&str, u16)> = vec![
        ("getArgv", proc_ops::OP_GET_ARGV),
        ("getEnvPairs", proc_ops::OP_GET_ENV_PAIRS),
        ("setTimeZone", proc_ops::OP_TIME_ZONE),
        ("cwd", proc_ops::OP_CWD),
        ("chdir", proc_ops::OP_CHDIR),
        ("exit", proc_ops::OP_EXIT),
        ("stdoutWrite", proc_ops::OP_STDOUT_WRITE),
        ("stderrWrite", proc_ops::OP_STDERR_WRITE),
        ("isTty", proc_ops::OP_IS_TTY),
        ("ttySize", proc_ops::OP_TTY_SIZE),
        ("readStdinAll", proc_ops::OP_READ_STDIN_ALL),
        ("osInfo", proc_ops::OP_OS_INFO),
        ("constants", constants::OP_CONSTANTS),
        ("inspect", proc_ops::OP_INSPECT),
        ("collectionKind", proc_ops::OP_COLLECTION),
        ("valueKind", proc_ops::OP_VALUE_KIND),
        ("isExternal", proc_ops::OP_IS_EXTERNAL),
        ("isNativeError", proc_ops::OP_NATIVE_ERROR),
        ("isProxy", proc_ops::OP_IS_PROXY),
        ("callSites", proc_ops::OP_CALL_SITES),
        ("hrTimeNs", proc_ops::OP_HR_TIME_NS),
        ("pid", proc_ops::OP_PID),
        ("timerSchedule", proc_ops::OP_TIMER_SCHEDULE),
        ("timerCancel", proc_ops::OP_TIMER_CANCEL),
        ("timerSetRef", proc_ops::OP_TIMER_SET_REF),
        ("stdinStart", proc_ops::OP_STDIN_START),
        ("stdinSetRef", proc_ops::OP_STDIN_SET_REF),
        ("stdinSetRawMode", proc_ops::OP_STDIN_SET_RAW_MODE),
        ("signalWatch", proc_ops::OP_SIGNAL_WATCH),
        ("spawnSync", child_ops::SPAWN_SYNC),
        ("spawnAsync", child_ops::SPAWN),
        ("childPipeWrite", child_ops::WRITE),
        ("childControl", child_ops::CONTROL),
        ("childKill", child_ops::KILL),
        ("fsAsync", fs_ops::OP_FS_ASYNC),
    ];
    ops.extend_from_slice(fs_ops::OPS);
    if standalone {
        ops.push(("inspectHook", proc_ops::OP_INSPECT_HOOK));
        #[cfg(unix)]
        ops.push(("ipc", ipc::IPC));
        ops.push(("asyncContext", proc_ops::OP_ASYNC_CONTEXT));
        ops.push(("heapStats", proc_ops::OP_HEAP_STATS));
        ops.push(("fsWatch", fs_watch::WATCH));
        ops.push(("rss", proc_ops::OP_RSS));
        ops.push(("viewNames", proc_ops::OP_VIEW_NAMES));
        ops.push(("messagePort", ports::OP));
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        ops.push(("osQuery", os_ops::QUERY));
    }
    #[cfg(unix)]
    ops.extend_from_slice(&[
        ("getuid", proc_ops::OP_GETUID),
        ("geteuid", proc_ops::OP_GETEUID),
        ("getgid", proc_ops::OP_GETGID),
        ("getegid", proc_ops::OP_GETEGID),
        ("getgroups", proc_ops::OP_GETGROUPS),
    ]);
    #[cfg(unix)]
    if EMBEDDED_CONFIG.with(|config| config.borrow().is_none()) {
        ops.push(("umask", proc_ops::OP_UMASK));
        ops.push(("processKill", proc_ops::OP_KILL));
    }

    #[cfg(feature = "zlib")]
    ops.extend([
        ("zlibOpen", zlib_ops::OPEN),
        ("zlibWrite", zlib_ops::WRITE),
        ("zlibClose", zlib_ops::CLOSE),
        ("zlibParams", zlib_ops::PARAMS),
        ("zlibCrc32", zlib_ops::CRC32),
    ]);

    #[cfg(feature = "crypto")]
    if enable_crypto {
        ops.extend_from_slice(crypto_ops::OPS);
    }

    #[cfg(feature = "sqlite")]
    if enable_sqlite {
        ops.extend_from_slice(sqlite_ops::OPS);
    }

    #[cfg(feature = "net")]
    if enable_web_fetch && enable_net {
        // @ref LLP 0019.003#45-worker-threads — workers inherit the standalone network profile.
        if standalone {
            #[cfg(unix)]
            {
                dns_ops::install(vm, r_b, &mut ops)?;
                ops.push(("tcpAdopt", tcp_ops::ADOPT));
            }
            ops.push(("dgram", dgram_ops::OP));
            ops.extend_from_slice(tcp_ops::OPS);
            ops.extend_from_slice(&[
                ("httpParseHead", http_client_ops::PARSE_HEAD),
                ("h2Connect", http2_ops::CONNECT),
                ("h2Request", http2_ops::REQUEST),
                ("h2Write", http2_ops::WRITE),
                ("h2Respond", http2_ops::RESPOND),
                ("h2Read", http2_ops::READ),
                ("h2Close", http2_ops::CLOSE),
                ("h2Ref", http2_ops::SET_REF),
                ("httpSrvCloseConnection", http_server_ops::OP_HTTP_SRV_CLOSE_CONNECTION),
                ("httpSrvSocketOptions", http_server_ops::OP_HTTP_SRV_SOCKET_OPTIONS),
                ("httpSrvBytesRead", http_server_ops::OP_HTTP_SRV_BYTES_READ),
                ("httpSrvReplay", http_server_ops::OP_HTTP_SRV_REPLAY),
                ("httpSrvRead", http_server_ops::OP_HTTP_SRV_READ),
                ("httpSrvConnections", http_server_ops::OP_HTTP_SRV_CONNECTIONS),
                ("httpSrvUpgrade", http_server_ops::OP_HTTP_SRV_UPGRADE),
                ("httpsCheck", http_server_ops::OP_HTTPS_CHECK),
            ]);
        }
        ops.extend_from_slice(&[
            ("ipFamily", net_ops::OP_IP_FAMILY),
            ("fetchUpload", net_ops::OP_FETCH_UPLOAD),
            ("httpSrvListen", http_server_ops::OP_HTTP_SRV_LISTEN),
            ("httpSrvStop", http_server_ops::OP_HTTP_SRV_STOP),
            ("httpSrvSetRef", http_server_ops::OP_HTTP_SRV_SET_REF),
            ("httpSrvRespondFull", http_server_ops::OP_HTTP_SRV_RESPOND_FULL),
            ("httpSrvRespHead", http_server_ops::OP_HTTP_SRV_RESP_HEAD),
            ("httpSrvRespChunk", http_server_ops::OP_HTTP_SRV_RESP_CHUNK),
            ("httpSrvRespEnd", http_server_ops::OP_HTTP_SRV_RESP_END),
            ("httpSrvRespAbort", http_server_ops::OP_HTTP_SRV_RESP_ABORT),
            ("httpSrvMakeRequest", http_server_ops::OP_HTTP_SRV_MAKE_REQUEST),
            ("httpSrvTakeResponse", http_server_ops::OP_HTTP_SRV_TAKE_RESPONSE),
        ]);
    }

    for (name, op_id) in ops {
        let fn_ptr = alloc_external_native_fn(vm, name, mod_id, op_id).map_err(|_| {
            vm.pop_roots(r_b);
            VmError::OutOfMemory
        })?;
        let atom = vm.roots.atoms.intern(name);
        let b_ptr = vm.root_at(r_b).as_ptr().unwrap();
        put_own_prop_unchecked(vm, b_ptr, atom, Value::from_object(fn_ptr)).map_err(|_| {
            vm.pop_roots(r_b);
            VmError::OutOfMemory
        })?;
    }

    let events = run_shim_init(
        vm,
        include_bytes!(concat!(env!("OUT_DIR"), "/cli_events.ibc")),
        &[],
    )
    .inspect_err(|_| vm.pop_roots(r_b))?;
    let r_events = vm.push_root(events);
    let args = [
        vm.root_at(r_b),
        Value::from_bool(standalone),
        vm.root_at(r_buffers),
        vm.root_at(r_events),
    ];
    let handle_val = run_shim_init(vm, CLI_CORE_IBC, &args).inspect_err(|_| vm.pop_roots(r_b))?;
    vm.pop_roots(r_buffers);
    let r_h = vm.push_root(handle_val);
    if standalone {
        let process = vm.get_global("process");
        let env = vm.roots.atoms.intern("env");
        let record = get_prop_by_atom(vm, process, env);
        ibex_vm::proxy::register_clone_record(vm, record).inspect_err(|_| vm.pop_roots(r_b))?;
    }

    // Each installer can move both arguments during GC. Re-read both roots for every call.
    let install = |vm: &mut Vm, bytes: &[u8]| {
        let args = [vm.root_at(r_b), vm.root_at(r_h)];
        run_shim_init(vm, bytes, &args).inspect_err(|_| vm.pop_roots(r_b))
    };
    install(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_language.ibc")))?;
    install(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_timers.ibc")))?;
    install(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_pipe.ibc")))?;
    if standalone {
        vm.enable_rejection_events();
        install(vm, CLI_ASYNC_IBC)?;
        // @ref LLP 0019.003#46-test-runner — only the standalone host can
        // register tests. The runner stays dormant until the first request.
        install(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_test_files.ibc")))?;
        install(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_test.ibc")))?;
        install(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_v8.ibc")))?;
    }
    install(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_diagnostics.ibc")))?;
    let mut files = install(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_fs_path.ibc")))?;
    for shim in [
        include_bytes!(concat!(env!("OUT_DIR"), "/cli_url.ibc")).as_slice(),
        include_bytes!(concat!(env!("OUT_DIR"), "/cli_fs_copy.ibc")).as_slice(),
        include_bytes!(concat!(env!("OUT_DIR"), "/cli_fs_glob.ibc")).as_slice(),
        include_bytes!(concat!(env!("OUT_DIR"), "/cli_fs_streams.ibc")).as_slice(),
    ] {
        let args = [vm.root_at(r_b), vm.root_at(r_h), files];
        files = run_shim_init(vm, shim, &args).inspect_err(|_| vm.pop_roots(r_b))?;
    }
    let args = [vm.root_at(r_b), vm.root_at(r_h), files];
    run_shim_init(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_child.ibc")), &args)
        .inspect_err(|_| vm.pop_roots(r_b))?;
    #[cfg(unix)]
    if standalone {
        install(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_ipc.ibc")))?;
        install(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_cluster.ibc")))?;
    }
    #[cfg(feature = "zlib")]
    install(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_zlib.ibc")))?;
    #[cfg(feature = "crypto")]
    install(vm, CLI_EXTRAS_IBC)?;
    #[cfg(feature = "sqlite")]
    if enable_sqlite {
        install(vm, CLI_SQLITE_IBC)?;
    }
    #[cfg(feature = "net")]
    let http_server_root = if enable_web_fetch && enable_net {
        for shim in [
            include_bytes!(concat!(env!("OUT_DIR"), "/cli_net.ibc")) as &[u8],
            include_bytes!(concat!(env!("OUT_DIR"), "/cli_address.ibc")),
            include_bytes!(concat!(env!("OUT_DIR"), "/cli_http_messages.ibc")),
        ] {
            install(vm, shim)?;
        }
        let server = install(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_http_server.ibc")))?;
        let root = vm.push_root(server);
        if standalone {
            install(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_dgram.ibc")))?;
            #[cfg(unix)]
            install(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_dns.ibc")))?;
            install(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_http_client.ibc")))?;
            install(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_http2.ibc")))?;
        }
        let atom = vm.roots.atoms.intern("__ibex_http_server_handle");
        let global = vm.roots.intrinsics.global_obj;
        put_own_prop_unchecked(vm, global, atom, vm.root_at(root)).map_err(|_| {
            vm.pop_roots(r_b);
            VmError::OutOfMemory
        })?;
        Some(root)
    } else {
        None
    };
    #[cfg(not(feature = "net"))]
    let http_server_root: Option<usize> = None;
    if standalone {
        #[cfg(feature = "web-fetch")]
        let streams = ibex_web_core::stream_access(vm);
        #[cfg(not(feature = "web-fetch"))]
        let streams = Value::UNDEFINED;
        let web = vm.push_root(streams);
        let install_web = |vm: &mut Vm, bytes: &[u8]| {
            let args = [vm.root_at(r_b), vm.root_at(r_h), vm.root_at(web)];
            run_shim_init(vm, bytes, &args).inspect_err(|_| vm.pop_roots(r_b))
        };
        install_web(vm, CLI_STREAMS_IBC)?;
        // @ref LLP 0019.003#45-worker-threads — keep the VM clone in embedded hosts.
        let clone = install_web(vm, CLI_CLONE_IBC)?;
        vm.pop_roots(web);
        bind_cli_global(vm, "structuredClone", clone).inspect_err(|_| vm.pop_roots(r_b))?;
        let access = ibex_web_core::event_listener_access(vm);
        let args = [vm.root_at(r_b), vm.root_at(r_h), access];
        let ports = include_bytes!(concat!(env!("OUT_DIR"), "/cli_ports.ibc"));
        run_shim_init(vm, ports, &args).inspect_err(|_| vm.pop_roots(r_b))?;
    }
    install(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_readline.ibc")))?;
    install(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_inspect.ibc")))?;
    let comparisons = install(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_assert.ibc")))?;
    let r_comparisons = vm.push_root(comparisons);
    // Finalize node:module.builtinModules only after optional modules register.
    let access = if standalone { ibex_web_core::event_listener_access(vm) } else { Value::UNDEFINED };
    let args = [vm.root_at(r_b), vm.root_at(r_h), access, vm.root_at(r_comparisons)];
    run_shim_init(vm, CLI_UTILS_IBC, &args).inspect_err(|_| vm.pop_roots(r_b))?;
    if standalone {
        install(vm, include_bytes!(concat!(env!("OUT_DIR"), "/cli_source_maps.ibc")))?;
    }
    let final_h = vm.root_at(r_h);
    let server = http_server_root.map(|root| vm.root_at(root));
    vm.pop_roots(r_b);
    let root_idx = vm.push_root(final_h);
    let http_server_root_idx = server.map(|value| vm.push_root(value));
    if has_invalidate {
        install_tui_global(vm, mod_id)?;
    }
    vm.sync_state_from_heap();
    Ok(CliHostHandle::new(root_idx, http_server_root_idx))
}

fn dispatch_cli_host(
    vm: &mut Vm,
    this_val: Value,
    args: &[Value],
    op: u16,
) -> Result<Value, Value> {
    match op {
        strings::NORMALIZE => strings::normalize(vm, this_val, args),
        #[cfg(feature = "intl")]
        strings::COLLATE => strings::collate(vm, args),
        constants::OP_CONSTANTS => constants::get(vm, args),
        ports::OP => ports::dispatch(vm, args),
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        os_ops::QUERY => os_ops::dispatch(vm, args),
        fs_watch::WATCH => fs_watch::dispatch(vm, args),
        #[cfg(unix)]
        ipc::IPC => ipc::dispatch(vm, args),
        child_ops::SPAWN_SYNC | child_ops::SPAWN..=child_ops::KILL => child_ops::dispatch(vm, args, op),
        1..=9 | 22..=23 | 29..=35 | 45..=46 | 48
        | proc_ops::OP_INSPECT | proc_ops::OP_INSPECT_HOOK | proc_ops::OP_NATIVE_ERROR
        | proc_ops::OP_IS_PROXY | proc_ops::OP_COLLECTION
        | proc_ops::OP_VALUE_KIND | proc_ops::OP_IS_EXTERNAL | proc_ops::OP_TIME_ZONE
        | proc_ops::OP_CALL_SITES | proc_ops::OP_ASYNC_CONTEXT
        | proc_ops::OP_HEAP_STATS | proc_ops::OP_VIEW_NAMES | proc_ops::OP_RSS => {
            proc_ops::dispatch_proc(vm, args, op)
        }
        #[cfg(unix)]
        proc_ops::OP_GETUID..=proc_ops::OP_GETGROUPS | proc_ops::OP_UMASK | proc_ops::OP_KILL => {
            proc_ops::dispatch_proc(vm, args, op)
        }
        10..=21 | 25..=28 | 40..=44 | 47 | 108..=116
        | fs_ops::CHOWN..=fs_ops::FCHOWN
        | fs_ops::UTIMES..=fs_ops::STATFS => fs_ops::dispatch_fs(vm, args, op),
        #[cfg(feature = "zlib")]
        50..=59 => zlib_ops::dispatch_zlib(vm, args, op),
        #[cfg(feature = "crypto")]
        60..=69 | crypto_ops::CERTIFICATE | crypto_ops::RANDOM_INT..=crypto_ops::AGREE | crypto_ops::SCRYPT
        | crypto_ops::CIPHER_OPEN..=crypto_ops::VERIFY => crypto_ops::dispatch_crypto(vm, args, op),
        #[cfg(feature = "sqlite")]
        70..=79 => sqlite_ops::dispatch_sqlite(vm, args, op),
        #[cfg(feature = "net")]
        80..=81 | net_ops::OP_FETCH_UPLOAD => net_ops::dispatch_net(vm, args, op),
        #[cfg(all(feature = "net", unix))]
        dns_ops::LOOKUP | dns_ops::QUERY_ID => dns_ops::dispatch(vm, args, op),
        #[cfg(feature = "net")]
        tcp_ops::LISTEN..=tcp_ops::OPTIONS | tcp_ops::TLS_PAIR | tcp_ops::TLS_CONTEXT | tcp_ops::TLS_PEER => tcp_ops::dispatch(vm, args, op),
        #[cfg(feature = "net")]
        dgram_ops::OP => dgram_ops::dispatch(vm, args),
        #[cfg(all(feature = "net", unix))]
        tcp_ops::ADOPT => tcp_ops::dispatch(vm, args, op),
        #[cfg(feature = "net")]
        http_client_ops::PARSE_HEAD => http_client_ops::parse_head(vm, args),
        #[cfg(feature = "net")]
        http2_ops::CONNECT..=http2_ops::SET_REF | http2_ops::RESPOND => http2_ops::dispatch(vm, args, op),
        #[cfg(feature = "net")]
        90..=99 | http_server_ops::OP_HTTP_SRV_CLOSE_CONNECTION | http_server_ops::OP_HTTPS_CHECK
        | http_server_ops::OP_HTTP_SRV_READ | http_server_ops::OP_HTTP_SRV_CONNECTIONS
        | http_server_ops::OP_HTTP_SRV_SOCKET_OPTIONS | http_server_ops::OP_HTTP_SRV_REPLAY
        | http_server_ops::OP_HTTP_SRV_BYTES_READ
        | http_server_ops::OP_HTTP_SRV_UPGRADE => http_server_ops::dispatch_http_server(vm, args, op),
        _ => Ok(Value::UNDEFINED),
    }
}

// --- Shared GC-safe value & faithful Node errno helpers ---
pub(crate) fn throw_io(vm: &mut Vm, msg: &str) -> Value {
    let proto = vm.roots.intrinsics.error_proto;
    make_error_with_proto(vm, proto, "Error", msg)
}

/// Construct a Node-compatible `Error` with `.code`, `.errno`, `.syscall`, and `.path`.
pub(crate) fn throw_errno(
    vm: &mut Vm,
    err: &io::Error,
    syscall: &str,
    path: Option<&str>,
) -> Value {
    let (code, errno) = match err.kind() {
        io::ErrorKind::NotFound => ("ENOENT", -2),
        io::ErrorKind::PermissionDenied => ("EACCES", -13),
        io::ErrorKind::AlreadyExists => ("EEXIST", -17),
        io::ErrorKind::InvalidInput => ("EINVAL", -22),
        io::ErrorKind::FileTooLarge if err.raw_os_error().is_none() && syscall == "read" => {
            ("ERR_FS_FILE_TOO_LARGE", -libc::EFBIG)
        }
        io::ErrorKind::FileTooLarge => ("EFBIG", -libc::EFBIG),
        io::ErrorKind::BrokenPipe => ("EPIPE", -32),
        io::ErrorKind::IsADirectory => ("EISDIR", -21),
        io::ErrorKind::NotADirectory => ("ENOTDIR", -20),
        io::ErrorKind::DirectoryNotEmpty => ("ENOTEMPTY", -39),
        _ => match err.raw_os_error() {
            // @ref LLP 0019.003#41-file-io — use the same platform errno
            // names as node:os, including clone and path-length failures.
            #[cfg(unix)]
            Some(n) => constants::ERRNO
                .iter()
                .find(|(_, value)| *value == n)
                .map_or(("EIO", -n), |(name, _)| (*name, -n)),
            #[cfg(not(unix))]
            Some(n) => ("EIO", -n),
            None => ("EIO", -5),
        },
    };
    let errno = err.raw_os_error().map_or(errno, |n| -n);
    let desc = match code {
        "ENOENT" => "no such file or directory",
        "EEXIST" => "file already exists",
        "EISDIR" => "illegal operation on a directory",
        "ENOTDIR" => "not a directory",
        "ENOTEMPTY" => "directory not empty",
        "EBADF" => "bad file descriptor",
        "EACCES" => "permission denied",
        "EINVAL" => "invalid argument",
        "EPIPE" => "broken pipe",
        "ESPIPE" => "invalid seek",
        _ => &err.to_string(),
    };
    let msg = match path {
        Some(p) => format!("{code}: {desc}, {syscall} '{p}'"),
        None => format!("{code}: {desc}, {syscall}"),
    };
    let proto = vm.roots.intrinsics.error_proto;
    let err_val = make_error_with_proto(vm, proto, "Error", &msg);
    if err_val.is_object() {
        let r_e = vm.push_root(err_val);
        if let Ok(v) = alloc_str_val(vm, code) {
            let _ = set_prop(vm, r_e, "code", v);
        }
        let _ = set_prop(vm, r_e, "errno", Value::from_f64(errno as f64));
        if let Ok(v) = alloc_str_val(vm, syscall) {
            let _ = set_prop(vm, r_e, "syscall", v);
        }
        if let Some(p) = path
            && let Ok(v) = alloc_str_val(vm, p)
        {
            let _ = set_prop(vm, r_e, "path", v);
        }
        let out = vm.root_at(r_e);
        vm.pop_roots(r_e);
        return out;
    }
    err_val
}

pub(crate) fn alloc_str_val(vm: &mut Vm, s: &str) -> Result<Value, Value> {
    let ptr = vm
        .alloc_str(s)
        .map_err(|_| throw_io(vm, "Out of memory allocating string"))?;
    Ok(Value::from_string(ptr))
}

pub(crate) fn alloc_u8_array(vm: &mut Vm, bytes: Vec<u8>) -> Result<Value, Value> {
    let len = bytes.len();
    let ab = alloc_array_buffer_from_box(vm, bytes.into_boxed_slice())
        .map_err(|_| throw_io(vm, "Out of memory allocating ArrayBuffer"))?;
    let r_ab = vm.push_root(Value::from_object(ab));
    let ta = alloc_typed_array_view(
        vm,
        TypedArrayKind::Uint8,
        vm.root_at(r_ab).as_ptr().unwrap(),
        0,
        len,
    )
    .map_err(|_| {
        vm.pop_roots(r_ab);
        throw_io(vm, "Out of memory allocating Uint8Array")
    })?;
    vm.pop_roots(r_ab);
    Ok(Value::from_object(ta))
}

pub(crate) fn extract_bytes(vm: &mut Vm, val: Value) -> Result<Vec<u8>, Value> {
    if val.is_string() {
        return to_string_val(vm, val).map(String::into_bytes);
    }
    if val.is_object()
        && let Some(ptr) = val.as_ptr()
    {
        let kind = unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const CellHeader)).kind() };
        match kind {
            Some(CellKind::TypedArray) => {
                let ta = unsafe { &*(vm.heap.ptr_to_raw(ptr) as *const TypedArrayCell) };
                if is_typed_array_detached(vm, ta) {
                    return Err(throw_io(vm, "Detached TypedArray"));
                }
                let bytes = unsafe {
                    vm.heap.ept.resolve_subslice(
                        ta.ept_handle,
                        ibex_heap::EPT_KIND_BUFFER,
                        ta.byte_offset as usize,
                        ta.byte_len as usize,
                    )
                }
                .map(|s| s.to_vec());
                return bytes.ok_or_else(|| throw_io(vm, "Detached TypedArray"));
            }
            Some(CellKind::ArrayBuffer) => {
                let ab = unsafe { &*(vm.heap.ptr_to_raw(ptr) as *const ArrayBufferCell) };
                let bytes = unsafe {
                    vm.heap.ept.resolve_subslice(
                        ab.ept_handle,
                        ibex_heap::EPT_KIND_BUFFER,
                        0,
                        ab.header.extra as usize,
                    )
                }
                .map(|s| s.to_vec());
                return bytes.ok_or_else(|| throw_io(vm, "Detached ArrayBuffer"));
            }
            _ => {}
        }
    }
    to_string_val(vm, val).map(String::into_bytes)
}

pub(crate) fn alloc_str_array(vm: &mut Vm, items: &[String]) -> Result<Value, Value> {
    let arr = alloc_array(vm, items.len(), ElementsKind::PackedValues)
        .map_err(|_| throw_io(vm, "Out of memory allocating Array"))?;
    let r_arr = vm.push_root(Value::from_object(arr));
    for item in items {
        let s = alloc_str_val(vm, item).inspect_err(|_| vm.pop_roots(r_arr))?;
        let arr_ptr = vm.root_at(r_arr).as_ptr().unwrap();
        array_push(vm, arr_ptr, s).map_err(|_| {
            vm.pop_roots(r_arr);
            throw_io(vm, "Out of memory pushing Array element")
        })?;
    }
    let out = vm.root_at(r_arr);
    vm.pop_roots(r_arr);
    Ok(out)
}

pub(crate) fn set_prop(vm: &mut Vm, obj_root: usize, key: &str, val: Value) -> Result<(), Value> {
    let atom = vm.roots.atoms.intern(key);
    let obj_ptr = vm.root_at(obj_root).as_ptr().unwrap();
    put_own_prop_unchecked(vm, obj_ptr, atom, val)
        .map_err(|_| throw_io(vm, "Out of memory setting property"))
}

fn has_active_work(_vm: &mut Vm) -> bool {
    #[cfg(all(feature = "node-api", any(target_os = "macos", target_os = "linux")))]
    if node_api::has_work(_vm) {
        return true;
    }
    #[cfg(feature = "workers")]
    if workers::active() { return true; }
    EVENT_LOOP.with(|el| el.borrow().has_active_work())
}
