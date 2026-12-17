//! @ref LLP 0032.002#2.4 — copy guarded data fields to a fresh record.
use super::*;

// @ref LLP 0032.002#2.4 — no safepoints or incoming branches between
// the template allocation and the last of these consecutive stores.
pub(super) fn store_fresh_slot(
    a: &mut X64Asm<'_>,
    obj: u8,
    slot: u8,
    val: u8,
    miss: Label,
    capacity_check: Option<u8>,
    direct: bool,
) {
    if let Some(max_slot) = capacity_check {
        a.mov_rm32(SCR2, REGS, offset(obj));
        a.movzx_rm16_sib(SCR1, R_CAGE, SCR2, 1, 2);
        a.cmp32_ri(SCR1, i32::from(max_slot));
        a.jcc(Cc::Be, miss);
    }
    a.mov_rm64(SCR0, REGS, offset(val));
    let packed = a.buf.new_label();
    let slow = a.buf.new_label();
    if direct {
        crate::arch::x86_64_call::check_signed_tag(a, VAL_PTAG_OBJECT);
        a.jcc(Cc::E, packed);
        a.cmp32_ri(SCR1, ((VAL_PTAG_STRING as i64) >> 48) as i32);
        a.jcc(Cc::Ne, slow);
        a.or32_ri(SCR0, SV_TAG_STRING);
        a.buf.set_section(Section::Far);
    }
    a.buf.bind(slow);
    if direct {
        let other = a.buf.new_label();
        a.mov_ri64(SCR1, VAL_ETAG_NULL);
        a.cmp_rr(SCR1, SCR0);
        a.jcc(Cc::Ne, other);
        a.mov_ri32(SCR0, ibex_value::SmallValue::NULL.0 as i32);
        a.jmp(packed);
        a.buf.bind(other);
    }
    call_vm_stub(a, JitStubId::PackSv, SCR1);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, miss);
    if direct {
        a.jmp(packed);
        a.buf.set_section(Section::Hot);
    }
    a.buf.bind(packed);
    a.mov_mr32_sib(
        R_CAGE,
        SCR2,
        1,
        OBJ_OFF_SLOTS as i32 + i32::from(slot) * 4,
        SCR0,
    );
}

// PackSv preserves SCR2. A short capacity resumes at the first
// store with the freshly allocated record already in its register.
pub(super) fn record_store(
    a: &mut X64Asm<'_>,
    code: &[DecodedInst],
    pos: usize,
    miss: Label,
    direct: bool,
) -> Option<()> {
    let Op::PutOwnBySlot { obj, slot, val } = code[pos].op else {
        return None;
    };
    let slot_of = |d: &DecodedInst| match d.op {
        Op::PutOwnBySlot { obj: o, slot, .. } if o == obj => Some(slot),
        _ => None,
    };
    let mut max = None;
    let start = code.get(pos.checked_sub(1)?)?;
    if slot_of(start).is_none() {
        let count = code[pos..].iter().map_while(slot_of).count();
        let last = code[pos + count - 1].pc;
        if !matches!(start.op, Op::NewObjectWithBuffer { dst, .. } if dst == obj)
            || code.iter().any(|d| {
                d.op.jump_target()
                    .is_some_and(|t| t > start.pc && t <= last)
            })
        {
            return None;
        }
        max = code[pos..].iter().map_while(slot_of).max();
    }
    store_fresh_slot(
        a,
        obj,
        slot,
        val,
        miss,
        if direct { max } else { Some(slot) },
        direct,
    );
    Some(())
}

pub(super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    let plan = projection(vm, module, id, meta, code)?;
    let mut b = Baseline::new(vm, module, vm.modules.get(module as usize)?.view());
    b.prologue(false, true);
    let miss = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let cold = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_COLD_OP);
    b.exits = 2;
    let mut a = X64Asm::new(&mut b.buf);
    plan.emit(&mut a, 0, miss, cold)?;
    b.finish(id)
}

pub(super) struct Projection {
    tid: u16,
    guards: Vec<(u8, forward::ObjectSlot)>,
    writes: Vec<(u8, Option<u16>)>,
}

pub(super) fn projection(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<Projection> {
    let [body @ .., ret] = code else { return None };
    let Op::Ret(result) = ret.op else { return None };
    let arg = |r: u8| u16::from(r) < meta.num_params;
    if arg(result)
        || !body
            .iter()
            .any(|d| matches!(d.op, Op::NewObjectWithBuffer { .. }))
        || std::env::var_os("IBEX_JIT_NO_PROJECTION").is_some()
        || std::env::var_os("IBEX_JIT_NO_RECORDS").is_some()
    {
        return None;
    }
    // Only parameters are read as receivers. Temporaries cannot overwrite a
    // parameter or the result, so the projections can share one guard per
    // receiver. Check its highest slot, including reads before allocation.
    let mut tid = None;
    let mut guards: Vec<(u8, forward::ObjectSlot)> = vec![];
    let mut values = [None; 256];
    let mut writes = vec![];
    for d in body {
        match d.op {
            Op::RequireObject { src } if arg(src) => {}
            Op::GetById { dst, obj, ic, .. } if arg(obj) && !arg(dst) && dst != result => {
                let field = forward::ObjectSlot::own(vm, module, id, ic)?;
                if let Some((_, prev)) = guards.iter_mut().find(|(r, _)| *r == obj) {
                    if prev.shape != field.shape {
                        return None;
                    }
                    prev.slot = prev.slot.max(field.slot);
                } else {
                    guards.push((obj, field));
                }
                values[usize::from(dst)] = Some((obj, field.slot));
            }
            Op::NewObjectWithBuffer { dst, tid: t } if tid.is_none() && dst == result => {
                tid = Some(t)
            }
            Op::PutOwnBySlot { obj, slot, val }
                if tid.is_some() && obj == result && usize::from(slot) == writes.len() =>
            {
                writes.push(if arg(val) {
                    (val, None)
                } else {
                    let (obj, index) = values[usize::from(val)]?;
                    (obj, Some(index))
                });
            }
            _ => return None,
        }
    }
    let tid = tid?;
    if writes.len() < 4
        || guards.is_empty()
        || body.iter().any(
            |d| matches!(d.op, Op::RequireObject { src } if !guards.iter().any(|(r, _)| *r == src)),
        )
    {
        return None;
    }
    Some(Projection {
        tid,
        guards,
        writes,
    })
}

impl Projection {
    pub(super) fn emit(
        self,
        a: &mut X64Asm<'_>,
        input: u8,
        miss: Label,
        cold: Label,
    ) -> Option<()> {
        let Self {
            tid,
            guards,
            writes,
        } = self;
        for (r, field) in guards {
            a.mov_rm64(SCR0, REGS, offset(input.checked_add(r)?));
            forward::untag_object(a, miss);
            field.guard(a, miss);
        }
        // Pack into private scratch. No instruction has committed on any miss.
        if writes.len() > usize::from(INLINE_REGS) * 2 {
            return None;
        }
        for (i, &(r, slot)) in writes.iter().enumerate() {
            if let Some(s) = slot {
                a.mov_rm32(SCR0, REGS, offset(input.checked_add(r)?));
                a.mov_rm32_sib(
                    SCR0,
                    R_CAGE,
                    SCR0,
                    1,
                    OBJ_OFF_SLOTS as i32 + 4 * i32::from(s),
                );
                // Copying a boxed double would skip the ordinary boxing allocation.
                a.mov32_rr(SCR1, SCR0);
                a.and32_ri(SCR1, SV_TAG_MASK);
                a.cmp32_ri(SCR1, SV_TAG_BOXED_DOUBLE as i32);
                a.jcc(Cc::E, miss);
            } else {
                a.mov_rm64(SCR0, REGS, offset(input.checked_add(r)?));
                call_vm_stub(a, JitStubId::PackSv, SCR1);
                a.test32_rr(SCR1, SCR1);
                a.jcc(Cc::E, miss);
            }
            a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
            a.jcc(Cc::E, miss);
            a.mov_mr32(Gpr::Rsp, i as i32 * 4, SCR0);
        }
        publish(a, tid, writes.len(), 0, cold);
        Some(())
    }
}

pub(super) fn publish(a: &mut X64Asm<'_>, tid: u16, count: usize, packed: i32, cold: Label) {
    // Validate the live template capacity before reserving nursery space.
    a.mov_rm64(SCR2, R_VM, VM_OFF_OBJ_TMPLS as i32);
    a.movzx_rm16(
        SCR1,
        SCR2,
        (usize::from(tid) * SIZE_OBJ_TMPL + OTMPL_OFF_INLINE_CAP) as i32,
    );
    a.cmp32_ri(SCR1, count as i32);
    a.jcc(Cc::B, cold);
    crate::arch::x86_64_mem::allocate_from_template(a, tid, cold);
    a.mov32_rr(SCR2, SCR0);
    for i in (0..count).step_by(2) {
        let off = i as i32 * 4;
        if i + 1 < count {
            a.mov_rm64(SCR1, Gpr::Rsp, packed + off);
            a.mov_mr64_sib(R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32 + off, SCR1);
        } else {
            a.mov_rm32(SCR1, Gpr::Rsp, packed + off);
            a.mov_mr32_sib(R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32 + off, SCR1);
        }
    }
}

// @ref LLP 0032.002#2.4 — a key walk may finish by calling a captured
// builder. The sample predicts the callback. Its actual identity is
// checked at the call, after all side effects and reads in the walk.
pub(super) fn tail(b: &Baseline<'_>, id: u32, code: &[DecodedInst]) -> Option<Leaf> {
    let [prefix @ .., call, ret] = code else {
        return None;
    };
    let (dst, callee, args) = leaf::direct_call(call.op)?;
    if b.scan != Some(Scan::Keys)
        || ret.op != Op::Ret(dst)
        || std::env::var_os("IBEX_JIT_NO_TAIL_RECORD").is_some()
    {
        return None;
    }
    let child = region::ranges::target(b.vm, b.module, id, prefix, callee)?;
    let (regs, body) = verified_leaf(b.vm, b.module, child)?;
    let alloc = body
        .iter()
        .position(|d| matches!(d.op, Op::NewObjectWithBuffer { .. }))?;
    if body[..alloc].iter().any(|d| {
        !matches!(
            d.op,
            Op::GetUpval { .. }
                | Op::GetUpvals { .. }
                | Op::LoadCell { .. }
                | Op::GetById { .. }
                | Op::Mov { .. }
                | Op::LoadNull(_)
                | Op::LoadUndef(_)
                | Op::LoadZero(_)
                | Op::LoadI8 { .. }
                | Op::JStrictEq { .. }
                | Op::JStrictNeq { .. }
                | Op::Jmp { .. }
                | Op::Jmp32 { .. }
                | Op::JNullish { .. }
        ) || d
            .op
            .jump_target()
            .is_some_and(|t| t <= d.pc || t > body[alloc].pc)
    }) {
        return None;
    }
    record_inputs(&body[alloc..], regs)?;
    #[cfg(test)]
    TAIL_BUILDER.set(true);
    Some(Leaf {
        primary: Target {
            id: child,
            regs,
            body,
        },
        other: None,
        callee,
        result: None,
        args,
        pc: call.pc,
    })
}

// Keep the complete tagged register file live until packing has succeeded.
// The scratch after it holds the packed values in slot order.
fn record_inputs(code: &[DecodedInst], regs: u16) -> Option<(u16, Vec<u8>)> {
    let [alloc, stores @ .., ret] = code else {
        return None;
    };
    let Op::NewObjectWithBuffer { dst, tid } = alloc.op else {
        return None;
    };
    if stores.is_empty()
        || stores.len() > usize::from(INLINE_REGS.checked_sub(regs)?) * 2
        || ret.op != Op::Ret(dst)
    {
        return None;
    }
    let mut values = Vec::with_capacity(stores.len());
    for (i, d) in stores.iter().enumerate() {
        let Op::PutOwnBySlot { obj, slot, val } = d.op else {
            return None;
        };
        if obj != dst || usize::from(slot) != i || val == obj {
            return None;
        }
        values.push(val);
    }
    Some((tid, values))
}

// A packing failure must replay the call with no allocation or guest write.
pub(super) fn return_record(
    a: &mut X64Asm<'_>,
    code: &[DecodedInst],
    regs: u16,
    miss: Label,
) -> Option<()> {
    let (tid, values) = record_inputs(code, regs)?;
    let packed = i32::from(regs) * 8;
    for (i, &val) in values.iter().enumerate() {
        a.mov_rm64(SCR0, Gpr::Rsp, offset(val));
        call_vm_stub(a, JitStubId::PackSv, SCR1);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, miss);
        a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
        a.jcc(Cc::E, miss);
        a.mov_mr32(Gpr::Rsp, packed + i as i32 * 4, SCR0);
    }
    publish(a, tid, values.len(), packed, miss);
    Some(())
}

// @ref LLP 0032.003#2.3 — the global name only predicts the array constructor.
// Keep the call guard even when the load immediately precedes the call.
pub(super) fn array_call(view: &ModuleView<'_>, code: &[DecodedInst], pos: usize) -> bool {
    matches!(code[..=pos], [.., ref load, ref call]
        if matches!((load.op, call.op),
            (Op::GetGlobalById { dst, atom, .. }, Op::Call1 { callee, .. })
            if callee == dst && view.string_to_rust(u32::from(atom)).as_deref() == Some("Array")))
        && std::env::var_os("IBEX_JIT_NO_SCAN_CREATE").is_none()
}

pub(super) fn writable(a: &mut X64Asm<'_>, obj: u8, miss: Label, allow_array: bool) {
    a.mov_rm64(SCR0, REGS, offset(obj));
    forward::untag_object(a, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.and32_ri(SCR1, 0xff | C_FLAG_FROZEN);
    let ok = a.buf.new_label();
    if allow_array {
        a.cmp32_ri(SCR1, i32::from(CELL_ARRAY));
        a.jcc(Cc::E, ok);
    }
    a.cmp32_ri(SCR1, i32::from(CELL_OBJECT));
    a.jcc(Cc::Ne, miss);
    a.buf.bind(ok);
}

// @ref LLP 0032.003#2.3 — the global name predicts a recursive record
// factory. At each call the current closure, module and entry are checked.
pub(super) fn recursive(meta: &FunctionMeta, code: &[DecodedInst]) -> bool {
    code.len() <= 32
        && ordinary_frame(meta)
        && meta.num_regs <= 40
        && code
            .iter()
            .any(|d| matches!(d.op, Op::NewObjectWithBuffer { .. }))
        && code.iter().any(|d| matches!(d.op, Op::PutOwnBySlot { .. }))
        && code.iter().any(
            |d| matches!(d.op, Op::GetGlobalById { atom, .. } if u32::from(atom) == meta.name_str),
        )
        && code
            .iter()
            .filter(|d| matches!(d.op, Op::Call1 { .. } | Op::Call2 { .. }))
            .nth(1)
            .is_some()
        && code.iter().any(|d| d.op.jump_target().is_some())
        && !code.iter().any(|d| {
            d.op.jump_target().is_some_and(|t| t <= d.pc)
                || matches!(d.op, Op::IterNext { .. } | Op::IncAndJLessN { .. })
        })
        && std::env::var_os("IBEX_JIT_NO_RECURSIVE_RECORDS").is_none()
}

pub(super) fn records(scan: Option<Scan>, code: &[DecodedInst]) -> bool {
    scan != Some(Scan::Map)
        && code
            .iter()
            .any(|d| matches!(d.op, Op::NewObjectWithBuffer { .. }))
        && (matches!(scan, Some(Scan::Bits | Scan::Records))
            || code.iter().any(|d| matches!(d.op, Op::GetByVal { .. })))
        && std::env::var_os("IBEX_JIT_NO_RECORDS").is_none()
}

// @ref LLP 0032.003#2.3 — embed only verified numeric constants. Each
// evaluation gets a fresh array and a separate writable backing store.
pub(super) fn numeric_array(a: &mut X64Asm<'_>, items: &[f64], miss: Label) -> Option<()> {
    use ibex_value::SmallValue;
    if !(1..=16).contains(&items.len()) {
        return None;
    }
    // Refuse the narrower representation for negative zero or lossy conversions.
    let small: Option<Vec<_>> = items
        .iter()
        .copied()
        .map(SmallValue::try_from_f64_smi)
        .collect();
    let small = small.filter(|_| std::env::var_os("IBEX_JIT_NO_LITERAL_SMIS").is_none());
    super::super::x86_64_alloc::allocate_array(a, items.len() as u16, small.is_some(), miss);
    a.mov32_rr(SCR2, SCR0);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32);
    a.mov_ri32(SCR1, items.len() as i32);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 4, SCR1);
    a.lea_sib(SCR3, R_CAGE, SCR3, 1, 0);
    if let Some(words) = small {
        a.mov_mr32(SCR3, SVA_OFF_LEN as i32, SCR1);
        // The aligned backing ends with a spare word on odd lengths.
        for (i, pair) in words.chunks(2).enumerate() {
            let hi = pair.get(1).copied().unwrap_or(SmallValue::EMPTY);
            let bits = u64::from(pair[0].0) | (u64::from(hi.0) << 32);
            a.mov_ri64(SCR1, bits);
            a.mov_mr64(SCR3, SVA_OFF_DATA as i32 + 8 * i as i32, SCR1);
        }
    } else {
        a.mov_mr32(SCR3, DA_OFF_LEN as i32, SCR1);
        for (i, n) in items.iter().enumerate() {
            a.mov_ri64(SCR1, n.to_bits());
            a.mov_mr64(SCR3, DA_OFF_DATA as i32 + 8 * i as i32, SCR1);
        }
    }
    Some(())
}

#[cfg(test)]
fn check_records(src: &str, built: fn(Op) -> bool) {
    for step in [1, 7, 17, u64::MAX] {
        let expected = tests::run_mode(src, step, false, false, built);
        for stress in [false, true] {
            assert_eq!(tests::run_mode(src, step, true, stress, built), expected);
        }
    }
}

#[test]
fn record_projection_reads_live_fields_and_replays_getters() {
    fn built(op: Op) -> bool {
        matches!(op, Op::PutOwnBySlot { .. })
    }
    let src = r#"
        function copy(a,b,c) {
            const {x,y}=a;
            return {left:b.m, tag:c, right:b.n, first:x, second:y};
        }
        let a={x:"start", y:33}, b={m:true, n:null};
        const t={};
        for(let i=0;i<15;i++){
            a.x=i%2?t:i;
            b.m=i;
            const p=copy(a,b,t);
            if(p.tag!==t || p.left!==i || p.first!==a.x)throw i;
            print(JSON.stringify(p));
        }
        a.x=-0;
        print(1/copy(a,b,0.125).first);
        let count=0;
        Object.defineProperty(b,"m",{get(){ count++; b.n=77; return count; }});
        print(JSON.stringify(copy(a,b,3)),count);
        Object.defineProperty(b,"n",{get(){ throw "n"; }});
        try { copy(a,b,t); } catch(e) { print(e,count); }
        try { copy(null,b,t); } catch(e) { print(e.name,count); }
    "#;
    check_records(src, built);
}

#[test]
fn fresh_slots_preserve_earlier_values_after_packing_misses() {
    let src = r#"
        function make(depth, value) {
            if (depth == 0) return {a:value, b:value, c:value};
            return {a:make(depth-1,value), b:value, c:make(depth-1,value)};
        }
        let x = {};
        for(let i=0;i<12;i++) {
            let item = make(1,x);
            print(item.a !== item.c, item.a.a === x, item.b === x, item.c.c === x);
        }
        for(const v of ["π",null,undefined,true,17,-0,0.125,Symbol("s"),x]) {
            let item = make(1,v);
            print(item.a !== item.c,Object.is(item.a.b,v),Object.is(item.b,v),Object.is(item.c.c,v));
        }
    "#;
    check_records(src, |op| matches!(op, Op::PutOwnBySlot { .. }));
}

#[test]
fn recursive_records_recheck_calls_and_allocate_distinct_arrays() {
    let src = r#"
        function make(depth, value) {
            if (depth == 0) return {data:[-5,1,7,9,13], label:"a" + value + "z"};
            return {first:make(depth-1,value), second:make(depth-1,value)};
        }
        for(let i=0;i<10;i++) print(JSON.stringify(make(1,"hi")));
        let tree=make(2,"π"), a=tree.first.first.data, b=tree.second.second.data;
        a[0]=0.5;
        a.push("x");
        b[4]=tree.first;
        print(a.length,b.length,a[0],b[0],b[4]===tree.first);
        print(JSON.stringify(make("0","coerce")));
        let old=make, calls=0;
        let change={toString(){++calls; return "converted"}};
        print(JSON.stringify(make(1,change)),calls);
        calls=0;
        make = function() { if (++calls===2) throw 17; return "new"; };
        try {old(1,"x")} catch(e){print(e,calls)}
        print(JSON.stringify(old(2,"test")),calls);
    "#;
    check_records(src, |op| matches!(op, Op::NewArrayWithBuffer { .. }));
}

#[test]
fn recursive_numeric_arrays_preserve_wide_values_and_signed_zero() {
    let src = r#"
        function nest(depth, n) {
            if(depth == 0) return {n:n, a:[-0,1.25,268435456,-268435457]};
            return {left:nest(depth-1, n), right:nest(depth-1, n)};
        }
        for(let i=0;i<8;i++){
            const item=nest(1,i), a=item.left.a;
            a[1]=i;
            print(1/a[0], a[2], a[3], item.right.a[1], item.right.n);
        }
    "#;
    check_records(src, |op| matches!(op, Op::NewArrayWithBuffer { .. }));
}

#[test]
fn recursive_additions_preserve_order_and_coercions() {
    let src = r#"
        function make(depth, value) {
            if(depth == 0) return {a:[1,2,3], name:"[" + value + "]"};
            return {left:make(depth-1,value), right:make(depth-1,value)};
        }
        for(const v of ["aa","aa","bb","é","π","",null,37]) {
            const x=make(2,v);
            print(x.left.right.name,x.right.right.name);
        }
        let count=0;
        const obj={toString(){return ++count}};
        print(JSON.stringify(make(1,obj)),count);
        try {make(1,Symbol("s"))} catch(e) {print(e.name)}
    "#;
    check_records(src, |op| matches!(op, Op::NewArrayWithBuffer { .. }));
}

#[cfg(test)]
thread_local! {
    static TAIL_BUILDER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn direct_builder_uses_the_live_closure_after_a_key_scan() {
    TAIL_BUILDER.set(false);
    check_records(
        r#"
            const owns = Object.prototype.hasOwnProperty;
            function runner(build) {
                return function fold(kind,key,source,...extra) {
                    const input = {};
                    for (const k in source) {
                        if (owns.call(source,k) && k!=="skip") input[k]=source[k];
                    }
                    const n=extra.length, items=Array(n);
                    if (n>0) items[n-1]=extra[0];
                    input.items=items;
                    input.name="["+String(kind)+":"+kind+"]";
                    return build(kind,key,input);
                };
            }
            const make = tag => (kind,key,input) => ({tag,kind,key,input});
            const a=runner(make("a")), b=runner(make("b"));
            const other=runner((kind,key,input) => ({tag:"other", input}));
            const source={x:1,skip:1};
            for(let i=0;i<16;++i) {
                const f=i<10?a:i<14?b:other;
                const r=f("name",i,source,i);
                print(r.tag,r.input.name,r.input.x,r.input.skip,r.input.items[0]);
            }
        "#,
        |op| matches!(op, Op::Call3 { .. }),
    );
    if std::env::var_os("IBEX_JIT_NO_TAIL_RECORD").is_none() {
        assert!(TAIL_BUILDER.get());
    }
}

#[test]
fn captured_builder_rechecks_constructor_holes_calls_and_partial_results() {
    check_records(
        r#"
            const make = tag => function pack(kind,key,data) {
                const value = key.item;
                return {tag,key,value:value===undefined?null:value,data};
            };
            const owns = Object.prototype.hasOwnProperty;
            function runner(table) {
                return function fold(kind,key,source,...extra) {
                    const input = {};
                    for (const k in source) {
                        if (owns.call(source,k) && k!=="skip") input[k]=source[k];
                    }
                    const n = extra.length, items = Array(n);
                    if (n>0) items[n-1] = extra[0];
                    input.items = items;
                    input.name = "["+String(kind)+":"+kind+"]";
                    const build = table[0];
                    return build(kind,key,input);
                };
            }
            const m = [make("a")], fold = runner(m);
            let old;
            for (let i=0;i<15;i++) {
                const key = {item:i};
                const r=fold("name",key,{item:i},"text",i);
                if (r===old || r.tag!=="a" || r.value!==i || r.key!==key
                    || r.data.items[1]!=="text" || 0 in r.data.items) throw 1;
                old=r;
            }
            m[0] = make("b");
            let reads = 0;
            print(fold("name",{item:4},{item:5}).tag);
            print(fold("name",{item:1.75},{item:5}).value);
            const getter={get item(){ ++reads; return 27; }};
            print(fold("name",getter,{item:5}).value,reads);
            print(fold("name",{item:undefined},{item:5}).value,reads);
            Object.defineProperty(Array.prototype,"1",{
                set(x){ reads+=x; },configurable:true
            });
            const result=fold("name",{item:1},null,5,6);
            delete Array.prototype[1];
            print(1 in result.data.items,reads);
            const Original=Array;
            Array=function(n){ print("create",n); return {}; };
            print(fold("name",{item:1},null,8).data.items[0]);
            Array=Original;
            m[0]=function(k,v,input){ print(k,v,input.name); return 42; };
            print(fold("x",false,null));
        "#,
        |op| matches!(op, Op::Call3 { .. }),
    );
}

// @ref LLP 0032.003#2.3 — only compact a complete pair of slot writes
// immediately returned to the caller. The template retains its own capacity.
pub(super) fn allocate_record(
    a: &mut X64Asm<'_>,
    code: &[DecodedInst],
    tid: u16,
    miss: Label,
    compact: bool,
) {
    let complete_pair = matches!(code,
        [alloc, first, second, ret, ..] if matches!(
            (alloc.op, first.op, second.op, ret.op),
            (Op::NewObjectWithBuffer { dst, .. },
             Op::PutOwnBySlot { obj: a, slot: 0, val: x },
             Op::PutOwnBySlot { obj: b, slot: 1, val: y },
             Op::Ret(r)) if a == dst && b == dst && r == dst && x != dst && y != dst));
    let use_pair = compact && complete_pair && std::env::var_os("IBEX_JIT_NO_TEMPLATE_TWO").is_none();
    crate::arch::x86_64_mem::allocate_record_template(a, tid, miss, use_pair);
}

#[test]
fn recursive_pairs_can_share_shapes_with_larger_literals_after_growth() {
    let src = r#"
        function make(n,x) {
            if(n==0) return {a:x,b:x};
            return {a:make(n-1,x),b:make(n-1,x)};
        }
        function ordinary(x){ return {a:x,b:x}; }
        function extend(o,v){ o.c=v; o.d=2; o.e=3; o.f=4; o.g=null; o.h=v; }
        function read(o){ return o.a===o.b && o.c===o.h ? o.e+o.f+o.d : 0; }
        function write(o,v){ o.c=v; o.h=v; o.d=10; }
        let shared={};
        for(let i=0;i<16;++i){
            let x=make(1,shared).b, y=ordinary(shared);
            extend(x,i); extend(y,i+1);
            print(read(x),read(y),x.c,y.c);
            write(x,y); write(y,x);
            print(read(x),read(y),x.h===y,y.c===x,x.g,y.g);
        }
    "#;
    check_records(src, |op| matches!(op, Op::PutOwnBySlot { .. }));
}

pub(super) struct ZeroBranch {
    pub(super) arg: u8,
    pub(super) zero: u8,
    pub(super) dst: u8,
    pub(super) target: usize,
    pub(super) jump_on_zero: bool,
}

pub(super) fn zero_branch(code: &[DecodedInst]) -> Option<ZeroBranch> {
    let [load, test, jump, fall, ..] = code else {
        return None;
    };
    let Op::LoadZero(zero) = load.op else {
        return None;
    };
    let (dst, x, y, equal) = match test.op {
        Op::Eq { dst, a, b } | Op::StrictEq { dst, a, b } => (dst, a, b, true),
        Op::Neq { dst, a, b } | Op::StrictNeq { dst, a, b } => (dst, a, b, false),
        _ => return None,
    };
    let arg = match (x == zero, y == zero) {
        (true, false) => y,
        (false, true) => x,
        _ => return None,
    };
    let (cond, pc, taken) = match jump.op {
        Op::JTrue { cond, target } => (cond, target, true),
        Op::JFalse { cond, target } => (cond, target, false),
        _ => return None,
    };
    if cond != dst || pc < fall.pc || code.iter().any(|d| matches!(d.op, Op::NewRestArray { .. })) {
        return None;
    }
    let index = code.binary_search_by_key(&pc, |d| d.pc).ok()?;
    Some(ZeroBranch {
        arg,
        zero,
        dst,
        target: index,
        jump_on_zero: equal == taken,
    })
}

// @ref LLP 0032.003#2.3 — the entry comparison can branch directly
// only if neither successor needs the zero nor the boolean result.
pub(super) fn record_start(
    b: &mut Baseline<'_>,
    id: u32,
    code: &[DecodedInst],
    labels: &[Label],
    inline: bool,
) -> Option<usize> {
    if inline
        || b.scan != Some(Scan::Records)
        || std::env::var_os("IBEX_JIT_NO_ZERO_PREFIX").is_some()
    {
        return None;
    }
    let ZeroBranch {
        arg,
        zero,
        dst,
        target,
        jump_on_zero,
    } = zero_branch(code)?;
    let live = ibex_aot::analyze::analyze_function(&b.view, id)
        .ok()?
        .live_after[2];
    if live.contains(zero) || live.contains(dst) {
        return None;
    }
    key_scan::record::expand(b, id, code, target);
    b.exits += 1;
    let miss = Baseline::emit_exit(&mut b.buf, code[0].pc, b.deopt);
    let mut a = X64Asm::new(&mut b.buf);
    a.mov_rm64(SCR0, REGS, offset(arg));
    a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::Ae, miss);
    // Drop just the sign. Both zeros compare equal and NaNs never do.
    a.shl_imm(SCR0, 1);
    a.jcc(if jump_on_zero { Cc::E } else { Cc::Ne }, labels[target]);
    Some(code[3].pc)
}

#[test]
fn recursive_base_replays_only_uncommitted_work() {
    let src = r#"
        function make(n, tag) {
            if (0 == n) return {a:[-0,1.25,9], b:"a" + tag + "!"};
            return {left:make(n-1,tag), right:make(-0,tag)};
        }
        for (let i=0; i<12; ++i) {
            let item = make(2,"π");
            item.left.right.a[0] = i;
            print(item.right.b,1/item.right.a[0],item.right !== item.left.right);
        }
        let count = 0;
        let x = {toString(){if (++count === 2) throw "stop"; return "π";}};
        try {make(1,x)} catch(e) {print(e,count)}
        print(JSON.stringify(make("1","new")));
    "#;
    check_records(src, |op| matches!(op, Op::NewArrayWithBuffer { .. }));
}

#[test]
fn recursive_siblings_preserve_identity_calls_and_pause_points() {
    let source = r#"
        function make(n, tag) {
            if (n == 0) return {list:[1, 2, 3], text:"id=" + tag + "!"};
            return {a:make(n-2, tag), b:make(n-2, tag)};
        }
        make(0, "warm");
        for (let i=0; i<6; i++) {
            const v = make(6, "warm");
            v.a.a.a.list[0] = 90;
            v.a.b.a.list[0] = 80;
            print(v.a.a.b.list[0], v.b.a.a.list[0], v.a.b.b.list[0], v.b.b.b.text);
            print(v.a !== v.b, v.b.a !== v.b.b, v.b.b.a !== v.b.b.b);
        }
        let count = 0;
        const obj = {toString() { return ++count; }};
        const v = make(6, obj);
        print(v.a.a.a.text, v.b.b.b.text, count);
        const old = make;
        make = (n, tag) => ({n, tag, count:++count});
        print(JSON.stringify(old(6, "new")));
    "#;
    check_records(source, |op| matches!(op, Op::NewArrayWithBuffer { .. }));
}

#[test]
fn sibling_arrays_keep_lengths_spare_capacity_and_distinct_references() {
    let source = r#"
        function make(n, x) {
            if (n == 0) return {a:[1], b:[0,1,2,3,4]};
            return {left:make(n-1,x), right:make(n-1,x)};
        }
        make(0, "seed");
        let last;
        for (let i=0; i<10; ++i) {
            const pair=make(1, "seed");
            pair.left.a.push(pair.right);
            print(pair.left.a[1]===pair.right,pair.right.a.length,pair.left.b!==pair.right.b);
            const t=make(i%2+2, "seed");
            print(t.left.left.a ? t.left.left.a[0] : t.left.left.left.b.length);
            const v=make(4, "seed").left;
            const m=v.left.left.left, other=v.left.left.right;
            m.a.push(8,9,10);
            m.b[4]=42;
            m.b.push(v.right);
            print(m.a.join(), m.b[4], m.b[5]===v.right, m.b.length);
            print(other.a.length, other.a[1], other.b.join(), other.b!==m.b);
            print(last!==m, v.left!==v.right, v.right.right.right.a[0]);
            last=m;
        }
    "#;
    check_records(source, |op| matches!(op, Op::NewArrayWithBuffer { .. }));
}

#[test]
fn sibling_strings_check_the_live_tag_and_keep_conversion_order() {
    let source = r#"
        // Numeric subtraction emits a positive integer step. The array
        // reuses the register holding the already consumed suffix.
        function make(n, x) {
            if (n == 0) return {text:"<"+x+">", data:[1,2,3,4,5,6,7]};
            return {left:make(n-(-1),x), right:make(n-(-1),x)};
        }
        make(0, "a");
        for (let i=0; i<8; ++i) {
            const v=make(-4, i%2 ? "a" : "b").right;
            v.left.right.left.data[6]=99;
            print(v.left.right.right.data[6],v.right.right.right.text);
        }
        let count=0;
        const obj={toString(){if(++count===3)throw 7;return count;}};
        try {make(-3,obj)} catch(e){print(e,count)}
        print(make(-3, "long".repeat(20)).left.right.left.text);
    "#;
    check_records(source, |op| matches!(op, Op::NewArrayWithBuffer { .. }));
}

#[test]
fn retained_batches_trace_later_young_writes_across_collections() {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_value::Value;
    use ibex_vm::VmConfig;
    let src = r#"
        function make(n, x) {
            if (n == 0) return {text:"["+x+"]", items:[1,2,3]};
            return {left:make(n-1,x), right:make(n-1,x)};
        }
        var keep=[], root;
        make(0,"warm"); make(1,"warm");
        for (let i=0; i<count; ++i) keep.push(make(5,"warm"));
        root=make(5,"new");
        let leaf=root.left.left.left.left.left;
        leaf.items[0]={key:44};
        root.right={other:true};
        function check() {
            const a=root.left.left.left.left;
            return a.left.items[0].key===44 && a.right.items[0]===1 &&
                a.right.text==="[new]" && root.right.other &&
                keep[0].left.left.left.left.left.text==="[warm]";
        }
    "#;
    let code = compile_source(src, &CompileOptions { is_script: true, ..Default::default() }).unwrap();
    let mut vm = Vm::new(VmConfig { lockdown: false, ..Default::default() }).unwrap();
    install_runtime_jit(&mut vm, CompileConfig::default(), 4);
    // Even with one shared backing, each tree needs 63 objects and 32 arrays.
    // Retain more than a nursery. Under stress every allocation already collects.
    let nursery = vm.heap.nursery_end - vm.heap.nursery_start;
    let count = if vm.heap.gc_stress { 2.0 } else { f64::from(nursery / (95 * 24) + 32) };
    vm.set_global("count", Value::from_f64(count)).unwrap();
    vm.collect_minor().unwrap();
    vm.run_module(code).unwrap();
    let root = vm.get_global("root").as_ptr().unwrap();
    let prerequisites = ["OLD_BATCH", "RECORD_BATCH", "ZERO_PREFIX", "RECORD_TREE", "RECORD_BASE", "REPEAT_CONCAT"];
    if !vm.heap.gc_stress && prerequisites.iter().all(|s| std::env::var_os(format!("IBEX_JIT_NO_{s}")).is_none()) {
        assert!(!vm.heap.is_nursery(root));
    }
    vm.collect_minor().unwrap();
    assert_eq!(vm.call_global("check", &[]).unwrap(), Value::TRUE);
    vm.collect_major().unwrap();
    assert_eq!(vm.call_global("check", &[]).unwrap(), Value::TRUE);
}

#[test]
fn packed_siblings_preserve_every_backing_and_child_offset() {
    // Exercise both field orders, a short padded literal, a final
    // half-vector, and the maximum literal size.
    for fields in [
        r#"data:[-1], text:"["+x+"]""#,
        r#"text:"["+x+"]", data:[1,2,-3,4,5,6]"#,
        r#"data:[1,2,3,4,5,6,7,8,9,10,11,12,-13], text:"["+x+"]""#,
        r#"data:[1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,-16], text:"["+x+"]""#,
    ] {
        let source = r#"
            function make(n, x) {
                if (n == 0) return {FIELDS};
                return {left:make(n-1,x), right:make(n-1,x)};
            }
            function mark(t,n,i) {
                if (n===0) {
                    t.data.push(i);
                    return;
                }
                mark(t.left,n-1,i*2);
                mark(t.right,n-1,i*2+1);
            }
            make(0,"seed");
            make(1,"seed");
            for (let d=1;d<=5;++d) {
                const tree=make(d,"seed");
                mark(tree,d,1);
                print(JSON.stringify(tree));
            }
        "#.replace("FIELDS", fields);
        key_scan::record::PACKED.set(false);
        check_records(&source, |op| matches!(op, Op::NewArrayWithBuffer { .. }));
        if ["PACKED_BATCH", "OLD_BATCH", "RECORD_BATCH", "TEMPLATE_TWO", "LITERAL_SMIS"]
            .iter().all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none())
        {
            assert!(key_scan::record::PACKED.get(), "{fields}");
        }
    }
}

#[test]
fn shared_integer_literals_keep_private_lengths_and_detach_on_mutation() {
    let src = r#"
        function make(n, x) {
            if (n == 0) return {data:[3,-1,2], text:"["+x+"]"};
            return {left:make(n-1,x), right:make(n-1,x)};
        }
        function change(op) {
            const tree=make(3,"abc").left.left;
            const a=tree.left.data, b=tree.right.data;
            print(a===b,op(a),JSON.stringify(a),Object.keys(a).join(),b.join());
        }
        make(0,"abc"); make(1,"abc");
        change(a=>a[1]={value:7});
        change(a=>delete a[0]);
        change(a=>a.push(9));
        change(a=>{let v=a.pop(); a.length=4; return v+":"+(2 in a)});
        change(a=>{a.length=1; a[2]=8; return 1 in a});
        change(a=>{a.length=0; return a.push(9)});
        change(a=>a.reverse());
        change(a=>a.shift());
        change(a=>a.unshift(4));
        change(a=>a.fill(7,1));
        change(a=>a.copyWithin(1,0));
        change(a=>a.splice(0,1,7));
        change(a=>a.sort((x,y)=>x-y));
        change(a=>Object.defineProperty(a,"1",{get(){return 9}})[1]);
        change(a=>{Object.freeze(a); return Object.isFrozen(a)});
    "#;
    check_records(src, |op| matches!(op, Op::NewArrayWithBuffer { .. }));
}

#[test]
fn shared_integer_literals_survive_gc_and_snapshot_as_private_arrays() {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_heap::{ArrayCell, ElementsKind};
    use ibex_value::Value;
    use ibex_vm::{VmConfig, restore_snapshot, save_snapshot};
    let src = r#"
        function make(n, x) {
            if (n == 0) return {data:[3,-1,2], text:"["+x+"]"};
            return {left:make(n-1,x), right:make(n-1,x)};
        }
        var a,b,c;
        make(0,"abc"); make(1,"abc");
        for(let i=0;i<32;i++) {
            const t=make(3,"abc").left;
            a=t.left.left.data; b=t.left.right.data; c=t.right.left.data;
        }
        a.pop();
        function write() { c[1]={value:7} }
        function check() {
            a.length=3; b[1]=9;
            return a!==b && a[1]===-1 && !(2 in a) && b[2]===2 && c[1].value===7;
        }
    "#;
    let code = compile_source(src, &CompileOptions { is_script: true, ..Default::default() }).unwrap();
    let config = || VmConfig { lockdown: false, ..Default::default() };
    let mut vm = Vm::new(config()).unwrap();
    install_runtime_jit(&mut vm, CompileConfig::default(), 4);
    vm.run_module(code).unwrap();
    vm.collect_major().unwrap();
    let storage = |vm: &mut Vm, name| {
        let ptr = vm.get_global(name).as_ptr().unwrap();
        let arr = unsafe { &*vm.heap.ptr_to_raw(ptr).cast::<ArrayCell>() };
        (arr.header.aux(), arr.storage)
    };
    let enabled = ["SHARED_LITERALS", "PACKED_BATCH", "OLD_BATCH", "RECORD_BATCH",
        "RECORD_TREE", "RECORD_BASE", "TEMPLATE_TWO", "LITERAL_SMIS", "REPEAT_CONCAT", "ZERO_PREFIX"]
        .iter().all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none());
    let original = ["a", "b"].map(|name| storage(&mut vm, name).0);
    if !vm.heap.gc_stress && enabled {
        assert_eq!(original[0], ElementsKind::SharedSmis as u16);
        assert_eq!(storage(&mut vm, "a"), storage(&mut vm, "b"));
        assert_eq!(storage(&mut vm, "a"), storage(&mut vm, "c"));
    }
    vm.heap.gc_stress = true;
    vm.state.gc_stress = 1;
    vm.call_global("write", &[]).unwrap();
    vm.collect_minor().unwrap();
    assert_ne!(storage(&mut vm, "a").1, storage(&mut vm, "c").1);
    let bytes = save_snapshot(&mut vm).unwrap();
    let mut copy = restore_snapshot(&bytes, config()).unwrap();
    // @ref LLP 0032.003#2.3 — only shared backing needs to detach.
    // Under GC stress a scalar allocation can already own private doubles.
    let expected = original.map(|kind| {
        if kind == ElementsKind::SharedSmis as u16 {
            ElementsKind::PackedValues as u16
        } else {
            assert!(kind == ElementsKind::PackedDouble as u16 || kind == ElementsKind::PackedValues as u16);
            kind
        }
    });
    for engine in [&mut vm, &mut copy] {
        let [a, b] = ["a", "b"].map(|name| storage(engine, name));
        assert_eq!([a.0, b.0], expected);
        assert_ne!(a.1, b.1);
        let c = storage(engine, "c");
        assert_ne!(a.1, c.1);
        assert_ne!(b.1, c.1);
        assert_eq!(engine.call_global("check", &[]).unwrap(), Value::TRUE);
    }
}
