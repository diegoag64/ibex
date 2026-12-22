//! Typed tier: prototype methods, global functions, and closures of the module compiled as plain
//! C functions that call each other directly. Registers are C locals in heap format, fields are
//! read and written at the offsets the constructors imply, and stores go straight to the heap.
//! Nothing is logged or undone: when a check fails the function writes its registers into the
//! frame it would have had, every caller does the same on the way out, and ordinary code
//! retries the instruction.
//!
//! @ref LLP 0024#11-typed-tier-2026-12-12 — typed bodies, entry validation and deopt

use crate::analyze::{DecodedOp::*, FuncAnalysis, op_use_def};
use crate::closed_world::{ANY, Class, name};
use crate::typed_cert::{
    CertPlan, FieldSpec, apply_spec, cert_cmp_cond, cert_get_val, cert_get_val_root,
    cert_put_smi_val, cert_truthy_cond, holds,
};
use crate::typed_emit::{
    Flow, FlowState, NULL_BIT, NULLISH, Src, UNDEF_BIT, VarargInfo, bits, callee_only,
    callee_site, cold, global_def, meet, preds, single_fixed_or_null, smi,
};
use ibex_bc::ModuleView;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

pub(crate) struct Plan<'v, 'a> {
    pub(crate) view: &'v ModuleView<'a>,
    pub(crate) classes: Vec<Class<'a>>,
    pub(crate) consts: BTreeMap<&'a [u8], u32>,
    /// Typed method -> class of its receiver.
    pub(crate) owner: BTreeMap<u32, usize>,
    /// Typed plain functions: globals the module assigns exactly once.
    pub(crate) plain: BTreeSet<u32>,
    /// Typed nested closures instantiated via `NewClosure` / `NewClosure1`.
    pub(crate) closures: BTreeSet<u32>,
    /// (function, call position) -> the function the called cell most likely holds.
    pub(crate) guesses: BTreeMap<(u32, usize), u32>,
    /// Unescaped varargs functions (`NewRestArray start=0` + optional `TagArgumentsObj`).
    pub(crate) varargs: BTreeMap<u32, VarargInfo>,
    /// Function -> register count (used for compile-time varargs argc checks).
    pub(crate) num_regs: BTreeMap<u32, u16>,
    /// Function -> parameter count (used for ABI selection at call sites).
    pub(crate) num_params: BTreeMap<u32, u16>,
    /// Global name -> function stored in it.
    pub(crate) gfuns: BTreeMap<&'a [u8], u32>,
    /// String id of each global typed code reads or writes -> its index in `ty_gsid`.
    pub(crate) gidx: BTreeMap<u16, usize>,
    /// Function -> classes each register is expected to hold before each instruction.
    pub(crate) flows: BTreeMap<u32, Vec<Vec<u32>>>,
    /// Function -> names of the fields it or anything it calls may store to.
    pub(crate) writes: BTreeMap<u32, BTreeSet<&'a [u8]>>,
    /// Functions that may be on the stack more than once; calls to them check the depth.
    pub(crate) cyclic: BTreeSet<u32>,
    /// Acyclic typed functions whose callers guarantee `budget > need` at entry and back-edges,
    /// so inner calls only decrement `budget` without per-call slice-boundary branches.
    pub(crate) batch_need: BTreeMap<u32, u32>,
    /// Function -> proven single-fixed-class (possibly nullish) return mask.
    pub(crate) ret_facts: BTreeMap<u32, u32>,
    /// Non-root closed-caller function -> proven single-fixed-class (possibly nullish) arg masks.
    pub(crate) param_facts: BTreeMap<u32, Vec<u32>>,
    /// True when the live typed cluster is small, non-dynamic, and non-allocating so `TyCtx` hoists shapes & root receiver.
    pub(crate) use_ctx: bool,
    /// Fixed class of the non-callee root receiver cached in `ctx->root_tv` (read-only inside loop).
    pub(crate) root_cls: Option<usize>,
    /// Class -> what its constructor stores into each of its fields, when typed code can
    /// allocate the instance itself.
    pub(crate) inits: BTreeMap<usize, Vec<Src>>,
}

#[derive(Default)]
pub(crate) struct Body {
    pub(crate) code: String,
    pub(crate) callees: BTreeSet<u32>,
    /// PCs at which a frame of the function can go back to ordinary code.
    pub(crate) exits: BTreeSet<usize>,
    /// String ids of the constant globals the body folded.
    pub(crate) globals: BTreeSet<u16>,
    /// Classes some check in the body names.
    pub(crate) classes: u32,
    /// Classes the body allocates.
    pub(crate) news: u32,
    /// Classes the body tests with `instanceof`.
    pub(crate) insts: u32,
    /// True if the body emits at least one dynamic closure call (`TYDYN`).
    pub(crate) has_dyn: bool,
    /// Proven single-fixed-class (possibly nullish) return mask for this function.
    pub(crate) ret_fact: Option<u32>,
    /// Argument class facts observed at every direct typed call site inside this body.
    pub(crate) call_args: Vec<(u32, Vec<Option<u32>>)>,
    /// Certified code only: some value may not fit the spec of the place it goes to.
    pub(crate) unproven: bool,
}

#[path = "typed_helpers.rs"]
mod typed_helpers;
use typed_helpers::{hot_slot, load_shape};

impl<'a> Plan<'_, 'a> {
    /// Recompute facts until the assumptions at each label match every incoming
    /// edge. A bounded fallback avoids unbounded compilation on large graphs.
    pub(crate) fn body(&self, fa: &FuncAnalysis, cert: Option<&CertPlan>) -> Option<Body> {
        let mut ins = Flow::new();
        for _ in 0..=fa.label_pcs.len().min(15) + 1 {
            // Certified code must carry what the specs say around loops. Its first pass believes the
            // edges seen so far, and later passes drop what the others do not confirm.
            let (b, outs) = self.body_pass(fa, &ins, cert, cert.is_some() && ins.is_empty())?;
            if outs == ins {
                return Some(b);
            }
            ins = outs;
        }
        // A disappearing field load can also remove its shape refresh.
        // On non-convergence, publish only facts local to a block.
        self.body_pass(fa, &Flow::new(), cert, false).map(|r| r.0)
    }

    fn body_pass(&self, fa: &FuncAnalysis, ins: &Flow<'a>, cert: Option<&CertPlan>, first: bool) -> Option<(Body, Flow<'a>)> {
        let (id, n) = (fa.fn_id, fa.meta.num_regs);
        let (mut outs, mut falls, mut unseen) = (Flow::new(), false, false);
        let own = self.owner.get(&id).copied();
        let va = self.varargs.get(&id);
        let is_var = self.is_var_abi(id, fa);
        let mut b = Body { classes: own.map_or(0, |c| 1 << c), ..Body::default() };
        let mut deopts = BTreeSet::new();
        // A register only ever loaded with `this` keeps its class across labels.
        let this: Vec<u8> = (0..n as u8)
            .filter(|&r| {
                own.is_some() && {
                    // The load must sit in the straight-line prefix so that every use sees it.
                    let mut defs = fa.insts.iter().enumerate().filter(|(_, i)| op_use_def(i.op, n).1.contains(r));
                    let first = defs.next().filter(|(_, i)| matches!(i.op, LoadThis(_)));
                    defs.next().is_none()
                        && first.is_some_and(|(p, _)| {
                            fa.insts[..p].iter().all(|i| {
                                matches!(i.op, LoadThis(_) | LoadNull(_) | LoadUndef(_) | LoadZero(_) | LoadI8 { .. } | LoadI32 { .. } | Mov { .. })
                            })
                        })
                }
            })
            .collect();
        // Before that load the register can still hold an argument.
        let mut st = FlowState::default();
        if let Some(pfs) = self.param_facts.get(&id) {
            for (k, &m) in pfs.iter().enumerate() {
                if m != 0 && k < usize::from(fa.meta.num_params) {
                    st.facts.insert(k as u8, m);
                    st.no_q.insert(k as u8);
                }
            }
        }
        if let Some(cp) = cert
            && let Some(ps) = cp.param_specs.get(&id)
        {
            for (k, &sp) in ps.iter().enumerate() {
                if k < usize::from(fa.meta.num_params) {
                    apply_spec(&mut st, k as u8, sp);
                }
            }
        }
        let mut ret_poison = false;
        let stable: BTreeSet<u8> = (0..n as u8)
            .filter(|&r| {
                !fa.live_in.first().is_some_and(|l| l.contains(r)) && fa.insts.iter().filter(|i| op_use_def(i.op, n).1.contains(r)).count() == 1
            })
            .collect();
        let preds = preds(fa);
        let cold = cold(fa);
        let cells = crate::typed_cells::PrivateCells::new(fa);
        let mut typeofs = BTreeMap::<usize, u8>::new();
        let mut funs = BTreeMap::<u8, (usize, u32)>::new();
        let mut loaded = BTreeMap::<usize, u16>::new();
        let mut plain = BTreeSet::<u8>::new();
        let mut young = BTreeSet::<u8>::new();
        let mut globs = BTreeMap::<u8, usize>::new();
        let mut ctors = BTreeMap::<u8, usize>::new();
        let mut lclos = BTreeMap::<u8, u32>::new();
        let mut hot = BTreeSet::<(usize, usize)>::new();
        let mut null_cmp = BTreeMap::<u8, (u8, bool)>::new();
        let mut inst_cmp = BTreeMap::<u8, (u8, usize)>::new();
        let (ctx_p, ctx_a, ys_init) = if self.use_ctx {
            ("TyCtx * __restrict ctx, ", "ctx,", "ctx->young, span=ctx->span")
        } else {
            ("", "", "vm->nursery_start, span=vm->nursery_size")
        };
        if is_var {
            let _ = writeln!(
                b.code,
                "TY_LINK_{id} TyRet TYF_{id}(VmState * __restrict vm, uint8_t * __restrict cage, {ctx_p}CallFrame *fp, uint64_t *regs, uint32_t budget, uint32_t cl, const uint32_t *argv, uint32_t argc) {{
    (void)cl; (void)argv; (void)argc;
    uint32_t young={ys_init}; /*S*/"
            );
            for r in 0..n {
                let init = if r < fa.meta.num_params {
                    format!("{r}u<argc?argv[{r}]:SV_UNDEFINED")
                } else {
                    "SV_UNDEFINED".into()
                };
                let _ = writeln!(b.code, "    uint32_t r{r}={init}, y{r}=4u; uint64_t q{r}=0u;");
            }
        } else {
            let hdr_vars = if cert.is_some() {
                "/*S*/".to_owned()
            } else if own.is_some() {
                format!("uint32_t young={ys_init}, old=tv-young>=span; /*S*/")
            } else {
                format!("(void)tv; uint32_t young={ys_init}; /*S*/")
            };
            let _ = writeln!(
                b.code,
                "TY_LINK_{id} TyRet TYF_{id}(VmState * __restrict vm, uint8_t * __restrict cage, {ctx_p}CallFrame *fp, uint64_t *regs, uint32_t budget, uint32_t tv, uint32_t a0, uint32_t a1, uint32_t a2) {{
    {hdr_vars}"
            );
            for r in 0..n {
                let init = if r < fa.meta.num_params { format!("a{r}") } else { "SV_UNDEFINED".into() };
                let _ = writeln!(b.code, "    uint32_t r{r}={init}, y{r}=4u; uint64_t q{r}=0u;");
            }
        }
        // Write the frame's registers: live ones boxed (virtual varargs patched at root exit), rest cleared.
        let boxes = |live: crate::analyze::RegSet| -> String {
            let mut s = String::new();
            let mut va_mask = 0u64;
            for r in 0..n as u8 {
                if live.contains(r) {
                    if va.is_some_and(|v| v.va_regs.contains(&r)) {
                        va_mask |= 1u64 << r;
                        let _ = write!(s, "regs[{r}]=ETAG_UNDEFINED;");
                    } else {
                        let _ = write!(s, "{}", cells.exit_reg(r));
                    }
                } else {
                    let _ = write!(s, "regs[{r}]=ETAG_UNDEFINED;");
                }
            }
            if let Some(v) = va
                && va_mask != 0
            {
                let _ = write!(s, "ty_va_record(vm,fp,{va_mask}ull,{}u,argv,argc);", u8::from(v.is_args));
            }
            s
        };
        let batch_need = self.batch_need.get(&id).copied();
        b.code.push_str(&cells.decls());
        // A cold arguments shape changes which later iterator lookups the VM
        // performs. Let ordinary entry establish its cache before eliding it.
        // PC 0 consumes the original argv, not the live set after NewRestArray.
        if va.is_some_and(|v| v.is_args) {
            b.exits.insert(0);
            let _ = writeln!(b.code, "    if(vm->args_cache_epoch!=vm->proto_epoch || !vm->args_shapes[argc]){{for(unsigned i=0;i<{n}u;i++)regs[i]=i<argc?ty_box(vm,cage,argv[i]):ETAG_UNDEFINED;vm->fp=fp;vm->cur_ip=vm->funcs[{id}].code;vm->fuel_budget_left=budget;return (TyRet){{0u,1u,budget,0u}};}}");
        }
        // Keep ordinary counted loops at entry and on large or numeric arrays.
        if let Some(obj) = crate::typed_emit::tagged_fill(fa) {
            deopts.insert(0);
            let _ = writeln!(b.code, "    if (!r{obj} || (r{obj}&STAG_MASK)!=STAG_OBJECT || cage[r{obj}]!=CELL_ARRAY || (rd_u32(cage+r{obj})>>16)!=2u || rd_u32(cage+r{obj}+4)>1024u) goto D0;");
        }
        for (pos, i) in fa.insts.iter().enumerate() {
            let pc = i.pc;
            if fa.label_pcs.contains(&pc) {
                if falls && !unseen {
                    meet(&mut outs, pc, &st, cert.is_some());
                }
                st.facts.retain(|r, _| this.contains(r));
                st.no_q.retain(|r| this.contains(r));
                st.ents.clear();
                st.fields.clear();
                st.smis.clear();
                st.bools.clear();
                st.arrs.clear();
                st.root_arr.clear();
                let inc = if first { outs.get(&pc) } else { ins.get(&pc) };
                // Only a backedge leads here. It says what holds, so claim nothing onwards yet.
                unseen = first && pc != 0 && inc.is_none();
                if pc != 0 && let Some(inc) = inc {
                    st.facts.extend(&inc.facts);
                    st.ents.extend(&inc.ents);
                    st.fields.extend(&inc.fields);
                    st.no_q.extend(&inc.no_q);
                    st.smis.extend(&inc.smis);
                    st.bools.extend(&inc.bools);
                    st.arrs.extend(&inc.arrs);
                    st.root_arr.extend(&inc.root_arr);
                }
                plain.clear();
                young.clear();
                null_cmp.clear();
                inst_cmp.clear();
                funs.retain(|r, _| stable.contains(r));
                globs.retain(|r, _| stable.contains(r));
                ctors.retain(|r, _| stable.contains(r));
                lclos.retain(|r, _| stable.contains(r));
                let _ = writeln!(b.code, "P{pc}: ;");
            }
            if va.is_some_and(|v| pos < v.start_pos) {
                continue;
            }
            let narrow = |reg: u8, cands: u32| match self.flows[&id][pos][reg as usize] {
                h if h & ANY == 0 && cands & h != 0 => cands & h,
                _ => cands,
            };
            let mut back = None;
            let mut jump = |target: usize| {
                if target > pc {
                    return format!("goto P{target};");
                }
                back = Some(target);
                let live_boxes = boxes(fa.live_in_at_pc(target));
                if let Some(need) = batch_need {
                    format!(
                        "{{if(__builtin_expect(--budget<={need}u,0)){{uint32_t nb_=ibex_aot_refill_fuel(vm,budget,{need}u);if(nb_)budget=nb_;else if(budget==0u&&(budget=ibex_slow_budget(vm))>{need}u){{}}else if(budget==0u){{vm->fp=fp;vm->cur_ip=vm->funcs[{id}].code+{target};vm->paused_regs=regs;vm->paused_ics=vm->funcs[{id}].ics;vm->fuel_budget_left=0u;{live_boxes}return (TyRet){{0u,2u,0u,0u}};}}else{{vm->fp=fp;vm->cur_ip=vm->funcs[{id}].code+{target};vm->fuel_budget_left=budget;{live_boxes}return (TyRet){{0u,1u,budget,0u}};}}}}goto P{target};}}"
                    )
                } else {
                    format!(
                        "{{if(__builtin_expect(--budget==0u,0)&&!(budget=ibex_slow_budget(vm))){{vm->fp=fp;vm->cur_ip=vm->funcs[{id}].code+{target};vm->paused_regs=regs;vm->paused_ics=vm->funcs[{id}].ics;vm->fuel_budget_left=0u;{live_boxes}return (TyRet){{0u,2u,0u,0u}};}}goto P{target};}}"
                    )
                }
            };
            let ints = |a: u8, y: u8, smis: &BTreeSet<u8>| {
                if cert.is_some() {
                    match (smis.contains(&a), smis.contains(&y)) {
                        (true, true) => String::new(),
                        (true, false) => format!("if((r{y}&7u)!=STAG_SMI)goto D{pc};"),
                        (false, true) => format!("if((r{a}&7u)!=STAG_SMI)goto D{pc};"),
                        (false, false) => format!("if((r{a}&7u)!=STAG_SMI||(r{y}&7u)!=STAG_SMI)goto D{pc};"),
                    }
                } else {
                    format!("if((r{a}&7u)!=STAG_SMI||(r{y}&7u)!=STAG_SMI)goto D{pc};")
                }
            };
            let mut pre = cells.capture(pos, i.op, pc);
            let mut copy = match i.op {
                Mov { src, .. } => Some(src),
                _ => None,
            };
            let mut call_ret: Option<u32> = None;
            let mut cert_def: Option<FieldSpec> = None;
            let mut root_arr_def: Option<usize> = None;
            let call = |pre: &mut String, st: &mut FlowState<'a>, b: &mut Body, call_ret: &mut Option<u32>, cert_def: &mut Option<FieldSpec>, recv: u8, atom: u16, dst: u8, args: &[u8]| {
                let nm = name(self.view, u32::from(atom))?;
                let cands = narrow(recv, self.mask(|c| self.method(c, nm).is_some()));
                let fid = |c: usize| self.method(c, nm).unwrap();
                let arg = |k: usize| args.get(k).map_or_else(|| "SV_UNDEFINED".to_owned(), |r| format!("r{r}"));
                let args_s = format!("{},{},{}", arg(0), arg(1), arg(2));
                let arg_facts: Vec<Option<u32>> = args.iter().map(|r| st.facts.get(r).copied().filter(|&m| single_fixed_or_null(&self.classes, m))).collect();
                let args_hold = |st: &FlowState<'a>, m: u32| cert.is_none_or(|cp| {
                    bits(m).all(|c| cp.param_specs[&fid(c)].iter().enumerate().all(|(k, &sp)| args.get(k).map_or(sp == FieldSpec::Any, |&r| holds(st, r, sp))))
                });
                let mut live = fa.live_after[pos];
                live.remove(dst);
                let live_s = boxes(live);
                let poly_fixed = (2..=4).contains(&cands.count_ones()) && bits(cands).all(|c| self.fixed(c));
                if poly_fixed {
                    b.classes |= cands;
                    let cert_mask = cert.is_some().then(|| st.facts.get(&recv).copied()).flatten().filter(|&km| (km & NULLISH) == 0 && (km & cands) == km && km != 0);
                    let known_m = cert_mask.or_else(|| st.facts.get(&recv).copied().filter(|&km| (km & NULLISH) == 0 && !st.no_q.contains(&recv)));
                    let m = match known_m {
                        Some(km) if km & cands == 0 => return None,
                        Some(km) => km & cands,
                        None => cands,
                    };
                    b.unproven |= !args_hold(st, m);
                    for c in bits(m) {
                        let f = fid(c);
                        b.callees.insert(f);
                        b.call_args.push((f, arg_facts.clone()));
                    }
                    let mut rf_u = 0u32;
                    let mut rf_ok = true;
                    for c in bits(m) {
                        match self.ret_facts.get(&fid(c)) {
                            Some(&rm) => rf_u |= rm,
                            None => rf_ok = false,
                        }
                    }
                    if rf_ok && rf_u != 0 && single_fixed_or_null(&self.classes, rf_u) {
                        *call_ret = Some(rf_u);
                    }
                    if let Some(cp) = cert {
                        let mut rs = None;
                        for c in bits(m) {
                            let s = cp.ret_spec.get(&fid(c)).copied().unwrap_or(FieldSpec::Any);
                            rs = Some(match rs {
                                None => s,
                                Some(prev) if prev == s => prev,
                                _ => FieldSpec::Any,
                            });
                        }
                        *cert_def = rs;
                    }
                    st.fields.retain(|k, _| !bits(m).any(|c| self.writes[&fid(c)].contains(k.1)));
                    let deep = if bits(m).any(|c| self.cyclic.contains(&fid(c))) { format!("if(fp>=ty_top)goto D{pc};") } else { String::new() };
                    let batched = batch_need.is_some() && bits(m).all(|c| self.batch_need.contains_key(&fid(c)));
                    let cs: Vec<usize> = bits(m).collect();
                    let use_sid = cert.is_some() && known_m.is_some() && st.no_q.contains(&recv);
                    let mut chain = String::new();
                    for (idx, &c) in cs.iter().enumerate() {
                        let f = fid(c);
                        let call_c = if batched {
                            format!("budget--;t=TYF_{f}(vm,cage,{ctx_a}fp+1,regs+{n},budget,r{recv},{args_s});")
                        } else {
                            format!("if(__builtin_expect(--budget==0u,0)&&!(budget=ibex_slow_budget(vm)))t=ty_pause(vm,fp+1,regs+{n},{f}u,{args_s});else t=TYF_{f}(vm,cage,{ctx_a}fp+1,regs+{n},budget,r{recv},{args_s});")
                        };
                        let cmp_c = if use_sid {
                            if self.use_ctx { format!("sid_==(uint32_t)(ctx->s[{c}]>>32)") } else { format!("sid_==(uint32_t)(S{c}>>32)") }
                        } else if known_m.is_some() {
                            self.has_shape(recv, c)
                        } else {
                            self.is(recv, c)
                        };
                        let cond = if idx == 0 {
                            format!("if({cmp_c})")
                        } else if known_m.is_some() && idx + 1 == cs.len() && m == known_m.unwrap() {
                            "else ".to_owned()
                        } else {
                            format!("else if({cmp_c})")
                        };
                        let brk = if known_m.is_none() { "break;" } else { "" };
                        let _ = write!(chain, "{cond}{{cf_={f}u;{call_c}{brk}}}");
                    }
                    let body_s = match known_m {
                        None => {
                            let reload: String = cs
                                .iter()
                                .map(|&c| if self.use_ctx { format!("ctx->s[{c}]=ty_s[{c}];") } else { format!("S{c}=ty_s[{c}];") })
                                .collect();
                            st.no_q.remove(&recv);
                            format!(
                                "if(__builtin_expect((r{recv}&7u)||!r{recv},0))goto D{pc};q{recv}=ty_shape(cage,r{recv});for(;;){{{chain}else{{if(!ty_learn(vm,r{recv},q{recv},{m}u))goto D{pc};{reload}}}}}"
                            )
                        }
                        Some(km) => {
                            let load_q = if use_sid {
                                format!("uint32_t sid_=rd_u32(cage+r{recv}+4u);")
                            } else if st.no_q.remove(&recv) {
                                format!("q{recv}=ty_shape(cage,r{recv});")
                            } else {
                                String::new()
                            };
                            if m != km { format!("{load_q}{chain}else goto D{pc};") } else { format!("{load_q}{chain}") }
                        }
                    };
                    st.facts.insert(recv, m);
                    return Some(format!(
                        "{{TyRet t;uint32_t cf_=0u;{deep}{body_s}
    if(__builtin_expect(t.st,0)){{ty_frame(vm,fp+1,regs,regs+{n},cf_,PTAG_OBJECT|ty_closure(vm,cf_),PTAG_OBJECT|r{recv},vm->funcs[{id}].code+{},{dst}u|{}u<<8,{id}u);{live_s}return (TyRet){{0u,t.st,budget,0u}};}}budget=t.b;r{dst}=t.v;}}",
                        pc + i.len,
                        i.len
                    ));
                }
                let m = self.receiver(pre, &mut st.facts, &mut st.no_q, &mut b.classes, recv, cands, pc)?;
                b.unproven |= !args_hold(st, m);
                for c in bits(m) {
                    let f = fid(c);
                    b.callees.insert(f);
                    b.call_args.push((f, arg_facts.clone()));
                }
                let mut rf_u = 0u32;
                let mut rf_ok = true;
                for c in bits(m) {
                    match self.ret_facts.get(&fid(c)) {
                        Some(&rm) => rf_u |= rm,
                        None => rf_ok = false,
                    }
                }
                if rf_ok && rf_u != 0 && single_fixed_or_null(&self.classes, rf_u) {
                    *call_ret = Some(rf_u);
                }
                if let Some(cp) = cert
                    && m.count_ones() == 1
                {
                    *cert_def = cp.ret_spec.get(&fid(m.trailing_zeros() as usize)).copied();
                }
                st.fields.retain(|k, _| !bits(m).any(|c| self.writes[&fid(c)].contains(k.1)));
                let deep = if bits(m).any(|c| self.cyclic.contains(&fid(c))) { format!("if(fp>=ty_top)goto D{pc};") } else { String::new() };
                let f = self.pick(recv, m, |c| format!("{}u", fid(c)));
                let target = self.pick(recv, m, |c| format!("TYF_{}(vm,cage,{ctx_a}fp+1,regs+{n},budget,r{recv},{args_s})", fid(c)));
                let invoke = if batch_need.is_some() && bits(m).all(|c| self.batch_need.contains_key(&fid(c))) {
                    format!("budget--;t={target};")
                } else {
                    format!("if(__builtin_expect(--budget==0u,0)&&!(budget=ibex_slow_budget(vm)))t=ty_pause(vm,fp+1,regs+{n},{f},{args_s});else t={target};")
                };
                Some(format!(
                    "{{TyRet t;{deep}{invoke}
    if(__builtin_expect(t.st,0)){{ty_frame(vm,fp+1,regs,regs+{n},{f},PTAG_OBJECT|ty_closure(vm,{f}),PTAG_OBJECT|r{recv},vm->funcs[{id}].code+{},{dst}u|{}u<<8,{id}u);{live_s}return (TyRet){{0u,t.st,budget,0u}};}}budget=t.b;r{dst}=t.v;}}",
                    pc + i.len,
                    i.len
                ))
            };
            // Call of a known global function or a dynamic closure value.
            let fcall = |b: &mut Body, facts: &BTreeMap<u8, u32>, fields: &mut BTreeMap<(u8, &[u8]), u8>, call_ret: &mut Option<u32>, callee: u8, this_r: Option<u8>, dst: u8, args: &[u8]| -> Option<String> {
                let this_expr = this_r.map_or_else(|| "ETAG_UNDEFINED".to_owned(), |r| format!("ty_box(vm,cage,r{r})"));
                let mut live = fa.live_after[pos];
                live.remove(dst);
                let live_s = boxes(live);
                let known = funs.get(&callee).copied().or_else(|| {
                    let atom = global_def(fa, &preds, pos, callee)?;
                    Some((self.gidx[&atom], *self.gfuns.get(name(self.view, u32::from(atom))?)?))
                });
                if let Some((k, f)) = known {
                    if !self.plain.contains(&f) {
                        return Some(format!("goto D{pc};"));
                    }
                    if self.varargs.contains_key(&f)
                        && (args.len() > 16 || args.len() > usize::from(self.num_regs.get(&f).copied().unwrap_or(0)))
                    {
                        return Some(format!("goto D{pc};"));
                    }
                    b.callees.insert(f);
                    b.unproven |= cert.is_some_and(|cp| cp.param_specs[&f].iter().any(|&sp| sp != FieldSpec::Any));
                    let arg_facts: Vec<Option<u32>> = args.iter().map(|r| facts.get(r).copied().filter(|&m| single_fixed_or_null(&self.classes, m))).collect();
                    b.call_args.push((f, arg_facts));
                    if let Some(&rm) = self.ret_facts.get(&f)
                        && single_fixed_or_null(&self.classes, rm)
                    {
                        *call_ret = Some(rm);
                    }
                    fields.retain(|fk, _| !self.writes[&f].contains(fk.1));
                    let deep = if self.cyclic.contains(&f) { format!("if(fp>=ty_top)goto D{pc};") } else { String::new() };
                    if self.is_var_id(f) {
                        let argc = args.len();
                        let av_len = argc.max(1);
                        let av_init = if argc == 0 {
                            "0u".to_owned()
                        } else {
                            args.iter().map(|r| format!("r{r}")).collect::<Vec<_>>().join(",")
                        };
                        let invoke = if batch_need.is_some() && self.batch_need.contains_key(&f) {
                            format!("budget--;t=TYF_{f}(vm,cage,{ctx_a}fp+1,regs+{n},budget,0u,av_,{argc}u);")
                        } else {
                            format!("if(__builtin_expect(--budget==0u,0)&&!(budget=ibex_slow_budget(vm)))t=ty_pause_v(vm,fp+1,regs+{n},{f}u,av_,{argc}u);else t=TYF_{f}(vm,cage,{ctx_a}fp+1,regs+{n},budget,0u,av_,{argc}u);")
                        };
                        return Some(format!(
                            "{{uint32_t av_[{av_len}]={{{av_init}}};TyRet t;{deep}{invoke}
    if(__builtin_expect(t.st,0)){{ty_frame_v(vm,fp+1,regs,regs+{n},{f}u,ty_box(vm,cage,255u|3u<<8|{k}u<<10),{this_expr},vm->funcs[{id}].code+{},{dst}u|{}u<<8,{id}u,{argc}u);{live_s}return (TyRet){{0u,t.st,budget,0u}};}}budget=t.b;r{dst}=t.v;}}",
                            pc + i.len,
                            i.len
                        ));
                    }
                    let arg = |j: usize| args.get(j).map_or_else(|| "SV_UNDEFINED".to_owned(), |r| format!("r{r}"));
                    let args_s = format!("{},{},{}", arg(0), arg(1), arg(2));
                    let invoke = if batch_need.is_some() && self.batch_need.contains_key(&f) {
                        format!("budget--;t=TYF_{f}(vm,cage,{ctx_a}fp+1,regs+{n},budget,SV_UNDEFINED,{args_s});")
                    } else {
                        format!("if(__builtin_expect(--budget==0u,0)&&!(budget=ibex_slow_budget(vm)))t=ty_pause(vm,fp+1,regs+{n},{f}u,{args_s});else t=TYF_{f}(vm,cage,{ctx_a}fp+1,regs+{n},budget,SV_UNDEFINED,{args_s});")
                    };
                    return Some(format!(
                        "{{TyRet t;{deep}{invoke}
    if(__builtin_expect(t.st,0)){{ty_frame(vm,fp+1,regs,regs+{n},{f}u,ty_box(vm,cage,255u|3u<<8|{k}u<<10),{this_expr},vm->funcs[{id}].code+{},{dst}u|{}u<<8,{id}u);{live_s}return (TyRet){{0u,t.st,budget,0u}};}}budget=t.b;r{dst}=t.v;}}",
                        pc + i.len,
                        i.len
                    ));
                }
                // Direct call of a closure created in this function (`NewClosure`/`NewClosure1`).
                if let Some(&cf) = lclos.get(&callee).filter(|f| self.closures.contains(f)) {
                    if args.len() > 16 {
                        return None;
                    }
                    if self.varargs.contains_key(&cf) && args.len() > usize::from(self.num_regs[&cf]) {
                        return Some(format!("goto D{pc};"));
                    }
                    b.callees.insert(cf);
                    fields.clear();
                    let argc = args.len();
                    let deep = if self.cyclic.contains(&cf) { format!("if(fp>=ty_top)goto D{pc};") } else { String::new() };
                    if !self.is_var_id(cf) {
                        let arg = |j: usize| args.get(j).map_or_else(|| "SV_UNDEFINED".to_owned(), |r| format!("r{r}"));
                        let args_s = format!("{},{},{}", arg(0), arg(1), arg(2));
                        return Some(format!(
                            "{{uint32_t cl_=r{callee};TyRet t;{deep}if(__builtin_expect(--budget==0u,0)&&!(budget=ibex_slow_budget(vm)))t=ty_pause(vm,fp+1,regs+{n},{cf}u,{args_s});else t=TYF_{cf}(vm,cage,{ctx_a}fp+1,regs+{n},budget,cl_,{args_s});if(__builtin_expect(t.st,0)){{ty_frame_v(vm,fp+1,regs,regs+{n},{cf}u,PTAG_OBJECT|cl_,{this_expr},vm->funcs[{id}].code+{},{dst}u|{}u<<8,{id}u,{argc}u);{live_s}return (TyRet){{0u,t.st,budget,0u}};}}budget=t.b;r{dst}=t.v;}}",
                            pc + i.len,
                            i.len
                        ));
                    }
                    let av_len = argc.max(1);
                    let av_init = if argc == 0 { "0u".to_owned() } else { args.iter().map(|r| format!("r{r}")).collect::<Vec<_>>().join(",") };
                    return Some(format!(
                        "{{uint32_t cl_=r{callee};uint32_t av_[{av_len}]={{{av_init}}};TyRet t;{deep}if(__builtin_expect(--budget==0u,0)&&!(budget=ibex_slow_budget(vm)))t=ty_pause_v(vm,fp+1,regs+{n},{cf}u,av_,{argc}u);else t=TYF_{cf}(vm,cage,{ctx_a}fp+1,regs+{n},budget,cl_,av_,{argc}u);if(__builtin_expect(t.st,0)){{ty_frame_v(vm,fp+1,regs,regs+{n},{cf}u,PTAG_OBJECT|cl_,{this_expr},vm->funcs[{id}].code+{},{dst}u|{}u<<8,{id}u,{argc}u);{live_s}return (TyRet){{0u,t.st,budget,0u}};}}budget=t.b;r{dst}=t.v;}}",
                        pc + i.len,
                        i.len
                    ));
                }
                // Dynamic closure call: dispatch through `ty_dyn`/`tg_dyn`.
                if args.len() > 16 || (self.closures.is_empty() && self.plain.is_empty()) {
                    return None;
                }
                b.has_dyn = true;
                fields.clear();
                let argc = args.len();
                let av_len = argc.max(1);
                let av_init = if argc == 0 { "0u".to_owned() } else { args.iter().map(|r| format!("r{r}")).collect::<Vec<_>>().join(",") };
                let guess = self.guesses.get(&(id, pos)).copied().filter(|g| self.closures.contains(g));
                if let Some(g) = guess {
                    b.callees.insert(g);
                    if !self.is_var_id(g) {
                        let arg = |j: usize| args.get(j).map_or_else(|| "SV_UNDEFINED".to_owned(), |r| format!("r{r}"));
                        let args_s = format!("{},{},{}", arg(0), arg(1), arg(2));
                        return Some(format!(
                            "{{uint32_t cl_=r{callee};if(__builtin_expect((cl_&7u)!=STAG_OBJECT||!cl_||cage[cl_]!=CELL_CLOSURE||rd_u32(cage+cl_+20u)!=vm->cur_module_id,0))goto D{pc};uint32_t fid_=rd_u32(cage+cl_+4u);if(__builtin_expect(fp>=ty_top||!ty_is_dyn(fid_,{argc}u),0))goto D{pc};TyRet t;if(__builtin_expect(--budget==0u,0)&&!(budget=ibex_slow_budget(vm))){{uint32_t av_[{av_len}]={{{av_init}}};t=ty_pause_v(vm,fp+1,regs+{n},fid_,av_,{argc}u);}}else if(__builtin_expect(fid_=={g}u,1))t=TYF_{g}(vm,cage,{ctx_a}fp+1,regs+{n},budget,cl_,{args_s});else{{uint32_t av_[{av_len}]={{{av_init}}};t=TYDYN(vm,cage,fp+1,regs+{n},budget,fid_,cl_,av_,{argc}u);}}if(__builtin_expect(t.st,0)){{ty_frame_v(vm,fp+1,regs,regs+{n},fid_,PTAG_OBJECT|cl_,{this_expr},vm->funcs[{id}].code+{},{dst}u|{}u<<8,{id}u,{argc}u);{live_s}return (TyRet){{0u,t.st,budget,0u}};}}budget=t.b;r{dst}=t.v;}}",
                            pc + i.len,
                            i.len
                        ));
                    }
                }
                let direct = match guess {
                    Some(g) => format!("fid_=={g}u?TYF_{g}(vm,cage,{ctx_a}fp+1,regs+{n},budget,cl_,av_,{argc}u):"),
                    None => String::new(),
                };
                Some(format!(
                    "{{uint32_t cl_=r{callee};if(__builtin_expect((cl_&7u)!=STAG_OBJECT||!cl_||cage[cl_]!=CELL_CLOSURE||rd_u32(cage+cl_+20u)!=vm->cur_module_id,0))goto D{pc};uint32_t fid_=rd_u32(cage+cl_+4u);if(__builtin_expect(fp>=ty_top||!ty_is_dyn(fid_,{argc}u),0))goto D{pc};uint32_t av_[{av_len}]={{{av_init}}};TyRet t;if(__builtin_expect(--budget==0u,0)&&!(budget=ibex_slow_budget(vm)))t=ty_pause_v(vm,fp+1,regs+{n},fid_,av_,{argc}u);else t={direct}TYDYN(vm,cage,fp+1,regs+{n},budget,fid_,cl_,av_,{argc}u);if(__builtin_expect(t.st,0)){{ty_frame_v(vm,fp+1,regs,regs+{n},fid_,PTAG_OBJECT|cl_,{this_expr},vm->funcs[{id}].code+{},{dst}u|{}u<<8,{id}u,{argc}u);{live_s}return (TyRet){{0u,t.st,budget,0u}};}}budget=t.b;r{dst}=t.v;}}",
                    pc + i.len,
                    i.len
                ))
            };
            let mut new_global = None;
            let mut new_ctor = None;
            let mut new_function = None;
            let line = match i.op {
                TypeOf { dst, src } => (|| {
                    let (LoadStr { dst: k, sid }, cmp) = (fa.insts.get(pos + 1)?.op, fa.insts.get(pos + 2)?.op) else { return None };
                    let ops = match cmp {
                        StrictEq { a, b: y, .. } | StrictNeq { a, b: y, .. } | JStrictEq { a, b: y, .. } | JStrictNeq { a, b: y, .. } => (a, y),
                        _ => return None,
                    };
                    let after = fa.live_after[pos + 2];
                    let def = op_use_def(cmp, n).1;
                    if ![(dst, k), (k, dst)].contains(&ops)
                        || fa.label_pcs.contains(&fa.insts[pos + 1].pc)
                        || fa.label_pcs.contains(&fa.insts[pos + 2].pc)
                        || (after.contains(dst) && !def.contains(dst))
                        || (after.contains(k) && !def.contains(k))
                    {
                        return None;
                    }
                    let test = match name(self.view, sid)? {
                        b"number" => format!("((r{src}&7u)==STAG_SMI||(r{src}&7u)==STAG_BOXED_DOUBLE)"),
                        b"string" => format!("((r{src}&7u)==STAG_STRING)"),
                        b"boolean" => format!("(r{src}==SV_TRUE||r{src}==SV_FALSE)"),
                        b"undefined" => format!("(r{src}==SV_UNDEFINED)"),
                        _ => return None,
                    };
                    typeofs.insert(pos + 2, dst);
                    Some(format!("r{dst}={test}?SV_TRUE:SV_FALSE;"))
                })(),
                LoadStr { .. } if typeofs.contains_key(&(pos + 1)) => Some(String::new()),
                StrictEq { dst, .. } | StrictNeq { dst, .. } if typeofs.contains_key(&pos) => {
                    let t = typeofs[&pos];
                    Some(if matches!(i.op, StrictEq { .. }) { format!("r{dst}=r{t};") } else { format!("r{dst}=r{t}==SV_TRUE?SV_FALSE:SV_TRUE;") })
                }
                JStrictEq { target, .. } | JStrictNeq { target, .. } if typeofs.contains_key(&pos) => {
                    let t = typeofs[&pos];
                    Some(format!("if({}(r{t}==SV_TRUE)){}", if matches!(i.op, JStrictNeq { .. }) { "!" } else { "" }, jump(target)))
                }
                LoadThis(d) => own.map(|_| format!("r{d}=tv;")),
                Mov { src, .. } if va.is_some_and(|v| v.va_regs.contains(&src)) => Some(String::new()),
                Mov { dst, src } => Some(format!("r{dst}=r{src};q{dst}=q{src};y{dst}=y{src};")),
                LoadNull(d) => Some(format!("r{d}=SV_NULL;")),
                LoadUndef(d) => Some(format!("r{d}=SV_UNDEFINED;")),
                LoadZero(d) => Some(format!("r{d}=STAG_SMI;")),
                LoadTrue(d) => Some(format!("r{d}=SV_TRUE;")),
                LoadFalse(d) => Some(format!("r{d}=SV_FALSE;")),
                LoadI8 { dst, imm } => smi(i32::from(imm)).map(|v| format!("r{dst}={v}u;")),
                LoadI32 { dst, imm } => smi(imm).map(|v| format!("r{dst}={v}u;")),
                AddI8N { dst, src, imm } => {
                    let chk = if cert.is_some() && st.smis.contains(&src) { String::new() } else { format!("if(__builtin_expect((r{src}&7u)!=STAG_SMI,0))goto D{pc};") };
                    Some(format!("{{{chk}int32_t _s;if(__builtin_expect(__builtin_add_overflow((int32_t)r{src},{},&_s),0))goto D{pc};r{dst}=(uint32_t)_s;}}", i32::from(imm) * 8))
                }
                IncDec { dst, old, delta } => {
                    let chk = if cert.is_some() && st.smis.contains(&old) { String::new() } else { format!("if(__builtin_expect((r{old}&7u)!=STAG_SMI,0))goto D{pc};") };
                    Some(format!("{{{chk}int32_t _s;if(__builtin_expect(__builtin_add_overflow((int32_t)r{old},{},&_s),0))goto D{pc};r{dst}=(uint32_t)_s;}}", i32::from(delta) * 8))
                }
                BitAndI8N { dst, src, imm } => Some(if cert.is_some() && st.smis.contains(&src) {
                    format!("r{dst}=r{src}&(uint32_t)(((int32_t)({imm})<<3)|7);")
                } else {
                    format!("if((r{src}&7u)!=STAG_SMI||!ty_smi(ty_int(r{src})&({imm}),&r{dst}))goto D{pc};")
                }),
                ShrI8 { dst, src, imm } => Some(if cert.is_some() && st.smis.contains(&src) {
                    format!("r{dst}=((uint32_t)(ty_int(r{src})>>{})<<3)|STAG_SMI;", imm & 31)
                } else {
                    format!("if((r{src}&7u)!=STAG_SMI||!ty_smi(ty_int(r{src})>>{},&r{dst}))goto D{pc};", imm & 31)
                }),
                Mul { dst, a, b: y } => Some(format!(
                    "{{uint32_t x=r{a},y=r{y};{}int64_t ix=ty_int(x),iy=ty_int(y),p=ix*iy;if((p==0&&(ix<0||iy<0))||!ty_smi(p,&r{dst}))goto D{pc};}}",
                    ints(a, y, &st.smis)
                )),
                Add { dst, a, b: y } | BitAnd { dst, a, b: y } | BitOr { dst, a, b: y } | BitXor { dst, a, b: y } => {
                    let e = match i.op {
                        Add { .. } => "x+y-STAG_SMI",
                        BitAnd { .. } => "x&y",
                        BitOr { .. } => "x|y",
                        _ => "(x^y)|STAG_SMI",
                    };
                    let range = if matches!(i.op, Add { .. }) {
                        format!("if((uint32_t)(ty_int(x)+ty_int(y))+268435456u>536870911u)goto D{pc};")
                    } else {
                        String::new()
                    };
                    Some(format!("{{uint32_t x=r{a},y=r{y};{}{range}r{dst}={e};}}", ints(a, y, &st.smis)))
                }
                Lt { dst, a, b: y } | Le { dst, a, b: y } | Gt { dst, a, b: y } | Ge { dst, a, b: y } | Eq { dst, a, b: y }
                | Neq { dst, a, b: y } | StrictEq { dst, a, b: y } | StrictNeq { dst, a, b: y } => {
                    let imm_eq = matches!(i.op, StrictEq { .. } | StrictNeq { .. })
                        && (st.bools.contains(&a)
                            || st.bools.contains(&y)
                            || matches!(st.facts.get(&a).copied(), Some(m) if m == NULL_BIT || m == UNDEF_BIT)
                            || matches!(st.facts.get(&y).copied(), Some(m) if m == NULL_BIT || m == UNDEF_BIT));
                    if imm_eq {
                        let op_s = if matches!(i.op, StrictNeq { .. }) { "!=" } else { "==" };
                        Some(format!("r{dst}=(r{a}{op_s}r{y})?SV_TRUE:SV_FALSE;"))
                    } else if cert.is_some()
                        && let Some(cond) = cert_cmp_cond(i.op, a, y, &st)
                    {
                        Some(format!("r{dst}={cond}?SV_TRUE:SV_FALSE;"))
                    } else {
                        let (f, neg) = match i.op {
                            Lt { .. } => ("TYC_lt(cage,", false),
                            Le { .. } => ("TYC_le(cage,", false),
                            Gt { .. } => ("TYC_gt(cage,", false),
                            Ge { .. } => ("TYC_ge(cage,", false),
                            Eq { .. } => ("TYC_eq(vm,cage,0,", false),
                            Neq { .. } => ("TYC_eq(vm,cage,0,", true),
                            StrictEq { .. } => ("TYC_eq(vm,cage,1,", false),
                            _ => ("TYC_eq(vm,cage,1,", true),
                        };
                        let (t, e) = if neg { ("SV_FALSE", "SV_TRUE") } else { ("SV_TRUE", "SV_FALSE") };
                        Some(format!("{{uint32_t c_={f}r{a},r{y});if(__builtin_expect(c_>1u,0))goto D{pc};r{dst}=c_?{t}:{e};}}"))
                    }
                }
                JLess { a, b: y, target } | JLessN { a, b: y, target } => Some(
                    if cert.is_some() && let Some(cond) = cert_cmp_cond(i.op, a, y, &st) {
                        format!("if({cond}){}", jump(target))
                    } else {
                        format!("{{uint32_t c_=TYC_lt(cage,r{a},r{y});if(__builtin_expect(c_>1u,0))goto D{pc};if(c_){}}}", jump(target))
                    },
                ),
                JLeN { a, b: y, target } => Some(
                    if cert.is_some() && let Some(cond) = cert_cmp_cond(i.op, a, y, &st) {
                        format!("if({cond}){}", jump(target))
                    } else {
                        format!("{{uint32_t c_=TYC_le(cage,r{a},r{y});if(__builtin_expect(c_>1u,0))goto D{pc};if(c_){}}}", jump(target))
                    },
                ),
                JStrictEq { a, b: y, target } | JStrictNeq { a, b: y, target } => Some(
                    if st.bools.contains(&a)
                        || st.bools.contains(&y)
                        || matches!(st.facts.get(&a).copied(), Some(m) if m == NULL_BIT || m == UNDEF_BIT)
                        || matches!(st.facts.get(&y).copied(), Some(m) if m == NULL_BIT || m == UNDEF_BIT)
                    {
                        let op_s = if matches!(i.op, JStrictNeq { .. }) { "!=" } else { "==" };
                        format!("if(r{a}{op_s}r{y}){}", jump(target))
                    } else if cert.is_some() && let Some(cond) = cert_cmp_cond(i.op, a, y, &st) {
                        format!("if({cond}){}", jump(target))
                    } else {
                        let neg = if matches!(i.op, JStrictNeq { .. }) { "!" } else { "" };
                        format!("{{uint32_t c_=TYC_eq(vm,cage,1,r{a},r{y});if(__builtin_expect(c_>1u,0))goto D{pc};if({neg}c_){}}}", jump(target))
                    },
                ),
                JStrictEqI8 { a, imm, target } | JStrictNeqI8 { a, imm, target } => {
                    let k = smi(i32::from(imm))?;
                    let neg = if matches!(i.op, JStrictNeqI8 { .. }) { "!" } else { "" };
                    Some(if cert.is_some() && st.smis.contains(&a) {
                        let op_s = if matches!(i.op, JStrictNeqI8 { .. }) { "!=" } else { "==" };
                        format!("if(r{a}{op_s}{k}u){}", jump(target))
                    } else {
                        format!("{{uint32_t c_=TYC_eq(vm,cage,1,r{a},{k}u);if(__builtin_expect(c_>1u,0))goto D{pc};if({neg}c_){}}}", jump(target))
                    })
                }
                IncAndJLessN { ra, rb, target } => Some(format!(
                    "{{{}int64_t nx_=(int64_t)ty_int(r{ra})+1;if(!ty_smi(nx_,&r{ra}))goto D{pc};if(nx_<(int64_t)ty_int(r{rb})){}}}",
                    ints(ra, rb, &st.smis),
                    jump(target)
                )),
                JTypeOf { src, tag, target } => {
                    let cond = if tag & 0x7f == 3 {
                        let neg = if tag & 0x80 != 0 { "!" } else { "" };
                        format!("{neg}((r{src}&7u)==STAG_SMI||(r{src}&7u)==STAG_BOXED_DOUBLE)")
                    } else {
                        format!("inline_typeof_matches(vm,cage,unpack_sv(cage,r{src}),{tag}u)")
                    };
                    Some(format!("if({cond}){}", jump(target)))
                }
                Not { dst, src } => Some(match cert.and_then(|_| cert_truthy_cond(src, &st)).or_else(|| st.bools.contains(&src).then(|| format!("r{src}==SV_TRUE"))) {
                    Some(cond) => format!("r{dst}=({cond})?SV_FALSE:SV_TRUE;"),
                    None => format!("r{dst}=ty_truthy(vm,cage,r{src})?SV_FALSE:SV_TRUE;"),
                }),
                JTrue { cond, target } => Some(match cert.and_then(|_| cert_truthy_cond(cond, &st)).or_else(|| st.bools.contains(&cond).then(|| format!("r{cond}==SV_TRUE"))) {
                    Some(c) => format!("if({c}){}", jump(target)),
                    None => format!("if(ty_truthy(vm,cage,r{cond})){}", jump(target)),
                }),
                JFalse { cond, target } => Some(match cert.and_then(|_| cert_truthy_cond(cond, &st)).or_else(|| st.bools.contains(&cond).then(|| format!("r{cond}==SV_TRUE"))) {
                    Some(c) => format!("if(!({c})){}", jump(target)),
                    None => format!("if(!ty_truthy(vm,cage,r{cond})){}", jump(target)),
                }),
                JNullish { cond, target } => Some(
                    if cert.is_some() && st.facts.get(&cond).is_some_and(|&m| (m & UNDEF_BIT) == 0 && (m & !NULLISH) != 0) {
                        format!("if(r{cond}==SV_NULL){}", jump(target))
                    } else {
                        format!("if(r{cond}==SV_NULL||r{cond}==SV_UNDEFINED){}", jump(target))
                    },
                ),
                JNotNullish { cond, target } => Some(
                    if cert.is_some() && st.facts.get(&cond).is_some_and(|&m| (m & UNDEF_BIT) == 0 && (m & !NULLISH) != 0) {
                        format!("if(r{cond}!=SV_NULL){}", jump(target))
                    } else {
                        format!("if(r{cond}!=SV_NULL&&r{cond}!=SV_UNDEFINED){}", jump(target))
                    },
                ),
                Jmp { target } | Jmp32 { target } => Some(jump(target)),
                Ret(r) => {
                    if !ret_poison {
                        match st.facts.get(&r).copied().filter(|&m| single_fixed_or_null(&self.classes, m)) {
                            Some(m) => {
                                let u = b.ret_fact.unwrap_or(0) | m;
                                if single_fixed_or_null(&self.classes, u) {
                                    b.ret_fact = Some(u);
                                } else {
                                    b.ret_fact = None;
                                    ret_poison = true;
                                }
                            }
                            None => {
                                b.ret_fact = None;
                                ret_poison = true;
                            }
                        }
                    }
                    b.unproven |= cert.is_some_and(|cp| !holds(&st, r, cp.ret_spec[&id]));
                    Some(format!("return (TyRet){{r{r},0u,budget,0u}};"))
                }
                RetUndef => {
                    if !ret_poison {
                        b.ret_fact = Some(b.ret_fact.unwrap_or(0) | UNDEF_BIT);
                    }
                    b.unproven |= cert.is_some_and(|cp| cp.ret_spec[&id] != FieldSpec::Any);
                    Some("return (TyRet){SV_UNDEFINED,0u,budget,0u};".into())
                }
                GetLength { dst, obj } if va.is_some_and(|v| v.va_regs.contains(&obj)) => {
                    Some(format!("r{dst}=(argc<<3)|STAG_SMI;"))
                }
                GetLength { dst, obj } => Some(format!("if(!ty_get_length(cage,r{obj},&r{dst}))goto D{pc};")),
                GetByVal { dst, obj, key } if va.is_some_and(|v| v.va_regs.contains(&obj)) => {
                    Some(format!("{{if((r{key}&7u)!=STAG_SMI)goto D{pc};uint32_t k_=(uint32_t)ty_int(r{key});if(k_>=argc)goto D{pc};r{dst}=argv[k_];}}"))
                }
                GetByVal { dst, obj, key } => Some(if cert.is_some() && let Some(&arr_cls) = st.arrs.get(&obj) {
                    cert_def = Some(match arr_cls {
                        Some(d) => FieldSpec::Fixed { cls: d, nullish: NULL_BIT },
                        None => FieldSpec::Smi,
                    });
                    if let Some(&rk) = st.root_arr.get(&obj) {
                        cert_get_val_root(dst, rk, &format!("r{key}"), st.smis.contains(&key), pc)
                    } else {
                        cert_get_val(dst, obj, &format!("r{key}"), st.smis.contains(&key), arr_cls, pc)
                    }
                } else {
                    format!("if(!ty_get_index(cage,r{obj},r{key},&r{dst}))goto D{pc};")
                }),
                PutByVal { obj, key, val } => Some(
                    if cert.is_some() && st.arrs.get(&obj) == Some(&None) && st.smis.contains(&val) {
                        cert_put_smi_val(obj, &format!("r{key}"), st.smis.contains(&key), val, pc)
                    } else {
                        b.unproven |= cert.is_some_and(CertPlan::types_arrays);
                        format!("if(!ty_put_index(vm,cage,r{obj},r{key},r{val}))goto D{pc};")
                    },
                ),
                GetByIdx { dst, obj, idx } if va.is_some_and(|v| v.va_regs.contains(&obj)) => {
                    Some(format!("{{if({idx}u>=argc)goto D{pc};r{dst}=argv[{idx}u];}}"))
                }
                GetByIdx { dst, obj, idx } => smi(i32::from(idx)).map(|k| {
                    if cert.is_some() && let Some(&arr_cls) = st.arrs.get(&obj) {
                        cert_def = Some(match arr_cls {
                            Some(d) => FieldSpec::Fixed { cls: d, nullish: NULL_BIT },
                            None => FieldSpec::Smi,
                        });
                        if let Some(&rk) = st.root_arr.get(&obj) {
                            cert_get_val_root(dst, rk, &format!("{k}u"), true, pc)
                        } else {
                            cert_get_val(dst, obj, &format!("{k}u"), true, arr_cls, pc)
                        }
                    } else {
                        format!("if(!ty_get_index(cage,r{obj},{k}u,&r{dst}))goto D{pc};")
                    }
                }),
                PutByIdx { obj, val, idx } => smi(i32::from(idx)).map(|k| {
                    if cert.is_some() && st.arrs.get(&obj) == Some(&None) && st.smis.contains(&val) {
                        cert_put_smi_val(obj, &format!("{k}u"), true, val, pc)
                    } else {
                        b.unproven |= cert.is_some_and(CertPlan::types_arrays);
                        format!("if(!ty_put_index(vm,cage,r{obj},{k}u,r{val}))goto D{pc};")
                    }
                }),
                GetUpval { dst, idx } if fa.meta.num_upvalues > 0 && (is_var || (own.is_none() && self.closures.contains(&id))) => {
                    let cl = if is_var { "cl" } else { "tv" };
                    Some(format!("r{dst}=rd_u32(cage+{cl}+24u+{}u);", 4 * u32::from(idx)))
                }
                GetUpvals { dst, start, count } if fa.meta.num_upvalues > 0 && (is_var || (own.is_none() && self.closures.contains(&id))) => {
                    let cl = if is_var { "cl" } else { "tv" };
                    let s: String = (0..count).map(|j| format!("r{}=rd_u32(cage+{cl}+24u+{}u);", dst + j, 4 * u32::from(start + j))).collect();
                    Some(s)
                }
                NewCell { dst, src } => Some(match cells.init_lazy(dst, src) {
                    Some(lazy) => lazy,
                    None => format!(
                        "if(__builtin_expect(!ty_new_cell(vm,cage,r{src},&r{dst}),0)){{ty_cur->misses--;goto D{pc};}}"
                    ),
                }),
                LoadCell { dst, cell } if cells.is(pos, cell) => Some(format!("r{dst}=c{cell};")),
                StoreCell { cell, val } if cells.is(pos, cell) => Some(format!("c{cell}=r{val};")),
                LoadCell { dst, cell } => Some(format!("r{dst}=rd_u32(cage+(r{cell}&~7u)+OFF_UPVAL_VALUE);")),
                StoreCell { cell, val } => {
                    let barrier = if plain.contains(&val) || young.contains(&cell) {
                        String::new()
                    } else {
                        format!("if(__builtin_expect(c_-young>=span,0)){{if(r{val}-young<span&&!(rd_u32(cage+c_)&FLAG_REMEMBERED))ty_barrier(vm,c_,r{val});}}")
                    };
                    Some(format!("{{uint32_t c_=r{cell}&~7u;memcpy(cage+c_+OFF_UPVAL_VALUE,&r{val},4);{barrier}}}"))
                }
                NewClosure { dst, fn_id, nuv } => {
                    let pend = cells.pending_count(pos);
                    let need = ((24u32 + u32::from(nuv) * 4u32 + 7u32) & !7u32) + pend * 16u32;
                    let room = if pend > 0 {
                        format!("vm->nursery_ptr>vm->nursery_end||{need}u>vm->nursery_end-vm->nursery_ptr||")
                    } else {
                        String::new()
                    };
                    Some(format!(
                        "if(__builtin_expect({room}!ty_new_closure(vm,cage,{fn_id}u,{nuv}u,&r{dst}),0)){{ty_cur->misses--;goto D{pc};}}"
                    ))
                }
                NewClosure1 { dst, fn_id, uv } => Some(format!(
                    "if(__builtin_expect(!ty_new_closure1(vm,cage,{fn_id}u,r{uv},&r{dst}),0)){{ty_cur->misses--;goto D{pc};}}"
                )),
                SetClosureUpval { cl: cr, idx, val } => {
                    let barrier = if plain.contains(&val) || young.contains(&cr) {
                        String::new()
                    } else {
                        format!("if(__builtin_expect(r{cr}-young>=span,0)){{if(r{val}-young<span&&!(rd_u32(cage+r{cr})&FLAG_REMEMBERED))ty_barrier(vm,r{cr},r{val});}}")
                    };
                    Some(format!("memcpy(cage+r{cr}+24u+{}u,&r{val},4);{barrier}", 4 * u32::from(idx)))
                }
                GetGlobalById { dst, atom, .. } => match name(self.view, u32::from(atom)).and_then(|g| self.consts.get(g)) {
                    Some(v) => {
                        b.globals.insert(atom);
                        Some(format!("r{dst}={v}u;"))
                    }
                    None => match self.classes.iter().position(|c| c.path[0] == atom).filter(|_| callee_only(fa, pos, dst)) {
                        Some(c) => {
                            b.classes |= 1 << c;
                            new_global = Some((dst, c));
                            if self.classes[c].path.len() == 1 {
                                new_ctor = Some((dst, c));
                            }
                            Some(format!("r{dst}=255u|2u<<8|{c}u<<10;"))
                        }
                        None => {
                            let k = self.gidx[&atom];
                            b.globals.insert(atom);
                            match name(self.view, u32::from(atom)).and_then(|g| self.gfuns.get(g)) {
                                Some(&f) if self.plain.contains(&f) && callee_only(fa, pos, dst) => {
                                    new_function = Some((dst, (k, f)));
                                    Some(format!("r{dst}=255u|3u<<8|{k}u<<10;"))
                                }
                                _ => Some(format!("{{uint32_t gc_=ty_gc[{k}];if(__builtin_expect(!gc_,0))goto D{pc};uint32_t x=rd_u32(cage+gc_+ty_go[{k}]);if(__builtin_expect(x==SV_EMPTY,0))goto D{pc};r{dst}=x;}}")),
                            }
                        }
                    },
                },
                PutGlobalById { val, atom, .. } if !self.consts.contains_key(name(self.view, u32::from(atom)).unwrap_or(b"")) => {
                    let k = *self.gidx.get(&atom)?;
                    if self.classes.iter().any(|c| c.path[0] == atom) || name(self.view, u32::from(atom)).is_some_and(|g| self.gfuns.contains_key(g)) {
                        return None;
                    }
                    b.globals.insert(atom);
                    let barrier = if plain.contains(&val) {
                        String::new()
                    } else {
                        format!("if(__builtin_expect(gc_-young>=span,0)){{if(r{val}-young<span&&!(rd_u32(cage+gc_)&FLAG_REMEMBERED))ty_barrier(vm,gc_,r{val});}}")
                    };
                    Some(format!(
                        "{{uint32_t gc_=ty_gc[{k}];if(__builtin_expect(!gc_,0))goto D{pc};memcpy(cage+gc_+ty_go[{k}],&r{val},4);{barrier}}}"
                    ))
                }
                Call0 { dst, callee } => fcall(&mut b, &st.facts, &mut st.fields, &mut call_ret, callee, None, dst, &[]),
                Call1 { dst, callee, a0 } => fcall(&mut b, &st.facts, &mut st.fields, &mut call_ret, callee, None, dst, &[a0]),
                Call2 { dst, callee, a0, a1 } => fcall(&mut b, &st.facts, &mut st.fields, &mut call_ret, callee, None, dst, &[a0, a1]),
                Call3 { dst, callee, a0, a1, a2 } => fcall(&mut b, &st.facts, &mut st.fields, &mut call_ret, callee, None, dst, &[a0, a1, a2]),
                Call { dst, base, argc } => {
                    let args: Vec<u8> = (0..argc).map(|k| base + 2 + k).collect();
                    fcall(&mut b, &st.facts, &mut st.fields, &mut call_ret, base, Some(base + 1), dst, &args)
                }
                InstanceOf { dst, lhs, rhs } => Some(match ctors.get(&rhs).copied().or_else(|| self.class_at(fa, &preds, pos, rhs)) {
                    Some(c) if self.fixed(c) => {
                        b.insts |= 1 << c;
                        b.classes |= 1 << c;
                        let reload = if self.use_ctx { format!("ctx->s[{c}]=ty_s[{c}];") } else { format!("S{c}=ty_s[{c}];") };
                        format!(
                            "{{if(__builtin_expect(!ty_iok[{c}]&&!ty_check_inst(vm,{c}),0))goto D{pc};uint32_t c_=0u;if(!((r{lhs}&7u)||!r{lhs})){{q{lhs}=ty_header(cage,r{lhs});if({}&&rd_u32(cage+r{lhs}+OFF_OBJ_PROTO)==ty_pv[{c}])c_=1u;else{{c_=ty_inst(vm,cage,r{lhs},{c});if(__builtin_expect(c_!=0u,0)){{if(c_>1u||!ty_learn(vm,r{lhs},q{lhs},{}u))goto D{pc};{reload}}}}}}}r{dst}=c_?SV_TRUE:SV_FALSE;}}",
                            self.is(lhs, c),
                            1u32 << c
                        )
                    }
                    Some(c) => {
                        b.insts |= 1 << c;
                        b.classes |= 1 << c;
                        format!("{{uint32_t c_=ty_inst(vm,cage,r{lhs},{c});if(__builtin_expect(c_>1u,0))goto D{pc};r{dst}=c_?SV_TRUE:SV_FALSE;}}")
                    }
                    None => format!("{{uint32_t c_=ty_inst_dyn(vm,cage,r{lhs},r{rhs});if(__builtin_expect(c_>1u,0))goto D{pc};r{dst}=c_?SV_TRUE:SV_FALSE;}}"),
                }),
                Construct { dst, base, argc } => {
                    if let Some(c) = ctors.get(&base).copied().or_else(|| self.class_at(fa, &preds, pos, base)) {
                        self.inits.get(&c).map(|inits| {
                            b.news |= 1 << c;
                            b.classes |= 1 << c;
                            let stores: String = inits
                                .iter()
                                .enumerate()
                                .map(|(j, src)| {
                                    let v = match *src {
                                        Src::Arg(k) if k < argc => format!("r{}", base + 2 + k),
                                        Src::Arg(_) => "SV_UNDEFINED".into(),
                                        Src::Const(v) => format!("{v}u"),
                                    };
                                    format!("{{uint32_t x={v};memcpy(cage+o+OFF_OBJ_SLOTS+{}u,&x,4);}}", 4 * j)
                                })
                                .collect();
                            let q_set = if self.fixed(c) { String::new() } else { format!("q{dst}=ty_shape(cage,o);") };
                            // @ref LLP 0004#budget-refill-and-backing-storage — refill before
                            // allocation. A declined refill must leave the old budget intact.
                            format!(
                                "{{uint32_t o;if(__builtin_expect(budget<=1u,0)){{uint32_t nb_=ibex_aot_refill_fuel(vm,budget,1u);if(nb_)budget=nb_;}}if(__builtin_expect(budget<=1u,0)||!ty_new(vm,cage,{c},{}u,&o)){{ty_cur->misses--;goto D{pc};}}budget--;{stores}r{dst}=o;{q_set}}}",
                                inits.len()
                            )
                        })
                    } else if argc <= 1 {
                        let a0 = if argc == 1 { format!("r{}", base + 2) } else { "0u".into() };
                        Some(format!(
                            "{{int ar_=ty_new_array(vm,cage,r{base},{a0},{argc}u,&r{dst});if(__builtin_expect(ar_!=1,0)){{if(ar_==2)ty_cur->misses--;goto D{pc};}}}}"
                        ))
                    } else {
                        None
                    }
                }
                GetById { dst, obj, atom, .. } => name(self.view, u32::from(atom)).and_then(|nm| {
                    if let Some(&g) = globs.get(&obj) {
                        let c = self.classes.iter().position(|c| c.path[..] == [self.classes[g].path[0], atom])?;
                        if !callee_only(fa, pos, dst) {
                            return None;
                        }
                        b.classes |= 1 << c;
                        new_ctor = Some((dst, c));
                        return Some(format!("r{dst}=255u|1u<<8|{c}u<<10;"));
                    }
                    if let Some(at) = callee_site(fa, pos, dst, obj) {
                        let m = self.receiver(&mut pre, &mut st.facts, &mut st.no_q, &mut b.classes, obj, narrow(obj, self.mask(|c| self.method(c, nm).is_some())), pc)?;
                        loaded.insert(at, atom);
                        // The call can narrow the classes, yet entry must check the method of each one here.
                        b.callees.extend(bits(m).map(|c| self.method(c, nm).unwrap()));
                        return Some(format!("r{dst}=255u|{}<<10;", self.pick(obj, m, |c| format!("{}u", self.method(c, nm).unwrap()))));
                    }
                    if let Some(&src) = st.fields.get(&(obj, nm)) {
                        copy = Some(src);
                        return Some(if dst == src { String::new() } else { format!("r{dst}=r{src};q{dst}=q{src};") });
                    }
                    let m = self.receiver(&mut pre, &mut st.facts, &mut st.no_q, &mut b.classes, obj, narrow(obj, self.mask(|c| self.slot(c, nm).is_some())), pc)?;
                    if let Some((c, k)) = self.extra(m, nm) {
                        let absent = if self.classes[c].defaults.contains(nm) { format!("x=ty_pd[{c}][{k}];") } else { format!("goto D{pc};") };
                        hot.insert((c, k));
                        let q = if st.ents.insert(obj) { load_shape(obj, c) } else { String::new() };
                        return Some(format!(
                            "{q}{{uint32_t s={},x;if(s<254u){{x=rd_u32(cage+r{obj}+OFF_OBJ_SLOTS+4u*s);IBEX_ASSERT(x!=SV_EMPTY);}}else if(s==255u){absent}else goto D{pc};r{dst}=x;}}",
                            hot_slot(obj, c, k)
                        ));
                    }
                    if bits(m).any(|c| self.slot(c, nm).unwrap() >= self.classes[c].base) {
                        return None;
                    }
                    if let Some(cp) = cert
                        && m.count_ones() == 1
                    {
                        let c = m.trailing_zeros() as usize;
                        let k = self.slot(c, nm).unwrap();
                        cert_def = Some(cp.specs[c][k]);
                        if cp.root_nf > 0 && c == cp.root_cls {
                            if matches!(cp.specs[c][k], FieldSpec::ArrOfFixed(_)) {
                                root_arr_def = Some(k);
                            }
                            return Some(format!("r{dst}=ctx->rf[{k}];"));
                        }
                    }
                    let slot = self.pick(obj, m, |c| format!("{}u", self.slot(c, nm).unwrap()));
                    if let Some(cp) = cert
                        && cp.root_nf > 0
                        && (m >> cp.root_cls & 1 == 1)
                    {
                        let rk = self.slot(cp.root_cls, nm).unwrap();
                        return Some(format!(
                            "{{uint32_t x=r{obj}==ctx->root_tv?ctx->rf[{rk}]:rd_u32(cage+r{obj}+OFF_OBJ_SLOTS+4u*{slot});IBEX_ASSERT(x!=SV_EMPTY);r{dst}=x;}}"
                        ));
                    }
                    Some(format!(
                        "{{uint32_t x=rd_u32(cage+r{obj}+OFF_OBJ_SLOTS+4u*{slot});IBEX_ASSERT(x!=SV_EMPTY);r{dst}=x;}}"
                    ))
                }),
                PutById { obj, val, atom, .. } => name(self.view, u32::from(atom)).and_then(|nm| {
                    let m = self.receiver(&mut pre, &mut st.facts, &mut st.no_q, &mut b.classes, obj, narrow(obj, self.mask(|c| self.slot(c, nm).is_some())), pc)?;
                    // The element address of an array in the root is cached for the whole run.
                    b.unproven |= cert.is_some_and(|cp| bits(m).any(|c| {
                        let sp = cp.specs[c][self.slot(c, nm).unwrap()];
                        !holds(&st, val, sp) || (cp.root_nf > 0 && c == cp.root_cls && matches!(sp, FieldSpec::ArrOfFixed(_)))
                    }));
                    let barrier = if cert.is_some() || plain.contains(&val) || young.contains(&obj) {
                        String::new()
                    } else if this.contains(&obj) {
                        format!("if(__builtin_expect(old,0)){{if(r{val}-young<span&&!(rd_u32(cage+r{obj})&FLAG_REMEMBERED))ty_barrier(vm,r{obj},r{val});}}")
                    } else {
                        format!("if(__builtin_expect(r{obj}-young>=span,0)){{if(r{val}-young<span&&!(rd_u32(cage+r{obj})&FLAG_REMEMBERED))ty_barrier(vm,r{obj},r{val});}}")
                    };
                    if let Some((c, k)) = self.extra(m, nm) {
                        hot.insert((c, k));
                        let q = if st.ents.contains(&obj) { String::new() } else { load_shape(obj, c) };
                        let reload = load_shape(obj, c);
                        st.ents.clear();
                        st.ents.insert(obj);
                        return Some(format!(
                            "{q}{{uint32_t s={};
    if(__builtin_expect(s>=254u,0)){{if(s==254u||(s=ty_add(vm,r{obj},{c},{k}))==254u)goto D{pc};{reload}}}
    memcpy(cage+r{obj}+OFF_OBJ_SLOTS+4u*s,&r{val},4);{barrier}}}",
                            hot_slot(obj, c, k)
                        ));
                    }
                    if bits(m).any(|c| self.slot(c, nm).unwrap() >= self.classes[c].base) {
                        return None;
                    }
                    if let Some(cp) = cert
                        && cp.root_nf > 0
                        && (m >> cp.root_cls & 1 == 1)
                    {
                        let rk = self.slot(cp.root_cls, nm).unwrap();
                        if m == (1u32 << cp.root_cls) {
                            return Some(format!("ctx->rf[{rk}]=r{val};"));
                        }
                        let slot = self.pick(obj, m, |c| format!("{}u", self.slot(c, nm).unwrap()));
                        return Some(format!("if(r{obj}==ctx->root_tv)ctx->rf[{rk}]=r{val};else memcpy(cage+r{obj}+OFF_OBJ_SLOTS+4u*{slot},&r{val},4);"));
                    }
                    let slot = self.pick(obj, m, |c| format!("{}u", self.slot(c, nm).unwrap()));
                    Some(format!("memcpy(cage+r{obj}+OFF_OBJ_SLOTS+4u*{slot},&r{val},4);{barrier}"))
                }),
                CallProp0 { obj, dst, atom, .. } => call(&mut pre, &mut st, &mut b, &mut call_ret, &mut cert_def, obj, atom, dst, &[]),
                CallProp1 { obj, dst, atom, a0, .. } => call(&mut pre, &mut st, &mut b, &mut call_ret, &mut cert_def, obj, atom, dst, &[a0]),
                CallProp2 { obj, dst, atom, a0, a1, .. } => call(&mut pre, &mut st, &mut b, &mut call_ret, &mut cert_def, obj, atom, dst, &[a0, a1]),
                CallThis1 { dst, this_r, a0, .. } => {
                    loaded.get(&pos).and_then(|&atom| call(&mut pre, &mut st, &mut b, &mut call_ret, &mut cert_def, this_r, atom, dst, &[a0]))
                }
                CallThis2 { dst, this_r, a0, a1, .. } => {
                    loaded.get(&pos).and_then(|&atom| call(&mut pre, &mut st, &mut b, &mut call_ret, &mut cert_def, this_r, atom, dst, &[a0, a1]))
                }
                _ => None,
            };
            // A check that classified a shape leaves the register's header word current.
            if line.is_some() {
                st.ents.extend((0..n as u8).filter(|r| pre.contains(&format!("q{r}=ty_shape(cage,r{r});y{r}="))));
            }
            let typed = line.is_some();
            let line = match line {
                Some(line) => format!("{pre}{line}"),
                None if cold[pos] => format!("goto D{pc};"),
                None => return None,
            };
            if line.contains(&format!("goto D{pc};")) {
                deopts.insert(pc);
            }
            // A batched backedge can leave at the loop header, and a call after it returned.
            b.exits.extend(back.filter(|_| batch_need.is_some()));
            if line.contains("TyRet t;") {
                b.exits.insert(pc + i.len);
            }
            let defs = op_use_def(i.op, n).1;
            let known = copy.and_then(|src| st.facts.get(&src).copied());
            let known_no_q = copy.is_some_and(|src| st.no_q.contains(&src));
            let known_smi = copy.is_some_and(|src| st.smis.contains(&src));
            let known_bool = copy.is_some_and(|src| st.bools.contains(&src));
            let known_arr = copy.and_then(|src| st.arrs.get(&src).copied());
            let known_rarr = copy.and_then(|src| st.root_arr.get(&src).copied());
            let new_ncmp = match i.op {
                Eq { dst, a, b } | Neq { dst, a, b } | StrictEq { dst, a, b } | StrictNeq { dst, a, b } => {
                    let is_eq = matches!(i.op, Eq { .. } | StrictEq { .. });
                    if st.facts.get(&b) == Some(&NULL_BIT) { Some((dst, (a, is_eq))) }
                    else if st.facts.get(&a) == Some(&NULL_BIT) { Some((dst, (b, is_eq))) }
                    else { None }
                }
                _ => None,
            };
            let new_icmp = match i.op {
                InstanceOf { dst, lhs, rhs } if typed && dst != lhs => ctors
                    .get(&rhs)
                    .copied()
                    .or_else(|| self.class_at(fa, &preds, pos, rhs))
                    .filter(|&c| self.fixed(c))
                    .map(|c| (dst, (lhs, c))),
                _ => None,
            };
            let built = match i.op {
                Construct { base, .. } if typed => ctors.get(&base).copied(),
                _ => None,
            };
            st.facts.retain(|r, _| !defs.contains(*r) || this.contains(r));
            st.no_q.retain(|r| !defs.contains(*r) || this.contains(r));
            st.fields.retain(|k, v| !defs.contains(k.0) && !defs.contains(*v));
            st.smis.retain(|r| !defs.contains(*r));
            st.bools.retain(|r| !defs.contains(*r));
            st.arrs.retain(|r, _| !defs.contains(*r));
            st.root_arr.retain(|r, _| !defs.contains(*r));
            null_cmp.retain(|k, &mut (x, _)| !defs.contains(*k) && !defs.contains(x));
            inst_cmp.retain(|k, &mut (x, _)| !defs.contains(*k) && !defs.contains(x));
            if let Some((d, v)) = new_ncmp {
                null_cmp.insert(d, v);
            }
            if let Some((d, v)) = new_icmp {
                inst_cmp.insert(d, v);
            }
            plain.retain(|r| !defs.contains(*r));
            young.retain(|r| !defs.contains(*r));
            if let Some(rm) = call_ret {
                for r in defs.iter() {
                    st.facts.insert(r, rm);
                    st.no_q.insert(r);
                }
            }
            if let Some(sp) = cert_def {
                for r in defs.iter() {
                    apply_spec(&mut st, r, sp);
                }
            }
            if let Some(rk) = root_arr_def {
                for r in defs.iter() {
                    st.root_arr.insert(r, rk);
                }
            }
            match i.op {
                LoadThis(d) if own.is_some() => { st.facts.insert(d, 1 << own.unwrap()); st.no_q.insert(d); }
                LoadNull(d) => { st.facts.insert(d, NULL_BIT); st.no_q.insert(d); }
                LoadUndef(d) => { st.facts.insert(d, UNDEF_BIT); st.no_q.insert(d); }
                _ => {}
            }
            if let Mov { dst, src } = i.op {
                if st.ents.contains(&src) {
                    st.ents.insert(dst);
                } else {
                    st.ents.remove(&dst);
                }
            } else {
                st.ents.retain(|r| !defs.contains(*r));
            }
            if matches!(
                i.op,
                CallProp0 { .. }
                    | CallProp1 { .. }
                    | CallProp2 { .. }
                    | CallThis1 { .. }
                    | CallThis2 { .. }
                    | Call0 { .. }
                    | Call1 { .. }
                    | Call2 { .. }
                    | Call3 { .. }
                    | Call { .. }
            ) {
                st.ents.clear();
            }
            let (g, k) = (copy.and_then(|src| globs.get(&src).copied()), copy.and_then(|src| ctors.get(&src).copied()));
            let fcopy = copy.and_then(|src| funs.get(&src).copied());
            let lccopy = copy.and_then(|src| lclos.get(&src).copied());
            // The same temporary can hold a method, constructor or ordinary
            // function in successive statements. Replace all three facts.
            globs.retain(|r, _| !defs.contains(*r));
            ctors.retain(|r, _| !defs.contains(*r));
            funs.retain(|r, _| !defs.contains(*r));
            globs.extend(new_global);
            ctors.extend(new_ctor);
            funs.extend(new_function);
            lclos.retain(|r, _| !defs.contains(*r));
            if let (Mov { dst, .. }, Some(f)) = (i.op, fcopy) {
                funs.insert(dst, f);
            }
            if let (Mov { dst, .. }, Some(f)) = (i.op, lccopy) {
                lclos.insert(dst, f);
            }
            if let NewClosure { dst, fn_id, .. } | NewClosure1 { dst, fn_id, .. } = i.op
                && typed
            {
                lclos.insert(dst, u32::from(fn_id));
            }
            if let Mov { dst, .. } = i.op {
                g.map(|g| globs.insert(dst, g));
                k.map(|k| ctors.insert(dst, k));
            }
            if let Construct { dst, .. } = i.op
                && typed
            {
                young.insert(dst);
                if let Some(c) = built {
                    st.facts.insert(dst, 1 << c);
                    if self.fixed(c) {
                        st.no_q.insert(dst);
                    }
                }
            }
            if let NewCell { dst, .. } | NewClosure { dst, .. } | NewClosure1 { dst, .. } = i.op
                && typed
            {
                young.insert(dst);
            }
            if let LoadZero(d) | LoadI8 { dst: d, .. } | LoadI32 { dst: d, .. } | AddI8N { dst: d, .. }
            | IncDec { dst: d, .. } | IncAndJLessN { ra: d, .. } | BitAndI8N { dst: d, .. } | ShrI8 { dst: d, .. }
            | Mul { dst: d, .. } | GetLength { dst: d, .. } | Add { dst: d, .. } | BitAnd { dst: d, .. }
            | BitOr { dst: d, .. } | BitXor { dst: d, .. } = i.op
            {
                plain.insert(d);
                if cert.is_some() { st.smis.insert(d); }
            }
            if let LoadTrue(d) | LoadFalse(d) | Eq { dst: d, .. } | Neq { dst: d, .. } | StrictEq { dst: d, .. }
            | StrictNeq { dst: d, .. } | Lt { dst: d, .. } | Le { dst: d, .. } | Gt { dst: d, .. } | Ge { dst: d, .. }
            | Not { dst: d, .. } | InstanceOf { dst: d, .. } = i.op
            {
                plain.insert(d);
                st.bools.insert(d);
            }
            if let LoadNull(d) | LoadUndef(d) = i.op {
                plain.insert(d);
            }
            if let GetGlobalById { dst, atom, .. } = i.op
                && name(self.view, u32::from(atom)).is_some_and(|g| self.consts.contains_key(g))
            {
                plain.insert(dst);
                if cert.is_some() { st.smis.insert(dst); }
            }
            if let Mov { dst, .. } | GetById { dst, .. } = i.op {
                if let Some(m) = known {
                    st.facts.insert(dst, m);
                    if known_no_q { st.no_q.insert(dst); }
                }
                if known_bool { st.bools.insert(dst); }
                if cert.is_some() {
                    if known_smi { st.smis.insert(dst); }
                    if let Some(a) = known_arr { st.arrs.insert(dst, a); }
                    if let Some(rk) = known_rarr { st.root_arr.insert(dst, rk); }
                }
            }
            match (i.op, typed) {
                (GetById { dst, obj, atom, .. }, true) if dst != obj && callee_site(fa, pos, dst, obj).is_none() => {
                    if let Some(nm) = name(self.view, u32::from(atom)) {
                        st.fields.insert((obj, nm), dst);
                    }
                }
                (PutById { obj, val, atom, .. }, true) => {
                    if let Some(nm) = name(self.view, u32::from(atom)) {
                        st.fields.retain(|k, _| k.1 != nm);
                        st.fields.insert((obj, nm), val);
                    }
                }
                _ => {}
            }
            let _ = writeln!(b.code, "    {line}");
            let strip = |f: &mut BTreeMap<u8, u32>, r: u8, bits_out: u32| {
                if let Some(m) = f.get_mut(&r) {
                    *m &= !bits_out;
                    if *m == 0 { f.remove(&r); }
                }
            };
            if let Some(target) = i.op.jump_target() {
                let mut tst = st.clone();
                match i.op {
                    JNotNullish { cond, .. } => strip(&mut tst.facts, cond, NULLISH),
                    JTrue { cond, .. } => {
                        if let Some(&(x, c)) = inst_cmp.get(&cond) {
                            tst.facts.insert(x, 1u32 << c);
                            tst.no_q.remove(&x);
                        } else if let Some(&(x, is_eq)) = null_cmp.get(&cond) {
                            if !is_eq { strip(&mut tst.facts, x, NULL_BIT); }
                        } else {
                            strip(&mut tst.facts, cond, NULLISH);
                        }
                    }
                    JFalse { cond, .. } => {
                        if let Some(&(x, is_eq)) = null_cmp.get(&cond) && is_eq {
                            strip(&mut tst.facts, x, NULL_BIT);
                        }
                    }
                    JStrictNeq { a, b: y, .. } if st.facts.get(&y) == Some(&NULL_BIT) => strip(&mut tst.facts, a, NULL_BIT),
                    JStrictNeq { a, b: y, .. } if st.facts.get(&a) == Some(&NULL_BIT) => strip(&mut tst.facts, y, NULL_BIT),
                    _ => {}
                }
                if !unseen { meet(&mut outs, target, &tst, cert.is_some()); }
            }
            match i.op {
                JNullish { cond, .. } => strip(&mut st.facts, cond, NULLISH),
                JFalse { cond, .. } => {
                    if let Some(&(x, c)) = inst_cmp.get(&cond) {
                        st.facts.insert(x, 1u32 << c);
                        st.no_q.remove(&x);
                    } else if let Some(&(x, is_eq)) = null_cmp.get(&cond) {
                        if !is_eq { strip(&mut st.facts, x, NULL_BIT); }
                    } else {
                        strip(&mut st.facts, cond, NULLISH);
                    }
                }
                JTrue { cond, .. } => {
                    if let Some(&(x, is_eq)) = null_cmp.get(&cond) && is_eq {
                        strip(&mut st.facts, x, NULL_BIT);
                    }
                }
                JStrictEq { a, b: y, .. } if st.facts.get(&y) == Some(&NULL_BIT) => strip(&mut st.facts, a, NULL_BIT),
                JStrictEq { a, b: y, .. } if st.facts.get(&a) == Some(&NULL_BIT) => strip(&mut st.facts, y, NULL_BIT),
                _ => {}
            }
            falls = !matches!(i.op, Jmp { .. } | Jmp32 { .. } | Ret(_) | RetUndef | Throw(_));
        }
        b.unproven |= falls && cert.is_some_and(|cp| cp.ret_spec[&id] != FieldSpec::Any);
        if falls && !ret_poison {
            b.ret_fact = Some(b.ret_fact.unwrap_or(0) | UNDEF_BIT);
        }
        if b.ret_fact.is_some_and(|m| (m & !NULLISH) == 0) {
            b.ret_fact = None;
        }
        b.code.push_str("    return (TyRet){SV_UNDEFINED,0u,budget,0u};\n");
        if !deopts.is_empty() {
            b.exits.extend(&deopts);
            for pc in deopts {
                let live = boxes(fa.live_in_at_pc(pc));
                let _ = writeln!(b.code, "D{pc}: {live}vm->cur_ip=vm->funcs[{id}].code+{pc}; goto D;");
            }
            b.code.push_str("D: vm->fp=fp; vm->fuel_budget_left=budget; ty_cur->misses++;\n    return (TyRet){0u,1u,budget,0u};\n");
        }
        b.code.push_str("}\n");
        let mut shapes: String = if self.use_ctx {
            String::new()
        } else {
            bits(b.classes).filter(|&c| self.fixed(c)).map(|c| format!("uint64_t S{c}=ty_s[{c}];")).collect()
        };
        for c in bits(b.classes).filter(|&c| !self.fixed(c)) {
            for i in 0..4 {
                let _ = write!(shapes, "uint64_t H{c}_{i}=ty_hs[{c}][{i}],K{c}_{i}=ty_hk[{c}][{i}];");
            }
        }
        for (c, k) in hot {
            for i in 0..4 {
                let _ = write!(shapes, "{}(uint32_t)ty_hl[{c}][{i}][{k}]<<{}{}", if i == 0 { format!("uint32_t LT{c}_{k}=") } else { String::new() }, 8 * i, if i == 3 { ";" } else { "|" });
            }
        }
        b.code = b.code.replacen("/*S*/", &shapes, 1);
        Some((b, outs))
    }
}
