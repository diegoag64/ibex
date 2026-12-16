//! @ref LLP 0032.003#2.3 — read a live constructor and consume the direct test.
use super::*;

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

// Predict only the capacity and overflow index. Global definitions may
// change the shape even when the constructor stays in the same slot.
// The current function's first cache entry must still describe that read.
pub(super) fn global(
    a: &mut X64Asm<'_>,
    ic: u8,
    atom: u16,
    hot: Option<access::Global>,
    miss: Label,
) {
    let done = a.buf.new_label();
    if let Some(access::Global::Overflow { cap, slot, .. }) = hot {
        #[cfg(test)]
        EMITTED.set(EMITTED.get() | 1);
        let slow = a.buf.new_label();
        let pic = Gpr::Rdi;
        a.mov_rm64(pic, Gpr::Rbp, OFF_FM_PTR);
        a.mov_rm64(pic, pic, FM_OFF_ICS as i32);
        access::live_overflow(a, ic, cap, slot, slow);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        a.buf.set_section(Section::Far);
        a.buf.bind(slow);
    }
    // Every other case keeps the full shared probe and its original exit.
    a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR1);
    a.mov_ri32(SCR2, i32::from(ic) * SIZE_PIC4 as i32);
    a.mov_ri32(Gpr::Rdi, i32::from(atom));
    call_vm_stub(a, JitStubId::GetById, SCR1);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, miss);
    for bad in [VAL_ETAG_UNDEFINED, VAL_ETAG_EMPTY] {
        a.mov_ri64(SCR1, bad);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::E, miss);
    }
    if matches!(hot, Some(access::Global::Overflow { .. })) {
        a.jmp(done);
        a.buf.set_section(Section::Hot);
    }
    a.buf.bind(done);
}

// Only a forward branch with no side entry may use this result directly.
// Both successors still see the guest boolean before any subsequent exit.
pub(super) fn finish(a: &mut X64Asm<'_>, result: u8, primitive: Label, target: Option<Label>) {
    a.mov_ri64(SCR0, VAL_ETAG_TRUE);
    if let Some(target) = target {
        #[cfg(test)]
        EMITTED.set(EMITTED.get() | 2);
        a.mov_mr64(REGS, offset(result), SCR0);
        a.buf.set_section(Section::Far);
        a.buf.bind(primitive);
        a.mov_ri64(SCR0, VAL_ETAG_FALSE);
        a.mov_mr64(REGS, offset(result), SCR0);
        a.jmp(target);
        a.buf.set_section(Section::Hot);
    } else {
        let done = a.buf.new_label();
        a.jmp(done);
        a.buf.bind(primitive);
        a.mov_ri64(SCR0, VAL_ETAG_FALSE);
        a.buf.bind(done);
        a.mov_mr64(REGS, offset(result), SCR0);
    }
}

#[cfg(test)]
fn check_emitted() {
    let enabled = std::env::var_os("IBEX_JIT_NO_LIVE_CHAIN").is_none()
        && std::env::var_os("IBEX_JIT_NO_CAPTURE_CHECKS").is_none();
    assert_eq!(
        EMITTED.get() & 1 != 0,
        enabled && std::env::var_os("IBEX_JIT_NO_CAPTURE_GLOBAL").is_none()
    );
    assert_eq!(EMITTED.get() & 2 != 0, enabled);
}

#[cfg(test)]
#[test]
fn captured_selector_rechecks_constructor_and_resumes_getters_once() {
    EMITTED.set(0);
    super::DIRECT_TEST.set(false);
    super::DIRECT_INDEX.set(false);
    super::STORED.set(0);
    // Force the constructor beyond the global object's inline slots.
    let mut padding = String::new();
    for n in 0..80 {
        use std::fmt::Write;
        write!(padding, "var pad{n};").unwrap();
    }
    // Stress collection can retire the region after eight nursery misses.
    super::super::tests::compare_refill(
        &format!(
            "{}{}",
            padding,
            r#"
            function Box(k) { this.index = k; }
            function bind(values, extra) {
                return function select(node, a) {
                    var next, value, index;
                    if (node instanceof Box) {
                        index = node.index;
                        value = values[index];
                        next = function() { return [index, node, value, extra, a, next]; };
                        return next;
                    }
                    return null;
                };
            }
            let values = [{}, 12], pick = bind(values, 17), b = new Box(1);
            let reads = 0, hooks = 0;
            for (let i=0; i<24; i++) {
                let f = pick(b, i), row = f();
                if (row[0] !== 1 || row[1] !== b || row[2] !== 12 || row[3] !== 17 ||
                    row[4] !== i || row[5] !== f) throw 1;
            }
            globalThis.changeLayout = 1;
            print(pick(null, 0), pick(7, 0), pick(b, 5)()[4]);
            let orig = Box;
            Box = function Other() {};
            print(pick(b, 6), pick(new Box(), 7)()[4]);
            Box = orig;
            print(pick(b, 8)()[4]);
            for (let item of [-268435456, 268435455, b, values, {}, -1, null, undefined,
                              false, 0.25, -0, 268435456, -268435457, true, "key", Symbol("s")]) {
                values[1] = item;
                if (!Object.is(pick(b, 0)()[2], item)) throw 2;
            }
            let saved = pick(b, 23);
            let prior = values[1];
            for (let index of [-0, 0.25, 0, 1]) {
                b.index = index;
                let [k, owner, v] = pick(b, 0)();
                if (!Object.is(k, index) || owner !== b || !Object.is(v, values[index])) throw 3;
            }
            if (saved()[0] !== 1 || saved()[2] !== prior || saved()[4] !== 23) throw 4;
            delete values[1];
            print(pick(b, 0)()[2]);
            let inherited = Object.create(Array.prototype);
            Object.defineProperty(inherited, "1", {get() { ++reads; throw 17; }});
            Object.setPrototypeOf(values, inherited);
            try { pick(b, 0); throw 18; } catch (x) { if (x !== 17 || reads !== 1) throw x; }
            Object.defineProperty(values, "1", {get() { return ++reads; }});
            print(pick(b, 0)()[2], reads);
            b.index = {toString() { reads++; return "1"; }};
            print(pick(b, 0)()[2], reads);
            b.index = 1;
            let derived = Object.create(b);
            print(pick(derived, 0)()[2]);
            Object.defineProperty(b, 'index', {get(){ reads++; return 0; }});
            print(pick(b, 0)()[2], reads);
            Box.prototype = {};
            print(pick(b, 0));
            Object.defineProperty(Box, Symbol.hasInstance, {value(x) { hooks++; return x === b; }});
            print(pick(b, 0)()[2], reads, hooks);
            Box = 17;
            try { pick(b, 0); } catch (e) { print(e instanceof TypeError, reads, hooks); }
            "#
        ),
        None,
        2,
        0,
    );
    if std::env::var_os("IBEX_JIT_NO_POP_CELLS").is_some()
        || std::env::var_os("IBEX_JIT_NO_CAPTURE_REGION").is_some()
    {
        assert_eq!(EMITTED.get(), 0);
        return;
    }
    assert_eq!(
        super::STORED.get() & 4 != 0,
        std::env::var_os("IBEX_JIT_NO_CAPTURE_GLOBAL").is_none()
    );
    check_emitted();
    let stored = std::env::var_os("IBEX_JIT_NO_CAPTURE_STORE").is_none();
    if std::env::var_os("IBEX_JIT_NO_CAPTURE_CHECKS").is_none() {
        assert!(super::DIRECT_TEST.get());
        assert_eq!(super::STORED.get() & 1 != 0, stored);
    }
    if std::env::var_os("IBEX_JIT_NO_CAPTURE_INDEX").is_none() {
        assert!(super::DIRECT_INDEX.get());
        assert_eq!(super::STORED.get() & 2 != 0, stored);
        assert_eq!(
            super::STORED.get() & 8 != 0,
            stored && std::env::var_os("IBEX_JIT_NO_CELL_EXPAND").is_none()
        );
    }
}
