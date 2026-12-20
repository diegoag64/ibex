//! @ref LLP 0032.002#2.4 — construct three-field records or compose their arithmetic factories.
use super::*;
pub(crate) mod linked;

use crate::arch::composition::{Method, Operation};
use crate::arch::leaf as forward;
use core::mem::offset_of;
use ibex_bc::decode::{DecodedInst, DecodedOp as Op};
use ibex_heap::ClosureCell;
use ibex_heap::{CellHeader, CellKind};
use ibex_vm::{
    Vm,
    abi::{ForwardCache, ForwardEntry, VmState},
};
type Sample<'a> = crate::arch::composition::Sample<'a, Global>;
type Composite = crate::arch::composition::Composite<Global>;

#[derive(Clone, Copy, Debug)]
pub(super) struct Global {
    pub(super) overflow: Option<u16>,
    shape: u32,
    slot: u16,
}
#[derive(Clone, Copy, Debug)]
struct Layout {
    props: Global,
}
#[derive(Clone, Copy, Debug)]
struct Wrapper {
    shape: u32,
    keys: u32,
    target: u32,
    id: u32,
    way: usize,
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct Plan {
    result: ValId,
    module: u32,
    layout: Layout,
    regs: u16,
    wrapper: Wrapper,
    shape: u32,
    operations: Option<Composite>,
}

fn header(vm: &Vm, p: ibex_value::HeapPtr32) -> Option<(u32, u16)> {
    if p.is_null() {
        return None;
    }
    // SAFETY: only sampled from live roots without intervening allocation.
    let h = unsafe { &*vm.heap.ptr_to_raw(p).cast::<CellHeader>() };
    (h.kind() == Some(CellKind::Object)
        && h.extra != 0
        && vm.shapes.is_valid_id(h.extra)
        && !vm.shapes.is_dict(h.extra))
    .then(|| (h.extra, h.aux()))
}
// Slots are LDR W immediates, including the header before the payload.
const SLOT_LIMIT: u32 = 4096 - OBJ_OFF_SLOTS as u32 / 4;
impl Global {
    // @ref LLP 0032.003#2.1 — the global may have outgrown its inline slots.
    pub(super) fn load_object(self, a: &mut Arm64Asm<'_>, r: u32, miss: Label) {
        header_guard(a, r, self, miss);
        field(a, r, r, self.slot, miss);
        a.cbz_w(r, miss);
    }

    pub(super) fn sample(vm: &Vm, p: ibex_value::HeapPtr32, k: u32) -> Option<(Self, ibex_value::Value)> {
        let (shape, cap) = header(vm, p)?;
        let prop = vm.shapes.lookup(shape, k)?;
        if k == u32::MAX
            || prop.attrs & ibex_vm::shape::PROP_ACCESSOR != 0
            || prop.slot >= SLOT_LIMIT
        {
            return None;
        }
        Some((
            Self {
                shape,
                overflow: (prop.slot >= u32::from(cap)).then_some(cap),
                slot: if prop.slot >= u32::from(cap) {
                    prop.slot as u16 - cap
                } else {
                    prop.slot as u16
                },
            },
            ibex_vm::object::read_own_slot(vm, p, prop.slot),
        ))
    }
}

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
    let m = vm.modules.get(module as usize)?;
    let owner = |val: ValId| {
        let v = predict(vm, module, h, val, depth - 1)?;
        let p = v.as_ptr().filter(|_| v.is_object())?;
        Some(forward::closure(vm, module, v).map_or(p, |c| c.props))
    };
    Some(match h.inst(callee).op {
        HirOp::GetGlobalById { atom, .. } => {
            Global::sample(
                vm,
                vm.state.global_obj,
                *m.mod_str_atoms.get(atom as usize)?,
            )?
            .1
        }
        HirOp::LoadGlobal => ibex_value::Value::from_object(vm.state.global_obj),
        HirOp::GuardObjShape { val, .. } => return predict(vm, module, h, val, depth - 1),
        HirOp::LoadObjSlot { obj, slot }
        | HirOp::LoadObjOverflowSlot {
            obj, ov_slot: slot, ..
        } => {
            let p = owner(obj)?;
            let HirOp::GuardObjShape { shape_id, .. } = h.inst(obj).op else {
                return None;
            };
            let (shape, cap) = header(vm, p)?;
            let overflow = matches!(h.inst(callee).op, HirOp::LoadObjOverflowSlot { .. });
            if shape_id != shape || (!overflow && slot >= cap) {
                return None;
            }
            ibex_vm::object::read_own_slot(
                vm,
                p,
                u32::from(slot) + if overflow { u32::from(cap) } else { 0 },
            )
        }
        HirOp::GetById { obj, atom, .. } => {
            Global::sample(vm, owner(obj)?, *m.mod_str_atoms.get(atom as usize)?)?.1
        }
        _ => return None,
    })
}
// @ref LLP 0032.002#2.4 — retain only IDs, shapes, slots and a cache way.
pub(crate) fn plans(vm: &Vm, module: u32, h: &HirFunction) -> Vec<Plan> {
    // A small heap must retain all original allocation points.
    if vm.heap.max_heap_bytes < ibex_heap::DEFAULT_MAX_HEAP_BYTES {
        return Vec::new();
    }
    let mut live = h.insts.iter().filter(|i| !i.dead);
    // Keep an existing composite site in preference to a single allocation.
    let plan = live
        .clone()
        .find_map(|i| {
            let HirOp::Call {
                callee,
                ref args,
                bc_pc,
                deopt,
                ..
            } = i.op
            else {
                return None;
            };
            if args.len() != 3 || bc_pc != h.deopts[deopt as usize].bc_pc {
                return None;
            }
            select(vm, module, h, callee, i.val)
        })
        .or_else(|| {
            if std::env::var_os("IBEX_JIT_NO_ARM_TRIPLE").is_some() {
                return None;
            }
            live.find_map(|i| {
                let HirOp::Construct {
                    callee,
                    ref args,
                    bc_pc,
                    deopt,
                    ..
                } = i.op
                else {
                    return None;
                };
                if args.len() != 3 || bc_pc != h.deopts[deopt as usize].bc_pc {
                    return None;
                }
                let v = predict(vm, module, h, callee, 14)?;
                let cl = forward::closure(vm, module, v)?;
                let (layout, wrapper, shape, regs, _) = Layout::sample(vm, module, cl)?;
                wrapper.id.checked_mul(SIZE_FUNC_EXEC_META as u32)?;
                wrapper.target.checked_mul(SIZE_FUNC_EXEC_META as u32)?;
                (regs <= 500).then_some(Plan {
                    result: i.val,
                    module,
                    layout,
                    wrapper,
                    regs,
                    shape,
                    operations: None,
                })
            })
        });
    plan.into_iter().collect()
}

fn select(vm: &Vm, module: u32, h: &HirFunction, callee: ValId, result: ValId) -> Option<Plan> {
    let v = predict(vm, module, h, callee, 14)?;
    let id = forward::closure(vm, module, v)?.header.extra;
    let (code, frame) = crate::arch::composition::body(vm, module, id)?;
    let (ret, body) = code.split_last()?;
    let Op::Ret(out) = ret.op else { return None };
    let (sample, layout, wrapper, extra) = Sample::constructor(vm, module, body)?;
    let (c, regs) = sample.scan(id, body, out)?;
    if usize::from(frame) + usize::from(regs) + usize::from(extra) > 500 {
        return None;
    }
    // All JIT tables use a byte displacement in the A64 emitter.
    for id in [
        id,
        wrapper.id,
        wrapper.target,
        c.leaves[0].method.id,
        c.leaves[1].method.id,
        c.join.id,
    ] {
        id.checked_mul(SIZE_FUNC_EXEC_META as u32)?;
    }
    if [c.leaves[0].method, c.leaves[1].method, c.join]
        .iter()
        .any(|m| u32::from(m.slot) >= SLOT_LIMIT)
    {
        return None;
    }
    Some(Plan {
        result,
        module,
        layout,
        regs: frame.checked_add(regs)?.checked_add(extra)?,
        wrapper,
        shape: c.shape,
        operations: Some(c),
    })
}

impl<'a> Sample<'a> {
    fn constructor(
        vm: &'a Vm,
        module: u32,
        body: &[DecodedInst],
    ) -> Option<(Self, Layout, Wrapper, u16)> {
        // Sample one own-data path. Every subsequent lookup in this wrapper
        // and in each verified factory must refer to the same module keys.
        let mut keys = Vec::new();
        let mut path = [None; 4];
        let mut owner = vm.state.global_obj;
        let mut last = None;
        let mut ctor = None;
        for (i, read) in body.iter().take(4).enumerate() {
            let (dst, atom) = match read.op {
                Op::GetGlobalById { dst, atom, .. } if i == 0 => (dst, atom),
                Op::GetById { dst, obj, atom, .. } if Some(obj) == last => (dst, atom),
                _ => return None,
            };
            let m = vm.modules.get(module as usize)?;
            let (step, value) = Global::sample(vm, owner, *m.mod_str_atoms.get(atom as usize)?)?;
            keys.push(atom);
            path[i] = Some(step);
            if let Some(cl) = forward::closure(vm, module, value) {
                ctor = Some(cl);
                break;
            }
            owner = value.as_ptr().filter(|_| value.is_object())?;
            last = Some(dst);
        }
        let (layout, wrapper, shape, extra, p) = Layout::sample(vm, module, ctor?)?;
        let (proto_shape, capacity) = header(vm, p)?;
        Some((
            Self {
                vm,
                module,
                keys,
                path,
                shape,
                prototype: p,
                proto_shape,
                capacity,
            },
            layout,
            wrapper,
            extra,
        ))
    }
}

impl Layout {
    fn sample(
        vm: &Vm,
        module: u32,
        cl: &ClosureCell,
    ) -> Option<(Self, Wrapper, u32, u16, ibex_value::HeapPtr32)> {
        let (props, proto) = Global::sample(vm, cl.props, vm.wk.prototype)?;
        let m = vm.modules.get(module as usize)?;
        let ctor = cl.header.extra;
        let f = m.funcs.get(ctor as usize)?;
        if f.pad0 != 1
            || f.flags & !ibex_bc::FUNC_FLAG_NEEDS_ARGC != 0
            || f.code.is_null()
            || f.aot_fn.is_some()
            || m.jit_fns.get(ctor as usize)?.is_some()
        {
            return None;
        }
        let cache = &vm.state.forward_cache;
        if cache.valid == 0 || cache.epoch != vm.state.proto_epoch || cache.module != module {
            return None;
        }
        let (way, e) = cache
            .entries
            .iter()
            .enumerate()
            .find(|(_, e)| e.shape == cl.instance_shape && e.shape != 0 && e.keys == f.pad1)?;
        let g = m.funcs.get(e.target as usize)?;
        if !matches!(g.pad0, 2 | 3)
            || g.num_params != 3
            || g.num_ics != 3
            || g.aot_fn.is_some()
            || g.code.is_null()
            || m.jit_fns.get(e.target as usize)?.is_some()
            || *m.jit_hotness.get(e.target as usize)? != u16::MAX
        {
            return None;
        }
        let extra = f.num_regs.max(3).checked_add(g.num_regs)?;
        let wrapper = Wrapper {
            shape: e.shape,
            keys: e.keys,
            target: e.target,
            id: ctor,
            way,
        };
        let p = proto.as_ptr().filter(|_| proto.is_object())?;

        let shape = e.final_shape;
        if shape == 0 || !vm.shapes.is_valid_id(shape) || vm.shapes.is_dict(shape) {
            return None;
        }
        Some((Self { props }, wrapper, shape, extra, p))
    }
}

// X13 is the large-offset scratch register used by stack reloads.
const ARG: [u32; 3] = [12, 14, 4];
impl Arm64Emitter<'_> {
    pub(super) fn compose(&mut self, inst: &HirInst) -> Option<Label> {
        let p = *self
            .lir
            .compositions
            .iter()
            .find(|p| p.result == inst.val)?;
        let (HirOp::Call {
            callee, ref args, ..
        }
        | HirOp::Construct {
            callee, ref args, ..
        }) = inst.op
        else {
            return None;
        };
        self.load_gp(5, callee);
        for (reg, arg) in args.iter().enumerate() {
            self.load_gp(ARG[reg], *arg);
        }
        let mut a = Arm64Asm::new(&mut self.buf);
        let miss = a.buf.new_label();
        let done = a.buf.new_label();
        #[cfg(test)]
        if p.operations.is_some() {
            EMITTED.set(true);
        } else {
            TRIPLE.set(true);
        }
        p.emit(&mut a, miss);
        self.store_gp(inst.val, 0);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.b(done);
        a.buf.bind(miss);
        Some(done)
    }
}

fn check(a: &mut Arm64Asm<'_>, base: u32, off: u32, want: u32, miss: Label) {
    a.ldr_w(9, base, off);
    a.cmp_w_const(9, 10, want);
    a.b_cond(ArmCond::Ne, miss);
}

fn header_guard(a: &mut Arm64Asm<'_>, r: u32, layout: Global, miss: Label) {
    a.cbz_w(r, miss);
    a.add_x_uxtw(r, X_CAGE, r);
    a.ldrb_w(9, r, 0);
    a.cmp_w_imm(9, CELL_OBJECT as u32);
    a.b_cond(ArmCond::Ne, miss);
    check(a, r, 4, layout.shape, miss);
    a.ldrh_w(9, r, 2);
    if let Some(cap) = layout.overflow {
        // The global object may keep later bindings in the backing store.
        // Match the exact inline capacity before converting a slot to an index.
        const {
            assert!(SVA_OFF_DATA == OBJ_OFF_SLOTS);
        }
        a.cmp_w_const(9, 10, u32::from(cap));
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(r, r, OBJ_OFF_OVERFLOW as u32);
        a.cbz_w(r, miss);
        a.add_x_uxtw(r, X_CAGE, r);
        a.ldr_w(9, r, SVA_OFF_LEN as u32);
    }
    a.cmp_w_const(9, 10, layout.slot as u32);
    a.b_cond(ArmCond::Ls, miss);
}

fn field(a: &mut Arm64Asm<'_>, dst: u32, obj: u32, slot: u16, miss: Label) {
    a.ldr_w(dst, obj, OBJ_OFF_SLOTS as u32 + 4 * u32::from(slot));
    a.and_w_low_three(9, dst);
    a.cbnz_w(9, miss);
}

fn target(a: &mut Arm64Asm<'_>, id: u32, miss: Label) {
    a.mov_imm64(9, VAL_PTAG_OBJECT);
    a.orr_x(5, 5, 9);
    check_target(a, id, miss);
}

fn checked_box(a: &mut Arm64Asm<'_>, d: u32, miss: Label) {
    // Reject non-finite results. They include every non-finite intermediate.
    a.fabs_d(7, d);
    a.fmov_x_d(9, 7);
    a.mov_imm64(10, f64::INFINITY.to_bits());
    a.cmp_x(9, 10);
    a.b_cond(ArmCond::Cs, miss);
    // @ref LLP 0032.002#2.4 — publish three independent boxes.
    // Every signed 29-bit integer has its low 24 fraction bits
    // clear. Leave those, either zero and other ties to dispatch.
    a.lsl_w_imm(9, 9, 8);
    a.cbz_w(9, miss);
}
impl Plan {
    fn emit(&self, a: &mut Arm64Asm<'_>, miss: Label) {
        let c = self.operations;
        let w = self.wrapper;
        let cost = c.map_or(2, |x| 10 + 2 * u32::from(x.blank));
        check_target(a, c.map_or(w.id, |x| x.id), miss);
        check(a, X_VM, VM_OFF_CUR_MODULE_ID as u32, self.module, miss);
        a.ldr_w(9, X_VM, VM_OFF_GC_STRESS as u32);
        a.cbnz_w(9, miss);
        for offset in [VM_OFF_AOT_DEPTH, VM_OFF_JIT_DEPTH] {
            a.ldr_w(9, X_VM, offset as u32);
            a.cmp_w_imm(9, C_AOT_MAX_DEPTH - 3);
            a.b_cond(ArmCond::Cs, miss);
        }
        check_child_space(a, self.regs, miss);
        a.add_x_imm(
            9,
            X_FP,
            if c.is_some() { 4 } else { 2 } * SIZE_CALL_FRAME as u32,
        );
        a.ldr_x(10, X_VM, VM_OFF_FRAMES_END as u32);
        a.cmp_x(9, 10);
        a.b_cond(ArmCond::Cs, miss);
        // X12, X14 and X4 hold original arguments. W15 retains fuel and W16
        // the unpublished nursery cursor. X8 will hold the prototype.
        a.ldr_w(15, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.cmp_w_imm(15, cost);
        a.b_cond(ArmCond::Ls, miss);
        a.ldr_w(16, X_VM, VM_OFF_NURSERY_PTR as u32);
        a.cbz_w(16, miss);
        a.add_x_imm(9, 16, c.map_or(112, |x| 336 + 64 * u32::from(x.blank)));
        a.ldr_w(10, X_VM, VM_OFF_NURSERY_END as u32);
        a.cmp_x(9, 10);
        a.b_cond(ArmCond::Hi, miss);
        a.ldr_x(0, X_VM, VM_OFF_JIT_FNS as u32);
        a.cbz_x(0, miss);
        a.ldr_x(1, X_VM, VM_OFF_JIT_HOTNESS as u32);
        a.cbz_x(1, miss);
        a.ldr_x(2, X_VM, VM_OFF_FUNCS as u32);
        let mut ids = [w.id, w.target, 0, 0, 0, 0];
        let count = if let Some(c) = c {
            ids[2..].copy_from_slice(&[
                c.id,
                c.leaves[0].method.id,
                c.leaves[1].method.id,
                c.join.id,
            ]);
            6
        } else {
            2
        };
        for (i, &id) in ids[..count].iter().enumerate() {
            if ids[..i].contains(&id) {
                continue;
            }
            a.add_x_offset(3, 0, 9, id * 8);
            a.ldr_x(9, 3, 0);
            a.cbnz_x(9, miss);
            if id != w.id {
                a.add_x_offset(3, 1, 9, id * 2);
                a.ldrh_w(9, 3, 0);
                a.cmp_w_const(9, 10, 65535);
                a.b_cond(ArmCond::Ne, miss);
            }
            a.add_x_offset(3, 2, 9, id * SIZE_FUNC_EXEC_META as u32);
            a.ldr_x(9, 3, FM_OFF_AOT_FN as u32);
            a.cbnz_x(9, miss);
            a.ldr_x(9, 3, FM_OFF_CODE as u32);
            a.cbz_x(9, miss);
        }
        if let Some(c) = c {
            a.ldr_w(5, X_VM, VM_OFF_GLOBAL_OBJ as u32);
            for step in c.path.into_iter().flatten() {
                header_guard(a, 5, step, miss);
                field(a, 5, 5, step.slot, miss);
            }
            target(a, w.id, miss);
        } else {
            // @ref LLP 0007.019#2.2 — X5 is the checked, evaluated constructor.
            // Re-evaluating the path could observe a write by an argument.
            a.add_x_uxtw(11, X_CAGE, 5);
        }
        check(
            a,
            11,
            offset_of!(ClosureCell, instance_shape) as u32,
            w.shape,
            miss,
        );
        a.ldr_w(7, 11, offset_of!(ClosureCell, props) as u32);
        header_guard(a, 7, self.layout.props, miss);
        field(a, 8, 7, self.layout.props.slot, miss);
        a.cbz_w(8, miss);
        if let Some(c) = c {
            let methods = [c.leaves[0].method, c.leaves[1].method, c.join];
            a.mov_w(7, 8);
            header_guard(
                a,
                7,
                Global {
                    overflow: None,
                    shape: c.proto,
                    slot: methods.iter().map(|m| m.slot).max().unwrap(),
                },
                miss,
            );
            for (i, m) in methods.iter().enumerate() {
                if methods[..i].iter().any(|x| x.slot == m.slot) {
                    continue;
                }
                field(a, 5, 7, m.slot, miss);
                target(a, m.id, miss);
            }
        }
        self.forward(a, miss);
        if let Some(c) = c {
            self.calculate(c, a, miss);
        } else {
            // @ref LLP 0007.019#2.2 — three non-integral doubles with no default needed.
            for (i, reg) in ARG.into_iter().enumerate() {
                a.fmov_d_x(4 + i as u32, reg);
                checked_box(a, 4 + i as u32, miss);
            }
        }
        self.publish(a, cost);
    }

    fn forward(&self, a: &mut Arm64Asm<'_>, miss: Label) {
        let w = self.wrapper;
        a.add_x_offset(0, X_VM, 9, offset_of!(VmState, forward_cache) as u32);
        a.ldr_w(9, 0, offset_of!(ForwardCache, valid) as u32);
        a.cbz_w(9, miss);
        check(
            a,
            0,
            offset_of!(ForwardCache, module) as u32,
            self.module,
            miss,
        );
        a.ldr_w(1, X_VM, VM_OFF_PROTO_EPOCH as u32);
        for (reg, offset) in [
            (0, offset_of!(ForwardCache, epoch)),
            (X_VM, offset_of!(VmState, args_cache_epoch)),
        ] {
            a.ldr_w(9, reg, offset as u32);
            a.cmp_w(9, 1);
            a.b_cond(ArmCond::Ne, miss);
        }
        a.ldr_w(9, X_VM, offset_of!(VmState, args_shapes) as u32 + 12);
        a.cbz_w(9, miss);
        // Collections can change which entry of the pair fills first.
        // Validate the epoch before following either weak slot.
        const {
            assert!(offset_of!(ForwardEntry, keys) == offset_of!(ForwardEntry, shape) + 4);
        }
        let matched = a.buf.new_label();
        a.mov_imm64(10, u64::from(w.shape) | (u64::from(w.keys) << 32));
        for (i, way) in [w.way, w.way ^ 1].into_iter().enumerate() {
            a.add_x_imm(
                2,
                0,
                (offset_of!(ForwardCache, entries) + way * size_of::<ForwardEntry>()) as u32,
            );
            a.ldr_x(9, 2, offset_of!(ForwardEntry, shape) as u32);
            a.cmp_x(9, 10);
            if i == 0 {
                a.b_cond(ArmCond::Eq, matched)
            } else {
                a.b_cond(ArmCond::Ne, miss)
            }
        }
        a.buf.bind(matched);
        a.mov_x(0, 2);
        for (off, expected) in [
            (offset_of!(ForwardEntry, target), w.target),
            (offset_of!(ForwardEntry, final_shape), self.shape),
        ] {
            check(a, 0, off as u32, expected, miss);
        }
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
            a.ldr_w(9, 0, slot as u32);
            a.add_x(9, X_CAGE, 9);
            a.ldr_w(10, 9, 0);
            a.ldr_w(11, 0, value as u32);
            a.cmp_w(10, 11);
            a.b_cond(ArmCond::Ne, miss);
        }
        a.add_x(11, X_CAGE, 11);
        a.ldr_w(9, 11, offset_of!(ClosureCell, proto) as u32);
        a.ldr_w(10, X_VM, VM_OFF_FUNCTION_PROTO as u32);
        a.cmp_w(9, 10);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(9, 11, offset_of!(ClosureCell, props) as u32);
        a.cbnz_w(9, miss);
    }

    fn calculate(&self, c: Composite, a: &mut Arm64Asm<'_>, miss: Label) {
        fn op(a: &mut Arm64Asm<'_>, m: Method, d: u32, x: u32, y: u32) {
            match m.op {
                Operation::Mul => a.fmul_d(d, x, y),
                Operation::Add => a.fadd_d(d, x, y),
                Operation::Sub => a.fsub_d(d, x, y),
            }
        }
        a.mov_imm64(1, VAL_FIRST_TAG_BITS);
        for (i, leaf) in c.leaves.iter().enumerate() {
            let src = ARG[usize::from(leaf.scalar)];
            let dest = i as u32;
            a.cmp_x(src, 1);
            a.b_cond(ArmCond::Cs, miss);
            a.fmov_d_x(dest, src);
            if leaf.complement {
                a.mov_imm64(9, 1f64.to_bits());
                a.fmov_d_x(2, 9);
                a.fsub_d(dest, 2, dest);
            }
            let record = ARG[usize::from(leaf.record)];
            a.cmp_pointer_tag(record, 9, VAL_PTAG_OBJECT);
            a.b_cond(ArmCond::Ne, miss);
            a.mov_w(2 + dest, record);
            header_guard(
                a,
                2 + dest,
                Global {
                    overflow: None,
                    shape: self.shape,
                    slot: 2,
                },
                miss,
            );
        }
        for slot in 0..3 {
            for i in 0..2 {
                let number = a.buf.new_label();
                let smi = a.buf.new_label();
                a.ldr_w(9, 2 + i, OBJ_OFF_SLOTS as u32 + slot * 4);
                a.and_w_low_three(10, 9);
                a.cmp_w_imm(10, SV_TAG_SMI);
                a.b_cond(ArmCond::Eq, smi);
                a.cmp_w_imm(10, SV_TAG_BOXED_DOUBLE);
                a.b_cond(ArmCond::Ne, miss);
                a.sub_x_imm(9, 9, SV_TAG_BOXED_DOUBLE);
                a.add_x(9, X_CAGE, 9);
                a.ldr_d(2 + i, 9, 8);
                a.b(number);
                a.buf.bind(smi);
                a.asr_w_imm(9, 9, 3);
                a.scvtf_d_w(2 + i, 9);
                a.buf.bind(number);
                op(a, c.leaves[i as usize].method, 2 + i, 2 + i, i);
            }
            let d = 4 + slot;
            op(a, c.join, d, 2, 3);
            checked_box(a, d, miss);
        }
    }
    // Every guard has passed. Publish only the final 12-slot object
    // and three doubles, after reserving space for all guest allocations.
    fn publish(&self, a: &mut Arm64Asm<'_>, cost: u32) {
        a.add_x(1, X_CAGE, 16);
        a.mov_imm64(
            2,
            (u64::from(self.shape) << 32) | (12 << 16) | CELL_OBJECT as u64,
        );
        a.mov_imm64(3, 0);
        a.add_x_lsl(3, 3, 8, 32);
        a.stp_x(2, 3, 1, 0);
        a.mov_imm64(
            2,
            (u64::from(SV_EMPTY_BITS) << 32) | u64::from(SV_EMPTY_BITS),
        );
        for offset in [16, 32, 48] {
            a.stp_x(2, 2, 1, offset);
        }
        a.mov_imm64(2, CELL_BOXED_DOUBLE as u64);
        for i in 0..3 {
            let offset = 64 + 16 * i;
            a.str_x(2, 1, offset);
            a.str_d(4 + i, 1, offset + 8);
            a.add_x_imm(3, 16, offset + SV_TAG_BOXED_DOUBLE);
            a.str_w(3, 1, OBJ_OFF_SLOTS as u32 + 4 * i);
        }
        a.add_x_imm(3, 16, 112);
        a.str_w(3, X_VM, VM_OFF_NURSERY_PTR as u32);
        a.sub_w_imm(15, 15, cost);
        a.str_w(15, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.mov_imm64(0, VAL_PTAG_OBJECT);
        a.orr_x(0, 0, 16);
    }
}

#[cfg(test)]
thread_local! {
    static TRIPLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
#[test]
fn guarded_composition_preserves_calls_and_pauses() {
    use super::super::packed::tests::run;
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
            // Integer results, signed zero, non-finite fields and
            // same-object arguments must retain their numeric semantics.
            if(update(a,a,0.5)!==0 || update(a,a,-0)!==17) throw 12;
            if(!Number.isNaN(update(a,b,NaN))) throw 13;
            var invocations=0;
            set.apply=function(rec,xs){ ++invocations; Function.prototype.apply.call(set,rec,xs) };
            update(a,b,0.31);
            if(invocations!==4) throw 11;
            delete set.apply;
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
            print(hits);
        "#;
    let features = [
        "ARM_CALL",
        "ARM_ENTRY",
        "COMPOSITE",
        "INIT_FORWARD",
        "RECORD_FACTORY",
        "RECORD_UPDATES",
        "FORWARD_CACHE",
    ];

    EMITTED.set(false);
    for step in [1, 2, 3, 7, 9, 12, 13, 19, 23, 101, u64::MAX] {
        assert_eq!(
            run(src, step, true),
            run(src, step, false),
            "fuel step {step}"
        );
    }
    if std::env::var_os("IBEX_GC_STRESS").is_none()
        && features
            .iter()
            .all(|feature| std::env::var_os(format!("IBEX_JIT_NO_{feature}")).is_none())
    {
        assert!(EMITTED.get());
    }
}

#[cfg(test)]
#[test]
fn guarded_composition_with_a_single_saved_constructor() {
    use super::super::packed::tests::run;
    let src = r#"
        function Record() { this.set.apply(this, arguments) }
        function initialize(x,y,z){ this.x=x;this.y=y;this.z=z; }
        Record.prototype.set=initialize;
        var saved=Record, calls=0;
        function make(x,y,z){ return new Record(x,y,z); }
        function delta(a,b) { return new Record(a.x-b.x,a.y-b.y,a.z-b.z); }
        var a=new Record(4,6,9), b=new Record(1.1,2.1,3.1);
        for(let i=0;i<32;++i) new Record(0.1,0.2,0.3);
        for(let i=0;i<64;++i) {
            let r=delta(a,b);
            if(r.x!==4-1.1||r.y!==6-2.1||r.z!==9-3.1||!(r instanceof Record))throw 1;
            let s=make(0.1,0.2,0.3);
            r.x=7;
            if(s.x!==0.1||s.y!==0.2||s.z!==0.3) throw 2;
        }
        let other=make(-0,NaN,Infinity);
        if(1/other.x!==-Infinity||!Number.isNaN(other.y)||other.z!==Infinity) throw 3;
        initialize.apply=function(o,args){++calls;Function.prototype.apply.call(initialize,o,args)};
        delta(a,b);make(0.1,0.2,0.3);
        if(calls!==2)throw 4;
        delete initialize.apply;
        Record.prototype.set=function(){++calls;throw 5;};
        try{delta(a,b);throw 6;}catch(e){if(e!==5||calls!==3)throw 7;}
        Record.prototype.set=initialize;
        let t=delta(a,{get x(){Record=function(){++calls};return 1.1},y:2.1,z:3.1});
        if(!(t instanceof saved)||calls!==3)throw 8;
        delta(a,b);
        if(calls!==4)throw 9;
        print(calls);
    "#;
    TRIPLE.set(false);
    for step in [1, 2, 3, 7, 9, 23, 101, u64::MAX] {
        assert_eq!(
            run(src, step, true),
            run(src, step, false),
            "fuel step {step}"
        );
    }
    if std::env::var_os("IBEX_GC_STRESS").is_none()
        && [
            "ARM_CALL",
            "ARM_ENTRY",
            "COMPOSITE",
            "ARM_TRIPLE",
            "INIT_FORWARD",
            "FORWARD_CACHE",
        ]
        .iter()
        .all(|feature| std::env::var_os(format!("IBEX_JIT_NO_{feature}")).is_none())
    {
        assert!(TRIPLE.get());
    }
}
