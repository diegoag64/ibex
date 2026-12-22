use super::*;
use ibex_bc::Opcode;

#[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn receiver_field_tests_preserve_coercion_getters_and_fuel() {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, Vm, VmConfig};

    let src = r#"
            var modes = { active: +0 }, reads = 0, converts = 0;
            function active() { return this.mode == modes.active; }
            function select() { return this.mode != modes.active ? this.x : this.y; }
            function size() { return this.list.length; }
            var box = {
                x:2, y:3, mode:-0, list:[5,6],
                active:active, select:select, size:size
            };
            for (var i = 0; i < 40; ++i) {
                if (!box.active() || box.select() !== box.y || box.size() !== 2) throw 1;
            }
            box.mode = NaN;
            if (box.active() || box.select() !== box.x) throw 2;
            box.mode = { valueOf(){ ++converts; return 0; } };
            if (!box.active() || box.select() !== box.y || converts !== 2) throw 3;
            Object.defineProperty(modes, "active", {get(){ ++reads; return "1"; }});
            box.mode = 1;
            if (!box.active() || box.select() !== box.y || reads !== 2) throw 4;
            box.list = { get length(){ ++reads; return 99; } };
            if (box.size() !== 99 || reads !== 3) throw 5;
        "#;
    let code = compile_source(
        src,
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    for step in [1, 7, u64::MAX] {
        let run = |jit, stress| {
            let mut vm = Vm::new(VmConfig {
                fuel_budget: step,
                lockdown: false,
                ..Default::default()
            })
            .unwrap();
            vm.heap.gc_stress = stress;
            vm.state.gc_stress = u32::from(stress);
            if jit {
                crate::driver_jit::install_runtime_jit(&mut vm, Default::default(), 4);
            }
            let mut outcome = vm.run_module_stepped(code.clone()).unwrap();
            let mut ticks = Vec::new();
            while matches!(outcome, RunOutcome::OutOfFuel) {
                assert!(ticks.len() < 500);
                ticks.push(vm.fuel_spent());
                outcome = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(outcome, RunOutcome::Completed(_)));
            if jit && !stress && step == u64::MAX {
                for id in 1..=3 {
                    assert!(
                        vm.modules[0].jit_fns[id].is_some(),
                        "uncompiled reader {id}"
                    );
                }
            }
            ticks.push(vm.fuel_spent());
            ticks
        };
        for stress in [false, true] {
            assert_eq!(run(true, stress), run(false, stress));
        }
    }
}

#[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn guarded_updates_replay_comparisons_and_method_lookups_separately() {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    let src = r#"
            "use strict";
            function advance(box) {
                let v = box.value;
                if (box.mode EQ box.target) {
                    box.value = v.next;
                    box.mode = box.nextMode;
                }
                return box.sink.take(v);
            }
            function Sink() {}
            let calls = 0, getters = 0, conversions = 0;
            Sink.prototype.take = function(v) { ++calls; return v.x; };
            const first = {next:null, x:1}, second = {next:first, x:2};
            first.next = second;
            const box = {value:first, mode:1, target:TARGET, nextMode:1, sink:new Sink()};
            for (let i=0; i<40; i++) advance(box);
            Object.defineProperty(Sink.prototype, "take", {
                get() { ++getters; return function(v){ ++calls; return v.x+10; }; }
            });
            if (advance(box) !== 11 || box.value !== second) throw 1;
            box.mode = {valueOf(){ ++conversions; return 1; }};
            if (advance(box) !== 12 || box.value !== first) throw 2;
            if (getters !== 2 || calls !== 42 || conversions !== 1) throw 3;
        "#;
    for (eq, target) in [("==", "1"), ("!=", "2")] {
        let code = compile_source(
            &src.replace("EQ", eq).replace("TARGET", target),
            &CompileOptions::default(),
        )
        .unwrap();
        for step in [u64::MAX, 7] {
            let run = |jit| {
                let mut vm = Vm::new(VmConfig {
                    fuel_budget: step,
                    lockdown: false,
                    ..VmConfig::default()
                })
                .unwrap();
                if jit {
                    crate::driver_jit::install_runtime_jit(
                        &mut vm,
                        crate::CompileConfig::default(),
                        4,
                    );
                }
                let mut result = vm.run_module_stepped(code.clone()).unwrap();
                let mut ticks = Vec::new();
                while matches!(result, RunOutcome::OutOfFuel) {
                    assert!(ticks.len() < 128);
                    ticks.push(vm.fuel_spent());
                    result = vm.resume_with_fuel(step).unwrap();
                }
                assert!(matches!(result, RunOutcome::Completed(_)));
                if jit && step == u64::MAX {
                    assert!(vm.modules[0].jit_fns[1].is_some());
                }
                ticks.push(vm.fuel_spent());
                ticks
            };
            assert_eq!(run(true), run(false));
        }
    }
}

#[test]
fn only_a_single_forward_edge_can_supply_block_inputs() {
    use crate::hir::{HirOp, ValueType};

    // Both iterator arms can target the same block with different r2 values.
    let code = [
        Opcode::IterNext8 as u8,
        2,
        0,
        1,
        5,
        Opcode::JTrue8 as u8,
        2,
        6,
        Opcode::Jmp8 as u8,
        0,
        Opcode::RetUndef as u8,
        Opcode::Ret as u8,
        2,
    ];
    let blocks: Vec<_> = ibex_bc::decode::decode_all(&code)
        .unwrap()
        .into_iter()
        .map(|di| vec![di])
        .collect();
    let leaders = BTreeMap::from_iter(
        blocks
            .iter()
            .enumerate()
            .map(|(i, b)| (b[0].pc, BlockId(i as u32))),
    );
    let (_, _, preds, _) = compute_bc_block_liveness(&blocks, &leaders, 3, &[]);
    assert_eq!(preds, [None, None, None, None, Some(BlockId(1))]);
    let handler = ibex_bc::format::ExceptionHandler {
        try_start: 0,
        try_end: 5,
        handler_pc: 11,
        exc_reg: 2,
        pad: 0,
    };
    let (_, _, preds, _) = compute_bc_block_liveness(&blocks, &leaders, 3, &[handler]);
    assert_eq!(preds[4], None);

    let mut hir = HirFunction::new(0, 3, 0);
    let entry = hir.new_block(0);
    let left = hir.new_block(5);
    let right = hir.new_block(8);
    let cold = hir.new_block(11);
    let a = hir.emit(entry, 0, ValueType::ANY_TAGGED, HirOp::EntryReg(0));
    let b = hir.emit(entry, 0, ValueType::ANY_TAGGED, HirOp::EntryReg(1));
    hir.blocks[0].term = Terminator::Branch {
        cond: hir.emit(entry, 0, ValueType::UNBOXED_BOOL, HirOp::ToTruthy(a)),
        then_bb: left,
        then_args: vec![a],
        then_backedge: false,
        else_bb: right,
        else_args: vec![b],
        else_backedge: false,
    };
    let mut regs = [a; 3];
    for (target, val) in [(left, a), (right, b)] {
        let mut live = vec![2];
        enter_block(&mut hir, target, Some(entry), &mut live, &mut regs);
        assert!(live.is_empty());
        assert_eq!(regs[2], val);
        hir.blocks[target.0 as usize].term = Terminator::Return(val);
    }
    // The expected edge was replaced by a cold side exit during lowering.
    let mut live = vec![2];
    enter_block(&mut hir, cold, Some(left), &mut live, &mut regs);
    assert_eq!(live, [2]);
    assert_eq!(hir.blocks[3].params, [regs[2]]);
    hir.blocks[3].term = Terminator::Return(regs[2]);
    hir.recompute_preds();
    crate::check::check_hir(&hir).unwrap();
}

#[cfg(all(feature = "jit", target_arch = "x86_64", unix))]
#[test]
fn cold_scanner_resumes_before_effects_and_reaches_shared_tails() {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, Vm, VmConfig};

    let mut src = String::from(
        r#"
            let reads = 0;
            function scan(s, fields) {
                let total = 0;
                for (let i=0; i<s.length; ++i) {
                    const c = s.charCodeAt(i);
                    switch (c) {
                        case 97: total += c; break;
        "#,
    );
    for n in 0..26 {
        src.push_str(&format!(
            "case {}: total += 2; total += fields.n{n}; break;\n",
            n + 98
        ));
    }
    src.push_str(
        r#"
                        default: total += 1;
                    }
                }
                return total;
            }
            const fields = { get n0() { reads++; return 5; } };
            for (let i=0; i<32; ++i) if (scan("aZa",fields) !== 195) throw i;
            if (scan("aba",fields) !== 201 || reads !== 1) throw reads;
        "#,
    );
    // A scanner gets one extra observation window in adaptive mode.
    // Count the final call with the getter as well.
    for (calls, remaining) in [(32, 95), (127, u16::MAX)] {
        let code = compile_source(
            &src.replace("i<32", &format!("i<{calls}")),
            &CompileOptions::default(),
        )
        .unwrap();
        let mut vm = Vm::new(VmConfig::default()).unwrap();
        crate::driver_jit::install_adaptive_runtime_jit(&mut vm, CompileConfig::default());
        vm.run_module(code).unwrap();
        assert_eq!(vm.modules[0].jit_hotness[1], remaining);
        assert_eq!(vm.modules[0].jit_fns[1].is_some(), remaining == u16::MAX);
    }
    let bc = compile_source(&src, &CompileOptions::default()).unwrap();
    for step in [1, 7, u64::MAX] {
        let run = |jit, stress| {
            let mut vm = Vm::new(VmConfig {
                fuel_budget: step,
                ..Default::default()
            })
            .unwrap();
            vm.heap.gc_stress = stress;
            vm.state.gc_stress = u32::from(stress);
            if jit {
                install_runtime_jit(&mut vm, CompileConfig::default(), 4);
            }
            let mut result = vm.run_module_stepped(bc.clone()).unwrap();
            let mut ticks = Vec::new();
            while matches!(result, RunOutcome::OutOfFuel) {
                assert!(ticks.len() < 500);
                ticks.push(vm.fuel_spent());
                result = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(result, RunOutcome::Completed(_)));
            if jit && !stress && step == u64::MAX {
                let m = &vm.modules[0];
                assert!(m.jit_fns[1].is_some());
                let snap = crate::snapshot::FeedbackSnapshot::capture_live(&vm, 0, 1);
                let (hir, _) =
                    crate::build_and_opt_lir(&m.view(), 1, &snap, &Default::default()).unwrap();
                assert!(
                    hir.blocks
                        .iter()
                        .any(|b| matches!(b.term, Terminator::Deopt { .. }))
                );
            }
            ticks.push(vm.fuel_spent());
            ticks
        };
        for stress in [false, true] {
            assert_eq!(run(true, stress), run(false, stress));
        }
    }
}

#[test]
fn iterator_done_edge_preserves_the_previous_destination() {
    // Fallthrough returns r64. The done edge returns the previous value of r255.
    let code = [
        Opcode::IterNext8 as u8,
        255,
        0,
        128,
        7,
        Opcode::Ret as u8,
        64,
        Opcode::Ret as u8,
        255,
    ];
    let blocks: Vec<_> = ibex_bc::decode::decode_all(&code)
        .unwrap()
        .into_iter()
        .map(|di| vec![di])
        .collect();
    let leaders = BTreeMap::from([(0, BlockId(0)), (5, BlockId(1)), (7, BlockId(2))]);
    let (ins, outs, forward, _) = compute_bc_block_liveness(&blocks, &leaders, 256, &[]);
    assert_eq!(forward, [None, Some(BlockId(0)), Some(BlockId(0))]);
    let before = compute_block_inst_live_before(&blocks[0], outs[0], 256);
    assert_eq!(ins[0].iter().collect::<Vec<_>>(), [0, 64, 128, 255]);
    assert_eq!(before[0], ins[0]);
    assert_eq!(outs[0].iter().collect::<Vec<_>>(), [64, 255]);
}

#[cfg(feature = "jit")]
#[test]
fn arm_retries_depend_on_the_failed_instruction_and_iterator_support() {
    let code = [
        Opcode::GetById8 as u8, 2, 1, 0, 0,
        Opcode::Add as u8, 3, 1, 2,
        Opcode::Call2 as u8, 3, 0, 1, 2,
        Opcode::Call as u8, 3, 0, 6,
        Opcode::CallThis1 as u8, 3, 0, 1, 2,
        Opcode::AddN as u8, 3, 1, 2,
        Opcode::IterNext8 as u8, 2, 0, 1, 5,
        Opcode::Ret as u8, 3,
    ];
    let insts = ibex_bc::decode::decode_all(&code).unwrap();
    let ordinary = &insts[..6];
    assert!(!skip_arm_retry(ordinary, &[]));
    assert!(!skip_arm_retry(ordinary, &[0, 18, 23]));
    for pc in [5, 9, 14] {
        assert!(skip_arm_retry(ordinary, &[0, pc]));
        assert!(!skip_arm_retry(ordinary, &[pc + 1]));
        assert!(!skip_arm_retry(&insts, &[pc]));
    }
}

#[cfg(feature = "jit")]
#[test]
fn protected_calls_distinguish_state_updates_from_numeric_work() {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{Vm, VmConfig};

    let src = r#"
        let s = 0;
        function advance(f) {
            try { s = f(s); s = f(s); return s; }
            catch (e) { return e; }
        }
        function once(f) {
            try { s = f(s); return f(s); }
            catch (e) { return e; }
        }
        function mix(f, x) {
            try {
                s = f(s); s = f(s);
                return (x << 1) ^ (x >>> 3) ^ (x << 7) ^ (x >>> 11);
            } catch (e) { return e; }
        }
    "#;
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.run_module(compile_source(src, &CompileOptions::default()).unwrap())
        .unwrap();
    let view = vm.modules[0].view();
    for (id, reject) in [(1, true), (2, false), (3, false)] {
        let meta = view.function_meta(id).unwrap();
        assert_ne!(meta.exc_count, 0);
        let code = ibex_bc::decode::decode_all(view.function_code(&meta).unwrap()).unwrap();
        assert!(!call_heavy(&code, CallProbe::Entry));
        assert_eq!(call_heavy(&code, CallProbe::ProtectedEntry), reject, "{id}");
    }
}
