//! @ref LLP 0032.003#2.1 — reread both live methods and all private construction dependencies.
use super::*;
use crate::arch::Section;
use ibex_heap::ClosureCell;
use ibex_vm::abi::{StepProof, VmState};
use std::mem::offset_of;

const _: () = assert!(size_of::<StepProof>() == 64);
const BASE: i32 = offset_of!(VmState, step_proof) as i32;
const KEY: i32 = BASE + offset_of!(StepProof, key) as i32;
const HOLDER: i32 = BASE + offset_of!(StepProof, holder) as i32;
const BACKING: i32 = BASE + offset_of!(StepProof, backing) as i32;
const METHOD: i32 = BASE + offset_of!(StepProof, method) as i32;
const FILTER: i32 = BASE + offset_of!(StepProof, filter) as i32;
const NATIVES: i32 = BASE + offset_of!(StepProof, natives) as i32;
const ARRAY: i32 = BASE + offset_of!(StepProof, array) as i32;
const CTOR: i32 = BASE + offset_of!(StepProof, constructor) as i32;
const INITIAL: i32 = BASE + offset_of!(StepProof, initial) as i32;
const PROPS: i32 = BASE + offset_of!(StepProof, props) as i32;
const PROTOTYPE: i32 = BASE + offset_of!(StepProof, prototype) as i32;
const INSTANCE: i32 = offset_of!(ClosureCell, instance_shape) as i32;
const STORAGE: i32 = offset_of!(ClosureCell, props) as i32;

const RECEIVER: i32 = BASE + offset_of!(StepProof, receiver) as i32;
const _: () = assert!(INITIAL + 4 == PROPS && INSTANCE + 4 == STORAGE);

pub(super) fn queue(a: &mut X64Asm<'_>, p: &Plan, miss: Label, fill: bool) {
    a.mov_rm32(SCR1, R_VM, VM_OFF_ARRAY_PUSH_CLEAN_EPOCH as i32);
    a.mov_rm32(SCR2, R_VM, VM_OFF_PROTO_EPOCH as i32);
    a.cmp32_rr(SCR1, SCR2);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR0, R_VM, VM_OFF_ARRAY_PROTO as i32);
    nested::check_methods(a, p.push, p.pop, miss);
    if fill {
        a.mov_rm32(SCR0, R_VM, VM_OFF_ARRAY_PROTO as i32);
        a.mov_rm64_sib(SCR1, R_CAGE, SCR0, 1, offset_of(p.push.slot));
        a.mov_mr64(R_VM, NATIVES, SCR1);
    }
    p.array.load(a, R_VM, R_CAGE, SCR0, SCR1, miss);
    crate::arch::x86_64_call::guard_known_native(a, BuiltinId::ArrayCtor as u32, miss);
    if fill {
        a.mov_mr32(R_VM, ARRAY, SCR2);
    }
    p.constructor.load(a, R_VM, R_CAGE, SCR0, SCR1, miss);
    crate::arch::x86_64_call::guard_known_closure(a, p.layout.id, miss);
    p.layout.guard_direct_entry(a, miss);
    if fill {
        a.mov_mr32(R_VM, CTOR, SCR2);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, INSTANCE);
        a.mov_mr32(R_VM, INITIAL, SCR0);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, STORAGE);
        a.mov_mr32(R_VM, PROPS, SCR0);
    }
    p.layout.guard_fields(a, miss, 12, 1, 1);
    let header = u64::from(p.shape) << 32 | (12 << 16) | u64::from(CELL_OBJECT);
    a.mov_ri64(SCR0, header);
    a.cmp_rr(Rdi, SCR0);
    a.jcc(Cc::Ne, miss);
    if fill {
        a.sar_imm(SCR3, 32);
        a.mov_mr32(R_VM, PROTOTYPE, SCR3);
    }
}

pub(in super::super::super) struct Links {
    key: u64,
    first: u16,
    second: u16,
}

impl Links {
    pub(in super::super::super) fn select(method: Method, p: &Plan) -> Option<Self> {
        // An eight-bit module and four fourteen-bit fields fill one
        // word. The nonzero final shape keeps the invalid key reserved.
        let fields = [method.id, p.body.method.id, p.layout.id, p.shape];
        if method.module >= 256
            || fields.iter().any(|&v| v >= (1 << 14))
            || p.shape == 0
            || p.push.slot.checked_add(1)? != p.pop.slot
            || std::env::var_os("IBEX_JIT_NO_STEP_PROOF").is_some()
        {
            return None;
        }
        let key = fields.into_iter().fold(u64::from(method.module), |acc, x| {
            (acc << 14) | u64::from(x)
        });
        Some(Self {
            key,
            first: method.overflow_slot()?,
            second: p.body.method.overflow_slot()?,
        })
    }

    pub(in super::super::super) fn identity(&self, a: &mut X64Asm<'_>, miss: Label) {
        a.mov_ri64(SCR1, self.key);
        a.cmp_rm64(SCR1, R_VM, KEY);
        a.jcc(Cc::Ne, miss);
        a.cmp_rm64(SCR0, R_VM, RECEIVER);
        a.jcc(Cc::Ne, miss);
    }

    // Existing proof only. The caller can send a cold key straight to
    // its original continuation instead of filling the row.
    pub(in super::super::super) fn hit(
        &self,
        a: &mut X64Asm<'_>,
        method: Method,
        p: &Plan,
        fill: Label,
        miss: Label,
        parent: bool,
    ) {
        // The key describes the immutable closure headers and the exact
        // result of the constructor's single write. Each site still reads
        // its own slot numbers with fresh capacity checks.
        self.identity(a, fill);
        a.mov32_rr(SCR0, SCR0);
        a.cmp32_mi_sib(R_CAGE, SCR0, 4, method.shape as i32);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi(
            R_VM,
            VM_OFF_PROTO_MUTATION_EPOCH as i32,
            method.epoch as i32,
        );
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR1, R_VM, HOLDER);
        a.mov_rm32(SCR2, R_VM, BACKING);
        a.cmp_rm_sib(false, SCR1, R_CAGE, SCR0, OBJ_OFF_PROTO as i32);
        a.jcc(Cc::Ne, miss);
        a.cmp_rm_sib(false, SCR2, R_CAGE, SCR1, OBJ_OFF_OVERFLOW as i32);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi_sib(
            R_CAGE,
            SCR2,
            SVA_OFF_LEN as i32,
            i32::from(self.first.max(self.second)),
        );
        a.jcc(Cc::Be, miss);
        for (src, slot) in [(METHOD, self.first), (FILTER, self.second)] {
            a.mov_rm32(SCR1, R_VM, src);
            a.cmp_rm_sib(
                false,
                SCR1,
                R_CAGE,
                SCR2,
                SVA_OFF_DATA as i32 + 4 * i32::from(slot),
            );
            a.jcc(Cc::Ne, miss);
        }
        // The owner, holder and method values are live even in the
        // constructor loop. Its checked writes cannot reach any of
        // the private queue dependencies below (Plan::stable_during).
        let done = a.buf.new_label();
        if parent {
            a.movq_gpr_xmm(SCR1, crate::arch::x86_64_enc::Xmm::Xmm2);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::Ne, done);
        }
        a.mov_rm32(SCR1, R_VM, VM_OFF_ARRAY_PUSH_CLEAN_EPOCH as i32);
        a.cmp_rm32(SCR1, R_VM, VM_OFF_PROTO_EPOCH as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR0, R_VM, VM_OFF_ARRAY_PROTO as i32);
        p.pop.guard(a, miss);
        a.mov_rm64(SCR1, R_VM, NATIVES);
        a.cmp_rm_sib(true, SCR1, R_CAGE, SCR0, offset_of(p.push.slot));
        a.jcc(Cc::Ne, miss);
        globals(a, p, miss);
        // Check the adjacent initial shape and storage pointer together.
        // The prototype slot itself is still mutable on an unchanged shape.
        a.mov_rm32(SCR0, R_VM, PROPS);
        a.mov_rm64(SCR1, R_VM, INITIAL);
        a.cmp_rm_sib(true, SCR1, R_CAGE, Rcx, INSTANCE);
        a.jcc(Cc::Ne, miss);
        p.layout.props.guard(a, miss);
        a.mov_rm32(SCR1, R_VM, PROTOTYPE);
        a.cmp_rm_sib(false, SCR1, R_CAGE, SCR0, offset_of(p.layout.props.slot));
        a.jcc(Cc::Ne, miss);
        p.layout.guard_direct_entry(a, miss);
        a.buf.bind(done);
    }
    pub(super) fn emit(&self, a: &mut X64Asm<'_>, method: Method, p: &Plan, miss: Label) {
        let section = a.buf.active;
        let fill = a.buf.new_label();
        let done = a.buf.new_label();

        self.hit(a, method, p, fill, miss, false);
        if section == Section::Far {
            a.jmp(done);
        }
        a.buf.set_section(Section::Far);
        a.buf.bind(fill);
        // R8 holds the checked prototype. Only the complete pair lookup
        // and original queue proof can publish a replacement.
        a.xor32_rr(SCR1, SCR1);
        a.mov_mr64(R_VM, KEY, SCR1);
        a.mov_mr64(R_VM, RECEIVER, SCR0);
        method.guard_pair(&p.body.method, a, miss);
        a.mov_mr32(R_VM, HOLDER, R8);
        a.mov_mr32(R_VM, FILTER, SCR0);
        a.mov_rm32_sib(SCR2, R_CAGE, R8, 1, OBJ_OFF_OVERFLOW as i32);
        a.mov_mr32(R_VM, BACKING, SCR2);
        a.mov_rm32_sib(
            SCR0,
            R_CAGE,
            SCR2,
            1,
            SVA_OFF_DATA as i32 + 4 * i32::from(self.first),
        );
        a.mov_mr32(R_VM, METHOD, SCR0);
        queue(a, p, miss, true);
        a.mov_ri64(SCR1, self.key);
        a.mov_mr64(R_VM, KEY, SCR1);
        if section != Section::Far {
            a.jmp(done);
            a.buf.set_section(section);
        }
        a.buf.bind(done);
    }
}

// Use the known constructor offset only after matching the live global
// slot. A common shape and split verify both source slots with one guard.
fn globals(a: &mut X64Asm<'_>, p: &Plan, miss: Label) {
    if let (Global::Overflow { shape, slot, cap }, Global::Inline(field)) = (p.constructor, p.array)
        && p.constructor.covers(field)
    {
        a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        a.mov32_rr(SCR2, SCR0);
        check_backing(a, [R_CAGE, SCR0, SCR1], shape, cap, slot, miss);
        a.mov_rm32(SCR1, R_VM, ARRAY);
        a.cmp_rm_sib(false, SCR1, R_CAGE, SCR2, offset_of(field.slot));
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(Rcx, R_VM, CTOR);
        a.cmp_rm_sib(
            false,
            Rcx,
            R_CAGE,
            SCR0,
            SVA_OFF_DATA as i32 + 4 * i32::from(slot),
        );
    } else {
        if !p.constructor.load_pair(a, p.array, miss) {
            p.constructor.load(a, R_VM, R_CAGE, Rcx, SCR1, miss);
            p.array.load(a, R_VM, R_CAGE, SCR0, SCR1, miss);
        }
        a.cmp_rm32(SCR0, R_VM, ARRAY);
        a.jcc(Cc::Ne, miss);
        a.cmp_rm32(Rcx, R_VM, CTOR);
    }
    a.jcc(Cc::Ne, miss);
}
