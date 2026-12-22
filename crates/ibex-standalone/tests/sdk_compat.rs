#![cfg(all(feature = "builder", feature = "net"))]
//! Regression tests for the SDK-compatibility fixes uncovered against real
//! `@anthropic-ai/sdk`, `openai`, `@modelcontextprotocol/sdk`, and `zod`:
//! 1. Strict-mode CJS `module.exports = exports = ...` assignment (`ajv` pattern).
//! 2. Lazy dynamic `import()` subgraph containing unsupported `node:*` built-in
//!    compiles cleanly when unused, throws fail-closed if executed, while static
//!    imports of unsupported `node:*` built-ins still fail closed at compile time.
//! 3. `node:buffer` `isUtf8` / `isAscii` / `kMaxLength` / `constants` + `node:fs/promises` `open()`.
//! 4. `node:stream/web` `TextDecoderStream` / `TextEncoderStream` over `Ibex.serve` SSE.
//! 5. `globalThis.global === globalThis`, `PassThrough` piping, `child_process.spawn` `"spawn"` event.
//! 6. `process.exit(code)` while an `Ibex.serve` server is open exits cleanly with zero TLS panic.

use std::path::{Path, PathBuf};
use std::process::Command;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "ibex_sdk_compat_{tag}_{}_{}",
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

fn check_node_entry(entry: &Path, expected: &str) {
    let exe = entry.with_extension("packed");
    let build = crate::compat::trusted(Command::new(ibex_bin()))
        .args(["build", "--bundler", "native", "--stub", env!("CARGO_BIN_EXE_ibex-stub")])
        .arg(entry)
        .arg("-o")
        .arg(&exe)
        .output()
        .unwrap();
    assert!(build.status.success(), "{build:?}");
    let mut source = crate::compat::trusted(Command::new(ibex_bin()));
    source.arg(entry);
    for mut command in [source, Command::new(&exe)] {
        let out = command.env("IBEX_GC_STRESS", "1").output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(String::from_utf8(out.stdout).unwrap(), expected);
    }
}

// @ref LLP 0019.003#32-binary-data — keep offsets relative to each view through moving GC.
#[test]
fn node_buffers_round_trip_protocol_fields() {
    let dir = TempDir::new("binary");
    let entry = dir.path().join("fields.cjs");
    std::fs::write(
        &entry,
        r#"const assert = require("node:assert/strict");
const data = Buffer.alloc(12, 0x42), view = data.subarray(2, 10);
for (const order of ["BE", "LE"]) {
  for (let n = 1; n <= 6; n++) {
    const max = 2 ** (8 * n) - 1;
    assert.equal(view["writeUInt" + order](max, 1, n), n + 1);
    assert.equal(view["readUint" + order](1, n), max);
    const min = -(2 ** (8 * n - 1));
    view["writeInt" + order](min, 1, n);
    assert.equal(view["readInt" + order](1, n), min);
  }
  view["writeBigInt64" + order](-9223372036854775808n);
  assert.equal(view["readBigInt64" + order](), -9223372036854775808n);
  view["writeDouble" + order](-0);
  assert.ok(Object.is(view["readDouble" + order](), -0));
}
view.writeUInt16BE(1000);
view.writeUIntBE(0x010203040506, 2, 6);
assert.equal(data.toString("hex"), "424203e80102030405064242");
assert.throws(() => view.writeUIntBE(1, 3, 6), {code:"ERR_OUT_OF_RANGE"});
assert.throws(() => view.writeInt8(128), {code:"ERR_OUT_OF_RANGE"});
assert.throws(() => view.readUInt32LE("1"), {code:"ERR_INVALID_ARG_TYPE"});
// Node v26.7.0 wire fixture. A symmetric encoder/decoder bug must fail here.
const {serialize,deserialize} = require("node:v8");
const hex = "ff0f6f2201625c0a0200ff2201736302032622016e5a11030000000000000022056974656d73610349004902490446400203220473656c665e007b05";
const obj = {b:Buffer.from([0,255]),s:"☃",n:-3n,items:[1,,false]};
obj.self = obj;
assert.equal(serialize(obj).toString("hex"),hex);
const result = deserialize(Buffer.from("00"+hex,"hex").subarray(1));
assert.equal(result.self,result);
assert(Buffer.isBuffer(result.b) && result.b.equals(obj.b));
assert.equal(result.s,obj.s);
assert.equal(result.n,-3n);
assert(!(1 in result.items) && result.items[2] === false);
assert.throws(() => deserialize(Buffer.from("ff0f5e00","hex")));
assert.throws(() => serialize(() => {}));
console.log(view.readUInt16BE(), view.readUInt32LE(2));"#,
    )
    .unwrap();
    check_node_entry(&entry, "1000 67305985\n");
}

// @ref LLP 0019.003#4-scheduling — command wrappers combine streams, events and cancellation.
#[test]
fn node_async_iterators_release_subscriptions_and_timer_handles() {
    let dir = TempDir::new("async-events");
    let entry = dir.path().join("events.mjs");
    std::fs::write(
        &entry,
        r#"import assert from "node:assert/strict";
import {on,EventEmitter,getMaxListeners,setMaxListeners} from "node:events";
import {PassThrough,Writable} from "node:stream";
import {setTimeout,setInterval,scheduler} from "node:timers/promises";
import {aborted,callbackify} from "node:util";
const e = new EventEmitter(), ac = new AbortController(), {signal} = ac;
setMaxListeners(20,e,signal);
assert.equal(getMaxListeners(signal),20);
const invalid = {code:"ERR_INVALID_ARG_TYPE"};
await assert.rejects(setTimeout("1"),invalid);
await assert.rejects(setInterval(null).next(),invalid);
await assert.rejects(scheduler.wait(false),invalid);
const timeout = globalThis.setTimeout(()=>assert.fail(),"2000");
assert.equal(timeout._idleTimeout,2000);
globalThis.clearInterval(+timeout);
const once = await new Promise(resolve=>{
  globalThis.setInterval(function() { this._idleTimeout = -1; resolve(this); },1);
});
assert.equal(once._destroyed,true);
const p = on(e,"line",{signal}).next().catch(err=>err.code);
const sleep = setTimeout(10000,1,{signal}).catch(err=>err.code);
const stopped = aborted(signal,e);
ac.abort();
await stopped;
assert.equal(await p,"ABORT_ERR");
assert.equal(await sleep,"ABORT_ERR");
assert.equal(e.listenerCount("line"),0);
const pipe = new PassThrough({readableHighWaterMark:12,writableHighWaterMark:34});
assert(pipe.writable && pipe.writableHighWaterMark === 34 && pipe.readableHighWaterMark === 12);
assert.equal(typeof new Writable()._destroy,"function");
for await (const n of setInterval(1,42)) { pipe.end(String(n)); break; }
await scheduler.yield();
callbackify(async () => pipe.read().toString())((err,v) => console.log(err,v));"#,
    )
    .unwrap();
    check_node_entry(&entry, "null 42\n");
}

#[cfg(all(unix, feature = "crypto"))]
#[path = "sdk_compat/crypto.rs"]
mod crypto;

#[path = "sdk_compat/dgram.rs"]
mod dgram;

#[cfg(unix)]
#[path = "sdk_compat/dns.rs"]
mod dns;

#[cfg(feature = "sqlite")]
#[path = "sdk_compat/sqlite.rs"]
mod sqlite;

// @ref LLP 0019.003#51-duplex-tcp — the system resolver must stay live between VM turns.
#[cfg(unix)]
#[test]
fn node_system_resolver_in_both_hosts() {
    let dir = TempDir::new("dns");
    let entry = dir.path().join("resolver.mjs");
    std::fs::write(
        &entry,
        r#"import dns, {lookup, lookupService, ADDRCONFIG} from "node:dns";
import promises, {lookup as resolve, NOTFOUND} from "dns/promises";
import {promisify} from "node:util";
import {AsyncLocalStorage} from "node:async_hooks";
import assert from "node:assert/strict";
assert.equal(promises, dns.promises);
assert.equal(NOTFOUND, "ENOTFOUND");
assert.equal(dns.EOF, "EOF");
assert(ADDRCONFIG > 0);
assert.equal(promises.getDefaultResultOrder(), "verbatim");
dns.setDefaultResultOrder("ipv4first");
assert.equal(promises.getDefaultResultOrder(), "ipv4first");
assert.throws(() => dns.setDefaultResultOrder("bad"), {code:"ERR_INVALID_ARG_VALUE"});
assert.throws(() => lookup("x\0y", () => {}), {code:"ERR_INVALID_ARG_VALUE"});
assert.throws(() => resolve("localhost", {family:2}), {code:"ERR_INVALID_ARG_VALUE"});
assert.throws(() => lookup("127.0.0.1", {hints:-1}, () => {}), {code:"ERR_INVALID_ARG_VALUE"});
assert.throws(() => lookupService("127.0.0.1", -1, () => {}), {code:"ERR_SOCKET_BAD_PORT"});
const store = new AsyncLocalStorage();
let sync = true;
let ticks = 0;
lookup("::1", {all:true}, (err, list) => {
  assert(!sync && !err);
  assert.deepEqual(list, [{address:"::1",family:6}]);
  ticks++;
});
sync = false;
function run(key) {
  return store.run(key, () => new Promise((done, fail) => {
    lookup("localhost", 4, (err, address, family) => {
      if (err) return fail(err);
      assert.equal(store.getStore(), key);
      assert.equal(address, "127.0.0.1");
      assert.equal(family, 4);
      done();
    });
  }));
}
async function main() {
  await Promise.all([run("a"),run("b")]);
  assert.equal(ticks, 1);
  const first = (await resolve("localhost", {all:true}))[0];
  assert.deepEqual(first, {address:"127.0.0.1",family:4});
  assert.deepEqual(await promisify(lookup)("localhost", 4), first);
  const other = await resolve("localhost", {all:true,order:"ipv6first"});
  if (other.some(x => x.family === 6)) assert.equal(other[0].family, 6);
  const result = await promisify(lookupService)("127.0.0.1", 80);
  assert(result.hostname && result.service);
  const bad = "x".repeat(300);
  try { await resolve(bad); throw new Error("expected lookup failure"); }
  catch(e) {
    assert.equal(e.code,"EINVAL");
    assert.equal(e.errno,-22);
    assert.equal(e.syscall,"getaddrinfo");
    assert.equal(e.hostname,bad);
  }
  console.log("lookup ok");
}
main().catch(err => { console.error(err.stack); process.exitCode = 1; });"#,
    )
    .unwrap();
    check_node_entry(&entry, "lookup ok\n");
}

// @ref LLP 0019.003#6-source-loader — entry metadata needs no dynamic module load.
#[test]
fn node_closed_main_is_the_entry_record_only_for_commonjs() {
    let dir = TempDir::new("closed_main");
    std::fs::write(
        dir.path().join("other.cjs"),
        r#"class Capture { entry = require.main; }
const other = new Capture();
console.log(other.entry === require.main, require.main === module);
module.exports = () => require.main;"#,
    )
    .unwrap();
    let cjs = dir.path().join("entry.cjs");
    std::fs::write(
        &cjs,
        r#"exports.code = "live";
const other = require("./other.cjs");
console.log(require.main === module, other() === module, other().exports.code,
    ((require) => require.main)({main:7}));"#,
    )
    .unwrap();
    check_node_entry(&cjs, "true false\ntrue true live 7\n");
    let esm = dir.path().join("entry.mjs");
    std::fs::write(&esm, r#"import other from "./other.cjs"; console.log(other() === undefined);"#)
        .unwrap();
    check_node_entry(&esm, "true false\ntrue\n");
    for text in ["require(process.argv[2]);", "const load = require;", "require.main = 123;"] {
        std::fs::write(&cjs, text).unwrap();
        let build = crate::compat::trusted(Command::new(ibex_bin()))
            .args(["build", "--bundler", "native", "--stub", env!("CARGO_BIN_EXE_ibex-stub")])
            .arg(&cjs)
            .arg("-o")
            .arg(dir.path().join("bad"))
            .output()
            .unwrap();
        assert!(!build.status.success(), "{text}: {build:?}");
        assert!(String::from_utf8_lossy(&build.stderr).contains("dynamic require"), "{build:?}");
    }
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — preserve the OS launch name
// and take each child's environment from its parent VM.
#[cfg(unix)]
#[test]
fn node_process_identity_and_child_environment() {
    let dir = TempDir::new("process");
    let entry = dir.path().join("process.cjs");
    std::fs::write(
        &entry,
        r#"const assert = require("node:assert/strict");
const {spawnSync, spawn} = require("node:child_process");
assert.equal(process.version, "v" + process.versions.node);
assert.equal(process.versions.node, "26.7.0");
assert.equal(process.release.name, "ibex");
assert(process.versions.ibex);
assert.equal(process.argv[0], process.execPath);
if (process.argv[2] === "child") {
  console.log(process.argv0, String(process.ppid) === process.argv[3], process.env.IBEX_CHILD_TEST);
} else {
  process.env.IBEX_CHILD_TEST = 42;
  assert.equal(process.env.IBEX_CHILD_TEST, "42");
  const copy = structuredClone([process.env,process.env]);
  assert.equal(copy[0],copy[1]);
  assert.throws(() => structuredClone(new Proxy({}, {})));
  assert.throws(() => structuredClone(new Proxy(process.env, {})));
  const args = process.execPath === process.argv[1] ? [] : ["--allow-all",process.argv[1]];
  args.push("child",String(process.pid));
  const child = spawnSync(process.execPath,args,{argv0:"alias",encoding:"utf8"});
  assert.equal(child.status,0);
  assert.equal(child.stderr,"");
  process.stdout.write(child.stdout);
  delete process.env.IBEX_CHILD_TEST;
  assert.equal(copy[1].IBEX_CHILD_TEST, "42");
  const second = spawn(process.execPath,args,{argv0:"second"});
  second.stdout.on("data", data => process.stdout.write(data));
  second.stderr.on("data", data => process.stderr.write(data));
}"#,
    )
    .unwrap();
    check_node_entry(&entry, "alias true 42\nsecond true undefined\n");
}

// @ref LLP 0019.003#44-child-processes — a blocked pipe cannot stall the JS event loop.
#[cfg(unix)]
#[test]
fn node_child_pipe_backpressure_and_async_context() {
    let dir = TempDir::new("pipes");
    let entry = dir.path().join("pipes.cjs");
    std::fs::write(
        &entry,
        r#"const assert = require("node:assert/strict");
const {spawn, spawnSync, ChildProcess} = require("node:child_process");
const fs = require("node:fs");
const {AsyncLocalStorage} = require("node:async_hooks");
const store = new AsyncLocalStorage();
const first = new Uint8Array(new Uint16Array([1]).buffer)[0];
assert.equal(require("node:os").endianness(), first ? "LE" : "BE");
const bytes = Buffer.alloc(512 * 1024, 0x5a);
const sync = spawnSync("/bin/cat", [], {input:bytes.subarray(1), stdio:["pipe","pipe","ignore"]});
assert.equal(sync.status, 0);
assert.equal(sync.stderr, null);
assert.equal(sync.stdout, sync.output[1]);
assert(sync.stdout.equals(bytes.subarray(1)));

// The child can only consume stdin after a timer has run in the parent.
// Bound the wait so a blocking implementation will fail instead of hanging.
const gate = process.argv[1] + ".ready";
const wait = 'n=0; until test -f "$1"; do n=$((n+1)); test $n -lt 150 || exit 7; sleep 0.02; done; ';
const child = store.run("spawn", () => spawn("/bin/sh", ["-c", wait + "exec /bin/cat", "sh", gate],
  {stdio:["pipe","pipe","inherit"]}));
assert(child instanceof ChildProcess);
assert.equal(child.stderr, null);
assert.equal(child.stdin, child.stdio[0]);
let sent = false, drained = false, ended = false, spawned = false, exited = false;
const chunks = [];
child.on("spawn", () => { spawned = true; });
child.stdout.on("data", b => {
  assert(spawned && Buffer.isBuffer(b));
  assert.equal(store.getStore(), "spawn");
  chunks.push(b);
});
child.stdout.on("end", () => { ended = true; });
child.stdin.on("drain", () => { drained = true; child.stdin.end("!"); });
setTimeout(() => fs.writeFileSync(gate, ""), 15);
store.run("write", () => {
  assert.equal(child.stdin.write(bytes, err => {
    assert.ifError(err);
    assert.equal(store.getStore(), "write");
    sent = true;
  }), false);
});
child.on("exit", code => { assert.equal(code, 0); exited = true; });
child.on("close", (code, signal) => {
  assert.equal(code, 0);
  assert.equal(signal, null);
  assert(sent && drained && ended && exited);
  assert(Buffer.concat(chunks).equals(Buffer.concat([bytes, Buffer.from("!")])));
  fs.unlinkSync(gate);
  console.log("pipes ok");
});"#,
    )
    .unwrap();
    check_node_entry(&entry, "pipes ok\n");
}

// @ref LLP 0019.003#44-child-processes — keep the process and each pipe independent.
#[cfg(unix)]
#[test]
fn node_child_lifetimes_and_errors() {
    let dir = TempDir::new("child");
    let entry = dir.path().join("child.cjs");
    std::fs::write(
        &entry,
        r#"const assert = require("node:assert/strict");
const {spawn, spawnSync} = require("node:child_process");
const fs = require("node:fs");
const {getSystemErrorName, debuglog} = require("node:util");
assert.equal(typeof debuglog("ibex").enabled, "boolean");
const missing = process.argv[1] + ".missing";
const bad = spawnSync(missing, ["arg"]);
assert.equal(bad.status, null);
assert.equal(bad.pid, 0);
assert.equal(getSystemErrorName(bad.error.errno), "ENOENT");
const fail = spawn(missing, ["arg"]);
const events = [];
fail.on("spawn", () => events.push("spawn"));
fail.on("exit", () => events.push("exit"));
fail.on("error", e => {
  assert.equal(e.syscall, "spawn " + missing);
  assert.deepEqual(e.spawnargs, ["arg"]);
  events.push(e.code);
});
fail.on("close", code => {
  assert.equal(code, bad.error.errno);
  assert.deepEqual(events, ["ENOENT"]);
  // A grandchild holds stdout open until the parent observes exit.
  const gate = process.argv[1] + ".exit";
  const cmd = '(n=0; until test -f "$1"; do n=$((n+1)); test $n -lt 150 || exit 7; sleep 0.02; done; echo tail) & exit 4';
  const ch = spawn("/bin/sh", ["-c", cmd, "sh", gate], {stdio:["ignore","pipe","ignore"]});
  let data = "";
  ch.stdout.setEncoding("utf8").on("data", b => { data += b; });
  ch.on("exit", code => {
    assert.equal(code, 4);
    assert.equal(data, "");
    fs.writeFileSync(gate, "");
  });
  ch.on("close", code => {
    assert.equal(code, 4);
    assert.equal(data, "tail\n");
    fs.unlinkSync(gate);
    const sleeper = spawn("/bin/sleep", ["3"]);
    sleeper.unref();
    for (const s of sleeper.stdio) assert.equal(s.unref(), s);
    process.once("beforeExit", () => {
      assert.equal(sleeper.exitCode, null);
      sleeper.ref();
      for (const s of sleeper.stdio) s.ref();
      assert(sleeper.kill());
      assert(sleeper.killed);
    });
    sleeper.on("close", (code, signal) => {
      assert.equal(code, null);
      assert.equal(signal, "SIGTERM");
      console.log("lifetime ok");
    });
  });
});"#,
    )
    .unwrap();
    check_node_entry(&entry, "lifetime ok\n");
}

// @ref LLP 0019.003#31-paths — path dialect identity and UTF-16 normalization.
#[test]
fn node_paths_and_unicode_are_available_in_both_hosts() {
    let dir = TempDir::new("paths");
    let entry = dir.path().join("path.mjs");
    std::fs::write(
        &entry,
        r#"import {posix,win32} from 'node:path';
import win,{normalize,relative,parse,format,matchesGlob} from 'path/win32';
import unix from 'path/posix';
import assert from 'node:assert/strict';
assert.equal(win32,win);
assert.equal(win.posix,unix);
assert.equal(posix.win32,win);
assert.equal(normalize('C:/a/../b/'), 'C:\\b\\');
assert.equal(win.join('//host/share','a','../b'),'\\\\host\\share\\b');
assert.equal(relative('c:/X/Y','C:/x/z'),'..\\z');
assert.equal(format(parse('c:\\src\\a.js')),'c:\\src\\a.js');
assert.equal(win.toNamespacedPath('C:/dir'),'\\\\?\\C:\\dir');
assert(matchesGlob('src\\lib\\a.js','src/**/[a-z].js'));
assert(!posix.matchesGlob('src\\lib\\a.js','src/**/[a-z].js'));
assert.equal(posix.resolve('/tmp','../file'),'/file');
assert.equal(posix.dirname('//foo'),'//');
assert.equal(posix.extname('..'),'');
const s = '\ud800e\u0301\udfff\uFB01';
assert.equal(s.normalize(),'\ud800é\udfff\uFB01');
assert.equal(s.normalize('NFKD'),'\ud800e\u0301\udffffi');
assert.equal('é'.normalize('NFD'),'e\u0301');
assert.equal('①'.normalize('NFKC'),'1');
assert.throws(()=>'a'.normalize('bad'), RangeError);
assert.throws(()=>String.prototype.normalize.call(null), TypeError);
assert.equal(RegExp.escape("foo/a.b-[x]"),"\\x66oo\\/a\\.b\\x2d\\[x\\]");
assert.equal(RegExp.escape("1 \n\t\u00a0\u2028"),"\\x31\\x20\\n\\t\\xa0\\u2028");
assert.equal(RegExp.escape("\ud800😀\udfff"),"\\ud800😀\\udfff");
assert.throws(()=>RegExp.escape({toString(){throw Error()}}),TypeError);
assert.throws(()=>new RegExp.escape("a"),TypeError);
const calls=[];
function arg(value) { return {toString() { calls.push(value); return value; }}; }
assert.equal(String.prototype.normalize.call(arg('é'),arg('NFD')),'e\u0301');
console.log(calls.join('/'));"#,
    )
    .unwrap();
    check_node_entry(&entry, "é/NFD\n");
}

#[test]
fn strict_cjs_exports_reassignment_and_lazy_dynamic_unsupported_builtin() {
    let tmp = TempDir::new("cjs_and_dyn");

    // 1. Strict CJS module matching `ajv/dist/ajv.js` (`"use strict"; module.exports = exports = Fn;`)
    std::fs::write(
        tmp.path().join("ajv_like.cjs"),
        r#""use strict";
Object.defineProperty(exports, "__esModule", { value: true });
function Validator(x) { return x * 2; }
exports.Validator = Validator;
module.exports = exports = Validator;
exports.default = Validator;
"#,
    )
    .unwrap();

    // 2. The source runner now provides vm. Exercise a still-unsupported built-in.
    std::fs::write(
        tmp.path().join("optional_inspector.mjs"),
        r#"import { Session } from "node:inspector";
export function makeSession() { return new Session(); }
"#,
    )
    .unwrap();

    // 3. Entry imports both: uses CJS Validator, keeps dynamic import unreachable unless `trigger` is true
    let entry = tmp.path().join("entry.ts");
    std::fs::write(
        &entry,
        r#"
import Validator from "./ajv_like.cjs";
const trigger = process.env.TRIGGER_DYN === "1";
let dynRejected = false;
if (trigger) {
  try {
    await import("./optional_inspector.mjs");
  } catch (e: any) {
    dynRejected = String(e?.message || e).includes("node:inspector");
  }
}
console.log(JSON.stringify({ val: Validator(21), dynRejected }));
"#,
    )
    .unwrap();

    // Unreached dynamic import succeeds cleanly under `--bundler native`
    let out1 = crate::compat::trusted(Command::new(ibex_bin()))
        .args(["run", "--bundler", "native", entry.to_str().unwrap()])
        .output()
        .expect("ibex run native");
    assert!(
        out1.status.success(),
        "unreached lazy dynamic import failed: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out1.stdout).trim(),
        r#"{"val":42,"dynRejected":false}"#
    );

    // Executing the dynamic import rejects fail-closed with the unsupported built-in message
    let out2 = crate::compat::trusted(Command::new(ibex_bin()))
        .env("TRIGGER_DYN", "1")
        .args(["run", "--bundler", "native", entry.to_str().unwrap()])
        .output()
        .expect("ibex run native trigger");
    assert!(
        out2.status.success(),
        "triggered lazy dynamic import crashed: {}",
        String::from_utf8_lossy(&out2.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out2.stdout).trim(),
        r#"{"val":42,"dynRejected":true}"#
    );

    // Static import of unsupported `node:inspector` MUST still fail closed at compile time!
    let bad_entry = tmp.path().join("static_bad.ts");
    std::fs::write(
        &bad_entry,
        "import { Session } from 'node:inspector';\nconsole.log(Session);\n",
    )
    .unwrap();
    let out_bad = crate::compat::trusted(Command::new(ibex_bin()))
        .args(["run", "--bundler", "native", bad_entry.to_str().unwrap()])
        .output()
        .expect("ibex run static bad");
    assert!(
        !out_bad.status.success(),
        "static unsupported built-in must fail closed at compile time"
    );
    let err_bad = String::from_utf8_lossy(&out_bad.stderr);
    assert!(
        err_bad.contains("node:inspector") && err_bad.contains("LLP 0019"),
        "unexpected error: {err_bad}"
    );
}

#[test]
fn sdk_shims_buffer_fs_open_stream_web_spawn_and_exit_with_live_server() {
    let tmp = TempDir::new("shims");
    let scratch_file = tmp.path().join("handle.txt");
    let entry = tmp.path().join("shims.ts");
    std::fs::write(
        &entry,
        format!(
            r#"
import {{ Buffer, isUtf8, isAscii, kMaxLength, constants }} from "node:buffer";
import {{ open }} from "node:fs/promises";
import {{ TextDecoderStream, TextEncoderStream }} from "node:stream/web";
import {{ PassThrough }} from "node:stream";
import {{ spawn }} from "node:child_process";

// 1. node:buffer additions
const utf8Ok = isUtf8(Buffer.from("hello 🚀")) && !isUtf8(new Uint8Array([0xff, 0xfe]));
const asciiOk = isAscii(Buffer.from("hello")) && !isAscii(Buffer.from("café"));
const constsOk = kMaxLength === constants.MAX_LENGTH && kMaxLength > 0;

// 2. node:fs/promises open() FileHandle
const path = {scratch_path:?};
const fhW = await open(path, "w");
await fhW.writeFile("ibex-handle-ok");
await fhW.close();
const fhR = await open(path, "r");
const st = await fhR.stat();
const buf = Buffer.alloc(4);
const {{ bytesRead }} = await fhR.read(buf, 0, 4, 0);
const full = await fhR.readFile("utf8");
await fhR.close();

// 3. global alias + PassThrough forwarding
const globalOk = (global as any) === globalThis;
const pt = new PassThrough();
let ptSeen = "";
pt.on("data", (c: any) => {{ ptSeen += String(c); }});
pt.write("pass-");
pt.end("through");

// 4. child_process.spawn emits "spawn" event
const child = spawn(process.execPath, ["-e", "console.log('child-ok')"]);
let gotSpawn = false;
let childOut = "";
await new Promise<void>((resolve, reject) => {{
  child.on("spawn", () => {{ gotSpawn = true; }});
  child.on("error", reject);
  child.stdout.on("data", (d: any) => {{ childOut += String(d); }});
  child.on("close", () => resolve());
}});

// 5. TextDecoderStream + TextEncoderStream over Ibex.serve SSE
const srv = Ibex.serve({{
  port: 0,
  hostname: "127.0.0.1",
  fetch() {{
    const src = new ReadableStream({{
      start(c) {{
        c.enqueue("data: one\n\n");
        c.enqueue("data: two\n\n");
        c.close();
      }},
    }});
    return new Response(src.pipeThrough(new TextEncoderStream()), {{
      headers: {{ "content-type": "text/event-stream" }},
    }});
  }},
}});
const res = await fetch(srv.url);
const r = res.body!.pipeThrough(new TextDecoderStream()).getReader();
let sseText = "";
while (true) {{
  const {{ value, done }} = await r.read();
  if (done) break;
  sseText += value;
}}

console.log(JSON.stringify({{
  utf8Ok,
  asciiOk,
  constsOk,
  fsSize: st.size,
  bytesRead,
  prefix: buf.toString("utf8"),
  full,
  globalOk,
  ptSeen,
  gotSpawn,
  childOut: childOut.trim(),
  sseOk: sseText === "data: one\n\ndata: two\n\n",
}}));

// 6. Calling process.exit(0) with live Ibex.serve open must NOT panic during TLS drop!
process.exit(0);
"#,
            scratch_path = scratch_file.to_string_lossy()
        ),
    )
    .unwrap();

    let out = crate::compat::trusted(Command::new(ibex_bin()))
        .args(["run", "--bundler", "native", entry.to_str().unwrap()])
        .output()
        .expect("ibex run shims");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "shims test failed (code {:?}): stdout={stdout} stderr={stderr}",
        out.status.code()
    );
    assert!(
        !stderr.contains("AccessError") && !stderr.contains("panicked"),
        "process.exit with live HTTP server must not panic: {stderr}"
    );
    assert_eq!(
        stdout.trim(),
        r#"{"utf8Ok":true,"asciiOk":true,"constsOk":true,"fsSize":14,"bytesRead":4,"prefix":"ibex","full":"ibex-handle-ok","globalOk":true,"ptSeen":"pass-through","gotSpawn":true,"childOut":"child-ok","sseOk":true}"#
    );
}

#[test]
fn http_keep_alive_pool_reuses_single_tcp_connection_and_handles_peer_close() {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use std::thread;

    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind test server");
    let port = listener.local_addr().unwrap().port();
    let accepts = Arc::new(AtomicUsize::new(0));
    let accepts_srv = accepts.clone();

    // Serve multiple keep-alive requests on one connection; close on `/close`.
    let srv_thread = thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            let conn_idx = accepts_srv.fetch_add(1, Ordering::SeqCst) + 1;
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            loop {
                let mut req_line = String::new();
                match reader.read_line(&mut req_line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                loop {
                    let mut h = String::new();
                    match reader.read_line(&mut h) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            if h == "\r\n" || h == "\n" {
                                break;
                            }
                        }
                    }
                }
                let path = req_line.split_whitespace().nth(1).unwrap_or("/");
                let close = path == "/close" || path == "/done";
                let body = format!("{{\"conn\":{conn_idx},\"path\":\"{path}\"}}");
                let conn_hdr = if close { "close" } else { "keep-alive" };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: {conn_hdr}\r\n\r\n{body}",
                    body.len()
                );
                if stream.write_all(resp.as_bytes()).is_err() {
                    break;
                }
                if close {
                    break;
                }
            }
            if req_line_was_done(accepts_srv.load(Ordering::SeqCst)) {
                break;
            }
        }
    });

    fn req_line_was_done(n: usize) -> bool {
        n >= 2
    }

    let tmp = TempDir::new("keepalive");
    let entry = tmp.path().join("ka.ts");
    std::fs::write(
        &entry,
        format!(
            r#"
const base = "http://127.0.0.1:{port}";
const conns: number[] = [];
for (let i = 0; i < 4; i++) {{
  const r = await fetch(`${{base}}/req-${{i}}`);
  const d = await r.json();
  conns.push(d.conn);
}}
// Ask server to close the keep-alive socket, then verify next request transparently redials
const rClose = await fetch(`${{base}}/close`);
const dClose = await rClose.json();
const rAfter = await fetch(`${{base}}/done`);
const dAfter = await rAfter.json();
console.log(JSON.stringify({{ conns, closeConn: dClose.conn, afterConn: dAfter.conn }}));
"#
        ),
    )
    .unwrap();

    let out = crate::compat::trusted(Command::new(ibex_bin()))
        .args(["run", "--bundler", "native", entry.to_str().unwrap()])
        .output()
        .expect("ibex run keepalive");
    let _ = srv_thread.join();
    assert!(
        out.status.success(),
        "keepalive test failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        r#"{"conns":[1,1,1,1],"closeConn":1,"afterConn":2}"#
    );
    assert_eq!(
        accepts.load(Ordering::SeqCst),
        2,
        "expected 5 keep-alive requests on conn #1 and 1 fresh dial on conn #2"
    );
}

#[cfg(unix)]
#[test]
fn sigwinch_updates_tty_and_emits_stdout_resize_without_terminating() {
    let tmp = TempDir::new("sigwinch");
    let entry = tmp.path().join("resize.ts");
    std::fs::write(
        &entry,
        r#"
import { spawnSync } from "node:child_process";

let resizeEvents = 0;
let winchEvents = 0;
let winSize: number[] = [];

process.stdout.on("resize", () => {
  resizeEvents++;
  winSize = process.stdout.getWindowSize();
});
process.on("SIGWINCH", () => {
  winchEvents++;
});

// Send SIGWINCH to ourselves via /bin/kill; must NOT terminate the process.
setTimeout(() => {
  spawnSync("/bin/kill", ["-WINCH", String(process.pid)]);
}, 20);

setTimeout(() => {
  console.log(JSON.stringify({
    resizeEvents,
    winchEvents,
    hasWinSize: winSize.length === 2 && winSize[0] > 0 && winSize[1] > 0,
  }));
}, 120);
"#,
    )
    .unwrap();

    let out = crate::compat::trusted(Command::new(ibex_bin()))
        .args(["run", "--bundler", "native", entry.to_str().unwrap()])
        .output()
        .expect("ibex run sigwinch");
    assert!(
        out.status.success(),
        "sigwinch test failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        r#"{"resizeEvents":1,"winchEvents":1,"hasWinSize":true}"#
    );
}

#[test]
fn coding_agent_dogfood_example_passes_self_test() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let example = manifest_dir.join("../../examples/coding-agent-dogfood.ts");
    let out = crate::compat::trusted(Command::new(ibex_bin()))
        .args([
            "run",
            "--bundler",
            "native",
            example.to_str().unwrap(),
            "--",
            "--self-test",
        ])
        .output()
        .expect("ibex run dogfood");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "dogfood example failed: stdout={stdout} stderr={stderr}"
    );
    assert!(
        stdout.contains("\"ok\":true")
            && stdout.contains("\"turns\":2")
            && stdout.contains("\"toolExecs\":2")
            && stdout.contains("\"dbTurns\":3"),
        "unexpected dogfood output: {stdout}"
    );
}

#[test]
fn unicode_default_ignorable_code_point_regexp_and_large_bundle_auto_aot_guard() {
    let tmp = TempDir::new("llp0027");

    // 1. `\p{Default_Ignorable_Code_Point}` / `\p{DI}` / `\P{DI}`
    let re_script = tmp.path().join("di.ts");
    std::fs::write(
        &re_script,
        r#"
const re = /^\p{Default_Ignorable_Code_Point}$/u;
const shortRe = /^\p{DI}$/u;
const negRe = /^\P{Default_Ignorable_Code_Point}$/u;
console.log(JSON.stringify({
  zwsp: re.test("\u200b"),
  shy: re.test("\u00ad"),
  bom: shortRe.test("\ufeff"),
  vs16: re.test("\ufe0f"),
  tagChar: re.test("\u{e0001}"),
  asciiA: re.test("A"),
  space: re.test(" "),
  negA: negRe.test("A"),
  negZwsp: negRe.test("\u200b"),
}));
"#,
    )
    .unwrap();
    let out = crate::compat::trusted(Command::new(ibex_bin()))
        .args(["run", "--bundler", "native", re_script.to_str().unwrap()])
        .output()
        .expect("ibex run di.ts");
    assert!(
        out.status.success(),
        "Default_Ignorable_Code_Point test failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        r#"{"zwsp":true,"shy":true,"bom":true,"vs16":true,"tagChar":true,"asciiA":false,"space":false,"negA":true,"negZwsp":false}"#
    );

    // 2. Large-bundle (>256 functions) bare `--aot` automatically enables selective AOT guard
    //    instead of compiling all cold functions into one giant TU.
    let bin = ibex_bin();
    let target_dir = bin.parent().and_then(|p| p.parent());
    if let Some(td) = target_dir {
        let aot_rt = [
            td.join("release-size").join("libibex_standalone_aot_rt-cli.a"),
            td.join("release-size").join("libibex_standalone_aot_rt.a"),
            td.join("release").join("libibex_standalone_aot_rt.a"),
        ]
        .into_iter()
        .find(|p| p.is_file());
        if let Some(rt) = aot_rt {
            let mut src = String::new();
            for i in 0..270 {
                src.push_str(&format!("function f{i}(x: number) {{ return x + {i}; }}\n"));
            }
            src.push_str("function hotSum(n: number) { let s = 0; for (let i = 0; i < n; i++) s += i; return s; }\n");
            src.push_str("console.log(JSON.stringify({ sum: hotSum(100), sample: f269(1) }));\n");
            let big = tmp.path().join("big_bundle.ts");
            let out_bin = tmp.path().join("big_bundle_aot");
            std::fs::write(&big, src).unwrap();

            let build = crate::compat::trusted(Command::new(&bin))
                .args([
                    "build",
                    "--bundler",
                    "native",
                    "--aot",
                    "--aot-rt",
                    rt.to_str().unwrap(),
                    big.to_str().unwrap(),
                    "-o",
                    out_bin.to_str().unwrap(),
                ])
                .output()
                .expect("ibex build --aot big_bundle");
            let b_err = String::from_utf8_lossy(&build.stderr);
            assert!(
                build.status.success(),
                "bare --aot large bundle failed: {b_err}"
            );
            assert!(
                b_err.contains("enabling selective AOT"),
                "expected large-bundle selective AOT notice, got stderr: {b_err}"
            );
            let run = Command::new(&out_bin).output().expect("run big_bundle_aot");
            assert!(run.status.success(), "run failed: {}", String::from_utf8_lossy(&run.stderr));
            assert_eq!(
                String::from_utf8_lossy(&run.stdout).trim(),
                r#"{"sum":4950,"sample":270}"#
            );
        }
    }
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — npm sizes its cache before loading a tree.
#[test]
fn node_package_heap_budget_and_class_extension() {
    let dir = TempDir::new("heap");
    let entry = dir.path().join("heap.mjs");
    std::fs::write(
        &entry,
        r#"import {getHeapStatistics} from "node:v8";
import assert from "node:assert/strict";
assert.equal(Object.prototype.toString.call(process),"[object process]");
const stats = getHeapStatistics();
assert(stats.used_heap_size > 0);
assert(stats.external_memory >= 0);
assert.equal(stats.used_heap_size + stats.total_available_size, stats.heap_size_limit);
assert(process.memoryUsage().heapUsed > 0);
assert.equal(process.memoryUsage().heapTotal, stats.heap_size_limit);
if (process.platform === "darwin" || process.platform === "linux") assert(process.memoryUsage.rss() > 0);
assert.equal(process.versions.v8, undefined);
class Fetcher {}
class Registry extends Fetcher {}
assert(Object.isFrozen(Function.prototype));
assert(Object.isExtensible(Fetcher));
Fetcher.get = () => new Registry();
assert(Fetcher.get() instanceof Fetcher);
assert.equal(Registry.get, Fetcher.get);
const key = Symbol();
const a = Buffer.from([1,2]), b = Buffer.from(a);
a.extra = 1;
assert.notDeepEqual(a,b);
b.extra = 1;
b[key] = 2;
assert.notDeepEqual(a,b);
a[key] = 2;
assert.deepEqual(a,b);
console.log("heap ok");
"#,
    )
    .unwrap();
    check_node_entry(&entry, "heap ok\n");
}

// @ref LLP 0019.003#53-http2-client — check the wire settings and compressed response helpers.
#[cfg(feature = "zlib")]
#[test]
fn http2_settings_and_unzip_are_shared_across_module_spellings() {
    let dir = TempDir::new("http2_settings");
    let entry = dir.path().join("settings.mjs");
    std::fs::write(
        &entry,
        r#"import http2, {constants, getPackedSettings, getUnpackedSettings} from "http2";
import {constants as flags, gzipSync, deflateSync, unzipSync, createUnzip} from "node:zlib";
import assert from "node:assert/strict";
import {createRequire} from "node:module";
assert.equal(createRequire(import.meta.url)("node:http2"), http2);
assert.equal(constants.HTTP_STATUS_TOO_MANY_REQUESTS, 429);
assert.equal(constants.HTTP2_HEADER_CONTENT_TYPE, "content-type");
assert.equal(flags.Z_SYNC_FLUSH, 2);
const packed = getPackedSettings({enablePush:false,initialWindowSize:32768,customSettings:{300:4}});
assert.equal(packed.toString("hex"),"000200000000000400008000012c00000004");
assert.equal(getUnpackedSettings(packed).customSettings[300], 4);
assert.throws(() => getPackedSettings({maxFrameSize:4}), {code:"ERR_HTTP2_INVALID_SETTING_VALUE"});
assert.throws(() => getUnpackedSettings(packed.slice(1)), {code:"ERR_HTTP2_INVALID_PACKED_SETTINGS_LENGTH"});
assert.throws(() => http2.connect("https://localhost",{rejectUnauthorized:false}), {code:"ERR_NOT_IMPLEMENTED"});
const compressed = Buffer.concat([gzipSync("one"), gzipSync("two")]);
assert.equal(unzipSync(compressed).toString(), "onetwo");
assert.equal(unzipSync(deflateSync("hello")).toString(), "hello");
const stream = createUnzip();
stream.on("data", b => console.log(b.toString()));
stream.write(compressed.slice(0, 1));
stream.end(compressed.slice(1));
"#,
    )
    .unwrap();
    check_node_entry(&entry, "onetwo\n");
}

#[path = "sdk_compat/messages.rs"]
mod messages;

#[cfg(any(unix, feature = "workers"))]
fn check_source(name: &str, source: &str, expected: &str) {
    let dir = TempDir::new("source");
    let file = dir.path().join(name);
    std::fs::write(&file, source).unwrap();
    let out = crate::compat::trusted(Command::new(ibex_bin()))
        .args(["run", "--bundler", "native"])
        .arg(&file)
        .env("IBEX_GC_STRESS", "1")
        .output()
        .unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(String::from_utf8(out.stdout).unwrap(), expected);
}

// @ref LLP 0019.003#45-worker-threads — a blocked caller must be able to read a
// reply before the main event loop has processed any worker notifications.
#[cfg(feature = "workers")]
#[test]
fn node_workers_shared_memory_and_transfer() {
    check_source(
        "service.cjs",
        r#"const assert = require("node:assert/strict");
const {Worker, isMainThread, workerData, parentPort, threadId, MessageChannel,
  receiveMessageOnPort, getEnvironmentData, setEnvironmentData} = require("node:worker_threads");
if (isMainThread) {
  const {port1,port2} = new MessageChannel();
  const view = new Int32Array(new SharedArrayBuffer(8));
  const data = new Uint8Array([0,2,3,4,0]);
  const record = {value:42};
  record.self = record;
  setEnvironmentData("test", {n:21});
  process.env.IBEX_WORKER_TEST = "copied";
  const w = new Worker(__filename, {workerData:{port:port2},transferList:[port2],argv:["arg"]});
  setEnvironmentData("test", undefined);
  const events = [];
  w.once("online", () => events.push("online"));
  w.on("message", msg => events.push(msg));
  w.postMessage({view, data:data.subarray(1,4), record, map:new Map([[record,42n]])}, [data.buffer]);
  assert.equal(data.byteLength, 0);
  assert.notEqual(Atomics.wait(view,0,0,60000),"timed-out");
  assert.equal(view[0],42);
  const {message} = receiveMessageOnPort(port1);
  assert.equal(message.id,w.threadId);
  assert.equal(message.record.self,message.record);
  assert.equal(message.map.get(message.record),42n);
  assert.equal(message.data.byteOffset,1);
  assert.equal(message.data.join(","),"2,3,4");
  assert.equal(message.data.buffer,message.raw);
  assert.equal(receiveMessageOnPort(port1),undefined);
  assert.equal(process.env.IBEX_WORKER_TEST,"copied");
  w.postMessage("finish");
  w.once("exit",code=>{
    assert.equal(code,0);
    assert.equal(w.threadId,-1);
    assert.deepEqual(events,["online","done"]);
    console.log("reply ok");
  });
  setTimeout(()=>process.exit(73),60000).unref();
} else {
  assert.equal(process.env.IBEX_WORKER_TEST,"copied");
  process.env.IBEX_WORKER_TEST = "private";
  assert.equal(process.argv[2],"arg");
  parentPort.once("message",({view,data,record,map})=>{
    assert.equal(record.self,record);
    assert.equal(map.get(record),42n);
    workerData.port.postMessage({record,data,map,raw:data.buffer,id:threadId});
    Atomics.store(view,0,2*getEnvironmentData("test").n);
    Atomics.notify(view,0);
    parentPort.once("message",()=>parentPort.postMessage("done"));
  });
}"#,
        "reply ok\n",
    );
}

// @ref LLP 0019.003#45-worker-threads — an exit, an exception and a termination
// request have independent outcomes. Closing a worker cannot exit its parent.
#[cfg(feature = "workers")]
#[test]
fn node_workers_shutdown_and_errors() {
    check_source(
        "lifetime.mjs",
        r#"import {Worker,isMainThread,parentPort,workerData} from "node:worker_threads";
import assert from "node:assert/strict";
if (isMainThread) {
  (async()=>{
    for (const mode of ["explicit","exception","spin","block","idle"]) {
      const guard = setTimeout(()=>process.exit(73),60000).unref();
      const worker = new Worker(new URL(import.meta.url),{workerData:mode});
      let failure, stopped;
      worker.once("error",err=>{failure=err.message});
      worker.on("message",()=>{stopped=worker.terminate()});
      const code = await new Promise(resolve=>worker.once("exit",resolve));
      if (stopped) assert.equal(await stopped,code);
      clearTimeout(guard);
      assert.equal(failure,mode==="exception" ? "worker failure" : undefined);
      console.log(mode,code);
    }
  })().catch(e=>{console.error(e); process.exitCode=1});
} else {
  if (workerData==="explicit") process.exit(17);
  if (workerData==="exception") throw new Error("worker failure");
  if (workerData==="spin") { parentPort.postMessage(1); while(true) {} }
  if (workerData==="block") {
    const view = new Int32Array(new SharedArrayBuffer(4));
    parentPort.postMessage(1);
    Atomics.wait(view,0,0);
  }
}"#,
        "explicit 17\nexception 1\nspin 1\nblock 1\nidle 0\n",
    );
}

// @ref LLP 0019.003#45-worker-threads — task pools measure timings, capture
// context at construction and wait on atomics without keeping idle timers alive.
#[cfg(feature = "workers")]
#[test]
fn node_workers_pool_primitives() {
    check_source(
        "pool.cjs",
        r#"const assert = require("node:assert/strict");
const {AsyncLocalStorage, executionAsyncResource} = require("node:async_hooks");
const {EventEmitterAsyncResource} = require("node:events");
const store = new AsyncLocalStorage();
const pool = store.run("pool",()=>new EventEmitterAsyncResource({name:"tasks"}));
pool.on("task",()=>{
  assert.equal(store.getStore(),"pool");
  assert.equal(executionAsyncResource(),pool.asyncResource);
});
store.run("submit",()=>pool.emit("task"));
pool.emitDestroy();
assert(require("node:os").availableParallelism() >= 1);
const h=require("node:perf_hooks").createHistogram();
for (const v of [1,2,3,1000,2049,1000000]) h.record(v);
assert.equal(h.count,6);
assert.equal(h.percentile(50),3);
assert.equal(h.max,1000447);
assert.equal(h.mean,167207.83333333334);
const watchdog=setTimeout(()=>process.exit(73),60000);
const view=new Int32Array(new SharedArrayBuffer(8));
const timeout=Atomics.waitAsync(view,0,0,5);
const notify=Atomics.waitAsync(view,1,0);
setImmediate(()=>Atomics.notify(view,1));
Promise.all([timeout.value,notify.value]).then(results=>{
  console.log(results.join(","));
  clearTimeout(watchdog);
});"#,
        "timed-out,ok\n",
    );
}

// @ref LLP 0019.003#45-worker-threads — source-loader privileges do not
// survive packaging, even when the builder has every optional feature.
#[cfg(feature = "workers")]
#[test]
fn node_worker_profile_stays_out_of_stubs() {
    let dir = TempDir::new("worker-profile");
    let entry = dir.path().join("profile.cjs");
    let exe = dir.path().join("packed");
    std::fs::write(
        &entry,
        r#"const w = require("worker_threads");
console.log(w.isMainThread,typeof w.Worker,typeof SharedArrayBuffer,typeof Atomics);"#,
    )
    .unwrap();
    let builder = || {
        let mut cmd = crate::compat::trusted(Command::new(ibex_bin()));
        cmd.args(["build", "--bundler", "native", "--stub", env!("CARGO_BIN_EXE_ibex-stub")]);
        cmd
    };
    let build = builder().arg(&entry).arg("-o").arg(&exe).output().unwrap();
    assert!(build.status.success(), "{build:?}");
    let out = Command::new(&exe).output().unwrap();
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, b"true undefined undefined undefined\n");
    let esm = dir.path().join("worker.mjs");
    std::fs::write(&esm, "import {Worker} from 'worker_threads'; console.log(Worker);").unwrap();
    assert!(builder().arg(&esm).arg("-o").arg(&exe).output().unwrap().status.success());
    let out = Command::new(exe).output().unwrap();
    assert!(out.status.success() && out.stdout == b"undefined\n", "{out:?}");
}

// @ref LLP 0019.003#45-worker-threads — repeatedly transfer fresh ports while
// previous workers are shutting down and their port registrations are removed.
#[cfg(feature = "workers")]
#[test]
fn node_workers_rapid_port_transfers() {
    check_source(
        "rapid.cjs",
        r#"const { Worker, MessageChannel, isMainThread } = require('node:worker_threads');
if (isMainThread) {
  const stops = [];
  for (let i = 0; i < 8; i++) {
    const { port2 } = new MessageChannel();
    const worker = new Worker(__filename, { workerData: { port2 }, transferList: [port2] });
    stops.push(worker.terminate());
  }
  Promise.all(stops).then(codes => console.log(codes.length));
}"#,
        "8\n",
    );
}

// @ref LLP 0019.003#44-child-processes — fill both socket buffers. Each peer
// needs to keep reading while its own pending writes progress in order.
#[cfg(unix)]
#[test]
fn node_fork_duplex_ipc_and_close() {
    check_source(
        "echo.mjs",
        r#"import {fork, ChildProcess} from 'node:child_process';
import assert from 'node:assert/strict';
import {once} from 'node:events';
const text = 'λ\n🌲'.repeat(90000);
const value = i => i % 2 ? i : text;
if (process.argv[2] === 'echo') {
  assert.equal(process.env.NODE_CHANNEL_FD, undefined);
  assert.equal(process.env.NODE_CHANNEL_SERIALIZATION_MODE, undefined);
  assert.equal(process.env.LABEL, 'child');
  assert.equal(process.connected, true);
  let count = 0;
  process.on('message', ({i, data}) => {
    assert.equal(i, count++);
    assert.equal(data, value(i));
    process.send({i, data}, err => {
      assert.equal(err, null);
      if (i === 5) process.disconnect();
    });
  });
  process.on('disconnect', () => console.log('echoed', count));
} else {
  const ch = fork(new URL(import.meta.url), ['echo'], {silent:true, env:{...process.env, LABEL:'child'}});
  assert(ch instanceof ChildProcess);
  assert(ch.channel && ch.connected);
  const wrapped = {on:ch.on.bind(ch), once:ch.once.bind(ch)};
  let count = 0, sent = 0, disconnected = 0, output = '';
  ch.stdout.on('data', chunk => { output += chunk; });
  ch.stderr.on('data', chunk => { throw Error(String(chunk)); });
  ch.on('message', ({i,data}) => {
    assert.equal(i, count++);
    assert.equal(data, value(i));
  });
  ch.on('disconnect', () => { assert.equal(ch.connected, false); disconnected++; });
  once(wrapped, 'close').then(([code, sig]) => {
    assert.equal(code, 0);
    assert.equal(sig, null);
    assert.equal(ch.channel, null);
    assert.equal(disconnected, 1);
    assert.equal(output, 'echoed 6\n');
    assert.equal(count, 6);
    assert.equal(sent, count);
    assert.equal(ch.send('later', err => console.log(count, err.code)), false);
  });
  for (let i = 0; i < 6; i++) {
    const ok = ch.send({i, data:value(i)}, err => {
      assert.equal(err, null);
      sent++;
    });
    assert.equal(typeof ok, 'boolean');
  }
}"#,
        "6 ERR_IPC_CHANNEL_CLOSED\n",
    );
}

// @ref LLP 0019.003#44-child-processes — a one-shot receive should release
// the child. A handled callback exception must not lose the following frame.
#[cfg(unix)]
#[test]
fn node_fork_receive_lifetime_and_callback_errors() {
    check_source(
        "turn.cjs",
        r#"const {spawn} = require('node:child_process');
const assert = require('node:assert/strict');
if (process.send) {
  process.once('uncaughtException', (err, origin) => {
    assert.equal(origin, 'uncaughtException');
    assert.equal(err.message, 'first');
    process.once('message', msg => process.send(msg));
  });
  process.once('message', msg => { throw Error(msg); });
} else {
  const ch = spawn(process.execPath, ["--allow-all",__filename], {stdio:['ignore','ignore','inherit','ipc']});
  ch.on('message', msg => console.log(msg));
  ch.on('close', code => console.log('closed', code));
  ch.send('first');
  ch.send('second');
}"#,
        "second\nclosed 0\n",
    );
}

// @ref LLP 0019.003#44-child-processes — abort a ready child and distinguish
// signal death from an explicit exit code. Remove the abort hook before exit.
#[cfg(unix)]
#[test]
fn node_fork_abort_and_listener_cleanup() {
    check_source(
        "abort.cjs",
        r#"const {fork} = require('child_process');
const {listenerCount, once, EventEmitter, getEventListeners, addAbortListener} = require('events');
const assert = require('assert/strict');
if (process.send) {
  process.on('message', () => {});
  process.send('ready');
} else {
  const controller = new AbortController();
  const {signal} = controller;
  const ee = new EventEmitter();
  signal.addEventListener('abort', event => event.stopImmediatePropagation(), {once:true});
  const unused = addAbortListener(signal, () => assert.fail('disposed'));
  unused[Symbol.dispose]();
  once(ee, 'data', {signal}).catch(err => {
    assert.equal(err.code, 'ABORT_ERR');
    assert.equal(ee.listenerCount('data'), 0);
    assert.equal(ee.listenerCount('error'), 0);
  });
  const ch = fork(__filename, {signal});
  assert.equal(listenerCount(signal, 'abort'), 3);
  ch.once('message', () => controller.abort(new Error('cancel')));
  ch.once('error', err => console.log(err.code, err.cause.message));
  ch.once('exit', (code, sig) => {
    assert.equal(getEventListeners(signal, 'abort').length, 0);
    console.log(code, sig);
  });
}"#,
        "ABORT_ERR cancel\nnull SIGTERM\n",
    );
}

// @ref LLP 0019.003#44-child-processes — commands use a shell only on request.
// Keep callbacks and promisified executions consistent on success and failure.
#[cfg(unix)]
#[test]
fn node_exec_commands_and_results() {
    let dir = TempDir::new("exec");
    let entry = dir.path().join("commands.mjs");
    std::fs::write(
        &entry,
        r#"import { exec, execFile, execSync, execFileSync, spawnSync } from "node:child_process";
import { promisify, isDeepStrictEqual } from "node:util";
import assert from "node:assert/strict";
const literal = "a b $LABEL";
assert.equal(execFileSync("/usr/bin/printf", ["%s", literal], {encoding:"utf8"}), literal);
assert.equal(execSync('printf "%s" "$LABEL" | tr a-z A-Z', {
  encoding:"utf8", env:{...process.env, LABEL:"ibex"}
}), "IBEX");
assert.equal(spawnSync("printf hi | tr a-z A-Z", {shell:true, encoding:"utf8"}).stdout, "HI");
const p = promisify(exec)("printf hello; printf warning >&2");
assert.equal(typeof p.child.pid, "number");
const q = promisify(execFile)("/usr/bin/printf", ["%s",literal], {encoding:null});
const failure = promisify(exec)("printf kept; printf failed >&2; exit 6").then(
  () => assert.fail(), err => {
    assert.equal(err.stdout, "kept");
    assert.equal(err.stderr, "failed");
    assert.equal(err.signal, null);
    assert.equal(err.code, 6);
  });
const cancelled = promisify(execFile)("/bin/cat", [], {signal:AbortSignal.abort()}).then(
  () => assert.fail(), err => {
    assert.equal(err.code, "ABORT_ERR");
    assert(isDeepStrictEqual(err.cause, new DOMException("This operation was aborted","AbortError")));
  });
Promise.all([p,q,failure,cancelled]).then(([a,b]) => {
  assert.deepEqual(a,{stdout:"hello",stderr:"warning"});
  assert(Buffer.isBuffer(b.stdout));
  assert.equal(String(b.stdout), literal);
  console.log("commands ok");
});"#,
    )
    .unwrap();
    check_node_entry(&entry, "commands ok\n");
}

// @ref LLP 0019.003#44-child-processes — the synchronous queue must make
// progress on all three pipes and cannot consume unrelated event-loop jobs.
#[cfg(unix)]
#[test]
fn node_exec_limits_and_concurrent_pipes() {
    let dir = TempDir::new("exec-limits");
    let entry = dir.path().join("limits.cjs");
    std::fs::write(
        &entry,
        r#"const {execFile, execFileSync, spawnSync} = require("child_process");
const assert = require("assert/strict");
let ticked = false;
process.nextTick(() => { ticked = true; });
const input = Buffer.alloc(512 * 1024, 97);
const large = spawnSync("/bin/sh", ["-c", "head -c 524288 /dev/zero >&2; cat"], {input});
assert.equal(large.status, 0);
assert.equal(large.stdout.length, input.length);
assert.equal(large.stdout[input.length - 1], 97);
assert.equal(large.stderr.length, input.length);
assert.equal(ticked, false);
assert.throws(() => execFileSync("/usr/bin/printf", ["abcdef"], {maxBuffer:3, stdio:"pipe"}),
  err => err.code === "ENOBUFS" && String(err.stdout) === "abcdef");
const timed = spawnSync("/bin/sleep", ["5"], {timeout:20, killSignal:"SIGKILL"});
assert.equal(timed.error.code, "ETIMEDOUT");
assert.equal(timed.signal, "SIGKILL");
execFile("/usr/bin/printf", ["abcdef"], {maxBuffer:3}, (err,out,stderr) => {
  assert.equal(err.code, "ERR_CHILD_PROCESS_STDIO_MAXBUFFER");
  assert.equal(out, "abc");
  assert.equal(stderr, "");
  console.log("limits ok");
});"#,
    )
    .unwrap();
    check_node_entry(&entry, "limits ok\n");
}

mod compat;
