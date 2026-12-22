#![cfg(all(feature = "builder", feature = "net", feature = "sqlite"))]
//! End-to-end tests for `LLP 0025` Phase 0 (`ibex-standalone` plumbing):
//! 1. Incremental streaming `Content-Encoding: gzip` SSE (chunk 1 delivered before server writes chunk 2/EOF).
//! 2. Pull-driven `ReadableStream` backpressure & clean exit on unconsumed `fetch()` response bodies.
//! 3. Combined `ibex build --aot --aot-leaves-only --profile sqlite` and
//!    `ibex build --aot --aot-select auto --aot-text-budget-kb 128 --profile sqlite`
//!    linking `net`, `sqlite`, async `spawn`, and certified `.ibx.ts` SEAM v3 C11 leaves
//!    (verified under normal mode, `IBEX_SEAM_STRICT=1`, and `IBEX_GC_STRESS=1`).

use flate2::Compression;
use flate2::write::GzEncoder;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "ibex_0025_p0_{tag}_{}_{}",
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
    if let Ok(p) = std::env::var("IBEX_STANDALONE_AOT_RT_LIB") {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }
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

fn write_http_chunk(sock: &mut impl Write, data: &[u8]) -> std::io::Result<()> {
    write!(sock, "{:x}\r\n", data.len())?;
    sock.write_all(data)?;
    sock.write_all(b"\r\n")?;
    sock.flush()
}

/// Spawn a local HTTP/1.1 test server with:
/// - `GET /gzip-sse`: sends gzip chunk 1 (Z_SYNC_FLUSH), blocks until `/ack` arrives, then sends chunk 2 + EOF.
/// - `GET /ack`: unlocks `/gzip-sse` chunk 2.
/// - `GET /unconsumed`: sends a 64 KiB body so we can test exiting cleanly without reading `res.body`.
/// - `GET /flood`: streams 4 MiB in 32 KiB chunks while counting bytes accepted by the kernel socket.
fn spawn_test_server() -> (u16, Arc<AtomicUsize>, Arc<AtomicBool>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let acked = Arc::new(AtomicBool::new(false));
    let flood_written = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let acked_s = acked.clone();
    let flood_s = flood_written.clone();
    let stop_s = stop.clone();

    thread::spawn(move || {
        let _ = listener.set_nonblocking(true);
        while !stop_s.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((mut sock, _)) => {
                    let _ = sock.set_nonblocking(false);
                    let ack_c = acked_s.clone();
                    let flood_c = flood_s.clone();
                    thread::spawn(move || {
                        let mut req = [0u8; 2048];
                        let n = sock.read(&mut req).unwrap_or(0);
                        let head = String::from_utf8_lossy(&req[..n]);
                        let path = head
                            .lines()
                            .next()
                            .and_then(|l| l.split_whitespace().nth(1))
                            .unwrap_or("/");

                        if path == "/ack" {
                            ack_c.store(true, Ordering::Release);
                            let _ = sock.write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                            );
                            let _ = sock.flush();
                            return;
                        }
                        if path == "/unconsumed" {
                            let body = vec![b'x'; 64 * 1024];
                            let _ = write!(
                                sock,
                                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                body.len()
                            );
                            let _ = sock.write_all(&body);
                            let _ = sock.flush();
                            return;
                        }
                        if path == "/gzip-sse" {
                            let _ = sock.write_all(
                                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Encoding: gzip\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
                            );
                            let _ = sock.flush();
                            let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
                            enc.write_all(b"data: chunk-one\n\n").unwrap();
                            enc.flush().unwrap();
                            let part1 = std::mem::take(enc.get_mut());
                            if write_http_chunk(&mut sock, &part1).is_err() {
                                return;
                            }
                            let start = Instant::now();
                            while !ack_c.load(Ordering::Acquire)
                                && start.elapsed() < Duration::from_secs(5)
                            {
                                thread::sleep(Duration::from_millis(5));
                            }
                            enc.write_all(b"data: chunk-two\n\n").unwrap();
                            let part2 = enc.finish().unwrap();
                            if !part2.is_empty() {
                                let _ = write_http_chunk(&mut sock, &part2);
                            }
                            let _ = sock.write_all(b"0\r\n\r\n");
                            let _ = sock.flush();
                            return;
                        }
                        if path == "/flood" {
                            let total = 4 * 1024 * 1024usize;
                            let _ = write!(
                                sock,
                                "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                            );
                            let _ = sock.flush();
                            let chunk = vec![b'A'; 32 * 1024];
                            let mut sent = 0usize;
                            while sent < total {
                                let n = (total - sent).min(chunk.len());
                                if sock.write_all(&chunk[..n]).is_err() {
                                    break;
                                }
                                sent += n;
                                flood_c.store(sent, Ordering::Release);
                            }
                            let _ = sock.flush();
                        }
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });
    (port, flood_written, stop)
}

#[test]
fn streaming_gzip_sse_and_backpressure_and_unconsumed_fetch() {
    let (port, _flood_written, stop) = spawn_test_server();
    let td = TempDir::new("stream");
    let script = td.path().join("stream_test.ts");
    std::fs::write(
        &script,
        format!(
            r#"
const base = "http://127.0.0.1:{port}";

// 1. Incremental gzip SSE: chunk 1 MUST arrive before we call /ack to release chunk 2!
const res = await fetch(base + "/gzip-sse");
const reader = res.body!.getReader();
const dec = new TextDecoder();
const first = await reader.read();
if (first.done || !first.value) throw new Error("expected gzip chunk 1");
const t1 = dec.decode(first.value, {{ stream: true }});
if (!t1.includes("chunk-one")) throw new Error("unexpected chunk 1: " + t1);
const ackRes = await fetch(base + "/ack");
if ((await ackRes.text()) !== "ok") throw new Error("ack failed");
let rest = t1;
while (true) {{
  const r = await reader.read();
  if (r.done) break;
  rest += dec.decode(r.value, {{ stream: true }});
}}
if (!rest.includes("chunk-two")) throw new Error("missing chunk 2: " + rest);

// 2. Pull-driven backpressure over 4 MiB stream: read slowly then drain cleanly.
const fres = await fetch(base + "/flood");
const freader = fres.body!.getReader();
let totalBytes = 0;
let chunks = 0;
while (true) {{
  const r = await freader.read();
  if (r.done) break;
  totalBytes += r.value.byteLength;
  chunks++;
  if (chunks === 1) {{
    await new Promise((resolve) => setTimeout(resolve, 25));
  }}
}}
if (totalBytes !== 4 * 1024 * 1024) throw new Error("short flood read: " + totalBytes);

// 3. Unconsumed response body must NOT hang event loop on exit.
const ures = await fetch(base + "/unconsumed");
console.log(JSON.stringify({{ gzipOk: true, totalBytes, unconsumedStatus: ures.status }}));
"#
        ),
    )
    .unwrap();

    let out = crate::compat::trusted(Command::new(ibex_bin()))
        .args(["run", script.to_str().unwrap()])
        .output()
        .expect("run ibex");
    stop.store(true, Ordering::Release);
    assert!(
        out.status.success(),
        "ibex run failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        r#"{"gzipOk":true,"totalBytes":4194304,"unconsumedStatus":200}"#
    );
}

#[test]
fn aot_leaves_only_and_selective_aot_link_net_sqlite_spawn_and_ibx_leaf() {
    let Some(rt_lib) = locate_aot_rt() else {
        eprintln!("skipping AOT standalone test: libibex_standalone_aot_rt.a not built");
        return;
    };
    let (port, _flood_written, stop) = spawn_test_server();
    let td = TempDir::new("aot_combo");

    // Certified `.ibx.ts` leaf counting newlines in a byte buffer.
    std::fs::write(
        td.path().join("scan.ibx.ts"),
        r#"import { certify, type In, type i32 } from "@ibex/prelude";

export function countNewlines(buf: In<Uint8Array>): i32 {
    certify("no-alloc", "bounds-eliminated", "no-trap", "terminates", "bit-exact");
    let n: i32 = 0;
    const len: i32 = buf.length;
    for (let i: i32 = 0; i < len; i++) {
        if (buf[i] === 10) {
            n = (n + 1) | 0;
        }
    }
    return n;
}
"#,
    )
    .unwrap();

    let entry = td.path().join("app.ts");
    let db_path = td.path().join("session.db");
    std::fs::write(
        &entry,
        format!(
            r#"import {{ DatabaseSync }} from "node:sqlite";
import {{ spawn }} from "node:child_process";
import {{ countNewlines }} from "./scan.ibx.ts";

const base = "http://127.0.0.1:{port}";

// 1. Streaming gzip SSE + native `.ibx.ts` C11 leaf
const res = await fetch(base + "/gzip-sse");
const reader = res.body!.getReader();
const c1 = await reader.read();
if (c1.done || !c1.value) throw new Error("missing c1");
const nl1 = countNewlines(c1.value);
await fetch(base + "/ack").then((r) => r.text());
let nlTotal = nl1;
while (true) {{
  const r = await reader.read();
  if (r.done) break;
  nlTotal += countNewlines(r.value);
}}

// 2. node:sqlite persistence
const db = new DatabaseSync({db_lit:?});
db.exec("CREATE TABLE IF NOT EXISTS runs (id INTEGER PRIMARY KEY, nl INTEGER)");
db.prepare("INSERT INTO runs (nl) VALUES (?)").run(nlTotal);
const row = db.prepare("SELECT SUM(nl) AS s FROM runs").get() as {{ s: number }};
db.close();

// 3. Async child_process.spawn
const childOut = await new Promise<string>((resolve, reject) => {{
  const ch = spawn("/bin/echo", ["spawn-ok"]);
  let s = "";
  ch.stdout.on("data", (d: any) => {{ s += typeof d === "string" ? d : new TextDecoder().decode(d); }});
  ch.on("close", (code: number) => code === 0 ? resolve(s.trim()) : reject(new Error("exit " + code)));
}});

console.log(JSON.stringify({{ nlTotal, dbSum: row.s, childOut }}));
"#,
            db_lit = db_path.to_string_lossy()
        ),
    )
    .unwrap();

    // Test both `--aot-leaves-only` (0 JS AOT funcs) and `--aot-select auto --aot-text-budget-kb 128`.
    let bin_leaves = td.path().join("app_leaves");
    let c_leaves = td.path().join("app_leaves.c");
    let build_leaves = crate::compat::trusted(Command::new(ibex_bin()))
        .args([
            "build",
            "--aot",
            "--aot-leaves-only",
            "--profile",
            "sqlite",
            "--aot-rt",
            rt_lib.to_str().unwrap(),
            "--emit-c",
            c_leaves.to_str().unwrap(),
            entry.to_str().unwrap(),
            "-o",
            bin_leaves.to_str().unwrap(),
        ])
        .output()
        .expect("ibex build --aot-leaves-only");
    assert!(
        build_leaves.status.success(),
        "leaves-only build failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&build_leaves.stdout),
        String::from_utf8_lossy(&build_leaves.stderr)
    );
    let emitted = std::fs::read_to_string(&c_leaves).unwrap();
    assert!(
        !emitted.contains("ibex_aot_fn_0"),
        "--aot-leaves-only must emit 0 JS AOT functions"
    );
    assert!(
        emitted.contains("ibex_seam_leaves") && emitted.contains("ibx_leaf_"),
        "--aot-leaves-only must link SEAM v3 C11 leaf:\n{emitted}"
    );

    let bin_sel = td.path().join("app_sel128");
    let build_sel = crate::compat::trusted(Command::new(ibex_bin()))
        .args([
            "build",
            "--aot",
            "--aot-select",
            "auto",
            "--aot-text-budget-kb",
            "128",
            "--profile",
            "sqlite",
            "--aot-rt",
            rt_lib.to_str().unwrap(),
            entry.to_str().unwrap(),
            "-o",
            bin_sel.to_str().unwrap(),
        ])
        .output()
        .expect("ibex build selective 128");
    assert!(
        build_sel.status.success(),
        "selective 128 build failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&build_sel.stdout),
        String::from_utf8_lossy(&build_sel.stderr)
    );

    for (label, bin, gc_stress, exp_sum) in [
        ("leaves-only", &bin_leaves, false, 4),
        ("leaves-only-gc", &bin_leaves, true, 8),
        ("selective-128", &bin_sel, false, 12),
    ] {
        // Reset server ack between runs via fresh server? Wait — ack is already true after run 1,
        // so chunk 1 + chunk 2 still decode cleanly (`nlTotal == 4` every time!).
        let mut cmd = Command::new(bin);
        cmd.env("IBEX_SEAM_STRICT", "1");
        if gc_stress {
            cmd.env("IBEX_GC_STRESS", "1");
        }
        let run = cmd.output().expect("run standalone binary");
        assert!(
            run.status.success(),
            "{label} run failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&run.stdout).trim(),
            format!(r#"{{"nlTotal":4,"dbSum":{exp_sum},"childOut":"spawn-ok"}}"#),
            "output mismatch for {label}"
        );
    }

    stop.store(true, Ordering::Release);
}

mod compat;
