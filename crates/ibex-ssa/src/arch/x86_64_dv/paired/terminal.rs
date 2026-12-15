//! @ref LLP 0032.002#2.4 — finish two terminal branches before recursive frame setup.
use super::*;
use crate::arch::x86_64::F_SCR1;
use crate::arch::x86_64_baseline::access::pairs::{Site, pack};
use crate::arch::x86_64_call::guard_known_closure;
use ibex_value::SmallValue;

pub(super) mod advance;
pub(crate) mod reject;
pub(super) mod two;
#[derive(Clone, Debug)]
pub(super) struct Plan {
    shape: u32,
    cap: u16,
    ctor: u16,
    instance: InstanceSite,
    pub(super) list: u16,
    pub(super) independent_reset: bool,
    lookup: (u16, Method),
    number: (u16, Method),
    site: Site,
    id: u32,
    regs: u16,
}

pub(super) fn select(h: &HirFunction, lir: &LirFunction) -> Option<Plan> {
    if lir.instances.len() < 2
        || lir.pairs.len() < 2
        || h.has_exc_handlers
        || h.entry_bc_pc != 0
        || std::env::var_os("IBEX_JIT_NO_PAIR_BIND").is_some()
    {
        return None;
    }
    let entry = h.blocks.first()?;
    let first = Branch::select(entry)?;
    let instance = *lir.instances.iter().find(|i| i.result == first.cond)?;
    let mut it = live(h, entry);
    let (a, b) = (it.next()?, it.next()?);
    let (global, right) = test(
        h,
        [it.next()?, it.next()?, it.next()?, it.next()?],
        first.cond,
    )?;
    if it.next().is_some()
        || !global.overflow
        || !matches!(a.op, EntryReg(0))
        || !matches!(b.op, EntryReg(1))
        || b.val != right
    {
        return None;
    }
    let second = &h.blocks[first.yes];
    let next = Branch::select(second)?;
    let mut it = live(h, second);
    let (other, left) = test(
        h,
        [it.next()?, it.next()?, it.next()?, it.next()?],
        next.cond,
    )?;
    if it.next().is_some()
        || global != other
        || left != a.val
        || !returns_false(h, &h.blocks[next.no])
    {
        return None;
    }
    let shape = global.shape;
    let cap = u16::try_from(*h.overflow_caps.get(&shape)?).ok()?;
    let load = |base: &HirInst, guard: &HirInst, read: &HirInst| {
        let LoadObjOverflowSlot { obj, ov_slot, .. } = read.op else {
            return None;
        };
        (matches!(base.op, LoadGlobal)
            && matches!(guard.op,GuardObjShape{val,shape_id,..} if val==base.val && shape_id==shape)
            && obj == guard.val)
            .then_some(ov_slot)
    };
    let method = |f: &HirInst, u: &HirInst, call: &HirInst, inputs: &[ValId]| {
        if !matches!(u.op, ConstTagged(VAL_ETAG_UNDEFINED))
            || !matches!(&call.op,Call{callee,this_val,args,..} if *callee==f.val && *this_val==u.val && args==inputs)
        {
            return None;
        }
        lir.methods
            .iter()
            .copied()
            .find(|m| m.result == call.val && m.shape == 0)
    };
    // Trace only the two successful short-circuit arms. Both helpers have
    // independently verified return values for a null list and a string key.
    let lookup = &h.blocks[first.no];
    let found = Branch::select(lookup)?;
    let mut it = live(h, lookup);
    let (base, g, f) = (it.next()?, it.next()?, it.next()?);
    let lookup_slot = load(base, g, f)?;
    let head = it.next()?;
    let list = load(base, g, head)?;
    let check = method(f, it.next()?, it.next()?, &[right, head.val])?;
    let (no, cmp) = (it.next()?, it.next()?);
    if it.next().is_some()
        || !check.false_on_null_second()
        || !matches!(no.op, ConstTagged(VAL_ETAG_FALSE))
        || !matches!(cmp.op, TaggedStrictEq{a,b} if a==check.result && b==no.val)
        || cmp.val != found.cond
    {
        return None;
    }
    let numeric = &h.blocks[found.yes];
    let tagged = Branch::select(numeric)?;
    let mut it = live(h, numeric);
    let (base, g, f) = (it.next()?, it.next()?, it.next()?);
    let number = load(base, g, f)?;
    let test = method(f, it.next()?, it.next()?, &[right])?;
    let truth = it.next()?;
    if it.next().is_some()
        || !test.tests_number()
        || !matches!(truth.op,ToTruthy(v) if v==test.result)
        || tagged.cond != truth.val
    {
        return None;
    }
    let bind = &h.blocks[tagged.no];
    let mut it = live(h, bind);
    let (base, g, f) = (it.next()?, it.next()?, it.next()?);
    let pair = it.next()?;
    if load(base, g, f)? != global.slot
        || !matches!(&pair.op,Construct{callee,args,..} if *callee==f.val && args==&[right,left])
    {
        return None;
    }
    let (base, g, head) = (it.next()?, it.next()?, it.next()?);
    let node = it.next()?;
    if load(base, g, head)? != list
        || !matches!(&node.op,Construct{callee,args,..} if *callee==f.val && args==&[pair.val,head.val])
    {
        return None;
    }
    let (base, g, write, yes) = (it.next()?, it.next()?, it.next()?, it.next()?);
    if it.next().is_some()
        || !matches!(base.op, LoadGlobal)
        || !matches!(g.op,GuardObjShape{val,shape_id,..} if val==base.val && shape_id==shape)
        || !matches!(write.op,StoreObjOverflowSlot{obj,ov_slot,val,..} if obj==g.val && ov_slot==list && val==node.val)
        || !matches!(yes.op, ConstTagged(VAL_ETAG_TRUE))
        || !matches!(bind.term,Terminator::Return(v) if v==yes.val)
    {
        return None;
    }
    let (&site, (id, regs)) = lir
        .pairs
        .iter()
        .find_map(|s| Some((s, s.direct_pair(pair.val)?)))?;
    if !lir
        .pairs
        .iter()
        .any(|s| s.direct_pair(node.val) == Some((id, regs)))
    {
        return None;
    }
    Some(Plan {
        shape,
        cap,
        ctor: global.slot,
        instance,
        list,
        // A delayed reset cannot supply a helper through the old head.
        independent_reset: ![global.slot, lookup_slot, number].contains(&list)
            && lir.lookup_reject.is_none_or(|r| {
                r.target != list && r.strings.is_none_or(|s| s.independent_of(list))
            }),
        lookup: (lookup_slot, check),
        number: (number, test),
        site,
        id,
        regs,
    })
}

pub(super) fn emit(
    e: &mut X64Emitter<'_>,
    recursive: Method,
    [left, right]: [ValId; 2],
    hit: Label,
) {
    let Some(plan) = select(e.hir, e.lir) else {
        return;
    };
    #[cfg(test)]
    EMITTED_TERMINAL.set(true);
    let retry = e.buf.new_label();
    let restore = e.buf.new_label();
    let candidate = e.buf.new_label();
    let bind = e.buf.new_label();
    // An ordinary recursive call is still best for two object arguments.
    e.load_gp(SCR0, right);
    let mut a = X64Asm::new(&mut e.buf);
    let reject = e
        .lir
        .lookup_reject
        .filter(|_| matches!(e.lir.val_loc[left.0 as usize], Loc::RootSlot(_)))
        .map(|r| (r, a.buf.new_label()));
    let numeric = reject
        .and_then(|(r, _)| r.strings)
        .filter(|s| s.numeric)
        .map(|_| a.buf.new_label());
    if numeric.is_some() {
        a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::B, candidate);
    }
    check_tag(&mut a, VAL_PTAG_STRING);
    a.jcc(Cc::E, candidate);
    check_tag(&mut a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, retry);
    e.load_gp(SCR0, left);
    let mut a = X64Asm::new(&mut e.buf);
    check_tag(&mut a, VAL_PTAG_OBJECT);
    a.jcc(Cc::E, retry);
    a.buf.bind(candidate);
    recursive.prepare(&mut a, retry, None);
    a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_SP as i32);
    a.lea(SCR0, SCR0, i32::from(e.lir.num_root_slots) * 8);
    a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
    a.jcc(Cc::A, retry);
    plan.guard_inputs(
        &mut a,
        reject.map_or(0, |(r, _)| {
            r.strings.map_or(r.target, |s| s.bound(r.target))
        }),
        restore,
    );
    e.load_gp(SCR0, right);
    let mut a = X64Asm::new(&mut e.buf);
    let miss = InstanceSite::emit(
        &[plan.instance],
        &mut a,
        plan.instance.result,
        bind,
        restore,
    )
    .unwrap();
    // A direct instance on the right and a primitive on the left prove
    // both branches. The second test uses exactly the same constructor.
    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.mov_ri64(SCR0, VAL_ETAG_FALSE);
    a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
    a.xor32_rr(SCR0, SCR0);
    a.jmp(hit);
    a.buf.bind(bind);
    if let Some(label) = numeric {
        // A primitive instance miss preserves the complete right operand.
        a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::B, label);
    }
    let chain = plan.lookup.1.lookup_shape();
    if let Some(shape) = chain {
        lookup(&mut a, shape, plan.list, restore, reject.map(|(_, l)| l));
    } else {
        a.cmp32_mi_sib(R_CAGE, Gpr::Rdi, slot(plan.list), SmallValue::NULL.0 as i32);
        a.jcc(Cc::Ne, restore);
    }
    remembered(&mut a, restore);
    if chain.is_none() {
        a.movq_xmm_gpr(F_SCR1, Gpr::Rdi);
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, restore);
    }
    a.or32_ri(SCR0, SV_TAG_STRING);
    a.movq_xmm_gpr(F_SCR0, SCR0);
    e.load_gp(SCR0, left);
    let mut a = X64Asm::new(&mut e.buf);
    pack(&mut a, restore);
    a.shl_imm(SCR0, 32);
    a.movq_gpr_xmm(SCR1, F_SCR0);
    a.or_rr(SCR0, SCR1);
    a.movq_xmm_gpr(F_SCR0, SCR0);
    plan.commit(
        &mut a,
        recursive,
        Binding::Child {
            chain: chain.is_some(),
        },
        restore,
    );
    a.mov_ri64(SCR0, VAL_ETAG_TRUE);
    a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
    a.xor32_rr(SCR0, SCR0);
    a.jmp(hit);
    if let Some((r, found)) = reject {
        a.buf.bind(found);
        r.emit(e, &plan, recursive, left, (restore, hit, numeric));
    }
    let mut a = X64Asm::new(&mut e.buf);
    a.buf.bind(miss);
    a.buf.bind(restore);
    a.mov_rm64(Gpr::Rdi, Gpr::Rbp, OFF_TMP_OUT);
    a.buf.bind(retry);
}

// @ref LLP 0032.002#2.4 — count at most four backedges. The packed
// vector and tick count stay private until both allocations can commit.
fn lookup(a: &mut X64Asm<'_>, shape: u32, list: u16, restore: Label, found: Option<Label>) {
    use crate::arch::x86_64_slots::global::guard;
    let more = a.buf.new_label();
    let done = a.buf.new_label();
    a.movq_xmm_gpr(F_SCR1, Gpr::Rdi);
    a.mov_rm32_sib(SCR1, R_CAGE, Gpr::Rdi, 1, slot(list));
    a.mov_ri32(Gpr::Rdi, 5);
    a.mov32_rr(SCR0, SCR0);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, restore);
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, restore);
    a.buf.bind(more);
    a.cmp32_ri(SCR1, SmallValue::NULL.0 as i32);
    a.jcc(Cc::E, done);
    a.cmp32_ri(Gpr::Rdi, 9);
    a.jcc(Cc::Ae, restore);
    a.add_ri32(Gpr::Rdi, 1);
    for reg in [SCR1, SCR2] {
        a.test32_ri(reg, SV_TAG_MASK);
        a.jcc(Cc::Ne, restore);
        a.test32_rr(reg, reg);
        a.jcc(Cc::E, restore);
        guard(a, R_CAGE, reg, SCR3, shape, 4, restore);
        a.mov_rm32_sib(SCR2, R_CAGE, reg, 1, OBJ_OFF_SLOTS as i32);
    }
    a.mov32_rr(SCR3, SCR2);
    a.and32_ri(SCR3, SV_TAG_MASK);
    a.cmp32_ri(SCR3, SV_TAG_STRING as i32);
    a.jcc(Cc::Ne, restore);
    a.and32_ri(SCR2, !SV_TAG_MASK);
    a.jcc(Cc::E, restore);
    if let Some(hit) = found {
        a.cmp32_rr(SCR0, SCR2);
        a.jcc(Cc::E, hit);
    }
    compare_strings(a, restore, found);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR1, 1, OBJ_OFF_SLOTS as i32 + 4);
    a.jmp(more);
    a.buf.bind(done);
    a.mov_rm32(SCR3, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_rr(SCR3, Gpr::Rdi);
    a.jcc(Cc::Be, restore);
    a.movq_gpr_xmm(SCR1, F_SCR1);
    a.shl_imm(Gpr::Rdi, 32);
    a.or_rr(SCR1, Gpr::Rdi);
    a.movq_xmm_gpr(F_SCR1, SCR1);
    a.mov32_rr(Gpr::Rdi, SCR1);
}

// Two nonzero string offsets in SCR0 and SCR2. Preserve SCR0 and SCR1.
fn compare_strings(a: &mut X64Asm<'_>, restore: Label, found: Option<Label>) {
    // Mismatched UTF-16 lengths or distinct prefixes prove inequality.
    // Only a complete same-width payload can prove a match here.
    let different = a.buf.new_label();
    a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, 4);
    a.cmp_rm_sib(false, SCR3, R_CAGE, SCR2, 4);
    a.jcc(Cc::Ne, different);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, 0);
    a.cmp8_ri(SCR3, CELL_STRING_INLINE);
    a.jcc(Cc::Ne, restore);
    a.xor_rm64_sib(SCR3, R_CAGE, SCR2, 0);
    a.test32_ri(SCR3, C_FLAG_TWO_BYTE | 0xff);
    a.jcc(Cc::Ne, restore);
    let bytes = core::mem::offset_of!(ibex_heap::StringInlineCell, byte_len) as i32;
    a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, bytes);
    a.cmp_rm_sib(false, SCR3, R_CAGE, SCR2, bytes);
    a.jcc(Cc::Ne, restore);
    a.cmp32_ri(SCR3, 4);
    a.jcc(Cc::B, restore);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, STR_INLINE_OFF_DATA as i32);
    a.cmp_rm_sib(false, SCR3, R_CAGE, SCR2, STR_INLINE_OFF_DATA as i32);
    if let Some(hit) = found {
        a.jcc(Cc::Ne, different);
        a.cmp32_mi_sib(R_CAGE, SCR0, bytes, 4);
        a.jcc(Cc::E, hit);
        a.jmp(restore);
    } else {
        a.jcc(Cc::E, restore);
    }
    a.buf.bind(different);
}

fn remembered(a: &mut X64Asm<'_>, restore: Label) {
    // Avoid publishing a nursery pointer into an unremembered old vector.
    // The usual store barrier owns the first such write after collection.
    a.mov_rm32_sib(SCR1, R_CAGE, Gpr::Rdi, 1, 0);
    a.test32_ri(SCR1, ibex_heap::FLAG_REMEMBERED);
    let remembered = a.buf.new_label();
    a.jcc(Cc::Ne, remembered);
    a.mov32_rr(SCR1, Gpr::Rdi);
    a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_START as i32);
    a.sub32_rr(SCR1, SCR2);
    a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_SIZE as i32);
    a.cmp32_rr(SCR1, SCR2);
    a.jcc(Cc::Ae, restore);
    a.buf.bind(remembered);
}

// A recursive entry and its final helper need distinct guest frames.
pub(super) fn frame_space(
    a: &mut X64Asm<'_>,
    recursive: Method,
    count: i32,
    extra: u16,
    restore: Label,
) {
    a.lea(SCR0, R_FP, (count + 1) * SIZE_CALL_FRAME as i32);
    a.cmp_rm64(SCR0, R_VM, VM_OFF_FRAMES_END as i32);
    a.jcc(Cc::Ae, restore);
    a.movzx_rm16(SCR3, R_FP, FP_OFF_NUM_REGS as i32);
    a.mov_rm64(SCR0, R_FP, FP_OFF_REGS as i32);
    a.lea_sib(
        SCR0,
        SCR0,
        SCR3,
        8,
        8 * (count * i32::from(recursive.regs) + i32::from(extra)),
    );
    a.cmp_rm64(SCR0, R_VM, VM_OFF_REG_STACK_END as i32);
    a.jcc(Cc::A, restore);
}

enum Binding {
    Child { chain: bool },
    BeforeMismatch,
    AfterRejection { shape: u32 },
    Two { shape: u32 },
    Longer { shape: u32 },
    Complete { shape: u32 },
    AfterTwo { shape: u32, callback_regs: u16 },
}

impl Plan {
    fn guard_inputs(&self, a: &mut X64Asm<'_>, extra: u16, restore: Label) {
        let max_slot = self
            .ctor
            .max(self.lookup.0)
            .max(self.number.0)
            .max(self.list)
            .max(extra);
        global_slots(a, self.shape, self.cap, max_slot, restore);
        a.mov_rm32_sib(SCR2, R_CAGE, Gpr::Rdi, 1, slot(self.ctor));
        a.test32_ri(SCR2, SV_TAG_MASK);
        a.jcc(Cc::Ne, restore);
        a.test32_rr(SCR2, SCR2);
        a.jcc(Cc::E, restore);
    }

    // Match the deepest guest frame, but charge each call on the path.
    // The outer case also pays the parent, the backedge and the second child.
    fn commit(&self, a: &mut X64Asm<'_>, recursive: Method, binding: Binding, restore: Label) {
        let (count, ticks, chain) = match binding {
            Binding::Child { chain } => (1, 5, chain),
            Binding::BeforeMismatch => (2, 8, false),
            Binding::AfterRejection { .. } => (2, 14, false),
            Binding::Two { .. } => (2, 14, false),
            Binding::Longer { .. } => (2, 41, false),
            Binding::Complete { .. } => (3, 43, false),
            Binding::AfterTwo { .. } => (3, 21, false),
        };
        for (field, method) in [self.lookup, self.number] {
            a.mov_rm32_sib(SCR0, R_CAGE, Gpr::Rdi, 1, slot(field));
            a.test32_ri(SCR0, SV_TAG_MASK);
            a.jcc(Cc::Ne, restore);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, restore);
            method.closure(a, restore);
        }
        a.cmp32_mi(R_VM, VM_OFF_GC_STRESS as i32, 0);
        a.jcc(Cc::Ne, restore);
        a.cmp32_mi(R_VM, VM_OFF_AOT_DEPTH as i32, C_AOT_MAX_DEPTH as i32);
        a.jcc(Cc::Ae, restore);
        a.cmp32_mi(
            R_VM,
            VM_OFF_JIT_DEPTH as i32,
            C_AOT_MAX_DEPTH as i32 - count,
        );
        a.jcc(Cc::Ae, restore);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, ticks);
        a.jcc(Cc::Be, restore);
        let extra = self.regs.max(self.lookup.1.regs).max(self.number.1.regs);
        let extra = match binding {
            Binding::AfterTwo { callback_regs, .. } => extra.max(callback_regs),
            _ => extra,
        };
        frame_space(a, recursive, count, extra, restore);
        a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_FNS as i32);
        for id in [self.lookup.1.id, self.number.1.id] {
            a.mov_rm64(SCR0, SCR1, id as i32 * 8);
            a.test_rr(SCR0, SCR0);
            a.jcc(Cc::E, restore);
        }
        a.mov_rm64(SCR0, SCR1, self.id as i32 * 8);
        a.test_rr(SCR0, SCR0);
        a.jcc(Cc::Ne, restore);
        a.mov_rm32_sib(SCR0, R_CAGE, Gpr::Rdi, 1, slot(self.ctor));
        self.site.guard_pair(a, restore);
        // The second lookup inspects both fresh records. Check the
        // constructor's live final shape before publishing either one.
        if let Binding::AfterRejection { shape } = binding {
            a.mov_rr(SCR1, Gpr::Rdi);
            a.sar_imm(SCR1, 32);
            a.cmp32_ri(SCR1, shape as i32);
            a.jcc(Cc::Ne, restore);
        }
        if let Binding::Longer { shape } | Binding::Complete { shape } = binding {
            two::publish(a, self.list, shape, Some(ticks), true, restore);
        } else if let Binding::Two { shape } | Binding::AfterTwo { shape, .. } = binding {
            let fixed = matches!(binding, Binding::Two { .. }).then_some(ticks);
            two::publish(a, self.list, shape, fixed, false, restore);
        } else {
            let dynamic = chain || matches!(binding, Binding::AfterRejection { .. });
            publish(a, self.list, chain, (!dynamic).then_some(ticks), restore);
        }
    }
}

// F_SCR0 holds both packed inputs. F_SCR1 holds the overflow vector
// and, for a verified lookup, the total tick charge in its high word.
// RDI and SCR3 contain the current constructor's header and prototype.
fn publish(a: &mut X64Asm<'_>, list: u16, chain: bool, ticks: Option<i32>, restore: Label) {
    const {
        assert!(ibex_heap::object_size(4) == 32 && SV_TAG_OBJECT == 0);
    }
    // Each constructor needs a 64-byte reservation and consumes 32 bytes.
    // Reuse the checked header and prototype only across these fresh writes.
    a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR0, SCR2, 96);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::A, restore);
    a.mov_ri64(SCR0, u64::from(SV_EMPTY_BITS) * 0x100000001);
    for off in [0, 32] {
        a.mov_mr64_sib(R_CAGE, SCR2, 1, off, Gpr::Rdi);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, off + 8, SCR3);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, off + 24, SCR0);
    }
    a.movq_gpr_xmm(SCR0, F_SCR0);
    a.mov_mr64_sib(R_CAGE, SCR2, 1, 16, SCR0);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 48, SCR2);
    if ticks.is_none() {
        a.movq_gpr_xmm(SCR1, F_SCR1);
        a.mov_rr(SCR3, SCR1);
        a.sar_imm(SCR3, 32);
        a.mov32_rr(SCR1, SCR1);
    }
    if chain {
        a.mov_rm32_sib(SCR0, R_CAGE, SCR1, 1, slot(list));
    } else {
        a.mov_ri32(SCR0, SmallValue::NULL.0 as i32);
    }
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 52, SCR0);
    a.lea(SCR0, SCR2, 64);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR0);
    a.lea(SCR0, SCR2, 32);
    if ticks.is_some() {
        a.movq_gpr_xmm(SCR1, F_SCR1);
    }
    a.mov_mr32_sib(R_CAGE, SCR1, 1, slot(list), SCR0);
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    if let Some(ticks) = ticks {
        a.sub_ri32(SCR0, ticks);
    } else {
        a.sub32_rr(SCR0, SCR3);
    }
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
}
