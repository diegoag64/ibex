//! @ref LLP 0032.002#2.2 — preserve both frames on entry to a forwarded child.
use super::*;
pub(crate) mod indexed;
pub(crate) mod transfer;
pub(crate) mod repeat;
mod choice;
mod returned;
mod take;
mod pending;
pub(crate) mod roots;
use crate::arch::forward::{Branch, Fields, Source};
use returned::Leaf;
pub(crate) use returned::Relay;

// Single-instruction word loads and stores have a 12-bit scaled offset.
const INLINE_SLOTS: u16 = (4096 - OBJ_OFF_SLOTS / 4) as u16;
const OVERFLOW_SLOTS: u16 = (4096 - SVA_OFF_DATA / 4) as u16;

#[derive(Clone, Debug)]
pub(crate) struct Forward {
    count: u16,
    pub(super) pc: u32,
    module: u32,
    id: u32,
    shape: u32,
    field: u16,
    global: u32,
    capacity: u16,
    slot: u16,
    equal: bool,
    target: u16,
    arg: u64,
    site: u8,
    call: u32,
    post: u32,
    out: u8,
    fields: Option<Fields>,
    leaves: Vec<Leaf>,
    saved: Option<Leaf>,
    children: Vec<roots::Child>,
    epoch: u32,
}

impl Forward {
    pub(crate) fn select(
        vm: &ibex_vm::Vm,
        module: u32,
        hir: &HirFunction,
        snap: &crate::snapshot::FeedbackSnapshot,
        cfg: &crate::CompileConfig,
    ) -> Option<Self> {
        use crate::snapshot::{IcHint::*, classify_live_pic};
        use ibex_bc::decode::{decode_all, distinct_inline_caches};
        let m = vm.modules.get(module as usize)?;
        let view = m.view();
        hir.insts.iter().filter(|i| !i.dead).find_map(|i| {
            let HirOp::CallProp {
                args, ic, bc_pc, ..
            } = &i.op
            else {
                return None;
            };
            if !args.is_empty() {
                return None;
            }
            let ProtoJsMethod {
                recv_shape_id: shape,
                fn_id: id,
                ..
            } = *snap.ic_hints.get(ic)?
            else {
                return None;
            };
            let meta = view.function_meta(id)?;
            if meta.num_params != 0
                || meta.exc_count != 0
                || meta.flags != 0
                || meta.num_upvalues != 0
                || meta.code_len > 128
                || !m.jit_despec_pcs.get(id as usize)?.is_empty()
                || !vm.shapes.is_valid_id(shape)
                || vm.shapes.is_dict(shape)
            {
                return None;
            }
            let bytes = view.function_code(&meta)?;
            let code = decode_all(bytes).ok()?;
            if !distinct_inline_caches(bytes, &code) {
                return None;
            }
            let branch = Branch::decode(&code)?;
            let Branch {
                left,
                right,
                equal,
                constant: arg,
                field,
                site,
                out,
                call,
                post,
                ..
            } = branch;
            if !matches!(arg, VAL_ETAG_NULL | VAL_ETAG_UNDEFINED)
                || usize::from(site) * SIZE_PIC4 >= 4096
            {
                return None;
            }
            id.checked_mul(SIZE_FUNC_EXEC_META as u32)?;
            let pics = m.ics_storage.get(id as usize)?;
            pics.get(site as usize)?;
            let lookup = |ic: u8| {
                classify_live_pic(
                    vm,
                    pics.get(ic as usize)?,
                    vm.shapes.proto_epoch & 0x00ff_ffff,
                    vm.state.proto_epoch,
                )
            };
            let slot = |ic| match lookup(ic)? {
                MonoOwnInline { shape_id, slot } if shape_id == shape && slot < INLINE_SLOTS => {
                    Some(slot)
                }
                _ => None,
            };
            let MonoOwnOverflow {
                shape_id: global,
                ov_slot: offset,
            } = lookup(right)?
            else {
                return None;
            };
            if offset >= OVERFLOW_SLOTS
                || !vm.shapes.is_valid_id(global)
                || vm.shapes.is_dict(global)
            {
                return None;
            }
            let capacity = u16::try_from(pics[right as usize].entries[0].aux_u32).ok()?;
            let mut plan = Self {
                count: meta.num_regs,
                pc: *bc_pc,
                module,
                id,
                shape,
                field: slot(left)?,
                global,
                capacity,
                slot: offset,
                equal,
                target: slot(field)?,
                arg,
                site,
                call,
                post,
                out,
                children: Vec::new(),
                epoch: vm.shapes.proto_mutation_epoch,
                fields: None,
                leaves: Vec::new(),
                saved: None,
            };
            if vm.shapes.all_own_props_writable(shape)
                && !vm.shapes.is_immutable_proto(shape)
                && !vm.shapes.is_frozen(shape)
                && !vm.shapes.is_proto(shape)
                && std::env::var_os("IBEX_JIT_NO_FORWARD_FIELDS").is_none()
            {
                let compatible = |ic: u8| {
                    let hint = lookup(ic)?;
                    if matches!(hint, MonoOwnOverflow { .. })
                        && pics[ic as usize].entries[0].aux_u32 != u32::from(capacity)
                    {
                        return None;
                    }
                    Some(hint)
                };
                plan.fields = branch
                    .fields(
                        shape,
                        plan.target,
                        (global, offset, Some(capacity)),
                        compatible,
                    )
                    .filter(|f| {
                        f.limit <= INLINE_SLOTS
                            && f.globals <= OVERFLOW_SLOTS
                            && f.projection.1 < INLINE_SLOTS
                    });
            }
            // Isolate each possible prototype method for selection.
            // Emission rechecks the actual target and receiver layout.
            if std::env::var_os("IBEX_JIT_NO_ARM_RETURN").is_none()
                && std::env::var_os("IBEX_JIT_NO_ARM_BIT_UPDATE").is_none()
            {
                for &e in &pics.get(site as usize)?.entries {
                    let mut p = ibex_vm::abi::Pic4::default();
                    p.entries[0] = e;
                    let Some(ProtoJsMethod { recv_shape_id, fn_id, .. }) = classify_live_pic(
                        vm, &p, vm.shapes.proto_epoch & 0x00ff_ffff, vm.state.proto_epoch,
                    ) else { continue };
                    if let Some(leaf) = Leaf::select(vm, &plan, fn_id, recv_shape_id, cfg, false) {
                        plan.leaves.push(leaf);
                    }
                    if plan.saved.is_none() && plan.fields.is_some() {
                        plan.saved = Leaf::select(vm, &plan, fn_id, recv_shape_id, cfg, true);
                    }
                }
            }
            Some(plan)
        })
    }

    pub(super) fn can_defer(&self) -> bool {
        (!self.leaves.is_empty() || self.saved.is_some())
            && std::env::var_os("IBEX_JIT_NO_VIRTUAL_WRAPPER").is_none()
    }

    // @ref LLP 0032.002#2.2 — reserve the largest inlined path before
    // charging the wrapper. Both depth checks include it and up to four
    // nested calls. A miss still has the incoming closure and receiver.
    pub(super) fn defer(
        &self,
        a: &mut Arm64Asm<'_>,
        returned: Label,
        slow: Label,
        caller: u32,
        next: u32,
        dst: u8,
    ) {
        // The module and id select immutable, verified, zero-parameter
        // metadata with no flags. Recheck the live code and entry tables.
        a.cmp_w_imm(10, C_AOT_MAX_DEPTH - 4);
        a.b_cond(ArmCond::Cs, slow);
        a.cmp_w_const(3, 0, self.id);
        a.b_cond(ArmCond::Ne, slow);
        a.cmp_w_const(9, 0, self.module);
        a.b_cond(ArmCond::Ne, slow);
        a.ldr_x(11, X_VM, VM_OFF_JIT_FNS as u32);
        a.cbz_x(11, slow);
        a.ldr_x_scaled(11, 11, 3);
        a.cbz_x(11, slow);
        a.ldr_x(12, X_VM, VM_OFF_FUNCS as u32);
        a.add_x_offset(13, 12, 2, self.id * SIZE_FUNC_EXEC_META as u32);
        a.ldr_x(2, 13, FM_OFF_CODE as u32);
        a.cbz_x(2, slow);
        a.ldr_x(2, 13, FM_OFF_AOT_FN as u32);
        a.cbnz_x(2, slow);
        a.ldr_w(2, X_VM, VM_OFF_AOT_DEPTH as u32);
        a.cmp_w_imm(2, C_AOT_MAX_DEPTH - 4);
        a.b_cond(ArmCond::Cs, slow);
        a.ldr_w(15, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.cmp_w_imm(15, 1);
        a.b_cond(ArmCond::Ls, slow);
        a.add_x_imm(14, X_FP, SIZE_CALL_FRAME as u32);
        a.ldr_x(2, X_VM, VM_OFF_FRAMES_END as u32);
        a.add_x_imm(1, 14, 4 * SIZE_CALL_FRAME as u32);
        a.cmp_x(1, 2);
        a.b_cond(ArmCond::Cs, slow);
        a.ldr_x(4, X_FP, FP_OFF_REGS as u32);
        a.ldrh_w(2, X_FP, FP_OFF_NUM_REGS as u32);
        a.add_x_lsl(7, 4, 2, 3);
        let extra = self
            .leaves
            .iter()
            .chain(&self.saved)
            .map(|p| p.regs.max(p.take.as_ref().map_or(0, |t| t.regs)))
            .max()
            .unwrap_or_default();
        a.add_x_offset(1, 7, 2, 8 * (u32::from(self.count) + u32::from(extra)));
        a.ldr_x(2, X_VM, VM_OFF_REG_STACK_END as u32);
        a.cmp_x(1, 2);
        a.b_cond(ArmCond::Hi, slow);

        // Only the forwarder sees these fields. The VM still points at
        // the caller and there is no safepoint before return or publish.
        a.sub_x_imm(X_SP, X_SP, 32);
        a.stp_x(5, 6, 14, FP_OFF_CLOSURE as u32);
        a.str_x(7, 14, FP_OFF_REGS as u32);
        a.movk_x(3, self.count, 32);
        a.movk_x(3, u16::from(dst), 48);
        a.str_x(3, 14, FP_OFF_FN_ID as u32);
        a.sub_w_imm(15, 15, 1);
        a.str_w(15, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);

        let paired = std::env::var_os("IBEX_JIT_NO_ARM_FILL").is_none();
        self.emit(a, paired, returned, true);
        self.publish(a, caller, next, paired);
    }

    fn publish(&self, a: &mut Arm64Asm<'_>, caller: u32, next: u32, paired: bool) {
        // X14 names either the wrapper on a guard miss, or its initialized
        // child. Fill the wrapper window in both cases. Keep X11 and X14.
        a.add_x_imm(3, X_FP, SIZE_CALL_FRAME as u32);
        a.ldr_x(7, 3, FP_OFF_REGS as u32);
        a.mov_imm64(8, u64::from(self.count));
        a.add_x_offset(13, 7, 2, u32::from(self.count) * 8);
        super::call::fill_unused(a, 7, 8, 13, 0, paired);
        a.ldr_x(12, X_VM, VM_OFF_FUNCS as u32);
        let offset = u64::from(caller) * SIZE_FUNC_EXEC_META as u64;
        if let Ok(off) = u32::try_from(offset) {
            a.add_x_offset(12, 12, 2, off);
        } else {
            a.mov_imm64(2, offset);
            a.add_x(12, 12, 2);
        }
        a.ldp_x(0, 1, 12);
        a.add_x_offset(2, 0, 2, next);
        a.ldr_x(4, X_FP, FP_OFF_REGS as u32);
        a.stp_x(2, 4, 3, FP_OFF_SAVED_IP as u32);
        a.stp_x(1, 7, 3, FP_OFF_SAVED_ICS as u32);
        a.mov_imm64(1, u64::from(self.module));
        a.stp_w(X_ZR, 1, 3, FP_OFF_ARGC as u32);
        // The child path has already installed the nested call PC.
        let done = a.buf.new_label();
        a.cmp_x(3, 14);
        a.b_cond(ArmCond::Ne, done);
        a.add_x_offset(0, 0, 2, self.pc);
        a.str_x(0, X_VM, VM_OFF_CUR_IP as u32);
        a.buf.bind(done);
        a.str_x(14, X_VM, VM_OFF_FP as u32);
        a.ldr_w(10, X_VM, VM_OFF_JIT_DEPTH as u32);
        a.add_x_imm(10, 10, 1);
        a.str_w(10, X_VM, VM_OFF_JIT_DEPTH as u32);
    }

    pub(super) fn emit(&self, a: &mut Arm64Asm<'_>, paired: bool, returned: Label, deferred: bool) {
        // The wrapper has paid its tick. W3 holds its id, X6
        // its receiver, W9 the module, W10 the depth and W15 the fuel.
        // Preserve X11 and X14 up to the last guard. A miss enters the wrapper.
        let miss = a.buf.new_label();
        if !deferred {
            a.cmp_w_const(3, 0, self.id);
            a.b_cond(ArmCond::Ne, miss);
            a.cmp_w_const(9, 0, self.module);
            a.b_cond(ArmCond::Ne, miss);
            a.cmp_w_imm(10, C_AOT_MAX_DEPTH);
            a.b_cond(ArmCond::Cs, miss);
        }
        a.cmp_w_imm(15, 1);
        a.b_cond(ArmCond::Ls, miss);
        a.cmp_pointer_tag(6, 0, VAL_PTAG_OBJECT);
        a.b_cond(ArmCond::Ne, miss);
        a.cbz_w(6, miss);
        a.add_x_uxtw(0, X_CAGE, 6);
        for (reg, shape) in [(0, self.shape), (1, self.global)] {
            if reg == 1 {
                a.ldr_w(1, X_VM, VM_OFF_GLOBAL_OBJ as u32);
                a.cbz_w(1, miss);
                a.add_x(1, X_CAGE, 1);
            }
            a.ldrb_w(2, reg, 0);
            a.cmp_w_imm(2, u32::from(CELL_OBJECT));
            a.b_cond(ArmCond::Ne, miss);
            a.ldr_w(2, reg, 4);
            a.cmp_w_const(2, 3, shape);
            a.b_cond(ArmCond::Ne, miss);
            a.ldrh_w(2, reg, 2);
            if reg == 1 {
                a.cmp_w_const(2, 3, u32::from(self.capacity));
                a.b_cond(ArmCond::Ne, miss);
            } else {
                a.cmp_w_const(2, 3, u32::from(self.field.max(self.target)));
                a.b_cond(ArmCond::Ls, miss);
            }
        }
        a.ldr_w(2, 0, OBJ_OFF_SLOTS as u32 + 4 * u32::from(self.field));
        a.and_w_low_three(3, 2);
        a.cmp_w_imm(3, SV_TAG_SMI);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(1, 1, OBJ_OFF_OVERFLOW as u32);
        a.cbz_w(1, miss);
        a.add_x(1, X_CAGE, 1);
        a.ldr_w(3, 1, SVA_OFF_LEN as u32);
        a.cmp_w_const(3, 4, u32::from(self.slot));
        a.b_cond(ArmCond::Ls, miss);
        a.ldr_w(3, 1, SVA_OFF_DATA as u32 + 4 * u32::from(self.slot));
        a.and_w_low_three(4, 3);
        a.cmp_w_imm(4, SV_TAG_SMI);
        a.b_cond(ArmCond::Ne, miss);
        a.cmp_w(2, 3);
        let other = if self.equal { ArmCond::Ne } else { ArmCond::Eq };
        if let Some(fields) = &self.fields {
            let alternative = a.buf.new_label();
            let checked = a.buf.new_label();
            a.b_cond(other, alternative);
            a.mov_imm64(2, self.arg);
            a.str_x(2, X_SP, 0);
            a.b(checked);
            a.buf.bind(alternative);
            fields.stage(a, miss);
            a.buf.bind(checked);
        } else {
            a.b_cond(other, miss);
        }
        // X6 now becomes the child receiver. The wrapper's receiver
        // and closure are safe in its reserved frame on every miss.
        a.ldr_w(6, 0, OBJ_OFF_SLOTS as u32 + 4 * u32::from(self.target));
        a.cbz_w(6, miss);
        a.and_w_low_three(1, 6);
        a.cbnz_w(1, miss);
        a.movk_x(6, (VAL_PTAG_OBJECT >> 48) as u16, 48);
        a.ldr_x(12, X_VM, VM_OFF_FUNCS as u32);
        a.add_x_offset(13, 12, 2, self.id * SIZE_FUNC_EXEC_META as u32);
        self.child_method(a, miss);
        // A staged object must never enter a literal return path.
        if !self.leaves.is_empty() || self.saved.is_some() {
            let skip = a.buf.new_label();
            let object = self.saved.as_ref().map(|_| a.buf.new_label());
            if self.fields.is_some() {
                a.ldr_x(1, X_SP, 0);
                a.mov_imm64(2, self.arg);
                a.cmp_x(1, 2);
                a.b_cond(ArmCond::Ne, object.unwrap_or(skip));
            }
            for leaf in &self.leaves {
                let next = a.buf.new_label();
                a.cmp_w_const(3, 0, leaf.id);
                a.b_cond(ArmCond::Ne, next);
                // method_hit has checked the object kind. Probe the
                // capacity first and still guard the exact layout in emit.
                if let Some(slot) = leaf.test {
                    a.add_x_uxtw(1, X_CAGE, 6);
                    a.ldrh_w(0, 1, 2);
                    a.cmp_w_const(0, 2, u32::from(slot));
                    a.b_cond(ArmCond::Ls, skip);
                    a.ldr_w(0, 1, OBJ_OFF_SLOTS as u32 + 4 * u32::from(slot));
                    let ok = a.buf.new_label();
                    a.cmp_w_const(0, 1, SV_UNDEFINED_BITS);
                    a.b_cond(ArmCond::Eq, ok);
                    a.cmp_w_const(0, 1, ibex_value::SmallValue::NULL.0);
                    if leaf.alternate.is_some() || leaf.take.is_some() {
                        a.b_cond(ArmCond::Eq, ok);
                        if let Some(route) = &leaf.alternate {
                            let replace = leaf.take.as_ref().map(|_| a.buf.new_label());
                            route.emit(a, ok, skip, replace.unwrap_or(skip));
                            if let Some(label) = replace {
                                a.buf.bind(label);
                            }
                        }
                        if let Some(take) = &leaf.take {
                            take.emit(a, miss, returned, deferred);
                        }
                    } else {
                        a.b_cond(ArmCond::Ne, skip);
                    }
                    a.buf.bind(ok);
                }
                leaf.emit(a, miss, returned, deferred);
                a.buf.bind(next);
            }
            if let (Some(label), Some(leaf)) = (object, &self.saved) {
                a.b(skip);
                a.buf.bind(label);
                a.cmp_w_const(3, 0, leaf.id);
                a.b_cond(ArmCond::Ne, skip);
                leaf.emit(a, miss, returned, deferred);
            }
            a.buf.bind(skip);
        }
        // The wrapper just checked this table and no call intervened.
        a.ldr_x(1, X_VM, VM_OFF_JIT_FNS as u32);
        a.ldr_x_scaled(10, 1, 3);
        a.cbz_x(10, miss);
        a.add_x_lsl(8, 3, 3, 1);
        a.add_x_lsl(8, 12, 8, 4);
        a.ldr_x(1, 8, FM_OFF_CODE as u32);
        a.cbz_x(1, miss);
        a.ldr_x(1, 8, FM_OFF_AOT_FN as u32);
        a.cbnz_x(1, miss);
        a.ldrh_w(1, 8, FM_OFF_FLAGS as u32);
        a.cbnz_w(1, miss);
        a.ldrh_w(8, 8, FM_OFF_NUM_REGS as u32);
        a.cbz_w(8, miss);
        a.add_x_imm(12, 14, SIZE_CALL_FRAME as u32);
        a.ldr_x(1, X_VM, VM_OFF_FRAMES_END as u32);
        a.cmp_x(12, 1);
        a.b_cond(ArmCond::Cs, miss);
        a.ldr_x(7, 14, FP_OFF_REGS as u32);
        a.ldrh_w(1, 14, FP_OFF_NUM_REGS as u32);
        a.add_x_lsl(9, 7, 1, 3);
        a.add_x_lsl(4, 9, 8, 3);
        a.ldr_x(2, X_VM, VM_OFF_REG_STACK_END as u32);
        a.cmp_x(4, 2);
        a.b_cond(ArmCond::Hi, miss);
        // Nothing below can miss. Publish the call with the original
        // argument, even when a pending store replaces its source.
        if let Some(fields) = &self.fields {
            fields.commit(a);
        } else {
            a.mov_imm64(1, self.arg);
        }
        a.str_x(1, 9, 0);
        super::call::fill_unused(a, 9, 8, 4, 1, paired);
        a.ldp_x(0, 1, 13);
        a.add_x_imm(2, 0, self.post);
        a.stp_x(2, 7, 12, FP_OFF_SAVED_IP as u32);
        a.stp_x(1, 9, 12, FP_OFF_SAVED_ICS as u32);
        a.stp_x(5, 6, 12, FP_OFF_CLOSURE as u32);
        a.add_x_lsl(3, 3, 8, 32);
        a.movk_x(3, u16::from(self.out), 48);
        a.str_x(3, 12, FP_OFF_FN_ID as u32);
        a.mov_imm64(2, 1);
        a.mov_imm64(1, u64::from(self.module));
        a.stp_w(2, 1, 12, FP_OFF_ARGC as u32);
        a.add_x_imm(0, 0, self.call);
        a.str_x(0, X_VM, VM_OFF_CUR_IP as u32);
        if !deferred {
            a.str_x(12, X_VM, VM_OFF_FP as u32);
        }
        a.sub_w_imm(15, 15, 1);
        a.str_w(15, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        // Share the caller's native return path. On a pause both guest
        // frames survive and the child resumes at the wrapper's return.
        a.mov_x(11, 10);
        a.mov_x(14, 12);
        a.buf.bind(miss);
    }
}

impl Fields {
    fn stage(&self, a: &mut Arm64Asm<'_>, miss: Label) {
        #[cfg(test)]
        EMITTED.set(true);
        // The zero-argument caller reserved 32 bytes. Keep the original
        // argument and two pending stores in the first 16, below the
        // result at SP+24. No call or collection until commit or fallback.
        // X0 is the wrapper object, X1 is the checked global backing array.
        a.ldrh_w(2, 0, 2);
        a.cmp_w_const(2, 3, u32::from(self.limit));
        a.b_cond(ArmCond::Cc, miss);
        a.ldr_w(2, 0, 0);
        a.mov_imm64(
            3,
            u64::from(
                C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_CELL_IS_PROTO,
            ),
        );
        a.and_w(2, 2, 3);
        a.cbnz_w(2, miss);
        if self.globals > 0 {
            a.ldr_w(2, 1, SVA_OFF_LEN as u32);
            a.cmp_w_const(2, 3, u32::from(self.globals));
            a.b_cond(ArmCond::Cc, miss);
        }
        let (shape, slot) = self.projection;
        a.ldr_w(2, 0, OBJ_OFF_SLOTS as u32 + 4 * u32::from(self.argument));
        a.cbz_w(2, miss);
        a.and_w_low_three(3, 2);
        a.cbnz_w(3, miss);
        a.movk_x(2, (VAL_PTAG_OBJECT >> 48) as u16, 48);
        a.str_x(2, X_SP, 0);
        a.add_x_uxtw(2, X_CAGE, 2);
        a.ldrb_w(3, 2, 0);
        a.cmp_w_imm(3, u32::from(CELL_OBJECT));
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(3, 2, 4);
        a.cmp_w_const(3, 4, shape);
        a.b_cond(ArmCond::Ne, miss);
        a.ldrh_w(3, 2, 2);
        a.cmp_w_const(3, 4, u32::from(slot));
        a.b_cond(ArmCond::Ls, miss);
        a.ldr_w(2, 2, OBJ_OFF_SLOTS as u32 + 4 * u32::from(slot));
        a.cmp_w_imm(2, SV_EMPTY_BITS);
        a.b_cond(ArmCond::Eq, miss);
        // A possible old-to-young reference needs the normal barrier.
        if self
            .stores
            .iter()
            .any(|s| matches!(s.1, Source::Projection))
        {
            let safe = a.buf.new_label();
            a.ldr_w(3, X_VM, VM_OFF_NURSERY_START as u32);
            a.ldr_w(4, X_VM, VM_OFF_NURSERY_SIZE as u32);
            a.sub_w(5, 6, 3);
            a.cmp_w(5, 4);
            a.b_cond(ArmCond::Cc, safe);
            a.sub_w(5, 2, 3);
            a.cmp_w(5, 4);
            a.b_cond(ArmCond::Cc, miss);
            a.buf.bind(safe);
        }
        for (i, &(_, source)) in self.stores.iter().enumerate() {
            let val = match source {
                Source::Projection => 2,
                Source::Global { nullish, other } => {
                    let off = |k| SVA_OFF_DATA as u32 + 4 * u32::from(k);
                    a.ldr_w(3, 1, off(other));
                    if nullish != other {
                        a.ldr_w(4, 1, off(nullish));
                        for v in [SV_UNDEFINED_BITS, ibex_value::SmallValue::NULL.0] {
                            a.cmp_w_const(2, 5, v);
                            a.csel_w(3, 4, 3, ArmCond::Eq);
                        }
                    }
                    a.and_w_low_three(4, 3);
                    a.cmp_w_imm(4, SV_TAG_SMI);
                    a.b_cond(ArmCond::Ne, miss);
                    3
                }
            };
            a.str_w(val, X_SP, 8 + 4 * i as u32);
        }
    }

    fn commit(&self, a: &mut Arm64Asm<'_>) {
        let skip = a.buf.new_label();
        a.ldr_x(1, X_SP, 0);
        a.cmp_pointer_tag(1, 0, VAL_PTAG_OBJECT);
        a.b_cond(ArmCond::Ne, skip);
        a.ldr_w(0, 14, FP_OFF_THIS_VAL as u32);
        a.add_x(0, X_CAGE, 0);
        for (i, (dst, _)) in self.stores.iter().enumerate() {
            a.ldr_w(2, X_SP, 8 + 4 * i as u32);
            a.str_w(2, 0, OBJ_OFF_SLOTS as u32 + 4 * u32::from(*dst));
        }
        a.buf.bind(skip);
    }
}

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn forwarded_updates_resume_at_the_wrapper_return() {
    use super::packed::tests::run;
    // Force overflow storage for the globals used in both arms.
    let mut src: String = (0..70).map(|i| format!("var a{i}={i};")).collect();
    src.push_str(crate::arch::forward::FORWARD_UPDATES);
    EMITTED.set(false);
    for step in [1, 2, 7, 17, 19, 23, u64::MAX] {
        assert_eq!(run(&src, step, false), run(&src, step, true), "step {step}");
    }
    if super::fields::enabled()
        && [
            "IBEX_JIT_NO_FORWARD_FIELDS",
            "IBEX_JIT_NO_FORWARD_CALL",
            "IBEX_JIT_NO_ARM_ENTRY",
            "IBEX_JIT_NO_ARM_CALL",
            "IBEX_JIT_NO_ARM_METHOD_PIC",
            "IBEX_GC_STRESS",
        ]
        .iter()
        .all(|key| std::env::var_os(key).is_none())
    {
        assert!(EMITTED.get());
    }
}

// @ref LLP 0032.003#2.1 — carry the proof of a short linked append to
// a saved method call. The method is checked after evaluating the argument.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Append {
    pub(super) pc: u32,
    pub(super) regs: u16,
    id: u32,
    shape: u32,
    slot: u16,
    pair: bool,
    module: u32,
}

impl Append {
    // X4 is the first node, X6 the item and X8 the global object.
    // Return the destination in X10 and the backedge count in W12.
    fn tail(self, a: &mut Arm64Asm<'_>, miss: Label) {
        use ibex_value::SmallValue;
        let last = a.buf.new_label();
        let offset = OBJ_OFF_SLOTS as u32 + 4 * u32::from(self.slot);
        let node = a.buf.new_label();
        a.mov_w(12, X_ZR);
        a.buf.bind(node);
        a.cmp_w(4, 6);
        a.b_cond(ArmCond::Eq, miss);
        self.header(a, 4, 10, miss);
        a.ldr_w(2, 10, offset);
        a.cmp_w_imm(2, SmallValue::NULL.0);
        a.b_cond(ArmCond::Eq, last);
        a.cmp_w_imm(2, SV_UNDEFINED_BITS);
        if self.pair {
            a.b_cond(ArmCond::Eq, last);
            a.cbnz_w(12, miss);
            a.mov_imm64(12, 1);
            a.mov_w(4, 2);
            a.b(node);
        } else {
            a.b_cond(ArmCond::Ne, miss);
        }
        a.buf.bind(last);
        // No write on a guard miss, including the old-to-young case.
        a.ldr_w(0, X_VM, VM_OFF_NURSERY_START as u32);
        a.ldr_w(1, X_VM, VM_OFF_NURSERY_SIZE as u32);
        a.sub_w(2, 4, 0);
        a.sub_w(3, 6, 0);
        a.cmp_w(2, 1);
        a.ccmp_w(3, 1, 2, ArmCond::Cs);
        a.b_cond(ArmCond::Cc, miss);
    }

    pub(crate) fn select(
        vm: &ibex_vm::Vm,
        module: u32,
        hir: &HirFunction,
        snap: &crate::snapshot::FeedbackSnapshot,
    ) -> Vec<Self> {
        use crate::arch::forward::walk;
        use crate::snapshot::{FeedbackSnapshot, IcHint};
        use ibex_bc::decode::{decode_all, distinct_inline_caches};
        hir.insts
            .iter()
            .filter(|i| !i.dead)
            .filter_map(|i| {
                let HirOp::Call {
                    args,
                    callee,
                    bc_pc,
                    ..
                } = &i.op
                else {
                    return None;
                };
                if args.len() != 1 {
                    return None;
                }
                let HirOp::GetById { ic, .. } = hir.inst(*callee).op else {
                    return None;
                };
                let IcHint::ProtoJsMethod {
                    fn_id: id,
                    recv_shape_id: shape,
                    ..
                } = *snap.ic_hints.get(&ic)?
                else {
                    return None;
                };
                let m = vm.modules.get(module as usize)?;
                let entry = m.funcs.get(id as usize)?;
                if entry.aot_fn.is_some()
                    || entry.code.is_null()
                    || !m.jit_despec_pcs.get(id as usize)?.is_empty()
                    || !vm.shapes.is_valid_id(shape)
                    || vm.shapes.is_dict(shape)
                    || !vm.shapes.all_own_props_writable(shape)
                    || vm.shapes.is_frozen(shape)
                    || vm.shapes.is_immutable_proto(shape)
                    || vm.shapes.is_proto(shape)
                {
                    return None;
                }
                let view = m.view();
                let meta = view.function_meta(id)?;
                if meta.num_params != 1
                    || meta.exc_count != 0
                    || meta.flags != 0
                    || meta.num_upvalues != 0
                    || meta.num_regs > 255
                    || meta.code_len > 96
                {
                    return None;
                }
                let bytes = view.function_code(&meta)?;
                let ops = decode_all(bytes).ok()?;
                if !distinct_inline_caches(bytes, &ops) {
                    return None;
                }
                let inner = FeedbackSnapshot::capture_with_body(vm, module, id, None, &ops);
                let slot = walk(&ops, &inner, shape, 0)?;
                if slot >= INLINE_SLOTS || walk(&ops, &inner, shape, 1)? != slot {
                    return None;
                }
                let pair = walk(&ops, &inner, shape, 2) == Some(slot);
                Some(Self {
                    pc: *bc_pc,
                    regs: meta.num_regs,
                    shape,
                    id,
                    slot,
                    pair,
                    module,
                })
            })
            .take(4)
            .collect()
    }

    fn header(self, a: &mut Arm64Asm<'_>, obj: u32, addr: u32, miss: Label) {
        a.cbz_w(obj, miss);
        a.and_w_low_three(0, obj);
        a.cbnz_w(0, miss);
        a.cmp_w(obj, 8);
        a.b_cond(ArmCond::Eq, miss);
        a.add_x_uxtw(addr, X_CAGE, obj);
        a.ldrb_w(0, addr, 0);
        a.cmp_w_imm(0, u32::from(CELL_OBJECT));
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(0, addr, 4);
        a.cmp_w_const(0, 1, self.shape);
        a.b_cond(ArmCond::Ne, miss);
        a.ldrh_w(0, addr, 2);
        a.cmp_w_imm(0, u32::from(self.slot));
        a.b_cond(ArmCond::Ls, miss);
        a.ldr_w(0, addr, 0);
        a.tst_write_flags(0);
        a.b_cond(ArmCond::Ne, miss);
    }

    pub(super) fn emit(self, a: &mut Arm64Asm<'_>, fid: u32, fuel: u32, miss: Label) {
        use ibex_value::SmallValue;
        let done = a.buf.new_label();
        let empty = a.buf.new_label();
        let offset = OBJ_OFF_SLOTS as u32 + 4 * u32::from(self.slot);
        #[cfg(test)]
        APPEND_EMITTED.set(true);
        a.ldr_w(0, X_VM, VM_OFF_CUR_MODULE_ID as u32);
        a.cmp_w_const(0, 1, self.module);
        a.b_cond(ArmCond::Ne, miss);
        a.cmp_w_const(fid, 0, self.id);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(fuel, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.cmp_w_imm(fuel, if self.pair { 2 } else { 1 });
        a.b_cond(ArmCond::Ls, miss);
        a.ldr_w(8, X_VM, VM_OFF_GLOBAL_OBJ as u32);
        a.cmp_pointer_tag(6, 0, VAL_PTAG_OBJECT);
        a.b_cond(ArmCond::Ne, miss);
        self.header(a, 6, 9, miss);
        a.test_nullish(7, 0);
        a.b_cond(ArmCond::Eq, empty);
        a.cmp_pointer_tag(7, 0, VAL_PTAG_OBJECT);
        a.b_cond(ArmCond::Ne, miss);
        a.mov_w(4, 7);
        self.tail(a, miss);
        a.sub_w(fuel, fuel, 12);
        a.mov_imm64(0, u64::from(SmallValue::NULL.0));
        a.str_w(0, 9, offset);
        a.str_w(6, 10, offset);
        a.mov_x(X_SCR2, 7);
        a.b(done);
        a.buf.bind(empty);
        a.mov_x(X_SCR2, 6);
        a.mov_imm64(0, u64::from(SmallValue::NULL.0));
        a.str_w(0, 9, offset);
        a.buf.bind(done);
        a.sub_w_imm(fuel, fuel, 1);
        a.str_w(fuel, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
    }
}

#[cfg(test)]
thread_local! {
    static APPEND_EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn short_appends_handle_aliases_cold_targets_and_fuel_pauses() {
    use super::packed::tests::run;
    let src = r#"
        function Item(id) { this.link = null; this.id = id; }
        Item.prototype.attach = function(head) {
            this.link = null;
            if (head == null) return this;
            var tail = head, next;
            while ((next = tail.link) != null) tail = next;
            tail.link = this;
            return head;
        };
        function List() { this.head = null; this.count = 0; this.total = 0; }
        List.prototype.push = function(item) {
            if (this.head == null) this.count = 0;
            this.count = this.count + 1;
            this.total = this.total + item.id;
            this.head = item.attach(this.head);
            return this;
        };
        var q = new List(), a = new Item(1), b = new Item(2), c = new Item(3);
        for (var i = 0; i < 80; i++) {
            q.head = null;
            q.push(a); q.push(b); q.push(c);
            if (q.head !== a || a.link !== b || b.link !== c || c.link !== null) throw i;
        }
        var x = new Item(4);
        q.push(x);
        print(q.total,q.count,c.link === x,x.link === null);
        q.push(b);
        print(q.head === a, a.link === b, b.link === b);
        q.head = null;
        q.push(a); q.push(a);
        print(q.head === a, a.link === a);
        var calls = 0;
        q.head = {get link(){ calls++; return null; }, set link(v){ calls++; print(v.id); }};
        q.push(c);
        print(calls, c.link === null);
        var old = Item.prototype.attach;
        Item.prototype.attach = function(head){ print('new', this.id); return head; };
        q.push(c);
        Item.prototype.attach = old;
        q.head = null;
        q.push(a);
        Object.freeze(a);
        try { q.push(b); } catch (e) { print('frozen'); }
        print(a.link, b.link);
    "#;
    APPEND_EMITTED.set(false);
    for step in [1, 2, 7, 17, 19, 53, u64::MAX] {
        assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
    }
    if super::fields::enabled()
        && [
            "IBEX_JIT_NO_ARM_LINKS",
            "IBEX_JIT_NO_FORWARD_CALL",
            "IBEX_JIT_NO_ARM_CALL",
            "IBEX_JIT_NO_ARM_ENTRY",
            "IBEX_JIT_NO_ARM_COLD",
            "IBEX_JIT_NO_STATE_METHODS",
            "IBEX_GC_STRESS",
        ]
        .iter()
        .all(|k| std::env::var_os(k).is_none())
    {
        assert!(APPEND_EMITTED.get());
    }
}

// @ref LLP 0032.003#2.1 — keep the two writes pending until both
// receivers and the child method have passed their last guard.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Selection {
    pub(super) pc: u32,
    pub(super) input: u8,
    pub(super) peer: u8,
    pub(super) regs: u16,
    module: u32,
    wrapper: u32,
    shape: u32,
    test: u16,
    store: u16,
    left: u16,
    peer_shape: u32,
    right: u16,
    choose_this: ArmCond,
    epoch: u32,
    holder_slot: u16,
    holder_is_overflow: bool,
    update: fields::BitUpdate,
}
impl Selection {
    pub(crate) fn select(
        vm: &ibex_vm::Vm,
        module: u32,
        hir: &HirFunction,
        snap: &crate::snapshot::FeedbackSnapshot,
    ) -> Option<Self> {
        use crate::snapshot::IcHint;
        hir.insts.iter().filter(|i| !i.dead).find_map(|i| {
            let HirOp::Call {
                callee,
                args,
                bc_pc,
                ..
            } = &i.op
            else {
                return None;
            };
            if args.len() != 2 {
                return None;
            }
            let HirOp::GetById { ic, .. } = hir.inst(*callee).op else {
                return None;
            };
            let IcHint::ProtoJsMethod {
                recv_shape_id: shape,
                fn_id,
                ..
            } = *snap.ic_hints.get(&ic)?
            else {
                return None;
            };
            Self::prove(vm, module, fn_id, shape, *bc_pc)
        })
    }
    fn prove(vm: &ibex_vm::Vm, module: u32, wrapper: u32, shape: u32, pc: u32) -> Option<Self> {
        use crate::arch::forward::{Conditional, conditional};
        use crate::snapshot::FeedbackSnapshot;
        let m = vm.modules.get(module as usize)?;
        let v = m.view();
        let entry = m.funcs.get(wrapper as usize)?;
        if entry.code.is_null()
            || entry.aot_fn.is_some()
            || !vm.shapes.is_valid_id(shape)
            || vm.shapes.is_dict(shape)
        {
            return None;
        }
        let Conditional {
            input,
            peer,
            test,
            store,
            left,
            peer_shape,
            right,
            choose_this,
            epoch,
            fn_id,
            holder_slot,
            holder_is_overflow,
            regs,
        } = conditional(vm, module, wrapper, shape)?;
        if !vm.shapes.is_valid_id(peer_shape)
            || vm.shapes.is_dict(peer_shape)
            || [left, right, test, store, holder_slot]
                .into_iter()
                .any(|s| s >= INLINE_SLOTS)
            || input == peer
            || regs > 255
        {
            return None;
        }
        let inner = FeedbackSnapshot::capture_live(vm, module, wrapper);
        let update = fields::BitUpdate::prove(vm, module, &v, &inner, pc, fn_id, shape)?;
        // The bit update reads and writes a single slot. The stores commute
        // and cannot change either comparison input even when peer is this.
        if store == update.field
            || [store, update.field].contains(&left)
            || peer_shape == shape && [store, update.field].contains(&right)
        {
            return None;
        }
        let regs = regs.checked_add(update.regs)?;
        let choose_this = match choose_this {
            CmpOp::Lt => ArmCond::Lt,
            CmpOp::Le => ArmCond::Le,
            CmpOp::Gt => ArmCond::Gt,
            CmpOp::Ge => ArmCond::Ge,
            _ => return None,
        };
        Some(Self {
            pc,
            input,
            peer,
            regs,
            module,
            wrapper,
            shape,
            test,
            store,
            left,
            peer_shape,
            right,
            choose_this,
            epoch,
            holder_slot,
            holder_is_overflow,
            update,
        })
    }
    pub(super) fn emit(self, a: &mut Arm64Asm<'_>, fid: u32, fuel: u32, miss: Label) {
        self.emit_charged(a, fid, fuel, 2, None, miss);
    }

    fn emit_charged(
        self,
        a: &mut Arm64Asm<'_>,
        fid: u32,
        fuel: u32,
        ticks: u32,
        append: Option<indexed::Link>,
        miss: Label,
    ) {
        use ibex_value::SmallValue;
        #[cfg(test)]
        SELECTION_EMITTED.set(true);
        let offset = |n: u16| OBJ_OFF_SLOTS as u32 + 4 * u32::from(n);
        a.cmp_w_const(fid, 0, self.wrapper);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(0, X_VM, VM_OFF_CUR_MODULE_ID as u32);
        a.cmp_w_const(0, 1, self.module);
        a.b_cond(ArmCond::Ne, miss);
        a.mov_x(X_SCR0, 6);
        a.cbz_w(X_SCR0, miss);
        a.guard_shape(
            self.shape,
            self.test.max(self.store).max(self.left) + 1,
            None,
            false,
            miss,
        );
        a.tst_write_flags(X_SCR1);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(0, X_SCR2, offset(self.test));
        let empty = a.buf.new_label();
        a.cmp_w_imm(0, SmallValue::NULL.0);
        a.b_cond(ArmCond::Eq, empty);
        a.cmp_w_imm(0, SV_UNDEFINED_BITS);
        let done = append.map(|link| {
            a.b_cond(ArmCond::Eq, empty);
            let done = a.buf.new_label();
            link.emit(a, miss, ticks);
            a.b(done);
            done
        });
        if done.is_none() {
            a.b_cond(ArmCond::Ne, miss);
        }
        a.buf.bind(empty);
        a.ldr_w(0, X_VM, VM_OFF_GLOBAL_OBJ as u32);
        a.cmp_w(0, 6);
        a.b_cond(ArmCond::Eq, miss);
        a.ldr_w(0, X_VM, VM_OFF_PROTO_MUTATION_EPOCH as u32);
        a.cmp_w_const(0, 1, self.epoch);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(fuel, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.cmp_w_imm(fuel, ticks);
        a.b_cond(ArmCond::Ls, miss);
        a.cmp_pointer_tag(7, 0, VAL_PTAG_OBJECT);
        a.b_cond(ArmCond::Ne, miss);
        a.cbz_w(7, miss);
        a.and_w_low_three(0, 7);
        a.cbnz_w(0, miss);
        a.ldr_w(0, X_VM, VM_OFF_NURSERY_START as u32);
        a.ldr_w(1, X_VM, VM_OFF_NURSERY_SIZE as u32);
        a.sub_w(2, 6, 0);
        a.sub_w(3, 7, 0);
        a.cmp_w(2, 1);
        a.ccmp_w(3, 1, 2, ArmCond::Cs);
        a.b_cond(ArmCond::Cc, miss);
        load_child(
            a,
            self.holder_is_overflow,
            self.holder_slot,
            self.module,
            miss,
        );
        a.ldr_w(1, X_SCR2, offset(self.left));
        a.mov_x(X_SCR0, 8);
        a.cbz_w(8, miss);
        a.guard_shape(self.peer_shape, self.right + 1, None, false, miss);
        a.ldr_w(2, X_SCR2, offset(self.right));
        for r in [1, 2] {
            a.and_w_low_three(0, r);
            a.cmp_w_imm(0, SV_TAG_SMI);
            a.b_cond(ArmCond::Ne, miss);
        }
        let yes = a.buf.new_label();
        a.cmp_w(1, 2);
        a.b_cond(self.choose_this, yes);
        let chosen = a.buf.new_label();
        a.b(chosen);
        a.buf.bind(yes);
        a.mov_x(8, 6);
        a.buf.bind(chosen);
        // Reserve the outer ticks locally. The child publishes all ticks
        // only after its own target and operand guards succeed.
        a.sub_w_imm(fuel, fuel, ticks - 1);
        self.update.emit(a, 3, fuel, miss);
        a.str_w(7, 0, offset(self.store));
        a.mov_x(X_SCR2, 8);
        if let Some(done) = done {
            a.buf.bind(done);
        }
    }
}

#[cfg(test)]
thread_local! {
    static SELECTION_EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn conditional_updates_preserve_saved_methods_and_fuel() {
    use super::packed::tests::run;
    // The global declarations sort by name. Put mask in overflow storage.
    let mut src: String = (0..70).map(|n| format!("var a{n}={n};")).collect();
    src.push_str(r#"
var mask=4;
function Node(rank){this.rank=rank;this.flags=0;this.next=null;}
Node.prototype.toggle=function(){this.flags=this.flags^mask;};
Node.prototype.insert=function(other,item){
    if(this.next==null){
        this.next=item;
        this.toggle();
        if(this.rank>other.rank)return this;
    }else{
        this.next=item;
    }
    return other;
};
function Group(node,other){this.nodes=[node];this.count=0;this.last=null;this.other=other;}
Group.prototype.send=function(item){
    var node=this.nodes[item.index];
    if(node==null)return node;
    this.count++;
    item.prev=null;
    item.owner=this.last;
    return node.insert(this.other,item);
};
var node=new Node(3),other=new Node(1),item={index:0,prev:null,owner:null},bag=new Group(node,other);
for(var i=0;i<80;i++){
    node.next=null;
    if(bag.send(item)!==node || node.next!==item || node.flags!==((i%2===0)?4:0))throw 1;
    if(bag.send(item)!==other || node.next!==item)throw 2;
}
node.next=undefined;
bag.other=node;
print(bag.send(item)===node,node.next===item,node.flags);
node.next=null;
bag.other=other;
var calls=0;
Node.prototype.toggle=function(){calls++;print(this.next===item);};
print(bag.send(item)===node,calls);
node.next=null;
Object.defineProperty(bag,'other',{get(){
    calls++; Node.prototype.insert=function(){return null;};return other;
}});
print(bag.send(item)===node,calls,node.next===item,node.flags);
print(bag.send(item)===null,calls,node.flags);
"#);
    SELECTION_EMITTED.set(false);
    for step in [1, 2, 3, 7, 19, 23, 53, u64::MAX] {
        assert_eq!(run(&src, step, false), run(&src, step, true), "step {step}");
    }
    if super::fields::enabled()
        && [
            "IBEX_JIT_NO_CONDITIONAL_UPDATE",
            "IBEX_JIT_NO_FORWARD_CALL",
            "IBEX_JIT_NO_ARM_CALL",
            "IBEX_JIT_NO_ARM_ENTRY",
            "IBEX_JIT_NO_ARM_COLD",
            "IBEX_JIT_NO_STATE_METHODS",
            "IBEX_GC_STRESS",
        ]
        .iter()
        .all(|k| std::env::var_os(k).is_none())
    {
        assert!(SELECTION_EMITTED.get());
    }
}

fn load_child(a: &mut Arm64Asm<'_>, overflow: bool, slot: u16, module: u32, miss: Label) {
    // Reload the direct holder's method before committing the receiver write.
    a.ldr_w(0, X_SCR2, OBJ_OFF_PROTO as u32);
    a.cbz_w(0, miss);
    a.add_x(0, X_CAGE, 0);
    a.ldrb_w(1, 0, 0);
    a.cmp_w_imm(1, CELL_OBJECT as u32);
    a.b_cond(ArmCond::Ne, miss);
    let base = if overflow {
        a.ldr_w(0, 0, OBJ_OFF_OVERFLOW as u32);
        a.cbz_w(0, miss);
        a.add_x(0, X_CAGE, 0);
        a.ldr_w(1, 0, SVA_OFF_LEN as u32);
        SVA_OFF_DATA
    } else {
        a.ldrh_w(1, 0, 2);
        OBJ_OFF_SLOTS
    };
    a.cmp_w_imm(1, slot as u32);
    a.b_cond(ArmCond::Ls, miss);
    a.ldr_w(0, 0, base as u32 + 4 * slot as u32);
    a.cbz_w(0, miss);
    a.and_w_low_three(1, 0);
    a.cbnz_w(1, miss);
    a.add_x(0, X_CAGE, 0);
    a.ldrb_w(1, 0, 0);
    a.cmp_w_imm(1, CELL_CLOSURE as u32);
    a.b_cond(ArmCond::Ne, miss);
    a.ldr_w(1, 0, CL_OFF_MOD_ID as u32);
    a.cmp_w_const(1, 2, module);
    a.b_cond(ArmCond::Ne, miss);
    a.ldr_w(3, 0, 4);
}
