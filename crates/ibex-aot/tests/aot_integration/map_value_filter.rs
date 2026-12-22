use super::{assert_selected_fuel_parity, compile_js};

#[test]
fn map_value_filter_preserves_iteration_getters_and_fuel() {
    let ibc = compile_js(include_str!("../fixtures/map_value_filter.js"));
    let generated = ibex_aot::emit_c_module(&ibc).unwrap();
    assert!(generated.contains(" = aot_skip_map_value_rejects(vm, cage, r"));
    let expected = "0,17,34,51,68,||0,17,51,68,|latin,|wide,|number,|0,17,51,68,getter,added,|1|2,|getter threw";
    assert_selected_fuel_parity(&ibc, &[b"matches"], &[(&[], expected)]);
}
