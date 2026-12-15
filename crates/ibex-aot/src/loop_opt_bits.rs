//! Integer representations for the uniform 32-bit cases of a typed chunk.

use crate::analyze::{DecodedOp, Inst, RegSet};
use std::collections::BTreeSet;
use std::fmt::Write;

/// @ref LLP 0031.012#recognition-and-exits — every consumer sees only the low 32 bits.
/// No carried definitions are allowed. The scalar tail defines observable live-outs.
pub(super) fn bitwise_cases(body: &[Inst], counter: u8, live_in: &BTreeSet<u8>) -> Option<String> {
    use DecodedOp::*;

    let (store, ops) = body.split_last()?;
    let PutByVal {
        obj: output,
        key,
        val,
    } = store.op
    else {
        return None;
    };
    if key != counter {
        return None;
    }

    let mut temps = RegSet::EMPTY;
    let mut masks = RegSet::EMPTY;
    let mut loaded = false;
    let mut bitwise = false;
    let mut code = String::new();
    for inst in ops {
        let dst = match inst.op {
            GetByVal { dst, obj, key } if key == counter => {
                loaded = true;
                writeln!(
                    code,
                    "        memcpy(&_bits{dst}, _tdp_{obj} + (size_t)_k * 4u, 4);"
                )
                .ok()?;
                dst
            }
            BitAnd { dst, a, b } | BitOr { dst, a, b } | BitXor { dst, a, b } => {
                for r in [a, b] {
                    if !temps.contains(r) {
                        if r == counter || !live_in.contains(&r) {
                            return None;
                        }
                        masks.insert(r);
                    }
                }
                let op = match inst.op {
                    BitAnd { .. } => '&',
                    BitOr { .. } => '|',
                    _ => '^',
                };
                bitwise = true;
                writeln!(code, "        _bits{dst} = _bits{a} {op} _bits{b};").ok()?;
                dst
            }
            LoadI32 { dst, imm } => {
                writeln!(code, "        _bits{dst} = {}u;", imm as u32).ok()?;
                dst
            }
            LoadI8 { dst, imm } => {
                writeln!(code, "        _bits{dst} = {}u;", imm as u32).ok()?;
                dst
            }
            _ => return None,
        };
        if live_in.contains(&dst) {
            return None;
        }
        temps.insert(dst);
    }
    if !loaded || !bitwise || !temps.contains(val) {
        return None;
    }

    let mut out = String::from("    case 5u: case 6u: { /* bitwise typed transform */\n");
    for r in masks.iter() {
        writeln!(
            out,
            "      const uint32_t _bits{r} = (uint32_t)js_to_i32(_d{r});"
        )
        .ok()?;
    }
    out.push_str("      for (uint32_t _k = _vi; _k < _vend; ++_k) {\n");
    for r in temps.iter() {
        writeln!(out, "        uint32_t _bits{r};").ok()?;
    }
    out.push_str(&code);
    writeln!(
        out,
        "        memcpy(_tdp_{output} + (size_t)_k * 4u, &_bits{val}, 4);"
    )
    .ok()?;
    out.push_str("      } break; }\n");
    Some(out)
}
