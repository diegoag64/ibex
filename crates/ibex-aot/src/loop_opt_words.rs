//! Nonnegative integer arithmetic in dense affine loops. JS shifts use
//! signed 32-bit operands, so even the intermediate values must fit.
//! @ref LLP 0004#implementation-status-2026-12-02 — continue at the first uncommitted iteration
use super::{Bound, Loop};
use crate::analyze::{DecodedOp::*, RegSet};
use std::fmt::Write;

#[path = "loop_opt_product.rs"]
mod product;

// Reserve headroom for sums and for a carried result on the next iteration.
const ELEMENT_MAX: u64 = (1 << 28) - 1;
const CARRY_MAX: u64 = (1 << 30) - 1;

// Try successively narrower invariant inputs. A bound for the carried
// values must be inductive. Index registers are intentionally unknown:
// the enclosing loop already proved the addresses and recovers cursors.
pub(super) fn emit(out: &mut String, plan: &Loop<'_>, cursors: RegSet, saved: RegSet) -> bool {
    if !plan
        .body
        .iter()
        .any(|i| matches!(i.op, ShrI8 { .. } | UShrI8 { .. }))
        || !plan
            .body
            .iter()
            .any(|i| matches!(i.op, Mul { .. } | MulN { .. }))
    {
        return false;
    }
    let mut inputs = plan.inputs.difference(cursors);
    inputs.remove(plan.counter);
    // The affine header guards the trip limit. Treat it as unknown in the
    // body, like the cursors, so it cannot enter the arithmetic proof.
    if let Bound::TopRegister { limit, .. } | Bound::BottomRegister { limit, .. } = plan.bound {
        inputs.remove(limit);
    }
    // If only carried values remain, changing the invariant limit has no effect.
    let min_bits = if inputs.difference(saved).is_empty() {
        16
    } else {
        8
    };
    for bits in (min_bits..=16).rev() {
        if let Some(code) = generate(plan, inputs, saved, (1 << bits) - 1) {
            out.push_str(&code);
            return true;
        }
    }
    false
}

fn generate(plan: &Loop<'_>, inputs: RegSet, saved: RegSet, limit: u64) -> Option<String> {
    let (store, body) = plan.body.split_last()?;
    let PutByVal { obj, val, .. } = store.op else {
        return None;
    };
    // Each operand fits 31 bits. Even a product or a shift by 31 fits u64.
    let mut max = [None; 256];
    let mut out = String::from("        do { /* bounded integer arithmetic */\n");
    for r in inputs.union(plan.written).iter() {
        if inputs.contains(r) {
            // Unsigned bit order rejects negatives (including -0), NaNs and
            // infinities before conversion, as it does for element loads.
            let bound = if saved.contains(r) { CARRY_MAX } else { limit };
            max[r as usize] = Some(bound);
            writeln!(
                out,
                "            if (!(r{r} <= f64_to_u64({bound}.0) && trunc(_d{r}) == _d{r})) break;
            uint32_t _u{r} = (uint32_t)_d{r};"
            )
            .ok()?;
        } else {
            writeln!(out, "            uint32_t _u{r};").ok()?;
        }
    }
    out.push_str("            for (; _i < _count; ++_i) {\n");
    let mut arithmetic = String::new();
    let mut loads = std::collections::BTreeMap::new();
    for inst in body {
        let at = inst.pc;
        let bound = |r: u8| max[r as usize];
        let (dst, upper, expr) = match inst.op {
            GetByVal { obj, dst, .. } => {
                // Repeated reads at the same address are identical until
                // the single final store, even with aliased arguments.
                let first = *loads.entry(plan.accesses[&at]).or_insert(at);
                if first == at {
                    writeln!(
                        out,
                        "                uint32_t _v{at};
                if (_kind{obj}) {{
                    uint32_t sv;
                    __builtin_memcpy(&sv, _data{obj} + (_key{at} + _i) * 4u, 4);
                    if ((sv & STAG_MASK) != STAG_SMI || (sv >> 3) > {ELEMENT_MAX}u) break;
                    _v{at} = sv >> 3;
                }} else {{
                    uint64_t _bits{at};
                    __builtin_memcpy(&_bits{at}, _data{obj} + (_key{at} + _i) * 8u, 8);
                    double _x{at} = u64_to_f64(_bits{at});
                    if (!(_bits{at} <= f64_to_u64({ELEMENT_MAX}.0) && trunc(_x{at}) == _x{at})) break;
                    _v{at} = (uint32_t)_x{at};
                }}"
                    )
                    .ok()?;
                }
                writeln!(arithmetic, "                _u{dst} = _v{first};").ok()?;
                max[dst as usize] = Some(ELEMENT_MAX);
                continue;
            }
            LoadZero(dst) => (dst, 0, "0u".to_owned()),
            LoadI32 { dst, imm } if imm >= 0 => (dst, imm as u64, format!("{imm}u")),
            LoadI8 { dst, imm } if imm >= 0 => (dst, imm as u64, format!("{imm}u")),
            Mov { dst, src } => {
                let Some(v) = bound(src) else {
                    max[dst as usize] = None;
                    continue;
                };
                (dst, v, format!("_u{src}"))
            }
            IncDec {
                dst,
                old: src,
                delta: imm,
            }
            | AddI8N { dst, src, imm }
                if imm >= 0 =>
            {
                let Some(v) = bound(src) else {
                    max[dst as usize] = None;
                    continue;
                };
                (dst, v + imm as u64, format!("_u{src} + {imm}u"))
            }
            BitAndI8N { dst, src, imm } if imm >= 0 => (
                dst,
                bound(src)?.min(imm as u64),
                format!("_u{src} & {imm}u"),
            ),
            BitAndU16N { dst, src, imm } => (
                dst,
                bound(src)?.min(u64::from(imm)),
                format!("_u{src} & {imm}u"),
            ),
            BitAnd { dst, a, b } => (dst, bound(a)?.min(bound(b)?), format!("_u{a} & _u{b}")),
            ShrI8 { dst, src, imm } | UShrI8 { dst, src, imm } if imm < 32 => {
                (dst, bound(src)? >> imm, format!("_u{src} >> {imm}u"))
            }
            ShlI8 { dst, src, imm } if imm < 32 => {
                (dst, bound(src)? << imm, format!("_u{src} << {imm}u"))
            }
            Add { dst, a, b } | AddN { dst, a, b } => {
                (dst, bound(a)? + bound(b)?, format!("_u{a} + _u{b}"))
            }
            Mul { dst, a, b } | MulN { dst, a, b } => {
                (dst, bound(a)? * bound(b)?, format!("_u{a} * _u{b}"))
            }
            _ => return None,
        };
        if upper > i32::MAX as u64 {
            return None;
        }
        max[dst as usize] = Some(upper);
        writeln!(arithmetic, "                _u{dst} = {expr};").ok()?;
    }
    // Only overwrite existing slots. A hole can invoke an inherited setter.
    // @ref LLP 0031.000#review-refinements — raw SMI stores cannot promote backing storage.
    let at = store.pc;
    if !loads.contains_key(&plan.accesses[&at]) {
        writeln!(
            out,
            "                if (_kind{obj}) {{
                    uint32_t old;
                    __builtin_memcpy(&old, _data{obj} + (_key{at} + _i) * 4u, 4);
                    if (old == SV_EMPTY) break;
                }}"
        )
        .ok()?;
    }
    // Delay pure arithmetic until every load has passed its guard.
    let stored_max = max[val as usize]?;
    for r in saved.iter() {
        if max[r as usize]? > CARRY_MAX {
            return None;
        }
    }
    out.push_str(&product::fuse(plan, inputs, saved, &loads).unwrap_or(arithmetic));
    if stored_max > ELEMENT_MAX {
        writeln!(
            out,
            "                if (_kind{obj} && _u{val} > {ELEMENT_MAX}u) break;"
        )
        .ok()?;
    }
    writeln!(
        out,
        "                if (_kind{obj}) {{
                    uint32_t sv = (_u{val} << 3) | STAG_SMI;
                    __builtin_memcpy(_data{obj} + (_key{at} + _i) * 4u, &sv, 4);
                }} else {{
                    double value = (double)_u{val};
                    __builtin_memcpy(_data{obj} + (_key{at} + _i) * 8u, &value, 8);
                }}"
    )
    .ok()?;
    for r in saved.iter() {
        // On a miss the original chunk continues at _i. Its addresses use
        // _key + _i and the proof excluded cursor-dependent arithmetic.
        writeln!(out, "                _d{r} = _last{r} = (double)_u{r};").ok()?;
    }
    out.push_str("            }\n        } while (0);\n");
    Some(out)
}
