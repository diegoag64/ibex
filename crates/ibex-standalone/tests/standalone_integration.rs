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
    run_cli_js_with_rng(src, argv, ibex_vm::HostCryptoRng::default())
}

fn run_cli_js_with_rng(
    src: &str,
    argv: Vec<String>,
    crypto_rng: ibex_vm::HostCryptoRng,
) -> (String, i32) {
    let ibc = compile_source(
        src,
        &CompileOptions {
            filename: "test.mjs".to_string(),
            ..CompileOptions::default()
        },
    )
    .expect("compile_source failed");

    run_with_rng(ibc, argv, crypto_rng)
}

fn run_cli_bytecode(ibc: Vec<u8>, argv: Vec<String>) -> (String, i32) {
    run_with_rng(ibc, argv, ibex_vm::HostCryptoRng::default())
}

fn run_with_rng(ibc: Vec<u8>, argv: Vec<String>, crypto_rng: ibex_vm::HostCryptoRng) -> (String, i32) {
    let cfg = VmConfig {
        lockdown: false,
        host_env: ibex_vm::HostEnv {
            crypto_rng,
            ..Default::default()
        },
        ..VmConfig::default()
    };
    let mut vm = Vm::new(cfg).expect("Vm::new failed");
    ibex_standalone::capabilities::allow_all().unwrap();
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

#[cfg(windows)]
#[test]
fn windows_unlink_junction_preserves_target() {
    let dir = std::env::temp_dir().join(format!("ibex-junction-{}", std::process::id()));
    let target = dir.join("target");
    let link = dir.join("link");
    let file = target.join("value");
    fs::create_dir(&dir).unwrap();
    fs::create_dir(&target).unwrap();
    fs::write(&file, "keep").unwrap();
    // Junctions work without the Windows privilege required for symbolic links.
    let result = std::process::Command::new("cmd.exe")
        .current_dir(&dir)
        .args(["/d", "/c", "mklink", "/J", "link", "target"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    let src = format!(
        r#"
const fs = globalThis.__ibex_node_modules["node:fs"];
try {{
    fs.unlinkSync({link:?});
    globalThis.__test_out = "removed";
}} catch (e) {{
    globalThis.__test_out = e.code;
}}
"#
    );
    let (out, _) = run_cli_js(&src, vec!["ibex".into()]);
    let removed = !link.try_exists().unwrap();
    let contents = fs::read_to_string(file).unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert_eq!(out, "removed");
    assert!(removed);
    assert_eq!(contents, "keep");
}

#[cfg(windows)]
#[test]
fn windows_locked_file_reports_busy_until_released() {
    use std::os::windows::fs::OpenOptionsExt;

    let path = std::env::temp_dir().join(format!("ibex-locked-{}", std::process::id()));
    let lock = fs::File::options()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    let src = format!(
        r#"
const fs = globalThis.__ibex_node_modules["node:fs"];
try {{
    fs.readFileSync({path:?});
    globalThis.__test_out = "read";
}} catch (e) {{
    globalThis.__test_out = [e.code, e.errno, e.syscall, e.path === {path:?}].join(",");
}}
"#
    );
    let locked = run_cli_js(&src, vec!["ibex".into()]);
    drop(lock);
    let released = run_cli_js(&src, vec!["ibex".into()]);
    fs::remove_file(path).unwrap();
    assert_eq!(locked.0, "EBUSY,-4082,open,true");
    assert_eq!(released.0, "read");
}

#[path = "standalone_integration/process_env.rs"]
mod process_env;

#[cfg(windows)]
#[path = "standalone_integration/windows_fs.rs"]
mod windows_fs;

// Supply the current split buffer, events, FS and URL shims to the simulated host.
fn shim_test(src:&str)->String {
    let module=|source:&str,name:&str|source.replacen("export function init(", &format!("function {name}("), 1);
    let mut result=module(include_str!("../js/cli_buffer.js"),"buffers");
    result.push_str(&module(include_str!("../js/cli_events.js"),"events"));
    result.push_str(&module(include_str!("../js/cli_env.js"),"envNames"));
    result.push_str(&module(include_str!("../js/cli_core.js"),"core"));
    result.push_str(&module(include_str!("../js/cli_fs_path.js"),"files"));
    result.push_str(&module(include_str!("../js/cli_url.js"),"urls"));
    result.push_str(r#"
function init(host,handle) {
  host.setTimeZone=()=>{};
  host.signalWatch ??= ()=>{};
  host.constants=()=>({O_RDONLY:0});
  if (!handle) return core(host,true,buffers(true),events(),envNames());
  const c=handle._ctx;
  c.proc.cwd ||= host.cwd;
  c.proc.platform ||= c.getOsInfo().platform;
  c.Buffer ||= Buffer;
  c.EventEmitter ||= events()(()=>c).EventEmitter;
  const fs=files(host,handle);
  urls(host,handle,fs);
}
"#);
    result.push_str(src);
    result
}

#[test]
fn windows_file_urls_resolve_from_the_drive_or_share_root() {
    // Load the actual shim in Ibex with a Windows cwd, including on Unix CI.
    let src = shim_test(
        r#"
function check(cwd, entry, expected, path) {
  const ctx = { modules: {}, proc: { argv: ["ibex", entry], env: { "=E:": "E:\\src" } },
                getOsInfo: () => ({ platform: "win32" }) };
  init({ cwd: () => cwd }, { _ctx: ctx });
  const url = ctx.modules["node:url"];
  const virtual = "/__ibex_hooks/0.mjs";
  if (ctx.graphURL(virtual) !== "file://" + virtual || ctx.graphFile(ctx.graphURL(virtual)) !== virtual)
    throw Error("hook path");
  if (ctx.graphURL("C:\\path\\main.js") !== "file:///C:/path/main.js") throw Error("drive path");
  const bridge = "file:///__ibex_node/node:fs.mjs";
  if (ctx.graphFile(bridge) !== "/__ibex_node/node:fs.mjs") throw Error("bridge path");
  let code;
  try { url.fileURLToPath(bridge); } catch (e) { code = e.code; }
  if (code !== "ERR_INVALID_FILE_URL_PATH") throw Error("public path check");
  const href = url.pathToFileURL(entry).href;
  if (href !== expected || globalThis.__ibex_main_url !== expected) {
    throw Error(entry + " from " + cwd + " resolved to " + href + ", expected " + expected);
  }
  if (url.fileURLToPath(href) !== path) throw Error("wrong Windows path for " + href);
}
check("C:\\work", "C:\\", "file:///C:/", "C:\\");
check("C:\\work", "\\\\?\\C:\\work\\main.mjs", "file:///C:/work/main.mjs", "C:\\work\\main.mjs");
check("C:\\work", "C:module.ts", "file:///C:/work/module.ts", "C:\\work\\module.ts");
check("C:\\work", "c:..\\file #1.ts", "file:///c:/file%20%231.ts", "c:\\file #1.ts");
check("C:\\work", "D:module.ts", "file:///D:/module.ts", "D:\\module.ts");
check("C:\\work", "e:mod.ts", "file:///e:/src/mod.ts", "e:\\src\\mod.ts");
const share = "\\\\server\\share";
check(share + "\\app", "\\assets\\index.ts", "file://server/share/assets/index.ts", share + "\\assets\\index.ts");
check(share + "\\app", "..\\..\\data", "file://server/share/data", share + "\\data");
check("C:\\work", share, "file://server/share", share);
check("C:\\work", "\\\\?\\UNC\\server\\share\\dir\\", "file://server/share/dir/", share + "\\dir\\");
globalThis.__test_out = "ok";
"#
    );
    let (out, code) = run_cli_js(&src, vec!["ibex".into(), "test.mjs".into()]);
    assert_eq!(code, 0);
    assert_eq!(out, "ok");
}

#[cfg(windows)]
#[path = "standalone_integration/windows_permissions.rs"]
mod windows_permissions;

#[cfg(windows)]
#[path = "standalone_integration/child_process.rs"]
mod child_process;

#[test]
fn snapshot_binds_path_imports_for_the_target() {
    use std::process::Command;

    let dir = std::env::temp_dir().join(format!("ibex-path-snapshot-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let entry = dir.join("entry.mjs");
    let app = dir.join(format!("snapshot{}", std::env::consts::EXE_SUFFIX));
    fs::write(
        &entry,
        r#"
import path, { join, sep, delimiter } from "node:path";
import { readFileSync } from "node:fs";
const captured = path.join("a", "b");
const resolved = path.resolve("/$ibex", "test.txt");
// Exercise another drive even when the builder and test runner share one.
const other = path.win32.resolve(resolved.startsWith("C:") ? "D:\\" : "C:\\", "/$ibex", "test.txt");
if (readFileSync(join("/$ibex", "test.txt"), "utf8") !== "asset") throw Error("missing asset");
export function main() {
  if (process.platform === "win32" && sep === "\\") {
    for (const file of [resolved, other]) {
      if (readFileSync(file, "utf8") !== "asset") throw Error("missing snapshot asset " + file);
    }
  }
  console.log([captured, join("a", "b"), sep, delimiter, path.posix.sep, path.win32.sep].join("|"));
}
"#,
    )
    .unwrap();
    // The native stub lets us execute the captured bindings without a foreign OS.
    fs::write(dir.join("test.txt"), "asset").unwrap();
    for (target, expected) in [
        ("linux-x64", "a/b|a/b|/|:|/|\\"),
        ("windows-x64", "a\\b|a\\b|\\|;|/|\\"),
    ] {
        let build = crate::compat::snapshot()
            .current_dir(&dir)
            .arg("build")
            .arg(&entry)
            .args(["--snapshot", "--embed", "test.txt", "--target", target])
            .args(["--stub", env!("CARGO_BIN_EXE_ibex-stub"), "-o"])
            .arg(&app)
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let run = Command::new(&app).output().unwrap();
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
        assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), expected);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
#[cfg(windows)]
fn drive_relative_reads_stay_on_disk_after_chdir() {
    let dir = std::env::temp_dir().join(format!("ibex-drive-read-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("disk.txt"), "disk").unwrap();
    fs::write(dir.join("embedded.txt"), "embedded").unwrap();
    fs::write(
        dir.join("check.mjs"),
        r#"
import fs from "node:fs";
import path from "node:path";
const name = process.cwd().slice(0, 2) + "disk.txt";
process.chdir(".");
console.log(fs.readFileSync(name, "utf8"), fs.statSync(name).size,
            fs.readFileSync(path.resolve(name), "utf8"));
"#,
    )
    .unwrap();
    let mount = dir.join("disk.txt").to_string_lossy().replace('\\', "/");
    let output = crate::compat::trusted(std::process::Command::new(env!("CARGO_BIN_EXE_ibex")))
        .current_dir(&dir)
        .args(["run", "--embed"])
        .arg(format!("embedded.txt={}", &mount[2..]))
        .arg("check.mjs")
        .output()
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "disk 4 embedded");
}

#[test]
fn windows_chdir_remembers_each_drive_until_snapshot_restore() {
    // Simulate two drives without changing the test process's working directory.
    let src = shim_test(
        r#"
let cwd = "C:\\work";
const host = {
  osInfo: () => ({ platform: "win32" }), getEnvPairs: () => [],
  getArgv: () => ["ibex"], pid: () => 1, isTty: () => false, ttySize: () => [80, 24],
  cwd: () => cwd, fsReadFileUtf8: p => p,
  chdir(dir) {
    if (dir === "F:\\missing") throw Error("missing");
    cwd = dir === "sub" ? cwd + "\\sub" : dir;
  }
};
const handle = init(host);
init(host, handle);
const { proc, modules } = handle._ctx;
const path = modules["node:path"];
const url = modules["node:url"];
proc.chdir("F:\\src");
proc.chdir("sub");
if (modules["node:fs"].readFileSync("f:file","utf8") !== "f:file") throw Error("expanded before VFS");
proc.chdir("C:\\work");
try { proc.chdir("F:\\missing"); } catch {}
if (path.resolve("F:file") !== "F:\\src\\sub\\file") throw Error(path.resolve("F:file"));
if (url.pathToFileURL("f:file").href !== "file:///f:/src/sub/file") throw Error("file URL");
const fs = modules["node:fs"];
if (fs.readFileSync("f:file", "utf8") !== "F:\\src\\sub\\file") throw Error("drive-relative read");
for (const p of ["file", "F:\\file", "\\\\server\\share\\file"]) {
  if (fs.readFileSync(p, "utf8") !== p) throw Error("changed " + p);
}
if (Object.keys(proc.env).includes("=F:")) throw Error("enumerable drive");
proc.chdir("f:next");
if (cwd !== "F:\\src\\sub\\next") throw Error("drive-relative chdir");
proc.chdir("C:\\work");
const watches = new Set();
host.signalWatch = (name, active) => active ? watches.add(name) : watches.delete(name);
proc.once("SIGINT", () => {});
proc.once("SIGBREAK", () => {});
proc.stdout.on("resize", () => {});
watches.clear();
handle.refreshRuntime();
for (const name of ["SIGINT","SIGBREAK","SIGWINCH"])
  if (!watches.has(name)) throw Error("missing restored watch " + name);
if (path.resolve("F:file") !== "F:\\file") throw Error("stale snapshot drive");
globalThis.__test_out = "ok";
"#,
    );
    let (out, code) = run_cli_js(&src, vec!["ibex".into()]);
    assert_eq!(code, 0);
    assert_eq!(out, "ok");
}

#[test]
fn standalone_path_modules_follow_the_host_and_explicit_flavor() {
    let src = shim_test(
        r#"
function eq(actual, expected) {
  if (actual !== expected) throw Error(JSON.stringify([actual, expected]));
}
function checkPaths(platform, cwd) {
  const ctx = { modules: {}, proc: { argv: [], env: { "=E:": "E:\\src" } },
                getOsInfo: () => ({ platform }) };
  init({ cwd: () => cwd }, { _ctx: ctx });
  const path = ctx.modules["node:path"];
  const win = ctx.modules["node:path/win32"];
  const posix = ctx.modules["node:path/posix"];
  eq(path, platform === "win32" ? win : posix);
  eq(path.win32, win);
  eq(path.posix, posix);
  eq(posix.join("a", "b"), "a/b");
  eq(posix.join("", "a", "", "b/", ""), "a/b/");
  eq(posix.join("a", "/b", "..", ".d"), "a/.d");
  eq(posix.normalize("a/b.js/"), "a/b.js/");
  eq(posix.normalize("//a/./b/../"), "/a/");
  eq(posix.resolve("x", "/abc/", "sub/"), "/abc/sub");
  eq(posix.resolve("x", "/abc", "../"), "/");
  eq(posix.resolve("/abc", ".hidden", "b"), "/abc/.hidden/b");
  eq(posix.basename("a\\b"), "a\\b");
  eq(win.sep, "\\");
  eq(win.delimiter, ";");
  eq(win.isAbsolute("C:foo"), false);
  eq(win.isAbsolute("C:/foo"), true);
  eq(win.isAbsolute("\\foo"), true);
  eq(win.normalize("C:/a\\..\\b/"), "C:\\b\\");
  eq(win.normalize("C:..\\file"), "C:..\\file");
  eq(win.normalize("a/../C:/file"), ".\\C:\\file");
  eq(win.resolve("\\\\?\\C:\\a", ".."), "\\\\?\\C:");
  eq(win.join("//server", "share", "..", "x"), "\\\\server\\share\\x");
  eq(win.join("/", "a", "b"), "\\a\\b");
  eq(win.resolve("D:\\a", "\\b", "c"), "D:\\b\\c");
  eq(win.relative("C:\\a\\B", "c:/A/other"), "..\\other");
  eq(win.relative("C:\\a", "D:\\b"), "D:\\b");
  eq(win.dirname("C:\\file"), "C:\\");
  eq(win.resolve("\\\\server\\share\\a", "\\x"), "\\\\server\\share\\x");
  eq(win.resolve("C:\\src", "D:foo", "C:file"), "C:\\src\\file");
  eq(win.parse("C:/work/main.ts").root, "C:/");
  eq(win.basename("C:\\a/file.ts", ".ts"), "file");
  eq(win.extname("a.b\\.env"), "");
  const parsed = win.parse("\\\\host\\share\\dir\\a.b.ts");
  eq(parsed.root, "\\\\host\\share\\");
  eq(parsed.name, "a.b");
  eq(win.format(parsed), "\\\\host\\share\\dir\\a.b.ts");
  eq(win.format({ dir: "C:\\src", name: "app", ext: "ts" }), "C:\\src\\app.ts");
  if (platform === "win32") {
    eq(ctx.pathResolve("E:file"), "E:\\src\\file");
    eq(ctx.pathDirname("C:\\data\\x"), "C:\\data");
    eq(path.resolve("..", "x"), "C:\\work\\x");
    eq(posix.resolve("x"), "/work/app/x");
  }
}
checkPaths("win32", "C:\\work\\app");
checkPaths("linux", "/work/app");
globalThis.__test_out = "ok";
"#
    );
    let (out, code) = run_cli_js(&src, vec!["ibex".into()]);
    assert_eq!(code, 0);
    assert_eq!(out, "ok");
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
const hashInput = Buffer.from("xabc!").subarray(1,4);
const incremental = crypto.createHash("sha256").update(hashInput);
assert.strictEqual(crypto.hash("sha256", hashInput), sha);
hashInput.fill(0);
assert.strictEqual(incremental.digest("hex"), sha);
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

const child = cp.spawn({ibex:?}, ["--allow-stdin", "-e", "import fs from 'node:fs'; process.stdout.write(fs.readFileSync(0));"]);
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
        ibex = env!("CARGO_BIN_EXE_ibex"),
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
#[cfg(feature = "crypto")]
fn standalone_crypto_random_bytes_and_uuid() {
    let src = r#"
const crypto = globalThis.__ibex_node_modules["node:crypto"];
const bytes = crypto.randomBytes(32);
if (crypto.randomBytes(0).length !== 0 || bytes.length !== 32) throw Error("wrong byte count");
if (crypto.timingSafeEqual(bytes, crypto.randomBytes(32))) throw Error("repeated random bytes");
const uuid = crypto.randomUUID();
if (!/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(uuid)) {
  throw Error("invalid UUID v4");
}
if (uuid === crypto.randomUUID()) throw Error("repeated UUID");
globalThis.__test_out = "ok";
"#;
    let (out, code) = run_cli_js(src, vec!["ibex".into()]);
    assert_eq!(code, 0);
    assert_eq!(out, "ok");
}

#[test]
#[cfg(feature = "crypto")]
fn standalone_crypto_respects_host_entropy_policy() {
    use ibex_vm::{HostCryptoRng, HostRng};

    let src = r#"
const crypto = globalThis.__ibex_node_modules["node:crypto"];
let bytes, uuid;
try { bytes = crypto.randomBytes(4).toString("hex"); } catch { bytes = "blocked"; }
try { uuid = crypto.randomUUID(); } catch { uuid = "blocked"; }
globalThis.__test_out = bytes + "|" + uuid;
"#;
    let run = |rng| run_cli_js_with_rng(src, vec!["ibex".into()], rng).0;
    assert_eq!(run(HostCryptoRng::Disabled), "blocked|blocked");
    let failing = HostRng::from_callbacks(
        || Err("no entropy".into()),
        |_| Err("no entropy".into()),
    );
    assert_eq!(run(HostCryptoRng::Custom(failing)), "blocked|blocked");
    let fixed = HostRng::from_next_u64(|| 0xabab_abab_abab_abab);
    assert_eq!(
        run(HostCryptoRng::Custom(fixed)),
        "abababab|abababab-abab-4bab-abab-abababababab"
    );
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
    vfs.insert_file("/custom/hello.txt", b"custom".to_vec());
    vfs.insert_file("/$ibex-other/hello.txt", b"other".to_vec());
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
    #[cfg(windows)]
    {
        let cwd = std::env::current_dir().unwrap();
        let other = if cwd.starts_with(r"C:\") { "D:" } else { "C:" };
        assert!(!embedded.vfs.exists(&format!(r"{other}\custom\hello.txt")));
        assert!(!embedded.vfs.exists(&format!(r"{other}\$ibex-other\hello.txt")));
        assert!(embedded.vfs.exists(&format!(r"{other}\$ibex")));
        for host_path in [
            r"assets\hello.txt",
            r"custom\hello.txt",
            r"\\host\share\custom\hello.txt",
            r"C:$ibex\assets\hello.txt",
            r"C:\assets\hello.txt",
            r"\\server\share\$ibex\assets\hello.txt",
            r"C:\$ibex-other\assets\hello.txt",
        ] {
            assert!(!embedded.vfs.exists(host_path));
        }
    }
    set_embedded_vfs(embedded.vfs);
    let fd_file = tmp.join("fd_test.bin");
    let src = format!(
        r#"
const fs = globalThis.__ibex_node_modules["node:fs"];
const zlib = globalThis.__ibex_node_modules["node:zlib"];
const readline = globalThis.__ibex_node_modules["node:readline"];
const {{ EventEmitter }} = globalThis.__ibex_node_modules["node:events"];

const path = globalThis.__ibex_node_modules["node:path"];
const vfsText = fs.readFileSync(path.join("/$ibex/assets", "hello.txt"), "utf8");
for (const makePath of [path.join, path.resolve]) {{
  const asset = makePath("/custom", "hello.txt");
  if (fs.readFileSync(asset, "utf8") !== "custom") throw Error("custom mount mismatch");
  if (fs.realpathSync(asset) !== "/custom/hello.txt") throw Error("unexpected asset path");
}}
const resolved = path.resolve("/$ibex/assets", "hello.txt");
if (fs.readFileSync(resolved, "utf8") !== vfsText) throw Error("resolved asset mismatch");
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
fn restricted_embedded_host_can_redraw_without_process_control() {
    use ibex_standalone::cli_host::{EmbeddedHostConfig, install_cli_host_embedded};
    use std::sync::{Arc, Mutex};

    let redraws = Arc::new(Mutex::new(Vec::new()));
    let sink = redraws.clone();
    let cfg = EmbeddedHostConfig {
        on_invalidate: Some(Arc::new(move |src| {
            sink.lock().unwrap().push(src.map(str::to_owned));
        })),
        ..EmbeddedHostConfig::default()
    };
    let js = r#"
        tui.invalidate("view");
        tui.invalidate();
        let denied = false;
        try { process.chdir("."); }
        catch (e) { denied = String(e).includes("ERR_ACCESS_DENIED: process.control"); }
        if (!denied) throw Error("expected process.control denial");
    "#;
    let ibc = compile_source(js, &CompileOptions::default()).unwrap();
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let _handle = install_cli_host_embedded(&mut vm, vec![], false, false, false, cfg).unwrap();
    assert!(ibex_standalone::capabilities::restricted());
    vm.run_module(ibc).unwrap();
    assert_eq!(*redraws.lock().unwrap(), [Some("view".to_owned()), None]);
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
    ibex_standalone::capabilities::allow_all().unwrap();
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
    assert_eq!(out, format!("a{}function", std::path::MAIN_SEPARATOR));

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
        r#"
import { basename, win32 } from "node:path";
import { join } from "node:path/win32";
import { sep } from "node:path/posix";
import { add } from "./math";
import { tag } from "./util";
import meta from "./meta.json";
import cjs from "./cjs.js";
if (join("C:/src", "a") !== "C:\\src\\a" || win32.sep !== "\\" || sep !== "/") {
    throw Error("wrong path flavor");
}
globalThis.__test_out = JSON.stringify({
    sum: add({ a: 20, b: cjs.twice(11) }), name: meta.name, base: basename("/x/y/z"), tag: tag("ibex")
});
"#,
    )
    .unwrap();

    let compiled =
        compile_entry(&multi, true, BundlerMode::Native, false).expect("multi-file native");
    assert_eq!(compiled.bundler_used, "native");
    assert_eq!(compiled.required_profile, StubProfile::Crypto);
    assert_eq!(compiled.module_count, 5);
    assert_eq!(
        compiled.used_node,
        ["node:crypto", "node:path", "node:path/posix", "node:path/win32"]
    );
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    ibex_standalone::capabilities::allow_all().unwrap();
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
    ibex_standalone::capabilities::allow_all().unwrap();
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
    let special_file = tmp.join(if cfg!(windows) {
        "Chapter #4 日本語 %20.md"
    } else {
        "Chapter #4 why? %20.md"
    });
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

// @ref LLP 0019.003#32-binary-data — preserve Node's permissive decoders,
// relative offsets and unsigned ordering on nonzero-offset byte views.
const encoded = Buffer.from([1,0xfb,0xff,2]).subarray(1);
expectEq("bounded hex", encoded.toString("hex",0,2), "fbff");
expectEq("bounded base64", encoded.toString("base64",0,2), "+/8=");
expectEq("bounded url", encoded.toString("base64url",0,2), "-_8");
const malformed = Buffer.from([0xef,0xbb,0xbf,0xf0,0x9f,0x92,0xa1,0xc0,0xe2,0x82]);
expectEq("BOM, surrogate pair, overlong, short", malformed.toString(), "\ufeff💡\ufffd\ufffd");
expectEq("truncated", malformed.toString("utf8",3,6), "\ufffd");
expectEq("latin length", Buffer.byteLength(String.fromCharCode(200,231)), 4);
expectEq("wide length", Buffer.byteLength("😃\ud800x\udc00"), 11);
expectEq("hex partial", Buffer.from("01fae","hex").toString("hex"), "01fa");
expectEq("hex stop", Buffer.from("ab0zff","hex").toString("hex"), "ab");
expectEq("base64 stop", Buffer.from("YQ==YQ==","base64").toString(), "a");
expectEq("base64 mixed", Buffer.from(" -! /8=AA","base64").toString("hex"), "fbff");
const range = Buffer.alloc(180,65).subarray(10,170);
range[70] = range[159] = 255;
const same = Buffer.from(range.toString("base64url"),"base64url");
expectEq("bulk equality", range.equals(same), true);
const pat = same.subarray(32,71);
expectEq("find", range.indexOf(pat,33), 121);
expectEq("rfind", range.lastIndexOf(pat,120), 32);
same[159] = 127;
expectEq("bulk compare", Buffer.compare(range,same), 1);
expectEq("range compare", same.compare(range,1,159,1,159), 0);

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
const windows = globalThis.__ibex_node_modules["node:os"].platform() === "win32";
for (const [input, href] of urlPairs) {{
  const p = windows ? "C:" + input.replaceAll("/", "\\") : input;
  const expectedHref = windows ? href.replace("file:///", "file:///C:/").replace("%5C", "/") : href;
  const u = url.pathToFileURL(p);
  expectEq("href:" + p, u.href, expectedHref);
  expectEq("rtObj:" + p, url.fileURLToPath(u), p);
  expectEq("rtStr:" + p, url.fileURLToPath(u.href), p);
}}
expectEq("localhostUrl", url.fileURLToPath(windows ? "file://localhost/C:/tmp/a" : "file://localhost/tmp/a"),
         windows ? "C:\\tmp\\a" : "/tmp/a");
let nonFileCode = "";
try {{ url.fileURLToPath("http://example.com/a"); }} catch (e) {{ nonFileCode = e.code; }}
expectEq("nonFileCode", nonFileCode, "ERR_INVALID_URL_SCHEME");
if (windows) {{
  expectEq("uncHost", url.fileURLToPath("file://otherhost/tmp/a"), "\\\\otherhost\\tmp\\a");
}} else {{
  let badHostCode = "";
  try {{ url.fileURLToPath("file://otherhost/tmp/a"); }} catch (e) {{ badHostCode = e.code; }}
  expectEq("badHostCode", badHostCode, "ERR_INVALID_FILE_URL_HOST");
}}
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

#[path = "standalone_integration/packaged.rs"]
mod packaged;

mod compat;
