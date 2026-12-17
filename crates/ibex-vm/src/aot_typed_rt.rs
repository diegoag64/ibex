//! Runtime calls of the typed AOT tier. None of the lookups allocates, so typed code may keep raw
//! heap values in C locals across them.
//!
//! @ref LLP 0024#11-typed-tier-2026-12-12 — typed bodies, entry validation and deopt

use crate::vm::DEFAULT_FUEL_SLICE;
use crate::abi::{DISPATCH_OK, DISPATCH_VERIFY_ERR, VmState};
use crate::slow::vm_from_state;
use crate::vm::Vm;
use ibex_value::Value;

/// Top up an active fuel slice before a bounded acyclic step in typed AOT code so inner calls
/// decrement `budget` without per-call slice-boundary branches.
/// Returns a fresh budget `> need` when unlimited fuel is active and no deadline/profiler/interrupt
/// requires exact per-call stops; returns `0` otherwise so the caller deopts cleanly without
/// losing fuel accounting or counting a type miss.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_aot_refill_fuel(
    state: *mut VmState,
    budget: u32,
    need: u32,
) -> u32 {
    let mut vm = unsafe { vm_from_state(state) };
    if vm.state.fuel_remaining_u64 != u64::MAX
        || need >= DEFAULT_FUEL_SLICE
        || vm.profiler.is_some()
        || vm.interrupt_handle.is_some()
        || vm.overdraw_slice_active
        || vm.check_deadline()
    {
        return 0;
    }
    vm.slow_budget_cnt += 1;
    let spent = vm.state.fuel_slice_granted.saturating_sub(budget);
    vm.state.fuel_spent = vm.state.fuel_spent.saturating_add(spent as u64);
    vm.state.fuel_slice_granted = DEFAULT_FUEL_SLICE;
    DEFAULT_FUEL_SLICE
}

/// Continue in the interpreter after typed AOT code gave up mid-call: the frames from `entry`
/// up to `vm.fp` are materialized and `vm.cur_ip` is the instruction to retry in the deepest one.
/// Runs until `entry` returns, like `ibex_aot_dispatch_interpreted`.
///
/// @ref LLP 0024#11-typed-tier-2026-12-12 — deopt hands materialized frames to the interpreter
#[allow(clippy::missing_safety_doc)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_aot_resume_interpreted(
    state: *mut VmState,
    entry: *mut crate::abi::CallFrame,
    out_ret: *mut u64,
) -> i32 {
    let mut vm = unsafe { crate::slow::vm_from_state(state) };
    let top = vm.state.fp;
    let mut f = entry;
    while f <= top {
        if vm.ensure_verified(unsafe { (*f).fn_id }).is_err() {
            vm.state.status = DISPATCH_VERIFY_ERR;
            return DISPATCH_VERIFY_ERR;
        }
        f = unsafe { f.add(1) };
    }
    let (ip, regs) = (vm.state.cur_ip, unsafe { (*top).regs });
    let ics = unsafe { (*vm.state.funcs.add((*top).fn_id as usize)).ics };
    let budget = vm.state.fuel_budget_left;
    let prev_entry_fp = vm.state.entry_fp;
    vm.state.entry_fp = entry;
    vm.state.status = DISPATCH_OK;
    let cage = vm.state.cage_base;
    let status = unsafe { vm.enter_c_dispatch(ip, regs, cage, ics, budget) };
    vm.state.entry_fp = prev_entry_fp;
    if status == DISPATCH_OK && !out_ret.is_null() {
        unsafe { *out_ret = vm.state.return_val.raw() };
    }
    status
}

/// Slot of the own writable data property named by module string `sid` in object `obj`, or
/// `u32::MAX`. Never allocates, so typed AOT code may call it with unrooted values in C locals.
#[allow(clippy::missing_safety_doc)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_aot_own_slot(state: *mut VmState, obj: u32, sid: u32) -> u32 {
    let vm = unsafe { crate::slow::vm_from_state(state) };
    let atom = vm.modules[vm.active_module as usize].mod_str_atoms.get(sid as usize).copied().unwrap_or(u32::MAX);
    let shape = unsafe { (vm.state.cage_base.add(obj as usize + 4) as *const u32).read_unaligned() };
    if atom == u32::MAX || shape == 0 || vm.shapes.is_dict(shape) {
        return u32::MAX;
    }
    match vm.shapes.lookup(shape, atom) {
        Some(d) if d.attrs & (crate::shape::PROP_ACCESSOR | crate::shape::PROP_WRITABLE) == crate::shape::PROP_WRITABLE => d.slot,
        _ => u32::MAX,
    }
}

/// Atom of module string `sid` if this module already resolved it. Never allocates.
fn resolved_atom(vm: &crate::vm::Vm, sid: u32) -> Option<u32> {
    vm.modules[vm.active_module as usize].mod_str_atoms.get(sid as usize).copied().filter(|&a| a != u32::MAX)
}

/// Intern the atoms of module strings `sids[..n]` so later lookups never allocate. Called by
/// typed AOT code at a root's entry, where every live value is in a frame. Returns 0 on OOM.
#[allow(clippy::missing_safety_doc)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_aot_ty_atoms(state: *mut VmState, sids: *const u16, n: u32) -> u32 {
    let mut vm = unsafe { crate::slow::vm_from_state(state) };
    let ok = (0..n as usize).all(|j| vm.resolve_mod_atom(u32::from(unsafe { *sids.add(j) })).is_some());
    u32::from(ok)
}

/// For typed AOT code: the slot of each field `sids[..n]` in `shape` (255 when absent), written
/// to `out`, and the shape's property count; `u32::MAX` when the shape is unusable (dictionary,
/// frozen, a prototype, or a field that is an accessor or read-only). Never allocates.
///
/// @ref LLP 0024#12-typed-tier-allocation-2026-12-13 — learned shape families
#[allow(clippy::missing_safety_doc)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_aot_ty_layout(state: *mut VmState, shape: u32, sids: *const u16, n: u32, out: *mut u8) -> u32 {
    let vm = unsafe { crate::slow::vm_from_state(state) };
    if !vm.shapes.is_valid_id(shape) || vm.shapes.is_dict(shape) || vm.shapes.is_frozen(shape) || vm.shapes.is_proto(shape) {
        return u32::MAX;
    }
    for j in 0..n as usize {
        let Some(atom) = resolved_atom(&vm, u32::from(unsafe { *sids.add(j) })) else { return u32::MAX };
        let slot = match vm.shapes.lookup(shape, atom) {
            None => 255,
            Some(d) if d.slot < 255 && d.attrs & (crate::shape::PROP_ACCESSOR | crate::shape::PROP_WRITABLE) == crate::shape::PROP_WRITABLE => d.slot as u8,
            Some(_) => return u32::MAX,
        };
        unsafe { *out.add(j) = slot };
    }
    vm.shapes.get(shape).prop_count
}

/// The existing transition from `shape` that adds the ordinary data property `sid`, or 0.
#[allow(clippy::missing_safety_doc)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_aot_ty_child(state: *mut VmState, shape: u32, sid: u32) -> u32 {
    let vm = unsafe { crate::slow::vm_from_state(state) };
    let Some(atom) = resolved_atom(&vm, sid) else { return 0 };
    if !vm.shapes.is_valid_id(shape) {
        return 0;
    }
    vm.shapes.get(shape).transitions.as_slice().iter().find(|t| t.0 == atom && t.1 == crate::shape::PROP_DEFAULT).map_or(0, |t| t.2)
}

/// 1 when assigning `sid` on an instance whose prototype chain starts at `proto` just adds an
/// own data property: no object on the chain has it as an accessor or read-only.
#[allow(clippy::missing_safety_doc)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_aot_ty_addable(state: *mut VmState, proto: u32, sid: u32) -> u32 {
    let vm = unsafe { crate::slow::vm_from_state(state) };
    let Some(atom) = resolved_atom(&vm, sid) else { return 0 };
    let cage = vm.state.cage_base;
    let mut obj = proto;
    for _ in 0..64 {
        if obj == 0 {
            return 1;
        }
        let (meta, shape) = unsafe { ((cage.add(obj as usize) as *const u32).read_unaligned(), (cage.add(obj as usize + 4) as *const u32).read_unaligned()) };
        if meta & 0xff != ibex_heap::CellKind::Object as u32 || !vm.shapes.is_valid_id(shape) {
            return 0;
        }
        if let Some(d) = vm.shapes.lookup(shape, atom) {
            return u32::from(d.attrs & (crate::shape::PROP_ACCESSOR | crate::shape::PROP_WRITABLE) == crate::shape::PROP_WRITABLE);
        }
        obj = unsafe { (cage.add(obj as usize + 12) as *const u32).read_unaligned() };
    }
    0
}

#[repr(C)]
pub struct TyVaFix {
    pub fp: *mut crate::abi::CallFrame,
    pub reg_mask: u64,
    pub is_args: u8,
    pub argc: u8,
    pub _pad: [u8; 6],
    pub vals: [u64; 16],
}

/// Materialize virtual varargs (rest array / arguments object) recorded during typed-tier unwind.
/// Called at `ty_root_*` exit after all live typed registers are in VM frames, so GC is safe.
#[allow(clippy::missing_safety_doc)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_aot_ty_fix_varargs(
    state: *mut VmState,
    fixes: *mut core::ffi::c_void,
    count: *mut u32,
) {
    let n = unsafe { *count } as usize;
    unsafe { *count = 0 };
    if n == 0 {
        return;
    }
    let mut vm_guard = unsafe { crate::slow::vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    vm.sync_heap_from_state();
    let saved_status = vm.state.status;
    let slice = unsafe { core::slice::from_raw_parts(fixes as *const TyVaFix, n) };
    let mut scope = vm.root_scope();
    let mut rooted = Vec::with_capacity(n);
    for f in slice {
        let mut hs = Vec::with_capacity(f.argc as usize);
        for &raw in &f.vals[..f.argc as usize] {
            hs.push(scope.root(Value(raw)));
        }
        rooted.push((f.fp, f.reg_mask, f.is_args != 0, hs));
    }
    for (fp, mask, is_args, hs) in rooted {
        let arr = match crate::array::alloc_array(scope.vm(), hs.len(), ibex_heap::ElementsKind::PackedValues) {
            Ok(p) => p,
            Err(_) => {
                scope.vm().state.status = crate::abi::DISPATCH_OOM;
                scope.vm().sync_state_from_heap();
                return;
            }
        };
        let h_arr = scope.root(Value::from_object(arr));
        for h in hs {
            let v = scope.get(h);
            let a = scope.get_ptr(h_arr);
            if crate::array::array_push(scope.vm(), a, v).is_err() {
                scope.vm().state.status = crate::abi::DISPATCH_OOM;
                scope.vm().sync_state_from_heap();
                return;
            }
        }
        let val = if is_args {
            let av = scope.get(h_arr);
            match crate::builtins::call_builtin(
                scope.vm(),
                crate::builtin_ids::BuiltinId::TagArgumentsObj,
                Value::UNDEFINED,
                &[av],
                0,
            ) {
                Ok(v) => v,
                Err(_) => {
                    scope.vm().state.status = crate::abi::DISPATCH_OOM;
                    scope.vm().sync_state_from_heap();
                    return;
                }
            }
        } else {
            scope.get(h_arr)
        };
        unsafe {
            let regs = (*fp).regs;
            let mut m = mask;
            while m != 0 {
                let r = m.trailing_zeros() as usize;
                *regs.add(r) = val.raw();
                m &= m - 1;
            }
        }
    }
    scope.vm().state.status = saved_status;
    scope.vm().sync_state_from_heap();
}
