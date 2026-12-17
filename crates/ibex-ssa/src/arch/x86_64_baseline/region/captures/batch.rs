//! @ref LLP 0032.003#2.3 — run consecutive calls in a method's capture frame.
//! The caller owns all scratch and every committed result at each exit.
use super::super::super::project::{Projection, projection};
use super::*;

// @ref LLP 0032.003#2.3 — the interpreter loads every capture. Only a
// grouped load offers dispatch at the following instruction.
fn entry(code: &[DecodedInst]) -> Option<usize> {
    let mut i = 1; // LoadThis
    while matches!(code.get(i)?.op, Op::GetUpval { .. } | Op::GetUpvals { .. }) {
        i += 1;
    }
    matches!(code[i - 1].op, Op::GetUpvals { .. }).then_some(i)
}

pub(super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<Region> {
    use Op::*;
    if vm.profiler.is_some()
        || !code
            .iter()
            .take(40)
            .any(|d| matches!(d.op, CallProp2 { .. }))
        || !code
            .iter()
            .take(64)
            .any(|d| matches!(d.op, Call { argc: 3..=16, .. }))
        || std::env::var_os("IBEX_JIT_NO_BATCH_CALLS").is_some()
    {
        return None;
    }
    let start = entry(code)?;
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let bytes = view.function_code(meta)?;
    let last = code.last()?;
    if last.pc + last.len != bytes.len() || !ibex_bc::decode::distinct_inline_caches(bytes, code) {
        return None;
    }
    let handlers = view.function_handlers(id)?;
    let mut b = Baseline::new(vm, module, view);
    b.prologue(true, true);
    b.set_metadata(id)?;
    let mut a = X64Asm::new(&mut b.buf);
    // After any call the loop slot and caller metadata may have moved.
    // The tagged return tells dispatch to reload them before resuming.
    let mut i = start;
    let mut calls = 0;
    let read = |a: &mut X64Asm<'_>, obj, ic, atom, miss| -> Option<()> {
        if let Some(slot) = forward::ObjectSlot::own(vm, module, id, ic) {
            a.mov_rm64(SCR0, REGS, offset(obj));
            capture_field(a, slot, miss);
            uncompress(a, true);
        } else {
            a.mov_rm64(Gpr::Rdx, REGS, offset(obj));
            data_property(a, id, atom, ic, false, miss)?;
        }
        Some(())
    };
    while i < 64 {
        let d = code.get(i)?;
        let miss = if calls == 0 {
            resume_at(&mut a, b.done, d.pc)
        } else {
            pairs::resume(&mut a, b.done, d.pc, pairs::RETURNED)
        };
        let dst = match d.op {
            RequireObject { src } => {
                a.mov_rm64(SCR0, REGS, offset(src));
                check_tag(&mut a, VAL_PTAG_OBJECT);
                a.jcc(Cc::Ne, miss);
                i += 1;
                continue;
            }
            Mov { .. } | LoadUndef(_) => move_or_literal(&mut a, d.op)?,
            LoadCell { dst, cell } => {
                read_cell(&mut a, REGS, cell, miss);
                dst
            }
            GetById { dst, obj, ic, atom } => {
                read(&mut a, obj, ic, atom, miss)?;
                dst
            }
            GetByIdx { dst, obj, idx } => {
                a.mov_rm64(SCR0, REGS, offset(obj));
                forward::untag_object(&mut a, miss);
                constant_small_value(&mut a, idx, miss);
                uncompress(&mut a, true);
                dst
            }
            JNotNullish { cond, target } if target > d.pc => {
                let fallback_read = code.get(i + 1)?;
                let GetById { dst, obj, ic, atom } = fallback_read.op else {
                    return None;
                };
                if fallback_read.pc + fallback_read.len != target {
                    return None;
                }
                let fallback = a.buf.new_label();
                let join = a.buf.new_label();
                a.mov_rm64(SCR0, REGS, offset(cond));
                a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::E, fallback);
                a.mov_ri64(SCR1, VAL_ETAG_NULL);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::Ne, join);
                a.buf.bind(fallback);
                read(&mut a, obj, ic, atom, miss)?;
                a.mov_mr64(REGS, offset(dst), SCR0);
                a.buf.bind(join);
                i += 2;
                continue;
            }
            JTrue { cond, target } if target > d.pc => {
                a.mov_rm64(SCR0, REGS, offset(cond));
                check_tag(&mut a, VAL_PTAG_OBJECT);
                a.jcc(Cc::Ne, miss);
                i = code.binary_search_by_key(&target, |x| x.pc).ok()?;
                continue;
            }
            JStrictEq { a: x, b: y, target } if target > d.pc => {
                for r in [x, y] {
                    a.mov_rm64(SCR0, REGS, offset(r));
                    a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
                    a.cmp_rr(SCR0, SCR1);
                    a.jcc(Cc::Ne, miss);
                }
                i = code.binary_search_by_key(&target, |x| x.pc).ok()?;
                continue;
            }
            CallProp2 { .. } | Call1 { .. } | Call { argc: 1..=16, .. } if calls < 3 => {
                if handlers
                    .iter()
                    .any(|h| (h.try_start..h.try_end).contains(&(d.pc as u32)))
                {
                    break;
                }
                let child = match d.op {
                    CallProp2 { obj, ic, atom, .. } => {
                        let IcHint::ProtoJsMethod { fn_id, .. } =
                            forward::ObjectSlot::hint(vm, module, id, ic)?
                        else {
                            return None;
                        };
                        a.mov_rm64(Gpr::Rdx, REGS, offset(obj));
                        data_property(&mut a, id, atom, ic, false, miss)?;
                        fn_id
                    }
                    Call1 { callee, .. } => leaf::candidate(vm, module, id, &code[..i], callee)?,
                    Call { base, .. } => ranges::target(vm, module, id, &code[..i], base)?,
                    _ => unreachable!(),
                };
                let meta = view.function_meta(child)?;
                if !ordinary_frame(&meta)
                    || m.funcs.get(child as usize)?.aot_fn.is_some()
                    || meta.num_regs > 64
                    || child > u16::MAX as u32
                    || m.funcs.get(child as usize)?.code.is_null()
                {
                    return None;
                }
                if let Some(plan) = fused(vm, module, child, &meta, d.op) {
                    plan.emit(&mut a, child, meta.num_regs, miss)?;
                } else {
                    pairs::Pair::emit_call(
                        &mut a,
                        d,
                        (child, meta.num_regs),
                        b.done,
                        b.epilogue,
                        miss,
                        None,
                    );
                }

                calls += 1;
                i += 1;
                continue;
            }
            Call {
                dst,
                base,
                argc: 1..=16,
            } if calls == 3 => {
                let child = ranges::target(vm, module, id, &code[..i], base)?;
                empty(&mut a, vm, module, child, d.op, miss)?;
                calls += 1;
                dst
            }
            _ => break,
        };
        a.mov_mr64(REGS, offset(dst), SCR0);
        i += 1;
    }
    if calls < 3 {
        return None;
    }
    a.mov_ri64(SCR0, pairs::RETURNED | code.get(i)?.pc as u64);
    let body = b.finish(id)?;
    #[cfg(test)]
    EMITTED.set(true);
    Some((code[start].pc as u32, body))
}

// A helper can return a fresh null-prototype object without entering its
// general path. Every intervening read is guarded and no allocation can
// collect. The ordinary call owns its tick until the final reservation.
fn empty(a: &mut X64Asm<'_>, vm: &Vm, module: u32, id: u32, op: Op, miss: Label) -> Option<()> {
    use Op::*;
    let Call { base, argc, .. } = op else {
        return None;
    };
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let meta = v.function_meta(id)?;
    if !ordinary_flags(&meta)
        || meta.num_regs > 64
        || meta.num_params < 1
        || meta.code_len > 512
        || m.funcs.get(id as usize)?.aot_fn.is_some()
        || m.funcs.get(id as usize)?.code.is_null()
    {
        return None;
    }
    let bytes = v.function_code(&meta)?;
    let body = decode_all(bytes).ok()?;
    if !ibex_bc::decode::distinct_inline_caches(bytes, &body) {
        return None;
    }
    let [
        get,
        element,
        global,
        nil,
        call,
        field,
        length,
        test,
        ret,
        ..,
    ] = body.as_slice()
    else {
        return None;
    };
    let GetUpval { dst: cap, idx } = get.op else {
        return None;
    };
    let GetByIdx {
        dst: elem,
        obj,
        idx: index,
    } = element.op
    else {
        return None;
    };
    let GetGlobalById { dst: g, ic: gi, .. } = global.op else {
        return None;
    };
    let LoadNull(n) = nil.op else {
        return None;
    };
    let CallProp1 {
        dst: result,
        obj: recv,
        a0,
        ic: mi,
        atom: ma,
        ..
    } = call.op
    else {
        return None;
    };
    let GetById {
        obj: 0,
        ic: fi,
        atom: fa,
        dst: list,
        ..
    } = field.op
    else {
        return None;
    };
    let GetLength { obj: arr, dst: len } = length.op else {
        return None;
    };
    let JStrictNeqI8 {
        a: x,
        imm: 0,
        target,
    } = test.op
    else {
        return None;
    };
    if u16::from(idx) >= meta.num_upvalues
        || obj != cap
        || recv != g
        || g == n
        || a0 != n
        || [cap, elem, g, n, result].contains(&0)
        || arr != list
        || len != x
        || [list, len].contains(&result)
        || target <= ret.pc
        || ret.op != Ret(result)
    {
        return None;
    }
    let global = forward::ObjectSlot::own(vm, module, id, gi)?;
    if v.function_handlers(id)?
        .iter()
        .any(|h| h.try_start <= ret.pc as u32)
    {
        return None;
    }
    let field = own::FieldLoad::select(vm, module, id, fi, fa, false)?;
    guard_call_stack(a, miss, i32::from(meta.num_regs.max(u16::from(argc))));
    a.mov_rm64(SCR0, REGS, offset(base));
    guard_closure(a, id, miss);
    load_small_upval(
        a,
        idx,
        Some(Inline {
            miss,
            closure: (REGS, offset(base)),
            numeric: false,
        }),
    );
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    constant_small_value(a, index, miss);
    global.global(a, miss);
    a.mov_rr(Gpr::Rdx, SCR0);
    data_property(a, id, ma, mi, false, miss)?;
    guard_native_fn(a, BuiltinId::ObjectCreate as u32, miss);
    a.mov_rm64(SCR0, REGS, offset(base.checked_add(2)?));
    field.emit(a, miss);
    forward::untag_object(a, miss);
    array_header(a, miss);
    a.test32_rr(SCR2, SCR2);
    a.jcc(Cc::Ne, miss);
    // Match the native Object.create(null) layout. The outer closure
    // consumes one call tick. The built-in itself has no guest frame.
    a.movzx_rm8(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(Gpr::R9, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR1, Gpr::R9, 32);
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR1, SCR0);
    a.jcc(Cc::A, miss);
    a.mov_rm32(SCR2, R_VM, VM_OFF_NULL_PROTO_SHAPE_ID as i32);
    a.test32_rr(SCR2, SCR2);
    a.jcc(Cc::E, miss);
    charge_backedge(a, miss);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
    a.lea_sib(SCR1, R_CAGE, Gpr::R9, 1, 0);
    a.mov_mr32(SCR1, 4, SCR2);
    a.mov_ri32(SCR0, i32::from(CELL_OBJECT) | (4 << 16));
    a.mov_mr32(SCR1, 0, SCR0);
    a.xor32_rr(SCR0, SCR0);
    a.mov_mr64(SCR1, 8, SCR0);
    a.mov_ri64(SCR0, u64::from(SV_EMPTY_BITS) * 0x100000001);
    a.mov_mr64(SCR1, 16, SCR0);
    a.mov_mr64(SCR1, 24, SCR0);
    a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, Gpr::R9);
    Some(())
}

enum Fused {
    Map(forward::ObjectSlot, u8, u8, u8),
    Project(Projection, u8, u8),
}

fn fused(vm: &Vm, module: u32, child: u32, meta: &FunctionMeta, op: Op) -> Option<Fused> {
    if std::env::var_os("IBEX_JIT_NO_BATCH_INLINE").is_some() {
        return None;
    }
    if !matches!(op, Op::Call1 { .. } | Op::Call { .. }) || meta.code_len > 256 {
        return None;
    }
    let v = vm.modules.get(module as usize)?.view();
    let bytes = v.function_code(meta)?;
    let code = decode_all(bytes).ok()?;
    if !ibex_bc::decode::distinct_inline_caches(bytes, &code) {
        return None;
    }
    match op {
        Op::Call1 { dst, callee, a0 } => Some(Fused::Map(
            field_map::projection(vm, module, child, meta, &code)?,
            dst,
            callee,
            a0,
        )),
        Op::Call { base, dst, argc }
            if u16::from(argc) == meta.num_params && eligible(meta) && code.len() <= 24 =>
        {
            Some(Fused::Project(
                projection(vm, module, child, meta, &code)?,
                dst,
                base,
            ))
        }
        _ => None,
    }
}

impl Fused {
    fn emit(self, a: &mut X64Asm<'_>, child: u32, slots: u16, miss: Label) -> Option<()> {
        let (dst, base) = match &self {
            Self::Map(_, dst, callee, _) | Self::Project(_, dst, callee) => (*dst, *callee),
        };
        a.mov_rm64(SCR0, REGS, offset(base));
        guard_closure(a, child, miss);
        guard_call_stack(a, miss, i32::from(slots));
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 1);
        a.jcc(Cc::Be, miss);
        match self {
            Self::Map(slot, _, _, input) => field_map::emit(a, slot, input, miss, miss),
            Self::Project(plan, _, _) => plan.emit(a, base.checked_add(2)?, miss, miss)?,
        }
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.mov_mr64(REGS, offset(dst), SCR0);
        Some(())
    }
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
#[test]
fn projected_calls_publish_once_and_preserve_the_handler() {
    let enabled = std::env::var_os("IBEX_JIT_NO_BATCH_CALLS").is_none();
    let source = r#"
        function setup(){
            let map=function(rows){return rows.map(row=>row.payload)};
            let flag=[true], builders=[function record(r,list,k,extra){return {name:r.name,list,k,r};}];
            let makers=[function make(r){
                const enabled=flag[0];
                const obj=Object.create(null);
                if (r.items.length===0)return obj;
                obj.value=enabled?5:6;
                return obj;
            }];
            class Lookup { pick(rows,key){return this.current;} }
            class Worker {
                run(rows,key) {
                    const read=this.read;
                    const r=this.lookup.pick(rows,key);
                    const info=(0,builders[0])(r,map(rows),this.key,key);
                    try {
                        const out=(0,makers[0])(r,info,this.key,this.lookup);
                        const value=read(r,out,key,info);
                        return [info,out,value];
                    } catch(e){print("caught",e);return null;}
                }
            }
            const w=new Worker();w.key=7;w.read=function(r,out,k,info){return r.payload;};w.lookup=new Lookup();
            return {w,builders,makers,flag,set(v){map=v;}};
        }
        const s=setup(), item={name:"a",items:[],payload:{x:1}}, rows=[item];
        s.w.lookup.current=item;function run(i) {return s.w.run(rows,i);}
        for(let i=0;i<24;i++) {let [info,out]=run(i);print(i,info.name,info.list[0].x,Object.getPrototypeOf(out)===null);}
        const [info1,first]=run(1), [info2,second]=run(2);
        print(first!==second, info1!==info2, info1.list!==info2.list);
        // Force late misses while the input record still has its original shape.
        item.items.push(1);print(run(3)[1].value);item.items=[];
        const make=Object.create;
        Object.create=function(proto){print("create");return {value:8};};
        print(run(4)[1].value);Object.create=make;
        Object.defineProperty(s.flag,0,{get(){print("flag");return true;},configurable:true});
        print(run(5)[0].name);
        Object.defineProperty(item,"payload",{get(){return {x:3};},configurable:true});
        print(run(2)[2].x);
        Object.defineProperty(item,"items",{get(){throw "read";}});
        print(run(5));
        s.makers[0]=function(){return {value:10};};
        s.builders[0]=function(r,list,t,k){print("builder",list[0],k);return {list};};
        s.set(function(){print("map");return [7];});
        // A copied maker still observes the throwing items getter.
        const late=run(6); print(late && late[1].value);
        Object.defineProperty(s.w.lookup,"current",{get(){throw "pick";}});
        try{run(7);}catch(e){print("outer",e);}
    "#;
    let copied = source
        .replace(
            "class Lookup",
            "const build=builders[0], newObject=makers[0]; class Lookup",
        )
        .replace("(0,builders[0])", "build")
        .replace("(0,makers[0])", "newObject");
    // Inlining identity removes the middle binding. The method now
    // starts with LoadThis, GetUpval, GetUpvals and enters at PC 9.
    let split = source
        .replace(
            "let flag=",
            "function same(x){return x;} const identity=same; let flag=",
        )
        .replace("r,map(rows),", "r,identity(map(rows)),");
    for src in [source, copied.as_str(), split.as_str()] {
        EMITTED.set(false);
        super::super::tests::compare_refill(src, enabled.then_some(false), 4, 1);
        assert_eq!(EMITTED.get(), enabled);
    }
}
