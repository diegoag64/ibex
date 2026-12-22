//! @ref LLP 0019.003#61-native-addons — object operations in a trusted addon frame.
use super::*;
use ibex_vm::array::{alloc_array, array_get, array_len, array_push};
use ibex_vm::builtins::{BuiltinId, call_builtin};
use ibex_vm::descriptor::{builtin_get_own_property_descriptor, parse_array_index_str};
use ibex_vm::es2024_ops::to_object;
use ibex_vm::object::{alloc_object_with_proto, put_own_prop_unchecked};
use std::collections::HashSet;

#[unsafe(no_mangle)]
unsafe extern "C" fn node_api_create_object_with_properties(
    env: *const Env,
    prototype: Raw,
    names: *const Raw,
    values: *const Raw,
    count: usize,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| {
        if out.is_null()
            || count > i32::MAX as usize
            || (count != 0 && (names.is_null() || values.is_null()))
        {
            return INVALID;
        }
        let proto = if prototype.is_null() {
            Value::NULL
        } else if let Some(p) = f.get(prototype) {
            p
        } else {
            return INVALID;
        };
        let proto = if proto.is_null() {
            ibex_value::HeapPtr32::NULL
        } else if proto.is_object() {
            proto.as_ptr().unwrap()
        } else {
            return OBJECT;
        };
        let Ok(obj) = alloc_object_with_proto(f.scope.vm(), proto, 4) else {
            return FAILED;
        };
        let target = f.scope.root(Value::from_object(obj));
        for i in 0..count {
            // SAFETY: The addon supplies count entries in each array. Only
            // handles survive the allocations made by the preceding entry.
            let (name, value) = unsafe { (*names.add(i), *values.add(i)) };
            let Some(key) = f.get(name) else {
                return INVALID;
            };
            if !key.is_string() && !key.is_symbol() {
                return NAME;
            }
            let atom = match ibex_vm::to_property_key_atom(f.scope.vm(), key) {
                Ok(atom) => atom,
                Err(e) => return f.finish(Err(e), ptr::null_mut()),
            };
            let Some(value) = f.get(value) else {
                return INVALID;
            };
            let obj = f.scope.get_ptr(target);
            // Define an own data property even for "__proto__" or an inherited setter.
            if put_own_prop_unchecked(f.scope.vm(), obj, atom, value).is_err() {
                return FAILED;
            }
        }
        f.finish(Ok(f.scope.get(target)), out)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn node_api_set_prototype(env: *const Env, object: Raw, proto: Raw) -> Status {
    with_frame(env, |f| {
        let (Some(value), Some(_)) = (f.get(object), f.get(proto)) else {
            return INVALID;
        };
        let obj = match to_object(f.scope.vm(), value) {
            Ok(obj) => obj,
            Err(e) => return f.finish(Err(e), ptr::null_mut()),
        };
        let proto = f.get(proto).unwrap();
        if !proto.is_object() && !proto.is_null() {
            return OK;
        }
        // A rejected native prototype change reports napi_generic_failure.
        match call_builtin(
            f.scope.vm(),
            BuiltinId::ReflectSetPrototypeOf,
            Value::UNDEFINED,
            &[obj, proto],
            0,
        ) {
            Ok(Value::TRUE) => OK,
            Ok(_) => FAILED,
            Err(_) => {
                // Node reports failure without leaving the trap exception pending.
                clear_caught_exception(f.scope.vm());
                FAILED
            }
        }
    })
}

fn integrity(env: *const Env, object: Raw, freeze: bool) -> Status {
    with_frame(env, |f| {
        let Some(value) = f.get(object) else {
            return INVALID;
        };
        let vm = f.scope.vm();
        let result = to_object(vm, value)
            .and_then(|obj| ibex_vm::object_es2024::set_integrity_level(vm, obj, freeze));
        f.finish(result, ptr::null_mut())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_object_freeze(env: *const Env, object: Raw) -> Status {
    integrity(env, object, true)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_object_seal(env: *const Env, object: Raw) -> Status {
    integrity(env, object, false)
}

fn delete(f: &mut Frame<'_>, obj: Value, key: Value, out: *mut bool) -> Status {
    let key = f.scope.root(key);
    let obj = match to_object(f.scope.vm(), obj) {
        Ok(v) => v,
        Err(e) => return f.finish(Err(e), ptr::null_mut()),
    };
    let key = f.scope.get(key);
    match call_builtin(
        f.scope.vm(),
        BuiltinId::ReflectDelete,
        Value::UNDEFINED,
        &[obj, key],
        0,
    ) {
        Ok(result) => {
            // Deletion is observable even if the caller discards its result.
            if !out.is_null() {
                unsafe { out.write(result == Value::TRUE) };
            }
            OK
        }
        Err(e) => f.finish(Err(e), ptr::null_mut()),
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_delete_property(
    env: *const Env,
    object: Raw,
    key: Raw,
    out: *mut bool,
) -> Status {
    with_frame(env, |f| {
        let (Some(obj), Some(key)) = (f.get(object), f.get(key)) else {
            return INVALID;
        };
        delete(f, obj, key, out)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_delete_element(
    env: *const Env,
    object: Raw,
    index: u32,
    out: *mut bool,
) -> Status {
    with_frame(env, |f| {
        let Some(obj) = f.get(object) else {
            return INVALID;
        };
        delete(f, obj, Value::from_f64(index.into()), out)
    })
}

const WRITABLE: u32 = 1;
const ENUMERABLE: u32 = 2;
const CONFIGURABLE: u32 = 4;
const SKIP_STRINGS: u32 = 8;
const SKIP_SYMBOLS: u32 = 16;

#[derive(PartialEq)]
enum KeyState {
    Include,
    Hidden,
    Absent,
}

fn matches_filter(vm: &mut Vm, obj: Value, key: Value, filter: u32) -> Result<KeyState, Value> {
    if filter == 0 {
        return Ok(KeyState::Include);
    }
    let desc = builtin_get_own_property_descriptor(vm, obj, key)?;
    if desc.is_undefined() {
        return Ok(KeyState::Absent);
    }
    let fields = [
        (WRITABLE, vm.wk.writable),
        (ENUMERABLE, vm.wk.enumerable),
        (CONFIGURABLE, vm.wk.configurable),
    ];
    let mut scope = vm.root_scope();
    let desc = scope.root(desc);
    for (bit, atom) in fields {
        if filter & bit != 0 {
            if bit == WRITABLE {
                // Accessor descriptors have no own writable field. Never read
                // through to an inherited writable getter in this case.
                let p = scope
                    .vm()
                    .get_atom_str_cell(atom)
                    .map_err(|_| scope.vm().make_range_error("Out of memory"))?;
                let d = scope.get(desc);
                if !ibex_vm::descriptor::has_own_property(scope.vm(), d, Value::from_string(p)) {
                    continue;
                }
            }
            let d = scope.get(desc);
            if get_prop_result(scope.vm(), d, atom, None)? == Value::FALSE {
                return Ok(KeyState::Hidden);
            }
        }
    }
    Ok(KeyState::Include)
}

fn property_names(
    vm: &mut Vm,
    value: Value,
    own: bool,
    filter: u32,
    strings: bool,
) -> Result<Value, Value> {
    let obj = to_object(vm, value)?;
    let mut scope = vm.root_scope();
    let current = scope.root(obj);
    let arr = alloc_array(scope.vm(), 4, ibex_heap::ElementsKind::PackedValues)
        .map_err(|_| scope.vm().make_range_error("Out of memory"))?;
    let result = scope.root(Value::from_object(arr));
    let mut seen = HashSet::new();
    let mut hidden_proxy_indices = HashSet::new();
    let keys = scope.root(Value::UNDEFINED);
    // Bound adversarial getPrototypeOf traps, including those that manufacture
    // a fresh proxy on each call.
    for _ in 0..1024 {
        let obj = scope.get(current);
        let list = call_builtin(
            scope.vm(),
            BuiltinId::ReflectOwnKeys,
            Value::UNDEFINED,
            &[obj],
            0,
        )?;
        scope.set(keys, list);
        let vm = scope.vm_ref();
        let obj = scope.get(current);
        let proxy = ibex_vm::proxy::is_proxy(vm, obj);
        let string_len = ibex_vm::es2024_ops::unbox_primitive(vm, obj)
            .filter(|v| v.is_string())
            .map_or(0, |s| {
                // SAFETY: This is a live boxed string. Only its UTF-16 length
                // is used, and no allocation intervenes while reading it.
                unsafe { ibex_vm::string::string_parts(&vm.heap, s.as_ptr().unwrap()).2 }
            });
        // Sealing an array changes its reported descriptors, but the native
        // enumerator still includes dense elements. Explicit descriptors go
        // through the attribute checks below, even at numeric keys.
        let dense = ibex_vm::array_generic::is_array_cell(vm, obj)
            .filter(|p| {
                filter & (WRITABLE | CONFIGURABLE) != 0
                    && ibex_vm::descriptor::is_object_sealed(vm, *p)
            })
            .map(|p| ibex_vm::array::array_dense_indices(vm, p));
        let len = array_len(vm, scope.get_ptr(keys));
        for i in 0..len {
            let key = array_get(scope.vm_ref(), scope.get_ptr(keys), i);
            let symbol = key.is_symbol();
            if filter & (if symbol { SKIP_SYMBOLS } else { SKIP_STRINGS }) != 0 {
                continue;
            }
            let atom = ibex_vm::to_property_key_atom(scope.vm(), key)?;
            if seen.contains(&atom) || (proxy && hidden_proxy_indices.contains(&atom)) {
                continue;
            }
            let index = if symbol {
                None
            } else {
                parse_array_index_str(scope.vm_ref().roots.atoms.get_str(atom))
            };
            // Native string indices are elements for enumeration. A proxy's
            // ownKeys result needs descriptors only for the enumerable filter.
            let mask = if index.is_some_and(|i| {
                i < string_len
                    || dense
                        .as_ref()
                        .is_some_and(|d| d.binary_search(&(i as usize)).is_ok())
            }) {
                0
            } else if proxy {
                ENUMERABLE
            } else {
                WRITABLE | ENUMERABLE | CONFIGURABLE
            };
            let obj = scope.get(current);
            let key = array_get(scope.vm_ref(), scope.get_ptr(keys), i);
            let state = matches_filter(scope.vm(), obj, key, filter & mask)?;
            if state == KeyState::Absent {
                continue;
            }
            if !own {
                // Filtered own keys shadow inherited keys. Node distinguishes
                // a hidden proxy string "0" from a prototype's numeric index 0.
                if proxy && state == KeyState::Hidden && index.is_some() {
                    hidden_proxy_indices.insert(atom);
                } else {
                    seen.insert(atom);
                }
            }
            if state == KeyState::Hidden {
                continue;
            }
            let key = match index {
                Some(i) if !strings => Value::from_f64(i.into()),
                _ => array_get(scope.vm_ref(), scope.get_ptr(keys), i),
            };
            let arr = scope.get_ptr(result);
            array_push(scope.vm(), arr, key)
                .map_err(|_| scope.vm().make_range_error("Out of memory"))?;
        }
        if own {
            return Ok(scope.get(result));
        }
        let obj = scope.get(current);
        let proto = call_builtin(
            scope.vm(),
            BuiltinId::ReflectGetProto,
            Value::UNDEFINED,
            &[obj],
            0,
        )?;
        if proto.is_null() {
            return Ok(scope.get(result));
        }
        scope.set(current, proto);
    }
    Err(scope
        .vm()
        .make_range_error("Maximum call stack size exceeded"))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_all_property_names(
    env: *const Env,
    object: Raw,
    mode: u32,
    filter: u32,
    conversion: u32,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| {
        let Some(value) = f.get(object) else {
            return INVALID;
        };
        if out.is_null() || mode > 1 || conversion > 1 {
            return INVALID;
        }
        let result = property_names(f.scope.vm(), value, mode == 1, filter, conversion == 1);
        f.finish(result, out)
    })
}
