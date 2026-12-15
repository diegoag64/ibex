//! @ref LLP 0032.002#2.4 — direct constructor and prototype checks.
use super::*;

impl InstanceSite {
    // @ref LLP 0023#1.2 — for a proven string the live constructor and
    // hook guards suffice. There is no prototype read on this edge.
    pub(in crate::arch) fn primitive(&self, a: &mut X64Asm<'_>, miss: Label) {
        Self::properties(self.prototype, a, SCR2, miss);
    }

    // Leave the live properties in SCR3. Preserve the receiver and
    // constructor registers so an ordinary miss can still use them.
    fn properties(slot: ObjectSlot, a: &mut X64Asm<'_>, ctor: Gpr, miss: Label) {
        use core::mem::offset_of;
        use ibex_heap::ClosureCell;
        a.cmp8_mi_sib(R_CAGE, ctor, 0, CELL_CLOSURE);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, ctor, 1, offset_of!(ClosureCell, proto) as i32);
        a.mov_rm32(SCR3, R_VM, VM_OFF_FUNCTION_PROTO as i32);
        a.cmp32_rr(SCR1, SCR3);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR3, R_CAGE, ctor, 1, offset_of!(ClosureCell, props) as i32);
        a.test32_rr(SCR3, SCR3);
        a.jcc(Cc::E, miss);
        slot.guard_at(a, R_CAGE, SCR3, SCR1, miss);
    }

    // SCR0 is a nonzero constructor offset. SCR2 is the prototype
    // read from every ordinary receiver in a paired comparison.
    pub(in crate::arch) fn guard_common(&self, a: &mut X64Asm<'_>, miss: Label) {
        Self::properties(self.prototype, a, SCR0, miss);
        a.test32_rr(SCR2, SCR2);
        a.jcc(Cc::E, miss);
        a.cmp_rm_sib(false, SCR2, R_CAGE, SCR3, offset_of(self.prototype.slot));
        a.jcc(Cc::Ne, miss);
    }

    // A direct match falls through. A shape miss takes the general cache
    // probe with SCR0 (LHS) and SCR2 (RHS offset) intact. A chain walk
    // starts with SCR2 holding the live prototype slot instead.
    pub(in crate::arch) fn emit(
        sites: &[Self],
        a: &mut X64Asm<'_>,
        dst: ValId,
        primitive: Label,
        walk: Label,
    ) -> Option<Label> {
        let site = sites.iter().find(|site| site.result == dst)?;
        let miss = a.buf.new_label();
        Self::direct(a, site.prototype, primitive, walk, miss);
        Some(miss)
    }

    // @ref LLP 0032.003#2.3 — the global only predicts the layout. Validate
    // the live constructor, inherited hook and prototype on every lookup.
    pub(in crate::arch::x86_64_baseline) fn global_slot(
        vm: &Vm,
        module: u32,
        atom: u16,
    ) -> Option<ObjectSlot> {
        let v = global_value(vm, module, atom)?;
        instance_slot(vm, forward::closure(vm, module, v)?)
    }

    pub(in crate::arch::x86_64_baseline) fn direct(
        a: &mut X64Asm<'_>,
        slot: ObjectSlot,
        primitive: Label,
        walk: Label,
        miss: Label,
    ) {
        Self::properties(slot, a, SCR2, miss);
        // @ref LLP 0023#1.2 — no read of .prototype for primitive inputs.
        check_tag(a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, primitive);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR3, 1, offset_of(slot.slot));
        // An ordinary object with this immediate prototype needs no chain walk.
        // Equality to a nonzero aligned pointer also proves the target tag.
        const { assert!(SV_TAG_OBJECT == 0) }
        a.mov32_rr(SCR1, SCR0);
        a.cmp8_mi_sib(R_CAGE, SCR1, 0, CELL_OBJECT);
        a.jcc(Cc::Ne, walk);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR1, 1, OBJ_OFF_PROTO as i32);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, walk);
        a.cmp32_rr(SCR1, SCR2);
        a.jcc(Cc::Ne, walk);
    }
}
