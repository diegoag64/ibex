//! @ref LLP 0032.003#2.3 — fuse enumeration and a data-only record copy.
use super::*;
use ibex_bc::record_copy;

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

fn copy_name(view: &ModuleView<'_>, sid: u32) -> Option<String> {
    if view.string_entry(sid)?.raw.len() > 128 {
        return None;
    }
    let name = view.string_to_rust(sid)?;
    name.is_ascii().then_some(name)
}

fn recognize(view: &ModuleView<'_>, id: u32, code: &[DecodedInst], pos: usize) -> Option<CopyLoop> {
    let plan = record_copy::recognize(code, pos, |pc| {
        Some(scan_liveness(view, id, code)?.live_in_at_pc(pc))
    })?;
    let extract = match plan.extract {
        Some((reg, sid)) => Some((reg, copy_name(view, sid)?)),
        None => None,
    };
    Some(CopyLoop {
        argument: plan.argument,
        source: plan.source,
        dest: plan.dest,
        exit: plan.exit,
        filter: None,
        extract,
    })
}

struct Filter {
    binding: Op,
    method: forward::ObjectSlot,
    excluded: Vec<String>,
}

// @ref LLP 0032.003#2.3 — the baseline emitter reloads a captured
// predicate and resolves the method on its current prototype.
fn filtered(
    vm: &Vm,
    view: &ModuleView<'_>,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    pos: usize,
) -> Option<CopyLoop> {
    let plan = record_copy::filtered(code, pos, |pc| {
        Some(scan_liveness(view, id, code)?.live_in_at_pc(pc))
    })?;
    let filter = plan.filter?;
    let binding = filter.binding?;
    let start = code.binary_search_by_key(&filter.first, |d| d.pc).ok()?;
    let mut excluded = Vec::new();
    for pair in code
        .get(start..start + 2 * filter.count as usize)?
        .as_chunks::<2>()
        .0
    {
        let Op::LoadStr { sid, .. } = pair[0].op else {
            return None;
        };
        excluded.push(copy_name(view, sid)?);
    }
    let method =
        forward::ObjectSlot::prototype(vm, module, id, filter.method, BuiltinId::FunctionCall)?;
    Some(CopyLoop {
        argument: plan.argument,
        source: plan.source,
        dest: plan.dest,
        exit: plan.exit,
        extract: None,
        filter: Some(Filter {
            binding,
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
