//! Adversarial integration tests for LLP 0024.001–0024.003:
//! - LLP 0024.001: Zero-FFI `OP_ITER_OPEN` / `OP_ITER_CLOSE` (Case A pass-through, Case B direct
//!   Array/Map/Set, full-chain `--no-lockdown` `setPrototypeOf(%IteratorPrototype%, middle)`
//!   invalidation, accessor/Proxy/own-shadow/subclass bailouts, lazy-init ordering, fuel parity).
//!
//! All AOT tests compile with UBSan (`-fsanitize=undefined -fsanitize-trap=undefined`) and run
//! under default, `--no-lockdown`, and `IBEX_GC_STRESS=1` modes.

use ibex_aot::{CompileAotOptions, EmitOptions, compile_aot_binary_with_emit};
use ibex_compile::{CompileOptions, compile_source};
use ibex_vm::{HostConsole, RunOutcome, Vm, VmConfig};
use std::env::consts::EXE_EXTENSION;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

fn ensure_aot_rt_lib() -> PathBuf {
    static RT_LIB: OnceLock<PathBuf> = OnceLock::new();
    RT_LIB
        .get_or_init(|| {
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
        let dir = std::env::temp_dir().join(format!(
            "ibex-aot-llp0024-{}-{tag}-{id}",
            std::process::id()
        ));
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

fn run_interpreted(ibc: &[u8], lockdown: bool, gc_stress: bool) -> (String, u64) {
    let logs = Arc::new(Mutex::new(Vec::<String>::new()));
    let logs_c = logs.clone();
    let mut cfg = VmConfig {
        lockdown,
        ..VmConfig::default()
    };
    cfg.host_env.console = Some(HostConsole::new(move |_lvl, msg| {
        logs_c.lock().unwrap().push(msg.to_owned());
    }));
    let mut vm = Vm::new(cfg).unwrap();
    if gc_stress {
        vm.heap.gc_stress = true;
        vm.state.gc_stress = 1;
    }
    vm.run_module(ibc.to_vec()).expect("interpreter run failed");
    (logs.lock().unwrap().join("\n"), vm.fuel_spent())
}

fn compile_aot_ubsan(ibc: &[u8], dir: &Path, name: &str) -> PathBuf {
    let rt_lib = ensure_aot_rt_lib();
    let out_bin = dir.join(name).with_extension(EXE_EXTENSION);
    let opts = CompileAotOptions {
        rt_lib_path: Some(rt_lib),
        ubsan: true,
        ..CompileAotOptions::default()
    };
    compile_aot_binary_with_emit(ibc, &out_bin, &opts, &EmitOptions::default())
        .expect("AOT UBSan build failed");
    out_bin
}

fn run_aot_bin(bin: &Path, gc_stress: bool, no_lockdown: bool) -> String {
    let mut cmd = Command::new(bin);
    if no_lockdown {
        cmd.arg("--no-lockdown");
    }
    if gc_stress {
        cmd.env("IBEX_GC_STRESS", "1");
    }
    let out = cmd.output().expect("failed to execute AOT binary");
    assert!(
        out.status.success(),
        "AOT binary {} failed ({}):\nstdout:\n{}\nstderr:\n{}",
        bin.display(),
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim_end().to_owned()
}

fn run_step_fuel(ibc: &[u8], step: u64) -> (String, u64) {
    let logs = Arc::new(Mutex::new(Vec::<String>::new()));
    let logs_c = logs.clone();
    let mut cfg = VmConfig {
        fuel_budget: step,
        ..VmConfig::default()
    };
    cfg.host_env.console = Some(HostConsole::new(move |_lvl, msg| {
        logs_c.lock().unwrap().push(msg.to_owned());
    }));
    let mut vm = Vm::new(cfg).unwrap();
    let mut res = vm.run_module_stepped(ibc.to_vec());
    while matches!(res, Ok(RunOutcome::OutOfFuel)) {
        res = vm.resume_with_fuel(step);
    }
    assert!(matches!(res, Ok(RunOutcome::Completed(_))), "stepped fuel failed: {res:?}");
    (logs.lock().unwrap().join("\n"), vm.fuel_spent())
}

#[test]
fn llp0024_001_zero_ffi_iter_open_and_close_adversarial() {
    // 1. Locked-down fast paths: lazy-init order (Map.keys first while Array/Set iter_protos are
    //    NULL, then direct Map/Set/Array, early break/throw, own shadow, subclass).
    let src_locked = r#"
"use strict";
const out = [];
const m = new Map([["a", 1], ["b", 2], ["c", 3]]);
let s = 0;
for (let rep = 0; rep < 20; rep++) {
  for (const k of m.keys()) {
    if (k === "b") break;
    s += k.length;
  }
}
out.push("mapkeys=" + s);

// Direct Map/Set/Array `for..of` + early throw inside try/catch + generator `for..of` array.
const set = new Set([10, 20, 30, 40]);
let sm = 0, ss = 0;
for (let rep = 0; rep < 10; rep++) {
  for (const [k, v] of m) {
    sm += v;
    if (k === "b") break;
  }
  for (const v of set) {
    ss += v;
    if (v === 20) break;
  }
}
out.push("direct=" + sm + ":" + ss);

function* genArr(xs) {
  let acc = 0;
  for (const x of xs) {
    acc += x;
    if (x === 2) break;
    yield acc;
  }
  return acc;
}
const g = genArr([1, 2, 3]);
out.push("gen=" + g.next().value + ":" + g.next().value);

// Abrupt throw during iteration (`flags == 1`).
let caught = 0;
for (let rep = 0; rep < 5; rep++) {
  try {
    for (const k of m.keys()) {
      if (k === "b") throw new Error("boom");
    }
  } catch (e) {
    caught++;
  }
}
out.push("caught=" + caught);

// Own `[Symbol.iterator]` shadowing (`props != 0`) and subclass (`proto != map_proto`).
const shadowed = [1, 2, 3];
shadowed[Symbol.iterator] = function* () { yield 99; };
let shSum = 0;
for (const x of shadowed) shSum += x;
class SubMap extends Map {
  [Symbol.iterator]() { return [[ "z", 77 ]][Symbol.iterator](); }
}
const sub = new SubMap([["a", 1]]);
let subSum = 0;
for (const [, v] of sub) subSum += v;
out.push("shadow=" + shSum + ":" + subSum);

console.log(out.join("|"));
"#;
    let ibc_locked = compile_js(src_locked);
    let (exp_locked, fuel_locked) = run_interpreted(&ibc_locked, true, false);
    assert_eq!(
        exp_locked,
        "mapkeys=20|direct=30:300|gen=1:3|caught=5|shadow=99:77"
    );
    let (exp_gc, _) = run_interpreted(&ibc_locked, true, true);
    assert_eq!(exp_gc, exp_locked);
    for step in [1u64, 7, 23] {
        let (out_s, fuel_s) = run_step_fuel(&ibc_locked, step);
        assert_eq!(out_s, exp_locked);
        assert_eq!(fuel_s, fuel_locked, "step-fuel {step} parity mismatch");
    }

    let tmp = TempDir::new("iter_open_close");
    let bin_locked = compile_aot_ubsan(&ibc_locked, tmp.path(), "iter_locked");
    assert_eq!(run_aot_bin(&bin_locked, false, false), exp_locked);
    assert_eq!(run_aot_bin(&bin_locked, true, false), exp_locked);

    // 2. Mutable (`--no-lockdown`) adversarial chain attacks (Astra/Fable/Grok Pass 1 catch):
    //    - `Object.setPrototypeOf(%IteratorPrototype%, { return() { ... } })`
    //    - Accessor `return` on `%IteratorPrototype%`
    //    - Mid-run monkey-patch of `Map.prototype[Symbol.iterator]` and `%MapIteratorPrototype%[Symbol.iterator]`
    let src_mut = r#"
"use strict";
const out = [];
const m = new Map([["a", 1], ["b", 2], ["c", 3]]);
// Warm up fast path first!
for (let i = 0; i < 10; i++) {
  for (const k of m.keys()) { if (k === "a") break; }
  for (const [k, v] of m) { if (v === 1) break; }
}

const mapIterProto = Object.getPrototypeOf(m.keys());
const iterProto = Object.getPrototypeOf(mapIterProto);

// Attack 1: insert custom prototype between %IteratorPrototype% and Object.prototype!
let midClose = 0;
const middle = Object.create(Object.prototype);
middle.return = function() { midClose++; return { value: undefined, done: true }; };
Object.setPrototypeOf(iterProto, middle);
for (let i = 0; i < 4; i++) {
  for (const k of m.keys()) { if (k === "a") break; }
}
out.push("midClose=" + midClose);

// Restore clean chain and verify re-arming + accessor `return` attack.
Object.setPrototypeOf(iterProto, Object.prototype);
for (let i = 0; i < 4; i++) {
  for (const k of m.keys()) { if (k === "a") break; }
}
let accClose = 0;
Object.defineProperty(iterProto, "return", {
  get() { accClose++; return () => ({ value: undefined, done: true }); },
  configurable: true,
});
for (const k of m.keys()) { if (k === "a") break; }
delete iterProto.return;
out.push("accClose=" + accClose);

// Attack 3: monkey-patch Map.prototype[Symbol.iterator] & %MapIteratorPrototype%[Symbol.iterator]
let customMapIter = 0;
Map.prototype[Symbol.iterator] = function() {
  customMapIter++;
  return [["x", 5]][Symbol.iterator]();
};
let got = 0;
for (const [, v] of m) got += v;
out.push("mapPatch=" + customMapIter + ":" + got);

let customSelf = 0;
mapIterProto[Symbol.iterator] = function() {
  customSelf++;
  return { next() { return { value: 42, done: true }; } };
};
for (const k of m.keys()) { void k; }
out.push("selfPatch=" + customSelf);

console.log(out.join("|"));
"#;
    let ibc_mut = compile_js(src_mut);
    let (exp_mut, _) = run_interpreted(&ibc_mut, false, false);
    assert_eq!(exp_mut, "midClose=4|accClose=1|mapPatch=1:5|selfPatch=1");
    let (exp_mut_gc, _) = run_interpreted(&ibc_mut, false, true);
    assert_eq!(exp_mut_gc, exp_mut);

    let bin_mut = compile_aot_ubsan(&ibc_mut, tmp.path(), "iter_mut");
    assert_eq!(run_aot_bin(&bin_mut, false, true), exp_mut);
    assert_eq!(run_aot_bin(&bin_mut, true, true), exp_mut);
}

#[test]
fn llp0024_002_short_latin1_concat_literal_pre_eval_and_escaping_forwarding() {
    // 1. Short Latin-1 concat (lengths 0..65, every branch of `copy_short_le16`, UTF-16,
    //    CELL_STRING_EXT tail-append, str+i32), literal pre-evaluation order, self-overwrite,
    //    escaping fresh-literal forwarding (`m-alloc-obj4`/`arr4` shape), and Astra's `valueOf` attack.
    let src = r#"
"use strict";
const out = [];

// Short Latin-1 concat across all copy_short_le16 sizes (1,2,3,4,5,7,8,9,15,16) + 64/65 boundary.
const lens = [0, 1, 2, 3, 4, 5, 7, 8, 9, 15, 16, 32, 33];
const strs = lens.map((n) => "abcdefghijklmnopqrstuvwxyz0123456789".slice(0, n));
let csum = 0;
for (let i = 0; i < strs.length; i++) {
  for (let j = 0; j < strs.length; j++) {
    const c = strs[i] + strs[j];
    if (c.length !== strs[i].length + strs[j].length) throw new Error("len");
    if (c.length > 0) csum += c.charCodeAt(0) + c.charCodeAt(c.length - 1);
  }
}
// UTF-16 + CELL_STRING_EXT tail-append loop + str + i32.
const u16 = "a" + "😀" + "b";
let ext = "";
for (let i = 0; i < 150; i++) ext += "xy";
out.push("cat=" + csum + ":" + u16.length + ":" + ext.length + ":" + ("v" + 42));

// Literal pre-evaluation: exact left-to-right side-effect & throw order, self-overwrite, self-assign.
const trace = [];
function step(k) { trace.push(k); return k; }
function boom() { trace.push("boom"); throw new Error("boom"); }
const oOrder = { a: step(1), b: 2, c: step(3), d: 4 };
const aOrder = [step(4), 1, step(5), 2];
try {
  void { a: step(6), b: boom(), c: step(7) };
} catch (_) {}
try {
  void [step(8), 1, boom(), step(9)];
} catch (_) {}
let x = 1;
const oMut = { a: x, b: (x = 2), c: 3 };
let y = { tag: 10 };
y = { a: y, b: 1 };
// Boxed f64 dynamic slots + non-number dynamic array element fallback.
const oF64 = { a: 1.5, b: Math.PI, c: 2.25, d: 3.75 };
const aMixed = ["str", 1, 2, 3];
out.push(
  "ord=" + trace.join(",") +
  ":" + oOrder.a + oOrder.c + aOrder[0] + aOrder[2] +
  ":" + oMut.a + "," + oMut.b +
  ":" + y.a.tag +
  ":" + (oF64.a + oF64.c) +
  ":" + aMixed[0] + aMixed[3]
);

// Escaping fresh-literal forwarding (`m-alloc-obj4` / `m-alloc-arr4` shape).
let lastO = null, lastA = null, sO = 0, sA = 0;
for (let i = 0; i < 500; i++) {
  const o = { a: i & 1, b: 1, c: 2, d: 3 };
  if (o !== lastO) sO += o.a + o.d - 3;
  lastO = o;
  const a = [i & 1, 1, 2, 3];
  if (a !== lastA) sA += a[0] + a[3] - 3;
  lastA = a;
}
out.push("alloc=" + sO + ":" + sA + ":" + lastO.a + ":" + lastA[0]);

// Astra Pass 2 counterexample: `StoreCell` escape + `BitAndI8N` invoking `valueOf` mutating `last.a`!
function attackValueOf() {
  let last;
  const evil = { valueOf() { last.a = 99; return 0; } };
  const o = { a: 1, b: 2 };
  last = o;
  const before = o.a;
  evil & 1;
  return before + ":" + o.a;
}
function attackCallMutate() {
  let last;
  function mut() { last.a = 88; }
  const o = { a: 1, b: 2 };
  last = o;
  mut();
  return o.a;
}
function attackOwnMut() {
  const o = { a: 1, b: 2 };
  o.a = 77;
  return o.a;
}
out.push("attacks=" + attackValueOf() + "|" + attackCallMutate() + "|" + attackOwnMut());

console.log(out.join("|"));
"#;
    let ibc = compile_js(src);
    let (exp, fuel_interp) = run_interpreted(&ibc, true, false);
    assert!(
        exp.contains("ord=1,3,4,5,6,boom,8,boom:1345:1,2:10:3.75:str3")
            && exp.contains("alloc=250:250:1:1")
            && exp.contains("attacks=1:99|88|77"),
        "unexpected output: {exp}"
    );
    let (exp_gc, _) = run_interpreted(&ibc, true, true);
    assert_eq!(exp_gc, exp);
    for step in [7u64, 23] {
        let (out_s, fuel_s) = run_step_fuel(&ibc, step);
        assert_eq!(out_s, exp);
        assert_eq!(fuel_s, fuel_interp, "step-fuel {step} parity mismatch");
    }

    let tmp = TempDir::new("concat_lit");
    let bin = compile_aot_ubsan(&ibc, tmp.path(), "concat_lit");
    assert_eq!(run_aot_bin(&bin, false, false), exp);
    assert_eq!(run_aot_bin(&bin, true, false), exp);

    // Verify `--no-lockdown` absent-property getter on Object.prototype is NOT bypassed!
    let src_getter = r#"
"use strict";
Object.defineProperty(Object.prototype, "missingProp", { get() { return 77; }, configurable: true });
function f() { const o = { a: 1 }; return o.a + o.missingProp; }
console.log(f());
"#;
    let ibc_g = compile_js(src_getter);
    let (exp_g, _) = run_interpreted(&ibc_g, false, false);
    assert_eq!(exp_g, "78");
    let bin_g = compile_aot_ubsan(&ibc_g, tmp.path(), "getter_absent");
    assert_eq!(run_aot_bin(&bin_g, false, true), "78");
}

#[test]
fn llp0024_003_shared_aot_helpers_and_frame_backed_inline_hot_paths() {
    // Frame-backed function (> 48 registers, <= 2048 B with loop) exercising:
    // - inline GetByVal on dense double & SV arrays,
    // - inline leaf calls (`Math.abs`),
    // - GlobalLicm reading global `G_MUL` AND sound invalidation when a callee mutates `G_MUL`!
    let mut vars = String::new();
    let mut sum_vars = String::new();
    for i in 0..56 {
        vars.push_str(&format!("let v{i} = {i};\n"));
        if i > 0 {
            sum_vars.push_str(" + ");
        }
        sum_vars.push_str(&format!("v{i}"));
    }
    let src = format!(
        r#"
"use strict";
globalThis.G_MUL = 3;
function bumpGlobal(k) {{
  if (k === 10) globalThis.G_MUL = 5;
  return k;
}}
function hotWide(arr, svArr) {{
  {vars}
  let acc = 0;
  for (let i = 0; i < arr.length; i++) {{
    acc += Math.abs(arr[i]) * globalThis.G_MUL + svArr[i].v;
    v0 = (v0 + 1) | 0;
    v55 = (v55 + 2) | 0;
  }}
  let acc2 = 0;
  for (let i = 0; i < arr.length; i++) {{
    bumpGlobal(i);
    acc2 += arr[i] * globalThis.G_MUL;
  }}
  return acc + acc2 + ({sum_vars});
}}
const arr = [];
const svArr = [];
for (let i = 0; i < 25; i++) {{
  arr.push(i - 5);
  svArr.push({{ v: i & 3 }});
}}
console.log(hotWide(arr, svArr) + ":" + globalThis.G_MUL);
"#
    );
    let ibc = compile_js(&src);
    let (exp, fuel_interp) = run_interpreted(&ibc, true, false);
    let (exp_gc, _) = run_interpreted(&ibc, true, true);
    assert_eq!(exp_gc, exp);
    for step in [7u64, 23] {
        let (out_s, fuel_s) = run_step_fuel(&ibc, step);
        assert_eq!(out_s, exp);
        assert_eq!(fuel_s, fuel_interp, "step-fuel {step} parity mismatch");
    }

    // Verify generated C references shared `ibex_aot_compact_*` / `ibex_aot_ool_*` externs and
    // does NOT emit static helper bodies or dead `ool_clear_dead*` functions!
    let c_src = ibex_aot::emit_c_module_with_options(&ibc, &EmitOptions::default())
        .expect("emit_c_module_with_options failed");
    assert!(c_src.contains("ibex_aot_ool_truthy"));
    assert!(c_src.contains("ibex_aot_compact_get_by_val"));
    assert!(!c_src.contains("ool_clear_dead64"));
    assert!(
        !c_src.contains("static __attribute__((noinline, unused)) int ibex_aot_compact_get_by_val"),
        "compact_get_by_val must live in libibex_aot_rt.a, not static in the module TU"
    );

    let tmp = TempDir::new("shared_helpers");
    let bin = compile_aot_ubsan(&ibc, tmp.path(), "hot_wide");
    assert_eq!(run_aot_bin(&bin, false, false), exp);
    assert_eq!(run_aot_bin(&bin, true, false), exp);

    // Verify `plan_ta_opt` skips provably-non-TypedArray local array literals (`CELL_ARRAY`)
    // so hot loops keep the inline dense-array `GetByVal` path instead of OOL fallback.
    let arr_loop_ibc = compile_js(
        r#"
function f() {
  const p = ["alpha", "beta", "gamma", "delta"];
  let n = 0;
  for (let i = 0; i < 64; i++) n += p[i & 3].length;
  return n;
}
console.log(f());
"#,
    );
    let arr_c = ibex_aot::emit_c_module_with_options(&arr_loop_ibc, &EmitOptions::default())
        .expect("emit_c_module_with_options");
    assert!(
        !arr_c.contains("_ta_hoist_resolve(vm, cage,"),
        "plain local array literal should not trigger TypedArray hoisting"
    );
}

#[test]
fn aot_store_slot_boxed_double_edges_oldgen_gc_and_oom() {
    // Exercises inline nursery BoxedDouble allocation + FLAG_REMEMBERED barrier elision in
    // `aot_store_slot` across `-0.0`, NaN canonicalization (including Float64Array/DataView
    // payloaded NaNs), SMI boundaries, old-gen repeat writes across minor & major GCs,
    // nursery exhaustion fallback, AOT + interpreter stepped fuel, GC-stress fallback parity,
    // UBSan, tight-heap OOM, and narrow-function per-site machine code size.
    let src = r#"
"use strict";
function noop() {}
function setSlot(o, v, callNoop) {
  if (callNoop) noop();
  o.v = v;
  o.w = v;
}
function getBits(x) {
  const f = new Float64Array(1);
  const u = new Uint32Array(f.buffer);
  f[0] = x;
  return u[1].toString(16) + ":" + u[0].toString(16);
}
const ab = new ArrayBuffer(8);
const dv = new DataView(ab);
const u32 = new Uint32Array(ab);
const f64 = new Float64Array(ab);
function fromBits(hi, lo) {
  u32[0] = lo; u32[1] = hi;
  return f64[0];
}
const o = { v: 0, w: 0 };
for (let i = 0; i < 4; i++) setSlot(o, i, false);

const samples = [
  -0.0, 0.0, NaN, -NaN, 0 / 0,
  fromBits(0x7ff80000, 0x00000001),
  fromBits(0xfff80000, 0x00000000),
  fromBits(0x7ffb8000, 0x00000007),
  (dv.setUint32(0, 0xfff80001, false), dv.setUint32(4, 0x12345678, false), dv.getFloat64(0, false)),
  Infinity, -Infinity,
  268435455, 268435456, -268435456, -268435457,
  0.5, -3.141592653589793, 5e-324,
];
const checks = [];
for (let i = 0; i < samples.length; i++) {
  setSlot(o, samples[i], false);
  const r = o.v;
  checks.push(Object.is(r, -0) ? "-0" : Number.isNaN(r) ? "NaN:" + getBits(r) : String(r));
}

// Promote containers to old-gen, repeatedly mutate with nursery BoxedDoubles across multiple
// minor & compacting major GC cycles (FLAG_REMEMBERED set, skipped, then cleared & re-marked).
const oldObjs = [];
for (let i = 0; i < 128; i++) oldObjs.push({ v: 1, w: 2 });
let oldGarbage = [];
for (let round = 0; round < 8; round++) {
  const keep = new Array(256);
  for (let k = 0; k < 256; k++) keep[k] = new Array(320).fill(round + k + 0.5);
  oldGarbage.push(keep);
  if (oldGarbage.length > 2) oldGarbage.shift();
  for (let i = 0; i < 6000; i++) { const t = { a: i + 0.25, b: i + 0.75 }; if (t.a < 0) checks.push("x"); }
  for (let i = 0; i < oldObjs.length; i++) {
    setSlot(oldObjs[i], i === 0 ? -0.0 : i === 1 ? NaN : round + i + 0.125, false);
    setSlot(oldObjs[i], i === 0 ? -0.0 : i === 1 ? NaN : round + i + 0.375, false);
  }
  for (let i = 0; i < 6000; i++) { const t = { a: i + 0.5, b: i + 1.5 }; if (t.a < 0) checks.push("y"); }
  let oldSum = 0;
  for (let i = 2; i < oldObjs.length; i++) oldSum += oldObjs[i].v + oldObjs[i].w;
  checks.push(String(Object.is(oldObjs[0].v, -0)), String(Number.isNaN(oldObjs[1].v)), oldSum.toFixed(2));
}

// Fill nursery multiple times via `aot_store_slot` BoxedDouble fallback (320k * 16B > 4 MiB).
const box = { v: 0.0, w: 0.0 };
let acc = 0.0;
for (let i = 0; i < 160000; i++) {
  setSlot(box, i + 0.25, false);
  if ((i & 4095) === 0) acc += box.v;
}
checks.push(acc.toFixed(2));
console.log(checks.join("|"));
"#;
    let ibc = compile_js(src);
    let (exp, fuel_interp) = run_interpreted(&ibc, true, false);
    let (exp_gc, _) = run_interpreted(&ibc, true, true);
    assert_eq!(exp_gc, exp);
    let (out_s, fuel_s) = run_step_fuel(&ibc, 97);
    assert_eq!(out_s, exp);
    assert_eq!(fuel_s, fuel_interp);

    let c_src = ibex_aot::emit_c_module_with_options(&ibc, &EmitOptions::default())
        .expect("emit_c_module_with_options failed");
    let view = ibex_bc::verify_module_header(&ibc).expect("valid ibc");
    let set_slot_fid = (0..view.header.num_functions)
        .find(|&id| {
            view.function_meta(id)
                .and_then(|m| view.string_entry(m.name_str))
                .is_some_and(|se| !se.is_two_byte && se.raw == b"setSlot")
        })
        .expect("find setSlot fn_id");
    let fn_marker = format!("ibex_aot_fn_{set_slot_fid}(VmState *vm, CallFrame *fp, uint64_t *out_ret) {{");
    let fn_start = c_src.find(&fn_marker).expect("find setSlot C body");
    let fn_body = &c_src[fn_start..c_src[fn_start + fn_marker.len()..].find("\nIBEX_AOT_FN_LINK ").map(|d| fn_start + fn_marker.len() + d).unwrap_or(c_src.len())];
    assert!(fn_body.contains("_hit = aot_store_slot(vm, cage, _off"), "expected setSlot to emit inline aot_store_slot");
    assert!(!c_src.contains(&format!("_fast_leaf_{set_slot_fid}(")), "expected setSlot not to bypass aot_store_slot via fast_leaf");

    let tmp = TempDir::new("boxed_double_store");
    let rt_lib = ensure_aot_rt_lib();
    let parse_u64 = |stderr: &str, key: &str| -> u64 {
        stderr
            .split_whitespace()
            .find_map(|tok| tok.strip_prefix(key)?.parse().ok())
            .unwrap_or(0)
    };
    for (tag, ubsan) in [("ubsan", true), ("opt", false)] {
        let bin = tmp.path().join(format!("bin_{tag}")).with_extension(EXE_EXTENSION);
        compile_aot_binary_with_emit(
            &ibc,
            &bin,
            &CompileAotOptions {
                rt_lib_path: Some(rt_lib.clone()),
                ubsan,
                ..CompileAotOptions::default()
            },
            &EmitOptions::default(),
        )
        .expect("AOT build failed");
        assert_eq!(run_aot_bin(&bin, false, false), exp, "{tag} normal mismatch");
        assert_eq!(run_aot_bin(&bin, true, false), exp, "{tag} gc_stress mismatch");

        // Verify AOT stepped-fuel OSR parity, exact fuel count, and positive pause count.
        let stepped = Command::new(&bin)
            .args(["--step-fuel", "4096", "--print-fuel"])
            .output()
            .expect("run stepped-fuel AOT binary");
        assert!(
            stepped.status.success(),
            "{tag} stepped-fuel failed: {}",
            String::from_utf8_lossy(&stepped.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&stepped.stdout).trim(), exp, "{tag} stepped-fuel output mismatch");
        let step_err = String::from_utf8_lossy(&stepped.stderr);
        assert!(parse_u64(&step_err, "pauses=") > 0, "{tag}: expected positive pause count: {step_err}");
        assert_eq!(parse_u64(&step_err, "fuel_spent="), fuel_interp, "{tag}: stepped-fuel count mismatch: {step_err}");

        let tight = Command::new(&bin)
            .args(["--max-heap-mb", "4", "--stats"])
            .output()
            .expect("run tight-heap binary");
        assert!(
            tight.status.success(),
            "{tag} tight-heap failed: {}",
            String::from_utf8_lossy(&tight.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&tight.stdout).trim(), exp, "{tag} tight-heap mismatch");
        let stderr = String::from_utf8_lossy(&tight.stderr);
        assert!(parse_u64(&stderr, "minor_gcs=") >= 2, "{tag}: expected >=2 minor GCs: {stderr}");
        assert!(parse_u64(&stderr, "major_gcs=") > 0, "{tag}: expected major GCs: {stderr}");
    }

    // Narrow-function per-site .text size check exercising inline `aot_store_slot` (not outlined helpers).
    let narrow_text = |sites: usize| -> u64 {
        let stores = "o.v = s + 0.5;\n".repeat(sites);
        let nibc = compile_js(&format!(
            "\"use strict\"; function noop() {{}} globalThis.f = function (o, s, n) {{ if (n) noop(); for (let i = 0; i < n; i++) {{ {stores} }} return o.v; }};"
        ));
        let nc = ibex_aot::emit_c_module_with_options(&nibc, &EmitOptions::default()).expect("emit narrow C");
        assert!(nc.matches("_hit = aot_store_slot(vm, cage, _off").count() >= sites);
        let opts = CompileAotOptions { no_cache: true, ..CompileAotOptions::default() };
        ibex_aot::measure_aot_object_text(&nibc, &opts, &EmitOptions::default())
            .expect("measure narrow .text")
            .total_text_bytes
    };
    let per_store = (narrow_text(20) - narrow_text(4)) / 16;
    assert!(per_store < 1200, "{per_store} bytes of machine code per inline PutById store site");

    // Clean OOM check under tight 4 MiB heap cap while retaining boxed doubles stored via `aot_store_slot`.
    let oom_src = r#"
"use strict";
function noop() {}
function setSlot(o, v, callNoop) { if (callNoop) noop(); o.v = v; o.w = v; }
const keep = [];
for (let i = 0; i < 500000; i++) {
  const o = { v: 0, w: 0 };
  setSlot(o, i + 0.375, false);
  keep.push(o);
}
console.log(keep.length);
"#;
    let oom_bin = compile_aot_ubsan(&compile_js(oom_src), tmp.path(), "boxed_double_oom");
    let oom_out = Command::new(&oom_bin)
        .args(["--max-heap-mb", "4"])
        .output()
        .expect("run OOM AOT bin");
    assert!(!oom_out.status.success(), "expected OOM failure under 4 MiB cap");
    assert_eq!(oom_out.status.code(), Some(1), "expected clean exit code 1 (no signal/abort): {oom_out:?}");
    let stderr = String::from_utf8_lossy(&oom_out.stderr);
    assert!(
        stderr.to_ascii_lowercase().contains("oom")
            || stderr.to_ascii_lowercase().contains("heap")
            || stderr.to_ascii_lowercase().contains("memory"),
        "expected OOM diagnostic on stderr, got: {stderr}"
    );
}
