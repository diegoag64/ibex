use super::{Cc, Gpr, Gpr::*, X64Asm, Xmm::*};
use crate::abi::{VM_OFF_CAGE_BASE, VM_OFF_JIT_STUBS};
use crate::arch::CodeBuf;
use crate::arch::x86_64::{R_CAGE, R_VM, SCR1};
use crate::arch::x86_64_stubs::call_vm_stub;
use crate::driver_jit::JitEngine;
use ibex_vm::jit_rt::{JIT_STUB_COUNT, JitStubId};

#[test]
fn private_record_scratch_preserves_lir_and_fixed_abi_locations() {
    use super::record_fp_scratch;
    assert_eq!(record_fp_scratch(0xf8), [Xmm2, Xmm15]);
    assert_eq!(record_fp_scratch(0xfc), [Xmm14, Xmm15]);
    assert_eq!(record_fp_scratch(0), [Xmm7, Xmm6]);
}

#[test]
fn private_gpr_roles_cover_sib_indices_without_changing_xmm_or_opcode_extensions() {
    fn code(local: bool, a: Gpr, b: Gpr) -> Vec<u8> {
        let mut buf = CodeBuf::new();
        buf.local_vm_base = local;
        let mut asm = X64Asm::new(&mut buf);
        asm.push(a);
        asm.mov_rr(a, b);
        asm.mov_ri64(b, 0x1234_5678_89ab_cdef);
        asm.mov_mr64_sib(Rsp, a, 8, 24, b);
        asm.lea_sib(b, a, b, 2, 0);
        asm.shl32_imm(b, 5);
        asm.ror32_imm(a, 9);
        asm.xor64_ri(b, -7);
        asm.movsd_rm(Xmm12, b, 96);
        asm.movq_gpr_xmm(b, Xmm14);
        asm.movq_xmm_gpr(Xmm14, a);
        asm.pop(a);
        buf.finish().unwrap().0
    }
    assert_eq!(code(true, R12, R14), code(false, R14, R12));
    assert_eq!(code(true, R14, R12), code(false, R12, R14));
    for (local, expected) in [
        (true, &[0x49, 0x8b, 0x06][..]),
        (false, &[0x49, 0x8b, 0x04, 0x24][..]),
    ] {
        let mut buf = CodeBuf::new();
        buf.local_vm_base = local;
        X64Asm::new(&mut buf).mov_rm64(Rax, R_VM, 0);
        assert_eq!(buf.hot, expected);
    }
}

const SAVED: [Gpr; 5] = [Rbx, R12, R13, R14, R15];

fn publish(jit: &mut JitEngine, buf: CodeBuf) -> usize {
    jit.publish_code(&buf.finish().unwrap().0).unwrap() as usize
}

// A shared stub sees the canonical registers and its caller's flags. Return a
// new cage base and a set carry flag as if the call had moved the cage.
fn canonical_stub(jit: &mut JitEngine) -> usize {
    let mut buf = CodeBuf::new();
    let fail = buf.new_label();
    let mut a = X64Asm::new(&mut buf);
    a.jcc(Cc::Ne, fail);
    a.cmp_rr(R_VM, Rdi);
    a.jcc(Cc::Ne, fail);
    a.cmp_rr(R_CAGE, Rsi);
    a.jcc(Cc::Ne, fail);
    a.mov_rm64(R_CAGE, R_VM, VM_OFF_CAGE_BASE as i32);
    a.mov_ri32(Rax, 1);
    a.cmp32_ri(Rax, 2);
    a.ret();
    a.buf.bind(fail);
    a.xor32_rr(Rax, Rax);
    a.ret();
    publish(jit, buf)
}

#[derive(Clone, Copy, Debug)]
enum Boundary {
    Stub,
    PaidParent(usize),
    Update,
}

fn private_caller(jit: &mut JitEngine, local: bool, cage_rbx: bool, path: Boundary) -> usize {
    let mut buf = CodeBuf::new();
    buf.local_vm_base = local;
    buf.local_cage_rbx = cage_rbx;
    let fail = buf.new_label();
    let done = buf.new_label();
    let mut a = X64Asm::new(&mut buf);
    for reg in SAVED {
        a.push(reg);
    }
    a.mov_rr(R_VM, Rdi);
    a.mov_rr(R_CAGE, Rsi);
    a.cmp_rr(R_VM, Rdi);
    match path {
        Boundary::Stub => call_vm_stub(&mut a, JitStubId::UnpackSv, SCR1),
        Boundary::PaidParent(entry) => {
            a.mov_ri64(R11, entry as u64);
            a.call_with_vm_pins(R11, true);
        }
        Boundary::Update => {
            // A separately encoded update has one fallthrough for both outcomes.
            let mut fragment = CodeBuf::new();
            let finish = fragment.new_label();
            let mut x = X64Asm::new(&mut fragment);
            x.mov_ri32(Rax, 0);
            x.jcc(Cc::Ne, finish);
            x.cmp_rr(R_CAGE, Rsi);
            x.jcc(Cc::Ne, finish);
            x.cmp_rr(R_VM, Rdi);
            x.jcc(Cc::Ne, finish);
            x.mov_rm64(R_CAGE, R_VM, VM_OFF_CAGE_BASE as i32);
            x.mov_ri32(Rax, 1);
            x.cmp32_ri(Rax, 2);
            fragment.bind(finish);
            a.emit_pinned_update(&fragment.finish().unwrap().0);
        }
    }
    a.jcc(Cc::Ae, fail);
    a.cmp_rr(R_VM, Rdi);
    a.jcc(Cc::Ne, fail);
    a.mov_rm64(Rcx, R_VM, VM_OFF_CAGE_BASE as i32);
    a.cmp_rr(R_CAGE, Rcx);
    a.jcc(Cc::E, done);
    a.buf.bind(fail);
    a.xor32_rr(Rax, Rax);
    a.buf.bind(done);
    for reg in SAVED.into_iter().rev() {
        a.pop(reg);
    }
    a.ret();
    publish(jit, buf)
}

#[test]
fn private_stub_boundary_preserves_flags_updated_cage_and_host_callee_saves() {
    let mut jit = JitEngine::new(Default::default());
    let mut table = [0; JIT_STUB_COUNT];
    table[JitStubId::UnpackSv as usize] = canonical_stub(&mut jit);
    let mut vm = vec![0usize; VM_OFF_JIT_STUBS.max(VM_OFF_CAGE_BASE) / 8 + 1];
    let cages = [0u64; 2];
    vm[VM_OFF_CAGE_BASE / 8] = (&cages[1] as *const u64) as usize;
    vm[VM_OFF_JIT_STUBS / 8] = table.as_ptr() as usize;

    let parent = table[JitStubId::UnpackSv as usize];
    for path in [
        Boundary::Stub,
        Boundary::PaidParent(parent),
        Boundary::Update,
    ] {
        for (local, cage_rbx) in [(false, false), (true, false), (true, true)] {
            let entry = private_caller(&mut jit, local, cage_rbx, path);
            let mut buf = CodeBuf::new();
            let fail = buf.new_label();
            let done = buf.new_label();
            let mut a = X64Asm::new(&mut buf);
            for reg in SAVED {
                a.push(reg);
                a.mov_ri32(reg, 100 + reg as i32);
            }
            a.mov_ri64(Rax, entry as u64);
            a.call_r(Rax);
            for reg in SAVED {
                a.cmp32_ri(reg, 100 + reg as i32);
                a.jcc(Cc::Ne, fail);
            }
            a.jmp(done);
            a.buf.bind(fail);
            a.xor32_rr(Rax, Rax);
            a.buf.bind(done);
            for reg in SAVED.into_iter().rev() {
                a.pop(reg);
            }
            a.ret();
            // All three code buffers, the stub table and both addressed VM words
            // remain live. The wrapper takes two SysV pointers and returns RAX.
            let check: unsafe extern "C" fn(*const usize, *const u64) -> usize =
                unsafe { core::mem::transmute(publish(&mut jit, buf)) };
            assert_eq!(
                unsafe { check(vm.as_ptr(), cages.as_ptr()) },
                1,
                "{path:?} local={local}"
            );
        }
    }
}

#[test]
fn private_cage_low_register_encodes_gprs_without_rotating_xmm_or_groups() {
    fn code(private: bool, cage: Gpr, alloc: Gpr, vm: Gpr) -> Vec<u8> {
        let mut buf = CodeBuf::new();
        buf.local_vm_base = private;
        buf.local_cage_rbx = private;
        buf.compact_immediates = true;
        buf.x86_literals = Some(Vec::new());
        let mut a = X64Asm::new(&mut buf);
        a.push(alloc);
        a.mov_rm32_sib(Rax, cage, Rcx, 1, 4);
        a.mov_rm32(alloc, vm, 0);
        a.mov_ri32(cage, 7);
        a.test32_ri(cage, 7);
        a.test32_ri(alloc, 7);
        a.cmp32_mi_sib(vm, alloc, 0, 7);
        a.cmp32_mi_sib(alloc, cage, 8, 7);
        a.movq_xmm_gpr(Xmm14, cage);
        a.movq_gpr_xmm(alloc, Xmm3);
        a.movsd_rm(Xmm3, cage, 24);
        a.pop(alloc);
        buf.finish().unwrap().0
    }
    assert_eq!(code(true, R14, Rbx, R12), code(false, Rbx, R12, R14));
}

#[test]
fn preassembled_update_returns_its_hit_or_miss_under_all_private_pin_maps() {
    // All three inputs are live, distinct allocations, so a wrong register
    // convention observes the other canary and returns a controlled miss.
    let mut fragment = CodeBuf::new();
    let miss = fragment.new_label();
    let done = fragment.new_label();
    let mut a = X64Asm::new(&mut fragment);
    a.cmp32_mi(R_VM, 0, 7);
    a.jcc(Cc::Ne, miss);
    a.cmp32_mi(R_CAGE, 0, 11);
    a.jcc(Cc::Ne, miss);
    a.mov_ri32(Rax, 1);
    a.jmp(done);
    a.buf.bind(miss);
    a.xor32_rr(Rax, Rax);
    a.buf.bind(done);
    let bytes = fragment.finish().unwrap().0;
    let mut jit = JitEngine::new(Default::default());
    for (vm, cage) in [(false, false), (true, false), (true, true)] {
        let mut caller = CodeBuf::new();
        caller.local_vm_base = vm;
        caller.local_cage_rbx = cage;
        let mut a = X64Asm::new(&mut caller);
        for reg in SAVED { a.push(reg); }
        a.mov_rr(R_VM, Rdi);
        a.mov_rr(R_CAGE, Rsi);
        a.mov_rr(Rbx, Rdx);
        a.emit_pinned_update(&bytes);
        a.mov_rm32(Rcx, Rbx, 0);
        a.add32_rr(Rax, Rcx);
        for reg in SAVED.into_iter().rev() { a.pop(reg); }
        a.ret();
        // SAFETY: the callee reads only the first word of the three supplied
        // live inputs, preserves the SysV callee-saves and returns RAX.
        let f: unsafe extern "C" fn(&u32, &u32, &u32) -> u32 =
            unsafe { core::mem::transmute(publish(&mut jit, caller)) };
        assert_eq!(unsafe { f(&7, &11, &40) }, 41);
        assert_eq!(unsafe { f(&7, &12, &40) }, 40);
    }
}
