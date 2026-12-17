#![cfg(feature = "builder")]
//! End-to-end integration tests for `LLP 0020.027` zero-glue `.ibx.ts` imports in `ibex run`
//! and `ibex build --aot` (including multi-leaf linking, `Buffer extends Uint8Array` zero-copy
//! re-view, flat POD `Value<T>` structs, overlap trap, `IBEX_SEAM_STRICT=1`, and security fences).

use std::path::{Path, PathBuf};
use std::process::Command;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "ibex_0020_026_{tag}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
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

fn ibex_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ibex"))
}

fn locate_aot_rt() -> Option<PathBuf> {
    let bin = ibex_bin();
    let target_dir = bin.parent()?.parent()?;
    for sub in ["debug", "release", "release-size"] {
        let cand = target_dir.join(sub).join("libibex_standalone_aot_rt.a");
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

#[test]
fn ibex_run_imports_certified_ibx_ts_and_enforces_gates() {
    let td = TempDir::new("run");

    // 1. Valid `.ibx.ts` kernel importing `@ibex/std/crypto`.
    std::fs::write(
        td.path().join("kernel.ibx.ts"),
        r#"import { certify, type In, type Out, type i32 } from "@ibex/prelude";
import { sha256 } from "@ibex/std/crypto";

export function hashBytes(src: In<Uint8Array>, out: Out<Uint8Array>): i32 {
    certify("no-alloc", "bounds-eliminated", "no-trap", "terminates", "bit-exact");
    return sha256(src, out, 0);
}
"#,
    )
    .unwrap();

    // Diamond import: both `helper.ts` and `app.ts` import `./kernel.ibx.ts`.
    std::fs::write(
        td.path().join("helper.ts"),
        r#"import { hashBytes } from "./kernel.ibx.ts";
export function digestFirstByte(buf: Uint8Array): number {
    const out = new Uint8Array(32);
    const n = hashBytes(buf, out);
    if (n !== 32) throw new Error("unexpected len " + n);
    return out[0];
}
"#,
    )
    .unwrap();

    std::fs::write(
        td.path().join("app.ts"),
        r#"import { hashBytes } from "./kernel.ibx.ts";
import { digestFirstByte } from "./helper.ts";

const input = new Uint8Array([97, 98, 99]); // "abc"
const out = new Uint8Array(32);
const n = hashBytes(input, out);
const b0 = digestFirstByte(input);
// SHA-256("abc")[0] == 0xba == 186
console.log("n=" + n + ",b0=" + b0 + ",eq=" + (out[0] === b0));
"#,
    )
    .unwrap();

    let out = crate::compat::trusted(Command::new(ibex_bin()))
        .args(["run", &td.path().join("app.ts").to_string_lossy()])
        .output()
        .expect("ibex run");
    assert!(
        out.status.success(),
        "ibex run failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "n=32,b0=186,eq=true");

    // 2. Bare `.ibx.ts` entry fails with actionable ESM diagnostic (Fork B = B2).
    let bare = crate::compat::trusted(Command::new(ibex_bin()))
        .args(["run", &td.path().join("kernel.ibx.ts").to_string_lossy()])
        .output()
        .expect("ibex run bare ibx");
    assert!(!bare.status.success());
    let bare_err = String::from_utf8_lossy(&bare.stderr);
    assert!(
        bare_err.contains("cannot execute") && bare_err.contains("--test"),
        "expected ESM guidance, got: {bare_err}"
    );

    // 3. Non-embeddable kernel (allocating export) is rejected uniformly even in `ibex run` (`IBX1021`).
    std::fs::write(
        td.path().join("bad_embed.ibx.ts"),
        r#"import { type i32 } from "@ibex/prelude";
export function makeBuf(n: i32): Uint8Array {
    return new Uint8Array(n);
}
"#,
    )
    .unwrap();
    std::fs::write(
        td.path().join("bad_app.ts"),
        r#"import { makeBuf } from "./bad_embed.ibx.ts";
console.log(makeBuf(4).length);
"#,
    )
    .unwrap();
    let bad = crate::compat::trusted(Command::new(ibex_bin()))
        .args(["run", &td.path().join("bad_app.ts").to_string_lossy()])
        .output()
        .expect("ibex run bad_embed");
    assert!(!bad.status.success(), "expected non-embeddable leaf to fail");

    // 4. Certification error surfaces cleanly (never silently falls back to Bun).
    std::fs::write(
        td.path().join("bad_cert.ibx.ts"),
        r#"import { certify, type In, type i32 } from "@ibex/prelude";
export function oob(src: In<Uint8Array>, idx: i32): i32 {
    certify("bounds-eliminated");
    return src[idx];
}
"#,
    )
    .unwrap();
    std::fs::write(
        td.path().join("bad_cert_app.ts"),
        r#"import { oob } from "./bad_cert.ibx.ts";
console.log(oob(new Uint8Array(4), 0));
"#,
    )
    .unwrap();
    let cert_fail = crate::compat::trusted(Command::new(ibex_bin()))
        .args(["run", &td.path().join("bad_cert_app.ts").to_string_lossy()])
        .output()
        .expect("ibex run bad_cert");
    assert!(!cert_fail.status.success());
    let cert_err = String::from_utf8_lossy(&cert_fail.stderr);
    assert!(
        cert_err.contains("IBX2002"),
        "expected IBX2002 diagnostic, got: {cert_err}"
    );
}

#[test]
fn ibex_build_aot_multi_leaf_buffer_pod_and_strict_seam() {
    let Some(rt_lib) = locate_aot_rt() else {
        eprintln!("skipping AOT leaf test: libibex_standalone_aot_rt.a not built");
        return;
    };
    let td = TempDir::new("aot");

    // Leaf 1: TypedArray / Buffer input + mutable output + overlap check.
    std::fs::write(
        td.path().join("leaf_buf.ibx.ts"),
        r#"import { certify, type In, type Out, type i32 } from "@ibex/prelude";

export function sumBytes(src: In<Uint8Array>): i32 {
    certify("no-alloc", "bounds-eliminated", "no-trap", "terminates", "bit-exact");
    let acc: i32 = 0;
    for (let i: i32 = 0; i < src.length; i++) {
        acc = (acc + src[i]) | 0;
    }
    return acc;
}

export function copyXor(src: In<Uint8Array>, dst: Out<Uint8Array>, mask: i32): i32 {
    certify("no-alloc", "bounds-eliminated", "no-trap", "terminates", "bit-exact");
    const n: i32 = src.length < dst.length ? src.length : dst.length;
    for (let i: i32 = 0; i < n; i++) {
        dst[i] = (src[i] ^ mask) & 0xff;
    }
    return n;
}
"#,
    )
    .unwrap();

    // Leaf 2: Flat POD Value<T> struct param & return (distinct TU, proving zero C symbol clashes!).
    std::fs::write(
        td.path().join("leaf_pod.ibx.ts"),
        r#"import { certify, type Value, type i32, type f64 } from "@ibex/prelude";

export type StepState = Value<{
    readonly ok: boolean;
    readonly count: i32;
    readonly energy: f64;
}>;

export function advance(st: StepState, delta: f64): StepState {
    certify("no-alloc", "bounds-eliminated", "no-trap", "terminates", "bit-exact");
    return {
        ok: st.ok,
        count: (st.count + 1) | 0,
        energy: st.energy + delta,
    };
}
"#,
    )
    .unwrap();

    let data_file = td.path().join("sample.bin");
    std::fs::write(&data_file, [10u8, 20, 30, 40]).unwrap();

    std::fs::write(
        td.path().join("app.ts"),
        format!(
            r#"import {{ readFileSync }} from "node:fs";
import {{ sumBytes, copyXor }} from "./leaf_buf.ibx.ts";
import {{ advance }} from "./leaf_pod.ibx.ts";

// 1. CLI `readFileSync` returns `Buffer extends Uint8Array` — MUST engage native C11 (zero decline!).
const buf = readFileSync({:?});
const total = sumBytes(buf);
const dst = new Uint8Array(4);
const copied = copyXor(buf, dst, 1);

// 2. Flat POD struct param & return across Leaf 2.
const next = advance({{ ok: true, count: 41, energy: 1.5 }}, 2.25);

// 3. Writable overlap MUST throw RangeError (never decline!).
let overlapErr = "";
try {{
    const shared = new Uint8Array([1, 2, 3, 4]);
    copyXor(shared, shared.subarray(1), 0xff);
}} catch (e: any) {{
    overlapErr = e.name + ":" + e.message;
}}

console.log(JSON.stringify({{
    total,
    copied,
    dst0: dst[0],
    ok: next.ok,
    count: next.count,
    energy: next.energy,
    overlapErr,
}}));
"#,
            data_file.to_string_lossy()
        ),
    )
    .unwrap();

    let app_ts = td.path().join("app.ts");
    let bin_out = td.path().join("app_bin");

    // Verify `--aot` + leaves + `--no-lockdown` fails closed!
    let bad_ld = crate::compat::trusted(Command::new(ibex_bin()))
        .args([
            "build",
            "--aot",
            "--no-lockdown",
            "--aot-rt",
            &rt_lib.to_string_lossy(),
            "-o",
            &bin_out.to_string_lossy(),
            &app_ts.to_string_lossy(),
        ])
        .output()
        .expect("ibex build --no-lockdown");
    assert!(!bad_ld.status.success(), "expected --no-lockdown with leaves to fail");

    // Build real native AOT binary!
    let build = crate::compat::trusted(Command::new(ibex_bin()))
        .args([
            "build",
            "--aot",
            "--aot-rt",
            &rt_lib.to_string_lossy(),
            "-o",
            &bin_out.to_string_lossy(),
            &app_ts.to_string_lossy(),
        ])
        .output()
        .expect("ibex build --aot");
    assert!(
        build.status.success(),
        "ibex build --aot failed:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    let build_out = String::from_utf8_lossy(&build.stdout);
    assert!(
        build_out.contains("ibx leaf") && build_out.contains("native export(s)"),
        "expected per-leaf native export report, got: {build_out}"
    );

    // Execute compiled AOT binary with `IBEX_SEAM_STRICT=1` to PROVE zero SEAM declines!
    let run = Command::new(&bin_out)
        .env("IBEX_SEAM_STRICT", "1")
        .output()
        .expect("run aot bin");
    assert!(
        run.status.success(),
        "AOT binary failed under IBEX_SEAM_STRICT=1:\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let line = String::from_utf8_lossy(&run.stdout).trim().to_string();
    assert_eq!(
        line,
        r#"{"total":100,"copied":4,"dst0":11,"ok":true,"count":42,"energy":3.75,"overlapErr":"RangeError:ibex-ts trap: aliased mutable buffer"}"#
    );
}

mod compat;
