//! @ref LLP 0032.002#2.4 — an ordinary field forwards the first argument to push.
use super::*;

#[derive(Clone, Copy, Debug)]
pub(in crate::arch) struct Append {
    pub(super) field: ObjectSlot,
    pub(super) method: ObjectSlot,
}

// The outer wrapper is normally too call-heavy. Admit it only when the
// inner method already qualifies for guarded inline append at this site.
pub(crate) fn forwards_append(vm: &Vm, module: u32, id: u32, ins: &[DecodedInst]) -> bool {
    if ins.len() != 4 {
        return false;
    }
    let Some((_, _, ic)) = wrapper(vm, module, id, ins) else {
        return false;
    };
    let Some(IcHint::ProtoJsMethod {
        recv_shape_id,
        fn_id,
        proto_hops: 1,
        ..
    }) = ObjectSlot::hint(vm, module, id, ic)
    else {
        return false;
    };
    Append::select(vm, module, fn_id, recv_shape_id).is_some()
        && std::env::var_os("IBEX_JIT_NO_FORWARD_APPEND").is_none()
}

pub(super) fn wrapper(
    vm: &Vm,
    module: u32,
    id: u32,
    ins: &[DecodedInst],
) -> Option<(ObjectSlot, u16, u8)> {
    let v = vm.modules.get(module as usize)?.view();
    let meta = v.function_meta(id)?;
    if meta.num_params != 1
        || meta.exc_count != 0
        || meta.flags != 0
        || meta.num_upvalues != 0
        || meta.code_len > 24
    {
        return None;
    }
    let [load, get, call, ret] = ins else {
        return None;
    };
    let Op::LoadThis(r) = load.op else {
        return None;
    };
    let Op::GetById {
        obj,
        dst,
        ic: field,
        ..
    } = get.op
    else {
        return None;
    };
    let Op::CallProp1 {
        obj: arr,
        atom,
        ic,
        a0: 0,
        ..
    } = call.op
    else {
        return None;
    };
    if r == 0 || dst == 0 || obj != r || arr != dst || ret.op != Op::RetUndef || field == ic {
        return None;
    }
    Some((ObjectSlot::own(vm, module, id, field)?, atom, ic))
}

impl Append {
    // SCR0 is a wrapper, RDI a packed object. Leave the guarded array
    // and its young backing in SCR3 and SCR2 for the caller's capacity test.
    pub(super) fn guard_backing(self, a: &mut X64Asm<'_>, empty: bool, miss: Label) {
        forward::untag_object(a, miss);
        self.field.read(a, miss);
        forward::loaded_array_prototype(a, miss);
        if empty {
            a.cmp32_mi_sib(R_CAGE, SCR0, 4, 0);
            a.jcc(Cc::Ne, miss);
        }
        a.cmp32_mi_sib(
            R_CAGE,
            SCR0,
            0,
            (ibex_heap::ElementsKind::PackedValues as i32) << 16 | CELL_ARRAY as i32,
        );
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR3, SCR0);
        a.mov32_rr(SCR0, SCR2);
        self.method.read(a, miss);
        crate::arch::x86_64_call::guard_known_native(a, BID_ARRAY_PUSH, miss);
        a.mov_rm32(SCR0, R_VM, VM_OFF_ARRAY_PUSH_CLEAN_EPOCH as i32);
        a.mov_rm32(SCR1, R_VM, VM_OFF_PROTO_EPOCH as i32);
        a.cmp32_rr(SCR0, SCR1);
        a.jcc(Cc::Ne, miss);
        // Restrict writes to preallocated nursery storage.
        a.mov_rm32_sib(SCR2, R_CAGE, SCR3, 1, ARR_OFF_STORAGE as i32);
        a.test32_rr(SCR2, SCR2);
        a.jcc(Cc::E, miss);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
        a.cmp32_rr(SCR2, SCR1);
        a.jcc(Cc::B, miss);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_PTR as i32);
        a.cmp32_rr(SCR2, SCR1);
        a.jcc(Cc::Ae, miss);
    }

    pub(in crate::arch) fn select(vm: &Vm, module: u32, id: u32, shape: u32) -> Option<Self> {
        let v = vm.modules.get(module as usize)?.view();
        let meta = v.function_meta(id)?;
        if meta.code_len > 24 {
            return None;
        }
        let ins = decode_all(v.function_code(&meta)?).ok()?;
        let (field, atom, ic) = wrapper(vm, module, id, &ins)?;
        if v.string_to_rust(u32::from(atom))? != "push"
            || std::env::var_os("IBEX_JIT_NO_INLINE_APPEND").is_some()
        {
            return None;
        }
        if field.shape != shape {
            return None;
        }
        Some(Self {
            field,
            method: ObjectSlot::prototype(vm, module, id, ic, BuiltinId::ArrayPush)?,
        })
    }
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn emit_append_call(
        &mut self,
        plan: Append,
        arg: crate::hir::ValId,
        epoch: u32,
        miss: Label,
        hit: Label,
    ) {
        // The direct call has guarded the wrapper and reserved stack and
        // fuel. Read both the current native function and receiver field.
        // On a miss CallProp reloads the receiver before ordinary lookup.
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm32(SCR0, R_VM, VM_OFF_ARRAY_PROTO as i32);
        plan.method.read(&mut a, miss);
        crate::arch::x86_64_call::guard_known_native(&mut a, BID_ARRAY_PUSH, miss);
        a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT - 8);
        plan.field.read(&mut a, miss);
        let grow = a.buf.parent_slot.is_some()
            && a.buf.active == crate::arch::Section::Hot
            && std::env::var_os("IBEX_JIT_NO_PARENT_GROW").is_none()
            && std::env::var_os("IBEX_JIT_NO_CALLER_GROW").is_none();
        if grow {
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 32, SCR0);
        }
        self.load_gp(SCR3, arg);
        let done = self.buf.new_label();
        let slow = if grow { self.buf.new_label() } else { miss };
        self.emit_inline_push(epoch, miss, slow, done);
        if grow {
            self.buf.set_section(crate::arch::Section::Far);
            self.buf.bind(slow);
            self.grow_append(arg, done, miss);
            self.buf.set_section(crate::arch::Section::Hot);
        }
        // The append has committed. Nothing can fail before its one
        // entry tick and the wrapper's undefined result are visible.
        self.buf.bind(done);
        let mut a = X64Asm::new(&mut self.buf);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
        a.mov_ri32(SCR0, STATUS_OK);
        a.jmp(hit);
    }

    // @ref LLP 0032.002#2.1 — on a full array the native push helper
    // can reserve a new backing without a call to JS or a safepoint.
    fn grow_append(&mut self, arg: crate::hir::ValId, done: Label, miss: Label) {
        use Gpr::{Rbp, Rsp};
        use ibex_vm::jit_rt::JitHelperId;
        self.load_gp(SCR3, arg);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm64(SCR2, Rbp, OFF_TMP_OUT - 32);
        guard_growth(&mut a, miss);
        a.mov_mr64(Rbp, OFF_TMP_OUT - 40, SCR3);
        // Keep the entire argument set for the original call on refusal.
        self.emit_save_caller_regs(0x1e, 0x3fff);
        let mut a = X64Asm::new(&mut self.buf);
        a.sub_ri32(Rsp, 16);
        a.lea(Rax, Rbp, OFF_TMP_OUT - 48);
        a.mov_mr64(Rsp, 0, Rax);
        a.mov_ri32(R9, 1);
        a.lea(R8, Rbp, OFF_TMP_OUT - 40);
        a.mov_rm64(Rcx, Rbp, OFF_TMP_OUT - 32);
        a.mov_ri32(Rdx, BID_ARRAY_PUSH as i32);
        a.mov_rr(Rsi, R_CAGE);
        a.mov_rr(Rdi, R_VM);
        let slot = self.buf.parent_slot.take();
        self.emit_call_helper(JitHelperId::TryCallNativeFast);
        self.buf.parent_slot = slot;
        X64Asm::new(&mut self.buf).add_ri32(Rsp, 16);
        self.emit_restore_caller_regs(0x1e, 0x3fff);
        let mut a = X64Asm::new(&mut self.buf);
        a.test32_rr(Rax, Rax);
        a.jcc(Cc::E, miss);
        a.jmp(done);
    }
}

// SCR2 holds the receiver and SCR3 the argument. Preserve the argument for push.
fn guard_growth(a: &mut X64Asm<'_>, miss: Label) {
    a.cmp32_mi(R_VM, VM_OFF_GC_STRESS as i32, 0);
    a.jcc(Cc::Ne, miss);
    // A numeric argument could box before growth refuses. An old
    // destination could enter the barrier and expire the run's proofs.
    a.mov_rr(SCR0, SCR3);
    forward::untag_object(a, miss);
    a.mov_rr(SCR0, SCR2);
    forward::loaded_array_prototype(a, miss);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, ARR_OFF_STORAGE as i32);
    let fresh = a.buf.new_label();
    a.sub_rm32(SCR0, R_VM, VM_OFF_NURSERY_START as i32);
    a.cmp_rm32(SCR0, R_VM, VM_OFF_NURSERY_SIZE as i32);
    a.jcc(Cc::Ae, miss);
    a.test32_rr(SCR2, SCR2);
    a.jcc(Cc::E, fresh);
    a.sub_rm32(SCR2, R_VM, VM_OFF_NURSERY_START as i32);
    a.cmp_rm32(SCR2, R_VM, VM_OFF_NURSERY_SIZE as i32);
    a.jcc(Cc::Ae, miss);
    a.buf.bind(fresh);
}

#[test]
fn append_growth_requires_an_object_and_young_destinations() {
    use crate::driver_jit::JitEngine;
    use ibex_vm::abi::VmState;
    let mut buf = CodeBuf::new();
    let miss = buf.new_label();
    let end = buf.new_label();
    let mut a = X64Asm::new(&mut buf);
    a.push(R_VM);
    a.push(R_CAGE);
    a.mov_rr(R_VM, Gpr::Rdi);
    a.mov_rr(R_CAGE, Gpr::Rsi);
    a.mov_rr(SCR3, Gpr::Rcx);
    guard_growth(&mut a, miss);
    a.mov_rr(SCR0, SCR3);
    a.jmp(end);
    a.buf.bind(miss);
    a.xor32_rr(SCR0, SCR0);
    a.buf.bind(end);
    a.pop(R_CAGE);
    a.pop(R_VM);
    a.ret();
    let mut jit = JitEngine::new(Default::default());
    let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
    // SAFETY: SysV leaf above takes VM, cage, receiver and argument. It
    // restores both pinned registers and returns zero or the intact value.
    let probe: unsafe extern "C" fn(*const u32, *const u32, u64, u64) -> u64 =
        unsafe { core::mem::transmute(entry) };
    let mut vm = vec![0u32; size_of::<VmState>() / 4];
    vm[VM_OFF_NURSERY_START / 4] = 256;
    vm[VM_OFF_NURSERY_SIZE / 4] = 512;
    let item = VAL_PTAG_OBJECT | 512;
    let check = |offset: usize, backing: u32, arg: u64| {
        let mut cage = [0u32; 256];
        cage[offset / 4] = u32::from(CELL_ARRAY) | (1 << 16);
        cage[(offset + ARR_OFF_STORAGE) / 4] = backing;
        // SAFETY: both arrays cover every accessed word. Only the receiver
        // is dereferenced. The prototype and props fields are zero.
        unsafe { probe(vm.as_ptr(), cage.as_ptr(), VAL_PTAG_OBJECT | offset as u64, arg) }
    };
    assert_eq!(check(256, 384, item), item);
    assert_eq!(check(256, 0, item), item);
    assert_eq!(check(256, 384, 1.5_f64.to_bits()), 0);
    for old in [128, 768] {
        assert_eq!(check(old, 384, item), 0);
        assert_eq!(check(256, old as u32, item), 0);
    }
}
