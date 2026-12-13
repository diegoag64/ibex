//! Tier 1 OS filesystem host operations with faithful Node `err.code` (`LLP 0019`).

use super::{
    CliHostHandle, EMBEDDED_CONFIG, EMBEDDED_VFS, EVENT_LOOP, alloc_str_array, alloc_str_val,
    alloc_u8_array,
    event_loop::HostEvent,
    extract_bytes,
    fs_io::{Completion, Descriptor, Entry, FileOp, Operation, Output, Request},
    set_prop, throw_errno, throw_io,
};
use ibex_heap::ElementsKind;
use ibex_value::Value;
use ibex_vm::array::{alloc_array, array_push};
use ibex_vm::coerce::to_string_val;
use ibex_vm::object::{alloc_object_with_proto, put_own_prop_unchecked};
use ibex_vm::{Vm, VmError};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::sync::{
    Arc, Mutex, OnceLock,
    mpsc::{self, Sender},
};
use std::time::UNIX_EPOCH;

pub const OP_FS_READ_FILE: u16 = 10;
pub const OP_FS_WRITE_FILE: u16 = 11;
pub const OP_FS_APPEND_FILE: u16 = 12;
pub const OP_FS_EXISTS: u16 = 13;
pub const OP_FS_STAT: u16 = 14;
pub const OP_FS_READDIR: u16 = 15;
pub const OP_FS_MKDIR: u16 = 16;
pub const OP_FS_RM: u16 = 17;
pub const OP_FS_REALPATH: u16 = 18;
pub const OP_FS_RENAME: u16 = 19;
pub const OP_FS_COPY_FILE: u16 = 20;
pub const OP_FS_ACCESS: u16 = 21;
pub const OP_FS_MKDTEMP: u16 = 25;
pub const OP_FS_CHMOD: u16 = 26;
pub const OP_FS_SYMLINK: u16 = 27;
pub const OP_FS_READLINK: u16 = 28;
pub const OP_FS_OPEN: u16 = 40;
pub const OP_FS_READ_FD: u16 = 41;
pub const OP_FS_WRITE_FD: u16 = 42;
pub const OP_FS_CLOSE_FD: u16 = 43;
pub const OP_FS_FSTAT: u16 = 44;
pub const OP_FS_READ_FILE_UTF8: u16 = 47;

pub const OP_FS_ASYNC: u16 = 108;
const UNLINK: u16 = 109;
const RMDIR: u16 = 110;
const LINK: u16 = 111;
const FSYNC: u16 = 112;
const FDATASYNC: u16 = 113;
const FCHMOD: u16 = 114;
const TRUNCATE: u16 = 115;
const FTRUNCATE: u16 = 116;

pub(super) const OPS: &[(&str, u16)] = &[
    ("fsReadFile", OP_FS_READ_FILE),
    ("fsReadFileUtf8", OP_FS_READ_FILE_UTF8),
    ("fsWriteFile", OP_FS_WRITE_FILE),
    ("fsAppendFile", OP_FS_APPEND_FILE),
    ("fsExists", OP_FS_EXISTS),
    ("fsStat", OP_FS_STAT),
    ("fsReaddir", OP_FS_READDIR),
    ("fsMkdir", OP_FS_MKDIR),
    ("fsMkdtemp", OP_FS_MKDTEMP),
    ("fsRm", OP_FS_RM),
    ("fsRealpath", OP_FS_REALPATH),
    ("fsRename", OP_FS_RENAME),
    ("fsCopyFile", OP_FS_COPY_FILE),
    ("fsAccess", OP_FS_ACCESS),
    ("fsChmod", OP_FS_CHMOD),
    ("fsSymlink", OP_FS_SYMLINK),
    ("fsReadlink", OP_FS_READLINK),
    ("fsOpen", OP_FS_OPEN),
    ("fsReadFd", OP_FS_READ_FD),
    ("fsWriteFd", OP_FS_WRITE_FD),
    ("fsCloseFd", OP_FS_CLOSE_FD),
    ("fsFstat", OP_FS_FSTAT),
    ("fsUnlink", UNLINK),
    ("fsRmdir", RMDIR),
    ("fsLink", LINK),
    ("fsFsync", FSYNC),
    ("fsFdatasync", FDATASYNC),
    ("fsFchmod", FCHMOD),
    ("fsTruncate", TRUNCATE),
    ("fsFtruncate", FTRUNCATE),
];

thread_local! {
    static FD_TABLE: RefCell<(i32, HashMap<i32, Arc<Descriptor>>)> = RefCell::new((10, HashMap::new()));
}

pub fn reset_fd_table() {
    FD_TABLE.with(|t| {
        let mut t = t.borrow_mut();
        t.0 = 10;
        t.1.clear();
    });
}

fn stat_value(vm: &mut Vm, meta: &fs::Metadata) -> Result<Value, Value> {
    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0);
    #[cfg(unix)]
    let mode = {
        use std::os::unix::fs::MetadataExt;
        meta.mode() as f64
    };
    #[cfg(not(unix))]
    let mode = if meta.is_dir() {
        0o40755 as f64
    } else {
        0o100644 as f64
    };

    let obj = alloc_object_with_proto(vm, vm.roots.intrinsics.object_proto, 8)
        .map_err(|_| throw_io(vm, "OOM"))?;
    let r_o = vm.push_root(Value::from_object(obj));
    let set_res = (|| -> Result<(), Value> {
        set_prop(vm, r_o, "size", Value::from_f64(meta.len() as f64))?;
        set_prop(vm, r_o, "mode", Value::from_f64(mode))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            for (name, value) in [
                ("dev", meta.dev() as f64),
                ("ino", meta.ino() as f64),
                ("rdev", meta.rdev() as f64),
                ("nlink", meta.nlink() as f64),
                ("blocks", meta.blocks() as f64),
                ("blksize", meta.blksize() as f64),
                (
                    "ctimeMs",
                    meta.ctime() as f64 * 1000.0 + meta.ctime_nsec() as f64 / 1e6,
                ),
                (
                    "atimeMs",
                    meta.atime() as f64 * 1000.0 + meta.atime_nsec() as f64 / 1e6,
                ),
                (
                    "birthtimeMs",
                    meta.created()
                        .ok()
                        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                        .map_or(0., |time| time.as_secs_f64() * 1000.0),
                ),
            ] {
                set_prop(vm, r_o, name, Value::from_f64(value))?;
            }
            set_prop(vm, r_o, "uid", Value::from_f64(meta.uid() as f64))?;
            set_prop(vm, r_o, "gid", Value::from_f64(meta.gid() as f64))?;
        }
        set_prop(vm, r_o, "mtimeMs", Value::from_f64(mtime_ms))?;
        set_prop(vm, r_o, "isFile", Value::from_bool(meta.is_file()))?;
        set_prop(vm, r_o, "isDirectory", Value::from_bool(meta.is_dir()))?;
        set_prop(
            vm,
            r_o,
            "isSymlink",
            Value::from_bool(meta.file_type().is_symlink()),
        )
    })();
    let out = vm.root_at(r_o);
    vm.pop_roots(r_o);
    set_res?;
    Ok(out)
}

fn dir_values(
    vm: &mut Vm,
    entries: Vec<Entry>,
    with_types: bool,
    proto: Option<Value>,
) -> Result<Value, Value> {
    if !with_types {
        let names: Vec<String> = entries.into_iter().map(|e| e.0).collect();
        return alloc_str_array(vm, &names);
    }
    let a_name = vm.roots.atoms.intern("name");
    let a_parent = vm.roots.atoms.intern("parentPath");
    let a_path = vm.roots.atoms.intern("path");
    let a_is_f = vm.roots.atoms.intern("_f");
    let a_is_d = vm.roots.atoms.intern("_d");
    let a_is_s = vm.roots.atoms.intern("_s");
    let proto = proto
        .filter(|v| v.is_object())
        .and_then(|v| v.as_ptr())
        .unwrap_or(vm.roots.intrinsics.object_proto);
    let r_proto = vm.push_root(Value::from_object(proto));
    let arr = alloc_array(vm, entries.len(), ElementsKind::PackedValues).map_err(|_| {
        vm.pop_roots(r_proto);
        throw_io(vm, "OOM")
    })?;
    let r_arr = vm.push_root(Value::from_object(arr));
    let r_par = vm.push_root(Value::UNDEFINED);
    let mut last_par_str = String::new();
    let mut has_par = false;
    for (name, parent, is_f, is_d, is_s) in entries {
        if !has_par || parent != last_par_str {
            let vp = alloc_str_val(vm, &parent).inspect_err(|_| vm.pop_roots(r_proto))?;
            vm.set_root(r_par, vp);
            last_par_str = parent;
            has_par = true;
        }
        let p_cur = vm.root_at(r_proto).as_ptr().unwrap();
        let obj = alloc_object_with_proto(vm, p_cur, 6).map_err(|_| {
            vm.pop_roots(r_proto);
            throw_io(vm, "OOM")
        })?;
        let r_o = vm.push_root(Value::from_object(obj));
        let v_name = alloc_str_val(vm, &name).inspect_err(|_| vm.pop_roots(r_proto))?;
        let o_ptr = vm.root_at(r_o).as_ptr().unwrap();
        put_own_prop_unchecked(vm, o_ptr, a_name, v_name).map_err(|_| {
            vm.pop_roots(r_proto);
            throw_io(vm, "OOM")
        })?;
        let v_par = vm.root_at(r_par);
        let o_ptr = vm.root_at(r_o).as_ptr().unwrap();
        put_own_prop_unchecked(vm, o_ptr, a_parent, v_par).map_err(|_| {
            vm.pop_roots(r_proto);
            throw_io(vm, "OOM")
        })?;
        let v_par = vm.root_at(r_par);
        let o_ptr = vm.root_at(r_o).as_ptr().unwrap();
        put_own_prop_unchecked(vm, o_ptr, a_path, v_par).map_err(|_| {
            vm.pop_roots(r_proto);
            throw_io(vm, "OOM")
        })?;
        let o_ptr = vm.root_at(r_o).as_ptr().unwrap();
        put_own_prop_unchecked(vm, o_ptr, a_is_f, Value::from_bool(is_f)).map_err(|_| {
            vm.pop_roots(r_proto);
            throw_io(vm, "OOM")
        })?;
        let o_ptr = vm.root_at(r_o).as_ptr().unwrap();
        put_own_prop_unchecked(vm, o_ptr, a_is_d, Value::from_bool(is_d)).map_err(|_| {
            vm.pop_roots(r_proto);
            throw_io(vm, "OOM")
        })?;
        let o_ptr = vm.root_at(r_o).as_ptr().unwrap();
        put_own_prop_unchecked(vm, o_ptr, a_is_s, Value::from_bool(is_s)).map_err(|_| {
            vm.pop_roots(r_proto);
            throw_io(vm, "OOM")
        })?;
        let o_val = vm.root_at(r_o);
        vm.pop_roots(r_o);
        let arr_ptr = vm.root_at(r_arr).as_ptr().unwrap();
        array_push(vm, arr_ptr, o_val).map_err(|_| {
            vm.pop_roots(r_proto);
            throw_io(vm, "OOM")
        })?;
    }
    let out = vm.root_at(r_arr);
    vm.pop_roots(r_proto);
    Ok(out)
}

fn asset_stat(vm: &mut Vm, size: u64, is_dir: bool) -> Result<Value, Value> {
    let obj = alloc_object_with_proto(vm, vm.roots.intrinsics.object_proto, 8)
        .map_err(|_| throw_io(vm, "OOM"))?;
    let r_o = vm.push_root(Value::from_object(obj));
    let set_res = (|| -> Result<(), Value> {
        set_prop(vm, r_o, "size", Value::from_f64(size as f64))?;
        set_prop(
            vm,
            r_o,
            "mode",
            Value::from_f64(if is_dir {
                0o40555 as f64
            } else {
                0o100444 as f64
            }),
        )?;
        set_prop(vm, r_o, "mtimeMs", Value::from_f64(0.0))?;
        set_prop(vm, r_o, "isFile", Value::from_bool(!is_dir))?;
        set_prop(vm, r_o, "isDirectory", Value::from_bool(is_dir))?;
        set_prop(vm, r_o, "isSymlink", Value::FALSE)
    })();
    let out = vm.root_at(r_o);
    vm.pop_roots(r_o);
    set_res?;
    Ok(out)
}

pub(super) fn has_open_files() -> bool {
    FD_TABLE.with(|table| !table.borrow().1.is_empty())
}

fn descriptor(id: i32, op: FileOp) -> Operation {
    // Take an owned reference at submission, before close can remove this number.
    let file = FD_TABLE.with(|table| {
        if matches!(op, FileOp::Close) {
            table.borrow_mut().1.remove(&id)
        } else {
            table.borrow().1.get(&id).cloned()
        }
    });
    Operation::Descriptor(file, op)
}

fn prepare(vm: &mut Vm, args: &[Value], op: u16) -> Result<Request, Value> {
    let arg = |i: usize| args.get(i).copied().unwrap_or(Value::UNDEFINED);
    let flag = |i| arg(i).as_bool().unwrap_or(false);
    let int = |i, fallback: i32| arg(i).as_f64().map_or(fallback, |n| n as i32);
    let pos = |vm: &mut Vm| match arg(2).as_f64() {
        Some(n) if !n.is_finite() || n < 0.0 => Err(throw_io(vm, "Invalid file position")),
        Some(n) => Ok(Some(n as u64)),
        None => Ok(None),
    };
    let fd = int(0, -1);
    let text = op == OP_FS_READ_FILE_UTF8;
    let (syscall, action) = match op {
        OP_FS_OPEN => ("open", Operation::Open(int(1, 0), int(2, 0o666) as u32)),
        OP_FS_CLOSE_FD => ("close", descriptor(fd, FileOp::Close)),
        OP_FS_FSTAT => ("fstat", descriptor(fd, FileOp::Stat)),
        OP_FS_READ_FD => {
            let size = arg(1).as_f64().unwrap_or(0.0);
            if !(0.0..=67108864.0).contains(&size) {
                return Err(throw_io(vm, "fs.read: length out of range (0..=64 MiB)"));
            }
            (
                "read",
                descriptor(fd, FileOp::Read(size as usize, pos(vm)?)),
            )
        }
        OP_FS_WRITE_FD => (
            "write",
            descriptor(fd, FileOp::Write(extract_bytes(vm, arg(1))?, pos(vm)?)),
        ),
        FSYNC | FDATASYNC => (
            if op == FSYNC { "fsync" } else { "fdatasync" },
            descriptor(fd, FileOp::Sync(op == FDATASYNC)),
        ),
        FCHMOD => ("fchmod", descriptor(fd, FileOp::Chmod(int(1, 0) as u32))),
        FTRUNCATE => (
            "ftruncate",
            descriptor(fd, FileOp::Truncate(arg(1).as_f64().unwrap_or(0.0) as u64)),
        ),
        TRUNCATE => (
            "truncate",
            Operation::Truncate(arg(1).as_f64().unwrap_or(0.0) as u64),
        ),
        OP_FS_READ_FILE | OP_FS_READ_FILE_UTF8 if fd == 0 => {
            let allowed =
                EMBEDDED_CONFIG.with(|c| c.borrow().as_ref().is_none_or(|cfg| cfg.allow_stdin));
            ("read", Operation::ReadStdin(allowed))
        }
        OP_FS_READ_FILE | OP_FS_READ_FILE_UTF8 if arg(0).as_f64().is_some() => {
            ("read", descriptor(fd, FileOp::ReadAll(text)))
        }
        OP_FS_READ_FILE | OP_FS_READ_FILE_UTF8 => {
            ("open", Operation::ReadFile(text, int(1, libc::O_RDONLY)))
        }
        OP_FS_WRITE_FILE | OP_FS_APPEND_FILE => {
            let bytes = extract_bytes(vm, arg(1))?;
            if arg(0).as_f64().is_some() {
                ("write", descriptor(fd, FileOp::WriteAll(bytes, flag(4))))
            } else {
                let default = libc::O_WRONLY
                    | libc::O_CREAT
                    | if op == OP_FS_WRITE_FILE {
                        libc::O_TRUNC
                    } else {
                        libc::O_APPEND
                    };
                (
                    "open",
                    Operation::WriteFile(bytes, int(2, default), int(3, 0o666) as u32, flag(4)),
                )
            }
        }
        OP_FS_STAT => (
            if flag(1) { "lstat" } else { "stat" },
            Operation::Stat(flag(1)),
        ),
        OP_FS_READDIR => ("scandir", Operation::ReadDir(flag(1), flag(2))),
        OP_FS_EXISTS => ("access", Operation::Exists),
        OP_FS_ACCESS => ("access", Operation::Access(int(1, 0))),
        OP_FS_MKDIR => ("mkdir", Operation::Mkdir(flag(1), int(2, 0o777) as u32)),
        OP_FS_MKDTEMP => ("mkdtemp", Operation::Mkdtemp),
        OP_FS_RM => ("rm", Operation::Remove(flag(1), flag(2))),
        UNLINK => ("unlink", Operation::Unlink),
        RMDIR => ("rmdir", Operation::Rmdir),
        OP_FS_RENAME => ("rename", Operation::Rename),
        OP_FS_REALPATH => ("realpath", Operation::Realpath),
        OP_FS_COPY_FILE => ("copyfile", Operation::Copy(int(2, 0) & 1 != 0)),
        OP_FS_CHMOD => ("chmod", Operation::Chmod(int(1, 0o644) as u32)),
        OP_FS_READLINK => ("readlink", Operation::Readlink),
        LINK => ("link", Operation::Link),
        OP_FS_SYMLINK => ("symlink", Operation::Symlink),
        _ => return Err(throw_io(vm, "Invalid filesystem operation")),
    };
    let path = if matches!(action, Operation::Descriptor(..) | Operation::ReadStdin(_)) {
        None
    } else {
        Some(to_string_val(vm, arg(0))?)
    };
    let dest = if matches!(
        action,
        Operation::Rename | Operation::Copy(_) | Operation::Link | Operation::Symlink
    ) {
        Some(to_string_val(vm, arg(1))?)
    } else {
        None
    };
    Ok(Request {
        op: action,
        path,
        dest,
        syscall,
        vfs: EMBEDDED_VFS.with(|v| Arc::clone(&v.borrow())),
    })
}

fn finish(vm: &mut Vm, result: Completion, proto: Option<Value>) -> Result<Value, Value> {
    let output = result.map_err(|f| {
        let err = throw_errno(vm, &f.error, f.syscall, f.path.as_deref());
        if let Some(dest) = f.dest {
            let root = vm.push_root(err);
            if let Ok(d) = alloc_str_val(vm, &dest) {
                let _ = set_prop(vm, root, "dest", d);
            }
            let err = vm.root_at(root);
            vm.pop_roots(root);
            err
        } else {
            err
        }
    })?;
    match output {
        Output::Done => Ok(Value::UNDEFINED),
        Output::Count(n) => Ok(Value::from_f64(n as f64)),
        Output::Exists(exists) => Ok(Value::from_bool(exists)),
        Output::File(file) => {
            let id = FD_TABLE.with(|table| {
                let mut table = table.borrow_mut();
                let id = table.0;
                table.0 += 1;
                table.1.insert(id, Arc::new(file));
                id
            });
            Ok(Value::from_f64(id as f64))
        }
        Output::Stat(meta) => stat_value(vm, &meta),
        Output::AssetStat(size, dir) => asset_stat(vm, size, dir),
        Output::Entries(entries, types) => dir_values(vm, entries, types, proto),
        Output::Path(s) => alloc_str_val(vm, &s),
        Output::Bytes(bytes, false) => alloc_u8_array(vm, bytes),
        Output::Bytes(bytes, true) if bytes.is_ascii() => vm
            .alloc_ascii_owned(bytes)
            .map(Value::from_string)
            .map_err(|_| throw_io(vm, "Out of memory allocating string")),
        Output::Bytes(bytes, true) => alloc_str_val(vm, &String::from_utf8_lossy(&bytes)),
    }
}

// @ref LLP 0019.003#41-file-io — a blocking syscall never owns the receiver lock.
// The reply channel belongs to the submitting loop, even if the host is reset.
struct Job {
    id: u64,
    reply: Sender<HostEvent>,
    request: Request,
}

fn start_pool() -> io::Result<Sender<Job>> {
    let (tx, rx) = mpsc::channel::<Job>();
    let rx = Arc::new(Mutex::new(rx));
    for _ in 0..4 {
        let rx = Arc::clone(&rx);
        std::thread::Builder::new()
            .name("ibex-fs".into())
            .spawn(move || {
                loop {
                    let job = rx.lock().unwrap().recv();
                    let Ok(job) = job else { break };
                    let result = job.request.run();
                    let _ = job
                        .reply
                        .send(HostEvent::Fs(Box::new(FsEvent { id: job.id, result })));
                }
            })?;
    }
    Ok(tx)
}

pub fn dispatch_fs(vm: &mut Vm, args: &[Value], op: u16) -> Result<Value, Value> {
    if op != OP_FS_ASYNC {
        let request = prepare(vm, args, op)?;
        return finish(vm, request.run(), args.get(3).copied());
    }
    static POOL: OnceLock<io::Result<Sender<Job>>> = OnceLock::new();
    let tx = POOL
        .get_or_init(start_pool)
        .as_ref()
        .map_err(|e| throw_io(vm, &e.to_string()))?;
    let [name, id, args @ ..] = args else {
        return Err(throw_io(vm, "Invalid file request"));
    };
    let name = to_string_val(vm, *name)?;
    let Some(&(_, op)) = OPS.iter().find(|(key, _)| *key == name) else {
        return Err(throw_io(vm, "Unknown file operation"));
    };
    let request = prepare(vm, args, op)?;
    let id = id.as_f64().unwrap_or(0.0) as u64;
    let reply = EVENT_LOOP.with(|el| el.borrow().sender());
    tx.send(Job { id, reply, request })
        .map_err(|_| throw_io(vm, "Filesystem worker stopped"))?;
    EVENT_LOOP.with(|el| el.borrow_mut().pending_fs += 1);
    Ok(Value::UNDEFINED)
}

pub struct FsEvent {
    id: u64,
    result: Completion,
}

pub(super) fn deliver(
    host: &CliHostHandle,
    vm: &mut Vm,
    FsEvent { id, result }: FsEvent,
) -> Result<(), VmError> {
    EVENT_LOOP.with(|el| el.borrow_mut().pending_fs -= 1);
    let (err, value) = match finish(vm, result, None) {
        Ok(value) => (Value::NULL, value),
        Err(err) => (err, Value::UNDEFINED),
    };
    host.call_hook(vm, "onFs", &[Value::from_f64(id as f64), err, value])
}
