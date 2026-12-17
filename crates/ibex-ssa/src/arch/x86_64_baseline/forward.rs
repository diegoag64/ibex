//! Speculative inlining of small argument forwarders and read-only methods.
//! On a miss, replay the original wrapper or the caller's method instruction.
//! @ref LLP 0032.002#2.4 — forward rest arguments only to guarded apply
//! @ref LLP 0029#3.2 — reserve guest stack and commit inlined ticks on success

use super::super::x86_64_call::{guard_known_closure, guard_known_native};
use super::*;
pub(super) mod rest;
use rest::wrapper;
mod writer;
pub(super) mod prefix;
use ibex_heap::{CellKind, ClosureCell};
use ibex_value::{SmallValue, Value};
use ibex_vm::array::{array_get, array_len};
use ibex_vm::array_generic::is_array_cell;
pub(super) use writer::{compile as compile_writer, sample_closure};

// @ref LLP 0032.002#2.4 — read the live object slot before using an intrinsic
pub(super) fn direct_builtins() -> bool {
    std::env::var_os("IBEX_JIT_NO_DIRECT_BUILTINS").is_none()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ObjectSlot {
    pub(super) shape: u32,
    pub(super) slot: u16,
}

impl ObjectSlot {
    pub(super) fn sample(self, vm: &Vm, value: Value) -> Option<Value> {
        let ptr = value.as_ptr().filter(|_| value.is_object())?;
        // SAFETY: object-tagged live input. Only read an in-bounds ordinary slot.
        let header = unsafe { &*vm.heap.ptr_to_raw(ptr).cast::<ibex_heap::CellHeader>() };
        (header.kind() == Some(CellKind::Object)
            && header.extra == self.shape
            && self.slot < header.aux())
        .then(|| ibex_vm::object::read_own_slot(vm, ptr, u32::from(self.slot)))
    }

    pub(super) fn hint(vm: &Vm, module: u32, id: u32, ic: u8) -> Option<IcHint> {
        let pic = vm
            .modules
            .get(module as usize)?
            .ics_storage
            .get(id as usize)?
            .get(ic as usize)?;
        classify_live_pic(
            vm,
            pic,
            vm.shapes.proto_epoch & 0x00ff_ffff,
            vm.shapes.proto_mutation_epoch,
        )
    }

    pub(super) fn own(vm: &Vm, module: u32, id: u32, ic: u8) -> Option<Self> {
        let IcHint::MonoOwnInline { shape_id, slot } = Self::hint(vm, module, id, ic)? else {
            return None;
        };
        Some(Self {
            shape: shape_id,
            slot,
        })
    }

    pub(super) fn prototype(vm: &Vm, module: u32, id: u32, ic: u8, bid: BuiltinId) -> Option<Self> {
        use ibex_vm::abi::{PIC_PROTO_INLINE, SYNTH_SHAPE_FUNCTION};
        let pic = vm
            .modules
            .get(module as usize)?
            .ics_storage
            .get(id as usize)?
            .get(ic as usize)?;
        let e = pic.entries[0];
        let (holder, synth) = match bid {
            BuiltinId::MapKeys | BuiltinId::MapHas | BuiltinId::MapGet => {
                (vm.state.map_proto, ibex_vm::abi::SYNTH_SHAPE_MAP)
            }
            BuiltinId::RegExpExec => (vm.state.regexp_proto, C_SYNTH_SHAPE_REGEXP),
            BuiltinId::ArrayPop | BuiltinId::ArrayPush => {
                (vm.state.array_proto, C_SYNTH_SHAPE_ARRAY)
            }
            BuiltinId::IteratorNext => (vm.state.iter_protos[1], vm.state.iter_obj_shape),
            _ => (vm.state.function_proto, SYNTH_SHAPE_FUNCTION),
        };
        if e.shape_id != synth
            || e.kind_epoch & 255 != PIC_PROTO_INLINE
            || holder.is_null()
            || e.aux_u32 != holder.raw()
            || e.slot >= 512
            || !matches!(
                classify_live_pic(
                    vm,
                    pic,
                    vm.shapes.proto_epoch & 0x00ff_ffff,
                    vm.shapes.proto_mutation_epoch
                ),
                Some(IcHint::ProtoMethod { builtin_id, .. }) if builtin_id == bid as u32
            )
        {
            return None;
        }
        // SAFETY: this is the live intrinsic root, already established as
        // an ordinary holder by classify_live_pic. Compilation cannot GC.
        let header = unsafe { &*vm.heap.ptr_to_raw(holder).cast::<ibex_heap::CellHeader>() };
        let shape = header.extra;
        if !vm.shapes.is_valid_id(shape) || vm.shapes.is_dict(shape) {
            return None;
        }
        Some(Self {
            shape,
            slot: e.slot as u16,
        })
    }

    // SCR0 is a fresh offset. Shape alone does not determine inline capacity.
    pub(super) fn guard(self, a: &mut X64Asm<'_>, miss: Label) {
        self.guard_at(a, R_CAGE, SCR0, SCR1, miss);
    }

    pub(super) fn guard_at(self, a: &mut X64Asm<'_>, cage: Gpr, object: Gpr, temp: Gpr, miss: Label) {
        if let Some(cap) = self.slot.checked_add(1)
            && crate::arch::x86_64_slots::global::compact(a, [cage, object, temp], self.shape, cap, miss, miss)
        { return; }
        a.mov_rm32_sib(temp, cage, object, 1, 4);
        a.cmp32_ri(temp, self.shape as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(temp, cage, object, 1, 0);
        a.cmp32_ri(temp, (i32::from(self.slot) + 1) << 16);
        a.jcc(Cc::B, miss);
        a.and32_ri(temp, 255);
        a.cmp32_ri(temp, i32::from(CELL_OBJECT));
        a.jcc(Cc::Ne, miss);
    }

    pub(super) fn load_slot(self, a: &mut X64Asm<'_>, miss: Label) {
        self.guard(a, miss);
        a.mov_rm32_sib(
            SCR0,
            R_CAGE,
            SCR0,
            1,
            OBJ_OFF_SLOTS as i32 + 4 * i32::from(self.slot),
        );
    }

    // @ref LLP 0032.002#2.4 — load a live data property without assuming
    // its value still has the type seen at compilation.
    pub(super) fn read_value(self, a: &mut X64Asm<'_>, miss: Label) {
        untag_object(a, miss);
        self.load_slot(a, miss);
        call_vm_stub(a, JitStubId::UnpackSv, SCR1);
    }

    pub(super) fn read(self, a: &mut X64Asm<'_>, miss: Label) {
        self.load_slot(a, miss);
        const _: () = assert!(SV_TAG_OBJECT == 0);
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
    }

    pub(super) fn global(self, a: &mut X64Asm<'_>, miss: Label) {
        a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        self.read(a, miss);
    }

    pub(super) fn static_method(self, a: &mut X64Asm<'_>, miss: Label) {
        untag_object(a, miss);
        a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.cmp32_ri(SCR1, CELL_NATIVE_FN as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(
            SCR0,
            R_CAGE,
            SCR0,
            1,
            core::mem::offset_of!(ibex_heap::NativeFnCell, props) as i32,
        );
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        self.read(a, miss);
    }

    // A function without its own property bag can use the current
    // Function.prototype only if it is still the immediate prototype.
    pub(super) fn function_method(self, a: &mut X64Asm<'_>, miss: Label) {
        Self::function_receiver(a, miss);
        self.read(a, miss);
    }

    fn function_receiver(a: &mut X64Asm<'_>, miss: Label) {
        const {
            use core::mem::offset_of;
            use ibex_heap::NativeFnCell;
            assert!(offset_of!(ClosureCell, props) == offset_of!(NativeFnCell, props));
            assert!(offset_of!(ClosureCell, proto) == offset_of!(NativeFnCell, proto));
        }
        a.mov32_rr(SCR0, SCR0);
        a.mov_rm32_sib(
            SCR1,
            R_CAGE,
            SCR0,
            1,
            core::mem::offset_of!(ClosureCell, props) as i32,
        );
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(
            SCR1,
            R_CAGE,
            SCR0,
            1,
            core::mem::offset_of!(ClosureCell, proto) as i32,
        );
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUNCTION_PROTO as i32);
        a.cmp32_rr(SCR0, SCR1);
        a.jcc(Cc::Ne, miss);
    }
}

struct Method {
    id: u32,
    ic: u8,
    atom: u16,
    bid: BuiltinId,
}

// Mirror inline_try_array_is_array. Proxies require the full operation.
pub(super) fn is_array(a: &mut X64Asm<'_>, regs: Gpr, arg: u8, miss: Label) {
    let no = a.buf.new_label();
    let yes = a.buf.new_label();
    let done = a.buf.new_label();
    a.mov_rm64(SCR0, regs, offset(arg));
    check_tag(a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, no);
    a.mov32_rr(SCR0, SCR0);
    a.mov_rm32(SCR1, R_VM, VM_OFF_ARRAY_PROTO as i32);
    a.cmp32_rr(SCR0, SCR1);
    a.jcc(Cc::E, yes);
    a.movzx_rm8_sib(SCR0, R_CAGE, SCR0, 1, 0);
    a.cmp32_ri(SCR0, CellKind::Proxy as i32);
    a.jcc(Cc::E, miss);
    a.cmp32_ri(SCR0, CELL_ARRAY as i32);
    a.jcc(Cc::Ne, no);
    a.buf.bind(yes);
    a.mov_ri64(SCR0, VAL_ETAG_TRUE);
    a.jmp(done);
    a.buf.bind(no);
    a.mov_ri64(SCR0, VAL_ETAG_FALSE);
    a.buf.bind(done);
}

pub(super) fn untag_object(a: &mut X64Asm<'_>, miss: Label) {
    check_tag(a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, miss);
    a.mov32_rr(SCR0, SCR0);
}

// SCR0 is the unshadowed array and SCR2 its direct intrinsic prototype.
pub(super) fn array_prototype(a: &mut X64Asm<'_>, obj: u8, miss: Label) {
    a.mov_rm64(SCR0, REGS, offset(obj));
    loaded_array_prototype(a, miss);
}

pub(super) fn loaded_array_prototype(a: &mut X64Asm<'_>, miss: Label) {
    untag_object(a, miss);
    a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.cmp32_ri(SCR1, CELL_ARRAY as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, ARR_OFF_PROPS as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, ARR_OFF_PROTO as i32);
    a.mov_rm32(SCR2, R_VM, VM_OFF_ARRAY_PROTO as i32);
    a.cmp32_rr(SCR1, SCR2);
    a.jcc(Cc::Ne, miss);
}

// @ref LLP 0032.003#2.3 — the slot identifies the current method location.
// Reload its current value on every lookup. Callers must still guard the
// native ID at the call and preserve the method across intervening exits.
pub(super) fn array_method(
    a: &mut X64Asm<'_>,
    (vm, module, id): (&Vm, u32, u32),
    obj: u8,
    atom: u16,
    ic: u8,
    bid: BuiltinId,
    miss: Label,
) -> Option<()> {
    let done = if std::env::var_os("IBEX_JIT_NO_ARRAY_METHOD").is_none()
        && let Some(slot) = ObjectSlot::prototype(vm, module, id, ic, bid)
    {
        let slow = a.buf.new_label();
        array_prototype(a, obj, slow);
        a.mov32_rr(SCR0, SCR2);
        slot.read(a, slow);
        // Unrelated changes on Array.prototype can change its shape.
        // Keep the normal PIC path available without retiring the loop.
        a.buf.set_section(Section::Far);
        a.buf.bind(slow);
        Some(a.buf.new_label())
    } else {
        None
    };
    a.mov_rm64(Gpr::Rdx, REGS, offset(obj));
    data_property(a, id, atom, ic, false, miss)?;
    if let Some(done) = done {
        a.jmp(done);
        a.buf.set_section(Section::Hot);
        a.buf.bind(done);
    }
    Some(())
}

pub(super) fn load_cell(a: &mut X64Asm<'_>, miss: Label) {
    load_small_cell(a, miss);
    call_vm_stub(a, JitStubId::UnpackSv, SCR1);
}

pub(super) fn load_small_cell(a: &mut X64Asm<'_>, miss: Label) {
    check_tag(a, VAL_PTAG_CELL);
    a.jcc(Cc::Ne, miss);
    a.mov32_rr(SCR0, SCR0);
    cell_value(a, miss);
}

pub(super) fn cell_value(a: &mut X64Asm<'_>, miss: Label) {
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.cmp32_ri(SCR1, CELL_UPVAL_CELL as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, UPVAL_OFF_VALUE as i32);
}

// @ref LLP 0032.002#2.4 — a likely capture tag can replace the generic unpack
// call only after checking the low bits of the live SmallValue.
pub(super) fn load_upvals(
    a: &mut X64Asm<'_>,
    frame: Option<Inline>,
    code: &[DecodedInst],
    regs: Gpr,
    dst: u8,
    start: u8,
    count: u8,
) -> Option<()> {
    // The shared unpack stub preserves R9. No safepoint can move the
    // closure between these adjacent reads from one bytecode instruction.
    let enabled = std::env::var_os("IBEX_JIT_NO_CAPTURE_UNPACK").is_none();
    if enabled {
        let (base, disp) = frame.map_or((R_FP, FP_OFF_CLOSURE as i32), |f| f.closure);
        a.mov_rm32(Gpr::R9, base, disp);
    }
    for i in 0..count {
        let idx = start.checked_add(i)?;
        let dst = dst.checked_add(i)?;
        if enabled {
            a.mov_rm32_sib(
                SCR0,
                R_CAGE,
                Gpr::R9,
                1,
                (CL_OFF_UPVALS + idx as usize * 4) as i32,
            );
            // Register reuse can mislead this prediction. Always recheck
            // the actual tag before adding a register tag.
            let cell = code.iter().any(|d| {
                matches!(d.op, Op::LoadCell { cell, .. } | Op::StoreCell { cell, .. } if cell == dst)
            });
            unpack(a, if cell { SV_TAG_CELL } else { SV_TAG_OBJECT });
        } else {
            load_small_upval(a, idx, frame);
            call_vm_stub(a, JitStubId::UnpackSv, SCR1);
        }
        a.mov_mr64(regs, offset(dst), SCR0);
    }
    Some(())
}

// All callers load SCR0 with a zero-extending 32-bit read. On a tag
// mismatch the shared stub still sees the complete original SmallValue.
pub(super) fn unpack(a: &mut X64Asm<'_>, hint: u32) {
    let full = match hint {
        SV_TAG_CELL => VAL_PTAG_CELL,
        SV_TAG_OBJECT => VAL_PTAG_OBJECT,
        SV_TAG_STRING => VAL_PTAG_STRING,
        ibex_value::STAG_BIGINT => VAL_PTAG_BIGINT,
        _ => 0,
    };
    if full == 0 {
        call_vm_stub(a, JitStubId::UnpackSv, SCR1);
        return;
    }
    let cold = a.buf.new_label();
    let done = a.buf.new_label();
    if hint == SV_TAG_OBJECT {
        const _: () = assert!(SV_TAG_OBJECT == 0);
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, cold);
    } else {
        a.mov32_rr(SCR1, SCR0);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, hint as i32);
        a.jcc(Cc::Ne, cold);
        a.and32_ri(SCR0, !SV_TAG_MASK);
    }
    a.mov_ri64(SCR1, full);
    a.or_rr(SCR0, SCR1);
    a.buf.bind(done);
    a.buf.set_section(Section::Far);
    a.buf.bind(cold);
    call_vm_stub(a, JitStubId::UnpackSv, SCR1);
    a.jmp(done);
    a.buf.set_section(Section::Hot);
}

const MAX_ARGS: usize = 8;
const MAX_TEMPS: i32 = 32;

#[derive(Clone, Copy)]
enum Input {
    // Only primitives created by the compiler can be embedded.
    Literal(Value),
    Memory(Gpr, i32, Option<Value>),
    Rest(u8),
    // A folded read can be overwritten or discarded, but not materialized.
    Unavailable,
    // A checked array in stable memory, its sampled length and a signed
    // offset. Length plus one i32 always fits exactly in a JS number.
    Length(Gpr, i32, u32, i32),
}

impl Input {
    fn sample(self) -> Option<Value> {
        match self {
            Self::Memory(_, _, sample) => sample,
            Self::Literal(v) => Some(v),
            Self::Rest(_) | Self::Unavailable => None,
            Self::Length(_, _, size, delta) => Some(Value::from_f64(size as f64 + delta as f64)),
        }
    }

    fn load(self, a: &mut X64Asm<'_>, out: Gpr) -> Option<()> {
        match self {
            Self::Memory(base, disp, _) => a.mov_rm64(out, base, disp),
            Self::Literal(v) => a.mov_ri64(out, v.0),
            Self::Rest(_) | Self::Unavailable => return None,
            Self::Length(base, disp, _, delta) => {
                a.mov_rm32(out, base, disp);
                a.mov_rm32_sib(out, R_CAGE, out, 1, 4);
                if delta != 0 {
                    a.add_ri32(out, delta);
                }
                a.cvtsi2sd_r64(F_SCR1, out);
                a.movq_gpr_xmm(out, F_SCR1);
            }
        }
        Some(())
    }
}

struct Trace<'v, 'a> {
    vm: &'v Vm,
    module: u32,
    a: X64Asm<'a>,
    miss: Label,
    temps: i32,
    calls: u8,
    applied: bool,
    nested: Option<Nested>,
    slots: i32,
    checked: Vec<(Gpr, i32)>,
    // Forwarding never modifies a frame or native temporary. Along our
    // one checked path, a successful tag or array guard dominates every
    // later use of that same location.
    fast: bool,
    proofs: [Option<u32>; MAX_TEMPS as usize],
}

// @ref LLP 0032.002#2.4 — retain the wrapper's frame size and single rest
// argument until the entire read-only trace has succeeded.
struct Nested {
    slots: i32,
    arg: Input,
}

// SAFETY: the compile hook runs synchronously on the mutator. Only examine
// live closure objects reached from the pending call. Neither decoding nor
// code emission can collect. No heap offset is retained in published code.
pub(super) fn closure(vm: &Vm, module: u32, v: Value) -> Option<&ClosureCell> {
    let ptr = v.as_ptr().filter(|_| v.is_object())?;
    let raw = vm.heap.ptr_to_raw(ptr);
    let header = unsafe { &*raw.cast::<ibex_heap::CellHeader>() };
    if header.kind() != Some(CellKind::Closure) {
        return None;
    }
    let cl = unsafe { &*raw.cast::<ClosureCell>() };
    (cl.module_id == module).then_some(cl)
}

pub(super) fn sample_upval(vm: &Vm, module: u32, sampled: Value, index: u8) -> Option<SmallValue> {
    let cl = closure(vm, module, sampled)?;
    if u16::from(index) >= cl.header.aux() {
        return None;
    }
    // SAFETY: closure storage has header.aux() trailing SmallValues.
    let sv = unsafe {
        vm.heap
            .ptr_to_raw(sampled.as_ptr()?)
            .add(CL_OFF_UPVALS)
            .cast::<SmallValue>()
            .add(index as usize)
            .read()
    };
    Some(sv)
}

pub(super) fn sample_cell(vm: &Vm, value: Value) -> Option<Value> {
    let ptr = value.as_ptr().filter(|_| value.is_cell())?;
    // SAFETY: this live capture is a cell. Check the header before reading its payload.
    let raw = vm.heap.ptr_to_raw(ptr);
    let header = unsafe { &*raw.cast::<ibex_heap::CellHeader>() };
    if header.kind() != Some(CellKind::UpvalCell) {
        return None;
    }
    Some(vm.unpack_small_value(unsafe { (*raw.cast::<ibex_heap::UpvalCell>()).value }))
}

impl<'v, 'a> Trace<'v, 'a> {
    fn new(vm: &'v Vm, module: u32, a: X64Asm<'a>, miss: Label, fast: bool) -> Self {
        Self {
            vm,
            module,
            a,
            miss,
            temps: 0,
            calls: 0,
            applied: false,
            nested: None,
            slots: 0,
            checked: Vec::new(),
            fast,
            proofs: [None; MAX_TEMPS as usize],
        }
    }

    // @ref LLP 0032.002#2.4 — a tag is a proof only after its runtime guard.
    fn proof(&self, input: Input, hint: u32) -> bool {
        matches!(input, Input::Memory(Gpr::Rsp, disp, _) if self.proofs[disp as usize / 8] == Some(hint))
    }

    fn save_as(&mut self, value: Option<Value>, hint: u32) -> Option<Input> {
        let res = self.save(value)?;
        if self.fast {
            self.proofs[self.temps as usize - 1] = Some(hint);
        }
        Some(res)
    }

    fn unpack_as(&mut self, value: Value, tag: u32) -> Option<Input> {
        let full = match tag {
            SV_TAG_CELL => VAL_PTAG_CELL,
            SV_TAG_OBJECT => VAL_PTAG_OBJECT,
            _ => return None,
        };
        let a = &mut self.a;
        if tag == SV_TAG_OBJECT {
            a.test32_ri(SCR0, SV_TAG_MASK);
            a.jcc(Cc::Ne, self.miss);
        } else {
            a.mov32_rr(SCR1, SCR0);
            a.and32_ri(SCR1, SV_TAG_MASK);
            a.cmp32_ri(SCR1, tag as i32);
            a.jcc(Cc::Ne, self.miss);
            a.and32_ri(SCR0, !SV_TAG_MASK);
        }
        a.mov_ri64(SCR1, full);
        a.or_rr(SCR0, SCR1);
        self.save_as(Some(value), tag)
    }

    fn save(&mut self, value: Option<Value>) -> Option<Input> {
        if self.temps == MAX_TEMPS {
            return None;
        }
        let disp = 8 * self.temps;
        self.temps += 1;
        self.a.mov_mr64(Gpr::Rsp, disp, SCR0);
        Some(Input::Memory(Gpr::Rsp, disp, value))
    }

    fn upval(&mut self, function: Input, index: u8) -> Option<Input> {
        let sampled = function.sample()?;
        let sv = sample_upval(self.vm, self.module, sampled, index)?;
        let value = self.vm.unpack_small_value(sv);
        function.load(&mut self.a, SCR0)?;
        self.a.mov32_rr(SCR0, SCR0);
        self.a.mov_rm32_sib(
            SCR0,
            R_CAGE,
            SCR0,
            1,
            (CL_OFF_UPVALS + 4 * index as usize) as i32,
        );
        if self.fast
            && matches!(sv.tag(), SV_TAG_CELL | SV_TAG_OBJECT)
            && std::env::var_os("IBEX_JIT_NO_CAPTURE_UNPACK").is_none()
        {
            return self.unpack_as(value, sv.tag());
        }
        if std::env::var_os("IBEX_JIT_NO_CAPTURE_UNPACK").is_none() {
            unpack(&mut self.a, sv.tag());
        } else {
            call_vm_stub(&mut self.a, JitStubId::UnpackSv, SCR1);
        }
        self.save(Some(value))
    }

    fn cell(&mut self, input: Input) -> Option<Input> {
        let sample = sample_cell(self.vm, input.sample()?)?;
        if self.proof(input, SV_TAG_CELL) && sample.is_object() {
            let Input::Memory(b, d, _) = input else {
                return None;
            };
            self.a.mov_rm32(SCR0, b, d);
            cell_value(&mut self.a, self.miss);
            return self.unpack_as(sample, SV_TAG_OBJECT);
        }
        input.load(&mut self.a, SCR0)?;
        load_cell(&mut self.a, self.miss);
        self.save(Some(sample))
    }

    fn tail(&mut self, callee: Input, args: [Input; 3]) -> Option<Input> {
        let id = closure(self.vm, self.module, callee.sample()?)?
            .header
            .extra;
        let m = self.vm.modules.get(self.module as usize)?;
        let view = m.view();
        let meta = view.function_meta(id)?;
        if meta.code_len > 96 || m.funcs.get(id as usize)?.code.is_null() {
            return None;
        }
        let body = decode_all(view.function_code(&meta)?).ok()?;
        if wrapper(&meta, &body)? != 2 {
            return None;
        }
        let slots = i32::from(meta.num_regs).max(args.len() as i32);
        callee.load(&mut self.a, SCR0)?;
        if self.proof(callee, SV_TAG_OBJECT) {
            guard_known_closure(&mut self.a, id, self.miss);
        } else {
            guard_closure(&mut self.a, id, self.miss);
        }
        if self.fast {
            self.slots = slots;
        } else {
            guard_call_stack(&mut self.a, self.miss, slots);
        }
        self.calls += 1;
        self.nested = Some(Nested {
            slots,
            arg: args[2],
        });
        self.body(
            id,
            &body,
            callee,
            Input::Literal(Value::UNDEFINED),
            &args,
            true,
        )
    }

    // The compact PIC probe also handles properties of functions. Require a
    // data hit. Status 2 would need to call a getter, which cannot be replayed.
    fn property(&mut self, id: u32, obj: Option<Input>, atom: u16, ic: u8) -> Option<()> {
        let a = &mut self.a;
        if let Some(obj) = obj {
            obj.load(a, Gpr::Rdx)?;
        } else {
            a.mov_rm32(Gpr::Rdx, R_VM, VM_OFF_GLOBAL_OBJ as i32);
            a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            a.or_rr(Gpr::Rdx, SCR1);
        }
        data_property(a, id, atom, ic, obj.is_none(), self.miss)?;
        Some(())
    }

    fn array(&mut self, input: Input) -> Option<ibex_value::HeapPtr32> {
        let ptr = is_array_cell(self.vm, input.sample()?)?;
        let known = self.proof(input, SV_TAG_OBJECT);
        let a = &mut self.a;
        if self.fast
            && let Input::Memory(b, d, _) = input
        {
            if self.checked.contains(&(b, d)) {
                a.mov_rm32(SCR0, b, d);
                return Some(ptr);
            }
            self.checked.push((b, d));
        }
        input.load(a, SCR0)?;
        if known {
            a.mov32_rr(SCR0, SCR0);
        } else {
            untag_object(a, self.miss);
        }
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.and32_ri(SCR1, C_FLAG_ARRAY_HAS_INDEX_PROPS | 255);
        a.cmp32_ri(SCR1, i32::from(CELL_ARRAY));
        a.jcc(Cc::Ne, self.miss);
        Some(ptr)
    }

    fn index(&mut self, obj: Input, key: Input) -> Option<Input> {
        if self.fast
            && let Input::Literal(key) = key
            && let Some(n) = key.as_f64()
            && n == (n as u16) as f64
        {
            let ptr = is_array_cell(self.vm, obj.sample()?)?;
            if n as usize >= array_len(self.vm, ptr) {
                return None;
            }
            let value = array_get(self.vm, ptr, n as usize);
            if value.is_object() {
                obj.load(&mut self.a, SCR0)?;
                if self.proof(obj, SV_TAG_OBJECT) {
                    self.a.mov32_rr(SCR0, SCR0);
                } else {
                    untag_object(&mut self.a, self.miss);
                }
                region::constant_small_value(&mut self.a, n as u16, self.miss);
                return self.unpack_as(value, SV_TAG_OBJECT);
            }
        }
        let ptr = self.array(obj)?;
        let index = key.sample()?.as_f64()?;
        if index != (index as u32) as f64 || index as usize >= array_len(self.vm, ptr) {
            return None;
        }
        let value = array_get(self.vm, ptr, index as usize);
        let a = &mut self.a;
        // An exact negative displacement from this same array's length
        // needs no floating-point conversion. Test both logical and backing
        // lengths, and replay holes for inherited indexed properties.
        if self.fast
            && value.is_object()
            && let Input::Length(b, d, _, delta) = key
            && delta < 0
            && delta > i32::MIN
            && matches!(obj, Input::Memory(s, t, _) if (s, t) == (b, d))
        {
            region::from_end(a, -delta, self.miss);
            unpack(a, SV_TAG_OBJECT);
            return self.save(Some(value));
        }
        obj.load(a, SCR0)?;
        key.load(a, SCR1)?;
        call_vm_stub(a, JitStubId::GetByVal, Gpr::Rdi);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, self.miss);
        self.save(Some(value))
    }

    fn inline(
        &mut self,
        site: Method,
        callee: Input,
        recv: Input,
        args: &[Input],
    ) -> Option<Input> {
        let cl = closure(self.vm, self.module, callee.sample()?)?;
        self.inline_target(cl.header.extra, callee, recv, args, Some(site))
    }

    fn inline_target(
        &mut self,
        id: u32,
        callee: Input,
        recv: Input,
        args: &[Input],
        method: Option<Method>,
    ) -> Option<Input> {
        let m = self.vm.modules.get(self.module as usize)?;
        let view = m.view();
        let meta = view.function_meta(id)?;
        if !eligible(&meta) || m.funcs.get(id as usize)?.code.is_null() || self.calls >= 3 {
            return None;
        }
        let code = decode_all(view.function_code(&meta)?).ok()?;
        let known = self.proof(callee, SV_TAG_OBJECT);
        let a = &mut self.a;
        callee.load(a, SCR0)?;
        if known {
            guard_known_closure(a, id, self.miss);
        } else {
            guard_closure(a, id, self.miss);
        }
        if let Some(site) = method {
            if direct_builtins()
                && let Some(slot) =
                    ObjectSlot::prototype(self.vm, self.module, site.id, site.ic, site.bid)
            {
                rest::function_method(self.vm, self.module, slot, site, a, self.miss, self.fast);
            } else {
                self.property(site.id, Some(callee), site.atom, site.ic)?;
                guard_native_fn(&mut self.a, site.bid as u32, self.miss);
            }
        }
        let slots = i32::from(meta.num_regs).max(args.len() as i32);
        if self.fast {
            self.slots = self
                .slots
                .max(slots + self.nested.as_ref().map_or(0, |p| p.slots));
        } else if let Some(parent) = &self.nested {
            guard_stack_space(&mut self.a, self.miss, 2, parent.slots + slots);
        } else {
            guard_call_stack(&mut self.a, self.miss, slots);
        }
        self.calls += 1;
        self.body(id, &code, callee, recv, args, false)
    }

    fn numbers(&mut self, x: Input, y: Input) -> Option<()> {
        let a = &mut self.a;
        a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
        for (src, xmm) in [(x, F_SCR0), (y, F_SCR1)] {
            src.load(a, SCR0)?;
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::Ae, self.miss);
            a.movq_xmm_gpr(xmm, SCR0);
        }
        Some(())
    }

    // Follow one forward path. Register moves only update the compiler's
    // bindings, so the wrapper's argument window survives even a late miss.
    fn body(
        &mut self,
        id: u32,
        code: &[DecodedInst],
        function: Input,
        this: Input,
        args: &[Input],
        outer: bool,
    ) -> Option<Input> {
        use Input::Literal;
        let mut regs = [Literal(Value::UNDEFINED); 256];
        regs[..args.len()].copy_from_slice(args);
        let mut i = 0;
        while let Some(di) = code.get(i) {
            let r = |n: u8| regs[n as usize];
            let jump = |target| {
                if target <= di.pc {
                    return None;
                }
                code.binary_search_by_key(&target, |x| x.pc).ok()
            };
            i += 1;
            let (dst, val) = match di.op {
                Op::Ret(src) => return Some(r(src)),
                Op::RetUndef => return Some(Literal(Value::UNDEFINED)),
                Op::NewRestArray { dst, start } if outer && di.pc == 0 => (dst, Input::Rest(start)),
                Op::Mov { dst, src } => (dst, r(src)),
                Op::LoadThis(dst) => (dst, this),
                Op::LoadZero(dst) => (dst, Literal(Value::from_f64(0.0))),
                Op::LoadI8 { dst, imm } => (dst, Literal(Value::from_f64(imm.into()))),
                Op::LoadUndef(dst) => (dst, Literal(Value::UNDEFINED)),
                Op::LoadCell { dst, cell } if !outer && self.calls == 0 => {
                    (dst, self.cell(r(cell))?)
                }
                Op::GetUpval { dst, idx } => (dst, self.upval(function, idx)?),
                Op::GetUpvals { dst, start, count } => {
                    for slot in 0..count {
                        regs[dst.checked_add(slot)? as usize] =
                            self.upval(function, start.checked_add(slot)?)?;
                    }
                    continue;
                }
                Op::GetGlobalById { dst, atom, ic } => {
                    if let Some((arg, method, out)) = self.fixed_array_test(id, &code[i - 1..]) {
                        self.array(r(arg))?;
                        regs[dst as usize] = Input::Unavailable;
                        regs[method as usize] = Input::Unavailable;
                        regs[out as usize] = Literal(Value::TRUE);
                        i += 2;
                        continue;
                    }
                    if direct_builtins()
                        && matches!(code.get(i)?.op, Op::GetById { obj, .. } if obj == dst)
                        && let Some(slot) = ObjectSlot::own(self.vm, self.module, id, ic)
                    {
                        slot.global(&mut self.a, self.miss);
                        regs[dst as usize] = self.save_as(None, SV_TAG_OBJECT)?;
                        continue;
                    } else {
                        self.property(id, None, atom, ic)?;
                    }
                    (dst, self.save(None)?)
                }
                Op::GetById { dst, obj, atom, ic } => {
                    let mut sample = None;
                    if direct_builtins()
                        && i >= 2
                        && matches!(code[i - 2].op, Op::GetGlobalById { dst, .. } if dst == obj)
                        && matches!(code.get(i)?.op, Op::CallThis1 { callee, .. } if callee == dst)
                        && let Some(slot) = ObjectSlot::own(self.vm, self.module, id, ic)
                    {
                        r(obj).load(&mut self.a, SCR0)?;
                        slot.static_method(&mut self.a, self.miss);
                        regs[dst as usize] = self.save_as(None, SV_TAG_OBJECT)?;
                        continue;
                    } else if !outer
                        && self.calls == 0
                        && let Some(slot) = ObjectSlot::own(self.vm, self.module, id, ic)
                    {
                        r(obj).load(&mut self.a, SCR0)?;
                        sample = r(obj).sample().and_then(|v| slot.sample(self.vm, v));
                        untag_object(&mut self.a, self.miss);
                        slot.read(&mut self.a, self.miss);
                        regs[dst as usize] = self.save_as(sample, SV_TAG_OBJECT)?;
                        continue;
                    // Specialize fields of the caller's receiver and arguments.
                    // A global like Array can cache the shape of the native
                    // function's property bag, which needs the ordinary probe.
                    } else if self.calls > 0
                        && matches!(r(obj), Input::Memory(REGS, _, _))
                        && std::env::var_os("IBEX_JIT_NO_METHOD_FIELDS").is_none()
                        && let Some(slot) = ObjectSlot::own(self.vm, self.module, id, ic)
                    {
                        r(obj).load(&mut self.a, SCR0)?;
                        slot.read_value(&mut self.a, self.miss);
                    } else {
                        self.property(id, Some(r(obj)), atom, ic)?;
                    }
                    (dst, self.save(sample)?)
                }
                Op::GetLength { dst, obj } => {
                    if self.fast
                        && let Input::Memory(b, d, _) = r(obj)
                        && self.checked.contains(&(b, d))
                    {
                        let ptr = is_array_cell(self.vm, r(obj).sample()?)?;
                        regs[dst as usize] = Input::Length(b, d, array_len(self.vm, ptr) as u32, 0);
                        continue;
                    }
                    let ptr = self.array(r(obj))?;
                    self.a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, 4);
                    self.a.cvtsi2sd_r64(F_SCR0, SCR0);
                    self.a.movq_gpr_xmm(SCR0, F_SCR0);
                    (
                        dst,
                        self.save(Some(Value::from_f64(array_len(self.vm, ptr) as f64)))?,
                    )
                }
                Op::GetByIdx { dst, obj, idx } => (
                    dst,
                    self.index(r(obj), Literal(Value::from_f64(idx.into())))?,
                ),
                Op::GetByVal { dst, obj, key } => (dst, self.index(r(obj), r(key))?),
                Op::Call3 {
                    dst,
                    callee,
                    a0,
                    a1,
                    a2,
                } if !outer && self.calls == 0 && code.get(i)?.op == Op::Ret(dst) => {
                    return self.tail(r(callee), [r(a0), r(a1), r(a2)]);
                }
                Op::CallThis1 {
                    dst, callee, a0, ..
                } => {
                    // Only the positive, non-Proxy Array.isArray case is pure here.
                    r(callee).load(&mut self.a, SCR0)?;
                    if self.proof(r(callee), SV_TAG_OBJECT) {
                        guard_known_native(&mut self.a, BuiltinId::ArrayIsArray as u32, self.miss);
                    } else {
                        guard_native_fn(&mut self.a, BuiltinId::ArrayIsArray as u32, self.miss);
                    }
                    self.array(r(a0))?;
                    (dst, Literal(Value::TRUE))
                }
                Op::CallProp1 {
                    dst,
                    obj,
                    a0,
                    ic,
                    atom,
                } if outer => {
                    let site = Method {
                        id,
                        ic,
                        atom,
                        bid: BuiltinId::FunctionCall,
                    };
                    (dst, self.inline(site, r(obj), r(a0), &[])?)
                }
                Op::CallProp2 {
                    dst,
                    obj,
                    a0,
                    a1,
                    atom,
                    ic,
                } if outer => {
                    let Input::Rest(start) = r(a1) else {
                        return None;
                    };
                    let site = Method {
                        id,
                        ic,
                        atom,
                        bid: BuiltinId::FunctionApply,
                    };
                    self.applied = true;
                    let first = (start as usize).min(args.len());
                    (dst, self.inline(site, r(obj), r(a0), &args[first..])?)
                }
                Op::Add { dst, a, b } | Op::AddN { dst, a, b } => {
                    if self.fast
                        && let Input::Length(base, disp, len, 0) = r(a)
                        && let Literal(value) = r(b)
                        && let Some(n) = value.as_f64()
                        && n < 0.0
                        && n == (n as i32) as f64
                    {
                        regs[dst as usize] = Input::Length(base, disp, len, n as i32);
                        continue;
                    }
                    self.numbers(r(a), r(b))?;
                    let result = r(a)
                        .sample()
                        .and_then(Value::as_f64)
                        .zip(r(b).sample().and_then(Value::as_f64))
                        .map(|(x, y)| Value::from_f64(x + y));
                    self.a.addsd(F_SCR0, F_SCR1);
                    self.a.ucomisd(F_SCR0, F_SCR0);
                    self.a.jcc(Cc::P, self.miss);
                    self.a.movq_gpr_xmm(SCR0, F_SCR0);
                    (dst, self.save(result)?)
                }
                Op::BitOr { dst, a, b } => {
                    // An integer OR a nonzero constant is truthy. Keep the
                    // actual result live for subsequent uses as well.
                    let Literal(mask) = r(b) else { return None };
                    let mask = mask.as_f64()?;
                    if mask == 0.0 || mask != (mask as i32) as f64 {
                        return None;
                    }
                    let x = r(a).sample()?.as_f64()?;
                    if x != (x as i32) as f64 {
                        return None;
                    }
                    if matches!(r(a), Literal(_)) {
                        regs[dst as usize] =
                            Literal(Value::from_f64(((x as i32) | (mask as i32)) as f64));
                        continue;
                    }
                    if self.fast {
                        // Only fold the integer operation after comparing the
                        // live bits. A different input replays the wrapper.
                        r(a).load(&mut self.a, SCR0)?;
                        self.a.mov_ri64(SCR1, x.to_bits());
                        self.a.cmp_rr(SCR0, SCR1);
                        self.a.jcc(Cc::Ne, self.miss);
                        regs[dst as usize] =
                            Literal(Value::from_f64(((x as i32) | (mask as i32)) as f64));
                        continue;
                    }
                    self.numbers(r(a), r(b))?;
                    self.a.cvttsd2si_r64(SCR0, F_SCR0);
                    self.a.cvtsi2sd_r32(F_SCR1, SCR0);
                    self.a.ucomisd(F_SCR0, F_SCR1);
                    self.a.jcc(Cc::P, self.miss);
                    self.a.jcc(Cc::Ne, self.miss);
                    self.a.or32_ri(SCR0, mask as i32 as u32);
                    self.a.cvtsi2sd_r32(F_SCR0, SCR0);
                    self.a.movq_gpr_xmm(SCR0, F_SCR0);
                    (
                        dst,
                        self.save(Some(Value::from_f64(((x as i32) | (mask as i32)) as f64)))?,
                    )
                }
                Op::Jmp { target } | Op::Jmp32 { target } => {
                    i = jump(target)?;
                    continue;
                }
                Op::JLess { a, b, target } | Op::JLessN { a, b, target } => {
                    if self.fast
                        && let (Literal(x), Literal(y)) = (r(a), r(b))
                    {
                        if x.as_f64()? < y.as_f64()? {
                            i = jump(target)?;
                        }
                        continue;
                    }
                    self.numbers(r(a), r(b))?;
                    // Property reads under a PIC have no compile-time value.
                    // Speculate fallthrough, checking both numbers at runtime.
                    let taken = r(a)
                        .sample()
                        .and_then(Value::as_f64)
                        .zip(r(b).sample().and_then(Value::as_f64))
                        .is_some_and(|(x, y)| x < y);
                    self.a.ucomisd(F_SCR0, F_SCR1);
                    self.a.jcc(Cc::P, self.miss);
                    self.a.jcc(if taken { Cc::Ae } else { Cc::B }, self.miss);
                    if taken {
                        i = jump(target)?;
                    }
                    continue;
                }
                Op::JTrue { cond, target } | Op::JFalse { cond, target } => {
                    let v = r(cond).sample()?;
                    let truth = if let Some(value) = v.as_bool() {
                        value
                    } else {
                        let n = v.as_f64()?;
                        n != 0.0 && !n.is_nan()
                    };
                    // Exact primitive comparison also rules out coercion.
                    if !matches!(r(cond), Literal(_)) {
                        r(cond).load(&mut self.a, SCR0)?;
                        self.a.mov_ri64(SCR1, v.0);
                        self.a.cmp_rr(SCR0, SCR1);
                        self.a.jcc(Cc::Ne, self.miss);
                    }
                    if truth == matches!(di.op, Op::JTrue { .. }) {
                        i = jump(target)?;
                    }
                    continue;
                }
                Op::JNotNullish { cond, target } => {
                    if self.proof(r(cond), SV_TAG_OBJECT) {
                        i = jump(target)?;
                        continue;
                    }
                    r(cond).load(&mut self.a, SCR0)?;
                    for v in [VAL_ETAG_NULL, VAL_ETAG_UNDEFINED] {
                        self.a.mov_ri64(SCR1, v);
                        self.a.cmp_rr(SCR0, SCR1);
                        self.a.jcc(Cc::E, self.miss);
                    }
                    i = jump(target)?;
                    continue;
                }
                _ => return None,
            };
            regs[dst as usize] = val;
        }
        None
    }
}

// @ref LLP 0032.002#2.4 — read-only methods commit one tick only after all guards
pub(super) fn method(
    vm: &Vm,
    module: u32,
    caller: u32,
    op: Op,
    a: &mut X64Asm<'_>,
    miss: Label,
) -> Option<()> {
    let Op::CallProp1 {
        obj, atom, ic, a0, ..
    } = op
    else {
        return None;
    };
    let pic = vm
        .modules
        .get(module as usize)?
        .ics_storage
        .get(caller as usize)?
        .get(ic as usize)?;
    let IcHint::ProtoJsMethod { fn_id, .. } = classify_live_pic(
        vm,
        pic,
        vm.shapes.proto_epoch & 0x00ff_ffff,
        vm.shapes.proto_mutation_epoch,
    )?
    else {
        return None;
    };
    let recv = Input::Memory(REGS, offset(obj), None);
    let arg = Input::Memory(REGS, offset(a0), None);
    a.sub_ri32(Gpr::Rsp, MAX_TEMPS * 8);
    let mut trace = Trace::new(vm, module, X64Asm::new(a.buf), miss, false);
    trace.property(caller, Some(recv), atom, ic)?;
    let function = trace.save(None)?;
    let result = trace.inline_target(fn_id, function, recv, &[arg], None)?;
    // On a miss the common epilogue restores RSP directly from RBP.
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_ri(SCR0, 1);
    a.jcc(Cc::Be, miss);
    result.load(a, SCR0)?;
    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.add_ri32(Gpr::Rsp, MAX_TEMPS * 8);
    Some(())
}

pub(super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    let start = if matches!(code.first()?.op, Op::NewRestArray { .. }) {
        if let Some(fold) = access::copies::fold::compile(vm, module, id, meta, code) {
            return Some(fold);
        }
        Some(wrapper(meta, code)?)
    } else {
        // The baseline selector has already checked ordinary tail callers.
        None
    };
    let fp = crate::snapshot::compiling_frame(vm, module, id)?;
    if fp.mod_id != module
        || fp.argc as usize > MAX_ARGS
        || fp.argc > fp.num_regs as u32
        || closure(vm, module, fp.closure)?.header.extra != id
    {
        return None;
    }
    let base = (fp.regs as usize).checked_sub(vm.roots.reg_stack.as_ptr() as usize)? / 8;
    let params = vm.roots.reg_stack.get(base..base + fp.argc as usize)?;
    let args: Vec<_> = params
        .iter()
        .enumerate()
        .map(|(i, &v)| Input::Memory(REGS, offset(i as u8), Some(v)))
        .collect();
    let function = Input::Memory(R_FP, FP_OFF_CLOSURE as i32, Some(fp.closure));
    let this = Input::Memory(R_FP, FP_OFF_THIS_VAL as i32, Some(fp.this_val));
    let mut baseline = Baseline::new(vm, module, vm.modules.get(module as usize)?.view());
    baseline.prologue(true, false);
    baseline.exits = 1;
    let miss = Baseline::emit_exit(&mut baseline.buf, 0, baseline.deopt);
    let mut a = X64Asm::new(&mut baseline.buf);
    let extra = if start.is_none() {
        SIZE_CALL_FRAME as i32 + 32
    } else {
        0
    };
    a.sub_ri32(Gpr::Rsp, MAX_TEMPS * 8 + extra);
    a.mov_rm32(SCR0, R_FP, FP_OFF_ARGC as i32);
    a.cmp32_ri(SCR0, fp.argc as i32);
    a.jcc(Cc::Ne, miss);
    let mut trace = Trace::new(
        vm,
        module,
        a,
        miss,
        std::env::var_os("IBEX_JIT_NO_FORWARD_GUARDS").is_none(),
    );
    let value = trace.body(id, code, function, this, &args, start.is_some())?;
    if !trace.applied {
        return None;
    }
    let a = &mut trace.a;
    // Sibling calls reuse the guest window. Its maximum size includes
    // the enclosing wrapper when a tail call introduced a second level.
    if trace.fast {
        guard_stack_space(
            a,
            miss,
            if trace.nested.is_some() { 2 } else { 1 },
            trace.slots,
        );
    }
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_ri(SCR0, i32::from(trace.calls));
    let replay = a.buf.new_label();
    a.jcc(Cc::Be, replay);
    // Keep the interpreter's allocation order. Neither allocation path
    // collects or changes the nursery before all checks have succeeded.
    if let Some(Nested {
        arg: Input::Literal(v),
        ..
    }) = &trace.nested
        && let Some(smi) = v.as_f64().and_then(SmallValue::try_from_f64_smi)
        && trace.fast
    {
        rest::single(a, smi, replay);
    } else {
        a.mov_rr(Gpr::Rdi, R_VM);
        a.mov_rr(Gpr::Rsi, R_CAGE);
        let start = if let Some(child) = trace.nested {
            // TryNewRestArray only reads argc and regs. The synthetic window is
            // private to this no-GC call. Neither frame is visible on a retry.
            let base = MAX_TEMPS * 8;
            let argv = base + SIZE_CALL_FRAME as i32;
            child.arg.load(a, SCR0)?;
            a.mov_mr64(Gpr::Rsp, argv + 16, SCR0);
            a.lea(Gpr::Rdx, Gpr::Rsp, base);
            a.lea(SCR0, Gpr::Rsp, argv);
            a.mov_mr64(Gpr::Rdx, FP_OFF_REGS as i32, SCR0);
            a.mov_ri32(SCR0, 3);
            a.mov_mr32(Gpr::Rdx, FP_OFF_ARGC as i32, SCR0);
            2
        } else {
            a.mov_rr(Gpr::Rdx, R_FP);
            start?
        };
        rest::allocate(a, start, replay);
    }
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.sub_ri32(SCR0, i32::from(trace.calls));
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
    value.load(a, SCR0)?;
    // A refill or nursery miss does not invalidate the observed call path.
    a.buf.set_section(Section::Far);
    a.buf.bind(replay);
    a.mov_rr(Gpr::Rdi, R_VM);
    a.mov_rr(Gpr::Rsi, R_FP);
    a.mov_rm64(Gpr::Rdx, R_VM, VM_OFF_FUNCS as i32);
    a.add_ri32(
        Gpr::Rdx,
        i32::try_from(id as usize * SIZE_FUNC_EXEC_META).ok()?,
    );
    a.mov_rr(Gpr::Rcx, OUT);
    a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_HELPERS as i32);
    a.mov_rm64(SCR0, SCR0, JitHelperId::EnterInterpPrepared as i32 * 8);
    a.call_r(SCR0);
    a.jmp(baseline.epilogue);
    a.buf.set_section(Section::Hot);
    baseline.finish(id)
}

#[test]
fn direct_builtins_recheck_globals_function_prototypes_and_proxies() {
    use super::tests::run_mode;

    let predicate = r#"
        function classify(v) { if (Array.isArray(v)) return 2; return 1; }
        const list = [], original = Array;
        let sum = 0, calls = 0;
        for (let i = 0; i < 80; i++) sum += classify(list);
        sum += classify(Array.prototype) + classify({}) + classify(7);
        const pair = Proxy.revocable(list, {});
        sum += classify(pair.proxy);
        pair.revoke();
        try { classify(pair.proxy); } catch (e) { sum += 10; }
        globalThis.Array = { isArray() { calls++; return true; } };
        sum += classify(null);
        globalThis.Array = original;
        Array.isArray = function () { calls++; return false; };
        sum += classify(list);
        print(sum, calls);
    "#;
    let apply = r#"
        function make(fn) { return (receiver, ...args) => fn.apply(receiver, args); }
        const read = x => x, run = make(read), list = [];
        const apply = Function.prototype.apply;
        let sum = 0, calls = 0;
        for (let i = 0; i < 80; i++) sum += run(list, 3);
        Function.prototype.apply = function () { calls++; return 7; };
        sum += run(list, 4);
        Function.prototype.apply = apply;
        sum += run(list, 4);
        Object.setPrototypeOf(read, {
            get apply() { calls++; return function () { calls++; return 11; }; }
        });
        sum += run(list, 4);
        print(sum, calls);
    "#;
    let check = |src: &str, result: &str, compiled: fn(Op) -> bool| {
        for step in [u64::MAX, 7, 3] {
            let expected = run_mode(src, step, false, false, compiled);
            assert_eq!(expected.0, result);
            for stress in [false, true] {
                assert_eq!(run_mode(src, step, true, stress, compiled), expected);
            }
        }
    };
    check(predicate, "179 2", |op| matches!(op, Op::CallProp1 { .. }));
    check(apply, "262 3", |op| matches!(op, Op::NewRestArray { .. }));
}

#[test]
fn tail_forwarding_reloads_the_receiver_and_replays_changed_calls_once() {
    use super::tests::run_mode;
    let src = r#"
        function make(fn) { return (mode, receiver, ...args) => fn.apply(receiver, args); }
        function read(i) { return this[0] + i; }
        let run = make(read);
        const obj = { stack: [8], get node() { return run(0, this.stack, -1); } };
        let sum = 0, calls = 0;
        for (let i = 0; i < 40; i++) sum += obj.node;
        obj.stack = [4];
        sum += obj.node;
        run = make(function () { return 11; });
        sum += obj.node;
        run = make(read);
        const apply = Function.prototype.apply;
        Function.prototype.apply = function () { calls++; return 13; };
        sum += obj.node;
        Function.prototype.apply = apply;
        Object.defineProperty(obj, "stack", { get() { calls++; throw 17; } });
        try { sum += obj.node; } catch (e) { sum += e; }
        print(sum, calls);
    "#;
    let compiled = |op| matches!(op, Op::Call3 { .. });
    for step in [u64::MAX, 1, 7, 17] {
        let expected = run_mode(src, step, false, false, compiled);
        assert_eq!(expected.0, "324 2");
        for stress in [false, true] {
            assert_eq!(run_mode(src, step, true, stress, compiled), expected);
        }
    }
}

#[test]
fn shared_code_unpacks_changed_captures_and_cell_contents() {
    use super::tests::run_mode;
    let src = r#"
        function make(first, second) {
            let current = first;
            return [
                (v) => current === v || second === v,
                (v) => { current = v; }
            ];
        }
        const a = {}, b = {};
        const [check, change] = make(a, b);
        let n = 0;
        for (let i = 0; i < 80; ++i) if (check(i & 1 ? a : b)) ++n;
        for (const value of [null, 123, "x", Symbol("s"), false, undefined, 2n, Math.PI, new Proxy({}, {})]) {
            change(value);
            const other = make(b, value);
            if (check(value) && other[0](value) && !check(a)) ++n;
        }
        print(n);
    "#;
    let compiled = |op| matches!(op, Op::GetUpvals { count: 2, .. });
    for step in [u64::MAX, 7, 1] {
        let expected = run_mode(src, step, false, false, compiled);
        assert_eq!(expected.0, "89");
        for stress in [true, false] {
            assert_eq!(run_mode(src, step, true, stress, compiled), expected);
        }
    }
}

#[test]
fn guarded_forwarding_rechecks_captures_indices_and_holes() {
    use super::tests::run_mode;
    let src = r#"
        function at(i) { return this[i < 0 ? this.length + i : i]; }
        function pick(table) {
            return function () { if (Array.isArray(this)) return table[0]; };
        }
        function make(choose) {
            return (mode, list, ...args) =>
                (mode | 1) && list == null ? undefined : choose.call(list).apply(list, args);
        }
        let hits = 0;
        const table = [at], list = [{n:1}, {n:3}];
        let forward = make(pick(table));
        const view = {list, get last() {return forward(0, this.list, -1);}};
        let sum = 0;
        for (let i=0; i<36; i++) sum += view.last.n;
        list.pop();
        sum += view.last.n;
        list[0] = 4;
        sum += view.last;
        list.length = 0;
        if (view.last !== undefined) throw 1;
        list.length = 1;
        Object.setPrototypeOf(list, {get 0(){hits++;return 5;}});
        sum += view.last;
        table[0] = function () { hits++; return 7; };
        sum += view.last;
        delete table[0];
        Object.setPrototypeOf(table, {get 0(){hits++;return at;}});
        sum += view.last;
        forward = make(pick([function () {hits++;throw 2;}]));
        try {view.last;} catch (e) {sum += e;}
        print(sum, hits);
    "#;
    let compiled = |op| matches!(op, Op::Call3 { .. });
    for step in [1, 7, 17, u64::MAX] {
        let expected = run_mode(src, step, false, false, compiled);
        assert_eq!(expected.0, "132 5");
        for stress in [false, true] {
            assert_eq!(run_mode(src, step, true, stress, compiled), expected);
        }
    }
}
