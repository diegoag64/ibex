//! @ref LLP 0003#2 — preserve matcher effects for proven-unread results.
use crate::Vm;
use crate::regexp::{FLAG_G, FLAG_Y, RegExpInput};
use crate::regexp_es2024::TRIAL_STEPS;
use crate::regexp_exec::Trial;
use ibex_heap::{ArrayCell, FLAG_TWO_BYTE};
#[cfg(feature = "jit")]
use ibex_heap::{CellKind, ElementsKind, FLAG_ARRAY_HAS_INDEX_PROPS, Heap, SmallValueArrayCell};
use ibex_value::{STAG_STRING, SmallValue, Value};

// @ref LLP 0003#2 — first bound the largest possible omitted match.
// Captures may overlap, so allow a full input string for each group.
pub(crate) fn match_room(vm: &Vm, program: u32, text: Value) -> Option<()> {
    let compiled = vm.regexps.get(program)?;
    let n = u32::try_from(compiled.num_captures).ok()?;
    let ptr = text.as_ptr()?;
    // SAFETY: try_exec established the input's string tag. No safepoint.
    let header = unsafe { &*vm.heap.ptr_to_raw(ptr).cast::<ibex_heap::CellHeader>() };
    if header.flags() & FLAG_TWO_BYTE != 0
        || header.extra as usize > TRIAL_STEPS
        || vm.match_props_shape == 0
        || vm.roots.empty_str.is_null()
        || vm.profiler.is_some()
        || vm.state.fuel_remaining_u64 != u64::MAX
    {
        return None;
    }
    let room = ibex_heap::align8(core::mem::size_of::<ArrayCell>())
        + ibex_heap::align8(ibex_heap::object_size(4))
        + ibex_heap::sv_array_size(n.max(4))
        + n as usize * ibex_heap::string_inline_size(header.extra as usize);
    (room <= vm.state.nursery_end.saturating_sub(vm.state.nursery_ptr) as usize).then_some(())
}

// @ref LLP 0003#2 — the ordinary RegExp prototype must still supply exec
// and Symbol.match. Decline before looking up any observable property.
pub(crate) fn read(vm: &mut Vm, rx: Value, text: Value, test: bool) -> Option<Value> {
    if !text.is_string() || !rx.is_object() || vm.preempt_check.is_some() {
        return None;
    }
    eligible(vm)?;
    if !crate::regexp_es2024::is_plain_fast_regexp_replace(vm, rx) {
        return None;
    }
    let cell = vm.heap.ptr_to_raw(rx.as_ptr()?).cast::<ibex_heap::RegExpCell>();
    // SAFETY: the guard established a writable RegExp. No guest call or GC intervenes.
    let (id, flags, last) = unsafe {
        ((*cell).header.extra, (*cell).flags, (*cell).last_index.as_smi()?)
    };
    if !test {
        if flags & FLAG_G != 0 {
            return None;
        }
        return crate::regexp_es2024::try_exec(vm, rx, text, false);
    }
    let update = flags & (FLAG_G | FLAG_Y) != 0;
    let start = if update { last.max(0) as usize } else { 0 };
    let (raw, wide, _, _) = unsafe { crate::string::string_parts(&vm.heap, text.as_ptr()?) };
    if raw.len() > crate::regexp_es2024::TRIAL_BYTES {
        return None;
    }
    let input = if wide { RegExpInput::Utf16(raw) } else { RegExpInput::Latin1(raw) };
    let program = vm.regexps.get(id)?;
    let scratch = vm.regexp_scratch.get_or_insert_default();
    let (result, cost) = program.short_test(input, start, TRIAL_STEPS, scratch);
    let end = result.ok()?;
    let next = SmallValue::from_smi(i32::try_from(end.unwrap_or(0)).ok()?)?;
    vm.state.fuel_spent = vm.state.fuel_spent.saturating_add(cost as u64);
    if update {
        // SAFETY: a small integer cannot introduce a heap edge.
        unsafe { (*cell).last_index = next };
    }
    Some(Value::from_bool(end.is_some()))
}

// @ref LLP 0003#7 — no callback or match string is exposed while the
// replacement can be derived from captured data and spans of the subject.
#[cfg(not(feature = "jit"))]
pub(crate) fn projected_replace(
    vm: &mut Vm,
    subject: Value,
    rx: Value,
    callback: Value,
) -> Option<Value> {
    if !callback.is_object()
        || !rx.is_object()
        || !subject.is_string()
        || vm.preempt_check.is_some()
        || vm.nested_rust_depth >= crate::vm::MAX_NATIVE_REENTRIES
        || vm.state.status != crate::abi::DISPATCH_OK
    {
        return None;
    }
    eligible(vm)?;
    if !crate::regexp_es2024::is_plain_fast_regexp_replace(vm, rx) {
        return None;
    }
    let cell = vm
        .heap
        .ptr_to_raw(rx.as_ptr()?)
        .cast::<ibex_heap::RegExpCell>();
    // SAFETY: writable RegExp with original prototype and match methods.
    let (id, flags) = unsafe { ((*cell).header.extra, (*cell).flags) };
    let global = flags & FLAG_G != 0;
    if flags & FLAG_Y != 0 {
        return None;
    }
    vm.sync_heap_from_state();
    let program = vm.regexps.get(id)?;
    if program.num_captures > 6 {
        return None;
    }
    // SAFETY: subject is a string. Its storage remains pinned until allocation.
    let (text, wide, _, _) = unsafe { crate::string::string_parts(&vm.heap, subject.as_ptr()?) };
    if wide || text.len() > 512 {
        return None;
    }
    // @ref LLP 0007.003#2.3 — mark before any reads, including a later bailout.
    vm.caches_dirty |= crate::abi::ByteSlot::DIRTY;
    let mut projection = crate::getter_fast::projectable(vm, callback, program.num_captures + 2)?;
    // Only the complete fast matcher has this fixed charge. Named groups,
    // sticky cursors and ordinary backtracking remain on the rooted path.
    let cost = text.len().max(1);
    let mut out = [0u8; 512];
    let mut used = 0;
    let mut end = 0;
    let mut applied = 0;
    let mut add = |items: &[usize]| -> Option<()> {
        if applied >= 64 {
            return None;
        }
        let (s, e) = (items[0], items[1]);
        let value = projection.read(vm, subject, text, items)?;
        if !value.is_string() {
            return None;
        }
        // SAFETY: the previous guard established an immutable string.
        let (repl, two, _, _) = unsafe { crate::string::string_parts(&vm.heap, value.as_ptr()?) };
        if two || repl.len() > out.len() {
            return None;
        }
        let prefix = text.get(end..s)?;
        out.get_mut(used..used + prefix.len())?
            .copy_from_slice(prefix);
        used += prefix.len();
        out.get_mut(used..used + repl.len())?.copy_from_slice(repl);
        used += repl.len();
        end = e;
        applied += 1;
        Some(())
    };
    use crate::regexp_fast::FastMatcher;
    if let FastMatcher::SingleClass {
        ascii_mask,
        non_ascii_bail,
    } = &program.fast_matcher
    {
        if program.num_captures != 1 {
            return None;
        }
        FastMatcher::visit_single_class(text, global, ascii_mask, *non_ascii_bail, add)?;
    } else {
        let flat = program.fast_matcher.try_exec_all_latin1(
            RegExpInput::Latin1(text),
            global,
            flags,
            program.num_captures,
        )?;
        if flat.len() > 64 || flat.num_captures != program.num_captures {
            return None;
        }
        for items in flat.caps.chunks_exact(flat.num_captures * 2) {
            add(items)?;
        }
    }
    let tail = text.get(end..)?;
    out.get_mut(used..used + tail.len())?.copy_from_slice(tail);
    used += tail.len();
    let zero = SmallValue::from_smi(0)?;
    let result = if applied == 0 {
        subject
    } else if used == 0 {
        (!vm.roots.empty_str.is_null()).then(|| Value::from_string(vm.roots.empty_str))?
    } else {
        let bytes = ibex_heap::string_inline_size(used) as u32;
        if used > ibex_heap::LARGE_PAYLOAD_THRESHOLD.saturating_sub(32)
            || vm.state.nursery_ptr.checked_add(bytes)? > vm.state.nursery_end
        {
            return None;
        }
        Value::from_string(vm.alloc_ascii_fast(&out[..used]).ok()?)
    };
    if global {
        // SAFETY: all remaining effects are infallible. No guest code or GC
        // intervened since checking writability. A small integer is immediate.
        unsafe { (*cell).last_index = zero };
    }
    vm.state.fuel_spent = vm.state.fuel_spent.saturating_add(cost as u64);
    Some(result)
}

pub(crate) fn eligible(vm: &Vm) -> Option<()> {
    let hooks = vm.regexp_trial?.hooks;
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
    let rep = unsafe {
        &*vm.heap
            .ptr_to_raw(replacement.as_ptr()?)
            .cast::<ibex_heap::CellHeader>()
    };
    if rep.extra != 0
        || rep.flags() & FLAG_TWO_BYTE != 0
        || vm.state.regexp_replace_valid_epoch != vm.shapes.proto_epoch
        || !crate::regexp_es2024::is_plain_fast_regexp_replace(vm, rx)
    {
        return None;
    }
    let re = vm
        .heap
        .ptr_to_raw(rx.as_ptr()?)
        .cast::<ibex_heap::RegExpCell>();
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
        &vm.heap,
        cell.header.extra,
        ptr,
        Trial::Replace,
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

pub(crate) enum Subjects {
    One(SmallValue),
    #[cfg(feature = "jit")]
    Range {
        list: Value,
        first: u32,
        end: u32,
    },
}

// @ref LLP 0032.003#2.3 — only the subject changes in a scan. Validate
// the RegExp and literal once, then commit the completed prefix together.
pub(crate) fn replace(
    vm: &mut Vm,
    rx: Value,
    replacement: Value,
    subjects: Subjects,
) -> Option<u32> {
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
        #[cfg(feature = "jit")]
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
        scratch
            .cached_cost(&vm.heap, id, ptr, Trial::Replace)
            .or_else(|| {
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
                        && !*SHORT
                            .get_or_init(|| std::env::var_os("IBEX_JIT_NO_LONG_SCAN").is_some())
                    {
                        (8 * len).clamp(TRIAL_STEPS, MAX_SCAN)
                    } else {
                        TRIAL_STEPS
                    };
                    let (result, cost) = compiled
                        .exec_all_flat_budgeted_with_scratch(input, global, budget, scratch);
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

#[cfg(feature = "jit")]
pub(crate) fn values(heap: &Heap, list: Value, end: u32) -> Option<&[SmallValue]> {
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

#[test]
fn unread_exec_requires_room_even_after_a_cached_match() {
    use crate::regexp_js::{alloc_regexp, set_regexp_last_index};
    let mut vm = Vm::new(crate::VmConfig::default()).unwrap();
    vm.heap.gc_stress = false;
    vm.state.gc_stress = 0;
    vm.get_empty_str().unwrap();
    let rx = alloc_regexp(&mut vm, "((a+))", "g").unwrap();
    let root = vm.push_root(rx);
    let text = Value::from_string(vm.alloc_str("aaaa").unwrap());
    let input = vm.push_root(text);
    vm.collect_minor().unwrap();
    let (rx, text) = (vm.root_at(root), vm.root_at(input));
    crate::regexp_js::builtin_regexp_exec(&mut vm, rx, &[text]).unwrap();
    let (rx, text) = (vm.root_at(root), vm.root_at(input));
    for _ in 0..64 {
        set_regexp_last_index(&mut vm, rx.as_ptr().unwrap(), Value::from_f64(0.0)).unwrap();
        assert_eq!(
            crate::regexp_es2024::try_exec(&mut vm, rx, text, true),
            Some(Value::UNDEFINED)
        );
    }
    set_regexp_last_index(&mut vm, rx.as_ptr().unwrap(), Value::from_f64(0.0)).unwrap();
    let end = vm.state.nursery_end;
    vm.state.nursery_end = vm.state.nursery_ptr;
    let fuel = vm.fuel_spent();
    assert_eq!(
        crate::regexp_es2024::try_exec(&mut vm, rx, text, true),
        None
    );
    vm.state.nursery_end = end;
    assert_eq!(vm.fuel_spent(), fuel);
    let key = vm.roots.atoms.intern("lastIndex");
    assert_eq!(
        crate::object::get_prop_by_atom(&mut vm, rx, key),
        Value::from_f64(0.0)
    );
    vm.pop_roots(root);
}
