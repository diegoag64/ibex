//! @ref LLP 0032.003#2.3 — reload captures before and between paired calls.
use super::*;

#[cfg(test)]
thread_local! {
    static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(super) fn emit(a: &mut X64Asm<'_>, cell: u8, miss: Label) {
    if a.buf.active != Section::Hot || std::env::var_os("IBEX_JIT_NO_CAPTURE_UNPACK").is_some() {
        read_cell(a, REGS, cell, miss);
        return;
    }
    const {
        assert!(VAL_PTAG_CELL == 0xffff_0000_0000_0000);
        assert!(VAL_PTAG_MASK == VAL_PTAG_CELL);
    }
    a.cmp16_mi8(REGS, offset(cell) + 6, -1);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR0, REGS, offset(cell));
    forward::cell_value(a, miss);
    // @ref LLP 0032.002#2.4 — a failed prediction leaves the packed word intact.
    forward::unpack(a, SV_TAG_OBJECT);
    #[cfg(test)]
    EMITTED.set(true);
}

#[test]
fn changed_capture_rechecks_live_values_in_closure_prefix() {
    EMITTED.set(false);
    super::super::tests::compare_refill(
        r#"
        function bind(items, seed) {
            var current = seed;
            function scan(i, y) {
                var value, held, next;
                held = current;
                value = items[i];
                next = function(x, t) { return [held, value, next, x, t]; };
                return next(value, y);
            }
            return [scan, function(v) { current = v; }];
        }
        var a = {}, pair = bind([1, 0, {}], a), scan = pair[0];
        for (var i = 0; i < 30; i++) print(scan(i & 1, i)[0] === a);
        for (const v of [null, 123, "x", Symbol("s"), false, undefined, 2n, Math.PI,
                         -268435456, 268435456, -0, NaN, new Proxy({}, {})]) {
            pair[1](v);
            var result = scan(0, 3);
            print(Object.is(result[0], v), result[1], result[4]);
        }
        "#,
        None,
        2,
        0,
    );
    if std::env::var_os("IBEX_JIT_NO_CAPTURE_UNPACK").is_none()
        && std::env::var_os("IBEX_JIT_NO_CAPTURE_REGION").is_none()
        && std::env::var_os("IBEX_JIT_NO_POP_CELLS").is_none()
    {
        assert!(EMITTED.get());
    }
}
