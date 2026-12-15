//! @ref LLP 0032.003#2.1 — consecutive affine updates with shared coefficients.
use super::*;

#[derive(Clone, Debug)]
pub(super) struct Affine {
    selector: i32,
    src: i32,
    factor: i32,
    bias: i32,
    dst: i32,
    field: i32,
}

impl Affine {
    // The full arm has already proved each access. Check that the selected
    // path contains exactly one comparison and a single y = x*k + c store.
    pub(super) fn select(h: &HirFunction, plan: &Candidate, written: u32) -> Option<Self> {
        let head = &h.blocks[0];
        let mut it = live(h, head);
        let this = it.next()?;
        let recv = it.next()?;
        let GuardObjShape {
            val,
            shape_id,
            min_inline_cap: cap,
            ..
        } = recv.op
        else {
            return None;
        };
        if !matches!(this.op, LoadThis) || val != this.val || shape_id == written {
            return None;
        }
        let offset = |slot: u16| OBJ_OFF_SLOTS as i32 + i32::from(slot) * 4;
        let direct = |i: &HirInst| {
            let LoadObjSlot { obj, slot } = i.op else {
                return None;
            };
            (obj == recv.val && slot < cap).then(|| offset(slot))
        };
        let mode = it.next()?;
        let selector = direct(mode)?;
        if !matches!(it.next()?.op, LoadGlobal)
            || !it.by_ref().take(plan.ids.len()).map(|i| i.val).eq(plan.ids)
        {
            return None;
        }
        let check = it.next()?;
        let cmp = it.next()?;
        if check.val != plan.compared
            || !matches!(check.op, GuardNum { val, .. } if val == mode.val)
            || !matches!(cmp.op, F64Cmp { op: CmpOp::Eq, a, b } if (a, b) == (check.val, plan.ids[3]))
            || it.next().is_some()
            || std::env::var_os("IBEX_JIT_NO_AFFINE_RUN").is_some()
        {
            return None;
        }
        let body = &h.blocks[branch(h, head, cmp)?.0];
        let mut it = live(h, body);
        let dest = it.next()?;
        let dst = direct(dest)?;
        // Every numeric record must admit the same field access as the
        // destination. Its full header will guard each new source.
        let mut layout = None;
        let mut operand = |it: &mut dyn Iterator<Item = &HirInst>| {
            let from = it.next()?;
            let src = direct(from)?;
            let guard = it.next()?;
            let read = it.next()?;
            let GuardObjShape {
                val,
                shape_id,
                min_inline_cap,
                ..
            } = guard.op
            else {
                return None;
            };
            let LoadObjSlotF64 { obj, slot, .. } = read.op else {
                return None;
            };
            if val != from.val
                || shape_id != written
                || obj != guard.val
                || slot >= min_inline_cap
                || *layout.get_or_insert((min_inline_cap, slot)) != (min_inline_cap, slot)
            {
                return None;
            }
            Some((src, read.val))
        };
        let (src, x) = operand(&mut it)?;
        let (factor, k) = operand(&mut it)?;
        let product = it.next()?;
        let (bias, c) = operand(&mut it)?;
        let sum = it.next()?;
        let boxed = it.next()?;
        let guard = it.next()?;
        let store = it.next()?;
        let (cap, field) = layout?;
        if !matches!(product.op, F64Bin { op: NumBinOp::Mul, a, b } if (a, b) == (x, k))
            || !matches!(sum.op, F64Bin { op: NumBinOp::Add, a, b } if (a, b) == (product.val, c))
            || !matches!(boxed.op, BoxF64(v) if v == sum.val)
            || !matches!(guard.op, GuardObjShape { val, shape_id, min_inline_cap, .. }
                if val == dest.val && shape_id == written && min_inline_cap == cap)
            || !matches!(store.op, StoreObjSlot { obj, slot, val, .. }
                if obj == guard.val && slot == field && val == boxed.val)
        {
            return None;
        }
        let end = &h.blocks[forward(&mut it, body, &[])?];
        let mut it = live(h, end);
        let ret = it.next()?;
        if !matches!(ret.op, ConstTagged(VAL_ETAG_UNDEFINED))
            || it.next().is_some()
            || !matches!(end.term, Terminator::Return(v) if v == ret.val)
        {
            return None;
        }
        Some(Self {
            selector,
            src,
            factor,
            bias,
            dst,
            field: offset(field),
        })
    }

    pub(super) fn emit(&self, a: &mut X64Asm<'_>, cost: i32) {
        // Avoid repeated failed probes on alternating methods or unrelated
        // coefficients. The low 32 bits of R9 hold the length. The high bit
        // suppresses further probes in this scan unless one more row commits.
        let skip = a.buf.new_label();
        a.test_rr(R9, R9);
        a.jcc(Cc::L, skip);
        let paired =
            self.factor + 4 == self.bias && std::env::var_os("IBEX_JIT_NO_AFFINE_TAG").is_none();
        if paired {
            a.cmp32_mi(R_CAGE, 0, 0);
            a.jcc(Cc::Ne, skip);
        }
        a.mov_ri64(SCR1, 1 << 63);
        a.or_rr(R9, SCR1);
        let advance = a.buf.new_label();
        let stop = a.buf.new_label();
        // SCR3 and SCR2 still name the checked receiver and destination.
        // No helper or safepoint while the VM registers are borrowed.
        for r in [Rbx, R12, R13, R15] {
            a.push(r);
        }
        a.mov_rm64_sib(R12, R_CAGE, SCR3, 1, 0);
        a.mov_rm64_sib(R13, R_CAGE, SCR2, 1, 0);
        a.mov_rm32_sib(Rbx, R_CAGE, SCR3, 1, self.factor);
        a.mov_rm32_sib(R15, R_CAGE, SCR3, 1, self.bias);
        // Read after the first store in case it changed a coefficient.
        // The store itself can only have written another packed integer.
        a.mov_rm32_sib(SCR2, R_CAGE, Rbx, 1, self.field);
        a.sar32_imm(SCR2, 3);
        if paired {
            // Keep the factor offset in the low word for the alias check.
            a.mov_rm64_sib(Rbx, R_CAGE, SCR3, 1, self.factor);
        }
        a.mov_rm32_sib(SCR3, R_CAGE, R15, 1, self.field);
        a.buf.bind(advance);
        a.add_ri32(Rdi, 1);
        a.cmp32_rr(Rdi, R9);
        a.jcc(Cc::Ae, stop);
        a.cmp32_ri(Rcx, cost);
        a.jcc(Cc::Be, stop);
        a.mov_rm32_sib(SCR0, R8, Rdi, 4, 0);
        check_link(a, SCR0, paired, stop);
        a.cmp_rm_sib(true, R12, R_CAGE, SCR0, 0);
        a.jcc(Cc::Ne, stop);
        a.cmp_rm_sib(false, R10, R_CAGE, SCR0, self.selector);
        a.jcc(Cc::Ne, stop);
        a.cmp_rm_sib(paired, Rbx, R_CAGE, SCR0, self.factor);
        a.jcc(Cc::Ne, stop);
        if !paired {
            a.cmp_rm_sib(false, R15, R_CAGE, SCR0, self.bias);
            a.jcc(Cc::Ne, stop);
        }
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, self.src);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, self.dst);
        check_link(a, SCR0, paired, stop);
        check_link(a, SCR1, paired, stop);
        for r in [SCR0, SCR1] {
            a.cmp_rm_sib(true, R13, R_CAGE, r, 0);
            a.jcc(Cc::Ne, stop);
        }
        for r in [Rbx, R15] {
            a.cmp32_rr(SCR0, r);
            a.jcc(Cc::E, stop);
        }
        // Keep the product scaled but untagged. Adding the packed bias
        // restores its tag. Reject zero products to preserve negative zero.
        a.mov_rm32_sib(SCR1, R_CAGE, SCR1, 1, self.field);
        a.sub_ri32(SCR1, SV_TAG_SMI as i32);
        a.test32_ri(SCR1, SV_TAG_MASK);
        a.jcc(Cc::Ne, stop);
        a.imul32_rr(SCR1, SCR2);
        a.jcc(Cc::O, stop);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, stop);
        a.add32_rr(SCR1, SCR3);
        a.jcc(Cc::O, stop);
        a.mov_mr32_sib(R_CAGE, SCR0, 1, self.field, SCR1);
        a.sub_ri32(Rcx, cost);
        a.mov32_rr(R9, R9);
        a.jmp(advance);
        a.buf.bind(stop);
        // The common continuation advances from the last committed element.
        a.sub_ri32(Rdi, 1);
        for r in [R15, R13, R12, Rbx] {
            a.pop(r);
        }
        a.buf.bind(skip);
    }
}

#[test]
fn shared_coefficients_are_rechecked_after_aliases_misses_and_pauses() {
    use super::super::tests::{SOURCE, run_source};
    let prefix = SOURCE.split_once("var x=").unwrap().0;
    let tail = r#"
        var next=new Row(z,w), other=new Row(x,w);
        plan.bag.a=[first,second,next,other];
        plan.run(); print(y.n,z.n,w.n);
        first.b=k; second.b=z; plan.run(); print(k.n,z.n);
        first.b=k; second.b=c; plan.run(); print(k.n,c.n,z.n,w.n);
        first.b=y; second.b=z; second.k={n:-3}; plan.run(); print(y.n,z.n,w.n);
        second.k=k; second.c={n:17}; plan.run(); print(y.n,z.n,w.n);
        second.c=c; second.a=null;
        try { plan.run(); } catch(e) { print(e.name,y.n,z.n); }
        second.a=y; second.mode=0; plan.run(); print(y.n,z.n,w.n);
        plan.bag.a=[first,second,next];
        second.mode=1; next.a=next.b; plan.run(); print(w.n);
        next.a={n:-268435456}; plan.run(); print(w.n);
        k.n=1; next.a.n=268435455; plan.run(); print(w.n);
        next.a.n=0; k.n=-5; c.n=-0; plan.run(); print(Object.is(w.n,-0));
        c.n=2; next.a.n={valueOf(){print("read");return 8;}}; plan.run();
        next.a=x; next.b=Object.freeze({n:1});
        try { plan.run(); } catch(e) { print(e.name); } print(z.n);
        next.b=w;
        Object.defineProperty(second,"k",{get(){print("get");return k;}});
        plan.run(); print(z.n,w.n);
        Row.prototype.move=function(){print("replaced");};
        plan.run();
    "#;
    for order in ["link,first", "first,link"] {
        let source = prefix.to_owned()
            + &r#"
            function Row(a,b) { this.a=a;this.b=b;this.mode=1;this.k=k;this.c=c; }
            Row.prototype.move = function() {
                if(this.mode==modes.active)this.b.n=this.a.n*this.k.n+this.c.n;
                else this.a.n=(this.b.n-this.c.n)/this.k.n;
            };
            var x={n:3},y={n:4},z={n:1},w={n:7},k={n:2},c={n:1};
            var link=new Link(x,y), first=new Row(y,z),second=new Row(z,w);
            var plan=new Walker([ORDER,first,second]);
            for(var i=0;i<32;i++){link.move();first.move();}
            for(var i=0;i<20;i++)plan.run();
            first.a=x; first.b=y; second.a=y; second.b=z;
        "#
            .replace("ORDER", order);
        for step in [7, 13, 23, 35, u64::MAX] {
            let check = |jit| run_source(&source, tail, step, jit, true, "IBEX_JIT_NO_AFFINE_RUN");
            assert_eq!(check(true), check(false), "{order}, step={step}");
        }
    }
}
