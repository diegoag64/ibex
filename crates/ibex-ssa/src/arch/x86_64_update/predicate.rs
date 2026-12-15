//! @ref LLP 0032.003#2.2 — keep both comparisons in a joined integer
//! predicate packed. After a successful inline child, misses resume at the store.
use super::conditional::indexed::{Elements, Records};
use super::{check_number, check_shape};
use crate::abi::*;
use crate::arch::x86_64::{OFF_TMP_OUT, R_CAGE, R_FP, R_VM, SCR0, SCR1, SCR2, SCR3, X64Emitter};
use crate::arch::x86_64_enc::{Cc, Gpr, X64Asm};
use crate::arch::x86_64_method::{Forward, Method};
use crate::arch::x86_64_ring::{branch, forward, live};
use crate::arch::{Label, Section};
use crate::hir::Terminator;
use crate::hir::{
    CmpOp, HirFunction, HirInst,
    HirOp::*,
    IntBinOp,
    IntBinOp::{BitAnd, BitOr},
    ValId,
};
use crate::lir::LirFunction;

mod links;

struct Test {
    value: ValId,
    slot: u16,
    overflow: bool,
    masked: bool,
    op: CmpOp,
}

struct Uses<'a> {
    internal: &'a [u32],
    edges: &'a [u32],
}

struct Global {
    shape: u32,
    cap: u16,
    exact: Option<u32>,
}

struct Predicate {
    receiver: ValId,
    slot: u16,
    global: Option<Global>,
    left: Test,
    right: Test,
    result: ValId,
    deopt: u32,
    op: IntBinOp,
    walk: Option<Walk>,
}

impl Uses<'_> {
    fn private_uses(&self, v: ValId, n: u32) -> bool {
        self.internal[v.0 as usize] == n && self.edges[v.0 as usize] == 0
    }

    fn comparison<'a>(
        &self,
        it: &mut impl Iterator<Item = &'a HirInst>,
        x: ValId,
        base: ValId,
        exit: u32,
    ) -> Option<Test> {
        let y = it.next()?;
        let LoadObjSlotI32 {
            obj,
            slot,
            overflow,
            deopt,
        } = y.op
        else {
            return None;
        };
        if obj != base || deopt != exit || !self.private_uses(y.val, 1) {
            return None;
        }
        let mut cmp = it.next()?;
        let (left, right, masked) = if let I32Bin { op: BitAnd, a, b } = cmp.op {
            let zero = it.next()?;
            if !matches!(zero.op, ConstI32(0))
                || a != x
                || b != y.val
                || !self.private_uses(cmp.val, 1)
                || !self.private_uses(zero.val, 1)
            {
                return None;
            }
            let left = cmp.val;
            cmp = it.next()?;
            (left, zero.val, true)
        } else {
            (x, y.val, false)
        };
        let I32Cmp { op, a, b } = cmp.op else {
            return None;
        };
        if a != left || b != right || !self.private_uses(cmp.val, 1) {
            return None;
        }
        Some(Test {
            value: cmp.val,
            slot,
            overflow,
            op,
            masked,
        })
    }

    // The pair is pure, its inputs are checked at the same exit and
    // none of the eliminated values survive outside these two blocks.
    fn select(&self, h: &HirFunction, bi: usize, lir: &LirFunction) -> Option<Predicate> {
        let first = &h.blocks[bi];
        if first.insts.len() < 3 || !first.params.is_empty() {
            return None;
        }
        let mut it = live(h, first).peekable();
        let x = it.next()?;
        let LoadObjSlotI32 {
            obj,
            slot,
            overflow: false,
            deopt,
        } = x.op
        else {
            return None;
        };
        let (base, global) = if matches!(it.peek()?.op, LoadGlobal) {
            let root = it.next()?;
            let guard = it.next()?;
            let GuardObjShape {
                val,
                shape_id,
                min_inline_cap,
                deopt: d,
            } = guard.op
            else {
                return None;
            };
            if val != root.val
                || d != deopt
                || !self.private_uses(root.val, 1)
                || !self.private_uses(guard.val, 2)
            {
                return None;
            }
            (
                guard.val,
                Some(Global {
                    shape: shape_id,
                    cap: min_inline_cap,
                    exact: h.overflow_caps.get(&shape_id).copied(),
                }),
            )
        } else {
            (obj, None)
        };
        let left = self.comparison(&mut it, x.val, base, deopt)?;
        if forward(&mut it, first, &[])? != bi + 1 {
            return None;
        }
        let second = &h.blocks[bi + 1];
        if second.preds != [first.id] || !second.params.is_empty() {
            return None;
        }
        let mut it = live(h, second);
        let right = self.comparison(&mut it, x.val, base, deopt)?;
        let join = it.next()?;
        let I32Bin {
            op: op @ (BitOr | BitAnd),
            a,
            b,
        } = join.op
        else {
            return None;
        };
        if a != left.value
            || b != right.value
            || self.internal[join.val.0 as usize] != 0
            || self.edges[join.val.0 as usize] != 1
            || forward(&mut it, second, &[join.val])? != bi + 2
        {
            return None;
        }
        let end = &h.blocks[bi + 2];
        let &[result] = end.params.as_slice() else {
            return None;
        };
        if !matches!(live(h,end).next()?.op, ChargeCallFuel { deopt: d, .. } if d == deopt)
            || !self.private_uses(x.val, 2)
            || std::env::var_os("IBEX_JIT_NO_PACKED_TESTS").is_some()
        {
            return None;
        }
        for read in [&left, &right] {
            if read.overflow {
                global.as_ref()?.exact?;
            } else if global.as_ref().is_some_and(|g| read.slot >= g.cap) {
                return None;
            }
        }
        let walk = global.as_ref().and_then(|g| {
            let (yes, no) = direct_branch(h, bi, result, self)?;
            let plan = walk(h, bi, yes, no, obj, slot, g.shape)?;
            // A dead block parameter can share a register with another
            // live value. Refresh only locations live on entry here.
            [obj, plan.cursor, plan.owner]
                .iter()
                .all(|v| lir.block_live_in[bi].contains(v))
                .then_some(plan)
        });
        Some(Predicate {
            walk,
            receiver: obj,
            slot,
            global,
            left,
            right,
            result,
            deopt,
            op,
        })
    }
}

// @ref LLP 0032.003#2.2 — bypass the merge only when its sole
// consumer branches immediately. No moves or polls on either edge.
fn direct_branch(h: &HirFunction, bi: usize, result: ValId, uses: &Uses) -> Option<(usize, usize)> {
    let end = &h.blocks[bi + 2];
    let mut it = live(h, end);
    if !matches!(it.next()?.op, ChargeCallFuel { count: 1, .. }) {
        return None;
    }
    let test = &h.blocks[forward(&mut it, end, &[result])?];
    let &[cond] = test.params.as_slice() else {
        return None;
    };
    if live(h, test).next().is_some()
        || ![result, cond]
            .into_iter()
            .all(|v| uses.edges[v.0 as usize] == 1 && uses.internal[v.0 as usize] == 0)
    {
        return None;
    }
    branch(h, test, h.inst(cond))
}

#[derive(Clone, Copy)]
struct Walk {
    epoch: u32,
    yes: usize,
    no: usize,
    cursor: ValId,
    owner: ValId,
    source: u16,
    dest: u16,
    shape: u32,
    cap: u16,
}

// A successful test advances a single stored cursor. The only other
// header argument is the invariant receiver. No effect or safepoint
// can change the global object, the receiver layout or the epoch.
fn walk(
    h: &HirFunction,
    bi: usize,
    yes: usize,
    no: usize,
    receiver: ValId,
    slot: u16,
    gshape: u32,
) -> Option<Walk> {
    if std::env::var_os("IBEX_JIT_NO_PACKED_WALK").is_some() {
        return None;
    }
    let arm = &h.blocks[yes];
    let mut it = live(h, arm);
    let next = it.next()?;
    let LoadObjSlot { obj, slot: source } = next.op else {
        return None;
    };
    let StoreObjSlot {
        obj: owner,
        slot: dest,
        val,
        ..
    } = it.next()?.op
    else {
        return None;
    };
    if obj != receiver || val != next.val {
        return None;
    }
    let header = &h.blocks[forward(&mut it, arm, &[val])?];
    let &[cursor] = header.params.as_slice() else {
        return None;
    };
    let mut it = live(h, header);
    let guard = it.next()?;
    let GuardObjShape {
        val: base,
        shape_id: dst,
        min_inline_cap: limit,
        ..
    } = guard.op
    else {
        return None;
    };
    let test = it.next()?;
    let Terminator::Branch {
        cond,
        else_bb,
        else_args,
        else_backedge: true,
        ..
    } = &header.term
    else {
        return None;
    };
    if guard.val != owner
        || dest >= limit
        || dst == gshape
        || !matches!(h.inst(base).op, LoadThis)
        || it.next().is_some()
        || !matches!(test.op, TaggedIsNullish(v) if v==cursor)
        || *cond != test.val
        || else_args.as_slice() != [base]
    {
        return None;
    }
    let tail = &h.blocks[else_bb.0 as usize];
    let mut it = live(h, tail);
    let GuardProtoEpoch {
        expected: epoch, ..
    } = it.next()?.op
    else {
        return None;
    };
    let node = it.next()?;
    let GuardObjShape {
        val: current,
        shape_id: shape,
        min_inline_cap: cap,
        ..
    } = node.op
    else {
        return None;
    };
    if forward(&mut it, tail, &[])? != bi
        || h.blocks[bi].preds != [tail.id]
        || tail.preds != [header.id]
        || node.val != receiver
        || current != cursor
        || shape == dst
        || source >= cap
        || slot >= cap
        || h.overflow_caps.contains_key(&shape)
    {
        return None;
    }
    Some(Walk {
        epoch,
        yes,
        no,
        cursor,
        owner,
        source,
        dest,
        shape,
        cap,
    })
}

impl X64Emitter<'_> {
    // Only the two globals remain in SCR0 and SCR3. A mask already
    // tested may have its low tag bits cleared, an idempotent operation.
    fn emit_walk(
        &mut self,
        w: Walk,
        receiver: ValId,
        slot: u16,
        again: Label,
        reservation: Option<Resume>,
        keep_field: bool,
    ) {
        use Gpr::Rdi;
        let slow = self.bb_labels[w.yes];
        let reserved = reservation.is_some();
        let off = |n: u16| OBJ_OFF_SLOTS as i32 + 4 * i32::from(n);
        // A reserved advance can keep the next packed field in SCR2
        // through the tag and fuel checks. Load the owner at the store.
        if !keep_field {
            self.load_gp(SCR2, w.owner);
        }
        self.load_gp(Rdi, receiver);
        let mut a = X64Asm::new(&mut self.buf);
        if !keep_field {
            a.mov32_rr(SCR2, SCR2);
        }
        a.mov32_rr(Rdi, Rdi);
        a.mov_rm32_sib(SCR1, R_CAGE, Rdi, 1, off(w.source));
        a.test32_ri(SCR1, SV_TAG_MASK);
        a.jcc(Cc::Ne, slow);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, slow);
        if let Some(header) = reservation.and_then(|s| s.cursor_header(self.spill_base_off)) {
            a.mov_rm64_sib(Rdi, R_CAGE, SCR1, 1, 0);
            a.cmp_rm64(Rdi, Gpr::Rbp, header);
            a.jcc(Cc::Ne, slow);
        } else {
            a.cmp8_mi_sib(R_CAGE, SCR1, 0, CELL_OBJECT);
            a.jcc(Cc::Ne, slow);
            a.cmp32_mi_sib(R_CAGE, SCR1, 4, w.shape as i32);
            a.jcc(Cc::Ne, slow);
            a.cmp32_mi_sib(R_CAGE, SCR1, 0, i32::from(w.cap) << 16);
            a.jcc(Cc::B, slow);
        }
        if reserved {
            // Validate the next predicate before committing the advance.
            // The owner cannot alias a link. A miss takes the original
            // true arm without charging either the backedge or predicate.
            if keep_field {
                a.mov_rm32_sib(SCR2, R_CAGE, SCR1, 1, off(slot));
                a.mov32_rr(Rdi, SCR2);
            } else {
                a.mov_rm32_sib(Rdi, R_CAGE, SCR1, 1, off(slot));
            }
            a.and32_ri(Rdi, SV_TAG_MASK);
            a.cmp32_ri(Rdi, SV_TAG_SMI as i32);
            a.jcc(Cc::Ne, slow);
            a.mov_rm32(Rdi, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            a.cmp32_ri(Rdi, 2);
            a.jcc(Cc::Be, slow);
            a.sub_ri32(Rdi, 2);
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, Rdi);
        } else {
            a.mov_rm32_sib(Rdi, R_CAGE, SCR2, 1, 0);
            a.test32_ri(
                Rdi,
                C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_CELL_IS_PROTO,
            );
            a.jcc(Cc::Ne, slow);
            // Keep old destinations on the regular barrier path.
            a.mov_rm32(Rdi, R_VM, VM_OFF_NURSERY_START as i32);
            a.cmp32_rr(SCR2, Rdi);
            a.jcc(Cc::B, slow);
            a.mov_rm32(Rdi, R_VM, VM_OFF_NURSERY_END as i32);
            a.cmp32_rr(SCR2, Rdi);
            a.jcc(Cc::Ae, slow);
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 1);
            a.jcc(Cc::Be, slow);
            a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        }
        if keep_field {
            self.load_gp(Rdi, w.owner);
            let mut a = X64Asm::new(&mut self.buf);
            a.mov32_rr(Rdi, Rdi);
            a.mov_mr32_sib(R_CAGE, Rdi, 1, off(w.dest), SCR1);
        } else {
            a.mov_mr32_sib(R_CAGE, SCR2, 1, off(w.dest), SCR1);
        }
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_ri64(Rdi, VAL_PTAG_OBJECT);
        a.or_rr(Rdi, SCR1);
        // The backedge and the repeated shape checks produce exactly
        // these two values. Refresh both for the next pre-call snapshot.
        self.store_gp(w.cursor, Rdi);
        self.store_gp(receiver, Rdi);
        let mut a = X64Asm::new(&mut self.buf);
        if !keep_field {
            a.mov_rm32_sib(SCR2, R_CAGE, SCR1, 1, off(slot));
        }
        a.jmp(again);
    }

    pub(in crate::arch) fn emit_packed_predicate(&mut self, bi: usize) -> Option<()> {
        let Predicate {
            receiver,
            walk,
            slot,
            global,
            left,
            right,
            result,
            deopt,
            op,
        } = Uses {
            internal: &self.val_inst_deopt_uses,
            edges: &self.val_term_uses,
        }
        .select(self.hir, bi, self.lir)?;
        // The second block has no other predecessors and its successor
        // takes only the boolean. Retain the original charge for fallback.
        self.buf.set_section(Section::Hot);
        self.buf.bind(self.bb_labels[bi]);
        self.buf.bind(self.bb_labels[bi + 1]);
        let miss = self.alloc_deopt_stub(deopt);
        let dispatch = self
            .lir
            .forward
            .as_ref()
            .and_then(|f| f.dispatch)
            .filter(|d| d.predicate == bi)
            .zip(self.walk_entry);
        let saved = dispatch.and_then(|(d, _)| d.saved(self.spill_base_off));
        self.load_gp(SCR0, receiver);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov32_rr(SCR0, SCR0);
        a.mov_rm32_sib(
            SCR2,
            R_CAGE,
            SCR0,
            1,
            OBJ_OFF_SLOTS as i32 + 4 * i32::from(slot),
        );
        if let Some(g) = global {
            a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
            check_shape(&mut a, g.shape, g.cap, g.exact, miss);
        }
        if let Some(last) = [&left, &right]
            .iter()
            .filter(|r| r.overflow)
            .map(|r| r.slot)
            .max()
        {
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, OBJ_OFF_OVERFLOW as i32);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, miss);
            a.cmp32_mi_sib(R_CAGE, SCR1, SVA_OFF_LEN as i32, i32::from(last));
            a.jcc(Cc::Be, miss);
            if dispatch.is_some() {
                a.mov_mr32(Gpr::Rbp, saved.unwrap_or(OVERFLOW), SCR1);
            }
        }
        for (read, dst) in [(&left, SCR3), (&right, SCR0)] {
            let (base, offset) = if read.overflow {
                (SCR1, SVA_OFF_DATA)
            } else {
                (SCR0, OBJ_OFF_SLOTS)
            };
            a.mov_rm32_sib(
                dst,
                R_CAGE,
                base,
                1,
                offset as i32 + 4 * i32::from(read.slot),
            );
        }
        check_number(&mut a, miss);
        if let Some(off) = saved {
            a.mov_mr32(Gpr::Rbp, off - 8, SCR3);
            a.mov_mr32(Gpr::Rbp, off - 4, SCR0);
        }
        let again = a.buf.new_label();
        let reservation = dispatch.and_then(|(d, _)| d.preflight());
        for src in [SCR3, SCR2] {
            if src == SCR2 && reservation.is_none() {
                a.buf.bind(again);
            }
            a.mov32_rr(SCR1, src);
            a.and32_ri(SCR1, SV_TAG_MASK);
            a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
            a.jcc(Cc::Ne, miss);
        }
        if let Some(w) = walk {
            // At a slice boundary preserve the original boolean, live
            // registers and normal budget path. Otherwise no call or
            // safepoint separates the charge from the chosen edge.
            let slow = a.buf.new_label();
            if let Some(saved) = reservation {
                self.reserve_walk(saved, w.cursor, slow);
            }
            let mut a = X64Asm::new(&mut self.buf);
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 1);
            a.jcc(Cc::Be, slow);
            a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            let ready = a.buf.new_label();
            a.buf.bind(ready);
            if reservation.is_some() {
                a.buf.bind(again);
            }
            let yes_lbl = a.buf.new_label();
            let no_lbl = if dispatch.is_some() {
                a.buf.new_label()
            } else {
                self.bb_labels[w.no]
            };
            let and = op == BitAnd;
            let (take, other) = if and {
                (no_lbl, yes_lbl)
            } else {
                (yes_lbl, no_lbl)
            };
            let keep_field =
                reservation.is_some() && std::env::var_os("IBEX_JIT_NO_WALK_VALUE").is_none();
            let first = left.flags(&mut a, SCR3, and);
            a.jcc(first, take);
            if keep_field {
                // The true edge falls through for both conjunction and disjunction.
                let reject = right.flags(&mut a, SCR0, true);
                a.jcc(reject, no_lbl);
            } else {
                let second = right.flags(&mut a, SCR0, and);
                a.jcc(second, take);
                a.jmp(other);
            }
            self.buf.bind(yes_lbl);
            self.emit_walk(w, receiver, slot, again, reservation, keep_field);
            if let Some((d, entry)) = dispatch {
                self.buf.bind(no_lbl);
                let value = if keep_field { receiver } else { w.cursor };
                self.emit_dispatch(d, w, entry.start, value);
                if let Some(((resume, normal), saved)) = entry.resume.zip(d.resume) {
                    self.buf.bind(resume);
                    self.resume_walk(
                        saved,
                        w,
                        receiver,
                        slot,
                        links::Branch {
                            left: &left,
                            right: &right,
                            and,
                            dispatch: no_lbl,
                            copy: (d, entry.start),
                            ready,
                            normal,
                        },
                    );
                }
            }
            self.buf.bind(slow);
        }
        let mut a = X64Asm::new(&mut self.buf);
        left.emit(&mut a, SCR3);
        right.emit(&mut a, SCR0);
        if op == BitAnd {
            a.and32_rr(SCR0, SCR3);
        } else {
            a.or32_rr(SCR0, SCR3);
        }
        a.and32_ri(SCR0, 1);
        self.store_gp(result, SCR0);
        Some(())
    }
}

impl Test {
    fn emit(&self, a: &mut X64Asm<'_>, y: Gpr) {
        let cc = self.flags(a, y, false);
        a.setcc_raw(cc, y);
    }

    fn flags(&self, a: &mut X64Asm<'_>, y: Gpr, invert: bool) -> Cc {
        // Signed order is preserved by 8*x + tag. For a comparison
        // with zero, clear one tag and use TEST's sign and zero flags.
        if self.masked {
            a.and32_ri(y, !SV_TAG_MASK);
        }
        self.packed_flags(a, y, invert)
    }
    fn packed_flags(&self, a: &mut X64Asm<'_>, y: Gpr, invert: bool) -> Cc {
        if self.masked {
            a.test32_rr(y, SCR2);
        } else {
            a.cmp32_rr(SCR2, y);
        }
        match (self.op, invert) {
            (CmpOp::Lt, false) | (CmpOp::Ge, true) => Cc::L,
            (CmpOp::Le, false) | (CmpOp::Gt, true) => Cc::Le,
            (CmpOp::Gt, false) | (CmpOp::Le, true) => Cc::G,
            (CmpOp::Ge, false) | (CmpOp::Lt, true) => Cc::Ge,
            (CmpOp::Eq, false) | (CmpOp::Neq, true) => Cc::E,
            (CmpOp::Neq, false) | (CmpOp::Eq, true) => Cc::Ne,
        }
    }
}

#[cfg(test)]
pub(super) fn selected(h: &HirFunction, lir: &LirFunction, require_walk: bool) -> bool {
    let (mut uses, edges) = h.value_use_counts();
    for state in &h.deopts {
        for &(_, v) in &state.reg_map {
            uses[v.0 as usize] += 1;
        }
    }
    let counts = Uses {
        internal: &uses,
        edges: &edges,
    };
    (0..h.blocks.len()).any(|bi| {
        counts
            .select(h, bi, lir)
            .is_some_and(|p| !require_walk || p.walk.is_some())
    })
}

#[cfg(test)]
#[test]
fn packed_walk_preserves_cursor_guards_and_both_charges() {
    use super::tests::run_source;
    let src = r#"
        var mask=1, limit=4, seen=0;
        function Node(next,x){ this.next=next;this.x=x;this.key=x; }
        Node.prototype.skip=function(){return CONDITION;};
        Node.prototype.visit=function(){ seen+=this.x;return this.next; };
        function Walk(head){this.head=head;this.item=null;this.last=null;}
        Walk.prototype.run=function(){
            this.item=this.head;
            while(this.item!=null){
                if(this.item.skip())this.item=this.item.next;
                else {this.last=this.item.key;this.item=this.item.visit();}
            }
        };
        var head=null;
        for(var j=-4;j<=10;j++)head=new Node(head,j);
        var list=new Walk(head);
        for(var i=0;i<20;i++)list.run();
        print(seen,list.last);
    "#;
    for condition in [
        "(this.x & mask)!=0 || this.x==limit",
        "(this.x & mask)==0 && this.x!=limit",
    ] {
        let code = src.replace("CONDITION", condition);
        for change in [
            "mask=3;limit=-1;head.next.x=0.25;",
            "mask=3;limit=-1;head.next.next={x:7,key:7,next:null,skip:Node.prototype.skip,visit:Node.prototype.visit};",
            "mask=-1;limit=0;Object.defineProperty(head.next,'next',{get(){print('once');return null}});",
            "mask=0;limit=3;Node.prototype.skip=function(){seen++;return true};",
        ] {
            let tail = format!("{change} list.run();print(seen,list.last,list.item);");
            for step in [2, 7, 23, u64::MAX] {
                let run =
                    |jit| run_source(&code, &tail, step, jit, true, "IBEX_JIT_NO_PACKED_WALK");
                assert_eq!(run(true), run(false), "{condition} {change} {step}");
            }
        }
    }
}

// @ref LLP 0032.003#2.2 — hand off the checked backing, integer and
// receiver directly to the wrapper lookup. Only the successful walk
// reaches this entry, with no intervening call or collection.
const OVERFLOW: i32 = OFF_TMP_OUT - 16;

pub(in crate::arch) struct Proof {
    pub(in crate::arch) dispatch: Option<Dispatch>,
}

#[derive(Clone, Copy, Debug)]
pub(in crate::arch) struct Dispatch {
    pub(in crate::arch) bounds: super::conditional::indexed::leaf::Bounds,
    predicate: usize,
    source: u16,
    dest: u16,
    target: u16,
    resume: Option<Resume>,
}

#[derive(Clone, Copy)]
pub(in crate::arch) struct Entry {
    method: Method,
    start: Label,
    pub(in crate::arch) resume: Option<(Label, Label)>,
    pub(in crate::arch) forwarded: Option<Label>,
}

impl Entry {
    pub(in crate::arch) fn new(start: Label, method: Method) -> Self {
        Self {
            method,
            start,
            resume: None,
            forwarded: None,
        }
    }
}

pub(in crate::arch) const CHILD_ROWS: u16 = 8;

#[derive(Clone, Copy, Debug)]
struct Resume {
    base: ValId,
    first: u16,
    preflight: bool,
    elements: bool,
    children: u16,
    jump: bool,
    split: bool,
    header: bool,
    records: Option<Records>,
    cursor_root: Option<i32>,
    private: bool,
}

impl Predicate {
    // Match the rest of the false edge. The unique header owner links it
    // to the same loop and its previously checked layout. We skip the
    // header test and tail moves only if their values cannot escape.
    fn resume<'a>(
        &self,
        h: &HirFunction,
        lir: &LirFunction,
        uses: &Uses<'_>,
        call: ValId,
        (source, copied, target): (u16, u16, u16),
        it: &mut impl Iterator<Item = &'a HirInst>,
    ) -> Option<Resume> {
        use crate::lir::Loc;
        let w = self.walk?;
        let arm = &h.blocks[w.no];
        if !self.left.overflow
            || !self.right.overflow
            || lir.caller_mask(call) != (0, 0)
            || std::env::var_os("IBEX_JIT_NO_LEAF_REENTER").is_some()
            || std::env::var_os("IBEX_JIT_NO_CALL_CURSOR").is_some()
        {
            return None;
        }
        let guard = it.next()?;
        let GuardObjShape {
            val: base,
            shape_id,
            min_inline_cap,
            ..
        } = guard.op
        else {
            return None;
        };
        let StoreObjSlot { obj, slot, val, .. } = it.next()?.op else {
            return None;
        };
        let header = &h.blocks[forward(it, arm, &[call])?];
        let mut hi = live(h, header);
        let owner = hi.next()?;
        let test = hi.next()?;
        let GuardObjShape {
            val: original,
            shape_id: dst,
            min_inline_cap: limit,
            ..
        } = owner.op
        else {
            return None;
        };
        let Terminator::Branch { else_bb, .. } = &header.term else {
            return None;
        };
        let tail = &h.blocks[else_bb.0 as usize];
        if obj != guard.val
            || val != call
            || slot != w.dest
            || min_inline_cap <= slot
            || owner.val != w.owner
            || original != base
            || dst != shape_id
            || limit < min_inline_cap
            || !uses.private_uses(guard.val, 1)
            || uses.internal[test.val.0 as usize] != 0
            || uses.edges[test.val.0 as usize] != 1
            || !tail.params.iter().all(|&v| uses.private_uses(v, 0))
            || !matches!(lir.val_loc[call.0 as usize], Loc::RootSlot(_))
            || !matches!(lir.val_loc[w.owner.0 as usize], Loc::GpReg(_))
            || !matches!(
                lir.val_loc[self.receiver.0 as usize],
                Loc::GpReg(_) | Loc::RootSlot(_)
            )
        {
            return None;
        }
        lir.num_int_stack.checked_add(2)?;
        let Loc::RootSlot(root) = lir.val_loc[w.cursor.0 as usize] else {
            return None;
        };
        let Loc::RootSlot(owner_root) = lir.val_loc[base.0 as usize] else {
            return None;
        };
        Some(Resume {
            base,
            // @ref LLP 0032.003#2.2 — walk_proves matched the two
            // stores and all three reads. Count recovery uses as well.
            private: uses.private_uses(w.owner, 2)
                && uses.private_uses(self.receiver, 3)
                && matches!(lir.val_loc[self.receiver.0 as usize], Loc::GpReg(r)
                    if crate::arch::x86_64::ALLOC_GP[r as usize] == Gpr::Rbx)
                && std::env::var_os("IBEX_JIT_NO_LINK_LIVE").is_none(),
            first: lir.num_int_stack,
            preflight: false,
            elements: false,
            children: 0,
            jump: false,
            split: false,
            header: false,
            records: std::env::var_os("IBEX_JIT_NO_WALK_ROOTS")
                .is_none()
                .then_some(Records {
                    test: self.slot,
                    copied: (slot != copied).then_some(copied),
                    current: slot,
                    source,
                    target,
                    writable: false,
                    roots: [(dst, limit, owner_root), (w.shape, w.cap, root)],
                    elements: None,
                }),
            cursor_root: std::env::var_os("IBEX_JIT_NO_LATE_FRAME")
                .is_none()
                .then_some(i32::from(root) * 8),
        })
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static LIVE_EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static OFFSETS_EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static COPY_EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static RUN_EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static HEADER_EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl Resume {
    // The backing offset, packed pair and optional wrapper entry precede
    // the indexed receivers, cursor header and child tables. A call
    // ends the reservation.
    fn after_table(self, entry: i32) -> i32 {
        let table = if self.elements { Elements::COUNT } else { 0 };
        entry - 8 * (1 + i32::from(table))
    }

    fn first_child(self, entry: i32) -> i32 {
        self.after_table(entry) - 8 * i32::from(self.header)
    }

    fn cursor_header(self, spill: i32) -> Option<i32> {
        self.header
            .then(|| self.after_table(self.offset(spill) - 16))
    }

    fn offset(self, spill: i32) -> i32 {
        spill - i32::from(self.first) * 8
    }
}

impl Dispatch {
    pub(in crate::arch) fn reserve(&mut self, lir: &mut LirFunction, leaves: bool) {
        self.bounds.reserve_holders(&mut lir.num_root_slots);
        if !leaves || std::env::var_os("IBEX_JIT_NO_EARLY_WALK").is_some() {
            self.resume = None;
        }
        if let Some(r) = &mut self.resume {
            lir.num_int_stack += 2;
            if let Some(n) = lir.num_int_stack.checked_add(1)
                && std::env::var_os("IBEX_JIT_NO_WALK_ROOM").is_none()
            {
                r.preflight = true;
                lir.num_int_stack = n;
                if r.records.is_some()
                    && self.bounds.indexed.is_some()
                    && std::env::var_os("IBEX_JIT_NO_WALK_TABLE").is_none()
                    && let Some(end) = n.checked_add(Elements::COUNT)
                {
                    r.elements = true;
                    lir.num_int_stack = end;
                }
                if let Some(end) = lir.num_int_stack.checked_add(1)
                    && std::env::var_os("IBEX_JIT_NO_WALK_HEADER").is_none()
                {
                    r.header = true;
                    if let Some(v) = &mut r.records {
                        v.writable = std::env::var_os("IBEX_JIT_NO_READY_CURSOR").is_none();
                    }
                    lir.num_int_stack = end;
                }
            }
        }
    }

    pub(in crate::arch) fn reserve_children(&mut self, lir: &mut LirFunction, count: usize, fields: bool) {
        if let Some(r) = &mut self.resume
            && r.preflight
            && r.cursor_root.is_some()
            && (1..=8).contains(&count)
            && let Ok(count) = u16::try_from(count)
            && let Some(n) = lir.num_int_stack.checked_add(count)
            && std::env::var_os("IBEX_JIT_NO_WALK_CHILD").is_none()
        {
            r.children = count;
            // @ref LLP 0032.002#2.2 — a longer list of receiver pairs
            // can use one indexed probe. Lay out receiver words first
            // and then their matching local labels, both growing down.
            if count >= 3
                && std::env::var_os("IBEX_JIT_NO_FAST_CHILD").is_none()
                && std::env::var_os("IBEX_JIT_NO_CHILD_JUMP").is_none()
                && let Some(n) = lir.num_int_stack.checked_add(2 * CHILD_ROWS)
            {
                r.jump = true;
                lir.num_int_stack = n;
                // @ref LLP 0032.002#2.2 — reserve the second set of labels
                // only when a wrapper stages an object or supplies a literal.
                if fields
                    && std::env::var_os("IBEX_JIT_NO_CHILD_ARMS").is_none()
                    && let Some(end) = n.checked_add(CHILD_ROWS)
                {
                    r.split = true;
                    lir.num_int_stack = end;
                }
            } else {
                lir.num_int_stack = n;
            }
        }
    }

    pub(in crate::arch) fn elements(self, spill: i32) -> Option<Elements> {
        let r = self.preflight().filter(|r| r.elements)?;
        Some(Elements::new(r.offset(spill), self.bounds.indexed?))
    }

    pub(in crate::arch) fn records(self, spill: i32) -> Option<Records> {
        let r = self.preflight()?;
        let mut records = r.records?;
        records.elements = self.elements(spill);
        if r.cursor_root.is_none() {
            records.copied = None;
        }
        Some(records)
    }

    pub(in crate::arch) fn carries_fuel(self) -> bool {
        self.preflight().is_some_and(Resume::carries_fuel)
    }

    pub(in crate::arch) fn forwards_mask(self) -> bool {
        self.preflight().is_some_and(Resume::links)
            && std::env::var_os("IBEX_JIT_NO_MASK_LINK").is_none()
    }

    pub(in crate::arch) fn reenters(self) -> bool {
        self.resume.is_some()
    }

    pub(in crate::arch) fn reserved(self) -> bool {
        self.preflight().is_some()
    }

    pub(in crate::arch) fn split_child(self) -> bool {
        self.preflight().is_some_and(|r| r.split)
    }

    pub(in crate::arch) fn child_slots(self, entry: i32) -> Option<(i32, u16, bool)> {
        let r = self.preflight().filter(|r| r.children != 0)?;
        Some((r.first_child(entry), r.children, r.jump))
    }

    pub(in crate::arch) fn cursor_root(self) -> Option<i32> {
        self.preflight()?.cursor_root
    }

    fn preflight(self) -> Option<Resume> {
        self.resume.filter(|r| r.preflight)
    }

    pub(in crate::arch) fn saved(self, spill: i32) -> Option<i32> {
        self.resume.map(|r| r.offset(spill))
    }
}

impl X64Emitter<'_> {
    // @ref LLP 0032.003#2.2 — reserve once across checked advances and
    // complete leaves. Any actual call returns through the ordinary header.
    fn reserve_walk(&mut self, saved: Resume, cursor: ValId, slow: Label) {
        use Gpr::{Rbp, Rdi};
        let off = saved.offset(self.spill_base_off);
        let plan = self.lir.forward.as_ref().unwrap();
        for value in [cursor, saved.base] {
            self.load_gp(Rdi, value);
            let mut a = X64Asm::new(&mut self.buf);
            a.mov32_rr(Rdi, Rdi);
            a.cmp8_mi_sib(R_CAGE, Rdi, 0, CELL_OBJECT);
            a.jcc(Cc::Ne, slow);
            if value == cursor
                && let Some(off) = saved.cursor_header(self.spill_base_off)
            {
                // @ref LLP 0032.003#2.2 — the guard established shape and
                // minimum capacity. Save the exact kind, flags, capacity
                // and shape together. A stricter match is safe on both edges.
                #[cfg(test)]
                HEADER_EMITTED.set(true);
                a.mov_rm64_sib(SCR1, R_CAGE, Rdi, 1, 0);
                a.mov_mr64(Rbp, off, SCR1);
                plan.check_cursor(&mut a, slow);
            }
        }
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm32_sib(SCR1, R_CAGE, Rdi, 1, 0);
        a.test32_ri(
            SCR1,
            C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_CELL_IS_PROTO,
        );
        a.jcc(Cc::Ne, slow);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
        a.sub32_rr(Rdi, SCR1);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_SIZE as i32);
        a.cmp32_rr(Rdi, SCR1);
        a.jcc(Cc::Ae, slow);

        let retry = a.buf.new_label();
        let restore = a.buf.new_label();
        let method = self.walk_entry.unwrap().method;
        // prepare preserves the packed cursor field in RDI.
        a.mov32_rr(Rdi, SCR2);
        if let Some(table) = plan.dispatch.and_then(|d| d.elements(self.spill_base_off)) {
            table.reset(&mut a);
        }
        if saved.children != 0 {
            a.xor32_rr(SCR1, SCR1);
            let first = saved.first_child(off - 16);
            // An empty receiver cannot hit. Its label is never read.
            let words = if saved.jump { CHILD_ROWS } else { saved.children };
            for i in 0..words {
                a.mov_mr64(Rbp, first - 8 * i32::from(i), SCR1);
            }
        }
        plan.check_globals(&mut a, off, retry);
        method.prepare(&mut a, retry, Some(plan));
        a.mov_mr64(Rbp, off - 16, SCR1);
        a.mov_mr64(SCR2, FP_OFF_REGS as i32, SCR3);
        a.jmp(restore);
        a.buf.bind(retry);
        a.xor32_rr(SCR1, SCR1);
        a.buf.bind(restore);
        a.mov32_rr(SCR2, Rdi);
        a.mov_rm32(SCR3, Rbp, off - 8);
        a.mov_rm32(SCR0, Rbp, off - 4);
        a.test_rr(SCR1, SCR1);
        a.jcc(Cc::E, slow);
    }

    pub(in crate::arch) fn prepare_walk(
        &mut self,
        p: Method,
        miss: Label,
        early: Option<&Forward>,
    ) -> bool {
        let mut a = X64Asm::new(&mut self.buf);
        if let Some(d) = early.and_then(|n| n.dispatch)
            && let Some(saved) = d.preflight()
        {
            // No safepoint between the revocable entry load and its use.
            // Fuel changes on each iteration, so check it every time.
            if saved.carries_fuel() {
                a.cmp32_ri(Gpr::Rbx, d.bounds.ticks.max(2));
            } else {
                a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, d.bounds.ticks.max(2));
            }
            a.jcc(Cc::Be, miss);
            if saved.cursor_root.is_none() {
                a.lea(SCR2, R_FP, SIZE_CALL_FRAME as i32);
                a.mov_rm64(SCR1, Gpr::Rbp, saved.offset(self.spill_base_off) - 16);
            }
            true
        } else {
            p.prepare(&mut a, miss, early);
            false
        }
    }

    // @ref LLP 0032.003#2.2 — the checked copy and complete leaf arm
    // write inline fields only. No guest call, allocation or collection
    // can change either overflow value, its backing or the owner layout.
    fn resume_walk(
        &mut self,
        saved: Resume,
        w: Walk,
        receiver: ValId,
        slot: u16,
        next: links::Branch<'_>,
    ) {
        use Gpr::{R9, R10, Rbp, Rdi};
        let off = saved.offset(self.spill_base_off);
        let field = |n: u16| OBJ_OFF_SLOTS as i32 + i32::from(n) * 4;
        let miss = self.buf.new_label();
        let links = saved.links();
        let owner = !links || std::env::var_os("IBEX_JIT_NO_LINK_BASE").is_some();
        if owner {
            self.load_gp(SCR3, saved.base);
        }
        let mut a = X64Asm::new(&mut self.buf);
        if !saved.preflight || saved.cursor_root.is_none() {
            a.pop(R9);
        }
        // The leaf always pays its entries. Fold in the backedge and
        // next predicate only when both can complete without a poll.
        saved.load_fuel(&mut a);
        a.sub32_rr(R9, SCR1);
        a.cmp32_ri(R9, 2);
        a.jcc(Cc::Be, miss);
        // A function's property storage can satisfy the original shape.
        // Require an ordinary owner before restoring its guarded value.
        if owner {
            a.mov32_rr(SCR2, SCR3);
        }
        if !saved.preflight {
            a.cmp8_mi_sib(R_CAGE, SCR2, 0, CELL_OBJECT);
            a.jcc(Cc::Ne, miss);
            a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
            a.mov32_rr(SCR0, SCR2);
            a.sub32_rr(SCR0, SCR1);
            a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_SIZE as i32);
            a.cmp32_rr(SCR0, SCR1);
            a.jcc(Cc::Ae, miss);
        }
        a.mov32_rr(SCR0, Rdi);
        if let Some(off) = saved.cursor_header(self.spill_base_off) {
            a.mov_rm64_sib(SCR1, R_CAGE, SCR0, 1, 0);
            a.cmp_rm64(SCR1, Rbp, off);
            a.jcc(Cc::Ne, miss);
        } else {
            check_shape(&mut a, w.shape, w.cap, None, miss);
        }
        // The owner and node have different shapes. Read the next test
        // before storing so a late miss still has the original continuation.
        a.mov32_rr(R10, SCR0);
        a.mov_rm32_sib(SCR0, R_CAGE, R10, 1, field(slot));
        check_number(&mut a, miss);
        if links {
            let header = saved.cursor_header(self.spill_base_off).unwrap();
            if let Some(label) = self.walk_entry.and_then(|e| e.forwarded) {
                // @ref LLP 0032.003#2.2 — the checked cursor update paid
                // no ticks yet. Preserve its tagged result for a short slice.
                let ready = a.buf.new_label();
                a.jmp(ready);
                a.buf.bind(label);
                saved.load_fuel(&mut a);
                a.sub_ri32(R9, 4);
                a.cmp32_ri(R9, 2);
                a.jcc(Cc::Be, miss);
                a.buf.bind(ready);
            }
            next.advance(self, w, receiver, saved.base, slot, (off, header));
        } else {
            a.mov_mr32_sib(R_CAGE, SCR2, 1, field(w.dest), R10);
            a.sub_ri32(R9, 2);
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, R9);
            self.store_gp(w.owner, SCR3);
            self.store_gp(w.cursor, Rdi);
            self.store_gp(receiver, Rdi);
            let mut a = X64Asm::new(&mut self.buf);
            a.mov32_rr(SCR2, SCR0);
            a.mov_rm32(SCR3, Rbp, off - 8);
            a.mov_rm32(SCR0, Rbp, off - 4);
            a.jmp(next.ready);
        }
        let mut a = X64Asm::new(&mut self.buf);
        // Child effects are committed. Resume at the post-call store.
        a.buf.bind(miss);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, R9);
        a.mov_mr64(Rbp, OFF_TMP_OUT, Rdi);
        a.xor32_rr(SCR0, SCR0);
        a.jmp(next.normal);
    }
}

// @ref LLP 0032.003#2.2 — all paths from the packed predicate to a
// forwarded call have checked the same operands, including after a
// successful link advance. A direct dispatch also requires a private
// copy and dead caller registers, including fields materialized on exit.
pub(in crate::arch) fn walk_proves(
    h: &HirFunction,
    lir: &LirFunction,
    call: ValId,
    (shape, epoch): (u32, u32),
    slot: u16,
    target: u16,
    global: (u32, u16, Option<u16>),
) -> Option<Proof> {
    let (mut uses, edges) = h.value_use_counts();
    for state in &h.deopts {
        for &(_, v) in &state.reg_map {
            uses[v.0 as usize] += 1;
        }
    }
    let uses = Uses {
        internal: &uses,
        edges: &edges,
    };
    let proves = |bi| {
        let p = uses.select(h, bi, lir)?;
        let w = p.walk?;
        let g = p.global.as_ref()?;
        let (_, _, cap) = global;
        if p.slot != slot
            || w.shape != shape
            || w.cap <= target
            || g.shape != global.0
            || g.exact != cap.map(u32::from)
            || cap.is_none()
            || !(p.left.overflow || p.right.overflow)
        {
            return None;
        }
        let end = &h.blocks[bi + 2];
        let Terminator::Jump { target: test, .. } = end.term else {
            return None;
        };
        let branch = &h.blocks[test.0 as usize];
        let arm = &h.blocks[w.no];
        if end.preds != [h.blocks[bi + 1].id]
            || branch.preds != [end.id]
            || arm.preds != [branch.id]
        {
            return None;
        }
        let mut it = live(h, arm);
        let mut next = it.next()?;
        let mut copy = None;
        if let LoadObjSlot { obj, slot: source } = next.op {
            let StoreObjSlot {
                obj: owner,
                val,
                slot: dest,
                deopt,
            } = it.next()?.op
            else {
                return None;
            };
            if obj != p.receiver || owner != w.owner || val != next.val {
                return None;
            }
            let exits = h.deopts[deopt as usize]
                .reg_map
                .iter()
                .filter(|&&(_, v)| v == val)
                .count();
            if uses.private_uses(val, 1 + exits as u32)
                && source < w.cap
                && matches!(h.inst(owner).op, GuardObjShape { min_inline_cap, .. } if dest < min_inline_cap)
            {
                copy = Some((source, dest));
            }
            next = it.next()?;
        }
        let CallProp { obj, deopt, .. } = next.op else {
            return None;
        };
        if next.val != call || obj != w.cursor {
            return None;
        }
        // The slow lookup and the call's own exit can both need the
        // original receiver. Never overwrite an input to either one.
        use crate::lir::Loc;
        let dispatch = copy.and_then(|(source, dest)| {
            (w.no < bi
                && w.epoch == epoch
                && lir.caller_mask(call).0 == 0
                && matches!(lir.val_loc[obj.0 as usize], Loc::RootSlot(_))
                && !h.deopts[deopt as usize].reg_map.iter().any(|&(_, v)| {
                    matches!(lir.val_loc[v.0 as usize], Loc::GpReg(1..))
                        || matches!(h.inst(v).op, VirtualObj { .. })
                })
                && std::env::var_os("IBEX_JIT_NO_WALK_DISPATCH").is_none())
            .then(|| Dispatch {
                bounds: Default::default(),
                predicate: bi,
                resume: p.resume(h, lir, &uses, call, (source, dest, target), &mut it),
                source,
                dest,
                target,
            })
        });
        Some(Proof { dispatch })
    };
    (0..h.blocks.len()).find_map(proves)
}

#[cfg(test)]
const FORWARDED: &str = r#"
        var mask=1,limit=9,zzGate=4,hits=0,trip=false;
        function Sink(next){this.next=next;}
        Sink.prototype.route=function(x){
            for(var i=0;i<2;++i)hits++;
            if(trip && x===1)throw this.next.key;
            return this.next;
        };
        function Node(next,x){ this.next=next;this.task=new Sink(next);this.key=x;this.x=x; }
        Node.prototype.skip=function(){return (this.x & mask)!=0 || this.x==limit;};
        Node.prototype.a=1;Node.prototype.b=1;Node.prototype.c=1;Node.prototype.d=1;
        Node.prototype.e=1;Node.prototype.f=1;Node.prototype.g=1;Node.prototype.h=1;
        Node.prototype.visit=function(){
            var arg;
            if(this.x==zzGate){arg=1;this.key=this.key+1;}
            else arg=null;
            return this.task.route(arg);
        };
        function List(head){this.head=head;this.item=null;this.last=null;}
        List.prototype.walk=function(){
            this.item=this.head;
            while(this.item!=null){
                if(this.item.skip())this.item=this.item.next;
                else {this.last=this.item.key;this.item=this.item.visit();}
            }
        };
        var head=null;
        for(var j=0;j<9;j++)head=new Node(head,j);
        var list=new List(head);
        for(var i=0;i<14;i++)list.walk();
        print(hits,list.last,head.key,head.next.next.key);
    "#;

#[cfg(test)]
#[test]
fn forwarded_walk_reloads_global_and_observes_child_mutation() {
    use super::tests::run_source;
    let src = FORWARDED;
    for change in [
        // Mutate the destination inside a call that produces an object cursor.
        // On a miss the post-call store must resume once, with its original fuel.
        "head.task.route=function(){list.extra=++hits;return this.next;};",
        "head.task.route=function(){Object.defineProperty(list,'item',{set(x){hits+=11},get(){return null}});return this.next;};",
        "head.task.route=function(){++hits;return 0.25;};",
        // Same receiver shapes and route closure. Throw through both frames
        // on the first visit or after advancing past a skipped link.
        "trip=true;zzGate=8;",
        "trip=true;zzGate=6;",
        "head.task.route=function(){zzGate=6;head.next.next.task=new Sink(null);return this.next;};",
        "zzGate=8; head.next.next.x=0.25;",
        "Object.defineProperty(head,'key',{get(){++hits;head.x=2.25;return 3;}});",
        "Object.defineProperty(Sink.prototype,'route',{get(){hits++;throw 11;}});",
        "head.next.next.task.route=function(){Sink.prototype.route=function(){hits+=9;return null;};return this.next;};",
    ] {
        let tail = format!(
            "{change} try{{list.walk();}}catch(e){{print(e);}}print(hits,list.last,head.key);"
        );
        for step in [2, 7, 23, u64::MAX] {
            let run = |jit| run_source(src, &tail, step, jit, true, "IBEX_JIT_NO_WALK_CALL");
            assert_eq!(run(true), run(false), "{change} {step}");
        }
    }
}

#[cfg(test)]
#[test]
fn dispatch_copies_before_lookup_and_reloads_after_each_call() {
    use super::tests::run_source;
    // The first and fourth keys fit the packed path. A numeric box and
    // an object in between require the ordinary assignment and barrier.
    let tail = r#"
head.task.route=function(x) {
    print(list.last,x);
    head.next.next.key=2.25;
    zzGate=6;
    return this.next;
};
head.next.next.task.route=function(x) {
    print(list.last,x);
    head.next.next.next.next.key={n:44};
    zzGate=2;
    return this.next;
};
head.next.next.next.next.task.route=function(x) {
    print(list.last.n,x);
    return this.next;
};
list.walk();
print(list.last,hits);
head.task.route=function(x){
    Object.defineProperty(Node.prototype,'visit',{get(){++hits;throw list.last;}});
    head.next.next.key=-17;
    return this.next;
};
try{list.walk()}catch(e){print(e,hits,list.last);}
"#;
    for step in [1, 2, 3, 4, 5, 6, 7, 23, u64::MAX] {
        let run = |jit| {
            run_source(
                FORWARDED,
                tail,
                step,
                jit,
                true,
                "IBEX_JIT_NO_WALK_DISPATCH",
            )
        };
        assert_eq!(run(true), run(false), "step {step}");
    }
}
