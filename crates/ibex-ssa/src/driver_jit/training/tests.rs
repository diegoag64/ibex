use super::*;
use crate::arch::{TargetArch, x86_64_layout::Relocation};
use crate::driver_jit::{CompileConfig, install_runtime_jit};
use ibex_compile::{CompileOptions, compile_source};
use ibex_value::Value;
use ibex_vm::{Vm, VmConfig};

// The jump at byte 6 carries live condition flags into a counted block.
fn code() -> (CompiledCode, Plan) {
    let bytes = vec![
        0x48, 0x8b, 0x02, 0x83, 0xf8, 7, 0xeb, 0, 0x74, 6, 0x48, 0x83, 0xc0, 2, 0xeb, 4, 0x48,
        0x83, 0xe8, 1, 0x48, 0x89, 0x02, 0x31, 0xc0, 0xc3,
    ];
    let relocations = [(6, 8, None, 8), (8, 10, Some(4), 16), (14, 16, None, 20)].map(
        |(start, end, condition, target)| Relocation::Branch {
            start,
            end,
            condition,
            target,
        },
    );
    let hot_len = bytes.len();
    let layout = Plan::from_code(&bytes, hot_len, &relocations, &[hot_len]);
    assert_eq!(
        layout.as_ref().unwrap().offsets().collect::<Vec<_>>(),
        [0, 8, 10, 16, 20]
    );
    (
        CompiledCode {
            bytes,
            hot_len,
            fn_id: 1,
            arch: TargetArch::X86_64,
            num_root_slots: 0,
            deopt_stubs: 0,
        },
        layout.unwrap(),
    )
}

fn fixture() -> Vm {
    let module = compile_source(
        r#"
        globalThis.count = 0;
        globalThis.sample = function(x) { return x + input.value; };
        globalThis.via = function() { return sample(3); };
        globalThis.input = { get value() { count++; return 700; } };
        "#,
        &CompileOptions::default(),
    )
    .unwrap();
    let mut vm = Vm::new(VmConfig {
        lockdown: false,
        ..Default::default()
    })
    .unwrap();
    install_runtime_jit(&mut vm, CompileConfig::default(), 60000);
    vm.run_module(module).unwrap();
    vm
}
fn engine(vm: &mut Vm) -> &mut JitEngine {
    vm.jit_engine_state
        .as_deref_mut()
        .unwrap()
        .downcast_mut()
        .unwrap()
}
fn training_entry(vm: &mut Vm, deferred_predicate: bool) -> IbexAotFn {
    let e = vm.jit_engine_state.as_deref_mut().unwrap().downcast_mut().unwrap();
    let (code, layout) = code();
    let f = publish(e, &mut vm.heap, 0, code, layout, deferred_predicate).unwrap();
    let t = e.training.live.last().unwrap();
    t.recipe.borrow_mut().as_mut().unwrap().identity = false;
    vm.modules[0].jit_fns[1] = Some(f);
    f
}
fn native(vm: &mut Vm, p: IbexAotFn, value: u64) -> u64 {
    vm.state.vm_ptr = (vm as *mut Vm).cast();
    let mut frame = unsafe { core::mem::zeroed::<CallFrame>() };
    frame.fn_id = 1;
    let mut result = value;
    assert_eq!(unsafe { p(&mut *vm.state, &mut frame, &mut result) }, 0);
    result
}
fn counts(vm: &mut Vm) -> Vec<u32> {
    engine(vm).training.live[0]
        .counts
        .iter()
        .map(Cell::get)
        .collect()
}

#[test]
fn deferred_predicate_counts_the_late_arm_before_republication() {
    let mut vm = fixture();
    let entry = training_entry(&mut vm, true);
    let extended = std::env::var_os("IBEX_JIT_NO_DEFERRED_PROFILE").is_none();
    let n = if extended { 40 } else { 4 };
    for i in 0..n {
        let (input, output) = if i < 4 { (3, 5) } else { (7, 6) };
        assert_eq!(native(&mut vm, entry, input), output);
        assert_eq!(vm.modules[0].jit_fns[1].unwrap() as usize, entry as usize);
    }
    assert_eq!(counts(&mut vm), [n, n, 4, n - 4, n]);
    assert_eq!(native(&mut vm, entry, 7), 6);
    let installed = vm.modules[0].jit_fns[1].unwrap();
    assert_ne!(installed as usize, entry as usize);
    assert_eq!(native(&mut vm, installed, 3), 5);
    assert_eq!(counts(&mut vm), [n, n, 4, n - 4, n]);
}

#[test]
fn training_republication_preserves_flags_and_both_code_budget_outcomes() {
    for limited in [false, true] {
        let mut vm = fixture();
        let p = training_entry(&mut vm, false);
        for (input, output) in [(7, 6), (3, 5), (7, 6), (3, 5)] {
            assert_eq!(native(&mut vm, p, input), output);
        }
        assert_eq!(counts(&mut vm), [4, 4, 2, 2, 4]);
        let e = engine(&mut vm);
        let body = e.training.live[0].body.get();
        if limited {
            e.code_budget = e.live_bytes;
            while e.publish_code(&[0xc3; 4096]).is_some() {}
        }
        assert_eq!(native(&mut vm, p, 7), 6);
        let installed = vm.modules[0].jit_fns[1].unwrap();
        assert_ne!(installed as usize, p as usize);
        assert_eq!(installed as usize == body, limited);
        assert!(engine(&mut vm).training.live[0].recipe.borrow().is_none());
        assert_eq!(native(&mut vm, installed, 3), 5);
        assert_eq!(
            counts(&mut vm),
            if limited {
                [6, 6, 3, 3, 6]
            } else {
                [4, 4, 2, 2, 4]
            }
        );
    }
}

// @ref LLP 0029#3.3 — the fifth call reserves the new slab even if the child is still cold.
#[test]
fn promotion_charges_the_heap_while_a_child_entry_is_still_absent() {
    let mut vm = fixture();
    let child = 2; // The generated load below uses slot 2.
    vm.modules[0].jit_fns[child] = None;
    vm.modules[0].jit_hotness[child] = 32;

    // Return 1 when the child has native code and 0 on either miss. Preserve R14
    // and the caller's result pointer while checking the live entry table.
    let mut bytes = vec![
        0x41, 0x56, 0x49, 0x89, 0xfe, 0x49, 0x89, 0xd0, 0x49, 0x8b, 0x96,
    ];
    bytes.extend_from_slice(&(core::mem::offset_of!(VmState, jit_fns) as i32).to_le_bytes());
    bytes.extend_from_slice(&[
        0x48, 0x85, 0xd2, 0x74, 14, // test rdx, rdx; je miss
        0x48, 0x83, 0x7a, 16, 0, 0x74, 7, // cmp [rdx + 2 * 8], 0; je miss
        0xb8, 1, 0, 0, 0, 0xeb, 2, // mov eax, 1; jmp done
        0x31, 0xc0, // miss: xor eax, eax
        0x49, 0x89, 0x00, 0x31, 0xc0, 0x41, 0x5e, 0xc3, // done: store, return status 0
    ]);
    let edges = [
        (18, 20, Some(4), 34),
        (25, 27, Some(4), 34),
        (32, 34, None, 36),
    ];
    let relocations = edges.map(|(start, end, condition, target)| Relocation::Branch {
        start,
        end,
        condition,
        target,
    });
    let hot_len = bytes.len();
    let layout = Plan::from_code(&bytes, hot_len, &relocations, &[hot_len]).unwrap();
    let code = CompiledCode {
        bytes,
        hot_len,
        fn_id: 1,
        arch: TargetArch::X86_64,
        num_root_slots: 0,
        deopt_stubs: 0,
    };
    let e = vm
        .jit_engine_state
        .as_deref_mut()
        .unwrap()
        .downcast_mut()
        .unwrap();
    let first = publish(e, &mut vm.heap, 0, code, layout, false).unwrap();
    vm.modules[0].jit_fns[1] = Some(first);
    // Fill the current mapping without letting the test allocate a second one.
    while e.publish_code(&[0xc3]).is_some() {}
    let live = e.live_bytes;
    let charged = vm.heap.charged_bytes();
    for _ in 0..4 {
        assert_eq!(native(&mut vm, first, 9), 0);
        assert_eq!(vm.modules[0].jit_fns[1].unwrap() as usize, first as usize);
        assert_eq!(vm.heap.charged_bytes(), charged);
    }
    assert_eq!(native(&mut vm, first, 9), 0);
    let promoted = vm.modules[0].jit_fns[1].unwrap();
    assert_ne!(promoted as usize, first as usize);
    let added = engine(&mut vm).live_bytes - live;
    assert!(added > 0);
    assert_eq!(vm.heap.charged_bytes(), charged + added);
    // The promoted body reads the live slot, even after its layout is fixed.
    vm.modules[0].jit_fns[child] = Some(promoted);
    assert_eq!(native(&mut vm, promoted, 9), 1);
    assert_eq!(vm.heap.charged_bytes(), charged + added);
}

thread_local! {
    static SAVED: Cell<Option<IbexAotFn>> = const { Cell::new(None) };
    static FORWARDS: Cell<u32> = const { Cell::new(0) };
}
unsafe extern "C" fn saved_entry(state: *mut VmState, frame: *mut CallFrame, out: *mut u64) -> i32 {
    FORWARDS.set(FORWARDS.get() + 1);
    unsafe { SAVED.get().unwrap()(state, frame, out) }
}
fn via(vm: &mut Vm) -> (Value, u64) {
    let f = vm.get_global("via");
    let before = vm.fuel_spent();
    let result = vm.call_value(f, Value::UNDEFINED, &[]).unwrap();
    (result, vm.fuel_spent() - before)
}

#[test]
fn training_republication_resumes_stale_entries_at_pc_zero_with_exact_fuel() {
    for after_retirement in [false, true] {
        let mut vm = fixture();
        let reference = via(&mut vm);
        assert_eq!(reference.0, Value::from_f64(703.));
        let p = training_entry(&mut vm, false);
        vm.collect_minor().unwrap();
        SAVED.set(Some(p));
        FORWARDS.set(0);
        // Force an indirect caller to retain the old pointer while the live
        // table points to a different entry. No training call has yet occurred.
        let mut lifecycle = vm.jit_lifecycle_hook.take().unwrap();
        if after_retirement {
            vm.state.jit_depth = 1;
            lifecycle(&mut vm, true);
            let e = engine(&mut vm);
            assert_eq!(e.training.retired.len(), 1);
            assert!(!e.retired_slabs.is_empty());
            assert!(e.training.retired[0].recipe.borrow().is_none());
        }
        vm.modules[0].jit_fns[1] = Some(saved_entry);
        assert_eq!(via(&mut vm), reference);
        assert_eq!(FORWARDS.get(), 1);
        assert_eq!(vm.get_global("count"), Value::from_f64(2.));
        assert_eq!(
            vm.modules[0].jit_fns[1].unwrap() as usize,
            saved_entry as *const () as usize
        );
        if after_retirement {
            engine(&mut vm).training.retired[0]
                .counts
                .iter()
                .for_each(|c| assert_eq!(c.get(), 0));
            vm.state.jit_depth = 0;
            vm.roots.active_frames = 1;
            lifecycle(&mut vm, false);
            assert_eq!(engine(&mut vm).training.retired.len(), 1);
            vm.roots.active_frames = 0;
            lifecycle(&mut vm, false);
            assert!(engine(&mut vm).training.retired.is_empty());
            assert!(engine(&mut vm).retired_slabs.is_empty());
        } else {
            assert_eq!(counts(&mut vm), [0; 5]);
        }
        SAVED.set(None);
    }
}

#[test]
fn training_uses_the_live_vm_generation_and_active_module_before_counting() {
    let mut vm = fixture();
    training_entry(&mut vm, false);
    vm.state.vm_ptr = (&mut vm as *mut Vm).cast();
    let mut frame = unsafe { core::mem::zeroed::<CallFrame>() };
    frame.fn_id = 1;
    let ticket = &*engine(&mut vm).training.live[0] as *const Ticket;
    let body = unsafe { (*ticket).body.get() };
    let choose = |vm: &mut Vm, frame: &mut CallFrame| {
        // The VM and the ticket's owning engine live through this call.
        unsafe { select(&mut *vm.state, frame, ticket) as usize }
    };
    assert_eq!(choose(&mut vm, &mut frame), body);
    let stale = resume as *const () as usize;
    vm.shapes.shape_generation += 1;
    assert_eq!(choose(&mut vm, &mut frame), stale);
    vm.shapes.shape_generation -= 1;
    vm.state.cur_module_id += 1;
    assert_eq!(choose(&mut vm, &mut frame), stale);
    vm.state.cur_module_id -= 1;
    frame.fn_id += 1;
    assert_eq!(choose(&mut vm, &mut frame), stale);
    assert_eq!(engine(&mut vm).training.live[0].remaining.get(), 3);
}
