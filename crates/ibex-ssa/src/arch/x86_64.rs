//! x86-64 lowering to hot and cold sections (LLP 0029 §2/§4).
//! System V AMD64 passes the VM, frame and result pointer in rdi, rsi and rdx.
//! The usual callee-saved registers are r12 (VM), r13 (frame), r14 (cage)
//! and r15 (JIT roots). Reload the cage after any call that may collect.
//! In record factories the encoder can exchange r12 and r14, including
//! register saves, restores and transitions to shared VM stubs.
//! Save the output pointer in `OFF_OUT_RET` and preserve live caller-saved registers around helpers.

#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
mod cursor;
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
mod arg_layout;
use super::{CodeBuf, CompiledCode, Label, Section, TargetArch};
use crate::abi::*;
use crate::arch::x86_64_enc::{Cc, Gpr, X64Asm, Xmm};
use crate::hir::{CmpOp, HirFunction, HirOp, IntBinOp, NumBinOp, Terminator, ValId};
use crate::lir::{LirFunction, Loc, ParMove, resolve_parcopy};
use ibex_vm::jit_rt::JitHelperId;

pub(super) const R_VM: Gpr = Gpr::R12;
pub(super) const R_FP: Gpr = Gpr::R13;
pub(super) const R_CAGE: Gpr = Gpr::R14;
pub(super) const R_ROOTS: Gpr = Gpr::R15;
pub(super) const SCR0: Gpr = Gpr::Rax;
pub(super) const SCR1: Gpr = Gpr::R11;
pub(super) const SCR2: Gpr = Gpr::Rdx;
pub(super) const SCR3: Gpr = Gpr::Rsi;
pub(super) const F_SCR0: Xmm = Xmm::Xmm14;
pub(super) const F_SCR1: Xmm = Xmm::Xmm15;

pub(super) const ALLOC_GP: [Gpr; 5] = [Gpr::Rbx, Gpr::R8, Gpr::R9, Gpr::R10, Gpr::Rcx];
pub(super) const ALLOC_FP: [Xmm; 14] = [
    Xmm::Xmm0, Xmm::Xmm1, Xmm::Xmm2, Xmm::Xmm3, Xmm::Xmm4, Xmm::Xmm5, Xmm::Xmm6,
    Xmm::Xmm7, Xmm::Xmm8, Xmm::Xmm9, Xmm::Xmm10, Xmm::Xmm11, Xmm::Xmm12, Xmm::Xmm13,
];

/// Fixed `[rbp - off]` frame slots (below the 5 pushed callee-saved regs at `[rbp-8 .. rbp-40]`!):
/// - `[rbp - 48]` = saved `out_ret: *mut u64`, `[rbp - 56]` = saved `fp->regs: *mut u64`
/// - `[rbp - 64]` = saved `fm: *mut FuncExecMeta` (`&vm->funcs[fn_id]`)
/// - `[rbp - 72]` = scratch `out_val` / `cv`, `[rbp - 80]` = `tv` (`this_val`)
/// - `[rbp - 88 .. -144]` = up to 8 direct-call arg slots (`a0..a7`)
/// - `[rbp - 152 .. -248]` = 4-entry per-frame TypedArray cache (`(ta_off:u32, kind:u32, len:u32, pad:u32, data_ptr:u64)` = 24B × 4 = 96B; invalidated after every `MAY_GC`!)
/// - Spills start at `-256`, or `-160` with no TypedArray cache, leaving `-152` for the scan owner and shape.
pub(super) const OFF_OUT_RET: i32 = -48;
pub(super) const OFF_FP_REGS: i32 = -56;
pub(super) const OFF_FM_PTR: i32 = -64;
pub(super) const OFF_TMP_OUT: i32 = -72;
pub(super) const OFF_TA_CACHE_0: i32 = -176; // 4 slots * 24B = [-176, -200, -224, -248]; base at -248
const OFF_SPILL_BASE: i32 = -256;
pub(super) struct X64Emitter<'a> {
    pub(super) hir: &'a HirFunction,
    pub(super) lir: &'a LirFunction,
    pub(super) buf: CodeBuf,
    pub(super) bb_labels: Vec<Label>,
    pub(super) exit_sites: Vec<super::x86_64_exits::ExitSiteSpec>,
    pub(super) deopt_label_map: Vec<Option<Label>>,
    pub(super) throw_label_map: Vec<Option<Label>>,
    pub(super) prologue_overflow_lbl: Option<Label>,
    pub(super) epilogue_lbl: Option<Label>,
    pub(super) spill_base_off: i32,
    pub(super) val_inst_deopt_uses: Vec<u32>,
    pub(super) val_term_uses: Vec<u32>,
    #[cfg(feature = "jit")] pub(super) field_uses: Vec<u32>,
    pub(super) uses_ta_cache: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] pub(super) local_visit: Option<super::x86_64_dv::paired::leaf::Entries>,
    #[cfg(feature = "jit")] pub(super) direct_call_stub: Option<Label>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] pub(super) walk_entry: Option<super::x86_64_update::predicate::Entry>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] pub(super) saved_factory: Option<ValId>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] pub(super) after_composite: Option<super::x86_64_baseline::access::pairs::chains::Following>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] pub(super) scan_factory: Option<super::x86_64_baseline::access::pairs::chains::ScanFactory>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] pub(super) visitor_copy: Option<super::x86_64_dv::paired::leaf::Visit>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] pub(super) wrap_pair: Option<(ValId, Label)>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] pub(super) published_scan: Option<(ValId, Label, Label)>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] pub(super) projected: Option<ValId>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] pub(super) joined_step: Option<super::x86_64_baseline::access::pairs::direct::Finish>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] pub(super) repeat_entry: Option<Label>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] pub(super) argument_layout: Option<arg_layout::Plan>,
    pub(super) frame_bytes: i32,
    last_store: Option<(ValId, Gpr, (usize, usize))>,
    #[cfg(feature = "jit")] pub(super) packed_uses: Vec<u32>,
    forward_loads: bool,
    pub(super) boxes_first: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] pub(super) early_update: Option<(ValId, Label)>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] pub(super) forwarded_result: Option<(ValId, Label)>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] pub(super) unit_resume: Option<(ValId, Label)>,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] pub(super) carry_read: Option<(ValId, Label)>,
}
pub(super) fn for_body<'a>(hir: &'a HirFunction, lir: &'a LirFunction, capture: bool) -> X64Emitter<'a> {
    let mut buf = CodeBuf::for_x86_64(lir, capture);
    let bb_labels: Vec<Label> = (0..hir.blocks.len()).map(|_| buf.new_label()).collect();
    let total_spills = (lir.num_int_stack as i32) + (lir.num_fp_stack as i32);
    let uses_ta_cache = super::x86_64_stubs::needs_ta_cache(hir, lir);
    // Exits record the exact spill base when the 96-byte typed array cache is omitted.
    let (spill_base_off, fixed_locals) = if uses_ta_cache { (OFF_SPILL_BASE, 216) } else { (-160, 120) };
    let frame_bytes = ((fixed_locals + total_spills * 8 + 15) & !15) + 8;
    let (mut val_inst_deopt_uses, val_term_uses) = hir.value_use_counts();
    for &(_, v) in hir.deopts.iter().flat_map(|d| &d.reg_map) {
        val_inst_deopt_uses[v.0 as usize] += 1;
    }
    X64Emitter {
        hir,
        lir,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        repeat_entry: lir.direct_step.as_ref().and_then(|p| p.repeat.as_ref()).map(|_| {
            let label = buf.new_label(); buf.bind(label); label
        }),
        buf,
        bb_labels,
        exit_sites: Vec::new(),
        deopt_label_map: vec![None; hir.deopts.len()],
        throw_label_map: vec![None; hir.deopts.len()],
        prologue_overflow_lbl: None,
        epilogue_lbl: None,
        spill_base_off,
        val_inst_deopt_uses,
        val_term_uses,
        #[cfg(feature = "jit")] field_uses: Vec::new(),
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] argument_layout: None,
        uses_ta_cache,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] local_visit: None,
        #[cfg(feature = "jit")] direct_call_stub: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] walk_entry: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] joined_step: None,
        frame_bytes,
        last_store: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] saved_factory: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] after_composite: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] scan_factory: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] visitor_copy: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] projected: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] wrap_pair: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] published_scan: None,
        boxes_first: X64Emitter::prefer_boxes(hir),
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] early_update: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] forwarded_result: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] unit_resume: None,
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] carry_read: None,
        #[cfg(feature = "jit")] packed_uses: X64Emitter::packed_uses(hir),
        forward_loads: std::env::var_os("IBEX_JIT_NO_REG_FORWARD").is_none(),
    }
}

mod entry;
pub use entry::emit_x86_64;
#[cfg(all(feature = "jit", target_arch = "x86_64"))]
pub(crate) use entry::emit_with_layout;

// @ref LLP 0032.001#2.1 — truncate F_SCR0 into the low 32 bits of SCR0.
// Choose a spare scratch register so an inlined store keeps its data pointer.
pub(super) fn truncate_i32(a: &mut X64Asm<'_>, saved: Gpr) {
    let done = a.buf.new_label();
    let overflow = a.buf.new_label();
    a.cvttsd2si_r64(SCR0, F_SCR0);
    a.mov_ri64(SCR1, i64::MIN as u64);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::E, overflow);
    a.buf.set_section(Section::Far);
    a.buf.bind(overflow);
    // Remove whole multiples of 2^32. For 2^63 <= |x| < 2^84 the quotient
    // fits exactly. Larger doubles are already multiples of 2^32.
    // The sentinel has zero low bits for infinities and NaN.
    a.mov_ri64(SCR1, (1.0 / 4294967296.0_f64).to_bits());
    a.movq_xmm_gpr(F_SCR1, SCR1);
    a.mulsd(F_SCR1, F_SCR0);
    a.cvttsd2si_r64(SCR1, F_SCR1);
    a.cvtsi2sd_r64(F_SCR1, SCR1);
    a.mov_ri64(SCR1, 4294967296.0_f64.to_bits());
    a.movq_gpr_xmm(saved, F_SCR0);
    a.movq_xmm_gpr(F_SCR0, SCR1);
    a.mulsd(F_SCR1, F_SCR0);
    a.movq_xmm_gpr(F_SCR0, saved);
    a.subsd(F_SCR0, F_SCR1);
    a.cvttsd2si_r64(SCR0, F_SCR0);
    a.jmp(done);
    a.buf.set_section(Section::Hot);
    a.buf.bind(done);
}

impl<'a> X64Emitter<'a> {
    pub(super) fn alloc_deopt_stub(&mut self, deopt_id: u32) -> Label {
        let idx = deopt_id as usize;
        if let Some(lbl) = self.deopt_label_map[idx] {
            return lbl;
        }
        let d = &self.hir.deopts[idx];
        let lbl = self.alloc_exit_site(
            d.bc_pc,
            ibex_vm::jit_exit::JIT_EXIT_DEOPT,
            ibex_vm::jit_exit::JIT_EXIT_REASON_SPEC_GUARD,
            0xFF,
            d.reg_map.clone(),
        );
        self.deopt_label_map[idx] = Some(lbl);
        lbl
    }

    pub(super) fn alloc_throw_stub(&mut self, deopt_id: u32) -> Label {
        self.alloc_throw_exit_stub(deopt_id)
    }

    pub(super) fn emit_check_vm_status_after_helper(&mut self, deopt: u32, lbl_cont: Option<Label>) {
        self.emit_check_vm_status_after_helper_ex(deopt, None, None, lbl_cont);
    }

    pub(super) fn push_frame(a: &mut X64Asm<'_>, frame_bytes: i32) {
        a.push(Gpr::Rbp);
        a.mov_rr(Gpr::Rbp, Gpr::Rsp);
        for r in [Gpr::Rbx, R_VM, R_FP, R_CAGE, R_ROOTS] { a.push(r); }
        a.sub_ri32(Gpr::Rsp, frame_bytes);
    }

    fn emit_prologue(&mut self) -> usize {
        let entry = self.entry_prefix();
        let nroots = self.lir.num_root_slots as i32;
        let frame_bytes = self.frame_bytes;
        let fn_id = self.hir.fn_id;
        let ov_lbl = if nroots > 0 {
            let l = self.buf.new_label();
            self.prologue_overflow_lbl = Some(l);
            Some(l)
        } else {
            None
        };
        let mut a = X64Asm::new(&mut self.buf);
        Self::push_frame(&mut a, frame_bytes);

        a.mov_rr(R_VM, Gpr::Rdi);
        a.mov_rr(R_FP, Gpr::Rsi);
        a.mov_mr64(Gpr::Rbp, OFF_OUT_RET, Gpr::Rdx);
        a.mov_rm64(R_CAGE, R_VM, VM_OFF_CAGE_BASE as i32);
        let regs = if entry > 0 { SCR2 } else { SCR0 };
        a.mov_rm64(regs, R_FP, FP_OFF_REGS as i32);
        a.mov_mr64(Gpr::Rbp, OFF_FP_REGS, regs);

        // Compute `fm = &vm->funcs[fn_id]` (`fn_id * SIZE_FUNC_EXEC_META`).
        a.mov_rm64(SCR0, R_VM, VM_OFF_FUNCS as i32);
        a.add_ri32(SCR0, (fn_id as i32) * (SIZE_FUNC_EXEC_META as i32));
        a.mov_mr64(Gpr::Rbp, OFF_FM_PTR, SCR0);

        if self.uses_ta_cache {
            a.xor32_rr(SCR1, SCR1);
            for k in 0..4 {
                a.mov_mr32(Gpr::Rbp, OFF_TA_CACHE_0 - k * 24, SCR1);
            }
        }

        if nroots > 0 {
            a.mov_rm64(R_ROOTS, R_VM, VM_OFF_JIT_ROOT_SP as i32);
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            if let Some(ov) = ov_lbl { a.guard_record_entry(self.hir, self.lir, ov); }
            let need_bytes = nroots * 8;
            a.lea(SCR0, R_ROOTS, need_bytes);
            a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_ROOT_END as i32);
            a.cmp_rr(SCR0, SCR1);
            if let Some(ov) = ov_lbl {
                // Direct prologue root-stack-exhausted bypass (`bc_pc = 0`, zero register materialization!).
                a.jcc(Cc::A, ov);
            }
            self.initialize_roots(nroots, entry);
            return entry;
        }
        0
    }

    pub(super) fn emit_epilogue_return_eax(&mut self) {
        let lbl = match self.epilogue_lbl {
            Some(l) => l,
            None => {
                let l = self.buf.new_label();
                self.epilogue_lbl = Some(l);
                l
            }
        };
        X64Asm::new(&mut self.buf).jmp(lbl);
    }

    fn emit_shared_epilogue(&mut self) {
        let Some(lbl) = self.epilogue_lbl else {
            return;
        };
        let nroots = self.lir.num_root_slots as i32;
        let clobber_dead = self.lir.clobber_dead;
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl);
        let mut a = X64Asm::new(&mut self.buf);
        if nroots > 0 {
            if clobber_dead {
                a.mov_ri64(SCR1, CLOBBER_DEAD_SENTINEL);
                for s in 0..nroots {
                    a.mov_mr64(R_ROOTS, s * 8, SCR1);
                }
            }
            a.mov_mr64(R_VM, VM_OFF_JIT_ROOT_SP as i32, R_ROOTS);
        }
        a.lea(Gpr::Rsp, Gpr::Rbp, -40);
        a.pop(Gpr::R15);
        a.pop(Gpr::R14);
        a.pop(Gpr::R13);
        a.pop(Gpr::R12);
        a.pop(Gpr::Rbx);
        a.pop(Gpr::Rbp);
        a.ret();
    }

    pub(super) fn load_gp(&mut self, dst: Gpr, v: ValId) {
        // @ref LLP 0032.002#2.2 — no intervening hot instruction or jump target.
        if self.buf.active == Section::Hot
            && self.last_store == Some((v, dst, self.buf.hot_cursor()))
        {
            return;
        }
        let loc = self.lir.val_loc[v.0 as usize];
        let nis = self.lir.num_int_stack as i32;
        if let Loc::RematUpval(uv_idx) = loc {
            self.emit_remat_upval(dst, uv_idx);
            return;
        }
        let mut a = X64Asm::new(&mut self.buf);
        let sb = self.spill_base_off;
        match loc {
            Loc::GpReg(r) => a.mov_rr(dst, ALLOC_GP[r as usize]),
            Loc::RootSlot(s) => a.mov_private_slot64(dst, R_ROOTS, (s as i32) * 8),
            Loc::IntStack(s) => a.mov_private_slot64(dst, Gpr::Rbp, sb - (s as i32) * 8),
            Loc::FpReg(r) => a.movq_gpr_xmm(dst, ALLOC_FP[r as usize]),
            Loc::FpStack(s) => a.mov_private_slot64(dst, Gpr::Rbp, sb - (nis + s as i32) * 8),
            Loc::RematUpval(_) => unreachable!(),
            Loc::None => a.mov_ri64(dst, VAL_ETAG_UNDEFINED),
        }
    }

    pub(super) fn store_gp(&mut self, v: ValId, src: Gpr) {
        let loc = self.lir.val_loc[v.0 as usize];
        let nis = self.lir.num_int_stack as i32;
        let mut a = X64Asm::new(&mut self.buf);
        let sb = self.spill_base_off;
        match loc {
            Loc::GpReg(r) => a.mov_rr(ALLOC_GP[r as usize], src),
            Loc::RootSlot(s) => a.mov_mr64(R_ROOTS, (s as i32) * 8, src),
            Loc::IntStack(s) => a.mov_mr64(Gpr::Rbp, sb - (s as i32) * 8, src),
            Loc::FpReg(r) => a.movq_xmm_gpr(ALLOC_FP[r as usize], src),
            Loc::FpStack(s) => a.mov_mr64(Gpr::Rbp, sb - (nis + s as i32) * 8, src),
            Loc::RematUpval(_) | Loc::None => return,
        }
        if self.forward_loads && self.buf.active == Section::Hot {
            self.last_store = Some((v, src, self.buf.hot_cursor()));
        }
    }

    // UCOMISD sets ZF for unordered operands too, so reject NaN explicitly.
    pub(super) fn guard_exact_i32(&mut self, val: ValId, dst: Gpr, miss: Label) {
        self.load_fp(F_SCR0, val);
        let mut a = X64Asm::new(&mut self.buf);
        a.cvttsd2si_r64(dst, F_SCR0);
        a.cvtsi2sd_r32(F_SCR1, dst);
        a.ucomisd(F_SCR0, F_SCR1);
        a.jcc(Cc::P, miss);
        a.jcc(Cc::Ne, miss);
    }

    pub(super) fn load_fp(&mut self, dst: Xmm, v: ValId) {
        let loc = self.lir.val_loc[v.0 as usize];
        let nis = self.lir.num_int_stack as i32;
        let mut a = X64Asm::new(&mut self.buf);
        let sb = self.spill_base_off;
        match loc {
            Loc::FpReg(r) => a.movaps_rr(dst, ALLOC_FP[r as usize]),
            Loc::FpStack(s) => a.movsd_rm(dst, Gpr::Rbp, sb - (nis + s as i32) * 8),
            Loc::GpReg(r) => a.movq_xmm_gpr(dst, ALLOC_GP[r as usize]),
            Loc::RootSlot(s) => a.movsd_rm(dst, R_ROOTS, (s as i32) * 8),
            Loc::IntStack(s) => a.movsd_rm(dst, Gpr::Rbp, sb - (s as i32) * 8),
            Loc::RematUpval(_) | Loc::None => {}
        }
    }

    pub(super) fn store_fp(&mut self, v: ValId, src: Xmm) {
        let loc = self.lir.val_loc[v.0 as usize];
        let nis = self.lir.num_int_stack as i32;
        let mut a = X64Asm::new(&mut self.buf);
        let sb = self.spill_base_off;
        match loc {
            Loc::FpReg(r) => a.movaps_rr(ALLOC_FP[r as usize], src),
            Loc::FpStack(s) => a.movsd_mr(Gpr::Rbp, sb - (nis + s as i32) * 8, src),
            Loc::GpReg(r) => a.movq_gpr_xmm(ALLOC_GP[r as usize], src),
            Loc::RootSlot(s) => a.movsd_mr(R_ROOTS, (s as i32) * 8, src),
            Loc::IntStack(s) => a.movsd_mr(Gpr::Rbp, sb - (s as i32) * 8, src),
            Loc::RematUpval(_) | Loc::None => {}
        }
    }

    fn emit_loc_copy(&mut self, dst: Loc, src: Loc) {
        if dst == src || dst == Loc::None || src == Loc::None {
            return;
        }
        let sb = self.spill_base_off;
        let nis = self.lir.num_int_stack as i32;
        if let Loc::RematUpval(uv_idx) = src {
            self.emit_remat_upval(SCR0, uv_idx);
            let mut a = X64Asm::new(&mut self.buf);
            match dst {
                Loc::GpReg(d) => a.mov_rr(ALLOC_GP[d as usize], SCR0),
                Loc::RootSlot(d) => a.mov_mr64(R_ROOTS, (d as i32) * 8, SCR0),
                Loc::IntStack(d) => a.mov_mr64(Gpr::Rbp, sb - (d as i32) * 8, SCR0),
                _ => {}
            }
            return;
        }
        let mut a = X64Asm::new(&mut self.buf);
        match (dst, src) {
            (Loc::GpReg(d), Loc::GpReg(s)) => a.mov_rr(ALLOC_GP[d as usize], ALLOC_GP[s as usize]),
            (Loc::FpReg(d), Loc::FpReg(s)) => a.movaps_rr(ALLOC_FP[d as usize], ALLOC_FP[s as usize]),
            (Loc::FpReg(d), Loc::FpStack(s)) => a.movsd_rm(ALLOC_FP[d as usize], Gpr::Rbp, sb - (nis + s as i32) * 8),
            (Loc::FpStack(d), Loc::FpReg(s)) => a.movsd_mr(Gpr::Rbp, sb - (nis + d as i32) * 8, ALLOC_FP[s as usize]),
            (Loc::FpStack(d), Loc::FpStack(s)) => {
                a.movsd_rm(F_SCR0, Gpr::Rbp, sb - (nis + s as i32) * 8);
                a.movsd_mr(Gpr::Rbp, sb - (nis + d as i32) * 8, F_SCR0);
            }
            _ => {
                match src {
                    Loc::GpReg(s) => a.mov_rr(SCR0, ALLOC_GP[s as usize]),
                    Loc::RootSlot(s) => a.mov_rm64(SCR0, R_ROOTS, (s as i32) * 8),
                    Loc::IntStack(s) => a.mov_rm64(SCR0, Gpr::Rbp, sb - (s as i32) * 8),
                    _ => {}
                }
                match dst {
                    Loc::GpReg(d) => a.mov_rr(ALLOC_GP[d as usize], SCR0),
                    Loc::RootSlot(d) => a.mov_mr64(R_ROOTS, (d as i32) * 8, SCR0),
                    Loc::IntStack(d) => a.mov_mr64(Gpr::Rbp, sb - (d as i32) * 8, SCR0),
                    _ => {}
                }
            }
        }
    }

    pub(super) fn emit_edge_moves(&mut self, target_bb: usize, args: &[ValId]) {
        let params = &self.hir.blocks[target_bb].params;
        let sb = self.spill_base_off;
        let nis = self.lir.num_int_stack as i32;
        let pairs: Vec<(Loc, Loc)> = params
            .iter()
            .zip(args.iter())
            .map(|(&p, &arg)| (self.lir.val_loc[p.0 as usize], self.lir.val_loc[arg.0 as usize]))
            .collect();
        for mv in resolve_parcopy(&pairs) {
            match mv {
                ParMove::Copy { dst, src } => self.emit_loc_copy(dst, src),
                ParMove::SaveToScratch { src, is_fp } => {
                    let mut a = X64Asm::new(&mut self.buf);
                    if is_fp {
                        match src {
                            Loc::FpReg(r) => a.movaps_rr(F_SCR1, ALLOC_FP[r as usize]),
                            Loc::FpStack(s) => a.movsd_rm(F_SCR1, Gpr::Rbp, sb - (nis + s as i32) * 8),
                            _ => {}
                        }
                    } else {
                        match src {
                            Loc::GpReg(r) => a.mov_rr(SCR1, ALLOC_GP[r as usize]),
                            Loc::RootSlot(s) => a.mov_rm64(SCR1, R_ROOTS, (s as i32) * 8),
                            Loc::IntStack(s) => a.mov_rm64(SCR1, Gpr::Rbp, sb - (s as i32) * 8),
                            _ => {}
                        }
                    }
                }
                ParMove::RestoreFromScratch { dst, is_fp } => {
                    let mut a = X64Asm::new(&mut self.buf);
                    if is_fp {
                        match dst {
                            Loc::FpReg(r) => a.movaps_rr(ALLOC_FP[r as usize], F_SCR1),
                            Loc::FpStack(s) => a.movsd_mr(Gpr::Rbp, sb - (nis + s as i32) * 8, F_SCR1),
                            _ => {}
                        }
                    } else {
                        match dst {
                            Loc::GpReg(r) => a.mov_rr(ALLOC_GP[r as usize], SCR1),
                            Loc::RootSlot(s) => a.mov_mr64(R_ROOTS, (s as i32) * 8, SCR1),
                            Loc::IntStack(s) => a.mov_mr64(Gpr::Rbp, sb - (s as i32) * 8, SCR1),
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    /// Save ONLY caller-saved allocatable GPRs (`r8, r9, r10, rcx`) and XMMs (`xmm0..xmm13`) that
    /// are actually live across a `MAY_GC`/call site (`LLP 0032.002` §2.2.1 — often 0 XMMs and 0 GPRs
    /// in call-heavy object code!), preserving 16-byte stack alignment!
    pub(super) fn emit_save_alloc_caller_gprs(&mut self) {
        self.emit_save_caller_regs(self.lir.call_live_gp_mask, self.lir.call_live_fp_mask);
    }

    pub(super) fn emit_save_caller_regs(&mut self, gp_mask: u8, fp_mask: u16) {
        let mut a = X64Asm::new(&mut self.buf);
        if gp_mask != 0 {
            let mut n_gp = 0usize;
            for (i, &gr) in ALLOC_GP.iter().enumerate().skip(1) {
                if (gp_mask & (1u8 << i)) != 0 {
                    a.push(gr);
                    n_gp += 1;
                }
            }
            if (n_gp & 1) != 0 {
                a.sub_ri32(Gpr::Rsp, 8);
            }
        }
        if fp_mask != 0 {
            let n = fp_mask.count_ones() as i32;
            let bytes = ((n * 8) + 15) & !15;
            a.sub_ri32(Gpr::Rsp, bytes);
            let mut slot = 0i32;
            for (i, &xr) in ALLOC_FP.iter().enumerate() {
                if (fp_mask & (1u16 << i)) != 0 {
                    a.movsd_mr(Gpr::Rsp, slot * 8, xr);
                    slot += 1;
                }
            }
        }
    }

    pub(super) fn emit_restore_alloc_caller_gprs(&mut self) {
        self.emit_restore_caller_regs(self.lir.call_live_gp_mask, self.lir.call_live_fp_mask);
    }

    pub(super) fn emit_restore_caller_regs(&mut self, gp_mask: u8, fp_mask: u16) {
        let mut a = X64Asm::new(&mut self.buf);
        if fp_mask != 0 {
            let n = fp_mask.count_ones() as i32;
            let bytes = ((n * 8) + 15) & !15;
            let mut slot = 0i32;
            for (i, &xr) in ALLOC_FP.iter().enumerate() {
                if (fp_mask & (1u16 << i)) != 0 {
                    a.movsd_rm(xr, Gpr::Rsp, slot * 8);
                    slot += 1;
                }
            }
            a.add_ri32(Gpr::Rsp, bytes);
        }
        if gp_mask != 0 {
            let n_gp = (1..ALLOC_GP.len())
                .filter(|&i| (gp_mask & (1u8 << i)) != 0)
                .count();
            if (n_gp & 1) != 0 {
                a.add_ri32(Gpr::Rsp, 8);
            }
            for (i, &gr) in ALLOC_GP.iter().enumerate().skip(1).rev() {
                if (gp_mask & (1u8 << i)) != 0 {
                    a.pop(gr);
                }
            }
        }
    }

    pub(super) fn emit_call_helper(&mut self, id: JitHelperId) {
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm64(Gpr::R11, R_VM, VM_OFF_JIT_HELPERS as i32);
        a.mov_rm64(Gpr::R11, Gpr::R11, ((id as usize) * 8) as i32);
        a.call_leaf(Gpr::R11, id == JitHelperId::TryAddStrFast);
        a.mov_rm64(R_CAGE, R_VM, VM_OFF_CAGE_BASE as i32);
        if self.uses_ta_cache && !matches!(id, JitHelperId::SlowBudget) {
            a.xor32_rr(Gpr::R11, Gpr::R11);
            for k in 0..4 {
                a.mov_mr32(Gpr::Rbp, OFF_TA_CACHE_0 - k * 24, Gpr::R11);
            }
        }
    }

    pub(super) fn emit_block(&mut self, bi: usize, mut next: usize) -> Result<Option<(Label, Label)>, String> {
        self.start_block(bi);
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        if next == 0 && self.lir.predicate.is_some() { self.projected = self.enter_scan(bi); }
        let inst_ids = &self.hir.blocks[bi].insts;
        let (fused_cmp_val, sunk_else_box) = self.branch_operands(bi);
        #[cfg(feature = "jit")]
        let mut fused_cmp_val = fused_cmp_val;
        let fallthrough = fused_cmp_val.and_then(|v| self.int_case(v, bi));
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        let mut whole_done = None;
        while next < inst_ids.len() {
            let inst = &self.hir.insts[inst_ids[next].0 as usize];
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            if !inst.dead && whole_done.is_none() && matches!(inst.op, HirOp::GuardProtoEpoch { .. })
                && let Some(done) = self.whole_record_body(bi, inst_ids, next)
            {
                whole_done = Some(done);
                self.last_store = None;
            }
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            if !inst.dead && matches!(inst.op, HirOp::LoadCell(_)) && self.cell_branch(bi, &inst_ids[next..])? { return Ok(None); }
            #[cfg(feature = "jit")]
            if !inst.dead && let Some(n) = self.try_read(&inst_ids[next..])? {
                // @ref LLP 0032.002#2.3 — a read can emit the condition directly.
                // Its private tagged input need not exist on the fast path.
                if let Some(v) = fused_cmp_val
                    && inst_ids[next..next + n].iter().any(|id| self.hir.insts[id.0 as usize].val == v)
                {
                    fused_cmp_val = None;
                }
                if !matches!(inst.op, HirOp::LoadGlobal) { self.last_store = None; }
                next += n;
                continue;
            }
            if !inst.dead && matches!(inst.op, HirOp::ArrayPush { .. })
                && let Some(n) = self.emit_literal_pushes(&inst_ids[next..])
            {
                next += n;
                continue;
            }
            if !inst.dead
                && matches!(inst.op, HirOp::LoadObjSlot { .. } | HirOp::LoadObjOverflowSlot { .. })
                && let Some(&next_id) = inst_ids.get(next + 1)
                && self.adjacent_field(inst, &self.hir.insts[next_id.0 as usize], false)
            {
                next += 2;
                continue;
            }
            next += 1;
            if inst.dead
                || fused_cmp_val == Some(inst.val)
                || fallthrough.is_some_and(|(k, ..)| k == inst.val)
                || sunk_else_box.is_some_and(|(bv, _)| bv == inst.val)
            {
                continue;
            }
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            if matches!(inst.op, HirOp::Call { .. } | HirOp::CallProp { .. }) && let Some(n) = self.try_adjacent_calls(inst, &inst_ids[next..])? {
                self.last_store = None;
                next += n;
                continue;
            }
            self.emit_inst(inst)?;
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            if let Some((v, label)) = self.unit_resume && v == inst.val { self.buf.bind(label); }
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            if matches!(inst.op, HirOp::CallProp { .. } | HirOp::Call { .. }) { self.try_cursor(bi, next, inst.val); }
        }

        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        if let Some(done) = whole_done {
            self.buf.bind(done);
            self.last_store = None;
        }
        if let Some((_, reg, imm, cc, target)) = fallthrough {
            let mut a = X64Asm::new(&mut self.buf);
            a.cmp32_ri(reg, imm);
            a.jcc(cc, self.bb_labels[target]);
            return Ok(None);
        }
        match self.hir.blocks[bi].term.clone() {
            Terminator::Return(v) => {
                self.materialize_val_to_scr0(v);
                let mut a = X64Asm::new(&mut self.buf);
                a.mov_rm64(SCR1, Gpr::Rbp, OFF_OUT_RET);
                a.mov_mr64(SCR1, 0, SCR0);
                a.mov_ri32(Gpr::Rax, STATUS_OK);
                self.emit_epilogue_return_eax();
            }
            Terminator::Jump { target, args, .. } => {
                #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
                self.try_short_scan(bi);
                #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
                self.try_bilinear(bi);
                #[cfg(feature = "jit")]
                if let Some(s) = super::x86_64_stencil::select(self.hir, bi)
                    && std::env::var_os("IBEX_JIT_NO_STENCIL").is_none()
                {
                    let exit = self.bb_labels[s.exit];
                    self.emit_stencil(s, exit);
                }
                self.emit_edge_moves(target.0 as usize, &args);
                if target.0 as usize != bi + 1 {
                    X64Asm::new(&mut self.buf).jmp(self.bb_labels[target.0 as usize]);
                }
            }
            Terminator::Branch {
                cond,
                then_bb,
                then_args,
                else_bb,
                else_args,
                then_backedge,
                else_backedge,
            } => {
                // @ref LLP 0032.003#2.2 — no edge copies or fuel charges can be skipped.
                if else_args.is_empty()
                    && !else_backedge
                    && sunk_else_box.is_none()
                    && then_args.is_empty()
                    && !then_backedge
                {
                    let direct = self.forward_else(bi, then_bb, else_bb);
                    let elbl = self.bb_labels[direct.unwrap_or(else_bb).0 as usize];
                    if fused_cmp_val == Some(cond) {
                        self.emit_fused_branch_to_else(cond, elbl);
                    } else {
                        self.load_gp(SCR0, cond);
                        let mut a = X64Asm::new(&mut self.buf);
                        a.test32_rr(SCR0, SCR0);
                        a.jcc(Cc::E, elbl);
                    }
                    if direct.is_some() {
                        return Ok(Some((self.bb_labels[else_bb.0 as usize], elbl)));
                    }
                    if then_bb.0 as usize != bi + 1 {
                        let tlbl = self.bb_labels[then_bb.0 as usize];
                        X64Asm::new(&mut self.buf).jmp(tlbl);
                    }
                } else {
                    let lbl_else_edge = self.buf.new_label();
                    if fused_cmp_val == Some(cond) {
                        self.emit_fused_branch_to_else(cond, lbl_else_edge);
                    } else {
                        self.load_gp(SCR0, cond);
                        let mut a = X64Asm::new(&mut self.buf);
                        a.test32_rr(SCR0, SCR0);
                        a.jcc(Cc::E, lbl_else_edge);
                    }
                    if then_backedge {
                        let target_pc = self.hir.blocks[then_bb.0 as usize].bc_pc;
                        self.emit_edge_moves(then_bb.0 as usize, &then_args);
                        self.emit_backedge_fuel_check(target_pc, then_bb.0 as usize);
                    } else {
                        self.emit_edge_moves(then_bb.0 as usize, &then_args);
                    }
                    let tlbl = self.bb_labels[then_bb.0 as usize];
                    X64Asm::new(&mut self.buf).jmp(tlbl);

                    self.buf.bind(lbl_else_edge);
                    if let Some((box_val, inner_f64)) = sunk_else_box {
                        self.materialize_val_to_scr0(inner_f64);
                        self.store_gp(box_val, SCR0);
                    }
                    if else_backedge {
                        let target_pc = self.hir.blocks[else_bb.0 as usize].bc_pc;
                        self.emit_edge_moves(else_bb.0 as usize, &else_args);
                        self.emit_backedge_fuel_check(target_pc, else_bb.0 as usize);
                    } else {
                        self.emit_edge_moves(else_bb.0 as usize, &else_args);
                    }
                    let elbl = self.bb_labels[else_bb.0 as usize];
                    if else_bb.0 as usize != bi + 1 {
                        X64Asm::new(&mut self.buf).jmp(elbl);
                    }
                }
            }
            Terminator::Deopt { deopt } => {
                let dlbl = self.alloc_deopt_stub_with_reason(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP);
                X64Asm::new(&mut self.buf).jmp(dlbl);
            }
        }
        Ok(None)
    }

    /// Exact interpreter backedge fuel check (matches `dispatch.c` / `ibex-aot`: `--budget == 0` ->
    /// `ibex_slow_budget`, and if `0` materialize `then_bb` params into `fp->regs` & return `DISPATCH_BUDGET`).
    fn emit_backedge_fuel_check(&mut self, target_pc: u32, target_bb: usize) {
        let lbl_refill = self.buf.new_label();
        let lbl_cont = self.buf.new_label();
        {
            let mut a = X64Asm::new(&mut self.buf);
            // Guard both budget==0 (e.g. step-fuel=1 edge) and --budget==0 with `sub 1; jbe` (2 insns!).
            a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            a.cmp32_ri(SCR0, 1);
            a.jcc(Cc::Be, lbl_refill);
            a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        }
        // The refill helper expects zero even if we branched with one tick left.
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_refill);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.xor32_rr(SCR0, SCR0);
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_FM_PTR);
            a.mov_rm64(SCR0, SCR0, FM_OFF_CODE as i32);
            a.add_ri32(SCR0, target_pc as i32);
            a.mov_mr64(R_VM, VM_OFF_CUR_IP as i32, SCR0);
        }
        // @ref LLP 0032.002#22-lean-single-abi-jit--jit-call-protocol-cratesibex-ssasrcarchx86_64_call_fastrs-lirrs — post-move caller saves
        // Edge moves already ran. SlowBudget must preserve the header's parameter
        // locations as well as the values live through the edge, even on pause.
        let params = &self.hir.blocks[target_bb].params;
        let live = self.lir.block_live_in[target_bb].iter().chain(params);
        let (gp, fp) = crate::lir::caller_save_masks(live.map(|v| self.lir.val_loc[v.0 as usize]));
        self.emit_save_caller_regs(gp, fp);
        X64Asm::new(&mut self.buf).mov_rr(Gpr::Rdi, R_VM);
        self.emit_call_helper(JitHelperId::SlowBudget);
        self.emit_restore_caller_regs(gp, fp);
        let pregs = self.hir.block_param_bc_regs.get(target_bb).cloned().unwrap_or_default();
        let reg_map: Vec<(u8, ValId)> = params
            .iter()
            .enumerate()
            .map(|(pi, &pval)| (pregs.get(pi).copied().unwrap_or(pi as u8), pval))
            .collect();
        let lbl_paused = self.alloc_local_budget_stub(target_pc, reg_map);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(Gpr::Rax, Gpr::Rax);
            a.jcc(Cc::E, lbl_paused);
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, Gpr::Rax);
            a.jmp(lbl_cont);
        }
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_cont);
    }

    pub(super) fn emit_inst(&mut self, inst: &crate::hir::HirInst) -> Result<(), String> {
        let dst = inst.val;
        match &inst.op {
            HirOp::EntryReg(r) => {
                {
                    let mut a = X64Asm::new(&mut self.buf);
                    a.mov_rm64(SCR1, Gpr::Rbp, OFF_FP_REGS);
                    a.mov_rm64(SCR0, SCR1, (*r as i32) * 8);
                }
                self.store_gp(dst, SCR0);
            }
            HirOp::BlockParam { .. } | HirOp::VirtualObj { .. } => {}
            HirOp::LoadThis => {
                X64Asm::new(&mut self.buf).mov_rm64(SCR0, R_FP, FP_OFF_THIS_VAL as i32);
                self.store_gp(dst, SCR0);
            }
            HirOp::LoadGlobal => {
                {
                    let mut a = X64Asm::new(&mut self.buf);
                    a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
                    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
                    a.or_rr(SCR0, SCR1);
                }
                self.store_gp(dst, SCR0);
            }
            HirOp::ConstTagged(bits) => {
                X64Asm::new(&mut self.buf).mov_ri64(SCR0, *bits);
                self.store_gp(dst, SCR0);
            }
            HirOp::ConstF64(bits) => {
                {
                    let mut a = X64Asm::new(&mut self.buf);
                    a.mov_ri64(SCR0, *bits);
                    a.movq_xmm_gpr(F_SCR0, SCR0);
                }
                self.store_fp(dst, F_SCR0);
            }
            HirOp::ConstI32(k) => {
                X64Asm::new(&mut self.buf).mov_ri32(SCR0, *k);
                self.store_gp(dst, SCR0);
            }
            HirOp::ConstBool(b) => {
                X64Asm::new(&mut self.buf).mov_ri32(SCR0, i32::from(*b));
                self.store_gp(dst, SCR0);
            }
            HirOp::LoadStr(sid) => {
                let lbl_slow = self.buf.new_label();
                let lbl_done = self.buf.new_label();
                {
                    let mut a = X64Asm::new(&mut self.buf);
                    a.mov_rm64(SCR1, R_VM, VM_OFF_MOD_STRINGS as i32);
                    a.mov_rm32(SCR0, SCR1, (*sid as i32) * 4);
                    a.test32_rr(SCR0, SCR0);
                    a.jcc(Cc::E, lbl_slow);
                    a.mov_ri64(SCR1, VAL_PTAG_STRING);
                    a.or_rr(SCR0, SCR1);
                }
                self.buf.set_section(Section::Far);
                self.buf.bind(lbl_slow);
                self.emit_save_alloc_caller_gprs();
                {
                    let mut a = X64Asm::new(&mut self.buf);
                    a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
                    a.mov_rr(Gpr::Rdi, R_VM);
                    a.mov_ri32(Gpr::Rsi, *sid as i32);
                }
                self.emit_call_helper(JitHelperId::SlowLoadStr);
                self.emit_restore_alloc_caller_gprs();
                X64Asm::new(&mut self.buf).jmp(lbl_done);
                self.buf.set_section(Section::Hot);
                self.buf.bind(lbl_done);
                self.store_gp(dst, SCR0);
            }
            HirOp::GuardNum { val, deopt } => {
                let dlbl = self.alloc_deopt_stub(*deopt);
                self.load_gp(SCR0, *val);
                let dst_loc = self.lir.val_loc[dst.0 as usize];
                {
                    let mut a = X64Asm::new(&mut self.buf);
                    a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
                    a.cmp_rr(SCR0, SCR1);
                    a.jcc(Cc::Ae, dlbl);
                    if let Loc::FpReg(dr) = dst_loc {
                        a.movq_xmm_gpr(ALLOC_FP[dr as usize], SCR0);
                    } else {
                        a.movq_xmm_gpr(F_SCR0, SCR0);
                    }
                }
                if !matches!(dst_loc, Loc::FpReg(_)) {
                    self.store_fp(dst, F_SCR0);
                }
            }
            HirOp::F64Bin { op, a: va, b: vb } => {
                let dst_loc = self.lir.val_loc[dst.0 as usize];
                // @ref LLP 0032.003#2.2 — keep an accumulator in its assigned register.
                let (va, vb) = if matches!(op, NumBinOp::Add | NumBinOp::Mul)
                    && self.lir.val_loc[vb.0 as usize] == dst_loc
                {
                    (*vb, *va)
                } else {
                    (*va, *vb)
                };
                let rhs = self.lir.val_loc[vb.0 as usize];
                if matches!(op, NumBinOp::Mod) {
                    self.load_fp(F_SCR0, va);
                    self.load_fp(F_SCR1, vb);
                    self.emit_f64_mod(va, vb);
                    self.store_fp(dst, F_SCR0);
                } else {
                    let tx = match dst_loc {
                        Loc::FpReg(dr) if rhs != dst_loc => ALLOC_FP[dr as usize],
                        _ => F_SCR0,
                    };
                    self.load_fp(tx, va);
                    if let Loc::FpStack(bs) = rhs {
                        let disp = self.spill_base_off - (self.lir.num_int_stack as i32 + bs as i32) * 8;
                        let mut a = X64Asm::new(&mut self.buf);
                        match op {
                            NumBinOp::Add => a.addsd_rm(tx, Gpr::Rbp, disp),
                            NumBinOp::Sub => a.subsd_rm(tx, Gpr::Rbp, disp),
                            NumBinOp::Mul => a.mulsd_rm(tx, Gpr::Rbp, disp),
                            NumBinOp::Div => a.divsd_rm(tx, Gpr::Rbp, disp),
                            NumBinOp::Mod => unreachable!(),
                        }
                    } else {
                        let bx = if let Loc::FpReg(br) = rhs {
                            ALLOC_FP[br as usize]
                        } else {
                            self.load_fp(F_SCR1, vb);
                            F_SCR1
                        };
                        let mut a = X64Asm::new(&mut self.buf);
                        match op {
                            NumBinOp::Add => a.addsd(tx, bx),
                            NumBinOp::Sub => a.subsd(tx, bx),
                            NumBinOp::Mul if super::x86_64_slots::unit_scale(self.hir, va, vb) => {
                                let done = a.buf.new_label();
                                a.movq_gpr_xmm(SCR0, bx);
                                a.mov_ri64(SCR1, 1.0f64.to_bits());
                                a.cmp_rr(SCR0, SCR1);
                                a.jcc(Cc::E, done);
                                a.mulsd(tx, bx);
                                a.buf.bind(done);
                            }
                            NumBinOp::Mul => a.mulsd(tx, bx),
                            NumBinOp::Div => a.divsd(tx, bx),
                            NumBinOp::Mod => unreachable!(),
                        }
                    }
                    if tx == F_SCR0 {
                        self.store_fp(dst, tx);
                    }
                }
            }
            HirOp::BoxF64(val) => {
                // Skip runtime NaN canonicalization when `val` is a compile-time non-NaN `ConstF64`!
                if let HirOp::ConstF64(bits) = self.hir.inst(*val).op
                    && bits < VAL_FIRST_TAG_BITS
                {
                    X64Asm::new(&mut self.buf).mov_ri64(SCR0, bits);
                    self.store_gp(dst, SCR0);
                } else {
                    self.load_fp(F_SCR0, *val);
                    let ok = self.buf.new_label();
                    {
                        let mut a = X64Asm::new(&mut self.buf);
                        a.movq_gpr_xmm(SCR0, F_SCR0);
                        a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
                        a.cmp_rr(SCR0, SCR1);
                        a.jcc(Cc::B, ok);
                        a.mov_ri64(SCR0, VAL_CANONICAL_NAN);
                        a.buf.bind(ok);
                    }
                    self.store_gp(dst, SCR0);
                }
            }
            HirOp::GuardExactI32 { val, deopt } => self.emit_exact_int(dst, *val, *deopt, None),
            HirOp::GuardUnsignedInt { val, max, deopt, truncate: false } => self.emit_exact_int(dst, *val, *deopt, Some(*max)),
            // @ref LLP 0032.003#2.2 — compare all 64 bits, including the NaN sentinel.
            HirOp::GuardUnsignedInt { val, max, deopt, truncate: true } => {
                let miss = self.alloc_deopt_stub(*deopt);
                self.load_fp(F_SCR0, *val);
                let mut a = X64Asm::new(&mut self.buf);
                a.cvttsd2si_r64(SCR0, F_SCR0);
                a.mov_ri64(SCR1, *max as u64);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::A, miss);
                self.store_gp(dst, SCR0);
            }
            HirOp::GuardIndex { val, deopt } => self.emit_index(dst, *val, *deopt),
            HirOp::F64ToI32(val) => {
                self.load_fp(F_SCR0, *val);
                let mut a = X64Asm::new(&mut self.buf);
                truncate_i32(&mut a, SCR2);
                a.mov32_rr(SCR0, SCR0);
                self.store_gp(dst, SCR0);
            }
            HirOp::I32ToF64(val) => {
                self.load_gp(SCR0, *val);
                X64Asm::new(&mut self.buf).cvtsi2sd_r32(F_SCR0, SCR0);
                self.store_fp(dst, F_SCR0);
            }
            HirOp::BoxBool(val) => {
                self.load_gp(SCR0, *val);
                {
                    let mut a = X64Asm::new(&mut self.buf);
                    a.and32_ri(SCR0, 1);
                    a.mov_ri64(SCR1, VAL_ETAG_FALSE);
                    a.or_rr(SCR0, SCR1);
                }
                self.store_gp(dst, SCR0);
            }
            HirOp::TaggedIsNullish(val) => {
                self.test_nullish(*val);
                let mut a = X64Asm::new(&mut self.buf);
                a.setcc(Cc::B, SCR0);
                self.store_gp(dst, SCR0);
            }
            HirOp::ToTruthy(val) => {
                self.emit_to_truthy(dst, *val);
            }
            HirOp::GuardProtoEpoch { expected, deopt } => {
                let dlbl = self.alloc_deopt_stub(*deopt);
                let mut a = X64Asm::new(&mut self.buf);
                a.mov_rm32(SCR0, R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32);
                a.cmp32_ri(SCR0, *expected as i32);
                a.jcc(Cc::Ne, dlbl);
            }
            HirOp::SingleUnit { val, deopt } => self.emit_single_unit(dst, *val, *deopt),
            HirOp::GuardInlineAsciiStr { val, deopt } => self.emit_guard_inline_ascii_str(dst, *val, *deopt),
            HirOp::GuardObjShape {
                val,
                shape_id,
                min_inline_cap,
                deopt,
            } => {
                self.emit_guard_obj_shape(dst, *val, *shape_id, *min_inline_cap, *deopt, false);
            }
            HirOp::GuardTypedArray { val, kind, deopt } => {
                self.emit_guard_typed_array(dst, *val, *kind, *deopt);
            }
            HirOp::GuardPackedDoubleArr { val, deopt } => {
                self.emit_guard_packed_arr(dst, *val, 0, *deopt, false);
            }
            HirOp::GuardPackedValuesArr { val, deopt } => {
                self.emit_guard_packed_arr(dst, *val, 1, *deopt, false);
            }
            HirOp::LoadPackedDoubleElem { arr, idx, deopt } => {
                self.emit_load_packed_double_elem(dst, *arr, *idx, *deopt);
            }
            HirOp::StorePackedDoubleElem { arr, idx, val, deopt } => {
                self.emit_store_packed_double_elem(*arr, *idx, *val, *deopt);
            }
            HirOp::LoadArrayRef { arr, idx, deopt } => self.emit_load_array_ref(dst, *arr, *idx, *deopt),
            HirOp::LoadPackedValuesElem { arr, idx, deopt } => self.emit_load_packed_values_elem(dst, *arr, *idx, *deopt),
            HirOp::GuardNumericStorage { arr, writable, deopt } => self.emit_numeric_storage(dst, *arr, *writable, *deopt),
            HirOp::LoadNumericElem { arr, idx, deopt } => self.emit_numeric_element(dst, *arr, *idx, *deopt, false),
            HirOp::StoreIntegerElem { arr, idx, val, deopt } => self.emit_numeric_element(*val, *arr, *idx, *deopt, true),
            HirOp::LoadTaDataPtr { ta, deopt } => {
                self.emit_load_ta_data_ptr(dst, *ta, *deopt);
            }
            HirOp::GuardDoubleStorage { arr, writable, deopt } => {
                self.emit_double_storage(dst, *arr, *writable, *deopt);
            }
            HirOp::GuardRefStorage { val, deopt } => self.emit_guard_ref_storage(dst, *val, *deopt),
            HirOp::ArrOrTaLen(ta) => {
                self.load_gp(SCR0, *ta);
                let mut a = X64Asm::new(&mut self.buf);
                if matches!(self.hir.inst(*ta).op, HirOp::GuardRefStorage { .. }) {
                    a.mov_rm32(SCR0, SCR0, SVA_OFF_LEN as i32);
                } else {
                    a.mov32_rr(SCR0, SCR0);
                    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, 4); // CellHeader.extra == len
                }
                self.store_gp(dst, SCR0);
            }
            HirOp::LoadTaElemFast { data_ptr, idx, kind } => {
                self.emit_load_ta_elem_fast(dst, *data_ptr, *idx, *kind);
            }
            HirOp::SumU8RangeFast { data_ptr, len, final_backedge, deopt } => {
                self.emit_sum_u8_range_fast(dst, *data_ptr, *len, *final_backedge, *deopt);
            }
            HirOp::StoreTaElemFast { data_ptr, idx, val, kind, deopt } => {
                self.emit_store_ta_elem_fast(*data_ptr, *idx, *val, *kind, *deopt);
            }
            HirOp::LoadTypedArrayElem { ta, idx, kind, deopt } => {
                self.emit_load_typed_array_elem(dst, *ta, *idx, *kind, *deopt);
            }
            HirOp::StoreTypedArrayElem { ta, idx, val, kind, deopt } => {
                self.emit_store_typed_array_elem(*ta, *idx, *val, *kind, *deopt);
            }
            HirOp::StoreTaElemSilentOob { ta, idx, val, kind } => {
                self.emit_store_ta_elem_silent_oob(*ta, *idx, *val, *kind);
            }
            HirOp::DataViewGetU8 { dv, idx, deopt } => {
                self.emit_dataview_op(super::x86_64_dv::DvOp::GetU8, Some(dst), *dv, *idx, None, *deopt);
            }
            HirOp::DataViewGetU16Be { dv, idx, deopt } => {
                self.emit_dataview_op(super::x86_64_dv::DvOp::GetU16Be, Some(dst), *dv, *idx, None, *deopt);
            }
            HirOp::DataViewGetF64Be { dv, idx, deopt } => {
                self.emit_dataview_op(super::x86_64_dv::DvOp::GetF64Be, Some(dst), *dv, *idx, None, *deopt);
            }
            HirOp::DataViewSetU8 { dv, idx, val, deopt } => {
                self.emit_dataview_op(super::x86_64_dv::DvOp::SetU8, None, *dv, *idx, Some(*val), *deopt);
            }
            HirOp::DataViewSetU16Be { dv, idx, val, deopt } => {
                self.emit_dataview_op(super::x86_64_dv::DvOp::SetU16Be, None, *dv, *idx, Some(*val), *deopt);
            }
            HirOp::GuardBounds { idx, len, deopt } => {
                let dlbl = self.alloc_deopt_stub(*deopt);
                self.load_gp(SCR0, *idx);
                self.load_gp(SCR1, *len);
                let mut a = X64Asm::new(&mut self.buf);
                // Unsigned compare handles both `idx < 0` and `idx >= len` in ONE instruction!
                a.cmp32_rr(SCR0, SCR1);
                a.jcc(Cc::Ae, dlbl);
            }
            HirOp::GuardNativeFn {
                val,
                builtin_id,
                deopt,
            } => {
                self.emit_guard_native_fn(*val, *builtin_id, *deopt);
            }
            HirOp::GuardClosureFn { val, fn_id, deopt } => {
                self.emit_guard_closure_fn(*val, *fn_id, *deopt);
            }
            HirOp::IsClosureFn { val, fn_id } => {
                self.emit_is_closure_fn(dst, *val, *fn_id);
            }
            HirOp::ChargeCallFuel { count, deopt } => {
                self.emit_charge_call_fuel((*count).max(1) as i32, *deopt);
            }
            HirOp::Call { args, .. } if args.len() <= 64 => {
                self.emit_call(inst, #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] None);
            }
            HirOp::InlineStrLen(s) => {
                self.load_gp(SCR0, *s);
                {
                    let mut a = X64Asm::new(&mut self.buf);
                    a.mov32_rr(SCR0, SCR0);
                    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, 4); // CellHeader.extra == len
                }
                self.store_gp(dst, SCR0);
            }
            HirOp::InlineStrCharCode { str_val, idx } => {
                self.emit_inline_str_char_code(dst, *str_val, *idx);
            }
            HirOp::AsciiCodeToStr { code, deopt } => {
                let dlbl = self.alloc_deopt_stub(*deopt);
                self.load_gp(SCR0, *code);
                {
                    let mut a = X64Asm::new(&mut self.buf);
                    a.cmp32_ri(SCR0, 128);
                    a.jcc(Cc::Ae, dlbl);
                    a.mov_rm64(SCR1, R_VM, VM_OFF_ASCII_CHARS as i32);
                    a.mov_rm32_sib(SCR0, SCR1, SCR0, 4, 0);
                    a.test32_rr(SCR0, SCR0);
                    a.jcc(Cc::E, dlbl);
                    a.mov_ri64(SCR1, VAL_PTAG_STRING);
                    a.or_rr(SCR0, SCR1);
                }
                self.store_gp(dst, SCR0);
            }
            HirOp::LoadObjSlot { obj, slot } => self.emit_load_obj_slot(dst, *obj, *slot),
            HirOp::StoreObjSlotI32 { obj, slot, val, deopt } => self.emit_store_integer_field(*obj, *slot, *val, *deopt),
            HirOp::LoadObjSlotI32 { obj, slot, overflow, deopt } => self.emit_integer_field(dst, *obj, *slot, *overflow, *deopt),
            HirOp::LoadObjSlotF64 { obj, slot, deopt } => {
                self.emit_load_obj_slot_f64(dst, *obj, *slot, *deopt);
            }
            HirOp::GuardInlineSlots { val, slots, last, deopt } => {
                self.emit_inline_slots(dst, *val, *slots, Some(*last), *deopt);
            }
            HirOp::LoadObjSlotPoly { obj, slots, deopt } => {
                self.emit_inline_slots(dst, *obj, *slots, None, *deopt);
            }
            HirOp::LoadObjOverflowSlot { obj, ov_slot, deopt } => {
                self.emit_load_obj_overflow_slot(dst, *obj, *ov_slot, *deopt);
            }
            HirOp::LoadProtoMethodUpval {
                recv,
                callee_fn_id,
                holder_slot,
                holder_is_overflow,
                uv_idx,
                deopt,
            } => {
                self.emit_load_proto_method_upval(
                    dst,
                    *recv,
                    *callee_fn_id,
                    *holder_slot,
                    *holder_is_overflow,
                    *uv_idx,
                    *deopt,
                );
            }
            HirOp::AllocObjBuf { tid, deopt } => {
                self.emit_alloc_obj_buf(dst, *tid, *deopt);
            }
            HirOp::AllocArrBuf { tid, deopt } => {
                self.emit_alloc_arr_buf(dst, *tid, *deopt);
            }
            HirOp::AllocClosure { fn_id, num_upvals, deopt } => {
                self.emit_alloc_closure(dst, *fn_id, *num_upvals, *deopt);
            }
            HirOp::AllocClosure1 { fn_id, uv0, deopt } => {
                self.emit_alloc_closure1(dst, *fn_id, *uv0, *deopt);
            }
            HirOp::SetClosureUpval { closure, idx, val, deopt } => {
                self.emit_set_closure_upval(*closure, *idx, *val, *deopt);
            }
            HirOp::AllocArr { cap, deopt } => {
                self.emit_alloc_arr(dst, *cap, *deopt);
            }
            HirOp::AllocObj { cap, deopt } => {
                self.emit_alloc_helper(dst, *cap as u32, JitHelperId::SlowNewObject, *deopt);
            }
            HirOp::StoreCell { cell, val, deopt } => {
                self.emit_store_cell(*cell, *val, *deopt);
            }
            HirOp::ArrayPush { arr, val, deopt } => {
                self.emit_array_push(*arr, *val, *deopt);
            }
            HirOp::ArrayPushRet { arr, val, proto_epoch, deopt } => {
                self.emit_array_push_ret(dst, *arr, *val, *proto_epoch, *deopt);
            }
            HirOp::CallBuiltinOp { bid, args, dst_bc_reg, bc_pc, deopt } => {
                self.emit_call_builtin_op(dst, *bid, args, *dst_bc_reg, *bc_pc, *deopt);
            }
            HirOp::AllocCell { val, deopt } => {
                self.emit_alloc_cell(dst, *val, *deopt);
            }
            HirOp::DefineOwn { obj, key, val, flags, bc_pc, deopt } => {
                self.emit_define_own(*obj, *key, *val, *flags, *bc_pc, *deopt);
            }
            HirOp::StoreObjSlot { obj, slot, val, deopt } => {
                self.emit_store_obj_slot(*obj, *slot, *val, *deopt, None);
            }
            HirOp::StoreObjOverflowSlot { obj, ov_slot, val, deopt } => {
                self.emit_store_obj_overflow_slot(*obj, *ov_slot, *val, *deopt);
            }
            HirOp::F64Neg(v) => {
                self.load_fp(F_SCR0, *v);
                {
                    let mut a = X64Asm::new(&mut self.buf);
                    a.movq_gpr_xmm(SCR0, F_SCR0);
                    a.mov_ri64(SCR1, 1u64 << 63);
                    // 64-bit xor sign bit
                    a.buf.emit_bytes(&[0x4C, 0x31, 0xD8]); // xor rax, r11
                    a.movq_xmm_gpr(F_SCR0, SCR0);
                }
                self.store_fp(dst, F_SCR0);
            }
            HirOp::F64Sqrt(v) => {
                self.load_fp(F_SCR0, *v);
                X64Asm::new(&mut self.buf).sqrtsd(F_SCR0, F_SCR0);
                self.store_fp(dst, F_SCR0);
            }
            HirOp::F64Abs(v) => {
                self.load_fp(F_SCR0, *v);
                {
                    let mut a = X64Asm::new(&mut self.buf);
                    a.movq_gpr_xmm(SCR0, F_SCR0);
                    a.mov_ri64(SCR1, 0x7FFF_FFFF_FFFF_FFFF);
                    a.and_rr(SCR0, SCR1);
                    a.movq_xmm_gpr(F_SCR0, SCR0);
                }
                self.store_fp(dst, F_SCR0);
            }
            HirOp::F64Floor(v) => {
                self.emit_f64_floor(dst, *v);
            }
            HirOp::F64Min { a: va, b: vb } => {
                self.emit_f64_min_max(dst, *va, *vb, false);
            }
            HirOp::F64Max { a: va, b: vb } => {
                self.emit_f64_min_max(dst, *va, *vb, true);
            }
            HirOp::F64Cmp { op, a: va, b: vb } => {
                self.emit_f64_cmp(dst, *op, *va, *vb);
            }
            HirOp::I32Bin { op, a: va, b: vb } => {
                if let HirOp::ConstI32(imm) = self.hir.inst(*vb).op
                    && !matches!(op, IntBinOp::BitXor)
                {
                    self.emit_i32_imm(dst, *va, *op, imm);
                } else {
                    self.load_gp(SCR0, *va);
                    self.load_gp(SCR1, *vb);
                    match op {
                        IntBinOp::Add => X64Asm::new(&mut self.buf).add32_rr(SCR0, SCR1),
                        IntBinOp::Sub => X64Asm::new(&mut self.buf).sub32_rr(SCR0, SCR1),
                        IntBinOp::Mul => X64Asm::new(&mut self.buf).imul32_rr(SCR0, SCR1),
                        IntBinOp::BitAnd => X64Asm::new(&mut self.buf).and32_rr(SCR0, SCR1),
                        IntBinOp::BitOr => X64Asm::new(&mut self.buf).or32_rr(SCR0, SCR1),
                        IntBinOp::BitXor => X64Asm::new(&mut self.buf).xor32_rr(SCR0, SCR1),
                        IntBinOp::Shl | IntBinOp::Shr | IntBinOp::UShr => {
                            let mut a = X64Asm::new(&mut self.buf);
                            a.push(Gpr::Rcx);
                            a.mov32_rr(Gpr::Rcx, SCR1);
                            match op {
                                IntBinOp::Shl => a.shl32_cl(SCR0),
                                IntBinOp::Shr => a.sar32_cl(SCR0),
                                IntBinOp::UShr => a.shr32_cl(SCR0),
                                _ => unreachable!(),
                            }
                            a.pop(Gpr::Rcx);
                        }
                    }
                    self.store_gp(dst, SCR0);
                }
            }
            HirOp::I32BitNot(v) => {
                self.load_gp(SCR0, *v);
                X64Asm::new(&mut self.buf).not32(SCR0);
                self.store_gp(dst, SCR0);
            }
            HirOp::I32Cmp { op, a: va, b: vb } => {
                self.load_gp(SCR0, *va);
                self.load_gp(SCR1, *vb);
                let cc = match op {
                    CmpOp::Lt => Cc::L,
                    CmpOp::Le => Cc::Le,
                    CmpOp::Gt => Cc::G,
                    CmpOp::Ge => Cc::Ge,
                    CmpOp::Eq => Cc::E,
                    CmpOp::Neq => Cc::Ne,
                };
                let mut a = X64Asm::new(&mut self.buf);
                a.cmp32_rr(SCR0, SCR1);
                a.setcc(cc, SCR0);
                self.store_gp(dst, SCR0);
            }
            HirOp::GuardObjectEq { a, b, neq, deopt } => self.emit_object_eq(dst, *a, *b, *neq, *deopt),
            HirOp::TaggedStrictEq { a: va, b: vb } | HirOp::TaggedStrictNeq { a: va, b: vb } => {
                let is_neq = matches!(inst.op, HirOp::TaggedStrictNeq { .. });
                self.emit_tagged_strict_eq(dst, *va, *vb, is_neq);
            }
            HirOp::TaggedTypeOf(val) => {
                self.load_gp(SCR0, *val);
                self.emit_save_alloc_caller_gprs();
                {
                    let mut a = X64Asm::new(&mut self.buf);
                    a.mov_rr(Gpr::Rsi, SCR0);
                    a.mov_rr(Gpr::Rdi, R_VM);
                }
                self.emit_call_helper(JitHelperId::SlowTypeof);
                self.emit_restore_alloc_caller_gprs();
                self.store_gp(dst, Gpr::Rax);
            }
            HirOp::TaggedIsTypeOf { val, tag } => self.emit_tagged_is_typeof(dst, *val, *tag),
            HirOp::TaggedInstanceOf { lhs, rhs, inline_regs: _regs, deopt } => {
                #[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
                if *_regs != 0 {
                    let miss = self.alloc_deopt_stub(*deopt);
                    let mut a = X64Asm::new(&mut self.buf);
                    a.mov_rm64(SCR2, R_FP, FP_OFF_REGS as i32);
                    super::x86_64_baseline::guard_frames(&mut a, miss, 1, i32::from(*_regs), SCR2);
                }
                self.emit_tagged_instanceof(dst, *lhs, *rhs, *deopt, None);
            }
            HirOp::TaggedIn { key, obj, deopt } => {
                self.emit_tagged_bin_bool_helper(dst, *key, *obj, JitHelperId::SlowIn, *deopt);
            }
            HirOp::TaggedToNum { val, deopt } => {
                self.emit_tagged_to_num(dst, *val, *deopt);
            }
            HirOp::IterOpen { src, deopt } => self.emit_iter_open(dst, *src, *deopt),
            HirOp::IterNext { iter, next, deopt } => self.emit_iter_next(dst, *iter, *next, *deopt),
            HirOp::IterClose { iter, flags, deopt } => {
                self.emit_iter_close(*iter, *flags, *deopt);
            }
            HirOp::IsFastArray { val, deopt } => {
                self.emit_is_fast_array(dst, *val, *deopt);
            }
            HirOp::TaggedAdd { a: va, b: vb, deopt, .. } => {
                self.emit_tagged_add(dst, *va, *vb, *deopt);
            }
            HirOp::GetUpval(idx) => {
                if matches!(self.lir.val_loc[dst.0 as usize], Loc::RematUpval(_)) {
                    // Rematerialized on demand at each use (zero prologue work & zero RootSlot!).
                    return Ok(());
                }
                {
                    let mut a = X64Asm::new(&mut self.buf);
                    a.mov_rm32(SCR0, R_FP, FP_OFF_CLOSURE as i32);
                    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, (CL_OFF_UPVALS + (*idx as usize) * 4) as i32);
                }
                self.emit_unpack_sv_scr0();
                self.store_gp(dst, SCR0);
            }
            HirOp::LoadCell(cell) => {
                self.emit_load_cell(dst, *cell);
            }
            HirOp::GetLength { obj, deopt } => {
                self.emit_get_length(dst, *obj, *deopt);
            }
            HirOp::JoinStrings { a, separator, b, deopt } => {
                self.emit_join_strings(dst, *a, *separator, *b, *deopt);
            }
            HirOp::ConcatLength { a, b, deopt } => {
                self.emit_concat_length(dst, *a, *b, *deopt);
            }
            HirOp::GetById { obj, atom, ic, dst_bc_reg, bc_pc, post_pc, deopt } => {
                self.emit_get_by_id(dst, Some(*obj), *atom, *ic, Some((*dst_bc_reg, *bc_pc, *post_pc)), *deopt);
            }
            HirOp::PutById { obj, val, atom, ic, deopt } => {
                self.emit_put_by_id(*obj, *val, *atom, *ic, *deopt);
            }
            HirOp::GetGlobalById { atom, ic, deopt } => {
                self.emit_get_by_id(dst, None, *atom, *ic, None, *deopt);
            }
            HirOp::GetByVal { obj, key, deopt, .. } => {
                X64Asm::new(&mut self.buf).forget_replay();
                self.emit_get_by_val(dst, *obj, *key, *deopt);
            }
            HirOp::PutByVal { obj, key, val, deopt } => {
                self.emit_put_by_val(*obj, *key, *val, *deopt);
            }
            HirOp::CallProp {
                obj,
                atom,
                ic,
                args,
                dst_bc_reg,
                bc_pc,
                post_pc,
                deopt,
            } if args.len() <= 2 => {
                self.emit_call_prop(dst, *obj, *atom, *ic, args, *dst_bc_reg, *bc_pc, *post_pc, *deopt);
            }
            HirOp::Construct {
                callee,
                args,
                dst_bc_reg,
                bc_pc,
                post_pc,
                deopt,
            } if args.len() <= 64 => {
                self.emit_construct(dst, *callee, args, *dst_bc_reg, *bc_pc, *post_pc, *deopt);
            }
            HirOp::FuelCheck { target_pc, deopt } => {
                self.emit_fuel_check(*target_pc, *deopt);
            }
            HirOp::Deopt { deopt } => {
                let dlbl = self.alloc_deopt_stub(*deopt);
                X64Asm::new(&mut self.buf).jmp(dlbl);
            }
            // Cold / unspecialized opcodes deopt cleanly to `dispatch.c` via their attached `deopt` state.
            other => {
                if let Some(did) = crate::rules::inst_deopt_id(other) {
                    let dlbl = self.alloc_deopt_stub(did);
                    X64Asm::new(&mut self.buf).jmp(dlbl);
                } else {
                    return Err(format!("x86_64 backend unsupported non-deopt op: {other:?}"));
                }
            }
        }
        Ok(())
    }
}
