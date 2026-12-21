use ibex_bc::spec::OPCODE_SPECS;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn generate_isa_header() -> String {
    let mut out = String::with_capacity(16 * 1024);
    let _ = writeln!(
        out,
        "/* @generated from ibex_bc::spec::OPCODE_SPECS by crates/ibex-vm/build.rs. Do not edit. */"
    );
    let _ = writeln!(out, "#ifndef IBEX_ISA_GEN_H");
    let _ = writeln!(out, "#define IBEX_ISA_GEN_H\n");
    let _ = writeln!(out, "#include <stdint.h>\n");

    let mut lengths = [0u8; 256];
    for spec in OPCODE_SPECS {
        lengths[spec.byte as usize] = spec.byte_len;
        let _ = writeln!(out, "#define OP_{} 0x{:02X}u", spec.c_const, spec.byte);
        let _ = writeln!(out, "#define OP_LEN_{} {}u", spec.c_const, spec.byte_len);
        for opnd in spec.operands {
            let field = opnd.name.to_ascii_uppercase();
            let _ = writeln!(
                out,
                "#define OP_OFF_{}_{} {}u",
                spec.c_const, field, opnd.byte_offset
            );
        }
    }

    let _ = writeln!(out, "\n#if defined(__clang__) || defined(__GNUC__)");
    let _ = writeln!(out, "#  define IBEX_ISA_UNUSED __attribute__((unused))");
    let _ = writeln!(out, "#else");
    let _ = writeln!(out, "#  define IBEX_ISA_UNUSED");
    let _ = writeln!(out, "#endif\n");

    let _ = writeln!(out, "static const uint8_t OP_LENGTHS[256] IBEX_ISA_UNUSED = {{");
    for row in 0..16 {
        let _ = write!(out, "   ");
        for col in 0..16 {
            let len = lengths[row * 16 + col];
            let _ = write!(out, " {len},");
        }
        let _ = writeln!(out);
    }
    let _ = writeln!(out, "}};\n");

    let _ = writeln!(out, "#define IBEX_DISPATCH_TABLE_INIT {{ \\");
    let _ = writeln!(out, "    [0 ... 255] = &&L_bad, \\");
    for spec in OPCODE_SPECS {
        let _ = writeln!(out, "    [OP_{}] = &&{}, \\", spec.c_const, spec.c_label);
    }
    let _ = writeln!(out, "}}\n");
    let _ = writeln!(out, "#endif /* IBEX_ISA_GEN_H */");
    out
}

// @ref LLP 0003#2 — keep names, shortcodes and lookup tables out of the runtime.
// The Unicode 17 Basic_Emoji set also includes nine components omitted by emoji-test.
#[cfg(feature = "intl")]
fn emoji_strings() {
    let mut words = std::collections::BTreeSet::new();
    for emoji in emojis::iter() {
        words.insert(emoji.as_str());
        if let Some(tones) = emoji.skin_tones() {
            words.extend(tones.map(|e| e.as_str()));
        }
    }
    words.extend(["🏻", "🏼", "🏽", "🏾", "🏿", "🦰", "🦱", "🦲", "🦳"]);
    assert_eq!(words.len(), 3953);
    let file = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("emoji-17.txt");
    fs::write(file, words.into_iter().collect::<Vec<_>>().join("\n")).unwrap();
}

fn main() {
    #[cfg(feature = "intl")]
    emoji_strings();
    println!("cargo:rustc-check-cfg=cfg(ibex_direct_dispatch)");
    println!("cargo:rerun-if-changed=src/dispatch.c");
    println!("cargo:rerun-if-changed=src/dispatch_arm64_map.h");
    println!("cargo:rerun-if-changed=src/dispatch_strings.h");
    println!("cargo:rerun-if-changed=src/dispatch_string_copy.h");
    println!("cargo:rerun-if-changed=src/dispatch_conditions.h");
    println!("cargo:rerun-if-changed=src/dispatch_conditions.inc.c");
    println!("cargo:rerun-if-changed=src/dispatch_field_condition.inc.c");
    println!("cargo:rerun-if-changed=src/dispatch_storage.h");
    println!("cargo:rerun-if-changed=src/dispatch_storage.inc.c");
    println!("cargo:rerun-if-changed=src/dispatch_arm64_templates.h");
    println!("cargo:rerun-if-changed=src/dispatch_loop.inc.c");
    println!("cargo:rerun-if-changed=src/dispatch_actions.inc.c");
    println!("cargo:rerun-if-changed=src/dispatch_native.c");
    println!("cargo:rerun-if-changed=src/dispatch_string_unit.h");
    println!("cargo:rerun-if-changed=src/dispatch_native_regexp.h");
    println!("cargo:rerun-if-changed=src/dispatch_compact.inc.c");
    println!("cargo:rerun-if-changed=src/dispatch_ctor_inline.h");
    println!("cargo:rerun-if-changed=src/dispatch_method.inc.c");
    println!("cargo:rerun-if-changed=src/dispatch_mega.h");
    println!("cargo:rerun-if-changed=src/dispatch_cached_fields.h");
    println!("cargo:rerun-if-changed=src/dispatch_index_path.h");
    println!("cargo:rerun-if-changed=src/dispatch_numeric.h");
    println!("cargo:rerun-if-changed=src/dispatch_arm64_values.h");
    println!("cargo:rerun-if-changed=src/dispatch_arm64_calls.h");
    println!("cargo:rerun-if-changed=src/dispatch_numeric_range.h");
    println!("cargo:rerun-if-changed=src/dispatch_integer.h");
    println!("cargo:rerun-if-changed=src/dispatch_methods.h");
    println!("cargo:rerun-if-changed=src/dispatch_transfer.h");
    println!("cargo:rerun-if-changed=src/dispatch_ascii_prefix.h");
    println!("cargo:rerun-if-changed=src/dispatch_edit_row.h");
    println!("cargo:rerun-if-changed=src/dispatch_interval.h");
    println!("cargo:rerun-if-changed=src/dispatch_nullish.h");
    println!("cargo:rerun-if-changed=src/dispatch_record_diff.h");
    println!("cargo:rerun-if-changed=src/dispatch_copy.h");
    println!("cargo:rerun-if-changed=src/dispatch_map_lookup.h");
    println!("cargo:rerun-if-changed=src/dispatch_assign.h");
    println!("cargo:rerun-if-changed=src/dispatch_coll.c");
    println!("cargo:rerun-if-changed=src/dispatch_fast_extra.c");
    println!("cargo:rerun-if-changed=src/dispatch_fast_w16.c");
    println!("cargo:rerun-if-changed=src/dispatch_fast_w18.c");
    println!("cargo:rerun-if-changed=src/dispatch_array_hof.inc.c");
    println!("cargo:rerun-if-changed=src/dispatch_fast_w21.c");
    println!("cargo:rerun-if-changed=src/dispatch_fast_w22.c");
    println!("cargo:rerun-if-changed=src/dispatch_fast_w23.c");
    println!("cargo:rerun-if-changed=src/dispatch_fast_w25.c");
    println!("cargo:rerun-if-changed=src/dispatch_fast_w26.c");
    println!("cargo:rerun-if-changed=src/dispatch_aot_helpers.c");
    println!("cargo:rerun-if-changed=src/dispatch_parent_entry.h");
    println!("cargo:rerun-if-changed=src/dispatch_arith.inc.c");
    println!("cargo:rerun-if-changed=src/dispatch_obj.inc.c");
    println!("cargo:rerun-if-changed=src/dispatch_call.inc.c");
    println!("cargo:rerun-if-changed=src/dispatch_shared.inc.c");
    println!("cargo:rerun-if-changed=src/dispatch_iter_next.inc.c");
    println!("cargo:rerun-if-changed=src/dispatch_abi.h");
    println!("cargo:rerun-if-changed=src/dispatch_jit_cache.h");
    println!("cargo:rerun-if-changed=src/dispatch_decimal.h");
    println!("cargo:rerun-if-changed=src/dispatch_direct.h");
    println!("cargo:rerun-if-changed=src/dispatch_initializer.h");
    println!("cargo:rerun-if-changed=src/dispatch_parent.h");
    println!("cargo:rerun-if-changed=src/dispatch_cell_layout.h");
    println!("cargo:rerun-if-changed=src/dispatch_fast_inline.h");
    println!("cargo:rerun-if-changed=src/dispatch_shared_mem.h");
    println!("cargo:rerun-if-changed=src/laser/dispatch_arith_laser.h");
    println!("cargo:rerun-if-changed=src/laser/laser_rt.h");
    println!("cargo:rerun-if-changed=src/laser/vm_simd.c");
    println!("cargo:rerun-if-changed=src/laser/vm_simd_avx2.c");
    println!("cargo:rerun-if-env-changed=CARGO_CFG_MIRI");
    println!("cargo:rerun-if-changed=../ibex-bc/src/spec.rs");
    println!("cargo:rerun-if-changed=../ibex-bc/src/opcode.rs");
    println!("cargo:rerun-if-env-changed=IBEX_PGO_GEN");
    println!("cargo:rerun-if-env-changed=IBEX_PGO_USE");
    println!("cargo:rerun-if-env-changed=IBEX_LASER_ARITH_DISPATCH");
    println!("cargo:rerun-if-env-changed=IBEX_C_ASSERTS");
    println!("cargo:rerun-if-env-changed=CARGO_CFG_FUZZING");

    // @ref LLP 0005.002#step-2--build-time-c-header-generation-cratesibex-vmbuildrs---out_diribex_isa_genh — OUT_DIR ISA header
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR must be set by Cargo"));
    let gen_header_path = out_dir.join("ibex_isa_gen.h");
    let gen_header = generate_isa_header();
    let needs_write = fs::read_to_string(&gen_header_path)
        .map(|existing| existing != gen_header)
        .unwrap_or(true);
    if needs_write {
        fs::write(&gen_header_path, gen_header).expect("write OUT_DIR/ibex_isa_gen.h");
    }

    let opt_level = env::var("OPT_LEVEL").unwrap_or_default();
    let is_size_profile = matches!(opt_level.as_str(), "s" | "z");

    // Prefer clang so we get fast computed-goto register allocation on dispatch.c.
    // @ref LLP 0001#34-bytecode-isa-and-musttail-dispatch — single C dispatch kernel with portable switch fallback
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let target_triple = env::var("TARGET").unwrap_or_default();
    let target_cc_var = format!("CC_{}", target_triple.replace('-', "_"));
    let explicit_cc = env::var(&target_cc_var).or_else(|_| env::var("CC")).ok();
    let mut base = cc::Build::new();
    if explicit_cc.is_none() {
        let available = |cc: &str| {
            Command::new(cc)
                .arg("--version")
                .output()
                .is_ok_and(|o| o.status.success())
        };
        if target_triple.ends_with("-msvc") && available("clang-cl") {
            base.compiler("clang-cl");
        } else if available("clang") {
            base.compiler("clang");
        }
    }
    let compiler = base.get_compiler();
    // Even the switch handlers use GNU builtins and aligned types.
    if compiler.is_like_msvc() && !compiler.is_like_clang_cl() {
        eprintln!(
            "ibex-vm needs Clang on Windows; fix: install LLVM and set {target_cc_var}=clang-cl"
        );
        std::process::exit(1);
    }
    let c11 = if compiler.is_like_msvc() {
        "/std:c11"
    } else {
        "-std=c11"
    };
    // clang-cl ignores GCC-style `-O`/`-f` flags and reads `-Wall` as `-Weverything`.
    let clang_cl = compiler.is_like_clang_cl();
    let gnu = |flag: &str| {
        if clang_cl {
            format!("/clang:{flag}")
        } else {
            flag.to_owned()
        }
    };

    let pgo_gen = env::var("IBEX_PGO_GEN").ok().filter(|s| !s.is_empty());
    let pgo_use = env::var("IBEX_PGO_USE").ok().filter(|s| !s.is_empty());

    if pgo_gen.is_some() && pgo_use.is_some() {
        panic!("IBEX_PGO_GEN and IBEX_PGO_USE cannot both be set");
    }
    if let Some(ref use_path) = pgo_use {
        println!("cargo:rerun-if-changed={use_path}");
    }

    let configure_common = |build: &mut cc::Build, opt_flag: &str| {
        build.include(&out_dir);
        build.flag_if_supported(gnu(opt_flag));
        build.flag_if_supported(gnu("-ffp-contract=off"));
        build.flag_if_supported(gnu("-fno-unwind-tables"));
        build.flag_if_supported(gnu("-fno-asynchronous-unwind-tables"));
        build.flag_if_supported(gnu("-ffunction-sections"));
        build.flag_if_supported(gnu("-fdata-sections"));
        build.flag_if_supported(gnu("-Wall"));
        build.flag_if_supported(gnu("-Wextra"));
        build.flag_if_supported(gnu("-Wshadow"));
        build.flag_if_supported(gnu("-Wimplicit-fallthrough"));
        build.flag_if_supported(gnu("-Wundef"));
        build.flag_if_supported(gnu("-Wstrict-prototypes"));
        build.flag_if_supported(gnu("-Werror=return-type"));
        build.flag_if_supported(gnu("-Werror=implicit-function-declaration"));
        build.flag_if_supported(gnu("-Wno-unused-parameter"));
        build.flag_if_supported(gnu("-Wno-initializer-overrides"));
        let is_fuzzing = env::var_os("CARGO_CFG_FUZZING").is_some();
        if is_fuzzing {
            build.flag_if_supported(gnu("-fno-omit-frame-pointer"));
            if compiler.is_like_clang() || compiler.is_like_clang_cl() {
                build.flag("-fsanitize=fuzzer-no-link,address");
            }
        } else {
            build.flag_if_supported(gnu("-fomit-frame-pointer"));
        }
        // Apple clang outlines repeated arm64 code even at -O3, which puts extra calls on hot helper paths.
        if !is_size_profile && target_triple == "aarch64-apple-darwin" && compiler.is_like_clang() {
            build.flag("-mno-outline");
        }
        // @ref LLP 0028.000#22-__cprover__-aware-ibex_assert-for-kernel-owned-state-only-dispatch_cell_layouth — enable IBEX_ASSERT in debug or IBEX_C_ASSERTS=1
        let enable_c_asserts = env::var("PROFILE").as_deref() == Ok("debug")
            || env::var_os("IBEX_C_ASSERTS").is_some_and(|v| v != "0" && !v.is_empty());
        if enable_c_asserts {
            build.define("IBEX_DEBUG_ASSERTS", "1");
        }
        if target_arch == "x86_64" || target_arch == "aarch64" {
            build.define("IBEX_USE_CGOTO", "1");
        }
        if env::var_os("CARGO_FEATURE_HOST_ASYNC_CONTEXT").is_some() {
            build.define("IBEX_HOST_ASYNC_CONTEXT", "1");
        }
        if env::var_os("CARGO_FEATURE_SHARED_MEMORY").is_some() {
            // @ref LLP 0012#42-untyped-raw-sharedbacking--audited-isa-level-primitive-layer — opt-in SAB C fast path
            build.define("IBEX_SHARED_MEMORY", "1");
        }
        if env::var_os("CARGO_FEATURE_JIT").is_some() {
            // @ref LLP 0029#35-realistic-compilation-cap--strict-0-b-feature-gate — opt-in runtime JIT hooks
            build.define("IBEX_JIT", "1");
        }
        let laser_arith = env::var_os("CARGO_FEATURE_LASER_ARITH_DISPATCH").is_some()
            || env::var("IBEX_LASER_ARITH_DISPATCH")
                .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                .unwrap_or(false);
        if laser_arith {
            build.include("src/laser");
            build.define("IBEX_LASER_ARITH_DISPATCH", "1");
            build.flag_if_supported(gnu("-Wno-parentheses-equality"));
            build.flag_if_supported(gnu("-Wno-unused-function"));
        }
        if let Some(ref gen_path) = pgo_gen {
            if gen_path.ends_with(".profraw") {
                build.flag(format!("-fprofile-instr-generate={gen_path}"));
            } else {
                build.flag(format!("-fprofile-instr-generate={gen_path}/c-%p-%m.profraw"));
            }
        } else if let Some(ref use_path) = pgo_use {
            build.flag(format!("-fprofile-instr-use={use_path}"));
            build.flag_if_supported(gnu("-Wno-profile-instr-unprofiled"));
            build.flag_if_supported(gnu("-Wno-profile-instr-out-of-date"));
        }
    };

    let add_helpers = |build: &mut cc::Build| {
        build.file("src/dispatch_native.c");
        build.file("src/dispatch_coll.c");
        build.file("src/dispatch_fast_extra.c");
        build.file("src/dispatch_fast_w16.c");
        build.file("src/dispatch_fast_w18.c");
        build.file("src/dispatch_fast_w21.c");
        build.file("src/dispatch_fast_w22.c");
        build.file("src/dispatch_fast_w23.c");
        build.file("src/dispatch_fast_w25.c");
        build.file("src/dispatch_fast_w26.c");
        build.file("src/dispatch_aot_helpers.c");
    };
    let mut build = base.clone();
    build.file("src/dispatch.c");
    configure_common(&mut build, "-O3");
    if is_size_profile {
        build.compile("ibex_dispatch");
        let mut helpers = base.clone();
        add_helpers(&mut helpers);
        configure_common(&mut helpers, "-Os");
        helpers.compile("ibex_dispatch_helpers");
    } else {
        // @ref LLP 0001#3.4 — align destinations with no fallthrough edge
        // in the computed-goto dispatch unit only. Preserve helper layout.
        println!("cargo:rerun-if-env-changed=IBEX_JIT_NO_DISPATCH_ALIGN");
        println!("cargo:rerun-if-env-changed=IBEX_JIT_NO_DISPATCH_DUP");
        println!("cargo:rerun-if-env-changed=IBEX_JIT_NO_DISPATCH_WEIGHT");
        println!("cargo:rerun-if-env-changed=IBEX_JIT_NO_DISPATCH_TAIL");
        const ALIGN: &str = "-mllvm=-align-all-nofallthru-blocks=6";
        if compiler.is_like_clang()
            && target_arch == "x86_64"
            && env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux")
            && env::var("PROFILE").as_deref() == Ok("release")
            && env::var_os("CARGO_FEATURE_JIT").is_some()
            && env::var_os("IBEX_JIT_NO_DISPATCH_ALIGN").is_none()
            && build.is_flag_supported(ALIGN).unwrap_or(false)
        {
            build.flag(ALIGN);
            // @ref LLP 0001#3.4 — let more handlers end in their own
            // indirect jump so the predictor can distinguish their successors.
            if env::var_os("IBEX_JIT_NO_DISPATCH_DUP").is_none() {
                build.flag_if_supported("-mllvm=-tail-dup-indirect-size=32");
            }
            // @ref LLP 0001#3.4 — a failed fast path can still be common
            // in a mixed workload. Give Clang a milder bias for these hints.
            if env::var_os("IBEX_JIT_NO_DISPATCH_WEIGHT").is_none() {
                build.flag_if_supported("-mllvm=-likely-branch-weight=9");
            }
            // @ref LLP 0001#3.4 — let short shared tails stay with their
            // handlers. Clang has a separate limit for indirect jumps.
            if env::var_os("IBEX_JIT_NO_DISPATCH_TAIL").is_none() {
                build.flag_if_supported("-mllvm=-tail-dup-size=12");
            }
            let mut helpers = base.clone();
            add_helpers(&mut helpers);
            configure_common(&mut helpers, "-O3");
            build.objects(helpers.compile_intermediates());
        } else {
            // @ref LLP 0001#3.4 — keep indirect dispatch sites distinct on the measured ARM64 targets.
            const KEEP_TAILS: &str = "-mllvm=-enable-tail-merge=false";
            const DUP_INDIRECT: &str = "-mllvm=-tail-dup-indirect-size=32";
            let mobile_interpreter = target_arch == "aarch64"
                && env::var_os("CARGO_FEATURE_JIT").is_none()
                && matches!(
                    env::var("CARGO_CFG_TARGET_OS").as_deref(),
                    Ok("android" | "ios")
                );
            if compiler.is_like_clang()
                && (target_triple == "aarch64-apple-darwin" || mobile_interpreter)
                && opt_level == "3"
                && pgo_gen.is_none()
                && pgo_use.is_none()
                && build.is_flag_supported(KEEP_TAILS).unwrap_or(false)
                && build.is_flag_supported(DUP_INDIRECT).unwrap_or(false)
            {
                build.flag(KEEP_TAILS).flag(DUP_INDIRECT);
                // @ref LLP 0001#3.4 — avoid extra calls on hot dispatch and helper paths.
                if target_triple == "aarch64-apple-darwin" && env::var_os("CARGO_FEATURE_JIT").is_some() {
                    build.flag_if_supported("-mno-outline");
                }
            }
            // @ref LLP 0001#3.4 — use direct threading only with the
            // ARM64 interpreter. Both entries share the same C helpers.
            if compiler.is_like_clang()
                && (target_triple == "aarch64-apple-darwin" || mobile_interpreter)
                && env::var_os("CARGO_FEATURE_JIT").is_none()
                && env::var_os("CARGO_FEATURE_LASER_ARITH_DISPATCH").is_none()
            {
                println!("cargo:rustc-cfg=ibex_direct_dispatch");
                build.define("IBEX_WANT_DIRECT_DISPATCH", "1");
            }
            add_helpers(&mut build);
        }
        build.compile("ibex_dispatch");
    }

    // Optional Laser v2 portable `v128`/`v256` SIMD kernels (`--symbol-prefix ibex_vm_simd_`, plus
    // Two-TU x86_64 AVX2 companion `vm_simd_avx2.c` compiled with `-mavx2` / `/arch:AVX2`!).
    // Skipped under Miri (`CARGO_CFG_MIRI`) so Miri CI runs strictly safe Rust SWAR!
    if env::var_os("CARGO_CFG_MIRI").is_none()
        && env::var_os("CARGO_FEATURE_LASER_VM_SIMD").is_some()
    {
        let mut simd_build = base.clone();
        simd_build.file("src/laser/vm_simd.c").include("src/laser");
        configure_common(&mut simd_build, "-O3");
        simd_build
            .flag_if_supported(c11)
            .flag_if_supported(gnu("-fno-strict-aliasing"))
            .flag_if_supported(gnu("-fno-fast-math"))
            .flag_if_supported(gnu("-Wno-parentheses-equality"))
            .flag_if_supported(gnu("-Wno-unused-function"));
        simd_build.compile("ibex_vm_simd_laser");

        if target_arch == "x86_64" {
            let mut avx2_build = base.clone();
            avx2_build
                .file("src/laser/vm_simd_avx2.c")
                .include("src/laser");
            configure_common(&mut avx2_build, "-O3");
            avx2_build
                .flag_if_supported(c11)
                .flag_if_supported(gnu("-fno-strict-aliasing"))
                .flag_if_supported(gnu("-fno-fast-math"))
                .flag_if_supported(gnu("-Wno-parentheses-equality"))
                .flag_if_supported(gnu("-Wno-unused-function"));
            if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
                avx2_build.flag("/arch:AVX2");
            } else {
                avx2_build.flag("-mavx2");
            }
            avx2_build.compile("ibex_vm_simd_avx2_laser");
        }
    }
}
