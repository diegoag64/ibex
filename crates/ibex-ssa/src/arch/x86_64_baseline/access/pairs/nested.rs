//! @ref LLP 0007.019#2.2 — reserve the same three cells as a nested empty array initializer.
use super::*;
use crate::hir::{CmpOp, HirInst, Terminator};

pub(super) fn select(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    callee: ValId,
    result: ValId,
) -> Option<Site> {
    let cl = forward::closure(vm, module, predict(vm, module, h, callee, 8)?)?;
    let m = vm.modules.get(module as usize)?;
    let id = cl.header.extra;
    let f = m.funcs.get(id as usize)?;
    // INIT_NESTED, one global read and one addition. The zero literal
    // mask means the child has no arguments and must be the native Array.
    if f.code.is_null()
        || f.flags != 0
        || f.aot_fn.is_some()
        || f.num_params != 0
        || f.num_ics != 2
        || f.pad0 != 4
        || f.pad1 != 0
        || m.jit_fns.get(id as usize)?.is_some()
        || std::env::var_os("IBEX_JIT_NO_INLINE_ARRAY_FIELD").is_some()
    {
        return None;
    }
    let (_, code) = verified_leaf(vm, module, id)?;
    let Op::GetGlobalById { atom, .. } = code.get(1)?.op else {
        return None;
    };
    let global = Global::hint(vm, module, id, 0)?;
    global.check_key(vm, module, atom)?;
    Some(Site {
        result,
        module,
        regs: f.num_regs,
        layout: Layout::sample(vm, cl)?,
        kind: Kind::Array {
            global,
            // Tight heaps depend on the original sequence of collections.
            lazy: vm.heap.max_heap_bytes >= ibex_heap::DEFAULT_MAX_HEAP_BYTES
                && std::env::var_os("IBEX_JIT_NO_LAZY_QUEUE").is_none(),
        },
    })
}

// SCR2 points at the unpublished 64-byte receiver. The native constructor
// makes an empty four-double backing store, then the array. Length zero
// keeps its uninitialized payload unreachable.
pub(super) fn fill(a: &mut X64Asm<'_>) {
    const _: () = assert!(SV_TAG_OBJECT == 0 && SIZE_ARRAY_CELL == 24 && DA_OFF_DATA == 16);
    a.lea(SCR0, SCR2, 112);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 16, SCR0);
    a.mov_ri64(SCR0, u64::from(SV_EMPTY_BITS) * 0x100000001);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 20, SCR0);
    for off in (24..64).step_by(8) {
        a.mov_mr64_sib(R_CAGE, SCR2, 1, off, SCR0);
    }
    a.mov_ri64(SCR0, u64::from(CELL_DOUBLE_ARRAY) | (4u64 << 32));
    a.mov_mr64_sib(R_CAGE, SCR2, 1, 64, SCR0);
    a.mov_ri32(SCR0, 0);
    a.mov_mr64_sib(R_CAGE, SCR2, 1, 72, SCR0);
    a.mov_ri32(SCR0, i32::from(CELL_ARRAY));
    a.mov_mr64_sib(R_CAGE, SCR2, 1, 112, SCR0);
    a.mov_rm32(SCR0, R_VM, VM_OFF_ARRAY_PROTO as i32);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 120, SCR0);
    a.lea(SCR0, SCR2, 64);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 124, SCR0);
    a.mov_rm32(SCR0, R_VM, VM_OFF_EMPTY_SHAPE_ID as i32);
    a.shl_imm(SCR0, 32);
    a.mov_mr64_sib(R_CAGE, SCR2, 1, 128, SCR0);
}

// @ref LLP 0032.002#2.4 — a fresh field array cannot have own overrides.
// The constructor still chooses the live final shape. A different shape,
// setter or prototype change must reach the original pair before allocation.
impl X64Emitter<'_> {
    pub(super) fn try_fresh_append(
        &mut self,
        mut site: Site,
        callee: ValId,
        global: Global,
        lazy: bool,
    ) -> Option<()> {
        let h = self.hir;
        let entry = h.blocks.first()?;
        if self.forwarded_result.is_some()
            || self.lir.loop_methods.is_empty()
            || h.has_exc_handlers
            || self.ta_cache.reserved()
            || h.guarded_method_update
            || std::env::var_os("IBEX_JIT_NO_FIRST_OBJECT").is_some()
            || std::env::var_os("IBEX_JIT_NO_FRESH_APPEND").is_some()
        {
            return None;
        }
        let mut live = entry
            .insts
            .iter()
            .map(|i| &h.insts[i.0 as usize])
            .filter(|i| !i.dead);
        live.find(|i| i.val == site.result)?;
        let call = live.next()?;
        let HirOp::CallProp { obj, args, .. } = &call.op else {
            return None;
        };
        let [arg] = args[..] else {
            return None;
        };
        let method = self
            .lir
            .methods
            .iter()
            .find(|p| p.result == call.val && p.append.is_some())?;
        let plan = method.append?;
        if *obj != site.result || arg == site.result || plan.field.slot != 0 {
            return None;
        }
        let prefix: Vec<_> = live.take(5).collect();
        let step = self.first_pop_plan(site.result, plan.field, method.epoch)?;
        if prefix.len() > 4 {
            return None;
        }
        for ins in &prefix {
            match ins.op {
                HirOp::ConstF64(_) | HirOp::ConstI32(_) => (),
                HirOp::GuardNum { val, .. }
                    if matches!(h.inst(val).op, HirOp::EntryReg(_))
                        && matches!(
                            self.lir.val_loc[val.0 as usize],
                            crate::lir::Loc::RootSlot(_)
                        ) => {}
                _ => return None,
            }
        }
        let first =
            if self.lir.caller_mask(site.result).0 == 0 && plan.method.shape == step.native.shape {
                self.first_update(
                    step.body,
                    step.header,
                    step.result,
                    method.epoch,
                    site.module,
                )
                .filter(|f| prefix.iter().any(|i| i.val == f.compare))
            } else {
                None
            };
        let miss = self.buf.new_label();
        // These four guest entries never coexist. The native calls have no
        // entry charge, and the taken loop edge costs the fifth tick.
        site.regs = site.regs.max(method.regs).max(step.regs);
        {
            // Precheck every guard between the append and the loop. The
            // only allowed sources are rooted entry parameters.
            for ins in &prefix {
                if let HirOp::GuardNum { val, .. } = ins.op {
                    self.load_gp(SCR0, val);
                    let mut a = X64Asm::new(&mut self.buf);
                    a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
                    a.cmp_rr(SCR0, SCR1);
                    a.jcc(Cc::Ae, miss);
                }
            }
        }
        if first.is_none() {
            let mut a = X64Asm::new(&mut self.buf);
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 5);
            a.jcc(Cc::Be, miss);
            a.mov_rm32(SCR0, R_VM, VM_OFF_ARRAY_PROTO as i32);
            step.native.read(&mut a, miss);
            crate::arch::x86_64_call::guard_known_native(&mut a, BuiltinId::ArrayPop as u32, miss);
        }
        self.load_gp(SCR0, arg);
        let mut a = X64Asm::new(&mut self.buf);
        check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        object(&mut a, SCR0, miss);
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
        a.cmp32_mi(
            R_VM,
            VM_OFF_PROTO_MUTATION_EPOCH as i32,
            method.epoch as i32,
        );
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR1, R_VM, VM_OFF_ARRAY_PUSH_CLEAN_EPOCH as i32);
        a.mov_rm32(SCR2, R_VM, VM_OFF_PROTO_EPOCH as i32);
        a.cmp32_rr(SCR1, SCR2);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR0, R_VM, VM_OFF_ARRAY_PROTO as i32);
        if first.is_some() {
            check_methods(&mut a, plan.method, step.native, miss);
        } else {
            plan.method.read(&mut a, miss);
            crate::arch::x86_64_call::guard_known_native(&mut a, BID_ARRAY_PUSH, miss);
        }
        global.load(&mut a, R_VM, R_CAGE, SCR0, SCR1, miss);
        crate::arch::x86_64_call::guard_known_native(&mut a, BuiltinId::ArrayCtor as u32, miss);
        self.guard_record(
            site,
            callee,
            miss,
            true,
            168,
            first.as_ref().map(|plan| plan.slots),
        );
        let mut a = X64Asm::new(&mut self.buf);
        // RDI and SCR3 are the unpublished receiver's two header words.
        // Match the exact shape used for the capture-free append wrapper.
        let header = u64::from(method.shape) << 32 | (12 << 16) | u64::from(CELL_OBJECT);
        a.mov_ri64(SCR0, header);
        a.cmp_rr(Rdi, SCR0);
        a.jcc(Cc::Ne, miss);
        let deferred = first.is_some();
        match first {
            Some(plan) if lazy => {
                #[cfg(test)]
                super::LAZY_QUEUE.set(true);
                // @ref LLP 0032.003#2.1 — the empty return has no use for
                // the queue. The update and filter cannot allocate, call
                // out or move the prototype between preflight and either
                // miss. Keep the original header even across a record write.
                a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 8, SCR3);
                self.emit_early_update(plan);
                let mut a = X64Asm::new(&mut self.buf);
                a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
                a.mov_rm64(SCR3, Gpr::Rbp, OFF_TMP_OUT - 8);
                a.mov_ri64(Rdi, header);
                publish(&mut a);
            }
            other => {
                publish(&mut a);
                if let Some(plan) = other {
                    a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 32, SCR2);
                    self.emit_early_update(plan);
                    X64Asm::new(&mut self.buf).mov_rm32(SCR2, Gpr::Rbp, OFF_TMP_OUT - 32);
                }
            }
        }
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR0, 5);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR2);
        self.store_gp(site.result, SCR0);
        X64Asm::new(&mut self.buf).mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
        self.store_gp(call.val, SCR0);
        // Preserve the SSA values the slow path would produce. Apply the
        // edge copies before reusing the result's location for the pop.
        for i in prefix {
            match i.op {
                HirOp::ConstI32(k) => X64Asm::new(&mut self.buf).mov_ri32(SCR0, k),
                HirOp::ConstF64(bits) => X64Asm::new(&mut self.buf).mov_ri64(SCR0, bits),
                HirOp::GuardNum { val, .. } => self.load_gp(SCR0, val),
                _ => unreachable!(),
            }
            self.store_gp(i.val, SCR0);
        }
        X64Asm::new(&mut self.buf).mov_ri64(SCR0, 1.0f64.to_bits());
        self.store_gp(step.length, SCR0);
        self.store_gp(step.numeric, SCR0);
        self.emit_edge_moves(step.body, step.moves);
        X64Asm::new(&mut self.buf).mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        self.store_gp(step.result, SCR0);
        let label = self.buf.new_label();
        self.forwarded_result = Some((step.result, label));
        #[cfg(test)]
        super::FIRST_POP.set(true);
        if deferred {
            self.resume_first_update(label);
        } else {
            X64Asm::new(&mut self.buf).jmp(label);
        }
        self.buf.bind(miss);
        Some(())
    }
}

pub(super) struct FirstPop<'a> {
    pub(super) native: ObjectSlot,
    length: ValId,
    numeric: ValId,
    pub(super) result: ValId,
    pub(super) regs: u16,
    pub(super) body: usize,
    pub(super) header: usize,
    moves: &'a [ValId],
}

impl<'a> X64Emitter<'a> {
    pub(super) fn first_pop_plan(
        &self,
        receiver: ValId,
        field: ObjectSlot,
        epoch: u32,
    ) -> Option<FirstPop<'a>> {
        let h = self.hir;
        let entry = h.blocks.first()?;
        let Terminator::Jump {
            target,
            args,
            is_backedge: false,
        } = &entry.term
        else {
            return None;
        };
        let header = &h.blocks[target.0 as usize];
        let live = |id: &crate::hir::InstId| Some(&h.insts[id.0 as usize]).filter(|i| !i.dead);
        if !args.is_empty() || !header.params.is_empty() {
            return None;
        }
        let Terminator::Branch {
            cond,
            then_bb,
            then_args,
            then_backedge: true,
            ..
        } = &header.term
        else {
            return None;
        };
        let body = then_bb.0 as usize;
        if body == 0 || !self.is_val_only_used_in_term(*cond, target.0 as usize) {
            return None;
        }
        let mut it = header.insts.iter().filter_map(live);
        let length = it.next()?;
        let number = it.next()?;
        let cmp = it.next()?;
        let HirOp::F64Cmp {
            op: CmpOp::Gt,
            a,
            b,
        } = cmp.op
        else {
            return None;
        };
        if it.next().is_some()
            || cmp.val != *cond
            || a != number.val
            || !matches!(number.op, HirOp::GuardNum { val, .. } if val == length.val)
            || !matches!(h.inst(b).op, HirOp::ConstF64(0))
        {
            return None;
        }
        let pop = h.blocks[body].insts.iter().find_map(live)?;
        let query = |instruction: &HirInst| {
            let HirOp::CallProp { obj, args, .. } = &instruction.op else {
                return None;
            };
            if *obj != receiver || !args.is_empty() {
                return None;
            }
            self.lir
                .loop_methods
                .iter()
                .find_map(|s| s.queue_method(instruction.val, field, epoch))
        };
        let (size_regs, None) = query(length)? else {
            return None;
        };
        let (pop_regs, Some(native)) = query(pop)? else {
            return None;
        };
        Some(FirstPop {
            native,
            length: length.val,
            numeric: number.val,
            result: pop.val,
            regs: size_regs.max(pop_regs),
            body,
            header: target.0 as usize,
            moves: then_args,
        })
    }
}

// Preserve both backings so the allocation order and heap limits match.
fn publish(a: &mut X64Asm<'_>) {
    a.mov_mr64_sib(R_CAGE, SCR2, 1, 0, Rdi);
    a.mov_mr64_sib(R_CAGE, SCR2, 1, 8, SCR3);
    fill(a);
    const _: () = assert!(ibex_heap::sv_array_size(4) == 32 && SVA_OFF_DATA == 16);
    a.mov_ri64(SCR0, u64::from(CELL_SV_ARRAY) | (4u64 << 32));
    a.mov_mr64_sib(R_CAGE, SCR2, 1, 136, SCR0);
    a.mov_ri32(SCR0, 0);
    a.mov_mr64_sib(R_CAGE, SCR2, 1, 144, SCR0);
    a.mov_ri64(SCR0, u64::from(SV_EMPTY_BITS) * 0x100000001);
    a.mov_mr64_sib(R_CAGE, SCR2, 1, 152, SCR0);
    a.mov_mr64_sib(R_CAGE, SCR2, 1, 160, SCR0);
    a.lea(SCR0, SCR2, 136);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 124, SCR0);
    a.mov_ri32(
        SCR0,
        i32::from(CELL_ARRAY) | ((ibex_heap::ElementsKind::PackedValues as i32) << 16),
    );
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 112, SCR0);
    a.lea(SCR1, SCR2, 168);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
}

pub(super) fn check_methods(a: &mut X64Asm<'_>, push: ObjectSlot, pop: ObjectSlot, miss: Label) {
    // The two live native methods share a holder. Check both raw
    // object references before dereferencing either method.
    ObjectSlot {
        slot: push.slot.max(pop.slot),
        ..push
    }
    .guard(a, miss);
    for (reg, field) in [(SCR2, push), (SCR3, pop)] {
        a.mov_rm32_sib(
            reg,
            R_CAGE,
            SCR0,
            1,
            OBJ_OFF_SLOTS as i32 + 4 * i32::from(field.slot),
        );
    }
    a.mov32_rr(SCR1, SCR2);
    a.or32_rr(SCR1, SCR3);
    a.test32_ri(SCR1, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    for (reg, id) in [(SCR2, BID_ARRAY_PUSH), (SCR3, BuiltinId::ArrayPop as u32)] {
        a.cmp8_mi_sib(R_CAGE, reg, 0, CELL_NATIVE_FN);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi_sib(R_CAGE, reg, 4, id as i32);
        a.jcc(Cc::Ne, miss);
    }
}

// @ref LLP 0032.003#2.1 — use the checked array for both the size
// comparison and the first call on the taken edge.
impl X64Emitter<'_> {
    pub(in super::super) fn repeat_pop(
        &mut self,
        dst: ValId,
        obj: ValId,
        field: ObjectSlot,
        epoch: u32,
    ) -> Option<Label> {
        let (pop, after) = self.forwarded_result?;
        let step = self.first_pop_plan(obj, field, epoch)?;
        let h = self.hir;
        let Terminator::Branch {
            else_bb,
            else_args,
            else_backedge: false,
            ..
        } = &h.blocks[step.header].term
        else {
            return None;
        };
        let HirOp::GuardNum { deopt, .. } = h.inst(step.numeric).op else {
            return None;
        };
        // The size guard can recover the call result on a slow return.
        // On the checked path no recovery point or edge needs either number.
        let exits = h.deopts[deopt as usize]
            .reg_map
            .iter()
            .filter(|&&(_, v)| v == dst)
            .count();
        if pop != step.result
            || step.length != dst
            || !else_args.is_empty()
            || self.val_inst_deopt_uses[dst.0 as usize] != 1 + exits as u32
            || self.val_inst_deopt_uses[step.numeric.0 as usize] != 1
            || self.val_term_uses[dst.0 as usize] != 0
            || self.val_term_uses[step.numeric.0 as usize] != 0
            || std::env::var_os("IBEX_JIT_NO_LOOP_SIZES").is_some()
        {
            return None;
        }
        #[cfg(test)]
        REPEAT_POP.set(true);
        let miss = self.buf.new_label();
        let done = self.buf.new_label();
        let empty = self.buf.new_label();
        let a = &mut X64Asm::new(&mut self.buf);
        let budget = VM_OFF_FUEL_BUDGET_LEFT as i32;
        // Reserve size, taken edge and pop before doing anything.
        a.cmp32_mi(R_VM, budget, 3);
        a.jcc(Cc::Be, miss);
        a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, epoch as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm64(SCR2, R_FP, FP_OFF_REGS as i32);
        guard_frames(a, miss, 1, i32::from(step.regs), SCR2);
        self.load_gp(SCR0, obj);
        let a = &mut X64Asm::new(&mut self.buf);
        forward::untag_object(a, miss);
        field.load_slot(a, miss);
        object(a, SCR0, miss);
        a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_ARRAY);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi_sib(R_CAGE, SCR0, 4, 0);
        a.jcc(Cc::E, empty);
        step.native.pop_array(a, miss);
        // No miss, callout or refill can follow the pop. Preserve its
        // result while restoring the exact transfers to the loop body.
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
        a.mov_rm32(SCR1, R_VM, budget);
        a.sub_ri32(SCR1, 3);
        a.mov_mr32(R_VM, budget, SCR1);
        self.emit_edge_moves(step.body, step.moves);
        X64Asm::new(&mut self.buf).mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        self.store_gp(pop, SCR0);
        let a = &mut X64Asm::new(&mut self.buf);
        a.jmp(after);
        a.buf.bind(empty);
        a.dec_m32(R_VM, budget);
        a.jmp(self.bb_labels[else_bb.0 as usize]);
        a.buf.bind(miss);
        Some(done)
    }
}

// SCR0 holds the checked nonzero offset from the wrapper field.
impl ObjectSlot {
    pub(in super::super) fn pop_array(self, a: &mut X64Asm<'_>, miss: Label) {
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        forward::loaded_array_prototype(a, miss);
        a.mov32_rr(Rdi, SCR0);
        a.mov32_rr(SCR0, SCR2);
        self.read(a, miss);
        crate::arch::x86_64_call::guard_known_native(a, BuiltinId::ArrayPop as u32, miss);
        a.mov32_rr(SCR0, Rdi);
        region::array_header(a, miss);
        region::pop::pop_value(a, miss);
    }
}
#[cfg(test)]
thread_local! {
    static REPEAT_POP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn repeated_pop_keeps_the_next_size_check_live() {
    REPEAT_POP.set(false);
    let src = r#"
        var make=Array, seen=0, armed=false;
        function Bag(){ this.items=new make() }
        Bag.prototype.add=function(v){ this.items.push(v) };
        Bag.prototype.size=function(){ return this.items.length };
        Bag.prototype.pop=function(){ return this.items.pop() };
        function record(q){
            if (armed && ++seen===1) {
                q.items.push(value,value);
                CHANGE
            }
        }
        function fill(value, limit) {
            var bag=new Bag();
            bag.add(value);
            while(bag.size()>0) {
                var x=bag.pop();
                if(x.size()==limit) return record(x);
                record(bag); record(x.size());
            }
            return bag;
        }
        var value=new Bag();
        value.add(1);
        for(var i=0;i<24;++i) if(fill(value,0).items.length!==0) throw 1;
        armed=true;
        try { print(fill(value,0).items.length); } catch(e) { print("throw",e) }
        print(seen);
    "#;
    for change in [
        "",
        "q.items.length=0",
        "q.items.length=4294967295;q.items.pop=function(){throw 22}",
        "q.items=Object.freeze(q.items)",
        "Object.defineProperty(q.items,1,{get(){++seen;throw 5}})",
        "Bag.prototype.pop=function(){++seen;throw 17}",
        "Bag.prototype.size=function(){++seen;throw 24}",
    ] {
        super::super::loop_methods::tests::check_source(
            &src.replace("CHANGE", change),
            "fill",
            "IBEX_JIT_NO_LOOP_METHODS",
        );
    }
    let features = [
        "EMPTY_FIELD",
        "INIT_NESTED",
        "INLINE_ARRAY_FIELD",
        "DIRECT_METHOD",
        "INLINE_APPEND",
        "LOOP_METHODS",
        "FIRST_OBJECT",
        "FRESH_APPEND",
        "POP",
        "FAST_LENGTH",
        "LOOP_SIZES",
    ];
    if features
        .iter()
        .all(|s| std::env::var_os(format!("IBEX_JIT_NO_{s}")).is_none())
    {
        assert!(REPEAT_POP.get());
    }
}
