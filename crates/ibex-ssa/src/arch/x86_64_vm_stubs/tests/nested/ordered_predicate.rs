use super::*;

#[test]
fn ordered_predicate_preserves_defaulted_nan_and_signed_zero() {
    let source = [FLAG_TYPES, r#"
        function evaluate(q,p){
            let n=0;
            for(let i=0;i<3;i++) n+=i*i;
            let out=q.check(p);
            if(out.ok) n+=out.value*2+3;
            return n;
        }
        var ops={diff:difference};
        var q=new Query(), r=new Alt(), p={start:new Triple(4,7,9),axis:new Triple(1,0,0)};
        for(let i=0;i<6;++i) difference(p.start,q.center).inner(p.axis);
        for(let i=0;i<7;++i) q.check(p);
        for(let i=0;i<12;++i) if(evaluate(i%3?q:r,p)!==5) throw 1;
        q.center.x=0; p.start.x=-0; p.start.z=q.center.z; q.width=1;
        p.start.y=NaN;
        if(evaluate(q,p)!==10) throw 2;
        p.start.y=Infinity;
        if(evaluate(q,p)!==5) throw 3;
        q.center.y=0; p.start.y=-0; q.width=0;
        if(evaluate(q,p)!==zeroResult) throw 4;
        let ordinary=ops, ownerReads=0;
        ops=function(){}; ops.diff=ordinary.diff;
        if(evaluate(q,p)!==zeroResult) throw 8;
        Object.defineProperty(ops,'diff',{get(){++ownerReads;throw 9}});
        try{evaluate(q,p);throw 10}catch(e){if(e!==9 || ownerReads!==1)throw 11}
        ops=ordinary;
        let reads=0;
        Object.defineProperty(p.start,'y',{get(){++reads;throw 5}});
        try{evaluate(q,p);throw 6}catch(e){if(e!==5) throw 7}
        globalThis.count=reads+ownerReads; globalThis.result=15;
    "#].concat();
    #[cfg(target_arch = "x86_64")]
    use crate::arch::x86_64_baseline::access::pairs::chains::EMITTED_ORDERED_PROJECT;
    // At width zero the two signed zeros compare equal. The inclusive
    // variants must take the true arm, even after replacing the owner.
    for (condition, zero) in [
        ("score>0", "5"),
        ("0<score", "5"),
        ("score>=0", "8"),
        ("0<=score", "8"),
    ] {
        let script = source
            .replace("score>0", condition)
            .replace("zeroResult", zero);
        #[cfg(target_arch = "x86_64")]
        EMITTED_ORDERED_PROJECT.set(false);
        check_stepped(&script, true, 2.0, 15.0, Some("evaluate"), |_| {});
        #[cfg(target_arch = "x86_64")]
        if std::env::var_os("IBEX_GC_STRESS").is_none()
            && ["DEAD_FLAG", "FLAG_REG", "PAIR_CONSTRUCT", "FORWARD_CHILD", "FORWARD_NUMBERS", "PROJECT", "ARITH_CALL", "ORDERED_PROJECT"]
                .iter().all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none())
        {
            assert!(EMITTED_ORDERED_PROJECT.get(), "{condition}");
        }
    }
}

#[cfg(target_arch = "x86_64")]
fn scan_setup() -> String {
    let types = FLAG_TYPES
        .replace("new Triple(", "new ops.Triple(")
        .replace("new Packet(", "new ops.Packet(");
    [types.as_str(), r#"
        function evaluate(p,group,skip){
            let n=0, best=new ops.Packet();
            best.value=19;
            for(let i=0;i<group.items.length;i++){
                let q=group.items[i];
                if(q!=skip){
                    let out=q.check(p);
                    if(out.ok && out.value>=0 && out.value<best.value){
                        best=out;
                        n++;
                    }
                }
            }
            best.n=n;
            return best;
        }
        var ops={diff:difference,Triple:Triple,Packet:Packet};
        var a=new Query(), b=new Query(), c=new Alt(), p={start:new Triple(4,7,9),axis:new Triple(1,0,0)};
        var group={items:[c,a,b]};
        for(let i=0;i<6;++i) difference(p.start,a.center).inner(p.axis);
        for(let i=0;i<7;++i) a.check(p);
        for(let i=0;i<5;++i) if(evaluate(p,group,i%2?c:null).value!==19)throw 1;
    "#].concat()
}

// @ref LLP 0032.002#2.4 — a primitive exclusion needs ordinary equality.
#[cfg(target_arch = "x86_64")]
#[test]
fn scan_exclusion_coercion_replaces_the_backing_once() {
    let source = [scan_setup().as_str(), r#"
        let skipped={check(){throw 11}}, winner=new Query();
        winner.width=10;
        // A numeric exclusion makes != call valueOf. It can replace
        // the array before the next iteration reads the second item.
        let conversions=0;
        let numeric={
            valueOf(){++conversions;group.items=[this,winner];return 0},
            check(){throw 15}
        };
        group.items=[numeric,skipped];
        let found=evaluate(p,group,0);
        if(conversions!==1 || found.owner!==winner || found.n!==1)throw 16;
        globalThis.count=conversions;
        globalThis.result=found.value;
    "#].concat();
    check_stepped(&source, true, 1.0, 10.0, Some("evaluate"), |_| {});
}

#[cfg(target_arch = "x86_64")]
#[test]
fn scan_factory_rechecks_constructor_after_callback_and_initial_setter() {
    use crate::arch::x86_64_baseline::access::pairs::chains::{
        EMITTED_PREPARED_STORE, EMITTED_SCAN_FACTORY, EMITTED_SCAN_PAIR, EMITTED_SCAN_RESUME,
        EMITTED_SCAN_STORE,
    };
    let source = [scan_setup().as_str(), r#"
        var calls=0, saved=group.items, seen=0;
        let skipped={check(){throw 11}}, winner=new Query();
        winner.width=10;
        group.items=[a,b,a,skipped];
        if(evaluate(p,group,skipped).value!==19)throw 12;
        group.items=[a,skipped,a,b,winner];
        let found=evaluate(p,group,skipped);
        if(found.owner!==winner || found.n!==1)throw 13;
        // The second predicate must replay its coercion once after the
        // first false result. The reservation does not commit its call.
        let coerced=0;
        winner.center.x={valueOf(){++coerced;return 1}};
        group.items=[a,winner];
        found=evaluate(p,group,null);
        if(found.owner!==winner || found.n!==1 || coerced!==1)throw 14;
        winner.center.x=1;
        // A private pair, two excluded elements, then an ordinary call.
        // Replace the entire backing and grow it before returning.
        var last={check:function(){seen++;return this}};
        var replace={check:function(){
            group.items=[a,b,c,c,this,a,b,last];
            return this;
        }};
        group.items=[a,b,c,c,replace];
        if(evaluate(p,group,c).value!==19 || seen!==1)throw 7;
        group.items=[];
        if(evaluate(p,group,null).value!==19)throw 8;
        // The slow constructor can return an unrelated object. Its
        // initial store must still invoke the setter exactly once.
        let writes=0, replacement={set value(v){writes+=v}};
        ops.Packet=function(){return replacement};
        if(evaluate(p,group,null)!==replacement || writes!==19)throw 10;
        ops.Packet=Packet;
        group.items=saved;
        function changed(){++calls;throw 9}
        c.check=function(){Packet.prototype.fill=changed;return this};
        try{evaluate(p,group,null);throw 2}catch(e){if(e!==9||calls!==1)throw 3}
        Packet.prototype.fill=fill;
        if(evaluate(p,group,c).value!==19)throw 4;
        Object.defineProperty(Packet.prototype,'value',{set(v){ops.Packet=changed}});
        try{evaluate(p,group,c);throw 5}catch(e){if(e!==9||calls!==2)throw 6}
        globalThis.count=calls;
        globalThis.result=19;
    "#].concat();
    check_record_limits(&source);
    EMITTED_SCAN_FACTORY.set(false);
    EMITTED_SCAN_RESUME.set(false);
    EMITTED_SCAN_PAIR.set(false);
    EMITTED_SCAN_STORE.set(false);
    EMITTED_PREPARED_STORE.set(false);
    check_stepped(&source, true, 2.0, 19.0, Some("evaluate"), |_| {});
    if std::env::var_os("IBEX_GC_STRESS").is_none()
        && ["DEAD_FLAG", "FLAG_REG", "FLAG_SCAN", "SCAN_EXCLUDE", "PAIR_CONSTRUCT",
            "FORWARD_CHILD", "FORWARD_NUMBERS", "PROJECT", "ARITH_CALL", "NESTED_PATH",
            "RECORD_ADD", "FORWARD_PROOF", "LIVE_KEY", "CACHED_CLOSURE", "SCAN_FACTORY"]
            .iter().all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none())
    {
        assert!(EMITTED_SCAN_FACTORY.get());
        assert_eq!(
            EMITTED_PREPARED_STORE.get(),
            std::env::var_os("IBEX_JIT_NO_SCAN_PREPARE").is_none()
                && std::env::var_os("IBEX_JIT_NO_SCAN_SHAPE").is_none()
        );
        assert_eq!(
            EMITTED_SCAN_STORE.get(),
            std::env::var_os("IBEX_JIT_NO_SCAN_SHAPE").is_none()
        );
        if std::env::var_os("IBEX_JIT_NO_RECORD_GUARDS").is_none() {
            assert!(EMITTED_SCAN_RESUME.get());
            assert_eq!(
                EMITTED_SCAN_PAIR.get(),
                std::env::var_os("IBEX_JIT_NO_SCAN_PAIR").is_none()
            );
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn secondary_scan_rechecks_inherited_flag_and_live_operands() {
    use crate::arch::x86_64_baseline::access::pairs::chains::{
        EMITTED_INITIAL_FLAG, EMITTED_SCAN_DISPATCH, SELECTED_SCAN_METHOD,
    };
    let types = FLAG_TYPES
        .replace("new Triple(", "new ops.Triple(")
        .replace("new Packet(", "new ops.Packet(")
        // Keep both callees above the usual direct method frame limit.
        .replace("out.value=this.width;", r#"
          out.value=this.width;
          let x=p.start.x, y=p.start.y, z=p.start.z, w=p.axis.x;
          out.detail=x+y+z+w;
        "#)
        .replace(
            "function Alt(){}",
            "function Alt(){this.normal=new ops.Triple(1,2,3);this.offset=1}",
        )
        .replace(
            "Alt.prototype.check=function(p){return this};Alt.prototype.ok=false;",
            r#"
       Packet.prototype.ok=false;
       Packet.prototype.value=12;
       Alt.prototype.check=function(p){
          let out=new ops.Packet();
          let d=this.normal.inner(p.axis);
          if(d==0)return out;
          let v=-(this.normal.inner(p.start)+this.offset)/d;
          if(v<=0)return out;
          out.ok=true;
          out.value=v;
          let x=p.start.x, y=p.start.y, z=p.start.z, w=p.axis.x;
          out.detail=x+y+z+w;
          return out;
       };"#,
        );
    let source=[types.as_str(),r#"
       function evaluate(p,group,skip){
           let n=0, best=new ops.Packet();
           best.value=19;
           for(let i=0;i<group.items.length;i++){
               let q=group.items[i];
               if(q!=skip){
                   let out=q.check(p);
                   if(out.ok && out.value>=0 && out.value<best.value){
                       best=out;
                       n++;
                   }
               }
           }
           best.n=n;
           return best;
       }
       var ops={diff:difference,Triple:Triple,Packet:Packet};
       var a=new Query(), c=new Alt(), p={start:new Triple(4,7,9),axis:new Triple(1,0,0)};
       var group={items:[c,a]};
       for(let i=0;i<5;++i) difference(p.start,a.center).inner(p.axis);
       for(let i=0;i<5;++i) {a.check(p);c.check(p)}
       for(let i=0;i<6;++i) if(evaluate(p,group,i%2?c:null).value!==19)throw 1;
       for(let i=0;i<5;++i) if(evaluate(p,group,a).value!==19)throw 14;
       c.offset=-50;
       if(evaluate(p,group,null).value!==5) throw 2;
       if(evaluate(p,group,a).value!==5) throw 15;
       c.offset=1;
       Packet.prototype.ok=true;
       if(evaluate(p,group,null).value!==12) throw 3;
       if(evaluate(p,group,a).value!==12) throw 16;
       Packet.prototype.ok=false;
       p.axis.x=-0;
       if(evaluate(p,group,null).value!==19)throw 4;
       p.axis.x=1;
       var count=0,saved=Triple.prototype.inner;
       Triple.prototype.inner=function(other){
           if(this!==c.normal || other!==p.axis)throw 20;
           ++count;
           throw 5;
       };
       try{evaluate(p,group,a);throw 21}catch(e){if(e!==5||count!==1)throw 22}
       count=0;
       try{evaluate(p,group,null);throw 6}catch(e){if(e!==5||count!==1)throw 7}
       Triple.prototype.inner=saved;
       Object.defineProperty(Packet.prototype,'ok',{get(){++count;throw 8}});
       try{evaluate(p,group,null);throw 9}catch(e){if(e!==8||count!==2)throw 10}
       c.offset={valueOf(){++count;throw 11}};
       try{evaluate(p,group,null);throw 12}catch(e){if(e!==11||count!==3)throw 13}
       Alt.prototype.check=function(q){
           if(this!==c || q!==p) throw 17;
           group.items=[c];
           ++count;
           return {ok:true,value:4};
       };
       if(evaluate(p,group,null).value!==4 || count!==4)throw 18;
       if(evaluate(p,group,a).value!==4 || count!==5)throw 19;
       globalThis.count=count;
       globalThis.result=19;
    "#].concat();
    EMITTED_INITIAL_FLAG.set(false);
    EMITTED_SCAN_DISPATCH.set(false);
    SELECTED_SCAN_METHOD.set(false);
    check_stepped(&source, true, 5.0, 19.0, Some("evaluate"), |_| {});
    if std::env::var_os("IBEX_GC_STRESS").is_none()
        && std::env::vars_os().all(|(k, _)| !k.to_string_lossy().starts_with("IBEX_JIT_NO_"))
    {
        assert!(EMITTED_INITIAL_FLAG.get());
        assert!(EMITTED_SCAN_DISPATCH.get());
        assert!(SELECTED_SCAN_METHOD.get());
    }
}

// @ref LLP 0032.002#2.4 — preflight can fall back before root publication.
// A smaller register window can still admit the actual factory invocation.
#[cfg(target_arch = "x86_64")]
fn check_record_limits(source: &str) {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_value::Value;
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    let code = compile_source(
        source,
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    ).unwrap();
    for (max_frames, slots) in [(12, 128), (12, 160), (16, 256)] {
        let run = |jit| {
            let mut vm = Vm::new(VmConfig {
                lockdown: false,
                max_frames,
                ..Default::default()
            }).unwrap();
            let end = vm.state.reg_stack_base.wrapping_add(slots);
            assert!(end <= vm.state.reg_stack_end);
            vm.state.reg_stack_end = end;
            if jit {
                install_runtime_jit(&mut vm, CompileConfig::default(), 4);
            }
            let root = vm.state.jit_root_sp;
            let outcome = vm.run_module_stepped(code.clone()).unwrap();
            assert!(matches!(outcome, RunOutcome::Completed(_)));
            assert_eq!(vm.state.jit_root_sp, root);
            assert_eq!(vm.get_global("count"), Value::from_f64(2.0));
            assert_eq!(vm.get_global("result"), Value::from_f64(19.0));
            vm.fuel_spent()
        };
        assert_eq!(run(true), run(false));
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn predicate_methods_reread_the_constructor_prototype_and_both_slots() {
    use crate::arch::x86_64_baseline::access::pairs::chains::EMITTED_PREDICATE_METHODS;
    let types = FLAG_TYPES
        .replace("new Triple(", "new ops.Triple(")
        .replace("new Packet(", "new ops.Packet(")
        .replace("let v=ops.diff(", "let v=ops.Triple.prototype.diff(");
    let source=[types.as_str(),r#"
        function evaluate(q,p){
            let n=0;
            for(let i=0;i<3;i++) n+=i*i;
            let out=q.check(p);
            if(out.ok) n+=out.value*2+3;
            return n;
        }
        var ops={Triple:Triple,Packet:Packet};
        Triple.prototype.diff=difference;
        var q=new Query(), r=new Alt(), p={start:new Triple(4,7,9),axis:new Triple(1,0,0)};
        for(let i=0;i<6;++i) difference(p.start,q.center).inner(p.axis);
        for(let i=0;i<7;++i) q.check(p);
        for(let i=0;i<12;++i) if(evaluate(i%3?q:r,p)!==5) throw 1;
        var seen=0, proto=Triple.prototype, inner=proto.inner;
        function changed(){ ++seen; throw 9 }
        function expect(k){
            try { evaluate(q,p); throw 2 } catch(e) { if(e!==9 || seen!==k) throw 3 }
        }
        proto.diff=changed;
        expect(1);
        proto.diff=difference;
        proto.inner=changed;
        expect(2);
        proto.inner=inner;
        Triple.prototype={set:set,inner:inner,diff:changed};
        expect(3);
        Triple.prototype=proto;
        if(evaluate(q,p)!==5) throw 4;
        Object.defineProperty(proto,'diff',{get:changed});
        expect(4);
        globalThis.count=seen; globalThis.result=5;
    "#].concat();
    EMITTED_PREDICATE_METHODS.set(false);
    check_stepped(&source, true, 4.0, 5.0, Some("evaluate"), |_| {});
    if std::env::var_os("IBEX_GC_STRESS").is_none()
        && std::env::vars_os().all(|(k, _)| !k.to_string_lossy().starts_with("IBEX_JIT_NO_"))
    {
        assert!(EMITTED_PREDICATE_METHODS.get());
    }
}
