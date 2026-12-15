//! @ref LLP 0032.003#2.3 — a pair of read-only prefix tests in a callback list.
use super::*;

#[derive(Copy, Clone)]
enum Read {
    Direct,
    Cell,
    Element,
}

#[derive(Copy, Clone)]
struct Source {
    reg: u8,
    read: Read,
}

struct List {
    sources: Vec<Source>,
    array: u8,
    fast: u8,
    index: u8,
    one: Option<u8>,
    iterator: u8,
    next: u8,
    done: u8,
    current: u8,
    base: u8,
    result: u8,
    args: Vec<u8>,
    call: usize,
}

fn select_list(code: &[DecodedInst], params: u16) -> Option<List> {
    use Op::*;
    let NewArray {
        dst: array,
        cap: cap @ 3..=8,
    } = code.get(1)?.op
    else {
        return None;
    };
    let mut sources = Vec::new();
    let mut pos = 2;
    let mut temporary = None;
    for _ in 0..cap {
        let (dst, reg, read) = match code.get(pos)?.op {
            // @ref LLP 0001#3.5 — copied bindings need no setup temporary.
            ArrayPush { arr, val } if arr == array => {
                sources.push(Source {
                    reg: val,
                    read: Read::Direct,
                });
                pos += 1;
                continue;
            }
            GetByIdx { dst, obj, idx: 0 } => (dst, obj, Read::Element),
            LoadCell { dst, cell } => (dst, cell, Read::Cell),
            _ => return None,
        };
        if temporary.replace(dst).is_some_and(|t| t != dst) {
            return None;
        }
        if code.get(pos + 1)?.op
            != (ArrayPush {
                arr: array,
                val: dst,
            })
        {
            return None;
        }
        sources.push(Source { reg, read });
        pos += 2;
    }
    let at = |pc| code.binary_search_by_key(&pc, |d| d.pc).ok();
    let [test, branch, zero, tail @ ..] = &code[pos..] else {
        return None;
    };
    let (one, tail) = match tail.first()?.op {
        LoadI8 { dst, imm: 1 } => (Some(dst), &tail[1..]),
        _ => (None, tail),
    };
    let [it, method, end, entry, ..] = tail else {
        return None;
    };
    let (
        CallBuiltin {
            dst: fast,
            bid: C_BID_IS_FAST_ARRAY,
            base: arr,
            argc: 1,
        },
        JFalse { cond, .. },
        LoadZero(index),
        LoadUndef(iterator),
        LoadUndef(next),
        LoadTrue(done),
        Jmp { target: header },
    ) = (
        test.op, branch.op, zero.op, it.op, method.op, end.op, entry.op,
    )
    else {
        return None;
    };
    if arr != array || cond != fast || header <= entry.pc || temporary.is_some_and(|t| t != fast) {
        return None;
    }
    let head = &code[at(header)?..];
    let (base, limit, body) = if let Some(unit) = one {
        let [gate, len, bound, _, get, inc, join, ..] = head else {
            return None;
        };
        let GetLength { dst: limit, obj } = len.op else {
            return None;
        };
        let GetByVal {
            dst: base,
            obj: array2,
            key,
        } = get.op
        else {
            return None;
        };
        let Jmp { target: body } = join.op else {
            return None;
        };
        if !matches!(gate.op,JFalse {cond,..} if cond==fast)
            || obj != array
            || array2 != array
            || key != index
            || body <= join.pc
            || bound.op
                != (JLessN {
                    a: index,
                    b: limit,
                    target: get.pc,
                })
            || inc.op
                != (AddN {
                    dst: index,
                    a: index,
                    b: unit,
                })
        {
            return None;
        }
        (base, limit, body)
    } else {
        let [len, bound, get, inc, mv, ..] = head else {
            return None;
        };
        let GetLength { dst: limit, obj } = len.op else {
            return None;
        };
        let GetByVal {
            dst: base,
            obj: array2,
            key,
        } = get.op
        else {
            return None;
        };
        if obj != array
            || array2 != array
            || key != index
            || !matches!(bound.op,JLeN{a,b,target} if a==limit && b==index && target>mv.pc)
            || inc.op
                != (AddI8N {
                    dst: index,
                    src: index,
                    imm: 1,
                })
        {
            return None;
        }
        (base, limit, mv.pc)
    };
    if base.checked_add(1)? != limit {
        return None;
    }
    let [mv, undef, rest @ ..] = &code[at(body)?..] else {
        return None;
    };
    let Mov { dst: current, src } = mv.op else {
        return None;
    };
    if src != base || undef.op != LoadUndef(limit) {
        return None;
    }
    let mut args = Vec::new();
    for d in rest {
        let Mov { dst, src } = d.op else { break };
        if dst != base.checked_add(2 + args.len() as u8)?
            || u16::from(src) >= params
            || args.len() >= 8
        {
            return None;
        }
        args.push(src);
    }
    let [call, branch, ..] = &rest[args.len()..] else {
        return None;
    };
    let Call {
        dst: result,
        base: callee,
        argc,
    } = call.op
    else {
        return None;
    };
    let JStrictEq {
        a: ret,
        b: rhs,
        target: back,
    } = branch.op
    else {
        return None;
    };
    let latch = if one.is_some() {
        Jmp { target: header }
    } else {
        JTrue {
            cond: fast,
            target: header,
        }
    };
    if args.first().copied() != Some(0)
        || usize::from(argc) != args.len()
        || callee != base
        || ret != result
        || rhs != limit
        || back <= branch.pc
        || code[at(back)?].op != latch
    {
        return None;
    }
    // The optional setup temporary becomes the fast-array flag. The length register
    // becomes the undefined receiver. Reject every other alias.
    let mut used = [false; 256];
    for r in [array, fast, index, iterator, next, done, current, result]
        .into_iter()
        .chain(one)
        .chain(base..=base.checked_add(1 + argc)?)
    {
        if u16::from(r) < params
            || std::mem::replace(&mut used[r as usize], true)
            || sources.iter().any(|source| source.reg == r)
        {
            return None;
        }
    }
    Some(List {
        sources,
        array,
        fast,
        index,
        one,
        iterator,
        next,
        done,
        current,
        base,
        result,
        args,
        call: call.pc,
    })
}

fn callback(vm: &Vm, module: u32, id: u32, capture: u8, read: Read) -> Option<(u32, u16, Prefix)> {
    let cl = crate::snapshot::compiling_frame(vm, module, id)?.closure;
    let v = vm.unpack_small_value(sample_upval(vm, module, cl, capture)?);
    let value = match read {
        Read::Direct => v,
        Read::Cell => sample_cell(vm, v)?,
        Read::Element => {
            let list = is_array_cell(vm, v)?;
            if array_len(vm, list) == 0 {
                return None;
            }
            array_get(vm, list, 0)
        }
    };
    let id = closure(vm, module, value)?.header.extra;
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let meta = view.function_meta(id)?;
    let exec = m.funcs.get(id as usize)?;
    if exec.code.is_null()
        || exec.aot_fn.is_some()
        || !ordinary_frame(&meta)
        || meta.num_params == 0
        || meta.code_len > 4096
    {
        return None;
    }
    let bytes = view.function_code(&meta)?;
    let body = decode_all(bytes).ok()?;
    if !ibex_bc::decode::distinct_inline_caches(bytes, &body) {
        return None;
    }
    Some((id, meta.num_regs, select(&body)?))
}

const VALUES: i32 = MAX_TEMPS * 8;
const CURSOR: i32 = VALUES + 32;

// @ref LLP 0001#3.2 — no safepoints between checking the live cells and
// publishing all allocations. Keep the abandoned backings in nursery order.
fn allocate(a: &mut X64Asm<'_>, n: usize, miss: Label) {
    crate::arch::x86_64_alloc::allocate_array(a, n as u16, false, miss);
    a.mov_rr(Gpr::R8, SCR0);
    for cap in [4usize, 8] {
        let count = n.min(cap);
        a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32);
        a.lea(SCR1, SCR0, ibex_heap::sv_array_size(cap as u32) as i32);
        a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_END as i32);
        a.cmp_rr(SCR1, SCR2);
        a.jcc(Cc::A, miss);
        a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
        a.lea_sib(SCR2, R_CAGE, SCR0, 1, 0);
        a.mov_ri64(SCR1, ((cap as u64) << 32) | u64::from(CELL_SV_ARRAY));
        a.mov_mr64(SCR2, 0, SCR1);
        a.mov_ri32(SCR1, count as i32);
        a.mov_mr64(SCR2, 8, SCR1);
        for i in 0..cap {
            if i < count {
                a.mov_rm32(SCR1, Gpr::Rsp, VALUES + 4 * i as i32);
            } else {
                a.mov_ri32(SCR1, SV_EMPTY_BITS as i32);
            }
            a.mov_mr32(SCR2, SVA_OFF_DATA as i32 + 4 * i as i32, SCR1);
        }
        if n <= cap {
            break;
        }
    }
    a.mov32_rr(SCR2, Gpr::R8);
    a.lea_sib(SCR2, R_CAGE, SCR2, 1, 0);
    a.mov_ri64(
        SCR1,
        ((n as u64) << 32)
            | ((ibex_heap::ElementsKind::PackedValues as u64) << 16)
            | u64::from(CELL_ARRAY),
    );
    a.mov_mr64(SCR2, 0, SCR1);
    a.mov_mr32(SCR2, ARR_OFF_STORAGE as i32, SCR0);
}

pub(in super::super::super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
) -> Option<(u32, CompiledCode)> {
    let view = vm.modules.get(module as usize)?.view();
    let meta = view.function_meta(id)?;
    let list = select_list(code, meta.num_params)?;
    let Op::GetUpvals { dst, start, count } = code[0].op else {
        return None;
    };
    if u16::from(dst) < meta.num_params
        || vm.profiler.is_some()
        || std::env::var_os("IBEX_JIT_NO_PREFIX_LIST").is_some()
        || std::env::var_os("IBEX_JIT_NO_PREFIX_GUARD").is_some()
    {
        return None;
    }
    let capture = |src: Source| {
        let i = src.reg.checked_sub(dst)?;
        (i < count).then_some(())?;
        callback(vm, module, id, start.checked_add(i)?, src.read)
    };
    let (f, fr, first) = capture(list.sources[0])?;
    let (g, gr, second) = capture(list.sources[1])?;
    if first.getter.0 != second.getter.0
        || first.field.0 != second.field.0
        || first.method.0 != second.method.0
    {
        return None;
    }
    let mut b = Baseline::new(vm, module, view);
    b.prologue(true, false);
    let mut a = X64Asm::new(&mut b.buf);
    let miss = region::resume_at(&mut a, b.done, code[1].pc);
    a.sub_ri32(Gpr::Rsp, CURSOR + 16);
    a.mov_rm32(SCR0, R_VM, VM_OFF_FAST_ARRAY_VALID_EPOCH as i32);
    a.mov_rm32(SCR1, R_VM, VM_OFF_PROTO_EPOCH as i32);
    a.cmp32_rr(SCR0, SCR1);
    a.jcc(Cc::Ne, miss);
    for (i, source) in list.sources.iter().enumerate() {
        a.mov_rm64(SCR0, REGS, offset(source.reg));
        match source.read {
            Read::Direct => untag_object(&mut a, miss),
            Read::Cell => load_small_cell(&mut a, miss),
            Read::Element => {
                untag_object(&mut a, miss);
                region::constant_small_value(&mut a, 0, miss);
            }
        }
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        if let Some(&target) = [f, g].get(i) {
            guard_known_closure(&mut a, target, miss);
        }
        a.mov_mr32(Gpr::Rsp, VALUES + 4 * i as i32, SCR0);
    }
    let (smi, calls, slots) = check(&mut b, id, f, first, Some(second.sid), miss, miss)?;
    let a = &mut X64Asm::new(&mut b.buf);
    // Each iteration calls the callback, performs its nested getter calls
    // and takes one backedge. The third callback remains in dispatch.
    let ticks = 2 * (calls + 2);
    guard_stack_space(
        a,
        miss,
        4,
        slots + i32::from(fr.max(gr).max(list.args.len() as u16)),
    );
    a.cmp32_mi(R_VM, VM_OFF_JIT_DEPTH as i32, C_AOT_MAX_DEPTH as i32 - 4);
    a.jcc(Cc::Ae, miss);
    a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, ticks);
    a.jcc(Cc::Be, miss);
    let undo = a.buf.new_label();
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.mov_mr32(Gpr::Rsp, CURSOR, SCR0);
    allocate(a, list.sources.len(), undo);
    rest::single(a, smi, undo);
    rest::single(a, smi, undo);
    a.buf.set_section(Section::Far);
    a.buf.bind(undo);
    a.mov_rm32(SCR0, Gpr::Rsp, CURSOR);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR0);
    a.jmp(miss);
    a.buf.set_section(Section::Hot);

    a.mov_mr64(REGS, offset(list.array), Gpr::R8);
    a.mov_ri64(SCR0, VAL_ETAG_TRUE);
    for r in [list.fast, list.done] {
        a.mov_mr64(REGS, offset(r), SCR0);
    }
    a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
    for r in [list.iterator, list.next, list.result, list.base + 1] {
        a.mov_mr64(REGS, offset(r), SCR0);
    }
    if let Some(one) = list.one {
        a.mov_ri64(SCR0, 1.0_f64.to_bits());
        a.mov_mr64(REGS, offset(one), SCR0);
    }
    a.mov_ri64(SCR0, 3.0_f64.to_bits());
    a.mov_mr64(REGS, offset(list.index), SCR0);
    a.mov_rm32(SCR0, Gpr::Rsp, VALUES + 8);
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR1);
    a.mov_mr64(REGS, offset(list.base), SCR0);
    a.mov_mr64(REGS, offset(list.current), SCR0);
    for (i, &src) in list.args.iter().enumerate() {
        a.mov_rm64(SCR0, REGS, offset(src));
        a.mov_mr64(REGS, offset(list.base + 2 + i as u8), SCR0);
    }
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.sub_ri32(SCR0, ticks);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
    a.mov_ri32(SCR0, list.call as i32);
    let compiled = b.finish(id)?;
    #[cfg(test)]
    EMITTED.set(true);
    Some((code[1].pc as u32, compiled))
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn callback_list_rechecks_live_targets_and_preserves_iteration() {
    use super::super::super::tests::run_probing;
    let src = r#"
    (function(){
        function make(fn) {return (mode,list,...args) => fn.apply(list,args);}
        function at(i){return this[i<0?this.length+i:i];}
        let read=make(at);
        class Path {
            constructor(node){this.stack=[node];}
            get node(){return read(0,this.stack,-1);}
        }
        function first(p) { let {node}=p; if(node.type.startsWith("ok")) return 5; }
        function second(p) { let {node}=p; if(node.type.startsWith("no")) return 8; }
        function third(p,a,b,c) {if (a>0) return a+b+c;}
        function fourth(){return undefined;}
        function last(){return 10;}
        function run(p,a,b,c) {
            for(let cb of [first,second,third,fourth,last]){
                let value=cb(p,a,b,c);
                if(value!==undefined) return value;
            }
        }
        let item={type:"other"},p=new Path(item), sum=0;
        for(let i=0;i<16;i++)sum+=run(p,1,2,3);
        sum+=run(p,0,2,3);
        item.type="nope";
        sum+=run(p,1,2,3);
        item.type="okay";
        sum+=run(p,1,2,3);
        item.type="other";
        // swap target
        let calls=0;
        Object.defineProperty(item,"type",{configurable:true,get(){calls++;return "other";}});
        sum+=run(p,1,2,3);
        Object.defineProperty(item,"type",{value:"other"});
        let normal=Array.prototype[Symbol.iterator];
        Array.prototype[Symbol.iterator]=function() {return normal.call([last]);};
        sum+=run(p,1,2,3);
        Array.prototype[Symbol.iterator]=normal;
        print(sum,calls);
    })();
    "#;
    // The write forces a cell for the second callback. Without it the
    // whole list comes directly from captures, with no setup temporary.
    let mixed = src.replace(
        "// swap target",
        r#"
        let saved=second;
        second=function(){return 11};
        sum+=run(p,1,2,3);
        second=saved;
    "#,
    );
    for (src, output) in [(src, "135 2"), (mixed.as_str(), "146 2")] {
        EMITTED.set(false);
        for step in [1, 7, 17, u64::MAX] {
            let expected = run_probing(src, step, false, false, None);
            assert_eq!(expected.0, output);
            for stress in [true, false] {
                assert_eq!(run_probing(src, step, true, stress, None), expected);
            }
        }
        if std::env::var_os("IBEX_JIT_NO_PREFIX_LIST").is_none()
            && std::env::var_os("IBEX_JIT_NO_PREFIX_GUARD").is_none()
        {
            assert!(EMITTED.get(), "{output}");
        }
    }
}
