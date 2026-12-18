use super::{assert_selected_fuel_parity, compile_js};

#[test]
fn indexed_buffer_walk_preserves_side_exits_calls_and_fuel() {
    let src = include_str!("../fixtures/indexed_walk.js");
    let ibc = compile_js(src);
    let compiled = ibex_aot::emit_c_module(&ibc).unwrap();
    let marker = "/* read-only indexed buffer walk */";
    assert_eq!(compiled.matches(marker).count(), 3);
    let write = src.replace(
        "const value = weights[pos];",
        "weights[pos] = 1; const value = weights[pos];",
    );
    assert_eq!(
        ibex_aot::emit_c_module(&compile_js(&write))
            .unwrap()
            .matches(marker)
            .count(),
        2
    );
    let expected =
        "14|14|14|14|NaN|61|20|1|13|3|changed|4|866|14|NaN|7|5|5|Infinity|NaN|17|NaN|41|NaN|NaN|58";
    assert_selected_fuel_parity(&ibc, &[b"walk", b"scored", b"mixed"], &[(&[], expected)]);
}
