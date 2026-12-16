//! Frame-free entry to a countdown loop whose entire carried state fits in arguments.
//! @ref LLP 0004#implementation-status-2026-12-02 — resume with only the uncommitted suffix
use super::{Bound, detect, emit_array_guard, emit_ranges, words};
use crate::analyze::{DecodedOp::*, FuncAnalysis, op_use_def};
use crate::emit::EmitCtx;
use std::fmt::Write;

pub(crate) fn helpers(
    out: &mut String,
    analyses: &[Option<FuncAnalysis>],
    prefix: &str,
) -> Vec<(u32, u16, u16)> {
    analyses
        .iter()
        .flatten()
        .filter_map(|fa| {
            out.push_str(&helper(fa, prefix)?);
            Some((fa.fn_id, fa.meta.num_params, fa.meta.num_regs))
        })
        .take(4)
        .collect()
}

fn helper(fa: &FuncAnalysis, prefix: &str) -> Option<String> {
    let arity = fa.meta.num_params;
    if !(4..=8).contains(&arity)
        || !fa.has_loops
        || fa.meta.num_regs > 24
        || arity > fa.meta.num_regs
        || !fa.handlers.is_empty()
        || fa.meta.flags
            & (ibex_bc::FUNC_FLAG_ASYNC
                | ibex_bc::FUNC_FLAG_GENERATOR
                | ibex_bc::FUNC_FLAG_NEEDS_ARGC
                | ibex_bc::FUNC_FLAG_CLASS_CTOR)
            != 0
    {
        return None;
    }
    let top = fa.insts.len().checked_sub(6)?;
    let Ret(result) = fa.insts.last()?.op else {
        return None;
    };
    let plan = detect(fa, top)?;
    if !matches!(plan.bound, Bound::Countdown) {
        return None;
    }
    let prelude = &fa.insts[..top.checked_sub(plan.body.len() + 1)?];
    let Jmp { target } = fa.insts[prelude.len()].op else {
        return None;
    };
    if target != fa.insts[top].pc || prelude.len() > 12 {
        return None;
    }

    let n = plan.counter;
    let mut state = plan.written.intersect(fa.live_in[top]);
    if !state.contains(result) || !state.difference(plan.inputs).is_empty() {
        return None;
    }
    state.insert(n);
    // Re-entering the ordinary function with advanced arguments must reconstruct
    // all invariants. Its prefix may neither consume nor replace a carried value.
    if state.iter().any(|r| u16::from(r) >= arity) {
        return None;
    }
    for inst in prelude {
        let (uses, defs) = op_use_def(inst.op, fa.meta.num_regs);
        if !uses.union(defs).intersect(state).is_empty() {
            return None;
        }
    }
    let id = fa.fn_id;
    let mut out = format!(
        "static inline __attribute__((unused)) int {prefix}_word_call_{id}(VmState *vm, uint8_t *cage, const Pic4 *ics, uint32_t *fuel, uint64_t *ret, uint64_t *resume, uint64_t tv"
    );
    for r in 0..arity {
        write!(out, ", uint64_t a{r}").ok()?;
    }
    out.push_str(") {\n    do {\n");
    for r in 0..arity {
        writeln!(out, "        uint64_t r{r} = a{r};").ok()?;
    }
    for r in arity..fa.meta.num_regs {
        writeln!(out, "        uint64_t r{r} = ETAG_UNDEFINED;").ok()?;
    }
    for inst in prelude {
        match inst.op {
            LoadThis(dst) => writeln!(out, "        r{dst} = tv;").ok()?,
            Mov { dst, src } => writeln!(out, "        r{dst} = r{src};").ok()?,
            GetById { dst, obj, ic, .. } => {
                writeln!(
                    out,
                    "        {{ const PicEntry *e = ics[{ic}].entries;
          if ((r{obj} & PTAG_MASK) != PTAG_OBJECT) break;
          const uint8_t *p = cage + (uint32_t)r{obj}; uint64_t h; memcpy(&h, p, 8);
          if ((uint8_t)h != CELL_OBJECT || !e->shape_id || e->shape_id != (uint32_t)(h >> 32) ||
              (e->kind_epoch & 255u) != PIC_OWN_INLINE || e->slot >= (uint16_t)(h >> 16)) break;
          if (!inline_read_own_slot(cage, p, (uint16_t)(h >> 16), e->slot, &r{dst})) break; }}"
                )
                .ok()?;
            }
            BitAndU16N { dst, src, imm } => writeln!(
                out,
                "        if (r{src} >= FIRST_TAG_BITS) break;
        r{dst} = f64_to_u64((double)(js_to_i32(u64_to_f64(r{src})) & {imm}u));"
            )
            .ok()?,
            ShrI8 { dst, src, imm } if imm < 32 => writeln!(
                out,
                "        if (r{src} >= FIRST_TAG_BITS) break;
        r{dst} = f64_to_u64((double)(js_to_i32(u64_to_f64(r{src})) >> {imm}u));"
            )
            .ok()?,
            _ => return None,
        }
    }

    for r in plan.inputs.iter() {
        writeln!(
            out,
            "        if (r{r} >= FIRST_TAG_BITS) break; double _d{r} = u64_to_f64(r{r});"
        )
        .ok()?;
    }
    writeln!(
        out,
        "        if (!(_d{n} >= 1.0 && _d{n} <= 2147483647.0 && trunc(_d{n}) == _d{n})) break;
        uint32_t _count = (uint32_t)_d{n}, _i = 0;
        if (*fuel <= _count + 1u) break;"
    )
    .ok()?;

    for r in plan.arrays.iter() {
        emit_array_guard(&mut out, r, plan.written_arrays.contains(r), true);
    }
    let cursors = emit_ranges(&mut out, n, &plan.accesses);
    let mut saved = state.difference(cursors);
    if cursors.contains(result) {
        return None;
    }

    saved.remove(n);
    for r in saved.iter() {
        writeln!(out, "        double _last{r};").ok()?;
    }
    if !words::emit(&mut out, &plan, cursors, saved) {
        return None;
    }
    writeln!(
        out,
        "        if (!_i) break;
        *fuel -= _i;
        if (_i == _count) {{ *ret = f64_to_u64(_last{result}); --*fuel; return 1; }}"
    )
    .ok()?;
    // Only the final store commits an iteration. No allocation, callback or
    // budget poll can intervene before the normal call publishes this frame.
    for r in 0..arity {
        let expr = if r == u16::from(n) {
            "f64_to_u64((double)(_count - _i))".to_owned()
        } else if saved.contains(r as u8) {
            format!("f64_to_u64(_last{r})")
        } else if cursors.contains(r as u8) {
            format!("f64_to_u64(_d{r} + _i)")
        } else {
            format!("a{r}")
        };
        writeln!(out, "        resume[{r}] = {expr};").ok()?;
    }
    out.push_str("        return -1;\n    } while (0); return 0;\n}\n");
    Some(out)
}

pub(crate) fn emit(out: &mut String, ctx: &EmitCtx<'_>, argc: u8, base: u8, dst: u8) -> bool {
    let prefix = ctx.prefix;
    let mut any = false;
    for &(id, arity, regs) in ctx.hints.word_calls {
        if arity != u16::from(argc) {
            continue;
        }
        if !any {
            out.push_str("              int _word = 0;\n");
            any = true;
        }
        let _ = write!(out,
            "              if (_cfid == {id}u && vm->funcs[{id}u].aot_fn == {prefix}_fn_{id} &&
                  vm->funcs[{id}u].code && !vm->gc_stress && vm->aot_depth < IBEX_AOT_MAX_DEPTH &&
                  fp + 1 < vm->frames_end && vm->reg_stack_end - (fp->regs + fp->num_regs) >= {regs})
                  _word = {prefix}_word_call_{id}(vm, cage, vm->funcs[{id}u].ics, &budget, &r{dst}, fp->regs + fp->num_regs"
        );
        for r in 1..=argc + 1 {
            let _ = write!(out, ", r{}", u16::from(base) + u16::from(r));
        }
        out.push_str(");\n");
    }
    if any {
        out.push_str("              if (_word == 1) _called = 1; else {\n");
    }
    any
}
