//! @ref LLP 0032.003#2.3 — proof and helper arguments for discarded RegExp calls.
use super::CompiledCode;
use ibex_aot::analyze::RegSet;
use ibex_bc::decode::{DecodedInst, DecodedOp as Op};
use ibex_bc::format::ModuleView;
use ibex_vm::builtin_ids::BuiltinId;

pub(crate) struct Scan {
    pub header: u32,
    pub test: u32,
    pub helper: ibex_vm::jit_rt::JitHelperId,
    pub operand: u32,
    pub layout: u64,
    pub names: u32,
    pub outputs: u32,
}

type Region = (u32, CompiledCode);

pub(crate) fn select(
    code: &[DecodedInst],
    sampled_pc: Option<u32>,
    view: ModuleView<'_>,
    allow_regexp: bool,
    emit: impl Fn(Scan) -> Option<CompiledCode>,
) -> Option<Vec<Option<Region>>> {
    if let Some(pc) = sampled_pc
        && let Some(scan) = super::string_fold::select(code, pc, view)
    {
        return Some(vec![None, Some((pc, emit(scan)?))]);
    }
    if !allow_regexp || std::env::var_os("IBEX_JIT_NO_REGEXP_SCAN").is_some() {
        return None;
    }
    let candidate = |body: &[DecodedInst]| {
        let scan = one(view, body)?;
        Some((scan.header, emit(scan)?))
    };
    let candidates = || {
        code.iter().enumerate().filter_map(|(end, back)| {
            let Op::Jmp { target } = back.op else {
                return None;
            };
            if target == 0 || target >= back.pc {
                return None;
            }
            // Direct inputs or two captures, optionally with a string literal.
            // IncDec replaces a move, a literal and BigIntStep.
            for distance in [7, 8, 9, 10, 11, 12] {
                if let Some(start) = end.checked_sub(distance)
                    && code[start].pc == target
                {
                    return Some(&code[start..=end]);
                }
            }
            None
        })
    };
    let first = candidates().find_map(|body| {
        if sampled_pc.is_some_and(|pc| pc as usize != body[0].pc) {
            return None;
        }
        candidate(body)
    })?;
    // @ref LLP 0032.003#2.3 — the sampled loop remains the first probe.
    // Budget up to fifteen more small fragments for sibling scans.
    let primary = first.0 as usize;
    let mut scans = vec![None, Some(first)];
    if std::env::var_os("IBEX_JIT_NO_SECOND_REGION").is_none() {
        let cap = if std::env::var_os("IBEX_JIT_NO_SCAN_GROUP").is_some() {
            1
        } else if std::env::var_os("IBEX_JIT_NO_WIDE_SCAN").is_some() {
            7
        } else {
            15
        };
        scans.extend(
            candidates()
                .filter(|body| body[0].pc != primary)
                .filter_map(candidate)
                .take(cap)
                .map(Some),
        );
    }
    Some(scans)
}

struct Inputs {
    dst: u8,
    array: u8,
    recv: u8,
    arg: u8,
    captured: Option<u8>,
    source: u8,
    slot: u8,
    atom: u16,
    literal: u16,
}

fn list_source(op: Op, expected: u8) -> Option<(u8, u8, u8)> {
    let (a_dst, a_src, source, slot) = match op {
        Op::LoadCell { dst, cell } => (dst, cell, 1, 0),
        Op::GetByIdx { dst, obj, idx }
            if std::env::var_os("IBEX_JIT_NO_INDEXED_SCAN").is_none() =>
        {
            (dst, obj, 2, u8::try_from(idx).ok()?)
        }
        _ => return None,
    };
    (a_dst == expected).then_some((a_src, source, slot))
}

fn exec_inputs(reads: &[DecodedInst], call: Op, index: u8, limit: u8) -> Option<Inputs> {
    let (method, elem) = match reads {
        [m, e] | [_, m, _, e] => (m, e),
        _ => return None,
    };
    let Op::GetById {
        dst: callee,
        obj: recv,
        atom,
        ..
    } = method.op
    else {
        return None;
    };
    let Op::GetByVal {
        dst: arg,
        obj: array,
        key,
    } = elem.op
    else {
        return None;
    };
    let Op::CallThis1 {
        dst,
        callee: f,
        this_r,
        a0,
    } = call
    else {
        return None;
    };
    if (key, f, this_r, a0) != (index, callee, recv, arg)
        || callee != limit.checked_add(1)?
        || std::env::var_os("IBEX_JIT_NO_UNREAD_EXEC").is_some()
        || std::env::var_os("IBEX_JIT_NO_LEAF_EXEC").is_some()
    {
        return None;
    }
    // With captured inputs the receiver occupies the old limit's slot.
    // The next header overwrites it. The array copy stays live.
    let (recv, array, captured, source, slot) = if let [r, _, a, _] = reads {
        let Op::LoadCell {
            dst: r_dst,
            cell: r_src,
        } = r.op
        else {
            return None;
        };
        let (a_src, source, slot) = list_source(a.op, array)?;
        if r_dst != recv || r_dst != limit {
            return None;
        }
        (r_src, a_src, Some(array), source, slot)
    } else {
        (recv, array, None, 0, 0)
    };
    Some(Inputs {
        dst,
        array,
        recv,
        arg,
        captured,
        source,
        slot,
        atom,
        literal: 0,
    })
}

// @ref LLP 0032.003#2.3 — items[i].replace(rx, literal).
fn replace_inputs(reads: &[DecodedInst], call: Op, index: u8, limit: u8) -> Option<Inputs> {
    let callee = limit.checked_add(1)?;
    let (load, reads) = reads.split_last()?;
    let Op::LoadStr {
        dst: literal_reg,
        sid,
    } = load.op
    else {
        return None;
    };
    if std::env::var_os("IBEX_JIT_NO_REPLACE_SCAN").is_some()
        || std::env::var_os("IBEX_JIT_NO_UNREAD_REPLACE").is_some()
    {
        return None;
    }
    let literal = u16::try_from(sid).ok()?.checked_add(1)?;
    // Direct inputs may still have a separate method read.
    let method = |m: &DecodedInst| match m.op {
        Op::GetById { dst, obj, atom, .. } if dst == callee && obj == limit => Some(atom),
        _ => None,
    };
    let direct = |e: &DecodedInst, result, recv, arg, atom| {
        let Op::GetByVal { dst, obj, key } = e.op else {
            return None;
        };
        if dst != limit || key != index || arg != literal_reg {
            return None;
        }
        Some(Inputs {
            dst: result,
            array: obj,
            recv,
            arg,
            captured: None,
            source: 0,
            slot: 0,
            atom,
            literal,
        })
    };
    match (reads, call) {
        (
            [e],
            Op::CallProp2 {
                dst,
                obj,
                a0,
                a1,
                atom,
                ..
            },
        ) if obj == limit => direct(e, dst, a0, a1, atom),
        (
            [e, m],
            Op::CallThis2 {
                dst,
                callee: f,
                this_r,
                a0,
                a1,
            },
        ) if this_r == limit && f == callee => direct(e, dst, a0, a1, method(m)?),
        (
            [a, e, m, r],
            Op::CallThis2 {
                dst,
                callee: f,
                this_r,
                a0,
                a1,
            },
        ) if this_r == limit && f == callee && a1 == literal_reg => {
            let atom = method(m)?;
            let Op::LoadCell { dst: tmp, cell } = r.op else {
                return None;
            };
            if tmp != a0
                || e.op
                    != (Op::GetByVal {
                        dst: limit,
                        obj: callee,
                        key: index,
                    })
            {
                return None;
            }
            let (array, source, slot) = list_source(a.op, callee)?;
            Some(Inputs {
                dst,
                array,
                recv: cell,
                arg: a0,
                captured: Some(a1),
                source,
                slot,
                atom,
                literal,
            })
        }
        _ => None,
    }
}

fn one(view: ModuleView<'_>, body: &[DecodedInst]) -> Option<Scan> {
    let [header, test, exit, tail @ .., back] = body else {
        return None;
    };
    let (limit, count) = match header.op {
        Op::LoadI32 { dst, imm } => (dst, u16::try_from(imm).ok()?),
        Op::LoadI8 { dst, imm } => (dst, u16::try_from(imm).ok()?),
        _ => return None,
    };
    let Op::JLess {
        a: index,
        b,
        target,
    } = test.op
    else {
        return None;
    };
    let callee = limit.checked_add(1)?;
    // @ref LLP 0030.003#2 — the guard in scan establishes an integer
    // index, bounded by the unsigned 16-bit limit on every iteration.
    let (reads, call, compact) = match tail {
        [reads @ .., call, inc]
            if inc.op == (Op::IncDec { dst: index, old: index, delta: 1 }) =>
        {
            (reads, call, true)
        }
        [reads @ .., call, save, one, step]
            if save.op == (Op::Mov { dst: limit, src: index })
                && one.op == (Op::LoadI8 { dst: callee, imm: 1 })
                && step.op == (Op::CallBuiltin {
                    dst: index,
                    bid: BuiltinId::BigIntStep as u16,
                    base: limit,
                    argc: 2,
                }) =>
        {
            (reads, call, false)
        }
        _ => return None,
    };
    if count == 0
        || b != limit
        || target != reads.first()?.pc
        || exit.op != (Op::Jmp { target: back.pc + back.len })
        || back.op != (Op::Jmp { target: header.pc })
    {
        return None;
    }
    let Inputs {
        dst,
        array,
        recv,
        arg,
        captured,
        source,
        slot,
        atom,
        literal,
    } = if matches!(call.op, Op::CallThis1 { .. }) {
        exec_inputs(reads, call.op, index, limit)?
    } else {
        replace_inputs(reads, call.op, index, limit)?
    };
    let method = if literal == 0 { "exec" } else { "replace" };
    if view.string_to_rust(u32::from(atom))? != method {
        return None;
    }
    let mut used = RegSet::EMPTY;
    for r in [index, array, recv, limit, callee, arg, dst] {
        if used.contains(r) {
            return None;
        }
        used.insert(r);
    }
    if captured.is_some_and(|tmp| used.contains(tmp)) {
        return None;
    }
    // IncDec preserves the method register. An explicit GetById writes
    // it even when the array and RegExp come from direct registers.
    let explicit = matches!(call.op, Op::CallThis2 { .. });
    let flags = source | (u8::from(explicit) << 6) | (u8::from(compact) << 7);
    let outputs = u32::from_le_bytes([dst, captured.unwrap_or(0), flags, slot]);
    let [lo, hi] = count.to_le_bytes();
    let layout = u64::from_le_bytes([index, array, recv, limit, callee, arg, lo, hi]);
    // A nonzero upper half encodes a one-based replacement string ID.
    let names = u32::from(atom) | (u32::from(literal) << 16);
    Some(Scan {
        header: header.pc as u32,
        test: test.pc as u32,
        helper: ibex_vm::jit_rt::JitHelperId::RegExpScan,
        operand: call.pc as u32,
        layout,
        names,
        outputs,
    })
}

#[cfg(test)]
mod tests {
    use crate::arch::region_tests::{compare, compare_refill};
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{Vm, VmConfig};

    #[test]
    fn ignore_case_prefix_rejection_preserves_edges_and_fuel() {
        let bytes = compile_source(
            r##"
            const r = /abC[x-z]+/i, p = /#Q[0-9]/i;
            let sum = 0;
            for (let i = 0; i < 48; i++) {
                const lead = "a".repeat(i), s = lead + "AbcZ", miss = lead + "aBxz";
                if (r.test(miss) || miss.match(r) || miss.replace(r,"!") !== miss) throw 1;
                if (!r.test(s) || s.match(r)[0] !== "AbcZ" || s.replace(r,"!") !== lead + "!") throw 2;
                if (!p.test(lead + "#q7") || p.test(lead + "#x7")) throw 3;
                // Exercise each lane with trailing input, including a full
                // group of false candidates before the last matching lane.
                const tail = "a".repeat(17);
                if (r.exec(s + tail).index !== i || r.test(miss + tail)) throw 4;
                const pairs = "aB".repeat(i), tag = /@a[0-9]/i;
                if (r.exec(pairs + "AbcZ" + tail).index !== 2 * i) throw 5;
                if (tag.test("`A7".repeat(i + 8)) || !tag.test(lead + "@A7" + tail)) throw 6;
                sum += r.exec(s).index;
            }
            globalThis.result = sum;
        "##,
            &CompileOptions::default(),
        )
        .unwrap();
        let run = |jit| {
            let mut vm = Vm::new(VmConfig {
                lockdown: false,
                ..VmConfig::default()
            })
            .unwrap();
            if jit {
                install_runtime_jit(&mut vm, CompileConfig::default(), 4);
            }
            assert_eq!(!vm.state.jit_stubs.is_null(), jit);
            vm.run_module(bytes.clone()).unwrap();
            assert_eq!(vm.get_global("result").as_f64(), Some(1128.0));
            vm.fuel_spent()
        };
        assert_eq!(run(true), run(false));
    }

    #[test]
    fn discarded_exec_scans_preserve_fuel_across_refills() {
        let bytes = compile_source(
            r#"
            function walk(a, first, second) {
                for (var i = 0; i < 16400; i++) first.exec(a[i]);
                for (var i = 0; i < 18; i++) second.exec(a[i]);
                return i;
            }
            const a = new Array(16400).fill("milk");
            a[7] = "tea"; a[16] = ""; a[16384] = "tart";
            const r = /^tea/, s = /([a-z]*)([0-9]+)?(.*)/;
            r.lastIndex = 42;
            for (let j = 0; j < 3; j++) globalThis.result = walk(a,r,s) + r.lastIndex;
        "#,
            &CompileOptions::default(),
        )
        .unwrap();
        let run = |jit| {
            let mut vm = Vm::new(VmConfig {
                lockdown: false,
                ..VmConfig::default()
            })
            .unwrap();
            vm.heap.gc_stress = false;
            vm.state.gc_stress = 0;
            if jit {
                install_runtime_jit(&mut vm, CompileConfig::default(), 2);
            }
            vm.run_module(bytes.clone()).unwrap();
            assert_eq!(vm.get_global("result").as_f64(), Some(60.0));
            if jit {
                let table = vm.modules[0].jit_loops.as_ref().unwrap();
                // Both loops are long enough to retire after eight misses.
                assert_eq!(
                    table
                        .iter()
                        .filter(|e| e.entry.is_some() && e.misses == 0)
                        .count(),
                    2
                );
            }
            vm.fuel_spent()
        };
        assert_eq!(run(false), run(true));
    }

    #[test]
    fn retired_scan_keeps_later_required_byte_loops_reachable() {
        let bytes = compile_source(
            r#"
            function walk(a, first, indexed, literal, required) {
                for (var i = 0; i < 32; i++) first.exec(a[i]);
                for (var i = 0; i < 32; i++) indexed.exec(a[i]);
                for (var i = 0; i < 32; i++) literal.exec(a[i]);
                for (var i = 0; i < 32; i++) required.exec(a[i]);
                for (var i = 0; i < 32; i++) indexed.exec(a[i]);
                return i;
            }
            const a = new Array(32).fill("milk");
            a[1] = ""; a[20] = "é"; a[31] = "tea";
            const r = /^tea/, s = /x/g, t = /k/, u = /m[a-z]+/;
            for (let j = 0; j < 5; j++) globalThis.result = walk(a,r,s,t,u) + s.lastIndex;
            "#,
            &CompileOptions::default(),
        )
        .unwrap();
        let run = |jit| {
            let mut vm = Vm::new(VmConfig {
                lockdown: false,
                ..VmConfig::default()
            })
            .unwrap();
            vm.heap.gc_stress = false;
            vm.state.gc_stress = 0;
            if jit {
                install_runtime_jit(&mut vm, CompileConfig::default(), 2);
            }
            vm.run_module(bytes.clone()).unwrap();
            assert_eq!(vm.get_global("result").as_f64(), Some(32.0));
            if jit
                && std::env::var_os("IBEX_JIT_NO_SCAN_GROUP").is_none()
                && std::env::var_os("IBEX_JIT_NO_SECOND_REGION").is_none()
            {
                let module = &vm.modules[0];
                let table = module.jit_loops.as_ref().unwrap();
                let count = module.funcs.len();
                let mut slot = &table[count + 1];
                // Both retired entries must remain reachable through their
                // links, including when the final three probes run backwards.
                let expected = if std::env::var_os("IBEX_JIT_NO_REVERSE_TAIL").is_none() {
                    [true, false, false, true, true]
                } else {
                    [true, false, true, true, false]
                };
                for (i, live) in expected.into_iter().enumerate() {
                    assert_eq!(slot.entry.is_some(), live, "scan {i} at {}", slot.header);
                    assert_eq!(slot.misses, if live { 0 } else { 8 });
                    assert_eq!(slot.alternate == 0, i + 1 == expected.len());
                    if i + 1 == expected.len() {
                        break;
                    }
                    slot = &table[2 * count + usize::from(slot.alternate) - 1];
                }
                assert_eq!(table.len(), 2 * count + expected.len() - 1);
            }
            vm.fuel_spent()
        };
        assert_eq!(run(false), run(true));
    }

    #[test]
    fn bounded_sibling_scans_keep_both_ends_reachable() {
        let mut src = String::from("function walk(a,r,s) {");
        for i in 0..18 {
            // Periodic global matches retire regions. The last two loops
            // also exercise misses above the highest published header.
            let re = if i % 3 == 0 { "s" } else { "r" };
            src.push_str(&format!("for(var i=0;i<32;i++) {re}.exec(a[i]);"));
        }
        src.push_str(
            "return i; }
             const a = new Array(32).fill('milk'), r = /^tea/, s = /m/g;
             for (let j=0;j<4;j++) globalThis.result = walk(a,r,s) + s.lastIndex;",
        );
        let bytes = compile_source(&src, &CompileOptions::default()).unwrap();
        let run = |jit| {
            let mut vm = Vm::new(VmConfig {
                lockdown: false,
                ..VmConfig::default()
            })
            .unwrap();
            vm.heap.gc_stress = false;
            vm.state.gc_stress = 0;
            if jit {
                install_runtime_jit(&mut vm, CompileConfig::default(), 2);
            }
            vm.run_module(bytes.clone()).unwrap();
            assert_eq!(vm.get_global("result").as_f64(), Some(32.0));
            if jit
                && std::env::var_os("IBEX_JIT_NO_SCAN_GROUP").is_none()
                && std::env::var_os("IBEX_JIT_NO_SECOND_REGION").is_none()
            {
                let module = &vm.modules[0];
                let table = module.jit_loops.as_ref().unwrap();
                let count = module.funcs.len();
                let cap = if std::env::var_os("IBEX_JIT_NO_WIDE_SCAN").is_some() {
                    8
                } else {
                    16
                };
                assert_eq!(table.len(), 2 * count + cap - 1);
                let mut slot = &table[count + 1];
                let mut headers = Vec::new();
                for _ in 0..cap {
                    headers.push((slot.header, slot.entry.is_some()));
                    if slot.alternate == 0 {
                        break;
                    }
                    slot = &table[2 * count + usize::from(slot.alternate) - 1];
                }
                assert_eq!(slot.alternate, 0);
                assert_eq!(headers.len(), cap);
                let reverse = std::env::var_os("IBEX_JIT_NO_REVERSE_TAIL").is_none();
                assert!(headers[2..].windows(2).all(|p| (p[0].0 > p[1].0) == reverse));
                headers.sort_unstable();
                for (i, (_, live)) in headers.into_iter().enumerate() {
                    assert_eq!(live, i % 3 != 0, "scan {i}");
                }
            }
            vm.fuel_spent()
        };
        assert_eq!(run(false), run(true));
    }

    #[test]
    fn indexed_input_rechecks_the_slot_after_coercion() {
        compare(
            r#"
            function setup() {
                let rx = /^t/;
                function walk(box) {
                    for (var i = 0; i < 6; i++) rx.exec(box[1][i]);
                    return i;
                }
                const a = new Array(6).fill("milk"), box = [0,a];
                print(walk(box));
                let log = "";
                a[3] = {toString() {
                    rx = {exec: s => log += s};
                    Object.defineProperty(box, 1, {get() {
                        log += "!";
                        return [0,1,2,3,"t","u"];
                    }});
                    return "tea";
                }};
                print(walk(box), log);
            }
            setup();
            "#,
            false,
        );
    }

    #[test]
    fn discarded_replacements_preserve_wide_text_fuel_and_reset_last_index() {
        let bytes = compile_source(
            r#"
            function direct(a, r) {
                for (var i = 0; i < 32; i++) a[i].replace(r, "Z");
                return i;
            }
            function setup() {
                let r = /^q*|q*$/gu, a = new Array(32).fill("a‰😀q");
                function captured() {
                    for (var i = 0; i < 32; i++) a[i].replace(r, "");
                    return i;
                }
                a[6] = ""; a[10] = "qé"; a[29] = "a".repeat(90) + "‰";
                let n = 0;
                for (let j = 0; j < 4; j++) {
                    r.lastIndex = 42;
                    n += direct(a,r) + r.lastIndex;
                    r.lastIndex = 33;
                    n += captured() + r.lastIndex;
                }
                r = /x/; a = [];
                return n;
            }
            // Read-only captures occupy direct registers, but the
            // compiler still emits GetById followed by CallThis2.
            function immutable() {
                var r = /^q*|q*$/gu, a = new Array(32).fill("a‰😀q");
                function walk() {
                    for (var i = 0; i < 32; i++) a[i].replace(r, "");
                    return i;
                }
                walk(); // Reach the second-call compilation threshold.
                r.lastIndex = 99;
                return walk() + r.lastIndex;
            }
            globalThis.result = setup() + immutable();
            "#,
            &CompileOptions::default(),
        )
        .unwrap();
        let run = |jit| {
            let mut vm = Vm::new(VmConfig {
                lockdown: false,
                ..VmConfig::default()
            })
            .unwrap();
            vm.heap.gc_stress = false;
            vm.state.gc_stress = 0;
            if jit {
                install_runtime_jit(&mut vm, CompileConfig::default(), 2);
            }
            vm.run_module(bytes.clone()).unwrap();
            assert_eq!(vm.get_global("result").as_f64(), Some(288.0));
            if jit {
                let table = vm.modules[0].jit_loops.as_ref().unwrap();
                assert_eq!(
                    table
                        .iter()
                        .filter(|e| e.entry.is_some() && e.misses == 0)
                        .count(),
                    3
                );
            }
            vm.fuel_spent()
        };
        assert_eq!(run(false), run(true));
    }

    #[test]
    fn explicit_replace_resumes_before_a_custom_method() {
        compare_refill(
            r#"
            function setup() {
                var r = /^q*|q*$/gu, a = ["q", "é", "q", "q"];
                function walk() {
                    for (var i = 0; i < 4; i++) a[i].replace(r, "");
                    return i;
                }
                print(walk());
                a[2] = {replace(rx, sub) {
                    print(rx === r, rx.lastIndex, sub === "");
                    rx.lastIndex = 11;
                    a[3] = {replace(rx) { print(rx.lastIndex); }};
                }};
                r.lastIndex = 42;
                print(walk(), r.lastIndex);
            }
            setup();
            "#,
            Some(false),
            2,
            4096,
        );
    }

    #[test]
    fn replacements_resume_before_getters_and_dynamic_methods() {
        let start = r#"
            function walk(a,r) {
                for (var i = 0; i < 4; i++) a[i].replace(r, "");
                return i;
            }
            let a = ["tea","‰","abc","z"], r = /^t|$/g, log = "";
            print(walk(a,r)); r.lastIndex = 19;
        "#;
        for change in [
            r#"a[2] = {replace(x,y) {log += x.lastIndex; x.lastIndex = 6;}};"#,
            r#"Object.defineProperty(a,2,{get(){log += r.lastIndex; return "t";}});"#,
            r#"const f = String.prototype.replace;
               Object.defineProperty(String.prototype,"replace",{get(){log += "!"; return f;}});"#,
            r#"r.exec = function(){log += "x"; return null;};"#,
            r#"a[2] = {get replace(){throw 42;}};"#,
        ] {
            // The flat replacement matcher restarts after fuel exhaustion.
            // Keep tiny initial grants but let the retried call finish.
            compare_refill(
                &format!(
                    "{start}{change}try{{print(walk(a,r))}}catch(e){{print(e)}}print(log,r.lastIndex);"
                ),
                Some(false),
                2,
                4096,
            );
        }
    }

    #[test]
    fn captured_inputs_can_change_during_coercion() {
        compare(
            r#"
            function setup() {
                let a = new Array(6).fill("milk"), rx = /^t/;
                function walk() {
                    for (var i = 0; i < 6; i++) rx.exec(a[i]);
                    return i;
                }
                print(walk());
                let log = "";
                a[3] = {toString() {
                    rx = {exec: s => log += s};
                    a = [0,1,2,3,"t","u"];
                    return "tea";
                }};
                print(walk(), log);
            }
            setup();
        "#,
            false,
        );
    }

    #[test]
    fn resume_before_observable_inputs_and_replaced_exec() {
        let start = r#"
          function walk(r, a) {
            for (var i = 0; i < 6; i++) r.exec(a[i]);
            return i;
          }
          let count=0; const a=["","q","read","q","é","q"], r=/^r/;
          print(walk(r,a));
        "#;
        for change in [
            r#"a[3]={toString(){count++; r.exec=()=>count++; return "r"}};"#,
            r#"a[3]={toString(){count++; throw 42}};"#,
            r#"delete a[3];Object.defineProperty(Array.prototype,3,{get(){count++;return "r"}});"#,
            r#"const exec=r.exec;Object.defineProperty(RegExp.prototype,"exec",{get(){count++;return exec}});"#,
            r#"RegExp.prototype.exec=()=>count++;"#,
            r#"r.lastIndex={valueOf(){count++; return 0}};"#,
        ] {
            compare(
                &format!("{start}{change}try{{print(walk(r,a))}}catch(e){{print(e)}}print(count);"),
                false,
            );
        }
    }
}
