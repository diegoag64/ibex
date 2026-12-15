//! @ref LLP 0032.002#2.3 — preserve the receiver while looking up a callable.
use super::*;

impl X64Emitter<'_> {
    pub(super) fn load_property_callee(
        &mut self,
        dst: ValId,
        obj: ValId,
        atom: u16,
        ic: u8,
        miss: crate::arch::Label,
    ) {
        #[cfg(not(all(unix, feature = "jit", target_arch = "x86_64")))]
        let _ = dst;
        self.load_gp(SCR0, obj);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 8, SCR0); // receiver = obj
        }
        let got = self.buf.new_label();
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        self.cached_method_value(dst, obj, ic, got);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_ri32(SCR2, (ic as i32) * (SIZE_PIC4 as i32));
            a.mov_ri32(Gpr::Rdi, atom as i32);
        }
        self.emit_call_vm_stub(ibex_vm::jit_rt::JitStubId::GetById, SCR1);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, miss);
            a.buf.bind(got);
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0); // callee
        }
    }
}

#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
fn closure_key(
    a: &mut X64Asm<'_>,
    id: u32,
    miss: crate::arch::Label,
    method: bool,
) -> (crate::arch::Label, i32, i32) {
    use ibex_vm::abi::VmState;
    // The slot and the low three bits of an aligned offset identify the
    // whole function ID. Tag seven is reserved for the empty word.
    let field = std::mem::offset_of!(VmState, closure_keys) as i32 + (id % 64) as i32 * 4;
    let tag = (id / 64) as i32;
    let hit = a.buf.new_label();
    let fill = a.buf.new_label();
    if tag != 0 {
        a.lea(SCR2, SCR0, tag);
    }
    a.cmp_rm32(if method && tag == 0 { SCR0 } else { SCR2 }, R_VM, field);
    a.jcc(Cc::Ne, fill);
    a.buf.set_section(Section::Far);
    a.buf.bind(fill);
    if method || tag != 0 {
        a.mov32_rr(SCR2, SCR0);
    }
    // @ref LLP 0032.002#2.4 — no published key can name offset zero.
    a.test32_rr(SCR2, SCR2);
    a.jcc(Cc::E, miss);
    (hit, field, tag)
}

// The caller has already checked the object tag of SCR0.
pub(in crate::arch) fn guard_known_closure(
    a: &mut X64Asm<'_>,
    fn_id: u32,
    dlbl: crate::arch::Label,
) {
    check_closure(a, fn_id, dlbl, false);
}

// The slot already passed its object tag check. Only method guards
// discard the untagged offset after validating the closure.
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
pub(in crate::arch) fn guard_method_closure(a: &mut X64Asm<'_>, id: u32, miss: crate::arch::Label) {
    check_closure(a, id, miss, true);
}

fn check_closure(a: &mut X64Asm<'_>, fn_id: u32, dlbl: crate::arch::Label, method: bool) {
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    // @ref LLP 0032.002#2.4 — check kind and function ID before reading the module.
    if (a.buf.factory_checks && std::env::var_os("IBEX_JIT_NO_SCAN_SHAPE").is_none())
        || (!a.buf.factory_checks && a.buf.direct_function_headers)
    {
        // @ref LLP 0032.002#2.4 — a returning record call stays in module zero.
        let cached = a.buf.factory_checks && a.buf.record_module_zero
            && a.buf.active == Section::Hot && fn_id < 7 * 64
            && std::env::var_os("IBEX_JIT_NO_CLOSURE_KEYS").is_none();
        let discard = method && cached && std::env::var_os("IBEX_JIT_NO_METHOD_KEY").is_none();
        if !discard {
            if method {
                a.test32_rr(SCR0, SCR0);
                a.jcc(Cc::E, dlbl);
            }
            a.mov32_rr(SCR2, SCR0);
        }
        let key = cached.then(|| closure_key(a, fn_id, dlbl, discard));
        a.cmp8_mi_sib(R_CAGE, SCR2, 0, CELL_CLOSURE);
        a.jcc(Cc::Ne, dlbl);
        a.cmp32_mi_sib(R_CAGE, SCR2, 4, fn_id as i32);
        a.jcc(Cc::Ne, dlbl);
        // @ref LLP 0032.002#2.4 — the closure still needs its live module check.
        if a.buf.factory_checks && a.buf.record_module_zero {
            a.cmp32_mi_sib(R_CAGE, SCR2, CL_OFF_MOD_ID as i32, 0);
        } else {
            a.mov_rm32(SCR3, R_VM, VM_OFF_CUR_MODULE_ID as i32);
            a.cmp_rm_sib(false, SCR3, R_CAGE, SCR2, CL_OFF_MOD_ID as i32);
        }
        a.jcc(Cc::Ne, dlbl);
        if let Some((hit, field, tag)) = key {
            use ibex_vm::abi::VmState;
            if tag != 0 {
                a.lea(SCR2, SCR2, tag);
            }
            a.mov_mr32(R_VM, field, SCR2);
            a.mov_mr32(R_VM, std::mem::offset_of!(VmState, forward_layout_keys_used) as i32, SCR2);
            a.jmp(hit);
            a.buf.set_section(Section::Hot);
            a.buf.bind(hit);
            if !discard && tag != 0 {
                a.mov32_rr(SCR2, SCR0);
            }
        }
        return;
    }
    if method {
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, dlbl);
    }
    a.mov32_rr(SCR2, SCR0);
    a.movzx_rm8_sib(SCR1, R_CAGE, SCR2, 1, 0);
    a.cmp32_ri(SCR1, CELL_CLOSURE as i32);
    a.jcc(Cc::Ne, dlbl);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, CL_OFF_MOD_ID as i32);
    a.mov_rm32(SCR3, R_VM, VM_OFF_CUR_MODULE_ID as i32);
    a.cmp32_rr(SCR1, SCR3);
    a.jcc(Cc::Ne, dlbl);
    // The caller handles fuel separately, after replayable guards.
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 4); // CellHeader.extra == fn_id
    a.cmp32_ri(SCR1, fn_id as i32);
    a.jcc(Cc::Ne, dlbl);
}

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
#[test]
fn record_closure_keys_compare_the_live_offset_and_complete_id() {
    use crate::{arch::CodeBuf, driver_jit::JitEngine};
    use ibex_vm::{Vm, VmConfig, abi::VmState};

    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let mut jit = JitEngine::new(Default::default());
    let mut cage = [0u32; 32];
    for (offset, id, module) in [(8, 3, 0), (40, 387, 0), (72, 387, 1), (104, 451, 0)] {
        let i = offset / 4;
        cage[i] = u32::from(CELL_CLOSURE);
        cage[i + 1] = id;
        cage[i + CL_OFF_MOD_ID / 4] = module;
    }
    // Even a matching kind, function and module in the reserved word
    // must not allow the zero offset into the key table.
    cage[0] = u32::from(CELL_CLOSURE);
    cage[1] = 3;
    let mut check = |id, offset, method| {
        let mut buf = CodeBuf::new();
        buf.factory_checks = true;
        let miss = buf.new_label();
        let done = buf.new_label();
        let mut a = X64Asm::new(&mut buf);
        a.push(R_VM);
        a.push(R_CAGE);
        a.mov_rr(R_VM, Gpr::Rdi);
        a.mov_rr(R_CAGE, Gpr::Rsi);
        a.guard_record_context(miss);
        if method {
            a.mov_ri32(SCR0, offset as i32);
            guard_method_closure(&mut a, id, miss);
            a.mov_ri32(SCR0, 1);
        } else {
            a.mov_ri64(SCR0, VAL_PTAG_OBJECT | u64::from(offset));
            guard_known_closure(&mut a, id, miss);
            a.mov32_rr(SCR0, SCR2);
        }
        a.jmp(done);
        a.buf.bind(miss);
        a.xor32_rr(SCR0, SCR0);
        a.buf.bind(done);
        a.pop(R_CAGE);
        a.pop(R_VM);
        a.ret();
        let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
        // SAFETY: this live SysV leaf only reads the four cells above and
        // the module/depth guards, and writes the VM's weak proof fields.
        let probe: unsafe extern "C" fn(*mut VmState, *const u32) -> u32 =
            unsafe { core::mem::transmute(entry) };
        let result = unsafe { probe(&mut *vm.state, cage.as_ptr()) };
        (result, vm.state.closure_keys[3])
    };
    let enabled = std::env::var_os("IBEX_JIT_NO_CLOSURE_KEYS").is_none()
        && std::env::var_os("IBEX_JIT_NO_SCAN_SHAPE").is_none();
    let first = if enabled { 8 } else { u32::MAX };
    let second = if enabled { 40 + 6 } else { u32::MAX };
    assert_eq!(check(3, 0, true), (0, u32::MAX));
    assert_eq!(check(3, 8u32, false), (8, first));
    assert_eq!(check(3, 8, true), (1, first));
    assert_eq!(check(3, 0, true), (0, first));
    assert_eq!(check(387, 8, true), (0, first));
    assert_eq!(check(387, 8, false), (0, first));
    assert_eq!(check(387, 40, false), (40, second));
    assert_eq!(check(387, 40, false), (40, second));
    assert_eq!(check(387, 72, false), (0, second));
    assert_eq!(check(3, 40, false), (0, second));
    assert_eq!(check(451, 104, false), (104, second));
    assert_eq!(check(387, 40, true), (1, second));
    assert_eq!(check(387, 72, true), (0, second));
    assert_eq!(check(451, 104, true), (1, second));
    assert_eq!(check(3, 8, true), (1, first));
}

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
#[test]
fn check_live_closure_kind_id_and_active_module() {
    check_closure_in_module(0x7654_3210, false);
    check_closure_in_module(0, true);
}

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
fn check_closure_in_module(module: u32, preflight: bool) {
    use crate::{arch::CodeBuf, driver_jit::JitEngine};
    const ID: u32 = 0x8000_0007;
    let mut jit = JitEngine::new(Default::default());
    let mut buf = CodeBuf::new();
    buf.factory_checks = true;
    let miss = buf.new_label();
    let done = buf.new_label();
    let mut a = X64Asm::new(&mut buf);
    a.push(R_VM);
    a.push(R_CAGE);
    a.mov_rr(R_VM, Gpr::Rdi);
    a.mov_rr(R_CAGE, Gpr::Rsi);
    if preflight {
        a.guard_record_context(miss);
    }
    assert_eq!(a.record_frames_fit(4), preflight);
    assert!(!a.record_frames_fit(5));
    assert_eq!(a.record_regs_fit(128), preflight);
    assert!(!a.record_regs_fit(129));
    a.mov_ri64(SCR0, VAL_PTAG_OBJECT | 8);
    guard_known_closure(&mut a, ID, miss);
    a.mov32_rr(SCR0, SCR2);
    a.jmp(done);
    a.buf.bind(miss);
    a.xor32_rr(SCR0, SCR0);
    a.buf.bind(done);
    a.pop(R_CAGE);
    a.pop(R_VM);
    a.ret();
    let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
    // SAFETY: this SysV leaf preserves the VM and cage registers and
    // returns the compressed closure offset or zero.
    let probe: unsafe extern "C" fn(*const u32, *const u32) -> u32 =
        unsafe { core::mem::transmute(entry) };
    let mut vm = vec![0; VM_OFF_CUR_MODULE_ID.max(VM_OFF_JIT_DEPTH) / 4 + 1];
    vm[VM_OFF_CUR_MODULE_ID / 4] = module;
    let test = |kind, id, module| {
        let mut cage = [0; 3 + CL_OFF_MOD_ID / 4];
        cage[2] = 0xffff_ff00 | u32::from(kind);
        cage[3] = id;
        cage[2 + CL_OFF_MOD_ID / 4] = module;
        // SAFETY: both arrays cover every read and the code is live.
        unsafe { probe(vm.as_ptr(), cage.as_ptr()) }
    };
    for kind in 0..=u8::MAX {
        assert_eq!(
            test(kind, ID, module),
            if kind == CELL_CLOSURE { 8 } else { 0 }
        );
    }
    for bit in 0..32 {
        assert_eq!(test(CELL_CLOSURE, ID ^ (1 << bit), module), 0);
        assert_eq!(test(CELL_CLOSURE, ID, module ^ (1 << bit)), 0);
    }
    if preflight {
        let max = C_AOT_MAX_DEPTH;
        let mut cage = [0; 3 + CL_OFF_MOD_ID / 4];
        cage[2] = u32::from(CELL_CLOSURE);
        cage[3] = ID;
        for (active, aot, depth, expected) in [
            (0, max - 1, max - 2, 8),
            (0, max, 0, 0),
            (0, 0, max - 1, 0),
            (1, 0, 0, 0),
            (1 << 31, 0, 0, 0),
        ] {
            vm[VM_OFF_CUR_MODULE_ID / 4] = active;
            vm[VM_OFF_AOT_DEPTH / 4] = aot;
            vm[VM_OFF_JIT_DEPTH / 4] = depth;
            // SAFETY: the same live leaf and complete field arrays.
            assert_eq!(unsafe { probe(vm.as_ptr(), cage.as_ptr()) }, expected);
        }
    }
}

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
#[test]
fn function_identity_uses_the_full_id_and_the_live_module() {
    use super::*;
    use crate::arch::CodeBuf;
    use crate::driver_jit::JitEngine;

    let mut jit = JitEngine::new(Default::default());
    let function = 0x8000_0042;
    for kind in [CELL_CLOSURE, CELL_NATIVE_FN] {
        let mut buf = CodeBuf::new();
        let miss = buf.new_label();
        let done = buf.new_label();
        let mut a = X64Asm::new(&mut buf);
        a.push(R_VM);
        a.push(R_CAGE);
        a.mov_rr(R_CAGE, Gpr::Rdi);
        a.mov_rr(R_VM, Gpr::Rsi);
        a.mov_ri32(SCR0, 8);
        if kind == CELL_CLOSURE {
            guard_known_closure(&mut a, function, miss);
        } else {
            guard_known_native(&mut a, function, miss);
        }
        a.mov_ri32(SCR0, 1);
        a.jmp(done);
        a.buf.bind(miss);
        a.xor32_rr(SCR0, SCR0);
        a.buf.bind(done);
        a.pop(R_CAGE);
        a.pop(R_VM);
        a.ret();
        let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
        // SAFETY: the stub implements this ABI, preserves its callee-saved registers
        // and only reads the initialized words at the field offsets used below.
        let check: unsafe extern "C" fn(*const u32, *const u32) -> u32 =
            unsafe { core::mem::transmute(entry) };
        let mut receiver = [0u32; 2 + CL_OFF_MOD_ID / 4 + 1];
        let mut state = [0u32; VM_OFF_CUR_MODULE_ID / 4 + 1];
        for (observed_kind, id, module, current) in [
            (kind, function, 0, 0),
            (kind, function, u32::MAX, u32::MAX),
            (kind, function ^ 0x8000_0000, 7, 7),
            (kind, function, 0x1_0001, 1),
            (CELL_OBJECT, function, 0, 0),
        ] {
            state[VM_OFF_CUR_MODULE_ID / 4] = current;
            receiver[2] = 0xabcd_fe00 | u32::from(observed_kind);
            receiver[3] = id;
            receiver[2 + CL_OFF_MOD_ID / 4] = module;
            let expected = observed_kind == kind && id == function
                && (kind == CELL_NATIVE_FN || module == current);
            // SAFETY: both arrays cover the eight-byte offset and all accessed fields.
            assert_eq!(unsafe { check(receiver.as_ptr(), state.as_ptr()) }, u32::from(expected));
        }
    }
}
