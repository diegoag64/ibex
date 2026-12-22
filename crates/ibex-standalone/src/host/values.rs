//! Shared GC-safe values and Node errno errors.

use super::*;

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
        #[cfg(windows)]
        _ if err.raw_os_error() == Some(32) => ("EBUSY", -4082),
        #[cfg(windows)]
        _ if err.raw_os_error() == Some(1314) => ("EPERM", -4048),
        // libuv reports a read-only W_OK denial, which has no OS error, as EPERM.
        #[cfg(windows)]
        io::ErrorKind::PermissionDenied if syscall == "access" && err.raw_os_error().is_none() => ("EPERM", -4048),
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
    #[cfg(not(windows))]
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
