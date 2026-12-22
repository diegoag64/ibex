//! Numeric record rows and their guarded chunk emitter.
use super::{Context, declare, math_guard, numeric};
use crate::analyze::{DecodedOp::*, FuncAnalysis, Inst, RegSet, op_use_def};
use crate::loop_opt::emit_unboxed_body;
use crate::loop_opt_typed::{emit_unary_math, resolve_math_intrinsic};
use std::fmt::Write;

// @ref LLP 0031.024#two-receivers — the second input never receives stores.
#[derive(Clone, Copy)]
enum Source {
    Fixed(u8),
    Indexed { array: u8, element: u8 },
    Neighbor { element: u8, next: bool },
}

impl Source {
    fn receiver(self) -> u8 {
        match self {
            Self::Fixed(r) => r,
            Self::Indexed { element, .. } | Self::Neighbor { element, .. } => element,
        }
    }
}

struct ArmSites {
    yes: std::ops::Range<usize>,
    no: std::ops::Range<usize>,
}

struct Field {
    atom: u16,
    ic: u8,
    secondary: bool,
}

// @ref LLP 0031.019#commit-one-row — guard every site before publishing a row.
#[derive(Default)]
struct Row {
    // One slot and one current value per property, even across a put followed by a get.
    fields: Vec<Field>,
    source: Option<Source>,
    sites: Vec<(usize, u8)>,
    stores: Vec<usize>,
    inputs: RegSet,
    defs: RegSet,
    body: String,
    math: Vec<(u8, u8, u32)>, // global site, method site, builtin id
    arm_end: Option<usize>,
    cold: Option<(u8, Box<Row>)>,
    arms: Option<ArmSites>,
}

impl Row {
    fn field(&mut self, atom: u16, ic: u8, secondary: bool) -> Option<usize> {
        let index = self
            .fields
            .iter()
            .position(|f| f.atom == atom && f.secondary == secondary)
            .unwrap_or(self.fields.len());
        if index >= 6 {
            return None;
        }
        if index == self.fields.len() {
            self.fields.push(Field {
                atom,
                ic,
                secondary,
            });
        }
        self.sites.push((index, ic));
        Some(index)
    }

    fn plan(ctx: &Context<'_>, part: &RecordLoop<'_>, mut reserved: RegSet) -> Option<Self> {
        let RecordLoop {
            obj, index, code, ..
        } = *part;
        let mut row = Self::default();
        if let Some(pos) = code.iter().position(|i| matches!(i.op, JLess { .. })) {
            row.conditional_update(ctx, obj, code, pos, reserved)?;
        } else {
            let mut code = code;
            // Discover the input before matching calls. Neither a pointer
            // temporary nor an arithmetic destination may clobber it.
            let mut sources = RegSet::EMPTY;
            // @ref LLP 0031.029#indexed-neighbor — classify this before
            // scanning for an invariant object. Only the storage is invariant.
            if let [shift, get, rest @ ..] = code
                && let AddI8N {
                    dst: scratch,
                    src,
                    imm,
                } = shift.op
                && let GetByVal {
                    dst: element,
                    obj: array,
                    key,
                } = get.op
            {
                let counted = part.counted_exit.is_some();
                let mut live = ctx.fa.live_in_at_pc(get.pc + get.len);
                live.remove(element);
                if array != part.array
                    || src != index
                    || scratch != key
                    || !(imm == -1 || (imm == 1 && counted))
                    || (reserved.contains(scratch) && (counted || scratch != part.len))
                    || live.contains(scratch)
                {
                    return None;
                }
                row.source = Some(Source::Neighbor {
                    element,
                    next: imm == 1,
                });
                sources.insert(element);
                code = rest;
            } else if let Some((first, rest)) = code.split_first()
                && let GetByVal {
                    dst: element,
                    obj: array,
                    key,
                } = first.op
            {
                if key != index || element == array {
                    return None;
                }
                row.source = Some(Source::Indexed { array, element });
                sources.insert(array);
                sources.insert(element);
                code = rest;
            } else {
                for (i, inst) in code.iter().enumerate() {
                    if let GetById { obj: r, .. } = inst.op
                        && r != obj
                        && !(i > 0 && matches!(code[i-1].op,GetGlobalById{dst,..} if dst==r))
                    {
                        row.source = Some(Source::Fixed(r));
                        sources.insert(r);
                        break;
                    }
                }
            }
            if !reserved.intersect(sources).is_empty() {
                return None;
            }
            reserved.union_with(sources);
            row.segments(ctx, obj, code, reserved)?;
            if !sources.intersect(row.inputs.union(row.defs)).is_empty()
                || (matches!(row.source, Some(Source::Neighbor { .. })) && !row.stores.is_empty())
            {
                return None;
            }
        }
        (row.fields.iter().any(|f| !f.secondary)
            && (row.source.is_none() || row.fields.iter().any(|f| f.secondary))
            && !row.defs.contains(obj))
        .then_some(row)
    }

    // @ref LLP 0031.023#numeric-segments — only the interval between this
    // lookup and its call holds pointers. Other segments may reuse the registers.
    fn segments(
        &mut self,
        ctx: &Context<'_>,
        obj: u8,
        mut code: &[Inst],
        reserved: RegSet,
    ) -> Option<()> {
        while let Some(pos) = code
            .iter()
            .position(|i| matches!(i.op, GetGlobalById { .. }))
        {
            self.linear(ctx, obj, &code[..pos])?;
            let GetGlobalById {
                dst: receiver,
                atom,
                ic: gi,
            } = code[pos].op
            else {
                return None;
            };
            let name = ctx.view.string_entry(atom.into())?;
            if self.math.len() == 3
                || name.is_two_byte
                || name.raw != b"Math"
                || reserved.contains(receiver)
            {
                return None;
            }
            code = &code[pos + 1..];
            let end = code
                .iter()
                .position(|i| matches!(i.op, CallThis1 { .. } | CallProp1 { .. }))?;
            let call = &code[end];
            let mut pointers = RegSet::EMPTY;
            pointers.insert(receiver);
            let (dst, a0, atom, mi, args) = match call.op {
                CallThis1 {
                    dst,
                    callee,
                    this_r,
                    a0,
                } => {
                    let (load, args) = code[..end].split_first()?;
                    let GetById {
                        obj: base,
                        dst: method,
                        atom,
                        ic,
                    } = load.op
                    else {
                        return None;
                    };
                    if base != receiver
                        || this_r != receiver
                        || method != callee
                        || method == receiver
                        || reserved.contains(method)
                    {
                        return None;
                    }
                    pointers.insert(method);
                    (dst, a0, atom, ic, args)
                }
                CallProp1 {
                    dst,
                    obj: base,
                    atom,
                    ic,
                    a0,
                } if base == receiver => (dst, a0, atom, ic, &code[..end]),
                _ => return None,
            };
            let (bid, op) = resolve_math_intrinsic(ctx.view, atom, 1)?;
            if !matches!(
                op,
                "sqrt" | "fabs" | "floor" | "ceil" | "trunc" | "js_round"
            ) {
                return None;
            }
            let mut live = ctx.fa.live_in_at_pc(call.pc + call.len);
            live.remove(dst);
            if pointers.contains(a0)
                || !live.intersect(pointers).is_empty()
                || args.iter().any(|i| {
                    let (uses, defs) = op_use_def(i.op, ctx.fa.meta.num_regs);
                    !uses.union(defs).intersect(pointers).is_empty()
                })
            {
                return None;
            }
            self.linear(ctx, obj, args)?;
            if !self.defs.contains(a0) {
                self.inputs.insert(a0);
            }
            self.defs.insert(dst);
            self.math.push((gi, mi, bid));
            emit_unary_math(&mut self.body, dst, a0, op, "            ");
            code = &code[end + 1..];
        }
        self.linear(ctx, obj, code)
    }

    // Consume one ordered test and its false jump. No store may precede
    // the first test or be conditional on just the first of two predicates.
    fn predicate(
        &mut self,
        ctx: &Context<'_>,
        obj: u8,
        code: &[Inst],
        pos: usize,
    ) -> Option<usize> {
        let JLess { a, b, target } = code[pos].op else {
            return None;
        };
        let Jmp { target: skip } = code.get(pos + 1)?.op else {
            return None;
        };
        if code.get(pos + 2)?.pc != target || skip <= target {
            return None;
        }
        self.linear(ctx, obj, &code[..pos])?;
        if !self.stores.is_empty() {
            return None;
        }
        for r in [a, b] {
            if !self.defs.contains(r) {
                self.inputs.insert(r);
            }
        }
        let _ = writeln!(self.body, "            if (_d{a} < _d{b}) {{");
        Some(skip)
    }

    fn arm(&mut self, ctx: &Context<'_>, obj: u8, code: &[Inst], reserved: RegSet) -> Option<()> {
        if !matches!(code.last()?.op, PutById { .. }) {
            return None;
        }
        self.segments(ctx, obj, code, reserved)?;
        (self.stores.len() <= 2).then_some(())
    }

    // @ref LLP 0031.027#validate-the-arms — only staged fields can carry
    // a new value through a join. An else has a single common commit.
    fn conditional_update(
        &mut self,
        ctx: &Context<'_>,
        obj: u8,
        code: &[Inst],
        pos: usize,
        reserved: RegSet,
    ) -> Option<()> {
        let skip = self.predicate(ctx, obj, code, pos)?;
        let rest = &code[pos + 2..];
        let split = rest.iter().position(|i| i.pc == skip)?;
        let (yes, no) = rest.split_at(split);
        let end = if let Jmp { target } = yes.last()?.op {
            // An else is allowed only for a single shared destination.
            let n = no.iter().position(|i| i.pc == target)?;
            let prefix = self.defs;
            let start = self.sites.len();
            self.body.push_str("                if (!_yes) break;\n");
            self.arm(ctx, obj, &yes[..yes.len() - 1], reserved)?;
            let first = self.defs;
            let [field] = self.stores[..] else {
                return None;
            };
            self.stores.clear();
            self.defs = prefix;
            let mid = self.sites.len();
            self.body
                .push_str("            } else {\n                if (!_no) break;\n");
            self.arm(ctx, obj, &no[..n], reserved)?;
            // Either warm arm must prove *every* preloaded field safe.
            // Every executed access still checks its own cache, including puts.
            let fields = |range: std::ops::Range<usize>| {
                self.sites[range]
                    .iter()
                    .fold(0u8, |set, (k, _)| set | (1 << k))
            };
            let yes = start..mid;
            let no = mid..self.sites.len();
            if self.stores != [field] || fields(yes.clone()) != fields(no.clone()) {
                return None;
            }
            self.arms = Some(ArmSites { yes, no });
            self.defs.union_with(first);
            split + n
        } else {
            let nested = yes.iter().position(|i| matches!(i.op, JLess { .. }));
            let arm = if let Some(inner) = nested {
                if self.predicate(ctx, obj, yes, inner)? != skip {
                    return None;
                }
                &yes[inner + 2..]
            } else {
                yes
            };
            self.arm(ctx, obj, arm, reserved)?;
            // @ref LLP 0031.022#assessment — commit inside the taken
            // arm. The common tail is pure and cannot fail.
            self.arm_end = Some(self.body.len());
            if nested.is_some() {
                self.body.push_str("            }\n");
            }
            split
        };
        let live = ctx.fa.live_in_at_pc(rest[end].pc);
        if rest[..end].iter().any(|i| {
            let (_, defs) = op_use_def(i.op, ctx.fa.meta.num_regs);
            !live.intersect(defs).is_empty()
        }) {
            return None;
        }
        self.body.push_str("            }\n");
        let staged = self.stores.len();
        self.linear(ctx, obj, &rest[end..])?;
        if self.stores.len() != staged {
            return None;
        }
        // If a store has never executed, none of its sites are evidence.
        // Re-plan just the false edge of a multi-write condition. The first
        // taken row returns to the ordinary header to warm the write sites.
        if staged == 2 {
            let PutById { ic, .. } = yes.last()?.op else {
                return None;
            };
            let mut cold = Row::default();
            cold.predicate(ctx, obj, code, pos)?;
            cold.body
                .push_str("                break;\n            }\n");
            cold.linear(ctx, obj, &rest[end..])?;
            if !cold.fields.is_empty() {
                self.cold = Some((ic, Box::new(cold)));
            }
        }
        Some(())
    }

    fn linear(&mut self, ctx: &Context<'_>, obj: u8, code: &[Inst]) -> Option<()> {
        for inst in code {
            match inst.op {
                GetById {
                    obj: r,
                    atom,
                    ic,
                    dst,
                } => {
                    if r != obj && self.source.map(Source::receiver) != Some(r) {
                        return None;
                    }
                    let field = self.field(atom, ic, r != obj)?;
                    let _ = writeln!(self.body, "            _d{dst} = _field{field};");
                    self.defs.insert(dst);
                }
                PutById {
                    obj: r,
                    atom,
                    ic,
                    val,
                } if obj == r => {
                    let field = self.field(atom, ic, false)?;
                    if !self.defs.contains(val)
                        || self.stores.contains(&field)
                        || self.stores.len() == 4
                    {
                        return None;
                    }
                    self.stores.push(field);
                    let _ = writeln!(self.body, "            _field{field} = _d{val};");
                }
                _ => {
                    let dst = numeric(inst)?;
                    let uses = op_use_def(inst.op, ctx.fa.meta.num_regs).0;
                    self.inputs.union_with(uses.difference(self.defs));
                    self.defs.insert(dst);
                    emit_unboxed_body(
                        &mut self.body,
                        ctx.view,
                        std::slice::from_ref(inst),
                        None,
                        "            ",
                    );
                }
            }
        }
        Some(())
    }

    fn guards(&self, out: &mut String) {
        for &(gi, mi, bid) in &self.math {
            out.push_str("        {\n");
            out.push_str("        Pic4 *_sites = ics;\n");
            math_guard(out, gi, mi, bid);
            out.push_str("        }\n");
        }
        if let Some(source) = self.source {
            match source {
                Source::Neighbor { next: false, .. } => out.push_str("        if (!_i) break;\n"),
                Source::Neighbor { next: true, .. } => {
                    // _bound is the original counted limit, independent of fuel.
                    out.push_str("        if (_bound >= rd_u32(_array + OFF_HDR_EXTRA)) break;\n");
                }
                Source::Fixed(r) => {
                    let _ = writeln!(
                        out,
                        "        if ((r{r} & PTAG_MASK) != PTAG_OBJECT) break;
        uint32_t _other = (uint32_t)r{r};"
                    );
                }
                Source::Indexed { array, .. } => {
                    let _=writeln!(out,"        if ((r{array} & PTAG_MASK) != PTAG_OBJECT) break;
        const uint8_t *_second = cage + (uint32_t)r{array};
        uint32_t _sm = rd_u32(_second);
        if ((_sm & (255u | FLAG_ARRAY_HAS_INDEX_PROPS)) != CELL_ARRAY ||
            ((_sm >> 16) != 1u && (_sm >> 16) != 2u)) break;
        uint32_t _length2 = rd_u32(_second + OFF_HDR_EXTRA), _storage2 = rd_u32(_second + OFF_ARR_STORAGE);
        if (!_storage2 || _length2 > rd_u32(cage + _storage2 + OFF_SVA_LEN)) break;
        if (_length2 < _limit) _limit = _length2;");
                    if !self.stores.is_empty() {
                        out.push_str("        if (_array == _second) break;\n");
                    }
                }
            }
        }
        if self.arms.is_some() {
            out.push_str("        int _yes = 1, _no = 1;\n");
        }
        for secondary in [false, true] {
            let Some(first) = self.fields.iter().find(|f| f.secondary == secondary) else {
                continue;
            };
            let suffix = if secondary { "2" } else { "" };
            let _ = writeln!(
                out,
                "        uint32_t _shape{suffix} = ics[{}].entries[0].shape_id;
        if (!_shape{suffix}) break;
        uint32_t _last{suffix} = 0;",
                first.ic
            );
            for (k, f) in self
                .fields
                .iter()
                .enumerate()
                .filter(|(_, f)| f.secondary == secondary)
            {
                let ic = f.ic;
                let _ = writeln!(
                    out,
                    "        uint32_t _slot{k} = ics[{ic}].entries[0].slot;"
                );
                if let Some(arms) = &self.arms
                    && let Some(&(_, alt)) =
                        self.sites[arms.no.clone()].iter().find(|&&(j, _)| j == k)
                {
                    let _ = writeln!(
                        out,
                        "        if (!ics[{ic}].entries[0].shape_id) _slot{k} = ics[{alt}].entries[0].slot;"
                    );
                }
                let _ = writeln!(
                    out,
                    "        if (_slot{k} > _last{suffix}) _last{suffix} = _slot{k};"
                );
                for j in 0..k {
                    if self.fields[j].secondary == secondary {
                        let _ = writeln!(out, "        if (_slot{k} == _slot{j}) break;");
                    }
                }
            }
            for (site, &(k, ic)) in self.sites.iter().enumerate() {
                if self.fields[k].secondary == secondary {
                    let miss = match &self.arms {
                        Some(arms) if arms.yes.contains(&site) => "_yes = 0",
                        Some(arms) if arms.no.contains(&site) => "_no = 0",
                        _ => "break",
                    };
                    let _ = writeln!(
                        out,
                        "        if (ics[{ic}].entries[0].shape_id != _shape{suffix} ||
            (ics[{ic}].entries[0].kind_epoch & 255u) != PIC_OWN_INLINE ||
            ics[{ic}].entries[0].slot != _slot{k}) {miss};"
                    );
                }
            }
        }
        if self.arms.is_some() {
            out.push_str("        if (!_yes && !_no) break;\n");
        }
    }

    fn emit_loop(&self, out: &mut String, carried: RegSet, reuse: bool) {
        // @ref LLP 0031.026#widen-existing-guards — frozen data is readable.
        let frozen = if self.stores.is_empty() {
            ""
        } else {
            " | FLAG_FROZEN"
        };
        let _ = writeln!(
            out,
            "        for (; _i < _limit; ++_i) {{
            uint32_t _row = rd_u32(cage + _storage + OFF_SVA_SLOTS + (size_t)_i * 4u);
            if (!_row || (_row & STAG_MASK) != STAG_OBJECT) break;
            uint8_t *_record = cage + _row;
            uint32_t _meta = rd_u32(_record);
            if ((_meta & (255u | FLAG_IMMUTABLE_PROTO{frozen})) != CELL_OBJECT ||
                rd_u32(_record + OFF_HDR_EXTRA) != _shape || (_meta >> 16) <= _last) break;",
        );
        if let Some(source) = self.source {
            let load = match source {
                Source::Fixed(_) => None,
                Source::Indexed { .. } => Some(("_storage2", "(size_t)_i")),
                Source::Neighbor { next: false, .. } => Some(("_storage", "((size_t)_i - 1u)")),
                Source::Neighbor { next: true, .. } => Some(("_storage", "((size_t)_i + 1u)")),
            };
            if let Some((storage, offset)) = load {
                let _ = writeln!(out, "            uint32_t _other = rd_u32(cage + {storage} + OFF_SVA_SLOTS + {offset} * 4u);
            if (!_other || (_other & STAG_MASK) != STAG_OBJECT) break;");
            }
            if !self.stores.is_empty() {
                out.push_str("            if (_row == _other) break;\n");
            }
        }
        self.update(out, reuse);
        for r in carried.iter() {
            let _ = writeln!(out, "            r{r} = f64_to_u64(_d{r});");
        }
        out.push_str("            --budget;\n        }\n");
    }

    // @ref LLP 0031.024#assessment — a fixed input is read once per
    // chunk. No guest code can run and writing rows exclude this receiver.
    fn load_fields(&self, out: &mut String, before_loop: bool) {
        let fixed = matches!(self.source, Some(Source::Fixed(_)));
        if self.source.is_some() && fixed == before_loop {
            out.push_str(
                "            uint8_t *_record2 = cage + _other;
            uint32_t _meta2 = rd_u32(_record2);
            if ((_meta2 & (255u | FLAG_IMMUTABLE_PROTO)) != CELL_OBJECT ||
                rd_u32(_record2 + OFF_HDR_EXTRA) != _shape2 || (_meta2 >> 16) <= _last2) break;\n",
            );
        }
        for (k, field) in self.fields.iter().enumerate() {
            if (fixed && field.secondary) != before_loop {
                continue;
            }

            let suffix = if field.secondary { "2" } else { "" };
            let _ = writeln!(
                out,
                "            uint8_t *_ptr{k} = _record{suffix} + OFF_OBJ_SLOTS + 4u * _slot{k};
            uint32_t _sv{k} = rd_u32(_ptr{k});
            double _field{k};
            if ((_sv{k} & STAG_MASK) == STAG_SMI) _field{k} = (double)((int32_t)_sv{k} >> 3);
            else if ((_sv{k} & STAG_MASK) == STAG_BOXED_DOUBLE)
                memcpy(&_field{k}, cage + (_sv{k} & ~STAG_MASK) + OFF_BD_VALUE, 8);
            else break;"
            );
        }
    }

    fn update(&self, out: &mut String, reuse: bool) {
        self.load_fields(out, false);
        let (before, after) = self.body.split_at(self.arm_end.unwrap_or(self.body.len()));
        out.push_str(before);
        if !self.stores.is_empty() {
            self.commit(out, reuse);
        }
        out.push_str(after);
    }

    fn commit(&self, out: &mut String, reuse: bool) {
        if reuse {
            // @ref LLP 0031.020#revised-ownership-boundary — decide for the entire
            // row before changing a payload. This path never needs nursery space.
            let ready = self
                .stores
                .iter()
                .map(|k| format!(
                    "(aot_private_number(_sv{k}, _box_floor, _box_bytes) || pack_sv_noalloc(f64_to_u64(_field{k}), &_sv{k}))"
                ))
                .collect::<Vec<_>>()
                .join(" && ");
            let _ = writeln!(out, "            if ({ready}) {{");
            for k in &self.stores {
                let _ = writeln!(
                    out,
                    "                if ((_sv{k} & STAG_MASK) == STAG_SMI) memcpy(_ptr{k}, &_sv{k}, 4);
                else aot_update_number(cage, _sv{k}, _field{k});"
                );
            }
            out.push_str("            } else {\n");
        }
        let _ = writeln!(
            out,
            "                uint32_t _saved = vm->nursery_ptr;
                if (_saved > vm->nursery_end ||
                    vm->nursery_end - _saved < {}u * SIZE_BOXED_DOUBLE_CELL) break;",
            self.stores.len()
        );
        for k in &self.stores {
            let _ = writeln!(
                out,
                "                if (!try_pack_sv_fast(vm, cage, f64_to_u64(_field{k}), &_sv{k})) {{
                    vm->nursery_ptr = _saved;
                    break;
                }}"
            );
        }
        // A barrier for an old, unremembered receiver can truncate the nursery.
        // Leave that first double/double update to scalar code, in allocation order.
        if self.stores.len() > 1 {
            out.push_str(
                "                if (vm->nursery_ptr - _saved > SIZE_BOXED_DOUBLE_CELL &&
                    (_row - vm->nursery_start) >= vm->nursery_size && !(_meta & FLAG_REMEMBERED)) {
                    vm->nursery_ptr = _saved;
                    break;
                }
",
            );
        }
        for k in &self.stores {
            let _ = writeln!(out, "                memcpy(_ptr{k}, &_sv{k}, 4);");
        }
        out.push_str(
            "                if (vm->nursery_ptr != _saved)
                    check_write_barrier(vm, cage, _row, _saved | STAG_BOXED_DOUBLE);
",
        );
        if reuse {
            out.push_str("            }\n");
        }
    }
}

struct RecordLoop<'a> {
    array: u8,
    obj: u8,
    index: u8,
    len: u8,
    code: &'a [Inst],
    end: usize,
    counted_exit: Option<usize>,
}

fn record_loop(fa: &FuncAnalysis, top: usize) -> Option<RecordLoop<'_>> {
    let tail = &fa.insts[top..];
    // @ref LLP 0031.025#leave-the-last-row — the original entry test chooses
    // this numeric copy. It has a single conditional backedge and a forward exit.
    if let GetByVal {
        dst: obj,
        obj: array,
        key: index,
    } = tail[0].op
    {
        let latch = tail
            .iter()
            .take(32)
            .position(|i| matches!(i.op, IncAndJLessN { .. }))?;
        let IncAndJLessN {
            ra,
            rb: len,
            target,
        } = tail[latch].op
        else {
            return None;
        };
        // @ref LLP 0031.028#preserve-the-original-exit — a literal bound may
        // fall straight through to the already labeled entry-test exit.
        let next = tail.get(latch + 1)?;
        let exit = match next.op {
            Jmp { target } if target > next.pc => target,
            Jmp { .. } => return None,
            _ if fa.cfg_label_pcs.contains(&next.pc) => next.pc,
            _ => return None,
        };
        if ra != index || target != tail[0].pc {
            return None;
        }
        return Some(RecordLoop {
            array,
            obj,
            index,
            len,
            code: &tail[1..latch],
            end: latch + 1,
            counted_exit: Some(exit),
        });
    }
    let GetLength {
        dst: len,
        obj: array,
    } = tail[0].op
    else {
        return None;
    };
    let (JLess {
        a: index,
        b,
        target: body,
    }
    | JLessN {
        a: index,
        b,
        target: body,
    }) = tail.get(1)?.op
    else {
        return None;
    };
    let Jmp { target: exit } = tail.get(2)?.op else {
        return None;
    };
    let GetByVal {
        dst: obj,
        obj: base,
        key,
    } = tail.get(3)?.op
    else {
        return None;
    };
    let end = fa.pc_to_idx.get(&exit)?.checked_sub(top)?;
    if len != b
        || array != base
        || index != key
        || body != tail[3].pc
        || !(8..=32).contains(&end)
        || !matches!(tail[end-1].op,Jmp { target } if target == tail[0].pc)
        || !matches!(tail[end-2].op,AddI8N { dst, src, imm: 1 } if dst == index && src == index)
    {
        return None;
    }
    Some(RecordLoop {
        array,
        obj,
        index,
        len,
        code: &tail[4..end - 2],
        end,
        counted_exit: None,
    })
}

// @ref LLP 0031.019#exit — at a miss the header sees only committed rows.
pub(super) fn emit_rows(ctx: &Context<'_>, top: usize) -> Option<String> {
    let fa = ctx.fa;
    let tail = &fa.insts[top..];
    let part = record_loop(fa, top)?;
    let RecordLoop {
        array,
        obj,
        index,
        len,
        end,
        counted_exit,
        ..
    } = part;
    let exit = tail.get(end)?.pc;
    if tail[1..end]
        .iter()
        .any(|i| fa.counted_loops.contains_key(&i.pc))
    {
        return None;
    }
    let mut reserved = RegSet::EMPTY;
    for r in [array, obj, index, len] {
        if reserved.contains(r) {
            return None;
        }
        reserved.insert(r);
    }
    let row = Row::plan(ctx, &part, reserved)?;
    // The planner accounted for every internal edge. No outside branch can
    // enter the body, including at the start of a conditional arm or its join.
    if fa.insts.iter().any(|i| {
        (i.pc < tail[0].pc || i.pc >= exit)
            && i.op
                .jump_target()
                .is_some_and(|t| tail[0].pc < t && t < exit)
    }) {
        return None;
    }
    // The length scratch may be overwritten, but a cached bound must
    // survive. A direct exit also needs the final values used after the loop.
    let mut live = fa.live_in[top];
    if let Some(pc) = counted_exit {
        if row.defs.contains(len) {
            return None;
        }
        live.union_with(fa.live_in_at_pc(pc));
    } else if live.contains(len) {
        return None;
    }
    if !row.inputs.intersect(reserved).is_empty()
        || row.defs.contains(array)
        || row.defs.contains(index)
        || live.contains(obj)
        || matches!(row.source, Some(Source::Indexed { element,.. } | Source::Neighbor { element,.. }) if live.contains(element))
    {
        return None;
    }
    let carried = row.defs.intersect(live);
    let mut out = String::new();
    let _=writeln!(out,"    do {{ /* numeric record loop */
        if (budget <= 1u || vm->gc_stress || (r{array} & PTAG_MASK) != PTAG_OBJECT ||
            r{index} >= FIRST_TAG_BITS || r{index} == UINT64_C(0x8000000000000000)) break;
        const uint8_t *_array = cage + (uint32_t)r{array};
        uint32_t _am = rd_u32(_array);
        if ((_am & (255u | FLAG_ARRAY_HAS_INDEX_PROPS)) != CELL_ARRAY ||
            ((_am >> 16) != 1u && (_am >> 16) != 2u)) break;
        uint32_t _limit = rd_u32(_array + OFF_HDR_EXTRA), _storage = rd_u32(_array + OFF_ARR_STORAGE);
        double _index = u64_to_f64(r{index});
        if (!_storage || !(_index >= 0 && _index < _limit) || _index != (uint32_t)_index) break;
        uint32_t _i = (uint32_t)_index;
        if (_limit > rd_u32(cage + _storage + OFF_SVA_LEN)) break;");
    if counted_exit.is_some() {
        let _ = writeln!(
            out,
            "        if (r{len} >= FIRST_TAG_BITS) break;
        double _bound = u64_to_f64(r{len});
        if (!(_index < _bound && _bound <= _limit) || _bound != (uint32_t)_bound) break;
        _limit = (uint32_t)_bound;"
        );
    }
    out.push_str("        if (_limit - _i >= budget) _limit = _i + budget - 1u;\n");
    for r in row.inputs.iter() {
        let _ = writeln!(out, "        if (r{r} >= FIRST_TAG_BITS) break;");
    }
    if let Some((ic, cold)) = &row.cold {
        let _ = writeln!(out, "        if (!ics[{ic}].entries[0].shape_id) {{");
        cold.guards(&mut out);
        declare(&mut out, cold.defs.union(cold.inputs), cold.inputs);
        cold.emit_loop(&mut out, cold.defs.intersect(live), false);
        out.push_str("        } else {\n");
    }
    row.guards(&mut out);
    declare(&mut out, row.defs.union(row.inputs), row.inputs);
    row.load_fields(&mut out, true);
    if row.stores.is_empty() {
        row.emit_loop(&mut out, carried, false);
    } else {
        // Only fresh number boxes are allocated by this loop. A changed bump
        // pointer between chunks invalidates the whole previous range.
        out.push_str(
            // @ref LLP 0031.020#revised-ownership-boundary — compiled caches rely on immutable box payloads.
            "#ifdef AOT_SHARES_SLOTS
        const int _keep_boxes = 0;
#else
        const int _keep_boxes = !vm->jit_stubs;
#endif
        uint32_t _box_floor = _keep_boxes ? vm->record_box_floor : 0u;
        if (!_box_floor || _box_floor < vm->nursery_start || _box_floor > vm->nursery_ptr ||
            vm->record_box_end != vm->nursery_ptr) _box_floor = vm->nursery_ptr;
        uint32_t _box_bytes = vm->nursery_ptr - _box_floor;
        if (__builtin_expect(_box_bytes == 0u, 1)) {
",
        );
        row.emit_loop(&mut out, carried, false);
        out.push_str("        } else {\n");
        row.emit_loop(&mut out, carried, true);
        // The only possible Rust call is the leaf write barrier. It cannot
        // collect, reenter JS or duplicate any raw slots.
        out.push_str(
            "        }
        vm->record_box_floor = _keep_boxes ? _box_floor : 0u;
        vm->record_box_end = vm->nursery_ptr;\n",
        );
    }
    if row.cold.is_some() {
        out.push_str("        }\n");
    }
    let _ = writeln!(out, "        r{index} = f64_to_u64((double)_i);");
    if let Some(pc) = counted_exit {
        // @ref LLP 0031.025#review-and-revision — only a completed final
        // iteration can reach the bound. Its backedge was not taken.
        let _ = writeln!(
            out,
            "        if (_i == (uint32_t)_bound) {{ ++budget; goto L_pc_{pc}; }}"
        );
    }
    out.push_str("    } while (0);\n");
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::super::plan;
    use super::*;

    #[test]
    fn counted_record_loops_require_stable_inputs_and_dead_element_references() {
        let ibc = ibex_compile::compile_source(
            r#"
            function step(a,b,n) {
                let sum=0;
                for(let i=0;i<n;i++) {
                    const p=a[i], q=b[i];
                    p.x+=q.x;
                    sum+=p.x;
                }
                return sum;
            }
            "#,
            &Default::default(),
        )
        .unwrap();
        let module = crate::prepare_module(&ibc, &Default::default()).unwrap();
        let mut fa = crate::analyze::analyze_function(&module.view, 1).unwrap();
        let chunks = plan(&module, &fa, "test");
        assert_eq!(chunks.len(), 1);
        let top = fa.pc_to_idx[&chunks[0].pc];
        let GetByVal { dst: primary, .. } = fa.insts[top].op else {
            panic!()
        };
        let GetByVal {
            dst: second,
            obj: other,
            ..
        } = fa.insts[top + 1].op
        else {
            panic!()
        };
        let part = record_loop(&fa, top).unwrap();
        let exit = fa.pc_to_idx[&part.counted_exit.unwrap()];
        let bound = part.len;
        for r in [primary, second] {
            fa.live_in[exit].insert(r);
            assert!(plan(&module, &fa, "test").is_empty());
            fa.live_in[exit].remove(r);
        }
        for r in [bound, other, second] {
            let GetById { dst, .. } = &mut fa.insts[top + 2].op else {
                panic!()
            };
            *dst = r;
            assert!(plan(&module, &fa, "test").is_empty());
        }
    }

    #[test]
    fn adjacent_index_requires_dead_scratch_and_an_unchanged_bound() {
        let ibc = ibex_compile::compile_source(
            r#"
            function next(a) {
                let sum=0;
                const n=a.length-1;
                for(let i=0;i<n;i++) {
                    const p=a[i],q=a[i+1];
                    sum+=Math.abs(p.x-q.x);
                }
                return sum;
            }
            "#,
            &Default::default(),
        )
        .unwrap();
        let module = crate::prepare_module(&ibc, &Default::default()).unwrap();
        let mut fa = crate::analyze::analyze_function(&module.view, 1).unwrap();
        let chunks = plan(&module, &fa, "test");
        assert_eq!(chunks.len(), 1);
        let top = fa.pc_to_idx[&chunks[0].pc];
        let part = record_loop(&fa, top).unwrap();
        let bound = part.len;
        let exit = part.counted_exit.unwrap();
        assert!(fa.cfg_label_pcs.remove(&exit));
        assert!(plan(&module, &fa, "test").is_empty());
        fa.cfg_label_pcs.insert(exit);
        let GetByVal { key, .. } = fa.insts[top + 2].op else {
            panic!()
        };
        fa.live_in[top + 3].insert(key);
        assert!(plan(&module, &fa, "test").is_empty());
        fa.live_in[top + 3].remove(key);
        let AddI8N { dst, .. } = &mut fa.insts[top + 1].op else {
            panic!()
        };
        *dst = bound;
        let GetByVal { key, .. } = &mut fa.insts[top + 2].op else {
            panic!()
        };
        *key = bound;
        assert!(plan(&module, &fa, "test").is_empty());
    }
}
