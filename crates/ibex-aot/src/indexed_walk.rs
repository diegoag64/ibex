//! Keep a read-only walk through indexed numeric buffers in native registers.
//! @ref LLP 0004#indexed-buffer-walks — replay only the unfinished iteration.
use crate::analyze::{DecodedOp, FuncAnalysis, RegSet, op_normal_succs, op_use_def};
use crate::emit::EmitCtx;
use std::collections::BTreeMap;
use std::fmt::Write;

use DecodedOp::*;

fn supported(op: DecodedOp) -> bool {
    matches!(
        op,
        LoadZero(_)
            | LoadI8 { .. }
            | LoadI32 { .. }
            | Mov { .. }
            | Add { .. }
            | AddN { .. }
            | AddI8N { .. }
            | Sub { .. }
            | Mul { .. }
            | Mod { .. }
            | GetByVal { .. }
            | Call2 { .. }
            | Jmp { .. }
            | Jmp32 { .. }
            | JLess { .. }
            | JLessN { .. }
            | JStrictEq { .. }
            | JStrictNeq { .. }
            | JStrictEqI8 { .. }
            | JStrictNeqI8 { .. }
    )
}

pub(crate) struct Walk {
    entry: usize,
    initial: RegSet,
    loop_arrays: RegSet,
    top: usize,
    back: usize,
    active: Vec<bool>,
    arrays: RegSet,
    pow: RegSet,
    numbers: RegSet,
    inputs: RegSet,
    carried: RegSet,
}

impl Walk {
    fn plan(fa: &FuncAnalysis, top: usize, back: usize) -> Option<Self> {
        if back - top >= 80 || !supported(fa.insts[back].op) {
            return None;
        }
        // A forward path must be able to reach the taken backedge. Exclude
        // cold arms (including arbitrary JS) before collecting register uses.
        let mut active = vec![false; back - top + 1];
        for i in (top..=back).rev() {
            let op = fa.insts[i].op;
            let successors = op_normal_succs(op, i, fa.insts.len(), &fa.pc_to_idx);
            active[i - top] = supported(op)
                && successors
                    .into_iter()
                    .flatten()
                    .any(|j| (i == back && j == top) || (i < j && j <= back && active[j - top]));
            if active[i - top]
                && op
                    .jump_target()
                    .is_some_and(|pc| !fa.pc_to_idx.contains_key(&pc))
            {
                return None;
            }
        }
        if !active[0] {
            return None;
        }
        // A straight-line block feeding this loop can share its views and
        // numeric registers. Incoming jumps still have the ordinary header.
        let mut entry = top;
        let mut has_read = false;
        for i in (top.saturating_sub(32)..top).rev() {
            let inst = &fa.insts[i];
            if !supported(inst.op) || inst.op.jump_target().is_some() {
                break;
            }
            has_read |= matches!(inst.op, GetByVal { .. });
            if fa.cfg_label_pcs.contains(&inst.pc) {
                if has_read {
                    entry = i;
                }
                break;
            }
        }
        let mut initial = RegSet::EMPTY;
        let mut loop_written = RegSet::EMPTY;
        let mut loop_arrays = RegSet::EMPTY;
        let mut arrays = RegSet::EMPTY;
        let mut pow = RegSet::EMPTY;
        let mut reads = RegSet::EMPTY;
        let mut written = RegSet::EMPTY;
        let mut loaded = RegSet::EMPTY;
        let mut indices = RegSet::EMPTY;
        for i in entry..=back {
            if i >= top && !active[i - top] {
                continue;
            }
            let op = fa.insts[i].op;
            let (mut uses, defs) = op_use_def(op, fa.meta.num_regs);
            match op {
                GetByVal { dst, obj, key } => {
                    if obj == key {
                        return None;
                    }
                    arrays.insert(obj);
                    uses.remove(obj);
                    if i >= top {
                        loop_arrays.insert(obj);
                        loaded.insert(dst);
                        indices.insert(key);
                    }
                }
                Call2 { callee, a0, a1, .. } => {
                    if callee == a0 || callee == a1 {
                        return None;
                    }
                    pow.insert(callee);
                    uses.remove(callee);
                }
                _ => {}
            }
            reads.union_with(uses);
            written.union_with(defs);
            if i < top {
                initial.union_with(defs);
            } else {
                loop_written.union_with(defs);
            }
        }
        let numbers = reads.union(written);
        let live = fa.live_in[top];
        // The next iteration must use a loaded index. Ordinary strided loops
        // already have cheaper bounds and induction specializations.
        if loop_arrays.len() < 2
            || loaded.intersect(indices).intersect(live).is_empty()
            || !arrays.union(pow).intersect(numbers).is_empty()
            || !arrays.intersect(pow).is_empty()
        {
            return None;
        }
        Some(Self {
            entry,
            initial: initial.intersect(live),
            loop_arrays,
            top,
            back,
            active,
            arrays,
            pow,
            numbers,
            inputs: numbers.intersect(fa.live_in[entry]),
            carried: loop_written.intersect(live),
        })
    }

    // Follow each subscript back through arithmetic, copies and loop-carried
    // registers. The hint only selects a layout to guard at region entry.
    fn index_arrays(&self, fa: &FuncAnalysis) -> RegSet {
        let mut before = vec![RegSet::EMPTY; self.active.len()];
        let mut result = RegSet::EMPTY;
        loop {
            let mut changed = false;
            for i in (self.top..=self.back)
                .rev()
                .filter(|i| self.active[i - self.top])
            {
                let op = fa.insts[i].op;
                let mut needed = RegSet::EMPTY;
                for j in op_normal_succs(op, i, fa.insts.len(), &fa.pc_to_idx)
                    .into_iter()
                    .flatten()
                {
                    if (i == self.back && j == self.top)
                        || (i < j && j <= self.back && self.active[j - self.top])
                    {
                        needed.union_with(before[j - self.top]);
                    }
                }
                let (uses, defs) = op_use_def(op, fa.meta.num_regs);
                let used = !needed.intersect(defs).is_empty();
                needed = needed.difference(defs);
                if let GetByVal { obj, key, .. } = op {
                    if used {
                        result.insert(obj);
                    }
                    needed.insert(key);
                } else if used && !matches!(op, Call2 { .. }) {
                    needed.union_with(uses);
                }
                let slot = &mut before[i - self.top];
                changed |= *slot != needed;
                *slot = needed;
            }
            if !changed {
                return result;
            }
        }
    }

    fn edge(&self, fa: &FuncAnalysis, from: usize, to: usize) -> String {
        let top = self.top;
        if from == self.back && to == top {
            return format!("goto walk_commit_{top};");
        }
        if from < to && to <= self.back && self.active[to - top] {
            return format!("goto walk_{top}_{to};");
        }
        // A forward return can use the current shadow registers. Other exits
        // replay from the last paid header with its original boxed values.
        if let Some(inst) = fa.insts.get(to).filter(|_| to > from) {
            let mut op = inst.op;
            if let Jmp { target } | Jmp32 { target } = op
                && target > inst.pc
                && let Some(&index) = fa.pc_to_idx.get(&target)
            {
                op = fa.insts[index].op;
            }
            if let Ret(r) = op {
                let val = if self.numbers.contains(r) {
                    format!("f64_to_u64(w{r})")
                } else {
                    format!("r{r}")
                };
                return format!(
                    "budget -= turns; SAVE_BUDGET(); *out_ret = {val}; return DISPATCH_OK;"
                );
            }
        }
        format!("goto walk_restore_{top};")
    }

    pub(crate) fn emit(&self, out: &mut String, ctx: &EmitCtx<'_>) {
        let fa = ctx.fa;
        let prefix = ctx.prefix;
        let top = self.top;
        let _ = writeln!(
            out,
            "    {{ /* read-only indexed buffer walk */\n      if (vm->gc_stress || budget < 2u) goto walk_end_{top};"
        );
        for r in self.inputs.iter() {
            let _ = writeln!(
                out,
                "      if (r{r} >= FIRST_TAG_BITS) goto walk_end_{top};"
            );
        }
        for r in self.pow.iter() {
            let _ = writeln!(
                out,
                "      if ((r{r} & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)r{r}] != CELL_NATIVE_FN || rd_u32(cage + (uint32_t)r{r} + OFF_HDR_EXTRA) != BID_MATH_POW) goto walk_end_{top};"
            );
        }
        let index_arrays = self.index_arrays(fa);
        for r in self.arrays.iter() {
            let _ = writeln!(
                out,
                "      uint8_t *data{r}; uint32_t len{r}; uint16_t kind{r};\n      if (!{prefix}_ta_hoist_resolve(vm, cage, r{r}, 0, &data{r}, &len{r}, &kind{r})) goto walk_end_{top};"
            );
            if !self.loop_arrays.contains(r) {
                continue;
            }
            if index_arrays.contains(r) {
                let _ = writeln!(
                    out,
                    "      if (kind{r} != 5u && kind{r} != 6u) goto walk_end_{top};"
                );
            } else {
                let _ = writeln!(out, "      if (kind{r} != 8u) goto walk_end_{top};");
            }
        }
        for r in self.numbers.iter() {
            if self.inputs.contains(r) {
                let _ = writeln!(out, "      double w{r} = u64_to_f64(r{r});");
            } else {
                let _ = writeln!(out, "      double w{r};");
            }
        }
        for i in self.entry..=self.back {
            if i == top {
                for r in self.initial.iter() {
                    let _ = writeln!(out, "      r{r} = f64_to_u64(w{r});");
                }
                if self.entry != top {
                    for n in 0..ctx.cse.num_slots {
                        let _ = writeln!(out, "      _cse_hdr_{n} = 0u;");
                    }
                }
                for r in self.carried.iter() {
                    let _ = writeln!(out, "      double saved{r} = w{r};");
                }
                let _ = writeln!(
                    out,
                    "      unsigned turns = 0u, limit = budget-1u < 256u ? budget-1u : 256u;\n      for (; turns < limit; ++turns) {{"
                );
            }
            if i >= top && !self.active[i - top] {
                continue;
            }
            let op = fa.insts[i].op;
            let _ = writeln!(out, "      walk_{top}_{i}: ;");
            let miss = if i < top { "end" } else { "restore" };
            let expr = match op {
                LoadZero(dst) => (dst, "0.0".to_string()),
                LoadI8 { dst, imm } => (dst, imm.to_string()),
                LoadI32 { dst, imm } => (dst, imm.to_string()),
                Mov { dst, src } => (dst, format!("w{src}")),
                AddI8N { dst, src, imm } => (dst, format!("w{src} + ({imm})")),
                Add { dst, a, b } | AddN { dst, a, b } => (dst, format!("w{a} + w{b}")),
                Sub { dst, a, b } => (dst, format!("w{a} - w{b}")),
                Mul { dst, a, b } => (dst, format!("w{a} * w{b}")),
                Mod { dst, a, b } => (dst, format!("aot_fmod(w{a}, w{b})")),
                GetByVal { dst, obj, key } => {
                    let _ = writeln!(
                        out,
                        "        if (!(w{key} >= 0.0 && w{key} < len{obj}) || (uint32_t)w{key} != w{key}) goto walk_{miss}_{top};"
                    );
                    (
                        dst,
                        if !self.loop_arrays.contains(obj) {
                            format!(
                                "u64_to_f64({prefix}_ta_hoist_load(data{obj}, kind{obj}, (uint32_t)w{key}))"
                            )
                        } else if index_arrays.contains(obj) {
                            format!(
                                "(kind{obj} == 5u ? u64_to_f64({prefix}_ta_hoist_load(data{obj}, 5u, (uint32_t)w{key})) : u64_to_f64({prefix}_ta_hoist_load(data{obj}, 6u, (uint32_t)w{key})))"
                            )
                        } else {
                            format!(
                                "u64_to_f64({prefix}_ta_hoist_load(data{obj}, 8u, (uint32_t)w{key}))"
                            )
                        },
                    )
                }
                Call2 { dst, a0, a1, .. } => {
                    let _ = writeln!(out, "        if (w{a1} != 2.0) goto walk_{miss}_{top};");
                    (dst, format!("w{a0} * w{a0}"))
                }
                branch => {
                    let target = fa.pc_to_idx[&branch.jump_target().unwrap()];
                    let then = self.edge(fa, i, target);
                    let cond = match branch {
                        Jmp { .. } | Jmp32 { .. } => {
                            let _ = writeln!(out, "        {then}");
                            continue;
                        }
                        JLess { a, b, .. } | JLessN { a, b, .. } => format!("w{a} < w{b}"),
                        JStrictEq { a, b, .. } => format!("w{a} == w{b}"),
                        JStrictNeq { a, b, .. } => format!("w{a} != w{b}"),
                        JStrictEqI8 { a, imm, .. } => format!("w{a} == {imm}"),
                        JStrictNeqI8 { a, imm, .. } => format!("w{a} != {imm}"),
                        _ => unreachable!(),
                    };
                    let otherwise = self.edge(fa, i, i + 1);
                    let _ = writeln!(
                        out,
                        "        if ({cond}) {{ {then} }} else {{ {otherwise} }}"
                    );
                    continue;
                }
            };
            let _ = writeln!(out, "        w{} = {};", expr.0, expr.1);
        }
        let _ = writeln!(out, "      walk_commit_{top}: ;");
        for r in self.carried.iter() {
            let _ = writeln!(out, "        saved{r} = w{r};");
        }
        let _ = writeln!(
            out,
            "      }}\n      walk_restore_{top}: if (turns) {{\n        budget -= turns;"
        );
        for r in self.carried.iter() {
            let _ = writeln!(out, "        r{r} = f64_to_u64(saved{r});");
        }
        for n in 0..ctx.cse.num_slots {
            let _ = writeln!(out, "        _cse_hdr_{n} = 0u;");
        }
        out.push_str("      }\n");
        if self.entry != top {
            let _ = writeln!(out, "      goto L_pc_{};", fa.insts[top].pc);
        }
        let _ = writeln!(out, "      walk_end_{top}: ;\n    }}");
    }
}

pub(crate) fn plan(fa: &FuncAnalysis) -> BTreeMap<usize, Walk> {
    if !fa.has_loops {
        return BTreeMap::new();
    }
    // A short continue arm can close early at the same header as a larger
    // loop. Count all backedges before deciding where to insert a guard.
    let mut backs = BTreeMap::new();
    for (i, inst) in fa.insts.iter().enumerate() {
        if let Some(pc) = inst.op.jump_target().filter(|pc| *pc < inst.pc)
            && let Some(&top) = fa.pc_to_idx.get(&pc)
        {
            backs
                .entry(top)
                .and_modify(|v| *v = None)
                .or_insert(Some(i));
        }
    }
    backs
        .into_iter()
        .filter_map(|(top, back)| {
            let walk = Walk::plan(fa, top, back?)?;
            Some((walk.entry, walk))
        })
        .collect()
}
