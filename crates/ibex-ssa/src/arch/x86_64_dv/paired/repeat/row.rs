//! @ref LLP 0032.002#2.4 — retain one checked projection through private visitor calls.
use super::*;
use crate::arch::{x86_64::ALLOC_FP, x86_64_enc::Xmm};

pub(in super::super) const CHILD: Xmm = ALLOC_FP[11];
pub(in super::super) const PARENT: Xmm = ALLOC_FP[12];
const CURSOR: Xmm = ALLOC_FP[13];

pub(in super::super) fn select(e: &X64Emitter<'_>) -> Option<Xmm> {
    let l = e.lir;
    let h = e.hir;
    let p = l.predicate.as_deref()?;
    // Only a private recursive visitor can carry the row. Reject writable
    // inliners and reserve three complete, otherwise unused registers.
    if l.used_fp_mask >> 11 != 0
        || l.conditional.is_some()
        || l.update.is_some()
        || l.selected_stores.is_some()
        || !l.short_leaves.is_empty()
        || !l.loop_methods.is_empty()
        || l.methods.iter().any(|m| {
            m.shape != 0 || m.append.is_some() || m.product.is_some() || m.excluded.is_some()
        })
        || std::env::var_os("IBEX_JIT_NO_VISIT_ROW").is_some()
    {
        return None;
    }
    // Require one scan and no writes to the inline paths, constructor
    // or predicate. All other calls and VM exits poison CURSOR on return.
    let global = |obj| {
        matches!(h.inst(obj).op, GuardObjShape {val, shape_id, ..}
        if shape_id == p.global.shape && matches!(h.inst(val).op, LoadGlobal))
    };
    let mut loops = 0;
    for i in h.insts.iter().filter(|i| !i.dead) {
        match i.op {
            EntryReg(_)
            | LoadGlobal
            | GuardObjShape { .. }
            | LoadObjOverflowSlot { .. }
            | ConstF64(_)
            | GuardNum { .. }
            | F64Bin { .. }
            | BoxF64(_)
            | TaggedInstanceOf { .. }
            | LoadObjSlot { .. }
            | ConstTagged(_)
            | TaggedStrictNeq { .. }
            | TaggedStrictEq { .. }
            | Construct { .. }
            | BlockParam { .. }
            | GetByVal { .. } => {}
            Call {
                callee, this_val, ..
            } if matches!(h.inst(this_val).op, ConstTagged(VAL_ETAG_UNDEFINED))
                && matches!(h.inst(callee).op, LoadObjOverflowSlot { obj, .. } if global(obj)) => {}
            StoreObjOverflowSlot { obj, ov_slot, .. }
                if global(obj) && ov_slot != p.global.slot && ov_slot != p.child.callee.1 => {}
            FuelCheck { .. } => loops += 1,
            _ => return None,
        }
    }
    (loops == 1).then_some(CURSOR)
}

fn eligible(a: &X64Asm<'_>, scan: &Scan, plan: &Predicate) -> Option<Label> {
    scan.end.filter(|_| {
        a.buf.private_cursor.is_some()
            && scan.projected
            && scan.forward
            && plan.fields.iter().all(|f| f.slot == 0)
    })
}

// A simple rejection still has the forward link, the packed prototype
// and slot-zero pair, and the checked right child key in registers.
pub(super) fn remember(a: &mut X64Asm<'_>, scan: &Scan, plan: &Predicate, mismatch: Label) {
    if eligible(a, scan, plan).is_none() {
        return;
    }
    a.cmp32_ri(SCR1, ibex_value::SmallValue::NULL.0 as i32);
    a.jcc(Cc::Ne, mismatch);
    a.movsd_rm(CURSOR, R_ROOTS, scan.cursor);
    a.movq_xmm_gpr(PARENT, SCR2);
    a.movq_xmm_gpr(CHILD, SCR3);
}

// Only a terminal mismatch can prove the right child path. Both the
// invalid marker and the bindings-only marker fail the object tag check.
pub(super) fn probe(
    a: &mut X64Asm<'_>,
    scan: &Scan,
    method: Method,
    plan: &Predicate,
    miss: Label,
) {
    let Some(end) = eligible(a, scan, plan) else {
        return;
    };
    #[cfg(test)]
    EMITTED_VISIT_ROW.set(true);
    let full = a.buf.new_label();
    // Require the complete tagged cursor. The all-ones invalid marker
    // fails the low tag test even if the current value has identical bits.
    a.movq_gpr_xmm(SCR1, CURSOR);
    a.cmp_rm64(SCR1, R_ROOTS, scan.cursor);
    a.jcc(Cc::Ne, full);
    a.test32_ri(SCR1, SV_TAG_MASK);
    a.jcc(Cc::Ne, full);
    a.mov_rm32(SCR0, R_ROOTS, scan.left);
    a.movq_gpr_xmm(SCR1, PARENT);
    a.cmp_rm_sib(true, SCR1, R_CAGE, SCR0, OBJ_OFF_PROTO as i32);
    a.jcc(Cc::Ne, full);
    a.movq_gpr_xmm(SCR1, CHILD);
    a.cmp_rm32(SCR1, Gpr::Rbp, KEY);
    a.jcc(Cc::E, full);
    // Recheck the revocable entry and both windows. The ordinary scan
    // needs more than three ticks left after the two-entry rejection.
    capacity(a, method, plan, miss);
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_ri(SCR0, 5);
    a.jcc(Cc::Be, miss);
    a.mov_rm32(SCR1, R_VM, VM_OFF_GLOBAL_OBJ as i32);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR1, 1, OBJ_OFF_OVERFLOW as i32);
    a.mov_ri32(SCR3, ibex_value::SmallValue::NULL.0 as i32);
    a.mov_mr32_sib(R_CAGE, SCR1, 1, slot(scan.reset.0), SCR3);
    a.mov_ri64(SCR1, VAL_ETAG_NULL);
    a.mov_mr64(R_ROOTS, scan.cursor, SCR1);
    a.sub_ri32(SCR0, 3);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
    a.jmp(end);
    a.buf.bind(full);
}

// @ref LLP 0032.002#2.4 — a new cursor does not invalidate the stable
// predicate, instance hook, constructor or writable global storage.
pub(super) fn bindings(a: &mut X64Asm<'_>, scan: &Scan, plan: &Predicate) -> Option<Label> {
    eligible(a, scan, plan)?;
    if std::env::var_os("IBEX_JIT_NO_SCAN_BINDINGS").is_some() {
        return None;
    }
    #[cfg(test)]
    EMITTED_SCAN_BINDINGS.set(true);
    let full = a.buf.new_label();
    let done = a.buf.new_label();
    a.movq_gpr_xmm(SCR0, CURSOR);
    a.cmp32_ri(SCR0, -1);
    a.jcc(Cc::E, full);
    a.movq_gpr_xmm(SCR0, PARENT);
    a.cmp32_rr(SCR0, SCR2);
    a.jcc(Cc::Ne, full);
    a.mov_rm32(Gpr::Rdi, R_VM, VM_OFF_GLOBAL_OBJ as i32);
    a.mov_rm32_sib(Gpr::Rdi, R_CAGE, Gpr::Rdi, 1, OBJ_OFF_OVERFLOW as i32);
    a.mov_mr32(Gpr::Rbp, BACKING, Gpr::Rdi);
    a.jmp(done);
    a.buf.bind(full);
    Some(done)
}

// A tag of one cannot pass the full cursor probe or match the
// all-ones invalid marker. Only the prototype is live in PARENT.
pub(super) fn publish_bindings(a: &mut X64Asm<'_>, done: Label) {
    a.mov_ri32(SCR0, 1);
    a.movq_xmm_gpr(CURSOR, SCR0);
    a.movq_xmm_gpr(PARENT, SCR2);
    a.buf.bind(done);
}

// At the visitor's private entry the checked global must name exactly
// the same constructor as the scan. SCR0 already holds its live value.
pub(in super::super) fn instance(a: &mut X64Asm<'_>, miss: Label) -> Label {
    let full = a.buf.new_label();
    let done = a.buf.new_label();
    a.movq_gpr_xmm(SCR1, CURSOR);
    a.cmp32_ri(SCR1, -1);
    a.jcc(Cc::E, full);
    a.movq_gpr_xmm(SCR1, PARENT);
    a.cmp32_rr(SCR1, SCR2);
    a.jcc(Cc::Ne, miss);
    a.jmp(done);
    a.buf.bind(full);
    done
}
