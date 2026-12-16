//! @ref LLP 0032.003#2.2 — transfer scalar binary64 bits directly to their
//! allocated locations. A scalar owns its XMM register, including the high lane.
use super::*;

impl X64Emitter<'_> {
    pub(in crate::arch) fn float_target(&self, dst: ValId, scratch: Xmm) -> Xmm {
        if self.direct_float
            && let Loc::FpReg(r) = self.lir.val_loc[dst.0 as usize]
        {
            return ALLOC_FP[r as usize];
        }
        scratch
    }

    pub(super) fn emit_float_constant(&mut self, dst: ValId, bits: u64) {
        let mut a = X64Asm::new(&mut self.buf);
        if self.direct_float {
            // Only positive zero has all bits clear.
            if bits == 0
                && let Loc::FpReg(r) = self.lir.val_loc[dst.0 as usize]
            {
                a.clear_xmm(ALLOC_FP[r as usize]);
            } else {
                a.mov_ri64(SCR0, bits);
                self.store_gp(dst, SCR0);
            }
        } else {
            a.mov_ri64(SCR0, bits);
            a.movq_xmm_gpr(F_SCR0, SCR0);
            self.store_fp(dst, F_SCR0);
        }
    }

    pub(super) fn float_bits(&mut self, value: ValId) {
        if self.direct_float {
            self.load_gp(SCR0, value);
        } else {
            self.load_fp(F_SCR0, value);
            X64Asm::new(&mut self.buf).movq_gpr_xmm(SCR0, F_SCR0);
        }
    }

    pub(super) fn emit_float_sign(&mut self, dst: ValId, value: ValId, negate: bool) {
        self.float_bits(value);
        let mut a = X64Asm::new(&mut self.buf);
        if self.direct_float {
            a.float_sign(SCR0, negate);
            self.store_gp(dst, SCR0);
        } else {
            if negate {
                a.mov_ri64(SCR1, 1u64 << 63);
                a.buf.emit_bytes(&[0x4c, 0x31, 0xd8]); // xor rax, r11
            } else {
                a.mov_ri64(SCR1, !(1u64 << 63));
                a.and_rr(SCR0, SCR1);
            }
            a.movq_xmm_gpr(F_SCR0, SCR0);
            self.store_fp(dst, F_SCR0);
        }
    }
}

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
#[test]
fn scalar_transfers_preserve_signed_zero_nan_and_fallbacks() {
    use crate::arch::x86_64_vm_stubs::tests::check_stepped;

    let source = r#"
        function scale(x, k) {
            let v=0;
            for (let i=0; i<k; ++i) v+=i*i;
            if (v!==5) throw "sum";
            return -(x*0.5);
        }
        function magnitude(x,k) {
            let v=0;
            for (let i=0; i<k; ++i) v+=i*i;
            if (v!==5) throw "sum";
            return Math.sqrt(Math.abs(x))*0.5;
        }
        for (let i=0; i<10; ++i) if (scale(7,3)!==-3.5 || magnitude(-16,3)!==2) throw "warm";
        const xs=[0,-0,NaN,Infinity,-Infinity,5e-324,-5e-324,1e-323,1e308,-2.5];
        const ys=[-0,0,NaN,-Infinity,Infinity,-0,0,-5e-324,-5e307,1.25];
        let calls=0;
        for (let i=0; i<xs.length; ++i) {
            if (!Object.is(scale(xs[i],3),ys[i])) throw i;
            if (!Object.is(magnitude(xs[i],3),Math.sqrt(Math.abs(xs[i]))*0.5)) throw i;
        }
        if (scale({valueOf(){++calls;return -5;}},3)!==2.5) throw 99;
        try { scale({valueOf(){++calls;throw 19;}},3); throw 100; } catch(e) { if(e!==19)throw e; }
        globalThis.result=scale(4,3);
        globalThis.count=calls;
    "#;
    check_stepped(source, true, 2.0, -2.0, Some("magnitude"), |_| {});
}
