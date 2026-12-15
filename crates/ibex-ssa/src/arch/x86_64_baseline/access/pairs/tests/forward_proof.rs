use super::*;
use ibex_bc::{DecodedOp, Opcode, decode_all};

#[test]
fn forward_proof_observes_an_unversioned_write_to_its_method_slot() {
    // Keep an ordinary holder in a verified local register after it becomes
    // a prototype. PutOwnBySlot can replace its inline values without a
    // shape change, prototype-epoch advance, or runtime call.
    let src = r#"
        function V(){this.init.apply(this,arguments)}
        function init(x,y,z){this.x=x||0;this.y=y||0;this.z=z||0}
        function alternate(x,y,z){this.x=74;this.y=71;this.z=12}
        function make(x,y,z){return new V(x*2,y*2,z*2)}
        function run(){
          const p={init:init,unused:1}; V.prototype=p;
          for(let i=0;i<200;i++){new V(1,2,3);make(0.55,1.1,0.55)}
          let replacement=alternate;
          p.init=replacement;
          p.unused=replacement;
          if(make(0.55,1.1,0.55).x!==74)throw 9;
        } run();
    "#;
    let mut bc = compile_source(
        src,
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let view = ibex_bc::verify_module_header(&bc).unwrap();
    let meta = view.function_meta(5).unwrap();
    let code = decode_all(view.function_code(&meta).unwrap()).unwrap();
    let (offset, obj, val) = code
        .windows(2)
        .find_map(|pair| {
            let [a, b] = pair else { return None };
            let (
                DecodedOp::PutById { obj, val, .. },
                DecodedOp::PutById {
                    obj: bobj,
                    val: bval,
                    ..
                },
            ) = (a.op, b.op)
            else {
                return None;
            };
            (a.opcode == Opcode::PutById8
                && b.opcode == Opcode::PutById8
                && obj == bobj
                && val == bval)
                .then_some((
                    view.header.code_off as usize + meta.code_off as usize + a.pc,
                    obj,
                    val,
                ))
        })
        .unwrap();
    bc[offset..offset + 10].copy_from_slice(&[
        Opcode::PutOwnBySlot as u8,
        obj,
        0,
        val,
        Opcode::PutOwnBySlot as u8,
        obj,
        1,
        val,
        Opcode::Jmp8 as u8,
        2,
    ]);
    let run = |jit| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            ..Default::default()
        })
        .unwrap();
        vm.heap.gc_stress = false;
        vm.state.gc_stress = 0;
        if jit {
            crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 4);
        }
        vm.run_module(bc.clone()).unwrap();
        if jit
            && [
                "FORWARD_PROOF",
                "FORWARD_NUMBERS",
                "FORWARD_CACHE",
                "RECORD_MATH",
                "FORWARD_PAIR",
            ]
            .iter()
            .all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none())
        {
            assert!(
                vm.state
                    .forward_proofs
                    .iter()
                    .any(|entry| entry.constructor != 0 && entry.method != 0)
            );
        }
        vm.fuel_spent()
    };
    assert_eq!(run(true), run(false));
}

#[test]
fn forward_proof_observes_replaced_storage_and_method_links() {
    let source = r#"
        function V(){this.init.apply(this,arguments)}
        function init(x,y,z){this.x=x||0;this.y=y||0;this.z=z||0}
        V.prototype.init=init;
        function make(x,y,z){return new V(x*2,y*2,z*2)}
        function warm(){for(let i=0;i<28;i++){new V(1,2,3);make(0.55,1.1,0.55)}}
        const first=V.prototype, sibling={init:init,mark:73};
        warm();V.prototype=sibling;
        if(make(1,2,3).mark!==73)throw 1;
        Object.defineProperty(V,'prototype',{value:first});warm();
        const override=function(dst,args){dst.x=19};
        Object.defineProperty(init,'apply',{get(){return override},configurable:true});
        if(make(1,2,3).x!==19)throw 2;
        delete init.apply;warm();
        Object.setPrototypeOf(init,{apply:override});
        if(make(1,2,3).x!==19)throw 3;
        Object.setPrototypeOf(init, Function.prototype);warm();
        const saved=Function.prototype.apply;
        Function.prototype.apply=override;
        const x=make(1,2,3).x;Function.prototype.apply=saved;
        if(x!==19)throw 4;
        let hits=0;
        Object.defineProperty(first,'init',{get(){++hits;return init},configurable:true});
        if(make(1,2,3).x!==2 || hits!==1)throw 5;
    "#;
    check(
        source,
        3,
        &[
            "FORWARD_PROOF",
            "FORWARD_NUMBERS",
            "FORWARD_CACHE",
            "RECORD_MATH",
        ],
        |_| {},
    );
}

#[test]
fn forward_proof_sees_host_same_slot_writes_and_generation_rollover() {
    use ibex_value::Value;
    let src = r#"
        function V(){this.init.apply(this,arguments)}
        function init(x,y,z){this.x=x||0;this.y=y||0;this.z=z||0}
        function alternate(x,y,z){this.x=74;this.y=71;this.z=12}
        function make(x,y,z){return new V(x*2,y*2,z*2)}
        V.prototype={init:init,extra:1};
        Object.defineProperty(globalThis,"readV",{get(){return V},configurable:true});
        globalThis.savedV=readV;
        globalThis.hostSaved=function(x,y,z){return new savedV(x*2,y*2,z*2)};
        globalThis.hostMake=make;globalThis.holder=V.prototype;
        globalThis.hostBatch=function(){for(let j=0;j<100;j++){make(0.55,1.1,0.55);hostSaved(0.55,1.1,0.55)}};
        globalThis.originalInit=init;globalThis.otherInit=alternate;
        for(let i=0;i<200;i++){new V(1,2,3);make(0.55,1.1,0.55)}
    "#;
    let bc = compile_source(
        src,
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let run = |native| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            ..Default::default()
        })
        .unwrap();
        vm.heap.gc_stress = false;
        vm.state.gc_stress = 0;
        if native {
            crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 4);
        }
        vm.run_module(bc.clone()).unwrap();
        vm.collect_minor().unwrap();
        for (i, (binding, want)) in [
            ("otherInit", 74.),
            ("originalInit", 1.1),
            ("otherInit", 74.),
            ("originalInit", 1.1),
        ]
        .into_iter()
        .enumerate()
        {
            let batch = vm.get_global("hostBatch");
            vm.call_value(batch, Value::UNDEFINED, &[]).unwrap();
            let o = vm.get_global("holder").as_ptr().unwrap();
            let value = vm.get_global(binding);
            let epoch = vm.state.forward_proof_generation;
            ibex_vm::object::write_own_slot(&mut vm, o, 0, value).unwrap();
            assert_eq!(epoch, vm.state.forward_proof_generation);
            if i == 1 {
                vm.state.forward_proof_generation = u32::MAX;
                vm.collect_minor().unwrap();
                assert_ne!(vm.state.forward_proof_generation, 0);
            } else if i == 2 {
                vm.collect_major().unwrap();
            }
            let g = vm.get_global(if i < 2 { "hostMake" } else { "hostSaved" });
            let out = vm
                .call_value(
                    g,
                    Value::UNDEFINED,
                    &[
                        Value::from_f64(0.55),
                        Value::from_f64(1.1),
                        Value::from_f64(0.55),
                    ],
                )
                .unwrap();
            let atom = vm.roots.atoms.lookup("x").unwrap();
            assert_eq!(
                ibex_vm::object::get_prop_by_atom(&mut vm, out, atom).as_f64(),
                Some(want)
            );
        }
        vm.fuel_spent()
    };
    assert_eq!(run(false), run(true));
}

#[test]
fn forward_proof_distinguishes_another_modules_same_numbered_function() {
    use ibex_value::Value;
    let source = r#"
        function V() { this.init.apply(this, arguments) }
        function init(x,y,z) { this.x=x||0; this.y=y||0; this.z=z||0 }
        V.prototype={init:init};
        globalThis.sameProto=V.prototype;
        globalThis.box={ctor:V};
        globalThis.original=V;
        function make(x,y,z) { return new box.ctor(x*2,y*2,z*2) }
        globalThis.result=function(){try{return make(0.55,1.1,0.55).x}catch(e){return -1}};
        globalThis.swap=function(other){
            for(let i=0;i<80;i++){
                new V(1,2,3);
                if(make(0.55,1.1,0.55).x!==1.1)throw 1;
            }
            box.ctor=other;
            if(make(0.55,1.1,0.55).x!==919)throw 2;
            box.ctor=V;
            for(let i=0;i<80;i++)if(make(0.55,1.1,0.55).x!==1.1)throw 3;
            box.ctor=box;
            if(result()!==-1)throw 4;
            box.ctor=V;
            return make(0.55,1.1,0.55).x;
        };
        for (let i=0;i<200;i++){new V(1,2,3); make(0.55,1.1,0.55)}
    "#;
    let other = r#"
        function Other(x,y,z){this.x=919;this.y=34;this.z=5}
        Other.prototype=sameProto;
        globalThis.foreign=Other;
        new Other(1,2,3);
    "#;
    let compile = |src| {
        compile_source(
            src,
            &CompileOptions {
                is_script: true,
                ..Default::default()
            },
        )
        .unwrap()
    };
    let run = |native| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            ..Default::default()
        })
        .unwrap();
        vm.heap.gc_stress = false;
        vm.state.gc_stress = 0;
        if native {
            crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 4);
        }
        vm.run_module(compile(source)).unwrap();
        vm.run_module(compile(other)).unwrap();
        let orig = vm.get_global("original").as_ptr().unwrap();
        let other = vm.get_global("foreign").as_ptr().unwrap();
        // Both independently compiled modules assign id 1 to their first declaration.
        unsafe {
            let shape = |v| &*vm.heap.ptr_to_raw(v).cast::<ibex_heap::ClosureCell>();
            assert_eq!(shape(orig).header.extra, shape(other).header.extra);
            assert_ne!(shape(orig).module_id, shape(other).module_id);
        }
        // Host calls invalidate weak offsets. Perform both replacements
        // in one guest activation as well as across the host boundary.
        let swap = vm.get_global("swap");
        let foreign = vm.get_global("foreign");
        let result = vm.call_value(swap, Value::UNDEFINED, &[foreign]).unwrap();
        assert_eq!(result.as_f64(), Some(1.1));
        if native
            && vm.state.forward_layout_keys_enabled()
            && [
                "FORWARD_PROOF",
                "FORWARD_NUMBERS",
                "FORWARD_CACHE",
                "RECORD_MATH",
                "FORWARD_PAIR",
                "CACHED_CLOSURE",
            ]
            .iter()
            .all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none())
        {
            let engine = crate::driver_jit::JitEngine::for_vm(&vm).unwrap();
            assert!(engine.forward_identities.issued() > 0);
        }
        for (i, (binding, want)) in [
            ("original", 1.1),
            ("foreign", 919.),
            ("box", -1.),
            ("original", 1.1),
            ("foreign", 919.),
        ]
        .into_iter()
        .enumerate()
        {
            if i == 3 {
                vm.state.forward_proof_generation = u32::MAX;
                vm.collect_major().unwrap();
            }
            let holder = vm.get_global("box").as_ptr().unwrap();
            let value = vm.get_global(binding);
            ibex_vm::object::write_own_slot(&mut vm, holder, 0, value).unwrap();
            let result = vm.get_global("result");
            let v = vm.call_value(result, Value::UNDEFINED, &[]).unwrap();
            assert_eq!(v.as_f64(), Some(want));
        }
        vm.fuel_spent()
    };
    assert_eq!(run(true), run(false));
}

#[test]
fn pair_proof_rechecks_prototype_and_inherited_setters() {
    let source = r#"
        function Pair(x,y){this.x=x;this.y=y}
        function make(x,y){
            if (x*x*0.5+1>5000) return null;
            return new Pair(x,y);
        }
        let a=Pair.prototype,b={tag:9},value={};
        for(let i=0;i<48;++i){
            let v=make(i+0.5,value);
            if(v.x!==i+0.5 || v.y!==value)throw 1;
        }
        Pair.prototype=b;
        for(let i=0;i<32;++i){
            let v=make(3.75,value);
            if(v.tag!==9 || Object.getPrototypeOf(v)!==b)throw 2;
        }
        Pair.prototype=a;
        if(Object.getPrototypeOf(make(0.5,value))!==a)throw 3;
        let calls=0;
        Object.defineProperty(a,"y",{set(v){++calls;throw v}});
        try{make(0.25,value);throw 4}catch(e){if(e!==value || calls!==1)throw 5}
    "#;
    check(
        source,
        2,
        &[
            "PAIR_BOX",
            "PAIR_CONSTRUCT",
            "INIT_DIRECT",
            "DIRECT_PAIR",
            "NUMERIC_FACTORY",
        ],
        |lir| assert!(!lir.pairs.is_empty()),
    );
}
