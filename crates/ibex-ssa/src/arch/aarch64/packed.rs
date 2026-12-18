//! @ref LLP 0032.003#2.2 — packed doubles use an exact index and a live backing.
use super::*;

impl Arm64Emitter<'_> {
    pub(super) fn guard_packed(&mut self, dst: ValId, val: ValId, deopt: u32, values: bool) {
        let miss = self.alloc_deopt_stub(deopt);
        self.load_gp(X_SCR0, val);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_imm64(X_SCR1, VAL_PTAG_MASK);
        a.and_x(X_SCR2, X_SCR0, X_SCR1);
        a.mov_imm64(X_SCR1, VAL_PTAG_OBJECT);
        a.cmp_x(X_SCR2, X_SCR1);
        a.b_cond(ArmCond::Ne, miss);
        a.mov_w(X_SCR2, X_SCR0);
        a.add_x(X_SCR2, X_CAGE, X_SCR2);
        a.ldr_w(X_SCR1, X_SCR2, 0);
        const { assert!(ibex_heap::ElementsKind::PackedDouble as u32 == 0) }
        a.mov_imm64(
            X_SCR3,
            u64::from(0xffff_00ff | C_FLAG_ARRAY_HAS_INDEX_PROPS),
        );
        a.and_w(X_SCR1, X_SCR1, X_SCR3);
        if values {
            // @ref LLP 0032.003#2.1 — ArrOrTaLen is a signed i32.
            let tag = u32::from(CELL_ARRAY) | ((ibex_heap::ElementsKind::PackedValues as u32) << 16);
            a.mov_imm64(X_SCR3, u64::from(tag));
            a.cmp_w(X_SCR1, X_SCR3);
            a.b_cond(ArmCond::Ne, miss);
            a.ldr_w(X_SCR1, X_SCR2, 4);
            a.cmp_w_imm(X_SCR1, 0);
            a.b_cond(ArmCond::Lt, miss);
        } else {
            a.cmp_w_imm(X_SCR1, u32::from(CELL_ARRAY));
            a.b_cond(ArmCond::Ne, miss);
        }
        self.store_gp(dst, X_SCR0);
    }

    // @ref LLP 0032.003#2.1 — the logical length may exceed the initialized backing.
    pub(super) fn packed_value(&mut self, dst: ValId, arr: ValId, idx: ValId, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        self.backing(arr, false, miss);
        self.load_gp(X_SCR1, idx);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.ldr_w(X_SCR3, X_SCR0, 4);
        a.cmp_w(X_SCR1, X_SCR3);
        a.b_cond(ArmCond::Cs, miss);
        a.ldr_w(X_SCR3, X_SCR2, SVA_OFF_LEN as u32);
        a.cmp_w(X_SCR1, X_SCR3);
        a.b_cond(ArmCond::Cs, miss);
        a.mov_w(X_SCR1, X_SCR1);
        a.add_x_lsl(X_SCR2, X_SCR2, X_SCR1, 2);
        a.ldr_w(X_SCR0, X_SCR2, SVA_OFF_DATA as u32);
        self.unpack_present(miss);
        #[cfg(test)]
        VALUE_READ.set(true);
        self.store_gp(dst, X_SCR0);
    }

    // After the packed array guard, leave the live array in SCR0 and
    // its current backing in SCR2. A callback can replace the storage.
    fn backing(&mut self, arr: ValId, store: bool, miss: Label) {
        self.load_gp(X_SCR0, arr);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_w(X_SCR0, X_SCR0);
        a.add_x(X_SCR0, X_CAGE, X_SCR0);
        if store {
            a.ldr_w(X_SCR2, X_SCR0, 0);
            a.mov_imm64(
                X_SCR3,
                u64::from(C_FLAG_FROZEN | C_FLAG_ARRAY_HAS_INDEX_PROPS),
            );
            a.and_w(X_SCR2, X_SCR2, X_SCR3);
            a.cbnz_w(X_SCR2, miss);
        }
        a.ldr_w(X_SCR2, X_SCR0, ARR_OFF_STORAGE as u32);
        a.cbz_w(X_SCR2, miss);
        a.add_x(X_SCR2, X_CAGE, X_SCR2);
    }

    pub(super) fn guard_storage(&mut self, dst: ValId, arr: ValId, writable: bool, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        self.backing(arr, writable, miss);
        let mut a = Arm64Asm::new(&mut self.buf);
        // Leave room for one increment after a successful access.
        a.ldr_w(X_SCR3, X_SCR2, DA_OFF_LEN as u32);
        a.cmp_w_imm(X_SCR3, 0);
        a.b_cond(ArmCond::Lt, miss);
        self.store_gp(dst, X_SCR2);
    }

    pub(super) fn guard_seed(&mut self, dst: ValId, val: ValId, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        self.exact_seed(val, miss);
        self.store_gp(dst, X_SCR0);
    }

    pub(super) fn exact_seed(&mut self, val: ValId, miss: Label) {
        self.load_fp(D_SCR0, val);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.fcvtzs_x_d(X_SCR0, D_SCR0);
        a.mov_w(X_SCR0, X_SCR0);
        a.scvtf_d_w(D_SCR1, X_SCR0);
        // Bit equality rejects -0 as well as NaNs and fractions.
        a.fmov_x_d(X_SCR1, D_SCR0);
        a.fmov_x_d(X_SCR2, D_SCR1);
        a.cmp_x(X_SCR1, X_SCR2);
        a.b_cond(ArmCond::Ne, miss);
        a.mov_imm64(X_SCR1, i32::MAX as u64);
        a.cmp_w(X_SCR0, X_SCR1);
        a.b_cond(ArmCond::Eq, miss);
    }

    pub(super) fn packed_element(
        &mut self,
        arr: ValId,
        idx: ValId,
        val: ValId,
        deopt: u32,
        store: bool,
    ) {
        let miss = self.alloc_deopt_stub(deopt);
        match self.hir.inst(arr).op {
            HirOp::GuardPackedDoubleArr { .. } => self.backing(arr, store, miss),
            HirOp::GuardDoubleStorage { writable, .. } if !store || writable => {
                self.load_gp(X_SCR2, arr);
            }
            _ => {
                Arm64Asm::new(&mut self.buf).b(miss);
                return;
            }
        }
        #[cfg(test)]
        EMITTED.set(EMITTED.get() | if store { 2 } else { 1 });
        self.load_gp(X_SCR1, idx);
        if store {
            self.load_fp(D_SCR0, val);
        }
        let mut a = Arm64Asm::new(&mut self.buf);
        a.ldr_w(X_SCR3, X_SCR2, DA_OFF_LEN as u32);
        a.cmp_w(X_SCR1, X_SCR3);
        a.b_cond(ArmCond::Cs, miss);
        a.mov_w(X_SCR1, X_SCR1);
        a.add_x_lsl(X_SCR2, X_SCR2, X_SCR1, 3);
        if store {
            let ordered = a.buf.new_label();
            a.fmov_x_d(X_SCR0, D_SCR0);
            a.fcmp_d(D_SCR0, D_SCR0);
            a.b_cond(ArmCond::Vc, ordered);
            a.mov_imm64(X_SCR0, VAL_CANONICAL_NAN);
            a.buf.bind(ordered);
            a.str_x(X_SCR0, X_SCR2, DA_OFF_DATA as u32);
        } else {
            a.ldr_d(D_SCR0, X_SCR2, DA_OFF_DATA as u32);
            self.store_fp(val, D_SCR0);
        }
    }
}

#[cfg(test)]
thread_local! {
    static VALUE_READ: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    use std::sync::{Arc, Mutex};

    pub(in super::super) fn run(src: &str, step: u64, jit: bool) -> (String, Vec<u64>) {
        run_checked(src, step, jit, |_| {})
    }

    fn run_checked(src: &str, step: u64, jit: bool, check: impl FnOnce(&Vm)) -> (String, Vec<u64>) {
        let code = ibex_compile::compile_source(
            src,
            &ibex_compile::CompileOptions {
                is_script: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: step,
            ..Default::default()
        })
        .unwrap();
        let result = Arc::new(Mutex::new(String::new()));
        let log = result.clone();
        vm.print_sink = Some(Box::new(move |s| log.lock().unwrap().push_str(s)));
        if jit {
            EMITTED.set(0);
            install_runtime_jit(
                &mut vm,
                CompileConfig {
                    verify_always: true,
                    clobber_dead: true,
                    ..Default::default()
                },
                4,
            );
        }
        let roots = vm.state.jit_root_sp;
        let exhaust = jit && step == 19;
        if exhaust {
            assert!(!roots.is_null());
            vm.state.jit_root_end = roots;
        }
        let mut outcome = vm.run_module_stepped(code).unwrap();
        let mut pauses = Vec::new();
        while matches!(outcome, RunOutcome::OutOfFuel) {
            pauses.push(vm.fuel_spent());
            assert!(pauses.len() < 5000);
            outcome = vm.resume_with_fuel(step).unwrap();
        }
        assert!(matches!(outcome, RunOutcome::Completed(_)));
        if jit {
            assert_eq!(roots, vm.state.jit_root_sp);
        }
        pauses.push(vm.fuel_spent());
        check(&vm);
        (result.lock().unwrap().clone(), pauses)
    }

    // @ref LLP 0032.003#2.3 — exercise dispatch while the JIT is warming.
    #[cfg(target_os = "macos")]
    #[test]
    fn literal_owners_survive_collection_mutation_and_snapshot() {
        use ibex_heap::{ArrayCell, ElementsKind, ObjectCell};
        use ibex_value::Value;
        use ibex_vm::{restore_snapshot, save_snapshot};

        let src = r#"
          var a,b,c,p,q;
          function array() { return [-268435456,0,1,2,268435455] }
          function pair(x,y) { return {x:x,y:y} }
          function build(f,g) {
            f(); f();
            let first=f(), second=f(), third=f();
            a=first; b=second; c=third;
            p=g(0.5,a); q=g(a,b);
          }
          build(array,pair);
          function edit() { a.pop(); b[3]={key:7}; p.z=3; q.z=8; p.u=2; q.u=4 }
          function check() {
            a.length=5;
            return a!==b && a!==c && c!==b && !(4 in a) && b[3].key===7 &&
              c[3]===2 && c[4]===268435455 && c[0]===-268435456 && p.x===0.5 &&
              q.x===a && p.y===a && q.y===b && p.z===3 && q.z===8 && p.u+q.u===6;
          }
        "#;
        let code = ibex_compile::compile_source(
            src,
            &ibex_compile::CompileOptions {
                is_script: true,
                ..Default::default()
            },
        )
        .unwrap();
        let config = || VmConfig {
            lockdown: false,
            ..Default::default()
        };
        let storage = |vm: &mut Vm, name| {
            let ptr = vm.get_global(name).as_ptr().unwrap();
            // SAFETY: build assigned array literals. Copy the offsets before any allocation.
            let arr = unsafe { &*vm.heap.ptr_to_raw(ptr).cast::<ArrayCell>() };
            (arr.header.aux(), arr.storage)
        };
        // The module has an entry table even when no JIT has been installed.
        let mut plain = Vm::new(config()).unwrap();
        plain.run_module(code.clone()).unwrap();
        assert_ne!(storage(&mut plain, "a").1, storage(&mut plain, "b").1);
        drop(plain);

        let mut vm = Vm::new(config()).unwrap();
        install_runtime_jit(&mut vm, CompileConfig::default(), 5000);
        vm.run_module(code).unwrap();
        vm.collect_major().unwrap();
        if !vm.heap.gc_stress && std::env::var_os("IBEX_JIT_NO_ARM_LITERALS").is_none() {
            if std::env::var_os("IBEX_JIT_NO_SHARED_LITERALS").is_none() {
                let [a, b, c] = ["a", "b", "c"].map(|name| storage(&mut vm, name));
                assert_eq!(a.0, ElementsKind::SharedSmis as u16);
                assert_eq!([a, b], [c, c]);
            }
            if std::env::var_os("IBEX_JIT_NO_TEMPLATE_TWO").is_none() {
                let ptr = vm.get_global("q").as_ptr().unwrap();
                // SAFETY: q holds the fresh object returned by pair.
                let obj = unsafe { &*vm.heap.ptr_to_raw(ptr).cast::<ObjectCell>() };
                assert_eq!(obj.header.aux(), 2);
            }
        }
        vm.heap.gc_stress = true;
        vm.state.gc_stress = 1;
        vm.call_global("edit", &[]).unwrap();
        vm.collect_minor().unwrap();
        let bytes = save_snapshot(&mut vm).unwrap();
        let mut copy = restore_snapshot(&bytes, config()).unwrap();
        for engine in [&mut vm, &mut copy] {
            let [a, b, c] = ["a", "b", "c"].map(|name| storage(engine, name).1);
            assert!(a != b && b != c && a != c);
            assert_eq!(engine.call_global("check", &[]).unwrap(), Value::TRUE);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn repeated_literals_preserve_coercion_and_pause_points() {
        let src = r#"
          var hits=0, hook={valueOf(){++hits; return "x"}};
          function make(x) { return {v:[1,-0,3,4],text:"["+x+"]"} }
          for(let i=0;i<80;i++) {
            let a=make(i%8===7 ? hook : "x");
            print(a.text,1/a.v[1],hits);
          }
        "#;
        for step in [7, 19, 4096] {
            assert_eq!(run(src, step, true), run(src, step, false));
        }
    }

    // @ref LLP 0032.003#2.3 — force a slice boundary inside each level.
    #[cfg(target_os = "macos")]
    #[test]
    fn recursive_pairs_replay_calls_and_live_globals_at_fuel_boundaries() {
        let src = r#"
          function make(n, x) {
            if (n === 0) return {text:"<"+x+">", data:[-3,1,7]};
            return {a:make(n-2,x), b:make(n-2,x)};
          }
          make(0, "init"); make(2, "init");
          for (let i=0; i<5; ++i) {
            let t=make(10,"x"+i), v=t.b.a.b.a;
            v.a.data.push(i); v.b.data[1]=i;
            print(v.a.text, v.b.text, v.a.data[1], v.a.data[3], v.b.data.length,
                  v.b.data[1], v.a!==v.b, t.a.a.a.a.a.data!==v.a.data);
          }
          let count=0;
          const obj={toString(){if(++count===3)throw 7; return count;}};
          try {make(6,obj)} catch(e){print(e,count)}
          print(make(6,"long".repeat(20)).a.b.a.text);
          const old=make;
          make=(n,x)=>({n:n,x:x,c:++count});
          print(JSON.stringify(old(4,"new")));
        "#;
        for step in [7, 19, 62, 63, 64, 4096] {
            assert_eq!(run(src, step, true), run(src, step, false));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn recursive_pairs_keep_signed_zero_and_distinct_subtrees() {
        let src = r#"
          function make(n,x) {
            if(n==0) return {data:[1,-0,3,4], text:"["+x+"]"};
            return {a:make(n-1,x), b:make(n-1,x)};
          }
          function other(n,x) {
            if(n==0) return {data:[1,2,3,4], text:"["+x+"]"};
            return {a:other(n-1,x), b:other(n-1,"new")};
          }
          for(let i=0;i<5;i++) {
            let t=make(4,"x"),v=other(3,"y");
            print(1/t.a.a.a.a.data[1],v.a.a.a.text,v.a.b.a.text,v.b.a.a.text);
          }
        "#;
        assert_eq!(run(src, 4096, true), run(src, 4096, false));
    }

    #[test]
    fn strict_equality_across_refills() {
        let src = r#"
          function compare(x,y) {
            var n=0;
            for(var i=0;i<2;++i) {
              if (x===null) n+=1;
              if (x!==undefined) n+=2;
              if (false===x) n+=4;
              if (x===0) n+=8;
              if (x!==1) n+=16;
              if (x===y) n+=32;
              if (x!==y) n+=64;
            }
            return n;
          }
          for(var j=0;j<68;++j) compare(j,j+1);
          var o={}, s=Symbol(), z=0/0;
          print(compare(0,-0),compare(-0,0),compare(z,z),compare(1/0,1/0));
          print(compare(null,null),compare(undefined,null),compare(null,0));
          print(compare(false,false),compare(true,1),compare(0,false));
          print(compare(o,o),compare(o,{}),compare(s,s),compare(s,Symbol()));
          var str="hello";
          print(compare(str+"!", "hello!"),compare(str, "hello!"),compare("0",0));
          print(compare(0n,0),compare(1n,BigInt("1")),compare(1n,2n));
        "#;
        for step in [1, 7, 19, 53, u64::MAX] {
            EQ_EMITTED.set(0);
            assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
        }
        assert_eq!(EQ_EMITTED.get(), 3);
    }

    #[test]
    fn packed_values_and_exits_across_refills() {
        let src = r#"
          function copy(a,b,n) {
            for(var i=0;i<n;++i) b[i]=a[i]*2;
            return b[0];
          }
          var a=[1.25,2.25,3.25], b=[2.5,4.5,6.5];
          for(var j=0;j<56;++j) copy(a,b,3);
          print(copy(b,b,3), b[1], b[2]);
          a[0]=-0; a[1]=0/0;
          print(1/copy(a,b,3), b[1]!==b[1]);
          var hits=0;
          Object.defineProperty(b,"1",{set:function(v){ ++hits; }});
          print(copy(a,b,3),hits);
          var c=Object.freeze([1.25,2.25,3.25]);
          try { copy(a,c,3); } catch(e) { print(e.name, c[1]); }
          delete a[1];
          var dst=[1.25,2.25];
          print(copy(a,dst,3),dst.length,dst[1],dst[2]);
        "#;
        for step in [1, 7, 19, 23, 257, u64::MAX] {
            assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
        }
        if packed_doubles() && std::env::var_os("IBEX_JIT_NO_DOUBLE_STORES").is_none() {
            assert_eq!(EMITTED.get(), 3);
        }
    }

    #[test]
    fn direct_slot_writes_preserve_tags_barriers_and_exits() {
        let src = r#"
          function transfer(dst,src,k) {
            for(var i=0;i<3;i++) {
              dst.x=src.x;
              k=(k*3+1)|0;
            }
            return k;
          }
          function make() {
            var saved=0;
            return function(src,k) {
              for(var i=0;i<3;i++) {
                saved=src.x;
                k=(k*3+1)|0;
              }
              return saved;
            };
          }
          var f=make(), a={x:0}, b={x:42}, k=0;
          for(var j=0;j<68;++j) { k=transfer(a,b,k); f(b,k); }
          print(k,a.x);
          var values=[{},-0,1.25,268435456,null,"ok",true,123n,Symbol("id")];
          for(j=0;j<values.length;++j) {
            b.x=values[j];
            transfer(a,b,j);
            var v=f(b,j);
            print(a.x===b.x,v===b.x,typeof a.x,typeof v);
            if(j===1) print(1/a.x,1/v);
          }
          var hits=0;
          Object.defineProperty(a,"x",{set:function(v){++hits;}});
          transfer(a,b,0);
          print(hits);
          var c=Object.freeze({x:1});
          try { transfer(c,b,0); } catch(e) { print(e.name); }
          print(c.x);
        "#;
        for step in [1, 7, 19, 53, u64::MAX] {
            slot::EMITTED.set(0);
            assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
        }
        if slot::enabled() {
            assert_eq!(slot::EMITTED.get(), 3);
        }
    }

    #[test]
    fn typed_views_keep_offsets_values_and_precise_exits() {
        let src = r#"
          // A short loop gets past the entry threshold. Aliasing prevents
          // replacing the three reads with a single initial value.
          function copy(a,b,i,j) {
            var n=0;
            for(var t=0;t<3;++t) {
              n=a[i];
              b[j]=n;
            }
            return n;
          }
          function exchange(a,b,i,j) {
            var n=0;
            for(var t=0;t<3;++t) {
              n=a[i];
              b[j]=n;
            }
            return b[j];
          }
          var raw=new ArrayBuffer(48);
          var a=new Uint32Array(raw,4,5), b=new Int32Array(raw,8,4);
          a[0]=4294967295; a[1]=7;
          for(var k=0;k<80;k++) copy(a,b,k&1,(k+1)&1);
          print(a[0],a[1],b[0],b[1],copy(a,b,-0,3));
          print(copy(a,b,1.5,0),b[0],copy(a,b,-1,1),b[1]);
          print(copy(a,b,5,4),b[4],copy(a,b,0,4294967296),b[0]);
          var d=new Float64Array(4), u=new Uint8Array(4);
          d[0]=-0; d[1]=1/0; d[2]=-257.25; d[3]=4294967297;
          for(k=0;k<80;k++) exchange(d,u,k&3,k&3);
          print(u[0],u[1],u[2],u[3],1/d[0]);
          print(exchange(d,u,0/0,1),exchange(d,u,0,-0));
        "#;
        for step in [1, 7, 19, 53, u64::MAX] {
            typed::EMITTED.set(0);
            assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
        }
        assert_eq!(typed::EMITTED.get(), 3);
    }

    #[test]
    fn indexed_overwrites_keep_aliases_holes_and_fallback_values() {
        let src = r#"
          function copy(a,b,i,x,n) {
            var s=0;
            for(var k=0;k<n;++k) {
              var old=a[i];
              b[i]=x;
              s+=old;
            }
            return s;
          }
          var a=[2,null,4], b=[1,null,3], x=0, hits=0;
          for(var j=0;j<68;++j) x+=copy(a,b,j&2,j,3);
          print(copy(a,b,0.5,91,1),b[0.5],b[0]);
          print(copy(a,b,-0,92,1),b[0]);
          print(copy(a,b,4294967296,93,1),b[4294967296],b[0]);
          print(x,b[0],b[2],copy(b,b,0,268435455,3));
          print(copy(a,b,0,-268435456,2),b[0]);
          print(copy(a,b,2,-0,1),1/b[2]);
          print(copy(a,b,2,268435456,1),b[2]);
          var d=[1.25,2.25];
          print(copy(d,d,1,0/0,2),d[1]!==d[1]);
          var z=[12,null,1];
          delete z[0];
          var p=Object.create(Array.prototype);
          Object.defineProperty(p,"0",{get:function(){++hits;return 7;},
                                        set:function(v){hits+=v;}});
          Object.setPrototypeOf(z,p);
          print(copy(z,z,0,9,2),hits);
          print(copy(a,b,4,123,1),b.length,b[4]);
          var key={valueOf:function(){++hits;return 2;}};
          print(copy(a,b,key,45,1),hits,b[2]);
          var f=Object.freeze([1,null,2]);
          try { copy(a,f,0,8,2); } catch(e) { print(e.name); }
          print(f[0]);
        "#;
        // A packed argument now compiles to LoadPackedValuesElem. Warm
        // with a hole at the unused index too, to exercise the generic load.
        let holey = src.replace("[2,null,4]", "[2,,4]");
        for input in [src, &holey] {
            for step in [1, 7, 19, 53, u64::MAX] {
                indexed::EMITTED.set(0);
                VALUE_READ.set(false);
                assert_eq!(run(input, step, false), run(input, step, true), "step {step}");
            }
            if indexed::enabled() {
                if input == src {
                    assert!(VALUE_READ.get());
                    assert_ne!(indexed::EMITTED.get() & 2, 0);
                } else {
                    assert_eq!(indexed::EMITTED.get(), 3);
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn call_supplied_arrays_preserve_effects_and_literal_fields_across_refills() {
        let src = r#"
          var hits=0, items=[2,4,8,16,32];
          function supply(i) {
            hits++;
            if (i===46) throw i;
            return items;
          }
          function measure(source,i) {
            var a=source(i), sum=0, squares=0;
            for(var k=0;k<a.length;k++) {
              var x=a[k];
              sum+=x;
              squares+=x*x;
            }
            return {sum:sum, squares:squares, last:a[a.length-1], items:a};
          }
          for(var j=0;j<68;j++) {
            if (j===37) items[1]=0.5;
            if (j===42) items[2]=-0;
            if (j===51) items=[3,6,9,12];
            if (j===55) Object.defineProperty(items,"2",{
              get:function(){++hits;return 7;}
            });
            try {
              var r=measure(supply,j);
              print(hits,r.sum,r.squares,r.last,r.items===items);
            } catch(e) { print(e,hits); }
          }
        "#;
        for step in [1, 7, 19, 53, u64::MAX] {
            call::CALL_ARITIES.set(0);
            slot::TEMPLATE.set(false);
            assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
        }
        if indexed::enabled() && slot::enabled() && [
            "IBEX_JIT_NO_ARM_ARRAY_CALL", "IBEX_JIT_NO_ARM_CALL",
            "IBEX_JIT_NO_ARM_COLD", "IBEX_JIT_NO_ARM_TEMPLATE",
        ].iter().all(|key| std::env::var_os(key).is_none()) {
            assert_ne!(call::CALL_ARITIES.get() & 2, 0);
            assert!(slot::TEMPLATE.get());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn captured_keys_reload_and_fall_back_before_observable_reads() {
        let src = r#"
          function make(key) {
            return function(a) {
              var sum=0;
              for(var i=0;i<5;i++) sum+=a[key]*i;
              return sum;
            };
          }
          var calls=0, sym=Symbol(), read=make(sym), other=make("x"), row={x:12};
          row[sym]=3;
          for(var n=0;n<56;n++) {
            if(n===33) row[sym]=4;
            if(n===37) Object.defineProperty(row,sym,{
              get:function(){if (++calls===8) throw calls;return calls;}
            });
            try { print(read(row),other(row),calls); } catch(e) { print(e,calls); }
          }
          print(make(0)([7]),make({toString:function(){calls++;return "x";}})(row),calls);
        "#;
        for step in [1, 7, 19, 53, u64::MAX] {
            indexed::CAPTURED_READ.set(false);
            assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
        }
        if indexed::enabled() && std::env::var_os("IBEX_JIT_NO_ARM_CAPTURED_READ").is_none() {
            assert!(indexed::CAPTURED_READ.get());
        }
    }

    #[test]
    fn indexed_calls_preserve_results_and_effects_across_refills() {
        let src = r#"
          var hits=0, conversions=0;
          function part(i,b,c,d,e,n) {
            hits++;
            if(n===51 && i===2) throw hits;
            if(n===59) return "x";
            return (i+b+c+d+e+n)&15;
          }
          function fill(out,op,n,key) {
            for(var i=0;i<4;i++) {
              out[i]=out[i]+op(i,i*2,3,4,5,n);
              out[key]+=i;
            }
          }
          var a=[2,3,4,5,null], key={toString:function(){ conversions++;return "1"; }};
          for(var j=0;j<68;j++) {
            if(j===53) delete a[1];
            if(j===54) a.length=2;
            try { fill(a,part,j,j===57 ? key : 0); } catch(e) { print(e,hits); }
            if(j>=51) print(a.join(),hits,conversions);
          }
        "#;
        for step in [1, 7, 19, 53, u64::MAX] {
            call::CALL_ARITIES.set(0);
            assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
        }
        if indexed::enabled() && std::env::var_os("IBEX_JIT_NO_ARM_COLD").is_none()
            && std::env::var_os("IBEX_JIT_NO_ARM_CALL").is_none()
        {
            assert_ne!(call::CALL_ARITIES.get() & (1 << 6), 0);
        }
    }

    #[test]
    fn short_methods_reload_fields_after_calls_and_setters() {
        let src = r#"
          var hits=0, row={x:2,y:3};
          row.child={step:function(){row.x=++hits;}};
          row.next=function(){this.child.step();return this.x;};
          row.limit=function(){
            this.x=this.x<2 ? 2 : this.x>7 ? 7 : this.x;
            this.y=this.y<0 ? 0 : this.y>8 ? 8 : this.y;
          };
          for(var i=0;i<72;i++) {
            if(i===51) row.child.step=function(){row.x=42;hits+=3;};
            if(i===60) Object.defineProperty(row,"x",{
              get:function(){return hits;},set:function(x){hits+=x;}
            });
            row.y=i-32;
            var x=row.next();
            row.limit();
            print(x,row.x,row.y,hits);
          }
        "#;
        for step in [1, 7, 19, 53, u64::MAX] {
            assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
        }
    }

    #[test]
    fn mixed_field_layouts_keep_getters_at_the_original_read() {
        let src = r#"
          function add(o,out,n) {
            var x=out.x;
            for(var k=0;k<n;k++) x=(x+o.v[0])|0;
            return x;
          }
          var a={v:[3,null]}, b={y:1,v:[7,null]}, out={x:2}, hits=0;
          for(var j=0;j<68;++j) out.x=add((j&1)?a:b,out,3);
          print(out.x);
          var c={get v() { ++hits; return [11,null]; }};
          for(j=0;j<60;++j) out.x=add(c,out,2);
          print(out.x,hits);
          Object.defineProperty(c,"v",{get:function(){throw ++hits;}});
          try { add(c,out,2); } catch(e) { print(e,out.x); }
          Object.defineProperty(out,"x",{get:function(){++hits;return 2;}});
          print(add(b,out,3),hits);
        "#;
        for step in [1, 5, 17, 137, u64::MAX] {
            fields::EMITTED.set(0);
            assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
        }
        if indexed::enabled() && fields::enabled() {
            assert_eq!(fields::EMITTED.get() & 3, 3);
        }
    }

    #[test]
    fn recompiled_reads_keep_the_original_getter_and_live_values() {
        let src = r#"
          function sum(a, b) {
            var x=a.data, y=b.data, total=0;
            for (var i=0; i<4; ++i) total+=x[i]*y[i];
            return total;
          }
          var a={data:[1,2,3,4]}, b={data:[5,6,7,8],extra:1};
          for (var k=0;k<40;++k) if (sum(a,a)!==30) throw 1;
          for (var k=0;k<40;++k) if (sum(a,b)!==70) throw 2;
          b.data=[4,3,2,1];
          print(sum(a,b),sum(b,a));
          b.data="1234";
          print(sum(a,b));
          var calls=0;
          var x={get data(){ ++calls; b.data=[1,1,1,1]; return a.data; }};
          print(sum(x,b),calls);
          Object.defineProperty(b,'data',{get:function(){throw ++calls;}});
          try { sum(a,b); } catch(e) { print(e,calls); }
        "#;
        for step in [7, 19, 53, u64::MAX] {
            fields::EMITTED.set(0);
            let expected = run(src, step, false);
            assert!(!expected.0.is_empty());
            assert_eq!(run(src, step, true), expected, "step {step}");
        }
        if fields::enabled() && std::env::var_os("IBEX_JIT_NO_SOFT_READ").is_none() {
            assert_ne!(fields::EMITTED.get() & 4, 0);
        }
    }

    #[test]
    fn native_iterator_steps_survive_pauses_and_replacements() {
        let src = r#"
          function walk(m, stop) {
            var n=0;
            for (var k of m.keys()) {
              if (k === stop) break;
              var v=k === undefined ? 100 : k;
              for (var i=0;i<3;i++) n = (n + v * (i+1)) | 0;
            }
            return n;
          }
          function sum(o) {
            var n=0;
            for (var v of o.values()) {
              for (var i=0;i<3;i++) n = (n + v * (i+1)) | 0;
            }
            return n;
          }
          var m=new Map(), a=[1,3,7], s=new Set(a);
          m.set(1,1); m.set(2,3); m.set(undefined,7); m.set(4,4);
          var total=0, calls=0;
          for(var j=0;j<36;j++) {
            total+=walk(m,-1)+sum(j%2?s:a)+sum(m);
          }
          m.delete(2);
          print(total, walk(m,4), walk(m,-1));
          m.keys=function() { calls++; return a.values(); };
          print(walk(m,7),calls);
          Object.defineProperty(m,'keys',{get:function(){throw ++calls;}});
          try { walk(m,-1); } catch(e) { print(e,calls); }
          print(walk({keys:function() {
            return { [Symbol.iterator]:function(){return this;},
              next:function(){return {done:false,value:7};},
              return:function(){++calls;return {};} };
          }},7),calls);
        "#;
        for step in [1, 7, 19, 127, u64::MAX] {
            iteration::EMITTED.set(0);
            let expected = run(src, step, false);
            assert!(!expected.0.is_empty());
            assert_eq!(run(src, step, true), expected, "step {step}");
        }
        if std::env::var_os("IBEX_JIT_NO_ARM_ITERATORS").is_none() {
            assert_eq!(iteration::EMITTED.get(), 7);
        }
    }

    fn check_records(src: &str) {
        for step in [1, 7, 19, 53, u64::MAX] {
            let expected = run(src, step, false);
            assert!(!expected.0.is_empty());
            assert_eq!(run(src, step, true), expected, "step {step}");
        }
    }

    #[test]
    fn collection_callback_replaces_and_shortens_the_backing() {
        let src = r#"
          var hits=0, reads=0, mode=0;
          function Item(n) { this.n=n; }
          Item.prototype.visit=function(){
            ++hits;
            if (this.n===1 && mode===1) box.a=[x,y];
            if (this.n===1 && mode===2) box.a.length=0;
            return this.n;
          };
          function Box(a) { this.a=a; }
          Box.prototype.size=function(){ return this.a.length; };
          Box.prototype.take=function(i){ return this.a[i]; };
          function sum(box,skip){
            var total=0;
            for(var i=0;i<box.size();++i){
              var item=box.take(i);
              if(item!=skip) total+=item.visit();
            }
            return total;
          }
          var x=new Item(1),y=new Item(2),z=new Item(3),box=new Box([x,z,y]);
          for(var j=0;j<40;j++) sum(box,z);
          mode=1; print(sum(box,null),hits);
          mode=2; print(sum(box,undefined),hits);
          mode=0; box.a=[z,y];
          Object.defineProperty(box.a,1,{get:function(){++reads;throw 14;}});
          try{sum(box,x);}catch(e){print(e,hits,reads);}
        "#;
        VALUE_READ.set(false);
        check_records(src);
        if std::env::var_os("IBEX_JIT_NO_ARRAY_ACCESSOR").is_none()
            && std::env::var_os("IBEX_JIT_NO_INDEX_EQ").is_none()
        {
            assert!(VALUE_READ.get());
        }
    }

    #[test]
    fn returning_updates_keep_writes_when_the_method_changes() {
        let src = r#"
          var calls=0, reads=0;
          function Sink(n) { this.n=n; }
          Sink.prototype.send=function(a,b){ ++calls; return this.n+a.k+(b ? b.k : 0); };
          function Box(t,x,y){ this.sink=t; this.a=x; this.b=y; }
          Box.prototype.swap=function(flag) {
            var old=this.a;
            if (flag) {
              this.a=this.b;
              this.b=old;
              return this.sink.send(old,this.a);
            }
            this.b=old;
            return this.sink.send(this.a);
          };
          var x={k:3}, y={k:7}, s=new Sink(2), box=new Box(s,x,y), total=0;
          for(var i=0;i<60;i++){box.b=i%2 ? x : y; total+=box.swap(i%3);}
          print(total,calls,box.a.k,box.b.k);
          box.a=x; box.b=y;
          Sink.prototype.send=function(a,b){ ++calls; return this.n+a.k*10+b.k; };
          print(box.swap(true),box.a.k,box.b.k,calls);
          Object.defineProperty(s,"send",{get:function(){++reads; throw this.n;}});
          try{box.swap(true);}catch(e){print(e,reads,calls,box.a.k,box.b.k);}
        "#;
        // Reading this.a after resolving send emits CallThis1 and CallThis2.
        call::CALL_ARITIES.set(0);
        check_records(src);
        if std::env::var_os("IBEX_JIT_NO_STATE_METHODS").is_none()
            && std::env::var_os("IBEX_JIT_NO_ARM_CALL").is_none()
            && std::env::var_os("IBEX_JIT_NO_ARM_COLD").is_none()
        {
            assert_eq!(call::CALL_ARITIES.get() & 6, 6);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn pair_constructor_preserves_hooks_charges_and_live_arguments() {
        call::PAIR_SITE.set(false);
        check_records(r#"
          var calls=0, writes=0;
          function Pair(h,t) { this.head=h; this.tail=t; }
          function change(x) { ++calls; return x; }
          function map(p) {
            if (p===null) return null;
            var t=p.tail;
            return new Pair(change(p.head),
              t===null ? null : new Pair(change(t.head),map(t.tail)));
          }
          var x=new Pair(2,new Pair(4,new Pair(6,null))), total=0;
          for(var i=0;i<60;i++){
            var y=map(x);
            total+=y.head+y.tail.head+y.tail.tail.head;
          }
          print(total,calls);
          x.head="name"; x.tail.head=x;
          var linked=map(x);
          print(linked.head,linked.tail.head===x,linked.tail.tail.tail===null,calls);
          x.head=-0; x.tail.head=4;
          print(Object.is(map(x).head,-0),calls);
          Pair.prototype={};
          print(Object.getPrototypeOf(map(x))===Pair.prototype,calls);
          Object.defineProperty(Pair.prototype,"head",{set:function(v){++writes;throw v;}});
          try{map(x);}catch(e){print(e,writes,calls);}
          Pair=function(a,b){return {head:a+10,tail:b};};
          print(map(x).tail.head,calls,writes);
        "#);
        if ["IBEX_JIT_NO_ARM_PAIR", "IBEX_JIT_NO_ARM_CALL", "IBEX_JIT_NO_ARM_COLD",
            "IBEX_JIT_NO_RECORD_REBUILD"].iter().all(|k| std::env::var_os(k).is_none()) {
            assert!(call::PAIR_SITE.get());
        }
    }

    #[test]
    fn rebuilding_a_pair_keeps_evaluated_arguments_and_throws_once() {
        let src = r#"
          var calls=0, made=0, reads=0;
          function Pair(h,t) { ++made; this.head=h; this.tail=t; }
          function change(x) { ++calls; return x+3; }
          function map(p) {
            if (p===null) return null;
            var t=p.tail;
            return new Pair(change(p.head),
              t===null ? null : new Pair(change(t.head),map(t.tail)));
          }
          var x=new Pair(2,new Pair(4,new Pair(6,null))), total=0;
          for(var i=0;i<50;i++){
            var y=map(x);
            total+=y.head+y.tail.head+y.tail.tail.head;
          }
          print(total,made,calls);
          change=function(n){++calls; return n*5;};
          print(map(x).tail.head,made,calls);
          Object.defineProperty(x.tail,"head",{get:function(){++reads; throw 17;}});
          try{map(x);}catch(e){print(e,reads,calls,made);}
        "#;
        call::CALL_ARITIES.set(0);
        call::CONSTRUCT_ARITIES.set(0);
        check_records(src);
        if std::env::var_os("IBEX_JIT_NO_RECORD_REBUILD").is_none()
            && std::env::var_os("IBEX_JIT_NO_ARM_CALL").is_none()
            && std::env::var_os("IBEX_JIT_NO_ARM_COLD").is_none()
        {
            assert_ne!(call::CALL_ARITIES.get() & 2, 0);
            assert_ne!(call::CONSTRUCT_ARITIES.get() & 4, 0);
        }
    }

    #[test]
    fn iterator_calls_keep_arguments_and_unwind_to_the_call_pc() {
        let src = r#"
          var hits=0, total=0;
          function visit(v,a,b,c,d,e,key,path) {
            ++hits;
            var x={value:v+a+2*b+3*c+4*d+5*e};
            if (a===31 && key==="b") throw path;
            return x.value+path.length;
          }
          function walk(m,n,fn,prefix) {
            var sum=0;
            try {
              for (var k of m.keys()) {
                for (var i=0;i<3;i++) {
                  sum=(sum+(i^n)*3)|0;
                  sum=(sum^(sum>>>5))|0;
                  sum=(sum+((sum<<4)^(n*i)))|0;
                  sum=(sum*3+13)&0xffff;
                  sum=sum>>>2;
                  sum=(sum*7+((i<<4)^n))|0;
                }
                sum=(sum+(fn(m.get(k),n,2,3,4,5,k,prefix+k)|0))|0;
              }
            } catch (x) { print(n,x,sum); }
            return sum;
          }
          var m=new Map([["a",7],["b",11],["c",13]]);
          for (var n=0;n<48;n++) total+=walk(m,n,visit,"p");
          print(total,hits);
          m.delete("b"); m.set("b",19);
          print(walk(m,48,visit,"p"));
          Map.prototype.get=Map.prototype.has;
          print(walk(m,49,visit,"p"));
          m.get=function(k){++hits;return this.has(k)?91:0;};
          print(walk(m,50,visit,"q"),hits);
          Object.defineProperty(m,"get",{get:function(){throw ++hits;}});
          print(walk(m,51,visit,"q"),hits);
        "#;
        for step in [1, 7, 19, 53, u64::MAX] {
            call::CALL_ARITIES.set(0);
            iteration::EMITTED.set(0);
            let expected = run(src, step, false);
            assert!(expected.0.contains("pb"));
            assert_eq!(run(src, step, true), expected, "step {step}");
        }
        if iteration::calls() && std::env::var_os("IBEX_JIT_NO_ARM_ITERATORS").is_none()
            && std::env::var_os("IBEX_JIT_NO_ARM_CALL").is_none()
        {
            assert_ne!(call::CALL_ARITIES.get() & (1 << 8), 0);
            assert_eq!(iteration::EMITTED.get() & 24, 24);
        }
    }

    #[test]
    fn tagged_branches_match_numeric_and_heap_truth_values() {
        check_records(r#"
          function compare(x,y) {
            var mask=0;
            for (var i=0;i<3;i++) {
              if (x) mask+=1;
              if (!y) mask+=2;
              if (x===y) mask+=4;
              if (y!==x) mask+=8;
              mask=(mask+i*17)|0;
            }
            return mask;
          }
          var s=Symbol(), o={}, a=[0,-0,NaN,Infinity,-2,undefined,null,false,true,
            "","x",0n,1n,BigInt("1234567890123456789012"),s,o,{},[]];
          for (var i=0;i<40;i++) compare(o,null);
          for (var i=0;i<a.length;i++) {
            var v=a[i];
            print(compare(v,v),compare(v,a[(i+1)%a.length]));
          }
          print(compare(0,-0),compare("x","xyz".slice(0,1)),compare(1n,BigInt("1")));
        "#);
    }

    #[test]
    fn record_factory_keeps_argument_order_and_constructor_result() {
        call::CONSTRUCT_ARITIES.set(0);
        check_records(r#"
          var calls=0;
          function Point(x,y,z){++calls;this.value=x+10*y+100*z;}
          function subtract(a,b){
            if(!a || !b) throw "missing point";
            return new Point(a.x-b.x,a.y-b.y,a.z-b.z);
          }
          var a={x:9,y:2,z:5},b={x:4,y:3,z:7},sum=0;
          for(var i=0;i<80;i++) sum+=subtract(a,b).value;
          print(sum,calls);
          try{subtract(null,b);}catch(e){print(e,calls);}
          Point=function(x,y,z){
            var o={value:x+y+z};
            for(var k=0;k<4;k++) o.value+=k;
            if(++calls===83) throw o.value;
            return o;
          };
          try{for(var j=0;j<4;j++) print(subtract(b,a).value,calls);}
          catch(e){print(e,calls);}
        "#);
        if std::env::var_os("IBEX_JIT_NO_NUMERIC_FACTORY").is_none()
            && std::env::var_os("IBEX_JIT_NO_ARM_CALL").is_none()
        {
            assert_ne!(call::CONSTRUCT_ARITIES.get() & (1 << 3), 0);
        }
    }

    #[test]
    fn record_comparison_retries_a_custom_type_test_once() {
        call::TYPE_TEST.set(false);
        check_records(r#"
          var checks=0, calls=0;
          function Cell(key,tail){this.key=key;this.tail=tail;}
          function same(x,y){++calls;return x===y;}
          function equal(a,b){
            if(!(a instanceof Cell) || !(b instanceof Cell)) return false;
            while(a && b){
              if(!same(a.key,b.key)) return false;
              a=a.tail;b=b.tail;
            }
            return a===b;
          }
          var a=new Cell(1,new Cell(3,null)),b=new Cell(1,new Cell(3,null));
          for(var i=0;i<80;i++) if(!equal(a,b)) throw i;
          print(equal(a,null),calls);
          Object.defineProperty(Cell,Symbol.hasInstance,{value:function(x){
            ++checks;if(x===b) throw "right";return true;
          }});
          try{equal(a,b);}catch(e){print(e,checks,calls);}
        "#);
        if std::env::var_os("IBEX_JIT_NO_RECORD_COMPARE").is_none() {
            assert!(call::TYPE_TEST.get());
        }
    }

    #[test]
    fn record_writes_keep_overflow_values_and_live_descriptors() {
        slot::RECORD_STORES.set(0);
        check_records(r#"
          "use strict";
          function save(dst,wide,k){
            for(var i=0;i<3;i++){
              dst.x=wide.tail;
              wide.tail=k;
              k=(k*3+1)|0;
            }
          }
          var a={x:0}, b={y:1,x:0}, wide={}, hits=0;
          for(var i=0;i<36;i++) wide["p"+i]=i;
          wide.tail=0;
          for(var j=0;j<80;j++) save(j&1?a:b,wide,j);
          print(a.x,b.x,wide.tail);
          Object.defineProperty(b,"x",{set:function(v){hits+=v;}});
          save(b,wide,42);print(hits,wide.tail);
          Object.freeze(a);
          try{save(a,wide,8);}catch(e){print(e instanceof TypeError,a.x,wide.tail);}
          Object.freeze(wide);
          try{save(b,wide,9);}catch(e){print(e instanceof TypeError,hits,wide.tail);}
        "#);
        if slot::enabled() {
            assert_eq!(slot::RECORD_STORES.get(), 3);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn type_predicate_preserves_rebinding_overflow_stores_and_fuel() {
        let src = r#"
          function numeric(x) { return typeof x === "number"; }
          function save(wide, v, k) {
            for (var i=0; i<3; ++i) {
              if (numeric(v)) k=(k*7+1)|0;
              else k=(k*5-1)|0;
              wide.tail=k;
            }
            return k;
          }
          var obj={}, calls=0;
          for (var i=0; i<32; ++i) obj["p"+i]=i;
          obj.tail=0;
          for (var j=0; j<80; ++j) save(obj,j%2?j:"3",j);
          print(obj.tail,save(obj,NaN,4),save(obj,null,4));
          Object.defineProperty(obj,"tail",{set(v){calls++;}});
          print(save(obj,3,7),calls);
          numeric=function(x){calls++;return x===null;};
          print(save(obj,null,5),save(obj,1,6),calls);
        "#;
        for step in [1, 7, 19, 53, u64::MAX] {
            call::TYPE_LEAF.set(false);
            slot::RECORD_STORES.set(0);
            assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
        }
        if std::env::var_os("IBEX_JIT_NO_ARM_TYPE_LEAF").is_none()
            && std::env::var_os("IBEX_JIT_NO_ARM_CLOSURE").is_none()
        {
            assert!(call::TYPE_LEAF.get());
            if slot::enabled() {
                assert_ne!(slot::RECORD_STORES.get() & 2, 0);
            }
        }
    }

    #[test]
    fn caller_does_not_pay_again_for_a_method_that_writes_a_field() {
        let src = r#"
          function Counter() { this.value = 0; }
          Counter.prototype.bump = function () { this.value = this.value + 1; };
          Counter.prototype.next = function () { this.bump(); return this.value; };
          var c = new Counter(), total = 0;
          for (var i = 0; i < 128; i++) total += c.next();
          print(c.value, total);
        "#;
        for step in [1, 7, 19, 53, u64::MAX] {
            assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
        }
    }

    #[test]
    fn unpaid_inline_calls_keep_their_guards_across_refills() {
        let src = r#"
          var mode={left:1};
          function Pair(a,b){this.a=a;this.b=b;this.d=1;}
          Pair.prototype.dest=function(){return this.d==mode.left?this.a:this.b;};
          Pair.prototype.src=function(){return this.d==mode.left?this.b:this.a;};
          Pair.prototype.copy=function(){this.dest().x=this.src().x;};
          var a={x:0}, b={x:1}, p=new Pair(a,b);
          for(var i=0;i<ROUNDS;i++){b.x=i;p.copy();if(i%5==1)p.copy();}
          print(a.x,b.x);
        "#;
        for step in [1, 7, 19, 53, u64::MAX] {
            slot::INLINE_CALLER.set(None);
            // Vary call alignment across internal fuel slices. With a large
            // grant dispatch can finish the unpaid call without a host pause.
            let src = src.replace("ROUNDS", if step == u64::MAX { "92000" } else { "320" });
            let actual = run_checked(&src, step, true, |vm| {
                if step == u64::MAX && slot::enabled() {
                    let id = slot::INLINE_CALLER.get().expect("expected caller write") as usize;
                    let m = &vm.modules[0];
                    assert!(m.jit_despec_pcs[id].is_empty());
                    assert_eq!(m.jit_evictions[id], 0);
                    assert!(m.jit_fns[id].is_some());
                }
            });
            assert_eq!(actual, run(&src, step, false), "step {step}");
        }
    }

    #[test]
    fn method_calls_keep_receiver_and_effects_across_refills() {
        let src = r#"
          var calls=0, reads=0, blocked=2;
          function Item(n){this.n=n;this.flag=0;this.next=null;}
          Item.prototype.skip=function(){return (this.flag & blocked)!=0 || this.flag==1;};
          function inc(){++calls; ++this.n;return this.next;}
          Item.prototype.go=inc;
          function Walk(head){this.head=head;this.item=null;this.last=0;}
          Walk.prototype.run=function(){
            this.item=this.head;
            while(this.item!=null){
              if(this.item.skip()) this.item=this.item.next;
              else {this.last=this.item.n;this.item=this.item.go();}
            }
          };
          var box=new Item(1), w=new Walk(box);
          box.next=new Item(2);
          for(var j=0;j<120;j++) w.run();
          print(w.last,box.n,calls);
          Item.prototype.go=function(){++calls;--this.n;return this.next;};
          w.run(); print(w.last,box.n,calls);
          Object.defineProperty(Item.prototype,'go',{get:function(){
            if(++reads===2) throw this.n;
            return inc;
          }});
          try{w.run();}catch(e){print(e,reads,calls,box.n);}
        "#;
        for step in [1, 7, 19, 53, u64::MAX] {
            call::METHOD_ARITIES.set(0);
            assert_eq!(run(src, step, true), run(src, step, false), "step {step}");
        }
        if std::env::var_os("IBEX_JIT_NO_ARM_CALL").is_none() {
            assert_ne!(call::METHOD_ARITIES.get() & 1, 0);
        }
    }

    #[test]
    fn conditional_method_updates_keep_arguments_and_committed_writes() {
        let src = r#"
          var calls=0, reads=0, active=1;
          function Target(n) { this.n=n; }
          Target.prototype.send=function(a,b) {
            ++calls;
            return this.n+a.k*10+(b ? b.k : 0);
          };
          function Gate(t) { this.state=1; this.count=0; this.target=t; }
          Gate.prototype.one=function(a) {
            if (this.state==active) this.count++;
            return this.target.send(a);
          };
          Gate.prototype.two=function(a,b) {
            if (this.state==active) this.count++;
            return this.target.send(a,b);
          };
          var t=new Target(3), g=new Gate(t), x={k:5}, y={k:2}, sum=0;
          for(var j=0;j<90;j++) sum+=g.one(x)+g.two(x,y);
          print(sum,g.count,calls);
          Target.prototype.send=function(a,b){ ++calls; return this.n+a.k-b.k; };
          print(g.two(y,x),g.count,calls);
          Object.defineProperty(Target.prototype,"send",{get:function(){
            if (++reads==2) throw this.n;
            return function(a){++calls;return a.k;};
          }});
          print(g.one(x),reads,g.count,calls);
          try{g.two(x,y);}catch(e){print(e,reads,g.count,calls);}
        "#;
        for step in [1, 3, 7, 19, 53, u64::MAX] {
            call::METHOD_ARITIES.set(0);
            assert_eq!(run(src, step, true), run(src, step, false), "step {step}");
        }
        if std::env::var_os("IBEX_JIT_NO_ARM_CALL").is_none()
            && std::env::var_os("IBEX_JIT_NO_METHOD_UPDATES").is_none()
        {
            assert_eq!(call::METHOD_ARITIES.get() & 6, 6);
        }
    }

    #[test]
    fn unconditional_backedges_resume_at_the_next_iteration() {
        let src = r#"
          function sum(n) {
            var s=0;
            for(var i=0;i<n;i++) s+=i;
            return s;
          }
          var z=0;
          for(var j=0;j<32;j++) z+=sum(j);
          print(z,sum(52007));
        "#;
        for step in [61, 16384, u64::MAX] {
            assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
        }
    }

    #[test]
    fn compact_calls_reset_missing_arguments_on_return_throw_and_resume() {
        call::ENTRY_ARITIES.set(0);
        let src = r#"
          function take(a,b,c) {
            var sum=b;
            for(var k=0;k<8;k++) sum+=k;
            if (b===47) throw a;
            return c===undefined ? sum : sum+c.value;
          }
          function change(a,op,n,box) {
            for(var k=0;k<2;k++) a[k]=a[k]+0.5;
            var x=op(a[0],n,box);
            return x+op(a[1],n)+box.value;
          }
          var a=[0.25,1.25], s=0;
          for(var j=0;j<68;j++) {
            try { s+=change(a,take,j,{value:j*3}); } catch(e) { s-=e; }
          }
          print(s,a[0],a[1]);
        "#;
        let expect_compiled = packed_doubles()
            && [
                "IBEX_JIT_NO_DOUBLE_STORES",
                "IBEX_JIT_NO_ARM_COLD",
                "IBEX_JIT_NO_ARM_CALL",
            ]
            .iter()
            .all(|key| std::env::var_os(key).is_none());
        for step in [1, 7, 19, 53, u64::MAX] {
            call::CALL_ARITIES.set(0);
            let actual = run_checked(src, step, true, |vm| {
                if expect_compiled && step == u64::MAX {
                    // Alternating arities can retire an entry before the final iteration.
                    let module = &vm.modules[0];
                    for (id, name) in [(1, "take"), (2, "change")] {
                        assert!(
                            module.jit_fns[id].is_some() || module.jit_evictions[id] > 0,
                            "{name} did not compile"
                        );
                    }
                }
            });
            assert_eq!(run(src, step, false), actual, "step {step}");
        }
        if expect_compiled {
            if cfg!(target_os = "macos") && std::env::var_os("IBEX_JIT_NO_ARM_ENTRY").is_none() {
                assert_ne!(call::ENTRY_ARITIES.get() & (1 << 2), 0);
            }
            let expected = (1 << 2) | (1 << 3);
            assert_eq!(call::CALL_ARITIES.get() & expected, expected);
        }
    }

    #[test]
    fn installed_calls_clear_partial_groups_without_overwriting_arguments() {
        // The three-argument call leaves a box where the next call needs
        // undefined. Vary the frame size while reusing the same stack range.
        for missing in [1, 2, 3, 4, 5, 6, 7, 8, 9, 17] {
            let params = (0..missing).map(|i| format!(",p{i}")).collect::<String>();
            let src = format!(r#"
                function take(a,b{params}) {{
                    var sum=b;
                    for(var k=0;k<8;k++) sum+=k;
                    return p0===undefined ? sum+a : sum+p0.value;
                }}
                function change(a,op,n,box) {{
                    for(var k=0;k<2;k++) a[k]=a[k]+0.5;
                    var x=op(a[0],n,box);
                    return x+op(a[1],n)+box.value;
                }}
                var a=[0.25,1.25], s=0;
                for(var i=0;i<32;i++) s+=change(a,take,i,{{value:i*3}});
                print(s,a[0],a[1]);
            "#);
            for step in [7, u64::MAX] {
                let expected = run(&src, step, false);
                let actual = run(&src, step, true);
                assert_eq!(expected, actual, "missing {missing}, step {step}");
            }
        }
    }

    #[test]
    fn installed_calls_reload_the_target_and_keep_its_receiver_across_refills() {
        let src = r#"
          function A(n) { this.n=n; }
          function B(n) { this.n=n; }
          A.prototype.read=function(x) { return this.n+x; };
          B.prototype.read=function(x) { return this.n-x; };
          function twice(a,b,i) { return a.read(i)+b.read(i); }
          var a=new A(3), b=new B(9), s=0;
          for(var i=0;i<96;i++) {
            if(i===41) a.read=b.read;
            if(i===67) B.prototype.read=function(x) { if (x===85) throw this.n; return x*2; };
            try { s+=twice(a,b,i); } catch(e) { s-=e; }
          }
          print(s,a.n,b.n);
        "#;
        for step in [1, 7, 19, 53, u64::MAX] {
            let actual = run_checked(src, step, true, |vm| assert_eq!(vm.state.jit_depth, 0));
            assert_eq!(run(src, step, false), actual, "step {step}");
        }
    }

    #[test]
    fn caller_keeps_live_roots_and_stack_arguments_across_nested_pauses() {
        let src = r#"
          var hits=0;
          function inc() { return ++hits; }
          function add(a,b,c,d,e) {
            var obj={sum:a+b+c+d+e};
            if (e===37) throw obj.sum;
            return obj.sum;
          }
          function change(a,n,get,op,b) {
            for (var k=0;k<2;k++) a[k]=a[k]+0.5;
            var count=get();
            var value=op(a[0],a[1],count,1,n);
            return value + b[0] + count;
          }
          var a=[0.25,1.25], b=[2.5,4.5], s=0;
          for(var j=0;j<68;j++) {
            try { s+=change(a,j,inc,add,b); } catch(e) { s-=e; }
          }
          print(s,hits,a[0],a[1],change(a,1,inc,Math.max,b));
        "#;
        for step in [1, 7, 19, 41, u64::MAX] {
            call::CALL_ARITIES.set(0);
            assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
        }
        if packed_doubles()
            && [
                "IBEX_JIT_NO_DOUBLE_STORES",
                "IBEX_JIT_NO_ARM_COLD",
                "IBEX_JIT_NO_ARM_CALL",
            ]
            .iter()
            .all(|key| std::env::var_os(key).is_none())
        {
            let expected = (1 << 0) | (1 << 5);
            assert_eq!(call::CALL_ARITIES.get() & expected, expected);
        }
    }

    #[test]
    fn loop_call_resumes_once_with_updated_values() {
        let src = r#"
          var calls=0;
          function observe(a,n) {
            ++calls;
            if (n===41) throw a[0];
            return a[1]+n;
          }
          function change(a,n) {
            for (var k=0;k<2;k++) a[k]=a[k]+0.5;
            return observe(a,n);
          }
          var a=[0.25,1.25], s=0;
          for(var j=0;j<90;j++) {
            try { s+=change(a,j); } catch(e) { s-=e; }
            if(j===57) observe=function(a,n){ ++calls; return a[0]-n; };
          }
          print(s,calls,a[0],a[1]);
        "#;
        for step in [1, 7, 19, 41, u64::MAX] {
            assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
        }
    }
}
