//! @ref LLP 0007.019#2.2 — reuse a live forwarding entry for verified field initializers.
pub(super) mod arithmetic;
pub(crate) mod chains;
pub(super) mod composite;
mod norm;
mod spare;
mod project;
mod sibling;
pub(crate) mod additions;
use super::*;
use ibex_vm::abi::{ForwardCache, ForwardEntry, VmState};
mod certificate;
mod owners;
use std::mem::{offset_of, size_of};

// @ref LLP 0032.002#2.4 — no call or collection from the prefix
// through the wrapper check. Factory arguments start one word below.
const SAVED_PROTOTYPE: i32 = OFF_TMP_OUT - 8;
// @ref LLP 0032.002#2.4 — emit_call saves the callee and receiver
// above the three components. Both weights follow this spare word.
const COMPOSITE_PROTOTYPE: i32 = OFF_TMP_OUT - 40;
// The outer initializer uses only the first two scratch words.
const SAVED_OWNER: i32 = OFF_TMP_OUT - 16;
// @ref LLP 0032.002#2.4 — the owner occupies the low word. Use the high
// word only until the immediately following constant store.
const ADD_SHAPE: i32 = SAVED_OWNER + 4;

struct ChildPrefix {
    previous: bool,
    store: Option<u8>,
}
// @ref LLP 0032.002#2.4 — no TA cache in this frame. The word after
// the eight direct-call slots is free until the first spill (-160).
const SCAN_OWNER: i32 = OFF_TMP_OUT - 80;
const SCAN_SHAPE: i32 = SCAN_OWNER + 4;

fn record_guards() -> bool {
    std::env::var_os("IBEX_JIT_NO_RECORD_GUARDS").is_none()
}

// @ref LLP 0032.002#2.4 — read the tag and payload of the same live root.
// No safepoint separates the two loads. The low word is zero extended
// independently of the comparison, ready for the first cage access.
fn root_object(a: &mut X64Asm<'_>, slot: u16, miss: Label) {
    use crate::arch::x86_64::R_ROOTS;
    const TAG: i8 = (VAL_PTAG_OBJECT >> 48) as i8;
    const {
        assert!(VAL_PTAG_MASK == 0xffff_0000_0000_0000);
        assert!(VAL_PTAG_OBJECT == (TAG as u64) << 48);
    }
    let at = i32::from(slot) * 8;
    a.mov_rm32(SCR0, R_ROOTS, at);
    a.cmp16_mi8(R_ROOTS, at + 6, TAG);
    a.jcc(Cc::Ne, miss);
}

impl X64Emitter<'_> {
    fn load_record_object(&mut self, v: ValId, miss: Label) {
        if let crate::lir::Loc::RootSlot(slot) = self.lir.val_loc[v.0 as usize]
            && self.buf.active == Section::Hot
            && std::env::var_os("IBEX_JIT_NO_RECORD_ROOT_TAG").is_none()
        {
            root_object(&mut X64Asm::new(&mut self.buf), slot, miss);
        } else {
            self.load_gp(SCR0, v);
            forward::untag_object(&mut X64Asm::new(&mut self.buf), miss);
        }
    }

    fn clear_scan_factory(&mut self) {
        if self.scan_factory.is_some() {
            let mut a = X64Asm::new(&mut self.buf);
            a.xor32_rr(SCR1, SCR1);
            a.mov_mr64(Gpr::Rbp, SCAN_OWNER, SCR1);
        }
    }
}
const CACHE: i32 = offset_of!(VmState, forward_cache) as i32;
#[derive(Clone, Copy, Debug, PartialEq)]
struct Wrapper {
    shape: u32,
    keys: u32,
    target: u32,
    entry: i32,
    sampled_way: Option<u8>,
    saved_prototype: Option<i32>,
    can_cache_proof: bool,
    use_layout_key: bool,
    proof_at_lookup: bool,
    identity_key: Option<u64>,
    compact: bool,
    // INIT_FIELDS records which arguments have an explicit `x || 0` default.
    defaults: u32,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Plan {
    wrapper: Wrapper,
    inputs: Inputs,
}

#[derive(Clone, Copy, Debug)]
enum Inputs {
    Direct,
    Child(Child),
    Arithmetic(arithmetic::Arithmetic),
    Composite(composite::Composite),
    Unit(norm::Methods),
    Chain {
        shape: u32,
        count: i32,
        constructed: bool,
    },
}

#[derive(Clone, Copy, Debug)]
struct Child {
    may_discard: bool,
    path: [Option<Global>; 4],
    fields: i32,
    layout: Layout,
    wrapper: Wrapper,
}

pub(super) fn select(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    callee: ValId,
    result: ValId,
    n: u16,
) -> Option<Site> {
    let value = predict(vm, module, h, callee, 8)?;
    let (layout, wrapper, mut regs) = Wrapper::sample(vm, module, value, n)?;
    let inputs = if n == 0 {
        if std::env::var_os("IBEX_JIT_NO_FORWARD_CHILD").is_some() {
            return None;
        }
        let (child, extra) = Child::sample(vm, module, wrapper.target)?;
        regs = regs.checked_add(extra)?;
        Inputs::Child(child)
    } else {
        let switch = if n == 2 {
            "IBEX_JIT_NO_FORWARD_PAIR"
        } else {
            "IBEX_JIT_NO_FORWARD_NUMBERS"
        };
        if std::env::var_os(switch).is_some() {
            return None;
        }
        Inputs::Direct
    };
    Some(Site {
        result,
        module,
        regs,
        layout,
        kind: Kind::Forwarded(Plan { wrapper, inputs }),
    })
}

impl Wrapper {
    fn sample(
        vm: &Vm,
        module: u32,
        value: ibex_value::Value,
        n: u16,
    ) -> Option<(Layout, Self, u16)> {
        let cache = &vm.state.forward_cache;
        if cache.valid == 0 || cache.epoch != vm.state.proto_epoch || cache.module != module {
            return None;
        }
        let cl = forward::closure(vm, module, value)?;
        let m = vm.modules.get(module as usize)?;
        let id = cl.header.extra as usize;
        let f = m.funcs.get(id)?;
        let keys = f.pad1;
        let shape = cl.instance_shape;
        if f.pad0 != 1
            || shape == 0
            || f.code.is_null()
            || f.aot_fn.is_some()
            || m.jit_fns.get(id)?.is_some()
        {
            return None;
        }
        let (index, hit) = cache
            .entries
            .iter()
            .enumerate()
            .find(|(_, e)| e.shape == shape && e.keys == keys)?;
        let target = hit.target;
        let g = m.funcs.get(target as usize)?;
        // The VM classifies forwarding wrappers and their method
        // bodies separately. No code or heap pointer enters the plan.
        let supported = match (n, g.pad0) {
            (0, 4) => g.pad1 == 0x111 && (2..=5).contains(&g.num_ics),
            (2, 3) => g.num_ics == 2 && hit.final_shape != 0,
            (3, 2 | 3) => g.num_ics == 3 && hit.final_shape != 0,
            _ => false,
        };
        if !supported
            || g.code.is_null()
            || g.aot_fn.is_some()
            || g.num_params != n
            || m.jit_fns.get(target as usize)?.is_some()
            || *m.jit_hotness.get(target as usize)? != u16::MAX
        {
            return None;
        }
        let regs = f.num_regs.max(n).checked_add(g.num_regs)?;
        let layout = Layout::sample(vm, cl)?;
        let entry = CACHE
            + offset_of!(ForwardCache, entries) as i32
            + ((index & !1) * size_of::<ForwardEntry>()) as i32;

        let can_cache_proof = target <= u32::MAX >> 2
            && !vm.shapes.is_dict(layout.props.shape)
            && std::env::var_os("IBEX_JIT_NO_FORWARD_PROOF").is_none();
        Some((
            layout,
            Self {
                shape,
                keys,
                defaults: if n == 3
                    && g.pad0 == 2
                    && std::env::var_os("IBEX_JIT_NO_FIELD_ZERO").is_none()
                {
                    g.pad1
                } else {
                    0
                },
                target,
                entry,
                saved_prototype: None,
                can_cache_proof,
                identity_key: if can_cache_proof
                    && vm.state.forward_layout_keys_enabled()
                    && std::env::var_os("IBEX_JIT_NO_CACHED_CLOSURE").is_none()
                {
                    certificate::identity_key(vm, module, layout, shape, keys, (target << 2) | u32::from(n))
                } else {
                    None
                },
                use_layout_key: vm.state.forward_layout_keys_enabled(),
                proof_at_lookup: can_cache_proof
                    && std::env::var_os("IBEX_JIT_NO_PREFIX_PROOF").is_none(),
                compact: vm.heap.max_heap_bytes >= ibex_heap::DEFAULT_MAX_HEAP_BYTES
                    && std::env::var_os("IBEX_JIT_NO_COMPACT_RECORD").is_none(),
                sampled_way: std::env::var_os("IBEX_JIT_NO_FORWARD_WAY")
                    .is_none()
                    .then_some((index & 1) as u8),
            },
            regs,
        ))
    }
    // guard_after can retain the previous layout or use a saved prototype instead
    // of probing. Such paths must validate the closure before dereferencing it.
    fn accepts_raw(self, previous: Option<Site>) -> bool {
        self.identity_key.is_some()
            && self.saved_prototype.is_none()
            && previous.is_none_or(|p| {
                matches!(p.kind, Kind::Forwarded(parent) if parent.wrapper.can_cache_proof && parent.wrapper.saved_prototype.is_none())
            })
    }

    fn raw(self, a: &mut X64Asm<'_>, id: u32, previous: Option<Site>, miss: Label) {
        if self.accepts_raw(previous) {
            a.mov32_rr(SCR2, SCR0);
        } else {
            crate::arch::x86_64_call::guard_known_closure(a, id, miss);
        }
    }

    fn tagged(self, a: &mut X64Asm<'_>, id: u32, miss: Label) {
        crate::arch::x86_64_call::check_tag(a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        self.raw(a, id, None, miss);
    }

    fn guard(self, a: &mut X64Asm<'_>, module: u32, layout: Layout, n: i32, miss: Label) {
        if let Some(slot) = self.saved_prototype.filter(|_| self.proof_at_lookup) {
            let checked = a.buf.new_label();
            let original = a.buf.new_label();
            let section = a.buf.active;
            // A nonzero low word is the fully checked final shape. A zero
            // leaves the ordinary forwarding checks the live prototype link.
            a.mov_rm64(SCR3, Gpr::Rbp, slot);
            a.mov32_rr(Rdi, SCR3);
            a.sub_rr(SCR3, Rdi);
            a.test32_rr(Rdi, Rdi);
            if section == Section::Far {
                a.jcc(Cc::Ne, checked);
            } else {
                a.jcc(Cc::E, original);
                a.buf.set_section(Section::Far);
            }
            a.buf.bind(original);
            self.guard_after(a, module, layout, n, None, miss);
            if section != Section::Far {
                a.jmp(checked);
                a.buf.set_section(section);
            }
            a.buf.bind(checked);
        } else {
            self.guard_after(a, module, layout, n, None, miss);
        }
    }

    // @ref LLP 0032.002#2.4 — share only checks that dominate this wrapper.
    fn guard_after(
        self,
        a: &mut X64Asm<'_>,
        module: u32,
        layout: Layout,
        n: i32,
        previous: Option<Site>,
        miss: Label,
    ) {
        // @ref LLP 0032.002#2.4 — share only a complete three-argument
        // check with an interned identity and no inherited assumptions.
        // SCR2 holds the actual constructor. This leaf has no calls, polls
        // or stack operands. It returns zero instead of taking a site exit.
        if n == 3
            && previous.is_none()
            && self.saved_prototype.is_none()
            && let Some(key) = self.identity_key
            && a.buf.active == Section::Hot
            && record_guards()
        {
            let existing = a.buf.local_wrappers.iter().find(|&&(id, _)| id == key);
            let entry = if let Some(&(_, label)) = existing {
                #[cfg(test)]
                chains::EMITTED_LOCAL_CHECK.set(true);
                label
            } else if a.buf.local_wrappers.len() < 16 {
                let label = a.buf.new_label();
                let original = a.buf.new_label();
                let fail = a.buf.new_label();
                a.buf.local_wrappers.push((key, label));
                a.jmp(original);
                a.buf.bind(label);
                self.check_layout(a, module, layout, n, previous, fail);
                a.ret();
                a.buf.bind(fail);
                a.xor32_rr(Rdi, Rdi);
                a.ret();
                a.buf.bind(original);
                label
            } else {
                return self.check_layout(a, module, layout, n, previous, miss);
            };
            a.call_rel(entry);
            a.test32_rr(Rdi, Rdi);
            a.jcc(Cc::E, miss);
            return;
        }
        self.check_layout(a, module, layout, n, previous, miss);
    }

    fn check_layout(
        self,
        a: &mut X64Asm<'_>,
        module: u32,
        layout: Layout,
        n: i32,
        previous: Option<Site>,
        miss: Label,
    ) {
        // A preceding wrapper in this call-free region checked the VM tables
        // and cache context. Each constructor still validates its own target,
        // live closure, prototype, forwarding slots and argument shape.
        let previous = previous.filter(|p| {
            p.module == module && std::env::var_os("IBEX_JIT_NO_SHARED_WRAPPER").is_none()
        });
        #[cfg(test)]
        if previous.is_some() {
            chains::EMITTED_SHARED_WRAPPER.set(true);
        }
        a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_FNS as i32);
        if previous.is_none() {
            a.check_record_table(SCR0, miss);
        }
        for id in [layout.id, self.target] {
            if previous.is_some_and(|p| p.layout.id == id) {
                continue;
            }
            a.test_entry(SCR1, SCR0, id);
            a.jcc(Cc::Ne, miss);
        }
        a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_HOTNESS as i32);
        if previous.is_none() {
            a.check_record_table(SCR0, miss);
        }
        a.test_hotness(SCR1, SCR0, self.target);
        a.jcc(Cc::Ne, miss);
        // A parent proof always runs its tier checks. On a hit it skips the
        // mutable layout and forwarding tables, which the child must recheck.
        let previous = previous.filter(|p| {
            !matches!(p.kind, Kind::Forwarded(parent) if parent.wrapper.can_cache_proof && parent.wrapper.saved_prototype.is_none())
        });
        let proof = (self.can_cache_proof && self.saved_prototype.is_none() && previous.is_none())
            .then(|| certificate::probe(a, self, layout, n, module, miss));
        if let Some(slot) = self.saved_prototype {
            a.mov_rm64(SCR3, Gpr::Rbp, slot);
        } else {
            layout.prototype_after(a, previous.map(|p| p.layout), miss);
            a.cmp32_ri(Rdi, self.shape as i32);
            a.jcc(Cc::Ne, miss);
        }
        // Keep the live prototype link in SCR3. Re-read weak offsets only
        // after matching the full cache context, shape, keys and target.

        if previous.is_none() {
            for (field, expected) in [
                (CACHE + offset_of!(ForwardCache, valid) as i32, 1),
                (CACHE + offset_of!(ForwardCache, module) as i32, module),
            ] {
                a.cmp32_mi(R_VM, field, expected as i32);
                a.jcc(Cc::Ne, miss);
            }
            a.mov_rm32(SCR0, R_VM, VM_OFF_PROTO_EPOCH as i32);
            for field in [
                CACHE + offset_of!(ForwardCache, epoch) as i32,
                offset_of!(VmState, args_cache_epoch) as i32,
            ] {
                a.mov_rm32(SCR1, R_VM, field);
                a.cmp32_rr(SCR1, SCR0);
                a.jcc(Cc::Ne, miss);
            }
        }
        a.cmp32_mi(R_VM, offset_of!(VmState, args_shapes) as i32 + n * 4, 0);
        a.jcc(Cc::E, miss);
        // @ref LLP 0032.002#2.4 — a collection can change which way
        // fills first. Predict only the way, never a weak cage offset.
        const _: () =
            assert!(offset_of!(ForwardEntry, keys) == offset_of!(ForwardEntry, shape) + 4);
        let key = u64::from(self.shape) | (u64::from(self.keys) << 32);
        if let Some(way) = self.sampled_way {
            let hit = a.buf.new_label();
            let slot = |i: u8| self.entry + i32::from(i) * size_of::<ForwardEntry>() as i32;
            a.mov_ri64(SCR0, key);
            a.lea(SCR2, R_VM, slot(way));
            a.cmp_rm64(SCR0, SCR2, offset_of!(ForwardEntry, shape) as i32);
            a.jcc(Cc::E, hit);
            a.lea(SCR2, R_VM, slot(way ^ 1));
            a.cmp_rm64(SCR0, SCR2, offset_of!(ForwardEntry, shape) as i32);
            a.jcc(Cc::Ne, miss);
            a.buf.bind(hit);
        } else {
            a.lea(SCR2, R_VM, self.entry);
            a.lea(SCR1, SCR2, size_of::<ForwardEntry>() as i32);
            a.cmp32_mi(
                SCR2,
                offset_of!(ForwardEntry, shape) as i32,
                self.shape as i32,
            );
            a.cmov64(Cc::Ne, SCR2, SCR1);
            a.mov_ri64(SCR0, key);
            a.cmp_rm64(SCR0, SCR2, offset_of!(ForwardEntry, shape) as i32);
            a.jcc(Cc::Ne, miss);
        }
        a.cmp32_mi(
            SCR2,
            offset_of!(ForwardEntry, target) as i32,
            self.target as i32,
        );
        a.jcc(Cc::Ne, miss);
        for (slot, value) in [
            (
                offset_of!(ForwardEntry, apply_slot),
                offset_of!(ForwardEntry, apply),
            ),
            (
                offset_of!(ForwardEntry, method_slot),
                offset_of!(ForwardEntry, method),
            ),
        ] {
            a.mov_rm32(SCR0, SCR2, slot as i32);
            if self.sampled_way.is_some() {
                a.mov_rm32(SCR1, SCR2, value as i32);
                a.cmp_rm_sib(false, SCR1, R_CAGE, SCR0, 0);
            } else {
                a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, 0);
                a.mov_rm32(SCR1, SCR2, value as i32);
                a.cmp32_rr(SCR0, SCR1);
            }
            a.jcc(Cc::Ne, miss);
        }
        if self.sampled_way.is_some() {
            // The live method matched. Read its properties through the
            // cache value so they need not wait for the extra slot load.
            a.mov32_rr(SCR0, SCR1);
        }
        a.cmp32_mi_sib(
            R_CAGE,
            SCR0,
            offset_of!(ibex_heap::ClosureCell, props) as i32,
            0,
        );
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(
            SCR0,
            R_CAGE,
            SCR0,
            1,
            offset_of!(ibex_heap::ClosureCell, proto) as i32,
        );
        a.mov_rm32(SCR1, R_VM, offset_of!(VmState, function_proto) as i32);
        a.cmp32_rr(SCR0, SCR1);
        a.jcc(Cc::Ne, miss);
        if n != 0 {
            a.mov_rm32(Rdi, SCR2, offset_of!(ForwardEntry, final_shape) as i32);
            a.test32_rr(Rdi, Rdi);
            a.jcc(Cc::E, miss);
        }
        if let Some(proof) = proof {
            proof.publish(a, layout);
        }
    }
}

// @ref LLP 0032.002#2.4 — a private flag test can already have
// checked a prefix of this path and saved its offsets in call scratch.
fn load_constructor(a: &mut X64Asm<'_>, path: [Option<Global>; 4], checked: &[i32], miss: Label) {
    if let Some(&offset) = checked.last() {
        a.mov_rm32(SCR0, Gpr::Rsp, offset);
    } else if owners::lookup(a, path, None, None, miss).is_some() {
        return;
    } else {
        a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
    }
    Global::load_chain(a, path.into_iter().flatten().skip(checked.len()), miss, |_, _, _| {});
}

impl Child {
    fn sample(vm: &Vm, module: u32, id: u32) -> Option<(Self, u16)> {
        // INIT_NESTED guarantees a straight own-property chain, followed
        // by construction with three +0 literals and one field addition.
        let (_, code) = verified_leaf(vm, module, id)?;
        let f = vm.modules.get(module as usize)?.funcs.get(id as usize)?;
        let mut path = [None; 4];
        let mut owner = vm.state.global_obj;
        for ic in 0..f.num_ics.checked_sub(1)? {
            let step = Global::hint(vm, module, id, u8::try_from(ic).ok()?)?;
            let atom = match code.get(1 + usize::from(ic))?.op {
                Op::GetGlobalById { atom, .. } | Op::GetById { atom, .. } => atom,
                _ => return None,
            };
            let (shape, slot) = step.check_key(vm, module, atom)?;
            *path.get_mut(usize::from(ic))? = Some(step);
            if owner.is_null() {
                return None;
            }
            // SAFETY: the owner is a live object at compilation. Check its
            // kind and shape before reading the predicted property.
            let header = unsafe { &*vm.heap.ptr_to_raw(owner).cast::<CellHeader>() };
            if header.kind() != Some(CellKind::Object) || header.extra != shape {
                return None;
            }
            let v = ibex_vm::object::read_own_slot(vm, owner, slot);
            owner = v.as_ptr().filter(|_| v.is_object())?;
            if ic + 2 == f.num_ics {
                let (layout, wrapper, regs) = Wrapper::sample(vm, module, v, 3)?;
                let fields = i32::try_from(id as usize * SIZE_FUNC_EXEC_META + FM_OFF_ICS).ok()?;
                return Some((
                    Self {
                        path,
                        may_discard: vm.heap.max_heap_bytes >= ibex_heap::DEFAULT_MAX_HEAP_BYTES,
                        fields,
                        layout,
                        wrapper,
                    },
                    regs,
                ));
            }
        }
        None
    }

    fn guard(
        self,
        a: &mut X64Asm<'_>,
        parent: Site,
        checked: &[i32],
        prefix: Option<ChildPrefix>,
        miss: Label,
    ) {
        let last = self.path.iter().flatten().count() as i32;
        Layout::fields(a, miss, self.fields, 12, last, 1);
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, Rdi);
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 8, SCR3);
        if let Some(ic) = prefix.as_ref().and_then(|p| p.store) {
            // @ref LLP 0032.002#2.4 — Layout::fields leaves the checked
            // kind and epoch in SCR1, and the post-add header in Rdi.
            // Match the caller's next addition at exactly slot one.
            use crate::arch::x86_64::OFF_FM_PTR;
            let at = i32::from(ic) * SIZE_PIC4 as i32;
            a.mov_rm64(SCR2, Gpr::Rbp, OFF_FM_PTR);
            a.mov_rm64(SCR2, SCR2, FM_OFF_ICS as i32);
            a.sar_imm(Rdi, 32);
            a.cmp_rm32(Rdi, SCR2, at + PIC_OFF_SHAPE_ID as i32);
            a.jcc(Cc::Ne, miss);
            if std::env::var_os("IBEX_JIT_NO_PAIRED_TRANSITION").is_none() {
                // The constructor just checked slot zero. Keep the high
                // kind/epoch word, advance only its adjacent slot.
                a.add_ri32(SCR1, 1);
                a.cmp_rm64(SCR1, SCR2, at + PIC_OFF_SLOT as i32);
            } else {
                a.cmp_rm32(SCR1, SCR2, at + PIC_OFF_KIND_EPOCH as i32);
                a.jcc(Cc::Ne, miss);
                a.cmp32_mi(SCR2, at + PIC_OFF_SLOT as i32, 1);
            }
            a.jcc(Cc::Ne, miss);
            a.mov_rm32(SCR0, SCR2, at + PIC_OFF_AUX_U32 as i32);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
            a.mov_mr32(Gpr::Rbp, ADD_SHAPE, SCR0);
        }
        // @ref LLP 0032.002#2.4 — a nonzero offset identifies the fresh
        // result of the same constructor on the successful incoming edge.
        let reused = prefix.as_ref().is_some_and(|p| p.previous).then(|| {
            #[cfg(test)]
            sibling::AFTER.set(true);
            let yes = a.buf.new_label();
            let no = a.buf.new_label();
            a.mov_rm32(SCR0, Gpr::Rbp, COMPOSITE_PROTOTYPE);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, no);
            a.mov_rm32_sib(Rdi, R_CAGE, SCR0, 1, 4);
            a.mov_rm64_sib(SCR3, R_CAGE, SCR0, 1, 8);
            a.jmp(yes);
            a.buf.bind(no);
            yes
        });
        if prefix.is_some()
            && let Some(field) = self.path.into_iter().flatten().next_back()
        {
            // @ref LLP 0032.002#2.4 — no guest entry or collection since
            // the caller checked the common owner. Still read the live child.
            a.mov_rm32(SCR0, Gpr::Rbp, SAVED_OWNER);
            field.load_from(a, R_CAGE, SCR0, SCR1, miss);
        } else {
            load_constructor(a, self.path, checked, miss);
        }
        self.wrapper.raw(a, self.layout.id, Some(parent), miss);
        self.wrapper
            .guard_after(a, parent.module, self.layout, 3, Some(parent), miss);
        if let Some(done) = reused {
            a.buf.bind(done);
        }
    }

    fn fill(a: &mut X64Asm<'_>, child_tail: bool) {
        a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, 0, SCR0);
        a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 8);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, 8, SCR0);
        a.lea(SCR0, SCR2, 64);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, 16, SCR0);
        spare::initialize_record_slots(
            a,
            SCR2,
            20,
            64,
            std::is_x86_feature_detected!("sse3")
                && std::env::var_os("IBEX_JIT_NO_PARENT_FILL").is_none(),
        );
        a.mov_ri64(SCR0, SV_TAG_SMI as u64 * 0x100000001);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, 80, SCR0);
        if child_tail {
            a.mov_ri64(SCR0, SV_TAG_SMI as u64 | (u64::from(SV_EMPTY_BITS) << 32));
            a.mov_mr64_sib(R_CAGE, SCR2, 1, 88, SCR0);
        } else {
            a.mov_mr32_sib(R_CAGE, SCR2, 1, 88, SCR0);
        }
    }
}

const RECORD_DEPTH: i32 = 5;
const RECORD_REGS: u16 = 128;

impl X64Asm<'_> {
    // @ref LLP 0032.002#2.4 — a returning call restores the same
    // CallFrame. Both guest stacks have fixed bounds for its lifetime.
    pub(in crate::arch) fn guard_record_entry(
        &mut self,
        h: &HirFunction,
        lir: &crate::lir::LirFunction,
        miss: Label,
    ) {
        // A private visitor entry can bypass the ordinary prologue.
        if self.buf.factory_checks
            && h.entry_bc_pc == 0
            && !h.has_exc_handlers
            && lir.leaf_copy.is_none()
            && std::env::var_os("IBEX_JIT_NO_RECORD_BOUNDS").is_none()
        {
            self.mov_rm64(SCR3, R_FP, FP_OFF_REGS as i32);
            guard_frames(self, miss, RECORD_DEPTH, i32::from(RECORD_REGS), SCR3);
            self.buf.record_bounds = true;
            if lir.pairs.iter().all(|p| p.module == 0)
                && std::env::var_os("IBEX_JIT_NO_RECORD_DEPTH").is_none()
            {
                self.guard_record_context(miss);
                self.guard_record_tables(miss);
            }
        }
    }

    // @ref LLP 0032.002#2.4 — before root publication, require the
    // original module and room for both levels of a forwarded method.
    // A returning call restores the active module and both native depths.
    pub(in crate::arch) fn guard_record_context(&mut self, miss: Label) {
        const _: () = assert!(VM_OFF_CUR_MODULE_ID == VM_OFF_AOT_DEPTH + 4);
        self.cmp64_mi(R_VM, VM_OFF_AOT_DEPTH as i32, C_AOT_MAX_DEPTH as i32);
        self.jcc(Cc::Ae, miss);
        self.cmp32_mi(R_VM, VM_OFF_JIT_DEPTH as i32, C_AOT_MAX_DEPTH as i32 - 1);
        self.jcc(Cc::Ae, miss);
        self.buf.record_module_zero = true;
    }

    // @ref LLP 0032.002#2.4 — method setup uses the same fixed caller
    // frame. Its extra frames are in addition to the callee itself.
    pub(in crate::arch) fn record_frames_fit(&self, extra: i32) -> bool {
        self.buf.record_module_zero && extra < RECORD_DEPTH
    }

    pub(in crate::arch) fn record_regs_fit(&self, regs: i32) -> bool {
        self.buf.record_module_zero && regs <= i32::from(RECORD_REGS)
    }

    pub(in crate::arch) fn guard_record_calls(&mut self, depth: i32, miss: Label) {
        if !self.buf.record_module_zero || depth > 2 {
            self.cmp32_mi(R_VM, VM_OFF_JIT_DEPTH as i32, C_AOT_MAX_DEPTH as i32 + 1 - depth);
            self.jcc(Cc::Ae, miss);
        }
    }

    // All callers already checked for a spare tick. Only the low word
    // of the difference is stored. The scratch value and flags die here.
    fn debit_record(&mut self, ticks: i32) {
        let disp = VM_OFF_FUEL_BUDGET_LEFT as i32;
        if self.buf.direct_limits && let Ok(cost) = i8::try_from(ticks) {
            self.sub32_mi8(R_VM, disp, cost);
        } else {
            self.mov_rm32(SCR0, R_VM, disp);
            self.sub_ri32(SCR0, ticks);
            self.mov_mr32(R_VM, disp, SCR0);
        }
    }
}

// These checks precede any publication, even when the caller can
// discard a temporary record after using its numeric fields.
fn guard_record_budget(a: &mut X64Asm<'_>, site: Site, ticks: i32, depth: i32, miss: Label) {
    // @ref LLP 0032.002#2.4 — the module is the upper word on x86.
    // For module zero a single unsigned comparison rejects both a
    // different module and a full native stack.
    const _: () = assert!(VM_OFF_CUR_MODULE_ID == VM_OFF_AOT_DEPTH + 4);
    if site.module == 0 && (a.buf.direct_limits || a.buf.record_module_zero) {
        if !a.buf.record_module_zero {
            a.cmp64_mi(R_VM, VM_OFF_AOT_DEPTH as i32, C_AOT_MAX_DEPTH as i32);
            a.jcc(Cc::Ae, miss);
        }
        a.cmp32_mi(R_VM, VM_OFF_GC_STRESS as i32, 0);
        a.jcc(Cc::Ne, miss);
    } else {
        a.cmp32_mi(R_VM, VM_OFF_CUR_MODULE_ID as i32, site.module as i32);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi(R_VM, VM_OFF_GC_STRESS as i32, 0);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi(R_VM, VM_OFF_AOT_DEPTH as i32, C_AOT_MAX_DEPTH as i32);
        a.jcc(Cc::Ae, miss);
    }
    a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, ticks);
    a.jcc(Cc::Be, miss);
    if !a.buf.record_bounds || depth > RECORD_DEPTH || site.regs > RECORD_REGS {
        a.mov_rm64(SCR3, R_FP, FP_OFF_REGS as i32);
        guard_frames(a, miss, depth, i32::from(site.regs), SCR3);
    }
}

fn guard_record_space(a: &mut X64Asm<'_>, reserve: i32, miss: Label) {
    a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR0, SCR2, reserve);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::A, miss);
}

fn guard_box(a: &mut X64Asm<'_>, miss: Label) {
    a.test32_ri(SCR0, 0x00ff_ffff);
    a.jcc(Cc::E, miss);
    a.guard_finite(SCR0, miss);
}

// Exact positive zero has all bits clear. In particular -0 must replay.
fn guard_number(a: &mut X64Asm<'_>, zeros: bool, miss: Label) {
    if zeros {
        let ready = a.buf.new_label();
        a.test_rr(SCR0, SCR0);
        a.jcc(Cc::E, ready);
        guard_box(a, miss);
        a.buf.bind(ready);
    } else {
        guard_box(a, miss);
    }
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn emit_arithmetic_call(
        &mut self,
        dst: ValId,
        callee: ValId,
        args: &[ValId],
    ) -> Option<Label> {
        let &site = self.lir.pairs.iter().find(|p| p.result == dst)?;
        let Kind::Forwarded(plan) = site.kind else {
            return None;
        };
        let (Inputs::Arithmetic(_) | Inputs::Composite(_)) = plan.inputs else {
            return None;
        };
        let done = self.buf.new_label();
        self.emit_forwarded(site, plan, callee, args, done);
        Some(done)
    }

    fn load_number_arg(&mut self, args: &[ValId], i: usize, staged: bool) {
        if staged {
            X64Asm::new(&mut self.buf).mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 16 - 8 * i as i32);
        } else {
            self.load_gp(SCR0, args[i]);
        }
    }

    pub(super) fn emit_forwarded(
        &mut self,
        site: Site,
        mut plan: Plan,
        callee: ValId,
        args: &[ValId],
        done: Label,
    ) {
        // @ref LLP 0032.002#2.4 — the shortcut already emitted this
        // pair. Use the ordinary constructor helper for its replay.
        if self.wrap_pair.is_some_and(|(v, _)| v == site.result)
            && matches!(plan.inputs, Inputs::Direct)
            && args.len() == 2
        {
            return;
        }
        if args.iter().any(|v| {
            matches!(
                self.lir.val_loc[v.0 as usize],
                crate::lir::Loc::RematUpval(_)
            )
        }) {
            return;
        }
        let miss = self.buf.new_label();
        self.load_gp(SCR0, callee);
        if let Inputs::Arithmetic(arithmetic) = plan.inputs {
            arithmetic.prepare(self, args, site.layout.id, plan.wrapper, miss);
        } else if let Inputs::Composite(composite) = plan.inputs {
            plan.wrapper.saved_prototype =
                (self.saved_factory == Some(site.result)).then_some(COMPOSITE_PROTOTYPE);
            composite.prepare(self, args, site.layout.id, plan.wrapper, miss);
        } else {
            plan.wrapper
                .tagged(&mut X64Asm::new(&mut self.buf), site.layout.id, miss);
        }
        self.finish_record(site, plan, args, done, miss);
    }

    // SCR2 holds the constructor unless the caller checked its prototype.
    fn finish_record(&mut self, site: Site, plan: Plan, args: &[ValId], done: Label, miss: Label) {
        self.finish_record_with_tail(site, plan, args, done, miss, None);
    }

    fn finish_record_with_tail(
        &mut self,
        site: Site,
        plan: Plan,
        args: &[ValId],
        done: Label,
        miss: Label,
        tail: Option<chains::tail::Tail>,
    ) {
        let factory =
            if matches!(plan.inputs, Inputs::Child(_)) && self.saved_factory == Some(site.result) {
                project::flag::scan_factory(self, site, plan)
            } else {
                None
            };
        let [fp0, fp1] = self.buf.record_fp;
        let staged = matches!(
            plan.inputs,
            Inputs::Arithmetic(_) | Inputs::Composite(_) | Inputs::Unit(_) | Inputs::Chain { .. }
        );
        let mut a = X64Asm::new(&mut self.buf);
        let (arity, ticks, bytes, base) = match plan.inputs {
            Inputs::Composite(c) => (3, 10 + 2 * i32::from(c.blank), 112, 0),
            Inputs::Unit(methods) => (3, 7 * methods.count(), 112, 0),
            Inputs::Chain { count, .. } => (3, 3 * count, 112, 0),
            Inputs::Child(_) => (0, 4, 128, 64),
            Inputs::Arithmetic(_) => (3, 3, 112, 0),
            Inputs::Direct if args.len() == 2 => (2, 2, 64, 0),
            Inputs::Direct => (3, 2, 112, 0),
        };

        let (depth, reserve) = match plan.inputs {
            Inputs::Composite(c) => (4, 3 * bytes + 64 * i32::from(c.blank)),
            Inputs::Unit(methods) => (3, 2 * bytes * methods.count()),
            Inputs::Chain { count, .. } => (3, bytes * count),
            _ => (ticks, bytes),
        };
        let ticks = ticks + tail.map_or(0, |t| 2 + t.early_ticks);
        let regs = tail.map_or(site.regs, |t| site.regs.max(t.site.regs));
        guard_record_budget(&mut a, Site { regs, ..site }, ticks, depth, miss);

        plan.wrapper
            .guard(&mut a, site.module, site.layout, arity as i32, miss);
        if let Inputs::Child(child) = plan.inputs {
            child.guard(
                &mut a,
                site,
                &[],
                (self.saved_factory == Some(site.result)).then_some(ChildPrefix {
                    previous: self.after_composite.is_some_and(|f| f.ctor == site.result),
                    store: factory.filter(|k| k.prepared).map(|k| k.store),
                }),
                miss,
            );
        }

        if let Inputs::Composite(c) = plan.inputs {
            c.guard_methods(&mut a, miss);
        }
        let fields = if let Inputs::Unit(methods) = plan.inputs {
            methods.guard(&mut a, miss);
            methods.fields
        } else {
            None
        };
        if let Inputs::Chain { shape, .. } = plan.inputs {
            a.cmp32_ri(Rdi, shape as i32);
            a.jcc(Cc::Ne, miss);
        }
        if let Some(t) = tail {
            t.guard(self, site, miss);
        }
        let mut a = X64Asm::new(&mut self.buf);
        // @ref LLP 0032.002#2.4 — preflight both live layouts. The
        // arithmetic allowance alone can omit the enclosing receiver.
        let reserve = tail.map_or(reserve, |t| {
            if plan.wrapper.compact && t.bytes() == 32 {
                reserve.max(80 + 64)
            } else {
                reserve + t.bytes()
            }
        });
        guard_record_space(&mut a, reserve, miss);
        if matches!(plan.inputs, Inputs::Child(child) if child.may_discard)
            && !self.hir.has_exc_handlers
        {
            self.try_discard_nested(site, ticks);
        }

        // @ref LLP 0032.002#2.4 — a forwarding target classified as a direct
        // copy preserves both arguments, without falsy number defaults.
        let pair = arity == 2;
        let numbers = if pair {
            for (i, &v) in args.iter().enumerate() {
                self.load_gp(SCR0, v);
                let mut a = X64Asm::new(&mut self.buf);
                pack(&mut a, miss);
                a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT + i as i32 * 4, SCR0);
            }
            0
        } else {
            arity
        };
        // @ref LLP 0032.002#2.4 — exact +0 also survives a falsy default.
        // Leave normalization's separate nonzero precondition intact.
        let zeros = numbers == 3
            && !matches!(plan.inputs, Inputs::Unit(_))
            && std::env::var_os("IBEX_JIT_NO_RECORD_MATH").is_none();
        // @ref LLP 0032.002#2.4 — only arguments passed to the constructor
        // itself get its defaults. Later overwrites keep their signed zeros.
        let defaults = if zeros
            && matches!(
                plan.inputs,
                Inputs::Direct
                    | Inputs::Arithmetic(_)
                    | Inputs::Chain {
                        constructed: true,
                        ..
                    }
            ) {
            plan.wrapper.defaults
        } else {
            0
        };
        for i in 0..numbers {
            if let Some(fields) = fields {
                X64Asm::new(&mut self.buf).movq_gpr_xmm(SCR0, fields[i]);
            } else {
                self.load_number_arg(args, i, staged);
            }
            let mut a = X64Asm::new(&mut self.buf);
            if defaults & (1 << i) != 0 {
                a.guard_finite(SCR0, miss);
            } else {
                guard_number(&mut a, zeros, miss);
            }
        }
        // @ref LLP 0032.002#2.4 — a complete pair or triple leaves a
        // spare slot. Keep the full nursery preflight above and publish
        // boxes immediately after the actual receiver.
        let compact = plan.wrapper.compact;
        let capacity = if compact { 4 } else { 12 };
        let receiver = 16 + 4 * capacity;
        let published = base + receiver + 16 * numbers as i32;
        // Once the prototype is stored, SCR3 tracks the end of the private boxes.
        const _: () = assert!(
            size_of::<ibex_heap::BoxedDoubleCell>() == 16
                && offset_of!(ibex_heap::BoxedDoubleCell, value) == 8
        );
        let mut a = X64Asm::new(&mut self.buf);
        a.shl_imm(Rdi, 32);
        a.mov_ri32(SCR0, i32::from(CELL_OBJECT) | (capacity << 16));
        a.or_rr(Rdi, SCR0);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, base, Rdi);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, base + 8, SCR3);

        let child_tail = matches!(plan.inputs, Inputs::Child(_))
            && std::env::var_os("IBEX_JIT_NO_CHILD_TAIL").is_none();
        if matches!(plan.inputs, Inputs::Child(_)) {
            if let Some(key) = factory {
                self.scan_factory = Some(key);
                a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT + 4);
                a.mov_mr32(Gpr::Rbp, SCAN_SHAPE, SCR0);
                a.mov_rm32(SCR0, Gpr::Rbp, SAVED_OWNER);
                a.mov_mr32(Gpr::Rbp, SCAN_OWNER, SCR0);
            }
            Child::fill(&mut a, child_tail);
        } else if pair {
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
            a.mov_mr64_sib(R_CAGE, SCR2, 1, 16, SCR0);
        } else {
            a.mov_ri64(SCR1, u64::from(CELL_BOXED_DOUBLE));
            if zeros {
                a.lea(SCR3, SCR2, receiver);
            }
        }
        for i in 0..numbers {
            if fields.is_none() {
                self.load_number_arg(args, i, staged);
            }
            let mut a = X64Asm::new(&mut self.buf);
            if zeros {
                let ready = a.buf.new_label();
                if defaults & (1 << i) != 0 {
                    // @ref LLP 0032.002#2.4 — a signed 29-bit integer has
                    // at least 24 zero fraction bits. The finite check above
                    // already excludes non-numbers. Keep both zeros and all
                    // inconclusive cases on the original conversion path.
                    let outlined = a.buf.factory_checks && a.buf.active == Section::Hot;
                    let boxed = outlined.then(|| {
                        let convert = a.buf.new_label();
                        let boxed = a.buf.new_label();
                        a.test32_ri(SCR0, 0x00ff_ffff);
                        a.jcc(Cc::E, convert);
                        a.buf.bind(boxed);
                        a.buf.set_section(Section::Far);
                        a.buf.bind(convert);
                        boxed
                    });
                    // Sign-extend the low 29 bits and compare against the
                    // original finite value. Overflow cannot round trip.
                    // Both signs of zero must become the packed integer 0.
                    a.movq_xmm_gpr(fp0, SCR0);
                    a.cvttsd2si_r64(Rdi, fp0);
                    a.shl32_imm(Rdi, 3);
                    a.sar32_imm(Rdi, 3);
                    a.cvtsi2sd_r32(fp1, Rdi);
                    a.shl32_imm(Rdi, 3);
                    a.or32_ri(Rdi, SV_TAG_SMI);
                    a.ucomisd(fp0, fp1);
                    a.jcc(Cc::E, ready);
                    if let Some(boxed) = boxed {
                        a.jmp(boxed);
                        a.buf.set_section(Section::Hot);
                    }
                } else {
                    a.mov_ri32(Rdi, SV_TAG_SMI as i32);
                    a.test_rr(SCR0, SCR0);
                    a.jcc(Cc::E, ready);
                }
                a.mov_mr64_sib(R_CAGE, SCR3, 1, 0, SCR1);
                a.mov_mr64_sib(R_CAGE, SCR3, 1, 8, SCR0);
                a.lea(Rdi, SCR3, SV_TAG_BOXED_DOUBLE as i32);
                a.add_ri32(SCR3, 16);
                a.buf.bind(ready);
                a.mov_mr32_sib(R_CAGE, SCR2, 1, 16 + i as i32 * 4, Rdi);
                continue;
            }
            let off = receiver + 16 * i as i32;
            a.mov_mr64_sib(R_CAGE, SCR2, 1, off, SCR1);
            if let Some(fields) = fields {
                a.movsd_mr_sib(R_CAGE, SCR2, off + 8, fields[i]);
            } else {
                a.mov_mr64_sib(R_CAGE, SCR2, 1, off + 8, SCR0);
            }
            a.lea(SCR0, SCR2, off + SV_TAG_BOXED_DOUBLE as i32);
            a.mov_mr32_sib(R_CAGE, SCR2, 1, 16 + i as i32 * 4, SCR0);
        }
        let follow = self.composite_successor(site);
        let mut a = X64Asm::new(&mut self.buf);
        let first = base
            + if pair {
                24
            } else if child_tail {
                32
            } else {
                28
            };
        let wide_empty = spare::initialize_record_slots(
            &mut a,
            SCR2,
            first,
            base + receiver,
            std::is_x86_feature_detected!("sse3")
                && std::env::var_os("IBEX_JIT_NO_WIDE_SLOT_FILLS").is_none(),
        );
        if zeros {
            a.mov_rr(SCR1, SCR3);
        } else {
            a.lea(SCR1, SCR2, published);
        }
        if let Some(t) = tail {
            t.publish(&mut a, wide_empty);
        }
        a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
        a.debit_record(ticks);
        a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR2);
        if let Some((param, label)) = follow {
            // The single jump argument is the whole parallel copy.
            a.mov_mr32(Gpr::Rbp, COMPOSITE_PROTOTYPE, SCR2);
            self.store_gp(param, SCR0);
            X64Asm::new(&mut self.buf).jmp(label);
        } else if let Some(t) = tail {
            self.store_gp(t.site.result, SCR0);
        } else if matches!(plan.inputs, Inputs::Chain { .. } | Inputs::Unit(_)) {
            self.store_gp(site.result, SCR0);
        } else {
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
            if staged {
                a.xor32_rr(SCR0, SCR0);
            }
        }
        X64Asm::new(&mut self.buf).begin_replay(miss, done);
        if factory.is_some() {
            self.clear_scan_factory();
        }
    }
}

// @ref LLP 0032.002#2.4 — if a guarded flag discards the result,
// the guest cannot observe either fresh record on that edge.
impl X64Emitter<'_> {
    fn try_discard_nested(&mut self, site: Site, ticks: i32) -> Option<()> {
        use crate::hir::Terminator;
        if std::env::var_os("IBEX_JIT_NO_DISCARD_CHILD").is_some() {
            return None;
        }
        let h = self.hir;
        let id = h.inst(site.result).id;
        let (block, at) = h
            .blocks
            .iter()
            .find_map(|b| b.insts.iter().position(|&i| i == id).map(|pos| (b, pos)))?;
        let Terminator::Branch {
            cond,
            then_bb,
            ref then_args,
            then_backedge: false,
            ..
        } = block.term
        else {
            return None;
        };
        let target = then_bb.0 as usize;
        if !then_args.is_empty() || !h.blocks[target].params.is_empty() {
            return None;
        }
        // No edge copies or loop poll. Liveness includes recovery maps.
        let ins: Vec<_> = block.insts[at..]
            .iter()
            .map(|id| &h.insts[id.0 as usize])
            .filter(|i| !i.dead)
            .take(11)
            .collect();
        if ins.len() > 10
            || ins
                .iter()
                .any(|i| self.lir.block_live_in[target].contains(&i.val))
        {
            return None;
        }
        let [_, reads @ .., test] = ins.as_slice() else {
            return None;
        };
        let HirOp::ToTruthy(mut value) = test.op else {
            return None;
        };
        if test.val != cond || reads.is_empty() || !reads.len().is_multiple_of(2) {
            return None;
        }
        let mut path = Vec::new();
        for pair in reads.rchunks_exact(2) {
            let HirOp::GuardObjShape {
                val,
                shape_id: shape,
                min_inline_cap,
                ..
            } = pair[0].op
            else {
                return None;
            };
            let HirOp::LoadObjSlot { obj, slot } = pair[1].op else {
                return None;
            };
            if value != pair[1].val
                || obj != pair[0].val
                || min_inline_cap > slot.checked_add(1)?
                || h.overflow_caps.contains_key(&shape)
            {
                return None;
            }
            path.push(ObjectSlot { shape, slot });
            value = val;
        }
        let (flag, owners) = path.split_first()?;
        if !matches!(h.inst(value).op, HirOp::LoadThis | HirOp::EntryReg(_))
            || !matches!(
                self.lir.val_loc[value.0 as usize],
                crate::lir::Loc::RootSlot(_)
            )
        {
            return None;
        }
        // Keep the receiver's allocation cursor, final shape and prototype
        // intact on a miss. Only SCR0 and SCR1 are free here.
        let allocate = self.buf.new_label();
        #[cfg(test)]
        chains::EMITTED_DISCARD.set(true);
        self.load_record_object(value, allocate);
        let mut a = X64Asm::new(&mut self.buf);
        for &field in owners.iter().rev() {
            Global::Inline(field).load_from(&mut a, R_CAGE, SCR0, SCR1, allocate);
        }
        flag.guard(&mut a, allocate);
        a.cmp32_mi_sib(
            R_CAGE,
            SCR0,
            offset_of(flag.slot),
            SmallValue::TRUE.0 as i32,
        );
        a.jcc(Cc::Ne, allocate);
        a.debit_record(ticks);
        let edge = self.bb_labels[target];
        if sibling::emit(self, site, target, edge).is_none() {
            X64Asm::new(&mut self.buf).jmp(edge);
        }
        self.buf.bind(allocate);
        Some(())
    }
}

// @ref LLP 0032.002#2.4 — a forwarded constructor suggests ordinary
// nursery storage. Recheck it after any possible call.
impl X64Emitter<'_> {
    pub(in crate::arch) fn try_record_add(&mut self, obj: ValId, val: ValId, ic: u8, done: Label) {
        let child = |v| {
            self.lir.pairs.iter().any(|p| {
                p.result == v
                    && matches!(
                        p.kind,
                        Kind::Forwarded(Plan {
                            inputs: Inputs::Child(_),
                            ..
                        })
                    )
            })
        };
        if self.lir.pairs.is_empty()
            || matches!(
                self.lir.val_loc[val.0 as usize],
                crate::lir::Loc::RematUpval(_)
            )
        {
            return;
        }
        if !child(obj) || std::env::var_os("IBEX_JIT_NO_RECORD_ADD").is_some() {
            return;
        }
        let immediate = match self.hir.inst(val).op {
            HirOp::ConstTagged(VAL_ETAG_TRUE) => Some(SmallValue::TRUE),
            HirOp::ConstTagged(VAL_ETAG_FALSE) => Some(SmallValue::FALSE),
            HirOp::BoxF64(x) => match self.hir.inst(x).op {
                HirOp::ConstF64(bits) => SmallValue::try_from_f64_smi(f64::from_bits(bits)),
                _ => None,
            },
            _ => None,
        };
        let number = immediate.is_none() && matches!(self.hir.inst(val).op, HirOp::BoxF64(_));
        if number && std::env::var_os("IBEX_JIT_NO_ADD_BOX").is_some() {
            return;
        }
        #[cfg(test)]
        chains::EMITTED_RECORD_ADD.set(true);
        let miss = self.buf.new_label();
        self.load_gp(SCR0, obj);
        let mut a = X64Asm::new(&mut self.buf);
        // @ref LLP 0032.002#2.4 — before the first add the only
        // intervening operations are the constant and its boxing. Reject a
        // cleared proof before dereferencing the untagged result.
        let private = immediate.is_some()
            && self
                .scan_factory
                .is_some_and(|key| key.entry == obj && key.store == ic && !key.added)
            && !self.hir.has_exc_handlers
            && std::env::var_os("IBEX_JIT_NO_SCAN_SHAPE").is_none();
        if private {
            #[cfg(test)]
            chains::EMITTED_SCAN_STORE.set(true);
            a.mov32_rr(SCR2, SCR0);
        } else {
            forward::untag_object(&mut a, miss);
            a.mov32_rr(SCR2, SCR0);
            // The entire low header word must match, excluding every flag
            // (including frozen and non-extensible) and any other capacity.
            a.cmp32_mi_sib(R_CAGE, SCR2, 0, i32::from(CELL_OBJECT) | (12 << 16));
            a.jcc(Cc::Ne, miss);
        }
        if let Some(value) = immediate {
            a.mov_ri32(SCR3, value.0 as i32);
        } else {
            a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
            a.sub32_rr(SCR0, SCR1);
            a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_SIZE as i32);
            a.cmp32_rr(SCR0, SCR1);
            a.jcc(Cc::Ae, miss);
            self.load_gp(SCR0, val);
            let mut a = X64Asm::new(&mut self.buf);
            if number {
                a.mov_rr(SCR3, SCR0);
                guard_box(&mut a, miss);
                a.cmp32_mi(R_VM, VM_OFF_GC_STRESS as i32, 0);
                a.jcc(Cc::Ne, miss);
            } else {
                forward::untag_object(&mut a, miss);
                a.mov32_rr(SCR3, SCR0);
            }
        }
        let mut a = X64Asm::new(&mut self.buf);
        // An ordinary constructor replay clears SCAN_SHAPE. The two
        // constants before this store cannot call or invalidate the PIC.
        if private && self.scan_factory.is_some_and(|k| k.prepared) {
            #[cfg(test)]
            chains::EMITTED_PREPARED_STORE.set(true);
            a.cmp32_mi(Gpr::Rbp, SCAN_SHAPE, 0);
            a.jcc(Cc::E, miss);
            a.mov_rm32(Rdi, Gpr::Rbp, ADD_SHAPE);
            a.mov_mr32_sib(R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32 + 4, SCR3);
            a.mov_mr32_sib(R_CAGE, SCR2, 1, 4, Rdi);
        } else {
            guard_add_transition(&mut a, ic, private, miss);
            if number {
                box_new_field(&mut a, miss);
            }
            a.add_rr(SCR2, R_CAGE);
            a.mov_mr32_sib(SCR2, SCR1, 4, OBJ_OFF_SLOTS as i32, SCR3);
            a.mov_mr32(SCR2, 4, Rdi);
        }
        a.jmp(done);
        a.buf.bind(miss);
        // Only a private add can preserve the entry proof. The
        // ordinary store might invoke a setter or move the heap.
        if let Some(key) = &mut self.scan_factory
            && key.entry == obj
        {
            key.added = true;
            self.clear_scan_factory();
        }
    }
}

// On success SCR2 names an ordinary twelve-slot object. Constructor
// replay clears SCAN_SHAPE, so require a nonzero match before using
// SCR2 on the private path. Return slot SCR1 and successor shape Rdi.
fn guard_add_transition(a: &mut X64Asm<'_>, ic: u8, private: bool, miss: Label) {
    use crate::arch::x86_64::OFF_FM_PTR;
    let at = i32::from(ic) * SIZE_PIC4 as i32;
    a.mov_rm64(Rdi, Gpr::Rbp, OFF_FM_PTR);
    a.mov_rm64(Rdi, Rdi, FM_OFF_ICS as i32);
    a.mov_rm32(SCR1, Rdi, at + PIC_OFF_SHAPE_ID as i32);
    if private {
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, miss);
        a.cmp_rm32(SCR1, Gpr::Rbp, SCAN_SHAPE);
    } else {
        a.cmp_rm_sib(false, SCR1, R_CAGE, SCR2, 4);
    }
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR1, R_VM, VM_OFF_PROTO_EPOCH as i32);
    a.shl32_imm(SCR1, 8);
    a.or32_ri(SCR1, C_PIC_ADD_INLINE);
    a.mov_rm32(SCR0, Rdi, at + PIC_OFF_KIND_EPOCH as i32);
    a.cmp32_rr(SCR1, SCR0);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR1, Rdi, at + PIC_OFF_SLOT as i32);
    a.cmp32_ri(SCR1, 12);
    a.jcc(Cc::Ae, miss);
    a.mov_rm32(Rdi, Rdi, at + PIC_OFF_AUX_U32 as i32);
    a.test32_rr(Rdi, Rdi);
    a.jcc(Cc::E, miss);
}

// SCR3 holds a checked, finite non-integer or a number outside
// the small integer range. The receiver is still in the nursery.
fn box_new_field(a: &mut X64Asm<'_>, miss: Label) {
    let [fp0, _] = a.buf.record_fp;
    const {
        assert!(size_of::<ibex_heap::BoxedDoubleCell>() == 16 && BD_OFF_VAL == 8);
    }
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_END as i32);
    a.movq_xmm_gpr(fp0, SCR3);
    a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.sub32_rr(SCR0, SCR3);
    a.jcc(Cc::B, miss);
    a.cmp32_ri(SCR0, 16);
    a.jcc(Cc::B, miss);
    a.mov_ri64(SCR0, u64::from(CELL_BOXED_DOUBLE));
    a.mov_mr64_sib(R_CAGE, SCR3, 1, 0, SCR0);
    a.movq_gpr_xmm(SCR0, fp0);
    a.mov_mr64_sib(R_CAGE, SCR3, 1, 8, SCR0);
    a.lea(SCR0, SCR3, 16);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR0);
    a.or32_ri(SCR3, SV_TAG_BOXED_DOUBLE);
}

#[test]
fn record_root_checks_all_tag_bits_and_zero_extends_the_payload() {
    use crate::arch::{CodeBuf, x86_64::R_ROOTS};
    use crate::driver_jit::JitEngine;

    const REJECT: u64 = u64::MAX;
    let mut jit = JitEngine::new(Default::default());
    for slot in [0, 15, 16] {
        let mut buf = CodeBuf::new();
        let miss = buf.new_label();
        let done = buf.new_label();
        let mut a = X64Asm::new(&mut buf);
        a.push(R_ROOTS);
        a.mov_rr(R_ROOTS, Gpr::Rdi);
        root_object(&mut a, slot, miss);
        a.jmp(done);
        a.buf.bind(miss);
        a.mov_ri64(SCR0, REJECT);
        a.buf.bind(done);
        a.pop(R_ROOTS);
        a.ret();
        let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
        // SAFETY: this SysV leaf preserves the root register and returns
        // the zero-extended payload or REJECT in RAX.
        let probe: unsafe extern "C" fn(*const u64) -> u64 = unsafe { core::mem::transmute(entry) };
        let mut roots = [VAL_PTAG_OBJECT; 17];
        for tag in 0..=u16::MAX {
            let value = (u64::from(tag) << 48) | 0x1234_fedc_ba98;
            roots[usize::from(slot)] = value;
            let expected = if value & VAL_PTAG_MASK == VAL_PTAG_OBJECT {
                0xfedc_ba98
            } else {
                REJECT
            };
            // SAFETY: the JIT owns the executable code. Both loads stay
            // inside the selected word of the live roots array.
            assert_eq!(unsafe { probe(roots.as_ptr()) }, expected);
        }
    }
}
