#![allow(dead_code, unused_imports)]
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
fn fast_leaf_first_field_use_codegen_specializes_straight_line_only() {
    let emit_named = |src: &str, name: &str| -> String {
        let ibc = compile_js(src);
        let view = ibex_bc::verify_module_header(&ibc).expect("verify");
        for id in 0..view.header.num_functions {
            let meta = view.function_meta(id).unwrap();
            if view
                .string_entry(meta.name_str)
                .is_some_and(|se| !se.is_two_byte && se.raw == name.as_bytes())
            {
                let fa = ibex_aot::analyze::analyze_function(&view, id).expect("analyze");
                assert!(fa.is_fast_leaf, "{name} should be a fast_leaf candidate");
                let mut out = String::new();
                ibex_aot::fast_leaf::emit_fast_leaf_helper(&mut out, &view, &fa, "t");
                return out;
            }
        }
        panic!("function {name} not found");
    };

    let num_c = emit_named("function numLeaf(o) { return o.x + o.y; }", "numLeaf");
    assert!(num_c.contains("OFF_BD_VALUE"), "expected numeric unpack: {num_c}");
    assert!(num_c.contains("aot_fl_pic_probe_sv("), "numeric leaf should use shared probe: {num_c}");
    assert!(!num_c.contains("unpack_sv("), "numeric leaf should skip generic unpack: {num_c}");

    let obj_c = emit_named("function nestedLeaf(o) { return o.inner.x + 1; }", "nestedLeaf");
    assert!(obj_c.contains("STAG_OBJECT"), "expected object unpack for o.inner: {obj_c}");
    assert!(obj_c.contains("OFF_BD_VALUE"), "expected numeric unpack for .x: {obj_c}");

    let cmp_c = emit_named("function cmpLeaf(a, b) { if (a.x < b.x) return -1; return 1; }", "cmpLeaf");
    assert!(cmp_c.contains("OFF_BD_VALUE"), "expected numeric unpack for JLess: {cmp_c}");

    let br_c = emit_named(
        "function branchLeaf(o, flag) { const v = o.x; if (flag) return v + 1; return v; }",
        "branchLeaf",
    );
    assert!(br_c.contains("unpack_sv("), "branch before use must keep generic unpack: {br_c}");
    assert!(!br_c.contains("OFF_BD_VALUE"), "must not specialize across branch: {br_c}");

    let ov_c = emit_named(
        "function overwriteLeaf(o) { let v = o.x; v = 5; return v + 1; }",
        "overwriteLeaf",
    );
    assert!(ov_c.contains("unpack_sv("), "overwrite before use must keep generic unpack: {ov_c}");
    assert!(!ov_c.contains("OFF_BD_VALUE"), "must not specialize across overwrite: {ov_c}");

    let put_val_c = emit_named("function copyField(dst, src) { dst.x = src.v; }", "copyField");
    assert!(put_val_c.contains("unpack_sv("), "PutById value must keep generic unpack: {put_val_c}");
    assert!(
        put_val_c.contains("_pic->entries[1].shape_id")
            && put_val_c.contains("_pic->entries[2].shape_id")
            && put_val_c.contains("_pic->entries[3].shape_id"),
        "generic load must keep entries[1..3] own-inline probes on the hot path: {put_val_c}"
    );
    assert!(
        !put_val_c.contains("aot_fl_pic_probe_sv(") && !put_val_c.contains("aot_fl_pic_slow_sv("),
        "generic load must not route through specialized or outlined helpers: {put_val_c}"
    );
    assert!(!put_val_c.contains("STAG_OBJECT"), "PutById value must not assume object: {put_val_c}");

    let by_val_c = emit_named("function idxField(o) { return o.arr[o.i]; }", "idxField");
    assert!(by_val_c.contains("STAG_OBJECT"), "GetByVal receiver must specialize object: {by_val_c}");
    assert!(by_val_c.contains("OFF_BD_VALUE"), "GetByVal key must specialize numeric: {by_val_c}");

    // Verify fast_ctor codegen via emit_c_module (avoids coupling to internal ctor-candidate signatures).
    let ctor_ibc = compile_js("class Shift { constructor(p) { this.x = p.x + 1; } } new Shift({ x: 1 });");
    let ctor_c = ibex_aot::emit_c_module(&ctor_ibc).expect("emit");
    let ctor_body: String = ctor_c
        .match_indices("_fast_ctor_")
        .map(|(i, _)| &ctor_c[i..(i + 2000).min(ctor_c.len())])
        .collect();
    assert!(ctor_body.contains("OFF_BD_VALUE"), "fast_ctor should specialize numeric load: {ctor_body}");
}

#[test]
fn aot_fast_leaf_first_field_use_parity_fallbacks_and_ubsan() {
    // Exercises first-use specialized field unpack in fast_leaf: SMI + BoxedDouble (-0.0, NaN,
    // fractions), nested object chains, true overflow slots (`PIC_OWN_OVERFLOW`) and differing
    // inline capacities, prototype slots + `proto_epoch` invalidation via intermediate shadowing,
    // dedicated warmed getter & absent PICs, >4-shape megamorphic fallback, non-numeric values,
    // branches, and register overwrites.
    let src = r#"
        "use strict";
        const _hold = [];
        function opaque(x) { _hold.push(x); return _hold[_hold.length - 1]; }
        const sumNum = opaque(function (o) { return o.x + o.y; });
        const sumOverflow = opaque(function (o) { return o.x + o.y; });
        const readProto = opaque(function (o) { return o.x + o.y; });
        const readGetterOwn = opaque(function (o) { return o.x + o.y; });
        const readGetterProto = opaque(function (o) { return o.x + o.y; });
        const readAbsent = opaque(function (o) { return o.missing + 1; });
        const nestedVal = opaque(function (o) { return o.inner.val * 2.5 + o.arr[o.idx]; });
        const branchVal = opaque(function (o, useNum) { const v = o.x; if (useNum) return v + 1; return v; });
        const overwriteVal = opaque(function (o) { let v = o.x; v = 4; return v * 3; });
        const cmpVal = opaque(function (a, b) { if (a.x < b.x) return -1; return 1; });
        const writeChild = opaque(function (o, v) { o.inner.val = v; return 1; });
        const readGen = opaque(function (o) { return o.x; });
        const readGenOvf = opaque(function (o) { return o.x; });
        const readGenGetter = opaque(function (o) { return o.x; });
        const readGenProto = opaque(function (o) { return o.y; });
        const readGenAbsent = opaque(function (o) { return o.missing; });
        class Shift {
            constructor(p) {
                this.tag = 1;
                this.x = p.x + 1;
            }
        }

        // 2-level prototype chain so shadowing on `midProto` bumps `proto_epoch` while keeping `pObj`'s shape.
        const grandProto = { y: 10.5 };
        const midProto = Object.create(grandProto);
        const pObj = Object.create(midProto);
        pObj.x = 2.25;

        // Build `ovf` incrementally from `{}` so `x` and `y` live in true overflow storage (`PIC_OWN_OVERFLOW`).
        const ovf = {};
        ovf.p0 = 0; ovf.p1 = 1; ovf.p2 = 2; ovf.p3 = 3; ovf.p4 = 4; ovf.p5 = 5;
        ovf.p6 = 6; ovf.p7 = 7; ovf.p8 = 8; ovf.p9 = 9; ovf.p10 = 10; ovf.p11 = 11;
        ovf.p12 = 12; ovf.p13 = 13; ovf.x = 1.5; ovf.y = 2.5;
        // Same-property literal allocates inline slots (different inline_cap than `ovf`).
        const wideInline = { p0:0, p1:1, p2:2, p3:3, p4:4, p5:5, p6:6, p7:7, p8:8, p9:9, p10:10, p11:11, p12:12, p13:13, x: 3.5, y: 4.5 };

        const shapes = [
            { x: -0.0, y: -0.0 },
            { a: 1, x: NaN, y: 1 },
            { a: 1, b: 2, x: -7, y: 3 },
            { a: 1, b: 2, c: 3, x: 0.25, y: 0.75 },
            { a: 1, b: 2, c: 3, d: 4, x: 9, y: 10 },
            { a: 1, b: 2, c: 3, d: 4, e: 5, x: 11, y: 12 },
        ];

        const out = [];
        // Warm up + hit polymorphic, -0.0 preservation, NaN canonicalization, and >4-shape megamorphic fallback.
        for (let r = 0; r < 4; r++) {
            for (let i = 0; i < shapes.length; i++) {
                const v = sumNum(shapes[i]);
                if (r === 3) out.push(Object.is(v, -0.0) ? "-0" : String(v));
            }
        }
        // True overflow + inline capacity parity.
        for (let r = 0; r < 4; r++) {
            const v1 = sumOverflow(ovf);
            const v2 = sumOverflow(wideInline);
            if (r === 3) out.push(String(v1), String(v2));
        }
        // Warm PIC_PROTO_INLINE, then shadow on `midProto` to bump `proto_epoch`.
        for (let r = 0; r < 4; r++) readProto(pObj);
        out.push(String(readProto(pObj)));
        midProto.y = 20.5;
        out.push(String(readProto(pObj)));

        // Dedicated warmed own & prototype getter PICs must bail and execute side effects once per call.
        let gHits = 0;
        const gOwn = { y: 5 };
        Object.defineProperty(gOwn, "x", { get() { gHits++; return 3.5; } });
        const gProto = {};
        Object.defineProperty(gProto, "x", { get() { gHits += 10; return 4.5; } });
        const gChild = Object.create(gProto);
        gChild.y = 6;
        let gSum = 0;
        for (let r = 0; r < 4; r++) gSum += readGetterOwn(gOwn) + readGetterProto(gChild);
        out.push(String(gSum), String(gHits));

        // Dedicated warmed PIC_ABSENT + non-numeric fallback.
        const empty = { z: 1 };
        for (let r = 0; r < 4; r++) readAbsent(empty);
        out.push(String(readAbsent(empty)));
        out.push(String(sumNum({ x: "hi", y: "!" })));

        // Nested object chain (warmed repeatedly before bailout), warmed writeChild PutById receiver,
        // and non-object bailout.
        const box = { inner: { val: 3.5 }, arr: [4.25, 8.75], idx: 1 };
        for (let r = 0; r < 4; r++) {
            writeChild(box, 3.5 + r);
            nestedVal(box);
        }
        out.push(String(nestedVal(box)));
        try { nestedVal({ inner: null, arr: [1], idx: 0 }); out.push("no-throw"); } catch (e) { out.push("threw"); }

        // Branch, overwrite, and JLess compare.
        out.push(String(branchVal({ x: "keep" }, false)), String(branchVal({ x: 9.5 }, true)));
        out.push(String(overwriteVal({ x: "ignored" })));
        out.push(String(cmpVal({ x: 1.5 }, { x: 2.5 })), String(cmpVal({ x: "b" }, { x: "a" })));

        // Generic (unpack_sv) fast_leaf loads exercising the 4-entry inline PIC and fallback
        // loop for polymorphic shapes, true overflow, prototype + epoch invalidation, absent,
        // and getter.
        for (let r = 0; r < 4; r++) {
            for (let i = 0; i < 4; i++) readGen(shapes[i]);
            readGenOvf(ovf);
            readGenOvf(wideInline);
            readGenGetter(gOwn);
            readGenProto(pObj);
            readGenAbsent(empty);
        }
        out.push(String(readGen(shapes[2])), String(readGenOvf(ovf)), String(readGenOvf(wideInline)));
        out.push(String(readGenProto(pObj)), String(readGenAbsent(empty)));
        const gProto2 = { y: "old" };
        const gMid2 = Object.create(gProto2);
        const gObj2 = Object.create(gMid2);
        for (let r = 0; r < 4; r++) readGenProto(gObj2);
        out.push(String(readGenProto(gObj2)));
        gMid2.y = "new";
        out.push(String(readGenProto(gObj2)));
        out.push(String(readGenGetter(gOwn)), String(gHits));

        // fast_ctor fresh-field write followed by specialized numeric load, then bailout to framed
        // constructor on non-numeric string and side-effecting getter (must roll back nursery cleanly).
        let sLast = null;
        for (let r = 0; r < 4; r++) sLast = new Shift({ x: r + 1.5 });
        const sStr = new Shift({ x: "s" });
        const sGet = new Shift(gOwn);
        out.push(String(sLast.tag), String(sLast.x), String(sStr.tag), String(sStr.x), String(sGet.x), String(gHits));
        console.log(out.join("|"));
    "#;

    let ibc = compile_js(src);
    let c_src = ibex_aot::emit_c_module(&ibc).unwrap();
    let leaf_code: String = c_src
        .match_indices("_fast_leaf_")
        .map(|(i, _)| &c_src[i..(i + 2500).min(c_src.len())])
        .collect();
    assert!(
        leaf_code.contains("OFF_BD_VALUE") && leaf_code.contains("(_sv & STAG_MASK) != STAG_OBJECT"),
        "expected specialized numeric and object unpack inside emitted fast_leaf helpers"
    );

    let (interp_out, interp_fuel) = run_interpreted(&ibc);
    assert!(interp_out.starts_with("-0|NaN|"), "unexpected interp_out: {interp_out}");
    let dir = TempDir::new("fast_leaf_first_use");
    let bin = compile_resume_binary(&ibc, &dir);

    for (gc_stress, step) in [(false, None), (true, None), (false, Some(37u64))] {
        let mut cmd = Command::new(&bin);
        if let Some(s) = step {
            cmd.args(["--step-fuel", &s.to_string()]);
        }
        cmd.arg("--print-fuel");
        if gc_stress {
            cmd.env("IBEX_GC_STRESS", "1");
        }
        let out = cmd.output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "gc_stress={gc_stress} step={step:?}: {err}");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), interp_out);
        if !gc_stress {
            let (spent, pauses) = parse_fuel_from_stderr(&err);
            assert_eq!(spent, interp_fuel, "fuel parity step={step:?}");
            if step.is_some() {
                assert!(pauses.unwrap_or(0) > 0, "stepped-fuel run should exercise at least one pause");
            }
        }
    }
}
