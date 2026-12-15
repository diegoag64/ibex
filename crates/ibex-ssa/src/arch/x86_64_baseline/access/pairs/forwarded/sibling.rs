//! @ref LLP 0032.002#2.4 — continue a discarded construction into a second constructor.
use super::*;
use crate::{hir::InlineSlots, lir::Loc};

struct Pair {
    site: Site,
    wrapper: Wrapper,
    field: ObjectSlot,
    slots: InlineSlots,
    obj: ValId,
    second: ValId,
}

fn select(e: &X64Emitter<'_>, parent: Site, target: usize) -> Option<Pair> {
    let h = e.hir;
    let Kind::Forwarded(Plan {
        inputs: Inputs::Child(child),
        ..
    }) = parent.kind
    else {
        return None;
    };
    if e.saved_factory != Some(parent.result)
        || e.wrap_pair.is_some()
        || e.lir.predicate.is_some()
        || std::env::var_os("IBEX_JIT_NO_SIBLING_PAIR").is_some()
    {
        return None;
    }
    let b = &h.blocks[target];
    let [pred] = b.preds[..] else { return None };
    if pred.0 as usize + 1 != target {
        return None;
    }
    let n = child.path.iter().flatten().count().checked_sub(1)?;
    let region: Vec<_> = b
        .insts
        .iter()
        .take(16)
        .map(|id| &h.insts[id.0 as usize])
        .filter(|i| !i.dead)
        .take(2 * n + 5)
        .collect();
    let (global, mut body) = region.split_first()?;
    if !matches!(global.op, HirOp::LoadGlobal) {
        return None;
    }
    let mut owner = global.val;
    for field in child.path.into_iter().flatten().take(n) {
        owner = norm::step(h, &mut body, owner, field)?;
    }
    let [guard, read, arg, ctor] = body else {
        return None;
    };
    let HirOp::GuardObjShape {
        shape_id: shape, ..
    } = guard.op
    else {
        return None;
    };
    let HirOp::LoadObjSlot { slot, .. } = read.op else {
        return None;
    };
    let field = ObjectSlot { shape, slot };
    if shape == 0 || norm::step(h, &mut body, owner, Global::Inline(field))? != read.val {
        return None;
    }
    let HirOp::LoadObjSlotPoly { obj, slots, .. } = arg.op else {
        return None;
    };
    let HirOp::Construct {
        callee, ref args, ..
    } = ctor.op
    else {
        return None;
    };
    let [first, second] = args[..] else {
        return None;
    };
    let site = *e.lir.pairs.iter().find(|p| p.result == ctor.val)?;
    let Kind::Forwarded(Plan {
        inputs: Inputs::Direct,
        wrapper,
    }) = site.kind
    else {
        return None;
    };
    let hidden: Vec<_> = region[..region.len() - 1].iter().map(|i| i.val).collect();
    if parent.module != site.module
        || parent.regs < site.regs
        || !wrapper.compact
        || first != arg.val
        || callee != read.val
        || slots.entries().is_empty()
        || slots
            .entries()
            .iter()
            .any(|(s, _)| h.overflow_caps.contains_key(s))
        || [obj, second].into_iter().any(|v| {
            !e.lir.block_live_in[target].contains(&v)
                || !matches!(e.lir.val_loc[v.0 as usize], Loc::RootSlot(_))
        })
        || !project::private(h, &region, &hidden)
    {
        return None;
    }
    Some(Pair {
        site,
        wrapper,
        field,
        slots,
        obj,
        second,
    })
}

// The true edge already holds the namespace shared by the first constructor
// and its child. A miss continues at that edge with exactly their charge.
pub(super) fn emit(e: &mut X64Emitter<'_>, parent: Site, target: usize, miss: Label) -> Option<()> {
    let Pair {
        site,
        wrapper,
        field,
        slots,
        obj,
        second,
    } = select(e, parent, target)?;
    #[cfg(test)]
    EMITTED.set(true);
    let done = e.buf.new_label();
    e.wrap_pair = Some((site.result, done));
    let mut a = X64Asm::new(&mut e.buf);
    a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 2);
    a.jcc(Cc::Be, miss);
    a.mov_rm32(SCR0, Gpr::Rbp, SAVED_OWNER);
    if let Some(cap) = e.hir.overflow_caps.get(&field.shape) {
        a.movzx_rm16_sib(SCR1, R_CAGE, SCR0, 1, 2);
        a.cmp32_ri(SCR1, *cap as i32);
        a.jcc(Cc::Ne, miss);
    }
    Global::Inline(field).load_from(&mut a, R_CAGE, SCR0, SCR1, miss);
    wrapper.raw(&mut a, site.layout.id, Some(parent), miss);
    wrapper.guard_after(&mut a, site.module, site.layout, 2, Some(parent), miss);
    e.load_record_object(obj, miss);
    let mut a = X64Asm::new(&mut e.buf);
    arg_field(&mut a, slots, miss);
    a.mov32_rr(SCR2, SCR0);
    e.load_record_object(second, miss);
    let mut a = X64Asm::new(&mut e.buf);
    object(&mut a, SCR0, miss);
    // The full 128-byte nursery preflight is still intact.
    a.shl_imm(SCR0, 32);
    a.or_rr(SCR2, SCR0);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.shl_imm(Rdi, 32);
    a.mov_ri32(SCR0, i32::from(CELL_OBJECT) | (4 << 16));
    a.or_rr(Rdi, SCR0);
    a.mov_mr64_sib(R_CAGE, SCR1, 1, 0, Rdi);
    a.mov_mr64_sib(R_CAGE, SCR1, 1, 8, SCR3);
    a.mov_mr64_sib(R_CAGE, SCR1, 1, 16, SCR2);
    a.mov_ri64(SCR0, u64::from(SV_EMPTY_BITS) * 0x100000001);
    a.mov_mr64_sib(R_CAGE, SCR1, 1, 24, SCR0);
    a.lea(SCR0, SCR1, 32);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR0);
    a.debit_record(2);
    a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR1);
    a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
    a.jmp(done);
    Some(())
}

fn arg_field(a: &mut X64Asm<'_>, slots: InlineSlots, miss: Label) {
    let ready = a.buf.new_label();
    let members = slots.entries();
    for (i, &(shape, slot)) in members.iter().enumerate() {
        let last = i + 1 == members.len();
        let next = if last { miss } else { a.buf.new_label() };
        ObjectSlot { shape, slot }.guard(a, next);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(slot));
        if !last {
            a.jmp(ready);
            a.buf.bind(next);
        }
    }
    a.buf.bind(ready);
    object(a, SCR0, miss);
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static AFTER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn sibling_pair_keeps_both_charges_and_observes_replacements() {
    let source = r#"
        function Item(){this.init.apply(this,arguments)}
        Item.prototype.init=function(x,y,z){this.x=x;this.y=y;this.z=z};
        function Holder(){this.init.apply(this,arguments)}
        Holder.prototype.init=function(){this.item=new M.N.Item(0,0,0)};
        function Pair(){this.init.apply(this,arguments)}
        Pair.prototype.init=function(x,y){this.x=x;this.y=y};
        var M={N:{Item:Item,Holder:Holder,Pair:Pair}};
        function choose(flag,left,right){
            let out, sum=0;
            for(let i=0;i<2;i++){
                sum+=i*i+1;
                out=new M.N.Holder();
                if(flag.active) out=new M.N.Pair(left.key,right);
            }
            return sum===3?out:null;
        }
        let flag={active:true}, x={}, y={}, a={key:x}, b={extra:1,key:x};
        let hits=0, prev=null;
        for(let i=0;i<7;i++){new M.N.Holder();new Pair(x,y)}
        for(let i=0;i<12;i++){
            let got=choose(flag,i&1?a:b,y);
            if(got===prev||got.x!==x||got.y!==y)throw 1;
            prev=got;
        }
        flag.active=false;
        if(choose(flag,a,y).item.z!==0)throw 2;
        flag.active=true;
        function Swap(x,y){++hits;this.x=y;this.y=x}
        M.N.Pair=Swap;
        if(choose(flag,a,y).x!==y||hits!==2)throw 3;
        M.N.Pair=Pair;
        Object.defineProperty(b,'key',{get(){++hits;M.N.Pair=Swap;return x}});
        if(choose(flag,b,y).x!==y||hits!==5)throw 4;
        if(choose(flag,a,y).x!==y||hits!==7)throw 5;
        Object.defineProperty(a,'key',{get(){++hits;throw 6}});
        try { choose(flag,a,y); throw 7 } catch(err){if(err!==6||hits!==8)throw 8}
        globalThis.count=hits;
        globalThis.result=1;
    "#;
    EMITTED.set(false);
    crate::arch::x86_64_vm_stubs::tests::check_stepped(
        source,
        true,
        8.,
        1.,
        Some("choose"),
        |_| {},
    );
    if std::env::var_os("IBEX_GC_STRESS").is_none()
        && std::env::vars_os().all(|(k, _)| !k.to_string_lossy().starts_with("IBEX_JIT_NO_"))
    {
        assert!(EMITTED.get());
    }
}

#[test]
fn sibling_pair_with_composite_before_join() {
    let source = r#"
        function Item(){this.init.apply(this,arguments)}
        Item.prototype={init:null,sub:null,scale:null,combine:null};
        Item.prototype.init=function(x,y,z){this.x=x;this.y=y;this.z=z};
        function Holder(){this.init.apply(this,arguments)}
        Holder.prototype.init=function(){this.item=new M.N.Item(0,0,0)};
        var M={N:{Item:Item,Holder:Holder}};
        Item.prototype.sub=function(a,b){
            let v=new M.N.Item(0,0,0);
            v.x=a.x-b.x;v.y=a.y-b.y;v.z=a.z-b.z;
            return v;
        };
        Item.prototype.scale=function(a,t){
            let v=new M.N.Item(0,0,0);
            v.x=a.x*t;v.y=a.y*t;v.z=a.z*t;
            return v;
        };
        Item.prototype.combine=function(a,b,s){
            return M.N.Item.prototype.sub(M.N.Item.prototype.scale(a,1-s),M.N.Item.prototype.scale(b,s));
        };
        function choose(flag,a,b,s){
            let p=a;
            if(flag) p=M.N.Item.prototype.combine(a,b,s);
            let out=new M.N.Holder();
            let z=0; for(let i=0;i<2;++i) z+=i; return p.x*z+out.item.z;
        }
        let a=new Item(1,2,4),b=new Item(3,5,7),hits=0;
        for(let i=0;i<7;++i){Item.prototype.combine(a,b,0.31);new M.N.Holder()}
        if(choose(false,a,b,0.31)!==1)throw 2;
        for(let i=0;i<12;++i) if(Math.abs(choose(true,a,b,0.31)-(0.69-3*0.31))>1e-8) throw 1;
        if(choose(false,a,b,0.31)!==1)throw 2;
        function Other(){++hits;this.x=0;this.y=0;this.z=77}
        Item.prototype.combine=function(a){M.N.Item=Other;return a};
        if(choose(true,a,b,0.31)!==78||hits!==1)throw 3;
        if(choose(false,a,b,0.31)!==78||hits!==2)throw 4;
        globalThis.count=hits;
        globalThis.result=1;
    "#;
    AFTER.set(false);
    crate::arch::x86_64_vm_stubs::tests::check_stepped(
        source,
        true,
        2.,
        1.,
        Some("choose"),
        |_| {},
    );
    if std::env::var_os("IBEX_GC_STRESS").is_none()
        && std::env::vars_os().all(|(k, _)| !k.to_string_lossy().starts_with("IBEX_JIT_NO_"))
    {
        assert!(AFTER.get());
    }
}
