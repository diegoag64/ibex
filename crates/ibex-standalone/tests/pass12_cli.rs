#![cfg(feature = "builder")]
//! Pass 12 `ibex` CLI & AOT linker regression tests (Bugs C8, C10, C12, C13, C14).

use std::path::PathBuf;
use std::process::Command;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!(
            "ibex_p12_cli_{tag}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
    fn path(&self) -> &std::path::Path {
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

#[test]
fn c8_c12_c13_c14_cli_error_codes_and_guards() {
    let td = TempDir::new("guards");

    // C8: `ibex -p` under IBEX_GC_STRESS=1 roots result across __ibex_print_result lookup.
    let out = Command::new(ibex_bin())
        .args(["-p", "({ a: [1, 2, 3].map(x => x * 2) }).a.join(',')"])
        .env("IBEX_GC_STRESS", "1")
        .output()
        .expect("run ibex -p");
    assert!(
        out.status.success(),
        "ibex -p failed under GC stress: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("2,4,6"),
        "unexpected stdout: {}",
        String::from_utf8_lossy(&out.stdout)
    );

    // C14: missing file exits with code 2 (EXIT_USAGE_OR_IO), not compile error 7.
    let missing = td.path().join("does_not_exist.ts");
    let out_missing = Command::new(ibex_bin())
        .arg(&missing)
        .output()
        .expect("run missing");
    assert_eq!(out_missing.status.code(), Some(2));

    // C14: corrupt IBC file exits with code 2 (EXIT_USAGE_OR_IO).
    let bad_ibc = td.path().join("corrupt.ibc");
    let mut bad_bytes = ibex_bc::format::IBC_MAGIC.to_vec();
    bad_bytes.extend_from_slice(b"\x02\x00\x00\x00truncated");
    std::fs::write(&bad_ibc, &bad_bytes).unwrap();
    let out_bad_ibc = Command::new(ibex_bin())
        .arg(&bad_ibc)
        .output()
        .expect("run corrupt ibc");
    assert_eq!(out_bad_ibc.status.code(), Some(2));

    // C12: `ibex build` rejects default output colliding with an existing directory.
    let sub = td.path().join("app");
    std::fs::create_dir_all(&sub).unwrap();
    let entry = td.path().join("app.ts");
    std::fs::write(&entry, "console.log('hi');\n").unwrap();
    let out_dir = Command::new(ibex_bin())
        .args(["build", "app.ts"])
        .current_dir(td.path())
        .output()
        .expect("run ibex build dir collision");
    assert_eq!(out_dir.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out_dir.stderr).contains("existing directory"),
        "stderr: {}",
        String::from_utf8_lossy(&out_dir.stderr)
    );

    // C13: `ibex build --aot --target <other>` fails fast with exit code 2.
    let foreign_target = if cfg!(target_os = "macos") {
        "linux-x64"
    } else {
        "macos-arm64"
    };
    let out_cross = Command::new(ibex_bin())
        .args([
            "build",
            "--aot",
            "--target",
            foreign_target,
            "-o",
            "outbin",
            "app.ts",
        ])
        .current_dir(td.path())
        .output()
        .expect("run ibex build --aot --target");
    assert_eq!(out_cross.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out_cross.stderr).contains("does not support cross-target"),
        "stderr: {}",
        String::from_utf8_lossy(&out_cross.stderr)
    );

    // C10: link_c_with_runtime rejects directory output path cleanly.
    let err = ibex_aot::link_c_with_runtime(
        "int main(void){return 0;}\n",
        1234,
        &sub,
        &entry,
        &ibex_aot::CompileAotOptions::default(),
    )
    .expect_err("directory output path must fail");
    assert!(err.contains("directory"), "unexpected err: {err}");
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — run the public entry in a real CLI host.
fn run_node_fixture(dir: &TempDir, entry: &str, args: &[&str]) -> String {
    let output = Command::new(ibex_bin())
        .args(["run", "--bundler", "native"])
        .arg(dir.path().join(entry))
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn node_builtins_keep_identity_across_require_and_import() {
    let dir = TempDir::new("builtins");
    std::fs::write(
        dir.path().join("id.cjs"),
        r#"const E = require("node:events");
const assert = require("assert");
const fs = require("fs");
const req = require("module").createRequire(process.argv[1]);
const emitter = new E();
let seen = 0;
emitter.once("test", x => seen += x);
emitter.emit("test", 41);
emitter.emit("test", 1);
require("node:assert")(++seen === 42);
assert.strictEqual(seen, 42);
module.exports = { E, fs, req, path: require("path").join("a","b"), seen };
"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("id.mjs"),
        r#"import cjs from "./id.cjs";
const {E, fs, req, path, seen} = cjs;
import events from "events";
import * as ns from "node:fs";
import mod, {isBuiltin, builtinModules, createRequire} from "node:module";
import {getBuiltinModule} from "node:process";
import types, {isUint8Array} from "util/types";
const codes = [];
try { getBuiltinModule(null); } catch (e) { codes.push(e.name, e.code); }
try { req("node:no-such-module"); } catch (e) { codes.push(e.code); }
const checks = [
  E===events, ns.default===fs, fs===req("node:fs"), req("module")===mod,
  createRequire===mod.createRequire, mod.builtinModules===builtinModules,
  isBuiltin("fs"), isBuiltin("node:fs"), !isBuiltin("sqlite"), !isBuiltin(null),
  !isBuiltin("__proto__"), builtinModules.includes("module"), Object.isFrozen(builtinModules),
  getBuiltinModule("node:fs")===fs, getBuiltinModule("bogus")===undefined,
  fs.promises===req("fs/promises"), req("path").posix===req("path/posix"),
  req("timers").promises===req("timers/promises"), req("stream").promises===req("stream/promises"),
  req("stream").Stream===req("stream"), req("assert").strict===req("assert/strict"),
  req("util").types===types, isUint8Array(Buffer.from("ab")),
];
console.log(JSON.stringify([path,seen,checks.indexOf(false),codes]));
"#,
    )
    .unwrap();
    // Node v26.7.0. The third field identifies the first violated identity.
    assert_eq!(
        run_node_fixture(&dir, "id.mjs", &[]),
        concat!(
            r#"["a/b",42,-1,["TypeError","ERR_INVALID_ARG_TYPE","ERR_UNKNOWN_BUILTIN_MODULE"]]"#,
            "\n"
        )
    );
}

#[test]
fn node_js_entry_uses_package_type_and_distinguishes_prefix_only_builtins() {
    let dir = TempDir::new("node_entry");
    let write = |name: &str, data: &str| std::fs::write(dir.path().join(name), data).unwrap();
    for package in ["sqlite", "dns"] {
        std::fs::create_dir_all(dir.path().join("node_modules").join(package)).unwrap();
    }
    write(
        "node_modules/sqlite/index.js",
        "module.exports = 'package';",
    );
    write("node_modules/dns/promises.js", "module.exports = 'shadow';");
    write("meta.json", r#"{"from":"root"}"#);
    write(
        "cli.js",
        r#"#!/usr/bin/env node
const {join} = require("path");
const {from} = require("./meta.json");
const sql = require("sqlite");
if (process.argv[2] !== "--run") return;
console.log(join(from,sql));
"#,
    );
    assert_eq!(
        run_node_fixture(&dir, "cli.js", &["--run"]),
        "root/package\n"
    );
    assert_eq!(run_node_fixture(&dir, "cli.js", &[]), "");

    write(
        "entry.js",
        "const x = 1; export default x; console.log(typeof require);",
    );
    assert_eq!(run_node_fixture(&dir, "entry.js", &[]), "undefined\n");
    write("package.json", r#"{"type":"module"}"#);
    write("entry.js", "console.log(typeof require);");
    assert_eq!(run_node_fixture(&dir, "entry.js", &[]), "undefined\n");

    write("package.json", r#"{"type":"commonjs"}"#);
    for (source, diagnostic) in [
        ("require('dns/promises')", "node:dns/promises"),
        ("require('node:bogus')", "node:bogus"),
        ("require(process.argv[2])", "dynamic require"),
    ] {
        write("entry.js", source);
        let out = Command::new(ibex_bin())
            .args(["build", "--no-emit", "--bundler", "native"])
            .arg(dir.path().join("entry.js"))
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(7), "{out:?}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains(diagnostic),
            "{out:?}"
        );
    }
}

#[test]
fn node_discovery_matches_compiled_features() {
    let dir = TempDir::new("node_features");
    std::fs::write(
        dir.path().join("discover.cjs"),
        r#"const { builtinModules, isBuiltin } = require("module");
const enabled = ["crypto", "zlib", "node:sqlite", "sqlite", "http"];
for (const key of enabled) {
  if (isBuiltin(key) !== builtinModules.includes(key) ||
      isBuiltin(key) !== (process.getBuiltinModule(key) !== undefined)) throw Error(key);
}
console.log(enabled.map(isBuiltin).join(","));"#,
    )
    .unwrap();
    assert_eq!(
        run_node_fixture(&dir, "discover.cjs", &[]),
        format!(
            "{},{},{},false,{}\n",
            cfg!(feature = "crypto"),
            cfg!(feature = "zlib"),
            cfg!(feature = "sqlite"),
            cfg!(feature = "net")
        )
    );
}

#[cfg(unix)]
#[test]
fn node_unix_process_ids_and_file_ownership() {
    use std::os::unix::fs::MetadataExt;
    let dir = TempDir::new("node_unix");
    let entry = dir.path().join("ownership.cjs");
    std::fs::write(
        &entry,
        r#"const fs = require("fs");
const filename = process.argv[1];
const fd = fs.openSync(filename, "r");
const ids = [process.getuid(), process.getgid(), process.geteuid(), process.getegid()];
ids.push(process.getgroups().includes(process.getegid()));
for (const stat of [fs.statSync(filename), fs.lstatSync(filename), fs.fstatSync(fd)]) {
  ids.push(stat.uid, stat.gid);
}
fs.closeSync(fd);
console.log(ids.join(","));"#,
    )
    .unwrap();
    let meta = std::fs::metadata(&entry).unwrap();
    let pair = format!("{},{}", meta.uid(), meta.gid());
    let (uid, gid, euid, egid) = unsafe {
        (
            libc::getuid(),
            libc::getgid(),
            libc::geteuid(),
            libc::getegid(),
        )
    };
    assert_eq!(
        run_node_fixture(&dir, "ownership.cjs", &[]),
        format!("{uid},{gid},{euid},{egid},true,{pair},{pair},{pair}\n")
    );
}

#[test]
fn node_next_tick_respects_entry_format_and_nested_turns() {
    let dir = TempDir::new("ticks");
    // Captured with Node v26.7.0. Importing CJS from ESM must not drain ticks mid-entry.
    std::fs::write(
        dir.path().join("dep.cjs"),
        "process.nextTick(() => console.log('dep'));",
    )
    .unwrap();
    let body = r#"
const order = [];
function schedule() {
  Promise.resolve().then(() => {
    order.push("promise");
    process.nextTick(() => order.push("from-promise"));
  });
  process.nextTick((x) => {
    order.push(x);
    process.nextTick(() => order.push("nested"));
    Promise.resolve().then(() => order.push("from-tick"));
  }, "tick");
}
schedule();
console.log("sync");
setTimeout(() => {
  console.log(order.join(","));
  order.length = 0;
  schedule();
}, 0);
process.on("beforeExit", () => {
  console.log(order.join(","));
  process.nextTick(() => console.log("last"));
});
"#;
    let tick_first = "tick,nested,promise,from-tick,from-promise";
    for (entry, load, expected) in [
        ("entry.cjs", "require('./dep.cjs');", tick_first),
        ("entry.js", "require('./dep.cjs');", tick_first),
        (
            "entry.mjs",
            "import './dep.cjs';",
            "promise,tick,from-promise,nested,from-tick",
        ),
    ] {
        std::fs::write(dir.path().join(entry), format!("{load}{body}")).unwrap();
        assert_eq!(
            run_node_fixture(&dir, entry, &[]),
            format!("sync\ndep\n{expected}\n{tick_first}\nlast\n"),
            "{entry}"
        );
    }
}

#[test]
fn node_http_requires_an_enabled_network_host() {
    let dir = TempDir::new("node_http");
    let file = dir.path().join("server.cjs");
    std::fs::write(
        &file,
        "const http = require('http'); console.log(typeof http);",
    )
    .unwrap();
    let mut cmd = Command::new(ibex_bin());
    cmd.arg("run");
    if cfg!(feature = "net") {
        cmd.arg("--no-web");
    }
    let out = cmd.arg(file).output().unwrap();
    assert!(!out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("node:http"),
        "{out:?}"
    );
}

// @ref LLP 0019.003#6-source-loader — late discovery, shared partial exports and retry.
#[test]
fn node_source_require_shares_modules_across_graphs() {
    let dir = TempDir::new("node_plugin");
    let write = |path: &str, data: &str| std::fs::write(dir.path().join(path), data).unwrap();
    write("shared.cjs", "module.exports = { calls: 0 };");
    write(
        "plugin.cjs",
        r#"const same = require("./shared.cjs");
same.calls++;
const parent = require("./entry.cjs");
process.nextTick(() => console.log("loaded", parent.done));
module.exports = { same, parent };"#,
    );
    write(
        "bad.cjs",
        r#"globalThis.failures = (globalThis.failures || 0) + 1;
throw Object.assign(new Error("rejected"), {code:"TEST"});"#,
    );
    write(
        "entry.cjs",
        r#"const {createRequire} = require("node:module");
const path = require("node:path");
class Host {
  state = require("./shared.cjs");
  dir = __dirname;
  load() { return require(process.argv[2]); }
}
const app = new Host();
exports.marker = app.state;
const plugin = app.load();
const req = createRequire(__filename);
console.log(require.main === module, req(process.argv[2]) === plugin,
  plugin.parent === exports, plugin.same === app.state, app.state.calls,
  app.dir === path.dirname(__filename), typeof require);
console.log(req.cache[req.resolve(process.argv[2])].exports === plugin);
for (const name of ["./missing", "./bad.cjs", "./bad.cjs"]) {
  try { require(name); } catch (e) { console.log(e.code); }
}
console.log(globalThis.failures);
exports.done = true;"#,
    );
    assert_eq!(
        run_node_fixture(&dir, "entry.cjs", &["./plugin.cjs"]),
        "true true true true 1 true function\ntrue\nMODULE_NOT_FOUND\nTEST\nTEST\n2\nloaded true\n"
    );
    let out = Command::new(ibex_bin())
        .args(["build", "--no-emit", "--bundler", "native"])
        .arg(dir.path().join("entry.cjs"))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(7), "{out:?}");
    assert!(String::from_utf8_lossy(&out.stderr).contains("dynamic require"));
}

#[test]
fn node_console_keeps_long_strings_and_formats_primitives() {
    let dir = TempDir::new("node_console");
    let file = dir.path().join("output.js");
    std::fs::write(
        &file,
        r#"var interface = "a";
console.log("x %s %i %f %%", interface, "27years", "5.4GHz");
console.log("a".repeat(6000));"#,
    )
    .unwrap();
    assert_eq!(
        run_node_fixture(&dir, "output.js", &[]),
        format!("x a 27 5.4 %\n{}\n", "a".repeat(6000))
    );
    std::fs::write(&file, "export default 1; return;").unwrap();
    let output = Command::new(ibex_bin()).arg(&file).output().unwrap();
    assert_eq!(output.status.code(), Some(7), "{output:?}");
}

#[cfg(all(feature = "net", feature = "sqlite", feature = "crypto"))]
#[test]
fn node_snapshot_uses_the_selected_profile_and_finishes_ticks() {
    let dir = TempDir::new("node_snap");
    let script = dir.path().join("entry.mjs");
    std::fs::write(
        &script,
        r#"import {isBuiltin} from "node:module";
let installed;
process.nextTick(() => { installed = ["crypto", "http", "node:sqlite"].map(isBuiltin); });
export function main() { console.log(installed.join(",")); }"#,
    )
    .unwrap();
    for (profile, expected) in [
        ("cli", "false,false,false\n"),
        ("sqlite", "true,true,true\n"),
    ] {
        let exe = dir.path().join(profile);
        let build = Command::new(ibex_bin())
            .args([
                "build",
                "--snapshot",
                "--profile",
                profile,
                "--stub",
                env!("CARGO_BIN_EXE_ibex-stub"),
            ])
            .arg(&script)
            .arg("-o")
            .arg(&exe)
            .output()
            .unwrap();
        assert!(build.status.success(), "{build:?}");
        let out = Command::new(&exe).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(String::from_utf8(out.stdout).unwrap(), expected);
    }
}

#[test]
fn node_create_require_resolves_from_nested_esm_source() {
    let dir = TempDir::new("node_esm_loader");
    std::fs::create_dir(dir.path().join("nested")).unwrap();
    std::fs::write(dir.path().join("app.mjs"), "import './nested/child.mjs';").unwrap();
    std::fs::write(
        dir.path().join("nested/child.mjs"),
        r#"import {createRequire} from 'node:module';
import {isAbsolute} from 'node:path';
const req = createRequire(import.meta.url);
console.log(isAbsolute(process.argv[1]), req('./peer.cjs'), req('./peer.json').n);"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("nested/peer.cjs"), "module.exports = 42;").unwrap();
    std::fs::write(dir.path().join("nested/peer.json"), r#"{"n":31}"#).unwrap();
    let out = Command::new(ibex_bin())
        .current_dir(dir.path())
        .arg("app.mjs")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(out.stdout, b"true 42 31\n");
}
