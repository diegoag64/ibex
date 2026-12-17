//! End-to-end differential, Arm A (`.o` link + execute), Arm B (runtime W^X JIT), ARM64
//! disassembler validation, `--step-fuel`, `IBEX_GC_STRESS=1`, `-d=clobberdead`, and deopt tests.

use ibex_bc::verify_module_header;
use ibex_compile::{CompileOptions, compile_source};
use ibex_ssa::arch::TargetArch;
use ibex_ssa::driver_obj::{ObjFormat, emit_standalone_object};
use ibex_ssa::snapshot::FeedbackSnapshot;
use ibex_ssa::{CompileConfig, compile_function_detailed};
#[cfg(feature = "jit")]
use ibex_vm::{RunOutcome, Vm, VmConfig};
use std::process::Command;

#[cfg(feature = "jit")]
fn vm_with_fuel(fuel_budget: u64) -> Vm {
    Vm::new(VmConfig {
        lockdown: false,
        fuel_budget,
        ..VmConfig::default()
    })
    .unwrap()
}

#[cfg(feature = "jit")]
fn run_interp(src: &str, fuel: Option<u64>, gc_stress: bool) -> (String, u64) {
    let ibc = compile_source(src, &CompileOptions::default()).expect("compile");
    let mut cfg = VmConfig {
        lockdown: false,
        ..VmConfig::default()
    };
    if let Some(f) = fuel {
        cfg.fuel_budget = f;
    }
    let mut vm = Vm::new(cfg).expect("vm");
    vm.heap.gc_stress = gc_stress;
    vm.state.gc_stress = u32::from(gc_stress);
    let val = vm.run_module(ibc).expect("run interp");
    (vm.format_value(val), vm.fuel_spent())
}

#[cfg(feature = "jit")]
fn run_jit(src: &str, hotness: u16, gc_stress: bool, clobber_dead: bool) -> (String, u64, usize) {
    let ibc = compile_source(src, &CompileOptions::default()).expect("compile");
    let cfg = VmConfig {
        lockdown: false,
        ..VmConfig::default()
    };
    let mut vm = Vm::new(cfg).expect("vm");
    vm.heap.gc_stress = gc_stress;
    vm.state.gc_stress = u32::from(gc_stress);
    let jit_cfg = CompileConfig {
        verify_always: true,
        clobber_dead,
        ..CompileConfig::default()
    };
    ibex_ssa::driver_jit::install_runtime_jit(&mut vm, jit_cfg, hotness);
    let val = vm.run_module(ibc).expect("run jit");
    let compiled = ibex_ssa::driver_jit::runtime_jit_stats(&vm)
        .map(|(c, _)| c)
        .unwrap_or(0);
    (vm.format_value(val), vm.fuel_spent(), compiled)
}

#[cfg(feature = "jit")]
#[test]
fn jit_x86_64_mixhash_arith_deopt_gc_stress_and_step_fuel_parity() {
    let src = r#"
        "use strict";
        function mixHash(s) {
            let h = 2166136261 | 0;
            const step = s.length > 64 ? 4 : 1;
            for (let i = 0; i < s.length; i += step) {
                h = Math.imul(h ^ s.charCodeAt(i), 16777619) | 0;
            }
            return h;
        }
        // Note: ibex-compile may inline tiny 1-line helpers like `polySum`, so keep `polySum` multi-statement
        // to test non-inlined JIT compilation & deopt independently!
        function polySum(a, b) {
            let x = a;
            let y = b;
            return x + y;
        }
        let acc = 0;
        for (let k = 0; k < 40; k++) {
            acc = (acc ^ mixHash("export function highlightToken(src: string): number")) | 0;
            acc = (acc + polySum(k, k * 2)) | 0;
        }
        // Trigger type-guard deopt on polySum (string + string) and mixHash (two-byte string!)
        const deoptStr = polySum("ab", "cd");
        const deoptU16 = mixHash("héllo🚀world");
        acc + ":" + deoptStr + ":" + deoptU16;
    "#;
    let (interp_out, interp_fuel) = run_interp(src, None, false);
    let (jit_out, jit_fuel, compiled) = run_jit(src, 4, false, true);
    assert_eq!(jit_out, interp_out, "JIT output must match interpreter exactly");
    assert_eq!(jit_fuel, interp_fuel, "JIT fuel_spent must match interpreter bit-for-bit");
    assert!(compiled >= 1, "expected at least mixHash compiled, got {compiled}");

    // Verify exact parity under IBEX_GC_STRESS=1 + -d=clobberdead!
    let (jit_gc_out, jit_gc_fuel, _) = run_jit(src, 4, true, true);
    assert_eq!(jit_gc_out, interp_out);
    assert_eq!(jit_gc_fuel, interp_fuel);

    // Verify exact `--step-fuel` resumable pause/resume parity (step = 7)!
    let ibc = compile_source(src, &CompileOptions::default()).unwrap();
    let mut vm = Vm::new(VmConfig {
        lockdown: false,
        fuel_budget: 7,
        ..VmConfig::default()
    })
    .unwrap();
    ibex_ssa::driver_jit::install_runtime_jit(
        &mut vm,
        CompileConfig {
            verify_always: true,
            clobber_dead: true,
            ..CompileConfig::default()
        },
        3,
    );
    let mut out = vm.run_module_stepped(ibc).unwrap();
    let mut pauses = 0usize;
    while matches!(out, RunOutcome::OutOfFuel) {
        pauses += 1;
        out = vm.resume_with_fuel(7).unwrap();
    }
    let RunOutcome::Completed(res) = out else {
        unreachable!()
    };
    assert!(pauses > 10, "expected multiple stepped pauses");
    assert_eq!(vm.format_value(res), interp_out);
    assert_eq!(vm.fuel_spent(), interp_fuel);
}

#[cfg(feature = "jit")]
#[test]
fn jit_x86_64_object_shape_pic_invalidation_and_proto_epoch_survival_across_gc() {
    let src = r#"
        "use strict";
        function dot(a, b) {
            let r = 0;
            for (let j = 0; j < 2; j++) {
                r += a.x * b.x + a.y * b.y;
            }
            return r;
        }
        const p1 = { x: 3, y: 4 };
        const p2 = { x: 5, y: 6 };
        let sum = 0;
        for (let i = 0; i < 30; i++) sum += dot(p1, p2);
        // Now call with a DIFFERENT shape (different key order -> different shape_id) -> must deopt cleanly!
        const p3 = { y: 10, x: 2 };
        sum += dot(p3, p2);
        sum;
    "#;
    let (interp_out, interp_fuel) = run_interp(src, None, false);
    let (jit_out, jit_fuel, compiled) = run_jit(src, 5, false, true);
    assert_eq!(jit_out, interp_out);
    assert_eq!(jit_fuel, interp_fuel);
    assert!(compiled >= 1);
}

#[test]
fn arm_a_elf64_and_macho_aarch64_object_emission_and_objdump_validation() {
    let src = r#"
        "use strict";
        function sumLoop(n) {
            let s = 0;
            for (let i = 0; i < n; i++) s += i * 3;
            return s;
        }
        function taKernel(buf, out) {
            let acc = 0;
            for (let i = 0; i < buf.length; i++) {
                const v = Math.min(Math.max(buf[i], 1.5), 100.0);
                out[i] = v + i;
                acc += out[i];
            }
            return acc;
        }
        sumLoop(100) + taKernel(new Float64Array(8), new Float64Array(8));
    "#;
    let ibc = compile_source(src, &CompileOptions::default()).unwrap();
    let view = verify_module_header(&ibc).unwrap();
    let nf = view.header.num_functions as usize;

    // 1. Compile for x86_64 ELF64 .o and verify valid ELF structure.
    let mut x64_compiled = Vec::new();
    for fid in 0..nf as u32 {
        let snap = FeedbackSnapshot::default();
        let cfg = CompileConfig {
            target: TargetArch::X86_64,
            verify_always: true,
            clobber_dead: true,
            ..CompileConfig::default()
        };
        match compile_function_detailed(&view, fid, &snap, cfg) {
            Ok((_, _, cc)) => x64_compiled.push(cc),
            Err(e) => eprintln!("x64 fn#{fid} err: {e}"),
        }
    }
    assert!(!x64_compiled.is_empty());
    let elf_x64 = emit_standalone_object(ObjFormat::Elf64X86_64, &ibc, nf, &x64_compiled).unwrap();
    assert_eq!(&elf_x64[0..4], b"\x7FELF");

    // 2. Compile the EXACT SAME HIR/LIR for AArch64 (both ELF64 and Apple Silicon Mach-O .o!)
    //    and disassemble with `aarch64-linux-gnu-objdump` if installed to prove 100% legal ARM64 encodings!
    let mut arm_compiled = Vec::new();
    for fid in 0..nf as u32 {
        let snap = FeedbackSnapshot::default();
        let cfg = CompileConfig {
            target: TargetArch::Aarch64,
            aarch64_jscvt: true,
            verify_always: true,
            clobber_dead: true,
            ..CompileConfig::default()
        };
        if let Ok((_, _, cc)) = compile_function_detailed(&view, fid, &snap, cfg) {
            arm_compiled.push(cc);
        }
    }
    assert!(!arm_compiled.is_empty());
    let elf_arm64 =
        emit_standalone_object(ObjFormat::Elf64Aarch64, &ibc, nf, &arm_compiled).unwrap();
    assert_eq!(&elf_arm64[0..4], b"\x7FELF");
    let macho_arm64 =
        emit_standalone_object(ObjFormat::MachOAarch64, &ibc, nf, &arm_compiled).unwrap();
    assert_eq!(&macho_arm64[0..4], &0xFEED_FACFu32.to_le_bytes());

    // Disassemble the emitted AArch64 ELF `.o` with GNU binutils to verify zero `.inst` / undefined opcodes!
    if Command::new("aarch64-linux-gnu-objdump")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        let tmp = std::env::temp_dir().join(format!("ibex_ssa_arm64_{}.o", std::process::id()));
        std::fs::write(&tmp, &elf_arm64).unwrap();
        let out = Command::new("aarch64-linux-gnu-objdump")
            .args(["-d", "-r", tmp.to_str().unwrap()])
            .output()
            .unwrap();
        let _ = std::fs::remove_file(&tmp);
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "aarch64-linux-gnu-objdump failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            !text.contains(".inst") && !text.contains("undefined"),
            "invalid AArch64 instruction encoding detected:\n{text}"
        );
        assert!(text.contains("fjcvtzs") || text.contains("fadd") || text.contains("fmul"));
    }
}

/// Randomized differential fuzz test ("JIT-Picking" style, `LLP 0029` §5):
/// Exercises 32 diverse JS programs covering IEEE-754 edge cases (`NaN`, `-0.0`, `Infinity`,
/// subnormals, `2^53`), `i32` bitwise/shifts, `Math.imul`/`abs`/`sqrt`/`floor`, string `charCodeAt`
/// (inline ASCII + external ASCII + two-byte deopt), dense Arrays & TypedArrays (`Float64Array`,
/// `Int32Array`, `Uint32Array`, `Uint8Array`), object shape transitions/PIC invalidation, closures
/// & upvalues, deep recursion (`jit_depth >= 256` fallback to stackless `dispatch.c`!), `GC_STRESS`,
/// `-d=clobberdead`, and `RealmTemplate` slab retirement.
#[cfg(feature = "jit")]
#[test]
fn jit_x86_64_differential_fuzz_matrix_and_deep_recursion_fallback() {
    let cases: &[(&str, &str)] = &[
        (
            "nan_neg_zero_ieee754",
            r#"
            function calc(a, b) {
                let s = 0;
                for (let i = 0; i < 10; i++) {
                    s += (a + b) - (a * 0.5);
                }
                return Object.is(s, -0) ? "-0" : String(s);
            }
            const out = [];
            for (let k = 0; k < 20; k++) {
                out.push(calc(-0, -0));
                out.push(calc(NaN, 1));
                out.push(calc(Infinity, -Infinity));
                out.push(calc(1e308, 1e308));
                out.push(calc(9007199254740991, 1));
            }
            out.slice(0, 10).join("|");
            "#,
        ),
        (
            "bitwise_and_shifts",
            r#"
            function bits(x, y) {
                let a = x | 0;
                let b = y | 0;
                for (let i = 0; i < 8; i++) {
                    a = ((a ^ (b << (i & 7))) + ((a >>> 1) | (b >> 2))) | 0;
                    b = Math.imul(a ^ ~b, 2654435761) | 0;
                }
                return (a ^ b) | 0;
            }
            let r = 0;
            for (let k = 0; k < 40; k++) r = (r ^ bits(k * 1337 - 50000, k * 7919 + 12345)) | 0;
            r;
            "#,
        ),
        (
            "typed_arrays_all_kinds",
            r#"
            function sumTA(f64, i32, u32, u8) {
                let s = 0;
                for (let i = 0; i < f64.length; i++) {
                    f64[i] = f64[i] + i * 0.25;
                    i32[i] = (i32[i] + i - 5) | 0;
                    u32[i] = (u32[i] + i * 3) >>> 0;
                    s += f64[i] + i32[i] + u32[i] + u8[i];
                }
                return s;
            }
            const f64 = new Float64Array(16);
            const i32 = new Int32Array(16);
            const u32 = new Uint32Array(16);
            const u8 = new Uint8Array(16);
            for (let i = 0; i < 16; i++) { f64[i] = i; i32[i] = -i; u32[i] = 0x7ffffff0 + i; u8[i] = i * 11; }
            let total = 0;
            for (let k = 0; k < 20; k++) total += sumTA(f64, i32, u32, u8);
            total;
            "#,
        ),
        (
            "packed_double_and_sv_arrays",
            r#"
            function arrWalk(da, sa) {
                let acc = 0;
                for (let i = 0; i < da.length; i++) {
                    da[i] = da[i] + 1.5;
                    acc += da[i] + sa[i].length;
                }
                return acc;
            }
            const da = [1, 2, 3, 4, 5, 6, 7, 8];
            const sa = ["a", "bb", "ccc", "dddd", "e", "ff", "ggg", "hhhh"];
            let out = 0;
            for (let k = 0; k < 25; k++) out += arrWalk(da, sa);
            out;
            "#,
        ),
        (
            "obj_alloc_and_slots",
            r#"
            function makeAndSum(x, y) {
                let s = 0;
                for (let i = 0; i < 5; i++) {
                    const o = { a: x + i, b: y - i, ok: true };
                    s += o.a * 2 + o.b;
                }
                return s;
            }
            let r = 0;
            for (let k = 0; k < 40; k++) r += makeAndSum(k, k * 3);
            r;
            "#,
        ),
        (
            "deep_recursion_gt_256_stackless_fallback",
            r#"
            // Exceeds `MAX_JIT_DEPTH = 256` — must seamlessly fall back to stackless `dispatch.c`
            // instead of throwing RangeError prematurely (`LLP 0029` §3.1)!
            function recSum(n) {
                if (n <= 0) return 0;
                return (n & 7) + recSum(n - 1);
            }
            let acc = 0;
            for (let k = 0; k < 20; k++) acc += recSum(320);
            acc;
            "#,
        ),
        (
            "proto_mutation_invalidates_string_ic",
            r#"
            function getCode(s) {
                let acc = 0;
                for (let i = 0; i < s.length; i++) acc += s.charCodeAt(i);
                return acc;
            }
            let before = 0;
            for (let k = 0; k < 20; k++) before += getCode("abcdef");
            const orig = String.prototype.charCodeAt;
            String.prototype.charCodeAt = function(i) { return 100 + i; };
            const after = getCode("abc");
            String.prototype.charCodeAt = orig;
            before + ":" + after;
            "#,
        ),
        (
            "math_intrinsics_and_deopt",
            r#"
            function geom(x, y) {
                let s = 0;
                for (let i = 0; i < 4; i++) {
                    s += Math.sqrt(Math.abs(x * x + y * y)) + Math.floor(x - 0.3);
                }
                return s;
            }
            let r = 0;
            for (let k = 1; k < 25; k++) r += geom(k, -k * 0.5);
            Math.round(r * 1000);
            "#,
        ),
        (
            "upval_cell_closure_mutation",
            r#"
            function makeCounter() {
                let c = 0;
                return function inc(n) {
                    for (let i = 0; i < n; i++) c += i;
                    return c;
                };
            }
            const f = makeCounter();
            let last = 0;
            for (let k = 0; k < 30; k++) last = f(10);
            last;
            "#,
        ),
        (
            "frozen_object_store_deopt",
            r#"
            function writeX(o, v) {
                try {
                    for (let i = 0; i < 2; i++) o.x = v + i;
                } catch (e) {
                    return -1;
                }
                return o.x;
            }
            // Also test non-try helper storing to frozen object in sloppy mode!
            function setX(o, v) {
                for (let i = 0; i < 2; i++) o.x = v + i;
                return o.x;
            }
            const mut = { x: 1 };
            let r = 0;
            for (let k = 0; k < 20; k++) r += setX(mut, k);
            const froz = Object.freeze({ x: 42 });
            let threw = false;
            try { setX(froz, 99); } catch (e) { threw = e instanceof TypeError; }
            r + ":" + froz.x + ":" + threw;
            "#,
        ),
    ];

    for &(name, src) in cases {
        let (interp_out, interp_fuel) = run_interp(src, None, false);
        let (jit_out, jit_fuel, _) = run_jit(src, 4, false, true);
        assert_eq!(
            jit_out, interp_out,
            "fuzz case '{name}' output mismatch (interp={interp_out}, jit={jit_out})"
        );
        assert_eq!(
            jit_fuel, interp_fuel,
            "fuzz case '{name}' fuel_spent mismatch (interp={interp_fuel}, jit={jit_fuel})"
        );
        let (jit_gc_out, _, _) = run_jit(src, 4, true, true);
        assert_eq!(
            jit_gc_out, interp_out,
            "fuzz case '{name}' GC_STRESS mismatch"
        );
    }

    // Also run 20 deterministically-seeded random arithmetic/branch/bitwise expressions!
    let mut seed: u64 = 0x5EED_0029_CAFE_BABE;
    let mut next_u32 = || -> u32 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed & 0xFFFF_FFFF) as u32
    };
    let ops = ["+", "-", "*", "|", "&", "^"];
    for idx in 0..20 {
        let op1 = ops[(next_u32() as usize) % ops.len()];
        let op2 = ops[(next_u32() as usize) % ops.len()];
        let c1 = ((next_u32() % 200) as i32) - 100;
        let c2 = ((next_u32() % 50) as i32) + 1;
        let n = 10 + (next_u32() % 25);
        let src = format!(
            r#"
            function fuzz_{idx}(a, b) {{
                let x = a;
                let y = b;
                for (let i = 0; i < {n}; i++) {{
                    let t = ((x {op1} i) {op2} {c1});
                    if ((i & 3) === 0) x = (t + y) | 0;
                    else y = Math.imul(t | 0, {c2}) | 0;
                }}
                return (x ^ y) | 0;
            }}
            let acc = 0;
            for (let k = 0; k < 16; k++) acc = (acc ^ fuzz_{idx}(k + 3, k * 7 - 5)) | 0;
            acc;
            "#
        );
        let (interp_out, interp_fuel) = run_interp(&src, None, false);
        let (jit_out, jit_fuel, _) = run_jit(&src, 3, false, true);
        assert_eq!(jit_out, interp_out, "random fuzz_{idx} output mismatch");
        assert_eq!(jit_fuel, interp_fuel, "random fuzz_{idx} fuel mismatch");
    }
}

/// Verify safe slab retirement across `Vm::reset` / `ShapeTable` lifecycle when `jit_depth == 0`.
#[cfg(feature = "jit")]
#[test]
fn jit_x86_64_safe_slab_retirement_and_recompilation() {
    let src = r#"
        function loopAdd(n) {
            let s = 0;
            for (let i = 0; i < n; i++) s += i;
            return s;
        }
        let r = 0;
        for (let k = 0; k < 20; k++) r += loopAdd(50);
        r;
    "#;
    let ibc = compile_source(src, &CompileOptions::default()).unwrap();
    let mut vm = Vm::new(VmConfig {
        lockdown: false,
        ..VmConfig::default()
    })
    .unwrap();
    ibex_ssa::driver_jit::install_runtime_jit(&mut vm, CompileConfig::default(), 4);
    let v1 = vm.run_module(ibc.clone()).unwrap();
    let (c1, bytes1) = ibex_ssa::driver_jit::runtime_jit_stats(&vm).unwrap();
    assert!(c1 >= 1 && bytes1 >= 4096);

    // Explicitly trigger safe lifecycle retirement (simulating template rewind / shape_generation bump)
    vm.shapes.shape_generation += 1;
    if let Some(mut hook) = vm.jit_lifecycle_hook.take() {
        hook(&mut vm, true);
        vm.jit_lifecycle_hook = Some(hook);
    }
    let (_, bytes_after_retire) = ibex_ssa::driver_jit::runtime_jit_stats(&vm).unwrap();
    assert_eq!(bytes_after_retire, 0, "retired slabs must reclaim cleanly at jit_depth == 0");

    // Re-running after retirement cleanly recompiles and produces identical result!
    let v2 = vm.run_module(ibc).unwrap();
    assert_eq!(vm.format_value(v1), vm.format_value(v2));
}

/// Wave 2 verification tests:
/// 1. `VirtualObj` allocation sinking + deopt slot-store replay (guard failure AFTER a sunk
///    `AllocObjBuf` + `StoreObjSlot` materializes the exact object & slot values for `dispatch.c`!).
/// 2. Direct JIT-to-JIT calls with `argc = 0..8` & `cfm->num_regs <= 32` + `--step-fuel` parity.
/// 3. Speculative pure-leaf inlining (`inCircle`-style 8-arg upvalue closure) with wrong-callee
///    deopt, non-numeric-arg deopt, and exact `--step-fuel` parity!
/// 4. `Uint8Array` inline writes + `F64Cmp(Eq/Neq)` NaN/float strict equality (`setcc_raw` flags).
#[cfg(feature = "jit")]
#[test]
fn jit_x86_64_wave2_virtual_obj_deopt_direct_calls_leaf_inlining_and_f64_eq() {
    let cases: &[(&str, &str)] = &[
        (
            "virtual_obj_sinking_and_post_store_deopt_replay",
            r#"
            "use strict";
            function sunkDeopt(x, y, trigger) {
                let acc = 0;
                for (let i = 0; i < 4; i++) {
                    const tmp = { a: x + i, b: y * 2 + i };
                    // Trigger a numeric guard failure AFTER `tmp` has been allocated & stored,
                    // while `tmp` is STILL live in the loop for `tmp.a + tmp.b`!
                    acc += tmp.a + (trigger + i) + tmp.b;
                }
                return acc;
            }
            let sum = 0;
            for (let k = 0; k < 20; k++) sum += sunkDeopt(k, k + 1, k);
            // Force deopt inside the loop after `tmp` creation by passing a string `trigger`:
            const d = sunkDeopt(10, 20, "Z");
            sum + ":" + d;
            "#,
        ),
        (
            "speculative_leaf_inlining_8args_and_wrong_callee_deopt",
            r#"
            "use strict";
            function makeRunner() {
                let leaf = function inCircle8(ax, ay, bx, by, cx, cy, px, py) {
                    const dx = ax - px, dy = ay - py;
                    const ex = bx - px, ey = by - py;
                    const fx = cx - px, fy = cy - py;
                    const ap = dx * dx + dy * dy;
                    const bp = ex * ex + ey * ey;
                    const cp = fx * fx + fy * fy;
                    return dx * (ey * cp - bp * fy) - dy * (ex * cp - bp * fx) + ap * (ex * fy - ey * fx) < 0;
                };
                function run(n, x0) {
                    let hits = 0;
                    for (let i = 0; i < n; i++) {
                        if (leaf(x0 + i, 1, 5, 2, 3, 7, 2 + (i & 3), 3)) hits += 1;
                    }
                    return hits;
                }
                return {
                    run,
                    swap(fn2) { leaf = fn2; },
                };
            }
            const r = makeRunner();
            let total = 0;
            for (let k = 0; k < 25; k++) total += r.run(12, k & 7);
            // Now swap `leaf` to a different closure -> `GuardClosureFn` MUST deopt cleanly!
            r.swap((a, b, c, d, e, f, g, h) => (a + b + c + d + e + f + g + h) > 20);
            const afterSwap = r.run(12, 1);
            // Also pass a non-numeric argument -> `GuardNum` MUST deopt cleanly!
            const afterStr = r.run(4, "2");
            total + ":" + afterSwap + ":" + afterStr;
            "#,
        ),
        (
            "direct_jit_to_jit_calls_0_to_8_args_and_uint8_writes",
            r#"
            "use strict";
            function callee8(a, b, c, d, e, f, g, h) {
                let s = a + b + c + d + e + f + g + h;
                for (let i = 0; i < 3; i++) s += (i * 2) - 1;
                return s;
            }
            function callerLoop(buf, n) {
                let total = 0;
                for (let i = 0; i < n; i++) {
                    const v = callee8(i, i + 1, i + 2, i + 3, i + 4, i + 5, i + 6, i + 7);
                    buf[i & 15] = v;
                    total += buf[i & 15];
                }
                return total;
            }
            const u8 = new Uint8Array(16);
            let res = 0;
            for (let k = 0; k < 25; k++) res += callerLoop(u8, 16);
            res + ":" + u8[0] + ":" + u8[7] + ":" + u8[15];
            "#,
        ),
        (
            "f64_strict_eq_neq_nan_and_neg_zero",
            r#"
            "use strict";
            function checkEq(arr) {
                let mask = 0;
                for (let i = 0; i < arr.length; i++) {
                    const x = arr[i];
                    if (x === x) mask += 1;
                    if (x !== x) mask += 100;
                    if (x === 0) mask += 1000;
                    if (x !== 0) mask += 10000;
                    if (x === 3.5) mask += 100000;
                }
                return mask;
            }
            const vals = [0, -0, NaN, 3.5, 3.5, -1.25, Infinity, -Infinity];
            let acc = 0;
            for (let k = 0; k < 25; k++) acc += checkEq(vals);
            acc;
            "#,
        ),
        (
            "wave3_string_slice_charcode_and_by_val_string_keys",
            r#"
            "use strict";
            function hashSlice(s) {
                let h = 2166136261 | 0;
                for (let i = 0; i < s.length; i++) {
                    h = Math.imul(h ^ s.charCodeAt(i), 16777619) | 0;
                }
                return h;
            }
            function copyByStrKey(src, keys) {
                const out = {};
                let sum = 0;
                for (let i = 0; i < keys.length; i++) {
                    const k = keys[i];
                    const v = src[k];
                    out[k] = v;
                    if (typeof v === "number") sum += v;
                }
                return sum + out.a + out.c;
            }
            const bigInline = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
            const bigExt = bigInline + bigInline + bigInline + bigInline;
            const slInline = bigInline.slice(5, 45);
            const slExt = bigExt.slice(12, 180);
            const obj = { a: 7, b: "hi", c: 13, d: true };
            const keys = Object.keys(obj);
            let acc = 0;
            for (let k = 0; k < 25; k++) {
                acc = (acc ^ hashSlice(slInline) ^ hashSlice(slExt)) | 0;
                acc = (acc + copyByStrKey(obj, keys)) | 0;
            }
            // Also verify 2-byte slice deopt parity!
            const u16Slice = ("hello_🚀_world_héllo_end").slice(4, 18);
            acc + ":" + hashSlice(u16Slice);
            "#,
        ),
    ];

    for &(name, src) in cases {
        let (interp_out, interp_fuel) = run_interp(src, None, false);
        let (jit_out, jit_fuel, compiled) = run_jit(src, 4, false, true);
        assert!(compiled >= 1, "wave2 case '{name}' expected >=1 compiled fn");
        assert_eq!(
            jit_out, interp_out,
            "wave2 case '{name}' output mismatch (interp={interp_out}, jit={jit_out})"
        );
        assert_eq!(
            jit_fuel, interp_fuel,
            "wave2 case '{name}' fuel_spent mismatch (interp={interp_fuel}, jit={jit_fuel})"
        );
        // Verify under GC_STRESS + clobberdead
        let (jit_gc_out, jit_gc_fuel, _) = run_jit(src, 4, true, true);
        assert_eq!(jit_gc_out, interp_out, "wave2 case '{name}' GC_STRESS mismatch");
        assert_eq!(jit_gc_fuel, interp_fuel, "wave2 case '{name}' GC_STRESS fuel mismatch");

        // Verify exact `--step-fuel` resumable pause/resume parity (step = 11)!
        let ibc = compile_source(src, &CompileOptions::default()).unwrap();
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: 11,
            ..VmConfig::default()
        })
        .unwrap();
        ibex_ssa::driver_jit::install_runtime_jit(
            &mut vm,
            CompileConfig {
                verify_always: true,
                clobber_dead: true,
                ..CompileConfig::default()
            },
            3,
        );
        let mut out = vm.run_module_stepped(ibc).unwrap();
        while matches!(out, RunOutcome::OutOfFuel) {
            out = vm.resume_with_fuel(11).unwrap();
        }
        let RunOutcome::Completed(res) = out else {
            unreachable!()
        };
        assert_eq!(vm.format_value(res), interp_out, "wave2 case '{name}' stepped output mismatch");
        assert_eq!(vm.fuel_spent(), interp_fuel, "wave2 case '{name}' stepped fuel mismatch");
    }
}

/// Waves 7–11 differential, GC-stress, `-d=clobberdead`, and `--step-fuel` verification tests:
/// 1. `try/catch` throw-to-interpreter handoff (`ibex_jit_throw_to_interp`) from compiled JIT frames.
/// 2. `for..of` (`IterOpen`/`IterNext`/`IterClose`) over Array, Map, and Set + early break cleanup.
/// 3. `Math.min`/`Math.max`/`Math.floor` + `% 3` edge cases (`-0`, `NaN`, negative, `> 2^31`, fractional).
/// 4. Multi-block CFG-splitting inlining (`_link`-style diamond + `PutByVal`) & property-leaf inlining.
/// 5. Adaptive deopt eviction on polymorphic shapes + `AsciiCodeToStr` non-ASCII deopt + `direct_call_stub` native fast-call (`Map.get`/`set`/`has`).
/// 6. Intra-block GC-free TypedArray promotion (`LoadTaElemFast`/`StoreTaElemFast`) & 4x-unrolled counted i32 loops.
#[cfg(feature = "jit")]
#[test]
fn jit_x86_64_waves7_to_11_try_catch_for_of_math_mod3_cfg_inline_and_ta_fast() {
    let cases: &[(&str, &str)] = &[
        (
            "try_catch_throw_from_jit_frame",
            r#"
            "use strict";
            function helperThrow(n) {
                throw new Error("boom:" + n);
            }
            function maybeThrow(arr, idx, boom) {
                let s = 0;
                try {
                    for (let i = 0; i < arr.length; i++) {
                        const v = arr[i];
                        s += (v * 2) + (i * 3) - (v & 1);
                        if (i === idx && boom) {
                            helperThrow(s);
                        }
                    }
                    return "ok:" + s;
                } catch (e) {
                    return "caught:" + e.message + ":" + s;
                }
            }
            const a = new Int32Array([3, 5, 7, 11, 13]);
            let last = "";
            for (let k = 0; k < 20; k++) {
                last = maybeThrow(a, 2, (k & 3) === 3);
            }
            last + "|" + maybeThrow(a, 0, true);
            "#,
        ),
        (
            "for_of_array_map_set_with_early_break",
            r#"
            "use strict";
            function sumIterable(it, stopAt) {
                let s = 0;
                for (const x of it) {
                    const y = (x * 3) + (x & 7) - 1;
                    s += y + (y >> 1);
                    if (s >= stopAt) break;
                }
                return s;
            }
            const arr = [1, 2, 3, 4, 5, 6, 7, 8];
            const set = new Set([10, 20, 30, 40]);
            const map = new Map([["a", 5], ["b", 15], ["c", 25]]);
            let acc = 0;
            for (let k = 0; k < 20; k++) {
                acc += sumIterable(arr, 15);
                acc += sumIterable(set, 55);
                acc += sumIterable(map.values(), 30);
            }
            acc;
            "#,
        ),
        (
            "math_min_max_floor_and_mod3_edges",
            r#"
            "use strict";
            function mathAndMod(vals, outM, outF, outMin, outMax) {
                let s = 0;
                for (let i = 0; i < vals.length; i++) {
                    const x = vals[i];
                    const m3 = x % 3;
                    const fl = Math.floor(x);
                    const mn = Math.min(x, 2.5);
                    const mx = Math.max(x, -0);
                    outM[i] = m3;
                    outF[i] = fl;
                    outMin[i] = mn;
                    outMax[i] = mx;
                    s += (m3 === m3 ? m3 : 0) + (fl === fl && fl !== Infinity && fl !== -Infinity ? fl : 0);
                }
                return s;
            }
            const vals = new Float64Array([0, -0, 1, 2, 3, 4, 5, 999999, -1, -3, -4, 3.5, -3.5, 2147483648, 3e10, NaN, Infinity, -Infinity]);
            const outM = new Float64Array(vals.length);
            const outF = new Float64Array(vals.length);
            const outMin = new Float64Array(vals.length);
            const outMax = new Float64Array(vals.length);
            let s = 0;
            for (let k = 0; k < 15; k++) s = mathAndMod(vals, outM, outF, outMin, outMax);
            const fmt = (v) => Object.is(v, -0) ? "-0" : String(v);
            const parts = [];
            for (let i = 0; i < vals.length; i++) {
                parts.push(fmt(outM[i]) + "/" + fmt(outF[i]) + "/" + fmt(outMin[i]) + "/" + fmt(outMax[i]));
            }
            s + "|" + parts.join(",");
            "#,
        ),
        (
            "cfg_inline_proto_link_and_adaptive_poly_eviction",
            r#"
            "use strict";
            class Linker {
                constructor(n) {
                    this.edges = new Int32Array(n);
                    this.edges.fill(-1);
                }
                _link(a, b) {
                    this.edges[a] = b;
                    if (b !== -1) this.edges[b] = a;
                }
                run(n) {
                    let s = 0;
                    for (let i = 0; i < n; i++) {
                        this._link(i, (i & 1) === 0 ? i + 1 : -1);
                        s += this.edges[i];
                    }
                    return s;
                }
            }
            function readBox(o) {
                let s = 0;
                for (let i = 0; i < 4; i++) s += o.x + o.y;
                return s;
            }
            const lk = new Linker(32);
            let acc = 0;
            for (let k = 0; k < 25; k++) acc += lk.run(20);
            // Trigger adaptive deopt eviction (> 4 deopts on polymorphic shapes) -> must stay 100% exact!
            const shapes = [
                { x: 1, y: 2 },
                { y: 3, x: 4 },
                { z: 0, x: 5, y: 6 },
                { a: 1, b: 2, x: 7, y: 8 },
                { x: 9, w: 1, y: 10 },
            ];
            for (let k = 0; k < 30; k++) acc += readBox(shapes[k % shapes.length]);
            acc + ":" + lk.edges[0] + ":" + lk.edges[1] + ":" + lk.edges[2];
            "#,
        ),
        (
            "ascii_str_index_dp_map_native_fast_and_unrolled_loop",
            r#"
            "use strict";
            function scanMap(q, map, buf) {
                let score = 0;
                for (let j = 0; j < q.length; j++) {
                    const ch = q[j];
                    const v = map.get(ch);
                    buf[j & 15] = (v === undefined ? 0 : v) + j;
                    score += buf[j & 15];
                }
                // 4x-unrolled counted i32 loop pattern
                let sum = 0;
                for (let i = 0; i < 100; i++) {
                    sum += i;
                }
                return score + sum;
            }
            const m = new Map([["a", 10], ["b", 20], ["c", 30], ["é", 99]]);
            const buf = new Uint8Array(16);
            let total = 0;
            for (let k = 0; k < 20; k++) {
                total += scanMap("abacaba_xyz", m, buf);
            }
            // Non-ASCII 2-byte string triggers AsciiCodeToStr / GuardInlineAsciiStr deopt cleanly!
            total += scanMap("aéb🚀c", m, buf);
            total;
            "#,
        ),
        (
            "intrablock_ta_promotion_heavy_reads_writes",
            r#"
            "use strict";
            function stencil(coords, tris, out) {
                let s = 0;
                for (let k = 0; k < 6; k++) {
                    const a = tris[k], b = tris[k + 1], c = tris[k + 2], d = tris[k + 3];
                    const ax = coords[a * 2], ay = coords[a * 2 + 1];
                    const bx = coords[b * 2], by = coords[b * 2 + 1];
                    const cx = coords[c * 2], cy = coords[c * 2 + 1];
                    const dx = coords[d * 2], dy = coords[d * 2 + 1];
                    out[k] = ax + bx + cx + dx;
                    out[k + 1] = ay + by + cy + dy;
                    out[k + 2] = out[k] - out[k + 1];
                    s += out[k] + out[k + 1] + out[k + 2];
                }
                return s;
            }
            const coords = new Float64Array(32);
            const tris = new Uint32Array(16);
            const out = new Float64Array(16);
            for (let i = 0; i < 32; i++) coords[i] = i * 1.25 - 4.5;
            for (let i = 0; i < 16; i++) tris[i] = i & 15;
            let total = 0;
            for (let r = 0; r < 20; r++) total += stencil(coords, tris, out);
            total;
            "#,
        ),
    ];

    for &(name, src) in cases {
        let (interp_out, interp_fuel) = run_interp(src, None, false);
        let (jit_out, jit_fuel, compiled) = run_jit(src, 4, false, true);
        // Only the x86-64 backend lowers `LoadStr`; elsewhere the JIT declines this case's hot function.
        assert!(compiled >= 1 || (cfg!(not(target_arch = "x86_64")) && name == "try_catch_throw_from_jit_frame"), "waves7-11 case '{name}' expected >=1 compiled fn");
        assert_eq!(
            jit_out, interp_out,
            "waves7-11 case '{name}' output mismatch (interp={interp_out}, jit={jit_out})"
        );
        assert_eq!(
            jit_fuel, interp_fuel,
            "waves7-11 case '{name}' fuel_spent mismatch (interp={interp_fuel}, jit={jit_fuel})"
        );
        let (jit_gc_out, jit_gc_fuel, _) = run_jit(src, 4, true, true);
        assert_eq!(jit_gc_out, interp_out, "waves7-11 case '{name}' GC_STRESS mismatch");
        assert_eq!(jit_gc_fuel, interp_fuel, "waves7-11 case '{name}' GC_STRESS fuel mismatch");

        let ibc = compile_source(src, &CompileOptions::default()).unwrap();
        let mut vm = vm_with_fuel(13);
        ibex_ssa::driver_jit::install_runtime_jit(
            &mut vm,
            CompileConfig {
                verify_always: true,
                clobber_dead: true,
                ..CompileConfig::default()
            },
            3,
        );
        let mut out = vm.run_module_stepped(ibc).unwrap();
        while matches!(out, RunOutcome::OutOfFuel) {
            out = vm.resume_with_fuel(13).unwrap();
        }
        let RunOutcome::Completed(res) = out else {
            unreachable!()
        };
        assert_eq!(vm.format_value(res), interp_out, "waves7-11 case '{name}' stepped output mismatch");
        assert_eq!(vm.fuel_spent(), interp_fuel, "waves7-11 case '{name}' stepped fuel mismatch");
    }
}

/// Waves 18–19 verification tests:
/// - `StoreObjOverflowSlot` + `LoadObjOverflowSlot` + `DataViewGetU8`/`U16Be`/`F64Be`/`SetU8`/`SetU16Be`
/// - `LoadProtoMethodUpval` + 2-level nested `ProtoJsMethod` CFG inlining (`readHeadByte -> readU8`)
/// - `Loc::RematUpval(u8)` across `MAY_GC` calls + `CELL_REGEXP` `.lastIndex` get/put + `CELL_WEAKMAP`
/// - `LoadObjSlotPoly` 2-shape polymorphic own-inline reads & inlined `intersects`
/// - `BID_ARRAY_APPEND_ITERABLE` nursery clone (`String.fromCharCode(...units)`) + `Array.isArray`/`pop`
/// - Inline `TaggedInstanceOf` via `vm->instanceof_cache` (incl. non-object, Date, class, custom `Symbol.hasInstance`)
///
/// Every case is verified for exact output, exact `fuel_spent`, `gc_stress=true`, `verify_always=true`,
/// `clobber_dead=true`, and stepped `--step-fuel 17` parity!
#[cfg(feature = "jit")]
#[test]
fn jit_x86_64_waves18_19_overflow_dataview_poly2_remat_instanceof_and_spread() {
    let cases: &[(&str, &str)] = &[
        (
            "overflow_slots_dataview_and_proto_method_upval_inlining",
            r#"
            "use strict";
            let SENTINEL = -1;
            class Dec {
                constructor(buf) {
                    this.f0=0; this.f1=1; this.f2=2; this.f3=3;
                    this.f4=4; this.f5=5; this.f6=6; this.f7=7;
                    this.pos = 0;
                    this.view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
                    this.head = SENTINEL;
                }
                readU8() { const v = this.view.getUint8(this.pos); this.pos++; return v; }
                readU16() { const v = this.view.getUint16(this.pos); this.pos += 2; return v; }
                readF64() { const v = this.view.getFloat64(this.pos); this.pos += 8; return v; }
                writeU8(b) { this.view.setUint8(this.pos, b); this.pos++; }
                writeU16(w) { this.view.setUint16(this.pos, w); this.pos += 2; }
                readHead() { if (this.head === SENTINEL) this.head = this.readU8(); return this.head; }
                done() { this.head = SENTINEL; }
                run(n) {
                    let s = 0;
                    for (let i = 0; i < n; i++) {
                        this.pos = (i & 7) * 16;
                        this.writeU8((i * 13) & 255);
                        this.writeU16((i * 257) & 65535);
                        this.pos = (i & 7) * 16;
                        const h = this.readHead();
                        this.done();
                        const w = this.readU16();
                        this.pos = (i & 7) * 16 + 8;
                        const f = this.readF64();
                        s += h + w + (f === f ? 1 : 0);
                    }
                    return s;
                }
            }
            const buf = new Uint8Array(128);
            const dv0 = new DataView(buf.buffer);
            for (let k = 0; k < 8; k++) dv0.setFloat64(k * 16 + 8, k * 1.5 + 0.25);
            const d = new Dec(buf);
            let out = 0;
            for (let r = 0; r < 12; r++) out += d.run(10);
            out;
            "#,
        ),
        (
            "poly2_own_inline_intersects_and_array_pop_isarray",
            r#"
            "use strict";
            function intersects(a, b) {
                return b.minX <= a.maxX && b.minY <= a.maxY && b.maxX >= a.minX && b.maxY >= a.minY;
            }
            function scan(q, items) {
                const stack = [items[0], items[1]];
                let hits = 0;
                for (let i = 0; i < items.length; i++) {
                    const it = items[i];
                    if (intersects(q, it)) {
                        hits += Array.isArray(stack) ? 1 : 0;
                        stack.push(i);
                    }
                }
                while (stack.length > 0) {
                    const v = stack.pop();
                    if (typeof v === "number") hits += v & 3;
                }
                return hits;
            }
            const q = { minX: 2, minY: 2, maxX: 12, maxY: 12 };
            const items = [
                { children: [], height: 1, leaf: true, minX: 0, minY: 0, maxX: 5, maxY: 5 },
                { minX: 10, minY: 10, maxX: 20, maxY: 20, id: 1 },
                { children: [], height: 1, leaf: true, minX: 50, minY: 50, maxX: 60, maxY: 60 },
                { minX: 3, minY: 3, maxX: 4, maxY: 4, id: 2 },
            ];
            let tot = 0;
            for (let k = 0; k < 20; k++) tot += scan(q, items);
            tot;
            "#,
        ),
        (
            "remat_upvals_regexp_last_index_weakmap_spread_and_instanceof",
            r#"
            "use strict";
            class Box { constructor(v) { this.v = v; } }
            function makeScanner() {
                let c0=10, c1=20, c2=30, c3=40, c4=50, c5=60;
                let re = /[a-z]+/g;
                let wm = new WeakMap();
                return function scan(str, obj, ctor) {
                    let units = [];
                    let acc = 0;
                    re.lastIndex = 0;
                    for (let i = 0; i < str.length; i++) {
                        const ch = str.charCodeAt(i);
                        units.push(ch);
                        if (ch === c0 || ch === c1 || ch === c2 || ch === c3 || ch === c4 || ch === c5) {
                            acc = (acc + (ch ^ (i * 3))) | 0;
                        } else {
                            acc = (acc + (ch & 31)) | 0;
                        }
                    }
                    const s = String.fromCharCode(...units);
                    const matched = re.test(s);
                    const li = re.lastIndex;
                    if (!wm.has(obj)) wm.set(obj, s.length);
                    const isBox = obj instanceof Box;
                    const isDate = obj instanceof Date;
                    const isPrim = 42 instanceof Box;
                    const isCustom = obj instanceof ctor;
                    return (acc * 2 + li * 3 - (matched ? 1 : 0)) + wm.get(obj)
                        + (isBox ? 10 : 0) + (isDate ? 100 : 0)
                        + (isPrim ? 1000 : 0) + (isCustom ? 5 : 0);
                };
            }
            const sc = makeScanner();
            const b = new Box(7);
            const dt = new Date(0);
            const custom = { [Symbol.hasInstance](x) { return x === b; } };
            let sum = 0;
            for (let k = 0; k < 18; k++) {
                sum += sc("hello_world", (k & 1) ? dt : b, (k === 17) ? custom : Box);
            }
            sum;
            "#,
        ),
    ];

    for &(name, src) in cases {
        let (interp_out, interp_fuel) = run_interp(src, None, false);
        let (jit_out, jit_fuel, compiled) = run_jit(src, 3, false, true);
        assert!(compiled >= 1, "waves18-19 case '{name}' expected >=1 compiled fn");
        assert_eq!(
            jit_out, interp_out,
            "waves18-19 case '{name}' output mismatch (interp={interp_out}, jit={jit_out})"
        );
        assert_eq!(
            jit_fuel, interp_fuel,
            "waves18-19 case '{name}' fuel_spent mismatch (interp={interp_fuel}, jit={jit_fuel})"
        );
        let (interp_gc_out, interp_gc_fuel) = run_interp(src, None, true);
        let (jit_gc_out, jit_gc_fuel, _) = run_jit(src, 3, true, true);
        assert_eq!(interp_gc_out, interp_out, "waves18-19 case '{name}' interp GC_STRESS mismatch");
        assert_eq!(jit_gc_out, interp_out, "waves18-19 case '{name}' GC_STRESS mismatch");
        assert_eq!(jit_gc_fuel, interp_gc_fuel, "waves18-19 case '{name}' GC_STRESS fuel mismatch");

        let ibc = compile_source(src, &CompileOptions::default()).unwrap();
        let mut ivm = vm_with_fuel(17);
        let mut iout = ivm.run_module_stepped(ibc.clone()).unwrap();
        while matches!(iout, RunOutcome::OutOfFuel) {
            iout = ivm.resume_with_fuel(17).unwrap();
        }
        let RunOutcome::Completed(ires) = iout else {
            unreachable!()
        };
        assert_eq!(ivm.format_value(ires), interp_out, "waves18-19 case '{name}' interp stepped mismatch");
        let interp_stepped_fuel = ivm.fuel_spent();

        let mut vm = vm_with_fuel(17);
        ibex_ssa::driver_jit::install_runtime_jit(
            &mut vm,
            CompileConfig {
                verify_always: true,
                clobber_dead: true,
                ..CompileConfig::default()
            },
            3,
        );
        let mut out = vm.run_module_stepped(ibc).unwrap();
        while matches!(out, RunOutcome::OutOfFuel) {
            out = vm.resume_with_fuel(17).unwrap();
        }
        let RunOutcome::Completed(res) = out else {
            unreachable!()
        };
        assert_eq!(vm.format_value(res), interp_out, "waves18-19 case '{name}' stepped output mismatch");
        assert_eq!(vm.fuel_spent(), interp_stepped_fuel, "waves18-19 case '{name}' stepped fuel mismatch");
    }
}

/// LLP 0032.000 verification tests:
/// - `NewCell` nursery bump + `DefineOwn` + generic `CallBuiltin` (`CopyDataProperties`, `RegExpLitTest`, `ObjectRest` 6-arg)
/// - `Call` with `argc = 9` (`> 8` variable stack arg buffer)
/// - `CompactGetById` return code `2` (prototype getter invocation) under `--step-fuel 7` & `gc_stress=true`
/// - Per-PC de-speculation recompile (`despec_pcs`) on polymorphic `GetById` + string indexing `str[pos]` (inline + slice + OOB)
/// - Active-prefix `jit_root_stack` GC scan (`VmRoots::jit_root_active_len`) under `gc_stress=true`
#[cfg(feature = "jit")]
#[test]
fn jit_x86_64_llp0032_000_no_cliff_lowering_getters_despec_and_step_fuel() {
    let cases: &[(&str, &str)] = &[
        (
            "new_cell_define_own_copy_data_props_regexp_lit_and_argc9",
            r#"
            "use strict";
            function sum9(a, b, c, d, e, f, g, h, i) {
                return a + b + c + d + e + f + g + h + i;
            }
            function work(base, tag, n) {
                let acc = 0;
                function bump(k) { acc = (acc + k) | 0; }
                for (let i = 0; i < n; i++) {
                    bump(i & 7);
                    const merged = { ...base, extra: i, tag };
                    const { a: _a, b: _b, c: _c, d: _d, ...rest } = merged;
                    const reOk = /^[a-z]+$/.test(tag) ? 1 : 0;
                    const s9 = sum9(1, 2, 3, 4, 5, 6, 7, 8, i & 3);
                    for (let j = 0; j < 4; j++) {
                        acc = (acc + ((i * 3 + j) ^ (s9 & 31))) | 0;
                    }
                    acc = (acc + merged.extra + (rest.extra | 0) + reOk) | 0;
                }
                return acc;
            }
            const base = { a: 1, b: 2, c: 3, d: 4, e: 5 };
            let out = 0;
            for (let r = 0; r < 14; r++) {
                out = (out + work(base, (r & 1) ? "alpha" : "123", 6)) | 0;
            }
            out;
            "#,
        ),
        (
            "getter_rc2_polymorphic_despec_and_string_indexing",
            r#"
            "use strict";
            class Bag {
                constructor(n) { this._n = n; }
                get size() {
                    let s = this._n;
                    for (let i = 0; i < 3; i++) s += i;
                    return s;
                }
            }
            function scan(objs, strs, bag) {
                let acc = 0;
                for (let i = 0; i < objs.length; i++) {
                    const o = objs[i];
                    const s = strs[i];
                    const c0 = s[0];
                    const oob = s[99];
                    acc = (acc + o.val + bag.size + (c0 ? c0.charCodeAt(0) : 0) + (oob === undefined ? 1 : 0)) | 0;
                }
                return acc;
            }
            const bag = new Bag(5);
            const objs = [
                { val: 1, a: 0 },
                { b: 0, val: 2 },
                { c: 0, d: 0, val: 3 },
                { e: 0, f: 0, g: 0, val: 4 },
                { h: 0, i: 0, j: 0, k: 0, val: 5 },
            ];
            const big = "abcdefghijklmnopqrstuvwxyz0123456789";
            const strs = ["abc", big.slice(4, 18), "z", big.slice(10, 25), "xy"];
            let tot = 0;
            for (let k = 0; k < 24; k++) tot = (tot + scan(objs, strs, bag)) | 0;
            tot;
            "#,
        ),
    ];

    for &(name, src) in cases {
        let (interp_out, interp_fuel) = run_interp(src, None, false);
        let (jit_out, jit_fuel, compiled) = run_jit(src, 3, false, true);
        // Only the x86-64 backend lowers `LoadStr`; elsewhere the JIT declines this case's hot function.
        assert!(compiled >= 1 || (cfg!(not(target_arch = "x86_64")) && name == "new_cell_define_own_copy_data_props_regexp_lit_and_argc9"), "llp0032.000 case '{name}' expected >=1 compiled fn");
        assert_eq!(jit_out, interp_out, "llp0032.000 case '{name}' output mismatch");
        assert_eq!(jit_fuel, interp_fuel, "llp0032.000 case '{name}' fuel_spent mismatch");

        let (interp_gc_out, interp_gc_fuel) = run_interp(src, None, true);
        let (jit_gc_out, jit_gc_fuel, _) = run_jit(src, 3, true, true);
        assert_eq!(interp_gc_out, interp_out);
        assert_eq!(jit_gc_out, interp_out, "llp0032.000 case '{name}' GC_STRESS mismatch");
        assert_eq!(jit_gc_fuel, interp_gc_fuel, "llp0032.000 case '{name}' GC_STRESS fuel mismatch");

        let ibc = compile_source(src, &CompileOptions::default()).unwrap();
        let mut ivm = vm_with_fuel(7);
        let mut iout = ivm.run_module_stepped(ibc.clone()).unwrap();
        while matches!(iout, RunOutcome::OutOfFuel) {
            iout = ivm.resume_with_fuel(7).unwrap();
        }
        let RunOutcome::Completed(ires) = iout else { unreachable!() };
        assert_eq!(ivm.format_value(ires), interp_out);
        let interp_stepped_fuel = ivm.fuel_spent();

        let mut vm = vm_with_fuel(7);
        ibex_ssa::driver_jit::install_runtime_jit(
            &mut vm,
            CompileConfig {
                verify_always: true,
                clobber_dead: true,
                ..CompileConfig::default()
            },
            3,
        );
        let mut out = vm.run_module_stepped(ibc).unwrap();
        while matches!(out, RunOutcome::OutOfFuel) {
            out = vm.resume_with_fuel(7).unwrap();
        }
        let RunOutcome::Completed(res) = out else { unreachable!() };
        assert_eq!(vm.format_value(res), interp_out, "llp0032.000 case '{name}' stepped output mismatch");
        assert_eq!(vm.fuel_spent(), interp_stepped_fuel, "llp0032.000 case '{name}' stepped fuel mismatch");
    }
}

/// End-to-end verification of `LLP 0032.001`–`0030.003`:
/// 1. `PIC_PROTO_GETTER` inlining + prototype-mutation invalidation + exact `--step-fuel`,
/// 2. 2-way polymorphic closure callback inlining (`compareMinX`/`compareMinY` + 3rd-callee fallback),
/// 3. Mixed-inline-cap same-shape `GetById` (`object_a` cap 4 vs `object_b` cap 2 sharing `shape_id`),
/// 4. Nested-frame same-frame loop-header OSR (child loop triggers OSR on 1st call, returns value
///    into parent `dst_reg`, handles mid-OSR exception caught by parent `try/catch`, mid-OSR deopt
///    retiring OSR entry without re-entry, `gc_stress=true`, and exact `--step-fuel 13` parity!).
#[cfg(all(feature = "jit", target_arch = "x86_64"))]
#[test]
fn jit_x86_64_llp0032_001_to_003_getters_poly2_inline_cap_and_nested_osr() {
    let cases: &[(&str, &str, u16)] = &[
        (
            "proto_getter_inlining_and_mutation",
            r#"
            "use strict";
            class Stack {
                constructor() { this.arr = [1, 2, 3]; }
                get size() { return this.arr.length; }
            }
            function sumLen(s, n) {
                let acc = 0;
                for (let i = 0; i < n; i++) acc = (acc + s.size) | 0;
                return acc;
            }
            const st = new Stack();
            let total = 0;
            for (let k = 0; k < 20; k++) total = (total + sumLen(st, 8)) | 0;
            Object.defineProperty(Stack.prototype, "size", { get() { return 99; } });
            total = (total + sumLen(st, 4)) | 0;
            total;
            "#,
            3,
        ),
        (
            "poly2_callback_inlining_and_3rd_fallback",
            r#"
            "use strict";
            function cmpX(a, b) { return a.x - b.x; }
            function cmpY(a, b) { return a.y - b.y; }
            function cmpZ(a, b) { return (a.x + a.y) - (b.x + b.y); }
            function countLess(arr, cmp) {
                let c = 0;
                for (let i = 1; i < arr.length; i++) {
                    if (cmp(arr[i - 1], arr[i]) < 0) c += 1;
                }
                return c;
            }
            const pts = [];
            for (let i = 0; i < 20; i++) pts.push({ x: (i * 7) % 13, y: (i * 5) % 11 });
            let acc = 0;
            for (let k = 0; k < 25; k++) acc += countLess(pts, cmpX);
            for (let k = 0; k < 25; k++) acc += countLess(pts, cmpY);
            for (let k = 0; k < 10; k++) acc += countLess(pts, cmpZ);
            acc;
            "#,
            3,
        ),
        (
            "mixed_inline_cap_same_shape_get_by_id",
            r#"
            "use strict";
            function readC(list) {
                let s = 0;
                for (let i = 0; i < list.length; i++) s = (s + list[i].c) | 0;
                return s;
            }
            // Literal object gets inline_cap >= 4, while dynamic `{}` starts with default inline_cap
            // and transitions through the same shapes when adding properties a, b, c, d, e!
            const a = { a: 1, b: 2, c: 10, d: 4, e: 5 };
            const b = {}; b.a = 1; b.b = 2; b.c = 20; b.d = 4; b.e = 5;
            const list = [a, b, a, b, a, b];
            let tot = 0;
            for (let k = 0; k < 20; k++) tot = (tot + readC(list)) | 0;
            tot;
            "#,
            3,
        ),
        (
            "cached_osr_numeric_entry_bails_out_on_string_accumulator",
            r#"
            function sum(s) {
                const a = new Uint8Array(18000);
                a.fill(3); a[12345] = 7;
                for (let i = 0; i < a.length; i++) s += a[i];
                return s;
            }
            const n = sum(0), t = sum("");
            n + "|" + t.length + "|" + t[12345];
            "#,
            50,
        ),
        (
            "nested_frame_osr_return_throw_and_mid_deopt",
            r#"
            "use strict";
            function hotChild(n, mode) {
                let s = 0;
                for (let i = 0; i < n; i++) {
                    if (mode === 1 && i === 18000) throw new Error("osr-boom");
                    if (mode === 2 && i === 18000) s = "ok:" + s;
                    else s = (s + (i & 15)) | 0;
                }
                return s;
            }
            function parentDriver() {
                const r0 = hotChild(22000, 0);
                let caught = "none";
                try { hotChild(22000, 1); } catch (e) { caught = e.message; }
                const r2 = hotChild(18005, 2);
                return r0 + "|" + caught + "|" + r2;
            }
            parentDriver();
            "#,
            50,
        ),
    ];

    for &(name, src, thresh) in cases {
        let (interp_out, interp_fuel) = run_interp(src, None, false);
        let (jit_out, jit_fuel, compiled) = run_jit(src, thresh, false, true);
        assert!(compiled >= 1, "llp0032.001..003 case '{name}' expected >=1 compiled/OSR fn");
        assert_eq!(jit_out, interp_out, "llp0032.001..003 case '{name}' output mismatch");
        assert_eq!(jit_fuel, interp_fuel, "llp0032.001..003 case '{name}' fuel_spent mismatch");

        let (jit_gc_out, jit_gc_fuel, _) = run_jit(src, thresh, true, true);
        assert_eq!(jit_gc_out, interp_out, "llp0032.001..003 case '{name}' GC_STRESS mismatch");
        assert_eq!(jit_gc_fuel, interp_fuel, "llp0032.001..003 case '{name}' GC_STRESS fuel mismatch");

        // Verify exact `--step-fuel 13` parity (including OSR `DISPATCH_BUDGET` pause & resume!).
        let ibc = compile_source(src, &CompileOptions::default()).unwrap();
        let mut ivm = vm_with_fuel(13);
        let mut iout = ivm.run_module_stepped(ibc.clone()).unwrap();
        while matches!(iout, RunOutcome::OutOfFuel) {
            iout = ivm.resume_with_fuel(13).unwrap();
        }
        let RunOutcome::Completed(ires) = iout else { unreachable!() };
        assert_eq!(ivm.format_value(ires), interp_out);
        let interp_stepped_fuel = ivm.fuel_spent();

        let mut vm = vm_with_fuel(13);
        ibex_ssa::driver_jit::install_runtime_jit(
            &mut vm,
            CompileConfig {
                verify_always: true,
                clobber_dead: true,
                ..CompileConfig::default()
            },
            thresh,
        );
        let mut out = vm.run_module_stepped(ibc).unwrap();
        while matches!(out, RunOutcome::OutOfFuel) {
            out = vm.resume_with_fuel(13).unwrap();
        }
        let RunOutcome::Completed(res) = out else { unreachable!() };
        assert_eq!(vm.format_value(res), interp_out, "llp0032.001..003 case '{name}' stepped output mismatch");
        assert_eq!(vm.fuel_spent(), interp_stepped_fuel, "llp0032.001..003 case '{name}' stepped fuel mismatch");
    }
}

#[cfg(feature = "jit")]
#[test]
fn osr_preserves_loop_parameters_across_budget_refills() {
    // J7 in miniature. Bound the total fuel so a lost induction variable fails promptly.
    let src = r#"
        function sum() {
            const a = new Uint8Array(65536);
            a.fill(3); a[12345] = 7;
            let s = 0;
            for (let i = 0; i < a.length; i++) s += a[i];
            return s;
        }
        if (sum() !== 196612) throw new Error("bad byte sum");"#;
    let (answer, fuel) = run_interp(src, None, false);
    let ibc = compile_source(src, &CompileOptions::default()).unwrap();
    // Exercise both the boxed counter and numeric OSR entry.
    for optimize in [false, true] {
        let mut vm = vm_with_fuel(fuel + 1);
        let cfg = CompileConfig { optimize, ..CompileConfig::default() };
        ibex_ssa::driver_jit::install_runtime_jit(&mut vm, cfg, 32);
        let value = vm.run_module(ibc.clone()).unwrap();
        assert!(ibex_ssa::driver_jit::runtime_jit_stats(&vm).unwrap().0 > 0);
        assert_eq!(vm.format_value(value), answer);
        assert_eq!(vm.fuel_spent(), fuel);
    }
}
