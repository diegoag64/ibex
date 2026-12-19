//! @ref LLP 0032.003#2.3 — run consecutive native calls without guest effects.
use super::{CallFrame, Value, Vm, VmState};
use crate::builtin_ids::BuiltinId;
use crate::collections::collections_builtins::is_intrinsic_native;
use crate::object_fast::{FastOwnProp, fast_own_prop_desc};
use crate::regexp::{FLAG_D, FLAG_G, FLAG_Y, RegExpInput};
use crate::regexp_es2024::TRIAL_STEPS;
use crate::regexp_exec::Trial;
use ibex_heap::{
    ArrayCell, CellKind, ElementsKind, FLAG_ARRAY_HAS_INDEX_PROPS, FLAG_TWO_BYTE, Heap,
    SmallValueArrayCell, StringInlineCell,
};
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
    rejected: bool,
}

impl ScanCosts {
    fn lookup(&self, heap: &Heap, program: u32, items: &[SmallValue]) -> Option<(u64, bool)> {
        self.0.iter().find_map(|e| {
            (e.program == program
                && e.epoch == heap.major_gcs
                && e.subjects.len() == items.len()
                && e.subjects.iter().zip(items).all(|(&key, v)| key == v.0))
            .then_some((e.fuel, e.rejected))
        })
    }

    #[cold]
    fn record(
        &mut self,
        heap: &Heap,
        program: u32,
        items: &[SmallValue],
        fuel: u64,
        rejected: bool,
    ) {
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
            rejected,
        });
    }
}

fn eligible(vm: &Vm) -> Option<()> {
    let (hooks, _) = vm.regexp_trial?;
    if !core::ptr::eq(vm.subsystems.regexp?, hooks)
        || vm.profiler.is_some()
        || vm.state.fuel_remaining_u64 != u64::MAX
        || vm.deadline.is_some()
        || vm.interrupt_handle().is_some()
        || vm.available_fuel() != u64::MAX
        || !vm.can_nursery_bump()
    {
        return None;
    }
    Some(())
}

// @ref LLP 0003#2 — discard only the output of a proven-unread replacement.
// Keep the full matcher, including all global matches and zero-width steps.
pub(crate) fn discard_replace(
    vm: &mut Vm,
    text: Value,
    rx: Value,
    replacement: Value,
) -> Option<()> {
    if !text.is_string() || !replacement.is_string() {
        return None;
    }
    eligible(vm)?;
    static SKIP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*SKIP.get_or_init(|| std::env::var_os("IBEX_JIT_NO_EMPTY_REPLAY").is_some())
        && replay_empty(vm, text, rx, replacement).is_some()
    {
        return Some(());
    }
    let item = SmallValue::from_string(text.as_ptr()?);
    replace(vm, rx, replacement, Subjects::One(item)).map(|_| ())
}

// @ref LLP 0003#2 — a completed replacement proves the immutable matcher
// and subject checks. Recheck the receiver, prototype and output space.
#[inline]
fn replay_empty(vm: &mut Vm, text: Value, rx: Value, replacement: Value) -> Option<()> {
    // SAFETY: discard_replace checked both string tags.
    let rep = unsafe { &*vm.heap.ptr_to_raw(replacement.as_ptr()?).cast::<ibex_heap::CellHeader>() };
    if rep.extra != 0
        || rep.flags() & FLAG_TWO_BYTE != 0
        || vm.state.regexp_replace_valid_epoch != vm.shapes.proto_epoch
        || !crate::regexp_es2024::is_plain_fast_regexp_replace(vm, rx)
    {
        return None;
    }
    let re = vm.heap.ptr_to_raw(rx.as_ptr()?).cast::<ibex_heap::RegExpCell>();
    // SAFETY: the receiver is a plain writable RegExp. Both strings passed
    // the tag checks and no guest call or safepoint intervenes.
    let cell = unsafe { &*re };
    if cell.flags & FLAG_Y != 0 || cell.last_index.as_smi().is_none() {
        return None;
    }
    let ptr = text.as_ptr()?;
    let header = unsafe { &*vm.heap.ptr_to_raw(ptr).cast::<ibex_heap::CellHeader>() };
    let bytes = (header.extra as usize) << usize::from(header.flags() & FLAG_TWO_BYTE != 0);
    if bytes > ibex_heap::LARGE_PAYLOAD_THRESHOLD.saturating_sub(32)
        || ibex_heap::string_inline_size(bytes) as u32
            > vm.state.nursery_end.saturating_sub(vm.state.nursery_ptr)
    {
        return None;
    }
    let cost = vm.regexp_scratch.as_ref()?.cached_cost(
        &vm.heap, cell.header.extra, ptr, Trial::Replace,
    )?;
    vm.state.fuel_spent = vm.state.fuel_spent.saturating_add(cost as u64);
    if cell.flags & FLAG_G != 0 {
        unsafe { (*re).last_index = SmallValue::from_smi(0).unwrap() };
    }
    Some(())
}

// @ref LLP 0003#2 — only the general splitter charges a matcher trial
// per separator. Keep the DFA and one-pass splitters on their original path.
pub(crate) fn discard_split(vm: &mut Vm, text: Value, rx: Value) -> Option<()> {
    static SKIP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !text.is_string()
        || vm.roots.empty_str.is_null()
        || *SKIP.get_or_init(|| std::env::var_os("IBEX_JIT_NO_UNREAD_SPLIT").is_some())
    {
        return None;
    }
    eligible(vm)?;
    let re = crate::regexp_es2024::is_plain_fast_regexp_for_split(vm, rx)?;
    let id = unsafe {
        (*vm.heap.ptr_to_raw(re).cast::<ibex_heap::RegExpCell>())
            .header
            .extra
    };
    let ptr = text.as_ptr()?;
    if !crate::regexp_exec::ExecScratch::cacheable(&vm.heap, id, ptr) {
        return None;
    }
    let compiled = vm.regexps.get(id)?;
    // @ref LLP 0007.020#2.6 — sticky separators retry through Symbol.split,
    // whose per-position work differs from this per-search fuel charge.
    if compiled.flags & FLAG_Y != 0
        || compiled.num_captures != 1
        || !matches!(
            compiled.fast_matcher,
            crate::regexp_fast::FastMatcher::None
                | crate::regexp_fast::FastMatcher::RequiredByte(_)
        )
        || compiled.dfa.as_ref().is_some_and(|dfa| dfa.exact_end)
    {
        return None;
    }
    let (bytes, wide, _, _) = unsafe { crate::string::string_parts(&vm.heap, ptr) };
    if wide || !(1..1024).contains(&bytes.len()) {
        return None;
    }
    // Every match consumes a byte. Account for all output headers plus
    // alignment, the full input, and every doubling of the packed storage.
    let pieces = bytes.len() + 1;
    let mut room = ibex_heap::align8(core::mem::size_of::<ArrayCell>())
        + pieces * ibex_heap::string_inline_size(1)
        + bytes.len();
    let mut cap = 4;
    loop {
        room += ibex_heap::sv_array_size(cap);
        if cap as usize >= pieces {
            break;
        }
        cap *= 2;
    }
    if room > vm.state.nursery_end.saturating_sub(vm.state.nursery_ptr) as usize {
        return None;
    }
    let scratch = vm.regexp_scratch.get_or_insert_default();
    let cost = scratch.trial_cost(&vm.heap, id, ptr, Trial::Split, |scratch| {
        let input = RegExpInput::Latin1(bytes);
        let mut start = 0;
        let mut cost = 0;
        while start < bytes.len() {
            let (result, steps) = compiled.exec_at_budgeted_with_scratch(
                input,
                start,
                TRIAL_STEPS.checked_sub(cost)?,
                scratch,
            );
            cost += steps;
            let Some(m) = result.ok()? else { break };
            if m.start == m.end {
                return None;
            }
            start = m.end;
        }
        Some(cost)
    })?;
    vm.state.fuel_spent = vm.state.fuel_spent.saturating_add(cost as u64);
    Some(())
}

enum Subjects {
    One(SmallValue),
    Range { list: Value, first: u32, end: u32 },
}

// @ref LLP 0032.003#2.3 — only the subject changes in a scan. Validate
// the RegExp and literal once, then commit the completed prefix together.
fn replace(vm: &mut Vm, rx: Value, replacement: Value, subjects: Subjects) -> Option<u32> {
    if !crate::regexp_es2024::is_plain_fast_regexp_replace(vm, rx) {
        return None;
    }
    let re = vm
        .heap
        .ptr_to_raw(rx.as_ptr()?)
        .cast::<ibex_heap::RegExpCell>();
    // SAFETY: the guard established a plain, writable RegExp. Nothing below
    // calls guest code or allocates on the guest heap.
    let rx = unsafe { &*re };
    rx.last_index.as_smi()?;
    let compiled = vm.regexps.get(rx.header.extra)?;
    if compiled.flags & FLAG_Y != 0 {
        return None;
    }
    let global = compiled.flags & FLAG_G != 0;
    let literal = replacement.as_ptr()?;
    let rep = unsafe { &*vm.heap.ptr_to_raw(literal).cast::<ibex_heap::CellHeader>() };
    let rep_len = rep.extra as usize;
    if rep.flags() & FLAG_TWO_BYTE != 0 || rep_len > TRIAL_STEPS {
        return None;
    }
    if rep_len != 0 {
        let (bytes, _, _, _) = unsafe { crate::string::string_parts(&vm.heap, literal) };
        if !bytes.is_ascii() || bytes.contains(&b'$') {
            return None;
        }
    }
    let items = match subjects {
        Subjects::One(ref item) => core::slice::from_ref(item),
        Subjects::Range { list, first, end } => &values(&vm.heap, list, end)?[first as usize..],
    };
    let scratch = vm.regexp_scratch.get_or_insert_default();
    let id = rx.header.extra;
    let mut trial = |item: SmallValue| {
        // @ref LLP 0003#2 — a repeated trial needs only the subject length.
        // The string header counts UTF-16 units, independent of storage width.
        if item.tag() != STAG_STRING {
            return None;
        }
        let ptr = item.as_ptr()?;
        let header = unsafe { &*vm.heap.ptr_to_raw(ptr).cast::<ibex_heap::CellHeader>() };
        let len = header.extra as usize;
        let wide = header.flags() & FLAG_TWO_BYTE != 0;
        static NO_WIDE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if len > TRIAL_STEPS
            || wide
                && (vm.heap.max_heap_bytes < crate::regexp_exec::TRIAL_MIN_HEAP
                    || *NO_WIDE
                        .get_or_init(|| std::env::var_os("IBEX_JIT_NO_WIDE_REPLACE").is_some()))
        {
            return None;
        }
        // A global match can insert a literal at every boundary, including the
        // end. Require room for the largest result so omission cannot hide OOM.
        let copies = if global { len + 1 } else { 1 };
        let max_len = (len + copies * rep_len) << usize::from(wide);
        if max_len > ibex_heap::LARGE_PAYLOAD_THRESHOLD.saturating_sub(32)
            || ibex_heap::string_inline_size(max_len) as u32
                > vm.state.nursery_end.saturating_sub(vm.state.nursery_ptr)
        {
            return None;
        }
        scratch.cached_cost(&vm.heap, id, ptr, Trial::Replace).or_else(|| {
            scratch.trial_cost(&vm.heap, id, ptr, Trial::Replace, |scratch| {
                let (bytes, _, _, _) = unsafe { crate::string::string_parts(&vm.heap, ptr) };
                let input = if wide {
                    RegExpInput::Utf16(bytes)
                } else {
                    RegExpInput::Latin1(bytes)
                };
                // @ref LLP 0003#2 — only cacheable old subjects can amortize
                // a longer global scan. The high bit encodes indexed exec.
                static SHORT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
                const MAX_SCAN: usize = TRIAL_STEPS * 4;
                const { assert!(MAX_SCAN < 0x8000) }
                let budget = if global
                    && crate::regexp_exec::ExecScratch::cacheable(&vm.heap, id, ptr)
                    && !*SHORT.get_or_init(|| std::env::var_os("IBEX_JIT_NO_LONG_SCAN").is_some())
                {
                    (8 * len).clamp(TRIAL_STEPS, MAX_SCAN)
                } else {
                    TRIAL_STEPS
                };
                let (result, cost) = compiled.exec_all_flat_budgeted_with_scratch(
                    input,
                    global,
                    budget,
                    scratch,
                );
                result.ok().map(|_| cost)
            })
        })
    };
    let mut completed = 0;
    let mut cost = 0u64;
    for &item in items {
        let Some(charge) = trial(item) else { break };
        cost += charge as u64;
        completed += 1;
    }
    if completed == 0 {
        return None;
    }
    // eligible() requires unlimited fuel and no deadline or interrupt.
    vm.state.fuel_spent = vm.state.fuel_spent.saturating_add(cost);
    if global {
        // A small integer cannot introduce a heap edge.
        unsafe {
            (*re).last_index = SmallValue::from_smi(0).unwrap();
        }
    }
    Some(completed)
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
    let mut out = Value::UNDEFINED;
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
        if cache && let Some((cost, rejected)) = scratch.scans.lookup(&vm.heap, cid, batch) {
            input = Value::from_string(batch.last()?.as_ptr()?);
            out = if rejected {
                Value::NULL
            } else {
                Value::UNDEFINED
            };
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
            // @ref LLP 0032.003#2.3 — mirror the anchored mask and required
            // byte checks in dispatch_native.c. Rejections cost no matcher fuel.
            let rejected = if matches!(kind, 3 | 5) {
                crate::simd::find_byte_simd(bytes, fe.aux as u8).is_none()
            } else {
                kind == 2
                    && bytes.first().is_none_or(|&b| {
                        b < 128
                            && (if b < 64 { fe.mask_lo } else { fe.mask_hi }) & (1u64 << (b & 63))
                                == 0
                    })
            };
            if rejected {
                out = Value::NULL;
            } else {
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
                out = Value::UNDEFINED;
            }
            input = Value::from_string(ptr);
            i += 1;
        }
        if i as usize != stop {
            break;
        }
        if cache {
            scratch
                .scans
                .record(&vm.heap, cid, batch, fuel - prior, out == Value::NULL);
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
        *reg(callee) = if compact { method } else { Value::from_f64(1.0) }.raw();
        *reg(arg) = input.raw();
        *reg(result) = out.raw();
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

fn values(heap: &Heap, list: Value, end: u32) -> Option<&[SmallValue]> {
    if !list.is_object() {
        return None;
    }
    let raw = heap.ptr_to_raw(list.as_ptr()?);
    let header = unsafe { &*raw.cast::<ibex_heap::CellHeader>() };
    if header.kind() != Some(CellKind::Array)
        || header.extra < end
        || header.meta & FLAG_ARRAY_HAS_INDEX_PROPS != 0
        || ![
            ElementsKind::PackedValues as u16,
            ElementsKind::HoleyValues as u16,
        ]
        .contains(&header.aux())
    {
        return None;
    }
    let arr = unsafe { &*raw.cast::<ArrayCell>() };
    if !arr.props.is_null() || arr.storage.is_null() {
        return None;
    }
    let raw = heap.ptr_to_raw(arr.storage);
    let storage = unsafe { &*raw.cast::<SmallValueArrayCell>() };
    if storage.header.kind() != Some(CellKind::SmallValueArray)
        || storage.header.extra < end
        || storage.len < end
    {
        return None;
    }
    // Logical length, initialized length and capacity all cover this slice.
    // Holey storage is safe because each visited slot must pass a tag check.
    Some(unsafe {
        core::slice::from_raw_parts(
            raw.add(core::mem::size_of::<SmallValueArrayCell>()).cast(),
            end as usize,
        )
    })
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
    scratch.scans.record(&vm.heap, 7, &batch, 211, true);
    assert_eq!(scratch.scans.lookup(&vm.heap, 7, &batch), None);

    vm.collect_minor().unwrap();
    let old = SmallValue::from_string(vm.root_at(root).as_ptr().unwrap());
    batch.fill(old);
    scratch.scans.record(&vm.heap, 7, &batch, 211, true);
    vm.collect_minor().unwrap();
    assert_eq!(scratch.scans.lookup(&vm.heap, 7, &batch), Some((211, true)));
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
    scratch.scans.record(&vm.heap, 7, &batch, 411, false);
    assert_eq!(
        scratch.scans.lookup(&vm.heap, 7, &batch),
        Some((411, false))
    );
    scratch.reset_for_reuse();
    assert_eq!(scratch.scans.lookup(&vm.heap, 7, &batch), None);
    vm.pop_roots(root);
}

#[test]
fn unread_split_keeps_matcher_cost_and_last_index() {
    use crate::regexp_js::{alloc_regexp, set_regexp_last_index};
    if std::env::var_os("IBEX_JIT_NO_UNREAD_SPLIT").is_some()
        || std::env::var_os("IBEX_JIT_NO_TRIAL_COSTS").is_some()
    {
        return;
    }
    let mut vm = Vm::new(crate::VmConfig::default()).unwrap();
    vm.heap.gc_stress = false;
    vm.state.gc_stress = 0;
    vm.get_empty_str().unwrap();
    let rx = alloc_regexp(&mut vm, r"\s?:\s?", "g").unwrap();
    let root = vm.push_root(rx);
    let s = Value::from_string(vm.alloc_str("abc: def :g:hi : jk:: l").unwrap());
    let text = vm.push_root(s);
    vm.collect_minor().unwrap();
    let (rx, s) = (vm.root_at(root), vm.root_at(text));
    set_regexp_last_index(&mut vm, rx.as_ptr().unwrap(), Value::from_f64(9.0)).unwrap();
    let before = vm.fuel_spent();
    crate::regexp_es2024::builtin_string_split(&mut vm, s, rx, Value::UNDEFINED).unwrap();
    let cost = vm.fuel_spent() - before;
    assert!(cost > 0);
    for _ in 0..96 {
        let (rx, s) = (vm.root_at(root), vm.root_at(text));
        let before = vm.fuel_spent();
        assert_eq!(discard_split(&mut vm, s, rx), Some(()));
        assert_eq!(vm.fuel_spent() - before, cost);
    }
    let key = vm.roots.atoms.intern("lastIndex");
    let rx = vm.root_at(root);
    assert_eq!(
        crate::object::get_prop_by_atom(&mut vm, rx, key),
        Value::from_f64(9.0)
    );
    let sticky = alloc_regexp(&mut vm, r"\s?:\s?", "y").unwrap();
    let s = vm.root_at(text);
    let before = vm.fuel_spent();
    assert_eq!(discard_split(&mut vm, s, sticky), None);
    assert_eq!(vm.fuel_spent(), before);
    vm.pop_roots(root);
}
