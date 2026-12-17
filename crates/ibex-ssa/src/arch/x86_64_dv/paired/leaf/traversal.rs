//! @ref LLP 0032.002#2.4 — bounded private copies through rejected scans.
use super::*;
use crate::arch::x86_64_enc::Xmm;
use Gpr::{R8, R9, R10, Rbp, Rcx, Rdi, Rsp};

mod lanes;

const NULL: i32 = SmallValue::NULL.0 as i32;
const FUEL: i32 = VM_OFF_FUEL_BUDGET_LEFT as i32;
const PTR: i32 = VM_OFF_NURSERY_PTR as i32;
// R_ROOTS addresses private native storage. Slots zero and eight are the
// left object and cursor for the ordinary rejection emitter. Metadata ends
// at byte 176, leaving the high end free for that emitter's RBP scratch.
// The six private pair and projection registers roll back with the writes.
// Neither the caller's replay registers nor its roots overlap these slots.
const SCRATCH: i32 = 352;
const MASK: [Xmm; 6] = [
    Xmm::Xmm8,
    Xmm::Xmm9,
    Xmm::Xmm10,
    Xmm::Xmm11,
    Xmm::Xmm12,
    Xmm::Xmm13,
];

pub(super) fn emit(
    e: &mut X64Emitter<'_>,
    p: &Plan,
    reset: u16,
    helper: Method,
    regular: Label,
) -> Option<Label> {
    let bi = e.buf.replay_scan?;
    let list = p.list?;
    let visitor = list.visitor;
    let count = p.count?;
    let scan = e.lir.predicate.as_ref()?;
    if std::env::var_os("IBEX_JIT_NO_VISIT_TEMPLATE").is_some()
        || std::env::var_os("IBEX_JIT_NO_PRIVATE_DESCENT").is_some()
        || e.published_scan.is_some()
        || p.cap > 4
        || list.cap > 4
        || helper.id != list.id
    {
        return None;
    }
    let a = &mut X64Asm::new(&mut e.buf);
    let start = a.buf.new_label();
    let miss = a.buf.new_label();
    let abort = a.buf.new_label();
    let finish = a.buf.new_label();
    let scan_ret = a.buf.new_label();
    a.jmp(regular);
    a.buf.bind(start);
    // List::bindings proved the global layout. No guest operation or
    // collection intervenes between this test and the checked walk.
    #[cfg(test)]
    EMITTED_TRAVERSAL.set(true);
    let reuse = std::env::var_os("IBEX_JIT_NO_WALK_BINDINGS").is_none();
    let defer = std::env::var_os("IBEX_JIT_NO_WALK_DEFER").is_none();
    #[cfg(test)]
    EMITTED_WALK_DEFER.set(defer);
    prefilter(a, p, list, miss, reuse, defer);
    a.cmp32_mi(R_VM, FUEL, 1028);
    a.jcc(Cc::Be, miss);
    // List::bindings covered the visitor, constructor and lower counter.
    // The projected predicate may occupy a higher slot than any of them.
    let limit = reset.max(list.recur_slot).max(scan.child.callee.1);
    a.cmp32_mi_sib(R_CAGE, Rdi, SVA_OFF_LEN as i32, i32::from(limit));
    a.jcc(Cc::Be, miss);
    a.mov_rm32_sib(SCR0, R_CAGE, Rdi, 1, slot(list.recur_slot));
    object(a, SCR0, miss);
    // At most eight visitors and seven list helpers are active. Reserve
    // twelve of each plus eight callback frames, including a register file
    // of 256 words per callback. The helper has at most the visitor's roots.
    helper.closure(a, miss);
    helper.check_entry(a, miss, 32);
    a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_SP as i32);
    a.lea(
        SCR0,
        SCR0,
        8 * (24 * i32::from(p.roots) + 8 * i32::from(scan.roots)),
    );
    a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
    a.jcc(Cc::A, miss);
    a.mov_rm64(SCR0, R_VM, VM_OFF_FP as i32);
    a.lea(SCR1, SCR0, 32 * SIZE_CALL_FRAME as i32);
    a.cmp_rm64(SCR1, R_VM, VM_OFF_FRAMES_END as i32);
    a.jcc(Cc::Ae, miss);
    a.mov_rm64(SCR0, SCR0, FP_OFF_REGS as i32);
    a.lea(
        SCR0,
        SCR0,
        8 * (12 * i32::from(visitor.regs) + 12 * i32::from(helper.regs) + 2048),
    );
    a.cmp_rm64(SCR0, R_VM, VM_OFF_REG_STACK_END as i32);
    a.jcc(Cc::A, miss);
    p.checked_globals(a, miss);
    a.mov32_rr(SCR0, SCR2);
    a.mov32_rr(SCR1, R8);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR1, 1, OBJ_OFF_PROTO as i32);
    p.instance.guard_common(a, miss);

    // No exit, safepoint or foreign call runs between here and unwind.
    // Private scan code may advance fuel, bump allocation and set the one
    // mutable binding. The counter remains private until success.
    a.push(Rbp);
    a.push(R_ROOTS);
    a.sub_ri32(Rsp, SCRATCH);
    a.mov_rr(R_ROOTS, Rsp);
    a.lea(Rbp, Rsp, SCRATCH);
    a.mov_mr64(R_ROOTS, 40, R8);
    a.mov_mr32(R_ROOTS, 28, Rdi);
    for (pos, reg) in [(16, FUEL), (20, PTR)] {
        a.mov_rm32(SCR0, R_VM, reg);
        a.mov_mr32(R_ROOTS, pos, SCR0);
    }
    for (pos, s) in [(24, count), (32, reset)] {
        a.mov_rm32_sib(SCR0, R_CAGE, Rdi, 1, slot(s));
        a.mov_mr32(R_ROOTS, pos, SCR0);
    }
    for (i, x) in MASK.iter().enumerate() {
        a.movdqu_mr(R_ROOTS, 80 + 16 * i as i32, *x);
    }
    p.guard_constructor(a, abort);
    a.mov_mr64(R_ROOTS, 48, Rdi);
    a.mov_mr64(R_ROOTS, 56, SCR3);
    a.mov_ri64(
        SCR0,
        (u64::from(p.shape) << 32) | (4 << 16) | u64::from(CELL_OBJECT),
    );
    a.cmp_rr(SCR0, Rdi);
    a.jcc(Cc::Ne, abort);
    a.mov32_rr(R8, R8);
    a.xor32_rr(SCR0, SCR0);
    // Low word records a checked scan. The adjacent word can keep
    // the first successful binding without consuming a replay register.
    // Byte 72 marks the singleton checks. Saved XMM values start at 80.
    if reuse {
        a.mov_mr64(R_ROOTS, 64, SCR0);
        a.mov_mr32(R_ROOTS, 72, SCR0);
    } else {
        a.mov_mr32(R_ROOTS, 64, SCR0);
    }
    let keep = a.buf.walk_entry.is_some() && reuse;
    let publish = a.buf.new_label();
    let depth = if !keep || !history() {
        History::One
    } else if lanes::enabled() {
        History::Sixteen
    } else {
        History::Four
    };
    if keep {
        repeat_result(a, reset, publish, depth);
    }
    let shortcut = std::env::var_os("IBEX_JIT_NO_WALK_ROW")
        .is_none()
        .then_some(reset);
    walk(
        a,
        p,
        list,
        [abort, finish, scan_ret],
        shortcut,
        reuse,
        defer,
    );
    if e.projected_entry(bi, Some((abort, scan_ret, reuse)))
        .is_none()
    {
        X64Asm::new(&mut e.buf).jmp(abort);
    }
    let a = &mut X64Asm::new(&mut e.buf);
    a.buf.bind(finish);
    if keep {
        observe(a, count, reset, publish, depth);
    }
    a.buf.bind(publish);
    a.mov_rm32(Rdi, R_ROOTS, 28);
    a.mov_rm32(SCR0, R_ROOTS, 24);
    a.mov_mr32_sib(R_CAGE, Rdi, 1, slot(count), SCR0);
    unwind(a);
    a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
    a.or_rr(R8, SCR0);
    a.mov_mr64(Rbp, OFF_TMP_OUT, R8);
    a.xor32_rr(SCR0, SCR0);
    a.ret();
    // On failure discard all continuations and provisional allocations.
    // Restore the exact input and backing for the existing paid child.
    a.buf.bind(abort);
    a.mov_rm32(Rdi, R_ROOTS, 28);
    for (pos, reg) in [(16, FUEL), (20, PTR)] {
        a.mov_rm32(SCR0, R_ROOTS, pos);
        a.mov_mr32(R_VM, reg, SCR0);
    }
    a.mov_rm32(SCR0, R_ROOTS, 32);
    a.mov_mr32_sib(R_CAGE, Rdi, 1, slot(reset), SCR0);
    a.mov_rm64(R8, R_ROOTS, 40);
    for (i, x) in MASK.iter().enumerate() {
        a.movdqu_rm(*x, R_ROOTS, 80 + 16 * i as i32);
    }
    unwind(a);
    a.buf.bind(miss);
    a.mov_rm64(SCR2, R_VM, VM_OFF_FP as i32);
    a.jmp(regular);
    Some(start)
}

fn unwind(a: &mut X64Asm<'_>) {
    a.lea(Rsp, R_ROOTS, SCRATCH);
    a.pop(R_ROOTS);
    a.pop(Rbp);
}

fn object(a: &mut X64Asm<'_>, r: Gpr, miss: Label) {
    a.test32_ri(r, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    a.test32_rr(r, r);
    a.jcc(Cc::E, miss);
}

fn exact_record(a: &mut X64Asm<'_>, header: Gpr, miss: Label) {
    a.cmp_rm_sib(true, header, R_CAGE, SCR2, 0);
    a.jcc(Cc::Ne, miss);
}

// @ref LLP 0032.002#2.4 — a wide first child often reaches a callback.
// Also try a second sibling that starts with a terminal and a nested
// record. This predicts profitability only. The walk checks every edge.
fn prefilter(
    a: &mut X64Asm<'_>,
    p: &Plan,
    list: list::List,
    miss: Label,
    reuse: bool,
    defer: bool,
) {
    if reuse {
        a.mov_ri64(
            SCR1,
            (u64::from(p.shape) << 32) | (4 << 16) | u64::from(CELL_OBJECT),
        );
    }
    let check = |a: &mut X64Asm<'_>, cap| {
        object(a, SCR2, miss);
        if reuse {
            exact_record(a, SCR1, miss)
        } else {
            p.record(a, cap, miss)
        }
    };
    a.mov32_rr(SCR2, R8);
    check(a, p.cap);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, field(1));
    check(a, list.cap);
    a.cmp32_mi_sib(R_CAGE, SCR2, field(1), NULL);
    a.jcc(Cc::E, miss);
    if reuse {
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, field(1));
    }
    // A primitive can finish at the next sibling without a continuation.
    // The walk checks the full packed string tag before using this edge.
    let accepted = a.buf.new_label();
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, field(0));
    if defer {
        a.test32_ri(SCR2, SV_TAG_MASK);
        a.jcc(Cc::Ne, accepted);
    }
    check(a, p.cap);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, field(1));
    check(a, list.cap);
    a.cmp32_mi_sib(R_CAGE, SCR2, field(1), NULL);
    if !reuse {
        a.jcc(Cc::Ne, miss);
        a.buf.bind(accepted);
        return;
    }
    a.jcc(Cc::E, accepted);
    a.mov32_rr(SCR2, SCR0);
    check(a, list.cap);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, field(0));
    check(a, p.cap);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, field(1));
    check(a, list.cap);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, field(1));
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, field(0));
    check(a, p.cap);
    a.cmp32_mi_sib(R_CAGE, SCR2, field(1), NULL);
    a.jcc(Cc::Ne, miss);
    a.mov32_rr(SCR2, SCR0);
    check(a, list.cap);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, field(0));
    check(a, p.cap);
    a.cmp32_mi_sib(R_CAGE, SCR2, field(1), NULL);
    a.jcc(Cc::E, miss);
    a.buf.bind(accepted);
}

fn write(a: &mut X64Asm<'_>, head: Gpr, tail: Gpr) {
    a.movdqu_rm(F_SCR0, R_ROOTS, 48);
    a.movdqu_mr_sib(R_CAGE, R10, 1, 0, F_SCR0);
    a.mov_mr32_sib(R_CAGE, R10, 1, 16, head);
    a.mov_mr32_sib(R_CAGE, R10, 1, 20, tail);
    a.mov_ri64(SCR0, u64::from(SV_EMPTY_BITS) * 0x100000001);
    a.mov_mr64_sib(R_CAGE, R10, 1, 24, SCR0);
    a.mov32_rr(R9, R10);
    a.lea(R10, R10, 32);
}

// @ref LLP 0032.002#2.4 — when deferring continuations, RCX holds the
// sibling position and SCR3 the next link. Save them only on nonterminal
// descent. Position zero denotes the root. Including that root's unused
// link gives a minimum of 3*n words after saving the key at level n,
// versus 3*n - 1 with only a root marker. Both admit seven levels.
fn walk(
    a: &mut X64Asm<'_>,
    p: &Plan,
    list: list::List,
    [abort, finish, scan_ret]: [Label; 3],
    shortcut: Option<u16>,
    reuse: bool,
    defer: bool,
) {
    let enter = a.buf.new_label();
    let ret = a.buf.new_label();
    let atom = a.buf.new_label();
    let leaf = a.buf.new_label();
    let wrap = a.buf.new_label();
    let level = [a.buf.new_label(), a.buf.new_label(), a.buf.new_label()];
    let links = [a.buf.new_label(), a.buf.new_label(), a.buf.new_label()];
    let next = a.buf.new_label();
    let advance = a.buf.new_label();
    if defer {
        a.xor32_rr(Rcx, Rcx);
        a.xor32_rr(SCR3, SCR3);
    } else {
        a.push(SCR0);
    }
    a.buf.bind(enter);
    a.mov_ri32(SCR0, 8);
    a.mov_rm32(SCR1, R_ROOTS, 24);
    a.add32_rr(SCR0, SCR1);
    a.jcc(Cc::O, abort);
    a.mov_mr32(R_ROOTS, 24, SCR0);
    a.test32_ri(R8, SV_TAG_MASK);
    a.jcc(Cc::Ne, atom);
    a.test32_rr(R8, R8);
    a.jcc(Cc::E, abort);
    a.mov32_rr(SCR2, R8);
    if reuse {
        exact_record(a, Rdi, abort);
    } else {
        p.record(a, p.cap, abort);
    }
    a.mov_rm32(SCR0, R_ROOTS, 60);
    a.cmp_rm_sib(false, SCR0, R_CAGE, SCR2, OBJ_OFF_PROTO as i32);
    a.jcc(Cc::Ne, abort);
    a.mov_rm32_sib(R9, R_CAGE, SCR2, 1, field(1));
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, field(0));
    object(a, SCR0, abort);
    p.array_storage(a, abort);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, slot(p.index));
    a.cmp32_ri(R9, NULL);
    a.jcc(Cc::E, leaf);
    a.shl_imm(SCR1, 32);
    a.or_rr(SCR0, SCR1);
    if defer {
        a.push(SCR3);
        a.push(Rcx);
    }
    a.push(SCR0);
    a.lea(SCR1, R_ROOTS, if defer { -168 } else { -160 });
    a.cmp_rr(Rsp, SCR1);
    a.jcc(Cc::B, abort);
    let check_sibling = |a: &mut X64Asm<'_>| {
        object(a, R9, abort);
        a.mov32_rr(SCR2, R9);
        if reuse {
            exact_record(a, Rdi, abort);
        } else {
            p.record(a, list.cap, abort);
        }
    };
    if defer {
        a.xor32_rr(Rcx, Rcx);
        a.buf.bind(next);
        check_sibling(a);
        a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, field(1));
        a.mov_rm32_sib(R8, R_CAGE, SCR2, 1, field(0));
        a.lea(Rcx, Rcx, 1);
        a.jmp(enter);
        // The child's return value stays in R8. A fourth sibling sends
        // all provisional writes, including the third child's, to unwind.
        a.buf.bind(advance);
        a.push(R8);
        a.mov32_rr(R9, SCR3);
        a.cmp32_ri(R9, NULL);
        let done = a.buf.new_label();
        a.jcc(Cc::E, done);
        a.cmp32_ri(Rcx, 3);
        a.jcc(Cc::B, next);
        a.jmp(abort);
        a.buf.bind(done);
        a.cmp32_ri(Rcx, 1);
        a.jcc(Cc::E, links[0]);
        a.cmp32_ri(Rcx, 2);
        a.jcc(Cc::E, links[1]);
    } else {
        for (i, &resume) in level.iter().enumerate() {
            check_sibling(a);
            a.mov_rm32_sib(R9, R_CAGE, SCR2, 1, field(1));
            if i == 2 {
                a.cmp32_ri(R9, NULL);
                a.jcc(Cc::Ne, abort);
            }
            a.mov_rm32_sib(R8, R_CAGE, SCR2, 1, field(0));
            a.push(R9);
            a.mov_ri32(SCR0, 1 + i as i32);
            a.push(SCR0);
            a.jmp(enter);
            a.buf.bind(resume);
            a.pop(R9);
            a.push(R8);
            if i < 2 {
                a.cmp32_ri(R9, NULL);
                a.jcc(Cc::E, links[i]);
            }
        }
    }
    // Charge one visitor call and one wrapper per child, one list call
    // and the enclosing constructor. Only a three-element list also calls
    // its helper on null. Scan charges remain with the rejection emitter.
    a.buf.bind(links[2]);
    a.mov_ri32(Rcx, 9);
    a.mov_ri32(SCR3, 3);
    a.jmp(wrap);
    a.buf.bind(links[1]);
    a.mov_ri32(Rcx, 6);
    a.mov_ri32(SCR3, 2);
    a.jmp(wrap);
    a.buf.bind(links[0]);
    a.mov_ri32(Rcx, 4);
    a.mov_ri32(SCR3, 1);
    a.buf.bind(wrap);
    a.mov_rm32(SCR0, R_VM, FUEL);
    a.cmp32_rr(SCR0, Rcx);
    a.jcc(Cc::Be, abort);
    a.sub32_rr(SCR0, Rcx);
    a.mov_mr32(R_VM, FUEL, SCR0);
    a.mov_rm32(R10, R_VM, PTR);
    a.lea(SCR0, R10, 160);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::A, abort);
    let loop_ = a.buf.new_label();
    a.buf.bind(loop_);
    a.pop(R8);
    write(a, R8, R9);
    a.sub_ri32(SCR3, 1);
    a.jcc(Cc::Ne, loop_);
    a.pop(R8);
    write(a, R8, R9);
    a.mov_mr32(R_VM, PTR, R10);
    a.sar_imm(R8, 32);
    a.cmp32_ri(R8, NULL);
    let scan = a.buf.new_label();
    a.jcc(Cc::Ne, scan);
    a.mov32_rr(R8, R9);
    a.jmp(ret);
    // Terminal objects with a nonempty scan use the ordinary visitor.
    a.buf.bind(leaf);
    a.cmp32_ri(SCR1, NULL);
    a.jcc(Cc::Ne, abort);
    a.mov32_rr(R8, SCR0);
    a.cmp32_mi(R_VM, FUEL, 2);
    a.jcc(Cc::Be, abort);
    a.mov_rm32(R10, R_VM, PTR);
    a.lea(SCR0, R10, 64);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::A, abort);
    a.dec_m32(R_VM, FUEL);
    write(a, R8, R9);
    a.mov_mr32(R_VM, PTR, R10);
    a.mov32_rr(R8, R9);
    a.jmp(if defer { advance } else { ret });
    a.buf.bind(scan_ret);
    if reuse {
        // The scan borrows RDI, leaving the constructor header intact.
        a.mov_rm64(Rdi, R_ROOTS, 48);
    }
    a.mov_rm32(R8, R_ROOTS, 0);
    a.jmp(ret);
    a.buf.bind(atom);
    a.cmp32_ri(R8, 1);
    a.jcc(Cc::Be, abort);
    a.mov32_rr(SCR0, R8);
    a.and32_ri(SCR0, SV_TAG_MASK);
    a.cmp32_ri(SCR0, SV_TAG_STRING as i32);
    a.jcc(Cc::Ne, abort);
    if defer {
        a.jmp(advance);
        a.buf.bind(ret);
        a.pop(Rcx);
        a.pop(SCR3);
        a.test32_rr(Rcx, Rcx);
        a.jcc(Cc::E, finish);
        a.jmp(advance);
    } else {
        a.buf.bind(ret);
        a.pop(SCR0);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, finish);
        a.cmp32_ri(SCR0, 1);
        a.jcc(Cc::E, level[0]);
        a.cmp32_ri(SCR0, 2);
        a.jcc(Cc::E, level[1]);
        a.jmp(level[2]);
    }
    a.buf.bind(scan);
    a.mov32_rr(R8, R8);
    object(a, R8, abort);
    if let Some(reset) = shortcut {
        shortcut_row(a, reset, ret, abort);
    }
    a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
    a.or_rr(R9, SCR0);
    a.or_rr(R8, SCR0);
    a.mov_mr64(R_ROOTS, 0, R9);
    a.mov_mr64(R_ROOTS, 8, R8);
}

// @ref LLP 0032.002#2.4 — the checked cursor and the first wrapper suffice.
// Each completed list was allocated in reverse order. Its first wrapper
// directly precedes the enclosing pair. Each object child was built
// with this same four-slot header, first field and prototype.
fn shortcut_row(a: &mut X64Asm<'_>, reset: u16, ret: Label, abort: Label) {
    use super::super::repeat::row;
    #[cfg(test)]
    EMITTED_WALK_ROW.set(true);
    let full = a.buf.new_label();
    // closed::emit requires this private register. Neither the invalid
    // sentinel nor the bindings-only marker can match a packed object.
    a.movq_gpr_xmm(SCR0, a.buf.private_cursor.unwrap());
    a.cmp32_rr(SCR0, R8);
    a.jcc(Cc::Ne, full);
    // Only the first full scan setup in this walk proves its entry
    // and capacity checks for the remaining scans.
    a.cmp32_mi(R_ROOTS, 64, 1);
    a.jcc(Cc::Ne, full);
    a.movq_gpr_xmm(SCR0, row::PARENT);
    a.cmp_rm_sib(true, SCR0, R_CAGE, R9, OBJ_OFF_PROTO as i32);
    a.jcc(Cc::Ne, full);
    a.mov_rm32_sib(SCR1, R_CAGE, R9, 1, field(0) - 32);
    let known = a.buf.new_label();
    a.test32_ri(SCR1, SV_TAG_MASK);
    a.jcc(Cc::Ne, known);
    a.movq_gpr_xmm(SCR0, row::CHILD);
    a.cmp_rm_sib(false, SCR0, R_CAGE, SCR1, field(0));
    a.jcc(Cc::E, full);
    a.buf.bind(known);
    a.mov_rm32(SCR0, R_VM, FUEL);
    a.cmp32_ri(SCR0, 5);
    a.jcc(Cc::Be, abort);
    a.sub_ri32(SCR0, 3);
    a.mov_mr32(R_VM, FUEL, SCR0);
    a.mov_rm32(SCR0, R_ROOTS, 28);
    a.mov_ri32(SCR1, NULL);
    a.mov_mr32_sib(R_CAGE, SCR0, 1, slot(reset), SCR1);
    a.mov32_rr(R8, R9);
    a.jmp(ret);
    a.buf.bind(full);
}

// @ref LLP 0032.002#2.4 — a closed traversal only wraps strings or
// recursively reconstructed records. No occurrence is shared. Every scan
// read its freshly built left side and rejected all right candidates.
// The new root therefore gives the same visits, tests and temporary
// bindings as the original input. Require at least one full scan so that
// the null result of the independent reset does not depend on its input.
//
// Reuse replay.rs storage. Aligned input pointers and the recording
// marker have low bits zero, the poisoned marker has all three set.
// Only this route stores a result offset plus one. No saved offset
// survives a foreign call, ordinary scan or generic indexed read.
// Four outcomes share the six reserved registers of replay.rs. AVX-512F
// can hold sixteen in a separate set of registers (lanes.rs). The
// active token validates all lanes. The first publication after a poison
// or a different recording must start with impossible older keys.
const OLD_KEYS: Xmm = Xmm::Xmm3;
const OLD_SPANS: Xmm = Xmm::Xmm2;
const OLD_COSTS: Xmm = Xmm::Xmm6;
const MIN_SPAN: i32 = 1024;
const LIMIT: i32 = 4096;
const TOKEN: Xmm = Xmm::Xmm7;
const SPAN: Xmm = Xmm::Xmm5;
const COST: Xmm = Xmm::Xmm4;

#[derive(Clone, Copy, PartialEq, Eq)]
enum History {
    One,
    Four,
    Sixteen,
}

fn history() -> bool {
    std::env::var_os("IBEX_JIT_NO_WALK_HISTORY").is_none()
}

// Keep newest first. Each 64-bit lane packs either output + 1 and input,
// base and length, or the fuel charge and counter delta.
fn shift(a: &mut X64Asm<'_>, recent: Xmm, older: Xmm, value: Gpr, wide: bool) {
    if wide {
        a.movq_xmm_gpr(recent, value);
        lanes::prepend(a, recent);
        return;
    }
    a.movaps_rr(F_SCR0, recent);
    a.punpckhqdq(F_SCR0, F_SCR0);
    a.punpcklqdq(F_SCR0, older);
    a.movaps_rr(older, F_SCR0);
    a.movq_xmm_gpr(F_SCR0, value);
    a.punpcklqdq(F_SCR0, recent);
    a.movaps_rr(recent, F_SCR0);
}

fn keys(a: &mut X64Asm<'_>, wide: bool) {
    a.mov_rm32(SCR0, R_ROOTS, 40);
    a.shl_imm(SCR0, 32);
    a.lea(SCR1, R8, 1);
    a.or_rr(SCR0, SCR1);
    shift(a, TOKEN, OLD_KEYS, SCR0, wide);
}

fn observe(a: &mut X64Asm<'_>, count: u16, reset: u16, done: Label, depth: History) {
    a.cmp32_mi(R_ROOTS, 64, 1);
    a.jcc(Cc::Ne, done);
    a.mov_rm32(SCR2, R_ROOTS, 28);
    a.cmp32_mi_sib(R_CAGE, SCR2, slot(reset), NULL);
    a.jcc(Cc::Ne, done);
    a.mov_rm32(SCR0, R_VM, PTR);
    a.mov_rm32(SCR1, R_ROOTS, 20);
    a.sub32_rr(SCR0, SCR1);
    // Avoid evicting large spans with a small intervening walk.
    a.test32_ri(SCR0, 31);
    a.jcc(Cc::Ne, done);
    a.cmp32_ri(SCR0, MIN_SPAN);
    a.jcc(Cc::B, done);
    a.cmp32_ri(SCR0, LIMIT);
    a.jcc(Cc::A, done);
    a.shl_imm(SCR0, 32);
    a.or_rr(SCR1, SCR0);
    a.mov_rm32(SCR0, R_ROOTS, 16);
    a.sub_rm32(SCR0, R_VM, FUEL);
    a.cmp32_ri(SCR0, 512);
    a.jcc(Cc::A, done);
    let retaining = depth != History::One;
    let wide = depth == History::Sixteen;
    if retaining {
        let keep = a.buf.new_label();
        a.movq_gpr_xmm(R9, TOKEN);
        a.and32_ri(R9, SV_TAG_MASK);
        a.cmp32_ri(R9, 1);
        a.jcc(Cc::E, keep);
        if wide {
            lanes::clear(a);
        } else {
            a.pcmpeqd(TOKEN, TOKEN);
            a.pcmpeqd(OLD_KEYS, OLD_KEYS);
        }
        a.buf.bind(keep);
        shift(a, SPAN, OLD_SPANS, SCR1, wide);
    } else {
        a.movq_xmm_gpr(SPAN, SCR1);
    }
    a.mov_rm32(SCR1, R_ROOTS, 24);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, slot(count));
    a.sub32_rr(SCR1, SCR2);
    a.shl_imm(SCR1, 32);
    a.or_rr(SCR1, SCR0);
    if retaining {
        shift(a, COST, OLD_COSTS, SCR1, wide);
        keys(a, wide);
    } else {
        a.movq_xmm_gpr(COST, SCR1);
        a.mov_rm32(SCR0, R_ROOTS, 40);
        a.movq_xmm_gpr(OLD_KEYS, SCR0);
        a.lea(SCR0, R8, 1);
        a.movq_xmm_gpr(TOKEN, SCR0);
    }
}

// Only aligned, nonzero object offsets reach the probe. An all-ones
// key cannot match either the tagged output or the plain input. Keep
// the constructor header in RDI intact in case either guard still fails.
fn probe(a: &mut X64Asm<'_>, miss: Label) {
    let same = a.buf.new_label();
    for i in 0..4 {
        let next = if i == 3 { miss } else { a.buf.new_label() };
        let found = a.buf.new_label();
        let lane = |a: &mut X64Asm<'_>, dst, fresh, old| {
            let x = if i < 2 { fresh } else { old };
            if i % 2 == 0 {
                a.movq_gpr_xmm(dst, x);
            } else {
                a.movaps_rr(F_SCR0, x);
                a.punpckhqdq(F_SCR0, F_SCR0);
                a.movq_gpr_xmm(dst, F_SCR0);
            }
        };
        if i != 0 {
            lane(a, SCR1, TOKEN, OLD_KEYS);
        }
        a.lea(R9, SCR1, -1);
        a.cmp32_rr(R8, R9);
        a.jcc(Cc::E, found);
        a.sar_imm(SCR1, 32);
        a.cmp32_rr(R8, SCR1);
        a.jcc(Cc::Ne, next);
        a.buf.bind(found);
        lane(a, SCR2, SPAN, OLD_SPANS);
        lane(a, Rcx, COST, OLD_COSTS);
        if i < 3 {
            a.jmp(same);
            a.buf.bind(next);
        }
    }
    a.buf.bind(same);
    a.mov_rr(SCR1, Rcx);
}

// @ref LLP 0032.002#2.4 — even the shortest span contains every
// hinted address. Let the history updates overlap the cache requests.
fn prefetch_destination(a: &mut X64Asm<'_>) {
    for offset in (0..MIN_SPAN).step_by(64) {
        a.prefetch_w(R_CAGE, R10, offset);
    }
}

fn repeat_result(a: &mut X64Asm<'_>, reset: u16, publish: Label, depth: History) {
    let miss = a.buf.new_label();
    a.movq_gpr_xmm(SCR1, TOKEN);
    a.mov32_rr(SCR0, SCR1);
    a.and32_ri(SCR0, SV_TAG_MASK);
    a.cmp32_ri(SCR0, 1);
    a.jcc(Cc::Ne, miss);
    let keep = depth != History::One;
    let wide = depth == History::Sixteen;
    if wide {
        lanes::probe(a, miss);
    } else if keep {
        probe(a, miss);
    } else {
        a.sub_ri32(SCR1, 1);
        let same = a.buf.new_label();
        a.cmp32_rr(R8, SCR1);
        a.jcc(Cc::E, same);
        a.movq_gpr_xmm(SCR0, OLD_KEYS);
        a.cmp32_rr(R8, SCR0);
        a.jcc(Cc::Ne, miss);
        a.buf.bind(same);
        a.movq_gpr_xmm(SCR1, COST);
    }
    a.sar_imm(SCR1, 32);
    a.mov_rm32(SCR0, R_ROOTS, 24);
    a.add32_rr(SCR1, SCR0);
    a.jcc(Cc::O, miss);
    a.movq_xmm_gpr(F_SCR1, SCR1);
    a.mov_rm32(R10, R_VM, PTR);
    // The full entry checked guest windows, constructor and >1028
    // ticks again. Reserve the entire span plus the largest wrapper
    // preflight. The recorded cost is at most 512, leaving every
    // intermediate debit and spare-tick guard inside this window.
    a.lea(SCR0, R10, LIMIT + 160);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::A, miss);

    // From here no exit or collection is possible. Shift only object
    // offsets internal to the old span. This includes discarded binding
    // records. Publish new identities even for repeated input aliases.
    // Check PREFETCHW separately from AVX-512F at emission time.
    if wide
        && core::arch::x86_64::__cpuid(0x8000_0000).eax >= 0x8000_0001
        && core::arch::x86_64::__cpuid(0x8000_0001).ecx & (1 << 8) != 0
        && std::env::var_os("IBEX_JIT_NO_WALK_PREFETCH").is_none()
    {
        prefetch_destination(a);
    }
    if keep {
        shift(a, COST, OLD_COSTS, Rcx, wide);
        a.movq_gpr_xmm(SCR0, F_SCR1);
        a.mov_mr32(R_ROOTS, 24, SCR0);
        a.mov32_rr(R8, R9);
    } else {
        a.movq_xmm_gpr(OLD_KEYS, R8);
        a.movq_gpr_xmm(R8, TOKEN);
        a.sub_ri32(R8, 1);
        a.movq_gpr_xmm(SCR2, SPAN);
    }
    a.mov32_rr(Rcx, SCR2);
    a.sar_imm(SCR2, 32);
    a.mov32_rr(SCR3, R10);
    a.sub32_rr(SCR3, Rcx);
    a.mov32_rr(R9, Rcx);
    a.mov_rr(SCR0, SCR2);
    a.shl_imm(SCR0, 32);
    a.or_rr(SCR0, R10);
    if keep {
        a.add32_rr(R8, SCR3);
        shift(a, SPAN, OLD_SPANS, SCR0, wide);
        keys(a, wide);
    } else {
        a.movq_xmm_gpr(SPAN, SCR0);
    }
    if std::env::var_os("IBEX_JIT_NO_WALK_SIMD").is_none() {
        copy_pairs(a, keep);
    } else {
        let next = a.buf.new_label();
        a.buf.bind(next);
        a.movdqu_rm_sib(F_SCR0, R_CAGE, R9, 0);
        a.movdqu_mr_sib(R_CAGE, R10, 1, 0, F_SCR0);
        for off in [16, 20] {
            a.mov_rm32_sib(SCR0, R_CAGE, R9, 1, off);
            a.mov32_rr(Rdi, SCR0);
            a.mov32_rr(SCR1, SCR0);
            a.sub32_rr(SCR1, Rcx);
            a.cmp32_rr(SCR1, SCR2);
            a.lea_sib(SCR1, SCR0, SCR3, 1, 0);
            a.cmov32(Cc::B, SCR0, SCR1);
            a.test32_ri(Rdi, SV_TAG_MASK);
            a.cmov32(Cc::Ne, SCR0, Rdi);
            a.mov_mr32_sib(R_CAGE, R10, 1, off, SCR0);
        }
        a.mov_ri64(SCR0, u64::from(SV_EMPTY_BITS) * 0x100000001);
        a.mov_mr64_sib(R_CAGE, R10, 1, 24, SCR0);
        a.lea(R9, R9, 32);
        a.lea(R10, R10, 32);
        a.mov32_rr(SCR0, R9);
        a.sub32_rr(SCR0, Rcx);
        a.cmp32_rr(SCR0, SCR2);
        a.jcc(Cc::B, next);
    }
    if !keep {
        a.add32_rr(R8, SCR3);
        a.lea(SCR0, R8, 1);
        a.movq_xmm_gpr(TOKEN, SCR0);
    }
    a.mov_mr32(R_VM, PTR, R10);
    if !keep {
        a.movq_gpr_xmm(SCR0, F_SCR1);
        a.mov_mr32(R_ROOTS, 24, SCR0);
    }
    a.movq_gpr_xmm(SCR1, COST);
    a.mov_rm32(SCR0, R_VM, FUEL);
    a.sub32_rr(SCR0, SCR1);
    a.mov_mr32(R_VM, FUEL, SCR0);
    a.mov_rm32(SCR0, R_ROOTS, 28);
    a.mov_ri32(SCR1, NULL);
    a.mov_mr32_sib(R_CAGE, SCR0, 1, slot(reset), SCR1);
    a.jmp(publish);
    a.buf.bind(miss);
    a.xor32_rr(SCR0, SCR0);
}

impl X64Asm<'_> {
    // Match the exact current entry before skipping just its initial
    // poison. All normal guest setup and prologue checks still run.
    pub(in crate::arch) fn forward_walk(&mut self) -> Option<Label> {
        let (public, private) = self.buf.walk_entry?;
        let normal = self.buf.new_label();
        self.movq_gpr_xmm(SCR0, TOKEN);
        self.and32_ri(SCR0, SV_TAG_MASK);
        self.cmp32_ri(SCR0, 1);
        self.jcc(Cc::Ne, normal);
        self.lea_rip_label(SCR0, public);
        self.cmp_rr(SCR1, SCR0);
        if !history() {
            self.lea_rip_label(SCR0, private);
            self.cmov64(Cc::E, SCR1, SCR0);
            self.buf.bind(normal);
            return None;
        }
        // @ref LLP 0032.002#2.4 — exact same-body recursion preserves
        // the private register contract on a normal return. Ordinary
        // calls in the child already invalidated any older records.
        let done = self.buf.new_label();
        self.jcc(Cc::Ne, normal);
        X64Emitter::enter_depth(self);
        self.mov_rr(Rdi, R_VM);
        self.mov_rr(Gpr::Rsi, SCR2);
        self.mov_rm64(Gpr::Rdx, Rbp, crate::arch::x86_64::OFF_OUT_RET);
        self.call_private(private);
        self.dec_m32(R_VM, VM_OFF_JIT_DEPTH as i32);
        self.test32_rr(SCR0, SCR0);
        self.jcc(Cc::E, done);
        self.forget_cursor();
        self.jmp(done);
        self.buf.bind(normal);
        Some(done)
    }

    // Fresh pairs and the independent binding store preserve an already
    // closed result. A larger recording may not include these writes.
    pub(in crate::arch) fn finish_binding(&mut self) {
        if self.buf.walk_entry.is_none() {
            self.forget_replay();
            return;
        }
        let kept = self.buf.new_label();
        self.movq_gpr_xmm(SCR0, TOKEN);
        self.and32_ri(SCR0, SV_TAG_MASK);
        self.cmp32_ri(SCR0, 1);
        self.jcc(Cc::E, kept);
        self.forget_replay();
        self.buf.bind(kept);
    }
}

// @ref LLP 0032.002#2.4 — a recorded span is made of four-slot
// records. Both unused fields stay empty, and only internal object
// references in the first two fields point into the previous span.
fn copy_pairs(a: &mut X64Asm<'_>, keep: bool) {
    if std::is_x86_feature_detected!("avx512f")
        && std::env::var_os("IBEX_JIT_NO_WALK_WIDE").is_none()
    {
        return copy_wide(a);
    }
    if keep && std::is_x86_feature_detected!("avx2")
        && !std::is_x86_feature_detected!("avx512f")
        && std::env::var_os("IBEX_JIT_NO_WALK_AVX2").is_none()
    {
        copy_record(a);
    } else {
        copy_halves(a, keep);
    }
    for (i, x) in MASK.iter().enumerate() {
        a.movdqu_rm(*x, R_ROOTS, 80 + 16 * i as i32);
    }
}

fn copy_halves(a: &mut X64Asm<'_>, keep: bool) {
    let [base, bound, tags, delta, payload, offsets] = MASK;
    const {
        assert!(LIMIT < 65536 && SV_TAG_OBJECT == 0 && SV_EMPTY_BITS & SV_TAG_MASK != 0);
    }
    let zero = if keep { F_SCR1 } else { TOKEN };
    a.mov_ri32(SCR0, SV_TAG_MASK as i32);
    a.lea(SCR1, SCR2, -1);
    for (x, reg) in [(base, Rcx), (bound, SCR1), (tags, SCR0), (delta, SCR3)] {
        a.movq_xmm_gpr(x, reg);
        a.splat_dword(x);
    }
    a.xor32_rr(SCR0, SCR0);
    a.movq_xmm_gpr(zero, SCR0);
    a.add32_rr(SCR2, Rcx);
    let next = a.buf.new_label();
    a.buf.bind(next);
    a.movdqu_rm_sib(F_SCR0, R_CAGE, R9, 0);
    a.movdqu_rm_sib(payload, R_CAGE, R9, 16);
    a.movdqu_mr_sib(R_CAGE, R10, 1, 0, F_SCR0);
    a.movaps_rr(offsets, payload);
    a.psubd(offsets, base);
    // Each unsigned 32-bit difference is below the span length iff its
    // high word is zero and subtracting length-1 saturates its low word
    // to zero. A nonzero tag vetoes relocation even for an in-range word.
    a.psubusw(offsets, bound);
    a.movaps_rr(F_SCR0, payload);
    a.pand(F_SCR0, tags);
    a.por(offsets, F_SCR0);
    a.pcmpeqd(offsets, zero);
    a.pand(offsets, delta);
    a.paddd(payload, offsets);
    a.movdqu_mr_sib(R_CAGE, R10, 1, 16, payload);
    a.lea(R9, R9, 32);
    a.lea(R10, R10, 32);
    a.cmp32_rr(R9, SCR2);
    a.jcc(Cc::B, next);
}

// @ref LLP 0032.002#2.4 — one unaligned record per iteration.
// Only the two payload words (lanes 4 and 5) can receive a delta.
// The history path has already saved the updated counter from XMM15.
fn copy_record(a: &mut X64Asm<'_>) {
    const {
        assert!(LIMIT < 65536 && SV_TAG_OBJECT == 0 && SV_TAG_MASK == 7);
    }
    a.mov_ri32(SCR0, SV_TAG_MASK as i32);
    a.lea(SCR1, SCR2, -1);
    for (x, reg) in MASK.into_iter().zip([Rcx, SCR1, SCR0, SCR3]) {
        a.movq_xmm_gpr(x, reg);
    }
    a.lea_sib(R9, R_CAGE, Rcx, 1, 0);
    a.lea_sib(Rcx, R9, SCR2, 1, 0);
    a.add32_rr(R10, SCR2);
    a.buf.emit_bytes(&[0xc4, 0x41, 0x05, 0xef, 0xff]); // vpxor ymm15,ymm15,ymm15
    a.buf.emit_bytes(&[0xc4, 0x42, 0x7d, 0x58, 0xc0]); // vpbroadcastd ymm8,xmm8
    a.buf.emit_bytes(&[0xc4, 0x42, 0x7d, 0x58, 0xc9]); // vpbroadcastd ymm9,xmm9
    a.buf.emit_bytes(&[0xc4, 0x42, 0x7d, 0x58, 0xd2]); // vpbroadcastd ymm10,xmm10
    a.buf.emit_bytes(&[0xc4, 0x42, 0x7d, 0x58, 0xdb]); // vpbroadcastd ymm11,xmm11
    a.buf.emit_bytes(&[0xc4, 0x43, 0x05, 0x02, 0xdb, 0x30]); // vpblendd ymm11,ymm15,ymm11,0x30
    let next = a.buf.new_label();
    a.buf.bind(next);
    a.buf.emit_bytes(&[0xc4, 0x41, 0x7e, 0x6f, 0x21]); // vmovdqu ymm12,YMMWORD PTR [r9]
    a.buf.emit_bytes(&[0xc4, 0x41, 0x1d, 0xfa, 0xe8]); // vpsubd ymm13,ymm12,ymm8
    a.buf.emit_bytes(&[0xc4, 0x41, 0x1d, 0xdb, 0xf2]); // vpand ymm14,ymm12,ymm10
    a.buf.emit_bytes(&[0xc4, 0x41, 0x15, 0xd9, 0xe9]); // vpsubusw ymm13,ymm13,ymm9
    a.buf.emit_bytes(&[0xc4, 0x41, 0x15, 0xeb, 0xee]); // vpor ymm13,ymm13,ymm14
    a.buf.emit_bytes(&[0xc4, 0x41, 0x15, 0x76, 0xef]); // vpcmpeqd ymm13,ymm13,ymm15
    a.buf.emit_bytes(&[0xc4, 0x41, 0x15, 0xdb, 0xeb]); // vpand ymm13,ymm13,ymm11
    a.buf.emit_bytes(&[0xc4, 0x41, 0x1d, 0xfe, 0xe5]); // vpaddd ymm12,ymm12,ymm13
    a.buf.emit_bytes(&[0xc4, 0x41, 0x7e, 0x7f, 0x24, 0x31]); // vmovdqu YMMWORD PTR [r9+rsi*1],ymm12
    a.lea(R9, R9, 32);
    a.cmp_rr(R9, Rcx);
    a.jcc(Cc::B, next);
    a.buf.emit_bytes(&[0xc5, 0xf8, 0x77]); // vzeroupper
}

// @ref LLP 0032.002#2.4 — two complete four-slot records at a time.
// The mask selects only the two payload fields of each record. Rotating
// the unsigned difference right by three puts non-object tags above the
// bound, and divides aligned differences by eight without losing bits.
// ZMM16–20 and k1–2 do not alias any of the private proof registers.
fn copy_wide(a: &mut X64Asm<'_>) {
    const {
        assert!(SV_TAG_OBJECT == 0 && SV_TAG_MASK == 7);
    }
    a.mov32_rr(SCR0, SCR2);
    a.shr32_imm(SCR0, 3);
    a.buf.emit_bytes(&[0x62, 0xe2, 0x7d, 0x48, 0x7c, 0xc1]); // vpbroadcastd zmm16,ecx
    a.buf.emit_bytes(&[0x62, 0xe2, 0x7d, 0x48, 0x7c, 0xc8]); // vpbroadcastd zmm17,eax
    a.buf.emit_bytes(&[0x62, 0xe2, 0x7d, 0x48, 0x7c, 0xd6]); // vpbroadcastd zmm18,esi
    a.mov_ri32(SCR0, 0x3030);
    a.buf.emit_bytes(&[0xc5, 0xf8, 0x92, 0xc8]); // kmovw k1,eax
    a.lea_sib(R9, R_CAGE, Rcx, 1, 0);
    a.lea_sib(Rcx, R9, SCR2, 1, -64);
    a.add32_rr(R10, SCR2);
    let pair = |a: &mut X64Asm<'_>| {
        a.buf.emit_bytes(&[0x62, 0xc1, 0x7e, 0x48, 0x6f, 0x19]); // vmovdqu32 zmm19,[r9]
        a.buf.emit_bytes(&[0x62, 0xa1, 0x65, 0x40, 0xfa, 0xe0]); // vpsubd zmm20,zmm19,zmm16
        a.buf.emit_bytes(&[0x62, 0xb1, 0x5d, 0x40, 0x72, 0xc4, 3]); // vprord zmm20,zmm20,3
        a.buf.emit_bytes(&[0x62, 0xb3, 0x5d, 0x41, 0x1e, 0xd1, 1]); // vpcmpltud k2{k1},zmm20,zmm17
        a.buf.emit_bytes(&[0x62, 0xa1, 0x65, 0x42, 0xfe, 0xda]); // vpaddd zmm19{k2},zmm19,zmm18
        a.buf
            .emit_bytes(&[0x62, 0xc1, 0x7e, 0x48, 0x7f, 0x1c, 0x31]); // vmovdqu32 [r9+rsi],zmm19
    };
    let aligned = std::env::var_os("IBEX_JIT_NO_WALK_ALIGN").is_none();
    let last = if aligned {
        // Cover the prefix with the ordinary mask, then advance both
        // pointers by 64 minus the destination's cache-line offset.
        pair(a);
        a.mov_rr(SCR2, Rcx);
        a.lea_sib(Rcx, R9, SCR3, 1, 0);
        a.and32_ri(Rcx, 63);
        a.lea(R9, R9, 64);
        a.sub_rr(R9, Rcx);
        // The aligned vector begins that many words before the next
        // pair. Rotate the 16-bit payload mask left by the word offset.
        a.shr32_imm(Rcx, 2);
        a.buf.emit_bytes(&[0x66, 0xd3, 0xc0]); // rol ax,cl
        a.buf.emit_bytes(&[0xc5, 0xf8, 0x92, 0xc8]); // kmovw k1,eax
        SCR2
    } else {
        Rcx
    };
    let next = a.buf.new_label();
    a.buf.bind(next);
    pair(a);
    a.lea(R9, R9, 64);
    a.cmp_rr(R9, last);
    a.jcc(Cc::B, next);
    // End on the original record boundary. Overlap is safe because
    // both edge vectors read from the same immutable, disjoint source.
    if aligned {
        a.mov_ri32(SCR0, 0x3030);
        a.buf.emit_bytes(&[0xc5, 0xf8, 0x92, 0xc8]); // kmovw k1,eax
    }
    a.mov_rr(R9, last);
    pair(a);
}

#[cfg(test)]
#[test]
fn destination_hints_use_the_active_cage_and_stay_in_the_smallest_span() {
    use crate::arch::CodeBuf;

    // PREFETCHW is nonfaulting, so running the copy alone would not
    // catch an incorrect remapping of the cage register or displacement.
    for (local, rbx, rex, sib) in [
        (false, false, 0x43, 0x16), // [r14 + r10]
        (true, false, 0x43, 0x14),  // [r12 + r10]
        (true, true, 0x42, 0x13),   // [rbx + r10]
    ] {
        let mut buf = CodeBuf::new();
        buf.local_vm_base = local;
        buf.local_cage_rbx = rbx;
        prefetch_destination(&mut X64Asm::new(&mut buf));
        let mut expected = vec![rex, 0x0f, 0x0d, 0x0c, sib, rex, 0x0f, 0x0d, 0x4c, sib, 64];
        for offset in (128..MIN_SPAN).step_by(64) {
            expected.extend([rex, 0x0f, 0x0d, 0x8c, sib]);
            expected.extend(offset.to_le_bytes());
        }
        assert_eq!(buf.hot, expected);
    }
}

#[cfg(test)]
#[test]
fn wide_relocation_observes_tags_and_exact_span_bounds() {
    if std::is_x86_feature_detected!("avx512f") {
        check_relocation(copy_wide);
    }
}

#[cfg(test)]
#[test]
fn avx2_relocation_observes_tags_and_exact_span_bounds() {
    if std::is_x86_feature_detected!("avx2") {
        check_relocation(copy_record);
    }
}

#[cfg(test)]
fn check_relocation(copy_span: fn(&mut X64Asm<'_>)) {
    use crate::arch::CodeBuf;
    use crate::driver_jit::JitEngine;

    let mut jit = JitEngine::new(Default::default());
    for (local, rbx) in [(false, false), (true, false), (true, true)] {
        let mut buf = CodeBuf::new();
        buf.local_vm_base = local;
        buf.local_cage_rbx = rbx;
        let mut a = X64Asm::new(&mut buf);
        a.push(R_CAGE);
        a.mov_rr(R_CAGE, Rdi);
        a.mov32_rr(SCR3, SCR3);
        a.mov32_rr(SCR2, SCR2);
        a.mov32_rr(Rcx, Rcx);
        a.lea_sib(R10, Rcx, SCR3, 1, 0);
        copy_span(&mut a);
        a.mov32_rr(SCR0, R10);
        a.pop(R_CAGE);
        a.ret();
        let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
        // SAFETY: SysV arguments are cage, delta, length and source offset.
        // The fragment preserves the cage register and returns the fresh top.
        let copy: unsafe extern "C" fn(*mut u32, u32, u32, u32) -> u32 =
            unsafe { core::mem::transmute(entry) };
        for (len, delta, alignment) in (MIN_SPAN as u32..=LIMIT as u32)
            .step_by(32)
            .flat_map(|len| [len, len + 16].into_iter().map(move |delta| (len, delta)))
            .flat_map(|(len, delta)| (0..64).step_by(8).map(move |n| (len, delta, n)))
        {
            let mut words = vec![0x5a5a_5a5a; ((delta + len) / 4 + 48) as usize];
            let dst = (words.as_ptr() as usize + delta as usize) & 63;
            let base = 64 + ((64 + alignment - dst) & 63) as u32;
            let keys = [base, base - 8, base + len - 8, base + len, 0, u32::MAX];
            for i in 0..len / 4 {
                // In-range words in headers and empty fields must survive too.
                words[((base / 4) + i) as usize] = match (i / 8 + i % 2) % 14 {
                    n if n < 6 => keys[n as usize],
                    n => base + n - 6,
                };
            }
            let mut expected = words.clone();
            for off in (0..len).step_by(4) {
                let x = words[((base + off) / 4) as usize];
                let internal = x & 7 == 0 && (base..base + len).contains(&x);
                expected[((base + delta + off) / 4) as usize] =
                    if matches!(off % 32, 16 | 20) && internal {
                        x + delta
                    } else {
                        x
                    };
            }
            // SAFETY: both disjoint spans plus canary words are in the buffer.
            let top = unsafe { copy(words.as_mut_ptr(), delta, len, base) };
            assert_eq!(top, base + delta + len);
            assert_eq!(words, expected, "len={len}, local={local}, alignment={alignment}");
        }
    }
}
