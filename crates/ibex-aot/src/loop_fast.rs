//! Short, effect-bounded loop prefixes. Always fall through to the original header.
//! @ref LLP 0031.018#guarded-chunk — charge only complete iterations before a refill.
use crate::PreparedModule;
use crate::analyze::{DecodedOp::*, FuncAnalysis, Inst, RegSet, op_use_def};
use crate::loop_opt::emit_unboxed_body;
use crate::loop_opt_typed::{emit_unary_math, resolve_math_intrinsic};
use std::fmt::Write;

struct Context<'a> {
    module: &'a PreparedModule<'a>,
    view: &'a ibex_bc::ModuleView<'a>,
    fa: &'a FuncAnalysis,
    prefix: &'a str,
}

pub(crate) struct Chunk {
    pub pc: usize,
    pub kind: &'static str,
    pub code: String,
}

// Keep reporting and emission on exactly the same eligibility rules and expansion cap.
pub(crate) fn plan(module: &PreparedModule<'_>, fa: &FuncAnalysis, prefix: &str) -> Vec<Chunk> {
    if !fa.has_loops || !fa.needs_ics || !eligible(fa) || !distinct_sites(fa) {
        return Vec::new();
    }
    let ctx = Context {
        module,
        view: &module.view,
        fa,
        prefix,
    };
    fa.cfg_label_pcs
        .iter()
        .filter_map(|&pc| {
            if fa.counted_loops.contains_key(&pc) {
                return None;
            }
            let top = *fa.pc_to_idx.get(&pc)?;
            let (kind, code) = match fa.insts.get(top)?.op {
                GetGlobalById { .. } => ("numeric_call_chain", emit_chain(&ctx, top)?),
                GetLength { .. } => ("numeric_record_loop", emit_rows(&ctx, top)?),
                _ => return None,
            };
            Some(Chunk { pc, kind, code })
        })
        .take(2)
        .collect()
}

fn eligible(fa: &FuncAnalysis) -> bool {
    fa.handlers.is_empty()
        && fa.meta.flags
            & (ibex_bc::FUNC_FLAG_CLASS_CTOR
                | ibex_bc::FUNC_FLAG_NEEDS_ARGC
                | ibex_bc::FUNC_FLAG_ASYNC
                | ibex_bc::FUNC_FLAG_GENERATOR)
            == 0
}

// A cached read must never stand in for a write, or for a different property.
// Inspect the whole function, even for sites outside the selected loop.
fn distinct_sites(fa: &FuncAnalysis) -> bool {
    let mut seen = RegSet::EMPTY;
    for inst in &fa.insts {
        let ic = match inst.op {
            GetById { ic, .. }
            | PutById { ic, .. }
            | GetGlobalById { ic, .. }
            | PutGlobalById { ic, .. }
            | CallProp0 { ic, .. }
            | CallProp1 { ic, .. }
            | CallProp2 { ic, .. } => ic,
            _ => continue,
        };
        if seen.contains(ic) {
            return false;
        }
        seen.insert(ic);
    }
    true
}

fn numeric(inst: &Inst) -> Option<u8> {
    match inst.op {
        LoadZero(dst)
        | LoadI8 { dst, .. }
        | LoadI32 { dst, .. }
        | LoadConstF64 { dst, .. }
        | Mov { dst, .. }
        | Neg { dst, .. }
        | AddI8N { dst, .. }
        | Add { dst, .. }
        | AddN { dst, .. }
        | Sub { dst, .. }
        | SubN { dst, .. }
        | Mul { dst, .. }
        | MulN { dst, .. }
        | Div { dst, .. }
        | DivN { dst, .. } => Some(dst),
        _ => None,
    }
}

fn function<'a>(ctx: &Context<'a>, atom: u16, argc: u8) -> Option<&'a FuncAnalysis> {
    let name = ctx.view.string_entry(u32::from(atom))?;
    let &id = ctx.module.unique_fn_by_name.get(name.raw)?;
    let fa = ctx.module.analyses.get(id as usize)?.as_ref()?;
    (!name.is_two_byte
        && id != ctx.fa.fn_id
        && ctx.module.compiled_fns.contains(&id)
        && eligible(fa)
        && fa.meta.num_params == u16::from(argc)
        && fa.meta.num_regs <= 32
        && fa.meta.num_upvalues == 0
        && fa.insts.len() <= 40
        && !fa.has_loops
        && distinct_sites(fa))
    .then_some(fa)
}

// Reading a global or method via an own-property PIC cannot run guest code.
// Calls must still target this module's actual compiled bodies, even on a PIC hit.
fn bind(out: &mut String, prefix: &str, cache: &str, ic: u8, id: u32, name: &str) {
    let _ = writeln!(
        out,
        "        uint64_t {name};
        if (!inline_pic_get_own_props(cage, vm->global_obj, &{cache}[{ic}], &{name}) ||
            ({name} & PTAG_MASK) != PTAG_OBJECT ||
            cage[(uint32_t){name}] != CELL_CLOSURE ||
            rd_u32(cage + (uint32_t){name} + OFF_HDR_EXTRA) != {id}u ||
            rd_u32(cage + (uint32_t){name} + OFF_CL_MOD_ID) != vm->cur_module_id ||
            !vm->funcs[{id}].code || vm->funcs[{id}].aot_fn != {prefix}_fn_{id}) break;"
    );
}

fn declare(out: &mut String, regs: RegSet, inputs: RegSet) {
    for r in regs.iter() {
        if inputs.contains(r) {
            let _ = writeln!(out, "        double _d{r} = u64_to_f64(r{r});");
        } else {
            let _ = writeln!(out, "        double _d{r};");
        }
    }
}

// @ref LLP 0031.021#guard-one-call — read both bindings from the current
// objects. A method replacement can preserve the shape and slot.
fn math_guard(out: &mut String, gi: u8, mi: u8, builtin: impl std::fmt::Display) {
    let _ = writeln!(
        out,
        "        uint64_t _receiver, _method;
        if (!_sites || !inline_pic_get_own_props(cage, vm->global_obj, &_sites[{gi}], &_receiver) ||
            (_receiver & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)_receiver] != CELL_OBJECT ||
            !rd_u32(cage + (uint32_t)_receiver + OFF_HDR_EXTRA) ||
            !inline_pic_get_own_props(cage, (uint32_t)_receiver, &_sites[{mi}], &_method) ||
            (_method & PTAG_MASK) != PTAG_OBJECT || cage[(uint32_t)_method] != CELL_NATIVE_FN ||
            rd_u32(cage + (uint32_t)_method + OFF_HDR_EXTRA) != {builtin}) break;"
    );
}

// Expand one straight-line wrapper. Track outstanding object bindings separately
// from proven numbers so reuse of a method register after the call is harmless.
fn wrapper(
    ctx: &Context<'_>,
    fa: &FuncAnalysis,
    guards: &mut String,
    body: &mut String,
) -> Option<(u16, u32)> {
    let [global, get, rest @ .., ret] = &fa.insts[..] else {
        return None;
    };
    let GetGlobalById {
        dst: receiver,
        ic: gi,
        ..
    } = global.op
    else {
        return None;
    };
    let GetById {
        dst: method,
        obj,
        atom,
        ic: mi,
    } = get.op
    else {
        return None;
    };
    let Ret(result) = ret.op else { return None };
    if !fa.label_pcs.is_empty() || obj != receiver || receiver == method {
        return None;
    }
    if ctx.view.string_entry(u32::from(atom))?.raw != b"sqrt" {
        return None;
    }
    let id = fa.fn_id;
    let _ = writeln!(guards, "        Pic4 *_sites = vm->funcs[{id}].ics;");
    math_guard(guards, gi, mi, "BID_MATH_SQRT");
    let mut numbers = RegSet::all_below(fa.meta.num_params.into());
    numbers.remove(receiver);
    numbers.remove(method);
    let mut pending = true;
    let mut leaf = None;
    let mut depth = 1;
    let mut regs = fa.meta.num_regs;
    for inst in rest {
        match inst.op {
            CallThis1 {
                dst,
                callee,
                this_r,
                a0,
            } if pending && callee == method && this_r == receiver && numbers.contains(a0) => {
                let _ = writeln!(body, "                _d{dst} = sqrt(_d{a0});");
                numbers.insert(dst);
                pending = false;
            }
            GetGlobalById { dst, atom, ic } if !pending && leaf.is_none() && depth == 1 => {
                let f = function(ctx, atom, 3)?;
                if f.fn_id == id
                    || !ctx.module.dispatch_leaf_set.contains(&f.fn_id)
                    || !f.is_fast_leaf
                    || !f.insts.iter().all(|i| {
                        numeric(i).is_some()
                            || matches!(
                                i.op,
                                JLess { .. }
                                    | JLessN { .. }
                                    | JLeN { .. }
                                    | Jmp { .. }
                                    | Jmp32 { .. }
                                    | Lt { .. }
                                    | Le { .. }
                                    | Gt { .. }
                                    | Ge { .. }
                                    | JTrue { .. }
                                    | JFalse { .. }
                                    | Ret(_)
                            )
                    })
                {
                    return None;
                }
                bind(guards, ctx.prefix, "_sites", ic, f.fn_id, "_leaf");
                leaf = Some((dst, f.fn_id));
                numbers.remove(dst);
                regs += f.meta.num_regs;
                depth += 1;
            }
            Call3 {
                dst,
                callee,
                a0,
                a1,
                a2,
            } => {
                let (r, lid) = leaf.take()?;
                if callee != r || ![a0, a1, a2].iter().all(|&a| numbers.contains(a)) {
                    return None;
                }
                let _ = writeln!(body, "                uint64_t _value;
                if (!{}_fast_leaf_{lid}(vm, cage, (uint32_t)_leaf, vm->funcs[{lid}].ics, ETAG_UNDEFINED,
                    f64_to_u64(_d{a0}), f64_to_u64(_d{a1}), f64_to_u64(_d{a2}), &_value) ||
                    _value >= FIRST_TAG_BITS) break;
                _d{dst} = u64_to_f64(_value);",ctx.prefix);
                numbers.insert(dst);
            }
            _ => {
                let dst = numeric(inst)?;
                let (inputs, _) = op_use_def(inst.op, fa.meta.num_regs);
                if !inputs.difference(numbers).is_empty()
                    || (pending && (dst == receiver || dst == method))
                    || leaf.is_some_and(|(r, _)| dst == r)
                {
                    return None;
                }
                emit_unboxed_body(
                    body,
                    ctx.view,
                    std::slice::from_ref(inst),
                    None,
                    "                ",
                );
                numbers.insert(dst);
            }
        }
    }
    if pending || leaf.is_some() || !numbers.contains(result) {
        return None;
    }
    let _ = writeln!(body, "                _result = _d{result};");
    Some((regs, depth))
}

fn emit_chain(ctx: &Context<'_>, top: usize) -> Option<String> {
    let fa = ctx.fa;
    let tail = &fa.insts[top..];
    let GetGlobalById {
        dst: base,
        atom,
        ic,
    } = tail[0].op
    else {
        return None;
    };
    if !matches!(tail.get(1)?.op, LoadUndef(r) if r == base + 1) {
        return None;
    }
    let n = tail[2..]
        .iter()
        .take(9)
        .take_while(|i| numeric(i).is_some())
        .count();
    if !(4..=8).contains(&n) {
        return None;
    }
    let Call {
        dst: result,
        base: callee,
        argc,
    } = tail.get(n + 2)?.op
    else {
        return None;
    };
    let (Add { dst: acc, a, b } | AddN { dst: acc, a, b }) = tail.get(n + 3)?.op else {
        return None;
    };
    let IncAndJLessN { ra, rb, target } = tail.get(n + 4)?.op else {
        return None;
    };
    if callee != base
        || usize::from(argc) != n
        || target != tail[0].pc
        || a != acc
        || b != result
        || ra == rb
        || acc == ra
        || acc == rb
        || tail[1..=n + 4].iter().any(|i| fa.label_pcs.contains(&i.pc))
    {
        return None;
    }

    // Every argument is defined exactly once. No prepared value may clobber a
    // carried register or a live exit value observed on the next iteration.
    let mut scratch = RegSet::EMPTY;
    scratch.insert(base);
    scratch.insert(base + 1);
    let mut inputs = RegSet::EMPTY;
    inputs.insert(acc);
    inputs.insert(ra);
    inputs.insert(rb);
    let args = &tail[2..2 + n];
    for (i, inst) in args.iter().enumerate() {
        let dst = numeric(inst)?;
        if dst != base + 2 + i as u8 {
            return None;
        }
        scratch.insert(dst);
        inputs.union_with(op_use_def(inst.op, fa.meta.num_regs).0);
    }
    scratch.insert(result);
    if !scratch.intersect(fa.live_in[top].union(inputs)).is_empty() {
        return None;
    }

    let f = function(ctx, atom, argc)?;
    let mut out = String::from("    do { /* numeric call chain */\n");
    let mut body = String::new();
    let _ = writeln!(
        out,
        "        if (!rd_u32(cage + vm->global_obj + OFF_HDR_EXTRA)) break;"
    );
    bind(&mut out, ctx.prefix, "ics", ic, f.fn_id, "_callee");
    let (regs, depth) = wrapper(ctx, f, &mut out, &mut body)?;
    let cost = depth + 1;
    let _ = writeln!(
        out,
        "        if (budget <= {cost}u || vm->aot_depth > IBEX_AOT_MAX_DEPTH - {depth}u ||
            (size_t)(vm->frames_end - fp) <= {depth}u ||
            (size_t)(vm->reg_stack_end - (fp->regs + fp->num_regs)) < {regs}u) break;"
    );
    for r in inputs.iter() {
        let _ = writeln!(out, "        if (r{r} >= FIRST_TAG_BITS) break;");
    }
    let mut locals = inputs;
    for inst in args {
        locals.insert(numeric(inst)?);
    }
    declare(&mut out, locals, inputs);
    let _ = writeln!(
        out,
        "        if (!(_d{ra} >= 0 && _d{ra} < _d{rb} && _d{rb} <= UINT32_MAX) ||
            _d{ra} != (uint32_t)_d{ra} || _d{rb} != (uint32_t)_d{rb}) break;
        uint32_t _steps = (uint32_t)_d{rb} - (uint32_t)_d{ra} - 1u;
        if (_steps > (budget - 1u) / {cost}u) _steps = (budget - 1u) / {cost}u;
        while (_steps--) {{"
    );
    emit_unboxed_body(&mut out, ctx.view, args, None, "            ");
    for k in 0..argc {
        let _ = writeln!(out, "            double _arg{k} = _d{};", base + 2 + k);
    }
    out.push_str("            double _result;\n            {\n");
    for k in 0..f.meta.num_regs {
        if k < u16::from(argc) {
            let _ = writeln!(out, "                double _d{k} = _arg{k};");
        } else {
            let _ = writeln!(out, "                double _d{k};");
        }
    }
    out.push_str(&body);
    let _ = writeln!(
        out,
        "            }}
            _d{acc} += _result;
            _d{ra} += 1.0;
            budget -= {cost}u;
        }}
        r{ra} = f64_to_u64(_d{ra});
        r{acc} = f64_to_u64(_d{acc});
    }} while (0);"
    );
    Some(out)
}

// @ref LLP 0031.019#commit-one-row — guard every site before publishing a row.
#[derive(Default)]
struct Row {
    // One slot and one current value per property, even across a put followed by a get.
    fields: Vec<(u16, u8)>,
    sites: Vec<(usize, u8)>,
    stores: Vec<usize>,
    inputs: RegSet,
    defs: RegSet,
    body: String,
    math: Option<(u8, u8, u32)>, // global site, method site, builtin id
    arm_end: Option<usize>,      // insertion point in body for a conditional commit
}

impl Row {
    fn field(&mut self, atom: u16, ic: u8) -> Option<usize> {
        let index = self
            .fields
            .iter()
            .position(|&(a, _)| a == atom)
            .unwrap_or(self.fields.len());
        if index >= 6 {
            return None;
        }
        if index == self.fields.len() {
            self.fields.push((atom, ic));
        }
        self.sites.push((index, ic));
        Some(index)
    }

    fn plan(ctx: &Context<'_>, obj: u8, code: &[Inst], reserved: RegSet) -> Option<Self> {
        let mut row = Self::default();
        if matches!(code.first()?.op, GetGlobalById { .. }) {
            row.math_call(ctx, obj, code, reserved)?;
        } else if let Some(pos) = code.iter().position(|i| matches!(i.op, JLess { .. })) {
            row.conditional_update(ctx, obj, code, pos)?;
        } else {
            row.linear(ctx, obj, code)?;
        }
        (!row.fields.is_empty() && !row.defs.contains(obj)).then_some(row)
    }

    // @ref LLP 0031.021#guard-one-call — object temporaries must be
    // unobservable outside the guarded lookup and its one matching call.
    fn math_call(
        &mut self,
        ctx: &Context<'_>,
        obj: u8,
        code: &[Inst],
        reserved: RegSet,
    ) -> Option<()> {
        let [first, second, rest @ ..] = code else {
            return None;
        };
        let GetGlobalById {
            dst: receiver,
            atom,
            ic: gi,
        } = first.op
        else {
            return None;
        };
        let name = ctx.view.string_entry(atom.into())?;
        let GetById {
            obj: base,
            dst: method,
            atom,
            ic: mi,
        } = second.op
        else {
            return None;
        };
        if name.is_two_byte
            || name.raw != b"Math"
            || base != receiver
            || method == receiver
            || reserved.contains(receiver)
            || reserved.contains(method)
        {
            return None;
        }
        let (bid, op) = resolve_math_intrinsic(ctx.view, atom, 1)?;
        if !matches!(
            op,
            "sqrt" | "fabs" | "floor" | "ceil" | "trunc" | "js_round"
        ) {
            return None;
        }
        let pos = rest.iter().position(|i| matches!(i.op, CallThis1 { .. }))?;
        let call = &rest[pos];
        let CallThis1 {
            dst,
            callee,
            this_r,
            a0,
        } = call.op
        else {
            return None;
        };
        let mut pointers = RegSet::EMPTY;
        pointers.insert(receiver);
        pointers.insert(method);
        // Only the matching call can use either pointer. Both registers
        // may be defined again as numbers after the call.
        let mut live = ctx.fa.live_in_at_pc(call.pc + call.len);
        live.remove(dst);
        if callee != method
            || this_r != receiver
            || pointers.contains(a0)
            || !live.intersect(pointers).is_empty()
        {
            return None;
        }
        self.linear(ctx, obj, &rest[..pos])?;
        if !self.stores.is_empty() || !self.inputs.union(self.defs).intersect(pointers).is_empty() {
            return None;
        }
        if !self.defs.contains(a0) {
            self.inputs.insert(a0);
        }
        self.defs.insert(dst);
        self.math = Some((gi, mi, bid));
        emit_unary_math(&mut self.body, dst, a0, op, "            ");
        self.linear(ctx, obj, &rest[pos + 1..])?;
        Some(())
    }

    // @ref LLP 0031.022#conditional-commit — the taken path can change one
    // staged field. Only that field may carry a value across the join.
    fn conditional_update(
        &mut self,
        ctx: &Context<'_>,
        obj: u8,
        code: &[Inst],
        pos: usize,
    ) -> Option<()> {
        let JLess { a, b, target } = code[pos].op else {
            return None;
        };
        let Jmp { target: join } = code.get(pos + 1)?.op else {
            return None;
        };
        let arm = code.get(pos + 2..)?;
        let end = arm.iter().position(|i| i.pc == join)?;
        if arm.first()?.pc != target || end == 0 || !matches!(arm[end - 1].op, PutById { .. }) {
            return None;
        }
        let live = ctx.fa.live_in_at_pc(join);
        for inst in &arm[..end] {
            let (_, defs) = op_use_def(inst.op, ctx.fa.meta.num_regs);
            if !live.intersect(defs).is_empty() {
                return None;
            }
        }
        self.linear(ctx, obj, &code[..pos])?;
        for r in [a, b] {
            if !self.defs.contains(r) {
                self.inputs.insert(r);
            }
        }
        let _ = writeln!(self.body, "            if (_d{a} < _d{b}) {{");
        self.linear(ctx, obj, &arm[..end])?;
        // Publish inside the arm. All fields are guarded before the branch,
        // so the common tail can only read staged values and do arithmetic.
        self.arm_end = Some(self.body.len());
        self.body.push_str("            }\n");
        self.linear(ctx, obj, &arm[end..])?;
        (self.stores.len() == 1).then_some(())
    }

    fn linear(&mut self, ctx: &Context<'_>, obj: u8, code: &[Inst]) -> Option<()> {
        for inst in code {
            match inst.op {
                GetById {
                    obj: r,
                    atom,
                    ic,
                    dst,
                } if obj == r => {
                    let field = self.field(atom, ic)?;
                    let _ = writeln!(self.body, "            _d{dst} = _field{field};");
                    self.defs.insert(dst);
                }
                PutById {
                    obj: r,
                    atom,
                    ic,
                    val,
                } if obj == r => {
                    let field = self.field(atom, ic)?;
                    if !self.defs.contains(val)
                        || self.stores.contains(&field)
                        || self.stores.len() == 2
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
        if let Some((gi, mi, bid)) = self.math {
            out.push_str("        Pic4 *_sites = ics;\n");
            math_guard(out, gi, mi, bid);
        }
        let _ = writeln!(
            out,
            "        uint32_t _shape = ics[{}].entries[0].shape_id;
        if (!_shape) break;
        uint32_t _last = 0;",
            self.fields[0].1
        );
        for (k, &(_, ic)) in self.fields.iter().enumerate() {
            let _ = writeln!(
                out,
                "        uint32_t _slot{k} = ics[{ic}].entries[0].slot;
        if (_slot{k} > _last) _last = _slot{k};"
            );
            for j in 0..k {
                let _ = writeln!(out, "        if (_slot{k} == _slot{j}) break;");
            }
        }
        for &(k, ic) in &self.sites {
            let _ = writeln!(
                out,
                "        if (ics[{ic}].entries[0].shape_id != _shape ||
            (ics[{ic}].entries[0].kind_epoch & 255u) != PIC_OWN_INLINE ||
            ics[{ic}].entries[0].slot != _slot{k}) break;"
            );
        }
    }

    fn emit_loop(&self, out: &mut String, carried: RegSet, reuse: bool) {
        out.push_str(
            "        for (; _i < _limit; ++_i) {
            uint32_t _row = rd_u32(cage + _storage + OFF_SVA_SLOTS + (size_t)_i * 4u);
            if (!_row || (_row & STAG_MASK) != STAG_OBJECT) break;
            uint8_t *_record = cage + _row;
            uint32_t _meta = rd_u32(_record);
            if ((_meta & (255u | FLAG_FROZEN | FLAG_IMMUTABLE_PROTO)) != CELL_OBJECT ||
                rd_u32(_record + OFF_HDR_EXTRA) != _shape || (_meta >> 16) <= _last) break;
",
        );
        self.update(out, reuse);
        for r in carried.iter() {
            let _ = writeln!(out, "            r{r} = f64_to_u64(_d{r});");
        }
        out.push_str("            --budget;\n        }\n");
    }

    fn update(&self, out: &mut String, reuse: bool) {
        for k in 0..self.fields.len() {
            let _ = writeln!(
                out,
                "            uint8_t *_ptr{k} = _record + OFF_OBJ_SLOTS + 4u * _slot{k};
            uint32_t _sv{k} = rd_u32(_ptr{k});
            double _field{k};
            if ((_sv{k} & STAG_MASK) == STAG_SMI) _field{k} = (double)((int32_t)_sv{k} >> 3);
            else if ((_sv{k} & STAG_MASK) == STAG_BOXED_DOUBLE)
                memcpy(&_field{k}, cage + (_sv{k} & ~STAG_MASK) + OFF_BD_VALUE, 8);
            else break;"
            );
        }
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

// @ref LLP 0031.019#exit — at a miss the header sees only committed rows.
fn emit_rows(ctx: &Context<'_>, top: usize) -> Option<String> {
    let fa = ctx.fa;
    let tail = &fa.insts[top..];
    let GetLength {
        dst: len,
        obj: array,
    } = tail[0].op
    else {
        return None;
    };
    let JLess {
        a: index,
        b,
        target: body,
    } = tail.get(1)?.op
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
        || tail[1..end]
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
    let row = Row::plan(ctx, obj, &tail[4..end - 2], reserved)?;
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
    // The length scratch may be reused, but only after a fresh numeric definition.
    if !row.inputs.intersect(reserved).is_empty()
        || row.defs.contains(array)
        || row.defs.contains(index)
        || fa.live_in[top].contains(obj)
        || fa.live_in[top].contains(len)
    {
        return None;
    }
    let carried = row.defs.intersect(fa.live_in[top]);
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
        if (_limit > rd_u32(cage + _storage + OFF_SVA_LEN)) break;
        if (_limit - _i >= budget) _limit = _i + budget - 1u;");
    for r in row.inputs.iter() {
        let _ = writeln!(out, "        if (r{r} >= FIRST_TAG_BITS) break;");
    }
    row.guards(&mut out);
    declare(&mut out, row.defs.union(row.inputs), row.inputs);
    if row.stores.is_empty() {
        row.emit_loop(&mut out, carried, false);
    } else {
        // Only fresh number boxes are allocated by this loop. A changed bump
        // pointer between chunks invalidates the whole previous range.
        out.push_str(
            // @ref LLP 0031.020#revised-ownership-boundary — compiled caches rely on immutable box payloads.
            "        const int _keep_boxes = !vm->jit_stubs;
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
    let _ = writeln!(
        out,
        "        r{index} = f64_to_u64((double)_i);
    }} while (0);"
    );
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_shared_write_caches_and_clobbered_bounds() {
        // The frontend normally uses distinct sites and temporaries. The bytecode
        // verifier permits other layouts, so also exercise the planner directly.
        let ibc = ibex_compile::compile_source(
            r#"
            function norm(x,y,z,w) { return Math.sqrt(x*x+y*y+z*z+w*w); }
            function total() {
                let sum=0;
                for(let i=0;i<100;i++) sum+=norm(i,1,2,3);
                return sum;
            }
            function move(a) {
                let sum=0;
                for(let i=0;i<a.length;i++) {
                    const p=a[i];
                    p.x+=p.dx;
                    sum+=p.x;
                }
                return sum;
            }
            print(total(),move([{x:1,dx:2}]));
            "#,
            &Default::default(),
        )
        .unwrap();
        let module = crate::prepare_module(&ibc, &Default::default()).unwrap();
        let mut total = crate::analyze::analyze_function(&module.view, 2).unwrap();
        assert_eq!(plan(&module, &total, "test").len(), 1);
        let bound = total
            .insts
            .iter()
            .find_map(|i| match i.op {
                IncAndJLessN { rb, .. } => Some(rb),
                _ => None,
            })
            .unwrap();
        for inst in &mut total.insts {
            if let Call { dst, .. } = &mut inst.op {
                *dst = bound;
            }
            if let Add { b, .. } = &mut inst.op {
                *b = bound;
            }
        }
        assert!(plan(&module, &total, "test").is_empty());

        let mut update = crate::analyze::analyze_function(&module.view, 3).unwrap();
        assert_eq!(plan(&module, &update, "test").len(), 1);
        let read = update
            .insts
            .iter()
            .find_map(|i| match i.op {
                GetById { ic, .. } => Some(ic),
                _ => None,
            })
            .unwrap();
        for inst in &mut update.insts {
            if let PutById { ic, .. } = &mut inst.op {
                *ic = read;
            }
        }
        assert!(plan(&module, &update, "test").is_empty());
    }

    #[test]
    fn reject_clobbered_or_live_math_bindings() {
        let ibc = ibex_compile::compile_source(
            r#"
            function lengthSum(a) {
                let sum = 0;
                for (let i=0; i<a.length; i++) {
                    const p = a[i];
                    sum += Math.sqrt(p.x*p.x + p.y*p.y);
                }
                return sum;
            }
            "#,
            &Default::default(),
        )
        .unwrap();
        let module = crate::prepare_module(&ibc, &Default::default()).unwrap();
        let mut fa = crate::analyze::analyze_function(&module.view, 1).unwrap();
        assert_eq!(plan(&module, &fa, "test").len(), 1);
        let (call, method, receiver) = fa
            .insts
            .iter()
            .enumerate()
            .find_map(|(idx, i)| match i.op {
                CallThis1 { callee, this_r, .. } => Some((idx, callee, this_r)),
                _ => None,
            })
            .unwrap();
        let arg = fa.insts[call - 1].op;
        for reg in [method, receiver] {
            fa.live_in[call + 1].insert(reg);
            assert!(plan(&module, &fa, "test").is_empty());
            fa.live_in[call + 1].remove(reg);
            let Add { dst, .. } = &mut fa.insts[call - 1].op else {
                panic!()
            };
            *dst = reg;
            assert!(plan(&module, &fa, "test").is_empty());
            fa.insts[call - 1].op = arg;
        }
    }

    #[test]
    fn reject_live_arm_results_and_outside_entries() {
        let ibc = ibex_compile::compile_source(
            r#"
            function credit(a) {
                let sum = 0;
                for (let i=0; i<a.length; i++) {
                    const p = a[i];
                    if (p.delta > 0) p.balance += p.delta;
                    sum += p.balance;
                }
                return sum;
            }
            "#,
            &Default::default(),
        )
        .unwrap();
        let module = crate::prepare_module(&ibc, &Default::default()).unwrap();
        let mut fa = crate::analyze::analyze_function(&module.view, 1).unwrap();
        assert_eq!(plan(&module, &fa, "test").len(), 1);
        let (join, val) = fa
            .insts
            .iter()
            .enumerate()
            .find_map(|(idx, i)| match i.op {
                PutById { val, .. } => Some((idx + 1, val)),
                _ => None,
            })
            .unwrap();
        fa.live_in[join].insert(val);
        assert!(plan(&module, &fa, "test").is_empty());
        fa.live_in[join].remove(val);
        let arm = fa
            .insts
            .iter()
            .rev()
            .find_map(|i| match i.op {
                JLess { target, .. } => Some(target),
                _ => None,
            })
            .unwrap();
        for target in [arm, fa.insts[join].pc] {
            fa.insts[0].op = Jmp { target };
            assert!(plan(&module, &fa, "test").is_empty());
        }
    }
}
