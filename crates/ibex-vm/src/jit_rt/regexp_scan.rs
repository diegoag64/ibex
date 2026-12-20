//! @ref LLP 0032.003#2.3 — run consecutive native calls without guest effects.
use super::{CallFrame, Value, Vm, VmState};
use crate::builtin_ids::BuiltinId;
use crate::collections::collections_builtins::is_intrinsic_native;
use crate::object_fast::{FastOwnProp, fast_own_prop_desc};
use crate::regexp::{FLAG_D, FLAG_G, FLAG_Y, RegExpInput};
use crate::regexp_es2024::TRIAL_STEPS;
use crate::regexp_trial::{Subjects, eligible, replace, values};
use ibex_heap::{CellKind, FLAG_TWO_BYTE, Heap, StringInlineCell};
use ibex_value::{STAG_STRING, SmallValue};

const BLOCK: usize = 512;

// @ref LLP 0003#2 — repeated trials over immutable old strings. A mutable
// array is never a key. Compare every live slot, including its type tag.
#[derive(Default)]
pub(crate) struct ScanCosts(Vec<Charge>);

struct Charge {
    epoch: u64,
    program: u32,
    subjects: Box<[u32]>,
    fuel: u64,
}

impl ScanCosts {
    fn lookup(&self, heap: &Heap, program: u32, items: &[SmallValue]) -> Option<u64> {
        self.0.iter().find_map(|e| {
            (e.program == program
                && e.epoch == heap.major_gcs
                && e.subjects.len() == items.len()
                && e.subjects.iter().zip(items).all(|(&key, v)| key == v.0))
            .then_some(e.fuel)
        })
    }

    #[cold]
    fn record(&mut self, heap: &Heap, program: u32, items: &[SmallValue], fuel: u64) {
        if items.len() > BLOCK
            || !items
                .iter()
                .all(|v| v.tag() == STAG_STRING && v.as_ptr().is_some_and(|p| !heap.is_nursery(p)))
        {
            return;
        }
        // At most 64 KiB of string keys. Retire the oldest block first.
        if self.0.len() == 32 {
            self.0.remove(0);
        }
        let mut keys = Vec::new();
        if self.0.try_reserve(1).is_err() || keys.try_reserve_exact(items.len()).is_err() {
            return;
        }
        keys.extend(items.iter().map(|v| v.0));
        self.0.push(Charge {
            epoch: heap.major_gcs,
            program,
            subjects: keys.into(),
            fuel,
        });
    }
}

// The selector passes six distinct registers and a positive u16 trip limit.
// Return one to resume at the comparison, zero to replay the untouched header.
pub(super) unsafe extern "C" fn run(
    state: *mut VmState,
    fp: *const CallFrame,
    layout: u64,
    call_pc: u32,
    names: u32,
    outputs: u32,
) -> u32 {
    let frame = unsafe { *fp };
    let mut vm = unsafe { crate::slow::vm_from_state(state) };
    u32::from(scan(&mut vm, frame, layout, call_pc, names, outputs).is_some())
}

fn scan(
    vm: &mut Vm,
    frame: CallFrame,
    layout: u64,
    call_pc: u32,
    names: u32,
    outputs: u32,
) -> Option<()> {
    eligible(vm)?;
    let [index, array, recv, limit, callee, arg, lo, hi] = layout.to_le_bytes();
    // The JIT only publishes matches in verified bytecode. The packed
    // operands are register indices of this exact function and module.
    let reg = |r: u8| unsafe { frame.regs.add(usize::from(r)) };
    let read = |r| Value(unsafe { *reg(r) });
    let count = u32::from(u16::from_le_bytes([lo, hi]));
    let start = read(index).as_f64()?;
    let mut i = start as u32;
    if start.to_bits() != f64::from(i).to_bits() || i >= count {
        return None;
    }
    let [result, copy, flags, slot] = outputs.to_le_bytes();
    // @ref LLP 0030.003#2 — only the old step writes one into the
    // method temporary. IncDec leaves the preceding lookup visible.
    let compact = flags & 0x80 != 0;
    // @ref LLP 0032.003#2.3 — a direct replacement may also load
    // the method into a register before the call.
    let explicit = flags & 0x40 != 0;
    let captured = flags & 0x3f;
    let load = |r| {
        let v = read(r);
        if captured == 0 {
            return Some(v);
        }
        if !v.is_cell() {
            return None;
        }
        let raw = vm.heap.ptr_to_raw(v.as_ptr().filter(|p| !p.is_null())?);
        if unsafe { (*raw.cast::<ibex_heap::CellHeader>()).kind() } != Some(CellKind::UpvalCell) {
            return None;
        }
        unsafe { (*raw.cast::<ibex_heap::UpvalCell>()).value }
            .unpack_inline()
            .ok()
    };
    let rx = load(recv)?;
    // @ref LLP 0032.003#2.3 — the captured list may itself be in a
    // fixed array slot. Reject holes, accessors and non-array receivers.
    let list = if captured == 2 {
        let outer = values(&vm.heap, read(array), u32::from(slot) + 1)?;
        outer[usize::from(slot)].unpack_inline().ok()?
    } else {
        load(array)?
    };
    if !crate::regexp_js::is_regexp(vm, rx) {
        return None;
    }
    let re = unsafe {
        &*vm.heap
            .ptr_to_raw(rx.as_ptr()?)
            .cast::<ibex_heap::RegExpCell>()
    };
    let atom = names as u16;
    let literal = names >> 16;
    let first = i;
    let end = count.min(i.saturating_add(vm.state.fuel_budget_left.saturating_sub(1)));

    if first == end {
        return None;
    }
    if literal != 0 {
        // Refresh can intern property names. Leave it and the resulting
        // heap accounting to the ordinary native call.
        if vm.state.regexp_replace_valid_epoch != vm.shapes.proto_epoch {
            return None;
        }
        // @ref LLP 0032.003#2.3 — only reuse a literal already rooted by
        // this module. Any replacement with a C prefilter stays in dispatch.
        if vm
            .regexps
            .fast_table
            .get(re.header.extra as usize)?
            .flat_replace
            != 0
        {
            return None;
        }
        let text = *vm
            .roots
            .mod_strings
            .get(frame.module_id() as usize)?
            .get((literal - 1) as usize)?;
        if text.is_null() {
            return None;
        }
        let method = check_method(
            vm,
            frame,
            call_pc,
            atom,
            vm.roots.intrinsics.string_proto,
            BuiltinId::StringReplace,
            2,
        )?;
        let replacement = Value::from_string(text);
        i += replace(vm, rx, replacement, Subjects::Range { list, first, end })?;
        vm.state.fuel_budget_left -= i - first;
        unsafe {
            *reg(index) = Value::from_f64(f64::from(i)).raw();
            *reg(limit) = Value::from_f64(f64::from(count)).raw();
            if !compact {
                *reg(callee) = Value::from_f64(1.0).raw();
            } else if explicit {
                // Direct CallProp2 has no explicit method temporary.
                *reg(callee) = method.raw();
            }
            *reg(result) = Value::UNDEFINED.raw();
            if captured != 0 {
                *reg(arg) = rx.raw();
                *reg(copy) = replacement.raw();
            } else {
                *reg(arg) = replacement.raw();
            }
        }
        return Some(());
    }
    if re.flags & (FLAG_D | FLAG_G | FLAG_Y) != 0
        || !re.props.is_null()
        || re.proto.is_null()
        || re.proto != vm.roots.intrinsics.regexp_proto
        || re.proto != vm.state.regexp_proto
        || re.last_index.as_smi().is_none()
    {
        return None;
    }
    let cid = re.header.extra;
    let fe = *vm.regexps.fast_table.get(cid as usize)?;
    let kind = fe.kind;
    let supported = matches!(kind, 0 | 2) && fe.aux == 0 || matches!(kind, 3 | 5) && fe.aux < 128;
    if !supported
        || cid >= vm.state.num_regexp_fast
        || vm.state.regexp_fast != vm.regexps.fast_table.as_ptr()
    {
        return None;
    }
    let method = check_method(vm, frame, call_pc, atom, re.proto, BuiltinId::RegExpExec, 1)?;
    // No guest calls, writes or collections while these views are live.
    // The matcher only owns its host-side scratch storage.
    let values = values(&vm.heap, list, end)?;
    let compiled = vm.regexps.get(cid)?;
    if !compiled.named_groups.is_empty() {
        return None;
    }
    let scratch = vm.regexp_scratch.get_or_insert_default();
    let mut input = Value::UNDEFINED;
    let mut fuel = 0;
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let reuse = vm.heap.max_heap_bytes >= 2 * crate::regexp_exec::TRIAL_MIN_HEAP
        && !*OFF.get_or_init(|| {
            std::env::var_os("IBEX_JIT_NO_SCAN_COSTS").is_some()
                || std::env::var_os("IBEX_JIT_NO_TRIAL_COSTS").is_some()
        });
    while i < end {
        // Align to the array index so a refill does not change all later keys.
        let start = i as usize;
        let stop = ((start / BLOCK + 1) * BLOCK).min(end as usize);
        let batch = &values[start..stop];
        let cache =
            reuse && batch.len() >= 128 && (stop == count as usize || stop.is_multiple_of(BLOCK));
        if cache && let Some(cost) = scratch.scans.lookup(&vm.heap, cid, batch) {
            input = Value::from_string(batch.last()?.as_ptr()?);
            fuel += cost;
            i = stop as u32;
            continue;
        }
        let prior = fuel;
        for s in batch {
            if s.tag() != STAG_STRING {
                break;
            }
            let Some(ptr) = s.as_ptr() else {
                break;
            };
            let raw = vm.heap.ptr_to_raw(ptr);
            let h = unsafe { &*raw.cast::<ibex_heap::CellHeader>() };
            if h.kind() != Some(CellKind::StringInline)
                || h.flags() & FLAG_TWO_BYTE != 0
                || h.extra as usize > TRIAL_STEPS
            {
                break;
            }
            let text = unsafe { &*raw.cast::<StringInlineCell>() };
            if text.byte_len != h.extra {
                break;
            }
            let bytes = unsafe {
                core::slice::from_raw_parts(
                    raw.add(core::mem::size_of::<StringInlineCell>()),
                    h.extra as usize,
                )
            };
            // @ref LLP 0007.018#2.4 — the supported programs all use
            // the exact trial charge, including anchored and required-byte misses.
            let Some(cost) = scratch.discarded_exec_cost(
                &vm.heap,
                cid,
                compiled,
                ptr,
                RegExpInput::Latin1(bytes),
            ) else {
                break;
            };
            fuel += cost as u64;
            input = Value::from_string(ptr);
            i += 1;
        }
        if i as usize != stop {
            break;
        }
        if cache {
            scratch.scans.record(&vm.heap, cid, batch, fuel - prior);
        }
    }
    if i == first {
        return None;
    }
    // Runtime charges accumulate separately under the unlimited sentinel.
    // Only the taken backedge consumes a dispatch tick. The next header
    // literal overwrites the postfix copy. Stop before any refill.
    vm.state.fuel_spent = vm.state.fuel_spent.saturating_add(fuel);
    vm.state.fuel_budget_left -= i - first;
    unsafe {
        *reg(index) = Value::from_f64(f64::from(i)).raw();
        *reg(limit) = Value::from_f64(f64::from(count)).raw();
        *reg(callee) = if compact {
            method
        } else {
            Value::from_f64(1.0)
        }
        .raw();
        *reg(arg) = input.raw();
        *reg(result) = Value::UNDEFINED.raw();
        if captured != 0 {
            *reg(copy) = list.raw();
        }
    }
    Some(())
}

fn check_method(
    vm: &mut Vm,
    frame: CallFrame,
    call_pc: u32,
    atom: u16,
    proto: ibex_value::HeapPtr32,
    expected: BuiltinId,
    argc: u8,
) -> Option<Value> {
    if proto.is_null() {
        return None;
    }
    let module = vm.modules.get_mut(frame.module_id() as usize)?;
    let pc = module
        .funcs
        .get(frame.fn_id as usize)?
        .code
        .wrapping_add(call_pc as usize);
    if !module.unread_native_call(frame.fn_id, pc, argc) {
        return None;
    }
    let name = *module.mod_str_atoms.get(usize::from(atom))?;
    if name == u32::MAX {
        return None;
    }
    let FastOwnProp::Data { val, .. } = fast_own_prop_desc(vm, Value::from_object(proto), name)
    else {
        return None;
    };
    if !is_intrinsic_native(vm, val, expected) {
        return None;
    }

    Some(val)
}

#[test]
fn scan_charges_require_every_string_and_the_same_heap_epoch() {
    let mut vm = Vm::new(crate::VmConfig::default()).unwrap();
    vm.heap.gc_stress = false;
    vm.state.gc_stress = 0;
    let mut scratch = crate::regexp_exec::ExecScratch::default();
    let young = vm.alloc_str("abc").unwrap();
    let root = vm.push_root(Value::from_string(young));
    let mut batch = [SmallValue::from_string(young); 256];
    scratch.scans.record(&vm.heap, 7, &batch, 211);
    assert_eq!(scratch.scans.lookup(&vm.heap, 7, &batch), None);

    vm.collect_minor().unwrap();
    let old = SmallValue::from_string(vm.root_at(root).as_ptr().unwrap());
    batch.fill(old);
    scratch.scans.record(&vm.heap, 7, &batch, 211);
    vm.collect_minor().unwrap();
    assert_eq!(scratch.scans.lookup(&vm.heap, 7, &batch), Some(211));
    assert_eq!(scratch.scans.lookup(&vm.heap, 8, &batch), None);
    assert_eq!(scratch.scans.lookup(&vm.heap, 7, &batch[1..]), None);
    for changed in [0, 127, 255] {
        batch[changed] = SmallValue::EMPTY;
        assert_eq!(scratch.scans.lookup(&vm.heap, 7, &batch), None);
        batch[changed] = old;
    }
    vm.collect_major().unwrap();
    assert_eq!(scratch.scans.lookup(&vm.heap, 7, &batch), None);

    batch.fill(SmallValue::from_string(vm.root_at(root).as_ptr().unwrap()));
    scratch.scans.record(&vm.heap, 7, &batch, 411);
    assert_eq!(scratch.scans.lookup(&vm.heap, 7, &batch), Some(411));
    scratch.reset_for_reuse();
    assert_eq!(scratch.scans.lookup(&vm.heap, 7, &batch), None);
    vm.pop_roots(root);
}
