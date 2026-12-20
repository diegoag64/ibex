//! @ref LLP 0032.003#2.3 — verify ordered key copies, optional exclusions and live registers.
use crate::liveness::{RegSet, op_use_def};
use crate::{DecodedInst, DecodedOp as Op};

// Builtin numbers accepted by verify_core. This layer does not depend on the VM.
pub const IS_FAST_ARRAY: u16 = 408;
pub const FOR_IN_KEYS: u16 = 568;

/// Register identities and instruction indices only. Neither the source
/// identity nor the destination layout can be inferred from this pattern.
pub struct CopyLoop {
    pub argument: u8,
    pub source: u8,
    pub dest: u8,
    pub extract: Option<(u8, u32)>,
    pub exit: usize,
    pub filter: Option<Filter>,
}

// Follow only the IsFastArray arm. The original loop remains reachable
// for custom iteration, unobserved shapes and all effectful cases.
pub fn recognize(
    code: &[DecodedInst],
    pos: usize,
    live_at: impl FnOnce(usize) -> Option<RegSet>,
) -> Option<CopyLoop> {
    use Op::*;
    let at = |pc| code.binary_search_by_key(&pc, |d| d.pc).ok();
    let CallProp1 {
        dst: keys,
        a0: argument,
        ..
    } = code.get(pos)?.op
    else {
        return None;
    };
    let [check, branch, zero, tail @ ..] = code.get(pos + 1..)? else {
        return None;
    };
    let (step, tail) = match tail.first()?.op {
        LoadI8 { dst, imm: 1 } => (Some(dst), &tail[1..]),
        _ => (None, tail),
    };
    let [it, method, done, head, ..] = tail else {
        return None;
    };
    let CallBuiltin {
        dst: fast,
        bid,
        base,
        argc: 1,
    } = check.op
    else {
        return None;
    };
    let LoadZero(i) = zero.op else { return None };
    let Jmp { target: header } = head.op else {
        return None;
    };
    if bid != IS_FAST_ARRAY
        || base != keys
        || header <= head.pc
        || !matches!(branch.op, JFalse {cond, ..} if cond == fast)
        || !matches!(it.op, LoadUndef(_))
        || !matches!(method.op, LoadUndef(_))
        || !matches!(done.op, LoadTrue(_))
    {
        return None;
    }
    let start = at(header)?;
    let (len, get, body, after, latch) = if let Some(unit) = step {
        let [test, length, less, out, get, inc, next, ..] = code.get(start..)? else {
            return None;
        };
        let GetLength { dst: len, obj } = length.op else {
            return None;
        };
        let Jmp { target: after } = out.op else {
            return None;
        };
        let Jmp { target: body } = next.op else {
            return None;
        };
        if obj != keys
            || !matches!(test.op, JFalse {cond,..} if cond == fast)
            || body <= next.pc
            || less.op
                != (JLessN {
                    a: i,
                    b: len,
                    target: get.pc,
                })
            || inc.op
                != (AddN {
                    dst: i,
                    a: i,
                    b: unit,
                })
        {
            return None;
        }
        (len, get, body, after, Jmp { target: header })
    } else {
        let [length, bound, get, inc, bind, ..] = code.get(start..)? else {
            return None;
        };
        let JLeN {
            a,
            b,
            target: after,
        } = bound.op
        else {
            return None;
        };
        if length.op != (GetLength { dst: a, obj: keys })
            || b != i
            || inc.op
                != (AddI8N {
                    dst: i,
                    src: i,
                    imm: 1,
                })
        {
            return None;
        }
        (
            a,
            get,
            bind.pc,
            after,
            JTrue {
                cond: fast,
                target: header,
            },
        )
    };
    let GetByVal {
        dst: item,
        obj: array,
        key: index,
    } = get.op
    else {
        return None;
    };
    if array != keys || index != i {
        return None;
    }
    let mut p = at(body)?;
    let Mov { dst: key, src } = code[p].op else {
        return None;
    };
    if src != item {
        return None;
    }
    p += 1;
    let mut extract = None;
    let mut extra_source = None;
    let mut temps = RegSet::EMPTY;
    let expected = 5 + usize::from(step.is_some());
    for r in [keys, fast, i, len, item].into_iter().chain(step) {
        temps.insert(r);
    }
    if temps.len() != expected
        || [it, method, done]
            .iter()
            .any(|d| !op_use_def(d.op, 256).1.intersect(temps).is_empty())
    {
        return None;
    }
    temps.insert(key);
    if temps.len() != expected + 1 {
        return None;
    }
    if let LoadStr { dst: literal, sid } = code.get(p)?.op {
        let [_, cmp, read, skip, copy, _, back, ..] = code.get(p..)? else {
            return None;
        };
        let GetByVal { dst, obj, key: k } = read.op else {
            return None;
        };
        if cmp.op
            != (JStrictNeq {
                a: key,
                b: literal,
                target: copy.pc,
            })
            || k != key
            || skip.op != (Jmp { target: back.pc })
            || (temps.contains(literal) && literal != len)
        {
            return None;
        }
        temps.insert(literal);
        extract = Some((dst, sid));
        extra_source = Some(obj);
        p += 4;
    }
    let [read, put, back, ..] = code.get(p..)? else {
        return None;
    };
    let GetByVal {
        dst: val,
        obj: source,
        key: k,
    } = read.op
    else {
        return None;
    };
    let PutByVal {
        obj: dest,
        key: to,
        val: v,
    } = put.op
    else {
        return None;
    };
    if k != key
        || to != key
        || v != val
        || back.op != latch
        || after <= back.pc
        || extra_source.is_some_and(|s| s != source)
        || (temps.contains(val) && val != item && val != len)
    {
        return None;
    }
    let exit = at(after)?;
    // Include all definitions, even the iterator bookkeeping on the fast
    // arm. Only the optional extracted field can be live at the join.
    for d in &code[pos..=p + 2] {
        temps.union_with(op_use_def(d.op, 256).1);
    }
    if let Some((r, _)) = extract.as_ref() {
        if *r == dest
            || *r == source
            || code[pos..=p + 2]
                .iter()
                .filter(|d| op_use_def(d.op, 256).1.contains(*r))
                .count()
                != 1
        {
            return None;
        }
        temps.remove(*r);
    }
    if source == dest
        || temps.contains(source)
        || temps.contains(dest)
        || !live_at(after)?.intersect(temps).is_empty()
    {
        return None;
    }
    Some(CopyLoop {
        argument,
        source,
        dest,
        extract,
        exit,
        filter: None,
    })
}

/// The ownership predicate is either read through a binding on every
/// iteration or held in an invariant register. The exclusion tests start
/// at bytecode offset `first` in the same function.
pub struct Filter {
    pub binding: Option<Op>,
    pub receiver: u8,
    pub method: u8,
    pub first: usize,
    pub count: u8,
}

// @ref LLP 0032.003#2.3 — count the single increment that falls through.
// Check both the membership test and the exact ownership predicate.
pub fn filtered(
    code: &[DecodedInst],
    pos: usize,
    live_at: impl FnOnce(usize) -> Option<RegSet>,
) -> Option<CopyLoop> {
    use Op::*;
    let [start, length, zero, less, out, ..] = code.get(pos..)? else {
        return None;
    };
    let CallBuiltin {
        dst: keys,
        base: argument,
        argc: 1,
        bid,
    } = start.op
    else {
        return None;
    };
    let GetLength { dst: len, obj } = length.op else {
        return None;
    };
    let LoadZero(i) = zero.op else { return None };
    let Jmp { target: after } = out.op else {
        return None;
    };
    let exit = code.binary_search_by_key(&after, |d| d.pc).ok()?;
    let [get, has, absent, save, tail @ .., read, put, back] = code.get(pos + 5..exit)? else {
        return None;
    };
    let (binding, tail) = if matches!(tail.first()?.op, GetByIdx { .. } | LoadCell { .. }) {
        (Some(tail[0].op), &tail[1..])
    } else {
        (None, tail)
    };
    let [call, skip, filters @ ..] = tail else {
        return None;
    };
    let GetByVal {
        dst: item,
        obj: array,
        key: index,
    } = get.op
    else {
        return None;
    };
    let In {
        dst: test,
        key: name,
        obj: record,
    } = has.op
    else {
        return None;
    };
    let Mov { dst: key, src } = save.op else {
        return None;
    };
    let CallProp2 {
        dst,
        obj: callee,
        a0: source,
        a1,
        ic,
        ..
    } = call.op
    else {
        return None;
    };
    let PutByVal {
        obj: dest,
        key: to,
        val,
    } = put.op
    else {
        return None;
    };
    let holder = match binding {
        Some(GetByIdx { dst, obj, .. }) if dst == test && dst == callee => obj,
        Some(LoadCell { dst, cell }) if dst == test && dst == callee => cell,
        None => callee,
        _ => return None,
    };
    if bid != FOR_IN_KEYS
        || obj != keys
        || array != keys
        || index != i
        || less.op
            != (JLessN {
                a: i,
                b: len,
                target: get.pc,
            })
        || name != item
        || record != argument
        || absent.op
            != (JFalse {
                cond: test,
                target: back.pc,
            })
        || src != item
        || a1 != key
        || dst != item
        || skip.op
            != (JFalse {
                cond: item,
                target: back.pc,
            })
        || filters.len() > 8
        || !filters.len().is_multiple_of(2)
        || read.op
            != (GetByVal {
                dst: item,
                obj: source,
                key,
            })
        || to != key
        || val != item
        || back.op
            != (IncAndJLessN {
                ra: i,
                rb: len,
                target: get.pc,
            })
    {
        return None;
    }
    let mut temps = RegSet::EMPTY;
    for r in [keys, len, i, item, test, key] {
        temps.insert(r);
    }
    if temps.len() != 6
        || dest == source
        || [source, argument, holder, dest]
            .iter()
            .any(|&r| temps.contains(r))
        || !live_at(after)?.intersect(temps).is_empty()
    {
        return None;
    }
    for pair in filters.as_chunks::<2>().0 {
        let LoadStr { dst, .. } = pair[0].op else {
            return None;
        };
        let JStrictEq { a, b, target } = pair[1].op else {
            return None;
        };
        // Keep the original, narrower captured-binding form.
        if binding.is_some() && (dst != test || a != key || b != test) {
            return None;
        }
        if (dst != test && dst != item)
            || target != back.pc
            || !((a == key && b == dst) || (a == dst && b == key))
        {
            return None;
        }
    }
    Some(CopyLoop {
        argument,
        source,
        dest,
        exit,
        extract: None,
        filter: Some(Filter {
            binding,
            receiver: callee,
            method: ic,
            first: skip.pc + skip.len,
            count: (filters.len() / 2) as u8,
        }),
    })
}
