//! End-to-end CLI tests for LLP 0005.005: `--stats` GC pause telemetry, TLA execution/rejection,
//! and opt-in `--features intl`.

use std::{
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

use ibex_compile::{CompileOptions, compile_file};
#[cfg(feature = "intl")]
use ibex_compile::compile_source;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let n = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "ibex-cli-p5-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn write(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let p = self.0.join(rel);
        std::fs::write(&p, bytes).unwrap();
        p
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// @ref LLP 0014.000#2.4 — a detached console must never unwind through dispatch
#[test]
fn disconnected_guest_output_finishes_and_reports_io_failure() {
    let dir = TempDir::new("console");
    let main = dir.write(
        "main.mjs",
        b"console.log('out'); console.warn('warn'); print('raw'); console.error('end');",
    );
    let ibc = compile_file(&main, &CompileOptions::default()).unwrap();
    let path = dir.write("console.ibc", &ibc);
    for closed_stdout in [true, false] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_ibex3"));
        if closed_stdout {
            cmd.stdout(writer);
        } else {
            cmd.stderr(writer);
        }
        let out = cmd.arg(&path).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        if closed_stdout {
            assert_eq!(out.stderr, b"warn\nend\n");
        } else {
            assert_eq!(out.stdout, b"out\nraw\n");
        }
    }
}

#[test]
fn cli_stats_prints_separate_minor_and_major_gc_telemetry_and_runs_tla() {
    let dir = TempDir::new("stats-tla");
    dir.write("dep.mjs", b"export const v = await Promise.resolve(21);\n");
    let main = dir.write(
        "main.mjs",
        b"import { v } from './dep.mjs';\nlet a = []; for (let i = 0; i < 5000; i++) a.push({ i });\nconsole.log(v * 2, a.length);\n",
    );
    let ibc = compile_file(&main, &CompileOptions::default()).unwrap();
    let ibc_path = dir.write("bundle.ibc", &ibc);

    let out = Command::new(env!("CARGO_BIN_EXE_ibex3"))
        .arg("--stats")
        .arg(&ibc_path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "ibex3 failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(stdout.trim(), "42 5000");
    assert!(stderr.contains("minor_gcs="), "stderr: {stderr}");
    assert!(stderr.contains("minor_gc_total_us="), "stderr: {stderr}");
    assert!(stderr.contains("minor_gc_max_us="), "stderr: {stderr}");
    assert!(stderr.contains("minor_gc_buckets="), "stderr: {stderr}");
    assert!(stderr.contains("major_gcs="), "stderr: {stderr}");
    assert!(stderr.contains("major_gc_total_us="), "stderr: {stderr}");
    assert!(stderr.contains("major_gc_max_us="), "stderr: {stderr}");
    assert!(stderr.contains("major_gc_buckets="), "stderr: {stderr}");

    // Uncaught TLA rejection exits non-zero
    let bad = dir.write("bad.mjs", b"await Promise.reject(new Error('cli-tla-err'));\n");
    let bad_ibc = compile_file(&bad, &CompileOptions::default()).unwrap();
    let bad_path = dir.write("bad.ibc", &bad_ibc);
    let bad_out = Command::new(env!("CARGO_BIN_EXE_ibex3"))
        .arg(&bad_path)
        .output()
        .unwrap();
    assert!(!bad_out.status.success());
    assert!(String::from_utf8_lossy(&bad_out.stderr).contains("cli-tla-err"));
}

#[cfg(feature = "intl")]
#[test]
fn cli_intl_feature_exposes_intl_end_to_end() {
    let dir = TempDir::new("intl-cli");
    let src = r#"
const c = Intl.getCanonicalLocales(["en-us", "DE-de"]).join(",");
const n = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD" }).format(1234.5);
const d = new Intl.DateTimeFormat("en-US", { dateStyle: "short", timeZone: "UTC" }).format(new Date(1736957375000));
console.log(c + "|" + n + "|" + d);
"#;
    let ibc = compile_source(src, &CompileOptions::default()).unwrap();
    let ibc_path = dir.write("intl.ibc", &ibc);
    let out = Command::new(env!("CARGO_BIN_EXE_ibex3"))
        .arg(&ibc_path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "ibex3 --features intl failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8(out.stdout).unwrap().trim(),
        "en-US,de-DE|$1,234.50|1/15/25"
    );
}

/// @ref LLP 0029#3.3 — the last buffer that fits must account for whole
/// executable mappings, even when shorter bodies share one fewer slab.
#[cfg(all(unix, target_arch = "x86_64", feature = "jit"))]
#[test]
fn scalar_transfers_and_terminal_reads_charge_live_jit_pages() {
    use std::fmt::Write;

    let tmp = TempDir::new("jit-heap-admission");
    let options = CompileOptions {
        is_script: true,
        ..Default::default()
    };
    // @ref LLP 0032.003#2.2 — exercise direct binary64 transfers.
    let arithmetic = (1..=52)
        .map(|k| format!("x=-x+{k}.125;"))
        .collect::<String>();
    // @ref LLP 0032.001#2.3 — vary the number of calls before a sole terminal read.
    for (count, calls, checksum) in [(9, 0, "33921"), (9, 3, "4284 1836"), (6, 19, "2856 7752")] {
        let mut source = String::new();
        if calls == 0 {
            source.push_str("var x0=1;");
            for j in 0..count {
                writeln!(
                    source,
                    "function f{j}(x){{for(let i=0;i<2;++i){{{arithmetic}}}return x+{j};}}"
                )
                .unwrap();
            }
            source.push_str("let sum=0;");
            for j in 0..count {
                writeln!(source, "for(let i=0;i<65;++i)sum+=f{j}(x0+i%3);").unwrap();
            }
            source.push_str("print(sum);");
        } else {
            let callbacks = "action();".repeat(calls);
            source.push_str(
                "let seen=0;function pass(){seen++;} let action=pass; const a={0:3,1:4};",
            );
            for j in 0..count {
                writeln!(source, "function f{j}(a,k){{if(k<0){{let v=2;for(let i=0;i<3;i++)v+=i*i;return v;}}{callbacks}return a[k];}}").unwrap();
            }
            source.push_str("let sum=0;");
            for j in 0..count {
                writeln!(
                    source,
                    "for(let i=0;i<34;i++)sum+=f{j}(a,0)+f{j}(a,1)+f{j}(a,-1);"
                )
                .unwrap();
            }
            source.push_str("print(sum,seen);");
        }
        source.push_str("let hold=new ArrayBuffer(Date.now());print(hold.byteLength);");
        let bytes = ibex_compile::compile_source(&source, &options).unwrap();
        let ibc = tmp.write("admission.ibc", &bytes);

        // Pass the size through the deterministic clock to keep bytecode, constants
        // and VM overhead identical on both sides of the allocation boundary.
        let run = |size: usize, disabled: bool| {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_ibex3"));
            cmd.args([
                "--jit",
                "--jit-stats",
                "--max-heap-mb",
                "4",
                "--no-lockdown",
                "--print-fuel",
            ]);
            let control = if calls == 0 {
                cmd.env("IBEX_JIT_NO_DEFER_TA", "1");
                "IBEX_JIT_NO_DIRECT_FLOAT"
            } else {
                cmd.args(["--jit-threshold", "5"])
                    .env("IBEX_JIT_NO_DIRECT_FLOAT", "1");
                "IBEX_JIT_NO_DEFER_TA"
            };
            cmd.env_remove(control);
            if disabled {
                cmd.env(control, "1");
            }
            let out = cmd
                .arg("--now-ms")
                .arg(size.to_string())
                .arg(&ibc)
                .output()
                .unwrap();
            let err = String::from_utf8(out.stderr).unwrap();
            let code = out.status.code().unwrap();
            assert!(matches!(code, 0 | 5), "{err}");
            let prefix = format!("jit: compiled_fns={count} code_bytes=");
            let stat = |key: &str| {
                err.lines()
                    .find_map(|s| s.strip_prefix(key)?.parse::<usize>().ok())
                    .unwrap_or_else(|| panic!("missing {key} in {err}"))
            };
            let expected = if code == 0 {
                format!("{checksum}\n{size}\n")
            } else {
                format!("{checksum}\n")
            };
            assert_eq!(String::from_utf8(out.stdout).unwrap(), expected, "{err}");
            (code, stat(&prefix), stat("fuel_spent="))
        };

        // Calibrate on this executable. Check both adjacent sizes with the
        // optimized code, allowing exactly the difference in charged bytes.
        let (mut lo, mut hi) = (1, 4 << 20);
        let (status, before, fuel) = run(lo, true);
        assert_eq!(status, 0);
        assert_eq!(run(hi, true), (5, before, fuel));
        while hi - lo > 1 {
            let mid = lo + (hi - lo) / 2;
            if run(mid, true).0 == 0 {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let (status, after, spent) = run(1, false);
        assert_eq!((status, spent), (0, fuel));
        for (size, status) in [(lo, 0), (hi, 5)] {
            assert_eq!(run(size, true), (status, before, fuel));
            assert_eq!(run(size + before - after, false), (status, after, fuel));
        }
    }
}
