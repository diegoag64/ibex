//! @ref LLP 0032.003#2.1 — inline verified field readers at polymorphic method sites.
use super::*;
use crate::snapshot::{IcHint, classify_live_pic};
use ibex_bc::decode::{DecodedOp, decode_all, distinct_inline_caches};
use ibex_vm::{Vm, abi::FuncExecMeta as Method};

fn enabled() -> bool {
    std::env::var_os("IBEX_JIT_NO_ARM_READERS").is_none()
}

// Local plan for an object-valued field. No additional VM method tag.
const OBJECT_FIELD: u8 = 0;

// @ref LLP 0032.003#2.1 — wait once when a short loop has only sampled
// part of its method calls. Do not change the decision to compile it.
pub(crate) fn partly_sampled_loop(
    vm: &Vm,
    module: u32,
    id: u32,
    ops: &[ibex_bc::decode::DecodedInst],
) -> bool {
    use DecodedOp::*;
    if ops.len() > 48
        || !ops
            .iter()
            .any(|d| d.op.jump_target().is_some_and(|p| p < d.pc))
    {
        return false;
    }
    if crate::arch::aarch64::forward::transfer::sample_visitors(ops) {
        return true;
    }
    let Some(pics) = vm.modules[module as usize].ics_storage.get(id as usize) else {
        return false;
    };
    let mut total = 0;
    let mut sampled = 0;
    for inst in ops {
        if let CallProp0 { ic, .. } | CallProp1 { ic, .. } = inst.op
            && let Some(pic) = pics.get(ic as usize)
        {
            total += 1;
            sampled += usize::from(pic.entries[0].shape_id != 0);
        }
    }
    total >= 4 && sampled > 0 && sampled < total && stack_methods() && enabled()
}

fn stack_methods() -> bool {
    std::env::var_os("IBEX_JIT_NO_ARM_STACK_METHODS").is_none()
}

// Readers publish their value and tests return true on success.
// Ignore, reset and set return undefined in repeated-method callers.
#[derive(Clone, Copy, Debug)]
enum Action {
    Return,
    Ignore,
    Stack {
        method: composition::Global,
        push: bool,
    },
    Reset,
    Set {
        shape: u32,
        slot: u16,
    },
    Test {
        shape: u32,
        key: u16,
        flag: u16,
    },
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Read {
    result: ValId,
    regs: u16,
    epoch: u32,
    shape: u32,
    field: u16,
    kind: u8,
    global: Option<composition::Global>,
    owner: u32,
    value: u16,
    arms: [u16; 2],
    action: Action,
}

pub(crate) fn updates(code: &[u8], ops: &[ibex_bc::decode::DecodedInst]) -> bool {
    crate::build_inline_helpers::repeated_methods(ops) && distinct_inline_caches(code, ops)
}

// Allow a second receiver shape to appear before committing the caller.
// This controls admission only. Every emitted read checks the live receiver.
pub(crate) fn candidate(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[u8],
    ops: &[ibex_bc::decode::DecodedInst],
) -> bool {
    use DecodedOp::*;
    if !(4..=48).contains(&ops.len()) {
        return false;
    }
    let repeated = ops
        .iter()
        .any(|d| d.op.jump_target().is_some_and(|p| p < d.pc));
    if !repeated
        && !ops
            .windows(2)
            .any(|p| matches!((p[0].op, p[1].op), (CallProp0 { obj: x, .. }, CallProp0 { obj: y, .. }) if x == y))
    {
        return false;
    }
    let m = &vm.modules[module as usize];
    let Some(pics) = m.ics_storage.get(id as usize) else {
        return false;
    };
    let mut count = 0;
    for op in ops {
        let CallProp0 { ic, .. } = op.op else {
            continue;
        };
        let Some(p) = pics.get(ic as usize) else {
            return false;
        };
        if p.entries.iter().any(|&entry| {
            if entry.shape_id == 0 {
                return false;
            }
            let mut one = ibex_vm::abi::Pic4::default();
            one.entries[0] = entry;
            let Some(IcHint::ProtoJsMethod { fn_id, .. }) = classify_live_pic(
                vm,
                &one,
                vm.shapes.proto_epoch & 0x00ff_ffff,
                vm.shapes.proto_mutation_epoch,
            ) else {
                return false;
            };
            m.funcs.get(fn_id as usize).is_some_and(|f| {
                matches!(
                    f.pad0,
                    Method::ARRAY_READ | Method::FIELD_CHOICE | Method::FIELD_EQ | Method::FIELD_NE
                )
            })
        }) {
            count += 1;
        }
    }
    count >= if repeated { 3 } else { 2 } && distinct_inline_caches(code, ops) && enabled()
}

// Keep only bytecode-derived calls with distinct caches. HIR can also
// contain calls originating from already inlined children.
pub(crate) fn plans(vm: &Vm, module: u32, h: &HirFunction) -> Vec<Read> {
    let m = &vm.modules[module as usize];
    if module != vm.state.cur_module_id || !enabled() {
        return vec![];
    }
    let view = m.view();
    let Some(code) = view
        .function_meta(h.fn_id)
        .and_then(|f| view.function_code(&f))
    else {
        return vec![];
    };
    if !h
        .insts
        .iter()
        .any(|i| !i.dead && matches!(&i.op, HirOp::CallProp { args, .. } if args.is_empty()))
    {
        return vec![];
    }
    let Ok(ops) = decode_all(code) else {
        return vec![];
    };
    if !distinct_inline_caches(code, &ops) {
        return vec![];
    }
    let updates = h.repeated_methods && std::env::var_os("IBEX_JIT_NO_ARM_SETTER").is_none();
    let in_loop = ops
        .iter()
        .any(|d| d.op.jump_target().is_some_and(|p| p < d.pc));
    let tests = in_loop && std::env::var_os("IBEX_JIT_NO_READER_TEST").is_none();
    let stack = in_loop && stack_methods();
    let mut out = vec![];
    for i in h.insts.iter().filter(|i| !i.dead) {
        let HirOp::CallProp {
            ic,
            atom,
            bc_pc,
            ref args,
            deopt,
            ..
        } = i.op
        else {
            continue;
        };
        let unary = (updates || tests || stack) && args.len() == 1;
        if (!args.is_empty() && !unary) || bc_pc != h.deopts[deopt as usize].bc_pc {
            continue;
        }
        if !ops.iter().any(|d| {
            d.pc == bc_pc as usize
                && match d.op {
                    DecodedOp::CallProp0 {
                        atom: name,
                        ic: index,
                        ..
                    } => !unary && name == atom && index == ic,
                    DecodedOp::CallProp1 {
                        atom: name,
                        ic: index,
                        ..
                    } => unary && name == atom && index == ic,
                    _ => false,
                }
        }) {
            continue;
        }
        let Some(pic) = m
            .ics_storage
            .get(h.fn_id as usize)
            .and_then(|p| p.get(usize::from(ic)))
        else {
            continue;
        };
        for &e in &pic.entries {
            if e.shape_id == 0 {
                continue;
            }
            let mut one = ibex_vm::abi::Pic4::default();
            one.entries[0] = e;
            let Some(IcHint::ProtoJsMethod {
                recv_shape_id,
                fn_id,
                proto_mutation_epoch,
                ..
            }) = classify_live_pic(
                vm,
                &one,
                vm.shapes.proto_epoch & 0x00ff_ffff,
                vm.shapes.proto_mutation_epoch,
            )
            else {
                continue;
            };
            let plan = |id| Read::plan(vm, module, id, recv_shape_id, proto_mutation_epoch, i.val);
            let mut selected = (!unary).then(|| plan(fn_id)).flatten();
            if selected.is_none() && updates {
                selected = Read::update(vm, module, fn_id, recv_shape_id, i.val, unary);
            }
            if selected.is_none() && tests && unary {
                selected = Read::test(vm, module, fn_id, recv_shape_id, i.val);
            }
            if selected.is_none() && stack {
                selected = Read::stack(vm, module, fn_id, recv_shape_id, i.val, unary);
            }
            if let Some(p) = selected {
                if out.len() == 16 {
                    return out;
                }
                out.push(p);
            }
        }
    }
    out
}

impl Arm64Emitter<'_> {
    pub(super) fn reader(&mut self, inst: &crate::hir::HirInst) -> Option<Label> {
        let HirOp::CallProp { obj, ref args, .. } = inst.op else {
            return None;
        };
        let plans = &self.lir.readers;
        let mut cases = plans.iter().filter(|p| p.result == inst.val);
        let first = *cases.next()?;
        #[cfg(test)]
        EMITTED.set(true);
        let slow = self.buf.new_label();
        let done = self.buf.new_label();
        // Reserve for the largest case before testing receiver shapes.
        // X8 holds a copy of the argument. A case may consume this
        // scratch register after matching the receiver shape.
        let nested = plans.iter().any(|p| {
            p.result == inst.val && matches!(p.action, Action::Set { .. } | Action::Test { .. })
        });
        if nested && !self.use_jscvt {
            return None;
        }
        if nested
            || plans.iter().any(|p| {
                p.result == inst.val && matches!(p.action, Action::Stack { push: true, .. })
            })
        {
            self.load_gp(8, args[0]);
        }
        self.load_gp(6, obj);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cmp_pointer_tag(6, 0, VAL_PTAG_OBJECT);
        a.b_cond(ArmCond::Ne, slow);
        a.cbz_w(6, slow);
        a.add_x_uxtw(0, X_CAGE, 6);
        a.ldr_w(2, X_VM, VM_OFF_PROTO_MUTATION_EPOCH as u32);
        a.cmp_w_const(2, 3, first.epoch);
        a.b_cond(ArmCond::Ne, slow);
        for depth in [VM_OFF_AOT_DEPTH, VM_OFF_JIT_DEPTH] {
            a.ldr_w(2, X_VM, depth as u32);
            a.cmp_w_imm(2, C_AOT_MAX_DEPTH - u32::from(nested));
            a.b_cond(ArmCond::Cs, slow);
        }
        let regs = cases.clone().map(|p| p.regs).fold(first.regs, u16::max);
        check_child_space(&mut a, regs, slow);
        if nested {
            a.add_x_imm(2, X_FP, 2 * SIZE_CALL_FRAME as u32);
            a.ldr_x(3, X_VM, VM_OFF_FRAMES_END as u32);
            a.cmp_x(2, 3);
            a.b_cond(ArmCond::Cs, slow);
        }
        let fuel = 15;
        a.ldr_w(fuel, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.cmp_w_imm(fuel, 1 + u32::from(nested));
        a.b_cond(ArmCond::Ls, slow);
        let success = a.buf.new_label();
        let mut cases = std::iter::once(&first).chain(cases).peekable();
        while let Some(p) = cases.next() {
            if cases.peek().is_some() {
                let next = a.buf.new_label();
                a.ldr_w(2, 0, 4);
                a.cmp_w_const(2, 3, p.shape);
                a.b_cond(ArmCond::Ne, next);
                p.emit(&mut a, fuel, slow);
                a.b(success);
                a.buf.bind(next);
            } else {
                p.emit(&mut a, fuel, slow);
            }
        }
        a.buf.bind(success);
        self.store_gp(inst.val, X_SCR2);
        Arm64Asm::new(&mut self.buf).b(done);
        self.buf.bind(slow);
        Some(done)
    }
}

// @ref LLP 0007.019#2.2 — the VM verified the exact body, arity and
// cache ordering. Resolve fields separately for each receiver shape.
impl Read {
    // @ref LLP 0032.003#2.1 — accept only a complete verified body.
    // No outgoing call can escape the selector or observe a partial write.
    fn update(
        vm: &Vm,
        module: u32,
        id: u32,
        shape: u32,
        result: ValId,
        setter: bool,
    ) -> Option<Self> {
        use DecodedOp as Op;
        let m = &vm.modules[module as usize];
        let v = m.view();
        let meta = v.function_meta(id)?;
        let f = m.funcs.get(id as usize)?;
        if f.code.is_null()
            || f.aot_fn.is_some()
            || f.num_params != u16::from(setter)
            || f.flags != 0
            || f.num_regs > 255
            || f.num_upvalues != 0
            || meta.exc_count != 0
            || meta.code_len > 24
        {
            return None;
        }
        let code = v.function_code(&meta)?;
        let ops = decode_all(code).ok()?;
        if !distinct_inline_caches(code, &ops) || ops.last()?.op != Op::RetUndef {
            return None;
        }
        let epoch = vm.shapes.proto_mutation_epoch;
        let mut out = Self {
            result,
            regs: f.num_regs,
            epoch,
            shape,
            field: 0,
            kind: OBJECT_FIELD,
            global: None,
            owner: 0,
            value: 0,
            arms: [0; 2],
            action: Action::Ignore,
        };
        if setter && ops.len() == 1 {
            return Some(out);
        }
        let [load, read, tail @ .., put, _] = ops.as_slice() else {
            return None;
        };
        let Op::LoadThis(this) = load.op else {
            return None;
        };
        let Op::PutById {
            obj,
            val,
            atom,
            ic: store,
        } = put.op
        else {
            return None;
        };
        let caches = m.ics_storage.get(id as usize)?;
        let key = |atom: u16| {
            m.mod_str_atoms
                .get(atom as usize)
                .copied()
                .filter(|&k| k != u32::MAX)
        };
        let field = |sh, atom| {
            let p = vm.shapes.lookup(sh, key(atom)?)?;
            (p.slot < 512 && p.attrs & ibex_vm::shape::PROP_ACCESSOR == 0).then_some(p.slot as u16)
        };
        let cached = |ic: u8, atom| {
            let e = caches.get(ic as usize)?.entries.first()?;
            let sh = e.shape_id;
            if sh == 0
                || !vm.shapes.is_valid_id(sh)
                || vm.shapes.is_dict(sh)
                || e.kind_epoch & 255 != C_PIC_OWN_INLINE
            {
                return None;
            }
            let slot = field(sh, atom)?;
            (u32::from(slot) == e.slot).then_some((sh, slot))
        };
        let writable = |sh| {
            vm.shapes.all_own_props_writable(sh)
                && !vm.shapes.is_immutable_proto(sh)
                && !vm.shapes.is_frozen(sh)
                && !vm.shapes.is_proto(sh)
        };
        if setter {
            let Op::CallProp0 {
                obj: receiver,
                dst,
                ic,
                ..
            } = read.op
            else {
                return None;
            };
            if !tail.is_empty()
                || this == 0
                || dst == 0
                || this != receiver
                || dst != obj
                || val != 0
            {
                return None;
            }
            let (target, slot) = cached(store, atom)?;
            if !writable(target) {
                return None;
            }
            let mut selector = Self::selector(vm, module, id, ic, shape, result)?;
            selector.regs = selector.regs.checked_add(f.num_regs)?;
            selector.action = Action::Set {
                shape: target,
                slot,
            };
            return Some(selector);
        }
        if obj != this || val == obj || !writable(shape) {
            return None;
        }
        out.field = field(shape, atom)?;
        out.action = Action::Reset;
        if tail.is_empty() && read.op == Op::LoadFalse(val) {
            return Some(out);
        }
        let Op::GetGlobalById {
            dst: g,
            atom: global,
            ..
        } = read.op
        else {
            return None;
        };
        let [get] = tail else {
            return None;
        };
        let Op::GetById {
            obj: owner,
            dst,
            atom: member,
            ic,
        } = get.op
        else {
            return None;
        };
        if g == this || owner != g || dst != val {
            return None;
        }
        out.global = Some(composition::Global::sample(vm, vm.state.global_obj, key(global)?)?.0);
        (out.owner, out.value) = cached(ic, member)?;
        Some(out)
    }

    // @ref LLP 0032.003#2.1 — only the two true exits need a
    // summary. Failing either guard replays the original method.
    fn test(vm: &Vm, module: u32, id: u32, shape: u32, result: ValId) -> Option<Self> {
        use DecodedOp::*;
        let m = &vm.modules[module as usize];
        let f = m.funcs.get(id as usize)?;
        if f.aot_fn.is_some() || f.flags != 0 || f.num_params != 1 || f.num_upvalues != 0 {
            return None;
        }
        let (regs, body) = crate::arch::leaf::verified_leaf(vm, module, id)?;
        let view = m.view();
        if !distinct_inline_caches(view.function_code(&view.function_meta(id)?)?, &body) {
            return None;
        }
        let [load, select, key, equal, skip, flag, branch, ..] = body.as_slice() else {
            return None;
        };
        let LoadThis(this) = load.op else {
            return None;
        };
        let CallProp0 {
            obj,
            dst: record,
            ic,
            ..
        } = select.op
        else {
            return None;
        };
        let GetById {
            obj: a,
            dst: mark,
            ic: first,
            ..
        } = key.op
        else {
            return None;
        };
        let Eq {
            dst: value,
            a: x,
            b: 0,
        } = equal.op
        else {
            return None;
        };
        let GetById {
            obj: b,
            dst: out,
            ic: second,
            ..
        } = flag.op
        else {
            return None;
        };
        // Threading may bypass the second test of the unchanged true value.
        let JTrue {
            cond: first_cond,
            target: first_target,
        } = skip.op
        else {
            return None;
        };
        let JTrue { cond, target } = branch.op else {
            return None;
        };
        if this == 0
            || obj != this
            || record == 0
            || a != record
            || mark == 0
            || mark == record
            || x != mark
            || value == record
            || b != record
            || out != value
            || cond != value
            || first_cond != value
            || (first_target != branch.pc && first_target != target)
            || target <= branch.pc
            || !body.iter().any(|d| d.pc == target && d.op == Ret(value))
        {
            return None;
        }
        let mut reader = Self::selector(vm, module, id, ic, shape, result)?;
        let field = |site| Self::slot(vm, module, id, site);
        let (sh, key) = field(first)?;
        let (other, flag) = field(second)?;
        if sh != other {
            return None;
        }
        reader.regs = reader.regs.checked_add(regs)?;
        reader.action = Action::Test {
            shape: sh,
            key,
            flag,
        };
        Some(reader)
    }

    fn selector(vm: &Vm, module: u32, id: u32, ic: u8, shape: u32, result: ValId) -> Option<Self> {
        let m = &vm.modules[module as usize];
        let epoch = vm.shapes.proto_mutation_epoch;
        let pics = m.ics_storage.get(id as usize)?;
        let mut one = ibex_vm::abi::Pic4::default();
        one.entries[0] = *pics
            .get(ic as usize)?
            .entries
            .iter()
            .find(|e| e.shape_id == shape)?;
        let IcHint::ProtoJsMethod { fn_id, .. } =
            classify_live_pic(vm, &one, vm.shapes.proto_epoch & 0x00ff_ffff, epoch)?
        else {
            return None;
        };
        let reader = Self::plan(vm, module, fn_id, shape, epoch, result)?;
        if !matches!(reader.kind, OBJECT_FIELD | Method::FIELD_CHOICE) {
            return None;
        }

        Some(reader)
    }

    fn slot(vm: &Vm, module: u32, id: u32, ic: u8) -> Option<(u32, u16)> {
        let m = &vm.modules[module as usize];
        let p = m
            .ics_storage
            .get(id as usize)?
            .get(ic as usize)?
            .entries
            .first()?;
        if p.shape_id == 0
            || p.slot >= 512
            || (p.kind_epoch & 255) != crate::abi::C_PIC_OWN_INLINE
            || !vm.shapes.is_valid_id(p.shape_id)
            || vm.shapes.is_dict(p.shape_id)
        {
            return None;
        }
        Some((p.shape_id, p.slot as u16))
    }

    // @ref LLP 0007.019#2.2 — the VM checked the entire wrapper including
    // preservation of the push argument and the destination of pop.
    #[cold]
    fn stack(vm: &Vm, module: u32, id: u32, shape: u32, result: ValId, push: bool) -> Option<Self> {
        let m = vm.modules.get(module as usize)?;
        let f = m.funcs.get(id as usize)?;
        let kind = if push {
            Method::FIELD_PUSH
        } else {
            Method::FORWARD_ARRAY_READ
        };
        if f.pad0 != kind
            || (!push && f.pad1 == 0)
            || f.code.is_null()
            || f.aot_fn.is_some()
            || f.num_params != u16::from(push)
            || f.flags != 0
            || f.num_regs > 255
            || f.num_upvalues != 0
        {
            return None;
        }
        let v = m.view();
        let meta = v.function_meta(id)?;
        let code = v.function_code(&meta)?;
        let ops = decode_all(code).ok()?;
        if meta.exc_count != 0 || !distinct_inline_caches(code, &ops) {
            return None;
        }
        let [_, field, call, _] = ops.as_slice() else {
            return None;
        };
        let DecodedOp::GetById { atom, ic: 0, .. } = field.op else {
            return None;
        };
        let key = *m.mod_str_atoms.get(atom as usize)?;
        if key == u32::MAX {
            return None;
        }
        let p = vm.shapes.lookup(shape, key)?;
        if p.attrs & ibex_vm::shape::PROP_ACCESSOR != 0 || p.slot >= 512 {
            return None;
        }
        let name = match call.op {
            DecodedOp::CallProp1 { atom, ic: 1, .. } if push => atom,
            DecodedOp::CallProp0 { atom, ic: 1, .. } if !push => atom,
            _ => return None,
        };
        let key = *m.mod_str_atoms.get(name as usize)?;
        let (method, _) = composition::Global::sample(vm, vm.state.array_proto, key)?;
        Some(Self {
            result,
            regs: f.num_regs,
            epoch: vm.shapes.proto_mutation_epoch,
            shape,
            field: p.slot as u16,
            kind,
            global: None,
            owner: 0,
            value: 0,
            arms: [0; 2],
            action: Action::Stack { method, push },
        })
    }
    fn plan(vm: &Vm, module: u32, id: u32, shape: u32, epoch: u32, result: ValId) -> Option<Self> {
        let m = &vm.modules[module as usize];
        let v = m.view();
        let meta = v.function_meta(id)?;
        let f = m.funcs.get(id as usize)?;
        if f.code.is_null()
            || f.aot_fn.is_some()
            || f.num_params != 0
            || f.flags != 0
            || f.num_regs > 255
            || f.num_upvalues != 0
            || meta.exc_count != 0
        {
            return None;
        }
        let code = v.function_code(&meta)?;
        let ops = decode_all(code).ok()?;
        if !distinct_inline_caches(code, &ops) {
            return None;
        }
        // A single call site can dispatch to both a conditional reader
        // and a plain field read. Prove the latter from the full bytecode.
        let kind = match f.pad0 {
            Method::ARRAY_READ | Method::FIELD_CHOICE | Method::FIELD_EQ | Method::FIELD_NE => {
                f.pad0
            }
            _ => {
                let [load, field, ret] = ops.as_slice() else {
                    return None;
                };
                let DecodedOp::LoadThis(this) = load.op else {
                    return None;
                };
                let DecodedOp::GetById {
                    dst, obj, ic: 0, ..
                } = field.op
                else {
                    return None;
                };
                if this != obj
                    || ret.op != DecodedOp::Ret(dst)
                    || std::env::var_os("IBEX_JIT_NO_PLAIN_READ").is_some()
                {
                    return None;
                }
                OBJECT_FIELD
            }
        };
        let own = |ic| {
            let atom = ops.iter().find_map(|op| match op.op {
                DecodedOp::GetById { atom, ic: site, .. } if site == ic => Some(atom),
                _ => None,
            })?;
            let key = *m.mod_str_atoms.get(atom as usize)?;
            if key == u32::MAX {
                return None;
            }
            let p = vm.shapes.lookup(shape, key)?;
            (p.attrs & ibex_vm::shape::PROP_ACCESSOR == 0 && p.slot < 512).then_some(p.slot as u16)
        };
        let mut out = Self {
            result,
            regs: f.num_regs,
            epoch,
            shape,
            field: own(0)?,
            kind,
            global: None,
            owner: 0,
            value: 0,
            arms: [0; 2],
            action: Action::Return,
        };
        if !matches!(kind, OBJECT_FIELD | Method::ARRAY_READ) {
            let key = ops.iter().find_map(|op| match op.op {
                DecodedOp::GetGlobalById { atom, ic: 1, .. } => {
                    m.mod_str_atoms.get(atom as usize).copied()
                }
                _ => None,
            })?;
            let (global, _) = composition::Global::sample(vm, vm.state.global_obj, key)?;
            if global.overflow.is_some()
                && std::env::var_os("IBEX_JIT_NO_READER_OVERFLOW").is_some()
            {
                return None;
            }
            out.global = Some(global);
            (out.owner, out.value) = Self::slot(vm, module, id, 2)?;
            if f.pad0 == Method::FIELD_CHOICE {
                out.arms = [own(3)?, own(4)?];
            }
        }
        Some(out)
    }

    // No heap pointers survive compilation. All failures precede the
    // charge and fall through to the original call with its inputs intact.
    fn emit(self, a: &mut Arm64Asm<'_>, fuel: u32, slow: Label) {
        let object = |a: &mut Arm64Asm<'_>, r: u32, sh: u32, ix: u16| {
            a.ldrb_w(2, r, 0);
            a.cmp_w_imm(2, CELL_OBJECT as u32);
            a.b_cond(ArmCond::Ne, slow);
            a.ldr_w(2, r, 4);
            a.cmp_w_const(2, 3, sh);
            a.b_cond(ArmCond::Ne, slow);
            a.ldrh_w(2, r, 2);
            a.cmp_w_imm(2, ix as u32);
            a.b_cond(ArmCond::Ls, slow);
        };
        let field = |ix: u16| OBJ_OFF_SLOTS as u32 + u32::from(ix) * 4;
        let check_obj = |a: &mut Arm64Asm<'_>, r: u32| {
            a.cbz_w(r, slow);
            a.and_w_low_three(2, r);
            a.cmp_w_imm(2, SV_TAG_OBJECT);
            a.b_cond(ArmCond::Ne, slow);
        };
        let writable = |a: &mut Arm64Asm<'_>, r| {
            a.ldr_w(2, r, 0);
            a.mov_imm64(
                3,
                u64::from(
                    C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_CELL_IS_PROTO,
                ),
            );
            a.and_w(2, 2, 3);
            a.cbnz_w(2, slow);
        };
        let member = |a: &mut Arm64Asm<'_>, global: composition::Global| {
            a.ldr_w(1, X_VM, VM_OFF_GLOBAL_OBJ as u32);
            #[cfg(test)]
            if global.overflow.is_some() {
                OVERFLOW.set(true);
            }
            global.load_object(a, 1, slow);
            a.add_x_uxtw(1, X_CAGE, 1);
            object(a, 1, self.owner, self.value);
            a.ldr_w(1, 1, field(self.value));
            a.and_w_low_three(2, 1);
            a.cmp_w_imm(2, SV_TAG_SMI);
            a.b_cond(ArmCond::Ne, slow);
        };
        object(
            a,
            0,
            self.shape,
            self.field.max(self.arms[0]).max(self.arms[1]),
        );
        if let Action::Stack { method, push } = self.action {
            #[cfg(test)]
            STACK.set(STACK.get() | if push { 1 } else { 2 });
            a.ldr_w(4, 0, field(self.field));
            check_obj(a, 4);
            stack_array(a, method, push, slow);
        } else if matches!(self.action, Action::Reset) {
            #[cfg(test)]
            RESET.set(true);
            writable(a, 0);
            if let Some(global) = self.global {
                member(a, global);
            } else {
                a.mov_imm64(1, u64::from(ibex_value::SmallValue::FALSE.0));
            }
            a.str_w(1, 0, field(self.field));
        } else if !matches!(self.action, Action::Ignore) {
            a.ldr_w(4, 0, field(self.field));
            if self.kind == OBJECT_FIELD {
                #[cfg(test)]
                PLAIN.set(true);
                check_obj(a, 4);
                a.mov_imm64(X_SCR2, VAL_PTAG_OBJECT);
                a.orr_x(X_SCR2, X_SCR2, 4);
            } else if self.kind == Method::ARRAY_READ {
                check_obj(a, 4);
                a.add_x_uxtw(4, X_CAGE, 4);
                a.ldrb_w(2, 4, 0);
                a.cmp_w_imm(2, CELL_ARRAY as u32);
                a.b_cond(ArmCond::Ne, slow);
                a.ldr_w(2, 4, 4);
                a.ucvtf_d_w(D_SCR0, 2);
                a.fmov_x_d(X_SCR2, D_SCR0);
            } else {
                member(a, self.global.expect("a field comparison needs a global"));
                a.and_w_low_three(2, 4);
                a.cmp_w_imm(2, SV_TAG_SMI);
                a.b_cond(ArmCond::Ne, slow);
                a.cmp_w(1, 4);
                if self.kind == Method::FIELD_CHOICE {
                    a.ldr_w(1, 0, field(self.arms[0]));
                    a.ldr_w(3, 0, field(self.arms[1]));
                    a.csel_w(1, 1, 3, ArmCond::Eq);
                    check_obj(a, 1);
                    a.mov_imm64(X_SCR2, VAL_PTAG_OBJECT);
                } else {
                    a.cset_w(
                        1,
                        if self.kind == Method::FIELD_EQ {
                            ArmCond::Eq
                        } else {
                            ArmCond::Ne
                        },
                    );
                    a.mov_imm64(X_SCR2, VAL_ETAG_FALSE);
                }
                a.orr_x(X_SCR2, X_SCR2, 1);
            }

            if let Action::Test { shape, key, flag } = self.action {
                #[cfg(test)]
                TESTED.set(true);
                a.add_x_uxtw(4, X_CAGE, X_SCR2);
                object(a, 4, shape, key.max(flag));
                a.ldr_w(1, 4, field(key));
                a.and_w_low_three(2, 1);
                a.cmp_w_imm(2, SV_TAG_SMI);
                a.b_cond(ArmCond::Ne, slow);
                a.asr_w_imm(1, 1, 3);
                a.fmov_d_x(D_SCR0, 8);
                a.fjcvtzs_w_d(8, D_SCR0);
                a.b_cond(ArmCond::Ne, slow);
                let yes = a.buf.new_label();
                a.cmp_w(1, 8);
                a.b_cond(ArmCond::Eq, yes);
                a.ldr_w(1, 4, field(flag));
                a.cmp_w_imm(1, ibex_value::SmallValue::TRUE.0);
                a.b_cond(ArmCond::Ne, slow);
                a.buf.bind(yes);
                a.mov_imm64(X_SCR2, VAL_ETAG_FALSE | 1);
            }
            if let Action::Set { shape, slot } = self.action {
                #[cfg(test)]
                SETTER.set(true);
                a.add_x_uxtw(X_SCR2, X_CAGE, X_SCR2);
                object(a, X_SCR2, shape, slot);
                writable(a, X_SCR2);
                a.mov_x(4, 8);
                Arm64Emitter::store_number(a, field(slot), slow);
            }
        }
        if !matches!(
            self.action,
            Action::Return | Action::Test { .. } | Action::Stack { push: false, .. }
        ) {
            a.mov_imm64(X_SCR2, VAL_ETAG_UNDEFINED);
        }
        a.sub_w_imm(
            fuel,
            fuel,
            1 + u32::from(matches!(
                self.action,
                Action::Set { .. } | Action::Test { .. }
            )),
        );
        a.str_w(fuel, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
    }
}

// @ref LLP 0032.003#2.1 — X4 is the checked field object, X8 the
// argument on push. Preserve X15 (fuel) through the last possible miss.
// X12 and X13 retain the array offset and original flags for conversion.
#[cold]
fn stack_array(a: &mut Arm64Asm<'_>, method: composition::Global, push: bool, slow: Label) {
    const {
        assert!(ibex_heap::ElementsKind::PackedDouble as u32 == 0);
        assert!(ibex_heap::ElementsKind::PackedValues as u32 == 1);
        assert!(SV_TAG_OBJECT == 0);
        assert!(SVA_OFF_LEN == 8 && SVA_OFF_DATA == 16);
    }
    use ibex_vm::builtins::BuiltinId;
    if push {
        a.mov_w(12, 4);
    }
    a.add_x_uxtw(4, X_CAGE, 4);
    a.ldr_w(1, 4, 0);
    // Only a push may transition from packed doubles to packed values.
    if push {
        a.mov_w(13, 1);
    }
    a.mov_imm64(
        2,
        u64::from(
            (if push { 0xfffe00ff } else { 0xffff00ff })
                | C_FLAG_FROZEN
                | C_FLAG_ARRAY_HAS_INDEX_PROPS
                | ibex_heap::FLAG_NON_EXTENSIBLE
                | ibex_heap::FLAG_CELL_IS_PROTO,
        ),
    );
    a.and_w(1, 1, 2);
    a.cmp_w_const(1, 2, u32::from(CELL_ARRAY) | if push { 0 } else { 1 << 16 });
    a.b_cond(ArmCond::Ne, slow);
    a.ldr_w(1, 4, ARR_OFF_PROPS as u32);
    a.cbnz_w(1, slow);
    a.ldr_w(0, X_VM, VM_OFF_ARRAY_PROTO as u32);
    a.ldr_w(1, 4, ARR_OFF_PROTO as u32);
    a.cmp_w(0, 1);
    a.b_cond(ArmCond::Ne, slow);
    method.load_object(a, 0, slow);
    a.add_x_uxtw(0, X_CAGE, 0);
    a.ldrb_w(2, 0, 0);
    a.cmp_w_imm(2, CELL_NATIVE_FN as u32);
    a.b_cond(ArmCond::Ne, slow);
    a.ldr_w(2, 0, 4);
    let bid = if push {
        BuiltinId::ArrayPush
    } else {
        BuiltinId::ArrayPop
    };
    a.cmp_w_imm(2, bid as u32);
    a.b_cond(ArmCond::Ne, slow);
    a.ldr_w(6, 4, 4);
    // @ref LLP 0031.007#charge — keep deferred lookup on large arrays.
    a.cmp_w_imm(6, 1024);
    a.b_cond(ArmCond::Cs, slow);
    a.ldr_w(5, 4, ARR_OFF_STORAGE as u32);
    a.cbz_w(5, slow);
    let done = a.buf.new_label();
    if push {
        a.cmp_pointer_tag(8, 2, VAL_PTAG_OBJECT);
        a.b_cond(ArmCond::Ne, slow);
        a.cbz_w(8, slow);
        a.ldrb_w(2, X_VM, VM_OFF_GC_STRESS as u32);
        a.cbnz_w(2, slow);
        a.ldr_w(2, X_VM, VM_OFF_ARRAY_PUSH_CLEAN_EPOCH as u32);
        a.ldr_w(3, X_VM, VM_OFF_PROTO_EPOCH as u32);
        a.cmp_w(2, 3);
        a.b_cond(ArmCond::Ne, slow);
        // @ref LLP 0032.002#2.4 — an old backing store needs a barrier.
        a.ldr_w(2, X_VM, VM_OFF_NURSERY_START as u32);
        a.ldr_w(3, X_VM, VM_OFF_NURSERY_SIZE as u32);
        let packed = a.buf.new_label();
        a.ldrh_w(7, 4, 2);
        a.cbnz_w(7, packed);
        // Replace a fresh four-slot double store on the first object.
        a.cbnz_w(6, slow);
        a.sub_w(2, 12, 2);
        a.cmp_w(2, 3);
        a.b_cond(ArmCond::Cs, slow);
        a.add_x_uxtw(5, X_CAGE, 5);
        a.ldr_w(2, 5, 4);
        a.cmp_w_imm(2, 4);
        a.b_cond(ArmCond::Ne, slow);
        a.ldr_w(0, X_VM, VM_OFF_NURSERY_PTR as u32);
        a.cbz_w(0, slow);
        a.add_x_imm(1, 0, 32);
        a.ldr_w(2, X_VM, VM_OFF_NURSERY_END as u32);
        a.cmp_x(1, 2);
        a.b_cond(ArmCond::Hi, slow);
        a.add_x_uxtw(5, X_CAGE, 0);
        a.mov_imm64(2, (4 << 32) | u64::from(CELL_SV_ARRAY));
        a.mov_imm64(3, 1);
        a.stp_x(2, 3, 5, 0);
        a.mov_imm64(7, u64::from(SV_EMPTY_BITS));
        a.stp_w(8, 7, 5, 16);
        a.stp_w(7, 7, 5, 24);
        a.str_w(1, X_VM, VM_OFF_NURSERY_PTR as u32);
        a.str_w(0, 4, ARR_OFF_STORAGE as u32);
        a.movk_x(13, 1, 16);
        a.stp_w(13, 3, 4, 0);
        a.b(done);
        a.buf.bind(packed);
        a.sub_w(2, 5, 2);
        a.cmp_w(2, 3);
        a.b_cond(ArmCond::Cs, slow);
    }
    a.add_x_uxtw(5, X_CAGE, 5);
    a.ldr_w(2, 5, SVA_OFF_LEN as u32);
    a.cmp_w(2, 6);
    a.b_cond(ArmCond::Ne, slow);
    if push {
        a.ldr_w(2, 5, 4);
        a.cmp_w(6, 2);
        a.b_cond(ArmCond::Cs, slow);
        a.add_x_lsl(7, 5, 6, 2);
        a.str_w(8, 7, SVA_OFF_DATA as u32);
        a.add_x_imm(6, 6, 1);
    } else {
        a.cbz_w(6, slow);
        a.sub_w_imm(6, 6, 1);
        a.add_x_lsl(7, 5, 6, 2);
        a.ldr_w(X_SCR2, 7, SVA_OFF_DATA as u32);
        a.cbz_w(X_SCR2, slow);
        a.and_w_low_three(2, X_SCR2);
        a.cbnz_w(2, slow);
        a.movk_x(X_SCR2, (VAL_PTAG_OBJECT >> 48) as u16, 48);
        a.mov_imm64(2, u64::from(SV_EMPTY_BITS));
        a.str_w(2, 7, SVA_OFF_DATA as u32);
    }
    a.str_w(6, 5, SVA_OFF_LEN as u32);
    a.str_w(6, 4, 4);
    a.buf.bind(done);
}

#[cfg(test)]
thread_local! {
    pub(super) static SAVED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static STACK: std::cell::Cell<u8> = const {std::cell::Cell::new(0)};
    static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static SETTER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static RESET: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PLAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static OVERFLOW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn guarded_readers_preserve_mutation_fallback_and_fuel() {
    use super::super::packed::tests::run;
    let src = r#"
        var Config = {on: 1}, effects=0;
        function Node(v, tag) {
            if(tag) this.pad=true;
            this.left={v:v}; this.right={v:-v};
            this.key=1; this.queue=[v, v];
        }
        Node.prototype.first=function(){return this.key==Config.on ? this.left : this.right};
        Node.prototype.second=function(){return this.key==Config.on ? this.right : this.left};
        Node.prototype.size=function(){return this.queue.length};
        Node.prototype.enabled=function(){return this.key==Config.on};
        function pair(n) {
            var a=n.first(), b=n.second();
            return a.v*2+b.v;
        }
        function loop(n) {
            var s=0;
            for(var i=0; i<n.size(); i++){
                var a=n.first(), b=n.second();
                if (n.enabled()) s+=a.v+b.v;
                s+=a.v;
            }
            return s;
        }
        var a=new Node(4,false), b=new Node(6,true), sum=0;
        for(var i=0;i<32;i++) {
            var n=i%2 ? a : b;
            sum+=pair(n)+loop(n);
        }
        Config.on=0;
        sum+=pair(a)+loop(b);
        Config={on:1};
        b.queue=[1];
        sum+=loop(b);
        b.key="1";
        sum+=pair(b);
        a.right={v:2};
        sum+=pair(a);
        Object.defineProperty(a, "left", {get:function(){ effects++;return {v:3} }});
        sum+=loop(a)+pair(a);
        Node.prototype.first=function(){effects++;return this.right};
        sum+=loop(a)+pair(b);
        Object.defineProperty(Config, "on", {get:function(){effects++;return 1}});
        sum+=loop(a);
        print(sum, effects);
    "#;
    EMITTED.set(false);
    for step in [2, 7, 19, 53, u64::MAX] {
        assert_eq!(run(src, step, true), run(src, step, false), "step {step}");
    }
    if enabled()
        && std::env::var_os("IBEX_JIT_NO_ARM_CALL").is_none()
        && std::env::var_os("IBEX_GC_STRESS").is_none()
        && std::env::var_os("IBEX_JIT_NO_FIELD_CHOICE").is_none()
    {
        assert!(EMITTED.get());
    }
    // Move the same binding beyond the global object's inline storage.
    let bundled = src.replace(
        "var Config = {on: 1}, effects=0;",
        r#"var effects=0;
           for (var k=0; k<32; ++k) globalThis["pad"+k]=k;
           globalThis.Config={on:1};"#,
    );
    OVERFLOW.set(false);
    for step in [7, u64::MAX] {
        assert_eq!(
            run(&bundled, step, true),
            run(&bundled, step, false),
            "step {step}"
        );
    }
    if enabled()
        && std::env::var_os("IBEX_JIT_NO_ARM_CALL").is_none()
        && std::env::var_os("IBEX_GC_STRESS").is_none()
        && std::env::var_os("IBEX_JIT_NO_FIELD_CHOICE").is_none()
        && std::env::var_os("IBEX_JIT_NO_READER_OVERFLOW").is_none()
    {
        assert!(OVERFLOW.get());
    }
}

#[test]
fn guarded_readers_preserve_saved_calls_and_plain_fields() {
    use super::super::packed::tests::run;
    let src = r#"
        var Config = { on:1 }, hits=0, sum=0;
        function Node(v) {
            this.left={rank:v}; this.right={rank:4};
            this.key=1; this.queue=[0,1];
        }
        Node.prototype.first=function(){return this.left};
        Node.prototype.second=function(){return this.key==Config.on ? this.right : this.left};
        Node.prototype.size=function(){return this.queue.length};
        Node.prototype.active=function(){return this.key==Config.on};
        var picker={
            less:function(x,y){return x.rank<y.rank},
            pick:function(x,y){return this.less(x,y) ? x : y}
        };
        function loop(n,p) {
            var s=0;
            for(var i=0;i<n.size();i++) {
                var best=p.pick(n.first(),n.second());
                if(n.active()) s+=best.rank;
            }
            return s;
        }
        function Other(v) {
            this.pad=true; this.left={rank:v}; this.right={rank:4};
            this.key=1; this.queue=[0,1];
        }
        Other.prototype.first=Node.prototype.second;
        Other.prototype.second=Node.prototype.second;
        Other.prototype.active=Node.prototype.active;
        Other.prototype.size=Node.prototype.size;
        var a=new Other(3), b=new Node(5);
        for(var i=0;i<80;i++) sum+=loop(i%2?a:b,picker);
        b.left.rank="6";
        sum+=loop(b,picker);
        picker.less=function(x,y){hits++;return x.rank>y.rank};
        sum+=loop(a,picker);
        Object.defineProperty(b,"left",{get:function(){
            hits++; picker.pick=function(x,y){hits++;return y}; return {rank:9}
        }});
        sum+=loop(b,picker);
        Node.prototype.first=function(){hits++;return this.right};
        sum+=loop(a,picker);
        print(sum,hits);
    "#;
    PLAIN.set(false);
    SAVED.set(false);
    for step in [7, u64::MAX] {
        assert_eq!(run(src, step, true), run(src, step, false), "step {step}");
    }
    if enabled()
        && [
            "IBEX_JIT_NO_ARM_CALL",
            "IBEX_GC_STRESS",
            "IBEX_JIT_NO_FIELD_CHOICE",
            "IBEX_JIT_NO_READER_CALL",
            "IBEX_JIT_NO_PLAIN_READ",
        ]
        .iter()
        .all(|k| std::env::var_os(k).is_none())
    {
        assert!(PLAIN.get());
        assert!(SAVED.get());
    }
}

#[test]
fn guarded_readers_check_writes_before_committing_or_replaying() {
    use super::super::packed::tests::run;
    let src = r#"
        var config={active:1}, effects=0;
        function Job() {
            this.mode=1; this.left={value:0}; this.right={value:1};
        }
        Job.prototype.begin=function(n){effects++;this.mode=n%2};
        Job.prototype.ready=function(){return this.mode!=config.active};
        Job.prototype.set=function(n){this.target().value=n};
        Job.prototype.target=function(){return this.mode==config.active?this.left:this.right};
        Job.prototype.reset=function(){this.mode=config.active};
        Job.prototype.run=function(n){
            this.begin(n);
            if(this.ready()) effects++;
            this.set(n);
            var out=this.target();
            this.reset();
            return out.value;
        };
        var job=new Job(), sum=0;
        for(var i=0;i<60;i++) sum+=job.run(i);
        print(sum,job.left.value,job.right.value,effects,job.mode);
        print(1/job.run(-0),job.run(2.5),job.run(268435456));
        config.active=2;
        print(job.run(2),job.mode,effects);
        Object.defineProperty(job.right,"value",{get(){return 17},set(n){effects+=n}});
        print(job.run(4),effects);
        Job.prototype.target=function(){effects++;return this.left};
        print(job.run(6),effects);
        Object.freeze(job.left);
        try { print(job.run(7),effects) } catch(e) {print(effects)}
        job.left={value:1};
        Object.defineProperty(config,"active",{get(){effects++;return 1}});
        print(job.run(2),effects);
    "#;
    SETTER.set(false);
    RESET.set(false);
    for step in [2, 7, 19, u64::MAX] {
        assert_eq!(run(src, step, true), run(src, step, false), "step {step}");
    }
    if enabled()
        && [
            "IBEX_JIT_NO_REPEATED_METHOD",
            "IBEX_JIT_NO_FIELD_CHOICE",
            "IBEX_JIT_NO_ARM_SETTER",
            "IBEX_GC_STRESS",
            "IBEX_JIT_NO_ARM_CALL",
        ]
        .iter()
        .all(|k| std::env::var_os(k).is_none())
    {
        assert!(SETTER.get());
        assert!(RESET.get());
    }
}

#[test]
fn guarded_readers_replay_short_circuit_tests_before_effects() {
    use super::super::packed::tests::run;
    let src = r#"
        var Config={on:1}, effects=0;
        function Node(){
            this.tag=1; this.left={id:3,ready:true,tail:1};
            this.right={id:5,ready:true,tail:null}; this.queue=[0,1];
        }
        Node.prototype.first=function(){return this.tag==Config.on?this.left:this.right};
        Node.prototype.last=function(){return this.tag==Config.on?this.right:this.left};
        Node.prototype.size=function(){return this.queue.length};
        Node.prototype.check=function(n){
            var v=this.first();
            return v.id==n || v.ready || v.tail==null;
        };
        function loop(o,n) {
            var s=0;
            for(var i=0;i<o.size();i++){
                var a=o.first(), b=o.last();
                if(o.check(n))s+=a.id+b.id;
            }
            return s;
        }
        var a=new Node(),sum=0;
        for(var i=0;i<28;i++)sum+=loop(a,i%5);
        a.left.ready=false;
        print(sum,loop(a,1),loop(a,3),loop(a,"3"),loop(a,3.5));
        a.left.ready=15;
        print(loop(a,2),a.check(2));
        Object.defineProperty(a.left,'ready',{get(){++effects;return false}});
        print(loop(a,3),loop(a,1),effects);
        a.tag=0;
        a.right.ready=false;
        print(loop(a,{valueOf(){++effects;return 5}}),effects);
        Node.prototype.first=function(){++effects;return this.left};
        print(loop(a,4),effects);
    "#;
    TESTED.set(false);
    for step in [2, 7, 19, u64::MAX] {
        assert_eq!(run(src, step, true), run(src, step, false), "step {step}");
    }
    if enabled()
        && [
            "IBEX_JIT_NO_READER_TEST",
            "IBEX_JIT_NO_FIELD_CHOICE",
            "IBEX_GC_STRESS",
            "IBEX_JIT_NO_ARM_CALL",
        ]
        .iter()
        .all(|k| std::env::var_os(k).is_none())
    {
        assert!(TESTED.get());
    }
}

#[test]
fn stack_methods_keep_values_mutations_and_fuel() {
    use super::super::packed::tests::run;
    let src = r#"
        "use strict";
        var effects=0;
        function Bag(){this.items=[]}
        Bag.prototype.add=function(v){this.items.push(v)};
        Bag.prototype.take=function(){return this.items.pop()};
        Bag.prototype.size=function(){return this.items.length};
        function cycle(b,x) {
            var n=0;
            for(var i=0;i<5;i++){
                n+=b.size();
                var r=b.add(x);
                if (r!==undefined) n+=100;
                n+=b.size();
                if (b.take()===x) n+=1;
                n+=b.size();
            }
            return n;
        }
        var a=new Bag(), x={k:1}, sum=0;
        for(var i=0;i<48;i++) sum+=cycle(new Bag(),x);
        sum+=cycle(a,5)+cycle(a,null)+cycle(a,x);
        a.items=[x,x,x,x];
        sum+=cycle(a,x);
        a.items.push=function(v){effects+=1};
        sum+=cycle(a,x);
        a.items=[];
        var pop=Array.prototype.pop;
        Array.prototype.pop=function(){effects+=10;return x};
        sum+=cycle(a,x);
        Array.prototype.pop=pop;
        var array=[];
        Object.defineProperty(a,'items',{get:function(){effects++;return array}});
        sum+=cycle(a,x);
        Bag.prototype.take=function(){effects++;return null};
        sum+=cycle(a,x);
        print(sum,effects,array.length);
    "#;
    STACK.set(0);
    for step in [2, 7, 19, 53, u64::MAX] {
        assert_eq!(run(src, step, true), run(src, step, false), "step {step}");
    }
    if enabled()
        && stack_methods()
        && [
            "IBEX_JIT_NO_ARM_CALL",
            "IBEX_JIT_NO_FIELD_ARRAY",
            "IBEX_JIT_NO_FORWARD_ARRAY",
            "IBEX_JIT_NO_FIELD_POP",
            "IBEX_JIT_NO_FIELD_PUSH",
            "IBEX_GC_STRESS",
        ]
        .iter()
        .all(|k| std::env::var_os(k).is_none())
    {
        assert_eq!(STACK.get(), 3);
    }
}
