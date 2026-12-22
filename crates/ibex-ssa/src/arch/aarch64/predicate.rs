//! @ref LLP 0032.003#2.2 — keep the two global inputs while following
//! links. Only a successful advance consumes both ticks.
use super::*;
use crate::arch::predicate::{Predicate, Uses};

// @ref LLP 0032.003#2.2 — CCMP either compares the second operand or supplies
// the flags for the result already determined by the first comparison.
fn branch_if_false(a: &mut Arm64Asm<'_>, p: &Predicate, no: Label) {
    fn conditions(op: CmpOp) -> (ArmCond, ArmCond) {
        use ArmCond::*;
        match op {
            CmpOp::Lt => (Lt, Ge),
            CmpOp::Le => (Le, Gt),
            CmpOp::Gt => (Gt, Le),
            CmpOp::Ge => (Ge, Lt),
            CmpOp::Eq => (Eq, Ne),
            CmpOp::Neq => (Ne, Eq),
        }
    }

    let and = p.op == IntBinOp::BitAnd;
    let (left, not_left) = conditions(p.left.op);
    let (right, not_right) = conditions(p.right.op);
    // For AND a skipped test must be false, for OR it must be true.
    let flags = match if and { not_right } else { right } {
        ArmCond::Eq | ArmCond::Le => 0b0100, // Z
        ArmCond::Lt => 0b1000,               // N
        ArmCond::Gt | ArmCond::Ge | ArmCond::Ne => 0,
        _ => unreachable!(),
    };
    if p.left.masked {
        a.tst_w(2, 5);
    } else {
        a.cmp_w(2, 5);
    }
    let when = if and { left } else { not_left };
    if p.right.masked {
        a.and_w(7, 2, 6); // preserve the first comparison's flags
        a.ccmp_w(7, X_ZR, flags, when);
    } else {
        a.ccmp_w(2, 6, flags, when);
    }
    a.b_cond(not_right, no);
}

fn integer(a: &mut Arm64Asm<'_>, dst: u32, base: u32, off: u32, slow: Label) {
    a.ldr_w(dst, base, off);
    a.and_w_low_three(8, dst);
    a.cmp_w_imm(8, SV_TAG_SMI);
    a.b_cond(ArmCond::Ne, slow);
    a.asr_w_imm(dst, dst, 3);
}

impl Arm64Emitter<'_> {
    // @ref LLP 0032.003#2.2 — no effects until the edge, including the tick, is certain.
    pub(super) fn try_cursor(&mut self, bi: usize, next: usize, result: ValId) -> Option<()> {
        use crate::arch::predicate::{Cursor, cursor_after_call};
        let Cursor {
            base,
            cursor,
            owner,
            shape,
            min,
            slot,
            backedge,
        } = cursor_after_call(self.hir, self.lir, bi, next, result, None)?;

        #[cfg(test)]
        CURSOR_EMITTED.set(true);
        // Reload the roots after the call. A changed owner, an old
        // destination or a short grant must retry at the ordinary store.
        let miss = self.buf.new_label();
        self.load_gp(0, result);
        self.load_gp(X_SCR0, base);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cmp_pointer_tag(0, 1, VAL_PTAG_OBJECT);
        a.b_cond(ArmCond::Ne, miss);
        a.guard_shape(shape, min, None, false, miss);
        a.ldr_w(1, X_VM, VM_OFF_NURSERY_START as u32);
        a.sub_w(1, X_SCR0, 1);
        a.ldr_w(2, X_VM, VM_OFF_NURSERY_SIZE as u32);
        a.cmp_w(1, 2);
        a.b_cond(ArmCond::Cs, miss);
        a.ldr_w(1, X_SCR2, 0);
        a.mov_imm64(
            2,
            u64::from(
                C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_CELL_IS_PROTO,
            ),
        );
        a.and_w(1, 1, 2);
        a.cbnz_w(1, miss);
        a.ldr_w(1, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.subs_w_imm(1, 1, 1);
        a.b_cond(ArmCond::Ls, miss);
        // All guards passed. Publish the store, tick and both live values.
        a.str_w(0, X_SCR2, OBJ_OFF_SLOTS as u32 + 4 * u32::from(slot));
        a.str_w(1, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        self.store_gp(cursor, 0);
        self.store_gp(owner, X_SCR0);
        self.emit_edge_moves(backedge, &[base]);
        Arm64Asm::new(&mut self.buf).b(self.bb_labels[backedge]);
        self.buf.bind(miss);
        Some(())
    }

    pub(super) fn emit_predicate_walk(&mut self, bi: usize) -> Option<()> {
        let h = self.hir;
        let b = &h.blocks[bi];
        if b.insts.len() < 3
            || !b.params.is_empty()
            || !matches!(
                b.insts
                    .iter()
                    .map(|id| &h.insts[id.0 as usize])
                    .find(|i| !i.dead)?
                    .op,
                HirOp::LoadObjSlotI32 {
                    overflow: false,
                    ..
                }
            )
        {
            return None;
        }
        let (mut uses, edges) = h.value_use_counts();
        for state in &h.deopts {
            for &(_, v) in &state.reg_map {
                uses[v.0 as usize] += 1;
            }
        }
        let p = Uses {
            internal: &uses,
            edges: &edges,
        }
        .select(h, bi, self.lir)?;
        let w = p.walk.as_ref()?;
        let global = p.global.as_ref()?;
        if global.exact.is_some_and(|cap| cap < u32::from(global.cap)) {
            return None;
        }
        #[cfg(test)]
        EMITTED.set(true);
        // X0 and X1 hold the two checked objects. W5 and W6 are invariant
        // until we leave the loop. No calls, allocation or GC can intervene.
        let field = |s: u16| OBJ_OFF_SLOTS as u32 + 4 * u32::from(s);
        let slow = self.buf.new_label();
        let again = self.buf.new_label();
        let yes = self.bb_labels[w.yes];
        let no = self.bb_labels[w.no];
        self.load_gp(0, p.receiver);
        self.load_gp(1, w.owner);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.ldr_w(3, X_VM, VM_OFF_GLOBAL_OBJ as u32);
        a.add_x(3, X_CAGE, 3);
        a.ldrb_w(4, 3, 0);
        a.cmp_w_imm(4, CELL_OBJECT as u32);
        a.b_cond(ArmCond::Ne, slow);
        a.ldr_w(4, 3, 4);
        a.cmp_w_const(4, 8, global.shape);
        a.b_cond(ArmCond::Ne, slow);
        a.ldrh_w(4, 3, 2);
        if let Some(cap) = global.exact {
            a.cmp_w_const(4, 8, cap);
            a.b_cond(ArmCond::Ne, slow);
        } else {
            a.cmp_w_const(4, 8, u32::from(global.cap));
            a.b_cond(ArmCond::Cc, slow);
        }
        if let Some(max) = [&p.left, &p.right]
            .iter()
            .filter(|t| t.overflow)
            .map(|t| t.slot)
            .max()
        {
            a.ldr_w(7, 3, OBJ_OFF_OVERFLOW as u32);
            a.cbz_w(7, slow);
            a.add_x(7, X_CAGE, 7);
            a.ldr_w(4, 7, SVA_OFF_LEN as u32);
            a.cmp_w_const(4, 8, u32::from(max));
            a.b_cond(ArmCond::Ls, slow);
        }
        for (reg, t) in [(5, &p.left), (6, &p.right)] {
            if t.overflow {
                integer(
                    &mut a,
                    reg,
                    7,
                    SVA_OFF_DATA as u32 + 4 * u32::from(t.slot),
                    slow,
                );
            } else {
                integer(&mut a, reg, 3, field(t.slot), slow);
            }
        }
        // The incoming epoch and shape guards dominate this block. Only
        // the cursor changes, in an ordinary nursery object of a distinct
        // shape that cannot be the global object or a prototype.
        a.buf.bind(again);
        a.add_x_uxtw(3, X_CAGE, 0);
        integer(&mut a, 2, 3, field(p.slot), slow);
        a.ldr_w(4, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.subs_w_imm(4, 4, 1);
        a.b_cond(ArmCond::Ls, slow);
        a.str_w(4, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        branch_if_false(&mut a, &p, no);

        // A miss here still owes the original read, write and backedge.
        // Preserve the published budget until the cursor write succeeds.
        a.subs_w_imm(4, 4, 1);
        a.b_cond(ArmCond::Ls, yes);
        a.ldr_w(7, 3, field(w.source));
        a.cbz_w(7, yes);
        a.and_w_low_three(8, 7);
        a.cbnz_w(8, yes);
        a.add_x(3, X_CAGE, 7);
        a.ldrb_w(8, 3, 0);
        a.cmp_w_imm(8, CELL_OBJECT as u32);
        a.b_cond(ArmCond::Ne, yes);
        a.ldr_w(8, 3, 4);
        a.cmp_w_const(8, 2, w.shape);
        a.b_cond(ArmCond::Ne, yes);
        a.ldrh_w(8, 3, 2);
        a.cmp_w_const(8, 2, u32::from(w.cap));
        a.b_cond(ArmCond::Cc, yes);
        a.ldr_w(3, X_VM, VM_OFF_NURSERY_START as u32);
        a.sub_w(3, 1, 3);
        a.ldr_w(8, X_VM, VM_OFF_NURSERY_SIZE as u32);
        a.cmp_w(3, 8);
        a.b_cond(ArmCond::Cs, yes);
        a.add_x_uxtw(3, X_CAGE, 1);
        a.ldr_w(8, 3, 0);
        a.mov_imm64(
            2,
            u64::from(
                C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_CELL_IS_PROTO,
            ),
        );
        a.and_w(8, 8, 2);
        a.cbnz_w(8, yes);
        a.str_w(7, 3, field(w.dest));
        a.str_w(4, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.mov_w(0, 7);
        a.movk_x(0, (VAL_PTAG_OBJECT >> 48) as u16, 48);
        self.store_gp(w.cursor, 0);
        self.store_gp(p.receiver, 0);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.b(again);
        // Fall through into the complete original predicate. Restoring
        // both live locations above also restores its pre-call snapshot.
        a.buf.bind(slow);
        Some(())
    }
}

#[cfg(test)]
thread_local! {
    static CURSOR_EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn predicate_walk_replays_before_or_after_the_charge() {
    let source = r#"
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
        for(var i=0;i<60;i++)list.run();
        print(seen,list.last);
        CHANGE
        list.run();
        print(seen,list.last,list.item);
    "#;
    EMITTED.set(false);
    for condition in [
        "(this.x & mask)!=0 || this.x==limit",
        "(this.x & mask)==0 && this.x!=limit",
        "this.x < limit || this.x >= mask",
        "this.x <= limit && this.x > mask",
        "this.x > limit || this.x < mask",
        "this.x >= limit && this.x <= mask",
        "this.x == limit || (this.x & mask)!=0",
        "this.x != limit && (this.x & mask)==0",
    ] {
        for change in [
            "mask=3;limit=-1;head.next.x=0.25;",
            "mask=3;limit=-1;head.next={x:7,key:7,next:null,skip:Node.prototype.skip,visit:Node.prototype.visit};",
            "mask=-1;limit=0;Object.defineProperty(head.next,'next',{get(){print('once');return null}});",
            "mask=0;limit=3;Node.prototype.skip=function(){seen++;return true};",
        ] {
            let code = source
                .replace("CONDITION", condition)
                .replace("CHANGE", change);
            super::super::region_tests::compare_pauses(&code, None, 4, 17, true);
        }
    }
    if [
        "IBEX_JIT_NO_PREDICATE_JOIN",
        "IBEX_JIT_NO_EDGE_SLOTS",
        "IBEX_JIT_NO_PACKED_TESTS",
        "IBEX_JIT_NO_PACKED_WALK",
        "IBEX_JIT_NO_NUMERIC_FIELDS",
    ]
    .iter()
    .all(|v| std::env::var_os(v).is_none())
    {
        assert!(EMITTED.get());
    }
}

#[test]
fn post_call_cursor_rechecks_the_owner_before_publishing() {
    CURSOR_EMITTED.set(false);
    let source = r#"
        var mask=1, limit=4, calls=0, armed=false;
        function Node(next,x){this.next=next;this.x=x;this.key=x;}
        Node.prototype.skip=function(){return (this.x & mask)!=0 || this.x==limit;};
        Node.prototype.advance=function(){
            calls++;
            if(armed){armed=false;CHANGE}
            return this.next;
        };
        function Walk(head){this.head=head;this.item=null;this.last=null;}
        Walk.prototype.run=function(){
            this.item=this.head;
            while(this.item!=null){
                if(this.item.skip())this.item=this.item.next;
                else {this.last=this.item.key;this.item=this.item.advance();}
            }
        };
        var head=null;
        for(var j=-4;j<=10;j++)head=new Node(head,j);
        var list=new Walk(head);
        for(var i=0;i<60;i++)list.run();
        armed=true;
        list.run();
        print(calls,list.item,list.extra);
    "#;
    for change in [
        "list.extra=42;",
        "return undefined;",
        "return {skip:function(){return false},advance:function(){calls++;return null}};",
        "var saved=list.item; Object.defineProperty(list,'item',{get:function(){return saved},set:function(v){print('set');saved=v}});",
    ] {
        let code = source.replace("CHANGE", change);
        super::super::region_tests::compare_pauses(&code, None, 4, 17, true);
    }
    if std::env::var_os("IBEX_JIT_NO_CALL_CURSOR").is_none() {
        assert!(CURSOR_EMITTED.get());
    }
}
