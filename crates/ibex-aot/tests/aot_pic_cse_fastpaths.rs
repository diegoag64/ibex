//! Targeted AOT + VM regression tests for 2-way inline PIC (`PIC_OWN_OVERFLOW`/`PIC_ABSENT`),
//! unified `GetById`+`PutById` Shape CSE + invalidation, `ta_opt` non-TypedArray & string-keyed
//! `GetByVal` fallback, `NewRestArray` nursery fast path, inline `Object.is`/`Array.isArray`,
//! register-ABI `compact_call_reg`, 2-phase `GetUpval` devirtualization, and sharded AOT builds.

use ibex_aot::{
    CompileAotOptions, EmitOptions, IcFeedbackKind, PgoFeedback, compile_aot_binary_with_emit,
    emit_c_module_with_options,
};
use std::collections::{BTreeMap, BTreeSet};
use ibex_compile::{CompileOptions, compile_source};
use ibex_vm::{RunOutcome, Vm, VmConfig};
use std::env::consts::EXE_EXTENSION;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

#[path = "aot_pic_cse_fastpaths/proto_data.rs"]
mod proto_data;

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
            "ibex-aot-pic-cse-{}-{tag}-{id}",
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

fn run_interpreted(ibc: &[u8], gc_stress: bool) -> (String, u64) {
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    if gc_stress {
        vm.heap.gc_stress = true;
        vm.state.gc_stress = 1;
    }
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

fn run_step_fuel_interp(ibc: &[u8], slice: u64) -> (String, u64) {
    let cfg = VmConfig {
        fuel_budget: slice,
        ..VmConfig::default()
    };
    let mut vm = Vm::new(cfg).unwrap();
    let buf = Arc::new(Mutex::new(String::new()));
    let buf2 = buf.clone();
    vm.print_sink = Some(Box::new(move |s| {
        let mut g = buf2.lock().unwrap();
        g.push_str(s);
        g.push('\n');
    }));
    vm.load_module(ibc.to_vec()).unwrap();
    let mut out = vm.run_loaded_module_stepped().unwrap();
    while matches!(out, RunOutcome::OutOfFuel) {
        out = vm.resume_with_fuel(slice).unwrap();
    }
    (buf.lock().unwrap().trim().to_owned(), vm.fuel_spent())
}

fn run_aot_bin(bin: &Path, gc_stress: bool, step_fuel: Option<u64>) -> (String, u64) {
    let mut cmd = Command::new(bin);
    cmd.arg("--print-fuel");
    if let Some(s) = step_fuel {
        cmd.arg("--step-fuel").arg(s.to_string());
    }
    if gc_stress {
        cmd.env("IBEX_GC_STRESS", "1");
    }
    let out = cmd.output().expect("failed to run AOT binary");
    assert!(
        out.status.success(),
        "AOT binary failed ({}):\nstdout: {}\nstderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    let fuel = stderr
        .lines()
        .find_map(|l| l.strip_prefix("fuel_spent="))
        .and_then(|s| s.trim().parse::<u64>().ok())
        .expect("missing fuel_spent");
    (String::from_utf8_lossy(&out.stdout).trim().to_owned(), fuel)
}

fn find_fn_id(ibc: &[u8], name: &str) -> u32 {
    let view = ibex_bc::verify_module_header(ibc).expect("valid ibc");
    (0..view.header.num_functions)
        .find(|&id| {
            view.function_meta(id)
                .and_then(|m| view.string_entry(m.name_str))
                .is_some_and(|se| !se.is_two_byte && se.raw == name.as_bytes())
        })
        .unwrap_or_else(|| panic!("missing named fn {name}"))
}

fn extract_fn_body(c_src: &str, fid: u32) -> String {
    let marker = format!("ibex_aot_fn_{fid}(VmState *vm, CallFrame *fp, uint64_t *out_ret) {{");
    let start = c_src.find(&marker).expect("missing emitted fn body");
    let rest = &c_src[start..];
    let body = &rest[marker.len()..];
    let end = body
        .find("\nIBEX_AOT_FN_LINK ")
        .or_else(|| body.find("\nstatic const IbexAotFn "))
        .map_or(rest.len(), |i| marker.len() + i);
    rest[..end].to_owned()
}

fn verify_aot_parity(tag: &str, src: &str, step_slice: u64) -> String {
    let ibc = compile_js(src);
    let (exp, exp_fuel) = run_interpreted(&ibc, false);
    let (exp_gc, _) = run_interpreted(&ibc, true);
    assert_eq!(exp_gc, exp, "{tag}: interp gc_stress mismatch");
    let (exp_step, step_fuel) = run_step_fuel_interp(&ibc, step_slice);
    assert_eq!(exp_step, exp, "{tag}: interp step_fuel mismatch");
    assert_eq!(step_fuel, exp_fuel, "{tag}: interp fuel determinism mismatch");

    let dir = TempDir::new(tag);
    let rt = ensure_aot_rt_lib();
    let bin_ub = dir.path().join("bin_ubsan").with_extension(EXE_EXTENSION);
    compile_aot_binary_with_emit(
        &ibc,
        &bin_ub,
        &CompileAotOptions {
            rt_lib_path: Some(rt.clone()),
            ubsan: true,
            ..CompileAotOptions::default()
        },
        &EmitOptions::default(),
    )
    .expect("AOT UBSan compile failed");
    let (aot_out, aot_fuel) = run_aot_bin(&bin_ub, false, None);
    assert_eq!(aot_out, exp, "{tag}: AOT UBSan output mismatch");
    assert_eq!(aot_fuel, exp_fuel, "{tag}: AOT UBSan fuel mismatch");

    let (aot_gc, _) = run_aot_bin(&bin_ub, true, None);
    assert_eq!(aot_gc, exp, "{tag}: AOT UBSan GC-stress mismatch");

    let (aot_step, aot_step_fuel) = run_aot_bin(&bin_ub, false, Some(step_slice));
    assert_eq!(aot_step, exp, "{tag}: AOT step-fuel output mismatch");
    assert_eq!(aot_step_fuel, exp_fuel, "{tag}: AOT step-fuel fuel mismatch");

    // Also verify optimized (-O2) binary parity.
    let bin_opt = dir.path().join("bin_opt").with_extension(EXE_EXTENSION);
    compile_aot_binary_with_emit(
        &ibc,
        &bin_opt,
        &CompileAotOptions {
            rt_lib_path: Some(rt),
            ubsan: false,
            ..CompileAotOptions::default()
        },
        &EmitOptions::default(),
    )
    .expect("AOT -O2 compile failed");
    let (opt_out, opt_fuel) = run_aot_bin(&bin_opt, false, None);
    assert_eq!(opt_out, exp, "{tag}: AOT -O2 output mismatch");
    assert_eq!(opt_fuel, exp_fuel, "{tag}: AOT -O2 fuel mismatch");

    emit_c_module_with_options(&ibc, &EmitOptions::default()).expect("emit C failed")
}

#[test]
fn aot_pic_overflow_absent_and_frame_backed_parity() {
    // Exercises 2-way inline PIC on PIC_OWN_OVERFLOW (including two objects with identical
    // shape_id but different inline_cap!), PIC_ABSENT + proto_epoch invalidation, compact_ics,
    // and 1-way inline PIC_OWN_OVERFLOW on a frame_backed (>48 regs) function.
    let mut fb_vars = String::new();
    let mut fb_sum = String::new();
    for i in 0..54 {
        fb_vars.push_str(&format!("let r{i} = {i};\n"));
        if i > 0 {
            fb_sum.push_str(" + ");
        }
        fb_sum.push_str(&format!("r{i}"));
    }
    let src = format!(
        r#"
"use strict";
const baseProto = {{}};
function makeWide(base, viaCtor) {{
  function Wide() {{}}
  const o = viaCtor ? new Wide() : {{}};
  Object.setPrototypeOf(o, baseProto);
  for (let i = 0; i < 20; i++) o["p" + i] = base + i;
  return o;
}}
function makeWideB(base) {{
  const o = {{ tag: 1 }};
  Object.setPrototypeOf(o, baseProto);
  for (let i = 0; i < 20; i++) o["p" + i] = base + i * 2;
  return o;
}}
function readWriteOverflow(arr) {{
  let s = 0;
  for (let i = 0; i < arr.length; i++) {{
    const o = arr[i];
    o.p18 = o.p18 + 1.5;
    s += o.p15 + o.p18 + (o.missingProp === undefined ? 1 : o.missingProp);
  }}
  return s;
}}
function compactOverflow(arr) {{
  let s = 0;
  for (let i = 0; i < arr.length; i++) {{
    const o = arr[i];
    const k = i % 26;
    if (k === 0) s += 1;
    else if (k === 1) s += 2;
    else if (k === 2) s += 3;
    else if (k === 3) s += 4;
    else if (k === 4) s += 5;
    else if (k === 5) s += 6;
    else if (k === 6) s += 7;
    else if (k === 7) s += 8;
    else if (k === 8) s += 9;
    else if (k === 9) s += 10;
    else if (k === 10) s += 11;
    else if (k === 11) s += 12;
    else if (k === 12) s += 13;
    else if (k === 13) s += 14;
    else if (k === 14) s += 15;
    else if (k === 15) s += 16;
    else if (k === 16) s += 17;
    else if (k === 17) s += 18;
    else if (k === 18) s += 19;
    else if (k === 19) s += 20;
    else if (k === 20) s += 21;
    else if (k === 21) s += 22;
    else if (k === 22) s += 23;
    else if (k === 23) s += 24;
    else if (k === 24) s += 25;
    else s += 26;
    o.p17 = o.p17 + 1;
    s += o.p17 + (o.missingProp === undefined ? 0 : o.missingProp);
  }}
  return s;
}}
function frameBackedOverflow(arr) {{
  {fb_vars}
  let s = 0;
  for (let i = 0; i < arr.length; i++) {{
    const o = arr[i];
    s += o.p0 + o.p19;
    r0 = (r0 + 1) | 0;
    r53 = (r53 + 1) | 0;
  }}
  return s + ({fb_sum});
}}
const items = [
  makeWide(10, false),
  makeWide(20, true),
  makeWideB(30),
  makeWide(40, false),
  makeWide(50, true),
  makeWideB(60),
];
const r1 = readWriteOverflow(items);
const r2 = compactOverflow(items);
const r3 = frameBackedOverflow(items);
// Mutate prototype to invalidate PIC_ABSENT and verify epoch check!
baseProto.missingProp = 77;
const r4 = readWriteOverflow(items);
const r5 = compactOverflow(items);
delete baseProto.missingProp;
console.log([r1, r2, r3, r4, r5].join("|"));
"#
    );
    let c_src = verify_aot_parity("pic_overflow_absent", &src, 31);
    assert!(c_src.contains("PIC_OWN_OVERFLOW && _ic == _pe->aux_u32"));
    assert!(c_src.contains("PIC_ABSENT && (_ke >> 8)"));
}

#[test]
fn aot_unified_get_put_cse_and_invalidation_soundness() {
    // Exercises unified GetById+PutById CSE (Producer & Consumer) and verifies invalidation
    // when PutById triggers shape transitions (PIC_ADD_INLINE/OVERFLOW), setters with shape
    // mutation, read-only TypeError, and nursery BoxedDouble allocation under GC stress.
    let src = r#"
"use strict";
function updateHot(a, b) {
  a.x = a.x + 1;
  a.y = a.y + 2;
  b.z = a.x + a.y;
  return a.x + a.y + a.z;
}
function producerIsPut(o, v) {
  o.a = v;
  o.b = v + 0.25;
  return o.a + o.b + o.c;
}
function Point(x, y, z) {
  this.x = x;
  this.y = y;
  this.z = z;
}
function arrayProducerThenPut(a) {
  a.length = 0;
  a.x = 1;
  return a.length + a.x;
}
let out = [];
// 1. Warm monomorphic fast path (PutById preserves CSE)
for (let i = 0; i < 6; i++) {
  const o = { x: i, y: i * 2, z: 0 };
  out.push(updateHot(o, o));
  const p = { a: 0, b: 0, c: i };
  out.push(producerIsPut(p, i + 1));
  const pt = new Point(i, i + 1, i + 2);
  out.push(pt.x + pt.y + pt.z);
}
out.push(arrayProducerThenPut([10, 20, 30]));
// 2. Aliased object where `b.z = ...` adds a NEW property (PIC_ADD_INLINE shape transition)
//    so `a.z` immediately after MUST NOT read a stale shape header!
const noZ = { x: 10, y: 20 };
out.push(updateHot(noZ, noZ));

// 3. Setter on `b.z` that mutates `a`'s shape (deletes `a.y` and adds `a.w`) mid-block!
const withSetter = { x: 3, y: 4 };
Object.defineProperty(withSetter, "z", {
  configurable: true,
  get() { return this.w || 0; },
  set(v) {
    delete this.y;
    this.w = v * 10;
    this.y = 100;
  },
});
out.push(updateHot(withSetter, withSetter));

// 4. Read-only property throws TypeError in strict mode on PutById CSE consumer
const ro = { a: 1, c: 5 };
Object.defineProperty(ro, "b", { value: 9, writable: false });
let roCaught = 0;
try { producerIsPut(ro, 2); } catch (e) { roCaught = e instanceof TypeError ? 1 : 2; }
out.push(roCaught);

console.log(out.join(","));
"#;
    let c_src = verify_aot_parity("unified_cse", src, 19);
    // Verify PutById actually acts as a CSE consumer with zero-slot compact fallback (no direct Rust slow drop)
    assert!(c_src.contains("!ibex_aot_compact_put_by_id("));
    assert!(c_src.contains("_cse_o_0 = _o; _cse_hdr_0 = _hdr;"));

    // Verify PutById CSE stays sound under PGO `MonoAddInline` and `Cold` feedback.
    let pgo_src = r#"
"use strict";
function addMidBlock(a, b) {
  const x = a.x;
  b.z = x + 1;
  return a.y + a.z;
}
const o = { x: 10, y: 20 };
console.log(addMidBlock(o, o));
"#;
    let pgo_ibc = compile_js(pgo_src);
    let (exp, _) = run_interpreted(&pgo_ibc, false);
    for kind in [IcFeedbackKind::MonoAddInline, IcFeedbackKind::Cold] {
        let mut ic_kinds = BTreeMap::new();
        let mut verified_fns = BTreeSet::new();
        for fid in 0..4u32 {
            verified_fns.insert(fid);
            for ic in 0..8u8 {
                ic_kinds.insert((fid, ic), kind);
            }
        }
        let fb = Arc::new(PgoFeedback {
            module_hash: 0,
            verified_fns,
            ic_kinds,
            mono_calls: BTreeMap::new(),
        });
        let dir = TempDir::new("cse_pgo");
        let rt = ensure_aot_rt_lib();
        let bin = dir.path().join("bin_pgo").with_extension(EXE_EXTENSION);
        compile_aot_binary_with_emit(
            &pgo_ibc,
            &bin,
            &CompileAotOptions {
                rt_lib_path: Some(rt),
                ubsan: true,
                ..CompileAotOptions::default()
            },
            &EmitOptions {
                pgo_feedback: Some(fb),
                ..EmitOptions::default()
            },
        )
        .expect("AOT PGO compile failed");
        let (out_pgo, _) = run_aot_bin(&bin, false, None);
        assert_eq!(out_pgo, exp, "PGO {kind:?} parity mismatch");
    }
}

#[test]
fn aot_ta_opt_fallback_and_compact_string_get_by_val() {
    // Exercises ta_opt fallback on non-TypedArray (plain Array + plain Object with string key)
    // and inline string-keyed GetByVal under compact_ics.
    let src = r#"
"use strict";
function loopLookup(container, keys) {
  let sum = 0;
  for (let i = 0; i < keys.length; i++) {
    const v = container[keys[i]];
    sum += v;
  }
  return sum;
}
function compactStringLookup(obj, keys) {
  let sum = 0;
  for (let i = 0; i < keys.length; i++) {
    const k = i % 26;
    if (k === 0) sum += 0;
    else if (k === 1) sum += 0;
    else if (k === 2) sum += 0;
    else if (k === 3) sum += 0;
    else if (k === 4) sum += 0;
    else if (k === 5) sum += 0;
    else if (k === 6) sum += 0;
    else if (k === 7) sum += 0;
    else if (k === 8) sum += 0;
    else if (k === 9) sum += 0;
    else if (k === 10) sum += 0;
    else if (k === 11) sum += 0;
    else if (k === 12) sum += 0;
    else if (k === 13) sum += 0;
    else if (k === 14) sum += 0;
    else if (k === 15) sum += 0;
    else if (k === 16) sum += 0;
    else if (k === 17) sum += 0;
    else if (k === 18) sum += 0;
    else if (k === 19) sum += 0;
    else if (k === 20) sum += 0;
    else if (k === 21) sum += 0;
    else if (k === 22) sum += 0;
    else if (k === 23) sum += 0;
    else if (k === 24) sum += 0;
    else sum += 0;
    sum += obj[keys[i]];
  }
  return sum;
}
const ta = new Int32Array([10, 20, 30, 40]);
const arr = [1, 2, 3, 4];
const obj = { alpha: 5, beta: 7, gamma: 11, delta: 13 };
const numKeys = [0, 1, 2, 3, 1, 0];
const strKeys = ["alpha", "beta", "gamma", "delta", "alpha", "gamma"];
console.log([
  loopLookup(ta, numKeys),
  loopLookup(arr, numKeys),
  loopLookup(obj, strKeys),
  compactStringLookup(obj, strKeys),
].join("|"));
"#;
    verify_aot_parity("ta_opt_str_gbv", src, 23);
}

#[test]
fn aot_new_rest_array_fast_and_gc_fallback() {
    let src = r#"
"use strict";
function collect(head, ...rest) {
  let s = head;
  for (let i = 0; i < rest.length; i++) s += rest[i];
  return rest.length + ":" + s;
}
const out = [];
out.push(collect(1));
out.push(collect(1, 2));
out.push(collect(1, 2, 3, 4, 5));
// Non-SMI double forces fast-path bailout to ibex_slow_new_rest_array
out.push(collect(1, 1.5, 2.25, 3.75));
// > 16 rest args forces slow path
out.push(collect(0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18));
// Loop allocating many rest arrays to exercise nursery exhaustion + GC
let total = 0;
for (let i = 0; i < 400; i++) {
  const r = collect(i, i + 1, i + 2, i + 3);
  if (i === 399) out.push(r);
  total += i;
}
out.push(total);
console.log(out.join("|"));
"#;
    let c_src = verify_aot_parity("new_rest_array", src, 29);
    assert!(c_src.contains("ibex_try_new_rest_array_fast("));
}

#[test]
fn aot_inline_object_is_and_array_is_array_es2024() {
    // Tests Object.is and Array.isArray across compact_calls (ibex_aot_call_leaf_1/2),
    // non-compact calls, and all ES2024 edge cases (NaN, +0/-0, BigInt, String,
    // Array.prototype, Proxy on Array, revoked Proxy -> TypeError).
    let src = r#"
"use strict";
function checkAll() {
  const o1 = {};
  const o2 = {};
  const sDyn = "hel" + "lo";
  const b1 = 1n << 80n;
  const b2 = (1n << 80n) + 0n;
  const b3 = (1n << 80n) + 1n;
  const pArr = new Proxy([1, 2], {});
  const pNested = new Proxy(pArr, {});
  const pObj = new Proxy({}, {});
  const rev = Proxy.revocable([], {});
  const revBefore = Array.isArray(rev.proxy);
  rev.revoke();
  let revThrew = 0;
  try {
    Array.isArray(rev.proxy);
  } catch (e) {
    revThrew = e instanceof TypeError ? 1 : 2;
  }
  // Force >= 10 calls so compact_calls = true (exercises ibex_aot_call_leaf_1 & _2)
  const r = [
    Object.is(NaN, NaN),
    Object.is(NaN, 0 / 0),
    Object.is(0, -0),
    Object.is(-0, 0),
    Object.is(-0, -0),
    Object.is(0, 0),
    Object.is(o1, o1),
    Object.is(o1, o2),
    Object.is("hello", sDyn),
    Object.is("hello", "world"),
    Object.is(b1, b2),
    Object.is(b1, b3),
    Object.is(null, undefined),
    Object.is(undefined, undefined),
    Object.is(),
    Array.isArray([]),
    Array.isArray(Array.prototype),
    Array.isArray({}),
    Array.isArray(null),
    Array.isArray(42),
    Array.isArray("abc"),
    Array.isArray(new Int32Array(2)),
    Array.isArray(pArr),
    Array.isArray(pNested),
    Array.isArray(pObj),
    revBefore,
    revThrew,
  ];
  return r.join(",");
}
console.log(checkAll());
"#;
    let c_src = verify_aot_parity("object_is_array_is_array", src, 17);
    assert!(c_src.contains("ibex_aot_call_leaf_1("));
    assert!(c_src.contains("ibex_aot_call_leaf_2("));
}

#[test]
fn aot_compact_call_reg_upval_devirt_and_sharded_build() {
    // >50 functions to exercise sharded AOT compilation, hoisted closure upvalue devirtualization,
    // widened fast_leaf eligibility, and register-ABI compact_call_reg (argc 0/1/2).
    let mut src = String::from("\"use strict\";\n");
    for i in 0..55 {
        src.push_str(&format!(
            "function helper_{i}(a, b) {{ let t = a + b + {i}; if (t > 100) t -= 50; return t; }}\n"
        ));
    }
    src.push_str(
        r#"
function makeUpvalCaller() {
  let target;
  function callZero() { return target(0, 0); }
  function callOne(x) { return target(x, 1); }
  function callTwo(x, y) {
    // >= 10 calls -> compact_calls = true -> exercises compact_call_reg
    let a = target(x, y);
    a += helper_0(a, 1);
    a += helper_1(a, 2);
    a += helper_2(a, 3);
    a += helper_3(a, 4);
    a += helper_4(a, 5);
    a += helper_5(a, 6);
    a += helper_6(a, 7);
    a += helper_7(a, 8);
    a += helper_8(a, 9);
    a += callZero();
    a += callOne(x);
    return a;
  }
  target = function(u, v) { return u * 3 + v * 5 + 7; };
  return callTwo;
}
const run = makeUpvalCaller();
let acc = 0;
for (let i = 0; i < 8; i++) acc += run(i, i + 1);
for (let i = 0; i < 55; i++) acc += helper_54(i, 1);
console.log(acc);
"#,
    );
    let c_src = verify_aot_parity("sharded_reg_upval", &src, 37);
    assert!(c_src.contains("_compact_call_reg("));
}

#[test]
fn aot_selective_and_pgo_hot_skip_large_module_compact_penalty() {
    // Module with > 96 functions where `hotUpdate` and `coldUpdate` exceed 128 B bytecode.
    // - Full-module builds (unselected, full all-true mask like `--aot-text-report`, or
    //   mismatched-hash PGO) keep `large_unselected` compact/OOL/compact_calls guards.
    // - Selective AOT subsets (<= 50% of functions, including sharded > 64 compiled fns) and
    //   functions with populated PGO ICs get full 2-way inline PIC, unified CSE, and inline calls,
    //   while functions only in `verified_fns` (no populated ICs) stay compact.
    let mut src = String::from("\"use strict\";\n");
    for i in 0..140 {
        src.push_str(&format!("function pad_{i}(x) {{ return x + {i}; }}\n"));
    }
    src.push_str(
        r#"
function hotUpdate(o, d, cb) {
  o.a = o.a + cb(d);
  o.b = o.b + o.a;
  o.c = o.c + o.b;
  o.d = o.d + o.c;
  o.e = o.e + o.d;
  o.f = o.f + o.e;
  o.g = o.g + o.f;
  o.h = o.h + o.g;
  return o.a + o.b + o.c + o.d + o.e + o.f + o.g + o.h;
}
function coldUpdate(o, d, cb) {
  o.a = o.a + cb(d);
  o.b = o.b + o.a;
  o.c = o.c + o.b;
  o.d = o.d + o.c;
  o.e = o.e + o.d;
  o.f = o.f + o.e;
  o.g = o.g + o.f;
  o.h = o.h + o.g;
  return o.a + o.b + o.c + o.d + o.e + o.f + o.g + o.h;
}
const obj = { a: 1, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7, h: 8 };
let acc = 0;
for (let i = 0; i < 4; i++) acc += hotUpdate(obj, i + 1, pad_0);
acc += coldUpdate(obj, 1, pad_1) + pad_139(2);
console.log(acc);
"#,
    );
    let ibc = compile_js(&src);
    let view = ibex_bc::verify_module_header(&ibc).expect("valid ibc");
    let nf = view.header.num_functions as usize;
    assert!(nf > 130, "expected > 130 functions, got {nf}");
    let hot_fid = find_fn_id(&ibc, "hotUpdate");
    let cold_fid = find_fn_id(&ibc, "coldUpdate");
    assert!(view.function_meta(hot_fid).unwrap().code_len > 128);
    assert!(view.function_meta(cold_fid).unwrap().code_len > 128);

    // 1. Full-module (unselected, no PGO) and all-true mask (`--aot-text-report` shape): compact/OOL.
    for opts in [
        EmitOptions::default(),
        EmitOptions {
            compile_mask: Some(vec![true; nf]),
            ..EmitOptions::default()
        },
    ] {
        let full_c = emit_c_module_with_options(&ibc, &opts).expect("full emit");
        let full_body = extract_fn_body(&full_c, hot_fid);
        assert!(full_body.contains("#define inline_truthy"));
        assert!(!full_body.contains("_cse_hdr_0"));
        assert!(full_body.contains("_compact_call_reg("));
    }

    // 2. Selective AOT subset (65 fns: > 64 to exercise sharded build, and 65 * 2 <= nf):
    //    hotUpdate gets full inline PIC, unified CSE, and inline call (no compact_call_reg).
    let mut mask = vec![false; nf];
    mask[hot_fid as usize] = true;
    let mut selected = 1usize;
    for (id, slot) in mask.iter_mut().enumerate() {
        if selected >= 65 {
            break;
        }
        if !*slot && id != view.header.entry_func as usize {
            *slot = true;
            selected += 1;
        }
    }
    assert!(selected > 64 && selected * 2 <= nf);
    let sel_opts = EmitOptions {
        compile_mask: Some(mask),
        ..EmitOptions::default()
    };
    let sel_c = emit_c_module_with_options(&ibc, &sel_opts).expect("selective emit");
    let sel_body = extract_fn_body(&sel_c, hot_fid);
    assert!(!sel_body.contains("#define inline_truthy"));
    assert!(sel_body.contains("_cse_o_0 = _o; _cse_hdr_0 = _hdr;"));
    assert!(sel_body.contains("PIC_OWN_OVERFLOW && _ic == _pe->aux_u32"));
    assert!(!sel_body.contains("_compact_call_reg("));

    // 3. PGO feedback: hotUpdate (populated ICs) skips compact/OOL, while coldUpdate (only
    //    in verified_fns + Cold IC) and mismatched-hash feedback stay compact/OOL.
    let mut verified_fns = BTreeSet::new();
    verified_fns.insert(hot_fid);
    verified_fns.insert(cold_fid);
    let mut ic_kinds = BTreeMap::new();
    for ic in 0..32u8 {
        ic_kinds.insert((hot_fid, ic), IcFeedbackKind::DiOwnInline);
    }
    ic_kinds.insert((cold_fid, 0), IcFeedbackKind::Cold);
    let fb = Arc::new(PgoFeedback {
        module_hash: 0,
        verified_fns: verified_fns.clone(),
        ic_kinds: ic_kinds.clone(),
        mono_calls: BTreeMap::new(),
    });
    let pgo_opts = EmitOptions {
        pgo_feedback: Some(fb),
        ..EmitOptions::default()
    };
    let pgo_c = emit_c_module_with_options(&ibc, &pgo_opts).expect("pgo emit");
    let pgo_hot_body = extract_fn_body(&pgo_c, hot_fid);
    assert!(!pgo_hot_body.contains("#define inline_truthy"));
    assert!(pgo_hot_body.contains("_cse_o_0 = _o; _cse_hdr_0 = _hdr;"));
    assert!(pgo_hot_body.contains("PIC_OWN_OVERFLOW && _ic == _pe->aux_u32"));
    assert!(!pgo_hot_body.contains("_compact_call_reg("));

    let pgo_cold_body = extract_fn_body(&pgo_c, cold_fid);
    assert!(pgo_cold_body.contains("#define inline_truthy"));
    assert!(!pgo_cold_body.contains("_cse_hdr_0"));
    assert!(pgo_cold_body.contains("_compact_call_reg("));

    let bad_fb = Arc::new(PgoFeedback {
        module_hash: 0xdead_beef_cafe_babe,
        verified_fns,
        ic_kinds,
        mono_calls: BTreeMap::new(),
    });
    let bad_pgo_c = emit_c_module_with_options(
        &ibc,
        &EmitOptions {
            pgo_feedback: Some(bad_fb),
            ..EmitOptions::default()
        },
    )
    .expect("mismatched pgo emit");
    let bad_pgo_body = extract_fn_body(&bad_pgo_c, hot_fid);
    assert!(bad_pgo_body.contains("#define inline_truthy"));
    assert!(!bad_pgo_body.contains("_cse_hdr_0"));

    // Runtime parity + UBSan + GC-stress on both sharded selective and PGO binaries.
    let (exp, _) = run_interpreted(&ibc, false);
    let dir = TempDir::new("selective_pgo_large_mod");
    let rt = ensure_aot_rt_lib();
    for (name, emit_opts) in [("bin_sel_sharded", &sel_opts), ("bin_pgo", &pgo_opts)] {
        let bin = dir.path().join(name).with_extension(EXE_EXTENSION);
        compile_aot_binary_with_emit(
            &ibc,
            &bin,
            &CompileAotOptions {
                rt_lib_path: Some(rt.clone()),
                ubsan: true,
                ..CompileAotOptions::default()
            },
            emit_opts,
        )
        .expect("AOT UBSan compile failed");
        assert_eq!(run_aot_bin(&bin, false, None).0, exp);
        assert_eq!(run_aot_bin(&bin, true, None).0, exp);
    }
}

#[test]
fn aot_frame_backed_put_pic_and_cse_invalidation() {
    // Build a frame_backed (>48 regs) multi-branch switch function covering inline PutById
    // (PIC_OWN_INLINE, PIC_ADD_INLINE, PIC_OWN_OVERFLOW), aliased shape-transition CSE
    // invalidation, and setter / Proxy slow-path CSE invalidation.
    for nlocals in [52, 2] {
    let mut locals = String::new();
    let mut sum_terms = String::new();
    for i in 0..nlocals {
        locals.push_str(&format!("  let v{i} = (k + {i}) | 0;\n"));
        if i > 0 {
            sum_terms.push_str(" + ");
        }
        sum_terms.push_str(&format!("v{i}"));
    }
    let src = format!(
        r#"
let upv = 0;
function makeOverflow(seed) {{
  let o = {{}};
  for (let i = 0; i < 15; i++) o['p' + i] = seed + i;
  return o;
}}
function bigFrameBacked(o, alias, other, k) {{
{locals}
  let r = 0;
  switch (k) {{
    case 0: {{
      // Same-object PutById + GetById CSE on inline slots + aliased PIC_ADD_INLINE transition.
      let before = o.a + alias.a;
      o.a = before + 1.5;
      o.extra = k + 7;
      r = alias.a + alias.extra + o.a;
      upv = r;
      break;
    }}
    case 1: {{
      // Overflow (>12 properties) inline PutById + CSE.
      let x = o.p13 + o.p14;
      o.p13 = x + 1;
      o.p14 = o.p13 + 2;
      r = o.p13 + o.p14;
      break;
    }}
    case 2: {{
      // Setter / Proxy slow-path on `other` mutates `o`'s shape mid-block; CSE on `o` MUST invalidate.
      let s0 = o.a;
      other.trap = k;
      r = s0 + o.a + (o.injected || 0);
      break;
    }}
    default:
      r = ({sum_terms}) % 97;
      break;
  }}
  return r;
}}
let acc = 0;
// Warm PICs on case 0 (including PIC_ADD_INLINE on fresh objects) and case 1 (PIC_OWN_OVERFLOW).
for (let i = 0; i < 6; i++) {{
  let a = {{ a: i + 1 }};
  acc += bigFrameBacked(a, a, {{}}, 0);
  let ov = makeOverflow(i);
  acc += bigFrameBacked(ov, ov, {{}}, 1);
}}
// Case 2 with accessor setter mutating `target` shape (deleting/re-adding properties).
let target = {{ a: 10, b: 20 }};
let setterHost = {{
  set trap(v) {{
    delete target.a;
    target.injected = v * 100;
    target.a = 33;
  }}
}};
acc += bigFrameBacked(target, target, setterHost, 2);
// Case 2 with Proxy `set` trap mutating `target2` shape.
let target2 = {{ a: 5, b: 6 }};
let proxyHost = new Proxy({{}}, {{
  set(t, p, val) {{
    delete target2.a;
    target2.injected = 777;
    target2.a = 11;
    t[p] = val;
    return true;
  }}
}});
acc += bigFrameBacked(target2, target2, proxyHost, 2);
acc += bigFrameBacked({{ a: 1 }}, {{ a: 1 }}, {{}}, 9);
print(acc + ":" + upv);
"#
    );
    let c_src = verify_aot_parity(&format!("put_cse_{nlocals}"), &src, 29);
    let body = extract_fn_body(&c_src, find_fn_id(&compile_js(&src), "bigFrameBacked"));
    if nlocals == 2 {
        assert!(body.contains("_cse_hdr_0") && body.contains("PIC_ADD_INLINE") && body.contains("PIC_OWN_OVERFLOW"));
    } else {
        // Large functions leave property stores to the runtime (LLP 0024.003 section 5).
        assert!(body.contains("ibex_aot_compact_put_by_id(") && !body.contains("PIC_ADD_INLINE"));
    }
    }
}

#[test]
fn aot_callprop_mono_pic_getters_proxy_and_proto_epoch() {
    let mut locals = String::new();
    for i in 0..50 {
        locals.push_str(&format!("  let v{i} = i + {i};\n"));
    }
    let src = format!(
        r#"
class BigProto {{
  constructor(v) {{ this.v = v; }}
  m0(x) {{ return this.v + x; }}
  m1(x) {{ return this.v + x + 1; }}
  m2(x) {{ return this.v + x + 2; }}
  m3(x) {{ return this.v + x + 3; }}
  m4(x) {{ return this.v + x + 4; }}
  m5(x) {{ return this.v + x + 5; }}
  m6(x) {{ return this.v + x + 6; }}
  m7(x) {{ return this.v + x + 7; }}
  m8(x) {{ return this.v + x + 8; }}
  m9(x) {{ return this.v + x + 9; }}
  m10(x) {{ return this.v + x + 10; }}
  m11(x) {{ return this.v + x + 11; }}
  m12(x) {{ return this.v + x + 12; }}
  m13(x, y) {{ return this.v + x * 10 + y; }}
}}
function invokeFrameBacked(obj, arr, str, i) {{
{locals}
  let s = obj.m0(1) + obj.m13(2, 3);
  s += arr.indexOf(2) + str.charCodeAt(1) + str.indexOf("b");
  return s + (v0 - v0);
}}
function invokeSmall(obj, a, b) {{
  return obj.m0(a) + obj.m13(a, b);
}}
let inst = new BigProto(10);
let arr = [1, 2, 3];
let out = [];
for (let i = 0; i < 4; i++) {{
  out.push(invokeFrameBacked(inst, arr, "abc", i));
  out.push(invokeSmall(inst, i, i + 1));
}}
// Prototype mutation -> bumps proto_epoch and must invalidate cached CallProp PICs.
BigProto.prototype.m0 = function(x) {{ return this.v * 100 + x; }};
BigProto.prototype.m13 = function(x, y) {{ return this.v * 1000 + x + y; }};
out.push(invokeFrameBacked(inst, arr, "abc", 1));
out.push(invokeSmall(inst, 2, 3));

// Own shadowing method + getter returning callable + Proxy get trap returning callable.
let ownShadow = new BigProto(5);
ownShadow.m0 = function(x) {{ return this.v + x + 500; }};
out.push(invokeSmall(ownShadow, 1, 2));

let getterCalls = 0;
let getterObj = {{
  v: 7,
  get m0() {{ getterCalls++; return function(x) {{ return this.v + x + 200; }}; }},
  get m13() {{ getterCalls++; return function(x, y) {{ return this.v + x + y + 300; }}; }},
}};
out.push(invokeSmall(getterObj, 3, 4));
out.push(getterCalls);

let proxyTraps = 0;
let proxyObj = new Proxy({{ v: 9 }}, {{
  get(t, p) {{
    proxyTraps++;
    if (p === "m0") return function(x) {{ return t.v + x + 400; }};
    if (p === "m13") return function(x, y) {{ return t.v + x + y + 600; }};
    return t[p];
  }}
}});
out.push(invokeSmall(proxyObj, 1, 2));
out.push(proxyTraps);

// Non-callable property must throw TypeError.
let badErr = "none";
try {{
  invokeSmall({{ m0: 42, m13() {{ return 0; }} }}, 1, 2);
}} catch (e) {{
  badErr = e.name;
}}
out.push(badErr);
print(out.join(","));
"#
    );
    let c_src = verify_aot_parity("callprop_mono_pic_edges", &src, 31);
    assert!(c_src.contains("!aot_get_callee("), "expected an inline prototype method lookup");
}

#[test]
fn aot_construct_fast_ctor_edge_cases_gc_and_errors() {
    let src = r#"
class Vec3 {
  constructor(x, y, z) {
    this.x = x;
    this.y = y;
    this.z = z;
  }
}
function Pair(a, b, flag) {
  this.a = a;
  if (flag) {
    this.b = b + 0.5;
  } else {
    this.b = b;
  }
}
function ExplicitRet(v) {
  this.v = v;
  if (v > 10) return { custom: v * 2 };
  if (v < 0) return 999;
}
function GcAllocCtor(tag) {
  this.tag = tag;
  // Trigger allocations inside constructor so moving GC forwards `this` and live caller regs.
  let junk = [];
  for (let i = 0; i < 64; i++) {
    junk.push({ n: i, s: "s" + i });
  }
  this.len = junk.length;
}

let out = [];
// 1. Warm & run fast_ctor (class + function + boxed doubles + branches).
let sum = 0;
for (let i = 0; i < 20; i++) {
  let v = new Vec3(i, i + 0.25, i + 0.5);
  let p = new Pair(i, i * 2, (i & 1) === 0);
  sum += v.x + v.y + v.z + p.a + p.b;
}
out.push(sum);

// 2. Prototype setter added mid-loop -> bumps proto_epoch -> fast_ctor MUST bail cleanly with zero double effects.
let setterHits = 0;
Object.defineProperty(Vec3.prototype, "y", {
  set(val) { setterHits++; this._y = val * 10; },
  get() { return this._y; },
  configurable: true,
});
let vs = new Vec3(1, 2, 3);
out.push(vs.x + ":" + vs.y + ":" + vs.z + ":" + setterHits);

// 3. Explicit object vs primitive return from constructor.
let e1 = new ExplicitRet(20);
let e2 = new ExplicitRet(-1);
let e3 = new ExplicitRet(3);
out.push(e1.custom + ":" + e2.v + ":" + e3.v);

// 4. Prototype replaced with custom object and with primitive (null -> Object.prototype).
let customProto = { tag: "custom" };
Pair.prototype = customProto;
let pCustom = new Pair(1, 2, false);
out.push(pCustom.tag + ":" + (Object.getPrototypeOf(pCustom) === customProto));
Pair.prototype = null;
let pNull = new Pair(3, 4, true);
out.push(String(Object.getPrototypeOf(pNull) === Object.prototype) + ":" + pNull.b);

// 5. GC during constructor body preserves live caller values and forwards `this`.
let liveA = { keep: 42 };
let liveB = "alive";
let g = new GcAllocCtor(77);
out.push(g.tag + ":" + g.len + ":" + liveA.keep + ":" + liveB);

// 6. Class called without `new` + non-constructor TypeErrors (arrow, async, method, primitive).
for (const fn of [
  () => Vec3(1, 2, 3),
  () => { const arrow = () => {}; return new arrow(); },
  () => { const af = async function() {}; return new af(); },
  () => { const m = { f() {} }.f; return new m(); },
  () => { const n = 42; return new n(); },
]) {
  let err = "ok";
  try { fn(); } catch (e) { err = e.name; }
  out.push(err);
}

// 7. Construct Proxy with trap.
let P = new Proxy(Pair, {
  construct(target, args) {
    return { proxied: args[0] + args[1] };
  }
});
let px = new P(10, 25);
out.push(px.proxied);

print(out.join("|"));
"#;
    let c_src = verify_aot_parity("construct_fast_ctor_edges", src, 37);
    assert!(
        c_src.contains("_fast_ctor_") && c_src.contains("_try_alloc_ctor_inst") && c_src.contains("_compact_construct_fast"),
        "expected fast_ctor helpers and compact_construct_fast wrapper in emitted C"
    );

    // Derived class constructor + bad primitive return TypeError (excluded from fast_ctor / inline direct ctor).
    let derived_src = r#"
class Base { constructor(x) { this.x = x; } }
class Derived extends Base {
  constructor(x, bad) {
    super(x);
    this.y = x + 1;
    if (bad) return 123;
  }
}
let d = new Derived(5, false);
let err = "ok";
try { new Derived(5, true); } catch (e) { err = e.name; }
print(d.x + ":" + d.y + ":" + err);
"#;
    let d_ibc = compile_js(derived_src);
    let (d_exp, _) = run_interpreted(&d_ibc, false);
    let d_dir = TempDir::new("construct_derived_edges");
    let d_bin = d_dir.path().join("bin_ub").with_extension(EXE_EXTENSION);
    compile_aot_binary_with_emit(
        &d_ibc,
        &d_bin,
        &CompileAotOptions {
            rt_lib_path: Some(ensure_aot_rt_lib()),
            ubsan: true,
            ..CompileAotOptions::default()
        },
        &EmitOptions::default(),
    )
    .expect("derived AOT UBSan compile failed");
    assert_eq!(run_aot_bin(&d_bin, false, None).0, d_exp);
    assert_eq!(run_aot_bin(&d_bin, true, None).0, d_exp);
    assert_eq!(run_aot_bin(&d_bin, false, Some(13)).0, d_exp);
}

#[test]
fn aot_inline_direct_ctor_and_sharded_fast_ctor() {
    // 1. Non-leaf constructor (contains a loop -> excluded from fast_ctor) called from a small
    //    caller must emit the `inline_direct_ctor` path (`inline_alloc_ctor_inst` + direct `_fn_`)
    //    and preserve throw, explicit object/primitive return, and prototype swap semantics.
    let direct_src = r#"
function LoopCtor(n, mode) {
  let s = 0;
  for (let i = 0; i < n; i++) s += i;
  this.sum = s;
  if (mode === 1) throw new Error("ctor_boom");
  if (mode === 2) return { custom: s + 1 };
  if (mode === 3) return 77;
}
function makeLoop(n, mode) {
  return new LoopCtor(n, mode);
}
let out = [];
for (let i = 0; i < 4; i++) out.push(makeLoop(5, 0).sum);
out.push(makeLoop(5, 2).custom);
out.push(makeLoop(5, 3).sum);
let err = "none";
try { makeLoop(5, 1); } catch (e) { err = e.message; }
out.push(err);
let altProto = { tag: "alt" };
LoopCtor.prototype = altProto;
let swapped = makeLoop(4, 0);
out.push(swapped.tag + ":" + swapped.sum);
print(out.join(","));
"#;
    let direct_c = verify_aot_parity("inline_direct_ctor", direct_src, 23);
    let direct_ibc = compile_js(direct_src);
    let make_fid = find_fn_id(&direct_ibc, "makeLoop");
    let ctor_fid = find_fn_id(&direct_ibc, "LoopCtor");
    let make_body = extract_fn_body(&direct_c, make_fid);
    assert!(
        make_body.contains("inline_alloc_ctor_inst(") && make_body.contains(&format!("_fn_{ctor_fid}(")),
        "expected inline_direct_ctor path in makeLoop"
    );

    // 2. Sharded AOT build (>64 functions) with cross-TU fast_ctor helpers and dispatcher.
    let mut sharded_src = String::from("class Pt { constructor(x, y) { this.x = x; this.y = y; } }\n");
    for i in 0..72 {
        sharded_src.push_str(&format!(
            "function mk_{i}(v) {{ let p = new Pt(v, v + {i}); return p.x + p.y; }}\n"
        ));
    }
    sharded_src.push_str("let total = 0;\n");
    for i in 0..72 {
        sharded_src.push_str(&format!("total += mk_{i}({i});\n"));
    }
    sharded_src.push_str("print(total);\n");
    let s_ibc = compile_js(&sharded_src);
    let (s_exp, s_fuel) = run_interpreted(&s_ibc, false);
    let s_dir = TempDir::new("sharded_fast_ctor");
    let s_bin = s_dir
        .path()
        .join("bin_sharded")
        .with_extension(EXE_EXTENSION);
    compile_aot_binary_with_emit(
        &s_ibc,
        &s_bin,
        &CompileAotOptions {
            rt_lib_path: Some(ensure_aot_rt_lib()),
            ubsan: true,
            ..CompileAotOptions::default()
        },
        &EmitOptions::default(),
    )
    .expect("sharded fast_ctor UBSan compile failed");
    let (s_out, s_aot_fuel) = run_aot_bin(&s_bin, false, None);
    assert_eq!(s_out, s_exp);
    assert_eq!(s_aot_fuel, s_fuel);
    assert_eq!(run_aot_bin(&s_bin, true, None).0, s_exp);
}

/// `let w0 = 0; ...` plus a sum keeping all of them alive: more than 48 registers, so `frame_backed`.
fn wide_locals() -> (String, String) {
    let decls = (0..52).map(|i| format!("let w{i} = {i};")).collect::<String>();
    let sum = (0..52).map(|i| format!("w{i}")).collect::<Vec<_>>().join(" + ");
    (decls, sum)
}

#[test]
fn aot_shared_exits_keep_throw_pc_stack_fuel_and_gc() {
    // Every slow path leaves through one per-function exit that looks up the handler by `throw_pc`,
    // so each site throws inside its own `try` and the full stack is compared. The same body runs
    // frame-backed and with registers in C locals.
    let (decls, sum) = wide_locals();
    let body = r#"
  const log = [];
  let boxed = 0.5;
  const bump = (d) => { boxed += d; return boxed; };
  const run = (f) => { try { log.push(f()); } catch (e) { log.push(e.stack); } };
  for (let i = 0; i < 6; i++) {
    try { log.push(boom(i)); } catch (e) { log.push("call", e.stack); }
    try { log.push(new Ctor(3 - i).v); } catch (e) { log.push("new", e.stack); }
    try { log.push(list[i].p.q); } catch (e) { log.push("null", e.stack); }
    try { log.push(list[i](i)); } catch (e) { log.push("uncallable", e.stack); }
    try { log.push(Math.max(i, 2), Math.abs(-i), "ab".charAt(i), [3, 1, 2].sort().join("")); } catch (e) { log.push("native", e.stack); }
    try { log.push(JSON.parse(i === 4 ? "{" : "1")); } catch (e) { log.push("host", e.name); }
    boxed *= 1.25;
    log.push(bump(0.1), { k: i, d: boxed }.d, [i, boxed, "s"].length);
    run(() => boom(i + boxed));
    for (let j = 0; j < 20; j++) list[j & 7] = { p: j % 3 ? { q: j / 3 } : null };
  }
"#;
    let src = format!(
        r#"
"use strict";
function boom(x) {{ if (x === 3 || x > 5) throw new RangeError("boom " + x); return x; }}
function Ctor(v) {{ if (v < 0) throw new TypeError("ctor " + v); this.v = v; }}
const mk = () => [{{ p: null }}, {{ p: {{ q: 7 }} }}, null, boom, undefined, boom];
function wide(list) {{ {decls} {body} return log.join("\n") + ({sum}); }}
function narrow(list) {{ {body} return log.join("\n"); }}
console.log(wide(mk()));
console.log(narrow(mk()));
"#
    );
    verify_aot_parity("shared_exits", &src, 13);

    // Accessors that throw after their site is cached. The expected output is spelled out because
    // the interpreter currently misses the enclosing handler here.
    let src = format!(
        r#"
const traps = {{ get g() {{ throw new Error("get"); }}, set s(v) {{ throw new Error("set" + v); }} }};
function wide(o) {{
  {decls}
  let out = "";
  for (let i = 0; i < 3; i++) {{
    try {{ o.g; }} catch (e) {{ out += e.message; }}
    try {{ o.s = i; }} catch (e) {{ out += e.message; }}
  }}
  return out + ({sum});
}}
console.log(wide(traps));
"#
    );
    let dir = TempDir::new("cached_accessor_throw");
    let bin = dir.path().join("bin").with_extension(EXE_EXTENSION);
    let opts = CompileAotOptions { rt_lib_path: Some(ensure_aot_rt_lib()), ubsan: true, ..CompileAotOptions::default() };
    compile_aot_binary_with_emit(&compile_js(&src), &bin, &opts, &EmitOptions::default()).expect("AOT compile failed");
    for gc_stress in [false, true] {
        assert_eq!(run_aot_bin(&bin, gc_stress, None).0, "getset0getset1getset21326");
    }
}

#[test]
fn aot_machine_code_per_site_stays_small() {
    // L1-I and L2 misses, not instruction counts, limit large functions on CPUs without an L3, so
    // the code each call, property read, upvalue read and store adds is bounded here. Before these
    // were shared helper calls this statement took about 5 KB instead of about 1.1 KB (arm64).
    let text = |sites: usize| -> u64 {
        let (decls, sum) = wide_locals();
        let stmts = "s = o.m(s) + o.p + up; o.q = s; up = s;\n".repeat(sites);
        let ibc = compile_js(&format!(
            "let up = 1; up++; globalThis.f = function (o, s) {{ {decls} {stmts} return s + up + {sum}; }};"
        ));
        let opts = CompileAotOptions { no_cache: true, ..CompileAotOptions::default() };
        ibex_aot::measure_aot_object_text(&ibc, &opts, &EmitOptions::default())
            .expect("measure .text")
            .total_text_bytes
    };
    let per_stmt = (text(30) - text(10)) / 20;
    assert!(per_stmt < 2000, "{per_stmt} bytes of machine code per statement");
}

#[test]
fn aot_outlined_helpers_match_interpreter() {
    let (decls, sum) = wide_locals();
    let body = r#"
  let text = "";
  const put = (...vals) => { for (const v of vals) text += v + "|"; };
  for (let i = 0; i < 40; i++) {
    // A getter that reshapes its receiver between two reads of the same object.
    const o = { x: i, get g() { delete this.x; this.pad = 1; this.x = i * 2; return 1; } };
    put(o.g + o.x, o.x + o.g + o.x);
    // Closures that capture several doubles by value, created while the nursery fills up.
    const a = i / 3, b = i / 7, c = i + 0.5, d = "s" + i;
    fns[i & 7] = () => a + b + c + d;
    put(fns[i & 7](), fns[(i * 3) & 7]());
    // Non-number operands.
    put(true + i, null - i, undefined * 2, i + null, i % 3 === 0 ? -true : i / true, i + "x", "y" + i + null);
    // `.length` of everything that is not an array or string.
    put(new Float64Array(i & 3).length, { length: i, q: 1 }.length, { q: 1 }.length, fns.length, f9.length);
    put(new Nine(i, 1, 2, 3, 4, 5, 6, 7, 8).total, pt.add(i) + pt.add(1.5), pt.name, typeof pt.add, i in fns);
    const arr = [];
    arr.push({ i }); arr.push(i); arr.push(i / 3); arr[1] = null; arr[3] = i;
    put(JSON.stringify(arr), arr[0].i === i, arr[2] === i / 3, "s" + i === d, d === "s" + (i + 1));
  }
"#;
    let src = format!(
        r#"
"use strict";
function f9(a, b, c) {{ return a; }}
class Nine {{ constructor(a, b, c, d, e, f, g, h, i) {{ this.total = a + b + c + d + e + f + g + h + i; }} }}
class Pt {{ constructor(n) {{ this.n = n; }} add(k) {{ return this.n + k; }} get name() {{ return "pt" + this.n; }} }}
const fns = [f9, f9, f9, f9, f9, f9, f9, f9];
const pt = new Pt(2.25);
function wide(fns) {{ {decls} {body} return text + ({sum}); }}
function narrow(fns) {{ {body} return text; }}
console.log(wide(fns));
console.log(narrow(fns));
"#
    );
    verify_aot_parity("outlined_helpers", &src, 17);
}

#[test]
fn aot_store_slot_skips_repeat_barrier_and_preserves_gc_invariants() {
    // Exercises inline FLAG_REMEMBERED write-barrier elision in `aot_store_slot` across:
    // - repeated old->young stores to same & distinct inline slots of an already-remembered object
    // - clearing of FLAG_REMEMBERED across minor GC and compacting major GC
    // - global-object repeated young stores alongside mixed young->young, young->old, old->old writes
    // - GC stress, stepped fuel, and tight-heap memory pressure on both UBSan and -O2 binaries
    let src = r#"
"use strict";
function Leaf(a, b) { this.a = a; this.b = b; }
function Box(id) { this.id = id; this.p1 = null; this.p2 = null; this.p3 = null; }
function churn(n, seed) {
  let s = 0;
  for (let i = 0; i < n; i++) {
    const tmp = new Leaf(seed + i, (i * 3) & 255);
    s = (s + (tmp.b & 1)) | 0;
  }
  return s;
}
function storeOld(box, y1, y2, oldRef, tag) {
  const y3 = new Leaf(tag, tag + 3);
  box.p1 = y1;
  box.p2 = y2;
  box.p1 = y2;
  box.p2 = y3;
  box.p3 = oldRef;
  return y3;
}
function storeYoung(y, c1, c2) {
  y.p1 = c1;
  y.p2 = c2;
  return y.p1.a + y.p2.b;
}

const N = 64;
const oldBoxes = new Array(N);
for (let i = 0; i < N; i++) oldBoxes[i] = new Box(i);
let acc = churn(4000, 1);

globalThis.__globalBox = new Box(999);
let oldGarbage = [];
for (let round = 0; round < 8; round++) {
  // Retain medium-lived buffers across minor GCs so old-gen fills and triggers major GC compaction.
  const keep = new Array(256);
  for (let k = 0; k < 256; k++) keep[k] = new Array(256).fill(round + k);
  oldGarbage.push(keep);
  if (oldGarbage.length > 2) oldGarbage.shift();

  for (let i = 0; i < N; i++) {
    const b = oldBoxes[i];
    const y1 = new Leaf(round * 1000 + i, round + 1);
    const y2 = new Leaf(round * 2000 + i, round + 2);
    const y3 = storeOld(b, y1, y2, oldBoxes[(i + 1) & (N - 1)], round * 3000 + i);
    // Global object receiving repeated young stores across GC cycles.
    globalThis.__globalSlot = y1;
    globalThis.__globalSlot = y3;
    // Young->young and young->old writes (no barrier).
    const yb = new Box(i);
    acc = (acc + storeYoung(yb, y1, y2)) | 0;
    yb.p3 = b;
  }
  acc = (acc + churn(4000, round * 7)) | 0;
  for (let i = 0; i < N; i++) {
    const b = oldBoxes[i];
    acc = (acc + b.p1.a + b.p1.b + b.p2.a + b.p2.b + b.p3.id) | 0;
  }
  acc = (acc + globalThis.__globalSlot.a + globalThis.__globalBox.id) | 0;
}
console.log(acc);
"#;
    let c_src = verify_aot_parity("remembered_barrier", src, 23);
    let ibc = compile_js(src);
    let fid = find_fn_id(&ibc, "storeOld");
    assert!(
        extract_fn_body(&c_src, fid).contains("_hit = aot_store_slot(vm, cage, _off"),
        "expected storeOld to emit inline aot_store_slot on PIC_OWN_INLINE"
    );
    assert!(
        !c_src.contains(&format!("_fast_leaf_{fid}(")),
        "expected storeOld not to bypass aot_store_slot via fast_leaf"
    );

    // Run tight-heap pressure on both UBSan and -O2 binaries to force minor + compacting major GCs.
    let (exp, _) = run_interpreted(&ibc, false);
    let dir = TempDir::new("remembered_barrier_pressure");
    let rt = ensure_aot_rt_lib();
    for (tag, ubsan) in [("ubsan", true), ("opt", false)] {
        let bin = dir.path().join(format!("bin_pressure_{tag}")).with_extension(EXE_EXTENSION);
        compile_aot_binary_with_emit(
            &ibc,
            &bin,
            &CompileAotOptions {
                rt_lib_path: Some(rt.clone()),
                ubsan,
                ..CompileAotOptions::default()
            },
            &EmitOptions::default(),
        )
        .expect("AOT pressure compile failed");
        let out = Command::new(&bin)
            .args(["--max-heap-mb", "4", "--stats"])
            .output()
            .expect("failed to run pressure AOT binary");
        assert!(
            out.status.success(),
            "tight-heap AOT ({tag}) binary failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), exp, "{tag}: output mismatch");
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stat = |k: &str| -> u64 {
            stderr
                .split_whitespace()
                .find_map(|tok| tok.strip_prefix(k)?.parse().ok())
                .unwrap_or(0)
        };
        assert!(stat("minor_gcs=") >= 2, "{tag}: expected >=2 minor GCs in tight-heap run: {stderr}");
        assert!(stat("major_gcs=") > 0, "{tag}: expected major GCs in tight-heap run: {stderr}");
    }
}
