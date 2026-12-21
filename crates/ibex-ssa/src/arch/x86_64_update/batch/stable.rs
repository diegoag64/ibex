//! @ref LLP 0032.003#2.1 — prove that repeated stores leave every packed field unchanged.
use super::*;

pub(crate) fn candidate(view: &ibex_bc::ModuleView<'_>, id: u32) -> bool {
    let Some(meta) = view.function_meta(id) else {
        return false;
    };
    meta.exc_count == 0
        && meta.code_len <= 160
        && meta.num_ics >= 2
        && view.function_code(&meta).and_then(|code| decode_all(code).ok()).is_some_and(|body| {
            body.windows(3).any(|p| {
                matches!((p[0].op, p[1].op, p[2].op),
                        (PutById { .. }, CallProp0 { .. }, IncAndJLessN { target, .. }) if target == p[0].pc)
            })
        })
        && std::env::var_os("IBEX_JIT_NO_STABLE_SCAN").is_none()
}

pub(super) fn select(vm: &Vm, h: &HirFunction, l: &LirFunction, header: usize) -> Option<Caller> {
    let b = &h.blocks[header];
    let Terminator::Branch { cond, then_bb, then_args, then_backedge: true, else_backedge: false, .. } = &b.term
    else {
        return None;
    };
    if then_bb.0 as usize != header {
        return None;
    }
    let mut it = live(h, b);
    let guard = it.next()?;
    let HirOp::GuardObjShape { val: first, shape_id: written, min_inline_cap, .. } = guard.op else {
        return None;
    };
    let HirOp::StoreObjSlot { obj, slot, val: last, .. } = it.next()?.op else {
        return None;
    };
    let HirOp::CallProp { obj: plan, ic, atom, ref args, .. } = it.next()?.op else {
        return None;
    };
    let step = it.next()?;
    let HirOp::I32Bin { op: IntBinOp::Add, a: index, b: one } = step.op else {
        return None;
    };
    let cmp = it.next()?;
    let HirOp::I32Cmp { op: CmpOp::Lt, a, b: bound } = cmp.op else {
        return None;
    };
    let HirOp::ConstI32(limit) = h.inst(bound).op else {
        return None;
    };
    if guard.val != obj
        || slot >= min_inline_cap
        || !args.is_empty()
        || it.next().is_some()
        || a != step.val
        || cmp.val != *cond
        || !matches!(h.inst(one).op, HirOp::ConstI32(1))
        || !(3..=1024).contains(&limit)
        || !matches!(l.val_loc[index.0 as usize], Loc::GpReg(_) | Loc::IntStack(_))
        || !matches!(h.inst(last).op, HirOp::EntryReg(_))
        || h.overflow_caps.contains_key(&written)
        || !vm.shapes.is_valid_id(written)
        || vm.shapes.is_dict(written)
        || !can_write(vm, written)
        || std::env::var_os("IBEX_JIT_NO_STABLE_SCAN").is_some()
    {
        return None;
    }
    let live_in = &l.block_live_in[header];
    if [first, last, plan]
        .iter()
        .any(|v| !live_in.contains(v) || !matches!(l.val_loc[v.0 as usize], Loc::RootSlot(_)))
        || live(h, b).any(|i| live_in.contains(&i.val))
    {
        return None;
    }
    // Only the induction parameter may affect any subsequent instruction,
    // branch or snapshot. Check the final edge separately at emission.
    let (uses, terms) = h.value_use_counts();
    if !b.params.contains(&index)
        || !b.params.iter().zip(then_args).all(|(&v, &src)| {
            if v == index {
                return src == step.val;
            }
            uses[v.0 as usize] == 0
                && terms[v.0 as usize] == 0
                && !h.deopts.iter().any(|d| d.reg_map.iter().any(|&(_, w)| w == v))
        })
    {
        return None;
    }
    Some(Caller { header, index, limit: limit - 1, first, last, plan, written, slot, ic, atom, stable: true })
}

#[cfg(test)]
thread_local! {
    static EMITTED_EXIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// Every value needed after the call, including by recovery, must already
// be available before the loop body ran. In particular neither induction
// value nor any result of the skipped final iteration can escape.
pub(super) fn finish(h: &HirFunction, l: &LirFunction, header: usize) -> Option<usize> {
    let b = &h.blocks[header];
    let Terminator::Branch { else_bb, else_args, .. } = &b.term else {
        return None;
    };
    let exit = else_bb.0 as usize;
    if !else_args.is_empty()
        || l.block_live_in[exit]
            .iter()
            .any(|v| !l.block_live_in[header].contains(v) || b.params.contains(v))
        || std::env::var_os("IBEX_JIT_NO_STABLE_EXIT").is_some()
    {
        return None;
    }
    #[cfg(test)]
    EMITTED_EXIT.set(true);
    Some(exit)
}

impl Sample<'_> {
    pub(in crate::arch) fn affine(&self, body: Body, slot: u16) -> Option<(Method, Selector, u16, [u16; 2])> {
        let &[
            LoadThis(me),
            GetById { dst: l, obj, atom: test, .. },
            GetGlobalById { dst: g, atom: global, .. },
            GetById { dst: r, obj: base, atom: flag, .. },
            Eq { dst, a, b },
            JFalse { cond, target },
            ..,
            RetUndef,
        ] = body.ops.as_slice()
        else {
            return None;
        };
        if body.ops.len() != 28
            || [l, g, r, dst].contains(&me)
            || [g, r].contains(&l)
            || obj != me
            || base != g
            || a != l
            || b != r
            || cond != dst
            || target != body.code[17].pc
            || !matches!(body.ops[16], Jmp { target } if target == body.code[27].pc)
        {
            return None;
        }
        // Check register lifetimes as well as def-use pairs. The destination
        // must survive both arithmetic operations, and each left operand
        // must survive the two loads of its right operand.
        let arm = |ops: &[DecodedOp], forward: bool| {
            let &[
                GetById { dst: to, obj: d, atom: out, .. },
                GetById { dst: x, obj: s, atom: input, .. },
                GetById { dst: n, obj: p, atom: read, .. },
                GetById { dst: k, obj: t, atom: factor, .. },
                GetById { dst: m, obj: q, atom: second, .. },
                first,
                GetById { dst: c, obj: u, atom: bias, .. },
                GetById { dst: z, obj: h, atom: third, .. },
                last,
                PutById { obj: dest, val, atom: write, .. },
            ] = ops
            else {
                return None;
            };
            let (prod, v, w, sum, y, j) = match (forward, first, last) {
                (true, Mul { dst, a, b }, Add { dst: e, a: f, b: g })
                | (false, Sub { dst, a, b }, Div { dst: e, a: f, b: g }) => (dst, a, b, e, f, g),
                _ => return None,
            };
            if [to, x, n, k, m, prod].contains(&me)
                || [x, n, k, m, prod, c, z, sum].contains(&to)
                || [k, m].contains(&n)
                || [c, z].contains(&prod)
                || [d, s, t, u] != [me; 4]
                || (x, k, c, n, m, prod, z, to, sum) != (p, q, h, v, w, y, j, dest, val)
                || [second, third, write] != [read; 3]
                || self.field(self.written, read)? != slot
            {
                return None;
            }
            Some((out, input, factor, bias, read))
        };
        let (out, input, factor, bias, read) = arm(&body.ops[6..16], true)?;
        if arm(&body.ops[17..27], false)? != (input, out, bias, factor, read) {
            return None;
        }
        let (binding, value) = self.read(self.vm.state.global_obj, global)?;
        let (flag, _) = self.read(value.as_ptr().filter(|_| value.is_object())?, flag)?;
        let shape = body.method.recv;
        Some((
            body.method,
            Selector { path: [binding, flag], test: self.field(shape, test)?, selected: self.field(shape, input)? },
            self.field(shape, out)?,
            [self.field(shape, factor)?, self.field(shape, bias)?],
        ))
    }
}

impl Repeat {
    fn number(&self, a: &mut X64Asm<'_>, miss: Label, field: u16) {
        a.mov_rm32_sib(SCR0, R_CAGE, Rcx, 1, offset(field));
        self.writable(a, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset(self.slot));
        check_number(a, miss);
    }

    // @ref LLP 0032.003#2.1 — only the numeric selector guard and
    // the caller's no-op comparison used R10 and SINK. Save the two
    // adjacent identities together. A changed coefficient must replace
    // its cached value before any row validation.
    pub(super) fn cache_coefficients(
        &self,
        a: &mut X64Asm<'_>,
        retry: Label,
        factor: u16,
        bias: u16,
    ) {
        debug_assert_eq!(factor.checked_add(1), Some(bias));
        a.mov_rm64_sib(R10, R_CAGE, Rcx, 1, offset(factor));
        self.number(a, retry, factor);
        a.sar32_imm(SCR0, 3);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::Le, retry);
        a.mov32_rr(SCR2, SCR0);
        self.number(a, retry, bias);
        a.mov_mr32(Rbp, SINK, SCR0);
    }

    pub(super) fn check_equation(&self, a: &mut X64Asm<'_>, retry: Label, factor: u16) {
        a.mov_rm32_sib(SCR0, R_CAGE, Rcx, 1, offset(self.selector.test));
        check_number(a, retry);
        a.cmp_rm_sib(true, R10, R_CAGE, Rcx, offset(factor));
        a.jcc(Cc::Ne, retry);
        a.mov_rm32_sib(SCR0, R_CAGE, Rcx, 1, offset(self.selector.selected));
        a.mov_rm32_sib(Rcx, R_CAGE, Rcx, 1, offset(self.output));
        same_header(a, R15, retry);
        a.mov_rm32_sib(Rbx, R_CAGE, SCR0, 1, offset(self.slot));
        a.mov32_rr(SCR0, Rcx);
        same_header(a, R15, retry);
        a.sub_ri32(Rbx, SV_TAG_SMI as i32);
        a.test32_ri(Rbx, SV_TAG_MASK);
        a.jcc(Cc::Ne, retry);
        a.imul32_rr(Rbx, SCR2);
        a.jcc(Cc::O, retry);
        a.mov_rm32(SCR1, Rbp, SINK);
        a.add32_rr(Rbx, SCR1);
        a.jcc(Cc::O, retry);
        a.cmp_rm_sib(false, Rbx, R_CAGE, Rcx, offset(self.slot));
        a.jcc(Cc::Ne, retry);
    }

    pub(super) fn unchanged(&self, a: &mut X64Asm<'_>, miss: Label, [factor, bias]: [u16; 2]) {
        // A numeric comparison is pure. Either arm preserves both endpoints
        // if y = x*k+b holds exactly with positive integer k. This also makes
        // the reverse division exact and rules out a negative zero result.
        a.mov_rm32_sib(SCR0, R_CAGE, Rcx, 1, offset(self.selector.test));
        check_number(a, miss);
        self.number(a, miss, self.selector.selected);
        a.mov32_rr(Rbx, SCR0);
        a.sub_ri32(Rbx, SV_TAG_SMI as i32);
        self.number(a, miss, factor);
        a.sar32_imm(SCR0, 3);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::Le, miss);
        a.imul32_rr(Rbx, SCR0);
        a.jcc(Cc::O, miss);
        self.number(a, miss, bias);
        a.add32_rr(Rbx, SCR0);
        a.jcc(Cc::O, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, Rcx, 1, offset(self.output));
        self.writable(a, miss);
        a.cmp_rm_sib(false, Rbx, R_CAGE, SCR0, offset(self.slot));
        a.jcc(Cc::Ne, miss);
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::{SOURCE, run_source};

    const WARM: &str = r#"
        function Op(x,y,k,b){this.mode=1;this.x=x;this.y=y;this.k=k;this.b=b;}
        Op.prototype.move=function(){
            if(this.mode==modes.active){
                this.y.n=this.x.n*this.k.n+this.b.n;
            }else{
                this.x.n=(this.y.n-this.b.n)/this.k.n;
            }
        };
        function settle(v,val,p){
            for(var i=0;i<8;i++){v.n=val;p.run();}
            return v.n;
        }
        var x={n:8},y={n:-1},z={n:10},k={n:2},b={n:3};
        var op=new Op(x,y,k,b),next=new Op(y,z,k,b);
        var plan=new Walker([new Nil(),op,next]);
        for(var i=0;i<8;i++) plan.run();
        for(var i=0;i<8;i++) settle(k,2,plan);
        print(x.n,y.n,z.n);
        var arg=2;
    "#;

    fn check(change: &str, step: u64, overflow: bool) {
        let prefix = SOURCE.split_once("var x={").unwrap().0;
        let tail = format!("{WARM}{change}try{{print(settle(k,arg,plan))}}catch(e){{print(e.name)}}print(x.n,y.n,z.n,k.n,b.n,1/x.n,1/y.n);");
        let run = |jit| run_source(prefix, &tail, step, jit, overflow, "IBEX_JIT_NO_STABLE_SCAN");
        assert_eq!(run(true), run(false), "{change} step {step}");
    }

    #[test]
    fn stable_final_edge_preserves_fuel_and_recovery() {
        super::EMITTED_EXIT.set(false);
        for step in [44, 45, 154, 174, 175, 176, 177, 101, u64::MAX] {
            check("op.mode=0;z.n=25;", step, true);
            check("arg=3;x.n=4;", step, false);
        }
        if std::env::var_os("IBEX_JIT_NO_STABLE_SCAN").is_none()
            && std::env::var_os("IBEX_JIT_NO_STABLE_EXIT").is_none()
        {
            assert!(super::EMITTED_EXIT.get());
        }
    }

#[test]
    fn final_exit_declines_a_value_used_only_by_recovery() {
        use crate::hir::{DeoptState, HirFunction, HirOp, Terminator, ValueType};
        use crate::lir::allocate_registers;

        let mut h = HirFunction::new(0, 1, 0);
        let entry = h.new_block(0);
        let header = h.new_block(1);
        let exit = h.new_block(2);
        let ty = ValueType::i32_range(0, 8);
        let init = h.emit(entry, 0, ty, HirOp::ConstI32(0));
        let index = h.add_block_param(header, ty);
        let next = h.emit(header, 1, ty, HirOp::ConstI32(1));
        let cond = h.emit(header, 1, ValueType::UNBOXED_BOOL, HirOp::ConstBool(false));
        h.blocks[0].term = Terminator::Jump { target: header, args: vec![init], is_backedge: false };
        h.blocks[1].term = Terminator::Branch {
            cond,
            then_bb: header,
            then_args: vec![next],
            else_bb: exit,
            else_args: vec![],
            then_backedge: true,
            else_backedge: false,
        };
        for saved in [index, next] {
            let deopt = h.add_deopt(DeoptState { bc_pc: 2, reg_map: vec![(0, saved)] });
            h.blocks[2].term = Terminator::Deopt { deopt };
            h.recompute_preds();
            let l = allocate_registers(&h, true);
            assert!(l.block_live_in[2].contains(&saved));
            assert_eq!(super::finish(&h, &l, 1), None);
        }
    }

    #[test]
    fn coefficient_changes_recheck_aliases_and_the_leading_inverse() {
        super::super::rewrite::EMITTED.set(false);
        let prefix = SOURCE.split_once("var x={").unwrap().0;
        for change in [
            "arg=3;",
            "op.mode=0;arg=3;f.n=29;",
            "op.mode=0;arg=3;f.n=-268435456;",
            "op.mode=0;print(settle(b,10,plan));",
            "print(settle(b,20,plan));",
            "op.mode=0;arg=3;f.n=3;",
            "op.mode=0;arg=3;",
            "op.mode=0;arg=3;f.n=30;",
            "op.mode=0;arg=0;",
            "op.mode=0;arg=-1;f.n=3;",
            "op.mode=0;arg=3;next.y=e;",
            "arg=3;next.x=k;",
            "arg=3;next.y=k;",
            "arg=3;next.k=b;",
            "arg=3;op.b=k;next.b=k;",
            "arg=3;next.x.n=268435455;",
            "arg=3;Object.freeze(d);",
            "op.mode=0;arg=3;next.mode=0;",
            "arg=3;Object.defineProperty(d,'n',{set(v){print('write',v,c.n);throw 4}});",
        ] {
            let tail = format!(
                r#"{WARM}
                var c={{n:5}},d={{n:30}},e={{n:6}},f={{n:36}};
                next=new Op(c,d,k,b); op=new Op(e,f,k,b);
                plan.bag.a=[new Nil(),op,next];
                {change}
                try{{print(settle(k,arg,plan))}}catch(e){{print(e)}}
                print(c.n,d.n,e.n,f.n,k.n,b.n,1/e.n);
            "#
            );
            for step in [177, u64::MAX] {
                let run =
                    |jit| run_source(prefix, &tail, step, jit, true, "IBEX_JIT_NO_STABLE_SCAN");
                assert_eq!(run(true), run(false), "{change} step {step}");
            }
        }
        if ["STABLE_SCAN", "BATCH_REUSE", "AFFINE_BATCH"]
            .iter()
            .all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none())
        {
            assert!(super::super::rewrite::EMITTED.get());
        }
    }

    #[test]
    fn stable_with_both_directions_across_refills() {
        for step in [u64::MAX, 1, 44, 45, 46, 101, 151, 177] {
            check("op.mode=0;z.n=0;", step, false);
            check("arg=5;next.mode=0;z.n=198;", step, true);
        }
    }

    #[test]
    fn misses_before_any_change() {
        for change in [
            "arg=-1;op.mode=0;y.n=b.n;",
            "arg=0;next.mode=0;",
            "arg=-0;",
            "arg=2;x.n=268435455;b.n=-268435455;",
            "next.y=k;",
            "next.b=z;",
            "next.k={n:3};",
            "next.b={n:-7};next.mode=0;",
            "next.x=null;",
            "next.y=Object.freeze({n:7});",
            "next.k={n:2};next.b={n:3};",
            "next.b={n:{valueOf(){print(111);return 1}}};",
            "next.x={n:-268435456};",
            "next.x={n:-0};next.mode=0;",
            "next.mode={valueOf(){print('coerce');return 1}};",
            "Object.defineProperty(z,'n',{get(){return 41},set(v){print('write',v,y.n)}});",
            "Object.defineProperty(plan.bag.a,2,{get(){print('get');return next}});",
            "Object.freeze(z);arg=4;",
            "Op.prototype.move=function(){print(this.mode)};",
            "Walker.prototype.get=function(){print('item');return op};",
            "modes.active=0;z.n=12;",
        ] {
            check(change, u64::MAX, true);
            check(change, 113, false);
        }
    }
}
