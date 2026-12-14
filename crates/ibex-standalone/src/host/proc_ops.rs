//! Process, stdio, TTY, OS info, and sync/async `child_process` host ops (`LLP 0019`).

use super::event_loop::{ChildControl, HostEvent};
use super::{
    CLI_ARGV, EMBEDDED_CONFIG, EVENT_LOOP, EXPLICIT_EXIT, START_INSTANT, alloc_str_array,
    alloc_str_val, alloc_u8_array, extract_bytes, set_prop, throw_errno, throw_io,
};
use ibex_value::Value;
use ibex_vm::Vm;
use ibex_vm::coerce::to_string_val;
use ibex_vm::object::{alloc_object_with_proto, get_prop_by_atom};
use std::env;
use std::io::{self, IsTerminal, Read, Write};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

pub const OP_GET_ARGV: u16 = 1;
pub const OP_GET_ENV_PAIRS: u16 = 2;
pub const OP_CWD: u16 = 3;
pub const OP_CHDIR: u16 = 4;
pub const OP_EXIT: u16 = 5;
pub const OP_STDOUT_WRITE: u16 = 6;
pub const OP_STDERR_WRITE: u16 = 7;
pub const OP_IS_TTY: u16 = 8;
pub const OP_READ_STDIN_ALL: u16 = 9;
pub const OP_OS_INFO: u16 = 22;
pub const OP_HR_TIME_NS: u16 = 23;
pub const OP_SPAWN_SYNC: u16 = 24;
pub const OP_PID: u16 = 29;
pub const OP_TTY_SIZE: u16 = 30;
pub const OP_TIMER_SCHEDULE: u16 = 31;
pub const OP_TIMER_CANCEL: u16 = 32;
pub const OP_TIMER_SET_REF: u16 = 33;
pub const OP_STDIN_START: u16 = 34;
pub const OP_STDIN_SET_REF: u16 = 35;
pub const OP_SPAWN_ASYNC: u16 = 36;
pub const OP_CHILD_STDIN_WRITE: u16 = 37;
pub const OP_CHILD_STDIN_END: u16 = 38;
pub const OP_CHILD_KILL: u16 = 39;
pub const OP_SIGNAL_WATCH: u16 = 45;
pub const OP_STDIN_SET_RAW_MODE: u16 = 46;
pub const OP_TUI_INVALIDATE: u16 = 48;
pub const OP_INSPECT: u16 = 105;
pub const OP_CALL_SITES: u16 = 107;
pub const OP_ASYNC_CONTEXT: u16 = 117;
pub const OP_HEAP_STATS: u16 = 127;
pub const OP_VIEW_NAMES: u16 = 128;
pub const OP_RSS: u16 = 129;
#[cfg(unix)]
pub const OP_UMASK: u16 = 106;

#[cfg(unix)]
pub const OP_GETUID: u16 = 100;
#[cfg(unix)]
pub const OP_GETEUID: u16 = 101;
#[cfg(unix)]
pub const OP_GETGID: u16 = 102;
#[cfg(unix)]
pub const OP_GETEGID: u16 = 103;
#[cfg(unix)]
pub const OP_GETGROUPS: u16 = 104;

#[cfg(unix)]
fn getgroups(vm: &mut Vm) -> Result<Value, Value> {
    use ibex_heap::ElementsKind;
    use ibex_vm::array::{alloc_array, array_push};

    // SAFETY: size zero queries the count. The second call can write at most
    // that many gid_t values, and we use only the count actually returned.
    let count = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
    if count < 0 {
        return Err(throw_errno(
            vm,
            &io::Error::last_os_error(),
            "getgroups",
            None,
        ));
    }
    let mut ids = vec![0; count as usize];
    if count > 0 {
        let n = unsafe { libc::getgroups(count, ids.as_mut_ptr()) };
        if n < 0 {
            return Err(throw_errno(
                vm,
                &io::Error::last_os_error(),
                "getgroups",
                None,
            ));
        }
        ids.truncate(n as usize);
    }
    // POSIX leaves this unspecified. Node always includes the effective group.
    let effective = unsafe { libc::getegid() };
    if !ids.contains(&effective) {
        ids.push(effective);
    }
    let arr = alloc_array(vm, ids.len(), ElementsKind::PackedValues)
        .map_err(|_| throw_io(vm, "Out of memory allocating group IDs"))?;
    let root = vm.push_root(Value::from_object(arr));
    for gid in ids {
        let ptr = vm.root_at(root).as_ptr().unwrap();
        array_push(vm, ptr, Value::from_f64(gid as f64)).map_err(|_| {
            vm.pop_roots(root);
            throw_io(vm, "Out of memory storing group IDs")
        })?;
    }
    let out = vm.root_at(root);
    vm.pop_roots(root);
    Ok(out)
}

#[cfg(unix)]
static SAVED_TERMIOS: Mutex<Option<libc::termios>> = Mutex::new(None);

/// Restore stdin TTY attributes on exit if raw mode was enabled.
pub fn restore_tty_on_exit() {
    #[cfg(unix)]
    {
        if let Some(orig) = SAVED_TERMIOS.lock().unwrap().take() {
            unsafe {
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &orig);
            }
        }
    }
}

pub(super) fn read_js_string_array(vm: &mut Vm, val: Value) -> Result<Vec<String>, Value> {
    const MAX_JS_STR_ARRAY: usize = 65_536;
    let mut out = Vec::new();
    if !val.is_object() {
        return Ok(out);
    }
    let a_len = vm.roots.atoms.intern("length");
    let raw_len = get_prop_by_atom(vm, val, a_len).as_f64().unwrap_or(0.0);
    if !raw_len.is_finite() || raw_len < 0.0 || raw_len > MAX_JS_STR_ARRAY as f64 {
        return Err(throw_io(vm, "string array length out of range (0..=65536)"));
    }
    let len = raw_len as usize;
    let r = vm.push_root(val);
    for idx in 0..len {
        let k = vm.roots.atoms.intern(&idx.to_string());
        let elem = get_prop_by_atom(vm, vm.root_at(r), k);
        let s = to_string_val(vm, elem).inspect_err(|_| vm.pop_roots(r))?;
        out.push(s);
    }
    vm.pop_roots(r);
    Ok(out)
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — resolve the caller in its original source file.
fn call_sites(
    vm: &mut Vm,
    count: usize,
    skip: Option<Value>,
    structured: bool,
) -> Result<Value, Value> {
    use ibex_heap::ElementsKind;
    use ibex_value::HeapPtr32;
    use ibex_vm::array::{alloc_array, array_push};

    let mut frames = Vec::new();
    vm.capture_raw_stack(&mut frames);
    // Compare the actual closures before allocating. No function or receiver
    // references escape into the records, even across native reentry.
    let live = &vm.roots.frames[..vm.roots.active_frames];
    let start = match skip {
        None => 1, // the getCallSites or captureStackTrace wrapper
        Some(ctor) => live
            .iter()
            .rev()
            .position(|f| f.closure == ctor)
            .map_or(frames.len(), |depth| depth + 1),
    };
    let arr = alloc_array(vm, count, ElementsKind::PackedValues)
        .map_err(|_| throw_io(vm, "Cannot allocate call sites"))?;
    let root = vm.push_root(Value::from_object(arr));
    let result = (|| {
        for (depth, raw) in frames.into_iter().rev().enumerate().skip(start).take(count) {
            let frame = vm.resolve_frame(raw);
            let source = vm.modules[raw.mod_id as usize]
                .view()
                .debug_func_source_file(raw.fn_id)
                .unwrap_or(frame.source_file);
            let obj = alloc_object_with_proto(vm, HeapPtr32::NULL, 6)
                .map_err(|_| throw_io(vm, "Cannot allocate call site"))?;
            let site = vm.push_root(Value::from_object(obj));
            if structured {
                let index = vm.roots.active_frames - depth - 1;
                let frame = &vm.roots.frames[index];
                let construct = ibex_vm::stack_trace::is_constructor_frame(vm, index);
                let toplevel = frame.this_val.is_undefined()
                    || frame.this_val.is_null()
                    || frame.this_val.as_ptr() == Some(vm.roots.intrinsics.global_obj);
                set_prop(vm, site, "construct", Value::from_bool(construct))?;
                set_prop(vm, site, "toplevel", Value::from_bool(toplevel))?;
            }
            let name = match frame.fn_name.as_str() {
                "<module>" | "<anonymous>" | "<ibex-module-graph>" => "",
                name => name,
            };
            let id = raw.mod_id.to_string();
            for (key, val) in [
                ("functionName", name),
                ("scriptId", &id),
                ("scriptName", &source),
            ] {
                let string = alloc_str_val(vm, val)?;
                set_prop(vm, site, key, string)?;
            }
            for (key, n) in [
                ("lineNumber", frame.line),
                ("columnNumber", frame.col),
                ("column", frame.col),
            ] {
                set_prop(vm, site, key, Value::from_f64(n as f64))?;
            }
            let ptr = vm.root_at(root).as_ptr().unwrap();
            array_push(vm, ptr, vm.root_at(site))
                .map_err(|_| throw_io(vm, "Cannot store call site"))?;
            vm.pop_roots(site);
        }
        Ok(vm.root_at(root))
    })();
    vm.pop_roots(root);
    result
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — measure the process separately from the VM budget.
fn resident_bytes() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::uninit();
        let size = std::mem::size_of::<libc::proc_taskinfo>() as i32;
        // SAFETY: the kernel writes this exact structure for PROC_PIDTASKINFO.
        // Only read the result after a complete write.
        unsafe {
            let n = libc::proc_pidinfo(
                libc::getpid(), libc::PROC_PIDTASKINFO, 0, info.as_mut_ptr().cast(), size,
            );
            (n == size).then(|| info.assume_init().pti_resident_size)
        }
    }
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/self/status").ok()?;
        let rss = text.lines().find_map(|s| s.strip_prefix("VmRSS:"))?;
        rss.split_whitespace().next()?.parse::<u64>().ok()?.checked_mul(1024)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    None
}

pub fn dispatch_proc(vm: &mut Vm, args: &[Value], op: u16) -> Result<Value, Value> {
    match op {
        OP_RSS => Ok(Value::from_f64(resident_bytes().unwrap_or(0) as f64)),
        // @ref LLP 0019.003#3-built-in-identity-and-discovery — use the actual VM budget for cache sizing.
        OP_HEAP_STATS => {
            let used = vm.heap.charged_bytes();
            let limit = vm.heap.max_heap_bytes;
            let external = vm.heap.external_bytes();
            let obj = alloc_object_with_proto(vm, vm.roots.intrinsics.object_proto, 4)
                .map_err(|_| throw_io(vm, "Cannot allocate heap statistics"))?;
            let root = vm.push_root(Value::from_object(obj));
            let result = (|| {
                for (key, bytes) in [
                    ("heap_size_limit", limit),
                    ("used_heap_size", used),
                    ("total_available_size", limit.saturating_sub(used)),
                    ("external_memory", external),
                ] {
                    set_prop(vm, root, key, Value::from_f64(bytes as f64))?;
                }
                Ok(vm.root_at(root))
            })();
            vm.pop_roots(root);
            result
        }
        // @ref LLP 0019.003#3-built-in-identity-and-discovery — comparing the backing bytes already covered every index.
        OP_VIEW_NAMES => {
            let mut names = Vec::new();
            if let Some(ptr) = args.first().filter(|v| v.is_object()).and_then(|v| v.as_ptr()) {
                let props = ibex_vm::object_es2024::aux_props_of(vm, ptr);
                if !props.is_null() {
                    // SAFETY: aux_props_of returns an ordinary object. No GC before copying the names.
                    let shape = unsafe { (*(vm.heap.ptr_to_raw(props) as *const ibex_heap::ObjectCell)).header.extra };
                    for (atom, _) in vm.shapes.own_keys_in_order(shape) {
                        if !vm.roots.atoms.is_hidden_atom(atom) {
                            names.push(vm.roots.atoms.get_str(atom).to_owned());
                        }
                    }
                }
            }
            alloc_str_array(vm, &names)
        }
        OP_ASYNC_CONTEXT => {
            let dispatch = args.first().copied().unwrap_or(Value::UNDEFINED);
            ibex_vm::promise::set_async_context(vm, dispatch)
                .map_err(|_| throw_io(vm, "Cannot capture async context"))?;
            Ok(Value::UNDEFINED)
        }
        OP_CALL_SITES => call_sites(
            vm,
            args.first()
                .and_then(|v| v.as_f64())
                .unwrap_or(10.)
                .clamp(0., 200.) as usize,
            args.get(1).copied().filter(|v| v.is_object()),
            args.get(2).and_then(|v| v.as_bool()).unwrap_or(false),
        ),
        OP_GET_ARGV => {
            let argv = CLI_ARGV.with(|c| c.borrow().clone());
            alloc_str_array(vm, &argv)
        }
        OP_GET_ENV_PAIRS => {
            let mut pairs = Vec::new();
            for (k, v) in env::vars() {
                pairs.push(k);
                pairs.push(v);
            }
            alloc_str_array(vm, &pairs)
        }
        OP_CWD => {
            let cwd = env::current_dir().map_err(|e| throw_errno(vm, &e, "uv_cwd", None))?;
            alloc_str_val(vm, &cwd.to_string_lossy())
        }
        OP_CHDIR => {
            let dir = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            env::set_current_dir(&dir)
                .map_err(|e| throw_errno(vm, &e, "chdir", Some(&dir)))?;
            Ok(Value::UNDEFINED)
        }
        OP_EXIT => {
            let code = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as i32;
            EXPLICIT_EXIT.with(|c| *c.borrow_mut() = Some(code));
            let embedded_exit = EMBEDDED_CONFIG.with(|c| {
                c.borrow()
                    .as_ref()
                    .map(|cfg| cfg.on_exit.clone())
            });
            if let Some(hook_opt) = embedded_exit {
                if let Some(hook) = hook_opt {
                    hook(code);
                }
                return Err(throw_io(vm, "__ibex_embedded_exit"));
            }
            let _ = EVENT_LOOP.try_with(|el| {
                if let Ok(mut el) = el.try_borrow_mut() {
                    el.shutdown_network();
                }
            });
            restore_tty_on_exit();
            let _ = io::stdout().flush();
            let _ = io::stderr().flush();
            std::process::exit(code);
        }
        OP_STDOUT_WRITE => {
            let bytes = extract_bytes(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            let sink = EMBEDDED_CONFIG.with(|c| {
                c.borrow()
                    .as_ref()
                    .and_then(|cfg| cfg.output_sink.clone())
            });
            if let Some(sink) = sink {
                sink(false, &bytes);
                return Ok(Value::TRUE);
            }
            let mut out = io::stdout().lock();
            match out.write_all(&bytes).and_then(|()| out.flush()) {
                Ok(()) => Ok(Value::TRUE),
                Err(e) if e.kind() == io::ErrorKind::BrokenPipe => std::process::exit(0),
                Err(e) => Err(throw_errno(vm, &e, "write", None)),
            }
        }
        OP_STDERR_WRITE => {
            let bytes = extract_bytes(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            let sink = EMBEDDED_CONFIG.with(|c| {
                c.borrow()
                    .as_ref()
                    .and_then(|cfg| cfg.output_sink.clone())
            });
            if let Some(sink) = sink {
                sink(true, &bytes);
                return Ok(Value::TRUE);
            }
            let mut err = io::stderr().lock();
            let _ = err.write_all(&bytes).and_then(|()| err.flush());
            Ok(Value::TRUE)
        }
        // @ref LLP 0014.000#24-shared-cycle-safe-formatter-inspect_fmtrs-shapetable-type-sketches--complete-console
        // Keep inspection inert and bounded even when Node options request unlimited output.
        OP_INSPECT => {
            let limit = |index: usize, default: usize, max: usize| {
                args.get(index)
                    .and_then(|v| v.as_f64())
                    .map_or(default, |n| (n as usize).min(max))
            };
            let opts = ibex_vm::InspectFormatOptions {
                max_depth: limit(1, 3, 64),
                color: args.get(2).and_then(|v| v.as_bool()).unwrap_or(false),
                max_array_items: limit(3, 100, 10_000),
                max_collection_items: limit(3, 100, 10_000),
                max_string_len: limit(4, 10_000, 32_768),
                ..Default::default()
            };
            let value = args.first().copied().unwrap_or(Value::UNDEFINED);
            let text = ibex_vm::format_inspect(vm, value, &opts);
            alloc_str_val(vm, &text)
        }
        OP_IS_TTY => {
            let fd = args.first().and_then(|v| v.as_f64()).unwrap_or(-1.0) as i32;
            let tty = match fd {
                0 => io::stdin().is_terminal(),
                1 => io::stdout().is_terminal(),
                2 => io::stderr().is_terminal(),
                _ => false,
            };
            Ok(Value::from_bool(tty))
        }
        OP_TTY_SIZE => {
            #[allow(unused_mut)]
            let (mut cols, mut rows) = (80u16, 24u16);
            #[cfg(unix)]
            unsafe {
                let mut ws: libc::winsize = std::mem::zeroed();
                if libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) == 0
                    && ws.ws_col > 0
                    && ws.ws_row > 0
                {
                    cols = ws.ws_col;
                    rows = ws.ws_row;
                }
            }
            let obj = alloc_object_with_proto(vm, vm.roots.intrinsics.object_proto, 2)
                .map_err(|_| throw_io(vm, "OOM"))?;
            let r_o = vm.push_root(Value::from_object(obj));
            let set_res = (|| -> Result<(), Value> {
                set_prop(vm, r_o, "columns", Value::from_f64(cols as f64))?;
                set_prop(vm, r_o, "rows", Value::from_f64(rows as f64))
            })();
            let out = vm.root_at(r_o);
            vm.pop_roots(r_o);
            set_res?;
            Ok(out)
        }
        OP_READ_STDIN_ALL => {
            let allow = EMBEDDED_CONFIG.with(|c| {
                c.borrow().as_ref().is_none_or(|cfg| cfg.allow_stdin)
            });
            if !allow {
                return alloc_u8_array(vm, Vec::new());
            }
            let mut buf = Vec::new();
            io::stdin()
                .read_to_end(&mut buf)
                .map_err(|e| throw_errno(vm, &e, "read", None))?;
            alloc_u8_array(vm, buf)
        }
        OP_PID => Ok(Value::from_f64(std::process::id() as f64)),
        // Read live IDs so a snapshot never captures its builder's process identity.
        #[cfg(unix)]
        OP_GETUID => Ok(Value::from_f64(unsafe { libc::getuid() } as f64)),
        #[cfg(unix)]
        OP_GETEUID => Ok(Value::from_f64(unsafe { libc::geteuid() } as f64)),
        #[cfg(unix)]
        OP_GETGID => Ok(Value::from_f64(unsafe { libc::getgid() } as f64)),
        #[cfg(unix)]
        OP_GETEGID => Ok(Value::from_f64(unsafe { libc::getegid() } as f64)),
        #[cfg(unix)]
        OP_GETGROUPS => getgroups(vm),
        #[cfg(unix)]
        OP_UMASK => {
            // @ref LLP 0019.001#31-process--tty-ownership-exact-terminal-is-sole-owner — never change a parent's mask.
            if EMBEDDED_CONFIG.with(|config| config.borrow().is_some()) {
                return Err(throw_io(vm, "umask unavailable in embedded mode"));
            }
            let requested = args.first().and_then(|v| v.as_f64());
            // POSIX has no portable read-only query. Serialize our calls and
            // use a restrictive temporary mask so a racing create cannot widen access.
            static UMASK: Mutex<()> = Mutex::new(());
            let _guard = UMASK.lock().unwrap_or_else(|e| e.into_inner());
            let mask = requested.map_or(0o777, |n| n as u32 as libc::mode_t);
            // SAFETY: umask accepts every mode_t and takes no pointers.
            let previous = unsafe { libc::umask(mask) };
            if requested.is_none() {
                unsafe { libc::umask(previous) };
            }
            Ok(Value::from_f64(previous as f64))
        }
        OP_OS_INFO => {
            let platform = match env::consts::OS {
                "macos" => "darwin",
                "windows" => "win32",
                other => other,
            };
            let arch = match env::consts::ARCH {
                "aarch64" => "arm64",
                "x86_64" => "x64",
                other => other,
            };
            let homedir = env::var("HOME")
                .or_else(|_| env::var("USERPROFILE"))
                .unwrap_or_else(|_| "/".to_string());
            let tmpdir = env::temp_dir().to_string_lossy().into_owned();
            let eol = if cfg!(windows) { "\r\n" } else { "\n" };
            let obj = alloc_object_with_proto(vm, vm.roots.intrinsics.object_proto, 10)
                .map_err(|_| throw_io(vm, "OOM"))?;
            let r_o = vm.push_root(Value::from_object(obj));
            let set_res = (|| -> Result<(), Value> {
                let s_plat = alloc_str_val(vm, platform)?;
                set_prop(vm, r_o, "platform", s_plat)?;
                let s_arch = alloc_str_val(vm, arch)?;
                set_prop(vm, r_o, "arch", s_arch)?;
                let version = alloc_str_val(vm, env!("CARGO_PKG_VERSION"))?;
                set_prop(vm, r_o, "ibexVersion", version)?;
                if EMBEDDED_CONFIG.with(|config| config.borrow().is_none()) {
                    // @ref LLP 0019.003#3-built-in-identity-and-discovery — preserve the
                    // caller's argv[0] separately from the absolute path used for respawn.
                    if let Some(name) = env::args_os().next() {
                        let raw = alloc_str_val(vm, &name.to_string_lossy())?;
                        set_prop(vm, r_o, "argv0", raw)?;
                    }
                    #[cfg(unix)]
                    set_prop(vm, r_o, "ppid", Value::from_f64(unsafe { libc::getppid() } as f64))?;
                }
                set_prop(vm, r_o, "debug", Value::from_bool(cfg!(debug_assertions)))?;
                let s_home = alloc_str_val(vm, &homedir)?;
                set_prop(vm, r_o, "homedir", s_home)?;
                let s_tmp = alloc_str_val(vm, &tmpdir)?;
                set_prop(vm, r_o, "tmpdir", s_tmp)?;
                let s_eol = alloc_str_val(vm, eol)?;
                set_prop(vm, r_o, "eol", s_eol)?;
                let s_host = alloc_str_val(vm, "localhost")?;
                set_prop(vm, r_o, "hostname", s_host)
            })();
            let out = vm.root_at(r_o);
            vm.pop_roots(r_o);
            set_res?;
            Ok(out)
        }
        OP_HR_TIME_NS => {
            let ns = START_INSTANT.with(|c| {
                c.borrow()
                    .map(|t| t.elapsed().as_nanos() as f64)
                    .unwrap_or(0.0)
            });
            Ok(Value::from_f64(ns))
        }
        OP_TIMER_SCHEDULE => {
            let ms = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0).max(0.0) as u64;
            let repeat = args.get(1).and_then(|v| v.as_bool()).unwrap_or(false);
            let id = EVENT_LOOP.with(|el| el.borrow_mut().schedule_timer(ms, repeat));
            Ok(Value::from_f64(id as f64))
        }
        OP_TIMER_CANCEL => {
            let id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
            EVENT_LOOP.with(|el| el.borrow_mut().cancel_timer(id));
            Ok(Value::UNDEFINED)
        }
        OP_TIMER_SET_REF => {
            let id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
            let refed = args.get(1).and_then(|v| v.as_bool()).unwrap_or(true);
            EVENT_LOOP.with(|el| el.borrow_mut().set_timer_ref(id, refed));
            Ok(Value::UNDEFINED)
        }
        OP_STDIN_START => {
            let allow = EMBEDDED_CONFIG.with(|c| {
                c.borrow().as_ref().is_none_or(|cfg| cfg.allow_stdin)
            });
            if allow {
                EVENT_LOOP.with(|el| el.borrow_mut().start_stdin());
            }
            Ok(Value::UNDEFINED)
        }
        OP_STDIN_SET_REF => {
            let refed = args.first().and_then(|v| v.as_bool()).unwrap_or(true);
            EVENT_LOOP.with(|el| el.borrow_mut().set_stdin_ref(refed));
            Ok(Value::UNDEFINED)
        }
        OP_SPAWN_SYNC => {
            let cmd = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            let cmd_args = read_js_string_array(vm, args.get(1).copied().unwrap_or(Value::UNDEFINED))?;
            let cwd = args
                .get(2)
                .copied()
                .map(|v| to_string_val(vm, v))
                .transpose()?
                .unwrap_or_default();
            let inherit = args.get(3).and_then(|v| v.as_bool()).unwrap_or(false);
            let input_bytes = match args.get(4).copied() {
                Some(v) if !v.is_null() && !v.is_undefined() => Some(extract_bytes(vm, v)?),
                _ => None,
            };
            let env_pairs = match args.get(5).copied() {
                Some(v) if v.is_object() => Some(read_js_string_array(vm, v)?),
                _ => None,
            };

            let mut command = Command::new(&cmd);
            #[cfg(unix)]
            if let Some(arg0) = args.get(6).filter(|v| v.is_string()) {
                use std::os::unix::process::CommandExt;
                command.arg0(to_string_val(vm, *arg0)?);
            }
            command.args(&cmd_args);
            if !cwd.is_empty() {
                command.current_dir(&cwd);
            }
            if let Some(pairs) = env_pairs {
                command.env_clear();
                for pair in pairs.chunks(2) {
                    if pair.len() == 2 {
                        command.env(&pair[0], &pair[1]);
                    }
                }
            }
            if inherit {
                command
                    .stdin(Stdio::inherit())
                    .stdout(Stdio::inherit())
                    .stderr(Stdio::inherit());
            } else {
                command.stdout(Stdio::piped()).stderr(Stdio::piped());
                if input_bytes.is_some() {
                    command.stdin(Stdio::piped());
                } else {
                    command.stdin(Stdio::null());
                }
            }

            let obj = alloc_object_with_proto(vm, vm.roots.intrinsics.object_proto, 5)
                .map_err(|_| throw_io(vm, "OOM"))?;
            let r_o = vm.push_root(Value::from_object(obj));
            let fill_res = (|| -> Result<(), Value> {
                match command.spawn() {
                    Ok(mut child) => {
                        let pid = child.id();
                        let stdout_h = child.stdout.take().map(|mut r| {
                            thread::spawn(move || {
                                let mut buf = Vec::new();
                                r.read_to_end(&mut buf).map(|_| buf)
                            })
                        });
                        let stderr_h = child.stderr.take().map(|mut r| {
                            thread::spawn(move || {
                                let mut buf = Vec::new();
                                r.read_to_end(&mut buf).map(|_| buf)
                            })
                        });
                        let mut io_err: Option<io::Error> = None;
                        if let Some(inp) = input_bytes
                            && let Some(mut stdin) = child.stdin.take()
                        {
                            if let Err(e) = stdin.write_all(&inp)
                                && e.kind() != io::ErrorKind::BrokenPipe
                            {
                                io_err = Some(e);
                            }
                            // Close stdin EOF explicitly before joining readers / waiting.
                            drop(stdin);
                        }
                        let out_bytes = match stdout_h {
                            Some(h) => match h
                                .join()
                                .unwrap_or_else(|_| Err(io::Error::other("stdout reader panicked")))
                            {
                                Ok(b) => b,
                                Err(e) => {
                                    if io_err.is_none() {
                                        io_err = Some(e);
                                    }
                                    Vec::new()
                                }
                            },
                            None => Vec::new(),
                        };
                        let err_bytes = match stderr_h {
                            Some(h) => match h
                                .join()
                                .unwrap_or_else(|_| Err(io::Error::other("stderr reader panicked")))
                            {
                                Ok(b) => b,
                                Err(e) => {
                                    if io_err.is_none() {
                                        io_err = Some(e);
                                    }
                                    Vec::new()
                                }
                            },
                            None => Vec::new(),
                        };
                        match child.wait() {
                            Ok(st) => {
                                let status = if io_err.is_some() {
                                    -1
                                } else {
                                    st.code().unwrap_or(-1)
                                };
                                let v_out = alloc_u8_array(vm, out_bytes)?;
                                set_prop(vm, r_o, "stdout", v_out)?;
                                let v_err = alloc_u8_array(vm, err_bytes)?;
                                set_prop(vm, r_o, "stderr", v_err)?;
                                set_prop(vm, r_o, "pid", Value::from_f64(pid as f64))?;
                                set_prop(vm, r_o, "status", Value::from_f64(status as f64))?;
                                let v_msg = match io_err {
                                    Some(e) => alloc_str_val(vm, &format!("io {cmd}: {e}"))?,
                                    None => Value::UNDEFINED,
                                };
                                set_prop(vm, r_o, "error", v_msg)
                            }
                            Err(e) => {
                                let v_out = alloc_u8_array(vm, out_bytes)?;
                                set_prop(vm, r_o, "stdout", v_out)?;
                                let v_err = alloc_u8_array(vm, err_bytes)?;
                                set_prop(vm, r_o, "stderr", v_err)?;
                                set_prop(vm, r_o, "pid", Value::from_f64(pid as f64))?;
                                set_prop(vm, r_o, "status", Value::from_f64(-1.0))?;
                                let v_msg = alloc_str_val(vm, &format!("wait {cmd}: {e}"))?;
                                set_prop(vm, r_o, "error", v_msg)
                            }
                        }
                    }
                    Err(e) => {
                        let v_out = alloc_u8_array(vm, Vec::new())?;
                        set_prop(vm, r_o, "stdout", v_out)?;
                        let v_err = alloc_u8_array(vm, Vec::new())?;
                        set_prop(vm, r_o, "stderr", v_err)?;
                        set_prop(vm, r_o, "status", Value::from_f64(-1.0))?;
                        let v_msg = alloc_str_val(vm, &format!("spawn {cmd}: {e}"))?;
                        set_prop(vm, r_o, "error", v_msg)
                    }
                }
            })();
            let out = vm.root_at(r_o);
            vm.pop_roots(r_o);
            fill_res?;
            Ok(out)
        }
        OP_SPAWN_ASYNC => {
            let cmd = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            let cmd_args = read_js_string_array(vm, args.get(1).copied().unwrap_or(Value::UNDEFINED))?;
            let cwd = args
                .get(2)
                .copied()
                .map(|v| to_string_val(vm, v))
                .transpose()?
                .unwrap_or_default();
            let inherit = args.get(3).and_then(|v| v.as_bool()).unwrap_or(false);
            let env_pairs = match args.get(4).copied() {
                Some(v) if v.is_object() => Some(read_js_string_array(vm, v)?),
                _ => None,
            };

            let mut command = Command::new(&cmd);
            #[cfg(unix)]
            if let Some(arg0) = args.get(5).filter(|v| v.is_string()) {
                use std::os::unix::process::CommandExt;
                command.arg0(to_string_val(vm, *arg0)?);
            }
            command.args(&cmd_args);
            if !cwd.is_empty() {
                command.current_dir(&cwd);
            }
            if let Some(pairs) = env_pairs {
                command.env_clear();
                for pair in pairs.chunks(2) {
                    if pair.len() == 2 {
                        command.env(&pair[0], &pair[1]);
                    }
                }
            }
            if inherit {
                command
                    .stdin(Stdio::inherit())
                    .stdout(Stdio::inherit())
                    .stderr(Stdio::inherit());
            } else {
                command
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped());
            }

            let (id, tx) = EVENT_LOOP.with(|el| {
                let mut el = el.borrow_mut();
                (el.alloc_child_id(), el.sender())
            });

            let pid = match command.spawn() {
                Ok(mut child) => {
                    let pid = child.id();
                    let stdin = child.stdin.take();
                    let stdout = child.stdout.take();
                    let stderr = child.stderr.take();
                    #[cfg(unix)]
                    let reaped = Arc::new(Mutex::new(false));
                    #[cfg(not(unix))]
                    let child_arc = Arc::new(Mutex::new(Some(child)));
                    EVENT_LOOP.with(|el| {
                        el.borrow_mut().children.insert(
                            id,
                            ChildControl {
                                stdin,
                                #[cfg(unix)]
                                pid,
                                #[cfg(unix)]
                                reaped: reaped.clone(),
                                #[cfg(not(unix))]
                                child: child_arc.clone(),
                            },
                        );
                    });

                    // Drain stdout and stderr concurrently, then wait for child exit.
                    // On Unix, use a single `poll()`+`waitid()` thread per child (3x fewer OS threads).
                    #[cfg(unix)]
                    {
                        use std::os::unix::io::AsRawFd;
                        thread::spawn(move || {
                            let mut out_opt = stdout;
                            let mut err_opt = stderr;
                            let mut buf = [0u8; 4096];
                            let mut receiver_open = true;
                            while out_opt.is_some() || err_opt.is_some() {
                                let mut pfds = [
                                    libc::pollfd {
                                        fd: out_opt.as_ref().map(|r| r.as_raw_fd()).unwrap_or(-1),
                                        events: libc::POLLIN,
                                        revents: 0,
                                    },
                                    libc::pollfd {
                                        fd: err_opt.as_ref().map(|r| r.as_raw_fd()).unwrap_or(-1),
                                        events: libc::POLLIN,
                                        revents: 0,
                                    },
                                ];
                                let rc = unsafe { libc::poll(pfds.as_mut_ptr(), 2, -1) };
                                if rc < 0 {
                                    if io::Error::last_os_error().kind()
                                        == io::ErrorKind::Interrupted
                                    {
                                        continue;
                                    }
                                    break;
                                }
                                if pfds[0].revents != 0
                                    && let Some(ref mut r) = out_opt
                                {
                                    match r.read(&mut buf) {
                                        Ok(0) | Err(_) => {
                                            out_opt = None;
                                        }
                                        Ok(n) => {
                                            if receiver_open
                                                && tx
                                                    .send(HostEvent::ChildStdout(
                                                        id,
                                                        buf[..n].to_vec(),
                                                    ))
                                                    .is_err()
                                            {
                                                receiver_open = false;
                                                out_opt = None;
                                            }
                                        }
                                    }
                                }
                                if pfds[1].revents != 0
                                    && let Some(ref mut r) = err_opt
                                {
                                    match r.read(&mut buf) {
                                        Ok(0) | Err(_) => {
                                            err_opt = None;
                                        }
                                        Ok(n) => {
                                            if receiver_open
                                                && tx
                                                    .send(HostEvent::ChildStderr(
                                                        id,
                                                        buf[..n].to_vec(),
                                                    ))
                                                    .is_err()
                                            {
                                                receiver_open = false;
                                                err_opt = None;
                                            }
                                        }
                                    }
                                }
                            }
                            // Wait WITHOUT reaping (`WNOWAIT`) and WITHOUT holding any lock so
                            // `OP_CHILD_KILL` can signal immediately while PID reuse stays blocked.
                            loop {
                                let mut si: libc::siginfo_t = unsafe { std::mem::zeroed() };
                                let rc = unsafe {
                                    libc::waitid(
                                        libc::P_PID,
                                        pid as libc::id_t,
                                        &mut si,
                                        libc::WEXITED | libc::WNOWAIT,
                                    )
                                };
                                if rc == 0 {
                                    break;
                                }
                                if io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                                    break;
                                }
                            }
                            let mut guard = reaped.lock().unwrap();
                            *guard = true;
                            let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
                            let _ = tx.send(HostEvent::ChildExit(id, code));
                        });
                    }
                    #[cfg(not(unix))]
                    {
                        let t_out = stdout.map(|mut r| {
                            let tx = tx.clone();
                            thread::spawn(move || {
                                let mut buf = [0u8; 4096];
                                while let Ok(n) = r.read(&mut buf) {
                                    if n == 0 {
                                        break;
                                    }
                                    if tx.send(HostEvent::ChildStdout(id, buf[..n].to_vec())).is_err() {
                                        break;
                                    }
                                }
                            })
                        });
                        let t_err = stderr.map(|mut r| {
                            let tx = tx.clone();
                            thread::spawn(move || {
                                let mut buf = [0u8; 4096];
                                while let Ok(n) = r.read(&mut buf) {
                                    if n == 0 {
                                        break;
                                    }
                                    if tx.send(HostEvent::ChildStderr(id, buf[..n].to_vec())).is_err() {
                                        break;
                                    }
                                }
                            })
                        });
                        thread::spawn(move || {
                            if let Some(h) = t_out {
                                let _ = h.join();
                            }
                            if let Some(h) = t_err {
                                let _ = h.join();
                            }
                            let code = child_arc
                                .lock()
                                .unwrap()
                                .as_mut()
                                .and_then(|c| c.wait().ok())
                                .and_then(|s| s.code())
                                .unwrap_or(-1);
                            let _ = tx.send(HostEvent::ChildExit(id, code));
                        });
                    }
                    pid
                }
                Err(e) => {
                    let _ = tx.send(HostEvent::ChildError(id, format!("spawn {cmd}: {e}")));
                    0
                }
            };

            let obj = alloc_object_with_proto(vm, vm.roots.intrinsics.object_proto, 2)
                .map_err(|_| throw_io(vm, "OOM"))?;
            let r_o = vm.push_root(Value::from_object(obj));
            let set_res = (|| -> Result<(), Value> {
                set_prop(vm, r_o, "id", Value::from_f64(id as f64))?;
                set_prop(vm, r_o, "pid", Value::from_f64(pid as f64))
            })();
            let out = vm.root_at(r_o);
            vm.pop_roots(r_o);
            set_res?;
            Ok(out)
        }
        OP_CHILD_STDIN_WRITE => {
            let id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
            let bytes = extract_bytes(vm, args.get(1).copied().unwrap_or(Value::UNDEFINED))?;
            EVENT_LOOP.with(|el| {
                if let Some(ctrl) = el.borrow_mut().children.get_mut(&id)
                    && let Some(ref mut stdin) = ctrl.stdin
                {
                    let _ = stdin.write_all(&bytes);
                    let _ = stdin.flush();
                }
            });
            Ok(Value::TRUE)
        }
        OP_CHILD_STDIN_END => {
            let id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
            EVENT_LOOP.with(|el| {
                if let Some(ctrl) = el.borrow_mut().children.get_mut(&id) {
                    ctrl.stdin = None;
                }
            });
            Ok(Value::UNDEFINED)
        }
        OP_CHILD_KILL => {
            let id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
            let killed = EVENT_LOOP.with(|el| {
                if let Some(ctrl) = el.borrow().children.get(&id) {
                    #[cfg(unix)]
                    {
                        let guard = ctrl.reaped.lock().unwrap();
                        if !*guard {
                            return unsafe { libc::kill(ctrl.pid as libc::pid_t, libc::SIGKILL) }
                                == 0;
                        }
                    }
                    #[cfg(not(unix))]
                    {
                        if let Some(ref mut ch) = *ctrl.child.lock().unwrap() {
                            return ch.kill().is_ok();
                        }
                    }
                }
                false
            });
            Ok(Value::from_bool(killed))
        }
        OP_SIGNAL_WATCH => {
            let allow = EMBEDDED_CONFIG.with(|c| {
                c.borrow()
                    .as_ref()
                    .is_none_or(|cfg| cfg.install_signal_bridge)
            });
            if allow {
                let sig = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
                let active = args.get(1).and_then(|v| v.as_bool()).unwrap_or(false);
                EVENT_LOOP.with(|el| el.borrow_mut().set_signal_watch(&sig, active));
            }
            Ok(Value::UNDEFINED)
        }
        OP_STDIN_SET_RAW_MODE => {
            let allow = EMBEDDED_CONFIG.with(|c| {
                c.borrow().as_ref().is_none_or(|cfg| cfg.allow_raw_mode)
            });
            if !allow {
                return Ok(Value::FALSE);
            }
            let raw = args.first().and_then(|v| v.as_bool()).unwrap_or(false);
            #[cfg(unix)]
            {
                if io::stdin().is_terminal() {
                    let mut guard = SAVED_TERMIOS.lock().unwrap();
                    if raw {
                        if guard.is_none() {
                            let mut orig: libc::termios = unsafe { std::mem::zeroed() };
                            if unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut orig) } == 0 {
                                *guard = Some(orig);
                            }
                        }
                        if let Some(orig) = *guard {
                            let mut mode = orig;
                            unsafe {
                                libc::cfmakeraw(&mut mode);
                                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &mode);
                            }
                        }
                    } else if let Some(orig) = guard.take() {
                        unsafe {
                            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &orig);
                        }
                    }
                }
            }
            #[cfg(not(unix))]
            let _ = raw;
            Ok(Value::from_bool(raw))
        }
        OP_TUI_INVALIDATE => {
            let src = match args.first().copied() {
                Some(v) if !v.is_undefined() && !v.is_null() => Some(to_string_val(vm, v)?),
                _ => None,
            };
            let hook = EMBEDDED_CONFIG.with(|c| {
                c.borrow()
                    .as_ref()
                    .and_then(|cfg| cfg.on_invalidate.clone())
            });
            if let Some(hook) = hook {
                hook(src.as_deref());
            }
            Ok(Value::UNDEFINED)
        }
        _ => Ok(Value::UNDEFINED),
    }
}
