//! @ref LLP 0032.002#2.4 — recognize traversals that rebuild two linked records.
use super::{DecodedInst, DecodedOp, HirFunction};
use crate::hir::HirOp;

/// @ref LLP 0032.002#2.4 — a numeric factory calls a method on its result before returning it.
#[cfg(feature = "jit")]
pub(crate) fn finalized_record(m: &ibex_vm::vm::LoadedModule, id: u32, insts: &[DecodedInst]) -> bool {
    let Some(ic) = finalizer(insts) else { return false };
    m.jit_despec_pcs.get(id as usize).is_some_and(|pcs| pcs.is_empty())
        && m.ics_storage.get(id as usize).and_then(|pics| pics.get(ic as usize))
            .is_some_and(|pic| pic.entries[0].shape_id != 0)
        && std::env::var_os("IBEX_JIT_NO_FINALIZED_RECORDS").is_none()
}

#[cfg(feature = "jit")]
fn finalizer(insts: &[DecodedInst]) -> Option<u8> {
    use DecodedOp::*;
    let [prefix @ .., call, ret] = insts else { return None };
    let (CallProp0 { obj, dst, ic, .. }, Ret(result)) = (call.op, ret.op) else { return None };
    if insts.len() > 64 || result != obj || dst == obj {
        return None;
    }
    let start = prefix.iter().position(|i| matches!(i.op, Construct { dst, .. } if dst == obj))?;
    if prefix[..start].iter().any(|i| super::branch_target(&i.op).is_some()) {
        return None;
    }
    let mut computed = [false; 256];
    let mut writes = 0;
    for i in &prefix[start + 1..] {
        match i.op {
            PutById { obj: target, val, .. } if target == obj && computed[val as usize] => writes += 1,
            GetById { dst, .. } if dst != obj => computed[dst as usize] = false,
            Add { dst, .. } | Sub { dst, .. } | Mul { dst, .. } | Div { dst, .. } if dst != obj => {
                computed[dst as usize] = true;
            }
            _ => return None,
        }
    }
    (writes >= 2).then_some(ic)
}

pub(super) fn nested_pair(code: &[DecodedInst]) -> bool {
    code.len() <= 64 && code.windows(2).any(|p| {
        matches!(
            (p[0].op, p[1].op),
            (DecodedOp::Construct { dst, argc: 2, .. }, DecodedOp::Construct { base, argc: 2, .. })
                if base.checked_add(3) == Some(dst)
        )
    })
}

// An additional shared argument can carry traversal state. Identity here
// predicts the cost of the calls. Their arguments still use the normal ABI.
pub(super) fn field_calls(h: &HirFunction, result: &HirOp) -> bool {
    let HirOp::Construct { args, .. } = result else {
        return false;
    };
    let [a, b] = args.as_slice() else {
        return false;
    };
    let inputs = |v| match &h.inst(v).op {
        HirOp::Call { args, .. } => args.as_slice(),
        _ => &[],
    };
    let (left, right) = match (inputs(*a), inputs(*b)) {
        ([x], [y]) => (x, y),
        ([s, x], [t, y])
            if s == t
                && matches!(h.inst(*s).op, HirOp::EntryReg(_))
                && std::env::var_os("IBEX_JIT_NO_RECORD_CONTEXT").is_none() =>
        {
            (x, y)
        }
        _ => return false,
    };
    [left, right].into_iter().all(|v| {
        matches!(
            h.inst(*v).op,
            HirOp::LoadObjSlot { .. } | HirOp::GetById { .. }
        )
    })
}

// The first node can be hot while both reads on the second are still cold.
// Give the ordinary caches one more chance before selecting either path.
#[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
pub(crate) fn sample_more(code: &[DecodedInst], pics: &[ibex_vm::abi::Pic4]) -> bool {
    if !nested_pair(code)
        || std::env::var_os("IBEX_JIT_NO_RECORD_REBUILD").is_some()
        || std::env::var_os("IBEX_JIT_NO_RECORD_CONTEXT").is_some()
        || std::env::var_os("IBEX_JIT_NO_RECORD_WARMUP").is_some()
    {
        return false;
    }
    let reads = || {
        code.iter().filter_map(|d| {
            let DecodedOp::GetById { atom, ic, .. } = d.op else {
                return None;
            };
            let empty = pics
                .get(ic as usize)?
                .entries
                .iter()
                .all(|e| e.shape_id == 0);
            Some((atom, empty))
        })
    };
    reads()
        .filter(|&(key, cold)| cold && reads().any(|(k, empty)| k == key && !empty))
        .nth(1)
        .is_some()
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn shared_argument_survives_nested_construction_and_replay() {
    let src = r#"
        function Cell(head,tail) { this.head = head; this.tail = tail }
        function leaf(env,x) { ++env.calls; return env.offset+x }
        function copy(env,node) {
            if (!(node instanceof Cell)) return leaf(env,node);
            let pair = node.tail;
            return new Cell(node.head, pair === null ? null :
                new Cell(copy(env,pair.head),copy(env,pair.tail)));
        }
        let env={offset:10,calls:0}, t=new Cell(1,new Cell(2,3));
        for (let i=0;i<24;i++) {
            let v=copy(env,t);
            if (v===t || v.tail.head!==12 || v.tail.tail!==13) throw i;
        }
        let reads=0;
        Object.defineProperty(t.tail,"tail",{get(){
            if (++reads===2) throw 9;
            env.offset=20;
            return 3;
        }});
        let v=copy(env,t);
        if (v.tail.head!==12 || v.tail.tail!==23) throw 1;
        try { copy(env,t); throw 2 } catch(e) { if(e!==9) throw e }
        if (reads!==2 || env.calls!==51) throw 3;
    "#;
    check_traversal(src, 3, &["RECORD_REBUILD", "RECORD_CONTEXT"]);
}

// @ref LLP 0032.002#2.4 — both arms can rebuild a pair before the outer allocation.
#[cfg(all(test, feature = "jit", unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
#[test]
fn nested_record_calls_preserve_field_order_and_resume_once() {
    let src = r#"
        function Pair(head, tail) { this.head = head; this.tail = tail }
        var calls = 0;
        function lift(x) { ++calls; return x + 1 }
        function copy(p) {
            if (p === null) return null;
            let h = p.head;
            let a = h instanceof Pair ? new Pair(lift(h.head), lift(h.tail)) : h;
            let t = p.tail;
            return new Pair(a, t === null ? null : new Pair(lift(t.head), lift(t.tail)));
        }
        let a = new Pair(1,2), b = new Pair(3,4), p = new Pair(a,b);
        for (let i=0; i<20; ++i) {
            let q = copy(p);
            if (q===p || q.head===a || q.tail===b || q.head.tail!==3 || q.tail.head!==4) throw 1;
        }
        let reads = 0;
        Object.defineProperty(a, "tail", {get() {
            if (++reads===2) throw 77;
            b.head = 20;
            return 8;
        }});
        let q = copy(p);
        if (q.head.tail!==9 || q.tail.head!==21) throw 2;
        try { copy(p); throw 3 } catch (e) { if (e!==77) throw e }
        p.head = 5; p.tail = null;
        q = copy(p);
        if (q.head!==5 || q.tail!==null || reads!==2 || calls!==85 || copy(null)!==null) throw 4;
    "#;
    check_traversal(src, 3, &["RECORD_REBUILD", "NESTED_RECORD"]);
}

#[cfg(all(test, feature = "jit", unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
pub(crate) fn check_traversal(src: &str, id: usize, switches: &[&str]) {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    let bc = compile_source(
        src,
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let run = |jit, stress, step| {
        let mut vm = Vm::new(VmConfig {
            fuel_budget: step,
            ..Default::default()
        })
        .unwrap();
        vm.heap.gc_stress = stress;
        vm.state.gc_stress = u32::from(stress);
        if jit {
            let cfg = crate::CompileConfig {
                verify_always: true,
                clobber_dead: true,
                ..Default::default()
            };
            crate::driver_jit::install_runtime_jit(&mut vm, cfg, 4);
        }
        let mut out = vm.run_module_stepped(bc.clone()).unwrap();
        let mut ticks = Vec::new();
        while matches!(out, RunOutcome::OutOfFuel) {
            ticks.push(vm.fuel_spent());
            assert!(ticks.len() < 500);
            out = vm.resume_with_fuel(step).unwrap();
        }
        assert!(matches!(out, RunOutcome::Completed(_)));
        if jit
            && !stress
            && step == u64::MAX
            && switches.iter().all(|key| std::env::var_os(format!("IBEX_JIT_NO_{key}")).is_none())
        {
            assert!(vm.modules[0].jit_fns[id].is_some());
        }
        ticks.push(vm.fuel_spent());
        ticks
    };
    for step in [1, 7, 17, u64::MAX] {
        for stress in [false, true] {
            let expected = run(false, stress, step);
            assert_eq!(
                expected,
                run(true, stress, step),
                "stress={stress} step={step}"
            );
        }
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn wait_for_the_second_record_only_when_its_reads_are_cold() {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::abi::Pic4;
    let bc = compile_source(
        r#"
        function map(p) {
            if (p===null) return null;
            let q=p.tail;
            return new Pair(f(p.head),q===null ? null : new Pair(f(q.head),map(q.tail)));
        }
        "#,
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let view = ibex_bc::verify::verify_module_header(&bc).unwrap();
    let meta = view.function_meta(1).unwrap();
    let code = ibex_bc::decode::decode_all(view.function_code(&meta).unwrap()).unwrap();
    let mut pics = vec![Pic4::default(); meta.num_ics as usize];
    let mut reads = code.iter().filter_map(|d| match d.op {
        DecodedOp::GetById { ic, .. } => Some(ic as usize),
        _ => None,
    });
    let enabled = ["RECORD_REBUILD", "RECORD_CONTEXT", "RECORD_WARMUP"]
        .iter()
        .all(|key| std::env::var_os(format!("IBEX_JIT_NO_{key}")).is_none());
    for expected in [false, false, enabled, false] {
        assert_eq!(sample_more(&code, &pics), expected);
        pics[reads.next().unwrap()].entries[0].shape_id = 1;
    }
}

// @ref LLP 0032.002#2.4 — a straight-line factory can assemble a
// record from a chain of three saved calls without a surrounding loop.
pub(super) fn record_calls(code: &[DecodedInst]) -> bool {
    use DecodedOp::*;
    cfg!(all(feature = "jit", unix, target_arch = "x86_64"))
        && code.len() <= 64
        && matches!(code, [.., ctor, ret] if matches!((ctor.op, ret.op),
            (Construct { dst, argc: 2..=8, .. }, Ret(v)) if v == dst))
        && code.windows(3).any(|p| p.windows(2).all(|pair| matches!(
            (pair[0].op, pair[1].op),
            (CallThis2 { dst, .. }, CallThis2 { a0, a1, .. }) if dst == a0 || dst == a1
        )))
        && std::env::var_os("IBEX_JIT_NO_RECORD_MATH").is_none()
}

pub(super) fn record_result(h: &HirFunction, size: u32) -> bool {
    cfg!(all(feature = "jit", unix, target_arch = "x86_64"))
        && size <= 320 && h.blocks.len() == 1
        && !h.has_cold_deopt && !h.has_exc_handlers
        && matches!(h.blocks[0].term, crate::hir::Terminator::Return(v)
            if matches!(&h.inst(v).op, HirOp::Construct { args, .. }
                if args.iter().any(|&a| matches!(h.inst(a).op, HirOp::Call { .. } | HirOp::CallProp { .. }))))
        && crate::build_calls::nested_calls(h)
        && std::env::var_os("IBEX_JIT_NO_RECORD_MATH").is_none()
}

// @ref LLP 0032.002#2.4 — the first samples may all fail the type tests.
// Once a single field cache has feedback, use the normal admission check.
#[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
pub(crate) fn cold_compare(code: &[DecodedInst], pics: &[ibex_vm::abi::Pic4]) -> bool {
    use DecodedOp::{Call2, GetById, InstanceOf};
    if code.len() > 96
        || code
            .iter()
            .filter(|d| matches!(d.op, InstanceOf { .. }))
            .nth(1)
            .is_none()
        || !code
            .iter()
            .any(|d| d.op.jump_target().is_some_and(|t| t < d.pc))
        || !code.windows(3).any(|w| {
            matches!(
                (&w[0].op, &w[1].op, &w[2].op),
                (GetById { dst: x, .. }, GetById { dst: y, .. }, Call2 { a0, a1, .. })
                    if x == a0 && y == a1 && x != y
            )
        })
    {
        return false;
    }
    let mut reads = 0;
    for d in code {
        if let GetById { ic, .. } = d.op {
            let Some(p) = pics.get(ic as usize) else {
                return false;
            };
            if p.entries.iter().any(|v| v.shape_id != 0) {
                return false;
            }
            reads += 1;
        }
    }
    reads >= 4
        && std::env::var_os("IBEX_JIT_NO_RECORD_COMPARE").is_none()
        && std::env::var_os("IBEX_JIT_NO_COLD_COMPARE").is_none()
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn wait_only_for_an_unseen_comparison_on_two_fields() {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::abi::Pic4;
    let src = r#"
        function equal(a,b) {
            if (!(a instanceof Cell) || !(b instanceof Cell)) return false;
            while(a && b) {
                if (!same(a.key,b.key)) return false;
                a=a.tail; b=b.tail;
            }
            return a===b;
        }
    "#;
    let enabled = ["RECORD_COMPARE", "COLD_COMPARE"]
        .iter()
        .all(|key| std::env::var_os(format!("IBEX_JIT_NO_{key}")).is_none());
    for (input, expected) in [
        (src.to_owned(), enabled),
        (src.replace("b.key", "b"), false),
    ] {
        let bc = compile_source(
            &input,
            &CompileOptions {
                is_script: true,
                ..Default::default()
            },
        )
        .unwrap();
        let view = ibex_bc::verify::verify_module_header(&bc).unwrap();
        let meta = view.function_meta(1).unwrap();
        let code = ibex_bc::decode::decode_all(view.function_code(&meta).unwrap()).unwrap();
        let mut pics = vec![Pic4::default(); meta.num_ics as usize];
        assert!(!cold_compare(&code, &[]));
        assert_eq!(cold_compare(&code, &pics), expected);
        for d in &code {
            if let DecodedOp::GetById { ic, .. } = d.op {
                pics[ic as usize].entries[0].shape_id = 1;
                assert!(!cold_compare(&code, &pics));
                pics[ic as usize] = Pic4::default();
            }
        }
    }
}

// @ref LLP 0032.002#2.4 — a loop building linked objects may do hundreds
// of constructions per call. Probe it on re-entry once the module is hot.
// For broad modules with few installed entries, delay the remaining probes.
#[cfg(feature = "jit")]
pub(crate) fn backoff(m: &mut ibex_vm::modules_rt::LoadedModule, cold: bool, probes: u8) -> bool {
    let broad = cfg!(all(unix, target_arch = "x86_64")) && !cold;
    let linked = broad && std::env::var_os("IBEX_JIT_NO_BUILD_WARM").is_none();
    // At 16 probes on macOS ARM64, defer a large tail only if at most
    // half the probes installed entries. Otherwise keep sampling to 64.
    let early = !cold && probes == 16;
    let limit = if early { 8 } else { 64 / 3 };
    let long_tail = (broad || (cfg!(all(target_os = "macos", target_arch = "aarch64")) && !cold))
        && m.jit_hotness.iter().filter(|&&w| w == 32).nth(63).is_some()
        && m.jit_fns.iter().flatten().nth(limit).is_none()
        && std::env::var_os("IBEX_JIT_NO_LONG_TAIL").is_none();
    if early && !long_tail {
        return false;
    }
    let threshold = if long_tail { 1024 } else { 512 };
    for i in 0..m.funcs.len() {
        let wait = m.jit_hotness[i];
        let small = m.funcs[i].num_regs <= 4;
        if (small && !long_tail) || !(1..=32).contains(&wait) {
            continue;
        }
        let meta = &m.func_metas[i];
        m.jit_hotness[i] = if linked
            && !small
            && wait < 32
            && meta.exc_count == 0
            && meta.code_len <= 512
            && m.jit_despec_pcs[i].is_empty()
            && let Some(code) = m.view().function_code(meta)
            && let Ok(body) = ibex_bc::decode::decode_all(code)
            && build_loop(&body)
        {
            1
        } else {
            wait + (threshold - 32)
        };
    }
    true
}

#[cfg(all(test, feature = "jit", unix, any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
#[test]
fn large_module_sampling_preserves_explicit_and_partial_counts() {
    use crate::{CompileConfig, driver_jit};
    use ibex_compile::compile_source;
    use ibex_vm::{Vm, VmConfig};

    let enabled = cfg!(target_arch = "aarch64")
        && ["STARTUP_BACKOFF", "BROAD_BACKOFF", "LONG_TAIL"]
            .iter()
            .all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none());
    // The current entry is published after the probe. Compile the numeric
    // functions first, so that all are already installed at probe 16.
    for (adaptive, installed, probes, untouched, delayed) in [
        (true, 8, 15, 64, false),
        (true, 8, 16, 63, false),
        (true, 8, 16, 64, enabled),
        (true, 9, 16, 64, false),
        (false, 8, 16, 64, false),
    ] {
        // Call through globals so the frontend cannot inline the probes.
        let mut src = String::from(
            r#"
            globalThis.later = function later(a, b, n) {
                let sum = 0;
                for (let i = 0; i < n; ++i) sum += a[i & 3] * b[(i + 1) & 3];
                return sum;
            };
            globalThis.input = [0.5, 1.5, 2.5, 3.5];
            later(input, input, 0);
            "#,
        );
        for i in 0..probes + untouched {
            let body = if i < installed { "return x * 3 + 2;" } else { "" };
            src.push_str(&format!("globalThis.f{i} = function f{i}(x) {{ {body} }};"));
            if i < probes {
                src.push_str(&format!("f{i}(1);").repeat(32));
            }
        }
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            ..VmConfig::default()
        })
        .unwrap();
        if adaptive {
            driver_jit::install_adaptive_runtime_jit(&mut vm, CompileConfig::default());
        } else {
            driver_jit::install_runtime_jit(&mut vm, CompileConfig::default(), 32);
        }
        vm.run_module(compile_source(&src, &Default::default()).unwrap()).unwrap();
        let m = &vm.modules[0];
        assert_eq!(m.jit_fns.iter().flatten().count(), installed);
        let limit = if delayed { 1024 } else { 32 };
        assert_eq!(m.jit_hotness.iter().filter(|&&w| w == limit).count(), untouched);
        let id = m.func_metas.iter().position(|f| {
            m.view().string_to_rust(f.name_str).as_deref() == Some("later")
        }).unwrap();
        assert_eq!(m.jit_hotness[id], limit - 1);
        // Two packed arguments at a hot backedge can shorten even the
        // longest startup delay. A fixed threshold must stay independent.
        use ibex_value::Value;
        let later = vm.get_global("later");
        let input = vm.get_global("input");
        let args = [input, input, Value::from_f64(40_000.0)];
        let answer = vm.call_value(later, Value::UNDEFINED, &args).unwrap();
        assert_eq!(answer, Value::from_f64(150_000.0));
        let reset = adaptive && std::env::var_os("IBEX_JIT_NO_STARTUP_BACKOFF").is_none()
            && std::env::var_os("IBEX_JIT_NO_OSR_BACKOFF_RESET").is_none();
        assert_eq!(vm.modules[0].jit_hotness[id] == 1, reset);
    }
}

// @ref LLP 0032.002#2.4 — a loop can construct a named record and
// pass it directly to another constructor. Count actual slot reads later.
pub(crate) fn build_loop(code: &[DecodedInst]) -> bool {
    use DecodedOp::{Add, Construct, LoadStr};
    if !cfg!(all(feature = "jit", unix, target_arch = "x86_64"))
        || code.len() > 160
        || !code.windows(2).any(|w| {
            matches!(
                (w[0].op, w[1].op), (LoadStr { dst, .. }, Add { a, .. }) if dst == a
            )
        })
    {
        return false;
    }
    code.iter().enumerate().any(|(i, d)| {
        let Some(t) = d.op.jump_target().filter(|&t| t < d.pc) else {
            return false;
        };
        code[..i]
            .iter()
            .rev()
            .take_while(|d| d.pc >= t)
            .filter(|d| matches!(d.op, Construct { .. }))
            .nth(1)
            .is_some()
    }) && std::env::var_os("IBEX_JIT_NO_BUILD_LOOP").is_none()
}

pub(super) fn linked_constructors(h: &HirFunction, loops: &[bool]) -> bool {
    use HirOp::*;
    if !cfg!(all(feature = "jit", unix, target_arch = "x86_64"))
        || h.has_cold_deopt
        || h.has_exc_handlers
    {
        return false;
    }
    let slot = |v| matches!(h.inst(v).op, LoadObjSlot { .. } | LoadObjOverflowSlot { .. });
    let named = |v| {
        let Construct { callee, args, .. } = &h.inst(v).op else {
            return false;
        };
        slot(*callee) && args.iter().any(|&v| {
            matches!(h.inst(v).op, TaggedAdd { a, .. } if matches!(h.inst(a).op, LoadStr(_)))
        })
    };
    h.blocks.iter().zip(loops).any(|(block, &in_loop)| {
        in_loop && block.insts.iter().any(|id| {
            let inst = &h.insts[id.0 as usize];
            !inst.dead && matches!(&inst.op, Construct { callee, args, .. }
                if slot(*callee) && args.iter().copied().any(named))
        })
    }) && std::env::var_os("IBEX_JIT_NO_BUILD_LOOP").is_none()
}

// @ref LLP 0032.002#2.4 — a branch can skip a whole factory chain
// during the initial sample. Let its ordinary read caches fill first.
#[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
pub(crate) fn factory_pair(code: &[DecodedInst]) -> bool {
    use DecodedOp::*;
    if code.len() > 128 || !code.iter().any(|d| matches!(d.op, Construct { argc: 0, .. })) {
        return false;
    }
    let mut skipped_until = 0;
    for pair in code.windows(2) {
        if let Some(target) = pair[0].op.jump_target() {
            skipped_until = skipped_until.max(target);
        }
        if pair[1].pc < skipped_until && matches!(
            (pair[0].op, pair[1].op),
            (CallThis2 { dst, .. }, CallThis2 { a0, a1, .. }) if a0 == dst || a1 == dst
        ) {
            return std::env::var_os("IBEX_JIT_NO_FACTORY_WARMUP").is_none();
        }
    }
    false
}

#[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
pub(crate) const FACTORY_CHAIN_DELAY: u16 = 1024;

#[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
pub(crate) fn factory_delay(
    vm: &ibex_vm::Vm,
    module: u32,
    code: &[DecodedInst],
    pics: &[ibex_vm::abi::Pic4],
) -> Option<u16> {
    use crate::snapshot::{IcHint, classify_live_pic};
    use DecodedOp::{CallProp0, CallThis2};
    if !factory_pair(code) {
        return None;
    }
    let mut warm = 0;
    let mut cold = 0;
    for i in code {
        if let DecodedOp::GetById { ic, .. } = i.op {
            let pic = pics.get(ic as usize)?;
            if pic.entries[0].shape_id == 0 {
                cold += 1;
            } else {
                warm += 1;
            }
        }
    }
    if warm < 2 {
        return None;
    }
    if cold >= 6 {
        return Some(512);
    }
    // @ref LLP 0032.002#2.4 — a later probe can have complete field
    // feedback while the consumer of a freshly produced value is still
    // warming. Its own entry and the preceding producers can then arrive
    // together. The hint affects scheduling only.
    if module != vm.state.cur_module_id || std::env::var_os("IBEX_JIT_NO_FACTORY_CHAIN").is_some() {
        return None;
    }
    let m = vm.modules.get(module as usize)?;
    code.windows(2).find_map(|pair| {
        let (CallThis2 { dst, .. }, CallProp0 { obj, ic, .. }) = (pair[0].op, pair[1].op) else {
            return None;
        };
        if dst != obj {
            return None;
        }
        let IcHint::ProtoJsMethod { fn_id, proto_hops: 1, .. } = classify_live_pic(
            vm,
            pics.get(ic as usize)?,
            vm.shapes.proto_epoch & 0x00ff_ffff,
            vm.shapes.proto_mutation_epoch,
        )? else {
            return None;
        };
        let id = fn_id as usize;
        (m.jit_fns.get(id)?.is_none() && matches!(*m.jit_hotness.get(id)?, 1..=512))
            .then_some(FACTORY_CHAIN_DELAY)
    })
}

// @ref LLP 0032.002#2.4 — a guarded traversal constructs a result from
// each visit. All operand guards, calls and backedge checks remain intact.
pub(super) fn typed_visit(h: &HirFunction, loops: &[bool]) -> bool {
    use HirOp::*;
    if !cfg!(all(feature = "jit", unix, target_arch = "x86_64"))
        || h.has_cold_deopt
        || h.has_exc_handlers
        || !h.insts.iter().any(|i| !i.dead && matches!(i.op, TaggedInstanceOf { .. }))
    {
        return false;
    }
    let from_field = |v| {
        let Call { args, .. } = &h.inst(v).op else { return false };
        args.iter().any(|&v| matches!(h.inst(v).op, LoadObjSlot { .. }))
    };
    h.blocks.iter().zip(loops).any(|(block, &in_loop)| {
        in_loop && block.insts.iter().any(|id| {
            let inst = &h.insts[id.0 as usize];
            !inst.dead && matches!(&inst.op, Construct { args, .. }
                if args.len() == 2 && args.iter().copied().any(from_field))
        })
    }) && std::env::var_os("IBEX_JIT_NO_TYPED_VISIT").is_none()
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn typed_visit_preserves_callback_order_and_live_links() {
    let src = r#"
        function Cell(head,tail) { this.head = head; this.tail = tail }
        function adjust(x,k) { ++calls; return x+k }
        function visit(start,items,k) {
            if (!(start instanceof Cell)) return start;
            while (items instanceof Cell) {
                start = new Cell(adjust(items.head,k),start);
                items = items.tail;
            }
            return start;
        }
        var calls=0, reads=0;
        var list=new Cell(2,new Cell(3,null)), base=new Cell(0,null);
        for (let i=0;i<30;i++) {
            let r=visit(base,list,4);
            if (r.head!==7 || r.tail.head!==6 || r.tail.tail!==base) throw 1;
        }
        if (calls!==60 || visit(0,list,4)!==0) throw 2;
        Object.defineProperty(list,"tail",{get(){
            ++reads;
            if (calls!==61) throw 3;
            return null;
        }});
        let r=visit(base,list,10);
        if (r.head!==12 || r.tail!==base || reads!==1 || calls!==61) throw 4;
    "#;
    check_traversal(src, 3, &["TYPED_VISIT", "RECORD_COMPARE"]);
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn backoff_probes_only_warm_builders_in_a_productive_module() {
    use crate::{CompileConfig, driver_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{Vm, VmConfig};
    let src = r#"
        function Item(name) { this.name = name; }
        function Link(from, to) { this.from = from; this.to = to; }
        function build(n) {
            let prev = null;
            for (let i=0; i<n; i++) {
                let item = new Item("key" + i);
                if (prev) new Link(prev, item);
                prev = item;
            }
        }
        build(4);
    "#;
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    driver_jit::install_adaptive_runtime_jit(&mut vm, CompileConfig::default());
    vm.run_module(compile_source(src, &CompileOptions::default()).unwrap()).unwrap();
    let m = &mut vm.modules[0];
    let id = m.func_metas.iter().position(|f| {
        m.view().string_to_rust(f.name_str).as_deref() == Some("build")
    }).unwrap();
    assert_eq!(m.jit_hotness[id], 31);
    let enabled = ["BUILD_WARM", "BUILD_LOOP"].iter().all(|k| {
        std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_none()
    });
    for (cold, before, after) in [
        (false, 31, if enabled { 1 } else { 511 }),
        (false, 32, 512),
        (true, 31, 511),
        (false, 0, 0),
        (false, u16::MAX, u16::MAX),
    ] {
        m.jit_hotness[id] = before;
        assert!(backoff(m, cold, 64));
        assert_eq!(m.jit_hotness[id], after);
    }
    m.jit_despec_pcs[id].push(0);
    m.jit_hotness[id] = 17;
    assert!(backoff(m, false, 64));
    assert_eq!(m.jit_hotness[id], 497);
}

// @ref LLP 0032.003#2.1 — a hot entry can repeatedly miss the branches
// that justify compiling a large method loop. Wait once for read feedback.
#[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
pub(crate) fn cold_method_loop(code: &[DecodedInst], pics: &[ibex_vm::abi::Pic4]) -> bool {
    if pics.len() < 3 {
        return false;
    }
    let mut edges = code.iter().filter_map(|d| {
        d.op.jump_target().filter(|&t| t < d.pc).map(|t| t..d.pc)
    });
    let Some(body) = edges.next() else { return false };
    if edges.next().is_some() {
        return false;
    }
    let mut calls = false;
    let mut reads = 0;
    for d in code.iter().filter(|d| body.contains(&d.pc)) {
        match d.op {
            DecodedOp::CallProp1 { .. } => calls = true,
            DecodedOp::GetById { ic, .. } => {
                let Some(pic) = pics.get(ic as usize) else { return false };
                if pic.entries.iter().any(|e| e.shape_id != 0) {
                    return false;
                }
                reads += 1;
            }
            _ => {}
        }
    }
    // A switch scanner already has a feedback window for its cold branches.
    calls
        && reads >= 2
        && !super::scanner_switch(code)
        && std::env::var_os("IBEX_JIT_NO_COLD_METHOD_LOOP").is_none()
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn wait_for_cold_named_reads_in_a_single_method_loop() {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::abi::Pic4;

    let src = r#"
        function visit(a, b) {
            var n = 0;
            for (var i = 0; i < a.length; i++) {
                n += a.at(i);
                if (i > 3) n += b.x + b.y;
            }
            return n;
        }
    "#;
    let enabled = std::env::var_os("IBEX_JIT_NO_COLD_METHOD_LOOP").is_none();
    for (input, expected) in [
        (src.to_owned(), enabled),
        (src.replace("b.y", "i"), false),
        (src.replace("a.at(i)", "a[i]"), false),
        (src.replace("return n;", "while (n < 10) n++; return n;"), false),
    ] {
        let bc = compile_source(
            &input,
            &CompileOptions {
                is_script: true,
                ..Default::default()
            },
        )
        .unwrap();
        let view = ibex_bc::verify::verify_module_header(&bc).unwrap();
        let meta = view.function_meta(1).unwrap();
        let code = ibex_bc::decode::decode_all(view.function_code(&meta).unwrap()).unwrap();
        let mut pics = vec![Pic4::default(); meta.num_ics as usize];
        assert!(!cold_method_loop(&code, &[]));
        assert_eq!(cold_method_loop(&code, &pics), expected, "{input}");
        for d in &code {
            if let DecodedOp::GetById { ic, .. } = d.op {
                pics[ic as usize].entries[1].shape_id = 1;
                assert!(!cold_method_loop(&code, &pics));
                pics[ic as usize] = Pic4::default();
            }
        }
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn inc_dec_preserves_postfix_zero_and_single_coercion() {
    check_traversal(
        r#"
        function step(x, box) {
            let old = x++;
            box.current = x;
            for (let k=0; k<2; k++) { box.k=k; }
            return old;
        }
        let box = {}, calls = 0;
        for (let i=0; i<12; ++i) {
            if (step(i,box)!==i || box.current!==i+1) throw 1;
        }
        if (1/step(-0,box)!==-Infinity || box.current!==1) throw 2;
        if (step(3n,box)!==3n || box.current!==4n) throw 3;
        let object = {valueOf(){++calls; return "8"}};
        if (step(object,box)!==8 || box.current!==9 || calls!==1) throw 4;
        object.valueOf=function(){++calls; throw 5};
        try { step(object,box); throw 6 } catch(e) { if(e!==5 || calls!==2) throw 7 }
        "#,
        1,
        &[],
    );
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn inc_dec_after_nested_call_preserves_replay_fuel() {
    check_traversal(
        r#"
        function scan(t, x) {
            let sum = 0;
            for (let i = 0; i < 3; i++) sum += t.advance(x);
            return sum;
        }
        class Counter {
            identity(x) { return x; }
            advance(x) { this.identity(x); return ++x; }
        }
        let t = new Counter();
        for (let i = 0; i < 12; i++) {
            if (scan(t, i) !== 3 * (i + 1)) throw 1;
        }
        if (scan(t, "8") !== 27) throw 2;
        "#,
        1,
        &[],
    );
}

// @ref LLP 0032.009#15 — normalize the precheck for a compact loop.
// Neither the implicit copy and unit literal nor direct captures change
// the cost of the guards and calls in the lowered loop.
pub(super) fn compact_loop_cost(code: &[DecodedInst], helpers: &mut usize, scanner: &mut usize) {
    use super::op_use_def;
    use DecodedOp::*;
    if std::env::var_os("IBEX_JIT_NO_COMPACT_COST").is_some() {
        return;
    }
    *helpers += 2 * code
        .iter()
        .filter(|d| matches!(d.op, IncDec { dst, old, delta: -1 | 1 } if dst == old))
        .count();
    let [get, rest @ ..] = code else { return };
    if *scanner == 0 || !matches!(get.op, GetUpvals { .. }) || !super::scanner_switch(code) {
        return;
    }
    // Count reads of surviving value captures. A method call's receiver
    // was already counted at its lookup. Cell loads have their own credit.
    let mut direct = op_use_def(get.op, 256).1;
    for d in rest {
        let (reads, writes) = op_use_def(d.op, 256);
        match d.op {
            LoadCell { cell, .. } | StoreCell { cell, .. } => direct.remove(cell),
            CallThis0 { .. } | CallThis1 { .. } | CallThis2 { .. } => {}
            _ => *scanner += direct.intersect(reads).len(),
        }
        direct = direct.difference(writes);
    }
}

// Include direct capture reads after the cold arms have been removed.
pub(super) fn scanner_pays(hir: &HirFunction, ops: usize, helpers: usize) -> bool {
    if ops >= helpers {
        return true;
    }
    if std::env::var_os("IBEX_JIT_NO_COMPACT_COST").is_some() {
        return false;
    }
    let mut count = 0;
    for i in &hir.insts {
        if i.dead
            || matches!(
                i.op,
                HirOp::LoadCell(_) | HirOp::StoreCell { .. } | HirOp::Call { .. }
            )
        {
            continue;
        }
        i.op.for_each_use(|v| count += usize::from(matches!(hir.inst(v).op, HirOp::GetUpval(_))));
    }
    ops + count >= helpers
}

#[cfg(test)]
#[test]
fn compact_cost_credits_only_live_direct_reads() {
    use crate::hir::ValueType;
    use ibex_bc::Opcode::*;
    let enabled = std::env::var_os("IBEX_JIT_NO_COMPACT_COST").is_none();
    let mut bytes = vec![
        GetUpvals as u8,
        0,
        0,
        2,
        LoadCell as u8,
        2,
        0,
        GetLength as u8,
        3,
        1,
        LoadZero as u8,
        1,
        IncDec as u8,
        1,
        1,
        1,
        IncDec as u8,
        4,
        1,
        0,
    ];
    // Repeated tests read a register that no longer holds the capture.
    for k in 0..160 {
        bytes.extend([JStrictEqI8_8 as u8, 1, k, 0]);
    }
    bytes.extend([Ret as u8, 3]);
    let code = ibex_bc::decode::decode_all(&bytes).unwrap();
    let (mut helpers, mut scanner) = (0, 1);
    compact_loop_cost(&code, &mut helpers, &mut scanner);
    assert_eq!((helpers, scanner), if enabled { (2, 2) } else { (0, 1) });

    let mut hir = HirFunction::new(0, 4, 0);
    let bb = hir.new_block(0);
    let cell = hir.emit(bb, 0, ValueType::ANY_TAGGED, HirOp::GetUpval(0));
    let value = hir.emit(bb, 0, ValueType::ANY_TAGGED, HirOp::GetUpval(1));
    hir.emit(bb, 4, ValueType::ANY_TAGGED, HirOp::LoadCell(cell));
    hir.emit(bb, 7, ValueType::UNBOXED_BOOL, HirOp::ToTruthy(value));
    assert_eq!(scanner_pays(&hir, 1, 2), enabled);
    assert!(!scanner_pays(&hir, 1, 3));
    hir.insts.last_mut().unwrap().dead = true;
    assert!(!scanner_pays(&hir, 1, 2));
}

// @ref LLP 0032.002#2.4 — a result record can take a short path after a numeric test.
// Register equality here is a cost hint. Check the SSA value again below.
pub(super) fn initialized_result(code: &[DecodedInst]) -> bool {
    use DecodedOp::*;
    let Some(Ret(out)) = code.last().map(|d| d.op) else { return false };
    if !cfg!(all(feature = "jit", target_os = "macos", target_arch = "aarch64")) || code.len() > 96 {
        return false;
    }
    let mut after_construct = None;
    let (mut writes, mut returns) = (0, 0);
    for (i, d) in code.iter().enumerate() {
        match d.op {
            Construct { dst, argc: 0, .. } if dst == out => after_construct = Some(i + 1),
            PutById { obj, .. } if obj == out && after_construct.is_some() => {
                if after_construct == Some(i) {
                    return std::env::var_os("IBEX_JIT_NO_ARM_RESULT").is_none();
                }
                writes += 1;
            }
            Ret(r) if r == out && after_construct.is_some() => returns += 1,
            _ => {}
        }
    }
    writes >= 2 && returns >= 2 && std::env::var_os("IBEX_JIT_NO_ARM_RESULT").is_none()
}

// @ref LLP 0032.002#2.4 — check work in the entry block before the paths split.
pub(crate) fn branches_on_result(h: &HirFunction) -> bool {
    use crate::hir::Terminator;
    if !cfg!(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))
        || h.has_exc_handlers || h.has_cold_deopt
    {
        return false;
    }
    let Some(first) = h.blocks.first() else { return false };
    let Terminator::Branch { cond, then_bb, else_bb, .. } = first.term else { return false };
    let HirOp::F64Cmp { a, b, .. } = h.inst(cond).op else { return false };
    // @ref LLP 0032.002#2.4 — a numeric call can skip filling the result.
    // Compare SSA identities so reused bytecode registers don't qualify.
    if [a, b].into_iter().any(|v| matches!(h.inst(v).op, HirOp::GuardNum { val, .. }
        if matches!(h.inst(val).op, HirOp::Call { .. } | HirOp::CallProp { .. })))
    {
        for bb in [then_bb, else_bb] {
            let Terminator::Return(out) = h.blocks[bb.0 as usize].term else { continue };
            if matches!(&h.inst(out).op, HirOp::Construct { args, .. } if args.is_empty())
                && h.blocks.iter().any(|b| b.id != bb && matches!(b.term, Terminator::Return(v) if v == out))
                && h.insts.iter().filter(|i| !i.dead && matches!(i.op, HirOp::PutById { obj, .. } if obj == out))
                    .nth(1).is_some()
            {
                return std::env::var_os("IBEX_JIT_NO_ARM_RESULT").is_none();
            }
        }
    }
    let mut math = 0;
    let mut initialized = false;
    for id in &first.insts {
        let inst = &h.insts[id.0 as usize];
        if inst.dead { continue; }
        match inst.op {
            HirOp::F64Bin { .. } => math += 1,
            HirOp::PutById { obj, .. }
                if matches!(&h.inst(obj).op, HirOp::Construct { args, .. } if args.is_empty()) =>
            {
                initialized |= h.blocks.iter().any(|b| matches!(b.term, Terminator::Return(v) if v == obj));
            }
            _ => {}
        }
    }
    math >= 3 && initialized && std::env::var_os("IBEX_JIT_NO_ARM_RESULT").is_none()
}

// @ref LLP 0032.002#2.4 — a failed layout can recur in a later branch.
// Reuse only the decision to check the live cache, never the result.
pub(crate) fn failed_reads(
    code: &[DecodedInst], failed: &[u32], snap: &crate::snapshot::FeedbackSnapshot,
) -> Vec<(u16, crate::snapshot::IcHint)> {
    use crate::snapshot::IcHint;
    if !cfg!(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))
        || failed.is_empty() || !snap.live_realm || std::env::var_os("IBEX_JIT_NO_REPEAT_SLOT").is_some()
    {
        return Vec::new();
    }
    code.iter().filter_map(|d| {
        let DecodedOp::GetById { atom, ic, .. } = d.op else { return None };
        if !failed.contains(&(d.pc as u32)) { return None; }
        let hint = *snap.ic_hints.get(&ic)?;
        matches!(hint, IcHint::MonoOwnInline { .. } | IcHint::MonoOwnOverflow { .. }).then_some((atom, hint))
    }).collect()
}

#[cfg(all(test, feature = "jit", target_os = "macos", target_arch = "aarch64"))]
#[test]
fn retry_tracks_the_failed_property_and_layout_together() {
    use crate::snapshot::{FeedbackSnapshot, IcHint};
    let read = ibex_bc::Opcode::GetById8 as u8;
    let code = ibex_bc::decode::decode_all(&[
        read, 1, 0, 3, 0, read, 1, 0, 4, 1, read, 1, 0, 3, 2, read, 1, 0, 3, 3,
    ]).unwrap();
    let hint = IcHint::MonoOwnInline { shape_id: 7, slot: 1 };
    let other = IcHint::MonoOwnInline { shape_id: 8, slot: 1 };
    let mut snap = FeedbackSnapshot { live_realm: true, ..Default::default() };
    snap.ic_hints.extend([(0, hint), (1, hint), (2, other), (3, hint)]);
    assert!(failed_reads(&code, &[], &snap).is_empty());
    let failed = failed_reads(&code, &[0], &snap);
    assert!(!failed.contains(&(4, hint)));
    assert!(!failed.contains(&(3, other)));
    assert_eq!(failed.contains(&(3, snap.ic_hints[&3])), std::env::var_os("IBEX_JIT_NO_REPEAT_SLOT").is_none());
}
