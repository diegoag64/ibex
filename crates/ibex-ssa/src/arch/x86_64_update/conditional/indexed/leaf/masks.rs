//! @ref LLP 0032.002#2.2 — precheck packed global inputs with the
//! other overflow reads in a reserved walk. A guest call ends the proof.
use super::*;
use crate::arch::x86_64_ring::live;

#[derive(Clone, Copy, Debug)]
pub(in crate::arch) struct Mask {
    global: (u32, u16),
    slot: u16,
    field: u16,
    cap: u16,
    op: IntBinOp,
}

impl Mask {
    // Restrict the replacement to a complete checked update. The normal
    // lowering has already checked writability and the receiver shape.
    pub(in crate::arch) fn select(h: &HirFunction) -> Option<Self> {
        use HirOp::*;
        let [b] = h.blocks.as_slice() else {
            return None;
        };
        let mut it = live(h, b);
        let base = it.next()?;
        let obj = it.next()?;
        let lhs = it.next()?;
        let root = it.next()?;
        let global = it.next()?;
        let rhs = it.next()?;
        let bits = it.next()?;
        let store = it.next()?;
        let result = it.next()?;
        let GuardObjShape {
            val,
            shape_id,
            min_inline_cap: cap,
            ..
        } = obj.op
        else {
            return None;
        };
        let LoadObjSlotI32 {
            obj: receiver,
            slot: field,
            overflow: false,
            ..
        } = lhs.op
        else {
            return None;
        };
        let GuardObjShape {
            val: g,
            shape_id: id,
            min_inline_cap: 0,
            ..
        } = global.op
        else {
            return None;
        };
        let LoadObjSlotI32 {
            obj: source,
            slot,
            overflow: true,
            ..
        } = rhs.op
        else {
            return None;
        };
        let I32Bin {
            op: op @ (IntBinOp::BitAnd | IntBinOp::BitOr | IntBinOp::BitXor),
            a,
            b: y,
        } = bits.op
        else {
            return None;
        };
        if !matches!(base.op, LoadThis)
            || val != base.val
            || receiver != obj.val
            || field >= cap
            || h.overflow_caps.contains_key(&shape_id)
            || !matches!(root.op, LoadGlobal)
            || g != root.val
            || source != global.val
            || ![(lhs.val, rhs.val), (rhs.val, lhs.val)].contains(&(a, y))
            || !matches!(store.op, StoreObjSlotI32 { obj: dst, slot: n, val: x, .. } if dst == obj.val && n == field && x == bits.val)
            || !matches!(result.op, ConstTagged(VAL_ETAG_UNDEFINED))
            || !matches!(b.term, Terminator::Return(v) if v == result.val)
            || it.next().is_some()
            || std::env::var_os("IBEX_JIT_NO_WALK_MASKS").is_some()
        {
            return None;
        }
        Some(Self {
            global: (id, u16::try_from(*h.overflow_caps.get(&id)?).ok()?),
            slot,
            field,
            cap,
            op,
        })
    }
}

// Each of four children contributes at most two updates, one pending
// mask, one alternate comparison and two transfer operands.
// Only listed operands may reuse the walk's bounds and tag checks.
#[derive(Clone, Copy)]
pub(in crate::arch) struct Checked {
    global: (u32, u16),
    backing: i32,
    saved: Option<i32>,
    slots: [u16; 24],
    len: usize,
    extra: bool,
}

impl Checked {
    pub(in crate::arch) fn new(
        (shape, _, cap): (u32, u16, Option<u16>),
        backing: i32,
        leaves: &[Option<Box<Leaf>>],
        extra: bool,
        offset: Option<i32>,
    ) -> Option<Self> {
        let global = (shape, cap?);
        let mut group = Self {
            global,
            backing,
            saved: offset.map(|n| backing + n),
            slots: [0; 24],
            len: 0,
            extra,
        };
        for leaf in leaves.iter().flatten() {
            let (first, next) = match &leaf.0 {
                Body::Shift(p) => {
                    if extra && let Some((global, indices)) = p.checked_indices() {
                        for i in indices {
                            group.add(global, i)?;
                        }
                    }
                    (&p.update, None)
                }
                Body::Nullish {
                    empty,
                    take,
                    pending,
                    alternate,
                    ..
                } => {
                    if extra {
                        group.add_inputs(pending.as_deref(), alternate.as_ref())?;
                    }
                    (&empty.update, take.as_ref().map(|t| &t.update.update))
                }
            };
            for u in std::iter::once(first).chain(next) {
                if let Some(m) = u.mask {
                    group.add(m.global, m.slot)?;
                }
            }
        }
        (group.len != 0).then_some(group)
    }

    fn add_inputs(
        &mut self,
        pending: Option<&Pending>,
        alternate: Option<&Alternate>,
    ) -> Option<()> {
        if let Some(Pending::Save(p)) = pending {
            self.add(p.staged.global, p.bits.mask)?;
        }
        let Some(alt) = alternate else {
            return Some(());
        };
        if let Some(cap) = alt.cap {
            self.add((alt.global, cap), alt.key)?;
        }
        if let Some(tr) = &alt.transfer {
            self.add(tr.staged.global, tr.key)?;
            if let Some(bits) = tr.retained {
                self.add(tr.staged.global, bits.mask)?;
            }
        }
        Some(())
    }

    fn add(&mut self, global: (u32, u16), slot: u16) -> Option<()> {
        if self.global == global && !self.slots().contains(&slot) {
            *self.slots.get_mut(self.len)? = slot;
            self.len += 1;
        }
        Some(())
    }

    pub(in crate::arch) fn slots(&self) -> &[u16] {
        &self.slots[..self.len]
    }

    pub(in crate::arch) fn saved_input(&self, slot: u16) -> Option<i32> {
        Some(self.saved? - 4 * self.slots().iter().position(|&s| s == slot)? as i32)
    }

    fn mask(&self, u: &Update) -> Option<Mask> {
        u.mask
            .filter(|m| m.global == self.global && self.slots().contains(&m.slot))
    }
}

impl Guards {
    // @ref LLP 0032.002#2.2 — no inline update can write the
    // validated global overflow entries during this reservation.
    fn read_input(&self, a: &mut X64Asm<'_>, c: &Checked, slot: u16, dst: Gpr) {
        if let Some(off) = c.saved_input(slot) {
            #[cfg(test)]
            SAVED_INPUT.set(true);
            a.mov_rm32(dst, Gpr::Rbp, off);
            return;
        }
        a.mov_rm32(dst, Gpr::Rbp, c.backing);
        a.mov_rm32_sib(
            dst,
            R_CAGE,
            dst,
            1,
            SVA_OFF_DATA as i32 + 4 * i32::from(slot),
        );
    }

    // @ref LLP 0032.002#2.2 — no overflow write, call or poll can
    // separate a reserved comparison or staged update from its check.
    pub(in crate::arch::x86_64_update::conditional::indexed) fn load_checked_input(
        &self,
        a: &mut X64Asm<'_>,
        global: (u32, u16),
        slot: u16,
        dst: Gpr,
    ) -> bool {
        let Some(c) = &self.masks else {
            return false;
        };
        if !c.extra || c.global != global || !c.slots().contains(&slot) {
            return false;
        }
        #[cfg(test)]
        if self.cursor.is_some() {
            LATE_INPUT.set(true);
        }
        self.read_input(a, c, slot, dst);
        true
    }

    // A staged write has already guarded the global shape, exact
    // capacity and backing. Unlisted inputs still need bounds and tag.
    pub(super) fn load_staged_input(&self, a: &mut X64Asm<'_>, s: Staged, slot: u16, miss: Label) {
        if self.load_checked_input(a, s.global, slot, SCR0) {
            return;
        }
        a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_OVERFLOW as i32);
        a.cmp32_mi_sib(R_CAGE, SCR0, SVA_OFF_LEN as i32, i32::from(slot));
        a.jcc(Cc::Be, miss);
        a.mov_rm32_sib(
            SCR0,
            R_CAGE,
            SCR0,
            1,
            SVA_OFF_DATA as i32 + i32::from(slot) * 4,
        );
        check_number(a, miss);
    }

    // SCR0 is a possibly tagged receiver. Every path has checked its
    // kind and shape at the method lookup. Keep its offset in SCR3.
    pub(in crate::arch) fn update(&self, a: &mut X64Asm<'_>, u: &Update, miss: Label) {
        if let Some(c) = &self.masks
            && let Some(m) = c.mask(u)
        {
            #[cfg(test)]
            EMITTED.set(true);
            a.mov32_rr(SCR3, SCR0);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR3, 1, 0);
            a.cmp32_ri(SCR1, i32::from(m.cap) << 16);
            a.jcc(Cc::B, miss);
            a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
            a.jcc(Cc::Ne, miss);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR3, 1, slot(m.field));
            check_number(a, miss);
            self.read_input(a, c, m.slot, SCR1);
            packed_bits(a, m.op);
            a.mov_mr32_sib(R_CAGE, SCR3, 1, slot(m.field), SCR0);
        } else {
            a.emit_pinned_update(&u.bytes);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, miss);
        }
    }
}

impl ReturnField {
    pub(super) fn emit(&self, a: &mut X64Asm<'_>, miss: Label, guards: &mut Guards) {
        if !guards.reserved {
            check_entries(a, &self.update, 4, miss);
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 4);
            a.jcc(Cc::Be, miss);
        }
        a.cmp32_mi_sib(R_CAGE, THIS, 0, i32::from(self.base + 1) << 16);
        a.jcc(Cc::B, miss);
        if self.update_cursor(a, guards, miss).is_some() {
            return;
        }
        a.mov_rm32_sib(SCR0, R_CAGE, THIS, 1, slot(self.base));
        guards.object(a, self.shape, self.field + 1, miss);
        a.mov32_rr(SCR2, SCR0);
        guards.check(a, self.method, SCR2, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, slot(self.field));
        guards.object(a, self.inner_shape, 0, miss);
        a.mov32_rr(SCR2, SCR0);
        guards.check(a, self.inner, SCR2, miss);
        a.mov32_rr(SCR0, SCR2);
        guards.update(a, &self.update, miss);
        a.mov_ri64(Gpr::Rdi, VAL_PTAG_OBJECT);
        a.or_rr(Gpr::Rdi, SCR3);
    }
}

// @ref LLP 0032.002#2.2 — after a literal clear returning this cursor,
// the next dispatch can sometimes take the empty arm without a lookup.
// No call, safepoint or shape change can intervene in a reserved walk.
pub(super) struct Follow {
    records: Records,
    base: u16,
    prior: i32,
    mask: Mask,
    input: i32,
    target: Label,
}

impl Follow {
    // The upper half of the same word used for a retained projection.
    const BEFORE: i32 = OFF_TMP_OUT - 68;

    pub(super) fn select(
        body: &Body,
        t: &Take,
        guards: &Guards,
        prior: Option<i32>,
        literal: bool,
    ) -> Option<Self> {
        let Body::Nullish {
            empty,
            alternate: None,
            ..
        } = body
        else {
            return None;
        };
        // update_cursor consumes the private word only after matching the
        // empty method pair, the two roots and the exact predicate slot.
        if !literal
            || t.link.is_some()
            || guards.checked_cursor.is_some()
            || !guards.forward_mask
            || !guards.carries_fuel
            || std::env::var_os("IBEX_JIT_NO_LEAF_RETAIN").is_some()
            || std::env::var_os("IBEX_JIT_NO_CLEAR_FOLLOW").is_some()
        {
            return None;
        }
        let prior = prior?;
        let r = guards.records?;
        let [(owner, _, _), (node, _, _)] = r.roots;
        let c = guards.masks?;
        let mask = c.mask(&empty.update)?;
        let p = &t.update;
        let q = p.indexed.as_ref()?;
        let copied = r.copied?;
        // Clear::select separated the child. The argument and its chain
        // must be distinct too. An indexed node can be the cursor, but
        // neither its link store nor the prefix can change the copied
        // integer or child receiver. Recheck the mutable predicate below.
        if !r.writable
            || owner == node
            || empty.base != t.base
            || empty.field != r.current
            || p.shape != node
            || q.shape != owner
            || [owner, node].contains(&q.arg_shape)
            || p.update.mask?.field != r.test
            || [r.source, r.target].contains(&p.store)
            || q.stores
                .iter()
                .any(|&(Field(reg, n), _)| reg == THIS && [copied, r.current].contains(&n))
        {
            return None;
        }
        Some(Self {
            records: r,
            base: t.base,
            prior,
            mask,
            input: c.saved_input(mask.slot)?,
            target: guards.forwarded?,
        })
    }

    pub(super) fn save(&self, a: &mut X64Asm<'_>) {
        use crate::arch::x86_64::R_ROOTS;
        let r = self.records;
        a.mov_rm32(SCR0, R_ROOTS, i32::from(r.roots[1].2) * 8);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, slot(r.test));
        a.mov_mr32(Gpr::Rbp, Self::BEFORE, SCR0);
    }

    pub(super) fn emit(self, a: &mut X64Asm<'_>) {
        use crate::arch::x86_64::R_ROOTS;
        use Gpr::{R10, Rbp, Rbx, Rdi};
        #[cfg(test)]
        FOLLOW_EMITTED.set(true);
        let r = self.records;
        let [(_, _, owner), (_, _, cursor)] = r.roots;
        // The clear has committed. Every miss preserves RDI and RBX and
        // pays for that visit normally. No edge retries the indexed call.
        let fallback = a.buf.new_label();
        a.mov_rm32(R10, R_ROOTS, i32::from(cursor) * 8);
        a.cmp32_rr(R10, Rdi);
        a.jcc(Cc::Ne, fallback);
        // The owner root is fixed. The second method has a one-hop holder.
        // Another checked cursor with that same holder proves this call too.
        a.mov_rm32(SCR1, Rbp, self.prior);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, fallback);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR1, 1, OBJ_OFF_PROTO as i32);
        a.cmp_rm_sib(false, SCR0, R_CAGE, R10, OBJ_OFF_PROTO as i32);
        a.jcc(Cc::Ne, fallback);
        a.mov_rm32(SCR2, R_ROOTS, i32::from(owner) * 8);
        a.cmp_rm_sib(false, SCR2, R_CAGE, THIS, slot(self.base));
        a.jcc(Cc::Ne, fallback);
        a.cmp_rm_sib(false, R10, R_CAGE, SCR2, slot(r.current));
        a.jcc(Cc::Ne, fallback);
        a.mov_rm32_sib(SCR0, R_CAGE, R10, 1, slot(r.test));
        a.cmp_rm32(SCR0, Rbp, Self::BEFORE);
        a.jcc(Cc::Ne, fallback);
        // @ref LLP 0032.003#2.2 — pay five entries and the backedge
        // and predicate. Leave four entries plus two ticks and a spare
        // for the existing forwarded return. The chain paid separately.
        a.cmp32_ri(Rbx, 13);
        a.jcc(Cc::Be, fallback);
        a.sub_ri32(Rbx, 7);
        a.mov_rm32(SCR1, Rbp, self.input);
        packed_bits(a, self.mask.op);
        a.mov_mr32_sib(R_CAGE, R10, 1, slot(r.test), SCR0);
        a.jmp(self.target);
        a.buf.bind(fallback);
    }
}

// @ref LLP 0032.002#2.2 — on the literal arm the only preceding write
// is to the distinct owner. A return through these exact roots can reuse
// the predicate's layout and packed integer proofs.
impl ReturnField {
    pub(super) fn update_cursor(
        &self,
        a: &mut X64Asm<'_>,
        guards: &mut Guards,
        miss: Label,
    ) -> Option<()> {
        use crate::arch::x86_64::R_ROOTS;
        use Gpr::{R10, Rdi};
        let r = guards.records?;
        let [(shape, cap, owner), (node, limit, cursor)] = r.roots;
        let c = guards.masks?;
        let m = c.mask(&self.update)?;
        if shape != self.shape
            || self.field >= cap
            || node != self.inner_shape
            || limit < m.cap
            || r.test != m.field
            || guards.cursor.is_none()
            || std::env::var_os("IBEX_JIT_NO_CURSOR_UPDATES").is_some()
        {
            return None;
        }
        #[cfg(test)]
        {
            CURSOR_EMITTED.set(true);
            READY_CURSOR.set(r.writable);
        }
        a.mov_rm32(SCR2, R_ROOTS, i32::from(owner) * 8);
        a.cmp_rm_sib(false, SCR2, R_CAGE, THIS, slot(self.base));
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(R10, R_ROOTS, i32::from(cursor) * 8);
        a.cmp_rm_sib(false, R10, R_CAGE, SCR2, slot(self.field));
        a.jcc(Cc::Ne, miss);
        // @ref LLP 0032.002#2.2 — the owner root is invariant. The
        // live fields above must still name that owner and this cursor.
        // Only this pair of methods may use this child's private word.
        let prior = guards.checked_cursor.take().map(|off| {
            #[cfg(test)]
            CURSOR_METHODS.set(true);
            let hit = a.buf.new_label();
            a.cmp_rm32(R10, Gpr::Rbp, off);
            a.jcc(Cc::E, hit);
            (off, hit)
        });
        guards.check(a, self.method, SCR2, miss);
        guards.check(a, self.inner, R10, miss);
        if let Some((off, hit)) = prior {
            a.mov_mr32(Gpr::Rbp, off, R10);
            a.buf.bind(hit);
        }
        if !r.writable {
            a.mov_rm32_sib(SCR1, R_CAGE, R10, 1, 0);
            a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
            a.jcc(Cc::Ne, miss);
        }
        guards.read_input(a, &c, m.slot, SCR1);
        a.mov_rm32_sib(SCR0, R_CAGE, R10, 1, slot(m.field));
        packed_bits(a, m.op);
        a.mov_mr32_sib(R_CAGE, R10, 1, slot(m.field), SCR0);
        a.mov_rm64(Rdi, R_ROOTS, i32::from(cursor) * 8);
        if guards.forward_mask {
            // @ref LLP 0032.003#2.2 — R10 is the same checked cursor.
            // SCR0 holds the packed predicate field just committed.
            #[cfg(test)]
            FORWARDED.set(true);
            let target = *guards.forwarded.get_or_insert_with(|| a.buf.new_label());
            a.jmp(target);
        }
        Some(())
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static CHILD_ARMS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static SAVED_INPUT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FORWARDED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static READY_CURSOR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CURSOR_METHODS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CURSOR_EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LATE_INPUT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn saved_predicate_operands_expire_on_exit() {
    use crate::arch::x86_64_update::tests::run_source;
    if tests::reentry_disabled()
        || ["LEAF_REENTER", "WALK_ROOM", "WALK_ROOTS", "WALK_MASKS", "SAVED_INPUT"]
            .iter()
            .any(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_some())
    {
        return;
    }
    for operand in ["mask", "limit"] {
        let src = tests::holder_walk().replace("^toggle", &format!("^{operand}"));
        let change = "mask=5;limit=11;walk();zzGate=2;walk();zzGate=4;mask=1;limit=13;walk();";
        SAVED_INPUT.set(false);
        for step in [4, 7, 23, u64::MAX] {
            let run = |jit| run_source(&src, change, step, jit, true, "IBEX_JIT_NO_WALK_ROOM");
            assert_eq!(run(true), run(false), "{operand} at {step}");
        }
        assert!(SAVED_INPUT.get(), "missing saved {operand}");
    }
}

#[test]
fn masks_follow_reentry_and_retry_before_a_coercion() {
    use crate::arch::x86_64_update::tests::run_source;
    if tests::reentry_disabled()
        || std::env::var_os("IBEX_JIT_NO_LEAF_REENTER").is_some()
        || std::env::var_os("IBEX_JIT_NO_WALK_ROOM").is_some()
    {
        return;
    }
    for (op, change) in [
        ("|", "toggle=-3;walk();toggle=15;walk();"),
        ("&", "middle.flags=-1;toggle=19;walk();toggle=2;walk();"),
        (
            "^",
            "toggle={valueOf(){print('mask',++hits);return 7;}};walk();",
        ),
        (
            "^",
            "middle.flags={valueOf(){print('receiver');return -1;}};walk();",
        ),
        (
            "^",
            r#"
            other.give=function(){
                for(var i=0;i<120;i++)globalThis["new"+i]=i;
                toggle=3;return last;
            };
            middle.task.holder=other;walk();
        "#,
        ),
        (
            "^",
            "toggle={valueOf(){throw ++hits;}};try{walk()}catch(e){print(e,list.item===head)}",
        ),
    ] {
        let src = tests::holder_walk().replace('^', op);
        EMITTED.set(false);
        for step in [1, 4, 7, 8, 23, 101, u64::MAX] {
            let run = |jit| run_source(&src, change, step, jit, true, "IBEX_JIT_NO_WALK_ROOM");
            assert_eq!(run(true), run(false), "{change} at {step}");
        }
        if std::env::var_os("IBEX_JIT_NO_WALK_MASKS").is_none() {
            assert!(EMITTED.get(), "missing {op} specialization");
        }
    }
}

#[test]
fn cursor_header_misses_keep_the_advance_and_completed_leaf_distinct() {
    use crate::arch::x86_64_update::{
        predicate::{COPY_EMITTED, HEADER_EMITTED, LIVE_EMITTED, OFFSETS_EMITTED, RUN_EMITTED},
        tests::run_source,
    };
    if tests::reentry_disabled()
        || std::env::var_os("IBEX_JIT_NO_LEAF_REENTER").is_some()
        || std::env::var_os("IBEX_JIT_NO_WALK_ROOM").is_some()
    {
        return;
    }
    let src = tests::holder_walk();
    LIVE_EMITTED.set(false);
    HEADER_EMITTED.set(false);
    RUN_EMITTED.set(false);
    COPY_EMITTED.set(false);
    OFFSETS_EMITTED.set(false);
    for change in [
        // A newly marked prototype retains its fields. On the first path
        // the link store is pending. On the second, mark() already ran.
        "head.x=1;head.next=middle;var obj=Object.create(middle);walk();print(obj.flags);",
        "var obj=Object.create(middle);walk();print(obj.flags);",
        "head.x=1;head.next=middle;Object.freeze(middle);walk();",
        "middle.extra=1;walk();",
        // head.visit() returns middle. Follow multiple links before
        // another call, a getter exit or a non-integer predicate.
        "middle.x=1;middle.next=new Node(last,3);walk();print(list.last);",
        // Preserve the tag on the equality operand. A zero mask must
        // never match just because the two packed integers share a tag.
        r#"mask=0;limit=3;peer.x=3;middle.x=3;middle.next=new Node(last,3);
           last.key=71;walk();print(list.item===null,list.last);"#,
        r#"middle.x=1;middle.next=new Node(new Node(last,5),3);
           last.key=71;walk();print(list.item===null,list.last);"#,
        // Repeated private copies cross different slice boundaries.
        // On a miss the last copied key and current cursor remain visible.
        r#"head.key=41;middle.key=42;last.key=43;
           last.task={route(){print(list.item===last,list.last,middle.flags);return null;}};
           walk();print(list.item,list.last);"#,
        // The link run published the cursor. A non-integer key still
        // needs the ordinary copy before a later call can observe it.
        r#"middle.x=1;middle.next=new Node(last,3);last.key={};
           walk();print(list.last===last.key,list.item);"#,
        r#"middle.x=1;middle.next=new Node(last,3);last.key=71.5;
           last.task={route(){print(list.item===last,list.last);return null;}};
           walk();print(list.item,list.last);"#,
        r#"middle.x=1;middle.next=new Node(last,3);last.key=71;
           last.task={route(){throw list.item===last && list.last===71;}};
           try{walk()}catch(e){print(e,middle.flags,list.item===last,list.last)}"#,
        r#"middle.x=1;var link=new Node(last,3);middle.next=link;
           Object.defineProperty(link,"next",{get(){print(list.item===link,list.last);throw 81}});
           try{walk()}catch(e){print(e,list.item===link)}"#,
        r#"middle.x=1;middle.next=new Node(last,3);
           last.x={valueOf(){print(list.item===last,list.last);return 1}};walk();"#,
        "middle.x=1;middle.next=new Node(last,3);last.task=1;try{walk()}catch(e){print(list.item===last,list.last)}",
    ] {
        for step in [1, 2, 3, 5, 7, 8, 23, 101, u64::MAX] {
            let run = |jit| run_source(&src, change, step, jit, true, "IBEX_JIT_NO_WALK_ROOM");
            assert_eq!(run(true), run(false), "{change} at {step}");
        }
    }
    if std::env::var_os("IBEX_JIT_NO_WALK_HEADER").is_none() {
        assert!(HEADER_EMITTED.get());
        if std::env::var_os("IBEX_JIT_NO_LINK_RUN").is_none()
            && std::env::var_os("IBEX_JIT_NO_LATE_FRAME").is_none()
        {
            assert!(RUN_EMITTED.get());
            assert_eq!(
                LIVE_EMITTED.get(),
                OFFSETS_EMITTED.get() && std::env::var_os("IBEX_JIT_NO_LINK_LIVE").is_none()
            );
            assert_eq!(
                OFFSETS_EMITTED.get(),
                COPY_EMITTED.get() && std::env::var_os("IBEX_JIT_NO_LINK_OFFSETS").is_none()
            );
            assert_eq!(
                COPY_EMITTED.get(),
                std::env::var_os("IBEX_JIT_NO_LINK_COPY").is_none()
            );
        }
    }
}

#[test]
fn late_frames_keep_the_original_cursor_and_retry_the_uncommitted_call() {
    use crate::arch::x86_64_update::tests::run_source;
    if tests::reentry_disabled()
        || [
            "LEAF_REENTER",
            "WALK_ROOM",
            "LEAF_RECHECK",
            "FORWARD_FIELDS",
        ]
        .iter()
        .any(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_some())
    {
        return;
    }
    // A real child receives the staged input after the wrapper's stores.
    // A nested guard miss instead runs the wrapper with its original fields.
    let src = tests::transfer_setup().replace(
        "hits++;\n    return this.holder.peer;",
        "print(++hits,x===b,this===plain,head.first===c,head.x); if(fail)throw x.key; return this.holder.peer;",
    );
    let body = r#"
var plain=new Task(h),fail=false;
function call(task,input) {
    head.task=task;head.x=input?zzGate:2;head.first=b;b.next=c;c.next=null;
    try{list.walk()}catch(e){print(e,hits,list.item===head,head.first===c)}
}
for(var i=0;i<16;++i){
    wait.pending=null;head.task=wait;head.x=2;head.visit();
    wait.pending=a;a.value=0;wait.other=null;head.visit();
    target.first=null;head.x=zzGate;head.first=b;head.visit();
    target.first=null;a.value=2;head.visit();
    head.task=plain;head.x=2;head.visit();head.x=zzGate;head.first=b;head.visit();
}
for(var j=0;j<20;++j) {
    call(plain,false);call(plain,true);
    wait.pending=a;wait.other=null;a.value=0;call(wait,false);
}
fail=true;call(plain,true);
bound={valueOf(){print("bound",++hits);return 1;}};
call(wait,false);bound=2;
plain.holder={give(){print("fallback",this===plain.holder);throw 73;}};
call(plain,false);
Object.defineProperty(b,"next",{get(){print("link",++hits);throw 79;}});
head.x=zzGate;head.first=b;try{list.walk()}catch(e){print(e,head.first===b)}
"#;
    LATE_INPUT.set(false);
    for step in [1, 4, 7, 8, 9, 23, 101, u64::MAX] {
        let run = |jit| run_source(&src, body, step, jit, true, "IBEX_JIT_NO_WALK_ROOM");
        assert_eq!(run(true), run(false), "step {step}");
    }
    if std::env::var_os("IBEX_JIT_NO_LATE_FRAME").is_none()
        && std::env::var_os("IBEX_JIT_NO_WALK_INPUT").is_none()
    {
        assert!(LATE_INPUT.get());
    }
}

#[test]
fn shared_indices_and_child_receivers_expire_on_exit() {
    use crate::arch::x86_64_method::{CHILD_JUMP, OMITTED_CHILD_FRAME};
    use crate::arch::x86_64_update::tests::run_source;
    if tests::reentry_disabled()
        || [
            "LEAF_REENTER",
            "WALK_ROOM",
            "LEAF_RECHECK",
            "FORWARD_FIELDS",
            "WALK_TABLE",
            "WALK_ROOTS",
            "LATE_FRAME",
            "INDEXED_SELECT",
            "CONDITIONAL_UPDATE",
        ]
        .iter()
        .any(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_some())
    {
        return;
    }
    OMITTED_CHILD_FRAME.set(false);
    CHILD_JUMP.set(false);
    CHILD_ARMS.set(false);
    branch::SHARED_CHOICES.set(false);
    let (_, picker) = tests::PICKER.split_once("function Picker").unwrap();
    let third = picker
        .replace("Picker", "Third")
        .replace("this.count=100;", "this.count=100;this.extra=1;");
    let source = tests::transfer_setup() + tests::PICKER + "function Third" + &third;
    let body = r#"
var low=new Node(null,1),tab=new Table(low,target,peer),pick=new Picker(tab);
var third=new Third(tab);
for(var i=0;i<16;++i){
    head.task=wait;head.x=2;wait.pending=null;head.visit();
    wait.pending=a;a.value=0;wait.other=null;head.visit();
    target.first=null;head.x=zzGate;b.next=i%2?null:c;head.first=b;head.visit();
    target.first=null;a.value=2;head.visit();
    head.x=2;head.task=pick;pick.bits=i;head.visit();
    head.task=third;third.bits=i;head.visit();
}
pick.count=1;pick.route(null);pick.count=100;
for(var j=0;j<20;++j){
    head.task=wait;target.first=null;a.value=2;wait.pending=a;list.walk();
    head.task=pick;pick.bits=j;list.walk();
}
// The first literal visit returns the peer. Keep the same receiver
// and copied key for its object visit and check both sets of stores.
head.task=wait;head.x=2;wait.pending=a;wait.other=null;a.value=0;
target.first=null;peer.task=wait;peer.key=head.key;peer.x=zzGate;
peer.first=b;b.next=null;list.walk();
print(peer.x,peer.first===null,a.value,b.value,target.first===b);
peer.key=1;peer.x=1;head.task=pick;
function cycle(){
    pick.bits=3;pick.count=6;
    try{list.walk()}catch(e){print(e,hits)}
    print(pick.bits,pick.count,low.flags,target.flags,peer.flags);
}
// Alternate receivers in one walk. On its third visit, the older
// receiver reaches the stop call and must use its own method again.
var middle=new Node(null,2),other=new Picker(new Table(low,low,head));
middle.task=other;
var saved=pick.table;
pick.table=new Table(low,low,middle);
// Reuse the same child and row, first with a literal and then with
// a staged object. Picker must retry the wrapper on its object arm.
middle.task=pick;middle.x=zzGate;middle.first=c;c.next=null;
pick.bits=3;pick.count=4;list.walk();
print(middle.x,middle.first===null,hits,pick.count);
middle.task=other;
function alternate(){
    pick.count=3;other.count=5;list.walk();
    print(hits,pick.count,other.count,head.x,middle.x);
}
alternate();
// Different shapes collide at the same slot. A different key on
// the same cursor can also move an existing receiver to another slot.
middle.task=third;third.table=other.table;
middle.key=head.key+8;alternate();
middle.key=head.key+7;alternate();
middle.task=other;
var proto={route:Picker.prototype.route};
Object.setPrototypeOf(other,proto);alternate();
proto.route=function(){++hits;return head;};alternate();
pick.table=saved;
peer.next=head;target.next=head;
cycle();
tab.rows[1]=low;cycle();
tab.rows=[target];cycle();
tab.rows=[target,low];zzSecond=0;cycle();
zzFirst={valueOf(){++hits;return 1;}};cycle();zzFirst=0;
Table.prototype.stop=function(){this.rows=[low,target];zzSecond=1;hits++;return null;};
cycle();cycle();
Picker.prototype.route=function(){throw ++hits;};cycle();
"#;
    for step in [u64::MAX, 1, 7, 9, 10, 23, 101] {
        let run = |jit| run_source(&source, body, step, jit, true, "IBEX_JIT_NO_WALK_CHILD");
        assert_eq!(run(true), run(false), "step {step}");
    }
    if ["WALK_INPUT", "SHIFT_TABLE", "SHIFT_INPUT"]
        .iter()
        .all(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_none())
    {
        assert!(branch::SHARED_CHOICES.get(), "missing shared indices or table");
        if std::env::var_os("IBEX_JIT_NO_OMIT_FRAME").is_none()
            && std::env::var_os("IBEX_JIT_NO_WALK_CHILD").is_none()
        {
            assert!(OMITTED_CHILD_FRAME.get(), "unused child frame still emitted");
            if std::env::var_os("IBEX_JIT_NO_CHILD_JUMP").is_none()
                && std::env::var_os("IBEX_JIT_NO_FAST_CHILD").is_none()
            {
                assert!(CHILD_JUMP.get(), "missing indexed child dispatch");
                if std::env::var_os("IBEX_JIT_NO_CHILD_ARMS").is_none() {
                    assert!(CHILD_ARMS.get(), "missing argument-specific entry points");
                }
            }
        }
    }
}

#[cfg(test)]
fn nested_updates_disabled() -> bool {
    tests::reentry_disabled()
        || [
            "LEAF_REENTER",
            "WALK_ROOM",
            "WALK_ROOTS",
            "LATE_FRAME",
            "WALK_MASKS",
            "FORWARD_FIELDS",
        ]
        .iter()
        .any(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_some())
}

#[cfg(test)]
fn nested_update_source(multiple: bool) -> String {
    let visit = tests::VISIT
        .replace("this.flags=this.flags^toggle", "this.x=this.x|toggle")
        .replace("this.item=null", "this.count=0;this.item=null")
        .replace(
            "arg=1;this.key=this.key+1;",
            r#"
            arg=this.first;
            this.first=arg.next;
            if(this.first==null)this.x=zzEmpty;
            else this.x=zzFull;
        "#,
        );
    let setup = "var mask=1,limit=9,zzGate=4,toggle=1,zzEmpty=2,zzFull=6,hits=0;";
    let methods = r#"
List.prototype.give=function(){this.item.mark();return this.item;};
List.prototype.hold=function(){this.count++;this.item.mark();return this.item.next;};
"#;
    let route = r#"
function Task(h){this.holder=h;this.saved=null;}
Task.prototype.route=function(input){
    if(input==null)return this.holder.give();
    this.saved=input;
    return this.holder.hold();
};
"#;
    let init = "var task=new Task(list),a={next:null},b={next:a};";
    let warm = r#"
head.task=task;head.next=peer;list.item=head;
for(var j=0;j<20;j++){
    head.x=2;head.visit();
    head.x=zzGate;head.first=j%2?a:b;head.visit();
}
function run(x){
    head.x=x;head.first=b;task.saved=null;
    try{list.walk()}catch(e){print(e)}
    print(head.x,head.first===a,task.saved===b,list.count,peer.x,hits);
}
"#;
    if !multiple {
        return [setup, &visit, methods, route, init, warm].concat();
    }
    // Distinct route sites give each shape monomorphic feedback.
    let other = route
        .replace("Task", "Other")
        .replace("this.saved=null;", "this.saved=null;this.extra=1;");
    let third = route
        .replace("Task", "Third")
        .replace("this.saved=null;", "this.saved=null;this.more=1;");
    let select = "head.task=j%3==0?task:j%3==1?second:third;";
    [
        "var mask=1,limit=9,zzGate=4,toggle=6,zzEmpty=2,zzFull=4,hits=0;",
        &visit.replace("this.x=this.x|toggle", "this.x=this.x^toggle"),
        methods,
        route,
        init,
        &other,
        &third,
        "var second=new Other(list),third=new Third(list);",
        &warm.replace(
            "head.x=2;head.visit();",
            &(select.to_owned() + "head.x=2;head.visit();"),
        ),
        "for(var j=0;j<20;j++){",
        select,
        "run(2);run(zzGate);}head.task=task;head.next=head;",
    ]
    .concat()
}

#[test]
fn nested_updates_recheck_cursor_methods_after_a_change() {
    use crate::arch::x86_64_update::tests::run_source;
    if nested_updates_disabled() {
        return;
    }
    // Three child shapes enable indexed dispatch. Returning to the
    // same node alternates the literal and object arms until the list
    // of arguments is exhausted. The next projection then throws.
    let src = nested_update_source(true);
    CURSOR_METHODS.set(false);
    for change in [
        "run(2);print(list.item===head,head.first===null);",
        r#"var next=new Node(null,2);next.task=task;head.next=next;
           Object.setPrototypeOf(next,{skip:Node.prototype.skip,visit:Node.prototype.visit,
               mark:function(){throw ++hits;}});
           run(2);print(list.item===next,next.x,hits);"#,
        // A guest call ends the reservation even when it returns
        // the cursor whose offset had just been remembered.
        r#"var next=new Node(null,2);head.next=next;
           next.task={route:function(){
               Node.prototype.mark=function(){throw ++hits;};
               return head;
           }};
           run(2);if(hits!==1)throw "expected the replacement method";"#,
        "Node.prototype.mark=function(){throw ++hits;};run(2);",
        "var alt=new List(head);alt.item=head;task.holder=alt;run(2);",
    ] {
        for step in [4, 7, 9, 17, 101, u64::MAX] {
            let run = |jit| run_source(&src, change, step, jit, true, "IBEX_JIT_NO_WALK_ROOM");
            assert_eq!(run(true), run(false), "{change} at {step}");
        }
    }
    if [
        "WALK_CHILD",
        "CHILD_JUMP",
        "FAST_CHILD",
        "CURSOR_UPDATES",
        "CURSOR_METHODS",
    ]
    .iter()
    .all(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_none())
    {
        assert!(CURSOR_METHODS.get());
    }
}

#[test]
fn nested_updates_check_both_identities_before_writing() {
    use crate::arch::x86_64_update::tests::run_source;
    if nested_updates_disabled() {
        return;
    }
    let setup = nested_update_source(false);
    let changes = r#"
for(var i=0;i<16;++i){run(2);run(zzGate);}
var other=new List(head);
other.item=peer;task.holder=other;run(2);
other.item=head;run(zzGate);print(other.count);
task.holder=list;list.count=268435455;run(zzGate);
toggle={valueOf(){print(++hits,head.x,task.saved===b,list.count);return 1;}};
run(2);run(zzGate);toggle=1;
"#;
    let src = setup + changes;
    FORWARDED.set(false);
    CURSOR_EMITTED.set(false);
    READY_CURSOR.set(false);
    pending::COUNT_EMITTED.set(false);
    pending::DIRECT_RESUME.set(false);
    for change in [
        "Node.prototype.mark=function(){throw ++hits;};run(2);run(zzGate);",
        r#"Object.seal(head);run(2);run(zzGate);
           head.x=zzGate;head.first=b;Object.freeze(head);
           try{list.walk()}catch(e){print(e,head.x,head.first===b,list.count)}"#,
    ] {
        for step in [1, 4, 5, 6, 7, 8, 23, 101, u64::MAX] {
            let run = |jit| run_source(&src, change, step, jit, true, "IBEX_JIT_NO_WALK_ROOM");
            assert_eq!(run(true), run(false), "{change} at step {step}");
        }
    }
    if std::env::var_os("IBEX_JIT_NO_LEAF_JUMP").is_none() {
        assert!(pending::DIRECT_RESUME.get());
    }
    if std::env::var_os("IBEX_JIT_NO_CURSOR_UPDATES").is_none() {
        assert!(CURSOR_EMITTED.get());
        if std::env::var_os("IBEX_JIT_NO_WALK_HEADER").is_none() {
            assert_eq!(
                READY_CURSOR.get(),
                std::env::var_os("IBEX_JIT_NO_READY_CURSOR").is_none()
            );
        }
        if ["LINK_RUN", "WALK_HEADER", "MASK_LINK"]
            .iter()
            .all(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_none())
        {
            assert!(FORWARDED.get());
        }
        if std::env::var_os("IBEX_JIT_NO_PENDING_LEAVES").is_none()
            && std::env::var_os("IBEX_JIT_NO_COUNTED_UPDATE").is_none()
        {
            assert!(pending::COUNT_EMITTED.get());
        }
    }
}

impl Guards {
    // @ref LLP 0032.002#2.2 — no shape transition or call can occur
    // between the predicate's global guard and the inline stores.
    pub(in crate::arch::x86_64_update::conditional::indexed) fn may_be_global(
        &self,
        shape: u32,
    ) -> bool {
        self.masks.is_none_or(|c| c.global.0 == shape)
            || std::env::var_os("IBEX_JIT_NO_GLOBAL_SHAPE").is_some()
    }
}

#[test]
fn same_shape_requires_the_global_identity_guard() {
    let mut guards = Guards::default();
    assert!(guards.may_be_global(42));
    guards.masks = Some(Checked {
        global: (42, 4),
        backing: 0,
        saved: None,
        slots: [0; 24],
        len: 1,
        extra: false,
    });
    assert!(guards.may_be_global(42));
    assert_eq!(
        guards.may_be_global(41),
        std::env::var_os("IBEX_JIT_NO_GLOBAL_SHAPE").is_some()
    );
}

#[cfg(test)]
thread_local! {
    static FOLLOW_EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn literal_clear_rechecks_the_cursor_before_following() {
    use crate::arch::x86_64_update::tests::run_source;
    if super::tests::reentry_disabled()
        || [
            "CONDITIONAL_UPDATE",
            "INDEXED_UPDATE",
            "LEAF_REENTER",
            "WALK_ROOM",
            "WALK_ROOTS",
            "LATE_FRAME",
            "WALK_CHILD",
            "FAST_CHILD",
            "CHILD_JUMP",
            "FORWARD_FIELDS",
            "CURSOR_UPDATES",
            "CURSOR_METHODS",
            "WALK_HEADER",
            "READY_CURSOR",
            "MASK_LINK",
            "LINK_RUN",
            "SAVED_INPUT",
            "LEAF_RETAIN",
            "LINK_FUEL",
            "LINK_LIVE",
            "WALK_TABLE",
            "WALK_MASKS",
        ]
        .iter()
        .any(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_some())
    {
        return;
    }
    let mut source = super::tests::transfer_setup()
        .replace("this.flags=this.flags^toggle", "this.x=this.x^mask")
        .replace(
            "this.peer=peer;",
            "this.head=head;this.item=head;this.last=null;",
        )
        .replace("this.peer", "this.item")
        .replace("this.holder.peer", "this.holder.item");
    let plain = super::tests::clear_setup();
    let route = &plain[plain.find("function Task(").unwrap()..];
    for other in ["Other", "Third"] {
        source.push_str(
            &route
                .replace("Task", other)
                .replace(
                    "this.pending=null;}",
                    &format!("this.pending=null;this.{other}=1;}}"),
                )
                .replace("this.holder.peer", "this.holder.item"),
        );
    }
    let body = r#"
Holder.prototype.walk=List.prototype.walk;
var mid=new Node(null,2),end=new Node(null,2);
head.next=mid;mid.next=end;target.key=0;
var task=new Task(h),other=new Other(h),third=new Third(h);
for(var i=0;i<36;++i){
    head.task=i%3==0?task:i%3==1?other:third;
    head.x=zzGate;head.first=a;head.visit();
    head.x=2;head.key=2;head.visit();
    target.first=null;head.task.pending=a;head.task.route(null);
    head.task.pending=b;head.task.route(null);head.task.route(null);
}
head.task=task;mid.task=new Task(h);end.task=new Task(h);
function run(group){
    h.slots[0]=group;
    a.key=b.key=0;a.next=b.next=target.first=mid.first=end.first=null;
    head.x=mid.x=end.x=2;
    task.pending=null;mid.task.pending=a;end.task.pending=b;
    try{h.walk()}catch(e){print(e,h.item===end)}
    print(h.count,hits,head.x,mid.x,end.x,h.last,mid.task.pending===null,end.task.pending===null,
          target.first===a,mid.first===a,a.next===b);
}
for(var i=0;i<18;++i)run(target);
// The indexed destination can be the cursor itself. Its write changes the predicate.
run(mid);
h.count=268435455;run(target);h.count=0;
var otherHolder=new Holder(target,peer);
// Different owner with a different current cursor, then with the same one.
otherHolder.item=peer;mid.task.holder=otherHolder;run(target);
otherHolder.item=mid;run(target);print(otherHolder.count);mid.task.holder=h;
// An otherwise identical cursor can have a different one-hop holder.
var alt={skip:Node.prototype.skip,visit:Node.prototype.visit,
         mark:function(){++hits;throw 81;}};
Object.setPrototypeOf(mid,alt);run(target);
Object.setPrototypeOf(mid,Node.prototype);
Node.prototype.mark=function(){++hits;throw 82;};
run(target);
"#;
    FOLLOW_EMITTED.set(false);
    for step in [1, 6, 7, 10, 11, 12, 13, 14, 15, 23, 101, u64::MAX] {
        let run = |jit| run_source(&source, body, step, jit, true, "IBEX_JIT_NO_WALK_CHILD");
        assert_eq!(run(true), run(false), "step {step}");
    }
    if std::env::var_os("IBEX_JIT_NO_CLEAR_FOLLOW").is_none() {
        assert!(FOLLOW_EMITTED.get());
    }
}
