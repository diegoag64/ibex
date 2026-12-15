//! @ref LLP 0032.003#2.3 — fuse enumeration and a data-only record copy.
use super::*;
use ibex_aot::analyze::{RegSet, op_use_def};

// @ref LLP 0032.003#2.3 — the shorter split loop can now pass the
// SSA precheck. Still offer indexed copies to the ordinary key scan.
pub(super) fn candidate(meta: &FunctionMeta, code: &[DecodedInst]) -> bool {
    use Op::*;
    meta.exc_count != 0
        && meta.code_len <= 512
        && code.len() > 24
        && code.iter().any(|d| matches!(d.op, PutByVal { .. }))
        && code.windows(2).any(|w| {
            matches!((w[0].op, w[1].op),
            (CallProp1 { dst, .. }, CallBuiltin { base, bid, argc: 1, .. })
                if base == dst && bid == BuiltinId::IsFastArray as u16)
        })
        && code
            .iter()
            .any(|d| matches!(d.op, JTrue { target, .. } if target < d.pc))
}

struct CopyLoop {
    argument: u8,
    source: u8,
    dest: u8,
    extract: Option<(u8, String)>,
    exit: usize,
    filter: Option<Filter>,
}

// Follow only the IsFastArray arm. The original loop remains reachable
// for custom iteration, unobserved shapes and all effectful cases.
fn recognize(view: &ModuleView<'_>, id: u32, code: &[DecodedInst], pos: usize) -> Option<CopyLoop> {
    use Op::*;
    let at = |pc| code.binary_search_by_key(&pc, |d| d.pc).ok();
    let CallProp1 {
        dst: keys,
        a0: argument,
        ..
    } = code[pos].op
    else {
        return None;
    };
    let [check, branch, zero, tail @ ..] = code.get(pos + 1..)? else {
        return None;
    };
    let (step, tail) = match tail.first()?.op {
        LoadI8 { dst, imm: 1 } => (Some(dst), &tail[1..]),
        _ => (None, tail),
    };
    let [it, method, done, head, ..] = tail else {
        return None;
    };
    let CallBuiltin {
        dst: fast,
        bid,
        base,
        argc: 1,
    } = check.op
    else {
        return None;
    };
    let LoadZero(i) = zero.op else { return None };
    let Jmp { target: header } = head.op else {
        return None;
    };
    if bid != BuiltinId::IsFastArray as u16
        || base != keys
        || header <= head.pc
        || !matches!(branch.op, JFalse {cond, ..} if cond == fast)
        || !matches!(it.op, LoadUndef(_))
        || !matches!(method.op, LoadUndef(_))
        || !matches!(done.op, LoadTrue(_))
    {
        return None;
    }
    let start = at(header)?;
    let (len, get, body, after, latch) = if let Some(unit) = step {
        let [test, length, less, out, get, inc, next, ..] = code.get(start..)? else {
            return None;
        };
        let GetLength { dst: len, obj } = length.op else {
            return None;
        };
        let Jmp { target: after } = out.op else {
            return None;
        };
        let Jmp { target: body } = next.op else {
            return None;
        };
        if obj != keys
            || !matches!(test.op, JFalse {cond,..} if cond == fast)
            || body <= next.pc
            || less.op
                != (JLessN {
                    a: i,
                    b: len,
                    target: get.pc,
                })
            || inc.op
                != (AddN {
                    dst: i,
                    a: i,
                    b: unit,
                })
        {
            return None;
        }
        (len, get, body, after, Jmp { target: header })
    } else {
        let [length, bound, get, inc, bind, ..] = code.get(start..)? else {
            return None;
        };
        let JLeN {
            a,
            b,
            target: after,
        } = bound.op
        else {
            return None;
        };
        if length.op != (GetLength { dst: a, obj: keys })
            || b != i
            || inc.op
                != (AddI8N {
                    dst: i,
                    src: i,
                    imm: 1,
                })
        {
            return None;
        }
        (
            a,
            get,
            bind.pc,
            after,
            JTrue {
                cond: fast,
                target: header,
            },
        )
    };
    let GetByVal {
        dst: item,
        obj: array,
        key: index,
    } = get.op
    else {
        return None;
    };
    if array != keys || index != i {
        return None;
    }
    let mut p = at(body)?;
    let Mov { dst: key, src } = code[p].op else {
        return None;
    };
    if src != item {
        return None;
    }
    p += 1;
    let mut extract = None;
    let mut extra_source = None;
    let mut temps = RegSet::EMPTY;
    let expected = 5 + usize::from(step.is_some());
    for r in [keys, fast, i, len, item].into_iter().chain(step) {
        temps.insert(r);
    }
    if temps.len() != expected
        || [it, method, done]
            .iter()
            .any(|d| !op_use_def(d.op, 256).1.intersect(temps).is_empty())
    {
        return None;
    }
    temps.insert(key);
    if temps.len() != expected + 1 {
        return None;
    }
    if let LoadStr { dst: literal, sid } = code.get(p)?.op {
        let [_, cmp, read, skip, copy, _, back, ..] = code.get(p..)? else {
            return None;
        };
        let GetByVal { dst, obj, key: k } = read.op else {
            return None;
        };
        if cmp.op
            != (JStrictNeq {
                a: key,
                b: literal,
                target: copy.pc,
            })
            || k != key
            || skip.op != (Jmp { target: back.pc })
            || (temps.contains(literal) && literal != len)
        {
            return None;
        }
        temps.insert(literal);
        if view.string_entry(sid)?.raw.len() > 128 {
            return None;
        }
        let name = view.string_to_rust(sid)?;
        if !name.is_ascii() {
            return None;
        }
        extract = Some((dst, name));
        extra_source = Some(obj);
        p += 4;
    }
    let [read, put, back, ..] = code.get(p..)? else {
        return None;
    };
    let GetByVal {
        dst: val,
        obj: source,
        key: k,
    } = read.op
    else {
        return None;
    };
    let PutByVal {
        obj: dest,
        key: to,
        val: v,
    } = put.op
    else {
        return None;
    };
    if k != key
        || to != key
        || v != val
        || back.op != latch
        || after <= back.pc
        || extra_source.is_some_and(|s| s != source)
        || (temps.contains(val) && val != item && val != len)
    {
        return None;
    }
    let exit = at(after)?;
    // Include all definitions, even the iterator bookkeeping on the fast
    // arm. Only the optional extracted field can be live at the join.
    for d in &code[pos..=p + 2] {
        temps.union_with(op_use_def(d.op, 256).1);
    }
    if let Some((r, _)) = extract.as_ref() {
        if *r == dest
            || *r == source
            || code[pos..=p + 2]
                .iter()
                .filter(|d| op_use_def(d.op, 256).1.contains(*r))
                .count()
                != 1
        {
            return None;
        }
        temps.remove(*r);
    }
    if source == dest
        || temps.contains(source)
        || temps.contains(dest)
        || !scan_liveness(view, id, code)?
            .live_in_at_pc(after)
            .intersect(temps)
            .is_empty()
    {
        return None;
    }
    Some(CopyLoop {
        argument,
        source,
        dest,
        extract,
        exit,
        filter: None,
    })
}

struct Filter {
    binding: Op,
    method: forward::ObjectSlot,
    excluded: Vec<String>,
}

// @ref LLP 0032.003#2.3 — the for-in instruction already checked the source
// prototype and enumeration epoch. Require the exact ownership and filter
// branches, and prove that none of the skipped registers are live on exit.
fn filtered(
    vm: &Vm,
    view: &ModuleView<'_>,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    pos: usize,
) -> Option<CopyLoop> {
    use Op::*;
    let [start, length, zero, less, out, ..] = code.get(pos..)? else {
        return None;
    };
    let CallBuiltin {
        dst: keys,
        base: argument,
        argc: 1,
        bid,
    } = start.op
    else {
        return None;
    };
    let GetLength { dst: len, obj } = length.op else {
        return None;
    };
    let LoadZero(i) = zero.op else { return None };
    let Jmp { target: after } = out.op else {
        return None;
    };
    let exit = code.binary_search_by_key(&after, |d| d.pc).ok()?;
    let [
        get,
        has,
        absent,
        save,
        load,
        call,
        skip,
        filters @ ..,
        read,
        put,
        back,
    ] = code.get(pos + 5..exit)?
    else {
        return None;
    };
    let GetByVal {
        dst: item,
        obj: array,
        key: index,
    } = get.op
    else {
        return None;
    };
    let In {
        dst: test,
        key: name,
        obj: record,
    } = has.op
    else {
        return None;
    };
    let Mov { dst: key, src } = save.op else {
        return None;
    };
    let (receiver, holder) = match load.op {
        GetByIdx { dst, obj, .. } => (dst, obj),
        LoadCell { dst, cell } => (dst, cell),
        _ => return None,
    };
    let CallProp2 {
        dst,
        obj: callee,
        a0: source,
        a1,
        ic,
        ..
    } = call.op
    else {
        return None;
    };
    let PutByVal {
        obj: dest,
        key: to,
        val,
    } = put.op
    else {
        return None;
    };
    if bid != BuiltinId::ForInKeys as u16
        || obj != keys
        || array != keys
        || index != i
        || less.op
            != (JLessN {
                a: i,
                b: len,
                target: get.pc,
            })
        || name != item
        || record != argument
        || absent.op
            != (JFalse {
                cond: test,
                target: back.pc,
            })
        || src != item
        || receiver != test
        || callee != receiver
        || a1 != key
        || dst != item
        || skip.op
            != (JFalse {
                cond: item,
                target: back.pc,
            })
        || filters.len() > 8
        || !filters.len().is_multiple_of(2)
        || read.op
            != (GetByVal {
                dst: item,
                obj: source,
                key,
            })
        || to != key
        || val != item
        || back.op
            != (IncAndJLessN {
                ra: i,
                rb: len,
                target: get.pc,
            })
    {
        return None;
    }
    let mut temps = RegSet::EMPTY;
    for r in [keys, len, i, item, test, key] {
        temps.insert(r);
    }
    if temps.len() != 6
        || dest == source
        || [source, argument, holder, dest]
            .iter()
            .any(|&r| temps.contains(r))
        || !scan_liveness(view, id, code)?
            .live_in_at_pc(after)
            .intersect(temps)
            .is_empty()
    {
        return None;
    }
    let mut excluded = Vec::new();
    for pair in filters.as_chunks::<2>().0 {
        let LoadStr { dst, sid } = pair[0].op else {
            return None;
        };
        if dst != test
            || pair[1].op
                != (JStrictEq {
                    a: key,
                    b: test,
                    target: back.pc,
                })
            || view.string_entry(sid)?.raw.len() > 128
        {
            return None;
        }
        let name = view.string_to_rust(sid)?;
        if !name.is_ascii() {
            return None;
        }
        excluded.push(name);
    }
    let method = forward::ObjectSlot::prototype(vm, module, id, ic, BuiltinId::FunctionCall)?;
    Some(CopyLoop {
        argument,
        source,
        dest,
        exit,
        extract: None,
        filter: Some(Filter {
            binding: load.op,
            method,
            excluded,
        }),
    })
}

struct Layout {
    ticks: i32,
    omit: u8,
    shape: u32,
    result: u32,
    count: i32,
    capture: Option<(i32, u8)>,
}

fn layout(vm: &Vm, shape: u32, proto: u32, plan: &CopyLoop) -> Option<Layout> {
    use ibex_vm::shape::PROP_DEFAULT;
    if !vm.shapes.is_valid_id(shape) {
        return None;
    }
    let cache = vm.shapes.get(shape).enum_cache.as_ref()?;
    if !cache.all_default_assignable
        || !cache.sym_keys.is_empty()
        || !(1..=4).contains(&cache.str_keys.len())
    {
        return None;
    }
    let mut result = vm.shapes.root_shape_id();
    let mut capture = None;
    let mut omit = 0;
    for (i, &(atom, slot)) in cache.str_keys.iter().enumerate() {
        let name = vm.roots.atoms.get_str(atom);
        if slot != i as u32 || !name.is_ascii() || name.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        if let Some((r, excluded)) = &plan.extract
            && name == excluded
        {
            capture = Some((i as i32, *r));
            continue;
        }
        if plan
            .filter
            .as_ref()
            .is_some_and(|f| f.excluded.iter().any(|k| k == name))
        {
            omit |= 1 << i;
            continue;
        }
        // No inherited setter or read-only property. Follow existing
        // transitions only. The compiler never interns a property here.
        if vm.shapes.lookup(proto, atom).is_some() {
            return None;
        }
        result = vm
            .shapes
            .get(result)
            .transitions
            .as_slice()
            .iter()
            .find(|&&(k, attrs, _)| k == atom && attrs == PROP_DEFAULT)?
            .2;
    }
    Some(Layout {
        // For-in falls through the last increment. The Object.keys loop
        // always jumps back to its header, even after the last item.
        ticks: cache.str_keys.len() as i32 - i32::from(plan.filter.is_some()),
        omit,
        shape,
        result,
        count: cache.str_keys.len() as i32,
        capture,
    })
}

pub(super) fn try_emit(
    a: &mut X64Asm<'_>,
    vm: &Vm,
    view: &ModuleView<'_>,
    (module, id): (u32, u32),
    code: &[DecodedInst],
    pos: usize,
    labels: &[Label],
) {
    let candidate = match code[pos].op {
        Op::CallBuiltin { .. } if std::env::var_os("IBEX_JIT_NO_FILTER_FUSION").is_none() => {
            filtered(vm, view, module, id, code, pos)
        }
        _ => recognize(view, id, code, pos),
    };
    let Some(plan) = candidate else {
        return;
    };
    if std::env::var_os("IBEX_JIT_NO_KEY_COPY").is_some() {
        return;
    }
    let object_proto = vm.roots.intrinsics.object_proto;
    if object_proto.is_null() {
        return;
    }
    // SAFETY: the live intrinsic is a rooted object. Retain only its
    // immutable shape ID and reload the current pointer in generated code.
    let proto = unsafe {
        (*vm.heap
            .ptr_to_raw(object_proto)
            .cast::<ibex_heap::CellHeader>())
        .extra
    };
    if !vm.shapes.is_valid_id(proto) || vm.shapes.is_dict(proto) {
        return;
    }
    let limit = if std::env::var_os("IBEX_JIT_NO_COPY_WARMUP").is_none() {
        32
    } else {
        16
    };
    let layouts: Vec<_> = vm
        .caches
        .for_in_cache
        .iter()
        .filter_map(|entry| layout(vm, entry.shape_id, proto, &plan))
        .take(limit)
        .collect();
    if layouts.is_empty() {
        return;
    }
    #[cfg(test)]
    if plan.filter.is_none() {
        EMITTED.set(true);
    }
    let miss = a.buf.new_label();
    a.mov_rm32(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, miss);
    if let Some(filter) = &plan.filter {
        // Both reads are non-collecting. A miss leaves all guest registers
        // untouched and continues with ordinary enumeration.
        match filter.binding {
            Op::LoadCell { cell, .. } => read_cell(a, REGS, cell, miss),
            Op::GetByIdx { obj, .. } => {
                own::indexed_read(a, REGS, obj, filter.binding);
                a.jcc(Cc::E, miss);
            }
            _ => unreachable!(),
        }
        guard_ownership(a, filter.method, miss);
    } else {
        a.mov_rm32(SCR0, R_VM, VM_OFF_FAST_ARRAY_VALID_EPOCH as i32);
        a.mov_rm32(SCR1, R_VM, VM_OFF_PROTO_EPOCH as i32);
        a.cmp32_rr(SCR0, SCR1);
        a.jcc(Cc::Ne, miss);
    }
    // Require a writable, empty nursery object with ordinary Object.prototype.
    a.mov_rm64(SCR0, REGS, offset(plan.dest));
    forward::untag_object(a, miss);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
    a.cmp32_rr(SCR0, SCR1);
    a.jcc(Cc::B, miss);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.cmp32_rr(SCR0, SCR1);
    a.jcc(Cc::Ae, miss);
    let dst = Gpr::R8;
    a.lea_sib(dst, R_CAGE, SCR0, 1, 0);
    a.mov_rm64(SCR1, dst, 0);
    a.mov_ri64(
        SCR2,
        u64::from(CELL_OBJECT) | (4 << 16) | (u64::from(vm.shapes.root_shape_id()) << 32),
    );
    a.cmp_rr(SCR1, SCR2);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR0, R_VM, VM_OFF_OBJECT_PROTO as i32);
    a.mov_rm32(SCR1, dst, OBJ_OFF_PROTO as i32);
    a.cmp32_rr(SCR0, SCR1);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 4);
    a.cmp32_ri(SCR1, proto as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, OBJ_OFF_PROTO as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::Ne, miss);
    a.mov_rm64(SCR0, REGS, offset(plan.source));
    if plan.argument != plan.source {
        a.mov_rm64(SCR1, REGS, offset(plan.argument));
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::Ne, miss);
    }
    forward::untag_object(a, miss);
    let src = Gpr::R9;
    a.lea_sib(src, R_CAGE, SCR0, 1, 0);
    a.mov_rm32(SCR1, src, 0);
    a.and32_ri(SCR1, 0xffff00ff);
    a.cmp32_ri(SCR1, i32::from(CELL_OBJECT) | (4 << 16));
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR1, src, 4);
    let mut cases = Vec::new();
    for layout in layouts {
        let l = a.buf.new_label();
        a.cmp32_ri(SCR1, layout.shape as i32);
        a.jcc(Cc::E, l);
        cases.push((l, layout));
    }
    a.jmp(miss);
    for (l, layout) in cases {
        a.buf.bind(l);
        layout.emit(a, src, dst, miss, labels[plan.exit]);
    }
    a.buf.bind(miss);
}

impl Layout {
    fn emit(&self, a: &mut X64Asm<'_>, src: Gpr, dst: Gpr, miss: Label, exit: Label) {
        let slot = |i| OBJ_OFF_SLOTS as i32 + i * 4;
        a.mov_rm32(SCR3, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.cmp32_ri(SCR3, self.count);
        a.jcc(Cc::Be, miss);
        for i in 0..self.count {
            a.mov_rm32(SCR0, src, slot(i));
            a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
            a.jcc(Cc::E, miss);
            // Extraction unpacks to a full Value and cannot alias a numeric box.
            if self.omit & (1 << i) != 0 || self.capture.is_some_and(|(s, _)| s == i) {
                continue;
            }
            a.and32_ri(SCR0, SV_TAG_MASK);
            a.cmp32_ri(SCR0, SV_TAG_BOXED_DOUBLE as i32);
            a.jcc(Cc::E, miss);
        }
        // All guards precede the first store. The destination is in the
        // nursery and distinct from the nonempty source. No barriers or GC.
        a.sub_ri32(SCR3, self.ticks);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR3);
        let mut j = 0;
        for i in 0..self.count {
            if self.omit & (1 << i) != 0 || self.capture.is_some_and(|(s, _)| s == i) {
                continue;
            }
            a.mov_rm32(SCR0, src, slot(i));
            a.mov_mr32(dst, slot(j), SCR0);
            j += 1;
        }
        a.mov_ri32(SCR0, self.result as i32);
        a.mov_mr32(dst, 4, SCR0);
        if let Some((s, r)) = self.capture {
            a.mov_rm32(SCR0, src, slot(s));
            call_vm_stub(a, JitStubId::UnpackSv, SCR1);
            a.mov_mr64(REGS, offset(r), SCR0);
        }
        a.jmp(exit);
    }
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
mod tests {
    use super::super::tests::compare;
    use super::*;

    #[test]
    fn filtered_copy_reads_the_current_binding_and_counts_only_taken_edges() {
        let src = r#"
            const methods = [Object.prototype.hasOwnProperty];
            function copy(src, ...args) {
                const out = {};
                let id = "";
                if (src.id !== undefined) id = "" + src.id;
                for (const k in src) {
                    if (methods[0].call(src, k) && k !== "id" && k !== "omit") out[k] = src[k];
                }
                out.id = "[" + id + "]";
                out.extra = args.join(",");
                return out;
            }
            const x = {id: 3, a: 12, omit: true, b: undefined};
            const y = {id: 9};
            for (let i=0; i<10; ++i) print(JSON.stringify(copy(i%2 ? x : y,i)));
            let reads=0;
            x.a = 2.5;
            print(JSON.stringify(copy(x)));
            x.a = 8;
            const has = methods[0];
            methods[0] = function(){++reads; return false};
            print(JSON.stringify(copy(x)), reads);
            Object.defineProperty(methods, "0", {get(){++reads; return has}});
            print(JSON.stringify(copy(x)), reads);
            Object.defineProperty(Object.prototype, "a", {set(v){reads+=v}});
            print(JSON.stringify(copy(x)), reads);
        "#;
        compare(
            src,
            |op| matches!(op, Op::CallBuiltin {bid,..} if bid == BuiltinId::ForInKeys as u16),
        );
    }

    #[test]
    fn copying_fields_observes_changed_iterators_and_inherited_setters() {
        let src = r#"
            function copy(src, ...args) {
                const out = {};
                let id = null;
                for (const k of Object.keys(src)) {
                    if (k === "id") id = src[k];
                    else out[k] = src[k];
                }
                if (args.length === 1) out.extra = args[0];
                return {out, id};
            }
            const x = {name:"x",id:12,n:2};
            const y = {name:"y",n:undefined};
            for (let i=0; i<14; ++i) print(JSON.stringify(copy(i%2 ? x : y,i)));
            let calls = 0;
            x.id = -0;
            x.n = 2.5;
            print(Object.is(copy(x).id,-0),copy(x).out.n);
            x.id = x;
            x.n = 4;
            print(copy(x).id === x);
            const original = Array.prototype[Symbol.iterator];
            Array.prototype[Symbol.iterator] = function() {
                ++calls;
                return {next(){return {done:true}}};
            };
            print(JSON.stringify(copy(x).out), calls);
            Array.prototype[Symbol.iterator] = original;
            Object.defineProperty(Object.prototype, "n", {set(v){ calls += v; }});
            print(JSON.stringify(copy(x).out), calls);
        "#;
        compare(src, |op| matches!(op, Op::NewRestArray { .. }));
    }

    #[test]
    fn copying_all_fields_preserves_aliases_and_slow_keys() {
        super::EMITTED.set(false);
        let src = r#"
            function copy(src, out) {
                for (const k of Object.keys(src)) out[k] = src[k];
                return out;
            }
            const x = {a:1,b:2};
            for (let i=0; i<15; ++i) print(JSON.stringify(copy(x, {})));
            print(JSON.stringify(copy(x,x)),JSON.stringify(copy(x,{b:1})));
            let calls = 0;
            const y = {a:1,get b(){++calls; throw 7}};
            const out = {};
            try { copy(y,out); } catch (e) {print(e, out.a, calls)}
            print(JSON.stringify(copy({"2":1,"1":2,[Symbol("s")]:3},{})));
        "#;
        compare(src, |op| matches!(op, Op::PutByVal { .. }));
        if std::env::var_os("IBEX_JIT_NO_KEY_COPY").is_none() {
            assert!(super::EMITTED.get());
        }
    }
}
