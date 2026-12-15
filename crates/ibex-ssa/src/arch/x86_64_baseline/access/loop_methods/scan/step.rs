//! @ref LLP 0032.003#2.1 — propagate selected records through a packed scan.
use super::*;
use crate::arch::x86_64_method::{Method, collect_methods};

#[derive(Clone, Debug)]
pub(in super::super) struct Step {
    pub(super) start: ValId,
    pub(super) pop: Option<drain::Pop>,
    pub(super) item: ValId,
    pub(super) output: ValId,
    pub(super) method: Method,
    pub(super) update: stores::Update,
    target: (u32, [u16; 3]),
}

pub(in super::super) fn attach(vm: &Vm, module: u32, h: &HirFunction, sites: &mut [Site]) {
    if !stores::updates_enabled()
        || std::env::var_os("IBEX_JIT_NO_SCAN_STEP").is_some()
        || std::env::var_os("IBEX_JIT_NO_DIRECT_METHOD").is_some()
        || std::env::var_os("IBEX_JIT_NO_LOADED_METHOD").is_some()
        || std::env::var_os("IBEX_JIT_NO_PUSH_RUN").is_some()
    {
        return;
    }
    // The append lookup precedes the selector. The exact four instructions
    // are the whole block. The scan matcher later proves both edges.
    for b in &h.blocks {
        let mut it = live(h, b);
        let Some(update) = it.next() else { continue };
        let CallProp {
            obj: item,
            ic,
            ref args,
            ..
        } = update.op
        else {
            continue;
        };
        if !args.is_empty() || !matches!(h.inst(item).op, LoadPackedValuesElem { .. }) {
            continue;
        }
        let (Some(load), Some(select), Some(push), None) =
            (it.next(), it.next(), it.next(), it.next())
        else {
            continue;
        };
        let GetById {
            obj: output,
            ic: lookup,
            ..
        } = load.op
        else {
            continue;
        };
        if !matches!(&select.op,CallProp{obj,args,..} if *obj==item && args.is_empty())
            || !matches!(&push.op,Call{callee,this_val,args,..} if *callee==load.val && *this_val==output && args.as_slice()==[select.val])
        {
            continue;
        }
        let Some(site) = sites.iter_mut().find(|s| s.result == select.val) else {
            continue;
        };
        let Some(pic) =
            vm.modules[module as usize].ics_storage[h.fn_id as usize].get(lookup as usize)
        else {
            continue;
        };
        let mut methods = vec![];
        collect_methods(vm, module, pic, push.val, 1, 16, &mut methods);
        let Some(mut method) = methods
            .into_iter()
            .find(|m| m.epoch == site.epoch && m.shape != 0)
        else {
            continue;
        };
        let Some(append) = append::Append::select(vm, module, method.id, method.shape) else {
            continue;
        };
        method.append = Some(append);
        for &arm in &site.arms {
            let shape = arm.first.shape;
            let Some(id) = method_for_shape(vm, module, h.fn_id, ic, shape) else {
                continue;
            };
            let Some(u) = stores::update(vm, module, id, shape) else {
                continue;
            };
            let Some(target) = u.scan_target(arm) else {
                continue;
            };
            site.step = Some(Box::new(Step {
                start: update.val,
                pop: drain::find(vm, module, h, output, append.field),
                item,
                output,
                method,
                update: u,
                target,
            }));
            break;
        }
    }
}
impl Step {
    // Protect the predicate binding and both wrapper links. The outer
    // record may be the destination, but its list slot must survive.
    pub(super) fn stable(&self, p: &Pass, global: Global, rhs: ObjectSlot) -> bool {
        let (shape, writes) = self.target;
        let global = match global {
            Global::Inline(field) => field.shape,
            Global::Overflow { shape, .. } => shape,
        };
        ![rhs.shape, global, p.data.shape, self.method.shape].contains(&shape)
            && p.outer
                .is_none_or(|o| o.root.shape != shape || !writes.contains(&o.list))
    }
}

pub(super) fn commit(
    a: &mut X64Asm<'_>,
    u: &stores::Update,
    restore: Label,
    checked_choice: stores::Checked,
) {
    #[cfg(test)]
    EMITTED.set(true);
    let miss = a.buf.new_label();
    let done = a.buf.new_label();
    // No calls or safepoints. Save both backings and the scan state
    // across the existing update, which leaves its selected output in R9.
    let saved = [R8, R9, R10, Rcx, SCR2, SCR3];
    for r in saved {
        a.push(r);
    }
    u.emit(a, miss, done, None, checked_choice);
    a.buf.bind(miss);
    for r in saved.into_iter().rev() {
        a.pop(r);
    }
    a.jmp(restore);
    a.buf.bind(done);
    a.mov32_rr(SCR0, R9);
    for r in saved.into_iter().rev() {
        a.pop(r);
    }
    a.mov_rm32(Rdi, SCR2, SVA_OFF_LEN as i32);
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn propagated_records_preserve_output_and_fuel_before_the_first_miss() {
    EMITTED.set(false);
    super::DRAIN.set(false);
    let src = r#"
       function Score(v){this.v=v}
       Score.better=function(a,b){return a.v>b.v};
       Score.pick=function(a,b){return this.better(a,b)?a:b};
       var mode={active:1,off:0};
       function Item(v){this.v=v;this.score=new Score(v);this.ok=true;this.list=null;this.skip=null}
       function Pair(a,b){this.a=a;this.b=b;this.score=new Score(3);this.mode=1}
       Pair.prototype.on=function(){return this.mode!=mode.off};
       Pair.prototype.source=function(){return this.mode==mode.active?this.a:this.b};
       Pair.prototype.target=function(){return this.mode==mode.active?this.b:this.a};
       Pair.prototype.copy=function(){this.target().v=this.source().v};
       Pair.prototype.refresh=function(){
           var from=this.source(),to=this.target();
           to.score=Score.pick(this.score,from.score);
           to.ok=from.ok;
           if(to.ok)this.copy();
       };
       function List(a){this.a=a}
       List.prototype.size=function(){return this.a.length};
       List.prototype.at=function(i){return this.a[i]};
       List.prototype.add=function(v){this.a.push(v)};
       List.prototype.take=function(){return this.a.pop()};
       function walk(q,out){
          while(q.size()>0){
             var r=q.take();
             for(var i=0;i<r.list.size();i++){
               var t=r.list.at(i);
               if(!t.on()) out.add(t);
             }
             var omit=r.skip;
             for(var j=0;j<r.list.size();j++){
               var x=r.list.at(j);
               if(x!=omit && x.on()){
                 x.refresh();
                 q.add(x.target());
               }
             }
          }
       }
       var a=new Item(11),b=new Item(2),c=new Item(3),x=new Pair(a,b),y=new Pair(b,c);
       var items=new List([x,x,y,y]),src=new Item(0),out=new List([]),q=new List([]);
       src.list=items;
       a.list=b.list=new List([x]); c.list=new List([y]); a.skip=b.skip=x; c.skip=y;
       for(var i=0;i<8;i++){src.skip=i%2?null:y;q.add(src);walk(q,out)}
       q.add(src);a.v=9;b.v=5;c.v=6;
       CHANGE
       try {walk(q,out)}catch(e){print("throw",e)}
       print(q.a.length,out.a.length,q.a[0]===b,q.a[2]===c,b.v,c.v,b.ok,c.ok,b.score.v,c.score.v);
    "#;
    for change in [
        "",
        "src.skip=y",
        "Object.freeze(c)",
        "y.b=a",
        "a.ok=false",
        "y.mode=2",
        "Object.defineProperty(c,'v',{set(n){print(q.a.length,n);throw 8}})",
        "y.on=function(){print(q.a.length);mode.off=1;return false}",
        "y.refresh=function(){print(q.a.length);List.prototype.add=function(){throw 7}}",
        "y.target=function(){print(q.a.length);items.a.length=0;throw 4}",
        "Object.freeze(q.a)",
        "q.a.push=function(){throw 9}",
        "q.a.pop=function(){throw 8}",
        "c.list.a=[null]",
        "b.list=q",
        "c.list=q",
        "src.list=q",
        // A singleton miss must expose the exact popped prefix.
        "items.a=[x,x,x,x,x,x,x,x,y,y,y]",
        "items.a=[x,x,x,x,y,y,y,y];Object.defineProperty(b,'list',{get(){print(q.a.length);throw 14}})",
        "items.a=[x,x,x,x,y,y,y,y];b.list=q",
        "Object.defineProperty(items.a,2,{get(){mode.off=1;mode.active=0;return y}})",
        "Object.defineProperty(c,'skip',{get(){print(q.a.length);throw 5}})",
        "Object.defineProperty(b,'list',{get(){print(q.a.length);throw 4}})",
        "Object.defineProperty(items.a,2,{get(){print(q.a.length);throw 4}})",
        "Score.pick=function(){throw 6}",
        "Object.defineProperty(items.a,2,{get(){Score.better=function(){throw 7};return y}})",
        "y.on=function(){Score.pick=function(){throw 9};return true}",
        "Object.defineProperty(items.a,2,{get(){mode.active=0;return y}})",
        "Pair.prototype.copy=function(){throw 5}",
    ] {
        super::super::tests::check_source(
            &src.replace("CHANGE", change),
            "walk",
            "IBEX_JIT_NO_SCAN_STEP",
        );
    }
    if std::env::vars_os().all(|(name, _)| !name.to_string_lossy().starts_with("IBEX_JIT_NO_")) {
        assert!(EMITTED.get());
        assert!(super::DRAIN.get());
    }
}

// @ref LLP 0032.003#2.1 — the scan preflight proves distinct source
// and append storage. No update can read the lengths being deferred.
// Guard each row before its first write and publish the exact prefix.
pub(super) fn batch(
    a: &mut X64Asm<'_>,
    u: &stores::Update,
    checked: stores::Checked,
    field: ObjectSlot,
    equal: bool,
    restore: Label,
) {
    use Gpr::{R13, R15, Rbp, Rbx};
    #[cfg(test)]
    EMITTED.set(true);
    const ARRAY: i32 = OFF_TMP_OUT - 8;
    const BACKING: i32 = OFF_TMP_OUT - 16;
    const OMIT: i32 = OFF_TMP_OUT - 20;
    const RHS: i32 = OFF_TMP_OUT - 24;
    const LIMIT: i32 = OFF_TMP_OUT - 28;
    let end = a.buf.new_label();
    let step = a.buf.new_label();
    let done = a.buf.new_label();
    // Bound additions by spare capacity and the signed input length.
    // The limit therefore fits the original induction variable.
    a.mov_mr32(Rbp, ARRAY, SCR3);
    a.mov_mr64(Rbp, BACKING, SCR2);
    a.mov_mr32(Rbp, OMIT, R10);
    a.mov_mr32(Rbp, RHS, Rcx);
    // Keep the input pointer and output length in borrowed registers.
    // The checked path has no helper, safepoint or frame access.
    a.push(R13);
    a.push(R15);
    a.mov_rr(R13, R8);
    a.mov_rm32(R15, SCR2, SVA_OFF_LEN as i32);
    a.mov_rm32(SCR0, SCR2, 4);
    a.cmp32_rr(SCR0, R15);
    a.jcc(Cc::Be, end);
    a.sub32_rr(SCR0, R15);
    a.sub32_rr(R9, Rbx);
    a.cmp32_rr(SCR0, R9);
    a.cmov32(Cc::A, SCR0, R9);
    a.add32_rr(SCR0, Rbx);
    a.mov_mr32(Rbp, LIMIT, SCR0);
    a.buf.bind(step);
    a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 14);
    a.jcc(Cc::Be, end);
    a.mov_rm32_sib(SCR0, R13, Rbx, 4, SVA_OFF_DATA as i32);
    object(a, SCR0, end);
    a.cmp_rm32(SCR0, Rbp, OMIT);
    a.jcc(Cc::E, end);
    checked.scan.unwrap().guard(a, end);
    a.mov_rm32_sib(Rdi, R_CAGE, SCR0, 1, offset_of(field.slot));
    tagged_int(a, Rdi, end);
    a.cmp_rm32(Rdi, Rbp, RHS);
    a.jcc(if equal { Cc::Ne } else { Cc::E }, end);
    a.mov32_rr(SCR1, Rdi);
    u.emit(a, end, done, None, checked);
    a.jmp(end);
    a.buf.bind(done);
    a.mov_rm64(SCR2, Rbp, BACKING);
    a.mov_mr32_sib(SCR2, R15, 4, SVA_OFF_DATA as i32, R9);
    a.add_ri32(R15, 1);
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.sub_ri32(SCR0, 7);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
    a.add_ri32(Rbx, 1);
    a.cmp_rm32(Rbx, Rbp, LIMIT);
    a.jcc(Cc::B, step);
    a.buf.bind(end);
    a.mov_rm64(SCR2, Rbp, BACKING);
    a.mov_rm32(SCR3, Rbp, ARRAY);
    a.mov_mr32(SCR2, SVA_OFF_LEN as i32, R15);
    a.mov_mr32_sib(R_CAGE, SCR3, 1, 4, R15);
    a.pop(R15);
    a.pop(R13);
    #[cfg(test)]
    super::BATCH_UPDATES.set(true);
    a.jmp(restore);
}
