//! @ref LLP 0032.003#2.3 — a noncollecting, closed recursive construction.
//! An ordinary JIT entry has charged the current call and published its frame.

use super::{CallFrame, DISPATCH_OK, Vm, VmState};
use ibex_heap::{
    ArrayCell, CellHeader, CellKind, ClosureCell, ElementsKind, ObjectCell, SmallValueArrayCell,
    object_size, sv_array_size,
};
use ibex_value::{HeapPtr32, SmallValue, Value};

const LEVELS: usize = 5;
// The low byte contains the signed step. The next bits describe the
// order of the leaf fields and eligibility for direct old allocation.
const STRING_FIRST: u64 = 1 << 8;
const TRY_OLD: u64 = 1 << 9;

#[repr(C)]
struct Pair {
    object: ObjectCell,
    slots: [SmallValue; 2],
}
const _: () = assert!(size_of::<Pair>() == object_size(2));

pub(super) unsafe extern "C" fn run(
    state: *mut VmState,
    fp: *mut CallFrame,
    out: *mut u64,
    location: u64,
    strings: u64,
    templates: u64,
    flags: u64,
) -> i32 {
    // Drop the slow entry guard before resuming the interpreter. No raw
    // references to VM structures survive a miss or a guest callback.
    let result = {
        let mut vm = unsafe { crate::slow::vm_from_state(state) };
        let frame = unsafe { &*fp };
        build(&mut vm, frame, location, strings, templates, flags)
    };
    if let Some(ptr) = result {
        unsafe { out.write(Value::from_object(ptr).raw()) };
        DISPATCH_OK
    } else {
        unsafe {
            super::ibex_jit_deopt_to_interp_with_reason(
                state,
                fp,
                0,
                crate::jit_exit::JIT_EXIT_REASON_COLD_OP,
                out,
            )
        }
    }
}

fn build(
    vm: &mut Vm,
    frame: &CallFrame,
    location: u64,
    strings: u64,
    templates: u64,
    flags: u64,
) -> Option<HeapPtr32> {
    let state = &vm.state;
    if frame.mod_id != state.cur_module_id
        || frame.num_regs < 2
        || state.gc_stress != 0
        || state.jit_depth > crate::abi::AOT_MAX_DEPTH - LEVELS as u32
        || !std::ptr::eq(state.fp, frame)
        || !frame.closure.is_object()
    {
        return None;
    }
    let m = vm.modules.get(frame.mod_id as usize)?;
    let id = frame.fn_id as usize;
    let regs = m.funcs.get(id)?.num_regs as usize;
    if m.jit_fns.get(id)?.is_none()
        || state.fp.wrapping_add(LEVELS) >= state.frames_end
        || frame
            .regs
            .wrapping_add(frame.num_regs as usize + regs * LEVELS)
            > state.reg_stack_end
    {
        return None;
    }
    // SAFETY: the published guest frame has at least two initialized registers.
    let count = Value(unsafe { *frame.regs }).as_f64()?;
    let step = f64::from(flags as i8);
    let depth = (1..=LEVELS).find(|&n| count == -(n as f64) * step)?;
    let leaves = 1usize << depth;
    let cost = 2 * (leaves as u32 - 1);
    if state.fuel_budget_left <= cost {
        return None;
    }

    // A write can change the global value without changing its shape.
    // Read the absolute data slot using the receiver's current capacity.
    let global = state.global_obj;
    let ptr = frame.closure.as_ptr()?;
    // SAFETY: both offsets are rooted by this VM and its current frame.
    let shape = unsafe {
        (*vm.heap.ptr_to_raw(global).cast::<ObjectCell>())
            .header
            .extra
    };
    if shape != location as u32
        || crate::object::read_own_slot(vm, global, (location >> 32) as u32) != frame.closure
    {
        return None;
    }
    let raw = vm.heap.ptr_to_raw(ptr);
    let header = unsafe { *raw.cast::<CellHeader>() };
    if header.kind() != Some(CellKind::Closure)
        || header.extra != frame.fn_id
        || unsafe { (*raw.cast::<ClosureCell>()).module_id } != frame.mod_id
    {
        return None;
    }

    let shape = |id: u16| {
        let t = m.obj_tmpls.get(id as usize)?;
        (t.ready == 1 && t.slot_count == 2).then_some(t.shape_id)
    };
    let leaf = shape(templates as u16)?;
    let parent = shape((templates >> 16) as u16)?;
    let array = (templates >> 32) as u16 as usize;
    let t = m.arr_tmpls.get(array)?;
    let data = m.arr_tmpl_doubles.get(array)?;
    if t.ready != 1 || !(1..=16).contains(&data.len()) || t.elem_count as usize != data.len() {
        return None;
    }
    let len = t.elem_count;
    let mut words = [SmallValue::EMPTY; 16];
    for (word, &n) in words.iter_mut().zip(data.iter()) {
        *word = SmallValue::try_from_f64_smi(n)?;
    }

    let backing_bytes = sv_array_size(len);
    // A subtree with k leaves has k arrays and 2k - 1 records. Count
    // one parent per leaf, then subtract the missing parent of the root.
    const STRIDE: usize = size_of::<ArrayCell>() + 2 * size_of::<Pair>();
    let bytes = backing_bytes + leaves * STRIDE - size_of::<Pair>();
    let arg = Value(unsafe { *frame.regs.add(1) });
    let reserved = super::reserve_batch::<true>(
        vm,
        arg,
        strings as u32,
        (strings >> 32) as u32,
        bytes as u32,
        flags & TRY_OLD != 0 && depth >= 2,
    );
    if reserved == 0 {
        return None;
    }

    // SAFETY: the exact reservation contains one padded backing store,
    // one descriptor per leaf and a binary tree of two-slot objects. No
    // further exits or collections until all cells are fully initialized.
    let storage = HeapPtr32::new((reserved >> 32) as u32);
    let start = HeapPtr32::new(reserved as u32);
    let text = SmallValue::from_string(start);
    // @ref LLP 0005.001#tier-1--rootscope-scope-branded-handlescope-and-from-space-poisoning — only the leading string has an initialized header.
    // Interior bytes can still contain the previous collection's poison.
    let base = vm.heap.ptr_to_raw(start);
    let fresh = |ptr: HeapPtr32, size: usize| {
        debug_assert!(ptr.raw() >= storage.raw());
        debug_assert!(ptr.raw() as usize + size <= storage.raw() as usize + bytes);
        base.wrapping_add((ptr.raw() - start.raw()) as usize)
    };
    let raw = fresh(storage, backing_bytes).cast::<SmallValueArrayCell>();
    unsafe {
        raw.write(SmallValueArrayCell {
            header: CellHeader::new(CellKind::SmallValueArray, 0, 0, len),
            len,
            pad: 0,
        });
        core::ptr::copy_nonoverlapping(
            words.as_ptr(),
            raw.add(1).cast(),
            (len as usize).next_multiple_of(2),
        );
    }
    let mut next = storage.raw() + backing_bytes as u32;
    let proto = vm.state.object_proto;
    // @ref LLP 0032.003#2.3 — keep the cursor in a register across sibling writes.
    let pair = {
        #[cfg_attr(all(target_arch = "aarch64", target_os = "macos"), inline(always))]
        |next: &mut u32, shape, slots| {
            let ptr = HeapPtr32::new(*next);
            unsafe {
                fresh(ptr, size_of::<Pair>()).cast::<Pair>().write(Pair {
                    object: ObjectCell {
                        header: CellHeader::new(CellKind::Object, 0, 2, shape),
                        overflow: HeapPtr32::NULL,
                        proto,
                    },
                    slots,
                });
            }
            *next += object_size(2) as u32;
            SmallValue::from_object(ptr)
        }
    };
    let write_leaf = {
        #[cfg_attr(all(target_arch = "aarch64", target_os = "macos"), inline(always))]
        |next: &mut u32| {
            let array = HeapPtr32::new(*next);
            unsafe {
                fresh(array, size_of::<ArrayCell>())
                    .cast::<ArrayCell>()
                    .write(ArrayCell {
                        header: CellHeader::new(
                            CellKind::Array,
                            0,
                            ElementsKind::SharedSmis as u16,
                            len,
                        ),
                        proto: vm.state.array_proto,
                        storage,
                        props: HeapPtr32::NULL,
                        shape_id: vm.state.empty_shape_id,
                    });
            }
            *next += size_of::<ArrayCell>() as u32;
            let value = SmallValue::from_object(array);
            let slots = if flags & STRING_FIRST == 0 {
                [value, text]
            } else {
                [text, value]
            };
            pair(next, leaf, slots)
        }
    };
    for n in 1..=leaves / 2 {
        let left = write_leaf(&mut next);
        let right = write_leaf(&mut next);
        let mut node = pair(&mut next, parent, [left, right]);
        // Each trailing zero closes a subtree. Its left sibling's root
        // ends where the right subtree began. Its start is therefore
        // k * STRIDE behind the cursor for a right subtree of k leaves.
        let mut span = 2 * STRIDE as u32;
        for _ in 0..n.trailing_zeros() {
            let left = SmallValue::from_object(HeapPtr32::new(next - span));
            node = pair(&mut next, parent, [left, node]);
            span *= 2;
        }
    }
    debug_assert_eq!(next - storage.raw(), bytes as u32);
    vm.state.nursery_ptr = vm.heap.nursery_ptr;
    vm.state.fuel_budget_left -= cost;
    Some(HeapPtr32::new(next - object_size(2) as u32))
}
