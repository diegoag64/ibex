//! @ref LLP 0019.003#44-child-processes — process handles, pipe demand and exit notification.
use super::{
    EVENT_LOOP, alloc_u8_array,
    child_io::{Pipes, Request},
    event_loop::HostEvent,
    extract_bytes,
    proc_ops::read_js_string_array,
    set_prop, throw_errno, throw_io,
};
use ibex_value::Value;
use ibex_vm::{Vm, coerce::to_string_val, object::alloc_object_with_proto};
use std::{
    io::{self, Write},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{Arc, Mutex, mpsc::Sender},
    thread,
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
    writing: bool,
}

impl ChildControl {
    pub(super) fn active(&self) -> bool {
        // Idle stdin has no pending read to keep the loop alive. A submitted
        // write remains active even after unref, until its callback runs.
        self.refs & !1 != 0 || self.writing
    }

    fn closed(&self) -> bool {
        self.open == 0 && !self.writing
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
                self.submit(Request::Read(fd));
            }
            _ => {}
        }
    }

    fn start(id: u64, mut child: Child, mask: u8, tx: Sender<HostEvent>) -> io::Result<Self> {
        let pipes = if mask & 7 != 0 {
            match Pipes::start(id, &mut child, tx.clone()) {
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
            writing: false,
        })
    }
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
    for [key, value] in env.as_chunks::<2>().0 {
        command.env(key, value);
    }
    command
        .stdin(stdio(mask, 0))
        .stdout(stdio(mask, 1))
        .stderr(stdio(mask, 2));
    #[cfg(unix)]
    let ipc = if !sync && let Some(fd) = get(&scope, 6).as_f64() {
        Some(super::ipc::prepare(&mut command, fd as i32)
            .map_err(|e| throw_errno(scope.vm(), &e, "socketpair", None))?)
    } else {
        None
    };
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
        let mut child = match command.spawn() {
            Ok(c) => c,
            Err(e) => {
                let error =
                    throw_errno(vm, &e, if sync { "spawnSync" } else { "spawn" }, Some(&cmd));
                return set_prop(vm, root, "error", error);
            }
        };
        // The pre-exec closure owns the other socket until Command is dropped.
        drop(command);
        let pid = child.id();
        if sync {
            // Keep reading both output pipes while the child consumes input.
            let writer = if let Some((mut stdin, bytes)) = child.stdin.take().zip(input) {
                match thread::Builder::new().spawn(move || stdin.write_all(&bytes)) {
                    Ok(writer) => Some(writer),
                    Err(e) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(throw_errno(vm, &e, "write", None));
                    }
                }
            } else {
                None
            };
            let output = child
                .wait_with_output()
                .map_err(|e| throw_errno(vm, &e, "wait", Some(&cmd)))?;
            if let Some(writer) = writer
                && let Err(e) = writer
                    .join()
                    .unwrap_or_else(|_| Err(io::Error::other("stdin writer failed")))
                && e.kind() != io::ErrorKind::BrokenPipe
            {
                let error = throw_errno(vm, &e, "write", None);
                set_prop(vm, root, "error", error)?;
            }
            set_prop(
                vm,
                root,
                "status",
                Value::from_f64(exit_code(output.status) as f64),
            )?;
            for (fd, key, data) in [(1, "stdout", output.stdout), (2, "stderr", output.stderr)] {
                if mask & (1 << fd) != 0 {
                    let value = alloc_u8_array(vm, data)?;
                    set_prop(vm, root, key, value)?;
                }
            }
        } else {
            let (id, tx) = EVENT_LOOP.with(|el| {
                let mut el = el.borrow_mut();
                (el.alloc_child_id(), el.sender())
            });
            #[cfg(unix)]
            let channel = match ipc {
                Some(socket) => match super::ipc::Channel::start(id, socket, tx.clone()) {
                    Ok(channel) => Some(channel),
                    Err(e) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(throw_errno(vm, &e, "open", None));
                    }
                },
                None => None,
            };
            let control = ChildControl::start(id, child, mask, tx)
                .map_err(|e| throw_errno(vm, &e, "spawn", Some(&cmd)))?;
            EVENT_LOOP.with_borrow_mut(|el| {
                el.children.insert(id, control);
                #[cfg(unix)]
                if let Some(channel) = channel {
                    el.channels.insert(id, channel);
                }
            });
            set_prop(vm, root, "id", Value::from_f64(id as f64))?;
        }
        set_prop(vm, root, "pid", Value::from_f64(pid as f64))
    })();
    let obj = vm.root_at(root);
    vm.pop_roots(root);
    result.map(|()| obj)
}

pub(super) fn finish_write(id: u64) {
    EVENT_LOOP.with(|el| {
        let mut el = el.borrow_mut();
        if let Some(c) = el.children.get_mut(&id) {
            c.writing = false;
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
                if c.writing || c.open & 1 == 0 {
                    return Ok(Value::FALSE);
                }
                c.writing = c.submit(Request::Write(bytes.unwrap()));
                Ok(Value::from_bool(c.writing))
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
