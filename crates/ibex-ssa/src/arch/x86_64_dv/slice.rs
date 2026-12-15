//! @ref LLP 0032.001#2.3 — short string slices between captured indices.
use super::*;
use crate::arch::{Label, x86_64_call, x86_64_mem};
use crate::hir::{HirOp, InstId, NumBinOp};

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

struct Slice {
    n: usize,
    epoch: u32,
    text: ValId,
    start: u8,
    end: u8,
    inclusive: bool,
    result: ValId,
}

impl X64Emitter<'_> {
    fn slice_window(&self, ids: &[InstId]) -> Option<Slice> {
        use HirOp::*;
        let h = self.hir;
        if self.packed_uses.is_empty()
            || h.string_slices.is_empty()
            || !matches!(h.insts[ids[0].0 as usize].op, GetById { .. })
        {
            return None;
        }
        let live = |(i, id): (usize, &InstId)| {
            let ins = &h.insts[id.0 as usize];
            (!ins.dead).then_some((i + 1, ins))
        };
        let mut it = ids.iter().enumerate().filter_map(live);
        let cell = |op: &HirOp| {
            let LoadCell(v) = op else { return None };
            let Loc::RematUpval(uv) = self.lir.val_loc[v.0 as usize] else {
                return None;
            };
            Some(uv)
        };
        let (_, get) = it.next()?;
        let &(_, epoch) = h.string_slices.iter().find(|(v, _)| *v == get.val)?;
        let (_, first) = it.next()?;
        let start = cell(&first.op)?;
        let (_, last) = it.next()?;
        let end = cell(&last.op)?;
        let (mut n, mut call) = it.next()?;
        let mut stop = last.val;
        let inclusive = if let GuardNum { val, .. } = call.op {
            let (_, sum) = it.next()?;
            let F64Bin {
                op: NumBinOp::Add,
                a,
                b,
            } = sum.op
            else {
                return None;
            };
            if val != last.val
                || a != call.val
                || !matches!(h.inst(b).op, ConstF64(bits) if bits == 1f64.to_bits())
            {
                return None;
            }
            let (_, bx) = it.next()?;
            if !matches!(bx.op, BoxF64(v) if v == sum.val) {
                return None;
            }
            stop = bx.val;
            (n, call) = it.next()?;
            true
        } else {
            false
        };
        let Call {
            callee,
            this_val: text,
            ref args,
            ..
        } = call.op
        else {
            return None;
        };
        if args.as_slice() != [first.val, stop]
            || !matches!(h.inst(callee).op, GetById { obj, .. } if obj == text)
            || callee != get.val
        {
            return None;
        }
        if !self.local_uses(&ids[..n], call.val, None) {
            return None;
        }
        Some(Slice {
            n,
            epoch,
            text,
            start,
            end,
            inclusive,
            result: call.val,
        })
    }

    pub(super) fn local_uses(&self, ids: &[InstId], result: ValId, keep: Option<ValId>) -> bool {
        let h = self.hir;
        // Only uses within the skipped sequence, including its exit maps,
        // are legal. A miss must replay the original lookup and argument loads.
        let window = || {
            ids.iter()
                .map(|id| &h.insts[id.0 as usize])
                .filter(|i| !i.dead)
        };
        let uses = if self.packed_uses.is_empty() {
            &self.field_uses
        } else {
            &self.packed_uses
        };
        for skipped in window()
            .take_while(|i| i.val != result)
            .filter(|i| Some(i.val) != keep)
        {
            let v = skipped.val;
            let mut local = 0;
            for ins in window() {
                ins.op.for_each_use(|u| local += u32::from(u == v));
                if let Some(d) = crate::rules::inst_deopt_id(&ins.op) {
                    local += h.deopts[d as usize]
                        .reg_map
                        .iter()
                        .filter(|(_, r)| *r == v)
                        .count() as u32;
                }
            }
            if self.val_term_uses[v.0 as usize] != 0 || uses.get(v.0 as usize) != Some(&local) {
                return false;
            }
        }
        true
    }

    pub(super) fn try_slice(&mut self, ids: &[InstId]) -> Result<Option<usize>, String> {
        let Some(s) = self.slice_window(ids) else {
            return Ok(None);
        };
        let miss = self.buf.new_label();
        let done = self.buf.new_label();
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, s.epoch as i32);
        a.jcc(Cc::Ne, miss);
        self.load_gp(SCR0, s.text);
        let mut a = X64Asm::new(&mut self.buf);
        external_bytes(&mut a, miss);
        read_index(&mut a, s.start, miss);
        a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT, SCR0);
        read_index(&mut a, s.end, miss);
        if s.inclusive {
            a.add_ri32(SCR0, 1);
        }
        a.cmp32_rr(SCR0, Gpr::Rdi);
        a.jcc(Cc::A, miss);
        a.mov_rm32(SCR1, Gpr::Rbp, OFF_TMP_OUT);
        a.sub32_rr(SCR0, SCR1);
        a.jcc(Cc::Be, miss);
        a.cmp32_rr(SCR0, Gpr::Rdi);
        a.jcc(Cc::E, miss);
        a.add_rr(SCR3, SCR1);
        short_copy(&mut a, miss);
        self.store_gp(s.result, SCR0);
        X64Asm::new(&mut self.buf).jmp(done);
        self.buf.bind(miss);
        for id in &ids[..s.n] {
            let i = &self.hir.insts[id.0 as usize];
            if !i.dead {
                self.emit_inst(i)?;
            }
        }
        self.buf.bind(done);
        #[cfg(test)]
        EMITTED.set(true);
        Ok(Some(s.n))
    }
}

pub(super) fn external_bytes(a: &mut X64Asm<'_>, miss: Label) {
    x86_64_call::check_tag(a, VAL_PTAG_STRING);
    a.jcc(Cc::Ne, miss);
    a.movzx_rm8(SCR1, R_VM, VM_OFF_GC_STRESS as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::Ne, miss);
    a.mov32_rr(SCR2, SCR0);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
    a.and32_ri(SCR1, 0xff | C_FLAG_TWO_BYTE);
    a.cmp32_ri(SCR1, CELL_STRING_EXTERNAL as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, STR_EXT_OFF_EPT as i32);
    x86_64_mem::ept_entry(a, ibex_heap::ept_core::EPT_KIND_STRING, miss);
    // Keep the entire cell extent in bounds.
    let bytes = core::mem::offset_of!(ibex_heap::StringExternalCell, byte_len);
    a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR2, 1, 4);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, bytes as i32);
    a.cmp32_rr(Gpr::Rdi, SCR1);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR1, SCR0, 8);
    a.cmp32_rr(Gpr::Rdi, SCR1);
    a.jcc(Cc::A, miss);
    a.mov_rm64(SCR3, SCR0, 0);
    a.test_rr(SCR3, SCR3);
    a.jcc(Cc::E, miss);
}

pub(super) fn read_index(a: &mut X64Asm<'_>, uv: u8, miss: Label) {
    X64Emitter::packed_cell(a, uv, miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, UPVAL_OFF_VALUE as i32);
    a.mov32_rr(SCR1, SCR0);
    a.and32_ri(SCR1, SV_TAG_MASK | 0x80000000);
    a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
    a.jcc(Cc::Ne, miss);
    a.shr32_imm(SCR0, 3);
}

// A one-unit hit uses the same canonical character as native dispatch.
// Otherwise copy exactly the requested bytes without a safepoint.
fn short_copy(a: &mut X64Asm<'_>, miss: Label) {
    let alloc = a.buf.new_label();
    let tag = a.buf.new_label();
    a.cmp32_ri(SCR0, 1);
    a.jcc(Cc::Ne, alloc);
    a.movzx_rm8(SCR1, SCR3, 0);
    a.cmp32_ri(SCR1, 128);
    a.jcc(Cc::Ae, alloc);
    a.mov_rm64(SCR2, R_VM, VM_OFF_ASCII_CHARS as i32);
    a.test_rr(SCR2, SCR2);
    a.jcc(Cc::E, miss);
    a.mov_rm32_sib(SCR2, SCR2, SCR1, 4, 0);
    a.test32_rr(SCR2, SCR2);
    a.jcc(Cc::E, alloc);
    a.mov32_rr(SCR0, SCR2);
    a.jmp(tag);
    a.buf.bind(alloc);
    a.cmp32_ri(SCR0, 64);
    a.jcc(Cc::A, miss);
    a.lea(SCR1, SCR0, 23);
    a.and32_ri(SCR1, !7);
    a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.add_rr(SCR1, SCR2);
    a.mov_rm32(Gpr::Rdi, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR1, Gpr::Rdi);
    a.jcc(Cc::A, miss);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
    a.lea_sib(Gpr::Rdi, R_CAGE, SCR2, 1, 0);
    a.movq_xmm_gpr(F_SCR0, Gpr::Rcx);
    a.mov32_rr(Gpr::Rcx, SCR0);
    a.shl_imm(SCR0, 32);
    a.mov_mr64(Gpr::Rdi, 8, SCR0);
    a.add_ri32(SCR0, CELL_STRING_INLINE as i32);
    a.mov_mr64(Gpr::Rdi, 0, SCR0);
    a.add_ri32(Gpr::Rdi, STR_INLINE_OFF_DATA as i32);
    let copied = a.buf.new_label();
    let other = a.buf.new_label();
    a.cmp32_ri(Gpr::Rcx, 1);
    a.jcc(Cc::Ne, other);
    a.movzx_rm8(SCR0, SCR3, 0);
    a.xor32_rr(SCR1, SCR1);
    a.mov_mr8_sib(Gpr::Rdi, SCR1, 1, 0, SCR0);
    a.jmp(copied);
    a.buf.bind(other);
    let many = a.buf.new_label();
    a.cmp32_ri(Gpr::Rcx, 8);
    a.jcc(Cc::A, many);
    a.cmp32_ri(Gpr::Rcx, 4);
    a.jcc(Cc::B, many);
    a.mov_rm32(SCR0, SCR3, 0);
    a.mov_rm32_sib(SCR1, SCR3, Gpr::Rcx, 1, -4);
    a.mov_mr32(Gpr::Rdi, 0, SCR0);
    a.mov_mr32_sib(Gpr::Rdi, Gpr::Rcx, 1, -4, SCR1);
    a.jmp(copied);
    a.buf.bind(many);
    a.buf.emit_bytes(&[0xf3, 0xa4]); // rep movsb, RSI = SCR3
    a.buf.bind(copied);
    a.movq_gpr_xmm(Gpr::Rcx, F_SCR0);
    a.mov32_rr(SCR0, SCR2);
    a.buf.bind(tag);
    a.mov_ri64(SCR1, VAL_PTAG_STRING);
    a.or_rr(SCR0, SCR1);
}

#[cfg(all(test, unix, target_arch = "x86_64"))]
#[test]
fn captured_slice_bounds_and_changed_method_replay() {
    // Exercise both bounds forms. The surrounding arithmetic keeps this a
    // regular SSA loop and the text length requires external storage.
    let src = r#"
        function work(text) {
            let start = 2, stop = 5, total = 0;
            function scan(n) {
                let part = "", sum = 0;
                for (let i=0; i<n; ++i) {
                    sum = (sum + i + 2) * 2 - 1;
                    part = text.slice(start, stop);
                    total += part.length;
                }
                if (sum < 0) throw 1;
                return part;
            }
            function through(n) {
                let part = "", sum = 0;
                for (let i=0; i<n; ++i) {
                    sum = (sum + i + 2) * 2 - 1;
                    part = text.slice(start, stop + 1);
                    total += part.length;
                }
                if (sum < 0) throw 2;
                return part;
            }
            for (let k=0; k<32; ++k)
                if (scan(6) !== "cde" || through(6) !== "cdef") throw 3;
            if (total !== 1344) throw 4;
            const original = String.prototype.slice;
            function check(lo,hi) {
                start = lo;
                stop = hi;
                if (scan(3) !== original.call(text,lo,hi)) throw 5;
                if (through(3) !== original.call(text,lo,hi+1)) throw 6;
            }
            for (let i=0; i<70; ++i) check(11,11+i);
            check(-3,-1);
            check(2,1);
            check(0,text.length);
            check(text.length-1,text.length);
            check(2.5,4.25);
            check(0,Infinity);
            check(1,6);
            let calls = 0;
            Object.defineProperty(String.prototype,"slice",{
                configurable:true,
                get(){ ++calls; return function(){ return "abc"; }; }
            });
            if (scan(3) !== "abc" || through(3) !== "abc") throw 7;
            return calls;
        }
        globalThis.result = work("abcdefgh".repeat(10000));
    "#;
    EMITTED.set(false);
    crate::slots::check_storage_case(src, 6.0, |h| {
        h.insts
            .iter()
            .any(|i| !i.dead && matches!(i.op, HirOp::Call { .. }))
            && h.insts
                .iter()
                .any(|i| !i.dead && matches!(i.op, HirOp::StoreCell { .. }))
    });
    if std::env::var_os("IBEX_JIT_NO_STR_SLICE").is_none() {
        assert!(EMITTED.get());
    }
}
