//! @ref LLP 0032.002#2.1 — keep the caller compiled across a compact call.
use super::*;

// @ref LLP 0032.002#2.2 — AOT_SITE_* in dispatch_abi.h reads these four fields.
fn compact_site(pc: u32, post_pc: u32, dst: u8, argc: usize) -> Option<u64> {
    let len = u8::try_from(post_pc.checked_sub(pc)?).ok()?;
    let argc = u16::try_from(argc).ok()?;
    if len == 0 {
        return None;
    }
    Some(u64::from(pc) | (u64::from(len) << 32) | (u64::from(dst) << 40) | (u64::from(argc) << 48))
}

impl Arm64Emitter<'_> {
    pub(super) fn guest_call(&mut self, inst: &crate::hir::HirInst, deopt: u32) {
        // @ref LLP 0032.001#2.2 — calling out of an admitted loop is independent of its guards.
        let miss = if matches!(inst.op, HirOp::Call { .. })
            && (self.cold_calls || self.indexed_calls || self.iterators && iteration::calls())
        {
            self.exit_stub(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP)
        } else {
            self.alloc_deopt_stub(deopt)
        };
        if !self.compact_call(inst, miss) {
            Arm64Asm::new(&mut self.buf).b(miss);
        }
    }

    // @ref LLP 0032.002#2.4 — a failed cache probe must precede any user hook.
    pub(super) fn instance_of(&mut self, dst: ValId, lhs: ValId, rhs: ValId, deopt: u32) {
        let miss = self.exit_stub(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP);
        self.load_gp(2, lhs);
        self.load_gp(3, rhs);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_x(0, X_VM);
        a.mov_x(1, X_CAGE);
        a.add_x_imm(4, X_SP, 0);
        self.emit_call_helper(JitHelperId::TryInstanceof);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cbz_w(0, miss);
        a.ldr_w(0, X_SP, 0);
        self.store_gp(dst, 0);
        #[cfg(test)]
        TYPE_TEST.set(true);
    }

    // @ref LLP 0032.002#2.4 — the validation arm of a factory may need a literal.
    // Materializing a module string can collect or fail with an out-of-memory status.
    pub(super) fn load_string(&mut self, dst: ValId, sid: u32) {
        let mut a = Arm64Asm::new(&mut self.buf);
        let slow = a.buf.new_label();
        let done = a.buf.new_label();
        a.ldr_x(X_SCR1, X_VM, VM_OFF_MOD_STRINGS as u32);
        a.mov_imm64(X_SCR0, u64::from(sid) * 4);
        a.add_x(X_SCR1, X_SCR1, X_SCR0);
        a.ldr_w(0, X_SCR1, 0);
        a.cbz_w(0, slow);
        a.mov_imm64(X_SCR1, VAL_PTAG_STRING);
        a.orr_x(0, 0, X_SCR1);
        a.buf.bind(done);
        self.store_gp(dst, 0);
        self.buf.set_section(Section::Far);
        self.buf.bind(slow);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.str_x(X_FP, X_VM, VM_OFF_FP as u32);
        a.mov_x(0, X_VM);
        a.mov_imm64(1, u64::from(sid));
        self.emit_call_helper(JitHelperId::SlowLoadStr);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.ldr_w(X_SCR1, X_VM, VM_OFF_STATUS as u32);
        a.cbz_w(X_SCR1, done);
        a.mov_w(0, X_SCR1);
        self.emit_epilogue_return_w0();
        self.buf.set_section(Section::Hot);
    }

    fn compact_call(&mut self, inst: &crate::hir::HirInst, miss: Label) -> bool {
        let iterator_call = self.iterators && iteration::calls() && matches!(inst.op, HirOp::Call { .. });
        if (self.hir.has_exc_handlers && !iterator_call) || std::env::var_os("IBEX_JIT_NO_ARM_CALL").is_some() {
            return false;
        }
        let (this_val, args, dst_bc_reg, bc_pc, post_pc, deopt) = match &inst.op {
            HirOp::Call {
                callee,
                this_val,
                args,
                dst_bc_reg,
                bc_pc,
                post_pc,
                deopt,
            } if (self.cold_calls && args.len() <= 5 || self.indexed_calls && args.len() <= 6
                || iterator_call && args.len() <= 8)
                && *bc_pc == self.hir.deopts[*deopt as usize].bc_pc => {
                self.load_gp(5, *callee);
                (Some(*this_val), args, *dst_bc_reg, *bc_pc, *post_pc, *deopt)
            }
            HirOp::Construct {
                callee,
                args,
                dst_bc_reg,
                bc_pc,
                post_pc,
                deopt,
            } if args.len() <= 5 && *bc_pc == self.hir.deopts[*deopt as usize].bc_pc => {
                self.load_gp(5, *callee);
                #[cfg(test)]
                CONSTRUCT_ARITIES.set(CONSTRUCT_ARITIES.get() | (1 << args.len()));
                (None, args, *dst_bc_reg, *bc_pc, *post_pc, *deopt)
            }
            // @ref LLP 0032.002#2.1 — only a data hit can proceed. A getter
            // or replacement must still see the original receiver at the call PC.
            HirOp::CallProp {
                obj,
                atom,
                ic,
                args,
                dst_bc_reg,
                bc_pc,
                post_pc,
                deopt,
            } if args.len() <= 2 && *bc_pc == self.hir.deopts[*deopt as usize].bc_pc => {
                self.probe_field(*obj, *atom, *ic, miss);
                Arm64Asm::new(&mut self.buf).ldr_x(5, X_SP, 0);
                #[cfg(test)]
                METHOD_ARITIES.set(METHOD_ARITIES.get() | (1 << args.len()));
                (Some(*obj), args, *dst_bc_reg, *bc_pc, *post_pc, *deopt)
            }
            _ => return false,
        };
        let site = if cfg!(target_os = "macos") && this_val.is_some() {
            let Some(site) = compact_site(bc_pc, post_pc, dst_bc_reg, args.len()) else {
                return false;
            };
            Some(site)
        } else {
            None
        };
        // Only a same-module closure uses the ordinary guest-frame helper.
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cmp_pointer_tag(5, X_SCR2, VAL_PTAG_OBJECT);
        a.b_cond(ArmCond::Ne, miss);
        a.add_x_uxtw(X_SCR2, X_CAGE, 5);
        a.ldrb_w(X_SCR1, X_SCR2, 0);
        a.cmp_w_imm(X_SCR1, u32::from(CELL_CLOSURE));
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(X_SCR1, X_SCR2, CL_OFF_MOD_ID as u32);
        a.ldr_w(X_SCR0, X_VM, VM_OFF_CUR_MODULE_ID as u32);
        a.cmp_w(X_SCR0, X_SCR1);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(X_SCR1, X_VM, VM_OFF_JIT_DEPTH as u32);
        a.cmp_w_imm(X_SCR1, C_AOT_MAX_DEPTH);
        a.b_cond(ArmCond::Cs, miss);
        // Load every operand while SP still points at this frame's spills.
        if let Some(receiver) = this_val {
            self.load_gp(6, receiver);
            #[cfg(test)]
            CALL_ARITIES.set(CALL_ARITIES.get() | (1 << args.len()));
        }
        // Preserve x5 (callee), x6 (receiver), and x7 (argv). x8–x10
        // are free until the arguments are copied below the old SP.
        const ARGS: [u32; 8] = [0, 1, 2, 3, 4, 8, 9, 10];
        for (&reg, &arg) in ARGS.iter().zip(args) {
            self.load_gp(reg, arg);
        }
        let mut a = Arm64Asm::new(&mut self.buf);
        // Stack arguments occupy [0,24), followed by an 8-byte output
        // and tagged arguments. Round up to preserve 16-byte alignment.
        let space = 32 + 16 * (args.len() as u32).div_ceil(2);
        a.sub_x_imm(X_SP, X_SP, space);
        let argv = if this_val.is_some() { 7 } else { 6 };
        a.add_x_imm(argv, X_SP, 32);
        for (i, &reg) in ARGS[..args.len()].iter().enumerate() {
            a.str_x(reg, argv, (i as u32) * 8);
        }
        a.mov_x(0, X_VM);
        a.mov_x(1, X_FP);
        a.ldr_x(2, X_VM, VM_OFF_FUNCS as u32);
        a.mov_imm64(
            X_SCR0,
            u64::from(self.hir.fn_id) * SIZE_FUNC_EXEC_META as u64,
        );
        a.add_x(2, 2, X_SCR0);
        if let Some(site) = site {
            // X3 carries the call site and X4 the result pointer. X5–X7 stay live.
            a.mov_imm64(3, site);
            a.add_x_imm(4, X_SP, 24);
            self.emit_call_helper(JitHelperId::CompactCallNoleaf);
        } else {
            a.mov_imm64(3, u64::from(bc_pc));
            a.mov_imm64(4, u64::from(post_pc));
            if this_val.is_some() {
                // Darwin packs stack arguments at their natural alignment.
                let stride = if cfg!(target_vendor = "apple") { 4 } else { 8 };
                a.mov_imm64(X_SCR0, args.len() as u64);
                a.str_w(X_SCR0, X_SP, 0);
                a.mov_imm64(X_SCR0, u64::from(dst_bc_reg));
                a.str_w(X_SCR0, X_SP, stride);
                a.add_x_imm(X_SCR0, X_SP, 24);
                a.str_x(X_SCR0, X_SP, 2 * stride);
                self.emit_call_helper(JitHelperId::CompactCallNoleaf);
            } else {
                // @ref LLP 0029#3.2 — constructors create their own receiver.
                // X6 and X7 hold argv and argc. Both ABIs align the output pointer at SP+8.
                a.mov_imm64(7, args.len() as u64);
                a.mov_imm64(X_SCR0, u64::from(dst_bc_reg));
                a.str_w(X_SCR0, X_SP, 0);
                a.add_x_imm(X_SCR0, X_SP, 24);
                a.str_x(X_SCR0, X_SP, 8);
                self.emit_call_helper(JitHelperId::CompactConstruct);
            }
        }
        let mut a = Arm64Asm::new(&mut self.buf);
        let failed = a.buf.new_label();
        a.cbnz_w(0, failed);
        a.ldr_x(X_SCR2, X_SP, 24);
        a.add_x_imm(X_SP, X_SP, space);
        self.store_gp(inst.val, X_SCR2);
        self.buf.set_section(Section::Far);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.buf.bind(failed);
        a.add_x_imm(X_SP, X_SP, space);
        let other = a.buf.new_label();
        let map = &self.hir.deopts[deopt as usize].reg_map;
        if self.hir.has_exc_handlers {
            // @ref LLP 0032.002#2.1 — the call already ran. A handler can
            // read the old destination, including after a collection in the child.
            let check_pause = a.buf.new_label();
            a.cmp_w_imm(0, STATUS_THROW as u32);
            a.b_cond(ArmCond::Ne, check_pause);
            self.restore_registers(map, None);
            let mut a = Arm64Asm::new(&mut self.buf);
            if self.lir.num_root_slots > 0 {
                a.str_x(X_ROOTS, X_VM, VM_OFF_JIT_ROOT_SP as u32);
            }
            a.mov_x(0, X_VM);
            a.mov_x(1, X_FP);
            a.mov_imm64(2, u64::from(bc_pc));
            a.mov_x(3, X_OUT);
            self.emit_call_helper(JitHelperId::ThrowToInterp);
            let mut a = Arm64Asm::new(&mut self.buf);
            a.b(other);
            a.buf.bind(check_pause);
        }
        // @ref LLP 0032.001#2.2 — a paused child owns the destination
        // and suspended frame pointers. Restore only its caller's live map.
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cmp_w_imm(0, STATUS_BUDGET as u32);
        a.b_cond(ArmCond::Ne, other);
        self.restore_registers(map, Some(dst_bc_reg));
        self.buf.bind(other);
        self.emit_epilogue_return_w0();
        self.buf.set_section(Section::Hot);
        true
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static TYPE_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static CONSTRUCT_ARITIES: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    pub(super) static METHOD_ARITIES: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    pub(super) static CALL_ARITIES: std::cell::Cell<u16> = const { std::cell::Cell::new(0) };
}

#[test]
fn compact_site_keeps_high_pc_bits_and_rejects_truncation() {
    assert_eq!(
        compact_site(0xfedc_ba00, 0xfedc_baff, 0x9a, 8),
        Some(0x0008_9aff_fedc_ba00)
    );
    assert_eq!(compact_site(1, 2, 0, 0), Some(0x1_0000_0001));
    for next in [0, 1, 257] {
        assert_eq!(compact_site(1, next, 0, 0), None);
    }
    assert_eq!(compact_site(1, 2, 0, 65536), None);
}
