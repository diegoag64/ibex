//! @ref LLP 0019.003#44-child-processes — process handles, pipe demand and exit notification.
use super::{
    EVENT_LOOP, alloc_u8_array,
    child_io::{ExtraPipes, Pipes, Request},
    event_loop::HostEvent,
    extract_bytes,
    proc_ops::read_js_string_array,
    set_prop, throw_errno, throw_io,
};
use ibex_value::Value;
use ibex_vm::{Vm, coerce::to_string_val, object::alloc_object_with_proto};
use std::{
    io,
    process::{Child, Command, ExitStatus, Stdio},
    sync::{Arc, Mutex, mpsc::Sender},
    thread,
    time::{Duration, Instant},
};

pub(super) const SPAWN_SYNC: u16 = 24;
pub(super) const SPAWN: u16 = 36;
pub(super) const WRITE: u16 = 37;
pub(super) const CONTROL: u16 = 38;
pub(super) const KILL: u16 = 39;

pub struct ChildControl {
    child: Arc<Mutex<Option<Child>>>,
    pipes: Option<Pipes>,
    open: u8,
    refs: u8,
    shared: u8,
    writing: u8,
}

impl ChildControl {
    pub(super) fn active(&self) -> bool {
        // Idle stdin has no pending read to keep the loop alive. A submitted
        // write remains active even after unref, until its callback runs.
        self.refs & !(1 | self.shared) != 0 || self.writing != 0
    }

    fn closed(&self) -> bool {
        self.open == 0 && self.writing == 0
    }

    fn signal(&self, signal: i32) -> bool {
        let mut guard = self.child.lock().unwrap();
        let Some(child) = guard.as_mut() else {
            return false;
        };
        #[cfg(unix)]
        {
            // The waiter holds this same lock when reaping, preventing PID reuse.
            unsafe { libc::kill(child.id() as libc::pid_t, signal) == 0 }
        }
        #[cfg(not(unix))]
        {
            signal == 0 || child.kill().is_ok()
        }
    }

    fn submit(&mut self, req: Request) -> bool {
        self.pipes.as_mut().is_some_and(|pipes| pipes.send(req))
    }

    fn control(&mut self, fd: u8, action: u8) {
        if fd > 3 || self.open & (1 << fd) == 0 {
            return;
        }
        let bit = 1 << fd;
        match action {
            0 => {
                self.refs &= !bit;
                self.open &= !bit;
                if fd < 3 {
                    self.submit(Request::Close(fd));
                }
            }
            1 => self.refs |= bit,
            2 => self.refs &= !bit,
            3 if fd == 1 || fd == 2 => {
                self.shared &= !bit;
                self.submit(Request::Read(fd.into()));
            }
            #[cfg(unix)]
            4 if fd == 1 || fd == 2 => {
                self.submit(Request::Shutdown(fd));
            }
            #[cfg(unix)]
            5 if fd == 1 || fd == 2 => {
                self.submit(Request::Stop(fd));
            }
            _ => {}
        }
    }

    fn start(
        id: u64,
        mut child: Child,
        mask: u8,
        tx: Sender<HostEvent>,
        extra: ExtraPipes,
    ) -> io::Result<Self> {
        let pipes = if mask & 7 != 0 || !extra.is_empty() {
            match Pipes::start(id, &mut child, tx.clone(), extra) {
                Ok(pipes) => Some(pipes),
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(e);
                }
            }
        } else {
            None
        };
        let child = Arc::new(Mutex::new(Some(child)));
        let waiter = child.clone();
        let result = thread::Builder::new()
            .name("ibex-child-wait".into())
            .spawn(move || {
                let status = wait(&waiter);
                let _ = tx.send(HostEvent::ChildExit(
                    id,
                    status.map(exit_code).unwrap_or(-1),
                ));
            });
        if let Err(e) = result {
            if let Some(mut child) = child.lock().unwrap().take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            return Err(e);
        }
        let open = 8 | (mask & 7);
        Ok(Self {
            child,
            pipes,
            open,
            refs: open,
            shared: 0,
            writing: 0,
        })
    }
}

// @ref LLP 0019.003#44-child-processes — a pipe used as another child's
// stdio stays open. The next explicit parent read reactivates it.
#[cfg(unix)]
pub(super) fn share(id: u64, fd: u8) -> io::Result<std::os::fd::OwnedFd> {
    let bad = || io::Error::from_raw_os_error(libc::EBADF);
    let (send, recv) = std::sync::mpsc::channel();
    EVENT_LOOP.with_borrow_mut(|el| {
        let control = el.children.get_mut(&id).ok_or_else(bad)?;
        if fd > 2 || control.open & (1 << fd) == 0 || !control.submit(Request::Share(fd, send)) {
            return Err(bad());
        }
        let copy = recv.recv().map_err(|_| bad())??;
        control.shared |= 1 << fd;
        Ok(copy)
    })
}

// Wait independently from the pipes. A grandchild may still have one open.
// WNOWAIT keeps the PID reserved without holding the signal lock while waiting.
#[cfg(unix)]
fn wait(child: &Mutex<Option<Child>>) -> io::Result<ExitStatus> {
    let pid = child.lock().unwrap().as_ref().unwrap().id();
    loop {
        let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
        let rc = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                info.as_mut_ptr(),
                libc::WEXITED | libc::WNOWAIT,
            )
        };
        if rc == 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            break;
        }
    }
    let mut guard = child.lock().unwrap();
    guard.take().unwrap().wait()
}

#[cfg(not(unix))]
fn wait(child: &Mutex<Option<Child>>) -> io::Result<ExitStatus> {
    loop {
        let mut guard = child.lock().unwrap();
        if let Some(status) = guard.as_mut().unwrap().try_wait()? {
            guard.take();
            return Ok(status);
        }
        drop(guard);
        thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn exit_code(status: ExitStatus) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return -signal;
        }
    }
    status.code().unwrap_or(-1)
}

fn stdio(mask: u8, fd: u8) -> Stdio {
    if mask & (1 << fd) != 0 {
        Stdio::piped()
    } else if mask & (8 << fd) != 0 {
        Stdio::inherit()
    } else {
        Stdio::null()
    }
}

struct SyncOutput {
    status: i32,
    streams: Vec<Option<Vec<u8>>>,
    error: Option<io::Error>,
}

// @ref LLP 0019.003#44-child-processes — use the same nonblocking pipes as
// spawn, with a private completion queue. No unrelated JS runs in spawnSync.
fn collect_sync(
    child: Child,
    mask: u8,
    input: Option<Vec<u8>>,
    timeout: u64,
    signal: i32,
    limit: usize,
    extra: ExtraPipes,
) -> io::Result<SyncOutput> {
    use std::sync::mpsc::{RecvTimeoutError, channel};
    let (tx, rx) = channel();
    let mut open = extra.len();
    let mut streams = vec![
        None,
        (mask & 2 != 0).then(Vec::new),
        (mask & 4 != 0).then(Vec::new),
    ];
    for &(fd, _) in &extra {
        streams.resize_with(streams.len().max(fd + 1), || None);
        streams[fd] = Some(Vec::new());
    }
    let mut total = 0;
    let mut control = ChildControl::start(0, child, mask, tx, extra)?;
    let mut deadline = (timeout > 0).then(|| Instant::now() + Duration::from_millis(timeout));
    let mut out = SyncOutput {
        status: -1,
        streams,
        error: None,
    };
    if mask & 1 != 0 {
        if let Some(bytes) = input.filter(|v| !v.is_empty()) {
            if !control.submit(Request::Write(0, bytes)) {
                control.control(0, 0);
            }
        } else {
            control.control(0, 0);
        }
    }
    for (fd, output) in out.streams.iter().enumerate() {
        if output.is_some() {
            control.submit(Request::Read(fd));
        }
    }
    while !control.closed() || open != 0 {
        let next = if let Some(end) = deadline {
            match end.checked_duration_since(Instant::now()) {
                Some(wait) => rx.recv_timeout(wait),
                None => Err(RecvTimeoutError::Timeout),
            }
        } else {
            rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        let reason = match next {
            // A completion can already be queued when we cancel both pipes.
            Ok(HostEvent::ChildRead(..) | HostEvent::ChildWritten(..))
                if control.pipes.is_none() =>
            {
                continue;
            }
            Ok(HostEvent::ChildRead(_, fd, bytes)) => {
                if bytes.is_empty() {
                    if fd < 3 {
                        control.control(fd as u8, 0);
                    } else {
                        open -= 1;
                    }
                    continue;
                }
                total += bytes.len();
                out.streams[fd].as_mut().unwrap().extend_from_slice(&bytes);
                // Node counts all streams together and returns the entire
                // chunk crossing the synchronous limit, including that excess.
                if limit == 0 || total <= limit {
                    control.submit(Request::Read(fd));
                    continue;
                }
                libc::ENOBUFS
            }
            Ok(HostEvent::ChildWritten(_, _, error)) => {
                control.control(0, 0);
                if let Some(kind) = error.filter(|k| *k != io::ErrorKind::BrokenPipe) {
                    out.error.get_or_insert_with(|| kind.into());
                }
                continue;
            }
            Ok(HostEvent::ChildExit(_, code)) => {
                control.control(3, 0);
                out.status = code;
                continue;
            }
            Err(RecvTimeoutError::Timeout) => libc::ETIMEDOUT,
            Err(RecvTimeoutError::Disconnected) => return Err(io::ErrorKind::BrokenPipe.into()),
            Ok(_) => unreachable!("private child completion queue"),
        };
        out.error = Some(io::Error::from_raw_os_error(reason));
        control.signal(signal);
        // A grandchild may hold the pipes open. Wait only for this process
        // after termination, including when it handles the signal itself.
        deadline = None;
        control.pipes = None;
        open = 0;
        control.open &= 8;
    }
    Ok(out)
}

fn launch(vm: &mut Vm, args: &[Value], sync: bool) -> Result<Value, Value> {
    let mut scope = vm.root_scope();
    let roots = scope.root_slice(args);
    let get = |s: &ibex_vm::RootScope<'_>, i: usize| {
        if i < args.len() {
            s.slice_get(roots, i)
        } else {
            Value::UNDEFINED
        }
    };
    let file = get(&scope, 0);
    let cmd = to_string_val(scope.vm(), file)?;
    let argv = get(&scope, 1);
    let argv = read_js_string_array(scope.vm(), argv)?;
    let cwd = get(&scope, 2);
    let cwd = to_string_val(scope.vm(), cwd)?;
    let mask = get(&scope, 3).as_f64().unwrap_or(7.) as u8;
    let env = get(&scope, 4);
    let env = read_js_string_array(scope.vm(), env)?;
    let mut command = Command::new(&cmd);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let argv0 = get(&scope, 5);
        if argv0.is_string() {
            command.arg0(to_string_val(scope.vm(), argv0)?);
        }
    }
    command.args(argv).env_clear();
    if !cwd.is_empty() {
        command.current_dir(cwd);
    }
    // @ref LLP 0019#102-implemented--measured-results-2026-12-06-macos-arm64 — preserve explicit SystemRoot spelling.
    #[cfg(windows)]
    if !env.chunks_exact(2).any(|p| p[0].eq_ignore_ascii_case("SystemRoot"))
        && let Some(root) = std::env::var_os("SystemRoot")
    {
        command.env("SystemRoot", root);
    }
    for [key, value] in env.as_chunks::<2>().0 {
        command.env(key, value);
    }
    command
        .stdin(stdio(mask, 0))
        .stdout(stdio(mask, 1))
        .stderr(stdio(mask, 2));
    #[cfg(unix)]
    let routes = {
        let value = get(&scope, if sync { 10 } else { 7 });
        read_js_string_array(scope.vm(), value)?
    };
    #[cfg(unix)]
    let ipc = get(&scope, 6)
        .as_f64()
        .filter(|_| !sync)
        .map(|fd| (fd as i32, get(&scope, 8).as_bool() == Some(true)));
    let timeout = get(&scope, 7).as_f64().unwrap_or(0.) as u32;
    let signal = get(&scope, 8).as_f64().unwrap_or(15.) as i32;
    let limit = get(&scope, 9).as_f64().unwrap_or(1048576.) as usize;
    let input = get(&scope, 6);
    let input = if sync && !input.is_null() && !input.is_undefined() {
        Some(extract_bytes(scope.vm(), input)?)
    } else {
        None
    };
    let vm = scope.vm();
    let obj = alloc_object_with_proto(vm, vm.roots.intrinsics.object_proto, 5)
        .map_err(|_| throw_io(vm, "OOM"))?;
    let root = vm.push_root(Value::from_object(obj));
    let result = (|| {
        #[cfg(unix)]
        let ends = match super::ipc::prepare(&mut command, ipc, &routes, sync) {
            Ok(ends) => ends,
            Err(e) => {
                let error =
                    throw_errno(vm, &e, if sync { "spawnSync" } else { "spawn" }, Some(&cmd));
                return if sync {
                    set_prop(vm, root, "error", error)
                } else {
                    Err(error)
                };
            }
        };
        // @ref LLP 0019.003#44-child-processes — use per-call nonblocking
        // sends. A duplicate passed to another child must remain blocking.
        #[cfg(unix)]
        let [stdin, stdout, stderr] = {
            use std::os::{fd::OwnedFd, unix::net::UnixStream};
            let mut pipes = [None, None, None];
            for (fd, pipe) in pipes.iter_mut().enumerate() {
                if mask & (1 << fd) == 0 {
                    continue;
                }
                let (parent, child) =
                    UnixStream::pair().map_err(|e| throw_errno(vm, &e, "socketpair", None))?;
                let end = OwnedFd::from(child);
                match fd {
                    0 => command.stdin(end),
                    1 => command.stdout(end),
                    _ => command.stderr(end),
                };
                *pipe = Some(OwnedFd::from(parent));
            }
            pipes
        };
        let child = match command.spawn() {
            Ok(c) => c,
            Err(e) => {
                let error =
                    throw_errno(vm, &e, if sync { "spawnSync" } else { "spawn" }, Some(&cmd));
                return set_prop(vm, root, "error", error);
            }
        };
        // The pre-exec closure owns the other socket until Command is dropped.
        drop(command);
        #[cfg(unix)]
        let mut child = child;
        #[cfg(unix)]
        {
            child.stdin = stdin.map(Into::into);
            child.stdout = stdout.map(Into::into);
            child.stderr = stderr.map(Into::into);
        }
        let pid = child.id();
        if sync {
            #[cfg(unix)]
            let extra = ends.pipes;
            #[cfg(not(unix))]
            let extra = Vec::new();
            let output = collect_sync(child, mask, input, timeout.into(), signal, limit, extra)
                .map_err(|e| throw_errno(vm, &e, "spawnSync", Some(&cmd)))?;
            if let Some(e) = output.error {
                let error = throw_errno(vm, &e, "spawnSync", Some(&cmd));
                set_prop(vm, root, "error", error)?;
            }
            set_prop(vm, root, "status", Value::from_f64(output.status as f64))?;
            for (fd, data) in output.streams.into_iter().enumerate() {
                if let Some(data) = data {
                    let value = alloc_u8_array(vm, data)?;
                    let key = match fd {
                        1 => "stdout",
                        2 => "stderr",
                        _ => &format!("fd{fd}"),
                    };
                    set_prop(vm, root, key, value)?;
                }
            }
        } else {
            let (id, tx) = EVENT_LOOP.with(|el| {
                let mut el = el.borrow_mut();
                (el.alloc_child_id(), el.sender())
            });
            #[cfg(unix)]
            let channel = match ends.ipc {
                Some(endpoint) => {
                    match super::ipc::Channel::start(id, endpoint, None, tx.clone()) {
                        Ok(channel) => Some(channel),
                        Err(e) => {
                            let _ = child.kill();
                            let _ = child.wait();
                            return Err(throw_errno(vm, &e, "open", None));
                        }
                    }
                }
                None => None,
            };
            let control = ChildControl::start(id, child, mask, tx, Vec::new())
                .map_err(|e| throw_errno(vm, &e, "spawn", Some(&cmd)))?;
            EVENT_LOOP.with_borrow_mut(|el| {
                el.children.insert(id, control);
                #[cfg(unix)]
                if let Some(channel) = channel {
                    el.channels.insert(id, channel);
                }
            });
            set_prop(vm, root, "id", Value::from_f64(id as f64))?;
            #[cfg(all(unix, feature = "net"))]
            for (fd, file) in ends.pipes {
                let socket = std::os::fd::OwnedFd::from(file).into();
                let stream = super::tcp_ops::pipe(socket);
                set_prop(vm, root, &format!("fd{fd}"), Value::from_f64(stream as f64))?;
            }
        }
        set_prop(vm, root, "pid", Value::from_f64(pid as f64))
    })();
    let obj = vm.root_at(root);
    vm.pop_roots(root);
    result.map(|()| obj)
}

pub(super) fn finish_write(id: u64, fd: u8) {
    EVENT_LOOP.with(|el| {
        let mut el = el.borrow_mut();
        if let Some(c) = el.children.get_mut(&id) {
            c.writing &= !(1 << fd);
            if c.closed() {
                el.children.remove(&id);
            }
        }
    });
}

pub(super) fn dispatch(vm: &mut Vm, args: &[Value], op: u16) -> Result<Value, Value> {
    if matches!(op, SPAWN | SPAWN_SYNC) {
        return launch(vm, args, op == SPAWN_SYNC);
    }
    let number = |i: usize| args.get(i).and_then(|v| v.as_f64()).unwrap_or(0.);
    let id = number(0) as u64;
    let bytes = if op == WRITE {
        Some(extract_bytes(
            vm,
            args.get(1).copied().unwrap_or(Value::UNDEFINED),
        )?)
    } else {
        None
    };
    EVENT_LOOP.with(|el| {
        let mut el = el.borrow_mut();
        let Some(c) = el.children.get_mut(&id) else {
            return Ok(Value::FALSE);
        };
        match op {
            WRITE => {
                let fd = number(2) as u8;
                if fd > 2 || (cfg!(not(unix)) && fd != 0) {
                    return Ok(Value::FALSE);
                }
                let bit = 1 << fd;
                if c.writing & bit != 0
                    || c.open & bit == 0
                    || !c.submit(Request::Write(fd, bytes.unwrap()))
                {
                    return Ok(Value::FALSE);
                }
                c.writing |= bit;
                Ok(Value::TRUE)
            }
            CONTROL => {
                c.control(number(1) as u8, number(2) as u8);
                if c.closed() {
                    el.children.remove(&id);
                }
                Ok(Value::UNDEFINED)
            }
            KILL => Ok(Value::from_bool(c.signal(number(1) as i32))),
            _ => Ok(Value::UNDEFINED),
        }
    })
}
