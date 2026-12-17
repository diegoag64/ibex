use super::*;

impl Arm64Emitter<'_> {
    fn fp_operand(&mut self, val: ValId, scratch: u32) -> u32 {
        if let Loc::FpReg(reg) = self.lir.val_loc[val.0 as usize] {
            ALLOC_FP[reg as usize]
        } else {
            self.load_fp(scratch, val);
            scratch
        }
    }

    // @ref LLP 0029#3.3 — the allocator's ARM64 FP registers survive helper calls.
    pub(super) fn float_binary(&mut self, dst: ValId, op: NumBinOp, left: ValId, right: ValId) {
        let lhs = self.fp_operand(left, D_SCR0);
        let rhs = self.fp_operand(right, D_SCR1);
        let out = match self.lir.val_loc[dst.0 as usize] {
            Loc::FpReg(reg) => ALLOC_FP[reg as usize],
            _ => D_SCR0,
        };
        let mut a = Arm64Asm::new(&mut self.buf);
        match op {
            NumBinOp::Add => a.fadd_d(out, lhs, rhs),
            NumBinOp::Sub => a.fsub_d(out, lhs, rhs),
            NumBinOp::Mul => a.fmul_d(out, lhs, rhs),
            NumBinOp::Div => a.fdiv_d(out, lhs, rhs),
            NumBinOp::Mod => {
                a.mov_x(0, X_VM);
                a.mov_imm64(1, 4);
                a.fmov_x_d(2, lhs);
                a.fmov_x_d(3, rhs);
                self.emit_call_helper(JitHelperId::SlowNumBinop);
                Arm64Asm::new(&mut self.buf).fmov_d_x(out, 0);
            }
        }
        self.store_fp(dst, out);
    }
}

#[cfg(all(
    test,
    feature = "jit",
    target_arch = "aarch64",
    any(target_os = "linux", target_os = "macos")
))]
#[test]
fn floating_point_operands_survive_spills_and_remainder_calls() {
    use ibex_vm::{Vm, VmConfig};

    let source = r#"
        function mixed(a, b, c, d, e, f, g, h) {
            const p = a + d, q = b - e, r = c * f, s = d / g;
            const t = e % h;
            return ((p * q + r / s) - t) / (a + b + c + d + e + f + g + h);
        }
        let sum = 0;
        for (let i = 0; i < 1000; i++) {
            sum += mixed(1 + i / 1024, 4, 3.125, 6.5, 9, -2, 0.75, 2.25);
        }
        globalThis.result = sum === -1618.6736777433694 &&
            Number.isNaN(mixed(1, 2, 3, 4, 5, 6, 7, 0));
    "#;
    let code = ibex_compile::compile_source(
        source,
        &ibex_compile::CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let run = |jit| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            ..Default::default()
        })
        .unwrap();
        if jit {
            crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 3);
        }
        vm.run_module(code.clone()).unwrap();
        if jit {
            assert!(crate::driver_jit::runtime_jit_stats(&vm).unwrap().0 > 0);
        }
        let answer = vm.get_global("result");
        assert_eq!(vm.format_value(answer), "true");
        vm.fuel_spent()
    };
    assert_eq!(run(true), run(false));
}
