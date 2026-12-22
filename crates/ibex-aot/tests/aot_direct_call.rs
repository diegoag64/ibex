//! Integration tests for LLP 0021.000 (unboxed recursive numeric twins with Option 1B
//! cold-path `CallFrame` materialization, counted-loop `Call0..3`/`CallProp0` leaf inlining,
//! and `--aot-report`/`--aot-report-json`) and LLP 0021.003 (`optimize_size`).
//!
//! @ref LLP 0021.000#3-acceptance-criteria--verification-gates — numeric twins & call-leaf loop tests
//! @ref LLP 0021.003#3-acceptance-criteria--verification-gates — optimize_size binary test

#[path = "aot_direct_call/collection.rs"]
mod collection;
#[path = "aot_direct_call/closure_guard.rs"]
mod closure_guard;
#[path = "aot_direct_call/proxy_calls.rs"]
mod proxy_calls;
#[path = "aot_direct_call/recursive_literals.rs"]
mod recursive_literals;
#[path = "aot_direct_call/records.rs"]
mod records;
#[path = "aot_direct_call/fields.rs"]
mod fields;
#[path = "aot_direct_call/typed_functions.rs"]
mod typed_functions;
#[path = "aot_direct_call/method_graphs.rs"]
mod method_graphs;

use ibex_aot::{
    CompileAotOptions, EmitOptions, analyze_module_report, compile_aot_binary,
    compile_aot_binary_with_emit, emit_c_module_with_options, find_aot_rt_lib,
};
use ibex_compile::{CompileOptions, compile_source};
use ibex_vm::{Vm, VmConfig};
use std::env::consts::EXE_EXTENSION;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "ibex_aot_dc_{tag}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn ensure_aot_rt_lib() -> PathBuf {
    if let Some(p) = find_aot_rt_lib() {
        return p;
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let status = Command::new("cargo")
        .args(["build", "--release", "-p", "ibex-aot-rt"])
        .current_dir(&root)
        .status()
        .expect("cargo build ibex-aot-rt");
    assert!(status.success(), "building ibex-aot-rt failed");
    root.join("target/release").join(ibex_aot::AOT_RT_LIB_NAME)
}

fn compile_ts(src: &str) -> Vec<u8> {
    compile_source(
        src,
        &CompileOptions {
            is_typescript: true,
            ..Default::default()
        },
    )
    .expect("compile_source failed")
}

fn run_interpreted(ibc: &[u8]) -> (String, u64) {
    interpret_with_lockdown(ibc, true)
}

fn interpret_with_lockdown(ibc: &[u8], lockdown: bool) -> (String, u64) {
    let mut vm = Vm::new(VmConfig { lockdown, ..Default::default() }).unwrap();
    let logs: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let logs_cb = Arc::clone(&logs);
    vm.print_sink = Some(Box::new(move |line| {
        logs_cb.lock().unwrap().push(line.to_owned());
    }));
    vm.run_module(ibc.to_vec()).expect("interpreted run failed");
    let out = logs.lock().unwrap().join("\n");
    (out, vm.fuel_spent())
}

fn parse_fuel(stderr: &str) -> (u64, Option<u64>) {
    let mut fuel = None;
    let mut pauses = None;
    for tok in stderr.split_whitespace() {
        if let Some(v) = tok.strip_prefix("fuel_spent=") {
            fuel = v.parse::<u64>().ok();
        } else if let Some(v) = tok.strip_prefix("pauses=") {
            pauses = v.parse::<u64>().ok();
        }
    }
    (fuel.expect("missing fuel_spent in stderr"), pauses)
}

#[test]
fn numeric_twin_global_and_nested_osr_step_fuel_and_adversarial_parity() {
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("twin");

    // Part 1: exact output + exact fuel_spent parity (including --step-fuel 1 & 17, GC stress, UBSan)
    let src = r#"
        function fib(n: number): number {
            return n < 2 ? n : fib(n - 1) + fib(n - 2);
        }
        function runNested(): number {
            function nfib(n: number): number {
                return n < 2 ? n : nfib(n - 1) + nfib(n - 2);
            }
            return nfib(14);
        }
        function rebindFib(n: number): number {
            return n < 2 ? n : rebindFib(n - 1) + rebindFib(n - 2);
        }
        const a = fib(14);
        const b = runNested();
        const c = (fib as any)("6");
        const orig = rebindFib;
        const r1 = orig(6);
        (rebindFib as any) = (_x: number) => 999;
        const r2 = orig(6);
        console.log([a, b, c, r1, r2].join(","));
    "#;

    let ibc = compile_ts(src);
    let report = analyze_module_report(&ibc).unwrap();
    let twin_names: Vec<&str> = report
        .functions
        .iter()
        .filter(|f| f.is_numeric_twin)
        .map(|f| f.name.as_str())
        .collect();
    assert!(
        twin_names.contains(&"fib") && twin_names.contains(&"nfib"),
        "expected fib & nfib to be numeric twins, got: {twin_names:?}"
    );
    let json = report.to_json();
    assert!(json.contains("\"isNumericTwin\":true"), "report json: {json}");

    let (interp_out, interp_fuel) = run_interpreted(&ibc);
    assert_eq!(interp_out, "377,377,8,8,1998");

    let bin = dir.path().join("twin_bin").with_extension(EXE_EXTENSION);
    compile_aot_binary(
        &ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(rt.clone()),
            ..Default::default()
        },
    )
    .unwrap();

    // 1. Normal run: exact output + exact fuel_spent parity.
    let out = Command::new(&bin).arg("--print-fuel").output().unwrap();
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let (aot_fuel, _) = parse_fuel(&String::from_utf8_lossy(&out.stderr));
    assert_eq!(stdout, interp_out);
    assert_eq!(aot_fuel, interp_fuel, "normal fuel_spent mismatch");

    // 2. Option 1B mid-recursion OSR pause/resume parity with `--step-fuel 17` and `--step-fuel 1`!
    for step in ["17", "1"] {
        let out = Command::new(&bin)
            .args(["--step-fuel", step, "--print-fuel"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "step={step} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let (step_fuel, pauses) = parse_fuel(&String::from_utf8_lossy(&out.stderr));
        assert_eq!(stdout, interp_out, "step={step} stdout mismatch");
        assert_eq!(step_fuel, interp_fuel, "step={step} fuel_spent mismatch");
        assert!(pauses.unwrap_or(0) >= 50, "step={step} expected >=50 pauses, got {pauses:?}");
    }

    // 3. GC stress + UBSan parity on the numeric twin binary.
    let gc_out = Command::new(&bin)
        .env("IBEX_GC_STRESS", "1")
        .arg("--print-fuel")
        .output()
        .unwrap();
    assert!(gc_out.status.success());
    assert_eq!(String::from_utf8_lossy(&gc_out.stdout).trim(), interp_out);

    let ubsan_bin = dir.path().join("twin_ubsan").with_extension(EXE_EXTENSION);
    compile_aot_binary(
        &ibc,
        &ubsan_bin,
        &CompileAotOptions {
            rt_lib_path: Some(rt.clone()),
            ubsan: true,
            ..Default::default()
        },
    )
    .unwrap();
    let ubsan_out = Command::new(&ubsan_bin)
        .args(["--step-fuel", "23", "--print-fuel"])
        .output()
        .unwrap();
    assert!(
        ubsan_out.status.success(),
        "ubsan failed: {}",
        String::from_utf8_lossy(&ubsan_out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&ubsan_out.stdout).trim(), interp_out);

    // Part 2: deep stack overflow inside numeric twin throws catchable RangeError (LLP 0004 aot_depth=256).
    let ov_src = r#"
        function overflow(n: number): number {
            return n <= 0 ? 0 : 1 + overflow(n - 1);
        }
        let ovErr = "none";
        try { overflow(10000); } catch (e: any) { ovErr = e && e.name ? String(e.name) : String(e); }
        console.log(ovErr);
    "#;
    let ov_ibc = compile_ts(ov_src);
    let ov_bin = dir
        .path()
        .join("twin_overflow")
        .with_extension(EXE_EXTENSION);
    compile_aot_binary(
        &ov_ibc,
        &ov_bin,
        &CompileAotOptions {
            rt_lib_path: Some(rt),
            ..Default::default()
        },
    )
    .unwrap();
    let ov_out = Command::new(&ov_bin).output().unwrap();
    assert!(ov_out.status.success());
    assert_eq!(String::from_utf8_lossy(&ov_out.stdout).trim(), "RangeError");
}

#[test]
fn call_leaf_loop_direct_method_arity_and_step_fuel_parity() {
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("call_leaf");

    // Covers:
    // - Call0 / Call1 / Call3 via opaque closure cell (`m-call*`)
    // - CallProp0 method call on class instance (`m-call-method`)
    // - Method shadowing (`o.m = () => 7`) invalidating PIC cleanly
    // - Arity mismatch (2-param leaf called with 1 arg must NOT take numeric shortcut)
    let src = r#"
        const _h: any[] = [];
        function opaque(x: any) { _h.push(x); return _h[_h.length - 1]; }
        const f0 = opaque(function () { return 3; });
        const f1 = opaque(function (a: number) { return a * 2 + 1; });
        const f3 = opaque(function (a: number, b: number, c: number) { return a + b + c; });
        const fArity = opaque(function (a: number, b: number) { return b === undefined ? 5 : a + b; });
        class C { m() { return 4; } }
        const o = opaque(new C());

        function runCalls(n: number) {
            let s = 0;
            for (let i = 0; i < n; i++) s += f0();
            for (let i = 0; i < n; i++) s += f1(i & 3);
            for (let i = 0; i < n; i++) s += f3(1, 2, i & 1);
            for (let i = 0; i < n; i++) s += o.m();
            for (let i = 0; i < 10; i++) s += fArity(i);
            return s;
        }
        const first = runCalls(200);
        o.m = function () { return 7; };
        const second = runCalls(20);
        console.log(first + "," + second);
    "#;

    let ibc = compile_ts(src);
    let report = analyze_module_report(&ibc).unwrap();
    let has_call_leaf = report
        .functions
        .iter()
        .any(|f| f.counted_loops.iter().any(|l| l.kind == "call_leaf"));
    assert!(has_call_leaf, "expected CallLeafLoop in report:\n{}", report.format_text());

    let (interp_out, interp_fuel) = run_interpreted(&ibc);

    let bin = dir
        .path()
        .join("call_leaf_bin")
        .with_extension(EXE_EXTENSION);
    compile_aot_binary(
        &ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(rt.clone()),
            optimize_size: true,
            ..Default::default()
        },
    )
    .unwrap();

    for step in ["0", "300", "1"] {
        let mut cmd = Command::new(&bin);
        if step != "0" {
            cmd.args(["--step-fuel", step]);
        }
        cmd.arg("--print-fuel");
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "step={step} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let (aot_fuel, _) = parse_fuel(&String::from_utf8_lossy(&out.stderr));
        assert_eq!(stdout, interp_out, "step={step} stdout mismatch");
        assert_eq!(aot_fuel, interp_fuel, "step={step} fuel_spent mismatch");
    }

    // Also run under IBEX_GC_STRESS=1.
    let gc = Command::new(&bin)
        .env("IBEX_GC_STRESS", "1")
        .output()
        .unwrap();
    assert!(gc.status.success());
    assert_eq!(String::from_utf8_lossy(&gc.stdout).trim(), interp_out);
}

#[test]
fn call_leaf_loop_checks_the_lexical_target_only_on_entry() {
    let ibc = compile_ts(r#"
        const keep: any[] = [];
        function init(f: any) {
            console.log(sum(0));
            try { sum(20); } catch (e: any) { console.log(e.name); }
            keep.push(f);
            return keep[0];
        }
        const value = init(function () { return 4; });
        function sum(n: number) {
            let s = 0;
            for (let i = 0; i < n; i++) s += value();
            return s;
        }
        console.log(sum(20));
    "#);
    assert_eq!(run_interpreted(&ibc).0, "0\nReferenceError\n80");
    check_chunks(&ibc, "call_leaf", 1, true);
}

#[test]
fn call_leaf_loop_rejects_variant_markers_and_other_control_edges() {
    use ibex_aot::analyze::{DecodedOp::*, Inst};
    use ibex_aot::loop_opt::detect_counted_loops;
    use ibex_bc::spec::ERROR_KIND_REFERENCE;
    use std::collections::BTreeSet;

    let accepts = |marker, ready, labels: &[usize]| {
        let ops = [
            Mov { dst: 3, src: 2 },
            JStrictNeq { a: 4, b: marker, target: ready },
            ThrowError { kind: ERROR_KIND_REFERENCE, msg: 0 },
            Call0 { dst: 6, callee: 4 },
            Add { dst: 2, a: 3, b: 6 },
            IncAndJLessN { ra: 0, rb: 1, target: 0 },
        ];
        let body: Vec<_> = ops.into_iter().enumerate()
            .map(|(pc, op)| Inst { pc, len: 1, op })
            .collect();
        let mut labels = BTreeSet::from_iter(labels.iter().copied());
        detect_counted_loops(&body, &mut labels).contains_key(&0)
    };
    assert!(accepts(5, 3, &[0, 3]));
    for marker in [0, 1, 2, 3, 4, 6] {
        assert!(!accepts(marker, 3, &[0, 3]));
    }
    assert!(!accepts(5, 4, &[0, 4]));
    assert!(!accepts(5, 3, &[0, 2, 3]));
}

#[test]
fn int64_loops_entry_proven_twins_and_global_call_leaf_parity() {
    // @ref LLP 0021.004#4-verification--acceptance-gates-same-host-apple-silicon — adversarial parity
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("llp0017_004");
    let src = r#"
        function runAstra(x: number): number {
            let s = 0;
            for (let i = 0; i < 64; i++) s += (x + x + 1) & 1;
            return s;
        }
        function runNegZero(a: number): string {
            let last = 0;
            for (let i = 0; i < 16; i++) last = (i & 0) * a;
            return Object.is(last, -0) ? "neg0" : "pos0";
        }
        function fib(n: number): number {
            return n < 2 ? n : fib(n - 1) + fib(n - 2);
        }
        function tak(x: number, y: number, z: number): number {
            return y < x ? tak(tak(x - 1, y, z), tak(y - 1, z, x), tak(z - 1, x, y)) : z;
        }
        function h(x: number): number { return (x & 7) + 1; }
        function g(x: number): number { return h(x) + h(x + 1); }
        function f(x: number): number { return g(x) + (x & 1); }
        function dot(a: { x: number; y: number; z: number }, b: { x: number; y: number; z: number }): number {
            return a.x * b.x + a.y * b.y + a.z * b.z;
        }
        function g1(x: number): number { return (x & 3) + 1; }
        function g2(x: number): number { return (x & 3) + 10; }
        (globalThis as any).dynFn = g1;
        let sm = 0;
        for (let i = 0; i < 200; i++) sm += f(i);
        let sv = 0;
        for (let i = 0; i < 200; i++) {
            const a = { x: i & 7, y: 1, z: 2 };
            const b = { x: 1, y: 2, z: 3 };
            sv += dot(a, b);
        }
        let sg = 0;
        for (let i = 0; i < 100; i++) sg += (globalThis as any).dynFn(i);
        (globalThis as any).dynFn = g2;
        for (let i = 0; i < 100; i++) sg += (globalThis as any).dynFn(i);
        console.log(
            runAstra(4503599627370496),
            runNegZero(-1),
            fib(14),
            fib(1.5),
            tak(12, 8, 4),
            tak(3.5, 2.5, 1.5),
            sm,
            sv,
            sg
        );
    "#;
    let ibc = compile_ts(src);
    let (interp_out, interp_fuel) = run_interpreted(&ibc);
    assert_eq!(interp_out, "0 neg0 377 1.5 5 2.5 1900 2300 1400");

    let bin = dir
        .path()
        .join("llp0017_004_bin")
        .with_extension(EXE_EXTENSION);
    compile_aot_binary(
        &ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(rt),
            ..Default::default()
        },
    )
    .unwrap();
    for step in ["0", "1", "7", "23"] {
        let mut cmd = Command::new(&bin);
        if step != "0" {
            cmd.args(["--step-fuel", step]);
        }
        cmd.arg("--print-fuel");
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "step={step}: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), interp_out);
        let (aot_fuel, _) = parse_fuel(&String::from_utf8_lossy(&out.stderr));
        assert_eq!(aot_fuel, interp_fuel, "step={step} fuel mismatch");
    }
}

#[test]
fn direct_args_arity_boundaries_frame_backed_gc_exceptions_and_fuel_resume() {
    // Exercises emit_call direct_args across 3/4 and 16/17 boundaries in scalar
    // (!frame_backed) callers and keeps the fp->regs loop for frame_backed argc > 3,
    // with live-across heap objects, dead-after-call object args, exception unwinding,
    // stepped fuel, GC stress, and UBSan.
    let mut dead_labels = String::new();
    for j in 0..70 {
        dead_labels.push_str(&format!("if (flag === {}) {{ acc += {}; }}\n", j + 100, j));
    }
    let src = format!(
        r#"
        const api = {{
            s4(a, b, c, d) {{
                const t = [a.v, b.v, c.v, d.v];
                if (a.v === 99) throw new Error("e4");
                return t[0] + t[1] + t[2] + t[3];
            }},
            s16(a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11, a12, a13, a14, a15) {{
                const t = [a0.v, a15.v];
                if (a0.v === 99) throw new Error("e16");
                return t[0] + t[1] + a1 + a2 + a3 + a4 + a5 + a6 + a7 + a8 + a9 + a10 + a11 + a12 + a13 + a14;
            }},
            s17(a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11, a12, a13, a14, a15, a16) {{
                return a0.v + a16.v + a1 + a2 + a3 + a4 + a5 + a6 + a7 + a8 + a9 + a10 + a11 + a12 + a13 + a14 + a15;
            }},
            s5(a0, a1, a2, a3, a4) {{
                return a0.v + a1 + a2 + a3 + a4;
            }}
        }};

        function scalarCall4(k) {{
            const keep = {{ base: k * 10 }};
            try {{
                return keep.base + api.s4({{ v: k }}, {{ v: k + 1 }}, {{ v: k + 2 }}, {{ v: k + 3 }});
            }} catch (e) {{
                return keep.base + e.message.length;
            }}
        }}
        function scalarCall16(k) {{
            const keep = {{ base: k * 10 }};
            try {{
                return keep.base + api.s16({{ v: k }}, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, {{ v: k + 15 }});
            }} catch (e) {{
                return keep.base + e.message.length;
            }}
        }}
        function scalarCall17(k) {{
            const keep = {{ base: k * 10 }};
            return keep.base + api.s17({{ v: k }}, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, {{ v: k + 16 }});
        }}
        function frameBackedCall5(flag, k) {{
            let acc = 0;
            {dead_labels}
            acc += api.s5({{ v: k }}, 1, 2, 3, 4);
            return acc;
        }}

        let out = [
            scalarCall4(5), scalarCall4(99),
            scalarCall16(5), scalarCall16(99),
            scalarCall17(5),
            frameBackedCall5(0, 6)
        ];
        console.log(out.join(","));
    "#
    );

    let ibc = compile_source(
        &src,
        &CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let code = ibex_aot::emit_c_module(&ibc).unwrap();
    assert!(code.contains("_nr[3u] = r"), "expected direct_args for argc=4");
    assert!(code.contains("_nr[15u] = r"), "expected direct_args for argc=16");
    assert!(
        code.contains("for (uint32_t _i = 0; _i < 17u; _i++) _nr[_i] = fp->regs["),
        "expected fp->regs loop for argc=17"
    );
    assert!(
        code.contains("for (uint32_t _i = 0; _i < 5u; _i++) _nr[_i] = fp->regs["),
        "expected fp->regs loop for frame_backed argc=5"
    );

    let (expected, fuel) = run_interpreted(&ibc);
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("direct_args");
    let bin = dir.path().join("direct_args").with_extension(EXE_EXTENSION);
    compile_aot_binary(
        &ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(rt),
            ubsan: true,
            ..Default::default()
        },
    )
    .unwrap();

    for (step, gc) in [(None, false), (None, true), (Some("1"), false), (Some("7"), true)] {
        let mut cmd = Command::new(&bin);
        if let Some(step) = step {
            cmd.args(["--step-fuel", step]);
        }
        cmd.env_remove("IBEX_GC_STRESS");
        if gc {
            cmd.env("IBEX_GC_STRESS", "1");
        }
        let out = cmd.arg("--print-fuel").output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "step={step:?} gc={gc} stderr={err}");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            expected,
            "step={step:?} gc={gc}"
        );
        assert_eq!(parse_fuel(&err).0, fuel, "step={step:?} gc={gc} {err}");
    }
}

#[test]
fn numeric_runs_guard_calls_and_scalar_entries_and_preserve_effects() {
    let ibc = compile_ts(
        r#"
        function normalize(root, x, y, z, u, v, w) {
          let l = root(x*x + y*y + z*z);
          return x/l*u + y/l*v + z/l*w;
        }
        function combined(a,b,c,d,e,f) {
          return Math.abs(a+b+c+d+e+f);
        }
        function diff(a,b,c,d,e,f) {
          return Math.abs((a-b)*(a-b)+(c-d)*(c-d)+(e-f)*(e-f));
        }
        function both(op,a,b,c,d,e,f) {
          let x=a*b + b*c, y=d*e + e*f;
          return op(y)+x;
        }
        function squared(a,b,c,d) {
          let x=a-b, y=c-d, p=x*x, q=y*y;
          return (p+q+x*y)/(x+y);
        }
        function exceeds(a,b,c,d) {
          let x=a-b, y=c-d, p=x*x, q=y*y;
          return (p+q+x*y)/(x+y)>3;
        }
        function negative(x){ return -1; }
        function echo(x){ print("input "+x); return x; }
        for (let i = 0; i < 32; ++i) {
          let x = normalize(Math.sqrt,i+1,2,3,4,5,6);
          print(x);
        }
        print(both(echo,1,2,3,4,5,6));
        print(1/normalize(negative,0,0,0,1,1,1));
        print(normalize(echo,Infinity,1,2,3,4,5));
        print(normalize(echo,0,0,0,1,2,3));
        print(diff(NaN,-1,2,3,4,5));
        print(combined(1,2,3,4,5,"6"));
        let trace="";
        const late={valueOf(){trace+="l"; return this.z;}};
        const first={valueOf(){late.z=19;trace+="f";return 1;}};
        print(combined(first,2,3,4,5,late));
        function boxed(x){trace+="b";return {valueOf(){trace+="v";return 3;}};}
        print(normalize(boxed,2,3,4,5,6,7));
        try {combined(1,2,3,4,5,{valueOf(){trace+="t";throw 7;}});}catch(e){trace+=e;}
        try {combined(1,2,3,4,5,6n);}catch(e){trace+=e.name;}
        print(squared(3,1,7,2));
        print(exceeds(3,1,7,2));
        print(squared(10n,4n,1n,1n));
        print(squared(first,late,3,1));
        print(trace);
    "#,
    );
    let code = ibex_aot::emit_c_module(&ibc).unwrap();
    // Five call-adjacent guards and one entry guard in each scalar leaf.
    assert_eq!(code.matches("/* numeric run */").count(), 7);
    let (expected, fuel) = run_interpreted(&ibc);
    assert!(expected.contains("input 50\n58\n-Infinity"));
    assert!(expected.ends_with("flbvvvt7TypeErrorfl"));
    let dir = TempDir::new("numeric_runs");
    let bin = dir.path().join("runs").with_extension(EXE_EXTENSION);
    for ubsan in [false, true] {
        compile_aot_binary(
            &ibc,
            &bin,
            &CompileAotOptions {
                rt_lib_path: Some(ensure_aot_rt_lib()),
                ubsan,
                ..Default::default()
            },
        )
        .unwrap();
        for step in [None, Some("1"), Some("17")] {
            let mut cmd = Command::new(&bin);
            if let Some(n) = step {
                cmd.args(["--step-fuel", n]);
            }
            if step == Some("17") {
                cmd.env("IBEX_GC_STRESS", "1");
            }
            let result = cmd.arg("--print-fuel").output().unwrap();
            let err = String::from_utf8_lossy(&result.stderr);
            assert!(result.status.success(), "{err}");
            assert_eq!(String::from_utf8_lossy(&result.stdout).trim(), expected);
            assert_eq!(parse_fuel(&err).0, fuel);
        }
    }
}

#[test]
fn one_shot_aot_refuses_unpaid_join_before_the_following_print() {
    let ibc = compile_ts("print(new Array(1025).join(',').length);");
    let dir = TempDir::new("join");
    let bin = dir.path().join("join").with_extension(EXE_EXTENSION);
    compile_aot_binary(
        &ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(ensure_aot_rt_lib()),
            ..Default::default()
        },
    )
    .unwrap();
    let denied = Command::new(&bin).args(["--fuel", "1023"]).output().unwrap();
    assert!(!denied.status.success());
    assert!(String::from_utf8_lossy(&denied.stderr).contains("budget exceeded"));
    assert!(denied.stdout.is_empty());
    let paid = Command::new(&bin).args(["--fuel", "1024"]).output().unwrap();
    assert!(paid.status.success());
    assert_eq!(String::from_utf8_lossy(&paid.stdout).trim(), "1024");
}

fn check_chunks(ibc: &[u8], kind: &str, count: usize, lockdown: bool) {
    let report = analyze_module_report(ibc).unwrap();
    let matches = report
        .functions
        .iter()
        .flat_map(|f| &f.counted_loops)
        .filter(|lp| lp.kind == kind)
        .count();
    assert_eq!(matches, count);
    check_stepped_parity(ibc, kind, lockdown);
}

fn check_stepped_parity(ibc: &[u8], kind: &str, lockdown: bool) {
    let (expected, fuel) = interpret_with_lockdown(ibc, lockdown);
    let dir = TempDir::new(kind);
    let bin = dir.path().join(kind).with_extension(EXE_EXTENSION);
    compile_aot_binary(
        ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(ensure_aot_rt_lib()),
            ubsan: true,
            ..Default::default()
        },
    )
    .unwrap();
    for step in [0, 1, 2, 3, 4, 7, 16, 17, 29, 97] {
        let mut cmd = Command::new(&bin);
        if !lockdown {
            cmd.arg("--no-lockdown");
        }
        if step > 0 {
            cmd.arg("--step-fuel").arg(step.to_string());
        }
        if step == 17 {
            cmd.env("IBEX_GC_STRESS", "1");
        }
        let result = cmd.arg("--print-fuel").output().unwrap();
        let err = String::from_utf8_lossy(&result.stderr);
        assert!(
            result.status.success() && !err.contains("runtime error"),
            "{err}"
        );
        assert_eq!(
            String::from_utf8_lossy(&result.stdout).trim(),
            expected,
            "step {step}"
        );
        let (used, pauses) = parse_fuel(&err);
        assert_eq!(used, fuel, "step {step}");
        assert_eq!(pauses, fuel.checked_div(step), "step {step}");
    }
}

#[test]
fn external_caller_can_emit_a_single_function_without_a_prepared_module() {
    let ibc = compile_ts("function square(x) { return x * x; }");
    let view = ibex_bc::verify_module_header(&ibc).unwrap();
    let fa = ibex_aot::analyze::analyze_function(&view, 1).unwrap();
    let hints = ibex_aot::emit::ModuleCallHints {
        compiled_fns: &Default::default(),
        dispatch_leaf_set: &Default::default(),
        dispatch_ctor_set: &Default::default(),
        unique_fn_by_name: &Default::default(),
        unique_ctor_by_name: &Default::default(),
        upval_fn_hints: &Default::default(),
        word_calls: &[],
        num_leaves: &[],
        numeric_twins: &[],
        selective_mode: false,
        graph_roots: Default::default(),
    };
    let mut out = String::new();
    ibex_aot::emit::emit_function(&mut out, &view, &fa, "external", &[], false, &hints, None);
    assert!(out.contains("external_fn_1("));
}

// @ref LLP 0031.018#guarded-chunk — every global and intrinsic can change between calls.
#[test]
fn numeric_call_chain_rechecks_bindings_and_resumes_at_exact_cost() {
    let ibc = compile_ts(
        r#"
        function clip(v, lo, hi) { return v < lo ? lo : (v > hi ? hi : v); }
        function norm(x, y, z, w) { const len = Math.sqrt(x*x + y*y + z*z + w*w); return clip(len, 0, 12); }
        function run() {
            let acc=0;
            for(let i=0;i<49;i++) acc+=norm(i,1,2,3);
            return acc;
        }
        function dist(x,y,z,w){return Math.sqrt(x*x+y*y+z*z+w*w);}
        function sum(value) {
            let acc=0;
            for(let i=0;i<29;i++) acc+=dist(i,value,2,3);
            return acc;
        }
        print(run(), run(), sum(-0), sum(NaN));
        let log=0;
        const x={valueOf(){log++;return 1;}};
        print(sum(x),log);
        const clampSaved=clip;
        clip=function replacement(a,b,c){log++;return a;};
        print(run(),log);
        clip=clampSaved;
        const saved=norm;
        norm=function different(x,y,z,w){log++;return x;};
        print(run(),log);
        norm=saved;
        print(run());
        const m=Math;
        try {
            Math={get sqrt(){log++; return m.sqrt;}};
            print(run(), log);
            Math={sqrt(x){log++;return x;}};
            print(run(), log);
        } catch (e) {print(e.name);}
    "#,
    );
    let code = ibex_aot::emit_c_module(&ibc).unwrap();
    assert_eq!(code.matches("/* numeric call chain */").count(), 2);
    // Selective AOT may omit the nested leaf. The independent sqrt chain survives.
    let mut mask = vec![true; analyze_module_report(&ibc).unwrap().functions.len()];
    mask[1] = false;
    let partial = ibex_aot::emit_c_module_with_options(
        &ibc,
        &ibex_aot::EmitOptions {
            compile_mask: Some(mask),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(partial.matches("/* numeric call chain */").count(), 1);
    check_chunks(&ibc, "numeric_call_chain", 2, false);
}

// @ref LLP 0031.019#commit-one-row — bail before the first store, even on a late miss.
#[test]
fn numeric_record_loop_preserves_aliases_throw_order_and_partial_progress() {
    let ibc = compile_ts(
        r#"
        "use strict";
        function move(a) {
            let sum=0;
            for(let i=0;i<a.length;i++) {
                const p=a[i];
                p.x+=p.dx;
                p.y+=p.dy;
                sum+=p.x+p.y;
            }
            return sum;
        }
        function row(i) {return {x:i*0.5,y:i*0.25,dx:0.25,dy:0.5};}
        const a=[];
        for(let i=0;i<36;i++)a.push(row(i));
        print(move(a),move(a));
        a[6]=a[5];
        const shared=1.25;
        a[7].x=shared;
        a[8].dy={valueOf(){print("convert",a[8].x,a[7].x);return 0.375;}};
        print(move(a),a[6].x,a[7].x,shared);
        a[8]=row(8);
        a[10].x=-0;
        a[10].dx=-0;
        a[11].x=Infinity;
        a[11].dx=-Infinity;
        print(move(a),1/a[10].x,a[11].x);
        a[11]=row(11);
        Object.defineProperty(a[13],"y",{writable:false});
        try{move(a);}catch(e){print(e.name,a[13].x,a[13].y);}
        a[13]=Object.freeze(row(13));
        try{move(a);}catch(e){print(e.name,a[13].x);}
        a[13]=Object.create(row(13));
        print(move(a),a[13].x);
        Object.defineProperty(a[17],"dy",{get(){print("get",a[17].x);throw 37;}});
        try{move(a);}catch(e){print(e);}
        delete a[14];
        try{move(a);}catch(e){print(e.name,a[13].x);}
    "#,
    );
    let code = ibex_aot::emit_c_module(&ibc).unwrap();
    assert_eq!(code.matches("/* numeric record loop */").count(), 1);
    check_chunks(&ibc, "numeric_record_loop", 1, true);
}

// @ref LLP 0031.020#revised-ownership-boundary — copies retain old numbers,
// including warmed Object.assign into an existing target without an allocation.
#[test]
fn private_record_storage_expires_before_raw_copies() {
    let ibc = compile_ts(
        r#"
        const rows = [];
        for (let j = 0; j < 12; j++)
            rows.push({x:j + 0.25, y:j + 0.125, dx:0.5, dy:0.25});
        function move(a) {
            let sum = 0;
            for (let i = 0; i < a.length; i++) {
                const p = a[i];
                p.x += p.dx;
                p.y += p.dy;
                sum += p.x + p.y;
            }
            return sum;
        }
        function check(a, target) {
            const p = a[4];
            move(a);
            move(a);
            Object.assign(target, p);
            move(a);
            print(p.x, target.x, p.y, target.y);
            move(a);
            const {dx, ...rest} = p;
            move(a);
            print(p.x, rest.x, p.y, rest.y);
            move(a);
            const spread = {...p};
            move(a);
            print(p.x, spread.x);
            move(a);
            const values = Object.values(p);
            move(a);
            print(p.x, values[0]);
            move(a);
            const entries = Object.entries(p);
            move(a);
            print(p.y, entries[1][1]);
            const other = [a[0], a[1], target, spread];
            move(other);
            move(other);
            print(p.x, target.x, spread.x);
        }
        const target = {x:0, y:0, dx:0, dy:0};
        for (let t = 0; t < 4; t++) check(rows, target);
        const p = rows[7];
        p.x = 0.5; p.dx = 0.5;
        p.y = 0.25; p.dy = 0.125;
        move(rows);
        move(rows);
        move(rows);
        const values = Object.values(p);
        print(p.x === 2, values.includes(2), values.indexOf(2), JSON.stringify(values));
        p.x = -0; p.dx = -0;
        p.y = Infinity; p.dy = -Infinity;
        move(rows); move(rows); move(rows);
        print(1/p.x, p.y);
    "#,
    );
    let c = ibex_aot::emit_c_module(&ibc).unwrap();
    assert!(c.contains("aot_private_number(_sv"));
    // The JIT may cache the unpacked value by box offset across calls.
    assert!(c.contains("_keep_boxes = !vm->jit_stubs;"));
    assert!(c.contains("_box_floor = _keep_boxes ? vm->record_box_floor : 0u;"));
    assert!(c.contains("vm->record_box_floor = _keep_boxes ? _box_floor : 0u;"));
    check_chunks(&ibc, "numeric_record_loop", 1, true);
}

#[test]
fn selective_aot_upval_call_and_ctor_hints_swaps_closures_and_esm_parity() {
    // @ref LLP 0005.006#1-selective-aot-cli-per-function-text-report--absolute-__text-cap — selective AOT upval call/ctor hints
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("upval_hints_esm");
    let helper_path = dir.path().join("helper.mjs");
    let main_path = dir.path().join("main.mjs");

    std::fs::write(
        &helper_path,
        r#"
function stepA(x, k) {
    let y = (x ^ k) + (x & 7);
    if ((y & 3) === 0) y += 5;
    return (y * 3 + 1) | 0;
}
function stepB(x, k) {
    let y = (x + k) ^ (k & 15);
    if ((y & 3) === 1) y -= 3;
    return (y * 5 + 7) | 0;
}
function stepC(x, k) {
    let y = (x - k) + (x & 31);
    if ((y & 3) === 2) y += 9;
    return (y * 7 + 3) | 0;
}
function plainSlow(x, k) {
    let s = 0;
    for (let i = 0; i < 2; i++) s += i;
    return (x + k + s) | 0;
}
function Pair(a, b) {
    this.a = a;
    this.b = b;
}
class Boxed {
    constructor(v) {
        this.v = v;
    }
}
export function runMethodAndCtor(n) {
    const eng = {
        bias: 11,
        run(limit) {
            let acc = this.bias | 0;
            for (let i = 0; i < limit; i++) {
                let v = (i & 1) === 0 ? stepA(acc, i) : stepB(acc, i);
                if ((i & 3) === 0) v = (v + stepC(acc, i)) | 0;
                const p = new Pair(v & 63, i & 31);
                const b = new Boxed(p.a + p.b);
                acc = (acc + b.v) | 0;
            }
            return acc;
        },
    };
    return eng.run(n);
}
export function runSingleUpvalAndForwarded(n) {
    const child = (z) => stepA(z, 3);
    let acc = child(1);
    for (let i = 0; i < n; i++) {
        if ((i & 1) === 0) acc = (acc + stepA(acc, i)) | 0;
    }
    return acc;
}
// Skipped top -> compiled outerBridge (inner declared before `let bridged = stepA`) -> compiled innerBridge
export function outerBridge(n) {
    function innerBridge(limit) {
        let acc = 1;
        for (let i = 0; i < limit; i++) acc = (acc + bridged(acc, i)) | 0;
        return acc;
    }
    let bridged = stepA;
    return innerBridge(n);
}
// Cross-function lazy-init self-rebind: slowInit (non-leaf) replaces itself with stepA (leaf).
let lazyImpl = function slowInit(x, k) {
    let s = 0;
    for (let i = 0; i < 3; i++) s += i;
    lazyImpl = stepA;
    return (x + k + s) | 0;
};
export function runLazyImpl(n) {
    let acc = 1;
    for (let i = 0; i < n; i++) acc = (acc + lazyImpl(acc, i)) | 0;
    return acc;
}
// Depth-5 nested writer: mutation 5 closures deep must still poison sibling `runDeepWriter`.
let deepImpl = function deepSlow(x, k) {
    let s = 0;
    for (let i = 0; i < 2; i++) s += i;
    return (x + k + s) | 0;
};
const triggerDeep = () => () => () => () => () => { deepImpl = stepA; };
export function runDeepWriter(n) {
    triggerDeep()()()()();
    let acc = 1;
    for (let i = 0; i < n; i++) acc = (acc + deepImpl(acc, i)) | 0;
    return acc;
}
// Conditional factory on two unmutated targets (`stepA`, `plainSlow`): both register ternary
// and pre-initialized boxed `if` rebind must become Conflict rather than pinning `plainSlow`.
export function makeConditional(flag) {
    const chosen = flag ? stepA : plainSlow;
    let branched = stepA;
    if (!flag) {
        branched = plainSlow;
    }
    return function runConditional(n) {
        let acc = 1;
        for (let i = 0; i < n; i++) {
            acc = (acc + chosen(acc, i) + branched(acc, i)) | 0;
        }
        return acc;
    };
}
// Isolated factories for aliased local array boxes (direct, conditional in either branch
// order, and nested writer in either branch order) so no later write can mask an earlier one.
export function makeAliasedBox() {
    const box = [];
    box[0] = plainSlow;
    function runAliased(n) {
        let acc = 1;
        for (let i = 0; i < n; i++) acc = (acc + box[0](acc, i)) | 0;
        return acc;
    }
    const alias = box;
    alias[0] = stepA;
    return runAliased;
}
function makeLocalKeyBox(key) {
    const box = [];
    box[0] = plainSlow;
    function runLocalKey(n) {
        let acc = 1;
        for (let i = 0; i < n; i++) acc = (acc + box[0](acc, i)) | 0;
        return acc;
    }
    box[key] = stepA;
    return runLocalKey;
}
function makeNestedKeyBox(key) {
    const box = [];
    box[0] = plainSlow;
    function runNestedKey(n) {
        let acc = 1;
        for (let i = 0; i < n; i++) acc = (acc + box[0](acc, i)) | 0;
        return acc;
    }
    function writeKey(k) { box[k] = stepA; }
    writeKey(key);
    return runNestedKey;
}
export function makeCondAlias1(flag) {
    const box = [];
    box[0] = plainSlow;
    function runCondAlias1(n) {
        let acc = 1;
        for (let i = 0; i < n; i++) acc = (acc + box[0](acc, i)) | 0;
        return acc;
    }
    const alias = flag ? box : [];
    alias[0] = stepA;
    return runCondAlias1;
}
export function makeCondAlias2(flag) {
    const box = [];
    box[0] = plainSlow;
    function runCondAlias2(n) {
        let acc = 1;
        for (let i = 0; i < n; i++) acc = (acc + box[0](acc, i)) | 0;
        return acc;
    }
    const alias = flag ? [] : box;
    alias[0] = stepA;
    return runCondAlias2;
}
export function makeCondAliasNested1(flag) {
    const box = [];
    box[0] = plainSlow;
    function runCondAliasNested1(n) {
        let acc = 1;
        for (let i = 0; i < n; i++) acc = (acc + box[0](acc, i)) | 0;
        return acc;
    }
    const alias = flag ? box : [];
    const write = () => { alias[0] = stepA; };
    write();
    return runCondAliasNested1;
}
export function makeCondAliasNested2(flag) {
    const box = [];
    box[0] = plainSlow;
    function runCondAliasNested2(n) {
        let acc = 1;
        for (let i = 0; i < n; i++) acc = (acc + box[0](acc, i)) | 0;
        return acc;
    }
    const alias = flag ? [] : box;
    const write = () => { alias[0] = stepA; };
    write();
    return runCondAliasNested2;
}
// Parameter copied before being overwritten by an entry-block upvalue load must NOT get
// the post-overwrite hint (`use_i > def_i`).
export function paramBeforeOverwrite(f) {
    return f((f = stepA, 1), 2);
}
// Depth-9 capture chain of a reassigned non-function binding: must converge without
// triggering the pass-cap fallback and dropping unrelated hints in this module.
let deepCounter = 0;
deepCounter = 1;
const deepChain9 = () => () => () => () => () => () => () => () => () => deepCounter;
// Early return rebind: mutating a captured cell in a returning branch must remain sticky.
export function makeEarlyReturn(flag) {
    let impl = plainSlow;
    function runEarly(n) {
        let acc = 1;
        for (let i = 0; i < n; i++) acc = (acc + impl(acc, i)) | 0;
        return acc;
    }
    if (flag) {
        impl = stepA;
        return runEarly;
    }
    return runEarly;
}
// Mutation inside a catch handler after a normal `try` block must not be skipped.
let catchImpl = plainSlow;
try {
    throw 1;
} catch {
    catchImpl = stepA;
}
export function runCatchRebound(n) {
    let acc = 1;
    for (let i = 0; i < n; i++) acc = (acc + catchImpl(acc, i)) | 0;
    return acc;
}
let mutableHelper = stepA;
export function swapMutable(which) {
    mutableHelper = which === 0 ? stepA : which === 1 ? stepB : 42;
}
export function runMutableSwap(n) {
    let acc = 1;
    for (let i = 0; i < n; i++) {
        if (i === 4) swapMutable(1);
        acc = (acc + mutableHelper(acc, i)) | 0;
    }
    return acc;
}
let staticRebound = stepA;
export function runStaticRebound(n) {
    let acc = 1;
    for (let i = 0; i < n; i++) acc = (acc + staticRebound(acc, i)) | 0;
    return acc;
}
staticRebound = stepB;
export function badClassCall() {
    try { Boxed(1); } catch (e) { return e.name; }
    return "ok";
}
function makePoly(fn) {
    return function runPoly(n) {
        let s = 0;
        for (let i = 0; i < n; i++) s = (s + fn(s, i)) | 0;
        return s;
    };
}
export function runEdgeCases() {
    const rA = makePoly(stepA);
    const rB = makePoly(stepB);
    let err1 = "";
    swapMutable(2);
    try { runMutableSwap(1); } catch (e) { err1 = e.name; }
    const err2 = badClassCall();
    swapMutable(0);
    let iterSum = 0;
    for (const f of [stepA, stepB]) iterSum = (iterSum + f(iterSum, 2)) | 0;
    const condRes = makeConditional(true)(8) + makeConditional(false)(8);
    const aliasRes = (
        makeAliasedBox()(8)
        + makeLocalKeyBox(0)(8) + makeLocalKeyBox(1)(8)
        + makeNestedKeyBox(0)(8) + makeNestedKeyBox(1)(8)
        + makeCondAlias1(true)(8) + makeCondAlias1(false)(8)
        + makeCondAlias2(true)(8) + makeCondAlias2(false)(8)
        + makeCondAliasNested1(true)(8) + makeCondAliasNested1(false)(8)
        + makeCondAliasNested2(true)(8) + makeCondAliasNested2(false)(8)
        + paramBeforeOverwrite(stepB)
        + deepChain9()()()()()()()()()
    ) | 0;
    const earlyRes = makeEarlyReturn(true)(8) + makeEarlyReturn(false)(8);
    return [
        rA(10), rB(10), runStaticRebound(8), runDeepWriter(8),
        runCatchRebound(8), condRes, aliasRes, earlyRes, iterSum, err1, err2,
    ].join(":");
}
"#,
    )
    .unwrap();
    std::fs::write(
        &main_path,
        r#"
import {
    runMethodAndCtor,
    runSingleUpvalAndForwarded,
    outerBridge,
    runLazyImpl,
    runMutableSwap,
    runEdgeCases,
} from "./helper.mjs";
console.log(
    runMethodAndCtor(16),
    runSingleUpvalAndForwarded(12),
    outerBridge(10),
    runLazyImpl(10),
    runMutableSwap(10),
    runEdgeCases()
);
"#,
    )
    .unwrap();

    let ibc = ibex_compile::compile_file(&main_path, &CompileOptions::default()).unwrap();
    let view = ibex_bc::verify_module_header(&ibc).unwrap();
    let nf = view.header.num_functions;

    // Select hot callees + callers; deliberately skip <ibex-module-graph>,
    // module <script> init bodies, makePoly, triggerDeep, and swapMutable.
    let selected = [
        "stepA",
        "stepB",
        "stepC",
        "plainSlow",
        "Pair",
        "Boxed",
        "run",
        "runSingleUpvalAndForwarded",
        "outerBridge",
        "innerBridge",
        "slowInit",
        "runLazyImpl",
        "deepSlow",
        "runDeepWriter",
        "makeConditional",
        "runConditional",
        "makeAliasedBox",
        "makeCondAlias1",
        "makeCondAlias2",
        "makeCondAliasNested1",
        "makeCondAliasNested2",
        "paramBeforeOverwrite",
        "runAliased",
        "runLocalKey",
        "runNestedKey",
        "runCondAlias1",
        "runCondAlias2",
        "runCondAliasNested1",
        "runCondAliasNested2",
        "makeEarlyReturn",
        "runEarly",
        "runCatchRebound",
        "runMutableSwap",
        "runStaticRebound",
        "badClassCall",
        "runPoly",
        "runEdgeCases",
    ];
    let mut mask = vec![false; nf as usize];
    let mut name_to_id = std::collections::BTreeMap::new();
    for id in 0..nf {
        if let Some(se) = view
            .function_meta(id)
            .and_then(|m| view.string_entry(m.name_str))
            .filter(|se| !se.is_two_byte)
            && let Ok(name) = std::str::from_utf8(se.raw)
            && selected.contains(&name)
        {
            mask[id as usize] = true;
            name_to_id.insert(name.to_owned(), id);
        }
    }
    let step_a = name_to_id["stepA"];
    let step_b = name_to_id["stepB"];
    let plain_slow = name_to_id["plainSlow"];
    let pair_id = name_to_id["Pair"];
    let boxed_id = name_to_id["Boxed"];
    let slow_init = name_to_id["slowInit"];
    let deep_slow = name_to_id["deepSlow"];

    let emit_opts = EmitOptions {
        compile_mask: Some(mask),
        ..EmitOptions::default()
    };
    let c_src = emit_c_module_with_options(&ibc, &emit_opts).unwrap();

    let extract_fn = |fid: u32| -> &str {
        let sig = format!("int32_t ibex_aot_fn_{fid}_body(VmState");
        let start = c_src.find(&sig).unwrap_or_else(|| panic!("missing fn#{fid}"));
        let rest = &c_src[start..];
        let end = rest[sig.len()..]
            .find("\nIBEX_AOT_FN_LINK ")
            .or_else(|| rest[sig.len()..].find("\nconst IbexAotFn "))
            .map_or(rest.len(), |i| sig.len() + i);
        &rest[..end]
    };

    // Positive: LoadThis method `run` devirtualizes captured stepA leaf + Pair & Boxed ctors across loop.
    let run_body = extract_fn(name_to_id["run"]);
    assert!(run_body.contains(&format!("ibex_aot_fast_leaf_{step_a}(")));
    assert!(run_body.contains(&format!("ibex_aot_fast_ctor_{pair_id}(")));
    assert!(
        run_body.contains(&format!("ibex_aot_fast_ctor_{boxed_id}("))
            || run_body.contains(&format!("ibex_aot_fn_{boxed_id}("))
    );
    // Positive: forwarded immutable cell and skipped->compiled->compiled multi-pass ordering.
    assert!(extract_fn(name_to_id["runSingleUpvalAndForwarded"]).contains(&format!("ibex_aot_fast_leaf_{step_a}(")));
    assert!(extract_fn(name_to_id["innerBridge"]).contains(&format!("ibex_aot_fast_leaf_{step_a}(")));

    // Negative: cross-fn lazy-init, depth-5 nested writer, catch rebind, conditional joins on
    // unmutated targets, aliased local box, early-return rebind, sibling swap, poly, static rebind.
    for (fname, bad_id) in [
        ("runLazyImpl", slow_init),
        ("runDeepWriter", deep_slow),
        ("runCatchRebound", plain_slow),
        ("runConditional", plain_slow),
        ("runAliased", plain_slow),
        ("runLocalKey", plain_slow),
        ("runNestedKey", plain_slow),
        ("runCondAlias1", plain_slow),
        ("runCondAlias2", plain_slow),
        ("runCondAliasNested1", plain_slow),
        ("runCondAliasNested2", plain_slow),
        ("runEarly", plain_slow),
    ] {
        let body = extract_fn(name_to_id[fname]);
        assert!(
            !body.contains(&format!("ibex_aot_fn_{bad_id}("))
                && !body.contains(&format!("ibex_aot_fast_leaf_{step_a}("))
                && body.contains("ibex_aot_dispatch_fast_leaf("),
            "{fname} must not pin stale hint fn#{bad_id} or suppress generic leaf dispatch"
        );
    }
    for (fname, cids) in [
        ("runMutableSwap", vec![step_a, step_b]),
        ("runStaticRebound", vec![step_a, step_b]),
        ("runPoly", vec![step_a, step_b]),
        ("paramBeforeOverwrite", vec![step_a, step_b]),
    ] {
        let body = extract_fn(name_to_id[fname]);
        for cid in cids {
            assert!(
                !body.contains(&format!("ibex_aot_fast_leaf_{cid}("))
                    && !body.contains(&format!("ibex_aot_fn_{cid}(")),
                "{fname} must not pin fn#{cid}"
            );
        }
    }
    let bad_call_body = extract_fn(name_to_id["badClassCall"]);
    assert!(
        !bad_call_body.contains("compact_call")
            && !bad_call_body.contains(&format!("ibex_aot_fn_{boxed_id}("))
            && !bad_call_body.contains(&format!("ibex_aot_fast_leaf_{boxed_id}("))
    );

    let (expected, fuel) = run_interpreted(&ibc);
    assert!(expected.ends_with(":TypeError:TypeError"), "unexpected output: {expected}");

    let bin = dir.path().join("upval_hints_esm").with_extension(EXE_EXTENSION);
    compile_aot_binary_with_emit(
        &ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(rt),
            ubsan: true,
            ..Default::default()
        },
        &emit_opts,
    )
    .unwrap();

    for (step, gc) in [(None, false), (None, true), (Some("1"), false), (Some("7"), true)] {
        let mut cmd = Command::new(&bin);
        if let Some(step) = step {
            cmd.args(["--step-fuel", step]);
        }
        cmd.env_remove("IBEX_GC_STRESS");
        if gc {
            cmd.env("IBEX_GC_STRESS", "1");
        }
        let out = cmd.arg("--print-fuel").output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "step={step:?} gc={gc} stderr={err}");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected, "step={step:?} gc={gc}");
        if !gc {
            assert_eq!(parse_fuel(&err).0, fuel, "step={step:?} {err}");
        }
    }
}
