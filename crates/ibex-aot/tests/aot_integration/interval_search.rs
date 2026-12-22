use super::{assert_selected_fuel_parity, compile_js};

#[test]
fn interval_search_preserves_bounds_reads_and_pause_sites() {
    let source = include_str!("../fixtures/interval_search.js");
    let ibc = compile_js(source);
    let code = ibex_aot::emit_c_module(&ibc).unwrap();
    let marker = "const double key = u64_to_f64(";
    assert_eq!(code.matches(marker).count(), 1);

    let live_mid = source.replace("return 1 / low;", "return mid;");
    let code = ibex_aot::emit_c_module(&compile_js(&live_mid)).unwrap();
    assert!(!code.contains(marker));

    assert_selected_fuel_parity(
        &ibc,
        &[b"bucket"],
        &[(
            &[],
            "Infinity|Infinity|1|0.5|0.25|0.25|0.16666666666666666|0.14285714285714285|0.25|0.125|-Infinity|0.5|0.5|0.6666666666666666|2",
        )],
    );
}
