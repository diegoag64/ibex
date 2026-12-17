//! Exercise bytecode shapes independently of temporary allocation in the front end.
use crate::analyze::{DecodedOp, FuncAnalysis, Inst, RegSet, analyze_function};
use crate::typed_emit::{callee_only, global_def, preds};
use ibex_compile::{CompileOptions, compile_source};

fn flow(ops: &[DecodedOp]) -> FuncAnalysis {
    let code = compile_source(
        "function fixture(f,x){return f(x)}",
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let view = ibex_bc::verify_module_header(&code).unwrap();
    let mut fa = analyze_function(&view, 1).unwrap();
    fa.insts = ops
        .iter()
        .enumerate()
        .map(|(pc, &op)| Inst { pc, len: 1, op })
        .collect();
    fa.pc_to_idx = (0..ops.len()).map(|pc| (pc, pc)).collect();
    fa.label_pcs = ops.iter().filter_map(|op| op.jump_target()).collect();
    fa.live_after = vec![RegSet::EMPTY; ops.len()];
    fa
}

#[test]
fn first_call_cannot_inherit_the_next_iterations_global() {
    use DecodedOp::*;
    let fa = flow(&[
        Call0 { dst: 2, callee: 0 },
        GetGlobalById {
            dst: 0,
            atom: 1,
            ic: 0,
        },
        JTrue { cond: 1, target: 0 },
        Ret(2),
    ]);
    let edges = preds(&fa);
    assert_eq!(global_def(&fa, &edges, 0, 0), None);
    assert_eq!(global_def(&fa, &edges, 2, 0), Some(1));
}

#[test]
fn a_branch_can_return_the_callee_even_when_dead_after_call() {
    use DecodedOp::*;
    let fa = flow(&[
        GetGlobalById {
            dst: 1,
            atom: 1,
            ic: 0,
        },
        JFalse { cond: 0, target: 4 },
        Call0 { dst: 2, callee: 1 },
        Ret(2),
        Ret(1),
    ]);
    assert!(!callee_only(&fa, 0, 1));
}

#[test]
fn private_cell_created_in_loop_does_not_change_the_external_entry() {
    use DecodedOp::*;
    let fa = flow(&[
        NewCell { dst: 2, src: 0 },
        StoreCell { cell: 2, val: 1 },
        JTrue { cond: 1, target: 0 },
        Ret(0),
    ]);
    assert!(!crate::typed_cells::PrivateCells::new(&fa).is_cand(2));
}
