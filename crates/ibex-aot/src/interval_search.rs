//! Guarded binary search for the interval containing a numeric key.
//! @ref LLP 0004#indexed-array-loops — reserve the last backedge for ordinary dispatch
use crate::analyze::{DecodedOp::*, FuncAnalysis, RegSet, op_use_def};
use std::fmt::Write;

pub fn emit(out: &mut String, fa: &FuncAnalysis, idx: usize) -> Option<()> {
    let JLess {
        a: lo,
        b: hi,
        target: start,
    } = fa.insts[idx].op
    else {
        return None;
    };
    let body = fa.insts.get(idx.checked_sub(18)?..idx)?;
    if body[0].pc != start {
        return None;
    }
    let jump = |i: usize, pc| body[i].op.jump_target() == Some(pc);
    let top = fa.insts[idx].pc;
    let exit = top + fa.insts[idx].len;
    let ops: [_; 18] = std::array::from_fn(|i| body[i].op);
    // Compute the midpoint, compare its entry, then compare the next entry.
    // Each successful iteration either narrows one endpoint or exits at the midpoint.
    let [
        Sub {
            dst: difference,
            a: upper,
            b: lower,
        },
        ShrI8 {
            dst: half,
            src: shifted,
            imm: 1,
        },
        Add {
            dst: mid,
            a: base,
            b: delta,
        },
        GetByVal {
            dst: first,
            obj: array,
            key: index,
        },
        JLess {
            a: needle,
            b: first_value,
            ..
        },
        Jmp { .. },
        AddI8N {
            dst: new_hi,
            src: upper_mid,
            imm: -1,
        },
        Jmp { .. },
        LoadI8 { dst: one, imm: 1 },
        Add {
            dst: next,
            a: next_mid,
            b: step,
        },
        GetByVal {
            dst: second,
            obj: next_array,
            key: next_index,
        },
        Ge {
            dst: condition,
            a: lower_needle,
            b: second_value,
        },
        JFalse { cond, .. },
        LoadI8 {
            dst: increment,
            imm: 1,
        },
        Add {
            dst: new_lo,
            a: lower_mid,
            b: inc,
        },
        Jmp { .. },
        Mov {
            dst: found,
            src: found_mid,
        },
        Jmp { .. },
    ] = ops
    else {
        return None;
    };
    if !(jump(4, body[6].pc)
        && jump(5, body[8].pc)
        && jump(7, top)
        && jump(12, body[16].pc)
        && jump(15, top)
        && jump(17, exit)
        && (upper, lower, shifted, base, delta) == (hi, lo, difference, lo, half)
        && (index, first_value, new_hi, upper_mid) == (mid, first, hi, mid)
        && (next_mid, step, next_array, next_index) == (mid, one, array, next)
        && (lower_needle, second_value, cond) == (needle, second, condition)
        && (new_lo, lower_mid, inc, found, found_mid) == (lo, mid, increment, lo, mid))
    {
        return None;
    }

    // The scalar loop carries only the endpoints. Live temporaries at either
    // exit or the ordinary backedge require the original instructions.
    let mut carried = RegSet::EMPTY;
    for reg in [array, needle, lo, hi, mid] {
        if carried.contains(reg) {
            return None;
        }
        carried.insert(reg);
    }
    let mut temporaries = RegSet::EMPTY;
    for (i, inst) in body.iter().enumerate() {
        if matches!(i, 2 | 6 | 14 | 16) {
            continue;
        }
        let (_, defs) = op_use_def(inst.op, fa.meta.num_regs);
        temporaries.union_with(defs);
    }
    if !carried.intersect(temporaries).is_empty() {
        return None;
    }
    temporaries.insert(mid);
    let live = fa.live_in[idx].union(fa.live_in_at_pc(exit));
    if !live.intersect(temporaries).is_empty() {
        return None;
    }

    writeln!(out, "    do {{
        if (budget <= 1u || vm->gc_stress || r{needle} >= FIRST_TAG_BITS ||
            r{lo} == UINT64_C(0x8000000000000000) ||
            (r{array} & PTAG_MASK) != PTAG_OBJECT) break;
        const uint8_t *array = cage + (uint32_t)r{array};
        uint32_t header = rd_u32(array);
        if ((header & 255u) != CELL_ARRAY || (header >> 16) != 0u) break;
        uint32_t storage = rd_u32(array + 12);
        if (!storage) break;
        double lower = u64_to_f64(r{lo}), upper = u64_to_f64(r{hi});
        if (!(lower >= 0 && lower < upper && upper <= 1073741823 &&
              upper + 1 < rd_u32(array + 4) && upper + 1 < rd_u32(cage + storage + 8) &&
              lower == (int32_t)lower && upper == (int32_t)upper)) break;
        int32_t lo = (int32_t)lower, hi = (int32_t)upper;
        const uint8_t *data = cage + storage + 16;
        const double key = u64_to_f64(r{needle});
        while (lo < hi && budget > 1u) {{
            int32_t mid = lo + ((hi - lo) >> 1);
            double value;
            --budget;
            memcpy(&value, data + (size_t)mid * 8, 8);
            if (key < value) hi = mid - 1;
            else {{
                memcpy(&value, data + (size_t)(mid + 1) * 8, 8);
                if (key >= value) lo = mid + 1;
                else {{ r{lo} = f64_to_u64((double)mid); r{hi} = f64_to_u64((double)hi); goto L_pc_{exit}; }}
            }}
        }}
        r{lo} = f64_to_u64((double)lo);
        r{hi} = f64_to_u64((double)hi);
    }} while (0);").ok()
}
