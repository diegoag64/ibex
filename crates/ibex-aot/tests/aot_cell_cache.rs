//! Soundness and codegen tests for basic-block `UpvalCell` caching (`plan_cell_cache`):
//! dead-store elimination, store-to-load value forwarding, raw `.ibc` cell-register aliasing,
//! label barriers, `IterNext` safety with forwarding, real `IncDec` opcodes, special IEEE-754
//! values through `_uv_c`, cross-closure reads/writes, fuel pause/OSR resume, exceptions,
//! and GC transitions under UBSan.
//!
//! @ref LLP 0007.007#11-sound-forward-known-number-dataflow-knownnumplan-in-cratesibex-aotsrcnum_optrs — plan_cell_cache verification

use ibex_aot::{CompileAotOptions, compile_aot_binary, find_aot_rt_lib};
use ibex_bc::{Emitter, FuncBuild, ModuleBuilder, Opcode, decode_inst, verify_module_header};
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
            if let Some(p) = find_aot_rt_lib() {
                return p;
            }
            let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
            let root = manifest_dir.parent().unwrap().parent().unwrap();
            let status = Command::new("cargo")
                .args(["build", "-p", "ibex-aot-rt"])
                .current_dir(root)
                .status()
                .expect("failed to build ibex-aot-rt");
            assert!(status.success(), "cargo build -p ibex-aot-rt failed");
            find_aot_rt_lib().expect("ibex-aot-rt library still not found after build")
        })
        .clone()
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("ibex-cell-cache-{}-{tag}-{id}", std::process::id()));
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

fn parse_fuel(stderr: &str) -> (u64, Option<u64>) {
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

fn find_fn_id(ibc: &[u8], name: &str) -> u32 {
    let view = verify_module_header(ibc).expect("parse ibc");
    for fid in 0..view.header.num_functions {
        let meta = view.function_meta(fid).expect("fn meta");
        if view.string_entry(meta.name_str).map(|s| s.raw) == Some(name.as_bytes()) {
            return fid;
        }
    }
    panic!("function {name:?} not found in module");
}

fn fn_body(c_src: &str, fn_id: u32) -> &str {
    let needle = format!("ibex_aot_fn_{fn_id}(VmState *vm, CallFrame *fp, uint64_t *out_ret) {{");
    let start = c_src.find(&needle).unwrap_or_else(|| panic!("missing {needle}"));
    let end = c_src[start..].find("\n}\n").unwrap() + start + 3;
    &c_src[start..end]
}

fn fn_contains_opcode(ibc: &[u8], fn_id: u32, target: Opcode) -> bool {
    let view = verify_module_header(ibc).expect("parse ibc");
    let meta = view.function_meta(fn_id).expect("fn meta");
    let code = view.function_code(&meta).expect("fn code");
    let mut pc = 0usize;
    while pc < code.len() {
        let dec = decode_inst(code, pc).expect("decode inst");
        if dec.opcode == target {
            return true;
        }
        pc += dec.len;
    }
    false
}

fn build_and_verify_ubsan(ibc: &[u8], tag: &str, step_fuels: &[u64]) {
    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new(tag);
    let (interp_out, interp_fuel) = run_interpreted(ibc);
    let bin = dir.path().join(tag).with_extension(EXE_EXTENSION);
    compile_aot_binary(
        ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(rt),
            ubsan: true,
            ..Default::default()
        },
    )
    .unwrap();

    let run_check = |label: &str, args: &[&str], gc_stress: bool, expect_pause: bool| {
        let mut cmd = Command::new(&bin);
        cmd.args(args).arg("--print-fuel");
        if gc_stress {
            cmd.env("IBEX_GC_STRESS", "1");
        }
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "{tag} {label} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            interp_out,
            "{tag} {label} stdout mismatch"
        );
        let (fuel, pauses) = parse_fuel(&String::from_utf8_lossy(&out.stderr));
        assert_eq!(fuel, interp_fuel, "{tag} {label} fuel mismatch");
        if expect_pause {
            assert!(pauses.unwrap_or(0) > 0, "{tag} {label} expected at least one pause");
        }
    };

    run_check("normal", &[], false, false);
    run_check("GC_STRESS", &[], true, false);
    for &step in step_fuels {
        let s = step.to_string();
        run_check(&format!("--step-fuel {step}"), &["--step-fuel", &s], false, true);
    }
}

#[test]
fn cell_cache_js_codegen_and_runtime_parity() {
    let src = r##"
// 1. Multi-step numeric cell updates with intervening loads (DSE + forwarding + known_num).
const bitmix = (function () {
  var state = 49734321;
  return function bitmixStep() {
    state = ((state + 0x7ed55d16) + (state << 12)) & 0xffffffff;
    state = ((state ^ 0xc761c23c) ^ (state >>> 19)) & 0xffffffff;
    state = ((state + 0x165667b1) + (state << 5)) & 0xffffffff;
    state = ((state + 0xd3a2646c) ^ (state << 9)) & 0xffffffff;
    state = ((state + 0xfd7046c5) + (state << 3)) & 0xffffffff;
    state = ((state ^ 0xb55a4f09) ^ (state >>> 16)) & 0xffffffff;
    return (state & 0xfffffff) / 0x10000000;
  };
})();
let mixAcc = 0;
for (let i = 0; i < 64; i++) mixAcc += bitmix();

// 2. Multi-step updates with no intervening LoadCell (CellStoreAction::Elide, no _uv_c).
function makeXor(seed) {
  let x = seed | 0;
  return function xorStep() {
    x ^= x << 13;
    x ^= x >>> 17;
    x ^= x << 5;
    return x >>> 0;
  };
}
const nextXor = makeXor(2463534242);
let xorSum = 0;
for (let i = 0; i < 50; i++) xorSum += nextXor();

// 3. Interleaved two-cell update: StoreCell(a) -> LoadCell(b) -> LoadCell(a).
//    StoreCell(a) stays (alias safety with b) while LoadCell(a) still forwards.
function makeDual(a0, b0) {
  let a = a0 | 0, b = b0 | 0;
  return function dualStep() {
    a = (a + 7) & 65535;
    b = (b + a) & 65535;
    a = (a * 3 + 1) & 65535;
    return a * 100000 + b;
  };
}
const nextDual = makeDual(11, 29);
let dualSum = 0;
for (let i = 0; i < 40; i++) dualSum += nextDual();

// 4. Actual Opcode::IncDec on a captured known-numeric variable.
function makeIncDec(init) {
  let x = init;
  return function incdecStep() {
    x = x | 0;
    let a = x++;
    let b = x--;
    return a * 1000 + b * 10 + x;
  };
}
const nextInc = makeIncDec(10);
let incSum = 0;
for (let i = 0; i < 30; i++) incSum += nextInc();

// 5. Cross-closure reads/writes via direct call and valueOf().
function testCrossClosure() {
  let x = 1;
  let log = [];
  const readX = () => x;
  const bumpAndRead = (delta) => { x = x + delta; return x; };
  const evil = {
    valueOf() {
      log.push("vo:" + readX());
      x = 77;
      return 3;
    }
  };
  const writer = (v) => {
    x = 10;
    log.push("call:" + readX());
    x = 20;
    let y = x + v; // v is unknown: valueOf() must observe x === 20, then mutate x = 77
    let afterVo = x; // must observe 77, not 20
    x = 100;
    x = (x + 5) & 0xffffffff;
    x = (x * 2) & 0xffffffff;
    return [y, afterVo, readX(), bumpAndRead(4), log.join(",")].join("|");
  };
  return writer(evil);
}

// 6. Exceptions: catch observes exact pre-throw / post-chain cell values.
function testExceptions() {
  let x = 1;
  const readX = () => x;
  let r1 = -1, r2 = -1, r3 = -1, r4 = -1;
  try { x = 10; let bad = null; let _ = bad.prop; x = 20; } catch (e) { r1 = x * 100 + readX(); }
  const throwVo = { valueOf() { throw new Error("vo_boom"); } };
  try { x = 30; let _ = x + throwVo; x = 40; } catch (e) { r2 = x * 100 + readX(); }
  try {
    x = 50; x = (x + 7) & 65535; x = (x + 3) & 65535;
    throw new Error("after_chain");
  } catch (e) { r3 = x * 100 + readX(); }
  try { x = 11; let _ = x - 1n; x = 22; } catch (e) { r4 = x; }
  return [r1, r2, r3, r4].join("|");
}

// 7. Special IEEE-754 numbers (-0.0, NaN, Inf, BoxedDouble) + old-gen GC promotion.
function testSpecialNumsAndGc() {
  let s = 0;
  const readS = () => s;
  const run = (n) => {
    let acc = 0;
    for (let i = 0; i < n; i++) {
      s = (i + 0.5) * 1000000000.25;
      s = s + 0.125;
      s = s - 0.125;
      acc += s;
    }
    s = -0.0;
    let negZeroInv = 1 / s;
    let negZeroRead = 1 / readS();
    s = 0 / 0;
    let nanCheck = readS() !== readS() ? 1 : 0;
    s = 1 / 0;
    let infCheck = readS() === Infinity ? 1 : 0;
    return [
      Math.round(acc),
      negZeroInv === -Infinity ? 1 : 0,
      negZeroRead === -Infinity ? 1 : 0,
      nanCheck,
      infCheck,
    ].join("|");
  };
  let junk = [];
  for (let i = 0; i < 4000; i++) junk.push({ a: i, b: i + 1.5 });
  return run(32) + "|" + junk.length;
}

// 8. Negative control: branch/label between stores and non-numeric stores.
function testBranchAndNonNumeric() {
  let v = "init";
  const step = (flag) => {
    v = 1;
    if (flag) v = 2;
    let a = v;
    v = "str_" + a;
    let b = v;
    v = { k: b };
    return a + "|" + b + "|" + v.k;
  };
  return step(true) + "#" + step(false);
}

print(mixAcc.toFixed(12), xorSum, dualSum, incSum);
print(testCrossClosure());
print(testExceptions());
print(testSpecialNumsAndGc());
print(testBranchAndNonNumeric());
"##;
    let ibc = compile_js(src);
    let c_src = ibex_aot::emit_c_module(&ibc).unwrap();

    let mix_body = fn_body(&c_src, find_fn_id(&ibc, "bitmixStep"));
    assert!(mix_body.contains("_uv_c"), "expected cached cell local in bitmixStep");
    assert_eq!(mix_body.matches("ibex_aot_store_slot(").count(), 1, "expected 5/6 stores elided");
    assert_eq!(mix_body.matches("OFF_UPVAL_VALUE").count(), 2, "only initial loads touch heap");

    let xor_body = fn_body(&c_src, find_fn_id(&ibc, "xorStep"));
    assert!(!xor_body.contains("_uv_c"), "Elide-only stores must not declare unused _uv_c locals");
    assert_eq!(xor_body.matches("ibex_aot_store_slot(").count(), 1, "expected 2/3 stores elided");

    let dual_body = fn_body(&c_src, find_fn_id(&ibc, "dualStep"));
    assert!(dual_body.contains("_uv_c"), "expected forwarding across other-cell load in dualStep");
    assert_eq!(dual_body.matches("ibex_aot_store_slot(").count(), 3, "keep StoreCell across alias");

    let inc_fid = find_fn_id(&ibc, "incdecStep");
    assert!(fn_contains_opcode(&ibc, inc_fid, Opcode::IncDec), "expected Opcode::IncDec");
    let inc_body = fn_body(&c_src, inc_fid);
    assert_eq!(inc_body.matches("ibex_aot_store_slot(").count(), 1, "DSE across IncDec");
    assert!(!inc_body.contains("ibex_slow_inc_dec("), "known-num IncDec avoids slow path");

    build_and_verify_ubsan(&ibc, "js_parity", &[1, 7, 23]);
}

#[test]
fn cell_cache_raw_bytecode_aliasing_labels_iter_next_and_ieee754() {
    let mut mb = ModuleBuilder::new();
    let s_main = mb.intern_string("main");
    let s_x = mb.intern_string("x");
    let s_x1 = mb.intern_string("x1");
    let a_next = mb.intern_string("next");
    let c_neg0 = mb.add_const_f64(-0.0);
    let c_nan = mb.add_const_f64(f64::NAN);
    let c_inf = mb.add_const_f64(f64::INFINITY);
    let c_ninf = mb.add_const_f64(f64::NEG_INFINITY);

    let mut add_checked_fn = |name: &str, body_ops: fn(&mut Emitter), expected: i8| -> u32 {
        let name_str = mb.intern_string(name);
        let mut em = Emitter::new();
        body_ops(&mut em);
        em.emit_u8_i8(Opcode::LoadI8, 7, expected);
        let (j_start, j_patch) = em.emit_jcond2(Opcode::JStrictEq, 0, 7);
        em.emit_u8(Opcode::Throw, 0);
        let ok_pc = em.pos();
        em.patch_i16(j_start, j_patch, ok_pc);
        em.emit_u8(Opcode::Ret, 0);
        mb.add_function(FuncBuild {
            name_str,
            num_regs: 8,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: em.finish(),
            handlers: vec![],
        }) as u32
    };

    // A: r1 aliases r0 (`Mov r1, r0`). StoreCell r0,10 -> LoadCell r3,r1 -> StoreCell r0,20 -> LoadCell r5,r0.
    //    First StoreCell must stay so alias read observes 10; second StoreCell still forwards LoadCell r5,r0.
    let f_alias_a = add_checked_fn("chk_alias_a", |em| {
        em.emit_u8_i8(Opcode::LoadI8, 2, 1);
        em.emit_u8_u8(Opcode::NewCell, 0, 2);
        em.emit_u8_u8(Opcode::Mov, 1, 0);
        em.emit_u8_i8(Opcode::LoadI8, 2, 10);
        em.emit_u8_u8(Opcode::StoreCell, 0, 2);
        em.emit_u8_u8(Opcode::LoadCell, 3, 1);
        em.emit_u8_i8(Opcode::LoadI8, 4, 20);
        em.emit_u8_u8(Opcode::StoreCell, 0, 4);
        em.emit_u8_u8(Opcode::LoadCell, 5, 0);
        em.emit_u8_u8_u8(Opcode::Add, 0, 3, 5);
    }, 30);

    // B: Alias write (`StoreCell r1, 99`) breaks forwarding so `LoadCell r4, r0` observes 99.
    let f_alias_b = add_checked_fn("chk_alias_b", |em| {
        em.emit_u8_i8(Opcode::LoadI8, 2, 1);
        em.emit_u8_u8(Opcode::NewCell, 0, 2);
        em.emit_u8_u8(Opcode::Mov, 1, 0);
        em.emit_u8_i8(Opcode::LoadI8, 2, 10);
        em.emit_u8_u8(Opcode::StoreCell, 0, 2);
        em.emit_u8_i8(Opcode::LoadI8, 3, 99);
        em.emit_u8_u8(Opcode::StoreCell, 1, 3);
        em.emit_u8_u8(Opcode::LoadCell, 4, 0);
        em.emit_u8_u8(Opcode::Mov, 0, 4);
    }, 99);

    // C: Alias read + same-cell read + overwriting store (`CacheAndKeep`, not elided).
    let f_alias_c = add_checked_fn("chk_alias_c", |em| {
        em.emit_u8_i8(Opcode::LoadI8, 2, 1);
        em.emit_u8_u8(Opcode::NewCell, 0, 2);
        em.emit_u8_u8(Opcode::Mov, 1, 0);
        em.emit_u8_i8(Opcode::LoadI8, 2, 10);
        em.emit_u8_u8(Opcode::StoreCell, 0, 2);
        em.emit_u8_u8(Opcode::LoadCell, 3, 1);
        em.emit_u8_u8(Opcode::LoadCell, 4, 0);
        em.emit_u8_i8(Opcode::LoadI8, 5, 20);
        em.emit_u8_u8(Opcode::StoreCell, 0, 5);
        em.emit_u8_u8(Opcode::LoadCell, 6, 1);
        em.emit_u8_u8_u8(Opcode::Add, 3, 3, 4);
        em.emit_u8_u8_u8(Opcode::Add, 0, 3, 6);
    }, 40);

    // D: `LoadCell r0, r0` (`dst == cell`) breaks cleanly without forwarding.
    let f_alias_d = add_checked_fn("chk_alias_d", |em| {
        em.emit_u8_i8(Opcode::LoadI8, 1, 1);
        em.emit_u8_u8(Opcode::NewCell, 0, 1);
        em.emit_u8_i8(Opcode::LoadI8, 1, 42);
        em.emit_u8_u8(Opcode::StoreCell, 0, 1);
        em.emit_u8_u8(Opcode::LoadCell, 0, 0);
    }, 42);

    // E: Middle-store numeric refinement preservation (0 loads after middle store -> Add unguarded).
    let f_mid_refine = add_checked_fn("chk_mid_refine", |em| {
        em.emit_u8_i8(Opcode::LoadI8, 1, 1);
        em.emit_u8_u8(Opcode::NewCell, 0, 1);
        em.emit_u8_u8(Opcode::StoreCell, 0, 1);
        em.emit_u8_u8(Opcode::LoadCell, 2, 0);
        em.emit_u8_u8(Opcode::StoreCell, 0, 2);
        em.emit_u8_u8_u8(Opcode::Add, 3, 2, 2);
        em.emit_u8_u8(Opcode::StoreCell, 0, 3);
        em.emit_u8_u8(Opcode::LoadCell, 4, 0);
        em.emit_u8_u8(Opcode::Mov, 0, 4);
    }, 2);

    // F: Label barrier with a jump from BEFORE the first StoreCell directly to LoadCell in the middle.
    let f_lbl_helper = {
        let name_str = mb.intern_string("chk_label_helper");
        let mut eh = Emitter::new();
        eh.emit_u8_i8(Opcode::LoadI8, 2, 1);
        eh.emit_u8_u8(Opcode::NewCell, 1, 2);
        eh.emit_u8_i8(Opcode::LoadI8, 3, 1);
        let (j_start, j_patch) = eh.emit_jcond2(Opcode::JStrictEq, 0, 3);
        eh.emit_u8_i8(Opcode::LoadI8, 4, 10);
        eh.emit_u8_u8(Opcode::StoreCell, 1, 4);
        let mid_pc = eh.pos();
        eh.patch_i16(j_start, j_patch, mid_pc);
        eh.emit_u8_u8(Opcode::LoadCell, 5, 1);
        eh.emit_u8_i8(Opcode::LoadI8, 6, 20);
        eh.emit_u8_u8(Opcode::StoreCell, 1, 6);
        eh.emit_u8(Opcode::Ret, 5);
        mb.add_function(FuncBuild {
            name_str,
            num_regs: 7,
            num_params: 1,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: eh.finish(),
            handlers: vec![],
        }) as u32
    };

    // G: `IterNext` yielding `"x"` into previously-numeric `r2`, followed by StoreCell -> LoadCell -> Add -> StoreCell.
    let f_iter = {
        let name_str = mb.intern_string("chk_iter_cell");
        let mut em = Emitter::new();
        em.emit_u8_i8(Opcode::LoadI8, 1, 1);
        em.emit_u8_u8(Opcode::NewCell, 0, 1);
        em.emit_u8_u16(Opcode::LoadStr16, 5, s_x as u16);
        em.emit_u8_u16(Opcode::NewArray, 4, 1);
        em.emit_u8_u8(Opcode::ArrayPush, 4, 5);
        em.emit_u8_u8(Opcode::IterOpen, 5, 4);
        let [a_lo, a_hi] = (a_next as u16).to_le_bytes();
        em.emit_raw(&[Opcode::GetById as u8, 6, 5, a_lo, a_hi, 0]);
        em.emit_u8_i8(Opcode::LoadI8, 2, 0); // r2 known numeric BEFORE IterNext
        let iter_start = em.pos();
        em.emit_raw(&[Opcode::IterNext as u8, 2, 5, 6, 0, 0]);
        let iter_patch = iter_start + 4;
        em.emit_u8_u8(Opcode::StoreCell, 0, 2); // *r0 = "x" (NOT numeric!)
        em.emit_u8_u8(Opcode::LoadCell, 3, 0);
        em.emit_u8_u8_u8(Opcode::Add, 4, 3, 1); // "x1", never NaN
        em.emit_u8_u8(Opcode::StoreCell, 0, 4);
        em.emit_u8_u16(Opcode::LoadStr16, 7, s_x1 as u16);
        let (ok_s, ok_p) = em.emit_jcond2(Opcode::JStrictEq, 4, 7);
        em.emit_u8(Opcode::Throw, 4);
        let done_pc = em.pos();
        em.patch_i16(iter_start, iter_patch, done_pc);
        em.emit_u8(Opcode::Throw, 1);
        let ok_pc = em.pos();
        em.patch_i16(ok_s, ok_p, ok_pc);
        em.emit_u8(Opcode::Ret, 4);
        mb.add_function(FuncBuild {
            name_str,
            num_regs: 8,
            num_params: 0,
            num_ics: 1,
            num_upvalues: 0,
            flags: 0,
            code: em.finish(),
            handlers: vec![],
        }) as u32
    };

    // H: Special IEEE-754 values (-0.0, NaN, +Inf) explicitly forwarded via `_uv_c0` after clobbering src.
    let f_ieee = {
        let name_str = mb.intern_string("chk_ieee_fwd");
        let mut em = Emitter::new();
        em.emit_u8_i8(Opcode::LoadI8, 1, 1);
        em.emit_u8_u8(Opcode::NewCell, 0, 1);
        em.emit_u8_u16(Opcode::LoadConstF64, 1, c_neg0);
        em.emit_u8_u8(Opcode::StoreCell, 0, 1);
        em.emit_u8_i8(Opcode::LoadI8, 1, 1);
        em.emit_u8_u8(Opcode::LoadCell, 2, 0); // -0.0 via _uv_c0
        em.emit_u8_u8_u8(Opcode::Div, 3, 1, 2); // -Infinity
        em.emit_u8_u16(Opcode::LoadConstF64, 1, c_nan);
        em.emit_u8_u8(Opcode::StoreCell, 0, 1);
        em.emit_u8_i8(Opcode::LoadI8, 1, 0);
        em.emit_u8_u8(Opcode::LoadCell, 4, 0); // canonical NaN via _uv_c0
        em.emit_u8_u16(Opcode::LoadConstF64, 1, c_inf);
        em.emit_u8_u8(Opcode::StoreCell, 0, 1);
        em.emit_u8_i8(Opcode::LoadI8, 1, 0);
        em.emit_u8_u8(Opcode::LoadCell, 5, 0); // +Infinity via _uv_c0
        em.emit_u8_u16(Opcode::LoadConstF64, 6, c_ninf);
        let (j1_s, j1_p) = em.emit_jcond2(Opcode::JStrictNeq, 3, 6);
        let (j2_s, j2_p) = em.emit_jcond2(Opcode::JStrictEq, 4, 4);
        em.emit_u8_u16(Opcode::LoadConstF64, 7, c_inf);
        let (j3_s, j3_p) = em.emit_jcond2(Opcode::JStrictNeq, 5, 7);
        em.emit_u8_i8(Opcode::LoadI8, 0, 1);
        em.emit_u8(Opcode::Ret, 0);
        let fail_pc = em.pos();
        em.patch_i16(j1_s, j1_p, fail_pc);
        em.patch_i16(j2_s, j2_p, fail_pc);
        em.patch_i16(j3_s, j3_p, fail_pc);
        em.emit_u8(Opcode::Throw, 3);
        mb.add_function(FuncBuild {
            name_str,
            num_regs: 8,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: em.finish(),
            handlers: vec![],
        }) as u32
    };

    // Entry `main` calls all raw-bytecode test functions (each throws on mismatch) + checks F == 11.
    let main_id = {
        let mut em = Emitter::new();
        for fid in [f_alias_a, f_alias_b, f_alias_c, f_alias_d, f_mid_refine, f_iter, f_ieee] {
            let [lo, hi] = (fid as u16).to_le_bytes();
            em.emit_raw(&[Opcode::NewClosure as u8, 0, lo, hi, 0]);
            em.emit_raw(&[Opcode::Call0 as u8, 1, 0]);
        }
        let [lo, hi] = (f_lbl_helper as u16).to_le_bytes();
        em.emit_raw(&[Opcode::NewClosure as u8, 0, lo, hi, 0]);
        em.emit_u8_i8(Opcode::LoadI8, 1, 0);
        em.emit_raw(&[Opcode::Call1 as u8, 2, 0, 1]);
        em.emit_u8_i8(Opcode::LoadI8, 3, 1);
        em.emit_raw(&[Opcode::Call1 as u8, 4, 0, 3]);
        em.emit_u8_u8_u8(Opcode::Add, 5, 2, 4);
        em.emit_u8_i8(Opcode::LoadI8, 6, 11);
        let (ok_s, ok_p) = em.emit_jcond2(Opcode::JStrictEq, 5, 6);
        em.emit_u8(Opcode::Throw, 5);
        let ok_pc = em.pos();
        em.patch_i16(ok_s, ok_p, ok_pc);
        em.emit_u8(Opcode::Ret, 5);
        mb.add_function(FuncBuild {
            name_str: s_main,
            num_regs: 7,
            num_params: 0,
            num_ics: 0,
            num_upvalues: 0,
            flags: 0,
            code: em.finish(),
            handlers: vec![],
        }) as u32
    };
    mb.set_entry(main_id);
    let ibc = mb.finish();

    let c_src = ibex_aot::emit_c_module(&ibc).unwrap();
    for (name, fid, expected_stores, expect_uv) in [
        ("chk_alias_a", f_alias_a, 2, true),
        ("chk_alias_b", f_alias_b, 2, false),
        ("chk_alias_c", f_alias_c, 2, true),
        ("chk_alias_d", f_alias_d, 1, false),
        ("chk_mid_refine", f_mid_refine, 1, true),
        ("chk_label_helper", f_lbl_helper, 2, false),
        ("chk_iter_cell", f_iter, 2, false),
        ("chk_ieee_fwd", f_ieee, 1, true),
    ] {
        let body = fn_body(&c_src, fid);
        assert_eq!(body.matches("ibex_aot_store_slot(").count(), expected_stores, "{name} stores");
        assert_eq!(body.contains("_uv_c"), expect_uv, "{name} _uv_c");
    }
    assert!(
        !fn_body(&c_src, f_mid_refine).contains("ibex_slow_add("),
        "chk_mid_refine: Add after middle store must use unguarded numeric fast path"
    );
    assert_eq!(
        fn_body(&c_src, f_ieee).matches("OFF_UPVAL_VALUE").count(),
        0,
        "chk_ieee_fwd: all three IEEE-754 LoadCells (-0.0, NaN, +Inf) must forward from _uv_c0"
    );

    build_and_verify_ubsan(&ibc, "raw_bytecode", &[1, 5]);
}
