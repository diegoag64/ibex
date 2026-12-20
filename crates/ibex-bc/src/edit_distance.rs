//! @ref LLP 0004#byte-edit-distance-rows — data flow for a unit-cost edit-distance row.
use crate::{ModuleView, decode::DecodedOp};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Value {
    Input(u8),
    Expr(u8),
    Zero,
    One,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Expr {
    Add(Value, Value),
    Sub(Value, Value),
    Index(Value, Value),
    Different(Value, Value),
    Global(u8),
    Method(Value, u8),
    Min(Value, Value, [Value; 3]),
}

/// Input registers and cache sites used by one complete row.
pub struct Row {
    pub column: u8,
    pub limit: u8,
    pub minimum: u8,
    pub matrix: u8,
    pub previous: u8,
    pub current: u8,
    pub query: u8,
    pub letter: u8,
    pub global_ic: u8,
    pub method_ic: u8,
}

// Registers can be reused between any two operations. Keep the reaching values
// and intern equal expressions, including repeated sums used to index the rows.
struct Expressions {
    regs: [Value; 256],
    nodes: Vec<Expr>,
    written: [bool; 256],
    copied: [bool; 256],
}

impl Expressions {
    fn intern(&mut self, expr: Expr) -> Value {
        let at = self
            .nodes
            .iter()
            .position(|n| *n == expr)
            .unwrap_or_else(|| {
                self.nodes.push(expr);
                self.nodes.len() - 1
            });
        Value::Expr(at as u8)
    }

    fn node(&self, val: Value, used: &mut u64) -> Option<Expr> {
        let Value::Expr(at) = val else { return None };
        *used |= 1u64 << at;
        self.nodes.get(at as usize).copied()
    }

    fn read(&mut self, op: DecodedOp, view: &ModuleView<'_>) -> Option<u8> {
        use DecodedOp::*;
        let val = |r: u8| self.regs[r as usize];
        let named = |atom: u16, name: &[u8]| {
            view.string_entry(atom.into())
                .is_some_and(|s| !s.is_two_byte && s.raw == name)
        };
        let (dst, value) = match op {
            LoadZero(dst) => (dst, Value::Zero),
            LoadI8 { dst, imm: 1 } => (dst, Value::One),
            Mov { dst, src } => {
                // Replaying the last column must also restore unrelated copies.
                // Reject loop-carried values other than the two explicit updates.
                if let Value::Input(r) = val(src) {
                    self.copied[r as usize] = true;
                }
                (dst, val(src))
            }
            Add { dst, a, b } | AddN { dst, a, b } => (dst, self.intern(Expr::Add(val(a), val(b)))),
            AddI8N { dst, src, imm: 1 } => (dst, self.intern(Expr::Add(val(src), Value::One))),
            Sub { dst, a, b } => (dst, self.intern(Expr::Sub(val(a), val(b)))),
            StrictNeq { dst, a, b } => (dst, self.intern(Expr::Different(val(a), val(b)))),
            GetByVal { dst, obj, key } => (dst, self.intern(Expr::Index(val(obj), val(key)))),
            GetGlobalById { dst, atom, ic } if named(atom, b"Math") => {
                (dst, self.intern(Expr::Global(ic)))
            }
            GetById { dst, obj, atom, ic } if named(atom, b"min") => {
                (dst, self.intern(Expr::Method(val(obj), ic)))
            }
            Call { dst, base, argc: 3 } if base <= 251 => (
                dst,
                self.intern(Expr::Min(
                    val(base),
                    val(base + 1),
                    [val(base + 2), val(base + 3), val(base + 4)],
                )),
            ),
            _ => return None,
        };
        self.regs[dst as usize] = value;
        if self.copied[dst as usize] {
            return None;
        }
        self.written[dst as usize] = true;
        Some(dst)
    }

    fn row(
        &self,
        matrix: u8,
        offset: Value,
        result: Value,
        column: u8,
        limit: u8,
        minimum: u8,
    ) -> Option<Row> {
        use Expr::*;
        use Value::{Input, One, Zero};
        let mut used = 0;
        let mut node = |v| self.node(v, &mut used);
        let Min(callee, this_r, [sub, del, ins]) = node(result)? else {
            return None;
        };
        let Method(receiver, method_ic) = node(callee)? else {
            return None;
        };
        let Global(global_ic) = node(receiver)? else {
            return None;
        };
        let Add(row_at, One) = node(offset)? else {
            return None;
        };
        let Add(Input(current), index) = node(row_at)? else {
            return None;
        };
        let Add(diagonal, penalty) = node(sub)? else {
            return None;
        };
        let Index(array, prev_at) = node(diagonal)? else {
            return None;
        };
        let Add(Input(previous), prev_index) = node(prev_at)? else {
            return None;
        };
        let Sub(test, Zero) = node(penalty)? else {
            return None;
        };
        let Different(Input(letter), other) = node(test)? else {
            return None;
        };
        let Index(Input(query), text_index) = node(other)? else {
            return None;
        };
        let Add(upper, One) = node(del)? else {
            return None;
        };
        let Index(upper_array, next) = node(upper)? else {
            return None;
        };
        let Add(left, One) = node(ins)? else {
            return None;
        };
        if index != Input(column)
            || prev_index != index
            || text_index != index
            || array != Input(matrix)
            || upper_array != array
            || receiver != this_r
            || node(next)? != Add(prev_at, One)
            || node(left)? != Index(array, row_at)
            || used.count_ones() as usize != self.nodes.len()
        {
            return None;
        }
        Some(Row {
            column,
            limit,
            minimum,
            matrix,
            previous,
            current,
            query,
            letter,
            global_ic,
            method_ic,
        })
    }
}

/// Match from the loop header. The caller must establish distinct cache sites
/// in the function and reject writes to any live temporaries it cannot restore.
pub fn recognize(
    view: &ModuleView<'_>,
    code: impl Iterator<Item = (usize, DecodedOp)>,
    live: impl Fn(u8) -> bool,
) -> Option<Row> {
    use DecodedOp::*;
    let mut code = code.peekable();
    let (head_pc, head) = code.next()?;
    let (JLess {
        a: column,
        b: limit,
        target,
    }
    | JLessN {
        a: column,
        b: limit,
        target,
    }) = head
    else {
        return None;
    };
    let (Jmp { target: exit } | Jmp32 { target: exit }) = code.next()?.1 else {
        return None;
    };
    if target != code.peek()?.0 {
        return None;
    }
    let mut graph = Expressions {
        regs: std::array::from_fn(|r| Value::Input(r as u8)),
        nodes: Vec::new(),
        written: [false; 256],
        copied: [false; 256],
    };
    // Bound both recognition work on untrusted bytecode and the expression mask.
    for _ in 0..40 {
        let (_, op) = code.next()?;
        let PutByVal { obj, key, val } = op else {
            if live(graph.read(op, view)?) {
                return None;
            }
            continue;
        };
        let (_, test) = code.next()?;
        let (_, join) = code.next()?;
        let (assignment, assign) = code.next()?;
        let (increment, step) = code.next()?;
        let (_, jump) = code.next()?;
        let (after, _) = code.next()?;
        let (JLess {
            a,
            b: minimum,
            target: yes,
        }
        | JLessN {
            a,
            b: minimum,
            target: yes,
        }) = test
        else {
            return None;
        };
        if yes != assignment
            || !matches!(join, Jmp { target } | Jmp32 { target } if target == increment)
            || !matches!(assign, Mov { dst, src } if dst == minimum && src == a)
            || !matches!(step, IncDec { dst, old, delta: 1 } if dst == column && old == column)
            || !matches!(jump, Jmp { target } | Jmp32 { target } if target == head_pc)
            || after != exit
            || graph.regs[a as usize] != graph.regs[val as usize]
            || graph.regs[obj as usize] != Value::Input(obj)
            || graph.written[column as usize]
            || graph.written[minimum as usize]
            || column == minimum
        {
            return None;
        }
        let row = graph.row(
            obj,
            graph.regs[key as usize],
            graph.regs[val as usize],
            column,
            limit,
            minimum,
        )?;
        // Both loop-carried updates must leave the matrix, strings and row bounds invariant.
        if [
            row.query,
            row.letter,
            obj,
            row.limit,
            row.previous,
            row.current,
        ]
        .into_iter()
        .any(|r| r == column || r == minimum || graph.written[r as usize])
        {
            return None;
        }
        return Some(row);
    }
    None
}
