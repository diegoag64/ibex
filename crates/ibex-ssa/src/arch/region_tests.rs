//! Interpreter and JIT differential checks for same-frame loop regions.
use crate::{CompileConfig, driver_jit::install_runtime_jit};
use ibex_compile::{CompileOptions, compile_source};
use ibex_vm::{RunOutcome, Vm, VmConfig};
use std::sync::{Arc, Mutex};

pub(crate) fn compare(src: &str, retired: bool) {
    compare_at_threshold(src, retired, 2);
}

pub(crate) fn compare_at_threshold(src: &str, retired: bool, threshold: u16) {
    compare_refill(src, Some(retired), threshold, 0);
}

pub(crate) fn compare_refill(src: &str, retired: Option<bool>, threshold: u16, min_refill: u64) {
    compare_pauses(src, retired, threshold, min_refill, false);
}

// Under GC stress a constructor can exhaust its grant at a different
// point. Compare every pause against the interpreter in the same mode.
pub(super) fn compare_pauses(
    src: &str, retired: Option<bool>, threshold: u16, min_refill: u64, match_stress: bool,
) {
    let bc = compile_source(src, &CompileOptions::default()).unwrap();
    for step in [1, 7, 17, u64::MAX] {
        let run = |jit, stress| {
            let mut vm = Vm::new(VmConfig {
                lockdown: false,
                fuel_budget: step,
                ..VmConfig::default()
            })
            .unwrap();
            let lines = Arc::new(Mutex::new(Vec::new()));
            let log = lines.clone();
            vm.print_sink = Some(Box::new(move |s| log.lock().unwrap().push(s.to_owned())));
            if jit || match_stress {
                vm.heap.gc_stress = stress;
                vm.state.gc_stress = u32::from(stress);
            }
            if jit {
                install_runtime_jit(&mut vm, CompileConfig::default(), threshold);
            }
            let mut outcome = vm.run_module_stepped(bc.clone()).unwrap();
            let mut fuel = Vec::new();
            while matches!(outcome, RunOutcome::OutOfFuel) {
                assert_eq!(vm.state.jit_depth, 0);
                assert!(fuel.len() < 500);
                fuel.push(vm.fuel_spent());
                outcome = vm.resume_with_fuel(step.max(min_refill)).unwrap();
            }
            assert!(matches!(outcome, RunOutcome::Completed(_)));
            assert_eq!(vm.state.jit_depth, 0);
            fuel.push(vm.fuel_spent());
            if jit && step == u64::MAX && let Some(retired) = retired {
                let table = vm.modules[0].jit_loops.as_ref().expect("compiled scan");
                let entry = table.iter().find(|region| region.header != 0).unwrap();
                assert_eq!(entry.entry.is_none(), retired);
                if retired {
                    assert_eq!(entry.misses, 8);
                }
                vm.activate_module(u32::MAX);
                assert!(vm.state.jit_loops.is_null());
                vm.activate_module(0);
                assert!(!vm.state.jit_loops.is_null());
                let mut reset = vm.jit_lifecycle_hook.take().unwrap();
                reset(&mut vm, true);
                assert!(vm.state.jit_loops.is_null());
                assert!(vm.modules[0].jit_loops.is_none());
            }
            let output = lines.lock().unwrap().clone();
            assert!(!output.is_empty());
            (output, fuel)
        };
        let ordinary = run(false, false);
        for stress in [false, true] {
            let expected = if stress && match_stress {
                let stressed = run(false, true);
                assert_eq!(ordinary.0, stressed.0);
                assert_eq!(ordinary.1.last(), stressed.1.last());
                stressed
            } else {
                ordinary.clone()
            };
            assert_eq!(run(true, stress), expected, "step={step} stress={stress}");
        }
    }
}
