//! @ref LLP 0032.003#2.3 — accumulate strings from indexed rows in the guest frame.
use super::*;

fn trailing_call(pair: &[DecodedInst]) -> bool {
    matches!((pair[0].op, pair[1].op),
        (Op::LoadI8 { dst, imm: -1 }, Op::CallProp1 { a0, .. }) if a0 == dst)
}

pub(super) fn candidate(meta: &FunctionMeta, code: &[DecodedInst]) -> bool {
    ordinary_frame(meta)
        && meta.code_len <= 512
        && code.len() <= 128
        && code.windows(2).any(trailing_call)
        && code.iter().any(|d| matches!(d.op, Op::GetByVal { .. }))
        && code.iter().any(|d| matches!(d.op, Op::GetByIdx { .. }))
        && code.iter().any(|d| matches!(d.op, Op::Add { .. }))
        && std::env::var_os("IBEX_JIT_NO_ROW_SLICE").is_none()
}

fn slice_epoch(vm: &Vm, module: u32, id: u32, op: Op) -> Option<u32> {
    let Op::CallProp1 { ic, atom, .. } = op else {
        return None;
    };
    let m = vm.modules.get(module as usize)?;
    if m.view().string_to_rust(u32::from(atom))?.as_str() != "slice" {
        return None;
    }
    let pic = m.ics_storage.get(id as usize)?.get(ic as usize)?;
    let hint = classify_live_pic(
        vm,
        pic,
        vm.shapes.proto_epoch & 0x00ff_ffff,
        vm.shapes.proto_mutation_epoch,
    )?;
    let IcHint::StringSlice {
        proto_mutation_epoch,
    } = hint
    else {
        return None;
    };
    Some(proto_mutation_epoch)
}

pub(super) fn select(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<Scan> {
    if !candidate(meta, code) {
        return None;
    }
    let bytes = vm
        .modules
        .get(module as usize)?
        .view()
        .function_code(meta)?;
    if !ibex_bc::decode::distinct_inline_caches(bytes, code) {
        return None;
    }
    // Require feedback at a call within a loop. The literal is only
    // an admission hint, as a second predecessor may skip its load.
    code.windows(2)
        .any(|p| {
            trailing_call(p)
                && slice_epoch(vm, module, id, p[1].op).is_some()
                && code
                    .iter()
                    .any(|d| d.pc > p[1].pc && d.op.jump_target().is_some_and(|t| t <= p[0].pc))
        })
        .then_some(Scan::RowSlice)
}

// A cold branch can contain an unrelated call or mutation. Only lower
// operations with guards that resume at that exact guest instruction.
pub(super) fn supported(op: Op) -> bool {
    use Op::*;
    matches!(
        op,
        Ret(_)
            | RetUndef
            | GetUpval { .. }
            | GetUpvals { .. }
            | LoadCell { .. }
            | LoadZero(_)
            | LoadI8 { .. }
            | LoadNull(_)
            | LoadUndef(_)
            | LoadTrue(_)
            | LoadFalse(_)
            | Mov { .. }
            | LoadStr { .. }
            | GetLength { .. }
            | GetByVal { .. }
            | GetByIdx { .. }
            | PutByVal { .. }
            | Add { .. }
            | AddI8N { .. }
            | AddN { .. }
            | CallProp1 { .. }
            | JLess { .. }
            | JLessN { .. }
            | JStrictEq { .. }
            | JStrictNeq { .. }
            | JTrue { .. }
            | JFalse { .. }
            | Jmp { .. }
            | Jmp32 { .. }
    )
}

pub(super) fn emit(a: &mut X64Asm<'_>, vm: &Vm, module: u32, id: u32, op: Op, miss: Label) {
    let Op::CallProp1 { obj, a0, .. } = op else {
        unreachable!()
    };
    let Some(epoch) = slice_epoch(vm, module, id, op) else {
        a.jmp(miss);
        return;
    };
    a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, epoch as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm64(SCR0, REGS, offset(obj));
    check_tag(a, VAL_PTAG_STRING);
    a.jcc(Cc::Ne, miss);
    a.mov_ri64(SCR1, (-1f64).to_bits());
    a.cmp_rm64(SCR1, REGS, offset(a0));
    a.jcc(Cc::Ne, miss);
    a.movzx_rm8(SCR1, R_VM, VM_OFF_GC_STRESS as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::Ne, miss);
    a.mov32_rr(SCR2, SCR0);
    let extent = core::mem::offset_of!(ibex_vm::abi::VmState, cage_size);
    let bytes = core::mem::offset_of!(ibex_heap::StringInlineCell, byte_len);
    a.mov_rm32(SCR3, R_VM, extent as i32);
    a.lea(Gpr::Rdi, SCR2, STR_INLINE_OFF_DATA as i32);
    a.cmp_rr(Gpr::Rdi, SCR3);
    a.jcc(Cc::A, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
    a.and32_ri(SCR1, 0xff | C_FLAG_TWO_BYTE);
    a.cmp32_ri(SCR1, CELL_STRING_INLINE as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 4);
    a.add_rr(Gpr::Rdi, SCR1);
    a.cmp_rr(Gpr::Rdi, SCR3);
    a.jcc(Cc::A, miss);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, bytes as i32);
    a.cmp32_rr(SCR1, SCR3);
    a.jcc(Cc::Ne, miss);
    let done = a.buf.new_label();
    a.cmp32_ri(SCR1, 1);
    a.jcc(Cc::Be, done);
    a.lea_sib(SCR2, R_CAGE, SCR2, 1, STR_INLINE_OFF_DATA as i32 - 1);
    a.movzx_rm8_sib(SCR1, SCR2, SCR1, 1, 0);
    let alloc = a.buf.new_label();
    let tag = a.buf.new_label();
    a.cmp32_ri(SCR1, 128);
    a.jcc(Cc::Ae, alloc);
    a.mov_rm64(SCR2, R_VM, VM_OFF_ASCII_CHARS as i32);
    a.test_rr(SCR2, SCR2);
    a.jcc(Cc::E, miss);
    a.mov_rm32_sib(SCR0, SCR2, SCR1, 4, 0);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, tag);
    // Native slice does not populate the ASCII cache. A miss creates
    // a one-unit inline string and consumes exactly 24 nursery bytes.
    a.buf.bind(alloc);
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR2, SCR0, 24);
    a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR2, SCR3);
    a.jcc(Cc::A, miss);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR2);
    a.mov_ri64(SCR2, (1u64 << 32) | u64::from(CELL_STRING_INLINE));
    a.mov_mr64_sib(R_CAGE, SCR0, 1, 0, SCR2);
    a.mov_ri64(SCR2, 1u64 << 32);
    a.mov_mr64_sib(R_CAGE, SCR0, 1, 8, SCR2);
    a.mov_mr8_sib(R_CAGE, SCR0, 1, STR_INLINE_OFF_DATA as i32, SCR1);
    a.buf.bind(tag);
    a.mov_ri64(SCR1, VAL_PTAG_STRING);
    a.or_rr(SCR0, SCR1);
    a.buf.bind(done);
}

#[cfg(test)]
#[test]
fn indexed_string_fold_replays_getters_and_mutations() {
    // The accumulating add can allocate. A later getter or changed method
    // must not cause the add to run again when execution resumes.
    let src = r#"
        function fold(out,key,rows) {
            let n=rows.length, total="", last="";
            for (let i=0; i<n; i+=1) {
                let row=rows[i];
                if(row[0]==="skip") continue;
                total+=row[1];
                last=row[1].slice(-1);
            }
            out[key]=total;
            return last;
        }
        const out={x:""};
        let rows=[["x","abc"],["skip","bad"],["n",""],["q","!"]];
        for(let k=0;k<32;k++){
            if(fold(out,"x",rows)!=="!" || out.x!=="abc!") throw 1;
        }
        let events=0;
        const row=["x","one"];
        Object.defineProperty(row,1,{get(){++events;return events===1?"ab":"yz";}});
        if(fold(out,"x",[row])!=="z" || out.x!=="ab" || events!==2) throw 2;
        if(fold(out,"x",[["x","abé"]])!=="é") throw 3;
        if(fold(out,"x",[["x","abΩ"]])!=="Ω") throw 4;
        if(fold(out,"x",[["x","xyz".repeat(300)]])!=="z") throw 5;
        if(fold(out,"x",[["x","ab"],["w",""]])!=="" || out.x!=="ab")throw 6;
        Object.defineProperty(String.prototype,"slice",{
            configurable:true, get(){++events;return function(){return "changed";};}
        });
        if(fold(out,"x",rows)!=="changed" || out.x!=="abc!" || events!==5) throw 7;
        print(events);
    "#;
    let probe = if std::env::var_os("IBEX_JIT_NO_ROW_SLICE").is_none()
        && std::env::var_os("IBEX_JIT_NO_STR_SLICE").is_none()
    {
        Some((|op| matches!(op, Op::CallProp1 { .. })) as fn(Op) -> bool)
    } else {
        None
    };
    for step in [1, 7, 17, u64::MAX] {
        let expected = tests::run_probing(src, step, false, false, None);
        assert_eq!(expected.0.trim(), "5");
        for stress in [false, true] {
            assert_eq!(tests::run_probing(src, step, true, stress, probe), expected);
        }
    }
}
