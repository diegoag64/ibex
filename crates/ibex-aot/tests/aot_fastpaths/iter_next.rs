use super::*;

/// Regression: `op_use_def` keeps `IterNext.dst` out of `defs` to preserve liveness along the
/// exhausted (`done`) edge, so `transfer_known_num` must still kill `IterNext.dst` (which receives
/// an arbitrary yielded JS value on the fallthrough edge).
///
/// @ref LLP 0007.007#11-sound-forward-known-number-dataflow-knownnumplan-in-cratesibex-aotsrcnum_optrs — IterNext.dst known_num kill
#[test]
fn aot_known_num_kills_iter_next_dst() {
    use ibex_bc::{Emitter, FuncBuild, ModuleBuilder, Opcode, decode_inst, verify_module_header};

    let rt = ensure_aot_rt_lib();
    let dir = TempDir::new("iter_next_knum");

    // 1. Raw verified `.ibc`: `r2` is known numeric (`LoadI8 0`), then `IterNext` yields `"x"`
    //    into `r2`. `Add r3, r2, r1` MUST concatenate `"x1"` (not unguarded `f64` addition),
    //    and a second `IterNext` takes the exhausted (`done`) edge where `r2` MUST stay live
    //    and equal `"x"` across `IBEX_GC_STRESS=1`.
    let mut mb = ModuleBuilder::new();
    let s_main = mb.intern_string("main");
    let s_x = mb.intern_string("x");
    let s_x1 = mb.intern_string("x1");
    let a_next = mb.intern_string("next");
    let mut em = Emitter::new();
    em.emit_u8_u16(Opcode::LoadStr16, 5, s_x as u16);
    em.emit_u8_u16(Opcode::NewArray, 4, 1);
    em.emit_u8_u8(Opcode::ArrayPush, 4, 5);
    em.emit_u8_u8(Opcode::IterOpen, 5, 4);
    let [a_lo, a_hi] = (a_next as u16).to_le_bytes();
    em.emit_raw(&[Opcode::GetById as u8, 6, 5, a_lo, a_hi, 0]);
    em.emit_u8_i8(Opcode::LoadI8, 1, 1);
    em.emit_u8_i8(Opcode::LoadI8, 2, 0); // r2 is known numeric before IterNext
    let iter1_start = em.pos();
    em.emit_raw(&[Opcode::IterNext as u8, 2, 5, 6, 0, 0]);
    let iter1_patch = iter1_start + 4;
    em.emit_u8_u8_u8(Opcode::Add, 3, 2, 1); // MUST be "x1", not NaN
    em.emit_u8_u16(Opcode::LoadStr16, 7, s_x1 as u16);
    let (bad1_start, bad1_patch) = em.emit_jcond2(Opcode::JStrictNeq, 3, 7);
    let iter2_start = em.pos();
    em.emit_raw(&[Opcode::IterNext as u8, 2, 5, 6, 0, 0]); // exhausted -> jumps to done_pc
    let iter2_patch = iter2_start + 4;
    let fail_pc = em.pos();
    em.patch_i16(iter1_start, iter1_patch, fail_pc);
    em.patch_i16(bad1_start, bad1_patch, fail_pc);
    em.emit_u8(Opcode::Throw, 3);
    let done_pc = em.pos();
    em.patch_i16(iter2_start, iter2_patch, done_pc);
    em.emit_u8_u16(Opcode::LoadStr16, 7, s_x as u16);
    let (ok_start, ok_patch) = em.emit_jcond2(Opcode::JStrictEq, 2, 7);
    em.emit_u8(Opcode::Throw, 2);
    let ok_pc = em.pos();
    em.patch_i16(ok_start, ok_patch, ok_pc);
    em.emit_u8(Opcode::Ret, 3);
    let fid = mb.add_function(FuncBuild {
        name_str: s_main,
        num_regs: 8,
        num_params: 0,
        num_ics: 1,
        num_upvalues: 0,
        flags: 0,
        code: em.finish(),
        handlers: vec![],
    });
    mb.set_entry(fid as u32);
    let ibc = mb.finish();

    // Interpreter must succeed (returns "x1").
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    vm.run_module(ibc.clone()).expect("interpreter run failed");

    // Emitted C for fn_0 must keep the guarded Add path (not unguarded f64 addition on r2).
    let c_src = ibex_aot::emit_c_module(&ibc).unwrap();
    let fn_start = c_src
        .find("ibex_aot_fn_0_body(VmState *vm, CallFrame *fp, uint64_t *out_ret,")
        .expect("missing fn_0");
    let fn_end = c_src[fn_start..].find("\n}\n").unwrap() + fn_start + 3;
    assert!(
        c_src[fn_start..fn_end].contains("ibex_slow_add("),
        "Add after IterNext into previously-numeric register must remain guarded"
    );

    let bin = dir.path().join("iter_next_raw").with_extension(EXE_EXTENSION);
    compile_aot_binary(
        &ibc,
        &bin,
        &CompileAotOptions {
            rt_lib_path: Some(rt.clone()),
            ubsan: true,
            ..Default::default()
        },
    )
    .unwrap();
    let out = Command::new(&bin).env("IBEX_GC_STRESS", "1").output().unwrap();
    assert!(
        out.status.success(),
        "AOT failed on IterNext into previously-numeric reg: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // 2. Also verify JS `for..of` over a non-array iterable (`Set`, which uses `IterNext` rather
    //    than the indexed array fast path) assigning into a previously-numeric local, including
    //    immediate exhaustion on an empty Set (`done` edge).
    let js_src = r##"
function run(xs) {
  let x = 0;
  let out = "";
  for (x of xs) {
    out += (x + 1) + ",";
  }
  return out + "|" + x;
}
print(run(new Set(["a", "b"])) + "#" + run(new Set()));
"##;
    let js_ibc = compile_js(js_src);
    let view = verify_module_header(&js_ibc).expect("parse js ibc");
    let has_iter_next = (0..view.header.num_functions).any(|fid| {
        let meta = view.function_meta(fid).expect("meta");
        let code = view.function_code(&meta).expect("code");
        let mut pc = 0usize;
        while pc < code.len() {
            let dec = decode_inst(code, pc).expect("decode");
            if matches!(dec.opcode, Opcode::IterNext | Opcode::IterNext8) {
                return true;
            }
            pc += dec.len;
        }
        false
    });
    assert!(has_iter_next, "JS Set for..of test must actually emit IterNext");
    let (interp_out, _) = run_interpreted(&js_ibc);
    let js_bin = dir.path().join("iter_next_js").with_extension(EXE_EXTENSION);
    compile_aot_binary(
        &js_ibc,
        &js_bin,
        &CompileAotOptions {
            rt_lib_path: Some(rt),
            ubsan: true,
            ..Default::default()
        },
    )
    .unwrap();
    let js_out = Command::new(&js_bin).env("IBEX_GC_STRESS", "1").output().unwrap();
    assert!(
        js_out.status.success(),
        "JS for..of AOT failed: {}",
        String::from_utf8_lossy(&js_out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&js_out.stdout).trim(), interp_out);
}
