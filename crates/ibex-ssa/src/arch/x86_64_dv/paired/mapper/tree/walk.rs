//! @ref LLP 0032.002#2.2 — reserve and walk a bounded immutable input prefix.
use super::*;
use crate::arch::x86_64::{F_SCR1, OFF_FP_REGS, OFF_OUT_RET};
use Gpr::{R8, R9, R10, Rbp, Rbx, Rcx, Rdi, Rsp};
use ibex_value::SmallValue;

// Each input object or list cell consumes one word before descent and
// one fresh pair on return. A cycle therefore reaches the same bound as
// a wide tree, with at most 192 native stack bytes beyond the GP saves.
const LIMIT: i32 = 24;
const _: () = {
    assert!(ibex_heap::object_size(4) == 32 && OBJ_OFF_SLOTS == 16);
    assert!(SV_TAG_OBJECT == 0 && SV_TAG_STRING == 1);
};
const HEAD: i32 = OBJ_OFF_SLOTS as i32;
const TAIL: i32 = HEAD + 4;
const NULL: i32 = SmallValue::NULL.0 as i32;

pub(in crate::arch) fn emit(e: &mut X64Emitter<'_>) {
    let Some(p) = e.lir.mapper.as_deref().filter(|p| p.id == e.hir.fn_id) else {
        return;
    };
    let Some(t) = p.tree.as_deref() else { return };
    lower(e, p, t, None);
}

// @ref LLP 0032.002#2.4 — reuse the complete guarded walk in a caller.
// Keep the evaluated closure and arguments for the existing call on any
// miss. The caller's roots and private result registers are untouched.
pub(in crate::arch) fn inline(e: &mut X64Emitter<'_>, dst: ValId, args: &[ValId]) -> Option<Label> {
    let p = e.lir.mapper.as_deref().filter(|p| p.early == Some(dst))?;
    let t = p.tree.as_deref()?;
    let &[left, right] = args else { return None };
    let done = e.buf.new_label();
    lower(e, p, t, Some(([left, right], done)));
    Some(done)
}

fn lower(e: &mut X64Emitter<'_>, p: &Plan, t: &Tree, caller: Option<([ValId; 2], Label)>) {
    let mut a = X64Asm::new(&mut e.buf);
    let miss = a.buf.new_label();
    let unwind = a.buf.new_label();
    if let Some((args, _)) = caller {
        a.mov_rm64(SCR0, Rbp, OFF_TMP_OUT);
        check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR0, SCR0);
        t.visit.closure(&mut a, miss);
        for (id, x) in args.into_iter().zip([F_SCR0, F_SCR1]) {
            e.load_gp(SCR0, id);
            let mut a = X64Asm::new(&mut e.buf);
            check_tag(&mut a, VAL_PTAG_OBJECT);
            a.jcc(Cc::Ne, miss);
            a.mov32_rr(SCR0, SCR0);
            a.movq_xmm_gpr(x, SCR0);
        }
    } else {
        a.mov_rm64(SCR2, Rbp, OFF_FP_REGS);
        for (i, x) in [(0, F_SCR0), (8, F_SCR1)] {
            a.mov_rm64(SCR0, SCR2, i);
            check_tag(&mut a, VAL_PTAG_OBJECT);
            a.jcc(Cc::Ne, miss);
            a.mov32_rr(SCR0, SCR0);
            a.movq_xmm_gpr(x, SCR0);
        }
    }
    let mut a = X64Asm::new(&mut e.buf);
    t.guard(&mut a, p, miss, i32::from(caller.is_some()));
    // Save any preloaded entry values. R8 denotes the empty private stack.
    for r in ALLOC_GP {
        a.push(r)
    }
    a.mov_rr(R8, Rsp);
    a.mov_rr(Rcx, Rdi);
    a.movq_gpr_xmm(SCR0, F_SCR1);
    a.movq_xmm_gpr(F_SCR1, SCR3);
    a.mov_rm32(R9, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.mov_ri32(R10, LIMIT);
    // Only the ordinary callee has paid the outermost visit. The
    // inlined path reserves one additional window and pays it here.
    a.mov_ri32(Rbx, if caller.is_some() { 0 } else { -1 });
    walk(&mut a, p.shape, unwind);
    a.mov_rm32(SCR1, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_rr(SCR1, Rbx);
    a.jcc(Cc::Be, unwind);
    a.sub32_rr(SCR1, Rbx);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR1);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, R9);
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR1);
    if caller.is_some() {
        a.mov_mr64(Rbp, OFF_TMP_OUT, SCR0);
    } else {
        a.mov_rm64(SCR1, Rbp, OFF_OUT_RET);
        a.mov_mr64(SCR1, 0, SCR0);
    }
    a.xor32_rr(SCR0, SCR0);
    for r in ALLOC_GP.into_iter().rev() {
        a.pop(r)
    }
    if let Some((_, done)) = caller {
        a.jmp(done)
    } else {
        e.emit_epilogue_return_eax()
    }
    let mut a = X64Asm::new(&mut e.buf);
    a.buf.bind(unwind);
    a.mov_rr(Rsp, R8);
    for r in ALLOC_GP.into_iter().rev() {
        a.pop(r)
    }
    a.buf.bind(miss);
}

impl Tree {
    fn guard(&self, a: &mut X64Asm<'_>, p: &Plan, miss: Label, extra: i32) {
        a.cmp32_mi(R_VM, VM_OFF_GC_STRESS as i32, 0);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi(R_VM, VM_OFF_AOT_DEPTH as i32, C_AOT_MAX_DEPTH as i32);
        a.jcc(Cc::Ae, miss);
        // Each pending record can account for at most one outstanding
        // guest call. Include the primitive visit and its lookup too.
        self.visit.check_entry(a, miss, LIMIT + 1 + extra);
        let mut widest = self.visit;
        widest.regs = widest
            .regs
            .max(self.list.regs)
            .max(p.lookup.regs)
            .max(self.regs);
        terminal::frame_space(a, widest, LIMIT + 1 + extra, widest.regs, miss);
        a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_SP as i32);
        a.lea(
            SCR0,
            SCR0,
            (LIMIT + 2 + extra) * 8 * i32::from(self.roots.max(widest.regs)),
        );
        a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
        a.jcc(Cc::A, miss);
        // Each 32-byte pair must have a 64-byte allocation window.
        // Leave the final extra 32 bytes unclaimed even at full capacity.
        a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32);
        a.lea(SCR0, SCR0, (LIMIT + 1) * 32);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::A, miss);
        a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_FNS as i32);
        for id in [self.list.id, p.lookup.id] {
            a.mov_rm64(SCR0, SCR1, id as i32 * 8);
            a.test_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
        }
        // @ref LLP 0007.019#2.2 — require the compact direct initializer.
        a.mov_rm64(SCR0, SCR1, self.ctor as i32 * 8);
        a.test_rr(SCR0, SCR0);
        a.jcc(Cc::Ne, miss);
        let g = p.global;
        global_slots(
            a,
            g.shape,
            g.cap,
            g.slot
                .max(self.visit_slot)
                .max(self.list_slot)
                .max(p.function_slot),
            miss,
        );
        for (k, m) in [
            (self.visit_slot, self.visit),
            (self.list_slot, self.list),
            (p.function_slot, p.lookup),
        ] {
            a.mov_rm32_sib(SCR0, R_CAGE, Rdi, 1, slot(k));
            pointer(a, SCR0, miss);
            m.closure(a, miss);
        }
        a.mov_rm32_sib(SCR0, R_CAGE, Rdi, 1, slot(g.slot));
        pointer(a, SCR0, miss);
        // The root must pass both the live instance and pair proofs.
        // Check every recursive input against that same prototype.
        a.movq_gpr_xmm(SCR2, F_SCR1);
        pointer(a, SCR2, miss);
        global::small_record(a, SCR2, SCR1, p.shape, miss);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, OBJ_OFF_PROTO as i32);
        p.instance.guard_common(a, miss);
        self.pair.guard_pair(a, miss);
    }
}

fn pointer(a: &mut X64Asm<'_>, r: Gpr, miss: Label) {
    a.test32_ri(r, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    a.test32_rr(r, r);
    a.jcc(Cc::E, miss);
}

fn walk(a: &mut X64Asm<'_>, shape: u32, miss: Label) {
    let object = a.buf.new_label();
    let next = a.buf.new_label();
    let empty = a.buf.new_label();
    let result = a.buf.new_label();
    let pending = a.buf.new_label();
    let done = a.buf.new_label();
    a.buf.bind(object);
    pointer(a, SCR0, miss);
    global::small_record(a, SCR0, SCR1, shape, miss);
    a.movq_gpr_xmm(SCR1, F_SCR1);
    a.sar_imm(SCR1, 32);
    a.cmp_rm_sib(false, SCR1, R_CAGE, SCR0, OBJ_OFF_PROTO as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, HEAD);
    pointer(a, SCR2, miss);
    a.sub_ri32(R10, 1);
    a.jcc(Cc::B, miss);
    a.push(SCR2);
    // One visitor entry and one outer constructor. The first entry
    // cancels the credit supplied by the already active guest frame.
    a.add_ri32(Rbx, 2);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, TAIL);
    a.mov_ri32(SCR3, 2);

    // High word 2 means call the list helper on the remaining tail.
    // High word 1 is its first element, with the next visit inlined.
    // Zero denotes an evaluated payload ready for construction.
    a.buf.bind(next);
    a.cmp32_ri(SCR0, NULL);
    a.jcc(Cc::E, empty);
    pointer(a, SCR0, miss);
    global::small_record(a, SCR0, SCR1, shape, miss);
    a.sub_ri32(R10, 1);
    a.jcc(Cc::B, miss);
    a.add32_rr(Rbx, SCR3);
    a.shl_imm(SCR3, 32);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, TAIL);
    a.or_rr(SCR1, SCR3);
    a.push(SCR1);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, HEAD);
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::E, object);
    a.test32_ri(SCR0, SV_TAG_MASK & !SV_TAG_STRING);
    a.jcc(Cc::Ne, miss);
    a.and32_ri(SCR0, !SV_TAG_MASK);
    a.jcc(Cc::E, miss);
    a.movq_gpr_xmm(SCR2, F_SCR0);
    lookup::probe(a, shape, lookup::Output::Pending, miss);
    a.add32_rr(Rbx, Rdi);
    a.jmp(result);

    a.buf.bind(empty);
    a.mov_ri32(SCR0, NULL);
    a.buf.bind(result);
    a.cmp_rr(Rsp, R8);
    a.jcc(Cc::E, done);
    a.pop(SCR2);
    a.mov_rr(SCR1, SCR2);
    a.sar_imm(SCR1, 32);
    a.jcc(Cc::Ne, pending);
    // Writes are confined to unused nursery space. The pointer remains
    // unchanged until every visit and the final budget check succeed.
    a.mov_mr64_sib(R_CAGE, R9, 1, 0, Rcx);
    a.movq_gpr_xmm(SCR1, F_SCR1);
    a.mov_mr64_sib(R_CAGE, R9, 1, 8, SCR1);
    a.mov_mr32_sib(R_CAGE, R9, 1, HEAD, SCR2);
    a.mov_mr32_sib(R_CAGE, R9, 1, TAIL, SCR0);
    a.mov_ri64(SCR1, u64::from(SV_EMPTY_BITS) * 0x100000001);
    a.mov_mr64_sib(R_CAGE, R9, 1, 24, SCR1);
    a.mov32_rr(SCR0, R9);
    a.add_ri32(R9, 32);
    a.jmp(result);
    a.buf.bind(pending);
    a.push(SCR0);
    a.mov32_rr(SCR0, SCR2);
    a.mov_ri32(SCR3, 3);
    a.sub32_rr(SCR3, SCR1);
    a.jmp(next);
    a.buf.bind(done);
}
