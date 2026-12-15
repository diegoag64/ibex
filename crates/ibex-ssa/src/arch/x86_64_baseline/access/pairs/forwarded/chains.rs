//! @ref LLP 0032.002#2.4 — adjacent record factories with private intermediate results.
mod prefix;
pub(in crate::arch) use prefix::Following;
pub(in crate::arch) use super::project::flag::ScanFactory;
pub(super) mod tail;
mod whole;
use super::*;
use crate::hir::{HirInst, InstId};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Operation {
    Add,
    Sub,
    Mul,
}

#[derive(Clone, Copy, Debug)]
struct Step {
    result: ValId,
    callee: ValId,
    id: u32,
    record: ValId,
    ops: [Operation; 3],
    record_first: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum Chain {
    Records(Records),
    Unit(norm::Unit),
    Project(project::Project),
    Flag(Box<project::flag::Flag>),
}

#[derive(Clone, Debug)]
pub(crate) struct Records {
    site: Site,
    path: [Option<Global>; 4],
    steps: Vec<Step>,
    scalar: ValId,
}

pub(crate) fn select(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    cfg: &crate::CompileConfig,
) -> Vec<Chain> {
    let mut chains = Vec::new();
    if !cfg.optimize
        || !cfg.build.specialize_pic_shapes
        || h.has_exc_handlers
        || vm.state.cur_module_id != module
        || vm.heap.max_heap_bytes < ibex_heap::DEFAULT_MAX_HEAP_BYTES
    {
        return chains;
    }
    if let Some(flag) = project::flag::select(vm, module, h, cfg) {
        chains.push(Chain::Flag(Box::new(flag)));
    }
    let mut records = 0;
    let mut units = 0;
    let mut projected = false;
    let grouped = crate::build_calls::nested_calls(h)
        && std::env::var_os("IBEX_JIT_NO_RECORD_CHAIN").is_none();
    let direct = std::env::var_os("IBEX_JIT_NO_RECORD_MATH").is_none();
    let mut single = direct;
    for block in &h.blocks {
        for i in 0..block.insts.len().saturating_sub(1) {
            let ins = &block.insts[i..];
            let first = &h.insts[ins[0].0 as usize];
            if first.dead {
                continue;
            }
            let second = &h.insts[ins[1].0 as usize];
            if units < 4
                && !second.dead
                && let Some(unit) = norm::sample(vm, module, h, first, second)
            {
                chains.push(Chain::Unit(unit));
                units += 1;
            } else if !projected
                && !second.dead
                && matches!(second.op, HirOp::GetById { obj, .. } if obj == first.val)
                && let Some(p) = project::sample(vm, module, h, ins)
            {
                chains.push(Chain::Project(p));
                projected = true;
            } else if direct
                && records < 2
                && !second.dead
                && matches!(&first.op, HirOp::Call { args, .. } if args.len() == 2)
                && matches!(&second.op, HirOp::Call { args, .. } if args.len() == 2 && args.contains(&first.val))
                && let Some(chain) = constructed(vm, module, h, ins)
            {
                chains.push(Chain::Records(chain));
                records += 1;
            } else if grouped
                && records < 2
                && matches!(&first.op, HirOp::Call { args, .. } if args.len() == 2)
                && let Some(chain) = sample(vm, module, h, ins, single)
            {
                if chain.steps.len() == 1 {
                    single = false;
                } else {
                    records += 1;
                }
                chains.push(Chain::Records(chain));
            }
        }
    }
    chains
}

// @ref LLP 0032.002#2.4 — factories that pass arithmetic results
// directly to a forwarding constructor instead of overwriting fields.
fn constructed(vm: &Vm, module: u32, h: &HirFunction, ins: &[InstId]) -> Option<Records> {
    let mut steps = Vec::new();
    let mut scalar = None;
    let mut signature = None;
    let mut output = None;
    let mut regs = 0;
    for key in ins.iter().take(3) {
        let inst = &h.insts[key.0 as usize];
        let HirOp::Call { callee, args, .. } = &inst.op else {
            break;
        };
        let [a, b] = **args else {
            break;
        };
        if inst.dead {
            break;
        }
        let slot = match steps.last() {
            None => {
                scalar = Some(b);
                0
            }
            Some(Step { result, .. }) if *result == a && *result != b => 1,
            Some(Step { result, .. }) if *result == b && *result != a => 0,
            _ => break,
        };
        let value = predict(vm, module, h, *callee, 8)?;
        let factory = arithmetic::analyze_args(vm, module, value, inst.val, steps.is_empty())?;
        let site = factory.site;
        let Kind::Forwarded(Plan {
            inputs: Inputs::Arithmetic(op),
            ..
        }) = site.kind
        else {
            return None;
        };
        // The global chain is read once. Match keys, storage (including
        // overflow capacity) and the shape used for every numeric read.
        let expected = (factory.keys, op.path, op.shape);
        if *signature.get_or_insert(expected) != expected {
            return None;
        }
        regs = regs.max(site.regs);
        steps.push(Step {
            result: inst.val,
            callee: *callee,
            id: op.id,
            record: args[slot],
            ops: op.operations,
            record_first: slot == op.left,
        });
        output = Some(site);
    }
    if steps.len() < 2 {
        return None;
    }
    let mut site = output?;
    site.regs = regs;
    let (_, path, shape) = signature?;
    let Kind::Forwarded(plan) = &mut site.kind else {
        return None;
    };
    plan.inputs = Inputs::Chain {
        shape,
        count: steps.len() as i32,
        constructed: true,
    };
    Some(Records {
        site,
        path,
        steps,
        scalar: scalar?,
    })
}

// The VM has verified a pure lookup prefix and a zero-filled forwarding
// constructor, followed by updates whose read and write names match.
// @ref LLP 0007.019#2.2 — tag 7 with a nonzero constructor path.
fn sample(vm: &Vm, module: u32, h: &HirFunction, ins: &[InstId], single: bool) -> Option<Records> {
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let mut steps = Vec::new();
    let mut scalar = None;
    let mut prefix = None;
    let mut path = [None; 4];
    let mut regs = 0;
    let mut ctor = None;
    for (i, key) in ins.iter().take(3).enumerate() {
        let inst = &h.insts[key.0 as usize];
        let HirOp::Call { callee, args, .. } = &inst.op else {
            break;
        };
        let [a, b] = **args else { break };
        if inst.dead {
            break;
        }
        let (record, record_first) = match steps.last() {
            None => {
                scalar = Some(b);
                (a, true)
            }
            Some(Step { result, .. }) if *result == a => (b, false),
            Some(Step { result, .. }) if *result == b => (a, true),
            _ => break,
        };
        let v = predict(vm, module, h, *callee, 8)?;
        let id = forward::closure(vm, module, v)?.header.extra;
        let f = m.funcs.get(id as usize)?;
        let depth = (f.pad1 >> 24) as usize;
        let pair = (f.pad1 >> 16) & 1 != 0;
        if f.pad0 != 7
            || !(1..=4).contains(&depth)
            || (f.pad1 >> 8) & 255 != 3
            || pair != (i != 0)
            || f.num_params != 2
            || f.flags != 0
            || f.code.is_null()
            || f.aot_fn.is_some()
            || m.jit_fns.get(id as usize)?.is_some()
            || *m.jit_hotness.get(id as usize)? != u16::MAX
            || id > i32::MAX as u32 / 8
        {
            return None;
        }
        let meta = view.function_meta(id)?;
        if !ordinary_frame(&meta) || meta.num_upvalues != 0 {
            return None;
        }
        let bytes = view.function_code(&meta)?;
        let (init, tail) = bytes.split_at_checked(f.pad1 as u8 as usize)?;
        // One checked lookup serves every factory. Exact bytes include
        // the module-local keys and the complete constructor window.
        if *prefix.get_or_insert(init) != init {
            return None;
        }
        if i == 0 {
            let mut owner = vm.state.global_obj;
            for (j, read) in decode_all(init).ok()?.iter().take(depth).enumerate() {
                let atom = match read.op {
                    Op::GetGlobalById { atom, .. } | Op::GetById { atom, .. } => atom,
                    _ => return None,
                };
                let step = Global::hint(vm, module, id, j as u8)?;
                let (shape, slot) = step.check_key(vm, module, atom)?;
                if owner.is_null() {
                    return None;
                }
                // SAFETY: this live chain is rooted at the global and
                // sampling cannot collect or invoke a getter.
                let header = unsafe { &*vm.heap.ptr_to_raw(owner).cast::<CellHeader>() };
                if header.kind() != Some(CellKind::Object) || header.extra != shape {
                    return None;
                }
                let value = ibex_vm::object::read_own_slot(vm, owner, slot);
                owner = value.as_ptr().filter(|_| value.is_object())?;
                path[j] = Some(step);
            }
            let value = ibex_value::Value::from_object(owner);
            let (layout, wrapper, extra) = Wrapper::sample(vm, module, value, 3)?;
            let shape = vm
                .state
                .forward_cache
                .entries
                .iter()
                .find(|e| {
                    e.shape == wrapper.shape && e.keys == wrapper.keys && e.target == wrapper.target
                })?
                .final_shape;
            if shape == 0 || !vm.shapes.is_valid_id(shape) || vm.shapes.is_dict(shape) {
                return None;
            }
            ctor = Some((layout, wrapper, extra, shape));
        }
        let (_, _, _, shape) = ctor?;
        let op = operation(vm, module, shape, tail, pair)?;
        regs = regs.max(f.num_regs);
        steps.push(Step {
            result: inst.val,
            callee: *callee,
            id,
            record,
            ops: [op; 3],
            record_first,
        });
    }
    if steps.is_empty() || (steps.len() == 1 && !single) {
        return None;
    }
    let (layout, wrapper, extra, shape) = ctor?;
    let plan = Plan {
        wrapper,
        inputs: Inputs::Chain {
            shape,
            count: steps.len() as i32,
            constructed: false,
        },
    };
    let site = Site {
        result: steps.last()?.result,
        module,
        layout,
        regs: regs.checked_add(extra)?,
        kind: Kind::Forwarded(plan),
    };
    Some(Records {
        site,
        path,
        steps,
        scalar: scalar?,
    })
}

pub(super) fn operation(
    vm: &Vm,
    module: u32,
    shape: u32,
    tail: &[u8],
    pair: bool,
) -> Option<Operation> {
    let m = vm.modules.get(module as usize)?;
    let body = decode_all(tail).ok()?;
    let width = if pair { 4 } else { 3 };
    for j in 0..3 {
        let Op::GetById { atom, obj: 0, .. } = body.get(j * width)?.op else {
            return None;
        };
        let key = *m.mod_str_atoms.get(atom as usize)?;
        let prop = vm.shapes.lookup(shape, key)?;
        if key == u32::MAX || prop.slot != j as u32 || prop.attrs != ibex_vm::shape::PROP_DEFAULT {
            return None;
        }
    }
    if pair && !matches!(body.get(1)?.op, Op::GetById { obj: 1, .. }) {
        return None;
    }
    Some(match body.get(width - 2)?.op {
        Op::Add { b, .. } if pair || b == 1 => Operation::Add,
        Op::Sub { b, .. } if pair || b == 1 => Operation::Sub,
        Op::Mul { b, .. } if pair || b == 1 => Operation::Mul,
        _ => return None,
    })
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn try_adjacent_calls(
        &mut self,
        first: &HirInst,
        rest: &[InstId],
    ) -> Result<Option<usize>, String> {
        if let Some(n) = self.double_fold(first, rest) {
            return Ok(Some(n));
        }
        if let Some(n) = self.wrap_rest_copy(first, rest) {
            return Ok(Some(n));
        }
        if let Some(n) = self.try_record_chain(first, rest)? {
            return Ok(Some(n));
        }
        if matches!(first.op, HirOp::Call { .. }) {
            self.try_carry(first, rest)
        } else {
            Ok(None)
        }
    }

    fn try_record_chain(
        &mut self,
        first: &HirInst,
        rest: &[InstId],
    ) -> Result<Option<usize>, String> {
        let Some(chain) = self.lir.record_chains.iter().find(|c| match c {
            Chain::Records(c) => c.steps[0].result == first.val,
            Chain::Unit(u) => u.first == first.val,
            Chain::Project(p) => p.first == first.val,
            Chain::Flag(p) => p.first == first.val,
        }) else {
            return Ok(None);
        };
        let chain = match chain {
            Chain::Records(c) => c,
            Chain::Unit(u) => return u.emit(self, first, rest),
            Chain::Project(p) => return p.emit(self, first, rest),
            Chain::Flag(p) => return p.emit(self, first, rest),
        };
        let Kind::Forwarded(mut plan) = chain.site.kind else {
            unreachable!()
        };
        let remat = |v: ValId| {
            matches!(
                self.lir.val_loc[v.0 as usize],
                crate::lir::Loc::RematUpval(_)
            )
        };
        if rest.len() + 1 < chain.steps.len()
            || remat(chain.scalar)
            || chain
                .steps
                .iter()
                .any(|s| remat(s.record) || remat(s.callee))
        {
            return Ok(None);
        }
        // A hit bypasses only the internal call snapshots. Any other
        // instruction, exit or successor use requires a real record.
        for (pair, id) in chain.steps.windows(2).zip(rest) {
            let next = &self.hir.insts[id.0 as usize];
            let HirOp::Call { deopt, .. } = next.op else {
                return Ok(None);
            };
            let v = pair[0].result;
            let uses = self.hir.deopts[deopt as usize]
                .reg_map
                .iter()
                .filter(|&&(_, x)| x == v)
                .count();
            if next.val != pair[1].result
                || self.val_term_uses[v.0 as usize] != 0
                || self.val_inst_deopt_uses[v.0 as usize] != 1 + uses as u32
            {
                return Ok(None);
            }
        }
        let miss = self.buf.new_label();
        let done = self.buf.new_label();
        plan.wrapper.saved_prototype = (self.saved_factory == Some(first.val)).then_some(SAVED_PROTOTYPE);
        let tail = (plan.wrapper.saved_prototype.is_none()
            && std::env::var_os("IBEX_JIT_NO_WHOLE_RECORDS").is_none())
        .then(|| tail::Tail::select(self, first, rest, chain))
        .flatten();
        chain.prepare(self, plan, miss, tail.is_some());
        self.finish_record_with_tail(chain.site, plan, &[], done, miss, tail);
        self.emit_inst(first)?;
        let extra = tail.map_or(chain.steps.len() - 1, |t| t.end);
        for id in &rest[..extra] {
            let ins = &self.hir.insts[id.0 as usize];
            if !ins.dead {
                self.emit_inst(ins)?;
            }
        }
        self.buf.bind(done);
        Ok(Some(extra))
    }
}

impl Records {
    fn prepare(&self, e: &mut X64Emitter<'_>, plan: Plan, miss: Label, save_owner: bool) {
        let Inputs::Chain {
            shape, constructed, ..
        } = plan.inputs
        else {
            unreachable!()
        };
        let mut a = X64Asm::new(&mut e.buf);
        if !a.buf.record_module_zero || self.site.module != 0 {
            a.cmp32_mi(R_VM, VM_OFF_CUR_MODULE_ID as i32, self.site.module as i32);
            a.jcc(Cc::Ne, miss);
        }
        a.guard_record_calls(1, miss);
        for step in &self.steps {
            e.load_gp(SCR0, step.callee);
            guard_closure(&mut X64Asm::new(&mut e.buf), step.id, miss);
        }
        let mut a = X64Asm::new(&mut e.buf);
        a.mov_rm64(SCR2, R_VM, VM_OFF_JIT_FNS as i32);
        // Direct-return arithmetic uses compiled factories. The verified
        // overwrite plans instead require exhausted interpreter warmup.
        if !constructed {
            a.mov_rm64(SCR3, R_VM, VM_OFF_JIT_HOTNESS as i32);
        }
        a.test_rr(SCR2, SCR2);
        a.jcc(Cc::E, miss);
        if !constructed {
            a.test_rr(SCR3, SCR3);
            a.jcc(Cc::E, miss);
        }
        for step in &self.steps {
            a.test_entry(SCR0, SCR2, step.id);
            if constructed {
                a.jcc(Cc::E, miss);
            } else {
                a.jcc(Cc::Ne, miss);
                a.test_hotness(SCR1, SCR3, step.id);
                a.jcc(Cc::Ne, miss);
            }
        }
        e.load_gp(SCR0, self.scalar);
        let mut a = X64Asm::new(&mut e.buf);
        a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::Ae, miss);
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 48, SCR0);
        let records = [SCR2, SCR3, Rdi];
        for (step, reg) in self.steps.iter().zip(records) {
            e.load_record_object(step.record, miss);
            let mut a = X64Asm::new(&mut e.buf);
            ObjectSlot { shape, slot: 2 }.guard(&mut a, miss);
            a.mov32_rr(reg, SCR0);
        }
        self.calculate(e, plan, miss, None);
        let mut a = X64Asm::new(&mut e.buf);
        if plan.wrapper.saved_prototype.is_some() {
            return;
        }
        a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        let last = self.path.iter().flatten().count() - 1;
        Global::load_chain(&mut a, self.path.into_iter().flatten(), miss, |a, i, _| {
            if save_owner && i == last {
                a.mov_mr32(Gpr::Rbp, tail::OWNER, SCR0);
            }
        });
        plan.wrapper.raw(&mut a, self.site.layout.id, None, miss);
    }
    fn calculate(
        &self,
        e: &mut X64Emitter<'_>,
        plan: Plan,
        miss: Label,
        loaded: Option<&[[Xmm; 3]]>,
    ) {
        // A terminal chain can keep inputs in allocator registers independently of the LIR.
        // Fall back to the original scratch for any such input still needed by a later field.
        let [fp0, fp1] = chain_scratch(e.buf.record_fp, loaded);
        let Inputs::Chain { constructed, .. } = plan.inputs else {
            unreachable!()
        };
        let records = [SCR2, SCR3, Rdi];
        let mut a = X64Asm::new(&mut e.buf);
        // @ref LLP 0032.002#2.4 — a private chain uses the same constructor
        // in every step. Add, subtract and multiply propagate nonfinite
        // inputs, so the final finite check rejects the entire raw path
        // if a default might have replaced a NaN. Changing a zero sign
        // can only change a later zero sign. The last default clears it.
        let defer = if std::env::var_os("IBEX_JIT_NO_FINAL_CHAIN").is_none() {
            plan.wrapper.defaults
        } else {
            0
        };
        // Keep each intermediate in an FP scratch register. A packed
        // small integer would round-trip exactly. Preserve operand order.
        for slot in 0..3 {
            a.movsd_rm(fp0, Gpr::Rbp, OFF_TMP_OUT - 48);
            let (mut value, mut other) = (fp0, fp1);
            for (i, (step, reg)) in self.steps.iter().zip(records).enumerate() {
                if let Some(fields) = loaded {
                    a.movaps_rr(other, fields[i][slot as usize]);
                } else {
                    arithmetic::number(&mut a, reg, slot, other, miss);
                }
                if step.record_first {
                    std::mem::swap(&mut value, &mut other);
                }
                match step.ops[slot as usize] {
                    Operation::Add => a.addsd(value, other),
                    Operation::Sub => a.subsd(value, other),
                    Operation::Mul => a.mulsd(value, other),
                }
                // A forwarding initializer can substitute +0 for falsy fields.
                if constructed && step.result != self.site.result {
                    if defer & (1 << slot) != 0 {
                        #[cfg(test)]
                        EMITTED_FINAL_CHAIN.set(true);
                        continue;
                    }
                    a.movq_gpr_xmm(SCR0, value);
                    if plan.wrapper.defaults & (1 << slot) != 0 {
                        // Only the sign of a finite zero can change. Clearing
                        // it here makes the next operation see the same value
                        // as a reload from a packed slot.
                        a.shl_imm(SCR0, 1);
                        let ready = a.buf.new_label();
                        a.jcc(Cc::Ne, ready);
                        a.movq_xmm_gpr(value, SCR0);
                        a.buf.bind(ready);
                        a.mov_ri64(SCR1, f64::INFINITY.to_bits() << 1);
                        a.cmp_rr(SCR0, SCR1);
                        a.jcc(Cc::Ae, miss);
                    } else {
                        guard_number(&mut a, true, miss);
                    }
                }
            }
            a.movsd_mr(Gpr::Rbp, OFF_TMP_OUT - 16 - 8 * i32::from(slot), value);
        }
    }
}

#[cfg(test)]
thread_local! {
    pub(in crate::arch) static EMITTED_FINAL_CHAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_WHOLE_RECORDS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_RECORD_ADD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_DISCARD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_SHARED_WRAPPER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_NESTED_PATH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_PREPARED_STORE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_PREFIX_PROOF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_FACTORY_PATH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_LOCAL_CHECK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_SCAN_STORE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_SCAN_RESUME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_SCAN_PAIR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_SCAN_FACTORY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static SELECTED_SCAN_METHOD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_SCAN_DISPATCH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_INITIAL_FLAG: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_EXCLUSIONS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_SCAN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_FLAG: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_PREDICATE_METHODS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_ORDERED_PROJECT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn chain_scratch(mut scratch: [Xmm; 2], loaded: Option<&[[Xmm; 3]]>) -> [Xmm; 2] {
    if let Some(fields) = loaded {
        for (reg, original) in scratch.iter_mut().zip([F_SCR0, F_SCR1]) {
            if fields.iter().any(|row| row.contains(reg)) {
                *reg = original;
            }
        }
    }
    scratch
}

#[test]
fn chain_scratch_preserves_later_input_fields() {
    use Xmm::*;
    let input = [[Xmm1, Xmm5, Xmm7], [Xmm2, Xmm3, Xmm4]];
    assert_eq!(chain_scratch([Xmm7, Xmm6], Some(&input)), [F_SCR0, Xmm6]);
    assert_eq!(chain_scratch([Xmm7, Xmm6], None), [Xmm7, Xmm6]);
}
