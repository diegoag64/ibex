//! Embedded RIP-relative exit side-table builder & shared exit trampoline emitter for x86-64
//! (`LLP 0032.001` §2.2), shared identically across Arm A (`.o`) and Arm B (`--features jit`).
//!
//! Replaces hundreds of kilobytes of open-coded per-PC register-materialization stubs (`deopt`,
//! `LocalBudgetPause`, `CalleeBudgetPause`, `Throw`) with:
//! - One 12-byte stub per referenced exit (`lea rdx, [rip + entry]; jmp lbl_shared_exit`),
//! - One ~160-byte shared exit trampoline per function capturing `JitRegSnapshot` (`ALLOC_GP` +
//!   `ALLOC_FP = xmm0..xmm13` + `rbp` + `r15`), calling `ibex_jit_handle_exit`, and tearing down
//!   the frame uniformly via `lea rsp, [rbp - 40]; pop r15..rbx; pop rbp; ret`,
//! - One compact read-only `JitExitHeader` + `[JitExitReg]` + `[JitExitVobj]` + `[u64]` record
//!   appended at the end of `Section::Far` (position-independent, zero external table management!).

use crate::arch::x86_64::{ALLOC_FP, ALLOC_GP, OFF_OUT_RET, R_FP, R_ROOTS, R_VM, X64Emitter};
use crate::arch::x86_64_enc::{Gpr, X64Asm};
use crate::arch::{Label, Section};
use crate::hir::{HirFunction, HirOp, Repr, ValId};
use crate::lir::{LirFunction, Loc};
use ibex_vm::jit_exit::{
    JIT_EXIT_CALLEE_BUDGET, JIT_EXIT_DEOPT, JIT_EXIT_LOCAL_BUDGET, JIT_EXIT_THROW,
    JIT_LOC_CONST_U64, JIT_LOC_FP_REG, JIT_LOC_FP_STACK, JIT_LOC_GP_REG, JIT_LOC_INT_STACK,
    JIT_LOC_REMAT_UPVAL, JIT_LOC_ROOT_SLOT, JIT_LOC_UNDEFINED, JIT_REPR_BOOL, JIT_REPR_F64,
    JIT_REPR_I32, JIT_REPR_TAGGED, JitExitHeader, JitExitReg, JitExitVobj, JitExitVobjSlot,
    JitRegSnapshot,
};
use ibex_vm::jit_rt::JitHelperId;

/// Descriptor for one referenced cold exit site in a compiled function.
#[derive(Clone, Debug)]
pub(crate) struct ExitSiteSpec {
    pub stub_lbl: Label,
    pub bc_pc: u32,
    pub kind: u8,
    pub reason: u8,
    pub skip_dst_reg: u8,
    pub reg_map: Vec<(u8, ValId)>,
}

/// Encode `(ValId, LirFunction)` into `(loc_kind, repr, idx)`, appending 64-bit constants to `consts`.
fn encode_val_loc(
    hir: &HirFunction,
    lir: &LirFunction,
    val_id: ValId,
    consts: &mut Vec<u64>,
) -> (u8, u8, u16) {
    let inst = hir.inst(val_id);
    let repr = match inst.ty.repr {
        Repr::Tagged => JIT_REPR_TAGGED,
        Repr::F64 => JIT_REPR_F64,
        Repr::I32 => JIT_REPR_I32,
        Repr::Bool => JIT_REPR_BOOL,
        Repr::Void | Repr::RawPtr => JIT_REPR_TAGGED,
    };
    let push_const = |consts: &mut Vec<u64>, bits: u64| -> (u8, u8, u16) {
        if let Some(pos) = consts.iter().position(|&c| c == bits)
            && pos <= u16::MAX as usize
        {
            return (JIT_LOC_CONST_U64, JIT_REPR_TAGGED, pos as u16);
        }
        let idx = consts.len() as u16;
        consts.push(bits);
        (JIT_LOC_CONST_U64, JIT_REPR_TAGGED, idx)
    };
    match lir.val_loc[val_id.0 as usize] {
        Loc::GpReg(r) => (JIT_LOC_GP_REG, repr, r as u16),
        Loc::FpReg(r) => (JIT_LOC_FP_REG, repr, r as u16),
        Loc::IntStack(s) => (JIT_LOC_INT_STACK, repr, s),
        Loc::FpStack(s) => (JIT_LOC_FP_STACK, repr, lir.num_int_stack + s),
        Loc::RootSlot(s) => (JIT_LOC_ROOT_SLOT, JIT_REPR_TAGGED, s),
        Loc::RematUpval(uv) => (JIT_LOC_REMAT_UPVAL, JIT_REPR_TAGGED, uv as u16),
        Loc::None => match inst.op {
            HirOp::ConstTagged(bits) => push_const(consts, bits),
            HirOp::ConstF64(bits) => {
                let canon = if bits >= crate::abi::VAL_FIRST_TAG_BITS {
                    crate::abi::VAL_CANONICAL_NAN
                } else {
                    bits
                };
                push_const(consts, canon)
            }
            HirOp::ConstI32(n) => push_const(consts, (n as f64).to_bits()),
            HirOp::ConstBool(b) => push_const(
                consts,
                if b {
                    crate::abi::VAL_ETAG_TRUE
                } else {
                    crate::abi::VAL_ETAG_FALSE
                },
            ),
            _ => (JIT_LOC_UNDEFINED, JIT_REPR_TAGGED, 0),
        },
    }
}

/// Serialize one `ExitSiteSpec` into read-only trailing bytes of `Section::Far`.
fn emit_exit_entry_bytes(
    buf: &mut crate::arch::CodeBuf,
    hir: &HirFunction,
    lir: &LirFunction,
    spec: &ExitSiteSpec,
    spill_base_off: i16,
) {
    // Align entry header to 8 bytes so `const_pool` alignment is exact.
    while (buf.cur_buf().len() & 7) != 0 {
        buf.emit_u8(0);
    }
    let mut regs: Vec<JitExitReg> = Vec::new();
    let mut vobjs: Vec<JitExitVobj> = Vec::new();
    let mut vslots: Vec<JitExitVobjSlot> = Vec::new();
    let mut consts: Vec<u64> = Vec::new();

    for &(bc_reg, val_id) in &spec.reg_map {
        if spec.kind == JIT_EXIT_CALLEE_BUDGET && bc_reg == spec.skip_dst_reg {
            continue;
        }
        if let HirOp::VirtualObj { tid, ref slot_vals } = hir.inst(val_id).op {
            let slot_start = vslots.len() as u16;
            for &(slot, sval) in slot_vals {
                let (loc_kind, repr, idx) = encode_val_loc(hir, lir, sval, &mut consts);
                vslots.push(JitExitVobjSlot {
                    slot,
                    loc_kind,
                    repr,
                    idx,
                    pad: 0,
                });
            }
            vobjs.push(JitExitVobj {
                bc_reg,
                pad: 0,
                tid,
                slot_start,
                slot_len: slot_vals.len() as u16,
            });
        } else {
            let (loc_kind, repr, idx) = encode_val_loc(hir, lir, val_id, &mut consts);
            regs.push(JitExitReg {
                bc_reg,
                loc_kind,
                repr,
                pad: 0,
                idx,
                pad2: 0,
            });
        }
    }

    let raw_payload = core::mem::size_of::<JitExitHeader>()
        + regs.len() * core::mem::size_of::<JitExitReg>()
        + vobjs.len() * core::mem::size_of::<JitExitVobj>()
        + vslots.len() * core::mem::size_of::<JitExitVobjSlot>();
    let const_off = (raw_payload + 7) & !7;

    let hdr = JitExitHeader {
        bc_pc: spec.bc_pc,
        kind: spec.kind,
        reason: spec.reason,
        skip_dst_reg: spec.skip_dst_reg,
        pad: 0,
        spill_base_off,
        num_root_slots: lir.num_root_slots,
        reg_len: regs.len() as u16,
        vobj_len: vobjs.len() as u16,
        const_off: const_off as u32,
    };

    unsafe fn push_pod<T: Copy>(buf: &mut crate::arch::CodeBuf, v: &T) {
        let bytes = unsafe {
            core::slice::from_raw_parts(v as *const T as *const u8, core::mem::size_of::<T>())
        };
        buf.emit_bytes(bytes);
    }

    unsafe {
        push_pod(buf, &hdr);
        for r in &regs {
            push_pod(buf, r);
        }
        for vo in &vobjs {
            push_pod(buf, vo);
        }
        for vs in &vslots {
            push_pod(buf, vs);
        }
    }
    for _ in raw_payload..const_off {
        buf.emit_u8(0);
    }
    for &c in &consts {
        buf.emit_u64(c);
    }
}

impl<'a> X64Emitter<'a> {
    /// Emit all compact RIP-relative cold exits + ONE shared function exit trampoline + trailing
    /// read-only exit metadata table (`LLP 0032.001` §2.2).
    pub(super) fn emit_compact_exit_table(&mut self) {
        if self.exit_sites.is_empty() && self.prologue_overflow_lbl.is_none() {
            return;
        }
        self.buf.set_section(Section::Far);

        // 1. Prologue root-stack-exhausted direct bypass (`bc_pc = hir.entry_bc_pc`, zero register
        //    materialization, never touches `jit_root_sp` because prologue jumped BEFORE bumping it!).
        if let Some(ov_lbl) = self.prologue_overflow_lbl {
            let entry_pc = self.hir.entry_bc_pc;
            self.buf.bind(ov_lbl);
            {
                let mut a = X64Asm::new(&mut self.buf);
                a.mov_rr(Gpr::Rdi, R_VM);
                a.mov_rr(Gpr::Rsi, R_FP);
                a.mov_ri32(Gpr::Rdx, entry_pc as i32);
                a.mov_rm64(Gpr::Rcx, Gpr::Rbp, OFF_OUT_RET);
                a.mov_rm64(Gpr::R11, R_VM, crate::abi::VM_OFF_JIT_HELPERS as i32);
                a.mov_rm64(
                    Gpr::R11,
                    Gpr::R11,
                    ((JitHelperId::DeoptToInterp as usize) * 8) as i32,
                );
                a.call_r(Gpr::R11);
                a.lea(Gpr::Rsp, Gpr::Rbp, -40);
                a.pop(Gpr::R15);
                a.pop(Gpr::R14);
                a.pop(Gpr::R13);
                a.pop(Gpr::R12);
                a.pop(Gpr::Rbx);
                a.pop(Gpr::Rbp);
                a.ret();
            }
        }

        if self.exit_sites.is_empty() {
            return;
        }

        // 2. Shared exit trampoline (emitted ONCE per function, ~150 B):
        //    Input: `rdx` (`Gpr::Rdx`) = pointer to `JitExitHeader`!
        //    Captures `JitRegSnapshot` on 16B-aligned stack, calls `ibex_jit_handle_exit`,
        //    and tears down frame uniformly via `lea rsp, [rbp - 40]`.
        let lbl_shared_exit = self.buf.new_label();
        self.buf.bind(lbl_shared_exit);
        {
            let snap_sz = core::mem::size_of::<JitRegSnapshot>() as i32; // 21 * 8 = 168
            // Entry rsp is 16B-aligned; sub 176 (`176 % 16 == 0`) keeps SysV call alignment!
            let alloc_sz = (snap_sz + 15) & !15;
            let mut a = X64Asm::new(&mut self.buf);
            a.sub_ri32(Gpr::Rsp, alloc_sz);
            // Save `ALLOC_GP` = [rbx, r8, r9, r10, rcx] into `snap.gp[0..5]`
            for (i, &gr) in ALLOC_GP.iter().enumerate() {
                a.mov_mr64(Gpr::Rsp, (i as i32) * 8, gr);
            }
            // Save `ALLOC_FP` = [xmm0..xmm13] into `snap.fp[0..14]`
            for (i, &xr) in ALLOC_FP.iter().enumerate() {
                a.movsd_mr(Gpr::Rsp, (5 + i as i32) * 8, xr);
            }
            // Save `rbp` and `r15` (`roots_base`)
            a.mov_mr64(Gpr::Rsp, 19 * 8, Gpr::Rbp);
            a.mov_mr64(Gpr::Rsp, 20 * 8, R_ROOTS);

            // Call `ibex_jit_handle_exit(vm[rdi], fp[rsi], entry[rdx], &snap[rcx], out_ret[r8])`
            a.mov_rr(Gpr::Rdi, R_VM);
            a.mov_rr(Gpr::Rsi, R_FP);
            // `Gpr::Rdx` ALREADY holds `entry_ptr`!
            a.mov_rr(Gpr::Rcx, Gpr::Rsp);
            a.mov_rm64(Gpr::R8, Gpr::Rbp, OFF_OUT_RET);
            a.mov_rm64(Gpr::R11, R_VM, crate::abi::VM_OFF_JIT_HELPERS as i32);
            a.mov_rm64(
                Gpr::R11,
                Gpr::R11,
                ((JitHelperId::HandleExit as usize) * 8) as i32,
            );
            a.call_r(Gpr::R11);

            // Uniform frame teardown independent of `frame_bytes` (`x86_64.rs:238-246`)!
            a.lea(Gpr::Rsp, Gpr::Rbp, -40);
            a.pop(Gpr::R15);
            a.pop(Gpr::R14);
            a.pop(Gpr::R13);
            a.pop(Gpr::R12);
            a.pop(Gpr::Rbx);
            a.pop(Gpr::Rbp);
            a.ret();
        }

        // 3. Emit 12-byte trampoline per referenced exit site: `lea rdx, [rip + entry]; jmp lbl_shared_exit`.
        let sites = core::mem::take(&mut self.exit_sites);
        let mut entry_lbls = Vec::with_capacity(sites.len());
        for site in &sites {
            let elbl = self.buf.new_label();
            entry_lbls.push(elbl);
            self.buf.bind(site.stub_lbl);
            let mut a = X64Asm::new(&mut self.buf);
            a.lea_rip_label(Gpr::Rdx, elbl);
            a.jmp(lbl_shared_exit);
        }

        // 4. Append read-only `JitExitHeader` + payload records at the end of `Section::Far`!
        let spill_base_off = self.spill_base_off as i16;
        for (site, elbl) in sites.iter().zip(entry_lbls) {
            while (self.buf.cur_buf().len() & 7) != 0 {
                self.buf.emit_u8(0);
            }
            self.buf.bind(elbl);
            emit_exit_entry_bytes(&mut self.buf, self.hir, self.lir, site, spill_base_off);
        }
    }

    pub(super) fn alloc_exit_site(
        &mut self,
        bc_pc: u32,
        kind: u8,
        reason: u8,
        skip_dst_reg: u8,
        reg_map: Vec<(u8, ValId)>,
    ) -> Label {
        let lbl = self.buf.new_label();
        self.exit_sites.push(ExitSiteSpec {
            stub_lbl: lbl,
            bc_pc,
            kind,
            reason,
            skip_dst_reg,
            reg_map,
        });
        lbl
    }

    pub(super) fn alloc_callee_budget_stub(&mut self, deopt_id: u32, skip_dst_reg: u8) -> Label {
        let d = &self.hir.deopts[deopt_id as usize];
        self.alloc_exit_site(
            d.bc_pc,
            JIT_EXIT_CALLEE_BUDGET,
            ibex_vm::jit_exit::JIT_EXIT_REASON_FUEL,
            skip_dst_reg,
            d.reg_map.clone(),
        )
    }

    // @ref LLP 0032.001#2.2 — a destination may overlap a constructor
    // input. Skip it only when a child frame will supply the return value.
    pub(super) fn emit_construct_budget_exit(&mut self, deopt: u32, dst: u8) {
        use super::x86_64::{R_FP, SCR1};
        use super::x86_64_enc::Cc;
        use crate::abi::{STATUS_BUDGET, VM_OFF_FP};

        let child = self.alloc_callee_budget_stub(deopt, dst);
        let d = &self.hir.deopts[deopt as usize];
        if d.reg_map.iter().any(|&(reg, _)| reg == dst) {
            let retry = self.alloc_local_budget_stub(d.bc_pc, d.reg_map.clone());
            let other = self.buf.new_label();
            let mut a = X64Asm::new(&mut self.buf);
            a.cmp32_ri(Gpr::Rax, STATUS_BUDGET);
            a.jcc(Cc::Ne, other);
            a.mov_rm64(SCR1, R_VM, VM_OFF_FP as i32);
            a.cmp_rr(SCR1, R_FP);
            a.jcc(Cc::E, retry);
            a.jmp(child);
            a.buf.bind(other);
        } else {
            let mut a = X64Asm::new(&mut self.buf);
            a.cmp32_ri(Gpr::Rax, STATUS_BUDGET);
            a.jcc(Cc::E, child);
        }
    }

    pub(super) fn alloc_local_budget_stub(&mut self, bc_pc: u32, reg_map: Vec<(u8, ValId)>) -> Label {
        self.alloc_exit_site(
            bc_pc,
            JIT_EXIT_LOCAL_BUDGET,
            ibex_vm::jit_exit::JIT_EXIT_REASON_FUEL,
            0xFF,
            reg_map,
        )
    }

    // @ref LLP 0032.002#2.4 — a failed growth near the nursery limit
    // need not mean that the guarded array or native method changed.
    pub(super) fn emit_push_refusal(&mut self, deopt: u32, miss: Label) {
        use super::x86_64::{SCR0, SCR1};
        use super::x86_64_enc::Cc;
        use crate::abi::{VM_OFF_NURSERY_END, VM_OFF_NURSERY_PTR};
        use ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP;

        let next = self.buf.new_label();
        let refill = self.alloc_deopt_stub_with_reason(deopt, JIT_EXIT_REASON_COLD_OP);
        let mut a = X64Asm::new(&mut self.buf);
        a.test32_rr(Gpr::Rax, Gpr::Rax);
        a.jcc(Cc::Ne, next);
        // ibex_try_array_push_fast grows to at most 256 doubles plus a header.
        a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_END as i32);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_PTR as i32);
        a.sub32_rr(SCR0, SCR1);
        a.cmp32_ri(SCR0, 16 + 256 * 8);
        a.jcc(Cc::B, refill);
        a.jmp(miss);
        a.buf.bind(next);
    }

    // @ref LLP 0032.003#2.1 — dispatch owns the direct proxy trap frame
    // and its entry tick. Replay the read before invoking any slow helper.
    // SCR0 still holds the receiver and no guest effects have occurred.
    pub(super) fn emit_proxy_get_exit(&mut self, deopt: u32) {
        use super::x86_64::{R_CAGE, SCR0, SCR1, SCR2};
        use super::x86_64_enc::Cc;
        use crate::abi::{VAL_PTAG_MASK, VAL_PTAG_OBJECT};
        use ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP;

        let next = self.buf.new_label();
        let replay = self.alloc_deopt_stub_with_reason(deopt, JIT_EXIT_REASON_COLD_OP);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_ri64(SCR1, VAL_PTAG_MASK);
        a.and_rr(SCR1, SCR0);
        a.mov_ri64(SCR2, VAL_PTAG_OBJECT);
        a.cmp_rr(SCR1, SCR2);
        a.jcc(Cc::Ne, next);
        a.mov32_rr(SCR2, SCR0);
        a.movzx_rm8_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.cmp32_ri(SCR1, ibex_heap::CellKind::Proxy as i32);
        a.jcc(Cc::E, replay);
        a.buf.bind(next);
    }

    pub(super) fn alloc_deopt_stub_with_reason(&mut self, deopt_id: u32, reason: u8) -> Label {
        if reason == ibex_vm::jit_exit::JIT_EXIT_REASON_SPEC_GUARD {
            return self.alloc_deopt_stub(deopt_id);
        }
        let d = &self.hir.deopts[deopt_id as usize];
        self.alloc_exit_site(d.bc_pc, JIT_EXIT_DEOPT, reason, 0xFF, d.reg_map.clone())
    }

    pub(super) fn alloc_throw_exit_stub(&mut self, deopt_id: u32) -> Label {
        let idx = deopt_id as usize;
        if let Some(lbl) = self.throw_label_map[idx] {
            return lbl;
        }
        let d = &self.hir.deopts[idx];
        let lbl = self.alloc_exit_site(
            d.bc_pc,
            JIT_EXIT_THROW,
            ibex_vm::jit_exit::JIT_EXIT_REASON_THROW,
            0xFF,
            d.reg_map.clone(),
        );
        self.throw_label_map[idx] = Some(lbl);
        lbl
    }
}
