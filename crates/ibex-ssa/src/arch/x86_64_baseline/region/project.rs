//! Scalar replacement of records returned to a counted array loop.
//! @ref LLP 0032.003#2.3 — preserve the caller's first unfinished operation.

use super::*;

mod strings;

// @ref LLP 0032.003#2.3 — the forward entry may share the loop's executable pages.
pub(crate) enum Forward {
    Separate(Region),
    Linked { header: u32, offset: usize },
}

pub(crate) fn compile(
    vm: &mut Vm,
    module: u32,
    child: u32,
    adaptive: bool,
) -> Option<(u32, Region, Option<Forward>)> {
    // Dispatch has prepared the next frame, but fp and cur_ip still
    // identify the caller and its triggering call. Validate both and
    // treat the sampled target as a hint for the checked inline path.
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let frames = &vm.roots.frames;
    let off = (vm.state.fp as usize).checked_sub(frames.as_ptr() as usize)?;
    let fp = frames.get(off / core::mem::size_of::<ibex_vm::abi::CallFrame>())?;
    let id = fp.fn_id;
    let start = m.funcs.get(id as usize)?.code;
    if fp.mod_id != module
        || id == child
        || m.jit_loops
            .as_ref()
            .is_some_and(|t| t[id as usize + m.funcs.len()].header != 0)
    {
        return None;
    }
    let pc = (vm.state.cur_ip as usize).checked_sub(start as usize)?;
    let meta = v.function_meta(id)?;
    if start.is_null()
        || pc >= meta.code_len as usize
        || meta.code_len as usize > crate::build::MAX_SSA_CODE_BYTES
        || meta.flags
            & (ibex_bc::FUNC_FLAG_ASYNC
                | ibex_bc::FUNC_FLAG_GENERATOR
                | ibex_bc::FUNC_FLAG_CLASS_CTOR)
            != 0
    {
        return None;
    }
    let caller = v.function_code(&meta)?;
    let call = ibex_bc::decode::decode_inst(caller, pc).ok()?;
    // @ref LLP 0032.002#2.4 — a method reaching the default threshold
    // inside a short cursor walk can mean thousands of trips per entry.
    // Wait for the next entry to collect feedback on both arms first.
    if adaptive
        && let Op::CallProp0 { ic, .. } = call.op
        && meta.num_params == 0
        && meta.flags == 0
        && meta.exc_count == 0
        && meta.code_len <= 160
        && (2..32).contains(&m.jit_hotness[id as usize])
        && m.jit_despec_pcs[id as usize].is_empty()
        && let Some(pic) = m.ics_storage[id as usize].get(ic as usize)
        && matches!(classify_live_pic(vm, pic, vm.shapes.proto_epoch & 0x00ff_ffff,
            vm.shapes.proto_mutation_epoch), Some(IcHint::ProtoJsMethod { fn_id, .. }) if fn_id == child)
        && let Ok(body) = decode_all(caller)
        && cursor_loop(&body, pc)
        && std::env::var_os("IBEX_JIT_NO_WALK_WARM").is_none()
    {
        vm.modules[module as usize].jit_hotness[id as usize] = 1;
        return None;
    }
    // @ref LLP 0032.003#2.3 — the method can get hot many calls before
    // the first interpreter fuel refill at the caller's loop header.
    if matches!(call.op, Op::CallProp0 { .. })
        && pc != 0
        && meta.exc_count == 0
        && matches!(
            ibex_bc::decode::decode_inst(caller, pc + call.len).ok()?.op,
            Op::LoadI8 { .. } | Op::LoadI32 { .. } | Op::LoadZero(_)
        )
    {
        let code = decode_all(caller).ok()?;
        let (compiled, join) = byte::compile(vm, module, id, pc as u32, &code, true)?;
        return Some((id, (pc as u32, compiled), join));
    }
    if meta.code_len > crate::osr::MAX_OSR_CODE_BYTES {
        return None;
    }
    // @ref LLP 0032.003#2.3 — a captured accumulator can become hot
    // on the first invocation of the array walk that calls it.
    if matches!(call.op, Op::CallThis1 { .. })
        && meta.exc_count == 0
        && matches!(
            ibex_bc::decode::decode_inst(caller, pc + call.len).ok()?.op,
            Op::AddI8N { .. } | Op::Mov { .. } | Op::IncDec { delta: 1, .. }
        )
        && std::env::var_os("IBEX_JIT_NO_APPEND_CALLER").is_none()
    {
        let code = decode_all(caller).ok()?;
        let region = append::at_call(vm, module, id, &code, pc, child)?;
        return Some((id, region, None));
    }
    // @ref LLP 0032.003#2.3 — the hot read-only probe can run many
    // times before the caller reaches its own entry threshold.
    if matches!(call.op, Op::Call1 { .. })
        && matches!(
            ibex_bc::decode::decode_inst(caller, pc + call.len).ok()?.op,
            Op::JTrue { .. }
        )
    {
        let code = decode_all(caller).ok()?;
        if let Some(region) = pop::walk(vm, module, id, &code, None) {
            return Some((id, region, None));
        }
    }
    let projects = *caller.get(pc + call.len)? == ibex_bc::Opcode::RequireObject as u8;
    if !projects && meta.exc_count != 0 && matches!(call.op, Op::Call1 { .. } | Op::Call2 { .. }) {
        let (regs, callback) = verified_leaf(vm, module, child)?;
        if matches!(callback.first()?.op, Op::CallProp0 { .. }) && callback.len() == 2 {
            let code = decode_all(caller).ok()?;
            let target = Target {
                id: child,
                regs,
                body: callback,
            };
            let region = strings::compile(Baseline::new(vm, module, v), id, target, &code, pc)?;
            return Some((id, region, None));
        }
        if !matches!(call.op, Op::Call2 { .. }) {
            return None;
        }
        own::pair_probe(vm, module, child, &callback)?;
        if std::env::var_os("IBEX_JIT_NO_PROBE_CALLER").is_some() {
            return None;
        }
        let code = decode_all(caller).ok()?;
        let (end, start) = code.iter().enumerate().find_map(|(i, d)| {
            let (Op::Jmp { target } | Op::Jmp32 { target }) = d.op else {
                return None;
            };
            (d.pc > pc && target != 0 && target < pc).then_some((i, target))
        })?;
        let first = code.binary_search_by_key(&start, |d| d.pc).ok()?;
        let filter = iterator::select(&code[first..=end], &v)?;
        let compiled = iterator::emit(Baseline::new(vm, module, v), id, filter, &code)?;
        return Some((id, (start as u32, compiled), None));
    }
    if !projects || !matches!(call.op, Op::Call1 { .. } | Op::Call2 { .. }) {
        return None;
    }
    let (nregs, callback) = verified_leaf(vm, module, child)?;
    if !callback
        .iter()
        .any(|d| matches!(d.op, Op::NewObjectWithBuffer { .. }))
        || std::env::var_os("IBEX_JIT_NO_RECORD_LOOP").is_some()
    {
        return None;
    }
    let code = decode_all(caller).ok()?;
    let scan = select(&code, &meta, &v.function_handlers(id)?, pc)?;
    let target = Target {
        id: child,
        regs: nregs,
        body: callback,
    };
    let compiled = emit(Baseline::new(vm, module, v), id, target, &scan)?;
    Some((id, (scan.body[0].pc as u32, compiled), None))
}

fn cursor_loop(body: &[DecodedInst], pc: usize) -> bool {
    let Some((end, start)) = body.iter().enumerate().find_map(|(i, ins)| {
        let Op::JNotNullish { target, .. } = ins.op else {
            return None;
        };
        (target <= pc && pc < ins.pc).then_some((i, target))
    }) else {
        return false;
    };
    let mut predicate = false;
    let mut store = false;
    for pair in body[..end].windows(2) {
        let Op::CallProp0 { dst, .. } = pair[0].op else {
            continue;
        };
        if pair[0].pc < start {
            continue;
        }
        match pair[1].op {
            Op::JFalse { cond, .. } | Op::JTrue { cond, .. } if cond == dst => predicate = true,
            Op::PutById { val, .. } if val == dst => store = true,
            _ => {}
        }
    }
    predicate && store
}

#[test]
fn hot_method_in_a_cursor_walk_advances_only_the_adaptive_threshold() {
    use crate::{CompileConfig, driver_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::VmConfig;
    let src = r#"
        function Node(next,x){this.next=next;this.x=x;}
        Node.prototype.skip=function(){return this.x==1 || this.x==3;};
        Node.prototype.visit=function(){this.x++;return this.next;};
        function walk(){
            this.item=this.head;
            while(this.item!=null){
                if(this.item.skip())this.item=this.item.next;
                else this.item=this.item.visit();
            }
        }
        var head=null;
        for(var i=0;i<120;i++)head=new Node(head,i%4);
        var list={head:head,item:null,walk:walk};
        list.walk();
        if(list.item!==null)throw 1;
    "#;
    for adaptive in [false, true] {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        if adaptive {
            driver_jit::install_adaptive_runtime_jit(&mut vm, CompileConfig::default());
        } else {
            driver_jit::install_runtime_jit(&mut vm, CompileConfig::default(), 32);
        }
        vm.run_module(compile_source(src, &CompileOptions::default()).unwrap())
            .unwrap();
        let m = &vm.modules[0];
        let id = m
            .func_metas
            .iter()
            .position(|meta| m.view().string_to_rust(meta.name_str).as_deref() == Some("walk"))
            .unwrap();
        let enabled = adaptive
            && ["IBEX_JIT_MAX_FN", "IBEX_JIT_ONLY_FN"].iter().all(|k| {
                std::env::var(k).ok().and_then(|s| s.parse::<u32>().ok()).is_none()
            })
            && ["WALK_WARM", "BASELINE", "REGIONS", "STARTUP_BACKOFF"]
                .iter()
                .all(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_none());
        assert_eq!(m.jit_hotness[id], if enabled { 1 } else { 31 });
        assert!(m.jit_fns[id].is_none());
    }
}

#[test]
fn hot_own_probe_discovers_the_active_iterator() {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::VmConfig;
    let src = r#"
        function own(o,k) {
            return Object.prototype.hasOwnProperty.call(o,k) ? o[k] : undefined;
        }
        function run(m, obj, read) {
            let sum = 0;
            for (const k of m.keys()) {
                const x = m.get(k);
                const y = m.get(k);
                sum += read(obj,k) + x + y;
            }
            return sum;
        }
        const m = new Map([["a",1],["b",2],["c",3],["d",4]]);
        const pair = {a:1,b:2,c:3,d:4};
        if(run(m,pair,own)!==30) throw 1;
    "#;
    let bc = compile_source(src, &CompileOptions::default()).unwrap();
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    install_runtime_jit(&mut vm, CompileConfig::default(), 3);
    vm.run_module(bc).unwrap();
    let m = &vm.modules[0];
    assert_eq!(m.jit_hotness[2], 2);
    assert!(
        m.jit_loops.as_ref().unwrap()[m.funcs.len() + 2]
            .entry
            .is_some()
    );
}

struct ScanPlan<'a> {
    body: &'a [DecodedInst],
    index: u8,
    len: u8,
    src: u8,
    item: u8,
    callee: u8,
    args: Vec<u8>,
    fields: Vec<(u16, u8)>,
    outputs: Vec<u8>,
    tail: usize,
}

// The scan loads one element, invokes a callback, then destructures its
// result. Only the immediately consumed, dead record is replaceable.
fn select<'a>(
    code: &'a [DecodedInst],
    meta: &FunctionMeta,
    handlers: &[ibex_bc::format::ExceptionHandler],
    pc: usize,
) -> Option<ScanPlan<'a>> {
    let c = code.binary_search_by_key(&pc, |d| d.pc).ok()?;
    let from = c.checked_sub(4)?;
    let end = code[c..].iter().position(
        |d| matches!(d.op, Op::Jmp { target } | Op::Jmp32 { target } if target == code[from].pc),
    )? + c;
    if from == 0 || end - c > 32 {
        return None;
    }
    let body = &code[from..=end];
    let Op::GetLength { dst: len, obj: src } = body[0].op else {
        return None;
    };
    let (Op::JLess {
        a: index,
        b,
        target,
    }
    | Op::JLessN {
        a: index,
        b,
        target,
    }) = body[1].op
    else {
        return None;
    };
    let Op::GetByVal {
        dst: item,
        obj,
        key,
    } = body[3].op
    else {
        return None;
    };
    if b != len
        || index == len
        || src == len
        || target != body[3].pc
        || !matches!(body[2].op, Op::Jmp { .. } | Op::Jmp32 { .. })
        || obj != src
        || key != index
    {
        return None;
    }
    let (dst, callee, args) = match body[4].op {
        Op::Call2 {
            dst,
            callee,
            a0,
            a1,
        } => (dst, callee, vec![a0, a1]),
        Op::Call1 { dst, callee, a0 } => (dst, callee, vec![a0]),
        _ => return None,
    };
    if !args.contains(&item)
        || dst < u8::try_from(meta.num_params).ok()?
        || body.get(5)?.op != (Op::RequireObject { src: dst })
    {
        return None;
    }
    let mut pos = 6;
    let mut fields = Vec::new();
    while let Op::GetById {
        obj, dst: r, atom, ..
    } = body.get(pos)?.op
    {
        if obj != dst || r == dst {
            break;
        }
        fields.push((atom, r));
        pos += 1;
    }
    let n = body.len();
    if fields.is_empty()
        || pos >= n - 2
        || body[n - 2].op
            != (Op::AddI8N {
                dst: index,
                src: index,
                imm: 1,
            })
        || body[..n - 2]
            .iter()
            .any(|i| op_use_def(i.op, meta.num_regs).1.contains(index))
    {
        return None;
    }
    dead_result(code, meta.num_regs, handlers, from + pos, dst)?;
    let mut outputs = Vec::new();
    let mut written = RegSet::EMPTY;
    for di in body {
        written.union_with(op_use_def(di.op, meta.num_regs).1);
        if let Op::PutByVal { obj, .. } = di.op
            && !outputs.contains(&obj)
        {
            outputs.push(obj);
        }
    }
    if outputs.is_empty()
        || outputs.len() > 2
        || written.contains(src)
        || written.contains(callee)
        || outputs.iter().any(|&r| written.contains(r))
    {
        return None;
    }
    Some(ScanPlan {
        body,
        index,
        len,
        src,
        item,
        callee,
        args,
        fields,
        outputs,
        tail: pos,
    })
}

// The checked callback cannot change the storage of the input or outputs.
// They may alias. Read each element at its actual point of use.
const IDX: Gpr = R_FP;
const BOUND: i32 = -104;
const INPUT: i32 = -112;
const DEST: i32 = -120;

fn emit(
    mut baseline: Baseline<'_>,
    id: u32,
    target: Target,
    plan: &ScanPlan<'_>,
) -> Option<CompiledCode> {
    let Target {
        id: child,
        regs: nregs,
        body: callback,
    } = target;
    let ScanPlan {
        body,
        index,
        len,
        src,
        item,
        callee,
        ref args,
        ref fields,
        ref outputs,
        ..
    } = *plan;
    baseline.prologue(false, true);
    baseline.set_metadata(child)?;
    let mut a = X64Asm::new(&mut baseline.buf);
    let resume: Vec<_> = body
        .iter()
        .map(|d| resume_at(&mut a, baseline.done, d.pc))
        .collect();
    let head = a.buf.new_label();
    guard_call_stack(&mut a, resume[0], i32::from(nregs).max(args.len() as i32));
    // The checked call needs no guest frame. Use R_FP for the index.
    // Leave the VM stub scratch intact above these four loop constants.
    a.sub_ri32(Gpr::Rsp, 32);
    a.mov_rm64(SCR0, REGS, offset(callee));
    guard_closure(&mut a, child, resume[0]);
    guard_range(&mut a, index, src, resume[0]);
    a.mov32_rr(IDX, INDEX);
    a.mov_mr32(Gpr::Rbp, BOUND, LIMIT);
    values(&mut a, LIMIT, SCR2, resume[0]);
    a.mov_mr64(Gpr::Rbp, INPUT, SCR2);
    // @ref LLP 0032.003#2.3 — the source array length is already checked.
    // A promoted destination can persist for the rest of this walk. Resume at
    // the comparison so this transient miss keeps the next walk eligible.
    let promoted = if !outputs.is_empty() && std::env::var_os("IBEX_JIT_NO_PROMOTED_OUTPUT").is_none() {
        let label = a.buf.new_label();
        a.buf.set_section(Section::Far);
        a.buf.bind(label);
        a.mov_rm32(LIMIT, Gpr::Rbp, BOUND);
        a.cvtsi2sd_r32(F_SCR0, LIMIT);
        a.movq_gpr_xmm(SCR3, F_SCR0);
        a.mov_mr64(REGS, offset(len), SCR3);
        a.jmp(resume[1]);
        a.buf.set_section(Section::Hot);
        label
    } else {
        resume[0]
    };
    for (j, &obj) in outputs.iter().enumerate() {
        array(&mut a, obj, resume[0]);
        a.test32_ri(SCR1, C_FLAG_FROZEN);
        a.jcc(Cc::Ne, resume[0]);
        values(&mut a, LIMIT, SCR2, resume[0]);
        // Only nursery backing stores can omit the write barrier.
        a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_START as i32);
        a.sub32_rr(SCR1, SCR0);
        a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_SIZE as i32);
        a.cmp32_rr(SCR1, SCR0);
        a.jcc(Cc::Ae, promoted);
        a.mov_mr64(Gpr::Rbp, DEST - j as i32 * 8, SCR2);
    }
    a.buf.bind(head);
    a.mov_rm32(LIMIT, Gpr::Rbp, BOUND);
    a.cvtsi2sd_r32(F_SCR0, LIMIT);
    a.movq_gpr_xmm(SCR3, F_SCR0);
    a.mov_mr64(REGS, offset(len), SCR3);
    a.cmp32_rr(IDX, LIMIT);
    a.jcc(Cc::Ae, resume[2]);
    a.mov_rm64(SCR2, Gpr::Rbp, INPUT);
    a.mov_rm32_sib(SCR0, SCR2, IDX, 4, 0);
    unpack(&mut a, resume[3]);
    a.mov_mr64(REGS, offset(item), SCR0);
    let miss = resume[4];

    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_ri(SCR0, 1);
    a.jcc(Cc::Be, miss);
    for reg in 0..nregs {
        if let Some(&arg) = args.get(reg as usize) {
            a.mov_rm64(SCR0, REGS, offset(arg));
        } else if reg as usize == args.len() {
            a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
        }
        a.mov_mr64(Gpr::Rsp, i32::from(reg) * 8, SCR0);
    }
    project(
        &mut a,
        baseline.vm,
        baseline.module,
        &callback,
        fields,
        miss,
    )?;
    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    emit_tail(&mut a, plan, &resume)?;
    a.add_ri32(IDX, 1);
    a.cvtsi2sd_r32(F_SCR0, IDX);
    a.movq_gpr_xmm(SCR0, F_SCR0);
    a.mov_mr64(REGS, offset(index), SCR0);
    charge_backedge(&mut a, *resume.last()?);
    a.jmp(head);
    baseline.finish(id)
}

// A miss after the callback resumes the exact uncommitted caller
// operation. A hole in an output could invoke an inherited setter.
fn emit_tail(a: &mut X64Asm<'_>, plan: &ScanPlan<'_>, resume: &[Label]) -> Option<()> {
    let ScanPlan {
        body,
        index,
        tail: pos,
        ref outputs,
        ..
    } = *plan;
    let n = body.len();
    let labels: Vec<_> = body.iter().map(|_| a.buf.new_label()).collect();
    for i in pos..n - 2 {
        a.buf.bind(labels[i]);
        let miss = resume[i];
        let op = body[i].op;
        let dst = match op {
            Op::PutByVal { obj, key, val } if key == index => {
                let off = DEST - outputs.iter().position(|&r| r == obj)? as i32 * 8;
                a.mov_rm64(SCR2, Gpr::Rbp, off);
                a.mov_rm32_sib(SCR0, SCR2, IDX, 4, 0);
                a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
                a.jcc(Cc::E, miss);
                let quick = a.buf.new_label();
                let store = a.buf.new_label();
                a.mov_rm64(SCR0, REGS, offset(val));
                a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::E, quick);
                call_vm_stub(a, JitStubId::PackSv, SCR1);
                a.test32_rr(SCR1, SCR1);
                a.jcc(Cc::E, miss);
                a.jmp(store);
                a.buf.bind(quick);
                a.mov_ri32(SCR0, SV_UNDEFINED_BITS as i32);
                a.buf.bind(store);
                a.mov_mr32_sib(SCR2, IDX, 4, 0, SCR0);
                continue;
            }
            Op::JTrue { cond, target } | Op::JFalse { cond, target } => {
                let j = body.binary_search_by_key(&target, |d| d.pc).ok()?;
                if j <= i || j >= n - 1 {
                    return None;
                }
                let take = matches!(op, Op::JTrue { .. });
                a.mov_rm64(SCR0, REGS, offset(cond));
                a.mov_ri64(SCR1, VAL_ETAG_FALSE | u64::from(take));
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::E, labels[j]);
                a.mov_ri64(SCR1, VAL_ETAG_FALSE | u64::from(!take));
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::Ne, miss);
                continue;
            }
            Op::Neq { dst, a: x, b: y } => {
                a.mov_rm64(SCR0, REGS, offset(y));
                a.mov_ri64(SCR1, VAL_ETAG_NULL);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::Ne, miss);
                a.mov_rm64(SCR2, REGS, offset(x));
                a.mov_ri64(SCR0, VAL_ETAG_FALSE);
                let no = a.buf.new_label();
                a.cmp_rr(SCR1, SCR2);
                a.jcc(Cc::E, no);
                a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
                a.cmp_rr(SCR1, SCR2);
                a.jcc(Cc::E, no);
                a.mov_ri64(SCR0, VAL_ETAG_TRUE);
                a.buf.bind(no);
                dst
            }
            _ => move_or_literal(a, op)?,
        };
        a.mov_mr64(REGS, offset(dst), SCR0);
    }
    a.buf.bind(labels[n - 2]);
    Some(())
}

// @ref LLP 0032.003#2.3 — sparse records repeatedly miss both named and computed keys.
// @ref LLP 0007.016#2.5 — the VM clears by_val_get on prototype changes and moving GC.
// Probe only a live negative entry. Other outcomes use the normal read.
fn absent(a: &mut X64Asm<'_>, obj: u8, op: Op, slow: Label) {
    const _: () = assert!(BV_OFF_SHAPE_ID == 0 && BV_OFF_KEY_STR == 4 && SIZE_BY_VAL_ENTRY == 16);
    const _: () = assert!(MG_OFF_SHAPE_ID == 0 && MG_OFF_MOD_KEY == 4 && SIZE_MEGA_GET_ENTRY == 24);
    a.mov_rm64(SCR0, Gpr::Rsp, offset(obj));
    forward::untag_object(a, slow);
    a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.cmp32_ri(SCR1, CELL_OBJECT as i32);
    a.jcc(Cc::Ne, slow);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, 4);
    a.imul32_rri(SCR3, SCR2, 2654435761);
    // Match the key and shape together in the first two words. x86 is little-endian.
    let dynamic = if let Op::GetByVal { key, .. } = op {
        a.mov_rm64(SCR0, Gpr::Rsp, offset(key));
        check_tag(a, VAL_PTAG_STRING);
        a.jcc(Cc::Ne, slow);
        a.mov32_rr(SCR0, SCR0);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.test32_ri(SCR1, C_FLAG_TWO_BYTE);
        a.jcc(Cc::Ne, slow);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 8);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, slow);
        a.imul32_rri(SCR1, SCR1, 40503);
        true
    } else if let Op::GetById { atom, .. } = op {
        a.mov_rm32(SCR0, R_VM, VM_OFF_CUR_MODULE_ID as i32);
        a.shl32_imm(SCR0, 16);
        a.add_ri32(SCR0, i32::from(atom));
        // The high module bits do not affect the bucket, only the full key comparison.
        a.mov_ri32(SCR1, i32::from(atom).wrapping_mul(40503));
        false
    } else {
        unreachable!()
    };
    a.xor32_rr(SCR3, SCR1);
    a.and32_ri(SCR3, 4094);
    a.shl_imm(SCR0, 32);
    a.or_rr(SCR0, SCR2);
    if dynamic {
        a.mov_rm64(SCR1, R_VM, VM_OFF_BY_VAL_GET as i32);
        a.shl32_imm(SCR3, 4);
        a.add_rr(SCR1, SCR3);
    } else {
        a.mov_rm64(SCR1, R_VM, VM_OFF_MEGA_GET as i32);
        a.lea_sib(SCR3, SCR3, SCR3, 2, 0);
        a.lea_sib(SCR1, SCR1, SCR3, 8, 0);
    }
    a.mov_rm64(SCR2, SCR1, 0);
    a.cmp_rr(SCR0, SCR2);
    if dynamic {
        let found = a.buf.new_label();
        a.jcc(Cc::E, found);
        // A different pointer with the same shape can still be an equal
        // string. Let the helper compare contents before trying another way.
        a.cmp32_rr(SCR0, SCR2);
        a.jcc(Cc::E, slow);
        a.add_ri32(SCR1, SIZE_BY_VAL_ENTRY as i32);
        a.mov_rm64(SCR2, SCR1, 0);
        a.cmp_rr(SCR0, SCR2);
        a.jcc(Cc::Ne, slow);
        a.buf.bind(found);
        a.mov_rm32(SCR0, SCR1, BV_OFF_SLOT_KIND as i32);
        a.shr32_imm(SCR0, 24);
        a.cmp32_ri(SCR0, C_PIC_ABSENT as i32);
    } else {
        a.jcc(Cc::Ne, slow);
        a.mov_rm32(SCR0, R_VM, VM_OFF_PROTO_EPOCH as i32);
        a.shl32_imm(SCR0, 8);
        a.add_ri32(SCR0, C_PIC_ABSENT as i32);
        a.mov_rm32(SCR1, SCR1, MG_OFF_KIND_EPOCH as i32);
        a.cmp32_rr(SCR0, SCR1);
    }
    a.jcc(Cc::Ne, slow);
    a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
}

// A proven miss yields undefined, so the following typeof tests have a
// known result. Only follow forward branches on that same destination.
fn after_undefined(body: &[DecodedInst], mut pos: usize, dst: u8) -> Option<usize> {
    use ibex_bc::spec::{TYPEOF_TAG_NEGATE, TYPEOF_TAG_UNDEFINED};
    while let Op::JTypeOf { src, tag, target } = body.get(pos)?.op {
        if src != dst {
            break;
        }
        let eq = tag & !TYPEOF_TAG_NEGATE == TYPEOF_TAG_UNDEFINED;
        let taken = eq != (tag & TYPEOF_TAG_NEGATE != 0);
        let next = if taken {
            body.binary_search_by_key(&target, |d| d.pc).ok()?
        } else {
            pos + 1
        };
        if next <= pos {
            return None;
        }
        pos = next;
    }
    Some(pos)
}

// Only pure reads and forward control flow precede the returned
// literal. Until a literal projects all requested fields, a miss can
// discard scratch and retry the original call without charging it.
fn project(
    a: &mut X64Asm<'_>,
    vm: &Vm,
    module: u32,
    body: &[DecodedInst],
    fields: &[(u16, u8)],
    miss: Label,
) -> Option<()> {
    let labels: Vec<_> = body.iter().map(|_| a.buf.new_label()).collect();
    let done = a.buf.new_label();
    let mut pos = 0;
    let mut returns = 0;
    let fast = std::env::var_os("IBEX_JIT_NO_SPARSE_RECORD").is_none();
    while let Some(di) = body.get(pos) {
        a.buf.bind(labels[pos]);
        pos += 1;
        let dst = match di.op {
            Op::Ret(_) | Op::RetUndef => {
                a.jmp(miss);
                continue;
            }
            Op::GetByVal { dst, obj, .. } | Op::GetById { dst, obj, .. } => {
                let read = a.buf.new_label();
                if fast {
                    let slow = a.buf.new_label();
                    absent(a, obj, di.op, slow);
                    let j = after_undefined(body, pos, dst)?;
                    if j != pos {
                        a.mov_mr64(Gpr::Rsp, offset(dst), SCR0);
                        a.jmp(*labels.get(j)?);
                    }
                    a.buf.set_section(Section::Far);
                    a.buf.bind(slow);
                }
                if let Op::GetByVal { key, .. } = di.op {
                    leaf::compact_index(a, Gpr::Rsp, obj, key, miss);
                } else if let Op::GetById { ic, atom, .. } = di.op {
                    a.mov_rm64(SCR0, Gpr::Rsp, offset(obj));
                    a.mov_ri32(SCR2, i32::from(ic) * SIZE_PIC4 as i32);
                    a.mov_ri32(Gpr::Rdi, i32::from(atom));
                    call_vm_stub(a, JitStubId::GetById, SCR1);
                    a.test32_rr(SCR1, SCR1);
                    a.jcc(Cc::E, miss);
                }
                if fast {
                    a.jmp(read);
                    a.buf.set_section(Section::Hot);
                }
                a.buf.bind(read);
                dst
            }
            Op::JTypeOf { src, tag, target } => {
                let j = body.binary_search_by_key(&target, |d| d.pc).ok()?;
                if j < pos {
                    return None;
                }
                a.mov_rm64(SCR0, Gpr::Rsp, offset(src));
                X64Emitter::emit_type_test(a, tag);
                a.test32_rr(SCR0, SCR0);
                a.jcc(Cc::Ne, labels[j]);
                continue;
            }
            Op::NewObjectWithBuffer { dst, tid } => {
                let m = vm.modules.get(module as usize)?;
                let template = m.obj_tmpls.get(tid as usize)?;
                if template.ready == 0
                    || template.slot_count > 16
                    || !vm.shapes.is_valid_id(template.shape_id)
                    || vm.shapes.is_dict(template.shape_id)
                {
                    return None;
                }
                let mut values = vec![None; usize::from(template.slot_count)];
                while let Op::PutOwnBySlot { obj, slot, val } = body.get(pos)?.op {
                    if obj != dst || val == dst {
                        return None;
                    }
                    *values.get_mut(slot as usize)? = Some(val);
                    pos += 1;
                }
                if body[pos].op != Op::Ret(dst)
                    || body.iter().any(|d| {
                        d.op.jump_target()
                            .is_some_and(|t| t > di.pc && t <= body[pos].pc)
                    })
                {
                    return None;
                }
                for &(atom, r) in fields {
                    let key = *m.mod_str_atoms.get(atom as usize)?;
                    if key == u32::MAX {
                        return None;
                    }
                    let desc = vm.shapes.lookup(template.shape_id, key)?;
                    if desc.attrs != ibex_vm::shape::PROP_DEFAULT {
                        return None;
                    }
                    let value = (*values.get(desc.slot as usize)?)?;
                    a.mov_rm64(SCR0, Gpr::Rsp, offset(value));
                    a.mov_mr64(REGS, offset(r), SCR0);
                }
                a.jmp(done);
                pos += 1;
                returns += 1;
                continue;
            }
            Op::Mov { dst, src } => {
                a.mov_rm64(SCR0, Gpr::Rsp, offset(src));
                dst
            }
            op => move_or_literal(a, op)?,
        };
        a.mov_mr64(Gpr::Rsp, offset(dst), SCR0);
    }
    if returns == 0 || !matches!(body.last()?.op, Op::Ret(_) | Op::RetUndef) {
        return None;
    }
    a.buf.bind(done);
    Some(())
}

// Follow only the lifetime of the unmaterialized call result. IterNext
// preserves its destination on exhaustion and overwrites it on success.
// A caught throw also observes the frame before the triggering write.
pub(super) fn dead_result(
    code: &[DecodedInst],
    nregs: u16,
    handlers: &[ibex_bc::format::ExceptionHandler],
    start: usize,
    reg: u8,
) -> Option<()> {
    let mut pending = vec![start];
    let mut visited = vec![false; code.len()];
    let at = |pc| code.binary_search_by_key(&pc, |d| d.pc).ok();
    while let Some(i) = pending.pop() {
        if *visited.get(i)? {
            continue;
        }
        visited[i] = true;
        let di = &code[i];
        for h in handlers {
            if (h.try_start..h.try_end).contains(&(di.pc as u32)) && u16::from(reg) != h.exc_reg {
                pending.push(at(h.handler_pc as usize)?);
            }
        }
        if let Op::IterNext {
            dst,
            iter,
            next,
            target,
        } = di.op
            && dst == reg
            && iter != reg
            && next != reg
        {
            pending.push(at(target)?);
            continue;
        }
        let (reads, writes) = op_use_def(di.op, nregs);
        if reads.contains(reg) {
            return None;
        }
        if writes.contains(reg) {
            continue;
        }
        if let Some(t) = di.op.jump_target() {
            pending.push(at(t)?);
        }
        if !matches!(
            di.op,
            Op::Jmp { .. }
                | Op::Jmp32 { .. }
                | Op::Ret(_)
                | Op::RetUndef
                | Op::Throw(_)
                | Op::ThrowError { .. }
        ) {
            pending.push(i + 1);
        }
    }
    Some(())
}

#[test]
fn sparse_projection_rechecks_own_and_inherited_values() {
    super::tests::compare(
        r#"
        function select(row, key) {
            const v = row[key];
            if (typeof v === "object") return v;
            if (typeof v === "function") return {a:v,b:undefined};
            return {a:row.a, b:row.b};
        }
        function split(input, key, read, left, right) {
            for(let i=0; i<input.length; i++) {
                const {a,b} = read(input[i], key);
                left[i] = a;
                right[i] = b;
            }
        }
        const item = {};
        const rows = [item,{x:1},{y:2},{z:3},{a:4},{b:5},item];
        let calls = 0;
        function run(key) {
            const l = new Array(7).fill(null), r = new Array(7).fill(null);
            split(rows,key,select,l,r);
            print(l.join(","), r.join(","), calls);
        }
        run("k"); run("k");
        item.k = {a:"own", b:6};
        run("k"); delete item.k;
        Object.defineProperty(Object.prototype, "a", {
            configurable: true, get(){ calls++; return "fallback" }
        });
        run("k");
        Object.defineProperty(Object.prototype, "k", {
            configurable: true, get(){ calls++; return {a:7,b:8} }
        });
        run("k"); delete Object.prototype.k; delete Object.prototype.a;
        run("k"); run("非");
    "#,
        false,
    );
}

#[test]
fn result_lifetime_includes_iterator_exhaustion_and_caught_throws() {
    use ibex_bc::{Opcode, format::ExceptionHandler};
    let mut code = decode_all(&[
        Opcode::IterNext8 as u8,
        2,
        0,
        1,
        6,
        Opcode::RetUndef as u8,
        Opcode::Ret as u8,
        2,
    ])
    .unwrap();
    assert!(dead_result(&code, 3, &[], 0, 2).is_none());
    code[2].op = Op::Ret(0);
    assert!(dead_result(&code, 3, &[], 0, 2).is_some());
    let code = decode_all(&[
        Opcode::GetById8 as u8,
        2,
        0,
        0,
        0,
        Opcode::RetUndef as u8,
        Opcode::Ret as u8,
        2,
    ])
    .unwrap();
    let handler = ExceptionHandler {
        try_start: 0,
        try_end: 5,
        handler_pc: 6,
        exc_reg: 1,
        pad: 0,
    };
    assert!(dead_result(&code, 3, &[handler], 0, 2).is_none());
    assert!(dead_result(&code, 3, &[], 0, 2).is_some());
}

#[test]
fn promoted_output_preserves_the_next_scan_and_call_ticks() {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, VmConfig};
    let setup = compile_source(
        "globalThis.left = new Array(24).fill(null);",
        &CompileOptions::default(),
    )
    .unwrap();
    let reread = compile_source(
        "globalThis.retained = globalThis.left[23].n;",
        &CompileOptions::default(),
    )
    .unwrap();
    let code = compile_source(
        r#"
        function select(o) { return {x:o.x, y:o.y}; }
        function split(items, pick, left, right) {
            try {
                for (let i=0;i<items.length;i++) {
                    const {x,y}=pick(items[i]);
                    left[i]=x;
                    right[i]=y;
                }
            } catch (e) { throw e; }
        }
        const row = {x:{n:7}, y:5};
        const items = new Array(24).fill(row);
        const right = new Array(24).fill(null);
        split(items,select,globalThis.left,right);
        const fresh = new Array(24).fill(null);
        row.x = {n:9};
        split(items,select,fresh,right);
        globalThis.answer = globalThis.left[23].n + right[23] + fresh[23].n;
        "#,
        &CompileOptions::default(),
    )
    .unwrap();
    for step in [1, 7, u64::MAX] {
        let run = |jit| {
            let mut vm = Vm::new(VmConfig::default()).unwrap();
            vm.run_module(setup.clone()).unwrap();
            vm.collect_major().unwrap();
            vm.set_fuel_budget(step);
            if jit {
                install_runtime_jit(&mut vm, CompileConfig::default(), 2);
            }
            let mut result = vm.run_module_stepped(code.clone()).unwrap();
            let mut stops = Vec::new();
            while matches!(result, RunOutcome::OutOfFuel) {
                stops.push(vm.fuel_spent());
                result = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(result, RunOutcome::Completed(_)));
            if jit
                && step == u64::MAX
                && !vm.heap.gc_stress
                && std::env::var_os("IBEX_JIT_NO_RECORD_LOOP").is_none()
            {
                let module = vm.modules.last().unwrap();
                let id = module
                    .func_metas
                    .iter()
                    .position(|f| {
                        module.view().string_to_rust(f.name_str).as_deref() == Some("split")
                    })
                    .unwrap();
                let slot = &module.jit_loops.as_ref().unwrap()[id + module.funcs.len()];
                assert_ne!(slot.header, 0);
                assert_eq!(
                    slot.entry.is_some(),
                    std::env::var_os("IBEX_JIT_NO_PROMOTED_OUTPUT").is_none()
                );
            }
            vm.collect_minor().unwrap();
            assert_eq!(vm.get_global("answer").as_f64(), Some(21.0));
            let spent = vm.fuel_spent();
            vm.set_fuel_budget(u64::MAX);
            vm.run_module(reread.clone()).unwrap();
            assert_eq!(vm.get_global("retained").as_f64(), Some(7.0));
            (stops, spent)
        };
        assert_eq!(run(true), run(false));
    }
}
