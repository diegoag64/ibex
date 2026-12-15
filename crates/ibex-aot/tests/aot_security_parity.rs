//! AOT security parity tests: verifies `ibex-aot` enforces the exact same freeze, seal,
//! non-extensibility, and cell-tag invariants as the interpreter across `PutByVal`,
//! `ArrayPush`, `PutOwnBySlot`, `LoadCell`, and `StoreCell`.

use ibex_aot::CompileAotOptions;
use ibex_compile::{CompileOptions, compile_source};
use ibex_vm::{ConsoleLevel, HostConsole, HostEnv, Vm, VmConfig};
use std::env::consts::EXE_EXTENSION;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};

fn ensure_aot_rt_lib() -> PathBuf {
    static RT_LIB: OnceLock<PathBuf> = OnceLock::new();
    RT_LIB
        .get_or_init(|| {
            let ws_root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap();
            let status = Command::new("cargo")
                .args(["build", "-p", "ibex-aot-rt", "--release"])
                .current_dir(ws_root)
                .status()
                .expect("failed to build ibex-aot-rt");
            assert!(status.success(), "cargo build -p ibex-aot-rt --release failed");
            let lib = ws_root
                .join("target/release")
                .join(ibex_aot::AOT_RT_LIB_NAME);
            assert!(lib.is_file(), "missing {}", lib.display());
            lib
        })
        .clone()
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "ibex_aot_sec_{}_{}",
            tag,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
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

fn run_interpreted(ibc: &[u8]) -> String {
    let logs = Arc::new(Mutex::new(Vec::<String>::new()));
    let logs_cb = logs.clone();
    let cfg = VmConfig {
        host_env: HostEnv {
            console: Some(HostConsole::new(move |lvl, msg| {
                if lvl == ConsoleLevel::Log {
                    logs_cb.lock().unwrap().push(msg.to_owned());
                }
            })),
            ..HostEnv::default()
        },
        ..VmConfig::default()
    };
    let mut vm = Vm::new(cfg).unwrap();
    vm.run_module(ibc.to_vec()).unwrap();
    logs.lock().unwrap().join("\n")
}

#[test]
fn aot_freeze_seal_array_push_put_by_val_and_cell_guards_match_interpreter() {
    let dir = TempDir::new("freeze_parity");
    let rt = ensure_aot_rt_lib();
    let src = r#"
function testFrozenDoubleArr() {
  const a = [1, 2, 3];
  Object.freeze(a);
  let putErr = "none";
  let pushErr = "none";
  try { a[0] = 99; } catch (e) { putErr = e.name; }
  try { a.push(4); } catch (e) { pushErr = e.name; }
  return putErr + ":" + pushErr + ":" + a.join(",");
}

function testFrozenValArr() {
  const a = ["x", "y"];
  Object.freeze(a);
  let putErr = "none";
  let pushErr = "none";
  try { a[1] = "z"; } catch (e) { putErr = e.name; }
  try { a.push("w"); } catch (e) { pushErr = e.name; }
  return putErr + ":" + pushErr + ":" + a.join(",");
}

function testSealedArr() {
  const a = [10, 20];
  Object.seal(a);
  a[0] = 11;
  let pushErr = "none";
  let extendErr = "none";
  try { a.push(30); } catch (e) { pushErr = e.name; }
  try { a[2] = 30; } catch (e) { extendErr = e.name; }
  return pushErr + ":" + extendErr + ":" + a.length + ":" + a.join(",");
}

function testCellRoundTrip() {
  let acc = 10;
  const inc = (d) => { acc += d; return acc; };
  return inc(5) + inc(7);
}

console.log([
  testFrozenDoubleArr(),
  testFrozenValArr(),
  testSealedArr(),
  testCellRoundTrip(),
].join("|"));
"#;
    let ibc = compile_source(src, &CompileOptions::default()).unwrap();
    let c_src = ibex_aot::emit_c_module(&ibc).unwrap();
    assert!(
        c_src.contains("FLAG_FROZEN") && c_src.contains("PTAG_CELL"),
        "expected FLAG_FROZEN guard and PTAG_CELL allocation in emitted AOT C"
    );
    assert!(
        !c_src.contains("return DISPATCH_VERIFY_ERR"),
        "verified LoadCell/StoreCell fast paths should not emit redundant per-access DISPATCH_VERIFY_ERR returns"
    );
    let interp_out = run_interpreted(&ibc);
    assert_eq!(
        interp_out,
        "TypeError:TypeError:1,2,3|TypeError:TypeError:x,y|TypeError:TypeError:2:11,20|37"
    );

    let bin = dir
        .path()
        .join("freeze_parity_bin")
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
    assert!(
        out.status.success(),
        "AOT binary failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), interp_out);
}

#[test]
fn aot_backward_exception_handler_charges_fuel_and_terminates() {
    use ibex_bc::{Emitter, ExceptionHandler, FuncBuild, ModuleBuilder, Opcode};

    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("backward_exc");

    let mut mb = ModuleBuilder::new();
    let s_main = mb.intern_string("main");
    let mut em = Emitter::new();
    em.emit_u8(Opcode::LoadUndef, 0);
    em.emit_u8(Opcode::Throw, 0);
    let code = em.finish();
    let code_len = code.len() as u32;
    let fid = mb.add_function(FuncBuild {
        name_str: s_main,
        num_regs: 2,
        num_params: 0,
        num_ics: 0,
        num_upvalues: 0,
        flags: 0,
        code,
        handlers: vec![ExceptionHandler {
            try_start: 0,
            try_end: code_len,
            handler_pc: 0,
            exc_reg: 1,
            pad: 0,
        }],
    });
    mb.set_entry(fid as u32);
    let ibc = mb.finish();

    let c_src = ibex_aot::emit_c_module(&ibc).unwrap();
    assert!(
        c_src.contains("L_aot_throw") && c_src.contains("ibex_slow_budget"),
        "expected AOT exception handler dispatch to enforce fuel budget check"
    );

    let bin = dir
        .path()
        .join("backward_exc_bin")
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
    let out = Command::new(&bin)
        .args(["--fuel", "200"])
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "AOT binary must terminate with non-zero status on fuel exhaustion"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("fuel") || stderr.contains("budget") || stderr.contains("Budget"),
        "expected budget exhaustion error from AOT binary, got stderr: {stderr}"
    );
}

#[test]
fn aot_rejects_forged_cell_bytecode_and_passes_ubsan_gc_stress_cell_writes() {
    use ibex_bc::{Emitter, FuncBuild, ModuleBuilder, Opcode};

    // 1. Forged .ibc with non-cell LoadCell / StoreCell MUST be rejected by emit_c_module.
    for is_store in [false, true] {
        let mut mb = ModuleBuilder::new();
        let s_main = mb.intern_string("main");
        let mut em = Emitter::new();
        em.emit_u8_i8(Opcode::LoadI8, 0, 8);
        if is_store {
            em.emit_u8_u8(Opcode::StoreCell, 0, 0);
            em.emit0(Opcode::RetUndef);
        } else {
            em.emit_u8_u8(Opcode::LoadCell, 1, 0);
            em.emit_u8(Opcode::Ret, 1);
        }
        let fid = mb.add_function(FuncBuild {
            name_str: s_main,
            num_regs: 2,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: em.finish(),
            handlers: vec![],
        });
        mb.set_entry(fid as u32);
        let ibc = mb.finish();
        assert!(
            ibex_aot::emit_c_module(&ibc).is_err(),
            "ibex-aot must reject forged non-cell LoadCell/StoreCell before C emission"
        );
    }

    // 2. Heavy LoadCell/StoreCell across nursery & old-gen cells (SMIs, BoxedDoubles, objects,
    //    strings) in a >96-function module (`use_ool_helpers = true`) under UBSan + both normal
    //    GC and `IBEX_GC_STRESS=1` MUST exercise the inline write-barrier prefilter and match
    //    the interpreter exactly.
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("cell_ubsan_gc");
    let mut src = String::from(
        "let counter = 0;\nlet acc = 0.5;\nlet lastObj = { v: 0 };\nlet lastStr = \"init\";\n",
    );
    for i in 0..100 {
        src.push_str(&format!("function pad{i}(x) {{ return x + {i}; }}\n"));
    }
    src.push_str(
        r#"
function step(i) {
  counter = counter + 1;
  acc = acc + 0.25 + (i & 3) * 0.125;
  if ((i & 7) === 0) {
    lastObj = { v: counter, s: lastStr, p: pad0(i) + pad1(i) };
    lastStr = "k" + counter;
  } else if ((i & 7) === 3) {
    lastObj = { v: counter + 10, s: lastStr, p: pad2(i) };
    lastStr = "m" + counter;
  }
  return counter + acc + lastObj.v;
}

let total = 0;
for (let i = 0; i < 600; i++) {
  total += step(i);
}
console.log(counter + ":" + acc + ":" + lastObj.v + ":" + lastStr + ":" + Math.round(total));
"#,
    );
    let ibc = compile_source(&src, &CompileOptions::default()).unwrap();
    let c_src = ibex_aot::emit_c_module(&ibc).unwrap();
    assert!(c_src.contains("ibex_aot_store_slot(vm, cage, (uint32_t)r"), "expected StoreCell to use the shared slot store");
    assert!(
        !c_src.contains("_ool_store_cell"),
        "removed _ool_store_cell helper should not appear in emitted AOT C"
    );
    let interp_out = run_interpreted(&ibc);
    let bin = dir
        .path()
        .join("cell_ubsan_gc_bin")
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
    for gc_stress in [false, true] {
        let mut cmd = Command::new(&bin);
        if gc_stress {
            cmd.env("IBEX_GC_STRESS", "1");
        }
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "AOT UBSan (gc_stress={gc_stress}) cell binary failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), interp_out);
    }
}

#[test]
fn aot_typed_loop_canonicalizes_noncanonical_nan_stores_in_f64_and_packed_double() {
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("typed_nan_canon");
    // Exercise non-canonical NaN payloads above FIRST_TAG_BITS (0xfff90000_00000000):
    // 0xfff98000_00000001 (ETAG_UNDEFINED) and 0xfffe0000_00000000 (PTAG_OBJECT),
    // plus Float32Array quiet-NaN payloads (0xffffffff / 0xffc00001) widened to f64
    // across all three 64-bit store emitters:
    // 1. uniform chunked loop (`Float64Array -> Float64Array` / `PackedDouble`),
    // 2. mixed-pair chunked loop (`Float32Array -> Float64Array` / `PackedDouble`),
    // 3. per-iteration fallback (3-array loop `copyThree`).
    let src = r#"
function copyPair(dst, src, n) {
  for (let i = 0; i < n; i++) dst[i] = src[i];
}
function copyThree(dst, src, idx, n) {
  let s = 0;
  for (let i = 0; i < n; i++) {
    dst[i] = src[i];
    s += idx[i];
  }
  return s;
}
function hexF64(arr, count) {
  const u32 = new Uint32Array(arr.buffer);
  let out = "";
  for (let i = 0; i < count; i++) {
    out += u32[i * 2 + 1].toString(16) + ":" + u32[i * 2].toString(16) + ",";
  }
  return out;
}

const src = new Float64Array(8);
const srcU32 = new Uint32Array(src.buffer);
srcU32[0] = 0x00000001; srcU32[1] = 0xfff98000; // ETAG_UNDEFINED payload
srcU32[2] = 0x00000000; srcU32[3] = 0xfffe0000; // PTAG_OBJECT payload
srcU32[4] = 0x00000005; srcU32[5] = 0xfff98000;
srcU32[6] = 0x00000007; srcU32[7] = 0xfffe0000;
src[4] = 1.5; src[5] = -0.0; src[6] = 2.25; src[7] = -3.5;

// 1. Uniform chunked path: Float64Array -> Float64Array & Float64Array -> PackedDouble
const dstF64 = new Float64Array(8);
copyPair(dstF64, src, 8);
const packed = [0.5, 1.5, 2.5, 3.5, 4.5, 5.5, 6.5, 7.5];
copyPair(packed, src, 8);
let pTypes = "";
for (let i = 0; i < 8; i++) {
  const v = packed[i];
  pTypes += (typeof v) + ":" + (Number.isNaN(v) ? "NaN" : (Object.is(v, -0) ? "-0" : v)) + ",";
}
// Exercise raw-bit PackedDouble consumer (`Array.prototype.sort` `read_sort_elem`):
// without canonicalization, 0xfff98000.../0xfffe0000... would surface as non-number tags.
let nonNumInSort = 0;
packed.sort((a, b) => {
  if (typeof a !== "number" || typeof b !== "number") nonNumInSort++;
  return 0;
});

// 2. Mixed-pair chunked path (arr_regs.len() == 2): Float32Array -> Float64Array & PackedDouble
const f32 = new Float32Array(8);
const f32U32 = new Uint32Array(f32.buffer);
f32U32[0] = 0xffffffff; f32U32[1] = 0xffc00001;
f32U32[2] = 0xfff80001; f32U32[3] = 0xffc00007;
f32[4] = 1.5; f32[5] = -0.0; f32[6] = 2.25; f32[7] = -3.5;
const dstMixPair = new Float64Array(8);
copyPair(dstMixPair, f32, 8);
const packedF32 = [0.5, 1.5, 2.5, 3.5, 4.5, 5.5, 6.5, 7.5];
copyPair(packedF32, f32, 8);
let pF32 = "";
for (let i = 0; i < 6; i++) {
  const v = packedF32[i];
  pF32 += (typeof v) + ":" + (Number.isNaN(v) ? "NaN" : (Object.is(v, -0) ? "-0" : v)) + ",";
}
packedF32.sort((a, b) => {
  if (typeof a !== "number" || typeof b !== "number") nonNumInSort++;
  return 0;
});

// 3. Per-iteration fallback path (arr_regs.len() == 3)
const dstThree = new Float64Array(8);
const idx = new Int32Array([1, 2, 3, 4, 5, 6, 7, 8]);
const sum = copyThree(dstThree, src, idx, 8);

console.log([
  hexF64(dstF64, 8),
  pTypes,
  hexF64(dstMixPair, 6),
  pF32,
  hexF64(dstThree, 6),
  sum,
  nonNumInSort,
].join("|"));
"#;
    let ibc = compile_source(src, &CompileOptions::default()).unwrap();
    // Pin emitter selection so future loop-detector changes cannot silently bypass these 3 paths.
    let c_src = ibex_aot::emit_c_module(&ibc).unwrap();
    assert!(
        c_src.contains("switch (_utk)")
            && c_src.contains("switch (_mpair)")
            && c_src.contains("uint64_t _dv = f64_to_u64(_d")
            && c_src.contains("uint64_t _tv = f64_to_u64(_d"),
        "expected uniform, mixed-pair, and per-iteration typed-loop canonicalized 64-bit stores in emitted C"
    );
    let interp_out = run_interpreted(&ibc);
    // Verify interpreter canonicalized all four leading NaNs to 7ff80000:0, preserved -0.0,
    // and observed zero non-number values inside Array.prototype.sort.
    assert!(
        interp_out.starts_with("7ff80000:0,7ff80000:0,7ff80000:0,7ff80000:0,"),
        "unexpected interpreter output: {interp_out}"
    );
    assert!(
        interp_out.contains("number:-0,") && interp_out.ends_with("|0"),
        "expected -0.0 preservation and 0 non-number sort elements: {interp_out}"
    );
    for ubsan in [false, true] {
        let bin = dir
            .path()
            .join(if ubsan { "typed_nan_canon_ubsan" } else { "typed_nan_canon_o2" })
            .with_extension(EXE_EXTENSION);
        ibex_aot::compile_aot_binary(
            &ibc,
            &bin,
            &CompileAotOptions {
                rt_lib_path: Some(rt.clone()),
                ubsan,
                ..Default::default()
            },
        )
        .unwrap();
        let out = Command::new(&bin).output().unwrap();
        assert!(
            out.status.success(),
            "AOT (ubsan={ubsan}) binary failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), interp_out);
    }
}

#[test]
fn aot_typed_loop_counter_store_and_negative_zero_parity() {
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("typed_counter_store");
    let src = r#"
function fillRamp(a, n) {
  for (let i = 0; i < n; i++) a[i] = i;
}
function fillRampMixed(dst, src, n) {
  let s = 0;
  for (let i = 0; i < n; i++) {
    dst[i] = i;
    s += src[i];
  }
  return s;
}
function negZeroRecip(a, n) {
  for (let i = -0; i < n; i++) a[i] = 1 / i;
}
function negZeroStore(a, n) {
  for (let i = -0; i < n; i++) a[i] = i;
}

const f64 = new Float64Array(8);
fillRamp(f64, 8);
const i32 = new Int32Array(8);
fillRamp(i32, 8);
const f32 = new Float32Array(8);
fillRamp(f32, 8);
const u8 = new Uint8Array(8);
fillRamp(u8, 8);
const u8c = new Uint8ClampedArray(8);
fillRamp(u8c, 8);
const packed = [0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5, 0.5];
fillRamp(packed, 8);

const mixDst = new Float64Array(8);
const mixSrc = new Int32Array([10, 20, 30, 40, 50, 60, 70, 80]);
const mixSum = fillRampMixed(mixDst, mixSrc, 8);

const nzRec = new Float64Array(4);
negZeroRecip(nzRec, 4);
const nzSt = new Float64Array(4);
negZeroStore(nzSt, 4);

console.log([
  Array.from(f64).join(","),
  Array.from(i32).join(","),
  Array.from(f32).join(","),
  Array.from(u8).join(","),
  Array.from(u8c).join(","),
  packed.join(","),
  Array.from(mixDst).join(","),
  mixSum,
  nzRec[0] === -Infinity,
  nzRec[1],
  Object.is(nzSt[0], -0),
  nzSt[1],
].join("|"));
"#;
    let ibc = compile_source(src, &CompileOptions::default()).unwrap();
    let interp_out = run_interpreted(&ibc);
    assert_eq!(
        interp_out,
        "0,1,2,3,4,5,6,7|0,1,2,3,4,5,6,7|0,1,2,3,4,5,6,7|0,1,2,3,4,5,6,7|0,1,2,3,4,5,6,7|0,1,2,3,4,5,6,7|0,1,2,3,4,5,6,7|360|true|1|true|1"
    );
    for ubsan in [false, true] {
        let bin = dir
            .path()
            .join(if ubsan { "counter_ubsan" } else { "counter_o2" })
            .with_extension(EXE_EXTENSION);
        ibex_aot::compile_aot_binary(
            &ibc,
            &bin,
            &CompileAotOptions {
                rt_lib_path: Some(rt.clone()),
                ubsan,
                ..Default::default()
            },
        )
        .unwrap();
        // A one-unit step pauses inside the chunk and resumes from the spilled counter.
        for args in [&[][..], &["--step-fuel", "1"], &["--step-fuel", "3"]] {
            let out = Command::new(&bin).args(args).output().unwrap();
            assert!(
                out.status.success(),
                "AOT (ubsan={ubsan}, {args:?}) failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(
                String::from_utf8_lossy(&out.stdout).trim(),
                interp_out,
                "AOT (ubsan={ubsan}, {args:?}) mismatch on counter store / -0.0"
            );
        }
    }
}

#[test]
fn aot_typed_loop_counter_and_bound_registers_match_interpreter() {
    use ibex_bc::{Emitter, FuncBuild, ModuleBuilder, Opcode};

    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("typed_loop_registers");

    // Math.abs reads the counter register directly as its argument.
    let ibc_math_arg = {
        let mut mb = ModuleBuilder::new();
        let s_main = mb.intern_string("main");
        let s_math = mb.intern_string("Math") as u16;
        let s_abs = mb.intern_string("abs") as u16;
        let s_console = mb.intern_string("console") as u16;
        let s_log = mb.intern_string("log") as u16;
        let mut em = Emitter::new();
        em.emit_u8_u16(Opcode::NewArray, 0, 4);
        em.emit_u8(Opcode::LoadZero, 1);
        for k in 0..4i8 {
            em.emit_u8_i8(Opcode::LoadI8, 6, k);
            em.emit_u8_u8_u8(Opcode::PutByVal, 0, 6, 1);
        }
        em.emit_u8_u16_u8(Opcode::GetGlobalById, 3, s_math, 0);
        em.emit_u8_u8_u16_u8(Opcode::GetById, 2, 3, s_abs, 1);
        em.emit_u8_i8(Opcode::LoadI8, 4, -2);
        em.emit_u8_u8_u8(Opcode::Call, 6, 2, 1);
        em.emit_u8(Opcode::LoadZero, 4); // ra = 0
        em.emit_u8_i8(Opcode::LoadI8, 5, 4); // rb = 4
        em.emit_u8(Opcode::LoadZero, 6); // sum = 0
        let top = em.pos();
        em.emit_u8_u8_u8(Opcode::GetByVal, 7, 0, 4);
        em.emit_u8_u16_u8(Opcode::GetGlobalById, 3, s_math, 0);
        em.emit_u8_u8_u16_u8(Opcode::GetById, 2, 3, s_abs, 1);
        em.emit_u8_u8_u8(Opcode::Call, 8, 2, 1); // arg0 = 4 == ra
        em.emit_u8_u8_u8(Opcode::AddN, 6, 6, 8);
        em.emit_u8_u8_u8(Opcode::AddN, 6, 6, 7);
        let (js, jp) = em.emit_jcond2(Opcode::IncAndJLessN, 4, 5);
        em.patch_i16(js, jp, top);
        em.emit_u8_u16_u8(Opcode::GetGlobalById, 9, s_console, 2);
        em.emit_u8_u8_u16_u8(Opcode::GetById, 8, 9, s_log, 3);
        em.emit_u8_u8(Opcode::Mov, 10, 6);
        em.emit_u8_u8_u8(Opcode::Call, 8, 8, 1);
        em.emit0(Opcode::RetUndef);
        let fid = mb.add_function(FuncBuild {
            name_str: s_main, num_regs: 11, num_params: 0, num_ics: 4, num_upvalues: 0, flags: 0,
            code: em.finish(), handlers: vec![],
        });
        mb.set_entry(fid as u32);
        mb.finish()
    };

    // The body lowers its own loop bound.
    let ibc_bound = {
        let mut mb = ModuleBuilder::new();
        let s_main = mb.intern_string("main");
        let s_console = mb.intern_string("console") as u16;
        let s_log = mb.intern_string("log") as u16;
        let mut em = Emitter::new();
        em.emit_u8_u16(Opcode::NewArray, 0, 4);
        em.emit_u8_i8(Opcode::LoadI8, 1, 1);
        for k in 0..4i8 {
            em.emit_u8_i8(Opcode::LoadI8, 2, k);
            em.emit_u8_u8_u8(Opcode::PutByVal, 0, 2, 1);
        }
        em.emit_u8(Opcode::LoadZero, 1); // ra = 0
        em.emit_u8_i8(Opcode::LoadI8, 2, 4); // rb = 4
        em.emit_u8(Opcode::LoadZero, 3); // sum = 0
        let top = em.pos();
        em.emit_u8_u8_u8(Opcode::GetByVal, 4, 0, 1);
        em.emit_u8_u8_u8(Opcode::AddN, 3, 3, 4);
        em.emit_u8_u8_i8(Opcode::AddI8N, 2, 2, -1); // mutates rb
        let (js, jp) = em.emit_jcond2(Opcode::IncAndJLessN, 1, 2);
        em.patch_i16(js, jp, top);
        em.emit_u8_u16_u8(Opcode::GetGlobalById, 6, s_console, 0);
        em.emit_u8_u8_u16_u8(Opcode::GetById, 5, 6, s_log, 1);
        em.emit_u8_u8(Opcode::Mov, 7, 3);
        em.emit_u8_u8_u8(Opcode::Call, 5, 5, 1);
        em.emit0(Opcode::RetUndef);
        let fid = mb.add_function(FuncBuild {
            name_str: s_main, num_regs: 8, num_params: 0, num_ics: 2, num_upvalues: 0, flags: 0,
            code: em.finish(), handlers: vec![],
        });
        mb.set_entry(fid as u32);
        mb.finish()
    };

    // Math.abs is loaded over the bound register, then an out-of-range read bails out before the call.
    let ibc_callee = {
        let mut mb = ModuleBuilder::new();
        let s_main = mb.intern_string("main");
        let s_math = mb.intern_string("Math") as u16;
        let s_abs = mb.intern_string("abs") as u16;
        let s_console = mb.intern_string("console") as u16;
        let s_log = mb.intern_string("log") as u16;
        let mut em = Emitter::new();
        em.emit_u8_u16(Opcode::NewArray, 0, 2);
        em.emit_u8_i8(Opcode::LoadI8, 1, 1);
        for k in 0..2i8 {
            em.emit_u8_i8(Opcode::LoadI8, 2, k);
            em.emit_u8_u8_u8(Opcode::PutByVal, 0, 2, 1);
        }
        em.emit_u8_u16_u8(Opcode::GetGlobalById, 5, s_math, 0);
        em.emit_u8_u8_u16_u8(Opcode::GetById, 4, 5, s_abs, 1);
        em.emit_u8_i8(Opcode::LoadI8, 6, -5);
        em.emit_u8_u8_u8(Opcode::Call, 7, 4, 1);
        em.emit_u8(Opcode::LoadZero, 1); // ra = 0
        em.emit_u8_i8(Opcode::LoadI8, 3, 99); // OOB index
        em.emit_u8(Opcode::LoadZero, 7);
        let top = em.pos();
        em.emit_u8_u8(Opcode::GetLength, 4, 0); // rb = r4
        let (j_body_s, j_body_p) = em.emit_jcond2(Opcode::JLessN, 1, 4);
        let (j_exit_s, j_exit_p) = em.emit_jmp(Opcode::Jmp);
        let body_pc = em.pos();
        em.patch_i16(j_body_s, j_body_p, body_pc);
        em.emit_u8_u16_u8(Opcode::GetGlobalById, 5, s_math, 0);
        em.emit_u8_u8_u16_u8(Opcode::GetById, 4, 5, s_abs, 1); // r_fn == r4 == rb
        em.emit_u8_u8_u8(Opcode::GetByVal, 6, 0, 3); // OOB bailout while r4 is pending Math.abs
        em.emit_u8_u8_u8(Opcode::Call, 7, 4, 1);
        em.emit_u8_u8_i8(Opcode::AddI8N, 1, 1, 1);
        let (j_back_s, j_back_p) = em.emit_jmp(Opcode::Jmp);
        em.patch_i16(j_back_s, j_back_p, top);
        let exit_pc = em.pos();
        em.patch_i16(j_exit_s, j_exit_p, exit_pc);
        em.emit_u8_u16_u8(Opcode::GetGlobalById, 9, s_console, 2);
        em.emit_u8_u8_u16_u8(Opcode::GetById, 8, 9, s_log, 3);
        em.emit_u8_u8(Opcode::Mov, 10, 7);
        em.emit_u8_u8_u8(Opcode::Call, 8, 8, 1);
        em.emit0(Opcode::RetUndef);
        let fid = mb.add_function(FuncBuild {
            name_str: s_main, num_regs: 11, num_params: 0, num_ics: 4, num_upvalues: 0, flags: 0,
            code: em.finish(), handlers: vec![],
        });
        mb.set_entry(fid as u32);
        mb.finish()
    };

    for (tag, ibc) in [
        ("math_counter_arg", ibc_math_arg),
        ("mutable_bound", ibc_bound),
        ("bound_is_math_callee", ibc_callee),
    ] {
        let bin = dir.path().join(tag).with_extension(EXE_EXTENSION);
        ibex_aot::compile_aot_binary(
            &ibc,
            &bin,
            &CompileAotOptions {
                rt_lib_path: Some(rt.clone()),
                ubsan: true,
                ..Default::default()
            },
        )
        .unwrap();
        let out = Command::new(&bin).output().unwrap();
        assert!(out.status.success(), "{tag}: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), run_interpreted(&ibc), "{tag}");
    }
}
