//! @ref LLP 0032.003#2.3 — a filtered walk can visit one field and retain the other.
use super::*;

pub(super) struct Pair {
    shape: u32,
    single: Option<u32>,
    argument: u8,
    source: u8,
    method: u8,
    call: forward::ObjectSlot,
    key: u8,
    value: u8,
    save: u8,
    strings: [i32; 2],
}

pub(super) fn select(
    (vm, module, id): (&Vm, u32, u32),
    code: &[DecodedInst],
    start: usize,
    visitor: &ascii::Visitor,
) -> Option<Pair> {
    use Op::*;
    if std::env::var_os("IBEX_JIT_NO_PAIR_WALK").is_some()
        || code.iter().any(|d| matches!(d.op, NewRestArray { .. }))
    {
        return None;
    }
    // Require the whole loop. The switch extracts one of two named
    // fields. Only its default arm may invoke the visitor.
    let [
        keys,
        length,
        zero,
        less,
        out,
        get,
        has,
        absent,
        copy,
        check,
        skip,
        read,
        null,
        a,
        eq_a,
        b,
        eq_b,
        other,
        first,
        after_a,
        second,
        after_b,
        visit,
        back,
        exit,
        ..,
    ] = code.get(start..)?
    else {
        return None;
    };
    let CallBuiltin {
        dst: array,
        base: argument,
        bid,
        argc: 1,
    } = keys.op
    else {
        return None;
    };
    let GetLength { dst: len, obj } = length.op else {
        return None;
    };
    let LoadZero(i) = zero.op else { return None };
    let GetByVal {
        dst: item,
        obj: arr,
        key: index,
    } = get.op
    else {
        return None;
    };
    let In {
        dst: tmp,
        obj: rec,
        key: k,
    } = has.op
    else {
        return None;
    };
    let Mov { dst: key, src } = copy.op else {
        return None;
    };
    let CallProp2 {
        dst,
        obj: method,
        a0: source,
        a1,
        ic,
        ..
    } = check.op
    else {
        return None;
    };
    let GetByVal {
        dst: value,
        obj: base,
        key: prop,
    } = read.op
    else {
        return None;
    };
    let LoadStr { dst: left, sid: x } = a.op else {
        return None;
    };
    let LoadStr { dst: right, sid: y } = b.op else {
        return None;
    };
    let Mov { dst: one, src: v1 } = first.op else {
        return None;
    };
    let Mov { dst: two, src: v2 } = second.op else {
        return None;
    };
    let Call3 {
        dst: result,
        callee,
        a0: output,
        a1: name,
        a2: data,
    } = visit.op
    else {
        return None;
    };
    if bid != BuiltinId::ForInKeys as u16
        || obj != array
        || arr != array
        || index != i
        || less.op
            != (JLessN {
                a: i,
                b: len,
                target: get.pc,
            })
        || out.op != (Jmp { target: exit.pc })
        || rec != argument
        || k != item
        || src != item
        || a1 != key
        || dst != item
        || absent.op
            != (JFalse {
                cond: tmp,
                target: back.pc,
            })
        || skip.op
            != (JFalse {
                cond: item,
                target: back.pc,
            })
        || base != source
        || prop != key
        || null.op
            != (JNullish {
                cond: value,
                target: back.pc,
            })
        || left != tmp
        || right != tmp
        || eq_a.op
            != (JStrictEq {
                a: key,
                b: tmp,
                target: first.pc,
            })
        || eq_b.op
            != (JStrictEq {
                a: key,
                b: tmp,
                target: second.pc,
            })
        || other.op != (Jmp { target: visit.pc })
        || v1 != value
        || v2 != value
        || after_a.op != (Jmp { target: back.pc })
        || after_b.op != after_a.op
        || result != tmp
        || name != key
        || data != value
        || back.op
            != (IncAndJLessN {
                ra: i,
                rb: len,
                target: get.pc,
            })
    {
        return None;
    }

    let view = vm.modules.get(module as usize)?.view();
    // The extracted value is the last store before the final increment.
    // It may replace an input, but no temporary may alias either one.
    let mut temps = RegSet::EMPTY;
    for r in [array, len, i, item, tmp, key, value] {
        temps.insert(r);
    }
    if temps.len() != 7
        || [argument, source, method, callee, output, one, two]
            .iter()
            .any(|r| temps.contains(*r))
        || !ibex_aot::analyze::analyze_function(&view, id)
            .ok()?
            .live_in_at_pc(exit.pc)
            .intersect(temps)
            .is_empty()
    {
        return None;
    }
    let literal = |sid| {
        let s = view.string_entry(sid)?;
        if s.raw.len() > 128 {
            return None;
        }
        view.string_to_rust(sid).filter(|s| s.is_ascii())
    };
    let case = literal(u32::try_from(visitor.case_offset()).ok()? / 4)?;
    let names = [literal(x)?, literal(y)?];
    if names.contains(&case) {
        return None;
    }
    let call = forward::ObjectSlot::prototype(vm, module, id, ic, BuiltinId::FunctionCall)?;
    let disp = |sid: u32| i32::try_from(sid.checked_mul(4)?).ok();
    let strings = [disp(x)?, disp(y)?];
    vm.caches.for_in_cache.iter().find_map(|e| {
        let shape = e.shape_id;
        if e.count != 2 || !vm.shapes.is_valid_id(shape) || vm.shapes.is_dict(shape) {
            return None;
        }
        let cache = vm.shapes.get(shape).enum_cache.as_ref()?;
        let &[(attr, 0), (child, 1)] = cache.str_keys.as_ref() else {
            return None;
        };
        if !cache.all_default_assignable
            || !cache.sym_keys.is_empty()
            || vm.roots.atoms.get_str(attr) != case
        {
            return None;
        }
        let pos = names
            .iter()
            .position(|name| vm.roots.atoms.get_str(child) == name)?;
        // The extracted field alone has no backedge or visitor. Only
        // predict an existing default transition from the ordinary root.
        let single = vm
            .shapes
            .get(vm.shapes.root_shape_id())
            .transitions
            .as_slice()
            .iter()
            .find_map(|&(atom, attrs, next)| {
                (atom == child && attrs == ibex_vm::shape::PROP_DEFAULT).then_some(next)
            });
        Some(Pair {
            shape,
            single,
            argument,
            source,
            method,
            call,
            key,
            value,
            save: [one, two][pos],
            strings,
        })
    })
}

impl Pair {
    pub(super) fn emit(
        &self,
        a: &mut X64Asm<'_>,
        visitor: &ascii::Visitor,
        completed: Label,
    ) -> Option<()> {
        const {
            assert!(INLINE_REGS >= 12);
        }
        let miss = a.buf.new_label();
        a.cmp32_mi(R_VM, VM_OFF_GC_STRESS as i32, 0);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 5);
        a.jcc(Cc::Be, miss);
        a.mov_rm64(SCR0, REGS, offset(self.method));
        key_scan::guard_ownership(a, self.call, miss);
        a.mov_rm64(SCR0, REGS, offset(self.source));
        a.cmp_rm64(SCR0, REGS, offset(self.argument));
        a.jcc(Cc::Ne, miss);
        forward::untag_object(a, miss);
        a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.cmp32_ri(SCR1, CELL_OBJECT as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, OBJ_OFF_PROTO as i32);
        a.mov_rm32(SCR2, R_VM, VM_OFF_OBJECT_PROTO as i32);
        a.cmp32_rr(SCR1, SCR2);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(
            SCR1,
            R_VM,
            core::mem::offset_of!(ibex_vm::abi::VmState, for_in_clean_epoch) as i32,
        );
        a.mov_rm32(SCR2, R_VM, VM_OFF_PROTO_EPOCH as i32);
        a.cmp32_rr(SCR1, SCR2);
        a.jcc(Cc::Ne, miss);
        a.mov_rm64(Gpr::R10, R_VM, VM_OFF_MOD_STRINGS as i32);
        for disp in self.strings {
            a.cmp32_mi(Gpr::R10, disp, 0);
            a.jcc(Cc::E, miss);
        }
        if let Some(shape) = self.single {
            let pair = a.buf.new_label();
            forward::ObjectSlot { shape, slot: 0 }.guard(a, pair);
            load_field(a, 0, miss);
            a.mov_mr64(REGS, offset(self.save), SCR0);
            a.jmp(completed);
            a.buf.bind(pair);
        }
        forward::ObjectSlot {
            shape: self.shape,
            slot: 1,
        }
        .guard(a, miss);
        a.mov_rm32(Gpr::R9, Gpr::R10, visitor.case_offset());
        a.test32_rr(Gpr::R9, Gpr::R9);
        a.jcc(Cc::E, miss);
        a.mov_ri64(SCR1, VAL_PTAG_STRING);
        a.or_rr(Gpr::R9, SCR1);
        a.mov_rm32_sib(Gpr::R8, R_CAGE, SCR0, 1, OBJ_OFF_SLOTS as i32);
        load_field(a, 1, miss);
        a.mov_mr64(Gpr::Rsp, 72, SCR0);
        a.mov32_rr(SCR0, Gpr::R8);
        a.and32_ri(SCR0, SV_TAG_MASK);
        a.cmp32_ri(SCR0, SV_TAG_STRING as i32);
        a.jcc(Cc::Ne, miss);
        a.and32_ri(Gpr::R8, !SV_TAG_MASK);
        a.mov_ri64(SCR1, VAL_PTAG_STRING);
        a.or_rr(Gpr::R8, SCR1);
        // Keep the original frame ready for replay. The visitor's outgoing
        // arguments and saved writer occupy only the first nine scratch slots.
        for (reg, slot) in [(self.key, 80), (self.value, 88)] {
            a.mov_rm64(SCR0, REGS, offset(reg));
            a.mov_mr64(Gpr::Rsp, slot, SCR0);
        }
        a.mov_mr64(REGS, offset(self.key), Gpr::R9);
        a.mov_mr64(REGS, offset(self.value), Gpr::R8);
        let restore = a.buf.new_label();
        visitor.emit(a, restore)?;
        // The only effect was a noncollecting array push. No getter, mutation
        // of the record or prototype change can intervene before extraction.
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.mov_rm64(SCR0, Gpr::Rsp, 72);
        a.mov_mr64(REGS, offset(self.save), SCR0);
        a.jmp(completed);
        a.buf.bind(restore);
        for (reg, slot) in [(self.key, 80), (self.value, 88)] {
            a.mov_rm64(SCR0, Gpr::Rsp, slot);
            a.mov_mr64(REGS, offset(reg), SCR0);
        }
        a.buf.bind(miss);
        Some(())
    }
}

fn load_field(a: &mut X64Asm<'_>, slot: i32, miss: Label) {
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_SLOTS as i32 + slot * 4);
    a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
    a.jcc(Cc::E, miss);
    call_vm_stub(a, JitStubId::UnpackSv, SCR1);
    for tag in [VAL_ETAG_NULL, VAL_ETAG_UNDEFINED] {
        a.mov_ri64(SCR1, tag);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::E, miss);
    }
}
