//! @ref LLP 0032.003#2.2 — keep an inlined unit increment in its slot representation.
use super::*;
use crate::arch::x86_64::R_VM;

struct Increment {
    count: usize,
    obj: ValId,
    slot: u16,
    sum: ValId,
    boxed: ValId,
}

impl X64Emitter<'_> {
    fn increment_at(&self, ids: &[InstId]) -> Option<Increment> {
        let mut live = ids.iter().enumerate().filter_map(|(n, id)| {
            let i = &self.hir.insts[id.0 as usize];
            (!i.dead).then_some((n + 1, i))
        });
        let (_, load) = live.next()?;
        let LoadObjSlot { obj, slot } = load.op else {
            return None;
        };
        let (_, unit) = live.next()?;
        if !matches!(unit.op, ConstF64(bits) if bits == 1.0f64.to_bits()) {
            return None;
        }
        let (_, number) = live.next()?;
        let GuardNum { val, deopt } = number.op else {
            return None;
        };
        let (_, sum) = live.next()?;
        let (_, fuel) = live.next()?;
        let (_, boxed) = live.next()?;
        let (count, store) = live.next()?;
        if val != load.val
            || !matches!(self.hir.inst(obj).op, GuardObjShape { min_inline_cap, .. } if slot < min_inline_cap)
            || !matches!(sum.op, F64Bin { op: NumBinOp::Add, a, b } if a == number.val && b == unit.val)
            || !matches!(fuel.op, ChargeCallFuel { count: 1, deopt: d } if d == deopt)
            || !matches!(boxed.op, BoxF64(v) if v == sum.val)
            || !matches!(store.op, StoreObjSlot { obj: o, slot: s, val: v, deopt: d }
                if o == obj && s == slot && v == boxed.val && d == deopt)
            || [load, unit, number].iter().any(|i| {
                self.val_inst_deopt_uses[i.val.0 as usize] != 1
                    || self.val_term_uses[i.val.0 as usize] != 0
            })
            || std::env::var_os("IBEX_JIT_NO_PACKED_INCREMENT").is_some()
        {
            return None;
        }
        Some(Increment {
            count,
            obj,
            slot,
            sum: sum.val,
            boxed: boxed.val,
        })
    }

    pub(super) fn packed_increment(&mut self, ids: &[InstId]) -> Result<Option<usize>, String> {
        let Some(p) = self.increment_at(ids) else {
            return Ok(None);
        };
        const {
            assert!(SV_TAG_MASK == 7 && SV_TAG_SMI == 4);
        }
        let offset = OBJ_OFF_SLOTS as i32 + 4 * i32::from(p.slot);
        let miss = self.buf.new_label();
        let done = self.buf.new_label();
        // Only scratch registers change before the last guard. Preserve the
        // ordinary charge's refill and pause path at the slice boundary.
        self.load_gp(SCR2, p.obj);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov32_rr(SCR2, SCR2);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, offset);
        a.mov32_rr(SCR1, SCR0);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_ri32(SCR1, 8);
        a.add32_rr(SCR0, SCR1);
        a.jcc(Cc::O, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.test32_ri(
            SCR1,
            C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_CELL_IS_PROTO,
        );
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 1);
        a.jcc(Cc::Be, miss);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, offset, SCR0);

        // A small integer is an immediate. Its double representation is
        // exact and can feed both the numeric and the boxed return edge.
        a.sar32_imm(SCR0, 3);
        a.cvtsi2sd_r32(F_SCR0, SCR0);
        if self.val_inst_deopt_uses[p.sum.0 as usize] > 1
            || self.val_term_uses[p.sum.0 as usize] != 0
        {
            self.store_fp(p.sum, F_SCR0);
        }
        self.store_fp(p.boxed, F_SCR0);
        X64Asm::new(&mut self.buf).jmp(done);
        self.buf.bind(miss);
        for id in &ids[..p.count] {
            let inst = &self.hir.insts[id.0 as usize];
            if !inst.dead {
                self.emit_inst(inst)?;
            }
        }
        self.buf.bind(done);
        #[cfg(test)]
        EMITTED.set(true);
        Ok(Some(p.count))
    }
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn packed_increment_replays_before_charge_and_preserves_returned_numbers() {
    use crate::{BuildConfig, CompileConfig, driver_jit::install_runtime_jit};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    let src = r#"
        function Counter(n) { this.value = n; }
        Counter.prototype.next = function() { return ++this.value; };
        Counter.prototype.take = function(n) {
            let value = this.next();
            while (n > 0) n--;
            return value;
        };
        var c = new Counter(-12), seen = 0;
        for (let i=0; i<32; ++i) {
            let v=c.take(2);
            if (v !== i-11 || c.value !== v || (v === 0 && 1/v !== Infinity)) throw 1;
            ++seen;
        }
        c.value = 268435454;
        if (c.take(1) !== 268435455 || c.take(1) !== 268435456 || c.value !== 268435456) throw 2;
        c.value = 1.25;
        if (c.take(0) !== 2.25 || c.value !== 2.25) throw 3;
        let fixed = new Counter(4);
        Object.freeze(fixed);
        try { fixed.take(1); } catch (e) { if (!(e instanceof TypeError)) throw e; }
        if (fixed.value !== 4) throw 9;
        c.value = { valueOf() { ++seen; return 10; } };
        if (c.take(1) !== 11 || c.value !== 11 || seen !== 33) throw 4;
        Object.defineProperty(c, "value", {get() { ++seen; throw 5; }});
        try { c.take(1); throw 6; } catch (e) { if (e !== 5 || seen !== 34) throw 7; }
        Counter.prototype.next = function() { return 73; };
        if (c.take(2) !== 73 || seen !== 34) throw 8;
    "#;
    let bc = ibex_compile::compile_source(
        src,
        &ibex_compile::CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let run = |jit, step| {
        let mut vm = Vm::new(VmConfig {
            fuel_budget: step,
            lockdown: false,
            ..Default::default()
        })
        .unwrap();
        if jit {
            install_runtime_jit(
                &mut vm,
                CompileConfig {
                    verify_always: true,
                    clobber_dead: true,
                    build: BuildConfig {
                        skip_profitability: true,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                4,
            );
        }
        let mut result = vm.run_module_stepped(bc.clone()).unwrap();
        let mut stops = vec![];
        loop {
            stops.push((vm.fuel_spent(), vm.get_global("seen").as_f64()));
            if !matches!(result, RunOutcome::OutOfFuel) {
                break;
            }
            assert!(stops.len() < 500);
            result = vm.resume_with_fuel(step).unwrap();
        }
        assert!(matches!(result, RunOutcome::Completed(_)), "{result:?}");
        assert_eq!(vm.get_global("seen").as_f64(), Some(34.0));
        stops
    };
    EMITTED.set(false);
    for step in [1, 2, 7, 17, u64::MAX] {
        assert_eq!(run(true, step), run(false, step));
    }
    if std::env::var_os("IBEX_JIT_NO_PACKED_INCREMENT").is_none() {
        assert!(EMITTED.get());
    }
}
