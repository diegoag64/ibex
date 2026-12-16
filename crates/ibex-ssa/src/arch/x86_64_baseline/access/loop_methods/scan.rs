//! @ref LLP 0032.003#2.1 — guarded scans of indexed method receivers.
use super::*;
mod drain;
mod step;
use crate::arch::x86_64_ring::{branch, live};
use crate::hir::{CmpOp, HirOp::*, IntBinOp, Terminator};
pub(super) use step::{Step, attach};

struct Plan {
    pop: ValId,
    epoch: u32,
    root: ObjectSlot,
    list: u16,
    data: ObjectSlot,
    predicate: Arm,
    omitted: u16,
    resume: [ValId; 3],
    exit: usize,
    selected: usize,
}

impl Plan {
    // SCR0 is a checked record offset. Return the excluded value in RDI,
    // the member in SCR2 and its packed predicate operand in SCR3.
    fn singleton(&self, a: &mut X64Asm<'_>, miss: Label, queue: Option<Gpr>, omitted: bool) {
        self.root.guard(a, miss);

        a.mov_rm32_sib(Rdi, R_CAGE, SCR0, 1, offset_of(self.omitted));
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(self.list));
        object(a, SCR0, miss);
        self.data.guard(a, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(self.data.slot));
        object(a, SCR0, miss);
        a.cmp32_mi_sib(
            R_CAGE,
            SCR0,
            0,
            i32::from(CELL_ARRAY) | ((ibex_heap::ElementsKind::PackedValues as i32) << 16),
        );
        a.jcc(Cc::Ne, miss);

        a.cmp32_mi_sib(R_CAGE, SCR0, 4, 1);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, ARR_OFF_STORAGE as i32);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, miss);
        if let Some(backing) = queue {
            // The pop happens before the scan in the program. Looking ahead
            // is valid only when it cannot change the collection we read.
            a.mov32_rr(SCR0, SCR1);
            a.add_rr(SCR0, R_CAGE);
            a.cmp_rr(SCR0, backing);
            a.jcc(Cc::E, miss);
        }
        a.cmp32_mi_sib(R_CAGE, SCR1, SVA_OFF_LEN as i32, 0);
        a.jcc(Cc::E, miss);
        if omitted {
            // Validate identity before using the earlier, independent load
            // of the excluded member as the predicate receiver.
            debug_assert!(queue.is_some());
            a.cmp_rm_sib(false, Rdi, R_CAGE, SCR1, SVA_OFF_DATA as i32);
            a.jcc(Cc::Ne, miss);
            a.mov32_rr(SCR2, Rdi);
        } else {
            a.mov_rm32_sib(SCR2, R_CAGE, SCR1, 1, SVA_OFF_DATA as i32);
        }
        object(a, SCR2, miss);
        self.predicate.first.guard_at(a, R_CAGE, SCR2, SCR1, miss);
        a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, offset_of(self.predicate.first.slot));
        tagged_int(a, SCR3, miss);
    }
}

#[derive(Clone, Copy)]
struct Outer {
    guarded: ValId,
    root: ObjectSlot,
    list: u16,
}

struct Pass {
    head: usize,
    index: ValId,
    input: ValId,
    outer: Option<Outer>,
    array: ValId,
    body: usize,
    exit: usize,
    epoch: u32,
    data: ObjectSlot,
}

// Count from zero while the current index is below the length of
// the same packed array. Both method calls are inlined in the HIR.
fn pass(h: &HirFunction, bi: usize, pop: ValId) -> Option<Pass> {
    let entry = &h.blocks[bi];
    let Terminator::Jump {
        target,
        args,
        is_backedge: false,
    } = &entry.term
    else {
        return None;
    };
    let [zero] = args[..] else { return None };
    if !matches!(h.inst(zero).op, ConstI32(0)) {
        return None;
    }
    let scan = header(h, target.0 as usize)?;
    (scan.input == pop).then_some(scan)
}

fn header(h: &HirFunction, bi: usize) -> Option<Pass> {
    let head = &h.blocks[bi];
    let [index] = head.params[..] else {
        return None;
    };
    let ins = live(h, head).collect::<Vec<_>>();
    let [prefix @ .., epoch, guard, data, array, len, size, cmp] = &ins[..] else {
        return None;
    };
    let GuardProtoEpoch { expected, .. } = epoch.op else {
        return None;
    };
    let GuardObjShape {
        val: receiver,
        shape_id: shape,
        min_inline_cap: cap,
        ..
    } = guard.op
    else {
        return None;
    };
    let (input, outer) = match prefix {
        [] => (receiver, None),
        [check, load] => {
            let GuardObjShape {
                val,
                shape_id,
                min_inline_cap,
                ..
            } = check.op
            else {
                return None;
            };
            let LoadObjSlot { obj, slot } = load.op else {
                return None;
            };
            if obj != check.val
                || load.val != receiver
                || slot >= min_inline_cap
                || h.overflow_caps.contains_key(&shape_id)
            {
                return None;
            }
            (
                val,
                Some(Outer {
                    guarded: check.val,
                    root: ObjectSlot {
                        shape: shape_id,
                        slot: min_inline_cap - 1,
                    },
                    list: slot,
                }),
            )
        }
        _ => return None,
    };
    let LoadObjSlot { obj, slot } = data.op else {
        return None;
    };
    if obj != guard.val
        || slot.checked_add(1) != Some(cap)
        || h.overflow_caps.contains_key(&shape)
        || !matches!(array.op, GuardPackedValuesArr{val,..} if val == data.val)
        || !matches!(len.op, ArrOrTaLen(val) if val == array.val)
        || !matches!(size.op, ChargeCallFuel { count: 1, .. })
        || !matches!(cmp.op,I32Cmp{op:CmpOp::Lt,a,b} if a==index && b==len.val)
    {
        return None;
    }
    let (body, exit) = branch(h, head, cmp)?;

    Some(Pass {
        head: bi,
        index,
        input,
        outer,
        array: array.val,
        body,
        exit,
        epoch: expected,
        data: ObjectSlot { shape, slot },
    })
}

impl Pass {
    fn element(&self, item: &crate::hir::HirInst, at: &crate::hir::HirInst) -> bool {
        matches!(item.op,LoadPackedValuesElem{arr,idx,..} if arr==self.array && idx==self.index)
            && matches!(at.op, ChargeCallFuel { count: 1, .. })
    }
}

fn advances(h: &HirFunction, edge: usize, index: ValId, head: usize) -> Option<()> {
    let tail = &h.blocks[edge];
    let mut it = live(h, tail);
    let inc = it.next()?;
    if !matches!(inc.op,I32Bin{op:IntBinOp::Add,a,b} if a==index && matches!(h.inst(b).op,ConstI32(1)))
        || !matches!(it.next()?.op, FuelCheck { .. })
        || it.next().is_some()
        || !matches!(&tail.term,Terminator::Jump{target,args,is_backedge:true} if target.0 as usize==head && args==&[inc.val])
    {
        return None;
    }
    Some(())
}

impl X64Emitter<'_> {
    fn scan_plan(&self, bi: usize) -> Option<Plan> {
        let h = self.hir;
        let pop = live(h, &h.blocks[bi]).last()?;
        if !matches!(&pop.op,CallProp{args,..} if args.is_empty()) {
            return None;
        }
        let first = pass(h, bi, pop.val)?;
        let outer = first.outer?;
        let b = &h.blocks[first.body];
        let ins = live(h, b).collect::<Vec<_>>();
        let [item, at, call, truth] = &ins[..] else {
            return None;
        };
        let CallProp {
            obj,
            atom,
            ref args,
            ..
        } = call.op
        else {
            return None;
        };
        if !first.element(item, at)
            || obj != item.val
            || !args.is_empty()
            || !matches!(truth.op,ToTruthy(v) if v==call.val)
        {
            return None;
        }
        let (success, _) = branch(h, b, truth)?;
        advances(h, success, first.index, first.head)?;
        let predicate = self
            .lir
            .loop_methods
            .iter()
            .find(|s| s.result == call.val && s.epoch == first.epoch && s.write.is_none())?
            .arms
            .iter()
            .find(|a| matches!(a.leaf, Leaf::Access(Read::Compare { arms: None, .. })))?;
        let exit = &h.blocks[first.exit];
        let bridge = crate::arch::x86_64_ring::forward(&mut live(h, exit), exit, &[])?;
        let bridge_block = &h.blocks[bridge];
        let mut it = live(h, bridge_block);
        let omit = it.next()?;
        let LoadObjSlot { obj, slot } = omit.op else {
            return None;
        };
        if !bridge_block.params.is_empty()
            || it.next().is_some()
            || obj != outer.guarded
            || slot > outer.root.slot
        {
            return None;
        }
        let next = pass(h, bridge, pop.val)?;
        let second = next.outer?;
        if second.root.shape != outer.root.shape
            || second.root.slot > outer.root.slot
            || next.epoch != first.epoch
            || second.list != outer.list
            || next.data != first.data
        {
            return None;
        }
        let b = &h.blocks[next.body];
        let ins = live(h, b).collect::<Vec<_>>();
        let [item, at, cmp] = &ins[..] else {
            return None;
        };
        if !next.element(item, at)
            || !matches!(cmp.op,GuardObjectEq{a,b,neq:true,..} if a==item.val && b==omit.val)
        {
            return None;
        }
        let (test, skipped) = branch(h, b, cmp)?;
        advances(h, skipped, next.index, next.head)?;
        let b = &h.blocks[test];
        let ins = live(h, b).collect::<Vec<_>>();
        let [call, truth] = &ins[..] else { return None };
        // The same lookup on the same object cannot change between
        // these two tests. No other arm may be taken along this path.
        if !matches!(&call.op,CallProp{obj,atom:key,args,..} if *key==atom && *obj==item.val && args.is_empty())
            || !matches!(truth.op,ToTruthy(v) if v==call.val)
        {
            return None;
        }
        let (selected, _) = branch(h, b, truth)?;
        let resume = [omit.val, next.index, item.val];
        // Restore the three live inputs to the selected edge. Every
        // other live value must already be present before the scans.
        let prior = &self.lir.block_live_in[first.head];
        if self.lir.block_live_in[next.exit]
            .iter()
            .any(|v| !prior.contains(v))
            || self.lir.block_live_in[selected]
                .iter()
                .any(|v| !prior.contains(v) && !resume.contains(v))
            || resume
                .iter()
                .any(|v| !self.lir.block_live_in[selected].contains(v))
        {
            return None;
        }
        Some(Plan {
            pop: pop.val,
            epoch: first.epoch,
            root: outer.root,
            list: outer.list,
            data: first.data,
            predicate: *predicate,
            omitted: slot,
            resume,
            exit: next.exit,
            selected,
        })
    }

    pub(in crate::arch) fn try_short_scan(&mut self, bi: usize) {
        if self.lir.loop_methods.is_empty()
            || self.ta_cache.reserved()
            || self.hir.has_exc_handlers
            || std::env::var_os("IBEX_JIT_NO_SHORT_SCAN").is_some()
        {
            return;
        }
        let Some(p) = self.scan_plan(bi) else { return };
        let Leaf::Access(Read::Compare {
            global, rhs, equal, ..
        }) = p.predicate.leaf
        else {
            unreachable!()
        };
        #[cfg(test)]
        EMITTED.set(true);
        let drain = drain::Drain::select(self, &p, bi);
        let miss = self.buf.new_label();
        let mut a = X64Asm::new(&mut self.buf);
        // Keep the pop and its debit on every exit. Check the epoch
        // after any effects of the call and before the first read.
        a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, p.epoch as i32);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 9);
        a.jcc(Cc::Be, miss);
        a.mov_rm64(SCR2, R_FP, FP_OFF_REGS as i32);
        guard_frames(
            &mut a,
            miss,
            1,
            i32::from(
                drain
                    .as_ref()
                    .map_or(p.predicate.regs, |d| p.predicate.regs.max(d.pop.regs)),
            ),
            SCR2,
        );
        self.load_gp(SCR0, p.pop);
        let mut a = X64Asm::new(&mut self.buf);
        forward::untag_object(&mut a, miss);
        p.singleton(&mut a, miss, None, false);
        global.load(&mut a, R_VM, R_CAGE, SCR0, SCR1, miss);
        rhs.guard(&mut a, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(rhs.slot));
        tagged_int(&mut a, SCR0, miss);
        a.cmp32_rr(SCR0, SCR3);
        a.jcc(if equal { Cc::Ne } else { Cc::E }, miss);
        // Five ticks through the first scan. When the member is
        // omitted, the second scan takes two sizes, a read and an edge.
        let accepted = a.buf.new_label();
        a.cmp32_rr(Rdi, SCR2);
        a.jcc(Cc::Ne, accepted);
        if drain.is_some() {
            a.mov32_rr(SCR3, SCR0);
        }
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR0, 9);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        if let Some(d) = drain {
            d.emit(&mut a, &p, equal);
        }
        a.jmp(self.bb_labels[p.exit]);
        a.buf.bind(accepted);
        // Only null and objects permit this comparison without
        // conversion. Retry both scans before the first effect otherwise.
        let ready = a.buf.new_label();
        a.mov_ri64(SCR3, VAL_ETAG_NULL);
        a.cmp32_ri(Rdi, ibex_value::SmallValue::NULL.0 as i32);
        a.jcc(Cc::E, ready);
        object(&mut a, Rdi, miss);
        a.mov_ri64(SCR3, VAL_PTAG_OBJECT);
        a.or_rr(SCR3, Rdi);
        a.buf.bind(ready);
        // The selected edge has only run size, read and predicate.
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR0, 8);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR2);
        a.xor32_rr(SCR1, SCR1);
        let [omit, index, item] = p.resume;
        self.store_gp(omit, SCR3);
        self.store_gp(index, SCR1);
        self.store_gp(item, SCR0);
        X64Asm::new(&mut self.buf).jmp(self.bb_labels[p.selected]);
        self.buf.bind(miss);
    }
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static READ_RUN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static DRAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BATCH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static RUN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn adjacent_scans_check_the_live_list_and_replay_after_the_pop() {
    EMITTED.set(false);
    READ_RUN.set(false);
    let source = r#"
        var mode={off:0};
        function Stack(){this.items=[]}
        Stack.prototype.add=function(v){this.items.push(v)};
        Stack.prototype.size=function(){return this.items.length};
        Stack.prototype.take=function(){return this.items.pop()};
        Stack.prototype.at=function(i){return this.items[i]};
        function Entry(n){this.state=n}
        Entry.prototype.on=function(){return this.state!=mode.off};
        function Record(a,b){this.list=new Stack();this.list.add(a);this.list.add(b);this.skip=a}
        function walk(q,out){
            while(q.size()>0){
                var r=q.take();
                for(var i=0;i<r.list.size();i++){
                    var x=r.list.at(i);
                    if(!x.on())out.add(x);
                }
                var omit=r.skip;
                for(var j=0;j<r.list.size();j++){
                    var item=r.list.at(j);
                    if(item!=omit && item.on())out.add(item);
                }
            }
        }
        var q=new Stack(),out=new Stack(),a=new Entry(1),b=new Entry(2),r=new Record(a,b);
        r.list.items.pop();
        for(var i=0;i<15;i++){
            r.skip=(i%3==0)?a:(i%3==1?b:null);
            q.add(r);
            walk(q,out);
        }
        r.skip=null;
        CHANGE
        q.add(r);
        try{walk(q,out)}catch(e){print('throw',e)}
        print(q.size(),out.size(),out.take()===a);
    "#;
    for change in [
        "",
        "r.skip=a",
        "r.skip=b",
        "r.skip={valueOf(){print(77);throw 8}}",
        "r.skip=3",
        "a.state=0",
        "a.state=1.5",
        "mode.off=1",
        "mode={off:{valueOf(){print(8);return 1}}}",
        "Entry.prototype.on=function(){print('test');return true}",
        "r.list.add(b)",
        "r.list.items.push(a,b,a,b,a,b);r.list.items[3]={on:function(){mode.off=1;print('switch');return true}}",
        "r.list.items.push(b,b,b,a,b);r.list.items[3]={on:function(){print(q.size());throw 17}}",
        "r.list.items.pop()",
        "r.list.items=[null]",
        "Object.defineProperty(r.list.items,0,{get(){print(q.size());throw 3}})",
        "Object.defineProperty(r,'skip',{get(){print(q.size());return b}})",
        "out.add=function(item){r.list.items.pop(); print(item===a,q.size())}",
        "q.take=function(){r.skip=b; print(11); return this.items.pop()}",
    ] {
        super::tests::check_source(
            &source.replace("CHANGE", change),
            "walk",
            "IBEX_JIT_NO_SHORT_SCAN",
        );
    }
    if std::env::vars_os().all(|(name, _)| !name.to_string_lossy().starts_with("IBEX_JIT_NO_")) {
        assert!(EMITTED.get());
        assert!(READ_RUN.get());
    }
}

// @ref LLP 0032.003#2.1 — keep a successful run of predicates
// in the loop header. Only the induction parameter changes on the edge.
struct Push<'a> {
    step: Option<&'a Step>,
    excluded: ValId,
    output: ValId,
    method: crate::arch::x86_64_method::Method,
}

struct Run<'a> {
    input: ValId,
    outer: Option<Outer>,
    data: ObjectSlot,
    epoch: u32,
    push: Option<Push<'a>>,
    fields: Vec<ObjectSlot>,
    global: Global,
    rhs: ObjectSlot,
    equal: bool,
    regs: u16,
}

impl<'a> X64Emitter<'a> {
    fn filter_run(&self, bi: usize) -> Option<Run<'a>> {
        use crate::lir::Loc;

        let h = self.hir;
        let pass = header(h, bi)?;
        let index = pass.index;
        if !matches!(self.lir.val_loc[index.0 as usize], Loc::GpReg(0)) {
            return None;
        }
        let rooted = |v: ValId| {
            self.lir.block_live_in[bi].contains(&v)
                && matches!(self.lir.val_loc[v.0 as usize], Loc::RootSlot(_))
        };
        if !rooted(pass.input) {
            return None;
        }
        let expected = pass.epoch;
        let body = pass.body;
        let b = &h.blocks[body];
        let mut it = live(h, b);
        let item = it.next()?;
        if !pass.element(item, it.next()?) {
            return None;
        }

        let next = it.next()?;
        let (omit, test, call, truth) = if let GuardObjectEq {
            a,
            b: excluded,
            neq: true,
            ..
        } = next.op
        {
            if a != item.val || it.next().is_some() || !rooted(excluded) {
                return None;
            }
            let (test, edge) = branch(h, b, next)?;
            let block = &h.blocks[test];
            let mut tests = live(h, block);
            let pair = (Some((excluded, edge)), block, tests.next()?, tests.next()?);
            if tests.next().is_some() {
                return None;
            }
            pair
        } else {
            let truth = it.next()?;
            if it.next().is_some() {
                return None;
            }
            (None, b, next, truth)
        };
        if !matches!(&call.op,CallProp{obj,args,..} if *obj==item.val && args.is_empty())
            || !matches!(truth.op,ToTruthy(v) if v==call.val)
        {
            return None;
        }
        // A true predicate either bypasses the rest of the body or
        // performs exactly one checked append before the same backedge.
        let (selected, rejected) = branch(h, test, truth)?;
        let push = if let Some((excluded, edge)) = omit {
            let selected = &h.blocks[selected];
            let mut it = live(h, selected);
            let add = it.next()?;
            if rejected != edge {
                return None;
            }
            advances(h, edge, index, bi)?;
            if let Some(step) = self
                .lir
                .loop_methods
                .iter()
                .filter_map(|s| s.step.as_deref())
                .find(|s| s.start == add.val)
            {
                if !rooted(step.output)
                    || step.method.epoch != expected
                    || !selected.params.is_empty()
                    || !matches!(&selected.term,Terminator::Jump{target,args,is_backedge:false} if target.0 as usize==edge && args.is_empty())
                    || !h.blocks[edge].params.is_empty()
                    || step.item != item.val
                {
                    return None;
                }
                Some(Push {
                    excluded,
                    output: step.output,
                    method: step.method,
                    step: Some(step),
                })
            } else {
                let CallProp {
                    obj: output,
                    ref args,
                    ..
                } = add.op
                else {
                    return None;
                };
                if args.as_slice() != [item.val]
                    || !rooted(output)
                    || crate::arch::x86_64_ring::forward(&mut it, selected, &[])? != edge
                    || std::env::var_os("IBEX_JIT_NO_PUSH_RUN").is_some()
                {
                    return None;
                }
                let method = *self.lir.methods.iter().find(|p| {
                    p.result == add.val && p.shape != 0 && p.epoch == expected && p.append.is_some()
                })?;
                Some(Push {
                    excluded,
                    output,
                    method,
                    step: None,
                })
            }
        } else {
            if std::env::var_os("IBEX_JIT_NO_READ_RUN").is_some() {
                return None;
            }
            advances(h, selected, index, bi)?;
            None
        };
        let site = self
            .lir
            .loop_methods
            .iter()
            .find(|s| s.result == call.val && s.epoch == expected && s.write.is_none())?;
        let mut choices = site.arms.iter().filter_map(|arm| {
            let Leaf::Access(Read::Compare {
                global,
                rhs,
                equal,
                arms: None,
            }) = arm.leaf
            else {
                return None;
            };
            (arm.first.slot == arm.limit).then_some((arm, (global, rhs, equal)))
        });
        let (first, key) = choices.next()?;
        let mut fields = vec![first.first];
        let mut regs = first.regs.max(push.as_ref().map_or(0, |p| p.method.regs));
        if let Some((other, _)) = choices.find(|(_, k)| *k == key) {
            fields.push(other.first);
            regs = regs.max(other.regs);
        }
        let (global, rhs, equal) = key;
        if let Some(step) = push.as_ref().and_then(|p| p.step) {
            if !step.stable(&pass, global, rhs) {
                return None;
            }
            regs = regs.max(step.update.regs);
        }
        Some(Run {
            input: pass.input,
            data: pass.data,
            outer: pass.outer,
            epoch: expected,
            push,
            fields,
            global,
            rhs,
            equal,
            regs,
        })
    }

    pub(in crate::arch) fn emit_filter_run(&mut self, bi: usize) {
        use Gpr::Rbx;
        if self.lir.loop_methods.is_empty()
            || self.hir.has_exc_handlers
            || self.ta_cache.reserved()
            || self.hir.blocks[bi].params.len() != 1
            || std::env::var_os("IBEX_JIT_NO_FILTER_RUN").is_some()
        {
            return;
        }
        let Some(p) = self.filter_run(bi) else { return };
        #[cfg(test)]
        if p.push.is_some() {
            RUN.set(true)
        } else {
            READ_RUN.set(true)
        }
        let update = p.push.as_ref().and_then(|p| p.step).map(|s| &s.update);
        let miss = self.buf.new_label();
        let restore = self.buf.new_label();
        let step = self.buf.new_label();
        self.load_gp(SCR0, p.input);
        let mut a = X64Asm::new(&mut self.buf);
        forward::untag_object(&mut a, miss);
        if let Some(outer) = p.outer {
            outer.root.guard(&mut a, miss);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(outer.list));
            object(&mut a, SCR0, miss);
        }
        p.data.guard(&mut a, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(p.data.slot));
        object(&mut a, SCR0, miss);
        a.cmp32_mi_sib(
            R_CAGE,
            SCR0,
            0,
            i32::from(CELL_ARRAY) | ((ibex_heap::ElementsKind::PackedValues as i32) << 16),
        );
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, 4);
        // Short lists rarely repay the setup. The signed check also
        // excludes lengths that cannot be represented by the induction.
        a.cmp32_ri(SCR2, 3);
        a.jcc(Cc::L, miss);
        a.cmp32_rr(Rbx, SCR2);
        a.jcc(Cc::Ae, miss);
        // Keep only the induction parameter live in its allocated register.
        // All tagged inputs are rooted, including the optional output.
        for reg in [R8, R9, R10, Rcx] {
            a.push(reg)
        }
        a.mov32_rr(R9, SCR2);
        a.mov_rm32_sib(R8, R_CAGE, SCR0, 1, ARR_OFF_STORAGE as i32);
        a.test32_rr(R8, R8);
        a.jcc(Cc::E, restore);
        a.cmp_rm_sib(false, R9, R_CAGE, R8, SVA_OFF_LEN as i32);
        a.jcc(Cc::A, restore);
        if let Some(push) = &p.push {
            self.load_gp(SCR0, push.excluded);
            let mut a = X64Asm::new(&mut self.buf);
            if update.is_some() {
                // A null exclusion never equals a tagged object.
                let ok = a.buf.new_label();
                a.mov_ri64(SCR1, VAL_ETAG_NULL);
                a.cmp_rr(SCR1, SCR0);
                a.jcc(Cc::E, ok);
                forward::untag_object(&mut a, restore);
                a.buf.bind(ok);
            } else {
                forward::untag_object(&mut a, restore);
            }
            a.mov32_rr(R10, SCR0);
            self.load_gp(SCR0, push.output);
            let mut a = X64Asm::new(&mut self.buf);
            push.method.guard(&mut a, restore, false);
            push.method.check_entry(&mut a, restore, 0);
        } else {
            a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, p.epoch as i32);
            a.jcc(Cc::Ne, restore);
        }
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm64(SCR2, R_FP, FP_OFF_REGS as i32);
        guard_frames(
            &mut a,
            restore,
            if update.is_some() { 3 } else { 1 },
            i32::from(p.regs),
            SCR2,
        );
        let mut checked_choice = update.map_or_else(stores::Checked::default, |u| {
            u.scan_choice(&mut a, restore, Some(OFF_TMP_OUT))
        });
        if let Some(u) = update {
            u.check_scan(&mut checked_choice, &p.fields);
        }
        p.global.load(&mut a, R_VM, R_CAGE, SCR0, SCR1, restore);
        p.rhs.guard(&mut a, restore);
        a.mov_rm32_sib(Rcx, R_CAGE, SCR0, 1, offset_of(p.rhs.slot));
        tagged_int(&mut a, Rcx, restore);
        if let Some(push) = &p.push {
            self.load_gp(SCR0, push.output);
            let mut a = X64Asm::new(&mut self.buf);
            push.method
                .append
                .unwrap()
                .guard_backing(&mut a, false, restore);
            // Neither the length nor the contents of the source may change.
            a.cmp32_rr(SCR2, R8);
            a.jcc(Cc::E, restore);

            a.add_rr(SCR2, R_CAGE);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR3, 1, 4);
            a.cmp_rm32(SCR0, SCR2, SVA_OFF_LEN as i32);
            a.jcc(Cc::Ne, restore);
        }
        // Size, element, predicate, wrapper, edge and optionally the update
        // and selector calls. The update debits its four internal calls
        // and its optional tail (at most three ticks) separately.
        let ticks = if update.is_some() {
            7
        } else if p.push.is_some() {
            5
        } else {
            4
        };
        let mut a = X64Asm::new(&mut self.buf);
        // No helper or safepoint separates a backing check from its last use.
        a.add_rr(R8, R_CAGE);
        a.mov32_rr(Rbx, Rbx);
        if let Some(u) = update
            && checked_choice.scan.is_some()
            && checked_choice.choice
            && std::env::var_os("IBEX_JIT_NO_BATCH_UPDATE").is_none()
        {
            step::batch(&mut a, u, checked_choice, p.fields[0], p.equal, restore);
            a.buf.bind(restore);
            for reg in [Rcx, R10, R9, R8] {
                a.pop(reg)
            }
            a.buf.bind(miss);
            return;
        }
        // @ref LLP 0032.003#2.1 — no update, helper or alias can observe
        // the saved lengths. Charge only the successfully advanced prefix.
        let batch = update.is_none() && filter_facts();
        let end = if batch { a.buf.new_label() } else { restore };
        if batch {
            #[cfg(test)]
            BATCH.set(true);
            // Bound five ticks by eight for appends. The starting index
            // is below a signed length, so adding at most 2^30-1 fits u32.
            let shift = if p.push.is_some() { 3 } else { 2 };
            a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            a.cmp32_ri(SCR0, 1 << shift);
            a.jcc(Cc::Be, restore);
            a.sub_ri32(SCR0, 1);
            a.shr32_imm(SCR0, shift);
            a.add32_rr(SCR0, Rbx);
            a.cmp32_rr(R9, SCR0);
            a.cmov32(Cc::A, R9, SCR0);
            if p.push.is_some() {
                a.push(SCR3);
                a.mov_rm32(Rdi, SCR2, SVA_OFF_LEN as i32);
            }
            a.push(Rbx);
        }
        a.buf.bind(step);
        if !batch {
            a.cmp32_mi(
                R_VM,
                VM_OFF_FUEL_BUDGET_LEFT as i32,
                if update.is_some() { ticks + 7 } else { ticks },
            );
            a.jcc(Cc::Be, restore);
        }
        a.mov_rm32_sib(SCR0, R8, Rbx, 4, SVA_OFF_DATA as i32);
        object(&mut a, SCR0, end);
        if p.push.is_some() {
            a.cmp32_rr(SCR0, R10);
            a.jcc(Cc::E, end);
        }
        let ready = a.buf.new_label();
        let value = if batch { SCR3 } else { Rdi };
        for (i, field) in p.fields.iter().enumerate() {
            let next = if i + 1 == p.fields.len() {
                end
            } else {
                a.buf.new_label()
            };
            checked_choice.scan.unwrap_or(*field).guard(&mut a, next);
            a.mov_rm32_sib(value, R_CAGE, SCR0, 1, offset_of(field.slot));
            if next != end {
                a.jmp(ready);
                a.buf.bind(next);
            }
        }
        a.buf.bind(ready);
        tagged_int(&mut a, value, end);
        a.cmp32_rr(value, Rcx);
        a.jcc(if p.equal { Cc::Ne } else { Cc::E }, end);
        if p.push.is_some() {
            if checked_choice.scan.is_some() {
                // Only a capacity check and register saves precede the
                // update. They preserve this tagged selector operand.
                a.mov32_rr(SCR1, Rdi);
            }
            if !batch {
                a.mov_rm32(Rdi, SCR2, SVA_OFF_LEN as i32);
            }
            a.cmp_rm32(Rdi, SCR2, 4);
            a.jcc(Cc::Ae, end);
            if let Some(u) = update {
                step::commit(&mut a, u, end, checked_choice);
            }
            // The optional record update is already visible. No further
            // guard may fail until both lengths and the index advance.
            a.mov_mr32_sib(SCR2, Rdi, 4, SVA_OFF_DATA as i32, SCR0);
            a.add_ri32(Rdi, 1);
            if !batch {
                a.mov_mr32(SCR2, SVA_OFF_LEN as i32, Rdi);
                a.mov_mr32_sib(R_CAGE, SCR3, 1, 4, Rdi);
            }
        }
        if !batch {
            a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            a.sub_ri32(SCR0, ticks);
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        }
        a.add_ri32(Rbx, 1);
        a.cmp32_rr(Rbx, R9);
        a.jcc(Cc::B, step);
        if batch {
            // A partial scan resumes with the unprocessed index in RBX.
            // Publish the exact lengths and debit even on a failed predicate.
            a.buf.bind(end);
            a.pop(SCR0);
            a.mov32_rr(SCR1, Rbx);
            a.sub32_rr(SCR1, SCR0);
            if p.push.is_some() {
                a.pop(SCR3);
                a.mov_mr32(SCR2, SVA_OFF_LEN as i32, Rdi);
                a.mov_mr32_sib(R_CAGE, SCR3, 1, 4, Rdi);
                a.lea_sib(SCR1, SCR1, SCR1, 4, 0);
            } else {
                a.shl32_imm(SCR1, 2);
            }
            a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            a.sub32_rr(SCR0, SCR1);
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        }
        a.buf.bind(restore);
        for reg in [Rcx, R10, R9, R8] {
            a.pop(reg)
        }
        a.buf.bind(miss);
    }
}

#[test]
fn filtered_appends_resume_with_the_committed_prefix() {
    RUN.set(false);
    BATCH.set(false);
    let source = r#"
        var mode={off:0};
        function Item(v){this.state=v}
        Item.prototype.active=function(){return this.state!=mode.off};
        function Task(v){this.tag=42;this.state=v}
        Task.prototype.active=Item.prototype.active;
        function Bag(a){this.a=a}
        Bag.prototype.len=function(){return this.a.length};
        Bag.prototype.at=function(i){return this.a[i]};
        Bag.prototype.add=function(v){this.a.push(v)};
        function walk(source,out){
            var omit=source.skip, items=source.items;
            for(var i=0;i<items.len();i++){
                var v=items.at(i);
                if(v!=omit && v.active())out.add(v);
            }
        }
        var a=new Item(1),b=new Task(2),c=new Item(0),list=new Bag([a,b,b,a,b,a,c,b]);
        var src={skip:c,items:list},out=new Bag([a,b]);
        for(var j=0;j<12;j++){out.a.length=0;walk(src,out)}
        out.a.length=0;
        CHANGE
        try{walk(src,out)}catch(e){print("throw",e)}
        print(out.a.length,out.a[0]===a,out.a[1]===b,out.a[3]===a,out.a[out.a.length-1]===b);
    "#;
    for change in [
        "",
        "out.a.push(b);list.a[4]={active:function(){print(out.a.length,out.a[4]===a);throw 13}}",
        "list.a[5]={active:function(){print(out.a.length);out.a.length=0;return true}}",
        "list.a=[a,b,a,b,a,b,a,b,a,b,a,b,a,b,a,b,c]",
        "list.a[3]={active:function(){print(out.a.length);mode.off=2;return true}}",
        "list.a[3]={active:function(){Bag.prototype.add=function(){throw 5};return true}}",
        "list.a[3]={active:function(){list.a.length=2;return false}}",
        "Object.defineProperty(list.a[3]=new Item(2),'state',{get(){print(out.a.length);throw 7}})",
        "Object.defineProperty(list.a,3,{get(){print(out.a.length);throw 9}})",
        "delete list.a[3]",
        "Object.freeze(out.a)",
        "src.skip=1",
        "src.skip=null",
        "Task.prototype.active=function(){throw 3}",
        "Bag.prototype.at=function(i){if(i===3)throw 11;return this.a[i]}",
        "Bag.prototype.add=function(v){print('changed',this.a.length);this.a.push(v,v)}",
        "out.a.push=function(){print('push')}",
        "mode={off:{valueOf(){print(out.a.length);return 1}}}",
        // The last predicate stops further appends. If the two backings
        // alias, length must remain live throughout this scan.
        "list.a[3]={active:function(){mode.off=1;b.state=1;return false}};out.a=list.a",
    ] {
        super::tests::check_source(
            &source.replace("CHANGE", change),
            "walk",
            "IBEX_JIT_NO_FILTER_RUN",
        );
    }
    if std::env::vars_os().all(|(name, _)| !name.to_string_lossy().starts_with("IBEX_JIT_NO_")) {
        assert!(RUN.get());
        assert!(BATCH.get());
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static BATCH_UPDATES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
