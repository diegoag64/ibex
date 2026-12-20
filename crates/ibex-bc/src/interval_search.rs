//! @ref LLP 0004#indexed-array-loops — data flow of a read-only interval search.
use crate::decode::DecodedOp::{self, *};

pub struct Search {
    pub array: u8,
    pub needle: u8,
    pub lo: u8,
    pub hi: u8,
    pub exit: usize,
    /// Destinations in bytecode order, excluding the endpoint updates.
    pub temps: [u8; 9],
}

/// Recognize the 18 instructions immediately preceding a backward JLess.
/// All reads, register assignments and branch destinations must agree.
pub fn recognize(
    top: usize,
    len: usize,
    test: DecodedOp,
    body: [(usize, DecodedOp); 18],
) -> Option<Search> {
    let JLess {
        a: lo,
        b: hi,
        target: start,
    } = test
    else {
        return None;
    };
    if body[0].0 != start {
        return None;
    }
    let jump = |i: usize, pc| body[i].1.jump_target() == Some(pc);
    let exit = top + len;
    let ops = body.map(|(_, op)| op);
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
    if !(jump(4, body[6].0)
        && jump(5, body[8].0)
        && jump(7, top)
        && jump(12, body[16].0)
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

    // Only scratch registers may alias one another. The midpoint must
    // survive both reads, including either endpoint update.
    let inputs = [array, needle, lo, hi, mid];
    let scratch = [
        difference, half, first, one, next, second, condition, increment,
    ];
    for (i, reg) in inputs.iter().enumerate() {
        if inputs[..i].contains(reg) || scratch.contains(reg) {
            return None;
        }
    }
    Some(Search {
        array,
        needle,
        lo,
        hi,
        exit,
        temps: [
            difference, half, mid, first, one, next, second, condition, increment,
        ],
    })
}
