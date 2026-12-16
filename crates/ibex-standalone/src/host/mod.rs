//! Modular Tier 1 + opt-in CLI host for `ibex-stub` (`LLP 0019`).
//!
//! Organizes host operations into pay-for-what-you-use feature modules:
//! - Always in `cli`: `event_loop`, `proc_ops`, `fs_ops`
//! - `#[cfg(feature = "zlib")]`: `zlib_ops` (`node:zlib` over already-linked `flate2`)
//! - `#[cfg(feature = "crypto")]`: `crypto_ops` (`node:crypto` + `ibex-web-core/subtle-crypto`)
//! - `#[cfg(feature = "net")]`: `net_ops` (`fetch()` via `B1-tokio/hyper` + `rustls` + OS CA store)

#[cfg(feature = "crypto")]
pub mod crypto_ops;
pub mod event_loop;
pub mod fs_ops;
#[cfg(feature = "net")]
pub mod http_server_ops;
#[cfg(feature = "net")]
pub mod net_ops;
pub mod proc_ops;
#[cfg(windows)]
mod windows_console;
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
    /// Allow `process.stdin.setRawMode` to change terminal input mode (`false` when parent owns TTY).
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

static CLI_CORE_IBC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cli_core.ibc"));
static CLI_FS_PATH_IBC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cli_fs_path.ibc"));
static CLI_UTILS_IBC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cli_utils.ibc"));
#[cfg(any(feature = "zlib", feature = "crypto"))]
static CLI_EXTRAS_IBC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cli_extras.ibc"));
#[cfg(feature = "sqlite")]
static CLI_SQLITE_IBC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cli_sqlite.ibc"));
#[cfg(feature = "net")]
static CLI_HTTP_SERVER_IBC: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/cli_http_server.ibc"));

thread_local! {
    pub(crate) static CLI_ARGV: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    pub(crate) static START_INSTANT: RefCell<Option<Instant>> = const { RefCell::new(None) };
    pub(crate) static EXPLICIT_EXIT: RefCell<Option<i32>> = const { RefCell::new(None) };
    pub(crate) static EVENT_LOOP: RefCell<EventLoop> = RefCell::new(EventLoop::new());
    pub(crate) static EMBEDDED_VFS: RefCell<EmbeddedVfs> = RefCell::new(EmbeddedVfs::new());
    pub(crate) static EMBEDDED_CONFIG: RefCell<Option<EmbeddedHostConfig>> = const { RefCell::new(None) };
}

/// Mount an [`EmbeddedVfs`] for transparent `node:fs` reads inside this process.
pub fn set_embedded_vfs(vfs: EmbeddedVfs) {
    EMBEDDED_VFS.with(|cell| *cell.borrow_mut() = vfs);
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

fn reset_event_loop(vm: &mut Vm, install_signals: bool) {
    EVENT_LOOP.with(|el| el.borrow_mut().reset());
    let intr = vm.interrupt_handle().cloned().unwrap_or_else(|| {
        let h = ibex_vm::InterruptHandle::new();
        vm.set_interrupt_handle(Some(h.clone()));
        h
    });
    if install_signals && !cfg!(windows) {
        attach_signal_bridge(EVENT_LOOP.with(|el| el.borrow().sender()), intr);
    }
}

/// Handle returned by [`install_cli_host`] or [`attach_restored_cli_host`].
pub struct CliHostHandle {
    #[cfg(windows)]
    _signals: Option<windows_console::SignalBridge>,
    root_idx: usize,
    #[cfg_attr(not(feature = "net"), allow(dead_code))]
    http_server_root_idx: Option<usize>,
    idle_since: Cell<Option<Instant>>,
    last_idle_ext_epoch: Cell<u64>,
}

impl Drop for CliHostHandle {
    fn drop(&mut self) {
        let _ = EVENT_LOOP.try_with(|el| {
            if let Ok(mut el) = el.try_borrow_mut() {
                el.shutdown_http_servers();
            }
        });
    }
}

impl CliHostHandle {
    fn new(root_idx: usize, http_server_root_idx: Option<usize>, _install_signals: bool) -> Self {
        Self {
            #[cfg(windows)]
            _signals: if _install_signals {
                EVENT_LOOP.with(|el| {
                    let el = el.borrow();
                    el.console.attach_signals(el.sender())
                })
            } else {
                None
            },
            root_idx,
            http_server_root_idx,
            idle_since: Cell::new(None),
            last_idle_ext_epoch: Cell::new(0),
        }
    }

    /// Drive the unified single-threaded EventLoop until all `ref`'d timers, streaming `stdin`,
    /// async child processes, and in-flight `fetch()` requests complete.
    pub fn run_until_idle(&self, vm: &mut Vm) -> Result<(), VmError> {
        const IDLE_RECLAIM_DELAY: Duration = Duration::from_millis(250);
        const IDLE_RECLAIM_THRESHOLD_BYTES: usize = 256 * 1024;

        loop {
            // 1. Drain microtasks first
            vm.drain_microtasks()?;

            // 2. Fire all due timers
            let due = EVENT_LOOP.with(|el| el.borrow_mut().pop_due_timers());
            let mut progressed = !due.is_empty();
            for id in due {
                self.call_hook(vm, "onTimer", &[Value::from_f64(id as f64)])?;
                vm.drain_microtasks()?;
            }

            // 3. Drain all queued HostEvents without blocking.
            // Pull one event at a time so each chunk/message runs its microtask handler
            // (and releases short-lived external buffers) before allocating the next chunk.
            while let Some(ev) = EVENT_LOOP.with(|el| el.borrow().try_recv_event()) {
                progressed = true;
                self.dispatch_event(vm, ev)?;
                vm.drain_microtasks()?;
            }

            if progressed {
                self.idle_since.set(None);
            }

            // 4. Exit when no active handles remain
            let active = EVENT_LOOP.with(|el| el.borrow().has_active_work());
            if !active {
                let code = self.exit_code(vm);
                let _ = self.call_hook(vm, "onBeforeExit", &[Value::from_f64(code as f64)]);
                vm.drain_microtasks()?;
                let still_active = EVENT_LOOP.with(|el| el.borrow().has_active_work());
                if !still_active {
                    let final_code = self.exit_code(vm);
                    let _ = self.call_hook(vm, "onExit", &[Value::from_f64(final_code as f64)]);
                    return Ok(());
                }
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
                    vm.drain_microtasks()?;
                }
            }
        }
    }

    fn dispatch_event(&self, vm: &mut Vm, ev: HostEvent) -> Result<(), VmError> {
        match ev {
            HostEvent::StdinChunk(bytes) => {
                let v = alloc_u8_array(vm, bytes).map_err(|_| VmError::OutOfMemory)?;
                let result = self.call_hook(vm, "onStdinChunk", &[v]);
                #[cfg(windows)]
                EVENT_LOOP.with(|el| el.borrow().console.resume_reader());
                result
            }
            HostEvent::StdinEof => {
                EVENT_LOOP.with(|el| el.borrow_mut().mark_stdin_eof());
                self.call_hook(vm, "onStdinEof", &[])
            }
            HostEvent::ChildStdout(id, bytes) => {
                let v = alloc_u8_array(vm, bytes).map_err(|_| VmError::OutOfMemory)?;
                self.call_hook(
                    vm,
                    "onChildEvent",
                    &[Value::from_f64(id as f64), Value::from_f64(1.0), v],
                )
            }
            HostEvent::ChildStderr(id, bytes) => {
                let v = alloc_u8_array(vm, bytes).map_err(|_| VmError::OutOfMemory)?;
                self.call_hook(
                    vm,
                    "onChildEvent",
                    &[Value::from_f64(id as f64), Value::from_f64(2.0), v],
                )
            }
            HostEvent::ChildExit(id, code) => {
                EVENT_LOOP.with(|el| el.borrow_mut().children.remove(&id));
                self.call_hook(
                    vm,
                    "onChildEvent",
                    &[
                        Value::from_f64(id as f64),
                        Value::from_f64(3.0),
                        Value::from_f64(code as f64),
                    ],
                )
            }
            HostEvent::ChildError(id, msg) => {
                EVENT_LOOP.with(|el| el.borrow_mut().children.remove(&id));
                let v = alloc_str_val(vm, &msg).map_err(|_| VmError::OutOfMemory)?;
                self.call_hook(
                    vm,
                    "onChildEvent",
                    &[Value::from_f64(id as f64), Value::from_f64(4.0), v],
                )
            }
            HostEvent::Signal(sig) => {
                let v = alloc_str_val(vm, sig).map_err(|_| VmError::OutOfMemory)?;
                self.call_hook(vm, "onSignal", &[v])
            }
            #[cfg(feature = "net")]
            HostEvent::Net(net_ev) => net_ops::handle_net_event(vm, net_ev),
            #[cfg(feature = "net")]
            HostEvent::Ws(ws_ev) => ws_ops::handle_ws_event(vm, ws_ev),
            #[cfg(feature = "net")]
            HostEvent::HttpServer(srv_ev) => {
                http_server_ops::handle_http_server_event(vm, self.http_server_root_idx, srv_ev)
            }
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
        vm.drain_microtasks()?;

        let mut progressed = false;
        let due = EVENT_LOOP.with(|el| el.borrow_mut().pop_due_timers());
        if !due.is_empty() {
            progressed = true;
            for id in due {
                self.call_hook(vm, "onTimer", &[Value::from_f64(id as f64)])?;
                vm.drain_microtasks()?;
            }
        }

        let queued = EVENT_LOOP.with(|el| el.borrow().try_drain_events());
        if !queued.is_empty() {
            progressed = true;
            for ev in queued {
                self.dispatch_event(vm, ev)?;
                vm.drain_microtasks()?;
            }
        }

        if !progressed
            && let Some(max_wait) = wait
            && let Some(ev) = EVENT_LOOP.with(|el| el.borrow_mut().wait_next_bounded(max_wait))
        {
            progressed = true;
            self.dispatch_event(vm, ev)?;
            vm.drain_microtasks()?;
        }

        Ok(progressed)
    }

    fn call_hook(&self, vm: &mut Vm, name: &str, args: &[Value]) -> Result<(), VmError> {
        let obj = vm.root_at(self.root_idx);
        let atom = vm.roots.atoms.intern(name);
        let fn_val = get_prop_by_atom(vm, obj, atom);
        if !fn_val.is_object() {
            return Ok(());
        }
        vm.call_value(fn_val, Value::UNDEFINED, args)
            .map(|_| ())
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

    /// Reject `--snapshot` capture if any live EventLoop handles exist.
    pub fn check_snapshot_clean() -> Result<(), String> {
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
    let install_signals = embedded.as_ref().is_none_or(|c| c.install_signal_bridge);
    let output_sink = embedded.as_ref().and_then(|c| c.output_sink.clone());
    let has_invalidate = embedded.as_ref().is_some_and(|c| c.on_invalidate.is_some());
    EMBEDDED_CONFIG.with(|cell| *cell.borrow_mut() = embedded);

    ignore_sigpipe_once();
    fs_ops::reset_fd_table();
    #[cfg(feature = "sqlite")]
    sqlite_ops::reset_sqlite_conns();
    #[cfg(feature = "net")]
    http_server_ops::reset_http_server_state();
    CLI_ARGV.with(|cell| *cell.borrow_mut() = argv);
    START_INSTANT.with(|cell| *cell.borrow_mut() = Some(Instant::now()));
    EXPLICIT_EXIT.with(|cell| *cell.borrow_mut() = None);
    reset_event_loop(vm, install_signals);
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
    Ok(CliHostHandle::new(
        root_idx,
        http_server_root_idx,
        install_signals,
    ))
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
    install_cli_host_with_net_profile(
        vm,
        argv,
        enable_web_fetch,
        cfg!(feature = "crypto"),
        cfg!(feature = "net") && enable_web_fetch,
        lockdown,
    )
}

/// Install CLI host matching a specific target stub profile (used by `ibex-build --snapshot` so
/// captured `IBS0` snapshots only reference dispatchers compiled into the chosen target stub).
pub fn install_cli_host_with_profile(
    vm: &mut Vm,
    argv: Vec<String>,
    enable_web_fetch: bool,
    enable_crypto: bool,
    lockdown: bool,
) -> Result<CliHostHandle, VmError> {
    install_cli_host_inner(
        vm,
        argv,
        enable_web_fetch,
        enable_crypto,
        cfg!(feature = "net") && enable_web_fetch,
        lockdown,
        InstallMode::Native,
    )
}

/// Like [`install_cli_host_with_profile`], explicitly gating `+net` (`fetch`, `WebSocket`,
/// `Ibex.serve`) so `--profile cli|crypto` snapshots never leak `+net` globals (`LLP 0019.002` §4.4).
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
        enable_crypto,
        enable_net,
        lockdown,
        InstallMode::Native,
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
        enable_crypto,
        cfg!(feature = "net") && enable_web_fetch,
        lockdown,
        InstallMode::Embedded(embedded),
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

enum InstallMode {
    Native,
    Embedded(EmbeddedHostConfig),
    Snapshot { windows_paths: bool },
}

/// Bind node:path before snapshot evaluation copies named imports into the heap.
pub fn install_snapshot_host(
    vm: &mut Vm,
    enable_web_fetch: bool,
    enable_crypto: bool,
    enable_net: bool,
    lockdown: bool,
    windows_paths: bool,
) -> Result<CliHostHandle, VmError> {
    install_cli_host_inner(
        vm,
        Vec::new(),
        enable_web_fetch,
        enable_crypto,
        enable_net,
        lockdown,
        InstallMode::Snapshot { windows_paths },
    )
}

fn install_cli_host_inner(
    vm: &mut Vm,
    argv: Vec<String>,
    enable_web_fetch: bool,
    enable_crypto: bool,
    enable_net: bool,
    lockdown: bool,
    mode: InstallMode,
) -> Result<CliHostHandle, VmError> {
    // Snapshot evaluation never pumps the event loop. Restore rebinds the listeners.
    let capturing = cfg!(windows) && matches!(mode, InstallMode::Snapshot { .. });
    let (embedded, windows_paths) = match mode {
        InstallMode::Native => (None, cfg!(windows)),
        InstallMode::Embedded(config) => (Some(config), cfg!(windows)),
        InstallMode::Snapshot { windows_paths } => (None, windows_paths),
    };
    let install_signals = !capturing && embedded.as_ref().is_none_or(|c| c.install_signal_bridge);
    let output_sink = embedded.as_ref().and_then(|c| c.output_sink.clone());
    let has_invalidate = embedded.as_ref().is_some_and(|c| c.on_invalidate.is_some());
    EMBEDDED_CONFIG.with(|cell| *cell.borrow_mut() = embedded);

    ignore_sigpipe_once();
    fs_ops::reset_fd_table();
    #[cfg(feature = "sqlite")]
    sqlite_ops::reset_sqlite_conns();
    #[cfg(feature = "net")]
    http_server_ops::reset_http_server_state();
    CLI_ARGV.with(|cell| *cell.borrow_mut() = argv);
    START_INSTANT.with(|cell| *cell.borrow_mut() = Some(Instant::now()));
    EXPLICIT_EXIT.with(|cell| *cell.borrow_mut() = None);
    reset_event_loop(vm, install_signals);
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

    if lockdown {
        ibex_web_core::lockdown_web_core(vm);
    }

    let mod_id = register_named_external_native(vm, "ibex-standalone/cli", dispatch_cli_host);

    #[cfg(feature = "net")]
    if enable_web_fetch && enable_net {
        net_ops::install_net_fetch(vm, mod_id)?;
    }

    let bridge =
        alloc_object_with_proto(vm, HeapPtr32::NULL, 64).map_err(|_| VmError::OutOfMemory)?;
    let r_b = vm.push_root(Value::from_object(bridge));

    #[allow(unused_mut)]
    let mut ops: Vec<(&str, u16)> = vec![
        ("getArgv", proc_ops::OP_GET_ARGV),
        ("getEnvPairs", proc_ops::OP_GET_ENV_PAIRS),
        ("envNamesEqual", proc_ops::OP_ENV_NAMES_EQUAL),
        ("cwd", proc_ops::OP_CWD),
        ("chdir", proc_ops::OP_CHDIR),
        ("exit", proc_ops::OP_EXIT),
        ("stdoutWrite", proc_ops::OP_STDOUT_WRITE),
        ("stderrWrite", proc_ops::OP_STDERR_WRITE),
        ("isTty", proc_ops::OP_IS_TTY),
        ("ttySize", proc_ops::OP_TTY_SIZE),
        ("readStdinAll", proc_ops::OP_READ_STDIN_ALL),
        ("osInfo", proc_ops::OP_OS_INFO),
        ("hrTimeNs", proc_ops::OP_HR_TIME_NS),
        ("pid", proc_ops::OP_PID),
        ("timerSchedule", proc_ops::OP_TIMER_SCHEDULE),
        ("timerCancel", proc_ops::OP_TIMER_CANCEL),
        ("timerSetRef", proc_ops::OP_TIMER_SET_REF),
        ("stdinStart", proc_ops::OP_STDIN_START),
        ("stdinSetRef", proc_ops::OP_STDIN_SET_REF),
        ("stdinSetRawMode", proc_ops::OP_STDIN_SET_RAW_MODE),
        ("signalWatch", proc_ops::OP_SIGNAL_WATCH),
        ("spawnSync", proc_ops::OP_SPAWN_SYNC),
        ("spawnAsync", proc_ops::OP_SPAWN_ASYNC),
        ("childStdinWrite", proc_ops::OP_CHILD_STDIN_WRITE),
        ("childStdinEnd", proc_ops::OP_CHILD_STDIN_END),
        ("childKill", proc_ops::OP_CHILD_KILL),
        ("fsReadFile", fs_ops::OP_FS_READ_FILE),
        ("fsReadFileUtf8", fs_ops::OP_FS_READ_FILE_UTF8),
        ("fsWriteFile", fs_ops::OP_FS_WRITE_FILE),
        ("fsAppendFile", fs_ops::OP_FS_APPEND_FILE),
        ("fsExists", fs_ops::OP_FS_EXISTS),
        ("fsStat", fs_ops::OP_FS_STAT),
        ("fsReaddir", fs_ops::OP_FS_READDIR),
        ("fsMkdir", fs_ops::OP_FS_MKDIR),
        ("fsMkdtemp", fs_ops::OP_FS_MKDTEMP),
        ("fsRm", fs_ops::OP_FS_RM),
        ("fsRealpath", fs_ops::OP_FS_REALPATH),
        ("fsRename", fs_ops::OP_FS_RENAME),
        ("fsCopyFile", fs_ops::OP_FS_COPY_FILE),
        ("fsAccess", fs_ops::OP_FS_ACCESS),
        ("fsChmod", fs_ops::OP_FS_CHMOD),
        ("fsSymlink", fs_ops::OP_FS_SYMLINK),
        ("fsReadlink", fs_ops::OP_FS_READLINK),
        ("fsOpen", fs_ops::OP_FS_OPEN),
        ("fsReadFd", fs_ops::OP_FS_READ_FD),
        ("fsWriteFd", fs_ops::OP_FS_WRITE_FD),
        ("fsCloseFd", fs_ops::OP_FS_CLOSE_FD),
        ("fsFstat", fs_ops::OP_FS_FSTAT),
    ];

    #[cfg(feature = "zlib")]
    ops.push(("zlibOp", zlib_ops::OP_ZLIB_OP));

    #[cfg(feature = "crypto")]
    if enable_crypto {
        ops.extend_from_slice(&[
            ("cryptoRandomBytes", crypto_ops::OP_CRYPTO_RANDOM_BYTES),
            ("cryptoRandomUUID", crypto_ops::OP_CRYPTO_RANDOM_UUID),
            ("cryptoTimingSafeEqual", crypto_ops::OP_CRYPTO_TIMING_SAFE_EQ),
            ("cryptoHash", crypto_ops::OP_CRYPTO_HASH),
            ("cryptoHmac", crypto_ops::OP_CRYPTO_HMAC),
            ("cryptoPbkdf2", crypto_ops::OP_CRYPTO_PBKDF2),
            ("cryptoHkdf", crypto_ops::OP_CRYPTO_HKDF),
        ]);
    }

    #[cfg(feature = "sqlite")]
    ops.extend_from_slice(&[
        ("sqliteOpen", sqlite_ops::OP_SQLITE_OPEN),
        ("sqliteClose", sqlite_ops::OP_SQLITE_CLOSE),
        ("sqliteExec", sqlite_ops::OP_SQLITE_EXEC),
        ("sqliteRun", sqlite_ops::OP_SQLITE_RUN),
        ("sqliteGet", sqlite_ops::OP_SQLITE_GET),
        ("sqliteAll", sqlite_ops::OP_SQLITE_ALL),
    ]);

    #[cfg(feature = "net")]
    if enable_web_fetch && enable_net {
        ops.extend_from_slice(&[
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

    let b_live = vm.root_at(r_b);
    let handle_val = run_shim_init(vm, CLI_CORE_IBC, &[b_live]).inspect_err(|_| vm.pop_roots(r_b))?;
    let r_h = vm.push_root(handle_val);

    let b1 = vm.root_at(r_b);
    let h1 = vm.root_at(r_h);
    run_shim_init(vm, CLI_FS_PATH_IBC, &[b1, h1, Value::from_bool(windows_paths)])
        .inspect_err(|_| vm.pop_roots(r_b))?;

    let b2 = vm.root_at(r_b);
    let h2 = vm.root_at(r_h);
    run_shim_init(vm, CLI_UTILS_IBC, &[b2, h2]).inspect_err(|_| vm.pop_roots(r_b))?;

    #[cfg(any(feature = "zlib", feature = "crypto"))]
    {
        let b3 = vm.root_at(r_b);
        let h3 = vm.root_at(r_h);
        run_shim_init(vm, CLI_EXTRAS_IBC, &[b3, h3]).inspect_err(|_| vm.pop_roots(r_b))?;
    }

    #[cfg(feature = "sqlite")]
    {
        let b4 = vm.root_at(r_b);
        let h4 = vm.root_at(r_h);
        run_shim_init(vm, CLI_SQLITE_IBC, &[b4, h4]).inspect_err(|_| vm.pop_roots(r_b))?;
    }

    #[allow(unused_mut)]
    let mut http_server_val = Value::UNDEFINED;
    #[cfg(feature = "net")]
    if enable_web_fetch && enable_net {
        let b5 = vm.root_at(r_b);
        http_server_val =
            run_shim_init(vm, CLI_HTTP_SERVER_IBC, &[b5]).inspect_err(|_| vm.pop_roots(r_b))?;
        let r_srv = vm.push_root(http_server_val);
        let a_srv = vm.roots.atoms.intern("__ibex_http_server_handle");
        let g = vm.roots.intrinsics.global_obj;
        let sv = vm.root_at(r_srv);
        put_own_prop_unchecked(vm, g, a_srv, sv).map_err(|_| {
            vm.pop_roots(r_b);
            VmError::OutOfMemory
        })?;
        http_server_val = vm.root_at(r_srv);
    }

    let final_h = vm.root_at(r_h);
    vm.pop_roots(r_b);
    let root_idx = vm.push_root(final_h);
    let http_server_root_idx = if http_server_val.is_object() {
        Some(vm.push_root(http_server_val))
    } else {
        None
    };
    if has_invalidate {
        install_tui_global(vm, mod_id)?;
    }
    vm.sync_state_from_heap();
    Ok(CliHostHandle::new(
        root_idx,
        http_server_root_idx,
        install_signals,
    ))
}

fn dispatch_cli_host(
    vm: &mut Vm,
    _this_val: Value,
    args: &[Value],
    op: u16,
) -> Result<Value, Value> {
    match op {
        1..=9 | 22..=24 | 29..=39 | 45..=46 | 48..=49 => proc_ops::dispatch_proc(vm, args, op),
        10..=21 | 25..=28 | 40..=44 | 47 => fs_ops::dispatch_fs(vm, args, op),
        #[cfg(feature = "zlib")]
        50..=59 => zlib_ops::dispatch_zlib(vm, args, op),
        #[cfg(feature = "crypto")]
        60..=69 => crypto_ops::dispatch_crypto(vm, args, op),
        #[cfg(feature = "sqlite")]
        70..=79 => sqlite_ops::dispatch_sqlite(vm, args, op),
        #[cfg(feature = "net")]
        80..=89 => net_ops::dispatch_net(vm, args, op),
        #[cfg(feature = "net")]
        90..=99 => http_server_ops::dispatch_http_server(vm, args, op),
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
        // Win32 ERROR_SHARING_VIOLATION shares its number with POSIX EPIPE.
        #[cfg(windows)]
        _ if err.raw_os_error() == Some(32) => ("EBUSY", -4082),
        #[cfg(windows)]
        _ if err.raw_os_error() == Some(1314) => ("EPERM", -4048),
        io::ErrorKind::NotFound => ("ENOENT", -2),
        // libuv reports a read-only W_OK denial as EPERM. Preserve the
        // ordinary mapping for actual OS errors from the metadata lookup.
        #[cfg(windows)]
        io::ErrorKind::PermissionDenied if syscall == "access" && err.raw_os_error().is_none() => {
            ("EPERM", -4048)
        }
        io::ErrorKind::PermissionDenied => ("EACCES", -13),
        io::ErrorKind::AlreadyExists => ("EEXIST", -17),
        io::ErrorKind::InvalidInput => ("EINVAL", -22),
        io::ErrorKind::BrokenPipe => ("EPIPE", -32),
        io::ErrorKind::IsADirectory => ("EISDIR", -21),
        io::ErrorKind::NotADirectory => ("ENOTDIR", -20),
        io::ErrorKind::DirectoryNotEmpty => ("ENOTEMPTY", -39),
        _ => match err.raw_os_error() {
            Some(2) => ("ENOENT", -2),
            Some(13) => ("EACCES", -13),
            Some(17) => ("EEXIST", -17),
            Some(20) => ("ENOTDIR", -20),
            Some(21) => ("EISDIR", -21),
            Some(22) => ("EINVAL", -22),
            Some(32) => ("EPIPE", -32),
            Some(39 | 66) => ("ENOTEMPTY", -39),
            Some(n) => ("EIO", -n),
            None => ("EIO", -5),
        },
    };
    let msg = match path {
        Some(p) => format!("{code}: {err}, {syscall} '{p}'"),
        None => format!("{code}: {err}, {syscall}"),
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
