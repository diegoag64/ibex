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
use std::sync::Arc;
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
const FTRUNCATE: u16 = 116;
pub(super) const CHOWN: u16 = 139;
pub(super) const LCHOWN: u16 = 140;
pub(super) const FCHOWN: u16 = 141;
pub(super) const UTIMES: u16 = 143;
pub(super) const LUTIMES: u16 = 144;
pub(super) const FUTIMES: u16 = 145;
pub(super) const STATFS: u16 = 146;

pub(super) const OPS: &[(&str, u16)] = &[
    ("fsReadFile", OP_FS_READ_FILE),
    ("fsReadFileUtf8", OP_FS_READ_FILE_UTF8),
    ("fsWriteFile", OP_FS_WRITE_FILE),
    ("fsAppendFile", OP_FS_APPEND_FILE),
    ("fsExists", OP_FS_EXISTS),
    ("fsStat", OP_FS_STAT),
    ("fsStatfs", STATFS),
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
    ("fsChown", CHOWN),
    ("fsLchown", LCHOWN),
    ("fsFchown", FCHOWN),
    ("fsUtimes", UTIMES),
    ("fsLutimes", LUTIMES),
    ("fsFutimes", FUTIMES),
    ("fsFtruncate", FTRUNCATE),
];

thread_local! {
    static FD_TABLE: RefCell<(i32, HashMap<i32, Arc<Descriptor>>)> = RefCell::new((10, HashMap::new()));
    #[cfg(unix)]
    static INHERITED_FILES: RefCell<Vec<(i32, fs::File)>> = const { RefCell::new(Vec::new()) };
}

// @ref LLP 0019.003#44-child-processes — reserve the descriptor numbers
// passed through exec. Never interpret a JS number as a live runtime fd.
// SAFETY: called once by the CLI before opening files or starting threads.
// Non-CLOEXEC descriptors above stderr, except IPC, belong to the CLI.
#[cfg(unix)]
pub(super) unsafe fn capture_files(ipc: Option<i32>) -> io::Result<()> {
    use std::os::fd::FromRawFd;
    let Ok(entries) = fs::read_dir("/dev/fd").or_else(|_| fs::read_dir("/proc/self/fd")) else {
        return Ok(());
    };
    let numbers: Vec<i32> = entries
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .collect();
    for fd in numbers {
        if fd < 3 || Some(fd) == ipc || unsafe { libc::fcntl(fd, libc::F_GETFD) } != 0 {
            continue;
        }
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let file = unsafe { fs::File::from_raw_fd(fd) };
        INHERITED_FILES.with_borrow_mut(|v| v.push((fd, file)));
    }
    Ok(())
}

pub fn reset_fd_table() {
    FD_TABLE.with(|t| {
        let mut t = t.borrow_mut();
        t.0 = 10;
        t.1.clear();
        #[cfg(unix)]
        if !crate::capabilities::restricted() && EMBEDDED_CONFIG.with_borrow(Option::is_none) {
            INHERITED_FILES.with_borrow_mut(|files| {
                for (fd, file) in files.drain(..) {
                    t.1.insert(fd, Arc::new(Descriptor::Disk(file)));
                }
            });
        }
    });
}

// @ref LLP 0019.003#41-file-io — process.channel.fd is a public
// descriptor. Keep a second reference while an IPC reader or listener
// owns a socket. Another adoption must not detach it from its driver.
#[cfg(unix)]
pub(super) struct SocketFile {
    pub(super) id: i32,
    file: Arc<Descriptor>,
}

fn next_fd(table: &mut (i32, HashMap<i32, Arc<Descriptor>>)) -> i32 {
    while table.1.contains_key(&table.0) {
        table.0 += 1;
    }
    let id = table.0;
    table.0 += 1;
    id
}

#[cfg(unix)]
impl SocketFile {
    // @ref LLP 0019.003#51-duplex-tcp — validate before taking ownership.
    // Keep the original visible to fstat and explicit child stdio until close.
    // A failed adoption leaves files and in-flight reads alone.
    #[cfg(feature = "net")]
    pub(super) fn claim_stream(
        id: i32,
        backlog: Option<i32>,
    ) -> io::Result<(socket2::Socket, Self)> {
        let invalid = || io::Error::from_raw_os_error(libc::EINVAL);
        FD_TABLE.with_borrow(|table| {
            let file = table.1.get(&id).ok_or_else(invalid)?;
            let Descriptor::Disk(source) = &**file else {
                return Err(invalid());
            };
            let socket = socket2::SockRef::from(source);
            if Arc::strong_count(file) != 1 || socket.r#type().ok() != Some(socket2::Type::STREAM) {
                return Err(invalid());
            }
            let stream = socket.try_clone()?;
            if let Some(backlog) = backlog {
                let local = stream.local_addr()?;
                if !(local.as_socket().is_some_and(|a| a.port() != 0) || local.as_pathname().is_some())
                    || stream.peer_addr().is_ok()
                {
                    return Err(invalid());
                }
                stream.listen(backlog)?;
            } else {
                let peer = stream.peer_addr()?;
                if !peer.is_unix() && peer.as_socket().is_none() {
                    return Err(invalid());
                }
            }
            stream.set_nonblocking(true)?;
            Ok((
                stream,
                Self {
                    id,
                    file: file.clone(),
                },
            ))
        })
    }

    pub(super) fn attach(
        inherited: Option<i32>,
        socket: &std::os::unix::net::UnixStream,
    ) -> io::Result<Self> {
        use std::os::fd::AsFd;
        let file = Arc::new(Descriptor::Disk(socket.as_fd().try_clone_to_owned()?.into()));
        FD_TABLE.with_borrow_mut(|table| {
            let id = inherited.unwrap_or_else(|| next_fd(table));
            let std::collections::hash_map::Entry::Vacant(slot) = table.1.entry(id) else {
                return Err(io::ErrorKind::AlreadyExists.into());
            };
            slot.insert(file.clone());
            Ok(Self { id, file })
        })
    }
}

#[cfg(unix)]
impl Drop for SocketFile {
    fn drop(&mut self) {
        // The file table can already be gone during thread teardown.
        let _ = FD_TABLE.try_with(|table| {
            let mut table = table.borrow_mut();
            if table.1.get(&self.id).is_some_and(|d| Arc::ptr_eq(d, &self.file)) {
                table.1.remove(&self.id);
            }
        });
    }
}

#[cfg(unix)]
pub(super) fn child_fd(id: i32) -> io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::AsFd;
    match id {
        0 => io::stdin().as_fd().try_clone_to_owned(),
        1 => io::stdout().as_fd().try_clone_to_owned(),
        2 => io::stderr().as_fd().try_clone_to_owned(),
        _ => FD_TABLE.with_borrow(|table| match table.1.get(&id).map(Arc::as_ref) {
            Some(Descriptor::Disk(file)) => file.as_fd().try_clone_to_owned(),
            _ => Err(io::Error::from_raw_os_error(libc::EBADF)),
        }),
    }
}

fn stat_fields<'a>(
    vm: &mut Vm,
    root: usize,
    fields: impl IntoIterator<Item = (&'a str, u64)>,
    big: bool,
) -> Result<(), Value> {
    use ibex_vm::bigint::{BigIntVal, alloc_bigint};
    for (key, n) in fields {
        let val = if big {
            alloc_bigint(vm, &BigIntVal::from_u64(n)).map_err(|_| throw_io(vm, "OOM"))?
        } else {
            Value::from_f64(n as f64)
        };
        set_prop(vm, root, key, val)?;
    }
    Ok(())
}

// @ref LLP 0019.003#41-file-io — preserve inode numbers and nanosecond
// fractions before any conversion to a JavaScript Number.
fn stat_value(
    vm: &mut Vm,
    meta: &fs::Metadata,
    big: bool,
    proto: Option<Value>,
) -> Result<Value, Value> {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    #[cfg(unix)]
    let fields = [
        ("dev", meta.dev()),
        ("mode", u64::from(meta.mode())),
        ("nlink", meta.nlink()),
        ("uid", u64::from(meta.uid())),
        ("gid", u64::from(meta.gid())),
        ("rdev", meta.rdev()),
        ("blksize", meta.blksize()),
        ("ino", meta.ino()),
        ("size", meta.len()),
        ("blocks", meta.blocks()),
    ];
    #[cfg(not(unix))]
    let fields = [
        ("size", meta.len()),
        // @ref LLP 0019#4-compatibility-scope--explicit-non-goals — Windows mode bits
        ("mode", if meta.is_symlink() {
            0o120000
        } else if meta.is_dir() {
            0o040000
        } else {
            0o100000
        } | if meta.permissions().readonly() { 0o444 } else { 0o666 }),
    ];
    let time = |value: io::Result<std::time::SystemTime>| -> i128 {
        let Ok(value) = value else { return 0 };
        match value.duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_nanos() as i128,
            Err(e) => -(e.duration().as_nanos() as i128),
        }
    };
    #[cfg(unix)]
    let changed = i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec());
    make_stat(
        vm,
        fields,
        [
            time(meta.accessed()),
            time(meta.modified()),
            #[cfg(unix)]
            changed,
            time(meta.created()),
        ],
        [meta.is_file(), meta.is_dir(), meta.file_type().is_symlink()],
        big,
        proto,
    )
}

// @ref LLP 0019.003#41-file-io — consume the same no-follow observation
// that the grant validated, including nanoseconds for BigIntStats.
#[cfg(target_os = "macos")]
fn scoped_stat(
    vm: &mut Vm,
    st: &libc::stat,
    big: bool,
    proto: Option<Value>,
) -> Result<Value, Value> {
    let time = |sec: i64, ns: i64| i128::from(sec) * 1_000_000_000 + i128::from(ns);
    make_stat(
        vm,
        [
            ("dev", st.st_dev as u64),
            ("mode", u64::from(st.st_mode)),
            ("nlink", u64::from(st.st_nlink)),
            ("uid", u64::from(st.st_uid)),
            ("gid", u64::from(st.st_gid)),
            ("rdev", st.st_rdev as u64),
            ("blksize", st.st_blksize as u64),
            ("ino", st.st_ino),
            ("size", st.st_size as u64),
            ("blocks", st.st_blocks as u64),
        ],
        [
            time(st.st_atime, st.st_atime_nsec),
            time(st.st_mtime, st.st_mtime_nsec),
            time(st.st_ctime, st.st_ctime_nsec),
            time(st.st_birthtime, st.st_birthtime_nsec),
        ],
        [
            st.st_mode & libc::S_IFMT == libc::S_IFREG,
            st.st_mode & libc::S_IFMT == libc::S_IFDIR,
            false,
        ],
        big,
        proto,
    )
}

fn make_stat(
    vm: &mut Vm,
    fields: impl IntoIterator<Item = (&'static str, u64)>,
    times: impl IntoIterator<Item = i128>,
    [file, dir, symlink]: [bool; 3],
    big: bool,
    proto: Option<Value>,
) -> Result<Value, Value> {
    use ibex_vm::bigint::{BigIntVal, alloc_bigint};
    // @ref LLP 0019.003#41-file-io — a synchronous numeric stat can build
    // the final Stats directly when all fields are available in Node order.
    let proto = proto
        .filter(|v| cfg!(unix) && !big && v.is_object())
        .and_then(|v| v.as_ptr());
    let obj = alloc_object_with_proto(vm, proto.unwrap_or(vm.roots.intrinsics.object_proto), 16)
        .map_err(|_| throw_io(vm, "OOM"))?;
    let root = vm.push_root(Value::from_object(obj));
    let result = (|| -> Result<(), Value> {
        stat_fields(vm, root, fields, big)?;
        for ((ms_key, ns_key), ns) in [
            ("atimeMs", "atimeNs"),
            ("mtimeMs", "mtimeNs"),
            #[cfg(unix)]
            ("ctimeMs", "ctimeNs"),
            ("birthtimeMs", "birthtimeNs"),
        ]
        .into_iter()
        .zip(times)
        {
            if big {
                let seconds = BigIntVal::from_i64((ns / 1_000_000_000) as i64);
                let exact = seconds
                    .mul(&BigIntVal::from_u64(1_000_000_000))
                    .add(&BigIntVal::from_i64((ns % 1_000_000_000) as i64));
                let value = alloc_bigint(vm, &exact).map_err(|_| throw_io(vm, "OOM"))?;
                set_prop(vm, root, ns_key, value)?;
            } else {
                let millis = (ns / 1_000_000) as f64 + (ns % 1_000_000) as f64 / 1e6;
                set_prop(vm, root, ms_key, Value::from_f64(millis))?;
            }
        }
        if proto.is_some() {
            return Ok(());
        }
        for (key, value) in [
            ("isFile", file),
            ("isDirectory", dir),
            ("isSymlink", symlink),
        ] {
            set_prop(vm, root, key, Value::from_bool(value))?;
        }
        Ok(())
    })();
    let out = vm.root_at(root);
    vm.pop_roots(root);
    result?;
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

pub(super) fn reserve_fd() -> i32 {
    FD_TABLE.with_borrow_mut(next_fd)
}

pub(super) fn install_fd(id: i32, file: Arc<Descriptor>) {
    FD_TABLE.with_borrow_mut(|table| {
        table.1.insert(id, file);
    });
}

pub(super) fn lookup_fd(id: i32) -> Option<Arc<Descriptor>> {
    FD_TABLE.with_borrow(|table| table.1.get(&id).cloned())
}

pub(super) fn remove_fd(id: i32) -> Option<Arc<Descriptor>> {
    FD_TABLE.with_borrow_mut(|table| table.1.remove(&id))
}

fn descriptor(id: i32, op: FileOp<'_>) -> Operation<'_> {
    #[cfg(unix)]
    let standalone = EMBEDDED_CONFIG.with(|c| c.borrow().is_none());
    // Source workers share the process streams but use an embedded config
    // to keep control of the process and signals with the parent thread.
    #[cfg(all(unix, feature = "workers"))]
    let standalone = standalone || super::workers::is_worker();
    // @ref LLP 0019.003#41-file-io — duplicate the stream for the duration
    // of an operation. Embedded output must still go through the host sink.
    #[cfg(unix)]
    if (!crate::capabilities::restricted()
        && matches!(op, FileOp::Stat(_))
        && (0..=2).contains(&id))
        || (matches!(id, 1 | 2)
            && matches!(op, FileOp::Write(..) | FileOp::WriteAll(..))
            && (!crate::capabilities::restricted() || !matches!(op, FileOp::Write(_, Some(_))))
            && standalone)
    {
        use std::os::fd::AsFd;
        let file = match id {
            0 if EMBEDDED_CONFIG
                .with(|c| c.borrow().as_ref().is_none_or(|cfg| cfg.allow_stdin)) =>
            {
                io::stdin().as_fd().try_clone_to_owned()
            }
            1 => io::stdout().as_fd().try_clone_to_owned(),
            2 => io::stderr().as_fd().try_clone_to_owned(),
            _ => return Operation::Descriptor(None, op),
        };
        return Operation::Descriptor(
            file.ok().map(|fd| Arc::new(Descriptor::Disk(fd.into()))),
            op,
        );
    }
    // Take an owned reference at submission, before close can remove this number.
    let file = if matches!(op, FileOp::Close) {
        remove_fd(id)
    } else {
        lookup_fd(id)
    };
    Operation::Descriptor(file, op)
}

fn prepare(vm: &mut Vm, args: &[Value], op: u16) -> Result<Request<'static>, Value> {
    let arg = |i: usize| args.get(i).copied().unwrap_or(Value::UNDEFINED);
    let flag = |i| arg(i).as_bool().unwrap_or(false);
    let int = |i, fallback: i32| arg(i).as_f64().map_or(fallback, |n| n as i32);
    let mode = |i, fallback: u32| arg(i).as_f64().map_or(fallback, |n| n as u32);
    // @ref LLP 0019.003#41-file-io — uid_t/gid_t have a full unsigned
    // range. Both -1 and the all-ones value mean leave this field alone.
    let owner = |i| arg(i).as_f64().filter(|n| (0.0..u32::MAX as f64).contains(n)).map(|n| n as u32);
    // @ref LLP 0019.003#41-file-io — keep a bigint offset exact through pread.
    let pos = |vm: &mut Vm| match arg(2).as_f64() {
        None if arg(2).is_bigint() => ibex_vm::bigint::read_bigint(vm, arg(2).as_ptr().unwrap())
            .to_i64_exact()
            .and_then(|n| u64::try_from(n).ok())
            .map(Some)
            .ok_or_else(|| throw_io(vm, "Invalid file position")),
        Some(n) if !n.is_finite() || n < 0.0 => Err(throw_io(vm, "Invalid file position")),
        Some(n) => Ok(Some(n as u64)),
        None => Ok(None),
    };
    let fd = int(0, -1);
    let times = || [1, 2].map(|i| arg(i).as_f64().unwrap_or(f64::NAN));
    let text = op == OP_FS_READ_FILE_UTF8;
    let (syscall, action) = match op {
        OP_FS_OPEN => ("open", Operation::Open(int(1, 0), mode(2, 0o666))),
        OP_FS_CLOSE_FD => ("close", descriptor(fd, FileOp::Close)),
        OP_FS_FSTAT => ("fstat", descriptor(fd, FileOp::Stat(flag(1)))),
        STATFS => ("statfs", Operation::StatFs(flag(1))),
        OP_FS_READ_FD if flag(3) => ("read", descriptor(fd, FileOp::EmptyReadVector)),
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
        FCHMOD => ("fchmod", descriptor(fd, FileOp::Chmod(mode(1, 0)))),
        FCHOWN => ("fchown", descriptor(fd, FileOp::Chown(owner(1), owner(2)))),
        FUTIMES => ("futime", descriptor(fd, FileOp::Times(times()))),
        UTIMES => ("utime", Operation::Times(times(), true)),
        LUTIMES => ("lutime", Operation::Times(times(), false)),
        CHOWN => ("chown", Operation::Chown(owner(1), owner(2), true)),
        LCHOWN => ("lchown", Operation::Chown(owner(1), owner(2), false)),
        FTRUNCATE => (
            "ftruncate",
            descriptor(fd, FileOp::Truncate(arg(1).as_f64().unwrap_or(0.0) as u64)),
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
                ("write", descriptor(fd, FileOp::WriteAll(bytes)))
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
                    Operation::WriteFile(bytes, int(2, default), mode(3, 0o666)),
                )
            }
        }
        OP_FS_STAT => (
            if flag(1) { "lstat" } else { "stat" },
            Operation::Stat {
                link: flag(1),
                big: flag(2),
            },
        ),
        OP_FS_READDIR => ("scandir", Operation::ReadDir(flag(1), flag(2))),
        OP_FS_EXISTS => ("access", Operation::Exists),
        OP_FS_ACCESS => ("access", Operation::Access(int(1, 0))),
        OP_FS_MKDIR => ("mkdir", Operation::Mkdir(flag(1), mode(2, 0o777))),
        OP_FS_MKDTEMP => ("mkdtemp", Operation::Mkdtemp),
        OP_FS_RM => ("rm", Operation::Remove(flag(1), flag(2))),
        UNLINK => ("unlink", Operation::Unlink),
        RMDIR => ("rmdir", Operation::Rmdir),
        OP_FS_RENAME => ("rename", Operation::Rename),
        OP_FS_REALPATH => ("realpath", Operation::Realpath),
        OP_FS_COPY_FILE => ("copyfile", Operation::Copy(int(2, 0) as u8)),
        OP_FS_CHMOD => ("chmod", Operation::Chmod(mode(1, 0o644))),
        OP_FS_READLINK => ("readlink", Operation::Readlink),
        LINK => ("link", Operation::Link),
        OP_FS_SYMLINK => ("symlink", Operation::Symlink(if arg(2).is_string(){to_string_val(vm,arg(2))?}else{String::new()})),
        _ => return Err(throw_io(vm, "Invalid filesystem operation")),
    };
    let path = if matches!(action, Operation::Descriptor(..) | Operation::ReadStdin(_)) {
        None
    } else {
        Some(to_string_val(vm, arg(0))?)
    };
    let dest = if matches!(
        action,
        Operation::Rename | Operation::Copy(_) | Operation::Link | Operation::Symlink(_)
    ) {
        Some(to_string_val(vm, arg(1))?)
    } else {
        None
    };
    Ok(Request {
        policy: crate::capabilities::current(),
        op: action,
        path,
        dest,
        syscall,
        vfs: EMBEDDED_VFS.with(|v| Arc::clone(&v.borrow())),
    })
}

fn finish(vm: &mut Vm, result: Completion, proto: Option<Value>) -> Result<Value, Value> {
    let output = result.map_err(|f| {
        if crate::capabilities::restricted() && f.error.kind() == io::ErrorKind::PermissionDenied {
            let message = f.error.to_string();
            let op = message
                .strip_prefix("ERR_ACCESS_DENIED: ")
                .and_then(|s| s.split_whitespace().next());
            return if let Some(op) = op {
                crate::capabilities::error(vm, op)
            } else {
                crate::capabilities::denied(vm, "fs.access", f.path.as_deref().unwrap_or(""))
            };
        }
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
            let id = reserve_fd();
            install_fd(id, Arc::new(file));
            Ok(Value::from_f64(id as f64))
        }
        Output::Stat(meta, big) => stat_value(vm, &meta, big, proto),
        #[cfg(target_os = "macos")]
        Output::ScopedStat(meta, big) => scoped_stat(vm, &meta, big, proto),
        Output::StatFs(fields, big) => {
            let names = [
                "type", "bsize", "frsize", "blocks", "bfree", "bavail", "files", "ffree",
            ];
            let obj = alloc_object_with_proto(vm, vm.roots.intrinsics.object_proto, 8)
                .map_err(|_| throw_io(vm, "OOM"))?;
            let root = vm.push_root(Value::from_object(obj));
            let result = stat_fields(vm, root, names.into_iter().zip(fields), big);
            let out = vm.root_at(root);
            vm.pop_roots(root);
            result.map(|()| out)
        }
        Output::AssetStat(size, dir) => asset_stat(vm, size, dir),
        Output::Names(names) => alloc_str_array(vm, &names),
        Output::Entries(entries, types) => dir_values(vm, entries, types, proto),
        Output::Path(s) => alloc_str_val(vm, &s),
        Output::Bytes(bytes, false) => alloc_u8_array(vm, bytes),
        Output::Bytes(bytes, true) => super::bytes::file_text(vm, bytes),
    }
}

pub fn dispatch_fs(vm: &mut Vm, args: &[Value], op: u16) -> Result<Value, Value> {
    if op != OP_FS_ASYNC {
        let mut request: Request<'_> = prepare(vm, args, op)?;
        if let Operation::Descriptor(Some(file), action) = &mut request.op
            && matches!(file.as_ref(), Descriptor::Disk(_))
            && let FileOp::Read(size, pos) = *action
            && let Some(view) = args.get(3)
            && let Some(dest) = super::bytes::read_target(vm, *view, size)
        {
            *action = FileOp::ReadInto(dest, pos);
        }
        let result = request.run();
        return finish(vm, result, args.get(3).copied());
    }
    let [name, id, args @ ..] = args else {
        return Err(throw_io(vm, "Invalid file request"));
    };
    let name = to_string_val(vm, *name)?;
    let Some(&(_, op)) = OPS.iter().find(|(key, _)| *key == name) else {
        return Err(throw_io(vm, "Unknown file operation"));
    };
    let request = prepare(vm, args, op)?;
    let id = id.as_f64().unwrap_or(0.0) as u64;
    super::event_loop::submit(move || {
        HostEvent::Fs(Box::new(FsEvent {
            id,
            result: request.run(),
        }))
    })
    .map_err(|e| throw_io(vm, &e.to_string()))?;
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
    EVENT_LOOP.with(|el| el.borrow_mut().pending_work -= 1);
    let (err, value) = match finish(vm, result, None) {
        Ok(value) => (Value::NULL, value),
        Err(err) => (err, Value::UNDEFINED),
    };
    host.call_hook(vm, "onFs", &[Value::from_f64(id as f64), err, value])
}
