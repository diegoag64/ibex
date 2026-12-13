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
