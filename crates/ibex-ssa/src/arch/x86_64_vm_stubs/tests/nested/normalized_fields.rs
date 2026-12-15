use crate::{CompileConfig, driver_jit::install_runtime_jit};
use ibex_compile::{CompileOptions, compile_source};
use ibex_value::Value;
use ibex_vm::{RunOutcome, Vm, VmConfig};

const TRIPLES: &str = r#"
        function Triple(){this.set.apply(this,arguments)}
        function set(x,y,z){this.x=x||0;this.y=y||0;this.z=z||0}
        function delta(a,b){return new Triple(a.x-b.x,a.y-b.y,a.z-b.z)}
        Triple.prototype={set:set,delta:delta};
        Triple.prototype.length3=function(){
            return Math.sqrt(this.x*this.x + this.y*this.y + this.z*this.z)
        };
        Triple.prototype.unit=function(){
            let n=this.length3();
            return new Triple(this.x/n,this.y/n,this.z/n)
        };
"#;

const EVALUATE: &str = r#"
        function evaluate(p,q){
            let value=0;
            for(let j=0;j<4;++j) value+=j*j;
            let u=ops.delta(p.a,p.b).unit();
            let w=Triple.prototype.delta(p.c,q.d).unit();
            let v=Triple.prototype.delta(w,u).unit();
            value+=v.x+v.y*2+v.z*3+v.x*v.x+v.y*v.y+v.z*v.z+v.x*v.y+v.y*v.z;
            return value;
        }
"#;

const INPUTS: &str = r#"
        var p={a:new Triple(4,7,9),b:new Triple(1,2,3),c:new Triple(8,4,11),d:new Triple(3,1,1)};
        var hits=0,q=p,ops={delta:delta};
        for(let i=0;i<9;++i) Triple.prototype.delta(p.a,p.b).unit();
"#;

pub(super) fn setup() -> String {
    [TRIPLES, EVALUATE, INPUTS].concat()
}

#[test]
fn normalized_fields_follow_all_operands_and_replay_getters_and_coercions() {
    let mut source = setup();
    source.push_str("function mixed(a,b){return new Triple(a.x*b.x,a.y+b.y,a.z-b.z)}");
    source.push_str(
        &EVALUATE
            .replace("evaluate(", "reverse(")
            .replace("delta(w,u)", "delta(u,w)"),
    );
    source.push_str(&EVALUATE.replace("evaluate(", "different("));
    source.push_str(
        r#"
        function normalize(x,y,z) {
            let n=Math.sqrt(x*x+y*y+z*z);
            return [x/n||0,y/n||0,z/n||0];
        }
        function reference(){
            let u=normalize(p.a.x-p.b.x,p.a.y-p.b.y,p.a.z-p.b.z);
            let w=normalize(p.c.x-q.d.x,p.c.y-q.d.y,p.c.z-q.d.z);
            let [x,y,z]=normalize(w[0]-u[0],w[1]-u[1],w[2]-u[2]);
            return 14+(x+y*2+z*3+x*x+y*y+z*z+x*y+y*z);
        }
        function score(v) {
            let [x,y,z]=v;
            return 14+(x+y*2+z*3+x*x+y*y+z*z+x*y+y*z);
        }
        let u=normalize(3,5,6),w=normalize(5,3,10);
        let back=score(normalize(u[0]-w[0],u[1]-w[1],u[2]-w[2]));
        u=normalize(4,9,6);w=normalize(24,5,10);
        let other=score(normalize(w[0]*u[0],w[1]+u[1],w[2]-u[2]));
        let forward=reference();
        for(let i=0;i<24;++i){
            ops.delta=delta;Triple.prototype.delta=delta;
            for(let repeat=0;repeat<2;++repeat) if(!Object.is(evaluate(p,q),forward))throw 111;
            for(let repeat=0;repeat<2;++repeat) if(!Object.is(reverse(p,q),back))throw 112;
            ops.delta=mixed;Triple.prototype.delta=mixed;
            for(let repeat=0;repeat<2;++repeat) if(!Object.is(different(p,q),other))throw 113;
        }
        ops.delta=delta;Triple.prototype.delta=delta;
        let count=0;
        function check(){ if(!Object.is(evaluate(p,q),reference()))throw count; ++count; }
        for(let i=0;i<32;++i)check();
        for(const who of ['a','b','c','d']){
            for(const dim of ['x','y','z']){
                let old=p[who][dim];
                for(const v of [3.125,-7.75,21,-0]){
                    p[who][dim]=v;check();check();
                }
                p[who][dim]=old;check();
            }
        }
        let ax=p.a.x,bx=p.b.x;
        p.a.x=-0;p.b.x=0;check();check();
        if(1/p.a.x!==-Infinity)throw 114;
        p.a.x=ax;p.b.x=bx;
        let old=p.c, reads=0;
        Object.defineProperty(p,'c',{configurable:true,get(){++reads;return old}});
        check();check();
        Object.defineProperty(p,'c',{configurable:true,writable:true,value:old});
        let d=p.d.x, calls=0;
        p.d.x={valueOf(){++calls;return -5.125}};
        check();p.d.x=d;check();
        let last=p.d.z;
        p.d.z={valueOf(){++calls;return last}};
        check();check();p.d.z=last;check();
        globalThis.count=count;
        globalThis.result=reads+calls;
    "#,
    );
    let bc = compile_source(
        &source,
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    for step in [127, u64::MAX] {
        let run = |jit| {
            let mut vm = Vm::new(VmConfig {
                lockdown: false,
                fuel_budget: step,
                ..Default::default()
            })
            .unwrap();
            if jit {
                install_runtime_jit(&mut vm, CompileConfig::default(), 4);
            }
            let mut stops = vec![];
            let mut outcome = vm.run_module_stepped(bc.clone()).unwrap();
            while matches!(outcome, RunOutcome::OutOfFuel) {
                assert!(stops.len() < 200);
                stops.push(vm.fuel_spent());
                outcome = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(outcome, RunOutcome::Completed(_)));
            assert_eq!(vm.get_global("count"), Value::from_f64(149.0));
            assert_eq!(vm.get_global("result"), Value::from_f64(14.0));
            stops.push(vm.fuel_spent());
            stops
        };
        assert_eq!(run(true), run(false));
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn normalized_fields_publish_the_live_recipe() {
    if std::env::vars_os().any(|(key, _)| key.to_string_lossy().starts_with("IBEX_JIT_NO_")) {
        return;
    }
    for (fields, join, expected) in [
        ("a.x-b.x,a.y-b.y,a.z-b.z", "w,u", 40),
        ("a.x-b.x,a.y-b.y,a.z-b.z", "u,w", 13),
        ("a.x*b.x,a.y+b.y,a.z-b.z", "w,u", 46),
    ] {
        let source = setup()
            .replace("a.x-b.x,a.y-b.y,a.z-b.z", fields)
            .replace("delta(w,u)", &format!("delta({join})"))
            + "for(let i=0;i<80;i++) evaluate(p,q);";
        let bc = compile_source(
            &source,
            &CompileOptions {
                is_script: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            ..Default::default()
        })
        .unwrap();
        install_runtime_jit(&mut vm, CompileConfig::default(), 4);
        vm.run_module(bc).unwrap();
        if !vm.heap.gc_stress {
            assert!(
                vm.state
                    .normalized_fields
                    .iter()
                    .any(|r| r.generation != 0 && r.operations == expected),
                "missing recipe {expected}"
            );
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn normalization_across_a_lookup_preserves_the_original_call_order() {
    let source = [
        TRIPLES,
        r#"
        function Wrap(v){this.value=v}
        function Other(v){this.value=v; this.other=true}
        var holders={box:{wrap:Wrap}};
        function make(a,b){
            let t=0;
            for(let j=0;j<4;++j)t+=j;
            let difference=Triple.prototype.delta(a,b);
            return new holders.box.wrap(difference.unit());
        }
        let a=new Triple(4,7,9), b=new Triple(1,2,3);
        for(let i=0;i<24;++i) Triple.prototype.delta(a,b).unit();
        for(let i=0;i<128;++i){
            let v=make(a,b);
            if(!(v instanceof Wrap) || v.value.x<=0 || v.value.z<=v.value.x)throw 1;
        }
        let events='', ordinary=Triple.prototype.delta;
        Triple.prototype.delta=function(a,b){
            events+='d'; holders.box.wrap=Other; return ordinary(a,b)
        };
        let changed=make(a,b);
        if(!changed.other || events!=='d')throw 2;
        Triple.prototype.delta=ordinary;
        holders.box.wrap=Wrap;
        a.x={valueOf(){events+='x'; holders.box.wrap=Other; return 4}};
        if(!make(a,b).other || events!=='dx')throw 3;
        a.x=4;
        let unit=Triple.prototype.unit;
        Object.defineProperty(holders.box,'wrap',{configurable:true,get(){
            events+='w';
            Triple.prototype.unit=function(){events+='u'; return unit.call(this)};
            return Wrap;
        }});
        if(!(make(a,b) instanceof Wrap) || events!=='dxwu')throw 4;
        Object.defineProperty(holders.box,'wrap',{configurable:true,writable:true,value:Wrap});
        Triple.prototype.unit=function(){holders.box.wrap=Other;return unit.call(this)};
        if(!(make(a,b) instanceof Wrap) || holders.box.wrap!==Other)throw 7;
        Triple.prototype.unit=unit;
        function retained(a,b){
            let diff=Triple.prototype.delta(a,b);
            let result=new holders.box.wrap(diff.unit());
            return [diff,result];
        }
        for(let i=0;i<32;++i){
            let both=retained(a,b);
            if(both[0].x!==3 || !(both[1] instanceof Other))throw 8;
        }
        let sentinel={};
        Triple.prototype.delta=function(){events+='t'; throw sentinel};
        try {make(a,b);throw 5} catch(e){if(e!==sentinel)throw e}
        if(events!=='dxwut')throw 6;
        globalThis.finished=1;
    "#,
    ]
    .concat();
    for input in [
        &source,
        &source.replace("var holders=", "globalThis.holders="),
    ] {
        let bc = compile_source(
            input,
            &CompileOptions {
                is_script: true,
                ..Default::default()
            },
        )
        .unwrap();
        for grant in [257, u64::MAX] {
            let run = |jit| {
                let mut vm = Vm::new(VmConfig {
                    lockdown: false,
                    fuel_budget: grant,
                    ..Default::default()
                })
                .unwrap();
                if jit {
                    install_runtime_jit(&mut vm, CompileConfig::default(), 4);
                }
                let mut stops = vec![];
                let mut outcome = vm.run_module_stepped(bc.clone()).unwrap();
                while matches!(outcome, RunOutcome::OutOfFuel) {
                    assert!(stops.len() < 200);
                    stops.push(vm.fuel_spent());
                    outcome = vm.resume_with_fuel(grant).unwrap();
                }
                assert!(matches!(outcome, RunOutcome::Completed(_)), "{outcome:?}");
                assert_eq!(vm.get_global("finished"), Value::from_f64(1.0));
                stops.push(vm.fuel_spent());
                stops
            };
            assert_eq!(run(false), run(true));
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[test]
fn normalization_keeps_the_allocation_selected_by_the_warmed_callee() {
    // @ref LLP 0032.002#2.4 — a matching numeric method can have a different allocation path.
    let source = [
        TRIPLES,
        r#"
        function Wrap(v){this.value=v}
        var holders={box:{wrap:Wrap}};
        function make(a,b){
            let t=0; for(let j=0;j<4;++j)t+=j;
            let difference=Triple.prototype.delta(a,b);
            return new holders.box.wrap(difference.unit());
        }
        let a=new Triple(4,7,9), b=new Triple(1,2,3);
        let original=Triple;
        function Alternate(x,y,z){this.x=x||0;this.y=y||0;this.z=z||0}
        Triple=Alternate;
        for(let i=0;i<400;++i)a.unit();
        Triple=original;
        for(let i=0;i<24;++i)Triple.prototype.delta(a,b).unit();
        for(let i=0;i<128;++i)make(a,b);
        globalThis.direction=make(a,b).value;
    "#,
    ]
    .concat();
    let bc = compile_source(
        &source,
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let run = |jit| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            ..Default::default()
        })
        .unwrap();
        if jit {
            install_runtime_jit(&mut vm, CompileConfig::default(), 4);
        }
        vm.run_module(bc.clone()).unwrap();
        let receiver = vm.get_global("direction").as_ptr().unwrap();
        // SAFETY: the live global roots this object and no allocation intervenes.
        let header = unsafe {
            vm.heap
                .ptr_to_raw(receiver)
                .cast::<ibex_heap::CellHeader>()
                .read()
        };
        assert_eq!(header.kind(), Some(ibex_heap::CellKind::Object));
        let fields = [0, 1, 2].map(|i| ibex_vm::object::read_own_slot(&vm, receiver, i));
        (header.aux(), fields, vm.fuel_spent())
    };
    let expected = run(false);
    let actual = run(true);
    // The interpreter learns four slots. Forwarding through the JIT
    // starts with twelve even when the fields and charge agree.
    if std::env::var_os("IBEX_GC_STRESS").is_none() {
        assert_eq!(expected.0, 4);
        assert_eq!(actual.0, 12);
    }
    assert_eq!((actual.1, actual.2), (expected.1, expected.2));
}
