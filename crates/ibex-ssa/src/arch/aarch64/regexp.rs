//! @ref LLP 0032.003#2.3 — same-frame RegExp scans resume through the backedge dispatcher.
use super::*;
use crate::arch::regexp_scan::Scan;

pub(crate) fn emit(id: u32, scan: Scan) -> Option<CompiledCode> {
    let mut buf = CodeBuf::new();
    let done = buf.new_label();
    let mut a = Arm64Asm::new(&mut buf);
    // x0 and x1 already hold the VM and frame. Save the dispatcher's
    // output pointer before reusing x2 for the packed register layout.
    a.stp_x_pre(X_FP_REG, X_LR, X_SP, -16);
    a.add_x_imm(X_FP_REG, X_SP, 0);
    a.stp_x_pre(2, X_ZR, X_SP, -16);
    a.mov_imm64(2, scan.layout);
    a.mov_imm64(3, u64::from(scan.call));
    a.mov_imm64(4, u64::from(scan.names));
    a.mov_imm64(5, u64::from(scan.outputs));
    a.ldr_x(X_TMP, 0, VM_OFF_JIT_HELPERS as u32);
    a.ldr_x(X_TMP, X_TMP, JitHelperId::RegExpScan as u32 * 8);
    a.blr(X_TMP);
    a.ldp_x_post(2, X_ZR, X_SP, 16);
    a.ldp_x_post(X_FP_REG, X_LR, X_SP, 16);

    // A nonempty prefix has also executed the next header's bound load.
    // On a miss nothing changed. Replay the header without another tick.
    a.mov_imm64(X_SCR0, u64::from(scan.test));
    a.cmp_w_imm(0, 0);
    a.b_cond(ArmCond::Ne, done);
    a.mov_imm64(X_SCR0, u64::from(scan.header));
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
