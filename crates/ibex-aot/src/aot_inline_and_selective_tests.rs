use super::*;

#[test]
fn get_upval_load_cell_and_unpack_sv_are_always_inlined() {
    // Large loopless closure body (>512B bytecode -> triggers `use_ool_helpers = true`)
    // reading a mutable captured variable (`GetUpval` + `LoadCell`).
    let mut src = String::from("let captured = 1;\nfunction big(o) {\n  let s = captured;\n");
    for i in 0..40 {
        src.push_str(&format!("  s += o.p{i} + captured;\n"));
    }
    src.push_str("  return s;\n}\ncaptured = 2;\nbig({");
    for i in 0..40 {
        src.push_str(&format!("p{i}:{i},"));
    }
    src.push_str("});\n");

    let ibc = ibex_compile::compile_source(&src, &ibex_compile::CompileOptions::default())
        .expect("compile_source failed");
    let c_src = emit_c_module_with_options(&ibc, &EmitOptions::default())
        .expect("emit_c_module_with_options failed");
    let body_start = c_src
        .find("IBEX_AOT_FN_LINK int32_t ")
        .or_else(|| c_src.find("IBEX_AOT_FN_LINK __attribute__"))
        .expect("expected at least one emitted AOT function");
    let bodies = &c_src[body_start..];
    assert!(
        !bodies.contains("#define unpack_sv "),
        "unpack_sv must remain inline, never redirected to OOL helper"
    );
    assert!(
        !bodies.contains("_ool_get_upval("),
        "GetUpval must always emit inline memcpy + unpack_sv"
    );
    assert!(
        !bodies.contains("_ool_load_cell("),
        "LoadCell must always emit inline memcpy + unpack_sv"
    );
}

#[test]
fn selective_aot_keeps_inline_pics_on_loopless_hot_fns_in_large_modules() {
    // Build a large module (>96 functions, >128B hot fn) so full-module AOT triggers
    // `large_unselected` compact_ics, while selective AOT (`compile_mask: Some(...)`) keeps
    // inline GetById PICs on selected loopless hot fns.
    let mut src = String::new();
    for i in 0..100 {
        src.push_str(&format!("function pad{i}(x) {{ return x + {i}; }}\n"));
    }
    src.push_str("function hotRead(o) {\n  let s = o.a;\n");
    for i in 0..24 {
        src.push_str(&format!("  s += o.p{i};\n"));
    }
    src.push_str("  return s;\n}\nhotRead({ a: 1 });\n");

    let ibc = ibex_compile::compile_source(&src, &ibex_compile::CompileOptions::default())
        .expect("compile_source failed");
    let view = ibex_bc::verify_module_header(&ibc).expect("verify header");
    assert!(view.header.num_functions > 96);

    let hot_id = (0..view.header.num_functions)
        .find(|&id| {
            view.function_meta(id)
                .and_then(|m| view.string_entry(m.name_str))
                .is_some_and(|se| !se.is_two_byte && se.raw == b"hotRead")
        })
        .expect("hotRead fn_id");
    assert!(view.function_meta(hot_id).unwrap().code_len > 128);

    let mut mask = vec![false; view.header.num_functions as usize];
    mask[hot_id as usize] = true;

    let full_c = emit_c_module_with_options(&ibc, &EmitOptions::default()).expect("full emit");
    let sel_c = emit_c_module_with_options(
        &ibc,
        &EmitOptions { compile_mask: Some(mask), ..EmitOptions::default() },
    )
    .expect("selective emit");

    let extract_fn = |c: &str| -> String {
        let sig = format!(
            "IBEX_AOT_FN_LINK int32_t ibex_aot_fn_{hot_id}(VmState *vm, CallFrame *fp, uint64_t *out_ret) {{"
        );
        let start = c.find(&sig).expect("fn body");
        let rest = &c[start..];
        let body = &rest[sig.len()..];
        let end = body
            .find("\nIBEX_AOT_FN_LINK ")
            .or_else(|| body.find("\nstatic const IbexAotFn "))
            .map_or(rest.len(), |i| sig.len() + i);
        rest[..end].to_string()
    };

    let full_body = extract_fn(&full_c);
    let sel_body = extract_fn(&sel_c);
    assert!(
        full_body.contains("#define inline_truthy") && !full_body.contains("_cse_hdr_0"),
        "full-module AOT should still use compact_ics/OOL on unselected fns when num_functions > 96 and code_len > 128"
    );
    assert!(
        !sel_body.contains("#define inline_truthy") && sel_body.contains("_cse_hdr_0"),
        "selective AOT must NOT force compact_ics/OOL on selected loopless hot fns"
    );
}
