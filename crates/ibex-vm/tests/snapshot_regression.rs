//! Regression tests for `IBS0` relocatable snapshots:
//! - Exhaustive HostCap rejection across every value-bearing cell family & bound callbacks
//! - Pre-install image validation & checksum integrity + all external payload round trips
//! - Bound functions & partially consumed iterator preservation
//! - Fuel-paused turn refusal without disturbing continuation
//! - Deterministic `Math.random()` RNG continuation preservation

use ibex_bc::{Emitter, FuncBuild, ModuleBuilder, Opcode};
use ibex_heap::{
    CellHeader, CellKind, ClosureCell, DEFAULT_MAX_HEAP_BYTES, ElementsKind, RegExpCell,
    TypedArrayKind, UpvalCell,
};
use ibex_value::{HeapPtr32, HostCap, SmallValue, Value};
use ibex_vm::builtins::BuiltinId;
use ibex_vm::snapshot::snapshot_checksum;
use ibex_vm::vm::{BoundCallback, IterKind};
use ibex_vm::{
    RunOutcome, Vm, VmConfig, bigint, builtins, collections, object, promise, regexp_js,
    save_snapshot,
};

const HEADER_LEN: usize = 16;

#[test]
fn empty_slice_and_concat_results_remain_writable_after_restore() {
    let ibc = ibex_compile::compile_source(
        r#"
        const results = [];
        for (let i = 0; i < 8; i++) {
            const a = [];
            results.push(a.slice(1), a.concat([]));
        }
        globalThis.check = () => {
            for (let i = 0; i < results.length; i++) {
                const a = results[i];
                if (a.length !== 0) return false;
                a.push(i, "ok");
                if (a[0] !== i || a[1] !== "ok") return false;
            }
            return results.length === 16;
        };
        "#,
        &ibex_compile::CompileOptions::default(),
    )
    .unwrap();
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.run_module(ibc).unwrap();
    let image = save_snapshot(&mut vm).unwrap();
    let mut restored = Vm::from_snapshot(&image, DEFAULT_MAX_HEAP_BYTES).unwrap();
    assert_eq!(restored.call_global("check", &[]).unwrap(), Value::TRUE);
}

// @ref LLP 0007.016#22-epoch-stamped-object-key-hashing-for-mapsetweakmap-collection_hashrs-collectionsrs-dispatch_fast_extrac-jsonrs — keep every key live so compaction alone cannot discard the index.
#[test]
fn snapshot_rebuilds_weak_indexes_with_all_keys_live() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let proto = vm.roots.intrinsics.weakmap_proto;
    let map = collections::alloc_collection(&mut vm, CellKind::WeakMap, proto).unwrap();
    vm.set_global("wm", Value::from_object(map)).unwrap();
    let proto = vm.roots.intrinsics.weakset_proto;
    let set = collections::alloc_collection(&mut vm, CellKind::WeakSet, proto).unwrap();
    vm.set_global("ws", Value::from_object(set)).unwrap();
    for i in 0..24 {
        let name = format!("key{i}");
        let proto = vm.roots.intrinsics.object_proto;
        let key = object::alloc_object_with_proto(&mut vm, proto, 0).unwrap();
        vm.set_global(&name, Value::from_object(key)).unwrap();
        let map = vm.get_global("wm").as_ptr().unwrap();
        let key = vm.get_global(&name);
        collections::map_set(&mut vm, map, key, Value::from_i32(i), true).unwrap();
        let set = vm.get_global("ws").as_ptr().unwrap();
        let key = vm.get_global(&name);
        collections::set_add(&mut vm, set, key, true).unwrap();
    }
    for _ in 0..2 {
        let bytes = save_snapshot(&mut vm).unwrap();
        vm = Vm::from_snapshot(&bytes, DEFAULT_MAX_HEAP_BYTES).unwrap();
        for i in 0..24 {
            let name = format!("key{i}");
            let map = vm.get_global("wm").as_ptr().unwrap();
            let key = vm.get_global(&name);
            let value = ibex_vm::collection_hash::map_get_refresh(&mut vm, map, key);
            assert_eq!(value.unwrap().as_f64(), Some(i as f64));
            let set = vm.get_global("ws").as_ptr().unwrap();
            let key = vm.get_global(&name);
            assert!(ibex_vm::collection_hash::set_has_refresh(&mut vm, set, key));
        }
    }
}

#[test]
fn from_snapshot_preserves_lockdown_module_closures_shapes_regexps_and_externals() {
    let mut mb = ModuleBuilder::new();
    let s_entry = mb.intern_string("entry");
    let s_main = mb.intern_string("main");

    let mut ef = Emitter::new();
    ef.emit_u8_i8(Opcode::LoadI8, 0, 40);
    ef.emit_u8_i8(Opcode::LoadI8, 1, 2);
    ef.emit_u8_u8_u8(Opcode::AddN, 2, 0, 1);
    ef.emit_u8(Opcode::Ret, 2);
    let entry_id = mb.add_function(FuncBuild {
        name_str: s_entry,
        num_regs: 4,
        num_params: 0,
        num_ics: 0,
        num_upvalues: 0,
        flags: 0,
        code: ef.finish(),
        handlers: vec![],
    });

    let mut em = Emitter::new();
    em.emit_u8_u16_u8(Opcode::NewClosure, 0, entry_id, 0);
    em.emit_u8_u16_u8(Opcode::PutGlobalById, 0, s_entry as u16, 0);
    em.emit_u8(Opcode::Ret, 0);
    let main_id = mb.add_function(FuncBuild {
        name_str: s_main,
        num_regs: 2,
        num_params: 0,
        num_ics: 1,
        num_upvalues: 0,
        flags: 0,
        code: em.finish(),
        handlers: vec![],
    });
    mb.set_entry(main_id as u32);
    let ibc = mb.finish();

    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.run_module(ibc).unwrap();

    // Populate custom shaped object, RegExp, large external string (>16 KiB), TypedArray, and external BigInt.
    let obj_proto = vm.roots.intrinsics.object_proto;
    let cfg_obj = object::alloc_object_with_proto(&mut vm, obj_proto, 4).unwrap();
    let r_cfg = vm.push_root(Value::from_object(cfg_obj));
    let k_ver = vm.roots.atoms.intern("schemaVersion");
    object::put_own_prop_unchecked(&mut vm, cfg_obj, k_ver, Value::from_f64(7.0)).unwrap();
    let cfg_live = vm.root_at(r_cfg);
    vm.set_global("cfg", cfg_live).unwrap();
    vm.pop_roots(r_cfg);

    let re = regexp_js::alloc_regexp(&mut vm, r"^cfg_(\d+)$", "i").unwrap();
    vm.set_global("pat", re).unwrap();

    let big_str = "x".repeat(24 * 1024);
    let big_ptr = vm.alloc_str(&big_str).unwrap();
    vm.set_global("bigStr", Value::from_string(big_ptr))
        .unwrap();

    let ta = object::alloc_typed_array(&mut vm, TypedArrayKind::Uint8, 8).unwrap();
    object::typed_array_set(&vm, ta, 5, Value::from_f64(123.0));
    vm.set_global("buf", Value::from_object(ta)).unwrap();

    let huge = bigint::BigIntVal::parse_str("1234567890123456789012345678901234567890").unwrap();
    let huge_val = bigint::alloc_bigint(&mut vm, &huge).unwrap();
    vm.set_global("hugeInt", huge_val).unwrap();

    for i in 0..70 {
        vm.set_global(&format!("dict_key_{i}"), Value::from_f64(i as f64))
            .unwrap();
    }

    let snap = save_snapshot(&mut vm).unwrap();
    drop(vm);

    let mut vm2 = Vm::from_snapshot(&snap, DEFAULT_MAX_HEAP_BYTES).unwrap();
    assert!(vm2.locked_down);

    let obj_proto2 = Value::from_object(vm2.roots.intrinsics.object_proto);
    let k_bad = vm2.roots.atoms.intern("polluted");
    assert!(object::put_prop_with_ic(&mut vm2, obj_proto2, k_bad, Value::TRUE, None).is_err());

    let ans = vm2.call_global("entry", &[]).unwrap();
    assert_eq!(ans.as_f64(), Some(42.0));

    let cfg2 = vm2.get_global("cfg");
    let k_ver2 = vm2.roots.atoms.lookup("schemaVersion").unwrap();
    assert_eq!(
        object::get_prop_by_atom(&mut vm2, cfg2, k_ver2).as_f64(),
        Some(7.0)
    );

    let pat2 = vm2.get_global("pat");
    let r_pat = vm2.push_root(pat2);
    let probe = Value::from_string(vm2.alloc_str("CFG_99").unwrap());
    let pat_live = vm2.root_at(r_pat);
    assert_eq!(
        regexp_js::builtin_regexp_test(&mut vm2, pat_live, &[probe]).unwrap(),
        Value::TRUE
    );
    vm2.pop_roots(r_pat);

    let big2 = vm2.get_global("bigStr");
    assert_eq!(vm2.format_value(big2).len(), 24 * 1024);
    let ta2 = vm2.get_global("buf").as_ptr().unwrap();
    assert_eq!(object::typed_array_get(&vm2, ta2, 5).as_f64(), Some(123.0));
    let huge2 = vm2.get_global("hugeInt");
    assert_eq!(
        vm2.format_value(huge2),
        "1234567890123456789012345678901234567890"
    );
    assert_eq!(vm2.get_global("dict_key_69").as_f64(), Some(69.0));
}

#[test]
fn snapshot_rejects_host_cap_in_every_value_bearing_cell_family() {
    let cap = Value::from_host_cap(HostCap(42));
    let cap_sv = SmallValue::try_pack_inline(cap).unwrap();

    // 1. Closure upvalue slot
    {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let cl = vm.alloc_gc(ibex_heap::closure_size(1)).unwrap();
        unsafe {
            let p = vm.heap.ptr_to_raw(cl);
            let c = p as *mut ClosureCell;
            (*c).header = CellHeader::new(CellKind::Closure, 0, 1, 0);
            (*c).proto = vm.roots.intrinsics.function_proto;
            (*c).instance_shape = 0;
            (*c).props = HeapPtr32::NULL;
            (*c).module_id = 0;
            *(p.add(core::mem::size_of::<ClosureCell>()) as *mut SmallValue) = cap_sv;
        }
        vm.set_global("leak", Value::from_object(cl)).unwrap();
        assert!(
            save_snapshot(&mut vm).is_err(),
            "must reject HostCap in Closure"
        );
    }

    // 2. UpvalCell
    {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let uv = vm.alloc_gc(core::mem::size_of::<UpvalCell>()).unwrap();
        unsafe {
            let c = vm.heap.ptr_to_raw(uv) as *mut UpvalCell;
            (*c).header = CellHeader::new(CellKind::UpvalCell, 0, 0, 0);
            (*c).value = cap_sv;
            (*c).pad = 0;
        }
        let r_uv = vm.push_root(Value::from_cell(uv));
        let cl = vm.alloc_gc(ibex_heap::closure_size(1)).unwrap();
        let uv_live = vm.root_at(r_uv).as_ptr().unwrap();
        vm.pop_roots(r_uv);
        unsafe {
            let p = vm.heap.ptr_to_raw(cl);
            let c = p as *mut ClosureCell;
            (*c).header = CellHeader::new(CellKind::Closure, 0, 1, 0);
            (*c).proto = vm.roots.intrinsics.function_proto;
            (*c).instance_shape = 0;
            (*c).props = HeapPtr32::NULL;
            (*c).module_id = 0;
            *(p.add(core::mem::size_of::<ClosureCell>()) as *mut SmallValue) =
                SmallValue::from_cell(uv_live);
        }
        vm.set_global("leak", Value::from_object(cl)).unwrap();
        assert!(
            save_snapshot(&mut vm).is_err(),
            "must reject HostCap in UpvalCell"
        );
    }

    // 3. Promise result
    {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let pr = promise::alloc_promise(&mut vm).unwrap();
        promise::resolve_promise(&mut vm, pr, cap).unwrap();
        vm.drain_microtasks().unwrap();
        vm.set_global("leak", Value::from_object(pr)).unwrap();
        assert!(
            save_snapshot(&mut vm).is_err(),
            "must reject HostCap in Promise"
        );
    }

    // 4. RegExp last_index
    {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let re = regexp_js::alloc_regexp(&mut vm, "abc", "g").unwrap();
        unsafe {
            let c = vm.heap.ptr_to_raw(re.as_ptr().unwrap()) as *mut RegExpCell;
            (*c).last_index = cap_sv;
        }
        vm.set_global("leak", re).unwrap();
        assert!(
            save_snapshot(&mut vm).is_err(),
            "must reject HostCap in RegExp"
        );
    }

    // 5. BoundCallback preset_args
    {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let cb_id = vm.register_bound_callback(BoundCallback::BoundFn {
            target: Value::UNDEFINED,
            this_arg: Value::UNDEFINED,
            preset_args: vec![cap],
        });
        let nf =
            object::alloc_native_fn(&mut vm, BuiltinId::BoundCallback as u32, "b", cb_id).unwrap();
        vm.set_global("leak", Value::from_object(nf)).unwrap();
        assert!(
            save_snapshot(&mut vm).is_err(),
            "must reject HostCap in BoundCallback"
        );
    }

    // 6. Object property & Array element & NativeFn HostCap
    {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        vm.set_global("leak", cap).unwrap();
        assert!(
            save_snapshot(&mut vm).is_err(),
            "must reject HostCap in Object"
        );
    }
    {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let arr = object::alloc_array(&mut vm, 2, ElementsKind::PackedValues).unwrap();
        object::array_push(&mut vm, arr, cap).unwrap();
        vm.set_global("leak", Value::from_object(arr)).unwrap();
        assert!(
            save_snapshot(&mut vm).is_err(),
            "must reject HostCap in SmallValueArray"
        );
    }
    {
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        let hf = ibex_vm::make_host_cap_fn(&mut vm, "cap", HostCap(1)).unwrap();
        vm.set_global("leak", hf).unwrap();
        assert!(
            save_snapshot(&mut vm).is_err(),
            "must reject HostCap NativeFn"
        );
    }
}

#[test]
fn snapshot_rejects_corrupted_images_before_heap_install() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let ta = object::alloc_typed_array(&mut vm, TypedArrayKind::Uint8, 8).unwrap();
    object::typed_array_set(&vm, ta, 2, Value::from_f64(77.0));
    vm.set_global("ta", Value::from_object(ta)).unwrap();
    let snap = save_snapshot(&mut vm).unwrap();

    // 1. Bad magic & truncated header
    assert!(Vm::from_snapshot(b"BAD!", DEFAULT_MAX_HEAP_BYTES).is_err());
    assert!(Vm::from_snapshot(&snap[..12], DEFAULT_MAX_HEAP_BYTES).is_err());

    // 2. Single flipped payload bit fails checksum immediately
    let mut flipped = snap.clone();
    let mid = flipped.len() / 2;
    flipped[mid] ^= 0x01;
    assert!(Vm::from_snapshot(&flipped, DEFAULT_MAX_HEAP_BYTES).is_err());

    // 3. Re-checksummed image with corrupted TypedArray view range > ArrayBuffer byte_len
    let mut bad = snap.clone();
    let needle = [12u8, 0, 0, 0, 8, 0, 0, 0];
    let pos = bad
        .windows(needle.len())
        .rposition(|w| w == needle)
        .expect("TypedArrayCell header present");
    bad[pos + 12..pos + 16].copy_from_slice(&4u32.to_le_bytes());
    let new_sum = snapshot_checksum(&bad[HEADER_LEN..]);
    bad[8..16].copy_from_slice(&new_sum.to_le_bytes());
    assert!(
        Vm::from_snapshot(&bad, DEFAULT_MAX_HEAP_BYTES).is_err(),
        "corrupted TypedArray view range must be rejected even with valid checksum"
    );

    // 4. Re-checksummed image with invalid CellKind byte in TypedArray slot
    let mut bad_kind = snap.clone();
    bad_kind[pos] = 0xFE;
    let sum_kind = snapshot_checksum(&bad_kind[HEADER_LEN..]);
    bad_kind[8..16].copy_from_slice(&sum_kind.to_le_bytes());
    assert!(Vm::from_snapshot(&bad_kind, DEFAULT_MAX_HEAP_BYTES).is_err());

    // 5. Trailing garbage bytes with valid checksum rejected
    let mut trailing = snap.clone();
    trailing.push(0xAA);
    let sum2 = snapshot_checksum(&trailing[HEADER_LEN..]);
    trailing[8..16].copy_from_slice(&sum2.to_le_bytes());
    assert!(Vm::from_snapshot(&trailing, DEFAULT_MAX_HEAP_BYTES).is_err());
}

#[test]
fn snapshot_preserves_bound_functions_and_partial_iterators() {
    let mut mb = ModuleBuilder::new();
    let s_add1 = mb.intern_string("add1");
    let s_main = mb.intern_string("main");
    let mut ef = Emitter::new();
    ef.emit_u8_i8(Opcode::LoadI8, 1, 1);
    ef.emit_u8_u8_u8(Opcode::AddN, 0, 0, 1);
    ef.emit_u8(Opcode::Ret, 0);
    let add1_id = mb.add_function(FuncBuild {
        name_str: s_add1,
        num_regs: 2,
        num_params: 1,
        num_ics: 0,
        num_upvalues: 0,
        flags: 0,
        code: ef.finish(),
        handlers: vec![],
    });
    let mut em = Emitter::new();
    em.emit_u8_u16_u8(Opcode::NewClosure, 0, add1_id, 0);
    em.emit_u8_u16_u8(Opcode::PutGlobalById, 0, s_add1 as u16, 0);
    em.emit_u8(Opcode::Ret, 0);
    let main_id = mb.add_function(FuncBuild {
        name_str: s_main,
        num_regs: 2,
        num_params: 0,
        num_ics: 1,
        num_upvalues: 0,
        flags: 0,
        code: em.finish(),
        handlers: vec![],
    });
    mb.set_entry(main_id as u32);
    let ibc = mb.finish();

    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.run_module(ibc).unwrap();

    // Bind `add1.bind(null, 7)`
    let add1 = vm.get_global("add1");
    let bound = builtins::call_builtin(
        &mut vm,
        BuiltinId::FunctionBind,
        add1,
        &[Value::NULL, Value::from_f64(7.0)],
        0,
    )
    .unwrap();
    vm.set_global("savedBound", bound).unwrap();
    assert_eq!(
        vm.call_global("savedBound", &[]).unwrap().as_f64(),
        Some(8.0)
    );

    // Partially consume an array iterator [10, 20, 30] -> advance once past 10
    let arr = object::alloc_array(&mut vm, 3, ElementsKind::PackedValues).unwrap();
    let r_arr = vm.push_root(Value::from_object(arr));
    for v in [10.0, 20.0, 30.0] {
        let cur = vm.root_at(r_arr).as_ptr().unwrap();
        object::array_push(&mut vm, cur, Value::from_f64(v)).unwrap();
    }
    let arr_val = vm.root_at(r_arr);
    let iter = collections::make_iterator_obj(&mut vm, IterKind::ArrayValues, arr_val).unwrap();
    vm.pop_roots(r_arr);
    vm.set_global("iter", iter).unwrap();

    let next_atom = vm.roots.atoms.intern("next");
    let val_atom = vm.roots.atoms.intern("value");
    let next_fn = object::get_prop_by_atom(&mut vm, iter, next_atom);
    let step1 = vm.call_value(next_fn, iter, &[]).unwrap();
    assert_eq!(
        object::get_prop_by_atom(&mut vm, step1, val_atom).as_f64(),
        Some(10.0)
    );

    let snap = save_snapshot(&mut vm).unwrap();

    let mut vm2 = Vm::from_snapshot(&snap, DEFAULT_MAX_HEAP_BYTES).unwrap();
    assert_eq!(
        vm2.call_global("savedBound", &[]).unwrap().as_f64(),
        Some(8.0)
    );
    let iter2 = vm2.get_global("iter");
    let next_atom2 = vm2.roots.atoms.intern("next");
    let val_atom2 = vm2.roots.atoms.intern("value");
    let done_atom2 = vm2.roots.atoms.intern("done");
    let next_fn2 = object::get_prop_by_atom(&mut vm2, iter2, next_atom2);
    let s2 = vm2.call_value(next_fn2, iter2, &[]).unwrap();
    assert_eq!(
        object::get_prop_by_atom(&mut vm2, s2, val_atom2).as_f64(),
        Some(20.0)
    );
    assert_eq!(
        object::get_prop_by_atom(&mut vm2, s2, done_atom2),
        Value::FALSE
    );
    let s3 = vm2.call_value(next_fn2, iter2, &[]).unwrap();
    assert_eq!(
        object::get_prop_by_atom(&mut vm2, s3, val_atom2).as_f64(),
        Some(30.0)
    );
    let s4 = vm2.call_value(next_fn2, iter2, &[]).unwrap();
    assert_eq!(
        object::get_prop_by_atom(&mut vm2, s4, done_atom2),
        Value::TRUE
    );
}

#[test]
fn snapshot_refuses_fuel_paused_turn_and_leaves_continuation_resumable() {
    let mut mb = ModuleBuilder::new();
    let s_finished = mb.intern_string("finished");
    let s_main = mb.intern_string("main");
    let mut em = Emitter::new();
    em.emit_u8_i8(Opcode::LoadI8, 0, 1);
    em.emit_u8_u16_u8(Opcode::PutGlobalById, 0, s_finished as u16, 0);
    em.emit_u8(Opcode::Ret, 0);
    let main_id = mb.add_function(FuncBuild {
        name_str: s_main,
        num_regs: 2,
        num_params: 0,
        num_ics: 1,
        num_upvalues: 0,
        flags: 0,
        code: em.finish(),
        handlers: vec![],
    });
    mb.set_entry(main_id as u32);
    let ibc = mb.finish();

    let mut vm = Vm::new(VmConfig {
        fuel_budget: 0,
        ..VmConfig::default()
    })
    .unwrap();
    assert!(matches!(
        vm.run_module_stepped(ibc).unwrap(),
        RunOutcome::OutOfFuel
    ));

    // Refuses paused turn before compaction/serialization.
    assert!(save_snapshot(&mut vm).is_err());

    // Original VM remains resumable and sets `finished = 1`.
    let outcome = vm.resume_with_fuel(16).unwrap();
    assert!(matches!(outcome, RunOutcome::Completed(v) if v.as_f64() == Some(1.0)));
    assert_eq!(vm.get_global("finished").as_f64(), Some(1.0));

    // Turn is now complete; snapshot succeeds.
    let snap = save_snapshot(&mut vm).unwrap();
    let mut vm2 = Vm::from_snapshot(&snap, DEFAULT_MAX_HEAP_BYTES).unwrap();
    assert_eq!(vm2.get_global("finished").as_f64(), Some(1.0));
}

#[test]
fn snapshot_preserves_deterministic_rng_sequence() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let first = builtins::call_builtin(&mut vm, BuiltinId::MathRandom, Value::UNDEFINED, &[], 0)
        .unwrap()
        .as_f64()
        .unwrap();

    let snap = save_snapshot(&mut vm).unwrap();
    let mut vm2 = Vm::from_snapshot(&snap, DEFAULT_MAX_HEAP_BYTES).unwrap();

    let mut seq1 = Vec::new();
    let mut seq2 = Vec::new();
    for _ in 0..5 {
        seq1.push(
            builtins::call_builtin(&mut vm, BuiltinId::MathRandom, Value::UNDEFINED, &[], 0)
                .unwrap()
                .as_f64()
                .unwrap(),
        );
        seq2.push(
            builtins::call_builtin(&mut vm2, BuiltinId::MathRandom, Value::UNDEFINED, &[], 0)
                .unwrap()
                .as_f64()
                .unwrap(),
        );
    }
    assert_ne!(seq2[0], first);
    assert_eq!(seq1, seq2);
}

#[test]
fn snapshot_refuses_live_host_roots_and_succeeds_after_unpin() {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let s = Value::from_string(vm.alloc_str("pinned").unwrap());
    let root = vm.pin_host_root(s, 7);

    // Must refuse serialization while any live HostRoot exists!
    let err = vm.save_snapshot().unwrap_err();
    assert!(
        matches!(err, ibex_vm::VmError::Verify(ref msg) if msg.contains("HostRoot")),
        "expected Verify error mentioning HostRoot, got {err:?}"
    );

    // Also refuses live HostPromise!
    assert!(vm.unpin_host_root(root));
    let (_pv, hp) = vm.create_host_promise(8).unwrap();
    let err2 = save_snapshot(&mut vm).unwrap_err();
    assert!(matches!(err2, ibex_vm::VmError::Verify(_)));

    // After unpinning / cancelling, save_snapshot succeeds cleanly!
    vm.resolve_host_promise(&hp, Value::from_f64(1.0)).unwrap();
    vm.drain_microtasks().unwrap();
    let snap = vm.save_snapshot().unwrap();
    assert!(Vm::from_snapshot(&snap, DEFAULT_MAX_HEAP_BYTES).is_ok());
}

#[test]
fn snapshot_checksum_sensitivity_and_v11_header() {
    // Determinism & single-bit flip sensitivity across every tail length class (0..=257)
    for len in [0usize, 1, 3, 4, 7, 8, 15, 31, 32, 33, 47, 64, 137, 257] {
        let mut buf: Vec<u8> = (0..len)
            .map(|i| (i.wrapping_mul(37) ^ 0x5a) as u8)
            .collect();
        let h0 = snapshot_checksum(&buf);
        assert_eq!(h0, snapshot_checksum(&buf));
        for pos in [0, len / 2, len.saturating_sub(1)] {
            if pos < len {
                buf[pos] ^= 0x04;
                assert_ne!(
                    snapshot_checksum(&buf),
                    h0,
                    "bit flip at {pos}/{len} must change checksum"
                );
                buf[pos] ^= 0x04;
            }
        }
        // Length change (trailing zero byte) must also change checksum
        buf.push(0);
        assert_ne!(snapshot_checksum(&buf), h0);
    }

    // IBS0 header rejects previous snapshot version even with recomputed checksum
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let mut snap = vm.save_snapshot().unwrap();
    let cur_ver = ibex_vm::snapshot::SNAPSHOT_VERSION;
    assert_eq!(u32::from_le_bytes(snap[4..8].try_into().unwrap()), cur_ver);
    snap[4..8].copy_from_slice(&(cur_ver - 1).to_le_bytes());
    let sum = snapshot_checksum(&snap[HEADER_LEN..]);
    snap[8..16].copy_from_slice(&sum.to_le_bytes());
    assert!(Vm::from_snapshot(&snap, DEFAULT_MAX_HEAP_BYTES).is_err());
}

#[test]
fn snapshot_preserves_tagged_template_object_identity_and_validates_entries() {
    let ibc = ibex_compile::compile_source(
        r#"
        const tag = (strings) => strings;
        globalThis.getTemplate = () => tag`hello ${1} world`;
        globalThis.first = globalThis.getTemplate();
        globalThis.check = () => globalThis.first === globalThis.getTemplate();
        "#,
        &ibex_compile::CompileOptions::default(),
    )
    .expect("compile");

    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.run_module(ibc).unwrap();
    assert_eq!(vm.call_global("check", &[]).unwrap(), Value::TRUE);

    // Round-trip 1: restored VM preserves identical frozen template array at existing call site.
    let snap1 = save_snapshot(&mut vm).unwrap();
    let mut vm2 = Vm::from_snapshot(&snap1, DEFAULT_MAX_HEAP_BYTES).unwrap();
    assert_eq!(vm2.call_global("check", &[]).unwrap(), Value::TRUE);

    // Round-trip 2: saving again from the restored VM also preserves identity.
    let snap2 = save_snapshot(&mut vm2).unwrap();
    let mut vm3 = Vm::from_snapshot(&snap2, DEFAULT_MAX_HEAP_BYTES).unwrap();
    assert_eq!(vm3.call_global("check", &[]).unwrap(), Value::TRUE);

    // HostCap in template_cache must be rejected on save.
    vm3.roots
        .template_cache
        .insert((0, "bad_cap".into()), Value::from_host_cap(HostCap(7)));
    assert!(
        save_snapshot(&mut vm3).is_err(),
        "must reject HostCap in template_cache"
    );

    // Corrupting the serialized template_cache entry (out-of-bounds module_id) with valid checksum
    // must fail closed before heap install.
    let mut bad_mid = snap1.clone();
    // Section 11 is at the very end: u32 count (=1), u32 mid (=0), u32 site_len, site bytes, u64 val.
    // Find the single template_cache entry by searching for its site string prefix "m0:t".
    let needle = b"m0:t";
    let site_pos = bad_mid
        .windows(needle.len())
        .rposition(|w| w == needle)
        .expect("template_cache site string present");
    let mid_pos = site_pos - 8; // u32 mid precedes u32 site_len
    bad_mid[mid_pos..mid_pos + 4].copy_from_slice(&999u32.to_le_bytes());
    let sum = snapshot_checksum(&bad_mid[HEADER_LEN..]);
    bad_mid[8..16].copy_from_slice(&sum.to_le_bytes());
    assert!(
        Vm::from_snapshot(&bad_mid, DEFAULT_MAX_HEAP_BYTES).is_err(),
        "out-of-bounds template_cache module_id must be rejected"
    );

    // Corrupting the template_cache value to a non-object (number 1.0) must also be rejected.
    let mut bad_val = snap1.clone();
    let val_pos = bad_val.len() - 8;
    bad_val[val_pos..val_pos + 8].copy_from_slice(&Value::from_f64(1.0).raw().to_le_bytes());
    let sum2 = snapshot_checksum(&bad_val[HEADER_LEN..]);
    bad_val[8..16].copy_from_slice(&sum2.to_le_bytes());
    assert!(
        Vm::from_snapshot(&bad_val, DEFAULT_MAX_HEAP_BYTES).is_err(),
        "non-Array template_cache value must be rejected"
    );
}

#[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
#[test]
fn snapshot_checks_reserved_nursery_geometry_before_restore() {
    for max_heap_bytes in [512 << 20, 768 << 20] {
        let config = |grow_nursery| VmConfig {
            grow_nursery,
            max_heap_bytes,
            ..VmConfig::default()
        };
        for growth in [false, true] {
            let mut vm = Vm::new(config(growth)).unwrap();
            let old = vm.heap.old_start_for(false);
            assert_eq!(vm.state.nursery_size, old - vm.heap.nursery_start);
            assert_eq!(old > vm.heap.nursery_end, growth);
            let snap = save_snapshot(&mut vm).unwrap();
            drop(vm);
            assert!(matches!(
                ibex_vm::restore_snapshot(&snap, config(!growth)),
                Err(ibex_vm::VmError::Verify(msg)) if msg.contains("geometry")
            ));
            let restored = ibex_vm::restore_snapshot(&snap, config(growth)).unwrap();
            assert_eq!(restored.heap.old_start_for(false), old);
        }
    }
}

/// @ref LLP 0004#adaptive-nursery — a shrinking minor must still sweep the part it gives up
#[test]
fn shrinking_an_adaptive_nursery_drops_cached_keys_above_it() {
    let grow = r#"
        var ring = [], objs = [], live = [], bad = 0;
        // Little survives each minor, so the nursery grows.
        for (var i = 0; i < 600000; i++) {
            ring[i % 4000] = { a: i, b: [i] };
            // Create and cache new key strings all over the larger nursery.
            if (i >= 400000 && i % 1000 == 0) {
                var o = {}; o["key" + i] = i; objs.push(o);
                for (var j = 0; j < 3; j++) Object.keys(o);
            }
        }
    "#;
    let shrink = r#"
        // Most of these survive, so a minor shrinks it again.
        for (var i = 0; i < 100000; i++) live.push({ a: i, b: [i] });
        for (var i = 0; i < objs.length; i++)
            if (Object.keys(objs[i])[0] !== "key" + (400000 + i * 1000)) bad++;
    "#;
    let mut vm = Vm::new(VmConfig {
        adaptive_nursery: true,
        max_heap_bytes: 128 << 20,
        ..VmConfig::default()
    })
    .unwrap();
    // Stress collects before the nursery can fill.
    (vm.heap.gc_stress, vm.state.gc_stress) = (false, 0);
    let mut run = |src| {
        let opts = ibex_compile::CompileOptions { is_script: true, ..Default::default() };
        let _ = vm.run_module(ibex_compile::compile_source(src, &opts).unwrap()).unwrap();
        vm.heap.nursery_end - vm.heap.nursery_start
    };
    assert_eq!(run(grow), 16 << 20);
    assert_eq!(run(shrink), 4 << 20);
    assert_eq!(vm.get_global("i").as_f64(), Some(200.0));
    assert_eq!(vm.get_global("bad").as_f64(), Some(0.0));
}

#[test]
fn snapshot_checks_adaptive_nursery_geometry_before_restore() {
    let config = |adaptive_nursery, hardened_va_cage| VmConfig {
        adaptive_nursery,
        hardened_va_cage,
        ..VmConfig::default()
    };
    for adaptive in [false, true] {
        let mut vm = Vm::new(config(adaptive, false)).unwrap();
        let old = vm.heap.old_start_for(false);
        assert_eq!(vm.state.nursery_size, old - vm.heap.nursery_start);
        assert_eq!(old > vm.heap.nursery_end, adaptive);
        let snap = save_snapshot(&mut vm).unwrap();
        drop(vm);
        assert!(matches!(
            ibex_vm::restore_snapshot(&snap, config(!adaptive, false)),
            Err(ibex_vm::VmError::Verify(msg)) if msg.contains("geometry")
        ));
        assert!(ibex_vm::restore_snapshot(&snap, config(adaptive, false)).is_ok());
    }
    #[cfg(all(unix, target_pointer_width = "64"))]
    {
        let vm = Vm::new(config(true, true)).unwrap();
        assert_eq!(vm.heap.old_start_for(false), vm.heap.nursery_end);
    }
}

/// Regression for LLP 0028.003 §2.1: valid near-full heap snapshot AND snapshots with embedded
/// modules + external buffers round-trip cleanly (passing post-sync `assert_heap_wf()`), while
/// mismatched heap geometry / inflated header counts fail closed BEFORE allocating `SnapshotCells`.
#[test]
fn llp0028_003_snapshot_pre_validation_geometry_and_near_full_roundtrip() {
    // 1. Valid snapshot with live external buffer + embedded module round-trips cleanly.
    let src = r#"
        globalThis.buf = new Uint8Array(64 * 1024);
        globalThis.buf[0] = 42;
        globalThis.buf[65535] = 99;
        globalThis.halves = new Float16Array(buf.buffer, 2, 3);
        halves.set([1.5, -0, 5e-8]);
        globalThis.checkHalves = () => halves instanceof Float16Array &&
            halves.buffer === buf.buffer && halves.byteOffset === 2 &&
            halves.slice().constructor === Float16Array && halves[0] === 1.5 &&
            Object.is(halves[1], -0) && halves[2] === 2 ** -24;
        globalThis.items = [];
        for (let i = 0; i < 4000; i++) globalThis.items.push({ a: i, b: i + 1 });
        globalThis.itemCount = globalThis.items.length;
    "#;
    let ibc = ibex_compile::compile_source(src, &ibex_compile::CompileOptions::default()).unwrap();
    let cap = 4 * 1024 * 1024;
    let mut vm = Vm::new(VmConfig {
        max_heap_bytes: cap,
        ..VmConfig::default()
    })
    .unwrap();
    let _ = vm.run_module(ibc).unwrap();
    assert_eq!(vm.get_global("itemCount").as_f64(), Some(4000.0));

    let snap = save_snapshot(&mut vm).unwrap();
    let mut vm2 = Vm::from_snapshot(&snap, cap).unwrap();
    assert_eq!(vm2.get_global("itemCount").as_f64(), Some(4000.0));
    assert_eq!(vm2.call_global("checkHalves", &[]).unwrap(), Value::TRUE);

    // 2. Geometry mismatch (different max_heap_bytes -> different old_start) fails closed cleanly.
    let err = match Vm::from_snapshot(&snap, 64 * 1024 * 1024) {
        Err(e) => e,
        Ok(_) => panic!("expected geometry mismatch error"),
    };
    assert!(
        matches!(err, ibex_vm::VmError::Verify(ref msg) if msg.contains("geometry")),
        "expected geometry mismatch error, got {err:?}"
    );

    // 3. Inflated atom_len count header with valid checksum fails immediately on wire-remaining check!
    let mut bad_count = snap.clone();
    // Skip the counted intrinsic table and the host slot count.
    let len_off = HEADER_LEN + 1 + 8;
    let n = u32::from_le_bytes(snap[len_off..len_off + 4].try_into().unwrap()) as usize;
    let atom_len_off = len_off + 4 + n * 4 + 4;
    bad_count[atom_len_off..atom_len_off + 4].copy_from_slice(&0x7fff_ffffu32.to_le_bytes());
    let sum = snapshot_checksum(&bad_count[HEADER_LEN..]);
    bad_count[8..16].copy_from_slice(&sum.to_le_bytes());
    let err2 = match Vm::from_snapshot(&bad_count, cap) {
        Err(e) => e,
        Ok(_) => panic!("expected upfront wire-remaining rejection"),
    };
    assert!(
        matches!(err2, ibex_vm::VmError::Verify(ref msg) if msg.contains("remaining")),
        "expected upfront wire-remaining rejection, got {err2:?}"
    );
}

// @ref LLP 0031.000#transition — restore the advisory count, then replace an old owner's storage.
#[test]
fn boxed_array_overwrites_across_snapshot_and_gc() {
    use ibex_compile::{CompileOptions, compile_source};
    let code = |src| compile_source(src, &CompileOptions::default()).unwrap();
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.heap.gc_stress = false;
    vm.state.gc_stress = 0;
    vm.run_module(code(r#"
        const a = globalThis.buf = new Array(128);
        for (let i = 0; i < 128; ++i) a[i] = i;
        for (let i = 0; i < 127; ++i) a[i] = i + 0.25;
        a[0] = -0;
        globalThis.alias = a;
    "#)).unwrap();
    let image = save_snapshot(&mut vm).unwrap();
    let mut restored = Vm::from_snapshot(&image, DEFAULT_MAX_HEAP_BYTES).unwrap();
    let finish = code(r#"
        const a = globalThis.buf, b = globalThis.alias;
        b[127] = 127.25;
        if (1 / a[0] !== -Infinity || a[127] !== 127.25) throw "stale backing";
        for (let j = 2; j < 127; ++j) if (b[j] !== j + 0.25) throw "lost entry";
        a[1] = NaN;
        if (b[1] === b[1] || b[126] !== 126.25) throw "lost number";
    "#);
    let mut fuels = vec![];
    for vm in [&mut vm, &mut restored] {
        vm.heap.gc_stress = false;
        vm.state.gc_stress = 0;
        vm.collect_major().unwrap();
        let before = vm.fuel_spent();
        vm.run_module(finish.clone()).unwrap();
        fuels.push(vm.fuel_spent() - before);
        vm.collect_minor().unwrap();
        vm.collect_major().unwrap();
        let ptr = vm.get_global("buf").as_ptr().unwrap();
        // SAFETY: the global roots the array and no allocation occurs during this read.
        let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
        assert_eq!(hdr.kind(), Some(CellKind::Array));
        assert_eq!(hdr.aux(), ElementsKind::PackedDouble as u16);
        assert_eq!(ibex_vm::array::array_get(vm, ptr, 126).as_f64(), Some(126.25));
        vm.run_module(code(r#"
            const a = globalThis.alias;
            delete a[3];
            a[4] = "text";
            a.length = 126;
            a.length = 128;
            if (3 in a || 126 in a || a[4] !== "text" || 1/a[0] !== -Infinity) throw "demotion";
        "#)).unwrap();
    }
    assert_eq!(fuels[0], fuels[1]);
}
