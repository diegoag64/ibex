//! x86-64 nursery allocation, vectorized kernels and tagged helpers.

mod append;
mod remainder;
pub(super) mod fresh;

use super::Section;
use super::x86_64_mem::view;
use super::x86_64::{
    F_SCR0, F_SCR1, OFF_FM_PTR, OFF_TMP_OUT, R_CAGE, R_FP, R_VM, SCR0, SCR1, SCR2,
    SCR3, X64Emitter,
};
use crate::abi::*;
use crate::arch::x86_64_enc::{Cc, Gpr, X64Asm};
use crate::hir::{HirOp, TY_INT32, TY_NUMBER, ValId};
use ibex_vm::jit_rt::JitHelperId;

impl<'a> X64Emitter<'a> {
    /// Fast inline nursery bump for `NewArrayWithBuffer(tid)` (`inline_new_array_buf_fast` in `dispatch_abi.h:1404`).
    pub(super) fn emit_alloc_arr_buf(&mut self, dst: ValId, tid: u16, deopt: u32) {
        let lbl_slow = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        let dlbl = self.alloc_deopt_stub(deopt);
        let values = self.prefer_values(dst);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.movzx_rm8(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::Ne, lbl_slow);
            // SCR2 = ae = &vm->arr_tmpls[tid] (`SIZE_ARR_TMPL == 24`)
            a.mov_rm64(SCR2, R_VM, VM_OFF_ARR_TMPLS as i32);
            a.add_ri32(SCR2, (tid as i32) * (SIZE_ARR_TMPL as i32));
            a.mov_rm32(SCR0, SCR2, ATMPL_OFF_READY as i32);
            a.cmp32_ri(SCR0, 1);
            a.jcc(Cc::Ne, lbl_slow);
            if values {
                Self::try_empty_value_array(&mut a, lbl_slow, lbl_done);
            }
            // Check `da_off = nursery_ptr; arr_off = da_off + ae->da_bytes; end = arr_off + SIZE_ARRAY_CELL <= nursery_end`
            a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32); // da_off
            a.mov_rm32(SCR1, SCR2, ATMPL_OFF_DA_BYTES as i32);
            a.add32_rr(SCR1, SCR0); // arr_off
            a.lea(SCR3, SCR1, SIZE_ARRAY_CELL as i32); // new_ptr
            a.mov_rm32(Gpr::Rdi, R_VM, VM_OFF_NURSERY_END as i32);
            a.cmp32_rr(SCR3, Gpr::Rdi);
            a.jcc(Cc::A, lbl_slow);
            a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR3);
            // Save `da_off` (`SCR0`) and `arr_off` (`SCR1`) into frame scratch
            a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT, SCR0);
            a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR1);
            // Write DoubleArrayCell at `cage + da_off` (`SCR3`)
            a.lea_sib(SCR3, R_CAGE, SCR0, 1, 0);
            a.mov_ri32(SCR0, CELL_DOUBLE_ARRAY as i32);
            a.mov_mr32(SCR3, 0, SCR0);
            a.mov_rm32(SCR0, SCR2, ATMPL_OFF_CAP as i32);
            a.mov_mr32(SCR3, 4, SCR0);
            a.mov_rm32(SCR0, SCR2, ATMPL_OFF_ELEM_COUNT as i32); // count
            a.mov_mr32(SCR3, DA_OFF_LEN as i32, SCR0);
            a.xor32_rr(SCR1, SCR1);
            a.mov_mr32(SCR3, (DA_OFF_LEN + 4) as i32, SCR1);
            // Copy `count` doubles (`8B` each) from `ae->doubles` (`Gpr::Rdi`) -> `da + DA_OFF_DATA` (`SCR3 + 16`)
            a.mov_rm64(Gpr::Rdi, SCR2, ATMPL_OFF_DOUBLES as i32);
            let lbl_cp = a.buf.new_label();
            let lbl_cp_done = a.buf.new_label();
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, lbl_cp_done);
            a.buf.bind(lbl_cp);
            a.mov_rm64_sib(SCR2, Gpr::Rdi, SCR1, 8, 0);
            a.mov_mr64_sib(SCR3, SCR1, 8, DA_OFF_DATA as i32, SCR2);
            a.add_ri32(SCR1, 1);
            a.cmp32_rr(SCR1, SCR0);
            a.jcc(Cc::B, lbl_cp);
            a.buf.bind(lbl_cp_done);
            // Write ArrayCell at `cage + arr_off` (`SCR3`)
            a.mov_rm32(SCR1, Gpr::Rbp, OFF_TMP_OUT - 8); // arr_off
            a.lea_sib(SCR3, R_CAGE, SCR1, 1, 0);
            a.mov_ri32(SCR2, CELL_ARRAY as i32); // ek=0 (PackedDouble)
            a.mov_mr32(SCR3, 0, SCR2);
            a.mov_mr32(SCR3, 4, SCR0); // len = count
            a.mov_rm32(SCR2, R_VM, VM_OFF_ARRAY_PROTO as i32);
            a.mov_mr32(SCR3, 8, SCR2); // proto
            a.mov_rm32(SCR2, Gpr::Rbp, OFF_TMP_OUT); // da_off
            a.mov_mr32(SCR3, 12, SCR2); // storage
            a.xor32_rr(SCR2, SCR2);
            a.mov_mr32(SCR3, 16, SCR2); // props = 0
            a.mov_rm32(SCR2, R_VM, VM_OFF_EMPTY_SHAPE_ID as i32);
            a.mov_mr32(SCR3, 20, SCR2); // shape_id
            a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
            a.or_rr(SCR0, SCR1);
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_slow);
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.mov_ri32(Gpr::Rsi, tid as i32);
            a.mov_rr(Gpr::Rdi, R_VM);
        }
        self.emit_call_helper(JitHelperId::SlowNewArrayBuf);
        self.emit_restore_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rr(SCR0, Gpr::Rax);
            a.mov_rm32(SCR1, R_VM, VM_OFF_STATUS as i32);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::Ne, dlbl);
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
        self.store_gp(dst, SCR0);
    }

    /// Fast inline nursery bump for `NewClosure(fn_id, num_upvals)` (`L_new_closure_body`).
    pub(super) fn emit_alloc_closure(&mut self, dst: ValId, fn_id: u16, num_upvals: u8, deopt: u32) {
        let lbl_slow = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        let dlbl = self.alloc_deopt_stub(deopt);
        let sz = ((24u32 + (num_upvals as u32) * 4 + 7) & !7) as i32;
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.movzx_rm8(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::Ne, lbl_slow);
            a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32);
            a.lea(SCR1, SCR0, sz);
            a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_END as i32);
            a.cmp32_rr(SCR1, SCR3);
            a.jcc(Cc::A, lbl_slow);
            a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
            a.lea_sib(SCR3, R_CAGE, SCR0, 1, 0);
            fresh::header(&mut a, fn_id, num_upvals);
            if num_upvals > 0 {
                a.mov_ri32(SCR1, SV_UNDEFINED_BITS as i32);
                for k in 0..(num_upvals as i32) {
                    a.mov_mr32(SCR3, 24 + k * 4, SCR1);
                }
            }
            a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            a.or_rr(SCR0, SCR1);
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_slow);
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.mov_ri32(Gpr::Rdx, num_upvals as i32);
            a.mov_ri32(Gpr::Rsi, fn_id as i32);
            a.mov_rr(Gpr::Rdi, R_VM);
        }
        self.emit_call_helper(JitHelperId::SlowNewClosure);
        self.emit_restore_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rr(SCR0, Gpr::Rax);
            a.mov_rm32(SCR1, R_VM, VM_OFF_STATUS as i32);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::Ne, dlbl);
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
        self.store_gp(dst, SCR0);
    }

    /// Fast inline nursery bump for `NewClosure1(fn_id, uv0)` (`L_new_closure1_body`: 32B nursery bump!).
    pub(super) fn emit_alloc_closure1(&mut self, dst: ValId, fn_id: u16, uv0: ValId, deopt: u32) {
        let lbl_slow = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        let dlbl = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR0, uv0);
        if matches!(self.hir.inst(uv0).op, crate::hir::HirOp::BoxF64(_)) {
            // @ref LLP 0032.001#2.3 — keep a numeric capture's pack local.
            let mut a = X64Asm::new(&mut self.buf);
            super::x86_64_vm_stubs::pack_number(&mut a, SCR2, lbl_slow);
        } else {
            self.emit_pack_sv_scr0();
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, lbl_slow);
            a.mov32_rr(SCR2, SCR0);
        }
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.movzx_rm8(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::Ne, lbl_slow);
            a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32);
            a.lea(SCR1, SCR0, 32);
            a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_END as i32);
            a.cmp32_rr(SCR1, SCR3);
            a.jcc(Cc::A, lbl_slow);
            a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
            a.lea_sib(SCR3, R_CAGE, SCR0, 1, 0);
            let w0 = ((CELL_CLOSURE as u64) | (1u64 << 16)) | ((fn_id as u64) << 32);
            a.mov_ri64(SCR1, w0);
            a.mov_mr64(SCR3, 0, SCR1);
            a.mov_rm32(SCR1, R_VM, VM_OFF_FUNCTION_PROTO as i32);
            a.mov_mr64(SCR3, 8, SCR1);
            a.xor32_rr(SCR1, SCR1);
            a.mov_mr32(SCR3, 16, SCR1);
            a.mov_rm32(SCR1, R_VM, VM_OFF_CUR_MODULE_ID as i32);
            a.mov_mr32(SCR3, 20, SCR1);
            a.mov_mr64(SCR3, 24, SCR2); // uv0 sv (zero-extended into pad!)
            a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            a.or_rr(SCR0, SCR1);
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_slow);
        self.load_gp(SCR2, uv0);
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.mov_rr(Gpr::Rdx, SCR2);
            a.mov_ri32(Gpr::Rsi, fn_id as i32);
            a.mov_rr(Gpr::Rdi, R_VM);
        }
        self.emit_call_helper(JitHelperId::SlowNewClosure1);
        self.emit_restore_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rr(SCR0, Gpr::Rax);
            a.mov_rm32(SCR1, R_VM, VM_OFF_STATUS as i32);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::Ne, dlbl);
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
        self.store_gp(dst, SCR0);
    }

    /// Inline `SetClosureUpval(closure, idx, val)` with nursery write-barrier check.
    pub(super) fn emit_set_closure_upval(&mut self, closure: ValId, idx: u8, val: ValId, deopt: u32) {
        let dlbl = self.alloc_deopt_stub(deopt);
        let lbl_wb_done = self.buf.new_label();
        self.load_gp(SCR2, closure);
        self.load_gp(SCR0, val);
        self.emit_pack_sv_scr0();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, dlbl);
            a.mov32_rr(SCR2, SCR2);
            a.mov_mr32_sib(R_CAGE, SCR2, 1, (CL_OFF_UPVALS + (idx as usize) * 4) as i32, SCR0);
            a.mov32_rr(SCR1, SCR2);
            a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_START as i32);
            a.sub32_rr(SCR1, SCR3);
            a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_SIZE as i32);
            a.cmp32_rr(SCR1, SCR3);
            a.jcc(Cc::B, lbl_wb_done);
        }
        let lbl_wb = self.buf.new_label();
        X64Asm::new(&mut self.buf).jmp(lbl_wb);
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_wb);
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rr(Gpr::Rdi, R_VM);
            a.mov32_rr(Gpr::Rsi, SCR2);
        }
        self.emit_call_helper(JitHelperId::SlowWriteBarrier);
        self.emit_restore_alloc_caller_gprs();
        X64Asm::new(&mut self.buf).jmp(lbl_wb_done);
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_wb_done);
    }

    /// @ref LLP 0032.003#23-selective-same-frame-loop-header-osr-cratesibex-ssasrcosrrs-dispatch_fast_w26c-dispatchc — whole sums must finish before the next dispatch poll
    pub(super) fn emit_sum_u8_range_fast(
        &mut self,
        dst: ValId,
        data_ptr: ValId,
        len: ValId,
        final_backedge: bool,
        deopt: u32,
    ) {
        let dlbl = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR2, data_ptr);
        self.load_gp(Gpr::Rdi, len);
        {
            let mut a = X64Asm::new(&mut self.buf);
            // The original loop compares signed i32 indices. An empty bottom-tested
            // loop must replay its first access, too.
            a.test32_rr(Gpr::Rdi, Gpr::Rdi);
            a.jcc(if final_backedge { Cc::L } else { Cc::Le }, dlbl);
            a.mov32_rr(SCR1, Gpr::Rdi);
            if !final_backedge {
                a.sub_ri32(SCR1, 1);
            }
            // Even unlimited total fuel uses finite slices to poll the host.
            // If the last tick would trigger a refill, replay before any charge.
            a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            a.cmp32_rr(SCR0, SCR1);
            a.jcc(Cc::Be, dlbl);
            a.sub32_rr(SCR0, SCR1);
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
            Self::emit_byte_sum(&mut a);
        }
        self.store_fp(dst, F_SCR0);
    }

    /// SSE2 reduction over RDI bytes at SCR2, returning an exact double in F_SCR0.
    pub(super) fn emit_byte_sum(a: &mut X64Asm<'_>) {
        // Push 16 zero bytes on stack (`[rsp]` is 16-byte aligned zero vector for `psadbw`)
        a.xor32_rr(SCR0, SCR0);
        a.push(SCR0);
        a.push(SCR0);
        // `pxor xmm14, xmm14` (acc = 0)
        a.buf.emit_bytes(&[0x66, 0x45, 0x0F, 0xEF, 0xF6]);
        a.xor32_rr(SCR3, SCR3); // rsi = i = 0
        // `SCR1 = len & !15`
        a.mov32_rr(SCR1, Gpr::Rdi);
        a.and32_ri(SCR1, !15u32);
        let lbl_vec = a.buf.new_label();
        let lbl_tail = a.buf.new_label();
        let lbl_done = a.buf.new_label();
        a.cmp32_rr(SCR3, SCR1);
        a.jcc(Cc::Ae, lbl_tail);
        // 16-byte SSE2 `movdqu + psadbw + paddq` loop!
        a.buf.bind(lbl_vec);
        a.buf.emit_bytes(&[0xF3, 0x44, 0x0F, 0x6F, 0x3C, 0x32]); // movdqu xmm15, [rdx + rsi*1]
        a.buf.emit_bytes(&[0x66, 0x44, 0x0F, 0xF6, 0x3C, 0x24]); // psadbw xmm15, [rsp]
        a.buf.emit_bytes(&[0x66, 0x45, 0x0F, 0xD4, 0xF7]);       // paddq xmm14, xmm15
        a.add_ri32(SCR3, 16);
        a.cmp32_rr(SCR3, SCR1);
        a.jcc(Cc::B, lbl_vec);

        // Horizontal add two 64-bit lanes of `xmm14` into `SCR0` (`rax`)
        a.buf.bind(lbl_tail);
        a.add_ri32(Gpr::Rsp, 16);
        a.buf.emit_bytes(&[0x66, 0x4C, 0x0F, 0x7E, 0xF0]);       // movq rax, xmm14
        a.buf.emit_bytes(&[0x66, 0x41, 0x0F, 0x73, 0xDE, 0x08]); // psrldq xmm14, 8
        a.buf.emit_bytes(&[0x66, 0x4D, 0x0F, 0x7E, 0xF3]);       // movq r11, xmm14
        a.add_rr(SCR0, SCR1);                                    // rax = total u64 sum so far
        // Scalar tail for `len % 16` remaining bytes (`rsi .. rdi`)
        a.cmp32_rr(SCR3, Gpr::Rdi);
        a.jcc(Cc::Ae, lbl_done);
        let lbl_sc = a.buf.new_label();
        a.buf.bind(lbl_sc);
        a.movzx_rm8_sib(SCR1, SCR2, SCR3, 1, 0);
        a.add_rr(SCR0, SCR1);
        a.add_ri32(SCR3, 1);
        a.cmp32_rr(SCR3, Gpr::Rdi);
        a.jcc(Cc::B, lbl_sc);
        a.buf.bind(lbl_done);
        // Convert exact u64 sum (`<= 2^31 * 255 < 2^39 < 2^53`) to IEEE-754 f64 in `F_SCR0`!
        a.cvtsi2sd_r64(F_SCR0, SCR0);
    }

    pub(super) fn emit_tagged_bin_bool_helper(
        &mut self,
        dst: ValId,
        a: ValId,
        b: ValId,
        helper: JitHelperId,
        deopt: u32,
    ) {
        let dlbl = if self.hir.has_exc_handlers {
            self.alloc_throw_stub(deopt)
        } else {
            self.alloc_deopt_stub(deopt)
        };
        self.load_gp(SCR0, a);
        self.load_gp(SCR2, b);
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.mov_rr(Gpr::Rdx, SCR2);
            a.mov_rr(Gpr::Rsi, SCR0);
            a.mov_rr(Gpr::Rdi, R_VM);
        }
        self.emit_call_helper(helper);
        self.emit_restore_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rm32(SCR1, R_VM, VM_OFF_STATUS as i32);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::Ne, dlbl);
        }
        self.store_gp(dst, Gpr::Rax);
    }

    /// Exact IEEE-754 + JS `Math.min(a, b)` / `Math.max(a, b)` on two unboxed `f64`s.
    /// Handles NaN propagation and `-0.0` vs `+0.0` (0x8000_0000_0000_0000).
    pub(super) fn emit_f64_min_max(&mut self, dst: ValId, va: ValId, vb: ValId, is_max: bool) {
        self.load_fp(F_SCR0, va);
        self.load_fp(F_SCR1, vb);
        {
            let mut a = X64Asm::new(&mut self.buf);
            let lbl_take_b = a.buf.new_label();
            let lbl_eq = a.buf.new_label();
            let lbl_nan = a.buf.new_label();
            let lbl_done = a.buf.new_label();
            a.ucomisd(F_SCR0, F_SCR1);
            a.jcc(Cc::P, lbl_nan);
            a.jcc(Cc::E, lbl_eq);
            if is_max {
                a.jcc(Cc::B, lbl_take_b);
            } else {
                a.jcc(Cc::A, lbl_take_b);
            }
            a.jmp(lbl_done);
            a.buf.bind(lbl_eq);
            // Equal values: disambiguate `+0.0` vs `-0.0` using bitwise OR (min) / AND (max)!
            a.movq_gpr_xmm(SCR0, F_SCR0);
            a.movq_gpr_xmm(SCR1, F_SCR1);
            if is_max {
                a.and_rr(SCR0, SCR1);
            } else {
                a.or_rr(SCR0, SCR1);
            }
            a.movq_xmm_gpr(F_SCR0, SCR0);
            a.jmp(lbl_done);
            a.buf.bind(lbl_nan);
            a.mov_ri64(SCR0, VAL_CANONICAL_NAN);
            a.movq_xmm_gpr(F_SCR0, SCR0);
            a.jmp(lbl_done);
            a.buf.bind(lbl_take_b);
            a.movaps_rr(F_SCR0, F_SCR1);
            a.buf.bind(lbl_done);
        }
        self.store_fp(dst, F_SCR0);
    }

    /// Fast inline unary `ToNumber` (`+x` in JS, e.g. `+different` in MiniSearch Levenshtein DP!):
    /// handles numbers (`< FIRST_TAG_BITS`) and booleans (`ETAG_FALSE`/`ETAG_TRUE`) inline,
    /// deopting cleanly for strings/objects/symbols.
    pub(super) fn emit_tagged_to_num(&mut self, dst: ValId, val: ValId, deopt: u32) {
        let dlbl = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR0, val);
        {
            let mut a = X64Asm::new(&mut self.buf);
            let lbl_non_num = a.buf.new_label();
            let lbl_done = a.buf.new_label();
            a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::Ae, lbl_non_num);
            a.movq_xmm_gpr(F_SCR0, SCR0);
            a.jmp(lbl_done);
            a.buf.bind(lbl_non_num);
            a.mov_ri64(SCR1, VAL_ETAG_FALSE);
            a.cmp_rr(SCR0, SCR1);
            let lbl_is_false = a.buf.new_label();
            a.jcc(Cc::E, lbl_is_false);
            a.mov_ri64(SCR1, VAL_ETAG_TRUE);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::Ne, dlbl);
            a.mov_ri32(SCR0, 1);
            a.cvtsi2sd_r32(F_SCR0, SCR0);
            a.jmp(lbl_done);
            a.buf.bind(lbl_is_false);
            a.xor32_rr(SCR0, SCR0);
            a.cvtsi2sd_r32(F_SCR0, SCR0);
            a.buf.bind(lbl_done);
        }
        self.store_fp(dst, F_SCR0);
    }

    /// The VM must check the iterator method and next when the epoch changes.
    pub(super) fn emit_is_fast_array(&mut self, dst: ValId, val: ValId, deopt: u32) {
        let dlbl = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR0, val);
        {
            let mut a = X64Asm::new(&mut self.buf);
            let lbl_false = a.buf.new_label();
            let lbl_done = a.buf.new_label();
            a.mov_rr(SCR2, SCR0);
            a.mov_ri64(SCR1, VAL_PTAG_MASK);
            a.and_rr(SCR2, SCR1);
            a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            a.cmp_rr(SCR2, SCR1);
            a.jcc(Cc::Ne, lbl_false);
            a.mov32_rr(SCR2, SCR0);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
            a.and32_ri(SCR1, 0xFF);
            a.cmp32_ri(SCR1, CELL_ARRAY as i32);
            a.jcc(Cc::Ne, lbl_false);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, ARR_OFF_PROPS as i32);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::Ne, lbl_false);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, ARR_OFF_PROTO as i32);
            a.mov_rm32(SCR3, R_VM, VM_OFF_ARRAY_PROTO as i32);
            a.cmp32_rr(SCR1, SCR3);
            a.jcc(Cc::Ne, lbl_false);
            a.mov_rm32(SCR1, R_VM, VM_OFF_FAST_ARRAY_VALID_EPOCH as i32);
            a.mov_rm32(SCR3, R_VM, VM_OFF_PROTO_EPOCH as i32);
            a.cmp32_rr(SCR1, SCR3);
            a.jcc(Cc::Ne, dlbl);
            a.mov_ri32(SCR0, 1);
            a.jmp(lbl_done);
            a.buf.bind(lbl_false);
            a.xor32_rr(SCR0, SCR0);
            a.buf.bind(lbl_done);
        }
        self.store_gp(dst, SCR0);
    }

    /// `OP_ITER_OPEN`: calls `ibex_jit_iter_open(vm, src, &out_iter)` (fast-path C + slow fallback).
    pub(super) fn emit_iter_open(&mut self, dst: ValId, src: ValId, deopt: u32) {
        let err_lbl = if self.hir.has_exc_handlers {
            self.alloc_throw_stub(deopt)
        } else {
            self.alloc_deopt_stub(deopt)
        };
        self.load_gp(SCR0, src);
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.mov_rr(Gpr::Rdi, R_VM);
            a.mov_rr(Gpr::Rsi, SCR0);
            a.lea(Gpr::Rdx, Gpr::Rbp, OFF_TMP_OUT);
        }
        self.emit_call_helper(JitHelperId::JitIterOpen);
        self.emit_restore_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(Gpr::Rax, Gpr::Rax);
            a.jcc(Cc::Ne, err_lbl);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        }
        self.store_gp(dst, SCR0);
    }

    /// `OP_ITER_NEXT`: calls `ibex_jit_iter_next(vm, iter, next, &out_val)`.
    /// Writes `out_val` when stepped (`eax == 0`), or `ETAG_EMPTY` when exhausted (`eax == 1`).
    pub(super) fn emit_iter_next(&mut self, dst: ValId, iter: ValId, next: ValId, deopt: u32) {
        let err_lbl = if self.hir.has_exc_handlers {
            self.alloc_throw_stub(deopt)
        } else {
            self.alloc_deopt_stub(deopt)
        };
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        let stepped = self.try_string_key(iter, next);
        self.load_gp(SCR0, iter);
        self.load_gp(SCR2, next);
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.mov_rr(Gpr::Rdi, R_VM);
            a.mov_rr(Gpr::Rsi, SCR0);
            a.mov_rr(Gpr::Rdx, SCR2);
            a.lea(Gpr::Rcx, Gpr::Rbp, OFF_TMP_OUT);
        }
        self.emit_call_helper(JitHelperId::JitIterNext);
        self.emit_restore_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            let lbl_exhausted = a.buf.new_label();
            let lbl_done = a.buf.new_label();
            a.cmp32_ri(Gpr::Rax, 0);
            a.jcc(Cc::L, err_lbl); // < 0 => throw/oom/budget
            a.jcc(Cc::Ne, lbl_exhausted); // 1 => exhausted
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
            a.jmp(lbl_done);
            a.buf.bind(lbl_exhausted);
            a.mov_ri64(SCR0, VAL_ETAG_EMPTY);
            a.buf.bind(lbl_done);
        }
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        if let Some(done) = stepped {
            self.buf.bind(done);
        }
        self.store_gp(dst, SCR0);
    }

    /// `OP_ITER_CLOSE`: calls `ibex_jit_iter_close(vm, iter, flags)`.
    pub(super) fn emit_iter_close(&mut self, iter: ValId, flags: u8, deopt: u32) {
        let err_lbl = if self.hir.has_exc_handlers {
            self.alloc_throw_stub(deopt)
        } else {
            self.alloc_deopt_stub(deopt)
        };
        self.load_gp(SCR0, iter);
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.mov_rr(Gpr::Rdi, R_VM);
            a.mov_rr(Gpr::Rsi, SCR0);
            a.mov_ri32(Gpr::Rdx, flags as i32);
        }
        self.emit_call_helper(JitHelperId::JitIterClose);
        self.emit_restore_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(Gpr::Rax, Gpr::Rax);
            a.jcc(Cc::Ne, err_lbl);
        }
    }

    // @ref LLP 0007.018#22-pic_add_overflow-dictoverflow-reflectget250--reflectapply254--op_array_push-nursery-growth-abirs-dispatch_abih-objectrs-dispatch_objincc-dispatch_fast_inlineh-dispatch_fast_extrac-dispatch_fast_w16c-pic_cachers-emit_icrs — avoid a predictable transition on the first push
    // HIR adjacency is a storage hint only. Pushes still check the actual
    // array and value, including after a slow allocation or a collection.
    fn prefer_value_storage(&self, dst: ValId) -> bool {
        let start = self.hir.inst(dst).id.0 as usize + 1;
        let push = self.hir.insts[start..].iter().take(2).find(|i| {
            !i.dead && matches!(i.op, HirOp::ArrayPush { arr, .. } if arr == dst)
        });
        let Some(HirOp::ArrayPush { val, .. }) = push.map(|i| &i.op) else {
            return false;
        };
        // @ref LLP 0032.001#2.3 — repeated call results are only a hint.
        let repeated = matches!(self.hir.inst(*val).op, HirOp::Call { .. } | HirOp::CallProp { .. })
            && self.hir.insts.get(start..start + 2).is_some_and(|pair| pair.iter().all(|i| {
                !i.dead && matches!(i.op, HirOp::ArrayPush { arr, val: v, .. } if arr == dst && v == *val)
            }));
        ((self.hir.inst(*val).ty.tags & (TY_NUMBER | TY_INT32)) == 0
            || (repeated && std::env::var_os("IBEX_JIT_NO_LITERAL_PUSHES").is_none()))
            && std::env::var_os("IBEX_JIT_NO_VALUE_ARRAY").is_none()
    }

    /// Fast inline nursery bump for `NewArray(cap)` (`L_new_array_body` in `dispatch_shared.inc.c:710`)
    /// when `!gc_stress && cap <= 64`, falling back cleanly to `farcode` `SlowNewArray`.
    pub(super) fn emit_alloc_arr(&mut self, dst: ValId, cap: u16, deopt: u32) {
        let lbl_slow = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        let dlbl = if self.hir.has_exc_handlers {
            self.alloc_throw_stub(deopt)
        } else {
            self.alloc_deopt_stub(deopt)
        };
        if cap <= 64 {
            let values = self.prefer_value_storage(dst);
            let mut a = X64Asm::new(&mut self.buf);
            allocate_array(&mut a, cap, values, lbl_slow);
            a.jmp(lbl_done);
        } else {
            X64Asm::new(&mut self.buf).jmp(lbl_slow);
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_slow);
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.mov_ri32(Gpr::Rsi, cap as i32);
            a.mov_rr(Gpr::Rdi, R_VM);
        }
        self.emit_call_helper(JitHelperId::SlowNewArray);
        self.emit_restore_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rr(SCR0, Gpr::Rax);
            a.mov_rm32(SCR1, R_VM, VM_OFF_STATUS as i32);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::Ne, dlbl);
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
        self.store_gp(dst, SCR0);
    }

    pub(super) fn emit_array_push(&mut self, arr: ValId, val: ValId, deopt: u32) {
        let dlbl = if self.hir.has_exc_handlers {
            self.alloc_throw_stub(deopt)
        } else {
            self.alloc_deopt_stub(deopt)
        };
        let lbl_slow = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        let lbl_sv = self.buf.new_label();
        self.load_gp(SCR0, arr);
        self.load_gp(SCR3, val);
        {
            let mut a = X64Asm::new(&mut self.buf);
            // Save `val` at `[rbp + OFF_TMP_OUT]`
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR3);
            a.mov_rr(SCR2, SCR0);
            a.mov_ri64(SCR1, VAL_PTAG_MASK);
            a.and_rr(SCR2, SCR1);
            a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            a.cmp_rr(SCR2, SCR1);
            a.jcc(Cc::Ne, lbl_slow);
            a.mov32_rr(SCR2, SCR0); // arr_off
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0); // meta
            a.mov32_rr(SCR0, SCR1);
            a.and32_ri(SCR0, 0xFF | C_FLAG_FROZEN);
            a.cmp32_ri(SCR0, CELL_ARRAY as i32);
            a.jcc(Cc::Ne, lbl_slow);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, ARR_OFF_PROPS as i32);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::Ne, lbl_slow);
            a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32); // st_off
            a.test32_rr(Gpr::Rdi, Gpr::Rdi);
            a.jcc(Cc::E, lbl_slow);
            a.shr32_imm(SCR1, 16); // ek
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::Ne, lbl_sv);
            // PackedDouble (`ek == 0`): fast push if `val < FIRST_TAG_BITS && len < cap`!
            a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
            a.cmp_rr(SCR3, SCR1);
            a.jcc(Cc::Ae, lbl_slow);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4); // len
            a.mov_rm32_sib(SCR1, R_CAGE, Gpr::Rdi, 1, 4); // da->cap
            a.cmp32_rr(SCR0, SCR1);
            a.jcc(Cc::Ae, lbl_slow);
            a.lea_sib(SCR1, R_CAGE, Gpr::Rdi, 1, DA_OFF_DATA as i32);
            a.mov_mr64_sib(SCR1, SCR0, 8, 0, SCR3);
            a.add_ri32(SCR0, 1);
            a.mov_mr32_sib(R_CAGE, Gpr::Rdi, 1, DA_OFF_LEN as i32, SCR0);
            a.mov_mr32_sib(R_CAGE, SCR2, 1, 4, SCR0);
            a.jmp(lbl_done);

            // Only private value stores can be extended in place.
            a.buf.bind(lbl_sv);
            a.cmp32_ri(SCR1, ibex_heap::ElementsKind::HoleyValues as i32);
            a.jcc(Cc::A, lbl_slow);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4); // len
            a.mov_rm32_sib(SCR1, R_CAGE, Gpr::Rdi, 1, 4); // sva->cap
            a.cmp32_rr(SCR0, SCR1);
            a.jcc(Cc::Ae, lbl_slow);
            // Check `st_off` in nursery (skip WB on fast path!)
            a.mov32_rr(SCR1, Gpr::Rdi);
            a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_START as i32);
            a.sub32_rr(SCR1, SCR3);
            a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_SIZE as i32);
            a.cmp32_rr(SCR1, SCR3);
            a.jcc(Cc::Ae, lbl_slow);
            a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR2);      // arr_off
            a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 16, Gpr::Rdi); // st_off
            a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 24, SCR0);     // len
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);          // val
        }
        self.emit_pack_sv_scr0();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, lbl_slow);
            a.mov_rm32(SCR2, Gpr::Rbp, OFF_TMP_OUT - 8);      // arr_off
            a.mov_rm32(Gpr::Rdi, Gpr::Rbp, OFF_TMP_OUT - 16); // st_off
            a.mov_rm32(SCR3, Gpr::Rbp, OFF_TMP_OUT - 24);     // len
            a.lea_sib(SCR1, R_CAGE, Gpr::Rdi, 1, SVA_OFF_DATA as i32);
            a.mov_mr32_sib(SCR1, SCR3, 4, 0, SCR0);
            a.add_ri32(SCR3, 1);
            a.mov_mr32_sib(R_CAGE, Gpr::Rdi, 1, SVA_OFF_LEN as i32, SCR3);
            a.mov_mr32_sib(R_CAGE, SCR2, 1, 4, SCR3);
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_slow);
        self.load_gp(SCR0, arr);
        self.load_gp(SCR2, val);
        self.emit_cold_array_push(dlbl, lbl_done);
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
    }

    pub(super) fn emit_cold_array_push(&mut self, dlbl: super::Label, lbl_done: super::Label) {
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.mov_rr(Gpr::Rdx, SCR2);
            a.mov_rr(Gpr::Rsi, SCR0);
            a.mov_rr(Gpr::Rdi, R_VM);
        }
        self.emit_call_helper(JitHelperId::SlowArrayPush);
        self.emit_restore_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(Gpr::Rax, Gpr::Rax);
            a.jcc(Cc::Ne, dlbl);
            a.jmp(lbl_done);
        }
    }

    pub(super) fn emit_f64_floor(&mut self, dst: ValId, v: ValId) {
        // Ultra-fast inline SSE2 `Math.floor(x)` for non-negative `0 <= x < 2^31` (99.9% of
        // `_hashKey`, `Voronoi`, `quickselect` calls! Preserves `-0.0` via `SCR0 == 0` sign check!),
        // falling back to `farcode` `TryCallNativeFast(BID_MATH_FLOOR)` for negative/large/NaN!
        self.load_fp(F_SCR0, v);
        let lbl_slow = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.movq_gpr_xmm(SCR0, F_SCR0);
            // If sign bit set (negative or -0.0), or exponent >= 2^31 (0x41E0_0000_0000_0000, incl. NaN/Inf): slow!
            a.mov_ri64(SCR1, 0x41E0_0000_0000_0000u64);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::Ae, lbl_slow);
            // For `0.0 <= x < 2^31`: truncating `cvttsd2si` == exact `Math.floor(x)`!
            a.cvttsd2si_r64(SCR0, F_SCR0);
            a.cvtsi2sd_r32(F_SCR0, SCR0);
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_slow);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.movq_gpr_xmm(SCR0, F_SCR0);
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
        }
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.lea(SCR0, Gpr::Rbp, OFF_TMP_OUT);
            a.push(SCR0); // alignment pad (16B)
            a.push(SCR0); // 7th arg (`out_res`) at [rsp]
            a.mov_rr(Gpr::Rdi, R_VM);
            a.mov_rr(Gpr::Rsi, R_CAGE);
            a.mov_ri32(Gpr::Rdx, BID_MATH_FLOOR as i32);
            a.mov_ri64(Gpr::Rcx, VAL_ETAG_UNDEFINED);
            a.lea(Gpr::R8, Gpr::Rbp, OFF_TMP_OUT);
            a.mov_ri32(Gpr::R9, 1);
        }
        self.emit_call_helper(JitHelperId::TryCallNativeFast);
        X64Asm::new(&mut self.buf).add_ri32(Gpr::Rsp, 16);
        self.emit_restore_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.movsd_rm(F_SCR0, Gpr::Rbp, OFF_TMP_OUT);
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
        self.store_fp(dst, F_SCR0);
    }

    pub(super) fn emit_f64_cmp(&mut self, dst: ValId, op: crate::hir::CmpOp, va: ValId, vb: ValId) {
        self.load_fp(F_SCR0, va);
        self.load_fp(F_SCR1, vb);
        let mut a = X64Asm::new(&mut self.buf);
        match op {
            crate::hir::CmpOp::Lt => {
                a.ucomisd(F_SCR1, F_SCR0);
                a.setcc(Cc::A, SCR0);
            }
            crate::hir::CmpOp::Le => {
                a.ucomisd(F_SCR1, F_SCR0);
                a.setcc(Cc::Ae, SCR0);
            }
            crate::hir::CmpOp::Gt => {
                a.ucomisd(F_SCR0, F_SCR1);
                a.setcc(Cc::A, SCR0);
            }
            crate::hir::CmpOp::Ge => {
                a.ucomisd(F_SCR0, F_SCR1);
                a.setcc(Cc::Ae, SCR0);
            }
            crate::hir::CmpOp::Eq => {
                a.ucomisd(F_SCR0, F_SCR1);
                a.setcc_raw(Cc::E, SCR0);
                a.setcc_raw(Cc::Np, SCR1);
                a.and32_rr(SCR0, SCR1);
                a.and32_ri(SCR0, 1);
            }
            crate::hir::CmpOp::Neq => {
                a.ucomisd(F_SCR0, F_SCR1);
                a.setcc_raw(Cc::Ne, SCR0);
                a.setcc_raw(Cc::P, SCR1);
                a.or32_rr(SCR0, SCR1);
                a.and32_ri(SCR0, 1);
            }
        }
        self.store_gp(dst, SCR0);
    }

    /// Non-deopting, GC-free TypedArray store (`StoreTaElemSilentOob`):
    /// `ta` was pre-guarded by `GuardTypedArray(kind)` (and no `MAY_GC` occurred since, or EPT is
    /// re-validated in `farcode` if cache missed), `idx` is unboxed `i32`, `val` is unboxed `f64`.
    /// If `(idx as u32) >= len` (OOB) OR buffer detached, silently skips the store (exact ES
    /// TypedArray `IntegerIndexedElementSet` semantics — NEVER deopts and NEVER triggers GC!).
    pub(super) fn emit_store_ta_elem_silent_oob(
        &mut self,
        ta: ValId,
        idx: ValId,
        val: ValId,
        kind: u8,
    ) {
        self.load_fp(F_SCR0, val);
        self.load_gp(SCR0, ta);
        self.load_gp(SCR3, idx);
        let probe = view::Probe::new(view::slot(self.hir, ta), false);
        let lbl_cache_miss = self.buf.new_label();
        let lbl_do_store = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov32_rr(SCR2, SCR0); // ta_off
            a.mov32_rr(SCR3, SCR3); // zero-extend u32 idx
            probe.load_data(&mut a, lbl_cache_miss, lbl_done);
            a.buf.bind(lbl_do_store);
            match kind {
                8 => {
                    a.movq_gpr_xmm(SCR0, F_SCR0);
                    a.mov_mr64_sib(SCR2, SCR3, 8, 0, SCR0);
                }
                5 | 6 => {
                    super::x86_64::truncate_i32(&mut a, Gpr::Rdi);
                    a.mov_mr32_sib(SCR2, SCR3, 4, 0, SCR0);
                }
                0 => {
                    // Above i64 range every finite binary64 is a multiple of
                    // 256. The sentinel also has a zero low byte for NaN and infinity.
                    a.cvttsd2si_r64(SCR0, F_SCR0);
                    a.buf.emit_bytes(&[0x88, 0x04, 0x32]); // mov [rdx + rsi], al
                }
                _ => {}
            }
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_cache_miss);
        {
            let mut a = X64Asm::new(&mut self.buf);
            probe.refill_address(&mut a);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4); // len
            a.cmp32_rr(SCR3, SCR0);
            a.jcc(Cc::Ae, lbl_done);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, TA_OFF_EPT as i32);
            a.test32_ri(SCR0, ibex_heap::ept_core::EPT_ARENA_BIT);
            a.jcc(Cc::Ne, lbl_done);
            a.mov32_rr(SCR1, SCR0);
            a.and32_ri(SCR1, ibex_heap::ept_core::EPT_INDEX_MASK);
            a.shl32_imm(SCR1, 4);
            a.mov_rm64(SCR0, R_VM, VM_OFF_EPT_ENTRIES as i32);
            a.add_rr(SCR0, SCR1);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, TA_OFF_EPT as i32);
            a.shr32_imm(SCR1, ibex_heap::ept_core::EPT_GEN_SHIFT as u8);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, lbl_done);
            a.shl32_imm(SCR1, 16);
            a.or32_ri(SCR1, ibex_heap::ept_core::EPT_KIND_BUFFER);
            a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR3);
            a.mov_rm32(SCR3, SCR0, 12);
            a.and32_ri(SCR3, 0x00FF_00FF);
            a.cmp32_rr(SCR3, SCR1);
            a.jcc(Cc::Ne, lbl_done);
            a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, TA_OFF_BYTE_OFFSET as i32);
            a.mov_rm64(SCR1, SCR0, 0);
            a.add_rr(SCR1, SCR3);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4);
            a.mov_mr32(Gpr::Rdi, 8, SCR0);
            a.mov_mr32(Gpr::Rdi, 0, SCR2);
            a.mov_ri32(SCR0, kind as i32);
            a.mov_mr32(Gpr::Rdi, 4, SCR0);
            a.mov_mr64(Gpr::Rdi, 16, SCR1);
            a.mov_rr(SCR2, SCR1);
            a.mov_rm32(SCR3, Gpr::Rbp, OFF_TMP_OUT - 8);
            a.jmp(lbl_do_store);
        }
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
    }

    /// Tagged receiver and value in SCR0 and SCR3. Every failure precedes the first write.
    pub(super) fn emit_inline_push(
        &mut self, proto_epoch: u32, dlbl: super::Label, lbl_slow: super::Label, lbl_done: super::Label,
    ) {
        let lbl_sv = self.buf.new_label();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rm32(SCR1, R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32);
            a.cmp32_ri(SCR1, proto_epoch as i32);
            a.jcc(Cc::Ne, dlbl);
            a.mov_rm32(SCR1, R_VM, VM_OFF_ARRAY_PUSH_CLEAN_EPOCH as i32);
            a.mov_rm32(SCR2, R_VM, VM_OFF_PROTO_EPOCH as i32);
            a.cmp32_rr(SCR1, SCR2);
            a.jcc(Cc::Ne, lbl_slow);
            a.mov_rr(SCR2, SCR0);
            a.mov_ri64(SCR1, VAL_PTAG_MASK);
            a.and_rr(SCR2, SCR1);
            a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            a.cmp_rr(SCR2, SCR1);
            a.jcc(Cc::Ne, dlbl);
            a.mov32_rr(SCR2, SCR0); // arr_off
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0); // meta
            a.mov32_rr(SCR0, SCR1);
            a.and32_ri(SCR0, 0xFF | C_FLAG_FROZEN | C_FLAG_ARRAY_HAS_INDEX_PROPS);
            a.cmp32_ri(SCR0, CELL_ARRAY as i32);
            a.jcc(Cc::Ne, dlbl);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, ARR_OFF_PROPS as i32);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::Ne, dlbl);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, ARR_OFF_PROTO as i32);
            a.mov_rm32(Gpr::Rdi, R_VM, VM_OFF_ARRAY_PROTO as i32);
            a.cmp32_rr(SCR0, Gpr::Rdi);
            a.jcc(Cc::Ne, dlbl);
            a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32); // st_off
            a.test32_rr(Gpr::Rdi, Gpr::Rdi);
            a.jcc(Cc::E, lbl_slow);
            a.shr32_imm(SCR1, 16); // ek
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::Ne, lbl_sv);
            append::first_object(&mut a, lbl_slow, lbl_done);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4); // len
            a.mov_rm32_sib(SCR1, R_CAGE, Gpr::Rdi, 1, 4); // da->cap
            a.cmp32_rr(SCR0, SCR1);
            a.jcc(Cc::Ae, lbl_slow);
            a.lea_sib(SCR1, R_CAGE, Gpr::Rdi, 1, DA_OFF_DATA as i32);
            a.mov_mr64_sib(SCR1, SCR0, 8, 0, SCR3);
            a.add_ri32(SCR0, 1);
            a.mov_mr32_sib(R_CAGE, Gpr::Rdi, 1, DA_OFF_LEN as i32, SCR0);
            a.mov_mr32_sib(R_CAGE, SCR2, 1, 4, SCR0);
            a.cvtsi2sd_r32(F_SCR0, SCR0);
            a.movq_gpr_xmm(SCR0, F_SCR0);
            a.jmp(lbl_done);

            // Only private value stores can be extended in place.
            a.buf.bind(lbl_sv);
            a.cmp32_ri(SCR1, ibex_heap::ElementsKind::HoleyValues as i32);
            a.jcc(Cc::A, lbl_slow);
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR3); // save val
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4); // len
            a.mov_rm32_sib(SCR1, R_CAGE, Gpr::Rdi, 1, 4); // sva->cap
            a.cmp32_rr(SCR0, SCR1);
            a.jcc(Cc::Ae, lbl_slow);
            a.mov32_rr(SCR1, Gpr::Rdi);
            a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_START as i32);
            a.sub32_rr(SCR1, SCR3);
            a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_SIZE as i32);
            a.cmp32_rr(SCR1, SCR3);
            a.jcc(Cc::Ae, lbl_slow);
            a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR2);      // arr_off
            a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 16, Gpr::Rdi); // st_off
            a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 24, SCR0);     // len
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);          // val
        }
        self.emit_pack_sv_scr0();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, lbl_slow);
            a.mov_rm32(SCR2, Gpr::Rbp, OFF_TMP_OUT - 8);      // arr_off
            a.mov_rm32(Gpr::Rdi, Gpr::Rbp, OFF_TMP_OUT - 16); // st_off
            a.mov_rm32(SCR3, Gpr::Rbp, OFF_TMP_OUT - 24);     // len
            a.lea_sib(SCR1, R_CAGE, Gpr::Rdi, 1, SVA_OFF_DATA as i32);
            a.mov_mr32_sib(SCR1, SCR3, 4, 0, SCR0);
            a.add_ri32(SCR3, 1);
            a.mov_mr32_sib(R_CAGE, Gpr::Rdi, 1, SVA_OFF_LEN as i32, SCR3);
            a.mov_mr32_sib(R_CAGE, SCR2, 1, 4, SCR3);
            a.cvtsi2sd_r32(F_SCR0, SCR3);
            a.movq_gpr_xmm(SCR0, F_SCR0);
            a.jmp(lbl_done);
        }
    }

    /// Inline a guarded array push when there is space. The native helper
    /// handles growth and storage transitions before falling back to dispatch.
    pub(super) fn emit_array_push_ret(
        &mut self,
        dst: ValId,
        arr: ValId,
        val: ValId,
        proto_epoch: u32,
        deopt: u32,
    ) {
        let dlbl = self.alloc_deopt_stub(deopt);
        let lbl_done = self.buf.new_label();
        let lbl_slow = self.buf.new_label();
        self.load_gp(SCR0, arr);
        self.load_gp(SCR3, val);
        self.emit_inline_push(proto_epoch, dlbl, lbl_slow, lbl_done);
        // Try native growth before replaying the call in dispatch.
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_slow);
        self.load_gp(SCR0, arr);
        self.load_gp(SCR2, val);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 8, SCR0);  // tv = arr
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 16, SCR2); // args[0] = val
        }
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.sub_ri32(Gpr::Rsp, 32); // 16B aligned
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 16);
            a.mov_mr64(Gpr::Rsp, 16, SCR0); // args[0]
            a.lea(SCR0, Gpr::Rbp, OFF_TMP_OUT);
            a.mov_mr64(Gpr::Rsp, 0, SCR0);  // 7th arg: out_res
            a.mov_ri32(Gpr::R9, 1);         // 6th arg: argc = 1
            a.lea(Gpr::R8, Gpr::Rsp, 16);   // 5th arg: args
            a.mov_rm64(Gpr::Rcx, Gpr::Rbp, OFF_TMP_OUT - 8); // 4th arg: tv
            a.mov_ri32(Gpr::Rdx, BID_ARRAY_PUSH as i32);     // 3rd arg: bid
            a.mov_rr(Gpr::Rsi, R_CAGE);
            a.mov_rr(Gpr::Rdi, R_VM);
        }
        self.emit_call_helper(JitHelperId::TryCallNativeFast);
        X64Asm::new(&mut self.buf).add_ri32(Gpr::Rsp, 32);
        self.emit_restore_alloc_caller_gprs();
        self.emit_push_refusal(deopt, dlbl);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
        self.store_gp(dst, SCR0);
    }

    /// Lower generic `OP_CALL_BUILTIN` (`argc <= 4`, e.g. `BID_ARRAY_APPEND_ITERABLE = 411`)
    /// with an inline fast-path for `BID_ARRAY_APPEND_ITERABLE` when `src` is a dense `CELL_ARRAY`
    /// (`PackedDouble` or `PackedValues`) and `dst` is a freshly-allocated empty nursery `CELL_ARRAY`
    /// (the 100% case of `String.fromCharCode(...units)` in `utf8DecodeJs` and `[...arr]` spreads —
    /// eliminates 9,000+ `SlowCallBuiltin` Rust FFI calls per run in Protocols!!).
    pub(super) fn emit_call_builtin_op(
        &mut self,
        dst: ValId,
        bid: u16,
        args: &[ValId],
        dst_bc_reg: u8,
        bc_pc: u32,
        deopt: u32,
    ) {
        let arg_buf_bytes = (((args.len().max(1) * 8) + 15) & !15) as i32;
        if bid == C_BID_ARRAY_APPEND_ITERABLE && args.len() == 2 {
            let lbl_slow = self.buf.new_label();
            let lbl_done = self.buf.new_label();
            // Inline fast path: `dst` (args[0]) is empty mutable `CELL_ARRAY` (`len == 0, props == 0`),
            // `src` (args[1]) is clean dense `CELL_ARRAY` (`PackedDouble ek==0` OR `PackedValues ek==1`,
            // `props == 0, proto == array_proto, !HAS_INDEX_PROPS`), `vm->array_push_clean_epoch == vm->proto_epoch`
            // (so `Array.prototype[Symbol.iterator]` is unmodified!), and `src.len <= 256` fits in nursery!
            // Clone `src`'s backing `DoubleArrayCell` / `SmallValueArrayCell` directly in nursery and install into `dst`!
            self.load_gp(SCR0, args[0]); // dst_arr
            self.load_gp(SCR2, args[1]); // src_arr
            {
                let mut a = X64Asm::new(&mut self.buf);
                a.movzx_rm8(SCR1, R_VM, VM_OFF_GC_STRESS as i32);
                a.test32_rr(SCR1, SCR1);
                a.jcc(Cc::Ne, lbl_slow);
                // Verify unmodified `Array.prototype[Symbol.iterator]` (`array_push_clean_epoch == proto_epoch`)
                a.mov_rm32(SCR1, R_VM, VM_OFF_ARRAY_PUSH_CLEAN_EPOCH as i32);
                a.mov_rm32(SCR3, R_VM, VM_OFF_PROTO_EPOCH as i32);
                a.cmp32_rr(SCR1, SCR3);
                a.jcc(Cc::Ne, lbl_slow);
                // Verify both `dst` (`SCR0`) and `src` (`SCR2`) are `PTAG_OBJECT`
                a.mov_rr(SCR1, SCR0);
                a.mov_ri64(SCR3, VAL_PTAG_MASK);
                a.and_rr(SCR1, SCR3);
                a.mov_ri64(Gpr::Rdi, VAL_PTAG_OBJECT);
                a.cmp_rr(SCR1, Gpr::Rdi);
                a.jcc(Cc::Ne, lbl_slow);
                a.mov_rr(SCR1, SCR2);
                a.and_rr(SCR1, SCR3);
                a.cmp_rr(SCR1, Gpr::Rdi);
                a.jcc(Cc::Ne, lbl_slow);
                a.mov32_rr(SCR0, SCR0); // dst_off
                a.mov32_rr(SCR2, SCR2); // src_off
                a.cmp32_rr(SCR0, SCR2);
                a.jcc(Cc::E, lbl_slow);
                // Check `dst` is nursery mutable empty `CELL_ARRAY` (`len == 0`, `props == 0`, `proto == array_proto`)
                a.mov32_rr(SCR1, SCR0);
                a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_START as i32);
                a.sub32_rr(SCR1, SCR3);
                a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_SIZE as i32);
                a.cmp32_rr(SCR1, SCR3);
                a.jcc(Cc::Ae, lbl_slow);
                a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0); // dst meta
                a.and32_ri(SCR1, 0xFF | C_FLAG_FROZEN | C_FLAG_ARRAY_HAS_INDEX_PROPS);
                a.cmp32_ri(SCR1, CELL_ARRAY as i32);
                a.jcc(Cc::Ne, lbl_slow);
                a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 4); // dst len
                a.test32_rr(SCR1, SCR1);
                a.jcc(Cc::Ne, lbl_slow);
                a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, ARR_OFF_PROPS as i32);
                a.test32_rr(SCR1, SCR1);
                a.jcc(Cc::Ne, lbl_slow);
                a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, ARR_OFF_PROTO as i32);
                a.mov_rm32(SCR3, R_VM, VM_OFF_ARRAY_PROTO as i32);
                a.cmp32_rr(SCR1, SCR3);
                a.jcc(Cc::Ne, lbl_slow);
                // Check `src` is clean `CELL_ARRAY` (`props == 0`, `proto == array_proto`, `ek == 0` PackedDouble!)
                a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0); // src meta
                a.mov32_rr(SCR3, SCR1);
                a.and32_ri(SCR3, 0xFF | C_FLAG_ARRAY_HAS_INDEX_PROPS);
                a.cmp32_ri(SCR3, CELL_ARRAY as i32);
                a.jcc(Cc::Ne, lbl_slow);
                a.shr32_imm(SCR1, 16); // src ek
                a.test32_rr(SCR1, SCR1); // handle PackedDouble (`ek == 0`: `units` in `utf8DecodeJs`!)
                a.jcc(Cc::Ne, lbl_slow);
                a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, ARR_OFF_PROPS as i32);
                a.test32_rr(SCR1, SCR1);
                a.jcc(Cc::Ne, lbl_slow);
                a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, ARR_OFF_PROTO as i32);
                a.mov_rm32(SCR3, R_VM, VM_OFF_ARRAY_PROTO as i32);
                a.cmp32_rr(SCR1, SCR3);
                a.jcc(Cc::Ne, lbl_slow);
                // Read `slen = src->len` (0 -> immediate done!), check `slen <= 256` & `src_st != 0 && slen <= sst->len`
                a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, 4); // slen
                let lbl_empty_src = a.buf.new_label();
                a.test32_rr(SCR3, SCR3);
                a.jcc(Cc::E, lbl_empty_src);
                a.cmp32_ri(SCR3, 256);
                a.jcc(Cc::A, lbl_slow);
                a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32); // src_st
                a.test32_rr(Gpr::Rdi, Gpr::Rdi);
                a.jcc(Cc::E, lbl_slow);
                a.mov_rm32_sib(SCR1, R_CAGE, Gpr::Rdi, 1, DA_OFF_LEN as i32);
                a.cmp32_rr(SCR3, SCR1);
                a.jcc(Cc::A, lbl_slow);
                // Bump-allocate a fresh `DoubleArrayCell` of `cap = slen` in nursery (`sz = 16 + slen * 8`)!
                a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR0);  // save dst_off
                a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 16, SCR3); // save slen
                a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32); // new_da_off
                a.lea_sib(SCR1, SCR0, SCR3, 8, 16); // new_ptr = new_da_off + 16 + slen * 8
                a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_END as i32);
                a.cmp32_rr(SCR1, SCR2);
                a.jcc(Cc::A, lbl_slow);
                a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
                // Initialize `DoubleArrayCell` header (`CELL_DOUBLE_ARRAY`, `cap = slen`, `len = slen`, `pad = 0`)
                a.lea_sib(SCR2, R_CAGE, SCR0, 1, 0); // new_da ptr
                a.mov_ri32(SCR1, CELL_DOUBLE_ARRAY as i32);
                a.mov_mr32(SCR2, 0, SCR1);
                a.mov_mr32(SCR2, 4, SCR3); // cap = slen
                a.mov_mr32(SCR2, 8, SCR3); // len = slen
                a.xor32_rr(SCR1, SCR1);
                a.mov_mr32(SCR2, 12, SCR1); // pad = 0
                // Copy `slen` f64 elements from `[cage + src_st + 16]` -> `[new_da + 16]`!
                a.lea_sib(Gpr::Rdi, R_CAGE, Gpr::Rdi, 1, DA_OFF_DATA as i32);
                a.add_ri32(SCR2, DA_OFF_DATA as i32);
                // `SCR3 = slen > 0`; copy descending `slen - 1 .. 0` (5-insn tight loop!)
                let lbl_copy = a.buf.new_label();
                a.buf.bind(lbl_copy);
                a.sub_ri32(SCR3, 1);
                a.mov_rm64_sib(SCR1, Gpr::Rdi, SCR3, 8, 0);
                a.mov_mr64_sib(SCR2, SCR3, 8, 0, SCR1);
                a.test32_rr(SCR3, SCR3);
                a.jcc(Cc::Ne, lbl_copy);
                // Install `dst->storage = new_da_off`, `dst->meta = CELL_ARRAY` (ek=0 PackedDouble), `dst->len = slen`!
                a.mov_rm32(SCR2, Gpr::Rbp, OFF_TMP_OUT - 8);  // dst_off (verified nursery -> ZERO WB!)
                a.mov_rm32(SCR3, Gpr::Rbp, OFF_TMP_OUT - 16); // slen
                a.mov_ri32(SCR1, CELL_ARRAY as i32);
                a.mov_mr32_sib(R_CAGE, SCR2, 1, 0, SCR1);
                a.mov_mr32_sib(R_CAGE, SCR2, 1, 4, SCR3);
                a.mov_mr32_sib(R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32, SCR0);
                a.buf.bind(lbl_empty_src);
                a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
                a.jmp(lbl_done);
            }
            self.buf.set_section(Section::Far);
            self.buf.bind(lbl_slow);
            for (i, &av) in args.iter().enumerate() {
                self.load_gp(SCR0, av);
                X64Asm::new(&mut self.buf)
                    .mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 16 - (i as i32) * 8, SCR0);
            }
            self.emit_save_alloc_caller_gprs();
            {
                let mut a = X64Asm::new(&mut self.buf);
                a.sub_ri32(Gpr::Rsp, arg_buf_bytes);
                for i in 0..args.len() {
                    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 16 - (i as i32) * 8);
                    a.mov_mr64(Gpr::Rsp, (i as i32) * 8, SCR0);
                }
                a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
                a.mov_rm64(SCR0, Gpr::Rbp, OFF_FM_PTR);
                a.mov_rm64(SCR0, SCR0, FM_OFF_CODE as i32);
                a.add_ri32(SCR0, bc_pc as i32);
                a.mov_mr64(R_VM, VM_OFF_CUR_IP as i32, SCR0);
                a.mov_rr(Gpr::Rdi, R_VM);
                a.mov_ri32(Gpr::Rsi, bid as i32);
                a.mov_rr(Gpr::Rdx, Gpr::Rsp);
                a.mov_ri32(Gpr::Rcx, args.len() as i32);
            }
            self.emit_call_helper(JitHelperId::SlowCallBuiltin);
            X64Asm::new(&mut self.buf).add_ri32(Gpr::Rsp, arg_buf_bytes);
            self.emit_restore_alloc_caller_gprs();
            X64Asm::new(&mut self.buf).mov_rr(SCR0, Gpr::Rax);
            self.emit_check_vm_status_after_helper_ex(deopt, Some(dst_bc_reg), Some(bc_pc), Some(lbl_done));
            self.buf.set_section(Section::Hot);
            self.buf.bind(lbl_done);
            self.store_gp(dst, SCR0);
            return;
        }
        for (i, &av) in args.iter().enumerate() {
            self.load_gp(SCR0, av);
            X64Asm::new(&mut self.buf).mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 16 - (i as i32) * 8, SCR0);
        }
        self.emit_save_alloc_caller_gprs();
        {
            // Assemble ascending `args_buf[0..argc]` on 16B-aligned stack (`arg_buf_bytes`, supports `argc <= 8`!).
            let mut a = X64Asm::new(&mut self.buf);
            a.sub_ri32(Gpr::Rsp, arg_buf_bytes);
            for i in 0..args.len() {
                a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 16 - (i as i32) * 8);
                a.mov_mr64(Gpr::Rsp, (i as i32) * 8, SCR0);
            }
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_FM_PTR);
            a.mov_rm64(SCR0, SCR0, FM_OFF_CODE as i32);
            a.add_ri32(SCR0, bc_pc as i32);
            a.mov_mr64(R_VM, VM_OFF_CUR_IP as i32, SCR0);
            a.mov_rr(Gpr::Rdi, R_VM);
            a.mov_ri32(Gpr::Rsi, bid as i32);
            a.mov_rr(Gpr::Rdx, Gpr::Rsp);
            a.mov_ri32(Gpr::Rcx, args.len() as i32);
        }
        self.emit_call_helper(JitHelperId::SlowCallBuiltin);
        X64Asm::new(&mut self.buf).add_ri32(Gpr::Rsp, arg_buf_bytes);
        self.emit_restore_alloc_caller_gprs();
        X64Asm::new(&mut self.buf).mov_rr(SCR0, Gpr::Rax);
        self.emit_check_vm_status_after_helper_ex(deopt, Some(dst_bc_reg), Some(bc_pc), None);
        self.store_gp(dst, SCR0);
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn mixed_array_literal_survives_collection_and_growth() {
    use crate::driver_jit::{install_runtime_jit, runtime_jit_stats};
    use ibex_vm::{Vm, VmConfig};

    // Five elements exercise alignment padding between storage and ArrayCell.
    let src = r#"
        function row(o, n) {
            for (let j = 0; j < 3; j++) n += j;
            return ["name", o, n - 3, 0.25, true];
        }
        let prev = null;
        for (let i = 0; i < 32; ++i) prev = row(prev, i);
        globalThis.last = prev;
    "#;
    let check = r#"
        let p = globalThis.last;
        for (let i = 31; i >= 0; --i) {
            if (p.length !== 5 || p[0] !== "name" || p[2] !== i ||
                p[3] !== 0.25 || p[4] !== true) throw i;
            p.push(i + 0.5);
            if (p[5] !== i + 0.5) throw "growth";
            p = p[1];
        }
        if (p !== null) throw "tail";
    "#;
    for stress in [false, true] {
        let mut vm = Vm::new(VmConfig { lockdown: false, ..Default::default() }).unwrap();
        vm.heap.gc_stress = stress;
        vm.state.gc_stress = u32::from(stress);
        install_runtime_jit(&mut vm, crate::CompileConfig::default(), 4);
        vm.run_module(ibex_compile::compile_source(src, &Default::default()).unwrap()).unwrap();
        assert!(runtime_jit_stats(&vm).unwrap().0 > 0);
        vm.collect_minor().unwrap();
        vm.collect_major().unwrap();
        vm.run_module(ibex_compile::compile_source(check, &Default::default()).unwrap()).unwrap();
    }
}

// @ref LLP 0032.003#2.3 — the baseline uses the same bounded nursery bump,
// with dispatch's initial PackedDouble storage. SCR0 receives the tagged array.
pub(super) fn allocate_array(a: &mut X64Asm<'_>, cap: u16, values: bool, lbl_slow: super::Label) {
    debug_assert!(cap <= 64);
    let eff_cap = (cap as u32).max(4);
    use ibex_heap::{ElementsKind, double_array_size, sv_array_size};
    let (kind, cell, size) = if values {
        (ElementsKind::PackedValues, CELL_SV_ARRAY, sv_array_size(eff_cap))
    } else {
        (ElementsKind::PackedDouble, CELL_DOUBLE_ARRAY, double_array_size(eff_cap))
    };
    let storage_sz = size as u32;
    let total_sz = storage_sz + (SIZE_ARRAY_CELL as u32);
    a.movzx_rm8(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, lbl_slow);
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32); // storage_off
    a.lea(SCR1, SCR0, total_sz as i32); // new_ptr
    a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR1, SCR3);
    a.jcc(Cc::A, lbl_slow);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
    // Write storage cell at `cage + storage_off`
    a.lea_sib(SCR3, R_CAGE, SCR0, 1, 0);
    a.mov_ri32(SCR1, cell as i32);
    a.mov_mr32(SCR3, 0, SCR1);
    a.mov_ri32(SCR1, eff_cap as i32);
    a.mov_mr32(SCR3, 4, SCR1);
    a.xor32_rr(SCR1, SCR1);
    a.mov_mr64(SCR3, 8, SCR1); // len = 0, pad = 0
    if kind == ElementsKind::PackedValues {
        // Both backing stores use the same header. Only SmallValue
        // slots require initialization. Sizes include 8-byte padding.
        a.mov_ri64(SCR1, u64::from(SV_EMPTY_BITS) * 0x1_0000_0001);
        for off in (SVA_OFF_DATA..size).step_by(8) {
            a.mov_mr64(SCR3, off as i32, SCR1);
        }
    }
    // Write ArrayCell at `cage + storage_off + storage_sz`
    a.lea(SCR2, SCR0, storage_sz as i32); // arr_off
    a.lea_sib(SCR3, R_CAGE, SCR2, 1, 0);
    a.mov_ri32(SCR1, CELL_ARRAY as i32 | ((kind as i32) << 16));
    a.mov_mr32(SCR3, 0, SCR1);
    a.xor32_rr(SCR1, SCR1);
    a.mov_mr32(SCR3, 4, SCR1); // len = 0
    a.mov_rm32(SCR1, R_VM, VM_OFF_ARRAY_PROTO as i32);
    a.mov_mr32(SCR3, 8, SCR1); // proto
    a.mov_mr32(SCR3, 12, SCR0); // storage = storage_off
    a.xor32_rr(SCR1, SCR1);
    a.mov_mr32(SCR3, 16, SCR1); // props = 0
    a.mov_rm32(SCR1, R_VM, VM_OFF_EMPTY_SHAPE_ID as i32);
    a.mov_mr32(SCR3, 20, SCR1); // shape_id
    a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR2);
}
