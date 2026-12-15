//! Compact guards for polymorphic inline fields.
use super::*;
use crate::arch::{Label, x86_64_enc::Gpr};

impl X64Emitter<'_> {
    pub(super) fn read_argument_slots(
        &mut self,
        _value: ValId,
        slots: crate::hir::InlineSlots,
        last: Option<u16>,
        known: bool,
        miss: Label,
    ) {
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        if let Some(plan) = self.argument_layout
            && plan.read(self, _value, slots, last, miss)
        {
            return;
        }
        Self::read_inline_slots(&mut X64Asm::new(&mut self.buf), slots, last, known, miss);
    }
}

// @ref LLP 0032.002#2.3 — the live header supplies the inline capacity.
pub(super) fn guard(a: &mut X64Asm<'_>, entries: &[(u32, u16)], span: u16, miss: Label) -> bool {
    let [.., (left, offset), (right, _)] = entries else {
        return false;
    };
    if !entries.iter().all(|(_, v)| v == offset)
        || std::env::var_os("IBEX_JIT_NO_COMMON_OFFSET").is_some()
    {
        return false;
    }
    let bound = i32::from(span) + i32::from(*offset) + 1;
    if bound > i32::from(u16::MAX) {
        return false;
    }
    a.lea(SCR0, SCR2, OBJ_OFF_SLOTS as i32 + i32::from(*offset) * 4);
    a.cmp32_ri(SCR1, bound << 16);
    a.jcc(Cc::B, miss);
    let ok = a.buf.new_label();
    for &(shape, _) in &entries[..entries.len() - 2] {
        a.cmp32_ri(SCR3, shape as i32);
        a.jcc(Cc::E, ok);
    }
    // Clearing the only differing bit admits exactly the final two shapes.
    let bit = left ^ right;
    if bit.is_power_of_two() {
        a.and32_ri(SCR3, !bit);
        a.cmp32_ri(SCR3, (left & right) as i32);
        a.jcc(Cc::Ne, miss);
    } else if left.abs_diff(*right).is_power_of_two()
        && std::env::var_os("IBEX_JIT_NO_SHAPE_DELTA").is_none()
    {
        // A carry can change several bits even when the distance is a
        // single bit. SCR1 is free after the capacity check.
        shape_index(a, *left, *right, SCR3, SCR1, miss);
    } else {
        a.cmp32_ri(SCR3, *left as i32);
        a.jcc(Cc::E, ok);
        a.cmp32_ri(SCR3, *right as i32);
        a.jcc(Cc::Ne, miss);
    }
    a.buf.bind(ok);
    true
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn same_offsets_keep_the_full_span_and_replay_a_later_getter_once() {
    let source = r#"
        function total(list) {
            let sum=0;
            for(let i=0;i<list.length;i++){
                const v=list[i];
                sum+=v.x*v.y;
            }
            return sum;
        }
        let rows=[{x:2,y:1},{x:1.5,y:2,a:1},{x:4,y:2,b:2}], n=0, hits=0;
        for(let i=0;i<36;i++) n+=total(rows);
        rows[1]={get x(){++hits;return 3;},y:1};
        const delta=total(rows);
        globalThis.result=n+delta+100*hits;
    "#;
    crate::slots::check_storage_case(source, 581.0, |h| {
        h.insts.iter().any(|i| {
            !i.dead
                && matches!(i.op,
            crate::hir::HirOp::GuardInlineSlots { slots,last:1,.. }
            if slots.entries().len()==3 && slots.entries().iter().all(|&(_,s)|s==0))
        })
    });
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn numeric_pair_rejects_the_intervening_shape_before_the_second_load() {
    // The middle layout stores a different field at the second offset.
    // Accepting the whole interval would bypass its inherited getter.
    let source = r#"
        function total(rows) {
            let n = 0;
            for (let i = 0; i < rows.length; i++) {
                const r = rows[i];
                n += r.key * r.amount;
            }
            return n;
        }
        let a = {key:2.5, amount:2}, b = {key:4.5, other:4}, c = {key:1.5, amount:4, z:0};
        let rows = [a,c], n = 0, hits = 0;
        for (let i = 0; i < 40; i++) n += total(rows);
        Object.defineProperty(Object.prototype, "amount", {
            get() { ++hits; return this.other; }
        });
        rows[0] = b;
        rows[1] = {key:1.5, get amount(){ ++hits; return 8; }};
        n += total(rows);
        globalThis.result = n + 100 * hits;
    "#;
    crate::slots::check_storage_case(source, 670.0, |h| {
        h.insts.iter().any(|i| {
            !i.dead
                && matches!(i.op,
                crate::hir::HirOp::GuardInlineSlots { slots, last: 1, .. }
                if matches!(slots.entries(), [(a, 0), (b, 0)] if a.abs_diff(*b) == 2))
        })
    });
}

pub(in crate::arch) enum PairAccess {
    Write,
    Read(Label),
    // A hit supplies a pointer directly to the numeric storage check.
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    Object(Label),
}

impl X64Emitter<'_> {
    // @ref LLP 0032.002#2.3 — keep SCR0 (receiver) and SCR3 (value)
    // live for the ordinary property stub on every miss.
    pub(in crate::arch) fn cached_pair(&mut self, ic: u8, access: PairAccess, done: Label) -> bool {
        let Some(&(_, pair)) = self.hir.inline_pairs.iter().find(|&&(site, _)| site == ic) else {
            return false;
        };
        if std::env::var_os("IBEX_JIT_NO_INLINE_PAIR").is_some() {
            return false;
        }
        let miss = match access {
            PairAccess::Write => self.buf.new_label(),
            PairAccess::Read(miss) => miss,
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            PairAccess::Object(miss) => miss,
        };
        let write = matches!(access, PairAccess::Write);
        let mut a = X64Asm::new(&mut self.buf);
        const {
            assert!(SV_TAG_OBJECT == 0 && SV_EMPTY_BITS & SV_TAG_MASK != 0);
        }
        crate::arch::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR2, SCR0);
        a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR2, 1, 0);
        a.cmp8_ri(Gpr::Rdi, CELL_OBJECT);
        a.jcc(Cc::Ne, miss);
        let last = pair[0].1.max(pair[1].1);
        a.cmp32_ri(Gpr::Rdi, (i32::from(last) + 1) << 16);
        a.jcc(Cc::B, miss);
        let shape_miss = if write
            && a.buf.active == crate::arch::Section::Hot
            && std::env::var_os("IBEX_JIT_NO_PAIR_ADD").is_none()
        {
            add_on_miss(&mut a, ic, last, miss, done)
        } else {
            miss
        };
        if write {
            a.test32_ri(Gpr::Rdi, C_FLAG_FROZEN);
            a.jcc(Cc::Ne, miss);
            a.mov_rr(SCR1, SCR3);
            a.sar_imm(SCR1, 48);
            a.cmp32_ri(SCR1, ((VAL_PTAG_OBJECT as i64) >> 48) as i32);
            non_object_write(&mut a, pair, miss, shape_miss, done);
            check_barrier(&mut a, miss);
        }
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 4);
        let op = if write {
            Indexed::Object
        } else {
            Indexed::Read
        };
        if !indexed_access(&mut a, pair, op, shape_miss) {
            let hit = a.buf.new_label();
            for (i, (shape, slot)) in pair.into_iter().enumerate() {
                let next = if i == 0 {
                    a.buf.new_label()
                } else {
                    shape_miss
                };
                a.cmp32_ri(SCR1, shape as i32);
                a.jcc(Cc::Ne, next);
                let off = OBJ_OFF_SLOTS as i32 + i32::from(slot) * 4;
                if !write {
                    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, off);
                } else {
                    a.mov_mr32_sib(R_CAGE, SCR2, 1, off, SCR3);
                }
                if i == 0 {
                    a.jmp(hit);
                    a.buf.bind(next);
                }
            }
            a.buf.bind(hit);
        }
        if !write {
            check_read(&mut a, miss, done, matches!(access, PairAccess::Read(_)));
            a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
            a.or_rr(SCR0, SCR2);
        }
        a.jmp(done);
        if write {
            a.buf.bind(miss);
        }
        true
    }
}

// @ref LLP 0032.002#2.3 — the failed shape comparison follows all
// receiver checks and either an object barrier probe or exact null.
// SCR2 may hold a raw address. Rebuild the offset from the tagged input.
fn add_on_miss(a: &mut X64Asm<'_>, ic: u8, last: u16, miss: Label, done: Label) -> Label {
    use crate::arch::{
        Section,
        x86_64::{OFF_FM_PTR, R_VM},
        x86_64_enc::Gpr::{Rbp, Rdi},
    };
    let add = a.buf.new_label();
    let hit = a.buf.new_label();
    a.buf.set_section(Section::Far);
    a.buf.bind(add);
    a.mov32_rr(SCR2, SCR0);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
    a.test32_ri(SCR1, ibex_heap::FLAG_NON_EXTENSIBLE);
    a.jcc(Cc::Ne, miss);
    a.mov_rm64(Rdi, Rbp, OFF_FM_PTR);
    a.mov_rm64(Rdi, Rdi, FM_OFF_ICS as i32);
    a.add_ri32(Rdi, i32::from(ic) * SIZE_PIC4 as i32);
    for i in 0..4 {
        if i > 0 {
            a.add_ri32(Rdi, SIZE_PIC_ENTRY as i32);
        }
        a.mov_rm32(SCR1, Rdi, PIC_OFF_SHAPE_ID as i32);
        a.cmp_rm_sib(false, SCR1, R_CAGE, SCR2, 4);
        if i == 3 {
            a.jcc(Cc::Ne, miss);
        } else {
            a.jcc(Cc::E, hit);
        }
    }
    a.buf.bind(hit);
    // Compare the entire live kind/epoch word. An inherited setter
    // invalidates a transition even when the receiver shape is unchanged.
    a.mov_rm32(SCR1, R_VM, VM_OFF_PROTO_EPOCH as i32);
    a.shl32_imm(SCR1, 8);
    a.or32_ri(SCR1, C_PIC_ADD_INLINE);
    a.mov_rm32(SCR2, Rdi, PIC_OFF_KIND_EPOCH as i32);
    a.cmp32_rr(SCR1, SCR2);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR1, Rdi, PIC_OFF_SLOT as i32);
    // Only the two-layout capacity bound is known here.
    a.cmp32_ri(SCR1, i32::from(last));
    a.jcc(Cc::A, miss);
    a.mov_rm32(Rdi, Rdi, PIC_OFF_AUX_U32 as i32);
    a.test32_rr(Rdi, Rdi);
    a.jcc(Cc::E, miss);
    a.mov32_rr(SCR2, SCR0);
    a.lea_sib(SCR2, R_CAGE, SCR2, 1, 0);
    a.mov_ri64(SCR0, VAL_ETAG_NULL);
    a.cmp_rr(SCR3, SCR0);
    a.mov_ri32(SCR0, ibex_value::SmallValue::NULL.0 as i32);
    a.cmov32(Cc::E, SCR3, SCR0);
    a.mov_mr32_sib(SCR2, SCR1, 4, OBJ_OFF_SLOTS as i32, SCR3);
    a.mov_mr32(SCR2, 4, Rdi);
    a.jmp(done);
    a.buf.set_section(Section::Hot);
    add
}

// @ref LLP 0032.002#2.3 — SCR3 is an object. Replay the store through
// the normal stub if it could add the receiver to the remembered set.
fn check_barrier(a: &mut X64Asm<'_>, miss: Label) {
    #[cfg(test)]
    PAIR_STORE.set(true);
    use crate::arch::{x86_64::R_VM, x86_64_enc::Gpr::Rdi};
    if std::env::var_os("IBEX_JIT_NO_YOUNG_PAIR").is_some() {
        a.mov32_rr(SCR1, SCR3);
        a.mov_rm32(Rdi, R_VM, VM_OFF_NURSERY_START as i32);
        a.sub32_rr(SCR1, Rdi);
        a.mov_rm32(Rdi, R_VM, VM_OFF_NURSERY_SIZE as i32);
        a.cmp32_rr(SCR1, Rdi);
        a.jcc(Cc::B, miss);
        return;
    }
    // Nursery always begins at TEMPLATE_END. Compare the low 32 bits
    // of each displacement, so template pointers wrap out of range.
    let start = -(ibex_heap::TEMPLATE_END as i32);
    // @ref LLP 0032.002#2.3 — the low byte of Rdi is the already
    // checked cell kind. Replace it with the young-receiver bit while
    // retaining FLAG_REMEMBERED. An old value makes either test moot.
    if std::env::var_os("IBEX_JIT_NO_PAIR_MASK").is_none() {
        const { assert!(ibex_heap::FLAG_REMEMBERED & 0xff == 0) }
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_SIZE as i32);
        a.lea(SCR2, SCR0, start);
        a.cmp32_rr(SCR2, SCR1);
        a.setcc_raw(Cc::B, Rdi);
        a.lea(SCR2, SCR3, start);
        a.cmp32_rr(SCR2, SCR1);
        a.mov_ri32(SCR1, 1);
        a.cmov32(Cc::Ae, Rdi, SCR1);
        a.test32_ri(Rdi, ibex_heap::FLAG_REMEMBERED | 1);
        a.jcc(Cc::E, miss);
        a.mov32_rr(SCR2, SCR0);
        return;
    }
    let ok = a.buf.new_label();
    a.lea(SCR1, SCR2, start);
    a.mov_rm32(Rdi, R_VM, VM_OFF_NURSERY_SIZE as i32);
    a.cmp32_rr(SCR1, Rdi);
    a.jcc(Cc::B, ok);
    a.lea(SCR1, SCR3, start);
    a.cmp32_rr(SCR1, Rdi);
    a.jcc(Cc::Ae, ok);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
    a.test32_ri(SCR1, ibex_heap::FLAG_REMEMBERED);
    a.jcc(Cc::E, miss);
    a.buf.bind(ok);
}

fn pair_address(mut pair: crate::hir::InlinePair) -> Option<(u32, u32, u8, i32)> {
    if pair[0].1 > pair[1].1 {
        pair.swap(0, 1);
    }
    let [(base, first), (other, second)] = pair;
    let distance = base.abs_diff(other);
    let bytes = u32::from(second - first) * 4;
    if second == u16::MAX || !distance.is_power_of_two() || !bytes.is_power_of_two() {
        return None;
    }
    let scale = bytes / distance;
    if !(1..=8).contains(&scale) {
        return None;
    }
    Some((
        base,
        other,
        scale as u8,
        OBJ_OFF_SLOTS as i32 + i32::from(first) * 4,
    ))
}

// @ref LLP 0032.002#2.3 — the lower slot may still fit when the
// receiver has less capacity than another object of the same shape.
fn read_capacity(a: &mut X64Asm<'_>, base: u32, min: u16, max: u16, miss: Label) {
    use crate::arch::Section;
    a.cmp32_ri(SCR1, (i32::from(max) + 1) << 16);
    if min == max {
        a.jcc(Cc::B, miss);
        return;
    }
    let small = a.buf.new_label();
    let ready = a.buf.new_label();
    a.jcc(Cc::B, small);
    a.buf.set_section(Section::Far);
    a.buf.bind(small);
    a.cmp32_ri(SCR1, (i32::from(min) + 1) << 16);
    a.jcc(Cc::B, miss);
    a.cmp32_ri(SCR3, base as i32);
    a.jcc(Cc::Ne, miss);
    a.jmp(ready);
    a.buf.set_section(Section::Hot);
    a.buf.bind(ready);
}

pub(super) fn indexed_read(
    a: &mut X64Asm<'_>,
    pair: crate::hir::InlinePair,
    last: Option<u16>,
    miss: Label,
) -> bool {
    if a.buf.active != crate::arch::Section::Hot {
        return false;
    }
    if last.is_none()
        && let Some((base, other, scale, disp)) = pair_address(pair)
        && std::env::var_os("IBEX_JIT_NO_INDEX_READ").is_none()
    {
        read_capacity(
            a,
            base,
            pair[0].1.min(pair[1].1),
            pair[0].1.max(pair[1].1),
            miss,
        );
        let reg = shape_index(a, base, other, SCR3, SCR1, miss);
        a.mov_rm32_sib(SCR0, SCR2, reg, scale, disp);
        return true;
    }
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    if a.buf.factory_checks && std::env::var_os("IBEX_JIT_NO_RECORD_INDEX").is_none() {
        return record_read(a, pair, last, miss);
    }
    false
}

// @ref LLP 0032.002#2.3 — any odd multiplier permutes all 32-bit
// values. Divide the shape difference by its odd part so just the
// two permitted shapes give zero or the isolated low bit.
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
fn record_read(
    a: &mut X64Asm<'_>,
    mut pair: crate::hir::InlinePair,
    last: Option<u16>,
    miss: Label,
) -> bool {
    if pair[0].1 > pair[1].1 {
        pair.swap(0, 1);
    }
    let [(base, first), (other, second)] = pair;
    let distance = other.wrapping_sub(base);
    let bit = distance.isolate_lowest_one();
    let bytes = u32::from(second - first) * 4;
    let span = last.unwrap_or(0);
    if bit == 0
        || base.abs_diff(other).is_power_of_two()
        || second.checked_add(span).is_none_or(|v| v == u16::MAX)
        || bytes != 0 && (!bytes.is_power_of_two() || !(1..=8).contains(&(bytes / bit)))
        || bytes == 0 && last.is_some()
    {
        return false;
    }
    // An odd number is its own inverse modulo 8. Each Newton step
    // doubles the number of correct bits, reaching 32 in four steps.
    let odd = distance / bit;
    let mut inverse = odd;
    for _ in 0..4 {
        inverse = inverse.wrapping_mul(2u32.wrapping_sub(odd.wrapping_mul(inverse)));
    }
    read_capacity(a, base, first + span, second + span, miss);
    a.lea(SCR0, SCR3, base.wrapping_neg() as i32);
    a.imul32_rri(SCR3, SCR0, inverse);
    if bit == 1 {
        a.cmp32_ri(SCR3, 1);
        a.jcc(Cc::A, miss);
    } else {
        a.test32_ri(SCR3, !bit);
        a.jcc(Cc::Ne, miss);
    }
    let disp = OBJ_OFF_SLOTS as i32 + i32::from(first) * 4;
    let scale = (bytes / bit) as u8;
    if bytes == 0 {
        a.mov_rm32(SCR0, SCR2, disp);
    } else if last.is_some() {
        a.lea_sib(SCR0, SCR2, SCR3, scale, disp);
    } else {
        a.mov_rm32_sib(SCR0, SCR2, SCR3, scale, disp);
    }
    true
}

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
#[test]
fn record_index_rejects_every_other_shape_and_short_spans() {
    use crate::{arch::CodeBuf, driver_jit::JitEngine};
    let mut engine = JitEngine::new(Default::default());
    // The pair is ordered by slot in the emitter, independently of ID
    // order. Include equal offsets, odd and even gaps, and high ID bits.
    for (pair, last) in [
        ([(71, 2), (76, 2)], None),
        ([(76, 1), (71, 2)], None),
        ([(20, 2), (14, 1)], None),
        ([(76, 0), (71, 2)], Some(3)),
        ([(14, 0), (20, 4)], Some(1)),
        ([(4, 1), (0x7fff_fffd, 2)], Some(0)),
    ] {
        let mut buf = CodeBuf::new();
        let miss = buf.new_label();
        let mut a = X64Asm::new(&mut buf);
        a.mov32_rr(SCR1, Gpr::Rdi);
        assert!(record_read(&mut a, pair, last, miss));
        if last.is_some() {
            a.mov_rm32(SCR0, SCR0, 0);
        }
        a.ret();
        a.buf.bind(miss);
        a.xor32_rr(SCR0, SCR0);
        a.ret();
        let entry = engine.publish_code(&buf.finish().unwrap().0).unwrap();
        // SAFETY: SysV leaf. RSI and RDX are the shape and receiver.
        // On success RAX contains the selected packed word.
        let probe: unsafe extern "C" fn(u32, u32, *const u32) -> u32 =
            unsafe { core::mem::transmute(entry) };
        let row: [u32; 16] = std::array::from_fn(|i| i as u32 + 1);
        for shape in (0..100u32).chain([
            pair[0].0 ^ 0x8000_0000,
            pair[1].0 ^ 0x8000_0000,
            pair[1].0,
            u32::MAX,
        ]) {
            for cap in 0..=8u16 {
                let expected = pair
                    .iter()
                    .find(|&&(id, slot)| id == shape && slot + last.unwrap_or(0) < cap)
                    .map_or(0, |&(_, slot)| row[OBJ_OFF_SLOTS / 4 + usize::from(slot)]);
                // SAFETY: all candidate slots are in row and the engine
                // keeps this entry live for the duration of the test.
                let got = unsafe { probe(u32::from(cap) << 16 | 0xff02, shape, row.as_ptr()) };
                assert_eq!(got, expected, "{pair:?} {shape} {cap}");
            }
        }
    }
}

// Directed subtraction maps the two shapes to zero and one set bit.
// The mask excludes every other 32-bit pattern, including wraparound.
fn shape_index(
    a: &mut X64Asm<'_>,
    base: u32,
    other: u32,
    shape: Gpr,
    tmp: Gpr,
    miss: Label,
) -> Gpr {
    a.mov_ri32(tmp, base as i32);
    let reg = if base < other {
        a.sub32_rr(shape, tmp);
        shape
    } else {
        a.sub32_rr(tmp, shape);
        tmp
    };
    a.test32_ri(reg, !base.abs_diff(other));
    a.jcc(Cc::Ne, miss);
    reg
}

enum Indexed {
    Read,
    Object,
    Null,
}

// @ref LLP 0032.002#2.3 — the caller checked capacity for both slots and
// any required write barrier. Keep SCR0 and SCR3 intact on a miss.
fn indexed_access(
    a: &mut X64Asm<'_>,
    pair: crate::hir::InlinePair,
    op: Indexed,
    miss: Label,
) -> bool {
    use crate::arch::x86_64_enc::Gpr::Rdi;
    let Some((base, other, scale, disp)) = pair_address(pair) else {
        return false;
    };
    let disable = match op {
        Indexed::Object => "IBEX_JIT_NO_INDEX_STORE",
        Indexed::Read => "IBEX_JIT_NO_INDEX_READ",
        Indexed::Null => "IBEX_JIT_NO_INDEX_NULL",
    };
    if std::env::var_os(disable).is_some() {
        return false;
    }
    a.lea_sib(SCR2, R_CAGE, SCR2, 1, 0);
    let reg = shape_index(a, base, other, SCR1, Rdi, miss);
    if matches!(op, Indexed::Read) {
        a.mov_rm32_sib(SCR2, SCR2, reg, scale, disp);
    } else {
        if matches!(op, Indexed::Null) {
            // Only overwrite the tagged value after the final guard.
            a.mov_ri32(SCR3, ibex_value::SmallValue::NULL.0 as i32);
        }
        a.mov_mr32_sib(SCR2, reg, scale, disp, SCR3);
    }
    true
}

#[test]
fn scaled_addresses_identify_exactly_two_shapes_in_either_order() {
    for (first, second) in [(31_u32, 33_u32), (33, 31), (2, 6), (2, 3)] {
        let p = [(second, 8), (first, 7)];
        let (base, other, scale, disp) = pair_address(p).unwrap();
        for shape in (0..70).chain([u32::MAX]) {
            let index = if base < other {
                shape.wrapping_sub(base)
            } else {
                base.wrapping_sub(shape)
            };
            let hit = (index & !base.abs_diff(other) == 0)
                .then(|| disp + index as i32 * i32::from(scale));
            let slot = p
                .iter()
                .find(|e| e.0 == shape)
                .map(|p| OBJ_OFF_SLOTS as i32 + 4 * i32::from(p.1));
            assert_eq!(hit, slot);
        }
    }
    for p in [
        [(3, 0), (6, 1)],
        [(3, 0), (4, 3)],
        [(7, 1), (8, 1)],
        [(1, 0), (9, 1)],
        [(2, 0), (3, 4)],
        [(2, u16::MAX - 1), (3, u16::MAX)],
    ] {
        assert_eq!(pair_address(p), None);
    }
}

// @ref LLP 0032.002#2.3 — only null may be stored here without a
// barrier. The receiver kind, both offsets and writability are checked.
fn non_object_write(
    a: &mut X64Asm<'_>,
    pair: crate::hir::InlinePair,
    miss: Label,
    shape_miss: Label,
    done: Label,
) {
    use crate::arch::{Section, x86_64_enc::Gpr::Rdi};
    if a.buf.active != Section::Hot || std::env::var_os("IBEX_JIT_NO_NULL_STORE").is_some() {
        a.jcc(Cc::Ne, miss);
        return;
    }
    let test = a.buf.new_label();
    a.jcc(Cc::Ne, test);
    a.buf.set_section(Section::Far);
    a.buf.bind(test);
    a.mov_ri64(SCR1, VAL_ETAG_NULL);
    a.cmp_rr(SCR3, SCR1);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 4);
    if indexed_access(a, pair, Indexed::Null, shape_miss) {
        a.jmp(done);
        a.buf.set_section(Section::Hot);
        return;
    }
    a.mov_ri32(Rdi, ibex_value::SmallValue::NULL.0 as i32);
    for (i, (shape, slot)) in pair.into_iter().enumerate() {
        let next = if i == 0 {
            a.buf.new_label()
        } else {
            shape_miss
        };
        a.cmp32_ri(SCR1, shape as i32);
        a.jcc(Cc::Ne, next);
        a.mov_mr32_sib(
            R_CAGE,
            SCR2,
            1,
            OBJ_OFF_SLOTS as i32 + i32::from(slot) * 4,
            Rdi,
        );
        a.jmp(done);
        if i == 0 {
            a.buf.bind(next);
        }
    }
    a.buf.set_section(Section::Hot);
}

// @ref LLP 0032.002#2.3 — the product entry requires an object, while
// a generic property access can also return null.
fn check_read(a: &mut X64Asm<'_>, miss: Label, done: Label, nullable: bool) {
    use crate::arch::Section;
    a.test32_ri(SCR2, SV_TAG_MASK);
    if !nullable
        || a.buf.active != Section::Hot
        || std::env::var_os("IBEX_JIT_NO_NULL_READ").is_some()
    {
        a.jcc(Cc::Ne, miss);
        return;
    }
    let test = a.buf.new_label();
    a.jcc(Cc::Ne, test);
    a.buf.set_section(Section::Far);
    a.buf.bind(test);
    a.cmp32_ri(SCR2, ibex_value::SmallValue::NULL.0 as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_ri64(SCR0, VAL_ETAG_NULL);
    a.jmp(done);
    a.buf.set_section(Section::Hot);
}

#[cfg(test)]
thread_local! {
    static PAIR_STORE: std::cell::Cell<bool> = const {std::cell::Cell::new(false)};
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn paired_writes_keep_the_last_young_object_across_collections() {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_value::Value;
    use ibex_vm::{Vm, VmConfig};
    let src = r#"
        function replace(rows, value) {
            let count = 0;
            for (let i=0; i<rows.length; ++i) {
                const r = rows[i];
                if (r.next) ++count;
                r.next = value;
            }
            return count;
        }
        var proto = {next:{}}, a = {next:{}, pad:1}, b = {pad:2, next:{}};
        var rows = [null, a, b], n = 0;
        for (let i=0; i<64; ++i) {
            rows[0] = Object.create(proto);
            if (replace(rows, {}) !== 3) throw i;
        }
        rows[0] = a;
        function write() {
            // Exercise old and young receivers with the same shape, first
            // with a promoted value, then with a fresh one.
            rows[0] = {next:null, pad:1};
            replace(rows, a);
            if (rows[0].next !== a || b.next !== a) throw "old object";
            replace(rows, null);
            if (replace(rows, null) !== 0) throw "null read";
            // The first object write must remember both old receivers.
            // The second replaces the only references to the young payload.
            replace(rows, {num:-1});
            replace(rows, {num:++n});
        }
        function check() {
            return rows[0].next === a.next && a.next === b.next && a.next.num === n &&
                a.pad === 1 && b.pad === 2;
        }
    "#;
    let code = compile_source(
        src,
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut vm = Vm::new(VmConfig {
        lockdown: false,
        ..Default::default()
    })
    .unwrap();
    crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 4);
    PAIR_STORE.set(false);
    vm.run_module(code).unwrap();
    if std::env::var_os("IBEX_JIT_NO_INLINE_PAIR").is_none() {
        assert!(PAIR_STORE.get());
    }
    vm.collect_minor().unwrap();
    for _ in 0..3 {
        vm.call_global("write", &[]).unwrap();
        vm.collect_minor().unwrap();
        assert_eq!(vm.call_global("check", &[]).unwrap(), Value::TRUE);
    }
    vm.collect_major().unwrap();
    assert_eq!(vm.call_global("check", &[]).unwrap(), Value::TRUE);
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn reversed_fields_follow_their_shapes_and_replay_a_getter_once() {
    let source = r#"
        function score(list) {
            let n=0;
            for(let i=0;i<list.length;i++){
                const row = list[i];
                if(row.left) n+=1;
                if(row.right) n+=10;
            }
            return n;
        }
        let a = {left:{},right:null}, b = {right:"yes",left:0};
        let rows = [a,b], n=0, hits=0;
        for(let i=0;i<32;i++) n+=score(rows);
        a.left=null;
        b.right=0;
        b.left=1.5;
        n+=score(rows);
        rows[0]={right:{},get left(){++hits;return false;}};
        n+=score(rows);
        globalThis.result=n+hits*100;
    "#;
    crate::slots::check_storage_case(source, 464.0, |hir| {
        let mut order = [false; 2];
        for i in &hir.insts {
            if !i.dead
                && let crate::hir::HirOp::LoadObjSlotPoly { slots, .. } = i.op
                && let [first, second] = slots.entries()
                && let Some((base, other, ..)) = pair_address([*first, *second])
            {
                order[usize::from(base < other)] = true;
            }
        }
        order == [true, true]
    });
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn paired_additions_recheck_the_live_prototype_and_preserve_operands() {
    let source = r#"
        function replace(rows, value) {
            "use strict";
            let n = 0;
            for (let i=0; i<rows.length; ++i) {
                rows[i].next = value;
                ++n;
            }
            return n;
        }
        const proto = {next:{}};
        const a = {next:{}, pad:1}, b = {pad:2, next:{}};
        const rows = [null, a, b];
        let count = 0, hits = 0, seen;
        for (let i=0; i<64; ++i) {
            const row = rows[0] = Object.create(proto);
            const value = i % 2 ? {} : null;
            count += replace(rows, value);
            if (!Object.hasOwn(row,"next") || row.next !== value || a.next !== value ||
                b.next !== value || a.pad !== 1 || b.pad !== 2) throw "slot";
        }
        const row = rows[0] = Object.create(proto);
        Object.defineProperty(proto, "next", {set(v) {
            ++hits;
            if (this !== row) throw "receiver";
            seen = v;
            if (v === null) throw "null";
        }});
        count += replace(rows, a);
        if (seen !== a || Object.hasOwn(row, "next")) throw "setter";
        try { replace(rows, null); } catch (e) { if (e !== "null") throw e; }
        if (seen !== null || a.next !== a || b.next !== a) throw "order";
        globalThis.result = count + 100 * hits;
    "#;
    crate::slots::check_storage_case(source, 395.0, |h| {
        h.insts.iter().any(|i| {
            !i.dead
                && matches!(i.op, crate::hir::HirOp::PutById { ic, .. }
                if h.inline_pairs.iter().any(|&(site, _)| site == ic))
        })
    });
}

// @ref LLP 0032.002#2.3 — the two candidate fields can point to
// either kind of value. No prediction replaces an actual property read.
fn link_slots(
    hir: &crate::hir::HirFunction,
    receiver: ValId,
    numeric: crate::hir::InlineSlots,
) -> Option<[u16; 2]> {
    // Limit compile work even when a large function has many numeric reads.
    hir.insts.iter().take(128).find_map(|i| {
        let crate::hir::HirOp::LoadObjSlotPoly { obj, slots, .. } = i.op else {
            return None;
        };
        let &[(x, left), (y, right)] = slots.entries() else {
            return None;
        };
        (!i.dead && obj == receiver && left != right
            && left.max(right) < u16::MAX
            && [x, y].iter().all(|s| numeric.entries().iter().any(|(id, _)| id == s)))
            .then_some([left, right])
    })
}

pub(super) fn prefetch_links(
    a: &mut X64Asm<'_>,
    hir: &crate::hir::HirFunction,
    receiver: ValId,
    slots: crate::hir::InlineSlots,
) {
    let Some(fields) = link_slots(hir, receiver, slots) else { return };
    if std::env::var_os("IBEX_JIT_NO_PREFETCH_LINKS").is_some() {
        return;
    }
    const { assert!(SV_TAG_OBJECT == 0 && SV_EMPTY_BITS & SV_TAG_MASK != 0) }
    // SCR2 still points at the live ordinary receiver. Its numeric guard
    // need not cover both offsets. Ignore non-objects by hinting the
    // receiver itself, keeping every prefetch inside the cage.
    let end = a.buf.new_label();
    let cap = i32::from(fields[0].max(fields[1])) + 1;
    a.cmp32_mi(SCR2, 0, cap << 16);
    a.jcc(Cc::B, end);
    a.mov_rr(SCR3, SCR2);
    a.sub_rr(SCR3, R_CAGE);
    for slot in fields {
        a.mov_rm32(SCR1, SCR2, OBJ_OFF_SLOTS as i32 + i32::from(slot) * 4);
        a.test32_ri(SCR1, SV_TAG_MASK);
        a.cmov32(Cc::Ne, SCR1, SCR3);
        a.prefetch_t0(R_CAGE, SCR1);
    }
    a.buf.bind(end);
    #[cfg(test)]
    PREFETCHED.set(true);
}

#[cfg(test)]
thread_local! {
    static PREFETCHED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn link_hints_preserve_mixed_fields_and_late_getters() {
    PREFETCHED.set(false);
    let source = r#"
        function Box() { this.seen = 0; }
        function scan(rows, limits) {
            let b = new Box(), n = limits.u * limits.v;
            for (let i=0; i<rows.length; i++) {
                let r = rows[i];
                if (r.x < limits.max) n++;
                if (r.a) n+=2;
                if (r.x > limits.min) n++;
                if (r.b) n+=4;
                if (r.x < 10) n++;
            }
            return n + b.seen;
        }
        let a={x:1.5,a:{},b:null},b={x:2.5,b:{},a:null};
        let limits={min:0.125,max:5.25,u:1.5,v:2}, rows=[a,b],n=0,hits=0;
        for (let i=0;i<32;i++) n+=scan(rows, limits);
        a.b=1.5;
        b.a="str";
        n+=scan(rows, limits);
        a.b=null;
        b.a=0;
        Object.defineProperty(b,"b",{get(){hits++;return 1;}});
        n+=scan(rows, limits);
        globalThis.result=n+100*hits;
    "#;
    crate::slots::check_storage_case(source, 616.0, |h| {
        h.insts.iter().any(|i| !i.dead && matches!(i.op,
            crate::hir::HirOp::GuardInlineSlots { val, slots, last: 0, .. }
            if link_slots(h, val, slots).is_some()))
    });
    if std::env::var_os("IBEX_JIT_NO_PREFETCH_LINKS").is_none()
        && std::env::var_os("IBEX_JIT_NO_FAST_BOXES").is_none()
    {
        assert!(PREFETCHED.get());
    }
}
