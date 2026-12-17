//! @ref LLP 0032.003#2.2 — strict equality and truth tests on live tagged values.
use super::*;

fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("IBEX_JIT_NO_ARM_TAG_TESTS").is_none())
}

// @ref LLP 0001#3.1 — the two tags requiring a payload comparison
// occupy exactly one prefix. All other non-numbers compare by identity.
fn string_or_bigint(a: &mut Arm64Asm<'_>) {
    const {
        assert!(VAL_PTAG_MASK == 0xffff << 48);
        assert!(VAL_PTAG_STRING == 0xfffc << 48);
        assert!(VAL_PTAG_BIGINT == 0xfffd << 48);
    }
    a.lsr_x_imm(X_SCR0, 1, 49);
    a.mov_imm64(X_SCR1, VAL_PTAG_STRING >> 49);
    a.cmp_x(X_SCR0, X_SCR1);
}

impl Arm64Emitter<'_> {
    // Both operands are live in x1 and x2 until the helper call.
    pub(super) fn direct_eq(&mut self, lhs: ValId, rhs: ValId, negate: bool) -> bool {
        let ops = [&self.hir.inst(lhs).op, &self.hir.inst(rhs).op];
        let mut a = Arm64Asm::new(&mut self.buf);
        if ops.iter().any(|op| {
            matches!(
                op,
                HirOp::BoxBool(_)
                    | HirOp::ConstTagged(
                        VAL_ETAG_NULL
                            | VAL_ETAG_UNDEFINED
                            | VAL_ETAG_EMPTY
                            | VAL_ETAG_FALSE
                            | VAL_ETAG_TRUE
                    )
            )
        }) {
            a.cmp_x(1, 2);
            #[cfg(test)]
            EQ_EMITTED.set(EQ_EMITTED.get() | 1);
        } else if ops.iter().any(|op| matches!(op, HirOp::BoxF64(_))) {
            compare_numbers(&mut a);
            #[cfg(test)]
            EQ_EMITTED.set(EQ_EMITTED.get() | 2);
        } else if enabled() {
            // A raw match alone would equate NaNs and miss opposite signed zeros.
            let number = a.buf.new_label();
            let done = a.buf.new_label();
            a.mov_imm64(X_SCR0, VAL_FIRST_TAG_BITS);
            a.cmp_x(1, X_SCR0);
            a.b_cond(ArmCond::Cc, number);
            a.cmp_x(1, 2);
            a.b_cond(ArmCond::Eq, done);
            string_or_bigint(&mut a);
            a.b_cond(ArmCond::Ne, done);
            a.mov_x(0, X_VM);
            self.emit_call_helper(JitHelperId::SlowStrictEq);
            let mut a = Arm64Asm::new(&mut self.buf);
            a.cmp_w_imm(0, 1);
            a.b(done);
            a.buf.bind(number);
            compare_numbers(&mut a);
            a.buf.bind(done);
        } else {
            return false;
        }
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cset_w(0, if negate { ArmCond::Ne } else { ArmCond::Eq });
        true
    }

    pub(super) fn direct_truth(&mut self) -> bool {
        if !enabled() {
            return false;
        }
        // Excluding numbers, strings and BigInts leaves Empty, undefined,
        // null and false on one side of the tag boundary, all truthy values above.
        const {
            assert!(VAL_FIRST_TAG_BITS == VAL_ETAG_EMPTY);
            assert!(VAL_ETAG_EMPTY < VAL_ETAG_UNDEFINED && VAL_ETAG_UNDEFINED < VAL_ETAG_NULL);
            assert!(VAL_ETAG_NULL < VAL_ETAG_FALSE && VAL_ETAG_FALSE < VAL_ETAG_TRUE);
            assert!(VAL_ETAG_TRUE < VAL_ETAG_SYMBOL && VAL_ETAG_TRUE < VAL_PTAG_OBJECT);
        }
        let mut a = Arm64Asm::new(&mut self.buf);
        let slow = a.buf.new_label();
        let done = a.buf.new_label();
        a.mov_imm64(X_SCR0, VAL_FIRST_TAG_BITS);
        a.cmp_x(1, X_SCR0);
        a.b_cond(ArmCond::Cc, slow);
        string_or_bigint(&mut a);
        a.b_cond(ArmCond::Eq, slow);
        a.mov_imm64(X_SCR0, VAL_ETAG_FALSE);
        a.cmp_x(1, X_SCR0);
        a.cset_w(0, ArmCond::Hi);
        a.buf.bind(done);
        a.buf.set_section(Section::Far);
        a.buf.bind(slow);
        a.mov_x(0, X_VM);
        self.emit_call_helper(JitHelperId::SlowToBool);
        Arm64Asm::new(&mut self.buf).b(done);
        self.buf.set_section(Section::Hot);
        true
    }
}

// With one known number FCMP also rejects every tag, since each is a NaN.
fn compare_numbers(a: &mut Arm64Asm<'_>) {
    a.fmov_d_x(D_SCR0, 1);
    a.fmov_d_x(D_SCR1, 2);
    a.fcmp_d(D_SCR0, D_SCR1);
}
