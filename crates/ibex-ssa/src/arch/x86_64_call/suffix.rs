//! @ref LLP 0032.001#2.1 — short literal with a decimal suffix.
use super::*;
use Gpr::Rdi;

pub(super) fn eligible(e: &X64Emitter<'_>, left: ValId, right: ValId) -> bool {
    matches!(e.hir.inst(left).op, HirOp::LoadStr(_))
        && matches!(e.hir.inst(right).op, HirOp::BoxF64(_))
}

pub(super) fn emit(e: &mut X64Emitter<'_>, miss: crate::arch::Label, done: crate::arch::Label) {
    let a = &mut X64Asm::new(&mut e.buf);
    const {
        assert!(STR_INLINE_OFF_DATA == 16);
        assert!(ibex_heap::string_inline_size(1) == 24);
        assert!(ibex_heap::string_inline_size(8) == 24);
    }
    #[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
    EMITTED.set(true);
    // LoadStr produces a tagged string. Preserve it and the boxed number
    // through every guard for the regular string helper.
    a.movq_xmm_gpr(F_SCR0, SCR1);
    a.cvttsd2si_r64(Rdi, F_SCR0);
    a.cmp32_ri(Rdi, 99);
    a.jcc(Cc::A, miss);
    a.cvtsi2sd_r32(F_SCR1, Rdi);
    a.movq_gpr_xmm(SCR2, F_SCR1);
    a.cmp_rr(SCR1, SCR2);
    a.jcc(Cc::Ne, miss);
    a.mov32_rr(SCR2, SCR0);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, 0);
    a.and32_ri(SCR3, 0xff | C_FLAG_TWO_BYTE);
    a.cmp32_ri(SCR3, CELL_STRING_INLINE as i32);
    a.jcc(Cc::Ne, miss);
    // One nonempty, padded payload word. Reserve space for two digits.
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, 4);
    a.sub_ri32(SCR3, 1);
    a.cmp32_ri(SCR3, 5);
    a.jcc(Cc::A, miss);
    a.cmp32_mi(R_VM, VM_OFF_GC_STRESS as i32, 0);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.add_ri32(SCR3, 24);
    a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR3, SCR2);
    a.jcc(Cc::A, miss);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR3);
    // @ref LLP 0032.002#2.1 — save the exact small integer with its
    // complete boxed key. Neither word contains a heap reference.
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    if let Some(slot) = a.buf.parent_slot
        && a.buf.loop_records
        && a.buf.chain_lookups
        && e.lir.pairs.iter().any(|p| p.mixed())
    {
        a.mov_mr32(Gpr::Rbp, slot + 36, Rdi);
        a.mov_mr64(Gpr::Rbp, slot + 40, SCR1);
    }
    a.mov32_rr(SCR2, SCR0);
    a.mov_rm64_sib(SCR1, R_CAGE, SCR2, 1, STR_INLINE_OFF_DATA as i32);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4);
    a.lea_sib(SCR2, R_CAGE, SCR3, 1, -24);
    a.mov_mr64(SCR2, STR_INLINE_OFF_DATA as i32, SCR1);
    let single = a.buf.new_label();
    let write = a.buf.new_label();
    a.cmp32_ri(Rdi, 10);
    a.jcc(Cc::B, single);
    // floor(n * 205 / 2048) = floor(n / 10) throughout this range.
    // Little-endian pair = 0x3030 + 256*n - (256*10 - 1)*tens.
    a.imul32_rri(SCR1, Rdi, 205);
    a.shr32_imm(SCR1, 11);
    a.imul32_rri(SCR1, SCR1, 2559);
    a.shl32_imm(Rdi, 8);
    a.sub32_rr(Rdi, SCR1);
    a.add_ri32(Rdi, 0x3030);
    a.mov_mr16_sib(SCR2, SCR0, 1, STR_INLINE_OFF_DATA as i32, Rdi);
    a.add_ri32(SCR0, 2);
    a.jmp(write);
    a.buf.bind(single);
    a.add_ri32(Rdi, 48);
    a.mov_mr8_sib(SCR2, SCR0, 1, STR_INLINE_OFF_DATA as i32, Rdi);
    a.add_ri32(SCR0, 1);
    a.buf.bind(write);
    a.mov_ri32(SCR1, CELL_STRING_INLINE as i32);
    a.mov_mr32(SCR2, 0, SCR1);
    a.mov_mr32(SCR2, 4, SCR0);
    a.xor32_rr(SCR1, SCR1);
    a.mov_mr32(SCR2, 8, SCR1);
    a.mov_mr32(SCR2, 12, SCR0);
    a.lea(SCR0, SCR3, -24);
    a.mov_ri64(SCR1, VAL_PTAG_STRING);
    a.or_rr(SCR0, SCR1);
    a.jmp(done);
}

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
#[test]
fn short_decimal_suffix_preserves_payload_fuel_and_fallbacks() {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    let src = r#"
        function label(x){
            for(var j=0;j<2;j++){ if(j<0) throw 9; }
            var n=x*2;
            var a="a"+n,b="á12345"+n,c="abcdefg"+n,d="心"+n,e=""+n;
            return a+"|"+b+"|"+c+"|"+d+"|"+e;
        }
        function check(x){
            var s=String(x*2);
            if(label(x)!=="a"+s+"|á12345"+s+"|abcdefg"+s+"|心"+s+"|"+s) throw x;
        }
        for(var i=0;i<8;i++) check(1);
        for(var i=0;i<101;i++) check(i/2);
        check(-1); check(-0); check(1.25); check(2147483650);
        check(Infinity); check(-Infinity); check(NaN);
    "#;
    let bc = compile_source(
        src,
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let run = |jit, stress, step| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: step,
            ..Default::default()
        })
        .unwrap();
        vm.heap.gc_stress = stress;
        vm.state.gc_stress = u32::from(stress);
        if jit {
            crate::driver_jit::install_runtime_jit(&mut vm, Default::default(), 4);
        }
        let mut outcome = vm.run_module_stepped(bc.clone()).unwrap();
        let mut stops = vec![];
        while matches!(outcome, RunOutcome::OutOfFuel) {
            stops.push(vm.fuel_spent());
            outcome = vm.resume_with_fuel(step).unwrap();
        }
        assert!(matches!(outcome, RunOutcome::Completed(_)));
        stops.push(vm.fuel_spent());
        stops
    };
    EMITTED.set(false);
    for (stress, step) in [(false, u64::MAX), (false, 13), (true, u64::MAX)] {
        assert_eq!(run(true, stress, step), run(false, stress, step));
    }
    if std::env::vars_os().all(|(name, _)| !name.to_string_lossy().starts_with("IBEX_JIT_NO_")) {
        assert!(EMITTED.get());
    }
}
