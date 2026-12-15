#![cfg(target_arch = "x86_64")]

use super::check_stepped;
use crate::arch::x86_64_method::choices::EMITTED;

#[test]
fn boxed_arithmetic_fields_keep_saved_numbers_and_replay_writes() {
    let source = r#"
        "use strict";
        function put(o,x,y) {
            let n=x*y;
            o.value=n;
            return (n+y)*2-1;
        }
        let ops={put:put}, shared={value:0}, trace="";
        for(let i=0;i<32;++i) {
            ops.put({value:0},i+0.125,1.5);
            ops.put(shared,i+0.125,-2.25);
        }
        const values=[-0,0,0.5,-1.25,268435455,268435456,-268435456,-268435457,
                      1e-310,NaN,Infinity,-Infinity];
        for(let v of values) {
            let out={value:17}, result=ops.put(out,v,1), saved=out.value;
            if(!Object.is(saved,v) || !Object.is(result,(v+1)*2-1)) throw 1;
            ops.put(out,0.25,2.5);
            if(!Object.is(saved,v) || out.value!==0.625) throw 2;
        }
        Object.defineProperty(shared,"value",{configurable:true,set(v){trace+="s"+v;}});
        ops.put(shared,{valueOf(){trace+="a";return 1.25;}},2);
        Object.defineProperty(shared,"value",{set(v){trace+="t";throw 19;}});
        try {ops.put(shared,3,2);throw 0;} catch(e){if(e!==19)throw e;}
        let locked=Object.freeze({value:2});
        try {ops.put(locked,0.25,1);throw 0;} catch(e){if(e===0)throw e;trace+="f";}
        let closed={value:1};
        Object.preventExtensions(closed);
        ops.put(closed,1.25,2);
        let holder={value:3.25}, child=Object.create(holder);
        ops.put(holder,2.25,3);
        if(trace!=="as2.5tf" || closed.value!==2.5 || locked.value!==2 ||
           holder.value!==6.75 || child.value!==6.75) throw 3;
        globalThis.count=values.length;
        globalThis.result=child.value;
        globalThis.trace=trace;
    "#;
    check_stepped(source, true, 12.0, 6.75, Some("put"), |_| {});
}

#[test]
fn numeric_choices_preserve_values_and_replay_observable_stores() {
    let source = r#"
        function Pair(x, y) { this.x=x; this.y=y; }
        Pair.prototype.adjust = function() {
            this.x = this.x > -2 ? (this.x >= 4 ? 4 : this.x) : -2;
            this.y = this.y > 1 ? 3 : (-3 >= this.y ? (this.y < -3 ? -5 : -4) : this.y);
        };
        function invoke(pair) {
            let n=0;
            for (let j=0; j<2; ++j) n+=j;
            if (n!==1) throw Error("loop");
            return pair.adjust();
        }
        let trace="", visits=0;
        for (let i=0; i<32; ++i) {
            let pair=new Pair(9, -1.5);
            if (invoke(pair)!==undefined || pair.x!==4 || pair.y!==-1.5) throw Error("warm");
        }
        let upper=new Pair(4, 1), lower=new Pair(-2, -3);
        invoke(upper); invoke(lower);
        if (upper.x!==4 || upper.y!==1 || lower.x!==-2 || lower.y!==-4) throw Error("ties");
        let zero=new Pair(-0, -0);
        invoke(zero);
        if (1/zero.x!==-Infinity || 1/zero.y!==-Infinity) throw Error("signed zero");
        let unordered=new Pair(NaN, NaN), infinite=new Pair(Infinity, -Infinity);
        invoke(unordered); invoke(infinite);
        if (unordered.x!==-2 || !Number.isNaN(unordered.y)) throw Error("unordered");
        if (infinite.x!==4 || infinite.y!==-5) throw Error("bounds");
        let secondary=new Pair(9, 0);
        Object.defineProperty(secondary, "y", {
            get() { ++visits; trace+="r"+secondary.x; return 5; },
            set(v) { ++visits; trace+="w"+v; }
        });
        invoke(secondary);
        let converted=new Pair(-9, {valueOf(){ ++visits; throw 17; }});
        try { invoke(converted); throw Error("conversion"); } catch(e) { if(e!==17) throw e; }
        if (converted.x!==-2 || trace!=="r4w3") throw Error("store order");
        let frozen=new Pair(8, 2);
        Object.freeze(frozen);
        try { invoke(frozen); throw 1; } catch(e) { if(e===1) throw e; }
        if (frozen.x!==8 || frozen.y!==2) throw Error("frozen");
        Pair.prototype.adjust=function(){ ++visits; return this.x; };
        globalThis.result=invoke(new Pair(99, 2));
        globalThis.count=visits;
        globalThis.trace=trace;
    "#;
    EMITTED.set(false);
    check_stepped(source, true, 4.0, 99.0, Some("invoke"), |_| {});
    if std::env::var_os("IBEX_JIT_NO_FIELD_CHOICES").is_none()
        && std::env::var_os("IBEX_GC_STRESS").is_none()
    {
        assert!(EMITTED.get());
    }
}

#[test]
fn dependent_field_reads_see_the_previous_store() {
    let source = r#"
        function Pair() { this.x=9; this.y=2; }
        Pair.prototype.change=function(){
            this.x = this.x > 0 ? 1 : this.x;
            this.y = this.y >= 1 ? this.x : this.y;
        };
        function apply(p) { let j=0; for(let i=0;i<2;++i)j+=i; p.change(); return p.y+j; }
        let total=0;
        for(let i=0;i<36;++i)total+=apply(new Pair());
        globalThis.result=total; globalThis.count=0; globalThis.trace="";
    "#;
    EMITTED.set(false);
    check_stepped(source, true, 0.0, 72.0, Some("apply"), |_| {});
    assert!(!EMITTED.get());
}

#[test]
fn finalized_factory_calls_the_late_method_on_the_live_result() {
    let source = r#"
        function Cell(x,y,z) { this.x=x; this.y=y; this.z=z; }
        Cell.prototype.finish=function() {
            this.x = this.x > 0 ? (this.x > 4 ? 4 : this.x) : 0;
            this.y = this.y > 0 ? (this.y > 4 ? 4 : this.y) : 0;
        };
        function transform(a, f) {
            let r=new Cell(0,0,0);
            r.x=a.x+f; r.y=a.y+f; r.z=a.z+f;
            r.finish();
            return r;
        }
        let a={x:1,y:2,z:3}, old, log="", kept;
        for(let i=0;i<20;i++) old=transform(a,0.5);
        Object.defineProperty(Cell.prototype,"finish",{configurable:true,get() {
            log+="m";
            let receiver=this;
            return function() { if(receiver!==this) throw 1; kept=this; this.z+=9; log+="r"; };
        }});
        Object.defineProperty(a,"y",{get() {log+="y"; return 5;}});
        let b=transform(a,{valueOf() {log+="v"; return 2;}});
        if(kept!==b || old.x!==1.5 || b.x!==3 || b.y!==7 || b.z!==14 || log!=="vyvvmr") throw 2;
        Object.defineProperty(Cell.prototype,"finish",{get() {log+="e"; throw 42;}});
        let caught=0;
        try {transform(a,0);} catch(e) {caught=e;}
        if(caught!==42) throw 3;
        const shared={x:7,z:3,finish(){log+="c";}};
        Object.defineProperty(shared,"y",{
            get(){return this.x+1;},
            set(v){this.z=v+1;}
        });
        Cell=function(){return shared;};
        if(transform(shared,2)!==shared || shared.x!==9 || shared.z!==15) throw 4;
        globalThis.count=log.length; globalThis.result=b.z; globalThis.trace=log;
    "#;
    let expected = std::env::var_os("IBEX_JIT_NO_FINALIZED_RECORDS")
        .is_none()
        .then_some("transform");
    check_stepped(source, true, 9.0, 14.0, expected, |_| {});
}

#[test]
fn factory_admission_skips_an_unconditional_exit_before_construction() {
    let source = r#"
        function Cell(x,y,z) { this.x=x; this.y=y; this.z=z; }
        Cell.prototype.finish=function() { this.x+=1; };
        function transform(a, f, ...more) {
            let r=new Cell(0,0,0);
            r.x=a.x+f; r.y=a.y+f; r.z=a.z+f;
            r.finish();
            return r;
        }
        let a={x:1,y:2,z:3}, r;
        for(let i=0;i<20;i++) r=transform(a,0.5);
        globalThis.count=r.x; globalThis.result=r.z;
    "#;
    check_stepped(source, true, 2.5, 3.5, None, |vm| {
        // The rest parameter currently lowers to a cold exit at entry.
        let m = &vm.modules[0];
        let id = m.func_metas.iter().position(|f| {
            m.view().string_to_rust(f.name_str).as_deref() == Some("transform")
        }).unwrap();
        assert!(m.jit_fns[id].is_none());
    });
}
