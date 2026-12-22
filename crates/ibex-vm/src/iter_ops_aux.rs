//! Match-object shape caching, literal RegExp test fast path, and iterable array append.

use super::*;

/// @ref LLP 0019.003#3-built-in-identity-and-discovery — inspect collection
/// cursors by their internal kind, even after exhaustion or a prototype change.
pub fn collection_iterator_kind(vm: &Vm, value: Value) -> Option<IterKind> {
    let ptr = value.as_ptr().filter(|_| value.is_object())?;
    // SAFETY: no allocation or reentry during the header and slot reads.
    let header = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    if header.kind() != Some(CellKind::Object) || !vm.shapes.is_iterator(header.extra) {
        return None;
    }
    let kind = read_own_slot(vm, ptr, 2).as_f64()? as i32;
    match iter_kind_from_u8((kind & !ITER_EXHAUSTED_BIT) as u8)? {
        k @ (IterKind::MapKeys | IterKind::MapValues | IterKind::MapEntries
            | IterKind::SetValues | IterKind::SetEntries) => Some(k),
        _ => None,
    }
}

/// Give diagnostic consumers an independent cursor. Let normal iteration
/// handle deleted entries and a clear since the previous next() call.
pub fn copy_collection_iterator(vm: &mut Vm, value: Value) -> Result<Option<Value>, OutOfMemory> {
    let Some(kind) = collection_iterator_kind(vm, value) else { return Ok(None) };
    let ptr = value.as_ptr().unwrap();
    let target = read_own_slot(vm, ptr, 0);
    if !target.is_object() {
        return Ok(None); // exhausted cursors no longer retain the collection
    }
    let mut scope = vm.root_scope();
    let original = scope.root(value);
    let copy = make_iterator_obj(scope.vm(), kind, target)?;
    let cursor = scope.root(copy);
    for slot in [1, 3] {
        let state = read_own_slot(scope.vm_ref(), scope.get_ptr(original), slot);
        let dest = scope.get_ptr(cursor);
        crate::object::write_own_slot(scope.vm(), dest, slot, state)?;
    }
    Ok(Some(scope.get(cursor)))
}

/// Allocate the null-prototype `{ index, input, groups }` props object for a RegExp match array
/// using a pre-cached shape (zero atom interning or shape transitions per match).
pub fn alloc_match_props_obj(
    vm: &mut Vm,
    index: usize,
    input_str: HeapPtr32,
    groups_val: Value,
) -> Result<HeapPtr32, Value> {
    let sh = if vm.match_props_shape != 0 {
        vm.match_props_shape
    } else {
        let root = root_shape_for_proto(vm, HeapPtr32::NULL);
        let a_idx = vm.roots.atoms.intern("index");
        let a_inp = vm.roots.atoms.intern("input");
        let a_grp = vm.roots.atoms.intern("groups");
        let (s1, _) = vm.shapes.transition_add(root, a_idx, PROP_DEFAULT).unwrap();
        let (s2, _) = vm.shapes.transition_add(s1, a_inp, PROP_DEFAULT).unwrap();
        let (s3, _) = vm.shapes.transition_add(s2, a_grp, PROP_DEFAULT).unwrap();
        vm.match_props_shape = s3;
        vm.state.match_props_shape = s3;
        s3
    };
    let saved = vm.push_root(Value::from_string(input_str));
    vm.push_root(groups_val);
    let ptr = vm.alloc_gc(object_size(4)).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    unsafe {
        let raw = vm.heap.ptr_to_raw(ptr);
        let obj = raw as *mut ObjectCell;
        (*obj).header = CellHeader::new(CellKind::Object, 0, 4, sh);
        (*obj).overflow = HeapPtr32::NULL;
        (*obj).proto = HeapPtr32::NULL;
        let slots = object_inline_slots_mut(vm.heap.cage_base(), ptr);
        slots.fill(SmallValue::EMPTY);
    }
    let p_root = vm.push_root(Value::from_object(ptr));
    let idx_sv = vm
        .pack_small_value(Value::from_f64(index as f64))
        .map_err(|_| {
            vm.pop_roots(saved);
            vm.make_range_error("Out of memory")
        })?;
    let grp_sv = vm.pack_small_value(vm.root_at(saved + 1)).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let inp_live = vm.root_at(saved).as_ptr().unwrap();
    let inp_sv = SmallValue::from_string(inp_live);
    let ptr_live = vm.root_at(p_root).as_ptr().unwrap();
    unsafe {
        let slots = object_inline_slots_mut(vm.heap.cage_base(), ptr_live);
        slots[0] = idx_sv;
        slots[1] = inp_sv;
        slots[2] = grp_sv;
    }
    vm.heap.write_barrier_sv(ptr_live, idx_sv);
    vm.heap.write_barrier_sv(ptr_live, inp_sv);
    vm.heap.write_barrier_sv(ptr_live, grp_sv);
    vm.pop_roots(saved);
    Ok(ptr_live)
}

/// Fast direct-mapped 64-entry cache `(pattern_ptr, flags_ptr) -> (compiled_id, flags)`
/// auto-invalidated on any GC, eliminating hashing and flag parsing for repeated RegExp literals.
pub fn resolve_regexp_lit_cached(
    vm: &mut Vm,
    p_ptr: HeapPtr32,
    f_ptr: HeapPtr32,
) -> Result<Option<(u32, u32)>, Value> {
    // Raw-pointer callers cannot reload their arguments after a collection.
    resolve_literal(vm, p_ptr, f_ptr, None)
}

/// @ref LLP 0003#2 — a cache miss can relocate the pattern, flags and optional input.
pub(crate) fn resolve_regexp_args(
    vm: &mut Vm,
    args: &mut [Value],
) -> Result<Option<(u32, u32)>, Value> {
    let pattern = args[0].as_ptr().unwrap();
    let flags = args[1].as_ptr().unwrap_or(HeapPtr32::NULL);
    resolve_literal(vm, pattern, flags, Some(args))
}

fn resolve_literal(
    vm: &mut Vm,
    p_ptr: HeapPtr32,
    f_ptr: HeapPtr32,
    live: Option<&mut [Value]>,
) -> Result<Option<(u32, u32)>, Value> {
    let gc_gen = vm.heap.minor_gcs + vm.heap.major_gcs;
    if vm.regexp_lit_cache_gc != gc_gen {
        vm.regexp_lit_cache.fill((0, 0, 0, 0));
        vm.regexp_lit_cache_gc = gc_gen;
    }
    let pr = p_ptr.raw();
    let fr = f_ptr.raw();
    let idx = (((pr >> 4) ^ (fr >> 4)) as usize) & 63;
    let entry = vm.regexp_lit_cache[idx];
    if entry.0 == pr && entry.1 == fr && pr != 0 {
        return Ok(Some((entry.2, entry.3)));
    }
    let flags = if f_ptr.is_null() {
        0
    } else {
        let (fb, ftb, _, _) = unsafe { string_parts(&vm.heap, f_ptr) };
        if ftb || !fb.is_ascii() {
            return Ok(None);
        }
        parse_flags(unsafe { core::str::from_utf8_unchecked(fb) })
            .map_err(|e| vm.make_syntax_error(&e))?
    };
    let (pb, ptb, plen, _) = unsafe { string_parts(&vm.heap, p_ptr) };
    if ptb || plen == 0 || !pb.is_ascii() {
        return Ok(None);
    }
    let src_str = unsafe { core::str::from_utf8_unchecked(pb) };
    let (compiled_id, _) = vm
        .regexps
        .compile_or_get(src_str, flags)
        .map_err(|e| vm.make_syntax_error(&e))?;
    vm.state.regexp_fast = vm.regexps.fast_table.as_ptr();
    vm.state.num_regexp_fast = vm.regexps.fast_table.len() as u32;
    vm.sync_regexp_aux_bytes(live)
        .map_err(|_| vm.make_range_error("Out of memory"))?;
    if vm.heap.minor_gcs + vm.heap.major_gcs == gc_gen {
        vm.regexp_lit_cache[idx] = (pr, fr, compiled_id, flags);
    }
    Ok(Some((compiled_id, flags)))
}

/// `BuiltinId::RegExpLitTest(pattern, flags, input)`: fast path for `/pat/flags.test(x)`
/// when non-global/non-sticky and `RegExp.prototype.test` is unmodified (zero `RegExpCell` alloc!).
pub fn builtin_regexp_lit_test(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let pat = args.first().copied().unwrap_or(Value::UNDEFINED);
    let flg = args.get(1).copied().unwrap_or(Value::UNDEFINED);
    let inp = args.get(2).copied().unwrap_or(Value::UNDEFINED);

    let cur_epoch = vm.shapes.proto_epoch;
    let test_ok = if vm.regexp_test_epoch == cur_epoch {
        vm.regexp_test_ok
    } else {
        let a_test = vm.roots.atoms.intern("test");
        let rp_ptr = vm.roots.intrinsics.regexp_proto;
        let rp_sh = unsafe { (*(vm.heap.ptr_to_raw(rp_ptr) as *const ObjectCell)).header.extra };
        let test_builtin_ok = vm.shapes.lookup(rp_sh, a_test).is_some_and(|d| {
            (d.attrs & crate::shape::PROP_ACCESSOR) == 0
                && is_builtin_fn(vm, crate::object::read_own_slot(vm, rp_ptr, d.slot), BuiltinId::RegExpTest)
        });
        let ok = test_builtin_ok && crate::regexp_es2024::refresh_regexp_proto_clean_epoch(vm);
        vm.regexp_test_epoch = cur_epoch;
        vm.regexp_test_ok = ok;
        ok
    };
    if !test_ok || !pat.is_string() || !(flg.is_undefined() || flg.is_string()) {
        let saved = vm.push_root(inp);
        let re = crate::regexp_js::builtin_regexp_ctor(vm, &[pat, flg])
            .inspect_err(|_| vm.pop_roots(saved))?;
        let r_re = vm.push_root(re);
        let a_test = vm.roots.atoms.intern("test");
        let test_fn = get_prop_by_atom(vm, re, a_test);
        let re_live = vm.root_at(r_re);
        let inp_live = vm.root_at(saved);
        vm.pop_roots(saved);
        return vm.call_value(test_fn, re_live, &[inp_live]);
    }

    if !inp.is_string() || !crate::regexp_es2024::refresh_regexp_proto_clean_epoch(vm) {
        let saved = vm.push_root(inp);
        let re = crate::regexp_js::builtin_regexp_ctor(vm, &[pat, flg])
            .inspect_err(|_| vm.pop_roots(saved))?;
        let inp_live = vm.root_at(saved);
        vm.pop_roots(saved);
        return crate::regexp_js::builtin_regexp_test(vm, re, &[inp_live]);
    }
    let mut live = [pat, flg, inp];
    let Some((compiled_id, re_flags)) = resolve_regexp_args(vm, &mut live)? else {
        let saved = vm.push_root(inp);
        let re = crate::regexp_js::builtin_regexp_ctor(vm, &[pat, flg])
            .inspect_err(|_| vm.pop_roots(saved))?;
        let inp_live = vm.root_at(saved);
        vm.pop_roots(saved);
        return crate::regexp_js::builtin_regexp_test(vm, re, &[inp_live]);
    };
    let p_ptr = live[0].as_ptr().unwrap();
    let f_ptr = live[1].as_ptr().unwrap_or(HeapPtr32::NULL);
    crate::object_fast::record_regexp_ctor_cache(vm, p_ptr, f_ptr, p_ptr, compiled_id, re_flags);
    let str_ptr = live[2].as_ptr().unwrap();
    let avail = vm.available_fuel();
    if avail == u64::MAX
        && (re_flags & (crate::regexp::FLAG_G | crate::regexp::FLAG_Y)) == 0
        && let Some(&fe) = vm.regexps.fast_table.get(compiled_id as usize)
        && fe.kind != 0
    {
        let (r, tb, _, _) = unsafe { string_parts(&vm.heap, str_ptr) };
        if !tb {
            if fe.kind == 3 {
                return Ok(Value::from_bool(crate::simd::find_byte_simd(r, fe.aux as u8).is_some()));
            } else if fe.kind == 1 || fe.kind == 6 {
                let (mut bailed, mut hit) = (false, false);
                for &b in r {
                    if b < 128 {
                        let m = if b < 64 { fe.mask_lo } else { fe.mask_hi };
                        if ((m >> (b & 63)) & 1) != 0 {
                            hit = true;
                            break;
                        }
                    } else if fe.aux != 0 {
                        bailed = true;
                        break;
                    }
                }
                if !hit && !bailed {
                    return Ok(Value::FALSE);
                }
                if hit && fe.kind == 1 {
                    return Ok(Value::TRUE);
                }
            } else if fe.kind == 4 {
                if r.is_empty() {
                    return Ok(Value::from_bool((fe.aux & 1) == 0));
                }
                let bail = (fe.aux & 2) != 0;
                let mut bailed = false;
                for &b in r {
                    if b < 128 {
                        let m = if b < 64 { fe.mask_lo } else { fe.mask_hi };
                        if ((m >> (b & 63)) & 1) == 0 {
                            return Ok(Value::FALSE);
                        }
                    } else if bail {
                        bailed = true;
                        break;
                    } else {
                        return Ok(Value::FALSE);
                    }
                }
                if !bailed {
                    return Ok(Value::TRUE);
                }
            } else if fe.kind == 5 {
                if crate::simd::find_byte_simd(r, fe.aux as u8).is_none() {
                    return Ok(Value::FALSE);
                }
            } else if fe.kind == 2 {
                if r.is_empty() {
                    return Ok(Value::FALSE);
                }
                let b = r[0];
                if b < 128 {
                    let m = if b < 64 { fe.mask_lo } else { fe.mask_hi };
                    if ((m >> (b & 63)) & 1) == 0 {
                        return Ok(Value::FALSE);
                    }
                }
            }
        }
    }
    let host_bounded = avail != u64::MAX && avail <= MAX_BACKTRACK_STEPS as u64;
    let step_budget = if avail == u64::MAX {
        MAX_BACKTRACK_STEPS
    } else {
        avail.min(MAX_BACKTRACK_STEPS as u64) as usize
    };
    let compiled_ptr = Arc::as_ptr(vm.regexps.get(compiled_id).unwrap());
    let mut scratch = vm.regexp_scratch.take().unwrap_or_default();
    let (res, steps_used) = unsafe {
        let (r, tb, _, _) = string_parts(&vm.heap, str_ptr);
        let input = if tb {
            RegExpInput::Utf16(r)
        } else {
            RegExpInput::Latin1(r)
        };
        (*compiled_ptr).test_at_budgeted_with_scratch(input, 0, step_budget, &mut scratch)
    };
    vm.regexp_scratch = Some(scratch);
    let host_exhausted = matches!(res, Err(RegExpError::BudgetExceeded)) && host_bounded;
    let charge = if host_exhausted {
        (steps_used as u64).saturating_add(1)
    } else {
        steps_used as u64
    };
    if vm.charge_runtime_fuel(charge).is_err() || host_exhausted {
        if host_exhausted && vm.nested_rust_depth > 0 {
            vm.overdraw_exceeded = true;
        }
        vm.mark_budget_exceeded();
        return Err(vm.make_range_error("execution budget exceeded"));
    }
    match res {
        Ok(Some(_)) => Ok(Value::TRUE),
        Ok(None) => Ok(Value::FALSE),
        Err(RegExpError::Syntax(s)) => Err(vm.make_syntax_error(&s)),
        Err(RegExpError::BudgetExceeded | RegExpError::StackOverflow) => {
            Err(vm.make_range_error("RegExp execution budget exceeded"))
        }
    }
}

// @ref LLP 0007.020#2.2 — a fresh spread result can copy the storage
// of a dense array whose only extra property is its read-only length.
fn copy_array_values(vm: &mut Vm, dst: Value, src: Value) -> bool {
    if !src.is_object()
        || dst == src
        || !vm.can_nursery_bump()
        || vm.state.gc_stress != 0
        || vm.profiler.is_some()
        || vm.deadline.is_some()
        || vm.interrupt_handle.is_some()
    {
        return false;
    }
    let from = src.as_ptr().unwrap();
    let to = dst.as_ptr().unwrap();
    // SAFETY: dst and src are objects. Check the cell kinds before
    // inspecting array fields. No allocation or JS runs during the probe.
    let (dh, sh) = unsafe {
        (
            *vm.heap.ptr_to_raw(to).cast::<CellHeader>(),
            *vm.heap.ptr_to_raw(from).cast::<CellHeader>(),
        )
    };
    let len = sh.extra;
    if dh.kind() != Some(CellKind::Array)
        || dh.extra != 0
        || dh.meta & (FLAG_FROZEN | ibex_heap::FLAG_ARRAY_HAS_INDEX_PROPS) != 0
        || sh.kind() != Some(CellKind::Array)
        || !matches!(sh.aux(), 1 | 2)
        || !(1..=1024).contains(&len)
    {
        return false;
    }
    // SAFETY: the source is a SmallValue-backed ArrayCell.
    let array = unsafe { &*vm.heap.ptr_to_raw(from).cast::<ArrayCell>() };
    let storage = array.storage;
    if storage.is_null() || array.proto != vm.roots.intrinsics.array_proto
        || !crate::array_generic::only_array_length(vm, array.props)
        // The destination must have the same default prototype, with
        // unmodified iterator methods and no own properties.
        || builtin_is_fast_array(vm, &[dst]) != Value::TRUE
    {
        return false;
    }
    let size = ibex_heap::sv_array_size(len) as u32;
    let start = vm.state.nursery_ptr;
    let Some(end) = start
        .checked_add(size)
        .filter(|&p| p <= vm.state.nursery_end)
    else {
        return false;
    };
    // SAFETY: copy only initialized elements to fresh, disjoint storage.
    // No collecting call occurs between reading and publishing the slots.
    unsafe {
        let old = vm.heap.ptr_to_raw(storage).cast::<SmallValueArrayCell>();
        if len > (*old).len || len > (*old).header.extra {
            return false;
        }
        let slots = core::slice::from_raw_parts(old.add(1).cast::<SmallValue>(), len as usize);
        if slots.contains(&SmallValue::EMPTY) {
            return false;
        }
        // As in alloc_array, reserve before initialization. ptr_to_raw
        // requires an already initialized, unpoisoned cell.
        vm.state.nursery_ptr = end;
        vm.heap.nursery_ptr = end;
        let new = HeapPtr32::new(start);
        let data = vm
            .state
            .cage_base
            .add(start as usize)
            .cast::<SmallValueArrayCell>();
        (*data).header = CellHeader::new(CellKind::SmallValueArray, 0, 0, len);
        (*data).len = len;
        (*data).pad = 0;
        core::ptr::copy_nonoverlapping(slots.as_ptr(), data.add(1).cast(), slots.len());
        let target = vm.heap.ptr_to_raw(to).cast::<ArrayCell>();
        (*target).header = CellHeader::new(
            CellKind::Array,
            dh.flags(),
            ElementsKind::PackedValues as u16,
            len,
        );
        (*target).storage = new;
        vm.heap.write_barrier_ptr(to, new);
    }
    true
}

/// `BuiltinId::ArrayAppendIterable(dst_arr, iterable)`: append all elements of `iterable`
/// into `dst_arr` with zero-allocation fast paths for standard `Array` and built-in iterators
/// (`Map.values/keys`, `Set.values`, `Array.values`), falling back to full ES262 iteration.
pub fn builtin_array_append_iterable(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let dst = args.first().copied().unwrap_or(Value::UNDEFINED);
    let src = args.get(1).copied().unwrap_or(Value::UNDEFINED);
    if !dst.is_object() {
        return Err(vm.make_type_error("ArrayAppendIterable target is not an array"));
    }
    if copy_array_values(vm, dst, src) {
        return Ok(Value::UNDEFINED);
    }
    let saved = vm.push_root(dst);
    vm.push_root(src);

    // Fast path 1: standard unmodified Array.
    if builtin_is_fast_array(vm, &[src]) == Value::TRUE {
        if crate::fast_paths::try_fast_append_array(vm, vm.root_at(saved).as_ptr().unwrap(), vm.root_at(saved + 1).as_ptr().unwrap()) {
            vm.pop_roots(saved);
            return Ok(Value::UNDEFINED);
        }
        let len = array_len(vm, src.as_ptr().unwrap());
        // Upfront O(1) T2 storage check: pushing `len` elements cannot possibly fit if `len * 4 > max_heap_bytes`.
        if len.saturating_mul(4) > vm.heap.max_heap_bytes {
            vm.heap.latch_oom();
            vm.state.status = crate::abi::DISPATCH_OOM;
            vm.pop_roots(saved);
            return Err(vm.make_range_error("Out of memory"));
        }
        for i in 0..len {
            let s_ptr = vm.root_at(saved + 1).as_ptr().unwrap();
            let v = array_get(vm, s_ptr, i);
            let d_ptr = vm.root_at(saved).as_ptr().unwrap();
            if array_push(vm, d_ptr, v).is_err() {
                vm.pop_roots(saved);
                return Err(vm.make_range_error("Out of memory"));
            }
        }
        vm.pop_roots(saved);
        return Ok(Value::UNDEFINED);
    }

    // Fast path 2: built-in heap iterator with unmodified `iter_proto` (e.g. `[...map.values()]`).
    if src.is_object() {
        let iter_ptr = src.as_ptr().unwrap();
        let hdr = unsafe { *(vm.heap.ptr_to_raw(iter_ptr) as *const CellHeader) };
        if hdr.kind() == Some(CellKind::Object)
            && vm.shapes.is_iterator(hdr.extra)
            && vm.shapes.get(hdr.extra).prop_count == 4
            && !vm.roots.iter_proto.is_null()
        {
            let proto = unsafe { (*(vm.heap.ptr_to_raw(iter_ptr) as *const ObjectCell)).proto };
            let proto_ok = proto == vm.roots.iter_proto && {
                let cur_epoch = vm.shapes.proto_epoch;
                if vm.fast_array_iter_epoch == cur_epoch {
                    vm.fast_array_iter_ok
                } else {
                    let ok = check_array_iterator_unmodified(vm);
                    vm.fast_array_iter_epoch = cur_epoch;
                    vm.fast_array_iter_ok = ok;
                    ok
                }
            };
            if proto_ok {
                let (target_sv, idx_sv, kind_sv, slot3_sv) = unsafe {
                    let slots = object_inline_slots_mut(vm.heap.cage_base(), iter_ptr);
                    (slots[0], slots[1], slots[2], slots[3])
                };
                let kind_raw = kind_sv.as_smi().unwrap_or(ITER_EXHAUSTED_BIT);
                if (kind_raw & ITER_EXHAUSTED_BIT) != 0 {
                    vm.pop_roots(saved);
                    return Ok(Value::UNDEFINED);
                }
                if let Some(kind) = iter_kind_from_u8((kind_raw & 0xff) as u8) {
                    let raw_idx = idx_sv.as_smi().unwrap_or(0) as u32;
                    let cur_ent = if slot3_sv.tag() == ibex_value::STAG_CELL {
                        slot3_sv.as_ptr().unwrap_or(HeapPtr32::NULL)
                    } else {
                        HeapPtr32::NULL
                    };
                    let target = vm.unpack_small_value(target_sv);
                    let t_root = vm.push_root(target);
                    match kind {
                        IterKind::MapKeys | IterKind::MapValues => {
                            let col = target.as_ptr().unwrap();
                            let (entries, resolved_idx) =
                                crate::collections::resolve_entries_cursor(vm, col, cur_ent, raw_idx);
                            if !entries.is_null() {
                                let elen = unsafe {
                                    (*(vm.heap.ptr_to_raw(entries) as *const SmallValueArrayCell))
                                        .len as usize
                                };
                                let mut i = (resolved_idx as usize) * 2;
                                while i + 2 <= elen {
                                    let col_live = vm.root_at(t_root).as_ptr().unwrap();
                                    let ent_live = unsafe {
                                        (*(vm.heap.ptr_to_raw(col_live) as *const CollectionCell))
                                            .entries
                                    };
                                    let raw = vm.heap.ptr_to_raw(ent_live);
                                    let k_sv = unsafe {
                                        *(raw.add(
                                            core::mem::size_of::<SmallValueArrayCell>() + i * 4,
                                        )
                                            as *const SmallValue)
                                    };
                                    if k_sv != SmallValue::EMPTY {
                                        let pick = if kind == IterKind::MapKeys {
                                            k_sv
                                        } else {
                                            unsafe {
                                                *(raw.add(
                                                    core::mem::size_of::<SmallValueArrayCell>()
                                                        + (i + 1) * 4,
                                                )
                                                    as *const SmallValue)
                                            }
                                        };
                                        let v = vm.unpack_small_value(pick);
                                        let d_ptr = vm.root_at(saved).as_ptr().unwrap();
                                        if array_push(vm, d_ptr, v).is_err() {
                                            vm.pop_roots(saved);
                                            return Err(vm.make_range_error("Out of memory"));
                                        }
                                    }
                                    i += 2;
                                }
                            }
                            let it_live = vm.root_at(saved + 1).as_ptr().unwrap();
                            mark_exhausted(vm, it_live, kind_raw);
                            vm.pop_roots(saved);
                            return Ok(Value::UNDEFINED);
                        }
                        IterKind::SetValues => {
                            let col = target.as_ptr().unwrap();
                            let (entries, resolved_idx) =
                                crate::collections::resolve_entries_cursor(vm, col, cur_ent, raw_idx);
                            if !entries.is_null() {
                                let elen = unsafe {
                                    (*(vm.heap.ptr_to_raw(entries) as *const SmallValueArrayCell))
                                        .len as usize
                                };
                                let mut i = resolved_idx as usize;
                                while i < elen {
                                    let col_live = vm.root_at(t_root).as_ptr().unwrap();
                                    let ent_live = unsafe {
                                        (*(vm.heap.ptr_to_raw(col_live) as *const CollectionCell))
                                            .entries
                                    };
                                    let raw = vm.heap.ptr_to_raw(ent_live);
                                    let v_sv = unsafe {
                                        *(raw.add(
                                            core::mem::size_of::<SmallValueArrayCell>() + i * 4,
                                        )
                                            as *const SmallValue)
                                    };
                                    if v_sv != SmallValue::EMPTY {
                                        let v = vm.unpack_small_value(v_sv);
                                        let d_ptr = vm.root_at(saved).as_ptr().unwrap();
                                        if array_push(vm, d_ptr, v).is_err() {
                                            vm.pop_roots(saved);
                                            return Err(vm.make_range_error("Out of memory"));
                                        }
                                    }
                                    i += 1;
                                }
                            }
                            let it_live = vm.root_at(saved + 1).as_ptr().unwrap();
                            mark_exhausted(vm, it_live, kind_raw);
                            vm.pop_roots(saved);
                            return Ok(Value::UNDEFINED);
                        }
                        _ => {}
                    }
                    vm.pop_roots(t_root);
                }
            }
        }
    }

    // Warm C-side caches for `Map` / `Set` / generator spread before general ES262 fallback.
    if vm.state.iter_proto_clean_epoch != vm.state.proto_epoch {
        crate::iter_ops::refresh_iter_proto_clean_epoch(vm);
    }
    let src_live = vm.root_at(saved + 1);
    if src_live.is_object()
        && let Some(sp) = src_live.as_ptr()
    {
        crate::compact_slow::cache_self_iterator_shape(vm, sp);
    }
    let items = match crate::collections::collect_iterable(vm, src_live) {
        Ok(v) => v,
        Err(e) => {
            vm.pop_roots(saved);
            return Err(e);
        }
    };
    let item_base = vm.roots.handles.len();
    for &it in &items {
        vm.push_root(it);
    }
    for i in 0..items.len() {
        let v = vm.root_at(item_base + i);
        let d_ptr = vm.root_at(saved).as_ptr().unwrap();
        if array_push(vm, d_ptr, v).is_err() {
            vm.pop_roots(saved);
            return Err(vm.make_range_error("Out of memory"));
        }
    }
    vm.pop_roots(saved);
    Ok(Value::UNDEFINED)
}
