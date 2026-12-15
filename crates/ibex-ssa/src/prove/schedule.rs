//! @ref LLP 0032.001#2.1 — share dominators across passes that leave edges intact.
use super::{HirFunction, compute_dom_tree, run_gvn, run_licm};
use crate::{prove_loops, rules};

pub(crate) type Dominators = (Vec<Option<usize>>, Vec<Vec<usize>>);

pub(super) struct Passes {
    dom: Dominators,
    sweep: Cleanup,
}

pub(crate) fn enabled() -> bool {
    cfg!(feature = "jit") && std::env::var_os("IBEX_JIT_NO_SHARED_DOM").is_none()
}

pub(crate) struct Cleanup {
    reuse: bool,
    clean: bool,
}

impl Cleanup {
    pub(crate) fn new(reuse: bool) -> Self {
        Self {
            reuse,
            clean: false,
        }
    }

    pub(crate) fn reuse(&self) -> bool {
        self.reuse
    }

    pub(crate) fn run(&mut self, hir: &mut HirFunction, changed: bool) -> bool {
        if self.clean && !changed {
            return false;
        }
        let removed = crate::rules_phi::sweep(hir);
        self.clean = self.reuse && removed != crate::rules_phi::Sweep::Parameters;
        removed.changed()
    }
}

impl Passes {
    pub(super) fn new(hir: &mut HirFunction, reuse: bool) -> Self {
        hir.recompute_preds();
        Self {
            dom: compute_dom_tree(hir),
            sweep: Cleanup::new(reuse),
        }
    }

    pub(super) fn gvn(&mut self, hir: &mut HirFunction) {
        let changed = run_gvn(hir, &self.dom.1);
        self.sweep.run(hir, changed);
    }

    pub(super) fn prove(&mut self, hir: &mut HirFunction) {
        self.gvn(hir);
        let before = hir.insts.len();
        let moved = run_licm(hir, &self.dom.0);
        // Binding packed storage inserts a guard. Counted-loop narrowing
        // and typed-array promotion also append at least one definition.
        self.sweep.run(hir, moved || hir.insts.len() != before);
        let before = hir.insts.len();
        prove_loops::narrow_counted_i32_loops(hir, &self.dom.0);
        prove_loops::promote_gc_free_ta_loops(hir, &self.dom.0);
        self.sweep.run(hir, hir.insts.len() != before);
    }

    fn rules(&mut self, hir: &mut HirFunction) {
        if !self.sweep.reuse {
            rules::run_rules(hir);
            return;
        }
        let dom = hir
            .blocks
            .iter()
            .skip(1)
            .any(|b| !b.params.is_empty())
            .then_some(&self.dom);
        rules::run_with_dominators(hir, dom, &mut self.sweep);
    }
}

pub(crate) fn optimize(hir: &mut HirFunction, has_loop: bool) {
    let reuse = enabled();
    let mut passes = Passes::new(hir, reuse);
    if !has_loop {
        passes.gvn(hir);
        passes.rules(hir);
        return;
    }
    let compact = hir.insts.iter().filter(|i| !i.dead).count() <= 800;
    passes.prove(hir);
    passes.rules(hir);
    if compact {
        if !reuse {
            passes = Passes::new(hir, false);
        }
        passes.prove(hir);
        passes.rules(hir);
        if !reuse {
            passes = Passes::new(hir, false);
        }
        passes.gvn(hir);
        crate::sink::vectorize_u8_sum_loops(hir);
    }
}

#[test]
fn dropped_arguments_require_a_second_sweep_and_new_uses_invalidate_it() {
    use crate::hir::{DeoptState, HirOp, Terminator, ValueType};
    for reuse in [false, true] {
        let mut h = HirFunction::new(0, 3, 0);
        let entry = h.new_block(0);
        let join = h.new_block(10);
        let tag = ValueType::ANY_TAGGED;
        let x = h.emit(entry, 0, tag, HirOp::EntryReg(0));
        let y = h.emit(entry, 0, tag, HirOp::EntryReg(1));
        let cond = h.emit(entry, 0, ValueType::UNBOXED_BOOL, HirOp::ToTruthy(x));
        let a = h.emit(entry, 0, tag, HirOp::LoadCell(x));
        let b = h.emit(entry, 0, tag, HirOp::LoadCell(y));
        let used = h.emit(entry, 0, tag, HirOp::LoadThis);
        let dropped = h.add_block_param(join, tag);
        let snapshot = h.add_block_param(join, tag);
        h.block_param_bc_regs = vec![vec![], vec![0, 1]];
        h.blocks[0].term = Terminator::Branch {
            cond,
            then_bb: join,
            else_bb: join,
            then_args: vec![a, x],
            else_args: vec![b, y],
            then_backedge: false,
            else_backedge: false,
        };
        let deopt = h.add_deopt(DeoptState {
            bc_pc: 10,
            reg_map: vec![(1, snapshot)],
        });
        h.emit(
            join,
            10,
            ValueType::UNBOXED_F64,
            HirOp::GuardNum { val: y, deopt },
        );
        h.blocks[1].term = Terminator::Return(used);
        let mut passes = Passes::new(&mut h, reuse);
        passes.gvn(&mut h);
        assert!(h.inst(dropped).dead && !h.inst(snapshot).dead);
        assert!(!passes.sweep.clean && !h.inst(a).dead && !h.inst(b).dead);
        assert!(passes.sweep.run(&mut h, false));
        assert!(h.inst(a).dead && h.inst(b).dead && !h.inst(used).dead);
        assert_eq!(passes.sweep.clean, reuse);
        assert!(!passes.sweep.run(&mut h, false));
        h.blocks[1].term = Terminator::Return(x);
        assert!(passes.sweep.run(&mut h, true));
        assert!(h.inst(used).dead && !h.inst(snapshot).dead);
        passes.rules(&mut h);
        assert_eq!(h.blocks[1].params, [snapshot]);
        assert_eq!(h.block_param_bc_regs[1], [1]);
        crate::check::check_hir(&h).unwrap();
    }
}
