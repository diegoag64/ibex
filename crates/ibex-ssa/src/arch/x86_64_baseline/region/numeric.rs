//! @ref LLP 0032.003#2.3 — OSR for counted typed array loops with a cold interpreter exit.

use super::*;
mod nested;
use crate::arch::x86_64_mem::{canonical_bits, typed_array_data};
use ibex_heap::cell::TypedArrayKind::{Float64, Int32, Uint32};
use ibex_heap::{CellHeader, CellKind, FLAG_AB_RESIZABLE, FLAG_AB_SHARED, FLAG_TA_AUTO_LEN};

// @ref LLP 0032.003#2.3 — the next reduction can finish before the
// next OSR poll. Limit the extension to two adjacent counted loops.
fn reduction_end(tail: &[DecodedInst], first: usize) -> Option<usize> {
    if first >= 96
        || !matches!(tail[first].op, Op::IncAndJLessN { ra, rb, .. } if ra != rb)
        || tail[..first]
            .iter()
            .any(|d| matches!(d.op, Op::IncAndJLessN { .. }))
    {
        return None;
    }
    let mut end = first;
    let mut found = 0;
    for (i, d) in tail.iter().enumerate().take(96).skip(first + 1) {
        if let Op::IncAndJLessN { target, ra, rb } = d.op {
            if target <= tail[end].pc || target >= d.pc || ra == rb {
                break;
            }
            end = i;
            found += 1;
            if found == 2 {
                break;
            }
        }
    }
    (end > first).then_some(end)
}

struct Selection {
    hot: Vec<bool>,
    arrays: Vec<u8>,
    alias: [u8; 256],
    reloaded: RegSet,
}

// Find paths that reach the final backedge without guest calls.
// Cold arms (including exits and nested loops) resume in the interpreter.
fn select(body: &[DecodedInst], nregs: u16, chain: bool) -> Option<Selection> {
    let n = body.len();
    let mut hot = vec![false; n];
    hot[n - 1] = true;
    for i in (0..n - 1).rev() {
        let op = body[i].op;
        let taken = op
            .jump_target()
            .filter(|&t| t > body[i].pc)
            .and_then(|t| body.binary_search_by_key(&t, |d| d.pc).ok())
            .is_some_and(|j| hot[j]);
        hot[i] = match op {
            Op::Jmp { .. } | Op::Jmp32 { .. } => taken,
            Op::Gt { .. } | Op::GetById { .. } | Op::IncAndJLessN { .. } if chain => hot[i + 1],
            Op::JFalse { .. } | Op::JStrictNeq { .. } if chain => taken || hot[i + 1],
            Op::JLess { .. }
            | Op::JLessN { .. }
            | Op::JStrictEqI8 { .. }
            | Op::JStrictNeqI8 { .. } => taken || hot[i + 1],
            Op::LoadI8 { .. }
            | Op::LoadZero(_)
            | Op::LoadConstF64 { .. }
            | Op::Mov { .. }
            | Op::GetByVal { .. }
            | Op::PutByVal { .. }
            | Op::AddI8N { .. }
            | Op::Add { .. }
            | Op::AddN { .. }
            | Op::Sub { .. }
            | Op::SubN { .. }
            | Op::Mul { .. }
            | Op::MulN { .. }
            | Op::Div { .. }
            | Op::DivN { .. }
            | Op::Mod { .. }
            | Op::GetGlobalById { .. }
            | Op::CallProp1 { .. } => hot[i + 1],
            _ => false,
        };
    }
    let mut reachable = vec![false; n];
    reachable[0] = true;
    let mut defs = RegSet::EMPTY;
    let mut arrays = Vec::new();
    let mut loads = 0;
    let mut stores = 0;
    for (i, d) in body.iter().enumerate() {
        hot[i] &= reachable[i];
        if !hot[i] {
            continue;
        }
        defs.union_with(op_use_def(d.op, nregs).1);
        if let Op::GetByVal { obj, .. } | Op::PutByVal { obj, .. } = d.op {
            if !arrays.contains(&obj) {
                arrays.push(obj);
            }
            if matches!(d.op, Op::PutByVal { .. }) {
                stores += 1;
            } else {
                loads += 1;
            }
        }
        if i + 1 == n {
            break;
        }
        if !matches!(d.op, Op::Jmp { .. } | Op::Jmp32 { .. }) {
            reachable[i + 1] = true;
        }
        if let Some(t) = d.op.jump_target() {
            if t <= d.pc && !matches!(d.op, Op::IncAndJLessN { .. } if chain) {
                return None;
            }
            if let Ok(j) = body.binary_search_by_key(&t, |d| d.pc) {
                reachable[j] = true;
            }
        }
    }
    if !hot[n - 1] || loads < 2 || stores == 0 || arrays.len() > 4 {
        return None;
    }
    // A temporary can copy a view before the key is computed. A Mov
    // suggests its source. At each use compare the actual two objects,
    // including across branches that could have bypassed the copy.
    let mut bases = std::array::from_fn(|r| r as u8);
    for reg in &mut arrays {
        if defs.contains(*reg) && !chain {
            let stable = body.iter().find_map(|d| match d.op {
                Op::Mov { dst, src } if dst == *reg && !defs.contains(src) => Some(src),
                _ => None,
            })?;
            bases[*reg as usize] = stable;
            *reg = stable;
        }
    }
    Some(Selection {
        hot,
        arrays,
        alias: bases,
        reloaded: if chain { defs } else { RegSet::EMPTY },
    })
}

fn number(a: &mut X64Asm<'_>, r: u8, out: Xmm, miss: Label) {
    a.mov_rm64(SCR0, REGS, offset(r));
    a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::Ae, miss);
    a.movq_xmm_gpr(out, SCR0);
}

fn constant(a: &mut X64Asm<'_>, x: f64) {
    a.mov_ri64(SCR0, x.to_bits());
    a.movq_xmm_gpr(F_SCR1, SCR0);
}

// Keep SCR2 as the view offset and SCR1 as the data pointer for the
// noncollecting loop. The buffer must still own the checked handle.
pub(super) fn fixed_view(a: &mut X64Asm<'_>, k: u8, miss: Label) {
    typed_array_data(a, k, miss);
    a.test_rr(SCR1, SCR1);
    a.jcc(Cc::E, miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 0);
    a.test32_ri(SCR0, C_FLAG_FROZEN | FLAG_TA_AUTO_LEN);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, TA_OFF_BUFFER as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, 0);
    a.and32_ri(SCR3, 0xff | FLAG_AB_RESIZABLE | FLAG_AB_SHARED);
    a.cmp32_ri(SCR3, CELL_ARRAY_BUFFER as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, AB_OFF_EPT as i32);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, TA_OFF_EPT as i32);
    a.cmp32_rr(SCR0, SCR3);
    a.jcc(Cc::Ne, miss);
}

// Cache only until the next interpreter exit. Property and unpack stubs
// cannot collect. Validate both logical length and backing byte range.
fn array_slot(a: &mut X64Asm<'_>, r: u8, k: u8, slot: i32, miss: Label) {
    a.mov_rm64(SCR0, REGS, offset(r));
    forward::untag_object(a, miss);
    a.mov32_rr(SCR2, SCR0);
    fixed_view(a, k, miss);
    a.mov_mr64(Gpr::Rbp, slot, SCR1);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, TA_OFF_BYTE_LEN as i32);
    a.shr32_imm(SCR1, if k == Float64 as u8 { 3 } else { 2 });
    a.cmp32_rr(SCR0, SCR1);
    a.jcc(Cc::A, miss);
    a.mov_mr32(Gpr::Rbp, slot + 8, SCR0);
}

pub(crate) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    pc: u32,
    snap: &FeedbackSnapshot,
) -> Option<CompiledCode> {
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let meta = view.function_meta(id)?;
    if meta.flags
        & (ibex_bc::FUNC_FLAG_CLASS_CTOR | ibex_bc::FUNC_FLAG_ASYNC | ibex_bc::FUNC_FLAG_GENERATOR)
        != 0
        || m.funcs.get(id as usize)?.code.is_null()
    {
        return None;
    }
    let start = code.binary_search_by_key(&(pc as usize), |d| d.pc).ok()?;
    let (prefix, tail) = code.split_at(start);
    let first = tail.iter().position(|d| {
        matches!(
            d.op,
            Op::Jmp { .. } | Op::Jmp32 { .. } | Op::IncAndJLessN { .. }
        ) && d.op.jump_target() == Some(pc as usize)
    })?;
    if !(4..=192).contains(&first) {
        return None;
    }
    // Sampled view kinds are a profitability hint only. The callback
    // path must recheck every live receiver after a guest call.
    if (!snap.param_ta_kinds.is_empty() || !snap.this_slot_ta_kinds.is_empty())
        && let Some(found) = nested::compile(vm, module, id, code, start, start + first)
    {
        return Some(found);
    }
    // Preserve the single-loop fast path. For a previously declined scan
    // allow adjacent reductions to share the sampled views and OSR entry.
    let (end, selected) = if let Some(one) = select(&tail[..=first], meta.num_regs, false) {
        (first, one)
    } else {
        let last = reduction_end(tail, first)?;
        if std::env::var_os("IBEX_JIT_NO_LOOP_MATH").is_some()
            || !ibex_bc::decode::distinct_inline_caches(view.function_code(&meta)?, code)
        {
            return None;
        }
        (last, select(&tail[..=last], meta.num_regs, true)?)
    };
    let Selection {
        hot,
        arrays,
        alias,
        reloaded,
    } = selected;
    let body = &tail[..=end];
    let chain = end != first;
    let fp = crate::snapshot::compiling_frame(vm, module, id)?;
    if fp.regs.is_null() {
        return None;
    }
    let mut bases = Vec::new();
    for &r in &arrays {
        if u16::from(r) >= fp.num_regs {
            return None;
        }
        // SAFETY: this is the current verified frame at an OSR poll. Only
        // use the sampled kind as a hint and guard the live view below.
        let raw = unsafe { *fp.regs.add(r as usize) };
        let off = raw as u32 as usize;
        if raw & VAL_PTAG_MASK != VAL_PTAG_OBJECT || off == 0 || off + 8 > vm.heap.cage_len() {
            return None;
        }
        // SAFETY: object values have aligned heap offsets. The cage check
        // above covers the eight-byte header and the compiler cannot GC.
        let h = unsafe { &*(vm.heap.cage_base().add(off) as *const CellHeader) };
        let k = h.aux() as u8;
        if h.kind() != Some(CellKind::TypedArray)
            || ![Int32 as u8, Uint32 as u8, Float64 as u8].contains(&k)
        {
            return None;
        }
        bases.push((k, OFF_TA_CACHE_0 - 24 * bases.len() as i32));
    }
    let mut b = Baseline::new(vm, module, view);
    b.prologue(true, false);
    if chain {
        b.set_metadata(id)?;
    }
    let labels: Vec<_> = body.iter().map(|_| b.buf.new_label()).collect();
    let start = Baseline::emit_exit(&mut b.buf, pc as usize, b.deopt);
    b.exits += 1;
    let mut a = X64Asm::new(&mut b.buf);
    for (&r, &(k, slot)) in arrays.iter().zip(&bases) {
        array_slot(&mut a, r, k, slot, start);
        // The last word of the per-view entry holds the exact receiver.
        // A temporary may be reused for another value between accesses.
        if reloaded.contains(r) {
            a.mov_rm64(SCR0, REGS, offset(r));
            a.mov_mr64(Gpr::Rbp, slot + 16, SCR0);
        }
    }
    for (i, d) in body.iter().enumerate() {
        a.buf.bind(labels[i]);
        let miss = Baseline::exit_with_reason(
            a.buf,
            d.pc,
            b.deopt,
            if hot[i] {
                JIT_EXIT_REASON_SPEC_GUARD
            } else {
                JIT_EXIT_REASON_COLD_OP
            },
        );
        b.exits += 1;
        if !hot[i] {
            a.jmp(miss);
            continue;
        }
        if i == end || matches!(d.op, Op::IncAndJLessN { .. }) {
            let loop_start = body
                .binary_search_by_key(&d.op.jump_target()?, |d| d.pc)
                .ok()?;
            let refill = Baseline::exit_with_reason(a.buf, d.pc, b.deopt, JIT_EXIT_REASON_FUEL);
            b.exits += 1;
            // A refill or the final fallthrough replays the original
            // branch. An earlier fallthrough commits the increment once
            // and continues without charging a backedge.
            if let Op::IncAndJLessN { ra, rb, .. } = d.op {
                number(&mut a, ra, F_SCR0, miss);
                constant(&mut a, 1.0);
                a.addsd(F_SCR0, F_SCR1);
                number(&mut a, rb, F_SCR1, miss);
                a.ucomisd(F_SCR1, F_SCR0);
                if i < end {
                    let done = a.buf.new_label();
                    a.jcc(Cc::P, miss);
                    a.jcc(Cc::Be, done);
                    charge_backedge(&mut a, refill);
                    a.movsd_mr(REGS, offset(ra), F_SCR0);
                    a.jmp(labels[loop_start]);
                    a.buf.bind(done);
                    a.movsd_mr(REGS, offset(ra), F_SCR0);
                    continue;
                }
                let done =
                    Baseline::exit_with_reason(a.buf, d.pc, b.deopt, JIT_EXIT_REASON_COLD_OP);
                b.exits += 1;
                a.jcc(Cc::Be, done);
                charge_backedge(&mut a, refill);
                a.movsd_mr(REGS, offset(ra), F_SCR0);
            } else {
                charge_backedge(&mut a, refill);
            }
            a.jmp(labels[loop_start]);
            continue;
        }
        let target = |pc| {
            body.binary_search_by_key(&pc, |d| d.pc)
                .map_or(miss, |i| labels[i])
        };
        let dst = match d.op {
            Op::Jmp { target: t } | Op::Jmp32 { target: t } => {
                a.jmp(target(t));
                continue;
            }
            Op::JLess {
                a: x,
                b: y,
                target: t,
            }
            | Op::JLessN {
                a: x,
                b: y,
                target: t,
            } => {
                number(&mut a, x, F_SCR0, miss);
                number(&mut a, y, F_SCR1, miss);
                a.ucomisd(F_SCR1, F_SCR0);
                a.jcc(Cc::A, target(t));
                continue;
            }
            Op::JFalse { cond, target: t } => {
                a.mov_rm64(SCR0, REGS, offset(cond));
                a.mov_ri64(SCR1, VAL_ETAG_FALSE);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::E, target(t));
                a.mov_ri64(SCR1, VAL_ETAG_TRUE);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::Ne, miss);
                continue;
            }
            Op::JStrictNeq {
                a: x,
                b: y,
                target: t,
            } => {
                number(&mut a, x, F_SCR0, miss);
                number(&mut a, y, F_SCR1, miss);
                a.ucomisd(F_SCR0, F_SCR1);
                a.jcc(Cc::P, target(t));
                a.jcc(Cc::Ne, target(t));
                continue;
            }
            Op::JStrictEqI8 {
                a: x,
                imm,
                target: t,
            }
            | Op::JStrictNeqI8 {
                a: x,
                imm,
                target: t,
            } => {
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
                    target(t),
                );
                continue;
            }
            Op::GetByVal { obj, key, .. } | Op::PutByVal { obj, key, .. } => {
                let base = alias[obj as usize];
                if base != obj {
                    a.mov_rm64(SCR0, REGS, offset(obj));
                    a.mov_rm64(SCR1, REGS, offset(base));
                    a.cmp_rr(SCR0, SCR1);
                    a.jcc(Cc::Ne, miss);
                }
                let (k, slot) = bases[arrays.iter().position(|&x| x == base)?];
                if reloaded.contains(obj) {
                    a.mov_rm64(SCR0, REGS, offset(obj));
                    a.mov_rm64(SCR1, Gpr::Rbp, slot + 16);
                    a.cmp_rr(SCR0, SCR1);
                    a.jcc(Cc::Ne, miss);
                }
                a.mov_rm64(SCR0, REGS, offset(key));
                guard_index(&mut a, miss);
                a.mov_rm32(SCR1, Gpr::Rbp, slot + 8);
                a.cmp32_rr(INDEX, SCR1);
                a.jcc(Cc::Ae, miss);
                a.mov_rm64(SCR2, Gpr::Rbp, slot);
                match d.op {
                    Op::PutByVal { val, .. } => {
                        if k == Float64 as u8 {
                            number(&mut a, val, F_SCR0, miss);
                            canonical_bits(&mut a, F_SCR0);
                            a.mov_mr64_sib(SCR2, INDEX, 8, 0, SCR0);
                        } else {
                            a.mov32_rr(LIMIT, INDEX);
                            a.mov_rm64(SCR0, REGS, offset(val));
                            guard_index(&mut a, miss);
                            a.mov_mr32_sib(SCR2, LIMIT, 4, 0, INDEX);
                        }
                        continue;
                    }
                    Op::GetByVal { dst, .. } => {
                        if k == Float64 as u8 {
                            a.mov_rm64_sib(SCR0, SCR2, INDEX, 8, 0);
                            a.movq_xmm_gpr(F_SCR0, SCR0);
                            canonical_bits(&mut a, F_SCR0);
                        } else {
                            a.mov_rm32_sib(SCR0, SCR2, INDEX, 4, 0);
                            if k == Int32 as u8 {
                                a.cvtsi2sd_r32(F_SCR0, SCR0);
                            } else {
                                a.cvtsi2sd_r64(F_SCR0, SCR0);
                            }
                            a.movq_gpr_xmm(SCR0, F_SCR0);
                        }
                        dst
                    }
                    _ => unreachable!(),
                }
            }
            Op::GetById { dst, obj, atom, ic } => {
                a.mov_rm64(SCR0, REGS, offset(obj));
                a.mov_ri32(SCR2, i32::from(ic) * SIZE_PIC4 as i32);
                a.mov_ri32(Gpr::Rdi, i32::from(atom));
                call_vm_stub(&mut a, JitStubId::GetById, SCR1);
                a.test32_rr(SCR1, SCR1);
                a.jcc(Cc::E, miss);
                dst
            }
            Op::GetGlobalById { dst, atom, .. } if chain => {
                // A later loop's initializer may have never run. Use an
                // earlier read of the same name only as a shape hint.
                let slot = prefix.iter().find_map(|d| match d.op {
                    Op::GetGlobalById { atom: k, ic, .. } if atom == k => {
                        forward::ObjectSlot::own(vm, module, id, ic)
                    }
                    _ => None,
                })?;
                a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
                a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
                a.or_rr(SCR0, SCR1);
                slot.read_value(&mut a, miss);
                dst
            }
            Op::GetGlobalById { dst, ic, .. } => {
                forward::ObjectSlot::own(vm, module, id, ic)?.global(&mut a, miss);
                dst
            }
            Op::CallProp1 {
                dst, obj, a0, ic, ..
            } => {
                let &IcHint::OwnNativeFn {
                    shape_id,
                    slot,
                    is_overflow: false,
                    builtin_id,
                } = snap.ic_hints.get(&ic)?
                else {
                    return None;
                };
                if builtin_id != BuiltinId::MathAbs as u32 {
                    return None;
                }
                a.mov_rm64(SCR0, REGS, offset(obj));
                forward::untag_object(&mut a, miss);
                forward::ObjectSlot {
                    shape: shape_id,
                    slot,
                }
                .read(&mut a, miss);
                guard_native_fn(&mut a, builtin_id, miss);
                number(&mut a, a0, F_SCR0, miss);
                a.mov_ri64(SCR1, i64::MAX as u64);
                a.and_rr(SCR0, SCR1);
                dst
            }
            Op::LoadI8 { dst, imm } => {
                a.mov_ri64(SCR0, f64::from(imm).to_bits());
                dst
            }
            Op::Mov { .. } | Op::LoadZero(_) => move_or_literal(&mut a, d.op)?,
            Op::AddI8N { dst, src, imm } => {
                number(&mut a, src, F_SCR0, miss);
                constant(&mut a, f64::from(imm));
                a.addsd(F_SCR0, F_SCR1);
                a.movq_gpr_xmm(SCR0, F_SCR0);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::Ae, miss);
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
                // Both inputs are exact nonnegative signed integers.
                // guard_index also excludes -0, and a zero divisor missed.
                a.buf.emit_bytes(&[0x41, 0xf7, 0xf0]); // div r8d
                a.cvtsi2sd_r32(F_SCR0, SCR2);
                a.movq_gpr_xmm(SCR0, F_SCR0);
                dst
            }
            op => leaf::numeric_value(
                &mut a,
                &view,
                match op {
                    Op::MulN { dst, a, b } => Op::Mul { dst, a, b },
                    Op::DivN { dst, a, b } => Op::Div { dst, a, b },
                    x => x,
                },
                REGS,
                miss,
            )?,
        };
        a.mov_mr64(REGS, offset(dst), SCR0);
    }
    b.finish(id)
}

// @ref LLP 0032.003#2.3 — a conditional projection can take a path
// entirely through field reads to a single push, skipping a computed arm.
fn projection(ops: &[DecodedInst]) -> Option<Vec<bool>> {
    let last = ops.last()?.pc;
    if !ops.iter().any(|d| matches!(d.op, Op::ArrayPush { .. })) {
        return None;
    }
    let mut hot = vec![false; ops.len()];
    let mut i = 0;
    let mut field = false;
    let mut pushed = false;
    let mut skipped = false;
    while i < ops.len() - 1 {
        hot[i] = true;
        let d = ops[i];
        let to = match d.op {
            Op::GetById { .. } if !pushed => {
                field = true;
                None
            }
            Op::JFalse { target, .. } if !pushed => {
                skipped = true;
                Some(target)
            }
            Op::JTrue { .. } | Op::Mov { .. } | Op::LoadCell { .. } if !pushed => None,
            Op::ArrayPush { .. } if !pushed && field && skipped => {
                pushed = true;
                None
            }
            Op::Jmp { target } | Op::Jmp32 { target } => Some(target),
            _ => return None,
        };
        i = if let Some(pc) = to {
            if pc <= d.pc || pc > last {
                return None;
            }
            ops.binary_search_by_key(&pc, |d| d.pc).ok()?
        } else {
            i + 1
        };
    }
    (pushed && std::env::var_os("IBEX_JIT_NO_SCAN_LOOP").is_none()).then_some(hot)
}

// A new result array starts with double storage. Its first non-numeric
// value needs the same four-slot allocation as dispatch. Restrict the
// transition to a nursery receiver, preserving both identity and flags.
fn project_push(a: &mut X64Asm<'_>, arr: u8, val: u8, miss: Label) {
    array(a, arr, miss);
    let usual = a.buf.new_label();
    let done = a.buf.new_label();
    a.test32_rr(SCR2, SCR2);
    a.jcc(Cc::Ne, usual);
    a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_NON_EXTENSIBLE | 0xffff_0000);
    a.jcc(Cc::Ne, usual);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
    a.mov32_rr(SCR2, SCR0);
    a.sub32_rr(SCR2, SCR1);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_SIZE as i32);
    a.cmp32_rr(SCR2, SCR1);
    a.jcc(Cc::Ae, miss);
    a.lea_sib(LIMIT, R_CAGE, SCR0, 1, 0);
    a.mov_rm32(SCR1, LIMIT, ARR_OFF_PROPS as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR0, LIMIT, ARR_OFF_PROTO as i32);
    a.mov_rm32(SCR1, R_VM, VM_OFF_ARRAY_PROTO as i32);
    a.cmp32_rr(SCR0, SCR1);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR0, R_VM, VM_OFF_ARRAY_PUSH_CLEAN_EPOCH as i32);
    a.mov_rm32(SCR1, R_VM, VM_OFF_PROTO_EPOCH as i32);
    a.cmp32_rr(SCR0, SCR1);
    a.jcc(Cc::Ne, miss);
    a.mov_rm64(SCR0, REGS, offset(val));
    a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::B, miss);
    call_vm_stub(a, JitStubId::PackSv, SCR1);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, miss);
    a.mov32_rr(Gpr::R10, SCR0);
    insert::value_storage(a, &[Gpr::R10], 0, miss);
    a.mov_mr32(LIMIT, ARR_OFF_STORAGE as i32, SCR0);
    a.mov_rm32(SCR1, LIMIT, 0);
    a.or32_ri(SCR1, (ElementsKind::PackedValues as u32) << 16);
    a.mov_mr32(LIMIT, 0, SCR1);
    a.mov_ri32(SCR0, 1);
    a.mov_mr32(LIMIT, 4, SCR0);
    a.jmp(done);
    a.buf.bind(usual);
    push_value(a, arr, val, miss);
    a.buf.bind(done);
}

// @ref LLP 0032.003#2.3 — dense reductions with a snapshotted length.
// Keep the two most local candidates in the existing backedge slots.
pub(super) fn reductions(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    sampled: Option<u32>,
) -> Option<[Option<Region>; 3]> {
    if !code.iter().any(|d| matches!(d.op, Op::In { .. }))
        || std::env::var_os("IBEX_JIT_NO_DENSE_REDUCE").is_some()
    {
        return None;
    }
    let view = vm.modules.get(module as usize)?.view();
    let meta = view.function_meta(id)?;
    let mut candidates = code.iter().enumerate().filter_map(|(end, di)| {
        let Op::IncAndJLessN { target, ra, rb } = di.op else {
            return None;
        };
        if target >= di.pc || target == 0 || sampled.is_some_and(|p| p as usize != target) {
            return None;
        }
        let start = code.binary_search_by_key(&target, |d| d.pc).ok()?;
        if !(4..=40).contains(&(end - start))
            || !code[..start]
                .iter()
                .rev()
                .take(3)
                .any(|d| matches!(d.op, Op::JLessN { target: t, .. } if t == target))
        {
            return None;
        }
        let body = &code[start..=end];
        let mut b = Baseline::new(vm, module, view);
        emit_reduce(
            &mut b,
            id,
            body,
            code.get(end + 1)?.pc,
            meta.num_regs,
            ra,
            rb,
        )?;
        Some((target as u32, b.finish(id)?))
    });
    let first = candidates.next()?;
    Some([None, Some(first), candidates.next()])
}

fn emit_reduce(
    b: &mut Baseline<'_>,
    id: u32,
    body: &[DecodedInst],
    next: usize,
    nregs: u16,
    index: u8,
    limit: u8,
) -> Option<()> {
    let [member, test, read, rest @ ..] = body else {
        return None;
    };
    let Op::In {
        dst: present,
        key,
        obj,
    } = member.op
    else {
        return None;
    };
    let Op::GetByVal {
        dst: item,
        key: i,
        obj: src,
    } = read.op
    else {
        return None;
    };
    if key != index
        || i != index
        || src != obj
        || index == limit
        || obj == index
        || obj == limit
        || !matches!(test.op, Op::JFalse { cond, .. } if cond == present)
    {
        return None;
    }
    let (tail, ops) = rest.split_last()?;
    // Only the selected, bounded forward path may omit an arm. Every
    // branch guards its direction before any skipped instruction.
    let path = projection(rest);
    if path.is_none() && body.len() > 25 {
        return None;
    }
    for di in &body[..body.len() - 1] {
        let (_, defs) = op_use_def(di.op, nregs);
        if [index, limit, obj].iter().any(|&r| defs.contains(r))
            || di
                .op
                .jump_target()
                .is_some_and(|t| t <= di.pc || t > tail.pc)
        {
            return None;
        }
    }
    b.prologue(false, false);
    if path.is_some() {
        b.set_metadata(id)?;
    }
    let mut a = X64Asm::new(&mut b.buf);
    let miss = resume_at(&mut a, b.done, member.pc);
    a.mov_rm64(SCR0, REGS, offset(limit));
    guard_index(&mut a, miss);
    a.mov32_rr(LIMIT, INDEX);
    a.mov_rm64(SCR0, REGS, offset(index));
    guard_index(&mut a, miss);
    a.cmp32_rr(INDEX, LIMIT);
    a.jcc(Cc::Ae, miss);
    array(&mut a, obj, miss);
    a.cmp32_rr(SCR2, LIMIT);
    a.jcc(Cc::B, miss);
    const BASE: Gpr = Gpr::R10;
    const KIND: Gpr = Gpr::Rcx;
    const {
        assert!(DA_OFF_DATA == SVA_OFF_DATA && DA_OFF_LEN == SVA_OFF_LEN);
    }
    a.mov32_rr(KIND, SCR1);
    a.shr32_imm(KIND, 16);
    a.cmp32_ri(KIND, ElementsKind::HoleyValues as i32);
    a.jcc(Cc::A, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, ARR_OFF_STORAGE as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR1, 1, SVA_OFF_LEN as i32);
    a.cmp32_rr(SCR0, LIMIT);
    a.jcc(Cc::B, miss);
    a.lea_sib(BASE, R_CAGE, SCR1, 1, SVA_OFF_DATA as i32);
    // The stubs in this loop preserve all four allocatable registers.
    let head = a.buf.new_label();
    let small = a.buf.new_label();
    let loaded = a.buf.new_label();
    a.buf.bind(head);
    a.test32_rr(KIND, KIND);
    a.jcc(Cc::Ne, small);
    a.mov_rm64_sib(SCR0, BASE, INDEX, 8, 0);
    a.jmp(loaded);
    a.buf.bind(small);
    a.mov_rm32_sib(SCR0, BASE, INDEX, 4, 0);
    a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
    a.jcc(Cc::E, miss);
    call_vm_stub(&mut a, JitStubId::UnpackSv, SCR1);
    a.buf.bind(loaded);
    a.mov_ri64(SCR1, VAL_ETAG_TRUE);
    a.mov_mr64(REGS, offset(present), SCR1);
    a.mov_mr64(REGS, offset(item), SCR0);
    let labels: Vec<_> = rest.iter().map(|_| a.buf.new_label()).collect();
    let target = |pc| {
        rest.binary_search_by_key(&pc, |d| d.pc)
            .ok()
            .map(|i| labels[i])
    };
    for (i, d) in ops.iter().enumerate() {
        a.buf.bind(labels[i]);
        if path.as_ref().is_some_and(|p| !p[i]) {
            continue;
        }
        let miss = resume_at(&mut a, b.done, d.pc);
        let dst = match d.op {
            Op::LoadCell { dst, cell } => {
                read_cell(&mut a, REGS, cell, miss);
                dst
            }
            Op::StrictEq { dst, a: x, b: y } | Op::StrictNeq { dst, a: x, b: y } => {
                a.mov_rm64(SCR0, REGS, offset(x));
                a.mov_rm64(SCR1, REGS, offset(y));
                call_vm_stub(&mut a, JitStubId::StrictEq, Gpr::Rdi);
                if matches!(d.op, Op::StrictNeq { .. }) {
                    a.mov_ri32(SCR1, 1);
                    a.xor32_rr(SCR0, SCR1);
                }
                a.mov_ri64(SCR1, VAL_ETAG_FALSE);
                a.or_rr(SCR0, SCR1);
                dst
            }
            Op::ArrayPush { arr, val } => {
                // A projection may also create the first value backing.
                // Full or old backing returns to the append before mutation.
                for (i, r) in [BASE, KIND, LIMIT].into_iter().enumerate() {
                    a.mov_mr64(Gpr::Rsp, 8 * i as i32, r);
                }
                if path.is_some() {
                    project_push(&mut a, arr, val, miss);
                } else {
                    push_value(&mut a, arr, val, miss);
                }
                for (i, r) in [BASE, KIND, LIMIT].into_iter().enumerate() {
                    a.mov_rm64(r, Gpr::Rsp, 8 * i as i32);
                }
                continue;
            }
            Op::GetById { dst, obj, ic, atom } => {
                a.mov_rm64(SCR0, REGS, offset(obj));
                if let Some(field) = forward::ObjectSlot::own(b.vm, b.module, id, ic) {
                    field.read_value(&mut a, miss);
                } else if path.is_some() {
                    a.mov_ri32(SCR2, i32::from(ic) * SIZE_PIC4 as i32);
                    a.mov_ri32(Gpr::Rdi, i32::from(atom));
                    call_vm_stub(&mut a, JitStubId::GetById, SCR1);
                    a.test32_rr(SCR1, SCR1);
                    a.jcc(Cc::E, miss);
                } else {
                    return None;
                }
                dst
            }
            Op::Gt { .. }
            | Op::Add { .. }
            | Op::AddN { .. }
            | Op::Sub { .. }
            | Op::SubN { .. }
            | Op::Mul { .. } => leaf::numeric_value(&mut a, &b.view, d.op, REGS, miss)?,
            Op::Jmp { target: t } | Op::Jmp32 { target: t } => {
                a.jmp(target(t)?);
                continue;
            }
            // @ref LLP 0032.003#2.3 — a folded comparison has no result
            // register. Both successors must be present in this reduction.
            Op::JStrictEq { target: t, .. } | Op::JStrictNeq { target: t, .. }
                if path.is_none() =>
            {
                super::pop::walk_branch(&mut a, d.op, target(t)?, miss);
                continue;
            }
            Op::JFalse { cond, target: t } | Op::JTrue { cond, target: t } => {
                if path.is_some() {
                    let accept = if matches!(d.op, Op::JFalse { .. }) {
                        target(t)?
                    } else {
                        labels[i + 1]
                    };
                    a.mov_rm64(SCR0, REGS, offset(cond));
                    for v in [VAL_ETAG_UNDEFINED, VAL_ETAG_FALSE, VAL_ETAG_NULL] {
                        a.mov_ri64(SCR1, v);
                        a.cmp_rr(SCR0, SCR1);
                        a.jcc(Cc::E, accept);
                    }
                    a.jmp(miss);
                    continue;
                }
                let take = u64::from(matches!(d.op, Op::JTrue { .. }));
                a.mov_rm64(SCR0, REGS, offset(cond));
                a.mov_ri64(SCR1, VAL_ETAG_FALSE | take);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::E, target(t)?);
                a.mov_ri64(SCR1, VAL_ETAG_FALSE | (take ^ 1));
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::Ne, miss);
                continue;
            }
            Op::JLess {
                a: x,
                b: y,
                target: t,
            }
            | Op::JLessN {
                a: x,
                b: y,
                target: t,
            } => {
                number(&mut a, x, F_SCR0, miss);
                number(&mut a, y, F_SCR1, miss);
                a.ucomisd(F_SCR1, F_SCR0);
                a.jcc(Cc::A, target(t)?);
                continue;
            }
            op => move_or_literal(&mut a, op)?,
        };
        a.mov_mr64(REGS, offset(dst), SCR0);
    }
    a.buf.bind(*labels.last()?);
    let finish = a.buf.new_label();
    let refill = resume_at(&mut a, b.done, tail.pc);
    a.add_ri32(INDEX, 1);
    a.cvtsi2sd_r32(F_SCR0, INDEX);
    a.cmp32_rr(INDEX, LIMIT);
    a.jcc(Cc::Ae, finish);
    charge_backedge(&mut a, refill);
    a.movsd_mr(REGS, offset(index), F_SCR0);
    a.jmp(head);
    a.buf.bind(finish);
    a.movsd_mr(REGS, offset(index), F_SCR0);
    a.mov_ri32(SCR0, next as i32);
    a.jmp(b.done);
    Some(())
}

#[cfg(test)]
mod tests {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    use std::sync::{Arc, Mutex};

    fn compare(src: &str, expected: &str) {
        compare_osr(src, expected, true);
    }

    fn compare_osr(src: &str, expected: &str, expect_osr: bool) {
        let bc = compile_source(src, &CompileOptions::default()).unwrap();
        for step in [4097, 16387, u64::MAX] {
            let run = |jit, stress| {
                let mut vm = Vm::new(VmConfig {
                    fuel_budget: step,
                    lockdown: false,
                    ..VmConfig::default()
                })
                .unwrap();
                let text = Arc::new(Mutex::new(String::new()));
                let log = text.clone();
                vm.print_sink = Some(Box::new(move |line| log.lock().unwrap().push_str(line)));
                vm.heap.gc_stress = stress;
                vm.state.gc_stress = u32::from(stress);
                if jit {
                    install_runtime_jit(&mut vm, CompileConfig::default(), 32);
                }
                let mut outcome = vm.run_module_stepped(bc.clone()).unwrap();
                let mut fuel = vec![];
                while matches!(outcome, RunOutcome::OutOfFuel) {
                    assert!(fuel.len() < 100);
                    fuel.push(vm.fuel_spent());
                    outcome = vm.resume_with_fuel(step).unwrap();
                }
                assert!(matches!(outcome, RunOutcome::Completed(_)));
                fuel.push(vm.fuel_spent());
                assert_eq!(&*text.lock().unwrap(), expected);
                if jit && step == u64::MAX && expect_osr {
                    assert!(vm.modules[0].jit_osr_fns.iter().any(|e| e.2.is_some()));
                }
                fuel
            };
            for stress in [false, true] {
                assert_eq!(run(true, stress), run(false, stress));
            }
        }
    }

    #[test]
    fn indexed_calls_recheck_views_and_charge_only_completed_iterations() {
        // Keep the caller beyond whole-function OSR's bytecode limit and
        // offset the first sample by a tick so it lands on a backedge.
        let src = r#"
          let calls=0;
          function add(i,j,x,y,a) {
              ++calls;
              if (calls===12000) a[0]=4;
              if (calls===15000) a[1]=5;
              return x+y;
          }
          function scan(size,f,a,x,y,out) {
              let n=size;
              if (n<0) { PADDING }
              let sum=0;
              for (let i=0;i<n.outer;++i) {
                  for (let j=0;j<size.inner;++j) {
                      let z=f(i,j,a[x],a[y],a);
                      a[out]=z;
                      sum+=z;
                  }
              }
              return sum;
          }
          const a=new Float64Array([1,2,3]);
          function pad(){} pad();
          print(scan({inner:6,outer:5000},add,a,0,1,2),calls,a[2]);
        "#
        .replace("PADDING", &"n+=1;".repeat(300));
        let enabled = std::env::var_os("IBEX_JIT_NO_INDEX_CALLS").is_none();
        compare_osr(&src, "189000 30000 9", enabled);
        // Check the high word of the NaN, including its sign, through
        // a second view of the same backing store.
        let nan = src
            .replace("return x+y;", "return 0;")
            .replace("a[out]=z;", "a[out]=z/z;")
            .replace("calls,a[2]);", "calls,new Uint32Array(a.buffer)[5]);");
        compare_osr(&nan, "0 30000 2146959360", enabled);
        let retaining = src
            .replace("let calls=0;", "let calls=0, saved;")
            .replace("a[0]=4;", "{ saved={view:a}; a[0]=4; }")
            .replace("calls,a[2]);", "calls,saved.view[2]);");
        compare_osr(&retaining, "189000 30000 9", enabled);
        let single = src
            .replace("let n=size;", "let n=size|0;")
            .replace("i<n.outer", "i<n")
            .replace("for (let j=0;j<size.inner;++j)", "let j=0;")
            .replace("{inner:6,outer:5000}", "30000");
        compare_osr(&single, "189000 30000 9", enabled);
        let throwing = src
            .replace("a[1]=5;", "throw 7;")
            .replace("print(scan", "try { print(scan")
            + " } catch(e) { print(e,calls,a[2]); }";
        compare_osr(&throwing, "7 15000 6", false);
    }

    #[test]
    fn loop_math_reductions_resume_on_refill_and_changed_view() {
        let source = r#"
          function scan(size,cut) {
              const n=size|0, m=n>>2;
              const x = new Float64Array(2*n);
              const left = {ids:new Uint32Array(n)}, right = {ids:new Uint32Array(n)};
              let box=left, min=Infinity, max=-Infinity;
              x[0]=NaN;
              x[1]=NaN;
              x[2]=1;
              x[3]=3;
              x[2*m-4]=-3.5;
              x[2*m-3]=2.5;
              for (let i=0;i<n;++i) {
                  const a=x[2*i], b=x[2*i+1];
                  if (a<min) min=a;
                  if (b>max) max=b;
                  if (i===cut) box=right;
                  box.ids[i]=i;
              }
              let best=Infinity, at=0;
              for (let i=0;i<m;++i) {
                  const d=x[2*i]-x[2*i+1];
                  if (d<best) { best=d; at=i; }
              }
              let count=0;
              for (let i=0;i<m;++i) {
                  if (i===at) continue;
                  const a=x[2*i], b=x[2*i+1];
                  if (b>a) ++count;
              }
              try { return [min,max,best,at,count,left.ids[n-1],right.ids[n-1]].join(','); }
              finally { x[0]=0; }
          }
        "#;
        compare_osr(
            &format!("{source} print(scan(18000,-1));"),
            "-3.5,3,-6,4498,1,17999,0",
            std::env::var_os("IBEX_JIT_NO_LOOP_MATH").is_none(),
        );
        // Switching between same-shape holders must replay the store
        // on the new buffer. This speculation miss retires the OSR entry.
        compare_osr(
            &format!("{source} print(scan(18000,17123));"),
            "-3.5,3,-6,4498,1,0,17999",
            false,
        );
    }

    #[test]
    fn conditional_backedge_and_integer_views() {
        compare(
            r#"
          function fill(n) {
            const x = new Uint32Array([0,1,2]), y = new Int32Array([0,1,2]);
            const z = new Int32Array(3);
            for (let i=0; i<n; ++i) {
              const k=x[i%3];
              if (y[k]===1 || z[k]!==-1) z[k]=i;
            }
            try { return z[0] + z[1] + z[2]; } finally { z[0]=0; }
          }
          print(fill(41000));
        "#,
            "122994",
        );
    }

    #[test]
    fn float_view_canonicalizes_nan_before_copying_its_bits() {
        let src = r#"
          function copy(n) {
            const x = new Float64Array(2), y = new Uint32Array([0,1]);
            const src = new Uint32Array(x.buffer);
            src[0] = 123;
            src[1] = 0x7ff80000;
            src[2] = 456;
            src[3] = 0xfff90000;
            const dst = new Float64Array(2);
            for(let i=0;i<n;++i) {
              const k = y[i%2];
              dst[k] = x[k];
            }
            const bits = new Uint32Array(dst.buffer);
            return bits[0] + bits[2] + (bits[1] === bits[3] ? 1 : 0);
          }
          print(copy(41000));
        "#;
        // The exception table makes SSA decline the second loop.
        compare(src, "1");
        let fallback = src
            .replace("return bits", "try { return bits")
            .replace("? 1 : 0);", "? 1 : 0); } finally { dst[0]=0; }");
        compare(&fallback, "1");
    }

    #[test]
    fn float_views_exit_to_cold_iteration_after_committing_stores() {
        compare(
            r#"
          function map(n) {
            const x = new Float64Array(41000), y = new Float64Array(41000);
            const dst = new Float64Array(41000);
            x[40000] = -12.25;
            y[40000] = 4;
            for(let i=0;i<n;i+=1) {
              const u = x[i] * 2 - y[i];
              const v = Math.abs(u);
              if (25<v) {
                for (const z of [1]) dst[i] = v+z;
              } else {
                dst[i] = v + 1;
              }
            }
            return dst[39999]+dst[40000]+dst[40999];
          }
          print(map(41000));
        "#,
            "31.5",
        );
    }
}
#[test]
fn dense_reductions_preserve_branch_values_and_resume_before_coercion() {
    super::tests::compare(
        r#"
          function range(a) {
            let max = a.reduce((x,v) => v > x ? v : x, -1);
            let min = a.reduce((x,v) => v < x ? v : x, max);
            return [min,max];
          }
          function show(a) {
            const bounds=range(a);
            print(bounds[0],bounds[1],1/bounds[0],1/bounds[1]);
          }
          for(let i=0;i<8;i++) show([2.5, 1, 7.25, -0]);
          show([0, -0]); show([-0, 0]); show([NaN, 1]); show([]);
          const a=[3, 5, 4], b=[2, 1, 8], c=[1,,7];
          let calls=0;
          a[1]={valueOf(){calls++; a[2]=9; return 6}};
          b[2]={valueOf(){calls++; throw "stop"}};
          show(a);
          try {show(b)} catch(e){print(e,calls)}
          show(c);
          Object.defineProperty(c,1,{get(){++calls;return -5;}});
          show(c);
          print(calls);
        "#,
        false,
    );
}

#[test]
fn dense_filter_resumes_with_the_partial_output_and_rechecks_properties() {
    super::tests::compare(
        r#"
          function keep(a,k) { return a.filter(v=>v.group===k); }
          let rows=[];
          for (let n=0;n<16;n++) rows.push({group:n%3?"x":"y",id:n});
          for (let j=0;j<6;j++) {
            let out=keep(rows,"x");
            print(out.length, out[2]===rows[4]);
          }
          let calls=0;
          Object.defineProperty(rows[5],"group",{ get(){
            ++calls;
            delete rows[8];
            rows[11].group="z";
            return "x";
          } });
          let out=keep(rows,"x");
          print(calls,out.length,out[3].id,out[out.length-1].id);
          const old=rows[1];
          Object.defineProperty(rows[13],"group",{get(){calls++;throw old}});
          try { keep(rows,"x"); } catch(e) {print(e===old,calls)}
        "#,
        false,
    );
}

#[test]
fn fast_array_prefix_preserves_sparse_and_conditional_projections() {
    // Each slow arm must resume after all preceding array writes.
    let src = r#"
        function project(rows) {
            return rows.map(row => row.prefix ? row.prefix + ':' + row.name : row.name);
        }
        let hits = 0;
        let xs = [{name:'a'}, {name:'b'}, {name:'c'}];
        for (let k=0; k<18; k++) print(project(xs).join('/'));
        xs[1].prefix = 'p';
        print(project(xs).join('/'));
        xs[1].prefix = false;
        Object.defineProperty(xs[1], 'name', { get(){ hits++; return 'getter'; } });
        print(project(xs).join('/'));
        let sparse = [xs[0], , xs[2]];
        const out = project(sparse);
        print(out.length, 1 in out, out.join('/'));
        print(project([{name:-0}, {name:1.75}]).join('/'), hits);
        let long = [xs[0], xs[2], xs[0], xs[2], xs[0], xs[2]];
        print(project(long).join('/'));
        let obj = {};
        let shared = project([{name:obj}, {name:obj}]);
        print(shared[0] === obj, shared[0] === shared[1]);
    "#;
    let installed = std::env::var_os("IBEX_JIT_NO_SCAN_LOOP")
        .is_none()
        .then_some(false);
    super::tests::compare_refill(src, installed, 2, 1);
}
