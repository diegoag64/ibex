use super::{assert_selected_fuel_parity, compile_js};

#[test]
fn edit_distance_rows_preserve_stores_lookups_and_backedge_fuel() {
    let source = include_str!("../fixtures/edit_distance_row.js");
    let ibc = compile_js(source);
    let call = " = ibex_aot_edit_row(vm, cage,";
    assert_eq!(
        ibex_aot::emit_c_module(&ibc).unwrap().matches(call).count(),
        1
    );
    for changed in [
        source.replace("previous + j + 1", "previous + j + 2"),
        source.replace(
            "const different =",
            "minimum = Number(minimum); const different =",
        ),
        source
            .replace("return minimum;", "return minimum + last;")
            .replace("for (let j", "let last = 0; for (let j")
            .replace("if (distance", "last = insert; if (distance"),
    ] {
        assert!(
            !ibex_aot::emit_c_module(&compile_js(&changed))
                .unwrap()
                .contains(call)
        );
    }
    let locked = "1/0/3|1/0/2|0/1/1|NaN/1/2|2/2/2|-1/1/undefined|0/0/0|3/3/3|1";
    let unlocked = format!("{locked}|stop|3|1|21|0");
    assert_selected_fuel_parity(
        &ibc,
        &[b"update"],
        &[(&[], locked), (&["--no-lockdown"], &unlocked)],
    );
}

#[test]
fn ascii_prefix_preserves_code_units_stores_and_backedge_fuel() {
    let ibc = compile_js(include_str!("../fixtures/ascii_prefix.js"));
    let view = ibex_bc::verify_module_header(&ibc).unwrap();
    let c = ibex_aot::emit_c_module(&ibc).unwrap();
    for (name, expected) in [
        ("countBytes", true),
        ("putBytes", true),
        ("liveTemp", false),
        ("skipAhead", false),
    ] {
        let id = (0..view.header.num_functions)
            .find(|&id| {
                let function = view.function_meta(id).unwrap();
                view.string_entry(function.name_str)
                    .is_some_and(|s| s.raw == name.as_bytes())
            })
            .unwrap();
        let signature = format!("_fn_{id}(VmState *vm, CallFrame *fp, uint64_t *out_ret) {{");
        let body = c
            .split_once(&signature)
            .unwrap()
            .1
            .split("\n}")
            .next()
            .unwrap();
        assert_eq!(
            body.contains("ibex_aot_ascii_prefix(vm,"),
            expected,
            "{name}"
        );
    }
    const BASE: &str = concat!(
        "0/3/0/0,|1/4/65/1,65|7/10/700/7,103|8/11/420/8,56|",
        "4/6/324/5,99|4/5/248/4,120|6/5/256/6,57010|303/306/29694/303,99|263/265/25445/264,233|",
        "8|0,0,0,65,66|4|,65,66,67|4|0=97,1=98,2=99,3=100|",
        "6|5|0,7,128,7,7|8|5|0,66,66,66,66|4|4|8|",
        "64,65,66,67,66|6|0,65,66|3|0|7",
    );
    let unlocked = format!("{BASE}|6|4|7,128,7,7|8|4|4|97,98,99,100|8|4|4");
    assert_selected_fuel_parity(
        &ibc,
        &[b"countBytes", b"putBytes", b"liveTemp", b"skipAhead"],
        &[(&[], BASE), (&["--no-lockdown"], &unlocked)],
    );
}

#[test]
fn ascii_decode_preserves_push_spread_flushes_and_fuel() {
    let source = include_str!("../fixtures/ascii_decode.js");
    let ibc = compile_js(source);
    let call = " = ibex_aot_append_ascii(vm,";
    let c = ibex_aot::emit_c_module(&ibc).unwrap();
    assert_eq!(c.matches(call).count(), 1);
    assert!(c.contains("if (!ibex_aot_try_char_apply(vm,"));
    for changed in [
        source.replace("byte & 128", "byte & 64"),
        source.replace("units.push(byte);", "units.push(byte + 1);"),
        source.replace("units.length >= flushAt", "units.length > flushAt"),
    ] {
        assert!(!ibex_aot::emit_c_module(&compile_js(&changed)).unwrap().contains(call));
    }
    let locked = "ABCDE?|?ABCDE?|?Z|FG|HI|20|256|K|1";
    let unlocked = format!("{locked}|BCD|3|other");
    assert_selected_fuel_parity(
        &ibc,
        &[b"readText", b"spread"],
        &[(&[], locked), (&["--no-lockdown"], &unlocked)],
    );
}
