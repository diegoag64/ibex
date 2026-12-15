//! @ref LLP 0032.003#2.3 — enter an indexed loop at its sampled inner header.
use super::*;

fn get(a: &mut X64Asm<'_>, obj: u8, atom: u16, ic: u8, miss: Label) {
    a.mov_rm64(SCR0, REGS, offset(obj));
    a.mov_ri32(SCR2, i32::from(ic) * SIZE_PIC4 as i32);
    a.mov_ri32(Gpr::Rdi, i32::from(atom));
    call_vm_stub(a, JitStubId::GetById, SCR1);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, miss);
}

// Use the compact call ABI with the canonical caller frame. Its helper
// publishes the callee and meters entry, including pauses before the body.
fn call(a: &mut X64Asm<'_>, d: &DecodedInst, next: usize, miss: Label, exit: Label) -> Option<u8> {
    let (dst, recv, first, second, argc) = match d.op {
        Op::Call { dst, base, argc } if argc <= 8 => {
            a.mov_rm64(SCR0, REGS, offset(base));
            (dst, base.checked_add(1)?, None, None, argc)
        }
        Op::CallThis1 {
            dst,
            callee,
            this_r,
            a0,
        } => {
            a.mov_rm64(SCR0, REGS, offset(callee));
            (dst, this_r, Some(a0), None, 1)
        }
        Op::CallThis2 {
            dst,
            callee,
            this_r,
            a0,
            a1,
        } => {
            a.mov_rm64(SCR0, REGS, offset(callee));
            (dst, this_r, Some(a0), Some(a1), 2)
        }
        Op::CallProp2 {
            dst,
            obj,
            a0,
            a1,
            atom,
            ic,
        } => {
            get(a, obj, atom, ic, miss);
            (dst, obj, Some(a0), Some(a1), 2)
        }
        _ => return None,
    };
    a.mov_rr(Gpr::R9, SCR0);
    a.mov_rm32(SCR0, R_VM, VM_OFF_JIT_DEPTH as i32);
    a.cmp32_ri(SCR0, C_AOT_MAX_DEPTH as i32);
    a.jcc(Cc::Ae, miss);
    a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_FM_PTR);
    a.mov_rm64(SCR0, SCR0, FM_OFF_CODE as i32);
    a.add_ri32(SCR0, d.pc as i32);
    a.mov_mr64(R_VM, VM_OFF_CUR_IP as i32, SCR0);
    a.mov_rr(Gpr::Rdi, R_VM);
    a.mov_rr(Gpr::Rsi, R_FP);
    a.mov_rm64(Gpr::Rdx, Gpr::Rbp, OFF_FM_PTR);
    a.mov_ri32(Gpr::Rcx, d.pc as i32);
    a.mov_ri32(Gpr::R8, next as i32);
    a.mov_rm64(SCR0, REGS, offset(recv));
    a.mov_mr64(Gpr::Rsp, 0, SCR0);
    let (helper, index) = if let Some(r) = first {
        a.mov_rm64(SCR0, REGS, offset(r));
        a.mov_mr64(Gpr::Rsp, 8, SCR0);
        if let Some(r) = second {
            a.mov_rm64(SCR0, REGS, offset(r));
        }
        a.mov_mr64(Gpr::Rsp, 16, SCR0);
        (JitHelperId::CompactCallRegNoleaf, 24)
    } else {
        a.lea(SCR0, REGS, offset(recv) + 8);
        a.mov_mr64(Gpr::Rsp, 8, SCR0);
        (JitHelperId::CompactCallNoleaf, 16)
    };
    a.mov_ri32(SCR0, i32::from(argc));
    a.mov_mr64(Gpr::Rsp, index, SCR0);
    a.mov_ri32(SCR0, i32::from(dst));
    a.mov_mr64(Gpr::Rsp, index + 8, SCR0);
    a.lea(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    a.mov_mr64(Gpr::Rsp, index + 16, SCR0);
    a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_HELPERS as i32);
    a.mov_rm64(SCR1, SCR1, helper as i32 * 8);
    // A guest call can collect or change a view. Retire the indexed
    // stubs' four cached receivers before crossing that boundary.
    a.xor32_rr(SCR0, SCR0);
    for i in 0..4 {
        a.mov_mr32(Gpr::Rbp, OFF_TA_CACHE_0 - 24 * i, SCR0);
    }
    a.call_r(SCR1);
    a.cmp32_ri(SCR0, STATUS_BUDGET);
    a.jcc(Cc::E, exit);
    a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, exit);
    a.mov_rm64(R_CAGE, R_VM, VM_OFF_CAGE_BASE as i32);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    Some(dst)
}

// Only fixed, private views can use the indexed stubs. The stubs
// resolve the EPT handle and check the backing range on a cache miss.
fn view_offset(a: &mut X64Asm<'_>, obj: u8, miss: Label) {
    a.mov_rm64(SCR0, REGS, offset(obj));
    check_tag(a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, miss);
    a.mov32_rr(SCR2, SCR0);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, 0);
    a.and32_ri(SCR3, 0xff | FLAG_TA_AUTO_LEN | C_FLAG_FROZEN);
    a.cmp32_ri(SCR3, CELL_TYPED_ARRAY as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, TA_OFF_BUFFER as i32);
    a.test32_rr(SCR3, SCR3);
    a.jcc(Cc::E, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR3, 1, 0);
    a.and32_ri(SCR1, 0xff | FLAG_AB_RESIZABLE | FLAG_AB_SHARED);
    a.cmp32_ri(SCR1, CELL_ARRAY_BUFFER as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR3, 1, AB_OFF_EPT as i32);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, TA_OFF_EPT as i32);
    a.cmp32_rr(SCR1, SCR3);
    a.jcc(Cc::Ne, miss);
}

// A single straight-line path may touch the same receiver several
// times before a call. Keep separate key, bounds and data checks.
fn indexed(a: &mut X64Asm<'_>, obj: u8, key: u8, checked: &mut RegSet, miss: Label) {
    if checked.contains(obj) {
        a.mov_rm64(SCR0, REGS, offset(obj));
    } else {
        view_offset(a, obj, miss);
        checked.insert(obj);
    }
    a.mov_rm64(SCR1, REGS, offset(key));
    a.mov_ri64(SCR2, VAL_FIRST_TAG_BITS);
    a.cmp_rr(SCR1, SCR2);
    a.jcc(Cc::Ae, miss);
}

pub(super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    start: usize,
    last: usize,
) -> Option<CompiledCode> {
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let meta = view.function_meta(id)?;
    // An ordinary counted loop uses its own backedge. A hot inner
    // loop can instead enter the first enclosing unconditional loop.
    // Always start execution at the sampled instruction.
    let counted = matches!(code[last].op, Op::IncAndJLessN { .. });
    let (end, head) = if counted {
        (last, code[start].pc)
    } else {
        code.iter()
            .enumerate()
            .skip(last + 1)
            .take(256)
            .find_map(|(i, d)| match d.op {
                Op::Jmp { target } | Op::Jmp32 { target } if target < code[start].pc => {
                    Some((i, target))
                }
                _ => None,
            })?
    };
    let begin = code.binary_search_by_key(&head, |d| d.pc).ok()?;
    let body = &code[begin..=end];
    if body.len() > 256
        || !ordinary_frame(&meta)
        || body
            .iter()
            .filter(|d| matches!(d.op, Op::GetByVal { .. }))
            .count()
            < 2
        || (!counted && !body.iter().any(|d| matches!(d.op, Op::PutByVal { .. })))
        || !body.iter().any(|d| matches!(d.op, Op::Call { .. }))
        || !ibex_bc::decode::distinct_inline_caches(view.function_code(&meta)?, code)
        || std::env::var_os("IBEX_JIT_NO_INDEX_CALLS").is_some()
    {
        return None;
    }
    let mut b = Baseline::new(vm, module, view);
    b.prologue(true, false);
    b.set_metadata(id)?;
    let labels: Vec<_> = body.iter().map(|_| b.buf.new_label()).collect();
    let mut checked = RegSet::EMPTY;
    let mut joins = vec![false; body.len()];
    joins[start - begin] = true;
    for d in body {
        if let Some(pc) = d.op.jump_target()
            && let Ok(i) = body.binary_search_by_key(&pc, |d| d.pc)
        {
            joins[i] = true;
        }
    }
    let mut a = X64Asm::new(&mut b.buf);
    // Space below the typed array cache for all six outgoing arguments.
    a.sub_ri32(Gpr::Rsp, 32);
    a.jmp(labels[start - begin]);
    for (i, d) in body.iter().enumerate() {
        a.buf.bind(labels[i]);
        if joins[i] {
            checked = RegSet::EMPTY;
        }
        let miss = Baseline::emit_exit(a.buf, d.pc, b.deopt);
        b.exits += 1;
        if let Some(t) = d.op.jump_target() {
            let Ok(j) = body.binary_search_by_key(&t, |x| x.pc) else {
                let out = Baseline::exit_with_reason(a.buf, d.pc, b.deopt, JIT_EXIT_REASON_COLD_OP);
                a.jmp(out);
                continue;
            };
            if let Op::IncAndJLessN { ra, rb, .. } = d.op {
                if i + 1 != body.len() || ra == rb {
                    return None;
                }
                number(&mut a, ra, F_SCR0, miss);
                constant(&mut a, 1.0);
                a.addsd(F_SCR0, F_SCR1);
                number(&mut a, rb, F_SCR1, miss);
                let out = Baseline::exit_with_reason(a.buf, d.pc, b.deopt, JIT_EXIT_REASON_COLD_OP);
                a.ucomisd(F_SCR1, F_SCR0);
                a.jcc(Cc::Be, out);
                let refill = Baseline::exit_with_reason(a.buf, d.pc, b.deopt, JIT_EXIT_REASON_FUEL);
                charge_backedge(&mut a, refill);
                a.movsd_mr(REGS, offset(ra), F_SCR0);
                a.jmp(labels[j]);
                continue;
            }
            let taken = if j <= i { a.buf.new_label() } else { labels[j] };
            match d.op {
                Op::Jmp { .. } | Op::Jmp32 { .. } => {
                    if j > i {
                        a.jmp(taken)
                    }
                }
                Op::JLess { a: x, b: y, .. } | Op::JLessN { a: x, b: y, .. } => {
                    number(&mut a, x, F_SCR0, miss);
                    number(&mut a, y, F_SCR1, miss);
                    a.ucomisd(F_SCR1, F_SCR0);
                    a.jcc(Cc::A, taken);
                }
                Op::JStrictNeq { a: x, b: y, .. } | Op::JStrictEq { a: x, b: y, .. } => {
                    number(&mut a, x, F_SCR0, miss);
                    number(&mut a, y, F_SCR1, miss);
                    a.ucomisd(F_SCR0, F_SCR1);
                    a.jcc(Cc::P, miss);
                    a.jcc(
                        if matches!(d.op, Op::JStrictEq { .. }) {
                            Cc::E
                        } else {
                            Cc::Ne
                        },
                        taken,
                    );
                }
                Op::JStrictNeqI8 { a: x, imm, .. } | Op::JStrictEqI8 { a: x, imm, .. } => {
                    number(&mut a, x, F_SCR0, miss);
                    constant(&mut a, f64::from(imm));
                    a.ucomisd(F_SCR0, F_SCR1);
                    a.jcc(Cc::P, miss);
                    a.jcc(
                        if matches!(d.op, Op::JStrictEqI8 { .. }) {
                            Cc::E
                        } else {
                            Cc::Ne
                        },
                        taken,
                    );
                }
                Op::JTrue { cond, .. } | Op::JFalse { cond, .. } => {
                    let truth = u64::from(matches!(d.op, Op::JTrue { .. }));
                    a.mov_rm64(SCR0, REGS, offset(cond));
                    a.mov_ri64(SCR1, VAL_ETAG_FALSE | truth);
                    a.cmp_rr(SCR0, SCR1);
                    a.jcc(Cc::E, taken);
                    a.mov_ri64(SCR1, VAL_ETAG_FALSE | (truth ^ 1));
                    a.cmp_rr(SCR0, SCR1);
                    a.jcc(Cc::Ne, miss);
                }
                _ => return None,
            }
            if j > i {
                continue;
            }
            if !matches!(d.op, Op::Jmp { .. } | Op::Jmp32 { .. }) {
                a.jmp(*labels.get(i + 1)?);
            }
            a.buf.bind(taken);
            let refill = Baseline::exit_with_reason(a.buf, d.pc, b.deopt, JIT_EXIT_REASON_FUEL);
            charge_backedge(&mut a, refill);
            a.jmp(labels[j]);
            continue;
        }
        let dst = match d.op {
            Op::Call { .. }
            | Op::CallThis1 { .. }
            | Op::CallThis2 { .. }
            | Op::CallProp2 { .. } => {
                checked = RegSet::EMPTY;
                call(&mut a, d, body.get(i + 1)?.pc, miss, b.epilogue)?
            }
            Op::LoadThis(dst) => {
                a.mov_rm64(SCR0, R_FP, FP_OFF_THIS_VAL as i32);
                dst
            }
            Op::LoadI8 { dst, imm } => {
                a.mov_ri64(SCR0, f64::from(imm).to_bits());
                dst
            }
            Op::GetById { dst, obj, atom, ic } => {
                // An early exit in a sibling branch may have left this
                // site's cache empty. Probe a live cache for the same key.
                let ic = body[..i]
                    .iter()
                    .find_map(|di| match di.op {
                        Op::GetById { atom: key, ic, .. } if key == atom => Some(ic),
                        _ => None,
                    })
                    .unwrap_or(ic);
                get(&mut a, obj, atom, ic, miss);
                dst
            }
            Op::PutById { obj, val, ic, .. } => {
                a.mov_rm64(SCR0, REGS, offset(obj));
                a.mov_rm64(SCR3, REGS, offset(val));
                a.mov_ri32(SCR2, i32::from(ic) * SIZE_PIC4 as i32);
                call_vm_stub(&mut a, JitStubId::PutById, SCR1);
                a.test32_rr(SCR1, SCR1);
                a.jcc(Cc::E, miss);
                a.mov_rm32(SCR0, R_VM, VM_OFF_STATUS as i32);
                a.test32_rr(SCR0, SCR0);
                a.jcc(Cc::Ne, b.epilogue);
                continue;
            }
            Op::GetGlobalById { dst, atom, .. } => {
                let slot = code.iter().find_map(|op| match op.op {
                    Op::GetGlobalById { atom: k, ic, .. } if k == atom => {
                        forward::ObjectSlot::own(vm, module, id, ic)
                    }
                    _ => None,
                })?;
                slot.global(&mut a, miss);
                dst
            }
            Op::GetByVal { obj, key, dst } => {
                indexed(&mut a, obj, key, &mut checked, miss);
                call_vm_stub(&mut a, JitStubId::GetByVal, SCR2);
                a.test32_rr(SCR1, SCR1);
                a.jcc(Cc::E, miss);
                a.movq_xmm_gpr(F_SCR0, SCR0);
                canonical_bits(&mut a, F_SCR0);
                dst
            }
            Op::PutByVal { obj, key, val } => {
                indexed(&mut a, obj, key, &mut checked, miss);
                a.mov_rm64(SCR3, REGS, offset(val));
                call_vm_stub(&mut a, JitStubId::PutByVal, SCR2);
                a.test32_rr(SCR1, SCR1);
                a.jcc(Cc::E, miss);
                continue;
            }
            Op::GetLength { dst, obj } => {
                view_offset(&mut a, obj, miss);
                crate::arch::x86_64_mem::ept_entry(
                    &mut a,
                    ibex_heap::ept_core::EPT_KIND_BUFFER,
                    miss,
                );
                a.mov_rm32_sib(
                    SCR0,
                    R_CAGE,
                    SCR2,
                    1,
                    core::mem::offset_of!(ibex_heap::cell::TypedArrayCell, props) as i32,
                );
                a.test32_rr(SCR0, SCR0);
                a.jcc(Cc::Ne, miss);
                a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4);
                a.cvtsi2sd_r64(F_SCR0, SCR0);
                a.movq_gpr_xmm(SCR0, F_SCR0);
                dst
            }
            Op::AddI8N { dst, src, imm } => {
                number(&mut a, src, F_SCR0, miss);
                constant(&mut a, f64::from(imm));
                a.addsd(F_SCR0, F_SCR1);
                canonical_bits(&mut a, F_SCR0);
                dst
            }
            Op::Lt { dst, a: x, b: y }
            | Op::Ge { dst, a: x, b: y }
            | Op::Le { dst, a: x, b: y } => {
                number(&mut a, x, F_SCR0, miss);
                number(&mut a, y, F_SCR1, miss);
                if matches!(d.op, Op::Ge { .. }) {
                    a.ucomisd(F_SCR0, F_SCR1);
                } else {
                    a.ucomisd(F_SCR1, F_SCR0);
                }
                a.mov_ri64(SCR0, VAL_ETAG_FALSE);
                a.mov_ri64(SCR1, VAL_ETAG_TRUE);
                a.cmov64(
                    if matches!(d.op, Op::Lt { .. }) {
                        Cc::A
                    } else {
                        Cc::Ae
                    },
                    SCR0,
                    SCR1,
                );
                dst
            }
            Op::Mod { dst, a: x, b: y } => {
                a.mov_rm64(SCR0, REGS, offset(x));
                guard_index(&mut a, miss);
                a.mov32_rr(LIMIT, INDEX);
                a.mov_rm64(SCR0, REGS, offset(y));
                guard_index(&mut a, miss);
                a.test32_rr(INDEX, INDEX);
                a.jcc(Cc::E, miss);
                a.mov32_rr(SCR0, LIMIT);
                a.xor32_rr(SCR2, SCR2);
                a.buf.emit_bytes(&[0x41, 0xf7, 0xf0]); // div r8d, operands are nonnegative signed integers
                a.cvtsi2sd_r32(F_SCR0, SCR2);
                a.movq_gpr_xmm(SCR0, F_SCR0);
                dst
            }
            Op::MulN { dst, a: x, b: y } => {
                leaf::numeric_value(&mut a, &view, Op::Mul { dst, a: x, b: y }, REGS, miss)?
            }
            op => move_or_literal(&mut a, op)
                .or_else(|| leaf::numeric_value(&mut a, &view, op, REGS, miss))?,
        };
        checked.remove(dst);
        a.mov_mr64(REGS, offset(dst), SCR0);
    }
    b.finish(id)
}
