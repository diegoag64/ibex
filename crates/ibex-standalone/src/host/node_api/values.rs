//! @ref LLP 0019.003#61-native-addons — Node-API value conversions and property descriptors.
use super::*;
use ibex_vm::builtins::{BuiltinId, call_builtin};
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
        } else if lifetime::is_external(f, v) {
            8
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
            return NAME;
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

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_define_class(
    env: *const Env,
    name: *const c_char,
    length: usize,
    constructor: Option<Callback>,
    data: Raw,
    count: usize,
    properties: *const Property,
    out: *mut Raw,
) -> Status {
    use ibex_vm::{
        object::put_own_prop_with_attrs,
        shape::{PROP_CONFIGURABLE, PROP_WRITABLE},
    };
    with_frame(env, |f| {
        let (Some(name), Some(cb)) = (utf8(name, length), constructor) else {
            return INVALID;
        };
        if out.is_null() || (count > 0 && properties.is_null()) {
            return INVALID;
        }
        let Some(ctor) = function(f, &name, cb, data) else {
            return FAILED;
        };
        let ctor = f.local(ctor);
        let vm = f.scope.vm();
        let Ok(ptr) = alloc_object_with_proto(vm, vm.roots.intrinsics.object_proto, 4) else {
            return FAILED;
        };
        let proto = f.local(Value::from_object(ptr));
        for (obj, key, val, attrs) in [
            (
                proto,
                "constructor",
                ctor,
                PROP_WRITABLE | PROP_CONFIGURABLE,
            ),
            (ctor, "prototype", proto, PROP_WRITABLE),
        ] {
            let ptr = f.get(obj).unwrap().as_ptr().unwrap();
            let v = f.get(val).unwrap();
            let vm = f.scope.vm();
            let atom = vm.roots.atoms.intern(key);
            if put_own_prop_with_attrs(vm, ptr, atom, v, attrs).is_err() {
                return FAILED;
            }
        }
        for i in 0..count {
            let p = unsafe { &*properties.add(i) };
            let obj = if p.attrs & (1 << 10) != 0 {
                ctor
            } else {
                proto
            };
            let status = define(f, obj, p);
            if status != OK {
                return status;
            }
        }
        unsafe { out.write(ctor) };
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_new_target(env: *const Env, info: Raw, out: *mut Raw) -> Status {
    with_frame(env, |f| {
        if f.env.active.get() != info || out.is_null() {
            return INVALID;
        }
        let target = f
            .target
            .map_or(ptr::null_mut(), |h| f.local(f.scope.get(h)));
        unsafe { out.write(target) };
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_new_instance(
    env: *const Env,
    ctor: Raw,
    argc: usize,
    argv: *const Raw,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| {
        if out.is_null() || (argc > 0 && argv.is_null()) {
            return INVALID;
        }
        let Some(ctor) = f.get(ctor) else {
            return INVALID;
        };
        let mut args = Vec::new();
        if args.try_reserve_exact(argc).is_err() {
            return FAILED;
        }
        for i in 0..argc {
            let Some(v) = f.get(unsafe { argv.add(i).read() }) else {
                return INVALID;
            };
            args.push(v);
        }
        let result = ibex_vm::construct_value(f.scope.vm(), ctor, &args);
        f.finish(result, out)
    })
}

fn unary(env: *const Env, value: Raw, out: *mut Raw, op: BuiltinId) -> Status {
    with_frame(env, |f| {
        let Some(v) = f.get(value) else { return INVALID };
        if out.is_null() {
            return INVALID;
        }
        if matches!(op, BuiltinId::Eval) && !v.is_string() {
            return STRING;
        }
        // Node-API reads a proxy's native prototype without invoking its JS trap.
        if matches!(op, BuiltinId::ObjectGetProto) && ibex_vm::proxy::is_proxy(f.scope.vm_ref(), v) {
            return f.finish(Ok(Value::NULL), out);
        }
        let result = call_builtin(f.scope.vm(), op, Value::UNDEFINED, &[v], 0);
        f.finish(result, out)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_coerce_to_bool(env: *const Env, value: Raw, out: *mut Raw) -> Status {
    unary(env, value, out, BuiltinId::BooleanCtor)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_prototype(env: *const Env, value: Raw, out: *mut Raw) -> Status {
    unary(env, value, out, BuiltinId::ObjectGetProto)
}

// @ref LLP 0019.003#61-native-addons — include enumerable prototype
// properties and return indices as strings, just like for-in.
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_property_names(env: *const Env, value: Raw, out: *mut Raw) -> Status {
    with_frame(env, |f| {
        let Some(v) = f.get(value) else { return INVALID };
        if out.is_null() {
            return INVALID;
        }
        let vm = f.scope.vm();
        let result = ibex_vm::es2024_ops::to_object(vm, v).and_then(|obj| {
            call_builtin(vm, BuiltinId::ForInKeys, Value::UNDEFINED, &[obj], 0)
        });
        f.finish(result, out)
    })
}

// @ref LLP 0019.003#61-native-addons — script requests share the realm's eval policy.
// A trusted source host evaluates the script in the global environment.
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_run_script(env: *const Env, script: Raw, out: *mut Raw) -> Status {
    unary(env, script, out, BuiltinId::Eval)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_coerce_to_string(env: *const Env, value: Raw, out: *mut Raw) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let Some(v) = f.get(value) else {
            return INVALID;
        };
        if v.is_string() {
            return f.finish(Ok(v), out);
        }
        let vm = f.scope.vm();
        let result = ibex_vm::coerce::to_string_val(vm, v).and_then(|s| alloc_str_val(vm, &s));
        f.finish(result, out)
    })
}

fn error(
    env: *const Env,
    code: Raw,
    message: Raw,
    out: *mut Raw,
    create: fn(&mut Vm, &str) -> Value,
) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let Some(v) = f.get(message) else {
            return INVALID;
        };
        if !v.is_string() || (!code.is_null() && !f.get(code).is_some_and(|v| v.is_string())) {
            return STRING;
        }
        let vm = f.scope.vm();
        let Ok(msg) = ibex_vm::coerce::to_string_val(vm, v) else {
            return FAILED;
        };
        let e = create(vm, &msg);
        let Some(ptr) = e.as_ptr().filter(|_| e.is_object()) else {
            return FAILED;
        };
        let err = f.local(e);
        if let Some(value) = f.get(code) {
            let vm = f.scope.vm();
            let atom = vm.roots.atoms.intern("code");
            if put_own_prop_unchecked(vm, ptr, atom, value).is_err() {
                return FAILED;
            }
        }
        unsafe { out.write(err) };
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_error(
    env: *const Env,
    code: Raw,
    msg: Raw,
    out: *mut Raw,
) -> Status {
    error(env, code, msg, out, throw_io)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_type_error(
    env: *const Env,
    code: Raw,
    msg: Raw,
    out: *mut Raw,
) -> Status {
    error(env, code, msg, out, Vm::make_type_error)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_range_error(
    env: *const Env,
    code: Raw,
    msg: Raw,
    out: *mut Raw,
) -> Status {
    error(env, code, msg, out, Vm::make_range_error)
}

fn predicate(env: *const Env, value: Raw, out: *mut bool, check: fn(&Vm, Value) -> bool) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let Some(v) = f.get(value) else {
            return INVALID;
        };
        unsafe { out.write(check(f.scope.vm_ref(), v)) };
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_is_error(env: *const Env, value: Raw, out: *mut bool) -> Status {
    predicate(env, value, out, |vm, mut v| {
        if !v.is_object() {
            return false;
        }
        // The VM represents built-in errors as objects with Error prototypes.
        for _ in 0..256 {
            let proto = ibex_vm::es2024_ops::prototype_of(vm, v);
            if proto.is_null() {
                return false;
            }
            if proto == vm.roots.intrinsics.error_proto {
                return true;
            }
            v = Value::from_object(proto);
        }
        false
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_is_buffer(env: *const Env, value: Raw, out: *mut bool) -> Status {
    predicate(env, value, out, |vm, v| buffer(vm, v).is_some())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_array_with_length(
    env: *const Env,
    length: usize,
    out: *mut Raw,
) -> Status {
    use ibex_vm::array::{alloc_array, array_set_length};
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let Ok(len) = u32::try_from(length) else {
            return INVALID;
        };
        let vm = f.scope.vm();
        let Ok(a) = alloc_array(vm, 4, ibex_heap::ElementsKind::HoleyValues) else {
            return FAILED;
        };
        let arr = f.local(Value::from_object(a));
        if array_set_length(f.scope.vm(), a, len).is_err() {
            return FAILED;
        }
        unsafe { out.write(arr) };
        OK
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_array(env: *const Env, out: *mut Raw) -> Status {
    unsafe { napi_create_array_with_length(env, 0, out) }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_is_array(env: *const Env, value: Raw, out: *mut bool) -> Status {
    predicate(env, value, out, |vm, v| {
        ibex_vm::array_generic::is_array_cell(vm, v).is_some()
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_array_length(env: *const Env, value: Raw, out: *mut u32) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let Some(v) = f.get(value) else {
            return INVALID;
        };
        let vm = f.scope.vm_ref();
        let Some(a) = ibex_vm::array_generic::is_array_cell(vm, v) else {
            return 8;
        };
        unsafe { out.write(ibex_vm::array::array_len(vm, a) as u32) };
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_set_element(env: *const Env, obj: Raw, index: u32, value: Raw) -> Status {
    with_frame(env, |f| {
        let (Some(obj), Some(v)) = (f.get(obj), f.get(value)) else {
            return INVALID;
        };
        if !obj.is_object() {
            return OBJECT;
        }
        let result = ibex_vm::array_generic::elem_set(f.scope.vm(), obj, index.into(), v);
        f.finish(result.map(|_| Value::UNDEFINED), ptr::null_mut())
    })
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_element(
    env: *const Env,
    obj: Raw,
    index: u32,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let Some(obj) = f.get(obj) else {
            return INVALID;
        };
        if !obj.is_object() {
            return OBJECT;
        }
        let result = ibex_vm::array_generic::elem_get(f.scope.vm(), obj, index.into());
        f.finish(result, out)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_coerce_to_object(env: *const Env, value: Raw, out: *mut Raw) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let Some(value) = f.get(value) else {
            return INVALID;
        };
        let result = ibex_vm::es2024_ops::to_object(f.scope.vm(), value);
        f.finish(result, out)
    })
}

// @ref LLP 0019.003#61-native-addons — Node requires a function even
// when a non-callable object defines its own Symbol.hasInstance.
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_instanceof(
    env: *const Env,
    value: Raw,
    constructor: Raw,
    out: *mut bool,
) -> Status {
    with_frame(env, |f| {
        let (Some(lhs), Some(rhs)) = (f.get(value), f.get(constructor)) else {
            return INVALID;
        };
        if out.is_null() {
            return INVALID;
        }
        if rhs.is_undefined() || rhs.is_null() {
            let err = f.scope.vm().make_type_error("Cannot convert undefined or null to object");
            f.finish(Err(err), ptr::null_mut());
            return OBJECT;
        }
        if !ibex_vm::proxy::is_callable(f.scope.vm_ref(), rhs) {
            let err = f.scope.vm().make_type_error("Constructor must be a function");
            if raise(f, err, Some("ERR_NAPI_CONS_FUNCTION")) != OK {
                return FAILED;
            }
            return 5; // napi_function_expected
        }
        match ibex_vm::object_es2024::es2024_instanceof(f.scope.vm(), lhs, rhs) {
            Ok(result) => {
                unsafe { out.write(result) };
                OK
            }
            Err(err) => {
                f.finish(Err(err), ptr::null_mut());
                FAILED
            }
        }
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_strict_equals(
    env: *const Env,
    lhs: Raw,
    rhs: Raw,
    out: *mut bool,
) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let (Some(a), Some(b)) = (f.get(lhs), f.get(rhs)) else {
            return INVALID;
        };
        unsafe { out.write(ibex_vm::object::js_strict_eq(f.scope.vm_ref(), a, b)) }
        OK
    })
}

fn with_key(
    env: *const Env,
    object: Raw,
    key: Raw,
    op: impl FnOnce(&mut Frame<'_>, Value, u32) -> Status,
) -> Status {
    with_frame(env, |f| {
        let (Some(obj), Some(_)) = (f.get(object), f.get(key)) else {
            return INVALID;
        };
        let obj = match ibex_vm::es2024_ops::to_object(f.scope.vm(), obj) {
            Ok(v) => f.scope.root(v),
            Err(e) => return f.finish(Err(e), ptr::null_mut()),
        };
        // Key coercion can re-enter JS. Reload all locals after it returns.
        let key = f.get(key).unwrap();
        match ibex_vm::to_property_key_atom(f.scope.vm(), key) {
            Ok(atom) => op(f, f.scope.get(obj), atom),
            Err(e) => f.finish(Err(e), ptr::null_mut()),
        }
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_property(
    env: *const Env,
    object: Raw,
    key: Raw,
    out: *mut Raw,
) -> Status {
    if out.is_null() {
        return with_frame(env, |_| INVALID);
    }
    with_key(env, object, key, |f, obj, atom| {
        let result = get_prop_result(f.scope.vm(), obj, atom, None);
        f.finish(result, out)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_set_property(
    env: *const Env,
    object: Raw,
    key: Raw,
    value: Raw,
) -> Status {
    with_key(env, object, key, |f, obj, atom| {
        let Some(value) = f.get(value) else {
            return INVALID;
        };
        let result = put_prop_with_ic(f.scope.vm(), obj, atom, value, None);
        f.finish(result.map(|_| Value::UNDEFINED), ptr::null_mut())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_has_own_property(
    env: *const Env,
    object: Raw,
    key: Raw,
    out: *mut bool,
) -> Status {
    with_frame(env, |f| {
        let (Some(obj), Some(name)) = (f.get(object), f.get(key)) else { return INVALID };
        if out.is_null() {
            return INVALID;
        }
        if !name.is_string() && !name.is_symbol() {
            return NAME;
        }
        match call_builtin(f.scope.vm(), BuiltinId::ObjectHasOwn, Value::UNDEFINED, &[obj, name], 0) {
            Ok(value) => {
                unsafe { out.write(value.as_bool() == Some(true)) };
                OK
            }
            Err(err) => f.finish(Err(err), ptr::null_mut()),
        }
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_has_property(
    env: *const Env,
    object: Raw,
    key: Raw,
    out: *mut bool,
) -> Status {
    if out.is_null() {
        return with_frame(env, |_| INVALID);
    }
    with_key(env, object, key, |f, obj, atom| has_property(f, obj, atom, out))
}

fn has_property(f: &mut Frame<'_>, obj: Value, atom: u32, out: *mut bool) -> Status {
    match ibex_vm::object_es2024::has_prop_result(f.scope.vm(), obj, atom) {
        Ok(has) => {
            unsafe { out.write(has) };
            OK
        }
        Err(e) => f.finish(Err(e), ptr::null_mut()),
    }
}

fn has_key(env: *const Env, object: Raw, key: &str, out: *mut bool) -> Status {
    if out.is_null() {
        return with_frame(env, |_| INVALID);
    }
    with_frame(env, |f| {
        let Some(value) = f.get(object) else { return INVALID };
        let atom = f.scope.vm().roots.atoms.intern(key);
        match ibex_vm::es2024_ops::to_object(f.scope.vm(), value) {
            Ok(obj) => has_property(f, obj, atom, out),
            Err(err) => f.finish(Err(err), ptr::null_mut()),
        }
    })
}

// @ref LLP 0019.003#61-native-addons — a native option check can see
// inherited fields and proxy traps without invoking an accessor.
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_has_named_property(
    env: *const Env,
    object: Raw,
    name: *const c_char,
    out: *mut bool,
) -> Status {
    let Some(key) = utf8(name, usize::MAX) else {
        return with_frame(env, |_| INVALID);
    };
    has_key(env, object, &key, out)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_has_element(
    env: *const Env,
    object: Raw,
    index: u32,
    out: *mut bool,
) -> Status {
    has_key(env, object, &index.to_string(), out)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_is_typedarray(env: *const Env, value: Raw, out: *mut bool) -> Status {
    predicate(env, value, out, |vm, v| {
        v.is_object()
            && unsafe {
                (*vm.heap.ptr_to_raw(v.as_ptr().unwrap()).cast::<CellHeader>()).kind()
                    == Some(CellKind::TypedArray)
            }
    })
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
        let Some(v) = f.get(value) else {
            return INVALID;
        };
        let vm = f.scope.vm_ref();
        let Some(view) = typed_array(vm, v) else {
            return INVALID;
        };
        let ab = view.buffer;
        unsafe {
            if !data.is_null() {
                let Some((start, _)) = buffer(vm, v) else {
                    return INVALID;
                };
                data.write(start.cast());
            }
            if !kind.is_null() {
                // Only the first two type tags differ between Ibex and N-API.
                kind.write(match view.header.aux() {
                    0 => 1,
                    1 => 0,
                    n => i32::from(n),
                });
            }
            if !len.is_null() {
                len.write(view.header.extra as usize);
            }
            if !offset.is_null() {
                offset.write(view.byte_offset as usize);
            }
            if !backing.is_null() {
                backing.write(f.local(Value::from_object(ab)));
            }
        }
        OK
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
        let vm = f.scope.vm();
        let ctor = vm.get_global("Buffer");
        let key = vm.roots.atoms.intern("prototype");
        let proto = match get_prop_result(vm, ctor, key, None) {
            Ok(v) if v.is_object() => f.scope.root(v),
            Ok(_) => return FAILED,
            Err(e) => return f.finish(Err(e), ptr::null_mut()),
        };
        let Ok(ptr) = ibex_vm::typed_array::alloc_typed_array(
            f.scope.vm(),
            ibex_heap::TypedArrayKind::Uint8,
            len,
        ) else {
            return FAILED;
        };
        let array = f.scope.root(Value::from_object(ptr));
        let proto = f.scope.get_ptr(proto);
        if let Err(e) = ibex_vm::object::set_prototype_of(f.scope.vm(), ptr, proto) {
            return f.finish(Err(e), ptr::null_mut());
        }
        let array = f.scope.get(array);
        let Some((start, size)) = buffer(f.scope.vm_ref(), array) else {
            return FAILED;
        };
        if size != len {
            return FAILED;
        }
        unsafe {
            if let Some(src) = source
                && len != 0
            {
                ptr::copy_nonoverlapping(src.cast::<u8>(), start, len);
            }
            if !data.is_null() {
                data.write(start.cast());
            }
        }
        f.finish(Ok(array), out)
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

// The writable backing store requires ownership by the heap. Leave ownership
// with the addon so it can take Node-API's explicit create_buffer_copy path.
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_external_buffer(
    env: *const Env,
    _len: usize,
    _data: Raw,
    _finalize: Option<Finalize>,
    _hint: Raw,
    _out: *mut Raw,
) -> Status {
    with_frame(env, |_| 22) // napi_no_external_buffers_allowed
}
