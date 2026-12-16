//! Integer representations for the uniform 32-bit cases of a typed chunk.

use crate::analyze::{DecodedOp, Inst, RegSet};
use std::collections::BTreeSet;
use std::fmt::Write;

/// @ref LLP 0031.012#exact-word-arithmetic — only low bits escape each chunk.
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
    let mut transformed = false;
    // |Number| < 2^width before reduction modulo 2^32. Invariants may be
    // fractional or nonfinite, so only bitwise operators can consume them.
    let mut widths = [0u8; 256];
    let mut code = String::new();
    for inst in ops {
        let mut width = 32;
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
            Add { dst, a, b } | AddN { dst, a, b } | Sub { dst, a, b } | SubN { dst, a, b } => {
                let (x, y) = (widths[a as usize], widths[b as usize]);
                if x == 0 || y == 0 || x.max(y) >= 53 {
                    return None;
                }
                width = x.max(y) + 1;
                let op = if matches!(inst.op, Add { .. } | AddN { .. }) {
                    '+'
                } else {
                    '-'
                };
                writeln!(code, "        _bits{dst} = _bits{a} {op} _bits{b};").ok()?;
                transformed = true;
                dst
            }
            LoadZero(dst) => {
                writeln!(code, "        _bits{dst} = 0u;").ok()?;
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
            _ => {
                let mut operand = |r| {
                    if !temps.contains(r) {
                        if r == counter || !live_in.contains(&r) {
                            return None;
                        }
                        masks.insert(r);
                    }
                    Some(format!("_bits{r}"))
                };
                let (dst, expr) = match inst.op {
                    BitAnd { dst, a, b } => (dst, format!("{} & {}", operand(a)?, operand(b)?)),
                    BitOr { dst, a, b } => (dst, format!("{} | {}", operand(a)?, operand(b)?)),
                    BitXor { dst, a, b } => (dst, format!("{} ^ {}", operand(a)?, operand(b)?)),
                    BitNot { dst, src } => (dst, format!("~{}", operand(src)?)),
                    BitAndI8N { dst, src, imm } => {
                        (dst, format!("{} & {}u", operand(src)?, imm as u32))
                    }
                    BitAndU16N { dst, src, imm } => (dst, format!("{} & {imm}u", operand(src)?)),
                    Shl { dst, a, b } => {
                        (dst, format!("{} << ({} & 31u)", operand(a)?, operand(b)?))
                    }
                    Shr { dst, a, b } => (
                        dst,
                        format!("(int32_t){} >> ({} & 31u)", operand(a)?, operand(b)?),
                    ),
                    UShr { dst, a, b } => {
                        (dst, format!("{} >> ({} & 31u)", operand(a)?, operand(b)?))
                    }
                    ShlI8 { dst, src, imm } => (dst, format!("{} << {}u", operand(src)?, imm & 31)),
                    ShrI8 { dst, src, imm } => {
                        (dst, format!("(int32_t){} >> {}u", operand(src)?, imm & 31))
                    }
                    UShrI8 { dst, src, imm } => {
                        (dst, format!("{} >> {}u", operand(src)?, imm & 31))
                    }
                    _ => return None,
                };
                writeln!(code, "        _bits{dst} = {expr};").ok()?;
                transformed = true;
                dst
            }
        };
        if live_in.contains(&dst) {
            return None;
        }
        temps.insert(dst);
        widths[dst as usize] = width;
    }
    if !loaded || !transformed || !temps.contains(val) {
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
