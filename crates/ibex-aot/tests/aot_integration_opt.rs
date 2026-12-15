#![allow(dead_code, unused_imports)]
//! End-to-end AOT native compilation tests: tight loops, mixed AOT/interpreted calls,
//! `try/catch/finally`, native recursion guard (`aot_depth`), exact deterministic `fuel_spent`
//! & resumable `OutOfFuel` OSR pause/resume parity, `IBEX_GC_STRESS=1`, and Clang UBSan.
//!
//! @ref LLP 0004#settled-decisions-post-blind-panel — AOT verification gates

#[path = "aot_integration_opt/fast_leaf_fields.rs"]
mod fast_leaf_fields;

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
fn fuzz_malformed_ibc_and_snapshot_corpus() {
    // Deterministic xorshift64 PRNG so CI and local runs are 100% reproducible.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn usize(&mut self, bound: usize) -> usize {
            if bound == 0 {
                0
            } else {
                (self.next() as usize) % bound
            }
        }
    }

    let mut rng = Rng(0x5eed_cafe_beef_0006);

    // 1. Corpus fuzz `verify_module_header` + `verify_function` on mutated/truncated `.ibc` seeds.
    let ibc_seeds = [
        compile_js("function f(a, b) { try { return a + b; } catch (e) { return 0; } } f(1, 2);"),
        compile_js("const arr = [1, 2, 3]; let s = 0; for (let i = 0; i < arr.length; i++) s += arr[i];"),
        compile_js("class C { #x = 1; m() { return this.#x; } } new C().m();"),
    ];

    for seed in &ibc_seeds {
        // Every prefix truncation must cleanly return Err (or valid Ok), never panic.
        for cut in (0..seed.len()).step_by((seed.len() / 32).max(1)) {
            if let Ok(view) = ibex_bc::verify_module_header(&seed[..cut]) {
                for id in 0..view.header.num_functions {
                    let _ = ibex_bc::verify_function(&view, id);
                }
            }
        }
        // 500 deterministic random mutations per seed.
        for _ in 0..500 {
            let mut buf = seed.clone();
            let flips = 1 + rng.usize(6);
            for _ in 0..flips {
                let idx = rng.usize(buf.len());
                buf[idx] ^= 1u8.wrapping_shl(rng.usize(8) as u32);
            }
            if rng.usize(4) == 0 && buf.len() > 8 {
                let new_len = rng.usize(buf.len());
                buf.truncate(new_len);
            }
            if let Ok(view) = ibex_bc::verify_module_header(&buf) {
                for id in 0..view.header.num_functions {
                    let _ = ibex_bc::verify_function(&view, id);
                }
            }
        }
    }
    // Random garbage buffers.
    for _ in 0..200 {
        let len = rng.usize(256);
        let mut buf = vec![0u8; len];
        for b in &mut buf {
            *b = rng.next() as u8;
        }
        if let Ok(view) = ibex_bc::verify_module_header(&buf) {
            for id in 0..view.header.num_functions {
                let _ = ibex_bc::verify_function(&view, id);
            }
        }
    }

    // 2. Corpus fuzz `Vm::from_snapshot` with recomputed IBS0 checksum so deep validation
    //    (alignment, cell bounds, kind checks, SmallValue tags) is thoroughly exercised!
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let snap_ibc = compile_js(
        r#"
        globalThis.state = {
            nums: [1, 2.5, -0],
            str: "hello-snapshot",
            re: /abc\d+/g,
            map: new Map([["k", { v: 42 }]]),
            fn: (x) => x + 1,
        };
        "#,
    );
    vm.run_module(snap_ibc).unwrap();
    let snap_seed = vm.save_snapshot().expect("snapshot creation must succeed");
    assert!(snap_seed.len() > 64);
    let max_heap = VmConfig::default().max_heap_bytes;

    // Helper: recompute IBS0 v11 header checksum (`bytes[8..16] = snapshot_checksum(&bytes[16..])`).
    let rehash = |buf: &mut [u8]| {
        if buf.len() >= 16 {
            let csum = ibex_vm::snapshot::snapshot_checksum(&buf[16..]);
            buf[8..16].copy_from_slice(&csum.to_le_bytes());
        }
    };

    // Truncations of valid snapshot (both raw and re-checksummed).
    for cut in [0, 4, 8, 15, 16, 20, 64, 128, snap_seed.len() / 2, snap_seed.len() - 1] {
        let mut trunc = snap_seed[..cut.min(snap_seed.len())].to_vec();
        assert!(Vm::from_snapshot(&trunc, max_heap).is_err());
        rehash(&mut trunc);
        assert!(Vm::from_snapshot(&trunc, max_heap).is_err());
    }

    // 250 deterministic deep mutations with valid checksums (including unaligned-pointer bitflips!).
    for iter in 0..250 {
        let mut buf = snap_seed.clone();
        if iter < 40 {
            // Specifically target low 3 bits of u32s in header/root/cell tables to test unaligned HeapPtr32 rejection.
            let off = 16 + rng.usize(buf.len() - 16);
            buf[off] |= 1u8 << (rng.usize(3) as u32);
        } else {
            let flips = 1 + rng.usize(4);
            for _ in 0..flips {
                let off = 16 + rng.usize(buf.len() - 16);
                buf[off] ^= (rng.next() as u8).max(1);
            }
        }
        rehash(&mut buf);
        // Must NEVER panic (either safely restored or cleanly rejected with Err).
        let _ = Vm::from_snapshot(&buf, max_heap);
    }
}

#[test]
fn aot_speculative_fast_leaf_hits_fallbacks_fuel_and_gc_stress() {
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("fast_leaf_soundness");

    let src = r#"
        "use strict";
        const _hold = [];
        function opaque(x) { _hold.push(x); return _hold[_hold.length - 1]; }

        // 1. Arithmetic & bitwise fast leaf (hits on numbers, bails on valueOf / string concat).
        const arithLeaf = opaque(function (a, b, c) {
            return ((a * 3 + b) - (c & 7));
        });

        // 2. Closure capturing mutable upvalue cell (GetUpval + LoadCell + BitAndI8N).
        function makeCounterReader() {
            let cur = 10;
            const reader = opaque(function (x) { return (cur + (x & 7)); });
            const bump = function (d) { cur += d; };
            return { reader, bump };
        }
        const cr = makeCounterReader();

        // 3. GetById fast leaf (monomorphic + polymorphic PIC hits, plus getter & proto fallback).
        const readPair = opaque(function (o) {
            return o.x + o.y;
        });

        // 4. Validator-style fast leaf with TypeOf + GetLength + JStrictNeq + NewObjectWithBuffer + PutOwnBySlot.
        function makeStrCheck(lo, hi) {
            return opaque(function (v, tag) {
                if (typeof v !== "string" || v.length < lo || v.length > hi) {
                    return { ok: false, err: tag };
                }
                return { ok: true, value: v };
            });
        }
        const checkStr = makeStrCheck(2, 8);

        // 5. Method call (CallProp0) fast leaf reading `this.a + this.b`.
        class Pt {
            constructor(a, b) { this.a = a; this.b = b; }
            sum() { return this.a + this.b; }
        }
        const pt = opaque(new Pt(7, 11));

        // Warm up & exercise fast hits (plus non-getter/non-valueOf fallbacks).
        let total = 0;
        for (let i = 0; i < 40; i++) {
            total += arithLeaf(i, i + 1, i + 2);
            if (i === 15) cr.bump(5);
            total += cr.reader(i);
            total += pt.sum();
        }

        // Polymorphic GetById inside fast leaf + prototype property.
        const proto = { y: 100 };
        const pObj = Object.create(proto);
        pObj.x = 23;
        const shapes = [
            { x: 1, y: 2 },
            { a: 0, x: 3, y: 4 },
            { a: 0, b: 0, x: 5, y: 6 },
            pObj,
        ];
        for (let r = 0; r < 6; r++) {
            for (let i = 0; i < shapes.length; i++) total += readPair(shapes[i]);
        }

        // String-concat speculative fallback (bails out of numeric Add -> exact slow path).
        const fallbackStr = arithLeaf(1, "px", 0);

        // Validator fast-leaf hits + UTF-16 string equality bailout + non-int32 double tag fallback.
        const v1 = checkStr("hello", "t1");
        const v2 = checkStr("x", 1.5);
        const v3 = checkStr("héllo", "t3");
        const v4 = checkStr(123, "t4");

        console.log(
            total,
            fallbackStr,
            v1.ok, v1.value,
            v2.ok, v2.err,
            v3.ok, v3.value,
            v4.ok, v4.err
        );
    "#;

    let ibc = compile_js(src);
    let c_src = ibex_aot::emit_c_module(&ibc).unwrap();
    assert!(
        c_src.contains("ibex_aot_fast_leaf_"),
        "expected speculative fast-leaf helpers in emitted C"
    );

    let (interp_out, interp_fuel) = run_interpreted(&ibc);

    let bin = dir
        .path()
        .join("fast_leaf_bin")
        .with_extension(EXE_EXTENSION);
    ibex_aot::compile_aot_binary(
        &ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(rt.clone()),
            ..Default::default()
        },
    )
    .unwrap();

    // Normal run: exact output + exact fuel parity.
    let out_norm = Command::new(&bin).arg("--print-fuel").output().unwrap();
    assert!(out_norm.status.success(), "{}", String::from_utf8_lossy(&out_norm.stderr));
    assert_eq!(String::from_utf8_lossy(&out_norm.stdout).trim(), interp_out);
    assert_eq!(
        parse_fuel_from_stderr(&String::from_utf8_lossy(&out_norm.stderr)).0,
        interp_fuel
    );

    // `--step-fuel 1` parity: forces fuel exhaustion on every single call & backedge.
    let out_step1 = Command::new(&bin)
        .args(["--step-fuel", "1", "--print-fuel"])
        .output()
        .unwrap();
    assert!(out_step1.status.success(), "{}", String::from_utf8_lossy(&out_step1.stderr));
    assert_eq!(String::from_utf8_lossy(&out_step1.stdout).trim(), interp_out);
    assert_eq!(
        parse_fuel_from_stderr(&String::from_utf8_lossy(&out_step1.stderr)).0,
        interp_fuel
    );

    // `IBEX_GC_STRESS=1`: forces nursery rollback / slow path on allocating fast leaves.
    let out_gc = Command::new(&bin)
        .arg("--print-fuel")
        .env("IBEX_GC_STRESS", "1")
        .output()
        .unwrap();
    assert!(out_gc.status.success(), "{}", String::from_utf8_lossy(&out_gc.stderr));
    assert_eq!(String::from_utf8_lossy(&out_gc.stdout).trim(), interp_out);
    assert_eq!(
        parse_fuel_from_stderr(&String::from_utf8_lossy(&out_gc.stderr)).0,
        interp_fuel
    );

    // Speculative fallback with observable side effects (`valueOf()` and getter must run ONCE).
    let side_effect_src = r#"
        "use strict";
        const _hold = [];
        function opaque(x) { _hold.push(x); return _hold[_hold.length - 1]; }
        const arithLeaf = opaque(function (a, b, c) { return ((a * 3 + b) - (c & 7)); });
        const readPair = opaque(function (o) { return o.x + o.y; });
        let valueOfCalls = 0;
        const weird = { valueOf() { valueOfCalls++; return 9; } };
        let getterCalls = 0;
        const gObj = { x: 4 };
        Object.defineProperty(gObj, "y", { get() { getterCalls++; return 50; } });
        let s = arithLeaf(2, 3, 4) + arithLeaf(weird, 2, 3);
        s += readPair({ x: 1, y: 2 }) + readPair(gObj);
        console.log(s, valueOfCalls, getterCalls);
    "#;
    let se_ibc = compile_js(side_effect_src);
    let (se_interp_out, _) = run_interpreted(&se_ibc);
    let bin_ubsan = dir
        .path()
        .join("fast_leaf_ubsan")
        .with_extension(EXE_EXTENSION);
    ibex_aot::compile_aot_binary(
        &se_ibc,
        &bin_ubsan,
        &CompileAotOptions {
            rt_lib_path: Some(rt),
            ubsan: true,
            ..Default::default()
        },
    )
    .unwrap();
    let out_ub = Command::new(&bin_ubsan)
        .args(["--step-fuel", "1"])
        .env("IBEX_GC_STRESS", "1")
        .output()
        .unwrap();
    assert!(out_ub.status.success(), "{}", String::from_utf8_lossy(&out_ub.stderr));
    assert_eq!(String::from_utf8_lossy(&out_ub.stdout).trim(), se_interp_out);
}

#[test]
fn aot_get_by_id_cse_and_cold_pic_soundness() {
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("cse_pic_soundness");

    let src = r#"
        "use strict";
        // 1. Straight-line multi-field read on same object (exercises Producer + Consumers CSE).
        function read3(o) {
            return o.x + o.y + o.z;
        }

        // 2. Intervening getter transitions `o` to overflow slots & forces nursery churn before `o.z`.
        function readWithGetterMutation(o) {
            const a = o.x;
            const b = o.y;
            const c = o.z;
            return a * 100 + b * 10 + c;
        }

        // 3. Intervening `valueOf()` slow path inside Mul mutates `o`'s shape & `o.z` before `o.z` read.
        function readWithValueOfMutation(o, mult) {
            const prod = o.x * mult;
            return prod + o.z;
        }

        // 4. Self-overwrite `p = p.next; p.val` (must NOT reuse stale header after `p` is overwritten).
        function walkList(head) {
            let p = head;
            let s = p.val;
            p = p.next;
            s += p.val;
            p = p.next;
            s += p.val;
            return s;
        }

        // 5. Polymorphic PutById across 4 shapes + overflow + non-int32 double.
        function writePoly(arr) {
            for (let i = 0; i < arr.length; i++) {
                arr[i].v = i + 0.5;
                arr[i].added = i * 2;
            }
        }

        // Exercise polymorphic read3 (inline, overflow, proto, absent).
        const big = { p0: 0, p1: 1, p2: 2, p3: 3, p4: 4, p5: 5, p6: 6, p7: 7, p8: 8, x: 10, y: 20, z: 30 };
        const proto = { y: 5 };
        const withProto = Object.create(proto);
        withProto.x = 2;
        withProto.z = 8;
        const list = [
            { x: 1, y: 2, z: 3 },
            { a: 1, x: 4, y: 5, z: 6 },
            big,
            withProto,
        ];
        let sum = 0;
        for (let r = 0; r < 6; r++) {
            for (let i = 0; i < list.length; i++) sum += read3(list[i]);
        }

        // Warm up readWithGetterMutation on plain objects, then pass mutating getter object!
        const plain = { x: 1, y: 2, z: 3 };
        let gSum = 0;
        for (let i = 0; i < 5; i++) gSum += readWithGetterMutation(plain);
        const mutObj = { x: 3, z: 4 };
        Object.defineProperty(mutObj, "y", {
            get() {
                // Force shape transition + overflow slots + allocations before `o.z` is read.
                this.e0 = 1; this.e1 = 2; this.e2 = 3; this.e3 = 4;
                this.e4 = 5; this.e5 = 6; this.e6 = 7; this.e7 = 8;
                const trash = [];
                for (let k = 0; k < 20; k++) trash.push({ k, s: "gc" + k });
                this.z = 9;
                return 7;
            },
        });
        gSum += readWithGetterMutation(mutObj);

        // Warm up readWithValueOfMutation with numbers, then pass mutating valueOf object!
        const voObj = { x: 6, z: 1 };
        let voSum = 0;
        for (let i = 0; i < 5; i++) voSum += readWithValueOfMutation(voObj, 2);
        const mutMult = {
            valueOf() {
                voObj.k0 = 1; voObj.k1 = 2; voObj.k2 = 3; voObj.k3 = 4;
                voObj.k4 = 5; voObj.k5 = 6; voObj.k6 = 7; voObj.k7 = 8;
                voObj.z = 77;
                return 5;
            },
        };
        voSum += readWithValueOfMutation(voObj, mutMult);

        // Self-overwrite linked list.
        const n3 = { val: 300, next: null };
        const n2 = { val: 20, next: n3, pad: 1 };
        const n1 = { val: 1, next: n2, pad: 1, pad2: 2 };
        const listSum = walkList(n1);

        // Polymorphic PutById.
        const pArr = [
            { v: 0 },
            { a: 1, v: 0 },
            { a: 1, b: 2, v: 0 },
            { a: 1, b: 2, c: 3, v: 0 },
        ];
        writePoly(pArr);
        let putSum = 0;
        for (let i = 0; i < pArr.length; i++) putSum += pArr[i].v + pArr[i].added;

        console.log(sum, gSum, voSum, listSum, putSum);
    "#;

    let ibc = compile_js(src);
    let c_src = ibex_aot::emit_c_module(&ibc).unwrap();
    assert!(c_src.contains("_cse_hdr_"), "expected Same-Object GetById CSE in emitted C");
    assert!(
        c_src.contains("_cold_pic_get_extra"),
        "expected outlined cold GetById secondary PIC helper in emitted C"
    );
    assert!(
        c_src.contains("_cold_pic_put_poly"),
        "expected outlined cold PutById polymorphic PIC helper in emitted C"
    );

    let (interp_out, interp_fuel) = run_interpreted(&ibc);

    let bin = dir.path().join("cse_pic_bin").with_extension(EXE_EXTENSION);
    ibex_aot::compile_aot_binary(
        &ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(rt.clone()),
            ..Default::default()
        },
    )
    .unwrap();

    let mut prev_fuel = None;
    for args in [&["--print-fuel"][..], &["--step-fuel", "1", "--print-fuel"][..]] {
        let out = Command::new(&bin)
            .args(args)
            .env("IBEX_GC_STRESS", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), interp_out);
        let aot_fuel = parse_fuel_from_stderr(&String::from_utf8_lossy(&out.stderr)).0;
        assert_eq!(aot_fuel, interp_fuel, "AOT vs interpreter fuel mismatch ({args:?})");
        if let Some(pf) = prev_fuel {
            assert_eq!(aot_fuel, pf, "AOT normal vs --step-fuel 1 fuel mismatch");
        }
        prev_fuel = Some(aot_fuel);
    }

    // UBSan + GC stress build.
    let bin_ubsan = dir
        .path()
        .join("cse_pic_ubsan")
        .with_extension(EXE_EXTENSION);
    ibex_aot::compile_aot_binary(
        &ibc,
        &bin_ubsan,
        &CompileAotOptions {
            rt_lib_path: Some(rt),
            ubsan: true,
            ..Default::default()
        },
    )
    .unwrap();
    let out_ub = Command::new(&bin_ubsan)
        .env("IBEX_GC_STRESS", "1")
        .output()
        .unwrap();
    assert!(out_ub.status.success(), "{}", String::from_utf8_lossy(&out_ub.stderr));
    assert_eq!(String::from_utf8_lossy(&out_ub.stdout).trim(), interp_out);
}

#[test]
fn aot_fast_leaf_post_alloc_rollback_and_depth_limit() {
    let dir = TempDir::new("rollback_depth");
    let rt = ensure_aot_rt_lib();
    // Exercises non-stress post-allocation FL_BAIL() (single + nested alloc rollback on getter,
    // 5th shape PIC miss, non-object) AND stack-overflow parity at depth 256 calling a fast leaf.
    let src = r#"
function mk(o) { return { a: 1, b: o.x }; }
function mk2(o) { return { inner: { k: 7 }, b: o.x }; }
function leaf(n) { return n + 1; }
function rec(d) { return d === 0 ? leaf(41) : rec(d - 1); }

const s1 = { x: 10 }, s2 = { a: 1, x: 20 }, s3 = { b: 1, x: 30 }, s4 = { c: 1, x: 40 }, s5 = { d: 1, x: 50 };
let getterCalls = 0;
const gObj = { get x() { getterCalls++; return 99; } };
const vals = [s1, s2, s3, s4, s5, gObj, 42];
let acc = 0;
for (let i = 0; i < 40; i++) {
  const o = vals[i % vals.length];
  const r1 = mk(o);
  const r2 = mk2(o);
  acc += (r1.b || 0) + r2.inner.k + (r2.b || 0);
}
let depthHit = "ok";
try { rec(256); } catch (e) { depthHit = e.name; }
console.log(acc + "," + getterCalls + "," + depthHit);
"#;
    let ibc = compile_js(src);
    let c_src = ibex_aot::emit_c_module(&ibc).unwrap();
    assert!(c_src.contains("_fast_leaf_"), "expected fast-leaf helpers in emitted C");
    let (interp_out, _) = run_interpreted(&ibc);
    let bin = dir
        .path()
        .join("rollback_depth_bin")
        .with_extension(EXE_EXTENSION);
    ibex_aot::compile_aot_binary(
        &ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(rt),
            ubsan: true,
            ..Default::default()
        },
    )
    .unwrap();
    let out = Command::new(&bin).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let actual = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    assert!(actual.ends_with(",RangeError"), "expected RangeError at AOT depth 256, got {actual}");
    let expected_prefix = interp_out.rsplit_once(',').unwrap().0;
    let actual_prefix = actual.rsplit_once(',').unwrap().0;
    assert_eq!(actual_prefix, expected_prefix);
}

#[test]
fn aot_dense_array_read_loop_holes_bailout_and_fuel_parity() {
    let (dir, rt) = (TempDir::new("dar_bailout"), ensure_aot_rt_lib());
    let src = r#"const arr = new Array(80);
for (let i = 0; i < 80; i++) {
  if (i % 4 === 0) arr[i] = JSON.parse('{"a":1,"b":2,"c":3,"d":4,"x":' + (i + 1) + ',"y":2,"z":3}');
  else if (i % 4 === 1) { const o = {}; o.a=1; o.b=2; o.c=3; o.d=4; o.x=i+1; o.y=2; o.z=3; arr[i] = o; }
  else if (i % 4 === 2) arr[i] = { a: 9, b: 8, x: i + 1, y: 2, z: 3 };
  else arr[i] = { a: 9, b: 8, c: 7, x: i + 1, y: 2, z: 3 };
}
delete arr[10]; arr[25] = { x: "10", y: 2, z: 3 }; arr[50] = { a:1,b:2,c:3,d:4,e:5, x: 5, y: 6, z: 7 };
function sumDense(xs) { let s = 0; const n = xs.length; for (let i = 0; i < n; i++) { const o = xs[i]; s += o.x * o.y + o.z; } return s; }
let holeErr = ""; try { sumDense(arr); } catch (e) { holeErr = e.name; }
const dense = Array.from(arr, (x) => x || { a:1,b:2,c:3,d:4,x:1,y:1,z:1 });
const inh = Object.create({ toJSON() { return "proto-tj"; } }); inh.a = 1;
const fnTj = function () {}; fnTj.toJSON = function (k) { return "fn:" + k; };
console.log(holeErr + "|" + sumDense(dense) + "|" + JSON.stringify({ inh, f: fnTj }));"#;
    let ibc = compile_js(src);
    assert!(ibex_aot::emit_c_module(&ibc).unwrap().contains("L_dar_bail_"));
    let (interp_out, _) = run_interpreted(&ibc);
    let bin = dir.path().join("dar_bin").with_extension(EXE_EXTENSION);
    ibex_aot::compile_aot_binary(&ibc, &bin, &CompileAotOptions { rt_lib_path: Some(rt), ubsan: true, ..Default::default() }).unwrap();
    for args in [&[][..], &["--step-fuel", "7"][..]] {
        let out = Command::new(&bin).args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), interp_out);
    }
}

#[test]
fn compact_native_call_preserves_last_use_operands_on_resume() {
    // Ten sites select compact lowering. Extra arguments exercise the array
    // ABI alongside the register ABI. lastIndex detects skipped or repeated calls.
    let source = format!(
        "function scan(re, a) {{ {} print(re.lastIndex); }} scan(/a/g, ['aaaaaaaaaaaaaaa']);",
        "re.exec(a[0]); re.exec(a[0], 1, 2);".repeat(5)
    );
    let ibc = compile_js(&source);
    let (expected, fuel) = run_interpreted(&ibc);
    assert_eq!(expected, "10");
    let dir = TempDir::new("compact_resume");
    let bin = compile_resume_binary(&ibc, &dir);
    for step in 1..=fuel + 1 {
        let out = Command::new(&bin)
            .args(["--step-fuel", &step.to_string(), "--print-fuel"])
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "step={step}: {err}");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected);
        let (spent, pauses) = parse_fuel_from_stderr(&err);
        assert_eq!(spent, fuel, "step={step}");
        if step < fuel {
            assert!(pauses.unwrap() > 0);
        }
    }
}

#[test]
fn native_construct_preserves_last_use_operands_on_resume() {
    // Set charges fuel in batches of 1024. Use a reusable array so a retry
    // starts from the same input even if construction already consumed items.
    let ibc = compile_js(
        "function collect(input) { var set = new Set(input[0]); print(set.size); }
         var values = [];
         for (var i = 0; i < 1100; i++) values.push(i);
         collect([values]);",
    );
    let (expected, _) = run_interpreted(&ibc);
    assert_eq!(expected, "1100");
    let dir = TempDir::new("construct_resume");
    let bin = compile_resume_binary(&ibc, &dir);
    let out = Command::new(bin)
        .args(["--step-fuel", "1500", "--print-fuel"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected);
    assert!(parse_fuel_from_stderr(&err).1.unwrap() > 0);
}

fn compile_resume_binary(ibc: &[u8], dir: &TempDir) -> PathBuf {
    let bin = dir.path().join("scan").with_extension(EXE_EXTENSION);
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
    bin
}

#[test]
fn affine_array_loops_preserve_aliases_shifted_reads_bailouts_and_fuel() {
    let ibc = compile_js(r#"
function relax(x, y, i, j, width, s) {
  for (var k = 1; k <= width; ++k)
    s = x[i] = (s + x[++i] + y[++j]) * 0.5;
  return [s, i, j, k];
}
function smooth3(dst, src, o, i, n) {
  for (let k = 0; k < n; k++) {
    dst[o++] = 0.25 * src[i] + 0.5 * src[i + 1] + 0.25 * src[i + 2];
    i++;
  }
  return [o, i];
}
function diffShift(dst, src, n) {
  for (let i = 0; i < n; i++) {
    dst[i] = src[i + 1] - src[i];
  }
}
function shift(x, y, i, j, n, s) {
  while (--n >= 0) {
    s = (s + x[i++]) & 255;
    y[j++] = s;
  }
  return [s, i, j, n];
}
function swap(x, y, i, j, n) {
  for (var k = 0; k < n; k++) {
    x[i++] = y[j];
    y[j++] = k;
  }
  return [i, j, k];
}
function adjust(x, y, i, j, n) {
  for (var k = 0; k < n; k++) {
    x[i] -= y[++j];
    y[i] += x[j];
    ++i;
  }
  return [i, j, k];
}
function makeCaptured(size) {
  var width = size;
  function capturedLoop(x, y, i, j, s) {
    for (var k = 1; k <= width; ++k)
      s = x[i] = (s + x[++i] + y[++j]) * 0.5;
    return [s, i, j, k];
  }
  width = width + 1;
  return capturedLoop;
}

// PackedDouble literal arrays, SmallValue SMI arrays, HoleyValues arrays, and Float64Arrays.
var pdA = [0.25, 1.25], pdB = [0.5, 1.5];
for (var i = 2; i < 48; i++) { pdA.push(i + 0.25); pdB.push(i + 0.5); }
var smi = [], holey = new Array(48);
for (var i = 0; i < 48; i++) { smi.push(i); holey[i] = i; }
var f64Buf = new ArrayBuffer(64 * 8);
var f64Lo = new Float64Array(f64Buf, 0, 48);
var f64Hi = new Float64Array(f64Buf, 8, 48);
for (var i = 0; i < 48; i++) f64Lo[i] = i + 0.125;

// 1. Aliases and shifted reads/writes on PackedDouble and overlapping Float64Array views.
print(relax(pdA, pdA, 0, 3, 20, 1), pdA[19]);
print(smooth3(pdB, pdB, 0, 0, 20), pdB[0], pdB[19]);
print(smooth3(f64Lo, f64Hi, 0, 0, 20), f64Lo[0], f64Lo[19]);
print(smooth3(f64Hi, f64Lo, 0, 0, 20), f64Hi[0], f64Hi[19]);
diffShift(pdB, pdA, 20);
print(pdB[0], pdB[19]);
diffShift(f64Lo, f64Hi, 20);
print(f64Lo[0], f64Lo[19]);

// 2. Signed zero, object key coercion side-effects, RequireObject throw.
print(adjust(pdA, pdA, -0, 0, 24), pdA[0], pdA[23]);
var calls = "";
var key = {
  toString: function() { calls += "s"; return "0"; },
  valueOf: function() { calls += "v"; return 0; }
};
print(adjust(pdA, pdA, key, 0, 3), calls, pdA[0]);
try { adjust(null, pdA, key, 0, 2); } catch (e) { print(e.name, calls); }

// 3. SmallValue SMI arrays, aliased countdown, holes, mixed element bailout, prototype setter on hole.
print(shift(smi, smi, 0, 1, 25, 2), smi[24]);
delete holey[10]; holey[12] = "7";
print(shift(holey, smi, 0, 1, 25, 4), smi[24]);
var protoHits = 0;
var customProto = Object.create(Array.prototype);
Object.defineProperty(customProto, 10, {
  configurable: true,
  set: function(v) { protoHits += v; },
  get: function() { return 99; }
});
Object.setPrototypeOf(holey, customProto);
print(shift(smi, holey, 0, 1, 25, 4), holey[10], holey[12], protoHits);
Object.setPrototypeOf(holey, Array.prototype);

// 4. Differing lengths, non-integer cursor, zero/fractional countdown.
var shortArr = [1, 2, 3, 4];
print(relax(shortArr, pdA, 0, 4, 10, 1), shortArr.length);
print(relax(pdA, pdA, 0.25, 0, 2, 1), pdA[0.25]);
print(shift(smi, pdA, 0, 0, 0, 3), shift(smi, pdA, 0, 0, 1.5, 3));

// 5. Partial-write replay safety: second access fails on multi-store / read-after-store loops.
var s1 = [10, 20, 30, 40, 50, 60];
var s2 = [1, 2, 3, 4, 5, 6];
delete s2[3];
print(swap(s1, s2, 0, 0, 5), s1[2], s1[3], s2[2], s2[3]);
var a1 = [10, 20, 30, 40, 50, 60];
var a2 = [1, 2, 3, "4", 5, 6];
print(adjust(a1, a2, 0, 0, 4), a1[2], a1[3], a2[2], a2[3]);
print(swap(smi, smi, 1, 0, 24), smi[24]);
print(swap(smi, new Uint16Array(20), 0, 0, 19), smi[18]);

// 6. Frozen target throws without corrupting earlier arrays; frozen read-only source still works.
var roFrozen = [1.5, 2.5, 3.5, 4.5, 5.5, 6.5, 7.5, 8.5];
Object.freeze(roFrozen);
var dstForFrozen = [0.5, 0.5, 0.5, 0.5, 0.5, 0.5];
print(smooth3(dstForFrozen, roFrozen, 0, 0, 6), dstForFrozen[0], dstForFrozen[5]);
Object.freeze(smi);
var beforeFreeze = pdA[0];
try { adjust(pdA, smi, 0, 0, 10); } catch (e) { print(e.name, pdA[0] === beforeFreeze); }
try { swap(smi, pdA, 0, 0, 10); } catch (e) { print(e.name, pdA[0] === beforeFreeze); }

// 7. BoxedDouble reads from HoleyValues (read-only reduction hitting -0 & NaN, PackedDouble write, and SMI write bailout).
function dotShifted(a, b, i, j, n) {
  var s = 0;
  for (let k = 0; k < n; k++) {
    s += a[i++] * b[j++];
  }
  return s;
}
function copyScale(dst, src, o, i, n, scale) {
  for (let k = 0; k < n; k++) {
    dst[o++] = src[i++] * scale;
  }
}
var boxedIn = new Array(20);
for (var k = 0; k < 20; k++) boxedIn[k] = k === 4 ? -0 : k === 5 ? NaN : k + 0.5;
print(dotShifted(boxedIn, pdA, 0, 1, 5), dotShifted(boxedIn, pdA, 0, 1, 7), dotShifted(boxedIn, pdA, 6, 2, 10));
var pdFromBoxed = [0.5, 0.5];
for (var k = 2; k < 20; k++) pdFromBoxed.push(0.5);
copyScale(pdFromBoxed, boxedIn, 0, 0, 10, 2);
print(Object.is(pdFromBoxed[4], -0), 1 / pdFromBoxed[4], pdFromBoxed[5], pdFromBoxed[9]);
var smiOut = [];
for (var k = 0; k < 20; k++) smiOut.push(k);
diffShift(smiOut, boxedIn, 16);
print(smiOut[0], smiOut[3], smiOut[4], smiOut[15]);

// 8. Signed-zero carry & store preservation (PackedDouble and SmallValue bailout).
function negZeroSweep(dst, src, n) {
  var c = -0;
  for (let i = 0; i < n; i++) {
    c = src[i] * -0;
    dst[i] = c;
  }
  return c;
}
var nzSrc = [1.5, 2.5, 3.5, 4.5, 5.5, 6.5];
var nzPd = [1.5, 1.5, 1.5, 1.5, 1.5, 1.5];
var nzCarry = negZeroSweep(nzPd, nzSrc, 6);
print(Object.is(nzCarry, -0), Object.is(nzPd[0], -0), Object.is(nzPd[5], -0));
var nzSmi = [1, 2, 3, 4, 5, 6];
var nzCarry2 = negZeroSweep(nzSmi, nzSrc, 6);
print(Object.is(nzCarry2, -0), Object.is(nzSmi[0], -0), Object.is(nzSmi[5], -0));

// 9. Bit-level NaN canonicalization across affine prefix, final TypedNumericLoop tail, vectorized typed store, and stepped OSR.
function copyShift(dst, src, n) {
  for (let i = 0; i < n; i++) {
    dst[i] = src[i + 1] * 1.0;
  }
}
function copyDirect(dst, src, n) {
  for (let i = 0; i < n; i++) {
    dst[i] = src[i];
  }
}
var nanSrcBuf = new ArrayBuffer(12 * 8);
var nanDstBuf = new ArrayBuffer(12 * 8);
var nanDirBuf = new ArrayBuffer(12 * 8);
var nanSrcDv = new DataView(nanSrcBuf);
var nanDstDv = new DataView(nanDstBuf);
var nanDirDv = new DataView(nanDirBuf);
for (var k = 0; k < 12; k++) {
  if (k % 3 === 0) {
    nanSrcDv.setUint32(k * 8, 1 + k, true);
    nanSrcDv.setUint32(k * 8 + 4, 0x7ff80000, true);
  } else if (k % 3 === 1) {
    nanSrcDv.setUint32(k * 8, 7 + k, true);
    nanSrcDv.setUint32(k * 8 + 4, 0x7ff00000, true);
  } else {
    nanSrcDv.setFloat64(k * 8, k === 2 ? -0 : k + 0.25, true);
  }
}
var nanSrc = new Float64Array(nanSrcBuf);
var nanDst = new Float64Array(nanDstBuf);
var nanDir = new Float64Array(nanDirBuf);
copyShift(nanDst, nanSrc, 10);
copyDirect(nanDir, nanSrc, 12);
var nanBits = [];
for (var k = 0; k < 10; k++) {
  nanBits.push(nanDstDv.getUint32(k * 8, true) + ":" + nanDstDv.getUint32(k * 8 + 4, true));
}
for (var k = 0; k < 12; k++) {
  nanBits.push(nanDirDv.getUint32(k * 8, true) + ":" + nanDirDv.getUint32(k * 8 + 4, true));
}
print(nanBits.join(","));

// 10. Negative cursor with positive offset, sealed array, own getter/non-writable index, try/catch, near-INT32_MAX bound.
var negDst = [0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5];
print(smooth3(negDst, pdA, 0, -2, 0), negDst[0]);
function shiftedRead(dst, src, i, n) {
  for (let k = 0; k < n; k++) {
    dst[k] = -src[i + 2];
    i++;
  }
  return i;
}
print(shiftedRead(negDst, pdA, -2, 8), negDst[0], negDst[7]);
var sealedArr = [1, 2, 3, 4, 5, 6];
Object.seal(sealedArr);
print(shift(pdA, sealedArr, 0, 0, 5, 1), sealedArr[0], sealedArr[4]);
var defArr = [1, 2, 3, 4, 5, 6, 7, 8];
var getHits = 0;
Object.defineProperty(defArr, 3, {
  configurable: true,
  get: function() { getHits++; return 100; }
});
print(shift(defArr, negDst, 0, 0, 6, 1), getHits, negDst[3]);
var nwArr = [1, 2, 3, 4, 5, 6];
Object.defineProperty(nwArr, 2, { value: 99, writable: false, configurable: true });
var caughtVal = -1;
try {
  shift(pdA, nwArr, 0, 0, 5, 1);
} catch (e) {
  caughtVal = nwArr[2];
}
print(nwArr[1], nwArr[2], caughtVal);
function nearMaxBound(a, n) {
  var s = 0;
  for (var k = 2147483645; k <= n; ++k) {
    s += a[k - 2147483645] | 0;
  }
  return s;
}
print(nearMaxBound(smi, 2147483647));

// 11. Genuinely frame_backed function (num_regs > 48) with affine multi-cursor loop.
function wideFrameAffine(dst, src, o, i, n) {
  var v0=1,v1=2,v2=3,v3=4,v4=5,v5=6,v6=7,v7=8,v8=9,v9=10;
  var v10=11,v11=12,v12=13,v13=14,v14=15,v15=16,v16=17,v17=18,v18=19,v19=20;
  var v20=21,v21=22,v22=23,v23=24,v24=25,v25=26,v26=27,v27=28,v28=29,v29=30;
  var v30=31,v31=32,v32=33,v33=34,v34=35,v35=36,v36=37,v37=38,v38=39,v39=40;
  var v40=41,v41=42,v42=43,v43=44,v44=45,v45=46,v46=47,v47=48,v48=49,v49=50;
  for (let k = 0; k < n; k++) {
    dst[o++] = src[i] + src[i + 1];
    i++;
  }
  return v0+v1+v2+v3+v4+v5+v6+v7+v8+v9+v10+v11+v12+v13+v14+v15+v16+v17+v18+v19
    +v20+v21+v22+v23+v24+v25+v26+v27+v28+v29+v30+v31+v32+v33+v34+v35+v36+v37+v38+v39
    +v40+v41+v42+v43+v44+v45+v46+v47+v48+v49 + dst[0] + dst[n - 1];
}
var wfDst = [0.5, 0.5];
for (var k = 2; k < 20; k++) wfDst.push(0.5);
print(wideFrameAffine(wfDst, pdA, 0, 1, 16));

// 12. Back-off path: repeated HoleyValues float-write misses, outer-loop promotion (LLP 0031.000),
// and repeated empty ranges must stay exact.
var holeyFloat = new Array(128);
for (var k = 0; k < 128; k++) holeyFloat[k] = k + 0.25;
var rhs128 = [0.5, 0.5];
for (var k = 2; k < 128; k++) rhs128.push(k * 0.125);
function nestedPromote(x, rhs, n) {
  var s = 1;
  for (var r = 0; r < 6; r++) {
    var i = 0;
    for (var k = 1; k <= 0; ++k) s += x[i++]; // empty range must not disable fast path
    i = 0;
    for (var k = 1; k <= n; ++k) {
      s = x[i] = (s + x[++i] + rhs[k]) * 0.5;
    }
  }
  return [s, x[0], x[n - 1]];
}
print(nestedPromote(holeyFloat, rhs128, 120));
print(relax(holeyFloat, pdA, 0, 0, 12, 1), holeyFloat[11]);

// 13. Plain transfers can carry arbitrary values. Arithmetic at one
// header must recover after both generic misses and typed-tail exits.
function transfer(dst, src, o, i, n) {
  for (let k = 0; k < n; k++) dst[o++] = src[i++];
}
var mixed = [{x: 7}, "text", 3, 5], moved = [0, 0, 0, 0];
transfer(moved, mixed, 0, 0, 4);
print(moved[0] === mixed[0], moved[1], moved[3]);
function retryShift(inputs, out, n) {
  for (var j = 0; j < inputs.length; ++j) {
    var a = inputs[j];
    for (var i = 0; i < n; ++i) out[i] = a[i + 1] - a[i];
    print(out[0], out[n - 1]);
  }
}
var u16 = new Uint16Array([3, 7, 9, 15]);
retryShift([mixed, u16, u16, nanSrc, pdA], nanDst, 3);

var cap = makeCaptured(6);
print(cap(pdA, pdB, 0, 0, 1));
"#);
    let report = ibex_aot::analyze_module_report(&ibc).unwrap();
    for name in [
        "relax",
        "smooth3",
        "diffShift",
        "copyShift",
        "shift",
        "swap",
        "adjust",
        "shiftedRead",
        "dotShifted",
        "copyScale",
        "nearMaxBound",
        "wideFrameAffine",
        "nestedPromote",
        "retryShift",
    ] {
        assert!(
            report.functions.iter().any(|f| f.name == name
                && f.counted_loops.iter().any(|lp| lp.kind == "affine_array")),
            "expected affine_array on {name}, report:\n{}",
            report.format_text()
        );
    }
    let c_src = ibex_aot::emit_c_module(&ibc).unwrap();
    assert!(!report.functions.iter().any(|f| f.name == "transfer"
        && f.counted_loops.iter().any(|lp| lp.kind == "affine_array")));
    let retry = report.functions.iter().find(|f| f.name == "retryShift").unwrap();
    let signature = format!("_fn_{}(VmState *vm, CallFrame *fp, uint64_t *out_ret) {{", retry.fn_id);
    let retry_c = c_src.split_once(&signature).unwrap().1.split("\n}").next().unwrap();
    assert!(retry_c.lines().collect::<Vec<_>>().windows(2).any(|pair| {
        pair[0].starts_with("L_pc_") && pair[1].starts_with("    _aff_miss_")
            && pair[1].ends_with(" = 0u;")
    }), "typed exits must land before the affine reset");
    assert!(
        c_src.lines().any(|l| l.contains("f64_to_u64(_d") && l.contains(" - (double)_i)")),
        "missing countdown bound lowering"
    );
    assert!(
        c_src.lines().any(|l| l.contains("uint32_t _count = (uint32_t)_d") && l.ends_with("+ 1u;")),
        "missing inclusive top-tested bound lowering"
    );
    assert!(
        c_src.lines().any(|l| l.contains("uint32_t _count = (uint32_t)_d") && l.ends_with("- 1u;")),
        "missing bottom-tested < bound lowering"
    );
    let wf = report.functions.iter().find(|f| f.name == "wideFrameAffine").unwrap();
    assert!(
        wf.num_regs > 48,
        "wideFrameAffine must be frame_backed (num_regs={})",
        wf.num_regs
    );
    // Verify diffShift and copyShift matched on the hot IncAndJLessN loop (same PC as typed_numeric),
    // not just the cold generic fallback.
    for name in ["diffShift", "copyShift"] {
        let fn_rep = report.functions.iter().find(|f| f.name == name).unwrap();
        let typed_pc = fn_rep
            .counted_loops
            .iter()
            .find(|lp| lp.kind == "typed_numeric")
            .unwrap()
            .pc;
        assert!(
            fn_rep
                .counted_loops
                .iter()
                .any(|lp| lp.pc == typed_pc && lp.kind == "affine_array"),
            "expected affine_array on {name} hot IncAndJLessN pc={typed_pc}: {:?}",
            fn_rep.counted_loops
        );
    }
    assert!(
        !report.functions.iter().any(|f| f.name == "capturedLoop"
            && f.counted_loops.iter().any(|lp| lp.kind == "affine_array")),
        "captured-cell bound must not match affine_array"
    );
    let (expected, fuel) = run_interpreted(&ibc);
    let dir = TempDir::new("affine");
    let bin = dir.path().join("loops").with_extension(EXE_EXTENSION);
    // The entry builds fixtures and prints results. Run it in the interpreter and
    // compile every nested function so UBSan covers all of the loop kernels.
    let mut compile_mask = vec![true; report.functions.len()];
    compile_mask[0] = false;
    ibex_aot::compile_aot_binary_with_emit(
        &ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(ensure_aot_rt_lib()),
            ubsan: true,
            ..Default::default()
        },
        &ibex_aot::EmitOptions {
            compile_mask: Some(compile_mask),
            ..Default::default()
        },
    )
    .unwrap();
    for step in [None, Some("1"), Some("7"), Some("64"), Some("89")] {
        let mut cmd = Command::new(&bin);
        if let Some(step) = step {
            cmd.args(["--step-fuel", step]);
        }
        let out = cmd.arg("--print-fuel").output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "step={step:?}: {err}");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected, "step={step:?}");
        let (spent, pauses) = parse_fuel_from_stderr(&err);
        assert_eq!(spent, fuel, "step={step:?}");
        if step.is_some() {
            assert!(pauses.unwrap() > 0, "expected OSR pauses for step={step:?}");
        }
    }
    let out = Command::new(&bin)
        .env("IBEX_GC_STRESS", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected);
}
