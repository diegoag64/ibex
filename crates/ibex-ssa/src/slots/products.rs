//! @ref LLP 0032.003#2.2 — exact arithmetic on nonnegative integers.
use crate::hir::{
    HirFunction, HirOp::*, IntBinOp, NumBinOp, Repr, Terminator::*, ValId, ValueType,
};

// Reserve two high bits on scalar inputs and one on the running total.
// These are hypotheses checked at entry, never assumed from a sample.
const INPUT_MAX: i32 = i32::MAX / 4;
const TOTAL_MAX: i32 = i32::MAX / 2;
const INT: ValueType = ValueType::UNBOXED_I32;

/// Called only after bind_integer_loop proves the two-block loop and identifies an entry recovery map.
pub(super) fn lower(hir: &mut HirFunction, body: usize, exit: u32) {
    if hir.insts.len() > 512
        || !hir.blocks[body].insts.iter().any(|id| {
            let i = &hir.insts[id.0 as usize];
            !i.dead
                && matches!(
                    i.op,
                    F64Bin {
                        op: NumBinOp::Mul,
                        ..
                    }
                )
        })
        || std::env::var_os("IBEX_JIT_NO_INTEGER_PRODUCTS").is_some()
    {
        return;
    }
    // Avoid adding guards to a loop whose accumulator cannot stay integral.
    let mut candidate = hir.clone();
    if specialize(&mut candidate, body, exit).is_some() {
        *hir = candidate;
    }
}

// The result of every supported operation remains in [0, upper]. A signed
// overflow or an unknown bound stops propagation. JS masks shift counts.
fn upper_bound(
    h: &HirFunction,
    op: IntBinOp,
    a: ValId,
    b: ValId,
    upper: &[Option<i32>],
) -> Option<i32> {
    let x = upper[a.0 as usize];
    let y = upper[b.0 as usize];
    let shift = if let ConstI32(n) = h.inst(b).op {
        Some(n & 31)
    } else {
        None
    };
    match op {
        IntBinOp::BitAnd => y.or(x),
        IntBinOp::Shr | IntBinOp::UShr => Some(x? >> shift?),
        IntBinOp::Shl => i32::try_from(i64::from(x?) << shift?).ok(),
        IntBinOp::Add => x?.checked_add(y?),
        _ => None,
    }
}

fn specialize(hir: &mut HirFunction, body: usize, exit: u32) -> Option<()> {
    let Jump {
        target, ref args, ..
    } = hir.blocks[0].term
    else {
        return None;
    };
    let hd = target.0 as usize;
    let Branch {
        ref then_args,
        else_bb,
        ..
    } = hir.blocks[hd].term
    else {
        return None;
    };
    let Return(h) = hir.blocks[else_bb.0 as usize].term else {
        return None;
    };
    let pi = hir.blocks[hd].params.iter().position(|v| *v == h)?;
    let qi = then_args.iter().position(|v| *v == h)?;
    let p = hir.blocks[body].params[qi];
    let seed = args[pi];
    let (uses, terms) = hir.value_use_counts();
    if uses[h.0 as usize] != 0
        || terms[h.0 as usize] != 2
        || terms[p.0 as usize] != 0
        || uses[p.0 as usize] != 1
        || [h, p, seed]
            .into_iter()
            .any(|v| hir.val_ty(v).repr != Repr::F64)
    {
        return None;
    }
    let mut upper = vec![None; hir.val_to_inst.len()];
    let mut ints = vec![None; hir.val_to_inst.len()];
    let mut replace = vec![None; hir.val_to_inst.len()];
    // Prove by induction. Accept only if the computed backedge value fits
    // this same interval and the sole use of the body parameter is rewritten.
    upper[p.0 as usize] = Some(TOTAL_MAX);
    ints[p.0 as usize] = Some(p);
    // @ref LLP 0032.003#2.2 — both halves use the same ToInt32.
    // Keep the original double for ordinary arithmetic and snapshots.
    let reuse = std::env::var_os("IBEX_JIT_NO_FACTOR_GUARD").is_none();
    let mut factors = vec![None; hir.val_to_inst.len()];
    let mut consumed = false;
    for bi in [0, body] {
        let bb = hir.blocks[bi].id;
        let ids = std::mem::take(&mut hir.blocks[bi].insts);
        for id in ids {
            let ix = id.0 as usize;
            let ins = &hir.insts[ix];
            if ins.dead {
                continue;
            }
            let out = ins.val.0 as usize;
            let pc = ins.bc_pc;
            match ins.op {
                ConstI32(n) if n >= 0 => upper[out] = Some(n),
                F64ToI32(v)
                    if bi == 0 && matches!(hir.inst(v).op, GuardNum{deopt,..} if deopt == exit) =>
                {
                    if let Some(first) = factors[v.0 as usize] && reuse {
                        replace[out] = Some(first);
                        hir.insts[ix].dead = true;
                    } else {
                        factors[v.0 as usize] = Some(ins.val);
                        hir.insts[ix].op = GuardUnsignedInt {
                            val: v,
                            max: INPUT_MAX,
                            deopt: exit,
                            truncate: reuse,
                        };
                    }
                    upper[out] = Some(INPUT_MAX);
                }
                I32ToF64(v) => {
                    upper[out] = upper[v.0 as usize];
                    ints[out] = Some(v);
                }
                F64ToI32(v) if ints[v.0 as usize].is_some() => {
                    replace[out] = ints[v.0 as usize];
                    upper[out] = upper[v.0 as usize];
                    hir.insts[ix].dead = true;
                }
                I32Bin { op, a, b } => upper[out] = upper_bound(hir, op, a, b, &upper),
                F64Bin { op, a, b } if bi == body => {
                    consumed |= a == p || b == p;
                    let x = upper[a.0 as usize]?;
                    let y = upper[b.0 as usize]?;
                    let (op, max) = match op {
                        NumBinOp::Add => (IntBinOp::Add, x.checked_add(y)?),
                        NumBinOp::Mul => (IntBinOp::Mul, x.checked_mul(y)?),
                        _ => return None,
                    };
                    let a = ints[a.0 as usize]?;
                    let b = ints[b.0 as usize]?;
                    let v = hir.emit(bb, pc, INT, I32Bin { op, a, b });
                    hir.insts[ix].op = I32ToF64(v);
                    ints[out] = Some(v);
                    upper[out] = Some(max);
                }
                LoadNumericElem { arr, idx, deopt } if bi == body => {
                    let checked = hir.emit(bb, pc, INT, LoadNumericElem { arr, idx, deopt });
                    hir.insts[ix].op = I32ToF64(checked);
                    ints[out] = Some(checked);
                    upper[out] = Some(ibex_value::SMI_MAX);
                }
                _ => {}
            }
            hir.blocks[bi].insts.push(id);
        }
    }
    let Jump { ref args, .. } = hir.blocks[body].term else {
        return None;
    };
    let next = args[pi];
    let I32ToF64(new) = hir.inst(next).op else {
        return None;
    };
    if !consumed || upper[next.0 as usize]? > TOTAL_MAX {
        return None;
    }
    let init = hir.emit(
        hir.blocks[0].id,
        hir.deopts[exit as usize].bc_pc,
        INT,
        GuardUnsignedInt {
            val: seed,
            max: TOTAL_MAX,
            truncate: false,
            deopt: exit,
        },
    );
    let Jump { ref mut args, .. } = hir.blocks[0].term else {
        unreachable!()
    };
    args[pi] = init;
    let Jump { ref mut args, .. } = hir.blocks[body].term else {
        unreachable!()
    };
    args[pi] = new;
    hir.blocks[hd].param_types[pi] = INT;
    hir.blocks[body].param_types[qi] = INT;
    for v in [h, p] {
        let ix = hir.inst(v).id.0 as usize;
        hir.insts[ix].ty = INT;
    }
    crate::rules::apply_replacements(hir, &replace);
    // Exit materialization boxes signed integers as exact numbers. No
    // widening instruction is needed solely for a recovery map.
    for d in &mut hir.deopts {
        for (_, v) in &mut d.reg_map {
            if let I32ToF64(i) = hir.insts[hir.val_to_inst[v.0 as usize].0 as usize].op
                && i.0 as usize >= upper.len()
            {
                *v = i;
            }
        }
    }
    crate::rules::eliminate_dead_insts(hir);
    Some(())
}

#[cfg(all(test, feature = "jit", unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
#[test]
fn guarded_products_replay_at_entry_and_after_an_overwrite() {
    let source = r#"
        "use strict";
        function mix(left, right, i, j, count, factor, total) {
          const a = left.src, b = right.dst, scale = factor & 63;
          while (--count >= 0) {
            const chunk = a[i] & 255;
            i++;
            const term = chunk * scale + b[j] + total;
            total = (term >> 10) + ((term & 15) * scale);
            b[j++] = term & 1023;
          }
          return total;
        }
        const a = [1, 2, 3], b = [0, 0, 0];
        let sum = 0;
        for (let r = 0; r < 40; ++r)
          sum += mix({src:a}, {dst:b}, 0, 0, 3, 5, 1);
        const same = [1, 123, 3];
        sum += mix({src:same}, {dst:same}, 0, 0, 3, 12, 4);
        const f = [4, 3.75, -1.5];
        sum += mix({src:a}, {dst:f}, 0, 0, 3, 7, 42);
        const z = mix({src:a}, {dst:b}, 0, 0, 0, 1, -0);
        sum += 1/z === -Infinity ? 4 : -5000;
        // Cross each entry bound separately before combining them.
        if (mix({src:a}, {dst:[0]}, 0, 0, 1, 0x20000003, 1) !== 12) throw 1;
        if (mix({src:a}, {dst:[0]}, 0, 0, 1, 3, 0x40000002) !== 1048591) throw 2;
        sum += mix({src:a}, {dst:b}, 0, 0, 3, 0x20000003, 0x40000002);
        globalThis.result = sum + f[2] + b[1] + same[0];
    "#;
    super::check_storage_case(source, 2530.0, |hir| {
        hir.insts
            .iter()
            .any(|i| !i.dead && matches!(i.op, GuardUnsignedInt { max: TOTAL_MAX, .. }))
            && hir.insts.iter().any(|i| {
                !i.dead
                    && matches!(
                        i.op,
                        I32Bin {
                            op: IntBinOp::Mul,
                            ..
                        }
                    )
            })
    });

    // Same observed inputs, but the wider masks admit a product above
    // INT_MAX. The compiler must keep the original arithmetic.
    let wide = source
        .replace("factor & 63", "factor & 65535")
        .replace("a[i] & 255", "a[i] & 65535");
    super::check_storage_case(&wide, 2530.0, |hir| {
        hir.insts
            .iter()
            .any(|i| !i.dead && matches!(i.op, StoreIntegerElem { .. }))
            && !hir
                .insts
                .iter()
                .any(|i| !i.dead && matches!(i.op, GuardUnsignedInt { .. }))
    });
}

// @ref LLP 0032.003#2.2 — bitwise consumers can share one exact
// integer read. A hole, accessor, coercion or unrepresentable element
// exits at the first access, before any effects.
pub(super) fn repeated_reads(h: &mut HirFunction, despec: &[u32]) {
    let mut replace = Vec::new();
    for bi in 0..h.blocks.len() {
        let block = &h.blocks[bi];
        let mut previous = None;
        let mut pair = None;
        for (pos, window) in block.insts.windows(3).enumerate() {
            let ins = &h.insts[window[0].0 as usize];
            if ins.dead || ins.op.effect().is_pure_for_gvn() {
                continue;
            }
            let check = &h.insts[window[1].0 as usize];
            let cast = &h.insts[window[2].0 as usize];
            if let GetByVal {
                obj,
                key,
                can_speculate: true,
                ..
            } = ins.op
                && !despec.contains(&ins.bc_pc)
                && !check.dead
                && !cast.dead
                && matches!(check.op, GuardNum { val, .. } if val == ins.val)
                && matches!(cast.op, F64ToI32(v) if v == check.val)
            {
                if let Some((o, k, first)) = previous
                    && (o, k) == (obj, key)
                {
                    pair = Some((first, pos));
                    break;
                }
                previous = Some((obj, key, pos));
            } else {
                previous = None;
            }
        }
        let Some((first, second)) = pair else {
            continue;
        };
        if std::env::var_os("IBEX_JIT_NO_REPEAT_INTS").is_some() {
            return;
        }
        let bb = block.id;
        let get = &h.insts[block.insts[first].0 as usize];
        let pc = get.bc_pc;
        let GetByVal {
            obj, key, deopt, ..
        } = get.op
        else {
            unreachable!()
        };
        let mut tail = h.blocks[bi].insts.split_off(first);
        let arr = h.emit(
            bb,
            pc,
            super::RAW_PTR,
            GuardNumericStorage {
                arr: obj,
                writable: false,
                deopt,
            },
        );
        let idx = crate::build_calls::unbox_index(h, bb, pc, key, deopt);
        let x = h.emit(bb, pc, INT, LoadNumericElem { arr, idx, deopt });
        // Other uses, including snapshots, still see the exact number.
        let n = h.emit(bb, pc, ValueType::UNBOXED_F64, I32ToF64(x));
        replace.resize(h.val_to_inst.len(), None);
        for pos in [0, second - first] {
            let load = &mut h.insts[tail[pos].0 as usize];
            load.ty = ValueType::TAGGED_NUMBER;
            load.op = BoxF64(n);
            for (id, value) in [(tail[pos + 1], n), (tail[pos + 2], x)] {
                let ins = &mut h.insts[id.0 as usize];
                ins.dead = true;
                replace[ins.val.0 as usize] = Some(value);
            }
        }
        h.blocks[bi].insts.append(&mut tail);
    }
    if !replace.is_empty() {
        crate::rules::apply_replacements(h, &replace);
        crate::rules::eliminate_dead_insts(h);
    }
}

#[cfg(all(test, feature = "jit", unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
#[test]
fn repeated_bitwise_reads_replay_observable_getters() {
    let source = r#"
        function split(input, end, bias) {
            const a = input.data;
            let v = 0;
            for (let i=0; i<end; ++i) {
                const lo = a[i] & 15;
                const scaled = lo * bias.k;
                const hi = a[i] >> 4;
                v += scaled + hi;
            }
            return v;
        }
        const data = [{},18,35], bias = {k:7};
        data[0] = 1;
        let total = 0, hits = 0;
        for (let i=0; i<60; ++i) total += split({data}, 3, bias);
        Object.defineProperty(data, "1", {get(){return ++hits * 17;}});
        total += split({data}, 3, bias);
        total += split({data:[1.25,18.75,-1]}, 3, bias);
        globalThis.result = total + hits * 100;
    "#;
    super::check_storage_case(source, 3065.0, |h| {
        let ops = || h.insts.iter().filter(|i| !i.dead).map(|i| &i.op);
        let shared = ops().any(|op| {
            let I32Bin { op: IntBinOp::BitAnd, a, .. } = op else {
                return false;
            };
            matches!(h.inst(*a).op, LoadNumericElem { .. })
                && ops().any(|op| matches!(op, I32Bin { op: IntBinOp::Shr, a: b, .. } if a == b))
        });
        if std::env::var_os("IBEX_JIT_NO_REPEAT_INTS").is_some() {
            !shared && ops().filter(|op| matches!(op, GetByVal { .. })).count() >= 2
        } else {
            shared
        }
    });
}

// @ref LLP 0032.003#2.2 — keep sums of bounded products exact through
// their bitwise consumers. Two products of 15-bit inputs fit signed i32.
pub(crate) fn masked_sums(h: &mut HirFunction) {
    if !h
        .insts
        .iter()
        .any(|i| !i.dead && i.ty.repr == Repr::I32 && matches!(i.op, LoadNumericElem { .. }))
        || std::env::var_os("IBEX_JIT_NO_MASKED_SUMS").is_some()
    {
        return;
    }
    const MAX: i32 = (1 << 15) - 1;
    let n = h.val_to_inst.len();
    let mut upper = vec![None; n];
    let mut wanted = vec![false; n];
    let product = |v| matches!(h.inst(v).op, F64Bin { op: NumBinOp::Mul, .. });
    for block in &h.blocks {
        for ins in block
            .insts
            .iter()
            .map(|id| &h.insts[id.0 as usize])
            .filter(|i| !i.dead)
        {
            let v = ins.val.0 as usize;
            upper[v] = match ins.op {
                ConstI32(c) if c >= 0 => Some(c),
                LoadNumericElem { .. } if ins.ty.repr == Repr::I32 => Some(ibex_value::SMI_MAX),
                LoadObjSlotF64 { .. } => Some(MAX),
                LoadObjSlotI32 { .. } if ins.ty == INT => Some(MAX),
                // Insist on a right-hand mask. The reverse walk must
                // depend on the exact operand that supplied the bound.
                I32Bin {
                    op: IntBinOp::BitAnd,
                    b,
                    ..
                } => upper[b.0 as usize],
                I32Bin { op, a, b } => upper_bound(h, op, a, b, &upper),
                I32ToF64(x) => upper[x.0 as usize],
                F64Bin { op, a, b } => {
                    upper[a.0 as usize]
                        .zip(upper[b.0 as usize])
                        .and_then(|(x, y)| match op {
                            NumBinOp::Add => x.checked_add(y),
                            NumBinOp::Mul => x.checked_mul(y),
                            _ => None,
                        })
                }
                F64ToI32(x) if upper[x.0 as usize].is_some() => {
                    wanted[v] = matches!(h.inst(x).op, F64Bin { op: NumBinOp::Add, a, b }
                        if product(a) || product(b));
                    upper[x.0 as usize]
                }
                _ => None,
            };
        }
    }
    if !wanted.contains(&true) {
        return;
    }
    // Trace only the proofs consumed by a conversion. BitAnd needs
    // just the bounded operand. The other input may be arbitrary.
    for block in h.blocks.iter().rev() {
        for i in block.insts.iter().rev().map(|id| &h.insts[id.0 as usize]) {
            if i.dead || !wanted[i.val.0 as usize] {
                continue;
            }
            match i.op {
                I32ToF64(x) | F64ToI32(x) => wanted[x.0 as usize] = true,
                I32Bin {
                    op: IntBinOp::BitAnd,
                    b,
                    ..
                } => wanted[b.0 as usize] = true,
                I32Bin { a, b, .. } | F64Bin { a, b, .. } => {
                    wanted[a.0 as usize] = true;
                    wanted[b.0 as usize] = true;
                }
                _ => {}
            }
        }
    }
    let mut integer = vec![None; n];
    let mut replace = vec![None; n];
    for bi in 0..h.blocks.len() {
        let bb = h.blocks[bi].id;
        for id in std::mem::take(&mut h.blocks[bi].insts) {
            let ix = id.0 as usize;
            let ins = &h.insts[ix];
            let v = ins.val.0 as usize;
            if !ins.dead && wanted[v] {
                let pc = ins.bc_pc;
                match ins.op {
                    LoadObjSlotI32 { .. } => h.insts[ix].ty = ValueType::i32_range(0, MAX),
                    LoadObjSlotF64 { obj, slot, deopt } => {
                        let x = h.emit(
                            bb,
                            pc,
                            ValueType::i32_range(0, MAX),
                            LoadObjSlotI32 {
                                obj,
                                slot,
                                overflow: false,
                                deopt,
                            },
                        );
                        integer[v] = Some(x);
                        h.insts[ix].op = I32ToF64(x);
                    }
                    I32ToF64(x) => integer[v] = Some(x),
                    F64Bin { op, a, b } => {
                        let a = integer[a.0 as usize].unwrap();
                        let b = integer[b.0 as usize].unwrap();
                        let op = match op {
                            NumBinOp::Add => IntBinOp::Add,
                            NumBinOp::Mul => IntBinOp::Mul,
                            _ => unreachable!(),
                        };
                        let x = h.emit(bb, pc, INT, I32Bin { op, a, b });
                        integer[v] = Some(x);
                        h.insts[ix].op = I32ToF64(x);
                    }
                    F64ToI32(x) => {
                        replace[v] = integer[x.0 as usize];
                        h.insts[ix].dead = true;
                    }
                    _ => {}
                }
            }
            h.blocks[bi].insts.push(id);
        }
    }
    // A snapshot can recover these exact numbers directly as integers.
    for d in &mut h.deopts {
        for (_, v) in &mut d.reg_map {
            if let Some(x) = integer[v.0 as usize] {
                *v = x;
            }
        }
    }
    crate::rules::apply_replacements(h, &replace);
    // The checked indexed reads no longer call out. Reuse receiver guards
    // and slots that now dominate the rest of the arithmetic.
    crate::prove::run_gvn_and_bce_only(h);
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn masked_sums_replay_wide_fields_and_negative_zero() {
    let source = r#"
        function mix(input, end, c) {
            const a = input.data;
            let v = 0;
            for (let i=0; i<end; ++i) {
                const lo = a[i] & 32767;
                const p = lo * c.a, q = lo * c.b;
                const hi = a[i] >> 15;
                const cross = (q + hi * c.a) & c.mask;
                v += (p + (cross << 15)) & 65535;
                if (p > 2147483647) v -= 9999;
                if (1 / p === -Infinity) v -= 513;
            }
            return v;
        }
        const data = [{},32768,268435455], c = {a:32767, b:32767, mask:32767};
        data[0] = 3;
        let result = 0;
        for (let i=0; i<60; ++i) result += mix({data}, 3, c);
        c.mask = 65535;
        result += mix({data}, 3, c);
        c.a = -0;
        result += mix({data}, 3, c);
        c.a = 32768;
        c.b = 0.75;
        result += mix({data}, 3, c);
        let hits = 0;
        Object.defineProperty(c, "a", {get(){ return ++hits; }});
        result += mix({data}, 3, c);
        globalThis.result = result + hits;
    "#;
    let products = |h: &HirFunction, count| {
        let ops = || h.insts.iter().filter(|i| !i.dead);
        let narrow = ops().any(|i| {
            matches!(i.op, LoadObjSlotI32 { .. }) && i.ty == ValueType::i32_range(0, 32767)
        });
        let lowered = ops().filter(|i| matches!(i.op, I32Bin { op: IntBinOp::Mul, .. })).count();
        let original = ops().any(|i| matches!(i.op, F64Bin { op: NumBinOp::Mul, .. }));
        lowered == count && (if count == 0 { !narrow && original } else { narrow })
    };
    let enabled = std::env::var_os("IBEX_JIT_NO_MASKED_SUMS").is_none()
        && std::env::var_os("IBEX_JIT_NO_REPEAT_INTS").is_none();
    super::check_storage_case(source, 6158727.0, move |h| products(h, if enabled { 3 } else { 0 }));
    let wide = source.replace("a[i] & 32767", "a[i] & 131071");
    super::check_storage_case(&wide, 5538789.0, move |h| products(h, 0));
}
