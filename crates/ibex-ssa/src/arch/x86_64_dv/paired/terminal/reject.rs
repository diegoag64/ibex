//! @ref LLP 0032.002#2.4 — a lookup hit can fail the following paired type tests.
use super::*;
mod strings;
use ibex_bc::decode::{DecodedOp as Op, decode_all, distinct_inline_caches};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Reject {
    pub(super) target: u16,
    pub(in super::super) field: u16,
    pub(super) id: u32,
    pub(super) regs: u16,
    warmed: bool,
    pub(crate) strings: Option<strings::Strings>,
}

pub(crate) fn select(vm: &Vm, module: u32, h: &HirFunction, lir: &LirFunction) -> Option<Reject> {
    let plan = super::select(h, lir)?;
    let shape = plan.lookup.1.lookup_shape()?;
    if !plan.lookup.1.returns_item() || std::env::var_os("IBEX_JIT_NO_LOOKUP_REJECT").is_some() {
        return None;
    }
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let code = v.function_code(&v.function_meta(h.fn_id)?)?;
    let decoded = decode_all(code).ok()?;
    if !distinct_inline_caches(code, &decoded) {
        return None;
    }
    // A cold read need not have populated its module atom cache. Probe
    // existing string atoms only, with the same bytes as resolve_mod_atom.
    let key_for = |atom: u16| {
        let key = *m.mod_str_atoms.get(atom as usize)?;
        if key != u32::MAX {
            return Some(key);
        }
        let entry = v.string_entry(u32::from(atom))?;
        if entry.is_two_byte {
            return None;
        }
        vm.roots.atoms.lookup(core::str::from_utf8(entry.raw).ok()?)
    };
    let slot_for = |shape, atom: u16| {
        let key = key_for(atom)?;
        if key == u32::MAX || !vm.shapes.is_valid_id(shape) || vm.shapes.is_dict(shape) {
            return None;
        }
        let prop = vm.shapes.lookup(shape, key)?;
        (prop.attrs & ibex_vm::shape::PROP_ACCESSOR == 0).then_some(u16::try_from(prop.slot).ok()?)
    };
    let global = |atom| slot_for(plan.shape, atom)?.checked_sub(plan.cap);
    let entry = h.blocks.first()?;
    let input = live(h, entry).next()?.val;
    let branch = &h.blocks[Branch::select(entry)?.no];
    let found = &h.blocks[Branch::select(branch)?.no];
    let mut path = live(h, found);
    // On a warmed edge HIR can already contain the checked global load
    // and own field. Resolve the same live slots for both representations.
    fn binding<'a>(
        path: &mut impl Iterator<Item = &'a HirInst>,
        shape: u32,
        decoded: &[ibex_bc::decode::DecodedInst],
        pc: u32,
        global: impl Fn(u16) -> Option<u16>,
    ) -> Option<(u16, ValId, bool)> {
        let get = path.next()?;
        if let GetGlobalById { atom, .. } = get.op {
            return Some((atom, get.val, false));
        }
        let Op::GetGlobalById { atom, .. } = decoded.iter().find(|x| x.pc == pc as usize)?.op
        else {
            return None;
        };
        let guard = path.next()?;
        let read = path.next()?;
        if !matches!(get.op, LoadGlobal)
            || !matches!(guard.op,GuardObjShape{val,shape_id,..} if val==get.val && shape_id==shape)
            || !matches!(read.op,LoadObjOverflowSlot{obj,ov_slot,..} if obj==guard.val && ov_slot==global(atom)?)
        {
            return None;
        }
        Some((atom, read.val, true))
    }
    let (atom, target_val, mut warmed) =
        binding(&mut path, plan.shape, &decoded, found.bc_pc, global)?;
    let target = global(atom)?;
    let target_key = key_for(atom)?;
    let first = path.next()?;
    let (read, obj, field) = match first.op {
        GetById { obj, atom, .. } => (first, obj, slot_for(shape, atom)?),
        GuardObjShape {
            val,
            shape_id,
            min_inline_cap,
            ..
        } if shape_id == shape && min_inline_cap <= 4 => {
            let read = path.next()?;
            let LoadObjSlot { obj, slot } = read.op else {
                return None;
            };
            if obj != first.val {
                return None;
            }
            warmed = true;
            (read, val, slot)
        }
        _ => return None,
    };
    let undef = path.next()?;
    let call = path.next()?;
    if !found.params.is_empty()
        || field >= 4
        || obj != plan.lookup.1.result
        || path.next().is_some()
        || !matches!(undef.op, ConstTagged(VAL_ETAG_UNDEFINED))
        || !matches!(&call.op, Call { callee, this_val, args, .. }
            if *callee == target_val && *this_val == undef.val && args == &[input, read.val])
        || !matches!(found.term, Terminator::Return(r) if r == call.val)
    {
        return None;
    }
    let id =
        crate::arch::x86_64_baseline::access::pairs::global_closure_id(vm, module, target_key)?;
    let f = m.funcs.get(id as usize)?;
    let meta = v.function_meta(id)?;
    if f.flags != 0
        || f.aot_fn.is_some()
        || f.num_params != 2
        || meta.exc_count != 0
        || meta.code_len > 256
        || id > (i32::MAX as u32 - FM_OFF_CODE as u32) / SIZE_FUNC_EXEC_META as u32
    {
        return None;
    }
    // A cold callback can lack an installed body. Confirm its bytecode
    // without publishing anything. Check publication or terminal warmup at runtime.
    if f.code.is_null() {
        ibex_bc::verify::verify_function(&v, id).ok()?;
    }
    let bytes = v.function_code(&meta)?;
    let ops = decode_all(bytes).ok()?;
    if !distinct_inline_caches(bytes, &ops) {
        return None;
    }
    // The first instance test succeeds and falls through. The second
    // sees a primitive and must jump forward to a literal false return.
    let mut pc = 0;
    for lhs in 0..2 {
        let get = ops.get(pc)?;
        let Op::GetGlobalById { dst: rhs, atom, .. } = get.op else {
            return None;
        };
        let Op::InstanceOf {
            dst,
            lhs: arg,
            rhs: ctor,
        } = ops.get(pc + 1)?.op
        else {
            return None;
        };
        let Op::JFalse { cond, target } = ops.get(pc + 2)?.op else {
            return None;
        };
        if rhs < 2
            || dst < 2
            || ctor != rhs
            || arg != lhs
            || cond != dst
            || global(atom)? != plan.ctor
        {
            return None;
        }
        pc += 3;
        if lhs == 1 {
            if target < ops.get(pc)?.pc {
                return None;
            }
            let end = ops.iter().position(|op| op.pc == target)?;
            let Op::LoadFalse(reg) = ops[end].op else {
                return None;
            };
            if ops.get(end + 1)?.op != Op::Ret(reg) {
                return None;
            }
        }
    }
    let numeric = || {
        let miss = &h.blocks[Branch::select(branch)?.yes];
        let yes = &h.blocks[Branch::select(miss)?.yes];
        let mut path = live(h, yes);
        let (atom, target_val, _) = binding(&mut path, plan.shape, &decoded, yes.bc_pc, global)?;
        let undef = path.next()?;
        let call = path.next()?;
        let right = live(h, entry).nth(1)?.val;
        if !yes.params.is_empty()
            || path.next().is_some()
            || !matches!(undef.op, ConstTagged(VAL_ETAG_UNDEFINED))
            || !matches!(&call.op,Call{callee,this_val,args,..} if *callee==target_val && *this_val==undef.val && args==&[input,right])
            || !matches!(yes.term,Terminator::Return(v) if v==call.val)
        {
            return None;
        }
        global(atom)
    };
    let strings = strings::select(vm, module, &plan, &ops, global, key_for, numeric());
    if warmed && strings.is_none() {
        return None;
    }
    Some(Reject {
        field,
        target,
        id,
        regs: f.num_regs,
        strings,
        warmed,
    })
}

impl Reject {
    fn check_callback(self, a: &mut X64Asm<'_>, miss: Label) {
        if self.warmed {
            self.check_terminal(a, miss);
        } else {
            a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_FNS as i32);
            self.check_entry(a, miss);
        }
    }

    // @ref LLP 0032.002#2.4 — SCR1 holds the live JIT table. The callback
    // can finish warming up in the interpreter after a cold lookup was compiled.
    pub(super) fn check_entry(self, a: &mut X64Asm<'_>, miss: Label) {
        a.mov_rm64(SCR0, SCR1, self.id as i32 * 8);
        a.test_rr(SCR0, SCR0);
        if std::env::var_os("IBEX_JIT_NO_LATE_CALLBACK").is_some() {
            a.jcc(Cc::E, miss);
            return;
        }
        let ready = a.buf.new_label();
        a.jcc(Cc::Ne, ready);
        self.check_terminal(a, miss);
        a.buf.bind(ready);
    }

    fn check_terminal(self, a: &mut X64Asm<'_>, miss: Label) {
        a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_HOTNESS as i32);
        a.test_rr(SCR1, SCR1);
        a.jcc(Cc::E, miss);
        a.movzx_rm16(SCR0, SCR1, self.id as i32 * 2);
        a.cmp32_ri(SCR0, 0xffff);
        a.jcc(Cc::Ne, miss);
        a.mov_rm64(SCR1, R_VM, VM_OFF_FUNCS as i32);
        a.mov_rm64(
            SCR0,
            SCR1,
            self.id as i32 * SIZE_FUNC_EXEC_META as i32 + FM_OFF_CODE as i32,
        );
        a.test_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
    }

    pub(super) fn emit(
        self,
        e: &mut X64Emitter<'_>,
        plan: &Plan,
        recursive: Method,
        left: ValId,
        (restore, hit, numeric): (Label, Label, Option<Label>),
    ) {
        let mut a = X64Asm::new(&mut e.buf);
        // SCR1 is the checked list node. Both its item and its key passed
        // the ordinary four-slot layout checks before comparing the key.
        a.mov_rm32_sib(SCR1, R_CAGE, SCR1, 1, OBJ_OFF_SLOTS as i32);
        a.mov_rm32_sib(
            SCR1,
            R_CAGE,
            SCR1,
            1,
            OBJ_OFF_SLOTS as i32 + 4 * i32::from(self.field),
        );
        let tag = if self.strings.is_some() {
            a.mov32_rr(SCR2, SCR1);
            SCR2
        } else {
            SCR1
        };
        a.and32_ri(tag, SV_TAG_MASK);
        a.cmp32_ri(tag, SV_TAG_STRING as i32);
        a.jcc(Cc::Ne, restore);
        let done = a.buf.new_label();
        if let Some(strings) = self.strings {
            strings.emit(e, left, self, plan, recursive, (restore, done, numeric));
        }
        let miss = if self.warmed {
            X64Asm::new(&mut e.buf).jmp(restore);
            None
        } else {
            let mut a = X64Asm::new(&mut e.buf);
            // The bind path reserves five calls. A hit spends only the
            // recursive entry, lookup, callback and one backedge per item.
            a.sub_ri32(Gpr::Rdi, 2);
            a.movq_xmm_gpr(F_SCR0, Gpr::Rdi);
            a.movq_gpr_xmm(Gpr::Rdi, F_SCR1);
            for (index, id) in [(plan.lookup.0, plan.lookup.1.id), (self.target, self.id)] {
                a.mov_rm32_sib(SCR0, R_CAGE, Gpr::Rdi, 1, slot(index));
                a.test32_ri(SCR0, SV_TAG_MASK);
                a.jcc(Cc::Ne, restore);
                a.test32_rr(SCR0, SCR0);
                a.jcc(Cc::E, restore);
                guard_known_closure(&mut a, id, restore);
            }
            // The constructor's inherited hook was checked at entry. The
            // callback tests the same constructor on both live arguments.
            a.mov_rm32_sib(SCR2, R_CAGE, Gpr::Rdi, 1, slot(plan.ctor));
            e.load_gp(SCR0, left);
            let mut a = X64Asm::new(&mut e.buf);
            let miss = InstanceSite::emit(
                &[plan.instance],
                &mut a,
                plan.instance.result,
                restore,
                restore,
            )
            .unwrap();
            a.cmp32_mi(R_VM, VM_OFF_JIT_DEPTH as i32, C_AOT_MAX_DEPTH as i32 - 1);
            a.jcc(Cc::Ae, restore);
            a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_FNS as i32);
            a.mov_rm64(SCR0, SCR1, plan.lookup.1.id as i32 * 8);
            a.test_rr(SCR0, SCR0);
            a.jcc(Cc::E, restore);
            self.check_entry(&mut a, restore);
            frame_space(
                &mut a,
                recursive,
                1,
                self.regs.max(plan.lookup.1.regs),
                restore,
            );
            Some(miss)
        };
        let mut a = X64Asm::new(&mut e.buf);
        a.buf.bind(done);
        a.movq_gpr_xmm(SCR1, F_SCR0);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.cmp32_rr(SCR0, SCR1);
        a.jcc(Cc::Be, restore);
        a.sub32_rr(SCR0, SCR1);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        a.mov_ri64(SCR0, VAL_ETAG_FALSE);
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
        a.xor32_rr(SCR0, SCR0);
        a.jmp(hit);
        if let Some(miss) = miss {
            a.buf.bind(miss);
        }
    }
}
