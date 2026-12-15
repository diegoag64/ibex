//! Selective same-frame loop-header OSR compiler (`osr.rs`, `LLP 0032.003` §2.3).
//!
//! Compiles a hot loop inside a 1-call / cold-entry function (`meta.exc_count == 0`,
//! `meta.code_len <= 4096`) starting directly at `osr_pc`:
//! 1. Builds the function's SSA HIR normally (`build_hir`) with `skip_profitability = true`,
//! 2. Locates the block `osr_bb` with `blocks[osr_bb].bc_pc == osr_pc` (verifying it is a genuine
//!    loop header with at least one backedge predecessor),
//! 3. Replaces `bb0` with a synthetic OSR entry block (`hir.entry_bc_pc = osr_pc`) that loads
//!    `EntryReg(r)` for every live-in bytecode register `r` in `hir.block_param_bc_regs[osr_bb]`
//!    and jumps directly to `osr_bb`!
//! 4. Prunes all blocks unreachable from `bb0` (every pre-loop block!) and runs the exact same
//!    SSA optimizer, verifier (`check_hir` / `check_lir`), LIR allocator, and x86-64 emitter!
//!
//! @ref LLP 0032.003#23-selective-same-frame-loop-header-osr-cratesibex-ssasrcosrrs-dispatch_fast_w26c-dispatchc — same-frame OSR compiler

use crate::arch::CompiledCode;
use crate::build::{BuildError, build_hir};
use crate::hir::{BlockId, HirFunction, HirOp, Terminator, ValId, ValueType};
use crate::lir::LirFunction;
use crate::snapshot::FeedbackSnapshot;
use crate::{CompileConfig, CompileError};
use ibex_bc::format::ModuleView;
use std::collections::VecDeque;

/// Maximum `.ibc` function size eligible for pilot selective OSR (`LLP 0032.003` §2.3.2).
/// Keep OSR strictly to compact/medium loops (`code_len <= 1024`, live loop HIR `<= 256` insts,
/// zero calls inside the OSR loop) so OSR compile time stays `< 0.3 ms` and never taxes 1-shot
/// startup on giant functions like `Delaunay.update` (`2,900 B` / `6.1 ms`)!
pub const MAX_OSR_CODE_BYTES: u32 = 1024;
const MAX_OSR_LIVE_INSTS: usize = 256;

/// Rewrite a freshly-built `HirFunction` so execution enters directly at loop header `osr_pc`
/// using live bytecode registers from `fp->regs[]`, pruning all unreachable pre-loop blocks.
///
/// Returns `Ok(())` if `osr_pc` is a valid loop header and every instruction in reachable blocks
/// uses only values defined in reachable blocks (verified strictly by `check_hir` afterwards!).
pub(crate) fn retarget_hir_for_osr(hir: &mut HirFunction, osr_pc: u32) -> Result<(), BuildError> {
    if hir.has_exc_handlers || osr_pc == 0 {
        return Err(BuildError::NotWorthCompiling);
    }
    let Some(osr_bi) = hir
        .blocks
        .iter()
        .enumerate()
        .skip(1)
        .find_map(|(bi, b)| (b.bc_pc == osr_pc).then_some(bi))
    else {
        return Err(BuildError::NotWorthCompiling);
    };
    // Verify `osr_bi` is a genuine loop header (targeted by at least one backedge).
    let osr_id = BlockId(osr_bi as u32);
    let is_loop_hdr = hir.blocks.iter().any(|b| match b.term {
        Terminator::Jump { target, is_backedge, .. } => target == osr_id && is_backedge,
        Terminator::Branch {
            then_bb,
            else_bb,
            then_backedge,
            else_backedge,
            ..
        } => (then_bb == osr_id && then_backedge) || (else_bb == osr_id && else_backedge),
        _ => false,
    });
    if !is_loop_hdr {
        return Err(BuildError::NotWorthCompiling);
    }
    let param_bc_regs = hir.block_param_bc_regs[osr_bi].clone();
    if param_bc_regs.len() != hir.blocks[osr_bi].params.len() {
        return Err(BuildError::NotWorthCompiling);
    }

    // BFS reachability from `osr_bi` to determine which blocks survive OSR entry.
    let n = hir.blocks.len();
    let mut reach = vec![false; n];
    reach[0] = true;
    reach[osr_bi] = true;
    let mut q = VecDeque::new();
    q.push_back(osr_bi);
    while let Some(bi) = q.pop_front() {
        let mut push_succ = |t: BlockId| {
            let ti = t.0 as usize;
            if !reach[ti] {
                reach[ti] = true;
                q.push_back(ti);
            }
        };
        match hir.blocks[bi].term {
            Terminator::Jump { target, .. } => push_succ(target),
            Terminator::Branch { then_bb, else_bb, .. } => {
                push_succ(then_bb);
                push_succ(else_bb);
            }
            Terminator::Return(_) | Terminator::Deopt { .. } => {}
        }
    }

    // Check which values defined in `bb0` or unreachable blocks are STILL referenced by reachable
    // blocks! Notice `build_hir` emits `entry_undef = ConstTagged(VAL_ETAG_UNDEFINED)` in `bb0` and
    // references it across all blocks (and may also reference `EntryReg(r)` directly if `r` was
    // invariant). Preserve `bb0`'s `ConstTagged` / `EntryReg` / `LoadThis` / `GetUpval` / `LoadCell`
    // defs ONLY when they are pure entry reads, OR reject OSR if any reachable block depends on a
    // pre-loop side-effecting/computed value (e.g. a non-block-param pre-loop temp)!
    let mut def_block = vec![usize::MAX; hir.val_to_inst.len()];
    for (bi, b) in hir.blocks.iter().enumerate() {
        for &p in &b.params {
            def_block[p.0 as usize] = bi;
        }
        for &iid in &b.insts {
            let inst = &hir.insts[iid.0 as usize];
            if !inst.dead {
                def_block[inst.val.0 as usize] = bi;
            }
        }
    }
    let mut needed_bb0_vals: Vec<ValId> = Vec::new();
    let mut check_use = |v: ValId| -> bool {
        let db = def_block[v.0 as usize];
        if db == usize::MAX || (reach[db] && db != 0) {
            return true;
        }
        if db == 0 {
            let op = &hir.inst(v).op;
            if matches!(
                op,
                HirOp::ConstTagged(_) | HirOp::EntryReg(_) | HirOp::LoadThis
            ) {
                if !needed_bb0_vals.contains(&v) {
                    needed_bb0_vals.push(v);
                }
                return true;
            }
        }
        false
    };
    for (bi, b) in hir.blocks.iter().enumerate() {
        if !reach[bi] || bi == 0 {
            continue;
        }
        for &iid in &b.insts {
            let inst = &hir.insts[iid.0 as usize];
            if inst.dead {
                continue;
            }
            let mut ok = true;
            inst.op.for_each_use(|u| {
                if !check_use(u) {
                    ok = false;
                }
            });
            if !ok {
                return Err(BuildError::NotWorthCompiling);
            }
            if let Some(did) = crate::rules::inst_deopt_id(&inst.op) {
                for &(_, v) in &hir.deopts[did as usize].reg_map {
                    if !check_use(v) {
                        return Err(BuildError::NotWorthCompiling);
                    }
                }
            }
        }
        let mut ok = true;
        match &b.term {
            Terminator::Return(v) => ok = check_use(*v),
            Terminator::Jump { args, .. } => {
                for &a in args {
                    if !check_use(a) {
                        ok = false;
                    }
                }
            }
            Terminator::Branch {
                cond,
                then_args,
                else_args,
                ..
            } => {
                if !check_use(*cond) {
                    ok = false;
                }
                for &a in then_args.iter().chain(else_args.iter()) {
                    if !check_use(a) {
                        ok = false;
                    }
                }
            }
            Terminator::Deopt { deopt } => {
                for &(_, v) in &hir.deopts[*deopt as usize].reg_map {
                    if !check_use(v) {
                        ok = false;
                    }
                }
            }
        }
        if !ok {
            return Err(BuildError::NotWorthCompiling);
        }
    }

    // Mark dead every instruction in unreachable blocks and every unused instruction in `bb0`.
    let kept_bb0_iids: Vec<crate::hir::InstId> = hir.blocks[0]
        .insts
        .iter()
        .copied()
        .filter(|&iid| {
            let v = hir.insts[iid.0 as usize].val;
            if needed_bb0_vals.contains(&v) {
                true
            } else {
                hir.insts[iid.0 as usize].dead = true;
                false
            }
        })
        .collect();
    hir.blocks[0].insts = kept_bb0_iids;
    hir.blocks[0].bc_pc = osr_pc;
    hir.entry_bc_pc = osr_pc;

    // Emit `EntryReg(r)` loads in `bb0` for every live-in parameter of `osr_bb` and jump to `osr_bb`!
    let mut osr_args = Vec::with_capacity(param_bc_regs.len());
    for &bc_r in &param_bc_regs {
        let ev = hir.emit(BlockId(0), osr_pc, ValueType::ANY_TAGGED, HirOp::EntryReg(bc_r));
        osr_args.push(ev);
    }
    hir.blocks[0].term = Terminator::Jump {
        target: osr_id,
        args: osr_args,
        is_backedge: false,
    };

    // Prune unreachable blocks cleanly (renumbering remaining blocks compactly!).
    let mut old_to_new: Vec<Option<BlockId>> = vec![None; n];
    let mut new_blocks = Vec::new();
    let mut new_param_regs = Vec::new();
    for bi in 0..n {
        if reach[bi] {
            let nid = BlockId(new_blocks.len() as u32);
            old_to_new[bi] = Some(nid);
            let mut blk = hir.blocks[bi].clone();
            blk.id = nid;
            for &p in &blk.params {
                let piid = hir.val_to_inst[p.0 as usize];
                if let HirOp::BlockParam { ref mut block, .. } = hir.insts[piid.0 as usize].op {
                    *block = nid;
                }
            }
            new_blocks.push(blk);
            new_param_regs.push(hir.block_param_bc_regs[bi].clone());
        } else {
            for &p in &hir.blocks[bi].params {
                let piid = hir.val_to_inst[p.0 as usize];
                hir.insts[piid.0 as usize].dead = true;
            }
            for &iid in &hir.blocks[bi].insts {
                hir.insts[iid.0 as usize].dead = true;
            }
        }
    }
    for blk in &mut new_blocks {
        match &mut blk.term {
            Terminator::Jump { target, .. } => {
                *target = old_to_new[target.0 as usize].expect("reachable jump target");
            }
            Terminator::Branch { then_bb, else_bb, .. } => {
                *then_bb = old_to_new[then_bb.0 as usize].expect("reachable then target");
                *else_bb = old_to_new[else_bb.0 as usize].expect("reachable else target");
            }
            Terminator::Return(_) | Terminator::Deopt { .. } => {}
        }
    }
    hir.blocks = new_blocks;
    hir.block_param_bc_regs = new_param_regs;
    hir.recompute_preds();
    Ok(())
}

/// Compile a selective same-frame OSR entry for `(fn_id, osr_pc)` on the HOST architecture.
#[cfg(feature = "jit")]
pub fn compile_osr_host_detailed(
    view: &ModuleView<'_>,
    fn_id: u32,
    osr_pc: u32,
    snap: &FeedbackSnapshot,
    mut cfg: CompileConfig,
) -> Result<(HirFunction, LirFunction, CompiledCode), CompileError> {
    let meta = view
        .function_meta(fn_id)
        .ok_or_else(|| CompileError::Build(BuildError::Decode(format!("missing fn#{fn_id}"))))?;
    if meta.exc_count > 0 || meta.code_len == 0 || meta.code_len > MAX_OSR_CODE_BYTES {
        return Err(CompileError::Build(BuildError::NotWorthCompiling));
    }
    cfg.build.skip_profitability = true;
    let mut hir = build_hir(view, fn_id, snap, &cfg.build).map_err(CompileError::Build)?;
    retarget_hir_for_osr(&mut hir, osr_pc).map_err(CompileError::Build)?;
    if cfg.verify_always {
        crate::check::check_hir(&hir).map_err(CompileError::Verify)?;
    }
    // @ref LLP 0032.003#2.3 — the producer and its capture must both survive
    // OSR pruning. Entry registers here are arbitrary locals, not arguments.
    if cfg.optimize && std::env::var("IBEX_SSA_NO_OPT").as_deref() != Ok("1")
        && hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::Call { .. }))
        && hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::AllocClosure1 { .. } | HirOp::AllocClosure { .. }))
    {
        crate::rules::run_rules(&mut hir);
        crate::build_inline::run_post_ssa_leaf_inlining(&mut hir, view, snap);
    }
    // Check OSR profitability on the pruned loop-only HIR: require compact live HIR AND at most 1
    // cold call/construct (e.g. cold `throw new Error(...)` path) so OSR compile latency stays
    // `< 0.3 ms` and strictly beats `dispatch.c`!
    let live_insts = hir.insts.iter().filter(|i| !i.dead).count();
    let call_count = hir
        .insts
        .iter()
        .filter(|i| {
            !i.dead
                && matches!(
                    i.op,
                    HirOp::Call { .. }
                        | HirOp::CallProp { .. }
                        | HirOp::Construct { .. }
                        | HirOp::CallBuiltinOp { .. }
                )
        })
        .count();
    if live_insts > MAX_OSR_LIVE_INSTS
        || call_count > 1
        || !crate::build_cfg::is_hir_worth_compiling(&hir, meta.code_len, hir.num_bc_regs as usize)
    {
        return Err(CompileError::Build(BuildError::NotWorthCompiling));
    }
    let lir = crate::optimize_and_lower_lir(&mut hir, view, snap, &cfg)?;
    #[cfg(target_arch = "x86_64")]
    let code = crate::arch::x86_64::emit_x86_64(&hir, &lir).map_err(CompileError::Codegen)?;
    #[cfg(target_arch = "aarch64")]
    let code = crate::arch::aarch64::emit_aarch64(&hir, &lir, cfg.host_jscvt())
        .map_err(CompileError::Codegen)?;
    Ok((hir, lir, code))
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn osr_samples_both_phases_of_a_call_loop() {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{Vm, VmConfig};

    // A one-tick phase shift used to make every refill land at callee PC 0.
    for prefix in ["", "one();"] {
        // Keep the frontend from folding away the call before the VM sees it.
        let src = format!(
            r#"
            const one = [() => 1][0];
            function sum() {{
                let s = 0;
                for (let i = 0; i < 80000; i++) s += one();
                return s;
            }}
            {prefix}
            if (sum() !== 80000 || sum() !== 80000) throw new Error("bad sum");
        "#
        );
        let bc = compile_source(&src, &CompileOptions::default()).unwrap();
        let mut interp = Vm::new(VmConfig {
            lockdown: false,
            ..VmConfig::default()
        })
        .unwrap();
        interp.run_module(bc.clone()).unwrap();
        assert!(interp.fuel_spent() >= 320_000);
        // First call enters through OSR. The second runs compiled from entry
        // and can hit a refill inside ChargeCallFuel instead of the backedge.
        for fuel_budget in [400_000, u64::MAX] {
            let mut vm = Vm::new(VmConfig {
                lockdown: false,
                fuel_budget,
                ..VmConfig::default()
            })
            .unwrap();
            crate::driver_jit::install_runtime_jit(&mut vm, CompileConfig::default(), 2);
            vm.run_module(bc.clone()).unwrap();
            let m = &vm.modules[0];
            assert!(
                m.jit_osr_fns
                    .iter()
                    .any(|(id, _, f)| f.is_some() && m.jit_fns[*id as usize].is_some())
            );
            assert_eq!(vm.fuel_spent(), interp.fuel_spent());
        }
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn conditional_osr_replays_the_original_accumulator_and_index() {
    // The string reaches a cached OSR entry before the first subtraction.
    // Replaying the wrong iteration changes the count even on the skipped arm.
    compare_osr_slices(
        r#"
        function sum(s, start) {
            let ticks = 0;
            for (let i = 0; i < 80001; i++) {
                if (i >= start && (i & 3) !== 1) s -= 0.125;
                ticks++;
            }
            return s + ticks;
        }
        print(sum(0.1, 1));
        print(sum(-3, 30011));
        print(sum("5.5", 65537));
        "#,
        3,
    );
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn scaled_integer_indices_do_not_wrap_into_a_typed_array() {
    // At the last read the scaled index exceeds i32, then i64 in the
    // second case. Truncation could turn either into an in-bounds key.
    for scale in ["2", "4294967296"] {
        let src = r#"
            function gather(values, keys) {
                let s = 0;
                for (let i = 0; i < keys.length; i++) {
                    s += values[keys[i] * SCALE + 1];
                }
                return s;
            }
            const values = new Uint8Array([3,5,7]);
            const keys = new Uint32Array(45000);
            keys[44999] = 2147483648;
            print(gather(values, keys));
        "#
        .replace("SCALE", scale);
        compare_osr_slices(&src, 1);
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn indexed_access_keeps_original_property_keys_and_fuel() {
    // Change the key after OSR so replay must retain both the accumulator
    // and the precise iteration. Use a fresh module after each guard miss.
    for (array, key) in [
        ("[3,5,7]", "1.5"),
        ("[3,5,null]", "4294967297"),
        ("[3,5,7]", "NaN"),
        ("new Uint8Array([3,5,7])", "1.5"),
        ("new Uint8Array([3,5,7])", "4294967297"),
    ] {
        let src = r#"
            function sum(a, bad) {
                let s = 0;
                for (let i = 0; i < 45000; i++) s += a[i < 32000 ? 1 : bad];
                return s;
            }
            const a = ARRAY;
            a[KEY] = 41;
            print(sum(a, KEY));
        "#.replace("ARRAY", array).replace("KEY", key);
        compare_osr_slices(&src, 1);
    }
    compare_osr_slices(
        r#"
        function sum(a, limit) {
            let s = 0;
            for (let i = 0; i < 45000; i++) s += a[i >= limit];
            return s;
        }
        const a = [3,5,7];
        a[true] = 31;
        a[false] = 19;
        print(sum(a, 32000));
        "#,
        1,
    );
    for key in ["1.5", "4294967297", "NaN", "-0"] {
        let src = r#"
            function write(a, k) {
                for (let i = 0; i < 45000; i++) a[k] = i;
            }
            const a = new Uint8Array([3,5,7]);
            write(a, KEY);
            print(a[0], a[1]);
        "#.replace("KEY", key);
        compare_osr_slices(&src, 1);
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn packed_overwrites_replay_the_store_with_its_original_key() {
    // At the last write the index may need a property, a larger backing
    // store or a hole. Replaying a previous iteration changes the fuel.
    for key in ["-0", "1.5", "NaN", "4294967297", "true", "-1", "3", "7"] {
        let src = r#"
            function write(a, bad) {
                for (let i = 0; i < 45000; i++) {
                    const k = i === 44999 ? bad : i & 1;
                    a[k] = (44999 - i) * -0.5;
                }
            }
            const a = [1,2,3];
            write(a, KEY);
            print(a.length, a[0], a[1], a[KEY], 1/a[KEY]);
        "#.replace("KEY", key);
        compare_osr_slices(&src, 1);
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn packed_overwrites_validate_writability_and_layout_after_warmup() {
    use crate::hir::HirOp;
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{Vm, VmConfig};

    let src = r#"
        function write(a, v) {
            for (let i = 0; i < 4; i++) a[i] = v * i;
        }
        function setIndices(a) {
            for (let i = 0; i < 4; i++) a[i] = i;
        }
        function convert(a) {
            let total = 0;
            for (let i = 0; i < 4; i++) {
                total += i;
                a[i] = i | 0;
            }
            return total;
        }
        const typed = new Float64Array(4);
        for (let j = 0; j < 80; j++) setIndices(typed);
        if (typed[0] !== 0 || typed[1] !== 1 || typed[2] !== 2 || typed[3] !== 3) throw 6;
        const b2 = [4,5,6,7];
        for (let j = 0; j < 80; j++) if (convert(b2) !== 6) throw 7;
        if (b2[0] !== 0 || b2[1] !== 1 || b2[2] !== 2 || b2[3] !== 3) throw 8;
        const a = [1,2,3,4];
        for (let j = 0; j < 80; j++) setIndices(a);
        if (a[0] !== 0 || a[1] !== 1 || a[2] !== 2 || a[3] !== 3) throw 5;
        for (let j = 0; j < 80; j++) write(a, -2);
        if (1/a[0] !== -Infinity || a[3] !== -6) throw 1;
        write(a, Infinity);
        if (a[0] === a[0] || a[3] !== Infinity) throw 2;
        Object.freeze(a);
        try { write(a, 2); } catch (e) {}
        if (a[0] === a[0] || a[3] !== Infinity) throw 3;
        let calls = 0;
        const b = [4,5,6,7];
        Object.defineProperty(b, "1", {set(v){calls += v;}});
        write(b, 5);
        if (calls !== 5 || b[3] !== 15) throw 4;
    "#;
    let bc = compile_source(src, &CompileOptions::default()).unwrap();
    let mut interpreter = Vm::new(VmConfig { lockdown: false, ..VmConfig::default() }).unwrap();
    interpreter.run_module(bc.clone()).unwrap();
    let mut vm = Vm::new(VmConfig { lockdown: false, ..VmConfig::default() }).unwrap();
    crate::driver_jit::install_runtime_jit(&mut vm, CompileConfig::default(), 8);
    vm.run_module(bc).unwrap();
    assert_eq!(interpreter.fuel_spent(), vm.fuel_spent());
    let mut snap = FeedbackSnapshot::default();
    snap.param_packed_arr_kinds.insert(0, 0);
    let view = vm.modules[0].view();
    let (hir, _) = crate::build_and_opt_lir(&view, 1, &snap, &CompileConfig::default()).unwrap();
    assert!(hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::StorePackedDoubleElem { .. })));
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn nested_loop_entry_miss_restores_invariant_captures() {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{Vm, VmConfig};
    let src = r#"
        let width = 4, calls = 0;
        function shrink(j) { if (j === 0) width = 2; }
        function change(a, b, start, rows) {
            for (let j = 0; j < rows; ++j) {
                for (let i = start; i <= width; ++i) a[i] = b[i] + i;
                shrink(j);
            }
        }
        const a = [1,2,3,4,5], b = [6,7,8,9,10];
        for (let j = 0; j < 40; ++j) change(a, b, 0, 2);
        width = { valueOf() { calls++; return 2; } };
        change(a, a, 0, 4);
        if (calls !== 4 || a[2] !== 18) throw 1;
    "#;
    let bc = compile_source(src, &CompileOptions::default()).unwrap();
    let mut interpreter = Vm::new(VmConfig { lockdown: false, ..VmConfig::default() }).unwrap();
    interpreter.run_module(bc.clone()).unwrap();
    let mut vm = Vm::new(VmConfig { lockdown: false, ..VmConfig::default() }).unwrap();
    crate::driver_jit::install_runtime_jit(&mut vm, CompileConfig::default(), 4);
    vm.run_module(bc).unwrap();
    assert_eq!(interpreter.fuel_spent(), vm.fuel_spent());
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn double_storage_keeps_aliases_and_replays_entry_and_late_misses() {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{Vm, VmConfig};
    let src = r#"
        function change(a, b, start, end) {
            for (let i = start; i <= end; ++i) a[i] = b[i] + 1.0;
        }
        const a = [1,2,3,4], b = [7,8,9,10];
        for (let r = 0; r < 80; ++r) change(a, b, 1, 3);
        change(a, a, 1, 3);
        if (a[0] !== 1 || a[1] !== 10 || a[3] !== 12) throw 1;
        const c = [0,0];
        change(c, b, 0, 3);
        if (c.length !== 4 || c[1] !== 9 || c[3] !== 11) throw 2;
        Object.freeze(a);
        change(a, b, 2, 1);
        try { change(a, b, 0, 3); } catch (e) {}
        if (a[0] !== 1 || a[1] !== 10 || a[3] !== 12) throw 3;
    "#;
    let bc = compile_source(src, &CompileOptions::default()).unwrap();
    let mut interpreter = Vm::new(VmConfig { lockdown: false, ..VmConfig::default() }).unwrap();
    interpreter.run_module(bc.clone()).unwrap();
    let mut vm = Vm::new(VmConfig { lockdown: false, ..VmConfig::default() }).unwrap();
    crate::driver_jit::install_runtime_jit(&mut vm, CompileConfig::default(), 8);
    vm.run_module(bc).unwrap();
    assert_eq!(interpreter.fuel_spent(), vm.fuel_spent());
    let mut snap = FeedbackSnapshot::default();
    snap.param_packed_arr_kinds.extend([(0, 0), (1, 0)]);
    let view = vm.modules[0].view();
    let (hir, _) = crate::build_and_opt_lir(&view, 1, &snap, &CompileConfig::default()).unwrap();
    for write in [false, true] {
        assert!(hir.insts.iter().any(|i| !i.dead && matches!(i.op,
            HirOp::GuardDoubleStorage { writable, .. } if writable == write
        )));
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn osr_byte_sum_matches_scalar_rounding_bounds_and_pauses() {
    // Exercise an unaligned starting index and a
    // different tail on each slice. The loop bound need not equal the view length.
    let src = r#"
        function sum(s, end) {
            const bytes = new Uint8Array(69999);
            bytes.fill(255);
            bytes[18201] = 9;
            bytes[48011] = 77;
            for (let i = 3; i < end; i++) s += bytes[i];
            return s;
        }
        print(sum(-123, 69999));
        print(sum(0.1, 69999));
        print(sum(9007199254740992, 69999));
        print(sum(11, 33001));
    "#;
    compare_osr_slices(src, 4);
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn masked_reductions_preserve_rounding_and_partial_periods() {
    // A noncontiguous mask has the same mean for every full period.
    // Fractional inputs, unsafe sums and non-unit strides must stay scalar.
    let src = r#"
        function sum(s, i, limit) {
            for (; i < limit; ++i) s += i & 37;
            return s;
        }
        function stride(s) {
            for (let i = 3; i < 150001; i += 2) s += i & 37;
            return s;
        }
        print(sum(-83, 11, 79003));
        print(sum(0.1, 21, 79001));
        print(sum(9007199254740992, 1, 81000));
        print(sum(7, -3, 78001.5));
        print(sum(3, 0.25, 80001));
        print(stride(0));
    "#;
    compare_osr_slices(src, 6);
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn inlined_reductions_charge_every_skipped_call() {
    let src = r#"
        const pass = [x => x][0];
        const negative = [() => -3][0];
        function total() {
            let s = 31;
            for (let i = 5; i < 79997; ++i) s += pass(i & 9);
            return s;
        }
        function decrement() {
            let s = 5000;
            for (let i = 17; i < 80000; ++i) s += negative();
            return s;
        }
        print(total());
        print(decrement());
    "#;
    compare_osr_slices(src, 2);
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn indexed_field_reads_replay_getters_and_non_indices() {
    // At a hole, the property may be inherited. Replaying a completed
    // getter would change hits even if the numeric result stayed the same.
    compare_osr_slices(
        r#"
        const rows = new Array(70000).fill({x: 2, y: 3});
        function dot(row) { return row.x * row.y + row.x; }
        function sum() {
            let v = 0;
            for (let i = 0; i < rows.length; i++) v += dot(rows[i]);
            return v;
        }
        let hits = 0;
        delete rows[65537];
        Object.defineProperty(Array.prototype, 65537, {
            get() { hits++; return {x: 54, y: 6}; }, configurable: true
        });
        print(sum(), hits);
        delete Array.prototype[65537];
        Object.defineProperty(rows, 65537, {
            get() { hits++; return {x: 41, y: 8}; }
        });
        print(sum(), hits);
        "#,
        2,
    );
    // Use a fresh module so the first miss cannot retire the OSR entry
    // before each non-index case reaches compiled code.
    for index in ["1.5", "4294967297", "NaN", "-1"] {
        let src = r#"
            const rows = [{x: 7, y: 3}, {x: 13, y: 4}];
            rows[KEY] = {x: 22, y: 8};
            function dot(row) { return row.x * row.y + row.x; }
            function sum(x) {
                let v = 0;
                for (let i = 0; i < 45000; i++) v += dot(rows[x + 0]);
                return v;
            }
            print(sum(KEY));
        "#.replace("KEY", index);
        compare_osr_slices(&src, 1);
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn numeric_slot_reads_replay_when_a_field_changes_type() {
    // Keep the receiver's shape fixed. The last field can fail after two
    // successful numeric loads. Later calls also exercise boxed doubles.
    let src = r#"
        function dot(o) { return o.x * o.y + o.y * o.z + o.z * o.x; }
        function calc(list, n) {
            let sum = 0;
            for (let i = 0; i < n; i++) sum += dot(list[i & 1]);
            return sum;
        }
        const list = [{x: 7, y: 3, z: 11}, {x: 9, y: 4, z: 13}];
        print(calc(list, 100000));
        list[1].z = '10';
        print(calc(list, 91002));
        list[0].y = 5.75;
        list[1].z = 4.125;
        print(calc(list, 95004));
        list[0].x = {valueOf() { return 2; }};
        print(calc(list, 55555));
    "#;
    compare_osr_slices(src, 4);
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn bitwise_conversions_retain_low_bits_above_i64() {
    compare_osr_slices(
        r#"
        function visit(x) {
            let sum = 0;
            for (let i = 0; i < 40000; ++i) sum += (x + (i & 4095)) | 0;
            return sum;
        }
        print(visit(2 ** 63 + 2048), visit(-(2 ** 63) - 4096));
        print(visit(2 ** 83 + 2 ** 31), visit(2 ** 84));
        print(visit(2 ** 100), visit(NaN), visit(-Infinity));
        "#,
        3,
    );
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn numeric_closure_capture_keeps_negative_zero_and_non_small_integers() {
    compare_osr_slices(
        r#"
        let last;
        function visit(x) {
            let s = 0;
            for (let i = 0; i < 36000; ++i) {
                const y = x * 1;
                const current = () => y;
                if (current !== last) s += current();
                last = current;
            }
            return s;
        }
        print(visit(-0), 1 / last());
        print(visit(0.25), last());
        print(visit(268435456), last());
        print(visit(-268435456), last());
        print(visit(-268435457), last());
        "#,
        5,
    );
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn local_closures_keep_each_iterations_capture_and_call_tick() {
    compare_osr_slices(
        r#"
        let last;
        function visit(n) {
            let s = 0;
            for (let i = 0; i < n; ++i) {
                const current = () => i & 7;
                if (current !== last) s += current();
                last = current;
            }
            return s;
        }
        print(visit(60003), last());
        const saved = last;
        print(visit(55991), last(), saved(), saved === last);
        "#,
        2,
    );
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn fresh_objects_become_observable_after_a_cell_store() {
    compare_osr_slices(
        r#"
        let last;
        function visit(n) {
            let s = 0;
            for (let i = 0; i < n; ++i) {
                const current = {i};
                if (current !== last) s++;
                last = current;
                if (last === current) s++;
            }
            return s;
        }
        print(visit(82001), last.i);
        print(visit(45000), last.i);
        "#,
        2,
    );
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn concatenation_length_preserves_utf16_and_coercion_order() {
    compare_osr_slices(
        r#"
        let hits = 0;
        const words = ['ab', '🤔', '', 'c'];
        function total(p, n) {
            let s = 0;
            for (let i = 0; i < n; ++i) s += (p[i & 3] + p[(i+1) & 3]).length - 3;
            return s;
        }
        print(total(words, 60001));
        words[2] = {valueOf() { ++hits; return 'def'; }};
        print(total(words, 51000), hits);
        Object.defineProperty(words, 1, {
            get() { ++hits; return '😀'; }
        });
        print(total(words, 45000), hits);
        "#,
        3,
    );
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn short_string_copies_cover_each_payload_boundary() {
    compare_osr_slices(
        r#"
        function join(parts, n) {
            let result = '';
            for (let i = 0; i < n; ++i) {
                const left = parts[i & 31];
                const right = parts[(i >> 5) & 31];
                result = left + right;
            }
            return result;
        }
        const parts = [];
        for (let i = 0; i < 32; ++i) parts.push("aßcdefghijklmnopqrstuvwxyz012345".slice(0, i+1));
        print(join(parts, 50000));
        for (let i = 0; i < 1024; ++i) print(join(parts, i+1));
        "#,
        1025,
    );
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn joined_strings_replay_coercions_and_keep_the_separator() {
    let join = r#"
        function join(left, right, n) {
            let result = "";
            for (let i = 0; i < n; ++i) result = left + "/" + right;
            return result;
        }
    "#;
    let strings = r#"
        print(join("left", "right", 52000));
        print(join("abcdefgh", "12345678901234567890123", 80));
        print(join("abcdefgh", "123456789012345678901234", 80));
        print(join("", "b", 80), join("a", "", 80));
        print(join("😊", "ß", 80));
    "#;
    compare_osr_slices(&[join, strings].concat(), 5);
    // Let the loop compile before switching both operands to objects.
    let objects = r#"
        function visit(left, right, n) {
            let result = "";
            for (let i = 0; i < n; ++i) {
                const a = left[i >> 16];
                const b = right[i >> 16];
                result = a + "/" + b;
            }
            return result;
        }
        let count = 0;
        const x = {valueOf() { if (count++ % 2 !== 0) throw 1; return 7; }};
        const y = {valueOf() { if (count++ % 2 !== 1) throw 2; return "done"; }};
        print(visit(["left", x], ["right", y], 65543), count);
    "#;
    compare_osr_slices(objects, 1);
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn numeric_literal_stores_preserve_signed_zero_and_integer_boundaries() {
    compare_osr_slices(
        r#"
        function collect(n) {
            let sum = 0;
            let last;
            for (let i = 0; i < n; ++i) {
                const x = (i & 1) * -1;
                const o = { a: x, b: i + 268400000, c: i + 0.125 };
                const p = [x, 7, 0, i - 268435460];
                sum += o.b + o.c + p[3];
                last = [o, p];
            }
            print(sum, 1 / last[0].a, 1 / last[1][0], last[0].b, last[0].c, last[1][3]);
        }
        collect(71001);
        collect(61000);
        "#,
        2,
    );
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn branch_compares_before_converting_its_edge_arguments() {
    // Converting digit for the join can reuse the comparison's zero register.
    compare_osr_slices(
        r#"
        function sumDigits(n, width, left) {
            let total = 0;
            while (n >= 0) {
                let digit;
                if (left < width) {
                    digit = 0;
                    --n;
                } else {
                    left -= width;
                    digit = (n >> left) & 15;
                    if (left <= 0) {
                        left += 16;
                        --n;
                    }
                }
                total += digit;
            }
            print(total);
        }
        sumDigits(10001, 4, 16);
        "#,
        1,
    );
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
fn compare_osr_slices(src: &str, lines: usize) {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    use std::sync::{Arc, Mutex};

    let bc = compile_source(src, &CompileOptions::default()).unwrap();
    let run = |jit, step| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: step,
            ..VmConfig::default()
        })
        .unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let output = log.clone();
        vm.print_sink = Some(Box::new(move |s| output.lock().unwrap().push(s.to_owned())));
        // A type miss retires the entry. Record successful compilation
        // before running it so the replay test also exercises compiled code.
        let compiled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        if jit {
            crate::driver_jit::install_runtime_jit(&mut vm, CompileConfig::default(), 32);
            let mut compile = vm.jit_osr_hook.take().unwrap();
            let seen = compiled.clone();
            vm.jit_osr_hook = Some(Box::new(move |vm, module, func, pc| {
                let entry = compile(vm, module, func, pc);
                if entry.is_some() {
                    seen.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                entry
            }));
        }
        let mut out = vm.run_module_stepped(bc.clone()).unwrap();
        let mut fuel = vec![];
        while matches!(out, RunOutcome::OutOfFuel) {
            assert!(fuel.len() < 32);
            fuel.push(vm.fuel_spent());
            out = vm.resume_with_fuel(step).unwrap();
        }
        fuel.push(vm.fuel_spent());
        if jit {
            assert!(compiled.load(std::sync::atomic::Ordering::Relaxed));
        }
        (log.lock().unwrap().clone(), fuel)
    };
    for step in [u64::MAX, 32779] {
        let expected = run(false, step);
        assert_eq!(expected.0.len(), lines);
        assert_eq!(run(true, step), expected);
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn packed_array_loop_sample_reduces_only_adaptive_entry_delay() {
    use crate::driver_jit::{install_adaptive_runtime_jit, install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{Vm, VmConfig};
    use ibex_value::Value;
    let mut src = String::new();
    for i in 0..8 {
        src.push_str(&format!("function c{i}() {{}}"));
        src.push_str(&format!("c{i}();").repeat(32));
    }
    src.push_str(
        "function scan(a) {
             let n = 0;
             for (let i = 0; i < 80000; i++) n += a[i & 3];
             return n;
         }
         function plain() {
             let n = 0;
             for (let i = 0; i < 80000; i++) n += i & 3;
             return n;
         }
         globalThis.sum = scan([0.5,1.5,2.5,3.5]) + plain();",
    );
    for adaptive in [false, true] {
        let mut vm = Vm::new(VmConfig { lockdown: false, ..VmConfig::default() }).unwrap();
        if adaptive {
            install_adaptive_runtime_jit(&mut vm, CompileConfig::default());
        } else {
            install_runtime_jit(&mut vm, CompileConfig::default(), 512);
        }
        vm.run_module(compile_source(&src, &CompileOptions::default()).unwrap())
            .unwrap();
        assert_eq!(vm.get_global("sum"), Value::from_f64(280000.0));
        let m = &vm.modules[0];
        for (name, wait) in [("scan", if adaptive { 32 } else { 511 }), ("plain", 511)] {
            let id = m.func_metas.iter()
                .position(|meta| m.view().string_to_rust(meta.name_str).as_deref() == Some(name))
                .unwrap();
            assert!(m.jit_osr_fns.iter()
                .any(|&(fid, _, entry)| fid as usize == id && entry.is_some()));
            assert_eq!(m.jit_hotness[id], wait);
        }
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn jumps_to_pc_zero_keep_loop_carried_arguments() {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    use std::sync::{Arc, Mutex};

    let src = r#"
        function walk(dst, obj, t) {
            while (true) {
                if (t < obj.n) {
                    if (!obj.link) break;
                    if (t < obj.link.n) return obj.n;
                    dst.link = obj;
                    dst = obj;
                    obj = obj.link;
                } else {
                    return obj.n;
                }
            }
            return -1;
        }
        var ans = 0;
        const a={n:5,link:null}, b={link:null,n:5};
        const one={n:1,link:null}, two={link:null,n:1};
        const da={n:6,link:null}, db={link:null,n:6};
        for(let i=0;i<60;i++){
            a.link=one;
            b.link=two;
            ans+=walk(da,a,2);
            ans+=walk(db,b,2);
        }
        print(ans, da.link === a, db.link === b);
    "#;
    let bc = compile_source(
        src,
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let run = |jit, step| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: step,
            ..VmConfig::default()
        })
        .unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let output = log.clone();
        vm.print_sink = Some(Box::new(move |s| output.lock().unwrap().push(s.to_owned())));
        if jit {
            crate::driver_jit::install_runtime_jit(&mut vm, CompileConfig::default(), 4);
        }
        let mut out = vm.run_module_stepped(bc.clone()).unwrap();
        let mut fuel = vec![];
        while matches!(out, RunOutcome::OutOfFuel) {
            assert!(fuel.len() < 500);
            fuel.push(vm.fuel_spent());
            out = vm.resume_with_fuel(step).unwrap();
        }
        assert!(matches!(out, RunOutcome::Completed(_)));
        fuel.push(vm.fuel_spent());
        if jit && step == 1000 {
            assert!(vm.modules[0].jit_fns[1].is_some());
        }
        (log.lock().unwrap().clone(), fuel)
    };
    for step in [1000, 7, 1] {
        let expected = run(false, step);
        assert_eq!(expected.0.len(), 1);
        assert_eq!(run(true, step), expected);
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn nested_constructors_preserve_the_first_unlimited_loop_sample() {
    use crate::driver_jit::install_runtime_jit;
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_value::Value;
    use ibex_vm::{RunOutcome, Vm, VmConfig};

    // Each constructor first enters through Rust. No individual scan
    // reaches the short poll, but the outer frame crosses it in the third.
    let src = r#"
        class First { constructor() { this.bias = 2; } }
        class Second { constructor() { this.bias = 3; } }
        class Third { constructor() { this.bias = 4; } }
        class Outer {
            constructor() {
                let n = this.scan(new First());
                n += this.scan(new Second());
                this.total = n + this.scan(new Third());
            }
            scan(child) {
                let sum = 0;
                for (let i = 0; i < 400; i++) sum += (i % 3) + child.bias;
                return sum;
            }
        }
        globalThis.answer = new Outer().total;
    "#;
    let bc = compile_source(src, &CompileOptions::default()).unwrap();
    let enabled = std::env::var_os("IBEX_JIT_NO_RESUME_SAMPLE").is_none();
    for budget in [16_384, u64::MAX] {
        let run = |jit| {
            let mut vm = Vm::new(VmConfig {
                lockdown: false,
                fuel_budget: budget,
                ..VmConfig::default()
            })
            .unwrap();
            if jit {
                install_runtime_jit(&mut vm, CompileConfig::default(), 32);
            }
            let out = vm.run_module_stepped(bc.clone()).unwrap();
            assert!(matches!(out, RunOutcome::Completed(_)));
            assert_eq!(vm.get_global("answer"), Value::from_f64(4797.0));
            let compiled = vm.modules[0].jit_osr_fns.iter().any(|e| e.2.is_some());
            assert_eq!(compiled, jit && enabled && budget == u64::MAX);
            vm.fuel_spent()
        };
        assert_eq!(run(true), run(false));
    }
}
