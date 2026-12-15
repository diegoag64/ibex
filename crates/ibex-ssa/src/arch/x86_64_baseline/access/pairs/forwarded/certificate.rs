//! @ref LLP 0032.002#2.4 — reuse fully checked constructor dependencies across calls.
use super::*;
use ibex_heap::ClosureCell;
use ibex_vm::abi::ForwardProof;

pub(super) struct Fill {
    base: i32,
    key: u64,
    key_field: i32,
    layout_key: Option<u64>,
    hit: Label,
    section: Section,
}

fn index(shape: u32) -> i32 {
    // Constructor shape IDs often progress in strides. Use high product bits.
    (shape.wrapping_mul(0x9e37_79b1) >> 27) as i32
}

fn row(shape: u32) -> i32 {
    offset_of!(VmState, forward_proofs) as i32 + index(shape) * size_of::<ForwardProof>() as i32
}

// A zero key always means invalid. The row can be shared by sites with a
// different slot layout, including sites selected before the last collection.
fn layout_key(shape: u32, target_arity: u32, props: ObjectSlot) -> Option<u64> {
    let shape = u16::try_from(shape).ok()?;
    let target = u16::try_from(target_arity).ok()?;
    let storage = u16::try_from(props.shape).ok()?;
    (shape != 0).then_some(
        u64::from(shape)
            | (u64::from(target) << 16)
            | (u64::from(storage) << 32)
            | (u64::from(props.slot) << 48),
    )
}

pub(super) fn identity_key(
    vm: &Vm,
    module: u32,
    layout: Layout,
    shape: u32,
    keys: u32,
    target_arity: u32,
) -> Option<u64> {
    let compact = layout_key(shape, target_arity, layout.props)?;
    let engine = crate::driver_jit::JitEngine::for_vm(vm)?;
    engine
        .forward_identities
        .intern(compact, module, layout.id, keys)
}

pub(super) fn guard_storage(a: &mut X64Asm<'_>, wrapper: Wrapper, layout: Layout, miss: Label) {
    // A row filled by another site can prove construction through a different
    // ordinary property layout. This caller also uses the specific SSA read.
    let field = row(wrapper.shape) + offset_of!(ForwardProof, props_shape) as i32;
    a.cmp32_mi(R_VM, field, layout.props.shape as i32);
    a.jcc(Cc::Ne, miss);
}

pub(super) fn probe(
    a: &mut X64Asm<'_>,
    wrapper: Wrapper,
    layout: Layout,
    arity: i32,
    module: u32,
    miss: Label,
) -> Fill {
    let base = row(wrapper.shape);
    // Keep the row address in the output register until the final load.
    // The fill can run after any comparison and still addresses the VM.
    let compact = a.buf.factory_checks;
    let (row_base, disp) = if compact {
        a.lea(Rdi, R_VM, base);
        (Rdi, 0)
    } else {
        (R_VM, base)
    };
    let hit_field = |offset: usize| disp + offset as i32;
    // Selection admits forwarding arities 0, 2 and 3 and a 30-bit target.
    let target_arity = (wrapper.target << 2) | arity as u32;
    let key = u64::from(wrapper.shape) | (u64::from(target_arity) << 32);
    let key_field = offset_of!(VmState, forward_layout_keys) as i32
        + size_of::<u64>() as i32 * index(wrapper.shape);
    let layout_key = if wrapper.use_layout_key {
        wrapper
            .identity_key
            .or_else(|| layout_key(wrapper.shape, target_arity, layout.props))
    } else {
        None
    };
    let fill = a.buf.new_label();
    let hit = a.buf.new_label();
    if let Some(key) = layout_key {
        if compact && let Ok(word) = i32::try_from(key) {
            a.cmp64_mi(R_VM, key_field, word);
        } else {
            a.mov_ri64(SCR0, key);
            a.cmp_rm64(SCR0, R_VM, key_field);
        }
        a.jcc(Cc::Ne, fill);
    } else {
        a.mov_rm32(
            SCR0,
            R_VM,
            offset_of!(VmState, forward_proof_generation) as i32,
        );
        a.cmp_rm32(
            SCR0,
            row_base,
            hit_field(offset_of!(ForwardProof, generation)),
        );
        a.jcc(Cc::Ne, fill);
        a.mov_ri64(SCR0, key);
        a.cmp_rm64(SCR0, row_base, hit_field(offset_of!(ForwardProof, shape)));
        a.jcc(Cc::Ne, fill);
    }
    // An ordinary row has an earlier closure guard. An identity row checked
    // the closure header before publication; only the same live offset can hit.
    a.cmp_rm32(
        SCR2,
        row_base,
        hit_field(offset_of!(ForwardProof, constructor)),
    );
    a.jcc(Cc::Ne, fill);
    a.cmp32_mi_sib(
        R_CAGE,
        SCR2,
        offset_of!(ClosureCell, instance_shape) as i32,
        wrapper.shape as i32,
    );
    a.jcc(Cc::Ne, fill);
    // A GC or change to a closure's props or internal prototype expires the
    // proof. An ordinary props object's inline capacity is fixed at allocation.
    a.mov_rm32(SCR0, row_base, hit_field(offset_of!(ForwardProof, props)));
    let check_slot = |a: &mut X64Asm<'_>, slot, expected, value_reg| {
        // PutOwnBySlot may replace a value without changing the shape or epoch.
        a.mov_rm32(SCR0, row_base, hit_field(slot));
        a.mov_rm32(value_reg, row_base, hit_field(expected));
        a.cmp_rm_sib(false, value_reg, R_CAGE, SCR0, 0);
        a.jcc(Cc::Ne, fill);
    };
    if layout_key.is_some() {
        // On this edge the row names the exact storage shape and prototype slot.
        // Keep the storage in SCR0 for both live reads.
        a.cmp32_mi_sib(R_CAGE, SCR0, 4, layout.props.shape as i32);
        a.jcc(Cc::Ne, fill);
        a.mov_rm32(
            SCR3,
            row_base,
            hit_field(offset_of!(ForwardProof, prototype)),
        );
        a.cmp_rm_sib(false, SCR3, R_CAGE, SCR0, offset_of(layout.props.slot));
        a.jcc(Cc::Ne, fill);
    } else {
        a.mov_rm32(
            SCR1,
            row_base,
            hit_field(offset_of!(ForwardProof, props_shape)),
        );
        a.cmp_rm_sib(false, SCR1, R_CAGE, SCR0, 4);
        a.jcc(Cc::Ne, fill);
        check_slot(
            a,
            offset_of!(ForwardProof, prototype_slot),
            offset_of!(ForwardProof, prototype),
            SCR3,
        );
    }
    check_slot(
        a,
        offset_of!(ForwardProof, apply_slot),
        offset_of!(ForwardProof, apply),
        if compact { SCR1 } else { Rdi },
    );
    check_slot(
        a,
        offset_of!(ForwardProof, method_slot),
        offset_of!(ForwardProof, method),
        SCR1,
    );
    a.shl_imm(SCR3, 32);
    a.mov_rm32(
        Rdi,
        row_base,
        hit_field(offset_of!(ForwardProof, final_shape)),
    );
    let section = a.buf.active;
    if section == Section::Far {
        a.jmp(hit);
    }
    a.buf.set_section(Section::Far);
    a.buf.bind(fill);
    let field = |offset: usize| base + offset as i32;
    // A deferred input is only a tagged object. Check its immutable header
    // before the fill dereferences ClosureCell fields or stores the weak offset.
    if wrapper.identity_key.is_some() {
        a.cmp32_mi(R_VM, VM_OFF_CUR_MODULE_ID as i32, module as i32);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR0, SCR2);
        crate::arch::x86_64_call::guard_known_closure(a, layout.id, miss);
    }
    // Failure in a later guard must leave the partly filled row invalid.
    a.xor32_rr(SCR0, SCR0);
    // A wide-key fill can evict a compact entry in the same row.
    if wrapper.use_layout_key {
        a.mov_mr64(R_VM, key_field, SCR0);
    }
    a.mov_mr32(R_VM, field(offset_of!(ForwardProof, generation)), SCR0);
    a.mov_mr32(R_VM, field(offset_of!(ForwardProof, constructor)), SCR2);
    Fill {
        base,
        key,
        key_field,
        layout_key,
        hit,
        section,
    }
}

impl Fill {
    pub(super) fn publish(self, a: &mut X64Asm<'_>, layout: Layout) {
        let field = |offset: usize| self.base + offset as i32;
        // The entire original wrapper has succeeded. Preserve its shape and
        // shifted prototype for the allocator, including at a nested site.
        a.mov_mr32(R_VM, field(offset_of!(ForwardProof, final_shape)), Rdi);
        a.mov_rr(SCR0, SCR3);
        a.sar_imm(SCR0, 32);
        a.mov_mr32(R_VM, field(offset_of!(ForwardProof, prototype)), SCR0);
        a.mov_rm32(SCR0, R_VM, field(offset_of!(ForwardProof, constructor)));
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of!(ClosureCell, props) as i32);
        a.mov_mr32(R_VM, field(offset_of!(ForwardProof, props)), SCR0);
        a.add_ri32(SCR0, offset_of(layout.props.slot));
        a.mov_mr32(R_VM, field(offset_of!(ForwardProof, prototype_slot)), SCR0);
        a.mov_ri32(SCR0, layout.props.shape as i32);
        a.mov_mr32(R_VM, field(offset_of!(ForwardProof, props_shape)), SCR0);
        for (src, dst) in [
            (
                offset_of!(ForwardEntry, method),
                offset_of!(ForwardProof, method),
            ),
            (
                offset_of!(ForwardEntry, apply),
                offset_of!(ForwardProof, apply),
            ),
            (
                offset_of!(ForwardEntry, method_slot),
                offset_of!(ForwardProof, method_slot),
            ),
            (
                offset_of!(ForwardEntry, apply_slot),
                offset_of!(ForwardProof, apply_slot),
            ),
        ] {
            a.mov_rm32(SCR0, SCR2, src as i32);
            a.mov_mr32(R_VM, field(dst), SCR0);
        }
        a.mov_ri64(SCR0, self.key);
        a.mov_mr64(R_VM, field(offset_of!(ForwardProof, shape)), SCR0);
        a.mov_rm32(
            SCR0,
            R_VM,
            offset_of!(VmState, forward_proof_generation) as i32,
        );
        a.mov_mr32(R_VM, field(offset_of!(ForwardProof, generation)), SCR0);
        if let Some(key) = self.layout_key {
            a.mov_ri64(SCR0, key);
            a.mov_mr64(R_VM, self.key_field, SCR0);
            // The low word contains the nonzero shape or the ticket's set bit.
            a.mov_mr32(
                R_VM,
                offset_of!(VmState, forward_layout_keys_used) as i32,
                SCR0,
            );
        }
        if self.section != Section::Far {
            a.jmp(self.hit);
        }
        a.buf.set_section(self.section);
        a.buf.bind(self.hit);
    }
}

#[cfg(test)]
#[test]
fn layout_key_preserves_all_four_fields_or_uses_the_wide_guard() {
    fn key(shape: u32, target: u32, storage: u32, slot: u16) -> Option<u64> {
        layout_key(
            shape,
            target,
            ObjectSlot {
                shape: storage,
                slot,
            },
        )
    }
    assert_eq!(
        key(0x1234, 0x5678, 0x9abc, 0xdef0),
        Some(0xdef0_9abc_5678_1234)
    );
    assert_eq!(key(1, 0, 0, 0), Some(1));
    assert_eq!(key(0xffff, 0xffff, 0xffff, 0xffff), Some(u64::MAX));
    assert_eq!(key(0, 1, 1, 1), None);
    assert_eq!(key(0x10000, 1, 1, 1), None);
    assert_eq!(key(1, 0x10000, 1, 1), None);
    assert_eq!(key(1, 1, 0x10000, 1), None);
}
