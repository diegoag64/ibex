//! @ref LLP 0004#enumerable-record-comparisons — count differences on matching shapes.
use crate::analyze::{DecodedOp, FuncAnalysis, RegSet, op_use_def};
use crate::emit::EmitCtx;
use DecodedOp::*;
use std::fmt::Write;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Source {
    base: u8,
    field: Option<(u16, u8)>,
}

impl Source {
    fn same(self, other: Self) -> bool {
        self.base == other.base && self.field.map(|f| f.0) == other.field.map(|f| f.0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Value {
    Unknown,
    Source(Source),
    Global,
    Method,
    Keys(usize),
    Index,
    Length,
    Key,
    Excluded,
    Field(usize),
    Membership,
}

struct Call {
    global: u16,
    global_ic: u8,
    method: u16,
    method_ic: u8,
    source: Source,
}

struct Scan {
    bump: usize,
    counter: u8,
    skip: Option<u32>,
    fused_backedge: bool,
}

struct Reader<'a> {
    fa: &'a FuncAnalysis,
    i: usize,
    values: [Value; 256],
}

impl Reader<'_> {
    fn take(&mut self) -> Option<DecodedOp> {
        let op = self.fa.insts.get(self.i)?.op;
        self.i += 1;
        Some(op)
    }

    fn pc(&self) -> Option<usize> {
        Some(self.fa.insts.get(self.i)?.pc)
    }

    fn set(&mut self, reg: u8, value: Value) {
        self.values[reg as usize] = value;
    }

    fn expect(&self, reg: u8, value: Value) -> Option<()> {
        (self.values[reg as usize] == value).then_some(())
    }

    fn source(&self, reg: u8) -> Option<Source> {
        match self.values[reg as usize] {
            Value::Source(s) => Some(s),
            _ => None,
        }
    }

    // Each scan must establish its own key, length and field values. Only the
    // original source registers and the two key arrays can cross these boundaries.
    fn forget_temporaries(&mut self) {
        for (reg, value) in self.values.iter_mut().enumerate() {
            match value {
                Value::Source(s) if s.base as usize == reg && s.field.is_none() => {}
                Value::Keys(_) => {}
                _ => *value = Value::Unknown,
            }
        }
    }

    fn member(&mut self) -> Option<()> {
        if let GetById { dst, obj, atom, ic } = self.fa.insts.get(self.i)?.op {
            let s = self.source(obj)?;
            if s.field.is_some() {
                return None;
            }
            self.i += 1;
            self.set(
                dst,
                Value::Source(Source {
                    base: s.base,
                    field: Some((atom, ic)),
                }),
            );
        }
        Some(())
    }

    fn keys(&mut self, side: usize) -> Option<Call> {
        let GetGlobalById {
            dst,
            atom: global,
            ic: global_ic,
        } = self.take()?
        else {
            return None;
        };
        self.set(dst, Value::Global);
        while let Mov { dst, src } = self.fa.insts.get(self.i)?.op {
            self.i += 1;
            self.set(dst, self.values[src as usize]);
        }
        let (dst, source, method, method_ic) = match self.take()? {
            CallProp1 {
                dst,
                obj,
                a0,
                atom,
                ic,
            } => {
                self.expect(obj, Value::Global)?;
                (dst, self.source(a0)?, atom, ic)
            }
            GetById { dst, obj, atom, ic } => {
                self.expect(obj, Value::Global)?;
                self.set(dst, Value::Method);
                self.member()?;
                let CallThis1 {
                    dst,
                    callee,
                    this_r,
                    a0,
                } = self.take()?
                else {
                    return None;
                };
                self.expect(this_r, Value::Global)?;
                self.expect(callee, Value::Method)?;
                (dst, self.source(a0)?, atom, ic)
            }
            _ => return None,
        };
        self.set(dst, Value::Keys(side));
        Some(Call {
            global,
            global_ic,
            method,
            method_ic,
            source,
        })
    }

    fn field_value(&mut self, source: Source, side: usize) -> Option<()> {
        self.member()?;
        let GetByVal { dst, obj, key } = self.take()? else {
            return None;
        };
        self.expect(key, Value::Key)?;
        self.source(obj)?.same(source).then_some(())?;
        self.set(dst, Value::Field(side));
        Some(())
    }

    fn equality(&mut self, left: Value, right: Value) -> Option<usize> {
        let JStrictEq { a, b, target } = self.take()? else {
            return None;
        };
        let (a, b) = (self.values[a as usize], self.values[b as usize]);
        ((a == left && b == right) || (a == right && b == left)).then_some(target)
    }

    fn scan(&mut self, side: usize, sources: &[Call; 2]) -> Option<Scan> {
        let LoadZero(index) = self.take()? else {
            return None;
        };
        self.set(index, Value::Index);
        let header = self.i;
        let GetLength { dst, obj } = self.take()? else {
            return None;
        };
        self.expect(obj, Value::Keys(side))?;
        self.set(dst, Value::Length);
        let (JLess { a, b, target } | JLessN { a, b, target }) = self.take()? else {
            return None;
        };
        (a == index && b == dst).then_some(())?;
        self.expect(a, Value::Index)?;
        self.expect(b, Value::Length)?;
        let (Jmp { target: exit } | Jmp32 { target: exit }) = self.take()? else {
            return None;
        };
        let body = self.i;
        (self.pc()? == target).then_some(())?;
        let GetByVal { dst, obj, key } = self.take()? else {
            return None;
        };
        (key == index).then_some(())?;
        self.expect(key, Value::Index)?;
        self.expect(obj, Value::Keys(side))?;
        self.set(dst, Value::Key);
        let skip = if let LoadStr { dst, sid } = self.fa.insts.get(self.i)?.op {
            self.i += 1;
            self.set(dst, Value::Excluded);
            Some((sid, self.equality(Value::Key, Value::Excluded)?))
        } else {
            None
        };
        let latch = if side == 1 {
            self.field_value(sources[0].source, 0)?;
            self.field_value(sources[1].source, 1)?;
            self.equality(Value::Field(0), Value::Field(1))?
        } else {
            self.member()?;
            let In { dst, key, obj } = self.take()? else {
                return None;
            };
            self.expect(key, Value::Key)?;
            self.source(obj)?.same(sources[1].source).then_some(())?;
            self.set(dst, Value::Membership);
            let JTrue { cond, target } = self.take()? else {
                return None;
            };
            self.expect(cond, Value::Membership)?;
            target
        };
        let bump = self.i;
        let counter = match self.take()? {
            AddI8N { dst, src, imm: 1 }
            | IncDec {
                dst,
                old: src,
                delta: 1,
            } if dst == src => dst,
            _ => return None,
        };
        self.expect(
            counter,
            Value::Source(Source {
                base: counter,
                field: None,
            }),
        )?;
        (self.pc()? == latch && skip.is_none_or(|s| s.1 == latch)).then_some(())?;
        let advance = self.i;
        let fused_backedge = match self.take()? {
            IncAndJLessN { ra, rb, target } if ra == index && target == self.fa.insts[body].pc => {
                self.expect(rb, Value::Length)?;
                true
            }
            AddI8N { dst, src, imm: 1 } if dst == index && src == index => {
                let (Jmp { target } | Jmp32 { target }) = self.take()? else {
                    return None;
                };
                (target == self.fa.insts[header].pc).then_some(())?;
                false
            }
            _ => return None,
        };
        self.expect(index, Value::Index)?;
        (self.pc()? == exit).then_some(())?;
        // Both the skipped-key edge and the matching-value edge can bypass
        // temporaries. Neither can change a value needed at a later header or exit.
        let live = self.fa.live_in[header]
            .union(self.fa.live_in[body])
            .union(self.fa.live_in[self.i]);
        for i in body..self.i {
            let (_, mut defs) = op_use_def(self.fa.insts[i].op, self.fa.meta.num_regs);
            if i == bump {
                defs.remove(counter);
            }
            if i == advance {
                defs.remove(index);
            }
            if !defs.intersect(live).is_empty() {
                return None;
            }
        }
        Some(Scan {
            bump,
            counter,
            skip: skip.map(|s| s.0),
            fused_backedge,
        })
    }
}

pub(crate) fn emit(out: &mut String, helpers: &mut String, ctx: &EmitCtx<'_>, start: usize) {
    if !matches!(ctx.fa.insts[start].op, GetGlobalById { .. }) {
        return;
    }
    if let Some((calls, scan, fused, exit)) = recognize(ctx.fa, start) {
        let helper = include_str!("../../ibex-vm/src/dispatch_record_diff.h");
        if !helpers.contains("static int ibex_aot_record_differences(") {
            helpers.push_str(helper);
        }
        let [a, b] = calls;
        let skip = scan
            .skip
            .map_or_else(|| "0u".to_owned(), |i| format!("vm->mod_strings[{i}u]"));
        let ic = |s: Source| {
            s.field
                .map_or_else(|| "NULL".to_owned(), |(_, i)| format!("&ics[{i}u]"))
        };
        let _ = write!(
            out,
            "    if (ibex_aot_record_differences(vm, cage, &ics[{}u], &ics[{}u], {}u, r{}, {}, r{}, {}, {}, {}, {fused}u, &r{}, &budget)) {{",
            a.global_ic,
            a.method_ic,
            a.method,
            a.source.base,
            ic(a.source),
            b.source.base,
            ic(b.source),
            skip,
            u8::from(scan.skip.is_some()),
            scan.counter
        );
        for n in 0..ctx.cse.num_slots {
            let _ = write!(out, " _cse_hdr_{n} = 0u;");
        }
        let _ = writeln!(out, " goto L_pc_{exit}; }}");
    }
}

fn recognize(fa: &FuncAnalysis, start: usize) -> Option<([Call; 2], Scan, u8, usize)> {
    let values = std::array::from_fn(|i| {
        Value::Source(Source {
            base: i as u8,
            field: None,
        })
    });
    let mut r = Reader {
        fa,
        i: start,
        values,
    };
    let first = r.keys(0)?;
    r.forget_temporaries();
    let calls = [first, r.keys(1)?];
    r.forget_temporaries();
    if calls[0].global != calls[1].global || calls[0].method != calls[1].method {
        return None;
    }
    let changed = r.scan(1, &calls)?;
    r.forget_temporaries();
    let missing = r.scan(0, &calls)?;
    if changed.counter != missing.counter || changed.skip != missing.skip {
        return None;
    }
    let mut written = RegSet::EMPTY;
    for i in start..r.i {
        let defs = op_use_def(fa.insts[i].op, fa.meta.num_regs).1;
        if defs.contains(changed.counter) && i != changed.bump && i != missing.bump {
            return None;
        }
        written.union_with(defs);
    }
    if calls.iter().any(|c| written.contains(c.source.base)) {
        return None;
    }
    written.remove(changed.counter);
    if !written.intersect(fa.live_in[r.i]).is_empty() {
        return None;
    }
    let fused = u8::from(changed.fused_backedge) + u8::from(missing.fused_backedge);
    Some((calls, changed, fused, r.pc()?))
}

/// @ref LLP 0004#enumerable-record-comparisons — same proof as the AOT emitter.
/// Return the live register and PIC indices for two field sources. The
/// optional string index is one-based. Zero means no excluded key.
pub fn record_comparison(fa: &FuncAnalysis, start: usize) -> Option<(u64, u64, u32)> {
    let ([a, b], scan, fused, exit) = recognize(fa, start)?;
    let fields = u64::from_le_bytes([
        a.global_ic,
        a.method_ic,
        a.source.base,
        a.source.field?.1,
        b.source.base,
        b.source.field?.1,
        scan.counter,
        fused,
    ]);
    let extra = u64::from(a.method) | (scan.skip.map_or(0, |s| u64::from(s) + 1) << 16);
    Some((fields, extra, exit.try_into().ok()?))
}
