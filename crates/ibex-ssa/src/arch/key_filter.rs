//! @ref LLP 0032.003#2.3 — prove the full rejection path before batching Map keys.
use ibex_bc::decode::{DecodedInst, DecodedOp as Op};

pub(crate) struct Filter {
    pub inputs: u64,
    pub outputs: u64,
    pub accept: usize,
}

// Only skip an unconditional forward jump over the dense-array arm.
pub(crate) fn after_step(tail: &[DecodedInst]) -> Option<&[DecodedInst]> {
    let first = tail.first()?;
    match first.op {
        Op::Jmp { target } | Op::Jmp32 { target } if target > first.pc => {
            Some(&tail[tail.binary_search_by_key(&target, |d| d.pc).ok()?..])
        }
        _ => Some(tail),
    }
}

pub(crate) fn recognize(code: &[DecodedInst], pos: usize) -> Option<Filter> {
    let [step, finished, tail @ ..] = code.get(pos..)? else {
        return None;
    };
    let [moved, rest @ ..] = after_step(tail)? else {
        return None;
    };
    let Op::LoadTrue(flag) = code.get(pos.checked_sub(1)?)?.op else {
        return None;
    };
    let Op::IterNext {
        iter, next, dst, ..
    } = step.op
    else {
        return None;
    };
    let Op::LoadFalse(done) = finished.op else {
        return None;
    };
    let Op::Mov {
        dst: copy,
        src: read,
    } = moved.op
    else {
        return None;
    };
    // Match an optional empty-key exclusion before the pair of indexed reads.
    let (exclude, skip, suffix) = match rest.first()?.op {
        Op::JStrictEq { a, b, target } if a == copy => (b, Some(target), &rest[1..]),
        _ => (iter, None, rest),
    };
    let [src, key, cmp, _, ..] = suffix else {
        return None;
    };
    let Op::GetByVal {
        obj,
        key: index,
        dst: left,
    } = src.op
    else {
        return None;
    };
    let Op::GetByIdx {
        obj: base,
        idx,
        dst: right,
    } = key.op
    else {
        return None;
    };
    let Op::JStrictNeq { a: x, b: y, target } = cmp.op else {
        return None;
    };
    let back = code.binary_search_by_key(&target, |d| d.pc).ok()?;
    let (cond, start) = match code[back].op {
        Op::Jmp { target: head } | Op::Jmp32 { target: head } if head < step.pc => {
            let header = code.binary_search_by_key(&head, |d| d.pc).ok()?;
            let Op::JFalse { cond, target } = code[header].op else {
                return None;
            };
            (cond, target)
        }
        Op::JTrue { cond, .. } => {
            let (Op::Jmp { target } | Op::Jmp32 { target }) = code.get(back + 1)?.op else {
                return None;
            };
            (cond, target)
        }
        _ => return None,
    };
    let [lo, hi] = idx.to_le_bytes();
    let inputs = [iter, next, obj, index, exclude, cond, lo, hi];
    // The helper publishes a single iteration's final writes. Invariants
    // must survive them even when the map has many consecutive rejects.
    let outputs = [done, dst, copy, left, right, u8::from(skip.is_some()), 0, 0];
    if flag != done
        || dst != read
        || base != copy
        || (x, y) != (left, right)
        || left == right
        || skip.is_some_and(|t| t != target)
        || target <= cmp.pc
        || start != code[pos - 1].pc
        || outputs[1..5].contains(&flag)
        || left == copy
        || inputs[..6].iter().any(|r| outputs[..5].contains(r))
    {
        return None;
    }
    Some(Filter {
        inputs: u64::from_le_bytes(inputs),
        outputs: u64::from_le_bytes(outputs),
        accept: code.len() - suffix.len() + 3,
    })
}

// @ref LLP 0032.003#2.3 — the helper commits all four outputs together.
pub(crate) fn prefix(code: &[DecodedInst], pos: usize) -> Option<(u64, usize)> {
    let [jump, inc, test, end, sum, left, right, eq, done, ..] = &code[pos..] else {
        return None;
    };
    let Op::JLess {
        a: index,
        b: limit,
        target: enter,
    } = test.op
    else {
        return None;
    };
    let Op::AddN {
        dst: total,
        a: offset,
        b,
    } = sum.op
    else {
        return None;
    };
    let Op::GetByVal {
        dst: x,
        obj: src,
        key: ki,
    } = left.op
    else {
        return None;
    };
    let Op::GetByVal {
        dst: y,
        obj: key,
        key: kj,
    } = right.op
    else {
        return None;
    };
    let args = [src, key, offset, index, limit, total, x, y];
    if jump.op.jump_target() != Some(test.pc)
        || inc.op
            != (Op::AddI8N {
                dst: index,
                src: index,
                imm: 1,
            })
        || enter != sum.pc
        || end.op != (Op::Jmp { target: done.pc })
        || (b, ki, kj) != (index, total, index)
        || eq.op
            != (Op::JStrictEq {
                a: x,
                b: y,
                target: inc.pc,
            })
        || args.iter().enumerate().any(|(i, r)| args[..i].contains(r))
        || std::env::var_os("IBEX_JIT_NO_COMPARE_PREFIX").is_some()
    {
        return None;
    }
    Some((u64::from_le_bytes(args), pos + 8))
}

#[cfg(all(test, target_arch = "aarch64", target_os = "macos"))]
#[test]
fn key_filter_resumes_at_the_next_live_key() {
    // The final nonempty exclusion repeatedly fails the guard. Reach the
    // normal retirement limit after successful scans and partial rejects.
    let src = r#"
        function find(map, text, ignore) {
            for (let i=0; i<text.length; ++i) {
                for (const key of map.keys()) {
                    if (key !== ignore && text[i] === key[0]) {
                        return map.get(key);
                    }
                }
            }
            return -1;
        }
        let m = new Map([['aa',0],['bb',1],['cc',2],['dd',3],['ee',4]]);
        m.delete('cc');
        for (let i=0; i<64; ++i) m.set('z'+i,i);
        m.set('ff',5);
        for (let i=0; i<265; ++i) print(find(m,'f',''));
        let reads = 0;
        const key = { get 0() { ++reads; return 'g'; } };
        m.set(key, 6);
        print(find(m,'g',''), reads);
        print(find(m,'x',''), reads);
        m.delete(key);
        for (let i=0; i<8; ++i) print(find(m,'f','ff'));
    "#;
    // Cross a full fuel slice to sample the backedge, then interrupt the scan.
    let enabled = ["IBEX_JIT_NO_KEY_FILTER", "IBEX_JIT_NO_REGIONS", "IBEX_JIT_NO_BASELINE"]
        .iter().all(|key| std::env::var_os(key).is_none());
    super::region_tests::compare_refill(src, enabled.then_some(true), 2, 16_399);
}

// @ref LLP 0032.003#2.3 — a forward string comparison can share a function
// with an iterator filter, including its exception cleanup range.
#[cfg(all(test, target_arch = "aarch64", target_os = "macos"))]
#[test]
fn prefix_scan_keeps_the_first_mismatch_and_replays_getters() {
    let src = r#"
        function find(map,text,skip) {
            for(let i=0;i<text.length;++i) {
                for(const key of map.keys()) {
                    if (key !== skip && text[i] === key[0]) {
                        let limit=Math.min(text.length-i,key.length);
                        let j=1;
                        while (j<limit && text[i+j]===key[j]) ++j;
                        return j;
                    }
                }
            }
            return -1;
        }
        let m=new Map();
        for(let i=0;i<64;i++)m.set('z'+i,i);
        m.set('abcde',7);
        for(let n=0;n<280;n++) print(find(m,'abcde',''));
        for(const s of ['abcde','abcdef','abxdc','xax','xyab','xyz','a','xa','aé','a✓'])print(find(m,s,''));
        m.delete('abcde');
        let reads=0;
        const key={0:'a',get 1(){reads++;return 'b'},get 2(){reads++;throw 87},length:4};
        m.set(key,2);
        try{print(find(m,'abcde',''))}catch(e){print(e,reads)}
        m.clear();
        m.set('abcd',1);
        print(find(m,'abcd',''));
    "#;
    let enabled = [
        "IBEX_JIT_NO_COMPARE_PREFIX",
        "IBEX_JIT_NO_KEY_FILTER",
        "IBEX_JIT_NO_REGIONS",
        "IBEX_JIT_NO_BASELINE",
    ]
    .iter()
    .all(|key| std::env::var_os(key).is_none());
    super::region_tests::compare_refill(src, enabled.then_some(false), 2, 16_399);
}
