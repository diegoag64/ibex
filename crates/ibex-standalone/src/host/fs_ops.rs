//! Tier 1 OS filesystem host operations with faithful Node `err.code` (`LLP 0019`).

use super::{
    EMBEDDED_VFS, alloc_str_array, alloc_str_val, alloc_u8_array, extract_bytes, set_prop,
    throw_errno, throw_io,
};
use ibex_heap::ElementsKind;
use ibex_value::Value;
use ibex_vm::Vm;
use ibex_vm::array::{alloc_array, array_push};
use ibex_vm::coerce::to_string_val;
use ibex_vm::object::{alloc_object_with_proto, put_own_prop_unchecked};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
#[cfg(windows)]
use std::os::windows::fs::FileTypeExt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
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

thread_local! {
    static FD_TABLE: RefCell<(i32, HashMap<i32, File>)> = RefCell::new((10, HashMap::new()));
}

pub fn reset_fd_table() {
    FD_TABLE.with(|t| {
        let mut t = t.borrow_mut();
        t.0 = 10;
        t.1.clear();
    });
}

static MKDTEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn collect_readdir(
    root: &Path,
    dir: &Path,
    recursive: bool,
    out: &mut Vec<(String, String, bool, bool, bool)>,
) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let ft = entry.file_type()?;
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .into_owned();
        let parent = path.parent().unwrap_or(root).to_string_lossy().into_owned();
        let name = if recursive {
            rel
        } else {
            entry.file_name().to_string_lossy().into_owned()
        };
        out.push((name, parent, ft.is_file(), ft.is_dir(), ft.is_symlink()));
        if recursive && ft.is_dir() && !ft.is_symlink() {
            collect_readdir(root, &path, true, out)?;
        }
    }
    Ok(())
}

#[cfg(windows)]
fn create_junction(target: &str, link: &str) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

    if target.contains('\0') || link.contains('\0') || link.is_empty() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let link = std::path::absolute(link)?;
    let parent = link.parent().ok_or(io::ErrorKind::AlreadyExists)?;
    let target = std::path::absolute(parent.join(target))?;

    // junction::create can leave a directory behind on failure. Build inside
    // our own temporary directory on the same volume, then publish once.
    let staging = tempfile::tempdir_in(parent)?;
    let ready = staging.path().join("link");
    junction::create(target, &ready)?;
    // Unlike std::fs, MoveFileExW needs explicit extended paths at MAX_PATH.
    // Both inputs are absolute and normalized before we add the prefix.
    fn wide(path: &Path) -> Vec<u16> {
        use std::path::{Component, Prefix};
        let units: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        if units.len() > 260
            && let Some(Component::Prefix(prefix)) = path.components().next()
        {
            match prefix.kind() {
                Prefix::Disk(_) => return r"\\?\".encode_utf16().chain(units).collect(),
                Prefix::UNC(..) => {
                    return r"\\?\UNC\"
                        .encode_utf16()
                        .chain(units.into_iter().skip(2))
                        .collect();
                }
                _ => {}
            }
        }
        units
    }
    let from = wide(&ready);
    let to = wide(&link);
    // SAFETY: both NUL-terminated buffers live through the call. Zero flags
    // prevent replacement even if another caller just created the destination.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

// @ref LLP 0019#4-compatibility-scope--explicit-non-goals — Windows mode bits
fn disk_stat(vm: &mut Vm, meta: fs::Metadata) -> Result<Value, Value> {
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
    #[cfg(windows)]
    let mode = {
        let kind = if meta.is_symlink() {
            0o120000
        } else if meta.is_dir() {
            0o040000
        } else {
            0o100000
        };
        let access = if meta.permissions().readonly() {
            0o444
        } else {
            0o666
        };
        (kind | access) as f64
    };
    #[cfg(not(any(unix, windows)))]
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

#[cfg(windows)]
fn windows_chmod(path: &str, mode: u32) -> io::Result<()> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY, FILE_BASIC_INFO,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, FILE_WRITE_ATTRIBUTES, FileBasicInfo,
        SetFileInformationByHandle,
    };
    // Follow links once and update the same handle, including for directories.
    let file = File::options()
        .access_mode(FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    let attrs = file.metadata()?.file_attributes();
    let mut flags = attrs & !(FILE_ATTRIBUTE_NORMAL | FILE_ATTRIBUTE_READONLY);
    if mode & 0o200 == 0 {
        flags |= FILE_ATTRIBUTE_READONLY;
    }
    // Zero means "leave unchanged". Clearing the last attribute needs NORMAL.
    let info = FILE_BASIC_INFO {
        FileAttributes: if flags == 0 {
            FILE_ATTRIBUTE_NORMAL
        } else {
            flags
        },
        ..Default::default()
    };
    // SAFETY: the live handle has FILE_WRITE_ATTRIBUTES and the buffer matches
    // FileBasicInfo. The zero timestamps leave all file times unchanged.
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileBasicInfo,
            std::ptr::from_ref(&info).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

// readPath appends the expanded disk name only for drive-relative inputs.
fn disk_path(vm: &mut Vm, args: &[Value], index: usize, original: String) -> Result<String, Value> {
    match args.get(index) {
        Some(&path) => to_string_val(vm, path),
        None => Ok(original),
    }
}

pub fn dispatch_fs(vm: &mut Vm, args: &[Value], op: u16) -> Result<Value, Value> {
    match op {
        OP_FS_READ_FILE => {
            let path = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            if let Some(vfs_bytes) =
                EMBEDDED_VFS.with(|v| v.borrow().read_file(&path).map(|b| b.to_vec()))
            {
                return alloc_u8_array(vm, vfs_bytes);
            }
            if EMBEDDED_VFS.with(|v| matches!(v.borrow().stat(&path), Some((_, true)))) {
                return Err(throw_errno(
                    vm,
                    &io::Error::from_raw_os_error(libc::EISDIR),
                    "read",
                    Some(&path),
                ));
            }
            let path = disk_path(vm, args, 1, path)?;
            let bytes = fs::read(&path).map_err(|e| throw_errno(vm, &e, "open", Some(&path)))?;
            alloc_u8_array(vm, bytes)
        }
        OP_FS_READ_FILE_UTF8 => {
            let path = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            if let Some(res) = EMBEDDED_VFS.with(|v| {
                v.borrow().read_file(&path).map(|b| {
                    if b.is_ascii() {
                        Ok(b.to_vec())
                    } else {
                        Err(String::from_utf8_lossy(b).into_owned())
                    }
                })
            }) {
                return match res {
                    Ok(ascii) => vm
                        .alloc_ascii_owned(ascii)
                        .map(Value::from_string)
                        .map_err(|_| throw_io(vm, "Out of memory allocating string")),
                    Err(s) => alloc_str_val(vm, &s),
                };
            }
            if EMBEDDED_VFS.with(|v| matches!(v.borrow().stat(&path), Some((_, true)))) {
                return Err(throw_errno(
                    vm,
                    &io::Error::from_raw_os_error(libc::EISDIR),
                    "read",
                    Some(&path),
                ));
            }
            let path = disk_path(vm, args, 1, path)?;
            let bytes = fs::read(&path).map_err(|e| throw_errno(vm, &e, "open", Some(&path)))?;
            if bytes.is_ascii() {
                return vm
                    .alloc_ascii_owned(bytes)
                    .map(Value::from_string)
                    .map_err(|_| throw_io(vm, "Out of memory allocating string"));
            }
            match String::from_utf8(bytes) {
                Ok(s) => alloc_str_val(vm, &s),
                Err(e) => {
                    let s = String::from_utf8_lossy(e.as_bytes());
                    alloc_str_val(vm, &s)
                }
            }
        }
        OP_FS_WRITE_FILE => {
            let path = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            let bytes = extract_bytes(vm, args.get(1).copied().unwrap_or(Value::UNDEFINED))?;
            fs::write(&path, &bytes).map_err(|e| throw_errno(vm, &e, "open", Some(&path)))?;
            Ok(Value::UNDEFINED)
        }
        OP_FS_APPEND_FILE => {
            let path = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            let bytes = extract_bytes(vm, args.get(1).copied().unwrap_or(Value::UNDEFINED))?;
            let mut f = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .map_err(|e| throw_errno(vm, &e, "open", Some(&path)))?;
            f.write_all(&bytes)
                .map_err(|e| throw_errno(vm, &e, "write", Some(&path)))?;
            Ok(Value::UNDEFINED)
        }
        OP_FS_EXISTS => {
            let path = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            if EMBEDDED_VFS.with(|v| v.borrow().exists(&path)) {
                return Ok(Value::TRUE);
            }
            let path = disk_path(vm, args, 1, path)?;
            Ok(Value::from_bool(Path::new(&path).exists()))
        }
        OP_FS_STAT => {
            let path = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            let lstat = args.get(1).and_then(|v| v.as_bool()).unwrap_or(false);
            if let Some((size, is_dir)) = EMBEDDED_VFS.with(|v| v.borrow().stat(&path)) {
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
                return Ok(out);
            }
            let path = disk_path(vm, args, 2, path)?;
            let meta = if lstat {
                fs::symlink_metadata(&path)
            } else {
                fs::metadata(&path)
            }
            .map_err(|e| throw_errno(vm, &e, if lstat { "lstat" } else { "stat" }, Some(&path)))?;
            disk_stat(vm, meta)
        }
        OP_FS_READDIR => {
            let path = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            let with_types = args.get(1).and_then(|v| v.as_bool()).unwrap_or(false);
            let recursive = args.get(2).and_then(|v| v.as_bool()).unwrap_or(false);
            let mut entries: Vec<(String, String, bool, bool, bool)> = Vec::new();
            if let Some(vfs_entries) = EMBEDDED_VFS.with(|v| v.borrow().readdir(&path, recursive)) {
                entries = vfs_entries
                    .into_iter()
                    .map(|(n, p, f, d)| (n, p, f, d, false))
                    .collect();
            } else if EMBEDDED_VFS.with(|v| matches!(v.borrow().stat(&path), Some((_, false)))) {
                return Err(throw_errno(
                    vm,
                    &io::Error::from_raw_os_error(libc::ENOTDIR),
                    "scandir",
                    Some(&path),
                ));
            } else {
                let path = disk_path(vm, args, 4, path)?;
                let root = Path::new(&path);
                collect_readdir(root, root, recursive, &mut entries)
                    .map_err(|e| throw_errno(vm, &e, "scandir", Some(&path)))?;
            }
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
            let proto = args
                .get(3)
                .copied()
                .filter(|v| v.is_object())
                .and_then(|v| v.as_ptr())
                .unwrap_or(vm.roots.intrinsics.object_proto);
            let r_proto = vm.push_root(Value::from_object(proto));
            let arr = alloc_array(vm, entries.len(), ElementsKind::PackedValues)
                .map_err(|_| {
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
                put_own_prop_unchecked(vm, o_ptr, a_name, v_name)
                    .map_err(|_| { vm.pop_roots(r_proto); throw_io(vm, "OOM") })?;
                let v_par = vm.root_at(r_par);
                let o_ptr = vm.root_at(r_o).as_ptr().unwrap();
                put_own_prop_unchecked(vm, o_ptr, a_parent, v_par)
                    .map_err(|_| { vm.pop_roots(r_proto); throw_io(vm, "OOM") })?;
                let v_par = vm.root_at(r_par);
                let o_ptr = vm.root_at(r_o).as_ptr().unwrap();
                put_own_prop_unchecked(vm, o_ptr, a_path, v_par)
                    .map_err(|_| { vm.pop_roots(r_proto); throw_io(vm, "OOM") })?;
                let o_ptr = vm.root_at(r_o).as_ptr().unwrap();
                put_own_prop_unchecked(vm, o_ptr, a_is_f, Value::from_bool(is_f))
                    .map_err(|_| { vm.pop_roots(r_proto); throw_io(vm, "OOM") })?;
                let o_ptr = vm.root_at(r_o).as_ptr().unwrap();
                put_own_prop_unchecked(vm, o_ptr, a_is_d, Value::from_bool(is_d))
                    .map_err(|_| { vm.pop_roots(r_proto); throw_io(vm, "OOM") })?;
                let o_ptr = vm.root_at(r_o).as_ptr().unwrap();
                put_own_prop_unchecked(vm, o_ptr, a_is_s, Value::from_bool(is_s))
                    .map_err(|_| { vm.pop_roots(r_proto); throw_io(vm, "OOM") })?;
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
        OP_FS_MKDIR => {
            let path = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            let recursive = args.get(1).and_then(|v| v.as_bool()).unwrap_or(false);
            let res = if recursive {
                fs::create_dir_all(&path)
            } else {
                fs::create_dir(&path)
            };
            res.map_err(|e| throw_errno(vm, &e, "mkdir", Some(&path)))?;
            Ok(Value::UNDEFINED)
        }
        OP_FS_MKDTEMP => {
            let prefix = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            let pid = std::process::id();
            for _ in 0..64 {
                let seq = MKDTEMP_SEQ.fetch_add(1, Ordering::Relaxed);
                let mut rnd_val = 0u64;
                #[cfg(unix)]
                {
                    if let Ok(mut f) = File::open("/dev/urandom") {
                        let mut b = [0u8; 8];
                        if f.read_exact(&mut b).is_ok() {
                            rnd_val = u64::from_le_bytes(b);
                        }
                    }
                }
                if rnd_val == 0 {
                    let ts = std::time::SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_nanos() as u64)
                        .unwrap_or(0);
                    rnd_val = ts ^ ((pid as u64).wrapping_mul(2654435761)) ^ seq;
                }
                let cand = format!("{prefix}{:06x}", (rnd_val ^ seq) & 0xffffff);
                let db = &mut fs::DirBuilder::new();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    db.mode(0o700);
                }
                match db.create(&cand) {
                    Ok(()) => return alloc_str_val(vm, &cand),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => return Err(throw_errno(vm, &e, "mkdtemp", Some(&cand))),
                }
            }
            Err(throw_io(vm, "mkdtemp: failed to create unique directory"))
        }
        OP_FS_RM => {
            let path = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            let recursive = args.get(1).and_then(|v| v.as_bool()).unwrap_or(false);
            let force = args.get(2).and_then(|v| v.as_bool()).unwrap_or(false);
            let p = Path::new(&path);
            let res = match fs::symlink_metadata(p) {
                #[cfg(windows)]
                Ok(meta) if meta.file_type().is_symlink_dir() => fs::remove_dir(p),
                Ok(meta) if meta.file_type().is_symlink() => fs::remove_file(p),
                Ok(meta) if meta.is_dir() && recursive => fs::remove_dir_all(p),
                Ok(meta) if meta.is_dir() => fs::remove_dir(p),
                Ok(_) => fs::remove_file(p),
                Err(e) => Err(e),
            };
            match res {
                Ok(()) => Ok(Value::UNDEFINED),
                Err(e) if force && e.kind() == io::ErrorKind::NotFound => Ok(Value::UNDEFINED),
                Err(e) => Err(throw_errno(vm, &e, "rm", Some(&path))),
            }
        }
        OP_FS_REALPATH => {
            let path = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            if let Some(norm) = EMBEDDED_VFS.with(|v| v.borrow().lookup_path(&path))
                && EMBEDDED_VFS.with(|v| v.borrow().exists(&norm))
            {
                return alloc_str_val(vm, &norm);
            }
            let path = disk_path(vm, args, 1, path)?;
            let canon = fs::canonicalize(&path)
                .map_err(|e| throw_errno(vm, &e, "realpath", Some(&path)))?;
            alloc_str_val(vm, &canon.to_string_lossy())
        }
        OP_FS_RENAME => {
            let old_p = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            let new_p = to_string_val(vm, args.get(1).copied().unwrap_or(Value::UNDEFINED))?;
            fs::rename(&old_p, &new_p).map_err(|e| throw_errno(vm, &e, "rename", Some(&old_p)))?;
            Ok(Value::UNDEFINED)
        }
        OP_FS_COPY_FILE => {
            let src = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            let dst = to_string_val(vm, args.get(1).copied().unwrap_or(Value::UNDEFINED))?;
            fs::copy(&src, &dst).map_err(|e| throw_errno(vm, &e, "copyfile", Some(&src)))?;
            Ok(Value::UNDEFINED)
        }
        OP_FS_ACCESS => {
            let path = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            if EMBEDDED_VFS.with(|v| v.borrow().exists(&path)) {
                return Ok(Value::UNDEFINED);
            }
            let path = disk_path(vm, args, 2, path)?;
            let meta =
                fs::metadata(&path).map_err(|e| throw_errno(vm, &e, "access", Some(&path)))?;
            #[cfg(windows)]
            if args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0) as u32 & 2 != 0
                && !meta.is_dir()
                && meta.permissions().readonly()
            {
                return Err(throw_errno(
                    vm,
                    &io::ErrorKind::PermissionDenied.into(),
                    "access",
                    Some(&path),
                ));
            }
            #[cfg(not(windows))]
            let _ = meta;
            Ok(Value::UNDEFINED)
        }
        OP_FS_CHMOD => {
            let path = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            let mode = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0o644 as f64) as u32;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(mode))
                    .map_err(|e| throw_errno(vm, &e, "chmod", Some(&path)))?;
            }
            #[cfg(windows)]
            windows_chmod(&path, mode).map_err(|e| throw_errno(vm, &e, "chmod", Some(&path)))?;
            #[cfg(not(any(unix, windows)))]
            let _ = (path, mode);
            Ok(Value::UNDEFINED)
        }
        #[cfg(any(unix, windows))]
        OP_FS_SYMLINK => {
            let target = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            let link = to_string_val(vm, args.get(1).copied().unwrap_or(Value::UNDEFINED))?;
            #[cfg(unix)]
            let result = std::os::unix::fs::symlink(&target, &link);
            // @ref LLP 0019#4-compatibility-scope--explicit-non-goals — Windows link types
            #[cfg(windows)]
            let result = {
                use std::os::windows::fs::{symlink_dir, symlink_file};
                let kind = args
                    .get(2)
                    .copied()
                    .map(|v| to_string_val(vm, v))
                    .transpose()?;
                let parent = Path::new(&link).parent().unwrap_or(Path::new(""));
                match kind.as_deref().unwrap_or("") {
                    "junction" => create_junction(&target, &link),
                    "dir" => symlink_dir(&target, &link),
                    "" if parent.join(&target).is_dir() => symlink_dir(&target, &link),
                    _ => symlink_file(&target, &link),
                }
            };
            result.map_err(|e| throw_errno(vm, &e, "symlink", Some(&link)))?;
            Ok(Value::UNDEFINED)
        }
        #[cfg(not(any(unix, windows)))]
        OP_FS_SYMLINK => Err(throw_io(vm, "symlink not supported on this platform")),
        OP_FS_READLINK => {
            let path = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            let target =
                fs::read_link(&path).map_err(|e| throw_errno(vm, &e, "readlink", Some(&path)))?;
            alloc_str_val(vm, &target.to_string_lossy())
        }
        OP_FS_OPEN => {
            let path = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            let flags = args
                .get(1)
                .copied()
                .map(|v| to_string_val(vm, v))
                .transpose()?
                .unwrap_or_else(|| "r".to_string());
            let mut opts = OpenOptions::new();
            match flags.as_str() {
                "r" | "rs" | "sr" => {
                    opts.read(true);
                }
                "r+" | "rs+" | "sr+" => {
                    opts.read(true).write(true);
                }
                "w" => {
                    opts.write(true).create(true).truncate(true);
                }
                "wx" | "xw" => {
                    opts.write(true).create_new(true);
                }
                "w+" => {
                    opts.read(true).write(true).create(true).truncate(true);
                }
                "wx+" | "xw+" => {
                    opts.read(true).write(true).create_new(true);
                }
                "a" => {
                    opts.append(true).create(true);
                }
                "ax" | "xa" => {
                    opts.append(true).create_new(true);
                }
                "a+" => {
                    opts.read(true).append(true).create(true);
                }
                _ => {
                    opts.read(true);
                }
            }
            let file = opts
                .open(&path)
                .map_err(|e| throw_errno(vm, &e, "open", Some(&path)))?;
            let fd = FD_TABLE.with(|t| {
                let mut t = t.borrow_mut();
                let id = t.0;
                t.0 += 1;
                t.1.insert(id, file);
                id
            });
            Ok(Value::from_f64(fd as f64))
        }
        OP_FS_READ_FD => {
            const MAX_READ_FD_BYTES: f64 = 64.0 * 1024.0 * 1024.0;
            let fd = args.first().and_then(|v| v.as_f64()).unwrap_or(-1.0) as i32;
            let raw_max_len = args.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0);
            if !raw_max_len.is_finite() || !(0.0..=MAX_READ_FD_BYTES).contains(&raw_max_len) {
                return Err(throw_io(
                    vm,
                    "fs.readSync: length out of range (0..=64 MiB)",
                ));
            }
            let max_len = raw_max_len as usize;
            let pos = match args.get(2).and_then(|v| v.as_f64()) {
                Some(n) if !n.is_finite() || n < 0.0 => {
                    return Err(throw_io(vm, "fs.readSync: negative or non-finite position"));
                }
                Some(n) => Some(n as u64),
                None => None,
            };
            let res: io::Result<Vec<u8>> = FD_TABLE.with(|t| {
                let mut t = t.borrow_mut();
                let f =
                    t.1.get_mut(&fd)
                        .ok_or_else(|| io::Error::from_raw_os_error(libc::EBADF))?;
                if let Some(off) = pos {
                    f.seek(SeekFrom::Start(off))?;
                }
                let mut buf = vec![0u8; max_len];
                let n = f.read(&mut buf)?;
                buf.truncate(n);
                Ok(buf)
            });
            let bytes = res.map_err(|e| throw_errno(vm, &e, "read", None))?;
            alloc_u8_array(vm, bytes)
        }
        OP_FS_WRITE_FD => {
            let fd = args.first().and_then(|v| v.as_f64()).unwrap_or(-1.0) as i32;
            let bytes = extract_bytes(vm, args.get(1).copied().unwrap_or(Value::UNDEFINED))?;
            let pos = match args.get(2).and_then(|v| v.as_f64()) {
                Some(n) if !n.is_finite() || n < 0.0 => {
                    return Err(throw_io(
                        vm,
                        "fs.writeSync: negative or non-finite position",
                    ));
                }
                Some(n) => Some(n as u64),
                None => None,
            };
            let res: io::Result<usize> = FD_TABLE.with(|t| {
                let mut t = t.borrow_mut();
                let f =
                    t.1.get_mut(&fd)
                        .ok_or_else(|| io::Error::from_raw_os_error(libc::EBADF))?;
                if let Some(off) = pos {
                    f.seek(SeekFrom::Start(off))?;
                }
                f.write(&bytes)
            });
            let written = res.map_err(|e| throw_errno(vm, &e, "write", None))?;
            Ok(Value::from_f64(written as f64))
        }
        OP_FS_CLOSE_FD => {
            let fd = args.first().and_then(|v| v.as_f64()).unwrap_or(-1.0) as i32;
            let removed = FD_TABLE.with(|t| t.borrow_mut().1.remove(&fd));
            if removed.is_none() {
                return Err(throw_errno(
                    vm,
                    &io::Error::from_raw_os_error(libc::EBADF),
                    "close",
                    None,
                ));
            }
            Ok(Value::UNDEFINED)
        }
        OP_FS_FSTAT => {
            let fd = args.first().and_then(|v| v.as_f64()).unwrap_or(-1.0) as i32;
            let meta = FD_TABLE
                .with(|t| {
                    let t = t.borrow();
                    let f =
                        t.1.get(&fd)
                            .ok_or_else(|| io::Error::from_raw_os_error(libc::EBADF))?;
                    f.metadata()
                })
                .map_err(|e| throw_errno(vm, &e, "fstat", None))?;
            disk_stat(vm, meta)
        }
        _ => Ok(Value::UNDEFINED),
    }
}
