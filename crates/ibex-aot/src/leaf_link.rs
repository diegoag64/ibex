//! Parallel + Tier-B cached `.ibx.ts` leaf compilation and driver/object linking
//! (`LLP 0026.000` §2.3 & `LLP 0026.003` §2.2).

use crate::leaf_cache::{self, TrustedCacheDir};
use crate::{
    CompileAotOptions, TempFileGuard, allocate_unique_temp_path, cc_safe_path, configure_cc_common,
    create_unique_sibling_temp, create_unique_temp_c,
};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Cargo static library filename for the host AOT runtime.
#[cfg(target_env = "msvc")]
pub const AOT_RT_LIB_NAME: &str = "ibex_aot_rt.lib";
#[cfg(not(target_env = "msvc"))]
pub const AOT_RT_LIB_NAME: &str = "libibex_aot_rt.a";

// Rust staticlib dependencies from cargo rustc -p ibex-aot-rt -- --print native-static-libs.
#[cfg(target_env = "msvc")]
pub(crate) fn link_msvc_runtime(cmd: &mut Command) {
    cmd.args([
        "-Wl,kernel32.lib,ntdll.lib,userenv.lib,ws2_32.lib,dbghelp.lib",
        // Recursive AOT calls use native frames up to the VM's 4096-frame limit.
        "-Wl,/stack:8388608",
        // Clang can still pass /defaultlib:libcmt to link.exe despite
        // -fms-runtime-lib=dll. Match the Rust staticlib's dynamic CRT.
        "-Wl,/nodefaultlib:libcmt,msvcrt.lib",
        "-fms-runtime-lib=dll",
    ]);
}

type CacheKeyEntry = ([u8; 32], String);
type CompiledLeafItem = (usize, PathBuf, TempFileGuard, Option<CacheKeyEntry>);

/// Compile `driver_c` (at `-O0` when `driver_o0 == true`, else standard `configure_cc_common`)
/// and link with an optional precompiled AOT module object `extra_aot_obj` (`LLP 0026.000` §2.3)
/// plus certified `.ibx.ts` leaves (parallel + Tier-B dirfd-validated `.o` cache, `LLP 0026.003`).
#[allow(clippy::too_many_arguments)]
pub fn link_driver_and_objs_with_ibx_leaves(
    driver_c: &str,
    driver_o0: bool,
    extra_aot_obj: Option<&[u8]>,
    ibx_leaves: &[(&str, &str)],
    hash: u64,
    output: &Path,
    rt_lib: &Path,
    opts: &CompileAotOptions,
) -> Result<(), String> {
    let mut leaf_flags: Vec<String> = vec![
        "-std=c11".to_owned(),
        if opts.ubsan {
            "-O0"
        } else if opts.optimize_size {
            "-Os"
        } else {
            "-O3"
        }
        .to_owned(),
        "-ffp-contract=off".to_owned(),
        "-fno-fast-math".to_owned(),
        "-fno-math-errno".to_owned(),
        "-fno-unwind-tables".to_owned(),
        "-fno-asynchronous-unwind-tables".to_owned(),
        "-ffunction-sections".to_owned(),
        "-fdata-sections".to_owned(),
        "-w".to_owned(),
    ];
    if opts.ubsan {
        leaf_flags.push("-fsanitize=undefined".to_owned());
        leaf_flags.push("-fno-sanitize-recover=undefined".to_owned());
    }
    if let Some(ref cpu) = opts.target_cpu {
        #[cfg(target_arch = "aarch64")]
        leaf_flags.push(format!("-mcpu={cpu}"));
        #[cfg(not(target_arch = "aarch64"))]
        leaf_flags.push(format!("-march={cpu}"));
    }

    // Attempt once with Tier-B cache enabled; if link fails while using any cached `.o`,
    // purge those cached entries and retry once uncached (`LLP 0026.003` §2.2).
    let res = link_driver_inner(
        driver_c,
        driver_o0,
        extra_aot_obj,
        ibx_leaves,
        &leaf_flags,
        hash,
        output,
        rt_lib,
        opts,
        !opts.no_cache,
    );
    match res {
        Ok(()) => Ok(()),
        Err((msg, cached_entries_used)) if !cached_entries_used.is_empty() => {
            if let Some(cache) = TrustedCacheDir::open(false) {
                for name in &cached_entries_used {
                    cache.remove(name);
                }
            }
            link_driver_inner(
                driver_c,
                driver_o0,
                extra_aot_obj,
                ibx_leaves,
                &leaf_flags,
                hash,
                output,
                rt_lib,
                opts,
                false,
            )
            .map_err(|(e, _)| format!("{e} (after purging cache on initial link error: {msg})"))
        }
        Err((msg, _)) => Err(msg),
    }
}

#[allow(clippy::too_many_arguments)]
fn link_driver_inner(
    driver_c: &str,
    driver_o0: bool,
    extra_aot_obj: Option<&[u8]>,
    ibx_leaves: &[(&str, &str)],
    leaf_flags: &[String],
    hash: u64,
    output: &Path,
    rt_lib: &Path,
    opts: &CompileAotOptions,
    use_cache: bool,
) -> Result<(), (String, Vec<String>)> {
    let (tmp_out, mut tmp_guard) =
        create_unique_sibling_temp(output).map_err(|e| (e, Vec::new()))?;
    let (c_path, _temp_guard) = if let Some(ref p) = opts.emit_c_path {
        std::fs::write(p, driver_c)
            .map_err(|e| (format!("failed to write {}: {e}", p.display()), Vec::new()))?;
        (p.clone(), TempFileGuard(None))
    } else {
        create_unique_temp_c(hash, driver_c).map_err(|e| (e, Vec::new()))?
    };

    let cc = opts.cc.as_deref().unwrap_or("clang");
    let cache = if use_cache {
        TrustedCacheDir::open(opts.no_cache)
    } else {
        None
    };

    let mut leaf_guards: Vec<TempFileGuard> = Vec::with_capacity(ibx_leaves.len() * 2 + 2);
    let mut leaf_objs: Vec<Option<PathBuf>> = vec![None; ibx_leaves.len()];
    let mut cached_entry_names: Vec<String> = Vec::new();
    let mut to_compile: Vec<(usize, &str, &str, Option<CacheKeyEntry>)> = Vec::new();

    for (idx, (stem, leaf_c)) in ibx_leaves.iter().enumerate() {
        let leaf_hash = hash.wrapping_mul(0x1000_0000_01b3).wrapping_add(idx as u64 + 1);
        let key_opt = cache.as_ref().and_then(|_| {
            leaf_cache::tier_b_object_key(cc, leaf_flags, opts.target_cpu.as_deref(), leaf_c)
                .map(|k| (k, format!("b_{}.o", leaf_cache::hex_encode(&k))))
        });
        if let (Some(cdir), Some((key, entry_name))) = (&cache, &key_opt)
            && let Some(obj_bytes) = cdir.read_envelope(entry_name, key)
        {
            let obj_path =
                allocate_unique_temp_path(leaf_hash, "o").map_err(|e| (e, Vec::new()))?;
            std::fs::write(&obj_path, &obj_bytes).map_err(|e| {
                (
                    format!(
                        "failed to materialize cached leaf object {}: {e}",
                        obj_path.display()
                    ),
                    Vec::new(),
                )
            })?;
            leaf_guards.push(TempFileGuard(Some(obj_path.clone())));
            leaf_objs[idx] = Some(obj_path);
            cached_entry_names.push(entry_name.clone());
            continue;
        }
        to_compile.push((idx, *stem, *leaf_c, key_opt));
    }

    // Compile all uncached `.ibx.ts` leaves in parallel (bounded to <= 8 workers).
    let compile_results: Vec<Result<CompiledLeafItem, String>> = if to_compile.len() <= 1 {
        to_compile
            .into_iter()
            .map(|(idx, stem, leaf_c, key_opt)| {
                compile_one_leaf_obj(cc, leaf_flags, hash, idx, stem, leaf_c, key_opt)
            })
            .collect()
    } else {
        let max_workers = std::thread::available_parallelism()
            .map_or(2, |n| n.get())
            .min(8);
        let mut out_res = Vec::with_capacity(to_compile.len());
        for chunk in to_compile.chunks(max_workers) {
            let batch: Vec<_> = std::thread::scope(|s| {
                let handles: Vec<_> = chunk
                    .iter()
                    .map(|(idx, stem, leaf_c, key_opt)| {
                        let idx = *idx;
                        let stem = *stem;
                        let leaf_c = *leaf_c;
                        let key_opt = key_opt.clone();
                        s.spawn(move || {
                            compile_one_leaf_obj(cc, leaf_flags, hash, idx, stem, leaf_c, key_opt)
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|h| {
                        h.join()
                            .unwrap_or_else(|_| Err("leaf compile thread panicked".into()))
                    })
                    .collect()
            });
            out_res.extend(batch);
        }
        out_res
    };

    for item in compile_results {
        let (idx, obj_path, obj_guard, key_opt) = item.map_err(|e| (e, Vec::new()))?;
        if let (Some(cdir), Some((key, entry_name))) = (&cache, key_opt)
            && let Ok(obj_bytes) = std::fs::read(&obj_path)
        {
            cdir.write_envelope(&entry_name, &key, &obj_bytes);
        }
        leaf_guards.push(obj_guard);
        leaf_objs[idx] = Some(obj_path);
    }

    let mut extra_obj_path: Option<PathBuf> = None;
    if let Some(aot_bytes) = extra_aot_obj {
        let p = allocate_unique_temp_path(hash ^ 0x517c_c1b7_2722_0a95, "o")
            .map_err(|e| (e, Vec::new()))?;
        std::fs::write(&p, aot_bytes)
            .map_err(|e| (format!("failed to write packed AOT object: {e}"), Vec::new()))?;
        leaf_guards.push(TempFileGuard(Some(p.clone())));
        extra_obj_path = Some(p);
    }

    let safe_c = cc_safe_path(&c_path);
    let safe_rt = cc_safe_path(rt_lib);
    let safe_tmp = cc_safe_path(&tmp_out);
    let mut cmd = Command::new(cc);
    if driver_o0 {
        cmd.arg("-std=gnu11").arg("-O0").arg("-w");
        if opts.ubsan {
            cmd.arg("-fsanitize=undefined")
                .arg("-fno-sanitize-recover=undefined");
        }
    } else {
        configure_cc_common(&mut cmd, opts);
    }
    cmd.arg(&safe_c);
    if let Some(ref p) = extra_obj_path {
        cmd.arg(cc_safe_path(p));
    }
    for obj in leaf_objs.iter().flatten() {
        cmd.arg(cc_safe_path(obj));
    }
    cmd.arg(&safe_rt).arg("-o").arg(&safe_tmp);
    #[cfg(target_env = "msvc")]
    crate::leaf_link::link_msvc_runtime(&mut cmd);
    #[cfg(target_os = "linux")]
    {
        cmd.arg("-Wl,--gc-sections");
        if !opts.ubsan {
            cmd.arg("-s");
        }
        cmd.args(["-lm", "-ldl", "-lpthread"]);
    }
    #[cfg(target_os = "macos")]
    {
        cmd.arg("-Wl,-dead_strip");
        cmd.args(["-lm", "-lpthread"]);
        // Standalone AOT runtime with `+net` links `rustls-platform-verifier` / `security-framework`.
        if rt_lib
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.contains("standalone"))
        {
            cmd.args(["-framework", "CoreFoundation", "-framework", "Security"]);
        }
    }

    let out = cmd
        .output()
        .map_err(|e| (format!("failed to invoke `{cc}`: {e}"), cached_entry_names.clone()))?;
    if !out.status.success() {
        // MSVC link.exe reports unresolved symbols on stdout through clang.
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err((
            format!("`{cc}` failed ({}):\n{stdout}{stderr}", out.status),
            cached_entry_names,
        ));
    }
    #[cfg(target_os = "macos")]
    if opts.optimize_size && !opts.ubsan {
        let _ = Command::new("strip").arg("-x").arg(&safe_tmp).status();
    }
    std::fs::rename(&tmp_out, output).map_err(|e| {
        (
            format!("failed to rename AOT binary to {}: {e}", output.display()),
            Vec::new(),
        )
    })?;
    tmp_guard.0 = None;
    Ok(())
}

fn compile_one_leaf_obj(
    cc: &str,
    leaf_flags: &[String],
    hash: u64,
    idx: usize,
    stem: &str,
    leaf_c: &str,
    key_opt: Option<CacheKeyEntry>,
) -> Result<CompiledLeafItem, String> {
    let leaf_hash = hash.wrapping_mul(0x1000_0000_01b3).wrapping_add(idx as u64 + 1);
    let (lc_path, _lc_guard) = create_unique_temp_c(leaf_hash, leaf_c)?;
    let obj_path = allocate_unique_temp_path(leaf_hash, "o")?;
    let obj_guard = TempFileGuard(Some(obj_path.clone()));
    let mut lcmd = Command::new(cc);
    for f in leaf_flags {
        lcmd.arg(f);
    }
    lcmd.arg("-c")
        .arg(cc_safe_path(&lc_path))
        .arg("-o")
        .arg(cc_safe_path(&obj_path));
    let lout = lcmd
        .output()
        .map_err(|e| format!("failed to invoke `{cc}` for `.ibx.ts` leaf `{stem}`: {e}"))?;
    if !lout.status.success() {
        let stderr = String::from_utf8_lossy(&lout.stderr);
        return Err(format!(
            "`{cc}` failed compiling `.ibx.ts` leaf `{stem}` ({}):\n{stderr}",
            lout.status
        ));
    }
    Ok((idx, obj_path, obj_guard, key_opt))
}
