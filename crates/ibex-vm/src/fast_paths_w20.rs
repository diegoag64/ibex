//! Wave 20 (`LLP 0007.022`) regression & GC-stress tests:
//! 1. Pure-C `PromiseResolve` (`BoundCallback(160)`) & plain-object `AwaitPromiseThen(572)`
//! 2. Extensible-dict `PIC_ABSENT` in `by_val_get` with O(1) bucket invalidation
//! 3. Pure-C `ObjectRest(407)` shape-transition cache & guarded `Array.prototype.reduce(cb, init)` inlining
//! 4. Fast bool/null/undefined `ToNumber` in `NUM_BINOP` / `OP_ADD` & inline 2/3-arg `Math.min` / `Math.max`
//!
//! @ref LLP 0007.022#3-verification-plan — Wave 20 regression & GC-stress verification

#[cfg(test)]
mod tests {
    use crate::{Vm, VmConfig};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_value::Value;

    fn run_vm(src: &str, gc_stress: bool) -> (Vm, Value) {
        let ibc = compile_source(src, &CompileOptions::default()).expect("compile");
        let cfg = VmConfig {
            lockdown: false,
            ..VmConfig::default()
        };
        let mut vm = Vm::new(cfg).expect("vm");
        vm.heap.gc_stress = gc_stress;
        vm.state.gc_stress = u32::from(gc_stress);
        vm.run_module(ibc).expect("run");
        let a = vm.roots.atoms.intern("__out");
        let g = Value::from_object(vm.roots.intrinsics.global_obj);
        let res = crate::object::get_prop_by_atom(&mut vm, g, a);
        (vm, res)
    }

    #[test]
    fn signed_by_val_keys_keep_full_identity_in_the_protocol_bucket() {
        use crate::abi::PIC_ABSENT;
        use crate::fast_paths::by_val_i16_key;
        use crate::pic_cache::record_by_val_get_raw;

        // The expected signed interval starts immediately after the last positive key.
        for i in i16::MIN..0 {
            assert_eq!(by_val_i16_key(i), 0xffff_0000 + (i32::from(i) + 32768) as u32);
        }
        for i in 0..=i16::MAX {
            assert_eq!(by_val_i16_key(i), 0x8000_0000 | i as u32);
        }
        // The hash ignores bit 15. An entry with the same shape and bucket still has
        // to match the full key. Exercise the entire upper tail in both fill orders.
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let sh = 23;
        for i in -10i16..0 {
            let name = by_val_i16_key(i);
            let reserved = i as u32;
            for keys in [[name, reserved], [reserved, name]] {
                vm.clear_dirty_caches();
                for key in keys {
                    record_by_val_get_raw(&mut vm, sh, key, PIC_ABSENT << 24, 0);
                }
                for key in keys {
                    assert!(vm.caches.by_val_get.iter().any(|e| e.shape_id == sh && e.key_str == key));
                }
            }
        }
    }

    #[test]
    fn signed_by_val_names_and_protocols_coexist() {
        let src = r#"
            function get(o,k) { return o[k]; }
            function put(o,k,v) { o[k]=v; }
            function tag(o) { return Object.prototype.toString.call(o); }
            function checks() {
              const ordinary = {"-2":42};
              const custom = {[Symbol.toStringTag]:"XX"};
              if (tag(ordinary)!=="[object Object]" || get(ordinary,-2)!==42) return 1;
              if (get(custom,-2)!==undefined || tag(custom)!=="[object XX]") return 2;

              let reads=0;
              const plain = {"-3":12};
              const thenable = {get then() { ++reads; return undefined; }};
              for (let i=0;i<3;++i) {
                Promise.resolve(plain);
                if (get(plain,-3)!==12 || get(thenable,-3)!==undefined) return 3;
                Promise.resolve(thenable);
                if (reads!==i+1) return 4;
              }

              const proto = {x:9};
              const handler = {apply(t, r, args) { return args[0]+1; }};
              const wrapped = new Proxy(x=>x,handler);
              let close=0;
              const it = {
                [Symbol.iterator]() { return this; },
                next() { return {value:11,done:false}; },
                return() { ++close; return {}; }
              };
              for (let i=0;i<3;++i) {
                const child = Object.create(proto);
                if (get(child,-6)!==undefined || child.x!==9) return 5;
                if (get(proto,-7)!==undefined || Symbol.for("key")!==Symbol.for("key")) return 6;
                if (get(handler,-5)!==undefined || wrapped(i)!==i+1) return 7;
                for (const key of [-4,-8,-9,-10]) if (get(it,key)!==undefined) return 8;
                for (const val of it) { if (val!==11) return 9; break; }
                if (close!==i+1 || get(it,-10)!==undefined) return 10;
              }

              const keys = [-32769,-32768,-10,-9,-8,-7,-6,-5,-4,-3,-2,-1,0,32767,32768,65534,65535,0x7ffeffff,0x7fff0000,0x7ffffffe];
              for (const o of [{}, []]) {
                const count = Array.isArray(o) ? 12 : keys.length;
                for (let i=0;i<count;++i) put(o,keys[i],i+1);
                for (let t=0;t<3;++t) {
                  for (let i=0;i<count;++i) {
                    const k = keys[i];
                    if (get(o,k)!==i+1+t || o[String(k)]!==i+1+t) return 11;
                    put(o,k,i+2+t);
                  }
                }
                o["-0"]=87;
                if (get(o,-0)!==get(o,0) || get(o,-0)===87) return 12;
              }
              return 0;
            }
            globalThis.__out = checks();
        "#;
        for stress in [false, true] {
            let (_, val) = run_vm(src, stress);
            assert_eq!(val.as_f64(), Some(0.0), "gc_stress={stress}");
        }
    }

    #[test]
    fn promise_resolution_rechecks_class_prototypes_and_observes_then_accessors() {
        let src = r#"
            class Box { constructor(x) { this.x = x; } }
            function pass(v) { return new Promise(resolve => resolve(v)); }
            async function run() {
                const b = new Box(3);
                let reads = 0;
                for (let i = 0; i < 4; i++) {
                    if ((await pass(b)) !== b || (await Promise.resolve(b)) !== b || (await b) !== b) throw 1;
                }
                const parent = { get then() { reads++; return resolve => resolve(7); } };
                Object.setPrototypeOf(Box.prototype, parent);
                const inherited = await pass(b);
                Object.setPrototypeOf(Box.prototype, Object.prototype);
                const again = (await b) === b;
                Object.defineProperty(Box.prototype, 'then', {
                    configurable: true, get() { reads++; throw 42; }
                });
                let caught;
                try { await Promise.resolve(b); } catch (e) { caught = e; }
                delete Box.prototype.then;
                const warm = (await pass(b)) === b;
                Object.setPrototypeOf(b, new Proxy({}, {
                    get(t, k) { if (k === 'then') { reads++; return resolve => resolve(9); } }
                }));
                const proxied = await b;
                globalThis.__out = JSON.stringify([inherited, again, caught, warm, proxied, reads]);
            }
            run();
        "#;
        for stress in [false, true] {
            let (mut vm, val) = run_vm(src, stress);
            assert_eq!(
                vm.format_value(val),
                "[7,true,42,true,9,3]",
                "gc_stress={stress}"
            );
        }
    }

    #[test]
    fn promise_resolution_keeps_null_and_object_prototype_proofs_separate() {
        let src = r#"
            let reads = 0;
            Object.defineProperty(Object.prototype, 'then', {
                configurable: true, get() { reads++; return undefined; }
            });
            for (let i = 0; i < 4; i++) {
                Promise.resolve(Object.create(null));
                Promise.resolve({});
            }
            delete Object.prototype.then;
            globalThis.__out = reads;
        "#;
        for stress in [false, true] {
            let (_, val) = run_vm(src, stress);
            assert_eq!(val.as_f64(), Some(4.0), "gc_stress={stress}");
        }
    }

    #[test]
    fn wave20_promise_resolve_dict_absent_object_rest_reduce_and_numbinop() {
        let src = r#"
            // 1. Extensible-dict PIC_ABSENT + O(1) bucket invalidation (PUT_BY_VAL, PUT_BY_ID, defineProperty)
            const dnull = Object.create(null);
            for (let i = 0; i < 12; i++) dnull["k" + i] = i;
            delete dnull.k2;
            let missNull = 0;
            for (let i = 0; i < 10; i++) {
                if (dnull["absentA"] === undefined) missNull++;
                if (dnull["absentB"] === undefined) missNull++;
                if (dnull["absentC"] === undefined) missNull++;
            }
            dnull["absentA"] = 101;
            dnull.absentB = 202;
            Object.defineProperty(dnull, "absentC", { value: 303, enumerable: true, configurable: true });
            const dictAfterAdd = [dnull["absentA"], dnull["absentB"], dnull["absentC"]];

            const dplain = {};
            for (let i = 0; i < 12; i++) dplain["p" + i] = i;
            delete dplain.p1;
            let missPlain = 0;
            for (let i = 0; i < 8; i++) {
                if (dplain["protoMiss"] === undefined) missPlain++;
            }
            Object.prototype.protoMiss = 888;
            const dictProtoAfter = dplain["protoMiss"];
            delete Object.prototype.protoMiss;

            // 2. Pure-C ObjectRest(407) shape-transition cache + edge cases
            let restSum = 0;
            for (let i = 0; i < 30; i++) {
                const props = { className: "c", children: "ch", key: "k", a: i, b: i * 2, c: 3 };
                const { className, children, key, ...rest } = props;
                restSum += rest.a + rest.b + rest.c + (className.length === 1 ? 0 : 100);
            }
            const { a: _a, ...emptyRest } = { a: 1 };
            const emptyRestKeys = Object.keys(emptyRest).length;
            let getterHits = 0;
            const withGetter = { a: 1, get b() { getterHits++; return 7; } };
            const { a: _ga, ...getterRest } = withGetter;
            let nullDestrThrew = false;
            try { const { ..._nr } = null; } catch (e) { nullDestrThrew = e instanceof TypeError; }

            // 3. Guarded Array.prototype.reduce(cb, init) inlining + bailouts
            const nums = [2, 5, 1, 9, 4];
            const rSum = nums.reduce((acc, x) => acc + x, 0);
            const rMax = nums.reduce((m, v) => (v > m ? v : m), -1);
            const rIdx = nums.reduce((acc, x, i) => acc + x * i, 10);
            const rEmpty = [].reduce((acc, x) => acc + x, 77);
            const rObj = ["x", "y"].reduce((o, k) => ({ ...o, [k]: 1 }), {});
            // Holey array bailout: must skip hole
            const holey = [3, , 7];
            let holeReduceSteps = 0;
            const rHoley = holey.reduce((acc, x) => (holeReduceSteps++, acc + x), 0);
            // Array.prototype.reduce override bailout
            const origReduce = Array.prototype.reduce;
            let customReduceCalls = 0;
            Array.prototype.reduce = function(fn, init) {
                customReduceCalls++;
                return origReduce.call(this, fn, init);
            };
            const rCustom = [1, 2].reduce((a, b) => a + b, 5);
            Array.prototype.reduce = origReduce;
            // null.reduce(cb, sideEffect()) must throw TypeError BEFORE evaluating init
            let sideEff = 0;
            let nullReduceThrew = false;
            try {
                const z = null;
                z.reduce((a, b) => a + b, (sideEff++, 0));
            } catch (e) {
                nullReduceThrew = e instanceof TypeError;
            }

            // 4. Fast bool/null/undefined ToNumber in NUM_BINOP / OP_ADD & inline 2/3-arg Math.min/max
            let boolSum = 0;
            for (let i = 0; i < 20; i++) {
                const diff = (i & 1) !== 0;
                boolSum += +diff + (diff - 0) + (true + 1) + (false + 2) + (null - 1);
            }
            const unops = [+true, +false, +null, Number.isNaN(+undefined), -true, ~false, "s" + true];
            const mm = [
                Math.min(5, 2, 8),
                Math.max(5, 2, 8),
                Math.min(3, 1),
                Math.max(3, 1),
                Object.is(Math.min(0, -0), -0),
                Object.is(Math.max(-0, 0), 0),
                Object.is(Math.min(1, -0, 0), -0),
                Number.isNaN(Math.min(1, NaN, 2)),
                Number.isNaN(Math.max(1, 2, NaN)),
            ];

            // 5. Pure-C PromiseResolve (BoundCallback 160) & plain-object AwaitPromiseThen (572)
            globalThis.__w20_async = null;
            let evilThenReads = 0;
            const evilThenable = { get then() { evilThenReads++; return (res) => res(999); } };
            async function* genObjects(n) {
                for (let i = 0; i < n; i++) {
                    await Promise.resolve();
                    yield { tag: "ev", seq: i };
                }
            }
            async function runAsync() {
                // One-shot guard: second resolve(evilThenable) and reject(evilThenable) must NOT touch .then
                const p1 = new Promise((resolve, reject) => {
                    resolve({ ok: 1 });
                    resolve(evilThenable);
                    reject(evilThenable);
                });
                const v1 = await p1;
                // Real thenable must still bail to Rust and invoke .then
                let goodThenCalled = 0;
                const p2 = new Promise((resolve) => {
                    resolve({ then(r) { goodThenCalled++; r(42); } });
                });
                const v2 = await p2;
                // Self-resolution cycle must reject with TypeError
                let selfRes;
                const pSelf = new Promise((r) => { selfRes = r; });
                selfRes(pSelf);
                let selfTypeErr = false;
                try { await pSelf; } catch (e) { selfTypeErr = e instanceof TypeError; }
                // Child promise chain (.then) must still settle child properly
                const pChain = new Promise((r) => r(10)).then((x) => x + 5);
                const vChain = await pChain;
                // Async generator yielding plain non-thenable objects
                let genSum = 0;
                for await (const item of genObjects(25)) {
                    genSum += item.seq;
                }
                globalThis.__w20_async = JSON.stringify({
                    v1Ok: v1.ok,
                    evilThenReads,
                    goodThenCalled,
                    v2,
                    selfTypeErr,
                    vChain,
                    genSum,
                });
            }
            runAsync();

            globalThis.__out = JSON.stringify({
                missNull,
                dictAfterAdd,
                missPlain,
                dictProtoAfter,
                restSum,
                emptyRestKeys,
                getterHits,
                getterB: getterRest.b,
                nullDestrThrew,
                rSum,
                rMax,
                rIdx,
                rEmpty,
                rObjX: rObj.x,
                rObjY: rObj.y,
                holeReduceSteps,
                rHoley,
                customReduceCalls,
                rCustom,
                sideEff,
                nullReduceThrew,
                boolSum,
                unops,
                mm,
            });
        "#;
        let expected = r#"{"missNull":30,"dictAfterAdd":[101,202,303],"missPlain":8,"dictProtoAfter":888,"restSum":1395,"emptyRestKeys":0,"getterHits":1,"getterB":7,"nullDestrThrew":true,"rSum":21,"rMax":9,"rIdx":60,"rEmpty":77,"rObjX":1,"rObjY":1,"holeReduceSteps":2,"rHoley":10,"customReduceCalls":1,"rCustom":8,"sideEff":0,"nullReduceThrew":true,"boolSum":80,"unops":[1,0,0,true,-1,-1,"strue"],"mm":[2,8,1,3,true,true,true,true,true]}"#;
        let expected_async = r#"{"v1Ok":1,"evilThenReads":0,"goodThenCalled":1,"v2":42,"selfTypeErr":true,"vChain":15,"genSum":300}"#;
        for gc_stress in [false, true] {
            let (mut vm, val) = run_vm(src, gc_stress);
            assert_eq!(vm.format_value(val), expected, "sync gc_stress={gc_stress}");
            let a = vm.roots.atoms.intern("__w20_async");
            let g = Value::from_object(vm.roots.intrinsics.global_obj);
            let async_res = crate::object::get_prop_by_atom(&mut vm, g, a);
            assert_eq!(
                vm.format_value(async_res),
                expected_async,
                "async gc_stress={gc_stress}"
            );
        }
    }

    #[test]
    fn wave22_dataview_flag_map_subclass_sym_and_gen_proto_fast_paths() {
        let src = r#"
            // 1. FLAG_DATAVIEW exactness across normal, mutated-shape, null-proto, plain objs
            const ab = new ArrayBuffer(16);
            const dv1 = new DataView(ab);
            const dv2 = new DataView(ab, 4, 8);
            dv2.extraProp = 123;
            Object.setPrototypeOf(dv2, null);
            const u8 = new Uint8Array(ab);
            const plain1 = { a: 1, b: 2 };
            const plain2 = Object.create(null);
            plain2.x = 9;
            let ivHits = 0;
            for (let i = 0; i < 40; i++) {
                if (ArrayBuffer.isView(dv1) && ArrayBuffer.isView(dv2) && ArrayBuffer.isView(u8)
                    && !ArrayBuffer.isView(plain1) && !ArrayBuffer.isView(plain2)
                    && !ArrayBuffer.isView(ab) && !ArrayBuffer.isView({}) && !ArrayBuffer.isView(null)) {
                    ivHits++;
                }
            }

            // 2. Map/Set subclass [Symbol.iterator] mega_get + prototype override invalidation
            class AccMap extends Map {
                add(k, v) { this.set(k, (this.get(k) || 0) + v); }
            }
            class AccSet extends Set {}
            const am = new AccMap();
            am.add("a", 3); am.add("b", 7);
            const as = new AccSet([10, 20]);
            let mapSum = 0, setSum = 0;
            for (let i = 0; i < 20; i++) {
                for (const [, v] of am) mapSum += v;
                for (const v of as) setSum += v;
            }
            AccMap.prototype[Symbol.iterator] = function* () { yield ["z", 100]; };
            let mapAfter = 0;
            for (const [, v] of am) mapAfter += v;

            // 3. Pure-C SetGeneratorProto(503) cache + mutated .prototype & non-object fallback
            function* gen(x) { yield x; yield x + 1; }
            let genSum = 0;
            let protoOk = 0;
            for (let i = 0; i < 30; i++) {
                const it = gen(i);
                if (Object.getPrototypeOf(it) === gen.prototype) protoOk++;
                for (const v of it) genSum += v;
            }
            const customProto = Object.create(Object.getPrototypeOf(gen.prototype));
            customProto.tag = 77;
            gen.prototype = customProto;
            const itCustom = gen(5);
            const customTag = itCustom.tag;
            let customSum = 0;
            for (const v of itCustom) customSum += v;
            gen.prototype = 42; // non-object fallback -> %GeneratorPrototype%
            const itFallback = gen(9);
            let fallbackSum = 0;
            for (const v of itFallback) fallbackSum += v;

            // 4. i16 PutByVal cache across 4K buckets
            const idxObj = {};
            for (let i = 0; i < 40; i++) idxObj[i] = i * 2;
            let idxSum = 0;
            for (let i = 0; i < 40; i++) idxSum += idxObj[i];

            globalThis.__out = JSON.stringify({
                ivHits, mapSum, setSum, mapAfter, genSum, protoOk, customTag, customSum, fallbackSum, idxSum
            });
        "#;
        let expected = r#"{"ivHits":40,"mapSum":200,"setSum":600,"mapAfter":100,"genSum":900,"protoOk":30,"customTag":77,"customSum":11,"fallbackSum":19,"idxSum":1560}"#;
        for gc_stress in [false, true] {
            let (mut vm, val) = run_vm(src, gc_stress);
            assert_eq!(vm.format_value(val), expected, "w22 gc_stress={gc_stress}");
        }
    }

    #[test]
    fn minor_gc_relocates_module_strings_and_evicts_only_young_cache_entries() {
        use crate::abi::{PIC_OWN_INLINE, PIC_PROTO_INLINE, PicEntry};
        use crate::pic_cache::{
            record_by_val_get, record_by_val_get_raw, record_by_val_put, record_mega_get_key_impl,
        };
        use ibex_value::HeapPtr32;

        let mut vm = Vm::new(VmConfig::default()).unwrap();
        vm.heap.gc_stress = false;
        vm.clear_dirty_caches();
        let key = vm.alloc_ascii(b"live module key").unwrap();
        assert!(vm.heap.is_nursery(key));
        let id = vm.roots.mod_strings.len();
        vm.roots.mod_strings.push(vec![key, HeapPtr32::NULL, key]);
        let own = PIC_OWN_INLINE << 24;
        record_by_val_get(&mut vm, 1, key, own, 0);
        record_by_val_put(&mut vm, 1, key, own, 0);
        record_by_val_get_raw(&mut vm, 2, 0x8000_0001, PIC_PROTO_INLINE << 24, key.raw());
        record_mega_get_key_impl(&mut vm, 3, PicEntry {
            shape_id: 3, aux_u32: key.raw(), slot: 0, kind_epoch: PIC_PROTO_INLINE,
        });
        assert_eq!(vm.caches_dirty & 7, 7);
        vm.collect_minor().unwrap();
        let promoted = vm.roots.mod_strings[id][0];
        assert_ne!(key, promoted);
        assert!(!promoted.is_null() && !vm.heap.is_nursery(promoted));
        assert_eq!(vm.roots.mod_strings[id], [promoted, HeapPtr32::NULL, promoted]);
        assert!(vm.caches.by_val_get.iter().all(|e| e.shape_id == 0));
        assert!(vm.caches.by_val_put.iter().all(|e| e.shape_id == 0));
        assert!(vm.caches.mega_get.iter().all(|e| e.shape_id == 0));
        assert_eq!(vm.caches_dirty & 7, 7);

        record_by_val_get(&mut vm, 1, promoted, own, 0);
        vm.collect_minor().unwrap();
        assert!(vm.caches.by_val_get.iter().any(|e| e.key_str == promoted.raw()));
        vm.collect_major().unwrap();
        assert!(vm.caches.by_val_get.iter().all(|e| e.shape_id == 0));
        let moved = vm.roots.mod_strings[id][0];
        assert!(!moved.is_null() && moved != promoted);
        assert_eq!(vm.roots.mod_strings[id], [moved, HeapPtr32::NULL, moved]);
    }

    #[test]
    fn wave23_minor_gc_tenured_cache_and_pic_survival() {
        let src = r#"
            const dict = Object.create(null);
            dict.alpha = 11;
            dict.beta = 22;
            class MyMap extends Map {}
            const mm = new MyMap([["x", 3], ["y", 7]]);
            const objMap = new Map();
            const objSet = new Set();
            const objKeys = [];
            for (let i = 0; i < 12; i++) {
                const k = { id: i };
                objKeys.push(k);
                objMap.set(k, i * 10);
                objSet.add(k);
            }
            function* g(n) { yield n; yield n + 1; }
            const freshProto = { tag: 5 };
            const child = Object.create(freshProto);
            child.own = 2;

            function churnNursery(n) {
                let s = 0;
                let last = null;
                for (let i = 0; i < n; i++) {
                    const tmp = [i, i + 1, i + 2, i + 3];
                    last = tmp;
                    s += last[0];
                }
                return s;
            }

            // Phase 1: warm caches and promote prototypes + object keys via initial minor GC.
            let total = 0;
            for (let i = 0; i < 40; i++) {
                total += (dict["alpha"] || 0) + (dict["missing_key"] || 0) + child.tag + child.own;
                const dynKey = "dyn_" + (i & 3);
                dict[dynKey] = i;
                total += dict[dynKey];
                total += objMap.get(objKeys[i % objKeys.length]) || 0;
                total += objSet.has(objKeys[i % objKeys.length]) ? 1 : 0;
                for (const [, v] of mm) total += v;
                for (const v of g(i & 3)) total += v;
                const { a, ...rest } = { a: 1, b: 2, c: 3 };
                total += a + rest.b + rest.c;
            }
            churnNursery(10000);

            // Phase 2: re-warm tenured entries and force multiple minor GCs while verifying
            // tenured caches + object-key collections stay valid and nursery entries never dangle.
            for (let r = 0; r < 6; r++) {
                churnNursery(10000);
                for (let i = 0; i < 30; i++) {
                    total += (dict["alpha"] || 0) + (dict["beta"] || 0) + (dict["missing_key"] || 0);
                    total += child.tag + child.own;
                    const dynKey = "dyn_" + (i & 3);
                    total += dict[dynKey];
                    total += objMap.get(objKeys[i % objKeys.length]) || 0;
                    total += objSet.has(objKeys[i % objKeys.length]) ? 1 : 0;
                    for (const [, v] of mm) total += v;
                    for (const v of g(2)) total += v;
                    const { a, ...rest } = { a: 1, b: 4, c: 5 };
                    total += a + rest.b + rest.c;
                }
            }
            // Mutate prototype after minor GCs to confirm epoch invalidation still works.
            freshProto.tag = 99;
            total += child.tag;
            globalThis.__out = String(total);
        "#;
        let run_small_nursery = |gc_stress: bool| {
            let ibc = compile_source(src, &CompileOptions::default()).expect("compile");
            let cfg = VmConfig {
                lockdown: false,
                max_heap_bytes: 2 * 1024 * 1024, // 256 KiB nursery -> deterministic minor GCs
                ..VmConfig::default()
            };
            let mut vm = Vm::new(cfg).expect("vm");
            vm.heap.gc_stress = gc_stress;
            vm.state.gc_stress = u32::from(gc_stress);
            vm.run_module(ibc).expect("run");
            let a = vm.roots.atoms.intern("__out");
            let g = Value::from_object(vm.roots.intrinsics.global_obj);
            let val = crate::object::get_prop_by_atom(&mut vm, g, a);
            (vm, val)
        };
        let (mut vm0, val0) = run_small_nursery(false);
        let out0 = vm0.format_value(val0);
        assert!(vm0.heap.minor_gcs >= 3, "expected >= 3 minor GCs, got {}", vm0.heap.minor_gcs);
        // Verify that tenured-only minor GCs do NOT bump proto_epoch:
        // record proto_epoch after promotion, then churn nursery again.
        let epoch_before = vm0.shapes.proto_epoch;
        let minors_before = vm0.heap.minor_gcs;
        let majors_before = vm0.heap.major_gcs;
        let churn = compile_source(
            "let s = 0; let last = null; for (let i = 0; i < 12000; i++) { const o = [i, i + 1]; last = o; s += last[0]; } globalThis.__c = s;",
            &CompileOptions::default(),
        )
        .expect("compile churn");
        vm0.run_module(churn).expect("run churn");
        assert!(vm0.heap.minor_gcs > minors_before, "churn must trigger >= 1 minor GC");
        if vm0.heap.major_gcs == majors_before {
            assert_eq!(
                vm0.shapes.proto_epoch, epoch_before,
                "tenured-only minor GC must not bump proto_epoch"
            );
        }
        let (mut vm1, val1) = run_small_nursery(true);
        let out1 = vm1.format_value(val1);
        assert_eq!(out0, out1, "gc_stress=true must match gc_stress=false");
    }

    #[test]
    fn object_assign_invalidates_prototype_on_every_overwrite() {
        let src = r#"
            const proto = { x: 0 };
            const child = Object.create(proto);
            const source = { x: 0 };
            globalThis.__out = function (x) {
                source.x = x;
                Object.assign(proto, source);
                return child.x;
            };
        "#;
        for stress in [false, true] {
            let (mut vm, write) = run_vm(src, stress);
            let saved = vm.push_root(write);
            for x in [1.0, 2.0, 3.0] {
                let before = vm.state.proto_mutation_epoch;
                let result = vm
                    .call_value(vm.root_at(saved), Value::UNDEFINED, &[Value::from_f64(x)])
                    .unwrap();
                assert_eq!(result.as_f64(), Some(x));
                assert_ne!(
                    vm.state.proto_mutation_epoch, before,
                    "write {x}, gc_stress={stress}"
                );
            }
            vm.pop_roots(saved);
        }
    }

    #[test]
    fn wave24_copy_data_props_assign_overflow_synth_pics_and_fp_index() {
        let src = r#"
            // 1. CopyDataProperties(574) + Object.assign overflow caching & non-writable guard
            const eight = { a: 1, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7, h: 8 };
            const srcOv = {};
            for (const k of ["p1", "p2", "p3", "p4", "p5", "p6"]) srcOv[k] = k.length;
            let assignSum = 0;
            for (let i = 0; i < 30; i++) {
                const c1 = Object.assign({}, eight, { h: i });
                const c2 = { ...eight, ...(i % 2 === 0 && { extra: 9 }), ...false, ...42, ...null, ...undefined };
                const c3 = { ...srcOv, z: 1 };
                assignSum += c1.a + c1.h + c2.e + (c2.extra || 0) + c3.p6 + c3.z;
            }
            const strSpread = { ..."hi" };
            // Non-writable own property: CopyDataProperties overwrites configurable non-writable,
            // but MUST NOT poison assign_cache so Object.assign still throws TypeError!
            const roSrc = { x: 10 };
            let roThrew = 0;
            for (let i = 0; i < 4; i++) {
                const roDst = {};
                Object.defineProperty(roDst, "x", { value: 1, writable: false, enumerable: true, configurable: true });
                const roCopy = { ...roDst, ...roSrc };
                assignSum += roCopy.x;
                const roDst2 = {};
                Object.defineProperty(roDst2, "x", { value: 1, writable: false, enumerable: true, configurable: true });
                try { Object.assign(roDst2, roSrc); } catch (_) { roThrew++; }
            }

            // 2. Boolean / Symbol / polymorphic Closure PIC + mega_get + prototype invalidation
            const symA = Symbol.for("w24.a");
            const symB = Symbol("w24.desc");
            const fns = [
                function f0() {}, function f1() {}, function f2() {},
                function f3() {}, function f4() {}, function f5() {},
            ];
            fns[0].p0 = 1; fns[1].p1 = 2; fns[2].p2 = 3; fns[3].p3 = 4; fns[4].p4 = 5; fns[5].p5 = 6;
            fns[5].defaultProps = 77;
            let picSum = 0;
            for (let i = 0; i < 20; i++) {
                const bv = (i & 1) === 0;
                if (bv.then === undefined) picSum += 1;
                if (symA.defaultProps === undefined) picSum += 1;
                if (symB.description === "w24.desc") picSum += 1;
                const fn = fns[i % fns.length];
                picSum += fn.defaultProps || 0;
            }
            Boolean.prototype.__w24 = 33;
            Symbol.prototype.__w24 = 44;
            const protoMut = (true).__w24 + symA.__w24;
            delete Boolean.prototype.__w24;
            delete Symbol.prototype.__w24;

            // 3. Hardware FP-to-u32 index decode edge cases (+0, -0, 0.5, -1, NaN, Infinity, 2^31-1)
            const arr = [10, 20, 30];
            const ta = new Float64Array([1.5, 2.5, 3.5]);
            const str = "xyz";
            const negZero = -0.0;
            arr[negZero] = 11;
            ta[negZero] = 1.25;
            const idxChecks = [
                arr[0], arr[negZero], arr[0.5], arr[-1], arr[NaN], arr[Infinity], arr[2147483647],
                ta[0], ta[negZero], ta[0.5], ta[-1], ta[NaN],
                str[0], str[negZero], str[0.5], str[-1], str[NaN],
            ].map((v) => String(v)).join(",");

            // 4. Zero-Mov for..of Map.entries() + destructuring + pure numeric CallProp1/2
            const mp = new Map([["k1", 10], ["k2", 20], ["k3", 30]]);
            let iterSum = 0;
            for (let r = 0; r < 10; r++) {
                for (const [k, v] of mp.entries()) {
                    iterSum += k.length + Math.abs(v - r) + Math.min(r + 1, v - 1);
                }
            }

            globalThis.__out = JSON.stringify({
                assignSum, strSpread, roThrew, picSum, protoMut, idxChecks, iterSum,
            });
        "#;
        let expected = r#"{"assignSum":880,"strSpread":{"0":"h","1":"i"},"roThrew":4,"picSum":291,"protoMut":77,"idxChecks":"11,11,undefined,undefined,undefined,undefined,undefined,1.25,1.25,undefined,undefined,undefined,x,x,undefined,undefined,undefined","iterSum":689}"#;
        for gc_stress in [false, true] {
            let (mut vm, val) = run_vm(src, gc_stress);
            assert_eq!(vm.format_value(val), expected, "w24 gc_stress={gc_stress}");
        }
    }

    #[test]
    fn wave25d_call_apply_rest_string_at_map_keys_and_jit_len_getter() {
        let src = r#"
            // 1. Prettier Q("at") / Z2 / nr3 pattern: 1-elem rest array + e.call(n) + fn.apply(n, o)
            function Ku(t) { return this[t < 0 ? this.length + t : t]; }
            const Q = (name, pred) => (flag, recv, ...rest) =>
                (flag | 1) && recv == null ? undefined : (pred.call(recv) ?? recv[name]).apply(recv, rest);
            const qAt = Q("at", function() {
                if (Array.isArray(this) || typeof this === "string") return Ku;
            });
            const arrPacked = [10, 20, 30, 40];
            const arrMixed = ["a", { v: 2 }, 3];
            const arrHoley = new Array(3);
            arrHoley[0] = 7;
            arrHoley[2] = 9;
            let qSum = 0;
            for (let i = 0; i < 40; i++) {
                qSum += qAt(0, arrPacked, -1);
                qSum += qAt(0, arrPacked, 0);
                qSum += qAt(0, arrMixed, 1).v;
                if (qAt(0, "hello", -1) === "o") qSum += 1;
                if (qAt(0, null, -1) === undefined) qSum += 1;
            }
            // Also exercise multi-elem / 0-elem rest arrays, PackedDouble apply, HoleyValues apply,
            // arguments-object apply, and chained Function.prototype.call.apply!
            function sumArgs(a, b, c) { return (a || 0) + (b || 0) + (c || 0) + this.base; }
            const ctx = { base: 100 };
            const restMulti = (...xs) => sumArgs.apply(ctx, xs);
            const applyEdge = [
                restMulti(),
                restMulti(5),
                restMulti(5, 6),
                restMulti(5, 6, 7),
                sumArgs.apply(ctx, [1.5, 2.5]),
                sumArgs.apply(ctx, arrHoley),
                sumArgs.call(ctx, 11),
                sumArgs.call(ctx),
                (function() { return sumArgs.apply(ctx, arguments); })(3, 4, 5),
                Function.prototype.call.apply(sumArgs, [ctx, 8, 9]),
            ];

            // 2. String.prototype.at & Array.prototype.at (ASCII, Latin-1, UTF-16, neg, OOB, undef, NaN, via .apply)
            const sAscii = "abcdef";
            const sLat1 = "caf\u00e9";
            const sU16 = "a\u2603z";
            const atChecks = [
                sAscii.at(0), sAscii.at(-1), sAscii.at(6), sAscii.at(-7),
                sAscii.at(), sAscii.at(undefined), sAscii.at(NaN), sAscii.at(1.9),
                sLat1.at(-1), sU16.at(1),
                String.prototype.at.apply(sAscii, [-2]),
                Array.prototype.at.apply(arrPacked, [-2]),
                Array.prototype.at.apply(arrMixed, [-3]),
            ].map((v) => String(v)).join(",");

            // 3. Array.isArray via CallThis1 (non-prop) & CallProp1 + Proxy target
            const isArrRef = Array.isArray;
            const proxyArr = new Proxy([1, 2], {});
            let isArrCnt = 0;
            for (let i = 0; i < 20; i++) {
                if (Array.isArray(arrPacked)) isArrCnt += 1;
                if (!Array.isArray("str")) isArrCnt += 1;
                if (isArrRef.call(Array, arrMixed)) isArrCnt += 1;
                if (Array.isArray(proxyArr)) isArrCnt += 1;
            }

            // 4. Map.keys() / values() / entries() + Set.values() + Array.values() + epoch reset on clear/delete
            const m = new Map([["a", 1], ["b", 2], ["c", 3], ["d", 4]]);
            const mNum = new Map([[10, 100], [20, 200], [NaN, 300]]);
            const st = new Set(["x", "y", "z"]);
            let collSum = 0;
            for (let r = 0; r < 15; r++) {
                for (const k of m.keys()) collSum += m.get(k);
                for (const v of m.values()) collSum += v;
                for (const [k, v] of m.entries()) collSum += k.length + v;
                for (const s of st.values()) collSum += st.has(s) ? 1 : 0;
                for (const x of arrPacked.values()) collSum += x;
                collSum += mNum.get(10) + mNum.get(NaN) + (mNum.has(99) ? 1 : 0);
            }
            // Live clear() mid-iteration must observe epoch bump and terminate cleanly
            const mClear = new Map([["k1", 1], ["k2", 2], ["k3", 3]]);
            const seenClear = [];
            for (const k of mClear.keys()) {
                seenClear.push(k);
                if (k === "k1") mClear.clear();
            }
            // Delete next key mid-iteration must skip SV_EMPTY hole cleanly
            const mDel = new Map([["p", 1], ["q", 2], ["r", 3]]);
            const seenDel = [];
            for (const k of mDel.keys()) {
                seenDel.push(k);
                if (k === "p") mDel.delete("q");
            }

            // 5. Object with prototype getter `.length` (StackPool pattern for JIT/INT GetLength)
            class StackLike {
                constructor() { this.head = -1; }
                get length() { return this.head + 1; }
            }
            const sk = new StackLike();
            let lenGetterSum = 0;
            for (let i = 0; i < 30; i++) {
                sk.head = i & 7;
                lenGetterSum += sk.length;
            }

            globalThis.__out = JSON.stringify({
                qSum, applyEdge, atChecks, isArrCnt, collSum, seenClear, seenDel, lenGetterSum,
            });
        "#;
        let expected = r#"{"qSum":2160,"applyEdge":[100,105,111,118,104,116,111,100,112,117],"atChecks":"a,f,undefined,undefined,a,a,a,b,é,☃,e,30,a","isArrCnt":80,"collSum":8055,"seenClear":["k1"],"seenDel":["p","r"],"lenGetterSum":129}"#;
        for gc_stress in [false, true] {
            let (mut vm, val) = run_vm(src, gc_stress);
            assert_eq!(vm.format_value(val), expected, "w25d gc_stress={gc_stress}");
        }
    }

    #[test]
    fn dictionary_invalidation_visits_all_ways_and_preserves_colliding_shapes() {
        use crate::abi::{PIC_OWN_INLINE, PicEntry};
        use crate::fast_paths::{record_by_val_put_raw, record_mega_put_key};
        use crate::pic_cache::{record_by_val_get_raw, record_mega_get_key_impl};

        let mut vm = Vm::new(VmConfig::default()).unwrap();
        vm.clear_dirty_caches();
        for shape_id in [23, 151] {
            let entry = PicEntry { shape_id, kind_epoch: PIC_OWN_INLINE, ..PicEntry::default() };
            for key in [0, 1, 0x300, 0x1007, 0xffff_fffe] {
                record_mega_get_key_impl(&mut vm, key, entry);
                record_mega_put_key(&mut vm, key, entry);
                record_by_val_put_raw(&mut vm, shape_id, key, PIC_OWN_INLINE << 24, 0);
                // High bits make four distinct raw keys with the same bucket.
                for way in 0..4 {
                    let raw = key ^ (way << 20);
                    record_by_val_get_raw(&mut vm, shape_id, raw, PIC_OWN_INLINE << 24, 0);
                }
            }
        }
        let counts = |vm: &Vm, shape| {
            [
                vm.caches.by_val_get[..4096].iter().filter(|e| e.shape_id == shape).count(),
                vm.caches.by_val_get[4096..].iter().filter(|e| e.shape_id == shape).count(),
                vm.caches.by_val_put.iter().filter(|e| e.shape_id == shape).count(),
                vm.caches.mega_get.iter().filter(|e| e.shape_id == shape).count(),
                vm.caches.mega_put.iter().filter(|e| e.shape_id == shape).count(),
            ]
        };
        let other = counts(&vm, 151);
        assert!(counts(&vm, 23).into_iter().chain(other).all(|n| n > 0));
        vm.invalidate_dict_caches_for_shape(23);
        assert_eq!(counts(&vm, 23), [0; 5]);
        assert_eq!(counts(&vm, 151), other);
        vm.invalidate_dict_caches_for_shape(151);
        assert_eq!(counts(&vm, 151), [0; 5]);
        vm.clear_dirty_caches();
        assert_eq!(vm.caches.lookup_blocks, [0; 128]);
    }

    #[test]
    fn dictionary_invalidation_covers_every_pair_and_odd_singletons() {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        for pos in 0..64 {
            vm.clear_dirty_caches();
            let shape = 41;
            let other = shape + 128;
            // Direct-mapped puts can occupy the odd slot of a pair.
            let idx = 960 + pos;
            vm.note_lookup_write(16, shape, idx);
            vm.caches.mega_put[idx].shape_id = shape;
            vm.note_lookup_write(16, other, idx ^ 1);
            vm.caches.mega_put[idx ^ 1].shape_id = other;

            let base = 4032 + (pos & !1);
            vm.note_lookup_write(1, shape, base);
            vm.caches.by_val_get[4096 + base + 1].shape_id = shape;
            vm.invalidate_dict_caches_for_shape(shape);
            assert_eq!(vm.caches.mega_put[idx].shape_id, 0);
            assert_eq!(vm.caches.by_val_get[4096 + base + 1].shape_id, 0);
            assert_eq!(vm.caches.mega_put[idx ^ 1].shape_id, other);
            vm.invalidate_dict_caches_for_shape(other);
            assert_eq!(vm.caches.mega_put[idx ^ 1].shape_id, 0);
        }
    }

    #[test]
    fn opening_map_keys_observes_iterator_prototype_changes() {
        let src = r#"
            const m = new Map([[1, 0], [2, 0]]);
            const proto = Object.getPrototypeOf(m.keys());
            const next = proto.next;
            function scan() {
                let s = '';
                for (const k of m.keys()) s += k;
                return s;
            }
            for (let i = 0; i < 32; i++) scan();
            const out = [scan()];
            let reads = 0;
            Object.defineProperty(proto, 'next', {
                configurable: true, get() { reads++; return next; }
            });
            out.push(scan(), reads);
            Object.defineProperty(proto, 'next', { configurable: true, value: next });
            proto[Symbol.iterator] = function() { return [7, 8][Symbol.iterator](); };
            out.push(scan());
            delete proto[Symbol.iterator];
            out.push(scan());
            m.keys = () => [9];
            out.push(scan());
            globalThis.__out = out.join('/');
        "#;
        for gc_stress in [false, true] {
            let (mut vm, val) = run_vm(src, gc_stress);
            assert_eq!(
                vm.format_value(val),
                "12/12/1/78/12/9",
                "gc_stress={gc_stress}"
            );
        }
    }

    #[test]
    fn native_character_reads_handle_utf16_and_index_coercion() {
        let src = r#"
            function arg(i) { return i; }
            function read(s, i) { return s.charCodeAt(arg(i)); }
            function at(s, i) { return s.charAt(arg(i)); }
            const big = 'a'.repeat(8192) + 'z';
            let seen = '';
            const index = { valueOf() { seen += 'i'; return 1.8; } };
            const text = { charCodeAt: String.prototype.charCodeAt,
                toString() { seen += 's'; return 'AB'; } };
            globalThis.__out = [
                read('abc', -0.5), read('abc', 1.99), read('abc', NaN),
                read('abc', undefined), read('abc', 2 ** 32),
                read('', -0.5), read('abc', -Infinity), read('abc', Infinity),
                read('é', -0), read('😀', 0), read('😀', 1),
                read(big, 8192), read(big.slice(5), 8187), read(text, index), seen,
                at('abc', -0.5), at('abc', -1).length, at('abc', NaN),
                at('abc', undefined), at('abc', index), at('é', 0), seen
            ].join('/');
        "#;
        for gc_stress in [false, true] {
            let (mut vm, val) = run_vm(src, gc_stress);
            assert_eq!(
                vm.format_value(val),
                "97/98/97/97/NaN/NaN/NaN/NaN/233/55357/56832/122/122/66/si/a/0/a/a/b/é/sii",
                "gc_stress={gc_stress}"
            );
        }
    }

    #[test]
    fn native_number_tests_skip_coercion() {
        let src = r#"
            function checks(x) {
                return [Number.isFinite, Number.isNaN, Number.isInteger, Number.isSafeInteger]
                    .map(f => +f(x)).join('');
            }
            const values = [NaN, Infinity, -0, 0.125, 2 ** 53 - 1, -(2 ** 53), 1n, '3',
                { valueOf() { throw 'coercion'; } }];
            globalThis.__out = values.map(checks).join('/');
        "#;
        for gc_stress in [false, true] {
            let (mut vm, val) = run_vm(src, gc_stress);
            assert_eq!(
                vm.format_value(val),
                "0100/0000/1011/1000/1011/1010/0000/0000/0000",
                "gc_stress={gc_stress}"
            );
        }
    }

    #[test]
    fn saved_min_and_max_observe_arguments_and_signed_zero() {
        let src = r#"
            const ops = {lo: Math.min, hi: Math.max};
            // Evaluate an argument after the property read to exercise CallThis2.
            function arg(x) { return x; }
            function lo(a, b) { return ops.lo(a, arg(b)); }
            function hi(a, b) { return ops.hi(a, arg(b)); }
            for (let i = 0; i < 32; i++) { lo(i, 2); hi(i, 2); }
            function replace() { ops.lo = (a, b) => a + b; return 3; }
            let seen = '';
            const box = n => ({valueOf() { seen += n; return n; }});
            globalThis.__out = [
                lo(2, Infinity), hi(-4, 3), Object.is(lo(0, -0), -0),
                Object.is(hi(-0, 0), 0), Number.isNaN(lo(1, NaN)), Number.isNaN(hi(NaN, 1)),
                hi(box(8), box(2)), seen, ops.lo(2, replace()), lo(2, 3)
            ].join('/');
        "#;
        for gc_stress in [false, true] {
            let (mut vm, val) = run_vm(src, gc_stress);
            assert_eq!(
                vm.format_value(val),
                "2/3/true/true/true/true/8/82/2/5",
                "gc_stress={gc_stress}"
            );
        }
    }

    #[test]
    fn collection_lookup_checks_the_key_and_live_method() {
        let src = r#"
            const m = new Map(), s = new Set();
            for (let i = 0; i < 80; i++) { m.set(i, i + 10); s.add(i); }
            function probe(i) { return [m.get(i), m.has(i), s.has(i)].join('/'); }
            const a = [probe(-0), probe(79), probe(80), probe(1.5)];
            m.delete(1); s.delete(1);
            a.push(probe(1));
            m.set(1, 'new'); s.add(1);
            a.push(probe(1));
            m.clear(); s.clear();
            for (let i = 9; i >= 0; i--) { m.set(i, i); s.add(i); }
            m.set(NaN, 'nan'); s.add(NaN);
            a.push(probe(0), probe(8), probe(NaN), probe(536870912));
            m.get = x => 'override' + x;
            Set.prototype.has = () => false;
            a.push(probe(3));
            globalThis.__out = a.join('|');
        "#;
        let expected = "10/true/true|89/true/true|/false/false|/false/false|/false/false|new/true/true|0/true/true|8/true/true|nan/true/true|/false/false|override3/true/false";
        for gc_stress in [false, true] {
            let (mut vm, val) = run_vm(src, gc_stress);
            assert_eq!(vm.format_value(val), expected, "gc_stress={gc_stress}");
        }
    }

    #[test]
    fn wave25e_tail_native_router_starts_ends_with2_push_props_and_spread_throw() {
        let src = r#"
            // 1. 2-arg String.prototype.startsWith / endsWith edge cases (including NaN, neg, OOB, undef)
            const s = "abcdef";
            const sw = [
                s.startsWith("abc"),
                s.startsWith("cd", 2),
                s.startsWith("cd", 3),
                s.startsWith("ab", -5),
                s.startsWith("ab", NaN),
                s.startsWith("ab", undefined),
                s.startsWith("", 99),
                s.endsWith("ef"),
                s.endsWith("cd", 4),
                s.endsWith("cd", 3),
                s.endsWith("", 0),
                s.endsWith("ab", 2),
                s.endsWith("a", -1),
                s.endsWith("a", NaN),
                s.endsWith("ef", undefined),
                s.endsWith("ef", 99),
            ].map((b) => (b ? 1 : 0)).join("");

            // 2. Object.prototype.hasOwnProperty / Object.hasOwn on ordinary, empty, array, proto
            const proto = { inherited: 1 };
            const obj = Object.create(proto);
            obj.own = 42;
            const empty = {};
            const arr = [10, , 30];
            const ho = [
                Object.prototype.hasOwnProperty.call(obj, "own"),
                Object.prototype.hasOwnProperty.call(obj, "inherited"),
                Object.prototype.hasOwnProperty.call(obj, "missing"),
                Object.hasOwn(obj, "own"),
                Object.hasOwn(empty, "x"),
                Object.hasOwn(arr, "0"),
                Object.hasOwn(arr, "1"),
                Object.hasOwn(arr, "2"),
                Object.hasOwn(arr, "length"),
            ].map((b) => (b ? 1 : 0)).join("");

            // 3. Array.prototype.push on non-extensible / array with own props MUST NOT bypass check
            const aNE = [1, 2];
            aNE.extra = 9;
            Object.preventExtensions(aNE);
            let neThrew = 0;
            try { aNE.push(3); } catch (_) { neThrew++; }
            try { aNE.push(3, 4); } catch (_) { neThrew++; }

            // 4. Map.get/has + Set.has (string & numeric & NaN & object keys) through 6-arg tail router
            const mStr = new Map([["a", 1], ["b", 2], ["c", 3], ["d", 4], ["e", 5]]);
            const mNum = new Map([[1, 10], [2, 20], [NaN, 30], [0, 40]]);
            const ok = { k: 1 };
            const mObj = new Map([[ok, 77]]);
            const st = new Set(["x", "y", "z", "w", "v"]);
            let coll = 0;
            for (let i = 0; i < 20; i++) {
                coll += mStr.get("d") + (mStr.has("z") ? 100 : 0);
                coll += mNum.get(2) + mNum.get(NaN) + mNum.get(-0);
                coll += mObj.get(ok);
                coll += st.has("w") ? 1 : 0;
                coll += st.has("nope") ? 100 : 0;
            }

            // 5. Throwing / exhausted spread `[...gen]` and `[...map]` (no double-execution on throw!)
            let sideEffects = 0;
            function* throwingGen() {
                sideEffects++;
                yield 1;
                throw new Error("boom");
            }
            let caught = 0;
            function runSpread(it) {
                try {
                    return [...it];
                } catch (e) {
                    caught++;
                    return e.message;
                }
            }
            let lastMsg = "";
            for (let i = 0; i < 10; i++) {
                lastMsg = runSpread(throwingGen());
            }
            // Also verify `[...map]` on a hot function with normal completion
            function spreadMap(mp) { return [...mp]; }
            let mapSpreadLen = 0;
            for (let i = 0; i < 10; i++) {
                mapSpreadLen += spreadMap(mStr).length;
            }

            globalThis.__out = JSON.stringify({
                sw, ho, neThrew, neLen: aNE.length, coll, sideEffects, caught, lastMsg, mapSpreadLen,
            });
        "#;
        let expected = r#"{"sw":"1101111110110011","ho":"100101011","neThrew":2,"neLen":2,"coll":3440,"sideEffects":10,"caught":10,"lastMsg":"boom","mapSpreadLen":50}"#;
        for gc_stress in [false, true] {
            let (mut vm, val) = run_vm(src, gc_stress);
            assert_eq!(vm.format_value(val), expected, "w25e gc_stress={gc_stress}");
        }
    }
}
