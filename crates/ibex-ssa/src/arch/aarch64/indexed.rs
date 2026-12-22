//! @ref LLP 0032.001#2.3 — checked indexed access and compact array writes.
use super::*;

pub(super) fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("IBEX_JIT_NO_ARM_INDEXED").is_none())
}

// @ref LLP 0032.002#2.1 — keep the guest frame protocol for a call
// whose result is added into an indexed output.
pub(super) fn adds_call_result(hir: &HirFunction) -> bool {
    enabled() && !hir.has_exc_handlers && hir.insts.iter().any(|i| {
        let HirOp::PutByVal { val, .. } = i.op else { return false };
        let HirOp::TaggedAdd { a, b, can_speculate: true, .. } = hir.inst(val).op else { return false };
        !i.dead && [a, b].iter().any(|&v| matches!(&hir.inst(v).op, HirOp::Call { args, .. } if args.len() <= 6))
    }) && std::env::var_os("IBEX_JIT_NO_ARM_COLD").is_none()
}

// @ref LLP 0032.002#2.1 — a helper supplies the object for a later
// indexed read. Keep the existing closure, arity and pause checks.
pub(super) fn reads_call_result(hir: &HirFunction) -> bool {
    cfg!(target_os = "macos") && enabled() && !hir.has_exc_handlers
        && hir.insts.iter().any(|i| {
            let HirOp::GetByVal { obj, .. } = i.op else { return false };
            !i.dead && matches!(&hir.inst(obj).op, HirOp::Call { args, .. } if args.len() <= 5)
        }) && std::env::var_os("IBEX_JIT_NO_ARM_ARRAY_CALL").is_none()
}

impl Arm64Emitter<'_> {
    // @ref LLP 0032.003#2.2 — ToPropertyKey preserves a numeric input
    // in the VM. Leave object coercion at the original bytecode PC.
    pub(super) fn numeric_key(&mut self, dst: ValId, key: ValId, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        self.load_gp(X_SCR0, key);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_imm64(X_SCR1, VAL_FIRST_TAG_BITS);
        a.cmp_x(X_SCR0, X_SCR1);
        a.b_cond(ArmCond::Cs, miss);
        self.store_gp(dst, X_SCR0);
    }

    pub(super) fn indexed_add(&mut self, dst: ValId, lhs: ValId, rhs: ValId, deopt: u32) {
        // The call has returned. On a type miss resume at the addition
        // with both evaluated operands, so the callee runs exactly once.
        let miss = self.alloc_deopt_stub(deopt);
        self.load_gp(X_SCR0, lhs);
        self.load_gp(X_SCR1, rhs);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_imm64(X_SCR2, VAL_FIRST_TAG_BITS);
        for reg in [X_SCR0, X_SCR1] {
            a.cmp_x(reg, X_SCR2);
            a.b_cond(ArmCond::Cs, miss);
        }
        a.fmov_d_x(D_SCR0, X_SCR0);
        a.fmov_d_x(D_SCR1, X_SCR1);
        a.fadd_d(D_SCR0, D_SCR0, D_SCR1);
        a.fmov_x_d(X_SCR0, D_SCR0);
        // Never publish NaN bits that alias a tag.
        a.cmp_x(X_SCR0, X_SCR2);
        a.b_cond(ArmCond::Cs, miss);
        self.store_gp(dst, X_SCR0);
    }

    // Leave the backing in SCR2, the exact index in SCR1 and the kind in
    // SCR3. Recheck them at each access, including after a getter or call.
    fn indexed_storage(&mut self, obj: ValId, key: ValId, miss: Label, write: Option<(Label, Label)>) {
        self.load_gp(X_SCR0, obj);
        self.load_gp(X_SCR1, key);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cmp_pointer_tag(X_SCR0, X_SCR2, VAL_PTAG_OBJECT);
        a.b_cond(ArmCond::Ne, miss);

        // Unsigned comparison of the double bits excludes tagged keys,
        // negatives, infinities and NaNs before the conversion.
        a.mov_imm64(X_SCR2, (2147483648.0_f64).to_bits());
        a.cmp_x(X_SCR1, X_SCR2);
        a.b_cond(ArmCond::Cs, miss);
        a.fmov_d_x(D_SCR0, X_SCR1);
        // @ref LLP 0032.001#2.3 — within this range Z means the key was integral.
        if self.use_jscvt {
            a.fjcvtzs_w_d(X_SCR1, D_SCR0);
        } else {
            a.fcvtzs_x_d(X_SCR1, D_SCR0);
            a.scvtf_d_w(D_SCR1, X_SCR1);
            a.fcmp_d(D_SCR0, D_SCR1);
        }
        a.b_cond(ArmCond::Ne, miss);

        a.add_x_uxtw(X_SCR0, X_CAGE, X_SCR0);
        a.ldr_w(X_SCR3, X_SCR0, 0);
        let flags = C_FLAG_ARRAY_HAS_INDEX_PROPS | if write.is_some() { C_FLAG_FROZEN } else { 0 };
        a.mov_imm64(X_SCR2, u64::from(flags | 0xff));
        a.and_w(X_SCR2, X_SCR3, X_SCR2);
        a.cmp_w_imm(X_SCR2, u32::from(CELL_ARRAY));
        a.b_cond(ArmCond::Ne, miss);
        a.lsr_w_imm(X_SCR3, X_SCR3, 16);
        const { assert!(ibex_heap::ElementsKind::PackedDouble as u32 == 0) }
        a.cmp_w_imm(X_SCR3, ibex_heap::ElementsKind::HoleyValues as u32);
        a.b_cond(ArmCond::Hi, miss);
        a.ldr_w(X_SCR2, X_SCR0, 4);
        a.cmp_w(X_SCR1, X_SCR2);
        let (grow, short) = write.unwrap_or((miss, miss));
        a.b_cond(ArmCond::Cs, grow);
        a.ldr_w(X_SCR2, X_SCR0, ARR_OFF_STORAGE as u32);
        a.cbz_w(X_SCR2, miss);
        a.add_x(X_SCR2, X_CAGE, X_SCR2);
        const { assert!(DA_OFF_LEN == SVA_OFF_LEN) }
        a.ldr_w(X_SCR0, X_SCR2, SVA_OFF_LEN as u32);
        a.cmp_w(X_SCR1, X_SCR0);
        a.b_cond(ArmCond::Cs, short);
    }

    pub(super) fn indexed_load(&mut self, dst: ValId, obj: ValId, key: ValId, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        // @ref LLP 0032.001#2.3 — captured keys can be symbols. Pass the
        // live key and receiver to the noncollecting read on every use.
        #[cfg(target_os = "macos")]
        if matches!(self.hir.inst(key).op, HirOp::GetUpval(_))
            && std::env::var_os("IBEX_JIT_NO_ARM_CAPTURED_READ").is_none()
        {
            self.load_gp(2, obj);
            self.load_gp(3, key);
            let mut a = Arm64Asm::new(&mut self.buf);
            a.mov_x(0, X_VM);
            a.mov_x(1, X_CAGE);
            a.add_x_imm(4, X_SP, 0);
            self.emit_call_helper(JitHelperId::CompactGetByVal);
            let mut a = Arm64Asm::new(&mut self.buf);
            a.cbz_w(0, miss);
            a.ldr_x(X_SCR0, X_SP, 0);
            self.store_gp(dst, X_SCR0);
            #[cfg(test)]
            CAPTURED_READ.set(true);
            return;
        }
        self.indexed_storage(obj, key, miss, None);
        let values = self.buf.new_label();
        let done = self.buf.new_label();
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cbnz_w(X_SCR3, values);
        a.add_x_lsl(X_SCR2, X_SCR2, X_SCR1, 3);
        a.ldr_x(X_SCR0, X_SCR2, DA_OFF_DATA as u32);
        a.b(done);

        a.buf.bind(values);
        a.add_x_lsl(X_SCR2, X_SCR2, X_SCR1, 2);
        a.ldr_w(X_SCR0, X_SCR2, SVA_OFF_DATA as u32);
        self.unpack_present(miss);
        self.buf.bind(done);
        self.store_gp(dst, X_SCR0);
        #[cfg(test)]
        EMITTED.set(EMITTED.get() | 1);
    }

    pub(super) fn unpack_present(&mut self, miss: Label) {
        self.emit_unpack_sv_scr0(Some(miss));
    }

    pub(super) fn indexed_store(&mut self, obj: ValId, key: ValId, val: ValId, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        // Growing the output before reusing it on later calls is expected.
        // Only a logical length miss gets this exit. A bad guard still
        // counts toward retiring the compiled function.
        let grow = if self.indexed_calls {
            self.exit_stub(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP)
        } else {
            miss
        };
        let compact = self.buf.new_label();
        self.indexed_storage(obj, key, miss, Some((grow, compact)));
        self.load_gp(X_SCR0, val);
        let values = self.buf.new_label();
        let done = self.buf.new_label();
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_imm64(X_TMP, VAL_FIRST_TAG_BITS);
        a.cmp_x(X_SCR0, X_TMP);
        if cfg!(target_os = "macos") && matches!(self.hir.inst(val).op, HirOp::LoadPackedValuesElem { .. }) {
            // @ref LLP 0032.003#2.1 — a filter can write the same object
            // back to its own slot. Compare the live destination, since the
            // field read for the write can produce a different array.
            let number = a.buf.new_label();
            a.b_cond(ArmCond::Cc, number);
            a.cbz_w(X_SCR3, miss);
            a.cmp_pointer_tag(X_SCR0, X_TMP, VAL_PTAG_OBJECT);
            a.b_cond(ArmCond::Ne, miss);
            const { assert!(SV_TAG_OBJECT == 0) }
            a.add_x_lsl(X_SCR2, X_SCR2, X_SCR1, 2);
            a.ldr_w(X_SCR1, X_SCR2, SVA_OFF_DATA as u32);
            a.cmp_w(X_SCR0, X_SCR1);
            a.b_cond(ArmCond::Eq, done);
            a.b(compact);
            a.buf.bind(number);
        } else {
            a.b_cond(ArmCond::Cs, miss);
        }
        a.cbnz_w(X_SCR3, values);
        a.add_x_lsl(X_SCR2, X_SCR2, X_SCR1, 3);
        let ordered = a.buf.new_label();
        a.fmov_d_x(D_SCR0, X_SCR0);
        a.fcmp_d(D_SCR0, D_SCR0);
        a.b_cond(ArmCond::Vc, ordered);
        a.mov_imm64(X_SCR0, VAL_CANONICAL_NAN);
        a.buf.bind(ordered);
        a.str_x(X_SCR0, X_SCR2, DA_OFF_DATA as u32);
        a.b(done);

        a.buf.bind(values);
        a.add_x_lsl(X_SCR2, X_SCR2, X_SCR1, 2);
        self.overwrite_integer(SVA_OFF_DATA as u32, compact);
        // No write has happened yet. Reload the original values and let
        // the non-collecting helper check the backing, prototype epoch,
        // holes, packing and write barrier. It can replace the backing.
        self.buf.set_section(Section::Far);
        self.buf.bind(compact);
        self.load_gp(2, obj);
        self.load_gp(3, key);
        self.load_gp(4, val);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_x(0, X_VM);
        a.mov_x(1, X_CAGE);
        self.emit_call_helper(JitHelperId::CompactPutByVal);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cbz_w(0, miss);
        a.b(done);
        self.buf.set_section(Section::Hot);
        self.buf.bind(done);
        #[cfg(test)]
        EMITTED.set(EMITTED.get() | 2);
    }

    // Exclude holes, then require a bit-exact round trip through a
    // signed 29-bit value. This also rejects negative zero and NaN.
    // SCR0 is the tagged input. SCR2 is the uncompressed base address.
    fn overwrite_integer(&mut self, offset: u32, miss: Label) {
        let mut a = Arm64Asm::new(&mut self.buf);
        a.ldr_w(X_SCR3, X_SCR2, offset);
        a.and_w_low_three(X_SCR3, X_SCR3);
        a.cmp_w_imm(X_SCR3, SV_TAG_SMI);
        a.b_cond(ArmCond::Ne, miss);
        a.fmov_d_x(D_SCR0, X_SCR0);
        a.fcvtzs_x_d(X_SCR1, D_SCR0);
        a.lsl_w_imm(X_SCR1, X_SCR1, 3);
        a.asr_w_imm(X_SCR3, X_SCR1, 3);
        a.scvtf_d_w(D_SCR1, X_SCR3);
        a.fmov_x_d(X_SCR3, D_SCR1);
        a.cmp_x(X_SCR0, X_SCR3);
        a.b_cond(ArmCond::Ne, miss);
        a.mov_imm64(X_SCR3, u64::from(SV_TAG_SMI));
        a.orr_w(X_SCR1, X_SCR1, X_SCR3);
        a.str_w(X_SCR1, X_SCR2, offset);
    }
}

#[cfg(test)]
thread_local! {
    #[cfg(target_os = "macos")]
    pub(super) static CAPTURED_READ: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static EMITTED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn filter_keeps_the_loop_after_native_calls_and_replays_only_uncommitted_work() {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    let warmup = r#"
        function exclude(q, needle) {
            let dst = 0, gone = 0;
            for (let i=0; i<q.items.length; ++i) {
                const x = q.items[i];
                if (x != needle) {
                    q.items[dst] = x;
                    ++dst;
                } else ++gone;
            }
            for (let i=0; i<gone; ++i) q.items.pop();
        }
        const a = {}, b = {}, c = {}, q = {items:[]};
        for (let i=0; i<48; ++i) {
            q.items = [a,b,c,b,a];
            exclude(q,b);
            const v = q.items;
            if (v.length!==3 || v[0]!==a || v[1]!==c || v[2]!==a) throw "move";
        }
    "#;
    let changes = r#"
        let gets = 0, calls = 0, conversions = 0;
        q.items = [a,b,c,b];
        const pop = Array.prototype.pop;
        Object.defineProperty(q.items, "pop", {get() {
            ++gets;
            return function(){ ++calls; return pop.call(this); };
        }});
        exclude(q,b);
        if (gets!==2 || calls!==2 || q.items.length!==2 || q.items[1]!==c) throw "method";
        const item = {valueOf(){ ++conversions; return 7; }};
        q.items = [item,8,item,8];
        exclude(q,7);
        if (conversions!==2 || q.items.length!==2 || q.items[1]!==8) throw "coercion";
        let reads = 0;
        const input = [a,b,c], output = [b,b,b];
        exclude({get items(){ return ++reads===3 ? output : input; }}, b);
        if (reads!==10 || input.length!==2 || input[1]!==c || output[0]!==a) throw "reload";
    "#;
    for (src, inspect) in [(warmup.to_owned(), true), (format!("{warmup}{changes}"), false)] {
        let bc = compile_source(&src, &CompileOptions { is_script: true, ..Default::default() }).unwrap();
        let run = |jit, step, stress| {
            let mut vm = Vm::new(VmConfig { lockdown: false, fuel_budget: step, ..Default::default() }).unwrap();
            vm.heap.gc_stress = stress;
            vm.state.gc_stress = u32::from(stress);
            if jit {
                crate::driver_jit::install_runtime_jit(&mut vm, Default::default(), 8);
            }
            let mut result = vm.run_module_stepped(bc.clone()).unwrap();
            let mut fuel = Vec::new();
            while matches!(result, RunOutcome::OutOfFuel) {
                assert!(fuel.len() < 2000);
                fuel.push(vm.fuel_spent());
                result = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(result, RunOutcome::Completed(_)));
            if inspect && jit && step == u64::MAX && !stress {
                assert!(vm.modules[0].jit_fns[1].is_some());
                assert!(vm.modules[0].jit_despec_pcs[1].is_empty());
            }
            fuel.push(vm.fuel_spent());
            fuel
        };
        for step in [1, 7, u64::MAX] {
            for stress in [false, true] {
                assert_eq!(run(true, step, stress), run(false, step, stress));
            }
        }
    }
}
