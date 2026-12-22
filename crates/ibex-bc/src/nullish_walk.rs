//! @ref LLP 0004#indexed-array-loops — prove no calls or stores on the absent path.
use crate::decode::DecodedOp::{self, *};

pub struct Walk {
    pub bound: u8,
    pub index: u8,
    pub length: u8,
    pub entries: u8,
    pub value: u8,
    /// Optional state table, loaded value and null literal.
    pub state: Option<[u8; 3]>,
    /// Optional sentinel, undefined literal and copy destination.
    pub check: Option<[u8; 3]>,
}

impl Walk {
    pub fn temps(&self) -> impl Iterator<Item = u8> {
        [self.length, self.value].into_iter().chain(
            [self.state, self.check]
                .into_iter()
                .flatten()
                .flat_map(|[_, first, last]| [first, last]),
        )
    }
}

/// Recognize a unit-stride walk starting at GetLength. Only the nullish
/// path may be skipped. Other paths can branch, call out or mutate the arrays.
pub fn recognize<T>(code: &[T], top: usize, read: fn(&T) -> (usize, DecodedOp)) -> Option<Walk> {
    let op = |i| code.get(i).map(|inst| read(inst).1);
    let forward = |from, pc| {
        let at = code.binary_search_by_key(&pc, |inst| read(inst).0).ok()?;
        (at > from).then_some(at)
    };
    let GetLength {
        dst: length,
        obj: bound,
    } = op(top)?
    else {
        return None;
    };
    let (JLess {
        a: index,
        b,
        target,
    }
    | JLessN {
        a: index,
        b,
        target,
    }) = op(top + 1)?
    else {
        return None;
    };
    if b != length {
        return None;
    }
    let indexed = |i| match op(i)? {
        GetByVal { dst, obj, key } if key == index => Some((obj, dst)),
        _ => None,
    };
    let mut i = forward(top + 1, target)?;
    let (mut entries, mut value) = indexed(i)?;
    let mut state = None;
    if let LoadNull(null) = op(i + 1)? {
        let JStrictNeq { a, b, .. } = op(i + 2)? else {
            return None;
        };
        if null == value || !((a, b) == (value, null) || (a, b) == (null, value)) {
            return None;
        }
        state = Some([entries, value, null]);
        i += 3;
        (entries, value) = indexed(i)?;
    }
    let JNullish { cond, target } = op(i + 1)? else {
        return None;
    };
    if cond != value {
        return None;
    }
    i = forward(i + 1, target)?;
    let mut check = None;
    if let LoadUndef(result) = op(i)? {
        i += 1;
        let mut copy = result;
        if let Mov { dst, src } = op(i)? {
            if src != result {
                return None;
            }
            copy = dst;
            i += 1;
        }
        let JStrictNeq { a, b, target } = op(i)? else {
            return None;
        };
        let sentinel = if a == copy {
            b
        } else if b == copy {
            a
        } else {
            return None;
        };
        i = forward(i, target)?;
        check = Some([sentinel, result, copy]);
    }
    let step = matches!(
        op(i)?,
        AddI8N { dst, src, imm: 1 } | IncDec { dst, old: src, delta: 1 }
            if dst == index && src == index
    );
    let header = read(&code[top]).0;
    if !step || !matches!(op(i + 1)?, Jmp { target } | Jmp32 { target } if target == header) {
        return None;
    }
    let walk = Walk {
        bound,
        index,
        length,
        entries,
        value,
        state,
        check,
    };
    // The cursor is the only mutable input. Scratch registers may overlap.
    let inputs = [
        bound,
        entries,
        state.map_or(entries, |a| a[0]),
        check.map_or(entries, |a| a[0]),
    ];
    if inputs.contains(&index)
        || walk
            .temps()
            .any(|reg| reg == index || inputs.contains(&reg))
    {
        return None;
    }
    Some(walk)
}
