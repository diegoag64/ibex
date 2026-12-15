//! @ref LLP 0032.002#2.1 — keep the argument buffer and caller saves
//! common to the ordinary constructor and the paid parent entry.
use super::*;

impl X64Emitter<'_> {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::arch) fn emit_construct(
        &mut self,
        dst: ValId,
        callee: ValId,
        args: &[ValId],
        dst_bc_reg: u8,
        bc_pc: u32,
        post_pc: u32,
        deopt: u32,
    ) {
        let lbl_ok = self.buf.new_label();
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        self.emit_pair(dst, callee, args, lbl_ok);
        self.load_gp(SCR0, callee);
        X64Asm::new(&mut self.buf).mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
        let arg_buf_bytes = (((args.len().max(1) * 8) + 15) & !15) as i32;
        let (gp, fp) = self.lir.caller_mask(dst);
        self.emit_save_caller_regs(gp, fp);
        X64Asm::new(&mut self.buf).sub_ri32(Gpr::Rsp, arg_buf_bytes);
        for (ai, &av) in args.iter().enumerate() {
            self.load_gp(SCR0, av);
            X64Asm::new(&mut self.buf).mov_mr64(Gpr::Rsp, (ai as i32) * 8, SCR0);
        }
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        let paid = self.paid_parent(args.len(), dst_bc_reg, bc_pc, post_pc, arg_buf_bytes);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rr(SCR1, Gpr::Rsp);
            if let Some(slot) = a.buf.parent_slot {
                a.lea(SCR0, Gpr::Rbp, slot);
                a.push(SCR0);
                a.push(SCR0); // alignment, then argument eleven
            }
            a.lea(SCR0, Gpr::Rbp, OFF_TMP_OUT);
            a.push(SCR0); // out_ret
            a.mov_ri64(SCR0, dst_bc_reg as u64);
            a.push(SCR0); // dst
            a.mov_ri64(SCR0, args.len() as u64);
            a.push(SCR0); // argc
            a.push(SCR1); // args
            a.mov_rr(Gpr::Rdi, R_VM);
            a.mov_rr(Gpr::Rsi, R_FP);
            a.mov_rm64(Gpr::Rdx, Gpr::Rbp, OFF_FM_PTR);
            a.mov_ri32(Gpr::Rcx, bc_pc as i32);
            a.mov_ri32(Gpr::R8, post_pc as i32);
            a.mov_rm64(Gpr::R9, Gpr::Rbp, OFF_TMP_OUT);
        }
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        let extra = self.parent_construct();
        #[cfg(not(all(unix, feature = "jit", target_arch = "x86_64")))]
        let extra = {
            self.emit_call_helper(JitHelperId::CompactConstruct);
            0
        };
        X64Asm::new(&mut self.buf).add_ri32(Gpr::Rsp, 32 + arg_buf_bytes + extra);
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        if let Some(done) = paid {
            self.buf.bind(done);
        }
        self.emit_restore_caller_regs(gp, fp);
        let lbl_non_ok = self.buf.new_label();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(Gpr::Rax, Gpr::Rax);
            a.jcc(Cc::Ne, lbl_non_ok);
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_non_ok);
        self.emit_construct_budget_exit(deopt, dst_bc_reg);
        if self.hir.has_exc_handlers {
            let tlbl = self.alloc_throw_stub(deopt);
            let mut a = X64Asm::new(&mut self.buf);
            a.cmp32_ri(Gpr::Rax, STATUS_THROW);
            a.jcc(Cc::E, tlbl);
        }
        self.emit_epilogue_return_eax();
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_ok);
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        let wrapped = self.join_wrap_pair(dst);
        X64Asm::new(&mut self.buf).mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        self.store_gp(dst, SCR0);
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        if self.lir.predicate.is_some() {
            self.scan_lookup(dst, wrapped);
        }
    }
}
