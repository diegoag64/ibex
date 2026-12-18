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
