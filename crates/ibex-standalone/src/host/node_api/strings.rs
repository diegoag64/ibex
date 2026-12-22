//! @ref LLP 0019.003#61-native-addons — strings, property keys and native storage.
use super::*;
use ibex_vm::string_es2024;

// NAPI_AUTO_LENGTH terminates on a zero unit. A null pointer is only valid
// with an explicit zero length. Reject oversized lengths before dereferencing.
fn input_len<T: Copy + Default + PartialEq>(data: *const T, len: usize) -> Option<usize> {
    let max = (i32::MAX as usize).min(isize::MAX as usize / size_of::<T>());
    if data.is_null() {
        return (len == 0).then_some(0);
    }
    if len != usize::MAX {
        return (len <= max).then_some(len);
    }
    (0..max).find(|&i| unsafe { *data.add(i) } == T::default())
}

fn create<T: Copy + Default + PartialEq>(
    env: *const Env,
    data: *const T,
    len: usize,
    out: *mut Raw,
    alloc: fn(&mut Vm, &[T]) -> Result<Value, Value>,
) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let Some(len) = input_len(data, len) else {
            return INVALID;
        };
        let vm = f.scope.vm();
        let result = if len > vm.heap.max_heap_bytes {
            Err(vm.make_range_error("String exceeds heap limit"))
        } else {
            let input = if len == 0 {
                &[]
            } else {
                unsafe { std::slice::from_raw_parts(data, len) }
            };
            alloc(vm, input)
        };
        f.finish(result, out)
    })
}

// Use the VM intrinsics so JS and native callers share the registry even if
// application code has replaced the global Symbol constructor.
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_symbol(env: *const Env, description: Raw, out: *mut Raw) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let desc = if description.is_null() {
            Value::UNDEFINED
        } else {
            let Some(value) = f.get(description) else {
                return INVALID;
            };
            if !value.is_string() {
                return STRING;
            }
            value
        };
        let result = ibex_vm::symbol::builtin_symbol_ctor(f.scope.vm(), &[desc]);
        f.finish(result, out)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn node_api_symbol_for(
    env: *const Env,
    name: *const c_char,
    len: usize,
    out: *mut Raw,
) -> Status {
    create(env, name.cast::<u8>(), len, out, |vm, bytes| {
        let key = alloc_str_val(vm, &String::from_utf8_lossy(bytes))?;
        ibex_vm::symbol::builtin_symbol_for(vm, &[key])
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_string_latin1(
    env: *const Env,
    bytes: *const c_char,
    len: usize,
    out: *mut Raw,
) -> Status {
    create(env, bytes.cast::<u8>(), len, out, |vm, b| {
        vm.alloc_ascii(b)
            .map(Value::from_string)
            .map_err(|_| vm.make_range_error("Cannot allocate Latin-1 string"))
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_string_utf16(
    env: *const Env,
    units: *const u16,
    len: usize,
    out: *mut Raw,
) -> Status {
    create(env, units, len, out, |vm, s| {
        string_es2024::alloc_utf16_units(vm, s).map(Value::from_string)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_string_utf8(
    env: *const Env,
    bytes: *const c_char,
    len: usize,
    out: *mut Raw,
) -> Status {
    create(env, bytes.cast::<u8>(), len, out, |vm, b| {
        alloc_str_val(vm, &String::from_utf8_lossy(b))
    })
}

// Ibex interns property keys at lookup. Return the corresponding primitive
// string so that passing it back to JS preserves its exact code units.
#[unsafe(no_mangle)]
unsafe extern "C" fn node_api_create_property_key_latin1(
    env: *const Env,
    bytes: *const c_char,
    len: usize,
    out: *mut Raw,
) -> Status {
    unsafe { napi_create_string_latin1(env, bytes, len, out) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn node_api_create_property_key_utf16(
    env: *const Env,
    units: *const u16,
    len: usize,
    out: *mut Raw,
) -> Status {
    unsafe { napi_create_string_utf16(env, units, len, out) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn node_api_create_property_key_utf8(
    env: *const Env,
    bytes: *const c_char,
    len: usize,
    out: *mut Raw,
) -> Status {
    unsafe { napi_create_string_utf8(env, bytes, len, out) }
}

fn external<T: Copy + Default + PartialEq>(
    env: *const Env,
    data: *mut T,
    len: usize,
    finalize: Option<Finalize>,
    hint: Raw,
    out: *mut Raw,
    copied: *mut bool,
) -> Status {
    with_frame(env, |f| {
        if out.is_null() || data.is_null() {
            return INVALID;
        }
        let Some(len) = input_len(data, len) else {
            return INVALID;
        };
        let two_byte = size_of::<T>() == 2;
        // SAFETY: the addon supplies initialized immutable storage until it
        // receives the finalizer. The heap only registers an EPT string entry.
        let Ok((cell, token)) = (unsafe {
            string_es2024::alloc_native_string(f.scope.vm(), data.cast(), len, two_byte)
        }) else {
            return FAILED;
        };
        lifetime::track_storage(f, token, data.cast(), finalize, hint);
        if !copied.is_null() {
            unsafe { copied.write(false) };
        }
        f.finish(Ok(Value::from_string(cell)), out)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn node_api_create_external_string_latin1(
    env: *const Env,
    data: *mut c_char,
    len: usize,
    finalize: Option<Finalize>,
    hint: Raw,
    out: *mut Raw,
    copied: *mut bool,
) -> Status {
    external(env, data, len, finalize, hint, out, copied)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn node_api_create_external_string_utf16(
    env: *const Env,
    data: *mut u16,
    len: usize,
    finalize: Option<Finalize>,
    hint: Raw,
    out: *mut Raw,
    copied: *mut bool,
) -> Status {
    if cfg!(target_endian = "big") {
        // The VM stores little-endian UTF-16. Release the original storage
        // immediately when the host encoding forces a copy.
        let status = unsafe { napi_create_string_utf16(env, data, len, out) };
        if status == OK {
            if !copied.is_null() {
                unsafe { copied.write(true) };
            }
            if let Some(finalize) = finalize {
                unsafe { finalize(env, data.cast(), hint) };
            }
        }
        status
    } else {
        external(env, data, len, finalize, hint, out, copied)
    }
}

// Size queries and short reads do not materialize the entire source string.
// Latin-1 extraction keeps the low byte of each UTF-16 unit, even surrogates.
fn get_units<T: Default>(
    env: *const Env,
    value: Raw,
    dest: *mut T,
    capacity: usize,
    written: *mut usize,
    encode: fn(u16) -> T,
) -> Status {
    with_frame(env, |f| {
        let Some(v) = f.get(value) else {
            return INVALID;
        };
        if !v.is_string() {
            return STRING;
        }
        if dest.is_null() && written.is_null() {
            return INVALID;
        }
        // SAFETY: v is a rooted string. No VM operation can move it here.
        let (raw, two_byte, len, _) =
            unsafe { ibex_vm::string::string_parts(&f.scope.vm_ref().heap, v.as_ptr().unwrap()) };
        let mut n = len as usize;
        if !dest.is_null() {
            n = n.min(capacity.saturating_sub(1));
            for i in 0..n {
                let unit = if two_byte {
                    u16::from_le_bytes([raw[2 * i], raw[2 * i + 1]])
                } else {
                    u16::from(raw[i])
                };
                unsafe { dest.add(i).write(encode(unit)) };
            }
            if capacity != 0 {
                unsafe { dest.add(n).write(T::default()) };
            }
        }
        if !written.is_null() {
            unsafe { written.write(n) };
        }
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_value_string_latin1(
    env: *const Env,
    value: Raw,
    dest: *mut c_char,
    capacity: usize,
    written: *mut usize,
) -> Status {
    get_units(env, value, dest, capacity, written, |unit| unit as c_char)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_value_string_utf16(
    env: *const Env,
    value: Raw,
    dest: *mut u16,
    capacity: usize,
    written: *mut usize,
) -> Status {
    get_units(env, value, dest, capacity, written, |unit| unit)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_value_string_utf8(
    env: *const Env,
    value: Raw,
    bytes: *mut c_char,
    len: usize,
    written: *mut usize,
) -> Status {
    with_frame(env, |frame| {
        let Some(v) = frame.get(value) else {
            return INVALID;
        };
        if !v.is_string() {
            return STRING;
        }
        if bytes.is_null() && written.is_null() {
            return INVALID;
        }
        let text = match ibex_vm::coerce::to_string_val(frame.scope.vm(), v) {
            Ok(s) => s,
            Err(err) => return frame.finish(Err(err), ptr::null_mut()),
        };
        let n = if bytes.is_null() {
            text.len()
        } else if len == 0 {
            0
        } else {
            let n = text.floor_char_boundary(len - 1);
            unsafe {
                ptr::copy_nonoverlapping(text.as_ptr(), bytes.cast(), n);
                bytes.add(n).write(0);
            }
            n
        };
        if !written.is_null() {
            unsafe { written.write(n) };
        }
        OK
    })
}
