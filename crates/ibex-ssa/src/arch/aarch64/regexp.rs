//! @ref LLP 0032.003#2.3 — same-frame scans resume through the backedge dispatcher.
use super::*;
use crate::arch::regexp_scan::Scan;

pub(crate) fn emit(id: u32, scan: Scan) -> Option<CompiledCode> {
    emit_scan(id, scan.helper, scan.header, scan.test, |a| {
        a.mov_imm64(2, scan.layout);
        a.mov_imm64(3, u64::from(scan.operand));
        a.mov_imm64(4, u64::from(scan.names));
        a.mov_imm64(5, u64::from(scan.outputs));
    })
}

// @ref LLP 0032.003#2.3 — only a taken backedge pays an entry tick.
// Execute LoadTrue before inspecting the iterator. A failed or partial scan
// replays just this constant store before the original iterator step.
#[cfg(target_os = "macos")]
pub(crate) fn key_filter(
    id: u32,
    code: &[ibex_bc::decode::DecodedInst],
    pc: u32,
) -> Option<(u32, CompiledCode)> {
    let head = code.binary_search_by_key(&(pc as usize), |d| d.pc).ok()?;
    if !matches!(code[head].op, ibex_bc::decode::DecodedOp::LoadTrue(_)) {
        return None;
    }
    let scan = crate::arch::key_filter::recognize(code, head + 1)?;
    if std::env::var_os("IBEX_JIT_NO_KEY_FILTER").is_some() {
        return None;
    }
    let accept = code[scan.accept].pc as u32;
    let body = emit_scan(id, JitHelperId::FilterKeys, pc, accept, |a| {
        a.ldr_x(1, 1, FP_OFF_REGS as u32);
        a.mov_imm64(X_SCR0, VAL_ETAG_TRUE);
        a.str_x(X_SCR0, 1, u32::from(scan.outputs as u8) * 8);
        a.mov_imm64(2, scan.inputs);
        a.mov_imm64(3, scan.outputs);
    })?;
    Some((pc, body))
}

// @ref LLP 0032.003#2.3 — only enter at the sampled, verified backedge.
#[cfg(target_os = "macos")]
pub(crate) fn append(
    vm: &ibex_vm::vm::Vm,
    module: u32,
    id: u32,
    code: &[ibex_bc::decode::DecodedInst],
    pc: u32,
) -> Option<(u32, CompiledCode)> {
    use crate::arch::append::{Step, accumulator, method_id, select};
    use ibex_bc::decode::DecodedOp as Op;
    let pos = code.binary_search_by_key(&(pc as usize), |d| d.pc).ok()?;
    let tail = &code[pos..];
    if !matches!(tail[0].op, Op::GetLength { .. }) {
        return None;
    }
    let back = tail.iter().take(11).position(
        |d| matches!(d.op, Op::Jmp { target } | Op::Jmp32 { target } if target == pc as usize),
    )?;
    let scan = select(&tail[..=back])?;
    if std::env::var_os("IBEX_JIT_NO_APPEND").is_some() {
        return None;
    }
    let child = method_id(vm, module, id, scan.recv, scan.ic)?;
    let (_, body) = crate::arch::leaf::verified_leaf(vm, module, child)?;
    let leaf = accumulator(&body)?;
    let layout = u64::from_le_bytes([
        scan.array,
        scan.index,
        scan.len,
        scan.skip as u8,
        scan.recv,
        scan.callee,
        scan.arg,
        scan.out,
    ]);
    let postfix = match scan.step {
        Step::Unit => 0,
        Step::Postfix(base) => u64::from(base) + 1,
    };
    let target = u64::from(child)
        | (u64::from(scan.atom) << 32)
        | (u64::from(scan.ic) << 48)
        | (u64::from(leaf.capture) << 56);
    let body = emit_scan(
        id,
        JitHelperId::AppendMethod,
        scan.header as u32,
        scan.back as u32,
        |a| {
            a.mov_imm64(2, layout);
            a.mov_imm64(3, target);
            a.mov_imm64(4, leaf.result);
            a.mov_imm64(5, postfix);
        },
    )?;
    Some((pc, body))
}

fn emit_scan(
    id: u32,
    helper: JitHelperId,
    header: u32,
    resume: u32,
    args: impl FnOnce(&mut Arm64Asm<'_>),
) -> Option<CompiledCode> {
    let mut buf = CodeBuf::new();
    let done = buf.new_label();
    let mut a = Arm64Asm::new(&mut buf);
    // x0 and x1 already hold the VM and frame. Save the dispatcher's
    // output pointer before reusing x2 for the packed register layout.
    a.stp_x_pre(X_FP_REG, X_LR, X_SP, -16);
    a.add_x_imm(X_FP_REG, X_SP, 0);
    a.stp_x_pre(2, 0, X_SP, -16);
    args(&mut a);
    a.ldr_x(X_TMP, 0, VM_OFF_JIT_HELPERS as u32);
    a.ldr_x(X_TMP, X_TMP, helper as u32 * 8);
    a.blr(X_TMP);
    a.ldp_x_post(2, 3, X_SP, 16);
    a.ldp_x_post(X_FP_REG, X_LR, X_SP, 16);

    a.mov_imm64(X_SCR0, u64::from(resume));
    a.cmp_w_imm(0, 0);
    a.b_cond(ArmCond::Ne, done);
    a.mov_imm64(X_SCR0, u64::from(header));
    a.buf.bind(done);
    a.str_x(X_SCR0, 2, 0);
    // The cell barrier can fail. A nonzero status takes precedence over resume.
    a.ldr_w(0, 3, VM_OFF_STATUS as u32);
    a.ret();
    let (bytes, hot_len) = buf.finish().ok()?;
    Some(CompiledCode {
        arch: TargetArch::Aarch64,
        fn_id: id,
        bytes,
        hot_len,
        num_root_slots: 0,
        deopt_stubs: 0,
    })
}

// @ref LLP 0032.003#2.3 — pack up to four invariant comparisons and four
// constant outputs as register / immediate pairs. Zero ends either list.
#[cfg(target_os = "macos")]
fn constants(values: impl IntoIterator<Item = (u8, u64)>) -> Option<u64> {
    let mut bytes = [0; 8];
    for (i, (reg, bits)) in values.into_iter().enumerate() {
        let kind = match bits {
            VAL_ETAG_UNDEFINED => 1,
            VAL_ETAG_NULL => 2,
            VAL_ETAG_FALSE => 3,
            VAL_ETAG_TRUE => 4,
            _ => return None,
        };
        bytes
            .get_mut(i * 2..i * 2 + 2)?
            .copy_from_slice(&[reg, kind]);
    }
    Some(u64::from_le_bytes(bytes))
}

#[cfg(target_os = "macos")]
pub(crate) fn nullish(
    id: u32,
    code: &[ibex_bc::decode::DecodedInst],
    sampled_pc: Option<u32>,
    nregs: u16,
) -> Option<(u32, CompiledCode)> {
    use crate::arch::array_scan::{select, trace};
    use ibex_bc::decode::DecodedOp as Op;
    for (end, jump) in code.iter().enumerate() {
        let (Op::Jmp { target } | Op::Jmp32 { target }) = jump.op else {
            continue;
        };
        if target == 0 || target >= jump.pc || sampled_pc.is_some_and(|pc| pc as usize != target) {
            continue;
        }
        let start = code.binary_search_by_key(&target, |d| d.pc).ok()?;
        let Some(scan) = select(&code[start..=end], nregs) else {
            continue;
        };
        let Some(path) = trace(&scan) else { continue };
        if std::env::var_os("IBEX_JIT_NO_NULLISH_SCAN").is_some() {
            return None;
        }
        let guards = constants(path.different)?;
        let writes = constants(
            path.outputs
                .into_iter()
                .enumerate()
                .filter_map(|(i, v)| Some((i as u8, v?))),
        )?;
        let mut layout = [scan.array, scan.index, scan.length, 0, 0, 0, 0, 0];
        for (pair, (base, small)) in layout[4..]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(path.reads)
        {
            *pair = [scan.bases[base], small as u8];
        }
        let header = target as u32;
        let body = emit_scan(id, JitHelperId::NullishScan, header, jump.pc as u32, |a| {
            a.ldr_x(1, 1, FP_OFF_REGS as u32);
            a.mov_imm64(2, u64::from_le_bytes(layout));
            a.mov_imm64(3, guards);
            a.mov_imm64(4, writes);
        })?;
        return Some((header, body));
    }
    None
}

// @ref LLP 0032.003#2.3 — a forward entry after the index initializer
// leaves the already committed one in place on either exit.
#[cfg(target_os = "macos")]
pub(crate) fn prefix(
    id: u32,
    code: &[ibex_bc::decode::DecodedInst],
) -> Option<(u32, CompiledCode)> {
    use ibex_bc::Opcode;
    for (pos, pair) in code.windows(2).enumerate() {
        if pair[0].opcode != Opcode::LoadOne || pair[1].opcode != Opcode::Jmp8 {
            continue;
        }
        let Some((args, exit)) = crate::arch::key_filter::prefix(code, pos + 1) else {
            continue;
        };
        let pc = pair[1].pc as u32;
        let done = code[exit].pc as u32;
        let body = emit_scan(id, JitHelperId::ComparePrefix, pc, done, |a| {
            a.ldr_x(1, 1, FP_OFF_REGS as u32);
            a.mov_imm64(2, args);
        })?;
        return Some((pc, body));
    }
    None
}

// @ref LLP 0032.003#2.3 — the forward entry resumes at the first key
// lookup on a miss. Decode liveness only for a matching pair of calls.
#[cfg(target_os = "macos")]
pub(crate) fn compare_records(
    id: u32,
    view: &ibex_bc::format::ModuleView<'_>,
    code: &[ibex_bc::decode::DecodedInst],
) -> Option<(u32, CompiledCode)> {
    let (pc, fields, extra, exit) = record_scan(id, view, code)?;
    let compiled = emit_scan(id, JitHelperId::RecordCompare, pc, exit, |a| {
        a.mov_imm64(2, fields);
        a.mov_imm64(3, extra);
    })?;
    Some((pc, compiled))
}

#[cfg(target_os = "macos")]
pub(crate) fn record_scan(
    id: u32,
    view: &ibex_bc::format::ModuleView<'_>,
    code: &[ibex_bc::decode::DecodedInst],
) -> Option<(u32, u64, u64, u32)> {
    use ibex_bc::{Opcode, decode::DecodedOp::*};
    if !(30..=256).contains(&code.len()) {
        return None;
    }
    let mut analysis = None;
    for d in code {
        let JStrictEq { target, .. } = d.op else {
            continue;
        };
        if target <= d.pc {
            continue;
        }
        let start = code.binary_search_by_key(&target, |x| x.pc).ok()?;
        if code[start].opcode != Opcode::GetGlobalById8
            || !code[start + 1..]
                .iter()
                .take(6)
                .any(|x| matches!(x.op, GetGlobalById { .. }))
        {
            continue;
        }
        let fa = analysis
            .get_or_insert_with(|| ibex_aot::analyze::analyze_function(view, id).ok())
            .as_ref()?;
        let Some((fields, extra, exit)) = ibex_aot::record_comparison(fa, start) else {
            continue;
        };
        if !ibex_bc::decode::distinct_inline_caches(view.function_code(&fa.meta)?, code)
            || std::env::var_os("IBEX_JIT_NO_RECORD_COMPARE").is_some()
        {
            return None;
        }
        let pc = target.try_into().ok()?;
        return Some((pc, fields, extra, exit));
    }
    None
}

#[cfg(all(test, target_arch = "aarch64", target_os = "macos"))]
#[test]
fn comparing_records_rechecks_keys_and_observes_accessor_effects() {
    // All headers use the same forward join. Leave enough plain pairs
    // to distinguish a successful scan from eight consecutive misses.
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
        for (let i=0; i<28; ++i) print(count(a,b));
        b.data.x = a.data.x;
        print(count(a,b));
        a.data.z = NaN;
        print(count(a,a));
        b.tag = 1;
        print(count(a,b));
        b.tag = 0;
        delete b.data.z;
        print(count(a,b));
        let reads = 0;
        let c = {tag:0, get data(){++reads; return a.data}};
        print(count(c,a),reads);
        const keys = Object.keys;
        Object.keys = function(x){++reads; return keys(x)};
        print(count(a,a),reads);
        Object.keys = keys;
        print(count(a,a));
    "#;
    let enabled = [
        "IBEX_JIT_NO_RECORD_COMPARE",
        "IBEX_JIT_NO_REGIONS",
        "IBEX_JIT_NO_BASELINE",
    ]
    .iter()
    .all(|key| std::env::var_os(key).is_none());
    crate::arch::region_tests::compare_pauses(src, None, 2, 17, true);
    if enabled {
        use ibex_compile::{CompileOptions, compile_source};
        use ibex_vm::{RunOutcome, Vm, VmConfig};
        let bc = compile_source(src, &CompileOptions::default()).unwrap();
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            ..VmConfig::default()
        })
        .unwrap();
        vm.heap.gc_stress = false;
        vm.state.gc_stress = 0;
        crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 2);
        assert!(matches!(
            vm.run_module_stepped(bc).unwrap(),
            RunOutcome::Completed(_)
        ));
        let table = vm.modules[0]
            .jit_loops
            .as_ref()
            .expect("compiled comparison");
        assert!(table[1].entry.is_some());
        assert_eq!(table[1].misses, 0);
    }
}
