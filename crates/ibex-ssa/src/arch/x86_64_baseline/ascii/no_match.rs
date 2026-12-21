//! @ref LLP 0032.002#2.4 — a failed ASCII class search returns the input.
use super::*;
use core::mem::offset_of;
use ibex_vm::abi::{RegExpFastEntry, VmState};

pub(in super::super) struct Search {
    capture: u8,
    index: Option<u16>,
    empty: i32,
    method: forward::ObjectSlot,
}

pub(in super::super) fn child(vm: &Vm, module: u32, id: u32) -> Option<(u16, Search)> {
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let meta = view.function_meta(id)?;
    let f = m.funcs.get(id as usize)?;
    if f.code.is_null() || f.aot_fn.is_some() || meta.code_len > 512 || meta.num_regs == 0 {
        return None;
    }
    let body = decode_all(view.function_code(&meta)?).ok()?;
    Some((meta.num_regs, select(vm, module, id, &body)?))
}

// Follow the string path to a captured pattern or an indexed read from a
// captured array. Only a null result can use the existing return.
pub(super) fn select(vm: &Vm, module: u32, id: u32, code: &[DecodedInst]) -> Option<Search> {
    use Op::*;
    use ibex_bc::spec::{TYPEOF_TAG_NEGATE, TYPEOF_TAG_STRING};
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let meta = v.function_meta(id)?;
    let bytes = v.function_code(&meta)?;
    if code.first()?.pc != 0
        || code.last()?.pc + code.last()?.len != bytes.len()
        || vm.profiler.is_some()
        || !ordinary_frame(&meta)
        || meta.num_params != 1
        || std::env::var_os("IBEX_JIT_NO_TEXT_TEST").is_some()
        || !ibex_bc::decode::distinct_inline_caches(bytes, code)
    {
        return None;
    }
    let GetUpval {
        dst: binding,
        idx: capture,
    } = code.first()?.op
    else {
        return None;
    };
    if binding == 0 {
        return None;
    }
    let mut i = 1;
    while let JTypeOf {
        src: 0,
        tag,
        target,
    } = code.get(i)?.op
    {
        if i > 16 || target <= code[i].pc {
            return None;
        }
        i = if (tag & !TYPEOF_TAG_NEGATE == TYPEOF_TAG_STRING) != (tag & TYPEOF_TAG_NEGATE != 0) {
            code.binary_search_by_key(&target, |d| d.pc).ok()?
        } else {
            i + 1
        };
    }
    let [load, add, tail @ ..] = code.get(i..)? else {
        return None;
    };
    let LoadStr { dst: tmp, sid } = load.op else {
        return None;
    };
    let Add { dst: 0, a, b: 0 } = add.op else {
        return None;
    };
    // @ref LLP 0032.002#2.4 — copied patterns use the live capture directly.
    let (rx, index, tail) = match tail {
        [get, rest @ ..]
            if let GetByIdx { obj, dst, idx } = get.op
                && obj == binding =>
        {
            (dst, Some(idx), rest)
        }
        _ => (binding, None, tail),
    };
    let [call, test, ..] = tail else {
        return None;
    };
    let CallProp1 {
        obj: receiver,
        dst: result,
        atom,
        ic,
        a0: 0,
    } = call.op
    else {
        return None;
    };
    let JFalse { cond, target } = test.op else {
        return None;
    };
    if [0, binding].contains(&tmp)
        || tmp != a
        || !v.string_entry(sid)?.raw.is_empty()
        || rx == 0
        || rx != receiver
        || result == 0
        || cond != result
        || target <= test.pc
        || code[code.binary_search_by_key(&target, |d| d.pc).ok()?].op != Ret(0)
        || v.string_to_rust(u32::from(atom))? != "exec"
    {
        return None;
    }
    let method = forward::ObjectSlot::prototype(vm, module, id, ic, BuiltinId::RegExpExec)?;
    Some(Search {
        capture,
        index,
        method,
        empty: i32::try_from(sid.checked_mul(4)?).ok()?,
    })
}

impl Search {
    // SCR0 is a verified closure offset. No safepoint or heap mutation.
    pub(in super::super) fn emit(&self, a: &mut X64Asm<'_>, src: u8, miss: Label, fuel: Label) {
        const {
            assert!(SV_TAG_OBJECT == 0 && size_of::<RegExpFastEntry>() == 32);
        }
        a.mov_rm32_sib(
            SCR0,
            R_CAGE,
            SCR0,
            1,
            (CL_OFF_UPVALS + usize::from(self.capture) * 4) as i32,
        );
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        if let Some(index) = self.index {
            region::constant_small_value(a, index, miss);
            a.test32_ri(SCR0, SV_TAG_MASK);
            a.jcc(Cc::Ne, miss);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
        }
        a.lea_sib(Gpr::R10, R_CAGE, SCR0, 1, 0);
        let rx = Gpr::R10;
        a.movzx_rm8(SCR1, rx, 0);
        a.cmp32_ri(SCR1, CELL_REGEXP as i32);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi(rx, REGEXP_OFF_PROPS as i32, 0);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR0, R_VM, VM_OFF_REGEXP_PROTO as i32);
        a.mov_rm32(SCR1, rx, REGEXP_OFF_PROTO as i32);
        a.cmp32_rr(SCR1, SCR0);
        a.jcc(Cc::Ne, miss);
        self.method.read(a, miss);
        guard_native_fn(a, BuiltinId::RegExpExec as u32, miss);

        // Mirror the non-global, non-sticky RegExp.exec fast path. A
        // non-integer lastIndex can invoke the program even on a miss.
        a.mov_rm32(SCR1, rx, offset_of!(ibex_heap::RegExpCell, flags) as i32);
        a.test32_ri(SCR1, 33);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR1, rx, REGEXP_OFF_LAST_INDEX as i32);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_ri64(SCR0, u64::MAX);
        a.cmp_rm64(SCR0, R_VM, VM_OFF_FUEL_REMAINING_U64 as i32);
        a.jcc(Cc::Ne, fuel);
        a.mov_rm64(SCR0, R_VM, VM_OFF_MOD_STRINGS as i32);
        a.cmp32_mi(SCR0, self.empty, 0);
        a.jcc(Cc::E, miss);
        a.mov_rm32(SCR0, rx, 4);
        a.mov_rm32(SCR1, R_VM, offset_of!(VmState, num_regexp_fast) as i32);
        a.cmp32_rr(SCR0, SCR1);
        a.jcc(Cc::Ae, miss);
        a.mov_rm64(SCR1, R_VM, offset_of!(VmState, regexp_fast) as i32);
        a.shl_imm(SCR0, 5);
        a.add_rr(SCR0, SCR1);
        a.movzx_rm16(SCR1, SCR0, offset_of!(RegExpFastEntry, kind) as i32);
        a.cmp32_ri(SCR1, 1);
        a.jcc(Cc::Ne, miss);
        // @ref LLP 0007.018#2.4 — a mask alone cannot prove the miss cost.
        a.movzx_rm16(SCR1, SCR0, offset_of!(RegExpFastEntry, flat_replace) as i32);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, miss);
        a.mov_rr(Gpr::R9, SCR0);

        a.mov_rm64(SCR0, REGS, offset(src));
        check_tag(a, VAL_PTAG_STRING);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR0, SCR0);
        a.lea_sib(SCR3, R_CAGE, SCR0, 1, 0);
        a.mov_rm32(SCR1, SCR3, 0);
        a.and32_ri(SCR1, 0xff | C_FLAG_TWO_BYTE);
        a.cmp32_ri(SCR1, CELL_STRING_INLINE as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR2, SCR3, 4);
        a.cmp32_ri(SCR2, 65536);
        a.jcc(Cc::A, miss);
        // Keep both halves in registers. A register bit test wraps its
        // index modulo 64 after the comparison selects the right half.
        a.mov_rm64(
            Gpr::R8,
            Gpr::R9,
            offset_of!(RegExpFastEntry, mask_lo) as i32,
        );
        a.mov_rm64(
            Gpr::R9,
            Gpr::R9,
            offset_of!(RegExpFastEntry, mask_hi) as i32,
        );
        let next = a.buf.new_label();
        let done = a.buf.new_label();
        a.test32_rr(SCR2, SCR2);
        a.jcc(Cc::E, done);
        a.buf.bind(next);
        a.movzx_rm8_sib(SCR1, SCR3, SCR2, 1, STR_INLINE_OFF_DATA as i32 - 1);
        a.cmp32_ri(SCR1, 128);
        a.jcc(Cc::Ae, miss);
        const {
            assert!(matches!(SCR0, Gpr::Rax) && matches!(SCR1, Gpr::R11));
        }
        a.mov_rr(SCR0, Gpr::R8);
        a.cmp32_ri(SCR1, 64);
        a.cmov64(Cc::Ae, SCR0, Gpr::R9);
        a.buf.emit_bytes(&[0x4c, 0x0f, 0xa3, 0xd8]); // bt rax,r11
        a.jcc(Cc::B, miss);
        a.sub_ri32(SCR2, 1);
        a.jcc(Cc::Ne, next);
        a.buf.bind(done);
    }
}

// @ref LLP 0032.002#2.4 — commit the scan only once replay of the
// conversion is impossible. The source is still a live inline string.
pub(in super::super) fn charge_miss(a: &mut X64Asm<'_>, src: u8) {
    const SPENT: i32 = offset_of!(VmState, fuel_spent) as i32;
    a.mov_rm32(SCR0, REGS, offset(src));
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, 4);
    a.mov_ri32(SCR1, 1);
    a.shr32_imm(SCR0, 5);
    a.cmov32(Cc::E, SCR0, SCR1);
    a.mov_rm64(SCR1, R_VM, SPENT);
    a.add_rr(SCR0, SCR1);
    a.mov_ri64(SCR1, u64::MAX);
    a.cmov64(Cc::B, SCR0, SCR1);
    a.mov_mr64(R_VM, SPENT, SCR0);
}

#[test]
fn no_match_rechecks_live_masks_last_index_and_accessors() {
    use super::super::tests::run_probing;
    let src = r#"
        function make(rx) {
            return function clean(s) {
                if(typeof s === "number") return "" + s;
                s = "" + s;
                const m = rx[0].exec(s);
                if (m) return "match " + m.index;
                return s;
            };
        }
        let rx=[/[<>&]/], count=0;
        const clean=make(rx);
        for(let i=0;i<24;i++) print(clean("abc"));
        print(clean(""),clean("x>"),clean("ñ"),clean("𐀀"),clean(13));
        rx[0]=/[v-z]/;
        print(clean("abc"),clean("x"));
        rx[0].lastIndex={valueOf(){++count;return 0;}};
        print(clean("abc"),count);
        rx[0]=/[a-z]/g;
        print(clean("abc"),rx[0].lastIndex,clean("abc"),rx[0].lastIndex);
        rx[0]=/[a-z]/y;
        print(clean("abc"),rx[0].lastIndex);
        rx[0]=/[x]/;
        Object.defineProperty(RegExp.prototype,"exec",{
            get(){++count;return function(){return {index:9};};}
        });
        print(clean("hi"),count);
        rx.length=0;
        try { clean("hi"); } catch(e) { print(e.name); }
    "#;
    let search = |op| matches!(op, Op::CallProp1 { .. });
    let probe = std::env::var_os("IBEX_JIT_NO_TEXT_TEST")
        .is_none()
        .then_some(search as fn(Op) -> bool);
    let direct = src.replace("rx[0].exec(s)", "rx.exec(s)").replace(
        "const clean=make(rx);",
        "function clean(s){return make(rx[0])(s);}",
    );
    for source in [src, direct.as_str()] {
        for step in [1, 7, 17, u64::MAX] {
            let expected = run_probing(source, step, false, false, None);
            for stress in [false, true] {
                assert_eq!(expected, run_probing(source, step, true, stress, probe));
            }
        }
    }
}

#[test]
fn repeated_class_misses_preserve_multi_tick_charges() {
    use super::super::tests::run_probing;
    let src = r#"
        function make(rx) {
            return function clean(s) {
                if (typeof s === "number") return "" + s;
                s = "" + s;
                const m = rx[0].exec(s);
                if (m) return "match " + m.index;
                return s;
            };
        }
        const clean = make([/[<>&]/]);
        const input = "01234567890123456789012345678901234567890123456789012345678901234";
        for (let i = 0; i < 24; ++i) print(clean(input));
    "#;
    let search = |op| matches!(op, Op::CallProp1 { .. });
    let probe = std::env::var_os("IBEX_JIT_NO_TEXT_TEST")
        .is_none()
        .then_some(search as fn(Op) -> bool);
    for step in [1, 2, 3, 7, 17, u64::MAX] {
        let expected = run_probing(src, step, false, false, None);
        assert_eq!(expected.0.len(), 24 * 65);
        for stress in [false, true] {
            assert_eq!(expected, run_probing(src, step, true, stress, probe));
        }
    }
}
