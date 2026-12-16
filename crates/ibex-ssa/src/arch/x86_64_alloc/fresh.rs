//! @ref LLP 0032.003#2.3 — initialize all captures before publishing a closure.
use super::*;

pub(super) fn header(a: &mut X64Asm<'_>, fn_id: u16, num_upvals: u8) {
    let w0 = ((CELL_CLOSURE as u64) | ((num_upvals as u64) << 16)) | ((fn_id as u64) << 32);
    a.mov_ri64(SCR1, w0);
    a.mov_mr64(SCR3, 0, SCR1);
    a.mov_rm32(SCR1, R_VM, VM_OFF_FUNCTION_PROTO as i32);
    a.mov_mr64(SCR3, 8, SCR1); // proto | instance_shape=0
    a.xor32_rr(SCR1, SCR1);
    a.mov_mr32(SCR3, 16, SCR1); // props = 0
    a.mov_rm32(SCR1, R_VM, VM_OFF_CUR_MODULE_ID as i32);
    a.mov_mr32(SCR3, 20, SCR1); // module_id
}

#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
#[cfg(test)]
thread_local! {
    pub(in crate::arch) static CELL_BATCH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(in crate::arch) static PREDICTED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    pub(in crate::arch) static GROUPED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
impl X64Emitter<'_> {
    pub(in crate::arch) fn fresh_closure(&mut self, ids: &[crate::hir::InstId]) -> Option<usize> {
        let inst = |i: &crate::hir::InstId| &self.hir.insts[i.0 as usize];
        let alloc = inst(ids.first()?);
        let HirOp::AllocClosure {
            fn_id,
            num_upvals,
            deopt,
        } = alloc.op
        else {
            return None;
        };
        if !(2..=24).contains(&num_upvals) || std::env::var_os("IBEX_JIT_NO_FRESH_GROUP").is_some()
        {
            return None;
        }
        let fills = ids.get(1..=usize::from(num_upvals))?;
        for (i, fill) in fills.iter().map(inst).enumerate() {
            let HirOp::SetClosureUpval {
                closure, idx, val, ..
            } = fill.op
            else {
                return None;
            };
            if fill.dead || closure != alloc.val || usize::from(idx) != i || val == closure {
                return None;
            }
        }
        // The uncommitted range is invisible to the collector.
        // PackSv does not collect and preserves the nursery offset in SCR2.
        // On any failure retry the original allocation with roots untouched.
        #[cfg(test)]
        GROUPED.set(true);
        let retry =
            self.alloc_deopt_stub_with_reason(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP);
        let size = (24 + i32::from(num_upvals) * 4 + 7) & !7;
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_mi(R_VM, VM_OFF_GC_STRESS as i32, 0);
        a.jcc(Cc::Ne, retry);
        a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
        a.lea(SCR1, SCR2, size);
        a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_END as i32);
        a.cmp_rr(SCR1, SCR3);
        a.jcc(Cc::A, retry);
        let local = std::env::var_os("IBEX_JIT_NO_CAPTURE_ARGS").is_none();
        for id in fills {
            let HirOp::SetClosureUpval { idx, val, .. } = self.hir.insts[id.0 as usize].op else {
                unreachable!()
            };
            if let crate::lir::Loc::RematUpval(uv) = self.lir.val_loc[val.0 as usize] {
                crate::arch::x86_64_baseline::region::captures::unboxed_capture(
                    &mut X64Asm::new(&mut self.buf),
                    uv,
                    retry,
                );
            } else {
                self.load_gp(SCR0, val);
                if matches!(self.hir.inst(val).op, HirOp::AllocCell { .. }) {
                    X64Asm::new(&mut self.buf).or32_ri(SCR0, SV_TAG_CELL);
                } else if local && matches!(self.hir.inst(val).op, HirOp::EntryReg(_)) {
                    // @ref LLP 0032.003#2.3 — uses predict the common tag only.
                    // Check each actual input and keep the generic packing
                    // stub on the cold path for all other tags.
                    let numeric = self.hir.insts.iter().any(|d| {
                        matches!(
                            d.op,
                            HirOp::GuardNum { val: v, .. } | HirOp::GetByVal { key: v, .. }
                                if v == val
                        )
                    });
                    let mut a = X64Asm::new(&mut self.buf);
                    #[cfg(test)]
                    PREDICTED.set(PREDICTED.get() | if numeric { 1 } else { 2 });
                    let slow = a.buf.new_label();
                    let ready = a.buf.new_label();
                    if numeric {
                        a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
                        a.cmp_rr(SCR0, SCR1);
                        a.jcc(Cc::Ae, slow);
                        crate::arch::x86_64_vm_stubs::pack_number(&mut a, SCR3, retry);
                        a.mov32_rr(SCR0, SCR3);
                    } else {
                        crate::arch::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
                        a.jcc(Cc::Ne, slow);
                    }
                    a.buf.bind(ready);
                    a.buf.set_section(Section::Far);
                    a.buf.bind(slow);
                    self.emit_pack_sv_scr0();
                    let mut a = X64Asm::new(&mut self.buf);
                    a.test32_rr(SCR1, SCR1);
                    a.jcc(Cc::E, retry);
                    a.jmp(ready);
                    a.buf.set_section(Section::Hot);
                } else {
                    self.emit_pack_sv_scr0();
                    let mut a = X64Asm::new(&mut self.buf);
                    a.test32_rr(SCR1, SCR1);
                    a.jcc(Cc::E, retry);
                }
            }
            X64Asm::new(&mut self.buf).mov_mr32_sib(
                R_CAGE,
                SCR2,
                1,
                CL_OFF_UPVALS as i32 + i32::from(idx) * 4,
                SCR0,
            );
        }
        let mut a = X64Asm::new(&mut self.buf);
        a.lea_sib(SCR3, R_CAGE, SCR2, 1, 0);
        header(&mut a, fn_id, num_upvals);
        a.lea(SCR1, SCR2, size);
        a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
        a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR2);
        self.store_gp(alloc.val, SCR0);
        Some(1 + fills.len())
    }
}

// @ref LLP 0032.003#2.3 — the baseline and SSA emitters reserve the same
// contiguous cells. No call or exit is possible between reservation and fill.
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
pub(in crate::arch) fn reserve_cells(
    a: &mut X64Asm<'_>,
    count: usize,
    miss: crate::arch::Label,
) -> bool {
    const SIZE: i32 = size_of::<ibex_heap::UpvalCell>() as i32;
    a.movzx_rm8(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR1, SCR0, SIZE * count as i32);
    a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR1, SCR2);
    a.jcc(Cc::A, miss);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
    // @ref LLP 0032.003#2.3 — only pointer destinations are assigned
    // between fills. F_SCR0 keeps both words, including the zero padding.
    const _: () = assert!(size_of::<ibex_heap::UpvalCell>() == 16 && UPVAL_OFF_VALUE == 8);
    let wide = count >= 2 && std::env::var_os("IBEX_JIT_NO_WIDE_CELLS").is_none();
    if wide {
        a.load_empty_cell(F_SCR0);
    } else {
        a.mov_ri32(SCR1, CELL_UPVAL_CELL as i32);
        a.mov_ri32(SCR2, SV_UNDEFINED_BITS as i32);
    }
    a.mov_ri64(SCR3, VAL_PTAG_CELL);
    a.or_rr(SCR3, SCR0);
    wide
}

// SCR0 is the first offset. SCR3 advances one tagged reference per cell.
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
pub(in crate::arch) fn init_cell(a: &mut X64Asm<'_>, i: usize, wide: bool) {
    const SIZE: i32 = size_of::<ibex_heap::UpvalCell>() as i32;
    let off = SIZE * i as i32;
    if wide {
        a.movdqu_mr_sib(R_CAGE, SCR0, 1, off, F_SCR0);
    } else {
        a.mov_mr64_sib(R_CAGE, SCR0, 1, off, SCR1);
        a.mov_mr64_sib(R_CAGE, SCR0, 1, off + UPVAL_OFF_VALUE as i32, SCR2);
    }
    if i != 0 {
        a.add_ri32(SCR3, SIZE);
    }
}

#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
impl X64Emitter<'_> {
    pub(in crate::arch) fn empty_cell(&self, inst: &crate::hir::HirInst) -> Option<ValId> {
        let HirOp::AllocCell { val, .. } = inst.op else {
            return None;
        };
        (!inst.dead
            && matches!(
                self.hir.inst(val).op,
                HirOp::ConstTagged(VAL_ETAG_UNDEFINED)
            ))
        .then_some(val)
    }

    pub(in crate::arch) fn empty_cells(&mut self, ids: &[crate::hir::InstId]) -> Option<usize> {
        let inst = |id: &crate::hir::InstId| &self.hir.insts[id.0 as usize];
        let val = self.empty_cell(inst(ids.first()?))?;
        if std::env::var_os("IBEX_JIT_NO_EMPTY_CELLS").is_some() {
            return None;
        }
        let n = ids
            .iter()
            .take(8)
            .map(inst)
            .take_while(|i| self.empty_cell(i) == Some(val))
            .count();
        #[cfg(test)]
        CELL_BATCH.set(CELL_BATCH.get().max(n));
        let miss = self.buf.new_label();
        let done = self.buf.new_label();
        let wide = reserve_cells(&mut X64Asm::new(&mut self.buf), n, miss);
        for (i, c) in ids[..n].iter().map(inst).enumerate() {
            init_cell(&mut X64Asm::new(&mut self.buf), i, wide);
            self.store_gp(c.val, SCR3);
        }
        X64Asm::new(&mut self.buf).jmp(done);
        // Keep the original per-instruction roots and deopts on failure.
        self.buf.bind(miss);
        for c in ids[..n].iter().map(inst) {
            let HirOp::AllocCell { val, deopt } = c.op else {
                unreachable!()
            };
            self.emit_alloc_cell(c.val, val, deopt);
        }
        self.buf.bind(done);
        Some(n)
    }
}

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
#[test]
fn empty_cell_literal_preserves_padding_and_neighboring_words() {
    let mut buf = crate::arch::CodeBuf::new();
    let mut a = X64Asm::new(&mut buf);
    a.push(R_CAGE);
    a.mov_rr(R_CAGE, Gpr::Rdx);
    a.mov_ri32(SCR0, 8);
    a.xor32_rr(SCR3, SCR3);
    for i in 0..8 {
        if i % 4 == 0 {
            a.load_empty_cell(F_SCR0);
        }
        init_cell(&mut a, i, true);
    }
    a.pop(R_CAGE);
    a.xor32_rr(SCR0, SCR0);
    a.ret();
    let mut engine = crate::driver_jit::JitEngine::new(crate::CompileConfig::default());
    let entry = engine.publish_code(&buf.finish().unwrap().0).unwrap();
    let mut words = [u64::MAX; 18];
    let mut expected = words;
    for cell in expected[1..17].as_chunks_mut::<2>().0 {
        cell[0] = u64::from(CELL_UPVAL_CELL);
        cell[1] = u64::from(SV_UNDEFINED_BITS);
    }
    // SAFETY: the published leaf uses only the third argument, with space
    // for the eight cells and a canary on either side. The engine owns it.
    unsafe { entry(std::ptr::null_mut(), std::ptr::null_mut(), words.as_mut_ptr()) };
    assert_eq!(words, expected);
}
