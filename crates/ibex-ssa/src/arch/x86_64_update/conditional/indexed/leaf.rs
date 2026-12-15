//! @ref LLP 0032.002#2.2 — turn a forwarded argument into
//! a leaf when all nested calls end in checked integer or indexed writes.
//! On a miss, finish the wrapper frame and enter it normally.
use super::*;
mod alternate;
pub(in crate::arch) mod masks;
mod transfer;
use alternate::Alternate;
mod pending;
use pending::Pending;
pub(in crate::arch) use pending::Staged;

#[derive(Clone, Debug)]
pub(in crate::arch) struct Leaf(Body);

#[derive(Clone, Debug)]
enum Body {
    Shift(Box<branch::Plan>),
    Nullish {
        test: Option<u16>,
        alternate: Option<Alternate>,
        empty: Box<ReturnField>,
        take: Option<Box<Take>>,
        pending: Option<Box<Pending>>,
    },
}

#[derive(Clone, Debug)]
struct ReturnField {
    base: u16,
    shape: u32,
    method: Method,
    field: u16,
    inner_shape: u32,
    inner: Method,
    update: Update,
}

#[derive(Clone, Debug)]
struct Take {
    base: u16,
    link: Option<u16>,
    method: Method,
    update: Plan,
}

fn inline(s: &FeedbackSnapshot, shape: u32, ic: u8) -> Option<u16> {
    let IcHint::MonoOwnInline { shape_id, slot } = *s.ic_hints.get(&ic)? else {
        return None;
    };
    (shape == shape_id && slot != u16::MAX).then_some(slot)
}

fn method(s: &FeedbackSnapshot, module: u32, epoch: u32, ic: u8) -> Option<(u32, Method)> {
    let IcHint::ProtoJsMethod {
        recv_shape_id,
        fn_id,
        proto_hops: 1,
        proto_mutation_epoch,
        holder_slot,
        holder_is_overflow,
    } = *s.ic_hints.get(&ic)?
    else {
        return None;
    };
    (epoch == proto_mutation_epoch).then_some((
        recv_shape_id,
        Method(fn_id, module, holder_slot, holder_is_overflow),
    ))
}

// Both arms start with the live registers from the nullish test.
// Follow only forward edges so no backedge tick is missed.
fn null_path(body: &[DecodedInst], value: u8) -> Option<(&[DecodedInst], &[DecodedInst])> {
    let (branch, rest) = body.split_first()?;
    let (cond, target, jump) = match branch.op {
        Op::JNullish { cond, target } => (cond, target, true),
        Op::JNotNullish { cond, target } => (cond, target, false),
        _ => return None,
    };
    if cond != value {
        return None;
    }
    let taken = &rest[rest.iter().position(|i| i.pc == target)?..];
    Some(if jump { (taken, rest) } else { (rest, taken) })
}

pub(in crate::arch) fn select(
    vm: &Vm,
    module: u32,
    id: u32,
    shape: u32,
    (outer_regs, staged): (u16, Option<Staged>),
    cfg: &CompileConfig,
) -> Option<Box<Leaf>> {
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let meta = v.function_meta(id)?;
    if meta.num_params != 1
        || meta.exc_count != 0
        || meta.flags != 0
        || meta.num_upvalues != 0
        || meta.code_len > 256
    {
        return None;
    }
    let bytes = v.function_code(&meta)?;
    let body = decode_all(bytes).ok()?;
    if !distinct_inline_caches(bytes, &body) {
        return None;
    }
    let (first, rest) = body.split_first()?;
    let Op::LoadThis(this) = first.op else {
        return None;
    };
    if this == 0 {
        return None;
    }
    let feedback = FeedbackSnapshot::capture_with_body(vm, module, id, None, &body);
    let mut cfg = cfg.clone();
    cfg.build.skip_profitability = true;
    let disabled = &m.jit_despec_pcs[id as usize];
    cfg.build.despec_pcs.clone_from(disabled);
    let (h, _) = crate::build_and_opt_lir(&v, id, &feedback, &cfg).ok()?;
    // The branch selector checks each visited bytecode PC independently.
    // The nested targets must have no disabled sites of their own.
    cfg.build.despec_pcs.clear();
    let regs = outer_regs.checked_add(meta.num_regs)?;
    if let Some(mut p) = branch::select_paths(vm, module, &h, &feedback, &cfg) {
        p.update.regs = p.update.regs.checked_add(regs)?;
        return Some(Box::new(Leaf(Body::Shift(p))));
    }
    if !disabled.is_empty() {
        return None;
    }
    let (mut path, object) = null_path(rest, 0)?;
    let pending = staged.and_then(|fields| {
        let context = (vm, &h, &cfg);
        Pending::select(context, module, object, &feedback, (this, shape), regs, fields).map(Box::new)
    });
    let mut test = None;
    let mut take = None;
    let mut alternate = None;
    if let [read, branch, ..] = path
        && matches!(branch.op, Op::JNotNullish { .. } | Op::JNullish { .. })
    {
        let Op::GetById { obj, dst, ic, .. } = read.op else {
            return None;
        };
        if obj != this || dst == this {
            return None;
        }
        let slot = inline(&feedback, shape, ic)?;
        let (empty, other) = null_path(&path[1..], dst)?;
        path = empty;
        test = Some(slot);
        alternate = Alternate::select(&h, shape, slot, read.pc, empty.first()?.pc, staged);
        if can_write(vm, shape) {
            let clear = match &alternate {
                Some(p) => p.clear,
                None => Clear::literal(other, &feedback, this, shape, slot),
            };
            take = clear
                .and_then(|c| c.select(vm, module, &feedback, shape, regs, &cfg))
                .map(Box::new);
        }
        if let Some(a) = &mut alternate {
            a.transfer = a.transfer.filter(|tr| {
                take.as_ref()
                    .is_some_and(|t| tr.compatible(t, vm, &feedback))
            });
        }
    }
    let [base, call, ret, ..] = path else {
        return None;
    };
    let Op::GetById { obj, dst, ic, .. } = base.op else {
        return None;
    };
    let Op::CallProp0 {
        obj: receiver,
        ic: site,
        dst: out,
        ..
    } = call.op
    else {
        return None;
    };
    if obj != this || receiver != dst || ret.op != Op::Ret(out) {
        return None;
    }
    let base = inline(&feedback, shape, ic)?;
    let epoch = vm.shapes.proto_mutation_epoch;
    let (shape, outer) = method(&feedback, module, epoch, site)?;
    let access = v.function_meta(outer.0)?;
    if !small_method(&access)
        || m.funcs.get(outer.0 as usize)?.code.is_null()
        || !m.jit_despec_pcs[outer.0 as usize].is_empty()
    {
        return None;
    }
    let bytes = v.function_code(&access)?;
    let ops = decode_all(bytes).ok()?;
    let [me, load, invoke, reload, ret] = ops.as_slice() else {
        return None;
    };
    let Op::LoadThis(this) = me.op else {
        return None;
    };
    let Op::GetById {
        obj,
        dst: item,
        atom,
        ic: field,
        ..
    } = load.op
    else {
        return None;
    };
    let Op::CallProp0 {
        obj: on,
        dst: result,
        ic: child,
        ..
    } = invoke.op
    else {
        return None;
    };
    let Op::GetById {
        obj: base2,
        dst: out,
        atom: key,
        ..
    } = reload.op
    else {
        return None;
    };
    if this == item
        || this == result
        || obj != this
        || base2 != this
        || on != item
        || atom != key
        || ret.op != Op::Ret(out)
        || !distinct_inline_caches(bytes, &ops)
    {
        return None;
    }
    let snap = FeedbackSnapshot::capture_with_body(vm, module, outer.0, None, &ops);
    let field = inline(&snap, shape, field)?;
    let (inner_shape, inner) = method(&snap, module, epoch, child)?;
    let nested = v.function_meta(inner.0)?;
    if inner_shape == shape
        || !small_method(&nested)
        || m.funcs.get(inner.0 as usize)?.code.is_null()
        || !m.jit_despec_pcs[inner.0 as usize].is_empty()
    {
        return None;
    }
    let bytes = v.function_code(&nested)?;
    let ops = decode_all(bytes).ok()?;
    if !bit_method(&ops)
        || !distinct_inline_caches(bytes, &ops)
        || !matches!(ops[2].op, Op::GetGlobalById { .. })
    {
        return None;
    }
    let snap = FeedbackSnapshot::capture_with_body(vm, module, inner.0, None, &ops);
    bit_slots(&ops, &snap, inner_shape)?;
    let (inner_hir, _) = crate::build_and_opt_lir(&v, inner.0, &snap, &cfg).ok()?;
    let site = h
        .insts
        .iter()
        .find(|i| {
            !i.dead && matches!(i.op, HirOp::CallProp { bc_pc, .. } if bc_pc as usize == call.pc)
        })?
        .val;
    let regs = regs
        .checked_add(access.num_regs)?
        .checked_add(nested.num_regs)?;
    let update = lower(
        vm,
        &h,
        &inner_hir,
        (None, inner_shape),
        epoch,
        regs,
        (site, None),
    )?;
    if update.ticks != 1 {
        return None;
    }
    let empty = Box::new(ReturnField {
        base,
        shape,
        method: outer,
        field,
        inner_shape,
        inner,
        update,
    });
    if let Some(t) = take.as_ref()
        && let Some(tr) = alternate.as_mut().and_then(|a| a.transfer.as_mut())
    {
        tr.retained = tr.retain(vm, t, &empty, &feedback, &ops);
    }
    Some(Box::new(Leaf(Body::Nullish {
        test,
        alternate,
        empty,
        take,
        pending,
    })))
}

#[derive(Clone, Copy, Debug)]
struct Clear {
    base: u16,
    site: u8,
    link: Option<(u32, u16)>,
}

impl Clear {
    fn literal(
        code: &[DecodedInst],
        feedback: &FeedbackSnapshot,
        this: u8,
        shape: u32,
        test: u16,
    ) -> Option<Self> {
        let [read, null, write, base, call, ret, ..] = code else {
            return None;
        };
        let Op::GetById {
            obj, dst: item, ic, ..
        } = read.op
        else {
            return None;
        };
        let Op::LoadNull(literal) = null.op else {
            return None;
        };
        let Op::PutById {
            obj: target,
            val,
            ic: store,
            ..
        } = write.op
        else {
            return None;
        };
        let Op::GetById {
            obj: owner,
            dst,
            ic: field,
            ..
        } = base.op
        else {
            return None;
        };
        let Op::CallProp1 {
            obj: recv,
            dst: out,
            a0,
            ic: site,
            ..
        } = call.op
        else {
            return None;
        };
        let base = inline(feedback, shape, field)?;
        if [obj, target, owner] != [this; 3]
            || item == this
            || item == dst
            || [this, item].contains(&literal)
            || val != literal
            || recv != dst
            || a0 != item
            || ret.op != Op::Ret(out)
            || inline(feedback, shape, ic)? != test
            || inline(feedback, shape, store)? != test
            || base == test
        {
            return None;
        }
        Some(Self {
            base,
            site,
            link: None,
        })
    }

    fn select(
        self,
        vm: &Vm,
        module: u32,
        feedback: &FeedbackSnapshot,
        shape: u32,
        regs: u16,
        cfg: &CompileConfig,
    ) -> Option<Take> {
        let Self { base, site, link } = self;
        let (receiver, method) = method(feedback, module, vm.shapes.proto_mutation_epoch, site)?;
        let m = vm.modules.get(module as usize)?;
        if m.funcs.get(method.0 as usize)?.code.is_null() {
            return None;
        }
        let mut update = super::select(vm, module, method.0, receiver, cfg)?;
        let q = update.indexed.as_ref()?;
        // The delayed clear must be invisible to the indexed update, its
        // comparison, and the optional link traversal on the argument.
        if [receiver, q.arg_shape, update.shape, update.peer_shape].contains(&shape) {
            return None;
        }
        update.update.regs = update.update.regs.checked_add(regs)?;
        if link.is_some_and(|(shape, _)| shape != q.arg_shape) {
            return None;
        }
        Some(Take {
            base,
            method,
            link: link.map(|(_, n)| n),
            update,
        })
    }
}

// Shared feedback and compiler options give the same indexed callee
// on the same shape an identical body after the arm-specific checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shared {
    method: Method,
    shape: u32,
    dest: u16,
}

impl Take {
    fn key(&self, dest: u16) -> Shared {
        Shared {
            method: self.method,
            shape: self.update.indexed.as_ref().unwrap().shape,
            dest,
        }
    }

    fn emit(
        &self,
        a: &mut X64Asm<'_>,
        miss: Label,
        test: u16,
        guards: &mut Guards,
        follow: Option<&masks::Follow>,
    ) {
        let p = &self.update;
        let q = p.indexed.as_ref().unwrap();
        if !guards.reserved {
            // Keep one spare tick for a possible link backedge.
            check_entries(a, &p.update, 5, miss);
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 6);
            a.jcc(Cc::Be, miss);
        }
        a.cmp32_mi_sib(R_CAGE, THIS, 0, i32::from(self.base.max(test) + 1) << 16);
        a.jcc(Cc::B, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, THIS, 1, 0);
        a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR1, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        a.cmp32_rr(SCR1, THIS);
        a.jcc(Cc::E, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, THIS, 1, slot(test));
        compact_object(a, miss);
        let cap = self.link.map_or(q.cap[1], |n| q.cap[1].max(n + 1));
        walk_header(a, SCR1, q.arg_shape, cap, miss);
        // @ref LLP 0032.002#2.2 — save the projection before the indexed update clears
        // or relinks the argument. Both shared entries initialize it.
        const ORIGINAL: i32 = OFF_TMP_OUT - 72;
        let carry = std::env::var_os("IBEX_JIT_NO_LEAF_RETAIN").is_none();
        if carry {
            a.mov32_rr(ARG, SCR0);
            if let Some(link) = self.link {
                a.mov_rm32_sib(SCR0, R_CAGE, THIS, 1, 0);
                a.test32_ri(SCR0, ibex_heap::FLAG_OBJ_NON_CONFIG);
                a.jcc(Cc::Ne, miss);
                a.mov_rm32_sib(SCR0, R_CAGE, ARG, 1, slot(link));
                a.mov_mr32(Gpr::Rbp, ORIGINAL + 4, SCR0);
                let safe = a.buf.new_label();
                a.cmp32_ri(SCR0, SmallValue::NULL.0 as i32);
                a.jcc(Cc::E, safe);
                compact_object(a, miss);
                a.mov32_rr(SCR2, THIS);
                barrier(a, miss);
                a.buf.bind(safe);
            } else if let Some(plan) = follow {
                // A literal clear needs no projection. Save the original predicate instead.
                plan.save(a);
            } else {
                a.mov_ri32(SCR0, SmallValue::NULL.0 as i32);
                a.mov_mr32(Gpr::Rbp, ORIGINAL + 4, SCR0);
            }
        } else {
            if let Some(link) = self.link {
                a.cmp32_mi_sib(R_CAGE, SCR0, slot(link), SmallValue::NULL.0 as i32);
                a.jcc(Cc::Ne, miss);
            }
            a.mov32_rr(ARG, SCR0);
        }
        a.mov_rm32_sib(SCR0, R_CAGE, THIS, 1, slot(self.base));
        guards.object(a, q.shape, q.cap[0], miss);
        // The last argument slot sits below the nested update’s 64 bytes of scratch.
        a.mov_mr32(Gpr::Rbp, ORIGINAL, THIS);
        a.mov32_rr(THIS, SCR0);
        // Only ordinary five-entry returns can share a continuation. A separate
        // copy can exhaust the holder budget. Guards::check then checks directly.
        if follow.is_none()
            && let Some((key, entry)) = &mut guards.shared
            && *key == self.key(test)
        {
            if let Some(label) = *entry {
                #[cfg(test)]
                if guards.projected != self.link.is_some() {
                    tests::SHARED_CLEAR.set(true);
                }
                a.jmp(label);
                return;
            }
            let label = a.buf.new_label();
            a.buf.bind(label);
            *entry = Some(label);
            #[cfg(test)]
            {
                guards.projected = self.link.is_some();
            }
        }
        guards.check(a, self.method, THIS, miss);
        commit_indexed(a, p, q, miss, guards, (None, None), Default::default());
        a.mov_rm32(THIS, Gpr::Rbp, ORIGINAL);
        if carry && follow.is_none() {
            a.mov_rm32(SCR0, Gpr::Rbp, ORIGINAL + 4);
        } else {
            a.mov_ri32(SCR0, SmallValue::NULL.0 as i32);
        }
        a.mov_mr32_sib(R_CAGE, THIS, 1, slot(test), SCR0);
    }
}

// @ref LLP 0032.002#2.2 — reserve once for every possible nested
// path. This is only an admission check. Each path debits its own ticks.
#[derive(Clone, Copy, Default, Debug)]
pub(in crate::arch) struct Bounds {
    pub(in crate::arch) frames: i32,
    pub(in crate::arch) regs: u16,
    pub(in crate::arch) ticks: i32,
    holders: u16,
    start: u16,
    shared: Option<Shared>,
    pub(in crate::arch) indexed: Option<IndexedChecks>,
}

impl Bounds {
    pub(in crate::arch) fn include(&mut self, leaf: &Leaf, epoch: u32) -> bool {
        // Each child has two direct methods on the primary path.
        self.holders += 2;
        let update = match &leaf.0 {
            Body::Shift(p) => &p.update,
            Body::Nullish {
                empty,
                take,
                test,
                pending,
                alternate,
            } => {
                if let Some(p) = pending {
                    p.include(self);
                }
                if let (Some(t), Some(slot)) = (take, test) {
                    self.indexed.get_or_insert_with(|| t.update.indexed_checks());
                    let key = t.key(*slot);
                    if self.shared != Some(key) {
                        if std::env::var_os("IBEX_JIT_NO_LEAF_RECHECK").is_none() {
                            self.shared.get_or_insert(key);
                        }
                        self.holders += 3 + u16::from(
                            t.update.indexed.as_ref().is_some_and(|q| q.chain.is_some()),
                        );
                    }
                    if let Some(tr) = alternate.as_ref().and_then(|a| a.transfer) {
                        self.holders += if tr.retained.is_some() { 8 } else { 5 };
                        self.ticks = 7;
                    }
                    let u = &t.update.update;
                    if u.epoch != epoch {
                        return false;
                    }
                    self.regs = self.regs.max(u.regs);
                    self.frames = 5;
                    // One extra tick for a possible first link.
                    self.ticks = self.ticks.max(6);
                }
                &empty.update
            }
        };
        self.frames = self.frames.max(4);
        self.ticks = self.ticks.max(4);
        self.regs = self.regs.max(update.regs);
        update.epoch == epoch
    }

    #[cfg(test)]
    pub(in crate::arch) fn has_holders(self) -> bool {
        self.holders != 0
    }

    pub(in crate::arch) fn reserve_holders(&mut self, roots: &mut u16) {
        if let Some(end) = roots.checked_add(self.holders)
            && std::env::var_os("IBEX_JIT_NO_LEAF_HOLDERS").is_none()
        {
            self.start = *roots;
            *roots = end;
        } else {
            self.holders = 0;
        }
    }
}

#[derive(Default)]
pub(in crate::arch) struct Guards {
    pub(in crate::arch) arms: Option<(Label, Label)>,
    reserved: bool,
    pub(in crate::arch) cursor: Option<i32>,
    pub(in crate::arch) records: Option<Records>,
    pub(in crate::arch) masks: Option<masks::Checked>,
    pub(in crate::arch) carries_fuel: bool,
    pub(in crate::arch) checked_cursor: Option<i32>,
    pub(in crate::arch) forward_mask: bool,
    pub(in crate::arch) forwarded: Option<Label>,
    shared: Option<(Shared, Option<Label>)>,
    #[cfg(test)]
    projected: bool,
    roots: std::ops::Range<u16>,
    lookup: [Option<(u32, Label)>; 2],
}

impl Guards {
    pub(in crate::arch) fn new(bounds: Option<Bounds>) -> Self {
        let b = bounds.unwrap_or_default();
        Self {
            reserved: bounds.is_some(),
            shared: b.shared.map(|key| (key, None)),
            roots: b.start..b.start + b.holders,
            ..Self::default()
        }
    }

    // @ref LLP 0032.002#2.2 — a checked inline body needs only holder
    // identity under the walk's mutation epoch. The actual closure is
    // never consumed on this path. Each guard owns one traced root.
    pub(super) fn check(&mut self, a: &mut X64Asm<'_>, method: Method, obj: Gpr, miss: Label) {
        use crate::arch::{Section, x86_64::R_ROOTS};
        let Method(id, module, slot, overflow) = method;
        let stub = &mut self.lookup[overflow as usize];
        if id == u32::MAX || a.buf.active != Section::Hot || stub.is_some_and(|(m, _)| m != module)
        {
            return method.guard(a, obj, miss);
        }
        let Some(root) = self.roots.next() else {
            return method.guard(a, obj, miss);
        };
        let lookup = a.buf.new_label();
        let done = a.buf.new_label();
        let off = i32::from(root) * 8;
        a.mov32_rr(SCR0, obj);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_PROTO as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.mov_rm32(SCR1, R_ROOTS, off);
        a.cmp32_rr(SCR1, SCR0);
        a.jcc(Cc::Ne, lookup);
        a.buf.bind(done);
        a.buf.set_section(Section::Far);
        let (_, entry) =
            *stub.get_or_insert_with(|| (module, Self::emit_lookup(a, module, overflow)));
        a.buf.bind(lookup);
        a.mov_ri32(SCR1, i32::from(slot));
        a.call_rel(entry);
        a.cmp32_ri(SCR0, id as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_mr64(R_ROOTS, off, SCR1);
        a.jmp(done);
        a.buf.set_section(Section::Hot);
    }

    // Shared local code. No guest call, allocation or safepoint. The
    // holder and slot arrive in SCR0 and SCR1. Return a checked function
    // id and tagged holder, or an impossible function id on failure.
    fn emit_lookup(a: &mut X64Asm<'_>, module: u32, overflow: bool) -> Label {
        use Gpr::Rdi;
        let entry = a.buf.new_label();
        let miss = a.buf.new_label();
        a.buf.bind(entry);
        a.push(Rdi);
        a.mov32_rr(Rdi, SCR1);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR1, SCR0);
        a.push(SCR1);
        a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_OBJECT);
        a.jcc(Cc::Ne, miss);
        let data = if overflow {
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_OVERFLOW as i32);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, SVA_OFF_LEN as i32);
            SVA_OFF_DATA
        } else {
            a.movzx_rm16_sib(SCR1, R_CAGE, SCR0, 1, 2);
            OBJ_OFF_SLOTS
        };
        a.cmp32_rr(SCR1, Rdi);
        a.jcc(Cc::Be, miss);
        a.lea_sib(SCR0, SCR0, Rdi, 4, data as i32);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, 0);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_CLOSURE);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi_sib(R_CAGE, SCR0, CL_OFF_MOD_ID as i32, module as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, 4);
        a.pop(SCR1);
        a.pop(Rdi);
        a.ret();
        a.buf.bind(miss);
        a.mov_ri32(SCR0, -1);
        a.pop(SCR1);
        a.pop(Rdi);
        a.ret();
        entry
    }
}

impl Leaf {
    #[cfg(test)]
    pub(in crate::arch) fn expected(&self, disable: &str) -> bool {
        if disable == "IBEX_JIT_NO_LEAF_RECHECK" {
            return matches!(
                self.0,
                Body::Nullish {
                    alternate: Some(_),
                    ..
                }
            );
        }
        disable == "IBEX_JIT_NO_FORWARD_LEAVES"
            || matches!(self.0, Body::Nullish { pending: Some(_), .. })
    }

    pub(in crate::arch) fn emit(
        &self,
        a: &mut X64Asm<'_>,
        ordinary: Label,
        skip: Label,
        (returned, resume): (Label, Option<Label>),
        literal: Option<(i32, u64)>,
        guards: &mut Guards,
    ) {
        let miss = a.buf.new_label();
        let (done, finish) = pending::completion(a, resume);
        let mut nonempty = None;
        let mut drain = None;
        if let Some((arg, value)) = literal {
            a.mov_ri64(Gpr::Rdi, value);
            a.cmp_rm64(Gpr::Rdi, Gpr::Rbp, arg);
            if let Body::Nullish {
                pending: Some(p), ..
            } = &self.0
            {
                let plain = guards.object_arm(a);
                guards.save_entry(a);
                p.emit(a, miss, guards);
                a.jmp(finish);
                a.buf.bind(plain);
            } else if let Body::Nullish {
                alternate: Some(alt),
                take: Some(t),
                empty,
                ..
            } = &self.0
                && let Some(tr) = alt.transfer
            {
                let plain = guards.object_arm(a);
                guards.save_entry(a);
                drain = tr.retained.map(|_| transfer::Drain::new(a));
                tr.emit(a, alt, t, miss, guards, drain);
                a.jmp(finish);
                if let Some(paths) = drain {
                    a.buf.bind(paths.retain);
                    tr.emit_retained(a, alt, t, empty, (miss, paths), guards);
                    a.jmp(finish);
                }
                a.buf.bind(plain);
            } else {
                guards.literal_only(a, ordinary);
            }
        }
        // Keep the entry, closure and register base live for a direct child call.
        if let Body::Nullish {
            test: Some(n),
            alternate,
            take,
            ..
        } = &self.0
        {
            let last = alternate.as_ref().map_or(*n, |p| p.other.max(*n));
            a.cmp32_mi_sib(R_CAGE, THIS, 0, i32::from(last + 1) << 16);
            a.jcc(Cc::B, ordinary);
            a.mov_rm32_sib(Gpr::R10, R_CAGE, THIS, 1, slot(*n));
            let empty = a.buf.new_label();
            a.cmp32_ri(Gpr::R10, SmallValue::NULL.0 as i32);
            a.jcc(Cc::E, empty);
            a.cmp32_ri(Gpr::R10, SV_UNDEFINED_BITS as i32);
            let reject = if let Some(t) = take {
                let more = a.buf.new_label();
                nonempty = Some((more, t, *n));
                more
            } else {
                ordinary
            };
            if let Some(p) = alternate {
                a.jcc(Cc::E, empty);
                let target = drain.map_or(ordinary, |d| d.literal);
                p.emit(a, ordinary, reject, target, guards);
            } else {
                a.jcc(Cc::Ne, reject);
            }
            a.buf.bind(empty);
        }
        let prior = guards.checked_cursor;
        // The original guest frame is still unpublished.
        guards.save_entry(a);
        match &self.0 {
            Body::Shift(p) => {
                if !guards.reserved {
                    check_entries(a, &p.update, 4, miss);
                    a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 4);
                    a.jcc(Cc::Be, miss);
                }
                a.mov32_rr(SCR0, THIS);
                p.checked_update(a, miss, guards);
            }
            Body::Nullish { empty, .. } => empty.emit(a, miss, guards),
        }
        a.mov_ri32(SCR1, 4);
        if let Some((more, t, n)) = nonempty {
            a.jmp(finish);
            a.buf.bind(more);
            guards.save_entry(a);
            let plan = masks::Follow::select(&self.0, t, guards, prior, literal.is_some());
            t.emit(a, miss, n, guards, plan.as_ref());
            if let Some(plan) = plan {
                plan.emit(a);
            }
            a.mov_ri32(SCR1, 5);
        }
        a.buf.bind(done);
        if let Some(target) = resume {
            // @ref LLP 0032.003#2.2 — RDI and SCR1 carry this result and entry count.
            a.jmp(target);
        } else {
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, Gpr::Rdi);
            a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            a.sub32_rr(SCR0, SCR1);
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
            a.pop(ARG);
            a.xor32_rr(SCR0, SCR0);
            a.jmp(returned);
        }
        a.buf.bind(miss);
        guards.restore_entry(a);
        a.jmp(skip);
    }
}

#[cfg(test)]
mod tests {
    use crate::arch::x86_64_update::tests::run_source;

    thread_local! {
        pub(super) static SHARED_CLEAR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    pub(super) const VISIT: &str = r#"
function Node(next,x){this.next=next;this.task=null;this.key=x;this.x=x;this.flags=0;this.first=null;}
Node.prototype.skip=function(){return (this.x & mask)!=0 || this.x==limit;};
Node.prototype.a=1;Node.prototype.b=1;Node.prototype.c=1;Node.prototype.d=1;
Node.prototype.e=1;Node.prototype.f=1;Node.prototype.g=1;Node.prototype.h=1;
Node.prototype.visit=function(){
    var arg;
    if(this.x==zzGate){arg=1;this.key=this.key+1;}
    else arg=null;
    return this.task.route(arg);
};
Node.prototype.mark=function(){this.flags=this.flags^toggle;};
function List(head){this.head=head;this.item=null;this.last=null;}
List.prototype.walk=function(){
    this.item=this.head;
    while(this.item!=null){
        if(this.item.skip())this.item=this.item.next;
        else {this.last=this.item.key;this.item=this.item.visit();}
    }
};

var head=new Node(null,2),peer=new Node(null,1),target=new Node(null,3),list=new List(head);
"#;

    fn compare(source: &str) {
        for step in [u64::MAX, 1, 2, 3, 4, 5, 6, 7, 23] {
            let run = |jit| run_source(source, "", step, jit, true, "IBEX_JIT_NO_FORWARD_LEAVES");
            assert_eq!(run(true), run(false), "step {step}");
        }
    }

    #[test]
    fn alternate_nullish_path_preserves_fuel_and_calls_on_misses() {
        if ["WALK_CALL", "FORWARD_LEAVES", "PACKED_WALK", "FORWARD_CALL"]
            .iter()
            .any(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_some())
        {
            return;
        }
        let setup = "var mask=1,limit=9,zzGate=4,toggle=8,bound=6,hits=0;";
        let body = r#"
function Holder(n){this.peer=n;}
Holder.prototype.give=function(){this.peer.mark();return this.peer;};
function Task(h){this.holder=h;this.active=null;this.other=null;}
Task.prototype.route=function(input){
    if(input!=null)this.other=input;
    if(this.active!=null){
        var value=this.active.count;
        if(value<bound){
            if(this.other!=null)return this.other;
        }else return this.holder.peer;
    }
    return this.holder.give();
};
var task=new Task(new Holder(peer)),record={count:2};
head.task=task;
function walk(){list.walk();print(peer.flags,hits,list.item);}
for(var i=0;i<20;i++){
    task.active=null;head.visit();
    task.active=record;task.other=target;head.visit();
    task.other=null;record.count=7;head.visit();
    record.count=2;head.visit();
}
for(var i=0;i<18;i++)walk();
"#;
        let src = [setup, VISIT, body].concat();
        for change in [
            "bound=2;walk();bound=3;walk();task.other=target;walk();task.other=undefined;walk();",
            "record.count=-0.25;walk();task.active=null;walk();",
            "bound={valueOf(){print('check');hits++;return 1;}};walk();",
            "Object.defineProperty(task,'other',{get(){++hits;throw 19;}});try{walk()}catch(e){print(e,hits,list.item===head)}",
        ] {
            for step in [u64::MAX, 1, 2, 3, 4, 5, 6, 7, 9, 23] {
                let run =
                    |jit| run_source(&src, change, step, jit, true, "IBEX_JIT_NO_LEAF_RECHECK");
                assert_eq!(run(true), run(false), "{change} at step {step}");
            }
        }
    }

    pub(super) fn holder_walk() -> String {
        let setup = "var mask=1,limit=9,zzGate=4,toggle=8,hits=0;";
        let body = r#"
function Holder(n){this.peer=n;}
Holder.prototype.give=function(){this.peer.mark();return this.peer;};
function Task(h){this.holder=h;}
Task.prototype.route=function(input){
    if(input==null)return this.holder.give();
    return this.holder.peer;
};
function Alternate(n){this.peer=n;}
Alternate.prototype.give=function(){++hits;return this.peer;};
var middle=new Node(null,2),last=new Node(null,2);
var a=new Holder(middle),b=new Holder(last),c=new Holder(peer),other=new Alternate(last);
head.task=new Task(a);middle.task=new Task(b);last.task=new Task(c);
for(var j=0;j<20;j++){head.visit();middle.visit();last.visit();}
function walk(){list.walk();print(middle.flags,last.flags,peer.flags,hits);}
for(var i=0;i<16;++i)walk();
"#;
        [setup, VISIT, body].concat()
    }

    pub(super) fn reentry_disabled() -> bool {
        [
            "PACKED_TESTS",
            "PACKED_WALK",
            "LOOP_METHOD",
            "FORWARD_CALL",
            "WALK_DISPATCH",
            "WALK_CALL",
            "FORWARD_LEAVES",
            "EARLY_WALK",
            "CALL_CURSOR",
        ]
        .iter()
        .any(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_some())
    }

    #[test]
    fn walk_room_expires_on_calls_and_checks_skipped_links_before_charging() {
        if reentry_disabled() || std::env::var_os("IBEX_JIT_NO_LEAF_REENTER").is_some() {
            return;
        }
        let src = holder_walk();
        for change in [
            "head.next=middle; middle.next=last; head.x=1; middle.x=3; last.x=0.25; walk();",
            "var derived=Object.create(list); walk(); print(derived.last);",
            r#"
                other.give=function(){
                    zzGate={valueOf(){print("gate");return 2;}};
                    return last;
                };
                middle.task.holder=other; walk();
            "#,
        ] {
            for step in [1, 2, 3, 5, 6, 8, 23, 101, u64::MAX] {
                let run = |jit| run_source(&src, change, step, jit, true, "IBEX_JIT_NO_WALK_ROOM");
                assert_eq!(run(true), run(false), "{change} at {step}");
            }
        }
    }

    #[test]
    fn completed_leaf_rechecks_the_cursor_and_refreshes_globals_after_a_call() {
        if reentry_disabled() {
            return;
        }
        let src = holder_walk();
        for change in [
            // A late miss on the new cursor must not repeat middle.mark().
            "middle.x=0.25;walk();",
            "middle.x=9;walk();",
            // A real call in the middle of the walk can replace both
            // predicate values and the backing that contains them.
            r#"
                other.give=function(){mask=2;return last;};
                middle.task.holder=other;walk();
                mask=1;
                other.give=function(){
                    for(var k=0;k<120;k++)globalThis["new"+k]=k;
                    limit=2;
                    return last;
                };
                walk();
            "#,
        ] {
            for step in [u64::MAX, 1, 2, 3, 4, 5, 6, 7, 8, 9, 23] {
                let run =
                    |jit| run_source(&src, change, step, jit, true, "IBEX_JIT_NO_LEAF_REENTER");
                assert_eq!(run(true), run(false), "{change} at step {step}");
            }
        }
    }

    #[test]
    fn nested_holders_check_a_changed_prototype_and_replay_a_throw() {
        if ["WALK_DISPATCH", "WALK_CALL", "FORWARD_LEAVES"]
            .iter()
            .any(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_some())
        {
            return;
        }
        let tail = r#"
middle.task.holder=other;walk();
middle.task.holder=b;walk();
other.give=function(){
    Node.prototype.mark=function(){++hits;throw this.key;};
    return last;
};
middle.task.holder=other;
// The middle fallback changes the method. The ordinary last node has
// the earlier shape and holder, but must see the replacement on peer.
try{walk();throw 99}catch(e){
    if(e!==peer.key || hits!==2 || list.item!==last)throw 100;
    print(e,hits,list.last);
}
"#;
        let src = holder_walk() + tail;
        for step in [u64::MAX, 1, 2, 4, 6, 7, 23] {
            let run = |jit| run_source(&src, "", step, jit, true, "IBEX_JIT_NO_LEAF_HOLDERS");
            assert_eq!(run(true), run(false), "step {step}");
        }
    }

    pub(super) fn clear_setup() -> String {
        let setup = r#"
var mask=1,limit=9,zzGate=4,toggle=8,hits=0;
function Item(){this.next=null;this.key=0;}
Item.prototype.join=function(list){
    this.next=null;
    if(list==null)return this;
    var n,cur=list;
    while((n=cur.next)!=null)cur=n;
    cur.next=this;
    return list;
};

"#;
        let body = r#"
Node.prototype.insert=function(other,item){
    if(this.first==null){
        this.first=item;
        this.mark();
        if(this.key>other.key)return this;
    }else{
        this.first=item.join(this.first);
    }
    return other;
};
function Holder(target,peer){this.count=0;this.slots=[target];this.peer=peer;this.key=0;}
Holder.prototype.give=function(){this.peer.mark();return this.peer;};
Holder.prototype.send=function(item){
    var group=this.slots[item.key];
    if(group==null)return group;
    this.count++;
    item.next=null;
    item.key=this.key;
    return group.insert(this.peer,item);
};
function Task(h){this.holder=h;this.pending=null;}
Task.prototype.route=function(x){
    if(x==null){
        if(this.pending==null)return this.holder.give();
        var item=this.pending;
        this.pending=null;
        return this.holder.send(item);
    }
    hits++;
    return this.holder.peer;
};
"#;
        [setup, VISIT, body].concat()
    }

    pub(super) fn transfer_setup() -> String {
        let source = clear_setup().replace(
            "this.next=null;this.key=0;",
            "this.next=null;this.key=0;this.kind=1;this.value=0;this.data=new Array(2);this.data[0]=17;this.data[1]=19;",
        ).replace("arg=1;this.key=this.key+1;",r#"
            arg=this.first;
            this.first=arg.next;
            if(this.first==null)this.x=zzEmpty;
            else this.x=zzFull;
        "#);
        let body = r#"
var bound=2,zzEmpty=2,zzFull=6,zzKind=8;
function Waiting(h){this.holder=h;this.pending=null;this.other=null;}
Waiting.prototype.route=function(input){
    if(input!=null){
        if(input.kind==zzKind)this.pending=input.join(this.pending);
        else this.other=input.join(this.other);
    }
    if(this.pending!=null){
        var value=this.pending.value,old;
        if(value<bound){
            if(this.other!=null){
                old=this.other;
                this.other=this.other.next;
                old.value=this.pending.data[value];
                this.pending.value=value+1;
                return this.holder.send(old);
            }
        }else{
            old=this.pending;
            this.pending=this.pending.next;
            return this.holder.send(old);
        }
    }
    return this.holder.give();
};
var h=new Holder(target,peer),wait=new Waiting(h);
var a=new Item(),b=new Item(),c=new Item();
head.task=wait;
h.send(a);h.send(b);h.send(c);target.first=null;
a.next=null;b.next=null;c.next=null;
"#;
        source + body
    }

    #[test]
    fn indexed_transfer_replays_aliases_short_arrays_and_late_misses() {
        if [
            "CONDITIONAL_UPDATE",
            "WALK_CALL",
            "FORWARD_LEAVES",
            "PACKED_WALK",
            "FORWARD_CALL",
            "INDEXED_UPDATE",
            "LEAF_RECHECK",
            "FORWARD_FIELDS",
        ]
        .iter()
        .any(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_some())
        {
            return;
        }
        let source = transfer_setup();
        let body = r#"
for(var i=0;i<16;++i){
    wait.pending=null;head.visit();
    wait.pending=a;a.value=0;wait.other=null;head.visit();
    target.first=null;head.x=zzGate;head.first=b;head.visit();
    target.first=null;a.value=2;head.visit();
}
function run(arg,prior){
    target.first=prior==null?null:prior;wait.pending=a;wait.other=null;head.x=zzGate;head.first=arg;
    try{list.walk()}catch(e){print(e,hits)}
    print(head.x,head.first===c,wait.other===null,target.first===arg,h.count,a.value,b.value,target.flags);
}
for(var i=0;i<16;++i){a.value=0;b.next=c;run(b);run(b);}
var earlier=new Item();
earlier.next=c;c.next=null;a.value=0;run(b,earlier);print(c.next===b);
a.value=0;run(a);
a.value=0;h.slots=[head];run(b);h.slots=[target];
a.value=0;h.count=268435455;run(b);
h.count=0;h.slots=[];a.value=0;run(b);
h.slots=[target];a.value=0;a.data=[];run(b);
a.data=new Array(3);a.data[0]=29;a.value=0;run(b);
a.data=[{},37];a.value=1;run(b);
delete a.data[1];a.value=1;run(b);
a.value=0;a.data=[-1.25];run(b);
a.value=0;
Object.defineProperty(a.data,"0",{get(){++hits;print(head.first===c,wait.other===null);throw 29;}});
b.next=c;run(b);
a.data=[22];a.value=0;
Item.prototype.join=function(list){++hits;print(head.first===c,head.x);throw 31;};
b.next=c;run(b);
"#;
        super::transfer::SELECTED.set(false);
        super::super::INLINE_ARRAY.set(false);
        for step in [u64::MAX, 1, 2, 4, 5, 6, 7, 8, 9, 23] {
            let run = |jit| run_source(&source, body, step, jit, true, "IBEX_JIT_NO_LEAF_RECHECK");
            assert_eq!(run(true), run(false), "step {step}");
        }
        if std::env::var_os("IBEX_JIT_NO_LEAF_TRANSFER").is_none() {
            assert!(super::transfer::SELECTED.get());
            assert_eq!(super::super::INLINE_ARRAY.get(), std::env::var_os("IBEX_JIT_NO_INLINE_ARRAY").is_none());
        }
    }

    #[test]
    fn projected_and_literal_clears_preserve_links_and_throw_sites() {
        if [
            "WALK_CALL",
            "FORWARD_LEAVES",
            "PACKED_WALK",
            "FORWARD_CALL",
            "INDEXED_UPDATE",
        ]
        .iter()
        .any(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_some())
        {
            return;
        }
        let source = clear_setup().replace(
            "this.next=null;this.key=0;",
            "this.next=null;this.key=0;this.value=2;",
        );
        let body = r#"
var bound=3;
function Waiting(h){this.holder=h;this.pending=null;this.other=null;}
Waiting.prototype.route=function(input){
    if(input!=null)this.other=input;
    if(this.pending!=null){
        var value=this.pending.value;
        if(value<bound){
            if(this.other!=null)return this.other;
        }else{
            var old=this.pending;
            this.pending=this.pending.next;
            return this.holder.send(old);
        }
    }
    return this.holder.give();
};
var h=new Holder(target,peer),plain=new Task(h),wait=new Waiting(h);
var a=new Item(),b=new Item();
for(var i=0;i<16;++i){
    head.task=plain;
    target.first=null;head.visit();plain.pending=b;head.visit();
    head.task=wait;
    wait.pending=null;head.visit();
    wait.pending=a;a.value=2;head.visit();
    wait.other=target;head.visit();wait.other=null;
    target.first=null;a.value=4;head.visit();
}
function run(t){
    head.task=t;target.first=null;t.pending=a;
    try{list.walk()}catch(e){print(e,hits)}
    print(t.pending===null,t.pending===b,target.first===a,h.count,peer.flags,target.flags);
}
for(var i=0;i<16;++i){run(plain);run(wait);}
a.next=b;run(wait);
a.next=undefined;run(wait);
a.next=null;h.count=268435455;run(wait);
h.count=0;
Object.defineProperty(a,'next',{get(){++hits;throw 19;}});
run(wait);
"#;
        SHARED_CLEAR.set(false);
        for step in [u64::MAX, 1, 2, 4, 5, 6, 7, 9, 23] {
            let run = |jit| run_source(&source, body, step, jit, true, "IBEX_JIT_NO_LEAF_RECHECK");
            assert_eq!(run(true), run(false), "step {step}");
        }
        if std::env::var_os("IBEX_JIT_NO_LEAF_RECHECK").is_none() {
            assert!(SHARED_CLEAR.get());
        }
    }

    #[test]
    fn nullish_calls_clear_once_and_keep_both_continuations() {
        let body = r#"
var h=new Holder(target,peer),task=new Task(h),list=new List(head);
var a=new Item(),b=new Item(),c=new Item();
head.task=task;
for(var j=0;j<12;j++){
    target.first=null;
    task.route(null);
    task.pending=a;task.route(null);
    task.pending=b;task.route(null);
    task.pending=c;task.route(null);
    task.route(1);
}
for(var i=0;i<15;i++){
    target.first=null;
    list.walk();
    task.pending=a;list.walk();
    task.pending=b;list.walk();
    task.pending=c;list.walk();
    print(target.first===a,a.next===b,b.next===c,task.pending===null,h.count,target.flags,peer.flags);
}

head.x=zzGate;
list.walk();
print(hits,head.key);
head.x=2;
h.count=268435455;target.first=null;task.pending=b;
list.walk();
print(h.count,task.pending===null,target.first===b);
h.count=0;task.pending=c;
Object.defineProperty(c,'key',{get(){++hits;throw 8;}});
try{list.walk()}catch(e){print(e,hits,task.pending===null,h.count)}
Node.prototype.mark=function(){this.flags+=3;};
list.walk();
print(peer.flags,hits);
Object.defineProperty(task,'pending',{get(){++hits;throw 19;}});
try{list.walk()}catch(e){print(e,hits)}
"#;
        compare(&(clear_setup() + body));
    }

    #[test]
    fn object_argument_forwards_the_staged_number_only_to_the_same_receiver() {
        let setup = r#"
var mask=1,limit=9,zzGate=4,toggle=8,zzEmpty=2,zzFull=6,zzStamp=16,hits=0;
"#;
        let visit = VISIT.replace(
            "arg=1;this.key=this.key+1;",
            r#"
            arg=this.first;
            this.first=arg.next;
            if(this.first==null)this.x=zzEmpty;
            else this.x=zzFull;
        "#,
        );
        let body = r#"
function Box(next){this.next=next;}
Node.prototype.flag=function(){this.x=this.x|zzStamp;};
function Holder(){this.count=0;this.peer=peer;this.current=head;}
Holder.prototype.give=function(){this.peer.mark();return this.peer;};
Holder.prototype.hold=function(){
    this.count++;
    this.current.flag();
    return this.current.next;
};
function Task(h){this.holder=h;this.saved=null;}
Task.prototype.route=function(input){
    if(input==null)return this.holder.give();
    this.saved=input;
    return this.holder.hold();
};
var h=new Holder(),task=new Task(h),a=new Box(null),b=new Box(a);
head.task=task;head.next=peer;target.next=peer;
for(var j=0;j<20;j++){
    head.x=2;head.visit();
    head.x=zzGate;head.first=j%2?a:b;head.visit();
}
for(var i=0;i<24;i++){
    head.x=zzGate;head.first=i%2?a:b;
    list.walk();
    print(head.x,head.first===a,task.saved===b,h.count);
}
function visit(){
    head.x=zzGate;head.first=b;task.saved=null;
    try{list.walk()}catch(e){print(e)}
    print(head.x,target.x,head.first===a,task.saved===b,h.count,hits);
}
h.current=target;visit();
h.current=head;h.count=268435455;visit();
h.count=0;head.next=null;visit();
head.next=peer;
zzStamp={valueOf(){print(head.x,task.saved===b,h.count);++hits;return 8;}};visit();
zzStamp=16;
Node.prototype.flag=function(){++hits;this.x+=10;};visit();
Object.defineProperty(h,'current',{get(){++hits;throw 19;}});visit();
"#;
        let source = [setup, &visit, body].concat();
        let check = |src: &str, step| {
            let run = |jit| run_source(src, "", step, jit, true, "IBEX_JIT_NO_PENDING_LEAVES");
            assert_eq!(run(true), run(false), "step {step}");
        };
        for step in [u64::MAX, 1, 2, 3, 4, 5, 6, 7, 23] {
            check(&source, step);
        }
        let xor = source
            .replace("this.x|zzStamp", "this.x^zzStamp")
            .replace("zzStamp=16", "zzStamp=-7");
        check(&xor, u64::MAX);
        let and = source
            .replace("this.x|zzStamp", "this.x&zzStamp")
            .replace("zzStamp=16", "zzStamp=4")
            .replace("this.count++;", "");
        check(&and, u64::MAX);
    }

    pub(super) const PICKER: &str = r#"
var zzFirst=0,zzSecond=1;
function Table(a,b,base){this.rows=[a,b];this.base=base;}
Table.prototype.pick=function(n){
    var selected=this.rows[n];
    if(selected==null)return selected;
    selected.mark();
    if(selected.key>this.base.key)return selected;
    return this.base;
};
Table.prototype.stop=function(){hits++;return null;};
function Picker(table){this.table=table;this.bits=31;this.count=100;}
Picker.prototype.route=function(input){
    this.count--;
    if(this.count==0)return this.table.stop();
    if((this.bits&1)==0){
        this.bits=this.bits>>2;
        return this.table.pick(zzFirst);
    }else{
        this.bits=(this.bits>>2)^13;
        return this.table.pick(zzSecond);
    }
};
"#;
    #[test]
    fn bit_selected_returns_replay_the_zero_edge_and_replaced_method() {
        if std::env::var_os("IBEX_JIT_NO_INDEXED_SELECT").is_some() {
            return;
        }
        let setup = r#"
var mask=1,limit=9,zzGate=4,toggle=8,hits=0;
"#;
        let body = r#"
var low=new Node(null,1),h=new Table(low,target,peer),task=new Picker(h);
head.task=task;
for(var j=0;j<20;++j){task.bits=j;task.route(null);}
task.count=1;task.route(null);task.count=100;
for(var i=0;i<32;++i){task.bits=i-15;list.walk();}
print(task.bits,task.count,low.flags,target.flags);
task.count=1;list.walk();
print(task.count);
task.bits={valueOf(){++hits;return 3;}};
list.walk();
print(task.bits,task.count,hits);
Node.prototype.mark=function(){this.flags=19;};
list.walk();
print(low.flags,target.flags,task.count);
Object.defineProperty(h,'rows',{get(){++hits;throw 7;}});
try{list.walk();}catch(e){print(e,hits,task.count);}
"#;
        compare(&[setup, VISIT, PICKER, body].concat());
    }
}
