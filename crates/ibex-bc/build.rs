use std::env;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=src/laser/laser_rt.h");
    println!("cargo:rerun-if-changed=src/laser/std.utf8.c");
    println!("cargo:rerun-if-changed=src/laser/ibc_manifest.c");
    println!("cargo:rerun-if-changed=src/laser/ibc_header.c");
    println!("cargo:rerun-if-changed=src/laser/ibc_decode.c");
    println!("cargo:rerun-if-changed=src/laser/ibc_types.c");
    println!("cargo:rerun-if-changed=src/laser/ibc_cfg.c");
    println!("cargo:rerun-if-changed=src/laser/ibc_upvals.c");
    println!("cargo:rerun-if-env-changed=CFLAGS");
    println!("cargo:rerun-if-env-changed=CARGO_CFG_FUZZING");
    println!("cargo:rerun-if-env-changed=CARGO_CFG_MIRI");

    if env::var_os("CARGO_CFG_MIRI").is_some() {
        return;
    }

    let stage1 = env::var_os("CARGO_FEATURE_LASER_BC_STAGE1").is_some();
    let verify_full = env::var_os("CARGO_FEATURE_LASER_BC_VERIFY").is_some();
    if stage1 || verify_full {
        let mut build = cc::Build::new();
        let is_fuzzing = env::var_os("CARGO_CFG_FUZZING").is_some();
        let target_triple = env::var("TARGET").unwrap_or_default();
        let target_cc_var = format!("CC_{}", target_triple.replace('-', "_"));
        let explicit_cc = env::var(&target_cc_var).or_else(|_| env::var("CC")).ok();

        if is_fuzzing && explicit_cc.is_none() {
            // GCC rejects `-fsanitize=fuzzer-no-link`; select clang under `cargo-fuzz` so libFuzzer
            // gets full edge-coverage instrumentation + ASan inside every compiled Laser C unit!
            let has_clang = Command::new("clang")
                .arg("--version")
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false);
            if has_clang {
                build.compiler("clang");
            }
        }

        let opt_level = env::var("OPT_LEVEL").unwrap_or_else(|_| "3".to_string());
        let opt_flag = match opt_level.as_str() {
            "0" => "-O0",
            "1" => "-O1",
            "2" => "-O2",
            "s" => "-Os",
            "z" => "-Oz",
            _ => "-O3",
        };

        let compiler = build.get_compiler();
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
        build
            .file("src/laser/std.utf8.c")
            .file("src/laser/ibc_manifest.c")
            .file("src/laser/ibc_header.c");
        if verify_full {
            build
                .file("src/laser/ibc_decode.c")
                .file("src/laser/ibc_types.c")
                .file("src/laser/ibc_cfg.c")
                .file("src/laser/ibc_upvals.c");
        }
        build
            .include("src/laser")
            .flag_if_supported(c11)
            .flag_if_supported(gnu(opt_flag))
            .flag_if_supported(gnu("-fno-strict-aliasing"))
            .flag_if_supported(gnu("-ffp-contract=off"))
            .flag_if_supported(gnu("-fno-fast-math"))
            .flag_if_supported(gnu("-Wall"))
            .flag_if_supported(gnu("-Wextra"))
            .flag_if_supported(gnu("-Wshadow"))
            .flag_if_supported(gnu("-Wundef"))
            .flag_if_supported(gnu("-Wstrict-prototypes"))
            .flag_if_supported(gnu("-Wno-parentheses-equality"))
            .flag_if_supported(gnu("-Wno-unused-function"))
            .flag_if_supported(gnu("-Wno-unused-parameter"));

        if is_fuzzing {
            build.flag("-fsanitize=fuzzer-no-link,address");
            build.flag("-fno-omit-frame-pointer");
        }

        build.compile("ibex_bc_laser");
    }
}
