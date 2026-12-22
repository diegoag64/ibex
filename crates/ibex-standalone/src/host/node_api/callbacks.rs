//! @ref LLP 0019.003#61-native-addons — callback contexts and scopes in the source host.
use super::*;
use ibex_vm::HostRoot;

// The loader supplies a private bridge into the same async frames used by
// timers, promises and AsyncLocalStorage. A hook can run arbitrary JS, including
// nested addon calls. Never hold a host or contexts borrow across one.
fn bridge(vm: &mut Vm, method: &str, args: &[Value]) -> Result<Value, Value> {
    let target = super::super::native_state::NativeState::get(vm)
        .and_then(|s| s.addons.as_ref()?.async_bridge.as_ref())
        .and_then(|root| vm.read_host_root(root))
        .ok_or_else(|| throw_io(vm, "Missing native callback bridge"))?;
    let mut scope = vm.root_scope();
    let saved = scope.root_slice(args);
    let key = scope.vm().roots.atoms.intern(method);
    let function = get_prop_result(scope.vm(), target, key, None)?;
    let args: Vec<Value> = (0..args.len()).map(|i| scope.slice_get(saved, i)).collect();
    scope.vm().call_value(function, Value::UNDEFINED, &args)
}

fn context(f: &Frame<'_>, id: Raw) -> Option<Value> {
    if id.is_null() {
        return Some(Value::UNDEFINED);
    }
    let contexts = f.env.contexts.borrow();
    f.scope.vm_ref().read_host_root(contexts.get(&id.addr())?)
}

fn object_error(f: &mut Frame<'_>) -> Status {
    let err = f
        .scope
        .vm()
        .make_type_error("Cannot convert undefined or null to object");
    f.finish(Err(err), ptr::null_mut());
    OBJECT
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_async_init(
    env: *const Env,
    resource: Raw,
    name: Raw,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let Some(name) = f.get(name) else {
            return INVALID;
        };
        let resource = if resource.is_null() {
            Value::UNDEFINED
        } else {
            let Some(v) = f.get(resource) else {
                return INVALID;
            };
            if v.is_null() || v.is_undefined() {
                return object_error(f);
            }
            v
        };
        if name.is_symbol() {
            let err = f
                .scope
                .vm()
                .make_type_error("Cannot convert a Symbol value to a string");
            return f.finish(Err(err), out);
        }
        let Some(id) = work::next_id() else {
            return FAILED;
        };
        let frame = match bridge(f.scope.vm(), "init", &[name, resource]) {
            Ok(v) => v,
            Err(e) => return f.finish(Err(e), out),
        };
        let root = f.scope.vm().pin_host_root(frame, 0);
        f.env.contexts.borrow_mut().insert(id, root);
        unsafe { out.write(ptr::without_provenance_mut(id)) };
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_async_destroy(env: *const Env, id: Raw) -> Status {
    let Some(owner) = (unsafe { owner(env) }) else {
        return INVALID;
    };
    // Finalizers can also run while the VM is being torn down. The root
    // table dies with the realm and no JS hook may run in that case.
    if owner.active.get().is_null() && owner.uv.frame.get().is_null() {
        let removed = owner.contexts.borrow_mut().remove(&id.addr());
        return owner.record(if removed.is_some() { OK } else { INVALID });
    }
    with_pending(env, |f| {
        let Some(root) = f.env.contexts.borrow_mut().remove(&id.addr()) else {
            return INVALID;
        };
        let vm = f.scope.vm();
        let frame = vm.read_host_root(&root);
        vm.unpin_host_root(root);
        let Some(frame) = frame else { return INVALID };
        let result = bridge(vm, "destroy", &[frame]);
        f.finish(result, ptr::null_mut())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_call_function(
    env: *const Env,
    recv: Raw,
    func: Raw,
    argc: usize,
    argv: *const Raw,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| call(f, None, recv, func, argc, argv, out))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_make_callback(
    env: *const Env,
    id: Raw,
    recv: Raw,
    func: Raw,
    argc: usize,
    argv: *const Raw,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| {
        let Some(frame) = context(f, id) else {
            return INVALID;
        };
        call(f, Some(frame), recv, func, argc, argv, out)
    })
}

fn call(
    f: &mut Frame<'_>,
    frame: Option<Value>,
    recv: Raw,
    func: Raw,
    argc: usize,
    argv: *const Raw,
    out: *mut Raw,
) -> Status {
    if argc > 0 && argv.is_null() {
        return INVALID;
    }
    let (Some(this), Some(function)) = (f.get(recv), f.get(func)) else {
        return INVALID;
    };
    if !ibex_vm::proxy::is_callable(f.scope.vm_ref(), function) {
        return if frame.is_some() { INVALID } else { 5 };
    }
    let mut args = Vec::new();
    if let Some(frame) = frame {
        if this.is_null() || this.is_undefined() {
            return object_error(f);
        }
        args.extend([frame, this, function]);
    }
    if args.try_reserve_exact(argc).is_err() {
        return FAILED;
    }
    for i in 0..argc {
        let Some(arg) = f.get(unsafe { argv.add(i).read() }) else {
            return INVALID;
        };
        args.push(arg);
    }
    let vm = f.scope.vm();
    let result = if frame.is_some() {
        bridge(vm, "call", &args)
    } else {
        vm.call_value(function, this, &args)
    };
    f.finish(result, out)
}

// A callback scope can surround multiple C-to-JS calls and handle scopes.
// Its restoration record lives independently of their local handles.
pub(super) struct Scope {
    id: usize,
    saved: HostRoot,
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_open_callback_scope(
    env: *const Env,
    _resource: Raw,
    id: Raw,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| {
        if id.is_null() || out.is_null() {
            return INVALID;
        }
        let Some(frame) = context(f, id) else {
            return INVALID;
        };
        let Some(id) = work::next_id() else {
            return FAILED;
        };
        let saved = match bridge(f.scope.vm(), "open", &[frame]) {
            Ok(v) => f.scope.vm().pin_host_root(v, 0),
            Err(e) => return f.finish(Err(e), out),
        };
        f.callback_scopes.push(Scope { id, saved });
        unsafe { out.write(ptr::without_provenance_mut(id)) };
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_close_callback_scope(env: *const Env, id: Raw) -> Status {
    with_pending(env, |f| {
        if id.is_null() {
            return INVALID;
        }
        if f.callback_scopes.last().is_none_or(|s| s.id != id.addr()) {
            return 14;
        }
        close(f)
    })
}

fn close(f: &mut Frame<'_>) -> Status {
    let scope = f.callback_scopes.pop().unwrap();
    let vm = f.scope.vm();
    let saved = vm.read_host_root(&scope.saved);
    vm.unpin_host_root(scope.saved);
    let Some(saved) = saved else { return INVALID };
    let failed = Value::from_bool(f.exception.is_some());
    let result = bridge(vm, "close", &[saved, failed]);
    f.finish(result, ptr::null_mut())
}

pub(super) fn unwind(f: &mut Frame<'_>) {
    while !f.callback_scopes.is_empty() {
        close(f);
    }
}
