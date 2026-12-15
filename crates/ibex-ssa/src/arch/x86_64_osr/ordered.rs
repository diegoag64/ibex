//! @ref LLP 0032.002#2.3 — compare one search key with a record and its selected child.
//! All misses restart at the original parent guard, before any visible write.
use super::*;
use crate::abi::*;
use crate::arch::x86_64::R_CAGE;
use crate::arch::{
    Label,
    x86_64::{ALLOC_FP, F_SCR0},
    x86_64_enc::Gpr,
    x86_64_ring::{branch, live},
};
use crate::hir::{
    CmpOp, HirFunction, HirInst, HirOp::*, InlinePair, InlineSlots, Terminator, ValId,
};
use crate::lir::Loc;

struct Arm {
    link: ValId,
    slots: InlinePair,
    children: InlineSlots,
    next: usize,
}

struct Plan {
    cursor: ValId,
    value: ValId,
    slot: u16,
    left: Arm,
    right: Arm,
}

fn number(ins: &[&HirInst], op: CmpOp) -> Option<(ValId, InlineSlots, ValId)> {
    let [g, n, c] = ins else { return None };
    let GuardInlineSlots {
        val,
        slots,
        last: 0,
        ..
    } = g.op
    else {
        return None;
    };
    if !matches!(n.op, LoadObjSlotF64 { obj, slot: 0, .. } if obj == g.val) {
        return None;
    }
    let F64Cmp { a, b, op: cmp } = c.op else {
        return None;
    };
    (cmp == op && b == n.val).then_some((val, slots, a))
}

fn select(h: &HirFunction, bi: usize) -> Option<Plan> {
    let b = &h.blocks[bi];
    let mut it = live(h, b);
    let g = it.next()?;
    if !matches!(g.op, GuardInlineSlots { last: 0, .. }) {
        return None;
    }
    let entry = [g, it.next()?, it.next()?];
    if it.next().is_some() {
        return None;
    }
    let (cursor, keys, value) = number(&entry, CmpOp::Lt)?;
    let (first, alternate) = branch(h, b, entry[2])?;
    let gt = &h.blocks[alternate];
    let gt = match &gt.term {
        Terminator::Jump {
            target,
            args,
            is_backedge: false,
        } if args.is_empty() && live(h, gt).next().is_none() => &h.blocks[target.0 as usize],
        _ => gt,
    };
    let mut cmp = live(h, gt);
    let other = cmp.next()?;
    if cmp.next().is_some()
        || !matches!(other.op, F64Cmp { op: CmpOp::Gt, a, b } if a == value && b == entry[1].val)
    {
        return None;
    }
    let second = branch(h, gt, other)?.0;
    let slot = keys.entries().first()?.1;
    let arm = |i: usize, op: CmpOp| {
        let path = &h.blocks[i];
        let mut path_iter = live(h, path);
        let read = path_iter.next()?;
        let test = path_iter.next()?;
        if path_iter.next().is_some() || !matches!(test.op, ToTruthy(v) if v == read.val) {
            return None;
        }
        let links = |inst: &HirInst| match inst.op {
            LoadObjSlotPoly { obj, slots, .. } if obj == cursor => {
                InlinePair::try_from(slots.entries()).ok()
            }
            GetById { obj, ic, .. } if obj == cursor => {
                Some(h.inline_pairs.iter().find(|p| p.0 == ic)?.1)
            }
            _ => None,
        };
        let slots = links(read)?;
        let next = branch(h, path, test)?.0;
        // A truthy link may be read again before the child comparison.
        // Accept this only when both guards prove the same own data fields.
        let seq: Vec<_> = live(h, &h.blocks[next]).take(5).collect();
        let (source, tail) = match seq.as_slice() {
            [_, _, _] => (read.val, &seq[..]),
            [again, tail @ ..] if tail.len() == 3 => {
                let repeated = links(again)?;
                if !slots.iter().all(|slot| repeated.contains(slot)) {
                    return None;
                }
                (again.val, tail)
            }
            _ => return None,
        };
        let (link, children, a) = number(tail, op)?;
        if a != value || link != source {
            return None;
        }
        let Terminator::Branch {
            cond,
            then_backedge: false,
            else_backedge: false,
            then_args,
            else_args,
            ..
        } = &h.blocks[next].term
        else {
            return None;
        };
        if *cond != seq.last()?.val
            || !then_args.is_empty()
            || !(else_args.is_empty() || else_args.as_slice() == [cursor])
        {
            return None;
        }
        Some(Arm {
            link,
            slots,
            children,
            next,
        })
    };
    let left = arm(first, CmpOp::Lt)?;
    let mut right = arm(second, CmpOp::Gt)?;
    if right.slots[0].0 != left.slots[0].0 {
        right.slots.swap(0, 1)
    }
    for (i, &(s, l)) in left.slots.iter().enumerate() {
        if right.slots[i] != (s, left.slots[1 - i].1)
            || ![keys, left.children, right.children]
                .iter()
                .all(|k| k.entries().contains(&(s, slot)))
        {
            return None;
        }
        if l == u16::MAX || slot == u16::MAX {
            return None;
        }
    }
    if !left.slots[0].0.abs_diff(left.slots[1].0).is_power_of_two() {
        return None;
    }
    Some(Plan {
        cursor,
        value,
        slot,
        left,
        right,
    })
}

impl Plan {
    fn guard(&self, a: &mut X64Asm<'_>, base: Gpr, miss: Label) {
        const {
            assert!(SV_TAG_OBJECT == 0 && SV_EMPTY_BITS & SV_TAG_MASK != 0);
        }
        let [(first, left), (second, right)] = self.left.slots;
        let cap = self.slot.max(left).max(right) + 1;
        a.mov_rm32_sib(SCR1, R_CAGE, base, 1, 0);
        a.cmp8_ri(SCR1, CELL_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.cmp32_ri(SCR1, i32::from(cap) << 16);
        a.jcc(Cc::B, miss);
        a.mov_rm32_sib(Gpr::Rdi, R_CAGE, base, 1, 4);
        a.mov32_rr(SCR1, Gpr::Rdi);
        // The two shape IDs differ by a power of two. After subtraction
        // exactly zero and that distance clear every bit outside the mask.
        a.sub_ri32(SCR1, first.min(second) as i32);
        a.test32_ri(SCR1, !first.abs_diff(second));
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, base, 1, field(self.slot));
        a.mov32_rr(SCR1, SCR0);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_BOXED_DOUBLE as i32);
        a.jcc(Cc::Ne, miss);
        a.movsd_rm_sib(
            F_SCR0,
            R_CAGE,
            SCR0,
            1,
            BD_OFF_VAL as i32 - SV_TAG_BOXED_DOUBLE as i32,
        );
    }
}
fn field(slot: u16) -> i32 {
    OBJ_OFF_SLOTS as i32 + 4 * i32::from(slot)
}

impl X64Emitter<'_> {
    pub(super) fn ordered(&mut self, bi: usize) -> Option<()> {
        if !self.boxes_first {
            return None;
        }
        let p = select(self.hir, bi)?;
        if std::env::var_os("IBEX_JIT_NO_LINK_TEST").is_some()
            || std::env::var_os("IBEX_JIT_NO_PREFETCH_LINKS").is_some()
        {
            return None;
        }
        let loc = |v: ValId| self.lir.val_loc[v.0 as usize];
        let Loc::FpReg(idx) = loc(p.value) else {
            return None;
        };
        if !matches!(loc(p.cursor), Loc::RootSlot(_))
            || ![p.left.link, p.right.link]
                .iter()
                .all(|&v| matches!(loc(v), Loc::RootSlot(_) | Loc::GpReg(_)))
        {
            return None;
        }
        // LIR includes deopt snapshots in liveness. Internal temporaries
        // need no definition unless they escape to one of the four exits.
        let entry = |v: ValId| {
            self.lir.block_live_in[bi].contains(&v) || self.hir.blocks[bi].params.contains(&v)
        };
        if !entry(p.value) || !entry(p.cursor) {
            return None;
        }
        for arm in [&p.left, &p.right] {
            let Terminator::Branch {
                then_bb, else_bb, ..
            } = &self.hir.blocks[arm.next].term
            else {
                return None;
            };
            if loc(arm.link) == loc(p.cursor)
                || [then_bb, else_bb].iter().any(|id| {
                    self.lir.block_live_in[id.0 as usize]
                        .iter()
                        .any(|&v| v != arm.link && (!entry(v) || loc(v) == loc(arm.link)))
                })
            {
                return None;
            }
        }
        #[cfg(test)]
        EMITTED.set(true);
        let x = ALLOC_FP[idx as usize];
        let miss = self.buf.new_label();
        let choose = self.buf.new_label();
        self.load_gp(SCR0, p.cursor);
        let mut a = X64Asm::new(&mut self.buf);
        crate::arch::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR2, SCR0);
        p.guard(&mut a, SCR2, miss);
        let [(first, left), (_, right)] = p.left.slots;
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, field(left));
        a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, field(right));
        for r in [SCR1, SCR3] {
            a.mov32_rr(SCR0, r);
            a.test32_ri(r, SV_TAG_MASK);
            a.cmov32(Cc::Ne, SCR0, SCR2);
            a.prefetch_t0(R_CAGE, SCR0);
        }
        // Shape two exchanges the links. Compare parent against input so
        // JA selects the smaller input and JE catches both ties and NaN.
        a.cmp32_ri(Gpr::Rdi, first as i32);
        a.mov32_rr(SCR0, SCR1);
        a.cmov32(Cc::Ne, SCR1, SCR3);
        a.cmov32(Cc::Ne, SCR3, SCR0);
        a.ucomisd(F_SCR0, x);
        a.jcc(Cc::A, choose);
        a.jcc(Cc::E, miss);
        for (less, arm, r) in [(false, &p.right, SCR3), (true, &p.left, SCR1)] {
            let mut a = X64Asm::new(&mut self.buf);
            if less {
                a.buf.bind(choose);
            }
            a.test32_ri(r, SV_TAG_MASK);
            a.jcc(Cc::Ne, miss);
            a.test32_rr(r, r);
            a.jcc(Cc::E, miss);
            a.mov32_rr(SCR2, r);
            p.guard(&mut a, SCR2, miss);
            for slot in [left, right] {
                a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, field(slot));
                a.test32_ri(SCR1, SV_TAG_MASK);
                a.cmov32(Cc::Ne, SCR1, SCR2);
                a.prefetch_t0(R_CAGE, SCR1);
            }
            a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
            a.or_rr(SCR0, SCR2);
            self.store_gp(arm.link, SCR0);
            let Terminator::Branch {
                then_bb,
                else_bb,
                else_args,
                ..
            } = &self.hir.blocks[arm.next].term
            else {
                unreachable!()
            };
            let mut a = X64Asm::new(&mut self.buf);
            if less {
                a.ucomisd(F_SCR0, x)
            } else {
                a.ucomisd(x, F_SCR0)
            }
            a.jcc(Cc::A, self.bb_labels[then_bb.0 as usize]);
            self.emit_edge_moves(else_bb.0 as usize, else_args);
            X64Asm::new(&mut self.buf).jmp(self.bb_labels[else_bb.0 as usize]);
        }
        self.buf.bind(miss);
        Some(())
    }
}

#[cfg(test)]
thread_local! { static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

#[cfg(test)]
#[test]
fn ordered_links_keep_both_directions_and_replay_getters_once() {
    EMITTED.set(false);
    let source = r#"
        function Box() { this.x=0; }
        function path(node, key) {
            var box = new Box(), x = node;
            while (true) {
                if (key < x.k) {
                    if (!x.l) break;
                    if (key < x.l.k) {
                        box.x = x.l; box.prev=x;
                        x = x.l;
                        if (!x.l) break;
                    }
                    x = x.l;
                } else if (key > x.k) {
                    if (!x.r) break;
                    if (key > x.r.k) {
                        box.x = x.r; box.prev=x;
                        x = x.r;
                        if (!x.r) break;
                    }
                    x = x.r;
                } else break;
            }
            return x.k;
        }
        let a={k:0.5,l:null,r:null},b={k:1.5,r:null,l:null};
        let c={k:2.5,l:b,r:null},d={k:3.5,r:null,l:a};
        let e={k:5.5,l:null,r:null},f={k:6.5,r:null,l:null};
        let g={k:7.5,l:null,r:f},h={k:8.5,r:e,l:null};
        let u={k:4.5,l:d,r:g},v={k:4.5,r:h,l:c};
        let n=0;
        for(let i=0;i<32;i++) {
           let x = i%2?u:v;
           n += path(x,-1.5)+path(x,9.5)+path(x,3.75)+path(x,4.75);
        }
        n += path(u,NaN) + path(v,4.5);
        d.k = 3;
        n += path(u,3.75);
        d.k = -0;
        n += path(u,+0);
        d.k = NaN;
        n += Number.isNaN(path(u,3.75)) ? 5 : 0;
        d.k = 3.5;
        let hits=0;
        Object.defineProperty(u,"l",{get(){hits++;return d;}});
        n += path(u,-1.5);
        globalThis.result=n+100*hits;
    "#;
    crate::slots::check_storage_case(source, 993.5, |h| {
        h.blocks
            .iter()
            .enumerate()
            .any(|(i, _)| select(h, i).is_some())
    });
    if [
        "IBEX_JIT_NO_LINK_TEST",
        "IBEX_JIT_NO_FAST_BOXES",
        "IBEX_JIT_NO_PREFETCH_LINKS",
    ]
    .iter()
    .all(|v| std::env::var_os(v).is_none())
    {
        assert!(EMITTED.get());
    }
}
