//! @ref LLP 0032.002#2.4 — initialize verified records at SSA constructor calls.
use super::copies::Layout;
pub(crate) mod arguments;
mod forwarded;
mod instance;
pub(crate) use forwarded::{chains, additions};
mod mixed;
mod nested;
pub(crate) mod direct;
mod wrap;
#[cfg(test)]
thread_local! {
    static EMITTED_WRAP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static FIRST_POP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static LAZY_QUEUE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
use super::*;
use crate::hir::{HirFunction, HirOp, ValId};
use ibex_heap::{CellHeader, CellKind};
use ibex_value::SmallValue;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Site {
    result: ValId,
    module: u32,
    regs: u16,
    layout: Layout,
    kind: Kind,
}

impl Site {
    pub(in crate::arch) fn forwards_constructor(&self) -> bool {
        matches!(self.kind, Kind::Forwarded(_))
    }

    pub(in crate::arch) fn constructs_record(&self) -> bool {
        !matches!(self.kind, Kind::Array { .. })
    }

    pub(in crate::arch) fn direct_pair(&self, dst: ValId) -> Option<(u32, u16)> {
        (self.result == dst && matches!(self.kind, Kind::Pair))
            .then_some((self.layout.id, self.regs))
    }

    pub(in crate::arch) fn guard_pair(&self, a: &mut X64Asm<'_>, miss: Label) {
        self.layout.verified_pair(a, miss);
    }
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Arguments { fold: u32, constructor: Global },
    Pair,
    BoxedPair,
    Mixed(mixed::Mixed),
    Array { global: Global, lazy: bool },
    Forwarded(forwarded::Plan),
}

pub(super) fn global_value(vm: &Vm, module: u32, atom: u16) -> Option<ibex_value::Value> {
    let m = vm.modules.get(module as usize)?;
    global_by_key(vm, *m.mod_str_atoms.get(atom as usize)?)
}

pub(in crate::arch) fn global_closure_id(vm: &Vm, module: u32, key: u32) -> Option<u32> {
    let v = global_by_key(vm, key)?;
    Some(forward::closure(vm, module, v)?.header.extra)
}

fn global_by_key(vm: &Vm, key: u32) -> Option<ibex_value::Value> {
    let global = vm.state.global_obj;
    if key == u32::MAX || global.is_null() {
        return None;
    }
    // SAFETY: the live global is rooted throughout compilation.
    let header = unsafe { &*vm.heap.ptr_to_raw(global).cast::<CellHeader>() };
    if header.kind() != Some(CellKind::Object) {
        return None;
    }
    let prop = vm.shapes.lookup(header.extra, key)?;
    if prop.attrs & ibex_vm::shape::PROP_ACCESSOR != 0 {
        return None;
    }
    Some(ibex_vm::object::read_own_slot(vm, global, prop.slot))
}

// A global binding or one of its members only predicts the closure.
// Argument evaluation can replace either one after the callee was saved.
fn predict(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    callee: ValId,
    depth: u8,
) -> Option<ibex_value::Value> {
    if depth == 0 {
        return None;
    }
    let (obj, offset, overflow) = match h.inst(callee).op {
        HirOp::GetGlobalById { atom, .. } => return global_value(vm, module, atom),
        HirOp::LoadObjSlot { obj, slot } => (obj, slot, false),
        HirOp::LoadObjOverflowSlot { obj, ov_slot, .. } => (obj, ov_slot, true),
        _ => return None,
    };
    let HirOp::GuardObjShape { val, shape_id, .. } = h.inst(obj).op else {
        return None;
    };
    let base = match h.inst(val).op {
        HirOp::LoadGlobal => vm.state.global_obj,
        _ => {
            let v = predict(vm, module, h, val, depth - 1)?;
            let ptr = v.as_ptr().filter(|_| v.is_object())?;
            forward::closure(vm, module, v).map_or(ptr, |c| c.props)
        }
    };
    if base.is_null() {
        return None;
    }
    // SAFETY: no GC since the lookup. Only inspect the sampled ordinary storage.
    let header = unsafe { &*vm.heap.ptr_to_raw(base).cast::<CellHeader>() };
    if header.kind() != Some(CellKind::Object) || header.extra != shape_id {
        return None;
    }
    let slot = if overflow { u32::from(header.aux()) } else { 0 } + u32::from(offset);
    Some(ibex_vm::object::read_own_slot(vm, base, slot))
}

// @ref LLP 0032.002#2.2 — one binding predicts a call, never its captures.
pub(in crate::arch) fn global_id(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    callee: ValId,
) -> Option<u32> {
    let v = predict(vm, module, h, callee, 1)?;
    Some(forward::closure(vm, module, v)?.header.extra)
}

fn sample(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    callee: ValId,
    result: ValId,
    first: ValId,
) -> Option<Site> {
    let value = predict(vm, module, h, callee, 8)?;
    let m = vm.modules.get(module as usize)?;
    let cl = forward::closure(vm, module, value)?;
    let id = cl.header.extra as usize;
    let f = m.funcs.get(id)?;
    // @ref LLP 0007.019#2.2 — only the verified direct-copy plan with
    // two spare slots can replace the compact helper's 32-byte allocation.
    if f.code.is_null()
        || f.flags != 0
        || f.aot_fn.is_some()
        || f.num_params != 2
        || f.num_ics != 2
        || f.num_regs < 2
        || f.pad0 != 3
        || f.pad1 & !(1 << 30) != 1 << 31
        || m.jit_fns.get(id)?.is_some()
    {
        return None;
    }
    if std::env::var_os("IBEX_JIT_NO_PAIR_CONSTRUCT").is_some() {
        return None;
    }
    // A numeric use predicts the first field. It need not dominate
    // construction, so check the saved argument independently at runtime.
    let boxed = h
        .insts
        .iter()
        .any(|i| !i.dead && matches!(i.op, HirOp::GuardNum { val, .. } if val == first))
        && std::env::var_os("IBEX_JIT_NO_PAIR_BOX").is_none();
    Some(Site {
        result,
        module,
        regs: f.num_regs,
        layout: Layout::sample(vm, cl)?,
        kind: if boxed { Kind::BoxedPair } else { Kind::Pair },
    })
}

pub(crate) fn select(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    cfg: &crate::CompileConfig,
) -> (Vec<Site>, Vec<InstanceSite>) {
    let mut sites = Vec::new();
    let mut instances = Vec::new();
    if !cfg.optimize || !cfg.build.specialize_pic_shapes || vm.state.cur_module_id != module {
        return (sites, instances);
    }
    for i in &h.insts {
        if i.dead {
            continue;
        }
        if let HirOp::TaggedInstanceOf { rhs, .. } = i.op
            && instances.len() < 4
            && let Some(v) = predict(vm, module, h, rhs, 1)
            && let Some(c) = forward::closure(vm, module, v)
            && let Some(prototype) = instance_slot(vm, c)
            && std::env::var_os("IBEX_JIT_NO_INSTANCE_SLOT").is_none()
        {
            instances.push(InstanceSite {
                result: i.val,
                prototype,
            });
        }
        if sites.len() == 4 {
            continue;
        }
        let HirOp::Construct { callee, args, .. } = &i.op else {
            continue;
        };
        let site = match args.len() {
            0 => nested::select(vm, module, h, *callee, i.val)
                .or_else(|| forwarded::select(vm, module, h, *callee, i.val, 0)),
            2 => sample(vm, module, h, *callee, i.val, args[0])
                .or_else(|| forwarded::select(vm, module, h, *callee, i.val, 2)),
            3 => forwarded::select(vm, module, h, *callee, i.val, 3),
            _ => None,
        };
        if let Some(site) = site {
            sites.push(site);
        }
    }
    if sites.len() < 4 && std::env::var_os("IBEX_JIT_NO_ARITH_CALL").is_none() {
        for i in h.insts.iter().filter(|i| !i.dead) {
            if let HirOp::Call { callee, args, .. } = &i.op
                && args.len() == 2
                && let Some(site) = forwarded::arithmetic::select(vm, module, h, *callee, i.val)
            {
                sites.push(site);
                if sites.len() == 4 {
                    break;
                }
            }
        }
    }
    if !h.has_exc_handlers
        && vm.heap.max_heap_bytes >= ibex_heap::DEFAULT_MAX_HEAP_BYTES
        && let Some(site) = h.insts.iter().filter(|i| !i.dead).find_map(|i| {
            let HirOp::Call { callee, args, .. } = &i.op else {
                return None;
            };
            if args.len() != 3 {
                return None;
            }
            forwarded::composite::select(vm, module, h, *callee, i.val)
        })
    {
        sites.push(site);
    }
    arguments::add(vm, module, h, &mut sites);
    mixed::add(vm, module, h, &mut sites);
    (sites, instances)
}

// Keep the saved constructor and both inputs intact for the helper. Pack
// object, string and null arguments without a call.
pub(in crate::arch) fn pack(a: &mut X64Asm<'_>, miss: Label) {
    const _: () = assert!(SV_TAG_OBJECT == 0);
    let ready = a.buf.new_label();
    let pointer = a.buf.new_label();
    crate::arch::x86_64_call::check_signed_tag(a, VAL_PTAG_OBJECT);
    a.jcc(Cc::E, pointer);
    a.cmp32_ri(SCR1, ((VAL_PTAG_STRING as i64) >> 48) as i32);
    let string = a.buf.new_label();
    a.jcc(Cc::E, string);
    a.mov_ri64(SCR1, VAL_ETAG_NULL);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::Ne, miss);
    a.mov_ri32(SCR0, SmallValue::NULL.0 as i32);
    a.jmp(ready);
    a.buf.bind(string);
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    a.or32_ri(SCR0, SV_TAG_STRING);
    a.jmp(ready);
    a.buf.bind(pointer);
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    a.buf.bind(ready);
}

impl X64Emitter<'_> {
    fn guard_record(
        &mut self,
        site: Site,
        callee: ValId,
        miss: Label,
        nested: bool,
        reservation: i32,
        first: Option<i32>,
    ) {
        self.load_gp(SCR0, callee);
        let mut a = X64Asm::new(&mut self.buf);
        guard_closure(&mut a, site.layout.id, miss);
        a.cmp32_mi(R_VM, VM_OFF_CUR_MODULE_ID as i32, site.module as i32);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi(R_VM, VM_OFF_GC_STRESS as i32, 0);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi(R_VM, VM_OFF_AOT_DEPTH as i32, C_AOT_MAX_DEPTH as i32);
        a.jcc(Cc::Ae, miss);
        // The nested helper reserves a second frame and two spare
        // ticks. The native Array call consumes none of them.
        let depth = if first.is_some() {
            3
        } else if nested {
            2
        } else {
            1
        };
        // One fresh iteration needs five ticks for the first pop, nine
        // for the update, ten for the filter and one for the final size.
        let ticks = if first.is_some() { 25 } else { depth };
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, ticks);
        a.jcc(Cc::Be, miss);
        site.layout.guard_direct_entry(&mut a, miss);
        a.mov_rm64(SCR3, R_FP, FP_OFF_REGS as i32);
        guard_frames(
            &mut a,
            miss,
            depth,
            i32::from(site.regs).max(first.unwrap_or(0)),
            SCR3,
        );
        if nested {
            site.layout.guard_fields(&mut a, miss, 12, 1, 1);
        } else {
            site.layout.pair(&mut a, miss);
        }

        // Match the helper's nursery requirement, including the full
        // receiver check for a two-field record. Leave all cells unpublished.
        a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
        a.lea(SCR0, SCR2, reservation);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::A, miss);
    }

    pub(in crate::arch) fn emit_pair(
        &mut self,
        dst: ValId,
        callee: ValId,
        args: &[ValId],
        done: Label,
    ) {
        let Some(&site) = self.lir.pairs.iter().find(|p| p.result == dst) else {
            return;
        };
        match site.kind {
            Kind::Mixed(p) => return p.emit(self, site, callee, args, done),
            Kind::Forwarded(p) => return self.emit_forwarded(site, p, callee, args, done),
            _ => {}
        }
        let miss = self.buf.new_label();
        let nested = matches!(site.kind, Kind::Array { .. });
        let boxed = matches!(site.kind, Kind::BoxedPair);
        if let Kind::Array { global, lazy } = site.kind {
            self.try_fresh_append(site, callee, global, lazy);
            let mut a = X64Asm::new(&mut self.buf);
            global.load(&mut a, R_VM, R_CAGE, SCR0, SCR1, miss);
            crate::arch::x86_64_call::guard_known_native(&mut a, BuiltinId::ArrayCtor as u32, miss);
        } else {
            let [first, second] = *args else { return };
            if matches!(
                self.lir.val_loc[second.0 as usize],
                crate::lir::Loc::RematUpval(_)
            ) {
                return;
            }
            if boxed {
                // @ref LLP 0032.002#2.4 — stage the unmodified number and
                // packed second field until both live transitions match.
                self.load_gp(SCR0, first);
                let mut a = X64Asm::new(&mut self.buf);
                a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
                a.movq_xmm_gpr(F_SCR0, SCR0);
                a.shl_imm(SCR0, 1);
                a.mov_ri64(SCR1, f64::INFINITY.to_bits() << 1);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::Ae, miss);
                // Leave small integers to the compact helper. A low-bit test
                // would miss fractions with short binary expansions.
                a.cvttsd2si_r64(SCR0, F_SCR0);
                a.cvtsi2sd_r32(F_SCR1, SCR0);
                a.ucomisd(F_SCR0, F_SCR1);
                a.jcc(Cc::E, miss);
                self.load_gp(SCR0, second);
                let mut a = X64Asm::new(&mut self.buf);
                pack(&mut a, miss);
                a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR0);
            } else if [first, second]
                .iter()
                .all(|&v| matches!(self.hir.inst(v).op, HirOp::ConstTagged(VAL_ETAG_NULL)))
            {
                let mut a = X64Asm::new(&mut self.buf);
                a.mov_ri64(SCR0, u64::from(SmallValue::NULL.0) * 0x100000001);
                a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
            } else {
                self.load_gp(SCR0, first);
                let mut a = X64Asm::new(&mut self.buf);
                pack(&mut a, miss);
                a.mov32_rr(Rdi, SCR0);
                self.load_gp(SCR0, second);
                let mut a = X64Asm::new(&mut self.buf);
                pack(&mut a, miss);
                a.shl_imm(SCR0, 32);
                a.or_rr(SCR0, Rdi);
                a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
            }
        }
        self.guard_record(
            site,
            callee,
            miss,
            nested,
            if nested { 136 } else { 64 },
            None,
        );
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, 0, Rdi);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, 8, SCR3);
        if nested {
            nested::fill(&mut a);
        } else {
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
            if boxed {
                const {
                    assert!(ibex_heap::object_size(4) == 32);
                    assert!(size_of::<ibex_heap::BoxedDoubleCell>() == 16);
                    assert!(std::mem::offset_of!(ibex_heap::BoxedDoubleCell, value) == 8);
                }
                a.mov_ri64(SCR1, u64::from(CELL_BOXED_DOUBLE));
                a.mov_mr64_sib(R_CAGE, SCR2, 1, 32, SCR1);
                a.mov_mr64_sib(R_CAGE, SCR2, 1, 40, SCR0);
                a.lea(SCR0, SCR2, 32 + SV_TAG_BOXED_DOUBLE as i32);
                a.mov_mr32_sib(R_CAGE, SCR2, 1, 16, SCR0);
                a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT - 8);
                a.mov_mr32_sib(R_CAGE, SCR2, 1, 20, SCR0);
            } else {
                a.mov_mr64_sib(R_CAGE, SCR2, 1, 16, SCR0);
            }
            a.mov_ri64(SCR0, u64::from(SV_EMPTY_BITS) * 0x100000001);
            a.mov_mr64_sib(R_CAGE, SCR2, 1, 24, SCR0);
        }
        if matches!(site.kind, Kind::Pair) {
            wrap::emit(self, site, callee);
        }
        let mut a = X64Asm::new(&mut self.buf);
        let bytes = if nested {
            136
        } else if boxed {
            48
        } else {
            32
        };
        a.lea(SCR1, SCR2, bytes);
        a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR2);
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
        a.jmp(done);
        a.buf.bind(miss);
    }
}

// @ref LLP 0032.002#2.4 — prove the inherited hook once, independently
// of the movable intrinsic or the mutable value in the prototype slot.
#[derive(Clone, Copy, Debug)]
pub(crate) struct InstanceSite {
    pub(in crate::arch) result: ValId,
    prototype: ObjectSlot,
}

fn instance_slot(vm: &Vm, cl: &ibex_heap::ClosureCell) -> Option<ObjectSlot> {
    use ibex_vm::shape::{PROP_ACCESSOR, PROP_FROZEN_HIDDEN};
    let fp = vm.roots.intrinsics.function_proto;
    if fp.is_null() || cl.proto != fp || cl.props.is_null() {
        return None;
    }
    let key = vm
        .roots
        .atoms
        .lookup_symbol(ibex_vm::symbol::SYM_HAS_INSTANCE)?;
    // SAFETY: compilation neither allocates in the guest heap nor invokes JS.
    // The intrinsic and the live closure's property storage remain rooted.
    let f = unsafe { &*vm.heap.ptr_to_raw(fp).cast::<CellHeader>() };
    if f.kind() != Some(CellKind::Object) {
        return None;
    }
    // The own, non-configurable and non-writable data property cannot
    // be replaced even with lockdown disabled. No assumed chain epoch.
    let hook = vm.shapes.lookup(f.extra, key)?;
    if hook.attrs != PROP_FROZEN_HIDDEN {
        return None;
    }
    let v = ibex_vm::object::read_own_slot(vm, fp, hook.slot);
    let p = v.as_ptr().filter(|_| v.is_object())?;
    let raw = vm.heap.ptr_to_raw(p);
    let header = unsafe { &*raw.cast::<CellHeader>() };
    if header.kind() != Some(CellKind::NativeFn)
        || header.extra != BuiltinId::FunctionHasInstance as u32
        || unsafe { (*raw.cast::<ibex_heap::NativeFnCell>()).bound_cap } != 0
    {
        return None;
    }
    let props = unsafe { &*vm.heap.ptr_to_raw(cl.props).cast::<CellHeader>() };
    let shape = props.extra;
    if props.kind() != Some(CellKind::Object)
        || shape == 0
        || !vm.shapes.is_valid_id(shape)
        || vm.shapes.is_dict(shape)
        || vm.shapes.lookup(shape, key).is_some()
    {
        return None;
    }
    let proto = vm.shapes.lookup(shape, vm.wk.prototype)?;
    if proto.attrs & PROP_ACCESSOR != 0 || proto.slot >= u32::from(props.aux()) {
        return None;
    }
    Some(ObjectSlot {
        shape,
        slot: proto.slot as u16,
    })
}

#[cfg(test)]
mod tests {
    mod arguments;
    mod forward_proof;
    mod list;
    mod shared;
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, Vm, VmConfig};

    #[test]
    fn inline_pairs_preserve_saved_constructor_and_live_prototype() {
        super::EMITTED_WRAP.set(false);
        let src = r#"
            function Pair(head, tail) { this.head = head; this.tail = tail }
            function change(n) {
                if (swap) { Pair = Pair === saved ? other : saved; swap = false }
                return n;
            }
            function map(p) {
                if (p === null) return null;
                let tail = p.tail;
                return new Pair(change(p.head),
                    tail === null ? null : new Pair(change(tail.head), map(tail.tail)));
            }
            var swap = false;
            var xs = new Pair("alpha", new Pair("beta", new Pair("gamma", null)));
            for (let i=0; i<40; ++i) {
                let v = map(xs);
                if (v === xs || v.tail.head !== "beta" || v.tail.tail.tail !== null) throw i;
            }
            let distinct = map(xs);
            if (distinct.head !== "alpha" || distinct === distinct.tail
                || distinct.tail === xs.tail || distinct.tail.tail.head !== "gamma") throw 5;
            xs.head = 3.25;
            if (map(xs).head !== 3.25) throw 6;
            xs.head = "alpha";
            function other(a,b) { this.head = "other"; this.tail = b }
            var saved = Pair;
            Pair = other;
            swap = true;
            var out = map(xs);
            if (out.head !== "other" || out.tail.head !== "beta" || out.tail.tail.head !== "gamma") throw 7;
            swap = true;
            out = map(xs);
            if (out.head !== "alpha" || out.tail.head !== "other" || out.tail.tail.head !== "other") throw 1;
            Pair = saved;
            Pair.prototype = {stamp:17};
            xs.head = -0;
            out = map(xs);
            if (!Object.is(out.head, -0) || out.stamp !== 17) throw 2;
            var hits = 0;
            Object.defineProperty(Pair.prototype, "tail", {set(v){ ++hits; throw 12 }});
            xs.head = "delta";
            try { map(xs); throw 3 } catch (e) { if (e !== 12 || hits !== 1) throw 4 }
        "#;
        let features = ["PAIR_CONSTRUCT", "RECORD_REBUILD", "INIT_DIRECT", "DIRECT_PAIR"];
        check(src, 3, &features, |lir| assert_eq!(lir.pairs.len(), 2));
        if features.into_iter().chain(["WRAP_PAIR"])
            .all(|s| std::env::var_os(format!("IBEX_JIT_NO_{s}")).is_none())
        {
            assert!(super::EMITTED_WRAP.get());
        }
    }

    #[test]
    fn boxed_pair_preserves_mutations_and_rechecks_inherited_setters() {
        let src = r#"
            function Pair(x,b) { this.x=x; this.b=b }
            function make(x,b) {
                if (x*x*0.5+1 > 5000) return null;
                return new Pair(x,b);
            }
            const b={};
            for(let i=0;i<32;++i) {
                let x=i+0.5, v=make(x,b), w=make(x,b);
                v.next=w;
                v.copy=v.x;
                v.more=7;
                v.x=-1.25;
                if(v.copy!==x || v.next.x!==x || v.more!==7 || v.b!==b) throw 1;
            }
            for(let x of [-0, 0, 3, NaN, -2.25]) {
                if (!Object.is(make(x,"body").x,x)) throw 2;
            }
            globalThis.kept = make(9.25, {num:19});
            let calls=0;
            Object.defineProperty(Pair.prototype,"b",{set(v){++calls; throw 27}});
            try {make(0.75,b); throw 3} catch(e){if (e!==27 || calls!==1) throw 4}
        "#;
        check(
            src,
            2,
            &[
                "PAIR_BOX",
                "PAIR_CONSTRUCT",
                "INIT_DIRECT",
                "DIRECT_PAIR",
                "NUMERIC_FACTORY",
            ],
            |lir| {
                assert!(
                    lir.pairs
                        .iter()
                        .any(|p| matches!(p.kind, super::Kind::BoxedPair))
                )
            },
        );
        // Stress mode bypasses the inline allocation. Keep the compact
        // receiver and both fields live through promotion and compaction.
        let mut vm = Vm::new(VmConfig { lockdown: false, ..Default::default() }).unwrap();
        vm.heap.gc_stress = false;
        vm.state.gc_stress = 0;
        crate::driver_jit::install_runtime_jit(&mut vm, crate::CompileConfig::default(), 4);
        vm.run_module(compile_source(src, &CompileOptions::default()).unwrap()).unwrap();
        let check = compile_source(
            "if (kept.x !== 9.25 || kept.b.num !== 19) throw 5;",
            &CompileOptions::default(),
        ).unwrap();
        vm.collect_minor().unwrap();
        vm.run_module(check.clone()).unwrap();
        vm.collect_major().unwrap();
        vm.run_module(check).unwrap();
    }

    #[test]
    fn forwarding_preserves_live_slots_and_independent_boxes() {
        let src = r#"
            function V() { this.init.apply(this, arguments) }
            V.prototype.init = function(x, y, z) {
                this.x = x || 0; this.y = y || 0; this.z = z || 0;
            };
            var M={N:{V:V}};
            function W(){ this.init.apply(this, arguments) }
            W.prototype.init=function(){this.vec=new M.N.V(0,0,0)};
            function make(x,y,z) { let o=new W(); return new V(x*2+o.vec.x, y*2, z*2) }
            function other(x,y,z) { this.x = 7; this.y = 8; this.z = 9 }
            for (let j=0; j<20; ++j) {new V(1,2,3); new W();}
            for (let i=0; i<80; ++i) {
                let v = make(0.55, 1.1, 0.55);
                v.x = 9.9;
                if (v.x !== 9.9 || v.y !== 2.2 || v.z !== 1.1) throw i;
            }

            let a = make(-0, NaN, Infinity);
            if (!Object.is(a.x, 0) || a.y !== 0 || a.z !== Infinity) throw 1;
            M.N.V = other;
            if (make(0.55,1.1,0.55).x !== 8.1) throw 2;
            M.N.V = V;
            V.prototype.init = function(x,y,z) { this.x = x + 1 };
            if (make(0.55,1.1,0.55).x !== 3.1) throw 3;
            V.prototype.init.apply = function(v,args) { v.x = 29 };
            if (make(0.55,1.1,0.55).x !== 29) throw 4;
            Object.defineProperty(W.prototype, 'vec', { set(v) { throw 37 } });
            try { make(0.55,1.1,0.55); throw 5 } catch(e) { if(e !== 37) throw 6 }
        "#;
        check(
            src,
            5,
            &[
                "INIT_FORWARD",
                "INIT_NESTED",
                "FORWARD_NUMBERS",
                "FORWARD_CHILD",
                "FORWARD_CACHE",
                "NUMERIC_FACTORY",
            ],
            |lir| assert_eq!(lir.pairs.len(), 2),
        );
    }

    mod arithmetic;
    mod advance;
    mod lookup;

    #[test]
    fn composite_factories_guard_methods_and_preserve_every_invocation() {
        let src = r#"
            function Rec(){ this.set.apply(this, arguments) }
            function set(x,y,z){ this.x=x; this.y=y; this.z=z }
            Rec.prototype.set=set;
            Rec.prototype.sub=function(a,b){
                let r=new Rec(0,0,0);
                r.x=a.x-b.x; r.y=a.y-b.y; r.z=a.z-b.z;
                return r;
            };
            Rec.prototype.scale=function(a,b){
                let r=new Rec(0,0,0);
                r.x=a.x*b; r.y=a.y*b; r.z=a.z*b;
                return r;
            };
            function combine(a,b,s){
                let result=new Rec(0,0,0);
                result=Rec.prototype.sub(Rec.prototype.scale(a,1-s),Rec.prototype.scale(b,s));
                return result;
            }
            function update(a,b,s){
                let v=combine(a,b,s);
                return v.x+v.y*2+v.z*3;
            }
            var a=new Rec(1,2,4), b=new Rec(3,5,7), hits=0;
            for(let i=0;i<16;++i) combine(a,b,0.31);
            for(let i=0;i<50;++i) if(!(Math.abs(update(a,b,0.31)-(17*0.69-34*0.31))<1e-8)) throw 1;
            var seen=[];
            Rec.prototype.set=function(x,y,z){seen.push(this);set.call(this,x,y,z)};
            update(a,b,0.31);
            if(seen.length!==4 || seen[0]===seen[1] || seen[2]===seen[3]) throw 9;
            Rec.prototype.set=set;
            var old=Rec.prototype.scale;
            Rec.prototype.scale=function(u,v){++hits; return old(u,v)};
            update(a,b,0.31);
            if(hits!==2) throw 2;
            Rec.prototype.scale=old;
            b.y={valueOf(){++hits; return 5}};
            update(a,b,0.31);
            if(hits!==3) throw 3;
            Object.defineProperty(b,'z',{get(){++hits;throw 6}});
            try { update(a,b,0.31); throw 7 } catch(e) { if(e!==6 || hits!==5) throw 8 }
        "#;
        let features = [
            "COMPOSITE",
            "INIT_FORWARD",
            "RECORD_FACTORY",
            "RECORD_UPDATES",
            "FORWARD_CACHE",
        ];
        check(src, 6, &features, |lir| assert_eq!(lir.pairs.len(), 1));

        // The second call still observes b.y and b.z even if its result
        // is discarded. The two uses of saved cannot account for it.
        let unused = src
            .replace(
                "result=Rec.prototype.sub(Rec.prototype.scale(a,1-s),Rec.prototype.scale(b,s));",
                "let saved=Rec.prototype.scale(a,1-s);
                 Rec.prototype.scale(b,s);
                 result=Rec.prototype.sub(saved,saved);",
            )
            .replace("17*0.69-34*0.31", "0");
        check(&unused, 6, &features, |lir| assert!(lir.pairs.is_empty()));
    }

    #[test]
    fn forwarded_pair_preserves_inputs_and_rechecks_initializer() {
        let src = r#"
            function Box() { this.init.apply(this, arguments) }
            Box.prototype.init = function(tag, result) { this.tag = tag; this.result = result }
            function Read(x, y) { this.x = x; this.y = y }
            Read.prototype.amount = function(v) { return this.x * v.x + this.y * v.y + this.y }
            var convert = {
              scale: function(v, n) { return [v, n] },
              finish: function(pair, extra) { return [pair[0], pair[1], extra] }
            };
            function wrap(tag, source, extra) {
              let n = -source.amount(extra);
              let result = convert.finish(convert.scale(source, 2*n), extra);
              return new Box(tag, result);
            }
            let src = new Read(2, 3), other = new Read(4, 5);
            for(let i=0; i<10; i++) new Box(src, other);
            for(let i=0; i<40; i++) {
                let v = wrap(src, src, other);
                if(v.tag !== src || v.result[0] !== src || v.result[1] !== -52 || v.result[2] !== other) throw 1;
            }
            src.x = 2.25;
            if (wrap(src, src, other).result[1] !== -54) throw 8;
            src.x = 2;
            let saved = Box.prototype.init;
            if(!Object.is(wrap(-0,src,other).tag,-0)) throw 2;
            if(wrap("value",src,other).tag !== "value" || wrap(null,src,other).tag !== null) throw 3;
            Box.prototype.init = function(a,b) { this.tag = a; this.result=19 };
            if(wrap(src,src,other).result !== 19) throw 4;
            Box.prototype.init = saved;
            saved.apply = function(v, args) { v.tag = args[1][1] };
            if(wrap(src,src,other).tag !== -52) throw 5;
            delete saved.apply;
            let hits=0;
            Object.defineProperty(Box.prototype, "tag", {set(v){++hits; throw 48}});
            try { wrap(src,src,other); throw 6 } catch(e) { if(e!==48 || hits!==1) throw 7 }
            let coercions = 0;
            src.x = {valueOf(){ ++coercions; throw 49 }};
            try { wrap(src,src,other); throw 9 } catch(e) { if(e!==49 || coercions!==1) throw 10 }
        "#;
        check(
            src,
            7,
            &[
                "DERIVED_RECORD",
                "INIT_FORWARD",
                "INIT_DIRECT",
                "FORWARD_PAIR",
                "FORWARD_CACHE",
            ],
            |lir| assert_eq!(lir.pairs.len(), 1),
        );
    }

    #[test]
    fn instanceof_rechecks_live_targets_and_preserves_hook_exits() {
        let src = r#"
            function Box(key, next) { this.key = key; this.next = next }
            function same(a, b) { return a === b }
            function equal(a, b) {
                if (!(a instanceof Box) || !(b instanceof Box)) return false;
                while (a !== null && b !== null) {
                    if (!same(a.key,b.key)) return false;
                    a = a.next; b = b.next;
                }
                return a === b;
            }
            var original = Box, target = Box.prototype;
            var base = new Box(1, null), pair = new Box(2, base);
            for (let i=0; i<32; ++i) {
                if (!equal(pair, pair) || equal(pair, base) || equal(i, pair)) throw 10;
            }
            var linked = Object.create(pair);
            if (!equal(linked, pair)) throw 11;
            Box.prototype = {};
            if (equal(pair, pair)) throw 12;
            Box.prototype = 0;
            if (equal(null, pair)) throw 13;
            try { equal(pair, pair); throw 14 } catch(e) { if (!(e instanceof TypeError)) throw e }
            Box.prototype = target;
            if (!equal(base, base)) throw 15;
            function Other() {}
            Box = Other;
            if (equal(pair, pair)) throw 16;
            // The field value must be available to the operation exit
            // when a packed RHS is no longer an object.
            for (const invalid of [7, -2.5, "x", null, undefined]) {
                Box = invalid;
                try { equal(pair, pair); throw 22 }
                catch(e) { if (!(e instanceof TypeError)) throw e }
            }
            Box = original;
            var calls = 0;
            var trap = new Proxy(base, {getPrototypeOf() { ++calls; throw 17 }});
            try { equal(base, trap); throw 18 } catch(e) { if (e !== 17 || calls !== 1) throw e }
            var parent = Object.create(Function.prototype);
            Object.defineProperty(parent, Symbol.hasInstance, { value() { ++calls; return false }});
            Object.setPrototypeOf(Box, parent);
            if (equal(pair, pair) || calls !== 2) throw 19;
            Object.setPrototypeOf(Box, Function.prototype);
            Object.defineProperty(Box, Symbol.hasInstance, {get(){ ++calls; throw 20 }});
            try { equal(0, pair); throw 21 } catch(e) { if (e !== 20 || calls !== 3) throw e }
        "#;
        check(src, 3, &["RECORD_COMPARE", "INSTANCE_SLOT"], |lir| {
            assert_eq!(lir.instances.len(), 2);
        });
    }

    #[test]
    fn adjacent_instance_tests_preserve_field_guards_and_replay_hooks_once() {
        let src = r#"
            function Box(key, next) { this.key=key; this.next=next; }
            function same(a,b) { return a===b; }
            function equal(a,b) {
                if (!(b instanceof Box)) return false;
                if (!(a instanceof Box)) return false;
                if (a.key!==b.key) return false;
                a=a.next; b=b.next;
                while(a!==null && b!==null) {
                    if(!same(a.key,b.key)) return false;
                    a=a.next; b=b.next;
                }
                return a===b;
            }
            let x={}, y={}, end=new Box(1,null);
            let a=new Box(x,end), b=new Box(x,end), c=new Box(y,end);
            for(let i=0;i<32;i++) {
                if(!equal(a,b) || equal(a,c) || equal(i,c)) throw 1;
            }
            if(!equal(a,a)) throw 2;
            b.next=null;
            if(equal(a,b)) throw 3;
            b.next=end;
            a.key=1.5; b.key=3/2;
            if(!equal(a,b)) throw 4;
            a.key=NaN; b.key=NaN;
            if(equal(a,b)) throw 5;
            a.key="ab"; b.key=["a","b"].join("");
            if(!equal(a,b)) throw 12;
            a.key=x; b.key=x;
            const extra=Object.create(a);
            if(!equal(extra,b)) throw 6;
            let calls=0;
            Object.defineProperty(b,'key',{get(){++calls;return x}});
            if(!equal(a,b) || calls!==1) throw 7;
            let thrown=new Proxy(a,{getPrototypeOf(){++calls;throw 8}});
            try {equal(thrown,b);throw 9;}catch(e){if(e!==8 || calls!==2)throw 10;}
            Object.defineProperty(Box,Symbol.hasInstance,{value(o){++calls;return o===a}});
            if(equal(b,a) || calls!==4) throw 11;
        "#;
        for prelude in ["", "var p0,p1,p2,p3,p4,p5,p6,p7,p8,p9;"] {
            check(
                &format!("{prelude}{src}"),
                3,
                &["RECORD_COMPARE", "INSTANCE_SLOT"],
                |lir| assert_eq!(lir.instances.len(), 2),
            );
        }
    }

    const RECURSIVE_MATCH: &str = r#"
            function match(a,b) {
                if (!(b instanceof Pair)) return a === b;
                if (!(a instanceof Pair)) return false;
                if (a.key === b.key) {
                    a = a.next; b = b.next;
                    while (true) {
                        if (a === null) return b === null;
                        if (b === null) return false;
                        if (match(a.key,b.key) !== false) {
                            a = a.next; b = b.next;
                        } else return false;
                    }
                } else return false;
            }
            function Pair(key,next) { this.key=key; this.next=next; }
            let x={}, y={}, u=new Pair(x,null), v=new Pair(y,null);
            let ca = new Pair(u,null), cb = new Pair(v,null);
            let a = new Pair(x,ca), b = new Pair(x,cb);
        "#;

    #[test]
    fn first_recursive_mismatch_observes_rebinding_and_hooks() {
        use crate::arch::x86_64_dv::EMITTED_CHILD;
        EMITTED_CHILD.set(false);
        let src = r#"
            for (let i=0; i<32; i++) {
                if (!match(a,a) || match(a,b)) throw 1;
            }
            const orig = match;
            let calls=0;
            match = function(p,q) { calls++; return true; };
            if (!orig(a,b) || calls!==1) throw 2;
            match = orig;
            v.key=x;
            if (!match(a,b)) throw 3;
            v.key=y;
            let tail = new Pair(new Pair(u,null),null);
            ca.next=tail;
            if (match(a,b)) throw 4;
            ca.next=null;
            Object.defineProperty(cb,'key',{get(){calls++;return u}});
            if (!match(a,b) || calls!==2) throw 5;
            Object.defineProperty(Pair,Symbol.hasInstance,{
                value(p){calls++; if(p===u) throw 6; return true;}
            });
            try { match(a,b); throw 7; } catch (e) {
                if (e!==6 || calls!==6) throw 8;
            }
        "#;
        for prelude in ["", "var p0,p1,p2,p3,p4,p5,p6,p7,p8,p9;"] {
            check(
                &format!("{prelude}{RECURSIVE_MATCH}{src}"),
                1,
                &[
                    "RECORD_COMPARE", "INSTANCE_SLOT", "DIRECT_GLOBAL", "INSTANCE_PAIR",
                    "INSTANCE_FIELDS", "PAIR_CHILD",
                ],
                |lir| {
                    assert_eq!(lir.instances.len(), 2);
                    assert!(lir.methods.iter().any(|m| m.id == 1));
                    assert!(EMITTED_CHILD.get());
                },
            );
        }
    }

    const SCAN: &str = r#"
        function scan(l,r) {
            if (!(l instanceof Pair)) return false;
            if (!(r instanceof Pair)) return false;
            while(l !== null && r !== null) {
                if (match(l.key,r.key) === false) return false;
                l=l.next; r=r.next;
            }
            return l===r;
        }
        let left=new Pair(a,null), right=new Pair(b,null);
        for (let i=0;i<32;i++) {
            if (!match(a,a) || match(a,b)) throw 1;
        }
        for (let i=0;i<32;i++) {
            if (scan(left,right) || scan(ca,cb) || !scan(left,left)) throw 2;
        }
    "#;

    #[test]
    fn caller_rejects_primitive_child_only_for_a_direct_right_instance() {
        use crate::arch::x86_64_dv::paired::{EMITTED_EDGE, EMITTED_PRIMITIVE};
        let src = r#"
            for (const value of ["other", 0, -3, 0.125, 3n]) {
                ca.key=value;
                if (scan(left,right)) throw 3;
            }
            ca.key="same";
            cb.key="same";
            if (!scan(left,right)) throw 4;
            cb.key=v;
            let original=match, calls=0;
            match=function() { ++calls; return true };
            if (!scan(left,right) || calls!==1) throw 5;
            match=original;
            let reads=0;
            Object.defineProperty(cb, "key", {get(){++reads; return v}});
            if (scan(left,right) || reads!==1) throw 6;
            Object.defineProperty(Pair, Symbol.hasInstance, {
                value(o){if(o==="same")throw 7; return true}
            });
            try {scan(left,right); throw 8}
            catch(e){if(e!==7 || reads!==2)throw 9}
        "#;
        for prelude in ["", "var p0,p1,p2,p3,p4,p5,p6,p7,p8,p9;"] {
            EMITTED_PRIMITIVE.set(false);
            EMITTED_EDGE.set(false);
            check(
                &format!("{prelude}{RECURSIVE_MATCH}{SCAN}{src}"),
                3,
                &["RECORD_COMPARE", "INSTANCE_SLOT", "DIRECT_GLOBAL", "INLINE_MISMATCH", "PAIR_LEAF"],
                |lir| {
                    assert!(lir.predicate.is_some());
                    assert!(EMITTED_PRIMITIVE.get());
                    assert!(EMITTED_EDGE.get());
                },
            );
        }
    }

    #[test]
    fn caller_preserves_a_different_primitive_result() {
        use crate::arch::x86_64_dv::paired::EMITTED_PRIMITIVE;
        EMITTED_PRIMITIVE.set(false);
        let predicate = RECURSIVE_MATCH.replace(
            "if (!(a instanceof Pair)) return false;",
            "if (!(a instanceof Pair)) return true;",
        );
        let src = r#"
            ca.key="x";
            if (!scan(left,right)) throw 3;
        "#;
        check(
            &format!("{predicate}{SCAN}{src}"),
            3,
            &["RECORD_COMPARE", "INSTANCE_SLOT", "DIRECT_GLOBAL", "INLINE_MISMATCH", "PAIR_LEAF"],
            |lir| {
                assert!(lir.predicate.is_some());
                assert!(!EMITTED_PRIMITIVE.get());
            },
        );
    }

    #[test]
    fn direct_caller_preserves_recursive_predicate_guards() {
        let src = r#"
            for (let [value,other] of [[0,-7],[-7,0],[0.125,1.5],["key","x"],[3n,4n],
                                       [null,undefined],[undefined,null],[true,false]]) {
                left.key = right.key = value;
                if (!scan(left,right)) throw 10;
                left.key = other;
                if (scan(left,right)) throw 11;
            }
            left.key = a; right.key = b;
            let orig=match, calls=0;
            match=function() { ++calls; return true };
            if (!scan(left,right) || calls!==1) throw 3;
            match=orig;
            v.key=x;
            if (!scan(left,right)) throw 4;
            v.key=y;
            let proto=Pair.prototype;
            Pair.prototype={};
            if (scan(left,right)) throw 5;
            Pair.prototype=proto;
            Object.defineProperty(cb,'key',{get(){++calls;return u}});
            if (!scan(left,right) || calls!==2) throw 6;
            Object.defineProperty(Pair,Symbol.hasInstance,{
                value(p){++calls; if(p===u) throw 7; return true;}
            });
            try { scan(left,right); throw 8; } catch (e) {
                if (e!==7 || calls!==8) throw 9;
            }
        "#;
        for prelude in ["", "var p0,p1,p2,p3,p4,p5,p6,p7,p8,p9;"] {
            check(
                &format!("{prelude}{RECURSIVE_MATCH}{SCAN}{src}"),
                3,
                &["RECORD_COMPARE", "INSTANCE_SLOT", "DIRECT_GLOBAL", "INLINE_MISMATCH"],
                |lir| assert!(lir.predicate.is_some()),
            );
        }
    }

    // Fill the global inline storage before installing these bindings.
    const BINDING: &str = r#"
        var p0,p1,p2,p3,p4,p5,p6,p7,p8,p9;
        function match(a,b) {
            if (!(b instanceof Pair)) {
                let v = lookup(b,bindings);
                if(v!==false) return equal(a,v.next);
                if(isNum(b))return equal(a,b);
                bindings=new Pair(new Pair(b,a),bindings);
                return true;
            }
            if (!(a instanceof Pair)) return false;
            if (a.key === b.key) {
                a = a.next; b = b.next;
                while (true) {
                    if (a === null) return b === null;
                    if (b === null) return false;
                    if (match(a.key,b.key) !== false) {
                        a = a.next; b = b.next;
                    } else return false;
                }
            } else return false;
        }
        function Pair(key,next) {this.key=key;this.next=next}
        function lookup(k,node) {
            while(node!==null){
                if(node.key.key===k)return node.key;
                node=node.next;
            }
            return false;
        }
        function isNum(v) {return typeof v==="number"}
        function equal(a,b) {return a===b}
        globalThis.bindings=null;
        let key={}, item={}, a=new Pair(key,new Pair(item,null));
        let b=new Pair(key,new Pair("x",null)), c=new Pair(key,new Pair("y",null));
        let d=new Pair(key,new Pair(a,null));
        let testNode=new Pair(new Pair("x",item),null);
        for(let i=0;i<10;i++){lookup(i%2?"x":"y",testNode);isNum(i);}
        for(let i=0;i<24;i++) {
            bindings=null;
            if(!match(a,b)||bindings.key.key!=="x"||bindings.key.next!==item||bindings.next!==null)throw 1;
            if(match(b,d))throw 2;
        }
    "#;

    fn check_binding(suffix: &str) {
        use crate::arch::x86_64_dv::paired::EMITTED_TERMINAL;
        EMITTED_TERMINAL.set(false);
        check(
            &format!("{BINDING}{suffix}"),
            1,
            &[
                "RECORD_COMPARE", "INSTANCE_SLOT", "DIRECT_GLOBAL", "LATE_GLOBAL",
                "PAIR_BIND", "PAIR_CONSTRUCT", "GLOBAL_STORE", "INIT_DIRECT", "DIRECT_PAIR",
            ],
            |_| assert!(EMITTED_TERMINAL.get()),
        );
    }

    #[test]
    fn recursive_binding_preserves_aliases_and_rechecks_helpers() {
        check_binding(r#"
            let old=bindings;
            if(!match(a,c)||bindings.next!==old)throw 3;
            bindings=null;
            a.next.key="other";
            if(!match(a,c)||bindings.key.next!=="other")throw 4;
            bindings=null;
            a.next.key=3.5;
            if(!match(a,b)||bindings.key.next!==3.5)throw 5;
            let calls=0;
            lookup=function(k,t){++calls;return new Pair(k,item)};
            bindings=null;
            if(match(a,b)||bindings!==null||calls!==1)throw 6;
            lookup=function(k,t){++calls;return false};
            isNum=function(s){++calls;return true};
            if(match(a,b)||bindings!==null||calls!==3)throw 7;
        "#);
    }

    #[test]
    fn recursive_binding_checks_chain_keys_and_replays_every_miss() {
        use crate::arch::x86_64_dv::paired::EMITTED_TERMINAL;
        EMITTED_TERMINAL.set(false);
        let cases = r#"
            bindings=null;
            for (let k of ["alpha", "bravo", "gamma", "delta", "omega", "purple"]) {
                b.next.key=k;
                let old=bindings;
                if(!match(a,b)||bindings.key.key!==k||bindings.next!==old)throw 3;
            }
            bindings=null;
            for (let k of ["λa", "λb", "λc"]) {
                b.next.key=k;
                let old=bindings;
                if(!match(a,b)||bindings.key.key!==k||bindings.next!==old)throw 4;
            }
            b.next.key=["λ","a"].join("");
            let old=bindings;
            if(!match(a,b)||bindings!==old)throw 5;
            a.next.key={};
            if(match(a,b)||bindings!==old)throw 6;
            let calls=0;
            Object.defineProperty(old.next.key,"key",{get(){++calls;return "λa"}});
            if(match(a,b)||bindings!==old||calls!==1)throw 7;
            Object.defineProperty(old,"next",{get(){throw 8}});
            try {match(a,b);throw 9} catch(e){if(e!==8||bindings!==old)throw 10}
        "#;
        check(
            &format!("{BINDING}{cases}"),
            1,
            &[
                "RECORD_COMPARE", "INSTANCE_SLOT", "DIRECT_GLOBAL", "LATE_GLOBAL",
                "PAIR_BIND", "PAIR_CONSTRUCT", "GLOBAL_STORE", "INIT_DIRECT", "DIRECT_PAIR",
                "BIND_CHAIN",
            ],
            |lir| {
                assert!(EMITTED_TERMINAL.get());
                assert!(lir.methods.iter().any(|m| m.lookup_shape().is_some()));
            },
        );
    }

    #[test]
    fn recursive_binding_respects_a_different_lookup_field() {
        let src = BINDING.replace("node.key.key===k", "node.key.next===k");
        let suffix = r#"
            bindings = new Pair(new Pair("alpha","bravo"),null);
            let old = bindings;
            b.next.key = "bravo";
            if(match(a,b)||bindings!==old)throw 3;
        "#;
        check(
            &format!("{src}{suffix}"), 1,
            &["RECORD_COMPARE", "INSTANCE_SLOT", "DIRECT_GLOBAL", "LATE_GLOBAL"],
            |lir| assert!(lir.methods.iter().all(|m| m.lookup_shape().is_none())),
        );
    }

    #[test]
    fn recursive_binding_preserves_getters_and_instance_hooks() {
        check_binding(r#"
            let reads=0, replacements=0, hooks=0;
            Object.defineProperty(b.next,"key",{get(){++reads;return "z"}});
            bindings=null;
            if(!match(a,b)||bindings.key.key!=="z"||reads!==1)throw 3;
            let f=match;
            match=function(a,b){++replacements;return false};
            if(f(a,b)||reads!==2||replacements!==1)throw 4;
            match=f;
            Pair.prototype={};
            bindings=null;
            if(!match(a,b)||bindings.key.key!==b)throw 5;
            Object.defineProperty(Pair,Symbol.hasInstance,{
                value(o){++hooks;if(o==="z")throw 9;return true}
            });
            try{match(a,b);throw 7}catch(e){if(e!==9||reads!==3||hooks!==3)throw 8}
        "#);
    }

    const COPY: &str = r#"
        var p0,p1,p2,p3,p4,p5,p6,p7,p8,p9;
        function visit(node) {
            visits++;
            if (!(node instanceof Cell)) return node;
            let result=new Cell(node.head, node.tail===null
                ? null : new Cell(visit(node.tail.head),rest(node.tail.tail)));
            let cursor=node.head[1];
            while(true) {
                if(cursor===null)return result;
                if(include(cursor))side++;
                cursor=cursor.tail;
            }
        }
        function Cell(head,tail){this.head=head;this.tail=tail}
        function rest(v){return v;}
        function include(v){return !!v.head}
        globalThis.visits=0;
        globalThis.side=0;
        let key=["k",null], child=new Cell(key,null);
        let root=new Cell(["o",null],new Cell(child,null));
        for(let i=0;i<32;i++) {
            let v=visit(root).tail.head;
            if(v===child || v.head!==key || v.tail!==null || visits!==2*i+2)throw 1;
        }
    "#;

    #[test]
    fn copied_suffix_checks_both_keys_and_preserves_partial_progress() {
        use crate::arch::x86_64_dv::paired::EMITTED_COPY_TAIL;
        let src = COPY.replace("rest(node.tail.tail)", "pass(node.tail.tail)").replace(
            "function rest(v){return v;}",
            &format!("{} function pass(v){{return v;}}", list::HELPER),
        );
        let suffix = r#"
            let key2=["k2",null], child2=new Cell(key2,null);
            let last=new Cell(child,null), list=new Cell(child,last);
            for (let j=0; j<32; ++j) {
                last.head=j%2===0 ? child : child2;
                let v=rest(list);
                if(v===list || v.tail===last || v.head===v.tail.head || v.head===child
                    || v.tail.head===last.head || v.head.head!==key
                    || v.tail.head.head!==last.head.head || v.tail.head.tail!==null
                    || v.tail.tail!==null || visits!==66+2*j)throw 2;
            }
            visits=268435454;
            rest(list);
            if(visits!==268435456)throw 3;
            visits=0;
            let hits=0, old=rest;
            rest=function(v){++hits;return 20};
            if(old(list).tail.tail!==20 || hits!==1 || visits!==2)throw 4;
            rest=old;
            last.head=new Cell(["late",null],null);
            Object.defineProperty(last.head.head,1,{get(){++hits; throw 6}});
            try { rest(list); throw 5 } catch(e){if(e!==6 || hits!==2 || visits!==4)throw 7}
            Object.defineProperty(last,"head",{get(){++hits;throw 9}});
            try { rest(list); throw 8 } catch(e){if(e!==9 || hits!==3 || visits!==5)throw 10}
        "#;
        EMITTED_COPY_TAIL.set(false);
        let features = ["INSTANCE_SLOT", "DIRECT_GLOBAL", "LATE_GLOBAL",
            "LEAF_COPY", "PAIR_CONSTRUCT", "GLOBAL_STORE", "INIT_DIRECT", "DIRECT_PAIR", "COPY_TAIL"];
        check(&format!("{src}{suffix}"), 3, &features, |_| {});
        if features.iter().all(|f| std::env::var_os(format!("IBEX_JIT_NO_{f}")).is_none()) {
            assert!(EMITTED_COPY_TAIL.get());
        }
    }

    fn check_copy(source: &str, suffix: &str) {
        check(
            &format!("{source}{suffix}"),
            1,
            &[
                "INSTANCE_SLOT",
                "DIRECT_GLOBAL",
                "LATE_GLOBAL",
                "LEAF_COPY",
                "PAIR_CONSTRUCT",
                "GLOBAL_STORE",
                "INIT_DIRECT",
                "DIRECT_PAIR",
            ],
            |lir| assert!(lir.leaf_copy.is_some()),
        );
    }

    #[test]
    fn recursive_copy_handles_counter_overflow_and_observable_indices() {
        check_copy(
            COPY,
            r#"
            root.tail.head="leaf";
            if(visit(root).tail.head!=="leaf" || visits!==66)throw 2;
            root.tail.head=child;
            visits=268435454;
            if(visit(root).tail.head.head!==key || visits!==268435456)throw 3;
            visits=0;
            key[1]=child;
            if(visit(root).tail.head.head!==key || visits!==2 || side!==1)throw 4;
            visits=0;
            let reads=0;
            Object.defineProperty(key,1,{get(){++reads; throw 6}});
            try{visit(root); throw 7}catch(e){if(e!==6 || reads!==1 || visits!==2)throw 8}
        "#,
        );
    }

    #[test]
    fn recursive_copy_rechecks_live_callee_and_instance_hook() {
        check_copy(
            COPY,
            r#"
            const saved=visit;
            let seen=0;
            visit=function(v){++seen;return v};
            if(saved(root).tail.head!==child || seen!==1 || visits!==65)throw 2;
            visit=saved;
            Object.defineProperty(Cell,Symbol.hasInstance,{
                value(o){++seen;if(o===child)throw 5;return true}
            });
            try{visit(root);throw 7}catch(e){if(e!==5 || seen!==3 || visits!==67)throw 8}
        "#,
        );
    }

    #[test]
    fn recursive_copy_rechecks_live_transitions_without_a_counter() {
        let plain = COPY
            .replace("visits++;", "")
            .replace(" || visits!==2*i+2", "")
            .replace("[1]", "[2]")
            .replace(",null]", ",0,null]");
        let suffix = r#"
            let seen = 0;
            Object.defineProperty(Cell.prototype, "head", {
                set(v) { ++seen; if(v === key) throw 3 }
            });
            try { visit(root); throw 4 }
            catch(e) { if(e!==3 || seen!==1)throw 5 }
        "#;
        check_copy(&plain, suffix);
    }

    fn check(src: &str, caller: u32, features: &[&str], verify: fn(&crate::lir::LirFunction)) {
        let bc = compile_source(
            src,
            &CompileOptions {
                is_script: true,
                ..Default::default()
            },
        )
        .unwrap();
        let enabled = features
            .iter()
            .all(|s| std::env::var_os(format!("IBEX_JIT_NO_{s}")).is_none());
        let run = |jit, step, stress| {
            let mut vm = Vm::new(VmConfig {
                lockdown: false,
                fuel_budget: step,
                ..Default::default()
            })
            .unwrap();
            vm.heap.gc_stress = stress;
            vm.state.gc_stress = u32::from(stress);
            if jit {
                let cfg = crate::CompileConfig {
                    verify_always: true,
                    clobber_dead: true,
                    ..Default::default()
                };
                crate::driver_jit::install_runtime_jit(&mut vm, cfg, 4);
                if step == u64::MAX && !stress && enabled {
                    let mut hook = vm.jit_compile_hook.take().unwrap();
                    vm.jit_compile_hook = Some(Box::new(move |vm, module, id| {
                        let entry = hook(vm, module, id)?;
                        if id == caller {
                            let view = vm.modules[module as usize].view();
                            let snap =
                                crate::snapshot::FeedbackSnapshot::capture_live(vm, module, id);
                            let (_, lir, _) = crate::compile_with_vm(
                                &view,
                                id,
                                &snap,
                                Default::default(),
                                Some((vm, module)),
                            )
                            .unwrap();
                            verify(&lir);
                        }
                        Some(entry)
                    }));
                }
            }
            let mut outcome = vm.run_module_stepped(bc.clone()).unwrap();
            let mut pauses = Vec::new();
            while matches!(outcome, RunOutcome::OutOfFuel) {
                pauses.push(vm.fuel_spent());
                assert!(pauses.len() < 1000);
                outcome = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(outcome, RunOutcome::Completed(_)));
            if jit && !stress && step == u64::MAX && enabled {
                assert!(vm.modules[0].jit_fns[caller as usize].is_some());
            }
            (vm.fuel_spent(), pauses)
        };
        for stress in [false, true] {
            for step in [7, 17, u64::MAX] {
                assert_eq!(run(true, step, stress), run(false, step, stress));
            }
        }
    }
}
