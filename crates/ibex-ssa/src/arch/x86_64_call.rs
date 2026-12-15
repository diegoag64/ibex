//! x86-64 direct calls, `CallProp`, and tagged-value helpers.
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
pub(super) mod power;
mod construct;
mod property;
mod suffix;

use super::Section;
use super::x86_64::{
    F_SCR0, F_SCR1, OFF_FM_PTR, OFF_TMP_OUT, R_CAGE, R_FP, R_VM, SCR0, SCR1, SCR2, SCR3,
    X64Emitter,
};
use crate::abi::*;
use crate::arch::x86_64_enc::{Cc, Gpr, X64Asm};
use crate::hir::{HirOp, ValId};
use ibex_vm::jit_rt::JitHelperId;

#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
impl X64Asm<'_> {
    // @ref LLP 0032.002#2.4 — exact finite-number guard. Consumes the
    // scratch copy, leaving the original signed payload in its home.
    pub(super) fn guard_finite(&mut self, bits: Gpr, miss: super::Label) {
        if std::env::var_os("IBEX_JIT_NO_FINITE_ROTATE").is_none() {
            // Bits 31..62 become the low word. Its top eleven bits are
            // the entire exponent. The sign and low fraction are outside.
            self.ror_imm(bits, 31);
            self.cmp32_ri(bits, (f64::INFINITY.to_bits() >> 31) as i32);
        } else {
            self.shl_imm(bits, 1);
            self.mov_ri64(SCR1, f64::INFINITY.to_bits() << 1);
            self.cmp_rr(bits, SCR1);
        }
        self.jcc(Cc::Ae, miss);
    }
}

// @ref LLP 0032.002#2.4 — compare all 16 tag bits, preserving the payload in SCR0.
// Callers consume only ZF. Use check_signed_tag when a later instruction needs SCR1.
pub(super) fn check_tag(a: &mut X64Asm<'_>, tag: u64) {
    const { assert!(VAL_PTAG_MASK == 0xffff_0000_0000_0000); }
    debug_assert_eq!(tag & !VAL_PTAG_MASK, 0);
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    if a.compare_slot_tag(tag) {
        return;
    }
    check_signed_tag(a, tag);
}

/// Leave the sign-extended tag in SCR1 for a second comparison.
pub(super) fn check_signed_tag(a: &mut X64Asm<'_>, tag: u64) {
    a.mov_rr(SCR1, SCR0);
    a.sar_imm(SCR1, 48);
    a.cmp32_ri(SCR1, ((tag as i64) >> 48) as i32);
}

/// Check the live callee in SCR0 before using a native builtin selected by feedback.
pub(super) fn guard_native_fn(a: &mut X64Asm<'_>, builtin_id: u32, dlbl: super::Label) {
    check_tag(a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, dlbl);
    guard_known_native(a, builtin_id, dlbl);
}

// The caller has already checked the object tag of SCR0.
pub(super) fn guard_known_native(a: &mut X64Asm<'_>, builtin_id: u32, dlbl: super::Label) {
    a.mov32_rr(SCR2, SCR0);
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    if a.buf.direct_function_headers {
        a.cmp8_mi_sib(R_CAGE, SCR2, 0, CELL_NATIVE_FN);
        a.jcc(Cc::Ne, dlbl);
        a.cmp32_mi_sib(R_CAGE, SCR2, 4, builtin_id as i32);
        a.jcc(Cc::Ne, dlbl);
        return;
    }
    a.movzx_rm8_sib(SCR1, R_CAGE, SCR2, 1, 0);
    a.cmp32_ri(SCR1, CELL_NATIVE_FN as i32);
    a.jcc(Cc::Ne, dlbl);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 4);
    a.cmp32_ri(SCR1, builtin_id as i32);
    a.jcc(Cc::Ne, dlbl);
}

/// Check the closure in SCR0 before entering a same-module inlined body.
pub(super) fn guard_closure(a: &mut X64Asm<'_>, fn_id: u32, dlbl: super::Label) {
    check_tag(a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, dlbl);
    guard_known_closure(a, fn_id, dlbl);
}

pub(super) use property::guard_known_closure;
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
pub(super) use property::guard_method_closure;

impl<'a> X64Emitter<'a> {
    // @ref LLP 0032.003#23-selective-same-frame-loop-header-osr-cratesibex-ssasrcosrrs-dispatch_fast_w26c-dispatchc — poll and account for an inline call at the slice boundary
    pub(super) fn emit_charge_call_fuel(&mut self, count: i32, deopt: u32) {
        let refill = self.buf.new_label();
        let done = self.buf.new_label();
        let retry = self.alloc_deopt_stub_with_reason(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_FUEL);
        let state = &self.hir.deopts[deopt as usize];
        let pc = state.bc_pc;
        let pause = self.alloc_local_budget_stub(pc, state.reg_map.clone());
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rm32(SCR1, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            a.cmp32_ri(SCR1, count);
            a.jcc(Cc::Be, refill);
            if count == 1 {
                a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            } else {
                a.sub_ri32(SCR1, count);
                a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR1);
            }
            a.buf.bind(done);
        }
        self.buf.set_section(Section::Far);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.buf.bind(refill);
            // Finite fuel may run out inside the call. Let dispatch replay it.
            a.mov_rm64(SCR0, R_VM, VM_OFF_FUEL_REMAINING_U64 as i32);
            a.mov_ri64(SCR2, u64::MAX);
            a.cmp_rr(SCR0, SCR2);
            a.jcc(Cc::Ne, retry);
            // Settle only the ticks already spent. An interrupt resumes at the
            // original call, so its one or two ticks belong to the next slice.
            a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_SLICE_GRANTED as i32);
            a.sub32_rr(SCR0, SCR1);
            a.mov_mr32(R_VM, VM_OFF_FUEL_SLICE_GRANTED as i32, SCR0);
            a.xor32_rr(SCR1, SCR1);
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR1);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_FM_PTR);
            a.mov_rm64(SCR0, SCR0, FM_OFF_CODE as i32);
            a.add_ri32(SCR0, pc as i32);
            a.mov_mr64(R_VM, VM_OFF_CUR_IP as i32, SCR0);
        }
        self.emit_save_alloc_caller_gprs();
        X64Asm::new(&mut self.buf).mov_rr(Gpr::Rdi, R_VM);
        self.emit_call_helper(JitHelperId::SlowBudget);
        self.emit_restore_alloc_caller_gprs();
        let mut a = X64Asm::new(&mut self.buf);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, pause);
        a.sub_ri32(SCR0, count);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        a.jmp(done);
        self.buf.set_section(Section::Hot);
    }

    pub(super) fn emit_guard_native_fn(&mut self, val: ValId, builtin_id: u32, deopt: u32) {
        let dlbl = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR0, val);
        guard_native_fn(&mut X64Asm::new(&mut self.buf), builtin_id, dlbl);
    }

    pub(super) fn emit_guard_closure_fn(&mut self, val: ValId, fn_id: u32, deopt: u32) {
        let dlbl = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR0, val);
        guard_closure(&mut X64Asm::new(&mut self.buf), fn_id, dlbl);
    }

    /// Pure non-deopting `IsClosureFn(val, fn_id) -> bool` (`LLP 0032.003` §2.1.4): returns `1`
    /// iff `val` is a same-module `CELL_CLOSURE` matching `fn_id`, else `0` (zero deopt!).
    pub(super) fn emit_is_closure_fn(&mut self, dst: ValId, val: ValId, fn_id: u32) {
        self.load_gp(SCR0, val);
        let lbl_false = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rr(SCR2, SCR0);
            a.mov_ri64(SCR1, VAL_PTAG_MASK);
            a.and_rr(SCR2, SCR1);
            a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            a.cmp_rr(SCR2, SCR1);
            a.jcc(Cc::Ne, lbl_false);
            a.mov32_rr(SCR2, SCR0);
            a.movzx_rm8_sib(SCR1, R_CAGE, SCR2, 1, 0);
            a.cmp32_ri(SCR1, CELL_CLOSURE as i32);
            a.jcc(Cc::Ne, lbl_false);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, CL_OFF_MOD_ID as i32);
            a.mov_rm32(SCR3, R_VM, VM_OFF_CUR_MODULE_ID as i32);
            a.cmp32_rr(SCR1, SCR3);
            a.jcc(Cc::Ne, lbl_false);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 4);
            a.cmp32_ri(SCR1, fn_id as i32);
            a.jcc(Cc::Ne, lbl_false);
            a.mov_ri32(SCR0, 1);
            a.jmp(lbl_done);
            a.buf.bind(lbl_false);
            a.xor32_rr(SCR0, SCR0);
            a.buf.bind(lbl_done);
        }
        self.store_gp(dst, SCR0);
    }

    /// Shared call stub. SCR0 contains argc and destination, SCR2 the return PC.
    /// Slots descend from OFF_TMP_OUT in the order callee, receiver, arguments.
    /// Return SCR1 = 0 on miss. A hit returns SCR1 = 1 and the status in RAX.
    #[cfg(feature = "jit")]
    pub(super) fn emit_direct_call_shared_stub(&mut self, lbl_stub: super::Label) {
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_stub);
        let lbl_miss = self.buf.new_label();
        let lbl_check_native = self.buf.new_label();
        let factory = crate::build_calls::nested_calls(self.hir)
            && std::env::var_os("IBEX_JIT_NO_EARLY_FACTORY").is_none();
        {
            let mut a = X64Asm::new(&mut self.buf);
            // Pack `(post_pc << 32) | (dst_bc_reg << 16) | argc` into `SCR0` and `push SCR0` (1 push -> 16B aligned!!).
            a.shl_imm(SCR2, 32);
            a.or_rr(SCR0, SCR2);
            a.push(SCR0); // [rsp + 0] = argc(0..15) | dst(16..23) | post_pc(32..63); `rsp % 16 == 0`!

            // 1. Check `cv` is `PTAG_OBJECT` & (`CELL_CLOSURE` same-module OR `CELL_NATIVE_FN` fast C path!)
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
            a.mov_rr(SCR2, SCR0);
            a.mov_ri64(SCR1, VAL_PTAG_MASK);
            a.and_rr(SCR2, SCR1);
            a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            a.cmp_rr(SCR2, SCR1);
            a.jcc(Cc::Ne, lbl_miss);
            a.mov32_rr(SCR2, SCR0); // cl_off
            a.movzx_rm8_sib(SCR1, R_CAGE, SCR2, 1, 0);
            a.cmp32_ri(SCR1, CELL_CLOSURE as i32);
            a.jcc(Cc::Ne, lbl_check_native);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, CL_OFF_MOD_ID as i32);
            a.mov_rm32(SCR3, R_VM, VM_OFF_CUR_MODULE_ID as i32);
            a.cmp32_rr(SCR1, SCR3);
            a.jcc(Cc::Ne, lbl_miss);

            // 2. Check `jit_depth < AOT_MAX_DEPTH` and `vm->jit_fns != NULL` and `jit_fns[cfid] != NULL`
            a.mov_rm32(SCR1, R_VM, VM_OFF_JIT_DEPTH as i32);
            a.cmp32_ri(SCR1, C_AOT_MAX_DEPTH as i32);
            a.jcc(Cc::Ae, lbl_miss);
            a.mov_rm64(Gpr::Rdi, R_VM, VM_OFF_JIT_FNS as i32);
            a.xor32_rr(SCR3, SCR3);
            a.cmp_rr(Gpr::Rdi, SCR3);
            a.jcc(Cc::E, lbl_miss);
            a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, 4); // cfid
            a.mov_rm32(SCR1, R_VM, VM_OFF_NUM_FUNCS as i32);
            a.cmp32_rr(SCR3, SCR1);
            a.jcc(Cc::Ae, lbl_miss);
            a.mov_rm64_sib(SCR0, Gpr::Rdi, SCR3, 8, 0); // SCR0 = jf (may be NULL -> direct C JIT->INT if declined!)
            let lbl_have_jf = a.buf.new_label();
            a.xor32_rr(SCR1, SCR1);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::Ne, lbl_have_jf);
            // A missing JIT entry must have finished warmup.
            a.mov_rm64(Gpr::Rdi, R_VM, VM_OFF_JIT_HOTNESS as i32);
            a.cmp_rr(Gpr::Rdi, SCR1);
            a.jcc(Cc::E, lbl_miss);
            a.movzx_rm16_sib(SCR1, Gpr::Rdi, SCR3, 2, 0);
            a.cmp32_ri(SCR1, 0xFFFF);
            a.jcc(Cc::Ne, lbl_miss);
            a.buf.bind(lbl_have_jf);

            // 3. Load `cfm = &vm->funcs[cfid]`, check `cfm->code != NULL`, `!CLASS_CTOR` && `nregs <= 96`!
            a.lea_sib(SCR1, SCR3, SCR3, 2, 0);
            a.shl32_imm(SCR1, 4);
            a.mov_rm64(Gpr::Rdi, R_VM, VM_OFF_FUNCS as i32);
            a.add_rr(Gpr::Rdi, SCR1);
            a.mov_rm64(SCR1, Gpr::Rdi, FM_OFF_CODE as i32);
            a.test_rr(SCR1, SCR1);
            a.jcc(Cc::E, lbl_miss);
            a.movzx_rm16(SCR1, Gpr::Rdi, FM_OFF_FLAGS as i32);
            a.test32_ri(SCR1, C_FUNC_FLAG_CLASS_CTOR);
            a.jcc(Cc::Ne, lbl_miss);
            a.movzx_rm16(SCR3, Gpr::Rdi, FM_OFF_NUM_REGS as i32); // nregs
            a.cmp32_ri(SCR3, 96);
            a.jcc(Cc::A, lbl_miss);
            // fregs = max(nregs, argc)
            a.movzx_rm16(SCR1, Gpr::Rsp, 0); // argc
            let lbl_keep = a.buf.new_label();
            a.cmp32_rr(SCR3, SCR1);
            a.jcc(Cc::Ae, lbl_keep);
            a.mov32_rr(SCR3, SCR1);
            a.buf.bind(lbl_keep);

            // 4. Check `fuel_budget_left > 1`, `nxt = fp + 1 < frames_end`, `nr + 768 <= reg_stack_end` (96 * 8 = 768B!)
            a.mov_rm32(SCR2, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            a.cmp32_ri(SCR2, 1);
            a.jcc(Cc::Be, lbl_miss);
            a.lea(SCR2, R_FP, SIZE_CALL_FRAME as i32); // SCR2 = nxt
            #[cfg(all(unix, target_arch = "x86_64"))]
            let bounded = a.buf.record_bounds;
            #[cfg(not(all(unix, target_arch = "x86_64")))]
            let bounded = false;
            if bounded {
                // @ref LLP 0032.002#2.4 — preflight covers a frame and 96 registers.
                a.mov_mr32(SCR2, FP_OFF_NUM_REGS as i32, SCR3);
                a.mov_rm64(SCR3, R_FP, FP_OFF_REGS as i32);
                a.movzx_rm16(SCR1, R_FP, FP_OFF_NUM_REGS as i32);
                a.lea_sib(SCR1, SCR3, SCR1, 8, 0);
            } else {
                a.mov_rm64(SCR1, R_VM, VM_OFF_FRAMES_END as i32);
                a.cmp_rr(SCR2, SCR1);
                a.jcc(Cc::Ae, lbl_miss);
                super::x86_64_stubs::check_call_regs(&mut a, factory);
                a.jcc(Cc::A, lbl_miss);
            }
        }
        if factory {
            self.emit_factory_probe();
        }
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            // Copy `args[0..argc]` from `[rbp + OFF_TMP_OUT - 16 - i*8]` -> `nr[i]`
            // Keep `jf` (`SCR0`), `nr` (`SCR1`), `nxt` (`SCR2`) live!
            a.push(SCR0); // [rsp + 8] = jf
            a.push(SCR2); // [rsp + 0] = nxt; [rsp + 16] = argc | dst<<16 | post_pc<<32; `rsp % 16 == 0`!
            a.movzx_rm16(SCR0, Gpr::Rsp, 16); // SCR0 = argc
            a.lea(SCR2, Gpr::Rbp, OFF_TMP_OUT - 16); // SCR2 = &args[0] (descending by 8)
            a.xor32_rr(Gpr::Rdi, Gpr::Rdi); // idx = 0
            let lbl_copy_done = a.buf.new_label();
            let lbl_copy_loop = a.buf.new_label();
            a.cmp32_rr(Gpr::Rdi, SCR0);
            a.jcc(Cc::Ae, lbl_copy_done);
            a.buf.bind(lbl_copy_loop);
            a.mov_rm64(SCR3, SCR2, 0);
            a.mov_mr64_sib(SCR1, Gpr::Rdi, 8, 0, SCR3);
            a.sub_ri32(SCR2, 8);
            a.add_ri32(Gpr::Rdi, 1);
            a.cmp32_rr(Gpr::Rdi, SCR0);
            a.jcc(Cc::B, lbl_copy_loop);
            a.buf.bind(lbl_copy_done);

            // Fill `nr[argc .. fregs]` with `ETAG_UNDEFINED` using 128-bit `movdqu` pairs + exact
            // 8-byte odd-tail store (`LLP 0032.002` §2.2.2, Astra Pass 2 #2 — zero uninitialized slots!).
            a.mov_rm64(SCR2, Gpr::Rsp, 0); // SCR2 = nxt
            a.mov_rm32(Gpr::Rdi, SCR2, FP_OFF_NUM_REGS as i32); // Gpr::Rdi = fregs
            a.mov_ri64(SCR3, VAL_ETAG_UNDEFINED);
            let lbl_fill_done = a.buf.new_label();
            let lbl_fill_16 = a.buf.new_label();
            let lbl_fill_tail = a.buf.new_label();
            a.cmp32_rr(Gpr::Rdi, SCR0);
            a.jcc(Cc::Be, lbl_fill_done);
            a.movq_xmm_gpr(F_SCR0, SCR3);
            a.punpcklqdq(F_SCR0, F_SCR0); // F_SCR0 = [ETAG_UNDEFINED, ETAG_UNDEFINED]
            super::x86_64_stubs::fill_short_frame(&mut a, lbl_fill_done);
            // @ref LLP 0032.002#2.2 — initialize exactly the unused callee registers
            // Step backwards eight slots at a time until fewer than eight
            // remain. The existing pair and odd tail handle that remainder.
            if std::env::var_os("IBEX_JIT_NO_WIDE_FILL").is_none() {
                let fill_eight = a.buf.new_label();
                a.lea(SCR2, SCR0, 8);
                a.cmp32_rr(Gpr::Rdi, SCR2);
                a.jcc(Cc::B, lbl_fill_16);
                a.buf.bind(fill_eight);
                a.sub_ri32(Gpr::Rdi, 8);
                for i in [0, 16, 32, 48] {
                    a.movdqu_mr_sib(SCR1, Gpr::Rdi, 8, i, F_SCR0);
                }
                a.cmp32_rr(Gpr::Rdi, SCR2);
                a.jcc(Cc::Ae, fill_eight);
                a.cmp32_rr(Gpr::Rdi, SCR0);
                a.jcc(Cc::E, lbl_fill_done);
            }
            a.buf.bind(lbl_fill_16);
            a.lea(SCR2, SCR0, 2); // argc + 2 (uses SCR2 as scratch; reloaded right below)
            a.cmp32_rr(Gpr::Rdi, SCR2);
            a.jcc(Cc::B, lbl_fill_tail);
            a.sub_ri32(Gpr::Rdi, 2);
            a.movdqu_mr_sib(SCR1, Gpr::Rdi, 8, 0, F_SCR0);
            a.cmp32_rr(Gpr::Rdi, SCR0);
            a.jcc(Cc::A, lbl_fill_16);
            a.jmp(lbl_fill_done);
            a.buf.bind(lbl_fill_tail);
            a.sub_ri32(Gpr::Rdi, 1);
            a.mov_mr64_sib(SCR1, Gpr::Rdi, 8, 0, SCR3);
            a.buf.bind(lbl_fill_done);
            a.mov_rm64(SCR2, Gpr::Rsp, 0); // reload nxt (`SCR2`)!

            // Populate `nxt` (`SCR2`):
            a.mov_rm64(Gpr::Rdi, Gpr::Rbp, OFF_FM_PTR);
            a.mov_rm64(SCR3, Gpr::Rdi, FM_OFF_CODE as i32);
            a.mov_rm32(SCR0, Gpr::Rsp, 20); // post_pc (high 32 bits of [rsp + 16])
            a.add_rr(SCR3, SCR0);
            a.mov_mr64(SCR2, FP_OFF_SAVED_IP as i32, SCR3);
            a.mov_rm64(SCR3, R_FP, FP_OFF_REGS as i32);
            a.mov_mr64(SCR2, FP_OFF_SAVED_REGS as i32, SCR3);
            a.mov_rm64(SCR3, Gpr::Rdi, FM_OFF_ICS as i32);
            a.mov_mr64(SCR2, FP_OFF_SAVED_ICS as i32, SCR3);
            a.mov_mr64(SCR2, FP_OFF_REGS as i32, SCR1);
            a.mov_rm64(SCR3, Gpr::Rbp, OFF_TMP_OUT); // cv
            a.mov_mr64(SCR2, FP_OFF_CLOSURE as i32, SCR3);
            a.mov_rm64(Gpr::Rdi, Gpr::Rbp, OFF_TMP_OUT - 8); // tv
            a.mov_mr64(SCR2, FP_OFF_THIS_VAL as i32, Gpr::Rdi);
            a.mov32_rr(SCR3, SCR3);
            a.mov_rm32_sib(SCR3, R_CAGE, SCR3, 1, 4); // cfid
            a.mov_mr32(SCR2, FP_OFF_FN_ID as i32, SCR3);
            // Pack `fregs (u16) | (dst_bc_reg << 16)` at `FP_OFF_NUM_REGS`
            a.movzx_rm16(SCR3, SCR2, FP_OFF_NUM_REGS as i32);
            a.movzx_rm8(SCR0, Gpr::Rsp, 18); // dst_bc_reg (byte 2 of [rsp + 16])
            a.shl32_imm(SCR0, 16);
            a.or32_rr(SCR3, SCR0);
            a.mov_mr32(SCR2, FP_OFF_NUM_REGS as i32, SCR3);
            a.movzx_rm16(SCR0, Gpr::Rsp, 16); // argc
            a.mov_mr32(SCR2, FP_OFF_ARGC as i32, SCR0);
            a.mov_rm32(SCR3, R_VM, VM_OFF_CUR_MODULE_ID as i32);
            a.mov_mr32(SCR2, FP_OFF_MOD_ID as i32, SCR3);

            // Compiled calls own their depth increment. EnterInterpPrepared handles its own.
            a.mov_mr64(R_VM, VM_OFF_FP as i32, SCR2);
            a.pop(SCR2); // nxt
            a.pop(SCR0); // jf (`rsp % 16 == 0`!)
        }
        self.emit_save_alloc_caller_gprs();
        {
            let lbl_call_interp = self.buf.new_label();
            let lbl_call_done = self.buf.new_label();
            let mut a = X64Asm::new(&mut self.buf);
            a.test_rr(SCR0, SCR0);
            a.jcc(Cc::E, lbl_call_interp);
            a.mov_rr(SCR1, SCR0); // jf
            Self::invoke_direct(&mut a, false);
            a.jmp(lbl_call_done);

            a.buf.bind(lbl_call_interp);
            // Load `cfm = &vm->funcs[nxt->fn_id]` (`rdx`) and call `EnterInterpPrepared(vm, nxt, cfm, &OFF_TMP_OUT)`!
            // NOTE: `SCR2` is `Gpr::Rdx`, so move `nxt` into `Gpr::Rsi` FIRST before clobbering `Gpr::Rdx`!
            a.mov_rr(Gpr::Rsi, SCR2); // 2nd arg: nxt (`rsi`)
            a.mov_rm32(SCR0, Gpr::Rsi, FP_OFF_FN_ID as i32); // cfid (`rax`)
            a.lea_sib(SCR1, SCR0, SCR0, 2, 0);
            a.shl32_imm(SCR1, 4);
            a.mov_rm64(Gpr::Rdx, R_VM, VM_OFF_FUNCS as i32);
            a.add_rr(Gpr::Rdx, SCR1); // 3rd arg: cfm (`rdx`)
            a.mov_rr(Gpr::Rdi, R_VM); // 1st arg: vm (`rdi`)
            a.lea(Gpr::Rcx, Gpr::Rbp, OFF_TMP_OUT); // 4th arg: out_ret (`rcx`)
            a.mov_rm64(Gpr::R11, R_VM, VM_OFF_JIT_HELPERS as i32);
            a.mov_rm64(Gpr::R11, Gpr::R11, ((JitHelperId::EnterInterpPrepared as usize) * 8) as i32);
            a.call_r(Gpr::R11);

            a.buf.bind(lbl_call_done);
        }
        self.restore_direct_caller((self.lir.call_live_gp_mask, self.lir.call_live_fp_mask));
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.add_ri32(Gpr::Rsp, 8); // drop saved meta word
            a.mov_ri32(SCR1, 1);     // hit!
            a.ret();

            // Fast zero-safepoint `CELL_NATIVE_FN` branch (`argc <= 3`, e.g. `Map.prototype.{get,set,has,keys}`,
            // `Array.prototype.{push,pop,slice}`, `Array.isArray`, `String.prototype.{slice,indexOf,startsWith}`):
            // Inline `Array.prototype.pop()` (0-arg) and `Array.isArray(x)` (1-arg) right in hot asm,
            // and dispatch all other fast natives directly to `ibex_try_call_native_fast`!
            a.buf.bind(lbl_check_native);
            a.cmp32_ri(SCR1, CELL_NATIVE_FN as i32);
            a.jcc(Cc::Ne, lbl_miss);
            a.movzx_rm16(SCR3, Gpr::Rsp, 0); // argc
            a.cmp32_ri(SCR3, 3);
            a.jcc(Cc::A, lbl_miss);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 4); // nbid = CellHeader.extra
            let lbl_not_is_arr = a.buf.new_label();
            a.cmp32_ri(SCR1, BID_ARRAY_IS_ARRAY as i32);
            a.jcc(Cc::Ne, lbl_not_is_arr);
            // Inline `Array.isArray(args[0])`!
            a.test32_rr(SCR3, SCR3);
            let lbl_ia_false = a.buf.new_label();
            let lbl_ia_true = a.buf.new_label();
            a.jcc(Cc::E, lbl_ia_false);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 16);
            a.mov_rr(SCR2, SCR0);
            a.mov_ri64(Gpr::Rdi, VAL_PTAG_MASK);
            a.and_rr(SCR2, Gpr::Rdi);
            a.mov_ri64(Gpr::Rdi, VAL_PTAG_OBJECT);
            a.cmp_rr(SCR2, Gpr::Rdi);
            a.jcc(Cc::Ne, lbl_ia_false);
            a.mov32_rr(SCR2, SCR0);
            a.movzx_rm8_sib(SCR0, R_CAGE, SCR2, 1, 0);
            a.cmp32_ri(SCR0, CELL_ARRAY as i32);
            a.jcc(Cc::E, lbl_ia_true);
            a.cmp32_ri(SCR0, ibex_heap::CellKind::Proxy as i32);
            a.jcc(Cc::E, lbl_miss);
            a.buf.bind(lbl_ia_false);
            a.mov_ri64(SCR0, VAL_ETAG_FALSE);
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
            a.xor32_rr(Gpr::Rax, Gpr::Rax);
            a.add_ri32(Gpr::Rsp, 8);
            a.mov_ri32(SCR1, 1);
            a.ret();
            a.buf.bind(lbl_ia_true);
            a.mov_ri64(SCR0, VAL_ETAG_TRUE);
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
            a.xor32_rr(Gpr::Rax, Gpr::Rax);
            a.add_ri32(Gpr::Rsp, 8);
            a.mov_ri32(SCR1, 1);
            a.ret();

            a.buf.bind(lbl_not_is_arr);
            // Inline `Array.prototype.pop()` (0-arg fast path, handles PackedDouble & PackedValues
            // directly in hot asm without C FFI — hot in RBush `multiSelect`/`search`/`_all` & Prettier!).
            let lbl_not_pop = a.buf.new_label();
            a.cmp32_ri(SCR1, BID_ARRAY_POP as i32);
            a.jcc(Cc::Ne, lbl_not_pop);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 8); // tv = arr
            a.mov_rr(SCR2, SCR0);
            a.mov_ri64(Gpr::Rdi, VAL_PTAG_MASK);
            a.and_rr(SCR2, Gpr::Rdi);
            a.mov_ri64(Gpr::Rdi, VAL_PTAG_OBJECT);
            a.cmp_rr(SCR2, Gpr::Rdi);
            a.jcc(Cc::Ne, lbl_not_pop);
            a.mov32_rr(SCR2, SCR0); // arr_off
            a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR2, 1, 0); // meta
            a.mov32_rr(SCR0, Gpr::Rdi);
            a.and32_ri(SCR0, 0xFF | C_FLAG_FROZEN | C_FLAG_ARRAY_HAS_INDEX_PROPS);
            a.cmp32_ri(SCR0, CELL_ARRAY as i32);
            a.jcc(Cc::Ne, lbl_not_pop);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, ARR_OFF_PROPS as i32);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::Ne, lbl_not_pop);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4); // len
            let lbl_pop_empty = a.buf.new_label();
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, lbl_pop_empty);
            a.sub_ri32(SCR0, 1); // nlen = len - 1
            a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32); // st_off
            a.test32_rr(SCR3, SCR3);
            a.jcc(Cc::E, lbl_not_pop);
            a.shr32_imm(Gpr::Rdi, 16); // ek
            a.test32_rr(Gpr::Rdi, Gpr::Rdi);
            let lbl_pop_sv = a.buf.new_label();
            a.jcc(Cc::Ne, lbl_pop_sv);
            // PackedDouble (`ek == 0`)
            a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR3, 1, DA_OFF_LEN as i32);
            a.cmp32_rr(SCR0, Gpr::Rdi);
            a.jcc(Cc::Ae, lbl_not_pop);
            a.mov_mr32_sib(R_CAGE, SCR3, 1, DA_OFF_LEN as i32, SCR0);
            a.mov_mr32_sib(R_CAGE, SCR2, 1, 4, SCR0);
            a.lea_sib(SCR2, R_CAGE, SCR3, 1, DA_OFF_DATA as i32);
            a.mov_rm64_sib(SCR0, SCR2, SCR0, 8, 0);
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
            a.xor32_rr(Gpr::Rax, Gpr::Rax);
            a.add_ri32(Gpr::Rsp, 8);
            a.mov_ri32(SCR1, 1);
            a.ret();

            a.buf.bind(lbl_pop_sv);
            a.cmp32_ri(Gpr::Rdi, 1); // PackedValues (`ek == 1`, zero holes!)
            a.jcc(Cc::Ne, lbl_not_pop);
            a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR3, 1, SVA_OFF_LEN as i32);
            a.cmp32_rr(SCR0, Gpr::Rdi);
            a.jcc(Cc::Ae, lbl_not_pop);
            a.mov_mr32_sib(R_CAGE, SCR3, 1, SVA_OFF_LEN as i32, SCR0);
            a.mov_mr32_sib(R_CAGE, SCR2, 1, 4, SCR0);
            a.lea_sib(SCR2, R_CAGE, SCR3, 1, SVA_OFF_DATA as i32);
            a.mov_rm32_sib(SCR0, SCR2, SCR0, 4, 0);
            super::x86_64_stubs::call_vm_stub(&mut a, ibex_vm::jit_rt::JitStubId::UnpackSv, SCR1);
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
            a.xor32_rr(Gpr::Rax, Gpr::Rax);
            a.add_ri32(Gpr::Rsp, 8);
            a.mov_ri32(SCR1, 1);
            a.ret();

            a.buf.bind(lbl_pop_empty);
            a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
            a.xor32_rr(Gpr::Rax, Gpr::Rax);
            a.add_ri32(Gpr::Rsp, 8);
            a.mov_ri32(SCR1, 1);
            a.ret();

            a.buf.bind(lbl_not_pop);
            a.movzx_rm16(SCR3, Gpr::Rsp, 0); // reload argc (may have been clobbered by pop check!)
            a.cmp32_ri(SCR1, 200); // BID_INVOKE_HOST_CAP (200) & BID_INVOKE_EXTERNAL_NATIVE (201) -> slow
            a.jcc(Cc::E, lbl_miss);
            a.cmp32_ri(SCR1, 201);
            a.jcc(Cc::E, lbl_miss);
        }
        self.emit_save_alloc_caller_gprs();
        {
            // Assemble ascending `args_buf[0..3]` on stack (`sub rsp, 32` keeps 16B alignment!),
            // save `nbid` (`SCR1`) and `argc` (`SCR3`) into callee-arg regs!
            // `ibex_try_call_native_fast(vm[rdi], cage[rsi], bid[rdx], tv[rcx], args[r8], argc[r9], out_res[rsp+0])`
            // Wait: 7th arg `out_res` is on the stack (`[rsp + 0]`), and we must keep `rsp % 16 == 0`!
            // Allocate 48B (`sub rsp, 48`, 48 % 16 == 0):
            //   `[rsp + 0]` = 7th arg `out_res = &rbp[OFF_TMP_OUT]`
            //   `[rsp + 16]` = `args[0]`, `[rsp + 24]` = `args[1]`, `[rsp + 32]` = `args[2]`!
            // Note: `SCR1 = nbid`, `SCR3 = argc` are still live across `emit_save_alloc_caller_gprs`
            // (which only pushes `r8, r9, r10, rcx` and XMMs; does NOT touch `r11`, `rsi`, `rax`, `rdx`, `rdi`)!
            let mut a = X64Asm::new(&mut self.buf);
            a.sub_ri32(Gpr::Rsp, 48);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 16);
            a.mov_mr64(Gpr::Rsp, 16, SCR0);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 24);
            a.mov_mr64(Gpr::Rsp, 24, SCR0);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 32);
            a.mov_mr64(Gpr::Rsp, 32, SCR0);
            a.lea(SCR0, Gpr::Rbp, OFF_TMP_OUT);
            a.mov_mr64(Gpr::Rsp, 0, SCR0); // 7th arg: out_res
            a.mov32_rr(Gpr::R9, SCR3);     // 6th arg: argc
            a.lea(Gpr::R8, Gpr::Rsp, 16);  // 5th arg: args
            a.mov_rm64(Gpr::Rcx, Gpr::Rbp, OFF_TMP_OUT - 8); // 4th arg: tv
            a.mov32_rr(Gpr::Rdx, SCR1);    // 3rd arg: bid
            a.mov_rr(Gpr::Rsi, R_CAGE);    // 2nd arg: cage
            a.mov_rr(Gpr::Rdi, R_VM);      // 1st arg: vm
            a.mov_rm64(Gpr::R11, R_VM, VM_OFF_JIT_HELPERS as i32);
            a.mov_rm64(Gpr::R11, Gpr::R11, ((JitHelperId::TryCallNativeFast as usize) * 8) as i32);
            a.call_r(Gpr::R11);
            a.add_ri32(Gpr::Rsp, 48);
        }
        self.emit_restore_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(Gpr::Rax, Gpr::Rax);
            a.jcc(Cc::E, lbl_miss);
            a.xor32_rr(Gpr::Rax, Gpr::Rax); // STATUS_OK
            a.add_ri32(Gpr::Rsp, 8);
            a.mov_ri32(SCR1, 1); // hit!
            a.ret();

            a.buf.bind(lbl_miss);
            a.add_ri32(Gpr::Rsp, 8);
            a.xor32_rr(SCR1, SCR1);  // miss!
            a.ret();
        }
    }

    #[cfg(feature = "jit")]
    pub(super) fn enter_depth(a: &mut X64Asm<'_>) {
        a.mov_rm32(SCR3, R_VM, VM_OFF_JIT_DEPTH as i32);
        a.add_ri32(SCR3, 1);
        a.mov_mr32(R_VM, VM_OFF_JIT_DEPTH as i32, SCR3);
    }

    // SCR1 is the live compiled entry and SCR2 is its published frame.
    #[cfg(feature = "jit")]
    pub(super) fn invoke_direct(a: &mut X64Asm<'_>, forward: bool) {
        Self::enter_depth(a);
        a.mov_rr(Gpr::Rdi, R_VM);
        a.mov_rr(Gpr::Rsi, SCR2); // nxt
        if forward { a.mov_rm64(Gpr::Rdx, Gpr::Rbp, super::x86_64::OFF_OUT_RET); }
        else { a.lea(Gpr::Rdx, Gpr::Rbp, OFF_TMP_OUT); }
        a.call_r(SCR1);
        a.dec_m32(R_VM, VM_OFF_JIT_DEPTH as i32);
    }

    #[cfg(feature = "jit")]
    pub(super) fn restore_direct_caller(&mut self, mask: (u8, u16)) {
        let lbl_ret_ok = self.buf.new_label();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rm64(R_CAGE, R_VM, VM_OFF_CAGE_BASE as i32);
            // Invalidate per-frame TypedArray cache ONLY if this function actually uses it!
            if self.uses_ta_cache {
                a.xor32_rr(Gpr::R11, Gpr::R11);
                for k in 0..4 {
                    a.mov_mr32(Gpr::Rbp, super::x86_64::OFF_TA_CACHE_0 - k * 24, Gpr::R11);
                }
            }
        }
        self.emit_restore_caller_regs(mask.0, mask.1);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.cmp32_ri(Gpr::Rax, STATUS_BUDGET);
            a.jcc(Cc::E, lbl_ret_ok);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.buf.bind(lbl_ret_ok);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_call_fast_or_slow(
        &mut self,
        dst: ValId,
        args: &[ValId],
        dst_bc_reg: u8,
        bc_pc: u32,
        post_pc: u32,
        deopt: u32,
        direct: Option<super::Label>,
        retry: Option<super::Label>,
    ) {
        // `emit_call_fast_or_slow`: dead `_dlbl` deleted (`LLP 0032.001` §2.1).
        if args.len() <= 8 {
            for (i, &av) in args.iter().enumerate() {
                self.load_gp(SCR0, av);
                X64Asm::new(&mut self.buf).mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 16 - (i as i32) * 8, SCR0);
            }
            if args.is_empty() {
                X64Asm::new(&mut self.buf).mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
                X64Asm::new(&mut self.buf).mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 16, SCR0);
                X64Asm::new(&mut self.buf).mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 24, SCR0);
            } else if args.len() == 1 {
                X64Asm::new(&mut self.buf).mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
                X64Asm::new(&mut self.buf).mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 24, SCR0);
            }
            let lbl_slow = self.buf.new_label();
            let lbl_after_call = self.buf.new_label();
            // Direct JIT-to-JIT call via 5-byte `call_rel(direct_call_stub)` (shrinks hot call sites 10×!):
            #[cfg(feature = "jit")]
            {
                let stub = match self.direct_call_stub {
                    Some(l) => l,
                    None => {
                        let l = self.buf.new_label();
                        self.direct_call_stub = Some(l);
                        l
                    }
                };
                let packed = (args.len() as u32) | ((dst_bc_reg as u32) << 16);
                let mut a = X64Asm::new(&mut self.buf);
                a.mov_ri32(SCR0, packed as i32);
                a.mov_ri32(SCR2, post_pc as i32);
                a.call_rel(stub);
                a.test32_rr(SCR1, SCR1);
                a.jcc(Cc::E, lbl_slow);
                a.jmp(lbl_after_call);
            }

            #[cfg(feature = "jit")]
            self.buf.set_section(Section::Far);
            self.buf.bind(lbl_slow);
            {
                let packed_ad = (args.len() as u32) | ((dst_bc_reg as u32) << 16);
                let packed_pc = bc_pc | ((post_pc - bc_pc) << 24);
                let mut a = X64Asm::new(&mut self.buf);
                a.mov_ri32(SCR0, packed_ad as i32);
                a.mov_ri32(Gpr::Rdi, packed_pc as i32);
            }
            self.emit_call_vm_stub(ibex_vm::jit_rt::JitStubId::CallSlow, SCR1);
            if self.uses_ta_cache {
                let mut a = X64Asm::new(&mut self.buf);
                a.xor32_rr(SCR1, SCR1);
                for k in 0..4 {
                    a.mov_mr32(Gpr::Rbp, super::x86_64::OFF_TA_CACHE_0 - k * 24, SCR1);
                }
            }
            #[cfg(feature = "jit")]
            {
                X64Asm::new(&mut self.buf).jmp(lbl_after_call);
                self.buf.set_section(Section::Hot);
            }
            self.buf.bind(lbl_after_call);
        } else {
            let arg_buf_bytes = (((args.len() * 8) + 15) & !15) as i32;
            let (gp, fp) = self.lir.caller_mask(dst);
            self.emit_save_caller_regs(gp, fp);
            X64Asm::new(&mut self.buf).sub_ri32(Gpr::Rsp, arg_buf_bytes);
            for (ai, &av) in args.iter().enumerate() {
                self.load_gp(SCR0, av);
                X64Asm::new(&mut self.buf).mov_mr64(Gpr::Rsp, (ai as i32) * 8, SCR0);
            }
            {
                let mut a = X64Asm::new(&mut self.buf);
                a.mov_rr(SCR1, Gpr::Rsp);
                a.push(SCR1);
                a.lea(SCR0, Gpr::Rbp, OFF_TMP_OUT);
                a.push(SCR0);
                a.mov_ri64(SCR0, dst_bc_reg as u64);
                a.push(SCR0);
                a.mov_ri64(SCR0, args.len() as u64);
                a.push(SCR0);
                a.push(SCR1);
                a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 8);
                a.push(SCR0);
                a.mov_rr(Gpr::Rdi, R_VM);
                a.mov_rr(Gpr::Rsi, R_FP);
                a.mov_rm64(Gpr::Rdx, Gpr::Rbp, OFF_FM_PTR);
                a.mov_ri32(Gpr::Rcx, bc_pc as i32);
                a.mov_ri32(Gpr::R8, post_pc as i32);
                a.mov_rm64(Gpr::R9, Gpr::Rbp, OFF_TMP_OUT);
            }
            self.emit_call_helper(JitHelperId::CompactCallNoleaf);
            X64Asm::new(&mut self.buf).add_ri32(Gpr::Rsp, 48 + arg_buf_bytes);
            self.emit_restore_caller_regs(gp, fp);
        }
        if let Some(hit) = direct { self.buf.bind(hit); }
        let lbl_ok = self.buf.new_label();
        let lbl_non_ok = self.buf.new_label();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(Gpr::Rax, Gpr::Rax);
            a.jcc(Cc::Ne, lbl_non_ok);
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_non_ok);
        // Compact 12-byte RIP-relative `CalleeBudgetPause` exit (`LLP 0032.001` §2.2),
        // replacing the per-call open-coded register-materialization loop!
        let lbl_callee_budget = self.alloc_callee_budget_stub(deopt, dst_bc_reg);
        {
            let mut a = X64Asm::new(&mut self.buf);
            if let Some(retry) = retry {
                a.cmp32_ri(Gpr::Rax, super::x86_64_cold_stubs::RETRY_NATIVE_CALL);
                a.jcc(Cc::E, retry);
            }
            a.cmp32_ri(Gpr::Rax, STATUS_BUDGET);
            a.jcc(Cc::E, lbl_callee_budget);
        }
        if self.hir.has_exc_handlers {
            let tlbl = self.alloc_throw_stub(deopt);
            let mut a = X64Asm::new(&mut self.buf);
            a.cmp32_ri(Gpr::Rax, STATUS_THROW);
            a.jcc(Cc::E, tlbl);
        }
        self.emit_epilogue_return_eax();
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_ok);
        X64Asm::new(&mut self.buf).mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        self.store_gp(dst, SCR0);
    }

    pub(super) fn emit_call(
        &mut self,
        inst: &crate::hir::HirInst,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] carry: Option<super::x86_64_products::Carry>,
    ) {
        let dst = inst.val;
        let HirOp::Call { callee, this_val, ref args, dst_bc_reg, bc_pc, post_pc, deopt } = inst.op
            else { unreachable!() };
        self.load_gp(SCR0, callee);
        self.load_gp(SCR1, this_val);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 8, SCR1);
        }
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        let direct = self.emit_power(dst, bc_pc, args).or_else(|| self.emit_choice(args, post_pc))
            .or_else(|| self.emit_arithmetic_call(dst, callee, args))
            .or_else(|| self.emit_argument_fold(dst, args))
            .or_else(|| super::x86_64_dv::paired::mapper::inline(self,dst,args))
            .or_else(|| self.emit_method(dst, this_val, args, dst_bc_reg, post_pc, carry));
        #[cfg(not(all(unix, feature = "jit", target_arch = "x86_64")))]
        let direct = None;
        let retry = (args.len() <= 3 && !matches!(self.hir.inst(this_val).op, HirOp::ConstTagged(v) if (v & VAL_PTAG_MASK) != VAL_PTAG_OBJECT))
            .then(|| self.alloc_deopt_stub_with_reason(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP));
        self.emit_call_fast_or_slow(dst, args, dst_bc_reg, bc_pc, post_pc, deopt, direct, retry);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_call_prop(
        &mut self,
        dst: ValId,
        obj: ValId,
        atom: u16,
        ic: u8,
        args: &[ValId],
        dst_bc_reg: u8,
        bc_pc: u32,
        post_pc: u32,
        deopt: u32,
    ) {
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        let skip = self.emit_loop_method(dst, obj).or_else(|| self.emit_update(dst, obj))
            .or_else(|| self.emit_field_choices(dst, obj));
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        if let Some(done) = skip && self.hir.guarded_method_update {
            return self.finish_guarded_update(done, deopt);
        }
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        let direct = self.emit_method(dst, obj, args, dst_bc_reg, post_pc, None);
        #[cfg(not(all(unix, feature = "jit", target_arch = "x86_64")))]
        let direct = None;
        // @ref LLP 0032.002#2.4 — replay only this call if lookup enters JS, charging entry once.
        let lbl_get_slow = if self.hir.guarded_method_update {
            self.alloc_deopt_stub(deopt)
        } else {
            self.buf.new_label()
        };
        self.load_property_callee(dst, obj, atom, ic, lbl_get_slow);
        if self.hir.guarded_method_update {
            let retry = self.alloc_deopt_stub_with_reason(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP);
            return self.emit_call_fast_or_slow(dst, args, dst_bc_reg, bc_pc, post_pc, deopt, direct, Some(retry));
        }
        let lbl_got_callee = self.buf.new_label();
        let replay = self.alloc_deopt_stub_with_reason(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP);
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_get_slow);
        {
            // @ref LLP 0032.002#2.4 — CallProp combines lookup and invocation.
            // Retain the non-collecting PIC probe. A getter must resume at
            // this instruction, with the original receiver and arguments.
            let pic_off = (ic as u32) * (SIZE_PIC4 as u32);
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 8);
            a.mov_ri32(Gpr::Rdi, (atom as u32 | pic_off << 16) as i32);
            a.mov_ri32(Gpr::Rdx, super::x86_64_cold_stubs::CALL_PROP_PROBE);
        }
        self.emit_call_vm_stub(ibex_vm::jit_rt::JitStubId::GetByIdSlow, SCR1);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::Ne, replay);
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
            a.jmp(lbl_got_callee);
        }
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_got_callee);
        self.emit_call_fast_or_slow(dst, args, dst_bc_reg, bc_pc, post_pc, deopt, direct, Some(replay));
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        if let Some(done) = skip {
            self.buf.bind(done);
        }
    }

    pub(super) fn emit_tagged_strict_eq(&mut self, dst: ValId, va: ValId, vb: ValId, is_neq: bool) {
        // A newly allocated JS object compares by identity even after publication.
        if self.hir.inst(va).op.creates_object() || self.hir.inst(vb).op.creates_object() {
            self.load_gp(SCR0, va);
            self.load_gp(SCR1, vb);
            let mut a = X64Asm::new(&mut self.buf);
            a.cmp_rr(SCR0, SCR1);
            a.setcc(if is_neq { Cc::Ne } else { Cc::E }, SCR0);
            self.store_gp(dst, SCR0);
            return;
        }
        // Ultra-fast specialization when either operand is a compile-time immediate constant
        // (`undefined`, `null`, `true`, `false` — i.e. `ConstTagged(bits)` where `bits >= VAL_FIRST_TAG_BITS`
        // and tag is NOT String/BigInt): strict equality is a SINGLE 64-bit integer compare (`cmp + setcc`,
        // shrinking `RequireObject` / `x === null` / `x === undefined` from 260 bytes -> 18 bytes!).
        let imm_const = match (&self.hir.inst(va).op, &self.hir.inst(vb).op) {
            (_, &HirOp::ConstTagged(bits))
                if bits >= VAL_FIRST_TAG_BITS
                    && (bits & VAL_PTAG_MASK) != VAL_PTAG_STRING
                    && (bits & VAL_PTAG_MASK) != VAL_PTAG_BIGINT =>
            {
                Some((va, bits))
            }
            (&HirOp::ConstTagged(bits), _)
                if bits >= VAL_FIRST_TAG_BITS
                    && (bits & VAL_PTAG_MASK) != VAL_PTAG_STRING
                    && (bits & VAL_PTAG_MASK) != VAL_PTAG_BIGINT =>
            {
                Some((vb, bits))
            }
            _ => None,
        };
        if let Some((other, bits)) = imm_const {
            self.load_gp(SCR0, other);
            {
                let mut a = X64Asm::new(&mut self.buf);
                a.mov_ri64(SCR1, bits);
                a.cmp_rr(SCR0, SCR1);
                a.setcc(if is_neq { Cc::Ne } else { Cc::E }, SCR0);
            }
            self.store_gp(dst, SCR0);
            return;
        }
        // Fast specialization when either operand is a non-zero finite number constant (`BoxF64(ConstF64(bits))`
        // where `d != 0.0 && !d.is_nan()`, e.g. `b !== -1` in Delaunator `_link`!):
        // Two IEEE-754 doubles are `===` to a finite non-zero double `bits` IFF their raw 64-bit bits are IDENTICAL!
        // (No `-0.0 === +0.0` edge case, no NaN edge case, and non-numbers have `>= VAL_FIRST_TAG_BITS` != `bits`!)
        let nz_f64_const = |v: ValId| -> Option<u64> {
            let bits = match self.hir.inst(v).op {
                HirOp::BoxF64(inner) => match self.hir.inst(inner).op {
                    HirOp::ConstF64(b) => b,
                    _ => return None,
                },
                HirOp::ConstTagged(b) if b < VAL_FIRST_TAG_BITS => b,
                _ => return None,
            };
            let d = f64::from_bits(bits);
            if d.is_finite() && d != 0.0 {
                Some(bits)
            } else {
                None
            }
        };
        if let Some((other, bits)) = nz_f64_const(vb)
            .map(|b| (va, b))
            .or_else(|| nz_f64_const(va).map(|b| (vb, b)))
        {
            self.load_gp(SCR0, other);
            {
                let mut a = X64Asm::new(&mut self.buf);
                a.mov_ri64(SCR1, bits);
                a.cmp_rr(SCR0, SCR1);
                a.setcc(if is_neq { Cc::Ne } else { Cc::E }, SCR0);
            }
            self.store_gp(dst, SCR0);
            return;
        }
        // Fast specialization when either operand is a known 1-char ASCII `AsciiCodeToStr`
        // (e.g. MiniSearch `key[i] !== query[j]` inside the DP inner loop!).
        // Check: `a === b` directly handles identical interned `ascii_chars` pointers in 2 insns;
        // if unequal, check if `other` is ALSO `PTAG_STRING` of `len == 1` — if not, false;
        // if both are 1-byte `CELL_STRING_INLINE` of `len == 1`, compare the single byte at `+16`
        // (ZERO byte loop, ZERO `VAL_FIRST_TAG_BITS` / `BigInt` / `F_SCR` checks in hot code!).
        let ascii_pair = match (&self.hir.inst(va).op, &self.hir.inst(vb).op) {
            (_, &HirOp::AsciiCodeToStr { .. }) => Some((vb, va)),
            (&HirOp::AsciiCodeToStr { .. }, _) => Some((va, vb)),
            _ => None,
        };
        if let Some((ascii_v, other_v)) = ascii_pair {
            self.load_gp(SCR0, ascii_v);
            self.load_gp(SCR1, other_v);
            let lbl_check_str = self.buf.new_label();
            let lbl_true = self.buf.new_label();
            let lbl_false = self.buf.new_label();
            let lbl_done = self.buf.new_label();
            let lbl_slow = self.buf.new_label();
            {
                let mut a = X64Asm::new(&mut self.buf);
                // Pointer equality fast hit (`vm->ascii_chars[c] == vm->ascii_chars[c]` -> 100% hit for equal chars!)
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::E, lbl_true);
                // Check `other_v` is `PTAG_STRING` with `len == 1` (if not, definitely `!=`!)
                a.mov_rr(SCR2, SCR1);
                a.mov_ri64(SCR3, VAL_PTAG_MASK);
                a.and_rr(SCR2, SCR3);
                a.mov_ri64(SCR3, VAL_PTAG_STRING);
                a.cmp_rr(SCR2, SCR3);
                a.jcc(Cc::Ne, lbl_false);
                a.mov32_rr(SCR3, SCR1); // other_off
                a.mov_rm32_sib(SCR2, R_CAGE, SCR3, 1, 4); // other_len
                a.cmp32_ri(SCR2, 1);
                a.jcc(Cc::Ne, lbl_false);
                // Check `other_v` is 1-byte `CELL_STRING_INLINE` and compare single byte at `+16`!
                a.mov_rm32_sib(SCR2, R_CAGE, SCR3, 1, 0);
                a.and32_ri(SCR2, 0x00FF | C_FLAG_TWO_BYTE);
                a.cmp32_ri(SCR2, CELL_STRING_INLINE as i32);
                a.jcc(Cc::Ne, lbl_check_str);
                a.mov32_rr(SCR2, SCR0); // ascii_off (always 1-byte CELL_STRING_INLINE!)
                a.movzx_rm8_sib(SCR2, R_CAGE, SCR2, 1, STR_INLINE_OFF_DATA as i32);
                a.movzx_rm8_sib(SCR3, R_CAGE, SCR3, 1, STR_INLINE_OFF_DATA as i32);
                a.cmp32_rr(SCR2, SCR3);
                a.jcc(Cc::E, lbl_true);
                a.jmp(lbl_false);
            }
            self.buf.set_section(Section::Far);
            self.buf.bind(lbl_check_str);
            self.buf.bind(lbl_slow);
            self.emit_save_alloc_caller_gprs();
            {
                let mut a = X64Asm::new(&mut self.buf);
                a.mov_rr(Gpr::Rdx, SCR1);
                a.mov_rr(Gpr::Rsi, SCR0);
                a.mov_rr(Gpr::Rdi, R_VM);
            }
            self.emit_call_helper(JitHelperId::SlowStrictEq);
            self.emit_restore_alloc_caller_gprs();
            {
                let mut a = X64Asm::new(&mut self.buf);
                a.test32_rr(Gpr::Rax, Gpr::Rax);
                a.jcc(Cc::Ne, lbl_true);
                a.jmp(lbl_false);
            }
            self.buf.set_section(Section::Hot);
            self.buf.bind(lbl_true);
            X64Asm::new(&mut self.buf).mov_ri32(SCR0, i32::from(!is_neq));
            X64Asm::new(&mut self.buf).jmp(lbl_done);
            self.buf.bind(lbl_false);
            X64Asm::new(&mut self.buf).mov_ri32(SCR0, i32::from(is_neq));
            self.buf.bind(lbl_done);
            self.store_gp(dst, SCR0);
            return;
        }
        // Fast specialization when either operand is a KNOWN non-negative `i32` boxed to `f64`
        // (`BoxF64(I32ToF64(iv))` with `i32_min >= 0`, e.g. `InlineStrCharCode` in PostCSS `nextToken`
        // or `DataViewGetU8` in MsgPack!):
        // Wait: if `iv` can be `0`, `-0.0 === +0.0`! For `b = +0.0` or `-0.0`, `ucomisd` handles both
        // in 4 instructions (18 bytes vs 260 bytes!), and for non-number `other`, `other >= FIRST_TAG_BITS`
        // immediately returns `false`!
        let known_num_pair = if self.hir.val_ty(va).is_known_number() {
            Some((va, vb))
        } else if self.hir.val_ty(vb).is_known_number() {
            Some((vb, va))
        } else {
            None
        };
        if let Some((num_v, other_v)) = known_num_pair {
            self.load_gp(SCR0, num_v);
            self.load_gp(SCR1, other_v);
            let lbl_false = self.buf.new_label();
            let lbl_done = self.buf.new_label();
            {
                let mut a = X64Asm::new(&mut self.buf);
                // If `other_v >= VAL_FIRST_TAG_BITS` (not a number), strictly unequal!
                a.mov_ri64(SCR2, VAL_FIRST_TAG_BITS);
                a.cmp_rr(SCR1, SCR2);
                a.jcc(Cc::Ae, lbl_false);
                // Both are IEEE-754 doubles: `ucomisd` handles `+0.0 === -0.0` and `NaN !== NaN`!
                // CRITICAL: `setcc` emits `and32_ri(dst, 1)` which CLOBBERS EFLAGS (`ZF`/`PF`), so
                // emit BOTH `setcc_raw` BEFORE masking!
                a.movq_xmm_gpr(F_SCR0, SCR0);
                a.movq_xmm_gpr(F_SCR1, SCR1);
                a.ucomisd(F_SCR0, F_SCR1);
                if is_neq {
                    // `!=` is true if `PF=1` (NaN) OR `ZF=0`!
                    a.setcc_raw(Cc::Ne, SCR0);
                    a.setcc_raw(Cc::P, SCR1);
                    a.or32_rr(SCR0, SCR1);
                    a.and32_ri(SCR0, 1);
                } else {
                    // `==` is true iff `PF=0` AND `ZF=1`!
                    a.setcc_raw(Cc::E, SCR0);
                    a.setcc_raw(Cc::Np, SCR1);
                    a.and32_rr(SCR0, SCR1);
                    a.and32_ri(SCR0, 1);
                }
                a.jmp(lbl_done);
                a.buf.bind(lbl_false);
                a.mov_ri32(SCR0, i32::from(is_neq));
                a.buf.bind(lbl_done);
            }
            self.store_gp(dst, SCR0);
            return;
        }
        // General polymorphic `TaggedStrictEq` / `TaggedStrictNeq`: call VM-wide `JitStubId::StrictEq`!
        self.load_gp(SCR0, va);
        self.load_gp(SCR1, vb);
        self.emit_call_vm_stub(ibex_vm::jit_rt::JitStubId::StrictEq, Gpr::Rdi);
        {
            let mut a = X64Asm::new(&mut self.buf);
            if is_neq {
                a.mov_ri32(SCR1, 1);
                a.xor32_rr(SCR0, SCR1);
            }
        }
        self.store_gp(dst, SCR0);
    }

    pub(super) fn emit_tagged_is_typeof(&mut self, dst: ValId, val: ValId, tag: u8) {
        self.load_gp(SCR0, val);
        Self::emit_type_test(&mut X64Asm::new(&mut self.buf), tag);
        self.store_gp(dst, SCR0);
    }

    /// Convert a tagged value in SCR0 to a zero or one in SCR0. Match the VM's
    /// inline_typeof_matches for both SSA branches and baseline predicates.
    pub(super) fn emit_type_test(a: &mut X64Asm<'_>, tag: u8) {
        use ibex_bc::spec::*;
        let negate = (tag & TYPEOF_TAG_NEGATE) != 0;
        let base_tag = tag & !TYPEOF_TAG_NEGATE;
        match base_tag {
            TYPEOF_TAG_NUMBER => {
                a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
                a.cmp_rr(SCR0, SCR1);
                a.setcc(if negate { Cc::Ae } else { Cc::B }, SCR0);
            }
            TYPEOF_TAG_UNDEFINED => {
                // Both the empty sentinel and undefined have the same high 16 bits.
                a.mov_ri64(SCR1, VAL_PTAG_MASK);
                a.and_rr(SCR0, SCR1);
                a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED & VAL_PTAG_MASK);
                a.cmp_rr(SCR0, SCR1);
                a.setcc(if negate { Cc::Ne } else { Cc::E }, SCR0);
            }
            TYPEOF_TAG_BOOLEAN => {
                a.mov_ri64(SCR1, !1u64);
                a.and_rr(SCR0, SCR1);
                a.mov_ri64(SCR1, VAL_ETAG_FALSE);
                a.cmp_rr(SCR0, SCR1);
                a.setcc(if negate { Cc::Ne } else { Cc::E }, SCR0);
            }
            TYPEOF_TAG_STRING => {
                a.mov_ri64(SCR1, VAL_PTAG_MASK);
                a.and_rr(SCR0, SCR1);
                a.mov_ri64(SCR1, VAL_PTAG_STRING);
                a.cmp_rr(SCR0, SCR1);
                a.setcc(if negate { Cc::Ne } else { Cc::E }, SCR0);
            }
            TYPEOF_TAG_BIGINT => {
                a.mov_ri64(SCR1, VAL_PTAG_MASK);
                a.and_rr(SCR0, SCR1);
                a.mov_ri64(SCR1, VAL_PTAG_BIGINT);
                a.cmp_rr(SCR0, SCR1);
                a.setcc(if negate { Cc::Ne } else { Cc::E }, SCR0);
            }
            TYPEOF_TAG_SYMBOL => {
                a.mov_ri64(SCR1, ibex_value::value_core::ETAG_MASK);
                a.and_rr(SCR0, SCR1);
                a.mov_ri64(SCR1, ibex_value::value_core::ETAG_SYMBOL);
                a.cmp_rr(SCR0, SCR1);
                a.setcc(if negate { Cc::Ne } else { Cc::E }, SCR0);
            }
            TYPEOF_TAG_FUNCTION | TYPEOF_TAG_OBJECT | TYPEOF_TAG_IS_OBJECT => {
                let yes = a.buf.new_label();
                let no = a.buf.new_label();
                let done = a.buf.new_label();
                let callable = if base_tag == TYPEOF_TAG_OBJECT { no } else { yes };
                let ordinary = if base_tag == TYPEOF_TAG_FUNCTION { no } else { yes };
                a.mov_rr(SCR2, SCR0);
                a.mov_ri64(SCR1, VAL_PTAG_MASK);
                a.and_rr(SCR2, SCR1);
                a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
                a.cmp_rr(SCR2, SCR1);
                if base_tag == TYPEOF_TAG_IS_OBJECT {
                    a.jcc(Cc::E, yes);
                } else {
                    let non_object_tag = a.buf.new_label();
                    a.jcc(Cc::Ne, non_object_tag);
                    a.mov32_rr(SCR2, SCR0);
                    a.mov_rm32(SCR1, R_VM, VM_OFF_FUNCTION_PROTO as i32);
                    a.cmp32_rr(SCR2, SCR1);
                    a.jcc(Cc::E, callable);
                    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
                    a.mov32_rr(SCR3, SCR1);
                    a.and32_ri(SCR3, 0xff);
                    a.cmp32_ri(SCR3, CELL_CLOSURE as i32);
                    a.jcc(Cc::E, callable);
                    a.cmp32_ri(SCR3, CELL_NATIVE_FN as i32);
                    a.jcc(Cc::E, callable);
                    a.cmp32_ri(SCR3, ibex_heap::CellKind::Proxy as i32);
                    a.jcc(Cc::Ne, ordinary);
                    a.test32_ri(SCR1, 0xffff_0000);
                    a.jcc(Cc::Ne, callable);
                    a.jmp(ordinary);
                    a.buf.bind(non_object_tag);
                }
                if base_tag == TYPEOF_TAG_OBJECT {
                    a.mov_ri64(SCR1, VAL_ETAG_NULL);
                    a.cmp_rr(SCR0, SCR1);
                    a.jcc(Cc::E, yes);
                }
                if base_tag != TYPEOF_TAG_FUNCTION {
                    // Host capabilities and internal cells use the VM's object fallback.
                    a.mov_ri64(SCR1, VAL_PTAG_CELL);
                    a.cmp_rr(SCR2, SCR1);
                    a.jcc(Cc::E, yes);
                    a.mov_ri64(SCR1, VAL_ETAG_MASK);
                    a.and_rr(SCR0, SCR1);
                    a.mov_ri64(SCR1, ibex_value::value_core::ETAG_HOST_CAP);
                    a.cmp_rr(SCR0, SCR1);
                    a.jcc(Cc::E, yes);
                }
                a.buf.bind(no);
                a.mov_ri32(SCR0, i32::from(negate));
                a.jmp(done);
                a.buf.bind(yes);
                a.mov_ri32(SCR0, i32::from(!negate));
                a.buf.bind(done);
            }
            _ => a.xor32_rr(SCR0, SCR0),
        }
    }

    // @ref LLP 0032.001#2.1 — guard both inputs before either add can coerce a value.
    pub(super) fn emit_join_strings(
        &mut self,
        dst: ValId,
        x: ValId,
        separator: u8,
        y: ValId,
        deopt: u32,
    ) {
        let miss = self.alloc_deopt_stub(deopt);
        // A nursery refill says nothing about operand types. Keep the specialization.
        let refill = self.alloc_deopt_stub_with_reason(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP);
        let done = self.buf.new_label();
        self.load_gp(SCR0, x);
        self.load_gp(SCR1, y);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_ri64(SCR3, VAL_PTAG_MASK);
        a.mov_ri64(Gpr::Rdi, VAL_PTAG_STRING);
        for (reg, off) in [(SCR0, -8), (SCR1, -16)] {
            a.mov_rr(SCR2, reg);
            a.and_rr(SCR2, SCR3);
            a.cmp_rr(SCR2, Gpr::Rdi);
            a.jcc(Cc::Ne, miss);
            a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT + off, reg);
        }
        Self::short_concat(&mut a, Some(separator), miss, refill, done);
        a.buf.bind(done);
        self.store_gp(dst, SCR0);
    }

    // SCR0 and SCR1 hold primitive strings, also saved at OFF_TMP_OUT - 8 and -16.
    // No miss, allocation helper or safepoint is possible after the nursery bump.
    fn short_concat(
        a: &mut X64Asm<'_>,
        separator: Option<u8>,
        miss: super::Label,
        refill: super::Label,
        done: super::Label,
    ) {
        a.movzx_rm8(SCR2, R_VM, VM_OFF_GC_STRESS as i32);
        a.test32_rr(SCR2, SCR2);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR2, SCR0); // a_off
        a.mov32_rr(SCR3, SCR1); // b_off
        a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR2, 1, 0);
        a.and32_ri(Gpr::Rdi, 0x00FF | C_FLAG_TWO_BYTE);
        a.cmp32_ri(Gpr::Rdi, CELL_STRING_INLINE as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR3, 1, 0);
        a.and32_ri(Gpr::Rdi, 0x00FF | C_FLAG_TWO_BYTE);
        a.cmp32_ri(Gpr::Rdi, CELL_STRING_INLINE as i32);
        a.jcc(Cc::Ne, miss);
        // Without a separator an empty string is the identity.
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4); // la
        a.mov_rm32_sib(SCR1, R_CAGE, SCR3, 1, 4); // lb
        for (len, other) in [(SCR0, -16), (SCR1, -8)] {
            a.test32_rr(len, len);
            if separator.is_some() {
                a.jcc(Cc::E, miss);
            } else {
                let nonempty = a.buf.new_label();
                a.jcc(Cc::Ne, nonempty);
                a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT + other);
                a.jmp(done);
                a.buf.bind(nonempty);
            }
        }
        a.lea_sib(Gpr::Rdi, SCR0, SCR1, 1, i32::from(separator.is_some()));
        a.cmp32_ri(Gpr::Rdi, 32);
        a.jcc(Cc::A, miss);
        // sz = (16 + total + 7) & !7
        a.lea(SCR0, Gpr::Rdi, 23);
        a.and32_ri(SCR0, !7u32);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_PTR as i32); // dst_off
        a.add32_rr(SCR0, SCR1); // new_ptr
        a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_END as i32);
        a.cmp32_rr(SCR0, SCR2);
        a.jcc(Cc::A, refill);
        a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR0);
        // Write StringInlineCell header at `cage + dst_off`:
        // `[0..4]=CELL_STRING_INLINE`, `[4..8]=total`, `[8..12]=0 (hash)`, `[12..16]=total (byte_len)`
        a.lea_sib(SCR2, R_CAGE, SCR1, 1, 0); // dst_ptr = cage + dst_off
        a.mov_ri32(SCR0, CELL_STRING_INLINE as i32);
        a.mov_mr32(SCR2, 0, SCR0);
        a.mov_mr32(SCR2, 4, Gpr::Rdi);
        a.xor32_rr(SCR0, SCR0);
        a.mov_mr32(SCR2, 8, SCR0);
        a.mov_mr32(SCR2, 12, Gpr::Rdi);
        // Save `dst_off` at `[rbp + OFF_TMP_OUT]`
        a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT, SCR1);
        // Copy `a` bytes (`0..la`) from `cage + a_off + 16` -> `dst_ptr + 16`
        a.mov_rm32(SCR3, Gpr::Rbp, OFF_TMP_OUT - 8); // a_off
        a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR3, 1, 4); // la
        a.lea_sib(SCR3, R_CAGE, SCR3, 1, STR_INLINE_OFF_DATA as i32); // src_a
        a.lea(SCR2, SCR2, STR_INLINE_OFF_DATA as i32); // dst_data
        // @ref LLP 0032.001#2.1 — inline strings have 8-byte aligned storage.
        // Copy complete words up to the padded size of the first input.
        // Any padding inside the result is overwritten by the second copy.
        let lbl_cpa = a.buf.new_label();
        a.xor32_rr(SCR0, SCR0);
        a.buf.bind(lbl_cpa);
        a.mov_rm64_sib(SCR1, SCR3, SCR0, 1, 0);
        a.mov_mr64_sib(SCR2, SCR0, 1, 0, SCR1);
        a.add_ri32(SCR0, 8);
        a.cmp32_rr(SCR0, Gpr::Rdi);
        a.jcc(Cc::B, lbl_cpa);
        // Advance `dst_data += la`, copy `b` bytes (`0..lb`)
        a.add_rr(SCR2, Gpr::Rdi);
        if let Some(byte) = separator {
            a.buf.emit_bytes(&[0xC6, 0x02, byte]); // mov byte ptr [rdx], imm8
            a.add_ri32(SCR2, 1);
        }
        a.mov_rm32(SCR3, Gpr::Rbp, OFF_TMP_OUT - 16); // b_off
        a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR3, 1, 4); // lb
        a.lea_sib(SCR3, R_CAGE, SCR3, 1, STR_INLINE_OFF_DATA as i32);
        // The second destination may be unaligned. Copy the leading
        // four bytes, then overlapping words from the end, staying
        // strictly inside the payload. Handle 1..3 bytes separately.
        let tiny = a.buf.new_label();
        let copied = a.buf.new_label();
        let words = a.buf.new_label();
        a.cmp32_ri(Gpr::Rdi, 4);
        a.jcc(Cc::B, tiny);
        a.mov_rm32(SCR1, SCR3, 0);
        a.mov_mr32(SCR2, 0, SCR1);
        a.sub_ri32(Gpr::Rdi, 4);
        a.jcc(Cc::E, copied);
        a.buf.bind(words);
        a.mov_rm32_sib(SCR1, SCR3, Gpr::Rdi, 1, 0);
        a.mov_mr32_sib(SCR2, Gpr::Rdi, 1, 0, SCR1);
        a.sub_ri32(Gpr::Rdi, 4);
        a.jcc(Cc::A, words);
        a.jmp(copied);
        a.buf.bind(tiny);
        a.xor32_rr(SCR0, SCR0);
        a.movzx_rm8(SCR1, SCR3, 0);
        // mov [rdx + rax], r11b
        a.buf.emit_bytes(&[0x44, 0x88, 0x1C, 0x02]);
        a.cmp32_ri(Gpr::Rdi, 1);
        a.jcc(Cc::E, copied);
        a.movzx_rm16_sib(SCR1, SCR3, Gpr::Rdi, 1, -2);
        a.mov_mr16_sib(SCR2, Gpr::Rdi, 1, -2, SCR1);
        a.buf.bind(copied);
        a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        a.mov_ri64(SCR1, VAL_PTAG_STRING);
        a.or_rr(SCR0, SCR1);
        a.jmp(done);
    }

    pub(super) fn emit_tagged_add(&mut self, dst: ValId, va: ValId, vb: ValId, deopt: u32) {
        let lbl_slow = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        self.load_gp(SCR0, va);
        self.load_gp(SCR1, vb);
        if self.buf.chain_lookups && suffix::eligible(self, va, vb) {
            suffix::emit(self, lbl_slow, lbl_done);
        } else {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_ri64(SCR2, VAL_FIRST_TAG_BITS);
            a.cmp_rr(SCR0, SCR2);
            a.jcc(Cc::Ae, lbl_slow);
            a.cmp_rr(SCR1, SCR2);
            a.jcc(Cc::Ae, lbl_slow);
            a.movq_xmm_gpr(F_SCR0, SCR0);
            a.movq_xmm_gpr(F_SCR1, SCR1);
            a.addsd(F_SCR0, F_SCR1);
            a.movq_gpr_xmm(SCR0, F_SCR0);
            a.cmp_rr(SCR0, SCR2);
            a.jcc(Cc::B, lbl_done);
            a.mov_ri64(SCR0, VAL_CANONICAL_NAN);
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_slow);
        let lbl_try_c_str = self.buf.new_label();
        let lbl_really_slow = self.buf.new_label();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 8, SCR0);  // save a
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 16, SCR1); // save b
            // Check BOTH operands are `PTAG_STRING` & `!gc_stress`
            a.mov_ri64(SCR3, VAL_PTAG_MASK);
            a.mov_rr(SCR2, SCR0);
            a.and_rr(SCR2, SCR3);
            a.mov_ri64(Gpr::Rdi, VAL_PTAG_STRING);
            a.cmp_rr(SCR2, Gpr::Rdi);
            let lbl_check_b_str = a.buf.new_label();
            a.jcc(Cc::Ne, lbl_check_b_str);
            a.mov_rr(SCR2, SCR1);
            a.and_rr(SCR2, SCR3);
            a.cmp_rr(SCR2, Gpr::Rdi);
            a.jcc(Cc::Ne, lbl_try_c_str); // a is string, b is non-string -> C `try_add_str_fast`
            Self::short_concat(&mut a, None, lbl_try_c_str, lbl_try_c_str, lbl_done);

            a.buf.bind(lbl_check_b_str);
            a.mov_rr(SCR2, SCR1);
            a.and_rr(SCR2, SCR3);
            a.cmp_rr(SCR2, Gpr::Rdi);
            a.jcc(Cc::Ne, lbl_really_slow);
            a.buf.bind(lbl_try_c_str);
        }
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rr(Gpr::Rdi, R_VM);
            a.mov_rr(Gpr::Rsi, R_CAGE);
            a.mov_rm64(Gpr::Rdx, Gpr::Rbp, OFF_TMP_OUT - 8);
            a.mov_rm64(Gpr::Rcx, Gpr::Rbp, OFF_TMP_OUT - 16);
            a.lea(Gpr::R8, Gpr::Rbp, OFF_TMP_OUT);
        }
        self.emit_call_helper(JitHelperId::TryAddStrFast);
        self.emit_restore_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(Gpr::Rax, Gpr::Rax);
            a.jcc(Cc::E, lbl_really_slow);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
            a.jmp(lbl_done);
        }
        self.buf.bind(lbl_really_slow);
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.mov_rm64(Gpr::Rdx, Gpr::Rbp, OFF_TMP_OUT - 16);
            a.mov_rm64(Gpr::Rsi, Gpr::Rbp, OFF_TMP_OUT - 8);
            a.mov_rr(Gpr::Rdi, R_VM);
        }
        self.emit_call_helper(JitHelperId::SlowAdd);
        self.emit_restore_alloc_caller_gprs();
        self.emit_check_vm_status_after_helper(deopt, Some(lbl_done));
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
        self.store_gp(dst, SCR0);
    }
}
