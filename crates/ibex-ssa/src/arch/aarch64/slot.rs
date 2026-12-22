//! @ref LLP 0032.001#2.3 — use the existing non-collecting packer and write barrier.
use super::*;

pub(super) fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("IBEX_JIT_NO_ARM_SLOT").is_none())
}

impl Arm64Emitter<'_> {
    // @ref LLP 0032.001#2.3 — a cached store after an inlined predicate
    // can miss only at the caller's own write, after the charge.
    pub(super) fn can_cache_store(&self, deopt: u32) -> bool {
        #[cfg(target_os = "macos")]
        let predicate = !self.hir.type_frames.is_empty();
        #[cfg(not(target_os = "macos"))]
        let predicate = false;
        self.direct_stores
            || (predicate || self.result_branch || self.cold_calls && self.hir.factory_loop)
                && self.can_store_field(deopt)
    }

    // @ref LLP 0032.001#2.3 — a miss must never replay a charged inline body.
    pub(super) fn can_store_field(&self, deopt: u32) -> bool {
        self.direct_stores
            || (enabled()
                && self
                    .hir
                    .own_store_pcs
                    .contains(&self.hir.deopts[deopt as usize].bc_pc))
    }

    // W2 holds the checked cage offset. A miss leaves the slot untouched.
    fn put_slot(&mut self, offset: u32, val: ValId, miss: Label) {
        self.load_gp(4, val);
        self.put_loaded_slot(offset, miss);
    }

    fn put_loaded_slot(&mut self, offset: u32, miss: Label) {
        let mut a = Arm64Asm::new(&mut self.buf);
        // Only the helper needs the upper half of the receiver offset cleared.
        a.mov_w(2, 2);
        a.mov_x(0, X_VM);
        a.mov_x(1, X_CAGE);
        a.mov_imm64(3, u64::from(offset));
        self.emit_call_helper(JitHelperId::TryStoreSlot);
        Arm64Asm::new(&mut self.buf).cbz_w(0, miss);
    }

    // X2 retains the receiver for the cache probe. X_SCR2 and X_SCR1
    // hold the object address and its current inline capacity.
    fn writable_header(&mut self, obj: ValId, probe_cache: bool, miss: Label) {
        self.load_gp(2, obj);
        let mut a = Arm64Asm::new(&mut self.buf);
        if probe_cache {
            // Inline and overflow slots already have a dominating shape guard.
            a.cmp_pointer_tag(2, X_SCR2, VAL_PTAG_OBJECT);
            a.b_cond(ArmCond::Ne, miss);
        }
        a.add_x_uxtw(X_SCR2, X_CAGE, 2);
        a.ldr_w(X_SCR1, X_SCR2, 0);
        let mut mask = C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | 0xff;
        if probe_cache {
            mask |= ibex_heap::FLAG_NON_EXTENSIBLE;
        }
        a.mov_imm64(X_SCR3, u64::from(mask));
        a.and_w(X_SCR3, X_SCR1, X_SCR3);
        a.cmp_w_imm(X_SCR3, u32::from(CELL_OBJECT));
        a.b_cond(ArmCond::Ne, miss);
        a.lsr_w_imm(X_SCR1, X_SCR1, 16);
    }

    // W2 holds the receiver. Preserve the value and clobber only X5..X7.
    #[cold]
    fn check_reference(
        a: &mut Arm64Asm<'_>,
        value: u32,
        other: Label,
        unaligned: Label,
        slow: Label,
        combine_bounds: bool,
    ) {
        const { assert!(SV_TAG_OBJECT == 0) }
        a.cmp_pointer_tag(value, 5, VAL_PTAG_OBJECT);
        a.b_cond(ArmCond::Ne, other);
        a.and_w_low_three(5, value);
        a.cbnz_w(5, unaligned);
        // Use the same unsigned range test as check_write_barrier.
        // Only old-to-young edges need the remembered-set check.
        a.ldr_w(5, X_VM, VM_OFF_NURSERY_START as u32);
        a.ldr_w(6, X_VM, VM_OFF_NURSERY_SIZE as u32);
        a.sub_w(7, 2, 5);
        if combine_bounds {
            // @ref LLP 0032.002#2.3 — if the owner is young, set carry.
            // For an old owner, the child comparison supplies carry instead.
            a.sub_w(5, value, 5);
            a.cmp_w(7, 6);
            a.ccmp_w(5, 6, 2, ArmCond::Cs);
            a.b_cond(ArmCond::Cc, slow);
            return;
        }
        let write = a.buf.new_label();
        a.cmp_w(7, 6);
        a.b_cond(ArmCond::Cc, write);
        a.sub_w(7, value, 5);
        a.cmp_w(7, 6);
        a.b_cond(ArmCond::Cc, slow);
        a.buf.bind(write);
    }

    // @ref LLP 0032.002#2.3 — the selected own data slot must still fit.
    // Leave X2 and X3 intact for CompactPutById on every miss.
    fn store_pair(buf: &mut CodeBuf, pair: crate::hir::InlinePair, done: Label, inline_barrier: bool) {
        #[cfg(test)]
        PAIR_WRITE.set(true);
        let mut a = Arm64Asm::new(buf);
        let slow = a.buf.new_label();
        let other = a.buf.new_label();
        a.ldr_w(X_SCR3, X_SCR2, 4);
        if let Some(layout) = fields::Adjacent::select(&pair) {
            layout.difference(&mut a, 4, X_SCR3, slow);
            if layout.shift != 0 {
                a.lsr_w_imm(4, 4, layout.shift);
            }
            a.add_x_imm(4, 4, u32::from(layout.slot));
        } else {
            let hit = a.buf.new_label();
            let [(first, left), (second, right)] = pair;
            a.mov_imm64(4, u64::from(left));
            a.cmp_w_const(X_SCR3, X_TMP, first);
            a.b_cond(ArmCond::Eq, hit);
            a.mov_imm64(4, u64::from(right));
            a.cmp_w_const(X_SCR3, X_TMP, second);
            a.b_cond(ArmCond::Ne, slow);
            a.buf.bind(hit);
        }
        a.cmp_w(4, X_SCR1);
        a.b_cond(ArmCond::Cs, slow);
        a.add_x_imm(X_SCR2, X_SCR2, OBJ_OFF_SLOTS as u32);
        let barrier = if inline_barrier { a.buf.new_label() } else { slow };
        Self::check_reference(&mut a, 3, other, slow, barrier, inline_barrier);
        let write = a.buf.new_label();
        a.buf.bind(write);
        a.str_w_scaled(3, X_SCR2, 4);

        a.buf.set_section(Section::Far);
        a.buf.bind(other);
        a.mov_imm64(5, VAL_ETAG_NULL);
        a.cmp_x(3, 5);
        a.b_cond(ArmCond::Ne, slow);
        a.mov_imm64(5, u64::from(ibex_value::SmallValue::NULL.0));
        a.str_w_scaled(5, X_SCR2, 4);
        a.b(done);
        if inline_barrier {
            // @ref LLP 0032.002#2.3 — the remembered bit covers every field.
            // No safepoint separates this header read from the store.
            a.buf.bind(barrier);
            a.add_x_uxtw(7, X_CAGE, 2);
            a.ldr_w(7, 7, 0);
            a.mov_imm64(5, u64::from(ibex_heap::FLAG_REMEMBERED));
            a.tst_w(7, 5);
            a.b_cond(ArmCond::Ne, write);
        }
        a.buf.bind(slow);
    }

    // @ref LLP 0032.002#2.3 — the live cache owns layout and transition checks.
    pub(super) fn cached_store(&mut self, obj: ValId, atom: u16, ic: u8, val: ValId, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        if u16::from(ic) >= self.hir.num_ics {
            Arm64Asm::new(&mut self.buf).b(miss);
            return;
        }
        self.writable_header(obj, true, miss);
        self.load_gp(3, val);
        let done = self.inline_pair(ic).map(|pair| {
            let done = self.buf.new_label();
            let inline_barrier = cfg!(target_os = "macos")
                && std::env::var_os("IBEX_JIT_NO_ARM_PAIR_BARRIER").is_none();
            Self::store_pair(&mut self.buf, pair, done, inline_barrier);
            done
        });
        self.load_pic(5, ic);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_x(0, X_VM);
        a.mov_x(1, X_CAGE);
        a.mov_imm64(4, u64::from(atom));
        #[cfg(all(test, target_os = "macos"))]
        if self.result_branch {
            RESULT_WRITE.set(true);
        }
        self.emit_call_helper(JitHelperId::CompactPutById);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cbz_w(0, miss);
        if let Some(done) = done {
            a.b(done);
            a.buf.set_section(Section::Hot);
            a.buf.bind(done);
        }
        #[cfg(test)]
        RECORD_STORES.set(RECORD_STORES.get() | 1);
    }

    // @ref LLP 0032.001#2.3 — the overflow array owns the write barrier.
    pub(super) fn store_overflow(&mut self, obj: ValId, slot: u16, val: ValId, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        let HirOp::GuardObjShape { shape_id, .. } = self.hir.inst(obj).op else {
            Arm64Asm::new(&mut self.buf).b(miss);
            return;
        };
        let Some(&cap) = self.hir.overflow_caps.get(&shape_id) else {
            Arm64Asm::new(&mut self.buf).b(miss);
            return;
        };
        self.writable_header(obj, false, miss);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cmp_w_const(X_SCR1, X_SCR3, cap);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(X_SCR1, X_SCR2, 4);
        a.cmp_w_const(X_SCR1, X_SCR3, shape_id);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(2, X_SCR2, OBJ_OFF_OVERFLOW as u32);
        a.cbz_w(2, miss);
        a.add_x(X_SCR0, X_CAGE, 2);
        a.ldr_w(X_SCR1, X_SCR0, SVA_OFF_LEN as u32);
        a.cmp_w_const(X_SCR1, X_SCR3, u32::from(slot));
        a.b_cond(ArmCond::Ls, miss);
        self.put_slot(SVA_OFF_DATA as u32 + 4 * u32::from(slot), val, miss);
        #[cfg(test)]
        RECORD_STORES.set(RECORD_STORES.get() | 2);
    }

    // @ref LLP 0032.001#2.1 — the shape snapshot precedes the numeric conversion.
    pub(super) fn integer_field(
        &mut self,
        dst: ValId,
        obj: ValId,
        slot: u16,
        overflow: bool,
        deopt: u32,
    ) {
        let miss = self.alloc_deopt_stub(deopt);
        self.load_field_bits(obj, slot, overflow.then_some(miss));
        let mut a = Arm64Asm::new(&mut self.buf);
        a.and_w_low_three(X_SCR1, X_SCR0);
        a.cmp_w_imm(X_SCR1, SV_TAG_SMI);
        a.b_cond(ArmCond::Ne, miss);
        a.asr_w_imm(X_SCR0, X_SCR0, 3);
        self.store_gp(dst, X_SCR0);
    }

    // @ref LLP 0032.001#2.3 — the template helper cannot collect.
    // A nursery or materialization miss says nothing about the loop guards.
    #[cfg(target_os = "macos")]
    pub(super) fn allocate_template(&mut self, dst: ValId, tid: u16, deopt: u32) {
        let miss = self.exit_stub(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_x(0, X_VM);
        a.mov_x(1, X_CAGE);
        a.mov_imm64(2, u64::from(tid));
        a.add_x_imm(3, X_SP, 0);
        self.emit_call_helper(JitHelperId::TryObjectTemplate);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cbz_w(0, miss);
        a.ldr_x(X_SCR0, X_SP, 0);
        self.store_gp(dst, X_SCR0);
        #[cfg(test)]
        TEMPLATE.set(true);
    }

    // @ref LLP 0032.001#2.3 — mirror pack_sv_noalloc. FJCVTZS sets Z
    // only for an exact i32, excluding -0 and all NaN-boxed tags.
    pub(super) fn store_number(a: &mut Arm64Asm<'_>, offset: u32, slow: Label) {
        a.fmov_d_x(D_SCR0, 4);
        a.fjcvtzs_w_d(5, D_SCR0);
        a.b_cond(ArmCond::Ne, slow);
        // The signed payload must survive losing three high bits.
        a.lsl_w_imm(6, 5, 3);
        a.asr_w_imm(7, 6, 3);
        a.cmp_w(5, 7);
        a.b_cond(ArmCond::Ne, slow);
        a.add_x_imm(6, 6, SV_TAG_SMI);
        a.str_w(6, X_SCR2, offset);
    }

    // @ref LLP 0032.001#2.3 — the guard leaves the live object address in X_SCR2.
    fn inline_value(&mut self, offset: u32, val: ValId, miss: Label) -> bool {
        let boxed = matches!(self.hir.inst(val).op, HirOp::BoxF64(_));
        if !cfg!(target_os = "macos")
            || (boxed && !self.use_jscvt)
            || std::env::var_os("IBEX_JIT_NO_SLOT_REF").is_some()
        {
            return false;
        }
        if let HirOp::ConstTagged(bits) = self.hir.inst(val).op {
            use ibex_value::SmallValue;
            let immediate = match bits {
                VAL_ETAG_NULL => SmallValue::NULL,
                VAL_ETAG_UNDEFINED => SmallValue::UNDEFINED,
                VAL_ETAG_FALSE => SmallValue::FALSE,
                VAL_ETAG_TRUE => SmallValue::TRUE,
                _ => return false,
            };
            let mut a = Arm64Asm::new(&mut self.buf);
            a.mov_imm64(5, u64::from(immediate.0));
            a.str_w(5, X_SCR2, offset);
            return true;
        }
        // W2 still holds the container offset. Keep X4 intact for
        // the general packer if the tag or generation check fails.
        self.load_gp(4, val);
        let mut a = Arm64Asm::new(&mut self.buf);
        let slow = a.buf.new_label();
        let done = a.buf.new_label();
        if boxed {
            #[cfg(all(test, target_os = "macos"))]
            NUMBER_WRITE.set(true);
            Self::store_number(&mut a, offset, slow);
        } else {
            #[cfg(all(test, target_os = "macos"))]
            REFERENCE_WRITE.set(true);
            let other = if self.use_jscvt {
                a.buf.new_label()
            } else {
                slow
            };
            Self::check_reference(&mut a, 4, other, miss, slow, false);
            a.str_w(4, X_SCR2, offset);
            if self.use_jscvt {
                a.buf.set_section(Section::Far);
                a.buf.bind(other);
                // @ref LLP 0032.001#2.3 — null is a frequent end of a link.
                // Compare the entire tag before trying a numeric conversion.
                let numeric = a.buf.new_label();
                a.mov_imm64(5, VAL_ETAG_NULL);
                a.cmp_x(4, 5);
                a.b_cond(ArmCond::Ne, numeric);
                a.mov_imm64(5, u64::from(ibex_value::SmallValue::NULL.0));
                a.str_w(5, X_SCR2, offset);
                a.b(done);
                a.buf.bind(numeric);
                Self::store_number(&mut a, offset, slow);
                a.b(done);
                a.buf.set_section(Section::Hot);
            }
        }
        a.buf.bind(done);
        a.buf.set_section(Section::Far);
        a.buf.bind(slow);
        self.put_loaded_slot(offset, miss);
        Arm64Asm::new(&mut self.buf).b(done);
        self.buf.set_section(Section::Hot);
        true
    }

    // @ref LLP 0032.001#2.3 — the guard must still describe the live object.
    // Limit compile time on long blocks. Older guards use the full header check.
    fn recent_shape_guard(&self, obj: ValId, prefix: &[InstId]) -> bool {
        prefix
            .iter()
            .rev()
            .take(16)
            .map(|id| &self.hir.insts[id.0 as usize])
            .filter(|inst| !inst.dead)
            .take_while(|inst| inst.op.effect().is_pure_for_gvn())
            .any(|inst| inst.val == obj)
    }

    pub(super) fn store_field(
        &mut self,
        obj: ValId,
        slot: u16,
        val: ValId,
        deopt: u32,
        integer: bool,
        prefix: &[InstId],
    ) {
        let miss = self.alloc_deopt_stub(deopt);
        let shape = match self.hir.inst(obj).op {
            HirOp::GuardObjShape {
                shape_id,
                min_inline_cap,
                ..
            } if slot < min_inline_cap => Some(shape_id),
            // @ref LLP 0032.001#2.3 — PutOwnBySlot names the physical slot.
            // Recheck the live flags and capacity even for a literal.
            #[cfg(target_os = "macos")]
            HirOp::AllocObjBuf { .. } if self.direct_stores && !integer => None,
            _ => {
                Arm64Asm::new(&mut self.buf).b(miss);
                return;
            }
        };
        if shape.is_some() && self.recent_shape_guard(obj, prefix) {
            // Only an adjacent guard leaves the address live. X2 must also
            // contain the receiver for the barrier and the helper path.
            let adjacent = self.checked_address(obj).is_some();
            self.load_gp(2, obj);
            let mut a = Arm64Asm::new(&mut self.buf);
            if !adjacent {
                a.add_x_uxtw(X_SCR2, X_CAGE, 2);
            }
            a.ldr_w(X_SCR1, X_SCR2, 0);
            a.tst_write_flags(X_SCR1);
            a.b_cond(ArmCond::Ne, miss);
            #[cfg(all(test, target_os = "macos"))]
            REUSED_GUARD.set(true);
        } else {
            self.writable_header(obj, shape.is_none(), miss);
            let mut a = Arm64Asm::new(&mut self.buf);
            a.cmp_w_const(X_SCR1, X_SCR3, u32::from(slot));
            a.b_cond(ArmCond::Ls, miss);
            if let Some(shape_id) = shape {
                a.ldr_w(X_SCR1, X_SCR2, 4);
                a.cmp_w_const(X_SCR1, X_SCR3, shape_id);
                a.b_cond(ArmCond::Ne, miss);
            }
        }
        let offset = OBJ_OFF_SLOTS as u32 + 4 * u32::from(slot);
        if integer {
            // @ref LLP 0032.001#2.1 — bitwise operations on two small integers
            // preserve their sign extension. The immediate needs no write barrier.
            self.load_gp(X_SCR1, val);
            let mut a = Arm64Asm::new(&mut self.buf);
            a.lsl_w_imm(X_SCR1, X_SCR1, 3);
            a.add_x_imm(X_SCR1, X_SCR1, SV_TAG_SMI);
            a.str_w(X_SCR1, X_SCR2, offset);
        } else if !self.inline_value(offset, val, miss) {
            self.put_slot(offset, val, miss);
        }
        #[cfg(test)]
        if self.direct_stores {
            EMITTED.set(EMITTED.get() | 1);
        } else {
            INLINE_CALLER.set(Some(self.hir.fn_id));
        }
    }

    pub(super) fn store_cell(&mut self, cell: ValId, val: ValId, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        self.load_gp(2, cell);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_imm64(X_SCR1, VAL_PTAG_MASK);
        a.and_x(X_SCR2, 2, X_SCR1);
        a.mov_imm64(X_SCR1, VAL_PTAG_CELL);
        a.cmp_x(X_SCR2, X_SCR1);
        a.b_cond(ArmCond::Ne, miss);
        a.mov_w(2, 2);
        a.add_x(X_SCR2, X_CAGE, 2);
        a.ldrb_w(X_SCR1, X_SCR2, 0);
        a.cmp_w_imm(X_SCR1, u32::from(CELL_UPVAL_CELL));
        a.b_cond(ArmCond::Ne, miss);
        self.put_slot(UPVAL_OFF_VALUE as u32, val, miss);
        #[cfg(test)]
        EMITTED.set(EMITTED.get() | 2);
    }
}

#[cfg(test)]
thread_local! {
    #[cfg(target_os = "macos")]
    pub(super) static TEMPLATE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PAIR_WRITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static RECORD_STORES: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    pub(super) static EMITTED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    pub(super) static INLINE_CALLER: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

#[cfg(all(test, target_os = "macos"))]
thread_local! {
    static REFERENCE_WRITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static REUSED_GUARD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static NUMBER_WRITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static RESULT_WRITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn nested_construction_keeps_live_initializers_and_fuel_pauses() {
    use super::{call::CONSTRUCT_ARITIES, packed::tests::run};
    let src = r#"
      function Point(){ this.init.apply(this,arguments); }
      Point.prototype.init=function(x,y,z){ this.x=x; this.y=y||0; this.z=z; };
      var Types={Point:Point};
      function Row(){ this.init.apply(this,arguments); }
      Row.prototype.init=function(){ this.point=new Types.Point(0,0,0); };
      function score(x){ return x*2; }
      function make(x,f) {
        var row=new Row();
        var n=f(x);
        if(n<=0) return row;
        var y=(n+1)*(x+2)-3;
        row.key=x;
        row.value=y;
        return row;
      }
      var first=make(3,score);
      first.point.x=9;
      for(var i=0;i<80;i++) {
        var next=make(i%5,score);
        if(!Object.is(next.point.x,0) || next.point===first.point) throw i;
      }
      print(first.point.x, next.value, next.point instanceof Point);
      var original=Point.prototype.init;
      original.apply=function(obj,args){ obj.x=41; };
      print(make(2,score).point.x);
      delete original.apply;
      Point.prototype.init=function(x,y,z){ this.x=17; };
      print(make(1,score).point.x);
      Point.prototype.init.apply=function(obj,args){ obj.x=23; };
      print(make(2,score).point.x);
      Types.Point=function(){ this.x=42; };
      print(make(3,score).point.x);
      Object.defineProperty(Types,"Point",{get:function(){throw "changed";}});
      try{ make(4,score); }catch(e){ print(e); }
      Row.prototype.init=function(){ this.point=null; };
      print(make(5,score).point);
    "#;
    use super::call::composition::NESTED;
    NESTED.set(false);
    CONSTRUCT_ARITIES.set(0);
    for step in [1, 4, 5, 7, 19, 53, u64::MAX] {
        let expected = run(src, step, false);
        assert!(expected.0.contains("9 51 true") && expected.0.contains("changed"));
        assert!(expected.0.contains("41"));
        assert_eq!(run(src, step, true), expected, "step {step}");
    }
    if std::env::var_os("IBEX_JIT_NO_ARM_CALL").is_none() {
        assert_ne!(CONSTRUCT_ARITIES.get() & 1, 0);
    }
    if ["IBEX_JIT_NO_ARM_CALL", "IBEX_JIT_NO_COMPOSITE", "IBEX_JIT_NO_ARM_NESTED",
        "IBEX_JIT_NO_INIT_NESTED", "IBEX_JIT_NO_INIT_FORWARD", "IBEX_GC_STRESS"]
        .iter().all(|key| std::env::var_os(key).is_none())
    {
        assert!(NESTED.get());
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn early_return_keeps_the_constructed_result_and_writes_once() {
    use super::packed::tests::run;
    let src = r#"
      var builds=0, calls=0, writes=0;
      function Row(){ ++builds; }
      function score(x){ ++calls; return x*2; }
      function make(x,f) {
        var row=new Row();
        var n=f(x);
        if(n<=0) return row;
        var y=(n+1)*(x+2)-3;
        row.key=x;
        row.value=y;
        return row;
      }
      function check(f,x){
        try {
          var r=make(x,f);
          print(r instanceof Row,r.key,r.value,builds,calls,writes);
        } catch(e){ print(e,builds,calls,writes); }
      }
      for(var i=0;i<60;i++) check(score,i%5);
      check(function(x){ ++calls; throw x; },7);
      check(function(x){ ++calls; return "0"; },8);
      Object.defineProperty(Row.prototype,"value",{set:function(v){ ++writes; throw v; }});
      check(score,9);
      check(score,0);
      Row=function(){ ++builds; return {set key(v){ ++writes; }}; };
      check(score,10);
      check(score,0);
    "#;
    for step in [1, 7, 19, 53, u64::MAX] {
        RESULT_WRITE.set(false);
        assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
    }
    if enabled() && std::env::var_os("IBEX_JIT_NO_ARM_RESULT").is_none() {
        assert!(RESULT_WRITE.get());
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn numeric_result_keeps_effects_across_a_cold_global_and_replaced_constructor() {
    use super::packed::tests::run;
    let src = r#"
      var builds=0,hits=0,sets=0;
      function Row(){ builds++; }
      function value(x){ hits++; return x*2; }
      function make(x,f) {
        var r=new Row();
        r.input=x;
        var a=f(x);
        var b=(a*a + x*x) - x*2;
        if(b>1000) r.out=Math.sqrt(b);
        else r.out=b;
        return r;
      }
      for(var i=0;i<55;i++){
        var row=make(i%9,value);
        print(row.input,row.out,builds,hits);
      }
      for(var j=0;j<20;j++) print(make(90+j,value).out,builds,hits);
      var saved=Math.sqrt;
      Math.sqrt=function(x){ ++sets; return this===Math ? x+1 : -1; };
      print(make(90,value).out,builds,hits,sets);
      Object.defineProperty(Math,"sqrt",{configurable:true,get:function(){ throw ++sets; }});
      try{ make(91,value); }catch(e){ print(e,builds,hits,sets); }
      Object.defineProperty(Math,"sqrt",{configurable:true,writable:true,value:saved});
      print(make(92,value).out,builds,hits,sets);
      sets=0;
      Row=function(){
        ++builds;
        return {set input(v){if(++sets===3)throw v;}};
      };
      for(var n=1;n<6;n++){
        try{print(make(n,value).out,builds,hits,sets);}
        catch(e){print(e,builds,hits,sets);}
      }
    "#;
    for step in [1, 7, 19, 53, u64::MAX] {
        RESULT_WRITE.set(false);
        assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
    }
    if enabled() && std::env::var_os("IBEX_JIT_NO_ARM_RESULT").is_none() {
        assert!(RESULT_WRITE.get());
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn paired_store_checks_the_live_remembered_bit_before_writing() {
    let mut jit = crate::driver_jit::JitEngine::new(crate::CompileConfig::default());
    let mut buf = CodeBuf::new();
    let mut a = Arm64Asm::new(&mut buf);
    let done = a.buf.new_label();
    let exit = a.buf.new_label();
    let saved = exit::SavedPairs::new(&[], 0);
    saved.enter(&mut a, 0);
    a.mov_x(X_VM, 0);
    a.mov_x(X_CAGE, 1);
    a.add_x_uxtw(X_SCR2, X_CAGE, 2);
    a.mov_imm64(X_SCR1, 2);
    Arm64Emitter::store_pair(&mut buf, [(17, 0), (5001, 1)], done, true);
    let mut a = Arm64Asm::new(&mut buf);
    a.mov_x(0, X_ZR);
    a.b(exit);
    a.buf.set_section(Section::Hot);
    a.buf.bind(done);
    a.mov_imm64(0, 1);
    a.buf.bind(exit);
    saved.leave(&mut a, 0);
    a.ret();
    let code = jit.publish_code(&buf.finish().unwrap().0).unwrap();
    // SAFETY: the stub preserves pinned registers. The only memory operands are the
    // nursery bounds, the receiver header and two slots in the synthetic cage.
    let probe: unsafe extern "C" fn(*const u32, *mut u32, u64, u64) -> u64 =
        unsafe { core::mem::transmute(code) };
    let mut state = [0u32; VM_OFF_NURSERY_SIZE / 4 + 1];
    state[VM_OFF_NURSERY_START / 4] = 64;
    state[VM_OFF_NURSERY_SIZE / 4] = 16;
    let mut cage = [0u32; 32];
    let receiver = VAL_PTAG_OBJECT | 8;
    let first = 2 + OBJ_OFF_SLOTS / 4;
    for (shape, slot) in [(17, 0), (5001, 1)] {
        cage[3] = shape;
        for flags in [0, ibex_heap::FLAG_REMEMBERED, 0] {
            cage[2] = u32::from(CELL_OBJECT) | (2 << 16) | flags;
            for child in [56, 64, 72, 80, 65] {
                cage[first..first + 2].fill(u32::MAX);
                let value = VAL_PTAG_OBJECT | child;
                let hit = unsafe { probe(state.as_ptr(), cage.as_mut_ptr(), receiver, value) };
                let store = child & 7 == 0 && (flags != 0 || !(64..80).contains(&child));
                assert_eq!(hit, u64::from(store));
                assert_eq!(cage[first + slot], if store { child as u32 } else { u32::MAX });
                assert_eq!(cage[first + 1 - slot], u32::MAX);
            }
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn reference_barrier_only_defers_old_to_young_edges() {
    for combine_bounds in [false, true] {
        check_generation_bounds(combine_bounds);
    }
}

#[cfg(all(test, target_os = "macos"))]
fn check_generation_bounds(combine_bounds: bool) {
    let mut jit = crate::driver_jit::JitEngine::new(crate::CompileConfig::default());
    let mut buf = CodeBuf::new();
    let mut a = Arm64Asm::new(&mut buf);
    let slow = a.buf.new_label();
    let done = a.buf.new_label();
    let saved = exit::SavedPairs::new(&[], 0);
    saved.enter(&mut a, 0);
    a.mov_x(X_VM, 0);
    Arm64Emitter::check_reference(&mut a, 3, slow, slow, slow, combine_bounds);
    a.mov_x(0, 3);
    a.b(done);
    a.buf.bind(slow);
    a.mov_x(0, X_ZR);
    a.buf.bind(done);
    saved.leave(&mut a, 0);
    a.ret();
    let code = jit.publish_code(&buf.finish().unwrap().0).unwrap();
    // SAFETY: this AAPCS64 stub preserves pinned registers and reads only
    // two words in state. Neither synthetic object offset is dereferenced.
    let probe: unsafe extern "C" fn(*const u32, u64, u64, u64) -> u64 =
        unsafe { core::mem::transmute(code) };
    let mut state = [0u32; VM_OFF_NURSERY_SIZE / 4 + 1];
    let start = 0x8000_0000u32;
    state[VM_OFF_NURSERY_START / 4] = start;
    let offsets = [start - 8, start, start + 8, start + 16, 0xffff_fff8];
    for size in [0, 16] {
        state[VM_OFF_NURSERY_SIZE / 4] = size;
        let young = start..start + size;
        for owner in offsets {
            for child in offsets {
                let receiver = VAL_PTAG_OBJECT | u64::from(owner);
                let value = VAL_PTAG_OBJECT | u64::from(child);
                let defer = !young.contains(&owner) && young.contains(&child);
                let result = unsafe { probe(state.as_ptr(), 0, receiver, value) };
                assert_eq!(
                    result,
                    if defer { 0 } else { value },
                    "{size} {owner} {child}"
                );
            }
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn guarded_field_stores_preserve_references_and_recheck_the_receiver() {
    use super::packed::tests::run;
    let src = r#"
      function update(row, value, k) {
        for (var i = 0; i < 3; i++) {
          row.next = value;
          row.last = null;
          k = (k * 3 + 1) | 0;
        }
        return k;
      }
      var row = {next:null, last:true}, key = 0, hits = 0;
      for (var i = 0; i < 96; i++) {
        var item = {id:i};
        key = update(row, item, key);
        print(row.next === item, row.next.id, row.last, key);
      }
      var values = [row, null, 0, null, void 0, false, row, true, -0, 0.25, 268435455, 268435456,
                    -268435456, -268435457, NaN, Infinity, "leaf", 21n, Symbol()];
      for (var j = 0; j < values.length; j++) {
        update(row, values[j], j);
        print(Object.is(row.next, values[j]), row.last);
      }
      var frozen = Object.freeze({next:row, last:true});
      try { update(frozen, null, key); } catch (e) { print(e.name); }
      print(frozen.next === row, frozen.last);
      Object.defineProperty(row, "next", {set:function(x){ if (++hits === 2) throw x; }});
      try { update(row, null, key); } catch (e) { print(e, hits); }
    "#;
    for step in [1, 7, 19, 53, u64::MAX] {
        REFERENCE_WRITE.set(false);
        REUSED_GUARD.set(false);
        assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
    }
    if enabled() && std::env::var_os("IBEX_JIT_NO_SLOT_REF").is_none() {
        assert!(REFERENCE_WRITE.get());
        assert!(REUSED_GUARD.get());
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn numeric_field_stores_preserve_signed_zero_and_smi_boundaries() {
    use super::packed::tests::run;
    let src = r#"
      function put(row, x) {
        for (var k = 0; k < 3; k++) row.value = x * 2;
        return row.value;
      }
      var row = {value:0};
      for (var i = 0; i < 96; i++) print(put(row, i - 48));
      var edge = [-134217728.5, -134217728, -0, 0, 0.125, 134217727.5,
                  134217728, 2147483648, NaN, Infinity, -Infinity];
      for (var j = 0; j < edge.length; j++) {
        var x = edge[j];
        print(Object.is(put(row, x), x * 2), Object.is(row.value, x * 2));
      }
    "#;
    for step in [1, 7, 19, 53, u64::MAX] {
        NUMBER_WRITE.set(false);
        assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
    }
    if enabled()
        && ibex_vm::simd::has_hw_jscvt()
        && std::env::var_os("IBEX_JIT_NO_SLOT_REF").is_none()
    {
        assert!(NUMBER_WRITE.get());
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn mixed_inline_pairs_preserve_links_and_replay_only_missed_operations() {
    use super::packed::tests::run;
    let src = r#"
      function exchange(row, link) {
        var old = row.link;
        var k = row.id;
        for (var n = 0; n < 3; n++) k = (k * 3 + 1) | 0;
        if (k === 0) return old;
        row.link = link;
        return old;
      }
      var a = {link:null, id:1}, b = {id:2, link:null}, calls = 0;
      for (var i = 0; i < 48; i++) {
        var row = i % 3 === 0 ? {id:3} : i % 3 === 1 ? a : b;
        var before = row.link, value = i % 5 === 0 ? null : {key:i};
        print(exchange(row, value) === before, row.link === value, row.id);
      }
      var values = [null, a, false, void 0, 0.125, -0, "x", 123n, Symbol()];
      for (var j = 0; j < values.length; j++) {
        var saved = a.link;
        print(Object.is(exchange(a, values[j]), saved), Object.is(a.link, values[j]));
      }
      Object.defineProperty(b, "link", {
        get:function(){ return ++calls; },
        set:function(v){ if (++calls === 4) throw v; }
      });
      print(exchange(b, a), calls);
      try { exchange(b, null); } catch (e) { print(e, calls); }
    "#;
    for step in [1, 7, 19, 53, u64::MAX] {
        PAIR_WRITE.set(false);
        fields::EMITTED.set(0);
        assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
    }
    if enabled() && fields::enabled() && std::env::var_os("IBEX_JIT_NO_INLINE_PAIR").is_none() {
        assert!(PAIR_WRITE.get());
        assert_ne!(fields::EMITTED.get() & 32, 0);
    }
}

#[cfg(target_os = "macos")]
impl Arm64Emitter<'_> {
    // @ref LLP 0032.003#2.2 — no expanded register is needed on success.
    // Count each live exit, even when two instructions share a snapshot.
    fn private_transfer(&mut self, value: ValId, deopt: u32) -> bool {
        let h = self.hir;
        let uses = self.copy_uses.get_or_insert_with(|| {
            let (mut uses, edges) = h.value_use_counts();
            for (count, n) in uses.iter_mut().zip(edges) {
                *count += n;
            }
            let mut add_exit = |id: u32| {
                for &(_, v) in &h.deopts[id as usize].reg_map {
                    uses[v.0 as usize] += 1;
                }
            };
            for i in h.insts.iter().filter(|i| !i.dead) {
                if let Some(id) = crate::rules::inst_deopt_id(&i.op) {
                    add_exit(id);
                }
            }
            for b in &h.blocks {
                if let Terminator::Deopt { deopt } = b.term {
                    add_exit(deopt);
                }
            }
            uses
        });
        let saved = h.deopts[deopt as usize]
            .reg_map
            .iter()
            .filter(|&&(_, v)| v == value)
            .count();
        uses[value.0 as usize] == 1 + saved as u32
    }

    pub(super) fn try_copy_field(
        &mut self,
        load: &HirInst,
        rest: &[InstId],
    ) -> Option<(InstId, Label)> {
        let HirOp::LoadObjSlot {
            obj: src,
            slot: from,
        } = load.op
        else {
            return None;
        };
        let next = rest
            .iter()
            .map(|id| &self.hir.insts[id.0 as usize])
            .find(|i| !i.dead)?;
        let HirOp::StoreObjSlot {
            obj,
            slot,
            val,
            deopt,
        } = next.op
        else {
            return None;
        };
        if val != load.val
            || !self.can_store_field(deopt)
            || std::env::var_os("IBEX_JIT_NO_COMPRESSED_COPY").is_some()
            || !self.private_transfer(val, deopt)
        {
            return None;
        }
        let HirOp::GuardObjShape {
            shape_id,
            min_inline_cap,
            ..
        } = self.hir.inst(obj).op
        else {
            return None;
        };
        let offset = OBJ_OFF_SLOTS as u32 + 4 * u32::from(slot);
        if slot >= min_inline_cap || offset >= 4096 * 4 {
            return None;
        }

        // @ref LLP 0032.003#2.2 — a mutable number box belongs to one slot.
        // Fall through into the ordinary load and store before any effect.
        let fallback = self.buf.new_label();
        let done = self.buf.new_label();
        self.load_field_bits(src, from, None);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_w(4, X_SCR0);
        a.and_w_low_three(5, 4);
        a.cmp_w_imm(5, SV_TAG_BOXED_DOUBLE);
        a.b_cond(ArmCond::Eq, fallback);
        a.cmp_w_imm(4, SV_EMPTY_BITS);
        a.b_cond(ArmCond::Eq, fallback);

        self.load_gp(X_SCR0, obj);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.guard_shape(shape_id, min_inline_cap, None, false, fallback);
        a.ldr_w(5, X_SCR2, 0);
        let flags = C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_CELL_IS_PROTO;
        a.mov_imm64(6, u64::from(flags));
        a.and_w(5, 5, 6);
        a.cbnz_w(5, fallback);
        // An old destination may need a write barrier.
        a.ldr_w(5, X_VM, VM_OFF_NURSERY_START as u32);
        a.sub_w(5, X_SCR0, 5);
        a.ldr_w(6, X_VM, VM_OFF_NURSERY_SIZE as u32);
        a.cmp_w(5, 6);
        a.b_cond(ArmCond::Cs, fallback);
        a.str_w(4, X_SCR2, offset);
        a.b(done);
        a.buf.bind(fallback);
        #[cfg(test)]
        COPY_FIELD.set(true);
        Some((next.id, done))
    }
}

#[cfg(all(test, target_os = "macos"))]
thread_local! {
    static COPY_FIELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn copied_fields_keep_private_numbers_and_resume_before_setters() {
    use super::packed::tests::run;
    let src = r#"
        function transfer(dst, src) {
            var n = 0;
            while (src) {
                n += dst.tick;
                dst.link = src.link;
                src = src.next;
            }
            return n;
        }
        var tags = [true, void 0, "s", 73n, null, {}, Symbol(), -0, 3.25, NaN, 7];
        var src = {link:0, next:null}, dst = {tick:5, link:0}, hits = 0;
        for(var i=0; i<96; i++) {
            var v = tags[i%tags.length];
            src.link = v;
            var n = transfer(dst, {link:i, next:src});
            src.link = 4.25;
            print(n, Object.is(dst.link, v));
        }
        var alias = {tick:2, link:src, next:null};
        transfer(alias, alias);
        print(alias.link === src);
        var frozen = Object.freeze({tick:2, link:0});
        try { transfer(frozen, src); } catch(e) { print(e.name); }
        print(frozen.link);
        Object.defineProperty(dst, "link", {set:function(v){ hits++; throw v; }});
        try { transfer(dst, src); } catch(e) { print(hits, e); }
    "#;
    COPY_FIELD.set(false);
    for step in [1, 7, 19, 37, 251, u64::MAX] {
        assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
    }
    if enabled() && std::env::var_os("IBEX_JIT_NO_COMPRESSED_COPY").is_none() {
        assert!(COPY_FIELD.get());
    }
}

#[cfg(target_os = "macos")]
impl Arm64Emitter<'_> {
    // @ref LLP 0032.001#2.3 — the object guard proves the exact inline
    // capacity. Check the current backing store and integer at each use.
    pub(super) fn try_counter(&mut self, ids: &[InstId]) -> Option<(InstId, Label)> {
        use crate::arch::packed::{self, PackedOp, PackedPlace};
        let h = self.hir;
        let (uses, terms) = self.counter_uses.get_or_insert_with(|| {
            let (mut uses, terms) = h.value_use_counts();
            packed::add_snapshots(h, &mut uses);
            (uses, terms)
        });
        let (n, PackedPlace::Overflow(obj, slot), PackedOp::Add(delta, constant)) =
            packed::window(h, self.lir, uses, terms, ids)?
        else {
            return None;
        };
        let end = ids[n - 1];
        let HirOp::StoreObjOverflowSlot { deopt, .. } = h.insts[end.0 as usize].op else {
            return None;
        };
        if !self.can_store_field(deopt) {
            return None;
        }
        #[cfg(test)]
        COUNTER_EMITTED.set(true);
        let miss = self.buf.new_label();
        let done = self.buf.new_label();
        self.load_gp(X_SCR0, obj);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.add_x_uxtw(X_SCR2, X_CAGE, X_SCR0);
        a.ldr_w(X_SCR1, X_SCR2, 0);
        a.mov_imm64(
            X_SCR3,
            u64::from(C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO),
        );
        a.and_w(X_SCR1, X_SCR1, X_SCR3);
        a.cbnz_w(X_SCR1, miss);
        a.ldr_w(X_SCR0, X_SCR2, OBJ_OFF_OVERFLOW as u32);
        a.cbz_w(X_SCR0, miss);
        a.add_x(X_SCR0, X_CAGE, X_SCR0);
        a.ldr_w(X_SCR1, X_SCR0, SVA_OFF_LEN as u32);
        a.cmp_w_const(X_SCR1, X_SCR3, u32::from(slot));
        a.b_cond(ArmCond::Ls, miss);
        let offset = SVA_OFF_DATA as u32 + 4 * u32::from(slot);
        a.ldr_w(X_SCR1, X_SCR0, offset);
        a.and_w_low_three(X_SCR2, X_SCR1);
        a.cmp_w_imm(X_SCR2, SV_TAG_SMI);
        a.b_cond(ArmCond::Ne, miss);
        // Adding an aligned delta preserves the low tag. Signed overflow
        // detects both ends of the packed range before the sole store.
        a.mov_imm64(X_SCR3, u64::from(delta as u32));
        a.adds_w(X_SCR1, X_SCR1, X_SCR3);
        a.b_cond(ArmCond::Vs, miss);
        a.str_w(X_SCR1, X_SCR0, offset);
        // Constants shared with the continuation need their allocated
        // location, but it may overlap an input on the miss path.
        if let Some(v) = constant {
            let HirOp::ConstF64(bits) = self.hir.inst(v).op else {
                unreachable!()
            };
            a.mov_imm64(X_SCR0, bits);
            a.fmov_d_x(D_SCR0, X_SCR0);
            self.store_fp(v, D_SCR0);
        }
        Arm64Asm::new(&mut self.buf).b(done);
        self.buf.bind(miss);
        self.last_store = None;
        Some((end, done))
    }
}
