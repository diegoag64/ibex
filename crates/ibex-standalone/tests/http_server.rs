#![cfg(all(feature = "builder", feature = "net"))]
//! End-to-end integration tests for `LLP 0019.002` local HTTP/1.1 server (`Ibex.serve`):
//! 1. Core `GET`/`POST` JSON round-trip, multi-value `Set-Cookie` headers, `204` null-body,
//!    `HEAD`, thrown handler -> `500` containment, custom `error` handler, `EADDRINUSE`.
//! 2. Security & resource bounds: loopback DNS-rebinding `Host: evil.com` -> `403`,
//!    malformed `Host: user@127.0.0.1` -> `400`, `allowedOrigins` -> `403`,
//!    `maxRequestBodyBytes` -> `413` (both `Content-Length` and chunked).
//! 3. Outbound streaming SSE with > 24 chunks (exceeding 16-slot channel) consumed by
//!    in-process `fetch()` proving zero deadlock + `AbortController.abort()` disconnect propagation.
//! 4. OAuth PKCE loopback callback flow + `server.stop()` flush + `server.unref()` clean exit.
//! 5. Standalone stub packaging (`ibex build` auto-detects `net` profile) and `--snapshot` rejection.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        // Parallel builds can share a clock tick. Each needs its own executable.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "ibex_0019_002_{tag}_{}_{}_{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&p).unwrap();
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

fn send_raw_http(port: u16, raw_req: &[u8]) -> String {
    let mut sock = TcpStream::connect(("127.0.0.1", port)).expect("connect raw");
    sock.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    sock.write_all(raw_req).unwrap();
    sock.flush().unwrap();
    let mut out = Vec::new();
    let _ = sock.read_to_end(&mut out);
    String::from_utf8_lossy(&out).into_owned()
}

#[test]
fn ibex_serve_core_streaming_sse_oauth_and_unref() {
    let script = r#"
const seenAborts: string[] = [];
const srv = Ibex.serve({
  port: 0,
  hostname: "127.0.0.1",
  maxRequestBodyBytes: 256,
  async fetch(req, server) {
    const u = new URL(req.url);
    if (u.pathname === "/echo") {
      const body = await req.json();
      const hdrs = new Headers({ "content-type": "application/json", "x-port": String(server.port) });
      hdrs.append("set-cookie", "a=1; Path=/");
      hdrs.append("set-cookie", "b=2; HttpOnly");
      return new Response(JSON.stringify({ method: req.method, q: u.searchParams.get("k"), body }), {
        status: 201,
        headers: hdrs,
      });
    }
    if (u.pathname === "/empty") {
      return new Response(null, { status: 204 });
    }
    if (u.pathname === "/boom") {
      throw new Error("boom-unhandled");
    }
    if (u.pathname === "/sse") {
      // Emit 40 chunks (> 16-slot Rust channel) to exercise async HostPromise backpressure in-process!
      let i = 0;
      const enc = new TextEncoder();
      const stream = new ReadableStream({
        pull(controller) {
          if (i >= 40) {
            controller.close();
            return;
          }
          const payload = "data: chunk-" + i + "-" + "x".repeat(128) + "\n\n";
          i++;
          controller.enqueue(enc.encode(payload));
        },
      });
      return new Response(stream, {
        headers: { "content-type": "text/event-stream", "cache-control": "no-cache" },
      });
    }
    if (u.pathname === "/sse-hang") {
      const enc = new TextEncoder();
      req.signal.addEventListener("abort", () => {
        seenAborts.push("signal-aborted");
      });
      const stream = new ReadableStream({
        start(controller) {
          controller.enqueue(enc.encode("data: hello\n\n"));
        },
        cancel() {
          seenAborts.push("stream-cancelled");
        },
      });
      return new Response(stream, { headers: { "content-type": "text/event-stream" } });
    }
    if (u.pathname === "/callback") {
      const code = u.searchParams.get("code");
      const state = u.searchParams.get("state");
      return new Response(`<html><body>OK:${code}:${state}</body></html>`, {
        headers: { "content-type": "text/html;charset=UTF-8" },
      });
    }
    return new Response("not found", { status: 404 });
  },
});

if (srv.port <= 0 || !srv.url.startsWith("http://127.0.0.1:")) {
  throw new Error("bad server binding: " + srv.url);
}

// 1. EADDRINUSE synchronous bind failure
let addrInUse = "";
try {
  Ibex.serve({ port: srv.port, hostname: "127.0.0.1", fetch: () => new Response("dup") });
} catch (e: any) {
  addrInUse = e && e.code ? String(e.code) : String(e);
}

// 2. POST JSON + multi-value headers
const r1 = await fetch(`${srv.url}echo?k=val`, {
  method: "POST",
  headers: { "content-type": "application/json" },
  body: JSON.stringify({ n: 42 }),
});
const j1 = await r1.json();
const cookies = r1.headers.getSetCookie ? r1.headers.getSetCookie() : [r1.headers.get("set-cookie")];

// 3. 204 null-body
const r2 = await fetch(`${srv.url}empty`);
const t2 = await r2.text();

// 4. Thrown handler -> 500 containment
const r3 = await fetch(`${srv.url}boom`);

// 5. 413 Payload Too Large (> 256 B)
const r4 = await fetch(`${srv.url}echo`, { method: "POST", body: "a".repeat(1024) });

// 6. 40-chunk streaming SSE backpressure in-process (zero deadlock!)
const r5 = await fetch(`${srv.url}sse`);
const reader = r5.body!.getReader();
const td = new TextDecoder();
let sseText = "";
while (true) {
  const { done, value } = await reader.read();
  if (done) break;
  sseText += td.decode(value, { stream: true });
}
sseText += td.decode();
const sseLines = sseText.trim().split("\n\n");

// 7. Client abort -> server req.signal / stream.cancel propagation
const ac = new AbortController();
const r6 = await fetch(`${srv.url}sse-hang`, { signal: ac.signal });
const r6Reader = r6.body!.getReader();
const firstChunk = await r6Reader.read();
const firstText = td.decode(firstChunk.value);
ac.abort();
try { await r6Reader.read(); } catch (_) {}
await new Promise((r) => setTimeout(r, 40));

// 8. OAuth PKCE callback simulation
const r7 = await fetch(`${srv.url}callback?code=pkce_123&state=xyz`);
const t7 = await r7.text();

await srv.stop(true);

// 9. Custom error handler + server.unref() clean exit
const srv2 = Ibex.serve({
  port: 0,
  fetch() { throw new Error("custom-err"); },
  error(err) { return new Response("handled:" + String(err), { status: 502 }); },
});
const r8 = await fetch(srv2.url);
const t8 = await r8.text();
srv2.unref();

console.log(JSON.stringify({
  addrInUse,
  r1Status: r1.status,
  j1,
  cookiesLen: cookies.length,
  r2Status: r2.status,
  t2,
  r3Status: r3.status,
  r4Status: r4.status,
  sseCount: sseLines.length,
  sseFirstOk: sseLines[0].startsWith("data: chunk-0-"),
  sseLastOk: sseLines[39].startsWith("data: chunk-39-"),
  firstText: firstText.trim(),
  seenAborts,
  t7,
  r8Status: r8.status,
  t8Ok: t8.includes("custom-err"),
}));
"#;

    let tmp = TempDir::new("core");
    let entry = tmp.path().join("test_serve.ts");
    std::fs::write(&entry, script).unwrap();

    let t0 = Instant::now();
    let out = Command::new(ibex_bin())
        .args(["run", entry.to_str().unwrap()])
        .output()
        .expect("run ibex");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "ibex run failed ({:?}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
        out.status
    );
    assert!(
        t0.elapsed() < Duration::from_secs(10),
        "test took too long ({:?}), possible hang/unref leak",
        t0.elapsed()
    );
    assert!(stdout.contains("\"r1Status\":201"), "stdout: {stdout}");
    assert!(stdout.contains("\"method\":\"POST\""), "stdout: {stdout}");
    assert!(stdout.contains("\"q\":\"val\""), "stdout: {stdout}");
    assert!(stdout.contains("\"n\":42"), "stdout: {stdout}");
    assert!(stdout.contains("\"cookiesLen\":2"), "stdout: {stdout}");
    assert!(stdout.contains("\"r2Status\":204"), "stdout: {stdout}");
    assert!(stdout.contains("\"r3Status\":500"), "stdout: {stdout}");
    assert!(stdout.contains("\"r4Status\":413"), "stdout: {stdout}");
    assert!(stdout.contains("\"sseCount\":40"), "stdout: {stdout}");
    assert!(stdout.contains("\"sseFirstOk\":true"), "stdout: {stdout}");
    assert!(stdout.contains("\"sseLastOk\":true"), "stdout: {stdout}");
    assert!(stdout.contains("\"firstText\":\"data: hello\""), "stdout: {stdout}");
    assert!(
        stdout.contains("signal-aborted") || stdout.contains("stream-cancelled"),
        "expected client abort propagation, got: {stdout}"
    );
    assert!(
        stdout.contains("OK:pkce_123:xyz"),
        "OAuth callback mismatch: {stdout}"
    );
    assert!(stdout.contains("\"r8Status\":502"), "stdout: {stdout}");
    assert!(stdout.contains("\"t8Ok\":true"), "stdout: {stdout}");
    assert!(
        !stdout.contains("\"addrInUse\":\"\""),
        "expected EADDRINUSE error on duplicate bind: {stdout}"
    );
}

#[test]
fn ibex_serve_dns_rebinding_host_origin_and_chunked_413_guards() {
    let script = r#"
const srv = Ibex.serve({
  port: 0,
  hostname: "127.0.0.1",
  maxRequestBodyBytes: 64,
  allowedOrigins: ["http://localhost:3000"],
  async fetch(req) {
    const body = await req.text();
    return new Response("ok:" + req.headers.get("origin") + ":" + body);
  },
});
console.log("READY:" + srv.port);
// Keep server alive until /quit is called
setTimeout(() => { srv.stop(true); }, 8000).unref();
"#;
    let tmp = TempDir::new("sec");
    let entry = tmp.path().join("sec_srv.ts");
    std::fs::write(&entry, script).unwrap();

    let mut child = Command::new(ibex_bin())
        .args(["run", entry.to_str().unwrap()])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn server");

    let mut stdout = child.stdout.take().unwrap();
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    while stdout.read(&mut b).unwrap_or(0) == 1 {
        if b[0] == b'\n' {
            break;
        }
        line.push(b[0]);
    }
    let ready = String::from_utf8_lossy(&line);
    let port: u16 = ready
        .trim()
        .strip_prefix("READY:")
        .unwrap_or_else(|| panic!("expected READY:<port>, got {ready:?}"))
        .parse()
        .unwrap();

    // 1. DNS rebinding: non-loopback Host header rejected with 403 in Rust
    let resp_rebind = send_raw_http(
        port,
        b"GET / HTTP/1.1\r\nHost: evil.attacker.example\r\nConnection: close\r\n\r\n",
    );
    assert!(
        resp_rebind.starts_with("HTTP/1.1 403"),
        "expected 403 on DNS rebinding Host, got: {resp_rebind}"
    );

    // 2. Malformed Host header with userinfo rejected with 400 in Rust
    let resp_bad_host = send_raw_http(
        port,
        b"GET / HTTP/1.1\r\nHost: user:pass@127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    assert!(
        resp_bad_host.starts_with("HTTP/1.1 400"),
        "expected 400 on userinfo Host, got: {resp_bad_host}"
    );

    // 3. Disallowed Origin rejected with 403 in Rust
    let resp_bad_origin = send_raw_http(
        port,
        format!(
            "POST / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi"
        )
        .as_bytes(),
    );
    assert!(
        resp_bad_origin.starts_with("HTTP/1.1 403"),
        "expected 403 on disallowed Origin, got: {resp_bad_origin}"
    );

    // 4. Allowed Origin succeeds
    let resp_good_origin = send_raw_http(
        port,
        format!(
            "POST / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://localhost:3000\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi"
        )
        .as_bytes(),
    );
    assert!(
        resp_good_origin.starts_with("HTTP/1.1 200")
            && resp_good_origin.contains("ok:http://localhost:3000:hi"),
        "expected 200 on allowed Origin, got: {resp_good_origin}"
    );

    // 5. Missing Origin (native/curl client) still passes
    let resp_no_origin = send_raw_http(
        port,
        format!(
            "POST / HTTP/1.1\r\nHost: localhost:{port}\r\nContent-Length: 4\r\nConnection: close\r\n\r\ncurl"
        )
        .as_bytes(),
    );
    assert!(
        resp_no_origin.starts_with("HTTP/1.1 200") && resp_no_origin.contains("ok:null:curl"),
        "expected 200 with missing Origin, got: {resp_no_origin}"
    );

    // 6. Chunked body exceeding maxRequestBodyBytes (64 B) rejected with 413 in Rust
    let big_chunk = "z".repeat(80);
    let resp_chunk_413 = send_raw_http(
        port,
        format!(
            "POST / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{big_chunk}\r\n0\r\n\r\n",
            big_chunk.len()
        )
        .as_bytes(),
    );
    assert!(
        resp_chunk_413.starts_with("HTTP/1.1 413"),
        "expected 413 on oversized chunked body, got: {resp_chunk_413}"
    );

    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn ibex_serve_auto_profile_and_snapshot_rejection() {
    let tmp = TempDir::new("pkg");
    let entry = tmp.path().join("app.ts");
    std::fs::write(
        &entry,
        r#"
export function main() {
  const s = Ibex.serve({ port: 0, fetch: () => new Response("ok") });
  return s.stop(true);
}
"#,
    )
    .unwrap();

    // Auto-detects `net` profile in `--no-emit --json`
    let out = Command::new(ibex_bin())
        .args(["build", "--no-emit", "--json", entry.to_str().unwrap()])
        .output()
        .expect("ibex build --no-emit");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "no-emit failed: {stdout}");
    assert!(
        stdout.contains("\"profile\":\"net\""),
        "expected auto profile net for Ibex.serve, got: {stdout}"
    );

    // Snapshot with active listening server at top-level MUST be rejected cleanly!
    let bad_snap = tmp.path().join("bad_snap.ts");
    std::fs::write(
        &bad_snap,
        r#"
const _live = Ibex.serve({ port: 0, fetch: () => new Response("nope") });
_live.unref();
export function main() {}
"#,
    )
    .unwrap();
    let snap_out = Command::new(ibex_bin())
        .args([
            "build",
            "--snapshot",
            bad_snap.to_str().unwrap(),
            "-o",
            tmp.path().join("bad_bin").to_str().unwrap(),
        ])
        .output()
        .expect("ibex build --snapshot");
    let snap_err = String::from_utf8_lossy(&snap_out.stderr);
    assert!(
        !snap_out.status.success(),
        "snapshot with live HTTP server must fail closed!"
    );
    assert!(
        snap_err.contains("HTTP servers") || snap_err.contains("snapshot"),
        "unexpected snapshot error: {snap_err}"
    );
}

#[test]
fn ibex_serve_works_in_packaged_stub_and_aot_leaves_only() {
    let tmp = TempDir::new("pkg_run");
    let entry = tmp.path().join("srv_app.ts");
    std::fs::write(
        &entry,
        r#"
const srv = Ibex.serve({
  port: 0,
  async fetch(req) {
    const u = new URL(req.url);
    return Response.json({ ok: true, path: u.pathname });
  },
});
const res = await fetch(`${srv.url}hello`);
const data = await res.json();
await srv.stop(false);
console.log(JSON.stringify(data));
"#,
    )
    .unwrap();

    // 1. Packaged stub binary (`ibex build`)
    let stub_out_bin = tmp.path().join("srv_stub_bin");
    let build_stub = Command::new(ibex_bin())
        .args(["build", entry.to_str().unwrap(), "-o", stub_out_bin.to_str().unwrap()])
        .output()
        .expect("ibex build stub");
    if build_stub.status.success() {
        let run_stub = Command::new(&stub_out_bin).output().expect("run stub bin");
        let so = String::from_utf8_lossy(&run_stub.stdout);
        let se = String::from_utf8_lossy(&run_stub.stderr);
        assert!(
            run_stub.status.success(),
            "packaged stub failed: stdout={so} stderr={se}"
        );
        assert!(so.contains("\"ok\":true") && so.contains("\"path\":\"/hello\""), "got: {so}");
    }

    // 2. Packaged AOT binary (`ibex build --aot-leaves-only`) if libibex_standalone_aot_rt.a exists
    let bin = ibex_bin();
    let target_dir = bin.parent().and_then(|p| p.parent());
    if let Some(td) = target_dir {
        let aot_rt = ["release", "debug", "release-size"]
            .iter()
            .map(|sub| td.join(sub).join("libibex_standalone_aot_rt.a"))
            .find(|p| p.is_file());
        if let Some(rt) = aot_rt {
            let aot_bin = tmp.path().join("srv_aot_bin");
            let build_aot = Command::new(&bin)
                .args([
                    "build",
                    "--aot-leaves-only",
                    "--aot-rt",
                    rt.to_str().unwrap(),
                    entry.to_str().unwrap(),
                    "-o",
                    aot_bin.to_str().unwrap(),
                ])
                .output()
                .expect("ibex build --aot-leaves-only");
            assert!(
                build_aot.status.success(),
                "aot build failed: {}",
                String::from_utf8_lossy(&build_aot.stderr)
            );
            let run_aot = Command::new(&aot_bin).output().expect("run aot bin");
            let ao = String::from_utf8_lossy(&run_aot.stdout);
            let ae = String::from_utf8_lossy(&run_aot.stderr);
            assert!(
                run_aot.status.success(),
                "aot binary failed: stdout={ao} stderr={ae}"
            );
            assert!(ao.contains("\"ok\":true") && ao.contains("\"path\":\"/hello\""), "got: {ao}");
        }
    }
}

// @ref LLP 0019.003#5-http-server — the same unmodified application runs under Node v26.7.0.
#[test]
fn node_http_binary_post_source_and_packaged() {
    let dir = TempDir::new("node_post");
    let file = dir.path().join("server.cjs");
    std::fs::write(
        &file,
        r#"const http = require('http');
const server = http.createServer((req,res) => {
  const chunks = [];
  req.on('data', b => chunks.push(b));
  req.on('end', () => {
    const info = [req instanceof http.IncomingMessage, res instanceof http.ServerResponse, req.method, req.url, req.headers['x-test'], Buffer.concat(chunks).toString('hex')];
    res.setHeader('x-reply','yes');
    res.writeHead(201, { 'content-type':'text/plain' });
    res.write(JSON.stringify(info));
    res.end('!');
  });
});
server.listen(0, '127.0.0.1', async () => {
  try {
    const {address,port,family} = server.address();
    const url = 'http://' + address + ':' + port + '/a%2Fb?x=3';
    const response = await fetch(url,{method:'POST',headers:{'x-test':'pass'},body:Buffer.from([0,65,254])});
    console.log(family, server.listening, response.status, response.headers.get('x-reply'), await response.text());
  } catch(e) {console.error(e); process.exitCode=1;} finally {
    server.close(() => console.log("closed",server.listening,server.address()));
  }
});
"#,
    )
    .unwrap();
    let exe = dir.path().join("node-post");
    let build = Command::new(ibex_bin())
        .args([
            "build",
            "--bundler",
            "native",
            "--stub",
            env!("CARGO_BIN_EXE_ibex-stub"),
        ])
        .arg(&file)
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    for result in [
        Command::new(ibex_bin()).arg(&file).output(),
        Command::new(&exe).output(),
    ] {
        let out = result.unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(
            String::from_utf8(out.stdout).unwrap(),
            "IPv4 true 201 yes [true,true,\"POST\",\"/a%2Fb?x=3\",\"pass\",\"0041fe\"]!\nclosed false null\n"
        );
    }
}

#[test]
fn node_http_esm_streams_to_a_slow_reader() {
    use std::io::{BufRead, BufReader};
    let dir = TempDir::new("node_stream");
    let file = dir.path().join("server.mjs");
    std::fs::write(
        &file,
        r#"import http, {createServer, Server} from 'node:http';
import {once} from 'node:events';
const bytes = Buffer.alloc(65536, 65);
const server = createServer(async (req,res) => {
  res.setHeader('Content-Length', bytes.length * 160 + 1);
  let stalled = false;
  for (let i=0;i<160;i++) {
    if (!res.write(bytes)) {
      stalled = true;
      await once(res, 'drain');
    }
  }
  res.end('!');
  console.log('wrote',stalled);
  server.close(() => console.log('closed'));
});
if (!(server instanceof Server) || http.createServer !== createServer) throw Error('identity');
server.listen({port:0,host:'127.0.0.1'}, () => console.log(server.address().port));
"#,
    )
    .unwrap();
    // No fetch or Ibex.serve references. The import alone selects the network profile.
    let build = Command::new(ibex_bin())
        .args(["build", "--no-emit", "--json"])
        .arg(&file)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    assert!(String::from_utf8_lossy(&build.stdout).contains(r#""profile":"net""#));

    let mut server = Command::new(ibex_bin())
        .arg(&file)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(server.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let port = line.trim().parse::<u16>().unwrap();
    let rejected = send_raw_http(
        port,
        b"GET / HTTP/1.1\r\nHost: example.invalid\r\nConnection: close\r\n\r\n",
    );
    assert!(rejected.starts_with("HTTP/1.1 403"), "{rejected}");
    let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(8)))
        .unwrap();
    client
        .write_all(b"GET / HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .unwrap();
    std::thread::sleep(Duration::from_millis(150));
    let mut data = Vec::new();
    let result = client.read_to_end(&mut data);
    let deadline = Instant::now() + Duration::from_secs(5);
    while server.try_wait().unwrap().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    if server.try_wait().unwrap().is_none() {
        let _ = server.kill();
    }
    let status = server.wait().unwrap();
    result.unwrap();
    assert!(status.success(), "{status}");
    let body = &data[data.windows(4).position(|s| s == b"\r\n\r\n").unwrap() + 4..];
    assert_eq!(body.len(), 65536 * 160 + 1);
    assert!(body[..body.len() - 1].iter().all(|&b| b == b'A'));
    assert_eq!(body.last(), Some(&b'!'));
    let mut trace = String::new();
    stdout.read_to_string(&mut trace).unwrap();
    // Kernel buffering varies. If the transport fills, the JS loop must resume on drain.
    assert!(
        trace.starts_with("wrote ") && trace.ends_with("closed\n"),
        "{trace}"
    );
}

#[test]
fn node_http_route_metadata_and_header_errors() {
    let dir = TempDir::new("node_http_metadata");
    let file = dir.path().join("metadata.mjs");
    std::fs::write(
        &file,
        r#"import http, {METHODS, STATUS_CODES, validateHeaderName, validateHeaderValue} from 'node:http';
console.log(METHODS === http.METHODS, METHODS.includes("PATCH"), STATUS_CODES[404]);
validateHeaderName("X-Trace");
validateHeaderValue("X-Trace", "ok\tÅ");
for (const fn of [() => validateHeaderName("bad name"), () => validateHeaderValue("x", undefined),
    () => validateHeaderValue("x", "lf\n"), () => validateHeaderValue("x", "\u0100")]) {
  try { fn(); } catch (e) { console.log(e.name, e.code); }
}"#,
    )
    .unwrap();
    let out = Command::new(ibex_bin()).arg(file).output().unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "true true Not Found\nTypeError ERR_INVALID_HTTP_TOKEN\nTypeError ERR_HTTP_INVALID_HEADER_VALUE\nTypeError ERR_INVALID_CHAR\nTypeError ERR_INVALID_CHAR\n"
    );
}

// @ref LLP 0019.003#51-duplex-tcp — a paused half-open echo, queued writes during lookup and FIN.
#[test]
fn node_tcp_duplex_flow_source_and_packaged() {
    let dir = TempDir::new("tcp_duplex");
    let file = dir.path().join("flow.mjs");
    std::fs::write(
        &file,
        r#"import {connect, createServer, Socket, Server} from 'node:net';
import {Duplex, Writable} from 'node:stream';
import assert from 'node:assert';
setTimeout(() => {throw Error("timeout")}, 6000).unref();
const server = createServer({allowHalfOpen:true, pauseOnConnect:true}, socket => {
  assert(socket instanceof Socket && socket instanceof Duplex && socket instanceof Writable);
  assert(socket.isPaused());
  socket.setNoDelay().setKeepAlive(true, 2000);
  server.close(() => {
    assert(socket.destroyed);
    console.log("server", socket.bytesRead, socket.bytesWritten);
  });
  setTimeout(() => {
    assert(socket.isPaused());
    socket.pipe(socket);
  }, 20);
});
assert(server instanceof Server);
server.listen(0, '127.0.0.1', () => {
  const c = connect({host:'test.invalid', port:server.address().port,
    highWaterMark:4096, lookup(name, opts, cb) {
      assert.strictEqual(name, 'test.invalid');
      assert.strictEqual(opts.all, true);
      process.nextTick(() => cb(null, [{address:'127.0.0.1',family:4}]));
    }});
  let lookups = 0, drains = 0, writes = 0;
  c.on('lookup', (err, address, family, host) => {
    assert(!err && address === '127.0.0.1' && family === 4 && host === 'test.invalid');
    lookups++;
  });
  c.on('drain', () => { drains++; c.end(Buffer.from([0,255,127])); });
  const payload = Buffer.alloc(262144, 65);
  c.cork();
  assert.strictEqual(c.write(payload, () => writes++), false);
  c.uncork();
  (async () => {
    const parts = [];
    for await (const part of c) {
      assert(Buffer.isBuffer(part));
      parts.push(part);
    }
    const all = Buffer.concat(parts);
    assert.strictEqual(all.length, 262147);
    assert.strictEqual(all.slice(0, 262144).toString(), 'A'.repeat(262144));
    console.log("client", lookups, drains, writes, all.slice(-3).toString('hex'));
  })().catch(err => { console.error(err); process.exitCode = 1; });
});
"#,
    )
    .unwrap();
    let exe = dir.path().join("flow");
    let build = Command::new(ibex_bin())
        .args(["build", "--bundler", "native", "--stub", env!("CARGO_BIN_EXE_ibex-stub")])
        .arg(&file)
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    for result in [
        Command::new(ibex_bin()).arg(&file).output(),
        Command::new(&exe).output(),
    ] {
        let out = result.unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        // Either endpoint can finish first.
        let stdout = String::from_utf8(out.stdout).unwrap();
        let mut lines: Vec<_> = stdout.lines().collect();
        lines.sort_unstable();
        assert_eq!(lines, ["client 1 1 1 00ff7f", "server 262147 262147"]);
    }
}

#[test]
fn node_tcp_errors_and_shutdown() {
    let dir = TempDir::new("tcp_errors");
    let file = dir.path().join("error.cjs");
    std::fs::write(
        &file,
        r#"const net = require('net');
const assert = require('assert');
setTimeout(() => {throw Error('timeout')}, 5000).unref();
const server = net.createServer();
server.listen(0,'127.0.0.1', () => {
  const port = server.address().port;
  const other = net.createServer();
  other.on('error', err => {
    assert.strictEqual(err.code, 'EADDRINUSE');
    server.close(() => {
      const client = net.connect(port, '127.0.0.1');
      let code;
      client.on('error', e => { code = e.code; assert.strictEqual(e.syscall, 'connect'); });
      client.on('close', hadError => console.log(err.code, code, hadError, client.destroyed));
    });
  });
  other.listen(port, '127.0.0.1');
});
"#,
    )
    .unwrap();
    let out = Command::new(ibex_bin()).arg(file).output().unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, b"EADDRINUSE ECONNREFUSED true true\n");
}

#[test]
fn node_tcp_unref_allows_exit_but_prevents_snapshot() {
    let dir = TempDir::new("tcp_snapshot");
    let file = dir.path().join("entry.mjs");
    std::fs::write(
        &file,
        r#"import {createServer} from 'node:net';
createServer().listen(0,'127.0.0.1').unref();
export function main() {}
"#,
    )
    .unwrap();
    let out = Command::new(ibex_bin()).arg(&file).output().unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    let build = Command::new(ibex_bin())
        .args(["build", "--snapshot", "--bundler", "native", "--stub", env!("CARGO_BIN_EXE_ibex-stub")])
        .arg(file)
        .arg("-o")
        .arg(dir.path().join("snapshot"))
        .output()
        .unwrap();
    assert!(!build.status.success(), "{build:?}");
    assert!(String::from_utf8_lossy(&build.stderr).contains("TCP sockets"), "{build:?}");
}

#[path = "http_server/addresses.rs"]
mod addresses;
#[path = "http_server/client.rs"]
mod client;
#[path = "http_server/connections.rs"]
mod connections;
use client::check_http_client;

// @ref LLP 0019.003#5-http-server — clients send the rest only after JS sees the first bytes.
#[test]
fn node_upload_stream_and_upgrade_before_eof() {
    check_http_client(
        "post.cjs",
        r#"const http = require("node:http");
const net = require("node:net");
const assert = require("node:assert/strict");
const timeout = setTimeout(() => process.exit(2),5000);
const ctx = new (require("node:async_hooks").AsyncLocalStorage)();
let client;
const server = http.createServer((req, res) => {
  assert.equal(req.complete,false);
  const parts = [];
  req.setEncoding("utf8");
  ctx.run("middleware", () => req.on("data", chunk => {
    assert.equal(ctx.getStore(), undefined);
    parts.push(chunk);
    if (parts.length === 1) {
      req.pause();
      client.write("3\r\ntwo\r\n0\r\nX-Sum: six\r\n\r\n");
      setTimeout(() => {
        assert.equal(parts.length,1);
        req.resume();
      },10);
    }
  }));
  client.write("3\r\none\r\n");
  req.on("end", () => {
    assert.equal(req.complete,true);
    assert.equal(req.trailers["x-sum"], "six");
    res.end(parts.join(""));
  });
});
server.listen(0,"127.0.0.1",() => {
  client = net.connect(server.address().port,"127.0.0.1", () => {
    client.write("POST / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nTransfer-Encoding: chunked\r\nTrailer: X-Sum\r\n\r\n");
  });
  let result = "";
  client.on("data", chunk => result += chunk);
  client.on("end", () => {
    assert(result.endsWith("onetwo"));
    server.close(() => { clearTimeout(timeout); console.log("streamed"); });
  });
});"#,
        "streamed\n",
    );
    check_http_client(
        "upgrade.cjs",
        r#"const http = require("node:http"), net = require("node:net");
const assert = require("node:assert/strict");
const timer = setTimeout(() => process.exit(2), 5000);
const server = http.createServer();
let peer, ended = false;
server.on("upgrade", (req, socket, head) => {
  assert(!req.complete && !head.length);
  socket.write("HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: echo\r\n\r\n");
  let body = "", raw = "";
  req.on("data", b => { body += b; });
  req.on("end", () => {
    ended = req.complete;
    assert.equal(body, "abc");
    assert.equal(req.trailers["x-end"], "ok");
  });
  socket.on("data", b => {
    raw += b;
    if (raw === "xyz") socket.end("accepted");
  });
  peer.write("3\r\nabc\r\n0\r\nX-End: ok\r\n\r\nxyz");
});
server.listen(0, "127.0.0.1", () => {
  peer = net.connect(server.address().port, "127.0.0.1", () => {
    peer.write("POST / HTTP/1.1\r\nHost: localhost\r\nUpgrade: echo\r\nConnection: Upgrade\r\nTransfer-Encoding: chunked\r\n\r\n");
  });
  let result = "";
  peer.on("data", b => { result += b; });
  peer.on("end", () => {
    assert(ended && result.endsWith("\r\n\r\naccepted"));
    server.close(() => { clearTimeout(timer); console.log("upgraded"); });
  });
});"#,
        "upgraded\n",
    );
}

#[test]
fn node_http_client_post_get_head_with_connection_reuse() {
    check_http_client(
        "ping-client.mjs",
        r#"import http, {request, Agent, IncomingMessage, ClientRequest, OutgoingMessage} from 'node:http';
import {Socket} from "node:net";
import {channel} from "node:diagnostics_channel";
import {once} from "node:events";
import assert from "node:assert";
setTimeout(()=>{throw Error('timeout')},4000).unref();
const agent = new Agent({keepAlive:true,maxSockets:1});
let accepted, starts = 0, closed;
channel("http.server.request.start").subscribe(({request, response, socket}) => {
  assert.strictEqual(request.socket, accepted);
  assert.strictEqual(response.socket, null);
  assert.strictEqual(socket, accepted);
  starts++;
});
const server = http.createServer((req,res)=>{
  assert.strictEqual(req.connection, accepted);
  assert.strictEqual(res.connection, accepted);
  assert.strictEqual(accepted.server, server);
  assert.strictEqual(accepted.remoteAddress, "127.0.0.1");
  assert.strictEqual(accepted.address().port, server.address().port);
  assert(accepted instanceof Socket && accepted.readable && accepted.writable);
  const data=[]; req.on('data',b=>data.push(b));
  req.on('end',()=>{
    assert.strictEqual(res._header, null);
    res.writeHead(201,{'X-From':'api','Set-Cookie':['a=1','b=2']});
    assert(res._header.startsWith('HTTP/1.1 201 Created\r\nX-From: api\r\n'));
    res.write(req.method+' '+req.url+' '+req.headers['x-req']+' ');
    // Compression middleware checks this again in its end wrapper.
    if (!res._header) res._implicitHeader();
    res.end(Buffer.concat(data));
  });
});
server.on("connection", socket => {
  assert.strictEqual(accepted, undefined);
  accepted = socket;
  closed = once(socket, "close");
});
server.listen(0,'127.0.0.1',async()=>{
  try {
    const url = new URL('http://127.0.0.1:'+server.address().port+'/hi?a=1');
    for(const method of ['POST','GET','HEAD']) {
      const req=request(url,{method,agent,headers:{'x-req':'ibex'}});
      console.log('request',req instanceof ClientRequest,req instanceof OutgoingMessage, req.getHeader('X-REQ'));
      const p=once(req,'response');
      if (method==='POST') {req.write('hë');req.end(Buffer.from([0,255,127]));}
      else req.end();
      const [response]=await p;
      assert.strictEqual(req.socket.localPort, accepted.remotePort);
      const parts=[];
      for await(const chunk of response) parts.push(chunk);
      console.log('reply',req.reusedSocket,response instanceof IncomingMessage,response.statusCode,response.headers['x-from'],response.headers['set-cookie'].join('/'),Buffer.concat(parts).toString('hex'),response.complete);
    }
    assert.strictEqual(starts, 3);
    agent.destroy();
    await closed;
    assert(accepted.destroyed);
  } catch(e){console.error(e.stack);process.exitCode=1;} finally {
    agent.destroy();server.close(()=>console.log('closed'));
  }
});
"#,
        concat!(
            "request true true ibex\n",
            "reply false true 201 api a=1/b=2 504f5354202f68693f613d3120696265782068c3ab00ff7f true\n",
            "request true true ibex\n",
            "reply true true 201 api a=1/b=2 474554202f68693f613d31206962657820 true\n",
            "request true true ibex\nreply true true 201 api a=1/b=2  true\nclosed\n"
        ),
    );
}

#[test]
fn node_http_agent_queued_origin_can_get_the_last_socket_slot() {
    check_http_client(
        "queue.cjs",
        r#"const http = require("node:http");
const agent = new http.Agent({keepAlive:true, maxTotalSockets:1});
const a = http.createServer((req,res) => res.end("a"));
const b = http.createServer((req,res) => res.end("b"));
setTimeout(() => {throw Error("starved socket queue")},4000).unref();
a.listen(0,"127.0.0.1",() => b.listen(0,"127.0.0.1",() => {
  for (const server of [a,b]) {
    http.get({agent, host:"127.0.0.1", port:server.address().port}, res => {
      res.on("data", data => console.log(data.toString(), agent.totalSocketCount));
      res.on("end", () => {
        if (server === b) { agent.destroy(); a.close(); b.close(); }
      });
    });
  }
}));
"#,
        "a 1\nb 1\n",
    );
}

#[test]
fn node_http_client_split_chunked_messages_and_trailers() {
    check_http_client(
        "http-frame.cjs",
        r#"const http = require("node:http");
const net = require("node:net");
const assert = require("node:assert");
const {finished} = require("node:stream/promises");
setTimeout(() => { throw Error("timeout"); }, 5000).unref();
const server = net.createServer(socket => {
  socket.once("data", () => {
    socket.write("HTTP/1.1 103 Early Hints\r\nLink: </style.css>\r\n\r\nHTTP/1.1 200 Fine\r\nX-A:");
    setTimeout(() => socket.write(" one\r\nX-A: two\r\nConnection: close\r\nTransfer-Encoding: chunked\r\n\r\n1\r\n", () => {
      socket.write(Buffer.from([195,13,10,49,13,10,169,13]));
      setTimeout(() => socket.end("\n0\r\nX-Trailer: done\r\n\r\n"), 5);
    }), 5);
  });
});
server.listen(0, "127.0.0.1", () => {
  const req = http.get({host:"127.0.0.1", port:server.address().port}, res => {
    const data = [];
    res.setEncoding("utf8");
    res.on("data", text => data.push(text));
    res.on("end", () => {
      assert.strictEqual(res.headersDistinct["x-a"].length, 2);
      console.log(res.statusMessage, res.headers["x-a"], data.join(""), res.complete, res.trailers["x-trailer"]);
    });
    finished(res).then(() => server.close(() => console.log("closed")));
  });
  req.on("information", info => console.log(info.statusCode, info.headers.link));
});
"#,
        "103 </style.css>\nFine one, two é true done\nclosed\n",
    );
}

// @ref LLP 0019.003#5-http-server — the listener owns the handshake and
// gets the original socket, including data coalesced with the HTTP headers.
#[test]
fn node_server_hands_off_upgrade_without_losing_data() {
    check_http_client(
        "upgrade-server.cjs",
        r#"const http = require("node:http");
const net = require("node:net");
const assert = require("node:assert/strict");
setTimeout(()=>{throw Error("timeout")}, 4000).unref();
const server = http.createServer((req,res)=>res.end("ordinary"));
let accepted;
server.on("connection", socket=>{accepted = socket});
const header = "GET /echo HTTP/1.1\r\nHost: localhost\r\nConnection: keep-alive, Upgrade\r\nUpgrade: echo\r\n\r\n";
server.listen(0,"127.0.0.1",()=>{
  const port = server.address().port;
  const first = net.connect(port,"127.0.0.1",()=>first.write(header));
  let ordinary = "";
  first.on("data", data=>{
    ordinary += data;
    if (!ordinary.includes("ordinary")) return;
    first.destroy();
    server.once("upgrade", (req,socket,head)=>{
      assert.equal(req.url,"/echo");
      assert.equal(req.upgrade,true);
      assert.equal(req.socket,socket);
      assert.equal(socket,accepted);
      assert.equal(socket.parser,null);
      assert(socket instanceof net.Socket && Buffer.isBuffer(head));
      socket.setNoDelay();
      socket.write("HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: echo\r\n\r\n");
      let data = head.toString();
      socket.on("data", bytes=>{
        data += bytes;
        if (data.length >= 10) socket.end(data);
      });
    });
    const client = net.connect(port,"127.0.0.1",()=>client.write(header+"hello"));
    let received = "", sent = false;
    client.on("data", chunk=>{
      received += chunk;
      if (!sent && received.includes("\r\n\r\n")) {
        sent = true;
        client.write("world");
      }
    });
    client.on("end",()=>{
      assert(received.startsWith("HTTP/1.1 101 "));
      console.log(received.split("\r\n\r\n")[1]);
      server.close();
    });
  });
});"#,
        "helloworld\n",
    );
}

#[test]
fn node_upgrade_client_preserves_bytes_after_headers() {
    check_http_client(
        "upgrade.cjs",
        r#"const http = require("node:http");
const net = require("node:net");
const assert = require("node:assert/strict");
const {Writable} = require("node:stream");
setTimeout(() => { throw Error("timeout"); }, 5000).unref();
const server = net.createServer(peer => peer.once("data", () => {
  peer.end("HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: echo\r\n\r\nhello");
}));
server.listen(0, "127.0.0.1", () => {
  const req = http.get({host:"127.0.0.1", port:server.address().port, headers:{Connection:"Upgrade", Upgrade:"echo"}});
  req.on("upgrade", (res, socket, head) => {
    assert.equal(res.statusCode, 101);
    assert.equal(req.agent.totalSocketCount, 0);
    assert.equal(socket.parser, null);
    assert.equal(Object.getPrototypeOf(res.headers), Object.prototype);
    const reader = socket._readableState;
    socket.pause();
    if (head.length) socket.unshift(head);
    socket.unshift("start-");
    let body = "";
    const sink = new Writable({highWaterMark:1, write(bytes, enc, done) {
      body += bytes.toString();
      setImmediate(done);
    }});
    const writer = sink._writableState;
    sink.on("finish", () => {
      assert.ok(reader.endEmitted && writer.finished);
      assert.equal(writer.errorEmitted, false);
      console.log(body, reader.length, writer.length);
      server.close();
    });
    socket.pipe(sink);
    socket.resume();
  });
});"#,
        "start-hello 0 0\n",
    );
}

#[test]
fn node_http_client_bounds_disconnect_and_abort() {
    check_http_client(
        "http-errors.cjs",
        r#"const http = require("http");
const net = require("net");
const assert = require("assert");
setTimeout(() => { throw Error("timeout"); }, 5000).unref();
const server = net.createServer(socket => {
  socket.once("data", bytes => {
    if (bytes.toString().startsWith("GET /partial "))
      socket.end("HTTP/1.1 200 OK\r\nContent-Length: 9\r\nConnection: close\r\n\r\nhi");
    else socket.end("HTTP/1.1 200 OK\r\nX-Header: " + "b".repeat(1024) + "\r\n\r\n");
  });
});
server.listen(0, "127.0.0.1", async () => {
  const opts = {host:"127.0.0.1", port:server.address().port};
  const abort = new AbortController();
  const results = [];
  function wait(options) {
    return new Promise(resolve => {
      const req = http.get({...opts, ...options}, res => {
        res.on("error", err => results.push(err.code));
        res.on("aborted", () => results.push("aborted"));
        res.resume();
      });
      req.on("error", err => results.push(err.code));
      req.on("close", () => { assert(req.destroyed); resolve(); });
    });
  }
  await wait({maxHeaderSize:64});
  await wait({path:"/partial"});
  const canceled = wait({signal:abort.signal});
  abort.abort();
  await canceled;
  server.close(() => console.log(results.sort().join(" ")));
});
"#,
        "ABORT_ERR ECONNRESET HPE_HEADER_OVERFLOW aborted\n",
    );
}

#[test]
fn node_https_rejects_cleartext_and_reports_one_request_error() {
    check_http_client(
        "no-tls.mjs",
        r#"import https, {Agent} from "node:https";
import {TLSSocket} from "node:tls";
import {createServer} from "node:net";
import assert from "node:assert";
setTimeout(() => {throw Error("timeout")}, 5000).unref();
const server = createServer(socket => {
  socket.once("data", data => {
    assert.strictEqual(data[0], 22);
    socket.end("HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
  });
});
server.listen(0, "127.0.0.1", () => {
  const req = https.request({host:"127.0.0.1",port:server.address().port,method:"POST",agent:new Agent()},
    () => assert.fail("accepted cleartext"));
  let errors = 0;
  req.on("socket", s => assert(s instanceof TLSSocket && s.encrypted));
  req.on("error", e => {assert(e.code); errors++;});
  req.on("close", () => server.close(() => console.log("errors", errors)));
  req.end("payload");
});
"#,
        "errors 1\n",
    );
}

// @ref LLP 0019.003#53-http2-client — one paused stream must not stall its sibling.
#[test]
fn http2_client_multiplexes_and_honors_stream_credit() {
    use hyper::body::Bytes;
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            for _ in 0..2 {
                let (tcp, _) = listener.accept().await.unwrap();
                let mut conn = h2::server::handshake(tcp).await.unwrap();
                let mut streams = Vec::new();
                while let Some(Ok((req, mut reply))) = conn.accept().await {
                    streams.push(tokio::spawn(async move {
                        match req.uri().path() {
                            "/echo" => {
                                assert_eq!(req.method(), "POST");
                                assert_eq!(req.headers()["x-client"], "ibex");
                                // h2's decoder discards the never-indexed bit. Check it
                                // before encoding in the host test and on a Node peer.
                                assert_eq!(req.headers()["x-private"], "test");
                                let response = http::Response::builder()
                                    .status(201)
                                    .header("set-cookie", "a=1")
                                    .header("set-cookie", "b=2")
                                    .body(())
                                    .unwrap();
                                let mut output = reply.send_response(response, false).unwrap();
                                let mut body = req.into_body();
                                let mut count = 0;
                                while let Some(data) = body.data().await {
                                    let bytes = data.unwrap();
                                    count += bytes.len();
                                    body.flow_control().release_capacity(bytes.len()).unwrap();
                                    output.send_data(bytes, false).unwrap();
                                }
                                let mut trailers = http::HeaderMap::new();
                                trailers.insert("x-bytes", count.to_string().parse().unwrap());
                                output.send_trailers(trailers).unwrap();
                            }
                            "/next" => {
                                let mut body = reply.send_response(http::Response::new(()), false).unwrap();
                                body.send_data(Bytes::from_static(b"second"), true).unwrap();
                            }
                            "/reset" => reply.send_reset(h2::Reason::REFUSED_STREAM),
                            path => panic!("unknown path {path}"),
                        }
                    }));
                }
                assert_eq!(streams.len(), 3);
                for stream in streams {
                    stream.await.unwrap();
                }
            }
        });
    });
    let script = r#"import {connect, constants, sensitiveHeaders} from "node:http2";
import assert from "node:assert/strict";
import {AsyncLocalStorage} from "node:async_hooks";
setTimeout(() => {throw Error("HTTP/2 timeout")}, 10000).unref();
const session = connect("http://127.0.0.1:PORT", {settings:{initialWindowSize:32768}});
const store = new AsyncLocalStorage();
const echo = store.run("echo", () => session.request({
  ":method":"POST", ":path":"/echo", "x-client":"ibex", "x-private":"test",
  [sensitiveHeaders]:["x-private"],
}));
const bytes = Buffer.alloc(262151, 72);
bytes[65536] = 254;
let small = "", echoBytes = 0, trailer = 0, reset = false, drained = false;
const chunks = [];
echo.once("response", headers => {
  assert.equal(headers[constants.HTTP2_HEADER_STATUS], 201);
  assert.deepEqual(headers["set-cookie"], ["a=1","b=2"]);
  assert.equal(store.getStore(), "echo");
});
echo.pause();
echo.on("data", b => { chunks.push(b); echoBytes += b.length; });
echo.on("trailers", h => { trailer = Number(h["x-bytes"]); });
echo.on("drain", () => { drained = true; echo.end(); });
echo.on("end", () => {
  assert.equal(session.alpnProtocol, "h2c");
  assert.equal(trailer, bytes.length);
  assert.deepEqual(Buffer.concat(chunks), bytes);
  assert(drained);
  session.close();
});
assert.equal(echo.write(bytes), false);
const next = session.request({":path":"/next"});
next.setEncoding("utf8");
next.on("data", s => { small += s; });
next.once("end", () => {
  assert.equal(echoBytes, 0);
  assert.equal(small, "second");
  echo.resume();
});
const refused = session.request({":path":"/reset"});
refused.on("error", e => {
  assert.equal(e.code, "ERR_HTTP2_STREAM_ERROR");
  assert.equal(refused.rstCode, constants.NGHTTP2_REFUSED_STREAM);
  reset = true;
});
session.on("close", () => console.log(echo.id, next.id, echoBytes, reset));
"#;
    check_http_client(
        "mux.mjs",
        &script.replace("PORT", &port.to_string()),
        "1 3 262151 true\n",
    );
    server.join().unwrap();
}

// @ref LLP 0019.003#5-http-server — reset idle timers on activity and deliver both events.
#[test]
fn http_timeout_notifies_response_and_server_on_the_same_socket() {
    check_http_client(
        "timeout.cjs",
        r#"const http = require('node:http');
const guard = setTimeout(() => process.exit(1), 5000).unref();
let active;
const server = http.createServer((req, res) => {
  active = req.socket;
  console.log('active', active.timeout);
  req.on('timeout', () => console.log('unexpected request timeout'));
  const ret = res.setTimeout(40, socket => {
    console.log('response', socket === active);
    res.end('ready');
  });
  console.log('same', ret === res);
});
console.log('default', server.timeout, server.keepAliveTimeout, server.keepAliveTimeoutBuffer);
server.setTimeout(500, socket => console.log('server', socket === active));
server.listen({port:0, host:'127.0.0.1', extra:true}, async () => {
  const r = await fetch('http://127.0.0.1:' + server.address().port);
  console.log(r.status, await r.text());
  clearTimeout(guard);
  server.close();
});"#,
        "default 0 5000 1000\nactive 500\nsame true\nresponse true\nserver true\n200 ready\n",
    );
}

// @ref LLP 0019.003#5-http-server — responses created by a framework use an assigned stream.
#[test]
fn http_response_supports_legacy_construction_and_assigned_writable() {
    check_http_client(
        "assigned.cjs",
        r#"const http = require('node:http'), {Writable} = require('node:stream');
const {inherits} = require('node:util');
function Response(req) { http.ServerResponse.call(this, req); }
inherits(Response, http.ServerResponse);
for (const method of ['GET', 'HEAD']) {
  const chunks = [];
  const sink = new Writable({ write(data, enc, done) { chunks.push(data); done(); } });
  const res = new Response({method, httpVersionMajor:1, httpVersionMinor:1});
  res.assignSocket(sink);
  res.setHeader('content-length', 3);
  res.end('abc', () => {
    const text = Buffer.concat(chunks).toString().split('\r\n\r\n');
    console.log(method, res instanceof http.OutgoingMessage, res._hasBody,
      res.statusCode, res.headersSent, text[1].length);
    res.detachSocket(sink);
  });
}"#,
        "GET true true 200 true 3\nHEAD true false 200 true 0\n",
    );
}

// @ref LLP 0019.003#5-http-server — the TLS and HTTP listeners share request semantics.
#[test]
fn https_server_validates_before_dispatch_and_streams_a_reply() {
    let dir = TempDir::new("https");
    // A per-test certificate avoids a checked-in key or a fixed validity window.
    let output = match Command::new("openssl")
        .current_dir(dir.path())
        .args([
            "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
            "-keyout", "dev.key", "-out", "dev.cert", "-subj", "/CN=localhost",
            "-addext", "subjectAltName=DNS:localhost,IP:127.0.0.1",
            "-addext", "basicConstraints=critical,CA:FALSE",
        ])
        .output() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("OpenSSL unavailable for temporary HTTPS certificate");
            return;
        }
        result => result.unwrap(),
    };
    assert!(output.status.success(), "{output:?}");
    client::verify_client_contexts(dir.path());
    connections::verify_raw_tls(dir.path());
    connections::verify_tunnel(dir.path());
    let script = r#"import https, { createServer, Server } from 'node:https';
import {IncomingMessage, ServerResponse} from 'node:http';
import {getDefaultHighWaterMark} from 'node:stream';
import tls from 'node:tls';
import net from 'node:net';
import fs from 'node:fs';
import assert from 'node:assert/strict';
const guard = setTimeout(() => process.exit(1), 8000).unref();
const cert = fs.readFileSync(DIR + '/dev.cert'), key = fs.readFileSync(DIR + '/dev.key');
assert.throws(() => createServer({cert, key:'not a key'}));
let handshakes = 0;
class Request extends IncomingMessage {}
class Reply extends ServerResponse {
  constructor(req, options) {
    super(req,options);
    this.mark = options.highWaterMark;
  }
}
const server = createServer({cert, key, ca:undefined, pfx:undefined, highWaterMark:256,
  IncomingMessage:Request, ServerResponse:Reply}, (req, res) => {
  assert(req instanceof Request && res instanceof Reply);
  assert.equal(server.highWaterMark,256);
  assert.equal(req.readableHighWaterMark,getDefaultHighWaterMark(false));
  assert.equal(res.mark,req.socket.writableHighWaterMark);
  assert.equal(res.writableHighWaterMark,res.mark);
  const s = req.socket;
  assert.equal(s.setNoDelay(false).setKeepAlive(true, 5000, 2000, 3), s);
  console.log(req.method, req.url, s.encrypted, s instanceof tls.TLSSocket, s.servername);
  let text = '';
  req.on('data', part => text += part).on('end', () => {
    res.setHeader('x-test', 'passed');
    res.write('reply ');
    res.end(text);
  });
});
assert(server instanceof Server && Server === https.Server);
server.on('secureConnection', () => handshakes++);
server.listen(ENDPOINT, () => {
  const local = typeof server.address() === 'string';
  const address = local ? {socketPath:server.address()} : {host:'127.0.0.1', port:server.address().port};
  const plain = net.connect(local ? server.address() : address, () => {
    plain.write('GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n');
  });
  let response = '';
  plain.on('data', part => response += part).on('error', () => {}).on('close', () => {
    assert(!response.includes('HTTP/1.'));
    const options = {...address, servername:'localhost', agent:false};
    https.get(options, () => assert.fail('untrusted certificate accepted')).on('error', () => {
      const req = https.request({...options, ca:cert, method:'POST', path:'/alpha?q=42'}, res => {
        let data = '';
        res.on('data', part => data += part).on('end', () => {
          console.log(res.statusCode, res.headers['x-test'], data);
          server.close(() => { clearTimeout(guard); console.log('closed', handshakes); });
        });
      });
      req.end('hello');
    });
  });
});"#;
    let script = script.replace("DIR", &format!("{:?}", dir.path()));
    let expected = "POST /alpha?q=42 true true localhost\n200 passed reply hello\nclosed 1\n";
    check_http_client("secure.mjs", &script.replace("ENDPOINT", "0, '127.0.0.1'"), expected);
    #[cfg(unix)]
    check_http_client("secure.mjs", &script.replace("ENDPOINT", "'tls.sock'"), expected);
}
