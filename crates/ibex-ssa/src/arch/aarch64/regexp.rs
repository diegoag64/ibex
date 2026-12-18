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

// @ref LLP 0032.003#2.3 — the backedge has paid for the first iteration.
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
    a.stp_x_pre(2, X_ZR, X_SP, -16);
    args(&mut a);
    a.ldr_x(X_TMP, 0, VM_OFF_JIT_HELPERS as u32);
    a.ldr_x(X_TMP, X_TMP, helper as u32 * 8);
    a.blr(X_TMP);
    a.ldp_x_post(2, X_ZR, X_SP, 16);
    a.ldp_x_post(X_FP_REG, X_LR, X_SP, 16);

    a.mov_imm64(X_SCR0, u64::from(resume));
    a.cmp_w_imm(0, 0);
    a.b_cond(ArmCond::Ne, done);
    a.mov_imm64(X_SCR0, u64::from(header));
    a.buf.bind(done);
    a.str_x(X_SCR0, 2, 0);
    a.movz_x(0, 0, 0);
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
