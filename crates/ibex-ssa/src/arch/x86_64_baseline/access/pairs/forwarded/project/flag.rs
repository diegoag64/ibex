//! @ref LLP 0032.002#2.4 — a branch that discards a freshly returned record.
mod initial;
mod owners;
mod scalars;
mod scan;
use super::*;
#[cfg(test)]
use crate::arch::x86_64::ALLOC_FP;
use crate::arch::x86_64_call::guard_known_closure;
use crate::hir::{CmpOp, HirBlock};
#[cfg(test)]
use crate::lir::Loc;
use scalars::Scalars;

#[derive(Clone, Debug)]
pub(crate) struct Flag {
    pub(in super::super) first: ValId,
    pub(crate) target: u32,
    receiver: (u32, u32, u16),
    exit: usize,
    fresh: Site,
    writes: [u8; 2],
    project: Project,
    code: Vec<Step>,
    optimize: bool,
    initial: Option<initial::Initial>,
}

enum Pass<'a> {
    First(Option<&'a scan::Scan>),
    Next(&'a scan::Scan),
    Unchanged(&'a [Step]),
}

// Operands are offsets in a private, bounded scratch area. No step
// enters the VM, allocates, or changes the guest frame.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Receiver,
    Argument,
    Global,
    Method(i32, initial::Method),
    Read(i32, Global, Option<u32>),
    Number(i32, ObjectSlot),
    Construct(i32),
    Project(i32, [i32; 2], i32),
    Local(i32),
    Const(u64),
    Binary(NumBinOp, i32, i32),
    Compare(CmpOp, i32, i32),
}

pub(in super::super) fn select(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    cfg: &crate::CompileConfig,
) -> Option<Flag> {
    if std::env::var_os("IBEX_JIT_NO_DEAD_FLAG").is_some() {
        return None;
    }
    for block in &h.blocks {
        let Terminator::Branch {
            cond,
            else_bb,
            ref else_args,
            ..
        } = block.term
        else {
            continue;
        };
        let [.., call, get, test] = block.insts.as_slice() else {
            continue;
        };
        let [call, get, test] = [call, get, test].map(|i| &h.insts[i.0 as usize]);
        let HirOp::CallProp { ic, ref args, .. } = call.op else {
            continue;
        };
        let HirOp::GetById { obj, atom, .. } = get.op else {
            continue;
        };
        if call.dead
            || get.dead
            || test.dead
            || args.len() != 1
            || obj != call.val
            || test.val != cond
            || else_args.contains(&obj)
            || !matches!(test.op,HirOp::ToTruthy(v) if v==get.val)
        {
            continue;
        }
        let m = vm.modules.get(module as usize)?;
        let view = m.view();
        let bytes = view.function_code(&view.function_meta(h.fn_id)?)?;
        if !ibex_bc::decode::distinct_inline_caches(bytes, &decode_all(bytes).ok()?) {
            return None;
        }
        let pic = m.ics_storage.get(h.fn_id as usize)?.get(ic as usize)?;
        for entry in pic.entries {
            if entry.shape_id == 0 {
                break;
            }
            let mut one = ibex_vm::abi::Pic4::default();
            one.entries[0] = entry;
            let Some(IcHint::ProtoJsMethod {
                recv_shape_id,
                proto_mutation_epoch,
                fn_id,
                holder_slot,
                holder_is_overflow: false,
                proto_hops: 1,
            }) = classify_live_pic(
                vm,
                &one,
                vm.shapes.proto_epoch & 0x00ff_ffff,
                vm.shapes.proto_mutation_epoch,
            )
            else {
                continue;
            };
            let Some(callee) = body(vm, module, fn_id, cfg) else {
                continue;
            };
            let optimize = std::env::var_os("IBEX_JIT_NO_FLAG_REG").is_none();
            if let Some((fresh, writes, project, code)) = trace(vm, module, &callee, atom, optimize)
            {
                let mut flag = Flag {
                    first: obj,
                    target: fn_id,
                    receiver: (recv_shape_id, proto_mutation_epoch, holder_slot),
                    exit: else_bb.0 as usize,
                    fresh,
                    writes,
                    project,
                    code,
                    optimize,
                    initial: None,
                };
                if optimize && std::env::var_os("IBEX_JIT_NO_INITIAL_FLAG").is_none() {
                    flag.initial = initial::select(vm, module, h.fn_id, ic, &flag, cfg);
                }
                return Some(flag);
            }
        }
        // Analyze at most one call site per compilation.
        break;
    }
    None
}

// Build the callee independently of the caller's exit policy. This is
// the ordinary verified SSA pipeline, without recursive site selection.
fn body(vm: &Vm, module: u32, id: u32, cfg: &crate::CompileConfig) -> Option<HirFunction> {
    let m = vm.modules.get(module as usize)?;
    let f = m.funcs.get(id as usize)?;
    let view = m.view();
    let meta = view.function_meta(id)?;
    if f.num_params != 1
        || f.flags != 0
        || f.code.is_null()
        || f.aot_fn.is_some()
        || meta.code_len > 512
        || meta.num_upvalues != 0
        || !ordinary_frame(&meta)
        || id > i32::MAX as u32 / 8
        || i32::try_from(id as usize * SIZE_FUNC_EXEC_META + FM_OFF_ICS).is_err()
    {
        return None;
    }
    let bytes = view.function_code(&meta)?;
    let code = decode_all(bytes).ok()?;
    // @ref LLP 0032.002#2.4 — a deferred factory can finish warming
    // after its caller. The entry guard still rejects it until publication.
    if m.jit_fns.get(id as usize)?.is_none() {
        use crate::build_cfg::rebuild::{FACTORY_CHAIN_DELAY, factory_pair};
        let remaining = *m.jit_hotness.get(id as usize)?;
        if !(1..=FACTORY_CHAIN_DELAY).contains(&remaining)
            || (remaining > 512 && std::env::var_os("IBEX_JIT_NO_FACTORY_CHAIN").is_some())
            || !factory_pair(&code)
            || !vm
                .jit_engine_state
                .as_ref()?
                .downcast_ref::<crate::driver_jit::JitEngine>()?
                .deferred((module, id))
        {
            return None;
        }
    }
    if !ibex_bc::decode::distinct_inline_caches(bytes, &code)
        || !code
            .iter()
            .any(|i| matches!(i.op, Op::Construct { argc: 0, .. }))
    {
        return None;
    }
    let snap = FeedbackSnapshot::capture_live(vm, module, id);
    let mut cfg = cfg.clone();
    cfg.build.despec_pcs = m.jit_despec_pcs.get(id as usize)?.clone();
    cfg.build.method_loop = false;
    let (h, _) = crate::build_and_opt_lir(&view, id, &snap, &cfg).ok()?;
    Some(h)
}

fn live<'a>(h: &'a HirFunction, block: &HirBlock) -> Vec<&'a HirInst> {
    block
        .insts
        .iter()
        .map(|id| &h.insts[id.0 as usize])
        .filter(|i| !i.dead)
        .collect()
}

// @ref LLP 0032.002#2.4 — skipping this edge must not copy values or charge fuel.
fn forward_target<'a>(h: &'a HirFunction, block: &HirBlock) -> Option<&'a HirBlock> {
    let Terminator::Jump {
        target,
        args,
        is_backedge: false,
    } = &block.term
    else {
        return None;
    };
    let next = h.blocks.get(target.0 as usize)?;
    (args.is_empty() && next.params.is_empty()).then_some(next)
}

// The callee must write false to the exact key the caller reads and
// return the receiver, possibly through an empty join block.
fn finish(h: &HirFunction, block: &HirBlock, record: ValId, key: u16) -> Option<u8> {
    if !block.params.is_empty() {
        return None;
    }
    // A fused comparison can leave one empty jump before the store.
    let block = if block.insts.is_empty() {
        forward_target(h, block)?
    } else {
        block
    };
    let tail = live(h, block);
    let [value, write] = tail.as_slice() else {
        return None;
    };
    let HirOp::PutById {
        obj, val, atom, ic, ..
    } = write.op
    else {
        return None;
    };
    if obj != record
        || val != value.val
        || key != atom
        || !matches!(value.op, HirOp::ConstTagged(VAL_ETAG_FALSE))
    {
        return None;
    }
    let end = if matches!(block.term, Terminator::Jump { .. }) {
        let join = forward_target(h, block)?;
        if !live(h, join).is_empty() {
            return None;
        }
        join
    } else {
        block
    };
    matches!(end.term,Terminator::Return(v) if v==record).then_some(ic)
}

fn trace(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    key: u16,
    share: bool,
) -> Option<(Site, [u8; 2], Project, Vec<Step>)> {
    let entry = h.blocks.first()?;
    let Terminator::Branch {
        cond,
        else_bb,
        ref else_args,
        else_backedge: false,
        ..
    } = entry.term
    else {
        return None;
    };
    if !else_args.is_empty() || entry.insts.len() > 96 || !entry.params.is_empty() {
        return None;
    }
    let body = live(h, entry);
    let mut steps = Vec::new();
    let mut slots = Vec::new();

    let mut output = None;
    let mut write = None;
    let mut projection = None;
    let mut active = None;
    let mut test = false;
    let mut iter = body.iter();
    while let Some(i) = iter.next() {
        let mut dst = i.val;
        let offset = |v: ValId, number: bool| {
            slots
                .iter()
                .find_map(|&(id, kind, index)| (id == v && kind == number).then_some(index))
        };
        let object = |v| offset(v, false);
        let number = |v| offset(v, true);
        let step = match i.op {
            HirOp::LoadThis => Step::Receiver,
            HirOp::EntryReg(0) => Step::Argument,
            HirOp::LoadGlobal => Step::Global,
            HirOp::GuardObjShape {
                val,
                shape_id: shape,
                min_inline_cap: cap,
                ..
            } if active.is_none() => {
                let src = object(val)?;
                let read = iter.next()?;
                dst = read.val;
                match read.op {
                    HirOp::LoadObjSlot { obj, slot }
                        if obj == i.val && slot.checked_add(1)? >= cap =>
                    {
                        Step::Read(
                            src,
                            Global::Inline(ObjectSlot { shape, slot }),
                            h.overflow_caps.get(&shape).copied(),
                        )
                    }
                    HirOp::LoadObjOverflowSlot {
                        obj, ov_slot: slot, ..
                    } if obj == i.val && cap == 0 => Step::Read(
                        src,
                        Global::Overflow {
                            shape,
                            slot,
                            cap: u16::try_from(*h.overflow_caps.get(&shape)?).ok()?,
                        },
                        None,
                    ),
                    HirOp::LoadObjSlotF64 { obj, slot, .. }
                        if obj == i.val
                            && slot.checked_add(1)? >= cap
                            && !h.overflow_caps.contains_key(&shape) =>
                    {
                        Step::Number(src, ObjectSlot { shape, slot })
                    }
                    _ => return None,
                }
            }
            HirOp::Construct {
                callee, ref args, ..
            } if args.is_empty() && output.is_none() && projection.is_none() => {
                output = Some(super::super::select(vm, module, h, callee, i.val, 0)?);
                Step::Construct(object(callee)?)
            }
            HirOp::PutById { obj, val, ic, .. }
                if obj == output?.result
                    && write.is_none()
                    && matches!(h.inst(val).op, HirOp::LoadThis) =>
            {
                write = Some(ic);
                continue;
            }
            HirOp::Call {
                callee, ref args, ..
            } if projection.is_none() && write.is_some() => {
                let pos = entry
                    .insts
                    .iter()
                    .position(|id| h.insts[id.0 as usize].val == i.val)?;
                let p = super::sample(vm, module, h, &entry.insts[pos..])?;
                let [a, b] = **args else { return None };
                active = Some(p.last);
                projection = Some(p);
                Step::Project(object(callee)?, [object(a)?, object(b)?], object(p.holder)?)
            }
            HirOp::LoadObjSlotF64 { obj, slot, .. } if active.is_some() => {
                let base = if obj == projection?.other { 40 } else { 16 };
                Step::Local(OFF_TMP_OUT - base - 8 * i32::from(slot))
            }
            HirOp::F64Bin {
                op: op @ (NumBinOp::Add | NumBinOp::Sub | NumBinOp::Mul | NumBinOp::Div),
                a,
                b,
            } => Step::Binary(op, number(a)?, number(b)?),
            HirOp::ConstF64(bits) => Step::Const(bits),
            HirOp::F64Cmp {
                op: op @ (CmpOp::Gt | CmpOp::Ge | CmpOp::Lt | CmpOp::Le),
                a,
                b,
            } if i.val == cond => {
                test = true;
                Step::Compare(op, number(a)?, number(b)?)
            }
            HirOp::BoxF64(_) => continue,
            // The project verifier has checked every guard, lookup and
            // fuel instruction through its last inlined call.
            _ if active.is_some() => {
                if active == Some(i.val) {
                    active = None;
                }
                continue;
            }
            _ => return None,
        };
        // The entire successful path is read-only. Reuse an identical
        // checked read including its parent, layout and exact capacity.
        let prior = if share && matches!(step, Step::Global | Step::Read(..) | Step::Number(..)) {
            steps.iter().position(|&prev| prev == step)
        } else {
            None
        };
        let index = prior.unwrap_or_else(|| {
            steps.push(step);
            steps.len() - 1
        });
        // Neither the fresh record nor the projected object can escape.
        let number = match step {
            Step::Construct(_) | Step::Project(..) | Step::Compare(..) => continue,
            Step::Read(..) | Step::Global | Step::Argument | Step::Receiver => false,
            _ => true,
        };
        slots.push((dst, number, 8 * index as i32));
    }
    if !test || active.is_some() {
        return None;
    }
    let mut site = output?;
    let project = projection?;
    site.regs = h
        .num_bc_regs
        .checked_add(site.regs.max(project.site.regs))?;
    let last = finish(h, h.blocks.get(else_bb.0 as usize)?, site.result, key)?;
    Some((site, [write?, last], project, steps))
}

// A constructor path requires ordinary parents. For each matching read,
// guard the actual object directly instead of unwrapping closure properties.
// Overflow offsets match only with the same shape and inline capacity.
fn constructor_prefix(code: &[Step], path: [Option<Global>; 4]) -> Vec<i32> {
    let Some(root) = code.iter().position(|s| matches!(s, Step::Global)) else {
        return Vec::new();
    };
    let mut parent = root as i32 * 8;
    let mut found = Vec::new();
    for field in path.into_iter().flatten() {
        let Some(index) = code.iter().position(
            |s| matches!(*s, Step::Read(from, slot, _) if from == parent && slot == field),
        ) else {
            break;
        };
        parent = index as i32 * 8;
        found.push(parent);
    }
    found
}

// @ref LLP 0032.002#2.4 — capture the constructor checked for the
// loop's initial record only on a straight path into a read-only scan.
#[derive(Clone, Copy)]
pub(in crate::arch) struct ScanFactory {
    pub(in super::super) entry: ValId,
    pub(in super::super) store: u8,
    first: ValId,
    owner: i32,
    pub(in super::super) added: bool,
    pub(in super::super) prepared: bool,
    scanned: bool,
    resume: Option<Label>,
}

pub(in super::super) fn scan_factory(
    e: &X64Emitter<'_>,
    site: Site,
    plan: Plan,
) -> Option<ScanFactory> {
    let chains::Chain::Flag(flag) = e.lir.record_chains.first()? else {
        return None;
    };
    let h = e.hir;
    let entry = h.blocks.first()?;
    if h.entry_bc_pc != 0
        || !entry.preds.is_empty()
        || e.ta_cache.reserved()
        || std::env::var_os("IBEX_JIT_NO_SCAN_FACTORY").is_some()
    {
        return None;
    }
    let first = h.inst(flag.first);
    let HirOp::CallProp { ref args, .. } = first.op else {
        return None;
    };
    let scan = scan::Scan::select(e, flag, first, args[0])?;
    let header = scan.header()?;
    let Terminator::Jump {
        target,
        is_backedge: false,
        ..
    } = entry.term
    else {
        return None;
    };
    let preds = &h.blocks[header].preds;
    if target.0 as usize != header
        || preds.len() != 2
        || !preds.contains(&entry.id)
        || !preds.contains(&h.blocks[flag.exit].id)
    {
        return None;
    }
    // No loop exit may run another operation and reenter the scan.
    let Terminator::Branch { else_bb, .. } = h.blocks[header].term else {
        return None;
    };
    let mut end = &h.blocks[else_bb.0 as usize];
    if let Terminator::Jump {
        target,
        is_backedge: false,
        ..
    } = end.term
    {
        end = &h.blocks[target.0 as usize];
    }
    if !matches!(end.term, Terminator::Return(_)) {
        return None;
    }
    let body = live(h, entry);
    let at = body.iter().position(|v| v.val == site.result)?;
    let [value, boxed, put, tail @ ..] = &body[at + 1..] else {
        return None;
    };
    let HirOp::PutById { obj, val, ic, .. } = put.op else {
        return None;
    };
    if !matches!(body[at].op, HirOp::Construct { ref args, .. } if args.is_empty())
        || !matches!(value.op, HirOp::ConstF64(_))
        || !matches!(boxed.op, HirOp::BoxF64(v) if v == value.val)
        || obj != site.result
        || val != boxed.val
        || tail
            .iter()
            .any(|i| !matches!(i.op, HirOp::ConstF64(_) | HirOp::ConstI32(_)))
    {
        return None;
    }
    let Inputs::Child(child) = plan.inputs else {
        return None;
    };
    let Kind::Forwarded(other) = flag.fresh.kind else {
        return None;
    };
    let Inputs::Child(nested) = other.inputs else {
        return None;
    };
    if site.module != flag.fresh.module
        || site.layout.id != flag.fresh.layout.id
        || site.layout.props != flag.fresh.layout.props
        || plan.wrapper.identity_key.is_none()
        || plan.wrapper.identity_key != other.wrapper.identity_key
        || child.path != nested.path
        || child.wrapper.identity_key.is_none()
        || child.wrapper.identity_key != nested.wrapper.identity_key
        || child.fields != nested.fields
    {
        return None;
    }
    // nested_prefix verified the caller's global lookup and saved
    // the owner just before its last read. Match that entire path.
    let code = &flag.code;
    let global = code.iter().position(|s| matches!(s, Step::Global))?;
    let n = child.path.iter().flatten().count();
    let mut op = body[..at]
        .iter()
        .rposition(|i| matches!(i.op, HirOp::LoadGlobal))?
        + 1;
    let mut parent = body[op - 1].val;
    for k in 0..n {
        let Step::Read(from, field, exact) = code[global + 1..].get(k).copied()? else {
            return None;
        };
        if from != (global + k) as i32 * 8 || exact.is_some() {
            return None;
        }
        if k + 1 < n && child.path[k] != Some(field) {
            return None;
        }
        let mut pair = body.get(op..op + 2)?;
        parent = norm::step(h, &mut pair, parent, field)?;
        op += 2;
    }
    let ctor = global + n;
    if op != at
        || !matches!(body[at].op, HirOp::Construct { callee, .. } if callee == parent)
        || !matches!(code.get(ctor + 1), Some(Step::Construct(offset)) if *offset == (ctor * 8) as i32)
    {
        return None;
    }
    let owner = (ctor as i32 - 1) * 8;
    // Only the owner survives the skipped lookup. Require all other
    // intermediate slots to be dead, including delayed guard inputs.
    let missing = |v: i32| (global as i32 * 8..=ctor as i32 * 8).contains(&v) && v != owner;
    if code[ctor + 2..].iter().any(|s| match *s {
        Step::Read(v, ..) | Step::Number(v, ..) => missing(v),
        Step::Project(t, [a, b], u) => [t, a, b, u].into_iter().any(missing),
        _ => false,
    }) {
        return None;
    }
    let Kind::Forwarded(project) = flag.project.site.kind else {
        return None;
    };
    let Inputs::Arithmetic(arithmetic) = project.inputs else {
        return None;
    };
    if constructor_prefix(code, arithmetic.path)
        .last()
        .is_some_and(|&o| missing(o))
    {
        return None;
    }
    Some(ScanFactory {
        entry: site.result,
        store: ic,
        first: flag.first,
        owner,
        added: false,
        prepared: !h.has_exc_handlers
            && e.lir.predicate.is_none()
            && matches!(value.op, HirOp::ConstF64(bits) if SmallValue::try_from_f64_smi(f64::from_bits(bits)).is_some())
            && ["SCAN_PREPARE", "RECORD_ADD", "SCAN_SHAPE"]
                .iter()
                .all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none()),
        scanned: false,
        resume: None,
    })
}

// @ref LLP 0032.002#2.4 — SCR0 holds a checked, zero-extended receiver.
fn guard_method_offset(
    a: &mut X64Asm<'_>,
    miss: Label,
    (shape, epoch, slot): (u32, u32, u16),
    target: u32,
) {
    use crate::arch::x86_64_method::{guard_holder, guard_receiver_offset, guard_slot};
    guard_receiver_offset(a, miss, shape, epoch);
    guard_holder(a, miss);
    guard_slot(a, miss, slot, false);
    crate::arch::x86_64_call::guard_method_closure(a, target, miss);
}

impl Flag {
    pub(in crate::arch) fn secondary_call(&self) -> Option<ValId> {
        self.initial.as_ref().map(|_| self.first)
    }

    pub(in super::super) fn emit(
        &self,
        e: &mut X64Emitter<'_>,
        first: &HirInst,
        rest: &[InstId],
    ) -> Result<Option<usize>, String> {
        let HirOp::CallProp { obj, ref args, .. } = first.op else {
            return Ok(None);
        };
        let [read, _] = rest else { return Ok(None) };
        // The block liveness includes all exit maps. The false branch
        // arguments were checked separately during selection.
        if e.lir.block_live_in[self.exit].contains(&first.val)
            || [obj, args[0]].into_iter().any(|v| {
                matches!(
                    e.lir.val_loc[v.0 as usize],
                    crate::lir::Loc::RematUpval(_) | crate::lir::Loc::None
                )
            })
        {
            return Ok(None);
        }
        let get = &e.hir.insts[read.0 as usize];
        let miss = e.buf.new_label();
        let done = e.buf.new_label();
        let ticks = 5 + self.project.ticks;
        let enabled = self.optimize;
        let scalars = if enabled {
            Scalars::assign(&self.code, &e.lir.val_loc, e.buf.record_fp)
        } else {
            Scalars::stack(self.code.len())
        };
        let scan = scan::Scan::select(e, self, first, args[0]);
        let receiver_checked = scan.is_some() && e.hir.entry_bc_pc == 0
            && std::env::var_os("IBEX_JIT_NO_CHECKED_OBJECT_TAGS").is_none();
        let repeat = scan.as_ref().and_then(scan::Scan::header);
        let charge = ticks + i32::from(repeat.is_some());
        let size = (self.code.len() as i32 * 8 + 15) & !15;
        let mut a = X64Asm::new(&mut e.buf);
        a.sub_ri32(Gpr::Rsp, size);
        // Both groups of guards only read the VM. A different receiver can go
        // straight to the ordinary call before inspecting speculative resources.
        let share_owners = enabled && std::env::var_os("IBEX_JIT_NO_PREDICATE_OWNERS").is_none();
        if share_owners {
            self.first_method(e, obj, miss, receiver_checked);
        }
        let mut a = X64Asm::new(&mut e.buf);
        // @ref LLP 0032.002#2.4 — no allocation, debit or poll separates
        // the two predicates. Commit only the steps that actually finish.
        let count = if scan.as_ref().is_some_and(|s| s.reserve_pair) {
            2
        } else {
            1
        };
        guard_record_budget(&mut a, self.fresh, count * charge, 5, miss);
        guard_record_space(&mut a, count * (128 + 112), miss);
        a.guard_record_calls(2, miss);
        let Kind::Forwarded(plan) = self.project.site.kind else {
            unreachable!()
        };
        let Inputs::Arithmetic(arithmetic) = plan.inputs else {
            unreachable!()
        };
        a.mov_rm64(SCR2, R_VM, VM_OFF_JIT_FNS as i32);
        a.test_rr(SCR2, SCR2);
        a.jcc(Cc::E, miss);
        for id in [self.target, arithmetic.id, self.project.method.1] {
            a.test_entry(SCR0, SCR2, id);
            a.jcc(Cc::E, miss);
        }
        if !share_owners {
            self.first_method(e, obj, miss, receiver_checked);
        }
        let mut a = X64Asm::new(&mut e.buf);
        let (_, epoch, _) = self.receiver;
        if let Some(expected) = self.project.epoch
            && (!enabled || expected != epoch)
        {
            a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, expected as i32);
            a.jcc(Cc::Ne, miss);
        }
        let inputs = [obj, args[0]];
        self.evaluate(
            e,
            inputs,
            &scalars,
            miss,
            Pass::First(scan.as_ref()),
            share_owners,
        );
        if let Some(scan) = &scan {
            let single = e.buf.new_label();
            let pair = scan.pair(e);
            let excluded = pair.as_ref().map_or(single, |p| p.excluded);
            scan.next(e, self, ticks, single, excluded);
            self.evaluate(e, inputs, &scalars, single, Pass::Next(scan), share_owners);
            #[cfg(test)]
            super::super::chains::EMITTED_SCAN.set(true);
            if let Some(pair) = pair {
                scan.finish_pair(e, pair, charge, size);
            } else {
                scan.commit(e, ticks);
            }
            e.buf.bind(single);
        }
        let mut a = X64Asm::new(&mut e.buf);
        a.add_ri32(Gpr::Rsp, size);
        a.debit_record(charge);
        if let (Some(header), Some(scan)) = (repeat, scan.as_ref()) {
            scan.repeat(e, header);
        } else {
            a.mov_ri64(SCR0, VAL_ETAG_FALSE);
            e.store_gp(get.val, SCR0);
            X64Asm::new(&mut e.buf).jmp(done);
        }
        let mut a = X64Asm::new(&mut e.buf);
        a.buf.bind(miss);
        a.add_ri32(Gpr::Rsp, size);
        if let (Some(header), Some(scan), Some(initial)) =
            (repeat, scan.as_ref(), self.initial.as_ref())
            && e.scan_factory
                .is_some_and(|k| k.scanned && k.first == self.first)
            && let HirOp::GetById { ic, .. } = get.op
        {
            initial.emit(e, self, inputs, ic, scan, header);
        }
        e.clear_scan_factory();
        e.emit_inst(first)?;
        // @ref LLP 0032.002#2.4 — a successful repeat branches to the loop header. Only the
        // ordinary call returns here, so its following read can use the usual
        // adjacent property-and-truth lowering.
        let consumed = if repeat.is_some() && std::env::var_os("IBEX_JIT_NO_FLAG_READ").is_none() {
            0
        } else {
            e.emit_inst(get)?;
            1
        };
        e.buf.bind(done);
        #[cfg(test)]
        super::super::chains::EMITTED_FLAG.set(true);
        Ok(Some(consumed))
    }

    fn first_method(&self, e: &mut X64Emitter<'_>, obj: ValId, miss: Label, receiver_checked: bool) {
        if receiver_checked {
            // Both predecessor paths publish the complete tagged element. It remains a GC root.
            if let crate::lir::Loc::RootSlot(index) = e.lir.val_loc[obj.0 as usize] {
                X64Asm::new(&mut e.buf).mov_rm32(SCR0, crate::arch::x86_64::R_ROOTS, 8 * i32::from(index));
            } else {
                e.load_gp(SCR0, obj);
                X64Asm::new(&mut e.buf).mov32_rr(SCR0, SCR0);
            }
        } else {
            e.load_record_object(obj, miss);
        }
        guard_method_offset(&mut X64Asm::new(&mut e.buf), miss, self.receiver, self.target);
    }

    fn evaluate(
        &self,
        e: &mut X64Emitter<'_>,
        [obj, arg]: [ValId; 2],
        scalars: &Scalars,
        miss: Label,
        pass: Pass<'_>,
        share_owners: bool,
    ) {
        let [fp0, fp1] = e.buf.record_fp;
        let (code, next, unchanged) = match pass {
            Pass::First(_) => (self.code.as_slice(), None, false),
            Pass::Next(scan) => (self.code.as_slice(), Some(scan), false),
            Pass::Unchanged(steps) => (steps, None, true),
        };
        let enabled = self.optimize;
        let Kind::Forwarded(plan) = self.project.site.kind else {
            unreachable!()
        };
        let Inputs::Arithmetic(arithmetic) = plan.inputs else {
            unreachable!()
        };
        let Kind::Forwarded(fresh) = self.fresh.kind else {
            unreachable!()
        };
        let Inputs::Child(child) = fresh.inputs else {
            unreachable!()
        };
        let (path, nested) = if enabled && !unchanged {
            (
                constructor_prefix(code, arithmetic.path),
                constructor_prefix(code, child.path),
            )
        } else {
            (Vec::new(), Vec::new())
        };
        // @ref LLP 0032.002#2.4 — a second predicate without a shortcut
        // reloads the target from scratch even for stable global reads.
        let shared = if let Pass::First(scan) = pass
            && enabled
            && plan.wrapper.accepts_raw(None)
            && path.len() == arithmetic.path.iter().flatten().count()
            && std::env::var_os("IBEX_JIT_NO_PREDICATE_METHODS").is_none()
        {
            owners::methods(
                code,
                &path,
                &nested,
                self.project.site.layout.props,
                self.project.proto,
                self.project.method.0,
            )
            .filter(|&(_, target, _)| scan.is_none_or(|s| s.unchanged(target)))
        } else {
            None
        };
        let check_project = |a: &mut X64Asm<'_>| {
            load_constructor(a, arithmetic.path, &path, miss);
            plan.wrapper.raw(a, self.project.site.layout.id, None, miss);
            #[cfg(test)]
            if shared.is_some() {
                chains::EMITTED_PREDICATE_METHODS.set(true);
            }
            let target = shared.map(|(_, _, slot)| (slot, arithmetic.id));
            self.project.guard_layout(a, target, miss);
            if !scalars.ordered {
                self.project.guard_values(a, miss);
            }
        };

        // Each read in either constructor prefix already requires an ordinary
        // owner. Sibling reads of that same SSA value may use this requirement.
        let direct_owner = |from: i32| {
            path.iter()
                .chain(&nested)
                .any(|&dst| matches!(code[dst as usize / 8], Step::Read(p, ..) if p == from))
        };
        // Enable only when both the private store and the scan actually
        // emitted their invalidation edges. Replays always clear both words.
        let reuse = e
            .scan_factory
            .filter(|key| next.is_none() && key.scanned && key.first == self.first);
        let mut ready = None;
        let mut current = None;
        let mut delayed = None;
        for (i, &step) in code.iter().enumerate() {
            if next.is_some_and(|p| p.stable[i]) {
                continue;
            }
            let dst = i as i32 * 8;
            let previous = current.take();
            if shared.is_some_and(|(proto, target, _)| dst == proto || dst == target) {
                continue;
            }
            let reg = scalars.regs[i];
            let mut a = X64Asm::new(&mut e.buf);
            match step {
                Step::Receiver | Step::Argument => {
                    e.load_record_object(
                        if matches!(step, Step::Receiver) {
                            obj
                        } else {
                            arg
                        },
                        miss,
                    );
                }
                Step::Global => {
                    if let Some(key) = reuse {
                        #[cfg(test)]
                        chains::EMITTED_SCAN_FACTORY.set(true);
                        let fast = a.buf.new_label();
                        a.mov_rm32(SCR0, Gpr::Rbp, SCAN_OWNER);
                        a.mov_mr32(Gpr::Rsp, key.owner, SCR0);
                        a.test32_rr(SCR0, SCR0);
                        a.jcc(Cc::Ne, fast);
                        ready = Some(fast);
                    }
                    a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
                }
                Step::Method(from, method) => {
                    // @ref LLP 0032.002#2.4 — a private object operand is already
                    // a checked cage offset. No guest operation can replace it.
                    if previous != Some(from) {
                        a.mov_rm32(SCR0, Gpr::Rsp, from);
                    }
                    method.guard_offset(&mut a, miss);
                }
                Step::Read(from, field, exact) => {
                    if !share_owners || previous != Some(from) {
                        a.mov_rm32(SCR0, Gpr::Rsp, from);
                    }
                    let ordinary = (share_owners && direct_owner(from))
                        || enabled
                            && matches!(code[from as usize / 8], Step::Receiver | Step::Global);
                    if !ordinary && !path.contains(&dst) && !nested.contains(&dst) {
                        // Own fields on closures reside in their property object.
                        let direct = a.buf.new_label();
                        a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_CLOSURE);
                        a.jcc(Cc::Ne, direct);
                        a.mov_rm32_sib(
                            SCR0,
                            R_CAGE,
                            SCR0,
                            1,
                            offset_of!(ibex_heap::ClosureCell, props) as i32,
                        );
                        a.test32_rr(SCR0, SCR0);
                        a.jcc(Cc::E, miss);
                        a.buf.bind(direct);
                    }
                    if share_owners
                        && ordinary
                        && let Global::Inline(slot) = field
                        && owners::owner_covers(&code[..i], from, slot, exact)
                    {
                        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(slot.slot));
                        object(&mut a, SCR0, miss);
                    } else {
                        if let Some(cap) = exact {
                            a.movzx_rm16_sib(SCR1, R_CAGE, SCR0, 1, 2);
                            a.cmp32_ri(SCR1, cap as i32);
                            a.jcc(Cc::Ne, miss);
                        }
                        field.load_from(&mut a, R_CAGE, SCR0, SCR1, miss);
                    }
                }
                Step::Number(from, field) => {
                    if previous != Some(from) {
                        a.mov_rm32(SCR0, Gpr::Rsp, from);
                    }
                    // A receiver slot read already checked this shape and
                    // a capacity covering the requested numeric field.
                    let covered = enabled
                        && matches!(code[from as usize / 8], Step::Receiver)
                        && code[..i].iter().any(|step| {
                            matches!(
                                *step,
                                Step::Read(parent, Global::Inline(other), _)
                                    if parent == from && other.shape == field.shape
                                        && other.slot >= field.slot
                            )
                        });
                    if unchanged {
                        if let Some(check) = initial::numeric_guard(code, i, from, field) {
                            check.guard(&mut a, miss);
                        }
                    } else if !covered {
                        field.guard(&mut a, miss);
                    }
                    // The slot load consumes the owner before overwriting SCR0.
                    arithmetic::number(&mut a, SCR0, field.slot, reg.unwrap_or(fp0), miss);
                    if reg.is_none() {
                        a.movsd_mr(Gpr::Rsp, dst, fp0);
                    }
                }
                Step::Construct(ctor) if enabled => {
                    if let Some(join) = ready {
                        a.buf.bind(join);
                    }
                    delayed = Some(ctor);
                }
                Step::Construct(ctor) => self.constructor(&mut a, ctor, &nested, None, false, miss),
                Step::Project(target, args, holder) => {
                    let stable = |offset| next.is_some_and(|s| s.unchanged(offset));
                    if !stable(target) && shared.is_none() {
                        a.mov_rm32(SCR0, Gpr::Rsp, target);
                        guard_known_closure(&mut a, arithmetic.id, miss);
                    }
                    for (i, reg) in [SCR2, SCR3].into_iter().enumerate() {
                        let source = args[arithmetic.left ^ i];
                        if stable(source) {
                            a.mov_rm32(reg, Gpr::Rsp, source);
                            continue;
                        }
                        a.mov_rm32(SCR0, Gpr::Rsp, source);
                        ObjectSlot {
                            shape: arithmetic.shape,
                            slot: 2,
                        }
                        .guard(&mut a, miss);
                        a.mov32_rr(reg, SCR0);
                    }
                    if let Some([a0, a1, a2, _, _, _]) = scalars.fields {
                        arithmetic.fields(&mut a, [a0, a1, a2], miss);
                    } else {
                        arithmetic.calculate(&mut a, miss);
                    }
                    if !enabled {
                        check_project(&mut a);
                    }
                    // A second scan can reuse the unchanged holder's three scalar fields.
                    if !stable(holder) {
                        a.mov_rm32(SCR0, Gpr::Rsp, holder);
                        self.project.load_other_into(
                            &mut a,
                            miss,
                            scalars.fields.map(|[_, _, _, d, e, f]| [d, e, f]),
                        );
                    }
                }
                Step::Local(_) if scalars.fields.is_some() => {}
                Step::Local(offset) => {
                    if let Some(reg) = reg {
                        a.movsd_rm(reg, Gpr::Rbp, offset);
                    } else {
                        a.mov_rm64(SCR0, Gpr::Rbp, offset);
                        a.mov_mr64(Gpr::Rsp, dst, SCR0);
                    }
                }
                Step::Const(bits) => {
                    a.mov_ri64(SCR0, bits);
                    if let Some(reg) = reg {
                        a.movq_xmm_gpr(reg, SCR0);
                    } else {
                        a.mov_mr64(Gpr::Rsp, dst, SCR0);
                    }
                }
                Step::Binary(op, x, y) => {
                    let out = reg.unwrap_or(fp0);
                    let left = scalars.read(&mut a, x, out);
                    a.movaps_rr(out, left);
                    let right = scalars.read(&mut a, y, fp1);
                    match op {
                        NumBinOp::Add => a.addsd(out, right),
                        NumBinOp::Sub => a.subsd(out, right),
                        NumBinOp::Mul => a.mulsd(out, right),
                        NumBinOp::Div => a.divsd(out, right),
                        _ => unreachable!(),
                    }
                    if reg.is_none() {
                        a.movsd_mr(Gpr::Rsp, dst, out);
                    }
                }
                Step::Compare(op, x, y) => {
                    let (left, right) = if matches!(op, CmpOp::Lt | CmpOp::Le) {
                        (y, x)
                    } else {
                        (x, y)
                    };
                    let left = scalars.read(&mut a, left, fp0);
                    let right = scalars.read(&mut a, right, fp1);
                    let strict = matches!(op, CmpOp::Gt | CmpOp::Lt);
                    if unchanged {
                        a.ucomisd(left, right);
                        a.jcc(
                            match op {
                                CmpOp::Eq => Cc::E,
                                CmpOp::Gt | CmpOp::Lt => Cc::Be,
                                _ => Cc::B,
                            },
                            miss,
                        );
                    } else if scalars.ordered {
                        // @ref LLP 0032.002#2.4 — reversed UCOMISD sets carry
                        // for both a greater left operand and unordered inputs.
                        #[cfg(test)]
                        super::super::chains::EMITTED_ORDERED_PROJECT.set(true);
                        a.ucomisd(right, left);
                        a.jcc(if strict { Cc::B } else { Cc::Be }, miss);
                    } else {
                        // Without a projection, unordered compares false.
                        a.ucomisd(left, right);
                        a.jcc(if strict { Cc::A } else { Cc::Ae }, miss);
                    }
                }
            }
            if matches!(
                step,
                Step::Receiver | Step::Argument | Step::Global | Step::Read(..)
            ) {
                current = Some(dst);
                if unchanged
                    || !share_owners
                    || !owners::last_direct_read(code, i, [path.last(), nested.last()])
                {
                    X64Asm::new(&mut e.buf).mov_mr32(Gpr::Rsp, dst, SCR0);
                }
            }
        }
        let mut a = X64Asm::new(&mut e.buf);
        // The fresh record never supplies a value to the comparison.
        // Projection reads only checked numeric slots. A true comparison
        // or a failed assumption runs the original call without effects.
        // Both constructions must be valid before committing a false.
        if next.is_some() {
            if !scalars.ordered {
                self.project.guard_values(&mut a, miss);
            }
        } else if enabled && !unchanged {
            check_project(&mut a);
        }
        if let Some(ctor) = delayed {
            self.constructor(
                &mut a,
                ctor,
                &nested,
                Some(self.project.site),
                reuse.is_some(),
                miss,
            );
        }
    }

    fn constructor(
        &self,
        a: &mut X64Asm<'_>,
        ctor: i32,
        nested: &[i32],
        previous: Option<Site>,
        reuse: bool,
        miss: Label,
    ) {
        let site = self.fresh;
        let Kind::Forwarded(plan) = site.kind else {
            unreachable!()
        };
        let Inputs::Child(child) = plan.inputs else {
            unreachable!()
        };
        let checked = reuse.then(|| {
            let join = a.buf.new_label();
            a.mov_rm32(Rdi, Gpr::Rbp, SCAN_SHAPE);
            a.test32_rr(Rdi, Rdi);
            a.jcc(Cc::Ne, join);
            join
        });
        a.mov_rm32(SCR0, Gpr::Rsp, ctor);
        plan.wrapper.raw(a, site.layout.id, previous, miss);
        plan.wrapper
            .guard_after(a, site.module, site.layout, 0, previous, miss);
        child.guard(a, site, nested, None, miss);
        // The outer constructor adds its first field. Check each following
        // addition against the previous target shape and current epoch.
        a.mov_rm32(Rdi, Gpr::Rbp, OFF_TMP_OUT + 4);
        if let Some(join) = checked {
            a.buf.bind(join);
        }
        a.mov_rm64(SCR2, R_VM, VM_OFF_FUNCS as i32);
        a.mov_rm64(
            SCR2,
            SCR2,
            (self.target as usize * SIZE_FUNC_EXEC_META + FM_OFF_ICS) as i32,
        );
        Layout::transitions(a, miss, self.writes.map(i32::from), 1);
    }
}

#[test]
fn scalar_scratch_preserves_the_caller_and_live_operands() {
    let code = [
        Step::Const(1.0f64.to_bits()),
        Step::Const(2.0f64.to_bits()),
        Step::Binary(NumBinOp::Sub, 0, 8),
        Step::Binary(NumBinOp::Div, 16, 8),
        Step::Compare(CmpOp::Lt, 24, 0),
    ];
    let caller: Vec<_> = (0..ALLOC_FP.len() as u8).map(Loc::FpReg).collect();
    let n = caller.len();
    let [x, y, z] = [n - 3, n - 2, n - 1].map(|i| Some(ALLOC_FP[i]));
    // Both operands survive the subtraction. Only its output can
    // be destructively updated by the following division.
    assert_eq!(
        Scalars::assign(&code, &caller[..n - 3], [F_SCR0, F_SCR1]).regs,
        [x, y, z, z, None]
    );
    // With only two free registers both intermediate results spill.
    assert_eq!(
        Scalars::assign(&code, &caller[..n - 2], [F_SCR0, F_SCR1]).regs,
        [y, z, None, None, None]
    );
    assert_eq!(Scalars::assign(&code, &caller, [F_SCR0, F_SCR1]).regs, [None; 5]);
}

#[test]
fn shared_constructor_path_requires_matching_parent_and_capacity() {
    let root = Global::Inline(ObjectSlot { shape: 1, slot: 3 });
    let overflow = |cap| Global::Overflow {
        shape: 2,
        slot: 4,
        cap,
    };
    let code = [
        Step::Global,
        Step::Read(0, root, None),
        Step::Read(0, overflow(8), None),
        Step::Read(8, overflow(12), None),
    ];
    let path = |cap| [Some(root), Some(overflow(cap)), None, None];
    assert_eq!(constructor_prefix(&code, path(8)), vec![8]);
    assert_eq!(constructor_prefix(&code, path(12)), vec![8, 24]);
}

#[test]
fn false_record_arm_accepts_only_an_empty_forward_jump() {
    use crate::hir::{BlockId, ValueType};

    let mut h = HirFunction::new(0, 1, 1);
    let entry = h.new_block(0);
    let record = h.emit(entry, 0, ValueType::TAGGED_OBJECT, HirOp::EntryReg(0));
    let bridge = h.new_block(1);
    let tail = h.new_block(2);
    let value = h.emit(
        tail,
        2,
        ValueType::TAGGED_BOOL,
        HirOp::ConstTagged(VAL_ETAG_FALSE),
    );
    h.emit(
        tail,
        3,
        ValueType::VOID,
        HirOp::PutById {
            obj: record,
            val: value,
            atom: 2,
            ic: 0,
            deopt: 0,
        },
    );
    h.blocks[tail.0 as usize].term = Terminator::Return(record);
    let check = |h: &HirFunction, id: BlockId| finish(h, &h.blocks[id.0 as usize], record, 2);
    let jump = |target, args, is_backedge| Terminator::Jump {
        target,
        args,
        is_backedge,
    };
    assert_eq!(check(&h, tail), Some(0));
    for (term, expected) in [
        (jump(tail, vec![], false), Some(0)),
        (jump(tail, vec![], true), None),
        (jump(tail, vec![value], false), None),
        (jump(BlockId(u32::MAX), vec![], false), None),
    ] {
        h.blocks[bridge.0 as usize].term = term;
        assert_eq!(check(&h, bridge), expected);
    }
    h.blocks[bridge.0 as usize].term = jump(tail, vec![], false);
    h.emit(
        bridge,
        1,
        ValueType::VOID,
        HirOp::FuelCheck {
            target_pc: 0,
            deopt: 0,
        },
    );
    assert_eq!(check(&h, bridge), None);

    let join = h.new_block(4);
    h.blocks[join.0 as usize].term = Terminator::Return(record);
    h.blocks[tail.0 as usize].term = jump(BlockId(u32::MAX), vec![], false);
    assert_eq!(check(&h, tail), None);
    h.blocks[tail.0 as usize].term = jump(join, vec![], false);
    assert_eq!(check(&h, tail), Some(0));
    h.add_block_param(join, ValueType::TAGGED_OBJECT);
    assert_eq!(check(&h, tail), None);
    h.blocks[tail.0 as usize].term = Terminator::Return(record);
    h.add_block_param(tail, ValueType::TAGGED_OBJECT);
    assert_eq!(check(&h, tail), None);
}
