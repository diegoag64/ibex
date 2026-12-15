//! @ref LLP 0032.002#2.4 — retain a normalized result through a checked property branch.
use super::*;
use crate::{
    hir::{InlineSlots, NumBinOp, Terminator},
    lir::Loc,
};

#[derive(Clone, Copy, Debug)]
pub(super) struct Branch {
    predicate: ValId,
    owner: ObjectSlot,
    flag: ObjectSlot,
    operand: ValId,
    members: InlineSlots,
    shape: u32,
    receiver: ValId,
    block: usize,
    end: usize,
    charge: ValId,
    pub(super) method: (u16, u32),
}

pub(super) fn select(s: &Sample<'_>, h: &HirFunction, result: ValId) -> Option<Branch> {
    if std::env::var_os("IBEX_JIT_NO_UNIT_BRANCH").is_some() {
        return None;
    }
    let id = h.inst(result).id;
    let (b, i) = h
        .blocks
        .iter()
        .find_map(|b| b.insts.iter().position(|v| *v == id).map(|p| (b, p)))?;
    let Terminator::Branch {
        cond,
        then_bb,
        ref then_args,
        then_backedge: false,
        ..
    } = b.term
    else {
        return None;
    };
    let to = &h.blocks[then_bb.0 as usize];
    if to.id.0 <= b.id.0
        || !then_args.is_empty()
        || !to.params.is_empty()
        || to.preds.as_slice() != [b.id]
    {
        return None;
    }
    // A chain of ordinary data reads ends at the tested property.
    let live = |id: &InstId| Some(&h.insts[id.0 as usize]).filter(|i| !i.dead);
    let mut before = b.insts[i + 1..].iter().filter_map(live);
    let mut path = |prev: Option<ValId>| {
        let g = before.next()?;
        let r = before.next()?;
        let HirOp::GuardObjShape {
            val,
            shape_id: shape,
            min_inline_cap,
            ..
        } = g.op
        else {
            return None;
        };
        let HirOp::LoadObjSlot { obj, slot } = r.op else {
            return None;
        };
        (prev.is_none_or(|v| val == v)
            && obj == g.val
            && shape != 0
            && min_inline_cap <= slot.checked_add(1)?
            && !h.overflow_caps.contains_key(&shape))
        .then_some((val, ObjectSlot { shape, slot }, r.val))
    };
    let (predicate, owner, mid) = path(None)?;
    let (_, flag, x) = path(Some(mid))?;
    let test = before.next()?;
    if test.val != cond
        || !matches!(test.op, HirOp::ToTruthy(v) if v == x)
        || before.next().is_some()
    {
        return None;
    }
    let mut iter = to.insts.iter().filter_map(live);
    let lookup = iter.next()?;
    let arg = iter.next()?;
    let HirOp::GetById { obj, atom, .. } = lookup.op else {
        return None;
    };
    let HirOp::LoadObjSlotPoly {
        obj: operand,
        slots: members,
        ..
    } = arg.op
    else {
        return None;
    };
    let HirOp::GuardClosureFn { val, fn_id, .. } = iter.next()?.op else {
        return None;
    };
    if obj != result
        || val != lookup.val
        || members.entries().is_empty()
        || members
            .entries()
            .iter()
            .any(|&(sh, _)| h.overflow_caps.contains_key(&sh))
    {
        return None;
    }
    // A real own property, accessor or indirect holder disqualifies
    // this look-up. The slot is checked again on the live prototype.
    let m = s.method(atom, 1)?;
    if fn_id != m.id {
        return None;
    }
    let receiver = iter.next()?;
    let HirOp::GuardObjShape {
        val,
        shape_id,
        min_inline_cap,
        ..
    } = receiver.op
    else {
        return None;
    };
    if val != result
        || shape_id != s.shape
        || min_inline_cap > 3
        || h.overflow_caps.contains_key(&shape_id)
    {
        return None;
    }
    // The local arithmetic may use the six field loads in any order.
    // No calls, stores, conversions or unproved inputs can enter it.
    let mut other = None;
    let mut numbers = Vec::new();
    let mut seen = [0u8; 2];
    let mut hidden = vec![lookup.val, arg.val, receiver.val];
    let charge = loop {
        let inst = iter.next()?;
        match inst.op {
            HirOp::GuardObjShape {
                val,
                shape_id,
                min_inline_cap,
                ..
            } if val == arg.val
                && other.is_none()
                && shape_id != 0
                && min_inline_cap <= 3
                && !h.overflow_caps.contains_key(&shape_id) =>
            {
                other = Some((inst.val, shape_id));
                hidden.push(inst.val);
            }
            HirOp::LoadObjSlotF64 { obj, slot, .. } if slot < 3 => {
                let side = if obj == receiver.val {
                    0
                } else if obj == other?.0 {
                    1
                } else {
                    return None;
                };
                seen[side] |= 1 << slot;
                numbers.push(inst.val);
            }
            HirOp::F64Bin {
                op: NumBinOp::Add | NumBinOp::Sub | NumBinOp::Mul | NumBinOp::Div,
                a,
                b,
            } if numbers.contains(&a) && numbers.contains(&b) => numbers.push(inst.val),
            HirOp::ChargeCallFuel { count: 1, .. } => break inst,
            _ => return None,
        }
        if numbers.len() > 32 {
            return None;
        }
    };
    let end = to.insts.iter().position(|v| *v == charge.id)?;
    let body: Vec<_> = to.insts[..=end].iter().filter_map(live).collect();
    if seen != [7, 7] || !project::private(h, &body, &hidden) {
        return None;
    }
    Some(Branch {
        predicate,
        owner,
        flag,
        operand,
        members,
        shape: other?.1,
        receiver: receiver.val,
        block: then_bb.0 as usize,
        end,
        charge: charge.val,
        method: (m.slot, m.id),
    })
}
impl Branch {
    pub(super) fn allowed(self, e: &X64Emitter<'_>, result: ValId) -> bool {
        let h = e.hir;
        let b = &h.blocks[h.blocks[self.block].preds[0].0 as usize];
        let live = &e.lir.block_live_in[self.block];
        // Only values already live in roots at publication can feed the
        // new edge. No skipped predicate read can reach a later snapshot.
        [self.predicate, self.operand, result]
            .into_iter()
            .all(|v| matches!(e.lir.val_loc[v.0 as usize], Loc::RootSlot(_)))
            && matches!(
                h.inst(self.predicate).op,
                HirOp::LoadThis | HirOp::EntryReg(_)
            )
            && matches!(
                h.inst(self.operand).op,
                HirOp::LoadThis | HirOp::EntryReg(_)
            )
            && !b
                .insts
                .iter()
                .skip_while(|id| **id != h.inst(result).id)
                .skip(1)
                .any(|id| live.contains(&h.insts[id.0 as usize].val))
    }

    pub(super) fn emit(
        self,
        e: &mut X64Emitter<'_>,
        fields: [[Xmm; 3]; 2],
        miss: Label,
    ) -> Result<(), String> {
        // The record is already published and charged. All failures go to
        // its original successor, including a false predicate or low fuel.
        e.load_record_object(self.predicate, miss);
        let mut a = X64Asm::new(&mut e.buf);
        Global::Inline(self.owner).load_from(&mut a, R_CAGE, SCR0, SCR1, miss);
        self.flag.guard(&mut a, miss);
        a.cmp32_mi_sib(
            R_CAGE,
            SCR0,
            offset_of(self.flag.slot),
            SmallValue::TRUE.0 as i32,
        );
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 1);
        a.jcc(Cc::Be, miss);
        e.load_record_object(self.operand, miss);
        let mut a = X64Asm::new(&mut e.buf);
        let ready = a.buf.new_label();
        let members = self.members.entries();
        for (i, &(shape, slot)) in members.iter().enumerate() {
            let last = i + 1 == members.len();
            let next = if last { miss } else { a.buf.new_label() };
            ObjectSlot { shape, slot }.guard(&mut a, next);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(slot));
            if !last {
                a.jmp(ready);
                a.buf.bind(next);
            }
        }
        a.buf.bind(ready);
        object(&mut a, SCR0, miss);
        ObjectSlot {
            shape: self.shape,
            slot: 2,
        }
        .guard(&mut a, miss);
        a.mov32_rr(SCR2, SCR0);
        for (i, field) in fields[1].into_iter().enumerate() {
            arithmetic::number(&mut a, SCR2, i as u16, field, miss);
        }
        // Every possible miss precedes the first allocated write. Use
        // the ordinary arithmetic emitter and its original live locations.
        let h = e.hir;
        for id in &h.blocks[self.block].insts[..self.end] {
            let ins = &h.insts[id.0 as usize];
            if ins.dead {
                continue;
            }
            match ins.op {
                HirOp::LoadObjSlotF64 { obj, slot, .. } => e.store_fp(
                    ins.val,
                    fields[usize::from(obj != self.receiver)][slot as usize],
                ),
                HirOp::F64Bin { .. } => e.emit_inst(ins)?,
                _ => {}
            }
        }
        let mut a = X64Asm::new(&mut e.buf);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        #[cfg(test)]
        EMITTED.set(true);
        let target = a.buf.new_label();
        e.unit_resume = Some((self.charge, target));
        a.jmp(target);
        Ok(())
    }
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
#[test]
fn guarded_consumer_preserves_identity_and_replays_only_uncommitted_reads() {
    let source = r#"
        function Triple(){this.set.apply(this,arguments)}
        function set(x,y,z){this.x=x||0;this.y=y||0;this.z=z||0}
        function delta(a,b){return new Triple(a.x-b.x,a.y-b.y,a.z-b.z)}
        Triple.prototype={set:set}; var ops={delta:delta};
        Triple.prototype.length3=function(){
            return Math.sqrt(this.x*this.x + this.y*this.y + this.z*this.z)
        };
        Triple.prototype.unit=function(){
            let n=this.length3();
            return new Triple(this.x/n,this.y/n,this.z/n)
        };
        Triple.prototype.inner=function(v){
            return TERM+this.y*v.y+this.z*v.z
        };
        function evaluate(p,a,b){
            let value=0;
            for(let j=0;j<3;j++) value+=j*j;
            let t=ops.delta(a,b).unit();
            if(this.options.active){
                let z=t.inner(p.axis);
                if(KEEP)value=z
            }
            this.last=t;
            return value;
        }
        let a=new Triple(4,7,9), b=new Triple(1,2,3);
        let y=new Triple(5,2,7);
        let p={axis:y}, q={extra:1,axis:y}, hits=0;
        let host={options:{active:true},last:null,evaluate:evaluate};
        let expected=0, prev=null;
        for(let i=0;i<8;i++) expected=ops.delta(a,b).unit().inner(y);
        for(let i=0;i<13;i++){
            if(host.evaluate(i&1?p:q,a,b)!==expected)throw 1;
            if(prev===host.last||host.last.x!==3/Math.sqrt(70))throw 2;
            if(host.last.y!==5/Math.sqrt(70)||host.last.z!==6/Math.sqrt(70))throw 14;
            prev=host.last;
        }
        y.x=-0;
        if(host.evaluate(p,a,b)!==AT_NEG_ZERO)throw 12;
        y.x=0;
        if(host.evaluate(p,a,b)!==AT_POS_ZERO)throw 13;
        y.x=Infinity;
        if(host.evaluate(q,a,b)!==AT_INFINITY)throw 10;
        y.x=NaN;
        if(host.evaluate(q,a,b)!==5)throw 11;
        y.x=5;
        host.options.active=false;
        if(host.evaluate(q,a,b)!==5||prev===host.last)throw 3;
        host.evaluate(p,b,a);
        let reverse=host.last;
        if(reverse.x!==-3/Math.sqrt(70)||reverse.y!==-5/Math.sqrt(70)
            ||reverse.z!==-6/Math.sqrt(70))throw 15;
        host.evaluate(q,a,a);
        if(host.last===reverse||1/host.last.x!==Infinity
            ||1/host.last.y!==Infinity||1/host.last.z!==Infinity)throw 16;
        host.options.active=true;
        Object.defineProperty(p,'axis',{get(){++hits;return y}});
        if(host.evaluate(p,a,b)!==expected||hits!==1)throw 4;
        Triple.prototype.inner=function(v){++hits;return 3};
        if(host.evaluate(q,a,b)!==3||hits!==2)throw 5;
        let saved=host.last;
        Object.defineProperty(host.options,'active',{get(){++hits;throw 9}});
        try{ host.evaluate(q,a,b); throw 7 }catch(e){if(e!==9||host.last!==saved)throw 8}
        globalThis.count=hits;
        globalThis.result=1;
    "#;
    let tail = "host.last.y*2+host.last.z*7";
    // Test signed zeros immediately after warmup. The sum hides the
    // product's sign, so also divide and keep both infinities through KEEP.
    for (term, keep, infinity, negative_zero, positive_zero) in [
        ("this.x*v.x", "z>0", "Infinity", tail, tail),
        ("this.x/v.x", "z===z", tail, "-Infinity", "Infinity"),
    ] {
        EMITTED.set(false);
        let source = source
            .replace("TERM", term)
            .replace("KEEP", keep)
            .replace("AT_INFINITY", infinity)
            .replace("AT_NEG_ZERO", negative_zero)
            .replace("AT_POS_ZERO", positive_zero);
        crate::arch::x86_64_vm_stubs::tests::check_stepped(
            &source,
            true,
            3.,
            1.,
            Some("evaluate"),
            |_| {},
        );
        if std::env::var_os("IBEX_GC_STRESS").is_none()
            && std::env::vars_os().all(|(k, _)| !k.to_string_lossy().starts_with("IBEX_JIT_NO_"))
        {
            assert!(EMITTED.get(), "missing guarded consumer for {term}");
        }
    }
}
