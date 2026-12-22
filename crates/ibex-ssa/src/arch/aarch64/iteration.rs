//! @ref LLP 0032.003#2.2 — no JavaScript and no collection between a
//! successful iterator probe and the write to its destination.
use super::*;
use ibex_vm::builtins::BuiltinId;

pub(super) fn calls() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("IBEX_JIT_NO_ARM_ITERATOR_CALLS").is_none())
}

// @ref LLP 0032.003#2.3 — X3 holds the receiver and X4 the first live
// cache entry. Return the current method cell in X10 for the native check.
fn map_method(a: &mut Arm64Asm<'_>, ordinary: Label) {
    const { assert!(SV_TAG_OBJECT == 0 && SV_TAG_MASK == 7) }
    a.cmp_pointer_tag(3, 10, VAL_PTAG_OBJECT);
    a.b_cond(ArmCond::Ne, ordinary);
    a.add_x_uxtw(10, X_CAGE, 3);
    a.ldrb_w(9, 10, 0);
    a.cmp_w_imm(9, CELL_MAP as u32);
    a.b_cond(ArmCond::Ne, ordinary);
    a.ldr_w(9, 4, PIC_OFF_SHAPE_ID as u32);
    a.cmp_w_const(9, 11, C_SYNTH_SHAPE_MAP);
    a.b_cond(ArmCond::Ne, ordinary);
    a.ldr_w(9, 10, COL_OFF_PROPS as u32);
    a.cbnz_w(9, ordinary);
    a.ldr_w(10, 10, COL_OFF_PROTO as u32);
    a.cbz_w(10, ordinary);
    a.ldr_w(9, X_VM, VM_OFF_MAP_PROTO as u32);
    a.cmp_w(9, 10);
    a.b_cond(ArmCond::Ne, ordinary);
    a.ldr_w(9, 4, PIC_OFF_AUX_U32 as u32);
    a.cmp_w(9, 10);
    a.b_cond(ArmCond::Ne, ordinary);
    a.ldr_w(9, X_VM, VM_OFF_PROTO_EPOCH as u32);
    a.lsl_w_imm(9, 9, 8);
    a.add_x_imm(9, 9, C_PIC_PROTO_INLINE);
    a.ldr_w(11, 4, PIC_OFF_KIND_EPOCH as u32);
    a.cmp_w(9, 11);
    a.b_cond(ArmCond::Ne, ordinary);
    a.add_x(10, X_CAGE, 10);
    a.ldr_w(9, 4, PIC_OFF_SLOT as u32);
    a.ldrh_w(11, 10, 2);
    a.cmp_w(9, 11);
    a.b_cond(ArmCond::Cs, ordinary);
    a.add_x_lsl(10, 10, 9, 2);
    a.ldr_w(2, 10, OBJ_OFF_SLOTS as u32);
    a.cbz_w(2, ordinary);
    a.and_w_low_three(9, 2);
    a.cbnz_w(9, ordinary);
    a.add_x(10, X_CAGE, 2);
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
        let direct = self.method_pic(ic);
        let method = self.buf.new_label();
        if direct {
            let ordinary = self.buf.new_label();
            self.load_gp(3, obj);
            self.load_pic(4, ic);
            map_method(&mut Arm64Asm::new(&mut self.buf), ordinary);
            self.buf.set_section(Section::Far);
            self.buf.bind(ordinary);
        }
        self.probe_field(obj, atom, ic, miss);
        let mut a = Arm64Asm::new(&mut self.buf);
        // Read the live property every time. A getter or replacement
        // closure must run in the interpreter at the original call.
        a.ldr_x(2, X_SP, 0);
        a.cmp_pointer_tag(2, 9, VAL_PTAG_OBJECT);
        a.b_cond(ArmCond::Ne, miss);
        a.add_x_uxtw(10, X_CAGE, 2);
        if direct {
            a.b(method);
            a.buf.set_section(Section::Hot);
        }
        a.buf.bind(method);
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
            // @ref LLP 0032.003#2.3 — the lookup rechecks any slot hint
            // against the live key. Pack the native ID and argc in w4.
            a.lsl_w_imm(4, 2, 16);
            a.add_x_imm(4, 4, 1);
            self.load_gp(2, obj);
            self.load_gp(3, key);
            let mut a = Arm64Asm::new(&mut self.buf);
            // Use separate scratch words for the key and result.
            a.str_x(3, X_SP, 8);
            a.add_x_imm(3, X_SP, 8);
            self.iterator_result(dst, JitHelperId::TryCollLookup, 5, miss);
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
            self.iterator_result(dst, JitHelperId::TryCallNativeFast, 6, miss);
        }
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
                    JitHelperId::TryCollLookup => 8,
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

#[cfg(test)]
#[test]
fn iterated_keys_use_live_entries_and_compare_string_contents() {
    use super::packed::tests::run;

    let src = r#"
        function walk(m, stop) {
            var n = 0;
            for (var k of m.keys()) {
                if (k === stop) break;
                n = (n * 7 + m.get(k)) | 0;
            }
            return n;
        }
        var m = new Map([["ab",1],["ac",2],["long",3],["",4]]);
        var s = 0;
        for (var j = 0; j < 64; ++j) s += walk(m, "");
        print(s, walk(m, ["a", "c"].join("")), walk(m, 0));
        m.delete("ac"); m.set("ac", 9);
        print(walk(m, "ax"), walk(m, "ac"));
        m.clear();
        m.set(-0, 7); m.set(NaN, 5); m.set(1n, 4); m.set("é", 2);
        print(walk(m, 1n), walk(m, NaN), walk(m, "e"));
    "#;
    for step in [3, 19, 53, u64::MAX] {
        let expected = run(src, step, false);
        assert!(!expected.0.is_empty());
        assert_eq!(run(src, step, true), expected, "step {step}");
    }
}
