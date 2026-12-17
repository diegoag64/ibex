//! Strip-mine rows of in-place numeric stencils and interchange the two
//! innermost loops. The left and upper neighbours always precede the store,
//! the right and lower neighbours always follow it, in either traversal.
//! @ref LLP 0004#tiled-numeric-stencils — prove a complete tile before reordering stores

use crate::analyze::{DecodedOp::*, FuncAnalysis, Inst, RegSet, op_use_def};
use crate::loop_opt::affine::emit_array_guard;
use std::fmt::Write;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Limit {
    Cell(u8),
    Register(u8),
}

struct Header {
    index: u8,
    limit: Limit,
    start: usize,
    end: usize,
}

fn header(fa: &FuncAnalysis, top: usize) -> Option<Header> {
    let code = &fa.insts[top..];
    let load = match code.first()?.op {
        LoadCell { dst, cell } => Some((dst, cell)),
        _ => None,
    };
    let skip = usize::from(load.is_some());
    let Le { dst, a, b } = code.get(skip)?.op else {
        return None;
    };
    let JTrue { cond, target } = code.get(skip + 1)?.op else {
        return None;
    };
    let (Jmp { target: exit } | Jmp32 { target: exit }) = code.get(skip + 2)?.op else {
        return None;
    };
    let start = top + skip + 3;
    let end = *fa.pc_to_idx.get(&exit)?;
    if dst != cond
        || dst == a
        || fa.insts.get(start)?.pc != target
        || end <= start
        || !matches!(fa.insts[end-1].op, Jmp { target } | Jmp32 { target } if target == code[0].pc)
    {
        return None;
    }
    let limit = match load {
        Some((d, cell)) if d == b && d != a => Limit::Cell(cell),
        Some(_) => return None,
        None => Limit::Register(b),
    };
    Some(Header {
        index: a,
        limit,
        start,
        end,
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Value {
    Unknown,
    Row(i32),
    Pitch(Limit),
    Cursor(i32, i32),
    One,
    Column,
    NextColumn,
    Left,
    Number(usize),
}

struct Grid {
    row: u8,
    height: Limit,
    width: Limit,
    pitch: Limit,
    output: u8,
    arrays: RegSet,
    scalars: RegSet,
    factor: Option<u8>,
    body: String,
}

fn writes(fa: &FuncAnalysis, code: &[Inst]) -> RegSet {
    let mut regs = RegSet::EMPTY;
    for inst in code {
        regs.union_with(op_use_def(inst.op, fa.meta.num_regs).1);
    }
    regs
}

fn detect(fa: &FuncAnalysis, top: usize) -> Option<Grid> {
    use Value::*;
    let rows = header(fa, top)?;
    if rows.end - top > 100 || !fa.handlers.is_empty() {
        return None;
    }
    let code = &fa.insts;
    let row = rows.index;
    let inner = (rows.start..rows.end).find(|&i| matches!(code[i].op, Le { .. }))?;
    let inner =
        inner - usize::from(inner > rows.start && matches!(code[inner - 1].op, LoadCell { .. }));
    let cols = header(fa, inner)?;
    if cols.end + 2 != rows.end
        || !matches!(code[cols.end].op, IncDec { dst, old: src, delta: 1 } | AddI8N { dst, src, imm: 1 } if dst == row && src == row)
        || writes(fa, &code[top..cols.end]).contains(row)
    {
        return None;
    }
    // No other register modified in the nest can be observed at the next
    // outer test, including on the zero-trip exit from that test.
    let changed = writes(fa, &code[top..rows.end]);
    let mut live = changed.intersect(fa.live_in[top]);
    live.remove(row);
    let invariant = |r| !changed.contains(r);
    let stable = |limit| match limit {
        Limit::Cell(r) | Limit::Register(r) => invariant(r),
    };
    if !live.is_empty() || !stable(rows.limit) || !stable(cols.limit) {
        return None;
    }

    let mut values = [Unknown; 256];
    values[row as usize] = Row(0);
    let mut pitch = None;
    let mut output = None;
    for inst in &code[rows.start..inner] {
        let v = |r: u8| values[r as usize];
        let (dst, val) = match inst.op {
            LoadI8 { dst, imm: 1 } => (dst, One),
            LoadCell { dst, cell } if invariant(cell) => (dst, Pitch(Limit::Cell(cell))),
            Mov { dst, src } => (dst, v(src)),
            AddI8N { dst, src, imm }
            | IncDec {
                dst,
                old: src,
                delta: imm,
            } => match v(src) {
                Row(dr) => (dst, Row(dr + i32::from(imm))),
                Cursor(dr, dc) => (dst, Cursor(dr, dc + i32::from(imm))),
                _ => return None,
            },
            Add { dst, a, b } | AddN { dst, a, b } if v(b) == One && v(a) == Row(0) => {
                (dst, Row(1))
            }
            Mul { dst, a, b } | MulN { dst, a, b } => {
                let Row(dr @ -1..=1) = v(a) else { return None };
                let p = match v(b) {
                    Pitch(p) => p,
                    Unknown if invariant(b) => Limit::Register(b),
                    _ => return None,
                };
                if pitch.replace(p).is_some_and(|prev| prev != p) {
                    return None;
                }
                (dst, Cursor(dr, 0))
            }
            GetByVal { dst, obj, key }
                if v(key) == Cursor(0, 0) && invariant(obj) && output.is_none() =>
            {
                output = Some(obj);
                (dst, Left)
            }
            _ => return None,
        };
        values[dst as usize] = val;
    }
    let output = output?;
    if values[cols.index as usize] != One {
        return None;
    }
    values[cols.index as usize] = Column;
    for r in writes(fa, &code[inner..cols.start]).iter() {
        values[r as usize] = Unknown;
    }
    let mut grid = Grid {
        row,
        height: rows.limit,
        width: cols.limit,
        pitch: pitch?,
        output,
        arrays: RegSet::EMPTY,
        scalars: RegSet::EMPTY,
        factor: None,
        body: String::new(),
    };
    grid.arrays.insert(output);
    // Interpret address arithmetic symbolically. Numeric operations are
    // emitted once each, in bytecode order, with no reassociation.
    let mut inputs = RegSet::EMPTY;
    let mut defs = RegSet::EMPTY;
    let mut result = None;
    let initial = values;
    for inst in &code[cols.start..cols.end - 1] {
        let (uses, writes) = op_use_def(inst.op, fa.meta.num_regs);
        inputs.union_with(uses.difference(defs));
        defs.union_with(writes);
        let v = |r: u8| values[r as usize];
        let pc = inst.pc;
        let (dst, val) = match inst.op {
            Mov { dst, src } => (dst, v(src)),
            IncDec {
                dst,
                old: src,
                delta,
            }
            | AddI8N {
                dst,
                src,
                imm: delta,
            } => match v(src) {
                Cursor(dr, dc) => (dst, Cursor(dr, dc + i32::from(delta))),
                Column if delta == 1 => (dst, NextColumn),
                _ => return None,
            },
            GetByVal { dst, obj, key } if invariant(obj) && result.is_none() => {
                grid.arrays.insert(obj);
                match (obj == output, v(key)) {
                    (true, Cursor(-1, 1)) => {
                        writeln!(grid.body, "                double _t{pc} = _up;").ok()?
                    }
                    (true, Cursor(0, 2)) | (true, Cursor(1, 1)) | (false, Cursor(0, 1)) => {
                        let shift = match v(key) {
                            Cursor(0, 2) => " + 1",
                            Cursor(1, 1) => " + _pitch",
                            _ => "",
                        };
                        writeln!(grid.body, "                double _t{pc}; __builtin_memcpy(&_t{pc}, _base{obj} + 8u * (_at{shift}), 8);").ok()?;
                    }
                    _ => return None,
                }
                (dst, Number(pc))
            }
            Add { dst, a, b }
            | AddN { dst, a, b }
            | Sub { dst, a, b }
            | SubN { dst, a, b }
            | Mul { dst, a, b }
            | MulN { dst, a, b }
            | Div { dst, a, b }
            | DivN { dst, a, b } => {
                if matches!(inst.op, Mul { .. } | MulN { .. }) && invariant(a) {
                    grid.factor.get_or_insert(a);
                }
                let mut operand = |r| match v(r) {
                    Number(id) => Some(format!("_t{id}")),
                    Left => Some("_left[_k]".to_string()),
                    Unknown if invariant(r) => {
                        grid.scalars.insert(r);
                        Some(format!("_s{r}"))
                    }
                    _ => None,
                };
                let op = match inst.op {
                    Add { .. } | AddN { .. } => '+',
                    Sub { .. } | SubN { .. } => '-',
                    Mul { .. } | MulN { .. } => '*',
                    _ => '/',
                };
                writeln!(
                    grid.body,
                    "                double _t{pc} = {} {op} {};",
                    operand(a)?,
                    operand(b)?
                )
                .ok()?;
                (dst, Number(pc))
            }
            PutByVal { obj, key, val }
                if obj == output && v(key) == Cursor(0, 1) && result.is_none() =>
            {
                let Number(id) = v(val) else { return None };
                result = Some(id);
                continue;
            }
            _ => return None,
        };
        values[dst as usize] = val;
    }
    let result = result?;
    // Check the induction hypothesis for every input read before definition.
    // Header temporaries must not be used, even as copied cursors.
    let mut carry = false;
    for r in inputs.iter().filter(|&r| !invariant(r)) {
        let after = values[r as usize];
        match initial[r as usize] {
            Cursor(dr, dc) if after == Cursor(dr, dc + 1) => {}
            Left if after == Number(result) => carry = true,
            Column if r == cols.index && after == NextColumn => {}
            _ => return None,
        }
    }
    if !carry || !inputs.contains(cols.index) || !grid.arrays.intersect(grid.scalars).is_empty() {
        return None;
    }
    writeln!(grid.body, "                _up = _left[_k] = _t{result};").ok()?;
    Some(grid)
}

fn emit_dimension(out: &mut String, name: &str, limit: Limit) {
    let _ = writeln!(out, "        uint32_t _{name}; {{");
    match limit {
        Limit::Cell(r) => {
            let _ = writeln!(
                out,
                "            if ((r{r} & PTAG_MASK) != PTAG_CELL) break; uint32_t sv; memcpy(&sv, cage + (uint32_t)r{r} + OFF_UPVAL_VALUE, 4); uint64_t v = unpack_sv(cage, sv);"
            );
        }
        Limit::Register(r) => {
            let _ = writeln!(out, "            uint64_t v = r{r};");
        }
    }
    let _ = writeln!(
        out,
        "            double d = u64_to_f64(v); if (v >= FIRST_TAG_BITS || !(d >= 1 && d <= 2147483647 && trunc(d) == d)) break; _{name} = (uint32_t)d; }}"
    );
}

pub(crate) fn emit(out: &mut String, fa: &FuncAnalysis, top: usize) {
    let Some(grid) = detect(fa, top) else {
        return;
    };
    let row = grid.row;
    let x = grid.output;
    out.push_str("    do { /* tiled numeric stencil */\n");
    emit_dimension(out, "row", Limit::Register(row));
    emit_dimension(out, "height", grid.height);
    emit_dimension(out, "width", grid.width);
    emit_dimension(out, "pitch", grid.pitch);
    out.push_str("        if (_pitch < _width + 2u || _row > _height || budget <= 1u) break;\n");
    // Reserve the last unit for ordinary code. A full row charges one
    // backedge per column plus the outer backedge, including the final row.
    out.push_str(
        "        uint32_t _rows = _height - _row + 1u;
        uint32_t _available = (budget - 1u) / (_width + 1u);
        if (_rows > _available) _rows = _available;
        _rows -= _rows % 4u;
        if (!_rows) break;\n",
    );
    for r in grid.scalars.iter() {
        let _ = writeln!(
            out,
            "        if (r{r} >= FIRST_TAG_BITS) break; double _s{r} = u64_to_f64(r{r});"
        );
    }
    for r in grid.arrays.iter() {
        // Distinct views can overlap. Only ordinary arrays own disjoint storage.
        emit_array_guard(out, r, r == x, false);
        let _ = writeln!(
            out,
            "        if (cage[(uint32_t)r{r}] != CELL_ARRAY) break;"
        );
        let _ = writeln!(
            out,
            "        if ((uint64_t)(_row + _rows) * _pitch + _width >= _len{r}) break;"
        );
    }
    for r in grid.arrays.iter().filter(|&r| r != x) {
        let _ = writeln!(out, "        if (_data{r} == _data{x}) break;");
    }
    // Only the destination is restricted. Inputs may share storage with
    // one another, but every input backing store differs from the output.
    for r in grid.arrays.iter() {
        let qualifier = if r == x {
            "uint8_t *restrict"
        } else {
            "const uint8_t *"
        };
        let _ = writeln!(out, "        {qualifier} _base{r} = _data{r};");
    }
    // Keep a unit multiplier off the recurrence path. Share the short tail.
    if let Some(r) = grid.factor {
        let _ = writeln!(
            out,
            "        if (_s{r} == 1.0) {{ const double _s{r} = 1.0;"
        );
        emit_tiles(out, &grid, 8);
        out.push_str("        } else {\n");
        emit_tiles(out, &grid, 8);
        out.push_str("        }\n");
    } else {
        emit_tiles(out, &grid, 8);
    }
    emit_tiles(out, &grid, 4);
    let _ = writeln!(
        out,
        "        r{row} = f64_to_u64((double)_row);\n    }} while (0);"
    );
}

fn emit_tiles(out: &mut String, grid: &Grid, rows: usize) {
    let x = grid.output;
    let _ = writeln!(out, "
        while (_rows >= {rows}u) {{
            budget -= {rows}u * (_width + 1u);
            double _left[{rows}];
            for (size_t _k = 0; _k < {rows}; ++_k) __builtin_memcpy(&_left[_k], _base{x} + 8u * ((_row + _k) * _pitch), 8);
            for (uint32_t _col = 1; _col <= _width; ++_col) {{
                double _up; __builtin_memcpy(&_up, _base{x} + 8u * ((size_t)(_row - 1u) * _pitch + _col), 8);
                #pragma clang loop unroll(full)
                for (size_t _k = 0; _k < {rows}; ++_k) {{
                size_t _at = (_row + _k) * _pitch + _col;
{}                uint64_t _bits = f64_to_u64(_up); __builtin_memcpy(_base{x} + 8u * _at, &_bits, 8);
                }}
            }}
            _rows -= {rows}u; _row += {rows}u;
        }}", grid.body);
}
