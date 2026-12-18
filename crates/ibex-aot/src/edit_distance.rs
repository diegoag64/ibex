//! Recognize the three costs of a unit-cost edit-distance row by their operands.
//! @ref LLP 0004#byte-edit-distance-rows — resume at the original loop header.
use crate::analyze::{DecodedOp, RegSet};
use crate::emit::EmitCtx;
use std::fmt::Write;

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

struct Row {
    column: u8,
    limit: u8,
    minimum: u8,
    matrix: u8,
    previous: u8,
    current: u8,
    query: u8,
    letter: u8,
    global_ic: u8,
    method_ic: u8,
}

// Registers can be reused between any two operations. Keep the reaching values
// and intern equal expressions, including repeated sums used to index the rows.
struct Expressions {
    regs: [Value; 256],
    nodes: Vec<Expr>,
    written: RegSet,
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

    fn read(&mut self, op: DecodedOp, ctx: &EmitCtx<'_>) -> Option<()> {
        use DecodedOp::*;
        let val = |r: u8| self.regs[r as usize];
        let named = |atom: u16, name: &[u8]| {
            ctx.view
                .string_entry(atom.into())
                .is_some_and(|s| !s.is_two_byte && s.raw == name)
        };
        let (dst, value) = match op {
            LoadZero(dst) => (dst, Value::Zero),
            LoadI8 { dst, imm: 1 } => (dst, Value::One),
            Mov { dst, src } => (dst, val(src)),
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
        self.written.insert(dst);
        Some(())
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

fn recognize(ctx: &EmitCtx<'_>, top: usize) -> Option<Row> {
    use DecodedOp::*;
    let fa = ctx.fa;
    let code = &fa.insts[top..];
    let [head, skip, body, ..] = code else {
        return None;
    };
    let (JLess {
        a: column,
        b: limit,
        target,
    }
    | JLessN {
        a: column,
        b: limit,
        target,
    }) = head.op
    else {
        return None;
    };
    let (Jmp { target: exit } | Jmp32 { target: exit }) = skip.op else {
        return None;
    };
    if target != body.pc {
        return None;
    }
    let mut graph = Expressions {
        regs: std::array::from_fn(|r| Value::Input(r as u8)),
        nodes: Vec::new(),
        written: RegSet::EMPTY,
    };
    // Bound both recognition work on untrusted bytecode and the expression mask.
    for (i, inst) in code.iter().enumerate().skip(2).take(40) {
        let PutByVal { obj, key, val } = inst.op else {
            graph.read(inst.op, ctx)?;
            continue;
        };
        let [test, join, assign, step, jump, after, ..] = code.get(i + 1..)? else {
            return None;
        };
        let (JLess {
            a,
            b: minimum,
            target: yes,
        }
        | JLessN {
            a,
            b: minimum,
            target: yes,
        }) = test.op
        else {
            return None;
        };
        if yes != assign.pc
            || !matches!(join.op, Jmp { target } | Jmp32 { target } if target == step.pc)
            || !matches!(assign.op, Mov { dst, src } if dst == minimum && src == a)
            || !matches!(step.op, IncDec { dst, old, delta: 1 } if dst == column && old == column)
            || !matches!(jump.op, Jmp { target } | Jmp32 { target } if target == head.pc)
            || after.pc != exit
            || graph.regs[a as usize] != graph.regs[val as usize]
            || graph.regs[obj as usize] != Value::Input(obj)
            || graph.written.contains(column)
            || graph.written.contains(minimum)
            || column == minimum
            || !graph.written.intersect(fa.live_in[top]).is_empty()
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
        .any(|r| r == column || r == minimum || graph.written.contains(r))
            || !crate::emit::loop_fast::distinct_sites(fa)
        {
            return None;
        }
        return Some(row);
    }
    None
}

pub(crate) fn emit(out: &mut String, helpers: &mut String, ctx: &EmitCtx<'_>, top: usize) {
    let Some(Row {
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
    }) = recognize(ctx, top)
    else {
        return;
    };
    helpers.push_str(include_str!("edit_distance.c"));
    let _ = writeln!(
        out,
        "    {{ uint32_t n = ibex_aot_edit_row(vm, cage, &ics[{global_ic}], &ics[{method_ic}], r{matrix}, r{query}, r{letter}, r{column}, r{limit}, r{previous}, r{current}, &r{minimum}, budget);"
    );
    let _ = write!(
        out,
        "      if (n) {{ budget -= n; r{column} = f64_to_u64(u64_to_f64(r{column}) + n);"
    );
    for i in 0..ctx.cse.num_slots {
        let _ = write!(out, " _cse_hdr_{i} = 0u;");
    }
    out.push_str(" } }\n");
}
