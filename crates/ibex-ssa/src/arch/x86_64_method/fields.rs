//! @ref LLP 0032.002#2.2 — preflight own-field updates on a forwarding branch.
//! Follow both values of one nullish test symbolically. The argument can
//! be an original receiver field, even when the branch overwrites it.
use super::*;
use crate::arch::x86_64_update::predicate::CHILD_ROWS;
use crate::arch::x86_64_update::conditional::indexed::walk_header;
use Gpr::{R8, R9, R10, Rbp, Rcx, Rdi};
use ibex_bc::decode::{DecodedInst, DecodedOp as Op};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Value {
    Original(u16),
    Projection,
    Global(u16),
}

#[derive(Clone, Copy, Debug)]
enum Source {
    Projection,
    Global { nullish: u16, other: u16 },
}

#[derive(Clone, Debug)]
pub(super) struct Fields {
    argument: u16,
    projection: (u32, u16),
    limit: u16,
    globals: u16,
    stores: Vec<(u16, Source)>,
}

pub(super) fn select(
    plan: &Forward,
    shape: u32,
    code: &[DecodedInst],
    this: u8,
    argument: u8,
    lookup: impl Fn(u8) -> Option<IcHint>,
) -> Option<Fields> {
    use Value::*;
    let (global, _, cap) = plan.global;
    if global == shape {
        return None;
    }
    let mut projection = None;
    let mut limit = 0;
    let mut globals = 0;
    let mut walk = |nullish: bool| {
        let mut regs = [None; 256];
        let mut stores = Vec::new();
        let mut index = 0;
        // Only forward jumps within this region can reach the common
        // child lookup (the final instruction). Untracked reads reject.
        // Never allow this itself to be overwritten.
        while index < code.len() - 1 {
            let ins = &code[index];
            let jump = |target| code.iter().position(|i| i.pc == target && target > ins.pc);
            let mut field = |ic| {
                let IcHint::MonoOwnInline { shape_id, slot } = lookup(ic)? else {
                    return None;
                };
                limit = limit.max(slot.checked_add(1)?);
                (shape == shape_id).then_some(slot)
            };
            match ins.op {
                Op::Jmp { target } => {
                    index = jump(target)?;
                    continue;
                }
                Op::JNullish { cond, target } | Op::JNotNullish { cond, target }
                    if regs[cond as usize] == Some(Projection) =>
                {
                    if matches!(ins.op, Op::JNullish { .. }) == nullish {
                        index = jump(target)?;
                        continue;
                    }
                }
                Op::GetById { obj, dst, ic, .. } if dst != this => {
                    let v = if obj == this {
                        let slot = field(ic)?;
                        // A read after a deferred write sees the new value.
                        stores
                            .iter()
                            .rev()
                            .find_map(|&(s, v)| (s == slot).then_some(v))
                            .unwrap_or(Original(slot))
                    } else {
                        let Original(from) = regs[obj as usize]? else {
                            return None;
                        };
                        let IcHint::MonoOwnInline { shape_id, slot } = lookup(ic)? else {
                            return None;
                        };
                        // A single projection can be tested repeatedly.
                        // A different shape rules out aliases with this.
                        let key = (from, shape_id, slot);
                        if shape == shape_id
                            || slot == u16::MAX
                            || projection.replace(key).is_some_and(|v| v != key)
                        {
                            return None;
                        }
                        Projection
                    };
                    regs[dst as usize] = Some(v);
                }
                Op::GetGlobalById { dst, ic, .. } if dst != this => {
                    let slot = match lookup(ic)? {
                        IcHint::MonoOwnInline { shape_id, slot }
                            if shape_id == global && cap.is_none() =>
                        {
                            slot
                        }
                        IcHint::MonoOwnOverflow { shape_id, ov_slot }
                            if shape_id == global && cap.is_some() =>
                        {
                            ov_slot
                        }
                        _ => return None,
                    };
                    globals = globals.max(slot.checked_add(1)?);
                    regs[dst as usize] = Some(Global(slot));
                }
                Op::PutById { obj, val, ic, .. } if obj == this && stores.len() < 2 => {
                    let s = field(ic)?;
                    if s == plan.target {
                        return None;
                    }
                    stores.push((s, regs[val as usize]?));
                }
                _ => return None,
            }
            index += 1;
        }
        let Original(arg) = regs[argument as usize]? else {
            return None;
        };
        Some((arg, stores))
    };
    let (arg, left) = walk(true)?;
    let (other, right) = walk(false)?;
    let (from, receiver, slot) = projection?;
    if arg != from || arg != other || left.is_empty() || left.len() != right.len() {
        return None;
    }
    let mut stores = vec![];
    for ((slot, a), (b_slot, b)) in left.into_iter().zip(right) {
        if slot != b_slot {
            return None;
        }
        let source = match (a, b) {
            (Projection, Projection) => Source::Projection,
            (Global(nullish), Global(other)) => Source::Global { nullish, other },
            _ => return None,
        };
        stores.push((slot, source));
    }
    Some(Fields {
        argument: arg,
        projection: (receiver, slot),
        limit,
        globals,
        stores,
    })
}

// Scratch belongs to the caller's outgoing argument area. Nothing there
// needs tracing: there are no safepoints between stage and commit.
const ARG: i32 = OFF_TMP_OUT - 16;
fn field(slot: u16) -> i32 {
    OBJ_OFF_SLOTS as i32 + 4 * i32::from(slot)
}
fn temp(i: usize) -> i32 {
    ARG - 8 * (i as i32 + 1)
}

impl Fields {
    // The projected value and the packed integer must have distinct
    // destinations. The forwarded update can consume that integer directly.
    pub(super) fn staged(
        &self,
        shape: u32,
        global: (u32, u16, Option<u16>),
    ) -> Option<leaf::Staged> {
        let [(link, Source::Projection), (number, Source::Global { .. })] = self.stores.as_slice()
        else {
            return None;
        };
        (link != number).then_some(leaf::Staged {
            shape,
            global: (global.0, global.2?),
            arg: ARG,
            projection: (*link, temp(0)),
            number: (*number, temp(1)),
        })
    }

    pub(super) fn stage(
        &self,
        a: &mut X64Asm<'_>,
        miss: Label,
        plan: &Forward,
        other: Cc,
        base: i32,
        late: Option<Late>,
    ) {
        let split = late.and_then(|l| {
            let dispatch = plan.dispatch.filter(|d| d.split_child())?;
            Some(ChildTable::new(dispatch.child_slots(l.entry)?.0))
        });
        if split.is_some() {
            // Both paths will probe before the ordinary lookup. A zero
            // receiver would hit an uninitialized row. RCX stays live
            // through all of staging, including its barrier checks.
            a.test32_rr(Rcx, Rcx);
            a.jcc(Cc::E, miss);
        }
        let joined = a.buf.new_label();
        let alternate = a.buf.new_label();
        a.cmp32_rr(SCR0, R8);
        a.jcc(other, alternate);
        if let Some(table) = split {
            table.enter(a, table.literal);
        }
        a.mov_ri64(Rdi, plan.constant);
        a.mov_mr64(Rbp, ARG, Rdi);
        a.jmp(joined);
        a.buf.bind(alternate);
        if !plan.checked_cursor() {
            a.mov_rm32_sib(SCR1, R_CAGE, R10, 1, 0);
            a.cmp32_ri(SCR1, i32::from(self.limit) << 16);
            a.jcc(Cc::B, miss);
            a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
            a.jcc(Cc::Ne, miss);
        }
        if self.globals > 0 && !plan.checked_globals() {
            if plan.global.2.is_some() {
                a.cmp32_mi_sib(R_CAGE, SCR3, SVA_OFF_LEN as i32, i32::from(self.globals));
            } else {
                a.cmp32_mi_sib(R_CAGE, SCR3, 0, i32::from(self.globals) << 16);
            }
            a.jcc(Cc::B, miss);
        }
        let (shape, slot) = self.projection;
        a.mov_rm32_sib(SCR0, R_CAGE, R10, 1, field(self.argument));
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        walk_header(a, SCR1, shape, slot + 1, miss);
        a.mov_rm32_sib(R8, R_CAGE, SCR0, 1, field(slot));
        a.cmp32_ri(R8, SV_EMPTY_BITS as i32);
        a.jcc(Cc::E, miss);
        a.mov_ri64(Rdi, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, Rdi);
        a.mov_mr64(Rbp, ARG, SCR0);
        // No out-of-line barrier can run in the middle of this path.
        // Fall back before either write for any possible old-to-young edge.
        if std::env::var_os("IBEX_JIT_NO_YOUNG_DEST").is_none() {
            super::super::x86_64_update::conditional::young_destination(a, R10, R8, miss);
        } else {
            let safe = a.buf.new_label();
            a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
            a.mov_rm32(Rdi, R_VM, VM_OFF_NURSERY_SIZE as i32);
            a.mov32_rr(SCR0, R10);
            a.sub32_rr(SCR0, SCR1);
            a.cmp32_rr(SCR0, Rdi);
            a.jcc(Cc::B, safe);
            a.mov32_rr(SCR0, R8);
            a.sub32_rr(SCR0, SCR1);
            a.cmp32_rr(SCR0, Rdi);
            a.jcc(Cc::B, miss);
            a.buf.bind(safe);
        }
        for (i, &(_, source)) in self.stores.iter().enumerate() {
            if let Source::Global {
                nullish: left,
                other: right,
            } = source
            {
                let offset = |n| base + 4 * i32::from(n);
                a.mov_rm32_sib(SCR0, R_CAGE, SCR3, 1, offset(right));
                if left != right {
                    a.mov_rm32_sib(Rdi, R_CAGE, SCR3, 1, offset(left));
                    for v in [SV_UNDEFINED_BITS, ibex_value::SmallValue::NULL.0] {
                        a.cmp32_ri(R8, v as i32);
                        a.cmov32(Cc::E, SCR0, Rdi);
                    }
                }
                if !plan.checked_globals() {
                    a.mov32_rr(SCR1, SCR0);
                    a.and32_ri(SCR1, SV_TAG_MASK);
                    a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
                    a.jcc(Cc::Ne, miss);
                }
                a.mov_mr32(Rbp, temp(i), SCR0);
            } else {
                a.mov_mr32(Rbp, temp(i), R8);
            }
        }
        if let Some(table) = split {
            table.enter(a, table.object());
        }
        a.buf.bind(joined);
    }

    pub(super) fn commit(&self, a: &mut X64Asm<'_>) {
        let done = a.buf.new_label();
        a.mov_rm64(Rdi, Rbp, ARG);
        a.mov_mr64(SCR3, 0, Rdi);
        // Object arguments and primitive literals are disjoint.
        a.sar_imm(Rdi, 48);
        a.cmp32_ri(Rdi, ((VAL_PTAG_OBJECT as i64) >> 48) as i32);
        a.jcc(Cc::Ne, done);
        a.mov_rm32(Rcx, SCR2, FP_OFF_THIS_VAL as i32);
        for (i, &(s, _)) in self.stores.iter().enumerate() {
            a.mov_rm32(Rdi, Rbp, temp(i));
            a.mov_mr32_sib(R_CAGE, Rcx, 1, field(s), Rdi);
        }
        a.buf.bind(done);
    }
}

// @ref LLP 0032.002#2.2 — no guest call or safepoint separates a
// checked walk from this zero-argument wrapper. The caller has saved
// R8–R10 and RCX. Frame initialization leaves all four registers intact.
impl Forward {
    // @ref LLP 0032.002#2.2 — both incoming paths have the same receiver,
    // fields and backing. A non-null hit identifies the previously checked
    // object in a traced root. Check the kind on each new holder.
    pub(super) fn walk_lookup(&self, a: &mut X64Asm<'_>, p: Method, miss: Label, entry: Label) {
        if self.dispatch.is_some_and(|d| d.reenters()) {
            // The ordinary copy can go through a barrier or coercion.
            // Only the checked handoff may reuse the walk's scratch.
            a.jmp(miss);
        } else {
            guard_receiver(a, miss, p.shape, p.epoch, true);
            self.preload(a);
        }
        a.buf.bind(entry);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_PROTO as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        p.cached(
            a,
            miss,
            p.cache.unwrap(),
            SCR3,
            self.cursor_root().is_none().then_some(Rdi),
            true,
        );
    }

    pub(super) fn preload(&self, a: &mut X64Asm<'_>) {
        a.mov_rm32(R9, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        a.mov_rm32(R10, Rbp, OFF_TMP_OUT - 8);
        a.mov_rm32_sib(R9, R_CAGE, R9, 1, OBJ_OFF_OVERFLOW as i32);
        a.mov_rm32_sib(R8, R_CAGE, R10, 1, field(self.test));
        a.mov_rm32_sib(Rcx, R_CAGE, R10, 1, field(self.target));
    }

    pub(super) fn cursor_root(&self) -> Option<i32> {
        self.dispatch?.cursor_root()
    }

    fn checked_cursor(&self) -> bool {
        self.dispatch
            .and_then(|d| d.records(0))
            .is_some_and(|r| r.writable)
    }

    // @ref LLP 0032.003#2.2 — all subsequent cursors match this
    // complete header. A miss takes the ordinary predicate before charging.
    pub(in crate::arch) fn check_cursor(&self, a: &mut X64Asm<'_>, miss: Label) {
        if self.checked_cursor() {
            if let Some(f) = &self.fields {
                a.cmp32_ri(SCR1, i32::from(f.limit) << 16);
                a.jcc(Cc::B, miss);
            }
            a.test32_ri(
                SCR1,
                C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_OBJ_NON_CONFIG,
            );
            a.jcc(Cc::Ne, miss);
        }
    }

    pub(super) fn checked_globals(&self) -> bool {
        self.dispatch.is_some_and(|d| d.reserved())
    }

    // @ref LLP 0032.002#2.2 — allocate after all other walk spills.
    // Use both halves of each new word, starting with the high half.
    pub(super) fn reserve_inputs(&self, lir: &mut crate::lir::LirFunction) -> Option<i32> {
        if !self.checked_globals() || std::env::var_os("IBEX_JIT_NO_SAVED_INPUT").is_some() {
            return None;
        }
        let count = self.inputs(0)?.slots().len();
        let start = lir.num_int_stack;
        let base = self.dispatch?.saved(0)?;
        lir.num_int_stack = start.checked_add(u16::try_from(count.div_ceil(2)).ok()?)?;
        Some(4 - 8 * i32::from(start) - base)
    }

    fn inputs(&self, off: i32) -> Option<leaf::masks::Checked> {
        leaf::masks::Checked::new(self.global, off, &self.leaves, self.extra_inputs, self.input_offset)
    }

    // @ref LLP 0032.003#2.2 — no effects between the checked walk
    // and its next comparison can write the global overflow backing.
    pub(in crate::arch) fn check_globals(&self, a: &mut X64Asm<'_>, off: i32, miss: Label) {
        let last = i32::from(self.global.1).max(
            self.fields
                .as_ref()
                .map_or(-1, |f| i32::from(f.globals) - 1),
        );
        let masks = self.inputs(off);
        let extra = masks.as_ref().map_or(&[][..], leaf::masks::Checked::slots);
        let last = extra.iter().fold(last, |last, &n| last.max(i32::from(n)));
        a.mov_rm32(SCR3, Rbp, off);
        a.cmp32_mi_sib(R_CAGE, SCR3, SVA_OFF_LEN as i32, last);
        a.jcc(Cc::Be, miss);
        let mut check = |slot| {
            a.mov_rm32_sib(
                SCR0,
                R_CAGE,
                SCR3,
                1,
                SVA_OFF_DATA as i32 + 4 * i32::from(slot),
            );
            if let Some(dst) = masks.as_ref().and_then(|c| c.saved_input(slot)) {
                a.mov_mr32(Rbp, dst, SCR0);
            }
            a.and32_ri(SCR0, SV_TAG_MASK);
            a.cmp32_ri(SCR0, SV_TAG_SMI as i32);
            a.jcc(Cc::Ne, miss);
        };
        check(self.global.1);
        if let Some(fields) = &self.fields {
            for &(_, source) in &fields.stores {
                if let Source::Global { nullish, other } = source {
                    check(nullish);
                    if nullish != other {
                        check(other);
                    }
                }
            }
        }
        for &slot in extra {
            check(slot);
        }
    }

    // The wrapper entry lives in R9 unless late frames use a private spill.
    // The wrapper index needs its own bound unless checked on walk entry.
    pub(super) fn comparison_inputs(&self, a: &mut X64Asm<'_>, skip: Label, early: bool) {
        let (shape, slot, capacity) = self.global;
        if early {
            a.mov32_rr(SCR0, R9);
            if self.cursor_root().is_none() {
                a.mov_rr(R9, SCR1);
            }
        } else {
            let checked = self.walk_cache.is_some();
            a.mov_rr(R9, SCR1);
            a.mov_rm32(R10, SCR2, FP_OFF_THIS_VAL as i32);
            if !checked {
                a.cmp32_mi_sib(
                    R_CAGE,
                    R10,
                    0,
                    i32::from(self.test.max(self.target) + 1) << 16,
                );
                a.jcc(Cc::B, skip);
            }
            a.mov_rm32_sib(R8, R_CAGE, R10, 1, field(self.test));
            a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
            if !checked {
                let minimum = if capacity.is_some() { 0 } else { slot + 1 };
                super::super::x86_64_update::check_shape(
                    a,
                    shape,
                    minimum,
                    capacity.map(u32::from),
                    skip,
                );
            }
            if capacity.is_some() {
                a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_OVERFLOW as i32);
                if !checked {
                    a.test32_rr(SCR0, SCR0);
                    a.jcc(Cc::E, skip);
                }
            }
        }
        if capacity.is_some() && !self.checked_globals() {
            a.cmp32_mi_sib(R_CAGE, SCR0, SVA_OFF_LEN as i32, i32::from(slot));
            a.jcc(Cc::Be, skip);
        }
    }
}

// @ref LLP 0032.002#2.2 — the caller reserves the wrapper's frame,
// but needs to complete it only when a real call is still necessary.
#[derive(Clone, Copy)]
pub(super) struct Deferred {
    pub(super) post: u32,
    pub(super) out: u8,
    pub(super) returned: Label,
    resume: Option<Label>,
    masks: Option<leaf::masks::Checked>,
    records: Option<crate::arch::x86_64_update::conditional::indexed::Records>,
    pub(super) late: Option<Late>,
}

impl X64Emitter<'_> {
    pub(super) fn defer_walk(&mut self, plan: &Forward, post: u32, out: u8) -> Deferred {
        let returned = self.buf.new_label();
        let resume = if plan.dispatch.is_some_and(|d| d.reenters())
            && let Some(entry) = self.walk_entry.as_mut()
        {
            let label = self.buf.new_label();
            entry.resume = Some((label, returned));
            Some(label)
        } else {
            None
        };
        let saved = plan
            .dispatch
            .filter(|d| d.reserved())
            .and_then(|d| d.saved(self.spill_base_off));
        Deferred {
            post,
            out,
            returned,
            resume,
            late: plan.cursor_root().zip(saved).map(|(cursor, off)| Late {
                cursor,
                entry: off - 16,
            }),
            records: plan.dispatch.and_then(|d| d.records(self.spill_base_off)),
            masks: saved.and_then(|off| plan.inputs(off)),
        }
    }
}

// @ref LLP 0032.002#2.2 — no guest call or safepoint between the
// validated lookup and the two fallback edges. The caller root and
// the checked holder/closure pair remain live even on a late miss.
#[derive(Clone, Copy)]
pub(super) struct Late {
    cursor: i32,
    entry: i32,
}

// @ref LLP 0032.002#2.2 — offsets only live inside a call-free
// reservation. The live child must be non-null before probing the
// zero-initialized pairs. Only complete inline leaves may use a hit.
pub(super) struct ChildHit {
    label: Label,
    slot: i32,
    targets: Option<i32>,
    object: Option<Label>,
}

// @ref LLP 0032.002#2.2 — each row shares one checked child offset.
// Only a matching offset may select either of its local entry points.
#[derive(Clone, Copy)]
struct ChildTable {
    slot: i32,
    literal: i32,
}

impl ChildTable {
    const BYTES: i32 = 8 * CHILD_ROWS as i32;
    const MASK: u32 = (Self::BYTES - 8) as u32;

    fn new(base: i32) -> Self {
        let slot = base - Self::MASK as i32;
        Self {
            slot,
            literal: slot - Self::BYTES,
        }
    }

    // @ref LLP 0032.002#2.2 — probe and replacement use the low
    // word only. The high words belong to fixed child ordinals, not
    // to the receivers selecting rows. Reservation clears both halves.
    fn checked_cursor(self, child: usize) -> i32 {
        debug_assert!(child < CHILD_ROWS as usize);
        self.slot + 8 * child as i32 + 4
    }

    fn object(self) -> i32 {
        self.literal - Self::BYTES
    }

    fn enter(self, a: &mut X64Asm<'_>, targets: i32) {
        a.mov32_rr(R8, Rcx);
        self.probe(a, targets);
    }

    fn probe(self, a: &mut X64Asm<'_>, targets: i32) {
        let miss = a.buf.new_label();
        a.and32_ri(SCR2, Self::MASK);
        a.cmp_rm_sib(false, R8, Rbp, SCR2, self.slot);
        a.jcc(Cc::Ne, miss);
        a.jmp_sib(Rbp, SCR2, targets);
        a.buf.bind(miss);
    }
}

impl Forward {
    pub(super) fn probe_child(
        &self,
        a: &mut X64Asm<'_>,
        late: Option<Late>,
        skip: Label,
    ) -> Vec<ChildHit> {
        let slots = late.and_then(|l| self.dispatch?.child_slots(l.entry));
        let compact = slots.is_some() && std::env::var_os("IBEX_JIT_NO_FAST_CHILD").is_none();
        if !compact {
            a.test32_ri(R8, SV_TAG_MASK);
            a.jcc(Cc::Ne, skip);
        }
        // Exclude the zero sentinel before probing. Every remembered
        // offset passed the tag check, so a hit proves the tag too.
        let split = late.is_some() && self.dispatch.is_some_and(|d| d.split_child());
        if !split {
            a.test32_rr(R8, R8);
            a.jcc(Cc::E, skip);
        }
        let Some((base, count, jump)) = slots else {
            return Vec::new();
        };
        if jump {
            // @ref LLP 0032.002#2.2 — the packed integer selects a row,
            // never a target. Compare the entire live receiver first.
            // Keep the masked byte offset in SCR2 through the cold checks.
            #[cfg(test)]
            CHILD_JUMP.set(true);
            let table = ChildTable::new(base);
            if !split {
                table.probe(a, table.literal);
            }
            a.test32_ri(R8, SV_TAG_MASK);
            a.jcc(Cc::Ne, skip);
            return (0..count)
                .map(|_| ChildHit {
                    label: a.buf.new_label(),
                    slot: table.slot,
                    targets: Some(table.literal),
                    object: split.then(|| a.buf.new_label()),
                })
                .collect();
        }
        let hits = (0..count)
            .map(|i| {
                let slot = base - 8 * i32::from(i);
                let label = a.buf.new_label();
                for offset in [slot, slot + 4] {
                    if compact {
                        a.cmp_rm32(R8, Rbp, offset);
                    } else {
                        a.mov_rm32(SCR1, Rbp, offset);
                        a.cmp32_rr(SCR1, R8);
                    }
                    a.jcc(Cc::E, label);
                }
                ChildHit {
                    label,
                    slot,
                    targets: None,
                    object: None,
                }
            })
            .collect();
        if compact {
            a.test32_ri(R8, SV_TAG_MASK);
            a.jcc(Cc::Ne, skip);
        }
        hits
    }
}

impl ChildHit {
    pub(super) fn remember(&self, a: &mut X64Asm<'_>, guards: &mut leaf::Guards) {
        // Only a successful shape, holder, closure and entry check
        // can publish a new receiver. Hits bypass the replacement.
        if let Some(targets) = self.targets {
            // Only a label in this code buffer can enter the target table.
            a.lea_rip_label(SCR1, self.label);
            a.mov_mr64_sib(Rbp, SCR2, 1, targets, SCR1);
            if let Some(object) = self.object {
                a.lea_rip_label(SCR1, object);
                a.mov_mr64_sib(Rbp, SCR2, 1, targets - ChildTable::BYTES, SCR1);
                guards.arms = Some((self.label, object));
            }
            a.mov_mr32_sib(Rbp, SCR2, 1, self.slot, R8);
        } else {
            a.mov_rm32(SCR1, Rbp, self.slot);
            a.mov_mr32(Rbp, self.slot + 4, SCR1);
            a.mov_mr32(Rbp, self.slot, R8);
        }
        if self.object.is_none() {
            a.buf.bind(self.label);
        }
    }
}

impl Late {
    fn receiver(self, a: &mut X64Asm<'_>, wrapper: Method) {
        a.lea(SCR2, R_FP, SIZE_CALL_FRAME as i32);
        a.mov_rm64(Rdi, R_ROOTS, wrapper.cache.unwrap() + 8);
        a.mov_mr64(SCR2, FP_OFF_CLOSURE as i32, Rdi);
        a.mov_rm64(Rdi, R_ROOTS, self.cursor);
        a.mov_mr64(SCR2, FP_OFF_THIS_VAL as i32, Rdi);
    }

    pub(super) fn wrapper(self, a: &mut X64Asm<'_>, wrapper: Method) {
        self.receiver(a, wrapper);
        a.mov_rm64(SCR1, Rbp, self.entry);
    }

    pub(super) fn child(self, a: &mut X64Asm<'_>, wrapper: Method, closure: i32) {
        self.receiver(a, wrapper);
        a.mov_rm64(SCR3, SCR2, FP_OFF_REGS as i32);
        a.add_ri32(SCR3, 8 * i32::from(wrapper.regs));
        a.mov_rm64(SCR0, R_ROOTS, closure);
    }
}

impl Deferred {
    pub(super) fn try_leaf(
        self,
        a: &mut X64Asm<'_>,
        plan: &Forward,
        child: usize,
        skip: Label,
        guards: &mut leaf::Guards,
    ) {
        let Some(Some(leaf)) = plan.leaves.get(child) else {
            return;
        };
        let ordinary = a.buf.new_label();
        let literal = plan.fields.as_ref().map(|_| (ARG, plan.constant));
        guards.masks = self.masks;
        guards.records = self.records;
        guards.cursor = self.late.map(|l| l.cursor);
        guards.checked_cursor = self.late.and_then(|l| {
            let (base, count, jump) = plan.dispatch?.child_slots(l.entry)?;
            (jump && child < usize::from(count)
                && std::env::var_os("IBEX_JIT_NO_CURSOR_METHODS").is_none())
                .then(|| ChildTable::new(base).checked_cursor(child))
        });
        guards.carries_fuel = self.resume.is_some() && plan.dispatch.is_some_and(|d| d.carries_fuel());
        guards.forward_mask = self.resume.is_some() && plan.dispatch.is_some_and(|d| d.forwards_mask());
        leaf.emit(
            a,
            ordinary,
            skip,
            (self.returned, self.resume),
            literal,
            guards,
        );
        a.buf.bind(ordinary);
    }

    pub(super) fn complete(self, a: &mut X64Asm<'_>, wrapper: Method) {
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.mov_rm64(SCR3, SCR2, FP_OFF_REGS as i32);
        fill_unused(a, 0, wrapper.regs, SCR0);
        a.mov_rm64(SCR0, Rbp, OFF_FM_PTR);
        continuation(a, R_FP, self.post);
        wrapper.identity(a, self.out, 0);
    }
}

impl Method {
    // A traced pair per case. The live mutation epoch covers both lookups.
    pub(super) fn cached(
        &self,
        a: &mut X64Asm<'_>,
        miss: Label,
        off: i32,
        holder: Gpr,
        dst: Option<Gpr>,
        check_kind: bool,
    ) {
        let lookup = a.buf.new_label();
        let done = a.buf.new_label();
        // The live holder must be nonnull. An uninitialized root
        // has zero payload and can never hit.
        a.mov_rm32(SCR1, R_ROOTS, off);
        a.cmp32_rr(SCR1, SCR0);
        a.jcc(Cc::Ne, lookup);
        let outline = dst.is_none() && a.buf.active == crate::arch::Section::Hot;
        if let Some(dst) = dst {
            a.mov_rm64(dst, R_ROOTS, off + 8);
        }
        if !outline {
            a.jmp(done);
        } else {
            a.buf.set_section(crate::arch::Section::Far);
        }
        a.buf.bind(lookup);
        if check_kind {
            a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_OBJECT);
            a.jcc(Cc::Ne, miss);
        }
        a.mov32_rr(holder, SCR0);
        guard_slot(a, miss, self.slot, self.overflow);
        self.closure(a, miss);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(holder, SCR1);
        a.or_rr(SCR0, SCR1);
        a.mov_mr64(R_ROOTS, off, holder);
        a.mov_mr64(R_ROOTS, off + 8, SCR0);
        if let Some(dst) = dst
            && dst != SCR0
        {
            a.mov_rr(dst, SCR0);
        }
        if outline {
            a.jmp(done);
            a.buf.set_section(crate::arch::Section::Hot);
        }
        a.buf.bind(done);
    }
}
