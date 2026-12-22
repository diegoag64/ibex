//! Tests for `String.prototype.isWellFormed` and `String.prototype.toWellFormed`
//! (ES2024 §22.1.3.9 / §22.1.3.30, GitHub issue #3).

use ibex_compile::{CompileOptions, compile_source};
use ibex_vm::{Vm, VmConfig};

fn eval(src: &str) -> String {
    let ibc = compile_source(src, &CompileOptions::default()).expect("compile");
    let mut vm = Vm::new(VmConfig {
        fuel_budget: 20_000_000,
        ..VmConfig::default()
    })
    .expect("vm");
    let _ = vm.run_module(ibc).expect("run");
    let v = vm.get_global("__out");
    vm.format_value(v)
}

#[test]
fn is_well_formed_and_to_well_formed_cover_all_surrogate_cases() {
    let out = eval(
        r#"
        const cases = [
            // ASCII & empty (one-byte fast path)
            ["", true, ""],
            ["hello world", true, "hello world"],
            // Well-formed two-byte strings (BMP non-Latin-1 + valid surrogate pairs)
            ["日本語テスト", true, "日本語テスト"],
            ["🔔🚀🎉", true, "🔔🚀🎉"],
            ["a🔔b🚀c", true, "a🔔b🚀c"],
            // Lone high surrogate (leading, middle, trailing)
            ["\uD800", false, "\uFFFD"],
            ["\uD800abc", false, "\uFFFDabc"],
            ["abc\uD800def", false, "abc\uFFFDdef"],
            ["abc\uD800", false, "abc\uFFFD"],
            ["\uDBFF", false, "\uFFFD"],
            // Lone low surrogate (leading, middle, trailing)
            ["\uDC00", false, "\uFFFD"],
            ["\uDC00abc", false, "\uFFFDabc"],
            ["abc\uDC00def", false, "abc\uFFFDdef"],
            ["abc\uDC00", false, "abc\uFFFD"],
            ["\uDFFF", false, "\uFFFD"],
            // Reversed surrogate pair (low followed by high)
            ["\uDC00\uD800", false, "\uFFFD\uFFFD"],
            // Consecutive high surrogates followed by a low surrogate: first is lone, second pairs
            ["\uD83D\uD83D\uDD14", false, "\uFFFD🔔"],
            // Valid pair followed by lone high and lone low
            ["🔔\uD800x\uDC00🚀", false, "🔔\uFFFDx\uFFFD🚀"],
            // Two consecutive lone highs
            ["\uD800\uD801", false, "\uFFFD\uFFFD"],
        ];
        const failures = [];
        for (let idx = 0; idx < cases.length; idx++) {
            const [input, expectedWell, expectedFixed] = cases[idx];
            const gotWell = input.isWellFormed();
            const gotFixed = input.toWellFormed();
            if (gotWell !== expectedWell) {
                failures.push(`case ${idx} isWellFormed: got ${gotWell}, want ${expectedWell}`);
            }
            if (gotFixed !== expectedFixed) {
                failures.push(`case ${idx} toWellFormed: got ${gotFixed.length} != ${expectedFixed.length}`);
            }
            if (!gotFixed.isWellFormed()) {
                failures.push(`case ${idx} toWellFormed result not well-formed`);
            }
        }
        // Non-string `this` coercion & null/undefined TypeError
        let nullThrew = false;
        try { String.prototype.isWellFormed.call(null); } catch (e) { nullThrew = e instanceof TypeError; }
        let undefThrew = false;
        try { String.prototype.toWellFormed.call(undefined); } catch (e) { undefThrew = e instanceof TypeError; }
        const numWell = String.prototype.isWellFormed.call(12345);
        const objFixed = String.prototype.toWellFormed.call({ toString() { return "a\uD800b"; } });
        globalThis.__out = JSON.stringify({ failures, nullThrew, undefThrew, numWell, objFixed });
        "#,
    );
    assert_eq!(
        out,
        "{\"failures\":[],\"nullThrew\":true,\"undefThrew\":true,\"numWell\":true,\"objFixed\":\"a\u{FFFD}b\"}"
    );
}

#[test]
fn well_formed_two_byte_string_is_returned_without_reallocation() {
    // Also exercises repeated calls on a well-formed two-byte string under a tight heap cap:
    // neither `isWellFormed()` nor `toWellFormed()` should allocate on the VM heap.
    let ibc = compile_source(
        r#"
        const s = "🔔 ".repeat(1000);
        let ok = true;
        for (let i = 0; i < 10_000; i++) {
            if (!s.isWellFormed()) ok = false;
            if (s.toWellFormed() !== s) ok = false;
        }
        globalThis.__out = ok ? "ok" : "fail";
        "#,
        &CompileOptions::default(),
    )
    .expect("compile");
    let mut vm = Vm::new(VmConfig {
        max_heap_bytes: 8 * 1024 * 1024,
        fuel_budget: 20_000_000,
        ..VmConfig::default()
    })
    .expect("vm");
    let _ = vm.run_module(ibc).expect("run");
    let out_val = vm.get_global("__out");
    assert_eq!(vm.format_value(out_val), "ok");
}

#[test]
#[ignore]
fn bench_two_byte_well_formed() {
    let ibc = compile_source(
        r#"
        const s = "🔔 ".repeat(1000); // 3,000 UTF-16 code units
        let count = 0;
        for (let i = 0; i < 100_000; i++) {
            if (s.isWellFormed()) count++;
        }
        for (let i = 0; i < 100_000; i++) {
            if (s.toWellFormed().length === 3000) count++;
        }
        globalThis.__out = String(count);
        "#,
        &CompileOptions::default(),
    )
    .expect("compile");
    let mut vm = Vm::new(VmConfig {
        fuel_budget: 200_000_000,
        ..VmConfig::default()
    })
    .expect("vm");
    let t0 = std::time::Instant::now();
    let _ = vm.run_module(ibc).expect("run");
    let elapsed = t0.elapsed();
    let out_val = vm.get_global("__out");
    assert_eq!(vm.format_value(out_val), "200000");
    println!(
        "bench_two_byte_well_formed (100k isWellFormed + 100k toWellFormed on 3000-unit emoji str): {elapsed:?}"
    );
}

#[test]
fn code_point_at_reads_one_or_two_units_after_index_coercion() {
    let out = eval(
        r#"
        let order = '';
        const receiver = {toString() { order += 's'; return '\ud800'; }};
        const index = {valueOf() { order += 'i'; 'x'.repeat(20000); return 0; }};
        const latin = 'é'.repeat(20000);
        const pair = latin + '🚀';
        globalThis.__out = JSON.stringify([
          String.prototype.codePointAt.call(receiver, index), order,
          latin.codePointAt(19999), pair.codePointAt(20000.5), pair.codePointAt(20001),
          pair.codePointAt(20002), pair.codePointAt(Infinity), pair.codePointAt(-1),
          '\ud800a'.codePointAt(), 'A'.codePointAt(NaN), 'A'.codePointAt(-0.5),
          String.prototype.codePointAt.call(123, 1)
        ]);
        "#,
    );
    assert_eq!(out, r#"[55296,"si",233,128640,56960,null,null,null,55296,65,65,50]"#);
}
