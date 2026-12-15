//! Guards and direct access to object slots and array elements.

mod common;
mod unpack;
#[cfg(feature = "jit")]
mod read;
pub(super) use common::PairAccess;
pub(super) mod global;
use super::x86_64::{R_CAGE, SCR0, SCR1, SCR2, SCR3, X64Emitter};
use crate::abi::*;
use crate::arch::x86_64_enc::{Cc, X64Asm};
use crate::hir::ValId;

// Bounded look-through handles base * stride + field. If a floating
// operation overflows or produces NaN, CVTTSD2SI yields i64::MIN,
// which fails both the signed range check and unsigned view bounds.
fn integral(hir: &crate::hir::HirFunction, v: ValId, depth: u8) -> bool {
    use crate::hir::{HirOp, NumBinOp};
    match hir.inst(v).op {
        HirOp::I32ToF64(_)
        | HirOp::LoadTypedArrayElem {
            kind: 0 | 5 | 6, ..
        }
        | HirOp::LoadTaElemFast {
            kind: 0 | 5 | 6, ..
        } => true,
        HirOp::ConstF64(bits) => f64::from_bits(bits).fract() == 0.0,
        HirOp::F64Bin {
            op: NumBinOp::Add | NumBinOp::Sub | NumBinOp::Mul,
            a,
            b,
        } if depth > 0 => integral(hir, a, depth - 1) && integral(hir, b, depth - 1),
        _ => false,
    }
}

pub(super) enum BoxTarget {
    Inline(u16),
    CheckedStorage(i32),
}

impl X64Emitter<'_> {
    // @ref LLP 0032.001#2.1 — keep the boxed path adjacent to field
    // arithmetic. Both tags and the original replay point remain live.
    pub(super) fn prefer_boxes(hir: &crate::hir::HirFunction) -> bool {
        use crate::hir::HirOp;
        if !cfg!(all(feature = "jit", unix, target_arch = "x86_64")) {
            return false;
        }
        let live = || hir.insts.iter().filter(|i| !i.dead);
        live().filter(|i| matches!(i.op, HirOp::LoadObjSlotF64 { .. }))
            .nth(2)
            .is_some()
            && (hir.blocks.len() == 1 || live().any(|i| matches!(i.op, HirOp::Construct { .. })))
            && std::env::var_os("IBEX_JIT_NO_FAST_BOXES").is_none()
    }

    // @ref LLP 0001#3.2 — fresh boxes need no barrier for a nursery
    // receiver or an already remembered cell. On a field miss preserve
    // both tagged operands. A cell miss reloads them for SlowStoreCell.
    pub(super) fn box_number(&mut self, target: BoxTarget, done: super::Label) {
        use super::x86_64::R_VM;
        let mut a = X64Asm::new(&mut self.buf);
        let miss = a.buf.new_label();
        if matches!(target, BoxTarget::CheckedStorage(_)) {
            // Cell and overflow stores pass checked storage in SCR2 and value in SCR0.
            a.mov32_rr(SCR1, SCR2);
            a.mov_rr(SCR2, SCR0);
            a.mov32_rr(SCR0, SCR1);
        }
        // The magnitude of a tagged value or NaN exceeds infinity.
        // Leave NaN canonicalization to the existing packer.
        a.mov_rr(SCR3, SCR2);
        a.shl_imm(SCR3, 1);
        a.mov_ri64(SCR1, f64::INFINITY.to_bits() << 1);
        a.cmp_rr(SCR3, SCR1);
        a.jcc(Cc::A, miss);
        a.movzx_rm8(SCR1, R_VM, VM_OFF_GC_STRESS as i32);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::Ne, miss);
        let ready = a.buf.new_label();
        if matches!(target, BoxTarget::CheckedStorage(_)) {
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
            a.test32_ri(SCR1, ibex_heap::FLAG_REMEMBERED);
            a.jcc(Cc::Ne, ready);
        }
        a.mov32_rr(SCR3, SCR0);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
        a.sub32_rr(SCR3, SCR1);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_SIZE as i32);
        a.cmp32_rr(SCR3, SCR1);
        a.jcc(Cc::Ae, miss);
        let offset = match target {
            BoxTarget::Inline(slot) => {
                a.mov32_rr(SCR3, SCR0);
                a.mov_rm32_sib(SCR1, R_CAGE, SCR3, 1, 0);
                a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_NON_EXTENSIBLE);
                a.jcc(Cc::Ne, miss);
                OBJ_OFF_SLOTS as i32 + i32::from(slot) * 4
            }
            BoxTarget::CheckedStorage(offset) => offset,
        };
        a.buf.bind(ready);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_PTR as i32);
        a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_END as i32);
        a.sub32_rr(SCR3, SCR1);
        a.jcc(Cc::B, miss);
        a.cmp32_ri(SCR3, size_of::<ibex_heap::BoxedDoubleCell>() as i32);
        a.jcc(Cc::B, miss);
        a.mov32_rr(SCR0, SCR0);
        a.lea(SCR3, SCR1, size_of::<ibex_heap::BoxedDoubleCell>() as i32);
        a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR3);
        a.mov_ri64(SCR3, u64::from(CELL_BOXED_DOUBLE));
        a.mov_mr64_sib(R_CAGE, SCR1, 1, 0, SCR3);
        a.mov_mr64_sib(R_CAGE, SCR1, 1, BD_OFF_VAL as i32, SCR2);
        a.or32_ri(SCR1, SV_TAG_BOXED_DOUBLE);
        a.mov_mr32_sib(R_CAGE, SCR0, 1, offset, SCR1);
        a.jmp(done);
        a.buf.bind(miss);
    }

    // @ref LLP 0032.003#2.1 — object/object compares identity and
    // object/nullish is always false. Deopt for every coercing case.
    pub(super) fn emit_object_eq(&mut self, dst: ValId, a: ValId, b: ValId, neq: bool, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        let same = self.buf.new_label();
        self.load_gp(SCR0, a);
        let mut asm = X64Asm::new(&mut self.buf);
        super::x86_64_call::check_tag(&mut asm, VAL_PTAG_OBJECT);
        asm.jcc(Cc::Ne, miss);
        asm.mov_rr(SCR2, SCR0);
        self.load_gp(SCR0, b);
        let mut asm = X64Asm::new(&mut self.buf);
        super::x86_64_call::check_tag(&mut asm, VAL_PTAG_OBJECT);
        asm.jcc(Cc::E, same);
        asm.mov_ri64(SCR1, VAL_ETAG_NULL);
        asm.cmp_rr(SCR0, SCR1);
        asm.jcc(Cc::E, same);
        asm.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
        asm.cmp_rr(SCR0, SCR1);
        asm.jcc(Cc::Ne, miss);
        asm.buf.bind(same);
        asm.cmp_rr(SCR0, SCR2);
        asm.setcc(if neq { Cc::Ne } else { Cc::E }, SCR0);
        self.store_gp(dst, SCR0);
    }
    pub(super) fn adjacent_field(&mut self, load: &crate::hir::HirInst, next: &crate::hir::HirInst, loaded: bool) -> bool {
        use crate::hir::HirOp::*;
        #[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
        if !next.dead && self.packed_field_consumer(load, next, loaded) {
            return true;
        }
        // @ref LLP 0032.003#2.2 — recover the completed field on either guard exit.
        if let GuardTypedArray { val, kind, deopt } = next.op
            && !next.dead && val == load.val && super::x86_64_mem::view::enabled()
        {
            let miss = self.checked_receiver(load, deopt, false, loaded);
            self.guard_view(next.val, kind, miss);
            return true;
        }
        if let GuardObjShape { val, shape_id, min_inline_cap, deopt } = next.op
            && !next.dead && val == load.val
            && std::env::var_os("IBEX_JIT_NO_FIELD_RECEIVER").is_none()
        {
            self.checked_receiver(load, deopt, false, loaded);
            self.emit_guard_obj_shape(next.val, val, shape_id, min_inline_cap, deopt, true);
            return true;
        }
        // @ref LLP 0032.002#2.4 — an ordinary instanceof RHS must be
        // an object. Restore the loaded value for every operation exit.
        #[cfg(feature = "jit")]
        if let TaggedInstanceOf { lhs, rhs, inline_regs: 0, deopt } = next.op
            && !next.dead && rhs == load.val
            && std::env::var_os("IBEX_JIT_NO_INSTANCE_RHS").is_none()
        {
            let miss = self.checked_receiver(load, deopt, true, loaded);
            self.emit_tagged_instanceof(next.val, lhs, rhs, deopt, Some(miss));
            return true;
        }
        // @ref LLP 0032.003#2.2 — the store and its snapshot must account
        // for every use. A miss reconstructs the load before its value can
        // be needed by a frozen store, a slow path or a deoptimization.
        let StoreObjSlot { obj, slot, val, deopt } = next.op else { return false };
        if next.dead || val != load.val || self.val_term_uses[val.0 as usize] != 0 {
            return false;
        }
        let exits = self.hir.deopts[deopt as usize].reg_map.iter().filter(|&&(_, v)| v == val).count();
        if self.val_inst_deopt_uses[val.0 as usize] != 1 + exits as u32
            || std::env::var_os("IBEX_JIT_NO_COMPRESSED_COPY").is_some()
        {
            return false;
        }
        if !loaded { self.read_field_bits(load); }
        self.load_gp(SCR2, obj);
        let mut a = X64Asm::new(&mut self.buf);
        let unpack = a.buf.new_label();
        let ready = a.buf.new_label();
        const { assert!(SV_TAG_MASK == 7 && SV_TAG_OBJECT == 0 && SV_TAG_SMI == 4); }
        // A numeric box belongs to its slot. All other packed values can
        // be assigned directly with the ordinary generational barrier.
        if std::env::var_os("IBEX_JIT_NO_COPY_TAGS").is_none() {
            a.mov32_rr(SCR1, SCR0);
            a.and32_ri(SCR1, SV_TAG_MASK);
            a.cmp32_ri(SCR1, SV_TAG_BOXED_DOUBLE as i32);
            a.jcc(Cc::E, unpack);
        } else {
            a.test32_ri(SCR0, SV_TAG_MASK & !SV_TAG_SMI);
            a.jcc(Cc::Ne, unpack);
        }
        a.mov32_rr(SCR2, SCR2);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.test32_ri(SCR1, C_FLAG_FROZEN);
        a.jcc(Cc::E, ready);
        a.buf.bind(unpack);
        self.emit_unpack_sv_scr0();
        self.store_gp(val, SCR0);
        self.emit_store_obj_slot(obj, slot, val, deopt, Some(ready));
        true
    }

    // @ref LLP 0032.003#2.2 — the next operation needs an object.
    // Preserve the full field value in its assigned location on both
    // paths so the guard's recovery map still sees the completed read.
    fn checked_receiver(&mut self, load: &crate::hir::HirInst, deopt: u32, cold: bool, loaded: bool) -> super::Label {
        use super::Section;
        if !loaded { self.read_field_bits(load); }
        let miss = if cold {
            self.alloc_deopt_stub_with_reason(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP)
        } else {
            self.alloc_deopt_stub(deopt)
        };
        let unpack = self.buf.new_label();
        let mut a = X64Asm::new(&mut self.buf);
        const { assert!(SV_TAG_OBJECT == 0) }
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, unpack);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        self.store_gp(load.val, SCR0);
        self.buf.set_section(Section::Far);
        self.buf.bind(unpack);
        self.emit_unpack_sv_scr0();
        self.store_gp(load.val, SCR0);
        X64Asm::new(&mut self.buf).jmp(miss);
        self.buf.set_section(Section::Hot);
        miss
    }

    fn read_field_bits(&mut self, load: &crate::hir::HirInst) {
        use crate::hir::HirOp::*;
        match load.op {
            LoadObjSlot { obj, slot } => self.load_field_bits(obj, slot, None),
            LoadObjOverflowSlot { obj, ov_slot, deopt } => {
                let miss = self.alloc_deopt_stub(deopt);
                self.load_field_bits(obj, ov_slot, Some(miss));
            }
            _ => unreachable!(),
        }
    }

    pub(super) fn unpack_field(&mut self, dst: ValId) {
        use crate::hir::HirOp;
        // @ref LLP 0032.003#2.2 — always test the actual packed tag.
        // A nearby consumer is just a hint about which unpack to try.
        let first = self.hir.inst(dst).id.0 as usize + 1;
        let poly = matches!(self.hir.inst(dst).op, HirOp::LoadObjSlotPoly { .. });
        let nullish = matches!(self.hir.insts.get(first).map(|i| &i.op),
            Some(HirOp::TaggedIsNullish(v)) if *v == dst)
            && std::env::var_os("IBEX_JIT_NO_NULLABLE").is_none();
        let records = self.prefer_record_inputs();
        #[cfg(all(test, feature = "jit"))]
        if records {
            global::EMITTED_RECORDS.set(true);
        }
        let object = records || nullish || self.hir.insts[first..].iter().take(10).any(|i| {
            !i.dead && match i.op {
                HirOp::GuardInlineSlots { val, .. }
                | HirOp::LoadObjSlotPoly { obj: val, .. }
                | HirOp::PutById { val, .. }
                | HirOp::ToTruthy(val) if poly => val == dst,
                HirOp::GuardObjShape { val, .. } | HirOp::GuardNativeFn { val, .. } => val == dst,
                #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
                HirOp::Call { callee, ref args, .. } =>
                    self.lir.predicate.is_some() && (callee == dst || args.contains(&dst))
                        && std::env::var_os("IBEX_JIT_NO_SAVED_INPUTS").is_none(),
                HirOp::CallProp { obj: val, .. } | HirOp::StoreObjSlot { val, .. } =>
                    val == dst && std::env::var_os("IBEX_JIT_NO_FIELD_COPY").is_none(),
                _ => false,
            }
        }) && std::env::var_os("IBEX_JIT_NO_INLINE_OBJECT").is_none()
            && (!poly || std::env::var_os("IBEX_JIT_NO_POLY_OBJECT").is_none());
        #[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
        if !object && self.boxed_input(first, dst) {
            return;
        }
        #[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
        let records = records || self.prefer_record_link(first, dst);
        let object = object || records;
        let second_tag = !object && unpack::second_tag_enabled(poly);
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        if second_tag && self.try_unpack_root_field(dst) {
            return;
        }
        let fallback = self.buf.new_label();
        let done = self.buf.new_label();
        let mut a = X64Asm::new(&mut self.buf);
        if object {
            const { assert!(SV_TAG_OBJECT == 0) }
            a.test32_ri(SCR0, SV_TAG_MASK);
            a.jcc(Cc::Ne, fallback);
            a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            a.or_rr(SCR0, SCR1);
        } else {
            a.mov32_rr(SCR1, SCR0);
            a.and32_ri(SCR1, SV_TAG_MASK);
            a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
            a.jcc(Cc::Ne, fallback);
            unpack::smi(&mut a);
        }
        // @ref LLP 0032.002#2.3 — a polymorphic link often ends in null.
        // Retain full unpacking for other values in the far section.
        let cold = records || poly && object && a.buf.active == super::Section::Hot
            && std::env::var_os("IBEX_JIT_NO_POLY_NULL").is_none();
        if cold {
            a.buf.set_section(super::Section::Far);
        } else {
            a.jmp(done);
        }
        a.buf.bind(fallback);
        if nullish || cold {
            let other = a.buf.new_label();
            a.cmp32_ri(SCR0, ibex_value::SmallValue::NULL.0 as i32);
            a.jcc(Cc::Ne, other);
            a.mov_ri64(SCR0, VAL_ETAG_NULL);
            a.jmp(done);
            a.buf.bind(other);
        }
        // The integer probe left the tag in SCR1. Zero identifies an
        // object even for fields without a nearby receiver guard.
        if second_tag {
            let other = a.buf.new_label();
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::Ne, other);
            a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            a.or_rr(SCR0, SCR1);
            a.jmp(done);
            a.buf.bind(other);
        }
        self.emit_unpack_sv_scr0();
        if cold {
            X64Asm::new(&mut self.buf).jmp(done);
            self.buf.set_section(super::Section::Hot);
        }
        self.buf.bind(done);
    }

    // @ref LLP 0032.003#2.2 — no GC edge for a known immediate.
    fn pack_immediate(&mut self, val: ValId) -> bool {
        use ibex_value::SmallValue;
        let crate::hir::HirOp::ConstTagged(bits) = self.hir.inst(val).op else { return false; };
        let immediate = match bits {
            VAL_ETAG_NULL => SmallValue::NULL,
            VAL_ETAG_UNDEFINED => SmallValue::UNDEFINED,
            VAL_ETAG_FALSE => SmallValue::FALSE,
            VAL_ETAG_TRUE => SmallValue::TRUE,
            _ => return false,
        };
        if std::env::var_os("IBEX_JIT_NO_NULLABLE").is_some() { return false; }
        X64Asm::new(&mut self.buf).mov_ri32(SCR0, immediate.0 as i32);
        true
    }

    pub(super) fn pack_overflow_immediate(&mut self, val: ValId) -> bool {
        cfg!(feature = "jit")
            && matches!(self.hir.inst(val).op, crate::hir::HirOp::ConstTagged(_))
            && std::env::var_os("IBEX_JIT_NO_OVERFLOW_IMMEDIATE").is_none()
            && self.pack_immediate(val)
    }

    // Return true when the packed value can still refer to the heap.
    pub(super) fn pack_slot_value(&mut self, val: ValId, slow: super::Label) -> bool {
        if self.pack_immediate(val) {
            return false;
        }
        // @ref LLP 0032.001#2.3 — the boxed operand is the live LIR input.
        // Its integer producer may have been overwritten by now.
        self.load_gp(SCR0, val);
        if matches!(self.hir.inst(val).op, crate::hir::HirOp::BoxF64(_)) {
            let mut a = X64Asm::new(&mut self.buf);
            super::x86_64_vm_stubs::pack_number(&mut a, SCR3, slow);
            a.mov32_rr(SCR0, SCR3);
            return false;
        }
        self.pack_field(val, slow);
        true
    }

    fn pack_field(&mut self, val: ValId, slow: super::Label) {
        use crate::hir::HirOp;
        let done = self.buf.new_label();
        if (matches!(self.hir.inst(val).op, HirOp::LoadObjSlot { .. } | HirOp::CallProp { .. })
            || matches!(self.hir.inst(val).op, HirOp::EntryReg(_) | HirOp::LoadThis)
                && std::env::var_os("IBEX_JIT_NO_OBJECT_ARGS").is_none())
            && std::env::var_os("IBEX_JIT_NO_FIELD_COPY").is_none()
        {
            let other = self.buf.new_label();
            let mut a = X64Asm::new(&mut self.buf);
            super::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
            a.jcc(Cc::Ne, other);
            a.mov32_rr(SCR0, SCR0);
            a.jmp(done);
            a.buf.bind(other);
        }
        self.emit_pack_sv_scr0();
        let mut a = X64Asm::new(&mut self.buf);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, slow);
        a.buf.bind(done);
    }

    // @ref LLP 0032.003#2.2 — the receiver was guarded before binding this backing.
    pub(super) fn emit_double_storage(&mut self, dst: ValId, arr: ValId, writable: bool, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR0, arr);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov32_rr(SCR2, SCR0);
        if writable {
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
            a.test32_ri(SCR1, C_FLAG_FROZEN | C_FLAG_ARRAY_HAS_INDEX_PROPS);
            a.jcc(Cc::Ne, miss);
        }
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, miss);
        a.lea_sib(SCR0, R_CAGE, SCR1, 1, 0);
        a.mov_rm32(SCR1, SCR0, DA_OFF_LEN as i32);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::L, miss);
        self.store_gp(dst, SCR0);
    }

    pub(super) fn emit_storage_element(&mut self, arr: ValId, idx: ValId, deopt: u32, val: ValId, write: bool) {
        use super::x86_64::F_SCR0;
        let miss = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR2, arr);
        self.load_gp(SCR3, idx);
        if write { self.load_fp(F_SCR0, val); }
        let mut a = X64Asm::new(&mut self.buf);
        a.mov32_rr(SCR3, SCR3);
        a.mov_rm32(SCR0, SCR2, DA_OFF_LEN as i32);
        a.cmp32_rr(SCR3, SCR0);
        a.jcc(Cc::Ae, miss);
        if write {
            super::x86_64_mem::canonical_bits(&mut a, F_SCR0);
            a.mov_mr64_sib(SCR2, SCR3, 8, DA_OFF_DATA as i32, SCR0);
        } else {
            a.movsd_rm_sib(F_SCR0, SCR2, SCR3, 8, DA_OFF_DATA as i32);
            self.store_fp(val, F_SCR0);
        }
    }

    // @ref LLP 0032.003#2.2 — overwrite an existing writable numeric slot or replay the store.
    pub(super) fn emit_store_packed_double_elem(&mut self, arr: ValId, idx: ValId, val: ValId, deopt: u32) {
        use super::x86_64::F_SCR0;
        use crate::hir::Repr;
        debug_assert_eq!(self.hir.val_ty(idx).repr, Repr::I32);
        debug_assert_eq!(self.hir.val_ty(val).repr, Repr::F64);
        if let crate::hir::HirOp::GuardDoubleStorage { writable, .. } = self.hir.inst(arr).op {
            assert!(writable);
            return self.emit_storage_element(arr, idx, deopt, val, true);
        }
        let miss = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR0, arr);
        self.load_gp(SCR3, idx);
        self.load_fp(F_SCR0, val);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov32_rr(SCR2, SCR0);
        a.mov32_rr(SCR3, SCR3);
        // GuardPackedDoubleArr checks the receiver. Recheck the live flags for writes.
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.test32_ri(SCR1, C_FLAG_FROZEN | C_FLAG_ARRAY_HAS_INDEX_PROPS);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR1, 1, DA_OFF_LEN as i32);
        a.cmp32_rr(SCR3, SCR0);
        a.jcc(Cc::Ae, miss);
        a.lea_sib(SCR2, R_CAGE, SCR1, 1, DA_OFF_DATA as i32);
        super::x86_64_mem::canonical_bits(&mut a, F_SCR0);
        a.mov_mr64_sib(SCR2, SCR3, 8, 0, SCR0);
    }

    // @ref LLP 0032.003#2.2 — integer element reads and their offsets
    // need a signed range check but no floating-point round trip.
    pub(super) fn emit_index(&mut self, dst: ValId, val: ValId, deopt: u32) {
        use super::x86_64::F_SCR0;
        let miss = self.alloc_deopt_stub(deopt);
        if integral(self.hir, val, 2) {
            self.load_fp(F_SCR0, val);
            let mut a = X64Asm::new(&mut self.buf);
            a.cvttsd2si_r64(SCR0, F_SCR0);
            a.movsxd_r64_r32(SCR1, SCR0);
            a.cmp_rr(SCR1, SCR0);
            a.jcc(Cc::Ne, miss);
        } else {
            self.guard_exact_i32(val, SCR0, miss);
        }
        X64Asm::new(&mut self.buf).mov32_rr(SCR0, SCR0);
        self.store_gp(dst, SCR0);
    }

    // SCR0 enters as the tagged receiver and returns the packed slot or
    // slot base. Both SSA and captured identity tests guard inline capacity.
    pub(super) fn read_inline_slots(
        a: &mut X64Asm<'_>,
        slots: crate::hir::InlineSlots,
        last: Option<u16>,
        known: bool,
        miss: super::Label,
    ) {
        // @ref LLP 0032.002#2.3 — keep all tag bits and compare
        // the low byte of the header without destroying its capacity.
        if !known {
            super::x86_64_call::check_tag(a, VAL_PTAG_OBJECT);
            a.jcc(Cc::Ne, miss);
        }
        a.mov32_rr(SCR2, SCR0);
        a.lea_sib(SCR2, R_CAGE, SCR2, 1, 0);
        a.mov_rm32(SCR1, SCR2, 0);
        a.mov_rm32(SCR3, SCR2, 4);
        a.cmp8_ri(SCR1, CELL_OBJECT);
        a.jcc(Cc::Ne, miss);
        if let Some(span) = last
            && common::guard(a, slots.entries(), span, miss)
        {
            return;
        }
        if let [first, second] = slots.entries()
            && common::indexed_read(a, [*first, *second], last, miss)
        {
            return;
        }
        a.shr32_imm(SCR1, 16);
        // Numeric consumers need the slot base, while other reads return a
        // tagged value. Both paths check the actual inline capacity.
        let done = a.buf.new_label();
        let entries = slots.entries();
        for (i, &(shape, offset)) in entries.iter().enumerate() {
            let next = if i + 1 == entries.len() {
                miss
            } else {
                a.buf.new_label()
            };
            a.cmp32_ri(SCR3, shape as i32);
            a.jcc(Cc::Ne, next);
            a.cmp32_ri(SCR1, i32::from(last.unwrap_or(0)) + i32::from(offset) + 1);
            a.jcc(Cc::B, miss);
            let disp = OBJ_OFF_SLOTS as i32 + i32::from(offset) * 4;
            if last.is_some() {
                a.lea(SCR0, SCR2, disp);
            } else {
                a.mov_rm32(SCR0, SCR2, disp);
            }
            if i + 1 < entries.len() {
                a.jmp(done);
                a.buf.bind(next);
            }
        }
        if entries.is_empty() {
            a.jmp(miss);
        }
        a.buf.bind(done);
    }

    pub(super) fn emit_inline_slots(
        &mut self,
        dst: ValId,
        val: ValId,
        slots: crate::hir::InlineSlots,
        last: Option<u16>,
        deopt: u32,
    ) {
        use crate::hir::{HirOp, ValueType};
        let miss = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR0, val);
        let known = matches!(self.hir.inst(val).op, HirOp::LoadArrayRef { .. })
            && self.hir.val_ty(val) == ValueType::TAGGED_OBJECT;
        self.read_argument_slots(val, slots, last, known, miss);
        let mut a = X64Asm::new(&mut self.buf);
        if last == Some(0) && self.boxes_first && self.hir.blocks.len() > 2 {
            common::prefetch_links(&mut a, self.hir, val, slots);
        }
        if last.is_none() {
            self.unpack_field(dst);
        }
        self.store_gp(dst, SCR0);
    }

    // Validate SCR0 as a packed or holey value array. Return length in SCR0
    // and the untagged cage offset in SCR2, preserving the index in SCR3.
    pub(super) fn guard_ref_array(a: &mut X64Asm<'_>, miss: super::Label) {
        use ibex_heap::ElementsKind;
        a.mov_ri64(SCR1, VAL_PTAG_MASK);
        a.and_rr(SCR1, SCR0);
        a.mov_ri64(SCR2, VAL_PTAG_OBJECT);
        a.cmp_rr(SCR1, SCR2);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR2, SCR0);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.mov32_rr(SCR0, SCR1);
        a.and32_ri(SCR0, 0xff | C_FLAG_ARRAY_HAS_INDEX_PROPS);
        a.cmp32_ri(SCR0, i32::from(CELL_ARRAY));
        a.jcc(Cc::Ne, miss);
        a.shr32_imm(SCR1, 16);
        a.cmp32_ri(SCR1, ElementsKind::PackedValues as i32);
        a.jcc(Cc::B, miss);
        a.cmp32_ri(SCR1, ElementsKind::HoleyValues as i32);
        a.jcc(Cc::A, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4);
    }

    pub(super) fn emit_guard_ref_storage(&mut self, dst: ValId, obj: ValId, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR0, obj);
        let mut a = X64Asm::new(&mut self.buf);
        Self::guard_ref_array(&mut a, miss);
        a.cmp32_ri(SCR0, i32::MAX - 64);
        a.jcc(Cc::A, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, miss);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR1, 1, SVA_OFF_LEN as i32);
        a.cmp32_rr(SCR2, SCR0);
        a.jcc(Cc::Ne, miss);
        a.lea_sib(SCR0, R_CAGE, SCR1, 1, 0);
        self.store_gp(dst, SCR0);
    }
}

impl X64Emitter<'_> {
    // @ref LLP 0032.001#2.3 — specialize only exact numeric array indices
    pub(super) fn literal_array_index(&self, obj: ValId, key: ValId, val: ValId) -> Option<i32> {
        use crate::hir::HirOp;
        if !matches!(self.hir.inst(obj).op, HirOp::AllocArrBuf { .. })
            || !matches!(self.hir.inst(val).op, HirOp::BoxF64(_))
        {
            return None;
        }
        let HirOp::BoxF64(number) = self.hir.inst(key).op else {
            return None;
        };
        let HirOp::ConstF64(bits) = self.hir.inst(number).op else {
            return None;
        };
        let index = f64::from_bits(bits);
        (index == f64::from(index as u16)).then_some(index as i32)
    }

    pub(super) fn emit_numeric_array_store(
        &mut self,
        obj: ValId,
        index: i32,
        val: ValId,
        slow: super::Label,
    ) {
        // Allocation proves the receiver is an array. Recheck its current
        // representation in case it has escaped or changed since allocation.
        self.load_gp(SCR0, obj);
        self.load_gp(SCR3, val);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov32_rr(SCR2, SCR0);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.and32_ri(
            SCR1,
            0xffff_00ff | C_FLAG_FROZEN | C_FLAG_ARRAY_HAS_INDEX_PROPS,
        );
        a.cmp32_ri(SCR1, CELL_ARRAY as i32);
        a.jcc(Cc::Ne, slow);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4);
        a.cmp32_ri(SCR0, index);
        a.jcc(Cc::Be, slow);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, slow);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR1, 1, DA_OFF_LEN as i32);
        a.cmp32_ri(SCR0, index);
        a.jcc(Cc::Be, slow);
        a.mov_mr64_sib(R_CAGE, SCR1, 1, DA_OFF_DATA as i32 + index * 8, SCR3);
    }
}

impl X64Emitter<'_> {
    // @ref LLP 0032.001#2.3 — coalesce adjacent literal writes. The first
    // element must be a string at run time. A repeated value and up to two
    // captured small integers can share its array and nursery checks.
    pub(super) fn emit_literal_pushes(&mut self, ids: &[crate::hir::InstId]) -> Option<usize> {
        use super::x86_64::OFF_TMP_OUT;
        use crate::arch::x86_64_enc::Gpr;
        use crate::hir::HirOp;
        use crate::lir::Loc;

        let at = |i: usize| {
            let op = &self.hir.insts[ids.get(i)?.0 as usize];
            (!op.dead).then_some(op)
        };
        let HirOp::ArrayPush {
            arr, val: first, ..
        } = at(0)?.op
        else {
            return None;
        };
        let HirOp::AllocArr { cap, .. } = self.hir.inst(arr).op else {
            return None;
        };
        if !(2..=8).contains(&cap)
            || !matches!(
                self.hir.inst(first).op,
                HirOp::LoadStr(_) | HirOp::Call { .. } | HirOp::CallProp { .. }
            )
            || std::env::var_os("IBEX_JIT_NO_LITERAL_PUSHES").is_some()
        {
            return None;
        }
        let mut copies = 1;
        if let Some(push) = at(1)
            && matches!(push.op, HirOp::ArrayPush { arr: a, val: v, .. } if a == arr && v == first)
        {
            copies += 1;
        }
        let mut n = copies;
        let mut uvs = [0; 2];
        let mut count = 0;
        while count < uvs.len() {
            let Some(load) = at(n) else { break };
            let HirOp::LoadCell(cell) = load.op else {
                break;
            };
            let Loc::RematUpval(uv) = self.lir.val_loc[cell.0 as usize] else {
                break;
            };
            let Some(push) = at(n + 1) else { break };
            let HirOp::ArrayPush { arr: a, val, deopt } = push.op else {
                break;
            };
            if a != arr || val != load.val {
                break;
            }
            // A fast hit skips the load's tagged result. Its push and that
            // push's own exit map must account for every use.
            let uses = self.hir.deopts[deopt as usize]
                .reg_map
                .iter()
                .filter(|&&(_, v)| v == val)
                .count();
            if self.val_inst_deopt_uses[val.0 as usize] != 1 + uses as u32
                || self.val_term_uses[val.0 as usize] != 0
            {
                break;
            }
            uvs[count] = uv;
            count += 1;
            n += 2;
        }
        // Predict a literal's first string or its last elements. Verify the
        // live lengths even if a callback or collection separated pushes.
        let start = match (copies, count, &self.hir.inst(first).op) {
            (1, 0, HirOp::LoadStr(_)) => 0,
            (1, 0, _) if cap != 2 => return None,
            _ => usize::from(cap).checked_sub(count + copies)?,
        };
        let miss = self.buf.new_label();
        let done = self.buf.new_label();
        self.load_gp(SCR2, arr);
        self.load_gp(Gpr::Rdi, first);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_ri64(SCR1, VAL_PTAG_MASK);
        a.mov_rr(SCR0, Gpr::Rdi);
        a.and_rr(SCR0, SCR1);
        a.mov_ri64(SCR1, VAL_PTAG_STRING);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::Ne, miss);
        a.or32_ri(Gpr::Rdi, SV_TAG_STRING);
        Self::guard_literal_storage(&mut a, cap, start, miss);
        for (i, &uv) in uvs[..count].iter().enumerate() {
            Self::load_captured_integer(&mut a, uv, miss);
            if i + 1 < count {
                a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT, SCR0);
            }
        }
        // No safepoint or further failure between the first store and
        // publishing the initialized and logical lengths.
        for i in start..start + copies {
            a.mov_mr32(SCR3, (SVA_OFF_DATA + i * 4) as i32, Gpr::Rdi);
        }
        if count > 0 {
            a.mov_mr32(SCR3, (SVA_OFF_DATA + (cap as usize - 1) * 4) as i32, SCR0);
        }
        if count == 2 {
            a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT);
            a.mov_mr32(SCR3, (SVA_OFF_DATA + (cap as usize - 2) * 4) as i32, SCR0);
        }
        a.mov_ri32(SCR0, (start + copies + count) as i32);
        a.mov_mr32(SCR3, SVA_OFF_LEN as i32, SCR0);
        a.mov_mr32(SCR2, 4, SCR0);
        // On any miss every operand is still live at its original location.
        // Replay the original order, including each push's exceptional exit.
        a.buf.set_section(super::Section::Far);
        a.buf.bind(miss);
        for id in &ids[..n] {
            let inst = &self.hir.insts[id.0 as usize];
            match inst.op {
                HirOp::ArrayPush { arr, val, deopt } => {
                    let fail = if self.hir.has_exc_handlers {
                        self.alloc_throw_stub(deopt)
                    } else {
                        self.alloc_deopt_stub(deopt)
                    };
                    let next = self.buf.new_label();
                    self.load_gp(SCR0, arr);
                    self.load_gp(SCR2, val);
                    self.emit_cold_array_push(fail, next);
                    self.buf.bind(next);
                }
                HirOp::LoadCell(cell) => self.emit_load_cell(inst.val, cell),
                _ => unreachable!(),
            }
        }
        X64Asm::new(&mut self.buf).jmp(done);
        self.buf.set_section(super::Section::Hot);
        self.buf.bind(done);
        Some(n)
    }

    // SCR2 enters with an AllocArr result. Return the array address in SCR2
    // and its packed backing address in SCR3. Preserve the value in RDI.
    fn guard_literal_storage(a: &mut X64Asm<'_>, cap: u16, start: usize, miss: super::Label) {
        use super::x86_64::R_VM;
        a.mov32_rr(SCR2, SCR2);
        a.lea_sib(SCR2, R_CAGE, SCR2, 1, 0);
        a.mov_rm32(SCR0, SCR2, 0);
        a.and32_ri(
            SCR0,
            0xffff00ff | C_FLAG_FROZEN | C_FLAG_ARRAY_HAS_INDEX_PROPS,
        );
        a.cmp32_ri(
            SCR0,
            CELL_ARRAY as i32 | ((ibex_heap::ElementsKind::PackedValues as i32) << 16),
        );
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR0, SCR2, ARR_OFF_PROPS as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR0, SCR2, 4);
        a.cmp32_ri(SCR0, start as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR3, SCR2, ARR_OFF_STORAGE as i32);
        a.test32_rr(SCR3, SCR3);
        a.jcc(Cc::E, miss);
        a.mov32_rr(SCR0, SCR3);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
        a.sub32_rr(SCR0, SCR1);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_SIZE as i32);
        a.cmp32_rr(SCR0, SCR1);
        a.jcc(Cc::Ae, miss);
        a.lea_sib(SCR3, R_CAGE, SCR3, 1, 0);
        a.mov_rm32(SCR0, SCR3, 4);
        a.cmp32_ri(SCR0, cap as i32);
        a.jcc(Cc::B, miss);
        a.mov_rm32(SCR0, SCR3, SVA_OFF_LEN as i32);
        a.cmp32_ri(SCR0, start as i32);
        a.jcc(Cc::Ne, miss);
    }

    // Read the current compressed integer into SCR0 without calling UnpackSv.
    pub(super) fn load_captured_integer(a: &mut X64Asm<'_>, uv: u8, miss: super::Label) {
        use super::x86_64::R_FP;
        a.mov_rm32(SCR0, R_FP, FP_OFF_CLOSURE as i32);
        a.mov_rm32_sib(
            SCR0,
            R_CAGE,
            SCR0,
            1,
            (CL_OFF_UPVALS + usize::from(uv) * 4) as i32,
        );
        a.mov32_rr(SCR1, SCR0);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_CELL as i32);
        a.jcc(Cc::Ne, miss);
        a.and32_ri(SCR0, !SV_TAG_MASK);
        a.jcc(Cc::E, miss);
        a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.cmp32_ri(SCR1, CELL_UPVAL_CELL as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, UPVAL_OFF_VALUE as i32);
        a.mov32_rr(SCR1, SCR0);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
        a.jcc(Cc::Ne, miss);
    }
}

impl X64Emitter<'_> {
    // @ref LLP 0032.001#2.1 — prefer packed values when collecting indexed receivers
    // An indexed read followed by a push of its receiver suggests object
    // elements. This hint changes only initial storage, never the push guards.
    pub(super) fn prefer_values(&self, arr: ValId) -> bool {
        use crate::hir::HirOp;
        let start = self.hir.inst(arr).id.0 as usize + 1;
        self.hir.insts[start..].windows(2).take(32).any(|p| matches!(
            (&p[0].op, &p[1].op),
            (HirOp::GetByVal { obj, .. }, HirOp::ArrayPushRet { arr: a, val, .. })
                if *a == arr && obj == val
        )) && std::env::var_os("IBEX_JIT_NO_VALUE_STORAGE").is_none()
    }

    pub(super) fn try_empty_value_array(
        a: &mut X64Asm<'_>,
        miss: super::Label,
        done: super::Label,
    ) {
        let copy = a.buf.new_label();
        a.mov_rm32(SCR0, SCR2, ATMPL_OFF_ELEM_COUNT as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::Ne, copy);
        // Eight 32-bit slots fit in the footprint of four doubles.
        super::x86_64_alloc::allocate_array(a, 8, true, miss);
        a.jmp(done);
        a.buf.bind(copy);
    }
}

impl X64Emitter<'_> {
    // @ref LLP 0032.003#2.2 — compare the bits to exclude negative zero.
    pub(super) fn check_exact_int(a: &mut X64Asm<'_>, miss: super::Label, max: Option<i32>) {
        use super::x86_64::{F_SCR0, F_SCR1};
        a.cvttsd2si_r64(SCR0, F_SCR0);
        a.cvtsi2sd_r32(F_SCR1, SCR0);
        a.movq_gpr_xmm(SCR1, F_SCR1);
        a.movq_gpr_xmm(SCR2, F_SCR0);
        a.cmp_rr(SCR1, SCR2);
        a.jcc(Cc::Ne, miss);
        if let Some(max) = max {
            a.cmp32_ri(SCR0, max);
            a.jcc(Cc::A, miss);
        } else {
            a.cmp32_ri(SCR0, i32::MAX);
            a.jcc(Cc::E, miss); // Leave room for a preincrement before the first load.
        }
    }

    pub(super) fn emit_exact_int(&mut self, dst: ValId, val: ValId, deopt: u32, max: Option<i32>) {
        let miss = self.alloc_deopt_stub(deopt);
        self.load_fp(super::x86_64::F_SCR0, val);
        let mut a = X64Asm::new(&mut self.buf);
        Self::check_exact_int(&mut a, miss, max);
        a.mov32_rr(SCR0, SCR0);
        self.store_gp(dst, SCR0);
    }

    // @ref LLP 0032.003#2.2 — bit zero of the backing address selects value storage.
    pub(super) fn emit_numeric_storage(&mut self, dst: ValId, arr: ValId, writable: bool, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        self.guard_numeric_storage(arr, writable, miss);
        self.store_gp(dst, SCR0);
    }

    pub(super) fn guard_numeric_storage(&mut self, arr: ValId, writable: bool, miss: super::Label) {
        self.load_gp(SCR0, arr);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_ri64(SCR1, VAL_PTAG_MASK);
        a.and_rr(SCR1, SCR0);
        a.mov_ri64(SCR2, VAL_PTAG_OBJECT);
        a.cmp_rr(SCR1, SCR2);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR2, SCR0);
        self.numeric_storage_in_rdx(writable, miss);
    }

    fn check_numeric_backing(&mut self, writable: bool, tagged: bool, direct: bool, miss: super::Label) {
        use ibex_heap::ElementsKind;
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.mov32_rr(SCR0, SCR1);
        let mask = if writable { C_FLAG_FROZEN } else { 0 };
        a.and32_ri(SCR0, 0xff | C_FLAG_ARRAY_HAS_INDEX_PROPS | mask);
        a.cmp32_ri(SCR0, i32::from(CELL_ARRAY));
        a.jcc(Cc::Ne, miss);
        a.shr32_imm(SCR1, 16);
        if tagged {
            const { assert!(ElementsKind::PackedValues as u16 == 1 && ElementsKind::HoleyValues as u16 == 2); }
            a.sub_ri32(SCR1, 1);
            a.cmp32_ri(SCR1, 1);
        } else {
            a.cmp32_ri(SCR1, ElementsKind::HoleyValues as i32);
        }
        a.jcc(Cc::A, miss);
        a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32);
        a.test32_rr(SCR3, SCR3);
        a.jcc(Cc::E, miss);
        if !direct {
            a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, 4);
        }
        const { assert!(DA_OFF_LEN == SVA_OFF_LEN); }
        a.mov_rm32_sib(SCR0, R_CAGE, SCR3, 1, DA_OFF_LEN as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::L, miss); // Leave room for an in-bounds index plus one.
        if direct {
            a.cmp_rm_sib(false, SCR0, R_CAGE, SCR2, 4);
        } else {
            a.cmp32_rr(SCR0, SCR2);
        }
        a.jcc(Cc::A, miss);
    }

    // @ref LLP 0032.003#2.2 — immediate reads can consume the checked
    // length (RAX) and backing (RSI) directly. R11 distinguishes storage
    // kinds unless the caller has already required tagged elements.
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(super) fn indexed_storage(&mut self, writable: bool, tagged: bool, miss: super::Label) {
        self.check_numeric_backing(writable, tagged, true, miss);
        X64Asm::new(&mut self.buf).lea_sib(SCR3, R_CAGE, SCR3, 1, 0);
    }

    // RDX holds a verified object offset. Return the checked backing in RAX.
    pub(super) fn numeric_storage_in_rdx(&mut self, writable: bool, miss: super::Label) {
        self.check_numeric_backing(writable, false, false, miss);
        let mut a = X64Asm::new(&mut self.buf);
        a.lea_sib(SCR0, R_CAGE, SCR3, 1, 0);
        let done = a.buf.new_label();
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, done);
        a.add_ri32(SCR0, 1);
        a.buf.bind(done);
    }

    pub(super) fn emit_numeric_element(&mut self, value: ValId, arr: ValId, idx: ValId, deopt: u32, write: bool) {
        use super::x86_64::F_SCR0;
        let miss = self.alloc_deopt_stub(deopt);
        let integer = !write && self.hir.val_ty(value).repr == crate::hir::Repr::I32;
        self.load_gp(SCR2, arr);
        self.load_gp(SCR3, idx);
        if write {
            debug_assert!(matches!(self.hir.inst(arr).op,
                crate::hir::HirOp::GuardNumericStorage { writable: true, .. }));
            self.load_gp(SCR0, value);
        }
        let mut a = X64Asm::new(&mut self.buf);
        a.mov32_rr(SCR3, SCR3);
        let double = a.buf.new_label();
        let done = a.buf.new_label();
        a.test32_ri(SCR2, 1);
        a.jcc(Cc::E, double);
        let disp = SVA_OFF_DATA as i32 - 1;
        a.mov_rm32(SCR1, SCR2, SVA_OFF_LEN as i32 - 1);
        a.cmp32_rr(SCR3, SCR1);
        a.jcc(Cc::Ae, miss);
        if write {
            // The same element was just loaded as an SMI. Reject overflow
            // before encoding the replacement, which also needs no barrier.
            a.lea(SCR1, SCR0, -ibex_value::SMI_MIN);
            a.cmp32_ri(SCR1, ibex_value::SMI_MAX - ibex_value::SMI_MIN);
            a.jcc(Cc::A, miss);
            a.shl32_imm(SCR0, 3);
            a.or32_ri(SCR0, SV_TAG_SMI);
            a.mov_mr32_sib(SCR2, SCR3, 4, disp, SCR0);
        } else {
            a.mov_rm32_sib(SCR0, SCR2, SCR3, 4, disp);
            a.mov32_rr(SCR1, SCR0);
            a.and32_ri(SCR1, SV_TAG_MASK);
            a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
            a.jcc(Cc::Ne, miss);
            a.sar32_imm(SCR0, 3);
            if integer {
                a.test32_rr(SCR0, SCR0);
                a.jcc(Cc::L, miss);
            } else {
                a.cvtsi2sd_r32(F_SCR0, SCR0);
            }
        }
        a.jmp(done);
        a.buf.bind(double);
        a.mov_rm32(SCR1, SCR2, DA_OFF_LEN as i32);
        a.cmp32_rr(SCR3, SCR1);
        a.jcc(Cc::Ae, miss);
        if write {
            a.cvtsi2sd_r32(F_SCR0, SCR0);
            a.movq_gpr_xmm(SCR0, F_SCR0);
            a.mov_mr64_sib(SCR2, SCR3, 8, DA_OFF_DATA as i32, SCR0);
        } else {
            a.movsd_rm_sib(F_SCR0, SCR2, SCR3, 8, DA_OFF_DATA as i32);
            if integer {
                Self::check_exact_int(&mut a, miss, Some(ibex_value::SMI_MAX));
            }
        }
        a.buf.bind(done);
        if integer {
            self.store_gp(value, SCR0);
        } else if !write {
            self.store_fp(value, F_SCR0);
        }
    }
}

impl X64Emitter<'_> {
    fn load_field_bits(&mut self, obj: ValId, slot: u16, overflow: Option<super::Label>) {
        self.load_gp(SCR0, obj);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov32_rr(SCR0, SCR0);
        let offset = if let Some(miss) = overflow {
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_OVERFLOW as i32);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, SVA_OFF_LEN as i32);
            a.cmp32_ri(SCR1, i32::from(slot));
            a.jcc(Cc::Be, miss);
            SVA_OFF_DATA
        } else {
            OBJ_OFF_SLOTS
        };
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset as i32 + i32::from(slot) * 4);
    }

    pub(super) fn emit_integer_field(&mut self, dst: ValId, obj: ValId, slot: u16, overflow: bool, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        self.load_field_bits(obj, slot, overflow.then_some(miss));
        self.unpack_integer(dst, miss);
    }
    fn unpack_integer(&mut self, dst: ValId, miss: super::Label) {
        let mut a = X64Asm::new(&mut self.buf);
        let ty = self.hir.val_ty(dst);
        // @ref LLP 0032.003#2.2 — tag and unsigned power-of-two range in one test.
        let masked = ty.i32_min == 0 && ty.i32_max <= ibex_value::SMI_MAX
            && ((ty.i32_max as u32) + 1).is_power_of_two();
        a.mov32_rr(SCR1, SCR0);
        a.and32_ri(SCR1, if masked { !((ty.i32_max as u32) << 3) } else { SV_TAG_MASK });
        a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
        a.jcc(Cc::Ne, miss);
        a.sar32_imm(SCR0, 3);
        if !masked && ty.i32_max < (1 << 28) - 1 {
            a.cmp32_ri(SCR0, ty.i32_max);
            a.jcc(Cc::G, miss);
        }
        if !masked && ty.i32_min > -(1 << 28) {
            a.cmp32_ri(SCR0, ty.i32_min);
            a.jcc(Cc::L, miss);
        }
        self.store_gp(dst, SCR0);
    }

    pub(super) fn emit_store_integer_field(&mut self, obj: ValId, slot: u16, val: ValId, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR0, obj);
        self.load_gp(SCR1, val);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov32_rr(SCR0, SCR0);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, 0);
        a.test32_ri(SCR2, C_FLAG_FROZEN);
        a.jcc(Cc::Ne, miss);
        a.shl32_imm(SCR1, 3);
        a.or32_ri(SCR1, SV_TAG_SMI);
        a.mov_mr32_sib(R_CAGE, SCR0, 1, OBJ_OFF_SLOTS as i32 + i32::from(slot) * 4, SCR1);
    }
}

// @ref LLP 0032.003#2.2 — shorten a carried arithmetic chain for unit scales.
// Only test scales passed as parameters. Require at least one preceding FP
// operation so that a signaling NaN cannot survive the omitted multiply.
pub(super) fn unit_scale(hir: &crate::hir::HirFunction, mut acc: ValId, scale: ValId) -> bool {
    use crate::hir::HirOp::*;
    let GuardNum { val, .. } = hir.inst(scale).op else { return false };
    if !matches!(hir.inst(val).op, EntryReg(_)) { return false; }
    for _ in 0..6 {
        let F64Bin { a, .. } = hir.inst(acc).op else { return false };
        if matches!(hir.inst(a).op, BlockParam { .. }) {
            return std::env::var_os("IBEX_JIT_NO_UNIT_SCALE").is_none();
        }
        acc = a;
    }
    false
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn scaled_recurrence_preserves_aliases_zero_nan_and_fuel() {
    use crate::hir::{HirOp, NumBinOp};
    let src = r#"
        function sweep(out, src, base,n,a,b) {
            for(let j=1;j<=1;j++) {
                let i=j*base, prev=out[i];
                ++i;
                for(let k=1;k<=n;k++)
                    prev=out[i]=(src[i]+a*(prev+out[++i]))*b;
            }
        }
        let x=[0.25,1.25,2.25,3.25,4.25,5.25,6.25,7.25,8.25,9.25,10.25];
        let y=x.slice();
        for(let r=0;r<40;r++) sweep(x,y,0,9,1,0.25);
        sweep(x,x,0,9,0.75,0.5);
        sweep(x,x,1,5.5,1,0.25);
        sweep(x,y,0,0,1,0.5);
        let z=[-0,-0,-0,-0,-0,-0,-0,-0,-0,-0,-0];
        sweep(z,z,0,9,1,1);
        let sign=1/z[3]===-Infinity;
        sweep(z,z,0,9,NaN,1);
        globalThis.result=sign && Number.isNaN(z[3]) ? x[1]+x[6]+x[9] : -1;
    "#;
    crate::slots::check_storage_case(src, 13.089534874384142, |h| {
        h.insts.iter().any(|i| !i.dead && matches!(i.op,
            HirOp::F64Bin { op: NumBinOp::Mul, a, b }
                if unit_scale(h, b, a) || unit_scale(h, a, b)))
    });
}

impl X64Emitter<'_> {
    // @ref LLP 0032.001#2.1 — integer immediate instructions also work with spills.
    pub(super) fn emit_i32_imm(&mut self, dst: ValId, input: ValId, op: crate::hir::IntBinOp, imm: i32) {
        use super::x86_64::ALLOC_GP;
        use crate::hir::IntBinOp::*;
        use crate::lir::Loc;
        let src = if let Loc::GpReg(r) = self.lir.val_loc[input.0 as usize] {
            ALLOC_GP[r as usize]
        } else {
            self.load_gp(SCR0, input);
            SCR0
        };
        let out = if let Loc::GpReg(r) = self.lir.val_loc[dst.0 as usize] {
            ALLOC_GP[r as usize]
        } else { SCR0 };
        let mut a = X64Asm::new(&mut self.buf);
        match op {
            Add | Sub => {
                a.lea(out, src, if op == Add { imm } else { imm.wrapping_neg() });
                a.mov32_rr(out, out);
            }
            Mul => a.imul32_rri(out, src, imm as u32),
            _ => {
                let count = (imm & 31) as u8;
                if out != src || count == 0 { a.mov32_rr(out, src); }
                match op {
                    BitAnd => a.and32_ri(out, imm as u32),
                    BitOr => a.or32_ri(out, imm as u32),
                    Shl => a.shl32_imm(out, count),
                    Shr => a.sar32_imm(out, count),
                    UShr => a.shr32_imm(out, count),
                    _ => unreachable!(),
                }
            }
        }
        if out == SCR0 { self.store_gp(dst, SCR0); }
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn polymorphic_fields_keep_their_dynamic_tags() {
    let src = r#"
        function count(rows) {
            let n=0;
            for(let i=0; i<rows.length; i++) if(rows[i].item) n++;
            return n;
        }
        const rows=[{item:{}},{x:1,item:[]},{item:null},{x:1,item:0}];
        let n=0;
        for(let i=0; i<32; i++) n+=count(rows);
        for(const x of [undefined,0,-0,NaN,false,true,1,1.5,"","hi",Symbol("s"),{}]){
            rows[1].item=x;
            n+=count(rows);
        }
        globalThis.result=n;
    "#;
    crate::slots::check_storage_case(src, 82.0, |hir| {
        hir.insts.iter().any(|i| {
            !i.dead && matches!(i.op, crate::hir::HirOp::LoadObjSlotPoly { .. })
        })
    });
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn nullable_fields_preserve_values_and_frozen_store_replay() {
    let src = r#"
        function clear(items) {
            "use strict";
            let sum=0;
            for (let i=0; i<items.length; ++i) {
                const item=items[i];
                if (item.next != null) sum++;
                item.next=null;
                item.flag=false;
            }
            return sum;
        }
        let total=0;
        const row={next:null,flag:true}, rows=[row];
        for(let i=0; i<48; i++) {
            row.next = i%2 ? {} : null;
            total+=clear(rows);
            if(row.next!==null || row.flag!==false) throw i;
        }
        for(const v of [undefined,0,-0,NaN,false,true,1,1.5,"","hi",Symbol("s"),{}]){
            row.next=v;
            total+=clear(rows);
        }
        row.next=7;
        Object.freeze(row);
        try {clear(rows);} catch(e) {total+=row.next;}
        globalThis.result=total;
    "#;
    crate::slots::check_storage_case(src, 42.0, |hir| {
        use crate::hir::HirOp::*;
        let ops = || hir.insts.iter().filter(|i| !i.dead).map(|i| &i.op);
        ops().any(|op| matches!(op, TaggedIsNullish(v) if matches!(hir.inst(*v).op, LoadObjSlot { .. })))
            && ops().any(|op| matches!(op, StoreObjSlot { val, .. }
                if matches!(hir.inst(*val).op, ConstTagged(VAL_ETAG_NULL))))
    });
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn packed_transfers_keep_dynamic_tags_and_distinct_number_boxes() {
    let source = r#"
        function transfer(dst, src, value, i) {
            const n = dst.tick + i;
            dst.value = value;
            dst.link = src.link;
            return n * 2;
        }
        const src = {link:0}, dst = {tick:5, value:null, link:0};
        const token = Symbol("id");
        const tags = [true, undefined, "s", 73n, null, {}, token, -0, 3.25, NaN, 7];
        let count = 0;
        for(let i=0; i<88; i++) {
            const value=tags[i%tags.length];
            src.link=value;
            const score=transfer(dst,src,value,i);
            src.link=4.25;
            if (score===2*(5+i) && Object.is(value,dst.value) && Object.is(value,dst.link)) count++;
        }
        globalThis.result=count;
    "#;
    crate::slots::check_storage_case(source, 88.0, |h| {
        use crate::hir::HirOp::*;
        h.insts.iter().any(|i| !i.dead && matches!(i.op,
            StoreObjSlot { val, .. } if matches!(h.inst(val).op, LoadObjSlot { .. })))
    });
}

impl X64Emitter<'_> {
    // @ref LLP 0032.002#2.3 — preserve the receiver in SCR0 until the
    // shape, capacity and loaded object tag have all been checked.
    pub(super) fn cached_own_read(&mut self, dst: ValId, miss: super::Label, done: super::Label) -> bool {
        let Some(&(_, slots)) = self.hir.soft_reads.iter().find(|&&(v, _)| v == dst) else { return false };
        if std::env::var_os("IBEX_JIT_NO_SOFT_READ").is_some() {
            return false;
        }
        let Some((&(last, slot), rest)) = slots.entries().split_last() else { return false };
        const {
            assert!(SV_TAG_OBJECT == 0 && SV_EMPTY_BITS & SV_TAG_MASK != 0);
        }
        let mut a = X64Asm::new(&mut self.buf);
        super::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR2, SCR0);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.cmp8_ri(SCR1, CELL_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.cmp32_ri(SCR1, (i32::from(slot) + 1) << 16);
        a.jcc(Cc::B, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 4);
        let hit = a.buf.new_label();
        for &(shape, _) in rest {
            a.cmp32_ri(SCR1, shape as i32);
            a.jcc(Cc::E, hit);
        }
        a.cmp32_ri(SCR1, last as i32);
        a.jcc(Cc::Ne, miss);
        a.buf.bind(hit);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32 + i32::from(slot) * 4);
        a.test32_ri(SCR2, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR2);
        a.jmp(done);
        true
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn recompiled_field_reads_follow_live_values_and_getters() {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_vm::{Vm, VmConfig};
    let js = r#"
        function sum(a, b) {
            const x = a.data, y = b.data;
            let total = 0;
            for (let i=0; i<4; ++i) total += x[i] * y[i];
            return total;
        }
        const a = {data:[1, 2, 3, 4]}, b = {data:[5, 6, 7, 8], extra:1};
        for (let k=0; k<40; ++k) if (sum(a, a) !== 30) throw 1;
        for (let k=0; k<40; ++k) if (sum(a, b) !== 70) throw 2;
        b.data = [4, 3, 2, 1];
        if (sum(a, b) !== 20 || sum(b, a) !== 20) throw 3;
        b.data = "1234";
        if (sum(a, b) !== 30) throw 4;
        let calls = 0;
        const x = {get data(){ ++calls; b.data = [1, 1, 1, 1]; return a.data; }};
        if (sum(x, b) !== 10 || calls !== 1) throw 5;
    "#;
    let bc = ibex_compile::compile_source(js, &Default::default()).unwrap();
    let vm = || Vm::new(VmConfig { lockdown: false, ..Default::default() }).unwrap();
    let mut reference = vm();
    reference.run_module(bc.clone()).unwrap();
    let mut candidate = vm();
    candidate.heap.gc_stress = true;
    candidate.state.gc_stress = 1;
    install_runtime_jit(&mut candidate, CompileConfig { verify_always: true, ..Default::default() }, 4);
    candidate.run_module(bc).unwrap();
    assert_eq!(candidate.fuel_spent(), reference.fuel_spent());
    assert_eq!(candidate.modules[0].jit_evictions[1], 1);
    assert!(candidate.modules[0].jit_fns[1].is_some());
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn paired_slots_check_writes_and_keep_inherited_access() {
    let source = r#"
        function replace(rows, value) {
            "use strict";
            let n = 0;
            for (let i=0; i<rows.length; ++i) {
                let r = rows[i];
                if (r.next) ++n;
                r.next = value;
            }
            return n;
        }
        const proto = {next:{}};
        const a = {next:{}, pad:1}, b = {pad:2, next:{}}, c = Object.create(proto);
        const rows = [c, a, b], old = {};
        let total=0;
        for (let k=0; k<64; ++k) {
            rows[0] = Object.create(proto);
            const x = k % 2 ? {} : old;
            total += replace(rows, x);
            if (rows[0].next !== x || a.next !== x || b.next !== x || a.pad !== 1 || b.pad !== 2) throw "field";
        }
        rows[0] = a;
        for (const x of [null, 1, "x", -0, undefined, true, old]) {
            replace(rows, x);
            if (rows[0].next !== x || a.next !== x || b.next !== x) throw "tag";
        }
        Object.freeze(b);
        const last = {};
        let caught = false;
        try { replace(rows, last); } catch (e) { caught = e instanceof TypeError; }
        if (!caught || b.next !== old || a.next !== last) throw "replay";
        globalThis.result=total;
    "#;
    crate::slots::check_storage_case(source, 192.0, |h| {
        h.inline_pairs.len() >= 2 && h.insts.iter().any(|i| !i.dead && matches!(i.op, crate::hir::HirOp::PutById { .. }))
    });
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn field_receiver_recovers_the_read_before_a_primitive_or_callable_lookup() {
    use crate::hir::HirOp::*;
    let source = r#"
        var result = 0, hits = 0;
        Object.defineProperty(Number.prototype, "x", {
            get: function() { ++hits; return this + 3; }
        });
        function read(o) {
            let total = 0;
            for (let i = 0; i < 3; i++) total += o.child.x;
            return total;
        }
        function fn() {}
        fn.x = 11;
        let o = {child: {x: 2}};
        for (let i = 0; i < 80; ++i) result += read(o);
        o.child = -2.5;
        result += read(o);
        o.child = fn;
        result += read(o) + hits;
    "#;
    crate::slots::check_storage_case(source, 517.5, |h| {
        h.blocks.iter().any(|b| b.insts.windows(2).any(|p| {
            let load = &h.insts[p[0].0 as usize];
            let guard = &h.insts[p[1].0 as usize];
            !load.dead && !guard.dead && matches!(load.op, LoadObjSlot { .. })
                && matches!(guard.op, GuardObjShape { val, .. } if val == load.val)
        }))
    });
}
