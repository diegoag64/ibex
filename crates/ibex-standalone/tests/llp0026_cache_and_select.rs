//! Integration tests for `LLP 0026.000` (selective AOT cost model + packed `.o` reuse)
//! and `LLP 0026.003` (hardened two-tier content-addressed `.ibx.ts` leaf cache).

use std::collections::BTreeSet;
use std::env::consts::EXE_EXTENSION;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "ibex_llp0026_{tag}_{}_{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn ibex_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ibex"))
}

fn ensure_standalone_aot_rt() -> PathBuf {
    let root = workspace_root();
    let name = if cfg!(target_env = "msvc") {
        "ibex_standalone_aot_rt.lib"
    } else {
        "libibex_standalone_aot_rt.a"
    };
    let cand_rel = root.join("target/release").join(name);
    if cand_rel.is_file() {
        return cand_rel;
    }
    let cand_dbg = root.join("target/debug").join(name);
    if cand_dbg.is_file() {
        return cand_dbg;
    }
    let st = Command::new("cargo")
        .current_dir(&root)
        .args(["build", "-p", "ibex-standalone-aot-rt"])
        .status()
        .expect("build ibex-standalone-aot-rt");
    assert!(st.success(), "cargo build -p ibex-standalone-aot-rt failed");
    cand_dbg
}

fn list_dir_names(dir: &Path) -> BTreeSet<String> {
    if !dir.is_dir() {
        return BTreeSet::new();
    }
    fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .collect()
}

#[test]
fn llp0026_003_leaf_cache_hit_reorder_invalidate_corrupt_and_no_cache() {
    let td = TempDir::new("leaf_cache");
    let cache_dir = td.path().join("priv_cache");
    let rt_lib = ensure_standalone_aot_rt();

    let leaf_a = td.path().join("leaf_a.ibx.ts");
    let leaf_b = td.path().join("leaf_b.ibx.ts");
    let entry = td.path().join("main.ts");

    fs::write(
        &leaf_a,
        "import type { i32 } from \"ibex\";\nexport function addA(x: i32): i32 { return (x + 10) | 0; }\n",
    )
    .unwrap();
    fs::write(
        &leaf_b,
        "import type { i32 } from \"ibex\";\nexport function addB(x: i32): i32 { return (x + 20) | 0; }\n",
    )
    .unwrap();
    fs::write(
        &entry,
        "import { addA } from \"./leaf_a.ibx.ts\";\nimport { addB } from \"./leaf_b.ibx.ts\";\nconsole.log(addA(1), addB(2));\n",
    )
    .unwrap();

    let build_with = |out_name: &str, extra_args: &[&str], cdir: &Path| -> PathBuf {
        let out_bin = td.path().join(out_name).with_extension(EXE_EXTENSION);
        let mut cmd = crate::compat::trusted(Command::new(ibex_bin()));
        cmd.env("IBEX_LEAF_CACHE_DIR", cdir);
        cmd.args([
            "build",
            "--aot",
            "--aot-leaves-only",
            "--aot-rt",
            rt_lib.to_str().unwrap(),
        ]);
        cmd.args(extra_args);
        cmd.args([entry.to_str().unwrap(), "-o", out_bin.to_str().unwrap()]);
        let out = cmd.output().expect("run ibex build");
        assert!(
            out.status.success(),
            "ibex build {out_name} failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        out_bin
    };

    let run_bin = |bin: &Path| -> String {
        let out = Command::new(bin)
            .env("IBEX_SEAM_STRICT", "1")
            .output()
            .expect("run built binary");
        assert!(
            out.status.success(),
            "built binary {} failed:\nstdout: {}\nstderr: {}",
            bin.display(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };

    // 1. Cold build populates 2 Tier-A (`a_*.bin`) and 2 Tier-B (`b_*.o`) entries.
    let bin1 = build_with("app1", &[], &cache_dir);
    assert_eq!(run_bin(&bin1), "11 22");
    let entries_after_cold = list_dir_names(&cache_dir);
    let tier_a_count = entries_after_cold.iter().filter(|n| n.starts_with("a_")).count();
    let tier_b_count = entries_after_cold.iter().filter(|n| n.starts_with("b_")).count();
    assert_eq!(tier_a_count, 2, "expected 2 Tier-A entries: {entries_after_cold:?}");
    assert_eq!(tier_b_count, 2, "expected 2 Tier-B entries: {entries_after_cold:?}");

    // 2. Reordering imports in main.ts must reuse BOTH Tier-A & Tier-B (0 new cache entries!).
    fs::write(
        &entry,
        "import { addB } from \"./leaf_b.ibx.ts\";\nimport { addA } from \"./leaf_a.ibx.ts\";\nconsole.log(addA(1), addB(2));\n",
    )
    .unwrap();
    let bin2 = build_with("app2", &[], &cache_dir);
    assert_eq!(run_bin(&bin2), "11 22");
    assert_eq!(
        list_dir_names(&cache_dir),
        entries_after_cold,
        "reordered imports must hit existing Tier-A & Tier-B cache entries"
    );

    // 3. Corrupting Tier-B `.o` files must be detected via SHA-256 envelope and recover cleanly.
    for name in &entries_after_cold {
        if name.starts_with("b_") {
            fs::write(cache_dir.join(name), b"corrupt junk bytes").unwrap();
        }
    }
    let bin3 = build_with("app3", &[], &cache_dir);
    assert_eq!(run_bin(&bin3), "11 22");

    // 4. Editing leaf_a.ibx.ts must soundly invalidate and produce the new output.
    fs::write(
        &leaf_a,
        "import type { i32 } from \"ibex\";\nexport function addA(x: i32): i32 { return (x + 100) | 0; }\n",
    )
    .unwrap();
    let bin4 = build_with("app4", &[], &cache_dir);
    assert_eq!(run_bin(&bin4), "101 22");

    // 5. Changing compile flags (`--aot-size` -> `-Os`) must key a distinct Tier-B `.o`.
    let before_size = list_dir_names(&cache_dir);
    let bin5 = build_with("app5", &["--aot-size"], &cache_dir);
    assert_eq!(run_bin(&bin5), "101 22");
    let after_size = list_dir_names(&cache_dir);
    let new_b = after_size
        .difference(&before_size)
        .filter(|n| n.starts_with("b_"))
        .count();
    assert_eq!(
        new_b, 2,
        "changing --aot-size must produce 2 distinct Tier-B entries"
    );

    // 6. `--no-cache` must not populate an empty cache directory.
    let nocache_dir = td.path().join("nocache");
    let bin6 = build_with("app6", &["--no-cache"], &nocache_dir);
    assert_eq!(run_bin(&bin6), "101 22");
    assert!(
        list_dir_names(&nocache_dir).is_empty(),
        "--no-cache must write 0 entries"
    );
}

mod compat;
