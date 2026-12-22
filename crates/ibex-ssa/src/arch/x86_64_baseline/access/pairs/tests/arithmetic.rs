use super::check;

#[test]
fn returning_record_region_preserves_nested_identity_and_replays_getters() {
    use super::super::chains::EMITTED_WHOLE_RECORDS;
    use super::{CompileOptions, RunOutcome, Vm, VmConfig, compile_source};
    let src = r#"
        function Rec(){this.init.apply(this,arguments)}
        Rec.prototype={init:null,dot:null,scale:null,combine:null};
        Rec.prototype.init=function(x,y,z){this.x=x||0;this.y=y||0;this.z=z||0};
        function Pair(){this.init.apply(this,arguments)}
        Pair.prototype.init=function(x,y){this.key=x;this.value=y};
        var M={Num:Rec,Pair:Pair};
        Rec.prototype.dot=function(b){return this.x*b.x+this.y*b.y+this.z*b.z};
        Rec.prototype.scale=function(a,t){return new M.Num(a.x*t,a.y+t,a.z-t)};
        Rec.prototype.combine=function(a,b){return new M.Num(a.x-b.x,a.y*b.y,a.z+b.z)};
        function make(key,a,b) {
            let c=-a.dot(b);
            let value=M.Num.prototype.combine(M.Num.prototype.scale(a,3*c),b);
            return new M.Pair(key,value);
        }
        var a=new Rec(1,2,3), b=new Rec(.25,.5,.75), owner={}, old;
        for(let i=0;i<20;++i){a.dot(b);Rec.prototype.combine(Rec.prototype.scale(a,.375),b);new Pair(owner,b);}
        for(let i=0;i<50;++i){
            let r=make(owner,a,b);
            if(r.key!==owner || r.value.x!==-10.75 || r.value.y!==-4.25 || r.value.z!==14.25) throw 1;
            if(old && (r===old || r.value===old.value || old.value.x!==31)) throw 2;
            r.value.x=31;old=r;
        }
        let extra=make(owner,a,b,old);
        if(extra.key!==owner || extra.value.z!==14.25) throw 10;
        try {make(owner,a);throw 11} catch(e){if(!(e instanceof TypeError))throw e}
        // The private product is negative zero. The escaping field
        // must always observe the constructor's positive zero.
        a.x=0; b.x=0;
        if(!Object.is(make(owner,a,b).value.x,0)) throw 8;
        a.x=1; b.x=.25;
        let events='',init=Pair.prototype.init;
        // Change just the live constructor slot without touching the prototypes.
        M.Pair=function Changed(k,v){events+='P';throw 73};
        try {make(owner,a,b);throw 4} catch(e){if(e!==73 || events!=='P')throw 6}
        M.Pair=Pair;
        events='';
        let key=make(17,a,b);
        if(key.key!==17 || key.value.x!==-10.75)throw 7;
        Pair.prototype.init=function(k,v){events+='I';return init.call(this,k,v)};
        Object.defineProperty(M,'Pair',{configurable:true,get(){events+='G';return Pair}});
        Object.defineProperty(a,'x',{configurable:true,get(){events+='N';return 1}});
        let q=make(owner,a,b);
        if(events!=='NNGI'||q.key!==owner||q.value.x!==-10.75)throw 3;
        let combine=Rec.prototype.combine;
        Rec.prototype.combine=function(){events+='C';throw 9};
        try {make(owner,a,b);throw 4} catch(e){if(e!==9 || events!=='NNGINNC')throw 5}
    "#;
    EMITTED_WHOLE_RECORDS.set(false);
    let controls = ["WHOLE_RECORDS", "RECORD_MATH", "INIT_FORWARD", "FORWARD_CACHE", "FACTORY_LOOP", "WIDE_RECORD_TAIL"];
    check(src, 8, &controls, |_| assert!(EMITTED_WHOLE_RECORDS.get()));
    // @ref LLP 0029#3.1 — on entry overflow, replay the constructor call
    // with its original arguments and leave the caller's root stack intact.
    let bc = compile_source(src, &CompileOptions { is_script: true, ..Default::default() }).unwrap();
    let mut vm = Vm::new(VmConfig { lockdown: false, ..Default::default() }).unwrap();
    crate::driver_jit::install_runtime_jit(&mut vm, Default::default(), 4);
    let initial = vm.state.jit_root_sp;
    vm.state.jit_root_end = initial;
    assert!(matches!(vm.run_module_stepped(bc).unwrap(), RunOutcome::Completed(_)));
    assert_eq!(vm.state.jit_root_sp, initial);

    // The local layout policy admits four or twelve slots. Exercise the
    // twelve-slot path with IBEX_JIT_NO_COMPACT_RECORD and grow both
    // receivers past the compact boundary in either mode.
    let grown = src.replace("r.value.x=31;old=r;", r#"
        r.extra=r.value; r.more=owner; r.fifth=5; r.sixth=6; r.seventh=7; r.eighth=8;
        r.value.extra=4; r.value.fifth=5; r.value.sixth=6;
        if(r.extra!==r.value || r.more!==owner || r.eighth!==8 || r.value.sixth!==6)throw 7;
        r.value.x=31;old=r;"#);
    EMITTED_WHOLE_RECORDS.set(false);
    check(&grown, 8, &controls, |_| assert!(EMITTED_WHOLE_RECORDS.get()));
}

// @ref LLP 0032.002#2.4 — replay nonfinite arguments with each field's original default.
#[test]
fn arithmetic_call_rechecks_operands_constructor_and_method() {
    let src = r#"
        function Rec(){ this.set.apply(this, arguments) }
        function set(x,y,z){ this.x=x||0; this.y=y||0; this.z=z||0 }
        Rec.prototype.set=set;
        var M={Rec:Rec};
        function combine(a,b) {
            if (!b || !a) throw 8;
            return new M.Rec(a.x-b.x, a.y+b.y, a.z*b.z);
        }
        var ops={combine:combine};
        function sum(a,b) {
            let v=ops.combine(a,b.arg);
            return v.x*2 + v.y*3 + v.z*4;
        }
        var a=new Rec(3,2,1), b=new Rec(0.1,0.2,0.3);
        for (let i=0;i<20;i++) combine(a,b);
        var box={arg:b};
        for (let i=0;i<80;i++) {
            if (sum(a,box)!==2.9*2 + 2.2*3 + 0.3*4) throw 1;
        }
        for (let key of ['x','y','z']) {
            let old=b[key];
            for (let n of [0,-0,NaN,Infinity,-Infinity,-1e-310,1e308]) {
                b[key]=n;
                let x=(a.x-b.x)||0, y=(a.y+b.y)||0, z=(a.z*b.z)||0;
                if (!Object.is(sum(a,box), x*2+y*3+z*4)) throw 12;
            }
            b[key]=old;
        }
        var hits=0;
        ops.combine=function(x,y){++hits;return y};
        if (sum(a,box)!==0.1*2 + 0.2*3 + 0.3*4 || hits!==1) throw 2;
        ops.combine=combine;
        M.Rec=function(x,y,z){++hits; return a};
        if (sum(a,box)!==16 || hits!==2) throw 3;
        M.Rec=Rec;
        b.x={valueOf(){++hits;return 3}};
        if (sum(a,box)!==2.2*3+0.3*4 || hits!==3) throw 4;
        b.x=0.1;
        Rec.prototype.set=function(x,y,z){++hits;this.x=1;this.y=2;this.z=3};
        if (sum(a,box)!==20 || hits!==4) throw 5;
        Rec.prototype.set=set;
        try {box.arg=null;sum(a,box);throw 6} catch(e){if(e!==8)throw 7}
        box.arg=b; Object.defineProperty(b,'z',{get(){++hits;throw 9}});
        try {sum(a,box);throw 10} catch(e){if(e!==9 || hits!==5)throw 11}
    "#;
    check(
        src,
        4,
        &[
            "ARITH_CALL",
            "INIT_FORWARD",
            "FORWARD_CACHE",
            "NUMERIC_FACTORY",
        ],
        |lir| assert_eq!(lir.pairs.len(), 1),
    );
}

#[test]
fn constructed_chain_rechecks_defaults_and_replays_both_calls() {
    let src = r#"
        function V(){ this.init.apply(this, arguments) }
        V.prototype.init=function(x,y,z){ this.x=x||0; this.y=y||0; this.z=z||0 };
        var M={V:V, scale:function(a,t){return new M.V(a.x*t,a.y+t,a.z-t)},
               combine:function(a,b){return new M.V(b.x-a.x,b.y*a.y,b.z+a.z)}};
        function run(a,b,t){
            let sum=0;
            for(let i=0;i<2;++i){
                let v=M.combine(M.combine(M.scale(a,t*1.0),b),b);
                sum+=v.x+v.y*2+v.z*3;
            }
            return sum;
        }
        var a=new V(2,3,4), b=new V(8,9,10), hits=0;
        for(let i=0;i<16;++i) M.combine(M.scale(a,0.3),b);
        for(let i=0;i<32;++i) if(run(a,b,0.3)!==2*((8-7.4)+9*(9*3.3)*2+23.7*3)) throw 1;
        if(run(a,b,NaN)!==120 || run(a,b,-0)!==1116) throw 2;
        a.x=0; b.x=0;
        if(run(a,b,0.3)!==2*(9*(9*3.3)*2+23.7*3)) throw 8;
        // A nonfinite intermediate multiplied by zero must default to
        // positive zero. The following addition remains observable.
        a.y=1e308; b.y=0; a.z=1e308; b.z=1;
        if(run(a,b,1e308)!==12) throw 9;
        a.y=3; b.y=9; a.z=4; b.z=10;
        let prev=M.V;
        M.V=function(x,y,z){++hits;return new prev(x,y,z)};
        run(a,b,0.3);
        if(hits!==6) throw 3;
        M.V=prev;
        b.z={valueOf(){++hits;throw 5}};
        try {run(a,b,0.3);throw 4} catch(e){if(e!==5 || hits!==7) throw 6}
    "#;
    use super::super::chains::EMITTED_FINAL_CHAIN;
    EMITTED_FINAL_CHAIN.set(false);
    let features = ["RECORD_MATH", "INIT_FORWARD", "FORWARD_CACHE", "FACTORY_LOOP"];
    check(src, 5, &features, |lir| {
        assert_eq!(lir.record_chains.len(), 1);
        if std::env::var_os("IBEX_JIT_NO_FIELD_ZERO").is_none() {
            assert_eq!(
                EMITTED_FINAL_CHAIN.get(),
                std::env::var_os("IBEX_JIT_NO_FINAL_CHAIN").is_none()
            );
        }
    });
}

#[test]
fn arithmetic_chain_preserves_operand_order_and_replays_before_effects() {
    let src = r#"
        function Rec(){ this.set.apply(this, arguments); }
        function set(x,y,z){ this.x=x; this.y=y; this.z=z }
        Rec.prototype.set=set;
        var blend = {
            sub: function(a,b) {
                let r = new Rec(0,0,0);
                r.x=a.x-b.x; r.y=a.y-b.y; r.z=a.z-b.z;
                return r;
            },
            scale: function(a,b) {
                let r = new Rec(0,0,0);
                r.x=a.x*b; r.y=a.y*b; r.z=a.z*b;
                return r;
            }
        };
        function update(a,b,s) {
            let sum=0;
            for (let i=0; i<2; ++i) {
                let v=blend.sub(blend.sub(b,blend.scale(a,s*1.1)),a);
                sum+=v.x+v.y*2+v.z*3;
            }
            return sum;
        }
        var a = new Rec(1,2,4), b = new Rec(3,5,7), hits=0;
        for(let i=0;i<16;++i) blend.sub(b,blend.scale(a,0.3));
        for(let i=0;i<32;++i) if(!(Math.abs(update(a,b,0.3)-2*(34-17*1.33))<1e-8)) throw 1;
        var prev = Rec;
        Rec = function(x,y,z){ ++hits; return new prev(x,y,z) };
        update(a,b,0.3);
        if(hits!==6) throw 2;
        Rec=prev;
        b.y={valueOf(){++hits; return 5}};
        update(a,b,0.3);
        if(hits!==8) throw 3;
        Object.defineProperty(b,'z',{get(){++hits; throw 6}});
        try { update(a,b,0.3); throw 7 } catch(e) { if(e!==6 || hits!==10) throw 8 }
    "#;
    let features = [
        "RECORD_CHAIN",
        "INIT_FORWARD",
        "RECORD_FACTORY",
        "RECORD_UPDATES",
        "FORWARD_CACHE",
        "FACTORY_LOOP",
    ];
    let selected = |lir: &crate::lir::LirFunction| assert_eq!(lir.record_chains.len(), 1);
    check(src, 5, &features, selected);
    // Same adjacent calls. A later use of the first result must
    // prevent the emitter from removing that allocation.
    let visible = src
        .replace("let v=blend.sub(blend.sub(b,", "let tmp; let v=blend.sub(blend.sub(b,tmp=")
        .replace("sum+=v.x", "sum+=tmp.x+v.x")
        .replace("34-17", "0.33+34-17");
    check(&visible, 5, &features, selected);
}

#[test]
fn forwarding_applies_zero_defaults_by_slot_and_preserves_integer_boundaries() {
    let src = r#"
        function V() { this.init.apply(this, arguments) }
        V.prototype.init = function(x, y, z) {
            this.x = x || 0; this.y = y; this.z = z || 0;
        };
        var M={V:V};
        function make(a,b,t){
            return new M.V(a.x*t, a.y*t, b.z*t);
        }
        let a=new V(1,1,1), b=new V(1,1,1);
        for (let i=0;i<32;++i) {
            let v=make(a,b,0.3);
            if (v.x!==0.3 || v.y!==0.3 || v.z!==0.3) throw 1;
        }
        let z=make(a,b,-0);
        if (!Object.is(z.x,0) || !Object.is(z.y,-0) || !Object.is(z.z,0)) throw 2;
        a.y=-1;
        z=make(a,b,-0);
        if (!Object.is(z.x,0) || !Object.is(z.y,0) || !Object.is(z.z,0)) throw 6;
        a.y=0;
        // Each side of the low fraction test includes a value that needs a box.
        for (let t of [0, 1, 268435455, 268435456, 4294967296, 1e30, 0.125, 5e-324,
                       1.0000000000000002, 1.0000000037252903, -268435455.75, -0.5]) {
            let v=make(a,b,t);
            if (!Object.is(v.x,t||0) || !Object.is(v.z,t||0)) throw 3;
            v.x=9.9;
            if (!Object.is(v.z,t||0)) throw 4;
        }
        a.x=-268435456; b.z=-268435457;
        let edge=make(a,b,1);
        if (edge.x!==-268435456 || edge.z!==-268435457) throw 5;
    "#;
    let features = ["FORWARD_NUMBERS", "INIT_FORWARD", "FORWARD_CACHE"];
    check(src, 3, &features, |lir| assert_eq!(lir.pairs.len(), 1));
}

#[test]
fn factory_path_reloads_the_constructor_on_argument_effects() {
    use super::super::chains::{EMITTED_FACTORY_PATH, EMITTED_PREFIX_PROOF};
    let src = r#"
        function V(){this.init.apply(this, arguments)}
        V.prototype.init=function(x,y,z){ this.x=x||0; this.y=y||0; this.z=z||0 };
        var M={C:V};
        V.prototype.scale=function(a,t){return new M.C(a.x*t,a.y+t,a.z-t)};
        V.prototype.combine=function(a,b){return new M.C(b.x-a.x,b.y*a.y,b.z+a.z)};
        function run(box,b,t){
            let sum=0;
            for(let i=0;i<2;++i){
                let v=M.C.prototype.combine(M.C.prototype.scale(box.a,t),b);
                sum+=v.x+v.y*2+v.z*3;
            }
            return sum;
        }
        var a=new V(2,3,4), box={a:a}, b=new V(8,9,10), hits=0;
        for(let i=0;i<16;++i) V.prototype.combine(V.prototype.scale(a,0.3),b);
        for(let i=0;i<32;++i) if(run(box,b,0.3)!==2*(7.4+9*3.3*2+13.7*3)) throw 1;
        let init=V.prototype.init, prior=V.prototype, observed;
        V.prototype.init=function(x,y,z){
            ++hits; observed=this; init.call(this,x,y,z);
        };
        let expected=2*(7.4+9*3.3*2+13.7*3);
        if(run(box,b,0.3)!==expected || hits!==4 || Object.getPrototypeOf(observed)!==prior) throw 7;
        V.prototype.init=init;
        Object.defineProperty(init,'apply',{configurable:true,value:function(target,args){
            ++hits; observed=target; return Function.prototype.apply.call(init,target,args);
        }});
        if(run(box,b,0.3)!==expected || hits!==8 || Object.getPrototypeOf(observed)!==prior) throw 8;
        delete init.apply;
        let next={scale:prior.scale,combine:prior.combine,init:function(x,y,z){
            ++hits; observed=this; init.call(this,x,y,z);
        }};
        V.prototype=next;
        if(run(box,b,0.3)!==expected || hits!==12 || Object.getPrototypeOf(observed)!==next) throw 9;
        V.prototype=prior;
        hits=0;
        function Other(x,y,z){++hits;return new V(x,y,z)}
        Other.prototype=V.prototype;
        M.C=Other;
        run(box,b,0.3);
        if(hits!==4) throw 2;
        M.C=V;
        Object.defineProperty(box,'a',{get(){++hits; M.C=Other;return a}});
        run(box,b,0.3);
        if(hits!==10) throw 3;
        Object.defineProperty(M,'C',{get(){++hits;throw 5}});
        try {run(box,b,0.3);throw 4} catch(e){if(e!==5 || hits!==11) throw 6}
    "#;
    EMITTED_FACTORY_PATH.set(false);
    EMITTED_PREFIX_PROOF.set(false);
    let switches = [
        "RECORD_MATH",
        "INIT_FORWARD",
        "FORWARD_CACHE",
        "FACTORY_LOOP",
        "CTOR_PATH",
    ];
    check(src, 5, &switches, |_| {
        assert!(EMITTED_FACTORY_PATH.get());
        if std::env::var_os("IBEX_JIT_NO_FORWARD_PROOF").is_none()
            && std::env::var_os("IBEX_JIT_NO_PREFIX_PROOF").is_none()
        {
            assert!(EMITTED_PREFIX_PROOF.get());
        }
    });
}

#[test]
fn nested_constructor_reloads_both_slots_from_the_same_live_owner() {
    use super::super::chains::EMITTED_NESTED_PATH;
    let src = r#"
        function Leaf(){this.init.apply(this, arguments)}
        Leaf.prototype.init=function(x,y,z){this.x=x;this.y=y;this.z=z};
        function Outer(){this.init.apply(this, arguments)}
        Outer.prototype.init=function(){this.leaf=new M.N.Leaf(0,0,0)};
        var M={N:{Leaf:Leaf,Outer:Outer}};
        function make(x,y,z){
            let o=new M.N.Outer();
            return new Leaf(x*2+o.leaf.x,y*2,z*2);
        }
        let hits=0;
        function other(x,y,z){ ++hits; this.x=7 }
        for(let i=0;i<20;i++){new Leaf(1,2,3);new Outer()}
        for(let i=0;i<40;i++) if(make(0.5,2,3).x!==1)throw 1;
        M.N.Leaf=other;
        if(make(0.5,2,3).x!==8 || hits!==1)throw 2;
        M.N={Leaf:Leaf,Outer:Outer};
        if(make(0.5,2,3).x!==1 || hits!==1)throw 3;
        M.N.Outer=function(){++hits;this.leaf={x:8}};
        if(make(0.5,2,3).x!==9 || hits!==2)throw 4;
        M.N.Outer=Outer;
        Object.defineProperty(M.N,'Leaf',{get(){++hits;throw 5}});
        try {make(0.5,2,3);throw 6} catch(e){if(e!==5 || hits!==3)throw 7}
    "#;
    EMITTED_NESTED_PATH.set(false);
    let switches = [
        "INIT_FORWARD",
        "INIT_NESTED",
        "FORWARD_CHILD",
        "FORWARD_CACHE",
        "NUMERIC_FACTORY",
        "NESTED_PATH",
    ];
    check(src, 5, &switches, |_| assert!(EMITTED_NESTED_PATH.get()));
}

// @ref LLP 0032.002#2.4 — a getter can replace the next constructor even on the discard edge.
#[test]
fn skipped_constructor_can_still_take_the_materializing_edge() {
    use super::super::chains::EMITTED_DISCARD;
    let src = r#"
        function Leaf(){this.init.apply(this, arguments)}
        Leaf.prototype.init=function(x,y,z){this.x=x;this.y=y;this.z=z};
        function Outer(){this.init.apply(this, arguments)}
        Outer.prototype.init=function(){this.leaf=new M.Leaf(0,0,0)};
        var M={Leaf:Leaf,Outer:Outer};
        function pick(holder, other){
            let sum=0;
            for(let i=0;i<2;i++){
                let o=new M.Outer();
                if(holder.flags.skip) o=other.value;
                sum+=o.leaf.x+1;
            }
            return sum;
        }
        let hits=0, holder={flags:{skip:true}}, other={value:{leaf:{x:5}}};
        for(let i=0;i<20;i++){new Leaf(1,2,3);new Outer()}
        for(let i=0;i<40;i++) if(pick(holder,other)!==12)throw 1;
        function walk(){return new M.Outer()}
        for(let i=0;i<20;i++) walk();
        let events='';
        function Changed(){events+='C';this.leaf={x:91}}
        let switching={get value(){
            events+='G';
            M.Outer=M.Outer===Outer ? Changed : Outer;
            return walk();
        }};
        // The first getter changes walk's constructor. The next iteration must
        // call Changed again before the second getter restores Outer.
        if(pick(holder,switching)!==93 || events!=='GCCG')throw 5;
        holder.flags.skip=false;
        if(pick(holder,other)!==2)throw 2;
        holder.flags.skip=true;
        M.Leaf=function(){++hits;this.x=3};
        if(pick(holder,other)!==12 || hits!==2)throw 3;
        M.Leaf=Leaf;
        Object.defineProperty(holder.flags,'skip',{get(){++hits;return false}});
        if(pick(holder,other)!==2 || hits!==4)throw 4;
    "#;
    EMITTED_DISCARD.set(false);
    let switches = [
        "INIT_FORWARD",
        "INIT_NESTED",
        "FORWARD_CHILD",
        "FORWARD_CACHE",
        "DISCARD_CHILD",
    ];
    check(src, 5, &switches, |_| assert!(EMITTED_DISCARD.get()));

    // Retaining the first result through the join requires both allocations.
    let live = src
        .replace("if(holder.flags.skip)", "let saved=o; if(holder.flags.skip)")
        .replace("sum+=o.leaf.x", "sum+=saved.leaf.x*0+o.leaf.x");
    EMITTED_DISCARD.set(false);
    check(&live, 5, &switches, |_| assert!(!EMITTED_DISCARD.get()));
}

#[test]
fn nested_records_recheck_new_fields_after_a_prototype_change() {
    use super::super::chains::EMITTED_RECORD_ADD;
    let src = r#"
        function Leaf(){this.init.apply(this, arguments)}
        Leaf.prototype.init=function(x,y,z){this.x=x;this.y=y;this.z=z};
        function Outer(){this.init.apply(this, arguments)}
        Outer.prototype.init=function(){this.leaf=new M.Leaf(0,0,0)};
        var M={Leaf:Leaf,Outer:Outer};
        function make(x,y,z){
            let o=new M.Outer();
            o.ready=true;
            o.key=17;
            o.link=z;
            o.weight=x*1.1;
            let total=y*2;
            for(let i=0;i<2;++i)total+=o.key*0.5;
            return new Leaf(o.weight+o.leaf.x,total,o);
        }
        let key={}, old=null, hits=0;
        for(let i=0;i<20;i++){new Leaf(1,2,3);new Outer()}
        for(let i=0;i<36;i++) {
            let r=make(3,2,key);
            if(r.x!==3*1.1 || r.y!==21 || !r.z.ready || r.z.link!==key || r.z===old)throw 1;
            r.z.weight=8.2;
            if(r.x!==3*1.1)throw 2;
            old=r.z;
        }
        if(1/make(-0,2,key).z.weight!==-Infinity)throw 3;
        if(!Number.isNaN(make(NaN,2,key).z.weight))throw 4;
        if(make(0,2,null).z.link!==null)throw 5;
        Object.defineProperty(Outer.prototype,'ready',{
            set(v){++hits;if(v===true)throw 6}
        });
        // Refresh the constructors while the first addition in make is stale.
        new Leaf(1,2,3);new Outer();
        try {make(3,2,key);throw 7} catch(e){if(e!==6 || hits!==1)throw 8}
    "#;
    EMITTED_RECORD_ADD.set(false);
    let switches = [
        "INIT_FORWARD",
        "INIT_NESTED",
        "FORWARD_CHILD",
        "FORWARD_CACHE",
        "RECORD_ADD",
    ];
    check(src, 5, &switches, |_| assert!(EMITTED_RECORD_ADD.get()));
}

#[test]
fn composite_prefix_keeps_receiver_on_miss_and_respects_argument_effects() {
    use super::super::chains::EMITTED_FACTORY_PATH;
    let src = r#"
        function Rec(){this.init.apply(this,arguments)}
        Rec.prototype={init:null,sub:null,scale:null,combine:null};
        Rec.prototype.init=function(x,y,z){this.x=x;this.y=y;this.z=z};
        var M={C:Rec};
        Rec.prototype.sub=function(a,b){
            let v=new M.C(0,0,0);
            v.x=a.x-b.x;v.y=a.y-b.y;v.z=a.z-b.z;
            return v;
        };
        Rec.prototype.scale=function(a,t){
            let v=new M.C(0,0,0);
            v.x=a.x*t;v.y=a.y*t;v.z=a.z*t;
            return v;
        };
        Rec.prototype.combine=function(a,b,s){
            return M.C.prototype.sub(M.C.prototype.scale(a,1-s),M.C.prototype.scale(b,s));
        };
        function update(a,box,s){
            let r=M.C.prototype.combine(a,box.b,s);
            return r.x+r.y*2+r.z*3;
        }
        let a=new Rec(1,2,4),b=new Rec(3,5,7),box={b:b},hits=0;
        for(let i=0;i<16;++i) Rec.prototype.combine(a,b,0.31);
        for(let i=0;i<50;++i) if(Math.abs(update(a,box,0.31)-(17*0.69-34*0.31))>1e-8) throw 1;
        let original=Rec.prototype.combine;
        Rec.prototype.combine=function(){if(this!==Rec.prototype)throw 2; ++hits; return b};
        if(update(a,box,0.31)!==34||hits!==1)throw 3;
        Rec.prototype.combine=original;
        function Other(){++hits}
        Other.prototype=Rec.prototype;
        Object.defineProperty(box,'b',{get(){++hits;M.C=Other;return b}});
        if(Math.abs(update(a,box,0.31)-(17*0.69-34*0.31))>1e-8||hits!==5)throw 4;
        Object.defineProperty(M,'C',{get(){++hits;throw 5}});
        try {update(a,box,0.31);throw 6} catch(e){if(e!==5||hits!==6)throw 7}
    "#;
    EMITTED_FACTORY_PATH.set(false);
    let controls = [
        "COMPOSITE",
        "COMPOSITE_PREFIX",
        "CTOR_PATH",
        "INIT_FORWARD",
        "RECORD_FACTORY",
        "RECORD_UPDATES",
        "FORWARD_CACHE",
    ];
    check(src, 6, &controls, |_| assert!(EMITTED_FACTORY_PATH.get()));
}

// @ref LLP 0032.002#2.4 — recheck the initializer without repeating the callback.
#[test]
fn shared_checks_replay_the_correct_constructor_site() {
    use super::super::chains::EMITTED_LOCAL_CHECK;
    let src = r#"
        function V() { this.init.apply(this, arguments); }
        function init(x, y, z) {
            this.x=x||0; this.y=y||0; this.z=z||0;
        };
        V.prototype.init=init;
        var M={V:V}, last, calls=0;
        function pair(x,y,z,touch){
            let first=new M.V(x,y,z);
            touch(first);
            let n=x;
            for(let i=0;i<4;i++) n+=x*y*z;
            return new M.V(y,z,n);
        }
        function save(v){last=v}
        function changed(x,y,z){++calls;this.x=x+1;this.y=y;this.z=z}
        function replace(v){last=v;V.prototype.init=changed}
        for(let i=0;i<16;++i) new V(1,2,3);
        for(let i=0;i<32;++i){
            let v=pair(1.25,2.5,3.75,save);
            if(last===v || last.x!==1.25 || v.x!==2.5) throw 1;
        }
        let v=pair(4.5,5.25,7,replace);
        if(calls!==1 || last.x!==4.5 || v.x!==6.25) throw 2;
        v=pair(4.5,5.25,7,save);
        if(calls!==3 || last.x!==5.5 || v.x!==6.25) throw 3;
        let reads=0, caught;
        function makeGetter(v){
            last=v;
            Object.defineProperty(V.prototype,"init",{configurable:true,get(){
                reads++;
                throw 99;
            }});
        }
        try { pair(6.5,2,9,makeGetter); } catch (e) { caught=e; }
        if(caught!==99 || reads!==1 || calls!==4 || last.x!==7.5) throw 4;
    "#;
    EMITTED_LOCAL_CHECK.set(false);
    let controls = [
        "PAIR_CONSTRUCT", "FORWARD_NUMBERS", "INIT_FORWARD", "FORWARD_CACHE",
        "FORWARD_PROOF", "LIVE_KEY", "CACHED_CLOSURE", "RECORD_GUARDS",
    ];
    check(src, 3, &controls, |_| assert!(EMITTED_LOCAL_CHECK.get()));
}

#[test]
fn adjacent_record_additions_replay_before_effects() {
    let source = r#"
        function Leaf(){this.init.apply(this, arguments)}
        Leaf.prototype.init=function(x,y,z){this.x=x;this.y=y;this.z=z};
        function Outer(){this.init.apply(this, arguments)}
        Outer.prototype={init:null, owner:null, ready:false, link:null, next:null, weight:0};
        Outer.prototype.init=function(){this.leaf=new M.Leaf(0,0,0)};
        var M={Leaf:Leaf,Outer:Outer};
        function make(x,p,q) {
            let o=new M.Outer();
            let weight=x*1.1;
            if(weight<0)return o;
            o.owner=p;
            o.ready=true;
            o.link=q;
            o.next=p.item;
            o.weight=weight;
            let sum=0;
            for(let i=0;i<2;++i)sum+=i;
            return o;
        }
        let old, item={}, p={item:item}, q={};
        for(let i=0;i<20;i++){new Leaf(1,2,3);new Outer()}
        for(let i=0;i<40;i++){
            let r=make(3,p,q);
            if(r.owner!==p || !r.ready || r.link!==q || r.next!==item ||
               r.weight!==3*1.1 || r===old || old && r.leaf===old.leaf)throw 1;
            old=r;
        }
        if(1/make(-0,p,q).weight!==-Infinity || !Number.isNaN(make(NaN,p,q).weight))throw 2;
        if(make(2,{item:null},null).link!==null)throw 3;
        let seen='', saved;
        Object.defineProperty(Outer.prototype,'weight',{
            set(x){seen+='w';if(this.link!==q || this.next!==item)throw 4;this.saved=x}
        });
        if(make(3,p,q).saved!==3*1.1 || seen!=='w')throw 5;
        Object.defineProperty(Outer.prototype,'ready',{
            set(b){seen+='r';if(!b||this.owner!==p)throw 6;saved=this;throw 7}
        });
        try {make(3,p,q);throw 8}catch(e){if(e!==7||seen!=='wr'||saved.link!==null)throw 9}
        Outer.prototype={init:Outer.prototype.init,set ready(x){seen+='b'}};
        if(make(3,p,q).next!==item || seen!=='wrb')throw 10;
    "#;
    check(
        source,
        5,
        &[
            "INIT_FORWARD",
            "INIT_NESTED",
            "FORWARD_CHILD",
            "FORWARD_CACHE",
            "RECORD_ADD",
            "ADD_GROUP",
            "ADD_BOX",
        ],
        |lir| assert_eq!(lir.record_additions.len(), 2),
    );
}

#[test]
fn record_link_rechecks_the_packed_tag_after_warmup() {
    use crate::arch::x86_64_slots::global::EMITTED_RECORD_LINK;
    let src = r#"
        function Rec(){ this.set.apply(this, arguments) }
        function set(x,y,z){ this.x=x||0; this.y=y||0; this.z=z||0 }
        Rec.prototype.set=set;
        var M={Rec:Rec};
        function combine(a,b) { return new M.Rec(a.x-b.x, a.y+b.y, a.z*b.z) }
        var ops={combine:combine};
        function read(box,b) { let r=ops.combine(box.arg,b); return r.x*2 + r.y*3 + r.z*4 }
        var a=new Rec(3,2,1), b=new Rec(0.1,0.2,0.3), box={arg:a};
        for(let i=0;i<20;i++) combine(a,b);
        for(let i=0;i<80;i++) if(read(box,b)!==2.9*2 + 2.2*3 + 0.3*4) throw 1;
        var hits=0;
        var last; ops.combine=function(x,y){++hits;last=x;return a};
        for(let x of [a,1,-2,0.125,-0,NaN,null,undefined,true,false,"x",7n,Symbol("s")]){
            box.arg=x;
            if(read(box,b)!==16 || !Object.is(last,x)) throw 2;
        }
        Object.defineProperty(box,'arg',{get(){++hits;return b}});
        if(read(box,b)!==16 || last!==b || hits!==15) throw 3;
        ops.combine=0;
        try { read(box,b); throw 4 } catch(e) { if(!(e instanceof TypeError)||hits!==16) throw 5 }
    "#;
    EMITTED_RECORD_LINK.set(false);
    let controls = [
        "ARITH_CALL", "INIT_FORWARD", "FORWARD_CACHE", "NUMERIC_FACTORY",
        "FACTORY_CHECKS", "INLINE_OBJECT", "RECORD_LINKS",
    ];
    check(src, 4, &controls, |_| assert!(EMITTED_RECORD_LINK.get()));
}
