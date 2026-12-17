//! @ref LLP 0019.003#61-native-addons — one libuv loop per source VM.
use super::*;
use crate::host::{CliHostHandle, EVENT_LOOP, HostEvent};
use ibex_vm::VmError;
use libuv_sys2 as sys;
use std::{
    cell::OnceCell,
    collections::HashSet,
    io,
    os::{fd::AsRawFd, unix::net::UnixStream},
    sync::{LazyLock, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

// The backend descriptor is for readiness only. No libuv or VM operation
// runs on this helper. Park after posting a wake until the owner has polled
// the loop again, even if a socket stays readable.
struct Watch {
    stop: UnixStream,
    thread: JoinHandle<()>,
}

impl Watch {
    fn start(fd: i32) -> io::Result<Self> {
        if fd < 0 {
            return Err(io::Error::other("no libuv backend descriptor"));
        }
        let tx = EVENT_LOOP.with_borrow(|el| el.sender());
        let (stop, rx) = UnixStream::pair()?;
        let thread = thread::Builder::new()
            .name("ibex-uv".into())
            .spawn(move || {
                let read = |fd| libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                };
                let mut fds = [read(rx.as_raw_fd()), read(fd)];
                loop {
                    // Both descriptors stay open until the owner joins us.
                    if unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) } < 0 {
                        if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                            continue;
                        }
                        let _ = tx.send(HostEvent::Wake);
                        break;
                    }
                    if fds[0].revents != 0 || tx.send(HostEvent::Wake).is_err() {
                        break;
                    }
                    thread::park();
                }
            })?;
        Ok(Self { stop, thread })
    }

    fn stop(self) {
        drop(self.stop);
        self.thread.thread().unpark();
        let _ = self.thread.join();
    }
}

struct Loop {
    raw: *mut sys::uv_loop_t,
    // During a host turn even unreferenced handles may fire. This handle
    // never counts toward liveness outside the nonblocking poll.
    keep: *mut sys::uv_async_t,
    watch: RefCell<Option<Watch>>,
}

impl Loop {
    fn new() -> Option<Self> {
        // libuv retains pointers to both structures until loop close.
        unsafe {
            let raw = libc::calloc(1, sys::uv_loop_size()).cast::<sys::uv_loop_t>();
            if raw.is_null() || sys::uv_loop_init(raw) != 0 {
                libc::free(raw.cast());
                return None;
            }
            let keep = libc::calloc(1, size_of::<sys::uv_async_t>()).cast::<sys::uv_async_t>();
            if keep.is_null() || sys::uv_async_init(raw, keep, None) != 0 {
                sys::uv_loop_close(raw);
                libc::free(raw.cast());
                libc::free(keep.cast());
                return None;
            }
            sys::uv_unref(keep.cast());
            Some(Self {
                raw,
                keep,
                watch: RefCell::new(None),
            })
        }
    }

    fn poll(&self) {
        // Never hold a host borrow across a callback, which can load new
        // addons, run JS and reenter napi_get_uv_event_loop.
        let timeout = unsafe {
            sys::uv_ref(self.keep.cast());
            sys::uv_run(self.raw, sys::uv_run_mode_UV_RUN_NOWAIT);
            let timeout = sys::uv_backend_timeout(self.raw);
            sys::uv_unref(self.keep.cast());
            timeout
        };
        let mut delay = (timeout >= 0).then(|| Duration::from_millis(timeout as u64));
        let mut watcher = self.watch.borrow_mut();
        if watcher.is_none() {
            *watcher = Watch::start(unsafe { sys::uv_backend_fd(self.raw) }).ok();
        }
        if let Some(watch) = watcher.as_ref().filter(|w| !w.thread.is_finished()) {
            watch.thread.thread().unpark();
        } else {
            // Descriptor or thread creation failed. Still make forward progress.
            let fallback = Duration::from_millis(5);
            delay = Some(delay.unwrap_or(fallback).min(fallback));
        }
        EVENT_LOOP.with_borrow_mut(|el| el.uv_deadline = delay.map(|d| Instant::now() + d));
    }
}

#[derive(Default)]
pub(super) struct Runtime {
    inner: OnceCell<Loop>,
    pub(super) frame: Cell<Raw>,
    entered: Cell<bool>,
}

impl Runtime {
    // The host may have slept since uv_run. A native timer started by a
    // JS timer or socket callback is relative to libuv's cached clock.
    pub(super) fn update_time(&self) {
        if let Some(l) = self.inner.get() {
            unsafe { sys::uv_update_time(l.raw) };
        }
    }

    pub(super) fn alive(&self) -> bool {
        self.inner
            .get()
            .is_some_and(|l| unsafe { sys::uv_loop_alive(l.raw) != 0 })
    }

    pub(super) fn close(&self) {
        let Some(l) = self.inner.get() else { return };
        unsafe extern "C" fn close_handle(h: *mut sys::uv_handle_t, _: Raw) {
            unsafe {
                if sys::uv_is_closing(h) == 0 {
                    sys::uv_close(h, None);
                }
            }
        }
        // Addons have had a chance to close their handles and supply close
        // callbacks. Finish any remaining unreferenced handles and requests.
        unsafe {
            loop {
                sys::uv_walk(l.raw, Some(close_handle), ptr::null_mut());
                sys::uv_run(l.raw, sys::uv_run_mode_UV_RUN_DEFAULT);
                if sys::uv_loop_close(l.raw) == 0 {
                    break;
                }
            }
            libc::free(l.keep.cast());
            libc::free(l.raw.cast());
        }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_uv_event_loop(
    env: *const Env,
    out: *mut *mut sys::uv_loop_t,
) -> Status {
    let Some(env) = (unsafe { owner(env) }) else {
        return INVALID;
    };
    if out.is_null() {
        return env.record(INVALID);
    }
    let cell = &env.uv.inner;
    if cell.get().is_none() {
        let Some(l) = Loop::new() else {
            return env.record(FAILED);
        };
        let _ = cell.set(l);
    }
    unsafe { out.write(cell.get().unwrap().raw) };
    env.record(OK)
}

// libuv invokes C callbacks directly. A single outer scope roots their
// locals across API calls until uv_run returns. Borrow it for one API call
// only. Reentrant native functions install their own frames as usual.
pub(super) fn with_frame(env: &Env, f: impl FnOnce(&mut Frame<'_>) -> Status) -> Status {
    let slot = &env.uv.frame;
    let raw = slot.take();
    let Some(frame) = (unsafe { raw.cast::<Frame<'_>>().as_mut() }) else {
        return INVALID;
    };
    if !ptr::eq(env, Rc::as_ptr(&frame.env)) {
        frame.env = env.weak.upgrade().expect("owner retained for libuv turn");
    }
    env.uv.entered.set(true);
    let status = f(frame);
    slot.set(raw);
    env.record(status)
}

// @ref LLP 0019.003#4-scheduling — service one native iteration per host turn.
pub(in crate::host) fn pump(cli: &CliHostHandle, vm: &mut Vm) -> Result<bool, VmError> {
    let Some(h) = host(vm) else { return Ok(false) };
    let uv = h.uv.clone();
    let Some(l) = uv.inner.get() else {
        return Ok(false);
    };
    let env = h.environments[0].clone();
    if !crate::host::has_active_work(vm) {
        return Ok(false);
    }
    uv.entered.set(false);
    {
        let mut frame = Frame::new(vm, &env, 0, ptr::null_mut());
        uv.frame.set(ptr::from_mut(&mut frame).cast());
        l.poll();
        uv.frame.set(ptr::null_mut());
        callbacks::unwind(&mut frame);
        if let Some(err) = frame.exception {
            let err = frame.scope.get(err);
            return Err(VmError::Thrown(frame.scope.vm().format_value(err)));
        }
    }
    if uv.entered.get() {
        cli.drain_jobs(vm)?;
        return Ok(true);
    }
    Ok(false)
}

type AsyncCleanup = unsafe extern "C" fn(Raw, Raw);
pub(super) enum Hook {
    Sync(Cleanup, Raw),
    Async(usize, AsyncCleanup, Raw),
}

impl Hook {
    pub(super) fn matches(&self, hook: Cleanup, data: Raw) -> bool {
        matches!(self,Self::Sync(cb,arg) if std::ptr::fn_addr_eq(*cb,hook) && *arg == data)
    }
}

// Removal has no environment argument. Keep only non-reused IDs in the
// global set, never callbacks, environments or VM pointers.
static HOOKS: LazyLock<Mutex<HashSet<usize>>> = LazyLock::new(Default::default);

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_add_async_cleanup_hook(
    env: *const Env,
    hook: Option<AsyncCleanup>,
    data: Raw,
    out: *mut Raw,
) -> Status {
    let (Some(env), Some(hook)) = (unsafe { owner(env) }, hook) else {
        return INVALID;
    };
    let Some(id) = work::next_id() else {
        return env.record(FAILED);
    };
    HOOKS.lock().unwrap().insert(id);
    env.cleanup.borrow_mut().push(Hook::Async(id, hook, data));
    if !out.is_null() {
        unsafe { out.write(ptr::without_provenance_mut(id)) };
    }
    env.record(OK)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_remove_async_cleanup_hook(handle: Raw) -> Status {
    if HOOKS.lock().unwrap().remove(&handle.addr()) {
        OK
    } else {
        INVALID
    }
}

pub(super) fn cleanup(env: &Env) {
    let uv = &env.uv;
    if let Some(l) = uv.inner.get()
        && let Some(w) = l.watch.take()
    {
        w.stop()
    }
    let mut pending = Vec::new();
    loop {
        loop {
            let next = env.cleanup.borrow_mut().pop();
            match next {
                None => break,
                Some(Hook::Sync(hook, data)) => unsafe { hook(data) },
                Some(Hook::Async(id, hook, data)) => {
                    if HOOKS.lock().unwrap().contains(&id) {
                        pending.push(id);
                        unsafe { hook(ptr::without_provenance_mut(id), data) };
                    }
                }
            }
        }
        if !pending.is_empty() {
            let active = HOOKS.lock().unwrap();
            pending.retain(|id| active.contains(id));
        }
        if pending.is_empty() {
            break;
        }
        // The VM is shutting down. Drive native completions without a JS
        // frame. Removal can also come from outside libuv.
        if let Some(l) = uv.inner.get() {
            // A cleanup hook can depend on an unreferenced handle.
            unsafe {
                sys::uv_ref(l.keep.cast());
                sys::uv_run(l.raw, sys::uv_run_mode_UV_RUN_NOWAIT);
                sys::uv_unref(l.keep.cast());
            }
        }
        thread::sleep(Duration::from_millis(1));
    }
    // If JS stopped on an error, a worker can still be using addon data.
    // Ignore ordinary handle liveness during shutdown, but drain requests
    // before finalizers free that data. Close handles after finalization.
    unsafe extern "C" fn unref(h: *mut sys::uv_handle_t, _: Raw) {
        unsafe { sys::uv_unref(h) }
    }
    if let Some(l) = uv.inner.get() {
        while uv.alive() {
            unsafe {
                sys::uv_walk(l.raw, Some(unref), ptr::null_mut());
                if uv.alive() {
                    sys::uv_run(l.raw, sys::uv_run_mode_UV_RUN_ONCE);
                }
            }
        }
    }
}
