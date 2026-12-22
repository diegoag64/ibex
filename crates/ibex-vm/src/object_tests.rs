//! Dedicated regression unit tests for Lane E (Issues #1-#10), exercised under both
//! default execution and `IBEX_GC_STRESS=1`.

use crate::array::{
    array_delete, array_get, array_has, array_len, array_push, array_set, array_set_length,
};
use crate::builtins::{BuiltinId, call_builtin};
use crate::descriptor::{
    builtin_define_property, builtin_get_own_property_descriptor, has_own_property,
    is_object_frozen, is_object_sealed, seal_object,
};
use crate::object::{
    alloc_array, alloc_array_buffer, alloc_object_with_proto, alloc_typed_array,
    delete_prop_by_atom, get_prop_by_atom, get_prop_result, has_prop_by_atom, prototype_of,
    put_own_prop_unchecked, put_prop_with_ic, set_prototype_of, typed_array_get, typed_array_set,
};
use crate::typed_array::{
    alloc_ta_from_arg, builtin_typed_array_set, builtin_typed_array_subarray,
};
use crate::vm::{Vm, VmConfig};
use ibex_bc::{Emitter, FuncBuild, ModuleBuilder, Opcode};
use ibex_heap::{ElementsKind, TypedArrayKind};
use ibex_value::{HeapPtr32, Value};

#[test]
fn full_property_cache_rechecks_a_missing_key_after_prototype_changes() {
    // @ref LLP 0007.015#2.1 — the final two shapes share the realm cache.
    let src = r#"
        const proto = {}, late = Object.create(proto);
        late.data = 20;
        let calls = 0;
        const items = [{x:1}, {a:1,x:2}, {b:2,x:3}, {c:3,x:4}, {d:4,x:5}, late];
        function read(o) { return o.x; }
        for (let i = 0; i < 48; ++i) {
            const j = i % 6;
            if (read(items[j]) !== (j === 5 ? undefined : j + 1)) throw 1;
        }
        proto.x = 11;
        for (let i = 0; i < 8; ++i) if (read(late) !== 11) throw 2;
        Object.defineProperty(proto, "x", {get() { return this.data + ++calls; }, configurable:true});
        for (let i = 0; i < 8; ++i) if (read(late) !== 21 + i) throw 3;
        delete proto.x;
        if (read(late) !== undefined || calls !== 8) throw 4;
        late.x = 31;
        if (read(late) !== 31 || read(items[4]) !== 5) throw 5;
        globalThis.count = calls;
    "#;
    let code = ibex_compile::compile_source(src, &Default::default()).unwrap();
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.run_module(code).unwrap();
    assert_eq!(vm.get_global("count").as_f64(), Some(8.0));
}

#[test]
fn cached_reads_and_method_calls_follow_prototype_changes() {
    // @ref LLP 0030.002#4 — keep the receiver and recheck the prototype
    // after shadowing, replacing a method in place and installing getters.
    let src = r#"
        let calls = 0;
        const obj = {a:1, b:2, c:3, x:0};
        const values = [obj, "text", 1.25, -0, NaN, true, undefined, Symbol("x"), null];
        function read(o) { return o.x; }
        for (let i = 0; i < 72; ++i) {
            const v = values[i % values.length];
            obj.x = v;
            if (!Object.is(read(obj), v)) throw "own";
        }
        const proto = {x:23, f() { return this.x; }};
        Object.setPrototypeOf(obj, proto);
        function call(o) { return o.f(); }
        for (let i = 0; i < 12; ++i) {
            if (read(obj) !== null || call(obj) !== null) throw "own null";
        }
        delete obj.x;
        if (read(obj) !== 23 || call(obj) !== 23) throw "inherited";
        proto.f = function() { return this.a; };
        if (call(obj) !== 1) throw "replacement";
        Object.defineProperty(proto, "x", {get() { ++calls; return this.c; }});
        if (read(obj) !== 3) throw "getter";
        Object.defineProperty(obj, "x", {get() { ++calls; throw this.b; }});
        try { read(obj); throw "missing throw"; } catch (e) { if (e !== 2) throw e; }
        globalThis.answer = calls;
    "#;
    check_cached_calls(src, 2.0, true);
}

#[test]
fn closure_method_cache_follows_shadowing_and_prototype_edits() {
    // @ref LLP 0030.002#4 — warm a single site, then vary both the function and the holder.
    let src = r#"
        const receiver = { n: 12 };
        function invoke(f) { return f.call(receiver); }
        function first() { return this.n; }
        function second() { return this.n + 1; }
        function third() { return this.n + 2; }
        for (let i = 0; i < 8; ++i) {
            if (invoke(first) !== 12 || invoke(second) !== 13) throw "warm";
        }
        first.call = function() { return this === first ? 20 : -1; };
        if (invoke(first) !== 20 || invoke(second) !== 13) throw "shadow";
        Object.setPrototypeOf(first, { call() { return 30; } });
        delete first.call;
        if (invoke(first) !== 30 || invoke(second) !== 13) throw "custom prototype";
        function fourth() { return 0; }
        Object.setPrototypeOf(fourth, { call() { return 31; } });
        if (invoke(fourth) !== 31) throw "fresh custom prototype";
        Function.prototype.call = function() { return this === third ? 40 : -1; };
        if (invoke(third) !== 40) throw "replacement";
        let reads = 0;
        Object.defineProperty(Function.prototype, "call", {
            get() { ++reads; if (this === third) throw 50; return first; }
        });
        try { invoke(third); throw "missing throw"; } catch (e) { if (e !== 50) throw e; }
        globalThis.answer = reads;
    "#;
    check_cached_calls(src, 1.0, false);
}

fn check_cached_calls(src: &str, answer: f64, lockdown: bool) {
    let code = ibex_compile::compile_source(src, &Default::default()).unwrap();
    let mut ticks = None;
    for stress in [false, true] {
        for step in [1, 7, u64::MAX] {
            let mut vm = Vm::new(VmConfig { fuel_budget: step, lockdown, ..Default::default() }).unwrap();
            vm.heap.gc_stress = stress;
            vm.state.gc_stress = u32::from(stress);
            let mut result = vm.run_module_stepped(code.clone()).unwrap();
            while matches!(result, crate::RunOutcome::OutOfFuel) {
                result = vm.resume_with_fuel(step).unwrap();
            }
            assert_eq!(vm.get_global("answer").as_f64(), Some(answer));
            assert_eq!(vm.fuel_spent(), *ticks.get_or_insert(vm.fuel_spent()));
        }
    }
}

#[test]
fn literal_branches_preserve_string_values_and_backedge_fuel() {
    // @ref LLP 0001#3.4 — cached strings compare by value. A backward jump still pays its tick.
    let src = r#"
        function classify(x) {
            switch (x) {
                case "alpha": return 1;
                case "βeta": return 2;
                case "a\0b": return 3;
                case "": return 4;
                default: return 0;
            }
        }
        function check(x, expected) {
            if (classify(x) !== expected) throw 1;
            if (x === "alpha") {
                if (expected !== 1) throw 2;
            } else if (expected === 1) throw 3;
            if (x !== "βeta") {
                if (expected === 2) throw 4;
            } else if (expected !== 2) throw 5;
        }
        const obj = { valueOf() { throw 6; }, toString() { throw 7; } };
        const items = ["alpha", "βeta", "a\0b", "", "Alpha"];
        for (let i = 0; i < 16; ++i) {
            for (let j = 0; j < items.length; ++j) {
                const s = items[j];
                check(s.slice(0, 1) + s.slice(1), j === 4 ? 0 : j + 1);
            }
            check(obj, 0);
            check(null, 0);
            check(0, 0);
        }
        let i = 0;
        do { ++i; } while (items[i] !== "a\0b");
        globalThis.answer = i;
    "#;
    let code = ibex_compile::compile_source(src, &Default::default()).unwrap();
    let mut ticks = None;
    for step in [1, 2, 7, u64::MAX] {
        let config = VmConfig { fuel_budget: step, ..Default::default() };
        let mut vm = Vm::new(config).unwrap();
        let mut result = vm.run_module_stepped(code.clone()).unwrap();
        while matches!(result, crate::RunOutcome::OutOfFuel) {
            result = vm.resume_with_fuel(step).unwrap();
        }
        assert_eq!(vm.get_global("answer").as_f64(), Some(2.0));
        assert_eq!(vm.fuel_spent(), *ticks.get_or_insert(vm.fuel_spent()));
    }
}

#[test]
fn arithmetic_getters_preserve_calls_and_fuel_after_field_changes() {
    // @ref LLP 0001#8 — compare direct returns to one-tick pauses and GC stress.
    let src = r#"
        const proto = {
            get length() { return this.head + 1; },
            get prev() { return this.head - 3; }
        };
        let calls = 0, sum = 0;
        const obj = Object.create(proto);
        for (let i = 0; i < 32; ++i) {
            obj.head = i - 16;
            if (obj.length !== i - 15 || obj.prev !== i - 19) throw 1;
            sum += obj.length;
        }
        obj.head = 1.25;
        if (obj.length !== 2.25 || obj.prev !== -1.75) throw 2;
        obj.head = "a";
        if (obj.length !== "a1") throw 3;
        obj.head = {valueOf() { ++calls; return 7; }};
        if (obj.length !== 8 || calls !== 1) throw 4;
        Object.defineProperty(obj, "head", {get() { ++calls; throw 17; }});
        try { obj.length; throw 5; } catch (e) { if (e !== 17 || calls !== 2) throw 6; }
        globalThis.answer = sum;
    "#;
    let code = ibex_compile::compile_source(src, &Default::default()).unwrap();
    let mut ticks = None;
    for step in [1, 2, 7, u64::MAX] {
        let mut vm = Vm::new(VmConfig { fuel_budget: step, ..Default::default() }).unwrap();
        let mut result = vm.run_module_stepped(code.clone()).unwrap();
        while matches!(result, crate::RunOutcome::OutOfFuel) {
            result = vm.resume_with_fuel(step).unwrap();
        }
        assert_eq!(vm.get_global("answer").as_f64(), Some(16.0));
        assert_eq!(vm.fuel_spent(), *ticks.get_or_insert(vm.fuel_spent()));
    }
}

#[test]
fn coerced_keys_index_primitive_strings_once_before_prototypes() {
    let src = r#"
        let count = 0;
        const key = { toString() { ++count; return "2"; } };
        Object.defineProperty(String.prototype, "2", { get() { ++count; return "proto"; } });
        if ("words"[key] !== "r" || count !== 1) throw 1;
        if ("a"[key] !== "proto" || count !== 3) throw 2;
        if ("a😀"[key].charCodeAt(0) !== 0xde00 || count !== 4) throw 3;
        if ("words"[{toString(){return "02";}}] !== undefined) throw 4;
        try { "x"[{toString(){throw 42;}}]; throw 5; } catch (e) { if (e !== 42) throw 6; }
        globalThis.answer = count;
    "#;
    let mut vm = Vm::new(VmConfig { lockdown: false, ..Default::default() }).unwrap();
    let code = ibex_compile::compile_source(src, &Default::default()).unwrap();
    vm.run_module(code).unwrap();
    assert_eq!(vm.get_global("answer").as_f64(), Some(4.0));
}

fn make_desc(vm: &mut Vm, pairs: &[(&str, Value)]) -> Value {
    let op = vm.roots.intrinsics.object_proto;
    let obj = alloc_object_with_proto(vm, op, 6).unwrap();
    let r = vm.push_root(Value::from_object(obj));
    for &(k, v) in pairs {
        let vr = vm.push_root(v);
        let atom = vm.roots.atoms.intern(k);
        let live_obj = vm.root_at(r).as_ptr().unwrap();
        let live_v = vm.root_at(vr);
        put_own_prop_unchecked(vm, live_obj, atom, live_v).unwrap();
        vm.pop_roots(vr);
    }
    let out = vm.root_at(r);
    vm.pop_roots(r);
    out
}

#[test]
fn issue_01_property_accessor_dispatch_own_inherited_and_pic_safe() {
    let mut mb = ModuleBuilder::new();
    let s_get = mb.intern_string("get_x");
    let s_set = mb.intern_string("set_x");
    let s_read = mb.intern_string("read_x");
    let s_write = mb.intern_string("write_x");
    let s_x = mb.intern_string("x");
    let s_val = mb.intern_string("_v");
    let s_main = mb.intern_string("main");

    let mut eg = Emitter::new();
    eg.emit_u8_u8(Opcode::GetUpval, 0, 0);
    eg.emit_u8_u8(Opcode::LoadCell, 1, 0);
    eg.emit_u8_i8(Opcode::LoadI8, 2, 1);
    eg.emit_u8_u8_u8(Opcode::AddN, 1, 1, 2);
    eg.emit_u8_u8(Opcode::StoreCell, 0, 1);
    eg.emit_u8(Opcode::LoadThis, 3);
    eg.emit_u8_u8_u16_u8(Opcode::GetById, 4, 3, s_val as u16, 0);
    eg.emit_u8_u8_u8(Opcode::AddN, 4, 4, 1);
    eg.emit_u8(Opcode::Ret, 4);
    let f_get = mb.add_function(FuncBuild {
        name_str: s_get,
        num_regs: 5,
        num_params: 0,
        num_ics: 1,
        num_upvalues: 1,
        flags: 0,
        code: eg.finish(),
        handlers: vec![],
    });

    let mut es = Emitter::new();
    es.emit_u8_i8(Opcode::LoadI8, 1, 2);
    es.emit_u8_u8_u8(Opcode::MulN, 1, 0, 1);
    es.emit_u8(Opcode::LoadThis, 2);
    es.emit_u8_u8_u16_u8(Opcode::PutById, 2, 1, s_val as u16, 0);
    es.emit_raw(&[Opcode::RetUndef as u8]);
    let f_set = mb.add_function(FuncBuild {
        name_str: s_set,
        num_regs: 3,
        num_params: 1,
        num_ics: 1,
        num_upvalues: 0,
        flags: 0,
        code: es.finish(),
        handlers: vec![],
    });

    let mut er = Emitter::new();
    er.emit_u8_u8_u16_u8(Opcode::GetById, 1, 0, s_x as u16, 0);
    er.emit_u8(Opcode::Ret, 1);
    let f_read = mb.add_function(FuncBuild {
        name_str: s_read,
        num_regs: 2,
        num_params: 1,
        num_ics: 1,
        num_upvalues: 0,
        flags: 0,
        code: er.finish(),
        handlers: vec![],
    });

    let mut ew = Emitter::new();
    ew.emit_u8_u8_u16_u8(Opcode::PutById, 0, 1, s_x as u16, 0);
    ew.emit_raw(&[Opcode::RetUndef as u8]);
    let f_write = mb.add_function(FuncBuild {
        name_str: s_write,
        num_regs: 2,
        num_params: 2,
        num_ics: 1,
        num_upvalues: 0,
        flags: 0,
        code: ew.finish(),
        handlers: vec![],
    });

    let mut em = Emitter::new();
    em.emit_u8(Opcode::LoadZero, 0);
    em.emit_u8_u8(Opcode::NewCell, 1, 0);
    em.emit_u8_u16_u8(Opcode::NewClosure, 2, f_get, 1);
    em.emit_u8_u8_u8(Opcode::SetClosureUpval, 2, 0, 1);
    em.emit_u8_u16_u8(Opcode::PutGlobalById, 2, s_get as u16, 0);
    em.emit_u8_u16_u8(Opcode::NewClosure, 2, f_set, 0);
    em.emit_u8_u16_u8(Opcode::PutGlobalById, 2, s_set as u16, 1);
    em.emit_u8_u16_u8(Opcode::NewClosure, 2, f_read, 0);
    em.emit_u8_u16_u8(Opcode::PutGlobalById, 2, s_read as u16, 2);
    em.emit_u8_u16_u8(Opcode::NewClosure, 2, f_write, 0);
    em.emit_u8_u16_u8(Opcode::PutGlobalById, 2, s_write as u16, 3);
    em.emit_raw(&[Opcode::RetUndef as u8]);
    let f_main = mb.add_function(FuncBuild {
        name_str: s_main,
        num_regs: 3,
        num_params: 0,
        num_ics: 4,
        num_upvalues: 0,
        flags: 0,
        code: em.finish(),
        handlers: vec![],
    });
    mb.set_entry(f_main as u32);
    let bytes = mb.finish();

    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.run_module(bytes).unwrap();
    let getter = vm.get_global("get_x");
    let setter = vm.get_global("set_x");
    let read_fn = vm.get_global("read_x");
    let write_fn = vm.get_global("write_x");
    let saved = vm.push_root(getter);
    vm.push_root(setter);
    vm.push_root(read_fn);
    vm.push_root(write_fn);

    let op = vm.roots.intrinsics.object_proto;
    let proto = alloc_object_with_proto(&mut vm, op, 4).unwrap();
    let r_proto = vm.push_root(Value::from_object(proto));
    let k_x = Value::from_string(vm.alloc_str("x").unwrap());
    let r_kx = vm.push_root(k_x);
    let (g_v, s_v) = (vm.root_at(saved), vm.root_at(saved + 1));
    let desc = make_desc(
        &mut vm,
        &[
            ("get", g_v),
            ("set", s_v),
            ("enumerable", Value::TRUE),
            ("configurable", Value::TRUE),
        ],
    );
    let (pv, kxv) = (vm.root_at(r_proto), vm.root_at(r_kx));
    builtin_define_property(&mut vm, pv, kxv, desc).unwrap();

    let proto_ptr = vm.root_at(r_proto).as_ptr().unwrap();
    let child = alloc_object_with_proto(&mut vm, proto_ptr, 4).unwrap();
    let r_child = vm.push_root(Value::from_object(child));
    let a_v = vm.roots.atoms.intern("_v");
    let child_ptr = vm.root_at(r_child).as_ptr().unwrap();
    put_own_prop_unchecked(&mut vm, child_ptr, a_v, Value::from_f64(10.0)).unwrap();

    let (rf, cv) = (vm.root_at(saved + 2), vm.root_at(r_child));
    let v1 = vm.call_value(rf, Value::UNDEFINED, &[cv]).unwrap();
    let (rf, cv) = (vm.root_at(saved + 2), vm.root_at(r_child));
    let v2 = vm.call_value(rf, Value::UNDEFINED, &[cv]).unwrap();
    assert_eq!(v1.as_f64(), Some(11.0));
    assert_eq!(v2.as_f64(), Some(12.0));

    let (wf, cv) = (vm.root_at(saved + 3), vm.root_at(r_child));
    vm.call_value(wf, Value::UNDEFINED, &[cv, Value::from_f64(50.0)])
        .unwrap();
    let (rf, cv) = (vm.root_at(saved + 2), vm.root_at(r_child));
    let v3 = vm.call_value(rf, Value::UNDEFINED, &[cv]).unwrap();
    assert_eq!(v3.as_f64(), Some(103.0));
    vm.pop_roots(saved);
}

#[test]
fn issue_02_property_descriptors_and_seal_vs_freeze() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let op = vm.roots.intrinsics.object_proto;
    let x = alloc_object_with_proto(&mut vm, op, 4).unwrap();
    let rx = vm.push_root(Value::from_object(x));
    let ka = Value::from_string(vm.alloc_str("a").unwrap());
    let rka = vm.push_root(ka);
    let desc = make_desc(&mut vm, &[("value", Value::from_f64(7.0))]);
    let (xv, kav) = (vm.root_at(rx), vm.root_at(rka));
    builtin_define_property(&mut vm, xv, kav, desc).unwrap();

    let xv = vm.root_at(rx);
    let keys = call_builtin(&mut vm, BuiltinId::ObjectKeys, Value::UNDEFINED, &[xv], 0).unwrap();
    assert_eq!(array_len(&vm, keys.as_ptr().unwrap()), 0);
    let (xv, kav) = (vm.root_at(rx), vm.root_at(rka));
    let got_desc = builtin_get_own_property_descriptor(&mut vm, xv, kav).unwrap();
    let rgd = vm.push_root(got_desc);
    let a_w = vm.roots.atoms.intern("writable");
    let a_e = vm.roots.atoms.intern("enumerable");
    let a_c = vm.roots.atoms.intern("configurable");
    let gd = vm.root_at(rgd);
    assert_eq!(get_prop_by_atom(&mut vm, gd, a_w), Value::FALSE);
    let gd = vm.root_at(rgd);
    assert_eq!(get_prop_by_atom(&mut vm, gd, a_e), Value::FALSE);
    let gd = vm.root_at(rgd);
    assert_eq!(get_prop_by_atom(&mut vm, gd, a_c), Value::FALSE);

    let atom_a = vm.roots.atoms.intern("a");
    let xv = vm.root_at(rx);
    assert!(!delete_prop_by_atom(&mut vm, xv, atom_a));
    let xv = vm.root_at(rx);
    assert!(put_prop_with_ic(&mut vm, xv, atom_a, Value::from_f64(9.0), None).is_err());

    let op = vm.roots.intrinsics.object_proto;
    let y = alloc_object_with_proto(&mut vm, op, 4).unwrap();
    let ry = vm.push_root(Value::from_object(y));
    let yv = vm.root_at(ry);
    put_prop_with_ic(&mut vm, yv, atom_a, Value::from_f64(1.0), None).unwrap();
    let yp = vm.root_at(ry).as_ptr().unwrap();
    seal_object(&mut vm, yp);
    let yp = vm.root_at(ry).as_ptr().unwrap();
    assert!(is_object_sealed(&vm, yp));
    assert!(!is_object_frozen(&vm, yp));
    let yv = vm.root_at(ry);
    put_prop_with_ic(&mut vm, yv, atom_a, Value::from_f64(2.0), None).unwrap();
    let yv = vm.root_at(ry);
    assert_eq!(get_prop_by_atom(&mut vm, yv, atom_a).as_f64(), Some(2.0));
    let atom_b = vm.roots.atoms.intern("b");
    let yv = vm.root_at(ry);
    assert!(put_prop_with_ic(&mut vm, yv, atom_b, Value::from_f64(3.0), None).is_err());
    let yv = vm.root_at(ry);
    assert!(!delete_prop_by_atom(&mut vm, yv, atom_a));
    vm.pop_roots(rx);
}

#[test]
fn issue_03_prototype_cache_identity_and_invalidation() {
    let mut mb = ModuleBuilder::new();
    let s_read = mb.intern_string("read");
    let s_x = mb.intern_string("x");
    let s_main = mb.intern_string("main");

    let mut er = Emitter::new();
    er.emit_u8_u8_u16_u8(Opcode::GetById, 1, 0, s_x as u16, 0);
    er.emit_u8(Opcode::Ret, 1);
    let f_read = mb.add_function(FuncBuild {
        name_str: s_read,
        num_regs: 2,
        num_params: 1,
        num_ics: 1,
        num_upvalues: 0,
        flags: 0,
        code: er.finish(),
        handlers: vec![],
    });
    let mut em = Emitter::new();
    em.emit_u8_u16_u8(Opcode::NewClosure, 0, f_read, 0);
    em.emit_u8_u16_u8(Opcode::PutGlobalById, 0, s_read as u16, 0);
    em.emit_raw(&[Opcode::RetUndef as u8]);
    let f_main = mb.add_function(FuncBuild {
        name_str: s_main,
        num_regs: 1,
        num_params: 0,
        num_ics: 1,
        num_upvalues: 0,
        flags: 0,
        code: em.finish(),
        handlers: vec![],
    });
    mb.set_entry(f_main as u32);

    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.run_module(mb.finish()).unwrap();
    let read_fn = vm.get_global("read");
    let saved = vm.push_root(read_fn);

    let op = vm.roots.intrinsics.object_proto;
    let a = alloc_object_with_proto(&mut vm, op, 4).unwrap();
    let ra = vm.push_root(Value::from_object(a));
    let op = vm.roots.intrinsics.object_proto;
    let b = alloc_object_with_proto(&mut vm, op, 4).unwrap();
    let rb = vm.push_root(Value::from_object(b));
    let a_k = vm.roots.atoms.intern("k");
    let a_x = vm.roots.atoms.intern("x");
    let av = vm.root_at(ra);
    put_prop_with_ic(&mut vm, av, a_k, Value::from_f64(0.0), None).unwrap();
    let bv = vm.root_at(rb);
    put_prop_with_ic(&mut vm, bv, a_k, Value::from_f64(0.0), None).unwrap();

    let op = vm.roots.intrinsics.object_proto;
    let p1 = alloc_object_with_proto(&mut vm, op, 4).unwrap();
    let rp1 = vm.push_root(Value::from_object(p1));
    let op = vm.roots.intrinsics.object_proto;
    let p2 = alloc_object_with_proto(&mut vm, op, 4).unwrap();
    let rp2 = vm.push_root(Value::from_object(p2));
    let p1v = vm.root_at(rp1);
    put_prop_with_ic(&mut vm, p1v, a_x, Value::from_f64(1.0), None).unwrap();
    let p2v = vm.root_at(rp2);
    put_prop_with_ic(&mut vm, p2v, a_x, Value::from_f64(2.0), None).unwrap();

    let (ap, p1p) = (vm.root_at(ra).as_ptr().unwrap(), vm.root_at(rp1).as_ptr().unwrap());
    set_prototype_of(&mut vm, ap, p1p).unwrap();
    let (bp, p2p) = (vm.root_at(rb).as_ptr().unwrap(), vm.root_at(rp2).as_ptr().unwrap());
    set_prototype_of(&mut vm, bp, p2p).unwrap();

    let (rf, av) = (vm.root_at(saved), vm.root_at(ra));
    let r1 = vm.call_value(rf, Value::UNDEFINED, &[av]).unwrap();
    let (rf, bv) = (vm.root_at(saved), vm.root_at(rb));
    let r2 = vm.call_value(rf, Value::UNDEFINED, &[bv]).unwrap();
    assert_eq!(r1.as_f64(), Some(1.0));
    assert_eq!(r2.as_f64(), Some(2.0));

    let p1v = vm.root_at(rp1);
    assert!(delete_prop_by_atom(&mut vm, p1v, a_x));
    let (rf, av) = (vm.root_at(saved), vm.root_at(ra));
    let r3 = vm.call_value(rf, Value::UNDEFINED, &[av]).unwrap();
    assert!(r3.is_undefined());
    let p1v = vm.root_at(rp1);
    put_prop_with_ic(&mut vm, p1v, a_x, Value::from_f64(5.0), None).unwrap();
    let (rf, av) = (vm.root_at(saved), vm.root_at(ra));
    let r4 = vm.call_value(rf, Value::UNDEFINED, &[av]).unwrap();
    assert_eq!(r4.as_f64(), Some(5.0));
    vm.pop_roots(saved);
}

#[test]
fn issue_04_prototype_cycles_rejected_and_deep_chains_succeed() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let op = vm.roots.intrinsics.object_proto;
    let a = alloc_object_with_proto(&mut vm, op, 4).unwrap();
    let ra = vm.push_root(Value::from_object(a));
    let ap = vm.root_at(ra).as_ptr().unwrap();
    assert!(set_prototype_of(&mut vm, ap, ap).is_err());

    let ap = vm.root_at(ra).as_ptr().unwrap();
    let b = alloc_object_with_proto(&mut vm, ap, 4).unwrap();
    let rb = vm.push_root(Value::from_object(b));
    let (ap, bp) = (vm.root_at(ra).as_ptr().unwrap(), vm.root_at(rb).as_ptr().unwrap());
    assert!(set_prototype_of(&mut vm, ap, bp).is_err());

    let a_x = vm.roots.atoms.intern("x");
    let av = vm.root_at(ra);
    put_prop_with_ic(&mut vm, av, a_x, Value::from_f64(7.0), None).unwrap();
    let mut cur_r = ra;
    for _ in 0..80 {
        let cp = vm.root_at(cur_r).as_ptr().unwrap();
        let next = alloc_object_with_proto(&mut vm, cp, 2).unwrap();
        cur_r = vm.push_root(Value::from_object(next));
    }
    let cv = vm.root_at(cur_r);
    assert_eq!(get_prop_by_atom(&mut vm, cv, a_x).as_f64(), Some(7.0));
    let cv = vm.root_at(cur_r);
    assert!(has_prop_by_atom(&vm, cv, a_x));
    vm.pop_roots(ra);
}

#[test]
fn issue_05_own_key_enumeration_arrays_and_integer_ordering() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let arr = alloc_array(&mut vm, 4, ElementsKind::PackedDouble).unwrap();
    let rarr = vm.push_root(Value::from_object(arr));
    let p = vm.root_at(rarr).as_ptr().unwrap();
    array_push(&mut vm, p, Value::from_f64(3.0)).unwrap();
    let p = vm.root_at(rarr).as_ptr().unwrap();
    array_push(&mut vm, p, Value::from_f64(4.0)).unwrap();
    let a_z = vm.roots.atoms.intern("z");
    let av = vm.root_at(rarr);
    put_prop_with_ic(&mut vm, av, a_z, Value::from_f64(9.0), None).unwrap();

    let av = vm.root_at(rarr);
    let keys = call_builtin(&mut vm, BuiltinId::ObjectKeys, Value::UNDEFINED, &[av], 0).unwrap();
    let rkeys = vm.push_root(keys);
    let kp = vm.root_at(rkeys).as_ptr().unwrap();
    assert_eq!(array_len(&vm, kp), 3);
    let k0 = array_get(&vm, kp, 0);
    let k1 = array_get(&vm, kp, 1);
    let k2 = array_get(&vm, kp, 2);
    assert_eq!(vm.format_value(k0), "0");
    assert_eq!(vm.format_value(k1), "1");
    assert_eq!(vm.format_value(k2), "z");

    let av = vm.root_at(rarr);
    let entries =
        call_builtin(&mut vm, BuiltinId::ObjectEntries, Value::UNDEFINED, &[av], 0).unwrap();
    assert_eq!(array_len(&vm, entries.as_ptr().unwrap()), 3);

    let op = vm.roots.intrinsics.object_proto;
    let obj = alloc_object_with_proto(&mut vm, op, 6).unwrap();
    let robj = vm.push_root(Value::from_object(obj));
    for (k, v) in [("b", 0.0), ("2", 0.0), ("1", 0.0), ("a", 0.0)] {
        let atom = vm.roots.atoms.intern(k);
        let ov = vm.root_at(robj);
        put_prop_with_ic(&mut vm, ov, atom, Value::from_f64(v), None).unwrap();
    }
    let ov = vm.root_at(robj);
    let json = crate::json::json_stringify(&mut vm, ov).unwrap();
    assert_eq!(vm.format_value(json), r#"{"1":0,"2":0,"b":0,"a":0}"#);
    vm.pop_roots(rarr);
}

#[test]
fn issue_06_own_proto_data_property() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let parsed = crate::json::json_parse(&mut vm, r#"{"__proto__":7}"#).unwrap();
    let rp = vm.push_root(parsed);
    let pk = vm.wk.proto_key;
    let pv = vm.root_at(rp);
    assert_eq!(get_prop_by_atom(&mut vm, pv, pk).as_f64(), Some(7.0));
    let pv = vm.root_at(rp);
    assert!(delete_prop_by_atom(&mut vm, pv, pk));
    let pv = vm.root_at(rp);
    let op = Value::from_object(vm.roots.intrinsics.object_proto);
    assert_eq!(get_prop_by_atom(&mut vm, pv, pk), op);

    let null_o = alloc_object_with_proto(&mut vm, HeapPtr32::NULL, 4).unwrap();
    let rn = vm.push_root(Value::from_object(null_o));
    let nv = vm.root_at(rn);
    assert!(get_prop_by_atom(&mut vm, nv, pk).is_undefined());
    let nv = vm.root_at(rn);
    put_prop_with_ic(&mut vm, nv, pk, Value::from_f64(99.0), None).unwrap();
    let nv = vm.root_at(rn);
    assert_eq!(get_prop_by_atom(&mut vm, nv, pk).as_f64(), Some(99.0));
    let nv = vm.root_at(rn);
    assert!(prototype_of(&vm, nv).is_null());
    vm.pop_roots(rp);
}

#[test]
fn issue_07_array_hole_transitions_and_presence() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let a = alloc_array(&mut vm, 4, ElementsKind::PackedDouble).unwrap();
    let ra = vm.push_root(Value::from_object(a));
    let p = vm.root_at(ra).as_ptr().unwrap();
    array_push(&mut vm, p, Value::from_f64(1.0)).unwrap();
    let p = vm.root_at(ra).as_ptr().unwrap();
    array_push(&mut vm, p, Value::from_f64(2.0)).unwrap();
    let p = vm.root_at(ra).as_ptr().unwrap();
    array_set_length(&mut vm, p, 1).unwrap();
    let p = vm.root_at(ra).as_ptr().unwrap();
    array_set_length(&mut vm, p, 3).unwrap();
    let p = vm.root_at(ra).as_ptr().unwrap();
    array_set(&mut vm, p, 2, Value::from_f64(6.0)).unwrap();

    let ap = vm.root_at(ra).as_ptr().unwrap();
    assert!(array_get(&vm, ap, 1).is_undefined());
    assert!(!array_has(&vm, ap, 1));
    assert!(array_has(&vm, ap, 0));
    assert!(array_has(&vm, ap, 2));
    let av = vm.root_at(ra);
    assert!(!has_own_property(&mut vm, av, Value::from_f64(1.0)));

    let p = vm.root_at(ra).as_ptr().unwrap();
    array_set(&mut vm, p, 1, Value::UNDEFINED).unwrap();
    assert!(array_has(&vm, vm.root_at(ra).as_ptr().unwrap(), 1));
    let av = vm.root_at(ra);
    assert!(has_own_property(&mut vm, av, Value::from_f64(1.0)));

    let p = vm.root_at(ra).as_ptr().unwrap();
    array_delete(&mut vm, p, 0).unwrap();
    assert!(!array_has(&vm, vm.root_at(ra).as_ptr().unwrap(), 0));
    vm.pop_roots(ra);
}

#[test]
fn issue_08_array_copy_within_overlaps_and_holes() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let a = alloc_array(&mut vm, 4, ElementsKind::PackedDouble).unwrap();
    let ra = vm.push_root(Value::from_object(a));
    for x in [1.0, 2.0, 3.0] {
        let p = vm.root_at(ra).as_ptr().unwrap();
        array_push(&mut vm, p, Value::from_f64(x)).unwrap();
    }
    let av = vm.root_at(ra);
    let ret = call_builtin(
        &mut vm,
        BuiltinId::ArrayCopyWithin,
        av,
        &[Value::from_f64(1.0), Value::from_f64(0.0), Value::from_f64(2.0)],
        0,
    )
    .unwrap();
    assert_eq!(ret, vm.root_at(ra));
    let ap = vm.root_at(ra).as_ptr().unwrap();
    assert_eq!(array_get(&vm, ap, 0).as_f64(), Some(1.0));
    assert_eq!(array_get(&vm, ap, 1).as_f64(), Some(1.0));
    assert_eq!(array_get(&vm, ap, 2).as_f64(), Some(2.0));

    let p = vm.root_at(ra).as_ptr().unwrap();
    array_delete(&mut vm, p, 0).unwrap();
    let av = vm.root_at(ra);
    call_builtin(
        &mut vm,
        BuiltinId::ArrayCopyWithin,
        av,
        &[Value::from_f64(2.0), Value::from_f64(0.0), Value::from_f64(1.0)],
        0,
    )
    .unwrap();
    assert!(!array_has(&vm, vm.root_at(ra).as_ptr().unwrap(), 2));
    vm.pop_roots(ra);
}

#[test]
fn issue_09_and_10_typedarray_buffer_views_subarray_and_set() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let ab = alloc_array_buffer(&mut vm, 8).unwrap();
    let rab = vm.push_root(Value::from_object(ab));

    let abv = vm.root_at(rab);
    let view = alloc_ta_from_arg(
        &mut vm,
        TypedArrayKind::Uint8,
        &[abv, Value::from_f64(2.0), Value::from_f64(2.0)],
    )
    .unwrap();
    let rview = vm.push_root(view);
    let (wk_len, wk_off, wk_blen) = (vm.wk.length, vm.wk.byte_offset, vm.wk.byte_length);
    let vv = vm.root_at(rview);
    assert_eq!(get_prop_result(&mut vm, vv, wk_len, None).unwrap().as_f64(), Some(2.0));
    let vv = vm.root_at(rview);
    assert_eq!(get_prop_result(&mut vm, vv, wk_off, None).unwrap().as_f64(), Some(2.0));
    let vv = vm.root_at(rview);
    assert_eq!(get_prop_result(&mut vm, vv, wk_blen, None).unwrap().as_f64(), Some(2.0));
    typed_array_set(&vm, vm.root_at(rview).as_ptr().unwrap(), 0, Value::from_f64(33.0));

    let abv = vm.root_at(rab);
    let full = alloc_ta_from_arg(&mut vm, TypedArrayKind::Uint8, &[abv]).unwrap();
    let rfull = vm.push_root(full);
    assert_eq!(typed_array_get(&vm, vm.root_at(rfull).as_ptr().unwrap(), 2).as_f64(), Some(33.0));

    let vv = vm.root_at(rview);
    let sub = builtin_typed_array_subarray(
        &mut vm,
        vv,
        &[Value::from_f64(1.0), Value::from_f64(2.0)],
    )
    .unwrap();
    let rsub = vm.push_root(sub);
    let sv = vm.root_at(rsub);
    assert_eq!(get_prop_result(&mut vm, sv, wk_off, None).unwrap().as_f64(), Some(3.0));
    typed_array_set(&vm, vm.root_at(rsub).as_ptr().unwrap(), 0, Value::from_f64(77.0));
    assert_eq!(typed_array_get(&vm, vm.root_at(rfull).as_ptr().unwrap(), 3).as_f64(), Some(77.0));

    let i32a = alloc_typed_array(&mut vm, TypedArrayKind::Int32, 4).unwrap();
    let ri32 = vm.push_root(Value::from_object(i32a));
    let js_arr = alloc_array(&mut vm, 2, ElementsKind::PackedDouble).unwrap();
    let rjs = vm.push_root(Value::from_object(js_arr));
    let jp = vm.root_at(rjs).as_ptr().unwrap();
    array_push(&mut vm, jp, Value::from_f64(4.0)).unwrap();
    let jp = vm.root_at(rjs).as_ptr().unwrap();
    array_push(&mut vm, jp, Value::from_f64(5.0)).unwrap();
    let (dst_v, src_v) = (vm.root_at(ri32), vm.root_at(rjs));
    builtin_typed_array_set(&mut vm, dst_v, &[src_v, Value::from_f64(1.0)]).unwrap();
    assert_eq!(typed_array_get(&vm, vm.root_at(ri32).as_ptr().unwrap(), 1).as_f64(), Some(4.0));
    assert_eq!(typed_array_get(&vm, vm.root_at(ri32).as_ptr().unwrap(), 2).as_f64(), Some(5.0));

    let dst_v = vm.root_at(ri32);
    let sub0 = builtin_typed_array_subarray(
        &mut vm,
        dst_v,
        &[Value::from_f64(1.0), Value::from_f64(3.0)],
    )
    .unwrap();
    let rsub0 = vm.push_root(sub0);
    let (dst_v, src_v) = (vm.root_at(ri32), vm.root_at(rsub0));
    builtin_typed_array_set(&mut vm, dst_v, &[src_v, Value::from_f64(2.0)]).unwrap();
    assert_eq!(typed_array_get(&vm, vm.root_at(ri32).as_ptr().unwrap(), 2).as_f64(), Some(4.0));
    assert_eq!(typed_array_get(&vm, vm.root_at(ri32).as_ptr().unwrap(), 3).as_f64(), Some(5.0));

    let (dst_v, src_v) = (vm.root_at(ri32), vm.root_at(rjs));
    assert!(builtin_typed_array_set(&mut vm, dst_v, &[src_v, Value::from_f64(3.0)]).is_err());
    vm.pop_roots(rab);
}

#[test]
fn numeric_fill_repacks_complete_arrays_and_survives_gc() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let a = alloc_array(&mut vm, 64, ElementsKind::HoleyValues).unwrap();
    let root = vm.push_root(Value::from_object(a));
    let live = |vm: &Vm| vm.root_at(root).as_ptr().unwrap();
    array_set_length(&mut vm, a, 300).unwrap();
    for i in 0..299 {
        let p = live(&vm);
        let n = match i {
            0 => -0.0,
            1 => f64::NAN,
            2 => f64::INFINITY,
            _ => -(i as f64),
        };
        array_set(&mut vm, p, i, Value::from_f64(n)).unwrap();
    }
    assert!(!array_has(&vm, live(&vm), 299));
    vm.collect_minor().unwrap();
    let p = live(&vm);
    array_set(&mut vm, p, 299, Value::from_f64(9.5)).unwrap();
    let kind = unsafe { (*vm.heap.ptr_to_raw(live(&vm)).cast::<ibex_heap::ArrayCell>()).header.aux() };
    let expected = if vm.heap.gc_stress { ElementsKind::HoleyValues } else { ElementsKind::PackedDouble };
    assert_eq!(kind, expected as u16);

    // Old array points into the nursery after repacking.
    vm.collect_minor().unwrap();
    vm.collect_major().unwrap();
    let p = live(&vm);
    assert_eq!(array_len(&vm, p), 300);
    assert_eq!(array_get(&vm, p, 0), Value::from_f64(-0.0));
    assert!(array_get(&vm, p, 1).as_f64().unwrap().is_nan());
    assert_eq!(array_get(&vm, p, 2).as_f64(), Some(f64::INFINITY));
    assert_eq!(array_get(&vm, p, 298).as_f64(), Some(-298.0));
    assert_eq!(array_get(&vm, p, 299).as_f64(), Some(9.5));
    array_set(&mut vm, p, 5, Value::TRUE).unwrap();
    let p = live(&vm);
    assert_eq!(array_get(&vm, p, 5), Value::TRUE);
    assert_eq!(array_get(&vm, p, 0), Value::from_f64(-0.0));
    assert_eq!(array_get(&vm, p, 299).as_f64(), Some(9.5));
    vm.pop_roots(root);
}

#[test]
fn numeric_fill_can_repack_without_collecting_in_a_nearly_full_nursery() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    if vm.heap.gc_stress {
        return; // Stress bypasses both forms of optional allocation.
    }
    let a = alloc_array(&mut vm, 256, ElementsKind::HoleyValues).unwrap();
    let root = vm.push_root(Value::from_object(a));
    array_set_length(&mut vm, a, 256).unwrap();
    for i in 0..255 {
        array_set(&mut vm, a, i, Value::from_i32(i as i32)).unwrap();
    }
    while vm.state.nursery_end - vm.state.nursery_ptr >= 2048 {
        alloc_array(&mut vm, 128, ElementsKind::PackedValues).unwrap();
    }
    // The old backing will consume the last charged bytes while the
    // physical nursery still has room for an inline allocation.
    vm.sync_heap_from_state();
    let charge = vm.heap.max_heap_bytes - vm.heap.charged_bytes() - ibex_heap::double_array_size(256);
    vm.heap.charge_aux(charge).unwrap();
    vm.sync_state_from_heap();
    assert!(vm.state.nursery_end > vm.state.nursery_ptr);
    let p = vm.root_at(root).as_ptr().unwrap();
    let collections = (vm.heap.minor_gcs, vm.heap.major_gcs);
    array_set(&mut vm, p, 255, Value::from_i32(-8)).unwrap();
    assert_eq!((vm.heap.minor_gcs, vm.heap.major_gcs), collections);
    let cell = unsafe { &*vm.heap.ptr_to_raw(p).cast::<ibex_heap::ArrayCell>() };
    assert_eq!(cell.header.aux(), ElementsKind::PackedDouble as u16);
    assert!(!vm.heap.is_nursery(cell.storage));
    assert_eq!(vm.state.nursery_end, vm.state.nursery_ptr);
    vm.heap.release_aux(charge);
    vm.collect_major().unwrap();
    let p = vm.root_at(root).as_ptr().unwrap();
    assert_eq!(array_get(&vm, p, 255), Value::from_i32(-8));
    array_delete(&mut vm, p, 1).unwrap();
    let p = vm.root_at(root).as_ptr().unwrap();
    assert!(!array_has(&vm, p, 1));
    assert_eq!(array_get(&vm, p, 255), Value::from_i32(-8));
    vm.pop_roots(root);
}

#[test]
fn numeric_fill_preserves_holes_and_nonnumeric_slots() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    for except in [None, Some(Value::UNDEFINED), Some(Value::FALSE)] {
        let a = alloc_array(&mut vm, 64, ElementsKind::HoleyValues).unwrap();
        let root = vm.push_root(Value::from_object(a));
        array_set_length(&mut vm, a, 256).unwrap();
        for i in 0..256 {
            let v = if i == 17 {
                let Some(v) = except else { continue };
                v
            } else {
                Value::from_i32(i as i32)
            };
            let p = vm.root_at(root).as_ptr().unwrap();
            array_set(&mut vm, p, i, v).unwrap();
        }
        let p = vm.root_at(root).as_ptr().unwrap();
        let kind = unsafe { (*vm.heap.ptr_to_raw(p).cast::<ibex_heap::ArrayCell>()).header.aux() };
        assert_eq!(kind, ElementsKind::HoleyValues as u16);
        assert_eq!(array_has(&vm, p, 17), except.is_some());
        assert_eq!(array_get(&vm, p, 17), except.unwrap_or(Value::UNDEFINED));
        assert_eq!(array_get(&vm, p, 255), Value::from_i32(255));
        vm.pop_roots(root);
    }
}

#[test]
fn large_dense_holey_array_stays_dense_past_65536() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let n = 200_000usize;
    let a = alloc_array(&mut vm, 64, ElementsKind::HoleyValues).unwrap();
    let ra = vm.push_root(Value::from_object(a));
    let p = vm.root_at(ra).as_ptr().unwrap();
    array_set_length(&mut vm, p, (n + 1) as u32).unwrap();
    for i in 0..=n {
        let p = vm.root_at(ra).as_ptr().unwrap();
        array_set(&mut vm, p, i, Value::from_f64(0.0)).unwrap();
    }
    let ap = vm.root_at(ra).as_ptr().unwrap();
    let props = unsafe { (*(vm.heap.ptr_to_raw(ap) as *const ibex_heap::ArrayCell)).props };
    assert!(props.is_null(), "sequentially filled array should stay dense past 65536");

    let mut i = 2usize;
    while i * i <= n {
        let ap = vm.root_at(ra).as_ptr().unwrap();
        if array_get(&vm, ap, i).as_f64() == Some(0.0) {
            let mut j = i * i;
            while j <= n {
                let p = vm.root_at(ra).as_ptr().unwrap();
                array_set(&mut vm, p, j, Value::from_f64(1.0)).unwrap();
                j += i;
            }
        }
        i += 1;
    }
    let ap = vm.root_at(ra).as_ptr().unwrap();
    let mut primes = 0usize;
    for k in 2..=n {
        if array_get(&vm, ap, k).as_f64() == Some(0.0) {
            primes += 1;
        }
    }
    assert_eq!(primes, 17_984);
    vm.pop_roots(ra);
}

#[test]
fn sparse_array_large_jump_stays_sparse() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let a = alloc_array(&mut vm, 64, ElementsKind::HoleyValues).unwrap();
    let ra = vm.push_root(Value::from_object(a));
    let p = vm.root_at(ra).as_ptr().unwrap();
    array_set_length(&mut vm, p, 10_000_000).unwrap();
    let p = vm.root_at(ra).as_ptr().unwrap();
    array_set(&mut vm, p, 9_999_999, Value::from_f64(42.0)).unwrap();

    let ap = vm.root_at(ra).as_ptr().unwrap();
    assert_eq!(array_len(&vm, ap), 10_000_000);
    assert_eq!(array_get(&vm, ap, 9_999_999).as_f64(), Some(42.0));
    let (props, st_cap) = unsafe {
        let cell = &*(vm.heap.ptr_to_raw(ap) as *const ibex_heap::ArrayCell);
        let cap = (*(vm.heap.ptr_to_raw(cell.storage) as *const ibex_heap::SmallValueArrayCell))
            .header
            .extra;
        (cell.props, cap)
    };
    assert!(!props.is_null(), "large sparse jump should store in arr.props");
    assert!(st_cap <= 64, "sparse write must not allocate huge dense backing buffer");
    vm.pop_roots(ra);
}

#[test]
fn dict_object_exceeds_u16_slot_limit() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let proto = vm.roots.intrinsics.object_proto;
    let obj = alloc_object_with_proto(&mut vm, proto, 4).unwrap();
    let ro = vm.push_root(Value::from_object(obj));
    let count = 70_000u32;
    for i in 0..count {
        let key = format!("k{i}");
        let atom = vm.roots.atoms.intern(&key);
        let op = vm.root_at(ro).as_ptr().unwrap();
        put_own_prop_unchecked(&mut vm, op, atom, Value::from_f64(i as f64)).unwrap();
    }
    for check in [0u32, 1, 63, 64, 65_535, 65_536, 65_537, 69_999] {
        let atom = vm.roots.atoms.intern(&format!("k{check}"));
        let ov = vm.root_at(ro);
        assert_eq!(
            get_prop_result(&mut vm, ov, atom, None).unwrap().as_f64(),
            Some(check as f64),
            "property k{check} must not be clobbered by u16 slot wraparound"
        );
    }
    vm.pop_roots(ro);
}

#[test]
fn frozen_sealed_non_extensible_array_mutations_do_not_corrupt() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    // 1. Frozen array: push/pop/elem_set/elem_delete must fail without mutating length or elements.
    let fr = alloc_array(&mut vm, 4, ElementsKind::PackedDouble).unwrap();
    let r_fr = vm.push_root(Value::from_object(fr));
    for x in [1.0, 2.0, 3.0] {
        let p = vm.root_at(r_fr).as_ptr().unwrap();
        array_push(&mut vm, p, Value::from_f64(x)).unwrap();
    }
    let fr_v = vm.root_at(r_fr);
    call_builtin(&mut vm, BuiltinId::ObjectFreeze, Value::UNDEFINED, &[fr_v], 0).unwrap();
    let fr_v = vm.root_at(r_fr);
    assert!(call_builtin(&mut vm, BuiltinId::ArrayPush, fr_v, &[Value::from_f64(4.0)], 0).is_err());
    let fr_v = vm.root_at(r_fr);
    assert!(call_builtin(&mut vm, BuiltinId::ArrayPop, fr_v, &[], 0).is_err());
    let fr_v = vm.root_at(r_fr);
    assert!(crate::array_generic::elem_set(&mut vm, fr_v, 0, Value::from_f64(9.0)).is_err());
    let fr_v = vm.root_at(r_fr);
    assert!(crate::array_generic::elem_delete(&mut vm, fr_v, 0).is_err());
    let fr_p = vm.root_at(r_fr).as_ptr().unwrap();
    assert_eq!(array_len(&vm, fr_p), 3);
    assert_eq!(array_get(&vm, fr_p, 0).as_f64(), Some(1.0));
    assert_eq!(array_get(&vm, fr_p, 2).as_f64(), Some(3.0));

    // 2. Sealed array: existing index write succeeds, push/pop/delete fail without mutating.
    let sl = alloc_array(&mut vm, 4, ElementsKind::PackedDouble).unwrap();
    let r_sl = vm.push_root(Value::from_object(sl));
    for x in [10.0, 20.0, 30.0] {
        let p = vm.root_at(r_sl).as_ptr().unwrap();
        array_push(&mut vm, p, Value::from_f64(x)).unwrap();
    }
    let sl_v = vm.root_at(r_sl);
    call_builtin(&mut vm, BuiltinId::ObjectSeal, Value::UNDEFINED, &[sl_v], 0).unwrap();
    let sl_p = vm.root_at(r_sl).as_ptr().unwrap();
    assert!(is_object_sealed(&vm, sl_p));
    let sl_v = vm.root_at(r_sl);
    crate::array_generic::elem_set(&mut vm, sl_v, 1, Value::from_f64(25.0)).unwrap();
    let sl_v = vm.root_at(r_sl);
    assert!(call_builtin(&mut vm, BuiltinId::ArrayPush, sl_v, &[Value::from_f64(40.0)], 0).is_err());
    let sl_v = vm.root_at(r_sl);
    assert!(call_builtin(&mut vm, BuiltinId::ArrayPop, sl_v, &[], 0).is_err());
    let a0 = vm.roots.atoms.intern("0");
    let sl_v = vm.root_at(r_sl);
    assert!(!delete_prop_by_atom(&mut vm, sl_v, a0));
    let sl_p = vm.root_at(r_sl).as_ptr().unwrap();
    assert_eq!(array_len(&vm, sl_p), 3);
    assert_eq!(array_get(&vm, sl_p, 0).as_f64(), Some(10.0));
    assert_eq!(array_get(&vm, sl_p, 1).as_f64(), Some(25.0));
    assert_eq!(array_get(&vm, sl_p, 2).as_f64(), Some(30.0));
    vm.pop_roots(r_fr);
}

#[test]
fn script_declarations_extend_only_the_global_transition_chain() {
    use crate::descriptor::add_own_prop_with_attrs;
    use crate::shape::{PROP_ENUMERABLE, PROP_WRITABLE};
    let mut vm = Vm::new(VmConfig { lockdown: false, ..VmConfig::default() }).unwrap();
    let global = vm.push_root(Value::from_object(vm.roots.intrinsics.global_obj));
    let proto = vm.roots.intrinsics.object_proto;
    let ordinary = alloc_object_with_proto(&mut vm, proto, 4).unwrap();
    let object = vm.push_root(Value::from_object(ordinary));
    let shape = |vm: &Vm, root| {
        let ptr = vm.root_at(root).as_ptr().unwrap();
        unsafe { (*vm.heap.ptr_to_raw(ptr).cast::<ibex_heap::ObjectCell>()).header.extra }
    };
    for (root, limit) in [(object, 256), (global, 1024)] {
        let start = vm.shapes.get(shape(&vm, root)).prop_count;
        for i in start..=limit {
            let atom = vm.roots.atoms.intern(&format!("field_{i}"));
            let value = Value::from_f64(i as f64);
            if root == global && i > 256 && i % 2 == 1 {
                let ptr = vm.root_at(root).as_ptr().unwrap();
                put_own_prop_unchecked(&mut vm, ptr, atom, value).unwrap();
            } else {
                add_own_prop_with_attrs(&mut vm, root, atom, PROP_WRITABLE | PROP_ENUMERABLE, value)
                    .unwrap();
            }
            assert_eq!(vm.shapes.is_dict(shape(&vm, root)), i == limit);
            let receiver = vm.root_at(root);
            assert_eq!(get_prop_by_atom(&mut vm, receiver, atom), value);
        }
    }
    vm.pop_roots(global);
}

#[test]
fn fresh_string_arrays_preserve_registers_and_survive_collection() {
    // @ref LLP 0001#3.4 — r0 starts as a string but a push from r0 must
    // observe the newly allocated array. A cached load must also update r1.
    for (load, first, second) in [(true, 1, 1), (true, 1, 2), (false, 1, 1), (false, 0, 1)] {
        let mut m = ModuleBuilder::new();
        let name_str = m.intern_string("main");
        let a = m.intern_string("first") as u8;
        let b = m.intern_string("other") as u8;
        let mut e = Emitter::new();
        e.emit_u8_u8(Opcode::LoadStr8, 0, a);
        e.emit_u8_u8(Opcode::LoadStr8, 1, if load { b } else { a });
        e.emit_u8_u8(Opcode::LoadStr8, 2, b);
        e.emit_u8_u8(Opcode::NewArray8, 0, 3);
        if load {
            e.emit_u8_u8(Opcode::LoadStr8, 1, a);
        }
        for src in [first, second, 1] {
            e.emit_u8_u8(Opcode::ArrayPush, 0, src);
        }
        e.emit_u8(Opcode::Ret, 0);
        let id = m.add_function(FuncBuild {
            name_str,
            num_regs: 3,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: e.finish(),
            handlers: vec![],
        });
        m.set_entry(u32::from(id));
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let array = vm.run_module(m.finish()).unwrap();
        let root = vm.push_root(array);
        vm.collect_minor().unwrap();
        vm.collect_major().unwrap();
        let ptr = vm.root_at(root).as_ptr().unwrap();
        let values = [
            vm.root_at(root),
            Value::from_string(vm.roots.mod_strings[0][a as usize]),
            Value::from_string(vm.roots.mod_strings[0][b as usize]),
        ];
        assert_eq!(array_len(&vm, ptr), 3);
        for (i, src) in [first, second, 1].into_iter().enumerate() {
            assert_eq!(array_get(&vm, ptr, i), values[src as usize]);
        }
        array_set_length(&mut vm, ptr, 1).unwrap();
        let ptr = vm.root_at(root).as_ptr().unwrap();
        array_set_length(&mut vm, ptr, 4).unwrap();
        let ptr = vm.root_at(root).as_ptr().unwrap();
        assert!((1..4).all(|i| !array_has(&vm, ptr, i)));
        vm.pop_roots(root);
    }
}

#[cfg(feature = "jit")]
#[test]
fn jit_preserves_first_constructor_overflow_slots() {
    // The field initializer runs outside the constructor's direct PutById sequence.
    let bytes = ibex_compile::compile_source(
        r#"
        class Wide {
            a; b; c; d; e; f; g; h; i; j; k; l; m;
            constructor(x) { this.m = x; }
        }
        class Small { constructor(x) { this.a = x; } }
        const first = new Wide(4), second = new Wide(6);
        globalThis.sum = first.m + second.m + new Small(2).a;
        "#,
        &Default::default(),
    )
    .unwrap();
    for jit in [false, true] {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        if jit {
            vm.jit_compile_hook = Some(Box::new(|_, _, _| None));
        }
        vm.run_module(bytes.clone()).unwrap();
        assert_eq!(vm.get_global("sum").as_f64(), Some(12.0));
        let caps: Vec<_> = vm.modules[0].funcs
            .iter()
            .map(|f| f.ctor_inline_cap)
            .filter(|&cap| cap != 0)
            .collect();
        assert!(caps.contains(&4));
        assert_eq!(caps.iter().copied().max(), Some(if jit { 12 } else { 14 }));
    }
}

#[cfg(not(feature = "jit"))]
#[test]
fn frozen_lengths_share_an_immutable_descriptor_but_keep_their_values() {
    // @ref LLP 0007.017#2.1 — a new length descriptor needs no dictionary.
    use crate::object_es2024::{aux_props_of, set_integrity_level};
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let mut shape = None;
    let epoch = vm.shapes.proto_mutation_epoch;
    let optimized = !vm.heap.gc_stress && vm.state.gc_stress == 0;
    for n in [0, 2, 1, 4] {
        let array = alloc_array(&mut vm, 4, ElementsKind::PackedDouble).unwrap();
        let r = vm.push_root(Value::from_object(array));
        for _ in 0..n {
            let current = vm.root_at(r).as_ptr().unwrap();
            array_push(&mut vm, current, Value::from_f64(4.0)).unwrap();
        }
        let live = vm.root_at(r);
        let frozen = set_integrity_level(&mut vm, live, true).unwrap();
        assert_eq!(vm.root_at(r), frozen);
        let props = aux_props_of(&vm, frozen.as_ptr().unwrap());
        assert!(!props.is_null());
        let id = unsafe { (*vm.heap.ptr_to_raw(props).cast::<ibex_heap::CellHeader>()).extra };
        let length = vm.shapes.lookup(id, vm.wk.length).unwrap();
        assert_eq!(length.attrs, 0);
        assert_eq!(
            crate::object::read_own_slot(&vm, props, length.slot).as_f64(),
            Some(f64::from(n))
        );
        if optimized {
            assert!(!vm.shapes.is_dict(id));
            assert_eq!(id, *shape.get_or_insert(id));
            assert_eq!(vm.shapes.proto_mutation_epoch, epoch);
        }
        vm.pop_roots(r);
    }
}

#[test]
fn freezing_dense_and_sparse_arrays_preserves_descriptors_and_trap_entry() {
    let src = r#"
        let reads = 0;
        const key = Symbol("key");
        const handler = { get(t,k) { reads++; return t[k]; } };
        const receiver = new Proxy({ x: 3 },handler);
        function read() { return receiver.x; }
        for (let i = 0; i < 6; i++) {
            const a = i % 2 === 0 ? [1,2,3] : [1,,3];
            if (i === 2) Object.defineProperty(a,key,{value:7,configurable:true});
            if (i === 3) Object.defineProperty(a,"length",{writable:false});
            if (i === 4) Object.seal(a);
            const child = i === 5 ? Object.create(a) : null;
            if (read() !== 3 || read() !== 3) throw 1;
            if (Object.freeze(a) !== a || !Object.isFrozen(a)) throw 2;
            const desc = Object.getOwnPropertyDescriptor(a,"length");
            if (desc.value !== 3 || desc.writable || desc.configurable || desc.enumerable) throw 3;
            if (Reflect.set(a,"length",5) || Reflect.set(a,"b",2)) throw 4;
            if (i === 2 && (a[key] !== 7 || Reflect.ownKeys(a)[4] !== key)) throw 5;
            if (i === 5 && child.length !== 3) throw 6;
            if (read() !== 3 || read() !== 3) throw 7;
            Object.freeze(a);
        }
        globalThis.answer = reads;
    "#;
    check_cached_calls(src, 24.0, true);
}
