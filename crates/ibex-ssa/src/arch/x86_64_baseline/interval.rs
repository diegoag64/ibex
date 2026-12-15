//! @ref LLP 0032.003#2.2 — turn a memoized interval lookup into a fresh record.
use super::*;
use lookup::Capture;
mod projection;
use crate::arch::x86_64_interval::{endpoint, probes};
use Gpr::{R8, R9, Rax, Rbp, Rdi, Rdx, Rsi};

pub(crate) fn candidate(code: &[DecodedInst]) -> bool {
    if projection::candidate(code) {
        return true;
    }
    use Op::*;
    let Some((_, tail)) = Capture::prefix(code) else {
        return false;
    };
    matches!(tail, [this, call, .., alloc, one, two, ret] if matches!(
        (this.op, call.op, alloc.op, one.op, two.op, ret.op),
        (LoadThis(_), Call1 { .. },
         NewObjectWithBuffer { .. }, PutOwnBySlot { .. }, PutOwnBySlot { .. }, Ret(_))))
}

// Require the full search, including the last-element shortcut and both
// probes. The result is a pair of one-based coordinates. Infer the register
// roles from their definitions and require separate live inputs.
fn select(code: &[DecodedInst]) -> Option<(Capture, u16)> {
    use Op::*;
    let (getter, tail) = Capture::prefix(code)?;
    let [this, call, length, minus, last, zero, cmp, enter, tail @ ..] = tail else {
        return None;
    };
    let [len_last, set_last, skip, len_hi, init, test, tail @ ..] = tail else { return None };
    let [diff, half, add, left, below, next, down, retry_lo, tail @ ..] = tail else { return None };
    let [literal, inc, right, ge, found, unit, up, retry_hi, set, done, check, tail @ ..] = tail
    else {
        return None;
    };
    let [base, sub, plus, delta, index_one, index, alloc, put_delta, put_index, ret] = tail else {
        return None;
    };
    let LoadThis(work) = this.op else { return None };
    let Call1 { dst: table, callee, a0 } = call.op else {
        return None;
    };
    let GetByVal { dst: bound, obj, key } = last.op else {
        return None;
    };
    let LoadZero(lo) = zero.op else { return None };
    let AddI8N { dst: hi, src, imm: -2 } = init.op else {
        return None;
    };
    let Add { dst: mid, a, b } = add.op else {
        return None;
    };
    let LoadI8 { dst: unit_reg, imm: 1 } = literal.op else {
        return None;
    };
    let Add { dst: adjacent, a: m, b: u } = inc.op else {
        return None;
    };
    let Sub { dst: distance, a: input, b: start } = sub.op else {
        return None;
    };
    let NewObjectWithBuffer { dst: result, tid } = alloc.op else {
        return None;
    };
    let tmp = result;
    let regs = [0, getter.reg, tmp, work, table, bound, lo, hi, mid, unit_reg, adjacent, distance];
    if regs.iter().enumerate().any(|(i, r)| regs[..i].contains(r))
        || getter.load.is_some_and(|r| r != tmp)
        || callee != getter.load.unwrap_or(getter.reg)
        || a0 != work
        || obj != table
        || key != work
        || src != tmp
        || a != lo
        || b != work
        || m != mid
        || u != unit_reg
        || input != 0
        || start != adjacent
    {
        return None;
    }
    let len = |dst| GetLength { dst, obj: table };
    let dec = |dst, src| AddI8N { dst, src, imm: -1 };
    let jump = |target| Jmp { target };
    let at = |key| GetByVal { dst: work, obj: table, key };
    let compare = |b| Ge { dst: tmp, a: 0, b };
    let one = |dst| LoadI8 { dst, imm: 1 };
    if length.op != len(work)
        || minus.op != dec(work, work)
        || cmp.op != compare(bound)
        || enter.op != (JFalse { cond: tmp, target: len_hi.pc })
        || len_last.op != len(tmp)
        || set_last.op != dec(lo, tmp)
        || skip.op != jump(base.pc)
        || len_hi.op != len(tmp)
        || test.op != jump(check.pc)
    {
        return None;
    }
    if diff.op != (Sub { dst: work, a: hi, b: lo })
        || half.op != (ShrI8 { dst: work, src: work, imm: 1 })
        || left.op != at(mid)
        || below.op != (JLess { a: 0, b: work, target: down.pc })
        || next.op != jump(literal.pc)
        || down.op != dec(hi, mid)
        || retry_lo.op != test.op
        || right.op != at(adjacent)
        || ge.op != compare(work)
        || found.op != (JFalse { cond: tmp, target: set.pc })
        || unit.op != one(work)
        || up.op != (Add { dst: lo, a: mid, b: work })
        || retry_hi.op != test.op
        || set.op != (Mov { dst: lo, src: mid })
        || done.op != skip.op
        || check.op != (JLess { a: lo, b: hi, target: diff.pc })
    {
        return None;
    }
    if base.op != (GetByVal { dst: adjacent, obj: table, key: lo })
        || plus.op != one(adjacent)
        || delta.op != (Add { dst: distance, a: distance, b: adjacent })
        || index_one.op != one(unit_reg)
        || index.op != (Add { dst: adjacent, a: lo, b: unit_reg })
        || put_delta.op != (PutOwnBySlot { obj: result, slot: 0, val: distance })
        || put_index.op != (PutOwnBySlot { obj: result, slot: 1, val: adjacent })
        || ret.op != Ret(result)
    {
        return None;
    }
    Some((getter, tid))
}

fn unary_body(vm: &Vm, module: u32, child: u32) -> Option<(u16, Vec<DecodedInst>)> {
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let meta = view.function_meta(child)?;
    let exec = m.funcs.get(child as usize)?;
    if !ordinary_frame(&meta)
        || meta.num_params != 1
        || meta.code_len > 512
        || exec.code.is_null()
        || exec.aot_fn.is_some()
    {
        return None;
    }
    let body = decode_all(view.function_code(&meta)?).ok()?;
    Some((meta.num_regs, body))
}

pub(super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    if !candidate(code)
        || !ordinary_frame(meta)
        || meta.num_params != 1
        || vm.profiler.is_some()
        || std::env::var_os("IBEX_JIT_NO_INTERVAL_RECORD").is_some()
    {
        return None;
    }
    let fp = crate::snapshot::compiling_frame(vm, module, id)?;
    let (projection, receiver, closure, getter, tid) = if projection::candidate(code) {
        let q = projection::select(vm, module, fp.this_val, code)?;
        (Some(q), q.receiver, q.function, q.getter, q.inner)
    } else {
        let (getter, tid) = select(code)?;
        (None, fp.this_val, fp.closure, getter, tid)
    };
    let fun = getter.sample(vm, module, closure)?;
    let child = forward::closure(vm, module, fun)?.header.extra;
    let (regs, body) = unary_body(vm, module, child)?;
    let (key, 0) = lookup::memo_prefix(&body)? else {
        return None;
    };
    let capture = key.sample(vm, module, fun)?;
    let (slot, symbol) = lookup::symbol_slot(vm, receiver, capture)?;
    let mut b = Baseline::new(vm, module, vm.modules[module as usize].view());
    b.prologue(false, false);
    b.exits = 3;
    let miss = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let fuel = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_FUEL);
    let cold = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_COLD_OP);
    let mut a = X64Asm::new(&mut b.buf);
    if let Some(q) = projection {
        guard_stack_space(&mut a, cold, 2, i32::from(regs) + i32::from(q.regs));
        q.enter(&mut a, slot, miss);
    } else {
        guard_call_stack(&mut a, cold, i32::from(regs));
        load_small_upval(&mut a, getter.idx, None);
    }
    getter.load_value(&mut a, miss);
    call_vm_stub(&mut a, JitStubId::UnpackSv, SCR1);
    guard_closure(&mut a, child, miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, (CL_OFF_UPVALS + usize::from(key.idx) * 4) as i32);
    lookup::guard_symbol(&mut a, key, symbol, miss);
    if projection.is_some() {
        a.mov_rm32(SCR0, Gpr::Rsp, 0);
    } else {
        a.mov_rm64(SCR0, R_FP, FP_OFF_THIS_VAL as i32);
        forward::untag_object(&mut a, miss);
    }
    slot.read(&mut a, miss);
    search(&mut a, miss, fuel);
    coordinates(&mut a, miss);
    if let Some(q) = projection {
        q.finish(&mut a, miss, cold);
    } else {
        let compact = vm.heap.max_heap_bytes >= ibex_heap::DEFAULT_MAX_HEAP_BYTES;
        project::allocate_record(&mut a, &code[code.len() - 4..], tid, cold, compact);
        a.mov_mr32(SCR3, OBJ_OFF_SLOTS as i32, R8);
        a.mov_mr32(SCR3, OBJ_OFF_SLOTS as i32 + 4, R9);
    }
    a.mov_rm32(SCR1, Rbp, OFF_TMP_OUT);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR1);
    let result = b.finish(id)?;
    #[cfg(test)]
    SELECTED.set(SELECTED.get() | if projection.is_some() { 2 } else { 1 });
    Some(result)
}

// Keep all guest registers and fuel unchanged until allocation succeeds.
// The omitted memo call costs one tick. At most 28 probes follow it.
fn search(a: &mut X64Asm<'_>, miss: Label, fuel: Label) {
    a.mov_rm32(SCR1, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_ri(SCR1, 32);
    a.jcc(Cc::B, fuel);
    a.sub_ri32(SCR1, 1);
    a.mov_mr32(Rbp, OFF_TMP_OUT, SCR1);
    a.mov_rm64(SCR1, REGS, offset(0));
    a.mov_ri64(SCR2, VAL_FIRST_TAG_BITS);
    a.cmp_rr(SCR1, SCR2);
    a.jcc(Cc::Ae, miss);
    a.movq_xmm_gpr(F_SCR1, SCR1);
    a.mov32_rr(SCR0, SCR0);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.mov32_rr(SCR2, SCR1);
    a.and32_ri(SCR2, 0xff | C_FLAG_ARRAY_HAS_INDEX_PROPS);
    a.cmp32_ri(SCR2, CELL_ARRAY as i32);
    a.jcc(Cc::Ne, miss);
    a.shr32_imm(SCR1, 16);
    a.cmp32_ri(SCR1, ibex_heap::ElementsKind::HoleyValues as i32);
    a.jcc(Cc::A, miss);
    a.mov_rm32_sib(Rsi, R_CAGE, SCR0, 1, 4);
    a.cmp32_ri(Rsi, 3);
    a.jcc(Cc::B, miss);
    a.cmp32_ri(Rsi, (1 << 28) - 1);
    a.jcc(Cc::A, miss);
    a.mov_rm32_sib(Rdx, R_CAGE, SCR0, 1, ARR_OFF_STORAGE as i32);
    a.test32_rr(Rdx, Rdx);
    a.jcc(Cc::E, miss);
    a.add_rr(Rdx, R_CAGE);
    const _: () = assert!(SVA_OFF_LEN == DA_OFF_LEN);
    a.mov_rm32(Rax, Rdx, SVA_OFF_LEN as i32);
    a.cmp32_rr(Rax, Rsi);
    a.jcc(Cc::B, miss);
    let doubles = a.buf.new_label();
    let done = a.buf.new_label();
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, doubles);
    for small in [true, false] {
        if !small {
            a.buf.bind(doubles)
        }
        let found = a.buf.new_label();
        a.lea(Rdi, Rsi, -1);
        a.mov32_rr(Rax, Rdi);
        endpoint(a, small, 0, miss);
        a.ucomisd(F_SCR1, F_SCR0);
        a.jcc(Cc::Ae, done);
        a.xor32_rr(Rdi, Rdi);
        a.sub_ri32(Rsi, 2);
        probes(a, small, found, miss);
        a.buf.bind(found);
        a.mov32_rr(Rax, Rdi);
        endpoint(a, small, 0, miss);
        a.jmp(done);
    }
    a.buf.bind(done);
}

fn coordinates(a: &mut X64Asm<'_>, miss: Label) {
    a.subsd(F_SCR1, F_SCR0);
    a.mov_ri64(SCR1, 1f64.to_bits());
    a.movq_xmm_gpr(F_SCR0, SCR1);
    a.addsd(F_SCR1, F_SCR0);
    // Only positive integral coordinates fit this fast return. The index
    // fits by the length check. The distance may otherwise need boxing.
    a.cvttsd2si_r64(R8, F_SCR1);
    a.cmp64_ri(R8, 1);
    a.jcc(Cc::L, miss);
    a.cmp64_ri(R8, (1 << 28) - 1);
    a.jcc(Cc::A, miss);
    a.cvtsi2sd_r32(F_SCR0, R8);
    a.ucomisd(F_SCR0, F_SCR1);
    a.jcc(Cc::Ne, miss);
    a.lea(R9, Rdi, 1);
    for reg in [R8, R9] {
        a.shl32_imm(reg, 3);
        a.or32_ri(reg, SV_TAG_SMI);
    }
}

#[cfg(test)]
thread_local! {
    static SELECTED: std::cell::Cell<u8> = const {std::cell::Cell::new(0)};
}

#[test]
fn interval_records_replay_mutations_and_preserve_every_refill() {
    use super::tests::run_probing;
    let src = r#"
        function make(key) {
            let get = function cached(obj) {
                if (obj[key]) return obj[key];
                return [0,5,10];
            };
            function locate(x) {
                const a=get(this);
                const last=a[a.length-1];
                let i=0;
                if(x>=last) {
                    i=a.length-1;
                } else {
                    let hi=a.length-2,mid;
                    while(i<hi) {
                        mid=i+((hi-i)>>1);
                        if (x<a[mid]) hi=mid-1;
                        else if (x>=a[mid+1]) i=mid+1;
                        else { i=mid; break; }
                    }
                }
                return {offset:x-a[i]+1,index:i+1};
            }
            return {locate,set(f){get=f},key(k){key=k}};
        }
        const k=Symbol("bounds"), obj=make(k), grid=Object.create(obj);
        grid[k]=[0,4,11,15,20,24,28,40];
        const plot={grid, read(x){
            const p=this.grid.locate(x);
            return {row:p.index,column:p.offset,original:x};
        }};
        let previous;
        for(let i=0;i<20;i++) {
            const x=(i*17)%47, pt=grid.locate(x), out=plot.read(x);
            print(out.row,out.column,out.original,pt.index,pt.offset,previous===out);
            previous=out;
        }
        let reads=0;
        grid[k]=[0,5,5,15,14,25,30];
        print(plot.read(5).row,grid.locate(16).index,plot.read(99).column);
        grid[k]=[0,4.25,8.5,NaN];
        print(plot.read(6.25).column,grid.locate(-1).offset,1/plot.read(-0).original);
        grid[k]=[0,,8,14];
        Object.setPrototypeOf(grid[k],{get 1(){++reads;return 3}});
        print(plot.read(4).column,reads);
        Object.defineProperty(grid[k],1,{get(){++reads;return 3}});
        print(grid.locate(4).offset,plot.read(4).row,reads);
        const alt=Symbol();
        obj.key(alt);
        Object.defineProperty(grid,alt,{get(){++reads;return [0,8,16]}});
        print(plot.read(10).column,reads);
        obj.set(o=>{++reads;return [0,20,30]});
        print(plot.read(23).row,reads);
        obj.locate=x=>({index:42,offset:-x});
        print(plot.read(7).column,plot.read(7).row);
    "#;
    // The helper and symbol may be captured by value independently.
    let getter = src.replace("let get =", "var get =").replace("get=f", "");
    for src in [src, &getter, &src.replace("key=k", ""), &getter.replace("key=k", "")] {
        SELECTED.set(0);
        for step in [1, 19, 41, u64::MAX] {
            let expected = run_probing(src, step, false, false, None);
            for stress in [false, true] {
                assert_eq!(run_probing(src, step, true, stress, None), expected);
            }
        }
        let enabled = |name: &str| std::env::var_os(format!("IBEX_JIT_NO_{name}")).is_none();
        if enabled("BASELINE") && enabled("INTERVAL_RECORD") {
            assert_eq!(SELECTED.get(), if enabled("INTERVAL_FORWARD") { 3 } else { 1 });
        }
    }
}
