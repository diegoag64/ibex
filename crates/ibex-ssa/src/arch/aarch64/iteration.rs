//! @ref LLP 0032.003#2.2 — no JavaScript and no collection between a
//! successful iterator probe and the write to its destination.
use super::*;
use ibex_vm::builtins::BuiltinId;

pub(super) fn calls() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("IBEX_JIT_NO_ARM_ITERATOR_CALLS").is_none())
}

impl Arm64Emitter<'_> {
    pub(super) fn iterator_method(
        &mut self,
        dst: ValId,
        obj: ValId,
        atom: u16,
        ic: u8,
        key: Option<ValId>,
        deopt: u32,
    ) {
        // Preserve the cold exit policy for calls that previously went
        // straight to dispatch so a different method cannot retire the loop.
        let miss = if key.is_some() {
            self.exit_stub(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP)
        } else {
            self.alloc_deopt_stub(deopt)
        };
        self.probe_field(obj, atom, ic, miss);
        let mut a = Arm64Asm::new(&mut self.buf);
        // Read the live property every time. A getter or replacement
        // closure must run in the interpreter at the original call.
        a.ldr_x(2, X_SP, 0);
        a.mov_imm64(9, VAL_PTAG_MASK);
        a.and_x(10, 2, 9);
        a.mov_imm64(9, VAL_PTAG_OBJECT);
        a.cmp_x(10, 9);
        a.b_cond(ArmCond::Ne, miss);
        a.mov_w(2, 2);
        a.add_x(10, X_CAGE, 2);
        a.ldrb_w(9, 10, 0);
        a.cmp_w_imm(9, CELL_NATIVE_FN as u32);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(2, 10, 4);
        let call = a.buf.new_label();
        if let Some(key) = key {
            for bid in [BuiltinId::MapGet, BuiltinId::MapHas] {
                a.cmp_w_imm(2, bid as u32);
                a.b_cond(ArmCond::Eq, call);
            }
            a.cmp_w_imm(2, BuiltinId::SetHas as u32);
            a.b_cond(ArmCond::Ne, miss);
            a.buf.bind(call);
            self.load_gp(3, obj);
            // The first two scratch words below the spills hold the result
            // and argument. Lookup cannot collect or invoke guest code.
            self.load_gp(4, key);
            let mut a = Arm64Asm::new(&mut self.buf);
            a.str_x(4, X_SP, 8);
            a.add_x_imm(4, X_SP, 8);
            a.mov_imm64(5, 1);
            #[cfg(test)]
            EMITTED.set(EMITTED.get() | 8);
        } else {
            for bid in [
                BuiltinId::MapKeys,
                BuiltinId::MapValues,
                BuiltinId::MapEntries,
                BuiltinId::SetValues,
            ] {
                a.cmp_w_imm(2, bid as u32);
                a.b_cond(ArmCond::Eq, call);
            }
            a.cmp_w_imm(2, BuiltinId::ArrayValues as u32);
            a.b_cond(ArmCond::Ne, miss);
            a.buf.bind(call);
            self.load_gp(3, obj);
            let mut a = Arm64Asm::new(&mut self.buf);
            a.mov_x(4, X_ZR);
            a.mov_w(5, X_ZR);
        }
        self.iterator_result(dst, JitHelperId::TryCallNativeFast, 6, miss);
    }

    // @ref LLP 0032.003#2.2 — no conversions or collection on a miss.
    pub(super) fn iterator_add(&mut self, dst: ValId, lhs: ValId, rhs: ValId, deopt: u32) {
        let miss = self.exit_stub(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP);
        self.load_gp(2, lhs);
        self.load_gp(3, rhs);
        self.iterator_result(dst, JitHelperId::TryAddStrFast, 4, miss);
    }

    pub(super) fn open_iterator(&mut self, dst: ValId, src: ValId, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        self.load_gp(2, src);
        self.iterator_result(dst, JitHelperId::TryIterOpen, 3, miss);
    }

    pub(super) fn step_iterator(&mut self, dst: ValId, iter: ValId, next: ValId, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        self.load_gp(2, iter);
        self.load_gp(3, next);
        self.iterator_result(dst, JitHelperId::TryIterNextRaw, 4, miss);
    }

    fn iterator_result(&mut self, dst: ValId, id: JitHelperId, out: u32, miss: Label) {
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_x(0, X_VM);
        a.mov_x(1, X_CAGE);
        a.add_x_imm(out, X_SP, 0);
        #[cfg(test)]
        EMITTED.set(
            EMITTED.get()
                | match id {
                    JitHelperId::TryCallNativeFast => 1,
                    JitHelperId::TryIterOpen => 2,
                    JitHelperId::TryIterNextRaw => 4,
                    JitHelperId::TryAddStrFast => 16,
                    _ => unreachable!(),
                },
        );
        self.emit_call_helper(id);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cbz_w(0, miss);
        if matches!(id, JitHelperId::TryIterNextRaw) {
            // Exhaustion does not write the output word. The existing
            // branch tests the internal empty sentinel, not undefined.
            let value = a.buf.new_label();
            let done = a.buf.new_label();
            a.cmp_w_imm(0, 1);
            a.b_cond(ArmCond::Eq, value);
            a.mov_imm64(9, VAL_ETAG_EMPTY);
            a.b(done);
            a.buf.bind(value);
            a.ldr_x(9, X_SP, 0);
            a.buf.bind(done);
        } else {
            a.ldr_x(9, X_SP, 0);
        }
        self.store_gp(dst, 9);
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static EMITTED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}
