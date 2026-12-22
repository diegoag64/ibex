//! @ref LLP 0032.003#2.3 — compile the enclosing control flow around a proved scan.
//! Every completed instruction publishes to the guest frame. The only native
//! scratch holds helper arguments and a result until its status is known.
use super::{
    CodeBuf, Label,
    aarch64::{call::compact_site, regexp::record_scan},
    aarch64_enc::*,
};
use crate::abi::*;
use ArmCond::*;
use ibex_bc::{
    decode::{DecodedInst, DecodedOp::*},
    format::ModuleView,
    spec::{TYPEOF_TAG_NEGATE, TYPEOF_TAG_OBJECT, TYPEOF_TAG_STRING},
};
use ibex_vm::jit_rt::JitHelperId as Helper;

const REGS: u32 = 22;
const HELPERS: u32 = 24;
const TAG: u32 = 25;
const ICS: u32 = 26;
const SAVED: [(u32, u32); 5] = [(29, 30), (19, 20), (21, 22), (23, 24), (25, 26)];
fn slot(r: u8) -> u32 {
    u32::from(r) * 8
}

pub(crate) fn candidate(code: &[DecodedInst]) -> bool {
    (30..=256).contains(&code.len())
        && matches!(code[0].op, GetUpvals { .. } | GetUpval { .. })
        && code.iter().any(|d| matches!(d.op, Call2 { .. }))
        && code.iter().any(|d| matches!(d.op, In { .. }))
}

fn call(a: &mut Arm64Asm<'_>, helper: Helper) {
    a.ldr_x(16, HELPERS, helper as u32 * 8);
    a.blr(16);
}

fn number(a: &mut Arm64Asm<'_>, r: u8, d: u32, miss: Label) {
    a.ldr_x(9, REGS, slot(r));
    a.cmp_x(9, TAG);
    a.b_cond(Cs, miss);
    a.fmov_d_x(d, 9);
}

fn object(a: &mut Arm64Asm<'_>, r: u32, kind: u8, miss: Label) {
    a.cmp_pointer_tag(r, 10, VAL_PTAG_OBJECT);
    a.b_cond(Ne, miss);
    a.add_x_uxtw(11, X_CAGE, r);
    a.ldrb_w(10, 11, 0);
    a.cmp_w_imm(10, u32::from(kind));
    a.b_cond(Ne, miss);
}

fn result(a: &mut Arm64Asm<'_>, dst: u8, global: bool, miss: Label) {
    a.cmp_w_imm(0, 1);
    a.b_cond(Ne, miss);
    a.ldr_x(9, X_SP, 0);
    if global {
        for tag in [VAL_ETAG_EMPTY, VAL_ETAG_UNDEFINED] {
            a.mov_imm64(10, tag);
            a.cmp_x(9, 10);
            a.b_cond(Eq, miss);
        }
    }
    a.str_x(9, REGS, slot(dst));
}

#[cold]
pub(crate) fn emit(id: u32, view: &ModuleView<'_>, code: &[DecodedInst]) -> Option<Vec<u8>> {
    let meta = view.function_meta(id)?;
    if !super::leaf::ordinary_frame(&meta) || std::env::var_os("IBEX_JIT_NO_ARM_BASELINE").is_some()
    {
        return None;
    }
    let (pc, fields, extra, exit) = record_scan(id, view, code)?;
    let index = |pc: usize| code.binary_search_by_key(&pc, |d| d.pc).ok();
    let first = index(pc as usize)?;
    let end = index(exit as usize)?;
    if end <= first || !matches!(code.last()?.op, Ret(_)) {
        return None;
    }
    let mut buf = CodeBuf::new();
    let mut a = Arm64Asm::new(&mut buf);
    let labels: Vec<_> = code.iter().map(|_| a.buf.new_label()).collect();

    let done = a.buf.new_label();
    let deopt = a.buf.new_label();
    let fm = id.checked_mul(SIZE_FUNC_EXEC_META as u32)?;
    for (x, y) in SAVED {
        a.stp_x_pre(x, y, X_SP, -16);
        if x == 29 {
            a.add_x_imm(29, X_SP, 0);
        }
    }
    a.sub_x_imm(X_SP, X_SP, 32);
    a.mov_x(X_VM, 0);
    a.mov_x(X_FP, 1);
    a.mov_x(X_OUT, 2);
    a.ldr_x(REGS, X_FP, FP_OFF_REGS as u32);
    a.ldr_x(HELPERS, X_VM, VM_OFF_JIT_HELPERS as u32);
    a.ldr_x(X_CAGE, X_VM, VM_OFF_CAGE_BASE as u32);
    a.mov_imm64(TAG, VAL_FIRST_TAG_BITS);
    fn reload(a: &mut Arm64Asm<'_>, fm: u32) {
        a.ldr_x(9, X_VM, VM_OFF_FUNCS as u32);
        a.add_x_offset(9, 9, 10, fm);
        a.ldr_x(ICS, 9, FM_OFF_ICS as u32);
    }
    reload(&mut a, fm);
    for (i, d) in code.iter().enumerate() {
        if i > first && i < end {
            continue;
        }
        a.buf.bind(labels[i]);
        // Each cold branch identifies the instruction that has yet to run.
        let miss = a.buf.new_label();
        a.buf.set_section(super::Section::Far);
        a.buf.bind(miss);
        a.mov_imm64(2, d.pc as u64);
        a.b(deopt);
        a.buf.set_section(super::Section::Hot);
        if i == first {
            a.mov_x(0, X_VM);
            a.mov_x(1, X_FP);
            a.mov_imm64(2, fields);
            a.mov_imm64(3, extra);
            call(&mut a, Helper::RecordCompare);
            a.cbz_w(0, miss);
            continue;
        }
        let target = |pc: usize| {
            let idx = index(pc)?;
            if idx > first && idx < end || pc <= d.pc && !matches!(d.op, Jmp { .. }) {
                return None;
            }
            Some(labels[idx])
        };
        match d.op {
            GetUpval { dst, idx } => {
                a.ldr_w(9, X_FP, FP_OFF_CLOSURE as u32);
                a.add_x_uxtw(9, X_CAGE, 9);
                a.ldr_w(X_SCR0, 9, CL_OFF_UPVALS as u32 + 4 * u32::from(idx));
                a.unpack_sv(None);
                a.str_x(X_SCR0, REGS, slot(dst));
            }
            GetUpvals { dst, start, count } if count <= 4 => {
                a.ldr_w(13, X_FP, FP_OFF_CLOSURE as u32);
                a.add_x_uxtw(13, X_CAGE, 13);
                for k in 0..count {
                    a.ldr_w(
                        X_SCR0,
                        13,
                        CL_OFF_UPVALS as u32 + 4 * (u32::from(start) + u32::from(k)),
                    );
                    a.unpack_sv(None);
                    a.str_x(X_SCR0, REGS, slot(dst.checked_add(k)?));
                }
            }
            LoadCell { dst, cell } => {
                a.ldr_w(9, REGS, slot(cell));
                a.add_x_uxtw(9, X_CAGE, 9);
                a.ldr_w(X_SCR0, 9, UPVAL_OFF_VALUE as u32);
                a.unpack_sv(None);
                a.str_x(X_SCR0, REGS, slot(dst));
            }
            LoadZero(dst) => a.str_x(X_ZR, REGS, slot(dst)),
            Mov { dst, src } => {
                a.ldr_x(9, REGS, slot(src));
                a.str_x(9, REGS, slot(dst));
            }
            GetGlobalById { dst, atom, ic } | GetById { dst, atom, ic, .. } => {
                let global = matches!(d.op, GetGlobalById { .. });
                a.mov_x(0, X_VM);
                a.mov_x(1, X_CAGE);
                if let GetById { obj, .. } = d.op {
                    a.ldr_x(2, REGS, slot(obj));
                } else {
                    a.ldr_w(2, X_VM, VM_OFF_GLOBAL_OBJ as u32);
                    a.movk_x(2, (VAL_PTAG_OBJECT >> 48) as u16, 48);
                }
                a.mov_imm64(3, u64::from(atom));
                a.add_x_offset(4, ICS, 10, u32::from(ic) * SIZE_PIC4 as u32);
                a.add_x_imm(5, X_SP, 0);
                call(&mut a, Helper::CompactGetById);
                result(&mut a, dst, global, miss);
            }
            GetLength { dst, obj } => {
                a.ldr_x(9, REGS, slot(obj));
                object(&mut a, 9, CELL_ARRAY, miss);
                a.ldr_w(9, 11, 4);
                a.ucvtf_d_w(0, 9);
                a.str_d(0, REGS, slot(dst));
            }
            GetByVal { dst, obj, key } => {
                a.mov_x(0, X_VM);
                a.mov_x(1, X_CAGE);
                a.ldr_x(2, REGS, slot(obj));
                a.ldr_x(3, REGS, slot(key));
                a.add_x_imm(4, X_SP, 0);
                call(&mut a, Helper::CompactGetByVal);
                result(&mut a, dst, false, miss);
            }
            CallThis2 {
                dst,
                callee,
                a0,
                a1,
                ..
            } => maximum(&mut a, dst, callee, a0, a1, miss),
            Call2 {
                dst,
                callee,
                a0,
                a1,
            } => {
                // @ref LLP 0032.002#2.2 — the checked call publishes its own child
                // frame and continuation. A pause or throw propagates without replay.
                let site = compact_site(d.pc as u32, (d.pc + d.len) as u32, dst, 2)?;
                guest_call(&mut a, fm, site, callee, [a0, a1], done);
                a.ldr_x(9, X_SP, 0);
                a.str_x(9, REGS, slot(dst));
                reload(&mut a, fm);
            }
            TypeOf { dst, src } => type_of(&mut a, dst, src, miss),
            JTypeOf {
                src,
                tag,
                target: pc,
            } if tag & !TYPEOF_TAG_NEGATE == TYPEOF_TAG_STRING => {
                a.ldr_x(9, REGS, slot(src));
                a.cmp_pointer_tag(9, 10, VAL_PTAG_STRING);
                a.b_cond(if tag == TYPEOF_TAG_STRING { Eq } else { Ne }, target(pc)?);
            }
            JNullish { cond, target: pc } => {
                a.ldr_x(9, REGS, slot(cond));
                a.test_nullish(9, 10);
                a.b_cond(Eq, target(pc)?);
            }
            JStrictEq {
                a: x,
                b: y,
                target: pc,
            }
            | JStrictNeq {
                a: x,
                b: y,
                target: pc,
            } => {
                a.ldr_x(1, REGS, slot(x));
                a.ldr_x(2, REGS, slot(y));
                let slow = a.buf.new_label();
                let ready = a.buf.new_label();
                a.cmp_pointer_tag(1, 10, VAL_PTAG_OBJECT);
                a.b_cond(Ne, slow);
                a.cmp_x(1, 2);
                a.cset_w(0, Eq);
                a.b(ready);
                a.buf.bind(slow);
                a.mov_x(0, X_VM);
                call(&mut a, Helper::SlowStrictEq);
                a.buf.bind(ready);
                if matches!(d.op, JStrictEq { .. }) {
                    a.cbnz_w(0, target(pc)?);
                } else {
                    a.cbz_w(0, target(pc)?);
                }
            }
            JTrue { cond, target: pc } => {
                a.mov_x(0, X_VM);
                a.ldr_x(1, REGS, slot(cond));
                call(&mut a, Helper::SlowToBool);
                a.cbnz_w(0, target(pc)?);
            }
            ThrowError { .. } => a.b(miss),
            JLess {
                a: x,
                b: y,
                target: pc,
            } => {
                number(&mut a, x, 0, miss);
                number(&mut a, y, 1, miss);
                a.fcmp_d(0, 1);
                a.b_cond(Cc, target(pc)?);
            }
            Jmp { target: pc } => {
                if pc <= d.pc {
                    a.ldr_w(9, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
                    a.subs_w_imm(9, 9, 1);
                    a.b_cond(Ls, miss);
                    a.str_w(9, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
                }
                a.b(target(pc)?);
            }
            IncDec { dst, old, delta: 0 } => {
                number(&mut a, old, 0, miss);
                a.str_d(0, REGS, slot(dst));
            }
            IncDec { dst, old: src, .. } | AddI8N { dst, src, .. } | Add { dst, a: src, .. } => {
                number(&mut a, src, 0, miss);
                match d.op {
                    Add { b, .. } => number(&mut a, b, 1, miss),
                    IncDec { delta: imm, .. } | AddI8N { imm, .. } => {
                        a.mov_imm64(9, f64::from(imm).to_bits());
                        a.fmov_d_x(1, 9);
                    }
                    _ => unreachable!(),
                }
                a.fadd_d(0, 0, 1);
                a.fcmp_d(0, 0);
                a.b_cond(Vs, miss);
                a.str_d(0, REGS, slot(dst));
            }
            Ret(r) => {
                a.ldr_x(9, REGS, slot(r));
                a.str_x(9, X_OUT, 0);
                a.mov_w(0, X_ZR);
                a.b(done);
            }
            _ => return None,
        }
    }

    a.buf.bind(deopt);
    a.mov_x(0, X_VM);
    a.mov_x(1, X_FP);
    a.mov_imm64(3, u64::from(ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP));
    a.mov_x(4, X_OUT);
    call(&mut a, Helper::DeoptWithReason);
    a.buf.bind(done);
    a.add_x_imm(X_SP, X_SP, 32);
    for (x, y) in SAVED.into_iter().rev() {
        a.ldp_x_post(x, y, X_SP, 16);
    }
    a.ret();
    let bytes = buf.finish().ok()?.0;
    #[cfg(test)]
    EMITTED.set(true);
    Some(bytes)
}

fn type_of(a: &mut Arm64Asm<'_>, dst: u8, src: u8, miss: Label) {
    let ready = a.buf.new_label();
    a.ldr_x(9, REGS, slot(src));
    a.cmp_pointer_tag(9, 10, VAL_PTAG_STRING);
    a.ldr_w(
        12,
        X_VM,
        VM_OFF_TYPEOF_STRS as u32 + 4 * u32::from(TYPEOF_TAG_STRING),
    );
    a.b_cond(Eq, ready);
    object(a, 9, CELL_OBJECT, miss);
    a.ldr_w(10, X_VM, VM_OFF_FUNCTION_PROTO as u32);
    a.cmp_w(9, 10);
    a.b_cond(Eq, miss);
    a.ldr_w(
        12,
        X_VM,
        VM_OFF_TYPEOF_STRS as u32 + 4 * u32::from(TYPEOF_TAG_OBJECT),
    );
    a.buf.bind(ready);
    a.movk_x(12, (VAL_PTAG_STRING >> 48) as u16, 48);
    a.str_x(12, REGS, slot(dst));
}

fn maximum(a: &mut Arm64Asm<'_>, dst: u8, callee: u8, left: u8, right: u8, miss: Label) {
    a.ldr_x(9, REGS, slot(callee));
    object(a, 9, CELL_NATIVE_FN, miss);
    a.ldr_w(10, 11, NF_OFF_BOUND_CAP as u32);
    a.cbnz_w(10, miss);
    a.ldr_w(10, 11, 4);
    a.cmp_w_imm(10, BID_MATH_MAX);
    a.b_cond(Ne, miss);
    number(a, left, 0, miss);
    number(a, right, 1, miss);
    a.fmax_d(0, 0, 1);
    a.fcmp_d(0, 0);
    a.b_cond(Vs, miss);
    a.str_d(0, REGS, slot(dst));
}

fn guest_call(
    a: &mut Arm64Asm<'_>,
    fm: u32,
    site: u64,
    callee: u8,
    [a0, a1]: [u8; 2],
    done: Label,
) {
    a.mov_x(0, X_VM);
    a.mov_x(1, X_FP);
    a.ldr_x(2, X_VM, VM_OFF_FUNCS as u32);
    a.add_x_offset(2, 2, 10, fm);
    a.mov_imm64(3, site);
    a.add_x_imm(4, X_SP, 0);
    a.ldr_x(5, REGS, slot(callee));
    a.mov_imm64(6, VAL_ETAG_UNDEFINED);
    a.add_x_imm(7, X_SP, 16);
    a.ldr_x(9, REGS, slot(a0));
    a.ldr_x(10, REGS, slot(a1));
    a.stp_x(9, 10, 7, 0);
    call(a, Helper::CompactCallNoleaf);
    a.cbnz_w(0, done);
}

#[cfg(test)]
thread_local! {
 static EMITTED:std::cell::Cell<bool>=const {std::cell::Cell::new(false)};
}
#[test]
fn recursive_comparisons_resume_after_calls_and_recheck_captures() {
    let src = r#"
        "use strict";
        function visit(a,b) {
            let count = 0;
            const length = Math.max(a.length,b.length);
            for(let i=0;i<length;++i) {
                const x = a[i], y = b[i];
                if (x === y) continue;
                if (x == null || y == null || typeof x !== typeof y) {
                    ++count;
                    continue;
                }
                if (typeof x === "string") {
                    ++count;
                    continue;
                }
                if (x.kind !== y.kind) {
                    ++count;
                    continue;
                }
                const l = Object.keys(x.data), r = Object.keys(y.data);
                for(let j=0;j<r.length;++j) {
                    const k = r[j];
                    if (k !== 'omit' && x.data[k] !== y.data[k]) ++count;
                }
                for(let t=0;t<l.length;++t) {
                    const k = l[t];
                    if (k !== 'omit' && !(k in y.data)) ++count;
                }
                count += next(x.list,y.list);
            }
            return count;
        }
        let next = visit;
        const x = {kind:1,data:{p:1,q:2,omit:0},list:[]};
        const y = {kind:1,data:{p:2,q:2,omit:1},list:[]};
        const a = [{kind:0,data:x.data,list:[x,"xyz",null]},x];
        const b = [{kind:0,data:y.data,list:[y,"abc",undefined]},y];
        for(let i=0;i<32;++i) print(visit(a,b));
        try { visit([1,0,NaN],[1,-0,NaN]); } catch(e) { print(e.name); }
        print(visit([null,x],[undefined]));
        let calls = 0;
        next = function() { ++calls; return "s"; };
        print(visit(a,b),calls);
        next = function() { ++calls; throw 42; };
        try { visit(a,b); } catch(e) { print(e,calls); }
        next = visit;
        const max = Math.max;
        Math.max = function(){ ++calls; return 1; };
        print(visit([x],[y]),calls);
        Math.max = max;
        const keys = Object.keys;
        Object.keys = function(o){++calls; return keys(o);};
        print(visit(a,b),calls);
        Object.keys = keys;
        Object.defineProperty(y,"list",{get(){++calls;return [];}});
        print(visit(a,b),calls);
        delete y.data.q;
        print(visit(a,b),calls);
    "#;
    EMITTED.set(false);
    crate::arch::region_tests::compare_pauses(src, None, 2, 17, true);
    if [
        "IBEX_JIT_NO_BASELINE",
        "IBEX_JIT_NO_ARM_BASELINE",
        "IBEX_JIT_NO_RECORD_COMPARE",
    ]
    .iter()
    .all(|k| std::env::var_os(k).is_none())
    {
        assert!(EMITTED.get());
    }
}
