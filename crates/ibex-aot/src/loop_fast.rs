//! Short, effect-bounded loop chunks. Misses fall through to the original header.
//! @ref LLP 0031.018#guarded-chunk — charge only complete iterations before a refill.
use crate::PreparedModule;
use crate::analyze::{DecodedOp::*, FuncAnalysis, Inst, RegSet, op_use_def};
use crate::loop_opt::emit_unboxed_body;
#[path = "record_loop.rs"]
mod record_loop;
#[path = "loop_opt_fields.rs"]
mod fields;
#[path = "loop_opt_indexed.rs"]
mod indexed;
#[path = "method_copy.rs"]
mod method_copy;
#[path = "method_loop.rs"]
mod method_loop;
use record_loop::emit_rows;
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
    pub misses: Vec<usize>,
    pub action: Option<Action>,
}

pub(crate) struct Action {
    pub pc: usize,
    pub targets: Vec<u32>,
}

// Keep reporting and emission on exactly the same eligibility rules and expansion cap.
pub(crate) fn plan(module: &PreparedModule<'_>, fa: &FuncAnalysis, prefix: &str) -> Vec<Chunk> {
    if !fa.has_loops || !eligible(fa) {
        return Vec::new();
    }
    let cached = fa.needs_ics && distinct_sites(fa);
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
                LoadCell { .. } | JLess { .. } | JLessN { .. } | Le { .. } | Lt { .. }
                | Ge { .. } | Gt { .. } => ("indexed_array", indexed::emit(&ctx, top)?),
                _ if !cached => return None,
                CallProp0 { .. } => return method_loop::emit(&ctx, top),
                GetById { .. } => return fields::plan(fa, top),
                GetGlobalById { .. } => ("numeric_call_chain", emit_chain(&ctx, top)?),
                GetLength { .. } | GetByVal { .. } => {
                    ("numeric_record_loop", emit_rows(&ctx, top)?)
                }
                _ => return None,
            };
            Some(Chunk { pc, kind, code, misses: Vec::new(), action: None })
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
pub(crate) fn distinct_sites(fa: &FuncAnalysis) -> bool {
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
