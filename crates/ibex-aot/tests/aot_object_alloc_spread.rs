//! AOT parity, CSE alias soundness, GC-stress, fuel-determinism, and UBSan tests for
//! pre-sized constructors, inline `PIC_ADD_INLINE` init chains, `CopyDataProperties`,
//! `Object.assign`, and `ObjectRest`.

use ibex_aot::{CompileAotOptions, compile_aot_binary};
use ibex_compile::{CompileOptions, compile_source};
use ibex_vm::{RunOutcome, Vm, VmConfig};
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
            "ibex-aot-obj-spread-{}-{tag}-{id}",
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

fn run_interpreted(ibc: &[u8], gc_stress: bool, lockdown: bool) -> (String, u64) {
    let mut vm = Vm::new(VmConfig {
        lockdown,
        ..VmConfig::default()
    })
    .unwrap();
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
    (buf.lock().unwrap().trim().to_owned(), vm.fuel_spent())
}

fn run_step_fuel_interp(ibc: &[u8], slice: u64, lockdown: bool) -> (String, u64) {
    let mut vm = Vm::new(VmConfig {
        fuel_budget: slice,
        lockdown,
        ..VmConfig::default()
    })
    .unwrap();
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

fn run_aot_bin(bin: &Path, gc_stress: bool, step_fuel: Option<u64>, lockdown: bool) -> (String, u64) {
    let mut cmd = Command::new(bin);
    cmd.arg("--print-fuel");
    if !lockdown {
        cmd.arg("--no-lockdown");
    }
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
        .find_map(|l| l.strip_prefix("fuel_spent=").and_then(|v| v.trim().parse::<u64>().ok()))
        .unwrap_or_else(|| panic!("missing fuel_spent= in stderr: {stderr}"));
    (String::from_utf8_lossy(&out.stdout).trim().to_owned(), fuel)
}

#[test]
fn aot_ctor_presize_cse_aliasing_spread_assign_rest_ubsan_and_fuel_parity() {
    let src = r#"
function Ctor20(v) {
    this.a0 = v; this.a1 = v + 1; this.a2 = v + 2; this.a3 = v + 3;
    this.a4 = v + 4; this.a5 = v + 5; this.a6 = v + 6; this.a7 = v + 7;
    this.a8 = v + 8; this.a9 = v + 9; this.a10 = v + 10; this.a11 = v + 11;
    this.a12 = v + 12; this.a13 = v + 13; this.a14 = v + 14; this.a15 = v + 15;
    this.a16 = v + 16; this.a17 = v + 17; this.a18 = v + 18; this.a19 = v + 19;
}

// Explicit AOT CSE aliasing check: `alias` and `o` refer to the same object while
// `PIC_ADD_INLINE` transitions `o`'s shape in a `NewObject` factory.
function aliasInitCheck(x) {
    const o = {};
    const alias = o;
    o.p0 = x;
    const before = alias.p1;
    o.p1 = x + 10;
    const after = alias.p1;
    o.p2 = x + 20;
    alias.p3 = x + 30;
    return (before === undefined ? 1 : 0) + after + o.p3;
}

let sum = 0;
for (let i = 0; i < 40; i++) {
    const n = new Ctor20(i);
    const sp = { ...n, a0: i * 2 };
    const asEmpty = Object.assign({}, n);
    const asMerge = Object.assign({ a0: -1, pre: 3 }, n);
    const { a0, a1, a2, a3, ...rest16 } = n;
    sum += sp.a19 + asEmpty.a18 + asMerge.pre + asMerge.a0 + rest16.a19 + a0 + a1 + a2 + a3 + aliasInitCheck(i);
}

// __proto__ isolation between spread and Object.assign in AOT.
const customProto = { tag: 55 };
const protoSrc = {};
Object.defineProperty(protoSrc, "__proto__", {
    value: customProto,
    enumerable: true,
    writable: true,
    configurable: true,
});
protoSrc.v = 9;
let protoOk = true;
for (let i = 0; i < 6; i++) {
    const sp = { ...protoSrc };
    const asObj = Object.assign({}, protoSrc);
    if (Object.getPrototypeOf(sp) !== Object.prototype) protoOk = false;
    if (Object.getOwnPropertyDescriptor(sp, "__proto__").value !== customProto) protoOk = false;
    if (Object.getPrototypeOf(asObj) !== customProto || asObj.tag !== 55) protoOk = false;
}

// Array-index key order and setter vs CreateDataProperty.
const idxSrc = { b: 1, "2": 2, "0": 3, a: 4, "10": 5 };
const spIdx = { ...idxSrc };
const asIdx = Object.assign({}, idxSrc);
let setHit = 0;
const setterTarget = { set a(v) { setHit += v; } };
Object.assign(setterTarget, idxSrc);

// Object.prototype setter invalidation after warming assign_cache.
const warm = { k0: 1, k1: 2, k2: 3, k3: 4, k4: 5, k5: 6, k6: 7, k7: 8, k8: 9, k9: 10 };
for (let i = 0; i < 5; i++) Object.assign({}, warm);
let protoSetterHit = 0;
Object.defineProperty(Object.prototype, "k4", {
    set(v) { protoSetterHit += v; },
    configurable: true,
});
const aAfter = Object.assign({}, warm);
const sAfter = { ...warm };
delete Object.prototype.k4;

print([
    sum,
    protoOk,
    Object.keys(spIdx).join(":"),
    Object.keys(asIdx).join(":"),
    setHit,
    protoSetterHit,
    Object.prototype.hasOwnProperty.call(aAfter, "k4"),
    sAfter.k4,
].join(","));
"#;

    let ibc = compile_js(src);
    let (interp_out, interp_fuel) = run_interpreted(&ibc, false, false);
    let (interp_gc_out, interp_gc_fuel) = run_interpreted(&ibc, true, false);
    let (interp_step_out, interp_step_fuel) = run_step_fuel_interp(&ibc, 61, false);
    assert_eq!(interp_gc_out, interp_out, "interp gc_stress mismatch");
    assert_eq!(interp_step_out, interp_out, "interp step_fuel mismatch");
    assert_eq!(interp_step_fuel, interp_fuel, "interp step_fuel fuel mismatch");

    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("all");
    for ubsan in [false, true] {
        let bin = dir
            .path()
            .join(if ubsan { "obj_ubsan" } else { "obj_o2" })
            .with_extension(EXE_EXTENSION);
        compile_aot_binary(
            &ibc,
            &bin,
            &CompileAotOptions {
                rt_lib_path: Some(rt.clone()),
                ubsan,
                ..Default::default()
            },
        )
        .expect("compile_aot_binary failed");

        let (aot_out, aot_fuel) = run_aot_bin(&bin, false, None, false);
        assert_eq!(aot_out, interp_out, "aot ubsan={ubsan} output mismatch");
        assert_eq!(aot_fuel, interp_fuel, "aot ubsan={ubsan} fuel mismatch");

        let (aot_gc_out, aot_gc_fuel) = run_aot_bin(&bin, true, None, false);
        assert_eq!(aot_gc_out, interp_out, "aot ubsan={ubsan} gc_stress output mismatch");
        assert_eq!(aot_gc_fuel, interp_gc_fuel, "aot ubsan={ubsan} gc_stress fuel mismatch");

        let (aot_step_out, aot_step_fuel) = run_aot_bin(&bin, false, Some(61), false);
        assert_eq!(aot_step_out, interp_out, "aot ubsan={ubsan} step_fuel output mismatch");
        assert_eq!(aot_step_fuel, interp_fuel, "aot ubsan={ubsan} step_fuel fuel mismatch");
    }
}

#[test]
fn aot_fast_ctor_array_and_rollback_alloc_parity_guards_oom() {
    // Exercises zero-arg built-in `new Array()` / `Array()` and numeric `NewArrayWithBuffer`
    // (`[]`, `[1, 2.5]`) in fast_ctor and fast_leaf, plus nursery rollback on late bailout,
    // non-dict late global transition, dict-shaped global `mega_get` own-data hits (after delete
    // and >160 extra globals), lexical shadowing, global Array replacement, global getter
    // redefinition, deleted global, exact fuel parity, GC stress, UBSan, and OOM containment.
    let src = r#"
class Bag {
  constructor(tag) {
    this.tag = tag;
    this.a = new Array();
    this.b = Array();
    this.c = [];
    this.d = [1, 2.5];
    this.m = {};
    this.m.k = tag + 1;
  }
}
function LateBail(x) {
  this.items = new Array();
  this.extra = [];
  this.val = x + 1;
}
function makeLeafRow() { return []; }
function makeLeafArray() { return new Array(); }

let out = [];
// 1. Warm & run fast_ctor + fast_leaf allocations (including boxed doubles and overflow globals).
let acc = 0;
for (let i = 0; i < 32; i++) {
  let b = new Bag(i + 0.25);
  b.a.push(i);
  b.b.push(i + 1);
  b.c.push(i + 2);
  let r1 = makeLeafRow();
  let r2 = makeLeafArray();
  acc += b.a[0] + b.b[0] + b.c[0] + b.d[1] + b.m.k + r1.length + r2.length;
}
out.push(acc);

// 2. Non-dict global shape transition (late global property addition) re-warms monomorphic PIC.
globalThis.lateAddedProp = 123;
let bLate = new Bag(2);
let bLate2 = new Bag(4);
out.push(bLate.tag + ":" + bLate2.tag + ":" + Array.isArray(bLate2.a));

// 3. Dict-shaped global (delete + >160 extra globals) hits own-data mega_get in fast_ctor/leaf.
globalThis.tmpDel = 1;
delete globalThis.tmpDel;
for (let k = 0; k < 180; k++) globalThis["extra_g_" + k] = k;
let dictAcc = 0;
for (let i = 0; i < 16; i++) {
  let bd = new Bag(i);
  dictAcc += bd.a.length + bd.b.length + bd.c.length + bd.d.length + makeLeafArray().length + bd.tag;
}
out.push(dictAcc);

// 4. Late bailout inside fast_ctor (string addition + prototype setter) must roll back nursery
//    allocations cleanly with zero duplicate side effects.
let setHits = 0;
for (let i = 0; i < 8; i++) new LateBail(i);
let lbStr = new LateBail("hi");
out.push(lbStr.val + ":" + Array.isArray(lbStr.items) + ":" + Array.isArray(lbStr.extra));
Object.defineProperty(LateBail.prototype, "val", {
  set(v) { setHits++; this._v = v * 2; },
  get() { return this._v; },
  configurable: true,
});
let lbSet = new LateBail(10);
out.push(lbSet.val + ":" + setHits + ":" + Array.isArray(lbSet.items));

// 5. Lexical shadowing of Array must invoke the shadowing constructor.
function makeShadowed() {
  function Array() { this.shadowed = 99; }
  return function ShadowBag() { this.elms = new Array(); };
}
let ShadowBag = makeShadowed();
out.push(new ShadowBag().elms.shadowed);

// 6. Global replacement of Array must bail and call the replacement.
const OrigArray = globalThis.Array;
let repCalls = 0;
globalThis.Array = function FakeArray() { repCalls++; return { fake: repCalls }; };
let bRep = new Bag(5);
out.push(bRep.a.fake + ":" + bRep.b.fake + ":" + OrigArray.isArray(bRep.c) + ":" + repCalls);

// 7. Global Array redefined as an accessor getter (on dict global) must bail and invoke getter.
let getHits = 0;
Object.defineProperty(globalThis, "Array", {
  configurable: true,
  get() { getHits++; return OrigArray; },
});
let bGet = new Bag(7);
out.push(OrigArray.isArray(bGet.a) + ":" + OrigArray.isArray(bGet.b) + ":" + getHits);

// 8. Deleted global Array must bail and throw ReferenceError; inherited getter on
//    Object.prototype must bail and invoke the prototype getter; restoring resumes dict mega_get.
delete globalThis.Array;
let delErr = "none";
try { new Bag(1); } catch (e) { delErr = e.name; }
let protoGetHits = 0;
Object.defineProperty(Object.prototype, "Array", {
  configurable: true,
  get() { protoGetHits++; return OrigArray; },
});
let bProto = new Bag(8);
delete Object.prototype.Array;
globalThis.Array = OrigArray;
let bOk = new Bag(3);
let bOk2 = new Bag(6);
out.push(delErr + ":" + OrigArray.isArray(bProto.a) + ":" + protoGetHits + ":" + OrigArray.isArray(bOk.a) + ":" + OrigArray.isArray(bOk2.a) + ":" + bOk.d[0]);

print(out.join("|"));
"#;

    let ibc = compile_js(src);
    let c_src = ibex_aot::emit_c_module(&ibc).expect("emit_c_module failed");
    let extract_helper_body = |prefix: &str| -> String {
        let start = c_src
            .find(prefix)
            .unwrap_or_else(|| panic!("missing emitted helper matching {prefix}"));
        let rest = &c_src[start..];
        let end = rest.find("#undef FL_BAIL").expect("missing #undef FL_BAIL");
        rest[..end].to_owned()
    };
    let view = ibex_bc::verify_module_header(&ibc).expect("verify");
    let find_fn = |name: &str| -> u32 {
        (0..view.header.num_functions)
            .find(|&id| {
                let meta = view.function_meta(id).unwrap();
                view.string_entry(meta.name_str)
                    .is_some_and(|se| !se.is_two_byte && se.raw == name.as_bytes())
            })
            .unwrap_or_else(|| panic!("function {name} not found"))
    };
    let bag_body = extract_helper_body(&format!("int ibex_aot_fast_ctor_{}(", find_fn("Bag")));
    assert!(
        bag_body.contains("vm->array_ctor")
            && bag_body.contains("inline_try_array_ctor_fast(vm, cage, NULL, 0u, &r")
            && bag_body.contains("inline_new_array_buf_fast(vm, cage, ")
            && bag_body.contains("vm->mega_get["),
        "expected rollback-safe array alloc + dict mega_get inside Bag fast_ctor body:\n{bag_body}"
    );
    let leaf_row_body =
        extract_helper_body(&format!("int ibex_aot_fast_leaf_{}(", find_fn("makeLeafRow")));
    assert!(
        leaf_row_body.contains("inline_new_array_buf_fast(vm, cage, "),
        "expected inline_new_array_buf_fast inside makeLeafRow fast_leaf body"
    );
    let leaf_arr_body =
        extract_helper_body(&format!("int ibex_aot_fast_leaf_{}(", find_fn("makeLeafArray")));
    assert!(
        leaf_arr_body.contains("inline_try_array_ctor_fast(vm, cage, NULL, 0u, &r"),
        "expected inline_try_array_ctor_fast inside makeLeafArray fast_leaf body"
    );

    let (interp_out, interp_fuel) = run_interpreted(&ibc, false, false);
    let (interp_gc_out, interp_gc_fuel) = run_interpreted(&ibc, true, false);
    let (interp_step_out, interp_step_fuel) = run_step_fuel_interp(&ibc, 11, false);
    assert_eq!(interp_gc_out, interp_out, "interp gc_stress mismatch");
    assert_eq!(interp_step_out, interp_out, "interp step_fuel mismatch");
    assert_eq!(interp_step_fuel, interp_fuel, "interp step_fuel fuel mismatch");

    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("fast_ctor_array_rollback");
    for ubsan in [false, true] {
        let bin = dir
            .path()
            .join(if ubsan { "arr_ubsan" } else { "arr_o2" })
            .with_extension(EXE_EXTENSION);
        compile_aot_binary(
            &ibc,
            &bin,
            &CompileAotOptions {
                rt_lib_path: Some(rt.clone()),
                ubsan,
                ..Default::default()
            },
        )
        .expect("compile_aot_binary failed");

        let (aot_out, aot_fuel) = run_aot_bin(&bin, false, None, false);
        assert_eq!(aot_out, interp_out, "aot ubsan={ubsan} output mismatch");
        assert_eq!(aot_fuel, interp_fuel, "aot ubsan={ubsan} fuel mismatch");

        let (aot_gc_out, aot_gc_fuel) = run_aot_bin(&bin, true, None, false);
        assert_eq!(aot_gc_out, interp_out, "aot ubsan={ubsan} gc_stress output mismatch");
        assert_eq!(aot_gc_fuel, interp_gc_fuel, "aot ubsan={ubsan} gc_stress fuel mismatch");

        let (aot_step_out, aot_step_fuel) = run_aot_bin(&bin, false, Some(11), false);
        assert_eq!(aot_step_out, interp_out, "aot ubsan={ubsan} step_fuel output mismatch");
        assert_eq!(aot_step_fuel, interp_fuel, "aot ubsan={ubsan} step_fuel fuel mismatch");
    }

    // 9. Tight-heap OOM containment: allocating inside fast_ctor under a small heap cap must bail
    //    to the slow path and exit cleanly with code 1 + OOM diagnostic (never crash or UB).
    let oom_src = r#"
function Node(i) { this.i = i; this.elms = new Array(); this.buf = [1, 2]; }
let keep = [];
for (let i = 0; i < 200000; i++) keep.push(new Node(i));
print(keep.length);
"#;
    let oom_ibc = compile_js(oom_src);
    let oom_bin = dir.path().join("arr_oom_ub").with_extension(EXE_EXTENSION);
    compile_aot_binary(
        &oom_ibc,
        &oom_bin,
        &CompileAotOptions {
            rt_lib_path: Some(rt),
            ubsan: true,
            ..Default::default()
        },
    )
    .expect("OOM AOT UBSan compile failed");
    let oom_out = Command::new(&oom_bin)
        .args(["--max-heap-mb", "4"])
        .output()
        .expect("run OOM AOT bin");
    let stderr = String::from_utf8_lossy(&oom_out.stderr);
    assert_eq!(
        oom_out.status.code(),
        Some(1),
        "expected exit code 1 on OOM, got {:?}; stderr: {stderr}",
        oom_out.status
    );
    assert!(
        stderr.contains("ibex3-aot: out of memory"),
        "expected explicit OOM diagnostic in stderr, got: {stderr}"
    );
    assert!(
        !stderr.contains("runtime error:"),
        "UBSan error during fast_ctor OOM: {stderr}"
    );
}
