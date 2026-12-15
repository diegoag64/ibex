//! End-to-end integration tests for `ibex-standalone` (`LLP 0019`):
//! - Unified single-threaded `EventLoop` (real timers, `clearTimeout`, `.unref()`, async `spawn`)
//! - Tier 1 `fs` (faithful `err.code`, `mkdtempSync`, `readdirSync` `withFileTypes`/`recursive`, streams)
//! - `node:readline`, `node:querystring`, `node:assert.deepStrictEqual`, `node:zlib`, `node:crypto`
//! - `#[cfg(feature = "net")]` live local HTTP `fetch()` streaming + `AbortSignal`

use ibex_compile::{CompileOptions, compile_source};
use ibex_standalone::cli_host::{install_cli_host, set_embedded_vfs};
use ibex_standalone::trailer::{FLAG_WEB_FETCH, append_payload_with_vfs, read_embedded_payload};
use ibex_standalone::vfs::EmbeddedVfs;
use ibex_vm::{Vm, VmConfig};
use std::fs;

fn run_cli_js(src: &str, argv: Vec<String>) -> (String, i32) {
    let ibc = compile_source(
        src,
        &CompileOptions {
            filename: "test.mjs".to_string(),
            ..CompileOptions::default()
        },
    )
    .expect("compile_source failed");

    run_cli_bytecode(ibc, argv)
}

fn run_cli_bytecode(ibc: Vec<u8>, argv: Vec<String>) -> (String, i32) {
    let cfg = VmConfig {
        lockdown: false,
        ..VmConfig::default()
    };
    let mut vm = Vm::new(cfg).expect("Vm::new failed");
    let handle = install_cli_host(&mut vm, argv, true, true).expect("install_cli_host failed");

    let _ = vm.run_module(ibc).expect("run_module failed");
    handle.run_until_idle(&mut vm).expect("run_until_idle failed");
    // @ref LLP 0019.003#47-node-and-web-streams — completed I/O releases its cancellation observer.
    assert!(vm.abort_hooks.is_empty(), "idle VM retained an abort hook or live resource");
    let val = vm.get_global("__test_out");
    let out = vm.format_value(val);
    let code = handle.exit_code(&mut vm);
    (out, code)
}

// @ref LLP 0019.003#41-file-io — releasing one subscription must leave its
// siblings live. Stop all timers even if the OS drops a notification.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn filesystem_watch_subscriptions_polling_and_abort() {
    let tmp = std::env::temp_dir().join(format!("ibex-watches-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("nested")).unwrap();
    let js = r#"
const fs = globalThis.__ibex_node_modules["node:fs"];
const dir = process.argv[2], file = dir + "/nested/test.js";
const checks = new Set();
const stopped = fs.watch(dir, () => { throw Error("closed listener called"); });
const live = fs.watch(dir, {recursive:true,encoding:"buffer",ignore:"*.log"});
stopped.close();
stopped.close();
live.on("change", (type, name) => {
  if (!Buffer.isBuffer(name) || name.toString().endsWith(".log")) throw Error("watch filter");
  if (name.toString() !== "nested/test.js") return;
  live.close();
  record("native");
});
const control = new AbortController();
fs.promises.watch(dir,{signal:control.signal}).next().catch(e => record(e.code));
control.abort();
const polled = fs.watchFile(file,{bigint:true,interval:20},(now,prev) => {
  if (!now.isFile()) {
    if (now.size !== 0n) throw Error("absent file");
    fs.writeFileSync(dir+"/nested/ignore.log","skip");
    fs.writeFileSync(file,"42");
    return;
  }
  fs.unwatchFile(file);
  if (now.size !== 2n || prev.ino !== 0n || now.mtimeNs !== fs.statSync(file,{bigint:true}).mtimeNs)
    throw Error("stat metadata");
  record("poll");
});
function record(name) {
  checks.add(name);
  if (checks.size === 3) {
    clearTimeout(deadline);
    globalThis.__test_out = Array.from(checks).sort().join(",");
  }
}
const deadline = setTimeout(() => { live.close(); polled.stop(); },5000);
"#;
    let args = vec!["ibex".into(), "watch.js".into(), tmp.to_string_lossy().into_owned()];
    let (out, code) = run_cli_js(js, args);
    fs::remove_dir_all(&tmp).unwrap();
    assert_eq!(code, 0);
    assert_eq!(out, "ABORT_ERR,native,poll");
}

#[test]
fn cli_host_fs_errno_streams_timers_spawn_readline_zlib_crypto() {
    let tmp = std::env::temp_dir().join(format!("ibex-standalone-it-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    let sample = tmp.join("hello.txt");

    let src = format!(
        r#"
const fs = globalThis.__ibex_node_modules["node:fs"];
const path = globalThis.__ibex_node_modules["node:path"];
const util = globalThis.__ibex_node_modules["node:util"];
const assert = globalThis.__ibex_node_modules["node:assert"];
const qs = globalThis.__ibex_node_modules["node:querystring"];
const zlib = globalThis.__ibex_node_modules["node:zlib"];
const crypto = globalThis.__ibex_node_modules["node:crypto"];
const cp = globalThis.__ibex_node_modules["node:child_process"];
const readline = globalThis.__ibex_node_modules["node:readline"];
const {{ Readable }} = globalThis.__ibex_node_modules["node:stream"];

// 1. Lockdown holds while process remains mutable
let lockedOk = false;
try {{ Object.prototype.polluted = 1; }} catch {{ lockedOk = true; }}
process.title = "ibex-it";
process.exitCode = 7;

// 2. Faithful Node err.code === 'ENOENT'
let enoentCode = "";
try {{ fs.readFileSync({missing_path:?}); }} catch (e) {{ enoentCode = e.code; }}

// 3. Buffer.indexOf + mkdtemp + readdir withFileTypes + streams
const dir = fs.mkdtempSync({tmp_prefix:?});
const file = path.join(dir, "hello.txt");
fs.writeFileSync(file, Buffer.from("line1\nline2\n", "utf8"));
const entries = fs.readdirSync(dir, {{ withFileTypes: true }});
const bufIdx = Buffer.from("abc\ndef").indexOf("\n");

// 4. node:zlib gzip/gunzip + deflate/inflate
const gz = zlib.gzipSync("hello zlib compression!");
const ungz = zlib.gunzipSync(gz).toString("utf8");
const def = zlib.deflateSync("deflate-test");
const inf = zlib.inflateSync(def).toString("utf8");

// 5. node:crypto SHA-256, HMAC, PBKDF2, HKDF, randomUUID, timingSafeEqual
const sha = crypto.createHash("sha256").update("abc").digest("hex");
const hmac = crypto.createHmac("sha256", "key").update("msg").digest("hex");
const uuid = crypto.randomUUID();
const eq = crypto.timingSafeEqual(Buffer.from("same"), Buffer.from("same"));
const pbk = crypto.pbkdf2Sync("pass", "salt", 10, 16, "sha256").length;
const hkd = new Uint8Array(crypto.hkdfSync("sha256", "ikm", "salt", "info", 16)).length;

// 6. querystring + real deepStrictEqual + parseArgs
const q = qs.parse("a=1&b=2&b=3");
assert.deepStrictEqual({{ x: [1, 2], m: new Map([["k", 3]]) }}, {{ x: [1, 2], m: new Map([["k", 3]]) }});
const parsed = util.parseArgs({{
  options: {{ port: {{ type: "string", short: "p" }} }},
  allowPositionals: true,
}});

// 7. Real EventLoop timers: cancelled timer never fires, unref'd long timer doesn't block exit
const events = [];
const cancelled = setTimeout(() => events.push("BAD"), 1);
clearTimeout(cancelled);
const unrefed = setTimeout(() => events.push("NEVER"), 60000);
unrefed.unref();

// 8. Real async child_process.spawn + readline over Readable stream
const rlLines = [];
const rl = readline.createInterface({{ input: Readable.from(["first\nsecond\nthird"]) }});
rl.on("line", (l) => rlLines.push(l));

const child = cp.spawn("cat", []);
let childOut = "";
child.stdout.setEncoding("utf8");
child.stdout.on("data", (d) => {{ childOut += d; }});
// @ref LLP 0019.003#44-child-processes — close follows pipe delivery.
// A timer can fire before the OS schedules cat on a busy machine.
const childClosed = new Promise(resolve => child.once("close", resolve));
const linesRead = new Promise(resolve => rl.once("close", resolve));
child.stdin.end("piped-async-ok");

const fired = new Promise(resolve => setTimeout(() => {{
  events.push("TIMER_OK");
  resolve();
}}, 1));
Promise.all([childClosed, linesRead, fired]).then(([code]) => {{
  assert.strictEqual(code, 0);
  globalThis.__test_out = JSON.stringify({{
    lockedOk, enoentCode,
    direntOk: entries.length === 1 && entries[0].name === "hello.txt" && entries[0].isFile(),
    bufIdx, ungz, inf,
    sha, hmacLen: hmac.length, uuidLen: uuid.length,
    eq, pbk, hkd,
    qB: q.b,
    port: parsed.values.port,
    events, rlLines, childOut,
  }});
  fs.rmSync(dir, {{ recursive: true, force: true }});
}});
"#,
        missing_path = sample.to_string_lossy(),
        tmp_prefix = tmp.join("sub-").to_string_lossy(),
    );

    let argv = vec![
        "ibex".to_string(),
        "test.mjs".to_string(),
        "-p".to_string(),
        "8080".to_string(),
        "input.md".to_string(),
    ];
    let (out, exit_code) = run_cli_js(&src, argv);
    assert_eq!(exit_code, 7);
    assert_eq!(
        out,
        r#"{"lockedOk":true,"enoentCode":"ENOENT","direntOk":true,"bufIdx":3,"ungz":"hello zlib compression!","inf":"deflate-test","sha":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad","hmacLen":64,"uuidLen":36,"eq":true,"pbk":16,"hkd":16,"qB":["2","3"],"port":"8080","events":["TIMER_OK"],"rlLines":["first","second","third"],"childOut":"piped-async-ok"}"#
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn trailer_append_and_read_compiled_ibc() {
    let tmp = std::env::temp_dir().join(format!("ibex-standalone-pkg-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();

    let ibc = compile_source("1 + 2 + 3;", &CompileOptions::default()).unwrap();
    let fake_stub = tmp.join("stub");
    let out_bin = tmp.join("app");
    fs::write(&fake_stub, b"STUB_BYTES_PLACEHOLDER").unwrap();

    let mut vfs = EmbeddedVfs::new();
    vfs.insert_file("/$ibex/assets/hello.txt", b"embedded-vfs-ok".to_vec());
    vfs.insert_file("/$ibex/assets/sub/info.json", b"{\"v\":1}".to_vec());

    let stats =
        append_payload_with_vfs(&fake_stub, &out_bin, &ibc, Some(&vfs), true, FLAG_WEB_FETCH)
            .unwrap();
    assert!(stats.final_binary_bytes > stats.stub_bytes);

    let embedded = read_embedded_payload(&out_bin).unwrap().unwrap();
    assert_eq!(embedded.ibc_bytes, ibc);
    assert_eq!(embedded.flags & FLAG_WEB_FETCH, FLAG_WEB_FETCH);
    assert_eq!(
        embedded.vfs.read_file("/$ibex/assets/hello.txt"),
        Some(&b"embedded-vfs-ok"[..])
    );

    // Verify transparent node:fs reads over EmbeddedVfs + fd API + zlib streams + keypress
    set_embedded_vfs(embedded.vfs);
    let fd_file = tmp.join("fd_test.bin");
    let src = format!(
        r#"
const fs = globalThis.__ibex_node_modules["node:fs"];
const zlib = globalThis.__ibex_node_modules["node:zlib"];
const readline = globalThis.__ibex_node_modules["node:readline"];
const {{ EventEmitter }} = globalThis.__ibex_node_modules["node:events"];

const vfsText = fs.readFileSync("/$ibex/assets/hello.txt", "utf8");
const vfsExists = fs.existsSync("/$ibex/assets/sub/info.json");
const vfsStat = fs.statSync("/$ibex/assets/hello.txt");
const vfsDir = fs.readdirSync("/$ibex/assets");

// File-descriptor API round-trip
const p = {fd_path:?};
const wfd = fs.openSync(p, "w");
const written = fs.writeSync(wfd, Buffer.from("fd-hello-world"));
const fst = fs.fstatSync(wfd);
fs.closeSync(wfd);
const rfd = fs.openSync(p, "r");
const rbuf = Buffer.alloc(14);
const nread = fs.readSync(rfd, rbuf, 0, 14, 0);
fs.closeSync(rfd);

// readline.emitKeypressEvents
const ee = new EventEmitter();
const keys = [];
readline.emitKeypressEvents(ee);
ee.on("keypress", (_ch, k) => keys.push(k.name + (k.ctrl ? "+ctrl" : "")));
ee.emit("data", "\x1b[A\x03a");

// zlib streaming createGzip -> createGunzip
const gz = zlib.createGzip();
const gunz = zlib.createGunzip();
gz.pipe(gunz);
const zchunks = [];
gunz.on("data", (c) => zchunks.push(c));
gunz.on("end", () => {{
  globalThis.__test_out = JSON.stringify({{
    vfsText,
    vfsExists,
    vfsSize: vfsStat.size,
    vfsDir,
    written,
    fstatSize: fst.size,
    nread,
    fdRead: rbuf.toString("utf8"),
    keys,
    zstream: Buffer.concat(zchunks).toString("utf8"),
  }});
}});
gz.end("streamed-gzip-payload");
"#,
        fd_path = fd_file.to_string_lossy()
    );
    let (out, code) = run_cli_js(&src, vec!["ibex".to_string(), "vfs.mjs".to_string()]);
    set_embedded_vfs(EmbeddedVfs::new());
    assert_eq!(code, 0);
    assert_eq!(
        out,
        r#"{"vfsText":"embedded-vfs-ok","vfsExists":true,"vfsSize":15,"vfsDir":["hello.txt","sub"],"written":14,"fstatSize":14,"nread":14,"fdRead":"fd-hello-world","keys":["up","c+ctrl","a"],"zstream":"streamed-gzip-payload"}"#
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(feature = "net")]
#[test]
fn net_fetch_streaming_and_abort() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut req_buf = [0u8; 1024];
            let _ = stream.read(&mut req_buf);
            let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n9\r\n{\"ok\":42}\r\n0\r\n\r\n";
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });

    let src = format!(
        r#"
(async () => {{
  const res = await fetch("http://127.0.0.1:{port}/data");
  const json = await res.json();
  const ac = new AbortController();
  ac.abort();
  let aborted = false;
  try {{ await fetch("http://127.0.0.1:{port}/data", {{ signal: ac.signal }}); }}
  catch (e) {{ aborted = e && e.name === "AbortError"; }}
  globalThis.__test_out = JSON.stringify({{ status: res.status, ok: json.ok, aborted }});
}})();
"#
    );

    let (out, code) = run_cli_js(&src, vec!["ibex".to_string(), "net.mjs".to_string()]);
    let _ = srv.join();
    assert_eq!(code, 0);
    assert_eq!(out, r#"{"status":200,"ok":42,"aborted":true}"#);
}

#[test]
fn sigint_unref_and_readline_prompt_and_atomic_inode() {
    let js = r#"
const rlMod = globalThis.__ibex_node_modules["node:readline"];
const modMod = globalThis.__ibex_node_modules["node:module"];
const { EventEmitter } = globalThis.__ibex_node_modules["node:events"];

// 1. SIGINT listener must NOT pin the event loop once real work completes (Node.js parity)
process.on("SIGINT", () => {});

// 2. createRequire exposes main === module for Bun's import.meta.main lowering
const req = modMod.createRequire(globalThis.__ibex_main_url);
const isMain = req.main === req.module && typeof req.main === "object";

// 3. readline.Interface prompt/setPrompt/getPrompt/write
const fakeIn = new EventEmitter();
let written = "";
const fakeOut = { write(s) { written += String(s); } };
const rl = rlMod.createInterface({ input: fakeIn, output: fakeOut, prompt: "p> " });
rl.prompt();
rl.setPrompt("q> ");
const gotPrompt = rl.getPrompt();
const lines = [];
rl.on("line", (l) => lines.push(l));
rl.write("alpha\nbeta\n");
rl.close();

setTimeout(() => {
  globalThis.__test_out = JSON.stringify({ isMain, written, gotPrompt, lines });
}, 15);
"#;
    let (out, code) = run_cli_js(js, vec!["ibex".into(), "/tmp/test.js".into()]);
    assert_eq!(code, 0);
    assert_eq!(
        out,
        r#"{"isMain":true,"written":"p> ","gotPrompt":"q> ","lines":["alpha","beta"]}"#
    );

    // 4. Overwriting an existing packaged binary allocates a fresh inode (macOS arm64 AMFI safe)
    let dir = std::env::temp_dir().join(format!("ibex-inode-it-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let stub = dir.join("fake-stub");
    let app = dir.join("out-app");
    fs::write(&stub, b"FAKE-MACH-O-STUB-BYTES").unwrap();

    append_payload_with_vfs(&stub, &app, b"payload-v1", None, true, FLAG_WEB_FETCH)
        .expect("first package");
    #[cfg(unix)]
    let ino1 = {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(&app).expect("stat 1").ino()
    };

    append_payload_with_vfs(&stub, &app, b"payload-v2", None, true, FLAG_WEB_FETCH)
        .expect("second package");
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let ino2 = fs::metadata(&app).expect("stat 2").ino();
        assert_ne!(ino1, ino2, "atomic rename must allocate a fresh inode");
    }
    let decoded = read_embedded_payload(&app).expect("read").expect("some");
    assert_eq!(decoded.ibc_bytes, b"payload-v2");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn embedded_host_mode_routes_output_and_tui_invalidate_and_soft_exit() {
    use ibex_standalone::cli_host::{EmbeddedHostConfig, install_cli_host_embedded};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    let logs: Arc<Mutex<Vec<(bool, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let invalidations: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));
    let exit_code: Arc<Mutex<Option<i32>>> = Arc::new(Mutex::new(None));

    let logs_c = logs.clone();
    let inv_c = invalidations.clone();
    let exit_c = exit_code.clone();

    let cfg = EmbeddedHostConfig {
        allow_stdin: false,
        allow_raw_mode: false,
        install_signal_bridge: false,
        output_sink: Some(Arc::new(move |is_err, bytes| {
            logs_c
                .lock()
                .unwrap()
                .push((is_err, String::from_utf8_lossy(bytes).into_owned()));
        })),
        on_exit: Some(Arc::new(move |code| {
            *exit_c.lock().unwrap() = Some(code);
        })),
        on_invalidate: Some(Arc::new(move |src| {
            inv_c.lock().unwrap().push(src.map(|s| s.to_string()));
        })),
    };

    let js = r#"
const net = process.getBuiltinModule("net");
if (globalThis.Request && Reflect.defineProperty(globalThis, "Request", {value:null})) throw Error("mutable embedded Request");
if (Error.prepareStackTrace !== undefined) throw Error("standalone stack hook in embedded terminal");
if (net && (net.createServer || net.connect)) throw Error("raw TCP in embedded terminal");
if (process.getBuiltinModule("tls") || process.getBuiltinModule("https") ||
    process.getBuiltinModule("http")?.request) throw Error("HTTP client in embedded terminal");
console.log("hello-console");
process.stdout.write("hello-stdout\n");
process.stderr.write("hello-stderr\n");
process.stdin.setRawMode(true);
const rawOk = process.stdin.isRaw;
tui.invalidate("getStream");
tui.invalidate();
setTimeout(() => {
  tui.invalidate("afterTimer");
  process.exit(42);
}, 10);
globalThis.__rawOk = rawOk;
"#;
    let ibc = compile_source(js, &CompileOptions::default()).expect("compile");
    let mut vm = Vm::new(VmConfig {
        lockdown: false,
        ..VmConfig::default()
    })
    .expect("Vm::new");
    let handle = install_cli_host_embedded(&mut vm, vec!["tui".into()], true, true, true, cfg)
        .expect("install_cli_host_embedded");

    let _ = vm.run_module(ibc).expect("run_module");
    assert_eq!(vm.get_global("__rawOk").as_bool(), Some(false));

    // Pump until timer fires and triggers soft embedded exit (does NOT call std::process::exit!)
    let mut saw_exit = false;
    for _ in 0..20 {
        match handle.pump_once(&mut vm, Some(Duration::from_millis(20))) {
            Ok(_) => {}
            Err(_) => {
                if *exit_code.lock().unwrap() == Some(42) {
                    saw_exit = true;
                    break;
                }
            }
        }
        if *exit_code.lock().unwrap() == Some(42) {
            saw_exit = true;
            break;
        }
    }
    assert!(saw_exit, "expected soft embedded exit code 42");
    assert_eq!(
        *invalidations.lock().unwrap(),
        vec![
            Some("getStream".to_string()),
            None,
            Some("afterTimer".to_string())
        ]
    );
    let captured = logs.lock().unwrap();
    assert!(
        captured
            .iter()
            .any(|(err, s)| !err && s.contains("hello-console"))
    );
    assert!(
        captured
            .iter()
            .any(|(err, s)| !err && s.contains("hello-stdout"))
    );
    assert!(
        captured
            .iter()
            .any(|(err, s)| *err && s.contains("hello-stderr"))
    );
}

#[test]
fn native_zero_bun_bundler_and_elf_stub_format_detection() {
    use ibex_standalone::bundler::{BundlerMode, StubProfile, compile_entry, detect_stub_format};

    let dir = std::env::temp_dir().join(format!("ibex-native-it-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // 1. Native single-file bundler handles shebang, node:* named/default/ns imports, and import.meta
    let script = dir.join("cli.mjs");
    fs::write(
        &script,
        "#!/usr/bin/env bun\nimport { readFileSync as rfs } from 'node:fs';\nimport * as p from 'path';\nif (import.meta.main) globalThis.__test_out = p.join('a', typeof rfs);\n",
    )
    .unwrap();

    let entry = compile_entry(&script, true, BundlerMode::Native, false).expect("native compile");
    assert_eq!(entry.bundler_used, "native");
    assert_eq!(entry.used_node, ["node:fs", "node:path"]);
    let (out, code) = run_cli_bytecode(
        entry.ibc_bytes,
        vec!["ibex".into(), script.to_string_lossy().into_owned()],
    );
    assert_eq!(code, 0);
    assert_eq!(out, "a/function");

    // 2. Fail-closed on unsupported Node built-in even in native zero-bun mode
    let bad = dir.join("bad.mjs");
    fs::write(
        &bad,
        "import inspector from 'node:inspector';\nconsole.log(inspector);\n",
    )
    .unwrap();
    let err = compile_entry(&bad, true, BundlerMode::Native, false)
        .err()
        .expect("unsupported built-in");
    assert!(err.contains("node:inspector"), "unexpected err: {err}");

    // 3. Container format detection for cross-target stubs
    let elf = dir.join("stub-linux-x64");
    fs::write(&elf, b"\x7fELF\x02\x01\x01\x00").unwrap();
    assert_eq!(detect_stub_format(&elf), "ELF");
    let macho = dir.join("stub-macos-arm64");
    fs::write(&macho, b"\xcf\xfa\xed\xfe\x0c\x00\x00\x01").unwrap();
    assert_eq!(detect_stub_format(&macho), "Mach-O");

    // 4. Multi-file zero-bun native Oxc resolver (TS + subdir index + JSON + CJS + node:*)
    let sub = dir.join("util");
    fs::create_dir_all(&sub).unwrap();
    fs::write(
        dir.join("math.ts"),
        "export interface Pair { a: number; b: number; }\nexport function add(p: Pair): number { return p.a + p.b; }\n",
    )
    .unwrap();
    fs::write(
        sub.join("index.ts"),
        "import { createHash } from 'node:crypto';\nexport const tag = (s: string) => createHash('sha256').update(s).digest('hex').slice(0, 8);\n",
    )
    .unwrap();
    fs::write(dir.join("meta.json"), r#"{"name":"multi-native"}"#).unwrap();
    fs::write(
        dir.join("cjs.js"),
        "module.exports = { twice(n) { return n * 2; } };\n",
    )
    .unwrap();
    let multi = dir.join("entry.ts");
    fs::write(
        &multi,
        "import { basename } from 'node:path';\nimport { add } from './math';\nimport { tag } from './util';\nimport meta from './meta.json';\nimport cjs from './cjs.js';\nglobalThis.__test_out = JSON.stringify({ sum: add({ a: 20, b: cjs.twice(11) }), name: meta.name, base: basename('/x/y/z'), tag: tag('ibex') });\n",
    )
    .unwrap();

    let compiled =
        compile_entry(&multi, true, BundlerMode::Native, false).expect("multi-file native");
    assert_eq!(compiled.bundler_used, "native");
    assert_eq!(compiled.required_profile, StubProfile::Crypto);
    assert_eq!(compiled.module_count, 5);
    assert_eq!(
        compiled.used_node,
        vec!["node:crypto".to_string(), "node:path".to_string()]
    );
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let handle =
        install_cli_host(&mut vm, vec!["ibex".into(), "entry.ts".into()], true, false).unwrap();
    vm.run_module(compiled.ibc_bytes).unwrap();
    handle.run_until_idle(&mut vm).unwrap();
    let a_out = vm.roots.atoms.intern("__test_out");
    let g = ibex_value::Value::from_object(vm.roots.intrinsics.global_obj);
    let v = ibex_vm::object::get_prop_by_atom(&mut vm, g, a_out);
    let out = vm.format_value(v);
    assert_eq!(
        out,
        r#"{"sum":42,"name":"multi-native","base":"z","tag":"b71815eb"}"#
    );

    // 5. Bare npm package resolution (`node_modules` + package.json `exports`) via oxc_resolver (zero bun!)
    let pkg_dir = dir.join("node_modules").join("demo-pkg");
    fs::create_dir_all(pkg_dir.join("dist")).unwrap();
    fs::write(
        pkg_dir.join("package.json"),
        r#"{"name":"demo-pkg","type":"module","exports":{".":"./dist/index.mjs","./sub":"./dist/sub.cjs"}}"#,
    )
    .unwrap();
    fs::write(
        pkg_dir.join("dist/index.mjs"),
        "export function greet(who) { return 'hi:' + who; }\n",
    )
    .unwrap();
    fs::write(
        pkg_dir.join("dist/sub.cjs"),
        "module.exports = { factor: 7 };\n",
    )
    .unwrap();
    let npm_entry = dir.join("npm_entry.ts");
    fs::write(
        &npm_entry,
        "import { greet } from 'demo-pkg';\nimport sub from 'demo-pkg/sub';\nglobalThis.__test_out = greet('oxc') + ':' + sub.factor;\n",
    )
    .unwrap();
    let npm_compiled =
        compile_entry(&npm_entry, true, BundlerMode::Native, false).expect("npm native compile");
    assert_eq!(npm_compiled.bundler_used, "native");
    let mut vm2 = Vm::new(VmConfig::default()).unwrap();
    let h2 = install_cli_host(
        &mut vm2,
        vec!["ibex".into(), "npm_entry.ts".into()],
        true,
        false,
    )
    .unwrap();
    vm2.run_module(npm_compiled.ibc_bytes).unwrap();
    h2.run_until_idle(&mut vm2).unwrap();
    let a_out2 = vm2.roots.atoms.intern("__test_out");
    let g2 = ibex_value::Value::from_object(vm2.roots.intrinsics.global_obj);
    let v2 = ibex_vm::object::get_prop_by_atom(&mut vm2, g2, a_out2);
    let out2 = vm2.format_value(v2);
    assert_eq!(out2, "hi:oxc:7");

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(feature = "sqlite")]
#[test]
fn node_sqlite_database_sync_positional_named_blob_and_file() {
    let tmp = std::env::temp_dir().join(format!("ibex-sqlite-it-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    let db_path = tmp.join("test.db");

    let js = format!(
        r#"
const {{ DatabaseSync }} = globalThis.__ibex_node_modules["node:sqlite"];
const db = new DatabaseSync({db_path:?});
db.exec(`
  CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, score REAL, raw BLOB, note TEXT);
`);
const ins = db.prepare("INSERT INTO items (name, score, raw, note) VALUES (?, ?, ?, ?)");
const r1 = ins.run("alpha", 1.5, new Uint8Array([1, 2, 3]), null);
const insNamed = db.prepare("INSERT INTO items (name, score, raw, note) VALUES (:name, :score, :raw, :note)");
const r2 = insNamed.run({{ name: "beta", score: 2.25, raw: new Uint8Array([9, 8]), note: "ok" }});
const got = db.prepare("SELECT id, name, score, note FROM items WHERE name = ?").get("alpha");
const all = db.prepare("SELECT name, score, raw, note FROM items ORDER BY id").all();
const iterNames = [];
for (const row of db.prepare("SELECT name FROM items ORDER BY id").iterate()) iterNames.push(row.name);
const openBefore = db.isOpen;
db.close();
const openAfter = db.isOpen;

// Re-open read-only to confirm persistence on disk
const ro = new DatabaseSync({db_path:?}, {{ readOnly: true }});
const countRow = ro.prepare("SELECT COUNT(*) AS n FROM items").get();
ro.close();

globalThis.__test_out = JSON.stringify({{
  r1,
  r2,
  got,
  allLen: all.length,
  blob0: Array.from(all[0].raw),
  blob1: Array.from(all[1].raw),
  iterNames,
  openBefore,
  openAfter,
  reopenCount: countRow.n,
}});
"#,
        db_path = db_path.to_string_lossy()
    );

    let (out, code) = run_cli_js(&js, vec!["ibex".into(), "sql.mjs".into()]);
    let _ = fs::remove_dir_all(&tmp);
    assert_eq!(code, 0);
    assert_eq!(
        out,
        r#"{"r1":{"changes":1,"lastInsertRowid":1},"r2":{"changes":1,"lastInsertRowid":2},"got":{"id":1,"name":"alpha","score":1.5,"note":null},"allLen":2,"blob0":[1,2,3],"blob1":[9,8],"iterNames":["alpha","beta"],"openBefore":true,"openAfter":false,"reopenCount":2}"#
    );
}

#[test]
fn standalone_buffer_base64url_deep_equality_file_urls_and_string_decoder() {
    let tmp = std::env::temp_dir().join(format!("ibex-fixes-it-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    let special_file = tmp.join("Chapter #4 why? %20.md");
    fs::write(&special_file, "special-file-ok").unwrap();

    let js = format!(
        r#"
const util = globalThis.__ibex_node_modules["node:util"];
const assert = globalThis.__ibex_node_modules["node:assert"];
const assertStrict = globalThis.__ibex_node_modules["node:assert/strict"];
const url = globalThis.__ibex_node_modules["node:url"];
const fs = globalThis.__ibex_node_modules["node:fs"];
const {{ StringDecoder }} = globalThis.__ibex_node_modules["node:string_decoder"];

const failures = [];
function expectEq(label, actual, expected) {{
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) failures.push(label + ": got " + a + " expected " + e);
}}

// 1. Buffer base64 vs base64url (both directions + byteLength/write/alloc/indexOf/isEncoding)
expectEq("b64Std", Buffer.from([0xfb, 0xff]).toString("base64"), "+/8=");
expectEq("b64Url2", Buffer.from([0xfb, 0xff]).toString("base64url"), "-_8");
expectEq("b64Url1", Buffer.from([0xfb]).toString("base64url"), "-w");
expectEq("b64Url3", Buffer.from([0xfb, 0xff, 0xfe]).toString("base64url"), "-__-");
expectEq("decUrlUnpadded", Array.from(Buffer.from("-_8", "base64url")), [251, 255]);
expectEq("decUrlPadded", Array.from(Buffer.from("-_8=", "base64url")), [251, 255]);
expectEq("decUrl1", Array.from(Buffer.from("-w", "base64url")), [251]);
expectEq("decUrlWs", Array.from(Buffer.from(" -_\n8 ", "base64url")), [251, 255]);
expectEq("decUrlStdChars", Array.from(Buffer.from("+/8=", "base64url")), [251, 255]);
expectEq("decStdUrlChars", Array.from(Buffer.from("-_8", "base64")), [251, 255]);
expectEq("decUrlLen1", Array.from(Buffer.from("a", "base64url")), []);
expectEq("decUrlMidPad", Array.from(Buffer.from("YQ=YQ", "base64url")), [97]);
expectEq("byteLenUrl", Buffer.byteLength("-_8", "base64url"), 2);
expectEq("byteLenUrlPad", Buffer.byteLength("-_8=", "base64url"), 2);
expectEq("isEncUrl", Buffer.isEncoding("base64url"), true);
expectEq("isEncBadDash", Buffer.isEncoding("base64-url"), false);

const wbuf1 = Buffer.alloc(4);
expectEq("w1", [wbuf1.write("-_8", "base64url"), Array.from(wbuf1)], [2, [251, 255, 0, 0]]);
const wbuf2 = Buffer.alloc(4);
expectEq("w2", [wbuf2.write("-_8", 1, "base64url"), Array.from(wbuf2)], [2, [0, 251, 255, 0]]);
const wbuf3 = Buffer.alloc(4);
expectEq("w3", [wbuf3.write("-_8", 1, 1, "base64url"), Array.from(wbuf3)], [1, [0, 251, 0, 0]]);
expectEq("allocFill", Array.from(Buffer.alloc(5, "-_8", "base64url")), [251, 255, 251, 255, 251]);
expectEq("idxUrl2Arg", Buffer.from([0x00, 0xfb, 0xff]).indexOf("-_8", "base64url"), 1);
expectEq("idxUrl3Arg", Buffer.from([0x00, 0xfb, 0xff]).indexOf("-_8", 0, "base64url"), 1);

// 2. isDeepStrictEqual & assert.deepStrictEqual (sparse arrays + ArrayBuffer/DataView/TypedArray)
function checkEq(label, a, b, expected) {{
  const u = util.isDeepStrictEqual(a, b);
  let asrt = true;
  try {{ assert.deepStrictEqual(a, b); }} catch {{ asrt = false; }}
  let strictAsrt = true;
  try {{ assertStrict.deepStrictEqual(a, b); }} catch {{ strictAsrt = false; }}
  if (u !== expected || asrt !== expected || strictAsrt !== expected) {{
    failures.push(label + ": util=" + u + " assert=" + asrt + " strict=" + strictAsrt + " expected=" + expected);
  }}
}}

const ab1 = new Uint8Array([1]).buffer;
const ab2 = new Uint8Array([2]).buffer;
const ab1b = new Uint8Array([1]).buffer;
const abProp = new Uint8Array([1]).buffer;
abProp.extra = 1;
const arrProp = [1];
arrProp.extra = 2;
const dv1 = new DataView(new Uint8Array([1, 2]).buffer);
const dv2 = new DataView(new Uint8Array([1, 3]).buffer);
const dvSlice = new DataView(new Uint8Array([9, 1, 2]).buffer, 1, 2);

checkEq("sparseVsUndef", [,], [undefined], false);
checkEq("sparseVsSparse", [,], [,], true);
checkEq("sparseMidVsUndef", [1, , 3], [1, undefined, 3], false);
checkEq("sparseMidVsSame", [1, , 3], [1, , 3], true);
checkEq("sparsePosDiff", [1, ,], [, 1], false);
checkEq("sparseLenDiff", new Array(2), new Array(3), false);
checkEq("arrExtraProp", arrProp, [1], false);
checkEq("arrVsFakeProto", [], Object.create(Array.prototype), false);
checkEq("abDiff", ab1, ab2, false);
checkEq("abSame", ab1, ab1b, true);
checkEq("abLenDiff", ab1, new ArrayBuffer(2), false);
checkEq("abEmptySame", new ArrayBuffer(0), new ArrayBuffer(0), true);
checkEq("abExtraProp", abProp, ab1b, false);
checkEq("abVsFakeProto", Object.create(ArrayBuffer.prototype), new ArrayBuffer(0), false);
checkEq("dvDiff", dv1, dv2, false);
checkEq("dvSliceSame", dv1, dvSlice, true);
checkEq("bufVsU8", Buffer.from([1, 2]), new Uint8Array([1, 2]), false);
checkEq("bufDiff", Buffer.from([1, 2]), Buffer.from([1, 3]), false);
checkEq("bufSame", Buffer.from([1, 2]), Buffer.from([1, 2]), true);
// Pass 11: non-enumerable shadow, TypedArray/Map/Set extra own props, forged prototypes, Buffer.write clamping
const neA = {{ x: 1 }}, neB = {{ y: 2 }};
Object.defineProperty(neB, "x", {{ value: 1, enumerable: false }});
checkEq("nonEnumShadow", neA, neB, false);
const taP1 = new Uint8Array([1, 2]); taP1.tag = "a";
const taP2 = new Uint8Array([1, 2]); taP2.tag = "b";
checkEq("taExtraProp", taP1, taP2, false);
const mapP1 = new Map([["a", 1]]); mapP1.tag = "a";
const mapP2 = new Map([["a", 1]]); mapP2.tag = "b";
checkEq("mapExtraProp", mapP1, mapP2, false);
const setP1 = new Set([1]); setP1.tag = "a";
const setP2 = new Set([1]); setP2.tag = "b";
checkEq("setExtraProp", setP1, setP2, false);
checkEq("forgedRegExp", Object.create(RegExp.prototype), /a/, false);
checkEq("forgedMap", Object.create(Map.prototype), new Map(), false);
checkEq("forgedSet", Object.create(Set.prototype), new Set(), false);
const wUtf8 = Buffer.alloc(4);
expectEq("writeUtf8Clamp", [wUtf8.write("\u20ac\u20ac", 0, 4, "utf8"), Array.from(wUtf8)], [3, [226, 130, 172, 0]]);
const wUtf16 = Buffer.alloc(3);
expectEq("writeUtf16Clamp", [wUtf16.write("ab", 0, 3, "utf16le"), Array.from(wUtf16)], [2, [97, 0, 0]]);

// 3. pathToFileURL & fileURLToPath (#, ?, %, spaces, backslashes, control chars, unicode, trailing slash)
const urlPairs = [
  ["/tmp/Chapter #4.md", "file:///tmp/Chapter%20%234.md"],
  ["/tmp/why?.md", "file:///tmp/why%3F.md"],
  ["/tmp/100% real %20.md", "file:///tmp/100%25%20real%20%2520.md"],
  ["/tmp/a b/c+d&e=f;g:h@i!j$k'l(m)n*o,p.md", "file:///tmp/a%20b/c+d&e=f;g:h@i!j$k'l(m)n*o,p.md"],
  ["/tmp/back\\slash.txt", "file:///tmp/back%5Cslash.txt"],
  ["/tmp/tab\tline\ncr\r.txt", "file:///tmp/tab%09line%0Acr%0D.txt"],
  ["/tmp/unicode-\u20ac-\u65e5\u672c\u8a9e-\ud83d\ude00.txt", "file:///tmp/unicode-%E2%82%AC-%E6%97%A5%E6%9C%AC%E8%AA%9E-%F0%9F%98%80.txt"],
  ["/tmp/dir/", "file:///tmp/dir/"],
  ["/", "file:///"],
  ["/tmp/a~b[1].txt", "file:///tmp/a%7Eb%5B1%5D.txt"],
];
for (const [p, expectedHref] of urlPairs) {{
  const u = url.pathToFileURL(p);
  expectEq("href:" + p, u.href, expectedHref);
  expectEq("rtObj:" + p, url.fileURLToPath(u), p);
  expectEq("rtStr:" + p, url.fileURLToPath(u.href), p);
}}
expectEq("localhostUrl", url.fileURLToPath("file://localhost/tmp/a"), "/tmp/a");
let nonFileCode = "";
try {{ url.fileURLToPath("http://example.com/a"); }} catch (e) {{ nonFileCode = e.code; }}
expectEq("nonFileCode", nonFileCode, "ERR_INVALID_URL_SCHEME");
let badHostCode = "";
try {{ url.fileURLToPath("file://otherhost/tmp/a"); }} catch (e) {{ badHostCode = e.code; }}
expectEq("badHostCode", badHostCode, "ERR_INVALID_FILE_URL_HOST");
let encSlashCode = "";
try {{ url.fileURLToPath("file:///tmp/a%2Fb"); }} catch (e) {{ encSlashCode = e.code; }}
expectEq("encSlashCode", encSlashCode, "ERR_INVALID_FILE_URL_PATH");
expectEq("readViaUrl", fs.readFileSync(url.pathToFileURL({special_file:?}), "utf8"), "special-file-ok");

// 4. StringDecoder streaming UTF-8, base64, base64url, utf16le
function runDec(enc, chunks, endChunk) {{
  const d = new StringDecoder(enc);
  const out = chunks.map((c) => d.write(typeof c === "string" ? c : Buffer.from(c)));
  out.push(endChunk !== undefined ? d.end(typeof endChunk === "string" ? endChunk : Buffer.from(endChunk)) : d.end());
  return out;
}}

expectEq("sd.complete", runDec("utf8", [[0x61, 0xc2, 0xa2, 0xe2, 0x82, 0xac, 0xf0, 0x9f, 0x98, 0x80]]), ["a\u00a2\u20ac\ud83d\ude00", ""]);
expectEq("sd.split2", runDec("utf8", [[0xc2]], [0xa2]), ["", "\u00a2"]);
expectEq("sd.split3_2_1", runDec("utf8", [[0xe2, 0x82]], [0xac]), ["", "\u20ac"]);
expectEq("sd.split3_1_1_1", runDec("utf8", [[0xe2], [0x82]], [0xac]), ["", "", "\u20ac"]);
expectEq("sd.split4_1_1_1_1", runDec("utf8", [[0xf0], [0x9f], [0x98]], [0x80]), ["", "", "", "\ud83d\ude00"]);
expectEq("sd.split4_2_2", runDec("utf8", [[0xf0, 0x9f]], [0x98, 0x80]), ["", "\ud83d\ude00"]);
expectEq("sd.mixed", runDec("utf8", [[0x61, 0xe2, 0x82], [0xac, 0x62]]), ["a", "\u20acb", ""]);
expectEq("sd.incompleteEnd2", runDec("utf8", [[0xe2, 0x82]]), ["", "\ufffd"]);
expectEq("sd.incompleteEnd3", runDec("utf8", [[0xf0, 0x9f, 0x98]]), ["", "\ufffd"]);
expectEq("sd.incompleteEnd1", runDec("utf8", [[0xc2]]), ["", "\ufffd"]);
expectEq("sd.invalidCont", runDec("utf8", [[0xe2, 0x82], [0x41]]), ["", "\ufffdA", ""]);
expectEq("sd.overlong", runDec("utf8", [[0xe0], [0x80, 0x41]]), ["", "\ufffd\ufffdA", ""]);
// Node 26 buffers a two-byte lead until it sees the overlong sequence.
expectEq("sd.invalidLead", runDec("utf8", [[0xc0], [0xaf]]), ["", "\ufffd\ufffd", ""]);
expectEq("sd.loneCont", runDec("utf8", [[0x80]]), ["\ufffd", ""]);
expectEq("sd.emptyMiddle", runDec("utf8", [[0xe2], [], [0x82]], [0xac]), ["", "", "", "\u20ac"]);
expectEq("sd.bomSplit", runDec("utf8", [[0xef, 0xbb], [0xbf, 0x61]]), ["", "\ufeffa", ""]);

const fullEuro = Buffer.from([0x00, 0xe2, 0x82, 0xac, 0x00]);
const subDec = new StringDecoder("utf8");
expectEq("sd.subarray", [subDec.write(fullEuro.subarray(1, 3)), subDec.end(fullEuro.subarray(3, 4))], ["", "\u20ac"]);

const reuseDec = new StringDecoder("utf8");
expectEq("sd.reuse", [
  reuseDec.write(Buffer.from([0xe2, 0x82])),
  reuseDec.end(),
  reuseDec.write(Buffer.from([0xe2, 0x82])),
  reuseDec.end(Buffer.from([0xac])),
], ["", "\ufffd", "", "\u20ac"]);

expectEq("sd.b64Split", runDec("base64", [[0xfb], [0xff]], [0xfe]), ["", "", "+//+"]);
expectEq("sd.b64Tail", runDec("base64", [[0xfb, 0xff]]), ["", "+/8="]);
expectEq("sd.b64uSplit", runDec("base64url", [[0xfb], [0xff]], [0xfe]), ["", "", "-__-"]);
expectEq("sd.b64uTail", runDec("base64url", [[0xfb, 0xff]]), ["", "-_8"]);
expectEq("sd.utf16Surrogate", runDec("utf16le", [[0x3d, 0xd8]], [0x00, 0xde]), ["", "\ud83d\ude00"]);
expectEq("sd.utf16OddByte", runDec("utf16le", [[0x41], [0x00, 0x42], [0x00]]), ["", "A", "B", ""]);
expectEq("sd.utf16IncompleteByte", runDec("utf16le", [[0x41]]), ["", ""]);
const u16Surr = runDec("utf16le", [[0x3d, 0xd8]]);
expectEq("sd.utf16IncompleteSurrogate", [u16Surr[0], u16Surr[1].length, u16Surr[1].charCodeAt(0)], ["", 1, 0xd83d]);

globalThis.__test_out = failures.length === 0 ? "OK" : failures.join("\n");
"#,
        special_file = special_file.to_string_lossy()
    );

    let (out, code) = run_cli_js(&js, vec!["ibex".into(), "fixes.mjs".into()]);
    let _ = fs::remove_dir_all(&tmp);
    assert_eq!(code, 0);
    assert_eq!(out, "OK", "failures:\n{out}");
}

#[cfg(feature = "builder")]
#[test]
fn packaged_cli_executable_verifies_embedded_empty_dirs_and_all_five_fixes() {
    use std::process::Command;

    let tmp = std::env::temp_dir().join(format!("ibex-e2e-packaged-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let assets = tmp.join("assets");
    fs::create_dir_all(assets.join("empty")).unwrap();
    fs::create_dir_all(assets.join("nested").join("deep_empty")).unwrap();
    fs::write(assets.join("marker"), "hello-marker").unwrap();

    let only_empty = tmp.join("only_empty");
    fs::create_dir_all(only_empty.join("leaf")).unwrap();

    let entry = tmp.join("cli_check.mjs");
    fs::write(
        &entry,
        r#"
import fs from "node:fs";
import util from "node:util";
import assert from "node:assert";
import { pathToFileURL, fileURLToPath } from "node:url";
import { StringDecoder } from "node:string_decoder";

// 1. Embedded empty subdirectories
const markerExists = fs.existsSync("/$ibex/assets/marker");
const emptyExists = fs.existsSync("/$ibex/assets/empty");
const deepExists = fs.existsSync("/$ibex/assets/nested/deep_empty");
const emptyStat = fs.statSync("/$ibex/assets/empty");
const deepStat = fs.statSync("/$ibex/assets/nested/deep_empty");
const dirEntries = fs.readdirSync("/$ibex/assets");
const dirents = fs.readdirSync("/$ibex/assets", { withFileTypes: true }).map((d) => [d.name, d.isFile(), d.isDirectory()]);
const recEntries = fs.readdirSync("/$ibex/assets", { recursive: true });
const emptyList = fs.readdirSync("/$ibex/assets/empty");
let readDirCode = "";
try { fs.readFileSync("/$ibex/assets/empty"); } catch (e) { readDirCode = e.code; }
let readdirFileCode = "";
try { fs.readdirSync("/$ibex/assets/marker"); } catch (e) { readdirFileCode = e.code; }

// 2. Buffer base64url
const b64u = Buffer.from([0xfb, 0xff]).toString("base64url");
const b64uDec = Array.from(Buffer.from("-_8", "base64url"));

// 3. Deep equality
const sparseEq = util.isDeepStrictEqual([,], [undefined]);
const abEq = util.isDeepStrictEqual(new Uint8Array([1]).buffer, new Uint8Array([2]).buffer);
let assertRejected = false;
try { assert.deepStrictEqual(new Uint8Array([1]).buffer, new Uint8Array([2]).buffer); } catch { assertRejected = true; }

// 4. file URLs
const rtHash = fileURLToPath(pathToFileURL("/tmp/Chapter #4.md"));
const rtQuery = fileURLToPath(pathToFileURL("/tmp/why?.md"));

// 5. StringDecoder
const dec = new StringDecoder("utf8");
const sd1 = dec.write(Buffer.from([0xe2, 0x82]));
const sd2 = dec.end(Buffer.from([0xac]));

console.log(JSON.stringify({
  markerExists,
  emptyExists,
  deepExists,
  emptyIsDir: emptyStat.isDirectory() && !emptyStat.isFile(),
  deepIsDir: deepStat.isDirectory() && !deepStat.isFile(),
  dirEntries,
  dirents,
  recEntries,
  emptyList,
  readDirCode,
  readdirFileCode,
  b64u,
  b64uDec,
  sparseEq,
  abEq,
  assertRejected,
  rtHash,
  rtQuery,
  sd: [sd1, sd2],
}));
"#,
    )
    .unwrap();

    let build_bin = env!("CARGO_BIN_EXE_ibex");
    let stub_bin = env!("CARGO_BIN_EXE_ibex-stub");
    let app_bin = tmp.join("app_cli");

    let build_out = Command::new(build_bin)
        .arg("build")
        .arg(&entry)
        .arg("-o")
        .arg(&app_bin)
        .arg("--profile")
        .arg("cli")
        .arg("--bundler")
        .arg("native")
        .arg("--stub")
        .arg(stub_bin)
        .arg("--embed")
        .arg(&assets)
        .output()
        .expect("failed to run ibex build");
    assert!(
        build_out.status.success(),
        "ibex build failed: {}\n{}",
        String::from_utf8_lossy(&build_out.stdout),
        String::from_utf8_lossy(&build_out.stderr)
    );

    let run_out = Command::new(&app_bin)
        .output()
        .expect("failed to execute packaged CLI");
    assert!(
        run_out.status.success(),
        "packaged CLI failed ({}): {}",
        run_out.status,
        String::from_utf8_lossy(&run_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run_out.stdout).trim(),
        r#"{"markerExists":true,"emptyExists":true,"deepExists":true,"emptyIsDir":true,"deepIsDir":true,"dirEntries":["empty","marker","nested"],"dirents":[["empty",false,true],["marker",true,false],["nested",false,true]],"recEntries":["empty","marker","nested","nested/deep_empty"],"emptyList":[],"readDirCode":"EISDIR","readdirFileCode":"ENOTDIR","b64u":"-_8","b64uDec":[251,255],"sparseEq":false,"abEq":false,"assertRejected":true,"rtHash":"/tmp/Chapter #4.md","rtQuery":"/tmp/why?.md","sd":["","€"]}"#
    );

    // Also test a packaged CLI embedding ONLY an empty directory tree (zero files)
    let entry_empty = tmp.join("empty_only.mjs");
    fs::write(
        &entry_empty,
        r#"
import fs from "node:fs";
console.log(JSON.stringify({
  root: fs.existsSync("/$ibex/only_empty"),
  leaf: fs.existsSync("/$ibex/only_empty/leaf"),
  isDir: fs.statSync("/$ibex/only_empty/leaf").isDirectory(),
  entries: fs.readdirSync("/$ibex/only_empty"),
  leafEntries: fs.readdirSync("/$ibex/only_empty/leaf"),
}));
"#,
    )
    .unwrap();
    let app_empty = tmp.join("app_empty_only");
    let build_empty = Command::new(build_bin)
        .arg("build")
        .arg(&entry_empty)
        .arg("-o")
        .arg(&app_empty)
        .arg("--profile")
        .arg("cli")
        .arg("--bundler")
        .arg("native")
        .arg("--stub")
        .arg(stub_bin)
        .arg("--embed")
        .arg(&only_empty)
        .output()
        .expect("failed to build empty-only CLI");
    assert!(
        build_empty.status.success(),
        "empty-only ibex build failed: {}",
        String::from_utf8_lossy(&build_empty.stderr)
    );
    let run_empty = Command::new(&app_empty)
        .output()
        .expect("failed to execute empty-only CLI");
    assert!(
        run_empty.status.success(),
        "empty-only CLI failed: {}",
        String::from_utf8_lossy(&run_empty.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run_empty.stdout).trim(),
        r#"{"root":true,"leaf":true,"isDir":true,"entries":["leaf"],"leafEntries":[]}"#
    );

    let _ = fs::remove_dir_all(&tmp);
}

// @ref LLP 0019.003#61-native-addons — exercise the executable's actual exported C ABI.
#[cfg(all(feature = "node-api", any(target_os = "macos", target_os = "linux")))]
#[test]
fn source_addon_reenters_js_survives_gc_and_cleans_up_before_unload() {
    use std::process::Command;
    let tmp = std::env::temp_dir().join(format!(
        "ibex-addon-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&tmp).unwrap();
    // No installed Node headers or runtime. These declarations describe the C ABI
    // used by this fixture, including the constructor used by older prebuilds.
    fs::write(
        tmp.join("addon.c"),
        r#"
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
typedef void* handle;
typedef handle (*callback)(handle, handle);
typedef void (*cleanup)(void*);
extern int napi_create_function(handle,const char*,size_t,callback,void*,handle*);
extern int napi_get_cb_info(handle,handle,size_t*,handle*,handle*,void**);
extern int napi_get_buffer_info(handle,handle,void**,size_t*);
extern int napi_call_function(handle,handle,handle,size_t,handle*,handle*);
extern int napi_set_instance_data(handle,void*,void(*)(handle,void*,void*),void*);
extern int napi_get_instance_data(handle,void**);
extern int napi_add_env_cleanup_hook(handle,cleanup,void*);
extern int napi_remove_env_cleanup_hook(handle,cleanup,void*);
extern int napi_throw_error(handle,const char*,const char*);
static int token;
static void print(void* msg) { puts(msg); }
static void finish(handle env,void* data,void* hint) {
  if (data != &token) abort();
  print(hint);
}
static handle run(handle env,handle info) {
  handle args[2], self, result;
  size_t count=2, len;
  void *data, *instance, *view;
  if (napi_get_cb_info(env,info,&count,args,&self,&data) || count!=2 ||
      napi_get_instance_data(env,&instance) || data!=&token || instance!=data) abort();
  if (napi_get_buffer_info(env,args[0],&view,&len) || len!=2) {
    napi_throw_error(env,"SIZE","expected two bytes");
    return NULL;
  }
  ((unsigned char*)view)[1]++;
  if (napi_call_function(env,self,args[1],1,args,&result)) return NULL;
  return result;
}
static handle init(handle env,handle exports) {
  handle result;
  static char removed[] = "removed";
  if (napi_set_instance_data(env,&token,finish,"final") ||
      napi_add_env_cleanup_hook(env,print,"first") ||
      napi_add_env_cleanup_hook(env,print,removed) ||
      napi_add_env_cleanup_hook(env,print,"last") ||
      napi_remove_env_cleanup_hook(env,print,removed) ||
      napi_create_function(env,"run",3,run,&token,&result)) abort();
  return result;
}
#ifdef LEGACY
struct module { int version; unsigned flags; const char *file; callback init;
                const char *name; void* data; void* reserved[4]; };
extern void napi_module_register(struct module*);
__attribute__((constructor)) static void reg(void) {
  static struct module m = {1,0,__FILE__,init,"test",NULL,{0}};
  napi_module_register(&m);
}
#else
handle napi_register_module_v1(handle env,handle exports) { return init(env,exports); }
#endif
"#,
    )
    .unwrap();
    for (file, legacy) in [("current.node", false), ("legacy.node", true)] {
        let mut cmd = Command::new("cc");
        if cfg!(target_os = "macos") {
            cmd.args(["-bundle", "-undefined", "dynamic_lookup"]);
        } else {
            cmd.args(["-shared", "-fPIC"]);
        }
        if legacy {
            cmd.arg("-DLEGACY");
        }
        let output = cmd
            .current_dir(&tmp)
            .args(["addon.c", "-o", file])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
    fs::write(tmp.join("invalid.node"), b"invalid library").unwrap();
    fs::write(
        tmp.join("app.cjs"),
        r#"const assert = require('node:assert/strict');
const current = require('./current.node');
const legacy = require('./legacy');
const filename = require.resolve('./current.node');
assert.equal(require(filename), current);
assert.equal(require.cache[filename].loaded, true);
const original = Buffer.from([10,20,30,40]), part = original.subarray(1,3);
const owner = {current};
const result = owner.current(part, function(view) {
  assert.equal(this, owner);
  assert.equal(view, part);
  return current(part, other => legacy(other, x => x));
});
assert.equal(result, part);
assert.equal(original.toString('hex'), '0a142128');
assert.throws(() => current(original, () => {}), { code:'SIZE' });
const expected = Error('inside callback');
try { current(part, () => { throw expected; }); assert.fail(); }
catch (err) { assert.equal(err, expected); }
for(let i=0;i<2;i++) {
  assert.throws(() => require('./invalid.node'), {code:'ERR_DLOPEN_FAILED'});
  assert.equal(require.cache[require.resolve('./invalid.node')], undefined);
}
delete require.cache[filename];
const again = require(filename);
assert.notEqual(current, again);
assert.equal(current(part, () => 'old'), 'old');
console.log(again(part, () => 'new'));"#,
    )
    .unwrap();
    let runner = env!("CARGO_BIN_EXE_ibex");
    let out = Command::new(runner)
        .current_dir(&tmp)
        .arg("app.cjs")
        .env("IBEX_GC_STRESS", "1")
        .output()
        .unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        format!("new\n{}", "last\nfirst\nfinal\n".repeat(3))
    );
    fs::write(tmp.join("closed.cjs"), "require('./current.node');").unwrap();
    let build = Command::new(runner)
        .current_dir(&tmp)
        .args([
            "build",
            "--bundler",
            "native",
            "--stub",
            env!("CARGO_BIN_EXE_ibex-stub"),
            "closed.cjs",
            "-o",
            "app",
        ])
        .output()
        .unwrap();
    assert!(
        !build.status.success() && !tmp.join("app").exists(),
        "{build:?}"
    );
    assert!(
        String::from_utf8_lossy(&build.stderr).contains("native addon requires source-mode"),
        "{build:?}"
    );
    fs::remove_dir_all(tmp).unwrap();
}

#[cfg(all(feature = "builder", not(feature = "node-api")))]
#[test]
fn source_runner_rejects_native_addons_without_opt_in() {
    let dir = std::env::temp_dir().join(format!("ibex-disabled-addon-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("test.node"), b"not a library").unwrap();
    fs::write(
        dir.join("app.cjs"),
        r#"const assert = require('node:assert/strict');
assert.equal(process.dlopen, undefined);
assert.throws(() => require('./test.node'), {code:'ERR_NOT_IMPLEMENTED'});
console.log('disabled');"#,
    )
    .unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_ibex"))
        .current_dir(&dir)
        .arg("app.cjs")
        .output()
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert!(
        out.status.success() && out.stdout == b"disabled\n" && out.stderr.is_empty(),
        "{out:?}"
    );
}

// @ref LLP 0019.003#61-native-addons — native work owns data until completion or shutdown.
#[cfg(all(feature = "node-api", any(target_os = "macos", target_os = "linux")))]
#[test]
fn native_work_keeps_wrapped_objects_alive_and_joins_before_cleanup() {
    use std::process::Command;
    let dir = std::env::temp_dir().join(format!("ibex-native-work-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(
        dir.join("work.c"),
        r#"#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
typedef void *H;
typedef H (*callback)(H,H);
typedef void (*finalizer)(H,H,H);
extern int napi_define_class(H,const char*,size_t,callback,H,size_t,H,H*);
extern int napi_get_new_target(H,H,H*);
extern int napi_get_cb_info(H,H,size_t*,H*,H*,H*);
extern int napi_create_reference(H,H,unsigned,H*);
extern int napi_reference_ref(H,H,unsigned*);
extern int napi_reference_unref(H,H,unsigned*);
extern int napi_delete_reference(H,H);
extern int napi_get_reference_value(H,H,H*);
extern int napi_wrap(H,H,H,finalizer,H,H*);
extern int napi_unwrap(H,H,H*);
extern int napi_remove_wrap(H,H,H*);
extern int napi_create_external(H,H,finalizer,H,H*);
extern int napi_get_value_external(H,H,H*);
extern int napi_set_named_property(H,H,const char*,H);
extern int napi_create_async_work(H,H,H,void(*)(H,H),void(*)(H,int,H),H,H*);
extern int napi_queue_async_work(H,H);
extern int napi_cancel_async_work(H,H);
extern int napi_delete_async_work(H,H);
extern int napi_call_function(H,H,H,size_t,H*,H*);
extern int napi_add_env_cleanup_hook(H,void(*)(H),H);
extern int napi_get_buffer_info(H,H,H*,size_t*);
#define CHECK(x) do { if (!(x)) abort(); } while(0)
static H owner, receiver, fn, buffer, jobs[5];
static pthread_t main_thread;
static atomic_int released, executed;
static int completed, finalized;
static unsigned char *bytes;

static void execute(H env, H data) {
  CHECK(owner==env && !pthread_equal(main_thread, pthread_self()));
  CHECK(data!=jobs+4);
  while (!atomic_load(&released)) usleep(100);
  usleep(20000);
  CHECK(bytes[0]==42);
  atomic_fetch_add(&executed,1);
}
static void complete(H env, int status, H data) {
  CHECK(owner==env && pthread_equal(main_thread, pthread_self()));
  CHECK(status==(data==jobs+4 ? 11 : 0));
  CHECK(!napi_delete_async_work(env,*(H*)data));
  if (++completed!=5) return;
  H obj, cb, state;
  CHECK(!napi_get_reference_value(env,receiver,&obj) && obj);
  CHECK(!napi_unwrap(env,obj,&state) && state==jobs);
  CHECK(!napi_get_reference_value(env,fn,&cb) && cb);
  CHECK(!napi_call_function(env,obj,cb,0,NULL,NULL));
  CHECK(!napi_delete_reference(env,fn) && !napi_delete_reference(env,buffer));
  unsigned count;
  CHECK(!napi_reference_unref(env,receiver,&count) && count==0);
}
static void finalize(H env,H data,H hint) {
  CHECK(data==jobs && hint==jobs+1 && !finalized++);
  if (completed==5) {
    H obj;
    CHECK(!napi_get_reference_value(env,receiver,&obj) && !obj);
    puts("collected"); fflush(stdout);
  }
  CHECK(!napi_delete_reference(env,receiver));
}
static H construct(H env,H info) {
  H obj, target, args[3], ext, value;
  size_t n=3, len;
  CHECK(!napi_get_new_target(env,info,&target) && target);
  CHECK(!napi_get_cb_info(env,info,&n,args,&obj,NULL) && n==3);
  CHECK(!napi_create_external(env,jobs,NULL,NULL,&ext));
  CHECK(!napi_get_value_external(env,ext,&value) && value==jobs);
  CHECK(!napi_set_named_property(env,obj,"external",ext));
  CHECK(!napi_wrap(env,obj,jobs,finalize,jobs+1,NULL));
  CHECK(!napi_remove_wrap(env,obj,&value) && value==jobs);
  CHECK(!napi_wrap(env,obj,jobs,finalize,jobs+1,&receiver));
  unsigned count;
  CHECK(!napi_reference_ref(env,receiver,&count) && count==1);
  CHECK(!napi_create_reference(env,args[0],1,&fn));
  CHECK(!napi_create_reference(env,args[1],1,&buffer));
  CHECK(!napi_get_buffer_info(env,args[1],&value,&len) && len==1);
  bytes=value;
  for(int i=0;i<5;i++) {
    CHECK(!napi_create_async_work(env,NULL,args[2],execute,complete,jobs+i,jobs+i));
    CHECK(!napi_queue_async_work(env,jobs[i]));
  }
  CHECK(!napi_cancel_async_work(env,jobs[4]));
  atomic_store(&released,1);
  return NULL;
}
static void cleanup(H data) {
  CHECK(atomic_load(&executed)==4);
  puts("joined"); fflush(stdout);
}
H napi_register_module_v1(H env,H exports) {
  H ctor;
  owner=env;
  main_thread=pthread_self();
  CHECK(!napi_add_env_cleanup_hook(env,cleanup,NULL));
  CHECK(!napi_define_class(env,"Task",4,construct,NULL,0,NULL,&ctor));
  return ctor;
}
"#,
    )
    .unwrap();
    let mut cc = Command::new("cc");
    #[cfg(target_os = "macos")]
    cc.args(["-bundle", "-undefined", "dynamic_lookup"]);
    #[cfg(target_os = "linux")]
    cc.args(["-shared", "-fPIC"]);
    let output = cc
        .current_dir(&dir)
        .args(["-pthread", "work.c", "-o", "work.node"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    fs::write(
        dir.join("app.cjs"),
        r#"'use strict';
const Task = require('./work.node');
const {isExternal} = require('node:util/types');
const store = new (require('node:async_hooks').AsyncLocalStorage)();
store.run('inside', () => {
  const task = new Task(function () {
    if (!isExternal(this.external) || isExternal(this)) throw Error('wrong external brand');
    console.log(store.getStore(), this instanceof Task, this.n);
  }, Buffer.from([42]), 'operation');
  task.n = 99;
});
if (process.argv[2] === 'fail') throw new Error('early shutdown');
process.on('beforeExit', () => console.log('idle'));
console.log('queued');"#,
    )
    .unwrap();
    for mode in ["ok", "fail"] {
        let out = Command::new(env!("CARGO_BIN_EXE_ibex"))
            .current_dir(&dir)
            .env("IBEX_GC_STRESS", "1")
            .args(["app.cjs", mode])
            .output()
            .unwrap();
        if mode == "ok" {
            assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
            assert_eq!(
                String::from_utf8(out.stdout).unwrap(),
                "queued\ninside true 99\ncollected\nidle\njoined\n"
            );
        } else {
            assert!(!out.status.success(), "{out:?}");
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(stderr.contains("early shutdown"), "{out:?}");
            assert_eq!(String::from_utf8(out.stdout).unwrap(), "joined\n");
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

// @ref LLP 0019.003#6-source-loader — generated JS text is not module syntax.
#[cfg(feature = "builder")]
#[test]
fn source_distinguishes_import_meta_from_bundle_text() {
    let dir = std::env::temp_dir().join(format!("ibex-source-meta-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("package.json"), "{}").unwrap();
    fs::write(
        dir.join("bundle.js"),
        r#"const assert = require("node:assert/strict");
const key = Symbol.asyncDispose;
assert.equal(key.description, "Symbol.asyncDispose");
assert.equal(Symbol.keyFor(key), undefined);
assert.equal(Object.getOwnPropertyDescriptor(Symbol, "asyncDispose").writable, false);
module.exports = "import.meta.url";"#,
    )
    .unwrap();
    fs::write(dir.join("main.js"), "console.log(import.meta.main, import.meta.url.endsWith('/main.js'));").unwrap();
    for (name, expected) in [("bundle.js", ""), ("main.js", "true true\n")] {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_ibex"))
            .current_dir(&dir)
            .arg(name)
            .output()
            .unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(String::from_utf8(out.stdout).unwrap(), expected);
    }
    fs::remove_dir_all(dir).unwrap();
}
