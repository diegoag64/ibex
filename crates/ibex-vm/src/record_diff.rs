//! @ref LLP 0004#enumerable-record-comparisons — use the bytecode proof without a native compiler.
use crate::abi::FuncExecMeta;
use ibex_bc::{
    Opcode,
    decode::{decode_all, distinct_inline_caches},
    liveness::{Inst, compute_liveness},
    record_diff::recognize,
};

const COMPARE_RECORDS: u8 = 56;

pub(crate) fn classify(f: &mut FuncExecMeta, code: &[u8], handlers: u16) {
    // Each of the two calls reads a global, a method and a field. Both
    // loops require another field. Run liveness only for a matching pair.
    let special = ibex_bc::FUNC_FLAG_ASYNC
        | ibex_bc::FUNC_FLAG_GENERATOR
        | ibex_bc::FUNC_FLAG_CLASS_CTOR
        | ibex_bc::FUNC_FLAG_NEEDS_ARGC;
    if f.flags & special != 0
        || handlers != 0
        || f.pad0 != 0
        || f.aot_fn.is_some()
        || f.num_ics < 8
        || !(80..=512).contains(&code.len())
        || !code.contains(&(Opcode::In as u8))
    {
        return;
    }
    if let Some((data, fused)) = layout(code, f.num_regs) {
        f.pad0 = COMPARE_RECORDS + fused;
        f.pad1 = u32::from_le_bytes(data);
    }
}

fn layout(code: &[u8], num_regs: u16) -> Option<([u8; 4], u8)> {
    use Opcode::{CallThis1, GetById8, GetGlobalById8};
    let instructions = decode_all(code).ok()?;
    // The interpreter reads the original operands of these compact calls.
    // Keep rest-array materialization on the original interpreter path.
    let call = [GetGlobalById8, GetById8, GetById8, CallThis1];
    let start = instructions
        .windows(8)
        .position(|w| w.iter().map(|d| d.opcode).eq(call.into_iter().chain(call)))?;
    if instructions
        .iter()
        .any(|d| d.opcode == Opcode::NewRestArray)
        || !distinct_inline_caches(code, &instructions)
    {
        return None;
    }
    let insts: Vec<_> = instructions
        .iter()
        .map(|d| Inst {
            pc: d.pc,
            len: d.len,
            op: d.op,
        })
        .collect();
    if !insts[..start]
        .iter()
        .any(|d| matches!(d.op,ibex_bc::DecodedOp::JStrictEq{target,..} if target==insts[start].pc))
    {
        return None;
    }
    let (live, _, _) = compute_liveness(&insts, &[], num_regs);
    let plan = recognize(&insts, num_regs, &live, start)?;
    let pc = insts[start].pc;
    let skip = match plan.skip {
        None => 0,
        Some(s) => u8::try_from(s.checked_add(1)?).ok()?,
    };
    // A caller can pass a different live argument even after a field read.
    // Require that both fields actually supply the arguments decoded in C.
    if plan.calls.iter().any(|c| c.source.field.is_none()) {
        return None;
    }
    let data = [
        pc.try_into().ok()?,
        (plan.exit - pc).try_into().ok()?,
        plan.counter,
        skip,
    ];
    Some((data, plan.fused))
}

#[test]
fn record_scan_checks_fields_builtins_and_fuel() {
    use crate::{RunOutcome, Vm, VmConfig};
    let src = r#"
        function count(a, b) {
            let n = 0;
            if (a.tag !== b.tag) return -1;
            const x = Object.keys(a.data), y = Object.keys(b.data);
            for (let i=0; i<y.length; ++i) {
                const k = y[i];
                if (k !== 'omit' && a.data[k] !== b.data[k]) ++n;
            }
            for (let j=0; j<x.length; ++j) {
                const k = x[j];
                if (k !== 'omit' && !(k in b.data)) ++n;
            }
            return n;
        }
        let a = {tag:0,data:{x:1,omit:0,z:'test'}};
        let b = {tag:0,data:{x:2,omit:1,z:'test'}};
        for (let i=0; i<28; ++i) if(count(a,b)!==1) throw 1;
        b.data.x = a.data.x;
        if(count(a,b)!==0) throw 2;
        a.data.z = NaN;
        if(count(a,a)!==1) throw 3;
        b.tag = 1;
        if(count(a,b)!==-1) throw 4;
        b.tag = 0;
        delete b.data.z;
        if(count(a,b)!==1) throw 5;
        let reads = 0;
        let c = {tag:0, get data(){++reads; return a.data}};
        if(count(c,a)!==1 || reads!==3) throw 6;
        const keys = Object.keys;
        Object.keys = function(x){++reads; return keys(x)};
        if(count(a,a)!==1 || reads!==5) throw 7;
        Object.keys = keys;
        let d = {tag:0,data:{get x(){++reads;throw 9},omit:0,z:"test"}};
        try { count(d,a); throw 8; } catch (e) { if(e!==9) throw e; }
        if (count(a,a)!==1) throw 10;
        globalThis.answer=reads;
    "#;
    let code = ibex_compile::compile_source(
        src,
        &ibex_compile::CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let run = |enabled: bool, step: u64, stress: bool| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: step,
            ..Default::default()
        })
        .unwrap();
        vm.load_module(code.clone()).unwrap();
        vm.verify_all_modules().unwrap();
        let f = vm.modules[0]
            .funcs
            .iter_mut()
            .find(|f| (COMPARE_RECORDS..=COMPARE_RECORDS + 2).contains(&f.pad0))
            .expect("paired scans");
        if !enabled {
            f.pad0 = 0;
        }
        vm.heap.gc_stress = stress;
        vm.state.gc_stress = u32::from(stress);
        let mut paused = Vec::new();
        let mut result = vm.run_loaded_module_stepped().unwrap();
        while matches!(result, RunOutcome::OutOfFuel) {
            paused.push(vm.fuel_spent());
            assert!(paused.len() < 5000);
            result = vm.resume_with_fuel(step).unwrap();
        }
        assert!(matches!(result, RunOutcome::Completed(_)));
        paused.push(vm.fuel_spent());
        assert_eq!(vm.get_global("answer").as_f64(), Some(6.0));
        paused
    };
    for step in [1, 2, 4, 5, 7, 23, u64::MAX] {
        assert_eq!(
            run(true, step, false),
            run(false, step, false),
            "step {step}"
        );
    }
    assert_eq!(run(true, u64::MAX, true), run(false, u64::MAX, true));
}
