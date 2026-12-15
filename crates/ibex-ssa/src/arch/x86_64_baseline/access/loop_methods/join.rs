//! @ref LLP 0032.003#2.1 — follow an assignment through a predicate and two property calls.
//! The first write is final. A miss in this continuation completes that call
//! and resumes at the predicate, before any further fuel or writes.
use super::*;
mod visit;
use crate::arch::x86_64_ring::{branch, live};
use ibex_value::SmallValue;

impl X64Emitter<'_> {
    // The setter alone and the longer path can reach the same read.
    pub(super) fn read_continuation(&mut self, result: ValId) -> Label {
        let (v, label) = *self
            .forwarded_result
            .get_or_insert_with(|| (result, self.buf.new_label()));
        debug_assert_eq!(v, result);
        label
    }

    // @ref LLP 0032.003#2.1 — only the checked object path is known
    // false. Overrides and non-object values keep the full continuation.
    pub(super) fn predicate_exit(&self, dst: ValId) -> Option<Label> {
        let block = self.hir.blocks.first()?;
        let crate::hir::Terminator::Branch {
            cond,
            else_bb,
            else_args,
            else_backedge: false,
            ..
        } = &block.term
        else {
            return None;
        };
        let mut tail = block
            .insts
            .iter()
            .rev()
            .map(|i| &self.hir.insts[i.0 as usize])
            .filter(|i| !i.dead);
        if !else_args.is_empty()
            || !self.is_val_only_used_in_term(*cond, 0)
            || tail.next()?.val != *cond
            || tail.next()?.val != dst
            || !matches!(self.hir.inst(*cond).op, HirOp::ToTruthy(v) if v == dst)
            || std::env::var_os("IBEX_JIT_NO_PREDICATE_JUMP").is_some()
        {
            return None;
        }
        Some(self.bb_labels[else_bb.0 as usize])
    }
}

pub(super) fn empty(vm: &Vm, module: u32, id: u32) -> Option<u16> {
    let m = vm.modules.get(module as usize)?;
    let meta = m.view().function_meta(id)?;
    if meta.flags != 0
        || meta.num_params != 1
        || meta.num_upvalues != 0
        || meta.code_len != 1
        || m.funcs.get(id as usize)?.aot_fn.is_some()
        || std::env::var_os("IBEX_JIT_NO_JOIN_WRITES").is_some()
    {
        return None;
    }
    let (regs, body) = verified_leaf(vm, module, id)?;
    matches!(&body[..], [inst] if inst.op == Op::RetUndef).then_some(regs)
}

enum Route<'a> {
    Boolean {
        state: u16,
        output: u16,
    },
    Integer {
        binding: i32,
        state: u16,
        predicate: u16,
        reject: Cc,
        input: u16,
        output: u16,
        target: ObjectSlot,
        forward: Option<&'a setter::Forward>,
    },
}

struct Case<'a> {
    index: usize,
    extra: Option<ObjectSlot>,
    swapped: bool,
    regs: u16,
    route: Route<'a>,
}

pub(super) struct Join<'a> {
    pub(super) regs: u16,
    results: [ValId; 4],
    cases: Vec<Case<'a>>,
    success: Label,
    finish: Option<pairs::direct::Finish>,
    parent_writes: Option<[u32; 3]>,
}

impl<'a> Case<'a> {
    fn select(i: usize, site: &Site, pred: &Site, assign: &'a Site, read: &Site) -> Option<Self> {
        let arm = site.arms[i];
        let shape = arm.first.shape;
        let test = pred.arms.iter().find(|a| a.first.shape == shape)?;
        let out = read.arms.iter().find(|a| a.first.shape == shape)?;
        let mut limit = out.limit.max(test.limit);
        let mut regs = out.regs.max(test.regs);
        let route = match arm.leaf {
            Leaf::Compare(plan)
                if matches!(test.leaf, Leaf::Field)
                    && test.first.slot == plan.output
                    && matches!(out.leaf, Leaf::Field) =>
            {
                let (_, n) = assign.empty.filter(|(s, _)| *s == shape)?;
                regs = regs.max(n);
                Route::Boolean {
                    state: plan.output,
                    output: out.first.slot,
                }
            }
            Leaf::Decision(k) => {
                let (global, field, binding) = site.decisions[k].assigned_field()?;
                let Leaf::Access(Read::Compare {
                    global: g,
                    rhs,
                    equal,
                    arms: None,
                }) = test.leaf
                else {
                    return None;
                };
                // The preceding store cannot have changed either link in
                // the path to the integer or its sibling predicate.
                let global_shape = match global {
                    Global::Inline(p) => p.shape,
                    Global::Overflow { shape, .. } => shape,
                };
                if test.first != arm.first
                    || g != global
                    || rhs.shape != field.shape
                    || rhs.slot == u16::MAX
                    || field.slot == u16::MAX
                    || [field.shape, global_shape].contains(&shape)
                {
                    return None;
                }
                let (j, set) = assign
                    .arms
                    .iter()
                    .enumerate()
                    .find(|(_, a)| a.first == arm.first)?;
                let Leaf::Access(Read::Compare {
                    global: g,
                    rhs: r,
                    equal: eq,
                    arms: Some([l, rslot]),
                }) = set.leaf
                else {
                    return None;
                };
                if g != global || r != field {
                    return None;
                }
                // The preceding assignment stored exactly the live integer on the right
                // of both selectors. The second method selects the opposite slot.
                let (input, output) = if eq { (l, rslot) } else { (rslot, l) };
                limit = limit.max(set.limit);
                regs = regs.max(set.regs);
                let forward = assign.forwarded.as_deref().filter(|f| f.arm_index == j);
                Route::Integer {
                    binding,
                    state: field.slot,
                    predicate: rhs.slot,
                    reject: if equal { Cc::Ne } else { Cc::E },
                    input,
                    output,
                    target: assign.write?,
                    forward,
                }
            }
            _ => return None,
        };
        let extra = (limit > arm.limit).then_some(ObjectSlot { shape, slot: limit });
        Some(Case {
            index: i,
            swapped: false,
            extra,
            route,
            regs,
        })
    }
}

impl<'a> Join<'a> {
    pub(super) fn chain_output(&self) -> Option<u32> {
        let f = self.finish?;
        f.repeat?;
        Some(f.field.shape)
    }

    pub(super) fn resume(&self, a: &mut X64Asm<'_>) {
        if let Some(label) = self.finish.and_then(|f| f.repeat) {
            if a.buf.chain_lookups {
                a.xor32_rr(SCR1, SCR1);
                a.mov_mr32(Gpr::Rbp, decision::ALTERNATIVE_KEY, SCR1);
            }
            a.mov_ri32(SCR1, 1);
            a.mov_mr32(Gpr::Rbp, pairs::direct::PROTOTYPE, SCR1);
            a.buf.bind(label);
        }
    }

    pub(super) fn select(e: &mut X64Emitter<'a>, site: &'a Site, obj: ValId) -> Option<Self> {
        let arg = site.argument?;
        if site.write.is_some()
            || e.hir.guarded_method_update
            || e.forwarded_result.is_some()
            || std::env::var_os("IBEX_JIT_NO_JOIN_WRITES").is_some()
        {
            return None;
        }
        // Require an empty edge and no live conversion result, including
        // recovery maps. Publish all four call results in program order.
        let h = e.hir;
        let entry = h.blocks.first()?;
        let mut it = live(h, entry);
        it.find(|i| i.val == site.result)?;
        let test = it.next()?;
        let cond = it.next()?;
        if it.next().is_some()
            || !matches!(cond.op, HirOp::ToTruthy(v) if v == test.val)
            || !e.is_val_only_used_in_term(cond.val, 0)
        {
            return None;
        }
        let (yes, _) = branch(h, entry, cond)?;
        let mut then = live(h, &h.blocks[yes]);
        let set = then.next()?;
        let out = then.next()?;
        let lookup = |ins: &crate::hir::HirInst, args: &[ValId]| {
            if !matches!(&ins.op, HirOp::CallProp { obj: r, args: a, .. } if *r == obj && a.as_slice() == args)
            {
                return None;
            }
            e.lir
                .loop_methods
                .iter()
                .find(|s| s.result == ins.val && s.epoch == site.epoch)
        };
        let pred = lookup(test, &[])?;
        let assign = lookup(set, &[arg])?;
        let read = lookup(out, &[])?;
        let (result, _) = e.opposite(assign, obj)?;
        if result != out.val {
            return None;
        }
        // Reuse the setter's proof for every child write, including
        // forwarded writes. No destination can change the final selection.
        let mut cases: Vec<_> = (0..site.arms.len())
            .filter_map(|i| Case::select(i, site, pred, assign, read))
            .collect();

        let regs = cases.iter().map(|c| c.regs).max()?;
        let finish = e
            .lir
            .direct_step
            .as_deref()
            .filter(|p| p.body.matching(assign, read))
            .and_then(|_| e.finish_step(site.result, out.val, obj, arg));
        if finish.is_some_and(|f| f.repeat.is_some())
            && let Some(p) = e.lir.direct_step.as_ref()
        {
            for c in &mut cases {
                c.swapped = p.body.both(site.arms[c.index].first.shape);
            }
        }
        Some(Self {
            regs,
            results: [site.result, test.val, set.val, out.val],
            cases,
            success: e.buf.new_label(),
            finish,
            parent_writes: None,
        })
    }

    pub(super) fn before_compare(&self, a: &mut X64Asm<'_>, arm: Arm) {
        // The comparison overwrites RDI. An integer decision keeps the
        // packed argument in RDI until after all its scratch loads.
        if self.finish.is_some() && matches!(arm.leaf, Leaf::Compare(_)) {
            a.mov_mr32(Gpr::Rbp, pairs::direct::PACKED, Rdi);
        }
    }

    pub(super) fn emit(&self, a: &mut X64Asm<'_>, index: usize, choice: Option<(u16, i32)>) {
        let Some(case) = self.cases.iter().find(|c| c.index == index) else {
            return;
        };
        #[cfg(test)]
        EMITTED.set(
            EMITTED.get()
                | match case.route {
                    Route::Boolean { .. } => 1,
                    Route::Integer { forward: None, .. } => 2,
                    Route::Integer {
                        forward: Some(_), ..
                    } => 4,
                },
        );
        let miss = a.buf.new_label();
        // The assignment already charged its comparator calls.
        // Debit four outer calls, plus a selector and optional forwarding
        // frame. On failure the ordinary commit charges the first call.
        let ticks = match case.route {
            Route::Boolean { state, output } => {
                if self.finish.is_some() {
                    a.xor32_rr(SCR1, SCR1);
                    a.mov_mr32(Gpr::Rbp, pairs::direct::INPUT, SCR1);
                }
                // Compare leaves the checked receiver in RDI.
                if let Some(extra) = case.extra {
                    extra.guard_at(a, R_CAGE, Rdi, SCR1, miss);
                }
                a.cmp32_mi_sib(R_CAGE, Rdi, offset_of(state), SmallValue::TRUE.0 as i32);
                a.jcc(Cc::Ne, miss);
                a.mov_rm32_sib(SCR3, R_CAGE, Rdi, 1, offset_of(output));
                object(a, SCR3, miss);
                4
            }
            Route::Integer {
                binding,
                state,
                predicate,
                reject,
                input,
                output,
                target,
                forward,
            } => {
                // Decision leaves the receiver in SCR2, the packed argument in
                // RDI and the guarded global member's owner in call scratch.
                if let Some(extra) = case.extra {
                    extra.guard_at(a, R_CAGE, SCR2, SCR1, miss);
                }
                // An alternative can have selected another member on
                // the same guarded owner. Swap only after checking that
                // its live integer differs from the selector constant.
                let (assigned, binding) = choice.unwrap_or((state, binding));
                #[cfg(test)]
                if choice.is_some() {
                    ALTERNATIVE.set(ALTERNATIVE.get() | if assigned == state { 1 } else { 2 });
                }
                let (input, output) = if assigned != state {
                    (output, input)
                } else {
                    (input, output)
                };
                a.mov_rm32(SCR0, Gpr::Rbp, binding);
                if predicate.max(state) > assigned {
                    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
                    a.cmp32_ri(SCR1, (i32::from(predicate.max(state)) + 1) << 16);
                    a.jcc(Cc::B, miss);
                }
                a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, offset_of(predicate));
                tagged_int(a, SCR3, miss);
                a.cmp_rm_sib(false, SCR3, R_CAGE, SCR0, offset_of(assigned));
                a.jcc(reject, miss);
                if assigned != state {
                    a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, offset_of(state));
                    tagged_int(a, SCR3, miss);
                    a.cmp_rm_sib(false, SCR3, R_CAGE, SCR0, offset_of(assigned));
                    a.jcc(Cc::E, miss);
                }
                a.mov32_rr(SCR0, SCR2);
                if let Some(f) = forward {
                    f.resolve(a, miss, self.parent_writes);
                }
                if self.parent_writes.is_some() {
                    debug_assert!(choice.is_none() && self.finish.is_some());
                    visit::set_inputs(a, target, forward)
                } else {
                    a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, offset_of(output));
                    object(a, SCR3, miss);
                    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(input));
                    object(a, SCR0, miss);
                    if self.finish.is_some() {
                        if assigned == state || case.swapped {
                            a.mov_mr32(Gpr::Rbp, pairs::direct::INPUT, SCR0);
                        } else {
                            a.xor32_rr(SCR1, SCR1);
                            a.mov_mr32(Gpr::Rbp, pairs::direct::INPUT, SCR1);
                        }
                        a.mov_mr32(Gpr::Rbp, pairs::direct::PACKED, Rdi);
                    }
                    if let Some(f) = forward {
                        a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR3);
                        f.stores(a, target, miss);
                        a.mov_rm32(SCR3, Gpr::Rbp, OFF_TMP_OUT - 8);
                        6
                    } else {
                        setter::guard_target(a, target, SCR0, miss);
                        a.mov_mr32_sib(R_CAGE, SCR0, 1, offset_of(target.slot), Rdi);
                        5
                    }
                }
            }
        };
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR0, ticks);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        a.jmp(self.success);
        a.buf.bind(miss);
        a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
    }

    // No miss, call or GC between the final writes and these SSA stores.
    pub(super) fn finish(self, e: &mut X64Emitter<'_>) {
        let [first, test, set, out] = self.results;
        e.buf.bind(self.success);
        for (result, raw) in [
            (first, VAL_ETAG_UNDEFINED),
            (test, VAL_ETAG_TRUE),
            (set, VAL_ETAG_UNDEFINED),
        ] {
            X64Asm::new(&mut e.buf).mov_ri64(SCR0, raw);
            e.store_gp(result, SCR0);
        }
        let mut a = X64Asm::new(&mut e.buf);
        a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR3);
        e.store_gp(out, SCR0);
        let target = e.read_continuation(out);
        if let Some(f) = self.finish {
            f.emit(e, target);
        } else {
            X64Asm::new(&mut e.buf).jmp(target);
        }
    }
}

#[cfg(test)]
thread_local! {
    static ALTERNATIVE: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    static EMITTED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

#[test]
fn join_writes_uses_only_completed_calls_on_a_miss() {
    let source = r#"
        var modes={active:1, off:0},hits=0;
        function Score(n){this.n=n}
        Score.above=function(a,b){return a.n>b.n};
        Score.below=function(a,b){return a.n<b.n};
        function Record(n){this.key=80;this.rank=new Score(n);this.value=0;}
        function Pair(){
            this.state=1; this.initial=new Score(1);
            this.left=new Record(2);this.right=new Record(3);
        }
        Pair.prototype.assign=function(n){this.take().value=n};
        Pair.prototype.prepare=function(n) {
            if(this.left.key==n){ this.state=modes.off; return; }
            if(Score.above(this.left.rank,this.right.rank)) {
                this.state=modes.off;
            } else {
                this.state=Score.below(this.initial,this.right.rank)?modes.active:modes.off;
            }
        };
        Pair.prototype.ready=function(){return this.state!=modes.off};
        Pair.prototype.take=function(){return this.state==modes.active?this.left:this.right};
        Pair.prototype.read=function(){return this.state==modes.active?this.right:this.left};
        Pair.prototype.adjust=function adjust(n){
            this.prepare(n);
            if(!this.ready()) return null;
            this.assign(n);
            var r=this.read();
            return r.value;
        };
        function Group(){
            this.left=new Record(2);this.right=new Record(3);
            this.state=1;this.initial=new Score(1);this.extra=new Record(4);
        }
        Group.prototype=Object.create(Pair.prototype);
        Group.parent=Pair;
        Group.prototype.assign=function(n){
            Group.parent.prototype.assign.call(this,n);
            this.extra.value=n;
        };
        function Single(){ this.left=new Record(2);this.initial=new Score(1);this.done=false; }
        Single.prototype.prepare=function(n){
            this.done=this.left.key!=n && Score.below(this.initial,this.left.rank);
        };
        Single.prototype.ready=function(){return this.done};
        Single.prototype.assign=function(n){};
        Single.prototype.read=function(){return this.left};
        Single.prototype.adjust=Pair.prototype.adjust;
        var a=new Pair(),b=new Group(),c=new Single();
        for(var i=1;i<=12;i++){a.adjust(i);b.adjust(i);c.adjust(i);}
        CHANGE
        for(var j=0;j<3;j++){
            var row=[a,b,c][j];
            try {print(row.adjust(40),row.left.value)}
            catch(e){print("throw",e)}
        }
        print(a.state,b.state,c.done,b.extra&&b.extra.value,hits);
    "#;
    EMITTED.set(0);
    let disabled = [
        "IBEX_JIT_NO_JOIN_WRITES",
        "IBEX_JIT_NO_REPEATED_METHOD",
        "IBEX_JIT_NO_FAST_COMPARE",
        "IBEX_JIT_NO_COMPARE_PATH",
        "IBEX_JIT_NO_COMPARE_ASSIGN",
        "IBEX_JIT_NO_FORWARD_SETTER",
        "IBEX_JIT_NO_OPPOSITE",
        "IBEX_JIT_NO_LOOP_METHODS",
    ]
    .into_iter()
    .find(|s| std::env::var_os(s).is_some());
    for change in [
        "",
        "modes.off=1",
        "modes={active:0,off:1};a.right.value=17",
        "modes.active={valueOf(){print('convert');return 2}}",
        "b.extra=null;",
        "b.right=null;",
        "modes.off={valueOf(){print('coerce');return 0}}",
        "a.left.key=40;c.left.key=40;",
        "b.extra=b.left;a.right=a.left;",
        "a.left.rank.n=7;b.right.rank.n=0",
        "Object.freeze(b.extra);Object.freeze(a.left)",
        "Object.defineProperty(b.extra,'value',{set(v){print('set',b.state,b.left.value,v);throw 8}})",
        "Object.defineProperty(a,'right',{get(){++hits;return b.right}})",
        "Object.defineProperty(modes,'off',{get(){print('test',a.state,b.state);throw 7}})",
        "Object.defineProperty(modes,'active',{get(){print('active');return 1}})",
        "Group.parent={prototype:{assign:function(n){print('override',this.state,n);throw 9}}}",
        "Single.prototype.assign=function(n){hits++;this.left.value=n}",
        "Pair.prototype.ready=function(){hits++;return false}",
        "Pair.prototype.read=function(){hits++;return this.left}",
        "c.left=null",
        "a.adjust(-0); print(1/a.left.value);b.adjust(2.5);print(b.extra.value)",
    ] {
        super::tests::check_source(
            &source.replace("CHANGE", change),
            "adjust",
            disabled.unwrap_or("IBEX_JIT_NO_JOIN_WRITES"),
        );
    }
    if disabled.is_none() {
        assert_eq!(EMITTED.get(), 7);
    }
}

#[test]
fn repeated_assignment_checks_live_members_and_resumes_after_commit() {
    let source = r#"
        var modes={off:0,front:1,back:2}, hits=0;
        function Score(n){this.n=n}
        Score.above=function(a,b){return a.n>b.n};
        Score.below=function(a,b){return a.n<b.n};
        function Item(key,n){this.key=key;this.rank=new Score(n);this.value=0}
        function Pair(){
            this.state=0; this.initial=new Score(1);
            this.left=new Item(11,2); this.right=new Item(22,4);
        }
        Pair.prototype.prepare=function(n){
            if (this.left.key==n)
                this.state=this.right.key!=n && Score.below(this.initial,this.right.rank)
                    ? modes.front : modes.off;
            if (this.right.key==n)
                this.state=this.left.key!=n && Score.below(this.initial,this.left.rank)
                    ? modes.back : modes.off;
            if (Score.above(this.left.rank,this.right.rank))
                this.state=Score.below(this.initial,this.left.rank)?modes.back:modes.off;
            else
                this.state=Score.below(this.initial,this.right.rank)?modes.front:modes.off;
        };
        Pair.prototype.ready=function(){return this.state!=modes.off};
        Pair.prototype.take=function(){return this.state==modes.front?this.left:this.right};
        Pair.prototype.read=function(){return this.state==modes.front?this.right:this.left};
        Pair.prototype.assign=function(n){this.take().value=n};
        Pair.prototype.adjust=function adjust(n){
            this.prepare(n);
            if(!this.ready()) return null;
            this.assign(n);
            var out=this.read();
            return out.value;
        };
        var p=new Pair(), q=new Pair(); q.extra=true; q.adjust(5);
        p.left.rank.n=6; p.prepare(22);
        for(var i=0;i<9;i++){
            p.left.rank.n=2; p.adjust(5); p.adjust(11);
            p.left.rank.n=6; p.adjust(22);
        }
        // CHANGE
        try { print(p.adjust(22),p.state,p.left.value,p.right.value) }
        catch(e){print('throw',e,p.state)}
        print(hits);
    "#;
    ALTERNATIVE.set(0);
    let disabled = [
        "IBEX_JIT_NO_REPEAT_DECISION",
        "IBEX_JIT_NO_JOIN_WRITES",
        "IBEX_JIT_NO_REPEATED_METHOD",
        "IBEX_JIT_NO_FAST_COMPARE",
        "IBEX_JIT_NO_COMPARE_PATH",
        "IBEX_JIT_NO_OPPOSITE",
    ]
    .into_iter()
    .find(|s| std::env::var_os(s).is_some());
    for change in [
        "",
        "modes.front=modes.back",
        "modes.off=modes.back",
        "modes.front={valueOf(){print(p.state);return 1}}",
        "p.left=p.right",
        "p.left.rank.n=2",
        "Object.freeze(p)",
        "Object.freeze(p.right)",
        "Object.defineProperty(modes,'front',{get(){print(p.state);throw 8}})",
        "Object.defineProperty(modes,'back',{get(){print(p.state);return ++hits}})",
        "Object.defineProperty(p.right,'value',{set(v){print(v,p.state);throw 7}})",
        "Score.above=function(){print(p.state);throw 4}",
        "Pair.prototype.assign=function(n){++hits;print(this.state,n)}",
    ] {
        super::tests::check_source(
            &source.replace("// CHANGE", change),
            "adjust",
            disabled.unwrap_or("IBEX_JIT_NO_REPEAT_DECISION"),
        );
    }
    assert_eq!(ALTERNATIVE.get(), if disabled.is_none() { 3 } else { 0 });

    // A comparator may observe the first write through a receiver
    // alias. A different destination also makes that write observable.
    let alias = source
        .replace("this.state=0;", "this.state=0; this.alias=this;")
        .replace(
            "q.extra=true;",
            "q.prepare=function(n){this.state=1}; p.state=9; p.prepare(5);",
        )
        .replace("a.n>b.n", "a.state>b.n")
        .replace("Score.above(this.left.rank", "Score.above(this.alias");
    let distinct = source
        .replace("this.state=0;", "this.state=0; this.previous=0;")
        .replace("this.state=this.", "this.previous=this.")
        .replace("print(hits)", "print(hits,p.previous)");
    for declined in [alias, distinct] {
        ALTERNATIVE.set(0);
        super::tests::check_source(
            &declined,
            "adjust",
            disabled.unwrap_or("IBEX_JIT_NO_REPEAT_DECISION"),
        );
        assert_eq!(ALTERNATIVE.get(), 0);
    }
}
