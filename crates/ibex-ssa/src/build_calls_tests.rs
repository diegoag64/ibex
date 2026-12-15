use ibex_compile::{CompileOptions, compile_source};
use ibex_vm::{Vm, VmConfig};

#[test]
fn bounded_fields_keep_fractional_values_and_resume_after_a_store() {
    use crate::hir::HirOp;
    crate::slots::check_storage_case(
        r#"
        function limit() {
            this.x = this.x > 0 ? (this.x > 1 ? 1 : this.x) : 0;
            this.y = this.y > 0 ? (this.y > 1 ? 1 : this.y) : 0;
            this.z = this.z > 0 ? (this.z > 1 ? 1 : this.z) : 0;
        }
        var p = { x: 0.25, y: 1.75, z: 0.5, limit: limit }, hits = 0;
        for (var i = 0; i < 80; i++) p.limit();
        var result = p.x + p.y + p.z;
        p.x = -2;
        Object.defineProperty(p, "y", { get() { ++hits; throw 1; } });
        try { p.limit(); } catch (e) { result += hits + p.x; }
        "#,
        2.75,
        |h| h.insts.iter().filter(|i| !i.dead && matches!(i.op,
            HirOp::StoreObjSlot { val, .. } if matches!(h.inst(val).op, HirOp::BlockParam { .. })
        )).count() == 3,
    );
}

fn check_indexed_call(src: &str, result: f64) {
    let bc = compile_source(src, &CompileOptions::default()).unwrap();
    let run = |jit| {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        if jit {
            crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 4);
        }
        vm.run_module(bc.clone()).unwrap();
        if jit {
            assert!(crate::driver_jit::runtime_jit_stats(&vm).unwrap().0 > 0);
        }
        (vm.get_global("result").as_f64(), vm.fuel_spent())
    };
    let expected = run(false);
    assert_eq!(expected.0, Some(result));
    assert_eq!(run(true), expected);
}

#[test]
fn field_push_keeps_the_native_guard_and_resumes_at_the_call() {
    let src = r#"
        function append(v) { this.items.push(v) }
        let b = {items: [], append}, n = 0;
        for (let i = 0; i < 32; ++i) {
            if (b.append({i}) !== undefined || b.items[i].i !== i) throw "append";
        }
        b.items = [1, 2];
        b.append(-0);
        if (!Object.is(b.items[2], -0)) throw "negative zero";
        b.items.length = 1;
        Object.defineProperty(b.items, "length", {writable: false});
        try { b.append(3) } catch (e) { n += 1 }
        if (b.items.length !== 1) throw "length";
        b.items = [];
        Object.preventExtensions(b.items);
        try { b.append(4) } catch (e) { n += 10 }
        if (b.items.length !== 0) throw "extension";
        b.items = [];
        Object.defineProperty(b.items, "push", {get() {
            n += 100; return function(v) { if (this === b.items) n += v };
        }});
        b.append(5);
        b.items = [];
        Array.prototype.push = function(v) { if (this === b.items) n += v };
        b.append(6);
        globalThis.result = n;
    "#;
    let bc = compile_source(src, &CompileOptions::default()).unwrap();
    let run = |jit| {
        let mut vm = Vm::new(VmConfig { lockdown: false, ..Default::default() }).unwrap();
        if jit {
            crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 4);
        }
        vm.run_module(bc.clone()).unwrap();
        if jit {
            assert!(vm.modules[0].jit_fns[1].is_some());
        }
        (vm.get_global("result").as_f64(), vm.fuel_spent())
    };
    let expected = run(false);
    assert_eq!(expected.0, Some(122.0));
    assert_eq!(run(true), expected);
}

#[test]
fn numeric_record_keeps_saved_method_across_argument_getter() {
    use crate::hir::HirOp;
    let src = r#"
        function Record() { this.value = 0; writes++ }
        function Factor() { this.k = 2 }
        Factor.prototype.scale = function(x) { return this.k*x+1 };
        function branch(f, source) {
            let r = new Record(), x = f.scale(source.arg);
            let q = x*x - 3*source.penalty;
            if (q > 0) r.value = q;
            else r.value = -1;
            return r;
        }
        let writes = 0, reads = 0, f = new Factor();
        let source = {penalty: 3, get arg() {
            if (++reads === 65) Factor.prototype.scale = function() { return 0 };
            return reads % 2 === 0 ? -1 : 3;
        }};
        let sum = 0;
        for (let i=0; i<66; ++i) sum += branch(f, source).value;
        globalThis.result = sum + reads + writes;
    "#;
    crate::slots::check_storage_case(src, 1419.0, |h| {
        h.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::Construct { .. }))
            && h.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::GuardClosureFn { val, .. }
                if matches!(h.inst(val).op, HirOp::GetById { .. })))
            && h.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::ChargeCallFuel { count: 1, .. }))
    });
}

#[test]
fn direct_pairs_grow_beside_full_size_instances_of_the_same_shape() {
    let src = r#"
        function Pair(head, tail) { this.head = head; this.tail = tail }
        function change(n) { return n+1 }
        function map(p) {
            if (p === null) return null;
            let tail = p.tail;
            return new Pair(change(p.head),
                tail === null ? null : new Pair(change(tail.head), map(tail.tail)));
        }
        function grow(x,n) {
            x.extra=n;
            x.child={n:n};
            x.extra+=x.child.n;
            return x.extra;
        }
        var xs = new Pair(1, new Pair(2, new Pair(3, null)));
        var wide=xs.tail.tail, first=map(xs), last, sum=0;
        for (let i=0; i<80; ++i) {
            last=map(xs);
            sum+=grow(first,1)+grow(last,2);
            if(last.extra!==4 || first.extra!==2 || last.tail.head!==3) throw i;
        }
        if (first.child===last.child || sum!==480 || grow(wide,3)!==6) throw 100;
        last.fifth=first; first.fifth=last; wide.fifth=last;
        if (wide.fifth!==last || wide.head!==3 || wide.child.n!==3) throw 102;
        if (last.fifth!==first || first.fifth!==last || last.child.n!==2) throw 101;
    "#;
    let bc = compile_source(src, &CompileOptions { is_script: true, ..Default::default() }).unwrap();
    for limit in [32 << 20, ibex_heap::DEFAULT_MAX_HEAP_BYTES] {
        let run = |jit| {
            let mut vm = Vm::new(VmConfig { max_heap_bytes: limit, ..Default::default() }).unwrap();
            if jit {
                crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 4);
            }
            vm.run_module(bc.clone()).unwrap();
            let compact = jit && limit >= ibex_heap::DEFAULT_MAX_HEAP_BYTES && !vm.heap.gc_stress
                && std::env::var_os("IBEX_JIT_NO_DIRECT_PAIR").is_none()
                && std::env::var_os("IBEX_JIT_NO_INIT_DIRECT").is_none();
            let early = compact && std::env::var_os("IBEX_JIT_NO_COMPACT_CHAIN").is_none();
            let late = early || compact && std::env::var_os("IBEX_JIT_NO_RECORD_REBUILD").is_none();
            // @ref LLP 0032.009#15 — the first cold instance reserves 12 slots.
            // Subsequent generic allocations use the observed four-slot floor.
            let warm = if jit && !vm.heap.gc_stress { 12 } else { 4 };
            for (key, cap) in [
                ("wide", 12),
                ("first", if early { 4 } else { warm }),
                ("last", if late { 4 } else { warm }),
            ] {
                let ptr = vm.get_global(key).as_ptr().unwrap();
                // SAFETY: the live global roots the returned object during inspection.
                let h = unsafe { &*vm.heap.ptr_to_raw(ptr).cast::<ibex_heap::CellHeader>() };
                assert_eq!(h.kind(), Some(ibex_heap::CellKind::Object));
                assert_eq!(h.aux(), cap, "{key} at {limit}, jit={jit}");
            }
            vm.fuel_spent()
        };
        assert_eq!(run(true), run(false));
    }
}

#[test]
fn record_rebuild_preserves_recursive_arguments_and_throw_order() {
    use ibex_vm::RunOutcome;
    let src = r#"
        function Pair(head, tail) { this.head = head; this.tail = tail }
        function change(n) { return n+1 }
        function map(p) {
            if (p === null) return null;
            let tail = p.tail;
            return new Pair(change(p.head),
                tail === null ? null : new Pair(change(tail.head), map(tail.tail)));
        }
        let xs = new Pair(1, new Pair(2, new Pair(3, null)));
        let sum = 0;
        for (let i=0; i<80; ++i) {
            let v = map(xs);
            sum += v.head + v.tail.head + v.tail.tail.head;
        }
        let calls = 0;
        Object.defineProperty(xs.tail, "head", {get() { ++calls; return 10 }});
        sum += map(xs).tail.head;
        change = function(n) { if (n === 10) throw 9; return n };
        try { map(xs) } catch (e) { sum += e }
        globalThis.result = sum + calls;
    "#;
    let bc = compile_source(src, &CompileOptions { is_script: true, ..Default::default() }).unwrap();
    let run = |bytes: &[u8], jit, step| {
        let mut vm = Vm::new(VmConfig { fuel_budget: step, ..Default::default() }).unwrap();
        if jit {
            let cfg = crate::CompileConfig { verify_always: true, clobber_dead: true, ..Default::default() };
            crate::driver_jit::install_runtime_jit(&mut vm, cfg, 4);
        }
        let mut outcome = vm.run_module_stepped(bytes.to_vec()).unwrap();
        let mut pauses = Vec::new();
        while matches!(outcome, RunOutcome::OutOfFuel) {
            pauses.push(vm.fuel_spent());
            assert!(pauses.len() < 1000);
            outcome = vm.resume_with_fuel(step).unwrap();
        }
        assert!(matches!(outcome, RunOutcome::Completed(_)));
        if jit && step == u64::MAX {
            assert!(vm.modules[0].jit_fns[3].is_some());
        }
        (vm.get_global("result").as_f64(), vm.fuel_spent(), pauses)
    };
    // A legal register assignment can reuse the final argument as the
    // destination. On a pause before entry that argument must survive.
    use ibex_bc::DecodedOp;
    let view = ibex_bc::verify::verify_module_header(&bc).unwrap();
    let meta = view.function_meta(3).unwrap();
    let body = ibex_bc::decode::decode_all(view.function_code(&meta).unwrap()).unwrap();
    let [.., ctor, ret] = body.as_slice() else { panic!() };
    let DecodedOp::Construct { dst, base, argc: 2 } = ctor.op else { panic!() };
    assert!(matches!(ret.op, DecodedOp::Ret(v) if v == dst));
    let offset = (view.header.code_off + meta.code_off) as usize;
    let mut alias = bc.clone();
    alias[offset + ctor.pc + 1] = base + 3;
    alias[offset + ret.pc + 1] = base + 3;
    for bytes in [&bc, &alias] {
        for step in [7, 17, u64::MAX] {
            let expected = run(bytes, false, step);
            assert_eq!(expected.0, Some(742.0));
            assert_eq!(run(bytes, true, step), expected);
        }
    }
}

#[test]
fn method_key_requires_the_original_native_before_warmup() {
    let src = r#"
        "use strict";
        String.prototype.charCodeAt = String.prototype.charAt;
        var codes = {A: 10, B: 20, 65: 0, 66: 1};
        function read(s, i) {
            const x = codes[s.charCodeAt(i)];
            return x == null ? -2 : x;
        }
        let sum = 0;
        for (let i=0; i<32; i++) sum += read("AB", i & 1);
        globalThis.result = sum;
    "#;
    let bc = compile_source(src, &CompileOptions::default()).unwrap();
    let mut vm = Vm::new(VmConfig { lockdown: false, ..Default::default() }).unwrap();
    crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 4);
    vm.run_module(bc).unwrap();
    assert_eq!(vm.get_global("result").as_f64(), Some(480.0));
}

#[test]
fn method_key_lookup_keeps_holes_getters_and_replaced_methods() {
    let src = r#"
        "use strict";
        var codes = [];
        codes[65] = 0;
        codes[66] = 17;
        function read(s, i) {
            const x = codes[s.charCodeAt(i)];
            return x == null ? -2 : x;
        }
        let sum = 0, calls = 0;
        for (let i=0; i<32; i++) sum += read("AB", i & 1);
        Object.defineProperty(codes, 65, {get(){ calls++; return 3; }});
        sum += read("A", 0) + read("Z", 0) + read("A", 3);
        String.prototype.charCodeAt = function(){ calls++; return 66; };
        sum += read("A", 0);
        globalThis.result = sum + 100*calls;
    "#;
    crate::slots::check_storage_case(src, 488.0, |h| {
        h.insts.iter().any(|i| !i.dead && matches!(i.op, crate::hir::HirOp::InlineStrCharCode { .. }))
    });
}

#[test]
fn inlined_index_miss_does_not_repeat_a_store_or_call_charge() {
    // The array reaches read() through a block parameter. A late rewrite of
    // either the read or addition after the increment could replay the call.
    check_indexed_call(r#"
        class Counter {
            constructor() { this.a = new Uint8Array([3, 5, 7]); }
            read(a, k) { a[0] += 1; return a[k] + 2; }
            sum(k) {
                let s = this.a[0];
                const a = this.a;
                for (let i = 0; i < 20; i++) s += this.read(a, k + 0);
                return s;
            }
        }
        const c = new Counter();
        for (let i = 0; i < 20; i++) c.sum(1);
        globalThis.result = Number.isNaN(c.sum(1.5)) ? c.a[0] : -1;
    "#, 167.0);
}

#[test]
fn indexed_builtins_replay_out_of_range_offsets_without_wrapping() {
    check_indexed_call(r#"
        function sum(a, k) {
            let s = 0;
            for (let i = 0; i < 20; i++) s += a.charCodeAt(k);
            return s;
        }
        for (let i = 0; i < 20; i++) sum("abc", 1);
        globalThis.result = Number.isNaN(sum("abc", 4294967297)) ? sum("abc", 1.5) : -1;
    "#, 1960.0);
    check_indexed_call(r#"
        class C {
            constructor() { this.dv = new DataView(new ArrayBuffer(16)); }
            read(k) { return this.dv.getUint8(k); }
            sum(k) {
                let s = 0;
                for (let i = 0; i < 20; i++) s += this.read(k);
                return s;
            }
        }
        const c = new C();
        for (let i = 0; i < 20; i++) c.sum(1);
        try { globalThis.result = c.sum(4294967297); }
        catch (e) { globalThis.result = e instanceof RangeError ? 1 : -1; }
    "#, 1.0);
}

#[test]
fn compared_characters_and_numeric_adds_keep_fallbacks() {
    check_indexed_call(r#"
        function count(items, query) {
            let n = 0;
            for (const item of items.keys()) {
                for (let i=0; i<item.length; ++i) {
                    const ch=item[i];
                    for(let j=0; j<query.length; ++j) {
                        if (ch !== query[j]) ++n;
                    }
                }
            }
            return n;
        }
        const items=new Map([["ab",1],["xy",2]]);
        for(let i=0;i<12;++i) count(items,"ax");
        let reads=0;
        items.set({length:1,get 0(){reads++;return "x";}},3);
        items.set("Ω",4);
        globalThis.result=count(items,"ax")+reads;
    "#, 10.0);
    check_indexed_call(r#"
        function sum(a,b) {
            const x = a*b;
            const y = a-b;
            return Math.max(x,y) + Math.min(a+b,x);
        }
        for(let i=0;i<40;++i) sum(3,4);
        globalThis.result=sum(3,4)+sum("3",4);
    "#, 43.0);
}

#[test]
fn captured_unsigned_shifts_keep_large_values_and_resume_exactly() {
    use crate::hir::{HirOp, IntBinOp};
    // Observe through a sibling closure. The first store needs a box,
    // the second fits inline and the third preserves the sign of zero.
    let src = r#"
        function make() {
            let x = 0;
            function step(n) {
                let k = 0;
                for (let i=0; i<4; i++) k += (n ^ i) & 7;
                x = ((n << k) | n) >>> 33;
                let first = x;
                x = x >>> 30;
                let second = x;
                x = (n + 1) * -1;
                return first + second;
            }
            return [step, () => x];
        }
        const [step, read] = make();
        let sum = 0;
        for (let i=0; i<32; i++) {
            if (step(-1) === 2147483648 && 1/read() === -Infinity) sum++;
        }
        // A newly admitted caller must not inline a logical shift
        // that would return an unsigned value above i32::MAX.
        class Shift {
            unsigned(n) { return n >>> 0; }
            both(a) {
                let total = 0;
                for (let i=0; i<10; i++) {
                    let t = ((a << i) | a) >>> 1;
                    total += this.unsigned(a) + t;
                }
                return total;
            }
        }
        const f = new Shift();
        for (let i=0; i<12; i++) {
            if (f.both(-1) !== 64424509420) sum--;
        }
        globalThis.result = sum;
    "#;
    crate::slots::check_storage_case(src, 32.0, |h| {
        std::env::var_os("IBEX_JIT_NO_USHR_I8").is_some()
            || (h.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::StoreCell { .. }))
                && h.insts.iter().any(|i| !i.dead && matches!(i.op,
                    HirOp::I32Bin { op: IntBinOp::UShr, .. })))
    });
}
