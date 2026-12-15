//! @ref LLP 0032.002#2.2 — inline a short lookup when its hit returns the entry.
use super::*;
use crate::arch::x86_64::F_SCR1;
use crate::arch::x86_64_call::check_tag;
use crate::arch::x86_64_slots::global::small_record;
use ibex_value::SmallValue;

#[cfg(test)]
thread_local! {
    pub(in crate::arch) static EMITTED_LOOKUP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl X64Emitter<'_> {
    // At this point SCR0 holds the list and the call has passed prepare().
    // Keep the frame and argument base intact on every speculative miss.
    pub(super) fn emit_lookup(&mut self, key: ValId, shape: u32, hit: Label) {
        #[cfg(test)]
        EMITTED_LOOKUP.set(true);
        let mut a = X64Asm::new(&mut self.buf);
        let miss = a.buf.new_label();
        // SCR1 contains the checked direct entry. This probe cannot call out.
        a.push(SCR1);
        a.movq_xmm_gpr(F_SCR0, SCR2);
        a.movq_xmm_gpr(F_SCR1, SCR3);
        check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR2, SCR0);
        self.load_gp(SCR0, key);
        let mut a = X64Asm::new(&mut self.buf);
        check_tag(&mut a, VAL_PTAG_STRING);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR0, SCR0);
        probe(&mut a, shape, Output::Entry, miss);
        a.pop(SCR1);
        a.jmp(hit);
        a.buf.bind(miss);
        a.pop(SCR1);
        a.movq_gpr_xmm(SCR2, F_SCR0);
        a.movq_gpr_xmm(SCR3, F_SCR1);
    }
}

pub(in crate::arch) enum Output {
    Entry,
    Payload,
    // Keep both the packed payload and its fuel cost private in the walker.
    Pending,
}

// SCR0 and SCR2 are the untagged string and list offsets. An entry
// returns the item or false. A mapper returns its second field or the
// original string. Leave a pending result in SCR0 and its cost in RDI.
pub(in crate::arch) fn probe(a: &mut X64Asm<'_>, shape: u32, output: Output, miss: Label) {
    let map = !matches!(output, Output::Entry);
    let done = a.buf.new_label();
    let found = a.buf.new_label();
    let again = a.buf.new_label();
    let equal = a.buf.new_label();
    let calls = if map { 2 } else { 1 };
    a.mov_ri32(Gpr::Rdi, calls);
    a.buf.bind(again);
    // The loop tests for null before charging the taken backedge.
    // Count a visit even on the edge that immediately returns a hit.
    a.add_ri32(Gpr::Rdi, 1);
    for reg in [SCR2, SCR1] {
        a.test32_ri(reg, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.test32_rr(reg, reg);
        a.jcc(Cc::E, miss);
        small_record(a, reg, SCR3, shape, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, reg, 1, OBJ_OFF_SLOTS as i32);
    }
    a.mov32_rr(SCR3, SCR1);
    a.and32_ri(SCR3, SV_TAG_MASK);
    a.cmp32_ri(SCR3, SV_TAG_STRING as i32);
    a.jcc(Cc::Ne, miss);
    a.and32_ri(SCR1, !SV_TAG_MASK);
    a.jcc(Cc::E, miss);
    a.cmp32_rr(SCR1, SCR0);
    a.jcc(Cc::E, equal);
    // A shared prefix is insufficient for equality. Compare all
    // four payload bytes only for inline strings of the same width.
    a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, 0);
    a.cmp8_ri(SCR3, CELL_STRING_INLINE);
    a.jcc(Cc::Ne, miss);
    a.xor_rm64_sib(SCR3, R_CAGE, SCR1, 0);
    a.test32_ri(SCR3, C_FLAG_TWO_BYTE | 0xff);
    a.jcc(Cc::Ne, miss);
    let bytes = core::mem::offset_of!(ibex_heap::StringInlineCell, byte_len) as i32;
    for reg in [SCR0, SCR1] {
        a.cmp32_mi_sib(R_CAGE, reg, bytes, 4);
        a.jcc(Cc::Ne, miss);
    }
    a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, STR_INLINE_OFF_DATA as i32);
    a.cmp_rm_sib(false, SCR3, R_CAGE, SCR1, STR_INLINE_OFF_DATA as i32);
    a.jcc(Cc::E, equal);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32 + 4);
    a.cmp32_ri(SCR2, SmallValue::NULL.0 as i32);
    a.jcc(Cc::E, done);
    let limit = calls
        + if std::env::var_os("IBEX_JIT_NO_WIDE_LOOKUP").is_none() {
            8
        } else {
            4
        };
    a.cmp32_ri(Gpr::Rdi, limit);
    a.jcc(Cc::B, again);
    a.jmp(miss);
    a.buf.bind(done);
    if matches!(output, Output::Pending) {
        a.or32_ri(SCR0, SV_TAG_STRING);
    } else if map {
        a.mov_ri64(SCR1, VAL_PTAG_STRING);
        a.or_rr(SCR0, SCR1);
    } else {
        a.mov_ri64(SCR0, VAL_ETAG_FALSE);
    }
    a.jmp(found);
    a.buf.bind(equal);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32);
    if map {
        // Both object headers were checked above. A packed string or
        // object can be unpacked without a helper. Retry everything else.
        const {
            assert!(SV_TAG_OBJECT == 0 && SV_TAG_STRING == 1);
        }
        a.mov_rm32_sib(SCR1, R_CAGE, SCR1, 1, OBJ_OFF_SLOTS as i32 + 4);
        a.test32_ri(SCR1, SV_TAG_MASK & !SV_TAG_STRING);
        a.jcc(Cc::Ne, miss);
        if matches!(output, Output::Pending) {
            a.mov32_rr(SCR0, SCR1);
            a.and32_ri(SCR1, !SV_TAG_MASK);
            a.jcc(Cc::E, miss);
            a.buf.bind(found);
            return;
        }
        let tagged = a.buf.new_label();
        a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
        a.test32_ri(SCR1, SV_TAG_STRING);
        a.jcc(Cc::E, tagged);
        a.mov_ri64(SCR0, VAL_PTAG_STRING);
        a.and32_ri(SCR1, !SV_TAG_MASK);
        a.buf.bind(tagged);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, miss);
    } else {
        a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
    }
    a.or_rr(SCR0, SCR1);
    a.buf.bind(found);
    a.mov_rm32(SCR1, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_rr(SCR1, Gpr::Rdi);
    a.jcc(Cc::Be, miss);
    a.sub32_rr(SCR1, Gpr::Rdi);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR1);
    a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
    a.xor32_rr(SCR0, SCR0);
}

// @ref LLP 0032.003#2.2 — prove the complete loop before replacing
// the repeated guards at entry. Neither return executes a callback.
// The sole taken backedge tests the cursor *before* entering the body.
struct Scan {
    cursor: (u32, i32),
    item: (u32, i32),
    next: i32,
}

fn select(h: &HirFunction) -> Option<Scan> {
    use crate::hir::{HirOp::*, Terminator::*};
    if h.has_exc_handlers || h.entry_bc_pc != 0 || h.blocks.len() != 6 {
        return None;
    }
    let ops = |i: usize| {
        h.blocks[i]
            .insts
            .iter()
            .map(|id| &h.insts[id.0 as usize])
            .filter(|op| !op.dead)
            .collect::<Vec<_>>()
    };
    // The preheader passes the second argument into the null test.
    let start = &h.blocks[0];
    let begin = ops(0);
    let [key, list, nil] = begin.as_slice() else {
        return None;
    };
    let Jump {
        target,
        args,
        is_backedge: false,
    } = &start.term
    else {
        return None;
    };
    if args != &[list.val]
        || !matches!(key.op, EntryReg(0))
        || !matches!(list.op, EntryReg(1))
        || !matches!(nil.op, ConstTagged(VAL_ETAG_NULL))
    {
        return None;
    }
    let header = &h.blocks[target.0 as usize];
    let &[link] = header.params.as_slice() else {
        return None;
    };
    let test = ops(target.0 as usize);
    let [go] = test.as_slice() else { return None };
    let Branch {
        cond,
        then_bb,
        then_args,
        else_bb,
        else_args,
        then_backedge: true,
        else_backedge: false,
    } = &header.term
    else {
        return None;
    };
    let body = &h.blocks[then_bb.0 as usize];
    let &[_, row] = body.params.as_slice() else {
        return None;
    };
    if !matches!(go.op,TaggedStrictNeq{a,b} if a==link && b==nil.val)
        || *cond != go.val
        || then_args != &[key.val, link]
        || !else_args.is_empty()
    {
        return None;
    }
    let end = ops(else_bb.0 as usize);
    let [no] = end.as_slice() else { return None };
    if !matches!(no.op, ConstTagged(VAL_ETAG_FALSE))
        || !matches!(h.blocks[else_bb.0 as usize].term,Return(v) if v==no.val)
    {
        return None;
    }
    // A hit returns the checked item. Only a miss reads the next link.
    let reads = ops(then_bb.0 as usize);
    let [left, item, right, field, cmp] = reads.as_slice() else {
        return None;
    };
    let Branch {
        cond,
        then_bb,
        then_args,
        else_bb,
        else_args,
        then_backedge: false,
        else_backedge: false,
    } = &body.term
    else {
        return None;
    };
    if *cond != cmp.val
        || !matches!(cmp.op,TaggedStrictNeq{a,b} if a==field.val && b==key.val)
        || !then_args.is_empty()
        || !else_args.is_empty()
        || !ops(else_bb.0 as usize).is_empty()
        || !matches!(h.blocks[else_bb.0 as usize].term,Return(v) if v==item.val)
    {
        return None;
    }
    let advance = ops(then_bb.0 as usize);
    let [next] = advance.as_slice() else {
        return None;
    };
    if !matches!(&h.blocks[then_bb.0 as usize].term,Jump{target:t,args,is_backedge:false} if t==target && args==&[next.val])
    {
        return None;
    }
    // Both records use inline slots covered even at the smaller of
    // the two ordinary capacities accepted by small_record.
    let read = |obj, guard: &crate::hir::HirInst, load: &crate::hir::HirInst| {
        let GuardObjShape {
            val,
            shape_id,
            min_inline_cap,
            ..
        } = guard.op
        else {
            return None;
        };
        let LoadObjSlot { obj: checked, slot } = load.op else {
            return None;
        };
        (checked == guard.val
            && val == obj
            && slot < min_inline_cap
            && min_inline_cap <= 4
            && !h.overflow_caps.contains_key(&shape_id))
        .then_some((shape_id, OBJ_OFF_SLOTS as i32 + 4 * i32::from(slot)))
    };
    Some(Scan {
        cursor: read(row, left, item)?,
        item: read(item.val, right, field)?,
        next: read(row, left, next)?.1,
    })
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn try_string_lookup(&mut self) {
        use crate::arch::x86_64::{OFF_FP_REGS, OFF_OUT_RET};
        use Gpr::{R8, R9, R10, Rbp, Rcx, Rdi};
        let Some(s) = select(self.hir) else { return };

        if std::env::var_os("IBEX_JIT_NO_LINK_SCAN").is_some() {
            return;
        }
        #[cfg(test)]
        EMITTED_STRINGS.set(true);
        let mut a = X64Asm::new(&mut self.buf);
        let miss = a.buf.new_label();
        let again = a.buf.new_label();
        let hit = a.buf.new_label();
        let next = a.buf.new_label();
        let done = a.buf.new_label();
        a.mov_rm64(SCR2, Rbp, OFF_FP_REGS);
        a.mov_rm64(SCR0, SCR2, 0);
        check_tag(&mut a, VAL_PTAG_STRING);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(R8, SCR0);
        a.test32_rr(R8, R8);
        a.jcc(Cc::E, miss);
        a.mov_rm32_sib(R9, R_CAGE, R8, 1, 4);
        a.mov_rm64(SCR0, SCR2, 8);
        check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(R10, SCR0);
        a.xor32_rr(Rcx, Rcx);
        a.buf.bind(again);
        a.add_ri32(Rcx, 1);
        a.test32_rr(R10, R10);
        a.jcc(Cc::E, miss);
        small_record(&mut a, R10, SCR3, s.cursor.0, miss);
        a.mov_rm32_sib(Rdi, R_CAGE, R10, 1, s.cursor.1);
        // The same header proves both own reads. Load the next link
        // while chasing the item, but inspect it only on a mismatch.
        a.mov_rm32_sib(R10, R_CAGE, R10, 1, s.next);
        a.test32_ri(Rdi, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.test32_rr(Rdi, Rdi);
        a.jcc(Cc::E, miss);
        small_record(&mut a, Rdi, SCR3, s.item.0, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, Rdi, 1, s.item.1);
        a.sub_ri32(SCR0, SV_TAG_STRING as i32);
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.cmp32_rr(SCR0, R8);
        a.jcc(Cc::E, hit);
        a.cmp_rm_sib(false, R9, R_CAGE, SCR0, 4);
        a.jcc(Cc::Ne, next);
        // Distinct references can compare equal. With equal UTF-16
        // lengths, reject only disjoint first or last words in the
        // same inline encoding. Equal ends still need the full test.
        a.mov_rm32_sib(SCR3, R_CAGE, R8, 1, 0);
        a.cmp8_ri(SCR3, CELL_STRING_INLINE);
        a.jcc(Cc::Ne, miss);
        a.xor_rm64_sib(SCR3, R_CAGE, SCR0, 0);
        a.test32_ri(SCR3, C_FLAG_TWO_BYTE | 0xff);
        a.jcc(Cc::Ne, miss);
        let bytes = core::mem::offset_of!(ibex_heap::StringInlineCell, byte_len) as i32;
        a.mov_rm32_sib(SCR2, R_CAGE, R8, 1, bytes);
        a.cmp_rm_sib(false, SCR2, R_CAGE, SCR0, bytes);
        a.jcc(Cc::Ne, miss);
        a.cmp32_ri(SCR2, 4);
        a.jcc(Cc::B, miss);
        a.mov_rm32_sib(SCR3, R_CAGE, R8, 1, STR_INLINE_OFF_DATA as i32);
        a.cmp_rm_sib(false, SCR3, R_CAGE, SCR0, STR_INLINE_OFF_DATA as i32);
        a.jcc(Cc::Ne, next);
        a.lea_sib(SCR1, R8, SCR2, 1, -4);
        a.lea_sib(SCR0, SCR0, SCR2, 1, -4);
        a.mov_rm32_sib(SCR3, R_CAGE, SCR1, 1, STR_INLINE_OFF_DATA as i32);
        a.cmp_rm_sib(false, SCR3, R_CAGE, SCR0, STR_INLINE_OFF_DATA as i32);
        a.jcc(Cc::E, miss);
        a.buf.bind(next);
        a.test32_ri(R10, SV_TAG_MASK);
        let end = a.buf.new_label();
        a.jcc(Cc::Ne, end);
        // Limit speculative work on cycles or a late miss. No guest
        // effect, allocation or fuel debit has occurred yet.
        a.cmp32_ri(Rcx, 128);
        a.jcc(Cc::B, again);
        a.jmp(miss);
        a.buf.bind(end);
        a.cmp32_ri(R10, SmallValue::NULL.0 as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_ri64(SCR0, VAL_ETAG_FALSE);
        a.jmp(done);
        a.buf.bind(hit);
        a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, Rdi);
        a.buf.bind(done);
        // The call is already paid. Each non-null link costs exactly
        // one backedge. Leave refills to the ordinary loop.
        a.mov_rm32(SCR1, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.cmp32_rr(SCR1, Rcx);
        a.jcc(Cc::Be, miss);
        a.sub32_rr(SCR1, Rcx);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR1);
        a.mov_rm64(SCR1, Rbp, OFF_OUT_RET);
        a.mov_mr64(SCR1, 0, SCR0);
        a.xor32_rr(SCR0, SCR0);
        self.emit_epilogue_return_eax();
        self.buf.bind(miss);
    }
}

#[cfg(all(test, unix, target_arch = "x86_64", feature = "jit"))]
thread_local! {
    static EMITTED_STRINGS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(all(test, unix, target_arch = "x86_64", feature = "jit"))]
#[test]
fn string_field_lookup_keeps_ambiguous_values_and_late_guards() {
    let source = r#"
        function find(key, row) {
            while (row !== null) {
                if (row.record.name === key) return row.record;
                row = row.next;
            }
            return false;
        }
        let item = { name: "shared-B-trail" }, other = { name: "shared-A-trail" };
        let row = { record: other, next: { record: item, next: null } };
        for (let i=0; i<40; i++) {
            if (find(item.name, row) !== item || find("never", row) !== false) throw 1;
            if (find(other.name, row) !== other) throw 9;
        }
        let checks = 0;
        function verify(name, key, expected) {
            item.name = name;
            if (find(key, row) !== expected) throw 2;
            checks++;
        }
        verify(item.name, "xshared-B-trail".slice(1), item);
        verify("Ā🐝aaa", "Ā🐝aab", false);
        verify("a", "Ā", false);
        verify("Ā", "Ā", item);
        verify("abc", "xabc".slice(1), item);
        verify(-0, 0, item);
        verify(NaN, NaN, false);
        verify(27n, 27n, item);
        verify(item, item, item);
        verify(null, null, item);
        verify(false, 0, false);
        let deep = row;
        for (let i=0; i<150; i++) deep = { record: other, next: deep };
        item.name = "last";
        if (find("last", deep) !== item) throw 3;
        let calls = 0;
        Object.defineProperty(item, "name", { get() { calls++; throw 7; } });
        try { find("new", row); throw 8; } catch (e) { if (e !== 7) throw e; }
        globalThis.result = checks + calls;
    "#;
    EMITTED_STRINGS.set(false);
    crate::slots::check_storage_case(source, 12.0, |h| {
        h.insts.iter().any(|i| {
            matches!(i.op, crate::hir::HirOp::TaggedStrictNeq { a, .. }
            if matches!(h.inst(a).op, crate::hir::HirOp::LoadObjSlot { .. }))
        })
    });
    if std::env::var_os("IBEX_JIT_NO_LINK_SCAN").is_none() {
        assert!(EMITTED_STRINGS.get());
    }
}
