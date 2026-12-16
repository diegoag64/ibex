//! @ref LLP 0019.003#61-native-addons — persistent references and native object ownership.
use super::*;
use ibex_vm::{HostRoot, VmError};

#[derive(Default)]
pub(super) struct State {
    references: RefCell<HashMap<usize, Reference>>,
    bindings: RefCell<Vec<Binding>>,
    external_bytes: Cell<i64>,
}

struct Reference {
    root: HostRoot,
    count: u32,
}

fn weak_target(vm: &Vm, root: &HostRoot) -> Option<Value> {
    vm.deref_weak_ref(vm.read_host_root(root)?)
}

impl Reference {
    fn read(&self, vm: &Vm) -> Option<Value> {
        if self.count == 0 {
            weak_target(vm, &self.root)
        } else {
            vm.read_host_root(&self.root)
        }
    }
}

fn reference(f: &mut Frame<'_>, value: Value, count: u32, out: *mut Raw) -> Status {
    if out.is_null() || !(value.is_object() || value.is_symbol()) {
        return INVALID;
    }
    let Some(id) = f.env.next_id.get().checked_add(1) else {
        return FAILED;
    };
    let vm = f.scope.vm();
    let target = if count == 0 {
        let Ok(weak) = vm.alloc_weak_ref(value) else {
            return FAILED;
        };
        weak
    } else {
        value
    };
    let root = vm.pin_host_root(target, 0);
    f.env.next_id.set(id);
    f.env
        .lifetime
        .references
        .borrow_mut()
        .insert(id, Reference { root, count });
    unsafe { out.write(ptr::without_provenance_mut(id)) };
    OK
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_reference(
    env: *const Env,
    value: Raw,
    count: u32,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| {
        let Some(v) = f.get(value) else {
            return INVALID;
        };
        reference(f, v, count, out)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_reference_value(env: *const Env, id: Raw, out: *mut Raw) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let value = {
            let refs = f.env.lifetime.references.borrow();
            let Some(r) = refs.get(&id.addr()) else {
                return INVALID;
            };
            r.read(f.scope.vm_ref())
        };
        unsafe { out.write(value.map_or(ptr::null_mut(), |v| f.local(v))) };
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_delete_reference(env: *const Env, id: Raw) -> Status {
    let Some(e) = (unsafe { owner(env) }) else {
        return INVALID;
    };
    let Some(r) = e.lifetime.references.borrow_mut().remove(&id.addr()) else {
        return e.record(INVALID);
    };
    // Teardown finalizers may release references after JS is no longer available.
    if e.active.get().is_null() && e.uv.frame.get().is_null() {
        return e.record(OK);
    }
    with_pending(env, |f| {
        f.scope.vm().unpin_host_root(r.root);
        OK
    })
}

fn change(env: *const Env, id: Raw, retain: bool, out: *mut u32) -> Status {
    with_pending(env, |f| {
        let mut refs = f.env.lifetime.references.borrow_mut();
        let Some(r) = refs.get_mut(&id.addr()) else {
            return INVALID;
        };
        let next = if retain {
            r.count.checked_add(1)
        } else {
            r.count.checked_sub(1)
        };
        let Some(next) = next else { return FAILED };
        if next == 0 || r.count == 0 {
            let vm = f.scope.vm();
            let Some(mut value) = r.read(vm) else {
                return FAILED;
            };
            if next == 0 {
                let Ok(weak) = vm.alloc_weak_ref(value) else {
                    return FAILED;
                };
                value = weak;
            }
            let old = std::mem::replace(&mut r.root, vm.pin_host_root(value, 0));
            vm.unpin_host_root(old);
        }
        r.count = next;
        if !out.is_null() {
            unsafe { out.write(next) }
        }
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_reference_ref(env: *const Env, id: Raw, out: *mut u32) -> Status {
    change(env, id, true, out)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_reference_unref(env: *const Env, id: Raw, out: *mut u32) -> Status {
    change(env, id, false, out)
}

#[derive(PartialEq, Clone, Copy)]
enum Kind {
    Wrap,
    External,
    Finalizer,
}

enum Target {
    Object(HostRoot),
    // Views and string slices retain the allocation independently of the
    // original native value.
    Storage(std::sync::Weak<usize>),
}

impl Target {
    fn object(&self, vm: &Vm) -> Option<Value> {
        match self {
            Self::Object(root) => weak_target(vm, root),
            Self::Storage(_) => None,
        }
    }

    fn dead(&self, vm: &Vm) -> bool {
        match self {
            Self::Object(root) => weak_target(vm, root).is_none(),
            Self::Storage(token) => token.strong_count() == 0,
        }
    }

    fn unpin(self, vm: &mut Vm) {
        if let Self::Object(root) = self {
            vm.unpin_host_root(root);
        }
    }
}

struct Binding {
    target: Target,
    kind: Kind,
    data: Raw,
    finalize: Option<Finalize>,
    hint: Raw,
}

pub(super) fn track_storage(
    f: &Frame<'_>,
    token: std::sync::Weak<usize>,
    data: Raw,
    finalize: Option<Finalize>,
    hint: Raw,
) {
    if finalize.is_some() {
        f.env.lifetime.bindings.borrow_mut().push(Binding {
            target: Target::Storage(token),
            kind: Kind::Finalizer,
            data,
            finalize,
            hint,
        });
    }
}

fn find(f: &Frame<'_>, value: Value, kind: Kind) -> Option<usize> {
    let vm = f.scope.vm_ref();
    f.env
        .lifetime
        .bindings
        .borrow()
        .iter()
        .position(|b| b.kind == kind && b.target.object(vm) == Some(value))
}

pub(super) fn is_external(f: &Frame<'_>, value: Value) -> bool {
    find(f, value, Kind::External).is_some()
}

// @ref LLP 0019.003#61-native-addons — callers outside an addon frame
// can see the brand across environments, never the native data pointer.
pub(in crate::host) fn owns_external(vm: &Vm, value: Value) -> bool {
    let Some(host) =
        crate::host::native_state::NativeState::get(vm).and_then(|s| s.addons.as_ref())
    else {
        return false;
    };
    host.environments.iter().any(|env| {
        env.lifetime
            .bindings
            .borrow()
            .iter()
            .any(|b| b.kind == Kind::External && b.target.object(vm) == Some(value))
    })
}

// @ref LLP 0019.003#61-native-addons — one private WeakMap per VM keeps
// tags visible to every addon without adding properties or retaining keys.
#[repr(C)]
#[derive(Clone, Copy)]
struct TypeTag {
    lower: u64,
    upper: u64,
}

impl TypeTag {
    fn number(self) -> ibex_vm::bigint::BigIntVal {
        if self.upper == 0 {
            return ibex_vm::bigint::BigIntVal::from_u64(self.lower);
        }
        let mut limbs = vec![self.lower as u32, (self.lower >> 32) as u32, self.upper as u32];
        if self.upper >> 32 != 0 {
            limbs.push((self.upper >> 32) as u32);
        }
        ibex_vm::bigint::BigIntVal { neg: false, limbs }
    }
}

fn tags(vm: &Vm) -> Option<ibex_value::HeapPtr32> {
    let host = crate::host::native_state::NativeState::get(vm)?.addons.as_ref()?;
    vm.read_host_root(host.type_tags.as_ref()?)?.as_ptr()
}

fn tag_object(env: *const Env, obj: Raw, tag: *const TypeTag, check: Option<*mut bool>) -> Status {
    use ibex_vm::{bigint, collections};
    with_frame(env, |f| {
        let (Some(value), Some(tag)) = (f.get(obj), unsafe { tag.as_ref() }.copied()) else {
            return INVALID;
        };
        if value.is_undefined() || value.is_null() {
            let err = f.scope.vm().make_type_error("Cannot convert undefined or null to object");
            return f.finish(Err(err), ptr::null_mut());
        }
        // Boxing other primitives produces a fresh, unobservable target.
        let vm = f.scope.vm_ref();
        let table = tags(vm);
        let stored = table.and_then(|t| collections::map_get(vm, t, value));
        if let Some(out) = check {
            let matches = stored.is_some_and(|n| {
                n.is_bigint() && bigint::read_bigint(vm, n.as_ptr().unwrap()) == tag.number()
            });
            unsafe { out.write(matches) };
            return OK;
        }
        if stored.is_some() {
            return INVALID;
        }
        if !value.is_object() {
            return OK;
        }
        if table.is_none() {
            let vm = f.scope.vm();
            let Ok(ptr) = collections::alloc_collection(vm, CellKind::WeakMap, ibex_value::HeapPtr32::NULL) else {
                return FAILED;
            };
            let root = vm.pin_host_root(Value::from_object(ptr), 0);
            host(vm).unwrap().type_tags = Some(root);
        }
        // Either allocation can move both the table and the object.
        let Ok(number) = bigint::alloc_bigint(f.scope.vm(), &tag.number()) else {
            return FAILED;
        };
        let key = f.get(obj).unwrap();
        let vm = f.scope.vm();
        let Some(table) = tags(vm) else { return FAILED };
        match collections::map_set(vm, table, key, number, true) {
            Ok(()) => OK,
            Err(_) => FAILED,
        }
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_type_tag_object(env: *const Env, obj: Raw, tag: *const TypeTag) -> Status {
    tag_object(env, obj, tag, None)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_check_object_type_tag(
    env: *const Env,
    obj: Raw,
    tag: *const TypeTag,
    out: *mut bool,
) -> Status {
    if out.is_null() {
        return INVALID;
    }
    tag_object(env, obj, tag, Some(out))
}

// A napi_wrap result and its binding have independent lifetimes. The caller
// can remove the wrap or delete the reference without invalidating the other.
fn bind(
    f: &mut Frame<'_>,
    obj: Raw,
    kind: Kind,
    data: Raw,
    finalize: Option<Finalize>,
    hint: Raw,
    out: *mut Raw,
) -> Status {
    let Some(value) = f.get(obj) else {
        return INVALID;
    };
    if !value.is_object() || (kind == Kind::Wrap && find(f, value, kind).is_some()) {
        return INVALID;
    }
    let vm = f.scope.vm();
    let Ok(weak) = vm.alloc_weak_ref(value) else {
        return FAILED;
    };
    let weak = vm.pin_host_root(weak, 0);
    if !out.is_null() {
        let status = reference(f, f.get(obj).unwrap(), 0, out);
        if status != OK {
            f.scope.vm().unpin_host_root(weak);
            return status;
        }
    }
    f.env.lifetime.bindings.borrow_mut().push(Binding {
        target: Target::Object(weak),
        kind,
        data,
        finalize,
        hint,
    });
    OK
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_wrap(
    env: *const Env,
    obj: Raw,
    data: Raw,
    finalize: Option<Finalize>,
    hint: Raw,
    out: *mut Raw,
) -> Status {
    if finalize.is_none() && (!out.is_null() || !hint.is_null()) {
        return INVALID;
    }
    with_frame(env, |f| bind(f, obj, Kind::Wrap, data, finalize, hint, out))
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_add_finalizer(
    env: *const Env,
    obj: Raw,
    data: Raw,
    finalize: Option<Finalize>,
    hint: Raw,
    out: *mut Raw,
) -> Status {
    if finalize.is_none() {
        return INVALID;
    }
    with_frame(env, |f| {
        bind(f, obj, Kind::Finalizer, data, finalize, hint, out)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_external(
    env: *const Env,
    data: Raw,
    finalize: Option<Finalize>,
    hint: Raw,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let Ok(obj) =
            ibex_vm::object::alloc_object_with_proto(f.scope.vm(), ibex_value::HeapPtr32::NULL, 0)
        else {
            return FAILED;
        };
        let obj = f.local(Value::from_object(obj));
        let status = bind(
            f,
            obj,
            Kind::External,
            data,
            finalize,
            hint,
            ptr::null_mut(),
        );
        if status == OK {
            unsafe { out.write(obj) }
        }
        status
    })
}

fn unwrap(env: *const Env, obj: Raw, out: *mut Raw, kind: Kind, remove: bool) -> Status {
    with_frame(env, |f| {
        if out.is_null() && !remove {
            return INVALID;
        }
        let Some(value) = f.get(obj) else {
            return INVALID;
        };
        let Some(i) = find(f, value, kind) else {
            return INVALID;
        };
        let mut bindings = f.env.lifetime.bindings.borrow_mut();
        if !out.is_null() {
            unsafe { out.write(bindings[i].data) }
        }
        if remove {
            bindings.swap_remove(i).target.unpin(f.scope.vm());
        }
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_value_external(env: *const Env, obj: Raw, out: *mut Raw) -> Status {
    unwrap(env, obj, out, Kind::External, false)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_unwrap(env: *const Env, obj: Raw, out: *mut Raw) -> Status {
    unwrap(env, obj, out, Kind::Wrap, false)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_remove_wrap(env: *const Env, obj: Raw, out: *mut Raw) -> Status {
    unwrap(env, obj, out, Kind::Wrap, true)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_adjust_external_memory(
    env: *const Env,
    delta: i64,
    out: *mut i64,
) -> Status {
    with_pending(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let bytes = &f.env.lifetime.external_bytes;
        let Some(total) = bytes.get().checked_add(delta).filter(|&n| n >= 0) else {
            return FAILED;
        };
        let heap = &mut f.scope.vm().heap;
        if delta < 0 {
            heap.release_aux(delta.unsigned_abs() as usize);
        } else if heap.charge_aux(delta as usize).is_err() {
            return FAILED;
        }
        bytes.set(total);
        unsafe { out.write(total) };
        OK
    })
}

pub(super) fn teardown(env: &Env) {
    loop {
        let next = env.lifetime.bindings.borrow_mut().pop();
        let Some(b) = next else { break };
        if let Some(finalize) = b.finalize {
            unsafe { finalize(env, b.data, b.hint) }
        }
    }
}

pub(in crate::host) fn has_weak_roots(h: &Host) -> bool {
    h.environments.iter().any(|e| {
        !e.lifetime.bindings.borrow().is_empty()
            || e.lifetime.references.borrow().values().any(|r| r.count == 0)
    })
}

pub(in crate::host) fn sweep(vm: &mut Vm) -> Result<(), VmError> {
    let Some(h) = host(vm) else { return Ok(()) };
    for env in h.environments.clone() {
        loop {
            let dead = env
                .lifetime
                .bindings
                .borrow()
                .iter()
                .position(|b| b.target.dead(vm));
            let Some(i) = dead else { break };
            let b = env.lifetime.bindings.borrow_mut().swap_remove(i);
            b.target.unpin(vm);
            if let Some(finalize) = b.finalize {
                invoke(
                    vm,
                    &env,
                    Value::UNDEFINED,
                    None,
                    &[],
                    ptr::null_mut(),
                    |e, _, _| {
                        unsafe { finalize(e, b.data, b.hint) };
                        ptr::null_mut()
                    },
                )
                .map_err(|e| VmError::Thrown(vm.format_value(e)))?;
            }
        }
    }
    Ok(())
}
