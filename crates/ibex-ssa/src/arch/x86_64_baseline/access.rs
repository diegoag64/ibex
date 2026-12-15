//! @ref LLP 0032.002#2.4 — read-only field methods before the ordinary baseline prologue.
use super::super::x86_64_enc::Xmm;
use super::forward::ObjectSlot;
use super::*;
use Gpr::{R8, R9, R10, R11, Rax, Rcx, Rdi, Rdx, Rsi};

#[cfg(test)]
mod checked_chain_tests;
pub(crate) mod loop_methods;
pub(in crate::arch) mod append;
pub(crate) use append::forwards_append;
pub(in crate::arch) mod excluded;
pub(super) mod copies;
pub(crate) use copies::fold::RestCopy;
pub(crate) mod pairs;
pub(crate) fn copies_records(code: &[DecodedInst]) -> bool {
    copies::candidate(code) || copies::numeric::candidate(code)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Global {
    Inline(ObjectSlot),
    Overflow { shape: u32, slot: u16, cap: u16 },
}

impl Global {
    // @ref LLP 0032.002#2.4 — a wide global can exceed the ordinary
    // feedback slot limit. This path addresses the backing store directly.
    pub(super) fn hint(vm: &Vm, module: u32, id: u32, ic: u8) -> Option<Self> {
        let m = vm.modules.get(module as usize)?;
        let pic = m.ics_storage.get(id as usize)?.get(ic as usize)?;
        let entry = pic.entries[0];
        if entry.kind_epoch & 0xff != ibex_vm::abi::PIC_OWN_OVERFLOW {
            return ObjectSlot::own(vm, module, id, ic).map(Self::Inline);
        }
        let shape = entry.shape_id;
        if shape == 0
            || shape >= 0x8000_0000
            || pic.entries[1..].iter().any(|e| e.shape_id != 0)
            || !vm.shapes.is_valid_id(shape)
            || vm.shapes.is_dict(shape)
            || (entry.slot >= 512 && std::env::var_os("IBEX_JIT_NO_WIDE_GLOBAL").is_some())
        {
            return None;
        }
        Some(Self::Overflow {
            shape,
            slot: u16::try_from(entry.slot).ok()?,
            cap: u16::try_from(entry.aux_u32).ok()?,
        })
    }

    // @ref LLP 0032.002#2.4 — a nearby call predicts an object value.
    // The global can change during a call, even when its shape does not.
    pub(super) fn callee(vm: &Vm, module: u32, id: u32, code: &[DecodedInst]) -> Option<Self> {
        let Op::GetGlobalById { dst, atom, ic } = code.first()?.op else {
            return None;
        };
        if !forward::direct_builtins() {
            return None;
        }
        let call = match code.get(1)?.op {
            Op::AddI8N { dst: tmp, .. } | Op::Mov { dst: tmp, .. } if tmp != dst => code.get(2)?.op,
            op => op,
        };
        if !matches!(call, Op::Call1 { callee, .. } | Op::Call2 { callee, .. } if callee == dst)
            || std::env::var_os("IBEX_JIT_NO_GLOBAL_CALL").is_some()
            || std::env::var_os("IBEX_JIT_NO_GLOBAL_ARGUMENT").is_some()
        {
            if !key_scan::global_receiver(&code[1..], dst) {
                return None;
            }
            return ObjectSlot::own(vm, module, id, ic).map(Self::Inline);
        }
        let hint = Self::hint(vm, module, id, ic)?;
        let (shape, absolute) = match hint {
            Self::Inline(field) => (field.shape, u32::from(field.slot)),
            Self::Overflow { shape, slot, cap } => (shape, u32::from(cap) + u32::from(slot)),
        };
        // Require an own data slot for this atom, even if a different
        // instruction contributed the feedback for this cache index.
        let m = vm.modules.get(module as usize)?;
        let key = *m.mod_str_atoms.get(atom as usize)?;
        if key == u32::MAX {
            return None;
        }
        let prop = vm.shapes.lookup(shape, key)?;
        (prop.slot == absolute && prop.attrs & ibex_vm::shape::PROP_ACCESSOR == 0).then_some(hint)
    }

    pub(super) fn load_callee(self, a: &mut X64Asm<'_>, miss: Label) {
        if let Self::Inline(field) = self {
            field.global(a, miss);
        } else {
            self.load(a, R_VM, R_CAGE, R10, Rcx, miss);
            a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
            a.or_rr(SCR0, R10);
        }
    }

    fn load(self, a: &mut X64Asm<'_>, vm: Gpr, cage: Gpr, out: Gpr, tmp: Gpr, miss: Label) {
        a.mov_rm32(out, vm, VM_OFF_GLOBAL_OBJ as i32);
        self.load_from(a, cage, out, tmp, miss);
    }

    // @ref LLP 0032.003#2.1 — after a successful load with this receiver
    // and no effects, an inline slot may already be in the checked range.
    fn covers(self, field: ObjectSlot) -> bool {
        match self {
            Self::Inline(known) => known.shape == field.shape && field.slot <= known.slot,
            Self::Overflow { shape, cap, .. } => shape == field.shape && field.slot < cap,
        }
    }

    // @ref LLP 0032.003#2.1 — keep the live owner in RCX until the
    // selectors finish. Both reads precede any store or call.
    fn load_pair(self, a: &mut X64Asm<'_>, selector: Self, miss: Label) -> bool {
        match (self, selector) {
            (_, Self::Inline(field)) if self.covers(field) => {
                self.load(a, R_VM, R_CAGE, Rcx, SCR1, miss);
                a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
                a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(field.slot));
            }
            (
                Self::Overflow { shape, slot, cap },
                Self::Overflow { shape: other, slot: index, cap: split },
            ) if shape == other && cap == split => {
                a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
                check_backing(a, [R_CAGE, SCR0, SCR1], shape, cap, slot.max(index), miss);
                for (out, n) in [(Rcx, slot), (SCR0, index)] {
                    let offset = SVA_OFF_DATA as i32 + 4 * i32::from(n);
                    a.mov_rm32_sib(out, R_CAGE, SCR0, 1, offset);
                    object(a, out, miss);
                }
                return true;
            }
            _ => return false,
        }
        object(a, SCR0, miss);
        true
    }

    pub(super) fn load_from(self, a: &mut X64Asm<'_>, cage: Gpr, out: Gpr, tmp: Gpr, miss: Label) {
        self.load_field(a, cage, out, tmp, miss);
        object(a, out, miss);
    }

    // @ref LLP 0032.002#2.4 — retain every receiver/header check on a path of live own fields.
    fn load_chain(
        a: &mut X64Asm<'_>,
        steps: impl Iterator<Item = Self> + Clone,
        miss: Label,
        mut before_step: impl FnMut(&mut X64Asm<'_>, usize, Self),
    ) {
        let count = steps.clone().count();
        let checked_nulls = a.buf.checked_chain_nulls && count >= 3;
        if checked_nulls {
            // An IBS0 image may supply a nonzero header at offset zero. In that case
            // replay the original lookup. No step or bookkeeping writes the cage.
            a.cmp32_mi(R_CAGE, 0, 0);
            a.jcc(Cc::Ne, miss);
        }
        for (i, step) in steps.enumerate() {
            before_step(a, i, step);
            step.load_field(a, R_CAGE, SCR0, SCR1, miss);
            if checked_nulls && i + 1 < count {
                // The next ordinary receiver guard rejects the zero header before its slot load.
                const { assert!(SV_TAG_OBJECT == 0) }
                a.test32_ri(SCR0, SV_TAG_MASK);
                a.jcc(Cc::Ne, miss);
            } else {
                object(a, SCR0, miss);
            }
        }
    }

    fn load_field(self, a: &mut X64Asm<'_>, cage: Gpr, out: Gpr, tmp: Gpr, miss: Label) {
        match self {
            Self::Inline(field) => {
                field.guard_at(a, cage, out, tmp, miss);
                a.mov_rm32_sib(out, cage, out, 1, offset_of(field.slot));
            }
            Self::Overflow { shape, slot, cap } => {
                check_backing(a, [cage, out, tmp], shape, cap, slot, miss);
                let offset = SVA_OFF_DATA as i32 + 4 * i32::from(slot);
                a.mov_rm32_sib(out, cage, out, 1, offset);
            }
        }
    }
}

// @ref LLP 0032.003#2.3 — the caller loads RDI from the function owning
// this distinct IC. Follow shape changes only if this read is still an
// own data hit with the same capacity and backing index. Return the
// untagged object in SCR0 without calling or touching guest state.
pub(super) fn live_overflow(a: &mut X64Asm<'_>, ic: u8, cap: u16, slot: u16, slow: Label) {
    let pic = Gpr::Rdi;
    const {
        assert!(PIC_OFF_SLOT == PIC_OFF_AUX_U32 + 4 && SV_TAG_OBJECT == 0);
    }
    let base = i32::from(ic) * SIZE_PIC4 as i32;
    a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
    a.mov_rm32(SCR1, pic, base + PIC_OFF_SHAPE_ID as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, slow);
    a.shl_imm(SCR1, 32);
    a.mov_ri32(SCR2, i32::from(CELL_OBJECT) | (i32::from(cap) << 16));
    a.or_rr(SCR1, SCR2);
    a.xor_rm64_sib(SCR1, R_CAGE, SCR0, 0);
    a.test64_ri(SCR1, !0xff00);
    a.jcc(Cc::Ne, slow);
    // An own data hit needs no prototype epoch. Require the complete
    // adjacent u32 capacity and slot, even though the hint fits in u16.
    a.mov_ri64(SCR1, (u64::from(slot) << 32) | u64::from(cap));
    a.cmp_rm64(SCR1, pic, base + PIC_OFF_AUX_U32 as i32);
    a.jcc(Cc::Ne, slow);
    a.movzx_rm8(SCR1, pic, base + PIC_OFF_KIND_EPOCH as i32);
    a.cmp32_ri(SCR1, ibex_vm::abi::PIC_OWN_OVERFLOW as i32);
    a.jcc(Cc::Ne, slow);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_OVERFLOW as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, slow);
    a.cmp32_mi_sib(R_CAGE, SCR0, SVA_OFF_LEN as i32, i32::from(slot));
    a.jcc(Cc::Be, slow);
    a.mov_rm32_sib(
        SCR0,
        R_CAGE,
        SCR0,
        1,
        SVA_OFF_DATA as i32 + 4 * i32::from(slot),
    );
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, slow);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, slow);
}

fn check_backing(
    a: &mut X64Asm<'_>,
    [cage, out, tmp]: [Gpr; 3],
    shape: u32,
    cap: u16,
    slot: u16,
    miss: Label,
) {
    // Global PIC overflow slots are relative to the live backing store.
    if std::env::var_os("IBEX_JIT_NO_GLOBAL_READ").is_none() {
        crate::arch::x86_64_slots::global::guard(a, cage, out, tmp, shape, cap, miss);
    } else {
        a.mov_rm32_sib(tmp, cage, out, 1, 0);
        a.cmp8_ri(tmp, CELL_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.shr32_imm(tmp, 16);
        a.cmp32_ri(tmp, i32::from(cap));
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(tmp, cage, out, 1, 4);
        a.cmp32_ri(tmp, shape as i32);
        a.jcc(Cc::Ne, miss);
    }
    live_backing(a, [cage, out, tmp], slot, miss);
}

fn live_backing(a: &mut X64Asm<'_>, [cage, out, tmp]: [Gpr; 3], slot: u16, miss: Label) {
    a.mov_rm32_sib(out, cage, out, 1, OBJ_OFF_OVERFLOW as i32);
    a.test32_rr(out, out);
    a.jcc(Cc::E, miss);
    a.mov_rm32_sib(tmp, cage, out, 1, SVA_OFF_LEN as i32);
    a.cmp32_ri(tmp, i32::from(slot));
    a.jcc(Cc::Be, miss);
}

#[derive(Clone, Copy, Debug)]
enum Read {
    Add(i32),
    Index(u16),
    NotObject,
    Length,
    Compare {
        global: Global,
        rhs: ObjectSlot,
        equal: bool,
        arms: Option<[u16; 2]>,
    },
}

// A short prefix of calls may exercise only one implementation of a
// shared method. Wait once for the other receiver layouts to reach its PIC.
// @ref LLP 0032.002#2.4 — sample global bindings after script setup,
// and allow shared comparisons to see more receiver layouts.
pub(crate) fn warmup_delay(code: &[DecodedInst]) -> u16 {
    if copies::candidate(code) {
        // The enclosing fold starts after the inner factory has warmed.
        if matches!(code[0].op, Op::NewRestArray { .. }) {
            2048
        } else {
            4096
        }
    } else if sample_more(code) {
        2048
    } else {
        0
    }
}

fn sample_more(code: &[DecodedInst]) -> bool {
    matches!(code.len(), 6 | 10)
        && matches!(code[0].op, Op::LoadThis(_))
        && matches!(code[1].op, Op::GetById { .. })
        && matches!(code[2].op, Op::GetGlobalById { .. })
        && matches!(code[3].op, Op::GetById { .. })
        && matches!(code[4].op, Op::Eq { .. } | Op::Neq { .. })
        && matches!(code.last().map(|d| d.op), Some(Op::Ret(_)))
        && std::env::var_os("IBEX_JIT_NO_FAST_COMPARE").is_none()
        && std::env::var_os("IBEX_JIT_NO_POLY_COMPARE").is_none()
}

fn field_cases(base: &mut Baseline<'_>, id: u32, code: &[DecodedInst]) -> Option<()> {
    let Op::GetById { ic, .. } = code.get(1)?.op else {
        return None;
    };
    match ObjectSlot::hint(base.vm, base.module, id, ic)? {
        IcHint::MonoOwnInline { shape_id, slot } => field_case(
            base,
            id,
            code,
            ObjectSlot {
                shape: shape_id,
                slot,
            },
        ),
        IcHint::PolyOwnInline { slots } if sample_more(code) => {
            // Each case reloads the untouched ABI inputs. Re-resolve both
            // arms for each shape, even when property order differs.
            let mut emitted = false;
            for &(shape, slot) in slots.entries() {
                emitted |= field_case(base, id, code, ObjectSlot { shape, slot }).is_some();
            }
            emitted.then_some(())
        }
        _ => None,
    }
}

// @ref LLP 0032.002#2.4 — a dispatch probe supplies only this_val and
// a null regs pointer. It may never run the ordinary function prologue.
pub(super) fn field(base: &mut Baseline<'_>, id: u32, code: &[DecodedInst]) -> bool {
    if field_cases(base, id, code).is_none() || std::env::var_os("IBEX_JIT_NO_READ_PROBE").is_some() {
        return false;
    }
    let mut a = X64Asm::new(&mut base.buf);
    let ordinary = a.buf.new_label();
    a.mov_rm64(Rax, Rsi, FP_OFF_REGS as i32);
    a.test_rr(Rax, Rax);
    a.jcc(Cc::Ne, ordinary);
    a.mov_ri32(Rax, 1);
    a.ret();
    a.buf.bind(ordinary);
    true
}

fn describe(vm: &Vm, module: u32, id: u32, code: &[DecodedInst], first: ObjectSlot) -> Option<(Read, u16)> {
    let [start, read, tail @ .., last] = code else {
        return None;
    };
    let Op::LoadThis(this) = start.op else {
        return None;
    };
    let Op::GetById { obj, dst: lhs, .. } = read.op else {
        return None;
    };
    let Op::Ret(out) = last.op else { return None };
    if this != obj {
        return None;
    }
    let own = |ic| ObjectSlot::own(vm, module, id, ic);
    let mut limit = first.slot;
    let kind = match tail {
        [_] if negated_field(code) => Read::NotObject,
        [len]
            if len.op == (Op::GetLength { obj: lhs, dst: out })
                && std::env::var_os("IBEX_JIT_NO_FAST_LENGTH").is_none() =>
        {
            Read::Length
        }
        [load, op] if std::env::var_os("IBEX_JIT_NO_LEAF_ACCESSORS").is_none() => {
            match (load.op, op.op) {
                (Op::LoadI8 { dst: constant, imm }, Op::Add { dst, a, b })
                    if (a, b, dst) == (lhs, constant, out) && constant != lhs =>
                {
                    Read::Add(i32::from(imm))
                }
                (
                    Op::GetById {
                        dst: key, obj, ic, ..
                    },
                    Op::GetByVal {
                        dst,
                        obj: base,
                        key: k,
                    },
                ) if obj == this
                    && lhs != this
                    && key != lhs
                    && (base, k, dst) == (lhs, key, out) =>
                {
                    let second = own(ic)?;
                    if second.shape != first.shape {
                        return None;
                    }
                    limit = limit.max(second.slot);
                    Read::Index(second.slot)
                }
                _ => return None,
            }
        }
        [get, prop, cmp, more @ ..] => {
            let Op::GetGlobalById { dst: g, ic: gi, .. } = get.op else {
                return None;
            };
            let Op::GetById {
                obj,
                dst: rhs,
                ic: ri,
                ..
            } = prop.op
            else {
                return None;
            };
            let (dst, a, b, mut equal) = match cmp.op {
                Op::Eq { dst, a, b } => (dst, a, b, true),
                Op::Neq { dst, a, b } => (dst, a, b, false),
                _ => return None,
            };
            if g == lhs
                || rhs == lhs
                || obj != g
                || (a, b) != (lhs, rhs)
                || std::env::var_os("IBEX_JIT_NO_FAST_COMPARE").is_some()
            {
                return None;
            }
            let arms = match more {
                [] if dst == out => None,
                [branch, then, jump, otherwise]
                    if ![lhs, g, rhs, dst].contains(&this)
                        && jump.op == (Op::Jmp { target: last.pc }) =>
                {
                    match branch.op {
                        Op::JFalse { cond, target } if cond == dst && target == otherwise.pc => (),
                        Op::JTrue { cond, target } if cond == dst && target == otherwise.pc => {
                            equal = !equal
                        }
                        _ => return None,
                    }
                    // A cold arm may have no inline cache entry yet. Both
                    // fields must be data properties on the tested shape.
                    let module = vm.modules.get(module as usize)?;
                    let arm = |ins: &DecodedInst| match ins.op {
                        Op::GetById { obj, dst, atom, .. } if obj == this && dst == out => {
                            let key = *module.mod_str_atoms.get(atom as usize)?;
                            if key == u32::MAX {
                                return None;
                            }
                            let prop = vm.shapes.lookup(first.shape, key)?;
                            (prop.attrs & ibex_vm::shape::PROP_ACCESSOR == 0 && prop.slot < 512)
                                .then_some(prop.slot as u16)
                        }
                        _ => None,
                    };
                    let slots = [arm(then)?, arm(otherwise)?];
                    limit = limit.max(slots[0]).max(slots[1]);
                    Some(slots)
                }
                _ => return None,
            };
            let global = Global::hint(vm, module, id, gi)?;
            Read::Compare {
                global,
                rhs: own(ri)?,
                equal,
                arms,
            }
        }
        _ => return None,
    };
    Some((kind, limit))
}

fn field_case(
    base: &mut Baseline<'_>,
    id: u32,
    code: &[DecodedInst],
    first: ObjectSlot,
) -> Option<()> {
    let (kind, limit) = describe(base.vm, base.module, id, code, first)?;
    // The caller charged entry fuel. Until success leave the guest frame
    // and ABI inputs (RDI, RSI and RDX) untouched for the regular entry.
    let mut a = X64Asm::new(&mut base.buf);
    let miss = a.buf.new_label();
    receiver(
        &mut a,
        ObjectSlot {
            slot: limit,
            ..first
        },
        miss,
    );
    a.mov_rm32_sib(R9, R8, Rax, 1, offset_of(first.slot));
    match kind {
        Read::NotObject => {
            object(&mut a, R9, miss);
            a.mov_ri64(Rax, VAL_ETAG_FALSE);
        }
        Read::Add(increment) => {
            // A signed byte plus a 29-bit integer fits in a signed word.
            smi(&mut a, R9, miss);
            a.sar32_imm(R9, 3);
            a.add_ri32(R9, increment);
            a.cvtsi2sd_r32(Xmm::Xmm0, R9);
            a.movq_gpr_xmm(Rax, Xmm::Xmm0);
        }
        Read::Index(index) => {
            a.mov_rm32_sib(R10, R8, Rax, 1, offset_of(index));
            smi(&mut a, R10, miss);
            a.sar32_imm(R10, 3);
            // Negative keys, holes, indexed descriptors and nonobjects fall through.
            a.test32_rr(R10, R10);
            a.jcc(Cc::L, miss);
            object(&mut a, R9, miss);
            a.mov_rm32_sib(Rcx, R8, R9, 1, 0);
            a.and32_ri(Rcx, 0xffff_00ff | C_FLAG_ARRAY_HAS_INDEX_PROPS);
            a.cmp32_ri(
                Rcx,
                i32::from(CELL_ARRAY) | ((ibex_heap::ElementsKind::PackedValues as i32) << 16),
            );
            a.jcc(Cc::Ne, miss);
            a.mov_rm32_sib(Rcx, R8, R9, 1, 4);
            a.cmp32_rr(R10, Rcx);
            a.jcc(Cc::Ae, miss);
            a.mov_rm32_sib(R9, R8, R9, 1, ARR_OFF_STORAGE as i32);
            a.test32_rr(R9, R9);
            a.jcc(Cc::E, miss);
            a.add_rr(R9, R8);
            a.mov_rm32(Rcx, R9, SVA_OFF_LEN as i32);
            a.cmp32_rr(R10, Rcx);
            a.jcc(Cc::Ae, miss);
            a.mov_rm32_sib(Rax, R9, R10, 4, SVA_OFF_DATA as i32);
            object(&mut a, Rax, miss);
            a.or_rr(Rax, R11);
        }
        Read::Length => {
            object(&mut a, R9, miss);
            a.movzx_rm8_sib(Rcx, R8, R9, 1, 0);
            a.cmp32_ri(Rcx, CELL_ARRAY as i32);
            a.jcc(Cc::Ne, miss);
            a.mov_rm32_sib(Rax, R8, R9, 1, 4);
            a.cvtsi2sd_r64(Xmm::Xmm0, Rax);
            a.movq_gpr_xmm(Rax, Xmm::Xmm0);
        }
        Read::Compare {
            global,
            rhs,
            equal,
            arms,
        } => {
            // Compare only two small integers. Keep the receiver live in RAX.
            smi(&mut a, R9, miss);
            global.load(&mut a, Rdi, R8, R10, Rcx, miss);
            rhs.guard_at(&mut a, R8, R10, Rcx, miss);
            a.mov_rm32_sib(R10, R8, R10, 1, offset_of(rhs.slot));
            smi(&mut a, R10, miss);
            let yes = if equal { Cc::E } else { Cc::Ne };
            a.cmp32_rr(R9, R10);
            if let Some([left, right]) = arms {
                a.mov_rm32_sib(Rcx, R8, Rax, 1, offset_of(left));
                a.mov_rm32_sib(Rax, R8, Rax, 1, offset_of(right));
                a.cmov32(yes, Rax, Rcx);
                object(&mut a, Rax, miss);
                a.or_rr(Rax, R11);
            } else {
                a.setcc(yes, Rax);
                a.mov_ri64(Rcx, VAL_ETAG_FALSE);
                a.or_rr(Rax, Rcx);
            }
        }
    }
    a.mov_mr64(Rdx, 0, Rax);
    a.xor32_rr(Rax, Rax);
    a.ret();
    a.buf.bind(miss);
    Some(())
}

// @ref LLP 0032.002#2.4 — if the probe misses, perform the ordinary
// field lookup once and negate the result with the full ToBoolean helper.
pub(super) fn negated_field(code: &[DecodedInst]) -> bool {
    matches!(code, [this, get, not, ret] if matches!((this.op, get.op, not.op, ret.op),
        (Op::LoadThis(r), Op::GetById { obj, dst: field, .. }, Op::Not { src, dst }, Op::Ret(out))
            if r == obj && field == src && dst == out))
        && std::env::var_os("IBEX_JIT_NO_NEGATED_FIELD").is_none()
}

pub(super) fn negate(a: &mut X64Asm<'_>, src: u8) {
    a.mov_rm64(SCR0, REGS, offset(src));
    to_bool(a);
    a.setcc(Cc::E, SCR0);
    a.mov_ri64(SCR1, VAL_ETAG_FALSE);
    a.or_rr(SCR0, SCR1);
}

pub(super) fn to_bool(a: &mut X64Asm<'_>) {
    a.mov_rr(Rdi, R_VM);
    a.mov_rr(Rsi, SCR0);
    a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_HELPERS as i32);
    a.mov_rm64(SCR1, SCR1, JitHelperId::SlowToBool as i32 * 8);
    a.call_r(SCR1);
    a.test32_rr(SCR0, SCR0);
}

fn smi(a: &mut X64Asm<'_>, reg: Gpr, miss: Label) {
    a.mov32_rr(Rcx, reg);
    a.and32_ri(Rcx, SV_TAG_MASK);
    a.cmp32_ri(Rcx, SV_TAG_SMI as i32);
    a.jcc(Cc::Ne, miss);
}

// @ref LLP 0032.003#2.1 — only on paths with no intervening guest operation.
fn filter_facts() -> bool {
    std::env::var_os("IBEX_JIT_NO_FILTER_FACTS").is_none()
}

fn object(a: &mut X64Asm<'_>, reg: Gpr, miss: Label) {
    const { assert!(SV_TAG_OBJECT == 0) }
    a.test32_ri(reg, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    a.test32_rr(reg, reg);
    a.jcc(Cc::E, miss);
}

fn offset_of(slot: u16) -> i32 {
    OBJ_OFF_SLOTS as i32 + 4 * i32::from(slot)
}

fn receiver(a: &mut X64Asm<'_>, slot: ObjectSlot, miss: Label) {
    a.mov_rm64(Rax, Rsi, FP_OFF_THIS_VAL as i32);
    a.mov_ri64(Rcx, VAL_PTAG_MASK);
    a.and_rr(Rcx, Rax);
    a.mov_ri64(R11, VAL_PTAG_OBJECT);
    a.cmp_rr(Rcx, R11);
    a.jcc(Cc::Ne, miss);
    a.mov32_rr(Rax, Rax);
    a.mov_rm64(R8, Rdi, VM_OFF_CAGE_BASE as i32);
    slot.guard_at(a, R8, Rax, Rcx, miss);
}

// @ref LLP 0032.002#2.4 — a comparator selects one of its original inputs.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Choice {
    pub(crate) post: u32,
    pub(crate) id: u32,
    child: u32,
    method: ObjectSlot,
    props: bool,
    slots: u16,
    frame: u16,
    lhs: ObjectSlot,
    rhs: ObjectSlot,
    cc: Cc,
}

fn sample_choice(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
    this_value: ibex_value::Value,
) -> Option<Choice> {
    let [start, call, branch, yes, jump, no, ret] = code else {
        return None;
    };
    let Op::LoadThis(this) = start.op else {
        return None;
    };
    let Op::CallProp2 {
        obj,
        ic,
        dst,
        a0: 0,
        a1: 1,
        ..
    } = call.op
    else {
        return None;
    };
    let Op::Ret(out) = ret.op else { return None };
    if meta.num_params != 2
        || obj != this
        || this < 2
        || dst < 2
        || branch.op
            != (Op::JFalse {
                cond: dst,
                target: no.pc,
            })
        || yes.op != (Op::Mov { dst: out, src: 0 })
        || no.op != (Op::Mov { dst: out, src: 1 })
        || jump.op != (Op::Jmp { target: ret.pc })
        || std::env::var_os("IBEX_JIT_NO_CHOOSE").is_some()
    {
        return None;
    }
    let method = ObjectSlot::own(vm, module, id, ic)?;
    // A closure stores its named properties on a separate ordinary object.
    // Sample only the target ID. Generated code reloads the live method.
    let props = forward::closure(vm, module, this_value).map(|c| c.props);
    let owner = match props {
        Some(p) if p.is_null() => return None,
        Some(p) => ibex_value::Value::from_object(p),
        None => this_value,
    };
    let function = method.sample(vm, owner)?;
    let child = forward::closure(vm, module, function)?.header.extra;
    let (slots, lhs, rhs, cc) = comparator(vm, module, child)?;
    Some(Choice {
        id,
        child,
        method,
        props: props.is_some(),
        slots,
        frame: meta.num_regs,
        lhs,
        rhs,
        cc,
        post: 0,
    })
}

fn comparator(vm: &Vm, module: u32, child: u32) -> Option<(u16, ObjectSlot, ObjectSlot, Cc)> {
    let view = vm.modules.get(module as usize)?.view();
    let callee = view.function_meta(child)?;
    if callee.flags != 0 || callee.num_params != 2 || callee.num_upvalues != 0 {
        return None;
    }
    let (slots, body) = verified_leaf(vm, module, child)?;
    let [left, right, cmp, last] = body.as_slice() else {
        return None;
    };
    let Op::GetById {
        obj: 0,
        ic: li,
        dst: l,
        ..
    } = left.op
    else {
        return None;
    };
    let Op::GetById {
        obj: 1,
        ic: ri,
        dst: r,
        ..
    } = right.op
    else {
        return None;
    };
    let (cc, output, x, y) = match cmp.op {
        Op::Lt { dst, a, b } => (Cc::L, dst, a, b),
        Op::Gt { dst, a, b } => (Cc::G, dst, a, b),
        Op::Le { dst, a, b } => (Cc::Le, dst, a, b),
        Op::Ge { dst, a, b } => (Cc::Ge, dst, a, b),
        _ => return None,
    };
    // The first read must leave the second argument intact.
    if li == ri || l == 1 || l == r || (x, y) != (l, r) || last.op != Op::Ret(output) {
        return None;
    }
    let lhs = ObjectSlot::own(vm, module, child, li)?;
    let rhs = ObjectSlot::own(vm, module, child, ri)?;
    Some((slots, lhs, rhs, cc))
}
impl Choice {
    fn guard_method(self, a: &mut X64Asm<'_>, miss: Label) {
        let Self {
            method,
            child,
            props,
            ..
        } = self;
        forward::untag_object(a, miss);
        if props {
            a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_CLOSURE);
            a.jcc(Cc::Ne, miss);
            a.mov_rm32_sib(
                SCR0,
                R_CAGE,
                SCR0,
                1,
                core::mem::offset_of!(ibex_heap::ClosureCell, props) as i32,
            );
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
        }
        method.read(a, miss);
        guard_closure(a, child, miss);
    }
}

pub(super) fn choose_argument(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    if code.len() != 7 {
        return None;
    }
    let fp = crate::snapshot::compiling_frame(vm, module, id)?;
    let choice = sample_choice(vm, module, id, meta, code, fp.this_val)?;
    let Choice {
        slots,
        lhs,
        rhs,
        cc,
        ..
    } = choice;
    let view = vm.modules.get(module as usize)?.view();
    let mut baseline = Baseline::new(vm, module, view);
    baseline.prologue(false, false);
    baseline.exits = 1;
    let miss = Baseline::emit_exit(&mut baseline.buf, 0, baseline.deopt);
    let fuel =
        Baseline::exit_with_reason(&mut baseline.buf, 0, baseline.deopt, JIT_EXIT_REASON_FUEL);
    let mut a = X64Asm::new(&mut baseline.buf);
    a.mov_rm64(SCR0, R_FP, FP_OFF_THIS_VAL as i32);
    choice.guard_method(&mut a, miss);
    guard_call_stack(&mut a, miss, i32::from(slots));
    a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 1);
    a.jcc(Cc::Be, fuel);
    for (arg, field, temp) in [(0, lhs, R8), (1, rhs, R9)] {
        a.mov_rm64(SCR0, REGS, offset(arg));
        key(&mut a, field, temp, miss);
    }
    // Signed packed integers preserve order. Both arguments are still
    // in the frame and no guard can fail after charging the comparator.
    a.mov_rm64(SCR0, REGS, offset(1));
    a.mov_rm64(SCR1, REGS, offset(0));
    a.cmp32_rr(R8, R9);
    a.cmov64(cc, SCR0, SCR1);
    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    baseline.finish(id)
}

fn key(a: &mut X64Asm<'_>, slot: ObjectSlot, temp: Gpr, miss: Label) {
    forward::untag_object(a, miss);
    slot.guard(a, miss);
    a.mov_rm32_sib(temp, R_CAGE, SCR0, 1, offset_of(slot.slot));
    a.mov32_rr(SCR1, temp);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
    a.jcc(Cc::Ne, miss);
}

// @ref LLP 0032.003#2.1 — only reconsider a small straight-line caller
// when both the choice and its nested comparator have verified bodies.
pub(crate) fn candidate(
    vm: &Vm,
    module: u32,
    code: &[u8],
    body: &[DecodedInst],
) -> Option<Choice> {
    if !(9..=40).contains(&body.len())
        || !body.windows(2).any(|pair| {
            matches!(
                (pair[0].op, pair[1].op),
                (Op::CallProp0 { obj: a, .. }, Op::CallProp0 { obj: b, .. }) if a == b
            )
        })
        || !body.iter().any(|d| matches!(d.op, Op::PutById { .. }))
        || body
            .iter()
            .any(|d| d.op.jump_target().is_some_and(|t| t <= d.pc))
        || !ibex_bc::decode::distinct_inline_caches(code, body)
        || std::env::var_os("IBEX_JIT_NO_INLINE_CHOICE").is_some()
    {
        return None;
    }
    body.iter().enumerate().find_map(|(i, d)| {
        let Op::CallThis2 { callee, this_r, .. } = d.op else {
            return None;
        };
        let (this, id) = crate::snapshot::static_receiver(vm, module, &body[..i], this_r, callee)?;
        let view = vm.modules.get(module as usize)?.view();
        let meta = view.function_meta(id)?;
        let (_, code) = verified_leaf(vm, module, id)?;
        let mut plan = sample_choice(vm, module, id, &meta, &code, this)?;
        plan.post = (d.pc + d.len) as u32;
        Some(plan)
    })
}

impl X64Emitter<'_> {
    pub(crate) fn emit_choice(&mut self, args: &[crate::hir::ValId], post: u32) -> Option<Label> {
        let p = self.lir.choice?;
        if args.len() != 2
            || post != p.post
            || args.iter().any(|v| {
                matches!(
                    self.lir.val_loc[v.0 as usize],
                    crate::lir::Loc::RematUpval(_)
                )
            })
            || std::env::var_os("IBEX_JIT_NO_INLINE_CHOICE_FAST").is_some()
        {
            return None;
        }
        let miss = self.buf.new_label();
        let done = self.buf.new_label();
        // The helper lookup preceded argument evaluation. Check its saved
        // value and receiver, then read the current nested method. Every
        // miss leaves both operands intact for the original call stub.
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        guard_closure(&mut a, p.id, miss);
        a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 8);
        p.guard_method(&mut a, miss);
        a.mov_rm64(SCR2, R_FP, FP_OFF_REGS as i32);
        guard_frames(&mut a, miss, 2, i32::from(p.frame + p.slots), SCR2);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 2);
        a.jcc(Cc::Be, miss);
        for (i, slot, temp) in [(0, p.lhs, SCR2), (1, p.rhs, SCR3)] {
            self.load_gp(SCR0, args[i]);
            let mut a = X64Asm::new(&mut self.buf);
            key(&mut a, slot, temp, miss);
        }
        // No call, write or safepoint between the guards and the two
        // entry charges. The common success edge expects a zero status.
        self.load_gp(SCR0, args[1]);
        self.load_gp(SCR1, args[0]);
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_rr(SCR2, SCR3);
        a.cmov64(p.cc, SCR0, SCR1);
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
        a.mov_rm32(SCR1, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR1, 2);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR1);
        a.xor32_rr(SCR0, SCR0);
        a.jmp(done);
        a.buf.bind(miss);
        Some(done)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::run_mode;
    use super::*;

    fn check(source: &str, compiled: fn(Op) -> bool) {
        for step in [1, 7, u64::MAX] {
            let expected = run_mode(source, step, false, false, compiled);
            for stress in [false, true] {
                assert_eq!(run_mode(source, step, true, stress, compiled), expected);
            }
        }
    }

    #[test]
    fn global_calls_reload_overflow_slots_and_replay_replacements() {
        let mut source = String::new();
        for i in 0..610 {
            source.push_str(&format!("function pad{i}(){{}}"));
        }
        source.push_str(
            r#"
            function build(n, x) {
                if (n == 0) return {item:x};
                return {a:build(n - 1, x), b:build(n - 1, x)};
            }
            const saved = build;
            for (let i=0; i<10; i++) {
                const r = build(1, i);
                if (r.a === r.b || r.a.item !== i) throw i;
            }
            let calls = 0;
            build = function(n, x) { if (++calls === 2) throw x; return n; };
            try { saved(1, 41); } catch (e) { print(e, calls); }
            build = null;
            try { saved(1, 42); } catch (e) { print(e.name, calls); }
        "#,
        );
        check(&source, |op| matches!(op, Op::PutOwnBySlot { .. }));
    }

    #[test]
    fn inline_choice_preserves_argument_identity_and_lookup_order() {
        check(
            r#"
            function Rank(v) { this.v=v; }
            Rank.less = function(a,b) { return a.v < b.v; };
            Rank.best = function(a,b) { return this.less(a,b) ? a : b; };
            let two = {Min:1};
            function Order(a,b) { this.l=a; this.r=b; this.turn=1; this.own=new Rank(12); }
            Order.prototype.left = function(){ return this.turn==two.Min ? this.l : this.r; };
            Order.prototype.right = function(){ return this.turn==two.Min ? this.r : this.l; };
            Order.prototype.adjust = function(){
                let input=this.left(), output=this.right();
                output.weight=Rank.best(this.own,input.weight);
                output.ok=input.ok;
                if(output.ok) this.step();
            };
            Order.prototype.step = function(){ ++this.turn; };
            const a={weight:new Rank(3),ok:false}, b={weight:new Rank(4),ok:false};
            const x=new Order(a,b);
            for(let i=0;i<24;i++){ x.adjust(); x.turn=i&1; }
            x.turn=1; x.own.v=-268435456; a.weight.v=268435455;
            x.adjust();
            print(b.weight===x.own);
            let hits=0;
            Rank.less=function(){ ++hits; return false; };
            x.adjust();
            print(b.weight===a.weight,hits);
            Object.defineProperty(x,"own",{get(){
                ++hits;
                Rank.best=function(){ ++hits; return {v:8}; };
                return {v:0};
            }});
            x.adjust(); print(b.weight===a.weight,hits);
            x.adjust(); print(b.weight.v,hits);
            "#,
            |op| matches!(op, Op::CallThis2 { .. }),
        );
    }

    #[test]
    fn comparator_checks_the_live_method_before_returning_an_argument() {
        check(
            r#"
            function Score(v) { this.value = v; }
            Score.lower = function(a,b) { return a.value < b.value; };
            Score.minimum = function(a,b) { return this.lower(a,b) ? a : b; };
            let x = new Score(8), y = new Score(12);
            for (let i=0; i<32; ++i) if (Score.minimum(x,y) !== x) throw i;
            x.value = -268435456; y.value = 268435455;
            print(Score.minimum(x,y) === x);
            const lower = Score.lower;
            Score.lower = function(a,b) { return false; };
            if (Score.minimum(x,y) !== y) throw "stale method";
            Score.lower = lower;
            x.value = 13.5; y.value = 0.25;
            print(Score.minimum(x,y) === y);
            let hits = 0;
            Object.defineProperty(x,"value",{get(){ ++hits; return 0; }});
            print(Score.minimum(x,y) === x, hits);
            Score.lower = function(a,b) { return false; };
            print(Score.minimum(x,y) === y, hits);
            Object.defineProperty(Score,"lower",{
                get(){ ++hits; return function(){ return true; }; }
            });
            print(Score.minimum(x,y) === x, hits);
            "#,
            |op| matches!(op, Op::CallProp2 { .. }),
        );
    }

    #[test]
    fn shared_comparisons_resolve_both_arms_for_each_receiver() {
        check(
            r#"
            var Limits = {code: 1};
            function pick() { return this.code == Limits.code ? this.a : this.b; }
            function differs() { return this.code != Limits.code; }
            let x = {pick, differs, code:1, a:{n:2}, b:{n:4}};
            let y = {b:{n:8}, pick, a:{n:16}, code:1, differs};
            for (let i=0; i<16; i++) {
                if (i===8) Limits.code = 2;
                let v = (i&1) ? x : y;
                print(v.pick().n, v.differs());
            }
            y.code = "2";
            print(y.pick().n, y.differs());
            Object.defineProperty(y, "a", {get() {print("getter"); return {n:32};}});
            print(y.pick().n);
            let z = {pick, a:{n:64}, code:2};
            print(z.pick().n);
        "#,
            |op| matches!(op, Op::Neq { .. }),
        );
    }

    #[test]
    fn read_probe_is_published_for_an_eligible_length_reader() {
        use crate::{CompileConfig, driver_jit::install_runtime_jit};
        use ibex_compile::{CompileOptions, compile_source};
        use ibex_vm::{VmConfig, jit_rt::READ_PROBE};

        let mut src = String::from(
            "function size(){return this.items.length} var receiver={size,items:[1,2,3]};",
        );
        src.push_str(&"if(receiver.size()!==3) throw 1;".repeat(12));
        let code = compile_source(&src, &CompileOptions::default()).unwrap();
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        vm.heap.gc_stress = false;
        vm.state.gc_stress = 0;
        install_runtime_jit(&mut vm, CompileConfig::default(), 4);
        vm.run_module(code).unwrap();
        let m = &vm.modules[0];
        let id = m
            .func_metas
            .iter()
            .position(|meta| m.view().string_to_rust(meta.name_str).as_deref() == Some("size"))
            .unwrap();
        assert!(m.jit_fns[id].is_some());
        assert_eq!(m.funcs[id].pad0, READ_PROBE);
    }

    #[test]
    fn read_probe_reuses_the_resolved_callee_and_preserves_a_missed_load() {
        let mut source = String::from(
            r#"
            let gets=0, sizeReads=0, receiver={items:[1,2,3]};
            function size() { return this.items.length; }
            Object.defineProperty(receiver, "read", {
                configurable:true,
                get(){ ++gets; return size; }
            });
            "#,
        );
        // Keep the caller in dispatch while the callee becomes hot.
        source.push_str(&"print(receiver.read());".repeat(12));
        source.push_str(
            r#"
            receiver.items = { get length() { ++sizeReads; return 6; } };
            print(receiver.read(), gets, sizeReads);
            Object.defineProperty(receiver, "items", {
                get(){ ++sizeReads; throw 17; }
            });
            try { receiver.read(); } catch(e) { print(e, gets, sizeReads); }
            Object.defineProperty(receiver, "read", { value(){ return 12; } });
            print(receiver.read(), gets, sizeReads);
            "#,
        );
        check(&source, |op| matches!(op, Op::GetLength { .. }));
    }

    #[test]
    fn read_only_fields_check_each_live_input() {
        let source = r#"
            var Limits = {code: 1};
            const book = {
                items: [1, 2, 3], code: 1, left: {x: 2}, right: {x: 5},
                size() { return this.items.length; },
                different() { return this.code != Limits.code; },
                choose() { return this.code == Limits.code ? this.left : this.right; }
            };
            let sum = 0;
            for (let i=0; i<16; i++) {
                if (i===9) Limits = {code: -2};
                sum += book.size() + book.choose().x + (book.different() ? 1 : 0);
            }
            print(sum);
            book.items = {get length() {print("length"); return 8;}};
            book.right = 9;
            print(book.size(), book.choose());
            book.code = "-2";
            Object.defineProperty(book, "left", {get() {print("left"); return 7;}});
            print(book.choose(), book.different());
            Limits = {get code() {print("limit"); return 2;}};
            print(book.choose(), book.different());
            "#;
        check(source, |op| matches!(op, Op::GetLength { .. }));
        // Declare enough globals to move a late binding to the overflow array.
        let mut overflow = String::new();
        for i in 0..610 {
            overflow.push_str(&format!("var pad{i};"));
        }
        overflow.push_str(&source.replace("var Limits", "globalThis.Limits"));
        check(&overflow, |op| matches!(op, Op::Neq { .. }));
    }
}

// @ref LLP 0032.002#2.4 — read-only array emptiness and a pair of captured counters.
pub(crate) struct CapturedTest {
    list: u8,
    cursor: u8,
    limit: u8,
    direct_list: bool,
    direct_limit: bool,
    cc: Cc,
}

pub(crate) fn captured_test(code: &[DecodedInst]) -> Option<CapturedTest> {
    let [get, body @ .., cmp, ret] = code else { return None };
    let Op::GetUpvals { dst, start, count } = get.op else { return None };
    // @ref LLP 0032.002#2.4 — a stable binding can be read directly
    // from the closure. The cursor still comes from a mutable cell.
    let (array, body) = match body {
        [first, rest @ ..] if matches!(first.op, Op::LoadCell { .. }) => (Some(first.op), rest),
        _ => (None, body),
    };
    let [length, zero, eq, branch, left, tail @ ..] = body else { return None };
    let Op::GetLength { dst: n, obj } = length.op else { return None };
    let items = match array {
        Some(Op::LoadCell { dst, cell }) if dst == obj => cell,
        None => obj,
        _ => return None,
    };
    let Op::LoadZero(k) = zero.op else {
        return None;
    };
    let Op::StrictEq { dst: out, a, b } = eq.op else {
        return None;
    };
    let Op::LoadCell { dst: lhs, cell: x } = left.op else {
        return None;
    };
    let (d, l, r, cc) = match cmp.op {
        Op::Ge { dst, a, b } => (dst, a, b, Cc::Ge),
        Op::Gt { dst, a, b } => (dst, a, b, Cc::G),
        Op::Le { dst, a, b } => (dst, a, b, Cc::Le),
        Op::Lt { dst, a, b } => (dst, a, b, Cc::L),
        _ => return None,
    };
    let y = match tail {
        [right] => match right.op {
            Op::LoadCell { dst, cell } if dst == r => cell,
            _ => return None,
        },
        [] => r,
        _ => return None,
    };
    if n == k
        || n != a
        || k != b
        || out != d
        || l != lhs
        || lhs == r
        || branch.op
            != (Op::JFalse {
                cond: out,
                target: ret.pc,
            })
        || ret.op != Op::Ret(out)
        || [obj, n, k, out].iter().any(|&v| v == x || v == y)
        || ((array.is_none() || tail.is_empty()) && std::env::var_os("IBEX_JIT_NO_DIRECT_TEST").is_some())
        || lhs == y
        || std::env::var_os("IBEX_JIT_NO_COUNTER_TEST").is_some()
    {
        return None;
    }
    let slot = |reg: u8| {
        let off = reg.checked_sub(dst)?;
        if off >= count {
            return None;
        }
        start.checked_add(off)
    };
    Some(CapturedTest {
        list: slot(items)?,
        cursor: slot(x)?,
        limit: slot(y)?,
        direct_list: array.is_none(),
        direct_limit: tail.is_empty(),
        cc,
    })
}

pub(super) fn compile_test(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    let test = captured_test(code)?;
    let mut base = Baseline::new(vm, module, vm.modules.get(module as usize)?.view());
    base.prologue(false, false);
    let miss = Baseline::emit_exit(&mut base.buf, 0, base.deopt);
    base.exits += 1;
    let mut a = X64Asm::new(&mut base.buf);
    X64Emitter::test_length(&mut a, test.list, test.direct_list, miss);
    a.mov_ri64(SCR0, VAL_ETAG_FALSE);
    a.jcc(Cc::Ne, base.done);
    X64Emitter::test_counters(&mut a, test.cursor, test.limit, test.direct_limit, miss);
    a.mov_ri64(SCR0, VAL_ETAG_FALSE);
    a.setcc_raw(test.cc, SCR0);
    base.finish(id)
}

#[cfg(test)]
#[test]
fn captured_tests_observe_rebinding_and_short_circuit_before_conversions() {
    let source = r#"
        function make(list, i, limit) {
            return {
                ready() { return list.length === 0 && i >= limit; },
                other() { return list.length === 0 && i < limit; },
                set(a,b,c) { list = a; i = b; limit = c; }
            };
        }
        let x=make([],1,2), y=make([],2,1), calls=0;
        for(let i=0;i<32;++i) print(x.ready(),y.ready(),y.other(),x.other());
        const obj={get length(){ ++calls; return 0; }};
        x.set(obj,{valueOf(){++calls;return 3;}},2);
        print(x.ready(),y.ready(),x.other());
        x.set([0],{valueOf(){++calls;return 3;}},2);
        print(x.ready(),x.other());
        for (const n of [-268435456,-0,268435455,268435456,NaN,1.5,"20"]) {
            x.set([], n, -1);
            print(x.ready(),x.other());
        }
        print(calls);
    "#;
    for step in [u64::MAX, 7] {
        let run = |jit| {
            super::tests::run_probing(
                source,
                step,
                jit,
                true,
                std::env::var_os("IBEX_JIT_NO_COUNTER_TEST")
                    .is_none()
                    .then_some(|op| matches!(op, Op::Ge { .. })),
            )
        };
        assert_eq!(run(true), run(false));
    }
}

#[cfg(test)]
#[test]
fn direct_captures_preserve_counter_guards_and_short_circuit() {
    let source = r#"
        function make(arr, n, bound) {
            const list = arr, limit = bound;
            let i = n;
            return {
                ready() { return list.length === 0 && i >= limit; },
                set(value) { i = value; }
            };
        }
        let a=[], x=make(a,1,2), y=make([],2,1), calls=0;
        for (let i=0;i<16;++i) print(x.ready(),y.ready());
        x.set(2);
        print(x.ready());
    "#;
    let misses = r#"
        const value = {valueOf(){++calls;return 3;}};
        x.set(value);
        a.push(0);
        print(x.ready(),calls);
        a.pop();
        print(x.ready(),calls);
        print(make({get length(){++calls;return 0;}},1,value).ready(),calls);
        for (const n of [-268435456,-0,268435455,268435456,NaN,1.5,"20"]) {
            print(make([],2,n).ready());
        }
    "#;
    for extra in ["", misses] {
        let src = format!("{source}{extra}");
        for step in [7, u64::MAX] {
            let probe = extra.is_empty() && std::env::var_os("IBEX_JIT_NO_COUNTER_TEST").is_none()
                && std::env::var_os("IBEX_JIT_NO_DIRECT_TEST").is_none();
            let run = |jit| super::tests::run_probing(
                &src, step, jit, true, probe.then_some(|op| matches!(op, Op::Ge { .. })),
            );
            assert_eq!(run(true), run(false));
        }
    }
}

#[cfg(test)]
#[test]
fn captured_counter_selector_tracks_direct_and_cell_bindings_separately() {
    use ibex_bc::Opcode::*;
    let counters = std::env::var_os("IBEX_JIT_NO_COUNTER_TEST").is_none();
    let direct = std::env::var_os("IBEX_JIT_NO_DIRECT_TEST").is_none();
    for direct_list in [false, true] {
        for direct_limit in [false, true] {
            let mut code = vec![GetUpvals as u8, 0, 4, 3];
            if !direct_list {
                code.extend([LoadCell as u8, 3, 0]);
            }
            code.extend([GetLength as u8, 4, if direct_list { 0 } else { 3 }]);
            code.extend([LoadZero as u8, 5, StrictEq as u8, 6, 4, 5]);
            let branch = code.len();
            code.extend([JFalse8 as u8, 6, 0, LoadCell as u8, 7, 1]);
            if !direct_limit {
                code.extend([LoadCell as u8, 8, 2]);
            }
            code.extend([Ge as u8, 6, 7, if direct_limit { 2 } else { 8 }]);
            code[branch + 2] = (code.len() - branch) as u8;
            code.extend([Ret as u8, 6]);
            let decoded = ibex_bc::decode::decode_all(&code).unwrap();
            let plan = captured_test(&decoded);
            if counters && (direct || !(direct_list || direct_limit)) {
                let plan = plan.unwrap();
                assert_eq!((plan.list, plan.cursor, plan.limit), (4, 5, 6));
                assert_eq!((plan.direct_list, plan.direct_limit), (direct_list, direct_limit));
            } else {
                assert!(plan.is_none());
            }
        }
    }
}
