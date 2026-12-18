//! End-to-end AOT native compilation tests: tight loops, mixed AOT/interpreted calls,
//! `try/catch/finally`, native recursion guard (`aot_depth`), exact deterministic `fuel_spent`
//! & resumable `OutOfFuel` OSR pause/resume parity, `IBEX_GC_STRESS=1`, and Clang UBSan.
//!
//! @ref LLP 0004#settled-decisions-post-blind-panel — AOT verification gates

use ibex_aot::{
    CompileAotOptions, EmitOptions, IBEX_AOT_ABI_VERSION, compile_aot_binary,
    compile_aot_binary_with_emit, fnv1a64,
};
use ibex_compile::{CompileOptions, compile_source};
use ibex_vm::{Vm, VmConfig};
use std::env::consts::EXE_EXTENSION;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

fn ensure_aot_rt_lib() -> PathBuf {
    static RT_LIB: OnceLock<PathBuf> = OnceLock::new();
    RT_LIB
        .get_or_init(|| {
            if let Ok(p) = std::env::var("IBEX_AOT_RT_LIB") {
                let pb = PathBuf::from(p);
                if pb.is_file() {
                    return pb;
                }
            }
            let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            let root = manifest_dir.parent().unwrap().parent().unwrap();
            let status = Command::new("cargo")
                .args(["build", "-p", "ibex-aot-rt"])
                .current_dir(root)
                .status()
                .expect("failed to build ibex-aot-rt");
            assert!(status.success(), "cargo build -p ibex-aot-rt failed");
            let dbg = root.join("target/debug").join(ibex_aot::AOT_RT_LIB_NAME);
            assert!(dbg.is_file(), "missing {}", dbg.display());
            dbg
        })
        .clone()
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("ibex-aot-test-{}-{tag}-{id}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn compile_js(src: &str) -> Vec<u8> {
    compile_source(src, &CompileOptions::default()).expect("JS compilation failed")
}

fn run_interpreted(ibc: &[u8]) -> (String, u64) {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let buf = Arc::new(Mutex::new(String::new()));
    let buf2 = buf.clone();
    vm.print_sink = Some(Box::new(move |s| {
        let mut g = buf2.lock().unwrap();
        g.push_str(s);
        g.push('\n');
    }));
    vm.run_module(ibc.to_vec()).expect("interpreter run failed");
    let out = buf.lock().unwrap().trim().to_owned();
    (out, vm.fuel_spent())
}

fn parse_fuel_from_stderr(stderr: &str) -> (u64, Option<u64>) {
    let mut fuel = None;
    let mut pauses = None;
    for line in stderr.lines() {
        if let Some(rest) = line.strip_prefix("fuel_spent=") {
            fuel = rest.trim().parse::<u64>().ok();
        } else if let Some(rest) = line.strip_prefix("pauses=") {
            pauses = rest.trim().parse::<u64>().ok();
        }
    }
    (fuel.expect("missing fuel_spent= in stderr"), pauses)
}

#[test]
fn aot_tight_loops_and_fuel_parity() {
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("loops");

    let cases = [
        (
            "numeric-loop",
            r#"
            function sumLoop(n) {
                let s = 0;
                for (let i = 0; i < n; i++) s += (i & 3);
                return s;
            }
            console.log(sumLoop(10000));
            "#,
        ),
        (
            "uint8-sum",
            r#"
            function sumU8() {
                const buf = new Uint8Array(65536);
                buf.fill(3);
                buf[12345] = 7;
                let s = 0;
                for (let i = 0; i < buf.length; i++) s += buf[i];
                return s;
            }
            console.log(sumU8());
            "#,
        ),
        (
            "j1-4shape",
            r#"
            function makeList(n) {
                const arr = new Array(n);
                for (let i = 0; i < n; i++) {
                    const m = i % 4;
                    if (m === 0) arr[i] = { x: (i & 31) + 1, y: ((i + 1) & 31) + 1, z: ((i + 2) & 31) + 1 };
                    else if (m === 1) arr[i] = { a: 1, x: (i & 31) + 1, y: ((i + 1) & 31) + 1, z: ((i + 2) & 31) + 1 };
                    else if (m === 2) arr[i] = { a: 1, b: 2, x: (i & 31) + 1, y: ((i + 1) & 31) + 1, z: ((i + 2) & 31) + 1 };
                    else arr[i] = { a: 1, b: 2, c: 3, x: (i & 31) + 1, y: ((i + 1) & 31) + 1, z: ((i + 2) & 31) + 1 };
                }
                return arr;
            }
            const items = makeList(256);
            function dot(o) { return o.x * o.y + o.y * o.z + o.z * o.x; }
            let sum = 0;
            for (let i = 0; i < items.length; i++) sum += dot(items[i]);
            console.log(sum);
            "#,
        ),
    ];

    for (name, src) in cases {
        let ibc = compile_js(src);
        let (interp_out, interp_fuel) = run_interpreted(&ibc);
        let bin = dir.path().join(name).with_extension(EXE_EXTENSION);
        compile_aot_binary(
            &ibc,
            &bin,
            &CompileAotOptions {
                rt_lib_path: Some(rt.clone()),
                ..Default::default()
            },
        )
        .unwrap();
        let out = Command::new(&bin).arg("--print-fuel").output().unwrap();
        assert!(out.status.success(), "{name} failed: {:?}", String::from_utf8_lossy(&out.stderr));
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let (aot_fuel, _) = parse_fuel_from_stderr(&String::from_utf8_lossy(&out.stderr));
        assert_eq!(stdout, interp_out, "{name} stdout mismatch");
        assert_eq!(aot_fuel, interp_fuel, "{name} fuel_spent mismatch");
    }
}

#[test]
fn spread_method_call_preserves_forwarded_callback_fuel() {
    let ibc = compile_js(
        r#"
        function method(callback, x) { return callback(x) }
        function wrap(receiver, args) { return receiver.call(x => x + 1, ...args) }
        let sum = 0;
        for (let i = 0; i < 7; i++) sum += wrap({call: method}, [i]);
        try { wrap({call() { throw 3 }}, []); } catch (e) { sum += e; }
        print(sum);
        "#,
    );
    assert_selected_fuel_parity(&ibc, &[b"wrap"], &[(&[], "31")]);
}

#[test]
fn aot_named_store_resumes_cached_setters_with_the_same_fuel() {
    let ibc = compile_js(
        r#"
        let effects = 0;
        class Parent {
            set item(value) { ++effects; if (value === 5) throw value; this.result = 2 * value; }
        }
        const own = { set item(value) { effects += 3; this.result = value; } };
        const inherited = new Parent();
        function write(obj, n) {
            const live = n + 10;
            try { obj.item = n; } catch (e) { return live + e; }
            return live;
        }
        let sum = 0;
        for (let i = 0; i < 20; ++i) sum += write(i % 2 ? inherited : own, i);
        console.log([sum, effects, own.result, inherited.result].join('|'));
    "#,
    );
    assert_selected_fuel_parity(&ibc, &[b"write"], &[(&[], "395|40|18|38")]);
}

fn assert_selected_fuel_parity(ibc: &[u8], names: &[&[u8]], cases: &[(&[&str], &str)]) {
    let view = ibex_bc::verify_module_header(ibc).unwrap();
    let dir = TempDir::new("selected-fuel");
    let build = |native: bool| {
        let bin = dir
            .path()
            .join(if native { "selected" } else { "interpreted" })
            .with_extension(EXE_EXTENSION);
        let mask: Vec<_> = (0..view.header.num_functions)
            .map(|id| {
                native
                    && view
                        .string_entry(view.function_meta(id).unwrap().name_str)
                        .is_some_and(|name| names.contains(&name.raw))
            })
            .collect();
        assert_eq!(
            mask.iter().filter(|&&x| x).count(),
            if native { names.len() } else { 0 }
        );
        compile_aot_binary_with_emit(
            ibc,
            &bin,
            &CompileAotOptions {
                rt_lib_path: Some(ensure_aot_rt_lib()),
                ubsan: true,
                ..Default::default()
            },
            &EmitOptions {
                compile_mask: Some(mask),
                ..Default::default()
            },
        )
        .unwrap();
        bin
    };
    let interpreter = build(false);
    let selected = build(true);
    for &(args, expected_output) in cases {
        for stress in ["0", "1"] {
            for step in [None, Some("1"), Some("3"), Some("31")] {
                let observe = |bin: &Path| {
                    let mut cmd = Command::new(bin);
                    cmd.args(args);
                    if let Some(n) = step {
                        cmd.args(["--step-fuel", n]);
                    }
                    let out = cmd
                        .arg("--print-fuel")
                        .env("IBEX_GC_STRESS", stress)
                        .output()
                        .unwrap();
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    assert!(out.status.success(), "{stderr}");
                    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected_output);
                    parse_fuel_from_stderr(&stderr)
                };
                assert_eq!(
                    observe(&selected),
                    observe(&interpreter),
                    "step {step:?}, GC stress {stress}"
                );
            }
        }
    }
}

#[path = "aot_integration/indexed_walk.rs"]
mod indexed_walk;
#[path = "aot_integration/record_diff.rs"]
mod record_diff;
#[path = "aot_integration/text_loops.rs"]
mod text_loops;
#[path = "aot_integration/map_value_filter.rs"]
mod map_value_filter;

#[test]
fn literal_fields_and_string_addition_preserve_layout_coercion_and_fuel() {
    let ibc = compile_js(include_str!("fixtures/literal_initialization.js"));
    let generated = ibex_aot::emit_c_module(&ibc).unwrap();
    assert!(generated.contains("&& inline_new_object_buf_prefix(vm, cage,"));
    assert!(generated.contains("if (aot_concat_three_inline(vm, cage, r"));
    let expected = concat!(
        "true|[object Object]|a,b,c,constant|17|one|two|9|41|true|true|true|17|",
        "2.25|ab!|7!|éÿ!|55296|1|258|7!|ab|7|ab"
    );
    assert_selected_fuel_parity(&ibc, &[b"make", b"join"], &[(&[], expected)]);
}

#[test]
fn decimal_calls_preserve_rounding_lookup_and_fuel() {
    let ibc = compile_js(include_str!("fixtures/decimal_builtins.js"));
    let generated = ibex_aot::emit_c_module(&ibc).unwrap();
    assert!(generated.contains("&& try_short_decimal(vm, r"));
    assert!(generated.contains("&& try_to_fixed_two(vm, cage, _tv, r"));
    let base = concat!(
        "0|9.5|999999.99|-0|2.5|NaN|NaN|16|0.00|-0.00|0.00|0.01|0.01|0.13|",
        "1.00|2.67|9.99|10.00|100.00|1000000.00|1000000.00|NaN|Infinity|3|3.8|RangeError|2"
    );
    let unlocked = format!("{base}|overridden:1.25|getter:2|4");
    assert_selected_fuel_parity(&ibc, &[b"parse", b"format"], &[(&[], base), (&["--no-lockdown"], &unlocked)]);
}

#[test]
fn aot_custom_length_getter_matches_bytecode_fuel_and_exceptions() {
    let ibc = compile_js(
        r#"
        let trace = 0;
        class Counter {
            get length() {
                if (++trace === 4) throw 11;
                return this.n + trace;
            }
        }
        class Plain { get length() { return this.n + 1; } }
        function read(obj) { return obj.length; }
        const calls = [read], plain = new Plain(), counter = new Counter();
        plain.n = 4; counter.n = 7;
        let sum = 0;
        for (let i = 0; i < 8; i++) {
            try { sum += calls[0](i % 3 ? counter : plain); }
            catch (e) { sum += e; }
        }
        console.log(sum + ":" + trace);
    "#,
    );
    let (expected, fuel) = run_interpreted(&ibc);
    assert_eq!(expected.trim(), "65:5");
    let view = ibex_bc::verify_module_header(&ibc).unwrap();
    let mask: Vec<_> = (0..view.header.num_functions)
        .map(|id| {
            let meta = view.function_meta(id).unwrap();
            view.string_entry(meta.name_str)
                .is_some_and(|name| name.raw == b"read")
        })
        .collect();
    assert_eq!(mask.iter().filter(|&&selected| selected).count(), 1);
    let dir = TempDir::new("length-getter");
    let bin = dir.path().join("read").with_extension(EXE_EXTENSION);
    compile_aot_binary_with_emit(
        &ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(ensure_aot_rt_lib()),
            ..Default::default()
        },
        &EmitOptions {
            compile_mask: Some(mask),
            ..Default::default()
        },
    )
    .unwrap();
    for step in [None, Some("1"), Some("3"), Some("8"), Some("53")] {
        let mut command = Command::new(&bin);
        if let Some(step) = step {
            command.args(["--step-fuel", step]);
        }
        let output = command.arg("--print-fuel").output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}");
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim_end(), expected);
        assert_eq!(parse_fuel_from_stderr(&stderr).0, fuel, "step {step:?}");
    }
}

#[test]
fn selective_super_calls_match_interpreted_fuel_and_pauses() {
    let ibc = compile_js(
        r#"
        let trace = 0;
        class Base {
          constructor(x, y) {
            trace++;
            if (x < 0) throw x;
            this.val = x + (y || 0);
          }
        }
        class Direct extends Base { constructor(x, y) { super(x, y); this.val *= 2; } }
        class Spread extends Base { constructor(...args) { super(...args); this.val++; } }
        class Forward extends Base {}
        class Replace { constructor(x) { return {val:x+70}; } }
        class Replaced extends Replace { constructor(x) { super(x); this.val++; } }
        class InnerCatch extends Base { constructor(x) { try { super(x); } catch (e) { return {val:100-e}; } } }
        let sum = 0;
        for (let i = 0; i < 16; i++) {
         sum += new Direct(i, 4).val + new Spread(i, 3).val + new Forward(i, 2).val;
         sum += new Replaced(i).val + new InnerCatch(-i - 1).val;
         try { new Spread(-1, i); } catch (e) { sum += e; }
        }
        console.log(sum, trace);
    "#,
    );
    let (expected, fuel) = run_interpreted(&ibc);
    assert_eq!(expected.trim(), "3680 80");
    let view = ibex_bc::verify_module_header(&ibc).unwrap();
    let names: &[&[u8]] = &[b"Direct", b"Spread", b"Forward", b"Replaced", b"InnerCatch"];
    let mask: Vec<_> = (0..view.header.num_functions)
        .map(|id| {
            view.function_meta(id)
                .and_then(|meta| view.string_entry(meta.name_str))
                .is_some_and(|name| names.contains(&name.raw))
        })
        .collect();
    assert_eq!(mask.iter().filter(|&&enabled| enabled).count(), names.len());
    let dir = TempDir::new("super-fuel");
    let bin = dir.path().join("super").with_extension(EXE_EXTENSION);
    compile_aot_binary_with_emit(
        &ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(ensure_aot_rt_lib()),
            ..Default::default()
        },
        &EmitOptions {
            compile_mask: Some(mask),
            ..Default::default()
        },
    )
    .unwrap();
    for grant in [0, 1, 2, 5, 12, 24, 113] {
        let mut command = Command::new(&bin);
        if grant > 0 {
            command.args(["--step-fuel", &grant.to_string()]);
        }
        let run = command.arg("--print-fuel").output().unwrap();
        let stderr = String::from_utf8_lossy(&run.stderr);
        assert!(run.status.success(), "{stderr}");
        assert_eq!(String::from_utf8_lossy(&run.stdout).trim_end(), expected);
        let (spent, pauses) = parse_fuel_from_stderr(&stderr);
        assert_eq!(spent, fuel, "grant {grant}");
        if let Some(expected_pauses) = fuel.checked_div(grant) {
            assert_eq!(pauses, Some(expected_pauses), "grant {grant}");
        }
    }
}

#[test]
fn aot_stepped_osr_pause_resume_exact_fuel() {
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("osr");

    let src = r#"
        function leaf(x) { return x + 1; }
        function work(n) {
            let s = 0;
            for (let i = 0; i < n; i++) s += (i & 1);
            const buf = new Uint8Array(2048);
            buf.fill(2);
            for (let i = 0; i < buf.length; i++) s += buf[i];
            for (let i = 0; i < 200; i++) s += leaf(i);
            return s;
        }
        console.log(work(5000));
    "#;
    let ibc = compile_js(src);
    let (interp_out, interp_fuel) = run_interpreted(&ibc);
    let view = ibex_bc::verify_module_header(&ibc).unwrap();
    let nf = view.header.num_functions as usize;

    // Test both full AOT and mixed AOT/interpreted under resumable OSR fuel stepping!
    let masks: Vec<Option<Vec<bool>>> = vec![
        None,
        Some((0..nf).map(|i| i % 2 == 0).collect()),
        Some((0..nf).map(|i| i % 2 == 1).collect()),
    ];

    for (mi, mask) in masks.into_iter().enumerate() {
        let bin = dir
            .path()
            .join(format!("osr_{mi}"))
            .with_extension(EXE_EXTENSION);
        compile_aot_binary_with_emit(
            &ibc,
            &bin,
            &CompileAotOptions {
                rt_lib_path: Some(rt.clone()),
                ..Default::default()
            },
            &EmitOptions {
                compile_mask: mask,
                ..Default::default()
            },
        )
        .unwrap();

        let out = Command::new(&bin)
            .args(["--step-fuel", "300", "--print-fuel"])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "mask {mi} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        let (aot_fuel, pauses) = parse_fuel_from_stderr(&String::from_utf8_lossy(&out.stderr));
        assert_eq!(stdout, interp_out, "mask {mi} stdout mismatch");
        assert_eq!(aot_fuel, interp_fuel, "mask {mi} fuel_spent mismatch");
        assert!(pauses.unwrap_or(0) >= 5, "expected multiple OSR pauses, got {pauses:?}");
    }
}

#[test]
fn aot_closures_try_catch_finally_mixed_mode() {
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("mixed_exc");

    let src = r#"
        const log = [];
        function level3(x) {
            if (x > 0) throw new Error("boom-" + x);
            return "ok3";
        }
        function level2(x) {
            try {
                return level3(x);
            } catch (e) {
                log.push("l2-caught:" + e.message);
                if (x === 2) throw new Error("rethrow-2");
                return "recovered";
            } finally {
                log.push("l2-fin:" + x);
            }
        }
        function level1(x) {
            try {
                return level2(x);
            } catch (e) {
                log.push("l1-caught:" + e.message);
                return "l1-recovered";
            }
        }
        const r0 = level1(0);
        const r1 = level1(1);
        const r2 = level1(2);
        console.log(r0, r1, r2, log.join("|"));
    "#;
    let ibc = compile_js(src);
    let (interp_out, _) = run_interpreted(&ibc);
    let view = ibex_bc::verify_module_header(&ibc).unwrap();
    let nf = view.header.num_functions as usize;

    for (mi, mask) in [
        None,
        Some((0..nf).map(|i| i % 2 == 0).collect::<Vec<_>>()),
        Some((0..nf).map(|i| i % 2 == 1).collect::<Vec<_>>()),
    ]
    .into_iter()
    .enumerate()
    {
        let bin = dir
            .path()
            .join(format!("exc_{mi}"))
            .with_extension(EXE_EXTENSION);
        compile_aot_binary_with_emit(
            &ibc,
            &bin,
            &CompileAotOptions {
                rt_lib_path: Some(rt.clone()),
                ..Default::default()
            },
            &EmitOptions {
                compile_mask: mask,
                ..Default::default()
            },
        )
        .unwrap();
        let out = Command::new(&bin)
            .env("IBEX_GC_STRESS", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "mask {mi} failed: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), interp_out);
    }
}

#[test]
fn aot_deep_recursion_guard_and_gc_stress() {
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("recursion");

    let src = r#"
        function rec(n) { return rec(n + 1) + 1; }
        const live = { tag: "survived-gc", arr: [1, 2, 3] };
        let caught = "";
        try {
            rec(0);
        } catch (e) {
            caught = e.name + ":" + e.message;
        }
        console.log(caught, live.tag, live.arr[2]);
    "#;
    let ibc = compile_js(src);
    let bin = dir.path().join("rec_bin").with_extension(EXE_EXTENSION);
    compile_aot_binary(
        &ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(rt.clone()),
            ..Default::default()
        },
    )
    .unwrap();

    let out = Command::new(&bin)
        .env("IBEX_GC_STRESS", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "rec_bin failed: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    assert_eq!(stdout, "RangeError:Maximum call stack size exceeded survived-gc 3");
}

#[test]
fn aot_ubsan_and_gc_stress_edge_cases() {
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("ubsan");

    let src = r#"
        const o = { a: 1.5, b: 1e20, c: -1e20, d: 0 / 0, e: -0, f: Infinity };
        o.g = 3000000001;
        const arr = [1.5, 2.5, 3.5];
        const u8 = new Uint8Array(16);
        u8[0] = 300;
        u8[1] = -5;
        u8[2] = 1e20;
        u8[3] = 0 / 0;
        let bigIdx = arr[1e20];
        let negIdx = arr[-1];
        let nanIdx = arr[0 / 0];
        arr[1e20] = 99;
        const fns = [];
        for (let i = 0; i < 8; i++) {
            const x = i + 0.25;
            fns.push(() => x + o.a);
        }
        let sum = 0;
        for (let i = 0; i < fns.length; i++) sum += fns[i]();
        console.log(
            o.a, o.b, Object.is(o.e, -0), Number.isNaN(o.d),
            o.g & 1, (0 / 0) & -1,
            u8[0], u8[1], u8[2], u8[3],
            bigIdx === undefined, negIdx === undefined, nanIdx === undefined,
            sum
        );
    "#;
    let ibc = compile_js(src);
    let (interp_out, _) = run_interpreted(&ibc);
    let bin = dir.path().join("ubsan_bin").with_extension(EXE_EXTENSION);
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

    let out = Command::new(&bin)
        .env("IBEX_GC_STRESS", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "ubsan_bin failed (status {:?}): {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), interp_out);
}

#[test]
fn aot_register_verification_rejects_mismatches() {
    let ibc = compile_js("1 + 2;");
    let hash = fnv1a64(&ibc);
    let view = ibex_bc::verify_module_header(&ibc).unwrap();
    let nf = view.header.num_functions as usize;

    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.load_module(ibc).unwrap();

    // ABI 8 puts the private number bounds at different VM offsets.
    assert!(vm.register_aot_functions(hash, 8, &vec![None; nf]).is_err());
    // Wrong ABI version rejected.
    assert!(
        vm.register_aot_functions(hash, IBEX_AOT_ABI_VERSION + 1, &vec![None; nf])
            .is_err()
    );
    // Wrong content hash rejected.
    assert!(
        vm.register_aot_functions(hash ^ 1, IBEX_AOT_ABI_VERSION, &vec![None; nf])
            .is_err()
    );
    // Wrong function count rejected.
    assert!(
        vm.register_aot_functions(hash, IBEX_AOT_ABI_VERSION, &vec![None; nf + 1])
            .is_err()
    );
    // Valid metadata accepted.
    assert!(
        vm.register_aot_functions(hash, IBEX_AOT_ABI_VERSION, &vec![None; nf])
            .is_ok()
    );
}

#[test]
fn aot_concurrent_builds_same_bytecode_do_not_delete_each_others_temp_source() {
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("concurrent");
    let ibc = compile_js("function f(x) { return x * 3 + 1; } console.log(f(13));");

    // Wrapper `cc` script for thread 1: signals it started, waits for thread 2 to finish,
    // then invokes real `clang` on its own temporary `.c` input.
    let started_flag = dir.path().join("t1_started");
    let release_flag = dir.path().join("t1_release");
    let wrapper = dir.path().join("slow_cc.sh");
    let script = format!(
        "#!/bin/sh\nset -e\ntouch \"{}\"\nwhile [ ! -f \"{}\" ]; do sleep 0.02; done\nexec clang \"$@\"\n",
        started_flag.display(),
        release_flag.display()
    );
    std::fs::write(&wrapper, script).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let bin1 = dir.path().join("out_one").with_extension(EXE_EXTENSION);
    let bin2 = dir.path().join("out_two").with_extension(EXE_EXTENSION);
    let ibc1 = ibc.clone();
    let rt1 = rt.clone();
    let bin1_c = bin1.clone();
    let wrapper_c = wrapper.to_string_lossy().into_owned();
    let handle = std::thread::spawn(move || {
        compile_aot_binary(
            &ibc1,
            &bin1_c,
            &CompileAotOptions {
                rt_lib_path: Some(rt1),
                cc: Some(wrapper_c),
                ..Default::default()
            },
        )
    });

    // Wait until build 1 has created its temp file and entered the compiler wrapper.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !started_flag.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for thread 1 cc wrapper to start"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }

    // Run build 2 with the exact same bytecode to completion while build 1 is paused.
    compile_aot_binary(
        &ibc,
        &bin2,
        &CompileAotOptions {
            rt_lib_path: Some(rt.clone()),
            ..Default::default()
        },
    )
    .expect("second concurrent build must succeed");

    // Release build 1 — its private temp file must still exist!
    std::fs::write(&release_flag, b"go").unwrap();
    handle
        .join()
        .unwrap()
        .expect("first concurrent build must still find its temp C input");

    for bin in [&bin1, &bin2] {
        let out = Command::new(bin).output().unwrap();
        assert!(out.status.success());
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "40");
    }

    // Also verify failing compiler invocation cleans up its temp file.
    let bad_bin = dir.path().join("out_bad").with_extension(EXE_EXTENSION);
    let err = compile_aot_binary(
        &ibc,
        &bad_bin,
        &CompileAotOptions {
            rt_lib_path: Some(rt),
            cc: Some("/nonexistent/ibex-missing-cc".to_owned()),
            ..Default::default()
        },
    );
    assert!(err.is_err());
    let prefix = format!("ibex_aot_{}_{:016x}_", std::process::id(), fnv1a64(&ibc));
    let leaked: Vec<_> = std::fs::read_dir(std::env::temp_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with(&prefix))
        .collect();
    assert!(leaked.is_empty(), "leaked temp C files: {leaked:?}");
}

#[test]
fn aot_step_fuel_zero_rejected_and_step_fuel_one_completes() {
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("step_fuel_zero");
    let ibc = compile_js(
        "function seven(n) { let s = 0; for (let i = 0; i < n; i++) s += 1; return s; } console.log(seven(7));",
    );
    let bin = dir.path().join("seven_bin").with_extension(EXE_EXTENSION);
    compile_aot_binary(
        &ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(rt),
            ..Default::default()
        },
    )
    .unwrap();

    // `--step-fuel 0` must fail immediately instead of looping forever.
    let zero_out = Command::new(&bin)
        .args(["--step-fuel", "0"])
        .output()
        .unwrap();
    assert!(
        !zero_out.status.success(),
        "--step-fuel 0 must exit non-zero"
    );
    let zero_err = String::from_utf8_lossy(&zero_out.stderr);
    assert!(
        zero_err.contains("--step-fuel"),
        "expected diagnostic on stderr, got: {zero_err}"
    );

    // `--step-fuel 1` must print 7, report at least 1 pause, and exit 0.
    let one_out = Command::new(&bin)
        .args(["--step-fuel", "1", "--print-fuel"])
        .output()
        .unwrap();
    assert!(
        one_out.status.success(),
        "--step-fuel 1 failed: {}",
        String::from_utf8_lossy(&one_out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&one_out.stdout).trim(), "7");
    let (_, pauses) = parse_fuel_from_stderr(&String::from_utf8_lossy(&one_out.stderr));
    assert!(pauses.unwrap_or(0) >= 1, "expected at least one pause, got {pauses:?}");
}

#[test]
fn aot_liveness_filtered_spills_shrink_and_preserve_parity() {
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("liveness_spills");

    // Function with many dead temporaries across safepoints + try/catch where `keep`
    // is assigned BEFORE a throwing call that also overwrites `keep` on non-throw paths.
    let src = r#"
        function mayThrow(flag, v) {
            const box = { v, arr: [1, 2, v] };
            if (flag) throw new Error("boom-" + box.v);
            return box.v * 2;
        }
        function heavyTemps(n) {
            let t0 = n + 1, t1 = n + 2, t2 = n + 3, t3 = n + 4;
            let t4 = t0 + t1 + t2 + t3;
            let o0 = { a: t4 }, o1 = { b: t4 + 1 }, o2 = { c: t4 + 2 };
            let sum = o0.a + o1.b + o2.c;
            // Dead temporaries above; only `sum` and `keep` survive into try/catch & calls.
            let keep = { tag: "pre-throw", val: sum };
            try {
                keep = mayThrow(false, sum);
                keep = mayThrow(true, keep);
            } catch (e) {
                return keep + ":" + e.message;
            }
            return "unreachable:" + keep;
        }
        let acc = "";
        for (let i = 0; i < 4; i++) acc += heavyTemps(i) + "|";
        console.log(acc);
    "#;
    let ibc = compile_js(src);
    let (interp_out, interp_fuel) = run_interpreted(&ibc);

    let c_src = ibex_aot::emit_c_module(&ibc).unwrap();
    assert!(
        !c_src.contains("SPILL_ALL") && !c_src.contains("RELOAD_ALL"),
        "emitted C must use liveness-filtered spills instead of SPILL_ALL/RELOAD_ALL"
    );

    // Measure actual spilled-register stores vs full num_regs * spill_sites.
    let view = ibex_bc::verify_module_header(&ibc).unwrap();
    let mut total_live_spills = 0usize;
    let mut total_all_spills = 0usize;
    for id in 0..view.header.num_functions {
        let fa = ibex_aot::analyze::analyze_function(&view, id).unwrap();
        let nregs = fa.meta.num_regs as usize;
        for &live in &fa.live_after {
            total_live_spills += live.len();
            total_all_spills += nregs;
        }
    }
    assert!(
        total_live_spills * 2 < total_all_spills,
        "expected >50% reduction in register spill slots (live={total_live_spills}, all={total_all_spills})"
    );

    // Build with UBSan enabled and execute under --step-fuel 1 AND IBEX_GC_STRESS=1!
    let bin = dir
        .path()
        .join("liveness_ubsan_bin")
        .with_extension(EXE_EXTENSION);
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

    let out = Command::new(&bin)
        .args(["--step-fuel", "1", "--print-fuel"])
        .env("IBEX_GC_STRESS", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "liveness UBSan + GC stress + step-fuel 1 failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let (aot_fuel, pauses) = parse_fuel_from_stderr(&String::from_utf8_lossy(&out.stderr));
    assert_eq!(stdout, interp_out);
    assert_eq!(aot_fuel, interp_fuel);
    assert!(pauses.unwrap_or(0) >= 5);
}

#[test]
fn aot_selective_manifest_cpuprofile_and_text_budget() {
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("selective_aot");

    let src = r#"
        function hotKernel(n) {
            let s = 0;
            for (let i = 0; i < n; i++) s += (i & 7) + 1;
            return s;
        }
        function coldOne(x) {
            const o = { a: x + 1, b: x + 2, c: x + 3 };
            return o.a + o.b + o.c + (x > 0 ? "pos" : "neg");
        }
        function coldTwo(x) {
            const arr = [x, x + 1, x + 2, x + 3];
            let acc = 0;
            for (let i = 0; i < arr.length; i++) acc += arr[i];
            return acc;
        }
        function coldThree(a, b, c) {
            const obj = { k1: a, k2: b, k3: c };
            return obj.k1 * 2 + obj.k2 * 3 + obj.k3 * 5;
        }
        const h = hotKernel(4000);
        console.log(h, coldOne(3), coldTwo(5), coldThree(2, 4, 6));
    "#;
    let ibc = compile_source(
        src,
        &CompileOptions {
            filename: "app.js".to_owned(),
            ..Default::default()
        },
    )
    .expect("JS compilation failed");
    let (interp_out, interp_fuel) = run_interpreted(&ibc);
    let opts = CompileAotOptions {
        rt_lib_path: Some(rt),
        ..Default::default()
    };

    // 1. Measure whole-program `.text` size first.
    let full_report =
        ibex_aot::plan_selective_aot(&ibc, None, None, &opts, &EmitOptions::default()).unwrap();
    assert!(full_report.compiled_count() >= 5);
    assert!(full_report.total_text_bytes > 0);

    // 2. Explicit JSON manifest selecting only `hotKernel`.
    let manifest =
        ibex_aot::parse_selection_manifest(r#"{"functions": ["hotKernel"]}"#).unwrap();
    let bin_manifest = dir
        .path()
        .join("sel_manifest")
        .with_extension(EXE_EXTENSION);
    let rep_manifest =
        ibex_aot::compile_selective_aot_binary(&ibc, &bin_manifest, &opts, Some(&manifest), None)
            .unwrap();
    assert_eq!(rep_manifest.compiled_count(), 1);
    assert!(rep_manifest.total_text_bytes < full_report.total_text_bytes);
    let formatted = rep_manifest.format_report();
    assert!(formatted.contains("hotKernel"));
    assert!(formatted.contains("[interpreted]"));

    let out1 = Command::new(&bin_manifest)
        .arg("--print-fuel")
        .output()
        .unwrap();
    assert!(out1.status.success(), "{}", String::from_utf8_lossy(&out1.stderr));
    assert_eq!(String::from_utf8_lossy(&out1.stdout).trim(), interp_out);
    assert_eq!(
        parse_fuel_from_stderr(&String::from_utf8_lossy(&out1.stderr)).0,
        interp_fuel
    );

    // 3. `.cpuprofile` input + strict `--aot-text-budget-kb` cap smaller than full `.text`.
    let cpuprofile = r#"{
        "nodes": [
            {"id": 1, "callFrame": {"functionName": "(root)", "url": ""}, "hitCount": 0, "children": [2, 3, 4]},
            {"id": 2, "callFrame": {"functionName": "hotKernel", "url": "app.js"}, "hitCount": 100},
            {"id": 3, "callFrame": {"functionName": "coldOne", "url": "app.js"}, "hitCount": 2},
            {"id": 4, "callFrame": {"functionName": "coldTwo", "url": "app.js"}, "hitCount": 1},
            {"id": 5, "callFrame": {"functionName": "coldThree", "url": "app.js"}, "hitCount": 1}
        ],
        "startTime": 0,
        "endTime": 10500,
        "samples": [2, 3, 4, 5],
        "timeDeltas": [0, 10000, 200, 150]
    }"#;
    let prof_manifest = ibex_aot::parse_selection_manifest(cpuprofile).unwrap();
    // Pick a KiB budget strictly above hotKernel's size + other overhead, and strictly below full `.text`.
    let hot_entry = rep_manifest
        .entries
        .iter()
        .find(|e| e.name == "hotKernel")
        .unwrap();
    let min_for_hot = rep_manifest.other_text_bytes + hot_entry.text_bytes;
    let budget_kb = min_for_hot.div_ceil(1024).max(1);
    let cap_bytes = budget_kb * 1024;
    assert!(
        cap_bytes < full_report.total_text_bytes,
        "test setup expects budget ({cap_bytes} B) < full ({} B)",
        full_report.total_text_bytes
    );

    let bin_budget = dir.path().join("sel_budget").with_extension(EXE_EXTENSION);
    let rep_budget = ibex_aot::compile_selective_aot_binary(
        &ibc,
        &bin_budget,
        &opts,
        Some(&prof_manifest),
        Some(budget_kb),
    )
    .unwrap();
    assert!(
        rep_budget.total_text_bytes <= cap_bytes,
        "packed AOT .text ({} B) exceeded budget ({cap_bytes} B)",
        rep_budget.total_text_bytes
    );
    assert!(
        rep_budget
            .entries
            .iter()
            .any(|e| e.name == "hotKernel" && e.compiled),
        "hottest function hotKernel must be packed first under budget"
    );
    assert!(
        rep_budget.compiled_count() < full_report.compiled_count(),
        "tight budget must leave cold functions interpreted"
    );

    let out2 = Command::new(&bin_budget)
        .args(["--step-fuel", "500", "--print-fuel"])
        .env("IBEX_GC_STRESS", "1")
        .output()
        .unwrap();
    assert!(out2.status.success(), "{}", String::from_utf8_lossy(&out2.stderr));
    assert_eq!(String::from_utf8_lossy(&out2.stdout).trim(), interp_out);
    assert_eq!(
        parse_fuel_from_stderr(&String::from_utf8_lossy(&out2.stderr)).0,
        interp_fuel
    );

    // 4. Fail-closed __TEXT cap: budget of 0 KiB must return Err and never link a binary.
    let bin_zero = dir
        .path()
        .join("sel_zero_fail")
        .with_extension(EXE_EXTENSION);
    let err_zero = ibex_aot::compile_selective_aot_binary(
        &ibc,
        &bin_zero,
        &opts,
        Some(&manifest),
        Some(0),
    );
    assert!(err_zero.is_err(), "budget=0 KiB must fail closed");
    assert!(!bin_zero.exists(), "failed budget build must not emit binary");

    // 5. Unmatched selectors are surfaced cleanly on AotTextReport.
    let unmatched_manifest =
        ibex_aot::parse_selection_manifest(r#"["hotKernel", "doesNotExist"]"#).unwrap();
    let rep_unmatched = ibex_aot::plan_selective_aot(
        &ibc,
        Some(&unmatched_manifest),
        None,
        &opts,
        &EmitOptions::default(),
    )
    .unwrap();
    assert_eq!(rep_unmatched.unmatched_selectors, vec!["doesNotExist".to_owned()]);

    // 6. `.cpuprofile` disambiguates two anonymous arrow functions by (url, lineNumber).
    let anon_src = "const fns = [(x) => x + 1,\n\n\n(n) => {\n  let s = 0;\n  for (let i = 0; i < n; i++) s += i;\n  return s;\n}];\nconsole.log(fns[0](1), fns[1](10));\n";
    let anon_ibc = compile_source(
        anon_src,
        &CompileOptions {
            filename: "anon.js".to_owned(),
            ..Default::default()
        },
    )
    .unwrap();
    // Line 6 (1-based) => lineNumber 5 (0-based) is inside `hotArrow`, NOT `coldArrow` (line 1 / lineNumber 0).
    let anon_prof = r#"{
        "nodes": [
            {"id": 1, "callFrame": {"functionName": "(root)", "url": "", "lineNumber": -1}, "hitCount": 0, "children": [2]},
            {"id": 2, "callFrame": {"functionName": "<anonymous>", "url": "anon.js", "lineNumber": 5}, "hitCount": 50}
        ],
        "startTime": 0,
        "endTime": 5000,
        "samples": [2],
        "timeDeltas": [0]
    }"#;
    let anon_manifest = ibex_aot::parse_selection_manifest(anon_prof).unwrap();
    let anon_rep = ibex_aot::plan_selective_aot(
        &anon_ibc,
        Some(&anon_manifest),
        None,
        &opts,
        &EmitOptions::default(),
    )
    .unwrap();
    assert_eq!(
        anon_rep.compiled_count(),
        1,
        "only the hot anonymous arrow at line 5 must match, not coldArrow at line 0"
    );
}

#[test]
fn aot_callprop0_getter_gc_stress_and_dead_root_reclamation() {
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("callprop0-b1");
    let src = r#"
        function mk() {
            return {
                get run() {
                    return function () { return [1, 2, 3].length; };
                }
            };
        }
        function f() {
            const o = mk();
            return o.run();
        }
        let sum = 0;
        for (let i = 0; i < 8; i++) sum += f();
        console.log(sum);
    "#;
    let ibc = compile_js(src);
    let (interp_out, interp_fuel) = run_interpreted(&ibc);
    assert_eq!(interp_out, "24");

    // Compile with full UBSan enabled and run under IBEX_GC_STRESS=1 (normal + --step-fuel 1).
    let bin = dir
        .path()
        .join("callprop0_ubsan")
        .with_extension(EXE_EXTENSION);
    compile_aot_binary(
        &ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(rt),
            ubsan: true,
            ..Default::default()
        },
    )
    .expect("UBSan compile failed");

    let out_norm = Command::new(&bin)
        .arg("--print-fuel")
        .env("IBEX_GC_STRESS", "1")
        .output()
        .unwrap();
    assert!(
        out_norm.status.success(),
        "CallProp0 getter AOT+UBSan+GC_STRESS failed:\n{}",
        String::from_utf8_lossy(&out_norm.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out_norm.stdout).trim(), interp_out);
    assert_eq!(
        parse_fuel_from_stderr(&String::from_utf8_lossy(&out_norm.stderr)).0,
        interp_fuel
    );

    let out_step = Command::new(&bin)
        .args(["--step-fuel", "1", "--print-fuel"])
        .env("IBEX_GC_STRESS", "1")
        .output()
        .unwrap();
    assert!(
        out_step.status.success(),
        "CallProp0 getter AOT+UBSan+GC_STRESS --step-fuel 1 failed:\n{}",
        String::from_utf8_lossy(&out_step.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out_step.stdout).trim(), interp_out);
    assert!(
        parse_fuel_from_stderr(&String::from_utf8_lossy(&out_step.stderr))
            .1
            .unwrap_or(0)
            > 0
    );
}

#[test]
fn aot_array_index_destructuring_does_not_poison_synth_pic() {
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("array-idx-destr");
    let src = r#"
        function get0Empty(a) { const { "0": v } = a; return v; }
        function get0Hole(a) { const { "0": v } = a; return v; }
        function get0Proto(a) { const { "0": v } = a; return v; }
        function get0Get(a) { const { "0": v } = a; return v; }
        const fmt = (xs) => xs.map(String).join(":");
        const r1 = [get0Empty([]), get0Empty([42])];
        const r2 = [get0Hole([, 2]), get0Hole([99])];
        Array.prototype[0] = "proto";
        const r3 = [get0Proto([]), get0Proto([42])];
        delete Array.prototype[0];
        let hits = 0;
        Object.defineProperty(Array.prototype, "0", { get() { hits++; return "g" + this.length; }, configurable: true });
        const r4 = [get0Get([]), get0Get([42]), hits];
        delete Array.prototype[0];
        console.log([fmt(r1), fmt(r2), fmt(r3), fmt(r4)].join("|"));
    "#;
    let ibc = compile_js(src);
    let bin = dir.path().join("array_idx_destr").with_extension(EXE_EXTENSION);
    compile_aot_binary(
        &ibc,
        &bin,
        &CompileAotOptions { rt_lib_path: Some(rt), ubsan: true, ..Default::default() },
    )
    .expect("AOT compile failed");

    let out = Command::new(&bin)
        .arg("--no-lockdown")
        .env("IBEX_GC_STRESS", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "AOT failed:\n{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "undefined:42|undefined:99|proto:42|g0:42:1");
}

// @ref LLP 0004#tiled-numeric-stencils — ordered neighbours and complete row backedges.
#[test]
fn aot_tiled_stencil_preserves_neighbours_and_fuel() {
    let dir = TempDir::new("stencil");
    let src = r#"
        function sweep(x, rhs, w, h, stride, scale, weight) {
            for (var y = 1; y <= h; y++) {
                var north = (y-1)*stride;
                var pos = y*stride;
                var south = (y+1)*stride;
                var left = x[pos];
                ++pos;
                for (var i = 1; i <= w; i++)
                    left = x[pos] = (rhs[pos] - weight * (left + x[++pos] - x[++north] + x[++south])) * scale;
            }
        }
        function check(w, h, stride, alias, short, scale) {
            var n = (h + 2) * stride - short;
            var a = [], b = [];
            for (var p = 0; p < n; ++p) {
                a[p] = (p * 19 % 67) - 17.25;
                b[p] = (p * 11 % 29) + 0.125;
            }
            sweep(a, alias ? a : b, w, h, stride, scale, w === 9 ? 1 : 0.5);
            if (w === 128) print(a[stride+1],a[8*stride+w],a[h*stride+w]);
            else print(a.join(','));
        }
        // Sweep across slice boundaries and a partial tail.
        check(128, 37, 130, false, 0, 0.125);
        // Unit factor, full tile plus short tile, then fewer than four rows.
        check(9, 12, 11, false, 0, 0.125);
        check(9, 4, 11, false, 1, 0.125);
        check(9, 4, 11, false, 2, 0.125);
        check(9, 3, 11, false, 0, 0.125);
        check(9, 19, 12, false, 0, 0.25);
        check(7, 14, 9, false, 0, 0.125);
        check(7, 16, 9, true, 0, 0.125);
        check(5, 11, 5, false, 0, 0.25);
        check(5, 8, 7, false, 2, 0.25);
        check(6, 8, 8, false, 0, -0);
        check(6, 8, 8, false, 0, 0/0);
        check(3, 10, 5, false, 0, "0.5");
        check(0, 12, 4, false, 0, 1);
        check(2.5, 9, 6, false, 0, 0.125);
        check(3, 8.5, 6, false, 0, 0.125);
        // Distinct views can overlap even when their first addresses differ.
        var backing = new Float64Array(101);
        for (var j = 0; j < 101; ++j) backing[j] = j + 0.125;
        sweep(backing.subarray(0,100), backing.subarray(1), 8, 8, 10, 0.25, 0.5);
        print(backing.join());
        var holey = [], dst = [], reads = 0;
        for (var j = 0; j < 100; ++j) { holey[j] = j + 0.125; dst[j] = j + 0.25; }
        delete holey[27];
        var proto = Object.create(Array.prototype);
        Object.defineProperty(proto, '27', { get() { ++reads; return dst[16]; } });
        Object.setPrototypeOf(holey, proto);
        sweep(dst, holey, 8, 8, 10, 0.25, 0.5);
        print(reads, dst.join());
    "#;
    let ibc = compile_js(src);
    let code = ibex_aot::emit_c_module(&ibc).unwrap();
    assert!(code.contains("tiled numeric stencil"));
    assert_eq!(code.matches("while (_rows >= 8u)").count(), 2);
    assert_eq!(code.matches("while (_rows >= 4u)").count(), 1);
    for (from, to) in [
        ("(y-1)*stride", "(y-1)*stride + 1"), // diagonal dependency
        ("left = x[pos] =", "x[pos] ="),     // stale left neighbour
        ("x[++south]", "x[south]"),         // stationary cursor
        ("rhs[pos]", "rhs[pos] + reads++"), // observable side effect
        ("++pos;", "++pos; print(pos);"),
    ] {
        let rejected = compile_js(&src.replace(from, to));
        assert!(!ibex_aot::emit_c_module(&rejected).unwrap().contains("tiled numeric stencil"), "{to}");
    }
    let (expected, fuel) = run_interpreted(&ibc);
    let bin = dir.path().join("stencil").with_extension(EXE_EXTENSION);
    compile_aot_binary(&ibc, &bin, &CompileAotOptions {
        rt_lib_path: Some(ensure_aot_rt_lib()),
        ubsan: true,
        ..Default::default()
    }).unwrap();
    for step in [None, Some("83"), Some("3"), Some("1"), Some("516"), Some("517"), Some("1033")] {
        let mut cmd = Command::new(&bin);
        if let Some(step) = step {
            cmd.args(["--step-fuel", step]).env("IBEX_GC_STRESS", "1");
        }
        let out = cmd.arg("--print-fuel").output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{stderr}");
        assert_eq!(parse_fuel_from_stderr(&stderr).0, fuel);
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected);
    }
}

// @ref LLP 0031.001#recognition-and-exits — aliased writes, changed bounds and mid-body exits.
#[test]
fn captured_limit_loops_preserve_results_and_fuel() {
    let ibc = compile_js(r#"
        let bound = 5;
        function sweep(a, b, start) {
            let j = start;
            for (var i = 0; i <= bound; ++i) a[j] = a[j] + b[++j];
            return i + "/" + j;
        }
        function scale(a) {
            for (var i = 0; i < bound; ++i) a[i] = a[i] * 2;
            return i;
        }
        function change(a) {
            for (var i = 0; i < bound; ++i) { a[i] = -a[i]; bound = 0; }
        }
        const a = [0.5, 1.5, 2.5, 3.5, 4.5, 5.5, 6.5];
        print(sweep(a, a, 0), a.join());
        bound = 1.5;
        print(scale(a), sweep(a, a, 1), a.join());
        bound = -1;
        print(sweep(a, a, 0));
        bound = NaN;
        print(sweep(a, a, 0));
        // The last read b[++j] falls off the packed storage after two writes.
        // The getter changes the limit for the next iteration.
        const proto = Object.create(Array.prototype);
        Object.defineProperty(proto, '7', { get() { bound = 0; return 10; } });
        Object.setPrototypeOf(a, proto);
        bound = 6;
        print(sweep(a, a, 4), a.join(), bound);
        bound = { valueOf() { bound = 1; return 2; } };
        print(scale(a), a.join(), bound);
        change(a);
        print(a.join(), bound);
        const b = new Array(128);
        for (let i = 0; i < 128; ++i) b[i] = i;
        for (let i = 0; i < 128; ++i) b[i] = i + 0.25;
        bound = 128;
        print(scale(b), b[0], b[127]);

        function rows(out, src, height, pitch) {
            for (var y = 0; y < height; ++y) {
                var j = y * pitch, u = j + pitch;
                for (var x = 0; x < bound; ++x) {
                    out[j] = src[j] + src[j + 1] * 0.25;
                    src[u] = out[j] - src[u];
                    ++j;
                    ++u;
                }
            }
            return [x, j, u].join();
        }
        function counter(a, i) {
            for (; i < bound; ++i) a[i] = 1 / i;
        }
        bound = 4;
        counter(b, -0);
        print(b[0], b[3]);
        const c = [0.25, 1.5, 2.5, 3.5, 4.5, 5.5, 6.5, 7.5, 8.5, 9.5, 10.5, 11.5];
        print(rows(c, c, 2, 4), c.join());
        c[1] = NaN;
        // The last scalar iteration stores out[j] before src[u] misses.
        // Replaying the store would change the aliased result.
        print(rows(c, c, 1, 9), c.join());
        print(sweep(b, b, -1), b[-1], sweep(b, b, 0.5), b[0.5]);
        delete c[2];
        print(rows(b, c, 1, 4), b.slice(0, 4).join(), c.join());
    "#);
    let c = ibex_aot::emit_c_module(&ibc).unwrap();
    let report = ibex_aot::analyze_module_report(&ibc).unwrap();
    for (name, expected) in [("sweep", true), ("scale", true), ("rows", true), ("counter", true), ("change", false)] {
        let f = report.functions.iter().find(|f| f.name == name).unwrap();
        let signature = format!("_fn_{}(VmState *vm, CallFrame *fp, uint64_t *out_ret) {{", f.fn_id);
        let body = c.split_once(&signature).unwrap().1.split("\n}").next().unwrap();
        assert_eq!(body.contains("captured cursor ranges"), expected, "{name}");
        assert_eq!(f.counted_loops.iter().any(|l| l.kind == "typed_numeric"), expected, "{name}");
    }

    let (output, fuel) = run_interpreted(&ibc);
    let dir = TempDir::new("captured");
    let bin = dir.path().join("sweep").with_extension(EXE_EXTENSION);
    compile_aot_binary(
        &ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(ensure_aot_rt_lib()),
            ubsan: true,
            ..Default::default()
        },
    )
    .unwrap();
    for (step, stress) in [(None, false), (Some("7"), false), (Some("1"), true)] {
        let mut cmd = Command::new(&bin);
        if let Some(n) = step {
            cmd.args(["--step-fuel", n]);
        }
        if stress {
            cmd.env("IBEX_GC_STRESS", "1");
        }
        let result = cmd.arg("--print-fuel").output().unwrap();
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(result.status.success(), "{stderr}");
        assert_eq!(String::from_utf8_lossy(&result.stdout).trim(), output);
        assert_eq!(parse_fuel_from_stderr(&stderr).0, fuel);
    }
}

#[test]
fn named_native_calls_preserve_lookup_coercions_and_fuel() {
    let ibc = compile_js(include_str!("fixtures/named_native.js"));
    let generated = ibex_aot::emit_c_module(&ibc).unwrap();
    for id in ["BID_STRING_CTOR", "BID_ARRAY_IS_ARRAY", "BID_MATH_MAX"] {
        assert!(generated.contains(&format!("if (_nbid == {id} &&")));
    }
    assert_selected_fuel_parity(
        &ibc,
        &[b"identityText", b"actualArray", b"maximum", b"longer"],
        &[
            (&[], "ab|-13|converted|false|false|true|true|true|TypeError|4|Infinity|-5|0|-Infinity|NaN|11|5|ab"),
            (&["--no-lockdown"], "ab|-13|converted|false|false|true|true|true|TypeError|4|Infinity|-5|0|-Infinity|NaN|11|5|ab|60|60|true|false|abab"),
        ],
    );
}

#[test]
fn indexed_appends_keep_captures_lookups_and_fuel() {
    let ibc = compile_js(include_str!("fixtures/captured_append.js"));
    let generated = ibex_aot::emit_c_module(&ibc).unwrap();
    assert!(generated.contains("uint32_t n = ibex_aot_append_loop("));
    assert_selected_fuel_parity(
        &ibc, &[b"push", b"flush"], &[(&[], "aβdexyz123a11c|aβde|aβdex!!!")],
    );
}
