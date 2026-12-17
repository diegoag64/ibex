//! LLP 0032 lowering, getter, de-speculation and OSR cases of the end-to-end JIT suite.

use super::*;

/// LLP 0032.000 verification tests:
/// - `NewCell` nursery bump + `DefineOwn` + generic `CallBuiltin` (`CopyDataProperties`, `RegExpLitTest`, `ObjectRest` 6-arg)
/// - `Call` with `argc = 9` (`> 8` variable stack arg buffer)
/// - `CompactGetById` return code `2` (prototype getter invocation) under `--step-fuel 7` & `gc_stress=true`
/// - Per-PC de-speculation recompile (`despec_pcs`) on polymorphic `GetById` + string indexing `str[pos]` (inline + slice + OOB)
/// - Active-prefix `jit_root_stack` GC scan (`VmRoots::jit_root_active_len`) under `gc_stress=true`
#[cfg(feature = "jit")]
#[test]
fn jit_x86_64_llp0032_000_no_cliff_lowering_getters_despec_and_step_fuel() {
    let cases: &[(&str, &str)] = &[
        (
            "new_cell_define_own_copy_data_props_regexp_lit_and_argc9",
            r#"
            "use strict";
            function sum9(a, b, c, d, e, f, g, h, i) {
                return a + b + c + d + e + f + g + h + i;
            }
            function work(base, tag, n) {
                let acc = 0;
                function bump(k) { acc = (acc + k) | 0; }
                for (let i = 0; i < n; i++) {
                    bump(i & 7);
                    const merged = { ...base, extra: i, tag };
                    const { a: _a, b: _b, c: _c, d: _d, ...rest } = merged;
                    const reOk = /^[a-z]+$/.test(tag) ? 1 : 0;
                    const s9 = sum9(1, 2, 3, 4, 5, 6, 7, 8, i & 3);
                    for (let j = 0; j < 4; j++) {
                        acc = (acc + ((i * 3 + j) ^ (s9 & 31))) | 0;
                    }
                    acc = (acc + merged.extra + (rest.extra | 0) + reOk) | 0;
                }
                return acc;
            }
            const base = { a: 1, b: 2, c: 3, d: 4, e: 5 };
            let out = 0;
            for (let r = 0; r < 14; r++) {
                out = (out + work(base, (r & 1) ? "alpha" : "123", 6)) | 0;
            }
            out;
            "#,
        ),
        (
            "getter_rc2_polymorphic_despec_and_string_indexing",
            r#"
            "use strict";
            class Bag {
                constructor(n) { this._n = n; }
                get size() {
                    let s = this._n;
                    for (let i = 0; i < 3; i++) s += i;
                    return s;
                }
            }
            function scan(objs, strs, bag) {
                let acc = 0;
                for (let i = 0; i < objs.length; i++) {
                    const o = objs[i];
                    const s = strs[i];
                    const c0 = s[0];
                    const oob = s[99];
                    acc = (acc + o.val + bag.size + (c0 ? c0.charCodeAt(0) : 0) + (oob === undefined ? 1 : 0)) | 0;
                }
                return acc;
            }
            const bag = new Bag(5);
            const objs = [
                { val: 1, a: 0 },
                { b: 0, val: 2 },
                { c: 0, d: 0, val: 3 },
                { e: 0, f: 0, g: 0, val: 4 },
                { h: 0, i: 0, j: 0, k: 0, val: 5 },
            ];
            const big = "abcdefghijklmnopqrstuvwxyz0123456789";
            const strs = ["abc", big.slice(4, 18), "z", big.slice(10, 25), "xy"];
            let tot = 0;
            for (let k = 0; k < 24; k++) tot = (tot + scan(objs, strs, bag)) | 0;
            tot;
            "#,
        ),
    ];

    for &(name, src) in cases {
        let (interp_out, interp_fuel) = run_interp(src, None, false);
        let (jit_out, jit_fuel, compiled) = run_jit(src, 3, false, true);
        // Only the x86-64 backend lowers `LoadStr`; elsewhere the JIT declines this case's hot function.
        assert!(compiled >= 1 || (cfg!(not(target_arch = "x86_64")) && name == "new_cell_define_own_copy_data_props_regexp_lit_and_argc9"), "llp0032.000 case '{name}' expected >=1 compiled fn");
        assert_eq!(jit_out, interp_out, "llp0032.000 case '{name}' output mismatch");
        assert_eq!(jit_fuel, interp_fuel, "llp0032.000 case '{name}' fuel_spent mismatch");

        let (interp_gc_out, interp_gc_fuel) = run_interp(src, None, true);
        let (jit_gc_out, jit_gc_fuel, _) = run_jit(src, 3, true, true);
        assert_eq!(interp_gc_out, interp_out);
        assert_eq!(jit_gc_out, interp_out, "llp0032.000 case '{name}' GC_STRESS mismatch");
        assert_eq!(jit_gc_fuel, interp_gc_fuel, "llp0032.000 case '{name}' GC_STRESS fuel mismatch");

        let ibc = compile_source(src, &CompileOptions::default()).unwrap();
        let mut ivm = vm_with_fuel(7);
        let mut iout = ivm.run_module_stepped(ibc.clone()).unwrap();
        while matches!(iout, RunOutcome::OutOfFuel) {
            iout = ivm.resume_with_fuel(7).unwrap();
        }
        let RunOutcome::Completed(ires) = iout else { unreachable!() };
        assert_eq!(ivm.format_value(ires), interp_out);
        let interp_stepped_fuel = ivm.fuel_spent();

        let mut vm = vm_with_fuel(7);
        ibex_ssa::driver_jit::install_runtime_jit(
            &mut vm,
            CompileConfig {
                verify_always: true,
                clobber_dead: true,
                ..CompileConfig::default()
            },
            3,
        );
        let mut out = vm.run_module_stepped(ibc).unwrap();
        while matches!(out, RunOutcome::OutOfFuel) {
            out = vm.resume_with_fuel(7).unwrap();
        }
        let RunOutcome::Completed(res) = out else { unreachable!() };
        assert_eq!(vm.format_value(res), interp_out, "llp0032.000 case '{name}' stepped output mismatch");
        assert_eq!(vm.fuel_spent(), interp_stepped_fuel, "llp0032.000 case '{name}' stepped fuel mismatch");
    }
}

/// End-to-end verification of `LLP 0032.001`–`0030.003`:
/// 1. `PIC_PROTO_GETTER` inlining + prototype-mutation invalidation + exact `--step-fuel`,
/// 2. 2-way polymorphic closure callback inlining (`compareMinX`/`compareMinY` + 3rd-callee fallback),
/// 3. Mixed-inline-cap same-shape `GetById` (`object_a` cap 4 vs `object_b` cap 2 sharing `shape_id`),
/// 4. Nested-frame same-frame loop-header OSR (child loop triggers OSR on 1st call, returns value
///    into parent `dst_reg`, handles mid-OSR exception caught by parent `try/catch`, mid-OSR deopt
///    retiring OSR entry without re-entry, `gc_stress=true`, and exact `--step-fuel 13` parity!).
#[cfg(all(feature = "jit", target_arch = "x86_64"))]
#[test]
fn jit_x86_64_llp0032_001_to_003_getters_poly2_inline_cap_and_nested_osr() {
    let cases: &[(&str, &str, u16)] = &[
        (
            "proto_getter_inlining_and_mutation",
            r#"
            "use strict";
            class Stack {
                constructor() { this.arr = [1, 2, 3]; }
                get size() { return this.arr.length; }
            }
            function sumLen(s, n) {
                let acc = 0;
                for (let i = 0; i < n; i++) acc = (acc + s.size) | 0;
                return acc;
            }
            const st = new Stack();
            let total = 0;
            for (let k = 0; k < 20; k++) total = (total + sumLen(st, 8)) | 0;
            Object.defineProperty(Stack.prototype, "size", { get() { return 99; } });
            total = (total + sumLen(st, 4)) | 0;
            total;
            "#,
            3,
        ),
        (
            "poly2_callback_inlining_and_3rd_fallback",
            r#"
            "use strict";
            function cmpX(a, b) { return a.x - b.x; }
            function cmpY(a, b) { return a.y - b.y; }
            function cmpZ(a, b) { return (a.x + a.y) - (b.x + b.y); }
            function countLess(arr, cmp) {
                let c = 0;
                for (let i = 1; i < arr.length; i++) {
                    if (cmp(arr[i - 1], arr[i]) < 0) c += 1;
                }
                return c;
            }
            const pts = [];
            for (let i = 0; i < 20; i++) pts.push({ x: (i * 7) % 13, y: (i * 5) % 11 });
            let acc = 0;
            for (let k = 0; k < 25; k++) acc += countLess(pts, cmpX);
            for (let k = 0; k < 25; k++) acc += countLess(pts, cmpY);
            for (let k = 0; k < 10; k++) acc += countLess(pts, cmpZ);
            acc;
            "#,
            3,
        ),
        (
            "mixed_inline_cap_same_shape_get_by_id",
            r#"
            "use strict";
            function readC(list) {
                let s = 0;
                for (let i = 0; i < list.length; i++) s = (s + list[i].c) | 0;
                return s;
            }
            // Literal object gets inline_cap >= 4, while dynamic `{}` starts with default inline_cap
            // and transitions through the same shapes when adding properties a, b, c, d, e!
            const a = { a: 1, b: 2, c: 10, d: 4, e: 5 };
            const b = {}; b.a = 1; b.b = 2; b.c = 20; b.d = 4; b.e = 5;
            const list = [a, b, a, b, a, b];
            let tot = 0;
            for (let k = 0; k < 20; k++) tot = (tot + readC(list)) | 0;
            tot;
            "#,
            3,
        ),
        (
            "cached_osr_numeric_entry_bails_out_on_string_accumulator",
            r#"
            function sum(s) {
                const a = new Uint8Array(18000);
                a.fill(3); a[12345] = 7;
                for (let i = 0; i < a.length; i++) s += a[i];
                return s;
            }
            const n = sum(0), t = sum("");
            n + "|" + t.length + "|" + t[12345];
            "#,
            50,
        ),
        (
            "nested_frame_osr_return_throw_and_mid_deopt",
            r#"
            "use strict";
            function hotChild(n, mode) {
                let s = 0;
                for (let i = 0; i < n; i++) {
                    if (mode === 1 && i === 18000) throw new Error("osr-boom");
                    if (mode === 2 && i === 18000) s = "ok:" + s;
                    else s = (s + (i & 15)) | 0;
                }
                return s;
            }
            function parentDriver() {
                const r0 = hotChild(22000, 0);
                let caught = "none";
                try { hotChild(22000, 1); } catch (e) { caught = e.message; }
                const r2 = hotChild(18005, 2);
                return r0 + "|" + caught + "|" + r2;
            }
            parentDriver();
            "#,
            50,
        ),
    ];

    for &(name, src, thresh) in cases {
        let (interp_out, interp_fuel) = run_interp(src, None, false);
        let (jit_out, jit_fuel, compiled) = run_jit(src, thresh, false, true);
        assert!(compiled >= 1, "llp0032.001..003 case '{name}' expected >=1 compiled/OSR fn");
        assert_eq!(jit_out, interp_out, "llp0032.001..003 case '{name}' output mismatch");
        assert_eq!(jit_fuel, interp_fuel, "llp0032.001..003 case '{name}' fuel_spent mismatch");

        let (jit_gc_out, jit_gc_fuel, _) = run_jit(src, thresh, true, true);
        assert_eq!(jit_gc_out, interp_out, "llp0032.001..003 case '{name}' GC_STRESS mismatch");
        assert_eq!(jit_gc_fuel, interp_fuel, "llp0032.001..003 case '{name}' GC_STRESS fuel mismatch");

        // Verify exact `--step-fuel 13` parity (including OSR `DISPATCH_BUDGET` pause & resume!).
        let ibc = compile_source(src, &CompileOptions::default()).unwrap();
        let mut ivm = vm_with_fuel(13);
        let mut iout = ivm.run_module_stepped(ibc.clone()).unwrap();
        while matches!(iout, RunOutcome::OutOfFuel) {
            iout = ivm.resume_with_fuel(13).unwrap();
        }
        let RunOutcome::Completed(ires) = iout else { unreachable!() };
        assert_eq!(ivm.format_value(ires), interp_out);
        let interp_stepped_fuel = ivm.fuel_spent();

        let mut vm = vm_with_fuel(13);
        ibex_ssa::driver_jit::install_runtime_jit(
            &mut vm,
            CompileConfig {
                verify_always: true,
                clobber_dead: true,
                ..CompileConfig::default()
            },
            thresh,
        );
        let mut out = vm.run_module_stepped(ibc).unwrap();
        while matches!(out, RunOutcome::OutOfFuel) {
            out = vm.resume_with_fuel(13).unwrap();
        }
        let RunOutcome::Completed(res) = out else { unreachable!() };
        assert_eq!(vm.format_value(res), interp_out, "llp0032.001..003 case '{name}' stepped output mismatch");
        assert_eq!(vm.fuel_spent(), interp_stepped_fuel, "llp0032.001..003 case '{name}' stepped fuel mismatch");
    }
}

#[cfg(feature = "jit")]
#[test]
fn osr_preserves_loop_parameters_across_budget_refills() {
    // J7 in miniature. Bound the total fuel so a lost induction variable fails promptly.
    let src = r#"
        function sum() {
            const a = new Uint8Array(65536);
            a.fill(3); a[12345] = 7;
            let s = 0;
            for (let i = 0; i < a.length; i++) s += a[i];
            return s;
        }
        if (sum() !== 196612) throw new Error("bad byte sum");"#;
    let (answer, fuel) = run_interp(src, None, false);
    let ibc = compile_source(src, &CompileOptions::default()).unwrap();
    // Exercise both the boxed counter and numeric OSR entry.
    for optimize in [false, true] {
        let mut vm = vm_with_fuel(fuel + 1);
        let cfg = CompileConfig { optimize, ..CompileConfig::default() };
        ibex_ssa::driver_jit::install_runtime_jit(&mut vm, cfg, 32);
        let value = vm.run_module(ibc.clone()).unwrap();
        assert!(ibex_ssa::driver_jit::runtime_jit_stats(&vm).unwrap().0 > 0);
        assert_eq!(vm.format_value(value), answer);
        assert_eq!(vm.fuel_spent(), fuel);
    }
}
