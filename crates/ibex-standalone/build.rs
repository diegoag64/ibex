//! Build-time AOT `.ibc` compilation for `ibex-standalone`'s modular Tier 1 CLI shims (`LLP 0019`).
//!
//! Compiles modular JS shims into raw-DEFLATE-compressed `$OUT_DIR/*.ibc` (with internal debug
//! line tables stripped) at `cargo build` time so `ibex-stub` links zero Oxc / `ibex-compile`
//! code and pays 0 bytes for disabled feature shims.

use flate2::Compression;
use flate2::write::DeflateEncoder;
use ibex_compile::{CompileOptions, compile_source};
use std::env;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};

fn compile_shim(out_dir: &Path, src_rel: &str, out_name: &str) {
    println!("cargo:rerun-if-changed={src_rel}");
    let src = fs::read_to_string(src_rel)
        .unwrap_or_else(|e| panic!("failed to read {src_rel}: {e}"));
    let opts = CompileOptions {
        filename: src_rel.to_owned(),
        return_module_namespace: true,
        strip_debug_info: true,
        ..CompileOptions::default()
    };
    let ibc = compile_source(&src, &opts)
        .unwrap_or_else(|e| panic!("failed to AOT-compile {src_rel}: {e}"));
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::best());
    enc.write_all(&ibc)
        .unwrap_or_else(|e| panic!("failed to deflate {out_name}: {e}"));
    let deflated = enc
        .finish()
        .unwrap_or_else(|e| panic!("failed to finish deflate {out_name}: {e}"));
    fs::write(out_dir.join(out_name), deflated)
        .unwrap_or_else(|e| panic!("failed to write {out_name}: {e}"));
}

fn main() {
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    println!("cargo:rerun-if-changed=build.rs");

    // Reserve room for debug spread-call frames to reach the VM recursion
    // guard on MSVC. Only the stack reserve changes, not its initial commit.
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:8388608");
    }

    // @ref LLP 0019.003#61-native-addons — keep just the C ABI visible to dlopen in the source CLI.
    if env::var_os("CARGO_FEATURE_NODE_API").is_some() {
        let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
        if os == "macos" {
            println!("cargo:rustc-link-arg-bin=ibex-stub=-Wl,-unexported_symbol,_uv_*");
        }
        for prefix in ["napi_", "node_api_", "uv_"] {
            match os.as_str() {
                "macos" => println!("cargo:rustc-link-arg-bin=ibex=-Wl,-exported_symbol,_{prefix}*"),
                "linux" => println!("cargo:rustc-link-arg-bin=ibex=-Wl,--export-dynamic-symbol={prefix}*"),
                _ => {}
            }
        }
    }

    if env::var_os("CARGO_FEATURE_WORKERS").is_some() {
        compile_shim(&out_dir, "js/cli_workers.js", "cli_workers.ibc");
    }
    if env::var_os("CARGO_FEATURE_BUILDER").is_some() {
        compile_shim(&out_dir, "js/cli_loader.js", "cli_loader.ibc");
        compile_shim(&out_dir, "js/cli_vm.js", "cli_vm.ibc");
        compile_shim(&out_dir, "js/cli_repl.js", "cli_repl.ibc");
        compile_shim(&out_dir, "js/cli_context_values.js", "cli_context_values.ibc");
        compile_shim(&out_dir, "js/cli_realm.js", "cli_realm.ibc");
        compile_shim(&out_dir, "js/cli_hooks.js", "cli_hooks.ibc");
        // @ref LLP 0019.003#6-source-loader — preloads may change the entry's
        // grammar and dependencies. Start with only the loader call compiled.
        let start = compile_source("globalThis.__ibex_link_source.start();", &CompileOptions::default())
            .expect("compile the source preload entry");
        fs::write(out_dir.join("cli_start.ibc"), start).expect("write source preload entry");
        compile_shim(&out_dir, "js/cli_eval.js", "cli_eval.ibc");
    }
    if env::var_os("CARGO_FEATURE_WASM").is_some() {
        compile_shim(&out_dir, "js/cli_wasm.js", "cli_wasm.ibc");
    }
    if env::var_os("CARGO_FEATURE_INTL").is_some() {
        compile_shim(&out_dir, "js/cli_intl.js", "cli_intl.ibc");
    }
    compile_shim(&out_dir, "js/cli_console.js", "cli_console.ibc");
    compile_shim(&out_dir, "js/cli_stack.js", "cli_stack.ibc");
    compile_shim(&out_dir, "js/cli_source_maps.js", "cli_source_maps.ibc");
    compile_shim(&out_dir, "js/cli_diagnostics.js", "cli_diagnostics.ibc");
    compile_shim(&out_dir, "js/cli_language.js", "cli_language.ibc");
    compile_shim(&out_dir, "js/cli_async.js", "cli_async.ibc");
    compile_shim(&out_dir, "js/cli_test.js", "cli_test.ibc");
    compile_shim(&out_dir, "js/cli_test_files.js", "cli_test_files.ibc");
    compile_shim(&out_dir, "js/cli_test_mock.js", "cli_test_mock.ibc");
    compile_shim(&out_dir, "js/cli_v8.js", "cli_v8.ibc");
    compile_shim(&out_dir, "js/cli_buffer.js", "cli_buffer.ibc");
    compile_shim(&out_dir, "js/cli_events.js", "cli_events.ibc");
    compile_shim(&out_dir, "js/cli_env.js", "cli_env.ibc");
    compile_shim(&out_dir, "js/cli_core.js", "cli_core.ibc");
    compile_shim(&out_dir, "js/cli_timers.js", "cli_timers.ibc");
    compile_shim(&out_dir, "js/cli_pipe.js", "cli_pipe.ibc");
    compile_shim(&out_dir, "js/cli_fs_path.js", "cli_fs_path.ibc");
    compile_shim(&out_dir, "js/cli_url.js", "cli_url.ibc");
    #[cfg(feature = "web-fetch")]
    compile_shim(&out_dir, "js/cli_blob_url.js", "cli_blob_url.ibc");
    compile_shim(&out_dir, "js/cli_fs_copy.js", "cli_fs_copy.ibc");
    compile_shim(&out_dir, "js/cli_fs_glob.js", "cli_fs_glob.ibc");
    compile_shim(&out_dir, "js/cli_fs_streams.js", "cli_fs_streams.ibc");
    compile_shim(&out_dir, "js/cli_child.js", "cli_child.ibc");
    compile_shim(&out_dir, "js/cli_ipc.js", "cli_ipc.ibc");
    compile_shim(&out_dir, "js/cli_cluster.js", "cli_cluster.ibc");
    compile_shim(&out_dir, "js/cli_assert.js", "cli_assert.ibc");
    compile_shim(&out_dir, "js/cli_inspect.js", "cli_inspect.ibc");
    compile_shim(&out_dir, "js/cli_utils.js", "cli_utils.ibc");
    compile_shim(&out_dir, "js/cli_readline.js", "cli_readline.ibc");
    compile_shim(&out_dir, "js/cli_streams.js", "cli_streams.ibc");
    compile_shim(&out_dir, "js/cli_clone.js", "cli_clone.ibc");
    compile_shim(&out_dir, "js/cli_ports.js", "cli_ports.ibc");
    compile_shim(&out_dir, "js/cli_intrinsics.js", "cli_intrinsics.ibc");
    compile_shim(&out_dir, "js/cli_performance.js", "cli_performance.ibc");

    if env::var_os("CARGO_FEATURE_ZLIB").is_some() {
        compile_shim(&out_dir, "js/cli_zlib.js", "cli_zlib.ibc");
    }
    if env::var_os("CARGO_FEATURE_CRYPTO").is_some() {
        compile_shim(&out_dir, "js/cli_extras.js", "cli_extras.ibc");
    }
    if env::var_os("CARGO_FEATURE_SQLITE").is_some() {
        compile_shim(&out_dir, "js/cli_sqlite.js", "cli_sqlite.ibc");
    }
    if env::var_os("CARGO_FEATURE_NET").is_some() {
        compile_shim(&out_dir, "js/cli_net.js", "cli_net.ibc");
        compile_shim(&out_dir, "js/cli_dgram.js", "cli_dgram.ibc");
        if env::var_os("CARGO_CFG_UNIX").is_some() {
            compile_shim(&out_dir, "js/cli_dns.js", "cli_dns.ibc");
        }
        compile_shim(&out_dir, "js/cli_address.js", "cli_address.ibc");
        compile_shim(&out_dir, "js/cli_http_messages.js", "cli_http_messages.ibc");
        compile_shim(&out_dir, "js/cli_http_server.js", "cli_http_server.ibc");
        compile_shim(&out_dir, "js/cli_http_client.js", "cli_http_client.ibc");
        compile_shim(&out_dir, "js/cli_http2.js", "cli_http2.ibc");
    }
}
