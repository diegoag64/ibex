//! @ref LLP 0019.003#61-native-addons — Node-API value conversions and property descriptors.
use super::*;
use ibex_vm::object::{alloc_object_with_proto, put_own_prop_unchecked};

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_typeof(env: *const Env, value: Raw, out: *mut i32) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let Some(v) = f.get(value) else {
            return INVALID;
        };
        let kind = if v.is_undefined() {
            0
        } else if v.is_null() {
            1
        } else if v.is_bool() {
            2
        } else if v.is_number() {
            3
        } else if v.is_string() {
            4
        } else if v.is_symbol() {
            5
        } else if v.is_bigint() {
            9
        } else if ibex_vm::proxy::is_callable(f.scope.vm_ref(), v) {
            7
        } else {
            6
        };
        unsafe { out.write(kind) };
        OK
    })
}

fn primitive(env: *const Env, value: Value, out: *mut Raw) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        f.finish(Ok(value), out)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_undefined(env: *const Env, out: *mut Raw) -> Status {
    primitive(env, Value::UNDEFINED, out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_null(env: *const Env, out: *mut Raw) -> Status {
    primitive(env, Value::NULL, out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_global(env: *const Env, out: *mut Raw) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let global = f.scope.vm_ref().roots.intrinsics.global_obj;
        f.finish(Ok(Value::from_object(global)), out)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_value_bool(env: *const Env, value: Raw, out: *mut bool) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let Some(v) = f.get(value) else {
            return INVALID;
        };
        let Some(b) = v.as_bool() else {
            return 7;
        };
        unsafe { out.write(b) };
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_double(env: *const Env, value: f64, out: *mut Raw) -> Status {
    primitive(env, Value::from_f64(value), out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_int32(env: *const Env, value: i32, out: *mut Raw) -> Status {
    primitive(env, Value::from_f64(value as f64), out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_uint32(env: *const Env, value: u32, out: *mut Raw) -> Status {
    primitive(env, Value::from_f64(value as f64), out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_int64(env: *const Env, value: i64, out: *mut Raw) -> Status {
    primitive(env, Value::from_f64(value as f64), out)
}

fn number<T>(env: *const Env, value: Raw, out: *mut T, convert: fn(f64) -> T) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let Some(v) = f.get(value) else {
            return INVALID;
        };
        let Some(n) = v.as_f64() else {
            return NUMBER;
        };
        unsafe { out.write(convert(n)) };
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_value_double(env: *const Env, value: Raw, out: *mut f64) -> Status {
    number(env, value, out, |x| x)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_value_int32(env: *const Env, value: Raw, out: *mut i32) -> Status {
    number(env, value, out, to_int32)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_value_uint32(env: *const Env, value: Raw, out: *mut u32) -> Status {
    number(env, value, out, |x| to_int32(x) as u32)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_value_int64(env: *const Env, value: Raw, out: *mut i64) -> Status {
    number(
        env,
        value,
        out,
        |x| if x.is_finite() { x as i64 } else { 0 },
    )
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_object(env: *const Env, out: *mut Raw) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let vm = f.scope.vm();
        let Ok(ptr) = alloc_object_with_proto(vm, vm.roots.intrinsics.object_proto, 4) else {
            return FAILED;
        };
        f.finish(Ok(Value::from_object(ptr)), out)
    })
}

#[repr(C)]
struct Property {
    utf8_name: *const c_char,
    name: Raw,
    method: Option<Callback>,
    getter: Option<Callback>,
    setter: Option<Callback>,
    value: Raw,
    attrs: u32,
    data: Raw,
}

// Build an ordinary descriptor and leave validation, accessors and proxy traps
// to Object.defineProperty. Each call can reenter JS or relocate the receiver.
fn define(f: &mut Frame<'_>, object: Raw, p: &Property) -> Status {
    let name = utf8(p.utf8_name, usize::MAX);
    let key = if let Some(name) = &name {
        match alloc_str_val(f.scope.vm(), name) {
            Ok(v) => f.local(v),
            Err(e) => return f.finish(Err(e), ptr::null_mut()),
        }
    } else {
        if !f
            .get(p.name)
            .is_some_and(|v| v.is_string() || v.is_symbol())
        {
            return 4;
        }
        p.name
    };
    let Ok(desc) = alloc_object_with_proto(f.scope.vm(), ibex_value::HeapPtr32::NULL, 4) else {
        return FAILED;
    };
    let desc = f.scope.root(Value::from_object(desc));
    let accessor = p.getter.is_some() || p.setter.is_some();
    for (field, callback) in [
        ("get", p.getter),
        ("set", p.setter),
        ("value", p.method),
        ("writable", None),
        ("enumerable", None),
        ("configurable", None),
    ] {
        let value = match field {
            "writable" if accessor => continue,
            "writable" => Value::from_bool(p.attrs & 1 != 0),
            "enumerable" => Value::from_bool(p.attrs & 2 != 0),
            "configurable" => Value::from_bool(p.attrs & 4 != 0),
            "value" if accessor => continue,
            "get" | "set" if !accessor => continue,
            _ => {
                if let Some(cb) = callback {
                    let Some(value) = function(f, name.as_deref().unwrap_or(""), cb, p.data) else {
                        return FAILED;
                    };
                    value
                } else if field == "value" && !p.value.is_null() {
                    let Some(v) = f.get(p.value) else {
                        return INVALID;
                    };
                    v
                } else {
                    Value::UNDEFINED
                }
            }
        };
        let d = f.scope.get_ptr(desc);
        let vm = f.scope.vm();
        let atom = vm.roots.atoms.intern(field);
        if put_own_prop_unchecked(vm, d, atom, value).is_err() {
            return FAILED;
        }
    }
    let (Some(obj), Some(key)) = (f.get(object), f.get(key)) else {
        return INVALID;
    };
    let descriptor = f.scope.get(desc);
    let result = ibex_vm::descriptor::builtin_define_property(f.scope.vm(), obj, key, descriptor);
    f.finish(result, ptr::null_mut())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_define_properties(
    env: *const Env,
    object: Raw,
    count: usize,
    properties: *const Property,
) -> Status {
    with_frame(env, |f| {
        if count > 0 && properties.is_null() {
            return INVALID;
        }
        let Some(obj) = f.get(object) else {
            return INVALID;
        };
        if !obj.is_object() {
            return OBJECT;
        }
        for i in 0..count {
            let status = define(f, object, unsafe { &*properties.add(i) });
            if status != OK {
                return status;
            }
        }
        OK
    })
}
