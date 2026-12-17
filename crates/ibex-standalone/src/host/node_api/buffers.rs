//! @ref LLP 0019.003#61-native-addons — Node-API views and native backing stores.
use super::values::predicate;
use super::*;
use ibex_heap::{
    ArrayBufferCell, FLAG_AB_RESIZABLE, FLAG_AB_SHARED, FLAG_HOST_ARENA, TypedArrayCell,
    TypedArrayKind,
};
use ibex_value::HeapPtr32;
use ibex_vm::{dataview, typed_array as ta};

fn array_buffer(vm: &Vm, value: Value) -> Option<&ArrayBufferCell> {
    let p = value.as_ptr().filter(|_| value.is_object())?;
    let raw = vm.heap.ptr_to_raw(p);
    if unsafe { (*raw.cast::<CellHeader>()).kind() } != Some(CellKind::ArrayBuffer) {
        return None;
    }
    Some(unsafe { &*raw.cast::<ArrayBufferCell>() })
}

fn typed_array(vm: &Vm, value: Value) -> Option<&TypedArrayCell> {
    let p = value.as_ptr().filter(|_| value.is_object())?;
    let raw = vm.heap.ptr_to_raw(p);
    if unsafe { (*raw.cast::<CellHeader>()).kind() } != Some(CellKind::TypedArray) {
        return None;
    }
    Some(unsafe { &*raw.cast::<TypedArrayCell>() })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_is_arraybuffer(env: *const Env, value: Raw, out: *mut bool) -> Status {
    predicate(env, value, out, |vm, v| {
        array_buffer(vm, v).is_some_and(|ab| ab.header.flags() & FLAG_AB_SHARED == 0)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn node_api_is_sharedarraybuffer(
    env: *const Env,
    value: Raw,
    out: *mut bool,
) -> Status {
    predicate(env, value, out, |vm, v| {
        array_buffer(vm, v).is_some_and(|ab| ab.header.flags() & FLAG_AB_SHARED != 0)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_is_detached_arraybuffer(
    env: *const Env,
    value: Raw,
    out: *mut bool,
) -> Status {
    predicate(env, value, out, |vm, v| {
        array_buffer(vm, v).is_some_and(|ab| !vm.heap.ept.is_buffer_attached(ab.ept_handle))
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_detach_arraybuffer(env: *const Env, value: Raw) -> Status {
    with_frame(env, |f| {
        let Some(v) = f.get(value) else {
            return INVALID;
        };
        let vm = f.scope.vm();
        if array_buffer(vm, v).is_none_or(|ab| ab.header.flags() & FLAG_AB_SHARED != 0) {
            return 19;
        }
        match vm.detach_array_buffer(v) {
            Ok(()) => OK,
            Err(_) => 20,
        }
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_is_typedarray(env: *const Env, value: Raw, out: *mut bool) -> Status {
    predicate(env, value, out, |vm, v| typed_array(vm, v).is_some())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_is_dataview(env: *const Env, value: Raw, out: *mut bool) -> Status {
    predicate(env, value, out, dataview::is_dataview)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_is_buffer(env: *const Env, value: Raw, out: *mut bool) -> Status {
    // Node's C predicate accepts every ArrayBufferView, including DataView.
    predicate(env, value, out, |vm, v| {
        typed_array(vm, v).is_some() || dataview::is_dataview(vm, v)
    })
}

// Only the first two tags differ. The same swap maps in either direction.
fn swap_tags(tag: u16) -> u16 {
    match tag {
        0 => 1,
        1 => 0,
        n => n,
    }
}

struct Bytes {
    backing: HeapPtr32,
    offset: usize,
    len: usize,
}

impl Bytes {
    fn typed(vm: &Vm, array: &TypedArrayCell) -> Option<Self> {
        if array.buffer.is_null() {
            return None;
        }
        let ab = array_buffer(vm, Value::from_object(array.buffer))?;
        if ab.ept_handle != array.ept_handle {
            return None;
        }
        Some(Self {
            backing: array.buffer,
            offset: if ta::is_typed_array_detached(vm, array) {
                0
            } else {
                array.byte_offset as usize
            },
            len: ta::typed_array_effective_byte_len(vm, array),
        })
    }

    fn view(vm: &Vm, v: Value) -> Option<Self> {
        let (backing, offset, len) = dataview::try_dataview_parts(vm, v)?;
        Some(Self {
            backing,
            offset,
            len,
        })
    }

    // @ref LLP 0007.001#12-design-fail-closed-ept_kind_buffer_ro--strict-read-only-buffers — only fixed writable stores may expose pointers.
    fn pointer(&self, vm: &Vm) -> Option<Raw> {
        let ab = array_buffer(vm, Value::from_object(self.backing))?;
        if ab.header.flags() & (FLAG_AB_RESIZABLE | FLAG_AB_SHARED | FLAG_HOST_ARENA) != 0 {
            return None;
        }
        if ab.ept_handle == 0 && self.len == 0 && self.offset == 0 {
            return Some(ptr::null_mut());
        }
        let (base, size) = vm.heap.ept.resolve_buffer_rw(ab.ept_handle)?;
        let end = self.offset.checked_add(self.len)?;
        if end > size || end > ab.header.extra as usize {
            return None;
        }
        Some(if size == 0 {
            ptr::null_mut()
        } else {
            base.wrapping_add(self.offset).cast()
        })
    }

    fn write(
        &self,
        f: &mut Frame<'_>,
        data: *mut Raw,
        backing: *mut Raw,
        offset: *mut usize,
    ) -> Status {
        if !data.is_null() {
            let Some(p) = self.pointer(f.scope.vm_ref()) else {
                return INVALID;
            };
            unsafe { data.write(p) };
        }
        if !backing.is_null() {
            unsafe { backing.write(f.local(Value::from_object(self.backing))) };
        }
        if !offset.is_null() {
            unsafe { offset.write(self.offset) };
        }
        OK
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_typedarray_info(
    env: *const Env,
    value: Raw,
    kind: *mut i32,
    len: *mut usize,
    data: *mut Raw,
    backing: *mut Raw,
    offset: *mut usize,
) -> Status {
    with_frame(env, |f| {
        let vm = f.scope.vm_ref();
        let Some(array) = f.get(value).and_then(|v| typed_array(vm, v)) else {
            return INVALID;
        };
        let Some(bytes) = Bytes::typed(vm, array) else {
            return INVALID;
        };
        let tag = swap_tags(array.header.aux());
        let count = ta::typed_array_effective_len(vm, array);
        let status = bytes.write(f, data, backing, offset);
        if status == OK {
            if !kind.is_null() {
                unsafe { kind.write(i32::from(tag)) };
            }
            if !len.is_null() {
                unsafe { len.write(count) };
            }
        }
        status
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_dataview_info(
    env: *const Env,
    value: Raw,
    len: *mut usize,
    data: *mut Raw,
    backing: *mut Raw,
    offset: *mut usize,
) -> Status {
    with_frame(env, |f| {
        let Some(bytes) = f.get(value).and_then(|v| Bytes::view(f.scope.vm_ref(), v)) else {
            return INVALID;
        };
        let status = bytes.write(f, data, backing, offset);
        if status == OK && !len.is_null() {
            unsafe { len.write(bytes.len) };
        }
        status
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_buffer_info(
    env: *const Env,
    value: Raw,
    data: *mut Raw,
    len: *mut usize,
) -> Status {
    with_frame(env, |f| {
        let Some(v) = f.get(value) else {
            return INVALID;
        };
        let vm = f.scope.vm_ref();
        let bytes = typed_array(vm, v)
            .and_then(|a| Bytes::typed(vm, a))
            .or_else(|| Bytes::view(vm, v));
        let Some(bytes) = bytes else { return INVALID };
        let status = bytes.write(f, data, ptr::null_mut(), ptr::null_mut());
        if status == OK && !len.is_null() {
            unsafe { len.write(bytes.len) };
        }
        status
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_arraybuffer_info(
    env: *const Env,
    value: Raw,
    data: *mut Raw,
    len: *mut usize,
) -> Status {
    with_frame(env, |f| {
        let Some(v) = f.get(value) else {
            return INVALID;
        };
        let Some(ab) = array_buffer(f.scope.vm_ref(), v) else {
            return INVALID;
        };
        let bytes = Bytes {
            backing: v.as_ptr().unwrap(),
            offset: 0,
            len: ab.header.extra as usize,
        };
        let status = bytes.write(f, data, ptr::null_mut(), ptr::null_mut());
        if status == OK && !len.is_null() {
            unsafe { len.write(bytes.len) };
        }
        status
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_arraybuffer(
    env: *const Env,
    len: usize,
    data: *mut Raw,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| {
        if out.is_null() || len > u32::MAX as usize {
            return INVALID;
        }
        let Ok(ab) = ta::alloc_array_buffer(f.scope.vm(), len) else {
            return FAILED;
        };
        if !data.is_null() {
            let bytes = Bytes {
                backing: ab,
                offset: 0,
                len,
            };
            let Some(p) = bytes.pointer(f.scope.vm_ref()) else {
                return FAILED;
            };
            unsafe { data.write(p) };
        }
        f.finish(Ok(Value::from_object(ab)), out)
    })
}

fn range_error(f: &mut Frame<'_>, code: &str, message: &str, status: Status) -> Status {
    let err = f.scope.vm().make_range_error(message);
    if raise(f, err, Some(code)) == OK {
        status
    } else {
        FAILED
    }
}

fn backing_store(f: &Frame<'_>, raw: Raw) -> Option<(HeapPtr32, usize)> {
    let v = f.get(raw)?;
    let vm = f.scope.vm_ref();
    let ab = array_buffer(vm, v)?;
    if !vm.heap.ept.is_buffer_attached(ab.ept_handle) {
        return None;
    }
    Some((v.as_ptr()?, ab.header.extra as usize))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_typedarray(
    env: *const Env,
    kind: i32,
    len: usize,
    backing: Raw,
    offset: usize,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let Some((ab, size)) = backing_store(f, backing) else {
            return INVALID;
        };
        let Some(kind) = u16::try_from(kind)
            .ok()
            .map(swap_tags)
            .and_then(ta::typed_array_kind_from_u16)
        else {
            return INVALID;
        };
        let width = ta::typed_array_elem_size(kind);
        if !offset.is_multiple_of(width) {
            return range_error(
                f,
                "ERR_NAPI_INVALID_TYPEDARRAY_ALIGNMENT",
                &format!("start offset of {kind:?}Array should be a multiple of {width}"),
                FAILED,
            );
        }
        if offset > size || len > (size - offset) / width {
            return range_error(
                f,
                "ERR_NAPI_INVALID_TYPEDARRAY_LENGTH",
                "Invalid typed array length",
                FAILED,
            );
        }
        let Ok(view) = ta::alloc_typed_array_view(f.scope.vm(), kind, ab, offset, len) else {
            return FAILED;
        };
        f.finish(Ok(Value::from_object(view)), out)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_dataview(
    env: *const Env,
    len: usize,
    backing: Raw,
    offset: usize,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let Some((ab, size)) = backing_store(f, backing) else {
            return INVALID;
        };
        if offset > size || len > size - offset {
            return range_error(
                f,
                "ERR_NAPI_INVALID_DATAVIEW_ARGS",
                "byte_offset + byte_length should be less than or equal to the size in bytes of the array passed in",
                PENDING,
            );
        }
        let Ok(view) = dataview::alloc_dataview(f.scope.vm(), ab, offset, len) else {
            return FAILED;
        };
        f.finish(Ok(Value::from_object(view)), out)
    })
}

// Resolve the prototype before reading a movable address or accepting foreign
// storage. Looking up a user-replaced Buffer can call back into JS.
fn buffer_proto<'vm>(f: &mut Frame<'vm>) -> Result<Handle<'vm>, Status> {
    let vm = f.scope.vm();
    let ctor = vm.get_global("Buffer");
    let key = vm.roots.atoms.intern("prototype");
    match get_prop_result(vm, ctor, key, None) {
        Ok(v) if v.is_object() => Ok(f.scope.root(v)),
        Ok(_) => Err(FAILED),
        Err(e) => Err(f.finish(Err(e), ptr::null_mut())),
    }
}

fn buffer_view<'vm>(
    f: &mut Frame<'vm>,
    proto: Handle<'vm>,
    ab: HeapPtr32,
    offset: usize,
    len: usize,
    out: *mut Raw,
) -> Status {
    let Ok(view) = ta::alloc_typed_array_view(f.scope.vm(), TypedArrayKind::Uint8, ab, offset, len)
    else {
        return FAILED;
    };
    let array = f.scope.root(Value::from_object(view));
    let proto = f.scope.get_ptr(proto);
    if let Err(e) = ibex_vm::object::set_prototype_of(f.scope.vm(), view, proto) {
        return f.finish(Err(e), ptr::null_mut());
    }
    f.finish(Ok(f.scope.get(array)), out)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn node_api_create_buffer_from_arraybuffer(
    env: *const Env,
    backing: Raw,
    offset: usize,
    len: usize,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let proto = match buffer_proto(f) {
            Ok(p) => p,
            Err(s) => return s,
        };
        let Some((ab, size)) = backing_store(f, backing) else {
            return INVALID;
        };
        if offset > size || len > size - offset {
            return range_error(
                f,
                "ERR_OUT_OF_RANGE",
                "The byte offset + length is out of range",
                OK,
            );
        }
        buffer_view(f, proto, ab, offset, len, out)
    })
}

fn create_buffer(
    env: *const Env,
    len: usize,
    source: Option<Raw>,
    data: *mut Raw,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| {
        if out.is_null()
            || len > u32::MAX as usize
            || (len != 0 && source.is_some_and(|p| p.is_null()))
        {
            return INVALID;
        }
        let proto = match buffer_proto(f) {
            Ok(p) => p,
            Err(s) => return s,
        };
        let Ok(ab) = ta::alloc_array_buffer(f.scope.vm(), len) else {
            return FAILED;
        };
        let bytes = Bytes {
            backing: ab,
            offset: 0,
            len,
        };
        let Some(start) = bytes.pointer(f.scope.vm_ref()) else {
            return FAILED;
        };
        if let Some(src) = source
            && len != 0
        {
            unsafe { ptr::copy_nonoverlapping(src.cast::<u8>(), start.cast(), len) };
        }
        let status = buffer_view(f, proto, ab, 0, len, out);
        if status == OK && !data.is_null() {
            unsafe { data.write(start) };
        }
        status
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_buffer(
    env: *const Env,
    len: usize,
    data: *mut Raw,
    out: *mut Raw,
) -> Status {
    create_buffer(env, len, None, data, out)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_buffer_copy(
    env: *const Env,
    len: usize,
    source: Raw,
    data: *mut Raw,
    out: *mut Raw,
) -> Status {
    create_buffer(env, len, Some(source), data, out)
}

fn external(
    f: &mut Frame<'_>,
    data: Raw,
    len: usize,
    finalize: Option<Finalize>,
    hint: Raw,
    out: *mut Raw,
    buffer: bool,
) -> Status {
    if out.is_null() || len > u32::MAX as usize || (data.is_null() && len != 0) {
        return INVALID;
    }
    let proto = if buffer {
        match buffer_proto(f) {
            Ok(p) => Some(p),
            Err(s) => return s,
        }
    } else {
        None
    };
    let (ab, token) = if data.is_null() {
        let Ok(ab) = ta::alloc_array_buffer(f.scope.vm(), 0) else {
            return FAILED;
        };
        if !buffer
            && f.scope
                .vm()
                .detach_array_buffer(Value::from_object(ab))
                .is_err()
        {
            return FAILED;
        }
        (ab, std::sync::Weak::new())
    } else {
        // SAFETY: native callers supply initialized writable storage and must
        // keep it alive until finalized. No JS operation receives ownership.
        let Ok(pair) = (unsafe { ta::alloc_native_array_buffer(f.scope.vm(), data.cast(), len) })
        else {
            return 22;
        };
        pair
    };
    let status = if let Some(proto) = proto {
        let root = f.scope.root(Value::from_object(ab));
        let status = buffer_view(f, proto, ab, 0, len, out);
        if status != OK {
            // The caller can free the allocation as soon as we report failure.
            let value = f.scope.get(root);
            let _ = f.scope.vm().detach_array_buffer(value);
        }
        status
    } else {
        f.finish(Ok(Value::from_object(ab)), out)
    };
    if status == OK {
        lifetime::track_storage(f, token, data, finalize, hint);
    }
    status
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_external_arraybuffer(
    env: *const Env,
    data: Raw,
    len: usize,
    finalize: Option<Finalize>,
    hint: Raw,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| external(f, data, len, finalize, hint, out, false))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_external_buffer(
    env: *const Env,
    len: usize,
    data: Raw,
    finalize: Option<Finalize>,
    hint: Raw,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| external(f, data, len, finalize, hint, out, true))
}
