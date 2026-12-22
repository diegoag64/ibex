use super::{assert_selected_fuel_parity, compile_js};

#[test]
fn enumerable_record_comparison_guards_and_fuel() {
    let src = include_str!("../fixtures/record_diff.js");
    let ibc = compile_js(src);
    let marker = "if (ibex_aot_record_differences(";
    assert_eq!(
        ibex_aot::emit_c_module(&ibc)
            .unwrap()
            .matches(marker)
            .count(),
        2
    );
    for changed in [
        src.replacen("return count;", "return count + a.length;", 1),
        src.replacen("!(k in right)", "!(k in left)", 1),
        src.replacen("left[k] !== right[k]", "left[k] !== right[i]", 1),
        src.replacen("if (k !==", "left.extra = i; if (k !==", 1),
        src.replacen("if (k !==", "if (k !== \"different\" && k !==", 1),
    ] {
        assert_eq!(
            ibex_aot::emit_c_module(&compile_js(&changed))
                .unwrap()
                .matches(marker)
                .count(),
            1
        );
    }
    let expected = "1|1|1|1|1|1|1|1|5|9007199254740992|0|2|0|1|0|20|0|1|2|0|1|0|krh|3|4|TypeError";
    let unlocked = format!("{expected}|0|2");
    assert_selected_fuel_parity(
        &ibc,
        &[b"changes", b"nested"],
        &[(&[], expected), (&["--no-lockdown"], &unlocked)],
    );
}
