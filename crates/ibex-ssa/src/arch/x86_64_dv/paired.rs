//! Reuse a checked prototype for adjacent tests of the same global constructor.
pub(crate) mod leaf;
pub(crate) mod mapper;
mod repeat;
#[cfg(test)]
pub(in crate::arch) use repeat::EMITTED_LOOKUP;
mod terminal;
pub(crate) use terminal::reject;
#[cfg(test)]
thread_local! {
    pub(in crate::arch) static EMITTED_SCAN_ENTRY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_SCAN_SUCCESS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_NESTED_REJECT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_BIND_LITERAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_BIND_SCAN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_BIND_REJECT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_BIND_TWO: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_REPEAT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_SHARED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_PRIMITIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_EDGE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_STRING_LIST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_COPY_LIST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_COPY_PREFIX: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_PRIVATE_DESCENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_VISIT_PROOF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_PUBLISHED_SCAN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_SCAN_BINDINGS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_VISIT_ROW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_TRAVERSAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_WALK_BINDINGS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_WALK_DEFER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_WALK_ROW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_VISIT_REPLAY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_CLOSED_COPY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_LOCAL_VISIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_LIST_FRAME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_COPY_TAIL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_ADVANCE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED_TERMINAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
use super::*;
use crate::{
    arch::{
        Label,
        x86_64::{ALLOC_GP, R_ROOTS},
        x86_64_call::check_tag,
        x86_64_slots::global,
    },
    hir::{HirBlock, HirFunction, HirInst, HirOp::*, Terminator},
    lir::LirFunction,
};

fn live<'a>(
    h: &'a HirFunction,
    block: &'a HirBlock,
) -> impl DoubleEndedIterator<Item = &'a HirInst> {
    block
        .insts
        .iter()
        .map(|id| &h.insts[id.0 as usize])
        .filter(|i| !i.dead)
}

// The native continuation can only bypass parameterless forward edges.
// Check liveness at both destinations, including recovery uses.
struct Branch {
    cond: ValId,
    yes: usize,
    no: usize,
}

impl Branch {
    fn select(block: &HirBlock) -> Option<Self> {
        if !block.params.is_empty() {
            return None;
        }
        Self::forward(block)
    }

    fn forward(block: &HirBlock) -> Option<Self> {
        let Terminator::Branch {
            cond,
            then_bb,
            else_bb,
            then_args,
            else_args,
            then_backedge: false,
            else_backedge: false,
        } = &block.term
        else {
            return None;
        };
        (then_args.is_empty() && else_args.is_empty()).then_some(Self {
            cond: *cond,
            yes: then_bb.0 as usize,
            no: else_bb.0 as usize,
        })
    }

    fn dead_after(&self, lir: &LirFunction, skipped: &[ValId]) -> bool {
        [self.yes, self.no]
            .into_iter()
            .all(|i| !lir.block_live_in[i].iter().any(|v| skipped.contains(v)))
    }
}

// Compare complete storage paths. In particular, equal overflow indices
// on objects of different capacities need not name the same property.
#[derive(PartialEq, Copy, Clone, Debug)]
struct Global {
    shape: u32,
    cap: u16,
    slot: u16,
    overflow: bool,
}

fn slot(k: u16) -> i32 {
    SVA_OFF_DATA as i32 + 4 * i32::from(k)
}

// Stage the current writable global overflow vector in RDI. No helper can
// mutate this storage between the checks and the final store.
fn global_slots(a: &mut X64Asm<'_>, shape: u32, cap: u16, max_slot: u16, restore: Label) {
    a.mov_rm32(Gpr::Rdi, R_VM, VM_OFF_GLOBAL_OBJ as i32);
    // @ref LLP 0032.002#2.4 — a writable global requires the entire
    // shape, kind and inline capacity and a clear frozen flag.
    if std::env::var_os("IBEX_JIT_NO_PROJECTED_LINK").is_none() {
        let expected = (u64::from(shape) << 32) | (u64::from(cap) << 16) | u64::from(CELL_OBJECT);
        a.mov_ri64(SCR0, expected);
        a.xor_rm64_sib(SCR0, R_CAGE, Gpr::Rdi, 0);
        // The signed immediate compares every bit in the shape word.
        a.test64_ri(SCR0, !0xff00 | C_FLAG_FROZEN as i32);
        a.jcc(Cc::Ne, restore);
    } else {
        a.cmp8_mi_sib(R_CAGE, Gpr::Rdi, 0, CELL_OBJECT);
        a.jcc(Cc::Ne, restore);
        a.cmp32_mi_sib(R_CAGE, Gpr::Rdi, 4, shape as i32);
        a.jcc(Cc::Ne, restore);
        a.mov_rm32_sib(SCR0, R_CAGE, Gpr::Rdi, 1, 0);
        a.test32_ri(SCR0, C_FLAG_FROZEN);
        a.jcc(Cc::Ne, restore);
        a.shr32_imm(SCR0, 16);
        a.cmp32_ri(SCR0, i32::from(cap));
        a.jcc(Cc::Ne, restore);
    }
    a.mov_rm32_sib(Gpr::Rdi, R_CAGE, Gpr::Rdi, 1, OBJ_OFF_OVERFLOW as i32);
    a.test32_rr(Gpr::Rdi, Gpr::Rdi);
    a.jcc(Cc::E, restore);
    a.cmp32_mi_sib(R_CAGE, Gpr::Rdi, SVA_OFF_LEN as i32, i32::from(max_slot));
    a.jcc(Cc::Be, restore);
}

fn test(
    h: &HirFunction,
    [global, guard, field, test]: [&HirInst; 4],
    cond: ValId,
) -> Option<(Global, ValId)> {
    let GuardObjShape {
        val,
        shape_id,
        min_inline_cap,
        ..
    } = guard.op
    else {
        return None;
    };
    let (obj, slot, overflow) = match field.op {
        LoadObjOverflowSlot { obj, ov_slot, .. } if h.overflow_caps.contains_key(&shape_id) => {
            (obj, ov_slot, true)
        }
        LoadObjSlot { obj, slot } if slot < min_inline_cap => (obj, slot, false),
        _ => return None,
    };
    let TaggedInstanceOf { lhs, rhs, inline_regs: 0, .. } = test.op else {
        return None;
    };
    if !matches!(global.op, LoadGlobal)
        || val != global.val
        || obj != guard.val
        || rhs != field.val
        || test.val != cond
        || !matches!(h.inst(lhs).op, EntryReg(_))
    {
        return None;
    }
    Some((
        Global {
            shape: shape_id,
            cap: min_inline_cap,
            slot,
            overflow,
        },
        lhs,
    ))
}

// @ref LLP 0032.002#2.4 — reached only on an ordinary direct instance hit.
// SCR2 holds the checked nonzero prototype. No effect or safepoint separates
// the two tests. Rejoin before the second test if a chain walk is required.
pub(super) fn emit(
    a: &mut X64Asm<'_>,
    h: &HirFunction,
    lir: &LirFunction,
    labels: &[Label],
    first: ValId,
) -> Option<()> {
    let source = h
        .blocks
        .iter()
        .find(|block| matches!(block.term,Terminator::Branch{cond,..} if cond==first))?;
    let second = Branch::select(source)?.yes;
    let block = &h.blocks[second];
    if block.preds != [source.id] || lir.block_live_in[second].contains(&first) {
        return None;
    }
    let mut before = live(h, source).rev();
    let check = before.next()?;
    let field = before.next()?;
    let guard = before.next()?;
    let (constructor, x) = test(h, [before.next()?, guard, field, check], first)?;
    let next = Branch::select(block)?;
    let mut after = live(h, block);
    let steps = [after.next()?, after.next()?, after.next()?, after.next()?];
    let (other, y) = test(h, steps, next.cond)?;
    let Loc::RootSlot(root) = lir.val_loc[y.0 as usize] else {
        return None;
    };
    if constructor != other
        || after.next().is_some()
        || !next.dead_after(lir, &steps.map(|i| i.val))
        || std::env::var_os("IBEX_JIT_NO_INSTANCE_PAIR").is_some()
    {
        return None;
    }
    a.mov_rm64(SCR0, R_ROOTS, i32::from(root) * 8);
    check_tag(a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, labels[next.no]);
    a.mov32_rr(SCR1, SCR0);
    a.cmp8_mi_sib(R_CAGE, SCR1, 0, CELL_OBJECT);
    a.jcc(Cc::Ne, labels[second]);
    a.cmp_rm_sib(false, SCR2, R_CAGE, SCR1, OBJ_OFF_PROTO as i32);
    a.jcc(Cc::Ne, labels[second]);
    if compare(
        a,
        h,
        lir,
        labels,
        next.yes,
        [y, x],
        (source.id == h.blocks[0].id).then_some(&constructor),
    )
    .is_none()
    {
        a.jmp(labels[next.yes]);
    }
    Some(())
}

#[derive(Clone, Copy, Debug)]
struct Field {
    shape: u32,
    cap: u16,
    slot: u16,
    dst: Gpr,
    value: ValId,
    guard: ValId,
}

impl Field {
    fn select(
        h: &HirFunction,
        lir: &LirFunction,
        receiver: ValId,
        guard: &HirInst,
        read: &HirInst,
    ) -> Option<Self> {
        let GuardObjShape {
            val,
            shape_id: shape,
            min_inline_cap: cap,
            ..
        } = guard.op
        else {
            return None;
        };
        let LoadObjSlot { obj, slot } = read.op else {
            return None;
        };
        let Loc::GpReg(reg) = lir.val_loc[guard.val.0 as usize] else {
            return None;
        };
        if val != receiver
            || obj != guard.val
            || slot >= cap
            || h.overflow_caps.contains_key(&shape)
        {
            return None;
        }
        Some(Self {
            shape,
            cap,
            slot,
            dst: ALLOC_GP[reg as usize],
            value: read.val,
            guard: guard.val,
        })
    }

    // Both receivers are ordinary objects. Only packed object references
    // support identity comparison without unpacking or invoking a helper.
    fn read(&self, a: &mut X64Asm<'_>, src: Gpr, raw: Gpr, miss: Label) {
        const {
            assert!(SV_TAG_OBJECT == 0 && SV_EMPTY_BITS & SV_TAG_MASK != 0);
        }
        a.mov32_rr(raw, src);
        a.cmp32_mi_sib(R_CAGE, raw, 4, self.shape as i32);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi_sib(R_CAGE, raw, 0, i32::from(self.cap) << 16);
        a.jcc(Cc::B, miss);
        a.mov_rm32_sib(
            raw,
            R_CAGE,
            raw,
            1,
            OBJ_OFF_SLOTS as i32 + 4 * i32::from(self.slot),
        );
        a.test32_ri(raw, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
    }
}

fn compare(
    a: &mut X64Asm<'_>,
    h: &HirFunction,
    lir: &LirFunction,
    labels: &[Label],
    bi: usize,
    [y, x]: [ValId; 2],
    constructor: Option<&Global>,
) -> Option<()> {
    let block = &h.blocks[bi];
    let branch = Branch::select(block)?;
    let mut it = live(h, block);
    let left = Field::select(h, lir, y, it.next()?, it.next()?)?;
    let right = Field::select(h, lir, x, it.next()?, it.next()?)?;
    let cmp = it.next()?;
    let (p, q, cc) = match cmp.op {
        TaggedStrictNeq { a, b } => (a, b, Cc::Ne),
        TaggedStrictEq { a, b } => (a, b, Cc::E),
        _ => return None,
    };
    let Loc::RootSlot(root) = lir.val_loc[x.0 as usize] else {
        return None;
    };
    if cmp.val != branch.cond
        || it.next().is_some()
        || [p, q] != [left.value, right.value]
        || !branch.dead_after(lir, &[p, q, cmp.val])
        || std::env::var_os("IBEX_JIT_NO_INSTANCE_FIELDS").is_some()
    {
        return None;
    }
    a.mov_rm64(SCR2, R_ROOTS, i32::from(root) * 8);
    left.read(a, SCR0, SCR1, labels[bi]);
    right.read(a, SCR2, SCR3, labels[bi]);
    // Publish the original guard outputs after both reads succeed.
    a.mov_rr(left.dst, SCR0);
    a.mov_rr(right.dst, SCR2);
    a.cmp32_rr(SCR1, SCR3);
    a.jcc(cc, labels[branch.yes]);
    if cc == Cc::Ne
        && std::env::var_os("IBEX_JIT_NO_PAIR_CHILD").is_none()
        && let Some(constructor) = constructor
        && let Some(child) = Child::select(h, lir, &branch, [&left, &right], constructor)
    {
        #[cfg(test)]
        super::EMITTED_CHILD.set(true);
        let deeper = terminal::two::select_nested(
            h,
            lir,
            &h.blocks[branch.no],
            &child,
            [left.dst, right.dst],
        );
        let miss = labels[branch.no];
        let equal = if deeper.is_some() {
            a.buf.new_label()
        } else {
            miss
        };
        child.emit(a, [&left, &right], miss, equal, lir.num_root_slots);
        a.jmp(labels[branch.yes]);
        if let Some(nested) = deeper {
            a.buf.bind(equal);
            nested.emit(a, labels, &child, lir.num_root_slots, miss);
        }
    } else {
        a.jmp(labels[branch.no]);
    }
    Some(())
}

// @ref LLP 0032.002#2.4 — a failed comparison on the first recursive
// child can finish the parent before entering either cursor loop.
#[derive(Clone, Copy, Debug)]
struct Child {
    method: crate::arch::x86_64_method::Method,
    callee: (bool, u16),
    next: [u16; 2],
    cursor: [(u32, u16); 2],
    advances: bool,
}

fn returns_false(h: &HirFunction, b: &HirBlock) -> bool {
    let mut it = live(h, b);
    let Some(i) = it.next() else {
        return false;
    };
    matches!(i.op, ConstTagged(VAL_ETAG_FALSE))
        && it.next().is_none()
        && matches!(b.term, Terminator::Return(v) if v == i.val)
}

fn nonnull(h: &HirFunction, block: &HirBlock, cursor: ValId, null: ValId) -> Option<usize> {
    let Terminator::Branch {
        cond,
        then_bb,
        then_args,
        then_backedge: false,
        ..
    } = &block.term
    else {
        return None;
    };
    let mut it = live(h, block);
    let cmp = it.next()?;
    (it.next().is_none()
        && cmp.val == *cond
        && then_args.is_empty()
        && matches!(cmp.op, TaggedStrictNeq { a, b } if a == cursor && b == null))
    .then_some(then_bb.0 as usize)
}

// Only an outside caller has a spare scratch register while checking
// each chain. A primitive exit is valid only on the final child load.
#[derive(Clone, Copy)]
struct CallerProbe {
    // The projected scan checked the reserved word at offset zero.
    zero_checked: bool,
    // The projected wrapper has already checked the first link.
    published: Option<Label>,
    temp: Gpr,
    primitive: Label,
}

impl Child {
    fn select(
        h: &HirFunction,
        lir: &LirFunction,
        branch: &Branch,
        fields: [&Field; 2],
        constructor: &Global,
    ) -> Option<Self> {
        if h.has_exc_handlers || h.entry_bc_pc != 0 || !returns_false(h, &h.blocks[branch.yes]) {
            return None;
        }
        // Require the paired prefix to start at entry with exactly these
        // two inputs. The child's checks then refer to the same arguments.
        let mut start = live(h, &h.blocks[0]);
        for (i, f) in fields.iter().enumerate() {
            let param = start.next()?;
            if !matches!(param.op, EntryReg(n) if n as usize == i)
                || !matches!(h.inst(f.guard).op, GuardObjShape { val, .. } if val == param.val)
            {
                return None;
            }
        }
        // The remaining entry operations are exactly the four checked by test().
        if start.count() != 4 {
            return None;
        }
        let init = &h.blocks[branch.no];
        let Terminator::Jump {
            target,
            args,
            is_backedge: false,
        } = &init.term
        else {
            return None;
        };
        let [x, y] = args.as_slice() else {
            return None;
        };
        let mut it = live(h, init);
        let mut tail = |i: usize, expected: &ValId| {
            let f = it.next()?;
            let LoadObjSlot { obj, slot } = f.op else {
                return None;
            };
            (f.val == *expected && obj == fields[i].guard && slot < fields[i].cap).then_some(slot)
        };
        let next = [tail(0, x)?, tail(1, y)?];
        let (n, m) = (it.next()?, it.next()?);
        if !matches!(n.op, ConstTagged(VAL_ETAG_NULL))
            || !matches!(m.op, ConstTagged(VAL_ETAG_NULL))
            || it.next().is_some()
        {
            return None;
        }
        let guard = &h.blocks[target.0 as usize];
        let &[p, q] = guard.params.as_slice() else {
            return None;
        };
        let second = &h.blocks[nonnull(h, guard, p, n.val)?];
        let body = &h.blocks[nonnull(h, second, q, m.val)?];
        let check = Branch::select(body)?;
        let mut it = live(h, body);
        let (base, g, read) = (it.next()?, it.next()?, it.next()?);
        if !matches!(base.op, LoadGlobal)
            || !matches!(g.op, GuardObjShape { val, shape_id, .. } if val == base.val && shape_id == constructor.shape)
        {
            return None;
        }
        // The earlier constructor lookup proved this storage and length.
        // A live read is still necessary when the binding changes in place.
        let callee = match read.op {
            LoadObjOverflowSlot { obj, ov_slot, .. }
                if constructor.overflow && obj == g.val && ov_slot <= constructor.slot =>
            {
                (true, ov_slot)
            }
            LoadObjSlot { obj, slot }
                if !constructor.overflow && obj == g.val && slot < constructor.cap =>
            {
                (false, slot)
            }
            _ => return None,
        };
        let mut head = |input| {
            let (g, r) = (it.next()?, it.next()?);
            let GuardObjShape {
                val,
                shape_id,
                min_inline_cap,
                ..
            } = g.op
            else {
                return None;
            };
            let LoadObjSlot { obj, slot } = r.op else {
                return None;
            };
            (val == input
                && obj == g.val
                && slot < min_inline_cap
                && !h.overflow_caps.contains_key(&shape_id))
            .then_some(((shape_id, slot), r.val))
        };
        let ((cx, ax), (cy, ay)) = (head(p)?, head(q)?);
        let (undef, call, no, cmp) = (it.next()?, it.next()?, it.next()?, it.next()?);
        if it.next().is_some()
            || !matches!(undef.op, ConstTagged(VAL_ETAG_UNDEFINED))
            || !matches!(&call.op, Call { callee, this_val, args, .. } if *callee == read.val && *this_val == undef.val && args == &[ax, ay])
            || !matches!(no.op, ConstTagged(VAL_ETAG_FALSE))
            || !matches!(cmp.op, TaggedStrictEq { a, b } if a == call.val && b == no.val)
            || check.cond != cmp.val
            || !returns_false(h, &h.blocks[check.yes])
        {
            return None;
        }
        let method = *lir
            .methods
            .iter()
            .find(|m| m.result == call.val && m.id == h.fn_id)?;
        Some(Self {
            method,
            callee,
            next,
            cursor: [cx, cy],
            advances: terminal::advance::advances(
                h,
                &h.blocks[check.no],
                target.0 as usize,
                [cx, cy],
                next,
            ),
        })
    }

    fn check_cell(
        a: &mut X64Asm<'_>,
        reg: Gpr,
        shape: u32,
        cap: u16,
        temp: Option<Gpr>,
        miss: Label,
    ) {
        // @ref LLP 0032.001#2.1 — include every shape and capacity bit.
        if !temp.is_some_and(|temp| {
            crate::arch::x86_64_slots::global::compact(
                a,
                [R_CAGE, reg, temp],
                shape,
                cap,
                miss,
                miss,
            )
        }) {
            a.cmp8_mi_sib(R_CAGE, reg, 0, CELL_OBJECT);
            a.jcc(Cc::Ne, miss);
            a.cmp32_mi_sib(R_CAGE, reg, 4, shape as i32);
            a.jcc(Cc::Ne, miss);
            a.cmp32_mi_sib(R_CAGE, reg, 0, i32::from(cap) << 16);
            a.jcc(Cc::B, miss);
        }
    }

    fn child_key(
        &self,
        a: &mut X64Asm<'_>,
        i: usize,
        field: &Field,
        reg: Gpr,
        miss: Label,
        caller: Option<CallerProbe>,
    ) {
        let offset = |n: u16| OBJ_OFF_SLOTS as i32 + 4 * i32::from(n);
        a.mov_rm32_sib(reg, R_CAGE, reg, 1, offset(self.next[i]));
        let (shape, slot) = self.cursor[i];
        for (s, k, cap, child) in [
            (shape, slot, slot + 1, false),
            (field.shape, field.slot, field.cap, true),
        ] {
            if child && let Some(entry) = caller.and_then(|p| p.published) {
                a.buf.bind(entry);
            }
            a.test32_ri(reg, SV_TAG_MASK);
            let other = if child {
                caller.map_or(miss, |probe| probe.primitive)
            } else {
                miss
            };
            a.jcc(Cc::Ne, other);
            if !caller.is_some_and(|p| p.zero_checked) {
                a.test32_rr(reg, reg);
                a.jcc(Cc::E, miss);
            }
            if let Some(probe) = caller.filter(|_| {
                cap <= 4 && std::env::var_os("IBEX_JIT_NO_SHARED_KEYS").is_none()
            }) {
                global::small_record(a, reg, probe.temp, s, miss);
            } else {
                Self::check_cell(a, reg, s, cap, caller.map(|p| p.temp), miss);
            }
            if child {
                a.cmp_rm_sib(false, SCR2, R_CAGE, reg, OBJ_OFF_PROTO as i32);
                a.jcc(Cc::Ne, miss);
            }
            a.mov_rm32_sib(reg, R_CAGE, reg, 1, offset(k));
        }
        a.test32_ri(reg, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
    }

    fn emit(&self, a: &mut X64Asm<'_>, fields: [&Field; 2], miss: Label, equal: Label, roots: u16) {
        // The straight-line probe has neither helpers nor safepoints.
        // Read both live inputs before walking the two child chains.
        a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        let (overflow, slot) = self.callee;
        let base = if overflow {
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_OVERFLOW as i32);
            SVA_OFF_DATA
        } else {
            OBJ_OFF_SLOTS
        };
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, base as i32 + 4 * i32::from(slot));
        a.mov32_rr(SCR2, fields[0].dst);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, OBJ_OFF_PROTO as i32);
        for (i, reg) in [SCR1, SCR3].into_iter().enumerate() {
            let field = fields[i];
            a.mov32_rr(reg, field.dst);
            self.child_key(a, i, field, reg, miss, None);
        }
        a.cmp32_rr(SCR1, SCR3);
        a.jcc(Cc::E, equal);
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        self.method.closure(a, miss);
        self.method.prepare(a, miss, None);
        // R_ROOTS is this activation's base. Reserve capacity for two
        // identical windows without publishing either child stack.
        a.lea(SCR0, R_ROOTS, i32::from(roots) * 16);
        a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
        a.jcc(Cc::A, miss);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    }
}

// @ref LLP 0032.002#2.4 — retain the most recently compiled recursive
// comparison as an inline candidate. Never retain a closure or entry address.
use crate::{
    arch::{
        x86_64_baseline::access::pairs::InstanceSite,
        x86_64_method::{Method, guard_slot},
    },
    driver_jit::JitEngine,
};
use ibex_vm::Vm;

#[derive(Clone, Debug)]
pub(crate) struct Predicate {
    module: u32,
    bytes: std::sync::Weak<[u8]>,
    id: u32,
    global: Global,
    instance: InstanceSite,
    fields: [Field; 2],
    child: Child,
    binding: Option<terminal::Plan>,
    after_one: Option<terminal::reject::Reject>,
    after_two: Option<terminal::two::AfterTwo>,
    primitive_false: bool,
    roots: u16,
}

// Keep at most one proof of each kind. All borrow the identity of the
// module's bytecode and are discarded when the JIT retires its slabs.
#[derive(Default)]
pub(crate) struct Plans {
    predicate: Option<Box<Predicate>>,
    leaf_copy: Option<Box<leaf::Plan>>,
    mapper: Option<Box<mapper::Plan>>,
}

impl Plans {
    pub(crate) fn reclaim(&mut self) {
        if self.predicate.as_ref().is_some_and(|p| p.bytes.strong_count() == 0) {
            self.predicate = None;
        }
        if self.leaf_copy.as_ref().is_some_and(|p| p.bytes.strong_count() == 0) {
            self.leaf_copy = None;
        }
        if self.mapper.as_ref().is_some_and(|p| p.bytes.strong_count() == 0) {
            self.mapper = None;
        }
    }

    pub(crate) fn remember(vm: &mut Vm, module: u32, h: &HirFunction, lir: &LirFunction) {
        if lir.instances.is_empty() {
            return;
        }
        let predicate = (lir.instances.len() >= 2)
            .then(|| Predicate::select(vm, module, h, lir))
            .flatten();
        if let Some(engine) = vm
            .jit_engine_state
            .as_mut()
            .and_then(|e| e.downcast_mut::<JitEngine>())
        {
            if let Some(p) = predicate {
                engine.paired.predicate = Some(Box::new(p));
            }
            if let Some(p) = &lir.leaf_copy
                && p.id == h.fn_id && p.module == module
            {
                engine.paired.leaf_copy = Some(p.clone());
            }
            if let Some(p) = &lir.mapper
                && p.id == h.fn_id && p.module == module
            {
                engine.paired.mapper = Some(p.clone());
            }
        }
    }
}

impl Predicate {
    pub(crate) fn for_caller(
        vm: &Vm,
        module: u32,
        h: &HirFunction,
        lir: &LirFunction,
    ) -> Option<Box<Self>> {
        let p = vm
            .jit_engine_state
            .as_ref()?
            .downcast_ref::<JitEngine>()?
            .paired
            .predicate
            .as_ref()?;
        // Appended modules can be replaced at the same index on a realm reset.
        (p.module == module
            && h.fn_id != p.id
            && lir.methods.iter().any(|m| m.id == p.id)
            && std::sync::Arc::ptr_eq(&p.bytes.upgrade()?, &vm.modules.get(module as usize)?.bytes)
            && std::env::var_os("IBEX_JIT_NO_INLINE_MISMATCH").is_none())
        .then(|| p.clone())
    }

    fn select(vm: &Vm, module: u32, h: &HirFunction, lir: &LirFunction) -> Option<Self> {
        let entry = h.blocks.first()?;
        let first = Branch::select(entry)?;
        let second = &h.blocks[first.yes];
        let next = Branch::select(second)?;
        let instance = *lir.instances.iter().find(|i| i.result == first.cond)?;
        let mut start = live(h, entry).skip(2);
        let (mut global, x) = test(
            h,
            [start.next()?, start.next()?, start.next()?, start.next()?],
            first.cond,
        )?;
        let mut after = live(h, second);
        let (other, y) = test(
            h,
            [after.next()?, after.next()?, after.next()?, after.next()?],
            next.cond,
        )?;
        if after.next().is_some() || global != other {
            return None;
        }
        let cmp = &h.blocks[next.yes];
        let branch = Branch::select(cmp)?;
        let mut it = live(h, cmp);
        let left = Field::select(h, lir, y, it.next()?, it.next()?)?;
        let right = Field::select(h, lir, x, it.next()?, it.next()?)?;
        let condition = it.next()?;
        if it.next().is_some()
            || condition.val != branch.cond
            || !matches!(condition.op, TaggedStrictNeq { a, b } if a == left.value && b == right.value)
        {
            return None;
        }
        let child = Child::select(h, lir, &branch, [&left, &right], &global)?;
        if global.overflow {
            global.cap = u16::try_from(*h.overflow_caps.get(&global.shape)?).ok()?;
        } else if h.overflow_caps.contains_key(&global.shape) {
            return None;
        }
        Some(Self {
            module,
            bytes: std::sync::Arc::downgrade(&vm.modules.get(module as usize)?.bytes),
            id: h.fn_id,
            global,
            instance,
            fields: [left, right],
            child,
            binding: (child.advances
                && child.callee.0
                && std::env::var_os("IBEX_JIT_NO_BIND_ADVANCE").is_none())
            .then(|| terminal::select(h, lir))
            .flatten(),
            after_one: lir.lookup_reject.filter(|r| {
                r.field == 1 && r.strings.is_some()
                    && std::env::var_os("IBEX_JIT_NO_BIND_LITERAL").is_none()
            }),
            after_two: terminal::two::AfterTwo::select(
                h,
                lir,
                &h.blocks[branch.no],
                &child,
                [left, right],
            ),
            primitive_false: returns_false(h, &h.blocks[next.no])
                && std::env::var_os("IBEX_JIT_NO_PAIR_LEAF").is_none(),
            roots: lir.num_root_slots,
        })
    }
}

impl X64Emitter<'_> {
    // A proven false return can consume a final strict comparison directly.
    // The incoming parameters have already been assigned. Neither outgoing
    // edge can need moves or any of the skipped values for recovery.
    fn false_edge(&self, result: ValId) -> Option<Label> {
        let block = self.hir.blocks.iter().find(|b| {
            matches!(b.term, Terminator::Branch { .. })
                && live(self.hir, b).rev().take(3).any(|i| i.val == result)
        })?;
        let branch = Branch::forward(block)?;
        let mut tail = live(self.hir, block).rev();
        let cmp = tail.next()?;
        let (a, b, target) = match cmp.op {
            TaggedStrictEq { a, b } => (a, b, branch.yes),
            TaggedStrictNeq { a, b } => (a, b, branch.no),
            _ => return None,
        };
        let mut call = tail.next()?;
        if call.val == b && branch.dead_after(self.lir, &[b]) {
            call = tail.next()?;
        }
        (call.val == result
            && a == result
            && matches!(self.hir.inst(b).op, ConstTagged(VAL_ETAG_FALSE))
            && branch.cond == cmp.val
            && branch.dead_after(self.lir, &[result, cmp.val]))
        .then_some(self.bb_labels[target])
    }

    pub(in crate::arch) fn emit_mismatch(
        &mut self,
        p: Method,
        args: &[ValId],
        miss: Label,
        hit: Label,
    ) {
        if p.shape != 0 || self.projected == Some(p.result) {
            return;
        }
        if let [input] = args {
            leaf::emit(self, p, *input, hit);
            return;
        }
        let [left, right] = args else {
            return;
        };
        mapper::emit(self, p, *left, *right, hit);
        if p.id == self.hir.fn_id {
            terminal::emit(self, p, [*left, *right], hit);
            return;
        }
        let Some(plan) = self.lir.predicate.as_deref().filter(|q| q.id == p.id) else {
            return;
        };
        let edge = if plan.primitive_false {
            self.false_edge(p.result)
        } else {
            None
        };
        let retry = self.buf.new_label();
        let global = plan.global;
        let small = plan.fields.iter().all(|f| f.cap <= 4)
            && std::env::var_os("IBEX_JIT_NO_SHARED_KEYS").is_none();
        let scan =
            if small && edge.is_some() && std::env::var_os("IBEX_JIT_NO_REPEAT_KEYS").is_none() {
                repeat::select(self, p.result, *left, *right)
            } else {
                None
            };
        // Try packed keys before any constructor lookup. If the
        // comparison is inconclusive, retry the ordinary call.
        self.load_gp(SCR0, *right);
        plan.fields[1].parent_key(&mut X64Asm::new(&mut self.buf), true, small, retry);
        self.load_gp(SCR0, *left);
        let mut a = X64Asm::new(&mut self.buf);
        plan.fields[0].parent_key(&mut a, false, small, retry);
        let one = a.buf.new_label();
        let finish = a.buf.new_label();
        a.cmp32_rr(SCR1, SCR3);
        a.jcc(Cc::Ne, one);
        self.load_gp(SCR3, *right);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov32_rr(SCR3, SCR3);
        let binding = plan
            .binding
            .as_ref()
            .zip(edge)
            .map(|(plan, done)| (plan, done, a.buf.new_label()));
        let right_probe = plan.primitive_false.then_some(CallerProbe {
            zero_checked: false,
            published: None,
            temp: SCR1,
            primitive: binding.map_or(retry, |(_, _, l)| l),
        });
        plan.child
            .child_key(&mut a, 1, &plan.fields[1], SCR3, retry, right_probe);
        a.mov32_rr(SCR1, SCR0);
        let primitive = plan.primitive_false.then(|| a.buf.new_label());
        let left_probe = primitive.map(|label| CallerProbe {
            zero_checked: false,
            published: None,
            temp: SCR0,
            primitive: label,
        });
        plan.child
            .child_key(&mut a, 0, &plan.fields[0], SCR1, retry, left_probe);
        a.cmp32_rr(SCR1, SCR3);
        if let Some(primitive) = primitive {
            #[cfg(test)]
            EMITTED_PRIMITIVE.set(true);
            // @ref LLP 0032.002#2.4 — the right child has the same
            // prototype as its parent. A primitive left child fails
            // the second instance test once the live constructor and
            // recursive target pass the common checks below.
            let mismatch = a.buf.new_label();
            a.jcc(Cc::Ne, mismatch);
            a.jmp(retry);
            a.buf.bind(primitive);
            const {
                assert!(SV_TAG_OBJECT == 0 && SV_TAG_STRING == 1 && ibex_value::STAG_BIGINT == 2);
                assert!(SV_TAG_BOXED_DOUBLE == 3 && SV_TAG_SMI == 4);
            }
            // Tags 1..=4 are strings, bigints, boxed doubles and small
            // integers. Keep internal cells and empty slots on the miss.
            a.and32_ri(SCR1, SV_TAG_MASK);
            a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
            a.jcc(Cc::A, retry);
            a.buf.bind(mismatch);
        } else {
            a.jcc(Cc::E, retry);
        }
        if !small {
            let (overflow, slot) = plan.child.callee;
            a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
            a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_OBJECT);
            a.jcc(Cc::Ne, retry);
            guard_slot(&mut a, retry, slot, overflow);
            a.cmp32_rr(SCR0, Gpr::Rdi);
            a.jcc(Cc::Ne, retry);
        }
        if scan.is_some() {
            // The left key is a packed object or a primitive tag. Either
            // stays valid through these checks, which cannot collect.
            a.movq_xmm_gpr(crate::arch::x86_64::F_SCR1, SCR1);
        }
        a.mov_ri32(Gpr::Rdi, 2);
        a.jmp(finish);
        a.buf.bind(one);
        a.mov_ri32(Gpr::Rdi, 1);
        a.buf.bind(finish);
        let restore = a.buf.new_label();
        let skip = if small {
            plan.shared_constructor(&mut a, restore);
            None
        } else {
            a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
            a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_OBJECT);
            a.jcc(Cc::Ne, restore);
            a.cmp32_mi_sib(R_CAGE, SCR0, 4, global.shape as i32);
            a.jcc(Cc::Ne, restore);
            if global.overflow {
                a.movzx_rm16_sib(SCR1, R_CAGE, SCR0, 1, 2);
                a.cmp32_ri(SCR1, i32::from(global.cap));
                a.jcc(Cc::Ne, restore);
            }
            guard_slot(&mut a, restore, global.slot, global.overflow);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, restore);
            a.mov32_rr(SCR2, SCR0);
            self.load_gp(SCR0, *right);
            let mut a = X64Asm::new(&mut self.buf);
            Some(
                InstanceSite::emit(
                    &[plan.instance],
                    &mut a,
                    plan.instance.result,
                    restore,
                    restore,
                )
                .unwrap(),
            )
        };
        let mut a = X64Asm::new(&mut self.buf);
        // Neither successful trace contains a safepoint. Conservatively
        // require room for both activations before charging either one.
        if small {
            p.check_entry(&mut a, miss, 1);
            a.lea(SCR2, R_FP, SIZE_CALL_FRAME as i32);
            a.movzx_rm16(SCR3, R_FP, FP_OFF_NUM_REGS as i32);
            a.mov_rm64(SCR0, R_FP, FP_OFF_REGS as i32);
            a.lea_sib(SCR3, SCR0, SCR3, 8, 0);
        } else {
            p.prepare(&mut a, miss, None);
            a.cmp32_mi(R_VM, VM_OFF_JIT_DEPTH as i32, C_AOT_MAX_DEPTH as i32 - 1);
            a.jcc(Cc::Ae, miss);
        }
        a.lea(SCR0, SCR2, SIZE_CALL_FRAME as i32);
        a.cmp_rm64(SCR0, R_VM, VM_OFF_FRAMES_END as i32);
        a.jcc(Cc::Ae, miss);
        a.lea(SCR0, SCR3, i32::from(p.regs) * 16);
        a.cmp_rm64(SCR0, R_VM, VM_OFF_REG_STACK_END as i32);
        a.jcc(Cc::A, miss);
        a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_SP as i32);
        a.lea(SCR0, SCR0, i32::from(plan.roots) * 16);
        a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
        a.jcc(Cc::A, miss);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.cmp32_ri(SCR0, 2);
        a.jcc(Cc::Be, miss);
        a.sub32_rr(SCR0, Gpr::Rdi);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        let mut continued = None;
        if let Some(label) = edge {
            #[cfg(test)]
            EMITTED_EDGE.set(true);
            if let Some(scan) = scan {
                continued = repeat::emit(&mut a, &scan, plan, label, None);
            } else {
                a.jmp(label);
            }
        } else {
            a.mov_ri64(SCR0, VAL_ETAG_FALSE);
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
            a.jmp(hit);
        }
        if let Some((binding, done, start)) = binding {
            #[cfg(test)]
            EMITTED_ADVANCE.set(true);
            a.buf.bind(start);
            binding.bind_then_fail(self, plan, *right, restore, continued.unwrap_or(done));
        }
        let mut a = X64Asm::new(&mut self.buf);
        if let Some(label) = skip {
            a.buf.bind(label);
        }
        a.buf.bind(restore);
        a.mov_rm64(Gpr::Rdi, Gpr::Rbp, OFF_TMP_OUT);
        a.buf.bind(retry);
    }
}

// @ref LLP 0032.002#2.4 — the unmodified left offset, right key and
// common prototype survive until the child walk. No receiver can move.
impl Field {
    fn parent_key(&self, a: &mut X64Asm<'_>, right: bool, small: bool, retry: Label) {
        check_tag(a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, retry);
        let object = match (right, small) {
            (true, true) => SCR3,
            (true, false) => SCR2,
            (false, true) => SCR0,
            (false, false) => SCR1,
        };
        a.mov32_rr(object, SCR0);
        if small {
            global::small_record(a, object, SCR1, self.shape, retry);
        } else {
            a.cmp8_mi_sib(R_CAGE, object, 0, CELL_OBJECT);
            a.jcc(Cc::Ne, retry);
        }
        if right {
            a.mov_rm32_sib(SCR2, R_CAGE, object, 1, OBJ_OFF_PROTO as i32);
        } else {
            a.cmp_rm_sib(false, SCR2, R_CAGE, object, OBJ_OFF_PROTO as i32);
            a.jcc(Cc::Ne, retry);
        }
        let key = if right { SCR3 } else { SCR1 };
        if !small {
            return self.read(a, SCR0, key, retry);
        }
        let offset = OBJ_OFF_SLOTS as i32 + 4 * i32::from(self.slot);
        a.mov_rm32_sib(key, R_CAGE, object, 1, offset);
        a.test32_ri(key, SV_TAG_MASK);
        a.jcc(Cc::Ne, retry);
    }
}

impl Predicate {
    // Child::select proves both globals use this storage, and that
    // checking the constructor also bounds the recursive slot. Demand
    // the saved target even on the first mismatch. A stale target merely
    // sends that case through the ordinary call.
    fn shared_constructor(&self, a: &mut X64Asm<'_>, restore: Label) {
        #[cfg(test)]
        EMITTED_SHARED.set(true);
        let g = self.global;
        let (overflow, target) = self.child.callee;
        debug_assert_eq!(g.overflow, overflow);
        a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        let base = if overflow {
            debug_assert!(target <= g.slot);
            global::guard(a, R_CAGE, SCR0, SCR1, g.shape, g.cap, restore);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_OVERFLOW as i32);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, restore);
            a.cmp32_mi_sib(R_CAGE, SCR0, SVA_OFF_LEN as i32, i32::from(g.slot));
            a.jcc(Cc::Be, restore);
            SVA_OFF_DATA
        } else {
            debug_assert!(target < g.cap && g.slot < g.cap);
            Child::check_cell(a, SCR0, g.shape, g.cap, Some(SCR1), restore);
            OBJ_OFF_SLOTS
        };
        let offset = |k: u16| base as i32 + 4 * i32::from(k);
        a.mov_rm32(SCR1, Gpr::Rbp, OFF_TMP_OUT);
        a.cmp_rm_sib(false, SCR1, R_CAGE, SCR0, offset(target));
        a.jcc(Cc::Ne, restore);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset(g.slot));
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, restore);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, restore);
        self.instance.guard_common(a, restore);
    }
}
