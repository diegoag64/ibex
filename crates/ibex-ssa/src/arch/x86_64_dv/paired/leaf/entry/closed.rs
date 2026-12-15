//! @ref LLP 0032.002#2.4 — finish a closed subtree on the last sibling edge.
use super::super::super::repeat::{self, row};
use super::*;
use crate::arch::x86_64_enc::Xmm;
use Gpr::{R8, R9, R10, Rbp, Rcx, Rdi};

pub(super) fn emit(e: &mut X64Emitter<'_>, p: &Plan, v: &Visit, tail: ValId) -> Option<Method> {
    if std::env::var_os("IBEX_JIT_NO_CLOSED_COPY").is_some() {
        return None;
    }
    let l = p.list?;
    let visitor = *e
        .lir
        .methods
        .iter()
        .find(|m| m.result == v.call && m.id == p.id && m.shape == 0)?;
    // The first recursive call, the helper's tail read and the empty
    // case must describe the very same list and join at the same pair.
    let t = list::prefix::select(e, visitor, p)?;
    let scan = e.lir.predicate.as_deref()?;
    let pair = e.buf.private_pair?;
    let cursor = e.buf.private_cursor?;
    let count = p.count?;
    let reset = scan.binding.as_ref()?.list;
    let field0 = scan.fields[0];
    if pair.0 != p.ctor
        || tail != t.source
        || v.binding != l.visit_slot
        || p.cap > 4
        || l.cap > 4
        || p.head != 0
        || p.tail != 1
        || !p.global.overflow
        || scan.global != p.global
        || scan.child.next[0] != 1
        || scan.child.cursor[0] != (p.shape, 0)
        || field0.slot != 0
        || field0.shape != p.shape
        || field0.cap > 4
        || !scan.primitive_false
        || reset == l.visit_slot
        || reset == l.recur_slot
        || count == reset
    {
        return None;
    }
    // A filled row came from the sole projected loop. Tie that loop to
    // this constructor and the visitor's immediate null return.
    let h = e.hir;
    let block = h
        .blocks
        .iter()
        .find(|b| b.insts.contains(&h.inst(t.result).id))?;
    let cases = Branch::select(&h.blocks[Branch::select(h.blocks.first()?)?.yes])?;
    if jump(h, &h.blocks[cases.no])?.0.id != block.id {
        return None;
    }
    let (head, _) = jump(h, block)?;
    let body = &h.blocks[Branch::forward(head)?.yes];
    let call = live(h, body).rev().nth(1)?;
    let Call { ref args, .. } = call.op else {
        return None;
    };
    let &[left, right] = args.as_slice() else {
        return None;
    };
    let method = *e
        .lir
        .methods
        .iter()
        .find(|m| m.result == call.val && m.id == scan.id && m.shape == 0)?;
    let selected = repeat::select(e, call.val, left, right)?;
    if left != t.result
        || selected.reset != (reset, scan.child.callee.1)
        || selected.end != Some(e.bb_labels[Branch::forward(head)?.no])
    {
        return None;
    }
    if e.buf.private_replay {
        e.buf.replay_scan = Some(body.id.0 as usize);
    }
    #[cfg(test)]
    EMITTED_CLOSED_COPY.set(true);
    // The caller has entered the child frame and paid the entry tick.
    // RDI names its checked global storage. R8 still holds the argument.
    // A full row proves the instance check and the terminal right path,
    // but that path may have been the last of several candidates.
    // Require it to be the very first candidate of this actual array.
    let a = &mut X64Asm::new(&mut e.buf);
    let miss = a.buf.new_label();
    let [constructor, header, proto] = pair.1;
    a.movq_gpr_xmm(SCR0, cursor);
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    a.movq_gpr_xmm(SCR3, row::PARENT);
    a.mov32_rr(SCR2, R8);
    p.record(a, p.cap, miss);
    a.cmp_rm_sib(true, SCR3, R_CAGE, SCR2, OBJ_OFF_PROTO as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(R9, R_CAGE, SCR2, 1, field(1));
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, field(0));
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    p.array_storage(a, miss);
    a.movq_gpr_xmm(SCR0, cursor);
    a.cmp_rm_sib(false, SCR0, R_CAGE, SCR2, slot(p.index));
    a.jcc(Cc::Ne, miss);

    // The direct constructor proof can be older than the row. Its
    // closure, final shape, slot order and prototype must agree.
    a.movq_gpr_xmm(SCR0, constructor);
    a.cmp_rm_sib(false, SCR0, R_CAGE, Rdi, slot(p.global.slot));
    a.jcc(Cc::Ne, miss);
    a.movq_gpr_xmm(SCR0, header);
    a.mov_ri64(
        SCR1,
        (u64::from(p.shape) << 32) | (4 << 16) | u64::from(CELL_OBJECT),
    );
    a.cmp_rr(SCR1, SCR0);
    a.jcc(Cc::Ne, miss);
    a.movq_gpr_xmm(SCR0, proto);
    a.sar_imm(SCR0, 32);
    a.cmp32_rr(SCR0, SCR3);
    a.jcc(Cc::Ne, miss);
    // visitor_address requires count <= global.slot. List::bindings has
    // already checked the backing through that slot and the visitor.
    a.cmp32_mi_sib(
        R_CAGE,
        Rdi,
        SVA_OFF_LEN as i32,
        i32::from(l.recur_slot.max(reset)),
    );
    a.jcc(Cc::Be, miss);
    a.mov_rm32_sib(SCR0, R_CAGE, Rdi, 1, slot(l.recur_slot));
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    // The private transfer already checked the live visitor and its
    // exact published address. Recheck the helper and predicate entries.
    t.method.closure(a, miss);
    t.method.check_entry(a, miss, 7);
    method.check_entry(a, miss, 1);
    a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_FNS as i32);
    a.mov_rm64(SCR0, SCR0, p.ctor as i32 * 8);
    a.test_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, miss);
    a.cmp32_mi(R_VM, VM_OFF_AOT_DEPTH as i32, C_AOT_MAX_DEPTH as i32);
    a.jcc(Cc::Ae, miss);
    a.cmp32_mi(R_VM, VM_OFF_GC_STRESS as i32, 0);
    a.jcc(Cc::Ne, miss);
    // Three levels with at most two nonterminal children give at most
    // seven scans, 22 visits, 43 fresh pairs, and 99 additional ticks.
    // Keep the rejection path's two spare ticks and 32 spare bytes.
    a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 101);
    a.jcc(Cc::Be, miss);
    a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_SP as i32);
    a.lea(
        SCR0,
        SCR0,
        8 * (7 * i32::from(p.roots) + 2 * i32::from(scan.roots)),
    );
    a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
    a.jcc(Cc::A, miss);
    a.mov_rm64(SCR2, R_VM, VM_OFF_FP as i32);
    a.lea(SCR0, SCR2, 7 * SIZE_CALL_FRAME as i32);
    a.cmp_rm64(SCR0, R_VM, VM_OFF_FRAMES_END as i32);
    a.jcc(Cc::Ae, miss);
    a.mov_rm64(SCR0, SCR2, FP_OFF_REGS as i32);
    a.lea(
        SCR0,
        SCR0,
        8 * (4 * i32::from(visitor.regs)
            + 4 * i32::from(t.method.regs)
            + i32::from(p.regs)
            + 2 * i32::from(method.regs)),
    );
    a.cmp_rm64(SCR0, R_VM, VM_OFF_REG_STACK_END as i32);
    a.jcc(Cc::A, miss);
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR0, SCR0, 1408);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::A, miss);

    let abort = a.buf.new_label();
    a.mov_rm32_sib(SCR0, R_CAGE, Rdi, 1, slot(count));
    a.mov32_rr(SCR1, SCR0);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_ri32(SCR1, 176);
    a.add32_rr(SCR0, SCR1);
    a.jcc(Cc::O, miss);
    a.mov_rm32(R10, R_VM, VM_OFF_NURSERY_PTR as i32);
    // Only the low 64 bits of the private header is live outside this path.
    // Packing the prototype above it preserves all later low-word reads.
    a.punpcklqdq(header, proto);
    a.movq_xmm_gpr(F_SCR1, R8);
    a.mov_rr(R8, Gpr::Rsp);
    walk(a, p, l.cap, header, abort);
    a.movq_gpr_xmm(R8, F_SCR1);
    publish(a, count, reset);
    a.buf.bind(abort);
    a.mov_rr(Gpr::Rsp, R8);
    a.movq_gpr_xmm(R8, F_SCR1);
    a.buf.bind(miss);
    a.mov_rm64(SCR2, R_VM, VM_OFF_FP as i32);
    Some(t.method)
}

// R9 is the current link and R10 the unpublished nursery cursor. The
// native stack holds only completed child offsets and, at a descent,
// the remaining link and which sibling to resume. Two descents and
// three completed children require at most eleven words. No call,
// collection or guest write can occur before publication.
fn walk(a: &mut X64Asm<'_>, p: &Plan, cap: u16, header: Xmm, abort: Label) {
    let enter = a.buf.new_label();
    let next = [a.buf.new_label(), a.buf.new_label()];
    let done = a.buf.new_label();
    // The low byte tracks depth. Higher bytes count descents so far.
    a.xor32_rr(Rcx, Rcx);
    a.buf.bind(enter);
    for n in 0..3 {
        a.test32_ri(R9, SV_TAG_MASK);
        a.jcc(Cc::Ne, abort);
        a.test32_rr(R9, R9);
        a.jcc(Cc::E, abort);
        a.mov32_rr(SCR2, R9);
        p.record(a, cap, abort);
        a.mov_rm32_sib(R9, R_CAGE, SCR2, 1, field(1));
        child(a, 0, abort);
        p.record(a, p.cap, abort);
        a.cmp_rm_sib(false, SCR3, R_CAGE, SCR2, OBJ_OFF_PROTO as i32);
        a.jcc(Cc::Ne, abort);

        // The first child must be a terminal copy. Its key supplies the
        // unequal comparison for this whole visit. A nested child must
        // use the identical array, which still has the same first rule.
        if n == 0 {
            p.payload(a, abort);
            a.movq_gpr_xmm(SCR2, F_SCR0);
            a.movq_gpr_xmm(SCR0, row::CHILD);
            a.cmp32_rr(SCR2, SCR0);
            a.jcc(Cc::E, abort);
        } else {
            let nested = a.buf.new_label();
            p.payload_or(a, abort, nested);
            a.movq_gpr_xmm(SCR2, F_SCR0);
            let plain = a.buf.new_label();
            a.jmp(plain);
            a.buf.bind(nested);
            a.test32_ri(Rcx, 2);
            a.jcc(Cc::Ne, abort);
            a.cmp_rm_sib(true, SCR3, R_CAGE, SCR2, OBJ_OFF_PROTO as i32);
            a.jcc(Cc::Ne, abort);
            a.push(R9);
            a.mov_ri32(SCR1, n as i32);
            a.push(SCR1);
            a.mov_rm32_sib(R9, R_CAGE, SCR2, 1, field(1));
            a.lea(Rcx, Rcx, 257);
            a.jmp(enter);
            a.buf.bind(plain);
        }
        write(a, header);
        a.push(R10);
        a.lea(R10, R10, 32);
        if n > 0 {
            a.buf.bind(next[n - 1]);
        }
    }
    a.cmp32_ri(R9, SmallValue::NULL.0 as i32);
    a.jcc(Cc::Ne, abort);
    // Link results in reverse order, then wrap them with the shared key.
    for _ in 0..3 {
        a.pop(SCR2);
        a.shl_imm(R9, 32);
        a.or_rr(SCR2, R9);
        write(a, header);
        a.mov32_rr(R9, R10);
        a.lea(R10, R10, 32);
    }
    a.mov_rr(SCR2, SCR3);
    a.sar_imm(SCR2, 32);
    a.mov32_rr(SCR2, SCR2);
    a.shl_imm(R9, 32);
    a.or_rr(SCR2, R9);
    write(a, header);
    a.test32_ri(Rcx, 3);
    a.jcc(Cc::E, done);
    a.sub_ri32(Rcx, 1);
    a.pop(SCR0);
    a.pop(R9);
    a.push(R10);
    a.lea(R10, R10, 32);
    a.cmp32_ri(SCR0, 1);
    a.jcc(Cc::E, next[0]);
    a.jmp(next[1]);
    a.buf.bind(done);
}

// A terminal triple owes four increments and 15 ticks after entry.
// Each descent replaces one terminal visit with a triple, adding three
// increments, six records and 14 ticks. Every scan ends with a null
// binding. None of the skipped reads can observe the intermediate stores.
fn publish(a: &mut X64Asm<'_>, count: u16, reset: u16) {
    a.shr32_imm(Rcx, 8);
    a.imul32_rri(SCR0, Rcx, 24);
    a.lea(SCR0, SCR0, 32);
    a.mov_rm32_sib(SCR1, R_CAGE, Rdi, 1, slot(count));
    a.add32_rr(SCR0, SCR1);
    a.mov_mr32_sib(R_CAGE, Rdi, 1, slot(count), SCR0);
    a.mov_ri32(SCR0, SmallValue::NULL.0 as i32);
    a.mov_mr32_sib(R_CAGE, Rdi, 1, slot(reset), SCR0);
    a.lea(SCR0, R10, 32);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR0);
    a.imul32_rri(SCR1, Rcx, 14);
    a.lea(SCR1, SCR1, 15);
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.sub32_rr(SCR0, SCR1);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.or_rr(R10, SCR1);
    a.mov_mr64(Rbp, OFF_TMP_OUT, R10);
    a.xor32_rr(SCR0, SCR0);
    a.ret();
}

fn write(a: &mut X64Asm<'_>, header: Xmm) {
    a.movdqu_mr_sib(R_CAGE, R10, 1, 0, header);
    a.mov_mr64_sib(R_CAGE, R10, 1, 16, SCR2);
    a.mov_ri64(SCR0, u64::from(SV_EMPTY_BITS) * 0x100000001);
    a.mov_mr64_sib(R_CAGE, R10, 1, 24, SCR0);
}
