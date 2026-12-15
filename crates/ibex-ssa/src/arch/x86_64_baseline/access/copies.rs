//! @ref LLP 0032.002#2.4 — rebuild a chain through a verified record factory.
//! No call or collection can observe the prefix. Commit the entire traversal
//! together, or replay from entry with the original registers and budget.
pub(in super::super) mod fold;
pub(super) mod numeric;
use super::*;
use ibex_heap::{CellHeader, CellKind, ClosureCell};
use ibex_value::SmallValue;
use ibex_vm::abi::VmState;
use std::mem::offset_of;

impl Global {
    pub(super) fn check_key(self, vm: &Vm, module: u32, atom: u16) -> Option<(u32, u32)> {
        let (shape, slot) = match self {
            Self::Inline(field) => (field.shape, u32::from(field.slot)),
            Self::Overflow { shape, slot, cap } => (shape, u32::from(cap) + u32::from(slot)),
        };
        own_slot(vm, module, atom, shape, slot)?;
        Some((shape, slot))
    }
}

fn own_slot(vm: &Vm, module: u32, atom: u16, shape: u32, slot: u32) -> Option<()> {
    let key = *vm
        .modules
        .get(module as usize)?
        .mod_str_atoms
        .get(atom as usize)?;
    let prop = vm.shapes.lookup(shape, key)?;
    (key != u32::MAX && prop.slot == slot && prop.attrs & ibex_vm::shape::PROP_ACCESSOR == 0)
        .then_some(())
}

fn target(vm: &Vm, module: u32, id: u32, load: Op, arity: u16) -> Option<(Global, &ClosureCell)> {
    let Op::GetGlobalById { atom, ic, .. } = load else {
        return None;
    };
    let read = Global::hint(vm, module, id, ic)?;
    let (_, slot) = read.check_key(vm, module, atom)?;
    let value = ibex_vm::object::read_own_slot(vm, vm.state.global_obj, slot);
    let cl = forward::closure(vm, module, value)?;
    let f = vm.modules[module as usize]
        .funcs
        .get(cl.header.extra as usize)?;
    if f.aot_fn.is_some() || f.code.is_null() || f.num_params != arity || f.flags != 0 {
        return None;
    }
    Some((read, cl))
}

#[derive(Clone, Copy, Debug)]
struct Factory {
    wrapper: (Global, u32),
    ctor: Global,
    capacity: i32,
    slots: i32,
    layout: Layout,
    link: u16,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Layout {
    pub(super) id: u32,
    ics: i32,
    pub(super) props: ObjectSlot,
    cache: i32,
}

fn factory(vm: &Vm, module: u32, id: u32, load: Op) -> Option<Factory> {
    let (read, f) = target(vm, module, id, load, 2)?;
    let wrap = f.header.extra;
    let (regs, body) = verified_leaf(vm, module, wrap)?;
    let [get, undef, x, y, call, ret] = &body[..] else {
        return None;
    };
    let Op::Construct { dst, base, argc: 2 } = call.op else {
        return None;
    };
    if base < 2
        || !matches!(get.op,Op::GetGlobalById {dst,..} if dst == base)
        || undef.op != Op::LoadUndef(base.checked_add(1)?)
        || x.op
            != (Op::Mov {
                dst: base.checked_add(2)?,
                src: 0,
            })
        || y.op
            != (Op::Mov {
                dst: base.checked_add(3)?,
                src: 1,
            })
        || ret.op != Op::Ret(dst)
    {
        return None;
    }
    let (ctor, cl) = target(vm, module, wrap, get.op, 2)?;
    let cid = cl.header.extra;
    let (extra, body) = verified_leaf(vm, module, cid)?;
    let [this, first, second, ret] = &body[..] else {
        return None;
    };
    let Op::LoadThis(r) = this.op else {
        return None;
    };
    if r < 2
        || !matches!(first.op,Op::PutById {obj,val:0,ic:0,..} if obj==r)
        || !matches!(second.op,Op::PutById {obj,val:1,ic:1,..} if obj==r)
        || ret.op != Op::RetUndef
    {
        return None;
    }
    let Op::PutById { atom: link, .. } = second.op else {
        return None;
    };
    // @ref LLP 0032.002#2.4 — match the verified direct constructor's
    // allocation policy. The module owns this plan for the lifetime of the code.
    let f = vm.modules.get(module as usize)?.funcs.get(cid as usize)?;
    let compact = f.pad0 == 3 && f.pad1 & (1 << 30) != 0;
    Some(Factory {
        link,
        capacity: if compact { 4 } else { 12 },
        wrapper: (read, wrap),
        ctor,
        slots: i32::from(regs) + i32::from(extra),
        layout: Layout::sample(vm, cl)?,
    })
}

fn select(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<(Factory, ObjectSlot, ObjectSlot)> {
    let [init, skip, get, head, call, link, end, check, ret] = code else {
        return None;
    };
    let Op::LoadNull(acc) = init.op else {
        return None;
    };
    let Op::GetGlobalById { dst: make, .. } = get.op else {
        return None;
    };
    let Op::GetById {
        dst: item,
        obj: src,
        ic,
        atom,
    } = head.op
    else {
        return None;
    };
    let Op::GetById {
        dst,
        obj,
        ic: second,
        atom: next,
    } = link.op
    else {
        return None;
    };
    let Op::LoadNull(null) = end.op else {
        return None;
    };
    if !eligible(meta)
        || meta.num_params != 1
        || src != 0
        || obj != src
        || dst != src
        || acc == src
        || [src, acc].contains(&null)
        || [src, acc].contains(&make)
        || [src, acc, make].contains(&item)
        || skip.op != (Op::Jmp { target: end.pc })
        || check.op
            != (Op::JStrictNeq {
                a: src,
                b: null,
                target: get.pc,
            })
        || ret.op != Op::Ret(acc)
        || call.op
            != (Op::Call2 {
                dst: acc,
                callee: make,
                a0: item,
                a1: acc,
            })
        || std::env::var_os("IBEX_JIT_NO_RECORD_COPY").is_some()
    {
        return None;
    }
    let view = vm.modules[module as usize].view();
    if !ibex_bc::decode::distinct_inline_caches(view.function_code(meta)?, code) {
        return None;
    }
    let data = ObjectSlot::own(vm, module, id, ic)?;
    let tail = ObjectSlot::own(vm, module, id, second)?;
    if tail.shape != data.shape {
        return None;
    }
    own_slot(vm, module, atom, data.shape, data.slot.into())?;
    own_slot(vm, module, next, tail.shape, tail.slot.into())?;
    let plan = factory(vm, module, id, get.op)?;
    Some((plan, data, tail))
}

pub(in super::super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    if numeric::candidate(code) {
        return numeric::compile(vm, module, id, meta, code);
    }
    let (plan, data, tail) = select(vm, module, id, meta, code)?;
    let view = vm.modules[module as usize].view();
    let mut b = Baseline::new(vm, module, view);
    b.prologue(false, false);
    let miss = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let retry = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_COLD_OP);
    b.exits = 2;
    let mut a = X64Asm::new(&mut b.buf);
    a.mov_ri64(SCR0, VAL_ETAG_NULL);
    a.cmp_rm64(SCR0, REGS, 0);
    a.jcc(Cc::E, b.done);
    plan.guard(&mut a, miss, retry);
    emit(&mut a, data, tail, miss, retry, false, plan.bytes());
    b.finish(id)
}

// @ref LLP 0007.019#2.2 — load the actual prototype and check the same
// transitions as direct construction. No pointer is retained in the code.
impl Factory {
    fn bytes(&self) -> i32 {
        16 + 4 * self.capacity
    }

    fn guard(&self, a: &mut X64Asm<'_>, miss: Label, retry: Label) {
        a.movzx_rm8(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::Ne, retry);
        guard_stack_space(a, retry, 2, self.slots);
        if self.capacity == 4 {
            self.layout.guard_direct_entry(a, retry);
        }
        for (global, id) in [self.wrapper, (self.ctor, self.layout.id)] {
            global.load_callee(a, miss);
            guard_closure(a, id, miss);
        }
        self.layout.guard(a, miss, self.capacity);
        a.mov_rr(R9, Rdi);
        a.mov_rr(R8, SCR3);
    }
}

impl Layout {
    // @ref LLP 0032.002#2.4 — the visitor only writes to fresh records
    // and global overflow slots. Its checked constructor keeps its initial
    // shape, inline prototype and transitions until a nonprivate call.
    // The global read zero-extends SCR0, excluding the all-ones sentinel.
    pub(super) fn verified_pair(&self, a: &mut X64Asm<'_>, miss: Label) {
        use crate::arch::x86_64_call::guard_known_closure;
        let reuse = a.buf.private_pair.filter(|&(id, _)| id == self.id);
        let done = a.buf.new_label();
        if let Some((_, [constructor, header, prototype])) = reuse {
            #[cfg(test)]
            crate::arch::x86_64_dv::paired::EMITTED_VISIT_PROOF.set(true);
            let full = a.buf.new_label();
            a.movq_gpr_xmm(SCR1, constructor);
            a.cmp_rr(SCR1, SCR0);
            a.jcc(Cc::Ne, full);
            a.movq_gpr_xmm(Rdi, header);
            a.movq_gpr_xmm(SCR3, prototype);
            a.jmp(done);
            a.buf.bind(full);
        }
        guard_known_closure(a, self.id, miss);
        self.pair(a, miss);
        if let Some((_, [constructor, header, prototype])) = reuse {
            a.movq_xmm_gpr(constructor, SCR2);
            a.movq_xmm_gpr(header, Rdi);
            a.movq_xmm_gpr(prototype, SCR3);
        }
        a.buf.bind(done);
    }

    // @ref LLP 0032.002#2.4 — a newly installed entry would bypass
    // the compact constructor even if its closure still matches.
    pub(super) fn guard_direct_entry(&self, a: &mut X64Asm<'_>, miss: Label) {
        a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_FNS as i32);
        a.test_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.mov_rm64(SCR0, SCR0, self.id as i32 * 8);
        a.test_rr(SCR0, SCR0);
        a.jcc(Cc::Ne, miss);
    }

    pub(super) fn sample(vm: &Vm, cl: &ClosureCell) -> Option<Self> {
        if cl.props.is_null() {
            return None;
        }
        // SAFETY: this live closure owns its non-null property object.
        let props = unsafe { &*vm.heap.ptr_to_raw(cl.props).cast::<CellHeader>() };
        if props.kind() != Some(CellKind::Object) || props.extra == 0 {
            return None;
        }
        let cache = vm
            .state
            .ctor_proto_shapes
            .iter()
            .position(|&s| s == props.extra)?;
        let slot = u16::try_from(vm.state.ctor_proto_slots[cache]).ok()?;
        let id = cl.header.extra;
        let fm = i32::try_from(id as usize * SIZE_FUNC_EXEC_META).ok()?;
        Some(Self {
            id,
            ics: fm.checked_add(FM_OFF_ICS as i32)?,
            props: ObjectSlot {
                shape: props.extra,
                slot,
            },
            cache: 4 * cache as i32,
        })
    }

    // SCR2 holds the guarded closure. Return its initial shape in RDI
    // and the live prototype link in SCR3.
    pub(super) fn prototype(&self, a: &mut X64Asm<'_>, miss: Label) {
        self.prototype_after(a, None, miss);
    }

    pub(super) fn prototype_after(
        &self,
        a: &mut X64Asm<'_>,
        previous: Option<Layout>,
        miss: Label,
    ) {
        if !previous.is_some_and(|other| other.cache == self.cache && other.props == self.props) {
            let cache = self.cache;
            a.cmp32_mi(
                R_VM,
                offset_of!(VmState, ctor_proto_shapes) as i32 + cache,
                self.props.shape as i32,
            );
            a.jcc(Cc::Ne, miss);
            a.cmp32_mi(
                R_VM,
                offset_of!(VmState, ctor_proto_slots) as i32 + cache,
                i32::from(self.props.slot),
            );
            a.jcc(Cc::Ne, miss);
        }
        a.mov_rm32_sib(
            Rdi,
            R_CAGE,
            SCR2,
            1,
            offset_of!(ClosureCell, instance_shape) as i32,
        );
        a.test32_rr(Rdi, Rdi);
        a.jcc(Cc::E, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, offset_of!(ClosureCell, props) as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        self.props.guard(a, miss);
        a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, offset_of(self.props.slot));
        a.test32_rr(SCR3, SCR3);
        a.jcc(Cc::E, miss);
        a.test32_ri(SCR3, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.cmp8_mi_sib(R_CAGE, SCR3, 0, CELL_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.shl_imm(SCR3, 32);
    }

    // @ref LLP 0032.002#2.4 — only direct two-field constructors with both
    // transitions verified at caches zero and one can share this row. Every
    // caller has checked the actual closure and module and supplies SCR2.
    pub(super) fn pair(&self, a: &mut X64Asm<'_>, miss: Label) {
        use crate::arch::Section;
        use ibex_vm::abi::PairProof;

        if std::env::var_os("IBEX_JIT_NO_PAIR_PROOF").is_some() {
            return self.guard(a, miss, 4);
        }
        let field = |at: usize| (offset_of!(VmState, pair_proof) + at) as i32;
        let constructor = field(offset_of!(PairProof, constructor));
        let initial = field(offset_of!(PairProof, initial));
        let props = field(offset_of!(PairProof, props));
        let shape = field(offset_of!(PairProof, props_shape));
        let slot = field(offset_of!(PairProof, prototype_slot));
        let prototype = field(offset_of!(PairProof, prototype));
        let header = field(offset_of!(PairProof, header));
        let instance = offset_of!(ClosureCell, instance_shape) as i32;
        let storage = offset_of!(ClosureCell, props) as i32;
        let fill = a.buf.new_label();
        let done = a.buf.new_label();
        // Synchronization and prototype changes invalidate this weak row.
        // An assignment may still replace the prototype in a live data slot.
        a.cmp_rm32(SCR2, R_VM, constructor);
        a.jcc(Cc::Ne, fill);
        if std::env::var_os("IBEX_JIT_NO_PAIR_HEADER").is_none() {
            // Both repr(C) pairs are adjacent u32s. Compare both before
            // following the properties pointer from the proof.
            const {
                assert!(
                    offset_of!(ClosureCell, instance_shape) + 4 == offset_of!(ClosureCell, props)
                );
                assert!(offset_of!(PairProof, initial) + 4 == offset_of!(PairProof, props));
            }
            a.mov_rm64(SCR0, R_VM, initial);
            a.cmp_rm_sib(true, SCR0, R_CAGE, SCR2, instance);
            a.jcc(Cc::Ne, fill);
            a.mov_rm32(SCR0, R_VM, props);
        } else {
            a.mov_rm32(SCR0, R_VM, initial);
            a.cmp_rm_sib(false, SCR0, R_CAGE, SCR2, instance);
            a.jcc(Cc::Ne, fill);
            a.mov_rm32(SCR0, R_VM, props);
            a.cmp_rm_sib(false, SCR0, R_CAGE, SCR2, storage);
            a.jcc(Cc::Ne, fill);
        }
        a.mov_rm32(SCR1, R_VM, shape);
        a.cmp_rm_sib(false, SCR1, R_CAGE, SCR0, 4);
        a.jcc(Cc::Ne, fill);
        a.mov_rm32(SCR1, R_VM, slot);
        a.mov_rm32(SCR3, R_VM, prototype);
        a.cmp_rm_sib(false, SCR3, R_CAGE, SCR1, 0);
        a.jcc(Cc::Ne, fill);
        a.shl_imm(SCR3, 32);
        a.mov_rm64(Rdi, R_VM, header);

        let section = a.buf.active;
        if section == Section::Far {
            a.jmp(done);
        }
        a.buf.set_section(Section::Far);
        a.buf.bind(fill);
        // Keep the receiver private in the invalid row until all ordinary
        // checks pass. No call, collection or write intervenes.
        a.xor32_rr(SCR1, SCR1);
        a.mov_mr32(R_VM, constructor, SCR1);
        a.mov_mr32(R_VM, initial, SCR2);
        self.guard(a, miss, 4);
        a.mov_rm32(SCR2, R_VM, initial);
        a.mov_mr64(R_VM, header, Rdi);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, instance);
        a.mov_mr32(R_VM, initial, SCR0);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, storage);
        a.mov_mr32(R_VM, props, SCR0);
        a.mov_ri32(SCR1, self.props.shape as i32);
        a.mov_mr32(R_VM, shape, SCR1);
        a.add_ri32(SCR0, offset_of(self.props.slot));
        a.mov_mr32(R_VM, slot, SCR0);
        a.mov_rr(SCR0, SCR3);
        a.sar_imm(SCR0, 32);
        a.mov_mr32(R_VM, prototype, SCR0);
        a.mov_mr32(R_VM, constructor, SCR2);
        if section != Section::Far {
            a.jmp(done);
            a.buf.set_section(section);
        }
        a.buf.bind(done);
    }

    pub(super) fn guard(&self, a: &mut X64Asm<'_>, miss: Label, capacity: i32) {
        self.guard_fields(a, miss, capacity, 0, 2);
    }

    pub(super) fn guard_fields(
        &self,
        a: &mut X64Asm<'_>,
        miss: Label,
        capacity: i32,
        first: i32,
        count: i32,
    ) {
        self.prototype(a, miss);
        Self::fields(a, miss, self.ics, capacity, first, count);
    }

    // @ref LLP 0032.002#2.4 — read the live first PIC row at each property
    // write. RDI carries the predecessor in and the actual successor out.
    pub(super) fn transitions(
        a: &mut X64Asm<'_>,
        miss: Label,
        sites: impl IntoIterator<Item = i32>,
        first_slot: i32,
    ) {
        const { assert!(PIC_OFF_KIND_EPOCH == PIC_OFF_SLOT + 4) };
        let paired = std::env::var_os("IBEX_JIT_NO_PAIRED_TRANSITION").is_none();
        a.mov_rm32(SCR1, R_VM, VM_OFF_PROTO_EPOCH as i32);
        a.shl32_imm(SCR1, 8);
        a.or32_ri(SCR1, C_PIC_ADD_INLINE);
        if paired {
            // Little endian puts the slot in the low word. The maximum
            // inline slot fits in u16, so advancing it cannot alter the epoch.
            a.shl_imm(SCR1, 32);
            if first_slot != 0 {
                a.add_ri32(SCR1, first_slot);
            }
        }
        for (i, site) in sites.into_iter().enumerate() {
            let at = site * SIZE_PIC4 as i32;
            if paired {
                if i != 0 {
                    a.add_ri32(SCR1, 1);
                }
                a.cmp_rm32(Rdi, SCR2, at + PIC_OFF_SHAPE_ID as i32);
                a.jcc(Cc::Ne, miss);
                a.cmp_rm64(SCR1, SCR2, at + PIC_OFF_SLOT as i32);
            } else {
                a.mov_rm32(SCR0, SCR2, at + PIC_OFF_SHAPE_ID as i32);
                a.cmp32_rr(SCR0, Rdi);
                a.jcc(Cc::Ne, miss);
                a.mov_rm32(SCR0, SCR2, at + PIC_OFF_KIND_EPOCH as i32);
                a.cmp32_rr(SCR0, SCR1);
                a.jcc(Cc::Ne, miss);
                a.cmp32_mi(SCR2, at + PIC_OFF_SLOT as i32, first_slot + i as i32);
            }
            a.jcc(Cc::Ne, miss);
            a.mov_rm32(Rdi, SCR2, at + PIC_OFF_AUX_U32 as i32);
            a.test32_rr(Rdi, Rdi);
            a.jcc(Cc::E, miss);
        }
    }

    pub(super) fn fields(
        a: &mut X64Asm<'_>,
        miss: Label,
        ics: i32,
        capacity: i32,
        first: i32,
        count: i32,
    ) {
        a.mov_rm64(SCR2, R_VM, VM_OFF_FUNCS as i32);
        a.mov_rm64(SCR2, SCR2, ics);
        Self::transitions(a, miss, first..first + count, 0);
        a.shl_imm(Rdi, 32);
        a.mov_ri32(SCR0, i32::from(CELL_OBJECT) | (capacity << 16));
        a.or_rr(Rdi, SCR0);
    }
}

fn emit(
    a: &mut X64Asm<'_>,
    data: ObjectSlot,
    tail: ObjectSlot,
    miss: Label,
    retry: Label,
    append: bool,
    bytes: i32,
) {
    const _: () = assert!(SV_TAG_OBJECT == 0 && OBJ_OFF_SLOTS == 16);

    a.mov_rm64(SCR0, REGS, 0);
    check_tag(a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, miss);
    a.mov32_rr(Rdi, SCR0);
    if !append {
        a.mov_ri32(Rcx, SmallValue::NULL.0 as i32);
    }
    a.mov_rm32(R10, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.mov_rm32(Rsi, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    if append {
        // The fold, its backedge and both traversals precede publication.
        a.cmp32_ri(Rsi, 4);
        a.jcc(Cc::Be, retry);
        a.sub_ri32(Rsi, 4);
        a.mov32_rr(Rcx, R10);
    }
    copy_records(a, data, tail, miss, retry, append, bytes);
    if append {
        a.mov_rm32(SCR1, REGS, 8);
        a.mov_mr32_sib(R_CAGE, R10, 1, 20 - bytes, SCR1);
    }
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, Rsi);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, R10);
    a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, Rcx);
}

// RDI traverses the source. R10 and RSI hold the private nursery
// cursor and fuel balance until the caller can commit both.
fn copy_records(
    a: &mut X64Asm<'_>,
    data: ObjectSlot,
    tail: ObjectSlot,
    miss: Label,
    retry: Label,
    append: bool,
    bytes: i32,
) {
    const NULL: i32 = SmallValue::NULL.0 as i32;
    let more = a.buf.new_label();
    a.mov_ri64(Rdx, u64::from(SV_EMPTY_BITS) * 0x100000001);
    a.buf.bind(more);
    a.test32_ri(Rdi, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    a.test32_rr(Rdi, Rdi);
    a.jcc(Cc::E, miss);
    let wide = if data.slot > tail.slot { data } else { tail };
    wide.guard_at(a, R_CAGE, Rdi, SCR1, miss);
    // Each successful iteration takes the entry branch backwards,
    // calls the factory and enters the constructor. An append also
    // takes the second traversal’s backedge once per record.
    let ticks = if append { 4 } else { 3 };
    a.cmp32_ri(Rsi, ticks);
    a.jcc(Cc::Be, retry);
    a.sub_ri32(Rsi, ticks);
    // Check full constructor headroom even for a four-slot record.
    a.lea(SCR0, R10, 64);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::A, retry);
    a.mov_rm32_sib(SCR0, R_CAGE, Rdi, 1, offset_of(data.slot));
    a.mov_rm32_sib(Rdi, R_CAGE, Rdi, 1, offset_of(tail.slot));
    a.mov32_rr(SCR1, SCR0);
    a.and32_ri(SCR1, SV_TAG_MASK);
    for tag in [SV_TAG_BOXED_DOUBLE, SV_TAG_CELL] {
        a.cmp32_ri(SCR1, tag as i32);
        a.jcc(Cc::E, miss);
    }
    a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
    a.jcc(Cc::E, miss);
    a.mov_mr64_sib(R_CAGE, R10, 1, 0, R9);
    a.mov_mr64_sib(R_CAGE, R10, 1, 8, R8);
    a.mov_mr32_sib(R_CAGE, R10, 1, 16, SCR0);
    if append {
        // A second traversal would reverse the fresh chain onto argument 1.
        // Set the final links directly and charge its backedge for each node.
        a.lea(SCR1, R10, bytes);
        a.mov_mr32_sib(R_CAGE, R10, 1, 20, SCR1);
    } else {
        a.mov_mr32_sib(R_CAGE, R10, 1, 20, Rcx);
    }
    for off in (24..bytes).step_by(8) {
        a.mov_mr64_sib(R_CAGE, R10, 1, off, Rdx);
    }
    if !append {
        a.mov32_rr(Rcx, R10);
    }
    a.add_ri32(R10, bytes);
    a.cmp32_ri(Rdi, NULL);
    a.jcc(Cc::Ne, more);
}

pub(crate) fn candidate(code: &[DecodedInst]) -> bool {
    if fold::reduction(code).is_some() {
        return true;
    }
    code.len() == 9
        && matches!(code[0].op, Op::LoadNull(_))
        && matches!(code[4].op, Op::Call2 { .. })
        && matches!(code[7].op, Op::JStrictNeq { .. })
        && std::env::var_os("IBEX_JIT_NO_RECORD_COPY").is_none()
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::run_mode;
    use super::*;

    #[test]
    fn transition_chain_reads_every_live_row_and_returns_its_current_shape() {
        use crate::arch::CodeBuf;
        use crate::driver_jit::JitEngine;
        use ibex_vm::abi::{Pic4, PicEntry};

        let mut vm = Vm::new(Default::default()).unwrap();
        let mut jit = JitEngine::new(Default::default());
        let sites = [3, 0, 2];
        let shapes = [0x8000_0001, 21, 0xf000_0080, 86];
        for first in [0, 1] {
            let mut buf = CodeBuf::new();
            let miss = buf.new_label();
            let done = buf.new_label();
            let mut a = X64Asm::new(&mut buf);
            a.push(R_VM);
            a.mov_rr(R_VM, Rdi);
            a.mov32_rr(Rdi, Gpr::Rdx);
            a.mov_rr(SCR2, Gpr::Rsi);
            Layout::transitions(&mut a, miss, sites, first);
            a.mov32_rr(SCR0, Rdi);
            a.jmp(done);
            a.buf.bind(miss);
            a.xor32_rr(SCR0, SCR0);
            a.buf.bind(done);
            a.pop(R_VM);
            a.ret();
            let (bytes, _) = buf.finish().unwrap();
            let entry = jit.publish_code(&bytes).unwrap();
            // SAFETY: this fragment follows SysV, saves the private VM pin
            // and reads only the epoch and first entries of the supplied PICs.
            let function: unsafe extern "C" fn(*const VmState, *const Pic4, u32) -> u32 =
                unsafe { std::mem::transmute(entry) };
            for epoch in [0, 1, 0x0080_0001, 0xffff_fffe] {
                vm.state.proto_epoch = epoch;
                let empty = PicEntry {
                    shape_id: 17,
                    aux_u32: 19,
                    slot: 23,
                    kind_epoch: 29,
                };
                let mut rows = [Pic4 {
                    entries: [empty; 4],
                }; 4];
                for (i, site) in sites.into_iter().enumerate() {
                    rows[site as usize].entries[0] = PicEntry {
                        shape_id: shapes[i],
                        aux_u32: shapes[i + 1],
                        slot: first as u32 + i as u32,
                        kind_epoch: PicEntry::pack_kind_epoch(C_PIC_ADD_INLINE, epoch),
                    };
                }
                let run = |rows: &[Pic4; 4], initial| {
                    // SAFETY: all three indices and the VmState epoch are in bounds.
                    unsafe { function(vm.state.as_ptr(), rows.as_ptr(), initial) }
                };
                assert_eq!(run(&rows, shapes[0]), shapes[3]);
                assert_eq!(run(&rows, shapes[0] ^ 1), 0);
                for site in sites {
                    for word in 0..5 {
                        let mut changed = rows;
                        let row = &mut changed[site as usize].entries[0];
                        match word {
                            0 => row.shape_id ^= 1,
                            1 => row.aux_u32 = 0,
                            2 => row.slot ^= 1 << 29,
                            3 => row.kind_epoch ^= 1,
                            _ => row.kind_epoch ^= 1 << 31,
                        }
                        assert_eq!(run(&changed, shapes[0]), 0);
                    }
                }
                // A different live chain is valid. The final successor is
                // the one to publish, including when its high bit is set.
                rows[3].entries[0].aux_u32 = 47;
                rows[0].entries[0].shape_id = 47;
                rows[2].entries[0].aux_u32 = 0xffff_ffe1;
                assert_eq!(run(&rows, shapes[0]), 0xffff_ffe1);
            }
        }
    }

    #[test]
    fn record_copy_replays_partial_traversals_and_changed_global_calls() {
        let src = r#"
            function Node(value, rest) {
                this.value = value;
                this.rest = rest;
            }
            function make(a,b){return new Node(a,b)}
            function copy(chain) {
                let result=null;
                while(chain!==null){
                    result=make(chain.value,result);
                    chain=chain.rest;
                }
                return result;
            }
            const tail=make("hi",null), start=make(3,tail);
            let row;
            for(let i=0;i<20;i++)row=copy(start);
            print(row.value,row.rest.value,row!==tail,row.rest!==start,row.rest.rest===null);
            row.third=start; row.fourth=tail; row.fifth=row.rest;
            row.rest.third=tail; row.rest.fourth=start; row.rest.fifth=row;
            print(row.third===start,row.fourth===tail,row.fifth.fifth===row,row.rest.value);
            print(copy(null)===null);
            Node.prototype={mark:17};
            print(copy(start).mark);
            tail.value=3.25;
            print(copy(start).value);
            let seen=0;
            Object.defineProperty(tail,"value",{get(){seen++;return "live"}});
            print(copy(start).value,seen);
            make=function(a,b){++seen;return {value:a+"!",rest:b}};
            print(copy(start).value,seen);
        "#;
        for step in [1, 3, 7, 31, u64::MAX] {
            let selected = |op| {
                matches!(op, Op::JStrictNeq { .. })
                    || std::env::var_os("IBEX_JIT_NO_RECORD_COPY").is_some()
            };
            for stress in [false, true] {
                let control = run_mode(src, step, false, stress, selected);
                assert_eq!(control, run_mode(src, step, true, stress, selected));
            }
        }
    }
}
