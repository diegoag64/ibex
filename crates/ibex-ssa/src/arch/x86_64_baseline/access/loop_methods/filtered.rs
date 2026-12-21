//! @ref LLP 0032.003#2.1 — compare two selections before a guarded append.
use super::*;
use crate::arch::x86_64_method::Method;
use crate::arch::x86_64_ring::{branch, live};
use crate::hir::{CmpOp, Terminator};
use crate::lir::Loc;
use ibex_value::SmallValue;

#[derive(Clone, Debug)]
pub(super) struct Plan {
    child: ObjectSlot,
    append: append::Append,
    receiver: ValId,
    arg: ValId,
    output: ValId,
    appended: ValId,
    choices: Vec<Arm>,
    mark: ObjectSlot,
    source: ObjectSlot,
    flag: u16,
    slots: i32,
    skipped: [ValId; 6],
    last: usize,
}

fn choices(a: Arm) -> Option<(Global, ObjectSlot, [u16; 2])> {
    let Leaf::Access(Read::Compare {
        global,
        rhs,
        equal,
        arms: Some(mut slots),
    }) = a.leaf
    else {
        return None;
    };
    if !equal {
        slots.swap(0, 1);
    }
    Some((global, rhs, slots))
}

// Follow only the two short-circuit successes of
// select().field == argument || selected.flag || ... .
fn predicate(
    vm: &Vm,
    module: u32,
    id: u32,
    ic: u8,
    mut read: Arm,
) -> Option<(Arm, ObjectSlot, ObjectSlot, i32)> {
    let shape = read.first.shape;
    let (global, rhs, [l, r]) = choices(read)?;
    let method = method_for_shape(vm, module, id, ic, shape)?;
    let (regs, body) = excluded::body(vm, module, method, 1)?;
    let [start, call, get, cmp, first, flag, second, .., ret] = &body[..] else {
        return None;
    };
    let Op::LoadThis(this) = start.op else {
        return None;
    };
    let Op::CallProp0 { obj, dst, ic, .. } = call.op else {
        return None;
    };
    let Op::GetById {
        obj: base,
        dst: val,
        ic: field,
        ..
    } = get.op
    else {
        return None;
    };
    let Op::Eq { a, b: 0, dst: cond } = cmp.op else {
        return None;
    };
    let Op::GetById {
        obj: again,
        dst: alt,
        ic: other,
        ..
    } = flag.op
    else {
        return None;
    };
    if this == 0
        || dst == 0
        || val == 0
        || obj != this
        || base != dst
        || a != val
        || dst == val
        || dst == cond
        || !matches!(first.op, Op::JTrue { cond: r, target }
            if r == cond && (target == second.pc || target == ret.pc))
        || again != dst
        || alt != cond
        || second.op
            != (Op::JTrue {
                cond,
                target: ret.pc,
            })
        || ret.op != Op::Ret(cond)
    {
        return None;
    }
    let source = ObjectSlot::own(vm, module, method, field)?;
    let flag = ObjectSlot::own(vm, module, method, other)?;
    if source.shape != flag.shape {
        return None;
    }
    let input = arm(
        vm,
        module,
        method_for_shape(vm, module, method, ic, shape)?,
        shape,
    )?;
    if read.first != input.first || choices(input)? != (global, rhs, [r, l]) {
        return None;
    }
    read.limit = read.limit.max(input.limit);
    Some((read, source, flag, regs + i32::from(input.regs)))
}

fn forwarded(vm: &Vm, module: u32, id: u32, ic: u8) -> Option<(ObjectSlot, append::Append, i32)> {
    let IcHint::ProtoJsMethod {
        recv_shape_id,
        fn_id,
        proto_hops: 1,
        ..
    } = ObjectSlot::hint(vm, module, id, ic)?
    else {
        return None;
    };
    let (regs, code) = excluded::body(vm, module, fn_id, 1)?;
    let (child, _, next) = append::wrapper(vm, module, fn_id, &code)?;
    if child.shape != recv_shape_id {
        return None;
    }
    let IcHint::ProtoJsMethod {
        recv_shape_id,
        fn_id,
        proto_hops: 1,
        ..
    } = ObjectSlot::hint(vm, module, fn_id, next)?
    else {
        return None;
    };
    let (nested, _) = excluded::body(vm, module, fn_id, 1)?;
    Some((
        child,
        append::Append::select(vm, module, fn_id, recv_shape_id)?,
        regs + nested,
    ))
}

pub(super) fn attach(vm: &Vm, module: u32, hir: &HirFunction, sites: &mut [Site]) {
    if !sites
        .iter()
        .flat_map(|s| &s.arms)
        .any(|a| matches!(a.leaf, Leaf::Pop(_)))
        || std::env::var_os("IBEX_JIT_NO_FILTERED_APPEND").is_some()
    {
        return;
    }
    for i in 0..sites.len() {
        if let Some(p) = select(vm, module, hir, sites, i) {
            sites[i].filtered = Some(Box::new(p));
            return;
        }
    }
}

fn select(vm: &Vm, module: u32, h: &HirFunction, sites: &[Site], i: usize) -> Option<Plan> {
    let site = &sites[i];
    let HirOp::CallProp {
        obj,
        atom,
        ref args,
        ..
    } = h.inst(site.result).op
    else {
        return None;
    };
    if !args.is_empty()
        || !site.arms.iter().any(|a| choices(*a).is_some())
        || !sites
            .iter()
            .any(|s| s.result == obj && s.arms.iter().any(|a| matches!(a.leaf, Leaf::Pop(_))))
    {
        return None;
    }
    let block = h
        .blocks
        .iter()
        .find(|b| b.insts.contains(&h.inst(site.result).id))?;
    let mut it = live(h, block);
    it.find(|ins| ins.val == site.result)?;
    let guard = it.next()?;
    let load = it.next()?;
    let cmp = it.next()?;
    let HirOp::GuardObjShape {
        val,
        shape_id,
        min_inline_cap,
        ..
    } = guard.op
    else {
        return None;
    };
    let HirOp::LoadObjSlotF64 {
        obj: target, slot, ..
    } = load.op
    else {
        return None;
    };
    let HirOp::F64Cmp {
        op: CmpOp::Neq,
        a,
        b,
    } = cmp.op
    else {
        return None;
    };
    if it.next().is_some()
        || val != site.result
        || target != guard.val
        || a != load.val
        || slot >= min_inline_cap
    {
        return None;
    }
    let (middle, _) = branch(h, block, cmp)?;
    let test = &h.blocks[middle];
    let mut it = live(h, test);
    let pred = it.next()?;
    let cond = it.next()?;
    let HirOp::CallProp {
        obj: base,
        ic,
        ref args,
        ..
    } = pred.op
    else {
        return None;
    };
    let [arg] = args[..] else { return None };
    if it.next().is_some()
        || base != obj
        || !matches!(cond.op,HirOp::ToTruthy(v) if v==pred.val)
        || !live(h, block)
            .take_while(|ins| ins.val != site.result)
            .any(|ins| ins.val == arg)
        || !matches!(h.inst(arg).op,HirOp::BoxF64(v) if v==b)
    {
        return None;
    }
    let (last, _) = branch(h, test, cond)?;
    let then = &h.blocks[last];
    if middle <= block.id.0 as usize
        || last <= middle
        || test.preds != [block.id]
        || then.preds != [test.id]
    {
        return None;
    }
    let mut it = live(h, then);
    let push = it.next()?;
    let read = it.next()?;
    let HirOp::CallProp {
        obj: receiver,
        ic: add,
        ref args,
        ..
    } = push.op
    else {
        return None;
    };
    if args.as_slice() != [obj]
        || !matches!(&read.op,HirOp::CallProp{obj:base,atom:key,args,..} if *base==obj && *key==atom && args.is_empty())
    {
        return None;
    }
    sites
        .iter()
        .find(|s| s.result == read.val && s.epoch == site.epoch)?;
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let bytes = view.function_code(&view.function_meta(h.fn_id)?)?;
    if !distinct_inline_caches(bytes, &decode_all(bytes).ok()?) {
        return None;
    }
    let (child, append, mut slots) = forwarded(vm, module, h.fn_id, add)?;
    // Only the two complementary selector arms have to share field locations.
    let mut arms = Vec::new();
    let mut fields = None;
    for &arm in &site.arms {
        if arms.len() < 2
            && let Some((checked, source, flag, regs)) = predicate(vm, module, h.fn_id, ic, arm)
            && fields.is_none_or(|pair| pair == (source, flag))
        {
            fields = Some((source, flag));
            arms.push(checked);
            slots = slots.max(regs).max(i32::from(arm.regs));
        }
    }
    let (source, flag) = fields?;
    Some(Plan {
        child,
        append,
        receiver,
        arg,
        output: read.val,
        appended: push.val,
        choices: arms,
        mark: ObjectSlot {
            shape: shape_id,
            slot,
        },
        source,
        flag: flag.slot,
        slots,
        skipped: [
            site.result,
            guard.val,
            load.val,
            cmp.val,
            pred.val,
            cond.val,
        ],
        last,
    })
}

// Both conditional moves must consume the original comparison flags.
// The complementary offset can stay in call scratch until a miss.
pub(super) fn retain_both(a: &mut X64Asm<'_>, cc: Cc, miss: Label) {
    a.mov32_rr(SCR3, SCR1);
    a.cmov32(cc, SCR3, SCR0);
    a.cmov32(cc, SCR0, SCR1);
    object(a, SCR3, miss);
    a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR3);
    object(a, SCR0, miss);
}

// @ref LLP 0032.003#2.1 — the accepted member already passed the
// selector's receiver, capacity and integer checks. Only the exact
// previous assignment can prove the next complementary predicate.
#[derive(Clone, Copy)]
struct Forwarded {
    entry: Label,
    field: ObjectSlot,
    slots: [u16; 2],
}

// A branch here lets dependent field reads start without waiting for
// two conditional moves. Both paths use the same validated inline slots.
fn read_pair(a: &mut X64Asm<'_>, [left, right]: [u16; 2]) {
    let other = a.buf.new_label();
    let done = a.buf.new_label();
    a.jcc(Cc::Ne, other);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, offset_of(right));
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(left));
    a.buf.bind(done);
    debug_assert_eq!(a.buf.active, Section::Hot);
    a.buf.set_section(Section::Far);
    a.buf.bind(other);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, offset_of(left));
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(right));
    a.jmp(done);
    a.buf.set_section(Section::Hot);
}

impl Plan {
    fn forwarded(&self, a: &mut X64Asm<'_>, tail: &Tail, miss: Label) -> Option<Forwarded> {
        if !filter_facts() || self.mark != self.source || a.buf.active != Section::Hot {
            return None;
        }
        let (g, rhs, field) = tail.method.excluded?.operand()?;
        let arm = self.choices.iter().find(|arm| arm.first == field)?;
        if arm.limit > field.slot {
            return None;
        }
        let (_, _, slots) = choices(*arm)?;
        // disjoint() proved the current predicate and its global operand
        // cannot be changed by this stamp. Use only the high scratch words.
        stores::save_operand(a, g, rhs, BACKING + 4, miss);
        // Array and backing identities exclude changes by the other push.
        // Every successful pop shortens both lengths. The only possible
        // push here is paired with an immediate pop and changes neither.
        a.mov_rm32(SCR0, Gpr::Rbp, SOURCE);
        a.cmp_rm32(SCR0, Gpr::Rbp, DEST);
        a.jcc(Cc::E, miss);
        region::array_header(a, miss);
        a.and32_ri(SCR1, 0xffff_0000 | C_FLAG_FROZEN);
        a.cmp32_ri(SCR1, (ibex_heap::ElementsKind::PackedValues as i32) << 16);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, ARR_OFF_STORAGE as i32);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, miss);
        a.cmp_rm32(SCR1, Gpr::Rbp, BACKING);
        a.jcc(Cc::E, miss);
        a.cmp_rm_sib(false, SCR2, R_CAGE, SCR1, SVA_OFF_LEN as i32);
        a.jcc(Cc::A, miss);
        a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 4, SCR1);
        #[cfg(test)]
        FORWARDED.set(true);
        Some(Forwarded {
            entry: a.buf.new_label(),
            field,
            slots,
        })
    }

    fn check_mark(&self, a: &mut X64Asm<'_>, miss: Label) {
        self.mark.guard(a, miss);
        a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT, SCR0);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, offset_of(self.mark.slot));
        tagged_int(a, SCR2, miss);
        a.cmp32_rr(SCR2, Rdi);
        a.jcc(Cc::E, miss);
    }

    // All guards precede the only effect. Selectors read object slots and
    // integer globals, none of which a packed backing write can change.
    fn compare(&self, a: &mut X64Asm<'_>, miss: Label, cached: bool, repeat: Option<Forwarded>) {
        let selected = a.buf.new_label();
        for (i, &arm) in self.choices.iter().enumerate() {
            let next = (i + 1 < self.choices.len()).then(|| a.buf.new_label());
            if let Some(next) = next {
                a.cmp32_mi_sib(R_CAGE, SCR0, 4, arm.first.shape as i32);
                a.jcc(Cc::Ne, next);
            }
            if cached {
                // Both selections use the same validated global operand.
                let (_, _, [l, r]) = choices(arm).unwrap();
                ObjectSlot {
                    slot: arm.limit,
                    ..arm.first
                }
                .guard(a, miss);
                a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, offset_of(arm.first.slot));
                tagged_int(a, SCR3, miss);
                a.cmp_rm32(SCR3, Gpr::Rbp, DEST + 4);
                if repeat.is_some() {
                    read_pair(a, [l, r]);
                    object(a, SCR3, miss);
                    a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR3);
                    object(a, SCR0, miss);
                } else {
                    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, offset_of(l));
                    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(r));
                    retain_both(a, Cc::E, miss);
                }
            } else {
                arm.emit(a, miss, true, None);
            }
            if let Some(next) = next {
                a.jmp(selected);
                a.buf.bind(next);
            }
        }
        let accepted = a.buf.new_label();
        if let Some(repeat) = repeat {
            a.jmp(selected);
            a.buf.bind(repeat.entry);
            a.cmp_rm32(SCR3, Gpr::Rbp, DEST + 4);
            read_pair(a, repeat.slots);
            // The input must be precisely the ordinary record just stamped
            // with RDI. On failure the new item is already rooted.
            a.cmp_rm32(SCR3, Gpr::Rbp, OFF_TMP_OUT);
            a.jcc(Cc::Ne, miss);
            object(a, SCR0, miss);
            self.check_mark(a, miss);
            a.jmp(accepted);
        }
        a.buf.bind(selected);
        self.check_mark(a, miss);
        a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT - 8);
        ObjectSlot {
            slot: self.source.slot.max(self.flag),
            ..self.source
        }
        .guard(a, miss);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, offset_of(self.source.slot));
        tagged_int(a, SCR2, miss);
        a.cmp32_rr(SCR2, Rdi);
        a.jcc(Cc::E, accepted);
        a.cmp32_mi_sib(
            R_CAGE,
            SCR0,
            offset_of(self.flag),
            SmallValue::TRUE.0 as i32,
        );
        a.jcc(Cc::Ne, miss);
        a.buf.bind(accepted);
    }

    fn backing(&self, a: &mut X64Asm<'_>, miss: Label) {
        forward::untag_object(a, miss);
        self.child.read(a, miss);
        self.append.guard_backing(a, false, miss);
    }

    fn push(&self, a: &mut X64Asm<'_>, miss: Label) {
        a.mov_rm32_sib(SCR0, R_CAGE, SCR3, 1, 4);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 4);
        a.cmp32_rr(SCR0, SCR1);
        a.jcc(Cc::Ae, miss);
        a.cmp_rm_sib(false, SCR0, R_CAGE, SCR2, SVA_OFF_LEN as i32);
        a.jcc(Cc::Ne, miss);
        a.add_rr(SCR2, R_CAGE);
        a.mov_mr32_sib(SCR2, SCR0, 4, SVA_OFF_DATA as i32, Rdi);
        a.add_ri32(SCR0, 1);
        a.mov_mr32(SCR2, SVA_OFF_LEN as i32, SCR0);
        a.mov_mr32_sib(R_CAGE, SCR3, 1, 4, SCR0);
    }
}

// @ref LLP 0032.003#2.1 — the next length test and pop must use
// the same field. Nothing on the taken edge consumes a parallel move.
pub(super) struct Repeat {
    pub(super) queue: ValId,
    item: ValId,
    pub(super) pop: Arm,
    pub(super) regs: i32,
}

impl Repeat {
    pub(super) fn select(
        e: &X64Emitter<'_>,
        selector: ValId,
        epoch: u32,
        arg: Option<ValId>,
        item: ValId,
        queue: ValId,
        target: usize,
    ) -> Option<Self> {
        let h = e.hir;
        let head = &h.blocks[target];
        let Terminator::Branch {
            cond,
            then_bb,
            then_backedge: true,
            ..
        } = head.term
        else {
            return None;
        };
        let body = &h.blocks[then_bb.0 as usize];
        let mut it = live(h, head);
        let size = it.next()?;
        let number = it.next()?;
        let cmp = it.next()?;
        let mut before = live(h, body);
        if it.next().is_some()
            || !matches!(&size.op,HirOp::CallProp{obj,args,..} if *obj==queue && args.is_empty())
            || !matches!(number.op,HirOp::GuardNum{val,..} if val==size.val)
            || cmp.val != cond
            || !matches!(cmp.op,HirOp::F64Cmp{op:CmpOp::Gt,a,b} if a==number.val && matches!(h.inst(b).op,HirOp::ConstF64(0)))
            || !matches!(e.lir.val_loc[queue.0 as usize], Loc::RootSlot(_))
            || (arg.is_some() && Some(before.next()?.val) != arg)
            || before.next()?.val != item
            || before.next()?.val != selector
            || !matches!(&h.inst(item).op,HirOp::CallProp{obj,args,..} if *obj==queue && args.is_empty())
            || [size.val, number.val, cmp.val]
                .iter()
                .any(|v| e.lir.block_live_in[then_bb.0 as usize].contains(v))
            || body.params.iter().any(|v| {
                e.val_inst_deopt_uses[v.0 as usize] != 0 || e.val_term_uses[v.0 as usize] != 0
            })
            || arg
                .iter()
                .chain([item].iter())
                .any(|v| e.lir.block_live_in[target].contains(v))
        {
            return None;
        }
        let methods = &e.lir.loop_methods;
        let pop = *methods
            .iter()
            .find(|s| s.result == item && s.epoch == epoch)?
            .arms
            .iter()
            .find(|a| matches!(a.leaf, Leaf::Pop(_)))?;
        let (regs, None) = methods
            .iter()
            .find_map(|s| s.queue_method(size.val, pop.first, epoch))?
        else {
            return None;
        };
        Some(Self {
            queue,
            item,
            pop,
            regs: i32::from(regs.max(pop.regs)),
        })
    }
}

// No guest call, allocation or safepoint separates iterations. The
// loop uses three unused argument slots until it resumes ordinary code.
const SOURCE: i32 = OFF_TMP_OUT - 16;
const DEST: i32 = OFF_TMP_OUT - 24;
const BACKING: i32 = OFF_TMP_OUT - 32;

struct Tail {
    repeat: Repeat,
    forward: bool,
    method: Method,
    owner: ValId,
    target: usize,
}

impl Plan {
    fn tail(&self, e: &X64Emitter<'_>, site: &Site, obj: ValId) -> Option<Tail> {
        if std::env::var_os("IBEX_JIT_NO_FILTER_TAIL").is_some() {
            return None;
        }
        let h = e.hir;
        let b = &h.blocks[self.last];
        let Terminator::Jump {
            target,
            ref args,
            is_backedge: false,
        } = b.term
        else {
            return None;
        };
        let target = target.0 as usize;
        let mut it = live(h, b);
        let push = it.next()?;
        let read = it.next()?;
        let guard = it.next()?;
        let store = it.next()?;
        let lookup = it.next()?;
        let again = it.next()?;
        let call = it.next()?;
        let HirOp::Call {
            callee,
            this_val: owner,
            args: ref arguments,
            ..
        } = call.op
        else {
            return None;
        };
        let HirOp::CallProp { atom, .. } = read.op else {
            return None;
        };
        let method = *e
            .lir
            .methods
            .iter()
            .find(|m| m.result == call.val && m.shape != 0)?;
        let scan = method.excluded?;
        let shape = self.mark.shape;
        let seen = &e.lir.block_live_in[target];
        if it.next().is_some()
            || !args.is_empty()
            || !h.blocks[target].params.is_empty()
            || self.skipped.iter().any(|v| seen.contains(v))
            || live(h, b).any(|i| seen.contains(&i.val))
            || push.val != self.appended
            || read.val != self.output
            || !matches!(guard.op,HirOp::GuardObjShape {val,shape_id,min_inline_cap,..} if val==read.val && shape_id==shape && Some(min_inline_cap)==self.mark.slot.checked_add(1))
            || !matches!(store.op,HirOp::StoreObjSlot {obj,slot,val,..} if obj==guard.val && slot==self.mark.slot && val==self.arg)
            || !matches!(lookup.op,HirOp::GetById {obj,..} if obj==owner && lookup.val==callee)
            || !matches!(&again.op,HirOp::CallProp{obj:base,atom:key,args,..} if *base==obj && *key==atom && args.is_empty())
            || !e
                .lir
                .loop_methods
                .iter()
                .any(|s| s.result == again.val && s.epoch == site.epoch)
            || arguments.len() != 2
            || arguments[0] != again.val
            || !matches!(e.lir.val_loc[owner.0 as usize], Loc::RootSlot(_))
            || !e.lir.block_live_in[self.last].contains(&owner)
            || h.overflow_caps.contains_key(&shape)
            || [self.receiver, owner].contains(&obj)
            || method.epoch != site.epoch
            || method.shape == shape
            || scan.omitted.shape != shape
            || !scan.disjoint(shape)
            || [scan.omitted.slot, scan.list.slot].contains(&self.mark.slot)
        {
            return None;
        }
        // The write changes a checked integer into another integer. It
        // cannot overwrite a checked object link. Rule out the remaining
        // selector and filter reads by shape and slot.
        for &arm in &self.choices {
            let (g, r, _) = choices(arm)?;
            let global = match g {
                Global::Inline(field) => field.shape,
                Global::Overflow { shape, .. } => shape,
            };
            if [global, r.shape, arm.first.shape].contains(&shape) {
                return None;
            }
        }
        let repeat = Repeat::select(
            e,
            site.result,
            site.epoch,
            Some(self.arg),
            obj,
            arguments[1],
            target,
        )?;
        Some(Tail {
            forward: scan
                .append
                .is_some_and(|a| e.buf.loop_records && a.field == repeat.pop.first),
            repeat,
            method,
            owner,
            target,
        })
    }
}

impl Tail {
    // Both array links and the filter method remain stable through
    // integer writes and in-place changes to packed storage. Always
    // reload the lengths. The two wrappers may share an array.
    fn guard(&self, e: &mut X64Emitter<'_>, p: &Plan, miss: Label) {
        e.load_gp(SCR0, self.owner);
        let mut a = X64Asm::new(&mut e.buf);
        self.method.guard(&mut a, miss, false);
        a.cmp32_mi(R_VM, VM_OFF_CUR_MODULE_ID as i32, self.method.module as i32);
        a.jcc(Cc::Ne, miss);
        e.load_gp(SCR0, p.receiver);
        let mut a = X64Asm::new(&mut e.buf);
        p.backing(&mut a, miss);
        a.mov_mr32(Gpr::Rbp, DEST, SCR3);
        a.mov_mr32(Gpr::Rbp, BACKING, SCR2);
        e.load_gp(SCR0, self.repeat.queue);
        let mut a = X64Asm::new(&mut e.buf);
        forward::untag_object(&mut a, miss);
        self.repeat.pop.first.read(&mut a, miss);
        forward::loaded_array_prototype(&mut a, miss);
        if self.forward {
            // The high half is zero until the first accepted element.
            a.mov_mr64(Gpr::Rbp, SOURCE, SCR0);
        } else {
            a.mov_mr32(Gpr::Rbp, SOURCE, SCR0);
        }
        a.mov32_rr(SCR0, SCR2);
        let Leaf::Pop(method) = self.repeat.pop.leaf else {
            unreachable!()
        };
        method.read(&mut a, miss);
        crate::arch::x86_64_call::guard_known_native(&mut a, BuiltinId::ArrayPop as u32, miss);
    }

    fn forward_item(
        &self,
        e: &mut X64Emitter<'_>,
        plan: append::Append,
        mark: u16,
        miss: Label,
        known: Label,
        repeat: Option<Forwarded>,
    ) {
        let mut a = X64Asm::new(&mut e.buf);
        let ready = a.buf.new_label();
        a.cmp32_mi(Gpr::Rbp, SOURCE + 4, 0);
        a.jcc(Cc::Ne, ready);
        e.load_gp(SCR0, self.repeat.queue);
        let mut a = X64Asm::new(&mut e.buf);
        // @ref LLP 0032.003#2.1 — the filtered append and the
        // following pop use this same field. Require exact empty
        // state and no alias with the other array or its backing.
        plan.guard_backing(&mut a, true, miss);
        a.cmp_rm32(SCR3, Gpr::Rbp, DEST);
        a.jcc(Cc::E, miss);
        a.cmp_rm32(SCR2, Gpr::Rbp, BACKING);
        a.jcc(Cc::E, miss);
        a.cmp32_mi_sib(R_CAGE, SCR2, 4, 0);
        a.jcc(Cc::E, miss);
        a.cmp32_mi_sib(R_CAGE, SCR2, SVA_OFF_LEN as i32, 0);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi_sib(R_CAGE, SCR2, SVA_OFF_DATA as i32, SV_EMPTY_BITS as i32);
        a.jcc(Cc::Ne, miss);
        // A filtered append to the empty queue, size test, backedge
        // and pop cost 13 ticks above the seven already selected.
        // Neither queue cell nor either length changes in the end.
        a.mov_mr32(Gpr::Rbp, SOURCE + 4, SCR2);
        a.buf.bind(ready);
        a.mov_rm32(SCR2, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.cmp32_ri(SCR2, 37);
        a.jcc(Cc::Be, miss);
        a.sub_ri32(SCR2, 20);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR2);
        a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        a.mov_rm32(SCR1, Gpr::Rbp, OFF_TMP_OUT - 8);
        a.mov_mr32_sib(R_CAGE, SCR0, 1, offset_of(mark), SCR1);
        a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, Rdi);
        e.store_gp(self.repeat.item, SCR0);
        let mut a = X64Asm::new(&mut e.buf);
        a.mov32_rr(SCR0, Rdi);
        a.mov_rm32(Rdi, Gpr::Rbp, OFF_TMP_OUT - 8);
        if let Some(repeat) = repeat {
            a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, offset_of(repeat.field.slot));
            a.jmp(repeat.entry);
        } else {
            a.jmp(known);
        }
    }

    // The append has already happened. A miss publishes both normal
    // results and restarts at the guard before the integer assignment.
    fn finish(
        &self,
        e: &mut X64Emitter<'_>,
        p: &Plan,
        again: Label,
        known: Label,
        repeat: Option<Forwarded>,
    ) {
        #[cfg(test)]
        TAIL.set(true);
        let miss = e.buf.new_label();
        let done = e.buf.new_label();
        let scan = self.method.excluded.unwrap();
        let mut a = X64Asm::new(&mut e.buf);
        a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        let slot = scan.omitted.slot.max(scan.list.slot);
        if !a.buf.loop_records || slot > p.mark.slot {
            ObjectSlot { slot, ..scan.list }.guard(&mut a, miss);
        }
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
        a.jcc(Cc::Ne, miss);
        let accepted = scan.append.map(|plan| (plan, a.buf.new_label()));
        scan.test(
            &mut a,
            miss,
            done,
            accepted.map_or(miss, |(_, l)| l),
            None,
            repeat.map(|_| excluded::Proof::Operand(BACKING + 4)),
        );
        if let Some((append, label)) = accepted {
            e.buf.bind(label);
            if self.forward {
                self.forward_item(e, append, p.mark.slot, miss, known, repeat);
            } else {
                e.load_gp(SCR0, self.repeat.queue);
                let mut a = X64Asm::new(&mut e.buf);
                excluded::push_into_empty(&mut a, append, miss);
                a.mov_ri32(SCR2, 10);
            }
        }
        let mut a = X64Asm::new(&mut e.buf);
        // No failing check separates the optional insertion and the
        // store. Debit the six entries, repeated selector and actual
        // filter cost. The ordinary header owns the final size check.
        a.buf.bind(done);
        a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        a.mov_rm32(SCR1, Gpr::Rbp, OFF_TMP_OUT - 8);
        a.mov_mr32_sib(R_CAGE, SCR0, 1, offset_of(p.mark.slot), SCR1);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub32_rr(SCR0, SCR2);
        a.sub_ri32(SCR0, 7);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        let stop = e.bb_labels[self.target];
        a.cmp32_ri(SCR0, 20);
        a.jcc(Cc::Be, stop);
        // Three more ticks cover size, taken backedge and pop. Keep
        // seventeen ticks and a spare for another complete iteration.
        a.mov_rm32(SCR0, Gpr::Rbp, SOURCE);
        if repeat.is_some() {
            a.mov_rm32(SCR1, Gpr::Rbp, OFF_TMP_OUT - 4);
            a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, 4);
            a.test32_rr(SCR2, SCR2);
            a.jcc(Cc::E, stop);
            a.add_rr(SCR1, R_CAGE);
            a.add_ri32(SCR2, -1);
            a.mov_rm32_sib(SCR3, SCR1, SCR2, 4, SVA_OFF_DATA as i32);
            object(&mut a, SCR3, stop);
            a.mov_mr32_sib(R_CAGE, SCR0, 1, 4, SCR2);
            a.mov_mr32(SCR1, SVA_OFF_LEN as i32, SCR2);
            a.mov_ri32(SCR0, SV_EMPTY_BITS as i32);
            a.mov_mr32_sib(SCR1, SCR2, 4, SVA_OFF_DATA as i32, SCR0);
            a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
            a.or_rr(SCR0, SCR3);
        } else {
            region::array_header(&mut a, stop);
            region::pop::pop_value(&mut a, stop);
        }
        e.store_gp(self.repeat.item, SCR0);
        let mut a = X64Asm::new(&mut e.buf);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR0, 3);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        a.mov_rm32(Rdi, Gpr::Rbp, OFF_TMP_OUT - 8);
        if repeat.is_some() {
            a.mov32_rr(SCR0, SCR3);
            a.jmp(known);
        } else {
            a.jmp(again);
        }
        a.buf.bind(miss);
    }
}

impl X64Emitter<'_> {
    pub(super) fn try_filtered(&mut self, site: &Site, obj: ValId, p: &Plan) {
        if self.forwarded_result.is_some()
            || self.early_update.is_some()
            || !self.lir.record_chains.is_empty()
            || self.lir.block_live_in[p.last]
                .iter()
                .any(|v| p.skipped.contains(v))
            || !matches!(self.lir.val_loc[p.arg.0 as usize], Loc::GpReg(_))
            || !matches!(self.lir.val_loc[obj.0 as usize], Loc::RootSlot(_))
            || !matches!(self.lir.val_loc[p.receiver.0 as usize], Loc::RootSlot(_))
        {
            return;
        }
        #[cfg(test)]
        EMITTED.set(true);
        let miss = self.buf.new_label();
        // The slow calls keep their existing frame and replay state. Only
        // a committed append may join after the second selector.
        let done = self.read_continuation(p.output);
        let tail = p.tail(self, site, obj);
        let mut a = X64Asm::new(&mut self.buf);
        // Two selectors, a predicate with its own selector, two append wrappers.
        a.cmp32_mi(
            R_VM,
            VM_OFF_FUEL_BUDGET_LEFT as i32,
            if tail.is_some() { 17 } else { 6 },
        );
        a.jcc(Cc::Be, miss);
        a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, site.epoch as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm64(SCR2, R_FP, FP_OFF_REGS as i32);
        guard_frames(
            &mut a,
            miss,
            3,
            tail.as_ref().map_or(p.slots, |t| {
                p.slots
                    .max(t.method.excluded.unwrap().slots)
                    .max(t.repeat.regs)
            }),
            SCR2,
        );
        if let Some(t) = &tail {
            t.guard(self, p, miss);
        }
        // The tail proves that the integer assignment cannot touch the
        // global or its child. DEST uses only its low word for the array.
        let cached = if tail.is_some()
            && std::env::var_os("IBEX_JIT_NO_LIST_WALK").is_none()
            && let Some((g, rhs, _)) = p.choices.first().copied().and_then(choices)
            && p.choices
                .iter()
                .all(|&arm| choices(arm).is_some_and(|(h, r, _)| (g, rhs) == (h, r)))
        {
            stores::save_operand(&mut X64Asm::new(&mut self.buf), g, rhs, DEST + 4, miss);
            true
        } else {
            false
        };
        let repeat = tail
            .as_ref()
            .filter(|t| t.forward && cached)
            .and_then(|t| p.forwarded(&mut X64Asm::new(&mut self.buf), t, miss));
        self.load_gp(SCR0, p.arg);
        crate::arch::x86_64_vm_stubs::pack_number(&mut X64Asm::new(&mut self.buf), Rdi, miss);
        let again = self.buf.new_label();
        self.buf.bind(again);
        self.load_gp(SCR0, obj);
        let mut a = X64Asm::new(&mut self.buf);
        forward::untag_object(&mut a, miss);
        let known = a.buf.new_label();
        a.buf.bind(known);
        p.compare(&mut a, miss, cached, repeat);
        if tail.is_some() {
            a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, Rdi);
        }
        // The initial tag and layout checks proved that this rooted
        // argument packs to its low word. No safepoint has intervened.
        self.load_gp(Rdi, obj);
        if tail.is_some() {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rm32(SCR3, Gpr::Rbp, DEST);
            a.mov_rm32(SCR2, Gpr::Rbp, BACKING);
        } else {
            self.load_gp(SCR0, p.receiver);
            p.backing(&mut X64Asm::new(&mut self.buf), miss);
        }
        let mut a = X64Asm::new(&mut self.buf);
        p.push(&mut a, miss);
        if let Some(t) = tail {
            t.finish(self, p, again, known, repeat);
        }
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR0, 6);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
        self.store_gp(p.appended, SCR0);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        self.store_gp(p.output, SCR0);
        let mut a = X64Asm::new(&mut self.buf);
        a.jmp(done);
        a.buf.bind(miss);
    }
}

#[cfg(test)]
thread_local! {
    static FORWARDED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TAIL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn filtered_append_rechecks_both_selectors_and_resumes_after_the_pop() {
    EMITTED.set(false);
    let source = r#"
        var modes={active:1}, calls=0;
        function Stack(){this.data=[]}
        Stack.prototype.size=function(){return this.data.length};
        Stack.prototype.take=function(){return this.data.pop()};
        Stack.prototype.add=function(x){this.data.push(x)};
        function Log(){this.events=new Stack()}
        Log.prototype.put=function(x){this.events.add(x)};
        function Side(){this.id=0;this.ready=true;this.backup=false}
        function Turn(dir){this.left=new Side;this.right=new Side;this.dir=dir;}
        Turn.prototype.incoming=function(){return this.dir==modes.active?this.left:this.right};
        Turn.prototype.outgoing=function(){return this.dir==modes.active?this.right:this.left};
        Turn.prototype.ok=function(n){var s=this.incoming();return s.id==n||s.ready||s.backup};
        function Counter(){this.id=0}
        Counter.prototype.next=function(){return ++this.id};
        Counter.prototype.move=function move(q,log) {
            var n=this.next();
            while(q.size()>0) {
                var x=q.take();
                if(x.outgoing().id!=n && x.ok(n)){
                    log.put(x);
                    x.outgoing().id=n;
                    calls+=x.outgoing().id;
                }
            }
        };
        var q=new Stack, a=new Turn(1), b=new Turn(-1), c=new Counter, log=new Log;
        for(var i=1;i<=16;i++){
            a.left.id=i;
            q.data.push(a,b);
            c.move(q,log);
        }
        var saved=log.events;
        CHANGE
        q.data.push(a,b);
        try { c.move(q,log) }catch(e){print("throw",e)}
        print(calls,q.data.length,saved.data.length,a.right.id,b.left.id);
    "#;
    for change in [
        "",
        "a.left.id=17; a.left.ready=false; b.right.ready=false",
        "b.right.ready=false; b.right.backup=true",
        "Object.defineProperty(b.right,'ready',{get(){++calls;throw 5}})",
        "Object.defineProperty(a.left,'ready',{get(){++calls;throw 5}});a.left.id=17",
        "b.right.id={valueOf(){print(++calls);return 17}}",
        "a.left=a.right",
        "modes.active=-1",
        "modes.active={valueOf(){print(++calls);return 1}}",
        "c.id=0.25",
        "Turn.prototype.incoming=function(){++calls;return this.right}",
        "Turn.prototype.ok=function(){++calls;return false}",
        "Object.defineProperty(a,'outgoing',{ get(){++calls;throw 8}})",
        "Object.freeze(log.events.data)",
        "Object.defineProperty(log,'events',{get(){throw 3}})",
        "Stack.prototype.add=function(){++calls;throw 4}",
        "log.events.data.push=function(x){print(++calls,x.dir)}",
        "log.put=function(x){++calls;x.dir=-x.dir}",
        "Object.defineProperty(a.right,'id',{set(n){print(++calls,n);throw 4}})",
        "log.events.data=q.data",
    ] {
        super::tests::check_source(
            &source.replace("CHANGE", change),
            "move",
            "IBEX_JIT_NO_FILTERED_APPEND",
        );
    }
    if ["LOOP_METHODS", "FILTERED_APPEND", "INLINE_APPEND", "POP"]
        .iter()
        .all(|s| std::env::var_os(format!("IBEX_JIT_NO_{s}")).is_none())
    {
        assert!(EMITTED.get());
    }
}

#[test]
fn filtered_tail_checks_repeated_method_and_worklist_after_committed_append() {
    FORWARDED.set(false);
    TAIL.set(false);
    let source = r#"
        var modes={active:1}, calls=0;
        function Stack(){this.data=[]}
        Stack.prototype.size=function(){return this.data.length};
        Stack.prototype.take=function(){return this.data.pop()};
        Stack.prototype.add=function(x){this.data.push(x)};
        Stack.prototype.at=function(i){return this.data[i]};
        function Log(){this.events=new Stack();this.events.data=[null];this.events.data.pop()}
        Log.prototype.put=function(x){this.events.add(x)};
        function Side(){this.id=0;this.ready=true;this.backup=false;this.skip=null;this.items=new Stack}
        function Turn(dir){this.left=new Side;this.right=new Side;this.dir=dir;}
        Turn.prototype.incoming=function(){return this.dir==modes.active?this.left:this.right};
        Turn.prototype.outgoing=function(){return this.dir==modes.active?this.right:this.left};
        Turn.prototype.ok=function(n){var s=this.incoming();return s.id==n||s.ready||s.backup};
        Turn.prototype.active=function(){return this.dir==modes.active};
        Turn.prototype=Object.create(Turn.prototype);
        function Counter(){this.id=0}
        Counter.prototype.next=function(){return ++this.id};
        Counter.prototype.visit=function(arg,out){
          var excluded=arg.skip, list=arg.items;
          for(var i=0;i<list.size();i++){
            var item=list.at(i);
            if(item!=excluded && item.active()) out.add(item);
          }
        };
        Counter.prototype.drainLog=function drainLog(q) {
            var n=this.next();
            var log=new Log();
            while(q.size()>0) {
                var x=q.take();
                if(x.outgoing().id!=n && x.ok(n)){
                    log.put(x);
                    x.outgoing().id=n;
                    this.visit(x.outgoing(),q);
                }
            }
            return log;
        };
        var q=new Stack, a=new Turn(1), b=new Turn(-1), c=new Counter, log;
        a.right.skip=a;a.right.items.add(a);
        var z=new Turn(1);z.right.skip=z;z.right.items.add(z);a.right.items.add(z);
        b.left.skip=b;b.left.items.add(b);
        for(var i=1;i<=16;i++){
            a.left.id=i;
            q.data.push(a,b);
            log=c.drainLog(q);
        }
        q.data.push(a,b);
        // CHANGE
        try { log=c.drainLog(q) }catch(e){print("throw",e)}
        print(calls,q.data.length,log.events.data.length,a.right.id,b.left.id);
    "#;
    // Disabling either underlying admission can leave the entire caller interpreted.
    let disable = ["IBEX_JIT_NO_LOOP_METHODS", "IBEX_JIT_NO_FAST_COMPARE"]
        .into_iter()
        .find(|s| std::env::var_os(s).is_some())
        .unwrap_or("IBEX_JIT_NO_FILTER_TAIL");
    for change in [
        "",
        // The accepted item can point back to the stamped record. The
        // alternative must retry the selector after publishing the pop.
        "q.data=[a];z.left=a.right;z.left.ready=false",
        "q.data=[a];z.left.ready=false;z.left.backup=true",
        "q.data=[a];z.left=a.right;z.right=a.right",
        "q.data=[null,b];b.left.items.data=[b]",
        "q.data=[a,b];Object.defineProperty(a,'dir',{get(){print(q.data.length,b.left.id);throw 29}})",
        "a.right.items.add(b);b.left.items.add(a)",
        "Object.defineProperty(z,'dir',{get(){modes.active=-1;return 1}})",
        "q.data=[a];z.right.items.data=[b,z];b.dir=1",
        "q.data=[a];z.right.items.data=[z,z]",
        "q.data=[a];z.right.items.data=[z,,]",
        "q.data=[a];z.right.items.data=q.data",
        "q.data=[a];Object.defineProperty(z,'outgoing',{get(){print(q.data.length,a.right.id);throw 3}})",
        "q.data=[a];Object.defineProperty(z.right,'id',{set(n){print(q.data.length,n);throw 11}})",
        "q.data=[a];Object.defineProperty(modes,'active',{get(){print(++calls);return calls%2}})",
        "b.left.items.add(a);a.right.items.add(b);a.right.items.add(a)",
        "b.left.skip=a;b.left.items.data=q.data",
        "Object.defineProperty(b.left.items.data,0,{get(){print(b.left.id);throw 4}})",
        "Object.defineProperty(b.left,'id',{set(n){print(n,q.data.length);throw 8}})",
        "Object.freeze(b.left)",
        "Counter.prototype.visit=function(arg){print(arg.id,q.data.length);throw 3}",
        "Object.defineProperty(c,'visit',{get(){print(b.left.id);throw 9}})",
        // The 47-tick slice in check_source can reach this getter after the second pop.
        "Object.defineProperty(a,'outgoing',{get(){print(q.data.length,b.left.id);q.data=[z];throw 17}})",
        "Stack.prototype.take=function(){++calls;return this.data.pop()}",
        "q.data.push(a,b,a,b,a,b);Object.freeze(a.right.items.data)",
        "q.data.push(a,b,a,b,a,b);a.left.ready=false;a.left.backup=true",
        "q.data.push(a,b,a,b,a,b);q.data[2]=null",
        "c.id=0.25",
    ] {
        super::tests::check_source(&source.replace("// CHANGE", change), "drainLog", disable);
    }
    if [
        "FILTER_TAIL",
        "FILTERED_APPEND",
        "LOOP_METHODS",
        "INLINE_APPEND",
        "POP",
        "EXCLUDED",
        "LOADED_METHOD",
        "DIRECT_METHOD",
        "FAST_COMPARE",
        "FAST_LENGTH",
    ]
    .iter()
    .all(|s| std::env::var_os(format!("IBEX_JIT_NO_{s}")).is_none())
    {
        assert!(TAIL.get());
        if std::env::vars_os().all(|(name, _)| !name.to_string_lossy().starts_with("IBEX_JIT_NO_"))
        {
            assert!(FORWARDED.get());
        }
    }

    if std::env::var_os("IBEX_JIT_NO_FILTER_TAIL").is_some() {
        assert!(!TAIL.get());
    }
    for other in [
        source.replace("x.outgoing().id=n;", "x.outgoing().id=n+1;"),
        source.replace("x.outgoing().id=n;", "x.outgoing().id=n;++calls;"),
        source.replace(
            "this.visit(x.outgoing(),q)",
            "this.visit(x.outgoing(),log.events)",
        ),
    ] {
        TAIL.set(false);
        super::tests::check_source(&other, "drainLog", disable);
        assert!(!TAIL.get());
    }
}
